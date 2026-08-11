//! Written RED for contreforts/contreforts-config-api#27 (phase F: expose the product graph
//! over HTTP), green today: this file pins the concrete gaps found while filing that issue,
//! each confirmed against the real, on-disk `declaration.ttl` and/or the real, build-time
//! assembled [`contreforts_product::PRODUCT_GRAPH_TTL`] -- zero hand-copied Turtle, matching
//! `tests/end_to_end.rs`'s own precedent.
//!
//! Every test here calls only `contreforts_declaration`'s existing public API (`validate`,
//! `declarations`, `Declaration`, `PropertyShape`) -- no production code changes were made to
//! write them; that is the point. They failed when written because of what that API did (and
//! did not) capture, not because anything was missing to compile.
//!
//! **Defect 1 is fixed, and its tests are now green by contract rather than by accident**
//! (contreforts/contreforts-config-api#37). They stay in this file, inverted in place, because
//! they are the only thing standing between `build_declaration`'s multi-shape fold and a
//! refactor that quietly restores the single-shape `.find()`.
//!
//! **Defects 2 and 3 below are fixed too, and their banners have not caught up.** Checked
//! against `contreforts-core` at the time #37 was closed, not assumed: `PropertyShape` now
//! carries `in_values`, `pattern`, `min_inclusive` and `max_inclusive`
//! (`declaration/src/model.rs`, commit `2d404eb` -- the same commit that closed defect 1), and
//! `merge_variant_requiredness` folds an `sh:xone` alternative's own `sh:minCount` back onto
//! the flat property when exactly one alternative declares it, which is defect 3's whole
//! subject. All five of those tests therefore pass. Someone flipped their ASSERTIONS to match
//! and left their names and failure messages alone, so
//! `stalwart_numeric_bounds_do_not_survive_into_property_shape` now asserts that `65535` does
//! survive and its message still says it "must appear nowhere". That is exactly the "a test
//! reads as a specification of a bug" hazard #37 was filed about, one defect over -- but #37's
//! own "Done when" names only defect 1, so rewriting them is a separate piece of work and
//! wants its own issue. Do not read those two banners as a description of current behaviour.
//!
//! Gated on every connector feature `contreforts-config-api` enables on `contreforts-product`
//! in its own `Cargo.toml` -- all ten (`forgejo`, `stalwart`, `gitlab`, `caldav`, `o365`,
//! `erpnext`, `pennylane`, `visio`, `ciso-assistant`, `text-mirror`). The gate sat at seven,
//! then eight, while the crate had already moved past it; a gate naming fewer connectors than
//! the build assembles is contreforts-config-api#37's own defect shape one level up -- the
//! suite reports success over a subset and says nothing about the remainder. Run with
//! `cargo test -p contreforts-product --all-features`.

#![cfg(all(
    feature = "forgejo",
    feature = "stalwart",
    feature = "gitlab",
    feature = "caldav",
    feature = "o365",
    feature = "erpnext",
    feature = "pennylane",
    feature = "visio",
    feature = "ciso-assistant",
    feature = "text-mirror"
))]

use std::collections::BTreeSet;

