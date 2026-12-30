//! Single-port ingress for the bundled, loopback-only Link node. Never forward
//! HTTP headers, HTTP credentials or a caller-selected address to the node.
use axum::{
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    http::StatusCode,
    response::Response,
    routing::get,
    Router,
};
use futures_util::{SinkExt, StreamExt};
use sqlx::{Sqlite, SqlitePool, Transaction};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::{Notify, Semaphore},
    time::timeout,
};
use tokio_websockets::{ClientBuilder, Limits, Message as NodeMessage, WebSocketStream};

use crate::link_token::{JoinClaims, JoinTokenSigner, JoinTokenVerifier};

const LIMIT: usize = 1024 * 1024;
const IDLE: Duration = Duration::from_secs(120);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
type NodeSocket = WebSocketStream<TcpStream>;

async fn connect_node(port: u16) -> Result<NodeSocket, StatusCode> {
    let connect = async {
        let stream = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
        stream.set_nodelay(true)?;
        let uri = format!("ws://127.0.0.1:{port}/").parse()?;
        let (node, _) = ClientBuilder::from_uri(uri)
            .limits(Limits::default().max_payload_len(Some(LIMIT)))
            .connect_on(stream)
            .await?;
        Ok::<_, anyhow::Error>(node)
    };
    timeout(HANDSHAKE_TIMEOUT, connect)
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
        .map_err(|_| StatusCode::BAD_GATEWAY)
}

pub fn local_link_router(port: u16) -> Router {
    let slots = Arc::new(Semaphore::new(128));
    Router::new().route(
        "/mesh/et/",
        get(move |ws: WebSocketUpgrade| async move {
            let permit = slots
                .try_acquire_owned()
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            let node = connect_node(port).await?;
            Ok::<Response, StatusCode>(ws.max_frame_size(LIMIT).max_message_size(LIMIT).on_upgrade(
                move |client| async move {
                    let _permit = permit;
                    forward(client, node).await;
                },
            ))
        }),
    )
}

pub(super) fn nas_router(port: u16, admission: NasLink) -> Router {
    let slots = Arc::new(Semaphore::new(128));
    Router::new().route(
        "/mesh/et/",
        get(move |ws: WebSocketUpgrade| async move {
            let permit = slots
                .try_acquire_owned()
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            Ok::<Response, StatusCode>(ws.max_frame_size(LIMIT).max_message_size(LIMIT).on_upgrade(
                move |client| async move {
                    let _permit = permit;
                    forward_nas(client, port, admission).await;
                },
            ))
        }),
    )
}

async fn forward_nas(mut client: WebSocket, port: u16, admission: NasLink) {
    let handshake = async {
        let first = loop {
            match client.recv().await?.ok()? {
                Message::Binary(bytes) => break bytes,
                Message::Ping(_) | Message::Pong(_) => (),
                _ => return None,
            }
        };
        let revoked = admission.redeem(&first).await?;
        Some((first, revoked))
    };
    let Ok(Some((first, revoked))) = timeout(HANDSHAKE_TIMEOUT, handshake).await else {
        return;
    };
    tokio::select! {
        biased;
        _ = revoked.notified() => (),
        _ = async {
            let Ok(mut node) = connect_node(port).await else { return; };
            let sent = timeout(HANDSHAKE_TIMEOUT, node.send(NodeMessage::binary(first))).await;
            if matches!(sent, Ok(Ok(()))) {
                forward(client, node).await;
            }
        } => (),
    }
}

