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
    send(
        &app,
        bearer(
            Request::get("/directory/api/enrollment-revocations"),
            &sessions[0].1,
        ),
        Body::empty(),
        StatusCode::NOT_FOUND,
    )
    .await;
}

mod nas_revocation {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use std::time::Duration;
    use tokio::{
        net::{TcpListener, TcpStream},
        time::timeout,
    };
    use tokio_tungstenite::{
        accept_async, connect_async, tungstenite::Message, MaybeTlsStream, WebSocketStream,
    };

    type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
    const DEADLINE: Duration = Duration::from_secs(5);
    const UNAUTHORIZED: StatusCode = StatusCode::UNAUTHORIZED;

    fn varint(mut value: usize, out: &mut Vec<u8>) {
        while value >= 128 {
            out.push(value as u8 | 128);
            value >>= 7;
        }
        out.push(value as u8);
    }

    // EasyTier PeerManagerHeader (little-endian) + HandshakeRequest as sent by
    // WebSocketPacketSink. The loopback fixture echoes bytes; it is not an ET node.
    fn handshake(network: &str, token: &str) -> Vec<u8> {
        let mut frame = vec![0; 16];
        frame[0] = 1;
        frame[8] = 2;
        frame[10] = 1;
        frame.push(8);
        varint(0xd1e1a5e1, &mut frame);
        frame.extend_from_slice(&[16, 1, 24, 1]);
        for (tag, bytes) in [
            (5, network.as_bytes()),
            (6, &[0; 32][..]),
            (1001, token.as_bytes()),
        ] {
            varint(tag * 8 + 2, &mut frame);
            varint(bytes.len(), &mut frame);
            frame.extend_from_slice(bytes);
        }
        let len = (frame.len() - 16) as u32;
        frame[12..16].copy_from_slice(&len.to_le_bytes());
        frame
    }

    async fn next(
        socket: &mut Socket,
    ) -> Option<Result<Message, tokio_tungstenite::tungstenite::Error>> {
        timeout(DEADLINE, socket.next())
            .await
            .expect("relay frame or closure")
    }

    async fn closed(socket: &mut Socket) {
        assert!(matches!(
            next(socket).await,
            None | Some(Err(_) | Ok(Message::Close(_)))
        ));
    }

    async fn echo(socket: &mut Socket, data: Vec<u8>) {
        let sent = Message::binary(data);
        socket.send(sent.clone()).await.unwrap();
        assert_eq!(next(socket).await.unwrap().unwrap(), sent);
    }

    async fn dial(url: &str) -> Socket {
        timeout(DEADLINE, connect_async(url))
            .await
            .unwrap()
            .unwrap()
            .0
    }

    async fn rejected(url: &str, first: Vec<u8>) {
        let mut socket = dial(url).await;
        socket.send(Message::binary(first)).await.unwrap();
        closed(&mut socket).await;
    }

    async fn start(identity: &db::DbPool, group: &str, material: &[u8]) -> Value {
        let jbots::AccessKeyStart::Started((id, secret, _)) =
            jbots::start_bound(identity, group, material, "Same display name")
                .await
                .unwrap()
        else {
            panic!("expected bound ticket")
        };
        json!({"transactionId": id, "transactionSecret": secret})
    }

    fn access(auth: &Value) -> &str {
        auth["tokens"]["accessToken"].as_str().unwrap()
    }

    async fn register(
        app: &Router,
        access: &str,
        device: &str,
        group: &str,
        status: StatusCode,
    ) -> Value {
        let login = post(app, Request::post("/directory/api/auth/login"), json!({
            "access_token": access, "user_id": "untrusted", "device_id": device,
            "device_name": "Same display name", "device_kind": if device == "shared" { "mobile" } else { "desktop" }, "public_key": BASE64.encode([9u8; 32]),
            "request_id": uuid::Uuid::new_v4().to_string(),
        }), status).await;
        if status == OK {
            assert_eq!(login["user_id"], group);
        }
        login
    }

    async fn directory(app: &Router, session: &Value, status: StatusCode) {
        send(
            app,
            bearer(Request::get(DEVICES), session["token"].as_str().unwrap()),
            Body::empty(),
            status,
        )
        .await;
    }

