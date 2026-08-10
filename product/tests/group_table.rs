//! RED for contreforts/contreforts-core#33, phase F item W2, PR 2: the cross-connector
//! assertions over `Declaration.groups`/`label`/`description` that `contreforts-declaration`
//! itself cannot make (it deliberately depends on only `shacl-rust`, `oxigraph`, `thiserror`,
//! `tracing` -- it cannot see `contreforts_product::PRODUCT_GRAPH_TTL` or any connector crate).
//! `crates/contreforts-config-api/product/` is where the assembled graph exists and where every
//! existing cross-connector test already lives (see `tests/declaration_gaps.rs`).
//!
//! The single most important discipline in this file, same as PR 1's: assert on group IRIs,
//! never on labels. Far fewer distinct label strings cover the real sh:PropertyGroup subjects
//! tree-wide ("Connection" alone appears 6 times: caldav, erpnext, forgejo, gitlab, o365,
//! pennylane all name their first group "Connection") -- a label-keyed set would silently
//! collapse them and under-count while reporting green. The expected total is summed from
//! `GROUPS_PER_KIND` rather than written out, so it stays right when a connector is added.
//!
//! Gated on every connector feature this crate enables (`forgejo`, `stalwart`, `gitlab`,
//! `caldav`, `o365`, `erpnext`, `pennylane`, `visio`), matching `declaration_gaps.rs` --
//! run with `cargo test -p contreforts-product --all-features`.

#![cfg(all(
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

use contreforts_declaration::{Declaration, declarations};

/// The connector kind's own namespace segment (e.g. "caldav"), read off a `Declaration`'s
/// `target_class` the same way `contreforts-config-api`'s own `kind_of_target_class`
/// (`src/routes/product_graph.rs:160-170`) does -- reimplemented here rather than imported
/// because that helper is a private `fn` in the parent crate's binary/lib, not part of this
/// crate's own public surface, and `product/` is a separate crate in this workspace.
fn kind_of(declaration: &Declaration) -> &'static str {
    // Derived from this build's own CONTRIBUTORS, not restated. The literal list lives in
    // exactly one place -- `product/src/lib.rs`'s `contributor_kinds_are_exactly_these` --
    // so adding a connector edits one line, not ten files.
    contreforts_product::CONTRIBUTORS
        .iter()
        .map(|c| c.kind)
        .find(|kind| {
            declaration
                .target_class
                .contains(&format!("/ontologies/{kind}#"))
        })
        .unwrap_or_else(|| {
            panic!(
                "declaration target_class {} matched no kind in CONTRIBUTORS -- \
                 PRODUCT_GRAPH_TTL only ever assembles this build's own contributors",
                declaration.target_class
            )
        })
}

/// The per-kind group counts, summed. The per-kind rows stay literal -- each is a fact about
/// one connector's own declaration.ttl, exactly the kind of expectation that must not be
/// re-derived -- but their *total* is arithmetic and is computed rather than restated.
fn expected_total_groups() -> usize {
    GROUPS_PER_KIND.iter().map(|(_, n)| n).sum()
}

/// One row per contributor. A new connector adds its row here; that is the test doing its job.
const GROUPS_PER_KIND: &[(&str, usize)] = &[
    ("caldav", 3),
    // contreforts/contreforts-workspace#3: Connection.
    ("ciso-assistant", 1),
    ("erpnext", 1),
    ("forgejo", 1),
    ("gitlab", 1),
    ("o365", 3),
    ("pennylane", 1),
    ("stalwart", 7),
    // contreforts/contreforts-workspace#8: Mirror, Result bounds.
    ("text-mirror", 2),
    ("visio", 3),
];

fn all_declarations() -> Vec<Declaration> {
    declarations(contreforts_product::PRODUCT_GRAPH_TTL).unwrap_or_else(|violations| {
        panic!(
            "PRODUCT_GRAPH_TTL is assembled from already-individually-validated \
             declaration.ttl files (assemble.rs) and must validate clean as a whole; got: \
             {violations}"
        )
    })
}

