//! HTTP API over the contreforts **configuration graph**.
//!
//! `contreforts-config` stores companies, connectors, vector stores, knowledge bases, agents
//! and SPARQL templates in the `cfdata:graph/config` named graph, in its own Oxigraph store --
//! independent of `contreforts-kg`'s knowledge-graph store (contreforts-workspace#58 D8 part
//! 2b). This crate puts a REST surface on that — the read/write plumbing (a write actor, a
//! throttled read path, an event bus) plus the routes — so a product doesn't reimplement it to
//! let operators edit configuration.
//!
//! It is deliberately *only* configuration. Nothing here syncs, reconciles,
//! embeds or retrieves; there are no connector-crate dependencies, so the
//! binary stays small and the crate compiles without pulling in every adapter.
//!
//! # Embedding it
//!
//! ```no_run
//! use std::sync::Arc;
//! use contreforts_config_api::{AppState, ConfigService, build_connector_validator, build_router, spawn_writer};
//! use contreforts_config_api::service::DEFAULT_READ_CONCURRENCY;
//! use contreforts_config::ConfigStore;
//!
//! # async fn wire() -> anyhow::Result<()> {
//! let store = ConfigStore::open("./config_store")?;
//! let (event_tx, _rx) = tokio::sync::broadcast::channel(256);
//! // contreforts-config-api#13: built once, from the compiled-in product graph, and held for
//! // the process's lifetime -- handed to both the write actor and every read, never rebuilt.
//! let validator = Arc::new(build_connector_validator()?);
//! let command_tx = spawn_writer(store.clone(), event_tx.clone(), 128, Arc::clone(&validator));
//! let service = Arc::new(ConfigService::new(
//!     store,
//!     command_tx,
//!     event_tx,
//!     DEFAULT_READ_CONCURRENCY,
//!     validator,
//! ));
//! let router = build_router(AppState::new(service));
//! # let _ = router;
//! # Ok(())
//! # }
//! ```
//!
//! Or run it standalone with [`server::run`] / the `contreforts-config-api`
//! binary.

pub mod dto;
pub mod error;
pub mod events;
pub mod routes;
pub mod server;
pub mod service;
pub mod state;
pub mod validator;
pub mod worker;

pub use error::ApiError;
pub use events::ConfigEvent;
pub use server::{ApiServerConfig, run as run_config_api};
pub use service::ConfigService;
pub use state::AppState;
pub use validator::build_connector_validator;
pub use worker::{WriteCommand, spawn_writer};

use axum::Router;
use tower_http::cors::{Any, CorsLayer};

/// Build the full `/api/v1` router with the given application state.
///
/// Mounted paths:
///
/// | method | path |
/// |---|---|
/// | GET | `/healthz`, `/readyz` |
/// | GET POST | `/companies` |
/// | GET PUT DELETE | `/companies/{slug}` |
/// | GET POST | `/companies/{slug}/connectors` |
/// | GET DELETE | `/companies/{slug}/connectors/{connector}` (`?label=`) |
/// | GET PUT DELETE | `/companies/{slug}/connector-values/{kind}` |
/// | GET PUT DELETE | `/companies/{slug}/connector-values/{kind}/{label}` |
/// | GET PUT DELETE | `/companies/{slug}/connectors/{connector}/{label}/mappings` |
/// | GET | `/companies/{slug}/connectors/{connector}/{label}/mappings/resolve` |
/// | GET POST | `/companies/{slug}/vector-stores` |
/// | GET DELETE | `/companies/{slug}/vector-stores/{label}` |
/// | GET POST | `/companies/{slug}/knowledge-bases` |
/// | GET DELETE | `/companies/{slug}/knowledge-bases/{label}` |
/// | GET POST | `/companies/{slug}/agents/{matrix,smtp}` |
/// | GET DELETE | `/companies/{slug}/agents/{matrix,smtp}/{label}` |
/// | GET POST | `/companies/{slug}/agent-defs` |
/// | GET DELETE | `/companies/{slug}/agent-defs/{label}` |
/// | GET POST | `/companies/{slug}/sparql-templates` |
/// | GET DELETE | `/companies/{slug}/sparql-templates/{label}` |
/// | POST | `/companies/{slug}/sparql-templates/ensure-defaults` |
/// | POST | `/graph/sparql/query`, `/graph/sparql/update` |
/// | GET | `/product-graph/connectors`, `/product-graph/connectors/{kind}` |
/// | GET | `/product-graph/forms`, `/product-graph/forms/{kind}` (`ETag`) |
///
/// CORS comes from `WEBUI_ORIGIN` when set (comma-separated allow-list),
/// otherwise `Any`.
pub fn build_router(state: AppState) -> Router {
    let api = Router::new()
        .merge(routes::health::routes())
        .merge(routes::companies::routes())
        .merge(routes::connectors::routes())
        .merge(routes::connector_values::routes())
        .merge(routes::mappings::routes())
        .merge(routes::vector_stores::routes())
        // contreforts-config-api#25: the backing *schema* of a vector store,
        // separate from the CRUD over its configuration above.
        .merge(routes::vector_store_schema::routes())
        .merge(routes::knowledge_bases::routes())
        .merge(routes::agents::routes())
        .merge(routes::agent_defs::routes())
        .merge(routes::sparql_templates::routes())
        .merge(routes::graph::routes())
        .merge(routes::product_graph::routes())
        .with_state(state);

    Router::new().nest("/api/v1", api).layer(cors_layer())
}

fn cors_layer() -> CorsLayer {
    use axum::http::{HeaderValue, Method};

    let base = CorsLayer::new()
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers(Any);

    match std::env::var("WEBUI_ORIGIN") {
        Ok(raw) if !raw.trim().is_empty() => {
            let origins: Vec<HeaderValue> = raw
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .filter_map(|o| HeaderValue::from_str(o).ok())
                .collect();
            if origins.is_empty() {
                base.allow_origin(Any)
            } else {
                base.allow_origin(origins)
            }
        }
        _ => base.allow_origin(Any),
    }
}
