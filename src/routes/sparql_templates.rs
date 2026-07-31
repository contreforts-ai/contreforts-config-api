//! CRUD for the per-company SPARQL templates used by semantic retrieval.
//!
//! `contreforts-config` has stored these since the config graph gained
//! `set_sparql_template`, but nothing exposed them over HTTP — editing a
//! template meant a CLI call or a raw SPARQL UPDATE. They are configuration, so
//! they belong here.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};

use contreforts_config::ConfigGraph;
use contreforts_config::SparqlTemplateConfig;
use contreforts_declaration::ConnectorDeclarations;

// contreforts-kg#24 / contreforts-config-api#15: every `ConfigGraph` build in this file uses
// `none()`. SPARQL template CRUD queries hardcoded `core:` predicates only -- it never calls
// `connector_namespace` -- so no connector's declared namespace applies here.

use crate::error::ApiError;
use crate::routes::companies::load_company;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/companies/{slug}/sparql-templates", get(list).post(set))
        .route(
            "/companies/{slug}/sparql-templates/{label}",
            get(get_one).delete(remove),
        )
        .route(
            "/companies/{slug}/sparql-templates/ensure-defaults",
            post(ensure_defaults),
        )
}

async fn list(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Vec<SparqlTemplateConfig>>, ApiError> {
    load_company(&state, &slug).await?;
    let items = state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none()).list_sparql_templates(&slug)
        })
        .await?;
    Ok(Json(items))
}

async fn set(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(config): Json<SparqlTemplateConfig>,
) -> Result<(StatusCode, Json<SparqlTemplateConfig>), ApiError> {
    if config.label.trim().is_empty() {
        return Err(ApiError::BadRequest("label must not be empty".into()));
    }
    if config.pattern.trim().is_empty() {
        return Err(ApiError::BadRequest("pattern must not be empty".into()));
    }
    state
        .service
        .set_sparql_template(slug, config.clone())
        .await?;
    Ok((StatusCode::OK, Json(config)))
}

async fn get_one(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<Json<SparqlTemplateConfig>, ApiError> {
    let (company, lookup) = (slug.clone(), label.clone());
    state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none())
                .get_sparql_template(&company, &lookup)
        })
        .await?
        .map(Json)
        .ok_or_else(|| {
            ApiError::NotFound(format!("sparql template '{label}' for company '{slug}'"))
        })
}

async fn remove(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (company, lookup) = (slug.clone(), label.clone());
    let exists = state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none())
                .get_sparql_template(&company, &lookup)
        })
        .await?;
    if exists.is_none() {
        return Err(ApiError::NotFound(format!(
            "sparql template '{label}' for company '{slug}'"
        )));
    }
    state.service.remove_sparql_template(slug, label).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Seed the built-in template set for a company. Idempotent — existing
/// templates with the same labels are left alone by `ConfigGraph`.
async fn ensure_defaults(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Vec<SparqlTemplateConfig>>, ApiError> {
    load_company(&state, &slug).await?;
    state.service.ensure_default_templates(slug.clone()).await?;
    let items = state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none()).list_sparql_templates(&slug)
        })
        .await?;
    Ok(Json(items))
}
