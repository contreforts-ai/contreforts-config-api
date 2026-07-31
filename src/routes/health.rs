use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use serde_json::json;

use contreforts_config::ConfigGraph;
use contreforts_declaration::ConnectorDeclarations;

use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
}

/// Liveness: the process is up. Never touches the store.
async fn healthz() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

/// Readiness: the store answers a trivial config-graph read.
///
/// Unlike a bare `{"status":"ready"}` this exercises the real read path, so a
/// store that opened but can't be queried fails the probe (503) instead of
/// being sent traffic.
async fn readyz(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    match state
        .service
        // contreforts-kg#24 / contreforts-config-api#15: this probe only exercises
        // `list_companies`, which queries hardcoded `core:` predicates -- no connector
        // namespace is ever in play here, so `none()` is correct.
        .read(|store| ConfigGraph::new(store, ConnectorDeclarations::none()).list_companies())
        .await
    {
        Ok(_) => (StatusCode::OK, Json(json!({ "status": "ready" }))),
        Err(e) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "degraded", "error": e.to_string() })),
        ),
    }
}
