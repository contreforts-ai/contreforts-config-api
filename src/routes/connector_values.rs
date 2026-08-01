//! Connector configuration in the **declared vocabulary** -- phase F item W7
//! (contreforts/contreforts-config-api#42, tracked at contreforts/contreforts-workspace#60).
//!
//! ```text
//! GET|PUT|DELETE /api/v1/companies/{slug}/connector-values/{kind}
//! GET|PUT|DELETE /api/v1/companies/{slug}/connector-values/{kind}/{label}
//! ```
//!
//! Keyed by declared `sh:path` **local name** (`instanceUrl`, `apiSecret`, `authMode`, ...) --
//! the same identity [`crate::routes::product_graph`]'s two surfaces serve and the same keying
//! W6's [`contreforts_config::ConfigGraph::get_declared_connector`] /
//! [`contreforts_config::ConfigGraph::set_declared_connector`] take. There is **no per-kind arm
//! anywhere in this module**: that is the property that lets the generated config UI add a
//! connector kind without a line of Rust here.
//!
//! ## Why this exists beside `routes/connectors.rs` rather than replacing it
//!
//! The generic CRUD at `/companies/{slug}/connectors` speaks the *typed*
//! [`contreforts_config::ConnectorConfig`] enum. Both routes stay, over the same stored triples,
//! deliberately: the typed one serves the four kinds that declare nothing (`matrix`, `smtp`,
//! `vector_store`, `visio`) plus visio's retained hand-written webui form
//! (contreforts/contreforts-workspace#92); this one serves the seven generated forms.
//!
//! ## D8, and why this is the first read surface in the tree that binds it
//!
//! `grep -ni 'elid\|redact\|secret'` over `src/service.rs`, `src/routes/connectors.rs` and
//! `src/dto.rs` returns nothing, and `tests/connectors.rs` round-trips `api_secret` and
//! `client_secret` in the clear through the typed route. So the elision below is **new
//! behaviour**, not a restatement of what the crate already did
//! (contreforts/contreforts-workspace#19 D8: *"The API never serves its value. The generated
//! form renders an empty box meaning 'unchanged', and submitting it empty is a no-op, not a
//! clear."*).
//!
//! Three consequences, in the order they bite:
//!
//! 1. **`GET` omits every field the digested schema flags `secret: true`** -- no value, no mask,
//!    no placeholder. Omission rather than a `{"set": true}` sentinel is the strictly weaker
//!    claim, and D8's own "cannot leak what it never sends" argument covers it; the sentinel
//!    remains addable later without touching the non-leak property
//!    (contreforts-config-api#42 "Unsettled 1", flagged to the maintainer).
//! 2. **A `PUT` body that omits a key means "unchanged"**, and that is W6's read-merge doing the
//!    work, not this module's. By (1) an elided secret's key is *absent from every form
//!    round-trip*, so forwarding "absent" through as `None` would reach `write_connector`, which
//!    drops `None`s -- destroying the stored credential on the first save. The JSON `null` that
//!    *is* a clear stays distinguishable because [`ValueDocumentRequest::values`] is
//!    `Option<String>`-valued: absent key and `null` are different states of the map, not the
//!    same one.
//! 3. **`/companies/{slug}/connectors` is not given elision here.** visio's retained form
//!    prefills its two secrets from it and its save builder sends whatever is in the box, so
//!    eliding there would blank both and make visio unsaveable -- the exact regression
//!    contreforts/contreforts-workspace#92 exists to prevent. Tightening D8 on the legacy route
//!    is a separate, later decision.
//!
//! ## What each verb answers
//!
//! | | |
//! |---|---|
//! | `GET`, connector configured | `200`, `{kind, label, values, graph_version}`, secrets omitted |
//! | `GET`, connector not configured | `404` naming the kind (and label) -- **not** `200` with an empty `values` |
//! | `GET|PUT|DELETE`, kind declares nothing | `400` naming the kind |
//! | `PUT`, valid patch | `200`, the stored document read back, secrets omitted |
//! | `PUT`, patch renames the connector | `400` naming both labels (W6's refusal, surfaced not swallowed) |
//! | `DELETE` | `204`, matching `routes/connectors.rs::remove` |
//!
//! The `404`/empty-`200` distinction is available because W6's reader answers `Ok(None)` for an
//! unconfigured connector and `Ok(Some(map))` for a configured one whose every field was
//! cleared, and it must survive this layer: the two are different things to a form.

use std::collections::BTreeMap;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use contreforts_declaration::FormSchema;

