//! RED for the remaining item of contreforts/contreforts-kg#30 (phase E's S3/S4
//! knowledge-graph half, contreforts-workspace#20): Forgejo's and O365's real, on-disk
//! `declaration.ttl` do not yet carry `contreforts:entityKind`, so `contreforts-kg`'s
//! `EntityDeclarations::from_declaration_ttl` -- the resolver contreforts-kg#30/#31 built and
//! shipped -- has no real declaration to resolve against. This file proves that against the
//! real, embedded `DECLARATION_TTL` from each connector crate, not a hand-copied excerpt or a
//! synthetic fixture (contreforts-kg#31's own acceptance tests already cover the synthetic
//! shape; the gap this pins is that neither real connector has actually adopted it yet).
//!
//! `contreforts-config-api/product` is the one place in the tree that legitimately sees both a
//! real connector's declaration (an ordinary dependency, so its build.rs can assemble
//! `PRODUCT_GRAPH_TTL`) and `contreforts-kg` (a dev-dependency only here, matching
//! `tests/end_to_end.rs`'s own precedent) -- `contreforts-kg` itself must never depend on a
//! connector crate (`contreforts-connector-stalwart` already depends on `contreforts-kg`, so
//! the reverse edge would be a cycle, contreforts-workspace#28 fact 2), and a connector crate
//! must never depend on `contreforts-kg` either (contreforts-config-api#26: six such tests were
//! deleted for exactly that layering violation).
//!
//! Gated on the `forgejo` and `o365` features, matching `tests/end_to_end.rs`'s own gating
//! idiom -- without both, the relevant `DECLARATION_TTL` constant does not exist to import.
//! Run with `cargo test -p contreforts-product --all-features` (or at minimum
//! `--features forgejo,o365`).

#![cfg(all(feature = "forgejo", feature = "o365"))]

use contreforts_core::EntityKind;
use contreforts_kg::EntityDeclarations;

const CORE_NS: &str = "https://contreforts.ds-labs.org/ontologies/core#";

/// Forgejo's real `declaration.ttl` declares `forgejo:Organization`/`Repository`/`Issue` for
/// `EntityKind::CUSTOMER`/`PROJECT`/`ISSUE` respectively (declaration.ttl's own §2 comment,
/// verbatim against `connector.rs`'s match block) -- but carries no `contreforts:entityKind`
/// today, so `EntityDeclarations::from_declaration_ttl` cannot see the correspondence, and
/// every one of these three kinds falls back to case 2 (`namespaces::doctype_iri(kind)`,
/// `CORE_NS`), exactly as if forgejo had declared no entity vocabulary at all.
#[test]
fn forgejo_entity_declarations_resolve_the_declared_class_for_each_kind() {
    let declarations = EntityDeclarations::from_declaration_ttl(&[(
        "forgejo",
        contreforts_connector_forgejo::DECLARATION_TTL,
    )])
    .expect("forgejo's real, embedded declaration.ttl must parse as Turtle");

    let expectations = [
        (
            EntityKind::CUSTOMER,
            "https://contreforts.ds-labs.org/ontologies/forgejo#Organization",
        ),
        (
            EntityKind::PROJECT,
            "https://contreforts.ds-labs.org/ontologies/forgejo#Repository",
        ),
        (
            EntityKind::ISSUE,
            "https://contreforts.ds-labs.org/ontologies/forgejo#Issue",
        ),
    ];

    for (kind, expected_class_iri) in expectations {
        let resolved = declarations
            .resolve_class_iri("forgejo", kind.as_str())
            .unwrap_or_else(|e| {
                panic!(
                    "resolving forgejo's declared class for EntityKind \"{}\" failed: {e}",
                    kind.as_str()
                )
            });
        assert_eq!(
            resolved,
            expected_class_iri,
            "forgejo's own declared entity vocabulary should resolve EntityKind \"{}\" to its \
             own class <{expected_class_iri}>, not fall back to CORE_NS minting -- got \
             <{resolved}>. This requires forgejo's real declaration.ttl to carry \
             contreforts:entityKind \"{}\" on that class (contreforts-kg#30's remaining item).",
            kind.as_str(),
            kind.as_str()
        );
    }
}

/// O365's real `declaration.ttl` declares `o365:Calendar`/`Event` for
/// `EntityKind::CALENDAR`/`CALENDAR_EVENT` -- same gap as forgejo's, above.
#[test]
fn o365_entity_declarations_resolve_the_declared_class_for_each_kind() {
    let declarations = EntityDeclarations::from_declaration_ttl(&[(
        "o365",
        contreforts_connector_o365::DECLARATION_TTL,
    )])
    .expect("o365's real, embedded declaration.ttl must parse as Turtle");

    let expectations = [
        (
            EntityKind::CALENDAR,
            "https://contreforts.ds-labs.org/ontologies/o365#Calendar",
        ),
        (
            EntityKind::CALENDAR_EVENT,
            "https://contreforts.ds-labs.org/ontologies/o365#Event",
        ),
    ];

    for (kind, expected_class_iri) in expectations {
        let resolved = declarations
            .resolve_class_iri("o365", kind.as_str())
            .unwrap_or_else(|e| {
                panic!(
                    "resolving o365's declared class for EntityKind \"{}\" failed: {e}",
                    kind.as_str()
                )
            });
        assert_eq!(
            resolved,
            expected_class_iri,
            "o365's own declared entity vocabulary should resolve EntityKind \"{}\" to its own \
             class <{expected_class_iri}>, not fall back to CORE_NS minting -- got \
             <{resolved}>. This requires o365's real declaration.ttl to carry \
             contreforts:entityKind \"{}\" on that class (contreforts-kg#30's remaining item).",
            kind.as_str(),
            kind.as_str()
        );
    }
}

/// The reconciler's consolidation key (contreforts-kg#30 ruling: `resolve_consolidation_key`)
/// must read forgejo's declared `skos:exactMatch` alignment target for `EntityKind::ISSUE`, and
/// that target must be the lowercase-kebab `core:issue` `EntityKind::as_str()` mints today, not
/// forgejo's stale pre-core#18 `core:Issue`. Pins point 2 (the alignment-label fix) and point 3
/// (the resolver actually using it) together: this fails today for two independent reasons --
/// no `contreforts:entityKind` at all (so resolution falls back to raw `"issue"`), and even once
/// that is added, the still-CamelCase alignment target would resolve to `core#Issue`, not
/// `core#issue`.
#[test]
fn forgejo_issue_consolidation_key_resolves_to_the_lowercase_core_alignment_entitykind_mints() {
    let declarations = EntityDeclarations::from_declaration_ttl(&[(
        "forgejo",
        contreforts_connector_forgejo::DECLARATION_TTL,
    )])
    .expect("forgejo's real, embedded declaration.ttl must parse as Turtle");

    let key = declarations
        .resolve_consolidation_key("forgejo", EntityKind::ISSUE.as_str())
        .unwrap_or_else(|e| panic!("resolving forgejo's issue consolidation key failed: {e}"));

    let expected = format!("{CORE_NS}{}", EntityKind::ISSUE.as_str());
    assert_eq!(
        key, expected,
        "forgejo:Issue's declared skos:exactMatch alignment should make the reconciler's \
         consolidation key <{expected}> (EntityKind::ISSUE.as_str(), lowercase-kebab per \
         contreforts-core#18) -- got {key:?}. Today this returns the raw kind string \
         (\"issue\", case 2's undeclared-connector fallback) because forgejo's declaration \
         carries no contreforts:entityKind at all; once that is added, it must also resolve \
         through the corrected lowercase core:issue alignment target, not the stale core:Issue."
    );
}
