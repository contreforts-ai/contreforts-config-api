//! Wipe a knowledge base's **data** and re-sync it — criterion 2 of the bootstrap epic
//! (contreforts/contreforts-workspace#20: *"The store has been wiped and re-synced once, into
//! the target shape"*).
//!
//! `contreforts_kg::GraphStore::wipe` and `contreforts_kg::SyncOrchestrator::pull_all` have both
//! existed for a while and, until this module, had **no caller outside tests** — measured on
//! contreforts/contreforts-workspace#20 (2026-08-11): `grep -rn '\.wipe()' --include=*.rs
//! crates/ | grep -v /tests/` and the matching `pull_all` grep both came back empty. The epic's
//! criterion was therefore unsatisfiable by anyone, with any credentials, because nothing could
//! perform the operation. This module is the entry point.
//!
//! ## Why a route and not a CLI
//!
//! Decided on contreforts/contreforts-workspace#20, 2026-08-11: *"a route in
//! `contreforts-config-api` as the single implementation, plus a thin CLI client that calls
//! it"*. A framework operator runs a deployment they did not build and may have no shell on the
//! machine, let alone the datadir. One code path, two ways to trigger it. **The CLI is not in
//! this module's scope** — but nothing here assumes a browser: the request body is flat JSON,
//! every refusal states what was expected, and the report is machine-readable.
//!
//! Shaped after [`crate::routes::vector_store_schema`], the closest existing model: addressed by
//! company slug and label, provisions/mutates rather than reads, and reports what it observed
//! rather than what it assumed.
//!
//! ## The confirmation echoes the target
//!
//! This is the most destructive operation in the product, and the one thing that must not be
//! reachable by a distracted `curl` re-run against the wrong deployment. `confirm` must be the
//! **addressed knowledge base's own label**; anything else is refused, and the refusal says what
//! was expected. A boolean `force: true` was rejected as the shape: it is typeable without ever
//! reading which knowledge base the URL names, which is exactly the mistake this guard exists to
//! catch. Whitespace around the value is trimmed — a trailing newline is a transport artifact of
//! `--data "$(cat file)"`, not a different target — but nothing else is normalised: no case
//! folding, no prefix matching.
//!
//! ## D9: wipe is not delete
//!
//! contreforts/contreforts-workspace#58 D9 (#18 Q4) is the ruling that *"wipe ≠ delete; the
//! definition survives a wipe; deletion refuses while referenced"*. This module inherits that
//! split from the layer that already enforces it and **invents no second distinction**:
//!
//!   - deleting a KB *definition* is `DELETE /companies/{slug}/knowledge-bases/{label}` in
//!     `crate::routes::knowledge_bases`, which goes through `ConfigGraph::remove_knowledge_base`
//!     and its referential guard (`KbDeleteBlockedByConnector` / `KbDeleteBlockedByAgent`);
//!   - wiping *data* is this route, which calls [`contreforts_kg::GraphStore::wipe`] and touches
//!     the configuration store on the read path only. It issues no `WriteCommand` at all.
//!
//! The physical separation is what makes that safe rather than a careful selective delete:
//! `GraphStore::wipe`'s own doc comment records it — the KG data store and the configuration
//! store are two different Oxigraph stores with two different datadirs since D8 part 1, and
//! `wipe` has no handle to the second one. A `KnowledgeBaseConfig`, a `KgInstanceConfig`, a
//! company and every connector's stored configuration all survive this route by construction.
//!
//! ## Wipe is per **instance**, and this route is addressed by knowledge base
//!
//! Ruling 2 on contreforts-workspace#58's D9 follow-up: *"wipe is per-instance, not per-company
//! or per-KB"*, and `GraphStore::wipe` clears **every** named graph in the store, the default
//! graph included. One `KgInstanceConfig` is one physical store shared by every KB and every
//! company whose data lives in it, so there is no finer-grained clear available at any layer.
//!
//! Addressing by knowledge base is therefore an address, not a scope, and the difference is
//! reported rather than hidden: [`ResyncReport::kg_instance`] and [`ResyncReport::datadir`] name
//! what was actually cleared. Two consequences are handled explicitly rather than left to
//! surprise an operator:
//!
//!   - a sibling KB of the **same** company shares the store, and this route re-syncs that
//!     company's connectors, so its data is re-derived along with the addressed KB's;
//!   - a KB of a **different** company sharing the same instance is a `409`. `pull_all` is
//!     company-scoped (`Indexer` writes into `namespaces::company_graph_iri(company_slug)`), so
//!     this route can only ever re-derive one company's data. Wiping the shared store and
//!     re-syncing one company would destroy the other's silently, with nothing left to rebuild
//!     it from. That is refused before anything is opened.
//!
//! ## The abort-partway hazard, and the pre-flight that answers it
//!
//! `contreforts-kg/src/entity_declarations.rs` names this hazard directly and asks phase G to
//! inherit the mitigation:
//!
//! > *If phase G wipes an instance's store and THEN re-syncs, an abort partway through the
//! > re-sync ... leaves the store in a state strictly worse than before the wipe ... resolve and
//! > validate the FULL `EntityDeclarations` set for every kind/connector pair the run will touch
//! > BEFORE the wipe, while the old data is still intact.*
//!
//! `preflight_declarations` below is that pass. Every `(connector, kind)` pair the run will
//! touch is resolved through `EntityDeclarations::resolve_class_iri` before
//! [`contreforts_kg::GraphStore::wipe`] is called, and **every** failure is collected, not just
//! the first — an operator fixing one declaration gap at a time, each discovered by a fresh
//! wipe, is precisely the failure mode this pass exists to prevent. So is every other refusal in
//! this module: connectors are constructed, and the instance resolved, before the store is
//! opened.
//!
//! It is not a complete answer, and this is stated rather than implied: `pull_all` can still
//! fail on a network error, a remote 500 or an `UnsupportedKind` that no declaration predicts.
//! When it does, the response says the store was wiped and is now partially populated. There is
//! no migration machinery to reconcile it and deliberately so — contreforts/contreforts-workspace#1
//! chose drop-and-re-sync precisely to avoid `DELETE`/`INSERT` rewrites — so the honest remedy
//! is to fix the cause and run this route again, and saying so is more useful than a bare 500.
//!
//! ## Never serve a credential back
//!
//! `contreforts-config-api#53` is this crate's recorded instance of the defect (`POST
//! /connectors` echoes the request body, so every connector secret is served in a response), and
//! [`crate::routes::connector_values`] is the surface that binds D8's rule. This route reads
//! every configured connector's **full** stored field map — secrets included, because
//! `contreforts_product::build` cannot construct a connector without its token — so it is
//! exactly the shape that leaks if nothing is decided:
//!
//!   - [`ResyncReport`] carries no field value of any kind. Names, kinds, labels, counts, a
//!     duration and a datadir path; nothing read out of a connector document.
//!   - a [`contreforts_product::BuildError`] is **withheld** from the response and logged
//!     instead. It is produced *from the stored configuration document* — the same map that
//!     carries every secret — and a connector constructor is free to quote what it was handed.
//!     Same treatment `vector_store_schema::provision` gives a failed `admin_url` connection,
//!     and for the same reason: guessing at a redaction here is the kind of thing that is wrong
//!     once and silent forever.
//!   - a [`contreforts_product::NoSuchKind`] **is** forwarded. It names a connector kind and a
//!     Cargo feature and reads no configuration at all, and it is the one class of failure an
//!     operator cannot diagnose without the text.
//!   - a `pull_all` failure is forwarded too: it is a remote server's answer, not this crate's
//!     rendering of stored configuration.

