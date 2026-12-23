use axum::{
    Router,
    http::StatusCode,
    routing::{get, post},
};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{RwLock, broadcast};
use tower_http::cors::{Any, CorsLayer};
use tracing::info;

mod handlers;
mod models;

use handlers::emit::emit_handler;
use handlers::websocket::ws_handler;
use models::event::Event;

pub struct AppState {
    pub tx: broadcast::Sender<Event>,
    latest_dashboard_snapshots: RwLock<HashMap<String, Event>>,
}

impl AppState {
    pub async fn publish(&self, event: Event) -> usize {
        self.remember_snapshot(&event).await;
        self.tx.send(event).unwrap_or_else(|_| 0)
    }

    pub async fn latest_dashboard_snapshots(&self) -> Vec<Event> {
        let mut snapshots = self
            .latest_dashboard_snapshots
            .read()
            .await
            .values()
            .cloned()
            .collect::<Vec<_>>();
        snapshots.sort_by(|a, b| a.event_type.cmp(&b.event_type));
        snapshots
    }

    async fn remember_snapshot(&self, event: &Event) {
        if !event.event_type.starts_with("dashboard.") || !event.event_type.ends_with(".updated") {
            return;
        }

        let mut guard = self.latest_dashboard_snapshots.write().await;
        guard.insert(event.event_type.clone(), event.clone());
    }
}

const DEFAULT_BIND_ADDR: &str = "0.0.0.0:3001";
const DEFAULT_BROADCAST_CAPACITY: usize = 4096;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "websocket=info".into()),
        )
        .init();

    let broadcast_capacity = std::env::var("WS_BROADCAST_CAPACITY")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_BROADCAST_CAPACITY);

    let (tx, _) = broadcast::channel::<Event>(broadcast_capacity);

    let state = Arc::new(AppState {
        tx,
        latest_dashboard_snapshots: RwLock::new(HashMap::new()),
    });

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = Router::new()
        .route("/ws", get(ws_handler))
        .route("/emit", post(emit_handler))
        .route("/health", get(health_handler))
        .layer(cors)
        .with_state(state.clone());

    let addr = std::env::var("WS_BIND_ADDR").unwrap_or_else(|_| DEFAULT_BIND_ADDR.to_string());
    info!(
        "Listening on {} with broadcast capacity {}",
        addr, broadcast_capacity
    );

    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

async fn health_handler() -> StatusCode {
    StatusCode::OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(event_type: &str) -> Event {
        Event {
            event_type: event_type.to_string(),
            payload: json!({"resource": event_type}),
            timestamp: "2026-07-22T12:00:00Z".to_string(),
        }
    }

    #[tokio::test]
    async fn retains_every_dashboard_snapshot_but_not_transient_events() {
        let (tx, _) = broadcast::channel(16);
        let state = AppState {
            tx,
            latest_dashboard_snapshots: RwLock::new(HashMap::new()),
        };

        state
            .publish(event("dashboard.tickets_por_estado.updated"))
            .await;
        state.publish(event("dashboard.operacional.updated")).await;
        state.publish(event("ticket.creado")).await;

        let snapshots = state.latest_dashboard_snapshots().await;
        assert_eq!(snapshots.len(), 2);
        assert_eq!(snapshots[0].event_type, "dashboard.operacional.updated");
        assert_eq!(
            snapshots[1].event_type,
            "dashboard.tickets_por_estado.updated"
        );
    }
}
