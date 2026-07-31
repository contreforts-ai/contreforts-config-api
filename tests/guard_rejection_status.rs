//! D8 part 2c, item 1 (contreforts/contreforts-workspace#58, comment 8127, "carried forward
//! rather than fixed"): the status half of the coordinated rename. `contreforts-config/tests/
//! error_variant_identity.rs` pins that D5/D6's guard rejections now come back as named
//! `ConfigGraphError` variants instead of a reused `InvalidIri`; this file pins that every one of
//! those variants still answers **400** through the real HTTP layer, not the 500 an unmatched
//! `Self::Graph(_)` catch-all would silently produce the moment the variant name changed.
//!
//! Every test below drives the actual axum route (`request`/`harness`, the same harness every
//! other file in this crate's `tests/` directory uses) rather than constructing an `ApiError`
//! directly and reading its `.status()` -- `contreforts-config-api/src/error.rs`'s `status()` is
//! a private method, and going through the route is what "assert the actual HTTP status code
//! through the route, not the error variant alone" (the task's own instruction) means literally
//! here: a route exists for every one of these four rejections
//! (`POST /companies/{slug}/knowledge-bases`, `POST /companies/{slug}/connectors`), unlike the
//! D4-pair conflict variants in `tests/kg_instance_conflict_status.rs`, which have none.
//!
//! ## Why these tests pass today, and why that does not make them pointless
//!
//! `ConfigGraphError::InvalidIri` already has a `StatusCode::BAD_REQUEST` arm in
//! `ApiError::status` today, so every test in this file already passes on current `develop` --
//! renaming the variant is what `error_variant_identity.rs` alone pins (that file *does* fail to
//! compile against `develop`, which is the RED this phase's report cites). What this file adds is
//! the regression guard the task explicitly asks for: once the variant is renamed, if
//! `ApiError::status` is not given a matching arm for the new name, these same tests start
//! failing (500 instead of 400) even though `error_variant_identity.rs` would already be green
//! again. Confirmed this file is actually sensitive to that arm, not vacuously passing: with
//! `contreforts-config-api/src/error.rs`'s `Self::Graph(ConfigGraphError::InvalidIri(_)) =>
//! StatusCode::BAD_REQUEST` arm commented out locally (reverted before committing; see the task
//! report for the exact command and output), every test in this file failed with 500 instead of
//! 400 -- proving they are not passing merely because *some* 4xx-shaped default exists.

mod common;

use axum::http::{Method, StatusCode};
use serde_json::json;

use common::{harness, request, seed_company, seed_vector_store};

use contreforts_config::{ConfigGraph, KgInstanceConfig, KnowledgeBaseConfig};
use contreforts_declaration::ConnectorDeclarations;

/// Register a `KgInstanceConfig` fixture directly through this crate's own `ConfigStore` handle
/// -- there is no HTTP route for `ConfigGraph::set_kg_instance` (confirmed: `grep -rn
/// "set_kg_instance" crates/contreforts-config-api/src` finds no route or `ConfigService`
/// method), so every test needing more than one registered instance seeds it this way, exactly as
/// `tests/sparql_update_guard.rs`'s own `seed_kg_instance` does (that one goes through the raw
/// SPARQL route instead; this one calls `ConfigGraph` directly, since seeding is setup, not the
/// behaviour under test either way).
fn seed_kg_instance(store: &contreforts_config::ConfigStore, label: &str, iri_prefix: &str) {
    let cg = ConfigGraph::new(store, ConnectorDeclarations::none());
    cg.set_kg_instance(&KgInstanceConfig {
        label: label.to_string(),
        iri_prefix: iri_prefix.to_string(),
        datadir: Some(format!("/var/lib/contreforts/kg-instances/{label}")),
    })
    .expect("registering the fixture instance succeeds");
}

/// Register a `KnowledgeBaseConfig` fixture directly, the same way, for the tests that need a
/// registered KB's graph IRI to reference from elsewhere (`kb_graph_referenced_elsewhere`) --
/// avoids depending on the `knowledge-bases` route's own vector-store precondition for a fixture
/// this test does not otherwise care about.
fn seed_knowledge_base(
    store: &contreforts_config::ConfigStore,
    company: &str,
    label: &str,
    instance_label: &str,
    graph: &str,
) {
    let cg = ConfigGraph::new(store, ConnectorDeclarations::none());
    cg.set_knowledge_base(
        company,
        &KnowledgeBaseConfig {
            label: label.to_string(),
            kg_instance_label: Some(instance_label.to_string()),
            graph: Some(graph.to_string()),
            vector_store_label: "vs-unused".to_string(),
        },
    )
    .expect("registering the fixture KB succeeds");
}

