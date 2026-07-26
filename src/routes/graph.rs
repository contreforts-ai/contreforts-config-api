//! Raw SPARQL access to the store.
//!
//! The typed routes cover the config graph's shape; this is the escape hatch
//! for reading it as RDF — which is what the config-graph explorer in the web
//! UI does. `update` is deliberately unrestricted: it can write outside
//! `cfdata:graph/config`, so a deployment that exposes this API beyond an
//! operator audience should gate it at the reverse proxy.

use axum::{Json, Router, extract::State, http::StatusCode, routing::post};

use crate::dto::{SparqlQueryRequest, SparqlQueryResponse, SparqlUpdateRequest};
use crate::error::ApiError;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/graph/sparql/query", post(query))
        .route("/graph/sparql/update", post(update))
}

async fn query(
    State(state): State<AppState>,
    Json(req): Json<SparqlQueryRequest>,
) -> Result<Json<SparqlQueryResponse>, ApiError> {
    let bindings = state.service.sparql_query(req.query).await?;
    Ok(Json(SparqlQueryResponse { bindings }))
}

async fn update(
    State(state): State<AppState>,
    Json(req): Json<SparqlUpdateRequest>,
) -> Result<StatusCode, ApiError> {
    state.service.sparql_update(req.update).await?;
    Ok(StatusCode::NO_CONTENT)
}