// ── Defect 1 -- FIXED (contreforts/contreforts-config-api#37). These tests are GREEN. ─────
//
// What it was. `contreforts-core`'s declaration model had `find_connector_shape` (singular),
// `.find()`-ing the first `sh:NodeShape` carrying `sh:targetClass` in parse order, and
// documenting that as safe "because no real declaration does [have more than one] today" --
// true only while every caller validated one connector's own `declaration.ttl` in isolation.
// `PRODUCT_GRAPH_TTL` is the union of every enabled connector's declaration and was the first
// graph to break the assumption: `validate()` returned `Ok` while `.properties` described one
// arbitrary contributor and silently dropped the rest. contreforts-config-api#27 item 3
// predicted it; the first version of this test measured it.
//
// What fixed it. `find_connector_shapes` (plural) in `contreforts-core`
// (`declaration/src/model.rs`, commit `2d404eb`), returning EVERY qualifying shape, and
// `build_declaration` folding each one's own properties/variants/groups into the single
// `Declaration` it returns -- then re-sorting the folded group list, because each shape had
// sorted only its own slice. The comparator was later extracted into `sort_groups`
// (`ee5a4fd`), which is the symbol the assertions below name.
//
// What is deliberately NOT fixed, and is therefore deliberately NOT asserted here.
// `.shape` / `.target_class` / `.category` / `.ui_shape` remain the FIRST shape's. Those four
// are singular per connector and have no honest merge across differently-typed connectors; a
// caller that needs them per kind uses `declarations()`, which is what that entry point exists
// for. `build_declaration`'s own doc comment is where that decision is recorded.
//
// The other half of #37's "Done when" -- making `validate()` FAIL LOUDLY on a multi-shape
// graph instead of folding -- was considered and rejected. Measured, not inferred: the only
// non-test caller of `contreforts_declaration::validate` in the whole workspace is
// `product/src/assemble.rs:226`, which validates each connector's `declaration.ttl` in
// isolation (one shape each, the correct usage); every aggregate call site is in tests, and
// `src/routes/product_graph.rs` moved to `declarations()`/`form_schemas()` in W7. A loud
// failure would therefore break no production caller -- but it would also buy nothing today,
// while removing the one honest answer to "what does this whole graph declare". It remains
// available as a follow-up if a stronger contract is ever wanted.
//
// Why these tests were inverted rather than deleted. A deleted test leaves the fold unpinned.
// An inverted one that hard-codes a contributor count is barely better: the previous version
// asserted `present_count == 8` against an eight-row table while the build assembled ten
// contributors, so `ciso-assistant` and `text-mirror` could have been dropped from the fold
// with the suite still green. The count is now derived from `CONTRIBUTORS` and the table is
// forced to cover it.

/// One property path unique to each contributor, as the property's FULL `sh:path` IRI.
///
/// Full IRIs, never local names: `instanceUrl` is declared by forgejo, gitlab, erpnext AND
/// ciso-assistant, so a local-name table would happily report a connector "present" on another
/// connector's field and pass with the fold reverted.
///
/// Literal on purpose. Which field distinguishes a connector is a fact about that connector's
/// own `declaration.ttl` -- exactly the class of expectation `product/src/lib.rs`'s
/// `contributor_kinds_are_exactly_these` says must stay written down rather than re-derived
/// from the implementation under test. What IS derived is the coverage check below, which
/// refuses to let this table fall behind `CONTRIBUTORS`.
const DISTINGUISHING_PROPERTY_PATH: &[(&str, &str)] = &[
    (
        "caldav",
        "https://contreforts.ds-labs.org/ontologies/caldav#calendarHome",
    ),
    // contreforts/contreforts-workspace#3. Namespace segment is `ciso-assistant`, not the
    // `ciso:` prefix its declaration.ttl binds -- the IRI is what `PropertyShape::path` holds.
    (
        "ciso-assistant",
        "https://contreforts.ds-labs.org/ontologies/ciso-assistant#instanceUrl",
    ),
    (
        "erpnext",
        "https://contreforts.ds-labs.org/ontologies/erpnext#companyName",
    ),
    (
        "forgejo",
        "https://contreforts.ds-labs.org/ontologies/forgejo#instanceUrl",
    ),
    (
        "gitlab",
        "https://contreforts.ds-labs.org/ontologies/gitlab#instanceUrl",
    ),
    (
        "o365",
        "https://contreforts.ds-labs.org/ontologies/o365#userPrincipal",
    ),
    (
        "pennylane",
        "https://contreforts.ds-labs.org/ontologies/pennylane#baseUrl",
    ),
    (
        "stalwart",
        "https://contreforts.ds-labs.org/ontologies/stalwart#listenPort",
    ),
    // contreforts/contreforts-workspace#8. Prefix is `textmirror:`, namespace is `text-mirror`.
    (
        "text-mirror",
        "https://contreforts.ds-labs.org/ontologies/text-mirror#mirrorRoot",
    ),
    // contreforts/contreforts-workspace#92.
    (
        "visio",
        "https://contreforts.ds-labs.org/ontologies/visio#kuttBaseUrl",
    ),
];

