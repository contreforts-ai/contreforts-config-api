//! The acceptance test for the whole phase-C mechanism, not just for
//! contreforts/contreforts-config-api#6 (its follow-up comment, which added this
//! file): declaration -> build-time validation -> product graph -> runtime validator
//! -> rejected write, with no hand-maintained copy of any Turtle anywhere in this
//! file or anything it calls.
//!
//! `contreforts-kg` cannot write this test itself. It must not depend on any
//! connector crate -- so the best it can do (contreforts-kg#21) is a pasted excerpt
//! of `declaration.ttl` in its own tests: faithful the day it was written, but
//! nothing detects drift if the real declaration changes underneath it.
//! (CORRECTED 2026-08-01, contreforts-kg#45 item 3: this used to justify the "must
//! not depend on any connector crate" rule with "`contreforts-connector-stalwart`
//! already depends on `contreforts-kg`, so the reverse edge would be a cycle" --
//! false today, verified against every connector's `Cargo.toml`: none depends on
//! `contreforts-kg`. See `tests/declaration_ttl_supply_seam.rs`'s doc comment for
//! the verification. The rule itself is unaffected.)
//! `contreforts-product` is the one place in the
//! tree that depends on both the connector crate (to assemble
//! [`contreforts_product::PRODUCT_GRAPH_TTL`] from its real, on-disk
//! `declaration.ttl`) *and*, here, `contreforts-config` (as a dev-dependency only --
//! this crate's runtime job is assembly and registration, not validation) -- so it
//! is the only place this loop can be closed with no copy in the middle.
//!
//! Gated on the `forgejo` feature: without it, [`contreforts_product::PRODUCT_GRAPH_TTL`]
//! is empty (correctly -- see `src/lib.rs`'s own test), and there is no declaration
//! in it for this test to check anything real against.
//!
//! contreforts-workspace#58 D8 part 2b: rewired off `contreforts_kg::ConfigGraph`/`GraphStore`
//! (via the now-deleted `config_graph` re-export shim) onto `contreforts_config::ConfigGraph`/
//! `ConfigStore` directly -- `ConnectorValidator`/`ConnectorDeclarations` were always sourced
//! from `contreforts-declaration` underneath, already a plain (non-dev) dependency of this
//! crate. `ConfigStore::open` has no in-memory variant, so `company`/both tests now take a
//! tempdir-backed store.

#![cfg(feature = "forgejo")]

use contreforts_config::{
    CompanyConfig, ConfigGraph, ConfigStore, ForgejoConnectorConfig, all_connector_kinds,
};
use contreforts_declaration::{ConnectorDeclarations, ConnectorValidator};

fn validator() -> ConnectorValidator {
    // The real, build-time-assembled product graph -- not an excerpt, not a fixture,
    // not a copy of declaration.ttl kept anywhere by hand.
    ConnectorValidator::new(
        contreforts_product::PRODUCT_GRAPH_TTL,
        &all_connector_kinds(),
    )
    .expect(
        "contreforts_product::PRODUCT_GRAPH_TTL must be valid, well-formed SHACL -- it \
             was already validated once by contreforts-declaration at build time, so a \
             failure here would mean this crate's own build-time validation is not what it \
             claims to be",
    )
}

fn company(store: &ConfigStore) {
    // contreforts-kg#24 / contreforts-config-api#15: `add_company` queries hardcoded `core:`
    // predicates only, same as `routes/companies.rs` -- no connector's declared namespace
    // applies here.
    ConfigGraph::new(store, ConnectorDeclarations::none())
        .add_company(&CompanyConfig {
            slug: "acme".to_string(),
            name: "Acme".to_string(),
        })
        .expect("adding a company does not itself go through the connector validator");
}

#[test]
fn valid_forgejo_config_write_is_accepted_against_the_real_product_graph() {
    let validator = validator();
    let _dir = tempfile::tempdir().expect("tempdir for config store");
    let store = ConfigStore::open(_dir.path()).expect("config store opens");
    company(&store);
    // Real declarations from the same validator: this test exists to prove namespace
    // resolution and SHACL validation agree against the real product graph, so `none()` here
    // would defeat the point of the test.
    let cg = ConfigGraph::with_validator(&store, validator.declarations(), &validator);

    cg.set_forgejo_connector(
        "acme",
        &ForgejoConnectorConfig {
            label: "main".to_string(),
            url: "https://git.example.com".to_string(),
            token: "tok".to_string(),
        },
    )
    .expect("a well-formed forgejo config must be accepted by the real declaration");

    assert!(
        cg.get_forgejo_connector("acme", "main").unwrap().is_some(),
        "the accepted write must actually have landed"
    );
    assert_eq!(validator.validated_write_count(), 1);
}

#[test]
fn violating_forgejo_config_write_is_rejected_naming_the_field() {
    let validator = validator();
    let _dir = tempfile::tempdir().expect("tempdir for config store");
    let store = ConfigStore::open(_dir.path()).expect("config store opens");
    company(&store);
    // Real declarations from the same validator: this test exists to prove namespace
    // resolution and SHACL validation agree against the real product graph, so `none()` here
    // would defeat the point of the test.
    let cg = ConfigGraph::with_validator(&store, validator.declarations(), &validator);

    // `declaration.ttl`'s real `forgejo:instanceUrl` carries
    // `sh:pattern "^https?://[^\\s]+$"` -- this value has no scheme at all, so it
    // violates that pattern for real, against the real declaration.
    let err = cg
        .set_forgejo_connector(
            "acme",
            &ForgejoConnectorConfig {
                label: "main".to_string(),
                url: "not-a-url".to_string(),
                token: "tok".to_string(),
            },
        )
        .expect_err("a violating instanceUrl must be rejected, not silently accepted");

    let message = err.to_string();
    assert!(
        message.contains("forgejo"),
        "rejection must name the connector kind: {message}"
    );
    assert!(
        message.contains("instanceUrl"),
        "rejection must name the violating field: {message}"
    );

    // The rejected write must not have landed.
    assert!(cg.get_forgejo_connector("acme", "main").unwrap().is_none());

    // Printed (not asserted on verbatim, since SHACL result ordering/wording is an
    // implementation detail of shacl-rust) so the exact message is visible in
    // `cargo test -p contreforts-product --features forgejo -- --nocapture`.
    println!("end-to-end rejection message:\n{message}");
}