    async fn revocations(
        app: &Router,
        session: &Value,
        revision: Option<&str>,
        status: StatusCode,
    ) -> Value {
        let path = "/directory/api/enrollment-revocations";
        let uri = revision.map_or_else(|| path.to_owned(), |r| format!("{path}?revision={r}"));
        let response = send(
            app,
            bearer(Request::get(uri), session["token"].as_str().unwrap()),
            Body::empty(),
            status,
        )
        .await;
        if status == OK {
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            return read_json(response).await;
        }
        Value::Null
    }

    async fn pending_revocations(
        app: &Router,
        session: &Value,
        snapshot: &Value,
        status: StatusCode,
    ) -> tokio::task::JoinHandle<Value> {
        let (app, session, snapshot) = (app.clone(), session.clone(), snapshot.clone());
        let mut pending = tokio::spawn(async move {
            revocations(&app, &session, snapshot["revision"].as_str(), status).await
        });
        assert!(timeout(Duration::from_millis(30), &mut pending)
            .await
            .is_err());
        pending
    }

    async fn refresh(app: &Router, auth: &Value, status: StatusCode) {
        post(
            app,
            Request::post("/account/auth/refresh"),
            json!({"refreshToken": auth["tokens"]["refreshToken"]}),
            status,
        )
        .await;
    }

    fn frame(ticket: &Value) -> Vec<u8> {
        handshake(
            ticket["networkName"].as_str().unwrap(),
            ticket["joinToken"].as_str().unwrap(),
        )
    }

