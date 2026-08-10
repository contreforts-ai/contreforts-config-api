//! Phase F item W7 (contreforts/contreforts-config-api#42, tracked at
//! contreforts/contreforts-workspace#60): the **digested** product-graph read surface.
//!
//! `GET /api/v1/product-graph/forms` and `/forms/{kind}` serve W4's
//! [`contreforts_declaration::FormSchema`] -- resolved groups with their own label and order, a
//! closed `control` discriminant, an explicit `secret` flag, and `variants[]` as
//! `shown`/`required`/`hidden` presentation rules. The webui has no RDF awareness under the
//! architecture recorded on contreforts-workspace#60 comment 8637: it renders this and nothing
//! more, so every decision a client would otherwise have to make in JavaScript ("`sh:datatype
//! xsd:integer` means a spinner") has already been made in Rust, where an unrecognised construct
//! is a named [`contreforts_declaration::DigestError`] rather than a field that silently fails
//! to render.
//!
//! ## Relationship to `tests/product_graph.rs`
//!
//! That file pins the **raw** surface (`/product-graph/connectors`), which W7 does not touch.
//! Its seven tests must keep passing unmodified, and this file does not edit it. The one thing
//! shared is the seven-kind field-set table, lifted into `tests/common/mod.rs` as
//! [`common::DECLARED_FIELD_SETS`] and asserted here against **both** surfaces, so the two
//! copies cannot drift apart unnoticed.
//!
//! ## What the response shape is, and why
//!
//! `Vec<FormSchema>` is served verbatim -- W4's own doc comment settles this ("`Serialize` is not
//! incidental: W7 serves these verbatim rather than re-modelling them in a second wire struct,
//! so this type *is* the wire contract"). So `control` is serde's default external tagging:
//! `{"Text": {"pattern": ..., "min_length": ...}}`, `{"Integer": {"min": ..., "max": ...}}`,
//! `{"Select": {"options": [...]}}` and the bare string `"Secret"` for the unit variant.
//! [`control_tag`] below reads the discriminant out of either shape.
//!
//! `graph_version` is carried on this surface as the `ETag` **header** rather than in the body,
//! because the body is `Vec<FormSchema>`/`FormSchema` verbatim and the acceptance criterion is
//! that `/forms` returns "a JSON array with one object per contributor". The value-document surface, which
//! has an envelope of its own, carries it as a body field; `tests/connector_values.rs` asserts
//! the two agree. See the task report's design-decision section.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use axum::http::{Method, StatusCode};
use serde_json::Value;

use common::{DECLARED_FIELD_SETS, DECLARED_SECRET_FIELDS, request, request_with_headers};

/// Every kind that contributes a declaration to this crate's compiled-in `PRODUCT_GRAPH_TTL`,
/// derived from the build's own manifest rather than restated (the one literal list lives in
/// `product/src/lib.rs`).
///
/// Deliberately NOT the same thing as [`DECLARED_FIELD_SETS`]'s keys, which stay literal: those
/// are facts about each connector's own `declaration.ttl`, and re-deriving them would compare
/// the implementation to itself. The *kind list* is not such a fact -- it is this build's
/// feature set, produced by an independent mechanism (`links`/`DEP_*`), so checking the served
/// kinds against it is evidence rather than restatement. Every other test still indexes the
/// field/secret tables by name, so a table that lost an entry is a missing-key panic, not a
/// silently shorter loop.
fn all_kinds() -> Vec<&'static str> {
    contreforts_product::CONTRIBUTORS
        .iter()
        .map(|c| c.kind)
        .collect()
}

// ── helpers ───────────────────────────────────────────────────────────────────

async fn all_forms(router: &axum::Router) -> Vec<Value> {
    let (status, body) = request(router, Method::GET, "/api/v1/product-graph/forms", None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "GET /api/v1/product-graph/forms must serve the digested form schemas; got {status} \
         with body {body}"
    );
    body.as_array()
        .unwrap_or_else(|| panic!("expected a JSON array of form schemas, got: {body}"))
        .clone()
}

