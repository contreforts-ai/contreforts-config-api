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
//! connector crate, and a connector crate must never depend on `contreforts-kg` either
//! (contreforts-config-api#26: six such tests were deleted for exactly that layering
//! violation).
//!
//! CORRECTED 2026-08-01 (contreforts-kg#45 item 3, stale-claim instance 4): this paragraph
//! previously gave "`contreforts-connector-stalwart` already depends on `contreforts-kg`, so the
//! reverse edge would be a cycle" as the reason `contreforts-kg` must never depend on a
//! connector crate. That premise is false: no connector's `Cargo.toml` depends on
//! `contreforts-kg` today (verified across all seven; stalwart's dependency was dropped by a
//! prior D8 rewiring -- see `tests/declaration_ttl_supply_seam.rs`'s doc comment for the
//! verification). The layering rule itself (`contreforts-kg` never depends on a connector
//! crate) still holds -- it just no longer rests on a cycle that does not exist.
//!
//! Gated on the `forgejo` and `o365` features, matching `tests/end_to_end.rs`'s own gating
//! idiom -- without both, the relevant `DECLARATION_TTL` constant does not exist to import.
//! Run with `cargo test -p contreforts-product --all-features` (or at minimum
//! `--features forgejo,o365`).
//!
//! contreforts-workspace#87 (E4) extends this file with the analogous resolver tests for
//! the four OTHER connectors that gained an entity vocabulary in that rollout -- gitlab,
//! caldav, pennylane, erpnext (stalwart is deliberately excluded: it has no
//! `impl ContrefortsConnector` and constructs no `EntityKind` at all, so there is nothing
//! for this resolver to resolve -- see contreforts-connector-stalwart's own
//! `tests/declaration.rs::declaration_mints_no_entity_kind_predicate`). The `#![cfg]` gate
//! below is widened accordingly: without all six features the relevant `DECLARATION_TTL`
//! constants do not exist to import. Note (per #87's own "Done when" list) that
//! `EntityDeclarations` still has NO PRODUCTION CALLER anywhere in the tree -- every real
//! entry point defaults to `EntityDeclarations::none()` (contreforts-kg#30's own finding,
//! unchanged by this file) -- so this test file remains the only thing that exercises any
//! of these six connectors' declared entity vocabulary at all; this rollout does not make
//! entity-kind resolution live.

#![cfg(all(
    feature = "forgejo",
    feature = "o365",
    feature = "gitlab",
    feature = "caldav",
    feature = "pennylane",
    feature = "erpnext"
))]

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

// ── contreforts-workspace#87 (E4): the same shape of proof, for the four connectors that ──
// ── rollout gives an entity vocabulary. Each connector's own tests/declaration.rs proves  ──
// ── the DECLARED Turtle shape is right; these prove contreforts-kg's RESOLVER actually    ──
// ── reads it correctly end-to-end, exactly as the forgejo/o365 tests above do.            ──
//
// IMPORTANT non-vacuousness note (contreforts-workspace#87's own mandatory-mutation-testing
// rule): `EntityDeclarations::resolve_consolidation_key`'s undeclared-connector fallback
// (`namespaces::doctype_iri`, contreforts-kg's own `case 2`) is `format!("{CORE_NS}{kind}")` --
// bit-for-bit the SAME string a *correctly declared* skos:exactMatch/closeMatch alignment
// would also produce, for any of these four brand-new connectors (unlike forgejo's own test
// above, which could rely on a pre-existing stale CamelCase alignment stub to force a visible
// difference). A standalone test asserting only the consolidation key would therefore pass
// whether or not the declaration carries any entityKind/alignment at all -- exactly the
// "passes because nothing changed" failure #87 warns about. Every consolidation-key
// assertion below is therefore folded into the SAME test function as its connector's
// `resolve_class_iri` assertions: `resolve_class_iri` genuinely fails today (falls back to a
// CORE_NS IRI instead of the connector's own class), so the whole test function fails before
// ever reaching the consolidation-key assertion -- and once `resolve_class_iri` passes (a
// real declared class was found), the consolidation-key assertion is no longer coincidental:
// it now exercises the real alignment-following code path, independently mutation-tested
// below (removing/misdirecting the alignment while keeping the class+entityKind still makes
// only the consolidation-key assertion fail, naming the mismatch).

