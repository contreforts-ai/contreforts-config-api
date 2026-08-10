//! RED for contreforts/contreforts-config-api#41, phase F item W5: the product graph must be
//! *digestible into a form*, asserted at build time, and every reason it is not must be
//! reported -- numbered, all of them, through the one renderer `build.rs` already uses for
//! assembly failures.
//!
//! ## Why these live here and not in `contreforts-declaration`
//!
//! W4 built the digest (`contreforts_declaration::form_schemas`, `contreforts-core#34`) but
//! could not assert anything about *this product's* contributors: `contreforts-declaration`
//! depends on only `shacl-rust`, `oxigraph`, `thiserror` and `tracing`, so it cannot see
//! `contreforts_product::PRODUCT_GRAPH_TTL` or any connector crate. `product/` is where the
//! assembled graph exists, and where every existing cross-connector assertion already lives
//! (`tests/declaration_gaps.rs`, `tests/group_table.rs`).
//!
//! ## The gap this closes
//!
//! `assemble::run` already proves the graph is valid, collision-free and complete. Nothing
//! proved it could be turned into a form. W4's digest is *total* -- an unrecognised SHACL
//! construct becomes a named `DigestError` rather than a silently missing field -- so without
//! a build-time call that named error first surfaces when a human loads the config UI, in a
//! running server, as a 500. A connector can land a declaration that assembles clean and
//! digests to nothing, and the only signal is a blank form: "absence presenting as success",
//! moved one layer out.
//!
//! ## What this file requires of the implementation
//!
//! `contreforts_product::render_numbered_failures` -- i.e. `assemble.rs`'s extracted renderer,
//! re-exported from `src/lib.rs` next to the existing `pub use assemble::AssembleError`.
//! An integration test cannot reach a private `mod assemble`, and the item's own done-when
//! ("a `#[test]` in `product/tests/` ... asserts the rendered string from the same helper")
//! is unwritable without it. Same helper, not a paraphrase: a second copy of the numbering
//! written here would assert nothing about what `build.rs` prints.

// `BTreeSet` is used only by the two feature-gated tests at the bottom of this file, so the
// import carries the same gate -- this crate is `default = []` and the workspace-wide clippy
// gate builds it with no features at all, where an unconditional import would be an
// `unused_imports` warning and `-D warnings` would fail the gate.
#[cfg(all(
    feature = "forgejo",
    feature = "stalwart",
    feature = "gitlab",
    feature = "caldav",
    feature = "o365",
    feature = "erpnext",
    feature = "pennylane",
    feature = "visio"
))]
use std::collections::BTreeSet;

/// A synthetic connector declaration that validates as a *declaration* but cannot be
/// *digested*, in three independent ways at once. Not a real connector, and deliberately not
/// derived from one: the point is to prove the renderer reports **every** failure, which needs
/// a fixture with more than one.
///
/// Three failures, one per distinct `DigestError` variant reachable from a well-formed
/// declaration:
///   - `synth:fingerprint` -- `xsd:hexBinary`, a datatype with no `Control` mapping.
///   - `synth:avatar` -- `xsd:base64Binary`, likewise.
///   - `synth:mystery` -- neither `sh:datatype` nor `sh:in`, so no control is derivable at all.
///
/// Note what is deliberately *right* about it: it declares a real `sh:PropertyGroup` with a
/// label and an order, so none of the three failures is an incidental `UnresolvedGroup`. Every
/// error this fixture produces is one it was built to produce.
///
/// It carries no `sh:defaultValue`, and must not acquire one. Zero `sh:defaultValue` triples
/// exist in any connector declaration tree-wide and no prefill affordance is being designed
/// (see `crates/contreforts-connector-erpnext/declaration.ttl:49`, which says so in a comment).
const UNDIGESTIBLE_DECLARATION: &str = r#"
@prefix sh:           <http://www.w3.org/ns/shacl#> .
@prefix rdfs:         <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd:          <http://www.w3.org/2001/XMLSchema#> .
@prefix contreforts:  <https://contreforts.ds-labs.org/ontologies/declaration#> .
@prefix synth:        <https://contreforts.ds-labs.org/ontologies/synth#> .

synth:MainGroup a sh:PropertyGroup ;
    rdfs:label "Main" ;
    sh:order 1 .

synth:SynthShape a sh:NodeShape ;
    sh:targetClass synth:Synth ;
    contreforts:category "test-only" ;
    sh:property [
        sh:path synth:fingerprint ;
        sh:name "Fingerprint" ;
        sh:datatype xsd:hexBinary ;
        sh:group synth:MainGroup ;
        sh:minCount 1 ;
        sh:maxCount 1 ;
        sh:order 1 ;
    ] ;
    sh:property [
        sh:path synth:avatar ;
        sh:name "Avatar" ;
        sh:datatype xsd:base64Binary ;
        sh:group synth:MainGroup ;
        sh:maxCount 1 ;
        sh:order 2 ;
    ] ;
    sh:property [
        sh:path synth:mystery ;
        sh:name "Mystery" ;
        sh:group synth:MainGroup ;
        sh:maxCount 1 ;
        sh:order 3 ;
    ] .
