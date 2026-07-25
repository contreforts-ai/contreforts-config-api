//! The config graph is a graph: knowledge bases point at vector stores, agents
//! point at knowledge bases and channel connectors. These tests pin the rule
//! that a reference must resolve when it is written, and that deleting a
//! referenced node is refused rather than silently orphaning its dependants.

mod common;

use axum::http::{Method, StatusCode};
use serde_json::json;

use common::{harness, request, seed_company, seed_vector_store};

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