/// `kb_instance_unregistered` (soon `KbInstanceUnregistered`): a knowledge base naming a
/// `kg_instance_label` that is not registered, through the real route.
///
/// Confirmed this fails without the rejection: the write-time guard that raises this error is
/// `ConfigGraph::resolve_kg_instance_label`'s `InstanceLookup::NotRegistered` arm
/// (`crates/contreforts-config/src/config_graph.rs`) -- already mutation-verified by the D5/D6
/// review (contreforts-workspace#58 comment 7996: "24 tests mutation-verified"), which this test
/// does not re-verify at the guard-logic level. What this test adds is the HTTP boundary: it was
/// run against `develop` before this file existed and observed to pass (200/400 as expected
/// today, since `InvalidIri` already maps to 400) -- the status-mapping arm's own sensitivity is
/// confirmed for the whole file at once, see this file's own top doc comment.
#[tokio::test]
async fn kb_naming_an_unregistered_instance_is_a_client_error_through_the_route() {
    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_vector_store(&h.router, "acme", "primary").await;

    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/knowledge-bases",
        Some(json!({
            "label": "support",
            "kg_instance_label": "nonexistent",
            "graph": null,
            "vector_store_label": "primary"
        })),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "naming an unregistered KG instance must be a client error, got {status}: {body:?}"
    );
}

/// `kg_instance_ambiguous` (soon `KgInstanceAmbiguous`): a knowledge base giving no
/// `kg_instance_label` while more than one instance is registered, through the real route.
#[tokio::test]
async fn kb_with_no_instance_named_while_several_are_registered_is_a_client_error_through_the_route()
 {
    let h = harness();
    seed_kg_instance(
        &h.state.service.store(),
        "alpha",
        "https://contreforts.ds-labs.org/data/instance/status-alpha/",
    );
    seed_kg_instance(
        &h.state.service.store(),
        "beta",
        "https://contreforts.ds-labs.org/data/instance/status-beta/",
    );
    seed_company(&h.router, "acme").await;
    seed_vector_store(&h.router, "acme", "primary").await;

    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/knowledge-bases",
        Some(json!({
            "label": "support",
            "graph": null,
            "vector_store_label": "primary"
        })),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "an unresolved instance with several registered must be a client error, got {status}: \
         {body:?}"
    );
}

/// `kb_graph_prefix_violation` (soon `KbGraphPrefixViolation`): a knowledge base's own `graph`
/// falling outside its claimed instance's registered prefix, through the real route.
#[tokio::test]
async fn kb_graph_outside_its_instances_prefix_is_a_client_error_through_the_route() {
    let h = harness();
    seed_kg_instance(
        &h.state.service.store(),
        "primary",
        "https://contreforts.ds-labs.org/data/instance/status-primary/",
    );
    seed_kg_instance(
        &h.state.service.store(),
        "other",
        "https://contreforts.ds-labs.org/data/instance/status-other/",
    );
    seed_company(&h.router, "acme").await;
    seed_vector_store(&h.router, "acme", "primary").await;

    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/knowledge-bases",
        Some(json!({
            "label": "support",
            "kg_instance_label": "primary",
            "graph": "https://contreforts.ds-labs.org/data/instance/status-other/entity/1",
            "vector_store_label": "primary"
        })),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a graph falling under a different instance's prefix must be a client error, got \
         {status}: {body:?}"
    );
}

/// `kb_graph_referenced_elsewhere` (soon `KbGraphReferencedElsewhere`): a connector field written
/// verbatim as a registered KB's own graph IRI, through the real route
/// (`POST /companies/{slug}/connectors`, reaching `write_connector`'s generic engine).
#[tokio::test]
async fn connector_field_naming_a_registered_kb_graph_is_a_client_error_through_the_route() {
    let h = harness();
    seed_kg_instance(
        &h.state.service.store(),
        "primary",
        "https://contreforts.ds-labs.org/data/instance/status-wc/",
    );
    seed_company(&h.router, "acme").await;
    let kb_graph = "https://contreforts.ds-labs.org/data/instance/status-wc/entity/1";
    seed_knowledge_base(
        &h.state.service.store(),
        "acme",
        "support",
        "primary",
        kb_graph,
    );

    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/connectors",
        Some(json!({
            "type": "forgejo",
            "label": "main",
            "url": kb_graph,
            "token": "t"
        })),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a connector field verbatim-equal to a registered KB's graph IRI must be a client error, \
         got {status}: {body:?}"
    );
    let message = body["error"].as_str().unwrap_or_default();
    assert!(
        message.contains(kb_graph),
        "the error body must name the offending value, got: {message:?}"
    );
}