"#;

/// The item's central assertion, in the form `build.rs` will make it: an undigestible graph
/// produces `Err`, and rendering that `Err` through the shared helper names **every** failure,
/// numbered -- not just the first.
///
/// "Not just the first" is the entire point and is asserted directly: each of the three errors
/// must appear, and each must appear on a line carrying its own index. A renderer that reports
/// `errors[0]` and a count of 3 passes a naive `contains("3 failure(s)")` check and tells a
/// connector author to go and fix one of three faults.
///
/// Ungated: it feeds `form_schemas` a literal, so it needs no connector feature and runs even
/// on this crate's `default = []` build, where `PRODUCT_GRAPH_TTL` is empty.
#[test]
fn an_undigestible_graph_reports_every_failure_numbered_through_the_shared_renderer() {
    let errors = contreforts_declaration::form_schemas(UNDIGESTIBLE_DECLARATION).expect_err(
        "UNDIGESTIBLE_DECLARATION declares xsd:hexBinary, xsd:base64Binary and a property \
             with no datatype at all -- the digest is total, so it must refuse rather than \
             drop the three fields and report a one-field form",
    );

    assert_eq!(
        errors.len(),
        3,
        "the fixture declares exactly three undigestible properties and the digest must \
         report all three, not stop at the first; got: {errors:?}"
    );

    let rendered = contreforts_product::render_numbered_failures(
        "the product graph could not be digested",
        &errors,
    );

    // Header: names what failed and how many.
    assert!(
        rendered.starts_with(
            "contreforts-product: the product graph could not be digested -- 3 failure(s):\n"
        ),
        "the digest-failure header must follow the same `N failure(s)` shape build.rs already \
         uses for assembly failures; got:\n{rendered}"
    );

    // Every error, each on its own numbered line. Built by pairing each
    // DigestError's own Display with the index it must carry, so this
    // cannot pass against a renderer that emits three numbers and one
    // error, or three errors and no numbers.
    for (i, error) in errors.iter().enumerate() {
        let expected_line = format!("  {}. {error}", i + 1);
        assert!(
            rendered.contains(&expected_line),
            "failure {} must appear on its own numbered line as {expected_line:?}; got:\n\
             {rendered}",
            i + 1
        );
    }

    // One header line plus one line per failure -- nothing dropped,
    // nothing invented. (DigestError Display strings are single-line by
    // construction: every variant's #[error] format is one sentence.)
    assert_eq!(
        rendered.lines().count(),
        4,
        "expected 1 header line + 3 failure lines; got:\n{rendered}"
    );

    // And the named constructs themselves reach the message. A build
    // failure that says "3 failure(s)" without naming hexBinary is a
    // failure the connector author cannot act on.
    assert!(
        rendered.contains("hexBinary"),
        "the offending datatype must be named; got:\n{rendered}"
    );
    assert!(
        rendered.contains("base64Binary"),
        "the offending datatype must be named; got:\n{rendered}"
    );
    assert!(
        rendered.contains("neither sh:datatype nor sh:in"),
        "the missing-control failure must name the constructs it looked for; got:\n{rendered}"
    );
}

