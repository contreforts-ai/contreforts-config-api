//! Phase F, W6 (contreforts/contreforts-config#11), PR 2: the seven-kind half of the generic
//! declared-vocabulary connector read/write, against the **real** declarations.
//!
//! **This file does not compile against `develop`.** `ConfigGraph::get_declared_connector` /
//! `set_declared_connector` do not exist yet; PR 1
//! (`contreforts-config`, branch `nicotrak/11-w6-declared-connector-red`) carries the same
//! sanctioned RED. Once PR 1 lands and the workspace pointer is bumped, this compiles.
//!
//! ## Why these tests cannot live in `contreforts-config`
//!
//! `contreforts-config` must not depend on any connector crate — the rule documented at
//! `product/tests/end_to_end.rs:7-23` (including its 2026-08-01 correction that the *reason*
//! originally given, a dependency cycle, is false while the rule itself stands). Its
//! `[dev-dependencies]` are `tempfile` and `serde_json` only. So PR 1's guards run against
//! hand-written Turtle lookalikes: faithful the day they were written, with nothing detecting
//! drift.
//!
//! `contreforts-product` is the one crate in the tree that depends on both the connector crates
//! (to assemble [`contreforts_product::PRODUCT_GRAPH_TTL`] from their real, on-disk
//! `declaration.ttl` files) *and*, as a dev-dependency, `contreforts-config`
//! (`product/Cargo.toml`). This is the only place the loop closes with no copy in the middle.
//!
//! **The specific weakness this file exists to close.** PR 1's headline data-loss guard runs
//! against an o365 lookalike whose safety depends on two facts a copy can silently stop
//! mirroring: no flat `sh:minCount` on `o365:refreshToken`, and `sh:minCount 0` inside the
//! delegated alternative. `omitting_a_stored_secret_keeps_it_against_the_real_o365_declaration`
//! below is the same guard against the real file. If the declaration changes so that omitting
//! `refreshToken` is no longer *permitted* by SHACL, that test fails and the lookalike's
//! premise is revealed as stale — which the lookalike itself can never do.
//!
//! ## Gating
//!
//! Every test is gated on the function, `#[cfg(all(feature = ...))]` over every connector
//! features — the same gate `undeclared_connector_kinds.rs:69-77` and `declaration_gaps.rs:17-26`
//! already use. A file-level `#![cfg(feature = "forgejo")]` (as in `end_to_end.rs:35`) cannot
//! gate seven different features in one file. `contreforts-product` is `default = []`, so
//! **`cargo test -p contreforts-product --all-features` is mandatory** or every test here
//! silently does not exist.
//!
//! ## The variant rules
//!
//! Derived from `contreforts_declaration::form_schemas(PRODUCT_GRAPH_TTL)` — W4's digest of the
//! real declarations — never hand-written. PR 1 writes them by hand because a deliberately
//! trimmed fixture cannot satisfy the digest's full D2/D15/entityKind lint suite; here there is
//! no excuse, and deriving them is also what pins that the digest and the writer agree on the
//! same `sh:xone` semantics.

#![allow(clippy::too_many_lines)]
// Every test in this file is `#[cfg(all(feature = …))]`, so under `default = []` they all
// vanish and every helper below becomes dead — which `-D warnings` refuses. That is not a
// defect here the way it would be in `src/`: whether a *test helper* is reachable depends
// entirely on which cfg'd tests compiled, and gating each helper with the union of every
// test's gate is a hand-maintained list that would go stale on the next connector. The
// library keeps the strict rule; see `registry.rs::declared_name_hint`, which took the gate
// rather than an allow, and why.
//
// Only visible since contreforts/contreforts-config-api#52 made
// `cargo clippy -p contreforts-product -- -D warnings` runnable at all.
#![allow(dead_code)]
// Same cause, same reasoning: with every test cfg'd out, the imports they need are unused.
#![allow(unused_imports)]

use std::collections::{BTreeMap, BTreeSet};

use contreforts_config::{
    CaldavConnectorAuth, CaldavConnectorConfig, CisoAssistantConnectorConfig, CompanyConfig,
    ConfigGraph, ConfigStore, ErpNextConnectorConfig, ForgejoConnectorConfig,
    GitlabConnectorConfig, O365ConnectorAuth, O365ConnectorConfig, PennylaneConnectorConfig,
    StalwartConnectorConfig, TextMirrorConnectorConfig, VisioConnectorConfig, all_connector_kinds,
};
use contreforts_core::namespaces::{self, CONFIG_GRAPH, CORE_NS};
use contreforts_declaration::{ConnectorValidator, VariantRule, form_schemas};

/// Every contributor this build wired in, derived rather than restated -- the one literal list
/// lives in `product/src/lib.rs`.
///
/// This was a 7-element literal, and it kept passing after visio became the eighth contributor
/// because the loops below walk it rather than the graph: visio was simply never exercised by
/// any of them (contreforts/contreforts-workspace#92, found while decoupling these counts).
/// A silently shorter loop is the exact failure this file's own header warns about.
fn all_kinds() -> Vec<&'static str> {
    contreforts_product::CONTRIBUTORS
        .iter()
        .map(|c| c.kind)
        .collect()
}

