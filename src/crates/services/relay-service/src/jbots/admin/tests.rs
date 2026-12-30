use super::{admin_routes, nas_router, router, Admin, Service, COOKIE};
use crate::{build_jbots_router, db, jbots, mesh_issuer::MeshIssuerConfig};
use axum::{
    body::{to_bytes, Body},
    http::{header, request::Builder, HeaderValue, Request, StatusCode},
    response::Response,
    Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::{rngs::OsRng, RngCore};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

const ORIGIN: &str = "https://jbots.example.test";
const GROUPS: &str = "/admin/api/groups";
const POLL: &str = "/account/auth/desktop/poll";
const OK: StatusCode = StatusCode::OK;
const DENIED: StatusCode = StatusCode::UNAUTHORIZED;

async fn send(app: &Router, request: Builder, body: Body, expected: StatusCode) -> Response {
    let request = request.body(body).expect("valid test request");
    let path = request.uri().path().to_owned();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), expected, "{path}");
    response
}

async fn post(app: &Router, request: Builder, data: &Value, expected: StatusCode) -> Response {
    send(
        app,
        request.header(header::CONTENT_TYPE, "application/json"),
        Body::from(data.to_string()),
        expected,
    )
    .await
}

async fn read_json(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 8192)
        .await
        .ok()
        .expect("read response body");
    serde_json::from_slice(&bytes)
        .ok()
        .expect("expected JSON response")
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field]
        .as_str()
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| panic!("missing or empty {field}"))
}

fn admin_post(path: &str) -> Builder {
    Request::post(path)
        .header(header::ORIGIN, ORIGIN)
        .header("x-jbots-admin", "1")
}

fn set_cookie(response: &Response) -> &str {
    response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("expected Set-Cookie header")
}

fn sensitive_header(text: &str) -> HeaderValue {
    let mut value = HeaderValue::from_str(text)
        .ok()
        .expect("valid header value");
    value.set_sensitive(true);
    value
}

