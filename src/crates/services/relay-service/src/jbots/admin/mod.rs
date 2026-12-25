//! Optional, same-origin JBots operator API. Never accepts device credentials.
#[cfg(test)]
mod tests;

use crate::jbots;
use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rand::{rngs::OsRng, RngCore};
use ring::{
    aead::{LessSafeKey, UnboundKey, CHACHA20_POLY1305},
    pbkdf2,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    num::NonZeroU32,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const NAS_COOKIE: &str = "jbots-nas-admin=";
const COOKIE: &str = "__Host-jbots-admin=";
const TTL: Duration = Duration::from_secs(3600);
#[derive(Serialize, Deserialize)]
pub struct Admin {
    username: String,
    salt: [u8; 16],
    hash: [u8; 32],
}
impl Admin {
    pub fn new(username: String, password: &str) -> anyhow::Result<Self> {
        anyhow::ensure!(
            (1..=64).contains(&username.len())
                && username.trim() == username
                && !username.chars().any(char::is_control)
                && (6..=256).contains(&password.chars().count())
                && !password.contains(['\r', '\n']),
            "Expected a username and a 6–256 character password"
        );
        let mut salt = [0; 16];
        OsRng.try_fill_bytes(&mut salt)?;
        let mut hash = [0; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ROUNDS,
            &salt,
            password.as_bytes(),
            &mut hash,
        );
        Ok(Self {
            username,
            salt,
            hash,
        })
    }
}
struct Session {
    started: Instant,
    key: Option<Arc<LessSafeKey>>,
}
struct Service {
    admin: Admin,
    db: PathBuf,
    origin: Option<String>,
    sessions: Mutex<HashMap<[u8; 32], Session>>,
    attempts: Mutex<Vec<Instant>>,
    capacity: Semaphore,
    binding_update: Arc<Semaphore>,
}
impl Service {
    fn new(admin: Admin, db: PathBuf, origin: Option<String>) -> Self {
        Self {
            admin,
            db,
            origin,
            sessions: Mutex::default(),
            attempts: Mutex::default(),
            capacity: Semaphore::new(8),
            binding_update: Arc::new(Semaphore::new(1)),
        }
    }
}
type App = Arc<Service>;
type ResultApi = Result<Response, StatusCode>;
const DENIED: StatusCode = StatusCode::UNAUTHORIZED;
const BUSY: StatusCode = StatusCode::TOO_MANY_REQUESTS;
const INVALID: StatusCode = StatusCode::BAD_REQUEST;
fn session(req: &Request, nas: bool) -> Option<[u8; 32]> {
    let mut values = req
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|part| {
            part.trim()
                .strip_prefix(if nas { NAS_COOKIE } else { COOKIE })
        });
    let token = values.next()?;
    (token.len() == 64 && values.next().is_none()).then(|| Sha256::digest(token).into())
}
async fn guard(State(app): State<App>, mut req: Request, next: Next) -> Response {
    let mut response = async {
        let Ok(_slot) = app.capacity.try_acquire() else {
            return BUSY.into_response();
        };
        if req.method() == Method::POST {
            let headers = req.headers();
            let expected = app.origin.clone().or_else(|| {
                let host = headers.get(header::HOST)?.to_str().ok()?;
                host.parse::<axum::http::uri::Authority>().ok()?;
                Some(format!("http://{host}"))
            });
            if expected.is_none()
                || headers.get_all(header::ORIGIN).iter().count() != 1
                || headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != expected.as_deref()
                || headers.get("x-jbots-admin").is_none_or(|v| v != "1")
            {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
        if req.uri().path() != "/login" {
            let Some(id) = session(&req, app.origin.is_none()) else {
                return DENIED.into_response();
            };
            let mut sessions = app.sessions.lock().unwrap();
            sessions.retain(|_, s| s.started.elapsed() < TTL);
            let Some(current) = sessions.get(&id) else {
                return DENIED.into_response();
            };
            if let Some(key) = &current.key {
                req.extensions_mut().insert(key.clone());
            }
            req.extensions_mut().insert(id);
        }
        next.run(req).await
    }
    .await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
}
async fn authenticate(app: &App, input: Login) -> Result<Option<Arc<LessSafeKey>>, StatusCode> {
    {
        let mut attempts = app.attempts.lock().unwrap();
        attempts.retain(|t| t.elapsed() < Duration::from_secs(60));
        if attempts.len() >= 8 {
            return Err(BUSY);
        }
        attempts.push(Instant::now());
    }
    let state = app.clone();
    tokio::task::spawn_blocking(move || {
        let a = &state.admin;
        let valid = pbkdf2::verify(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ROUNDS,
            &a.salt,
            input.password.as_bytes(),
            &a.hash,
        )
        .is_ok()
            && a.username == input.username;
        if !valid {
            return Err(DENIED);
        }
        if state.origin.is_some() {
            return Ok(None);
        }
        // Independent of the stored login verifier; only keep the key in the NAS session.
        let salt = [b"JBots NAS bindings v1".as_slice(), &a.salt].concat();
        let mut bytes = [0; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ROUNDS,
            &salt,
            input.password.as_bytes(),
            &mut bytes,
        );
        let key = UnboundKey::new(&CHACHA20_POLY1305, &bytes)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        bytes.fill(0);
        Ok(Some(Arc::new(LessSafeKey::new(key))))
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
}
async fn login(State(app): State<App>, Json(input): Json<Login>) -> ResultApi {
    let key = authenticate(&app, input).await?;
    let mut bytes = [0; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let mut sessions = app.sessions.lock().unwrap();
    sessions.retain(|_, t| t.started.elapsed() < TTL);
    if sessions.len() >= 32 {
        return Err(BUSY);
    }
    sessions.insert(
        Sha256::digest(&token).into(),
        Session {
            started: Instant::now(),
            key,
        },
    );
    Ok(cookie(&token, TTL.as_secs(), app.origin.is_none()))
}
fn cookie(value: &str, age: u64, nas: bool) -> Response {
    let (prefix, scope) = if nas {
        (NAS_COOKIE, "Path=/admin/api/")
    } else {
        (COOKIE, "Path=/; Secure")
    };
    (
        [(
            header::SET_COOKIE,
            format!("{prefix}{value}; {scope}; HttpOnly; SameSite=Strict; Max-Age={age}"),
        )],
        Json(json!({})),
    )
        .into_response()
}
async fn logout(
    State(app): State<App>,
    axum::Extension(id): axum::Extension<[u8; 32]>,
) -> Response {
    app.sessions.lock().unwrap().remove(&id);
    cookie("", 0, app.origin.is_none())
}
async fn groups(State(app): State<App>) -> Result<Json<Value>, StatusCode> {
    jbots::list_accounts(&app.db, app.origin.is_none())
        .await
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    name: Option<String>,
    group: Option<String>,
    request: Option<String>,
    enabled: Option<bool>,
    approval_required: Option<bool>,
}
async fn change(
    State(app): State<App>,
    path: axum::extract::MatchedPath,
    Json(input): Json<Change>,
) -> Result<Json<Value>, StatusCode> {
    let db = &app.db;
    let group = input.group.as_deref().unwrap_or_default();
    let result = match path.as_str().rsplit('/').next().unwrap_or_default() {
        "create" => {
            let (id, key) = jbots::admin_create(
                db,
                input.name.as_deref().ok_or(INVALID)?,
                input.approval_required.ok_or(INVALID)?,
            )
            .await
            .map_err(|_| INVALID)?;
            json!({"id":id,"key":key})
        }
        "rotate" => {
            let key = jbots::rotate_key(db, group).await.map_err(|_| INVALID)?;
            json!({"id":group,"key":key})
        }
        "update" => {
            jbots::admin_update(
                db,
                group,
                input.enabled.ok_or(INVALID)?,
                input.approval_required.ok_or(INVALID)?,
            )
            .await
            .map_err(|_| INVALID)?;
            json!({})
        }
        "approve" => {
            jbots::approve_join(db, group, input.request.as_deref().ok_or(INVALID)?)
                .await
                .map_err(|_| INVALID)?;
            json!({})
        }
        "revoke" => {
            jbots::revoke_device(db, group, input.request.as_deref().ok_or(INVALID)?)
                .await
                .map_err(|_| INVALID)?;
            json!({})
        }
        _ => return Err(INVALID),
    };
    Ok(Json(result))
}
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Binding {
    Create {
        create: bool,
        #[serde(default, deserialize_with = "binding_name")]
        name: Option<String>,
        password: String,
    },
    Update {
        group: String,
        password: String,
    },
    Legacy {
        password: String,
    },
}

fn binding_name<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    String::deserialize(de).map(Some)
}

async fn binding(
    State(app): State<App>,
    axum::Extension(key): axum::Extension<Arc<LessSafeKey>>,
    body: Result<Json<Binding>, JsonRejection>,
) -> Result<Json<Value>, StatusCode> {
    let Json(input) = body.map_err(|err| match err {
        JsonRejection::JsonDataError(_) => INVALID,
        _ => err.status(),
    })?;
    let password = match &input {
        Binding::Create { create: false, .. } => return Err(INVALID),
        Binding::Create { password, .. }
        | Binding::Update { password, .. }
        | Binding::Legacy { password } => password,
    };
    if !(6..=256).contains(&password.chars().count()) || password.contains(['\r', '\n']) {
        return Err(INVALID);
    }
    let slot = app
        .binding_update
        .clone()
        .try_acquire_owned()
        .map_err(|_| BUSY)?;
    // Keep the slot until the write completes even if the HTTP request is dropped.
    tokio::spawn(async move {
        let _slot = slot;
        match input {
            Binding::Create { name, password, .. } => {
                jbots::save_protected(&app.db, None, name, password, Some(&key)).await
            }
            Binding::Update { group, password } => {
                jbots::save_protected(&app.db, Some(group), None, password, Some(&key)).await
            }
            Binding::Legacy { password } => jbots::set_binding(&app.db, password).await,
        }
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(binding_error)?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remark {
    group: String,
    name: String,
}
async fn remark(
    State(app): State<App>,
    Json(input): Json<Remark>,
) -> Result<Json<Value>, StatusCode> {
    jbots::save_remark(&app.db, &input.group, &input.name)
        .await
        .map_err(binding_error)?;
    Ok(Json(json!({})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reveal {
    group: String,
}
async fn reveal(
    State(app): State<App>,
    axum::Extension(key): axum::Extension<Arc<LessSafeKey>>,
    Json(input): Json<Reveal>,
) -> Result<Json<Value>, StatusCode> {
    let password = jbots::reveal_binding(&app.db, &input.group, &key)
        .await
        .map_err(binding_error)?
        .ok_or(StatusCode::CONFLICT)?;
    Ok(Json(json!({"password":password})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteAccount {
    group: String,
}
async fn delete_account(
    State(app): State<App>,
    Json(input): Json<DeleteAccount>,
) -> Result<Json<Value>, StatusCode> {
    let _slot = app.binding_update.try_acquire().map_err(|_| BUSY)?;
    jbots::delete_account(&app.db, &input.group)
        .await
        .map_err(binding_error)?;
    Ok(Json(json!({})))
}
fn binding_error(err: anyhow::Error) -> StatusCode {
    use jbots::BindingError;
    match err.downcast_ref::<BindingError>() {
        Some(BindingError::Duplicate) => StatusCode::CONFLICT,
        Some(BindingError::Limit) => StatusCode::INSUFFICIENT_STORAGE,
        Some(BindingError::InvalidName) => StatusCode::UNPROCESSABLE_ENTITY,
        Some(BindingError::InvalidGroup) => INVALID,
        None => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

pub fn router(admin: Admin, db: PathBuf, origin: String) -> Router {
    admin_routes(Arc::new(Service::new(admin, db, Some(origin))), None)
}

/// Private LAN HTTP listener only, never the tunnel listener.
pub fn nas_router(admin: Admin, db: PathBuf) -> Router {
    admin_routes(Arc::new(Service::new(admin, db, None)), None)
}

/// Mount the host's update handlers behind the same NAS session and POST origin guard.
pub fn nas_router_with_updates(admin: Admin, db: PathBuf, updates: Router) -> Router {
    admin_routes(Arc::new(Service::new(admin, db, None)), Some(updates))
}

/// Keep the host's verified-file lease until completion or client disconnect.
pub async fn stream_verified_package(
    path: &std::path::Path,
    lease: impl Send + 'static,
) -> Result<Response, StatusCode> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let size = file
        .metadata()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .len();
    let stream = futures_util::stream::try_unfold((file, lease), |(mut file, lease)| async move {
        let mut chunk = Vec::with_capacity(64 * 1024);
        let n = file.read_buf(&mut chunk).await?;
        Ok::<_, std::io::Error>((n > 0).then_some((chunk, (file, lease))))
    });
    Ok((
        [(header::CONTENT_LENGTH, size.to_string())],
        axum::body::Body::from_stream(stream),
    )
        .into_response())
}

fn admin_routes(app: App, updates: Option<Router>) -> Router {
    let routes = Router::new()
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/groups", get(groups))
        .route("/revoke", post(change));
    let routes = if app.origin.is_some() {
        routes
            .route("/create", post(change))
            .route("/update", post(change))
            .route("/rotate", post(change))
            .route("/approve", post(change))
    } else {
        routes
            .route("/binding", post(binding))
            .route("/remark", post(remark))
            .route("/delete", post(delete_account))
            .route("/reveal", post(reveal))
    };
    let routes = routes.with_state(app.clone());
    let routes = match updates {
        Some(updates) => routes.nest("/updates", updates),
        None => routes,
    };
    routes
        .layer(DefaultBodyLimit::max(2048))
        .layer(middleware::from_fn_with_state(app, guard))
}
