//! HTTP API over the contreforts **configuration graph**.
//!
//! `contreforts-config` stores companies, connectors, vector stores, knowledge bases, agents
//! and SPARQL templates in the `cfdata:graph/config` named graph, in its own Oxigraph store --
//! independent of `contreforts-kg`'s knowledge-graph store (contreforts-workspace#58 D8 part
//! 2b). This crate puts a REST surface on that — the read/write plumbing (a write actor, a
//! throttled read path, an event bus) plus the routes — so a product doesn't reimplement it to
//! let operators edit configuration.
//!
//! It is *almost* only configuration: nothing here reconciles, embeds or retrieves.
//!
//! CORRECTED for contreforts/contreforts-workspace#20 criterion 2: this paragraph used to read
//! "Nothing here syncs, reconciles, embeds or retrieves; there are no connector-crate
//! dependencies". The second clause had already been false since contreforts-config-api#4 —
//! `contreforts-product` is a dependency of this crate and pulls in every enabled connector
//! crate, which is how `build_connector_validator` gets a product graph at all. The first is
//! false as of `routes::knowledge_base_data`, which drives a real
//! `contreforts_kg::SyncOrchestrator::pull_all`.
//!
//! That is a deliberate, bounded exception rather than a change of scope, and the maintainer
//! decision on contreforts/contreforts-workspace#20 (2026-08-11) is the reason: wipe-and-re-sync
//! needs **one** implementation, and a route is it, because a framework operator runs a
//! deployment they did not build and may have no shell on the machine. `contreforts-kg` is a
//! dependency for exactly that one route; no other module in this crate holds a `GraphStore`, a
//! `QueryEngine`, an `Indexer` or a `Reconciler`.
//!
//! # Embedding it
//!
//! ```no_run
//! use std::sync::Arc;
//! use std::time::Duration;
//! use contreforts_config_api::{AppState, AuthConfig, AuthVerifier, ConfigService, build_connector_validator, build_router, spawn_writer};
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
//! // contreforts-config-api#61: every mutating route requires a bearer JWT verified against
//! // this issuer/JWKS -- an embedder supplies whatever OIDC provider it already has, or reads
//! // one from the environment via `AuthConfig::from_env()` the way `server::run` does.
//! let auth = Arc::new(AuthVerifier::new(AuthConfig {
//!     issuer: "https://issuer.example.com".to_string(),
//!     jwks_url: "https://issuer.example.com/.well-known/jwks.json".to_string(),
//!     audience: None,
//!     jwks_ttl: Duration::from_secs(300),
//!     http_timeout: Duration::from_secs(10),
//! }));
//! let router = build_router(AppState::new(service, auth));
//! # let _ = router;
//! # Ok(())
//! # }
//! ```
//!
//! Or run it standalone with [`server::run`] / the `contreforts-config-api`
//! binary.

pub mod auth;
pub mod dto;
pub mod error;
pub mod events;
pub mod routes;
pub mod server;
pub mod service;
pub mod state;
pub mod validator;
pub mod worker;

pub use auth::{AuthConfig, AuthError, AuthUser, AuthVerifier};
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
/// | POST | `/companies/{slug}/knowledge-bases/{label}/wipe-and-resync` |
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
///
/// contreforts-config-api#61: every route above except the `GET`s and `POST
/// /graph/sparql/query` (a read despite its verb -- see [`auth`]'s own module doc) requires a
/// valid bearer JWT, enforced by [`auth::auth_gate`], layered here rather than per-route so no
/// future mutating route can be added and forget it.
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
        // contreforts/contreforts-workspace#20 criterion 2: the *data* behind a knowledge base,
        // separate from the CRUD over its definition above -- the same split
        // `vector_store_schema` makes beside `vector_stores`, and here it is D9's own
        // ("wipe is not delete").
        .merge(routes::knowledge_base_data::routes())
        .merge(routes::agents::routes())
        .merge(routes::agent_defs::routes())
        .merge(routes::sparql_templates::routes())
        .merge(routes::graph::routes())
        .merge(routes::product_graph::routes())
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::auth_gate,
        ))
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