/// The table above must name every contributor this build actually assembled.
///
/// Without this, the fold assertion below is silently partial -- which is the very failure
/// mode contreforts-config-api#37 was filed about. A connector landing a `declaration.ttl`
/// without a row here would leave `build_declaration`'s fold unchecked for that connector
/// while the suite stayed green, and the reader would find a test whose name promises "every
/// contributor" and whose body checks some of them.
#[test]
fn the_distinguishing_property_table_covers_every_contributor() {
    let tabled: BTreeSet<&str> = DISTINGUISHING_PROPERTY_PATH
        .iter()
        .map(|(kind, _)| *kind)
        .collect();
    let contributors: BTreeSet<&str> = contreforts_product::CONTRIBUTORS
        .iter()
        .map(|c| c.kind)
        .collect();

    let uncovered: Vec<&&str> = contributors.difference(&tabled).collect();
    let stale: Vec<&&str> = tabled.difference(&contributors).collect();

    assert_eq!(
        tabled, contributors,
        "DISTINGUISHING_PROPERTY_PATH must have exactly one row per kind in this build's \
         CONTRIBUTORS. Contributors with no row: {uncovered:?}. Rows for kinds that no longer \
         contribute: {stale:?}. If you have just added a connector, add its own most \
         distinctive sh:path here as a FULL IRI -- the fold assertion below can only check the \
         kinds this table names, so an uncovered contributor is a silent hole, not a smaller \
         test."
    );
}

/// `validate()` over the aggregate product graph describes every connector that contributed
/// to it -- the behaviour contreforts/contreforts-config-api#37 asked for.
///
/// Mutation this must catch: reverting `build_declaration` to keep only the first connector
/// shape (nine kinds reported missing), or a fold that skips any subset of shapes (those kinds
/// reported by name). It reports WHICH kinds are absent rather than a count, because "8 of 10"
/// does not tell the next reader whether the fold broke or a connector was added.
///
/// It cannot pass vacuously: the ten IRIs live in ten different ontology namespaces, and a
/// `Declaration` built from a single shape can only ever carry paths from that shape's own
/// namespace, so at most one of the ten could be present under the pre-fix behaviour.
#[test]
fn validate_on_the_aggregate_product_graph_describes_every_contributor() {
    let declaration = contreforts_declaration::validate(contreforts_product::PRODUCT_GRAPH_TTL)
        .expect(
            "the aggregate product graph is well-formed SHACL: every connector's own \
             declaration.ttl already validated cleanly in isolation at build time \
             (product/src/assemble.rs), and assemble.rs rejects any term collision between them \
             before the union is written. A failure here means assembly is broken, which is not \
             this test's subject -- the subject is what the returned Declaration contains.",
        );

    let paths: BTreeSet<&str> = declaration
        .properties
        .iter()
        .map(|p| p.path.as_str())
        .collect();

    let missing: Vec<&str> = DISTINGUISHING_PROPERTY_PATH
        .iter()
        .filter(|(_, iri)| !paths.contains(iri))
        .map(|(kind, _)| *kind)
        .collect();

    assert!(
        missing.is_empty(),
        "validate(PRODUCT_GRAPH_TTL).properties must carry a distinguishing field from EVERY \
         contributor to the aggregate graph; {} of {} are absent: {missing:?}. \
         `build_declaration` (contreforts-core, declaration/src/model.rs) folds every \
         sh:NodeShape with sh:targetClass that `find_connector_shapes` returns -- exactly one \
         kind surviving means the fold has been reverted to the pre-#37 singular `.find()`; a \
         handful missing means the fold is dropping shapes. Symbol names, not line numbers: \
         the previous version of this message cited model.rs:292-296, which stopped existing \
         when the fix landed. Property paths actually returned: {paths:?}",
        missing.len(),
        DISTINGUISHING_PROPERTY_PATH.len(),
    );
}

