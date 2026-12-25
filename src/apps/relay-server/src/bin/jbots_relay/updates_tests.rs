use super::{with_routes, VERSION_HEADER};
use axum::{
    body::{to_bytes, Body},
    http::{header, request::Builder, Request, StatusCode},
    response::Response,
    Router,
};
use hyper::service::Service;
use hyper_util::service::TowerToHyperService;
use openbitfun_relay_service::{build_nas_router, db, jbots_admin};
use serde_json::{json, Value};
use std::sync::Arc;

const CHECK: &str = "/admin/api/updates/check";
const DOWNLOAD: &str = "/admin/api/updates/download";
const GROUPS: &str = "/admin/api/groups";
const HOST: &str = "nas.example.test:19731";
const ORIGIN: &str = "http://nas.example.test:19731";
const PASSWORD: &str = "test operator password";

fn post(path: &str, origin: &str) -> Builder {
    Request::post(path)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, origin)
        .header("x-jbots-admin", "1")
        .header(header::CONTENT_TYPE, "application/json")
}

async fn send(app: &Router, request: Builder, body: Value, status: StatusCode) -> Response {
    let response = TowerToHyperService::new(app.clone())
        .call(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), status);
    response
}

async fn session(app: &Router) -> String {
    let login = send(
        app,
        post("/admin/api/login", ORIGIN),
        json!({"username": "operator", "password": PASSWORD}),
        StatusCode::OK,
    )
    .await;
    login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn admin_update_checks_require_same_origin_and_a_live_admin_session() {
    let temp = tempfile::tempdir().unwrap();
    let console = |identity, version| {
        Router::new().nest(
            "/admin/api",
            with_routes(
                jbots_admin::Admin::new("operator".into(), PASSWORD).unwrap(),
                identity,
                temp.path().to_owned(),
                version,
            ),
        )
    };
    // No catalog/network access for the authenticated POST case regardless of build-time configuration.
    let check_db = temp.path().join("unused-for-auth.sqlite");
    let app = console(check_db.clone(), None);
    let shown = console(temp.path().join("identity.sqlite"), Some("2.0.16"));
    let denied = send(
        &app,
        post(CHECK, ORIGIN).header(header::AUTHORIZATION, "Bearer device-token"),
        json!({}),
        StatusCode::UNAUTHORIZED,
    )
    .await;
    assert_eq!(denied.headers()[header::CACHE_CONTROL], "no-store");
    assert!(!send(
        &shown,
        Request::get(GROUPS),
        Value::Null,
        StatusCode::UNAUTHORIZED
    )
    .await
    .headers()
    .contains_key(VERSION_HEADER));

    let cookie = session(&app).await;
    let cookie = cookie.as_str();
    let groups = send(
        &shown,
        Request::get(GROUPS).header(header::COOKIE, session(&shown).await),
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert_eq!(groups.headers()[VERSION_HEADER], "2.0.16");

    for request in [
        post(CHECK, "http://other.example.test").header(header::COOKIE, cookie),
        Request::post(CHECK)
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, cookie),
    ] {
        send(&app, request, json!({}), StatusCode::FORBIDDEN).await;
    }
    send(
        &app,
        Request::get(CHECK).header(header::COOKIE, cookie),
        Value::Null,
        StatusCode::METHOD_NOT_ALLOWED,
    )
    .await;

    let download = || post(DOWNLOAD, ORIGIN).header(header::COOKIE, cookie);
    send(
        &app,
        post(DOWNLOAD, ORIGIN),
        json!({}),
        StatusCode::UNAUTHORIZED,
    )
    .await;
    send(
        &app,
        post(DOWNLOAD, "http://other.example.test").header(header::COOKIE, cookie),
        json!({}),
        StatusCode::FORBIDDEN,
    )
    .await;
    send(&app, download(), json!({}), StatusCode::BAD_REQUEST).await;
    send(
        &app,
        download(),
        json!({"url":"not-a-package"}),
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await;
    send(
        &app,
        Request::get(DOWNLOAD).header(header::COOKIE, cookie),
        Value::Null,
        StatusCode::METHOD_NOT_ALLOWED,
    )
    .await;
    let check = || post(CHECK, ORIGIN).header(header::COOKIE, cookie);
    let result = send(&app, check(), json!({}), StatusCode::OK).await;
    assert_eq!(result.headers()[header::CACHE_CONTROL], "no-store");
    let body = to_bytes(result.into_body(), 4096).await.unwrap();
    let report: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(report["status"], "failed");
    assert!(report["url"].is_null());
    assert!(report["checkedAt"].is_null());
    assert!(report["error"].as_str().is_some());

    send(
        &app,
        post("/admin/api/logout", ORIGIN).header(header::COOKIE, cookie),
        json!({}),
        StatusCode::OK,
    )
    .await;
    send(&app, check(), json!({}), StatusCode::UNAUTHORIZED).await;
    assert!(
        !check_db.exists(),
        "update auth must not query the account list"
    );
}

#[tokio::test]
async fn relay_router_does_not_expose_admin_update_check() {
    let temp = tempfile::tempdir().unwrap();
    let directory_path = temp.path().join("directory.sqlite");
    let directory = Arc::new(db::connect(directory_path.to_str().unwrap()).await.unwrap());
    let relay = build_nas_router(
        &temp.path().join("identity.sqlite"),
        directory,
        [7; 32],
        "2.0.16",
        19732,
    )
    .await
    .unwrap();
    for path in [CHECK, DOWNLOAD] {
        send(&relay, post(path, ORIGIN), json!({}), StatusCode::NOT_FOUND).await;
    }
}

#[tokio::test]
async fn update_download_keeps_lease_until_end_or_disconnect() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.fpk");
    let data = vec![42u8; 128 * 1024 + 1];
    std::fs::write(&path, &data).unwrap();
    let lease = Arc::new(());
    for cancel in [false, true] {
        let response = jbots_admin::stream_verified_package(&path, lease.clone())
            .await
            .unwrap();
        assert_eq!(Arc::strong_count(&lease), 2);
        assert_eq!(
            response.headers()[header::CONTENT_LENGTH].to_str().unwrap(),
            data.len().to_string()
        );
        if cancel {
            drop(response);
        } else {
            let bytes = to_bytes(response.into_body(), data.len()).await.unwrap();
            assert_eq!(bytes.as_ref(), data.as_slice());
        }
        assert_eq!(Arc::strong_count(&lease), 1);
    }
}