use std::collections::BTreeMap;
use std::time::Instant;

use axum::{
    Json, Router,
    extract::{Path, State},
    routing::post,
};
use serde::{Deserialize, Serialize};

use contreforts_config::{KgInstanceConfig, KnowledgeBaseConfig};
use contreforts_core::{ContrefortsConnector, EntityKind};
use contreforts_kg::{EntityDeclarations, GraphStore, SyncOrchestrator};
use contreforts_product::{NoSuchKind, RegistryError};

use crate::error::ApiError;
use crate::routes::companies::load_company;
use crate::routes::knowledge_bases::load as load_knowledge_base;
use crate::routes::product_graph::form_schema_for;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/companies/{slug}/knowledge-bases/{label}/wipe-and-resync",
        post(wipe_and_resync),
    )
}

// ── wire types ───────────────────────────────────────────────────────────────

/// The `POST` body.
///
/// `deny_unknown_fields` because this is the destructive route: a caller who misspells a field
/// name should be told, not silently given the default behaviour for the field they meant.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WipeAndResyncRequest {
    /// Must echo the addressed knowledge base's own label. See this module's doc comment.
    pub confirm: String,
    /// The entity kinds to re-pull, as `EntityKind::as_str()` values (`"customer"`, `"issue"`,
    /// an extension's own term, …).
    ///
    /// **Required, and there is no "all kinds" default**, which is a consequence of A4's ruling
    /// (contreforts-core#11 Q1): `EntityKind` is an open newtype now, so no complete enumeration
    /// of the kinds in play exists anywhere to default to. `EntityKind::CORE_TERMS` is *not*
    /// that enumeration — it is core's own 15 concepts, and defaulting to it would silently skip
    /// every term a connector declares for itself, producing a re-sync that reports success
    /// having omitted whole entity classes. Making the caller state them keeps the omission
    /// visible.
    pub kinds: Vec<String>,
}