// ── Scaffolding ──────────────────────────────────────────────────────────────

fn store() -> (tempfile::TempDir, ConfigStore) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("config_store");
    let store = ConfigStore::open(&path).expect("store opens at a fresh path");
    (dir, store)
}

fn validator() -> ConnectorValidator {
    ConnectorValidator::new(
        contreforts_product::PRODUCT_GRAPH_TTL,
        &all_connector_kinds(),
    )
    .expect("the assembled product graph is well-formed SHACL")
}

fn add_company(store: &ConfigStore, slug: &str) {
    ConfigGraph::new(
        store,
        contreforts_declaration::ConnectorDeclarations::none(),
    )
    .add_company(&CompanyConfig {
        slug: slug.to_string(),
        name: slug.to_string(),
    })
    .expect("company registers");
}

/// W4's digest of the real declarations, keyed by kind — the source of every `VariantRule` in
/// this file. Deriving rather than restating is what makes "the digest and the writer agree
/// about `sh:xone`" a checked fact rather than a hope.
fn variant_rules() -> BTreeMap<String, Vec<VariantRule>> {
    let schemas = form_schemas(contreforts_product::PRODUCT_GRAPH_TTL).expect(
        "the assembled product graph digests into form schemas (W5 asserts this at build time)",
    );
    schemas.into_iter().map(|s| (s.kind, s.variants)).collect()
}

fn patch(entries: &[(&str, &str)]) -> BTreeMap<String, Option<String>> {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_string(), Some((*v).to_string())))
        .collect()
}

/// Sorted `(predicate, object)` pairs stored on `subject_iri`, **excluding `rdf:type`** — the
/// comparison unit for the parity test, which compares two connectors at two different subjects.
fn stored_pairs(store: &ConfigStore, subject_iri: &str) -> Vec<(String, String)> {
    let sparql =
        format!("SELECT ?p ?o WHERE {{ GRAPH <{CONFIG_GRAPH}> {{ <{subject_iri}> ?p ?o }} }}");
    let mut rows: Vec<(String, String)> = store
        .select(&sparql)
        .expect("wildcard triple query succeeds")
        .into_iter()
        .map(|row| {
            let p = row.iter().find(|(k, _)| k == "p").unwrap().1.clone();
            let o = row.iter().find(|(k, _)| k == "o").unwrap().1.clone();
            (p, o)
        })
        .filter(|(p, _)| !p.ends_with("22-rdf-syntax-ns#type"))
        .collect();
    rows.sort();
    rows
}

/// The **local names** of the predicates stored on `subject_iri`, `rdf:type` excluded.
fn stored_field_locals(store: &ConfigStore, subject_iri: &str) -> BTreeSet<String> {
    stored_pairs(store, subject_iri)
        .into_iter()
        .map(|(p, _)| {
            p.rsplit(['#', '/'])
                .next()
                .expect("a predicate IRI has a local name")
                .to_string()
        })
        .collect()
}

// ── The seven kinds' full, valid patches ─────────────────────────────────────
//
// Every declared field of every kind is populated -- including the optionals that a
// round-trip-only fixture would leave `None` (`smtpRelayHost`, `customer`, `calendarHome`,
// `refreshToken`, `baseUrl`, `userPrincipal`). That is deliberate: those are exactly the
// class-(a) set, the fields optional in every applicable shape, and a fixture that omits them
// cannot see whether the write path handles them at all.
//
// URL values satisfy the seven real `sh:pattern "^https?://[^\s]+$"` constraints; the four
// stalwart integers sit inside their declared `sh:minInclusive`/`sh:maxInclusive` bounds.

