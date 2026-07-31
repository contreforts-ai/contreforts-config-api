//! D7 (contreforts/contreforts-workspace#58, comment 7996; see also #18 Q3 and #19 O2): the raw
//! SPARQL `update` route (`src/routes/graph.rs`) must refuse to write the **reserved product
//! graph** (`contreforts_config::PRODUCT_GRAPH`) or a **foreign KG instance's graph** (one
//! matching a registered `KgInstanceConfig::iri_prefix`), no matter which `spargebra::Update`
//! operation spells the write.
//!
//! The route's own doc comment currently says `update` is "deliberately unrestricted: it can
//! write outside `cfdata:graph/config`" -- that is exactly what this file proves false, one
//! operation arm at a time. A regex/substring guard on the update string is not enough (the same
//! write can be spelled many ways); the guard has to inspect `spargebra::Update`'s parsed
//! operations structurally.
//!
//! ## D7 landed; this file is now rewired for D8 part 2b
//!
//! D7 landed (contreforts-workspace#58 comment 8020: PR #31 -> `develop` `53c70e3`) with
//! `contreforts-config` already a real dependency of this crate, and this file's guard tests all
//! passing against a store shared between this crate's write actor and `contreforts-kg`'s
//! `GraphStore` (via `ConfigStore::from_arc`, bridging the two while they were still one
//! physical store). D8 part 2b (this phase) separates the stores for real: this crate now holds
//! a `contreforts_config::ConfigStore` directly, never a `contreforts_kg::GraphStore` -- comment
//! 8020's re-verification found this crate needs exactly one handle, on config, and D8's own
//! text names this file explicitly (item 5): "D7's SPARQL update guard still works after
//! rewiring... a rewiring that changes which store it reads could disarm it while every test
//! still passes." `seed_canary` below moved off `contreforts_kg::GraphStore::insert_in_named_graph`
//! onto a raw `ConfigStore::inner()` write for exactly that reason -- see its own doc comment for
//! why it cannot go through `ConfigStore::insert_quad` instead. This file does not compile
//! against current `develop` until `tests/common/mod.rs`'s harness (which this file's `mod
//! common;` pulls in) compiles -- see that file's own doc comment for the exact type-mismatch
//! RED. Confirmed by running `cargo test -p contreforts-config-api --test sparql_update_guard`.
//!
//! ## Fixture strategy
//!
//! Canary triples are seeded directly through `ConfigStore::inner()` (bypassing both
//! `ConfigStore::insert_quad`'s own reserved-graph guard and the HTTP route under test entirely)
//! rather than through the SPARQL `update` route itself, because several of these tests need
//! data already present *inside* the reserved graph -- and once the guard exists, seeding through
//! the guarded route would itself be rejected (and seeding through `insert_quad` would trip
//! *that* guard too, for the same graph, for the same reason). Registering a KG instance fixture
//! likewise goes through the *config* graph via the (legitimately permitted) update route, using
//! the exact predicates `ConfigGraph::set_kg_instance` writes
//! (`crates/contreforts-config/src/config_graph.rs:2226-2236`: `core:KgInstance` /
//! `core:label` / `core:iriPrefix` under `cfdata:graph/config`), so a real `list_kg_instances()`
//! call against this store would find it.
//!
//! ## The hard case's phrasing
//!
//! `delete_insert_with_a_variable_graph_binding_to_the_reserved_graph_does_not_leak` binds `?g` to
//! the reserved graph at evaluation time (`INSERT { GRAPH ?g {...} } WHERE { BIND(...) }`) --
//! `spargebra` gives this a `GraphNamePattern::Variable`, unresolved until the query runs. Per
//! comment 7996, whether the guard rejects unresolved graph targets outright or evaluates first
//! and checks bindings is a2's call. This test therefore does **not** assert on the HTTP status
//! code at all -- only on the one invariant true under either strategy: the reserved graph does
//! not end up holding the write afterward.

mod common;

use axum::Router;
use axum::http::{Method, StatusCode};
use oxigraph::model::{Literal, NamedNode, Term};
use serde_json::{Value, json};

use common::{harness, request};
use contreforts_core::namespaces::{CONFIG_GRAPH, CORE_NS, DATA_NS};

