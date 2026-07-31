//! CRUD for KnowledgeBase definitions — the binding of a named graph IRI to the
//! vector store its embeddings are written into.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};

use contreforts_config::{ConfigGraph, KnowledgeBaseConfig};
use contreforts_declaration::ConnectorDeclarations;

// contreforts-kg#24 / contreforts-config-api#15: every `ConfigGraph` build in this file uses
// `none()`. KnowledgeBase CRUD and `list_agents` (used here only to find agents that still
// reference a KB) query hardcoded `core:` predicates -- neither ever calls
// `connector_namespace` -- so no connector's declared namespace applies to any read/write in
// this file.

use crate::error::ApiError;
use crate::routes::companies::load_company;
use crate::routes::vector_stores;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/companies/{slug}/knowledge-bases", get(list).post(set))
        .route(
            "/companies/{slug}/knowledge-bases/{label}",
            get(get_one).delete(remove),
        )
}

async fn list(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Vec<KnowledgeBaseConfig>>, ApiError> {
    load_company(&state, &slug).await?;
    let items = state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none()).list_knowledge_bases(&slug)
        })
        .await?;
    Ok(Json(items))
}

async fn set(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(config): Json<KnowledgeBaseConfig>,
) -> Result<(StatusCode, Json<KnowledgeBaseConfig>), ApiError> {
    if config.label.trim().is_empty() {
        return Err(ApiError::BadRequest("label must not be empty".into()));
    }
    // The vector store label is a reference into the same company's config.
    // Resolving it here turns a silent dangling pointer into a 404 at the point
    // the mistake is made.
    vector_stores::load(&state, &slug, &config.vector_store_label).await?;

    state
        .service
        .set_knowledge_base(slug, config.clone())
        .await?;
    Ok((StatusCode::OK, Json(config)))
}

async fn get_one(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<Json<KnowledgeBaseConfig>, ApiError> {
    Ok(Json(load(&state, &slug, &label).await?))
}

async fn remove(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    load(&state, &slug, &label).await?;

    // contreforts-workspace#58 D9 ("wipe is not delete"): the referential guard -- refusing a
    // delete while a connector (any of the eleven kinds) or an agent still references this KB --
    // now lives in `ConfigGraph::remove_knowledge_base` itself, not here. It used to be a
    // route-level check for agents only, which is exactly the shape D5's own guard originally
    // missed one layer down (`Agent` is not a connector kind): a KB deleted out from under a
    // connector that still targeted it was never caught at all. `ApiError::status` maps the
    // resulting `ConfigGraphError::KbDeleteBlockedByConnector` / `::KbDeleteBlockedByAgent` to
    // 409, the same status this route used to construct by hand for the agent case.
    state.service.remove_knowledge_base(slug, label).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn load(
    state: &AppState,
    slug: &str,
    label: &str,
) -> Result<KnowledgeBaseConfig, ApiError> {
    let (company, lookup) = (slug.to_string(), label.to_string());
    state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none())
                .get_knowledge_base(&company, &lookup)
        })
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("knowledge base '{label}' for company '{slug}'")))
}