fn full_patch(kind: &str) -> BTreeMap<String, Option<String>> {
    match kind {
        "erpnext" => patch(&[
            ("companyName", "Acme Ltd"),
            ("instanceUrl", "https://erp.example.com"),
            ("apiKey", "erp-key"),
            ("apiSecret", "erp-secret"),
        ]),
        "pennylane" => patch(&[
            ("token", "pennylane-token"),
            ("baseUrl", "https://pennylane.example.com"),
        ]),
        "forgejo" => patch(&[
            ("label", "main"),
            ("instanceUrl", "https://git.example.com"),
            ("token", "forgejo-token"),
        ]),
        "gitlab" => patch(&[
            ("label", "main"),
            ("instanceUrl", "https://gitlab.example.com"),
            ("token", "gitlab-token"),
        ]),
        "o365" => patch(&[
            ("label", "main"),
            ("authMode", "delegated"),
            ("token", "o365-access"),
            ("refreshToken", "o365-refresh"),
            ("userPrincipal", "user@example.com"),
            ("customer", "cust-1"),
        ]),
        "caldav" => patch(&[
            ("label", "main"),
            ("instanceUrl", "https://dav.example.com"),
            ("authMode", "basic"),
            ("username", "alice"),
            ("password", "caldav-pass"),
            ("calendarHome", "/calendars/alice/"),
            ("customer", "cust-1"),
        ]),
        "stalwart" => patch(&[
            ("label", "main"),
            ("jmapBaseUrl", "https://mail.example.com"),
            ("adminUser", "admin"),
            ("adminPass", "admin-pass"),
            ("listenPort", "8080"),
            ("stateDir", "/var/lib/stalwart"),
            ("dbPath", "/var/lib/stalwart/db"),
            ("smtpLocalHost", "localhost"),
            ("smtpLocalPort", "25"),
            ("smtpRelayHost", "relay.example.com"),
            ("smtpRelayPort", "2525"),
            ("imipAnchorDomain", "example.com"),
            ("ollamaUrl", "https://ollama.example.com"),
            ("ollamaModel", "llama3"),
            ("ollamaTimeoutSecs", "120"),
            ("customer", "cust-1"),
        ]),
        // contreforts/contreforts-workspace#92. visio was the eighth contributor and none of
        // these tests exercised it, because they walked a 7-element literal instead of the
        // contributor list -- see `all_kinds`.
        "visio" => patch(&[
            ("label", "main"),
            ("kuttBaseUrl", "https://kutt.example.com"),
            ("kuttApiKey", "kutt-key"),
            ("serviceApiKey", "svc-key"),
            ("listenPort", "8080"),
            ("customer", "cust-1"),
        ]),
        // contreforts/contreforts-workspace#3 + contreforts/contreforts-kg#7. Covered like any
        // other kind, not excluded: it has a typed setter, so nothing about it is special here.
        "ciso-assistant" => patch(&[
            ("label", "main"),
            ("instanceUrl", "https://ciso.example.com"),
            ("token", "ciso-pat"),
        ]),
        "text-mirror" => patch(&[
            ("label", "main"),
            ("mirrorRoot", "/var/lib/kb/mirror"),
            ("maxDocuments", "40"),
            ("maxExcerptsPerDocument", "3"),
        ]),
        other => panic!("no fixture for kind '{other}'"),
    }
}

/// The label argument for each kind — `None` for the two singletons, `Some("main")` otherwise.
/// Matches each kind's `ConnectorDescriptor.singleton`, which is what both new methods normalise
/// against.
fn label_for(kind: &str) -> Option<&'static str> {
    match kind {
        "erpnext" | "pennylane" => None,
        _ => Some("main"),
    }
}

/// The **same values** as `full_patch`, expressed as the typed config each `set_<kind>_connector`
/// takes, written through the typed setter. One function so the parity test cannot accidentally
/// compare two different value sets and call the agreement meaningful.
fn write_typed(cg: &ConfigGraph, company: &str, kind: &str) {
    match kind {
        "erpnext" => cg
            .set_erpnext_connector(
                company,
                &ErpNextConnectorConfig {
                    company_name: "Acme Ltd".to_string(),
                    url: "https://erp.example.com".to_string(),
                    api_key: "erp-key".to_string(),
                    api_secret: "erp-secret".to_string(),
                },
            )
            .expect("typed erpnext write"),
        "pennylane" => cg
            .set_pennylane_connector(
                company,
                &PennylaneConnectorConfig {
                    token: "pennylane-token".to_string(),
                    base_url: Some("https://pennylane.example.com".to_string()),
                },
            )
            .expect("typed pennylane write"),
        "forgejo" => cg
            .set_forgejo_connector(
                company,
                &ForgejoConnectorConfig {
                    label: "main".to_string(),
                    url: "https://git.example.com".to_string(),
                    token: "forgejo-token".to_string(),
                },
            )
            .expect("typed forgejo write"),
        "gitlab" => cg
            .set_gitlab_connector(
                company,
                &GitlabConnectorConfig {
                    label: "main".to_string(),
                    url: "https://gitlab.example.com".to_string(),
                    token: "gitlab-token".to_string(),
                },
            )
            .expect("typed gitlab write"),
        "o365" => cg
            .set_o365_connector(
                company,
                &O365ConnectorConfig {
                    label: "main".to_string(),
                    auth: O365ConnectorAuth::Delegated {
                        access_token: "o365-access".to_string(),
                        refresh_token: Some("o365-refresh".to_string()),
                    },
                    user_principal: Some("user@example.com".to_string()),
                    customer: Some("cust-1".to_string()),
                },
            )
            .expect("typed o365 write"),
        "caldav" => cg
            .set_caldav_connector(
                company,
                &CaldavConnectorConfig {
                    label: "main".to_string(),
                    url: "https://dav.example.com".to_string(),
                    auth: CaldavConnectorAuth::Basic {
                        username: "alice".to_string(),
                        password: "caldav-pass".to_string(),
                    },
                    calendar_home: Some("/calendars/alice/".to_string()),
                    customer: Some("cust-1".to_string()),
                },
            )
            .expect("typed caldav write"),
        "stalwart" => cg
            .set_stalwart_connector(
                company,
                &StalwartConnectorConfig {
                    label: "main".to_string(),
                    jmap_base_url: "https://mail.example.com".to_string(),
                    admin_user: "admin".to_string(),
                    admin_pass: "admin-pass".to_string(),
                    listen_port: 8080,
                    state_dir: "/var/lib/stalwart".to_string(),
                    db_path: "/var/lib/stalwart/db".to_string(),
                    smtp_local_host: "localhost".to_string(),
                    smtp_local_port: 25,
                    smtp_relay_host: Some("relay.example.com".to_string()),
                    smtp_relay_port: 2525,
                    imip_anchor_domain: "example.com".to_string(),
                    ollama_url: "https://ollama.example.com".to_string(),
                    ollama_model: "llama3".to_string(),
                    ollama_timeout_secs: 120,
                    customer: Some("cust-1".to_string()),
                },
            )
            .expect("typed stalwart write"),
        "visio" => cg
            .set_visio_connector(
                company,
                &VisioConnectorConfig {
                    label: "main".to_string(),
                    listen_port: 8080,
                    kutt_base_url: "https://kutt.example.com".to_string(),
                    kutt_api_key: "kutt-key".to_string(),
                    service_api_key: "svc-key".to_string(),
                    customer: Some("cust-1".to_string()),
                },
            )
            .expect("typed visio write"),
        "ciso-assistant" => cg
            .set_ciso_assistant_connector(
                company,
                &CisoAssistantConnectorConfig {
                    label: "main".to_string(),
                    url: "https://ciso.example.com".to_string(),
                    token: "ciso-pat".to_string(),
                },
            )
            .expect("typed ciso-assistant write"),
        "text-mirror" => cg
            .set_text_mirror_connector(
                company,
                &TextMirrorConnectorConfig {
                    label: "main".to_string(),
                    mirror_root: "/var/lib/kb/mirror".to_string(),
                    max_documents: 40,
                    max_excerpts_per_document: 3,
                },
            )
            .expect("typed text-mirror write"),
        other => panic!("no typed writer for kind '{other}'"),
    }
}

