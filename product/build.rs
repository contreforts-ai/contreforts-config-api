//! Build script for `contreforts-product`
//! (contreforts/contreforts-config-api#4, phase C item C3 of the bootstrap
//! epic, contreforts/contreforts-workspace#20).
//!
//! A `build.rs` cannot call its own crate's library, so the logic that
//! must be unit-testable does not live here -- it lives in
//! `src/assemble.rs`, pulled in by path:
//!
//! ```ignore
//! #[path = "src/assemble.rs"] mod assemble;
//! ```
//!
//! so this file and `src/lib.rs` compile the exact same source, and the
//! library's own tests exercise the code this build actually ran, not a
//! paraphrase of it.
//!
//! What this file itself does, kept deliberately thin:
//!
//!   1. For every connector this crate has wired (today: seven --
//!      `contreforts-connector-forgejo`, `contreforts-connector-stalwart`,
//!      `contreforts-connector-gitlab`, `contreforts-connector-caldav`,
//!      `contreforts-connector-o365`, `contreforts-connector-erpnext` and
//!      `contreforts-connector-pennylane`, behind their own Cargo features
//!      -- see `Cargo.toml`), read `CARGO_FEATURE_<X>` and, if
//!      set, `DEP_<LINKS>_TTL_PATH`. That `DEP_*` var exists because the
//!      connector is an ORDINARY optional `[dependencies]` entry here, not
//!      a `[build-dependencies]` one -- `links` propagation rides the
//!      normal dependency edge to a crate's direct dependents'
//!      `build.rs`, confirmed empirically against
//!      contreforts-connector-forgejo#9 (its `links = "contreforts_connector_forgejo"`
//!      makes this `DEP_CONTREFORTS_CONNECTOR_FORGEJO_TTL_PATH`). A
//!      `[build-dependencies]` entry would be needless: it would not
//!      change what gets propagated, only add a second, unused copy of
//!      the connector to this crate's build graph.
//!   2. Hand everything collected to `assemble::run`, which validates,
//!      collision-checks, completeness-checks and unions -- Parts 2 and 3
//!      of the issue, entirely in `assemble.rs` so it is testable there.
//!   3. On success, write the product graph and a small generated Rust
//!      module to `OUT_DIR` (mirrors contreforts-connector-forgejo's own
//!      `build.rs`, which does the same for its single declaration). On
//!      failure, `panic!` naming every failure collected, not just the
//!      first.

use std::env;
use std::fs;
use std::path::PathBuf;

#[path = "src/assemble.rs"]
mod assemble;

use assemble::FeatureInput;

