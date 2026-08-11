//! RED for contreforts/contreforts-config-api#27 (phase F: expose the product graph over
//! HTTP): the acceptance tests for the route this issue asks for -- "a read surface: nothing
//! today tells a client what fields a connector kind declares, what shape they take, or how
//! to render them."
//!
//! Every test here goes through the real HTTP layer (`harness()`/`request()`, matching
//! `tests/connectors.rs`'s own idiom) against the real, compiled-in
//! `contreforts_product::PRODUCT_GRAPH_TTL` -- zero hand-copied Turtle, matching
//! `product/tests/end_to_end.rs`'s precedent. No route exists yet, so every one of these
//! fails today; see each test's own comment for what a real implementation must additionally
//! get right, beyond merely existing, to make it pass.
//!
//! ## Assumed route contract (a2 must implement this, or a deliberate variant of it)
//!
//! - `GET /api/v1/product-graph/connectors` -> 200, a JSON array with one object per
//!   contributing connector kind:
//!   `{ "kind": str, "category": str|null, "ui_shape": str|null,
//!      "properties": [ { "path": str (sh:path LOCAL name), "name": str|null,
//!        "description": str|null, "datatype": str|null, "min_count": int|null,
//!        "max_count": int|null, "secret": bool, "ui_shape": str|null, "group": str|null,
//!        "order": int|null, "default_value": str|null, "config_field": str|null,
//!        "in": [str]|null, "pattern": str|null, "min_inclusive": number|null,
//!        "max_inclusive": number|null } ],
//!      "variants": [ { "discriminant_value": str, "properties": [ <same property shape,
//!        with the ALTERNATIVE's own min_count/max_count> ] } ] }`
//!   (`variants` empty for every connector but caldav/o365, which carry
//!   `contreforts:uiShape "discriminated-union"` at the node level.)
//! - `GET /api/v1/product-graph/connectors/{kind}` -> 200, the same single object; 404 with
//!   `{"error": "..."}` naming `kind` for a kind the product graph does not declare.
//!
//! This route serves shapes only -- there is no connector *instance* here, so nothing above
//! is instance data; see the last test in this file for the point that must stay true no
//! matter how the contract evolves.

mod common;

use axum::http::{Method, StatusCode};
use serde_json::Value;

use common::request;

/// Every connector kind that contributes a declaration to the real, compiled-in
/// `PRODUCT_GRAPH_TTL` in this crate's own build (`Cargo.toml`'s `contreforts-product`
/// Every kind that contributes a declaration to this crate's compiled-in `PRODUCT_GRAPH_TTL`,
/// read off the build's own manifest rather than restated.
///
/// The literal list lives in exactly one place tree-wide --
/// `product/src/lib.rs`'s `contributor_kinds_are_exactly_these` -- so adding a connector edits
/// one line instead of ten files. That was measured: contreforts/contreforts-workspace#92 spent
/// more lines moving `7` to `8` across this crate's tests than on the wiring being tested.
fn all_kinds() -> Vec<&'static str> {
    contreforts_product::CONTRIBUTORS
        .iter()
        .map(|c| c.kind)
        .collect()
}

fn properties_of(connector: &Value) -> &Vec<Value> {
    connector["properties"]
        .as_array()
        .unwrap_or_else(|| panic!("connector object has no 'properties' array: {connector}"))
}

fn path_set(connector: &Value) -> std::collections::BTreeSet<String> {
    properties_of(connector)
        .iter()
        .map(|p| {
            p["path"]
                .as_str()
                .unwrap_or_else(|| panic!("property has no string 'path': {p}"))
                .to_string()
        })
        .collect()
}

/// contreforts-config-api#27's core ask: a route serving the product graph exists at all.
#[tokio::test]
async fn product_graph_connectors_route_serves_the_real_product_graph() {
    let h = crate::common::harness();

    let (status, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/product-graph/connectors",
        None,
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "GET /api/v1/product-graph/connectors must serve the compiled-in product graph; \
         got {status} with body {body} -- this route does not exist yet"
    );
    assert!(
        body.is_array(),
        "expected a JSON array of connector shapes, got: {body}"
    );
}

