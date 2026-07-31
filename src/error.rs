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
            // contreforts-config-api#13: a connector write that violates its declared SHACL
            // shape is the client's fault -- the payload was malformed -- not a server fault.
            // Before this arm existed, `ConnectorValidation` fell through to the catch-all
            // below and came back as a 500, which is exactly backwards: the message already
            // names the violating field(s) (`ConnectorViolation`'s `Display`), so the client
            // gets a precise, actionable 4xx instead.
            Self::Graph(ConfigGraphError::ConnectorValidation(_)) => StatusCode::BAD_REQUEST,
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