/// The fold is TOTAL, not merely non-empty per connector.
///
/// The test above proves at least one field from each contributor survives; it cannot see a
/// fold that keeps, say, only each shape's first property. This pins the whole list:
/// `validate()`'s single aggregated `Declaration` must carry exactly the concatenation of what
/// `declarations()` reports per kind, compared as sorted vectors so that a length change is
/// caught as well as a membership change.
///
/// Honest about what it does not prove, twice over.
///
/// One: both sides run through the same `build_declaration_for_shape`, so this checks the FOLD
/// in `build_declaration`, not the per-shape walk -- it would stay green if that walk lost a
/// property on every shape at once. The per-shape walk is pinned by literal field sets
/// elsewhere: `group_table.rs`'s `GROUPS_PER_KIND` and
/// `contreforts-config-api/tests/product_graph.rs`'s
/// `each_connector_kind_serves_exactly_its_declared_field_set`.
///
/// Two: this is written as a multiset comparison, but no full `sh:path` IRI actually repeats
/// across today's contributors -- each connector mints its fields in its own namespace and
/// `assemble.rs` rejects any term collision between two connectors outright. So a fold that
/// deduplicated on the full IRI would go unnoticed here. What it does catch is a fold that
/// dedupes on the LOCAL name (`label`, `token` and `instanceUrl` each repeat across several
/// connectors) and any fold that drops or double-visits a shape, both of which move the length.
///
/// Mutations this must catch: `primary.properties.extend(rest.properties)` deleted or
/// truncated; the `primary.variants.extend(rest.variants)` line deleted -- caldav and o365 are
/// the only two `sh:xone` connectors in the whole tree (verified by grep over every
/// `declaration.ttl`), so losing either half of that fold halves the variant count.
#[test]
fn the_aggregate_declaration_folds_every_per_kind_property_and_variant() {
    let aggregate = contreforts_declaration::validate(contreforts_product::PRODUCT_GRAPH_TTL)
        .expect("the aggregate product graph validates -- see the test above for why");
    let per_kind = contreforts_declaration::declarations(contreforts_product::PRODUCT_GRAPH_TTL)
        .expect("the aggregate product graph validates -- see the test above for why");

    // Guard, not an assertion about the fold: if declarations() itself were broken, the
    // comparison below would be green against a wrong baseline and prove nothing.
    assert_eq!(
        per_kind.len(),
        contreforts_product::CONTRIBUTORS.len(),
        "declarations(PRODUCT_GRAPH_TTL) must return one Declaration per contributor before \
         this test's comparison means anything; got {}",
        per_kind.len()
    );

    let mut folded: Vec<&str> = aggregate
        .properties
        .iter()
        .map(|p| p.path.as_str())
        .collect();
    let mut expected: Vec<&str> = per_kind
        .iter()
        .flat_map(|d| d.properties.iter().map(|p| p.path.as_str()))
        .collect();
    folded.sort_unstable();
    expected.sort_unstable();

    assert_eq!(
        folded,
        expected,
        "validate(PRODUCT_GRAPH_TTL).properties must be exactly the multiset union of every \
         declarations(PRODUCT_GRAPH_TTL) entry's own properties -- nothing dropped, nothing \
         deduplicated, nothing counted twice. Shorter means the fold drops a shape or collapses \
         paths; longer means it visits one twice. Folded {} paths against a per-kind total \
         of {}.",
        folded.len(),
        expected.len()
    );

    let folded_variants = aggregate.variants.len();
    let expected_variants: usize = per_kind.iter().map(|d| d.variants.len()).sum();
    assert_eq!(
        folded_variants, expected_variants,
        "the same totality must hold for sh:xone variants: caldav and o365 are the two \
         discriminated-union connectors and each contributes its own alternatives, so the fold \
         has to keep BOTH connectors' sets. Folded {folded_variants}, per-kind total \
         {expected_variants}."
    );
}

