mod common;

use axum::http::{Method, StatusCode};
use serde_json::json;

use common::{harness, request, seed_company};

async fn seed_forge(router: &axum::Router) {
    seed_company(router, "acme").await;
    let (status, _) = request(
        router,
        Method::POST,
        "/api/v1/companies/acme/connectors",
        Some(json!({
            "type": "gitlab", "label": "main",
            "url": "https://gitlab.example.com", "token": "t"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

const MAPPINGS: &str = "/api/v1/companies/acme/connectors/gitlab/main/mappings";

#[tokio::test]
async fn set_then_list_a_mapping() {
    let h = harness();
    seed_forge(&h.router).await;

    let (status, _) = request(
        &h.router,
        Method::PUT,
        MAPPINGS,
        Some(json!({ "group_path": "acme-org", "customer_slug": "acme-customer" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = request(&h.router, Method::GET, MAPPINGS, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 1);
    assert_eq!(body[0]["group_path"], "acme-org");
    assert_eq!(body[0]["customer_slug"], "acme-customer");
}

/// Mapping a parent group covers its descendants — that inheritance is the
/// whole reason `resolve` exists as a separate endpoint from `list`.
#[tokio::test]
async fn resolution_walks_up_to_the_nearest_mapped_ancestor() {
    let h = harness();
    seed_forge(&h.router).await;

    request(
        &h.router,
        Method::PUT,
        MAPPINGS,
        Some(json!({ "group_path": "acme-org", "customer_slug": "acme-customer" })),
    )
    .await;

    let (status, body) = request(
        &h.router,
        Method::GET,
        &format!("{MAPPINGS}/resolve?group_path=acme-org%2Fbackend%2Fapi"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["customer_slug"], "acme-customer");
}

#[tokio::test]
async fn a_nearer_mapping_overrides_its_ancestor() {
    let h = harness();
    seed_forge(&h.router).await;

    for (path, customer) in [("acme-org", "acme-customer"), ("acme-org/labs", "labs")] {
        request(
            &h.router,
            Method::PUT,
            MAPPINGS,
            Some(json!({ "group_path": path, "customer_slug": customer })),
        )
        .await;
    }

    let (_, body) = request(
        &h.router,
        Method::GET,
        &format!("{MAPPINGS}/resolve?group_path=acme-org%2Flabs%2Ftool"),
        None,
    )
    .await;
    assert_eq!(body["customer_slug"], "labs");
}

/// An unmapped group is an answer (`null`), not a missing resource.
#[tokio::test]
async fn unmapped_group_resolves_to_null() {
    let h = harness();
    seed_forge(&h.router).await;

    let (status, body) = request(
        &h.router,
        Method::GET,
        &format!("{MAPPINGS}/resolve?group_path=unknown"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["customer_slug"].is_null());
}

/// Group paths contain slashes, which are percent-encoded inside the mapping
/// IRI. Deletion has to encode identically to the write path or it silently
/// removes nothing.
#[tokio::test]
async fn deleting_a_nested_group_path_actually_removes_it() {
    let h = harness();
    seed_forge(&h.router).await;

    request(
        &h.router,
        Method::PUT,
        MAPPINGS,
        Some(json!({ "group_path": "acme-org/backend", "customer_slug": "backend-co" })),
    )
    .await;

    let (status, _) = request(
        &h.router,
        Method::DELETE,
        &format!("{MAPPINGS}?group_path=acme-org%2Fbackend"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, body) = request(&h.router, Method::GET, MAPPINGS, None).await;
    assert_eq!(body, json!([]), "mapping should be gone");

    let (_, body) = request(
        &h.router,
        Method::GET,
        &format!("{MAPPINGS}/resolve?group_path=acme-org%2Fbackend"),
        None,
    )
    .await;
    assert!(body["customer_slug"].is_null());
}

#[tokio::test]
async fn mappings_on_a_non_forge_connector_are_rejected() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/connectors/erpnext/main/mappings",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("forge"));
}

/// A mapping is stored as its own subject keyed on `(type, label)`. Writing one
/// against a connector that isn't configured would succeed and then never be
/// read by anything — so it has to be refused, not accepted with a 200.
#[tokio::test]
async fn mappings_for_an_unconfigured_connector_are_rejected() {
    let h = harness();
    seed_forge(&h.router).await; // configures gitlab:main only

    for (method, uri, body) in [
        (
            Method::PUT,
            "/api/v1/companies/acme/connectors/forgejo/main/mappings".to_string(),
            Some(json!({ "group_path": "acme-org", "customer_slug": "acme" })),
        ),
        (
            Method::GET,
            "/api/v1/companies/acme/connectors/gitlab/typo/mappings".to_string(),
            None,
        ),
        (
            Method::GET,
            "/api/v1/companies/acme/connectors/gitlab/typo/mappings/resolve?group_path=x"
                .to_string(),
            None,
        ),
    ] {
        let (status, _) = request(&h.router, method.clone(), &uri, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
    }
}

#[tokio::test]
async fn mappings_for_an_unknown_company_are_404() {
    let h = harness();
    let (status, _) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/ghost/connectors/gitlab/main/mappings",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