/// One `(source, kind)` pull, straight off `contreforts_kg::orchestrator::SyncReportEntry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PulledEntry {
    pub source: String,
    pub kind: String,
    pub count: usize,
}

/// A configured connector this run did not pull from, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedConnector {
    pub kind: String,
    pub label: Option<String>,
    pub reason: String,
}

/// What actually happened. Every field is an observation; none of them is a configuration value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResyncReport {
    /// The addressed knowledge base — the label the confirmation had to echo.
    pub knowledge_base: String,
    /// The KG instance whose store was cleared. Not the same scope as `knowledge_base`: see this
    /// module's doc comment on wipe being per-instance.
    pub kg_instance: String,
    /// The datadir that was cleared, so "which store" is answerable from the response alone.
    pub datadir: String,
    /// Triples counted **before** the wipe. This is the whole store, every named graph and the
    /// default graph, because that is what `GraphStore::wipe` clears.
    pub triples_removed: usize,
    /// Triples counted **after** the re-sync — what the store holds now.
    pub triples_after: usize,
    /// Per `(source, kind)`, how many entities were pulled and indexed.
    pub pulled: Vec<PulledEntry>,
    /// `pulled`'s counts summed, so a caller does not have to.
    pub entities_pulled: usize,
    /// `source_name()` of every connector this run actually pulled from — "which connectors
    /// completed", which contreforts-workspace#20 asks the entry point to report.
    pub connectors_synced: Vec<String>,
    /// Configured connectors that were deliberately not pulled from, each with its reason.
    pub connectors_skipped: Vec<SkippedConnector>,
    /// Things that are true, not fatal, and would be dishonest to omit from a report on a
    /// destructive operation.
    pub warnings: Vec<String>,
    pub duration_ms: u64,
}

// ── handler ──────────────────────────────────────────────────────────────────

/// `POST …/knowledge-bases/{label}/wipe-and-resync`.
///
/// The order of the checks is the contract, not an implementation detail — every refusal below
/// happens before `GraphStore::wipe` is reached, so a refused request leaves the store exactly
/// as it was:
///
/// | | | |
/// |---|---|---|
/// | 1 | unknown company | `404` |
/// | 2 | unknown knowledge base | `404` |
/// | 3 | `confirm` does not echo the KB's label | `400`, naming what was expected |
/// | 4 | `kinds` empty, or a blank entry | `400` |
/// | 5 | KG instance unresolvable, or has no datadir | `400` |
/// | 6 | another company's KB shares this instance | `409` |
/// | 7 | a configured connector cannot be built | `409`/`400`/`500`, see [`build_connectors`] |
/// | 8 | a declared connector does not declare a requested kind | `400`, listing every gap |
///
/// (1) and (2) come first deliberately: a caller who addressed the wrong knowledge base should
/// learn that, rather than be told their confirmation is wrong for a knowledge base that does
/// not exist.
async fn wipe_and_resync(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
    Json(body): Json<WipeAndResyncRequest>,
) -> Result<Json<ResyncReport>, ApiError> {
    let started = Instant::now();

    load_company(&state, &slug).await?;
    let kb = load_knowledge_base(&state, &slug, &label).await?;
    check_confirmation(&body.confirm, &kb.label, &slug)?;
    let kinds = parse_kinds(&body.kinds)?;

    let instance = resolve_instance(&state, &kb).await?;
    let datadir = instance
        .datadir
        .clone()
        .ok_or_else(|| missing_datadir(&instance, &kb))?;
    refuse_if_shared_with_another_company(&state, &slug, &instance.label).await?;

    let BuiltConnectors {
        connectors,
        mut warnings,
        skipped,
    } = build_connectors(&state, &slug).await?;
    let declarations = entity_declarations(&connectors)?;
    preflight_declarations(&declarations, &connectors, &kinds)?;

    let connectors_synced: Vec<String> = connectors
        .iter()
        .map(|connector| connector.source_name().to_string())
        .collect();
    if connectors_synced.is_empty() {
        warnings.push(format!(
            "company '{slug}' has no connector this build can construct, so the re-sync pulled \
             nothing: every triple removed below is gone and nothing re-derived it. That is a \
             legitimate way to empty a store deliberately -- it is reported rather than refused \
             -- but if you expected data back, configure a connector and run this again."
        ));
    }

    let store = open_instance(&instance)?;
    let triples_removed = count_triples(&store, &instance)?;

    // The one destructive line in this crate. Logged with the whole target -- company, KB,
    // instance, datadir, triple count -- because an operator asking "what happened to my store"
    // three weeks later has nothing else to read.
    tracing::warn!(
        company = %slug,
        knowledge_base = %kb.label,
        kg_instance = %instance.label,
        datadir = %datadir,
        triples = triples_removed,
        "wiping a KG instance's store on operator request (contreforts-workspace#20 criterion 2)"
    );
    store.wipe().map_err(|e| {
        ApiError::Internal(format!(
            "clearing the store of KG instance '{}' at '{datadir}' failed: {e}. Nothing was \
             re-synced.",
            instance.label
        ))
    })?;

    let orchestrator =
        SyncOrchestrator::with_entities(store, connectors, slug.clone(), declarations);
    let sync = orchestrator.pull_all(&kinds).await.map_err(|e| {
        tracing::error!(
            company = %slug,
            kg_instance = %instance.label,
            error = %e,
            "re-sync failed after the wipe; the store is partially populated"
        );
        ApiError::Internal(format!(
            "company '{slug}', knowledge base '{}': the store of KG instance '{}' WAS WIPED \
             ({triples_removed} triple(s) removed) and the re-sync then failed: {e}. The store \
             is now partially populated. There is no migration machinery to reconcile it, by \
             design (contreforts/contreforts-workspace#1 chose drop-and-re-sync precisely to \
             avoid DELETE/INSERT rewrites), so the remedy is to fix the cause and run this \
             route again -- re-running is safe and is the supported repair.",
            kb.label, instance.label
        ))
    })?;

    let triples_after = count_triples(&orchestrator.store, &instance)?;
    let pulled: Vec<PulledEntry> = sync
        .entries
        .iter()
        .map(|entry| PulledEntry {
            source: entry.source.clone(),
            kind: entry.kind.as_str().to_string(),
            count: entry.count,
        })
        .collect();
    let entities_pulled: usize = pulled.iter().map(|entry| entry.count).sum();

    tracing::info!(
        company = %slug,
        knowledge_base = %kb.label,
        kg_instance = %instance.label,
        triples_removed,
        triples_after,
        entities_pulled,
        "wipe and re-sync completed"
    );

    Ok(Json(ResyncReport {
        knowledge_base: kb.label,
        kg_instance: instance.label,
        datadir,
        triples_removed,
        triples_after,
        pulled,
        entities_pulled,
        connectors_synced,
        connectors_skipped: skipped,
        warnings,
        // `as_millis()` is `u128`, which is a JSON number no client is obliged to be able to
        // read. Saturating at `u64::MAX` rather than truncating: a wrong small number would be
        // indistinguishable from a fast run.
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    }))
}

