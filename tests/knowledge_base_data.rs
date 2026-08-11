//! `POST /companies/{slug}/knowledge-bases/{label}/wipe-and-resync` — criterion 2 of
//! contreforts/contreforts-workspace#20, through the real axum route.
//!
//! ## What each test is here to catch
//!
//! The refusal path matters more than the happy path: a wipe that refuses when it should have
//! run is an inconvenience, and a wipe that runs when it should have refused is unrecoverable —
//! there is no migration machinery by design (contreforts/contreforts-workspace#1 chose
//! drop-and-re-sync precisely to avoid `DELETE`/`INSERT` rewrites). So every refusal test here
//! asserts **two** things: the status, and that the instance's on-disk store still holds exactly
//! the triples it held before. Asserting only the status would pass for a route that wiped and
//! *then* refused.
//!
//! | test | mutation it catches |
//! |---|---|
//! | `a_confirmation_that_does_not_echo_the_knowledge_base_refuses_and_wipes_nothing` | dropping the confirmation check, or loosening it to a boolean/`contains`/case-insensitive match |
//! | `an_unknown_knowledge_base_is_a_404_and_wipes_nothing` | resolving the KG instance from the *path* rather than from a loaded `KnowledgeBaseConfig` — a route that wipes on a typo'd label |
//! | `a_wipe_clears_the_store_and_leaves_the_knowledge_base_definition_intact` | calling `remove_knowledge_base` (D9's other half) instead of `GraphStore::wipe`; and reporting `triples_removed` without actually wiping |
//! | `a_kind_a_declared_connector_does_not_declare_refuses_before_the_wipe` | doing the `EntityDeclarations` pass *after* the wipe, which is the exact hazard `contreforts-kg/src/entity_declarations.rs` asks phase G to inherit |
//! | `the_refusal_does_not_carry_the_connectors_token` | contreforts-config-api#53's defect, in the new surface — this route reads every connector's full field map, secrets included, to build connectors |
//! | `another_companys_knowledge_base_in_the_same_instance_refuses` | wiping a per-instance store while re-syncing one company, which destroys the other company's data with nothing left to rebuild it |
//!
//! ## Why the fixtures are seeded directly rather than through routes
//!
//! There is no HTTP route for `ConfigGraph::set_kg_instance` — `tests/guard_rejection_status.rs`
//! records the same finding and seeds the same way. `set_knowledge_base` is seeded directly too,
//! which skips the `knowledge-bases` route's vector-store precondition; that precondition is not
//! what any test here is about.
//!
//! ## The RocksDB lock
//!
//! An Oxigraph on-disk store takes an exclusive lock on its datadir, so a `GraphStore` handle
//! held by a test cannot coexist with the one the route opens. Every helper below opens, does
//! its one thing, and drops before returning — which is also why the handler drops its own
//! handle before responding.
//!
//! ## No live connector is contacted
//!
//! Nothing here reaches the network. The forgejo fixture points at `https://git.example.com`
//! and is only ever driven down paths that refuse **before** `pull_all` runs; the one successful
//! wipe is against a company with no constructible connector at all, so the re-sync pulls
//! nothing by construction. That is a deliberate limit and it is stated rather than hidden: the
//! "a real connector pulled real documents" half of criterion 2 needs a live deployment and is
//! not something a unit test can honestly claim.

mod common;

use std::path::Path;

use axum::Router;
use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use common::{TestHarness, harness, request, seed_company};

use contreforts_config::{ConfigGraph, ConfigStore, KgInstanceConfig, KnowledgeBaseConfig};
use contreforts_declaration::ConnectorDeclarations;
use contreforts_kg::GraphStore;
use oxigraph::model::{NamedNode, Term};

const SLUG: &str = "acme";
const KB: &str = "support";
/// A second knowledge base of the same company. See `fixture`.
const SIBLING_KB: &str = "analytics";
const INSTANCE: &str = "primary";
const PREFIX: &str = "https://contreforts.ds-labs.org/data/instance/primary/";
/// The value the forgejo fixture stores for its `contreforts:secret true` field. Asserted
/// *absent* from every response body — see `the_refusal_does_not_carry_the_connectors_token`.
const FORGEJO_TOKEN: &str = "forgejo-token-value-that-must-never-be-served";

