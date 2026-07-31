//! CRUD for Agent *definitions* — the binding of a knowledge base to one or
//! more channels.
//!
//! Distinct from [`crate::routes::agents`], which manages the underlying
//! channel connectors (`matrix`, `smtp`). The path is `/agent-defs` so the two
//! don't collide.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};

use contreforts_config::{AgentConfig, ConfigGraph};
use contreforts_declaration::ConnectorDeclarations;

// contreforts-kg#24 / contreforts-config-api#15: every `ConfigGraph` build in this file uses
// `none()`. Agent-definition CRUD queries hardcoded `core:` predicates only -- it never calls
// `connector_namespace` -- so no connector's declared namespace applies here. `set` below
// already checks that a channel's connector actually exists via `state.service.list_connectors`
// (real declarations, `ConfigService::read_config`), so the connector-touching part of this
// route is already correct.

use crate::error::ApiError;
use crate::routes::companies::load_company;
use crate::routes::knowledge_bases;
use crate::state::AppState;

/// Channel kinds an agent may bind to. Anything else is a typo, and would
/// otherwise be stored happily and fail at dispatch time.
const CHANNEL_KINDS: [&str; 4] = ["matrix", "smtp", "o365", "caldav"];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/companies/{slug}/agent-defs", get(list).post(set))
        .route(
            "/companies/{slug}/agent-defs/{label}",
            get(get_one).delete(remove),
        )
}

async fn list(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Vec<AgentConfig>>, ApiError> {
    load_company(&state, &slug).await?;
    let items = state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none()).list_agents(&slug)
        })
        .await?;
    Ok(Json(items))
}

async fn set(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(config): Json<AgentConfig>,
) -> Result<(StatusCode, Json<AgentConfig>), ApiError> {
    if config.label.trim().is_empty() {
        return Err(ApiError::BadRequest("label must not be empty".into()));
    }
    knowledge_bases::load(&state, &slug, &config.knowledge_base_label).await?;

    // Each channel must name a connector that actually exists on this company,
    // otherwise the agent is configured to speak on a line that isn't wired up.
    let connectors = state.service.list_connectors(slug.clone()).await?;
    for channel in &config.channels {
        if !CHANNEL_KINDS.contains(&channel.kind.as_str()) {
            return Err(ApiError::BadRequest(format!(
                "unknown channel kind '{}' (expected one of: {})",
                channel.kind,
                CHANNEL_KINDS.join(", ")
            )));
        }
        let wired = connectors.iter().any(|c| {
            c.connector_type() == channel.kind && c.label() == Some(channel.label.as_str())
        });
        if !wired {
            return Err(ApiError::NotFound(format!(
                "channel '{}:{}' — no such connector on company '{slug}'",
                channel.kind, channel.label
            )));
        }
    }

    state.service.set_agent(slug, config.clone()).await?;
    Ok((StatusCode::OK, Json(config)))
}

async fn get_one(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<Json<AgentConfig>, ApiError> {
    let (company, lookup) = (slug.clone(), label.clone());
    state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none()).get_agent(&company, &lookup)
        })
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::NotFound(format!("agent '{label}' for company '{slug}'")))
}

async fn remove(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (company, lookup) = (slug.clone(), label.clone());
    let exists = state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none()).get_agent(&company, &lookup)
        })
        .await?;
    if exists.is_none() {
        return Err(ApiError::NotFound(format!(
            "agent '{label}' for company '{slug}'"
        )));
    }
    state.service.remove_agent(slug, label).await?;
    Ok(StatusCode::NO_CONTENT)
}
