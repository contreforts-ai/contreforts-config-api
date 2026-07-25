mod common;

use axum::http::{Method, StatusCode};
use serde_json::json;

use common::{harness, request, seed_company};

#[tokio::test]
async fn companies_start_empty() {
    let h = harness();
    let (status, body) = request(&h.router, Method::GET, "/api/v1/companies", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]));
}

#[tokio::test]
async fn create_then_read_back() {
    let h = harness();
    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies",
        Some(json!({ "slug": "acme", "name": "Acme Ltd" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["slug"], "acme");

    let (status, body) = request(&h.router, Method::GET, "/api/v1/companies/acme", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "Acme Ltd");
    assert_eq!(body["connectors"], json!([]));
}

#[tokio::test]
async fn creating_the_same_slug_twice_conflicts() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies",
        Some(json!({ "slug": "acme", "name": "Someone Else" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(
        body["error"].as_str().unwrap().contains("already exists"),
        "unexpected error: {body}"
    );
}

#[tokio::test]
async fn empty_slug_is_rejected() {
    let h = harness();
    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies",
        Some(json!({ "slug": "  ", "name": "Nameless" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// A slug ends up inside an IRI, so characters that would need escaping there
/// are refused at the edge rather than producing an unaddressable company.
#[tokio::test]
async fn slug_with_iri_hostile_characters_is_rejected() {
    let h = harness();
    for bad in ["acme corp", "acme/sub", "acme<x>", "acme#1"] {
        let (status, _) = request(
            &h.router,
            Method::POST,
            "/api/v1/companies",
            Some(json!({ "slug": bad, "name": "Acme" })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "slug {bad:?} should fail");
    }
}

#[tokio::test]
async fn rename_updates_the_display_name() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, _) = request(
        &h.router,
        Method::PUT,
        "/api/v1/companies/acme",
        Some(json!({ "name": "Acme International" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, body) = request(&h.router, Method::GET, "/api/v1/companies/acme", None).await;
    assert_eq!(body["name"], "Acme International");
}

/// `ConfigGraph::add_company` is an upsert; the route must not let a PUT to an
/// unknown slug quietly create it.
#[tokio::test]
async fn rename_of_unknown_company_is_404_and_creates_nothing() {
    let h = harness();
    let (status, _) = request(
        &h.router,
        Method::PUT,
        "/api/v1/companies/ghost",
        Some(json!({ "name": "Ghost" })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, body) = request(&h.router, Method::GET, "/api/v1/companies", None).await;
    assert_eq!(body, json!([]));
}

#[tokio::test]
async fn delete_removes_the_company() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, _) = request(&h.router, Method::DELETE, "/api/v1/companies/acme", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = request(&h.router, Method::GET, "/api/v1/companies/acme", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn delete_of_unknown_company_is_404() {
    let h = harness();
    let (status, _) = request(&h.router, Method::DELETE, "/api/v1/companies/ghost", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn healthz_and_readyz_answer() {
    let h = harness();
    let (status, body) = request(&h.router, Method::GET, "/api/v1/healthz", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");

    let (status, body) = request(&h.router, Method::GET, "/api/v1/readyz", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ready");
}
