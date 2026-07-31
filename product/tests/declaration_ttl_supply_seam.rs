//! Pins contreforts-core#28's supply seam end to end: a driver holding only
//! `Vec<Box<dyn ContrefortsConnector>>` (never knowing any concrete connector type, never
//! importing a connector crate's `DECLARATION_TTL` constant by name) can build a real
//! `EntityDeclarations` by calling `.source_name()`/`.declaration_ttl()` on each boxed
//! connector generically -- exactly the shape `SyncOrchestrator` (`contreforts-kg`) or a real
//! sync driver like `dslabs/erp-sync` would use, which cannot hardcode
//! `contreforts_connector_forgejo::DECLARATION_TTL` the way this crate's own
//! `tests/entity_kind_resolution.rs` and `tests/orchestrator_entity_sync.rs` do (both predate
//! this issue and both know every connector's crate name at the call site).
//!
//! `contreforts-config-api/product` is the one crate in the tree that legitimately sees both
//! every real connector's declaration (ordinary, optional dependencies gated by feature) AND
//! `contreforts-kg` (a dev-dependency only, matching `tests/end_to_end.rs`'s and
//! `tests/entity_kind_resolution.rs`'s own precedent) -- `contreforts-kg` must never depend on
//! a connector crate, and no connector crate depends on `contreforts-kg` either. VERIFIED
//! against every one of the seven connectors' `Cargo.toml` (a1, contreforts-core#28): none
//! declares a `contreforts-kg` dependency today. The claim to the contrary repeated in several
//! comments in this tree (this file's own former neighbor `tests/entity_kind_resolution.rs`
//! line 14-16; `contreforts-kg/src/entity_declarations.rs` line 8-9; both say
//! "contreforts-connector-stalwart already depends on contreforts-kg, so the reverse edge would
//! be a cycle") is DEAD: `contreforts-connector-stalwart/Cargo.toml` depends on
//! `contreforts-core`, `contreforts-config`, and `contreforts-declaration` only -- its
//! `contreforts-kg` dependency was dropped by a prior D8 rewiring (see that manifest's own
//! comment trail) and the doc comments above were never updated. No dependency cycle blocks
//! this design.
//!
//! Run with `cargo test -p contreforts-product --all-features` (or at minimum
//! `--features forgejo,o365,gitlab,caldav,pennylane,erpnext,stalwart`) -- gated below on all
//! seven, since every connector crate here is an optional dependency.
//!
//! ## Why this must be a COMBINED build, not seven isolated ones
//!
//! `tests/entity_kind_resolution.rs` already proves each connector resolves correctly in
//! ISOLATION (`from_declaration_ttl(&[("forgejo", ...)])`, one entry). This file instead builds
//! ONE `EntityDeclarations` from all seven sources in a SINGLE `from_declaration_ttl` call --
//! the shape a real driver actually uses, since it holds every configured connector at once,
//! not one at a time. This is also the scenario the issue's "union is unsafe" warning is about:
//! forgejo, gitlab, erpnext, AND pennylane all declare `contreforts:entityKind "customer"` --
//! four DIFFERENT classes sharing the identical kind value. A naive design that unioned every
//! connector's declared classes under one shared label would drop three of these four by hash
//! order (`contreforts-kg/src/entity_declarations.rs:181`'s bare `resolved.insert` has no
//! collision check) -- see this crate's own
//! `crates/contreforts-core/declaration/tests/fixtures/entity-kind-two-connectors-same-value.ttl`
//! for the fixture proving two connectors sharing a value must validate clean. Supplying each
//! connector's Turtle under its OWN `source_name()` (never unioned under one label) is exactly
//! what keeps all four "customer" classes distinct below, keyed by `(source, kind)`, not `kind`
//! alone -- this test is the proof that combining all seven in one call still resolves every
//! one of them to ITS OWN class, not a competitor's.
//!
//! ## Stalwart: no `ContrefortsConnector` impl, deliberately
//!
//! VERIFIED (a1, contreforts-core#28): `contreforts-connector-stalwart` has no
//! `impl ContrefortsConnector` anywhere in its tree (`grep -rn "impl ContrefortsConnector"
//! crates/contreforts-connector-stalwart` returns nothing; its own `tests/declaration.rs` line
//! 393-394 says so directly, and `contreforts-product`'s own `assemble::DECLARATION_ONLY_KINDS`
//! lists `"stalwart"` for exactly this reason). A real driver's
//! `Vec<Box<dyn ContrefortsConnector>>` therefore never contains a stalwart entry at all -- this
//! test does not call `.declaration_ttl()` on a stalwart connector (there is no such value to
//! call it on), it reads `contreforts_connector_stalwart::DECLARATION_TTL` directly, the same
//! way `tests/entity_kind_resolution.rs` reads every other connector's constant. What this test
//! pins is that stalwart's real, on-disk declaration -- ZERO `contreforts:entityKind` triples,
//! confirmed by `grep -n entityKind crates/contreforts-connector-stalwart/declaration.ttl`
//! returning nothing -- resolves to the case-2 CORE_NS fallback, which is the CORRECT answer
//! for this one connector (contreforts-core#28's own wording: "Stalwart returns its Turtle too
//! ... it correctly stays in case 2"), not an oversight to fix.

