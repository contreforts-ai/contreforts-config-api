//! Server bootstrap shared by the `contreforts-config-api` binary and by
//! embedders (a desktop shell, a larger service that also mounts its own
//! routes).

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tracing::info;

use contreforts_config::{
    ConfigStore, ConfigStoreConfig, migrate_config_graph_if_needed,
    migrate_rocksdb_datadir_if_needed,
};
use contreforts_core::GraphConfig;

use crate::auth::{AuthConfig, AuthVerifier};
use crate::service::DEFAULT_READ_CONCURRENCY;
use crate::validator::build_connector_validator;
use crate::{AppState, ConfigService, build_router, spawn_writer};

const COMMAND_BUFFER: usize = 128;
const EVENT_BUFFER: usize = 256;

/// Runtime configuration for [`run`].
#[derive(Debug)]
pub struct ApiServerConfig {
    pub bind: SocketAddr,
    /// The **combined** store's path (`GRAPH_STORE_PATH`) -- contreforts-workspace#58 D8 part
    /// 2b: this crate no longer opens this path as its own store. It is read only as
    /// [`contreforts_config::migrate_config_graph_if_needed`]'s migration source; the crate's
    /// real store is `CONFIG_STORE_PATH`, resolved separately inside [`run`].
    pub graph_store_path: String,
    /// Comma-separated CORS origins, mirrored into `WEBUI_ORIGIN`.
    pub webui_origins: Option<String>,
    pub read_concurrency: Option<usize>,
    /// Fired once the HTTP listener is bound, so embedders can await readiness
    /// instead of polling `/readyz`.
    pub ready: Option<tokio::sync::oneshot::Sender<()>>,
}

impl ApiServerConfig {
    /// Read the configuration from the environment:
    /// `CONFIG_API_BIND` (default `127.0.0.1:8581`), `GRAPH_STORE_PATH`,
    /// `WEBUI_ORIGIN`, `CONFIG_API_READ_CONCURRENCY`.
    ///
    /// `CONFIG_STORE_PATH` is deliberately not read here: [`run`] resolves it itself, via
    /// `contreforts_config::ConfigStoreConfig::from_env()`, the same way it already resolves
    /// `GRAPH_STORE_PATH` above -- see [`run`]'s own doc comment.
    pub fn from_env() -> Result<Self> {
        let bind: SocketAddr = std::env::var("CONFIG_API_BIND")
            .unwrap_or_else(|_| "127.0.0.1:8581".into())
            .parse()
            .context("CONFIG_API_BIND must be a valid socket address (host:port)")?;
        let graph_config = GraphConfig::from_env().context("resolving GRAPH_STORE_PATH")?;
        Ok(Self {
            bind,
            graph_store_path: graph_config.graph_store_path,
            webui_origins: std::env::var("WEBUI_ORIGIN").ok(),
            read_concurrency: std::env::var("CONFIG_API_READ_CONCURRENCY")
                .ok()
                .and_then(|s| s.parse().ok()),
            ready: None,
        })
    }
}

