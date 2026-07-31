//! Typed CRUD for the agent *channel* connectors: Matrix and SMTP.
//!
//! Both are also reachable through [`crate::routes::connectors`]; these routes
//! exist because agent definitions reference channels by `(kind, label)`, so the
//! UI lists them per kind while composing an agent.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};

use contreforts_config::{
    ConfigGraph, ConnectorConfig, MatrixConnectorConfig, SmtpConnectorConfig,
};
use contreforts_declaration::ConnectorDeclarations;

use crate::error::ApiError;
use crate::routes::companies::load_company;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/companies/{slug}/agents/matrix",
            get(list_matrix).post(set_matrix),
        )
        .route(
            "/companies/{slug}/agents/matrix/{label}",
            get(get_matrix).delete(remove_matrix),
        )
        .route(
            "/companies/{slug}/agents/smtp",
            get(list_smtp).post(set_smtp),
        )
        .route(
            "/companies/{slug}/agents/smtp/{label}",
            get(get_smtp).delete(remove_smtp),
        )
}

// ── Matrix ────────────────────────────────────────────────────────────────────

async fn list_matrix(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Vec<MatrixConnectorConfig>>, ApiError> {
    load_company(&state, &slug).await?;
    // contreforts-kg#24 / contreforts-config-api#15: matrix is connector data, so this must
    // resolve through the real declarations, not `none()`.
    let items = state
        .service
        .read_config(move |cfg| cfg.list_matrix_connectors(&slug))
        .await?;
    Ok(Json(items))
}

async fn set_matrix(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(config): Json<MatrixConnectorConfig>,
) -> Result<(StatusCode, Json<MatrixConnectorConfig>), ApiError> {
    if config.label.trim().is_empty() {
        return Err(ApiError::BadRequest("label must not be empty".into()));
    }
    state
        .service
        .set_connector(slug, ConnectorConfig::Matrix(config.clone()))
        .await?;
    Ok((StatusCode::OK, Json(config)))
}

async fn get_matrix(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<Json<MatrixConnectorConfig>, ApiError> {
    let (company, lookup) = (slug.clone(), label.clone());
    // contreforts-kg#24 / contreforts-config-api#15: matrix is connector data, so this must
    // resolve through the real declarations, not `none()`.
    state
        .service
        .read_config(move |cfg| cfg.get_matrix_connector(&company, &lookup))
        .await?
        .map(Json)
        .ok_or_else(|| {
            ApiError::NotFound(format!("matrix connector '{label}' for company '{slug}'"))
        })
}

async fn remove_matrix(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    remove_channel(&state, slug, "matrix", label).await
}

// ── SMTP ──────────────────────────────────────────────────────────────────────

async fn list_smtp(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Vec<SmtpConnectorConfig>>, ApiError> {
    load_company(&state, &slug).await?;
    // contreforts-kg#24 / contreforts-config-api#15: smtp is connector data, so this must
    // resolve through the real declarations, not `none()`.
    let items = state
        .service
        .read_config(move |cfg| cfg.list_smtp_connectors(&slug))
        .await?;
    Ok(Json(items))
}

async fn set_smtp(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(config): Json<SmtpConnectorConfig>,
) -> Result<(StatusCode, Json<SmtpConnectorConfig>), ApiError> {
    if config.label.trim().is_empty() {
        return Err(ApiError::BadRequest("label must not be empty".into()));
    }
    if config.port == 0 {
        return Err(ApiError::BadRequest("port must be greater than 0".into()));
    }
    state
        .service
        .set_connector(slug, ConnectorConfig::Smtp(config.clone()))
        .await?;
    Ok((StatusCode::OK, Json(config)))
}

async fn get_smtp(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<Json<SmtpConnectorConfig>, ApiError> {
    let (company, lookup) = (slug.clone(), label.clone());
    // contreforts-kg#24 / contreforts-config-api#15: smtp is connector data, so this must
    // resolve through the real declarations, not `none()`.
    state
        .service
        .read_config(move |cfg| cfg.get_smtp_connector(&company, &lookup))
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::NotFound(format!("smtp connector '{label}' for company '{slug}'")))
}

async fn remove_smtp(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    remove_channel(&state, slug, "smtp", label).await
}

// ── shared ────────────────────────────────────────────────────────────────────

/// Delete a channel connector, refusing while an agent still binds to it.
async fn remove_channel(
    state: &AppState,
    slug: String,
    kind: &str,
    label: String,
) -> Result<StatusCode, ApiError> {
    let (company, wanted_kind, wanted_label) = (slug.clone(), kind.to_string(), label.clone());
    // contreforts-kg#24 / contreforts-config-api#15: `list_agents` queries hardcoded `core:`
    // predicates only -- it never calls `connector_namespace` -- so no connector's declared
    // namespace applies to this dependents check, unlike the matrix/smtp reads above.
    let dependents = state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none()).list_agents(&company)
        })
        .await?
        .into_iter()
        .filter(|a| {
            a.channels
                .iter()
                .any(|c| c.kind == wanted_kind && c.label == wanted_label)
        })
        .map(|a| a.label)
        .collect::<Vec<_>>();
    if !dependents.is_empty() {
        return Err(ApiError::Conflict(format!(
            "{kind} connector '{label}' is still bound by agent(s): {}",
            dependents.join(", ")
        )));
    }

    state
        .service
        .remove_connector(slug, kind.to_string(), Some(label))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
