//! Parts 2 and 3 of contreforts/contreforts-config-api#4 (phase C item C3
//! of the bootstrap epic, contreforts/contreforts-workspace#20).
//!
//! A `build.rs` cannot call its own crate's library, so this file is
//! compiled twice, by two different `main`s:
//!   - `../build.rs`, via `#[path = "src/assemble.rs"] mod assemble;`
//!   - this crate's own `lib.rs`, via `mod assemble;`
//!
//! so the library's own tests (below, and `tests/`) exercise exactly the
//! code the build ran -- not a paraphrase of it kept in sync by hand. See
//! contreforts-core#14's `contreforts-declaration`, which this crate calls
//! into, for the precedent this pattern is borrowed from (that crate's
//! `build.rs`-callable requirement is *why* it exists as a separate crate
//! at all -- see its own `lib.rs` doc comment).
//!
//! Two entry points:
//!   - [`assemble`] -- Part 2: given `(crate_name, declaration_turtle)`
//!     pairs already known to have been contributed, validate each one
//!     through `contreforts_declaration::validate`, detect term collisions
//!     across all of them, and union the survivors into one product graph.
//!   - [`run`] -- Part 3: the completeness lints, which wrap `assemble`
//!     with the two existential checks SHACL cannot express on itself
//!     (contreforts/contreforts-workspace#28): a feature that is enabled
//!     but contributed nothing, and a product graph that ends up empty
//!     while something was supposed to be in it.
//!
//! Every failure from every check is collected, never short-circuited on
//! the first (Part 2 item 4) -- the aggregator is the one place that sees
//! every connector at once.

use std::collections::BTreeMap;
use std::fmt;

use contreforts_declaration::validate;
use oxigraph::io::{RdfFormat, RdfParser, RdfSerializer};
use oxigraph::model::{Graph, GraphNameRef, QuadRef, Triple};

/// The shared `core:` alignment-stub namespace (contreforts-declaration's
/// D2 lint, `crates/contreforts-core/declaration/src/lint/core_ns.rs`).
/// Every declaration is expected to reproduce the same handful of SKOS
/// stub triples under this namespace verbatim -- that is not a collision,
/// it is the carve-out D2 exists to allow. Collision detection below
/// excludes subjects under this namespace for that reason; everything
/// else a connector mints is expected to live in that connector's own
/// namespace, and two connectors minting the same term outside `core:` is
/// exactly the untruthfulness this crate exists to catch.
const CORE_NS: &str = "https://contreforts.ds-labs.org/ontologies/core#";

/// One thing that failed while assembling the product graph. Always
/// prefixed with the connector crate name it is about, so a build failure
/// is actionable without reading this issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssembleError(pub String);

impl fmt::Display for AssembleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// One connector that contributed to the assembled product graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contributor {
    /// The connector crate's package name, e.g.
    /// `"contreforts-connector-forgejo"`.
    pub crate_name: String,
    /// Short connector kind, e.g. `"forgejo"` -- `crate_name` with the
    /// `contreforts-connector-` prefix stripped, matching the `kind`
    /// string already used elsewhere in this workspace
    /// (`contreforts-kg`'s `config_graph.rs::connector_type()`), not
    /// invented here. Falls back to the full crate name if some future
    /// crate does not follow that naming convention, rather than
    /// panicking over what is presentation only.
    pub kind: String,
    /// `contreforts:category`'s value off the connector's own node shape,
    /// e.g. `Some("git-forge")`.
    pub category: Option<String>,
}

fn kind_from_crate_name(crate_name: &str) -> String {
    crate_name
        .strip_prefix("contreforts-connector-")
        .unwrap_or(crate_name)
        .to_string()
}

/// The assembled product graph: Part 2 item 3's "single serialized
/// artifact", plus the manifest of who contributed to it.
#[derive(Debug)]
pub struct Assembled {
    /// The union of every contributing declaration's graph, re-serialized
    /// as Turtle -- Part 4's runtime artifact, a plain `&'static str` once
    /// embedded, loadable into `contreforts-kg`'s oxigraph store with zero
    /// dependency on this crate or the connectors.
    pub graph_turtle: String,
    /// `graph_turtle`'s triple count, computed once here so callers don't
    /// have to re-parse it just to report it.
    pub triple_count: usize,
    pub contributors: Vec<Contributor>,
}