async fn form_for(router: &axum::Router, kind: &str) -> Value {
    let (status, body) = request(
        router,
        Method::GET,
        &format!("/api/v1/product-graph/forms/{kind}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "GET /api/v1/product-graph/forms/{kind} must succeed; got {status} with body {body}"
    );
    body
}

fn groups_of(schema: &Value) -> &Vec<Value> {
    schema["groups"].as_array().unwrap_or_else(|| {
        panic!(
            "form schema for '{}' has no 'groups' array: {schema}",
            schema["kind"]
        )
    })
}

fn fields_of(group: &Value) -> &Vec<Value> {
    group["fields"]
        .as_array()
        .unwrap_or_else(|| panic!("group has no 'fields' array: {group}"))
}

/// Every field id in a schema, flattened across its groups.
fn flat_field_ids(schema: &Value) -> BTreeSet<String> {
    groups_of(schema)
        .iter()
        .flat_map(|g| fields_of(g).iter())
        .map(|f| {
            f["id"]
                .as_str()
                .unwrap_or_else(|| panic!("field has no string 'id': {f}"))
                .to_string()
        })
        .collect()
}

/// Every field in a schema, by id, flattened across its groups.
fn flat_fields(schema: &Value) -> BTreeMap<String, Value> {
    groups_of(schema)
        .iter()
        .flat_map(|g| fields_of(g).iter())
        .map(|f| {
            (
                f["id"]
                    .as_str()
                    .unwrap_or_else(|| panic!("field has no string 'id': {f}"))
                    .to_string(),
                f.clone(),
            )
        })
        .collect()
}

/// The `control` discriminant's name, out of either serde external-tagging shape: an object with
/// one key (`{"Text": {..}}`) for the data-carrying variants, a bare string (`"Secret"`) for the
/// unit ones.
fn control_tag(field: &Value) -> String {
    match &field["control"] {
        Value::String(name) => name.clone(),
        Value::Object(map) if map.len() == 1 => map.keys().next().cloned().unwrap_or_default(),
        other => panic!(
            "field '{}' carries an unrecognised 'control' -- W7 must serve a closed discriminant, \
             not {other}",
            field["id"]
        ),
    }
}

fn string_list(value: &Value, what: &str) -> BTreeSet<String> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("expected '{what}' to be an array of field ids, got: {value}"))
        .iter()
        .map(|v| {
            v.as_str()
                .unwrap_or_else(|| panic!("'{what}' holds a non-string entry: {v}"))
                .to_string()
        })
        .collect()
}