/// "All seven kinds present, by name, not by count" -- contreforts-config-api#27's own
/// Required Tests section: a route that returned the right count of anonymous or malformed entries would
/// pass a bare `len() == 7` check while still being useless; this names every one, the same
/// way contreforts-config-api#6's `NoSuchKind` refuses to collapse distinguishable failures
/// into one.
#[tokio::test]
async fn all_seven_connector_kinds_are_present_by_name() {
    let h = crate::common::harness();

    let (status, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/product-graph/connectors",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "route must exist: got body {body}");

    let served = body.as_array().cloned().unwrap_or_default();
    let served_kinds: Vec<&str> = served.iter().filter_map(|c| c["kind"].as_str()).collect();

    for kind in all_kinds() {
        assert!(
            served_kinds.contains(&kind),
            "connector kind '{kind}' is missing from the served product graph -- got kinds: \
             {served_kinds:?}"
        );
    }
    assert_eq!(
        served_kinds.len(),
        contreforts_product::CONTRIBUTORS.len(),
        "expected exactly this build's contributing connector kinds, got {}: {served_kinds:?}",
        served_kinds.len()
    );
}

async fn fetch_connector(router: &axum::Router, kind: &str) -> Value {
    let (status, body) = request(
        router,
        Method::GET,
        &format!("/api/v1/product-graph/connectors/{kind}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "GET /api/v1/product-graph/connectors/{kind} must succeed; got {status} with body {body}"
    );
    body
}

/// contreforts-config-api#27's Required Tests, bullet 1 ("Completeness, not superset"): for
/// each contributor, the served property set equals its declaration's sh:path set exactly.
/// Run against a first implementation that reuses `Declaration.properties` unmodified against
/// the AGGREGATE `PRODUCT_GRAPH_TTL` via `contreforts_declaration::validate`
/// directly, the pre-contreforts-config-api#37 `find_connector_shape` would have handed back
/// the same one arbitrary connector's fields for every kind requested here -- every per-kind
/// check but one would fail with the WRONG FIELD SET, not merely with "some fields missing",
/// which is the point: this test only ever passes through an implementation that really walks
/// every connector's own shape. It is deliberately not written in terms of a count, because
/// the count is `CONTRIBUTORS.len()` and moves whenever a connector lands.
#[tokio::test]
async fn each_connector_kind_serves_exactly_its_declared_field_set() {
    let h = crate::common::harness();

    let expected: &[(&str, &[&str])] = &[
        ("forgejo", &["label", "instanceUrl", "token"]),
        ("gitlab", &["label", "instanceUrl", "token"]),
        (
            "erpnext",
            &["companyName", "instanceUrl", "apiKey", "apiSecret"],
        ),
        ("pennylane", &["token", "baseUrl"]),
        (
            "caldav",
            &[
                "label",
                "instanceUrl",
                "calendarHome",
                "customer",
                "authMode",
                "username",
                "password",
                "token",
            ],
        ),
        (
            "o365",
            &[
                "label",
                "userPrincipal",
                "customer",
                "authMode",
                "tenantId",
                "clientId",
                "clientSecret",
                "token",
                "refreshToken",
            ],
        ),
        (
            "stalwart",
            &[
                "label",
                "jmapBaseUrl",
                "adminUser",
                "adminPass",
                "listenPort",
                "stateDir",
                "dbPath",
                "smtpLocalHost",
                "smtpLocalPort",
                "smtpRelayHost",
                "smtpRelayPort",
                "imipAnchorDomain",
                "ollamaUrl",
                "ollamaModel",
                "ollamaTimeoutSecs",
                "customer",
            ],
        ),
    ];

    for (kind, fields) in expected {
        let connector = fetch_connector(&h.router, kind).await;
        let actual = path_set(&connector);
        let expected_set: std::collections::BTreeSet<String> =
            fields.iter().map(|s| s.to_string()).collect();
        assert_eq!(
            actual,
            expected_set,
            "'{kind}': served property set does not equal its declaration's sh:path set. \
             missing: {:?}; unexpected extra: {:?}",
            expected_set.difference(&actual).collect::<Vec<_>>(),
            actual.difference(&expected_set).collect::<Vec<_>>(),
        );
    }
}

/// contreforts-config-api#27's Required Tests, bullet 3 ("Constraint round-trip"): stalwart's
/// numeric bounds, caldav's sh:in enum, and forgejo's sh:pattern must all appear, correctly
/// typed, in the served JSON -- regression coverage for exactly the constraints
/// `product/tests/declaration_gaps.rs` found `PropertyShape` silently drops today
/// (model.rs:250-256's `_ => {}` arm).
#[tokio::test]
async fn numeric_bounds_enum_values_and_pattern_survive_into_the_response() {
    let h = crate::common::harness();

    let stalwart = fetch_connector(&h.router, "stalwart").await;
    let listen_port = properties_of(&stalwart)
        .iter()
        .find(|p| p["path"] == "listenPort")
        .expect("stalwart serves listenPort");
    assert_eq!(
        listen_port["min_inclusive"],
        serde_json::json!(1),
        "stalwart:listenPort's sh:minInclusive 1 (declaration.ttl:199) must survive as a \
         typed number, got: {listen_port}"
    );
    assert_eq!(
        listen_port["max_inclusive"],
        serde_json::json!(65535),
        "stalwart:listenPort's sh:maxInclusive 65535 (declaration.ttl:200) must survive as a \
         typed number, got: {listen_port}"
    );

    let caldav = fetch_connector(&h.router, "caldav").await;
    let auth_mode = properties_of(&caldav)
        .iter()
        .find(|p| p["path"] == "authMode")
        .expect("caldav serves authMode");
    let in_values: Vec<String> = auth_mode["in"]
        .as_array()
        .unwrap_or_else(|| panic!("caldav:authMode's 'in' must be a JSON array, got: {auth_mode}"))
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    assert_eq!(
        in_values,
        vec!["basic".to_string(), "bearer".to_string()],
        "caldav:authMode's sh:in ( \"basic\" \"bearer\" ) (declaration.ttl:209) must survive, \
         got: {auth_mode}"
    );

    let forgejo = fetch_connector(&h.router, "forgejo").await;
    let instance_url = properties_of(&forgejo)
        .iter()
        .find(|p| p["path"] == "instanceUrl")
        .expect("forgejo serves instanceUrl");
    assert_eq!(
        instance_url["pattern"],
        serde_json::json!("^https?://[^\\s]+$"),
        "forgejo:instanceUrl's sh:pattern (declaration.ttl:226) must survive, got: {instance_url}"
    );
}

/// contreforts-config-api#27's Part 2 requirement: for a discriminated-union connector, the
/// route must walk into the sh:xone alternatives and serve BOTH variants' own field sets,
/// "or the generator this feeds will render the auth-mode picker and nothing behind it."
/// caldav's two variants (Basic: username/password; Bearer: token) must both be present,
/// each carrying its own real requiredness (sh:minCount 1 inside the alternative -- see
/// `product/tests/declaration_gaps.rs` for why the flat property list alone cannot express
/// this).
#[tokio::test]
async fn both_caldav_auth_variants_are_present_with_their_own_required_fields() {
    let h = crate::common::harness();
    let caldav = fetch_connector(&h.router, "caldav").await;

    assert_eq!(
        caldav["ui_shape"],
        serde_json::json!("discriminated-union"),
        "caldav:CaldavConnectorShape carries contreforts:uiShape \"discriminated-union\" \
         (declaration.ttl:126); got: {caldav}"
    );

    let variants = caldav["variants"].as_array().unwrap_or_else(|| {
        panic!("caldav must serve its sh:xone alternatives under 'variants'; got: {caldav}")
    });
    assert_eq!(
        variants.len(),
        2,
        "caldav declares exactly two sh:xone alternatives (BasicAuthShape, BearerAuthShape, \
         declaration.ttl:286-289); got {} variant(s): {variants:?}",
        variants.len()
    );

    let discriminants: Vec<&str> = variants
        .iter()
        .filter_map(|v| v["discriminant_value"].as_str())
        .collect();
    assert!(
        discriminants.contains(&"basic") && discriminants.contains(&"bearer"),
        "expected variants discriminated by authMode's real values \"basic\" and \"bearer\" \
         (declaration.ttl:295, :308); got: {discriminants:?}"
    );

    let basic_variant = variants
        .iter()
        .find(|v| v["discriminant_value"] == "basic")
        .expect("a basic variant is present");
    let basic_fields = properties_of(basic_variant);
    let password = basic_fields
        .iter()
        .find(|p| p["path"] == "password")
        .unwrap_or_else(|| {
            panic!("basic variant must carry its own 'password' field; got: {basic_variant}")
        });
    assert_eq!(
        password["min_count"],
        serde_json::json!(1),
        "caldav:password is sh:minCount 1 inside BasicAuthShape (declaration.ttl:300) -- the \
         real requirement a form generator needs to know password is mandatory when \
         authMode=\"basic\"; got: {password}"
    );

    let bearer_variant = variants
        .iter()
        .find(|v| v["discriminant_value"] == "bearer")
        .expect("a bearer variant is present");
    let bearer_fields = properties_of(bearer_variant);
    assert!(
        bearer_fields.iter().any(|p| p["path"] == "token"),
        "bearer variant must carry its own 'token' field; got: {bearer_variant}"
    );
    assert!(
        !bearer_fields
            .iter()
            .any(|p| p["path"] == "username" || p["path"] == "password"),
        "bearer variant must not carry Basic-only fields (declaration.ttl's own exclusion, \
         sh:maxCount 0 on username/password inside BearerAuthShape); got: {bearer_variant}"
    );
}

/// contreforts-config-api#27's D8 note: "a secret-flagged property's presence must still be
/// marked secret: true so the generator knows to render it write-only" -- and, since this
/// route serves shapes only, never connector instance data, there is no value to leak in the
/// first place. Both halves pinned here: forgejo's real secret field (`token`,
/// declaration.ttl:251) is marked, and nothing anywhere in the response carries an instance
/// value for it (or for any property) -- a "value" key appearing at all on a property object
/// would mean this route had grown a code path serving stored data, not shape.
#[tokio::test]
async fn secret_fields_are_flagged_and_no_property_ever_carries_an_instance_value() {
    let h = crate::common::harness();

    let forgejo = fetch_connector(&h.router, "forgejo").await;
    let token = properties_of(&forgejo)
        .iter()
        .find(|p| p["path"] == "token")
        .expect("forgejo serves token");
    assert_eq!(
        token["secret"],
        serde_json::json!(true),
        "forgejo:token carries contreforts:secret true (declaration.ttl:251) and must be \
         marked secret in the response so a generator renders it write-only; got: {token}"
    );

    let (_, all_connectors) = request(
        &h.router,
        Method::GET,
        "/api/v1/product-graph/connectors",
        None,
    )
    .await;
    let serialized = all_connectors.to_string();
    assert!(
        !serialized.contains("\"value\""),
        "this route serves the shapes graph only, never connector instance data -- a \
         \"value\" key anywhere in the response would mean it had grown a path capable of \
         leaking stored (and possibly secret) data. Response: {serialized}"
    );
}

/// contreforts-config-api#27's Required Tests, final bullet: an unknown connector kind must
/// be a distinguishable error, not an empty success -- mirroring
/// contreforts-config-api#6's `NoSuchKind`, which this route must not flatten back down to
/// an undistinguishable "nothing here".
#[tokio::test]
async fn unknown_connector_kind_is_a_distinguishable_error_not_an_empty_success() {
    let h = crate::common::harness();

    let (status, body) = request(
        &h.router,
        Method::GET,
        "/api/v1/product-graph/connectors/not-a-real-connector",
        None,
    )
    .await;

    assert!(
        status.is_client_error(),
        "an unknown connector kind must be a 4xx, not a 200 with an empty or null body; got \
         {status} with body {body}"
    );
    let message = body["error"].as_str().unwrap_or_default();
    assert!(
        message.contains("not-a-real-connector"),
        "the error must name the unknown kind so the failure is actionable, got: {message}"
    );
}
