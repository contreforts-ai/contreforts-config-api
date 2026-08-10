//! Phase F item W7 (contreforts/contreforts-config-api#42): the **value document** keyed by
//! declared `sh:path` local names.
//!
//! `GET|PUT|DELETE /api/v1/companies/{slug}/connector-values/{kind}[/{label}]`, backed entirely
//! by W6's `ConfigGraph::{get,set}_declared_connector` (contreforts/contreforts-config#11) with
//! no per-kind arm anywhere in this crate. It sits **beside** the existing typed CRUD at
//! `src/routes/connectors.rs`, which speaks the `ConnectorConfig` enum: two vocabularies over
//! the same stored triples, deliberately. The typed route serves the four undeclared kinds and
//! visio's retained hand-written form (contreforts/contreforts-workspace#92); this one serves
//! the seven generated forms.
//!
//! ## D8, and why this is the first read surface it binds
//!
//! `grep -ni 'elid\|redact\|secret'` over `src/service.rs`, `src/routes/connectors.rs` and
//! `src/dto.rs` returns nothing today, and `tests/connectors.rs:22,154,160` round-trip
//! `api_secret` and `client_secret` in the clear through the typed route. So
//! `/connector-values` is the **first** D8-compliant read surface in the tree
//! (contreforts/contreforts-workspace#19 D8: "The API never serves its value. The generated form
//! renders an empty box meaning 'unchanged', and submitting it empty is a no-op, not a clear."),
//! not a restatement of existing behaviour.
//!
//! Three consequences, each pinned below:
//!
//! 1. `GET` omits **every** field the schema flags `secret: true` -- no value, no mask, no
//!    placeholder. Omission rather than a `{"set": true}` sentinel is the strictly weaker claim
//!    and the sentinel can be added later without changing the non-leak property; flagged to the
//!    maintainer as contreforts-config-api#42 "Unsettled 1".
//! 2. A `PUT` body that omits a key means **unchanged**, and that is W6's read-merge doing the
//!    work, not this crate's. A route that forwarded an absent key through as `None` would reach
//!    `write_connector`, which drops `None`s and then clears the connector -- destroying the
//!    stored secret on every save of a form that, by rule 1, never received it.
//! 3. The legacy `/companies/{slug}/connectors` route is **not** given elision here: visio's
//!    retained form prefills its two secrets from it
//!    (`contreforts-config-webui/src/lib/api/config-api.js` reads `conn.kutt_api_key` /
//!    `conn.service_api_key`) and its save builder sends whatever is in the box, so eliding there
//!    would blank both and make visio unsaveable. That route is what
//!    `omitting_a_secret_on_a_second_put_leaves_the_stored_value_untouched` reads through.
//!
//! ## Why there is no whole-document round trip
//!
//! contreforts-config-api#42 asks for a "PUT then GET then compare". That is unsatisfiable:
//! **all seven** declared kinds carry at least one `contreforts:secret true` field (the issue
//! says six -- see `common::DECLARED_SECRET_FIELDS`), so a whole-document comparison fails on
//! every one of them. It is split into a non-secret half and a secret half.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use common::{DECLARED_SECRET_FIELDS, request, request_with_headers, seed_company};

const SLUG: &str = "acme";

/// The two kinds whose `ConnectorDescriptor` is a singleton: no `label` IRI segment, and no
/// declared `label` field either (their `sh:path` sets are `companyName/instanceUrl/apiKey/
/// apiSecret` and `token/baseUrl`). Every other declared kind is addressed `.../{kind}/{label}`.
const SINGLETON_KINDS: [&str; 2] = ["erpnext", "pennylane"];

const LABEL: &str = "main";