fn set_of(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// The `ETag` header's value with HTTP's own quoting (and any weak-validator prefix) removed --
/// `ETag: "abc"` and `ETag: W/"abc"` both carry the entity tag `abc`.
pub fn etag_value(headers: &axum::http::HeaderMap) -> String {
    let raw = headers
        .get(axum::http::header::ETAG)
        .unwrap_or_else(|| {
            panic!("no ETag response header -- W7 stamps the graph version on this surface")
        })
        .to_str()
        .expect("ETag header is not valid ASCII");
    raw.trim_start_matches("W/").trim_matches('"').to_string()
}

// ── the route exists and covers every declared kind ───────────────────────────

/// contreforts-config-api#42's first acceptance criterion: `200` and a JSON array of exactly
/// seven objects, one per declared kind, **by name**.
///
/// This is also the check that W7 has not inherited contreforts-config-api#37. That issue's
/// title over-claims: its own pinned test calls `contreforts_declaration::validate`, the
/// *singular* entry point that folds the whole aggregate union into one `Declaration`. Building
/// this route on `validate()` -- or on anything that reduces the aggregate to one shape -- serves
/// **one** schema here, not seven, and this assertion says so in those words.
#[tokio::test]
async fn one_digested_schema_is_served_per_contributor() {
    let h = common::harness();

    let schemas = all_forms(&h.router).await;
    let served: Vec<&str> = schemas.iter().filter_map(|s| s["kind"].as_str()).collect();

    for kind in all_kinds() {
        assert!(
            served.contains(&kind),
            "connector kind '{kind}' has no digested form schema -- served kinds: {served:?}"
        );
    }
    assert_eq!(
        served.len(),
        contreforts_product::CONTRIBUTORS.len(),
        "expected one digested form schema per contributor, got {}: \
         {served:?}. A single schema here is the signature of building this route on \
         contreforts_declaration::validate() (the singular entry point, which folds the whole \
         aggregate product graph into ONE Declaration) instead of declarations() -- \
         contreforts-config-api#37, which W7 must not inherit",
        served.len()
    );
}

/// Both product-graph surfaces, raw and digested, against the **same** seven literal
/// `sh:path` local-name sets.
///
/// The literal is the point: an expectation re-derived from `declarations()` at test time
/// compares the implementation to itself and holds for any implementation, including one that
/// serves the same arbitrary connector's fields under all seven kinds -- the exact defect
/// contreforts-config-api#27 item 3 fixed. Asserting it against the raw route too is what keeps
/// `common::DECLARED_FIELD_SETS` from drifting away from the copy still inline in
/// `tests/product_graph.rs`, which W7 must leave unmodified.
#[tokio::test]
async fn the_raw_and_digested_surfaces_agree_on_every_declared_field_set() {
    let h = common::harness();

    for (kind, fields) in DECLARED_FIELD_SETS {
        let expected = set_of(fields);

        let digested = flat_field_ids(&form_for(&h.router, kind).await);
        assert_eq!(
            digested,
            expected,
            "'{kind}': the digested schema's flattened groups[].fields[].id set does not equal \
             its declared sh:path local-name set. missing: {:?}; unexpected extra: {:?}",
            expected.difference(&digested).collect::<Vec<_>>(),
            digested.difference(&expected).collect::<Vec<_>>(),
        );

        let (status, raw) = request(
            &h.router,
            Method::GET,
            &format!("/api/v1/product-graph/connectors/{kind}"),
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "'{kind}': the raw /product-graph/connectors surface must keep working untouched; \
             got {status} with body {raw}"
        );
        let raw_paths: BTreeSet<String> = raw["properties"]
            .as_array()
            .unwrap_or_else(|| panic!("'{kind}': raw connector object has no 'properties': {raw}"))
            .iter()
            .map(|p| p["path"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            raw_paths, expected,
            "'{kind}': common::DECLARED_FIELD_SETS has drifted away from the raw \
             /product-graph/connectors surface (and so from the copy inline in \
             tests/product_graph.rs). raw route served: {raw_paths:?}"
        );
    }
}

// ── groups ────────────────────────────────────────────────────────────────────

/// Every group in every schema carries a non-empty `label` and an integer `order`.
///
/// W4 makes both non-optional in the type, so the risk this guards is not `null` -- it is a
/// route that flattens the groups away, empties the heading, or serialises `order` as a string
/// (which a JavaScript sort would then order lexicographically: `"10" < "2"`).
#[tokio::test]
async fn every_group_of_every_schema_has_a_nonempty_label_and_an_integer_order() {
    let h = common::harness();

    for schema in all_forms(&h.router).await {
        let kind = schema["kind"].as_str().unwrap_or("<no kind>").to_string();
        let groups = groups_of(&schema);
        assert!(
            !groups.is_empty(),
            "'{kind}': the digested schema has no groups at all -- every declared field belongs \
             to a resolved sh:PropertyGroup"
        );
        for group in groups {
            let id = group["id"].as_str().unwrap_or("<no id>");
            let label = group["label"]
                .as_str()
                .unwrap_or_else(|| panic!("'{kind}': group '{id}' has no string 'label': {group}"));
            assert!(
                !label.trim().is_empty(),
                "'{kind}': group '{id}' has an empty label -- a section with no heading is a \
                 field the user cannot find"
            );
            assert!(
                group["order"].is_i64(),
                "'{kind}': group '{id}' ('{label}') must carry sh:order as a JSON integer, got: \
                 {}",
                group["order"]
            );
        }
    }
}

/// caldav's three groups, by label and order, in served order.
///
/// contreforts-config-api#42 names these exactly: `Connection`, `Authentication`, `Scope` with
/// `order` 1, 2, 3 -- confirmed against `crates/contreforts-connector-caldav/declaration.ttl`'s
/// own `sh:PropertyGroup` block. This is the assertion the mutation "drop one group from a
/// schema in the digest response" must fail, and it names the missing group by label.
#[tokio::test]
async fn caldavs_three_groups_are_connection_authentication_and_scope_in_that_order() {
    let h = common::harness();
    let caldav = form_for(&h.router, "caldav").await;

    let served: Vec<(String, i64)> = groups_of(&caldav)
        .iter()
        .map(|g| {
            (
                g["label"].as_str().unwrap_or("<no label>").to_string(),
                g["order"].as_i64().unwrap_or(i64::MIN),
            )
        })
        .collect();

    let expected: Vec<(String, i64)> = vec![
        ("Connection".to_string(), 1),
        ("Authentication".to_string(), 2),
        ("Scope".to_string(), 3),
    ];

    for (label, order) in &expected {
        assert!(
            served.iter().any(|(l, _)| l == label),
            "caldav's group '{label}' (sh:order {order}) is missing from the digested schema -- \
             served groups: {served:?}"
        );
    }
    assert_eq!(
        served, expected,
        "caldav's groups must be served as exactly [Connection/1, Authentication/2, Scope/3], in \
         that order; got {served:?}"
    );
}

// ── variants ──────────────────────────────────────────────────────────────────

/// One alternative's expectation: `(discriminant value, shown, required, hidden)`.
///
/// A named alias purely to satisfy `clippy::type_complexity` under the workspace's
/// `-D warnings` gate; the tuple it names is unchanged, as is every value built from it. Added
/// by a2 (W7 GREEN) on top of a1's RED commit and flagged in the task report -- the only edit
/// this chain made to a1's test files, and it touches no assertion.
type VariantExpectation = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
);

/// caldav's `sh:xone` reaches the client as presentation rules, for **both** auth modes.
///
/// A rule set that covered only the first alternative would render a form that can be switched
/// into `bearer` and then shows nothing to fill in. The discriminator itself appears in none of
/// the three lists: it carries `sh:minCount 1` inside all four real alternatives, so a naive
/// filter yields `["authMode", "username", "password"]` for caldav-basic.
#[tokio::test]
async fn caldav_variants_carry_shown_required_and_hidden_for_both_auth_modes() {
    let h = common::harness();
    let caldav = form_for(&h.router, "caldav").await;

    let rules = caldav["variants"]
        .as_array()
        .unwrap_or_else(|| panic!("caldav's schema has no 'variants' array: {caldav}"));
    assert_eq!(
        rules.len(),
        2,
        "caldav declares a two-alternative sh:xone (basic, bearer); got {} variant rule(s): {:?}",
        rules.len(),
        rules
    );

    let expected: [VariantExpectation; 2] = [
        (
            "basic",
            &["username", "password"],
            &["username", "password"],
            &["token"],
        ),
        ("bearer", &["token"], &["token"], &["username", "password"]),
    ];

    for (value, shown, required, hidden) in expected {
        let rule = rules
            .iter()
            .find(|r| r["discriminant_value"] == value)
            .unwrap_or_else(|| {
                panic!(
                    "caldav has no variant rule for authMode '{value}' -- a form switched into \
                     '{value}' would have no show/hide/require instructions at all. served: \
                     {rules:?}"
                )
            });

        assert_eq!(
            rule["discriminant_field"], "authMode",
            "caldav's '{value}' rule must be discriminated on 'authMode', got: {}",
            rule["discriminant_field"]
        );
        assert_eq!(
            string_list(&rule["shown"], "shown"),
            set_of(shown),
            "caldav authMode='{value}': wrong 'shown' set"
        );
        assert_eq!(
            string_list(&rule["required"], "required"),
            set_of(required),
            "caldav authMode='{value}': wrong 'required' set"
        );
        assert_eq!(
            string_list(&rule["hidden"], "hidden"),
            set_of(hidden),
            "caldav authMode='{value}': wrong 'hidden' set"
        );

        for list in ["shown", "required", "hidden"] {
            assert!(
                !string_list(&rule[list], list).contains("authMode"),
                "caldav authMode='{value}': the discriminator 'authMode' must appear in none of \
                 shown/required/hidden, but it is in '{list}' -- it carries sh:minCount 1 inside \
                 every alternative, so a naive filter picks it up"
            );
        }
    }
}

// ── secrets ───────────────────────────────────────────────────────────────────

/// Exactly the declared `contreforts:secret true` fields carry `secret: true`, and each of them
/// renders as `Control::Secret`.
///
/// Checked against the literal [`DECLARED_SECRET_FIELDS`], not against the schema's own flags:
/// projecting the expectation out of the served payload would hold for a digest that dropped the
/// flag on every field, which is the same digest that makes `/connector-values` serve every
/// stored credential in the clear.
///
/// **Seven kinds carry a secret, not six** -- see [`DECLARED_SECRET_FIELDS`]'s own comment.
#[tokio::test]
async fn exactly_the_declared_secret_fields_are_flagged_secret_and_rendered_as_secret_controls() {
    let h = common::harness();

    for (kind, secrets) in DECLARED_SECRET_FIELDS {
        let schema = form_for(&h.router, kind).await;
        let fields = flat_fields(&schema);
        let expected = set_of(secrets);

        let flagged: BTreeSet<String> = fields
            .iter()
            .filter(|(_, f)| f["secret"] == Value::Bool(true))
            .map(|(id, _)| id.clone())
            .collect();
        assert_eq!(
            flagged,
            expected,
            "'{kind}': wrong set of fields flagged secret: true. not flagged but declared \
             contreforts:secret true: {:?}; flagged but not declared secret: {:?}",
            expected.difference(&flagged).collect::<Vec<_>>(),
            flagged.difference(&expected).collect::<Vec<_>>(),
        );

        for path in *secrets {
            let field = fields
                .get(*path)
                .unwrap_or_else(|| panic!("'{kind}': declared secret field '{path}' is absent"));
            assert_eq!(
                control_tag(field),
                "Secret",
                "'{kind}': sh:path '{path}' is declared contreforts:secret true but is served \
                 with control '{}' -- a non-secret control renders the stored credential into a \
                 readable box",
                control_tag(field)
            );
        }
    }
}

// ── the 404 ───────────────────────────────────────────────────────────────────

/// A kind that is not among the seven is `404` with a body naming it -- not an empty `200`, not
/// an empty array. Mirrors the raw route's own refusal
/// (`tests/product_graph.rs::unknown_connector_kind_is_a_distinguishable_error_not_an_empty_success`).
///
/// `visio` used to be the most interesting case here -- a real connector kind with a retained
/// hand-written webui form and no declaration. contreforts/contreforts-workspace#92 declared it,
/// so it moved to the positive assertions above and `matrix` now carries that role: a kind
/// `ConnectorConfig` genuinely supports, with its own typed screen and no declaration, where
/// "the kind exists but has no form schema" must stay distinguishable from "success, no fields".
#[tokio::test]
async fn a_kind_with_no_declared_form_is_a_404_naming_it_not_an_empty_success() {
    let h = common::harness();

    for kind in ["matrix", "smtp", "not_a_connector_at_all"] {
        let (status, body) = request(
            &h.router,
            Method::GET,
            &format!("/api/v1/product-graph/forms/{kind}"),
            None,
        )
        .await;

        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "GET /api/v1/product-graph/forms/{kind} must be 404: the compiled-in product graph \
             declares no such kind. Got {status} with body {body} -- an empty 200 is exactly the \
             'absence presenting as success' shape this surface exists to close"
        );
        assert!(
            body.to_string().contains(kind),
            "the 404 body must name the kind that was asked for ('{kind}'), got: {body}"
        );
    }
}

