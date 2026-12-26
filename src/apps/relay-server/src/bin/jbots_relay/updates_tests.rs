use super::{with_routes, VERSION_HEADER};
use axum::{
    body::Body,
    http::{header, request::Builder, Request, StatusCode},
    response::Response,
    Router,
};
use hyper::service::Service;
use hyper_util::service::TowerToHyperService;
use openbitfun_relay_service::{build_nas_router, db};
use serde_json::{json, Value};
use std::sync::Arc;

const CHECK: &str = "/app/jbots-relay/api/updates/check";
const DOWNLOAD: &str = "/app/jbots-relay/api/updates/download";
const GROUPS: &str = "/app/jbots-relay/api/groups";
const HOST: &str = "nas.example.test:19731";
const ORIGIN: &str = "http://nas.example.test:19731";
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

fn admin(request: Builder) -> Builder {
    request
        .header("x-trim-userid", "1")
        .header("x-trim-isadmin", "true")
}

#[tokio::test]
#[cfg(unix)]
async fn admin_update_checks_require_same_origin_and_gateway_identity() {
    let temp = tempfile::tempdir().unwrap();
    super::super::gateway::initialize(temp.path())
        .await
        .unwrap();
    let console = |identity, version| {
        Router::new().nest(
            "/app/jbots-relay/api",
            with_routes(35730, identity, version).unwrap(),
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

    let groups = send(
        &shown,
        admin(Request::get(GROUPS)),
        Value::Null,
        StatusCode::OK,
    )
    .await;
    assert_eq!(groups.headers()[VERSION_HEADER], "2.0.16");

    for request in [
        admin(post(CHECK, "http://other.example.test")),
        Request::post(CHECK)
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN)
            .header("x-trim-userid", "1")
            .header("x-trim-isadmin", "true"),
    ] {
        send(&app, request, json!({}), StatusCode::PRECONDITION_REQUIRED).await;
    }
    send(
        &app,
        admin(Request::get(CHECK)),
        Value::Null,
        StatusCode::METHOD_NOT_ALLOWED,
    )
    .await;

    send(
        &app,
        admin(post(DOWNLOAD, ORIGIN)),
        json!({}),
        StatusCode::NOT_FOUND,
    )
    .await;
    send(
        &app,
        admin(post(CHECK, ORIGIN)),
        json!({}),
        StatusCode::BAD_REQUEST,
    )
    .await;
    let result = send(
        &app,
        admin(post(CHECK, ORIGIN)),
        json!({"manual":true}),
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await;
    assert_eq!(result.headers()[header::CACHE_CONTROL], "no-store");

    send(
        &app,
        post(CHECK, ORIGIN),
        json!({}),
        StatusCode::UNAUTHORIZED,
    )
    .await;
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
        send(
            &relay,
            admin(post(path, ORIGIN)),
            json!({}),
            StatusCode::NOT_FOUND,
        )
        .await;
    }
}
