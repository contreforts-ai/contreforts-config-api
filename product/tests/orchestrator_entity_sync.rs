//! The real end-to-end acceptance test for contreforts/contreforts-kg#30's remaining item --
//! the orchestrator-wiring gap recorded at contreforts-workspace#61 comment 7584 and
//! contreforts-kg#30's own comments 7586/7668: `Indexer::with_entities`/`Reconciler::
//! with_entities` and the `EntityDeclarations` resolver are real, tested, and reach ZERO real
//! syncs, because `crates/contreforts-kg/src/orchestrator.rs` still constructs
//! `Indexer::new`/`Reconciler::new` unconditionally. A sync driven through
//! `SyncOrchestrator` must actually use the declared vocabulary, or the mechanism stays inert.
//!
//! `contreforts-kg`'s own `orchestrator.rs` test module (seam-level) proves the SAME plumbing
//! against a minimal, clearly-synthetic Turtle fixture, since `contreforts-kg` cannot see a
//! real connector's declaration at all -- `contreforts-kg` must never depend on a connector
//! crate. (CORRECTED 2026-08-01, contreforts-kg#45 item 3, stale-claim instance 3: this used to
//! justify that with "`contreforts-connector-stalwart` already depends on `contreforts-kg`, so
//! the reverse edge would be a cycle" -- false today, verified against every connector's
//! `Cargo.toml`: none depends on `contreforts-kg`; stalwart's dependency was dropped by a prior
//! D8 rewiring. See `tests/declaration_ttl_supply_seam.rs`'s own doc comment for the full
//! verification. The "must never depend" design conclusion is unaffected -- the crate simply
//! never needed the retracted cycle as a reason.)
//! `contreforts-config-api/product` is the one crate in the tree that legitimately sees both a
//! real connector's declaration (an ordinary dependency, so its `build.rs` can assemble
//! `PRODUCT_GRAPH_TTL`) AND `contreforts-kg` (a dev-dependency only, matching
//! `tests/end_to_end.rs`'s and `tests/entity_kind_resolution.rs`'s own precedent) -- so this is
//! the one place this loop can be closed against real data, with no hand-copied Turtle
//! anywhere in this file.
//!
//! `FixtureConnector` below is a minimal test double, not a live network call to a real
//! Forgejo/ERPNext instance: this file exercises the ORCHESTRATION code path
//! (`SyncOrchestrator::pull_all`/`reconcile`) against real, embedded `DECLARATION_TTL`, which
//! is what contreforts-kg#30's remaining item is about. It is not an integration test against
//! a live server, and needs none of either connector's real credentials.
//!
//! Gated on the `forgejo` and `erpnext` features. Forgejo was the first real connector whose
//! declaration carried `contreforts:entityKind` (contreforts-connector-forgejo#14, merged).
//!
//! CORRECTED 2026-08-01 (contreforts-kg#45 item 4): this paragraph used to justify the
//! forgejo+erpnext pairing with "erpnext carries none at all (contreforts-kg#30's own verified
//! inventory: 5 of 7 connectors declare zero entity classes)". That is false after
//! contreforts-workspace#87 (E4): erpnext now declares 15 `entityKind` terms, same as forgejo,
//! gitlab, caldav, and pennylane all declaring their own vocabulary too. This test still passes
//! only because it feeds `from_declaration_ttl` forgejo's Turtle alone (below) -- it exercises
//! "one declared connector resolved through the orchestrator", not "a declared connector and an
//! undeclared one, same kind". Coverage of the real post-E4 shape -- all six declared connectors
//! resolved together in a single `EntityDeclarations` -- now lives in
//! `tests/declaration_ttl_supply_seam.rs`, not here or in `tests/entity_kind_resolution.rs`
//! (which still resolves each connector in isolation, one `from_declaration_ttl` call per
//! connector). This file's own value is narrower and still real: it is the one test that goes
//! through `SyncOrchestrator::pull_all`/`reconcile` (not a directly constructed `Indexer`/
//! `Reconciler`) against a real, embedded `DECLARATION_TTL`.

#![cfg(all(feature = "forgejo", feature = "erpnext"))]

use async_trait::async_trait;
use chrono::NaiveDateTime;
use contreforts_core::{ConnectorError, ContrefortsConnector, Document, EntityKind};
use contreforts_kg::{EntityDeclarations, GraphStore, QueryEngine, SyncOrchestrator};

const CORE_NS: &str = "https://contreforts.ds-labs.org/ontologies/core#";

/// A minimal `ContrefortsConnector` test double: returns a fixed list of documents from every
/// `pull` call, echoes `push` back unchanged, and does not support `get` (unused by
/// `pull_all`/`reconcile`) -- see this file's own doc comment for why a live network call is
/// neither needed nor appropriate here.
struct FixtureConnector {
    source: &'static str,
    docs: Vec<Document>,
}