// ── the checks, in the order the handler runs them ───────────────────────────

/// Refuse a confirmation that does not echo the addressed knowledge base, naming what was
/// expected.
///
/// `400` and not `409`: nothing about the store's state is in conflict — the request body is
/// simply not the one this route accepts for this URL.
///
/// The message quotes both values with `{:?}` so an invisible difference (a trailing space that
/// survived the trim because it was a non-breaking space, a homoglyph) is visible in the answer
/// rather than sending the operator back to guess.
///
/// `kb_label` is the **loaded** `KnowledgeBaseConfig`'s label, not the path segment, and the one
/// call site passes it that way. The two are equal today because the loader looks up by path
/// segment, but comparing against a record that was actually found is the property worth
/// keeping: a confirmation can never be checked against a knowledge base that does not exist.
fn check_confirmation(confirm: &str, kb_label: &str, company_slug: &str) -> Result<(), ApiError> {
    if confirm.trim() == kb_label {
        return Ok(());
    }
    Err(ApiError::BadRequest(format!(
        "confirmation mismatch: this request addresses knowledge base {kb_label:?} of company \
         {company_slug:?}, so `confirm` must be exactly {kb_label:?} -- it was {:?}. This is the \
         most destructive operation in the product and it echoes its target on purpose: nothing \
         has been wiped.",
        confirm.trim()
    )))
}

/// The requested kinds, refusing an empty list or a blank entry.
///
/// See [`WipeAndResyncRequest::kinds`] for why there is no default. A blank entry is refused
/// rather than dropped: `EntityKind::new("")` is constructible (the type is open and has nothing
/// to reject), and it would reach `pull_all` as a kind no connector can answer for.
fn parse_kinds(kinds: &[String]) -> Result<Vec<EntityKind>, ApiError> {
    if kinds.is_empty() {
        return Err(ApiError::BadRequest(
            "`kinds` must name at least one entity kind to re-pull (e.g. [\"customer\", \
             \"project\", \"issue\"]). There is no 'all kinds' default: EntityKind is an open \
             newtype (contreforts-core#11 Q1), so no complete enumeration exists to default to, \
             and defaulting to core's own 15 terms would silently skip every term a connector \
             declares for itself. Nothing has been wiped."
                .into(),
        ));
    }
    if let Some(position) = kinds.iter().position(|kind| kind.trim().is_empty()) {
        return Err(ApiError::BadRequest(format!(
            "`kinds[{position}]` is blank. EntityKind is an open newtype and rejects nothing, so \
             a blank entry would reach the sync as a kind no connector can answer for. Nothing \
             has been wiped."
        )));
    }
    Ok(kinds
        .iter()
        .map(|kind| EntityKind::new(kind.trim().to_string()))
        .collect())
}

