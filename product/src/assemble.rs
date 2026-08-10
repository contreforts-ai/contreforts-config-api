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
    /// `(declared local field name, contreforts:configField target)` pairs
    /// -- see `crate::ContributorInfo::config_fields`, which this becomes
    /// verbatim once rendered (Part 1 of contreforts/contreforts-config-api#9).
    /// Built from `Declaration::properties` below: every property carrying
    /// a `contreforts:configField` annotation contributes one pair, keyed
    /// by its `sh:path`'s local name -- the same short name a config-graph
    /// field map already uses. A property with no annotation contributes
    /// nothing, deliberately: identity and platform-stored fields (e.g.
    /// forgejo's `label`, `groupMapping`) must never reach a runtime
    /// config, and not appearing in this list is how that is enforced
    /// (registry.rs's generic builder only ever reads this list).
    pub config_fields: Vec<(String, String)>,
}

/// Contributors whose crate name does not carry the `contreforts-connector-`
/// prefix, and what kind they are.
///
/// A **statement**, not an inference, for the same reason `DECLARATION_ONLY_KINDS`
/// is one: the alternative is teaching `kind_from_crate_name` a second pattern
/// (`contreforts-<kind>-generator`, say), and a pattern silently produces a *wrong*
/// kind for the next crate that nearly matches it, where a missing table entry
/// produces a loud one. The kind on the right is the string
/// `contreforts-config`'s own descriptor uses -- it is what addresses the connector
/// on `/connector-values/{kind}`, so getting it wrong is not a naming preference.
///
/// contreforts/contreforts-workspace#92: `contreforts-visio-generator` is the first
/// entry. It is a service crate that happens to publish a declaration, not a
/// connector crate, so it never had the prefix to strip.
const KIND_BY_CRATE_NAME: &[(&str, &str)] = &[("contreforts-visio-generator", "visio")];

fn kind_from_crate_name(crate_name: &str) -> String {
    if let Some((_, kind)) = KIND_BY_CRATE_NAME
        .iter()
        .find(|(name, _)| *name == crate_name)
    {
        return (*kind).to_string();
    }
    crate_name
        .strip_prefix("contreforts-connector-")
        .unwrap_or(crate_name)
        .to_string()
}