#[tokio::test]
async fn admin_session_controls_device_enrollment_and_revocation() {
    let temp = tempfile::tempdir().unwrap();
    let identity = temp.path().join("identity.sqlite");
    let directory = temp.path().join("directory.sqlite");
    let mut random = [0; 32];
    OsRng.fill_bytes(&mut random);
    let password = URL_SAFE_NO_PAD.encode(random);
    let username = "test-operator";
    let admin = Admin::new(username.to_owned(), &password).expect("create test admin");
    let app = build_jbots_router(
        ORIGIN,
        &identity,
        Arc::new(db::connect(directory.to_str().unwrap()).await.unwrap()),
        MeshIssuerConfig {
            key: [42; 32],
            peers: vec!["tcp://127.0.0.1:11010".into()],
            easytier_version: "2.7.2".into(),
        },
        "test",
    )
    .await
    .unwrap()
    .nest(
        "/admin",
        Router::new().nest("/api", router(admin, identity, ORIGIN.to_owned())),
    );

    send(&app, Request::get(GROUPS), Body::empty(), DENIED).await;
    let create = json!({"name": "Test account", "approvalRequired": true});
    post(&app, admin_post("/admin/api/create"), &create, DENIED).await;

    let login = post(
        &app,
        admin_post("/admin/api/login"),
        &json!({"username": username, "password": password}),
        OK,
    )
    .await;
    let mut parts = set_cookie(&login).split("; ");
    let pair = parts.next().expect("expected login cookie");
    let session = pair.strip_prefix(COOKIE).expect("expected admin cookie");
    assert!(
        session.len() == 64 && session.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid admin cookie token"
    );
    let attributes: Vec<_> = parts.collect();
    for attr in ["Path=/", "Secure", "HttpOnly", "SameSite=Strict"] {
        assert!(
            attributes.contains(&attr),
            "missing cookie attribute {attr}"
        );
    }
    let cookie = sensitive_header(pair);
    let authenticated = |request: Builder| request.header(header::COOKIE, cookie.clone());
    post(
        &app,
        authenticated(admin_post("/admin/api/binding")),
        &json!({"password": "test binding"}),
        StatusCode::NOT_FOUND,
    )
    .await;

    let created = read_json(
        post(
            &app,
            authenticated(admin_post("/admin/api/create")),
            &create,
            OK,
        )
        .await,
    )
    .await;
    let group = text(&created, "id");
    let key = text(&created, "key");
    let enrollment = read_json(
        post(
            &app,
            Request::post("/account/auth/access-key"),
            &json!({"accessKey": key, "deviceName": "Test device"}),
            OK,
        )
        .await,
    )
    .await;
    let id = text(&enrollment, "transactionId");
    let ticket = json!({
        "transactionId": id,
        "transactionSecret": text(&enrollment, "transactionSecret"),
    });
    let pending = read_json(post(&app, Request::post(POLL), &ticket, OK).await).await;
    assert!(
        pending == json!({"status": "pending", "tokens": null}),
        "device must not receive tokens before approval"
    );
    let groups =
        read_json(send(&app, authenticated(Request::get(GROUPS)), Body::empty(), OK).await).await;
    assert!(
        groups
            == json!({"groups": [{
                "id": group, "name": "Test account", "enabled": true, "approvalRequired": true, "hasBinding": false,
                "devices": [], "pending": [{"id": id, "name": "Test device"}]
            }]}),
        "admin list must show the pending request without credentials"
    );

    let change = json!({"group": group, "request": id});
    post(
        &app,
        authenticated(admin_post("/admin/api/approve")),
        &change,
        OK,
    )
    .await;
    let approved = read_json(post(&app, Request::post(POLL), &ticket, OK).await).await;
    assert!(
        approved["status"] == "authorized",
        "approval did not authorize device"
    );
    let access = text(&approved["tokens"], "accessToken");
    let refresh = text(&approved["tokens"], "refreshToken");
    let bearer = sensitive_header(&format!("Bearer {access}"));
    let me = || Request::get("/account/me").header(header::AUTHORIZATION, bearer.clone());
    let account = read_json(send(&app, me(), Body::empty(), OK).await).await;
    assert!(
        account["user"]["accountId"].as_str() == Some(group),
        "device was authorized for the wrong account"
    );

    post(
        &app,
        authenticated(admin_post("/admin/api/revoke")),
        &change,
        OK,
    )
    .await;
    send(&app, me(), Body::empty(), DENIED).await;
    post(
        &app,
        Request::post("/account/auth/refresh"),
        &json!({"refreshToken": refresh}),
        DENIED,
    )
    .await;

    let logout = send(
        &app,
        authenticated(admin_post("/admin/api/logout")),
        Body::empty(),
        OK,
    )
    .await;
    let mut cleared = set_cookie(&logout).split("; ");
    assert!(
        cleared.next() == Some(COOKIE) && cleared.any(|attr| attr == "Max-Age=0"),
        "logout must clear the admin cookie"
    );
    send(
        &app,
        authenticated(Request::get(GROUPS)),
        Body::empty(),
        DENIED,
    )
    .await;
}

const NAS_HOST: &str = "nas.example.test:19731";
const NAS_ORIGIN: &str = "http://nas.example.test:19731";
const BINDING: &str = "/admin/api/binding";
const NAS_ADMIN_PASSWORD: &str = "test operator password";

fn nas_post(path: &str) -> Builder {
    Request::post(path)
        .header(header::HOST, NAS_HOST)
        .header(header::ORIGIN, NAS_ORIGIN)
        .header("x-jbots-admin", "1")
}

fn nas_admin() -> Admin {
    Admin::new("test-operator".into(), NAS_ADMIN_PASSWORD).unwrap()
}

async fn nas_session(app: &Router) -> HeaderValue {
    let login = post(
        app,
        nas_post("/admin/api/login"),
        &json!({"username": "test-operator", "password": NAS_ADMIN_PASSWORD}),
        OK,
    )
    .await;
    let cookie = set_cookie(&login);
    assert!(
        cookie.starts_with(super::NAS_COOKIE)
            && cookie.contains("Path=/admin/api/")
            && !cookie.contains("Secure")
    );
    sensitive_header(set_cookie(&login).split(';').next().unwrap())
}