// ─────────────────────────────────────────────────────────────────────────────

/// **Round trip, all seven kinds.** A full valid patch through `set_declared_connector`, read
/// back through `get_declared_connector`, structurally equal to what was sent.
///
/// The patches populate every declared optional, so this also pins that the write path handles
/// the class-(a) fields (`smtpRelayHost`, `customer`, `calendarHome`, `refreshToken`, `baseUrl`,
/// `userPrincipal`) at all — a fixture leaving them `None` cannot see them.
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
fn a_full_patch_round_trips_for_all_seven_kinds() {
    let (_dir, store) = store();
    add_company(&store, "acme");
    let validator = validator();
    let cg = ConfigGraph::with_validator(&store, validator.declarations(), &validator);
    let rules = variant_rules();

    for kind in all_kinds() {
        let sent = full_patch(kind);
        cg.set_declared_connector(
            "acme",
            kind,
            label_for(kind),
            &sent,
            rules.get(kind).map(Vec::as_slice).unwrap_or_default(),
        )
        .unwrap_or_else(|e| panic!("{kind}: a full, valid patch must be accepted: {e}"));

        let read = cg
            .get_declared_connector("acme", kind, label_for(kind))
            .unwrap_or_else(|e| panic!("{kind}: read failed: {e}"))
            .unwrap_or_else(|| panic!("{kind}: the connector just written did not read back"));

        let expected: BTreeMap<String, String> = sent
            .iter()
            .map(|(k, v)| (k.clone(), v.clone().expect("the fixture has no clears")))
            .collect();
        assert_eq!(
            read, expected,
            "{kind}: the generic reader did not return what the generic writer was given"
        );
    }
}

