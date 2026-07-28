use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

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
    Graph(#[from] contreforts_kg::GraphError),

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
            Self::Graph(contreforts_kg::GraphError::InvalidIri(_)) => StatusCode::BAD_REQUEST,
            // Unparseable SPARQL is the caller's typo, on both the query and
            // the update route.
            Self::Graph(contreforts_kg::GraphError::SparqlSyntax(_)) => StatusCode::BAD_REQUEST,
            // contreforts-config-api#13: a connector write that violates its declared SHACL
            // shape is the client's fault -- the payload was malformed -- not a server fault.
            // Before this arm existed, `ConnectorValidation` fell through to the catch-all
            // below and came back as a 500, which is exactly backwards: the message already
            // names the violating field(s) (`ConnectorViolation`'s `Display`), so the client
            // gets a precise, actionable 4xx instead.
            Self::Graph(contreforts_kg::GraphError::ConnectorValidation(_)) => {
                StatusCode::BAD_REQUEST
            }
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
