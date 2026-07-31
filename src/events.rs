use serde::Serialize;

/// Events emitted by the write actor after a successful mutation.
///
/// Subscribers (UI streams, cache invalidators, adapter-cache busters in a
/// consuming product) consume these from the `tokio::sync::broadcast` bus on
/// [`crate::ConfigService`]. The bus is lossy by construction: a slow consumer
/// gets `RecvError::Lagged` and should re-read the config graph rather than
/// assume it saw every event.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConfigEvent {
    CompanyAdded {
        slug: String,
    },
    CompanyRemoved {
        slug: String,
    },
    /// A connector was created or overwritten. `connector` is the value of
    /// [`contreforts_config::ConnectorConfig::connector_type`].
    ConnectorUpdated {
        slug: String,
        connector: String,
        label: Option<String>,
    },
    ConnectorRemoved {
        slug: String,
        connector: String,
        label: Option<String>,
    },
    KnowledgeBaseUpdated {
        slug: String,
        label: String,
    },
    KnowledgeBaseRemoved {
        slug: String,
        label: String,
    },
    AgentUpdated {
        slug: String,
        label: String,
    },
    AgentRemoved {
        slug: String,
        label: String,
    },
    SparqlTemplateUpdated {
        slug: String,
        label: String,
    },
    SparqlTemplateRemoved {
        slug: String,
        label: String,
    },
    GroupMappingUpdated {
        slug: String,
        connector: String,
        label: String,
        group_path: String,
    },
    GroupMappingRemoved {
        slug: String,
        connector: String,
        label: String,
        group_path: String,
    },
    /// A raw `SPARQL UPDATE` ran; the shape of the change is unknown, so
    /// consumers should treat this as "invalidate everything".
    SparqlUpdate,
}