/// A complete, SHACL-valid value document per kind, keyed by declared `sh:path` local name.
///
/// Hand-written rather than generated, because the declared constraints these must satisfy are
/// not derivable from the schema alone: `instanceUrl`/`jmapBaseUrl`/`ollamaUrl`/`baseUrl` carry
/// `sh:pattern "^https?://[^\\s]+$"`, the four stalwart integers carry `sh:minInclusive`/
/// `sh:maxInclusive`, and `label` carries `sh:minLength 1`.
///
/// What *is* taken from the served schema, in [`check_document_against_schema`], is the part
/// that matters: which fields exist, which are required, which the chosen discriminant hides,
/// and which are secret. A document that stopped covering a required field, or started naming a
/// field the schema does not declare, fails there rather than silently under-testing.
///
/// caldav is written with `authMode` `basic` and o365 with `client_credentials`, so neither
/// document names a field its own alternative `hidden`s -- W6 drops those in its variant
/// reconciliation, and a document that included them would fail the round trip for a reason that
/// has nothing to do with this route.
const DOCUMENTS: &[(&str, &[(&str, &str)])] = &[
    (
        "forgejo",
        &[
            ("label", LABEL),
            ("instanceUrl", "https://git.example.com"),
            ("token", "forgejo-token-value"),
        ],
    ),
    (
        "gitlab",
        &[
            ("label", LABEL),
            ("instanceUrl", "https://gitlab.example.com"),
            ("token", "gitlab-token-value"),
        ],
    ),
    (
        "erpnext",
        &[
            ("companyName", "Acme Ltd"),
            ("instanceUrl", "https://erp.example.com"),
            ("apiKey", "erpnext-api-key-value"),
            ("apiSecret", "erpnext-api-secret-value"),
        ],
    ),
    (
        "pennylane",
        &[
            ("token", "pennylane-token-value"),
            ("baseUrl", "https://api.pennylane.example.com"),
        ],
    ),
    (
        "caldav",
        &[
            ("label", LABEL),
            ("instanceUrl", "https://dav.example.com/remote.php/dav"),
            ("calendarHome", "/calendars/acme/"),
            ("customer", "acme-corp"),
            ("authMode", "basic"),
            ("username", "dav-user"),
            ("password", "caldav-password-value"),
        ],
    ),
    (
        "o365",
        &[
            ("label", LABEL),
            ("userPrincipal", "user@example.com"),
            ("customer", "acme-corp"),
            ("authMode", "client_credentials"),
            ("tenantId", "tenant-id-value"),
            ("clientId", "client-id-value"),
            ("clientSecret", "o365-client-secret-value"),
        ],
    ),
    (
        "stalwart",
        &[
            ("label", LABEL),
            ("jmapBaseUrl", "https://mail.example.com/jmap"),
            ("adminUser", "admin"),
            ("adminPass", "stalwart-admin-pass-value"),
            ("listenPort", "8081"),
            ("stateDir", "/var/lib/stalwart"),
            ("dbPath", "/var/lib/stalwart/db"),
            ("smtpLocalHost", "localhost"),
            ("smtpLocalPort", "25"),
            ("smtpRelayHost", "relay.example.com"),
            ("smtpRelayPort", "587"),
            ("imipAnchorDomain", "example.com"),
            ("ollamaUrl", "http://localhost:11434"),
            ("ollamaModel", "llama3"),
            ("ollamaTimeoutSecs", "60"),
            ("customer", "acme-corp"),
        ],
    ),
];

// ── helpers ───────────────────────────────────────────────────────────────────

fn value_url(kind: &str) -> String {
    if SINGLETON_KINDS.contains(&kind) {
        format!("/api/v1/companies/{SLUG}/connector-values/{kind}")
    } else {
        format!("/api/v1/companies/{SLUG}/connector-values/{kind}/{LABEL}")
    }
}

fn document(kind: &str) -> &'static [(&'static str, &'static str)] {
    DOCUMENTS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, doc)| *doc)
        .unwrap_or_else(|| panic!("no fixture document for connector kind '{kind}'"))
}

fn secrets_of(kind: &str) -> BTreeSet<String> {
    DECLARED_SECRET_FIELDS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, s)| s.iter().map(|f| f.to_string()).collect())
        .unwrap_or_else(|| panic!("no declared-secret entry for connector kind '{kind}'"))
}

fn body_for(kind: &str) -> Value {
    let mut values = serde_json::Map::new();
    for (field, value) in document(kind) {
        values.insert((*field).to_string(), json!(value));
    }
    json!({ "values": Value::Object(values) })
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
        "GET /api/v1/product-graph/forms/{kind} must succeed before a value document can be \
         built from it; got {status} with body {body}"
    );
    body
}

