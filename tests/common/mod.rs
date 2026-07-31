//! Shared test harness.
//!
//! Spins up a `ConfigStore` at a fresh tempdir, the write actor, the broadcast event bus and the
//! full axum `Router`, so each test exercises the same wiring the binary uses. Every test gets
//! its own store — no shared state, no ordering dependencies.
//!
//! contreforts-workspace#58 D8 part 2b, comment 8020's re-verification: this crate opens a store
//! solely to reach `ConfigGraph` -- one handle, on `contreforts-config`, never a second KG-data
//! handle. `spawn_writer`/`ConfigService::new` still take `Arc<contreforts_kg::GraphStore>` today
//! (via `contreforts-kg`'s `config_graph` re-export shim, deleted this same phase --
//! `crates/contreforts-kg/tests/config_graph_shim_deleted.rs`); this harness now builds a
//! `contreforts_config::ConfigStore` instead, so passing it to either function is a type
//! mismatch against current `develop` -- **sanctioned compile-error RED**
//! (`crates/contreforts-kg/CONTRIBUTING.md` §3). Every test in this crate's `tests/` directory
//! that goes through `harness()` (directly or via `mod common;`) fails to build while this file
//! does -- expected: `cargo test --workspace` is unrunnable for the duration of this phase, per
//! the task's own RED discipline.
//!
//! `ConfigStore` is not `Arc`-wrapped here, unlike the `Arc<GraphStore>` this file replaces: it
//! already wraps an `Arc<Store>` internally and documents itself as cheap to clone (see its own
//! doc comment in `contreforts-config/src/lib.rs`). This is a judgment call, not a mandate --
//! flagged in the task report for a2 rather than treated as the only possible shape.

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tower::ServiceExt;

use contreforts_config::ConfigStore;
use contreforts_config_api::{
    AppState, ConfigEvent, ConfigService, build_connector_validator, build_router,
    service::DEFAULT_READ_CONCURRENCY, spawn_writer,
};

#[allow(dead_code)]
pub struct TestHarness {
    pub router: Router,
    pub state: AppState,
    pub events: broadcast::Receiver<ConfigEvent>,
    /// Kept alive for the harness's whole lifetime -- dropping it removes the directory
    /// `ConfigStore::open` below is backed by. Never read directly; its only job is outliving
    /// `state`/`router`.
    _config_dir: tempfile::TempDir,
}

pub fn harness() -> TestHarness {
    let config_dir = tempfile::tempdir().expect("tempdir for config store");
    let store = ConfigStore::open(config_dir.path()).expect("config store opens");
    let (event_tx, events) = broadcast::channel(64);
    // contreforts-config-api#13: exercise the same real, compiled-in product graph the binary
    // does -- not a synthetic validator -- so these HTTP-layer tests prove the actual wiring,
    // acceptance-test included.
    let validator = Arc::new(build_connector_validator().expect("real product graph validates"));
    let command_tx = spawn_writer(store.clone(), event_tx.clone(), 16, Arc::clone(&validator));
    let service = Arc::new(ConfigService::new(
        store,
        command_tx,
        event_tx,
        DEFAULT_READ_CONCURRENCY,
        validator,
    ));
    let state = AppState::new(service);
    let router = build_router(state.clone());
    TestHarness {
        router,
        state,
        events,
        _config_dir: config_dir,
    }
}

/// Issue an HTTP request and return `(status, json-body)`.
/// Empty or non-JSON bodies come back as `Value::Null`.
#[allow(dead_code)]
pub async fn request(
    router: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    let body = match body {
        Some(v) => {
            builder = builder.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&v).expect("serialize request body"))
        }
        None => Body::empty(),
    };
    let req = builder.body(body).expect("build request");
    let response = router.clone().oneshot(req).await.expect("router responds");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("collect body");
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, json)
}

/// Create a company, asserting it worked. Most tests need one before they can
/// configure anything.
#[allow(dead_code)]
pub async fn seed_company(router: &Router, slug: &str) {
    let (status, _) = request(
        router,
        Method::POST,
        "/api/v1/companies",
        Some(json!({ "slug": slug, "name": format!("{slug} Ltd") })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "seeding company '{slug}'");
}

/// Attach a vector store, asserting it worked — the prerequisite for a
/// knowledge base.
#[allow(dead_code)]
pub async fn seed_vector_store(router: &Router, slug: &str, label: &str) {
    let (status, _) = request(
        router,
        Method::POST,
        &format!("/api/v1/companies/{slug}/vector-stores"),
        Some(json!({
            "label": label,
            "kind": "in_memory",
            "url": null,
            "table": null,
            "dimension": 1536
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "seeding vector store '{label}'");
}