/// The KG instance whose store holds this knowledge base's data.
///
/// `discover_kg_instance` rather than a bare `get_kg_instance`: it is the method
/// contreforts-workspace#18 Q5 ("consumers resolve an instance from config by label, with a
/// default") exists for, and its three named refusals — unregistered, none registered, ambiguous
/// — already map to `400` in `crate::error::ApiError`'s status table. Reimplementing the lookup
/// here would produce a fourth spelling of the same three failures.
async fn resolve_instance(
    state: &AppState,
    kb: &KnowledgeBaseConfig,
) -> Result<KgInstanceConfig, ApiError> {
    let wanted = kb.kg_instance_label.clone();
    state
        .service
        .read_config(move |cfg| cfg.discover_kg_instance(wanted.as_deref()))
        .await
}

/// A registered instance with no datadir cannot be opened, and fabricating a default path is the
/// `./config_store` silent fallback contreforts-workspace#58 D2 removed.
///
/// `GraphStore::open_for_instance` refuses this case itself with
/// `GraphError::MissingInstanceDatadir`, but that error has no `ApiError` home and would land as
/// a `500`. It is a configuration gap, so it is caught here and answered as one.
fn missing_datadir(instance: &KgInstanceConfig, kb: &KnowledgeBaseConfig) -> ApiError {
    ApiError::BadRequest(format!(
        "knowledge base '{}' belongs to KG instance '{}', which has no datadir registered -- \
         there is no on-disk store to wipe or re-sync into. Register one \
         (`ConfigGraph::set_kg_instance`) before running this. Nothing has been wiped.",
        kb.label, instance.label
    ))
}

/// Refuse when the addressed instance also holds another **company's** knowledge base.
///
/// See this module's doc comment: the wipe is per-instance and `pull_all` is per-company, so
/// this route would clear data it has no way to re-derive. `409` rather than `400` — the request
/// is well-formed and the configuration is legitimate; it is the current *state* that makes the
/// operation unsafe, which is the same reading `vector_store_schema::provision` gives a geometry
/// mismatch.
async fn refuse_if_shared_with_another_company(
    state: &AppState,
    slug: &str,
    instance_label: &str,
) -> Result<(), ApiError> {
    let (mine, instance) = (slug.to_string(), instance_label.to_string());
    let shared: Vec<(String, String)> = state
        .service
        .read_config(move |cfg| {
            let mut shared = Vec::new();
            for company in cfg.list_companies()? {
                if company.slug == mine {
                    continue;
                }
                for kb in cfg.list_knowledge_bases(&company.slug)? {
                    // `get_knowledge_base`/`list_knowledge_bases` return the *resolved* instance
                    // label that was actually stored, never the `None` a caller may have passed
                    // in, so this comparison sees the same label `discover_kg_instance` resolved
                    // for the addressed KB.
                    if kb.kg_instance_label.as_deref() == Some(instance.as_str()) {
                        shared.push((company.slug.clone(), kb.label));
                    }
                }
            }
            Ok(shared)
        })
        .await?;

    if shared.is_empty() {
        return Ok(());
    }
    let listed: Vec<String> = shared
        .iter()
        .map(|(company, kb)| format!("'{kb}' (company '{company}')"))
        .collect();
    Err(ApiError::Conflict(format!(
        "KG instance '{instance_label}' also holds knowledge base(s) {} -- one instance is one \
         physical store and a wipe clears all of it (contreforts-workspace#58 D9 follow-up, \
         ruling 2: wipe is per-instance), while the re-sync this route runs is scoped to company \
         '{slug}' alone. Wiping here would destroy another company's data with nothing left to \
         re-derive it from. Move one of them to its own KG instance, or wipe from an entry point \
         that re-syncs both. Nothing has been wiped.",
        listed.join(", ")
    )))
}

/// What [`build_connectors`] hands back: the connectors to sync from, plus everything worth
/// telling the operator about the ones it did not build.
///
/// A named struct rather than a tuple purely because the tuple was three `Vec`s of three
/// different shapes and two of them were `Vec<String>`-adjacent — a call site that swapped them
/// would compile.
struct BuiltConnectors {
    connectors: Vec<Box<dyn ContrefortsConnector>>,
    warnings: Vec<String>,
    skipped: Vec<SkippedConnector>,
}

