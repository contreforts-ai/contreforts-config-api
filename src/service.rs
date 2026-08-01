//! [`ConfigService`] is the single place handlers go for graph reads and writes.
//!
//! - Writes are sent as [`WriteCommand`]s to the background actor (see
//!   [`crate::worker`]) so they serialise in a defined order.
//! - Reads run on `spawn_blocking` and are throttled by a semaphore, so a burst
//!   of complex SPARQL queries can't exhaust the blocking-thread pool.

use std::collections::BTreeMap;
use std::sync::Arc;

use oxigraph::sparql::{QueryResults, QuerySolution, SparqlEvaluator};
use tokio::sync::{Semaphore, broadcast, mpsc, oneshot};
use tokio::task;

use contreforts_config::{
    AgentConfig, CompanyConfig, ConfigGraph, ConfigStore, ConfigStoreError, ConnectorConfig,
    KnowledgeBaseConfig, SparqlTemplateConfig,
};
use contreforts_declaration::{ConnectorValidator, VariantRule};

use crate::error::ApiError;
use crate::events::ConfigEvent;
use crate::worker::WriteCommand;

/// Default number of concurrent heavy reads.
pub const DEFAULT_READ_CONCURRENCY: usize = 8;

pub struct ConfigService {
    /// contreforts-workspace#58 D8 part 2b: no longer `Arc<GraphStore>` -- `ConfigStore` already
    /// wraps an `Arc<Store>` internally and is documented as cheap to clone (see its own doc
    /// comment in `contreforts-config/src/lib.rs`), so there is nothing for a second `Arc` layer
    /// to buy here.
    store: ConfigStore,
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
        store: ConfigStore,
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

    pub fn store(&self) -> ConfigStore {
        self.store.clone()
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
        F: FnOnce(&ConfigStore) -> contreforts_config::error::Result<R> + Send + 'static,
    {
        let permit = self
            .read_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ApiError::Internal("read semaphore closed".into()))?;
        let store = self.store.clone();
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
        F: FnOnce(&ConfigGraph<'_>) -> contreforts_config::error::Result<R> + Send + 'static,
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
            let prepared = SparqlEvaluator::new()
                .parse_query(&sparql)
                .map_err(ConfigStoreError::from)?;
            let results = prepared
                .on_store(store.inner())
                .execute()
                .map_err(ConfigStoreError::from)?;
            let rows = match results {
                QueryResults::Solutions(solutions) => {
                    let mut out: Vec<Vec<(String, String)>> = Vec::new();
                    for solution in solutions {
                        let solution: QuerySolution = solution.map_err(ConfigStoreError::from)?;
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
                        let t = t.map_err(ConfigStoreError::from)?;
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

    /// Read one connector's stored values keyed by declared `sh:path` local name (phase F W7).
    ///
    /// `Ok(None)` means "not configured" and stays distinguishable from `Ok(Some(map))` with an
    /// empty map, which means "configured, every field cleared" -- W6 draws that line
    /// deliberately and [`crate::routes::connector_values`] turns the first into a `404`.
    ///
    /// **No elision happens here.** This returns everything stored, secrets included; D8's
    /// omission is applied at the route, against the digested schema's own `secret` flags. Any
    /// future caller of this method inherits that obligation.
    pub async fn get_declared_connector(
        &self,
        slug: String,
        kind: String,
        label: Option<String>,
    ) -> Result<Option<BTreeMap<String, String>>, ApiError> {
        self.read_config(move |cfg| cfg.get_declared_connector(&slug, &kind, label.as_deref()))
            .await
    }

    // ── Write path ───────────────────────────────────────────────────────────

    async fn dispatch<T, B>(&self, build: B) -> Result<T, ApiError>
    where
        B: FnOnce(oneshot::Sender<contreforts_config::error::Result<T>>) -> WriteCommand,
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

    /// Apply a declared-vocabulary patch to one connector (phase F W7).
    ///
    /// Goes through the same write actor every other mutation does, so it serialises against
    /// them -- which is what makes W6's read-merge (read → merge → delete → rewrite, with no
    /// transaction underneath) safe *in this process*. `contreforts-config` states that caveat
    /// itself: a second embedder writing concurrently gets no such guarantee.
    pub async fn set_declared_connector(
        &self,
        slug: String,
        kind: String,
        label: Option<String>,
        patch: BTreeMap<String, Option<String>>,
        variants: Vec<VariantRule>,
    ) -> Result<(), ApiError> {
        self.dispatch(|respond| WriteCommand::SetDeclaredConnector {
            slug,
            kind,
            label,
            patch,
            variants,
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
    /// An update that parses but fails during execution is built by [`crate::worker::handle`]
    /// directly as [`ApiError::SparqlUpdate`] (its own `WriteCommand::SparqlUpdate` doc comment
    /// explains why: `oxigraph`'s update-execution error has no `ConfigGraphError` home to
    /// carry it through) so it doesn't read as an unrelated connector fault. Syntax errors keep
    /// their variant — [`ApiError`] already renders those as 400. Nothing left to remap here:
    /// the channel this dispatches over already carries `Result<(), ApiError>`, unlike every
    /// other write command's `Result<(), ConfigGraphError>`.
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
    }
}