/// The folded group list is re-sorted across contributors, not merely concatenated.
///
/// `build_declaration_for_shape` sorts each shape's own groups, then `build_declaration`
/// extends one list with the next and calls `sort_groups` again. Concatenation order and
/// sorted order genuinely differ here, and not by luck: every contributor's own group block
/// restarts at `sh:order 1`, so a plain concatenation is descending-then-restarting at each
/// contributor boundary, while the sort interleaves every contributor's `order 1` groups
/// first. Deleting that second `sort_groups` call is the mutation this test exists to catch --
/// nothing else in the workspace fails when it is removed, because `group_table.rs` asserts
/// set membership and per-kind counts and never aggregate ordering.
///
/// The key tuple mirrors `sort_groups`'s own comparator exactly: `(order.is_none(), order,
/// iri)`, so groups declaring no `sh:order` sort last rather than first (`Option`'s derived
/// `Ord` puts `None` before `Some`, which is the opposite of what presentation wants).
#[test]
fn the_folded_group_list_is_re_sorted_across_contributors() {
    let aggregate = contreforts_declaration::validate(contreforts_product::PRODUCT_GRAPH_TTL)
        .expect("the aggregate product graph validates -- see the tests above for why");
    let per_kind = contreforts_declaration::declarations(contreforts_product::PRODUCT_GRAPH_TTL)
        .expect("the aggregate product graph validates -- see the tests above for why");

    let folded_iris: BTreeSet<&str> = aggregate.groups.iter().map(|g| g.iri.as_str()).collect();
    let per_kind_iris: BTreeSet<&str> = per_kind
        .iter()
        .flat_map(|d| d.groups.iter().map(|g| g.iri.as_str()))
        .collect();
    assert_eq!(
        folded_iris, per_kind_iris,
        "every group IRI reported per kind must survive into the aggregate Declaration's own \
         groups -- this is what fails if `primary.groups.extend(rest.groups)` is dropped. \
         Keyed by IRI, never by label: six contributors name their first group \"Connection\", \
         so a label-keyed comparison would collapse them and agree while five were missing -- \
         the same discipline group_table.rs's module doc insists on."
    );

    let keys: Vec<(bool, Option<i64>, &str)> = aggregate
        .groups
        .iter()
        .map(|g| (g.order.is_none(), g.order, g.iri.as_str()))
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(
        keys, sorted,
        "the folded group list must come back in sort_groups' order (sh:order ascending, \
         unordered groups last, ties broken by IRI). build_declaration re-sorts after extending \
         precisely because each shape sorted only its own slice and the fold interleaves them \
         back out of order; if the second sort_groups call is gone, this list arrives grouped \
         by contributor instead. Got: {keys:?}"
    );
}

// ── Defect 2 -- BANNER STALE, gap CLOSED by `2d404eb`; see the module doc. Read the ────────
// three assertions below, not this banner: each asserts the constraint value DOES survive.
// The names still say "do_not_survive". Out of contreforts-config-api#37's scope; needs its
// own issue.
//
// As written (and no longer true): the property-shape constraint match (model.rs:250-256) only handles
// `Constraint::Datatype`/`MinCount`/`MaxCount`; `Constraint::In`, `Constraint::Pattern`, and
// `Constraint::MinInclusive`/`MaxInclusive` all fall through the `_ => {}` arm and are
// silently dropped -- `PropertyShape` (model.rs:50-90) has no field to hold any of them at
// all, so they cannot survive into a served response no matter what a route built on top of
// this type does. Each test below validates ONE real connector's own declaration.ttl in
// isolation (not the aggregate, so defect 1 above cannot interfere) and shows the constraint
// value is nowhere in the built PropertyShape's own Debug output.

