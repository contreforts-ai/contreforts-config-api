//! Company CRUD — the root of the config graph. Every connector, knowledge
//! base, agent and template hangs off a company slug.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};

use contreforts_config::{CompanyConfig, ConfigGraph};
use contreforts_declaration::ConnectorDeclarations;

// contreforts-kg#24 / contreforts-config-api#15: every `ConfigGraph` build in this file uses
// `none()`. `list_companies`/`get_company` query only hardcoded `core:` predicates
// (`config_graph.rs`'s Company CRUD never calls `connector_namespace`), so no connector's
// declared namespace is ever in play here -- unlike most of this crate's other routes, this
// stays true regardless of what C7 declares.

use crate::dto::{CompanyResponse, CreateCompanyRequest, UpdateCompanyRequest};
use crate::error::ApiError;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/companies", get(list).post(create))
        .route("/companies/{slug}", get(get_one).put(update).delete(remove))
}

async fn list(State(state): State<AppState>) -> Result<Json<Vec<CompanyConfig>>, ApiError> {
    let companies = state
        .service
        .read(|store| ConfigGraph::new(store, ConnectorDeclarations::none()).list_companies())
        .await?;
    Ok(Json(companies))
}

async fn create(
    State(state): State<AppState>,
    Json(req): Json<CreateCompanyRequest>,
) -> Result<(StatusCode, Json<CompanyConfig>), ApiError> {
    let slug = req.slug.trim().to_string();
    if slug.is_empty() {
        return Err(ApiError::BadRequest("slug must not be empty".into()));
    }
    // The slug lands in an IRI (`cfdata:company/{slug}`); anything that would
    // need escaping there is rejected at the edge rather than producing a
    // company that can be created but not addressed.
    if !slug
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(ApiError::BadRequest(
            "slug must contain only ASCII letters, digits, '-' or '_'".into(),
        ));
    }

    let existing = {
        let slug = slug.clone();
        state
            .service
            .read(move |store| {
                ConfigGraph::new(store, ConnectorDeclarations::none()).get_company(&slug)
            })
            .await?
    };
    if existing.is_some() {
        return Err(ApiError::Conflict(format!(
            "company '{slug}' already exists"
        )));
    }

    let cfg = CompanyConfig {
        slug,
        name: req.name,
    };
    state.service.add_company(cfg.clone()).await?;
    Ok((StatusCode::CREATED, Json(cfg)))
}

async fn get_one(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<CompanyResponse>, ApiError> {
    let company = load_company(&state, &slug).await?;
    let connectors = state.service.list_connectors(slug).await?;
    Ok(Json(CompanyResponse {
        slug: company.slug,
        name: company.name,
        connectors,
    }))
}

async fn update(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(req): Json<UpdateCompanyRequest>,
) -> Result<Json<CompanyConfig>, ApiError> {
    // `add_company` is an upsert, so guard on existence first — otherwise a PUT
    // to an unknown slug would silently create it.
    load_company(&state, &slug).await?;
    let cfg = CompanyConfig {
        slug,
        name: req.name,
    };
    state.service.add_company(cfg.clone()).await?;
    Ok(Json(cfg))
}

async fn remove(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    load_company(&state, &slug).await?;
    state.service.remove_company(slug).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Fetch a company or fail with a 404 naming it.
pub(crate) async fn load_company(state: &AppState, slug: &str) -> Result<CompanyConfig, ApiError> {
    let lookup = slug.to_string();
    state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none()).get_company(&lookup)
        })
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("company '{slug}'")))
}
