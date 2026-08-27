//! Raw SPARQL access to the store.
//!
//! The typed routes cover the config graph's shape; this is the escape hatch for reading it as
//! RDF -- which is what the config-graph explorer in the web UI does.
//!
//! `update` is **not** unrestricted (contreforts-workspace#58 D7; see issue #58 comment 7996).
//! Before an update reaches the store, it is parsed with `spargebra::SparqlParser` -- the same
//! parser (same crate, same version; see this crate's `Cargo.toml`) `worker.rs`'s
//! `WriteCommand::SparqlUpdate` arm uses to execute it -- and every one of its
//! `GraphUpdateOperation` arms is inspected for the graph(s) it targets:
//!
//! | operation | what is checked |
//! |---|---|
//! | `InsertData` / `DeleteData` | each quad's explicit graph name |
//! | `DeleteInsert` | every quad pattern's graph name, in **both** the `delete` and `insert` templates |
//! | `Load` | the destination graph |
//! | `Clear` / `Drop` | the named graph, or rejected outright for `NAMED`/`ALL` (see below) |
//! | `Create` | the named graph |
//!
//! A target is refused if it is [`contreforts_config::PRODUCT_GRAPH`] (the reserved product
//! graph, reloaded from scratch at every startup and never writable at runtime) or if it falls
//! under a registered [`contreforts_config::KgInstanceConfig`]'s `iri_prefix` (a knowledge-graph
//! data instance's own graph -- this route is a configuration escape hatch, not a knowledge-graph
//! one). The instance list is read fresh, through a direct `contreforts-config` dependency, on
//! every call.
//!
//! **`CLEAR NAMED` / `CLEAR ALL` / `DROP NAMED` / `DROP ALL` are rejected outright**, whether or
//! not the reserved graph or any registered instance currently holds anything: none of these
//! forms names a specific graph in the update text at all, so there is no way to honour "clear
//! every graph except the protected ones" as a partial success -- the whole request is refused.
//!
//! **Known limitation: an unresolved (variable) graph target is rejected outright, not
//! evaluated.** `DELETE { GRAPH ?g { ... } } WHERE { ... }` binds `?g` only once the `WHERE`
//! clause runs; `spargebra` reports this as `GraphNamePattern::Variable`, with no static IRI to
//! compare against the reserved graph or any instance prefix. Rather than evaluate the update
//! first and inspect its bindings, this guard refuses any `DeleteInsert` whose `delete` or
//! `insert` template names a variable graph, unconditionally -- so a legitimate update that
//! happens to bind `?g` to an ordinary config-graph IRI is also refused, not just one that would
//! have landed in a protected graph. That is the trade-off this route makes for a target it
//! cannot check statically.
//!
//! What this guard does **not** cover, and still belongs at the reverse proxy: it says nothing
//! about *who* may call this route at all. Every operator with access to `/graph/sparql/update`
//! can still read and write anything in the ordinary config graph (`cfdata:graph/config`) and the
//! default graph -- a deployment that exposes this API beyond an operator audience should still
//! gate it there.

use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use spargebra::SparqlParser;
use spargebra::algebra::GraphTarget;
use spargebra::term::{GraphName, GraphNamePattern};
use spargebra::{GraphUpdateOperation, Update};

use contreforts_config::{ConfigGraph, ConfigStoreError, KgInstanceConfig};
use contreforts_declaration::ConnectorDeclarations;

use crate::dto::{SparqlQueryRequest, SparqlQueryResponse, SparqlUpdateRequest};
use crate::error::ApiError;
use crate::state::AppState;

/// This route's own path, exported so `auth.rs`'s `is_open` can exempt it by the same name this
/// module registers it under, rather than a second independent string literal that could drift
/// from this one with no compiler signal.
pub const SPARQL_QUERY_PATH: &str = "/graph/sparql/query";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(SPARQL_QUERY_PATH, post(query))
        .route("/graph/sparql/update", post(update))
}

async fn query(
    State(state): State<AppState>,
    Json(req): Json<SparqlQueryRequest>,
) -> Result<Json<SparqlQueryResponse>, ApiError> {
    let bindings = state.service.sparql_query(req.query).await?;
    Ok(Json(SparqlQueryResponse { bindings }))
}

