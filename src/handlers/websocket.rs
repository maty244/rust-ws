use axum::extract::ws::{Message, WebSocket};
use axum::{
    extract::{State, WebSocketUpgrade},
    response::Response,
};
use std::sync::Arc;
use tracing::{debug, warn};

use crate::AppState;

pub async fn ws_handler(ws: WebSocketUpgrade, State(state): State<Arc<AppState>>) -> Response {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(mut socket: WebSocket, state: Arc<AppState>) {
    let mut rx = state.tx.subscribe();

    debug!("WebSocket client connected");

    for snapshot in state.latest_dashboard_snapshots().await {
        let json = match serde_json::to_string(&snapshot) {
            Ok(s) => s,
            Err(e) => {
                warn!("Failed to serialize dashboard snapshot: {}", e);
                return;
            }
        };

        if socket.send(Message::Text(json.into())).await.is_err() {
            debug!("WebSocket client disconnected before receiving snapshot");
            return;
        }
    }

    loop {
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Text(text))) if text.contains("\"type\":\"ping\"") => {
                        if socket.send(Message::Text(r#"{"type":"pong"}"#.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        debug!("WebSocket client disconnected");
                        break;
                    }
                    Some(Err(error)) => {
                        warn!("WebSocket receive error: {}", error);
                        break;
                    }
                    _ => {}
                }
            }
            received = rx.recv() => {
                match received {
                    Ok(event) => {
                        let json = match serde_json::to_string(&event) {
                            Ok(s) => s,
                            Err(e) => {
                                warn!("Failed to serialize event: {}", e);
                                continue;
                            }
                        };

                        if socket.send(Message::Text(json.into())).await.is_err() {
                            debug!("WebSocket client disconnected");
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        warn!("WebSocket client lagged, missed {} messages; replaying snapshots", n);
                        for snapshot in state.latest_dashboard_snapshots().await {
                            let Ok(json) = serde_json::to_string(&snapshot) else {
                                continue;
                            };
                            if socket.send(Message::Text(json.into())).await.is_err() {
                                return;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        debug!("Broadcast channel closed");
                        break;
                    }
                }
            }
        }
    }
}