/// A harness plus the tempdir backing the KG instance's on-disk store.
///
/// The tempdir is returned rather than kept inside [`TestHarness`] because the datadir has to be
/// nameable by the test: every assertion about "nothing was wiped" is a triple count taken
/// against that exact path.
struct Fixture {
    h: TestHarness,
    _kg_dir: tempfile::TempDir,
    datadir: std::path::PathBuf,
}

impl Fixture {
    fn router(&self) -> &Router {
        &self.h.router
    }

    fn config(&self) -> ConfigStore {
        self.h.state.service.store()
    }
}

/// One company, one registered KG instance with a real datadir, one knowledge base bound to it,
/// and `triples` triples already in the instance's store.
async fn fixture(triples: usize) -> Fixture {
    let h = harness();
    let kg_dir = tempfile::tempdir().expect("tempdir for the KG instance store");
    let datadir = kg_dir.path().join("kg-primary");

    seed_company(&h.router, SLUG).await;
    seed_instance(&h.state.service.store(), INSTANCE, PREFIX, &datadir);
    seed_kb(
        &h.state.service.store(),
        SLUG,
        KB,
        INSTANCE,
        &format!("{PREFIX}{KB}"),
    );
    // A sibling knowledge base of the same company. Nothing addresses it, and no test wipes it
    // -- it exists so that `SIBLING_KB` is a confirmation string that is *true of the company*
    // and still not the addressed knowledge base, which is the near miss the confirmation guard
    // has to refuse. Without it, that test could only try values no operator would type.
    seed_kb(
        &h.state.service.store(),
        SLUG,
        SIBLING_KB,
        INSTANCE,
        &format!("{PREFIX}{SIBLING_KB}"),
    );
    seed_triples(&datadir, triples);

    Fixture {
        h,
        _kg_dir: kg_dir,
        datadir,
    }
}

fn seed_instance(store: &ConfigStore, label: &str, iri_prefix: &str, datadir: &Path) {
    ConfigGraph::new(store, ConnectorDeclarations::none())
        .set_kg_instance(&KgInstanceConfig {
            label: label.to_string(),
            iri_prefix: iri_prefix.to_string(),
            datadir: Some(datadir.to_string_lossy().into_owned()),
        })
        .expect("registering the fixture KG instance succeeds");
}

fn seed_kb(store: &ConfigStore, company: &str, label: &str, instance: &str, graph: &str) {
    ConfigGraph::new(store, ConnectorDeclarations::none())
        .set_knowledge_base(
            company,
            &KnowledgeBaseConfig {
                label: label.to_string(),
                kg_instance_label: Some(instance.to_string()),
                graph: Some(graph.to_string()),
                vector_store_label: "primary-vs".to_string(),
            },
        )
        .expect("registering the fixture knowledge base succeeds");
}

/// Write `count` distinct triples into a named graph of the instance's store.
///
/// A **named** graph on purpose: `GraphStore::wipe` documents that it clears every named graph
/// and the default graph, and a fixture that only ever wrote the default graph could not tell a
/// full clear from `Store::clear_graph(DefaultGraph)`.
fn seed_triples(datadir: &Path, count: usize) {
    let store = GraphStore::open(datadir).expect("opening the fixture instance store");
    let predicate = NamedNode::new("https://example.org/fixture/p").expect("valid predicate IRI");
    let graph = NamedNode::new("https://example.org/fixture/graph").expect("valid graph IRI");
    let object = Term::NamedNode(NamedNode::new("https://example.org/fixture/o").expect("valid o"));
    for i in 0..count {
        let iri = format!("https://example.org/fixture/s/{i}");
        let subject = NamedNode::new(iri).expect("valid subject IRI");
        store
            .insert_in_named_graph(&subject, &predicate, &object, &graph)
            .expect("seeding a fixture triple succeeds");
    }
    // See this file's doc comment: the exclusive lock must be released before the route can open
    // the same datadir.
    drop(store);
}

fn triple_count(datadir: &Path) -> usize {
    let store = GraphStore::open(datadir).expect("re-opening the fixture instance store");
    let count = store
        .inner()
        .len()
        .expect("counting the fixture instance store");
    drop(store);
    count
}

fn wipe_url(company: &str, kb: &str) -> String {
    format!("/api/v1/companies/{company}/knowledge-bases/{kb}/wipe-and-resync")
}

