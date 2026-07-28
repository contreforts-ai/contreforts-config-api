//! [`ConfigService`] is the single place handlers go for graph reads and writes.
//!
//! - Writes are sent as [`WriteCommand`]s to the background actor (see
//!   [`crate::worker`]) so they serialise in a defined order.
//! - Reads run on `spawn_blocking` and are throttled by a semaphore, so a burst
//!   of complex SPARQL queries can't exhaust the blocking-thread pool.

use std::sync::Arc;

use oxigraph::sparql::{QueryResults, QuerySolution, SparqlEvaluator};
use tokio::sync::{Semaphore, broadcast, mpsc, oneshot};
use tokio::task;

use contreforts_kg::config_graph::SparqlTemplateConfig;
use contreforts_kg::{
    AgentConfig, CompanyConfig, ConfigGraph, ConnectorConfig, ConnectorValidator, GraphError,
    GraphStore, KnowledgeBaseConfig,
};

use crate::error::ApiError;
use crate::events::ConfigEvent;
use crate::worker::WriteCommand;

/// Default number of concurrent heavy reads.
pub const DEFAULT_READ_CONCURRENCY: usize = 8;

pub struct ConfigService {
    store: Arc<GraphStore>,
    command_tx: mpsc::Sender<WriteCommand>,
    read_semaphore: Arc<Semaphore>,
    event_tx: broadcast::Sender<ConfigEvent>,
    /// contreforts-config-api#13: the same validator instance `worker.rs` writes through,
    /// handed to every [`ConfigGraph`] this service builds for a *read* too -- see
    /// [`Self::read_config`]. Reads never call `ConnectorValidator::validate` (only
    /// `write_connector` does), so this buys no validation; what it buys is namespace
    /// agreement. `ConfigGraph::connector_namespace` picks the declared (e.g. `forgejo:`)
    /// predicate/class IRIs when a validator covering that kind is present, and falls back to
    /// `CORE_NS` when none is -- so a read built from `ConfigGraph::new` (no validator) looks
    /// for a declared kind's triples under the wrong namespace entirely once writes start using
    /// `with_validator`. Confirmed empirically while wiring this issue: every forgejo
    /// round-trip test in this crate started failing (writes landed under `forgejo:`, reads
    /// still queried `core:`) until reads got the same validator. The issue's own text says
    /// "reads need no validator — do not touch them"; that is wrong for exactly this one path,
    /// and is called out in the PR description rather than silently overridden.
    validator: Arc<ConnectorValidator>,
}

impl ConfigService {
    pub fn new(
        store: Arc<GraphStore>,
        command_tx: mpsc::Sender<WriteCommand>,
        event_tx: broadcast::Sender<ConfigEvent>,
        read_concurrency: usize,
        validator: Arc<ConnectorValidator>,
    ) -> Self {
        Self {
            store,
            command_tx,
            event_tx,
            read_semaphore: Arc::new(Semaphore::new(read_concurrency.max(1))),
            validator,
        }
    }

    pub fn store(&self) -> Arc<GraphStore> {
        Arc::clone(&self.store)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ConfigEvent> {
        self.event_tx.subscribe()
    }

    pub fn event_tx(&self) -> broadcast::Sender<ConfigEvent> {
        self.event_tx.clone()
    }

    // ── Read path ────────────────────────────────────────────────────────────

    /// Run a blocking read on the store under a semaphore permit.
    pub async fn read<R, F>(&self, f: F) -> Result<R, ApiError>
    where
        R: Send + 'static,
        F: FnOnce(&GraphStore) -> contreforts_kg::Result<R> + Send + 'static,
    {
        let permit = self
            .read_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ApiError::Internal("read semaphore closed".into()))?;
        let store = Arc::clone(&self.store);
        let result = task::spawn_blocking(move || {
            let _hold = permit;
            f(&store)
        })
        .await
        .map_err(|e| ApiError::Internal(format!("blocking read panicked: {e}")))?;
        result.map_err(ApiError::from)
    }

