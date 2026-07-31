//! Serves `contreforts-product`'s compiled-in [`contreforts_product::PRODUCT_GRAPH_TTL`] as
//! JSON shape metadata (contreforts-config-api#27, phase F: "nothing today tells a client what
//! fields a connector kind declares, what shape they take, or how to render them.").
//!
//! This is a **shapes-only** read surface: it never touches `ConfigGraph` or any stored
//! connector instance, so there is no instance value here to leak in the first place (D8's
//! secret rule is normally "never read a secret value back"; here there is no value at all --
//! only that a field is `secret: true`, so a form generator renders it write-only).
//!
//! `find_connector_shape` in `contreforts-core`'s declaration model used to `.find()` the
//! *first* `sh:NodeShape` with `sh:targetClass` in a graph, silently discarding the rest of a
//! multi-connector graph (contreforts/contreforts-config-api#27 item 3) -- fixed there
//! (`contreforts-core#<the fix's own PR>`) by adding [`contreforts_declaration::declarations`],
//! which walks every qualifying shape and returns one properly-scoped [`Declaration`] per
//! connector kind. That is what this route is built on, not
//! [`contreforts_declaration::validate`] (which still aggregates everything into one
//! `Declaration` -- exactly wrong for a route that must tell kinds apart).
//!
//! ## Route contract
//!
//! - `GET /api/v1/product-graph/connectors` -> `200`, a JSON array with one object per
//!   contributing connector kind.
//! - `GET /api/v1/product-graph/connectors/{kind}` -> `200`, the same single object; `404`
//!   naming `kind` when the product graph does not declare it.
//!
//! Each connector object: `{ "kind", "category", "ui_shape", "properties": [...],
//! "variants": [...] }`. Each property object carries every field
//! [`contreforts_declaration::PropertyShape`] does: `path` (the `sh:path` LOCAL name, not the
//! full IRI -- an HTTP client has no use for this crate's own ontology IRIs), `name`,
//! `description`, `datatype`, `min_count`, `max_count`, `secret`, `ui_shape`, `group`, `order`,
//! `default_value`, `config_field`, plus the three constraint kinds
//! contreforts-config-api#27 item 1 found silently dropped by the pre-fix typed model: `in`
//! (`sh:in`'s values), `pattern` (`sh:pattern`), `min_inclusive`/`max_inclusive` (as typed JSON
//! numbers, not strings -- `PropertyShape` itself keeps these as the literal's own lexical form,
//! since it does not know the property's numeric type; this route does the one parse a JSON
//! response needs). `variants` is non-empty only for a `discriminated-union` connector (caldav,
//! o365 today): one object per `sh:xone` alternative, `{ "discriminant_value", "properties" }`,
//! that alternative's OWN field set -- not the flat list above.

use std::sync::OnceLock;

use axum::{Json, Router, extract::Path, routing::get};
use serde_json::{Value, json};

use contreforts_declaration::{Declaration, DeclarationVariant, PropertyShape};

use crate::error::ApiError;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/product-graph/connectors", get(list))
        .route("/product-graph/connectors/{kind}", get(get_one))
}

async fn list() -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(all_connectors()?.clone()))
}

async fn get_one(Path(kind): Path<String>) -> Result<Json<Value>, ApiError> {
    all_connectors()?
        .iter()
        .find(|connector| connector["kind"] == kind)
        .cloned()
        .ok_or_else(|| {
            ApiError::NotFound(format!(
                "connector kind '{kind}' -- the compiled-in product graph declares no such kind"
            ))
        })
        .map(Json)
}

/// Built once from the compiled-in [`contreforts_product::PRODUCT_GRAPH_TTL`] and cached for
/// the process's lifetime -- the shapes graph is baked in at compile time and never changes at
/// runtime, so there is nothing to invalidate. Mirrors `validator.rs`'s own
/// `build_connector_validator` idiom (built once, held, never rebuilt per request) for the same
/// underlying graph.
fn all_connectors() -> Result<&'static Vec<Value>, ApiError> {
    static CACHE: OnceLock<Vec<Value>> = OnceLock::new();
    if let Some(cached) = CACHE.get() {
        return Ok(cached);
    }
    let declarations = contreforts_declaration::declarations(
        contreforts_product::PRODUCT_GRAPH_TTL,
    )
    .map_err(|violations| {
        ApiError::Internal(format!(
            "compiled-in product graph failed declaration validation while building \
                     the product-graph route -- this indicates a bug in contreforts-product's \
                     assemble() (each connector's own declaration.ttl is already validated \
                     individually there before being unioned in) or in \
                     contreforts-declaration's own lints. NOTE: build_connector_validator() \
                     does NOT already guarantee this -- it builds contreforts-kg's SHACL-only \
                     ConnectorValidator, which never runs contreforts-declaration's D2/D15/ \
                     entityKind lints (contreforts-core#26), so the two validators can diverge \
                     and this can fail even when startup did not: {violations}"
        ))
    })?;
    let rendered: Vec<Value> = declarations.iter().map(connector_json).collect();
    Ok(CACHE.get_or_init(|| rendered))
}