/// **Generic write → typed read, all seven kinds.** *The bullet that stops a green suite from
/// meaning nothing.*
///
/// The typed getters mark most fields `required: true`, and `fetch_connector` puts required
/// predicates in the **main** graph pattern — `get_stalwart_connector` marks 13 of the 15 fields
/// it queries required, `get_erpnext_connector` all four — so one predicate the generic writer
/// failed to produce means no row at all and `Ok(None)`. `get_declared_connector` marks every
/// field optional by design and would still return the connector.
///
/// Without this test the two readers can disagree and only the lenient one is under test.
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
fn a_generic_write_is_readable_by_every_typed_getter() {
    let (_dir, store) = store();
    add_company(&store, "acme");
    let validator = validator();
    let cg = ConfigGraph::with_validator(&store, validator.declarations(), &validator);
    let rules = variant_rules();

    for kind in all_kinds() {
        cg.set_declared_connector(
            "acme",
            kind,
            label_for(kind),
            &full_patch(kind),
            rules.get(kind).map(Vec::as_slice).unwrap_or_default(),
        )
        .unwrap_or_else(|e| panic!("{kind}: generic write failed: {e}"));
    }

    let erpnext = cg
        .get_erpnext_connector("acme")
        .unwrap()
        .expect("erpnext: the typed getter found nothing where the generic writer wrote");
    assert_eq!(erpnext.company_name, "Acme Ltd");
    assert_eq!(erpnext.url, "https://erp.example.com");
    assert_eq!(erpnext.api_key, "erp-key");
    assert_eq!(erpnext.api_secret, "erp-secret");

    let pennylane = cg
        .get_pennylane_connector("acme")
        .unwrap()
        .expect("pennylane: the typed getter found nothing where the generic writer wrote");
    assert_eq!(pennylane.token, "pennylane-token");
    assert_eq!(
        pennylane.base_url.as_deref(),
        Some("https://pennylane.example.com")
    );

    let forgejo = cg
        .get_forgejo_connector("acme", "main")
        .unwrap()
        .expect("forgejo: the typed getter found nothing where the generic writer wrote");
    assert_eq!(forgejo.url, "https://git.example.com");
    assert_eq!(forgejo.token, "forgejo-token");

    let gitlab = cg
        .get_gitlab_connector("acme", "main")
        .unwrap()
        .expect("gitlab: the typed getter found nothing where the generic writer wrote");
    assert_eq!(gitlab.url, "https://gitlab.example.com");
    assert_eq!(gitlab.token, "gitlab-token");

    let o365 = cg
        .get_o365_connector("acme", "main")
        .unwrap()
        .expect("o365: the typed getter found nothing where the generic writer wrote");
    assert_eq!(o365.user_principal.as_deref(), Some("user@example.com"));
    assert_eq!(o365.customer.as_deref(), Some("cust-1"));
    assert!(
        matches!(
            &o365.auth,
            O365ConnectorAuth::Delegated { access_token, refresh_token }
                if access_token == "o365-access" && refresh_token.as_deref() == Some("o365-refresh")
        ),
        "o365: the generic write did not reconstruct into the typed auth union: {:?}",
        o365.auth
    );

    let caldav = cg
        .get_caldav_connector("acme", "main")
        .unwrap()
        .expect("caldav: the typed getter found nothing where the generic writer wrote");
    assert_eq!(caldav.url, "https://dav.example.com");
    assert_eq!(caldav.calendar_home.as_deref(), Some("/calendars/alice/"));
    assert_eq!(caldav.customer.as_deref(), Some("cust-1"));
    assert!(
        matches!(
            &caldav.auth,
            CaldavConnectorAuth::Basic { username, password }
                if username == "alice" && password == "caldav-pass"
        ),
        "caldav: the generic write did not reconstruct into the typed auth union: {:?}",
        caldav.auth
    );

    let stalwart = cg
        .get_stalwart_connector("acme", "main")
        .unwrap()
        .expect("stalwart: the typed getter found nothing where the generic writer wrote");
    // The 13-required kind: every one of these had to be produced by the generic write, or the
    // getter above would already have returned `None`.
    assert_eq!(stalwart.jmap_base_url, "https://mail.example.com");
    assert_eq!(stalwart.listen_port, 8080);
    assert_eq!(stalwart.smtp_local_port, 25);
    assert_eq!(stalwart.smtp_relay_port, 2525);
    assert_eq!(stalwart.ollama_timeout_secs, 120);
    assert_eq!(
        stalwart.smtp_relay_host.as_deref(),
        Some("relay.example.com")
    );
    assert_eq!(stalwart.customer.as_deref(), Some("cust-1"));
}

/// **Parity, all seven kinds:** the generic writer and the typed setter, given the same values,
/// must produce identical `(predicate, object)` sets modulo subject.
///
/// **Against two different companies, deliberately.** Writing both to the same subject would
/// make this test pass whether or not the generic path resolves anything at all: under the
/// read-merge, a generic write over a subject the typed setter had just populated would simply
/// carry the typed setter's own fields forward, and parity would hold vacuously. The issue's own
/// prescribed mutation ("change one field name in one `set_<kind>_connector`") would still pass.
/// Two companies means the generic write has nothing to inherit.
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
fn the_generic_writer_and_the_typed_setter_agree_for_all_seven_kinds() {
    let (_dir, store) = store();
    add_company(&store, "generic-co");
    add_company(&store, "typed-co");
    let validator = validator();
    let cg = ConfigGraph::with_validator(&store, validator.declarations(), &validator);
    let rules = variant_rules();

    for kind in all_kinds() {
        cg.set_declared_connector(
            "generic-co",
            kind,
            label_for(kind),
            &full_patch(kind),
            rules.get(kind).map(Vec::as_slice).unwrap_or_default(),
        )
        .unwrap_or_else(|e| panic!("{kind}: generic write failed: {e}"));
        write_typed(&cg, "typed-co", kind);

        let generic = stored_pairs(
            &store,
            &namespaces::connector_iri(kind, "generic-co", label_for(kind)),
        );
        let typed = stored_pairs(
            &store,
            &namespaces::connector_iri(kind, "typed-co", label_for(kind)),
        );

        assert!(
            !generic.is_empty(),
            "{kind}: the generic write stored nothing, so parity below would be vacuous"
        );
        assert_eq!(
            generic, typed,
            "{kind}: the generic writer and `set_{kind}_connector` stored different triples \
             from the same values. The two are the two faces of one connector -- a divergence \
             here means the config UI and the typed API disagree about where a field lives."
        );
    }
}

