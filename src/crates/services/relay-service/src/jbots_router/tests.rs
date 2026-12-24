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