/// Build a working connector for every configured connector kind that has one.
///
/// **Every failure here refuses the whole run**, before the store is opened. That is the point:
/// a connector this binary cannot construct is a connector that will not repopulate its share of
/// the wiped store, and discovering it after the wipe is discovering it too late. The four
/// `NoSuchKind` cases are not collapsed, because `contreforts-product`'s registry went to some
/// trouble to keep them distinguishable and they mean genuinely different things here:
///
///   - `DeclarationOnly` — `stalwart`, `visio`, `ciso-assistant`, `text-mirror`. Declared and
///     stored, never constructible, by positive statement (`assemble::DECLARATION_ONLY_KINDS`).
///     They pull nothing and never will, so **skipped**, not refused.
///   - `UnknownKind` — reachable here only for `matrix`, `smtp` and `vector_store`, the three
///     kinds `contreforts_config::ConnectorConfig` supports that no declaration covers
///     (`contreforts_product::UNDECLARED_CONNECTOR_KINDS`). An agent channel and a vector store
///     are not pullers either, so **skipped**. Nothing else can appear: `list_connectors` only
///     ever yields kinds `ConnectorConfig` knows, and every other one of those is either in the
///     registry's `KNOWN_KINDS` or in `DECLARATION_ONLY_KINDS`, neither of which is
///     feature-gated.
///   - `FeatureNotCompiledIn` — a connector is configured and this build cannot construct it.
///     **Refused, `409`.** This is the silent-data-loss case: the operator asked to re-sync it,
///     the wipe would remove its data, and the re-sync would not bring it back. The error names
///     the Cargo feature to rebuild with.
///   - `NotRegistered` — a bug in `contreforts-product`, per its own doc comment. **Refused,
///     `500`**, keeping its own wording rather than dressing it up as a configuration problem.
///
/// A `RegistryError::Build` is refused as a `400` with its detail withheld — see this module's
/// doc comment on why that one, and only that one, is not forwarded.
async fn build_connectors(state: &AppState, slug: &str) -> Result<BuiltConnectors, ApiError> {
    let configured = state.service.list_connectors(slug.to_string()).await?;

    let mut connectors: Vec<Box<dyn ContrefortsConnector>> = Vec::new();
    let mut warnings = Vec::new();
    let mut skipped = Vec::new();

    for config in &configured {
        let kind = config.connector_type().to_string();
        let label = config.label().map(str::to_string);

        // A kind with no declaration in force has no field vocabulary for the generic reader to
        // key on, and `get_declared_connector` refuses it rather than answering an empty map
        // (`ConnectorNamespace::field_iri`'s rule, contreforts-kg#21: core: is not a fallback).
        // Asking first, instead of catching that refusal, keeps the four `NoSuchKind` cases the
        // one place the disposition is decided -- catching it would silently turn
        // `FeatureNotCompiledIn` into "no fields", i.e. into a `Build` failure, losing exactly
        // the distinction the match below depends on.
        let fields: BTreeMap<String, String> = if form_schema_for(&kind).is_ok() {
            state
                .service
                .get_declared_connector(slug.to_string(), kind.clone(), label.clone())
                .await?
                .ok_or_else(|| {
                    ApiError::Internal(format!(
                        "connector '{kind}'{} is listed for company '{slug}' but the declared \
                         reader answers 'not configured' for it -- the typed and generic read \
                         paths disagree, and this route will not wipe a store on the strength of \
                         a connector set it cannot read.",
                        label
                            .as_deref()
                            .map(|l| format!(" with label '{l}'"))
                            .unwrap_or_default()
                    ))
                })?
        } else {
            BTreeMap::new()
        };

        match contreforts_product::build(&kind, &fields) {
            Ok(connector) => connectors.push(connector),
            Err(RegistryError::NoSuchKind(
                reason @ (NoSuchKind::DeclarationOnly { .. } | NoSuchKind::UnknownKind { .. }),
            )) => skipped.push(SkippedConnector {
                kind: kind.clone(),
                label: label.clone(),
                reason: reason.to_string(),
            }),
            Err(RegistryError::NoSuchKind(reason @ NoSuchKind::FeatureNotCompiledIn { .. })) => {
                return Err(ApiError::Conflict(format!(
                    "company '{slug}' has a '{kind}' connector configured, and this build cannot \
                     construct one: {reason}. Wiping now would remove its data and the re-sync \
                     would not bring it back. Rebuild with the feature, or remove the connector. \
                     Nothing has been wiped."
                )));
            }
            Err(RegistryError::NoSuchKind(reason @ NoSuchKind::NotRegistered { .. })) => {
                return Err(ApiError::Internal(format!(
                    "company '{slug}' has a '{kind}' connector configured and {reason}. Nothing \
                     has been wiped."
                )));
            }
            Err(RegistryError::Build(detail)) => {
                // Withheld from the response, logged here. See this module's doc comment: a
                // `BuildError` is rendered from the stored configuration document, which is the
                // map carrying every secret this connector has.
                tracing::error!(
                    company = %slug,
                    kind = %kind,
                    error = %detail,
                    "building a configured connector failed; refusing to wipe"
                );
                return Err(ApiError::BadRequest(format!(
                    "company '{slug}': the stored configuration of its '{kind}' connector{} does \
                     not build a working connector. The reason is in the server log, withheld \
                     here because it is rendered from the connector's own configuration \
                     document, which carries its credentials (contreforts-config-api#53). Fix \
                     the connector through /api/v1/companies/{slug}/connector-values/{kind} and \
                     run this again. Nothing has been wiped.",
                    label
                        .as_deref()
                        .map(|l| format!(" '{l}'"))
                        .unwrap_or_default()
                )));
            }
        }
    }

    if !skipped.is_empty() {
        warnings.push(format!(
            "{} configured connector(s) contribute no entity data and were not pulled from -- \
             see connectors_skipped.",
            skipped.len()
        ));
    }
    Ok(BuiltConnectors {
        connectors,
        warnings,
        skipped,
    })
}