use crate::error::ApiError;
use crate::routes::product_graph::{cached_graph_version, form_schema_for};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/companies/{slug}/connector-values/{kind}",
            get(get_singleton)
                .put(put_singleton)
                .delete(delete_singleton),
        )
        .route(
            "/companies/{slug}/connector-values/{kind}/{label}",
            get(get_labelled).put(put_labelled).delete(delete_labelled),
        )
}

// ── wire types ───────────────────────────────────────────────────────────────

/// The `PUT` body.
///
/// `Option<String>` values, not `String`: the three request states a form actually produces are
/// *key absent* ("I am not talking about this field" -- every elided secret, on every save),
/// *`null`* ("the user emptied the box and saved") and *a value*. A `BTreeMap<String, String>`
/// cannot express the second, and collapsing the first into it is how the stored secret gets
/// deleted. W6's `set_declared_connector` takes exactly this map.
#[derive(Debug, Deserialize)]
struct ValueDocumentRequest {
    values: BTreeMap<String, Value>,
}

/// The `GET`/`PUT` response.
#[derive(Debug, Serialize)]
struct ValueDocument {
    kind: String,
    /// `None` for the two singleton kinds (`erpnext`, `pennylane`), which are addressed without
    /// a label segment and declare no `label` field either.
    label: Option<String>,
    /// Stored values by declared local name, **minus every secret**. An absent key means "no
    /// stored triple" for a non-secret field and says nothing at all for a secret one.
    values: BTreeMap<String, String>,
    /// The same fingerprint `/product-graph/forms` stamps on its `ETag`. A client holds one
    /// schema and one document at a time; if the two could disagree about which graph they came
    /// from, the version would not tell it what it exists to tell it.
    graph_version: String,
}

// ── handlers ─────────────────────────────────────────────────────────────────

async fn get_singleton(
    State(state): State<AppState>,
    Path((slug, kind)): Path<(String, String)>,
) -> Result<Json<ValueDocument>, ApiError> {
    read(&state, slug, kind, None).await
}

async fn get_labelled(
    State(state): State<AppState>,
    Path((slug, kind, label)): Path<(String, String, String)>,
) -> Result<Json<ValueDocument>, ApiError> {
    read(&state, slug, kind, Some(label)).await
}

async fn put_singleton(
    State(state): State<AppState>,
    Path((slug, kind)): Path<(String, String)>,
    Json(body): Json<ValueDocumentRequest>,
) -> Result<Json<ValueDocument>, ApiError> {
    write(&state, slug, kind, None, body).await
}

async fn put_labelled(
    State(state): State<AppState>,
    Path((slug, kind, label)): Path<(String, String, String)>,
    Json(body): Json<ValueDocumentRequest>,
) -> Result<Json<ValueDocument>, ApiError> {
    write(&state, slug, kind, Some(label), body).await
}

