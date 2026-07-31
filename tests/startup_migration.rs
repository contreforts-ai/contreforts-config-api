//! contreforts-workspace#58 D8 part 2b, task item 4: "config-api's startup runs the migration
//! and aborts if it fails. An unverified config store must not serve requests -- that is the
//! whole point of part 2a."
//!
//! Comment 8067 restates the exact contract part 2b must wire into `server::run`:
//!
//! ```ignore
//! migrate_config_graph_if_needed(&combined_store_path, &config_store)?;   // MUST abort startup on Err
//! config_store.reload_product_graph(PRODUCT_GRAPH_TTL)?;
//! ```
//!
//! Both calls happen on an already-open `contreforts_config::ConfigStore` -- so before either
//! can even run, `run()` must open that store from its own path. Today's `server::run`
//! (`src/server.rs:59-103`) never does: it opens only the combined store
//! (`contreforts_kg::GraphStore::open(&config.graph_store_path)`) and has no notion of a config
//! store at all. This test forces `contreforts_config::ConfigStore::open` to fail (a regular
//! *file* where `CONFIG_STORE_PATH` should be a directory -- the same shape
//! `ConfigStoreError::Open` names) and proves `run()` must abort before ever binding its
//! listener.
//!
//! ## Why this is not a compile-error RED
//!
//! `ApiServerConfig`/`run` do not change shape here -- this file calls them exactly as they are
//! today. The RED is behavioural: today's `run()` does not read `CONFIG_STORE_PATH` at all, so
//! nothing about an unopenable path there stops it from proceeding straight to
//! `axum::serve(...).await`, which then blocks forever (no shutdown signal, no incoming
//! connections). `startup_aborts_before_binding_when_the_config_store_cannot_be_opened` below
//! races `run()`'s own return against its `ready` signal (fires once the listener is bound) and
//! a timeout, and **today all three outcomes are wrong**: it neither returns an `Err` naming the
//! config store, nor keeps `ready` from firing before it should have aborted, nor... in fact
//! today `run()` proceeds to bind and fires `ready` well before any timeout, which the test
//! reports as an explicit failure naming exactly that. Confirmed by running `cargo test -p
//! contreforts-config-api --test startup_migration -- --nocapture` -- see the task report for the
//! verbatim failure text.
//!
//! ## Design assumption flagged for a2
//!
//! This file assumes `run()` resolves the config store's own path via
//! `contreforts_config::ConfigStoreConfig::from_env()` internally (reading `CONFIG_STORE_PATH`
//! itself, mirroring how it already resolves `GRAPH_STORE_PATH` via
//! `contreforts_core::GraphConfig::from_env()` today) rather than `ApiServerConfig` growing a new
//! `config_store_path` field. Both are legitimate designs; this test can only exercise one of
//! them without knowing a2's choice, so it sets the process env var directly rather than
//! constructing a field that may not exist. If a2 chooses the field instead, this file's
//! `ApiServerConfig { .. }` literal will need that field added -- itself a valid compile-error
//! RED, not a defect in this test's premise.

use std::time::Duration;

use tokio::sync::oneshot;

use contreforts_config_api::server::{ApiServerConfig, run};