#[async_trait]
impl ContrefortsConnector for FixtureConnector {
    fn source_name(&self) -> &str {
        self.source
    }

    async fn pull(
        &self,
        _kind: EntityKind,
        _since: Option<NaiveDateTime>,
    ) -> Result<Vec<Document>, ConnectorError> {
        Ok(self.docs.clone())
    }

    async fn push(&self, doc: &Document) -> Result<Document, ConnectorError> {
        Ok(doc.clone())
    }

    async fn get(&self, kind: EntityKind, remote_id: &str) -> Result<Document, ConnectorError> {
        Err(ConnectorError::NotFound {
            kind: kind.as_str().to_string(),
            id: remote_id.to_string(),
        })
    }
}

#[tokio::test]
async fn a_real_sync_through_the_orchestrator_writes_forgejos_declared_class_not_core_customer() {
    // The acceptance criterion for contreforts-kg#30/S3-S4, and the whole point of this
    // three-agent chain: indexing a customer document THROUGH `SyncOrchestrator` from forgejo
    // (which declares its own entity vocabulary for real, on disk, today) must emit
    // `forgejo:Organization` -- not `core:customer`.
    let declarations = EntityDeclarations::from_declaration_ttl(&[(
        "forgejo",
        contreforts_connector_forgejo::DECLARATION_TTL,
    )])
    .expect("forgejo's real, embedded declaration.ttl must parse as Turtle");

    let store = GraphStore::in_memory().expect("in-memory store");
    let doc = Document {
        name: "Acme Corp".into(),
        remote_id: "acme-org".into(),
        kind: EntityKind::CUSTOMER,
        source: "forgejo".into(),
        modified: None,
        fields: serde_json::json!({}),
    };
    let connectors: Vec<Box<dyn ContrefortsConnector>> = vec![Box::new(FixtureConnector {
        source: "forgejo",
        docs: vec![doc],
    })];

    let orchestrator = SyncOrchestrator::with_entities(store, connectors, "acme", declarations);
    orchestrator
        .pull_all(&[EntityKind::CUSTOMER])
        .await
        .expect("forgejo's real declaration covers 'customer' -- pull_all must succeed");

    let graph_iri = contreforts_kg::namespaces::company_graph_iri("acme");
    let qe = QueryEngine::new(&orchestrator.store);
    let rows = qe
        .select(&format!(
            r#"SELECT ?class WHERE {{ GRAPH <{graph_iri}> {{
                ?s <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> ?class ;
                   <{remote_id_pred}> "acme-org" .
            }} }}"#,
            remote_id_pred = contreforts_kg::namespaces::remote_id_predicate()
        ))
        .unwrap();
    assert_eq!(
        rows.len(),
        1,
        "expected exactly one rdf:type triple for forgejo customer doc 'acme-org', found {}",
        rows.len()
    );
    let class = rows[0]
        .iter()
        .find(|(k, _)| k == "class")
        .map(|(_, v)| v.clone());
    assert_eq!(
        class,
        Some("https://contreforts.ds-labs.org/ontologies/forgejo#Organization".to_string()),
        "a customer document synced THROUGH THE ORCHESTRATOR from forgejo (real, on-disk \
         declaration.ttl, contreforts:entityKind \"customer\" on forgejo:Organization) must be \
         typed forgejo:Organization, not {CORE_NS}customer -- got {:?}. This is the acceptance \
         criterion for contreforts-kg#30/S3-S4: a real sync must actually use the declared \
         vocabulary, not just the resolver contreforts-kg#31 already shipped in isolation \
         (contreforts-workspace#61 comment 7584: \"the mechanism exists, but reaches no real \
         sync yet\").",
        class
    );
}

