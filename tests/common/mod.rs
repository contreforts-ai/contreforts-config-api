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
    let (status, _headers, json) = request_with_headers(router, method, uri, body).await;
    (status, json)
}

/// As [`request`], but also hands back the response headers.
///
/// Phase F W7 (contreforts/contreforts-config-api#42) is the first thing in this crate to put a
/// contract on a *header* -- `ETag` on `/api/v1/product-graph/forms[/{kind}]`, which the webui
/// uses to notice the schema moved under an open tab. [`request`] drops the whole response head,
/// so it cannot see one; this is the same function with the head kept, and `request` is now a
/// thin wrapper over it so the two can never drift.
#[allow(dead_code)]
pub async fn request_with_headers(
    router: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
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
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("collect body");
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, headers, json)
}

/// Every declared connector kind's `sh:path` local-name set, as a literal.
///
/// Byte-identical to the table `tests/product_graph.rs`'s
/// `each_connector_kind_serves_exactly_its_declared_field_set` already holds inline
/// (contreforts-config-api#27). W7 (contreforts-config-api#42) requires the digested
/// `/product-graph/forms` surface to be checked against **the same** seven literal sets rather
/// than a set re-derived from `declarations()` at test time -- a re-derived expectation compares
/// the implementation to itself and passes for any implementation at all.
///
/// It lives here rather than being hoisted out of `tests/product_graph.rs` because W7's own
/// acceptance criteria require that file's seven tests to keep passing **unmodified**. The
/// duplication is prevented from drifting by
/// `tests/product_graph_forms.rs::the_raw_and_digested_surfaces_agree_on_every_declared_field_set`,
/// which asserts this table against the *raw* `/product-graph/connectors` route as well as the
/// digested one: a change to one copy without the other fails there.
#[allow(dead_code)]
pub const DECLARED_FIELD_SETS: &[(&str, &[&str])] = &[
    ("forgejo", &["label", "instanceUrl", "token"]),
    ("gitlab", &["label", "instanceUrl", "token"]),
    (
        "erpnext",
        &["companyName", "instanceUrl", "apiKey", "apiSecret"],
    ),
    ("pennylane", &["token", "baseUrl"]),
    (
        "caldav",
        &[
            "label",
            "instanceUrl",
            "calendarHome",
            "customer",
            "authMode",
            "username",
            "password",
            "token",
        ],
    ),
    (
        "o365",
        &[
            "label",
            "userPrincipal",
            "customer",
            "authMode",
            "tenantId",
            "clientId",
            "clientSecret",
            "token",
            "refreshToken",
        ],
    ),
    (
        "stalwart",
        &[
            "label",
            "jmapBaseUrl",
            "adminUser",
            "adminPass",
            "listenPort",
            "stateDir",
            "dbPath",
            "smtpLocalHost",
            "smtpLocalPort",
            "smtpRelayHost",
            "smtpRelayPort",
            "imipAnchorDomain",
            "ollamaUrl",
            "ollamaModel",
            "ollamaTimeoutSecs",
            "customer",
        ],
    ),
    // contreforts/contreforts-workspace#92: the eighth contributor. Read off
    // `contreforts-visio-generator/declaration.ttl` and confirmed against the live
    // `GET /product-graph/forms/visio`, which returns exactly these six -- the same six
    // `contreforts-config`'s `set_visio_connector` writes.
    (
        "visio",
        &[
            "label",
            "customer",
            "kuttBaseUrl",
            "kuttApiKey",
            "serviceApiKey",
            "listenPort",
        ],
    ),
];

/// Every declared kind's `contreforts:secret true` field set, as a literal.
///
/// **Eight kinds since contreforts/contreforts-workspace#92, and every one of them carries at
/// least one secret.** contreforts-config-api#42 states "six of the seven kinds carry at
/// least one `contreforts:secret true` field"; read off the seven `declaration.ttl` files and
/// confirmed against `contreforts_declaration::form_schemas(PRODUCT_GRAPH_TTL)`, it is all
/// seven -- every kind below has a non-empty set. The issue's own "Round trip, secret half, per
/// kind that has one (6 assertions)" is therefore 7 assertions.
///
/// A literal, not a projection of the served schema's own `secret` flags: a digest that lost the
/// flag on every field would make a self-derived expectation vacuously true while the API served
/// every stored secret in the clear.
#[allow(dead_code)]
pub const DECLARED_SECRET_FIELDS: &[(&str, &[&str])] = &[
    ("forgejo", &["token"]),
    ("gitlab", &["token"]),
    ("erpnext", &["apiKey", "apiSecret"]),
    ("pennylane", &["token"]),
    ("caldav", &["password", "token"]),
    ("o365", &["clientSecret", "token", "refreshToken"]),
    ("stalwart", &["adminPass"]),
    // contreforts/contreforts-workspace#92: visio carries two, both verified elided by a live
    // read-back through `/connector-values/visio/{label}`.
    ("visio", &["kuttApiKey", "serviceApiKey"]),
];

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