fn read_graph(turtle: &str) -> Result<Graph, String> {
    let mut graph = Graph::new();
    for quad in RdfParser::from_format(RdfFormat::Turtle).for_reader(turtle.as_bytes()) {
        let quad = quad.map_err(|e| e.to_string())?;
        let triple = Triple::from(quad);
        graph.insert(triple.as_ref());
    }
    Ok(graph)
}

fn serialize_turtle(graph: &Graph) -> Result<String, String> {
    let mut serializer = RdfSerializer::from_format(RdfFormat::Turtle).for_writer(Vec::new());
    for triple in graph.iter() {
        let quad = QuadRef::new(
            triple.subject,
            triple.predicate,
            triple.object,
            GraphNameRef::DefaultGraph,
        );
        serializer.serialize_quad(quad).map_err(|e| e.to_string())?;
    }
    let bytes = serializer.finish().map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// Part 2 item 2: two connectors declaring the same term is a build
/// failure naming both crates and the term.
///
/// A "term" here is any RDF subject IRI a declaration's graph asserts a
/// triple about, outside the shared `core:` alignment-stub carve-out
/// (`CORE_NS`, above). Real declarations already namespace their own
/// vocabulary per D2 (`forgejo:`, `o365:`, ...), so in the ordinary case
/// this never fires; it exists for exactly the case D2 does not cover --
/// two connectors that, by bug or copy-paste, mint the identical IRI.
fn detect_collisions(graphs: &[(String, Graph)]) -> Vec<AssembleError> {
    let mut owners: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (crate_name, graph) in graphs {
        let mut subjects_seen = std::collections::BTreeSet::new();
        for triple in graph.iter() {
            if let oxigraph::model::NamedOrBlankNodeRef::NamedNode(subject) = triple.subject {
                let iri = subject.as_str();
                if iri.starts_with(CORE_NS) {
                    continue;
                }
                subjects_seen.insert(iri.to_string());
            }
        }
        for subject in subjects_seen {
            owners.entry(subject).or_default().push(crate_name.clone());
        }
    }

    owners
        .into_iter()
        .filter(|(_, crates)| crates.len() > 1)
        .map(|(term, crates)| {
            AssembleError(format!(
                "term collision: <{term}> is declared by more than one connector ({}) -- \
                 each connector must mint its own terms in its own namespace (D2)",
                crates.join(", ")
            ))
        })
        .collect()
}

/// Part 2: validate every `(crate_name, declaration_turtle)` pair,
/// detect term collisions across all of them, and union the survivors
/// into a single product graph. Every failure is collected and returned
/// together -- this does not stop at the first (item 4).
pub fn assemble(declarations: &[(String, String)]) -> Result<Assembled, Vec<AssembleError>> {
    let mut errors = Vec::new();
    let mut graphs: Vec<(String, Graph)> = Vec::new();
    let mut contributors = Vec::new();

    for (crate_name, turtle) in declarations {
        match validate(turtle) {
            Ok(declaration) => match read_graph(turtle) {
                Ok(graph) => {
                    contributors.push(Contributor {
                        crate_name: crate_name.clone(),
                        kind: kind_from_crate_name(crate_name),
                        category: declaration.category.clone(),
                    });
                    graphs.push((crate_name.clone(), graph));
                }
                Err(e) => errors.push(AssembleError(format!(
                    "{crate_name}: declaration passed contreforts-declaration::validate but \
                     could not be re-parsed for assembly -- this is a bug in \
                     contreforts-product, not in {crate_name}: {e}"
                ))),
            },
            Err(violations) => {
                for violation in violations.iter() {
                    errors.push(AssembleError(format!("{crate_name}: {violation}")));
                }
            }
        }
    }

    errors.extend(detect_collisions(&graphs));

    if !errors.is_empty() {
        return Err(errors);
    }

    let mut union = Graph::new();
    for (_, graph) in &graphs {
        for triple in graph.iter() {
            union.insert(triple);
        }
    }

    let triple_count = union.len();
    let graph_turtle = serialize_turtle(&union).map_err(|e| {
        vec![AssembleError(format!(
            "failed to serialize product graph: {e}"
        ))]
    })?;

    Ok(Assembled {
        graph_turtle,
        triple_count,
        contributors,
    })
}

/// One connector's raw, build-time-observed state, as `build.rs` reads it
/// from the environment -- before Part 2's validation has run on
/// anything. `enabled`/`declaration_turtle` are kept apart deliberately
/// (rather than collapsing to `Option<(String, bool)>` or similar) because
/// the whole point of [`run`]'s Part 3 checks is that these two can
/// disagree, and that disagreement is the bug the checks exist to catch.
pub struct FeatureInput {
    /// The connector crate's package name.
    pub crate_name: String,
    /// Whether `CARGO_FEATURE_<X>` was set for this connector's Cargo
    /// feature.
    pub enabled: bool,
    /// The declaration's Turtle content, already read from the path
    /// `DEP_<LINKS>_TTL_PATH` pointed at -- `None` when that env var was
    /// absent. For a *disabled* connector this is always `None` and that
    /// is correct: its build script never ran, so the var never existed
    /// (contreforts/contreforts-workspace#22). For an *enabled* connector
    /// it should always be `Some`; `None` here is precisely the
    /// regression Part 3's first completeness lint exists to catch (the
    /// connector lost its `links` key or its `build.rs`).
    pub declaration_turtle: Option<String>,
}

/// Part 3's first completeness lint: an enabled feature that contributed
/// nothing is a build failure naming the connector, not a warning.
fn check_feature_completeness(inputs: &[FeatureInput]) -> Vec<AssembleError> {
    inputs
        .iter()
        .filter(|i| i.enabled && i.declaration_turtle.is_none())
        .map(|i| {
            AssembleError(format!(
                "{}: the connector's Cargo feature is enabled, but no DEP_<LINKS>_TTL_PATH \
                 env var was seen for it -- its build.rs did not run, or lost its `links` key. \
                 The product graph cannot be truthful about a connector it cannot see; \
                 this must fail, not silently under-report.",
                i.crate_name
            ))
        })
        .collect()
}

/// Part 3's second completeness lint: an empty product graph is a build
/// failure unless *no* connector feature is enabled at all -- that must
/// be a deliberate, explicit configuration, not an accident (e.g. a bug
/// in the assembly loop itself that drops every contribution despite each
/// one validating cleanly on its own -- a different failure mode than the
/// per-connector check above, which [`check_feature_completeness`]
/// already covers).
fn check_graph_not_vacuously_empty(
    any_enabled: bool,
    triple_count: usize,
) -> Option<AssembleError> {
    if any_enabled && triple_count == 0 {
        Some(AssembleError(
            "the product graph is empty, but at least one connector feature is enabled -- \
             an enabled connector must contribute something, or the feature must be off. \
             A silently empty product graph with features on is exactly the untruthfulness \
             this crate exists to prevent."
                .to_string(),
        ))
    } else {
        None
    }
}

/// Part 3, wrapping Part 2: runs both completeness lints around
/// [`assemble`], reporting every failure -- missing declarations,
/// validation/collision failures from `assemble`, and (in principle,
/// though `assemble`'s own validation makes it unreachable via this
/// entry point today -- see `check_graph_not_vacuously_empty`'s own doc
/// comment) a vacuously empty result -- together rather than stopping at
/// the first.
pub fn run(inputs: &[FeatureInput]) -> Result<Assembled, Vec<AssembleError>> {
    let mut errors = check_feature_completeness(inputs);

    let declarations: Vec<(String, String)> = inputs
        .iter()
        .filter(|i| i.enabled)
        .filter_map(|i| {
            i.declaration_turtle
                .clone()
                .map(|ttl| (i.crate_name.clone(), ttl))
        })
        .collect();

    let any_enabled = inputs.iter().any(|i| i.enabled);

    match assemble(&declarations) {
        Ok(assembled) => {
            if let Some(e) = check_graph_not_vacuously_empty(any_enabled, assembled.triple_count) {
                errors.push(e);
            }
            if errors.is_empty() {
                Ok(assembled)
            } else {
                Err(errors)
            }
        }
        Err(assemble_errors) => {
            errors.extend(assemble_errors);
            Err(errors)
        }
    }
}

/// Renders the `$OUT_DIR/generated.rs` `build.rs` writes: the
/// `include_str!` of the serialized product graph plus the `CONTRIBUTORS`
/// manifest, as literal Rust source `lib.rs` `include!`s. Kept here,
/// alongside the rest of the assembly logic, so it is unit-testable too --
/// `build.rs` only supplies the filesystem path.
pub fn render_generated_rs(assembled: &Assembled, graph_ttl_path: &str) -> String {
    let mut contributors_rs = String::new();
    for c in &assembled.contributors {
        let category_rs = match &c.category {
            Some(cat) => format!("Some({cat:?})"),
            None => "None".to_string(),
        };
        contributors_rs.push_str(&format!(
            "    crate::ContributorInfo {{ crate_name: {:?}, kind: {:?}, category: {} }},\n",
            c.crate_name, c.kind, category_rs
        ));
    }

    format!(
        "// Generated by build.rs -- see src/assemble.rs. \
         contreforts/contreforts-config-api#4.\n\
         \n\
         /// The union of every enabled, validated, collision-free connector \
         declaration, as Turtle. Loadable into any store (e.g. \
         `contreforts-kg`'s oxigraph) with zero dependency on this crate.\n\
         pub const PRODUCT_GRAPH_TTL: &str = include_str!({graph_ttl_path:?});\n\
         \n\
         /// `PRODUCT_GRAPH_TTL`'s triple count, computed once at build time.\n\
         pub const PRODUCT_GRAPH_TRIPLE_COUNT: usize = {};\n\
         \n\
         /// Which connectors contributed to `PRODUCT_GRAPH_TTL`, and their kind/category.\n\
         pub const CONTRIBUTORS: &[crate::ContributorInfo] = &[\n{contributors_rs}];\n",
        assembled.triple_count
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Two independently-valid synthetic connector declarations, mirroring
    // contreforts-declaration's own synthetic-minimal-declaration.ttl
    // fixture (tests/fixtures in that crate) closely enough to pass
    // meta-shapes + D14 on their own. Neither is a real connector.
    const SYNTH_A: &str = r#"
        @prefix sh:           <http://www.w3.org/ns/shacl#> .
        @prefix xsd:          <http://www.w3.org/2001/XMLSchema#> .
        @prefix contreforts:  <https://contreforts.ds-labs.org/ontologies/declaration#> .
        @prefix a:            <https://contreforts.ds-labs.org/ontologies/synth-a#> .

        a:ConnectorAShape a sh:NodeShape ;
            sh:targetClass a:ConnectorA ;
            contreforts:category "test-only" ;
            sh:property [
                sh:path a:label ;
                sh:name "Label" ;
                sh:datatype xsd:string ;
                sh:minCount 1 ;
                sh:maxCount 1 ;
                sh:order 1 ;
            ] .
    "#;

    const SYNTH_B: &str = r#"
        @prefix sh:           <http://www.w3.org/ns/shacl#> .
        @prefix xsd:          <http://www.w3.org/2001/XMLSchema#> .
        @prefix contreforts:  <https://contreforts.ds-labs.org/ontologies/declaration#> .
        @prefix b:            <https://contreforts.ds-labs.org/ontologies/synth-b#> .

        b:ConnectorBShape a sh:NodeShape ;
            sh:targetClass b:ConnectorB ;
            contreforts:category "test-only" ;
            sh:property [
                sh:path b:label ;
                sh:name "Label" ;
                sh:datatype xsd:string ;
                sh:minCount 1 ;
                sh:maxCount 1 ;
                sh:order 1 ;
            ] .
    "#;

    // Same two declarations, but each ALSO mints an identical term outside
    // its own namespace -- the copy-paste-style bug D2's core: carve-out
    // does not, and is not meant to, catch (this is not core:-namespaced).
    const SYNTH_A_COLLIDING: &str = r#"
        @prefix sh:           <http://www.w3.org/ns/shacl#> .
        @prefix xsd:          <http://www.w3.org/2001/XMLSchema#> .
        @prefix rdf:          <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
        @prefix contreforts:  <https://contreforts.ds-labs.org/ontologies/declaration#> .
        @prefix a:            <https://contreforts.ds-labs.org/ontologies/synth-a#> .
        @prefix shared:       <https://contreforts.ds-labs.org/ontologies/shared-test#> .

        a:ConnectorAShape a sh:NodeShape ;
            sh:targetClass a:ConnectorA ;
            contreforts:category "test-only" ;
            sh:property [
                sh:path a:label ;
                sh:name "Label" ;
                sh:datatype xsd:string ;
                sh:minCount 1 ;
                sh:maxCount 1 ;
                sh:order 1 ;
            ] .

        shared:DuplicateTerm a rdf:Property .
    "#;

    const SYNTH_B_COLLIDING: &str = r#"
        @prefix sh:           <http://www.w3.org/ns/shacl#> .
        @prefix xsd:          <http://www.w3.org/2001/XMLSchema#> .
        @prefix rdf:          <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
        @prefix contreforts:  <https://contreforts.ds-labs.org/ontologies/declaration#> .
        @prefix b:            <https://contreforts.ds-labs.org/ontologies/synth-b#> .
        @prefix shared:       <https://contreforts.ds-labs.org/ontologies/shared-test#> .

        b:ConnectorBShape a sh:NodeShape ;
            sh:targetClass b:ConnectorB ;
            contreforts:category "test-only" ;
            sh:property [
                sh:path b:label ;
                sh:name "Label" ;
                sh:datatype xsd:string ;
                sh:minCount 1 ;
                sh:maxCount 1 ;
                sh:order 1 ;
            ] .

        shared:DuplicateTerm a rdf:Property .
    "#;

    #[test]
    fn two_non_colliding_declarations_assemble_cleanly() {
        let declarations = vec![
            ("synth-a".to_string(), SYNTH_A.to_string()),
            ("synth-b".to_string(), SYNTH_B.to_string()),
        ];
        let assembled = assemble(&declarations).unwrap_or_else(|e| {
            panic!(
                "two independently-valid, non-colliding declarations must assemble; got: {:?}",
                e
            )
        });
        assert_eq!(assembled.contributors.len(), 2);
        assert!(assembled.triple_count > 0);
        assert!(assembled.graph_turtle.contains("synth-a"));
        assert!(assembled.graph_turtle.contains("synth-b"));
    }

    #[test]
    fn colliding_declarations_are_rejected_naming_both_crates_and_the_term() {
        // The single most important test in this crate: without
        // `detect_collisions`, two connectors minting the identical term
        // would union silently -- assemble() would succeed, and the
        // resulting product graph would misattribute one connector's
        // triples about `shared:DuplicateTerm` to look like the other's,
        // or simply hide that two connectors both claim to own it. This
        // test fails if `detect_collisions` is deleted or never called.
        let declarations = vec![
            ("synth-a".to_string(), SYNTH_A_COLLIDING.to_string()),
            ("synth-b".to_string(), SYNTH_B_COLLIDING.to_string()),
        ];
        let result = assemble(&declarations);
        assert!(
            result.is_err(),
            "two declarations sharing a term must be rejected"
        );
        let errors = result.unwrap_err();
        let rendered = errors
            .iter()
            .map(|e| e.0.clone())
            .collect::<Vec<_>>()
            .join("\n");

        assert!(
            rendered.contains("synth-a") && rendered.contains("synth-b"),
            "collision message must name both crates; got:\n{rendered}"
        );
        assert!(
            rendered.contains("shared-test#DuplicateTerm"),
            "collision message must name the colliding term; got:\n{rendered}"
        );

        println!("collision-failure message:\n{rendered}");
    }

    #[test]
    fn empty_declaration_set_assembles_to_an_empty_graph() {
        // The disabled-connector case: zero contributions is correct and
        // must succeed, not fail -- distinguished from the "enabled but
        // silent" case entirely by `run`'s completeness checks, not by
        // `assemble` itself (`assemble` has no notion of "enabled" at
        // all -- see `run`'s own tests below).
        let assembled = assemble(&[]).expect("an empty declaration set must assemble cleanly");
        assert_eq!(assembled.triple_count, 0);
        assert!(assembled.contributors.is_empty());
    }

    #[test]
    fn a_single_malformed_declaration_is_rejected_and_named() {
        let declarations = vec![("synth-a".to_string(), "not valid turtle {{{".to_string())];
        let result = assemble(&declarations);
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert!(errors.iter().any(|e| e.0.contains("synth-a")));
    }

    #[test]
    fn all_failures_are_reported_not_just_the_first() {
        // Two independently-broken declarations plus a term collision
        // between two more: every one of those distinct problems must
        // show up, not just the first one encountered.
        let declarations = vec![
            ("broken-1".to_string(), "not valid turtle {{{".to_string()),
            (
                "broken-2".to_string(),
                "also not valid turtle }}}".to_string(),
            ),
            ("synth-a".to_string(), SYNTH_A_COLLIDING.to_string()),
            ("synth-b".to_string(), SYNTH_B_COLLIDING.to_string()),
        ];
        let errors = assemble(&declarations).unwrap_err();
        let rendered = errors
            .iter()
            .map(|e| e.0.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("broken-1"));
        assert!(rendered.contains("broken-2"));
        assert!(rendered.contains("shared-test#DuplicateTerm"));
    }

    #[test]
    fn disabled_connector_contributing_nothing_succeeds() {
        let inputs = vec![FeatureInput {
            crate_name: "contreforts-connector-forgejo".to_string(),
            enabled: false,
            declaration_turtle: None,
        }];
        let assembled = run(&inputs).expect("a disabled connector must not fail the build");
        assert_eq!(assembled.triple_count, 0);
        assert!(assembled.contributors.is_empty());
    }

    #[test]
    fn enabled_connector_missing_its_declaration_fails_naming_the_connector() {
        // Proves Part 3's first completeness lint: CARGO_FEATURE_<X> set,
        // DEP_<LINKS>_TTL_PATH absent (the connector lost its `links` key
        // or its build.rs, but still compiles).
        let inputs = vec![FeatureInput {
            crate_name: "contreforts-connector-forgejo".to_string(),
            enabled: true,
            declaration_turtle: None,
        }];
        let errors = run(&inputs).expect_err(
            "an enabled feature whose DEP_<LINKS>_TTL_PATH is absent must fail the build",
        );
        assert!(
            errors
                .iter()
                .any(|e| e.0.contains("contreforts-connector-forgejo")),
            "failure must name the connector; got: {errors:?}"
        );
    }

    #[test]
    fn enabled_connector_with_a_declaration_succeeds() {
        let inputs = vec![FeatureInput {
            crate_name: "synth-a".to_string(),
            enabled: true,
            declaration_turtle: Some(SYNTH_A.to_string()),
        }];
        let assembled = run(&inputs).unwrap();
        assert_eq!(assembled.contributors.len(), 1);
        assert_eq!(assembled.contributors[0].kind, "synth-a");
        assert_eq!(
            assembled.contributors[0].category.as_deref(),
            Some("test-only")
        );
    }

    #[test]
    fn check_graph_not_vacuously_empty_fires_only_when_something_should_be_there() {
        assert!(check_graph_not_vacuously_empty(true, 0).is_some());
        assert!(check_graph_not_vacuously_empty(false, 0).is_none());
        assert!(check_graph_not_vacuously_empty(true, 5).is_none());
    }

    #[test]
    fn render_generated_rs_embeds_the_graph_path_and_manifest() {
        let assembled = Assembled {
            graph_turtle: "<urn:s> <urn:p> <urn:o> .".to_string(),
            triple_count: 1,
            contributors: vec![Contributor {
                crate_name: "contreforts-connector-forgejo".to_string(),
                kind: "forgejo".to_string(),
                category: Some("git-forge".to_string()),
            }],
        };
        let rendered = render_generated_rs(&assembled, "/tmp/out/product-graph.ttl");
        assert!(rendered.contains("include_str!"));
        assert!(rendered.contains("/tmp/out/product-graph.ttl"));
        assert!(rendered.contains("PRODUCT_GRAPH_TRIPLE_COUNT: usize = 1"));
        assert!(rendered.contains("contreforts-connector-forgejo"));
        assert!(rendered.contains(r#"kind: "forgejo""#));
        assert!(rendered.contains(r#"category: Some("git-forge")"#));
    }
}