// ── the graph version ─────────────────────────────────────────────────────────

/// `graph_version` is stable across calls and is what the `ETag` header carries.
///
/// The webui uses it to detect that the schema moved under an open tab (W8's failure table), so
/// a version that changed per request would make every open tab report a stale schema forever,
/// and one that is absent gives it nothing to compare.
#[tokio::test]
async fn the_graph_version_is_stable_across_calls_and_is_served_as_the_etag() {
    let h = common::harness();

    let (status_a, headers_a, _) =
        request_with_headers(&h.router, Method::GET, "/api/v1/product-graph/forms", None).await;
    assert_eq!(status_a, StatusCode::OK, "first GET /forms must succeed");
    let (status_b, headers_b, _) =
        request_with_headers(&h.router, Method::GET, "/api/v1/product-graph/forms", None).await;
    assert_eq!(status_b, StatusCode::OK, "second GET /forms must succeed");

    let a = etag_value(&headers_a);
    let b = etag_value(&headers_b);
    assert!(
        !a.is_empty(),
        "the ETag on /api/v1/product-graph/forms must not be empty -- an empty entity tag gives \
         the webui nothing to compare an open tab against"
    );
    assert_eq!(
        a, b,
        "the graph version must be byte-identical across two consecutive GET \
         /api/v1/product-graph/forms calls; got '{a}' then '{b}'. The compiled-in product graph \
         cannot change at runtime, so a version that moves per request is a hash of something \
         other than the graph"
    );

    let (_, headers_kind, _) = request_with_headers(
        &h.router,
        Method::GET,
        "/api/v1/product-graph/forms/caldav",
        None,
    )
    .await;
    assert_eq!(
        etag_value(&headers_kind),
        a,
        "GET /api/v1/product-graph/forms/caldav must carry the same graph version as the list \
         surface -- both are digests of the one compiled-in PRODUCT_GRAPH_TTL"
    );
}
