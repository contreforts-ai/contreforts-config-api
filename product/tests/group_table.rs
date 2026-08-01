//! RED for contreforts/contreforts-core#33, phase F item W2, PR 2: the cross-connector
//! assertions over `Declaration.groups`/`label`/`description` that `contreforts-declaration`
//! itself cannot make (it deliberately depends on only `shacl-rust`, `oxigraph`, `thiserror`,
//! `tracing` -- it cannot see `contreforts_product::PRODUCT_GRAPH_TTL` or any connector crate).
//! `crates/contreforts-config-api/product/` is where the assembled graph exists and where every
//! existing cross-connector test already lives (see `tests/declaration_gaps.rs`).
//!
//! The single most important discipline in this file, same as PR 1's: assert on group IRIs,
//! never on labels. Only 10 distinct label strings cover the 17 real sh:PropertyGroup subjects
//! tree-wide ("Connection" alone appears 6 times: caldav, erpnext, forgejo, gitlab, o365,
//! pennylane all name their first group "Connection") -- a label-keyed set would silently
//! under-count 17 as 10 while reporting green.
//!
//! Gated on every connector feature this crate enables (`forgejo`, `stalwart`, `gitlab`,
//! `caldav`, `o365`, `erpnext`, `pennylane`), matching `declaration_gaps.rs:18-26` exactly --
//! run with `cargo test -p contreforts-product --all-features`.

#![cfg(all(
    feature = "forgejo",
    feature = "stalwart",
    feature = "gitlab",
    feature = "caldav",
    feature = "o365",
    feature = "erpnext",
    feature = "pennylane"
))]

use std::collections::BTreeSet;

use contreforts_declaration::{Declaration, declarations};

/// The connector kind's own namespace segment (e.g. "caldav"), read off a `Declaration`'s
/// `target_class` the same way `contreforts-config-api`'s own `kind_of_target_class`
/// (`src/routes/product_graph.rs:160-170`) does -- reimplemented here rather than imported
/// because that helper is a private `fn` in the parent crate's binary/lib, not part of this
/// crate's own public surface, and `product/` is a separate crate in this workspace.
fn kind_of(declaration: &Declaration) -> &'static str {
    const KNOWN_KINDS: [&str; 7] = [
        "caldav",
        "erpnext",
        "forgejo",
        "gitlab",
        "o365",
        "pennylane",
        "stalwart",
    ];
    KNOWN_KINDS
        .into_iter()
        .find(|kind| {
            declaration
                .target_class
                .contains(&format!("/ontologies/{kind}#"))
        })
        .unwrap_or_else(|| {
            panic!(
                "declaration target_class {} did not match any of the 7 known connector \
                 kinds -- PRODUCT_GRAPH_TTL should only ever assemble these seven",
                declaration.target_class
            )
        })
}

fn all_seven_declarations() -> Vec<Declaration> {
    declarations(contreforts_product::PRODUCT_GRAPH_TTL).unwrap_or_else(|violations| {
        panic!(
            "PRODUCT_GRAPH_TTL is assembled from 7 already-individually-validated \
             declaration.ttl files (assemble.rs) and must validate clean as a whole; got: \
             {violations}"
        )
    })
}

#[test]
fn seven_declarations_seventeen_distinct_group_iris() {
    let declarations = all_seven_declarations();
    assert_eq!(
        declarations.len(),
        7,
        "declarations(PRODUCT_GRAPH_TTL) must return exactly 7 Declarations, one per \
         enabled connector feature; got {}",
        declarations.len()
    );

    // Union by IRI, NOT by label -- see this file's own module doc comment. A label-keyed
    // HashSet<String> of `group.label` would collapse the 6 "Connection" groups (and the 2
    // "Authentication", 2 "Scope") into one entry each, silently reporting 10 instead of 17
    // while looking like a passing assertion.
    let group_iris: BTreeSet<&str> = declarations
        .iter()
        .flat_map(|d| d.groups.iter().map(|g| g.iri.as_str()))
        .collect();
    assert_eq!(
        group_iris.len(),
        17,
        "the union of every declaration's own groups[].iri must have exactly 17 distinct \
         members (caldav 3, erpnext 1, forgejo 1, gitlab 1, o365 3, pennylane 1, stalwart 7); \
         got {}: {group_iris:?}",
        group_iris.len()
    );
}

#[test]
fn per_kind_group_counts_match_each_connectors_own_declaration_ttl() {
    let declarations = all_seven_declarations();
    let expected: [(&str, usize); 7] = [
        ("caldav", 3),
        ("erpnext", 1),
        ("forgejo", 1),
        ("gitlab", 1),
        ("o365", 3),
        ("pennylane", 1),
        ("stalwart", 7),
    ];
    for (kind, expected_count) in expected {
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
fn all_seventeen_groups_carry_both_a_label_and_an_order() {
    let declarations = all_seven_declarations();
    for declaration in &declarations {
        let kind = kind_of(declaration);
        for group in &declaration.groups {
            assert!(
                group.label.is_some(),
                "{kind}'s group {} carries no rdfs:label -- every one of the 17 real \
                 sh:PropertyGroup subjects tree-wide is confirmed (by direct inspection of \
                 every connector's own declaration.ttl) to declare one",
                group.iri
            );
            assert!(
                group.order.is_some(),
                "{kind}'s group {} carries no sh:order -- every one of the 17 real \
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
    let declarations = all_seven_declarations();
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

#[test]
fn label_and_description_are_none_for_every_real_connector_today() {
    // W3 (gated on this issue) is what fills these in on the seven real node shapes. If this
    // assertion already fails, W3 landed out of order and the chain is broken -- see the
    // issue's own "Done when" bullet for PR 2.
    let declarations = all_seven_declarations();
    for declaration in &declarations {
        let kind = kind_of(declaration);
        assert_eq!(
            declaration.label, None,
            "{kind}'s own node shape carries no sh:name/rdfs:label today; label must be None"
        );
        assert_eq!(
            declaration.description, None,
            "{kind}'s own node shape carries no sh:description today; description must be \
             None"
        );
    }
}