/// Every field of a served schema, by id.
fn flat_fields(schema: &Value) -> BTreeMap<String, Value> {
    schema["groups"]
        .as_array()
        .unwrap_or_else(|| panic!("schema has no 'groups': {schema}"))
        .iter()
        .flat_map(|g| {
            g["fields"]
                .as_array()
                .unwrap_or_else(|| panic!("group has no 'fields': {g}"))
                .iter()
        })
        .map(|f| (f["id"].as_str().unwrap_or_default().to_string(), f.clone()))
        .collect()
}

/// Bind the fixture document to the **served schema**, so the round trips below are testing the
/// schema the API actually publishes rather than a snapshot of it taken when this file was
/// written. Fails if the document names a field the schema does not declare, omits a field the
/// schema (or the selected variant) requires, or names a field the selected variant hides.
fn check_document_against_schema(kind: &str, schema: &Value) {
    let fields = flat_fields(schema);
    let doc: BTreeMap<&str, &str> = document(kind).iter().copied().collect();

    for key in doc.keys() {
        assert!(
            fields.contains_key(*key),
            "'{kind}': the fixture document names '{key}', which the served form schema does not \
             declare -- fixture and schema have drifted apart. schema fields: {:?}",
            fields.keys().collect::<Vec<_>>()
        );
    }

    let selected = doc.get("authMode").copied();
    let rule = schema["variants"]
        .as_array()
        .and_then(|rules| {
            rules
                .iter()
                .find(|r| Some(r["discriminant_value"].as_str().unwrap_or_default()) == selected)
        })
        .cloned();

    for (id, field) in &fields {
        let required_flat = field["required"] == Value::Bool(true);
        let required_by_variant = rule
            .as_ref()
            .and_then(|r| r["required"].as_array())
            .is_some_and(|list| list.iter().any(|v| v.as_str() == Some(id.as_str())));
        if required_flat || required_by_variant {
            assert!(
                doc.contains_key(id.as_str()),
                "'{kind}': the served schema requires '{id}' but the fixture document omits it \
                 -- the round trip below would be exercising an invalid write"
            );
        }
    }

    if let Some(rule) = &rule
        && let Some(hidden) = rule["hidden"].as_array()
    {
        for h in hidden {
            let h = h.as_str().unwrap_or_default();
            assert!(
                !doc.contains_key(h),
                "'{kind}': the fixture document names '{h}', which the selected variant \
                 '{}' hides -- W6 drops hidden fields in its variant reconciliation, so the \
                 round trip could never see it come back",
                selected.unwrap_or("<none>")
            );
        }
    }
}

async fn put_document(router: &axum::Router, kind: &str) {
    let (status, body) = request(router, Method::PUT, &value_url(kind), Some(body_for(kind))).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "PUT {} must succeed for a complete, SHACL-valid document; got {status} with body {body}",
        value_url(kind)
    );
}