    #[tokio::test]
    async fn nas_management_directory_separates_controllers_from_targets() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("identity.sqlite");
        let db = Arc::new(
            db::connect(root.path().join("directory.sqlite").to_str().unwrap())
                .await
                .unwrap(),
        );
        let app = super::super::build_nas_router(&path, db.clone(), [42; 32], "test", 12345)
            .await
            .unwrap();
        let identity = jbots::open_pool(&path).await.unwrap();
        for password in ["binding alpha", "binding beta"] {
            jbots::save_binding(&path, None, None, password.into())
                .await
                .unwrap();
        }
        let bindings = jbots::binding_materials(&identity).await.unwrap();
        let mut sessions = Vec::new();
        for (group_index, id, kind, os) in [
            (0, "a", "desktop", "Linux"),
            (0, "b", "desktop", "Windows"),
            (0, "c", "desktop", "macOS"),
            (0, "d", "mobile", "Android"),
            (0, "e", "mobile", "Android"),
            (1, "d", "mobile", "Android"),
        ] {
            let (group, _, material) = &bindings[group_index];
            let ticket = start(&identity, group, material).await;
            let tokens = poll(&app, &ticket).await;
            let mut request = Request::post("/directory/api/auth/login");
            let mut body = json!({
                "access_token": access(&tokens), "device_id": id, "device_name": "Same name",
                "device_kind": kind, "device_os": os, "clientProtocol": 7,
                "public_key": BASE64.encode([9u8; 32]), "request_id": uuid::Uuid::new_v4().to_string(),
            });
            if group_index == 0 && id == "d" {
                body["clientVersion"] = json!("2.0.6");
                request = request.header("x-jbots-client-version-code", "16");
            }
            let login = post(&app, request, body, OK).await;
            sessions.push((login["token"].as_str().unwrap().to_owned(), ticket));
        }
        let get = |index: usize, query: &str| {
            let request = bearer(
                Request::get(format!("{DEVICES}{query}")),
                &sessions[index].0,
            );
            send(&app, request, Body::empty(), OK)
        };
        let report_version = |index: usize, query: &str, version: &str, code: &str| {
            let request = bearer(
                Request::get(format!("{DEVICES}{query}"))
                    .header("x-jbots-client-version", version)
                    .header("x-jbots-client-version-code", code),
                &sessions[index].0,
            );
            send(&app, request, Body::empty(), OK)
        };
        let view = "?view=management";
        let initial = read_json(get(0, view).await).await;
        assert!(initial
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["device_id"] == "d"
                && row["client_version"] == "2.0.6"
                && row["client_version_code"] == "16"));
        let legacy = report_version(0, "?remote_control_allowed=true", "2.0.9", "99").await;
        assert!(legacy.headers().get("x-jbots-device-directory").is_none());
        assert_eq!(read_json(legacy).await.as_array().unwrap().len(), 3);
        get(1, "?remote_control_allowed=false").await;
        get(2, "?remote_control_allowed=true").await;
        sqlx::query("UPDATE jbots_enrollments SET last_poll=unixepoch()-181 WHERE device_id='c'")
            .execute(db.as_ref())
            .await
            .unwrap();
        let report = |index: usize, query: &str, value: &str| {
            let request = bearer(
                Request::get(format!("{DEVICES}{query}"))
                    .header("x-jbots-device-form-factor", value),
                &sessions[index].0,
            );
            send(&app, request, Body::empty(), OK)
        };
        report(3, "?remote_control_allowed=true", "tablet").await;
        report_version(3, "", "2.0.7", "17").await;
        let response = report(0, view, "phone").await;
        assert_eq!(response.headers()["x-jbots-device-directory"], "1");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let inventory = read_json(response).await;
        let rows = inventory.as_array().unwrap();
        assert_eq!(rows.len(), 5);
        assert!(rows
            .iter()
            .all(|row| row.get("public_key").is_none() && row.get("enrollment_id").is_none()));
        let row = |id: &str| rows.iter().find(|r| r["device_id"] == id).unwrap();
        assert_eq!(row("a")["remote_control_allowed"], true);
        assert_eq!(row("a")["client_version"], "2.0.9");
        assert_eq!(row("a")["client_protocol"], 7);
        assert!(row("a").get("client_version_code").is_none());
        assert_eq!(row("d")["client_version"], "2.0.7");
        assert_eq!(row("d")["client_version_code"], "17");
        assert!(row("e")["client_version"].is_null());
        assert_eq!(row("b")["directory_online"], true);
        assert_eq!(row("b")["remote_control_allowed"], false);
        assert_eq!(row("c")["directory_online"], false);
        assert_eq!(row("d")["directory_online"], true);
        assert_eq!(row("e")["directory_online"], Value::Null);
        assert!(rows
            .iter()
            .all(|row| row.get("device_form_factor").is_none()));
        for id in ["d", "e"] {
            assert_eq!(row(id)["device_kind"], "mobile");
            assert_eq!(row(id)["device_os"], "Android");
            assert_eq!(row(id)["compatible"], false);
            assert_eq!(row(id).get("remote_control_allowed"), Some(&Value::Null));
        }
        let form_factor = |inventory: &Value, id: &str| {
            inventory
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["device_id"] == id)
                .unwrap()
                .get("device_form_factor")
                .cloned()
        };
        let delegated =
            db::AuthToken::create_keyed_delegated(db.as_ref(), &bindings[0].0, "d", "test-key")
                .await
                .unwrap();
        send(
            &app,
            bearer(
                Request::get(format!("{DEVICES}{view}"))
                    .header("x-jbots-device-form-factor", "tablet"),
                &delegated.token,
            ),
            Body::empty(),
            StatusCode::FORBIDDEN,
        )
        .await;
        send(
            &app,
            bearer(
                Request::get(DEVICES)
                    .header("x-jbots-client-version", "forged")
                    .header("x-jbots-client-version-code", "999"),
                &delegated.token,
            ),
            Body::empty(),
            OK,
        )
        .await;
        let lookup = |inventory: &Value| {
            inventory
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["device_id"] == "d")
                .unwrap()
                .clone()
        };
        let invalid_build =
            read_json(report_version(3, view, &"x".repeat(65), "9223372036854775808").await).await;
        assert_eq!(lookup(&invalid_build)["client_version"], "2.0.7");
        assert_eq!(lookup(&invalid_build)["client_version_code"], "17");
        let duplicate = read_json(
            send(
                &app,
                bearer(
                    Request::get(format!("{DEVICES}{view}"))
                        .header("x-jbots-client-version", "2.0.1")
                        .header("x-jbots-client-version", "2.0.2")
                        .header("x-jbots-client-version-code", "11")
                        .header("x-jbots-client-version-code", "12"),
                    &sessions[3].0,
                ),
                Body::empty(),
                OK,
            )
            .await,
        )
        .await;
        assert_eq!(lookup(&duplicate)["client_version"], "2.0.7");
        assert_eq!(lookup(&duplicate)["client_version_code"], "17");
        let current = read_json(report_version(3, view, "2.0.8", "18").await).await;
        assert_eq!(lookup(&current)["client_version"], "2.0.8");
        assert_eq!(lookup(&current)["client_version_code"], "18");
        let phone = read_json(report(3, view, "phone").await).await;
        assert_eq!(lookup(&phone)["client_version_code"], "18");
        assert_eq!(form_factor(&phone, "d"), Some(json!("phone")));
        assert_eq!(form_factor(&phone, "e"), None);
        let tablet = read_json(report(4, view, "tablet").await).await;
        assert_eq!(form_factor(&tablet, "e"), Some(json!("tablet")));
        assert_eq!(form_factor(&tablet, "d"), Some(json!("phone")));
        let invalid = read_json(report(3, view, "foldable").await).await;
        assert_eq!(form_factor(&invalid, "d"), Some(json!("phone")));
        let reread = read_json(get(3, view).await).await;
        assert_eq!(form_factor(&reread, "d"), Some(json!("phone")));
        let other = read_json(get(5, view).await).await;
        assert_eq!(other.as_array().unwrap().len(), 1);
        assert_eq!(form_factor(&other, "d"), None);
        assert!(lookup(&other)["client_version"].is_null());
        assert!(lookup(&other).get("client_version_code").is_none());
        let enrollment = sessions[3].1["transactionId"].as_str().unwrap();
        sqlx::query("UPDATE devices SET refresh_expires_at=unixepoch()-1 WHERE id=?")
            .bind(enrollment)
            .execute(&identity)
            .await
            .unwrap();
        report_version(3, "", "expired", "20").await;
        sqlx::query("UPDATE devices SET refresh_expires_at=unixepoch()+900 WHERE id=?")
            .bind(enrollment)
            .execute(&identity)
            .await
            .unwrap();
        let after_expiry = read_json(get(3, view).await).await;
        assert_eq!(lookup(&after_expiry)["client_version"], "2.0.8");
        assert_eq!(lookup(&after_expiry)["client_version_code"], "18");
        let targets = read_json(get(0, "").await).await;
        let targets = targets.as_array().unwrap();
        assert_eq!(targets.len(), 3);
        assert!(targets
            .iter()
            .all(|row| row["device_kind"] == "desktop" && row.get("device_form_factor").is_none()));
        jbots::revoke_device(
            &path,
            &bindings[0].0,
            sessions[3].1["transactionId"].as_str().unwrap(),
        )
        .await
        .unwrap();
        send(
            &app,
            bearer(
                Request::get(format!("{DEVICES}{view}"))
                    .header("x-jbots-device-form-factor", "tablet"),
                &sessions[3].0,
            ),
            Body::empty(),
            StatusCode::UNAUTHORIZED,
        )
        .await;
        let remaining = read_json(get(4, view).await).await;
        assert_eq!(remaining.as_array().unwrap().len(), 4);
        assert!(!remaining
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["device_id"] == "d"));
    }

    #[tokio::test]
    async fn nas_relay_scopes_live_sockets_and_tickets_to_verified_enrollments() {
        let root = tempfile::tempdir().unwrap();
        let identity_path = root.path().join("identity.sqlite");
        let directory_path = root.path().join("directory.sqlite");
        let node = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let node_port = node.local_addr().unwrap().port();
        let node_task = tokio::spawn(async move {
            while let Ok((stream, _)) = node.accept().await {
                tokio::spawn(async move {
                    let mut socket = accept_async(stream).await.unwrap();
                    while let Some(Ok(Message::Binary(frame))) = socket.next().await {
                        if socket.send(Message::Binary(frame)).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        let directory_db = Arc::new(db::connect(directory_path.to_str().unwrap()).await.unwrap());
        let app = super::super::build_nas_router(
            &identity_path,
            directory_db,
            [42; 32],
            "test",
            node_port,
        )
        .await
        .unwrap();
        let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/mesh/et/", relay.local_addr().unwrap());
        let relay_app = app.clone();
        let relay_task = tokio::spawn(async move { axum::serve(relay, relay_app).await.unwrap() });

        let mut bindings = Vec::new();
        let identity = jbots::open_pool(&identity_path).await.unwrap();
        for password in ["binding alpha", "binding beta"] {
            jbots::save_binding(&identity_path, None, None, password.into())
                .await
                .unwrap();
            let row = jbots::binding_materials(&identity)
                .await
                .unwrap()
                .into_iter()
                .find(|row| !bindings.contains(row))
                .unwrap();
            bindings.push(row);
        }
        let (a, _, material_a) = &bindings[0];
        let (b, _, material_b) = &bindings[1];
        let a1 = start(&identity, a, material_a).await;
        let auth_a1 = poll(&app, &a1).await;
        let auth_a2 = poll(&app, &start(&identity, a, material_a).await).await;
        let auth_b = poll(&app, &start(&identity, b, material_b).await).await;
        let pending_a = start(&identity, a, material_a).await;
        let pending_b = start(&identity, b, material_b).await;

        let ticket_a1 = mesh(&app, access(&auth_a1), "shared", OK).await;
        rejected(&url, frame(&ticket_a1)).await; // no verified directory association yet
        let dir_a1 = register(&app, access(&auth_a1), "shared", a, OK).await;
        let dir_a2 = register(&app, access(&auth_a2), "peer", a, OK).await;
        let dir_b = register(&app, access(&auth_b), "shared", b, OK).await;
        mesh(&app, access(&auth_a2), "shared", StatusCode::CONFLICT).await;
        register(&app, access(&auth_a2), "shared", a, StatusCode::CONFLICT).await;
        let ticket_a2 = mesh(&app, access(&auth_a2), "peer", OK).await;
        let ticket_b = mesh(&app, access(&auth_b), "shared", OK).await;
        rejected(&url, b"not an EasyTier handshake".to_vec()).await;
        let mut wrong_frame_type = frame(&ticket_a1);
        wrong_frame_type[8] = 13; // NoiseHandshakeMsg1 is not the legacy WSS admission frame.
        rejected(&url, wrong_frame_type).await;
        let mut ambiguous = frame(&ticket_a1);
        ambiguous.extend_from_slice(&[0x2a, 1, b'x']); // duplicate network_name
        let len = (ambiguous.len() - 16) as u32;
        ambiguous[12..16].copy_from_slice(&len.to_le_bytes());
        rejected(&url, ambiguous).await;
        let network = ticket_a1["networkName"].as_str().unwrap();
        let (cached_before_upgrade, _) = crate::link_token::JoinTokenSigner::from_issuer_key(
            &[42; 32],
        )
        .mint(network, a, "shared", chrono::Utc::now().timestamp());
        rejected(&url, handshake(network, &cached_before_upgrade)).await;
        rejected(
            &url,
            handshake(
                ticket_b["networkName"].as_str().unwrap(),
                ticket_a1["joinToken"].as_str().unwrap(),
            ),
        )
        .await;

        let mut sock_a1 = dial(&url).await;
        let mut sock_a2 = dial(&url).await;
        let mut sock_b = dial(&url).await;
        echo(&mut sock_a1, frame(&ticket_a1)).await;
        echo(&mut sock_a2, frame(&ticket_a2)).await;
        echo(&mut sock_b, frame(&ticket_b)).await;
        let unredeemed_a1 = mesh(&app, access(&auth_a1), "shared", OK).await;
        let unredeemed_a2 = mesh(&app, access(&auth_a2), "peer", OK).await;
        let unredeemed_b = mesh(&app, access(&auth_b), "shared", OK).await;

        let clear_a = revocations(&app, &dir_a2, None, OK).await;
        let clear_b = revocations(&app, &dir_b, None, OK).await;
        assert_eq!(clear_a["revoked_device_ids"], json!([]));
        assert_eq!(clear_b["revoked_device_ids"], json!([]));
        let waiting = pending_revocations(&app, &dir_a2, &clear_a, OK).await;
        let mut unrelated_wait = pending_revocations(&app, &dir_b, &clear_b, OK).await;
        jbots::revoke_device(&identity_path, a, a1["transactionId"].as_str().unwrap())
            .await
            .unwrap();
        closed(&mut sock_a1).await;
        rejected(&url, frame(&ticket_a1)).await;
        rejected(&url, frame(&unredeemed_a1)).await;
        mesh(&app, access(&auth_a1), "shared", UNAUTHORIZED).await;
        refresh(&app, &auth_a1, UNAUTHORIZED).await;
        directory(&app, &dir_a1, UNAUTHORIZED).await;
        directory(&app, &dir_a2, OK).await;
        revocations(&app, &dir_a1, None, UNAUTHORIZED).await;
        let removed = timeout(DEADLINE, waiting).await.unwrap().unwrap();
        assert_ne!(removed["revision"], clear_a["revision"]);
        assert_eq!(removed["revoked_device_ids"], json!(["shared"]));
        assert_eq!(revocations(&app, &dir_b, None, OK).await, clear_b);
        echo(&mut sock_a2, vec![1]).await;
        echo(&mut sock_b, vec![2]).await;

        let waiting = pending_revocations(&app, &dir_a2, &removed, OK).await;
        let rebound = poll(&app, &start(&identity, a, material_a).await).await;
        register(&app, access(&rebound), "shared", a, OK).await;
        let restored = timeout(DEADLINE, waiting).await.unwrap().unwrap();
        assert_eq!(restored["revoked_device_ids"], json!([]));
        revocations(&app, &dir_a1, None, UNAUTHORIZED).await;
        rejected(&url, frame(&ticket_a1)).await;
        let rebound_ticket = mesh(&app, access(&rebound), "shared", OK).await;
        let mut rebound_socket = dial(&url).await;
        echo(&mut rebound_socket, frame(&rebound_ticket)).await;

        jbots::save_binding(
            &identity_path,
            Some(a.clone()),
            None,
            "changed alpha".into(),
        )
        .await
        .unwrap();
        assert_eq!(poll(&app, &pending_a).await["status"], "expired");
        assert_eq!(poll(&app, &pending_b).await["status"], "authorized");
        rejected(&url, frame(&unredeemed_a2)).await;
        echo(&mut dial(&url).await, frame(&ticket_a2)).await;
        echo(&mut dial(&url).await, frame(&unredeemed_b)).await;
        echo(&mut sock_a2, vec![3]).await;
        directory(&app, &dir_a2, OK).await;
        let fresh_a2 = mesh(&app, access(&auth_a2), "peer", OK).await;
        refresh(&app, &auth_a2, OK).await;

        let waiting = pending_revocations(&app, &dir_a2, &restored, UNAUTHORIZED).await;
        jbots::delete_account(&identity_path, a).await.unwrap();
        assert_eq!(
            timeout(DEADLINE, waiting).await.unwrap().unwrap(),
            Value::Null
        );
        assert_eq!(revocations(&app, &dir_b, None, OK).await, clear_b);
        assert!(timeout(Duration::from_millis(30), &mut unrelated_wait)
            .await
            .is_err());
        unrelated_wait.abort();
        closed(&mut sock_a2).await;
        closed(&mut rebound_socket).await;
        rejected(&url, frame(&rebound_ticket)).await;
        refresh(&app, &rebound, UNAUTHORIZED).await;
        rejected(&url, frame(&ticket_a2)).await;
        rejected(&url, frame(&fresh_a2)).await;
        directory(&app, &dir_a2, UNAUTHORIZED).await;
        directory(&app, &dir_b, OK).await;
        echo(&mut sock_b, vec![4]).await;
        echo(&mut dial(&url).await, frame(&ticket_b)).await;
        relay_task.abort();
        node_task.abort();
    }
}