/// One `EntityDeclarations` built from the connectors themselves.
///
/// Each connector supplies its own Turtle under its own `source_name()` via
/// `ContrefortsConnector::declaration_ttl` (contreforts-core#28's supply seam), so this route
/// never names a connector crate and never imports a `DECLARATION_TTL` constant. Supplying each
/// connector's Turtle under its **own** source label, rather than unioning them, is what keeps
/// four connectors' distinct `contreforts:entityKind "customer"` classes distinct — the property
/// `contreforts-product/tests/declaration_ttl_supply_seam.rs` exists to pin.
///
/// A connector that declares nothing returns `""` and stays in the silent `CORE_NS` fallback,
/// which is the documented no-op, not a gap.
fn entity_declarations(
    connectors: &[Box<dyn ContrefortsConnector>],
) -> Result<EntityDeclarations, ApiError> {
    let sources: Vec<(&str, &str)> = connectors
        .iter()
        .map(|connector| (connector.source_name(), connector.declaration_ttl()))
        .collect();
    EntityDeclarations::from_declaration_ttl(&sources).map_err(|e| {
        // Every Turtle here is compiled into the binary, so a parse failure is a broken build,
        // not a configuration mistake.
        ApiError::Internal(format!(
            "a compiled-in connector declaration does not parse: {e}. Nothing has been wiped."
        ))
    })
}

/// Resolve every `(connector, kind)` pair the run will touch **before** the wipe.
///
/// This is the mitigation `contreforts-kg/src/entity_declarations.rs` asks phase G to inherit,
/// quoted in this module's doc comment. `resolve_class_iri` is the same lookup
/// `Indexer::index_document` performs per document, and it is the only one that can fail this
/// way: a connector that declares *some* entity vocabulary but not the kind in hand aborts the
/// whole run (`GraphError::EntityKindNotDeclared`, maintainer decision on contreforts-kg#45,
/// "the failure policy is abort, not skip"), and `index_document` clears a subject before it
/// writes, with no transaction around either a document or the run.
///
/// Every gap is collected rather than the first returned. A wipe is not a cheap way to discover
/// the second one.
///
/// A connector that declares nothing resolves cleanly for every kind (case 2, the `CORE_NS`
/// fallback), so this pass is a no-op for undeclared connectors and does not accidentally
/// require them to declare.
fn preflight_declarations(
    declarations: &EntityDeclarations,
    connectors: &[Box<dyn ContrefortsConnector>],
    kinds: &[EntityKind],
) -> Result<(), ApiError> {
    let mut gaps = Vec::new();
    for connector in connectors {
        for kind in kinds {
            let resolved = declarations.resolve_class_iri(connector.source_name(), kind.as_str());
            if let Err(e) = resolved {
                gaps.push(e.to_string());
            }
        }
    }
    if gaps.is_empty() {
        return Ok(());
    }
    Err(ApiError::BadRequest(format!(
        "{} of the requested (connector, kind) pair(s) cannot be resolved against the \
         connectors' own declarations, and a sync that hit one would abort partway through \
         leaving the store neither the old data nor the new: {}. Drop those kinds from the \
         request, or declare them. Nothing has been wiped -- this check runs before the wipe \
         precisely so it is still cheap to fail.",
        gaps.len(),
        gaps.join("; ")
    )))
}