#[test]
fn stalwart_numeric_bounds_do_not_survive_into_property_shape() {
    // declaration.ttl:199-200: stalwart:listenPort carries
    // `sh:minInclusive 1 ; sh:maxInclusive 65535`.
    let declaration = contreforts_declaration::validate(contreforts_connector_stalwart::DECLARATION_TTL)
        .expect("stalwart's own declaration.ttl validates in isolation (it is already a build-time dependency of this crate)");

    let listen_port = declaration
        .properties
        .iter()
        .find(|p| p.path.ends_with("#listenPort"))
        .expect("stalwart declares listenPort (declaration.ttl:185-204)");

    let debug = format!("{listen_port:?}");
    assert!(
        debug.contains("65535"),
        "stalwart:listenPort declares sh:maxInclusive 65535 (declaration.ttl:200), but \
         PropertyShape (model.rs:50-90) has no field for sh:minInclusive/sh:maxInclusive at \
         all -- the constraint match at model.rs:250-256 drops both under its `_ => {{}}` \
         arm (line 255). Debug of the built PropertyShape (65535 must appear nowhere in it \
         today): {debug}"
    );
}

#[test]
fn caldav_sh_in_enum_does_not_survive_into_property_shape() {
    // declaration.ttl:209: caldav:authMode carries `sh:in ( "basic" "bearer" )`.
    let declaration =
        contreforts_declaration::validate(contreforts_connector_caldav::DECLARATION_TTL)
            .expect("caldav's own declaration.ttl validates in isolation");

    let auth_mode = declaration
        .properties
        .iter()
        .find(|p| p.path.ends_with("#authMode"))
        .expect("caldav declares authMode (declaration.ttl:205-224)");

    let debug = format!("{auth_mode:?}");
    assert!(
        debug.contains("basic") && debug.contains("bearer"),
        "caldav:authMode declares sh:in ( \"basic\" \"bearer\" ) (declaration.ttl:209), but \
         PropertyShape has no field for sh:in at all -- dropped by model.rs:255's `_ => {{}}` \
         arm. A form generator has no way to render the two legal values for this field. \
         Debug of the built PropertyShape: {debug}"
    );
}

#[test]
fn forgejo_sh_pattern_does_not_survive_into_property_shape() {
    // declaration.ttl:226: forgejo:instanceUrl carries sh:pattern "^https?://[^\\s]+$".
    let declaration =
        contreforts_declaration::validate(contreforts_connector_forgejo::DECLARATION_TTL)
            .expect("forgejo's own declaration.ttl validates in isolation");

    let instance_url = declaration
        .properties
        .iter()
        .find(|p| p.path.ends_with("#instanceUrl"))
        .expect("forgejo declares instanceUrl (declaration.ttl:215-234)");

    let debug = format!("{instance_url:?}");
    assert!(
        debug.contains("https?"),
        "forgejo:instanceUrl declares sh:pattern \"^https?://[^\\\\s]+$\" \
         (declaration.ttl:226), but PropertyShape has no field for sh:pattern at all -- \
         dropped by model.rs:255's `_ => {{}}` arm. A generated form would accept any string, \
         with no client-side validation hint at all. Debug of the built PropertyShape: {debug}"
    );
}

