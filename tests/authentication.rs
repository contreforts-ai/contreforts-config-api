//! contreforts-config-api#61: proves `crate::auth::auth_gate` is actually wired into
//! `build_router`, driving the real router end to end -- `src/auth.rs`'s own unit tests cover
//! the verification logic in isolation; this file is the one thing those cannot see, that a
//! request without a valid token is actually refused *through the router this crate ships*, and
//! that one still succeeds with a valid one.
//!
//! Deliberately does not go through `common::request`/`request_with_headers`: those always
//! attach a valid token (see their own doc comments) so every pre-existing test in this crate
//! keeps exercising ordinary application behaviour unchanged. This file needs to withhold or
//! corrupt that token on purpose, so it builds its own requests.

mod common;

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use serde_json::{Value, json};
use tower::ServiceExt;

use common::{harness, mint_test_token};

async fn raw_request(
    router: &Router,
    method: Method,
    uri: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> StatusCode {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = bearer {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let body = match body {
        Some(v) => {
            builder = builder.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&v).expect("serialize request body"))
        }
        None => Body::empty(),
    };
    let req = builder.body(body).expect("build request");
    router
        .clone()
        .oneshot(req)
        .await
        .expect("router responds")
        .status()
}

#[tokio::test]
async fn a_mutating_route_without_a_token_is_rejected() {
    let h = harness();
    let status = raw_request(
        &h.router,
        Method::POST,
        "/api/v1/companies",
        None,
        Some(json!({ "slug": "acme", "name": "Acme" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_mutating_route_with_a_garbage_token_is_rejected() {
    let h = harness();
    let status = raw_request(
        &h.router,
        Method::POST,
        "/api/v1/companies",
        Some("not.a.jwt"),
        Some(json!({ "slug": "acme", "name": "Acme" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_mutating_route_with_a_valid_token_succeeds() {
    let h = harness();
    let status = raw_request(
        &h.router,
        Method::POST,
        "/api/v1/companies",
        Some(&mint_test_token("operator-1", &["config-admin"])),
        Some(json!({ "slug": "acme", "name": "Acme" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn a_get_route_needs_no_token_at_all() {
    let h = harness();
    let status = raw_request(&h.router, Method::GET, "/api/v1/companies", None, None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn sparql_query_needs_no_token_despite_being_a_post() {
    let h = harness();
    let status = raw_request(
        &h.router,
        Method::POST,
        "/api/v1/graph/sparql/query",
        None,
        Some(json!({ "query": "SELECT * WHERE { ?s ?p ?o } LIMIT 1" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn sparql_update_without_a_token_is_rejected() {
    let h = harness();
    let status = raw_request(
        &h.router,
        Method::POST,
        "/api/v1/graph/sparql/update",
        None,
        Some(json!({
            "update": "INSERT DATA { <urn:x> <urn:y> <urn:z> }"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn sparql_update_with_a_valid_token_succeeds() {
    let h = harness();
    let status = raw_request(
        &h.router,
        Method::POST,
        "/api/v1/graph/sparql/update",
        Some(&mint_test_token("operator-1", &["config-admin"])),
        Some(json!({
            "update": "INSERT DATA { <urn:contreforts:test-subject> <urn:contreforts:test-predicate> \"ok\" }"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}
