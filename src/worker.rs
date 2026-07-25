//! Background "write actor" — the single thread of access for store writes.
//!
//! Oxigraph's RocksDB backend serialises writers anyway; funnelling every
//! mutation through one `mpsc` channel makes that explicit, keeps write
//! ordering deterministic, and gives us one place to emit [`ConfigEvent`]s
//! from. The actor pulls one [`WriteCommand`] at a time and runs it on a
//! `spawn_blocking` thread so the async runtime stays free.

use std::sync::Arc;

use oxigraph::model::NamedNode;
use oxigraph::sparql::SparqlEvaluator;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task;
use tracing::{debug, error};

use contreforts_kg::config_graph::SparqlTemplateConfig;
use contreforts_kg::namespaces;
use contreforts_kg::{
    AgentConfig, CompanyConfig, ConfigGraph, ConnectorConfig, GraphError, GraphStore,
    KnowledgeBaseConfig,
};

use crate::events::ConfigEvent;

type Reply<T> = oneshot::Sender<contreforts_kg::Result<T>>;

/// Every state-mutating operation the config API supports.
///
/// Connector writes are a single variant carrying the tagged
/// [`ConnectorConfig`] rather than one variant per connector type: the HTTP
/// layer already receives them as that enum, so the per-type fan-out happens
/// once, in [`set_connector`].
pub enum WriteCommand {
    AddCompany {
        config: CompanyConfig,
        respond: Reply<()>,
    },
    RemoveCompany {
        slug: String,
        respond: Reply<()>,
    },
    SetConnector {
        slug: String,
        config: Box<ConnectorConfig>,
        respond: Reply<()>,
    },
    RemoveConnector {
        slug: String,
        connector_type: String,
        label: Option<String>,
        respond: Reply<()>,
    },
    SetKnowledgeBase {
        slug: String,
        config: KnowledgeBaseConfig,
        respond: Reply<()>,
    },
    RemoveKnowledgeBase {
        slug: String,
        label: String,
        respond: Reply<()>,
    },
    SetAgent {
        slug: String,
        config: AgentConfig,
        respond: Reply<()>,
    },
    RemoveAgent {
        slug: String,
        label: String,
        respond: Reply<()>,
    },
    SetSparqlTemplate {
        slug: String,
        config: SparqlTemplateConfig,
        respond: Reply<()>,
    },
    RemoveSparqlTemplate {
        slug: String,
        label: String,
        respond: Reply<()>,
    },
    EnsureDefaultTemplates {
        slug: String,
        respond: Reply<()>,
    },
    SetGroupMapping {
        slug: String,
        connector_type: String,
        connector_label: String,
        group_path: String,
        customer_slug: String,
        respond: Reply<()>,
    },
    RemoveGroupMapping {
        slug: String,
        connector_type: String,
        connector_label: String,
        group_path: String,
        respond: Reply<()>,
    },
    SparqlUpdate {
        sparql: String,
        respond: Reply<()>,
    },
}

/// Spawn the background write actor and return the command sender.
///
/// The channel buffer is intentionally bounded so producers feel back-pressure
/// when the store can't keep up.
pub fn spawn_writer(
    store: Arc<GraphStore>,
    event_tx: broadcast::Sender<ConfigEvent>,
    buffer: usize,
) -> mpsc::Sender<WriteCommand> {
    let (tx, mut rx) = mpsc::channel::<WriteCommand>(buffer.max(1));
    tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            let store = Arc::clone(&store);
            let event_tx = event_tx.clone();
            // Store writes are blocking; isolate them from the async runtime.
            if let Err(e) = task::spawn_blocking(move || handle(&store, &event_tx, cmd)).await {
                error!(error = %e, "write-actor blocking task panicked");
            }
        }
        debug!("write actor channel closed; worker exiting");
    });
    tx
}

/// Send the result back to the caller and, only if it succeeded, publish the
/// event `on_success` produced. Keeps every arm of [`handle`] to two lines.
fn settle<T, F>(
    respond: Reply<T>,
    result: contreforts_kg::Result<T>,
    event_tx: &broadcast::Sender<ConfigEvent>,
    on_success: F,
) where
    F: FnOnce() -> Option<ConfigEvent>,
{
    let success = result.is_ok();
    let _ = respond.send(result);
    if success && let Some(event) = on_success() {
        // Errors here mean "nobody is listening", which is normal.
        let _ = event_tx.send(event);
    }
}

