//! RED for contreforts/contreforts-config-api#35: `assemble.rs`'s `assemble()` unions every
//! enabled connector's own `declaration.ttl`, but never `contreforts_declaration::CONCEPTS_TTL`
//! -- core's own canonical SKOS concept scheme (contreforts/contreforts-workspace#83, E2).
//!
//! Before #83, each real connector's `declaration.ttl` hand-restated a minimal `core:` stub
//! itself, so it rode into the union by accident. #83 (correctly) deleted those stubs, since
//! core now owns that definition -- but nothing replaced them in `contreforts-product`'s
//! assembled/persisted output. Empirically confirmed against the real, built
//! `contreforts_product::PRODUCT_GRAPH_TTL` (`--all-features`, forced rebuild): 5 triples have a
//! `core:` IRI as the OBJECT of `skos:exactMatch`/`skos:closeMatch`
//! (`core:customer`/`project`/`issue` from forgejo, `core:calendar`/`calendar-event` from o365),
//! and ZERO triples anywhere in that graph have any `core:` IRI as the SUBJECT -- every one of
//! those five alignment targets is a dangling reference: nothing asserts
//! `core:customer a skos:Concept` or its `skos:prefLabel` anywhere the assembled/persisted graph
//! actually reaches (this is also what `routes/graph.rs`'s raw SPARQL read route, and so the
//! web UI's config-graph explorer, sees).
//!
//! This file proves that against the real, on-disk `PRODUCT_GRAPH_TTL` this crate's own
//! `build.rs` assembles -- zero hand-copied Turtle, matching `tests/end_to_end.rs`'s own
//! precedent -- and pins the fix as: `assemble()` must union `CONCEPTS_TTL`'s parsed graph in
//! alongside the connectors' own graphs. `src/assemble.rs`'s own `#[cfg(test)]` module carries
//! the matching unit-level tests, including the two pre-existing zero-triple tests this issue
//! asks a deliberate decision on (renamed and re-asserted there, not here).
//!
//! ## The anti-dangling-reference invariant, kept generic
//!
//! `every_alignment_target_in_the_product_graph_resolves_to_a_definition` below does not
//! hardcode "5 dangling IRIs" or any connector's own alignment targets -- it scans the WHOLE
//! assembled graph for every `skos:exactMatch`/`skos:closeMatch` OBJECT and checks it also
//! appears as a NamedNode SUBJECT somewhere in that same graph, whichever connector(s)
//! contributed the reference. That is deliberate: contreforts/contreforts-config-api#35's own
//! text says a follow-up (E4) will add five more real `core:` alignments across the other
//! connectors, and this test must keep meaning the same thing once those land, not need
//! rewriting to know about them.
//!
//! Gated on `forgejo` and `o365` -- today's only two connectors whose real `declaration.ttl`
//! actually reference a `core:` concept (verified directly: `grep -n "core:"
//! crates/contreforts-connector-{gitlab,caldav,erpnext,pennylane,stalwart}/declaration.ttl`
//! shows only design-note prose, no `skos:exactMatch`/`closeMatch` triples) -- matching
//! `tests/entity_kind_resolution.rs`'s own gating idiom. Run with
//! `cargo test -p contreforts-product --features forgejo,o365` (or `--all-features`, which is
//! also what proves the crate reaches every one of its 7 connectors -- see
//! `crates/contreforts-config-api/product/build.rs`'s own `cargo:warning`).

#![cfg(all(feature = "forgejo", feature = "o365"))]

use std::collections::BTreeSet;

use oxigraph::io::{RdfFormat, RdfParser};
use oxigraph::model::{Graph, NamedNodeRef, NamedOrBlankNodeRef, TermRef, Triple};

const CORE_NS: &str = "https://contreforts.ds-labs.org/ontologies/core#";
const RDF_TYPE: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/1999/02/22-rdf-syntax-ns#type");
const SKOS_CONCEPT: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2004/02/skos/core#Concept");
const SKOS_CONCEPT_SCHEME: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2004/02/skos/core#ConceptScheme");
const SKOS_EXACT_MATCH: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2004/02/skos/core#exactMatch");
const SKOS_CLOSE_MATCH: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2004/02/skos/core#closeMatch");

/// The 15 `EntityKind::as_str()` values core's `concepts.ttl` defines one `skos:Concept` per
/// (`contreforts-core/declaration/tests/concepts.rs`'s own `EXPECTED_CORE_TERMS`, hand-written
/// there for the identical reason it is hand-written here -- this crate must not depend on
/// `contreforts-core` just to reach `EntityKind`, and even if it did, the point of this file is
/// to check the ASSEMBLED graph independently of that Rust<->Turtle coupling, which
/// `contreforts-kg/tests/core_concepts_coupling.rs` already owns).
const EXPECTED_CORE_TERMS: [&str; 15] = [
    "customer",
    "contact",
    "invoice",
    "company",
    "customer-group",
    "territory",
    "project",
    "issue",
    "item",
    "quotation",
    "meeting",
    "resolution",
    "calendar",
    "calendar-event",
    "interaction",
];