#[tokio::test]
async fn consolidation_across_a_declared_and_an_undeclared_real_connector_resolves_through_the_orchestrator()
 {
    // Point 2 of the a1 chain brief: consolidation across two real connectors, resolved
    // through the declarations, on the real orchestrator path -- forgejo (declares "customer"
    // -> skos:closeMatch core:customer, corrected lowercase per contreforts-connector-forgejo#14)
    // paired with erpnext used here purely as an UNDECLARED connector, both producing
    // `EntityKind::CUSTOMER` documents in production today.
    //
    // CORRECTED 2026-08-01 (contreforts-kg#45 item 4): this test used to justify the pairing
    // with "erpnext (declares NOTHING at all, contreforts-kg#30's own verified inventory: 5 of 7
    // connectors declare zero entity classes)". That inventory is stale after
    // contreforts-workspace#87 (E4): erpnext's real, on-disk declaration.ttl now declares 15
    // `entityKind` terms, same as forgejo. This test's `declarations` value below still omits
    // erpnext deliberately -- it is the ONLY thing under test here (does a declared+undeclared
    // pair still consolidate), so the scenario stays valid, but "erpnext carries none at all" is
    // no longer a true description of erpnext itself, only of what this test chooses to feed
    // in. Coverage of erpnext's REAL declared vocabulary, combined with the other five declared
    // connectors, lives in `tests/declaration_ttl_supply_seam.rs`.
    //
    // Before forgejo's declaration existed, both connectors' customers consolidated purely by
    // name -- case 2, raw `kind.as_str()` equality for BOTH sides, `contreforts-kg#30`'s own
    // "no-op on current data" acceptance test (`indexer.rs`'s
    // `indexer_with_no_entity_declarations_matches_todays_core_ns_minting`, `reconciler.rs`'s
    // `reconciler_with_no_entity_declarations_matches_todays_raw_kind_equality`) proves this
    // still holds when NEITHER side is declared. This test asks the operationally real
    // question those synthetic-fixture tests cannot: once forgejo's side of the pair carries a
    // REAL declaration (as it does today, post contreforts-connector-forgejo#14), does the
    // SAME real customer name still consolidate against an undeclared connector (erpnext) --
    // or does wiring forgejo's declaration in silently stop it, for every company that already
    // has both connectors configured? A "yes it still consolidates" answer is not something
    // any test in `contreforts-kg` itself can check, because `contreforts-kg` cannot hold two
    // real connectors' declarations to compare -- only `contreforts-product` can.
    let declarations = EntityDeclarations::from_declaration_ttl(&[(
        "forgejo",
        contreforts_connector_forgejo::DECLARATION_TTL,
    )])
    .expect("forgejo's real, embedded declaration.ttl must parse as Turtle");
    // erpnext contributes no entry to `declarations` above -- not because it declares no entity
    // classes (it declares 15, post contreforts-workspace#87), but because this test deliberately
    // withholds them to exercise case 2 (undeclared, raw kind.as_str() fallback) for this one
    // connector regardless of what it declares in reality.

    let store = GraphStore::in_memory().expect("in-memory store");
    let forgejo_doc = Document {
        name: "Acme".into(),
        remote_id: "acme-org".into(),
        kind: EntityKind::CUSTOMER,
        source: "forgejo".into(),
        modified: None,
        fields: serde_json::json!({}),
    };
    let erpnext_doc = Document {
        name: "Acme".into(),
        remote_id: "CUST-0001".into(),
        kind: EntityKind::CUSTOMER,
        source: "erpnext".into(),
        modified: None,
        fields: serde_json::json!({}),
    };
    let connectors: Vec<Box<dyn ContrefortsConnector>> = vec![
        Box::new(FixtureConnector {
            source: "forgejo",
            docs: vec![forgejo_doc],
        }),
        Box::new(FixtureConnector {
            source: "erpnext",
            docs: vec![erpnext_doc],
        }),
    ];

    let orchestrator = SyncOrchestrator::with_entities(store, connectors, "acme", declarations);
    orchestrator.pull_all(&[EntityKind::CUSTOMER]).await.expect(
        "both connectors' customer kind must resolve (forgejo: declared; erpnext: \
             undeclared case-2 fallback)",
    );

    let plan = orchestrator
        .reconcile(EntityKind::CUSTOMER)
        .expect("reconcile requires >= 2 adapters, and this orchestrator has exactly 2");

    assert_eq!(
        plan.matched.len(),
        1,
        "forgejo (really declared, aligned to core:customer) and erpnext (treated as undeclared \
         by this test's `declarations` value above -- erpnext's real declaration is withheld on \
         purpose, not absent; see this test's own doc comment, case-2 fallback) both hold an \
         'Acme' customer document -- they must still consolidate \
         into ONE matched cluster on the real orchestrator path, exactly as they did before \
         forgejo declared any entity vocabulary at all. If this is 0, wiring forgejo's real \
         declaration into a sync silently stops cross-connector consolidation for every \
         company that has both connectors configured today -- got {} matched cluster(s), {} \
         unmatched. (If this fails: check `EntityDeclarations::resolve_consolidation_key`'s \
         case-2 fallback in crates/contreforts-kg/src/entity_declarations.rs -- it returns the \
         bare `kind` string for an undeclared connector, not `namespaces::doctype_iri(kind)`'s \
         full CORE_NS IRI, so it no longer matches a declared connector's \
         `skos:closeMatch core:customer` alignment target even though both denote the exact \
         same core concept.)",
        plan.matched.len(),
        plan.unmatched.len()
    );
    assert_eq!(
        plan.unmatched.len(),
        0,
        "no document should remain unmatched once forgejo's declared alignment and erpnext's \
         undeclared fallback denote the same core:customer concept; got {}",
        plan.unmatched.len()
    );
}
