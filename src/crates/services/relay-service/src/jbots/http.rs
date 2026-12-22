use super::{is_hex, store};
use anyhow::ensure;
use axum::{
    extract::{
        rejection::{FormRejection, JsonRejection, QueryRejection},
        DefaultBodyLimit, Query, Request, State,
    },
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Form, Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::sync::Arc;
use tokio::sync::Semaphore;

const POLL_INTERVAL_SECONDS: u64 = 3;

#[derive(Clone)]
struct Identity {
    base: Arc<str>,
    origin: Option<HeaderValue>,
    db: SqlitePool,
    admission: Arc<Semaphore>,
}

pub(super) fn public_origin(base: &str) -> anyhow::Result<HeaderValue> {
    let url =
        reqwest::Url::parse(base).map_err(|_| anyhow::anyhow!("Invalid JBots account API URL"))?;
    ensure!(
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.as_str().trim_end_matches('/') == base
            && (url.path() == "/" || url.path()[1..].split('/').all(|segment| {
                !segment.is_empty() && segment.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~')
                })
            })),
        "JBots account API must be a canonical HTTPS base with an unescaped path and no trailing slash"
    );
    Ok(HeaderValue::from_str(&url.origin().ascii_serialization())?)
}

pub(super) fn router(base: &str, origin: Option<HeaderValue>, db: SqlitePool) -> Router {
    let state = Identity {
        base: Arc::from(base),
        origin,
        db,
        admission: Arc::new(Semaphore::new(32)),
    };
    let mut routes = Router::new();
    if state.origin.is_some() {
        routes = routes
            .route("/auth/access-key", post(access_key))
            .route("/auth/desktop/start", post(start))
            .route("/auth/join", get(join_page).post(join));
    }
    routes
        .route("/auth/desktop/poll", post(poll))
        .route("/auth/refresh", post(refresh))
        .route("/auth/logout", post(logout))
        .route("/me", get(me))
        .layer(DefaultBodyLimit::max(1024))
        .layer(middleware::from_fn_with_state(state.clone(), protect))
        .with_state(state)
}

async fn protect(State(state): State<Identity>, request: Request, next: Next) -> Response {
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    let mut response = if origins
        .next()
        .is_some_and(|origin| Some(origin) != state.origin.as_ref())
        || origins.next().is_some()
    {
        ApiError(StatusCode::FORBIDDEN).into_response()
    } else if let Ok(_permit) = state.admission.try_acquire() {
        next.run(request).await
    } else {
        ApiError(StatusCode::TOO_MANY_REQUESTS).into_response()
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers
        .entry(header::REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("no-referrer"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
        ),
    );
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    response
}

struct ApiError(StatusCode);

type ApiResult<T> = Result<T, ApiError>;

impl From<anyhow::Error> for ApiError {
    fn from(_: anyhow::Error) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (code, message) = match self.0 {
            StatusCode::BAD_REQUEST => ("invalid_request", "Invalid JBots identity request."),
            StatusCode::UNAUTHORIZED => ("unauthorized", "Invalid or expired JBots credential."),
            StatusCode::FORBIDDEN => (
                "forbidden",
                "JBots identity requires same-origin browser requests.",
            ),
            StatusCode::TOO_MANY_REQUESTS => (
                "rate_limited",
                "Too many JBots identity requests. Try again later.",
            ),
            StatusCode::PAYLOAD_TOO_LARGE => {
                ("invalid_request", "JBots identity request is too large.")
            }
            StatusCode::UNSUPPORTED_MEDIA_TYPE => (
                "invalid_request",
                "Unsupported JBots identity request format.",
            ),
            _ => ("unavailable", "JBots identity is temporarily unavailable."),
        };
        (
            self.0,
            Json(json!({"error": {"code": code, "message": message}})),
        )
            .into_response()
    }
}

