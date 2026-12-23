use super::build_jbots_router;
use crate::{
    db, jbots,
    mesh_issuer::{MeshIssuerConfig, MESH_CREDENTIALS_PATH},
};
use axum::{
    body::{to_bytes, Body},
    http::{header, request::Builder, Request, StatusCode},
    response::Response,
    Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

const ORIGIN: &str = "https://jbots.example.test";
const OK: StatusCode = StatusCode::OK;
const DEVICES: &str = "/directory/api/devices";

async fn send(app: &Router, request: Builder, body: Body, status: StatusCode) -> Response {
    let request = request.body(body).unwrap();
    let route = request.uri().path().to_owned();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), status, "{route}");
    response
}

async fn read_json(response: Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap()
}

async fn post(app: &Router, request: Builder, body: Value, status: StatusCode) -> Value {
    let request = request.header(header::CONTENT_TYPE, "application/json");
    read_json(send(app, request, Body::from(body.to_string()), status).await).await
}

fn bearer(request: Builder, token: &str) -> Builder {
    request.header(header::AUTHORIZATION, format!("Bearer {token}"))
}

async fn join(app: &Router, key: &str) -> Value {
    let start = read_json(
        send(
            app,
            Request::post("/account/auth/desktop/start"),
            Body::empty(),
            OK,
        )
        .await,
    )
    .await;
    let id = start["transactionId"].as_str().unwrap();
    send(
        app,
        Request::post("/account/auth/join")
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded"),
        Body::from(format!("transactionId={id}&key={key}")),
        OK,
    )
    .await;
    json!({"transactionId": id, "transactionSecret": start["transactionSecret"]})
}

async fn poll(app: &Router, ticket: &Value) -> Value {
    post(
        app,
        Request::post("/account/auth/desktop/poll"),
        ticket.clone(),
        OK,
    )
    .await
}

async fn mesh(app: &Router, token: &str, device: &str, status: StatusCode) -> Value {
    post(
        app,
        bearer(Request::post(MESH_CREDENTIALS_PATH), token),
        json!({"deviceId": device}),
        status,
    )
    .await
}

#[tokio::test]
async fn group_enrollment_scopes_directory_and_mesh_issuance() {
    let temp = tempfile::tempdir().unwrap();
    let identity = temp.path().join("identity.sqlite");
    let directory = temp.path().join("directory.sqlite");
    let app = build_jbots_router(
        ORIGIN,
        &identity,
        Arc::new(db::connect(directory.to_str().unwrap()).await.unwrap()),
        MeshIssuerConfig {
            key: [42; 32],
            peers: vec!["tcp://127.0.0.1:11010".into()],
            easytier_version: "2.6.4".into(),
        },
        "test",
    )
    .await
    .unwrap();
    let (group_a, key_a) = jbots::create_group(&identity).await.unwrap();
    let (group_b, key_b) = jbots::create_group(&identity).await.unwrap();
    let a1 = poll(&app, &join(&app, &key_a).await).await;
    let b1 = poll(&app, &join(&app, &key_b).await).await;
    let ticket = join(&app, &key_a).await;
    let pending = poll(&app, &ticket).await;
    assert_eq!(pending["status"], "pending");
    assert!(pending["tokens"].is_null());
    let enrollment = ticket["transactionId"].as_str().unwrap();
    jbots::approve_join(&identity, &group_a, enrollment)
        .await
        .unwrap();
    let a2 = poll(&app, &ticket).await;

    let mut sessions = Vec::new();
    for (enrolled, device, group) in [
        (&a1, "a1", &group_a),
        (&a2, "a2", &group_a),
        (&b1, "b1", &group_b),
    ] {
        assert_eq!(enrolled["status"], "authorized", "{device}");
        let access = enrolled["tokens"]["accessToken"].as_str().unwrap();
        let login = post(
            &app,
            Request::post("/directory/api/auth/login"),
            json!({
                "access_token": access, "user_id": "untrusted", "device_id": device,
                "device_name": device, "device_kind": "desktop", "public_key": BASE64.encode([9u8; 32]),
                "request_id": uuid::Uuid::new_v4().to_string(),
            }),
            OK,
        )
        .await;
        assert_eq!(login["user_id"].as_str(), Some(group.as_str()));
        let issued = mesh(&app, access, device, OK).await;
        assert!(issued["joinToken"].as_str().is_some_and(|s| !s.is_empty()));
        sessions.push((access, login["token"].as_str().unwrap().to_owned(), issued));
    }

    for ((_, token, _), expected) in
        sessions
            .iter()
            .zip([&["a1", "a2"][..], &["a1", "a2"], &["b1"]])
    {
        let listed = read_json(
            send(
                &app,
                bearer(Request::get(DEVICES), token),
                Body::empty(),
                OK,
            )
            .await,
        )
        .await;
        let mut ids: Vec<_> = listed
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["device_id"].as_str().unwrap())
            .collect();
        ids.sort_unstable();
        assert_eq!(ids.as_slice(), expected);
    }
    let report = format!("{DEVICES}?remote_control_allowed=false&device_id=a1");
    send(
        &app,
        bearer(Request::get(report), &sessions[1].1),
        Body::empty(),
        OK,
    )
    .await;
    let listed = read_json(
        send(
            &app,
            bearer(Request::get(DEVICES), &sessions[0].1),
            Body::empty(),
            OK,
        )
        .await,
    )
    .await;
    let rows = listed.as_array().unwrap();
    let a1 = rows.iter().find(|row| row["device_id"] == "a1").unwrap();
    let a2 = rows.iter().find(|row| row["device_id"] == "a2").unwrap();
    assert!(a1.get("remote_control_allowed").is_none());
    assert_eq!(a2["remote_control_allowed"], false);
    assert_eq!(a2["directory_online"], true);
    for (index, status) in [(1, OK), (2, StatusCode::NOT_FOUND)] {
        send(
            &app,
            bearer(
                Request::get("/directory/api/devices/a1/key"),
                &sessions[index].1,
            ),
            Body::empty(),
            status,
        )
        .await;
    }
    for field in ["networkName", "networkSecret"] {
        let first = sessions[0].2[field].as_str().unwrap();
        let second = sessions[1].2[field].as_str().unwrap();
        let other = sessions[2].2[field].as_str().unwrap();
        assert!(!first.is_empty() && !other.is_empty());
        assert!(first == second, "same group must share {field}");
        assert!(first != other, "distinct groups must not share {field}");
    }

    send(
        &app,
        bearer(Request::patch("/directory/api/devices/a2"), &sessions[1].1)
            .header(header::CONTENT_TYPE, "application/json"),
        Body::from(json!({"device_alias":"Workstation"}).to_string()),
        StatusCode::NO_CONTENT,
    )
    .await;
    let groups = jbots::list_accounts(&identity, true).await.unwrap();
    let renamed = groups["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == group_a)
        .unwrap()["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == enrollment)
        .unwrap();
    assert_eq!(renamed["name"], "Workstation");
    assert_eq!(renamed["online"], true);
    jbots::revoke_device(&identity, &group_a, enrollment)
        .await
        .unwrap();
    for (index, status) in [(1, StatusCode::UNAUTHORIZED), (0, OK), (2, OK)] {
        send(
            &app,
            bearer(Request::get(DEVICES), &sessions[index].1),
            Body::empty(),
            status,
        )
        .await;
    }
    let denied = mesh(&app, sessions[1].0, "a2", StatusCode::UNAUTHORIZED).await;
    for field in ["networkName", "networkSecret", "joinToken"] {
        assert!(denied.get(field).is_none());
    }
    mesh(&app, sessions[0].0, "a1", OK).await;
}
