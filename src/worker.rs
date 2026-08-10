//! Background "write actor" — the single thread of access for store writes.
//!
//! Oxigraph's RocksDB backend serialises writers anyway; funnelling every
//! mutation through one `mpsc` channel makes that explicit, keeps write
//! ordering deterministic, and gives us one place to emit [`ConfigEvent`]s
//! from. The actor pulls one [`WriteCommand`] at a time and runs it on a
//! `spawn_blocking` thread so the async runtime stays free.

use std::collections::BTreeMap;
use std::sync::Arc;

use oxigraph::model::NamedNode;
use oxigraph::sparql::SparqlEvaluator;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task;
use tracing::{debug, error};

use contreforts_config::{
    AgentConfig, CompanyConfig, ConfigGraph, ConfigGraphError, ConfigStore, ConfigStoreError,
    ConnectorConfig, KnowledgeBaseConfig, SparqlTemplateConfig,
};
use contreforts_core::namespaces;
use contreforts_declaration::{ConnectorValidator, VariantRule};

use crate::error::ApiError;
use crate::events::ConfigEvent;

type Reply<T> = oneshot::Sender<contreforts_config::error::Result<T>>;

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
    /// Phase F W7 (contreforts-config-api#42): a connector write in the **declared vocabulary**,
    /// keyed by `sh:path` local name, backed by W6's `set_declared_connector`.
    ///
    /// A second write variant beside [`WriteCommand::SetConnector`] rather than a translation
    /// into it: the typed `ConnectorConfig` enum cannot express "this field was not mentioned",
    /// which is the whole content of a form save that (by D8) never received the stored secret.
    /// Both land on the same triples through the same actor, so they serialise against each
    /// other -- which is what makes W6's non-atomic read-merge safe in this process.
    SetDeclaredConnector {
        slug: String,
        kind: String,
        label: Option<String>,
        /// Absent key = unchanged; `Some` = set; `None` = clear. See
        /// `ConfigGraph::set_declared_connector`'s own four-state table.
        patch: BTreeMap<String, Option<String>>,
        /// W4's presentation rules for `kind`, used by W6 to drop the fields the selected
        /// alternative hides. Empty for a kind that declares no `sh:xone`.
        variants: Vec<VariantRule>,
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
        /// Not `Reply<()>`: `oxigraph`'s update-execution failure
        /// (`oxigraph::sparql::UpdateEvaluationError`) is a distinct type from the query-side
        /// `QueryEvaluationError` `contreforts_config::ConfigStoreError::SparqlEvaluation`
        /// wraps, and `ConfigGraphError` has no generic string-carrying variant to hold it
        /// through the same channel `ConfigGraphError::Store` other write commands use. This
        /// mirrors the pre-rewiring design exactly (the old `GraphError::Adapter(String)`
        /// existed for this identical reason) -- `ApiError` already has a dedicated
        /// `SparqlUpdate(String)` variant, built directly here rather than manufactured through
        /// a borrowed `ConfigGraphError` variant that would misstate what actually failed.
        respond: oneshot::Sender<Result<(), ApiError>>,
    },
}

/// Spawn the background write actor and return the command sender.
///
/// The channel buffer is intentionally bounded so producers feel back-pressure
/// when the store can't keep up.
///
/// `validator` (contreforts-config-api#13) is built once by the caller -- typically at process
/// startup, see [`crate::validator::build_connector_validator`] -- and held here for the
/// actor's whole lifetime via one `Arc` clone captured by the spawned task, *outside* the
/// `while let Some(cmd) = rx.recv().await` loop below: every command reuses the same
/// [`ConnectorValidator`], never a fresh one per write.
pub fn spawn_writer(
    store: ConfigStore,
    event_tx: broadcast::Sender<ConfigEvent>,
    buffer: usize,
    validator: Arc<ConnectorValidator>,
) -> mpsc::Sender<WriteCommand> {
    let (tx, mut rx) = mpsc::channel::<WriteCommand>(buffer.max(1));
    tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            let store = store.clone();
            let event_tx = event_tx.clone();
            let validator = Arc::clone(&validator);
            // Store writes are blocking; isolate them from the async runtime.
            if let Err(e) =
                task::spawn_blocking(move || handle(&store, &event_tx, cmd, &validator)).await
            {
                error!(error = %e, "write-actor blocking task panicked");
            }
        }
        debug!("write actor channel closed; worker exiting");
    });
    tx
}