/// `build.rs` is compiled into neither the library nor any test target, so no test can observe
/// the build-time gate running. This is the one mechanical guard available: the call is in the
/// source, and the *shared* renderer serves both failure paths.
///
/// Its limits, stated plainly: it proves the text is present, not that the `Err` is acted on.
/// A `build.rs` that calls `form_schemas` and discards the result would still pass. It exists
/// because the alternative is zero coverage of the wiring, and "the call was silently dropped
/// in a later refactor" is precisely the failure mode this item was filed against.
///
/// `include_str!` resolves relative to this file, so `../build.rs` is `product/build.rs`.
#[test]
fn build_rs_calls_the_digest_and_renders_both_failure_paths_through_one_helper() {
    const BUILD_RS: &str = include_str!("../build.rs");

    assert!(
        BUILD_RS.contains("form_schemas("),
        "build.rs must call contreforts_declaration::form_schemas on the assembled graph -- \
         without it the digest's named errors first surface as a 500 in a running server"
    );

    let renderer_calls = BUILD_RS.matches("render_numbered_failures(").count();
    assert!(
        renderer_calls >= 2,
        "build.rs must render BOTH the assembly failure and the digest failure through the \
         extracted helper -- one renderer, not two hand-rolled copies that drift apart; found \
         {renderer_calls} call(s)"
    );

    // The inline numbering that used to live in `fn main()` must be
    // gone, not merely joined by a helper call: two numbering
    // implementations is the thing the extraction exists to prevent.
    assert!(
        !BUILD_RS.contains(r#"format!("  {}. {e}", i + 1)"#),
        "the inline numbering in build.rs's fn main() must be replaced by the extracted \
         helper, not left alongside it"
    );
}

// ─────────────────────────────────────────────────────────────────────────
// The two assertions W4 could not host: they need PRODUCT_GRAPH_TTL.
// Gated on every connector feature, matching declaration_gaps.rs.
// ─────────────────────────────────────────────────────────────────────────

/// One form schema per contributor -- not one per `sh:NodeShape`.
///
/// The distinction matters and is not the obvious one. `PRODUCT_GRAPH_TTL` carries four more
/// `sh:NodeShape` subjects than it has contributors: caldav's and o365's `sh:xone` alternative
/// shapes, which carry no `sh:targetClass` and are not connectors. A digest that selected node shapes
/// rather than `sh:targetClass` carriers would hand the config UI four phantom connectors with
/// no kind -- and would report success doing it.
///
/// `visio` is the eighth (contreforts/contreforts-workspace#92). Its presence here is the
/// acceptance criterion of that issue and of phase F: while it was absent,
/// `contreforts-config-webui` had to keep a hand-written visio form, and #60's "no
/// connector-name branching in the web UI" could not be met.
#[cfg(all(
    feature = "forgejo",
    feature = "stalwart",
    feature = "gitlab",
    feature = "caldav",
    feature = "o365",
    feature = "erpnext",
    feature = "pennylane",
    feature = "visio"
))]
#[test]
fn the_product_graph_digests_into_exactly_the_wired_contributors() {
    let schemas = contreforts_declaration::form_schemas(contreforts_product::PRODUCT_GRAPH_TTL)
        .unwrap_or_else(|errors| {
            panic!(
                "PRODUCT_GRAPH_TTL is assembled from already-validated declaration.ttl \
                 files and must digest into a renderable form; got {} failure(s): {errors:?}",
                errors.len()
            )
        });

    let kinds: BTreeSet<&str> = schemas.iter().map(|s| s.kind.as_str()).collect();

    let wired: BTreeSet<&str> = contreforts_product::CONTRIBUTORS
        .iter()
        .map(|c| c.kind)
        .collect();
    assert_eq!(
        kinds, wired,
        "the digest must yield one schema per wired contributor -- the kind list itself is \
         pinned once, in product/src/lib.rs's contributor_kinds_are_exactly_these"
    );

    // Asserted after the set, deliberately: `kinds` is a set, so it
    // would silently absorb a duplicate. This catches a digest that
    // emitted the same kind twice.
    assert_eq!(
        schemas.len(),
        contreforts_product::CONTRIBUTORS.len(),
        "expected one schema per contributor, NOT one per sh:NodeShape subject (there are four \
         more of those; caldav's and o365's sh:xone alternatives carry no sh:targetClass and \
         are not connectors); got kinds: {:?}",
        schemas.iter().map(|s| &s.kind).collect::<Vec<_>>()
    );

    // Every schema must be renderable as a form, not merely present: a
    // kind with no groups is a blank screen, which is the exact failure
    // this item exists to make loud.
    for schema in &schemas {
        assert!(
            !schema.groups.is_empty(),
            "'{}' digested into a schema with no groups -- a blank form",
            schema.kind
        );
        assert!(
            !schema.label.trim().is_empty(),
            "'{}' digested into a schema with an empty label",
            schema.kind
        );
    }
}