/// Env vars are process-global; serialize against any other test in this binary that touches
/// `CONFIG_STORE_PATH` (there are none today, but the lock is cheap insurance, matching
/// `contreforts-core::config`'s own `ENV_LOCK` pattern, reused verbatim by
/// `contreforts-connector-stalwart`'s and `contreforts-visio-generator`'s own acceptance tests
/// this same phase).
static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[tokio::test]
async fn startup_aborts_before_binding_when_the_config_store_cannot_be_opened() {
    // A regular FILE where CONFIG_STORE_PATH must be a directory -- Store::open (and so
    // ConfigStore::open) fails on this shape with a named ConfigStoreError::Open, the same
    // failure mode migrate_config_graph_if_needed's own `open_store` helper uses internally.
    let unusable_config_path = std::env::temp_dir().join(format!(
        "contreforts-config-api-startup-test-{}-not-a-directory",
        std::process::id()
    ));
    std::fs::write(&unusable_config_path, b"not a store directory")
        .expect("create the unusable CONFIG_STORE_PATH fixture file");

    // The combined store path, by contrast, is a perfectly good, empty, openable directory --
    // today's single-store open (still all `run()` does) would succeed against it fine. This
    // isolates the failure to the config store specifically, not to "any path is bad."
    let combined_dir = tempfile::tempdir().expect("tempdir for the combined store");

    // The guard only needs to cover the env-var mutation itself, not the `.await` below --
    // `clippy::await_holding_lock` (a2's own fix, not part of a1's original file: `run_fut`'s
    // `tokio::select!` awaits while a plain `std::sync::Mutex` guard was still in scope, which
    // is a deadlock risk on a multi-threaded runtime, not just a lint). Dropped explicitly
    // before `run` is even constructed, rather than left to a scope that would span the await.
    {
        let _guard = ENV_LOCK.lock().unwrap();
        // SAFETY: serialized via ENV_LOCK above.
        unsafe { std::env::set_var("CONFIG_STORE_PATH", &unusable_config_path) };
    }

    let (ready_tx, ready_rx) = oneshot::channel();
    let config = ApiServerConfig {
        bind: "127.0.0.1:0".parse().expect("valid socket address"),
        graph_store_path: combined_dir.path().display().to_string(),
        webui_origins: None,
        read_concurrency: None,
        ready: Some(ready_tx),
    };

    let run_fut = run(config);
    tokio::pin!(run_fut);

    let outcome = tokio::select! {
        result = &mut run_fut => Outcome::Returned(result),
        ready_result = ready_rx => Outcome::SignaledReady(ready_result),
        _ = tokio::time::sleep(Duration::from_secs(3)) => Outcome::TimedOut,
    };

    unsafe { std::env::remove_var("CONFIG_STORE_PATH") };
    let _ = std::fs::remove_file(&unusable_config_path);

    match outcome {
        Outcome::Returned(Err(err)) => {
            let msg = err.to_string();
            assert!(
                msg.to_lowercase().contains("config")
                    || msg.contains(&unusable_config_path.display().to_string()),
                "run() aborted, which is correct, but its error should name the config store or \
                 the unusable CONFIG_STORE_PATH so an operator can tell what failed: {msg:?}"
            );
        }
        Outcome::Returned(Ok(())) => panic!(
            "run() returned Ok(()) despite CONFIG_STORE_PATH pointing at a file, not a \
             directory -- an unverified/unopenable config store must abort startup, not succeed \
             silently (contreforts-workspace#58 D8 part 2b, comment 8067's startup contract)"
        ),
        Outcome::SignaledReady(_) => panic!(
            "run() signaled ready (bound its listener, about to serve requests) despite \
             CONFIG_STORE_PATH being unopenable. The config store must be opened -- and, per \
             comment 8067, migrate_config_graph_if_needed and reload_product_graph run and \
             checked for Err -- strictly BEFORE this point. Today's run() never reads \
             CONFIG_STORE_PATH at all, which is exactly this gap."
        ),
        Outcome::TimedOut => panic!(
            "run() neither returned an error nor signaled ready within 3s -- it is almost \
             certainly blocked inside axum::serve(...).await, having proceeded past every \
             startup check without ever opening or verifying the config store at \
             CONFIG_STORE_PATH. today's run() has no notion of a config store at all, which is \
             exactly this gap -- see this file's own doc comment for the contract it must wire in."
        ),
    }
}

#[allow(dead_code)] // the two payloads are only ever matched, never read -- see the match arms above
enum Outcome {
    Returned(anyhow::Result<()>),
    SignaledReady(Result<(), oneshot::error::RecvError>),
    TimedOut,
}