#![cfg(all(
    feature = "forgejo",
    feature = "o365",
    feature = "gitlab",
    feature = "caldav",
    feature = "pennylane",
    feature = "erpnext",
    feature = "stalwart"
))]

use contreforts_connector_caldav::{CaldavConfig, CaldavConnector};
use contreforts_connector_erpnext::{ERPNextConnector, ErpNextConfig};
use contreforts_connector_forgejo::{ForgejoConfig, ForgejoConnector};
use contreforts_connector_gitlab::{GitlabConfig, GitlabConnector};
use contreforts_connector_o365::{O365Config, O365Connector};
use contreforts_connector_pennylane::{DEFAULT_BASE_URL, PennylaneConfig, PennylaneConnector};
use contreforts_core::ContrefortsConnector;
use contreforts_kg::EntityDeclarations;

const CORE_NS: &str = "https://contreforts.ds-labs.org/ontologies/core#";

/// The six real connectors, boxed as `dyn ContrefortsConnector` -- exactly the type a sync
/// driver actually holds (`SyncOrchestrator::connectors`, `Vec<Box<dyn ContrefortsConnector>>`).
/// No network I/O: every one of these six `::new` constructors only builds an HTTP client with
/// static headers/tokens, never makes a call.
fn six_real_connectors() -> Vec<Box<dyn ContrefortsConnector>> {
    vec![
        Box::new(
            ForgejoConnector::new(&ForgejoConfig::new(
                "https://forgejo.example.invalid",
                "fixture-token",
            ))
            .expect("no I/O in ::new"),
        ),
        Box::new(
            ERPNextConnector::new(&ErpNextConfig {
                erpnext_url: "https://erpnext.example.invalid".into(),
                api_key: "fixture-key".into(),
                api_secret: "fixture-secret".into(),
                company: None,
                customer_group: "All Customer Groups".into(),
                territory: "All Territories".into(),
            })
            .expect("no I/O in ::new"),
        ),
        Box::new(
            GitlabConnector::new(&GitlabConfig::new(
                "https://gitlab.example.invalid",
                "fixture-token",
            ))
            .expect("no I/O in ::new"),
        ),
        Box::new(
            CaldavConnector::new(&CaldavConfig::with_basic_auth(
                "https://caldav.example.invalid/remote.php/dav",
                "fixture-user",
                "fixture-pass",
            ))
            .expect("no I/O in ::new"),
        ),
        Box::new(
            PennylaneConnector::new(&PennylaneConfig {
                token: "fixture-token".into(),
                base_url: DEFAULT_BASE_URL.to_string(),
            })
            .expect("no I/O in ::new"),
        ),
        Box::new(
            O365Connector::new(&O365Config::with_delegated_token("fixture-token"))
                .expect("no I/O in ::new"),
        ),
    ]
}

/// Builds `EntityDeclarations` the way a real driver would: reading `source_name()` and
/// `declaration_ttl()` off each boxed connector generically (never a connector crate's
/// `DECLARATION_TTL` constant imported by name), plus stalwart's constant supplied directly
/// (there is no `ContrefortsConnector` impl to call `.declaration_ttl()` on -- see this file's
/// own doc comment).
fn all_seven_entity_declarations() -> EntityDeclarations {
    let connectors = six_real_connectors();
    let mut sources: Vec<(&str, &str)> = connectors
        .iter()
        .map(|c| (c.source_name(), c.declaration_ttl()))
        .collect();
    sources.push(("stalwart", contreforts_connector_stalwart::DECLARATION_TTL));

    EntityDeclarations::from_declaration_ttl(&sources).expect(
        "all seven connectors' real, embedded declaration.ttl must parse as Turtle, combined \
         in one from_declaration_ttl call",
    )
}