/// A property shape's `sh:path`'s local name -- the part after the last `#`
/// (or `/`, for a path shaped without one), matching how
/// `contreforts-kg`'s field maps and this crate's own declaration files key
/// their rows (e.g. `https://.../ontologies/forgejo#instanceUrl` ->
/// `"instanceUrl"`). Falls back to the whole IRI on the (never seen in a
/// real declaration) case where neither separator appears, rather than
/// producing an empty string.
fn local_name(iri: &str) -> String {
    iri.rsplit(['#', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(iri)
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
                    let config_fields = declaration
                        .properties
                        .iter()
                        .filter_map(|p| {
                            p.config_field
                                .as_ref()
                                .map(|cf| (local_name(&p.path), cf.clone()))
                        })
                        .collect();
                    contributors.push(Contributor {
                        crate_name: crate_name.clone(),
                        kind: kind_from_crate_name(crate_name),
                        category: declaration.category.clone(),
                        config_fields,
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

    // contreforts/contreforts-config-api#35: core's own canonical SKOS concept scheme is
    // unioned in unconditionally -- not just when a connector contributes something, and
    // not just when a connector's own alignment references it. Before
    // contreforts/contreforts-workspace#83, each connector's declaration.ttl hand-restated
    // a core: stub, so it rode into this union by accident; #83 (correctly) deleted those
    // stubs since core now owns that definition, but nothing replaced them here, leaving
    // every core: alignment target (skos:exactMatch/closeMatch) a dangling reference in the
    // assembled/persisted product graph. Core's vocabulary is core's own, not a function of
    // which connectors happen to be enabled -- see this issue's own text, and the two
    // `assemble.rs` tests this decision settles
    // (`empty_declaration_set_assembles_to_the_core_concepts_scheme_alone` and
    // `disabled_connector_contributing_nothing_still_unions_core_concepts`).
    let concepts_graph = read_graph(contreforts_declaration::CONCEPTS_TTL).map_err(|e| {
        vec![AssembleError(format!(
            "contreforts_declaration::CONCEPTS_TTL failed to parse -- this is a bug in \
             contreforts-declaration, not in any connector: {e}"
        ))]
    })?;

    let mut union = Graph::new();
    for triple in concepts_graph.iter() {
        union.insert(triple);
    }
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

/// Kinds this crate **positively states** have no registry builder --
/// contreforts/contreforts-config-api#11, replacing the strict set-equality invariant
/// design decision 3 used to assert in `registry.rs` (see that module's own doc
/// comment for the full story). A contributor's configuration is stored in the
/// product graph through its `Declaration`; whether some Rust crate can build a
/// `Box<dyn ContrefortsConnector>` from it is a fact about *this* crate's wiring, not
/// about the declaration, so it lives here rather than in `declaration.ttl` (the
/// issue is explicit that this must not become a fifth vocabulary term).
///
/// This is a **statement**, never an **inference**: a kind is declaration-only only
/// because it is listed here, not because `registry::KNOWN_KINDS`/`real_builders`
/// happens to have no entry for it. That is the whole point -- a kind simply
/// forgotten from `real_builders()` and a kind that legitimately has no builder must
/// stay distinguishable, and `registry::check_registry_and_contributors_agree` is
/// what enforces it in both directions (a contributor missing from both this list and
/// the registry fails; a kind listed here that *does* have a registry builder anyway
/// also fails, as a direct contradiction).
///
/// `"stalwart"` is the first entry (contreforts/contreforts-config-api#17):
/// `contreforts-connector-stalwart` has a `ConnectorDescriptor` in `contreforts-kg`
/// (so its config is validated and stored like any other) but implements no
/// `ContrefortsConnector` at all, and depends on `contreforts-kg`, so this crate
/// could not construct one even if the trait existed. `forgejo`, the only other
/// connector with a declaration, is constructible and does not belong here.
///
/// `"visio"` is the second (contreforts/contreforts-workspace#92), and it is
/// declaration-only for a stronger reason than stalwart's: it is not a connector at
/// all. `contreforts-visio-generator` is an HTTP service that mints Element Call
/// meeting URLs; it pulls nothing and produces no documents, so there is no
/// `ContrefortsConnector` for it to implement and never will be. It contributes a
/// declaration purely so its *configuration* has a generated form instead of a
/// hand-written one -- which is what let the last connector-name branch leave
/// `contreforts-config-webui` and closed phase F's acceptance criterion
/// (contreforts/contreforts-workspace#60).
/// `"ciso-assistant"` is the third (contreforts/contreforts-workspace#3). Its configuration IS
/// storable — contreforts/contreforts-kg#7 gave it a `ConnectorDescriptor` — but it implements
/// no `ContrefortsConnector` yet, so this crate cannot build one. That is exactly the
/// distinction this list exists to make: declared and stored is not the same as constructible,
/// and inferring one from the other is what makes a forgotten builder look deliberate.
pub(crate) const DECLARATION_ONLY_KINDS: &[&str] =
    &["stalwart", "visio", "ciso-assistant", "text-mirror"];

/// Part 3's third completeness lint (contreforts/contreforts-config-api#9, narrowed by
/// #11): closes the gap contreforts-core#16's own D15 rule 2 narrowing left open
/// (`contreforts-declaration`'s `lint/config_field.rs`) -- a declaration that never
/// uses `contreforts:configField` at all is exempt from every D15 check there,
/// because rule 2 only fires on a node shape that already uses the term somewhere.
/// That is harmless as long as every connector's adapter is hand-written (today's
/// state before #9), but stops being harmless the moment a *generic* adapter
/// (`registry.rs`'s `build_generic`) reads the annotations mechanically: a
/// constructible connector naming zero `configField`s would build a config from an
/// empty field map and report success -- absence presenting as success, same failure
/// mode as every other build-time check in this crate.
///
/// **Narrowed to constructible kinds only (contreforts/contreforts-config-api#11).**
/// #9's original justification -- "would build an empty config from any field map and
/// report success" -- is about `registry.rs`'s generic builder, and a declaration-only
/// contributor has no registry path at all: nothing ever calls `build_generic` for it,
/// so there is no empty-config build to prevent. Naming zero `configField`s is exactly
/// what "this component's stored configuration has no runtime-config surface this
/// crate constructs" looks like for a declaration-only kind, and is not a defect.
/// `declaration_only_kinds` (in practice, [`DECLARATION_ONLY_KINDS`]) is threaded
/// through as a parameter rather than read as the module-level const directly, the
/// same way [`resolve`](crate::registry) takes its tables as parameters -- so the
/// narrowing itself can be exercised with synthetic kinds in tests, without needing a
/// real declaration-only connector to exist yet.
fn check_every_contributor_names_a_config_field(
    contributors: &[Contributor],
    declaration_only_kinds: &[&str],
) -> Vec<AssembleError> {
    contributors
        .iter()
        .filter(|c| c.config_fields.is_empty())
        .filter(|c| !declaration_only_kinds.contains(&c.kind.as_str()))
        .map(|c| {
            AssembleError(format!(
                "{}: connector kind \"{}\" is wired into the product graph as \
                 constructible (it is not listed in DECLARATION_ONLY_KINDS), but its \
                 declaration names zero contreforts:configField properties -- a \
                 constructible connector with no declared runtime-config surface would \
                 build an empty config from any field map and report success. Annotate \
                 at least one property with contreforts:configField, do not enable this \
                 connector's feature, or -- if it truly has no registry builder by \
                 design -- declare it in DECLARATION_ONLY_KINDS.",
                c.crate_name, c.kind
            ))
        })
        .collect()
}

/// Part 3, wrapping Part 2: runs all three completeness lints around
/// [`assemble`], reporting every failure -- missing declarations,
/// validation/collision failures from `assemble`, a wired kind naming no
/// `configField`, and (in principle, though `assemble`'s own validation
/// makes it unreachable via this entry point today -- see
/// `check_graph_not_vacuously_empty`'s own doc comment) a vacuously empty
/// result -- together rather than stopping at the first.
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
            errors.extend(check_every_contributor_names_a_config_field(
                &assembled.contributors,
                DECLARATION_ONLY_KINDS,
            ));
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

/// Renders a collected list of failures as one numbered, `panic!`-ready
/// message (contreforts/contreforts-config-api#41, phase F item W5).
///
/// This numbering used to be written inline inside `build.rs`'s `fn main()`,
/// where nothing could test it -- `build.rs` is compiled into neither the
/// library nor any test target (see this file's doc comment for why the
/// testable logic lives here instead). W5 adds a *second* failure path to
/// `build.rs` (the form-schema digest), and two hand-rolled copies of the
/// same numbering is exactly how the two drift apart, so the renderer moves
/// here, into the source `build.rs` and `lib.rs` both compile, and
/// `build.rs` calls it for both paths.
///
/// The output, exactly -- and byte-for-byte what `build.rs` printed for the
/// assembly path before the extraction:
///
/// ```text
/// contreforts-product: {what} -- {N} failure(s):
///   1. {first}
///   2. {second}
/// ```
///
/// No trailing newline. `what` is supplied by the caller, so the assembly
/// path and the digest path differ only in that phrase. Every failure is
/// listed: the aggregating checks in this file, and W4's digest, both
/// collect rather than short-circuit, and a build that reports one of three
/// faults sends the author round the loop three times.
///
/// Generic over `Display` so it serves [`AssembleError`] and
/// `contreforts_declaration::DigestError` alike without either knowing
/// about the other.
pub fn render_numbered_failures(what: &str, errors: &[impl fmt::Display]) -> String {
    let rendered = errors
        .iter()
        .enumerate()
        .map(|(i, e)| format!("  {}. {e}", i + 1))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "contreforts-product: {what} -- {} failure(s):\n{rendered}",
        errors.len()
    )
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
        // Part 1 of contreforts/contreforts-config-api#9: carry the
        // declared-name -> configField mapping into generated code as a
        // literal `&[(&str, &str)]`, at build time -- re-parsing
        // `PRODUCT_GRAPH_TTL` at runtime to recover something already
        // known here would be the second source of truth this crate
        // exists to avoid (see this issue's own text).
        let config_fields_rs = c
            .config_fields
            .iter()
            .map(|(declared, target)| format!("({declared:?}, {target:?})"))
            .collect::<Vec<_>>()
            .join(", ");
        contributors_rs.push_str(&format!(
            "    crate::ContributorInfo {{ crate_name: {:?}, kind: {:?}, category: {}, \
             config_fields: &[{}] }},\n",
            c.crate_name, c.kind, category_rs, config_fields_rs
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

    // SYNTH_A plus one contreforts:configField annotation -- exercises the
    // "wired connector, real config surface" path through `run()` (Part 3,
    // contreforts/contreforts-config-api#9: a contributor naming zero
    // configFields now fails `run()`, so the plain SYNTH_A/SYNTH_B fixtures
    // above can no longer stand in for a "this should succeed end to end"
    // case -- only for the assemble()-only tests that predate that check).
    const SYNTH_A_WITH_CONFIG_FIELD: &str = r#"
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
                contreforts:configField "label" ;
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

    // SYNTH_A plus one subject that REFERENCES a real core: concept as the object of
    // skos:closeMatch -- never DEFINES one, so it stays legal under D2's tightened
    // carve-out (contreforts-core's lint/core_ns.rs, contreforts/contreforts-workspace#83)
    // -- modelled directly on the real shape contreforts-connector-forgejo's own
    // declaration.ttl uses for `forgejo:Organization skos:closeMatch core:customer`.
    // contreforts/contreforts-config-api#35: exercises the anti-dangling-reference
    // invariant -- `core:customer` must resolve to a subject-position definition in the
    // assembled graph, which requires `assemble()` to union
    // `contreforts_declaration::CONCEPTS_TTL` in.
    const SYNTH_A_WITH_CORE_ALIGNMENT: &str = r#"
        @prefix sh:           <http://www.w3.org/ns/shacl#> .
        @prefix xsd:          <http://www.w3.org/2001/XMLSchema#> .
        @prefix rdfs:         <http://www.w3.org/2000/01/rdf-schema#> .
        @prefix skos:         <http://www.w3.org/2004/02/skos/core#> .
        @prefix core:         <https://contreforts.ds-labs.org/ontologies/core#> .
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

        a:Widget a rdfs:Class ;
            rdfs:label "Synthetic widget" ;
            skos:closeMatch core:customer .
    "#;

    /// Every `skos:exactMatch`/`skos:closeMatch` OBJECT in `graph` that does not also
    /// appear as a NamedNode SUBJECT somewhere in that same `graph` -- the anti-dangling-
    /// reference invariant contreforts/contreforts-config-api#35 exists to establish,
    /// generic over which connector(s) contributed the reference (and over how many
    /// concepts core ships), so it stays true as more connectors add their own
    /// alignments (this issue's own E4 follow-up will add five more).
    fn dangling_alignment_targets(graph: &Graph) -> Vec<String> {
        use oxigraph::model::{NamedNodeRef, NamedOrBlankNodeRef, TermRef};
        const SKOS_EXACT_MATCH: NamedNodeRef<'static> =
            NamedNodeRef::new_unchecked("http://www.w3.org/2004/02/skos/core#exactMatch");
        const SKOS_CLOSE_MATCH: NamedNodeRef<'static> =
            NamedNodeRef::new_unchecked("http://www.w3.org/2004/02/skos/core#closeMatch");

        let defined_subjects: std::collections::BTreeSet<String> = graph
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
    fn assemble_unions_core_concepts_scheme_alongside_connector_contributions() {
        // Companion to the two zero-triple tests above: the union is unconditional, so
        // it must show up EVERY time, not just when nothing else contributed. Proves
        // the "core's vocabulary is core's own" reading against a case with a real
        // (synthetic) contributor present, not just the empty-input edge case.
        let concepts_only = read_graph(contreforts_declaration::CONCEPTS_TTL)
            .expect("contreforts_declaration::CONCEPTS_TTL must parse as Turtle");
        let synth_a_only = read_graph(SYNTH_A).expect("SYNTH_A must parse as Turtle on its own");

        let declarations = vec![("synth-a".to_string(), SYNTH_A.to_string())];
        let assembled = assemble(&declarations)
            .unwrap_or_else(|e| panic!("SYNTH_A alone must assemble; got: {:?}", e));

        assert_eq!(
            assembled.triple_count,
            concepts_only.len() + synth_a_only.len(),
            "the assembled graph must be exactly the union of the contributing \
             connector(s) AND core's own concept scheme ({} + {} triple(s)); got {}",
            synth_a_only.len(),
            concepts_only.len(),
            assembled.triple_count
        );
        assert!(assembled.graph_turtle.contains("CoreConcepts"));
        assert!(assembled.graph_turtle.contains("synth-a"));
    }

    #[test]
    fn every_alignment_target_resolves_to_a_definition_in_the_assembled_graph() {
        // The single test that would have caught contreforts/contreforts-config-api#35:
        // SYNTH_A_WITH_CORE_ALIGNMENT REFERENCES core:customer (skos:closeMatch) but
        // never DEFINES it -- exactly the shape both real connectors (forgejo, o365)
        // are left in once #83 deleted their hand-restated core: stubs. Without
        // `assemble()` unioning `contreforts_declaration::CONCEPTS_TTL` in, core:customer
        // is a dangling reference: nothing in the assembled graph asserts
        // `core:customer a skos:Concept` or its skos:prefLabel.
        let declarations = vec![(
            "synth-a".to_string(),
            SYNTH_A_WITH_CORE_ALIGNMENT.to_string(),
        )];
        let assembled = assemble(&declarations).unwrap_or_else(|e| {
            panic!(
                "SYNTH_A_WITH_CORE_ALIGNMENT must assemble (it only REFERENCES core:customer, \
                 never defines it, so D2 does not reject it); got: {:?}",
                e
            )
        });
        let graph = read_graph(&assembled.graph_turtle)
            .expect("assemble()'s own re-serialized graph_turtle must re-parse as Turtle");

        let dangling = dangling_alignment_targets(&graph);
        assert!(
            dangling.is_empty(),
            "every skos:exactMatch/closeMatch target must resolve to a subject-position \
             definition in the assembled graph -- dangling reference(s), defined nowhere in \
             the assembled graph: {dangling:?}"
        );
    }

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
    fn empty_declaration_set_assembles_to_the_core_concepts_scheme_alone() {
        // contreforts/contreforts-config-api#35: renamed and re-asserted, deliberately
        // redefining the behaviour this test pins. Before #35 this test asserted
        // `triple_count == 0` -- but that was pinning the very gap #35 reports, not a
        // real requirement: an empty declaration set is still the disabled-connector
        // case (zero CONTRIBUTIONS is correct and must succeed, unchanged -- see
        // `run`'s own tests below for how "enabled but silent" is distinguished), but
        // core's own vocabulary is core's, not a function of which connectors happen to
        // be enabled. Making its presence conditional on connector contribution would
        // reintroduce exactly the "whichever connector happened to define it" accident
        // contreforts/contreforts-workspace#83 removed. `assemble()` must therefore
        // union `contreforts_declaration::CONCEPTS_TTL` unconditionally, so even a
        // fully-disabled build's product graph is core's 15-concept scheme, not a
        // byte-empty graph.
        let concepts_only = read_graph(contreforts_declaration::CONCEPTS_TTL)
            .expect("contreforts_declaration::CONCEPTS_TTL must parse as Turtle");
        let assembled = assemble(&[]).expect("an empty declaration set must assemble cleanly");
        assert_eq!(
            assembled.triple_count,
            concepts_only.len(),
            "with zero contributing connectors, the assembled graph must be exactly core's \
             own concept scheme ({} triple(s)), not empty; got {}",
            concepts_only.len(),
            assembled.triple_count
        );
        assert!(assembled.contributors.is_empty());
        assert!(
            assembled.graph_turtle.contains("CoreConcepts"),
            "the assembled graph must contain core's own scheme even with no connectors \
             contributing anything; got:\n{}",
            assembled.graph_turtle
        );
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
    fn disabled_connector_contributing_nothing_still_unions_core_concepts() {
        // contreforts/contreforts-config-api#35: renamed and re-asserted alongside
        // `empty_declaration_set_assembles_to_the_core_concepts_scheme_alone` above --
        // same redefinition, exercised through `run()`'s completeness-check wrapper
        // instead of `assemble()` directly. A disabled connector contributing nothing
        // is still correct and must still succeed (unchanged); the disabled connector's
        // absence must not also make core's own vocabulary vanish from the graph.
        let concepts_only = read_graph(contreforts_declaration::CONCEPTS_TTL)
            .expect("contreforts_declaration::CONCEPTS_TTL must parse as Turtle");
        let inputs = vec![FeatureInput {
            crate_name: "contreforts-connector-forgejo".to_string(),
            enabled: false,
            declaration_turtle: None,
        }];
        let assembled = run(&inputs).expect("a disabled connector must not fail the build");
        assert_eq!(
            assembled.triple_count,
            concepts_only.len(),
            "a disabled connector contributes nothing, but the assembled graph must still be \
             core's own concept scheme ({} triple(s)), not empty; got {}",
            concepts_only.len(),
            assembled.triple_count
        );
        assert!(assembled.contributors.is_empty());
        assert!(
            assembled.graph_turtle.contains("CoreConcepts"),
            "the assembled graph must contain core's own scheme even with the only wired \
             connector disabled; got:\n{}",
            assembled.graph_turtle
        );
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
        // SYNTH_A_WITH_CONFIG_FIELD, not plain SYNTH_A: since
        // contreforts/contreforts-config-api#9's Part 3 check below, a
        // contributor with zero contreforts:configField properties now
        // fails `run()` -- see
        // `enabled_connector_with_no_config_field_fails_the_build`, which
        // proves that with plain SYNTH_A instead.
        let inputs = vec![FeatureInput {
            crate_name: "synth-a".to_string(),
            enabled: true,
            declaration_turtle: Some(SYNTH_A_WITH_CONFIG_FIELD.to_string()),
        }];
        let assembled = run(&inputs).unwrap();
        assert_eq!(assembled.contributors.len(), 1);
        assert_eq!(assembled.contributors[0].kind, "synth-a");
        assert_eq!(
            assembled.contributors[0].category.as_deref(),
            Some("test-only")
        );
        assert_eq!(
            assembled.contributors[0].config_fields,
            vec![("label".to_string(), "label".to_string())]
        );
    }

    #[test]
    fn enabled_connector_with_no_config_field_fails_the_build() {
        // Part 3 (contreforts/contreforts-config-api#9): the gap D15's own
        // narrowing left open. SYNTH_A is a perfectly valid declaration --
        // `assemble()` alone accepts it happily (see
        // `two_non_colliding_declarations_assemble_cleanly`) -- but it
        // names zero contreforts:configField properties, and `run()` is
        // where "wired but configures nothing" must become a build
        // failure. Mutation: start from the passing
        // `enabled_connector_with_a_declaration_succeeds` case above and
        // remove its lone `contreforts:configField "label"` annotation
        // (that's exactly the difference between SYNTH_A and
        // SYNTH_A_WITH_CONFIG_FIELD) -- the build must now fail, naming
        // the crate and the kind.
        let inputs = vec![FeatureInput {
            crate_name: "synth-a".to_string(),
            enabled: true,
            declaration_turtle: Some(SYNTH_A.to_string()),
        }];
        let errors = run(&inputs).expect_err(
            "a wired connector whose declaration names zero configFields must fail the build",
        );
        let rendered = errors
            .iter()
            .map(|e| e.0.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("synth-a"), "got:\n{rendered}");
        assert!(rendered.contains("configField"), "got:\n{rendered}");
    }

    #[test]
    fn check_graph_not_vacuously_empty_fires_only_when_something_should_be_there() {
        assert!(check_graph_not_vacuously_empty(true, 0).is_some());
        assert!(check_graph_not_vacuously_empty(false, 0).is_none());
        assert!(check_graph_not_vacuously_empty(true, 5).is_none());
    }

    #[test]
    fn check_every_contributor_names_a_config_field_is_the_function_run_calls() {
        // Unit-level proof, independent of `run()`'s plumbing, that the
        // check function itself distinguishes the two cases -- mutate by
        // emptying `config_fields` and the assertion that was true becomes
        // false. No declaration-only kinds in play here -- that's the next test.
        let with_field = Contributor {
            crate_name: "c".to_string(),
            kind: "k".to_string(),
            category: None,
            config_fields: vec![("declared".to_string(), "target".to_string())],
        };
        let without_field = Contributor {
            crate_name: "c".to_string(),
            kind: "k".to_string(),
            category: None,
            config_fields: vec![],
        };
        assert!(check_every_contributor_names_a_config_field(&[with_field], &[]).is_empty());
        assert_eq!(
            check_every_contributor_names_a_config_field(&[without_field], &[]).len(),
            1
        );
    }

    // ── contreforts/contreforts-config-api#11: the D15 narrowing to constructible
    // kinds only -- exercised with synthetic kinds rather than the real "stalwart"
    // contributor (contreforts/contreforts-config-api#17), deliberately: stalwart's
    // real declaration annotates four contreforts:configFields, so the real-data
    // path through `run()` would pass whether or not this narrowing works at all --
    // it is these synthetic, zero-configField cases that actually exercise it
    // ───────────────────────────────────────────────────────────────────────────

    #[test]
    fn a_declaration_only_contributor_naming_zero_config_fields_passes() {
        // Scenario 4 of the issue's synthetic test list: a contributor whose kind is
        // positively declared declaration-only has no registry path at all, so #9's
        // "would build an empty config" justification does not apply to it -- naming
        // zero configFields must not fail the build.
        let declaration_only = Contributor {
            crate_name: "synthetic-declaration-only-crate".to_string(),
            kind: "synthetic-declaration-only-kind".to_string(),
            category: None,
            config_fields: vec![],
        };
        let errors = check_every_contributor_names_a_config_field(
            &[declaration_only],
            &["synthetic-declaration-only-kind"],
        );
        assert!(
            errors.is_empty(),
            "a declaration-only contributor naming zero configFields must pass; got: {errors:?}"
        );
    }

    #[test]
    fn a_constructible_kind_naming_zero_config_fields_still_fails() {
        // Scenario 5, the control case for the narrowing above: the exact same
        // contributor, but its kind is absent from `declaration_only_kinds` --
        // constructible by default -- must still fail, unchanged from #9. Mutation:
        // starting from the passing test above, remove the kind from the
        // declaration-only list, and the previously-empty result becomes one error.
        let constructible = Contributor {
            crate_name: "synthetic-constructible-crate".to_string(),
            kind: "synthetic-constructible-kind".to_string(),
            category: None,
            config_fields: vec![],
        };
        let errors = check_every_contributor_names_a_config_field(&[constructible], &[]);
        assert_eq!(
            errors.len(),
            1,
            "a constructible kind naming zero configFields must still fail; got: {errors:?}"
        );
        let message = errors[0].0.clone();
        assert!(
            message.contains("synthetic-constructible-crate"),
            "got: {message}"
        );
        assert!(
            message.contains("synthetic-constructible-kind"),
            "got: {message}"
        );
        assert!(message.contains("configField"), "got: {message}");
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
                config_fields: vec![
                    ("instanceUrl".to_string(), "url".to_string()),
                    ("token".to_string(), "token".to_string()),
                ],
            }],
        };
        let rendered = render_generated_rs(&assembled, "/tmp/out/product-graph.ttl");
        assert!(rendered.contains("include_str!"));
        assert!(rendered.contains("/tmp/out/product-graph.ttl"));
        assert!(rendered.contains("PRODUCT_GRAPH_TRIPLE_COUNT: usize = 1"));
        assert!(rendered.contains("contreforts-connector-forgejo"));
        assert!(rendered.contains(r#"kind: "forgejo""#));
        assert!(rendered.contains(r#"category: Some("git-forge")"#));
        // Part 1: the configField mapping must actually be in the
        // generated source, not just the manifest's other fields.
        assert!(
            rendered.contains(r#"config_fields: &[("instanceUrl", "url"), ("token", "token")]"#)
        );
    }

    #[test]
    fn local_name_takes_the_iri_local_part() {
        assert_eq!(
            local_name("https://contreforts.ds-labs.org/ontologies/forgejo#instanceUrl"),
            "instanceUrl"
        );
        assert_eq!(local_name("https://example.org/no-fragment/token"), "token");
        assert_eq!(local_name("plain"), "plain");
    }

    // ─────────────────────────────────────────────────────────────────
    // contreforts/contreforts-config-api#41 (phase F item W5): the
    // extracted failure renderer.
    //
    // `build.rs` today writes this numbering inline inside `fn main()`,
    // where nothing can test it -- `build.rs` is compiled into neither
    // the library nor any test target (see its own doc comment, and
    // this file's). W5 adds a SECOND failure path (the form digest),
    // and two hand-rolled copies of the same numbering is how the two
    // silently drift apart. So the renderer moves here, into the
    // shared-source module `build.rs` and `lib.rs` both compile, and
    // `build.rs` calls it for both paths.
    //
    // The contract these two tests pin, exactly:
    //
    //     contreforts-product: {what} -- {N} failure(s):
    //       1. {first}
    //       2. {second}
    //       3. {third}
    //
    // No trailing newline. `what` is supplied by the caller so the two
    // paths differ only in that phrase.
    // ─────────────────────────────────────────────────────────────────

    /// Three synthetic failures, rendered. Asserts the *whole* string,
    /// not a scatter of `contains`, because that is the only assertion
    /// that catches a renderer which numbers correctly but drops the
    /// header, or gets the header right and numbers from zero.
    ///
    /// The three `contains` checks that follow the equality are
    /// deliberately redundant with it: they are the item's own
    /// done-when wording, kept legible at the point of failure so a
    /// reader of a red run sees *which* numbering property broke
    /// rather than a wall-of-text string diff.
    #[test]
    fn render_numbered_failures_numbers_every_failure_and_names_the_count() {
        let failures = [
            "alpha: the first thing went wrong".to_string(),
            "beta: the second thing went wrong".to_string(),
            "gamma: the third thing went wrong".to_string(),
        ];

        let rendered = render_numbered_failures("three synthetic things happened", &failures);

        assert_eq!(
            rendered,
            "contreforts-product: three synthetic things happened -- 3 failure(s):\n  \
             1. alpha: the first thing went wrong\n  \
             2. beta: the second thing went wrong\n  \
             3. gamma: the third thing went wrong",
            "the rendered failure list must be exactly the documented format; got:\n{rendered}"
        );

        // Numbering: 1-based, and every failure carries its own index.
        // Asserting the number and its failure text TOGETHER, on one
        // line, is what makes this non-vacuous -- `contains("  1. ")`
        // and `contains("alpha: ...")` as separate assertions both pass
        // against a renderer that pairs the wrong number with the wrong
        // failure.
        assert!(
            rendered.contains("  1. alpha: the first thing went wrong"),
            "failure 1 must be rendered as `  1. ` followed by its own text; got:\n{rendered}"
        );
        assert!(
            rendered.contains("  2. beta: the second thing went wrong"),
            "failure 2 must be rendered as `  2. ` followed by its own text; got:\n{rendered}"
        );
        assert!(
            rendered.contains("  3. gamma: the third thing went wrong"),
            "failure 3 must be rendered as `  3. ` followed by its own text; got:\n{rendered}"
        );

        // The header must state how many there are. A build that lists
        // three failures under a header saying one is worse than no
        // header at all.
        assert!(
            rendered.contains("3 failure(s)"),
            "the header must name the failure count, `3 failure(s)`; got:\n{rendered}"
        );
        assert!(
            rendered.contains("three synthetic things happened"),
            "the header must name what failed, as supplied by the caller; got:\n{rendered}"
        );

        // Nothing is dropped and nothing is invented: exactly one
        // header line plus one line per failure.
        assert_eq!(
            rendered.lines().count(),
            4,
            "expected 1 header line + 3 failure lines; got:\n{rendered}"
        );
    }

    /// The extraction must be behaviour-preserving. This is the message
    /// `build.rs:162-177` renders today, spelled out as a literal: if
    /// moving the code here changes one byte of what a connector author
    /// reads when their declaration will not assemble, this fails.
    #[test]
    fn render_numbered_failures_reproduces_todays_assembly_panic_message_byte_for_byte() {
        let errors = [
            AssembleError("contreforts-connector-forgejo: boom".to_string()),
            AssembleError("contreforts-connector-gitlab: also boom".to_string()),
        ];

        let rendered =
            render_numbered_failures("the product graph could not be assembled", &errors);

        assert_eq!(
            rendered,
            "contreforts-product: the product graph could not be assembled -- 2 failure(s):\n  \
             1. contreforts-connector-forgejo: boom\n  \
             2. contreforts-connector-gitlab: also boom",
            "the assembly-failure message must survive the extraction unchanged; got:\n{rendered}"
        );
    }

    /// One failure is still `1 failure(s)` -- the plural is deliberate
    /// and matches what `build.rs` prints today. Pinned so nobody
    /// "fixes" it into `1 failure` and quietly changes a message a
    /// downstream grep may key on.
    #[test]
    fn render_numbered_failures_keeps_the_plural_for_a_single_failure() {
        let errors = [AssembleError("only one".to_string())];
        assert_eq!(
            render_numbered_failures("the product graph could not be assembled", &errors),
            "contreforts-product: the product graph could not be assembled -- 1 failure(s):\n  \
             1. only one"
        );
    }
}