/// Send the result back to the caller and, only if it succeeded, publish the
/// event `on_success` produced. Keeps every arm of [`handle`] to two lines.
///
/// Generic over the error type `E` (not fixed to `ConfigGraphError` via [`Reply`]): every arm
/// uses `Reply<T>` (`E = ConfigGraphError`) except `WriteCommand::SparqlUpdate`, whose `respond`
/// carries `Result<(), ApiError>` directly -- see that variant's own doc comment for why.
fn settle<T, E, F>(
    respond: oneshot::Sender<Result<T, E>>,
    result: Result<T, E>,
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

fn handle(
    store: &ConfigStore,
    event_tx: &broadcast::Sender<ConfigEvent>,
    cmd: WriteCommand,
    validator: &ConnectorValidator,
) {
    // contreforts-config-api#13: this was `ConfigGraph::new(store)` -- every connector write
    // this API performed bypassed C6's SHACL validation entirely, no matter how much of it was
    // built and tested elsewhere. `with_validator` is the one-line fix; everything else in this
    // module is unchanged.
    //
    // contreforts-kg#24 / contreforts-config-api#15: `declarations` and the validator are
    // independent parameters now, but `validator.declarations()` is the declarations this same
    // validator was built from, so writes stay in namespace agreement with themselves.
    let cfg = ConfigGraph::with_validator(store, validator.declarations(), validator);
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
        WriteCommand::SetDeclaredConnector {
            slug,
            kind,
            label,
            patch,
            variants,
            respond,
        } => {
            let res = cfg.set_declared_connector(&slug, &kind, label.as_deref(), &patch, &variants);
            settle(respond, res, event_tx, || {
                Some(ConfigEvent::ConnectorUpdated {
                    slug,
                    connector: kind,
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
            // Syntax errors keep their variant (`ConfigGraphError::Store(ConfigStoreError::
            // SparqlSyntax)`, matching the parse path every other read/write already uses) --
            // `ApiError` already renders those as 400. An update that parses but fails during
            // execution surfaces from `oxigraph` as `UpdateEvaluationError`, a distinct type
            // from `QueryEvaluationError` with no `ConfigGraphError` home to carry it through --
            // built directly as `ApiError::SparqlUpdate` instead (see `WriteCommand::SparqlUpdate`'s
            // own doc comment).
            let res = SparqlEvaluator::new()
                .parse_update(&sparql)
                .map_err(|e| ApiError::Graph(ConfigGraphError::Store(ConfigStoreError::from(e))))
                .and_then(|prepared| {
                    prepared
                        .on_store(store.inner())
                        .execute()
                        .map_err(|e| ApiError::SparqlUpdate(e.to_string()))
                });
            settle(respond, res, event_tx, || Some(ConfigEvent::SparqlUpdate));
        }
    }
}

/// Delete one group→customer mapping subject from the config graph.
///
/// `contreforts_config::ConfigStore` has no `remove_subject_from_named_graph` helper
/// (contreforts-workspace#58 D8 part 2b) -- unlike `contreforts_kg::GraphStore`, whose
/// equivalent this mirrors exactly, `ConfigStore` intentionally exposes only the three write
/// primitives the ported config-graph engine itself needs (`insert_quad`, `remove_quad`,
/// `select`), so this reaches `store.inner()` (the raw Oxigraph store) directly instead.
fn remove_group_mapping(
    store: &ConfigStore,
    slug: &str,
    connector_type: &str,
    connector_label: &str,
    group_path: &str,
) -> contreforts_config::error::Result<()> {
    let iri = namespaces::group_mapping_iri(connector_type, slug, connector_label, group_path);
    let subject = NamedNode::new(&iri).map_err(|e| ConfigGraphError::InvalidIri(e.to_string()))?;
    let graph = NamedNode::new(namespaces::CONFIG_GRAPH)
        .map_err(|e| ConfigGraphError::InvalidIri(e.to_string()))?;
    let quads: Vec<_> = store
        .inner()
        .quads_for_pattern(Some((&subject).into()), None, None, Some((&graph).into()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(ConfigStoreError::from)?;
    for quad in quads {
        store
            .inner()
            .remove(&quad)
            .map_err(ConfigStoreError::from)?;
    }
    Ok(())
}

/// Fan a tagged [`ConnectorConfig`] out to the matching `ConfigGraph` setter.
fn set_connector(
    cfg: &ConfigGraph<'_>,
    slug: &str,
    config: &ConnectorConfig,
) -> contreforts_config::error::Result<()> {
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
        // contreforts/contreforts-kg#7. One of only two exhaustive matches on
        // `ConnectorConfig` in the whole workspace -- the fan-out the epic feared for
        // `EntityKind` never materialised for this enum, measured: two files, two arms.
        ConnectorConfig::CisoAssistant(c) => cfg.set_ciso_assistant_connector(slug, c),
        ConnectorConfig::TextMirror(c) => cfg.set_text_mirror_connector(slug, c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use contreforts_config::{
        CompanyConfig, ConnectorConfig, ForgejoConnectorConfig, PennylaneConnectorConfig,
    };

    /// A declaration for exactly one connector kind (forgejo) -- enough to put `write_connector`
    /// into case 1 (declared, SHACL-checked) for forgejo and case 2 (undeclared, counted but
    /// unchecked) for every other kind, including pennylane, used below.
    const ONE_KIND_DECLARED_TTL: &str = r#"
        @prefix sh:     <http://www.w3.org/ns/shacl#> .
        @prefix xsd:    <http://www.w3.org/2001/XMLSchema#> .
        @prefix forgejo: <https://contreforts.ds-labs.org/ontologies/forgejo#> .

        forgejo:ForgejoConnectorShape a sh:NodeShape ;
            sh:targetClass forgejo:ForgejoConnector ;
            sh:property [
                sh:path forgejo:label ;
                sh:datatype xsd:string ;
                sh:minCount 1 ;
                sh:maxCount 1 ;
            ] ;
            sh:property [
                sh:path forgejo:instanceUrl ;
                sh:datatype xsd:string ;
                sh:minCount 1 ;
                sh:maxCount 1 ;
            ] ;
            sh:property [
                sh:path forgejo:token ;
                sh:datatype xsd:string ;
                sh:minCount 1 ;
                sh:maxCount 1 ;
            ] .
    "#;

    /// Proof that [`spawn_writer`] builds the validator's shapes exactly once and threads the
    /// *same* instance through every write, rather than reconstructing one per command
    /// (contreforts-config-api#13, Part 2). `ConnectorValidator`'s write counters
    /// (`validated_write_count`/`unvalidated_write_count`) are cumulative on `self`: if `handle`
    /// ever went back to building a fresh, uncounted validator per write (e.g. reverting to
    /// `ConfigGraph::new`, which is exactly the regression this issue exists to prevent), the
    /// counts on *this* externally-held `Arc` would stay at zero no matter how many commands
    /// went through, because nothing would ever touch it -- the only way these counts land on
    /// this instance is if `handle` used the very `Arc` `spawn_writer` was given, every time.
    #[tokio::test]
    async fn validator_is_shared_across_writes_not_rebuilt_per_write() {
        // `ConfigStore::open` has no in-memory variant (contreforts-workspace#58 D8 part 2b) --
        // unlike `contreforts_kg::GraphStore::in_memory` this replaces, it always needs a real
        // filesystem path.
        let dir = tempfile::tempdir().expect("tempdir for config store");
        let store = ConfigStore::open(dir.path()).expect("config store opens");
        let (event_tx, _events) = broadcast::channel(16);
        let validator = Arc::new(
            ConnectorValidator::new(
                ONE_KIND_DECLARED_TTL,
                &contreforts_config::all_connector_kinds(),
            )
            .expect("fixture shapes are valid"),
        );
        let command_tx = spawn_writer(store.clone(), event_tx.clone(), 8, Arc::clone(&validator));

        let (tx, rx) = oneshot::channel();
        command_tx
            .send(WriteCommand::AddCompany {
                config: CompanyConfig {
                    slug: "acme".into(),
                    name: "Acme".into(),
                },
                respond: tx,
            })
            .await
            .unwrap();
        rx.await.unwrap().expect("add company succeeds");

        // A declared kind (forgejo): goes through `ConnectorValidator::validate` for real.
        let (tx, rx) = oneshot::channel();
        command_tx
            .send(WriteCommand::SetConnector {
                slug: "acme".into(),
                config: Box::new(ConnectorConfig::Forgejo(ForgejoConnectorConfig {
                    label: "main".into(),
                    url: "https://git.example.com".into(),
                    token: "t".into(),
                })),
                respond: tx,
            })
            .await
            .unwrap();
        rx.await.unwrap().expect("valid forgejo write succeeds");

        // An undeclared kind (pennylane): case 2, counted but not SHACL-checked.
        let (tx, rx) = oneshot::channel();
        command_tx
            .send(WriteCommand::SetConnector {
                slug: "acme".into(),
                config: Box::new(ConnectorConfig::Pennylane(PennylaneConnectorConfig {
                    token: "t".into(),
                    base_url: None,
                })),
                respond: tx,
            })
            .await
            .unwrap();
        rx.await
            .unwrap()
            .expect("undeclared-kind write still succeeds");

        assert_eq!(
            validator.validated_write_count(),
            1,
            "the one forgejo write must have run through the SAME validator this test built"
        );
        assert_eq!(
            validator.unvalidated_write_count(),
            1,
            "the one pennylane write must have been counted by the SAME validator this test built"
        );
    }
}