#[tokio::test]
async fn nas_groups_keep_same_named_devices_distinct_after_rename_and_removal() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("identity.sqlite");
    let (group, _) = jbots::admin_create(&path, "Home", false).await.unwrap();
    let identity = jbots::open_pool(&path).await.unwrap();
    let dir = temp.path().join("directory.sqlite");
    let directory = db::connect(dir.to_str().unwrap()).await.unwrap();
    jbots::enrollment::initialize(&directory).await.unwrap();
    db::UserRow::upsert_verified(&directory, &group, "Home")
        .await
        .unwrap();
    let first = "1".repeat(64);
    let second = "2".repeat(64);
    for (id, machine, kind) in [
        (&first, "desk", db::DEVICE_KIND_DESKTOP),
        (&second, "phone", db::DEVICE_KIND_MOBILE),
    ] {
        sqlx::query(
            "INSERT INTO devices(id,group_id,name,access_hash,refresh_hash,access_expires_at,refresh_expires_at)
             VALUES(?,?,'Computer',randomblob(32),randomblob(32),unixepoch()+900,unixepoch()+3600)",
        )
        .bind(id)
        .bind(&group)
        .execute(&identity)
        .await
        .unwrap();
        db::DeviceRow::upsert(&directory, machine, &group, "Computer", Some(kind), None)
            .await
            .unwrap();
        jbots::enrollment::associate(&directory, &group, machine, id, None, None, None)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE devices SET device_os='Android',device_os_version='15' WHERE user_id=? AND device_id='phone'")
        .bind(&group)
        .execute(&directory)
        .await
        .unwrap();
    // Model an existing mapped directory before the relay adds the new column.
    sqlx::query("ALTER TABLE jbots_enrollments DROP COLUMN device_form_factor")
        .execute(&directory)
        .await
        .unwrap();
    sqlx::query("ALTER TABLE jbots_enrollments DROP COLUMN client_version_code")
        .execute(&directory)
        .await
        .unwrap();
    let app = Router::new().nest("/admin/api", nas_router(nas_admin(), path));
    let cookie = nas_session(&app).await;
    let groups = || Request::get(GROUPS).header(header::COOKIE, cookie.clone());
    let before = read_json(send(&app, groups(), Body::empty(), OK).await).await;
    let devices = &before["groups"][0]["devices"];
    assert_eq!(devices[0]["id"], first);
    assert_eq!(devices[1]["id"], second);
    assert_eq!(devices[0]["deviceKind"], "desktop");
    assert_eq!(devices[1]["deviceKind"], "mobile");
    assert_eq!(devices[1]["os"], "Android 15");
    assert!(devices[1]["online"].is_null());
    assert!(devices[1].get("device_form_factor").is_none());
    assert!(devices[1].get("versionCode").is_none());
    jbots::enrollment::initialize(&directory).await.unwrap();
    let auth = db::AuthToken::create(&directory, &group, "phone")
        .await
        .unwrap();
    // A controller must not expose even a positive, fresh host report.
    jbots::enrollment::observe(
        &identity,
        &directory,
        &auth,
        Some(true),
        &Default::default(),
    )
    .await
    .unwrap();
    let headers = axum::http::HeaderMap::from_iter([
        (
            header::HeaderName::from_static("x-jbots-device-form-factor"),
            "phone".parse().unwrap(),
        ),
        (
            header::HeaderName::from_static("x-jbots-client-version"),
            "2.0.7".parse().unwrap(),
        ),
        (
            header::HeaderName::from_static("x-jbots-client-version-code"),
            "9007199254740993".parse().unwrap(),
        ),
    ]);
    jbots::enrollment::observe_management(&directory, &auth, &second, &headers)
        .await
        .unwrap();
    jbots::enrollment::initialize(&directory).await.unwrap();
    jbots::enrollment::associate(&directory, &group, "phone", &second, None, None, None)
        .await
        .unwrap();
    sqlx::query("UPDATE devices SET device_alias='Study' WHERE user_id=? AND device_id='phone'")
        .bind(&group)
        .execute(&directory)
        .await
        .unwrap();
    let after = read_json(send(&app, groups(), Body::empty(), OK).await).await;
    let renamed = &after["groups"][0]["devices"];
    assert_eq!(renamed[0], devices[0]);
    assert_eq!(renamed[1]["name"], "Study");
    assert_eq!(renamed[1]["online"], true);
    assert_eq!(renamed[1]["device_form_factor"], "phone");
    assert!(renamed[1]["remoteControlAllowed"].is_null());
    sqlx::query("UPDATE devices SET device_alias=NULL WHERE user_id=? AND device_id='phone'")
        .bind(&group)
        .execute(&directory)
        .await
        .unwrap();
    sqlx::query("UPDATE jbots_enrollments SET last_poll=1 WHERE user_id=? AND device_id='phone'")
        .bind(&group)
        .execute(&directory)
        .await
        .unwrap();
    let cleared = read_json(send(&app, groups(), Body::empty(), OK).await).await;
    let phone = &cleared["groups"][0]["devices"][1];
    assert_eq!(phone["name"], "Computer");
    assert_eq!(phone["online"], false);
    assert_eq!(phone["os"], "Android 15");
    assert_eq!(phone["device_form_factor"], "phone");
    assert_eq!(phone["version"], "2.0.7");
    assert_eq!(phone["versionCode"], "9007199254740993");
    post(
        &app,
        nas_post("/admin/api/revoke").header(header::COOKIE, cookie.clone()),
        &json!({"group":group, "request":second}),
        OK,
    )
    .await;
    let final_list = read_json(send(&app, groups(), Body::empty(), OK).await).await;
    assert_eq!(final_list["groups"][0]["devices"], json!([devices[0]]));
    let rows = db::DeviceRow::list_by_user(&directory, &group)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].device_id, "desk");
}