/// Open the config store, run the one-time config-graph migration and the reserved-graph
/// reload, start the write actor, and serve until shutdown.
///
/// contreforts-workspace#58 D8 part 2b (comment 8067's startup contract, restated exactly):
/// this crate now holds one handle, on `contreforts_config::ConfigStore` -- not
/// `contreforts_kg::GraphStore` -- resolved from `CONFIG_STORE_PATH` via
/// `ConfigStoreConfig::from_env()`, mirroring how `config.graph_store_path` is already resolved
/// from `GRAPH_STORE_PATH` in [`ApiServerConfig::from_env`]. `config.graph_store_path` is no
/// longer opened as this crate's own store at all -- it is read only as the *combined* store's
/// path, the migration's source, and `migrate_config_graph_if_needed` opens it itself,
/// transiently, by path. Both the migration and the reserved-graph reload run, and are checked
/// for `Err`, strictly before the listener binds: an unverified config store must never serve a
/// request (part 2a's whole point).
pub async fn run(config: ApiServerConfig) -> Result<()> {
    if let Some(origins) = &config.webui_origins {
        // SAFETY: called during process init, before other threads read env.
        // `cors_layer` reads `WEBUI_ORIGIN` when the router is built below.
        unsafe { std::env::set_var("WEBUI_ORIGIN", origins) };
    }

    let config_store_config =
        ConfigStoreConfig::from_env().context("resolving CONFIG_STORE_PATH")?;
    let config_store = ConfigStore::open(&config_store_config.config_store_path)
        .context("opening config store")?;
    info!(path = %config_store_config.config_store_path, "opened config store");

    // MUST abort startup on Err (comment 8067): an incomplete or unverifiable copy of
    // hand-entered, non-regenerable configuration must never be served from.
    //
    // Runs before `migrate_config_graph_if_needed` below: this recovers `config_store`'s own
    // prior on-disk format (RocksDB, before contreforts-config#22) at its own path -- the far
    // more common case per its doc comment. Running it first means a store that already holds
    // its own recovered `CONFIG_GRAPH` is correctly seen as populated by the combined-store
    // migration below, instead of that migration copying a narrower CONFIG_GRAPH-only slice in
    // first and masking the richer, still-unrecovered RocksDB datadir (which may also hold
    // imported ontology graphs the combined store never had).
    migrate_rocksdb_datadir_if_needed(&config_store)
        .context("migrating the config store's own pre-existing RocksDB datadir")?;
    migrate_config_graph_if_needed(&config.graph_store_path, &config_store)
        .context("migrating the config graph out of the combined store")?;
    config_store
        .reload_product_graph(contreforts_product::PRODUCT_GRAPH_TTL)
        .context("loading the reserved product graph")?;

    // contreforts-config-api#13: built once here, at startup, from the compiled-in product
    // graph, and held for the process's lifetime -- handed to the write actor below and to
    // every read `ConfigService::read_config` performs, never rebuilt per call.
    // `build_connector_validator` itself logs the per-kind report (via `ConnectorValidator::new`)
    // and hard-fails if it covers zero connector kinds.
    let validator = Arc::new(build_connector_validator()?);

    // contreforts-config-api#42 (phase F W7): force the product-graph digest here, before the
    // listener exists, so a graph this process cannot digest is a boot failure rather than a 500
    // the first user to open the config UI discovers. `build_connector_validator` above does NOT
    // already cover this -- it builds contreforts-kg's SHACL-only ConnectorValidator, which never
    // runs contreforts-declaration's D2/D15/entityKind lints, so the two can diverge.
    //
    // Better, not a fix: the graph is exactly as undigestible either way, and a lint tightening
    // in another submodule can still break this crate with no edit here (contreforts-workspace#83
    // did exactly that in phase E). What changes is who finds out, and that an undigestible graph
    // stops costing a full lint-pipeline run per request for the life of the process.
    crate::routes::product_graph::warm()?;

    let (event_tx, _initial_subscriber) = broadcast::channel(EVENT_BUFFER);
    let command_tx = spawn_writer(
        config_store.clone(),
        event_tx.clone(),
        COMMAND_BUFFER,
        Arc::clone(&validator),
    );

    let read_concurrency = config.read_concurrency.unwrap_or(DEFAULT_READ_CONCURRENCY);
    let service = Arc::new(ConfigService::new(
        config_store,
        command_tx,
        event_tx,
        read_concurrency,
        validator,
    ));

    // contreforts-config-api#61: resolved fresh here rather than folded into `ApiServerConfig`
    // (which `ApiServerConfig::from_env` already reads a subset of environment variables into) --
    // deliberately not fail-fast before the config-store checks above: an unverifiable *stored,
    // hand-entered* configuration graph (comment 8067's own wording, restated above) is strictly
    // worse to serve from than a missing OIDC setting, so the store's own integrity is still
    // checked first. Nothing about *this* var's absence should ever be read as "auth is
    // optional" -- `AuthConfig::from_env` itself has no fallback that leaves the API open.
    let auth = Arc::new(AuthVerifier::new(AuthConfig::from_env()?));

    let router = build_router(AppState::new(service, auth));

    let listener = TcpListener::bind(config.bind).await?;
    info!(%config.bind, "contreforts-config-api listening");
    if let Some(ready) = config.ready {
        let _ = ready.send(());
    }

    axum::serve(listener, router).await?;
    Ok(())
}