/// `GET` the value document, returning its `values` map.
async fn get_values(router: &axum::Router, kind: &str) -> BTreeMap<String, Value> {
    let (status, body) = request(router, Method::GET, &value_url(kind), None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "GET {} must succeed after a PUT; got {status} with body {body}",
        value_url(kind)
    );
    body["values"]
        .as_object()
        .unwrap_or_else(|| {
            panic!(
                "the value document must carry a 'values' object keyed by declared sh:path local \
                 name; got: {body}"
            )
        })
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

// ── the round trip, split by D8 ───────────────────────────────────────────────

/// Round trip, **non-secret half**, for all seven declared kinds.
///
/// The document is validated against the served schema first, then written and read back, and
/// every non-secret field is compared for byte equality. The served non-secret key set must
/// equal the written one exactly -- a route that silently dropped a key would otherwise pass a
/// per-key loop over whatever survived.
#[tokio::test]
async fn every_non_secret_field_round_trips_byte_for_byte_for_all_seven_kinds() {
    let h = common::harness();
    seed_company(&h.router, SLUG).await;

    for (kind, _) in DOCUMENTS {
        let schema = form_for(&h.router, kind).await;
        check_document_against_schema(kind, &schema);
        let secrets = secrets_of(kind);

        put_document(&h.router, kind).await;
        let values = get_values(&h.router, kind).await;

        let expected: BTreeMap<&str, &str> = document(kind)
            .iter()
            .copied()
            .filter(|(field, _)| !secrets.contains(*field))
            .collect();

        let served_non_secret: BTreeSet<String> = values.keys().cloned().collect();
        let written_non_secret: BTreeSet<String> =
            expected.keys().map(|k| (*k).to_string()).collect();
        assert_eq!(
            served_non_secret,
            written_non_secret,
            "'{kind}': the non-secret key set served back does not equal the non-secret key set \
             written. missing from the response: {:?}; served but never written: {:?}",
            written_non_secret
                .difference(&served_non_secret)
                .collect::<Vec<_>>(),
            served_non_secret
                .difference(&written_non_secret)
                .collect::<Vec<_>>(),
        );

        for (field, written) in expected {
            assert_eq!(
                values.get(field),
                Some(&json!(written)),
                "'{kind}': non-secret field '{field}' did not round trip -- wrote '{written}', \
                 read back {:?}",
                values.get(field)
            );
        }
    }
}

/// Round trip, **secret half**: after the same `PUT`, `GET` returns **no key at all** for any
/// field the schema flags `secret: true`.
///
/// All seven declared kinds have at least one; contreforts-config-api#42's "6 assertions" is
/// wrong. No value, no mask, no placeholder: D8's argument is "cannot leak what it never sends",
/// and a masked value is still a key whose presence discloses that the field is set and whose
/// content one careless change turns back into the real thing.
#[tokio::test]
async fn no_declared_secret_is_ever_served_back_for_any_of_the_seven_kinds() {
    let h = common::harness();
    seed_company(&h.router, SLUG).await;

    for (kind, _) in DOCUMENTS {
        let schema = form_for(&h.router, kind).await;
        let fields = flat_fields(&schema);
        let secrets = secrets_of(kind);
        assert!(
            !secrets.is_empty(),
            "'{kind}': common::DECLARED_SECRET_FIELDS lists no secret field, which would make \
             this whole assertion vacuous for this kind"
        );

        put_document(&h.router, kind).await;
        let values = get_values(&h.router, kind).await;

        for path in &secrets {
            let field = fields
                .get(path)
                .unwrap_or_else(|| panic!("'{kind}': schema has no field '{path}'"));
            assert_eq!(
                field["secret"],
                Value::Bool(true),
                "'{kind}': sh:path '{path}' must be served with secret: true -- the elision below \
                 keys on that flag, so a field served with a non-secret control is a field \
                 served in the clear"
            );
            assert!(
                !values.contains_key(path),
                "'{kind}': GET {} served a key for the secret field '{path}' (value {:?}). D8: \
                 the API never serves a secret's value -- the generated form renders an empty box \
                 meaning 'unchanged'",
                value_url(kind),
                values.get(path)
            );
        }
    }
}

// ── W6's read-merge, seen from the route ──────────────────────────────────────

/// A second `PUT` that omits a secret's key leaves the stored value untouched.
///
/// This is the assertion that proves W6's read-merge is wired through rather than re-implemented
/// or papered over. Without it, "absent" reaches `write_connector` as `None`, which drops `None`s
/// and clears the connector -- so the very first save of a form that (by D8) never received the
/// secret destroys it.
///
/// Read back through the **typed** `/companies/{slug}/connectors` route, which still serves
/// values in the clear and must keep doing so (visio's retained form prefills from it,
/// contreforts/contreforts-workspace#92). forgejo's typed getter marks `token` required, so a
/// destroyed token makes the connector vanish from that list entirely -- both outcomes are
/// covered below and both name `token`.
#[tokio::test]
async fn omitting_a_secret_on_a_second_put_leaves_the_stored_value_untouched() {
    let h = common::harness();
    seed_company(&h.router, SLUG).await;

    const SECRET: &str = "forgejo-token-value";

    put_document(&h.router, "forgejo").await;

    // The second save: exactly what a generated form posts back after the user edited the URL
    // and left the (empty, meaning "unchanged") token box alone.
    let (status, body) = request(
        &h.router,
        Method::PUT,
        &value_url("forgejo"),
        Some(json!({
            "values": { "label": LABEL, "instanceUrl": "https://git2.example.com" }
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the second PUT (token key absent = 'unchanged') must succeed; got {status} with body \
         {body}"
    );

    let (status, connectors) = request(
        &h.router,
        Method::GET,
        &format!("/api/v1/companies/{SLUG}/connectors"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "listing typed connectors");

    let forgejo = connectors
        .as_array()
        .unwrap_or(&vec![])
        .iter()
        .find(|c| c["type"] == "forgejo" && c["label"] == LABEL)
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "the forgejo connector disappeared from /companies/{SLUG}/connectors after a PUT \
                 that omitted 'token'. Its typed getter marks 'token' required, so this is what a \
                 DESTROYED secret looks like: the absent key was forwarded as None instead of \
                 being read-merged, write_connector dropped it, and the stored value is gone. \
                 Served: {connectors}"
            )
        });

    assert_eq!(
        forgejo["token"], SECRET,
        "the stored secret 'token' was changed by a PUT that never mentioned it -- expected it \
         carried forward as '{SECRET}', found {:?}. An absent key means 'unchanged'; forwarding \
         it as None destroys the stored value",
        forgejo["token"]
    );
    assert_eq!(
        forgejo["url"], "https://git2.example.com",
        "the non-secret field the second PUT *did* carry must have been written -- otherwise this \
         test proves nothing about the merge, only that the second PUT did nothing at all"
    );
}

/// The same merge, on the secret that **no applicable shape requires** -- where losing it is
/// silent.
///
/// This is the case that matters, and it is a distinct test rather than another loop iteration
/// because the two fail for entirely different reasons. forgejo's `token` carries
/// `sh:minCount 1`, so destroying it is caught by SHACL at the *write*: the second PUT comes back
/// 400 and the test above fails on its own `must succeed` assertion, never reaching the
/// comparison. o365's `refreshToken` is `sh:minCount 0` in the `delegated` alternative and hidden
/// in the other, so destroying it **validates cleanly, succeeds, and returns 200** -- W6's own
/// documentation lists it first among the fields that "validate cleanly and are destroyed". Here
/// nothing upstream fires, and the assertion below is the only thing standing between a
/// forwarded-as-`None` absent key and a silently deleted stored credential.
#[tokio::test]
async fn omitting_a_secret_that_no_applicable_shape_requires_still_leaves_it_untouched() {
    let h = common::harness();
    seed_company(&h.router, SLUG).await;

    const REFRESH: &str = "o365-refresh-token-value";
    let url = format!("/api/v1/companies/{SLUG}/connector-values/o365/{LABEL}");

    let (status, body) = request(
        &h.router,
        Method::PUT,
        &url,
        Some(json!({
            "values": {
                "label": LABEL,
                "authMode": "delegated",
                "token": "o365-access-token-value",
                "refreshToken": REFRESH
            }
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the first PUT (delegated, with a refresh token) must succeed; got {status} with body \
         {body}"
    );

    // Second save with `refreshToken` absent. Nothing declared makes this invalid.
    let (status, body) = request(
        &h.router,
        Method::PUT,
        &url,
        Some(json!({
            "values": {
                "label": LABEL,
                "authMode": "delegated",
                "token": "o365-access-token-value"
            }
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the second PUT (refreshToken absent = 'unchanged') must succeed -- refreshToken is \
         sh:minCount 0, so no shape objects to its absence; got {status} with body {body}"
    );

    let (status, connectors) = request(
        &h.router,
        Method::GET,
        &format!("/api/v1/companies/{SLUG}/connectors"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "listing typed connectors");
    let o365 = connectors
        .as_array()
        .unwrap_or(&vec![])
        .iter()
        .find(|c| c["type"] == "o365" && c["label"] == LABEL)
        .cloned()
        .unwrap_or_else(|| panic!("the o365 connector is missing entirely: {connectors}"));

    assert_eq!(
        o365["auth"]["refresh_token"], REFRESH,
        "the stored secret 'refreshToken' was destroyed by a PUT that never mentioned it -- \
         expected it carried forward as '{REFRESH}', found {:?}. Nothing rejected the write: \
         refreshToken is optional in every applicable shape, so an absent key forwarded as None \
         reaches write_connector, which drops Nones, and the credential is gone with a 200 in \
         the client's hand. This assertion is the only guard on that path",
        o365["auth"]["refresh_token"]
    );
}

// ── refusals ──────────────────────────────────────────────────────────────────

/// A `PUT` whose body sets `label` to something other than the URL's label segment is a 4xx
/// naming **both**, surfaced by the route rather than collapsing into a 500.
///
/// W6 rejects it because the IRI segment and the declared `label` field must stay equal: writing
/// subject `.../main` carrying `label "renamed"` strands the stored secret at an IRI that
/// `remove_connector` (which addresses by segment) cannot delete and `get_forgejo_connector`
/// (which reads the field) cannot find.
#[tokio::test]
async fn a_label_rename_through_the_value_route_is_a_4xx_naming_both_labels() {
    let h = common::harness();
    seed_company(&h.router, SLUG).await;
    put_document(&h.router, "forgejo").await;

    let (status, body) = request(
        &h.router,
        Method::PUT,
        &value_url("forgejo"),
        Some(json!({
            "values": {
                "label": "renamed",
                "instanceUrl": "https://git.example.com",
                "token": "forgejo-token-value"
            }
        })),
    )
    .await;

    assert!(
        status.is_client_error(),
        "a PUT whose body renames the connector must be a 4xx (the client asked for something \
         unsupported), not {status} -- a 500 here means the route let W6's refusal fall through \
         as an internal error. Body: {body}"
    );
    let text = body.to_string();
    for label in [LABEL, "renamed"] {
        assert!(
            text.contains(label),
            "the rejection must name both the URL's label segment ('{LABEL}') and the one the \
             body asked for ('renamed'); '{label}' is missing from: {body}"
        );
    }
}

/// A connector kind with no declaration in force is a named refusal, not an empty document.
///
/// `visio` is the live case: a real kind, a retained hand-written form
/// (contreforts/contreforts-workspace#92), and no declared vocabulary at all. A generic route
/// that accepted it would have no field vocabulary to key on and would store whatever it was
/// given under `core:` -- the mixed-namespace state `ConnectorNamespace::field_iri` already
/// refuses per field (contreforts-kg#21).
#[tokio::test]
async fn an_undeclared_kind_is_a_named_refusal_not_an_empty_value_document() {
    let h = common::harness();
    seed_company(&h.router, SLUG).await;

    // `visio` was in this list until contreforts/contreforts-workspace#92 gave it a
    // declaration.ttl -- it is now declared, validated and served like every other connector,
    // so it belongs in the *positive* cases above, not here. The three that remain are the
    // three `contreforts_product::UNDECLARED_CONNECTOR_KINDS` still names, each with its own
    // hand-written typed screen in the webui.
    for kind in ["matrix", "smtp", "vector_store"] {
        let (status, body) = request(
            &h.router,
            Method::GET,
            &format!("/api/v1/companies/{SLUG}/connector-values/{kind}/{LABEL}"),
            None,
        )
        .await;
        assert!(
            status.is_client_error(),
            "GET the value document for the undeclared kind '{kind}' must be a 4xx naming it, \
             got {status} with body {body}"
        );
        assert!(
            body.to_string().contains(kind),
            "the refusal for '{kind}' must name the kind, got: {body}"
        );
    }
}

/// The *writing* verbs refuse an undeclared kind too, at this route's own vocabulary check,
/// before anything reaches the store.
///
/// Added by a3 (W7 review). The `GET`-only test above is satisfied by any 4xx naming the kind,
/// and a route that accepted `visio`'s vocabulary would still answer `404 connector 'visio' is
/// not configured` on a read -- so it passes for the wrong reason, which a mutation making
/// `form_schema_for` ignore its `kind` argument demonstrated. `PUT` is the verb where that
/// matters: with no declared field vocabulary there is nothing to key the write on, and the
/// fallback is storing whatever arrived under `core:` -- the mixed-namespace state
/// `ConnectorNamespace::field_iri` refuses per field (contreforts-kg#21). `DELETE` is included
/// because `remove_connector` is a silent no-op for a kind it does not find, so without this
/// route's own check it would answer `204` for a kind it can never have stored -- and `DELETE`
/// is therefore the half of this test that only `declared_schema` can satisfy. W6 refuses the
/// `PUT` one layer down with the *same* wording (`contreforts-config/src/config_graph.rs:1360`),
/// so the `PUT` half deliberately does **not** claim to tell the two layers apart; what it pins
/// is that the write is refused with a named reason and stores nothing.
#[tokio::test]
async fn writing_or_deleting_an_undeclared_kind_is_refused_by_this_routes_own_vocabulary_check() {
    let h = common::harness();
    seed_company(&h.router, SLUG).await;

    // `visio` was in this list until contreforts/contreforts-workspace#92 gave it a
    // declaration.ttl -- it is now declared, validated and served like every other connector,
    // so it belongs in the *positive* cases above, not here. The three that remain are the
    // three `contreforts_product::UNDECLARED_CONNECTOR_KINDS` still names, each with its own
    // hand-written typed screen in the webui.
    for kind in ["matrix", "smtp", "vector_store"] {
        let url = format!("/api/v1/companies/{SLUG}/connector-values/{kind}/{LABEL}");

        for (method, body) in [
            (
                Method::PUT,
                Some(json!({ "values": { "label": LABEL, "token": "should-never-be-stored" } })),
            ),
            (Method::DELETE, None),
        ] {
            let (status, response) = request(&h.router, method.clone(), &url, body).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "{method} {url} must be refused with 400 -- '{kind}' declares no field \
                 vocabulary, so there is nothing for a generic route to key on and the only \
                 fallback is storing under core:. Got {status} with body {response}"
            );
            let text = response.to_string();
            assert!(
                text.contains(kind),
                "the refusal for {method} {url} must name the kind, got: {response}"
            );
            assert!(
                text.contains("no declaration in force"),
                "the refusal for {method} {url} must say *why* -- 'no declaration in force' -- \
                 rather than surfacing as some generic client error a caller cannot act on. \
                 (This route and W6 word it identically, so this does not distinguish which \
                 layer refused; the DELETE case above is the one only this route can answer.) \
                 Got: {response}"
            );
        }
    }

    // Nothing was stored by any of the refused PUTs.
    let (status, connectors) = request(
        &h.router,
        Method::GET,
        &format!("/api/v1/companies/{SLUG}/connectors"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "listing typed connectors");
    assert_eq!(
        connectors.as_array().map(Vec::len),
        Some(0),
        "a refused PUT must not have stored anything, but the company now has connectors: \
         {connectors}"
    );
}

// ── delete ────────────────────────────────────────────────────────────────────

/// `DELETE` removes the instance, and the following `GET` is a `404`.
///
/// A `200` with an empty `values` map would be indistinguishable from a connector that exists
/// and has had every field cleared -- and W6's reader deliberately answers `Ok(None)` for the
/// first and `Ok(Some(map))` for the second, so the distinction is available and must survive.
#[tokio::test]
async fn delete_removes_the_instance_and_the_following_get_is_404() {
    let h = common::harness();
    seed_company(&h.router, SLUG).await;

    put_document(&h.router, "forgejo").await;
    let before = get_values(&h.router, "forgejo").await;
    assert!(
        before.contains_key("instanceUrl"),
        "precondition: the connector must be readable before it is deleted; got {before:?}"
    );

    let (status, body) = request(&h.router, Method::DELETE, &value_url("forgejo"), None).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "DELETE {} must be 204; got {status} with body {body}",
        value_url("forgejo")
    );

    let (status, body) = request(&h.router, Method::GET, &value_url("forgejo"), None).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "GET {} after a DELETE must be 404; got {status} with body {body}. A 200 with an empty \
         'values' map is indistinguishable from a connector whose every field was cleared",
        value_url("forgejo")
    );
}

// ── the graph version, on this surface too ────────────────────────────────────

/// The value document carries the same `graph_version` the forms surface stamps on its `ETag`.
///
/// A client holds one schema and one document at a time; if the two could disagree about which
/// graph they came from, the version would be useless for detecting that the schema moved under
/// an open tab, which is the only reason it exists (W8's failure table).
#[tokio::test]
async fn the_value_document_carries_the_same_graph_version_as_the_forms_surface() {
    let h = common::harness();
    seed_company(&h.router, SLUG).await;
    put_document(&h.router, "forgejo").await;

    let (_, headers, _) =
        request_with_headers(&h.router, Method::GET, "/api/v1/product-graph/forms", None).await;
    let etag = headers
        .get(axum::http::header::ETAG)
        .expect("the forms surface must stamp an ETag")
        .to_str()
        .expect("ETag is ASCII")
        .trim_start_matches("W/")
        .trim_matches('"')
        .to_string();

    let (status, body) = request(&h.router, Method::GET, &value_url("forgejo"), None).await;
    assert_eq!(status, StatusCode::OK, "reading the value document");
    assert_eq!(
        body["graph_version"].as_str(),
        Some(etag.as_str()),
        "the value document's 'graph_version' must equal the forms surface's ETag ('{etag}'); \
         got {:?} in {body}",
        body["graph_version"]
    );
}
