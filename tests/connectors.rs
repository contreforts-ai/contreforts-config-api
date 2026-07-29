mod common;

use axum::http::{Method, StatusCode};
use serde_json::json;

use common::{harness, request, seed_company};

#[tokio::test]
async fn set_and_list_a_single_instance_connector() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/connectors",
        Some(json!({
            "type": "erpnext",
            "company_name": "Acme Ltd",
            "url": "https://erp.example.com",
            "api_key": "k",
            "api_secret": "s"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/connectors",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 1);
    assert_eq!(body[0]["type"], "erpnext");
    assert_eq!(body[0]["url"], "https://erp.example.com");
}

#[tokio::test]
async fn multi_instance_connectors_coexist_by_label() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    for label in ["main", "staging"] {
        let (status, _) = request(
            &h.router,
            Method::POST,
            "/api/v1/companies/acme/connectors",
            Some(json!({
                "type": "forgejo",
                "label": label,
                "url": format!("https://{label}.git.example.com"),
                "token": "t"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    let (_, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/connectors",
        None,
    )
    .await;
    assert_eq!(body.as_array().unwrap().len(), 2);

    let (status, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/connectors/forgejo?label=staging",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["url"], "https://staging.git.example.com");
}

/// A label-less multi-instance connector would be stored under an IRI ending in
/// an empty segment and become impossible to address individually.
#[tokio::test]
async fn empty_label_on_a_multi_instance_connector_is_rejected() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/connectors",
        Some(json!({
            "type": "gitlab",
            "label": "",
            "url": "https://gitlab.example.com",
            "token": "t"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("label"));
}

#[tokio::test]
async fn removing_by_label_leaves_the_other_instance() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    for label in ["main", "staging"] {
        request(
            &h.router,
            Method::POST,
            "/api/v1/companies/acme/connectors",
            Some(json!({
                "type": "forgejo", "label": label,
                "url": "https://git.example.com", "token": "t"
            })),
        )
        .await;
    }

    let (status, _) = request(
        &h.router,
        Method::DELETE,
        "/api/v1/companies/acme/connectors/forgejo?label=main",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/connectors",
        None,
    )
    .await;
    let remaining = body.as_array().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["label"], "staging");
}

/// Every connector kind must survive a write/read round trip — the tagged enum
/// is the whole API contract for this route, and a mismatch between what
/// `ConfigGraph` stores and what it reads back would only show up here.
#[tokio::test]
async fn every_connector_kind_round_trips() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let connectors = vec![
        json!({ "type": "erpnext", "company_name": "Acme", "url": "https://e.example.com",
                "api_key": "k", "api_secret": "s" }),
        json!({ "type": "pennylane", "token": "tok", "base_url": null }),
        json!({ "type": "forgejo", "label": "fj", "url": "https://fj.example.com", "token": "t" }),
        json!({ "type": "gitlab", "label": "gl", "url": "https://gl.example.com", "token": "t" }),
        json!({ "type": "o365", "label": "o", "user_principal": "a@b.com", "customer": null,
                "auth": { "type": "client_credentials", "tenant_id": "t", "client_id": "c",
                          "client_secret": "s" } }),
        json!({ "type": "caldav", "label": "cd", "url": "https://dav.example.com",
                "calendar_home": null, "customer": null,
                "auth": { "type": "basic", "username": "u", "password": "p" } }),
        json!({ "type": "matrix", "label": "mx", "homeserver_url": "https://m.example.com",
                "access_token": "at", "device_id": null, "user_id": "@bot:example.com" }),
        json!({ "type": "smtp", "label": "sm", "host": "smtp.example.com", "port": 587,
                "username": "u", "password": "p", "from_address": "a@b.com", "tls": "starttls" }),
        json!({ "type": "vector_store", "label": "vs", "kind": "in_memory", "url": null,
                "table": null, "dimension": 1536 }),
    ];

    for connector in &connectors {
        let (status, _) = request(
            &h.router,
            Method::POST,
            "/api/v1/companies/acme/connectors",
            Some(connector.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "setting {}", connector["type"]);
    }

    let (_, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/connectors",
        None,
    )
    .await;
    let stored = body.as_array().unwrap();
    assert_eq!(stored.len(), connectors.len());

    for connector in &connectors {
        let kind = connector["type"].as_str().unwrap();
        assert!(
            stored.iter().any(|c| c["type"] == kind),
            "'{kind}' missing after round trip"
        );
    }
}

/// The acceptance test for contreforts-config-api#13: a connector write that violates its
/// declared SHACL shape, sent through the real HTTP layer (not a test harness calling
/// `ConfigGraph` directly), is rejected with a 4xx naming the violating field. Before this
/// issue, this could never happen -- every non-test `ConfigGraph` call site used `::new`, with
/// no validator wired in at all, so a malformed forgejo connector like this one would have been
/// accepted and stored verbatim.
///
/// `url` here fails forgejo's declared `sh:pattern "^https?://[^\\s]+$"` on `instanceUrl`
/// (`contreforts-connector-forgejo/declaration.ttl`) -- a value with no scheme at all.
#[tokio::test]
async fn malformed_connector_write_is_rejected_through_the_http_layer() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/connectors",
        Some(json!({
            "type": "forgejo",
            "label": "main",
            "url": "not-a-url",
            "token": "t"
        })),
    )
    .await;

    assert!(
        status.is_client_error(),
        "expected a 4xx for a SHACL-violating write, got {status}: {body}"
    );
    let message = body["error"].as_str().unwrap_or_default();
    assert!(
        message.contains("instanceUrl"),
        "error body must name the violating field ('instanceUrl'), got: {message}"
    );

    // And the rejected write must not have landed: no connector stored for 'acme'.
    let (status, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/connectors",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 0);
}

/// A connector write for a kind with no declaration (contreforts-config-api#13, case 2) still
/// succeeds, going through the real validator rather than a synthetic one -- `pennylane` used to
/// stand in for this case, but contreforts-config-api#23 (C7's last issue) gave it a real
/// declaration and enabled its feature here, the same way #21 (C7 step 2) retired `gitlab` from
/// this role earlier. `visio` has no declaration anywhere in this workspace today.
#[tokio::test]
async fn undeclared_kind_write_still_succeeds_through_the_real_validator() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/connectors",
        Some(json!({
            "type": "visio",
            "label": "main",
            "listen_port": 8080,
            "kutt_base_url": "https://kutt.example.com",
            "kutt_api_key": "k",
            "service_api_key": "s",
            "customer": null
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

/// A valid connector write still succeeds and stores the same triples as before this issue --
/// this is `set_and_list_a_single_instance_connector` and `every_connector_kind_round_trips`
/// re-run with the real validator now wired in on every write; kept here as its own test so the
/// "still succeeds" half of the acceptance criteria has a name of its own next to the
/// "malformed write is rejected" test above.
#[tokio::test]
async fn valid_connector_write_still_succeeds_with_the_validator_wired_in() {
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/connectors",
        Some(json!({
            "type": "forgejo",
            "label": "main",
            "url": "https://git.example.com",
            "token": "t"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/connectors/forgejo?label=main",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["url"], "https://git.example.com");
}

#[tokio::test]
async fn connectors_of_an_unknown_company_are_404() {
    let h = harness();
    let (status, _) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/ghost/connectors",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// `ConfigGraph` refuses to attach a connector to a company that doesn't exist;
/// that must surface as a client error, not a 500.
#[tokio::test]
async fn connector_on_unknown_company_is_a_client_error() {
    let h = harness();
    let (status, _) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/ghost/connectors",
        Some(json!({ "type": "pennylane", "token": "t", "base_url": null })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