fn product_graph() -> Graph {
    let mut graph = Graph::new();
    for quad in RdfParser::from_format(RdfFormat::Turtle)
        .for_reader(contreforts_product::PRODUCT_GRAPH_TTL.as_bytes())
    {
        let quad = quad.expect("contreforts_product::PRODUCT_GRAPH_TTL must be valid Turtle");
        graph.insert(Triple::from(quad).as_ref());
    }
    graph
}

/// Every `skos:exactMatch`/`skos:closeMatch` OBJECT in `graph` that does not also appear as a
/// NamedNode SUBJECT somewhere in that same `graph` -- see this file's own module doc comment
/// for why this is written generically rather than against a hardcoded list of connectors or
/// IRIs.
fn dangling_alignment_targets(graph: &Graph) -> Vec<String> {
    let defined_subjects: BTreeSet<String> = graph
        .iter()
        .filter_map(|t| match t.subject {
            NamedOrBlankNodeRef::NamedNode(n) => Some(n.as_str().to_string()),
            _ => None,
        })
        .collect();

    graph
        .iter()
        .filter(|t| t.predicate == SKOS_EXACT_MATCH || t.predicate == SKOS_CLOSE_MATCH)
        .filter_map(|t| match t.object {
            TermRef::NamedNode(n) => Some(n.as_str().to_string()),
            _ => None,
        })
        .filter(|iri| !defined_subjects.contains(iri.as_str()))
        .collect()
}

#[test]
fn product_graph_contains_core_concepts_scheme_and_all_fifteen_concepts() {
    // contreforts/contreforts-config-api#35: pins the fix's minimum shape -- the assembled,
    // build-time `PRODUCT_GRAPH_TTL` (and, at runtime, whatever `ConfigStore::
    // reload_product_graph` loads into the persisted `PRODUCT_GRAPH` named graph from it) must
    // itself carry core:CoreConcepts's own scheme triple and a subject-position skos:Concept
    // definition for every one of the 15 concepts -- not just be reachable through some other
    // graph. Today `assemble()` never unions `CONCEPTS_TTL` in at all, so none of this is
    // present.
    let graph = product_graph();

    let scheme_subjects: BTreeSet<String> = graph
        .iter()
        .filter_map(|t| {
            let NamedOrBlankNodeRef::NamedNode(subject) = t.subject else {
                return None;
            };
            if t.predicate == RDF_TYPE
                && matches!(t.object, TermRef::NamedNode(n) if n == SKOS_CONCEPT_SCHEME)
            {
                Some(subject.as_str().to_string())
            } else {
                None
            }
        })
        .collect();
    assert!(
        scheme_subjects.contains(&format!("{CORE_NS}CoreConcepts")),
        "the assembled product graph must define core:CoreConcepts as a skos:ConceptScheme; \
         found scheme subject(s): {scheme_subjects:?}"
    );

    let mut missing = Vec::new();
    for local_name in EXPECTED_CORE_TERMS {
        let iri = format!("{CORE_NS}{local_name}");
        let subject = NamedNodeRef::new(&iri).expect("well-formed IRI");
        let is_defined = graph
            .objects_for_subject_predicate(subject, RDF_TYPE)
            .any(|term| matches!(term, TermRef::NamedNode(n) if n == SKOS_CONCEPT));
        if !is_defined {
            missing.push(local_name);
        }
    }
    assert!(
        missing.is_empty(),
        "the assembled product graph must define a subject-position skos:Concept for every one \
         of core's 15 concepts; missing (defined nowhere in the assembled graph): {missing:?}"
    );
}

#[test]
fn every_alignment_target_in_the_product_graph_resolves_to_a_definition() {
    // The test that would have caught contreforts/contreforts-config-api#35, run against the
    // real artifact the bug report itself inspected. Today this must fail, naming exactly the 5
    // dangling IRIs the issue's own empirical check found (core:customer/project/issue from
    // forgejo's real declaration.ttl, core:calendar/calendar-event from o365's) -- not merely
    // report a triple-count mismatch, since a count alone would not tell a reader which
    // reference is broken.
    let graph = product_graph();
    let dangling = dangling_alignment_targets(&graph);
    assert!(
        dangling.is_empty(),
        "every skos:exactMatch/closeMatch target in the assembled product graph must resolve \
         to a subject-position definition in that same graph -- dangling reference(s), defined \
         nowhere in PRODUCT_GRAPH_TTL: {dangling:?}. A user (or the web UI's config-graph \
         explorer, via routes/graph.rs's raw SPARQL read route) inspecting any of these IRIs \
         today finds it referenced and defined nowhere."
    );
}