// ── store access ─────────────────────────────────────────────────────────────

/// Open the instance's on-disk store at exactly its registered datadir.
///
/// `open_for_instance`, never `GraphStore::open` with a path assembled here: that method is the
/// one place contreforts-workspace#58 D8 part 1 allows a datadir to be dereferenced as a
/// filesystem path, and going around it is how a second, subtly different path convention gets
/// invented.
fn open_instance(instance: &KgInstanceConfig) -> Result<GraphStore, ApiError> {
    GraphStore::open_for_instance(instance).map_err(|e| {
        ApiError::Internal(format!(
            "opening the on-disk store of KG instance '{}' failed: {e}. Nothing has been wiped.",
            instance.label
        ))
    })
}

/// Every triple in the store, across every named graph and the default graph — the same extent
/// `GraphStore::wipe` clears, so `triples_removed` counts what was actually removed rather than
/// a subset of it.
///
/// Called on the handler's own thread, like every other store call in this route. That is a
/// deliberate non-choice rather than an oversight: `SyncOrchestrator::pull_all` is `async` but
/// performs its indexing writes synchronously, so this handler blocks its executor thread for
/// the duration of the re-sync no matter what. Offloading only the cheap `len()` to
/// `spawn_blocking` would be decorative. The honest description is that this is a rare,
/// operator-initiated, long-running request on a configuration API.
fn count_triples(store: &GraphStore, instance: &KgInstanceConfig) -> Result<usize, ApiError> {
    store.inner().len().map_err(|e| {
        ApiError::Internal(format!(
            "counting the triples in KG instance '{}' failed: {e}",
            instance.label
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The exact label passes, and nothing else does — including the near misses a distracted
    /// operator actually produces: a case variant, a prefix, a sibling label, and the two
    /// strings a boolean-shaped guard would have accepted.
    ///
    /// Mutation this catches: a `confirm` check written as `contains`, `starts_with`,
    /// `eq_ignore_ascii_case`, or (the one that motivated the design) a boolean `force` flag —
    /// every one of those accepts at least one string below that names a different target.
    #[test]
    fn only_the_addressed_label_confirms() {
        assert!(check_confirmation("support", "support", "acme").is_ok());
        for wrong in ["Support", "SUPPORT", "sup", "support2", "", "true", "yes"] {
            assert!(
                check_confirmation(wrong, "support", "acme").is_err(),
                "{wrong:?} is not the addressed knowledge base's label and must be refused"
            );
        }
    }

    /// Whitespace is a transport artifact of `--data "$(cat file)"`, not a different target.
    #[test]
    fn surrounding_whitespace_still_confirms() {
        for spelling in ["  support", "support\n", " support \t"] {
            assert!(
                check_confirmation(spelling, "support", "acme").is_ok(),
                "{spelling:?} names the addressed knowledge base and must be accepted"
            );
        }
    }

    /// The refusal has to say what was expected, or an operator cannot act on it.
    ///
    /// Mutation this catches: a bare `"confirmation mismatch"` message. The assertion is on the
    /// expected *label* appearing, which no generic message carries.
    #[test]
    fn the_refusal_names_the_label_that_was_expected() {
        let err = check_confirmation("wrong", "support", "acme")
            .expect_err("a mismatched confirmation is refused");
        let message = err.to_string();
        assert!(
            message.contains("support"),
            "the refusal must name the expected label; got: {message}"
        );
        assert!(
            message.contains("wrong"),
            "…and what was actually sent, so the difference is visible; got: {message}"
        );
    }

    /// No kinds means no re-sync, which would make this a bare wipe.
    ///
    /// Mutation this catches: defaulting an empty list to `EntityKind::CORE_TERMS`, which would
    /// make the route silently sync 15 kinds an operator never asked for — and silently skip
    /// every extension-declared term, which is the reason there is no default at all.
    #[test]
    fn an_empty_or_blank_kind_list_is_refused() {
        assert!(parse_kinds(&[]).is_err());
        assert!(parse_kinds(&["customer".to_string(), "  ".to_string()]).is_err());
        assert!(parse_kinds(&["".to_string()]).is_err());
    }

    #[test]
    fn kinds_are_trimmed_and_carried_through_verbatim_otherwise() {
        let kinds = parse_kinds(&[" customer ".to_string(), "RiskScenario".to_string()])
            .expect("two well-formed kinds");
        assert_eq!(
            kinds,
            vec![
                EntityKind::new("customer".to_string()),
                // An extension's own term survives untouched: `EntityKind` is open, and a route
                // that normalised case or spelling here would silently address a different
                // declared class.
                EntityKind::new("RiskScenario".to_string()),
            ]
        );
    }
}
