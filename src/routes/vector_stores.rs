//! Typed CRUD for VectorStore connectors (multi-instance, label-scoped).
//!
//! These are also reachable through [`crate::routes::connectors`] as
//! `type: "vector_store"`; this module exists because knowledge bases reference
//! vector stores *by label*, so the UI needs to list and pick them on their own.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};

use contreforts_config::{
    ConfigGraph, ConnectorConfig, VectorStoreConnectorConfig, VectorStoreKind,
};
use contreforts_declaration::ConnectorDeclarations;

use crate::error::ApiError;
use crate::routes::companies::load_company;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/companies/{slug}/vector-stores", get(list).post(set))
        .route(
            "/companies/{slug}/vector-stores/{label}",
            get(get_one).delete(remove),
        )
}

async fn list(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Vec<VectorStoreConnectorConfig>>, ApiError> {
    load_company(&state, &slug).await?;
    // contreforts-kg#24 / contreforts-config-api#15: vector_store is connector data, so this
    // must resolve through the real declarations, not `none()`.
    let items = state
        .service
        .read_config(move |cfg| cfg.list_vector_store_connectors(&slug))
        .await?;
    Ok(Json(items))
}

async fn set(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(config): Json<VectorStoreConnectorConfig>,
) -> Result<(StatusCode, Json<VectorStoreConnectorConfig>), ApiError> {
    if config.label.trim().is_empty() {
        return Err(ApiError::BadRequest("label must not be empty".into()));
    }
    // A pgvector store without a URL is unusable, and the failure would only
    // surface later when something tries to build the backend.
    if config.kind == VectorStoreKind::Pgvector
        && config.url.as_deref().unwrap_or("").trim().is_empty()
    {
        return Err(ApiError::BadRequest(
            "url is required when kind is 'pgvector'".into(),
        ));
    }
    if config.dimension == 0 {
        return Err(ApiError::BadRequest(
            "dimension must be greater than 0".into(),
        ));
    }

    state
        .service
        .set_connector(slug, ConnectorConfig::VectorStore(config.clone()))
        .await?;
    Ok((StatusCode::OK, Json(config)))
}

async fn get_one(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<Json<VectorStoreConnectorConfig>, ApiError> {
    Ok(Json(load(&state, &slug, &label).await?))
}

async fn remove(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    load(&state, &slug, &label).await?;

    // Refuse to orphan a knowledge base. Deleting the store its embeddings live
    // in would leave the KB pointing at nothing, and the error would not
    // surface until the next indexing or retrieval run.
    // contreforts-kg#24 / contreforts-config-api#15: `list_knowledge_bases` queries hardcoded
    // `core:` predicates only -- it never calls `connector_namespace` -- so no connector's
    // declared namespace applies to this dependents check.
    let (company, target) = (slug.clone(), label.clone());
    let dependents = state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none()).list_knowledge_bases(&company)
        })
        .await?
        .into_iter()
        .filter(|kb| kb.vector_store_label == target)
        .map(|kb| kb.label)
        .collect::<Vec<_>>();
    if !dependents.is_empty() {
        return Err(ApiError::Conflict(format!(
            "vector store '{label}' is still referenced by knowledge base(s): {}",
            dependents.join(", ")
        )));
    }

    state
        .service
        .remove_connector(slug, "vector_store".into(), Some(label))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn load(
    state: &AppState,
    slug: &str,
    label: &str,
) -> Result<VectorStoreConnectorConfig, ApiError> {
    let (company, lookup) = (slug.to_string(), label.to_string());
    // contreforts-kg#24 / contreforts-config-api#15: vector_store is connector data, so this
    // must resolve through the real declarations, not `none()`.
    state
        .service
        .read_config(move |cfg| cfg.get_vector_store_connector(&company, &lookup))
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("vector store '{label}' for company '{slug}'")))
}