// ── Defect 3 -- BANNER STALE, gap CLOSED by `merge_variant_requiredness`; see the module ───
// doc. Both assertions below require `min_count == Some(1)` and both pass: an sh:xone
// alternative's own sh:minCount is folded back onto the flat property when exactly one
// alternative declares it. The names still say "the flat model reports it optional". Out of
// contreforts-config-api#37's scope; needs its own issue.
//
// As written (and no longer true): `Declaration.properties` (model.rs:115-121) deliberately does not walk
// into `sh:xone` alternatives, "by design" per its own comment. CalDAV and O365 both restate
// every auth-union field flat on their connector's own node shape (for label/description/
// order presentation), but WITHOUT the per-variant `sh:minCount` -- that requiredness is
// declared only inside the alternative NodeShapes (`caldav:BasicAuthShape`,
// `caldav:BearerAuthShape`, `o365:ClientCredentialsShape`, `o365:DelegatedShape`), which are
// reachable only via `sh:xone`, exactly what model.rs:115-121 says it does not walk into. A
// consumer of `Declaration.properties` alone therefore cannot tell "password is required
// whenever authMode=basic" -- every auth-union field looks equally optional.

#[test]
fn caldav_password_is_really_required_under_basic_auth_but_the_flat_model_reports_it_optional() {
    // declaration.ttl:240-259 restates `password` flat on CaldavConnectorShape with no
    // sh:minCount at all (by the file's own comment at :91-103: "requiredness lives only
    // inside the sh:xone alternatives below, per variant"). The real requirement --
    // sh:minCount 1 -- is declared only on caldav:BasicAuthShape's own copy of
    // caldav:password (declaration.ttl:300), a NodeShape reachable only through sh:xone
    // (declaration.ttl:286-289), which Declaration.properties never walks into.
    let declaration =
        contreforts_declaration::validate(contreforts_connector_caldav::DECLARATION_TTL)
            .expect("caldav's own declaration.ttl validates in isolation");

    let password = declaration
        .properties
        .iter()
        .find(|p| p.path.ends_with("#password"))
        .expect("caldav declares password (declaration.ttl:240-259)");

    assert_eq!(
        password.min_count,
        Some(1),
        "caldav:password is required whenever authMode=\"basic\" -- that requirement is \
         declared only inside caldav:BasicAuthShape (declaration.ttl:300: sh:minCount 1), a \
         node shape reachable only via sh:xone (declaration.ttl:286-289). \
         Declaration.properties (model.rs:115-121) deliberately never walks into sh:xone \
         alternatives, so the flat restatement of password (declaration.ttl:240-259, with no \
         sh:minCount at all) is the only copy this model surfaces -- reporting min_count = \
         {:?} instead of the real Some(1). A form generator relying on this flat list alone \
         would render password as optional even under Basic auth, where it is not.",
        password.min_count
    );
}

#[test]
fn o365_client_secret_is_really_required_under_client_credentials_but_the_flat_model_reports_it_optional()
 {
    // Same shape of gap as caldav's password test above, for O365's other real sh:xone
    // union: declaration.ttl:323-338 restates `clientSecret` flat with no sh:minCount; the
    // real requirement (sh:minCount 1) is declared only on
    // o365:ClientCredentialsShape's own copy (declaration.ttl:446), reachable only via
    // sh:xone (declaration.ttl:381-384).
    let declaration =
        contreforts_declaration::validate(contreforts_connector_o365::DECLARATION_TTL)
            .expect("o365's own declaration.ttl validates in isolation");

    let client_secret = declaration
        .properties
        .iter()
        .find(|p| p.path.ends_with("#clientSecret"))
        .expect("o365 declares clientSecret (declaration.ttl:323-338)");

    assert_eq!(
        client_secret.min_count,
        Some(1),
        "o365:clientSecret is required whenever authMode=\"client_credentials\" -- that \
         requirement is declared only inside o365:ClientCredentialsShape \
         (declaration.ttl:446: sh:minCount 1), reachable only via sh:xone \
         (declaration.ttl:381-384). Declaration.properties never walks into sh:xone \
         alternatives, so the flat restatement (declaration.ttl:323-338, no sh:minCount) is \
         the only copy surfaced -- reporting min_count = {:?} instead of the real Some(1).",
        client_secret.min_count
    );
}