/// **Write-side coverage, all seven kinds:** every field name each `set_<kind>_connector` passes
/// to `write_connector` is in that kind's declared `sh:path` set.
///
/// **Mechanism, stated as the issue requires: read-back derivation.** The field names are Rust
/// string literals inside function bodies with no reflection available, so this writes a
/// **fully-populated** config through each typed setter and reads the stored predicates back off
/// the store. `ConnectorIris::field_iris` is the source for the declared side.
///
/// **What this mechanism cannot see, stated plainly:**
/// 1. A field the setter emits only on a code path this fixture does not take. For the two
///    tagged unions that would be the *other* auth variant, so both are written below —
///    `o365` delegated **and** client_credentials, `caldav` basic **and** bearer.
/// 2. A field the setter passes as `None`. Every optional in every fixture here is populated
///    (`smtpRelayHost`, `customer`, `calendarHome`, `refreshToken`, `baseUrl`, `userPrincipal`)
///    precisely because that is the class-(a) set a read-back derivation would otherwise miss —
///    which is the blind spot the issue names.
/// 3. A field name so wrong that the write already failed. `ConnectorNamespace::field_iri`
///    returns `Err` for a declared kind with no `sh:path` for a field and refuses a `CORE_NS`
///    fallback, so such a setter cannot store anything at all; the `.expect` inside
///    `write_typed` is what surfaces it.
///
/// **Do not repeat the plan's claim that the hand-listed field names have "nothing checking"
/// them — too strong.** `field_iri` already errors at runtime. What is missing, and what this
/// adds, is *static, per-kind* coverage: that check fires only with real declarations wired and
/// only for a kind an executed test actually writes. `product/tests/end_to_end.rs` exercises one
/// kind; `crates/contreforts-config/tests/config_graph.rs` uses `ConnectorDeclarations::none()`
/// in 30 places — the `Core` branch, where `field_iri` can never fail. Six of the seven kinds
/// have no drift check at all today.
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
fn every_field_the_typed_setters_write_is_declared_for_all_seven_kinds() {
    let (_dir, store) = store();
    add_company(&store, "acme");
    let validator = validator();
    let declarations = validator.declarations();
    let cg = ConfigGraph::with_validator(&store, declarations, &validator);

    let mut written: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for kind in all_kinds() {
        write_typed(&cg, "acme", kind);
        written.insert(
            kind,
            stored_field_locals(
                &store,
                &namespaces::connector_iri(kind, "acme", label_for(kind)),
            ),
        );
    }

    // Blind spot 1: the other branch of each tagged union.
    cg.set_o365_connector(
        "acme",
        &O365ConnectorConfig {
            label: "main".to_string(),
            auth: O365ConnectorAuth::ClientCredentials {
                tenant_id: "tid".to_string(),
                client_id: "cid".to_string(),
                client_secret: "csec".to_string(),
            },
            user_principal: Some("user@example.com".to_string()),
            customer: Some("cust-1".to_string()),
        },
    )
    .expect("typed o365 client_credentials write");
    written.get_mut("o365").unwrap().extend(stored_field_locals(
        &store,
        &namespaces::connector_iri("o365", "acme", Some("main")),
    ));

    cg.set_caldav_connector(
        "acme",
        &CaldavConnectorConfig {
            label: "main".to_string(),
            url: "https://dav.example.com".to_string(),
            auth: CaldavConnectorAuth::Bearer {
                token: "caldav-bearer".to_string(),
            },
            calendar_home: Some("/calendars/alice/".to_string()),
            customer: Some("cust-1".to_string()),
        },
    )
    .expect("typed caldav bearer write");
    written
        .get_mut("caldav")
        .unwrap()
        .extend(stored_field_locals(
            &store,
            &namespaces::connector_iri("caldav", "acme", Some("main")),
        ));

    // The per-kind counts the fixtures above must actually have reached. Pinned so a fixture
    // that quietly stops populating an optional -- turning this test back into the read-back
    // derivation the issue warns about -- fails here rather than passing with a smaller set.
    let expected_written_counts: [(&str, usize); 7] = [
        ("erpnext", 4),
        ("pennylane", 2),
        ("forgejo", 3),
        ("gitlab", 3),
        ("o365", 9),
        ("caldav", 8),
        ("stalwart", 16),
    ];

    for (kind, expected_count) in expected_written_counts {
        let fields = &written[kind];
        assert_eq!(
            fields.len(),
            expected_count,
            "{kind}: the fixture reached {} of the {expected_count} field names \
             `set_{kind}_connector` can write: {fields:?}. A shrunken fixture makes the \
             coverage assertion below weaker without failing it.",
            fields.len()
        );

        let declared: BTreeSet<String> = declarations
            .connector_iris(kind)
            .unwrap_or_else(|| panic!("{kind} must have a declaration in the product graph"))
            .field_iris
            .keys()
            .cloned()
            .collect();

        let undeclared: Vec<&String> = fields.difference(&declared).collect();
        assert!(
            undeclared.is_empty(),
            "{kind}: `set_{kind}_connector` writes {undeclared:?}, which its \
             `declaration.ttl` does not declare an `sh:path` for. Declared: {declared:?}"
        );
    }
}