/// The acceptance criterion for contreforts-core#28: built from all seven connectors' real
/// `.declaration_ttl()` at once, resolving a class IRI for one kind from EACH of the six
/// connectors that declare entity vocabulary -- every one of these six literal IRIs is asserted
/// against the resolved value, never merely `is_ok()` (the vacuous check that would also pass
/// on a silent `Ok(None)` -> CORE_NS fallback, contreforts-core#28's own warning).
///
/// Also the "union is unsafe" proof: forgejo, erpnext, and gitlab below all declare
/// `contreforts:entityKind "customer"` -- three different classes sharing the identical kind
/// value, resolved correctly and distinctly in the SAME combined `EntityDeclarations`, because
/// each is keyed by its own `source_name()`, never unioned under one shared label.
#[test]
fn combined_declarations_resolve_each_declaring_connectors_own_class_iri() {
    let declarations = all_seven_entity_declarations();

    let expectations = [
        (
            "forgejo",
            "customer",
            "https://contreforts.ds-labs.org/ontologies/forgejo#Organization",
        ),
        (
            "erpnext",
            "customer",
            "https://contreforts.ds-labs.org/ontologies/erpnext#Customer",
        ),
        (
            "gitlab",
            "customer",
            "https://contreforts.ds-labs.org/ontologies/gitlab#Group",
        ),
        (
            "caldav",
            "calendar",
            "https://contreforts.ds-labs.org/ontologies/caldav#Calendar",
        ),
        (
            "pennylane",
            "customer",
            "https://contreforts.ds-labs.org/ontologies/pennylane#Customer",
        ),
        (
            "o365",
            "calendar",
            "https://contreforts.ds-labs.org/ontologies/o365#Calendar",
        ),
    ];

    for (source, kind, expected_class_iri) in expectations {
        let resolved = declarations
            .resolve_class_iri(source, kind)
            .unwrap_or_else(|e| {
                panic!("resolving {source}'s declared class for kind \"{kind}\" failed: {e}")
            });
        assert_eq!(
            resolved, expected_class_iri,
            "{source}'s own declaration_ttl(), supplied through the ContrefortsConnector trait \
             method (contreforts-core#28), should resolve kind \"{kind}\" to its own class \
             <{expected_class_iri}> -- got <{resolved}>. This fails naming the wrong IRI if \
             {source}'s override returns \"\" (falls to CORE_NS, not this literal) or if it \
             returns a DIFFERENT connector's Turtle (resolves to that connector's class \
             instead)."
        );
    }
}

/// Stalwart is the one connector where the case-2 CORE_NS fallback is the CORRECT answer
/// (contreforts-core#28's own wording), not an oversight: its real declaration.ttl carries zero
/// `contreforts:entityKind` triples. Resolved for "customer" specifically -- the same kind value
/// forgejo, erpnext, and gitlab all declare above -- to prove stalwart's per-connector,
/// per-source resolution does not leak another connector's declared class for the identical
/// kind string; `(source, kind)` keying, not bare `kind`, is what keeps these independent.
#[test]
fn stalwart_has_no_entity_vocabulary_and_resolves_to_the_core_ns_fallback() {
    let declarations = all_seven_entity_declarations();

    let resolved = declarations
        .resolve_class_iri("stalwart", "customer")
        .unwrap_or_else(|e| {
            panic!(
                "resolving stalwart's (undeclared) class for kind \"customer\" must succeed \
                 with the case-2 CORE_NS fallback, not error: {e}"
            )
        });

    assert_eq!(
        resolved,
        format!("{CORE_NS}customer"),
        "stalwart declares no contreforts:entityKind at all (declaration-only connector, no \
         ContrefortsConnector impl) -- resolving its \"customer\" kind must fall back to \
         namespaces::doctype_iri's plain CORE_NS shape <{CORE_NS}customer>, not silently pick \
         up forgejo's/erpnext's/gitlab's declared class for the same kind value -- got \
         <{resolved}>.",
    );
}