fn handle(store: &GraphStore, event_tx: &broadcast::Sender<ConfigEvent>, cmd: WriteCommand) {
    let cfg = ConfigGraph::new(store);
    match cmd {
        WriteCommand::AddCompany { config, respond } => {
            let slug = config.slug.clone();
            let res = cfg.add_company(&config);
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::CompanyAdded { slug })
            });
        }
        WriteCommand::RemoveCompany { slug, respond } => {
            let res = cfg.remove_company(&slug);
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::CompanyRemoved { slug })
            });
        }
        WriteCommand::SetConnector {
            slug,
            config,
            respond,
        } => {
            let connector = config.connector_type().to_string();
            let label = config.label().map(str::to_string);
            let res = set_connector(&cfg, &slug, &config);
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::ConnectorUpdated {
                    slug,
                    connector,
                    label,
                })
            });
        }
        WriteCommand::RemoveConnector {
            slug,
            connector_type,
            label,
            respond,
        } => {
            let res = cfg.remove_connector(&slug, &connector_type, label.as_deref());
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::ConnectorRemoved {
                    slug,
                    connector: connector_type,
                    label,
                })
            });
        }
        WriteCommand::SetKnowledgeBase {
            slug,
            config,
            respond,
        } => {
            let label = config.label.clone();
            let res = cfg.set_knowledge_base(&slug, &config);
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::KnowledgeBaseUpdated { slug, label })
            });
        }
        WriteCommand::RemoveKnowledgeBase {
            slug,
            label,
            respond,
        } => {
            let res = cfg.remove_knowledge_base(&slug, &label);
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::KnowledgeBaseRemoved { slug, label })
            });
        }
        WriteCommand::SetAgent {
            slug,
            config,
            respond,
        } => {
            let label = config.label.clone();
            let res = cfg.set_agent(&slug, &config);
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::AgentUpdated { slug, label })
            });
        }
        WriteCommand::RemoveAgent {
            slug,
            label,
            respond,
        } => {
            let res = cfg.remove_agent(&slug, &label);
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::AgentRemoved { slug, label })
            });
        }
        WriteCommand::SetSparqlTemplate {
            slug,
            config,
            respond,
        } => {
            let label = config.label.clone();
            let res = cfg.set_sparql_template(&slug, &config);
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::SparqlTemplateUpdated { slug, label })
            });
        }
        WriteCommand::RemoveSparqlTemplate {
            slug,
            label,
            respond,
        } => {
            let res = cfg.remove_sparql_template(&slug, &label);
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::SparqlTemplateRemoved { slug, label })
            });
        }
        WriteCommand::EnsureDefaultTemplates { slug, respond } => {
            let res = cfg.ensure_default_templates(&slug);
            settle(respond, res, event_tx, || None);
        }
        WriteCommand::SetGroupMapping {
            slug,
            connector_type,
            connector_label,
            group_path,
            customer_slug,
            respond,
        } => {
            let res = cfg.set_group_customer_mapping(
                &slug,
                &connector_type,
                &connector_label,
                &group_path,
                &customer_slug,
            );
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::GroupMappingUpdated {
                    slug,
                    connector: connector_type,
                    label: connector_label,
                    group_path,
                })
            });
        }
        WriteCommand::RemoveGroupMapping {
            slug,
            connector_type,
            connector_label,
            group_path,
            respond,
        } => {
            // `ConfigGraph` has no deletion for mappings, so drop the mapping
            // subject directly. Reusing `group_mapping_iri` keeps the
            // percent-encoding identical to the write path — hand-building the
            // IRI here would silently miss any path containing a slash.
            let res =
                remove_group_mapping(store, &slug, &connector_type, &connector_label, &group_path);
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::GroupMappingRemoved {
                    slug,
                    connector: connector_type,
                    label: connector_label,
                    group_path,
                })
            });
        }
        WriteCommand::SparqlUpdate { sparql, respond } => {
            let res = SparqlEvaluator::new()
                .parse_update(&sparql)
                .map_err(GraphError::from)
                .and_then(|prepared| {
                    prepared
                        .on_store(store.inner())
                        .execute()
                        .map_err(|e| GraphError::Adapter(e.to_string()))
                });
            settle(respond, res, event_tx, || Some(ConfigEvent::SparqlUpdate));
        }
    }
}

/// Delete one group→customer mapping subject from the config graph.
fn remove_group_mapping(
    store: &GraphStore,
    slug: &str,
    connector_type: &str,
    connector_label: &str,
    group_path: &str,
) -> contreforts_kg::Result<()> {
    let iri = namespaces::group_mapping_iri(connector_type, slug, connector_label, group_path);
    let subject = NamedNode::new(&iri).map_err(|e| GraphError::InvalidIri(e.to_string()))?;
    let graph = NamedNode::new(namespaces::CONFIG_GRAPH)
        .map_err(|e| GraphError::InvalidIri(e.to_string()))?;
    store.remove_subject_from_named_graph(&subject, &graph)
}

/// Fan a tagged [`ConnectorConfig`] out to the matching `ConfigGraph` setter.
fn set_connector(
    cfg: &ConfigGraph<'_>,
    slug: &str,
    config: &ConnectorConfig,
) -> contreforts_kg::Result<()> {
    match config {
        ConnectorConfig::ErpNext(c) => cfg.set_erpnext_connector(slug, c),
        ConnectorConfig::Pennylane(c) => cfg.set_pennylane_connector(slug, c),
        ConnectorConfig::Forgejo(c) => cfg.set_forgejo_connector(slug, c),
        ConnectorConfig::Gitlab(c) => cfg.set_gitlab_connector(slug, c),
        ConnectorConfig::O365(c) => cfg.set_o365_connector(slug, c),
        ConnectorConfig::Caldav(c) => cfg.set_caldav_connector(slug, c),
        ConnectorConfig::Matrix(c) => cfg.set_matrix_connector(slug, c),
        ConnectorConfig::Smtp(c) => cfg.set_smtp_connector(slug, c),
        ConnectorConfig::VectorStore(c) => cfg.set_vector_store_connector(slug, c),
        ConnectorConfig::Stalwart(c) => cfg.set_stalwart_connector(slug, c),
        ConnectorConfig::Visio(c) => cfg.set_visio_connector(slug, c),
    }
}