/// **The target-KB guard, against the real declarations.** PR 1's version runs against a
/// synthetic forgejo lookalike; this is the same guard where the declaration is the real file.
///
/// `core:targetKnowledgeBase` appears in no connector's `declaration.ttl`, so it is in no kind's
/// `field_iris` and no read-merge keyed on declared fields can carry it forward. If
/// `write_connector` still wipes the whole subject, re-saving a connector destroys the link —
/// and D5's KB-delete guard (`crates/contreforts-config/tests/kb_delete_guard.rs`) keys on
/// exactly that link, so the knowledge base silently becomes deletable.
///
/// Asserted through both the generic route and the typed setter, on a **label-scoped** kind.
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
fn re_saving_a_connector_keeps_its_target_kb_link_against_the_real_declarations() {
    let (_dir, store) = store();
    add_company(&store, "acme");
    let validator = validator();
    let cg = ConfigGraph::with_validator(&store, validator.declarations(), &validator);
    let rules = variant_rules();

    // The predicate must genuinely be undeclared, or this test proves nothing about the merge.
    assert!(
        !validator
            .declarations()
            .connector_iris("forgejo")
            .expect("forgejo is declared")
            .field_iris
            .contains_key("targetKnowledgeBase"),
        "`targetKnowledgeBase` has become a declared forgejo field. The whole point of this \
         guard is that it is NOT one, so no read-merge can carry it forward -- if it is now \
         declared, this test is checking the wrong thing and change A's rationale needs \
         re-reading."
    );

    write_typed(&cg, "acme", "forgejo");
    cg.set_connector_target_kb("acme", "forgejo", Some("main"), "kb-alpha")
        .expect("target KB links");

    let conn_iri = namespaces::connector_iri("forgejo", "acme", Some("main"));
    let target_pred = format!("{CORE_NS}targetKnowledgeBase");
    let count = |s: &ConfigStore| {
        stored_pairs(s, &conn_iri)
            .into_iter()
            .filter(|(p, _)| *p == target_pred)
            .count()
    };
    assert_eq!(count(&store), 1, "precondition: the link is stored");

    cg.set_declared_connector(
        "acme",
        "forgejo",
        Some("main"),
        &patch(&[("token", "rotated-token")]),
        rules.get("forgejo").map(Vec::as_slice).unwrap_or_default(),
    )
    .expect("re-saving through the generic route succeeds");
    assert_eq!(
        count(&store),
        1,
        "the generic route destroyed `core:targetKnowledgeBase`. Stored now: {:?}",
        stored_pairs(&store, &conn_iri)
    );

    cg.set_forgejo_connector(
        "acme",
        &ForgejoConnectorConfig {
            label: "main".to_string(),
            url: "https://git.example.com".to_string(),
            token: "rotated-again".to_string(),
        },
    )
    .expect("re-saving through the typed setter succeeds");
    assert_eq!(
        count(&store),
        1,
        "the typed setter destroyed `core:targetKnowledgeBase` -- change A fixes the eleven \
         typed setters too, not only the generic route. Stored now: {:?}",
        stored_pairs(&store, &conn_iri)
    );
}

/// **The headline data-loss guard, against the real o365 declaration.** PR 1 runs this against a
/// lookalike whose premise is two facts a copy can silently stop mirroring: no flat
/// `sh:minCount` on `o365:refreshToken`, and `sh:minCount 0` inside the delegated alternative.
/// Here the declaration is the real file, so drift is detectable.
///
/// The premise is asserted first, not assumed: the omitting patch must be **accepted**. If a
/// future declaration made `refreshToken` required under `delegated`, this write would fail and
/// the test would say so — which is exactly the signal the lookalike can never give.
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
fn omitting_a_stored_secret_keeps_it_against_the_real_o365_declaration() {
    let (_dir, store) = store();
    add_company(&store, "acme");
    let validator = validator();
    let cg = ConfigGraph::with_validator(&store, validator.declarations(), &validator);
    let rules = variant_rules();
    let o365_rules = rules.get("o365").map(Vec::as_slice).unwrap_or_default();
    assert!(
        !o365_rules.is_empty(),
        "the digest reported no variant rules for o365, so the switch semantics below would \
         be untested"
    );

    cg.set_declared_connector(
        "acme",
        "o365",
        Some("main"),
        &full_patch("o365"),
        o365_rules,
    )
    .expect("the initial delegated o365 connector stores");

    // The form round trip W7 will perform: `GET` elides secrets (D8), so the client never
    // received `refreshToken` and cannot send it back. Key ABSENT, not `None`.
    let omitting = patch(&[
        ("label", "main"),
        ("authMode", "delegated"),
        ("token", "o365-access"),
        ("userPrincipal", "someone-else@example.com"),
        ("customer", "cust-1"),
    ]);
    assert!(
        !omitting.contains_key("refreshToken"),
        "the fixture must actually omit the key for this test to mean anything"
    );

    cg.set_declared_connector("acme", "o365", Some("main"), &omitting, o365_rules)
        .expect(
            "the real o365 declaration must PERMIT omitting `refreshToken` under `delegated` \
             (no flat sh:minCount; sh:minCount 0 in the delegated alternative). If this now \
             fails, the declaration changed and PR 1's synthetic lookalike is stale.",
        );

    let read = cg
        .get_declared_connector("acme", "o365", Some("main"))
        .unwrap()
        .expect("the connector exists");
    assert_eq!(
        read.get("refreshToken").map(String::as_str),
        Some("o365-refresh"),
        "omitting the `refreshToken` key deleted the stored refresh token against the REAL \
         declaration. Read back: {read:?}"
    );
    assert_eq!(
        read.get("userPrincipal").map(String::as_str),
        Some("someone-else@example.com"),
        "and the patch's own new value must still have been applied"
    );

    // And the clear, which must remain distinguishable from the omit above.
    let mut clearing = patch(&[
        ("label", "main"),
        ("authMode", "delegated"),
        ("token", "o365-access"),
    ]);
    clearing.insert("refreshToken".to_string(), None);
    cg.set_declared_connector("acme", "o365", Some("main"), &clearing, o365_rules)
        .expect("clearing an optional secret succeeds");
    let read = cg
        .get_declared_connector("acme", "o365", Some("main"))
        .unwrap()
        .expect("the connector still exists");
    assert!(
        !read.contains_key("refreshToken"),
        "an explicit `refreshToken -> None` did not clear the field against the real \
         declaration: {read:?}. `clear` and `omit` have collapsed into the same write."
    );
}