/// Every kind's flattened `groups[].fields[].id` set equals its declaration's `sh:path` set.
///
/// The literals below are **reused, not re-derived**: they are
/// `crates/contreforts-config-api/tests/product_graph.rs`'s
/// `each_connector_kind_serves_exactly_its_declared_field_set` expectations, copied verbatim.
/// Re-deriving them from the graph here would make this test agree with whatever the digest
/// does, which is not an assertion.
///
/// Compared as sets, not sequences: the digest orders fields by `sh:group`/`sh:order`, and
/// caldav's and o365's `customer` sorts differently there than in the route's flat property
/// listing. Order within a group is W4's own concern and is asserted in W4's crate; what is
/// asserted here is that the digest loses no declared field and invents none -- exactly the
/// "digests to nothing, renders a blank form" failure.
#[cfg(all(
    feature = "forgejo",
    feature = "stalwart",
    feature = "gitlab",
    feature = "caldav",
    feature = "o365",
    feature = "erpnext",
    feature = "pennylane",
    feature = "visio"
))]
#[test]
fn every_kinds_flattened_field_ids_equal_its_declared_sh_path_set() {
    // Verbatim from crates/contreforts-config-api/tests/product_graph.rs.
    let expected: &[(&str, &[&str])] = &[
        ("forgejo", &["label", "instanceUrl", "token"]),
        ("gitlab", &["label", "instanceUrl", "token"]),
        (
            "erpnext",
            &["companyName", "instanceUrl", "apiKey", "apiSecret"],
        ),
        ("pennylane", &["token", "baseUrl"]),
        (
            "caldav",
            &[
                "label",
                "instanceUrl",
                "calendarHome",
                "customer",
                "authMode",
                "username",
                "password",
                "token",
            ],
        ),
        // contreforts/contreforts-workspace#3, confirmed against a live
        // GET /product-graph/forms/ciso-assistant.
        ("ciso-assistant", &["label", "instanceUrl", "token"]),
        (
            "o365",
            &[
                "label",
                "userPrincipal",
                "customer",
                "authMode",
                "tenantId",
                "clientId",
                "clientSecret",
                "token",
                "refreshToken",
            ],
        ),
        (
            "stalwart",
            &[
                "label",
                "jmapBaseUrl",
                "adminUser",
                "adminPass",
                "listenPort",
                "stateDir",
                "dbPath",
                "smtpLocalHost",
                "smtpLocalPort",
                "smtpRelayHost",
                "smtpRelayPort",
                "imipAnchorDomain",
                "ollamaUrl",
                "ollamaModel",
                "ollamaTimeoutSecs",
                "customer",
            ],
        ),
        // contreforts/contreforts-workspace#8.
        (
            "text-mirror",
            &[
                "label",
                "mirrorRoot",
                "maxDocuments",
                "maxExcerptsPerDocument",
            ],
        ),
        // contreforts/contreforts-workspace#92 -- the row whose absence this test's own
        // coverage check now catches.
        (
            "visio",
            &[
                "label",
                "customer",
                "kuttBaseUrl",
                "kuttApiKey",
                "serviceApiKey",
                "listenPort",
            ],
        ),
    ];

    let schemas = contreforts_declaration::form_schemas(contreforts_product::PRODUCT_GRAPH_TTL)
        .expect("PRODUCT_GRAPH_TTL must digest");

    let mut total_fields = 0usize;
    for (kind, fields) in expected {
        let schema = schemas
            .iter()
            .find(|s| s.kind == *kind)
            .unwrap_or_else(|| panic!("no form schema was digested for '{kind}'"));

        // Flattened across groups: the ids a renderer will actually put
        // on screen, which is the set that must match. Collected as a
        // Vec first so a duplicate id across two groups -- the same
        // field rendered twice -- is caught rather than absorbed.
        let flattened: Vec<&str> = schema
            .groups
            .iter()
            .flat_map(|g| g.fields.iter().map(|f| f.id.as_str()))
            .collect();
        let actual: BTreeSet<&str> = flattened.iter().copied().collect();
        assert_eq!(
            flattened.len(),
            actual.len(),
            "'{kind}': the same field id appears in more than one group: {flattened:?}"
        );

        let expected_set: BTreeSet<&str> = fields.iter().copied().collect();
        assert_eq!(
            actual,
            expected_set,
            "'{kind}': the digested field set does not equal its declaration's sh:path set. \
             missing from the form: {:?}; invented by the form: {:?}",
            expected_set.difference(&actual).collect::<Vec<_>>(),
            actual.difference(&expected_set).collect::<Vec<_>>(),
        );
        total_fields += actual.len();
    }

    // A per-kind loop over an `expected` table that lost an entry would still pass every
    // iteration it ran, so the table's own coverage has to be asserted separately. Both checks
    // below now derive: the total is summed from the same table (arithmetic, not a fact worth
    // restating), and the coverage is measured against this build's CONTRIBUTORS.
    //
    // That second one was not merely verbose, it was WRONG: this assertion read `7` while the
    // graph carried eight contributors, and it passed -- because the loop walks `expected`
    // rather than the contributor list, so visio's field set was silently unpinned
    // (contreforts/contreforts-workspace#92, found while decoupling these counts). Deriving it
    // turns exactly that into a failure.
    let expected_total: usize = expected.iter().map(|(_, fields)| fields.len()).sum();
    assert_eq!(
        total_fields, expected_total,
        "the digested field sets must account for every field the expectation table lists"
    );
    let covered: BTreeSet<&str> = expected.iter().map(|(kind, _)| *kind).collect();
    let wired: BTreeSet<&str> = contreforts_product::CONTRIBUTORS
        .iter()
        .map(|c| c.kind)
        .collect();
    assert_eq!(
        covered,
        wired,
        "every wired contributor must have a row in the expectation table; missing: {:?}",
        wired.difference(&covered).collect::<Vec<_>>()
    );
}