async fn start(State(state): State<Identity>) -> ApiResult<Json<Value>> {
    let (id, secret, expires_at) = store::start(&state.db)
        .await?
        .ok_or(ApiError(StatusCode::TOO_MANY_REQUESTS))?;
    let authorization_url = format!("{}/auth/join?transactionId={id}", state.base);
    Ok(Json(json!({
        "transactionId": id,
        "transactionSecret": secret,
        "authorizationUrl": authorization_url,
        "expiresAt": expires_at,
        "pollIntervalSeconds": POLL_INTERVAL_SECONDS
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AccessKeyRequest {
    access_key: String,
    device_name: String,
}

async fn access_key(
    State(state): State<Identity>,
    body: Result<Json<AccessKeyRequest>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let Json(body) = body.map_err(|error| ApiError(error.status()))?;
    if !is_hex(&body.access_key, 64) {
        return Err(ApiError(StatusCode::UNAUTHORIZED));
    }
    let name = store::display_name(&body.device_name).ok_or(ApiError(StatusCode::BAD_REQUEST))?;
    match store::start_with_key(&state.db, &body.access_key, name).await? {
        store::AccessKeyStart::Started((id, secret, expires_at)) => Ok(Json(json!({
            "transactionId": id,
            "transactionSecret": secret,
            "expiresAt": expires_at,
            "pollIntervalSeconds": POLL_INTERVAL_SECONDS
        }))),
        store::AccessKeyStart::InvalidKey => Err(ApiError(StatusCode::UNAUTHORIZED)),
        store::AccessKeyStart::AtCapacity => Err(ApiError(StatusCode::TOO_MANY_REQUESTS)),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PollRequest {
    transaction_id: String,
    transaction_secret: String,
}

async fn poll(
    State(state): State<Identity>,
    body: Result<Json<PollRequest>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let Json(body) = body.map_err(|error| ApiError(error.status()))?;
    if !is_hex(&body.transaction_id, 64) || !is_hex(&body.transaction_secret, 64) {
        return Err(ApiError(StatusCode::BAD_REQUEST));
    }
    let answer = store::poll(&state.db, &body.transaction_id, &body.transaction_secret).await?;
    Ok(Json(match answer {
        store::Poll::Expired => json!({"status": "expired", "tokens": null}),
        store::Poll::Pending => json!({"status": "pending", "tokens": null}),
        store::Poll::Authorized(tokens) => json!({"status": "authorized", "tokens": tokens}),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JoinPage {
    transaction_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JoinForm {
    transaction_id: String,
    key: String,
}

fn page(status: StatusCode, body: &str) -> Response {
    (status, Html(format!(
        "<!doctype html><html lang=\"zh-CN\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>JBots 入组</title><main><h1>JBots 入组</h1>{body}</main></html>"
    ))).into_response()
}

// Only a validated lowercase hex transaction ID can enter the HTML. The
// relative action preserves the public prefix while dropping the query string.
fn join_form(id: &str, invalid_key: bool) -> Response {
    let notice = if invalid_key {
        "<p>入组密钥无效，请重试。</p>"
    } else {
        ""
    };
    let mut response = page(
        if invalid_key {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::OK
        },
        &format!(
            r#"{notice}<p>仅为你刚刚在 JBots 中发起的登录输入密钥，不要转发此页面链接。</p>
<form action="join" method="post" autocomplete="off">
<input type="hidden" name="transactionId" value="{id}">
<label>入组密钥 <input type="password" name="key" minlength="64" maxlength="64" autocomplete="off" spellcheck="false" required></label>
<button type="submit">申请入组</button></form>"#
        ),
    );
    // Send at most the origin, never the query. `no-referrer` on a form page
    // can make browsers send Origin: null for the same-origin navigation POST.
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin"),
    );
    response
}

fn unavailable() -> Response {
    page(
        StatusCode::GONE,
        "<p>入组申请已提交或已失效。请返回 JBots 查看状态；如已过期，请重新发起登录。</p>",
    )
}

fn service_unavailable() -> Response {
    page(
        StatusCode::INTERNAL_SERVER_ERROR,
        "<p>入组服务暂不可用，请稍后重试。</p>",
    )
}

async fn join_page(
    State(state): State<Identity>,
    query: Result<Query<JoinPage>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return page(
            StatusCode::BAD_REQUEST,
            "<p>入组链接无效，请从 JBots 重新打开。</p>",
        );
    };
    let id = query.transaction_id;
    if !is_hex(&id, 64) {
        return page(
            StatusCode::BAD_REQUEST,
            "<p>入组链接无效，请从 JBots 重新打开。</p>",
        );
    }
    match store::join_available(&state.db, &id).await {
        Ok(true) => join_form(&id, false),
        Ok(false) => unavailable(),
        Err(_) => service_unavailable(),
    }
}

async fn join(
    State(state): State<Identity>,
    headers: HeaderMap,
    body: Result<Form<JoinForm>, FormRejection>,
) -> Response {
    if headers.get(header::ORIGIN) != state.origin.as_ref() {
        return page(
            StatusCode::FORBIDDEN,
            "<p>请从 JBots 打开的入组页面提交。</p>",
        );
    }
    let Form(body) = match body {
        Ok(body) => body,
        Err(error) => return page(error.status(), "<p>入组请求格式无效。</p>"),
    };
    let id = body.transaction_id;
    if !is_hex(&id, 64) {
        return page(
            StatusCode::BAD_REQUEST,
            "<p>入组编号无效，请从 JBots 重新打开。</p>",
        );
    }
    if !is_hex(&body.key, 64) {
        return join_form(&id, true);
    }
    match store::join(&state.db, &id, &body.key).await {
        Ok(store::Join::InvalidKey) => join_form(&id, true),
        Ok(store::Join::Unavailable) => unavailable(),
        Ok(store::Join::Pending) => page(
            StatusCode::OK,
            &format!(
                "<p>请将以下申请编号交给管理员确认，然后返回 JBots。</p><p><code>{id}</code></p>"
            ),
        ),
        Ok(store::Join::Approved) => page(
            StatusCode::OK,
            &format!(
                "<p>入组已批准，请返回 JBots 完成登录。</p><p>设备授权编号：<code>{id}</code></p>"
            ),
        ),
        Err(_) => service_unavailable(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RefreshRequest {
    refresh_token: String,
}

async fn refresh(
    State(state): State<Identity>,
    body: Result<Json<RefreshRequest>, JsonRejection>,
) -> ApiResult<Json<store::Tokens>> {
    let Json(body) = body.map_err(|error| ApiError(error.status()))?;
    if !is_hex(&body.refresh_token, 64) {
        return Err(ApiError(StatusCode::UNAUTHORIZED));
    }
    Ok(Json(
        store::refresh(&state.db, &body.refresh_token)
            .await?
            .ok_or(ApiError(StatusCode::UNAUTHORIZED))?,
    ))
}

fn bearer(headers: &HeaderMap) -> ApiResult<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let unauthorized = || ApiError(StatusCode::UNAUTHORIZED);
    let value = values
        .next()
        .and_then(|value| value.to_str().ok())
        .ok_or_else(unauthorized)?;
    let (scheme, token) = value.split_once(' ').ok_or_else(unauthorized)?;
    if values.next().is_some() || !scheme.eq_ignore_ascii_case("bearer") || !is_hex(token, 64) {
        return Err(unauthorized());
    }
    Ok(token)
}

async fn me(State(state): State<Identity>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let id = store::verified_group(&state.db, bearer(&headers)?)
        .await
        .map_err(ApiError)?;
    let short_id: String = id
        .strip_prefix("jbots-")
        .unwrap_or(&id)
        .chars()
        .take(8)
        .collect();
    Ok(Json(json!({
        "user": {"accountId": id, "githubId": 0, "login": format!("JBots-{short_id}"), "avatarUrl": ""},
        "isAdmin": false
    })))
}

async fn logout(State(state): State<Identity>, headers: HeaderMap) -> ApiResult<StatusCode> {
    if store::logout(&state.db, bearer(&headers)?).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError(StatusCode::UNAUTHORIZED))
    }
}