/// GitLab's real `declaration.ttl` declares `gitlab:Group`/`Project`/`Issue` for
/// `EntityKind::CUSTOMER`/`PROJECT`/`ISSUE` respectively (connector.rs's dispatch,
/// group_to_doc/project_to_doc/issue_to_doc) -- but carries no `contreforts:entityKind`
/// today, so every one of these three kinds falls back to case 2 (CORE_NS minting), exactly
/// as if GitLab had declared no entity vocabulary at all. Also proves gitlab:Issue's declared
/// `skos:exactMatch` alignment makes the reconciler's consolidation key the lowercase-kebab
/// `core:issue` `EntityKind::as_str()` mints, mirroring forgejo's own issue test above -- see
/// this file's own non-vacuousness note for why that assertion is folded in here rather than
/// left standalone.
#[test]
fn gitlab_entity_declarations_resolve_the_declared_class_for_each_kind() {
    let declarations = EntityDeclarations::from_declaration_ttl(&[(
        "gitlab",
        contreforts_connector_gitlab::DECLARATION_TTL,
    )])
    .expect("gitlab's real, embedded declaration.ttl must parse as Turtle");

    let expectations = [
        (
            EntityKind::CUSTOMER,
            "https://contreforts.ds-labs.org/ontologies/gitlab#Group",
        ),
        (
            EntityKind::PROJECT,
            "https://contreforts.ds-labs.org/ontologies/gitlab#Project",
        ),
        (
            EntityKind::ISSUE,
            "https://contreforts.ds-labs.org/ontologies/gitlab#Issue",
        ),
    ];

    for (kind, expected_class_iri) in expectations {
        let resolved = declarations
            .resolve_class_iri("gitlab", kind.as_str())
            .unwrap_or_else(|e| {
                panic!(
                    "resolving gitlab's declared class for EntityKind \"{}\" failed: {e}",
                    kind.as_str()
                )
            });
        assert_eq!(
            resolved,
            expected_class_iri,
            "gitlab's own declared entity vocabulary should resolve EntityKind \"{}\" to its \
             own class <{expected_class_iri}>, not fall back to CORE_NS minting -- got \
             <{resolved}>.",
            kind.as_str()
        );
    }

    let key = declarations
        .resolve_consolidation_key("gitlab", EntityKind::ISSUE.as_str())
        .unwrap_or_else(|e| panic!("resolving gitlab's issue consolidation key failed: {e}"));
    let expected_key = format!("{CORE_NS}{}", EntityKind::ISSUE.as_str());
    assert_eq!(
        key, expected_key,
        "gitlab:Issue's declared skos:exactMatch alignment should make the reconciler's \
         consolidation key <{expected_key}> -- got {key:?}. This assertion only means \
         something because resolve_class_iri, above, already proved a real declared class \
         (not the undeclared fallback) was found for EntityKind::ISSUE."
    );
}