#[test]
fn every_declarations_groups_are_distinct_by_iri() {
    let declarations = all_declarations();
    assert_eq!(
        declarations.len(),
        contreforts_product::CONTRIBUTORS.len(),
        "declarations(PRODUCT_GRAPH_TTL) must return one Declaration per contributor; got {}",
        declarations.len()
    );

    // Union by IRI, NOT by label -- see this file's own module doc comment. A label-keyed
    // HashSet<String> of `group.label` would collapse the 6 "Connection" groups (and the 2
    // "Authentication", 2 "Scope") into one entry each, silently reporting 12 instead of 20
    // while looking like a passing assertion.
    let group_iris: BTreeSet<&str> = declarations
        .iter()
        .flat_map(|d| d.groups.iter().map(|g| g.iri.as_str()))
        .collect();
    assert_eq!(
        group_iris.len(),
        expected_total_groups(),
        "the union of every declaration's own groups[].iri must have exactly as many distinct \
         members as the per-kind table below accounts for; \
         got {}: {group_iris:?}",
        group_iris.len()
    );
}

#[test]
fn per_kind_group_counts_match_each_connectors_own_declaration_ttl() {
    let declarations = all_declarations();
    for &(kind, expected_count) in GROUPS_PER_KIND {
        let declaration = declarations
            .iter()
            .find(|d| kind_of(d) == kind)
            .unwrap_or_else(|| panic!("no declaration found for connector kind {kind}"));
        assert_eq!(
            declaration.groups.len(),
            expected_count,
            "{kind} must report exactly {expected_count} groups; got {} ({:?})",
            declaration.groups.len(),
            declaration
                .groups
                .iter()
                .map(|g| g.iri.as_str())
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn every_group_carries_both_a_label_and_an_order() {
    let declarations = all_declarations();
    for declaration in &declarations {
        let kind = kind_of(declaration);
        for group in &declaration.groups {
            assert!(
                group.label.is_some(),
                "{kind}'s group {} carries no rdfs:label -- every one of the real \
                 sh:PropertyGroup subjects tree-wide is confirmed (by direct inspection of \
                 every connector's own declaration.ttl) to declare one",
                group.iri
            );
            assert!(
                group.order.is_some(),
                "{kind}'s group {} carries no sh:order -- every one of the real \
                 sh:PropertyGroup subjects tree-wide is confirmed to declare one",
                group.iri
            );
            assert!(
                group.declared,
                "{kind}'s group {} must be declared (typed a sh:PropertyGroup) -- no real \
                 connector declaration has a dangling sh:group reference today",
                group.iri
            );
        }
    }
}

#[test]
fn every_top_level_propertys_group_reference_resolves_to_a_descriptor_on_its_own_declaration() {
    // No property's sh:group may point at an IRI absent from that SAME declaration's own
    // groups[] -- a reference without a descriptor is exactly the "no trace anywhere" defect
    // this issue exists to close (contreforts-workspace#19, comment 6689). Real connectors are
    // expected to have none (see the dangling-reference fixture in contreforts-core's own
    // PR 1 for the synthetic case) -- this proves that expectation, not merely restating it.
    let declarations = all_declarations();
    for declaration in &declarations {
        let kind = kind_of(declaration);
        let known_group_iris: BTreeSet<&str> =
            declaration.groups.iter().map(|g| g.iri.as_str()).collect();
        for property in &declaration.properties {
            if let Some(group_iri) = property.group.as_deref() {
                assert!(
                    known_group_iris.contains(group_iri),
                    "{kind}'s property {} (path) references sh:group {group_iri}, which does \
                     not appear in {kind}'s own groups[] ({known_group_iris:?}) -- a \
                     reference without a descriptor must not happen for a real connector",
                    property.path
                );
            }
        }
    }
}

/// contreforts-workspace#94, phase F item W3: this replaces
/// `label_and_description_are_none_for_every_real_connector_today`, which W2 wrote
/// deliberately as a `None`-pinning assertion so that W3 landing would flip it visibly (its
/// own comment: "If this assertion already fails, W3 landed out of order and the chain is
/// broken"). That is exactly what has now happened, on purpose -- W3 added `rdfs:label` and
/// `sh:description` to every contributor's own node shape, so the pinned expectation
/// (`None` for every kind) is now false by design, not by regression. This is a sanctioned
/// redefinition of that test's intent, not a weakening of it: W2's version proved the
/// pre-W3 state; this version proves the post-W3 state, with the same rigor -- every kind
/// checked individually, failures naming the kind, not a bare count.
#[test]
fn every_real_connector_has_a_non_empty_label_and_description() {
    let declarations = all_declarations();
    assert_eq!(
        declarations.len(),
        contreforts_product::CONTRIBUTORS.len(),
        "expected exactly 8 declarations, one per real connector"
    );

    let mut missing_label: Vec<&str> = Vec::new();
    let mut missing_description: Vec<&str> = Vec::new();

    for declaration in &declarations {
        let kind = kind_of(declaration);
        match declaration.label.as_deref() {
            Some(label) if !label.is_empty() => {}
            _ => missing_label.push(kind),
        }
        match declaration.description.as_deref() {
            Some(description) if !description.is_empty() => {}
            _ => missing_description.push(kind),
        }
    }

    assert!(
        missing_label.is_empty(),
        "expected every contributor's own node shape to carry a non-empty \
         rdfs:label (W3, contreforts-workspace#94); missing or empty for: {missing_label:?}"
    );
    assert!(
        missing_description.is_empty(),
        "expected every contributor's own node shape to carry a non-empty \
         sh:description (W3, contreforts-workspace#94); missing or empty for: \
         {missing_description:?}"
    );
}

/// The issue's own "Done when" for the product layer: the seven `label` values must be
/// pairwise distinct -- a picker showing the same text for two different connector kinds
/// would be exactly the "not derivable" problem W3 exists to fix, reintroduced one level up.
/// Failures name both kinds sharing a value, not just a count.
#[test]
fn the_labels_are_pairwise_distinct() {
    let declarations = all_declarations();
    let mut seen: std::collections::HashMap<String, &str> = std::collections::HashMap::new();
    for declaration in &declarations {
        let kind = kind_of(declaration);
        let label = declaration
            .label
            .as_deref()
            .unwrap_or_else(|| panic!("{kind} has no label at all -- run the presence test first"));
        if let Some(previous_kind) = seen.insert(label.to_string(), kind) {
            panic!(
                "{previous_kind} and {kind} both carry rdfs:label {label:?} -- the seven \
                 connector labels must be pairwise distinct"
            );
        }
    }
    assert_eq!(
        seen.len(),
        contreforts_product::CONTRIBUTORS.len(),
        "expected one distinct label per contributor"
    );
}

/// The issue's own "Done when": the seven `description` values must be pairwise distinct,
/// AND each must be longer than its own connector's `label` -- a description that is no
/// longer than the label it accompanies has not actually described anything beyond naming
/// it. Failures name both kinds sharing a value, or the specific kind whose description
/// fails the length check, not just a count.
#[test]
fn the_descriptions_are_pairwise_distinct_and_each_longer_than_its_own_label() {
    let declarations = all_declarations();

    let mut seen: std::collections::HashMap<String, &str> = std::collections::HashMap::new();
    for declaration in &declarations {
        let kind = kind_of(declaration);
        let label = declaration
            .label
            .as_deref()
            .unwrap_or_else(|| panic!("{kind} has no label at all -- run the presence test first"));
        let description = declaration.description.as_deref().unwrap_or_else(|| {
            panic!("{kind} has no description at all -- run the presence test first")
        });

        assert!(
            description.len() > label.len(),
            "{kind}'s sh:description ({description:?}, {} chars) must be longer than its own \
             rdfs:label ({label:?}, {} chars)",
            description.len(),
            label.len()
        );

        if let Some(previous_kind) = seen.insert(description.to_string(), kind) {
            panic!(
                "{previous_kind} and {kind} both carry sh:description {description:?} -- the \
                 connector descriptions must be pairwise distinct"
            );
        }
    }
    assert_eq!(
        seen.len(),
        contreforts_product::CONTRIBUTORS.len(),
        "expected one distinct description per contributor"
    );
}
