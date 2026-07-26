mod common;

use axum::http::{Method, StatusCode};
use serde_json::json;

use common::{harness, request, seed_company};

/// The config-graph explorer in the web UI reads the graph as RDF, so a
/// company written through the typed routes must be visible via SPARQL.
#[tokio::test]
async fn typed_writes_are_visible_to_sparql() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/graph/sparql/query",
        Some(json!({
            "query": "SELECT ?slug WHERE { \
                        GRAPH <https://contreforts.ds-labs.org/data/graph/config> { \
                          ?c <https://contreforts.ds-labs.org/ontologies/core#slug> ?slug } }"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let bindings = body["bindings"].as_array().unwrap();
    assert!(
        bindings
            .iter()
            .any(|row| row[0][0] == "slug" && row[0][1] == "acme"),
        "expected 'acme' among {bindings:?}"
    );
}

#[tokio::test]
async fn ask_queries_come_back_as_a_boolean_binding() {
    let h = harness();
    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/graph/sparql/query",
        Some(json!({ "query": "ASK { ?s ?p ?o }" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["bindings"][0][0][0], "ask");
    assert_eq!(body["bindings"][0][0][1], "false");
}

#[tokio::test]
async fn a_malformed_query_is_a_client_error() {
    let h = harness();
    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/graph/sparql/query",
        Some(json!({ "query": "SELECT ?s WHERE {" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_malformed_update_is_a_client_error() {
    let h = harness();
    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/graph/sparql/update",
        Some(json!({ "update": "INSERT DATA { this is not sparql" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn update_then_query_round_trips() {
    let h = harness();
    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/graph/sparql/update",
        Some(json!({
            "update": "INSERT DATA { <http://example.org/s> <http://example.org/p> \"v\" }"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/graph/sparql/query",
        Some(json!({ "query": "SELECT ?o WHERE { <http://example.org/s> ?p ?o }" })),
    )
    .await;
    assert_eq!(body["bindings"][0][0][1], "v");
}