/// CalDAV's real `declaration.ttl` declares `caldav:Calendar`/`Event` for
/// `EntityKind::CALENDAR`/`CALENDAR_EVENT` -- same shape as O365's own two kinds. Also proves
/// caldav:Event's declared `skos:exactMatch` alignment makes the reconciler's consolidation
/// key the lowercase-kebab `core:calendar-event` `EntityKind::as_str()` mints (folded in for
/// the same non-vacuousness reason as gitlab's test above).
#[test]
fn caldav_entity_declarations_resolve_the_declared_class_for_each_kind() {
    let declarations = EntityDeclarations::from_declaration_ttl(&[(
        "caldav",
        contreforts_connector_caldav::DECLARATION_TTL,
    )])
    .expect("caldav's real, embedded declaration.ttl must parse as Turtle");

    let expectations = [
        (
            EntityKind::CALENDAR,
            "https://contreforts.ds-labs.org/ontologies/caldav#Calendar",
        ),
        (
            EntityKind::CALENDAR_EVENT,
            "https://contreforts.ds-labs.org/ontologies/caldav#Event",
        ),
    ];

    for (kind, expected_class_iri) in expectations {
        let resolved = declarations
            .resolve_class_iri("caldav", kind.as_str())
            .unwrap_or_else(|e| {
                panic!(
                    "resolving caldav's declared class for EntityKind \"{}\" failed: {e}",
                    kind.as_str()
                )
            });
        assert_eq!(
            resolved,
            expected_class_iri,
            "caldav's own declared entity vocabulary should resolve EntityKind \"{}\" to its \
             own class <{expected_class_iri}>, not fall back to CORE_NS minting -- got \
             <{resolved}>.",
            kind.as_str()
        );
    }

    let key = declarations
        .resolve_consolidation_key("caldav", EntityKind::CALENDAR_EVENT.as_str())
        .unwrap_or_else(|e| {
            panic!("resolving caldav's calendar-event consolidation key failed: {e}")
        });
    let expected_key = format!("{CORE_NS}{}", EntityKind::CALENDAR_EVENT.as_str());
    assert_eq!(
        key, expected_key,
        "caldav:Event's declared skos:exactMatch alignment should make the reconciler's \
         consolidation key <{expected_key}> -- got {key:?}. This assertion only means \
         something because resolve_class_iri, above, already proved a real declared class \
         was found for EntityKind::CALENDAR_EVENT."
    );
}

/// Pennylane's real `declaration.ttl` declares all eight classes `pennylane_path()`
/// (connector.rs:18-38) actually maps to a Pennylane API path. Also proves
/// pennylane:Customer's declared `skos:closeMatch` (not `exactMatch` -- unlike ERPNext's
/// always-company Customer doctype, a Pennylane customer may be an individual, per
/// `raw_to_doc`'s `first_name`/`last_name` fallback, connector.rs:314-323) alignment makes
/// the reconciler's consolidation key `core:customer`, proving `resolve_consolidation_key`
/// follows `closeMatch` too, not only `exactMatch`.
#[test]
fn pennylane_entity_declarations_resolve_the_declared_class_for_each_kind() {
    let declarations = EntityDeclarations::from_declaration_ttl(&[(
        "pennylane",
        contreforts_connector_pennylane::DECLARATION_TTL,
    )])
    .expect("pennylane's real, embedded declaration.ttl must parse as Turtle");

    const PENNYLANE_NS: &str = "https://contreforts.ds-labs.org/ontologies/pennylane#";
    let expectations = [
        (EntityKind::CUSTOMER, "Customer"),
        (EntityKind::CONTACT, "Contact"),
        (EntityKind::INVOICE, "CustomerInvoice"),
        (EntityKind::COMPANY, "Company"),
        (EntityKind::CUSTOMER_GROUP, "CustomerGroup"),
        (EntityKind::TERRITORY, "Territory"),
        (EntityKind::ITEM, "Product"),
        (EntityKind::QUOTATION, "Quote"),
    ];

    for (kind, local_name) in expectations {
        let expected_class_iri = format!("{PENNYLANE_NS}{local_name}");
        let resolved = declarations
            .resolve_class_iri("pennylane", kind.as_str())
            .unwrap_or_else(|e| {
                panic!(
                    "resolving pennylane's declared class for EntityKind \"{}\" failed: {e}",
                    kind.as_str()
                )
            });
        assert_eq!(
            resolved,
            expected_class_iri,
            "pennylane's own declared entity vocabulary should resolve EntityKind \"{}\" to \
             its own class <{expected_class_iri}>, not fall back to CORE_NS minting -- got \
             <{resolved}>.",
            kind.as_str()
        );
    }

    let key = declarations
        .resolve_consolidation_key("pennylane", EntityKind::CUSTOMER.as_str())
        .unwrap_or_else(|e| panic!("resolving pennylane's customer consolidation key failed: {e}"));
    let expected_key = format!("{CORE_NS}{}", EntityKind::CUSTOMER.as_str());
    assert_eq!(
        key, expected_key,
        "pennylane:Customer's declared skos:closeMatch alignment should make the reconciler's \
         consolidation key <{expected_key}> -- got {key:?}. This assertion only means \
         something because resolve_class_iri, above, already proved a real declared class \
         was found for EntityKind::CUSTOMER."
    );
}

