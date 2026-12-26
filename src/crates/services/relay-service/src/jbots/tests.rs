use super::{
    admin_create, admin_list, admin_update, approve_join, create_group, is_hex, open_pool,
    revoke_device, rotate_key, router,
    store::{binding_materials, save_binding, set_binding, start_bound, AccessKeyStart},
    verified_group,
};
use axum::{
    body::{to_bytes, Body},
    http::{header, Request, StatusCode},
    response::Response,
    Router,
};
use serde_json::{json, Value};
use tower::ServiceExt;

const BASE: &str = "https://accounts.example/jbots/v1";
const ORIGIN: &str = "https://accounts.example";

async fn request(
    app: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: impl Into<Body>,
) -> Response {
    let mut req = Request::builder().method(method).uri(uri);
    for &(name, value) in headers {
        req = req.header(name, value);
    }
    let response = app
        .clone()
        .oneshot(req.body(body.into()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert!(!response
        .headers()
        .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
    response
}

async fn decode(response: Response, status: StatusCode) -> Value {
    assert_eq!(response.status(), status);
    serde_json::from_slice(&to_bytes(response.into_body(), 8192).await.unwrap()).unwrap()
}

struct Ticket {
    id: String,
    secret: String,
}

async fn start(app: &Router) -> Ticket {
    let dto = decode(
        request(
            app,
            "POST",
            "/auth/desktop/start?methods=all",
            &[],
            Body::empty(),
        )
        .await,
        StatusCode::OK,
    )
    .await;
    let id = text(&dto, "transactionId").to_owned();
    let secret = text(&dto, "transactionSecret").to_owned();
    assert!(is_hex(&id, 64) && is_hex(&secret, 64));
    assert_ne!(id, secret);
    assert_eq!(
        dto["authorizationUrl"],
        format!("{BASE}/auth/join?transactionId={id}")
    );
    assert!(dto["expiresAt"].as_i64().unwrap() > chrono::Utc::now().timestamp());
    Ticket { id, secret }
}

async fn json_post(app: &Router, uri: &str, data: Value) -> Response {
    request(
        app,
        "POST",
        uri,
        &[("content-type", "application/json")],
        data.to_string(),
    )
    .await
}

async fn poll(app: &Router, ticket: &Ticket) -> Value {
    decode(
        json_post(
            app,
            "/auth/desktop/poll",
            json!({
                "transactionId": ticket.id,
                "transactionSecret": ticket.secret
            }),
        )
        .await,
        StatusCode::OK,
    )
    .await
}

async fn join(app: &Router, ticket: &Ticket, key: &str, origin: &str) -> Response {
    request(
        app,
        "POST",
        "/auth/join",
        &[
            ("origin", origin),
            ("content-type", "application/x-www-form-urlencoded"),
        ],
        format!("transactionId={}&key={key}", ticket.id),
    )
    .await
}

async fn bearer(app: &Router, method: &str, uri: &str, token: &str) -> Response {
    request(
        app,
        method,
        uri,
        &[("authorization", &format!("Bearer {token}"))],
        Body::empty(),
    )
    .await
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap()
}

#[tokio::test]
async fn groups_are_isolated_and_subsequent_devices_require_local_approval() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let app = router(BASE, &db).await.unwrap();
    let verification_pool = open_pool(&db).await.unwrap();
    let (a, key_a) = create_group(&db).await.unwrap();
    let (b, key_b) = create_group(&db).await.unwrap();
    assert!(is_hex(a.strip_prefix("jbots-").unwrap(), 32));
    assert!(is_hex(&key_a, 64));
    assert_ne!(a, b);
    assert_ne!(key_a, key_b);

    for (group, key) in [(&a, &key_a), (&b, &key_b)] {
        let first = start(&app).await;
        assert_eq!(poll(&app, &first).await["status"], "pending");
        assert_eq!(
            join(&app, &first, key, ORIGIN).await.status(),
            StatusCode::OK
        );
        let wrong_secret = Ticket {
            id: first.id.clone(),
            secret: "0".repeat(64),
        };
        assert_eq!(poll(&app, &wrong_secret).await["status"], "expired");
        let ready = poll(&app, &first).await;
        assert_eq!(ready["status"], "authorized");
        assert_eq!(poll(&app, &first).await["status"], "expired");
        let token = text(&ready["tokens"], "accessToken");
        assert_eq!(
            verified_group(&verification_pool, token).await.as_ref(),
            Ok(group)
        );
        let me = decode(bearer(&app, "GET", "/me", token).await, StatusCode::OK).await;
        assert_eq!(
            me,
            json!({
                "user": {"accountId": group, "githubId": 0, "login": format!("JBots-{}", &group[6..14]), "avatarUrl": ""},
                "isAdmin": false
            })
        );
    }

    let next = start(&app).await;
    assert!(approve_join(&db, &a, &next.id).await.is_err());
    assert_eq!(
        join(&app, &next, &key_a, ORIGIN).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        join(&app, &next, &key_b, ORIGIN).await.status(),
        StatusCode::GONE
    );
    assert!(approve_join(&db, &b, &next.id).await.is_err());
    assert_eq!(poll(&app, &next).await["status"], "pending");
    approve_join(&db, &a, &next.id).await.unwrap();
    let ready = poll(&app, &next).await;
    let tokens = &ready["tokens"];
    let access = text(tokens, "accessToken");
    let refresh = text(tokens, "refreshToken");
    assert!(revoke_device(&db, &b, &next.id).await.is_err());
    assert_eq!(verified_group(&verification_pool, access).await.unwrap(), a);
    revoke_device(&db, &a, &next.id).await.unwrap();
    assert_eq!(
        verified_group(&verification_pool, access).await,
        Err(StatusCode::UNAUTHORIZED)
    );
    assert_eq!(
        json_post(&app, "/auth/refresh", json!({"refreshToken": refresh}))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn refresh_rotates_both_tokens_once_and_logout_revokes_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let (_, key) = create_group(&db).await.unwrap();
    let app = router(BASE, &db).await.unwrap();
    let ticket = start(&app).await;
    assert_eq!(
        join(&app, &ticket, &key, ORIGIN).await.status(),
        StatusCode::OK
    );
    let original = poll(&app, &ticket).await;
    let old_access = text(&original["tokens"], "accessToken");
    let old_refresh = text(&original["tokens"], "refreshToken");
    let payload = json!({"refreshToken": old_refresh});
    let (first, second) = tokio::join!(
        json_post(&app, "/auth/refresh", payload.clone()),
        json_post(&app, "/auth/refresh", payload),
    );
    let (ok, rejected) = if first.status() == StatusCode::OK {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);
    let rotated = decode(ok, StatusCode::OK).await;
    let access = text(&rotated, "accessToken");
    let refresh = text(&rotated, "refreshToken");
    assert_ne!(old_access, access);
    assert_ne!(old_refresh, refresh);
    assert_eq!(
        bearer(&app, "GET", "/me", old_access).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        bearer(&app, "GET", "/me", refresh).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        bearer(&app, "GET", "/me", access).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        bearer(&app, "POST", "/auth/logout", access).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        bearer(&app, "GET", "/me", access).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        json_post(&app, "/auth/refresh", json!({"refreshToken": refresh}))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn join_rejects_cross_origin_and_rotation_and_expiry_cancel_tickets() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let (group, key) = create_group(&db).await.unwrap();
    let app = router(BASE, &db).await.unwrap();
    let first = start(&app).await;
    let page = request(
        &app,
        "GET",
        &format!("/auth/join?transactionId={}", first.id),
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(page.status(), StatusCode::OK);
    assert_eq!(page.headers()[header::REFERRER_POLICY], "strict-origin");
    let html = String::from_utf8(to_bytes(page.into_body(), 8192).await.unwrap().to_vec()).unwrap();
    assert!(html.contains("JBots 入组") && html.contains(r#"action="join""#));
    assert!(!html.contains(&first.secret) && !html.contains(&key));
    for origin in [
        "null",
        "https://other.example",
        "https://accounts.example.evil.example",
    ] {
        assert_eq!(
            join(&app, &first, &key, origin).await.status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        join(&app, &first, &key, ORIGIN).await.status(),
        StatusCode::OK
    );
    let new_key = rotate_key(&db, &group).await.unwrap();
    assert_eq!(poll(&app, &first).await["status"], "expired");
    let next = start(&app).await;
    assert_eq!(
        join(&app, &next, &key, ORIGIN).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        join(&app, &next, &new_key, ORIGIN).await.status(),
        StatusCode::OK
    );
    let pool = open_pool(&db).await.unwrap();
    sqlx::query("UPDATE tickets SET expires_at = unixepoch() WHERE id = ?")
        .bind(&next.id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(approve_join(&db, &group, &next.id).await.is_err());
    assert_eq!(poll(&app, &next).await["status"], "expired");
}

async fn access_key(app: &Router, key: &str, name: &str) -> Response {
    json_post(
        app,
        "/auth/access-key",
        json!({"accessKey": key, "deviceName": name}),
    )
    .await
}

async fn start_with_key(app: &Router, key: &str, name: &str) -> Ticket {
    let dto = decode(access_key(app, key, name).await, StatusCode::OK).await;
    assert_eq!(dto.as_object().unwrap().len(), 4);
    assert_eq!(dto["pollIntervalSeconds"], 3);
    assert!(dto["expiresAt"].as_i64().unwrap() > chrono::Utc::now().timestamp());
    let id = text(&dto, "transactionId").to_owned();
    let secret = text(&dto, "transactionSecret").to_owned();
    assert!(is_hex(&id, 64) && is_hex(&secret, 64));
    assert_ne!(id, secret);
    Ticket { id, secret }
}

#[tokio::test]
async fn access_key_uses_original_poll_and_both_entry_points_require_approval() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let (group, key) = admin_create(&db, "办公室", true).await.unwrap();
    let app = router(BASE, &db).await.unwrap();

    for bad_key in ["not-a-key", &"0".repeat(64)] {
        assert_eq!(
            access_key(&app, bad_key, "Laptop").await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let ticket = start_with_key(&app, &key, " 笔记本 ").await;
    assert_eq!(
        poll(&app, &ticket).await,
        json!({"status": "pending", "tokens": null})
    );
    assert_eq!(
        admin_list(&db).await.unwrap(),
        json!({"groups": [{
            "id": group, "name": "办公室", "enabled": true, "approvalRequired": true, "hasBinding": false,
            "devices": [], "pending": [{"id": ticket.id, "name": "笔记本"}]
        }]})
    );
    approve_join(&db, &group, &ticket.id).await.unwrap();
    assert_eq!(poll(&app, &ticket).await["status"], "authorized");
    assert_eq!(poll(&app, &ticket).await["status"], "expired");
    assert_eq!(
        admin_list(&db).await.unwrap()["groups"][0]["devices"],
        json!([{"id": ticket.id, "name": "笔记本"}])
    );

    let (browser_group, browser_key) = admin_create(&db, "旧客户端", true).await.unwrap();
    let browser = start(&app).await;
    assert_eq!(
        join(&app, &browser, &browser_key, ORIGIN).await.status(),
        StatusCode::OK
    );
    assert_eq!(poll(&app, &browser).await["status"], "pending");
    approve_join(&db, &browser_group, &browser.id)
        .await
        .unwrap();
    assert_eq!(poll(&app, &browser).await["status"], "authorized");
}

#[tokio::test]
async fn disabling_group_blocks_identity_and_cancels_unredeemed_tickets() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let (group, key) = admin_create(&db, "Home", false).await.unwrap();
    let app = router(BASE, &db).await.unwrap();
    let device = start_with_key(&app, &key, "Desktop").await;
    let ready = poll(&app, &device).await;
    assert_eq!(ready["status"], "authorized");
    let access = text(&ready["tokens"], "accessToken");
    let refresh = text(&ready["tokens"], "refreshToken");
    let auto_browser = start(&app).await;
    assert_eq!(
        join(&app, &auto_browser, &key, ORIGIN).await.status(),
        StatusCode::OK
    );

    admin_update(&db, &group, true, true).await.unwrap();
    assert_eq!(poll(&app, &auto_browser).await["status"], "expired");
    let unredeemed = start_with_key(&app, &key, "Unredeemed").await;
    approve_join(&db, &group, &unredeemed.id).await.unwrap();
    let pending = start_with_key(&app, &key, "Pending").await;
    assert_eq!(poll(&app, &pending).await["status"], "pending");
    let browser = start(&app).await;
    admin_update(&db, &group, false, true).await.unwrap();
    assert_eq!(
        access_key(&app, &key, "New").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        join(&app, &browser, &key, ORIGIN).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        bearer(&app, "GET", "/me", access).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        json_post(&app, "/auth/refresh", json!({"refreshToken": refresh}))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert!(approve_join(&db, &group, &pending.id).await.is_err());
    assert_eq!(
        admin_list(&db).await.unwrap(),
        json!({"groups": [{
            "id": group, "name": "Home", "enabled": false, "approvalRequired": true, "hasBinding": false,
            "devices": [{"id": device.id, "name": "Desktop"}], "pending": []
        }]})
    );

    admin_update(&db, &group, true, false).await.unwrap();
    assert_eq!(poll(&app, &pending).await["status"], "expired");
    assert_eq!(poll(&app, &unredeemed).await["status"], "expired");
    assert_eq!(
        bearer(&app, "GET", "/me", access).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        join(&app, &browser, &key, ORIGIN).await.status(),
        StatusCode::OK
    );
    assert_eq!(poll(&app, &browser).await["status"], "authorized");
}

#[tokio::test]
async fn legacy_database_keeps_first_join_exception_and_existing_identity() {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let pool = SqlitePoolOptions::new()
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&db)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::raw_sql(
        "PRAGMA application_id = 0x4a424f54;
         CREATE TABLE groups (id TEXT PRIMARY KEY NOT NULL, key_hash BLOB NOT NULL UNIQUE,
             bootstrapped INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE tickets (id TEXT PRIMARY KEY NOT NULL, secret_hash BLOB NOT NULL,
             expires_at INTEGER NOT NULL, group_id TEXT REFERENCES groups(id),
             approved INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE devices (id TEXT PRIMARY KEY NOT NULL, group_id TEXT NOT NULL REFERENCES groups(id),
             access_hash BLOB NOT NULL UNIQUE, refresh_hash BLOB NOT NULL UNIQUE,
             access_expires_at INTEGER NOT NULL, refresh_expires_at INTEGER NOT NULL);",
    )
    .execute(&pool)
    .await
    .unwrap();
    let empty = format!("jbots-{}", "1".repeat(32));
    let existing = format!("jbots-{}", "2".repeat(32));
    let key = "a".repeat(64);
    let old_key = "b".repeat(64);
    for (group, key, bootstrapped) in [(&empty, &key, false), (&existing, &old_key, true)] {
        sqlx::query("INSERT INTO groups(id, key_hash, bootstrapped) VALUES (?, ?, ?)")
            .bind(group)
            .bind(super::digest(b"join", key))
            .bind(bootstrapped)
            .execute(&pool)
            .await
            .unwrap();
    }
    let old_device = "3".repeat(64);
    let access = "c".repeat(64);
    sqlx::query("INSERT INTO devices VALUES (?, ?, ?, ?, unixepoch() + 900, unixepoch() + 900)")
        .bind(&old_device)
        .bind(&existing)
        .bind(super::digest(b"access", &access))
        .bind(super::digest(b"refresh", &"d".repeat(64)))
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let app = router(BASE, &db).await.unwrap();
    let list = admin_list(&db).await.unwrap();
    assert_eq!(list["groups"][0]["approvalRequired"], true);
    assert_eq!(
        list["groups"][1]["devices"],
        json!([{"id": old_device, "name": old_device}])
    );
    assert_eq!(
        bearer(&app, "GET", "/me", &access).await.status(),
        StatusCode::OK
    );
    let first = start_with_key(&app, &key, "First").await;
    let subsequent = start(&app).await;
    assert_eq!(
        join(&app, &subsequent, &key, ORIGIN).await.status(),
        StatusCode::OK
    );
    assert_eq!(poll(&app, &subsequent).await["status"], "pending");
    assert_eq!(poll(&app, &first).await["status"], "authorized");
    let existing_join = start_with_key(&app, &old_key, "Next").await;
    assert_eq!(poll(&app, &existing_join).await["status"], "pending");
}

async fn single_binding(pool: &sqlx::SqlitePool) -> (String, Vec<u8>, Vec<u8>) {
    let mut bindings = binding_materials(pool).await.unwrap();
    assert_eq!(bindings.len(), 1);
    bindings.pop().unwrap()
}

#[tokio::test]
async fn nas_binding_rejects_invalid_passwords_without_creating_database() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    for password in [
        "密码密码密".to_owned(),
        "密".repeat(257),
        "secret\rpassword".to_owned(),
        "secret\npassword".to_owned(),
    ] {
        assert!(set_binding(&db, password).await.is_err());
        assert!(!db.exists());
    }
}

#[tokio::test]
async fn nas_binding_creates_one_group_and_derives_material() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let pool = open_pool(&db).await.unwrap();
    assert!(binding_materials(&pool).await.unwrap().is_empty());
    let password = "密".repeat(256);
    let (first, second) = tokio::join!(
        set_binding(&db, password.clone()),
        set_binding(&db, password.clone()),
    );
    assert_ne!(first.is_ok(), second.is_ok());
    let duplicate = first.err().or_else(|| second.err()).unwrap();
    assert!(duplicate.to_string().contains("already in use"));

    let (group, salt, material) = single_binding(&pool).await;
    assert!(is_hex(group.strip_prefix("jbots-").unwrap(), 32));
    assert_eq!(salt.len(), 16);
    assert_eq!(material.len(), 32);
    assert_eq!(
        admin_list(&db).await.unwrap(),
        json!({"groups": [{
            "id": group, "name": group, "enabled": true, "approvalRequired": false, "hasBinding": true,
            "devices": [], "pending": []
        }]})
    );
    tokio::task::spawn_blocking(move || {
        assert!(ring::pbkdf2::verify(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            std::num::NonZeroU32::new(600_000).unwrap(),
            &salt,
            password.as_bytes(),
            &material,
        )
        .is_ok());
    })
    .await
    .unwrap();
    assert!(create_group(&db).await.is_err());
    assert!(rotate_key(&db, &group).await.is_err());
    assert!(admin_update(&db, &group, true, true).await.is_err());
}

#[tokio::test]
async fn nas_binding_rotation_preserves_devices_and_invalidates_old_enrollments() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let (group, key) = admin_create(&db, "Home", true).await.unwrap();
    let app = router(BASE, &db).await.unwrap();
    let pool = open_pool(&db).await.unwrap();
    let device = start_with_key(&app, &key, "Desktop").await;
    approve_join(&db, &group, &device.id).await.unwrap();
    let ready = poll(&app, &device).await;
    assert_eq!(ready["status"], "authorized");
    let access = text(&ready["tokens"], "accessToken");
    let refresh = text(&ready["tokens"], "refreshToken");
    let approved = start_with_key(&app, &key, "Approved").await;
    approve_join(&db, &group, &approved.id).await.unwrap();
    let pending = start_with_key(&app, &key, "Pending").await;
    let unbound = start(&app).await;

    set_binding(&db, "密码密码密码".into()).await.unwrap();
    for ticket in [&approved, &pending] {
        assert_eq!(poll(&app, ticket).await["status"], "expired");
    }
    assert_eq!(poll(&app, &unbound).await["status"], "pending");
    assert_eq!(
        access_key(&app, &key, "Old key").await.status(),
        StatusCode::UNAUTHORIZED
    );
    let browser = start(&app).await;
    assert_eq!(
        join(&app, &browser, &key, ORIGIN).await.status(),
        StatusCode::BAD_REQUEST
    );

    let (bound_group, old_salt, old_material) = single_binding(&pool).await;
    assert_eq!(bound_group, group);
    let AccessKeyStart::Started((id, secret, _)) = start_bound(&pool, &group, &old_material, "NAS")
        .await
        .unwrap()
    else {
        panic!("expected a bound enrollment ticket");
    };
    set_binding(&db, "replacement password".into())
        .await
        .unwrap();
    assert_eq!(
        poll(&app, &Ticket { id, secret }).await["status"],
        "expired"
    );
    assert_eq!(verified_group(&pool, access).await.unwrap(), group);
    assert_eq!(
        json_post(&app, "/auth/refresh", json!({"refreshToken": refresh}))
            .await
            .status(),
        StatusCode::OK
    );
    let (bound_group, salt, material) = single_binding(&pool).await;
    assert_eq!(bound_group, group);
    assert_eq!(salt, old_salt);
    assert_ne!(material, old_material);
    assert!(matches!(
        start_bound(&pool, &group, &old_material, "Stale")
            .await
            .unwrap(),
        AccessKeyStart::InvalidKey
    ));
    assert!(matches!(
        start_bound(&pool, "wrong-group", &material, "Wrong group")
            .await
            .unwrap(),
        AccessKeyStart::InvalidKey
    ));
    let AccessKeyStart::Started((id, secret, _)) = start_bound(&pool, &group, &material, "Laptop")
        .await
        .unwrap()
    else {
        panic!("expected a ticket with the current material");
    };
    assert_eq!(
        poll(&app, &Ticket { id, secret }).await["status"],
        "authorized"
    );
}

#[tokio::test]
async fn nas_binding_rejects_multiple_existing_groups_without_changing_enrollment() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let (_, key_a) = admin_create(&db, "A", false).await.unwrap();
    let (group_b, key_b) = admin_create(&db, "B", false).await.unwrap();
    let app = router(BASE, &db).await.unwrap();
    let pool = open_pool(&db).await.unwrap();
    let before = admin_list(&db).await.unwrap();
    let ticket = start_with_key(&app, &key_a, "Existing ticket").await;
    // Disabled groups still count; do not infer which existing group to keep.
    admin_update(&db, &group_b, false, false).await.unwrap();
    assert!(set_binding(&db, "new password".into()).await.is_err());
    assert!(binding_materials(&pool).await.unwrap().is_empty());
    admin_update(&db, &group_b, true, false).await.unwrap();
    assert_eq!(admin_list(&db).await.unwrap(), before);
    assert_eq!(poll(&app, &ticket).await["status"], "authorized");
    let ticket_b = start_with_key(&app, &key_b, "Other group").await;
    assert_eq!(poll(&app, &ticket_b).await["status"], "authorized");
}

#[tokio::test]
async fn nas_binding_migrates_v2_0_2_singleton_and_keeps_legacy_groups() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let (group, _) = admin_create(&db, "NAS", false).await.unwrap();
    let (legacy, legacy_key) = admin_create(&db, "Legacy", false).await.unwrap();
    let app = router(BASE, &db).await.unwrap();
    let device = start_with_key(&app, &legacy_key, "Legacy device").await;
    let ready = poll(&app, &device).await;
    assert_eq!(ready["status"], "authorized");
    drop(app);
    let pool = open_pool(&db).await.unwrap();
    sqlx::raw_sql(
        "DROP TABLE nas_bindings;
         DROP TABLE nas_binding_salt;
         CREATE TABLE nas_binding (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
             group_id TEXT NOT NULL REFERENCES groups(id),
             salt BLOB NOT NULL CHECK (length(salt) = 16),
             material BLOB NOT NULL CHECK (length(material) = 32)
         );
         PRAGMA user_version = 1;",
    )
    .execute(&pool)
    .await
    .unwrap();
    let salt = vec![7u8; 16];
    let material = vec![9u8; 32];
    sqlx::query("INSERT INTO nas_binding VALUES (1, ?, ?, ?)")
        .bind(&group)
        .bind(&salt)
        .bind(&material)
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let pool = open_pool(&db).await.unwrap();
    assert_eq!(
        binding_materials(&pool).await.unwrap(),
        vec![(group.clone(), salt.clone(), material.clone())]
    );
    assert!(matches!(
        start_bound(&pool, &group, &material, "Migrated device")
            .await
            .unwrap(),
        AccessKeyStart::Started(_)
    ));
    assert_eq!(
        verified_group(&pool, text(&ready["tokens"], "accessToken"))
            .await
            .unwrap(),
        legacy
    );
    let app = router(BASE, &db).await.unwrap();
    let ticket = start_with_key(&app, &legacy_key, "Another legacy device").await;
    assert_eq!(poll(&app, &ticket).await["status"], "authorized");

    save_binding(&db, None, None, "new NAS password".into())
        .await
        .unwrap();
    let bindings = binding_materials(&pool).await.unwrap();
    assert_eq!(bindings.len(), 2);
    assert!(bindings
        .iter()
        .all(|(_, shared_salt, _)| *shared_salt == salt));
    assert!(bindings.contains(&(group, salt, material)));
    let list = admin_list(&db).await.unwrap();
    let groups = list["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 3);
    assert_eq!(
        groups.iter().find(|g| g["id"] == legacy.as_str()).unwrap()["hasBinding"],
        false
    );
    let old = groups.iter().find(|g| g["id"] == legacy.as_str()).unwrap();
    save_binding(
        &db,
        Some(legacy.clone()),
        None,
        "converted NAS password".into(),
    )
    .await
    .unwrap();
    let after = admin_list(&db).await.unwrap();
    let converted = after["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == legacy.as_str())
        .unwrap();
    assert_eq!(converted["hasBinding"], true);
    assert_eq!(converted["devices"], old["devices"]);
}

async fn bound_ticket(pool: &sqlx::SqlitePool, group: &str, material: &[u8]) -> Ticket {
    let AccessKeyStart::Started((id, secret, _)) = start_bound(pool, group, material, "NAS device")
        .await
        .unwrap()
    else {
        panic!("expected a bound enrollment ticket");
    };
    Ticket { id, secret }
}

#[tokio::test]
async fn nas_binding_rejects_duplicates_and_rotates_only_the_selected_group() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    save_binding(&db, None, Some(" First ".into()), "first password".into())
        .await
        .unwrap();
    let pool = open_pool(&db).await.unwrap();
    let (a, salt, material_a) = single_binding(&pool).await;
    save_binding(&db, None, None, "second password".into())
        .await
        .unwrap();
    let before = binding_materials(&pool).await.unwrap();
    assert_eq!(before.len(), 2);
    let (b, salt_b, material_b) = before.iter().find(|(id, _, _)| id != &a).unwrap();
    assert_eq!(salt_b, &salt);
    assert!(matches!(
        start_bound(&pool, b, &material_a, "Wrong account")
            .await
            .unwrap(),
        AccessKeyStart::InvalidKey
    ));

    let app = router(BASE, &db).await.unwrap();
    let device = bound_ticket(&pool, &a, &material_a).await;
    let ready = poll(&app, &device).await;
    assert_eq!(ready["status"], "authorized");
    let ticket_a = bound_ticket(&pool, &a, &material_a).await;
    let ticket_b = bound_ticket(&pool, b, material_b).await;
    let unbound = start(&app).await;
    let before_list = admin_list(&db).await.unwrap();
    for (group, password) in [
        (None, "first password"),
        (Some(a.clone()), "first password"),
        (Some(a.clone()), "second password"),
    ] {
        let error = save_binding(&db, group, None, password.into())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("already in use"));
    }
    assert_eq!(binding_materials(&pool).await.unwrap(), before);
    assert_eq!(admin_list(&db).await.unwrap(), before_list);

    save_binding(
        &db,
        Some(a.clone()),
        Some("Not a rename".into()),
        "rotated password".into(),
    )
    .await
    .unwrap();
    assert_eq!(poll(&app, &ticket_a).await["status"], "expired");
    assert_eq!(poll(&app, &unbound).await["status"], "pending");
    let ready_b = poll(&app, &ticket_b).await;
    assert_eq!(ready_b["status"], "authorized");
    for (tokens, group) in [(&ready, &a), (&ready_b, b)] {
        assert_eq!(
            &verified_group(&pool, text(&tokens["tokens"], "accessToken"))
                .await
                .unwrap(),
            group
        );
    }
    assert!(matches!(
        start_bound(&pool, &a, &material_a, "Stale password")
            .await
            .unwrap(),
        AccessKeyStart::InvalidKey
    ));
    let list = admin_list(&db).await.unwrap();
    let groups = list["groups"].as_array().unwrap();
    assert_eq!(
        groups.iter().find(|g| g["id"] == a.as_str()).unwrap()["name"],
        "First"
    );
    assert_eq!(
        groups.iter().find(|g| g["id"] == b.as_str()).unwrap()["name"],
        b.as_str()
    );
    admin_update(&db, b, false, false).await.unwrap();
    assert_eq!(binding_materials(&pool).await.unwrap().len(), 1);
    assert!(matches!(
        start_bound(&pool, b, material_b, "Disabled account")
            .await
            .unwrap(),
        AccessKeyStart::InvalidKey
    ));
}

#[tokio::test]
async fn nas_binding_limit_counts_disabled_groups_and_allows_rotation() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    save_binding(&db, None, None, "first password".into())
        .await
        .unwrap();
    let pool = open_pool(&db).await.unwrap();
    let (group, salt, original) = single_binding(&pool).await;
    // Seed disabled bindings directly to keep this capacity test independent of KDF cost.
    sqlx::raw_sql(
        "WITH RECURSIVE slots(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM slots WHERE n < 31)
         INSERT INTO groups(id, key_hash, enabled, approval_required, legacy_bootstrap)
         SELECT 'jbots-' || printf('%032d', n), CAST(printf('%032d', n) AS BLOB), 0, 0, 0 FROM slots;
         INSERT INTO nas_bindings(group_id, material) SELECT id, key_hash FROM groups WHERE enabled = 0;",
    )
    .execute(&pool)
    .await
    .unwrap();
    let error = save_binding(&db, None, None, "overflow password".into())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Too many"));
    let list = admin_list(&db).await.unwrap();
    let groups = list["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 32);
    assert!(groups.iter().all(|group| group["hasBinding"] == true));
    save_binding(&db, Some(group.clone()), None, "rotated password".into())
        .await
        .unwrap();
    let (current_group, current_salt, current) = single_binding(&pool).await;
    assert_eq!((current_group, current_salt), (group, salt));
    assert_ne!(current, original);
}

fn binding_key(byte: u8) -> ring::aead::LessSafeKey {
    use ring::aead::{LessSafeKey, UnboundKey, CHACHA20_POLY1305};
    LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, &[byte; 32]).unwrap())
}

#[tokio::test]
async fn gateway_bindings_are_usable_before_migration_without_mixing_formats() {
    use super::store::{
        has_gateway_bindings, list_gateway_accounts, migration_required, reveal_binding,
        reveal_gateway_binding, save_gateway_protected, save_protected,
    };

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let key = binding_key(1);
    assert!(!migration_required(&db).await.unwrap());
    assert!(!has_gateway_bindings(&db).await.unwrap());
    assert!(!db.exists());
    assert!(
        save_gateway_protected(&db, None, None, "no key password".into(), None)
            .await
            .is_err()
    );
    assert!(!db.exists());

    for password in ["legacy password", "to be rotated"] {
        save_protected(
            &db,
            None,
            Some(password.into()),
            password.into(),
            Some(&key),
        )
        .await
        .unwrap();
    }
    // A pre-gateway database has no gateway table; the startup probe must not add it.
    let pool = open_pool(&db).await.unwrap();
    sqlx::query("DROP TABLE nas_gateway_secrets")
        .execute(&pool)
        .await
        .unwrap();
    assert!(migration_required(&db).await.unwrap());
    assert!(!has_gateway_bindings(&db).await.unwrap());
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM sqlite_schema WHERE name = 'nas_gateway_secrets'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
    let accounts = admin_list(&db).await.unwrap();
    let group = |name: &str| {
        accounts["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let legacy = group("legacy password");
    let rotated = group("to be rotated");
    // Even the same key bytes cannot make a legacy row visible to gateway reads.
    assert_eq!(
        reveal_gateway_binding(&db, &legacy, &key).await.unwrap(),
        None
    );
    assert_eq!(
        reveal_binding(&db, &legacy, &key).await.unwrap().as_deref(),
        Some("legacy password")
    );
    save_gateway_protected(
        &db,
        None,
        Some("Gateway".into()),
        "gateway password".into(),
        Some(&key),
    )
    .await
    .unwrap();
    save_gateway_protected(
        &db,
        Some(rotated.clone()),
        None,
        "rotated password".into(),
        Some(&key),
    )
    .await
    .unwrap();
    assert!(migration_required(&db).await.unwrap());
    assert!(has_gateway_bindings(&db).await.unwrap());
    assert_eq!(
        reveal_binding(&db, &rotated, &key)
            .await
            .unwrap()
            .as_deref(),
        Some("rotated password")
    );
    assert!(reveal_binding(&db, &rotated, &binding_key(2))
        .await
        .is_err());
    assert_eq!(
        reveal_gateway_binding(&db, &rotated, &key)
            .await
            .unwrap()
            .as_deref(),
        Some("rotated password")
    );
    assert!(reveal_gateway_binding(&db, &rotated, &binding_key(2))
        .await
        .is_err());
    assert!(
        save_binding(&db, Some(rotated), None, "downgrade password".into())
            .await
            .is_err()
    );
    assert!(save_gateway_protected(
        &db,
        None,
        None,
        "wrong key password".into(),
        Some(&binding_key(2))
    )
    .await
    .is_err());
    let listed = list_gateway_accounts(&db).await.unwrap();
    for row in listed["groups"].as_array().unwrap() {
        assert_eq!(row["canReveal"], row["id"] != legacy.as_str());
    }
    sqlx::query("DROP TABLE nas_gateway_secrets")
        .execute(&pool)
        .await
        .unwrap();
    assert!(has_gateway_bindings(&db).await.is_err());
}

#[tokio::test]
async fn gateway_binding_migration_rolls_back_and_preserves_identity_and_material() {
    use super::store::{
        has_gateway_bindings, migrate_bindings, migration_required, reveal_binding,
        reveal_gateway_binding, save_gateway_protected, save_protected,
    };

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("identity.sqlite");
    let (old, new) = (binding_key(1), binding_key(2));
    save_binding(&db, None, None, "hash only password".into())
        .await
        .unwrap();
    assert!(!migration_required(&db).await.unwrap());
    let pool = open_pool(&db).await.unwrap();
    let (hash_only, _, _) = single_binding(&pool).await;
    for password in ["first password", "second password"] {
        save_protected(&db, None, None, password.into(), Some(&old))
            .await
            .unwrap();
    }
    save_gateway_protected(&db, None, None, "gateway password".into(), Some(&new))
        .await
        .unwrap();
    let materials = binding_materials(&pool).await.unwrap();
    let identities = "SELECT id, key_hash FROM groups ORDER BY id";
    let before: Vec<(String, Vec<u8>)> = sqlx::query_as(identities).fetch_all(&pool).await.unwrap();
    let secrets_sql =
        "SELECT group_id, nonce, ciphertext FROM nas_gateway_secrets ORDER BY group_id";
    let gateway_before: Vec<(String, Vec<u8>, Vec<u8>)> =
        sqlx::query_as(secrets_sql).fetch_all(&pool).await.unwrap();
    let legacy: Vec<String> =
        sqlx::query_scalar("SELECT group_id FROM nas_secrets ORDER BY group_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    let first = reveal_binding(&db, &legacy[0], &old).await.unwrap();
    let second = reveal_binding(&db, &legacy[1], &old).await.unwrap();
    let nonce: Vec<u8> = sqlx::query_scalar("SELECT nonce FROM nas_secrets WHERE group_id = ?")
        .bind(&legacy[1])
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE nas_secrets SET nonce = X'00' WHERE group_id = ?")
        .bind(&legacy[1])
        .execute(&pool)
        .await
        .unwrap();
    assert!(migrate_bindings(&db, &old, &new).await.is_err());
    assert!(migration_required(&db).await.unwrap());
    assert_eq!(reveal_binding(&db, &legacy[0], &old).await.unwrap(), first);
    assert_eq!(
        reveal_gateway_binding(&db, &legacy[0], &new).await.unwrap(),
        None
    );
    sqlx::query("UPDATE nas_secrets SET nonce = ? WHERE group_id = ?")
        .bind(nonce)
        .bind(&legacy[1])
        .execute(&pool)
        .await
        .unwrap();
    assert!(migrate_bindings(&db, &new, &new).await.is_err());
    assert!(migrate_bindings(&db, &old, &old).await.is_err());
    migrate_bindings(&db, &old, &new).await.unwrap();
    assert!(!migration_required(&db).await.unwrap());
    assert!(has_gateway_bindings(&db).await.unwrap());
    for (group, password) in legacy.iter().zip([first, second]) {
        assert!(reveal_binding(&db, group, &old).await.is_err());
        assert_eq!(reveal_binding(&db, group, &new).await.unwrap(), password);
    }
    assert_eq!(
        reveal_gateway_binding(&db, &hash_only, &new).await.unwrap(),
        None
    );
    assert_eq!(binding_materials(&pool).await.unwrap(), materials);
    assert_eq!(
        sqlx::query_as::<_, (String, Vec<u8>)>(identities)
            .fetch_all(&pool)
            .await
            .unwrap(),
        before
    );
    let after: Vec<(String, Vec<u8>, Vec<u8>)> =
        sqlx::query_as(secrets_sql).fetch_all(&pool).await.unwrap();
    assert_eq!(after.len(), 3);
    assert!(after.contains(&gateway_before[0]));
    migrate_bindings(&db, &old, &new).await.unwrap();
    assert_eq!(
        sqlx::query_as::<_, (String, Vec<u8>, Vec<u8>)>(secrets_sql)
            .fetch_all(&pool)
            .await
            .unwrap(),
        after
    );
}

#[test]
fn public_base_rejects_insecure_and_ambiguous_urls() {
    for base in [
        "http://accounts.example",
        "https://accounts.example/",
        "https://accounts.example/x/",
        "https://accounts.example/x//v1",
        "https://accounts.example/a/../v1",
        "https://accounts.example/x%2fv1",
        "https://accounts.example/x?query",
        "https://accounts.example/x#fragment",
        "https://user@accounts.example/x",
    ] {
        assert!(super::http::public_origin(base).is_err(), "accepted {base}");
    }
    assert!(super::http::public_origin("https://accounts.example").is_ok());
    assert!(super::http::public_origin(BASE).is_ok());
}