async fn forward(mut client: WebSocket, mut node: NodeSocket) {
    loop {
        tokio::select! {
            msg = client.recv() => match msg {
                Some(Ok(Message::Binary(bytes))) => {
                    if !matches!(timeout(IDLE, node.send(NodeMessage::binary(bytes))).await, Ok(Ok(()))) { break; }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => (),
                _ => break,
            },
            msg = node.next() => match msg {
                Some(Ok(message)) if message.is_binary() => {
                    let bytes = message.into_payload().into();
                    if !matches!(timeout(IDLE, client.send(Message::Binary(bytes))).await, Ok(Ok(()))) { break; }
                }
                Some(Ok(message)) if message.is_ping() || message.is_pong() => (),
                _ => break,
            },
            _ = tokio::time::sleep(IDLE) => break,
        }
    }
}

#[derive(Clone)]
pub(crate) struct NasLink {
    pub(super) identity_path: PathBuf,
    pub(super) identity: SqlitePool,
    pub(super) directory: Arc<SqlitePool>,
    pub(super) verifier: JoinTokenVerifier,
}

impl NasLink {
    pub(crate) async fn issue(
        &self,
        signer: &JoinTokenSigner,
        access: &str,
        network: &str,
        group: &str,
        device: &str,
    ) -> Result<(String, JoinClaims), StatusCode> {
        let (mut tx, enrollment) = crate::jbots::enrollment::register(
            &self.identity,
            &self.directory,
            access,
            group,
            device,
        )
        .await?;
        let (token, claims) = signer.mint(network, group, device, chrono::Utc::now().timestamp());
        let unavailable = |_| StatusCode::SERVICE_UNAVAILABLE;
        sqlx::query("DELETE FROM nas_link_tickets WHERE expires_at <= unixepoch()")
            .execute(&mut *tx)
            .await
            .map_err(unavailable)?;
        let saved = sqlx::query("INSERT INTO nas_link_tickets(id,enrollment_id,device_id,expires_at)
            SELECT ?,?,?,? WHERE (SELECT count(*) FROM nas_link_tickets WHERE enrollment_id=?) < 128")
            .bind(&claims.jti).bind(&enrollment).bind(device).bind(claims.exp).bind(&enrollment)
            .execute(&mut *tx).await.map_err(unavailable)?;
        if saved.rows_affected() == 0 {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        tx.commit().await.map_err(unavailable)?;
        Ok((token, claims))
    }

    async fn redeem(&self, first: &[u8]) -> Option<Arc<Notify>> {
        let (network, token) = handshake::credentials(first)?;
        let claims = self
            .verifier
            .verify(token, network, chrono::Utc::now().timestamp())
            .ok()?;
        let mut tx = self.identity.begin_with("BEGIN IMMEDIATE").await.ok()?;
        let enrollment: String = sqlx::query_scalar(
            "SELECT t.enrollment_id FROM nas_link_tickets t
            JOIN devices d ON d.id=t.enrollment_id JOIN groups g ON g.id=d.group_id
            WHERE t.id=? AND t.device_id=? AND t.expires_at=? AND t.expires_at>unixepoch()
            AND g.id=? AND g.enabled=1 AND d.refresh_expires_at>unixepoch()",
        )
        .bind(&claims.jti)
        .bind(&claims.dev)
        .bind(claims.exp)
        .bind(&claims.acct)
        .fetch_optional(&mut *tx)
        .await
        .ok()??;
        // Issuance may race directory registration on old clients. Never route
        // without the exact verified mapping, even if the signature is valid.
        let mapped: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM jbots_enrollments
            WHERE user_id=? AND device_id=? AND enrollment_id=?)",
        )
        .bind(&claims.acct)
        .bind(&claims.dev)
        .bind(&enrollment)
        .fetch_one(self.directory.as_ref())
        .await
        .ok()?;
        if !mapped {
            return None;
        }
        // Redeemed tokens can reconnect until expiry for compatibility with
        // existing EasyTier nodes, which retry with the same signed token.
        sqlx::query("UPDATE nas_link_tickets SET redeemed=1 WHERE id=?")
            .bind(&claims.jti)
            .execute(&mut *tx)
            .await
            .ok()?;
        let revoked = Arc::new(Notify::new());
        {
            let mut active = ACTIVE.lock().expect("Link registry poisoned");
            active.retain(|entry| entry.revoked.strong_count() > 0);
            // Register before releasing SQLite's writer lock so removal cannot
            // miss a socket whose authentication just succeeded.
            active.push(Active {
                path: self.identity_path.clone(),
                group: claims.acct,
                enrollment,
                revoked: Arc::downgrade(&revoked),
            });
        }
        tx.commit().await.ok()?;
        Some(revoked)
    }
}

struct Active {
    path: PathBuf,
    group: String,
    enrollment: String,
    revoked: Weak<Notify>,
}
static ACTIVE: Mutex<Vec<Active>> = Mutex::new(Vec::new());

pub(crate) async fn commit_revocation(
    tx: Transaction<'static, Sqlite>,
    path: &Path,
    group: &str,
    enrollment: Option<&str>,
) -> anyhow::Result<()> {
    let path = tokio::fs::canonicalize(path).await?;
    let group = group.to_owned();
    let enrollment = enrollment.map(str::to_owned);
    // Keep cancellation coupled to a successful commit even if the admin
    // request drops its future while the commit is in flight.
    tokio::spawn(async move {
        tx.commit().await?;
        ACTIVE
            .lock()
            .expect("Link registry poisoned")
            .retain(|entry| {
                let Some(revoked) = entry.revoked.upgrade() else {
                    return false;
                };
                if entry.path == path
                    && entry.group == group
                    && enrollment.as_ref().is_none_or(|id| id == &entry.enrollment)
                {
                    revoked.notify_one();
                    return false;
                }
                true
            });
        crate::jbots::revocations::changed();
        Ok::<_, sqlx::Error>(())
    })
    .await??;
    Ok(())
}

mod handshake;
