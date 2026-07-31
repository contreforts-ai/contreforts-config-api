//! The config graph is a graph: knowledge bases point at vector stores, agents
//! point at knowledge bases and channel connectors. These tests pin the rule
//! that a reference must resolve when it is written, and that deleting a
//! referenced node is refused rather than silently orphaning its dependants.

mod common;

use axum::http::{Method, StatusCode};
use serde_json::json;

use common::{harness, request, seed_company, seed_vector_store};
use contreforts_config::ConfigGraph;
use contreforts_declaration::ConnectorDeclarations;

#[tokio::test]
async fn knowledge_base_requires_an_existing_vector_store() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/knowledge-bases",
        Some(json!({ "label": "docs", "graph": null, "vector_store_label": "nope" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body["error"].as_str().unwrap().contains("vector store"));
}

#[tokio::test]
async fn knowledge_base_round_trips_once_its_store_exists() {
    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_vector_store(&h.router, "acme", "primary").await;

    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/knowledge-bases",
        Some(json!({
            "label": "docs",
            "graph": "http://example.org/code-graph",
            "vector_store_label": "primary"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/knowledge-bases/docs",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["vector_store_label"], "primary");
    assert_eq!(body["graph"], "http://example.org/code-graph");
}

#[tokio::test]
async fn deleting_a_referenced_vector_store_is_refused() {
    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_vector_store(&h.router, "acme", "primary").await;
    request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/knowledge-bases",
        Some(json!({ "label": "docs", "graph": null, "vector_store_label": "primary" })),
    )
    .await;

    let (status, body) = request(
        &h.router,
        Method::DELETE,
        "/api/v1/companies/acme/vector-stores/primary",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        body["error"].as_str().unwrap().contains("docs"),
        "the error should name the blocking knowledge base: {body}"
    );

    // And the store is still there.
    let (status, _) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/vector-stores/primary",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn pgvector_store_without_a_url_is_rejected() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/vector-stores",
        Some(json!({
            "label": "pg", "kind": "pgvector", "url": null, "table": null, "dimension": 1536
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("url"));
}

#[tokio::test]
async fn agent_requires_its_knowledge_base_and_channels() {
    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_vector_store(&h.router, "acme", "primary").await;
    request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/knowledge-bases",
        Some(json!({ "label": "docs", "graph": null, "vector_store_label": "primary" })),
    )
    .await;

    // Unknown knowledge base.
    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/agent-defs",
        Some(json!({
            "label": "support", "display_name": null,
            "knowledge_base_label": "missing", "channels": []
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Known KB, but the channel connector isn't wired up.
    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/agent-defs",
        Some(json!({
            "label": "support", "display_name": null, "knowledge_base_label": "docs",
            "channels": [{ "kind": "matrix", "label": "main" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body["error"].as_str().unwrap().contains("matrix:main"));

    // Wire the channel up, then the same agent saves.
    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/agents/matrix",
        Some(json!({
            "label": "main", "homeserver_url": "https://m.example.com",
            "access_token": "at", "device_id": null, "user_id": "@bot:example.com"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/agent-defs",
        Some(json!({
            "label": "support", "display_name": "Support", "knowledge_base_label": "docs",
            "channels": [{ "kind": "matrix", "label": "main" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn unknown_channel_kind_is_rejected() {
    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_vector_store(&h.router, "acme", "primary").await;
    request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/knowledge-bases",
        Some(json!({ "label": "docs", "graph": null, "vector_store_label": "primary" })),
    )
    .await;

    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/agent-defs",
        Some(json!({
            "label": "support", "display_name": null, "knowledge_base_label": "docs",
            "channels": [{ "kind": "carrier-pigeon", "label": "main" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("carrier-pigeon"));
}

#[tokio::test]
async fn deleting_a_bound_channel_connector_is_refused() {
    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_vector_store(&h.router, "acme", "primary").await;
    request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/knowledge-bases",
        Some(json!({ "label": "docs", "graph": null, "vector_store_label": "primary" })),
    )
    .await;
    request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/agents/matrix",
        Some(json!({
            "label": "main", "homeserver_url": "https://m.example.com",
            "access_token": "at", "device_id": null, "user_id": null
        })),
    )
    .await;
    request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/agent-defs",
        Some(json!({
            "label": "support", "display_name": null, "knowledge_base_label": "docs",
            "channels": [{ "kind": "matrix", "label": "main" }]
        })),
    )
    .await;

    let (status, body) = request(
        &h.router,
        Method::DELETE,
        "/api/v1/companies/acme/agents/matrix/main",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"].as_str().unwrap().contains("support"));
}

#[tokio::test]
async fn deleting_a_referenced_knowledge_base_is_refused() {
    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_vector_store(&h.router, "acme", "primary").await;
    request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/knowledge-bases",
        Some(json!({ "label": "docs", "graph": null, "vector_store_label": "primary" })),
    )
    .await;
    request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/agent-defs",
        Some(json!({
            "label": "support", "display_name": null, "knowledge_base_label": "docs",
            "channels": []
        })),
    )
    .await;

    let (status, _) = request(
        &h.router,
        Method::DELETE,
        "/api/v1/companies/acme/knowledge-bases/docs",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Drop the agent and the knowledge base becomes deletable.
    request(
        &h.router,
        Method::DELETE,
        "/api/v1/companies/acme/agent-defs/support",
        None,
    )
    .await;
    let (status, _) = request(
        &h.router,
        Method::DELETE,
        "/api/v1/companies/acme/knowledge-bases/docs",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

/// D9 review (contreforts-workspace#58): the route-level guard this endpoint used to run by hand
/// (`routes/knowledge_bases.rs`, pre-D9) only ever checked agents -- a KB deleted out from under a
/// connector that still targeted it was never caught at the HTTP layer at all. `ConfigGraph::
/// remove_knowledge_base`'s crate-level guard is supposed to close exactly that gap, but nothing
/// in this crate's own test suite drove a connector-blocked delete through the real router before
/// this test -- `contreforts-config`'s `tests/kb_delete_guard.rs` proves the crate-level guard in
/// isolation, not that this route actually surfaces it. There is no HTTP route yet to link a
/// connector to a target KB (`ConfigGraph::set_connector_target_kb` is not wired to any endpoint
/// in this crate), so the link is written directly against the harness's own store -- the same
/// technique `tests/sparql_update_guard.rs` already uses via `h.state.service.store()` -- while
/// the delete itself goes through the real `DELETE` route, exactly like the agent case above.
#[tokio::test]
async fn deleting_a_kb_still_targeted_by_a_connector_is_refused_through_the_route() {
    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_vector_store(&h.router, "acme", "primary").await;
    request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/knowledge-bases",
        Some(json!({ "label": "docs", "graph": null, "vector_store_label": "primary" })),
    )
    .await;
    request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/connectors",
        Some(json!({
            "type": "forgejo",
            "label": "main",
            "url": "https://git.example.com",
            "token": "tok"
        })),
    )
    .await;

    // No HTTP route exists to set a connector's target KB (see doc comment above) -- write the
    // link directly against the store the harness's own router serves, then drive the delete
    // through the real route.
    let store = h.state.service.store();
    ConfigGraph::new(&store, ConnectorDeclarations::none())
        .set_connector_target_kb("acme", "forgejo", Some("main"), "docs")
        .expect("linking the connector to the KB succeeds");

    let (status, body) = request(
        &h.router,
        Method::DELETE,
        "/api/v1/companies/acme/knowledge-bases/docs",
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a KB a connector still targets must be refused through the real route, exactly like the \
         agent case -- this is exactly what the route-level agent-only guard removed by D9 used \
         to miss"
    );
    assert!(
        body["error"].as_str().unwrap().contains("forgejo")
            || body["error"].as_str().unwrap().contains("main"),
        "the refusal must name the offending connector, got: {body:?}"
    );

    // The refused delete must not have touched the KB, and the route must still report it.
    let (status, _) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/knowledge-bases/docs",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Drop the connector's link and the knowledge base becomes deletable through the same route.
    ConfigGraph::new(&store, ConnectorDeclarations::none())
        .remove_connector("acme", "forgejo", Some("main"))
        .expect("removing the connector succeeds");
    let (status, _) = request(
        &h.router,
        Method::DELETE,
        "/api/v1/companies/acme/knowledge-bases/docs",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}