/// The variant switch against the real declarations, both unions, both directions. The
/// `sh:maxCount 0` cross-exclusion markers are in the real files (`caldav:373-374`,
/// `o365:441-442,455-457`), so an un-reconciled write is rejected by SHACL and the switch is
/// simply impossible through the generic route without reconciliation.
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
fn a_variant_switch_reconciles_against_the_real_declarations() {
    let (_dir, store) = store();
    add_company(&store, "acme");
    let validator = validator();
    let cg = ConfigGraph::with_validator(&store, validator.declarations(), &validator);
    let rules = variant_rules();

    // caldav: basic -> bearer
    let caldav_rules = rules.get("caldav").map(Vec::as_slice).unwrap_or_default();
    assert_eq!(
        caldav_rules.len(),
        2,
        "caldav declares a two-alternative sh:xone; the digest reported {} rule(s)",
        caldav_rules.len()
    );
    cg.set_declared_connector(
        "acme",
        "caldav",
        Some("main"),
        &full_patch("caldav"),
        caldav_rules,
    )
    .expect("basic caldav stores");
    cg.set_declared_connector(
        "acme",
        "caldav",
        Some("main"),
        &patch(&[("authMode", "bearer"), ("token", "caldav-bearer")]),
        caldav_rules,
    )
    .expect("switching caldav to bearer must succeed");
    let caldav_fields = stored_field_locals(
        &store,
        &namespaces::connector_iri("caldav", "acme", Some("main")),
    );
    assert!(
        !caldav_fields.contains("username") && !caldav_fields.contains("password"),
        "caldav basic-only fields survived the switch to bearer: {caldav_fields:?}"
    );
    assert!(caldav_fields.contains("token"));

    // o365: delegated -> client_credentials
    let o365_rules = rules.get("o365").map(Vec::as_slice).unwrap_or_default();
    assert_eq!(
        o365_rules.len(),
        2,
        "o365 declares a two-alternative sh:xone"
    );
    cg.set_declared_connector(
        "acme",
        "o365",
        Some("main"),
        &full_patch("o365"),
        o365_rules,
    )
    .expect("delegated o365 stores");
    cg.set_declared_connector(
        "acme",
        "o365",
        Some("main"),
        &patch(&[
            ("authMode", "client_credentials"),
            ("tenantId", "tid"),
            ("clientId", "cid"),
            ("clientSecret", "csec"),
        ]),
        o365_rules,
    )
    .expect("switching o365 to client_credentials must succeed");
    let o365_fields = stored_field_locals(
        &store,
        &namespaces::connector_iri("o365", "acme", Some("main")),
    );
    assert!(
        !o365_fields.contains("token") && !o365_fields.contains("refreshToken"),
        "o365 delegated-only fields survived the switch to client_credentials: {o365_fields:?}"
    );
    assert!(o365_fields.contains("clientSecret"));
}

/// The six kinds with no `sh:xone` must be reported by the digest as having **no** variant
/// rules — which is what makes "reconciliation is a no-op for them" a fact about the
/// declarations rather than an assumption in the writer.
///
/// contreforts/contreforts-workspace#92 added `visio` as the eighth contributor. It declares
/// no `sh:xone` (it is a flat six-field config), so it joins the no-variant group and the
/// expected total moves 7 -> 8.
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
fn exactly_caldav_and_o365_declare_variants() {
    let rules = variant_rules();
    let with_variants: BTreeSet<&str> = rules
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, _)| k.as_str())
        .collect();
    assert_eq!(
        with_variants,
        BTreeSet::from(["caldav", "o365"]),
        "exactly caldav and o365 declare an sh:xone today. erpnext, pennylane, forgejo, gitlab, \
         stalwart and visio declare none, so `set_declared_connector` receives an empty rule \
         slice for them and reconciliation must be a no-op -- an implementation that required \
         a non-empty slice would break six of the eight kinds."
    );
    assert_eq!(
        rules.len(),
        contreforts_product::CONTRIBUTORS.len(),
        "the digest must cover every contributor: {:?}",
        rules.keys().collect::<Vec<_>>()
    );
}