#[tokio::test]
async fn nas_binding_is_guarded_and_only_nas_operations_are_exposed() {
    let temp = tempfile::tempdir().unwrap();
    let app = Router::new().nest(
        "/admin/api",
        nas_router(nas_admin(), temp.path().join("identity.sqlite")),
    );
    let input = json!({"password": "测试绑定密码"});
    post(&app, nas_post(BINDING), &input, DENIED).await;
    let cookie = nas_session(&app).await;
    let authenticated = |request: Builder| request.header(header::COOKIE, cookie.clone());
    let change_binding = || authenticated(nas_post(BINDING));
    let groups = || authenticated(Request::get(GROUPS));

    for path in ["create", "update", "rotate", "approve"] {
        post(
            &app,
            authenticated(nas_post(&format!("/admin/api/{path}"))),
            &json!({}),
            StatusCode::NOT_FOUND,
        )
        .await;
    }
    let revoke = "/admin/api/revoke";
    post(&app, nas_post(revoke), &json!({}), DENIED).await;
    post(
        &app,
        authenticated(nas_post(revoke)),
        &json!({}),
        StatusCode::BAD_REQUEST,
    )
    .await;

    let mutation = || authenticated(Request::post(BINDING).header(header::HOST, NAS_HOST));
    for request in [
        mutation()
            .header(header::ORIGIN, ORIGIN)
            .header("x-jbots-admin", "1"),
        mutation().header(header::ORIGIN, NAS_ORIGIN),
    ] {
        post(&app, request, &input, StatusCode::FORBIDDEN).await;
    }
    for password in [
        "密".repeat(5),
        "密".repeat(257),
        "valid\ntext".into(),
        "valid\rtext".into(),
    ] {
        post(
            &app,
            change_binding(),
            &json!({"password": password}),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let password = "test password";
    let group = "jbots-00000000000000000000000000000000";
    for payload in [
        json!({"create": true, "group": group, "password": password}),
        json!({"create": false, "password": password}),
        json!({"create": false, "group": group, "password": password}),
        json!({"create": null, "password": password}),
        json!({"create": "true", "password": password}),
        json!({"create": true, "name": null, "password": password}),
        json!({"group": group, "name": "Unexpected name", "password": password}),
        json!({"group": null, "password": password}),
        json!({"name": "Missing create", "password": password}),
        json!({"password": password, "extra": true}),
        json!({"create": true}),
        json!([password]),
    ] {
        post(&app, change_binding(), &payload, StatusCode::BAD_REQUEST).await;
    }
    post(
        &app,
        change_binding(),
        &json!({"password": "x".repeat(2048)}),
        StatusCode::PAYLOAD_TOO_LARGE,
    )
    .await;
    let before = read_json(send(&app, groups(), Body::empty(), OK).await).await;
    assert_eq!(before, json!({"groups": []}));

    let mut group_id = None;
    for payload in [input, json!({"password": "密".repeat(256)})] {
        let response = post(&app, change_binding(), &payload, OK).await;
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(read_json(response).await, json!({}));
        let result = read_json(send(&app, groups(), Body::empty(), OK).await).await;
        assert_eq!(result["groups"].as_array().unwrap().len(), 1);
        let id = text(&result["groups"][0], "id");
        assert_eq!(group_id.get_or_insert_with(|| id.to_owned()).as_str(), id);
    }

    send(
        &app,
        authenticated(nas_post("/admin/api/logout")),
        Body::empty(),
        OK,
    )
    .await;
    post(
        &app,
        change_binding(),
        &json!({"password": "next password"}),
        DENIED,
    )
    .await;
}

#[tokio::test]
async fn nas_binding_creates_and_updates_specific_groups() {
    let temp = tempfile::tempdir().unwrap();
    let app = Router::new().nest(
        "/admin/api",
        nas_router(nas_admin(), temp.path().join("identity.sqlite")),
    );
    let cookie = nas_session(&app).await;
    let binding = || nas_post(BINDING).header(header::COOKIE, cookie.clone());
    let groups = || Request::get(GROUPS).header(header::COOKIE, cookie.clone());
    let first = "a1234567";
    let second = "87654321";
    let replacement = "replacement binding password";
    let invalid = StatusCode::BAD_REQUEST;

    let result = post(
        &app,
        binding(),
        &json!({"create": true, "name": "Named group", "password": first}),
        OK,
    )
    .await;
    assert_eq!(result.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(read_json(result).await, json!({}));
    post(
        &app,
        binding(),
        &json!({"create": true, "password": second}),
        OK,
    )
    .await;
    let before = read_json(send(&app, groups(), Body::empty(), OK).await).await;
    let rows = before["groups"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let named = rows
        .iter()
        .find(|row| row["name"] == "Named group")
        .unwrap();
    let group = text(named, "id");
    assert_eq!(named["canReveal"], true);
    assert!(named.get("password").is_none());
    let reveal = || nas_post("/admin/api/reveal").header(header::COOKIE, cookie.clone());
    let credentials = json!({"group":group});
    post(&app, nas_post("/admin/api/reveal"), &credentials, DENIED).await;
    post(
        &app,
        Request::post("/admin/api/reveal")
            .header(header::HOST, NAS_HOST)
            .header(header::COOKIE, cookie.clone())
            .header(header::ORIGIN, ORIGIN)
            .header("x-jbots-admin", "1"),
        &credentials,
        StatusCode::FORBIDDEN,
    )
    .await;
    let reply = post(&app, reveal(), &credentials, OK).await;
    assert_eq!(reply.headers()[header::CACHE_CONTROL], "no-store");
    assert!(read_json(reply).await["password"] == first);
    assert_eq!(named["number"], 1);
    assert!(named["createdAt"].as_i64().is_some());
    let remark = || nas_post("/admin/api/remark").header(header::COOKIE, cookie.clone());
    for name in [" 家庭 ", "", "Named group"] {
        post(&app, remark(), &json!({"group":group,"name":name}), OK).await;
        let updated = read_json(send(&app, groups(), Body::empty(), OK).await).await;
        assert_eq!(updated["groups"][0]["name"], name.trim());
        assert_eq!(updated["groups"][1], rows[1]);
    }

    post(
        &app,
        binding(),
        &json!({"create": true, "name": "长".repeat(81), "password": replacement}),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    for duplicate in [
        json!({"create": true, "password": first}),
        json!({"group": group, "password": first}),
        json!({"group": group, "password": second}),
    ] {
        post(&app, binding(), &duplicate, StatusCode::CONFLICT).await;
    }
    for rejected in [
        json!({"create": true, "group": group, "password": replacement}),
        json!({"group": "jbots-00000000000000000000000000000000", "password": replacement}),
    ] {
        post(&app, binding(), &rejected, invalid).await;
    }
    assert_eq!(
        read_json(send(&app, groups(), Body::empty(), OK).await).await,
        before
    );

    let result = post(
        &app,
        binding(),
        &json!({"group": group, "password": replacement}),
        OK,
    )
    .await;
    assert_eq!(read_json(result).await, json!({}));
    post(
        &app,
        binding(),
        &json!({"create": true, "password": replacement}),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(
        read_json(send(&app, groups(), Body::empty(), OK).await).await,
        before
    );
    assert!(
        read_json(post(&app, reveal(), &credentials, OK).await).await["password"] == replacement
    );
    let remove = || nas_post("/admin/api/delete").header(header::COOKIE, cookie.clone());
    post(&app, remove(), &json!({"group":group}), OK).await;
    let after = read_json(send(&app, groups(), Body::empty(), OK).await).await;
    assert_eq!(after["groups"], json!([rows[1]]));
    post(&app, reveal(), &credentials, StatusCode::CONFLICT).await;
}

#[tokio::test]
async fn nas_binding_rejects_a_busy_writer_and_existing_multiple_groups() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("identity.sqlite");
    let (group, _) = jbots::admin_create(&path, "First account", false)
        .await
        .unwrap();
    jbots::admin_create(&path, "Second account", true)
        .await
        .unwrap();
    let before = jbots::admin_list(&path).await.unwrap();
    let state = Arc::new(Service::new(nas_admin(), path.clone(), None));
    let app = Router::new().nest("/admin/api", admin_routes(state.clone(), None));
    let cookie = nas_session(&app).await;
    let request = || nas_post(BINDING).header(header::COOKIE, cookie.clone());
    let password = "test binding password";
    let legacy = json!({"password": password});

    let slot = state.binding_update.try_acquire().unwrap();
    for payload in [
        &legacy,
        &json!({"create": true, "password": password}),
        &json!({"group": group, "password": password}),
    ] {
        let response = post(&app, request(), payload, StatusCode::TOO_MANY_REQUESTS).await;
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }
    drop(slot);
    post(&app, request(), &legacy, StatusCode::BAD_REQUEST).await;
    assert_eq!(jbots::admin_list(&path).await.unwrap(), before);
}

#[cfg(unix)]
fn gateway_key_file(path: &std::path::Path, mode: u32, bytes: &[u8]) {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

#[cfg(unix)]
#[test]
fn gateway_requires_a_private_regular_key_of_exact_length() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("identity.sqlite");
    let key = temp.path().join("gateway.key");
    let build = || super::gateway_router(path.clone(), 35730, None);
    assert!(build().is_err());
    gateway_key_file(&key, 0o600, &[42; 31]);
    assert!(build().is_err());
    std::fs::remove_file(&key).unwrap();
    gateway_key_file(&key, 0o600, &[42; 33]);
    assert!(build().is_err());
    std::fs::remove_file(&key).unwrap();
    gateway_key_file(&key, 0o600, &[42; 32]);
    assert!(build().is_ok());
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(build().is_err());
    let linked = key.with_extension("target");
    std::fs::rename(&key, &linked).unwrap();
    std::fs::set_permissions(&linked, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(linked, key).unwrap();
    assert!(build().is_err());
}

#[cfg(unix)]
fn gateway_admin(request: Builder) -> Builder {
    request
        .header("x-trim-userid", "42")
        .header("x-trim-isadmin", "true")
}

#[cfg(unix)]
#[tokio::test]
async fn gateway_requires_single_trusted_headers_and_guards_updates() {
    let temp = tempfile::tempdir().unwrap();
    gateway_key_file(&temp.path().join("gateway.key"), 0o600, &[42; 32]);
    let updates = Router::new().route(
        "/check",
        axum::routing::post(|| async { StatusCode::NO_CONTENT })
            .put(|| async { StatusCode::NO_CONTENT }),
    );
    let app =
        super::gateway_router(temp.path().join("identity.sqlite"), 35730, Some(updates)).unwrap();
    for id in ["0", "+1", "-1", "1, 2", "18446744073709551616"] {
        send(
            &app,
            Request::get("/gateway")
                .header("x-trim-userid", id)
                .header("x-trim-isadmin", "true"),
            Body::empty(),
            DENIED,
        )
        .await;
    }
    for request in [
        gateway_admin(Request::get("/gateway")).header("x-trim-userid", "42"),
        Request::get("/gateway"),
    ] {
        send(&app, request, Body::empty(), DENIED).await;
    }
    let forbidden = StatusCode::FORBIDDEN;
    let headers = gateway_admin(Request::get("/gateway"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(super::check_gateway_identity(headers.headers()), Ok(()));
    for request in [
        Request::get("/gateway").header("x-trim-userid", "42"),
        gateway_admin(Request::get("/gateway")).header("x-trim-isadmin", "true"),
        Request::get("/gateway")
            .header("x-trim-userid", "42")
            .header("x-trim-isadmin", "false"),
    ] {
        send(&app, request, Body::empty(), forbidden).await;
    }
    let response = send(
        &app,
        gateway_admin(Request::get("/gateway")),
        Body::empty(),
        OK,
    )
    .await;
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let mut info = read_json(response).await;
    let token = info["csrf"].take();
    let token = token.as_str().unwrap();
    assert_eq!(token.len(), 64);
    assert_eq!(
        info,
        json!({"port":35730,"migrationRequired":false,"csrf":null})
    );

    let blocked = StatusCode::PRECONDITION_REQUIRED;
    let update = || gateway_admin(Request::post("/updates/check"));
    let same_origin = || {
        update()
            .header(header::HOST, NAS_HOST)
            .header(header::ORIGIN, NAS_ORIGIN)
            .header("x-jbots-admin", "1")
    };
    send(&app, nas_post("/updates/check"), Body::empty(), DENIED).await;
    send(
        &app,
        gateway_admin(Request::put("/updates/check")),
        Body::empty(),
        StatusCode::METHOD_NOT_ALLOWED,
    )
    .await;
    for request in [
        same_origin().header(header::HOST, NAS_HOST),
        same_origin().header(header::ORIGIN, NAS_ORIGIN),
        same_origin().header("x-jbots-admin", "1"),
        update()
            .header(header::ORIGIN, NAS_ORIGIN)
            .header("x-jbots-admin", "1"),
        update()
            .header(header::HOST, NAS_HOST)
            .header(header::ORIGIN, NAS_ORIGIN),
        update()
            .header(header::HOST, NAS_HOST)
            .header("x-jbots-admin", "1"),
        update()
            .header(header::HOST, NAS_HOST)
            .header(header::ORIGIN, NAS_ORIGIN)
            .header("x-jbots-admin", "1, 1"),
    ] {
        send(&app, request, Body::empty(), blocked).await;
    }
    for origin in [
        "null",
        ORIGIN,
        "ftp://nas.example.test:19731",
        "http://nas.example.test:19731/",
        "http://nas.example.test:19732",
        "http://other.example.test:19731",
    ] {
        send(
            &app,
            update()
                .header(header::HOST, NAS_HOST)
                .header(header::ORIGIN, origin)
                .header("x-jbots-admin", "1"),
            Body::empty(),
            blocked,
        )
        .await;
    }
    for authority in [
        "user@nas.example.test:19731",
        "nas.example.test:19731/nested",
        "nas.example.test:65536",
    ] {
        send(
            &app,
            update()
                .header(header::HOST, authority)
                .header(header::ORIGIN, format!("https://{authority}"))
                .header("x-jbots-admin", "1"),
            Body::empty(),
            blocked,
        )
        .await;
    }
    let proxy = |value: &str| {
        update()
            .header(header::HOST, "localhost")
            .header(header::ORIGIN, NAS_ORIGIN)
            .header("x-jbots-admin", "1")
            .header("x-jbots-csrf", value)
    };
    send(&app, proxy(token), Body::empty(), StatusCode::NO_CONTENT).await;
    send(&app, proxy("wrong"), Body::empty(), blocked).await;
    send(
        &app,
        proxy(token).header("sec-fetch-site", "cross-site"),
        Body::empty(),
        blocked,
    )
    .await;
    for origin in [NAS_ORIGIN, "https://nas.example.test:19731"] {
        let response = send(
            &app,
            update()
                .header(header::HOST, NAS_HOST)
                .header(header::ORIGIN, origin)
                .header("x-jbots-admin", "1"),
            Body::empty(),
            StatusCode::NO_CONTENT,
        )
        .await;
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }
    for path in ["/login", "/logout"] {
        let response = send(
            &app,
            gateway_admin(nas_post(path)),
            Body::empty(),
            StatusCode::NOT_FOUND,
        )
        .await;
        assert!(!response.headers().contains_key(header::SET_COOKIE));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn gateway_migrates_legacy_binding_with_old_password_and_rate_limit() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("identity.sqlite");
    let key = temp.path().join("gateway.key");
    gateway_key_file(&key, 0o600, &[42; 32]);
    let admin = nas_admin();
    std::fs::write(
        path.with_file_name("admin.json"),
        serde_json::to_vec(&admin).unwrap(),
    )
    .unwrap();
    let old = super::legacy_key(&admin, NAS_ADMIN_PASSWORD).unwrap();
    let password = "binding password";
    let (group, _) = jbots::admin_create(&path, "Legacy account", false)
        .await
        .unwrap();
    jbots::save_protected(
        &path,
        Some(group.clone()),
        None,
        password.to_owned(),
        Some(&old),
    )
    .await
    .unwrap();
    let auth = super::Auth::Gateway {
        csrf: crate::jbots::new_issuer_seed().unwrap(),
        port: 35730,
        key: Arc::new(super::read_gateway_key(&key).unwrap()),
    };
    let state = Arc::new(Service::with_auth(auth, path));
    let app = admin_routes(state.clone(), None);
    let migration = || gateway_admin(nas_post("/migrate"));
    let info = || gateway_admin(Request::get("/gateway"));

    assert_eq!(
        read_json(send(&app, info(), Body::empty(), OK).await).await["migrationRequired"],
        true
    );
    let response = post(
        &app,
        gateway_admin(nas_post("/reveal")),
        &json!({"group":group}),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(
        read_json(response).await,
        json!({"migrationRequired": true})
    );

    let binding = || gateway_admin(nas_post("/binding"));
    let reveal = || gateway_admin(nas_post("/reveal"));
    post(
        &app,
        binding(),
        &json!({"create":true,"name":"Before migration","password":"new before migration"}),
        OK,
    )
    .await;
    let groups = read_json(
        send(
            &app,
            gateway_admin(Request::get("/groups")),
            Body::empty(),
            OK,
        )
        .await,
    )
    .await;
    let new = groups["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Before migration")
        .unwrap();
    let new_id = text(new, "id");
    assert_eq!(new["canReveal"], true);
    let new_password = "updated before migration";
    post(
        &app,
        binding(),
        &json!({"group":new_id,"password":new_password}),
        OK,
    )
    .await;
    let response = post(&app, reveal(), &json!({"group":new_id}), OK).await;
    assert_eq!(read_json(response).await["password"], new_password);
    assert_eq!(
        read_json(send(&app, info(), Body::empty(), OK).await).await["migrationRequired"],
        true
    );

    post(
        &app,
        migration(),
        &json!({"password":"wrong password"}),
        DENIED,
    )
    .await;
    state
        .attempts
        .lock()
        .unwrap()
        .resize(8, std::time::Instant::now());
    post(
        &app,
        migration(),
        &json!({"password":NAS_ADMIN_PASSWORD}),
        StatusCode::TOO_MANY_REQUESTS,
    )
    .await;
    state.attempts.lock().unwrap().clear();
    let response = post(
        &app,
        migration(),
        &json!({"password":NAS_ADMIN_PASSWORD}),
        StatusCode::NO_CONTENT,
    )
    .await;
    assert!(to_bytes(response.into_body(), 0).await.unwrap().is_empty());
    assert_eq!(
        read_json(send(&app, info(), Body::empty(), OK).await).await["migrationRequired"],
        false
    );
    let response = post(
        &app,
        gateway_admin(nas_post("/reveal")),
        &json!({"group":group}),
        OK,
    )
    .await;
    assert_eq!(read_json(response).await["password"], password);

    let response = post(&app, reveal(), &json!({"group":new_id}), OK).await;
    assert_eq!(read_json(response).await["password"], new_password);

    let rotated_password = "rotated gateway binding";
    post(
        &app,
        gateway_admin(nas_post("/binding")),
        &json!({"group":group,"password":rotated_password}),
        OK,
    )
    .await;
    let response = post(
        &app,
        gateway_admin(nas_post("/reveal")),
        &json!({"group":group}),
        OK,
    )
    .await;
    assert_eq!(read_json(response).await["password"], rotated_password);

    let new_password = "new gateway binding";
    post(
        &app,
        gateway_admin(nas_post("/binding")),
        &json!({"create":true,"name":"Gateway account","password":new_password}),
        OK,
    )
    .await;
    let groups = read_json(
        send(
            &app,
            gateway_admin(Request::get("/groups")),
            Body::empty(),
            OK,
        )
        .await,
    )
    .await;
    let new = groups["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["name"] == "Gateway account")
        .unwrap();
    assert_eq!(new["canReveal"], true);
    let response = post(
        &app,
        gateway_admin(nas_post("/reveal")),
        &json!({"group":text(new, "id")}),
        OK,
    )
    .await;
    assert_eq!(read_json(response).await["password"], new_password);
}
