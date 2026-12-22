//! Single-port ingress for the bundled, loopback-only Link node. Never forward
//! HTTP headers, credentials or a caller-selected address to the node.
use axum::{
    extract::ws::{Message, WebSocketUpgrade},
    http::StatusCode,
    response::Response,
    routing::get,
    Router,
};
use futures_util::{SinkExt, StreamExt};
use std::{sync::Arc, time::Duration};
use tokio::{sync::Semaphore, time::timeout};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Message as NodeMessage},
};

const LIMIT: usize = 1024 * 1024;
const IDLE: Duration = Duration::from_secs(120);

pub fn local_link_router(port: u16) -> Router {
    let slots = Arc::new(Semaphore::new(128));
    Router::new().route("/mesh/et/", get(move |ws: WebSocketUpgrade| async move {
        let permit = slots.try_acquire_owned().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let config = WebSocketConfig::default().max_frame_size(Some(LIMIT)).max_message_size(Some(LIMIT));
        let (mut node, _) = timeout(Duration::from_secs(5), connect_async_with_config(
            format!("ws://127.0.0.1:{port}/"), Some(config), true,
        )).await.map_err(|_| StatusCode::GATEWAY_TIMEOUT)?.map_err(|_| StatusCode::BAD_GATEWAY)?;
        Ok::<Response, StatusCode>(ws.max_frame_size(LIMIT).max_message_size(LIMIT).on_upgrade(move |mut client| async move {
            let _permit = permit;
            // EasyTier carries only binary messages. Each WebSocket endpoint
            // handles its own ping/pong. Bound stalled reads and writes.
            loop {
                tokio::select! {
                    msg = client.recv() => match msg {
                        Some(Ok(Message::Binary(bytes))) => {
                            if !matches!(timeout(IDLE, node.send(NodeMessage::Binary(bytes))).await, Ok(Ok(()))) { break; }
                        }
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => (),
                        _ => break,
                    },
                    msg = node.next() => match msg {
                        Some(Ok(NodeMessage::Binary(bytes))) => {
                            if !matches!(timeout(IDLE, client.send(Message::Binary(bytes))).await, Ok(Ok(()))) { break; }
                        }
                        Some(Ok(NodeMessage::Ping(_) | NodeMessage::Pong(_))) => (),
                        _ => break,
                    },
                    _ = tokio::time::sleep(IDLE) => break,
                }
            }
        }))
    }))
}