fn connector_json(declaration: &Declaration) -> Value {
    let kind = kind_of_target_class(&declaration.target_class)
        .unwrap_or_else(|| declaration.target_class.clone());
    json!({
        "kind": kind,
        "category": declaration.category,
        "ui_shape": declaration.ui_shape,
        "properties": declaration.properties.iter().map(property_json).collect::<Vec<_>>(),
        "variants": declaration.variants.iter().map(variant_json).collect::<Vec<_>>(),
    })
}

fn variant_json(variant: &DeclarationVariant) -> Value {
    json!({
        "discriminant_value": variant.discriminant_value,
        "properties": variant.properties.iter().map(property_json).collect::<Vec<_>>(),
    })
}

fn property_json(property: &PropertyShape) -> Value {
    json!({
        "path": local_name(&property.path),
        "name": property.name,
        "description": property.description,
        "datatype": property.datatype,
        "min_count": property.min_count,
        "max_count": property.max_count,
        "secret": property.secret,
        "ui_shape": property.ui_shape,
        "group": property.group,
        "order": property.order,
        "default_value": property.default_value,
        "config_field": property.config_field,
        "in": property.in_values,
        "pattern": property.pattern,
        "min_inclusive": numeric_or_null(&property.min_inclusive),
        "max_inclusive": numeric_or_null(&property.max_inclusive),
    })
}

/// `sh:path`'s local name -- the fragment after the last `#` or `/`. An HTTP client has no use
/// for this crate's own ontology IRIs; matches `contreforts_product`'s own (private)
/// `local_name` helper in shape, not by sharing code across the crate boundary.
fn local_name(iri: &str) -> String {
    iri.rsplit(['#', '/'])
        .next()
        .filter(|segment| !segment.is_empty())
        .unwrap_or(iri)
        .to_string()
}

/// The connector kind implied by a `sh:targetClass` IRI's own namespace segment (e.g.
/// `".../ontologies/forgejo#ForgejoConnector"` -> `"forgejo"`) -- D2 requires every real
/// declaration.ttl to mint its terms in its own connector's namespace this way, so this is a
/// real derivation from the declared IRI, not a hand-maintained kind table. It lines up with
/// the `kind` string `contreforts_product::ContributorInfo` and `contreforts_config`'s own
/// `connector_type()` already use for the same seven connectors.
fn kind_of_target_class(target_class: &str) -> Option<String> {
    // `split_once`, not `split('#').next()`: the latter returns `Some` even when `target_class`
    // has no `#` at all (splitting on an absent delimiter still yields the whole string as its
    // one "part"), silently treating a fragment-less IRI as its own namespace instead of
    // reporting "no kind derivable here".
    let (namespace, _fragment) = target_class.split_once('#')?;
    namespace
        .rsplit('/')
        .find(|segment| !segment.is_empty())
        .map(str::to_string)
}

/// `PropertyShape::min_inclusive`/`max_inclusive` keep a numeric constraint's raw lexical form
/// (e.g. `"65535"`) rather than a parsed number, so this route does the one parse: prefer an
/// integer (every real bound this route serves today -- stalwart's ports and timeout -- is one)
/// and fall back to a float for anything that is not, rather than lossily coercing every bound
/// through `f64` and risking `1` round-tripping as `1.0` (`serde_json::Number`'s `PartialEq`
/// does not consider those equal).
fn numeric_or_null(raw: &Option<String>) -> Value {
    match raw {
        None => Value::Null,
        Some(s) => s
            .parse::<i64>()
            .map(Value::from)
            .or_else(|_| s.parse::<f64>().map(Value::from))
            .unwrap_or(Value::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_name_takes_the_fragment() {
        assert_eq!(
            local_name("https://contreforts.ds-labs.org/ontologies/forgejo#instanceUrl"),
            "instanceUrl"
        );
        assert_eq!(local_name("https://example.org/no-fragment/token"), "token");
        assert_eq!(local_name("plain"), "plain");
    }

    #[test]
    fn kind_of_target_class_reads_the_namespace_segment() {
        assert_eq!(
            kind_of_target_class(
                "https://contreforts.ds-labs.org/ontologies/forgejo#ForgejoConnector"
            ),
            Some("forgejo".to_string())
        );
        assert_eq!(
            kind_of_target_class("https://contreforts.ds-labs.org/ontologies/o365#O365Connector"),
            Some("o365".to_string())
        );
        assert_eq!(kind_of_target_class("no-fragment-here"), None);
    }

    #[test]
    fn numeric_or_null_prefers_an_integer_over_a_float() {
        assert_eq!(numeric_or_null(&Some("65535".to_string())), json!(65535));
        assert_eq!(numeric_or_null(&Some("1".to_string())), json!(1));
        assert_eq!(numeric_or_null(&None), Value::Null);
    }
}
