//! Server bootstrap shared by the `contreforts-config-api` binary and by
//! embedders (a desktop shell, a larger service that also mounts its own
//! routes).

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tracing::info;

use contreforts_core::GraphConfig;
use contreforts_kg::GraphStore;

use crate::service::DEFAULT_READ_CONCURRENCY;
use crate::{AppState, ConfigService, build_router, spawn_writer};

const COMMAND_BUFFER: usize = 128;
const EVENT_BUFFER: usize = 256;

/// Runtime configuration for [`run`].
#[derive(Debug)]
pub struct ApiServerConfig {
    pub bind: SocketAddr,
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

/// Open the store, start the write actor, and serve until shutdown.
pub async fn run(config: ApiServerConfig) -> Result<()> {
    if let Some(origins) = &config.webui_origins {
        // SAFETY: called during process init, before other threads read env.
        // `cors_layer` reads `WEBUI_ORIGIN` when the router is built below.
        unsafe { std::env::set_var("WEBUI_ORIGIN", origins) };
    }

    let store = Arc::new(GraphStore::open(&config.graph_store_path)?);
    info!(path = %config.graph_store_path, "opened oxigraph store");

    let (event_tx, _initial_subscriber) = broadcast::channel(EVENT_BUFFER);
    let command_tx = spawn_writer(Arc::clone(&store), event_tx.clone(), COMMAND_BUFFER);

    let read_concurrency = config.read_concurrency.unwrap_or(DEFAULT_READ_CONCURRENCY);
    let service = Arc::new(ConfigService::new(
        store,
        command_tx,
        event_tx,
        read_concurrency,
    ));

    let router = build_router(AppState::new(service));

    let listener = TcpListener::bind(config.bind).await?;
    info!(%config.bind, "contreforts-config-api listening");
    if let Some(ready) = config.ready {
        let _ = ready.send(());
    }

    axum::serve(listener, router).await?;
    Ok(())
}
