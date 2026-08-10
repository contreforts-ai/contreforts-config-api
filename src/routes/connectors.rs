//! Generic connector CRUD.
//!
//! One set of endpoints covers every connector type, because the body *is*
//! [`contreforts_config::ConnectorConfig`] — an enum tagged by `type`. Multi-instance
//! connectors (everything except `erpnext` and `pennylane`) carry a `label`;
//! single-instance ones ignore it.
//!
//! Typed convenience routes exist alongside these for the kinds the config UI
//! edits on their own screens: see [`crate::routes::vector_stores`] and
//! [`crate::routes::agents`].

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
};
use serde::Deserialize;

use contreforts_config::ConnectorConfig;

use crate::dto::SetConnectorRequest;
use crate::error::ApiError;
use crate::routes::companies::load_company;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/companies/{slug}/connectors", get(list).post(set))
        .route(
            "/companies/{slug}/connectors/{connector}",
            get(get_one).delete(remove),
        )
}

/// `?label=` selects one instance of a multi-instance connector type.
#[derive(Debug, Deserialize)]
pub struct LabelQuery {
    pub label: Option<String>,
}

async fn list(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Vec<ConnectorConfig>>, ApiError> {
    load_company(&state, &slug).await?;
    Ok(Json(state.service.list_connectors(slug).await?))
}

async fn set(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(config): Json<SetConnectorRequest>,
) -> Result<(StatusCode, Json<ConnectorConfig>), ApiError> {
    if let Some(label) = config.label()
        && label.trim().is_empty()
    {
        return Err(ApiError::BadRequest(format!(
            "'{}' is a multi-instance connector — label must not be empty",
            config.connector_type()
        )));
    }
    state.service.set_connector(slug, config.clone()).await?;
    // The echo is the caller's own request body, so it reaches this point
    // without passing through the graph reader that elides a write-only field.
    // `contreforts-config-api#25`: a vector store's `admin_url` would otherwise
    // come straight back out of this route.
    Ok((
        StatusCode::OK,
        Json(crate::routes::vector_stores::without_write_only_fields(
            config,
        )),
    ))
}

async fn get_one(
    State(state): State<AppState>,
    Path((slug, connector)): Path<(String, String)>,
    Query(query): Query<LabelQuery>,
) -> Result<Json<ConnectorConfig>, ApiError> {
    let connectors = state.service.list_connectors(slug.clone()).await?;
    let found = connectors.into_iter().find(|c| {
        c.connector_type() == connector
            // A label-less request matches the single instance of a
            // single-instance connector, or the first of a multi-instance one.
            && query.label.as_deref().is_none_or(|l| c.label() == Some(l))
    });
    found
        .ok_or_else(|| match &query.label {
            Some(label) => ApiError::NotFound(format!(
                "connector '{connector}' with label '{label}' for company '{slug}'"
            )),
            None => ApiError::NotFound(format!("connector '{connector}' for company '{slug}'")),
        })
        .map(Json)
}

async fn remove(
    State(state): State<AppState>,
    Path((slug, connector)): Path<(String, String)>,
    Query(query): Query<LabelQuery>,
) -> Result<StatusCode, ApiError> {
    state
        .service
        .remove_connector(slug, connector, query.label)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
