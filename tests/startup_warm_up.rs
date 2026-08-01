//! Phase F item W7 (contreforts/contreforts-config-api#42): the process must refuse to serve
//! when it cannot digest its own compiled-in product graph.
//!
//! ## The gap this closes
//!
//! Startup touches `contreforts_product::PRODUCT_GRAPH_TTL` twice and runs
//! `contreforts_declaration::declarations()` neither time:
//!
//! - `server.rs`'s `config_store.reload_product_graph(PRODUCT_GRAPH_TTL)` -- a store load.
//! - `build_connector_validator()?`, which builds contreforts-kg's SHACL-only
//!   `ConnectorValidator` and hard-fails only on the zero-kinds case.
//!
//! `src/routes/product_graph.rs`'s own doc comment already records this, verbatim:
//! *"NOTE: build_connector_validator() does NOT already guarantee this -- it builds
//! contreforts-kg's SHACL-only ConnectorValidator, which never runs contreforts-declaration's
//! D2/D15/entityKind lints (contreforts-core#26), so the two validators can diverge and this can
//! fail even when startup did not."*
//!
//! The precedent is real: `contreforts-core/declaration/src/lint/core_ns.rs` records that
//! contreforts/contreforts-workspace#83 (E2) shipped a D2 tightening that "went further than
//! specified and rejected *every* `core:`-namespaced subject unconditionally", and names
//! contreforts-product's aggregate `PRODUCT_GRAPH_TTL` as "the graph that actually surfaces the
//! gap". A lint change in another submodule, with no edit to any file in this crate, took this
//! call path down.
//!
//! And the failure is unbounded, not one-shot: the `OnceLock` in `all_connectors()` caches
//! **only on success** -- the `map_err(...)?` returns before `CACHE.get_or_init` is reached -- so
//! a graph that fails `declarations()` re-runs the whole lint pipeline on every request, for the
//! life of the process.
//!
//! ## What the warm-up is, stated plainly
//!
//! `warm()` converts a user-facing 500 into a boot failure. That is **better, not a fix**: the
//! graph is exactly as undigestible either way, and nothing here makes a lint tightening in
//! another submodule any less able to break this crate. What changes is who finds out — the
//! process that was about to serve, instead of the first user to open the config UI.
//!
//! ## Why this file reads source text
//!
//! The behavioural test would be "start `run()` against an undigestible graph and watch it
//! refuse to bind", the shape `tests/startup_migration.rs` uses for the config-store failure.
//! It is not available here: `PRODUCT_GRAPH_TTL` is a `&'static str` compiled in from
//! `contreforts-product`'s `build.rs`, there is no seam through which a test can hand `run()` a
//! different one, and `warm()` deliberately takes no parameter (it is the whole point that it
//! reads the real graph). Adding such a seam would mean the wiring under test is not the wiring
//! that ships.
//!
//! So the digest half is proven behaviourally, by `src/routes/product_graph.rs`'s own unit tests
//! (`build_forms` over an undigestible Turtle is an `Err` naming the kind; `warm()` over the real
//! graph is `Ok`), and this file proves the one remaining thing those cannot see: that `run()`
//! actually calls `warm()`, propagates its `Err`, and does so **before** it binds a listener.
//! Its limits are real -- it would not notice `warm()` being called on a different graph, and it
//! reads text rather than behaviour -- and they are the price of not building a seam into
//! `run()` that production never uses.

/// `src/server.rs`, as text. `include_str!` is relative to *this* file.
const SERVER_RS: &str = include_str!("../src/server.rs");

/// Everything after the last `*/`-free run of doc comment: strip `//`-comments so a call named
/// only in prose cannot satisfy any assertion below.
fn code_only(source: &str) -> String {
    source
        .lines()
        .map(|line| match line.find("//") {
            Some(idx) => &line[..idx],
            None => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn run_warms_the_form_digest_and_propagates_its_error_before_binding_a_listener() {
    let code = code_only(SERVER_RS);

    let warm_at = code.find("warm()").unwrap_or_else(|| {
        panic!(
            "src/server.rs never calls warm(): the process can reach `listening` holding a \
             product graph it cannot digest, and every request to /api/v1/product-graph/forms \
             then re-runs the whole declaration lint pipeline and returns 500 -- for the life of \
             the process, because the OnceLock caches only on success"
        )
    });

    let after = &code[warm_at + "warm()".len()..];
    assert!(
        after.trim_start().starts_with('?'),
        "src/server.rs calls warm() but does not propagate its Err with `?` -- the server would \
         start with an undigestible product graph, which is the entire failure this warm-up \
         exists to turn into a boot failure. Found: {:?}",
        &after[..after.len().min(40)]
    );

    let bind_at = code.find("TcpListener::bind").unwrap_or_else(|| {
        panic!("src/server.rs no longer binds a TcpListener -- this test's premise has moved")
    });
    assert!(
        warm_at < bind_at,
        "src/server.rs calls warm() at byte {warm_at}, *after* TcpListener::bind at {bind_at} -- \
         the process would bind, announce itself listening, and only then discover it cannot \
         digest its own product graph. The warm-up must run before the listener exists"
    );
}