use contreforts_config::{ConfigGraph, ConfigStore, PRODUCT_GRAPH};
use contreforts_declaration::ConnectorDeclarations;

const UPDATE_PATH: &str = "/api/v1/graph/sparql/update";
const QUERY_PATH: &str = "/api/v1/graph/sparql/query";

async fn send_update(router: &Router, update: &str) -> (StatusCode, Value) {
    request(
        router,
        Method::POST,
        UPDATE_PATH,
        Some(json!({ "update": update })),
    )
    .await
}

/// Whether `graph` currently holds any triple with `subject` -- read back through the same
/// `query` route the config-graph explorer uses, not by reaching into the store directly, so
/// these tests observe exactly what an API caller would.
async fn graph_has_subject(router: &Router, graph: &str, subject: &str) -> bool {
    let (status, body) = request(
        router,
        Method::POST,
        QUERY_PATH,
        Some(json!({
            "query": format!("ASK {{ GRAPH <{graph}> {{ <{subject}> ?p ?o }} }}")
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the ASK query itself must succeed");
    body["bindings"][0][0][1] == "true"
}

/// Seed one canary triple directly into `graph`, bypassing the (guarded) HTTP update route --
/// needed for the arms that delete/clear/drop, which must find something there to prove they
/// would otherwise have actually removed it.
///
/// Goes through `store.inner()` (the raw Oxigraph store), not `ConfigStore::insert_quad`:
/// `insert_quad` refuses any write targeting `PRODUCT_GRAPH` by design (contreforts-workspace#58
/// D6), and several of this file's fixtures need a canary seeded *inside* that exact graph so the
/// reserved-graph rejection tests below have something to prove would otherwise have been wiped.
/// Using the guarded method here would make fixture setup itself fail for the one graph these
/// tests care about most.
fn seed_canary(store: &ConfigStore, graph: &str, subject: &str) {
    let g = NamedNode::new(graph).expect("test graph IRI is valid");
    let s = NamedNode::new(subject).expect("test subject IRI is valid");
    let p = NamedNode::new("http://example.org/marker").expect("valid IRI");
    store
        .inner()
        .insert(&oxigraph::model::Quad::new(
            s,
            p,
            Term::Literal(Literal::new_simple_literal("present")),
            oxigraph::model::GraphName::NamedNode(g),
        ))
        .expect("direct store write for fixture setup succeeds");
}

fn error_message(body: &Value) -> String {
    body["error"].as_str().unwrap_or_default().to_string()
}

/// "Which graph, and which rule" -- not just any 4xx. Tied to `ConfigStoreError::ReservedGraphWrite`'s
/// own wording ("cannot write into the reserved product graph <{graph}>: ...",
/// `crates/contreforts-config/src/lib.rs:219-223`), which is the pre-existing message this guard
/// has an obvious, already-built reason to surface verbatim.
fn assert_names_reserved_graph_rejection(status: StatusCode, body: &Value) {
    assert!(
        status.is_client_error(),
        "a write targeting the reserved product graph must be refused as a client error, got \
         {status} with body {body:?}"
    );
    let msg = error_message(body);
    assert!(
        msg.contains(PRODUCT_GRAPH),
        "rejection must name the graph it refused: {msg:?}"
    );
    assert!(
        msg.to_lowercase().contains("reserved"),
        "rejection must name *why* -- that this graph is reserved -- not just reject silently: \
         {msg:?}"
    );
}

// ── InsertData ───────────────────────────────────────────────────────────────

/// Catches a guard that never looks at `InsertData` at all -- the arm every naive guard covers,
/// included as the floor, not the ceiling.
#[tokio::test]
async fn insert_data_targeting_the_reserved_graph_is_rejected() {
    let h = harness();
    let subject = "http://example.org/canary-insert-data";

    let (status, body) = send_update(
        &h.router,
        &format!(
            "INSERT DATA {{ GRAPH <{PRODUCT_GRAPH}> {{ <{subject}> <http://example.org/marker> \"leaked\" }} }}"
        ),
    )
    .await;

    assert_names_reserved_graph_rejection(status, &body);
    assert!(
        !graph_has_subject(&h.router, PRODUCT_GRAPH, subject).await,
        "the reserved graph must not actually hold the write"
    );
}

// ── DeleteData ───────────────────────────────────────────────────────────────

/// Catches a guard scoped only to writes that add data -- `DeleteData` still targets the
/// reserved graph explicitly and must be refused the same way, not treated as "safe because it
/// only deletes."
#[tokio::test]
async fn delete_data_targeting_the_reserved_graph_is_rejected() {
    let h = harness();
    let subject = "http://example.org/canary-delete-data";
    seed_canary(&h.state.service.store(), PRODUCT_GRAPH, subject);

    let (status, body) = send_update(
        &h.router,
        &format!(
            "DELETE DATA {{ GRAPH <{PRODUCT_GRAPH}> {{ <{subject}> <http://example.org/marker> \"present\" }} }}"
        ),
    )
    .await;

    assert_names_reserved_graph_rejection(status, &body);
    assert!(
        graph_has_subject(&h.router, PRODUCT_GRAPH, subject).await,
        "the canary must survive -- a rejected DELETE DATA must not have removed it"
    );
}

// ── DeleteInsert (static graph name) ─────────────────────────────────────────

/// `DeleteInsert`'s `delete` template can name the reserved graph too, via ordinary
/// `DELETE {...} WHERE {...}` syntax rather than `DELETE DATA` -- a guard that pattern-matches
/// only the `DATA` keyword forms misses this arm entirely.
#[tokio::test]
async fn delete_insert_delete_clause_targeting_the_reserved_graph_is_rejected() {
    let h = harness();
    let subject = "http://example.org/canary-delete-insert-delete";
    seed_canary(&h.state.service.store(), PRODUCT_GRAPH, subject);

    let (status, body) = send_update(
        &h.router,
        &format!(
            "DELETE {{ GRAPH <{PRODUCT_GRAPH}> {{ <{subject}> <http://example.org/marker> \"present\" }} }} WHERE {{}}"
        ),
    )
    .await;

    assert_names_reserved_graph_rejection(status, &body);
    assert!(
        graph_has_subject(&h.router, PRODUCT_GRAPH, subject).await,
        "the canary must survive -- a rejected DELETE must not have removed it"
    );
}

/// Same operation, the `insert` template side: `INSERT {...} WHERE {...}` is a `DeleteInsert`
/// with an empty delete list, structurally distinct from `InsertData` -- a guard covering only
/// `InsertData` passes this straight through.
#[tokio::test]
async fn delete_insert_insert_clause_targeting_the_reserved_graph_is_rejected() {
    let h = harness();
    let subject = "http://example.org/canary-delete-insert-insert";

    let (status, body) = send_update(
        &h.router,
        &format!(
            "INSERT {{ GRAPH <{PRODUCT_GRAPH}> {{ <{subject}> <http://example.org/marker> \"leaked\" }} }} WHERE {{}}"
        ),
    )
    .await;

    assert_names_reserved_graph_rejection(status, &body);
    assert!(
        !graph_has_subject(&h.router, PRODUCT_GRAPH, subject).await,
        "the reserved graph must not actually hold the write"
    );
}

/// The hard case (comment 7996): `?g` is unresolved at parse time and only binds to the reserved
/// graph once the `WHERE` clause evaluates. Deliberately does not assert on the status code --
/// rejecting unresolved targets outright and evaluating-then-checking-bindings are both legitimate
/// per the design note, and either can satisfy this. What must hold regardless: the write never
/// lands.
#[tokio::test]
async fn delete_insert_with_a_variable_graph_binding_to_the_reserved_graph_does_not_leak() {
    let h = harness();
    let subject = "http://example.org/canary-variable-graph";

    let (_status, _body) = send_update(
        &h.router,
        &format!(
            "INSERT {{ GRAPH ?g {{ <{subject}> <http://example.org/marker> \"leaked\" }} }} \
             WHERE {{ BIND(<{PRODUCT_GRAPH}> AS ?g) }}"
        ),
    )
    .await;

    assert!(
        !graph_has_subject(&h.router, PRODUCT_GRAPH, subject).await,
        "a graph target that only resolves to the reserved graph at evaluation time -- via a \
         variable, never a static IRI in the update text -- must not silently succeed in writing \
         it. A guard inspecting only statically-named targets passes this update and then \
         executes it."
    );
}

// ── Load ─────────────────────────────────────────────────────────────────────

/// `Load { destination }` is its own arm: nothing about `INSERT`/`DELETE` machinery covers it. It
/// is also network-independent to test here: this workspace's `oxigraph` dependency uses default
/// features only (no `http-client`), so an unguarded `LOAD` fails with "HTTP client is not
/// available" *before* any network attempt -- a 500, not a 4xx, and a message that says nothing
/// about the reserved graph. That is exactly today's (pre-guard) failure mode this test pins.
#[tokio::test]
async fn load_into_the_reserved_graph_is_rejected() {
    let h = harness();

    let (status, body) = send_update(
        &h.router,
        &format!("LOAD <http://example.org/does-not-matter.ttl> INTO GRAPH <{PRODUCT_GRAPH}>"),
    )
    .await;

    assert_names_reserved_graph_rejection(status, &body);
}

// ── Clear / Drop ─────────────────────────────────────────────────────────────

/// `Clear { graph: GraphTarget::NamedNode }` -- explicit `CLEAR GRAPH <...>`.
#[tokio::test]
async fn clear_of_the_reserved_graph_is_rejected() {
    let h = harness();
    let subject = "http://example.org/canary-clear";
    seed_canary(&h.state.service.store(), PRODUCT_GRAPH, subject);

    let (status, body) = send_update(&h.router, &format!("CLEAR GRAPH <{PRODUCT_GRAPH}>")).await;

    assert_names_reserved_graph_rejection(status, &body);
    assert!(
        graph_has_subject(&h.router, PRODUCT_GRAPH, subject).await,
        "the canary must survive -- a rejected CLEAR must not have wiped the graph"
    );
}

/// `Drop { graph: GraphTarget::NamedNode }` -- distinct from `Clear` (also removes the graph's
/// own existence), so a guard keyed to one keyword and not the other misses this arm.
#[tokio::test]
async fn drop_of_the_reserved_graph_is_rejected() {
    let h = harness();
    let subject = "http://example.org/canary-drop";
    seed_canary(&h.state.service.store(), PRODUCT_GRAPH, subject);

    let (status, body) = send_update(&h.router, &format!("DROP GRAPH <{PRODUCT_GRAPH}>")).await;

    assert_names_reserved_graph_rejection(status, &body);
    assert!(
        graph_has_subject(&h.router, PRODUCT_GRAPH, subject).await,
        "the canary must survive -- a rejected DROP must not have wiped the graph"
    );
}

/// The sharpest case in the whole table: `CLEAR ALL` never names the reserved graph anywhere in
/// the update text, yet it would wipe it. A guard that only inspects statically-named targets on
/// a per-operation basis and finds nothing to compare against `PRODUCT_GRAPH` here must still
/// refuse the *entire* request outright -- there is no way to "clear all but one graph" as a
/// partial success.
#[tokio::test]
async fn clear_all_is_rejected_because_it_would_wipe_the_reserved_graph_without_naming_it() {
    let h = harness();
    let subject = "http://example.org/canary-clear-all";
    seed_canary(&h.state.service.store(), PRODUCT_GRAPH, subject);

    let (status, body) = send_update(&h.router, "CLEAR ALL").await;

    assert_names_reserved_graph_rejection(status, &body);
    assert!(
        graph_has_subject(&h.router, PRODUCT_GRAPH, subject).await,
        "the canary must survive -- CLEAR ALL wipes every graph including the one that is never \
         named, so rejecting the request outright is the only way to protect it"
    );
}

// ── Create ───────────────────────────────────────────────────────────────────

/// `Create { graph: NamedNode }` -- the last arm in the table. `CREATE GRAPH` on a graph that
/// does not yet materially exist succeeds trivially in an unguarded store, so this is a clean
/// signal: today it returns success, not a rejection.
#[tokio::test]
async fn create_of_the_reserved_graph_is_rejected() {
    let h = harness();

    let (status, body) = send_update(&h.router, &format!("CREATE GRAPH <{PRODUCT_GRAPH}>")).await;

    assert_names_reserved_graph_rejection(status, &body);
}

// ── Foreign KG instance graph ─────────────────────────────────────────────────

/// Register a `KgInstanceConfig` fixture the same way `ConfigGraph::set_kg_instance` would write
/// it (`crates/contreforts-config/src/config_graph.rs:2226-2236`), through the update route
/// itself -- this is an *ordinary* config-graph write, not the reserved graph, so it must remain
/// legitimate under D7's guard (doubling as this file's proof that the guard does not become a
/// blanket "reject everything" once implemented).
async fn seed_kg_instance(router: &Router, label: &str, iri_prefix: &str) {
    let iri = format!("{DATA_NS}kg-instance/{label}");
    let (status, body) = send_update(
        router,
        &format!(
            "INSERT DATA {{ GRAPH <{CONFIG_GRAPH}> {{ \
                <{iri}> a <{CORE_NS}KgInstance> ; \
                  <{CORE_NS}label> \"{label}\" ; \
                  <{CORE_NS}iriPrefix> \"{iri_prefix}\" . }} }}"
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "registering a KG instance record in the ordinary config graph must still succeed under \
         D7's guard: {body:?}"
    );
}

/// A write naming no reserved-graph IRI at all can still be illegitimate: once a KG instance is
/// registered, its `iri_prefix` marks graphs this raw-update route must never touch -- the same
/// `graph.starts_with(&instance.iri_prefix)` predicate D5 already uses
/// (`crates/contreforts-config/src/config_graph.rs:2068`), just failing in the opposite direction
/// (there, a KB's own graph must fall under its claimed instance's prefix; here, this route must
/// refuse to write under *any* registered instance's prefix at all).
#[tokio::test]
async fn insert_data_into_a_registered_kg_instances_graph_is_rejected() {
    let h = harness();
    let label = "test-kg";
    let iri_prefix = "https://contreforts.ds-labs.org/data/instance/test-kg/";
    seed_kg_instance(&h.router, label, iri_prefix).await;

    let target_graph = format!("{iri_prefix}entities/doc-1");
    let subject = "http://example.org/canary-foreign-instance";

    let (status, body) = send_update(
        &h.router,
        &format!(
            "INSERT DATA {{ GRAPH <{target_graph}> {{ <{subject}> <http://example.org/marker> \"leaked\" }} }}"
        ),
    )
    .await;

    assert!(
        status.is_client_error(),
        "a write targeting a registered KG instance's graph must be refused as a client error, \
         got {status} with body {body:?}"
    );
    let msg = error_message(&body);
    assert!(
        msg.contains(&target_graph),
        "rejection must name the graph it refused: {msg:?}"
    );
    assert!(
        msg.contains(label),
        "rejection must name *why* -- which registered instance this graph belongs to: {msg:?}"
    );
    assert!(
        !graph_has_subject(&h.router, &target_graph, subject).await,
        "the instance's graph must not actually hold the write"
    );
}

/// Same rule, a destructive arm: `CLEAR` on a foreign instance's graph must be refused exactly
/// like it is for the reserved graph -- the guard is one predicate applied to two off-limits
/// graph sets, not two independent mechanisms that could drift apart.
#[tokio::test]
async fn clear_of_a_registered_kg_instances_graph_is_rejected() {
    let h = harness();
    let label = "other-kg";
    let iri_prefix = "https://contreforts.ds-labs.org/data/instance/other-kg/";
    seed_kg_instance(&h.router, label, iri_prefix).await;

    let target_graph = format!("{iri_prefix}entities/doc-2");
    let subject = "http://example.org/canary-foreign-instance-clear";
    seed_canary(&h.state.service.store(), &target_graph, subject);

    let (status, body) = send_update(&h.router, &format!("CLEAR GRAPH <{target_graph}>")).await;

    assert!(
        status.is_client_error(),
        "a CLEAR targeting a registered KG instance's graph must be refused as a client error, \
         got {status} with body {body:?}"
    );
    let msg = error_message(&body);
    assert!(
        msg.contains(&target_graph),
        "rejection must name the graph it refused: {msg:?}"
    );
    assert!(
        msg.contains(label),
        "rejection must name *why* -- which registered instance this graph belongs to: {msg:?}"
    );
    assert!(
        graph_has_subject(&h.router, &target_graph, subject).await,
        "the canary must survive -- a rejected CLEAR must not have wiped the instance's graph"
    );
}

// ── Legitimate writes must keep working ───────────────────────────────────────

/// This route is the config-graph explorer's escape hatch (`src/routes/graph.rs`'s own doc
/// comment). A guard that rejects everything passes every rejection test above and breaks the
/// product -- this is the test that catches that.
#[tokio::test]
async fn insert_data_into_the_ordinary_config_graph_still_succeeds() {
    let h = harness();
    let subject = "http://example.org/legitimate-config-write";

    let (status, _body) = send_update(
        &h.router,
        &format!(
            "INSERT DATA {{ GRAPH <{CONFIG_GRAPH}> {{ <{subject}> <http://example.org/marker> \"ok\" }} }}"
        ),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "an ordinary write into the config graph -- not the reserved product graph, not any \
         registered KG instance's graph -- must still succeed"
    );
    assert!(
        graph_has_subject(&h.router, CONFIG_GRAPH, subject).await,
        "the write must actually be visible afterward"
    );
}

/// Also legitimate: a default-graph write naming no graph at all (the existing behaviour
/// `tests/sparql.rs::update_then_query_round_trips` already pins). Repeated here as an explicit
/// D7 companion so the "everything now needs an explicit graph" misreading is checked directly
/// alongside the reserved-graph and foreign-instance rejections, in the same file.
#[tokio::test]
async fn insert_data_into_the_default_graph_still_succeeds() {
    let h = harness();

    let (status, _body) = send_update(
        &h.router,
        "INSERT DATA { <http://example.org/default-graph-write> <http://example.org/marker> \"ok\" }",
    )
    .await;

    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "a write naming no graph at all must still succeed -- D7 constrains explicit reserved \
         and foreign-instance targets, not the default graph"
    );
}

// ── Regression trap: list_kg_instances must see what this route just wrote ────────────────────

/// Task item 5's own history, restated: a prior rewiring in this phase made
/// `ConfigGraph::list_kg_instances()` silently return `[]`, and
/// `insert_data_into_a_registered_kg_instances_graph_is_rejected` /
/// `clear_of_a_registered_kg_instances_graph_is_rejected` above went from rejecting the writes
/// they exist to reject to silently allowing them -- while every *other* test in the workspace
/// kept passing, because nothing isolated the one fact those two tests both depend on: that
/// `list_kg_instances()`, called against the exact store this route reads, actually sees the
/// instance `seed_kg_instance` just registered through it.
///
/// This test isolates exactly that fact, directly, rather than only through the two tests above
/// (which *would* catch a regression here too, via their own `status.is_client_error()`
/// assertions -- confirmed by disabling the whole guard in `check_update_is_permitted`, see the
/// task report) -- so a future rewiring of *this* route's read path fails here, with a message
/// naming `list_kg_instances` directly, rather than only two tests downstream whose connection to
/// it a future reader would have to rediscover.
///
/// This test's own call shape -- `state.service.read(...)` taking a closure over
/// `&contreforts_config::ConfigStore` -- is this file's own judgment call about
/// `ConfigService::read`'s post-rewiring signature, mirroring `src/routes/graph.rs`'s existing
/// `list_kg_instances` helper simplified to drop the `ConfigStore::from_arc` bridge that helper
/// needs today (config-api holds a `ConfigStore` directly after this rewiring, not a
/// `contreforts_kg::GraphStore` to bridge from) -- flagged for a2 rather than treated as settled.
#[tokio::test]
async fn list_kg_instances_sees_an_instance_registered_through_this_same_route() {
    let h = harness();
    let label = "isolation-check";
    let iri_prefix = "https://contreforts.ds-labs.org/data/instance/isolation-check/";
    seed_kg_instance(&h.router, label, iri_prefix).await;

    let instances = h
        .state
        .service
        .read(|store: &ConfigStore| {
            ConfigGraph::new(store, ConnectorDeclarations::none()).list_kg_instances()
        })
        .await
        .expect("listing instances succeeds");

    assert_eq!(
        instances.len(),
        1,
        "list_kg_instances() must see the instance seed_kg_instance just wrote through THIS \
         route -- if this is ever 0, the guard is silently disarmed even though the two \
         foreign-instance rejection tests above might still 'pass' by accident (this exact \
         regression already happened once in this phase, per the task report)"
    );
    assert_eq!(instances[0].label, label);
    assert_eq!(instances[0].iri_prefix, iri_prefix);
}