    /// Convenience wrapper for the many handlers whose read is a single
    /// [`ConfigGraph`] call. Builds the `ConfigGraph` `with_validator` (see the field doc on
    /// [`Self::validator`]) so a read resolves a declared connector kind's IRIs exactly the way
    /// the write path just stored them.
    pub async fn read_config<R, F>(&self, f: F) -> Result<R, ApiError>
    where
        R: Send + 'static,
        F: FnOnce(&ConfigGraph<'_>) -> contreforts_kg::Result<R> + Send + 'static,
    {
        let validator = Arc::clone(&self.validator);
        self.read(move |store| {
            f(&ConfigGraph::with_validator(
                store,
                validator.declarations(),
                &validator,
            ))
        })
        .await
    }

    /// Execute a SPARQL SELECT/ASK/CONSTRUCT query under the read semaphore.
    ///
    /// Rows are returned as `(variable, value)` pairs rather than a map so the
    /// projection order of the query survives to the client.
    pub async fn sparql_query(
        &self,
        sparql: String,
    ) -> Result<Vec<Vec<(String, String)>>, ApiError> {
        self.read(move |store| {
            let prepared = SparqlEvaluator::new().parse_query(&sparql)?;
            let results = prepared.on_store(store.inner()).execute()?;
            let rows = match results {
                QueryResults::Solutions(solutions) => {
                    let mut out: Vec<Vec<(String, String)>> = Vec::new();
                    for solution in solutions {
                        let solution: QuerySolution = solution?;
                        let mut row = Vec::new();
                        for (var, term) in solution.iter() {
                            // Literals lose their quoting/datatype suffix so the
                            // UI can render them directly; IRIs keep `<…>`.
                            let value = match term {
                                oxigraph::model::Term::Literal(l) => l.value().to_string(),
                                _ => term.to_string(),
                            };
                            row.push((var.as_str().to_string(), value));
                        }
                        out.push(row);
                    }
                    out
                }
                QueryResults::Boolean(b) => vec![vec![("ask".to_string(), b.to_string())]],
                QueryResults::Graph(triples) => {
                    let mut out = Vec::new();
                    for t in triples {
                        let t = t?;
                        out.push(vec![
                            ("subject".into(), t.subject.to_string()),
                            ("predicate".into(), t.predicate.to_string()),
                            ("object".into(), t.object.to_string()),
                        ]);
                    }
                    out
                }
            };
            Ok(rows)
        })
        .await
    }

    /// List every connector configured for a company.
    pub async fn list_connectors(&self, slug: String) -> Result<Vec<ConnectorConfig>, ApiError> {
        self.read_config(move |cfg| cfg.list_connectors(&slug))
            .await
    }

    // ── Write path ───────────────────────────────────────────────────────────

    async fn dispatch<T, B>(&self, build: B) -> Result<T, ApiError>
    where
        B: FnOnce(oneshot::Sender<contreforts_kg::Result<T>>) -> WriteCommand,
    {
        let (tx, rx) = oneshot::channel();
        self.command_tx
            .send(build(tx))
            .await
            .map_err(|_| ApiError::Internal("write actor unavailable".into()))?;
        rx.await
            .map_err(|_| ApiError::Internal("write actor dropped response".into()))?
            .map_err(ApiError::from)
    }

    pub async fn add_company(&self, config: CompanyConfig) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::AddCompany { config, respond })
            .await
    }

    pub async fn remove_company(&self, slug: String) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::RemoveCompany { slug, respond })
            .await
    }

    pub async fn set_connector(
        &self,
        slug: String,
        config: ConnectorConfig,
    ) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::SetConnector {
            slug,
            config: Box::new(config),
            respond,
        })
        .await
    }

    pub async fn remove_connector(
        &self,
        slug: String,
        connector_type: String,
        label: Option<String>,
    ) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::RemoveConnector {
            slug,
            connector_type,
            label,
            respond,
        })
        .await
    }

    pub async fn set_knowledge_base(
        &self,
        slug: String,
        config: KnowledgeBaseConfig,
    ) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::SetKnowledgeBase {
            slug,
            config,
            respond,
        })
        .await
    }

    pub async fn remove_knowledge_base(&self, slug: String, label: String) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::RemoveKnowledgeBase {
            slug,
            label,
            respond,
        })
        .await
    }

    pub async fn set_agent(&self, slug: String, config: AgentConfig) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::SetAgent {
            slug,
            config,
            respond,
        })
        .await
    }

    pub async fn remove_agent(&self, slug: String, label: String) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::RemoveAgent {
            slug,
            label,
            respond,
        })
        .await
    }

    pub async fn set_sparql_template(
        &self,
        slug: String,
        config: SparqlTemplateConfig,
    ) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::SetSparqlTemplate {
            slug,
            config,
            respond,
        })
        .await
    }

    pub async fn remove_sparql_template(
        &self,
        slug: String,
        label: String,
    ) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::RemoveSparqlTemplate {
            slug,
            label,
            respond,
        })
        .await
    }

    pub async fn ensure_default_templates(&self, slug: String) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::EnsureDefaultTemplates { slug, respond })
            .await
    }

    pub async fn set_group_mapping(
        &self,
        slug: String,
        connector_type: String,
        connector_label: String,
        group_path: String,
        customer_slug: String,
    ) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::SetGroupMapping {
            slug,
            connector_type,
            connector_label,
            group_path,
            customer_slug,
            respond,
        })
        .await
    }

    pub async fn remove_group_mapping(
        &self,
        slug: String,
        connector_type: String,
        connector_label: String,
        group_path: String,
    ) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::RemoveGroupMapping {
            slug,
            connector_type,
            connector_label,
            group_path,
            respond,
        })
        .await
    }

    /// Run a raw `SPARQL UPDATE`.
    ///
    /// An update that parses but fails during execution surfaces from
    /// `oxigraph` as `GraphError::Adapter`; it is remapped here so it doesn't
    /// read as an unrelated connector fault. Syntax errors keep their variant —
    /// [`ApiError`] already renders those as 400.
    pub async fn sparql_update(&self, sparql: String) -> Result<(), ApiError> {
        let (tx, rx) = oneshot::channel();
        self.command_tx
            .send(WriteCommand::SparqlUpdate {
                sparql,
                respond: tx,
            })
            .await
            .map_err(|_| ApiError::Internal("write actor unavailable".into()))?;
        rx.await
            .map_err(|_| ApiError::Internal("write actor dropped response".into()))?
            .map_err(|e: GraphError| match e {
                GraphError::Adapter(msg) => ApiError::SparqlUpdate(msg),
                other => ApiError::Graph(other),
            })
    }
}