/// ERPNext's real `declaration.ttl` declares all fifteen classes -- ALL of core's 15
/// EntityKind constants -- since `erpnext_doctype()` (connector.rs:43-77) recognizes every
/// one of them. Also proves erpnext:Customer's declared `skos:exactMatch` alignment makes
/// the reconciler's consolidation key `core:customer`.
#[test]
fn erpnext_entity_declarations_resolve_the_declared_class_for_each_kind() {
    let declarations = EntityDeclarations::from_declaration_ttl(&[(
        "erpnext",
        contreforts_connector_erpnext::DECLARATION_TTL,
    )])
    .expect("erpnext's real, embedded declaration.ttl must parse as Turtle");

    const ERPNEXT_NS: &str = "https://contreforts.ds-labs.org/ontologies/erpnext#";
    let expectations = [
        (EntityKind::CUSTOMER, "Customer"),
        (EntityKind::CONTACT, "Contact"),
        (EntityKind::INVOICE, "SalesInvoice"),
        (EntityKind::COMPANY, "Company"),
        (EntityKind::CUSTOMER_GROUP, "CustomerGroup"),
        (EntityKind::TERRITORY, "Territory"),
        (EntityKind::PROJECT, "Project"),
        (EntityKind::ISSUE, "Issue"),
        (EntityKind::ITEM, "Item"),
        (EntityKind::QUOTATION, "Quotation"),
        (EntityKind::MEETING, "Meeting"),
        (EntityKind::RESOLUTION, "Resolution"),
        (EntityKind::CALENDAR, "Calendar"),
        (EntityKind::CALENDAR_EVENT, "CalendarEvent"),
        (EntityKind::INTERACTION, "Interaction"),
    ];
    assert_eq!(
        expectations.len(),
        15,
        "sanity: this test must cover all 15 of core's EntityKind constants"
    );

    for (kind, local_name) in expectations {
        let expected_class_iri = format!("{ERPNEXT_NS}{local_name}");
        let resolved = declarations
            .resolve_class_iri("erpnext", kind.as_str())
            .unwrap_or_else(|e| {
                panic!(
                    "resolving erpnext's declared class for EntityKind \"{}\" failed: {e}",
                    kind.as_str()
                )
            });
        assert_eq!(
            resolved,
            expected_class_iri,
            "erpnext's own declared entity vocabulary should resolve EntityKind \"{}\" to its \
             own class <{expected_class_iri}>, not fall back to CORE_NS minting -- got \
             <{resolved}>.",
            kind.as_str()
        );
    }

    let key = declarations
        .resolve_consolidation_key("erpnext", EntityKind::CUSTOMER.as_str())
        .unwrap_or_else(|e| panic!("resolving erpnext's customer consolidation key failed: {e}"));
    let expected_key = format!("{CORE_NS}{}", EntityKind::CUSTOMER.as_str());
    assert_eq!(
        key, expected_key,
        "erpnext:Customer's declared skos:exactMatch alignment should make the reconciler's \
         consolidation key <{expected_key}> -- got {key:?}. This assertion only means \
         something because resolve_class_iri, above, already proved a real declared class \
         was found for EntityKind::CUSTOMER."
    );
}
