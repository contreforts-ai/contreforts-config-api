use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

use contreforts_config::{ConfigGraphError, ConfigStoreError};

/// Every handler failure funnels through here so the wire format is one shape:
/// `{ "error": "<message>" }` with a status derived from the variant.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("not found: {0}")]
    NotFound(String),

    #[error("bad request: {0}")]
    BadRequest(String),

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("graph error: {0}")]
    Graph(#[from] ConfigGraphError),

    #[error("sparql update failed: {0}")]
    SparqlUpdate(String),

    #[error("internal: {0}")]
    Internal(String),
}

impl ApiError {
    fn status(&self) -> StatusCode {
        match self {
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Conflict(_) => StatusCode::CONFLICT,
            // `ConfigGraph` reports "company not found — add it first" as
            // `InvalidIri`; that is a client mistake, not a server fault.
            Self::Graph(ConfigGraphError::InvalidIri(_)) => StatusCode::BAD_REQUEST,
            // contreforts-workspace#58 D8 part 2c (comment 8127, "carried forward rather than
            // fixed"): D5/D6's four guard rejections, renamed off `InvalidIri` into named
            // variants in the same sweep that added this arm -- same status as before the
            // rename, matched one layer deeper so the rename didn't silently turn these live
            // 400s into 500s the moment `Self::Graph(_)`'s catch-all caught them instead.
            // `tests/guard_rejection_status.rs` drives all four through the real HTTP route.
            Self::Graph(
                ConfigGraphError::KbInstanceUnregistered { .. }
                | ConfigGraphError::KgInstanceAmbiguous { .. }
                | ConfigGraphError::KbGraphPrefixViolation { .. }
                | ConfigGraphError::KbGraphReferencedElsewhere { .. },
            ) => StatusCode::BAD_REQUEST,
            // Discovery's own three variants, renamed alongside the guard rejections above per
            // a2's ruling on contreforts-workspace#58 comment 8127 item 1: leaving these named
            // `InvalidIri` "because no route reaches them yet" is exactly the justification that
            // made the original reuse look safe in D5 -- closed in the same sweep even though no
            // route reaches `ConfigGraph::discover_kg_instance` today, matching the same
            // "a status arm exists before any route reaches it" precedent this file already sets
            // below for the `KgInstance*Conflict` trio and `ReservedGraphWrite`.
            Self::Graph(
                ConfigGraphError::KgInstanceDiscoveryUnregistered { .. }
                | ConfigGraphError::KgInstanceDiscoveryNoneRegistered
                | ConfigGraphError::KgInstanceDiscoveryAmbiguous { .. },
            ) => StatusCode::BAD_REQUEST,
            // Unparseable SPARQL is the caller's typo, on both the query and the update route --
            // contreforts-workspace#58 D8 part 2b: the ported engine only *propagates* a SPARQL
            // parse failure (never raises it as a domain outcome), so it now arrives wrapped as
            // `ConfigGraphError::Store(ConfigStoreError::SparqlSyntax(_))` rather than
            // `contreforts_kg::GraphError::SparqlSyntax` directly -- same status, same rule,
            // matched one layer deeper (`contreforts_config::ConfigGraphError`'s own module doc
            // comment explains why `Store` stays a separate variant rather than folding into a
            // generic `Adapter`-style catch-all).
            Self::Graph(ConfigGraphError::Store(ConfigStoreError::SparqlSyntax(_))) => {
                StatusCode::BAD_REQUEST
            }
            // D8 part 2c item 2 (comment 8127): a write refused for targeting the reserved
            // product graph is a client error, not a server fault. Unreached over HTTP today --
            // the raw SPARQL route (D7) already constructs `ApiError::BadRequest` directly for
            // this case and never routes through this arm -- pinned defensively anyway, the same
            // "nothing calls it yet" trap this file's own history (the `SparqlSyntax` arm above)
            // already paid for once.
            Self::Graph(ConfigGraphError::Store(ConfigStoreError::ReservedGraphWrite {
                ..
            })) => StatusCode::BAD_REQUEST,
            // contreforts-config-api#13: a connector write that violates its declared SHACL
            // shape is the client's fault -- the payload was malformed -- not a server fault.
            // Before this arm existed, `ConnectorValidation` fell through to the catch-all
            // below and came back as a 500, which is exactly backwards: the message already
            // names the violating field(s) (`ConnectorViolation`'s `Display`), so the client
            // gets a precise, actionable 4xx instead.
            Self::Graph(ConfigGraphError::ConnectorValidation(_)) => StatusCode::BAD_REQUEST,
            // D8 part 2c item 2 (comment 8127): a KG-instance uniqueness conflict
            // (label/prefix/datadir) is a client error -- 409, not the catch-all 500. No HTTP
            // route reaches `ConfigGraph::set_kg_instance` today; a2's ruling on the same
            // comment treats wiring one as out of scope for an error-semantics sweep, so
            // `tests/kg_instance_conflict_status.rs` drives `ApiError::into_response()` directly
            // rather than through the router.
            Self::Graph(
                ConfigGraphError::KgInstanceLabelConflict { .. }
                | ConfigGraphError::KgInstancePrefixConflict { .. }
                | ConfigGraphError::KgInstanceDatadirConflict { .. },
            ) => StatusCode::CONFLICT,
            // D9 (contreforts-workspace#58; #18 Q4, "wipe is not delete"): deleting a KB or KG
            // instance *definition* is refused with a named error, never a silent `Ok(())`, when
            // the label given does not resolve to anything registered -- there is nothing to
            // delete, the same client-error shape a missing resource has everywhere else in this
            // API (`ApiError::NotFound` above).
            Self::Graph(
                ConfigGraphError::KnowledgeBaseUnregistered { .. }
                | ConfigGraphError::KgInstanceUnregisteredForDelete { .. },
            ) => StatusCode::NOT_FOUND,
            // D9: deleting a KB or KG instance *definition* still referenced by something else --
            // a connector or an agent still targeting the KB, or a KB still belonging to the
            // instance -- is a 409 Conflict, matching the `KgInstance*Conflict` trio's own
            // precedent just above: a referential conflict is the client's fault for asking to
            // delete something still in use, not a server fault. No HTTP route reaches
            // `ConfigGraph::remove_kg_instance` today (mirroring the same "a status arm exists
            // before any route reaches it" precedent this file already follows for the
            // `KgInstance*Conflict` trio and `ReservedGraphWrite`); `remove_knowledge_base`'s own
            // route (`routes/knowledge_bases.rs`) does reach `KbDeleteBlockedByConnector`/
            // `KbDeleteBlockedByAgent` now that the referential guard moved into `ConfigGraph`
            // itself rather than staying a route-level check for agents only.
            Self::Graph(
                ConfigGraphError::KbDeleteBlockedByConnector { .. }
                | ConfigGraphError::KbDeleteBlockedByAgent { .. }
                | ConfigGraphError::KgInstanceDeleteBlockedByKb { .. },
            ) => StatusCode::CONFLICT,
            Self::Graph(_) | Self::SparqlUpdate(_) | Self::Internal(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status();
        let body = Json(json!({ "error": self.to_string() }));
        (status, body).into_response()
    }
}