async fn post_wipe(router: &Router, company: &str, kb: &str, body: Value) -> (StatusCode, Value) {
    request(router, Method::POST, &wipe_url(company, kb), Some(body)).await
}

fn error_of(body: &Value) -> String {
    body["error"]
        .as_str()
        .unwrap_or_else(|| panic!("every ApiError renders as {{\"error\": …}}; got {body}"))
        .to_string()
}

/// Configure a complete, SHACL-valid forgejo connector through the real value route.
///
/// forgejo is the connector this crate's product graph has always carried, it is constructible
/// through `contreforts_product::build`, and its declaration covers exactly `customer`,
/// `project` and `issue` — which is what makes `invoice` a real, on-disk declaration gap rather
/// than a synthetic one.
async fn seed_forgejo(router: &Router) {
    let (status, body) = request(
        router,
        Method::PUT,
        &format!("/api/v1/companies/{SLUG}/connector-values/forgejo/main"),
        Some(json!({
            "values": {
                "label": "main",
                "instanceUrl": "https://git.example.com",
                "token": FORGEJO_TOKEN,
            }
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "seeding the forgejo fixture must succeed; got {status} with {body}"
    );
}

// ── the refusals ─────────────────────────────────────────────────────────────

/// A confirmation that names something other than the addressed knowledge base is refused, the
/// refusal says what was expected, and the store is untouched.
#[tokio::test]
async fn a_confirmation_that_does_not_echo_the_knowledge_base_refuses_and_wipes_nothing() {
    let f = fixture(3).await;

    // "Support" is the near miss a real operator produces -- right knowledge base, wrong case.
    // A `eq_ignore_ascii_case` guard would accept it, which is why it is the value used here
    // rather than an obviously-unrelated string.
    let (status, body) = post_wipe(
        f.router(),
        SLUG,
        KB,
        json!({ "confirm": "Support", "kinds": ["customer"] }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a confirmation that does not echo the addressed knowledge base must be refused; got \
         {status} with {body}"
    );
    let message = error_of(&body);
    assert!(
        message.contains(KB),
        "the refusal must name the label that was expected, or an operator cannot act on it; \
         got: {message}"
    );
    assert_eq!(
        triple_count(&f.datadir),
        3,
        "a refused request must leave the instance's store exactly as it was -- if this is 0, \
         the route wiped first and refused afterwards, which is the failure this whole file \
         exists to catch"
    );
}

/// The confirmation must echo the **knowledge base**, not merely something true about the
/// request.
///
/// Added because a mutation survived the test above: widening the guard to
/// `confirm == kb_label || confirm == company_slug` passed the whole suite. That widening is not
/// hypothetical — the company slug is in the URL an operator just typed, so it is the single most
/// likely thing to reach for, and accepting it defeats the confirmation entirely: a company owns
/// several knowledge bases, so the dangerous case is not the wrong deployment but the **wrong KB
/// of the right company**.
///
/// The second value is the sharper one. `SIBLING_KB` is a real second knowledge base of the same
/// company, seeded by `fixture` for exactly this test, so it is a confirmation that is both
/// well-formed and true of the company — and it must still be refused, because it does not name
/// the knowledge base this request addresses.
#[tokio::test]
async fn a_confirmation_that_echoes_something_other_than_the_addressed_kb_is_refused() {
    for wrong in [SLUG, SIBLING_KB] {
        let f = fixture(3).await;
        let (status, body) = post_wipe(
            f.router(),
            SLUG,
            KB,
            json!({ "confirm": wrong, "kinds": ["customer"] }),
        )
        .await;

        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{wrong:?} is not the addressed knowledge base and must be refused; got {status} \
             with {body}"
        );
        assert_eq!(
            triple_count(&f.datadir),
            3,
            "{wrong:?} was refused but the store changed — the route wiped before it checked"
        );
    }
}

/// An unknown knowledge base is a `404`, and nothing is wiped.
///
/// The confirmation **matches the addressed label**, deliberately: with a mismatched
/// confirmation this test would pass for a route that never looked the knowledge base up at
/// all. Here the only possible reason to refuse is that `KnowledgeBaseConfig` does not exist.
#[tokio::test]
async fn an_unknown_knowledge_base_is_a_404_and_wipes_nothing() {
    let f = fixture(3).await;

    let (status, body) = post_wipe(
        f.router(),
        SLUG,
        "no-such-kb",
        json!({ "confirm": "no-such-kb", "kinds": ["customer"] }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "an unknown knowledge base must be a 404; got {status} with {body}"
    );
    assert_eq!(
        triple_count(&f.datadir),
        3,
        "a 404 must wipe nothing -- a route that resolved the KG instance from the URL rather \
         than from a loaded KnowledgeBaseConfig would have cleared this store on a typo"
    );
}

/// A kind that a *declared* connector does not declare is refused **before** the wipe.
///
/// This is the mitigation `contreforts-kg/src/entity_declarations.rs` asks phase G to inherit:
/// `EntityDeclarations::resolve` errors for a connector that declares some entity vocabulary but
/// not the kind in hand, `Indexer::index_document` propagates it, and it clears a subject before
/// it writes — so a run that discovers this *after* the wipe leaves a store that is neither the
/// old data nor the new, and re-running produces the same abort.
///
/// forgejo's real, on-disk `declaration.ttl` carries `contreforts:entityKind` for `customer`,
/// `project` and `issue` and nothing else, so `invoice` is a genuine gap rather than a fixture.
#[tokio::test]
async fn a_kind_a_declared_connector_does_not_declare_refuses_before_the_wipe() {
    let f = fixture(3).await;
    seed_forgejo(f.router()).await;

    let (status, body) = post_wipe(
        f.router(),
        SLUG,
        KB,
        json!({ "confirm": KB, "kinds": ["invoice"] }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a requested kind no configured connector can answer for must be refused; got {status} \
         with {body}"
    );
    let message = error_of(&body);
    assert!(
        message.contains("forgejo") && message.contains("invoice"),
        "the refusal must name the connector and the kind that could not be resolved; got: \
         {message}"
    );
    assert_eq!(
        triple_count(&f.datadir),
        3,
        "the declaration pass must run BEFORE the wipe -- if this is 0, the route wiped first \
         and discovered the gap afterwards, which is exactly the unrecoverable ordering \
         entity_declarations.rs warns about"
    );
}

/// The response never carries a connector's secret, on any path.
///
/// contreforts-config-api#53 is this crate's recorded instance of the defect. This route is the
/// shape that leaks by accident: it reads every configured connector's **full** stored field
/// map, secrets included, because `contreforts_product::build` cannot construct a connector
/// without its token.
///
/// The assertion is on the raw response text, not on a field: a leak that arrived through an
/// error message rather than through a named field is exactly what #53 was — the read path was
/// clean and the echo bypassed it.
#[tokio::test]
async fn the_refusal_does_not_carry_the_connectors_token() {
    let f = fixture(3).await;
    seed_forgejo(f.router()).await;

    let (_, body) = post_wipe(
        f.router(),
        SLUG,
        KB,
        json!({ "confirm": KB, "kinds": ["invoice"] }),
    )
    .await;

    let rendered = body.to_string();
    assert!(
        !rendered.contains(FORGEJO_TOKEN),
        "no response from this route may carry a connector's stored secret \
         (contreforts-config-api#53); the body was: {rendered}"
    );
}

/// Wiping an instance that also holds another **company's** knowledge base is a `409`, and
/// nothing is wiped.
///
/// One KG instance is one physical store and `GraphStore::wipe` clears all of it
/// (contreforts-workspace#58 D9 follow-up, ruling 2: wipe is per-instance), while the re-sync
/// this route runs is company-scoped — `Indexer` writes into
/// `namespaces::company_graph_iri(company_slug)`. Proceeding would destroy the other company's
/// data with nothing left to re-derive it from.
#[tokio::test]
async fn another_companys_knowledge_base_in_the_same_instance_refuses() {
    let f = fixture(3).await;
    seed_company(f.router(), "globex").await;
    seed_kb(
        &f.config(),
        "globex",
        "archive",
        INSTANCE,
        &format!("{PREFIX}archive"),
    );

    let (status, body) = post_wipe(
        f.router(),
        SLUG,
        KB,
        json!({ "confirm": KB, "kinds": ["customer"] }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "an instance shared with another company must refuse; got {status} with {body}"
    );
    let message = error_of(&body);
    assert!(
        message.contains("globex") && message.contains("archive"),
        "the refusal must name the other company and its knowledge base, so an operator knows \
         what would have been destroyed; got: {message}"
    );
    assert_eq!(triple_count(&f.datadir), 3, "a 409 must wipe nothing");
}

// ── the wipe itself ──────────────────────────────────────────────────────────

/// The happy path: the instance's store is really cleared, the report says so truthfully, and
/// the knowledge base **definition** is still there afterwards.
///
/// That last assertion is D9 (contreforts-workspace#58; #18 Q4, "wipe is not delete") through
/// the route. The mutation it catches is direct: a handler that called
/// `ConfigGraph::remove_knowledge_base` — the other half of D9, and the operation that *does*
/// remove the definition — would answer `204`/`200` here and then `404` on the read-back.
///
/// The company has no constructible connector, so `pull_all` pulls nothing and the store stays
/// empty. That is reported rather than refused, and the report has to say so: a wipe that
/// re-derives nothing is a legitimate way to empty a store deliberately, and pretending
/// otherwise would be the "absence presenting as success" this epic keeps paying for.
#[tokio::test]
async fn a_wipe_clears_the_store_and_leaves_the_knowledge_base_definition_intact() {
    let f = fixture(3).await;
    assert_eq!(
        triple_count(&f.datadir),
        3,
        "the fixture must actually have written triples, or the wipe below proves nothing"
    );

    let (status, body) = post_wipe(
        f.router(),
        SLUG,
        KB,
        json!({ "confirm": KB, "kinds": ["customer"] }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "a confirmed wipe of a resolvable knowledge base must succeed; got {status} with {body}"
    );
    assert_eq!(
        body["triples_removed"], 3,
        "the report must count what was actually there; got {body}"
    );
    assert_eq!(
        body["triples_after"], 0,
        "…and what is there now; got {body}"
    );
    assert_eq!(
        body["kg_instance"], INSTANCE,
        "the report must name the instance that was cleared, since the wipe is per-instance and \
         the address is per-knowledge-base; got {body}"
    );
    assert_eq!(
        body["entities_pulled"], 0,
        "no connector is configured, so nothing can have been pulled; got {body}"
    );
    assert!(
        !body["warnings"]
            .as_array()
            .expect("warnings is an array")
            .is_empty(),
        "a wipe that re-derived nothing must say so; got {body}"
    );

    assert_eq!(
        triple_count(&f.datadir),
        0,
        "the store must really be empty -- if this is still 3, the route reported \
         triples_removed without ever calling GraphStore::wipe"
    );

    // D9: the definition survives.
    let (status, kb) = request(
        f.router(),
        Method::GET,
        &format!("/api/v1/companies/{SLUG}/knowledge-bases/{KB}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "wipe is not delete (contreforts-workspace#58 D9): the KnowledgeBaseConfig must still \
         resolve after a wipe; got {status} with {kb}"
    );
    assert_eq!(kb["label"], KB);
    assert_eq!(
        kb["kg_instance_label"], INSTANCE,
        "…with its binding intact, not merely re-created empty; got {kb}"
    );
    assert_eq!(
        kb["vector_store_label"], "primary-vs",
        "…and its vector store binding, which nothing re-derives; got {kb}"
    );
}

// ── request shape ────────────────────────────────────────────────────────────

/// An empty `kinds` list is refused and wipes nothing.
///
/// There is no "all kinds" default and there cannot be one: `EntityKind` is an open newtype
/// since A4 (contreforts-core#11 Q1), so no complete enumeration exists. The mutation this
/// catches is defaulting to `EntityKind::CORE_TERMS`, which would both sync 15 kinds nobody
/// asked for and silently skip every term a connector declares for itself.
#[tokio::test]
async fn an_empty_kinds_list_refuses_and_wipes_nothing() {
    let f = fixture(3).await;

    let (status, body) =
        post_wipe(f.router(), SLUG, KB, json!({ "confirm": KB, "kinds": [] })).await;

    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "an empty kinds list makes this a bare wipe and must be refused; got {status} with \
         {body}"
    );
    assert_eq!(
        triple_count(&f.datadir),
        3,
        "a refused request wipes nothing"
    );
}