async fn delete_singleton(
    State(state): State<AppState>,
    Path((slug, kind)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    remove(&state, slug, kind, None).await
}

async fn delete_labelled(
    State(state): State<AppState>,
    Path((slug, kind, label)): Path<(String, String, String)>,
) -> Result<StatusCode, ApiError> {
    remove(&state, slug, kind, Some(label)).await
}

// ── the three operations, once each ──────────────────────────────────────────

async fn read(
    state: &AppState,
    slug: String,
    kind: String,
    label: Option<String>,
) -> Result<Json<ValueDocument>, ApiError> {
    let schema = declared_schema(&kind)?;
    let stored = state
        .service
        .get_declared_connector(slug.clone(), kind.clone(), label.clone())
        .await?
        .ok_or_else(|| not_configured(&slug, &kind, label.as_deref()))?;
    Ok(Json(document(schema, kind, label, stored)))
}

async fn write(
    state: &AppState,
    slug: String,
    kind: String,
    label: Option<String>,
    body: ValueDocumentRequest,
) -> Result<Json<ValueDocument>, ApiError> {
    let schema = declared_schema(&kind)?;
    let patch = patch_from(&kind, body.values)?;

    state
        .service
        .set_declared_connector(
            slug.clone(),
            kind.clone(),
            label.clone(),
            patch,
            // W4's rules, passed through rather than re-derived: W6 uses them to drop the fields
            // the selected alternative hides, so that "absent key = unchanged" and "switching
            // caldav from basic to bearer leaves no username/password stored" stop contradicting
            // each other. An empty slice is correct for the five kinds that declare no sh:xone.
            schema.variants.clone(),
        )
        .await?;

    // Read back rather than echo: what a client should hold after a save is what is *stored*,
    // after W6's merge and variant reconciliation -- which is not the patch it sent, and (by D8)
    // never includes the secret it just wrote.
    let stored = state
        .service
        .get_declared_connector(slug.clone(), kind.clone(), label.clone())
        .await?
        .ok_or_else(|| {
            ApiError::Internal(format!(
                "the connector '{kind}' was written for company '{slug}' but reads back as \
                 unconfigured"
            ))
        })?;
    Ok(Json(document(schema, kind, label, stored)))
}

async fn remove(
    state: &AppState,
    slug: String,
    kind: String,
    label: Option<String>,
) -> Result<StatusCode, ApiError> {
    declared_schema(&kind)?;
    state.service.remove_connector(slug, kind, label).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ── helpers ──────────────────────────────────────────────────────────────────

/// This kind's digested schema, or a `400` naming it.
///
/// The refusal is deliberate and shared by all three verbs. A kind with no declaration in force
/// has no field vocabulary for a generic route to key on, so accepting one would mean storing
/// whatever it was handed under `core:` -- the mixed-namespace state
/// `ConnectorNamespace::field_iri` already refuses per field (contreforts-kg#21). W6 refuses it
/// too, one layer down and with the same reasoning; doing it here as well is what makes `DELETE`
/// (which goes through the typed `remove_connector`, a silent no-op for a kind it does not find
/// configured) refuse rather than answer `204` for `visio`.
///
/// `400`, not `404`: [`form_schema_for`] is the same lookup `/product-graph/forms/{kind}`
/// answers `404` for, but here the missing thing is not the resource being addressed -- the
/// company and the connector may both exist perfectly well. What is wrong is that the client
/// used a vocabulary this route does not have for that kind.
fn declared_schema(kind: &str) -> Result<&'static FormSchema, ApiError> {
    form_schema_for(kind).map_err(|_| {
        ApiError::BadRequest(format!(
            "connector kind '{kind}' has no declaration in force -- this route speaks only the \
             declared field vocabulary, and core: is not a fallback (contreforts-kg#21). Kinds \
             with a hand-written screen instead of a declared form are served by \
             /api/v1/companies/{{slug}}/connectors"
        ))
    })
}

fn not_configured(slug: &str, kind: &str, label: Option<&str>) -> ApiError {
    match label {
        Some(label) => ApiError::NotFound(format!(
            "connector '{kind}' with label '{label}' is not configured for company '{slug}'"
        )),
        None => ApiError::NotFound(format!(
            "connector '{kind}' is not configured for company '{slug}'"
        )),
    }
}

/// Turn the request's JSON values into W6's patch map.
///
/// `null` becomes `None` (clear); a string becomes `Some`. Numbers and booleans are accepted and
/// stringified -- a form posting `8081` for a declared `xsd:integer` field is not a client error,
/// and W6 types the literal from the declaration, not from the JSON. An array or an object is
/// refused **naming the key**: every declared field tree-wide is scalar, so a structured value is
/// a client mistake, and silently stringifying it would store `[object Object]`-shaped garbage
/// that reads back as a plausible value.
fn patch_from(
    kind: &str,
    values: BTreeMap<String, Value>,
) -> Result<BTreeMap<String, Option<String>>, ApiError> {
    values
        .into_iter()
        .map(|(key, value)| {
            let converted = match value {
                Value::Null => None,
                Value::String(s) => Some(s),
                Value::Bool(b) => Some(b.to_string()),
                Value::Number(n) => Some(n.to_string()),
                other => {
                    return Err(ApiError::BadRequest(format!(
                        "connector '{kind}': field '{key}' was sent as {other}, but every \
                         declared field holds a single scalar value -- send a string, a number, \
                         a boolean, or null to clear it"
                    )));
                }
            };
            Ok((key, converted))
        })
        .collect()
}

/// Assemble the response, eliding every secret.
///
/// The elision keys on the digested schema's own `secret` flag rather than on a list kept here:
/// one source, the same one the generated form renders a write-only box from, so a field cannot
/// be a password box in the UI and a plain value on the wire.
fn document(
    schema: &FormSchema,
    kind: String,
    label: Option<String>,
    mut stored: BTreeMap<String, String>,
) -> ValueDocument {
    for field in schema.groups.iter().flat_map(|group| group.fields.iter()) {
        if field.secret {
            stored.remove(&field.id);
        }
    }
    ValueDocument {
        kind,
        label,
        values: stored,
        graph_version: cached_graph_version().to_string(),
    }
}