/// Every connector this crate has wired today. Extending this to a new
/// connector, once it publishes its own declaration, is: an optional
/// dependency plus a feature in `Cargo.toml`, and one more entry here --
/// nothing else in this file changes. An entry for a connector that
/// cannot yet contribute would be exactly the untruthful "feature that
/// silently contributes nothing" this crate exists to prevent.
///
/// Seven entries today: `contreforts-connector-forgejo`
/// (contreforts/contreforts-config-api#4's Part 1), `contreforts-connector-stalwart`
/// (contreforts/contreforts-config-api#17), the first *declaration-only* connector --
/// it has a `links` key and a `build.rs` (contreforts-connector-stalwart#16) just
/// like forgejo, so it contributes here exactly the same way; whether this crate can
/// ever build a working connector *from* what it contributes is a separate question
/// this file has no opinion on (see `src/assemble.rs`'s `DECLARATION_ONLY_KINDS` and
/// `src/registry.rs`'s design note 2) -- `contreforts-connector-gitlab`,
/// `contreforts-connector-caldav` and `contreforts-connector-o365`, added by
/// contreforts/contreforts-config-api#21 (C7 step 2), all three constructible -- and,
/// added by contreforts/contreforts-config-api#23 (C7's last issue),
/// `contreforts-connector-erpnext` and `contreforts-connector-pennylane`, the two
/// singleton connectors, also constructible. Landing these closes C7: six constructible
/// connectors (forgejo, gitlab, caldav, o365, erpnext, pennylane) plus Stalwart
/// (declaration-only) -- seven contributors in all -- declared, in the product graph,
/// and reachable through the registry.
const CONNECTORS: &[ConnectorWiring] = &[
    ConnectorWiring {
        // The Cargo feature name in this crate's own Cargo.toml.
        feature: "forgejo",
        // The connector crate's package name.
        crate_name: "contreforts-connector-forgejo",
        // The connector's `links` key, uppercased -- i.e. the `<LINKS>` in
        // `DEP_<LINKS>_TTL_PATH`.
        links_key: "CONTREFORTS_CONNECTOR_FORGEJO",
    },
    ConnectorWiring {
        feature: "stalwart",
        crate_name: "contreforts-connector-stalwart",
        links_key: "CONTREFORTS_CONNECTOR_STALWART",
    },
    // contreforts/contreforts-config-api#21 (C7 step 2): all three constructible,
    // same wiring shape as forgejo above -- links_key is each crate's own `links`
    // value, uppercased.
    ConnectorWiring {
        feature: "gitlab",
        crate_name: "contreforts-connector-gitlab",
        links_key: "CONTREFORTS_CONNECTOR_GITLAB",
    },
    ConnectorWiring {
        feature: "caldav",
        crate_name: "contreforts-connector-caldav",
        links_key: "CONTREFORTS_CONNECTOR_CALDAV",
    },
    ConnectorWiring {
        feature: "o365",
        crate_name: "contreforts-connector-o365",
        links_key: "CONTREFORTS_CONNECTOR_O365",
    },
    // contreforts/contreforts-config-api#23 (C7's last issue): the two singleton
    // connectors, same wiring shape as every entry above -- links_key is each
    // crate's own `links` value, uppercased.
    ConnectorWiring {
        feature: "erpnext",
        crate_name: "contreforts-connector-erpnext",
        links_key: "CONTREFORTS_CONNECTOR_ERPNEXT",
    },
    ConnectorWiring {
        feature: "pennylane",
        crate_name: "contreforts-connector-pennylane",
        links_key: "CONTREFORTS_CONNECTOR_PENNYLANE",
    },
];

struct ConnectorWiring {
    feature: &'static str,
    crate_name: &'static str,
    links_key: &'static str,
}

fn main() {
    let inputs: Vec<FeatureInput> = CONNECTORS
        .iter()
        .map(|wiring| {
            let feature_env = format!("CARGO_FEATURE_{}", wiring.feature.to_uppercase());
            let enabled = env::var_os(&feature_env).is_some();

            let ttl_path_env = format!("DEP_{}_TTL_PATH", wiring.links_key);
            let declaration_turtle = env::var(&ttl_path_env).ok().map(|path| {
                fs::read_to_string(&path).unwrap_or_else(|err| {
                    panic!(
                        "contreforts-product: {}: {ttl_path_env} pointed at {path}, but it \
                         could not be read: {err}",
                        wiring.crate_name
                    )
                })
            });

            // Re-run if either the feature selection or the connector's
            // declaration path changes -- cargo does not track env
            // vars it did not itself set unless told to.
            println!("cargo:rerun-if-env-changed={feature_env}");
            println!("cargo:rerun-if-env-changed={ttl_path_env}");

            FeatureInput {
                crate_name: wiring.crate_name.to_string(),
                enabled,
                declaration_turtle,
            }
        })
        .collect();

    let assembled = match assemble::run(&inputs) {
        Ok(assembled) => assembled,
        Err(errors) => {
            let rendered = errors
                .iter()
                .enumerate()
                .map(|(i, e)| format!("  {}. {e}", i + 1))
                .collect::<Vec<_>>()
                .join("\n");
            panic!(
                "contreforts-product: the product graph could not be assembled -- {} \
                 failure(s):\n{rendered}",
                errors.len()
            );
        }
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));

    let graph_path = out_dir.join("product-graph.ttl");
    fs::write(&graph_path, &assembled.graph_turtle)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", graph_path.display()));

    let generated = assemble::render_generated_rs(&assembled, &graph_path.display().to_string());
    let generated_path = out_dir.join("generated.rs");
    fs::write(&generated_path, generated)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", generated_path.display()));

    println!(
        "cargo:warning=contreforts-product: assembled {} triple(s) from {} connector(s)",
        assembled.triple_count,
        assembled.contributors.len()
    );

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/assemble.rs");
}