async fn update(
    State(state): State<AppState>,
    Json(req): Json<SparqlUpdateRequest>,
) -> Result<StatusCode, ApiError> {
    // A syntax error here is not this guard's business: it is handled identically (down to the
    // wording) whether it is caught here or later, because it is the exact same `spargebra`
    // grammar that `worker.rs` parses with to execute -- so an update this guard cannot parse
    // simply falls through unchecked, and the existing `SparqlEvaluator::parse_update` call in
    // `worker.rs` reports the same syntax error it always has.
    if let Ok(parsed) = SparqlParser::new().parse_update(&req.update) {
        check_update_is_permitted(&parsed, &state).await?;
    }
    state.service.sparql_update(req.update).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Reject `update` if any operation it contains targets the reserved product graph, a registered
/// KG instance's graph, or an unresolvable graph target -- see this module's doc comment for the
/// full table of arms and the variable-graph limitation.
async fn check_update_is_permitted(update: &Update, state: &AppState) -> Result<(), ApiError> {
    let instances = list_kg_instances(state).await?;
    for operation in &update.operations {
        check_operation(operation, &instances)?;
    }
    Ok(())
}

/// Fetch every registered KG instance through this crate's own `ConfigStore` handle directly.
///
/// contreforts-workspace#58 D8 part 2b: this crate now holds a `contreforts_config::ConfigStore`
/// directly (no longer a `contreforts_kg::GraphStore` to bridge from), so the
/// `ConfigStore::from_arc` bridge this helper used before rewiring is no longer needed --
/// `ConfigService::read`'s closure already receives the real `ConfigStore` this route's writes
/// go through, which is exactly what
/// `list_kg_instances_sees_an_instance_registered_through_this_same_route`
/// (`tests/sparql_update_guard.rs`) pins.
async fn list_kg_instances(state: &AppState) -> Result<Vec<KgInstanceConfig>, ApiError> {
    state
        .service
        .read(|store| ConfigGraph::new(store, ConnectorDeclarations::none()).list_kg_instances())
        .await
}

fn check_operation(
    operation: &GraphUpdateOperation,
    instances: &[KgInstanceConfig],
) -> Result<(), ApiError> {
    match operation {
        GraphUpdateOperation::InsertData { data } => {
            for quad in data {
                check_graph_name(&quad.graph_name, instances)?;
            }
            Ok(())
        }
        GraphUpdateOperation::DeleteData { data } => {
            for quad in data {
                check_graph_name(&quad.graph_name, instances)?;
            }
            Ok(())
        }
        GraphUpdateOperation::DeleteInsert { delete, insert, .. } => {
            for quad in delete {
                check_graph_name_pattern(&quad.graph_name, instances)?;
            }
            for quad in insert {
                check_graph_name_pattern(&quad.graph_name, instances)?;
            }
            Ok(())
        }
        GraphUpdateOperation::Load { destination, .. } => check_graph_name(destination, instances),
        GraphUpdateOperation::Clear { graph, .. } | GraphUpdateOperation::Drop { graph, .. } => {
            check_graph_target(graph, instances)
        }
        GraphUpdateOperation::Create { graph, .. } => check_named_graph(graph.as_str(), instances),
    }
}

fn check_graph_name(name: &GraphName, instances: &[KgInstanceConfig]) -> Result<(), ApiError> {
    match name {
        GraphName::NamedNode(node) => check_named_graph(node.as_str(), instances),
        GraphName::DefaultGraph => Ok(()),
    }
}

fn check_graph_name_pattern(
    name: &GraphNamePattern,
    instances: &[KgInstanceConfig],
) -> Result<(), ApiError> {
    match name {
        GraphNamePattern::NamedNode(node) => check_named_graph(node.as_str(), instances),
        GraphNamePattern::DefaultGraph => Ok(()),
        // The hard case (this module's doc comment): unresolved until the WHERE clause
        // evaluates. Refused outright rather than evaluated-then-checked.
        GraphNamePattern::Variable(_) => Err(unresolved_graph_target_rejection()),
    }
}

fn check_graph_target(
    target: &GraphTarget,
    instances: &[KgInstanceConfig],
) -> Result<(), ApiError> {
    match target {
        GraphTarget::NamedNode(node) => check_named_graph(node.as_str(), instances),
        GraphTarget::DefaultGraph => Ok(()),
        // `CLEAR NAMED` / `CLEAR ALL` (and the `DROP` equivalents) name no specific graph at
        // all, yet would sweep the reserved graph along with everything else -- refused
        // outright, using the reserved-graph wording since that is exactly what this form would
        // otherwise wipe without ever naming it.
        GraphTarget::NamedGraphs | GraphTarget::AllGraphs => Err(reserved_graph_rejection()),
    }
}

/// The one place an explicit graph IRI is actually judged: reserved product graph, then every
/// registered KG instance's prefix.
fn check_named_graph(graph_iri: &str, instances: &[KgInstanceConfig]) -> Result<(), ApiError> {
    if graph_iri == contreforts_config::PRODUCT_GRAPH {
        return Err(reserved_graph_rejection());
    }
    if let Some(instance) = instances
        .iter()
        .find(|instance| graph_iri.starts_with(&instance.iri_prefix))
    {
        return Err(foreign_instance_rejection(graph_iri, instance));
    }
    Ok(())
}

/// Reuses [`ConfigStoreError::ReservedGraphWrite`]'s own wording verbatim (not a re-derivation):
/// it already names the graph and already says *why* ("reserved"), which is exactly what
/// `tests/sparql_update_guard.rs`'s `assert_names_reserved_graph_rejection` checks for.
fn reserved_graph_rejection() -> ApiError {
    ApiError::BadRequest(
        ConfigStoreError::ReservedGraphWrite {
            graph: contreforts_config::PRODUCT_GRAPH.to_string(),
        }
        .to_string(),
    )
}

/// Names the offending graph and the registered instance it falls under -- the two things
/// `tests/sparql_update_guard.rs`'s foreign-instance tests assert the message contains.
fn foreign_instance_rejection(graph_iri: &str, instance: &KgInstanceConfig) -> ApiError {
    ApiError::BadRequest(format!(
        "cannot write into <{graph_iri}>: it falls under registered KG instance \"{}\"'s IRI \
         prefix <{}>, which the raw SPARQL update route may not write",
        instance.label, instance.iri_prefix,
    ))
}

fn unresolved_graph_target_rejection() -> ApiError {
    ApiError::BadRequest(
        "cannot accept this update: its target graph is a SPARQL variable, not a literal IRI, \
         so it cannot be checked against the reserved product graph or a registered KG \
         instance's graph until the WHERE clause evaluates; rejected outright rather than \
         evaluated and checked afterward"
            .to_string(),
    )
}
