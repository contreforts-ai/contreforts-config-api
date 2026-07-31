//! Group → customer mappings for the forge connectors.
//!
//! A forge organisation (Forgejo) or group (GitLab) maps to a customer slug.
//! Resolution walks parent paths, so mapping `acme` also covers
//! `acme/backend/api` unless a nearer ancestor overrides it — that inheritance
//! is why `resolve` is a separate endpoint from `list`.
//!
//! Group paths contain slashes, so they travel as a `?group_path=` query
//! parameter rather than a path segment.

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
};
use serde::Deserialize;

use contreforts_config::ConfigGraph;
use contreforts_declaration::ConnectorDeclarations;

use crate::dto::{GroupMapping, ResolvedCustomer, SetGroupMappingRequest};
use crate::error::ApiError;
use crate::routes::companies::load_company;
use crate::state::AppState;

/// Connector types that carry group hierarchies.
const FORGE_TYPES: [&str; 2] = ["forgejo", "gitlab"];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/companies/{slug}/connectors/{connector}/{label}/mappings",
            get(list).put(set).delete(remove),
        )
        .route(
            "/companies/{slug}/connectors/{connector}/{label}/mappings/resolve",
            get(resolve),
        )
}

#[derive(Debug, Deserialize)]
struct GroupPathQuery {
    group_path: String,
}

fn check_forge(connector: &str) -> Result<(), ApiError> {
    if FORGE_TYPES.contains(&connector) {
        Ok(())
    } else {
        Err(ApiError::BadRequest(format!(
            "group mappings apply to forge connectors only (expected one of: {}), got '{connector}'",
            FORGE_TYPES.join(", ")
        )))
    }
}

/// Confirm the company exists and actually has this forge connector instance.
///
/// A mapping is keyed on `(type, label)` but stored as its own subject, so
/// without this a typo in the label writes a mapping nothing will ever read —
/// silently, and with a `200`.
async fn require_forge_connector(
    state: &AppState,
    slug: &str,
    connector: &str,
    label: &str,
) -> Result<(), ApiError> {
    check_forge(connector)?;
    load_company(state, slug).await?;

    let exists = state
        .service
        .list_connectors(slug.to_string())
        .await?
        .iter()
        .any(|c| c.connector_type() == connector && c.label() == Some(label));

    if exists {
        Ok(())
    } else {
        Err(ApiError::NotFound(format!(
            "connector '{connector}:{label}' for company '{slug}'"
        )))
    }
}

async fn list(
    State(state): State<AppState>,
    Path((slug, connector, label)): Path<(String, String, String)>,
) -> Result<Json<Vec<GroupMapping>>, ApiError> {
    require_forge_connector(&state, &slug, &connector, &label).await?;
    // contreforts-kg#24 / contreforts-config-api#15: `list_group_mappings` reads a separate
    // "group mapping" entity (`namespaces::group_mapping_iri`) whose fields (`groupPath`,
    // `mapsToCustomer`, `connectorType`, `connectorLabel`) are hardcoded `core:` predicates --
    // `connector_type`/`connector_label` are stored as plain string *values*, never resolved
    // through `connector_namespace`. So this stays correct with `none()` even though `connector`
    // here is always `forgejo` or `gitlab` (forgejo already has a real declaration today) --
    // `require_forge_connector` above is what actually checks the connector exists, and it goes
    // through `ConfigService::list_connectors` (real declarations).
    let mappings = state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none())
                .list_group_mappings(&slug, &connector, &label)
        })
        .await?
        .into_iter()
        .map(|(group_path, customer_slug)| GroupMapping {
            group_path,
            customer_slug,
        })
        .collect();
    Ok(Json(mappings))
}

async fn set(
    State(state): State<AppState>,
    Path((slug, connector, label)): Path<(String, String, String)>,
    Json(req): Json<SetGroupMappingRequest>,
) -> Result<(StatusCode, Json<GroupMapping>), ApiError> {
    require_forge_connector(&state, &slug, &connector, &label).await?;
    if req.group_path.trim().is_empty() {
        return Err(ApiError::BadRequest("group_path must not be empty".into()));
    }
    if req.customer_slug.trim().is_empty() {
        return Err(ApiError::BadRequest(
            "customer_slug must not be empty".into(),
        ));
    }
    state
        .service
        .set_group_mapping(
            slug,
            connector,
            label,
            req.group_path.clone(),
            req.customer_slug.clone(),
        )
        .await?;
    Ok((
        StatusCode::OK,
        Json(GroupMapping {
            group_path: req.group_path,
            customer_slug: req.customer_slug,
        }),
    ))
}

/// Resolve the customer for a group path, following parent inheritance.
///
/// Returns `{ "customer_slug": null }` rather than a 404 when nothing matches:
/// "this group has no owner" is an answer, not a missing resource.
async fn resolve(
    State(state): State<AppState>,
    Path((slug, connector, label)): Path<(String, String, String)>,
    Query(query): Query<GroupPathQuery>,
) -> Result<Json<ResolvedCustomer>, ApiError> {
    require_forge_connector(&state, &slug, &connector, &label).await?;
    // contreforts-kg#24 / contreforts-config-api#15: same reasoning as `list` above --
    // `get_customer_for_group` only reads the group-mapping entity's hardcoded `core:`
    // predicates, never a connector's declared namespace.
    let customer_slug = state
        .service
        .read(move |store| {
            ConfigGraph::new(store, ConnectorDeclarations::none()).get_customer_for_group(
                &slug,
                &connector,
                &label,
                &query.group_path,
            )
        })
        .await?;
    Ok(Json(ResolvedCustomer { customer_slug }))
}

async fn remove(
    State(state): State<AppState>,
    Path((slug, connector, label)): Path<(String, String, String)>,
    Query(query): Query<GroupPathQuery>,
) -> Result<StatusCode, ApiError> {
    require_forge_connector(&state, &slug, &connector, &label).await?;
    state
        .service
        .remove_group_mapping(slug, connector, label, query.group_path)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
