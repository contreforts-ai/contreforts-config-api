//! Request and response bodies that aren't already a `contreforts-config` type.
//!
//! Anything that *is* a config-graph type (`CompanyConfig`,
//! `KnowledgeBaseConfig`, `VectorStoreConnectorConfig`, …) crosses the wire as
//! itself — those structs already derive `Serialize`/`Deserialize` and their
//! field names are the API's field names. Adding a parallel DTO for them would
//! only create a second thing to keep in sync.

use serde::{Deserialize, Serialize};

use contreforts_config::ConnectorConfig;

#[derive(Debug, Deserialize)]
pub struct CreateCompanyRequest {
    pub slug: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateCompanyRequest {
    pub name: String,
}

/// A company plus every connector attached to it — what the config UI loads to
/// render one company's page in a single round trip.
#[derive(Debug, Serialize)]
pub struct CompanyResponse {
    pub slug: String,
    pub name: String,
    pub connectors: Vec<ConnectorConfig>,
}

/// Body of `POST /companies/{slug}/connectors`.
///
/// This is [`ConnectorConfig`] itself: it is already an externally-tagged-by-
/// `type` enum covering every connector kind, so the request body and the
/// stored shape are the same thing.
pub type SetConnectorRequest = ConnectorConfig;

#[derive(Debug, Deserialize)]
pub struct SparqlQueryRequest {
    pub query: String,
}

#[derive(Debug, Serialize)]
pub struct SparqlQueryResponse {
    /// One entry per solution; each is the `(variable, value)` list in the
    /// query's projection order.
    pub bindings: Vec<Vec<(String, String)>>,
}

#[derive(Debug, Deserialize)]
pub struct SparqlUpdateRequest {
    pub update: String,
}

/// Body of `PUT /companies/{slug}/connectors/{type}/{label}/mappings`.
#[derive(Debug, Deserialize)]
pub struct SetGroupMappingRequest {
    /// Forge group / org path, e.g. `"acme/backend"`.
    pub group_path: String,
    /// Slug of the customer the group maps to.
    pub customer_slug: String,
}

#[derive(Debug, Serialize)]
pub struct GroupMapping {
    pub group_path: String,
    pub customer_slug: String,
}

#[derive(Debug, Serialize)]
pub struct ResolvedCustomer {
    /// `None` when neither the group nor any of its ancestors is mapped.
    pub customer_slug: Option<String>,
}
