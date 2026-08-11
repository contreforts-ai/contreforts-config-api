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
//!   3. Assert the assembled graph can be *digested into a form* --
//!      `contreforts_declaration::form_schemas`, phase F item W5
//!      (contreforts/contreforts-config-api#41). An assertion only: the
//!      result is looked at and dropped, nothing is written, and a product
//!      that omits this call still gets a working form (W7's route digests
//!      the graph at runtime) -- it only loses the early failure.
//!   4. On success, write the product graph and a small generated Rust
//!      module to `OUT_DIR` -- exactly those two files, no third (mirrors
//!      contreforts-connector-forgejo's own `build.rs`, which does the same
//!      for its single declaration). On failure of either 2 or 3, `panic!`
//!      naming every failure collected, not just the first, through the one
//!      shared renderer `assemble::render_numbered_failures`.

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
    // contreforts/contreforts-workspace#92: the eighth contributor, and the
    // one that closes phase F. Declaration-only like stalwart -- the crate is
    // the visio HTTP service, given a library target only so it can carry a
    // `links` key. Same wiring shape as every entry above.
    ConnectorWiring {
        feature: "visio",
        crate_name: "contreforts-visio-generator",
        links_key: "CONTREFORTS_VISIO_GENERATOR",
    },
    // contreforts/contreforts-workspace#3: the ninth contributor, and phase G's first held
    // issue landing as a declaration instead of as ten variants in contreforts-core.
    ConnectorWiring {
        feature: "ciso-assistant",
        crate_name: "contreforts-connector-ciso-assistant",
        links_key: "CONTREFORTS_CONNECTOR_CISO_ASSISTANT",
    },
    // contreforts/contreforts-workspace#8: the tenth contributor, and the last of phase G's
    // held issues that this repository can land on its own.
    ConnectorWiring {
        feature: "text-mirror",
        crate_name: "contreforts-connector-text-mirror",
        links_key: "CONTREFORTS_CONNECTOR_TEXT_MIRROR",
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
            // Cargo uppercases the feature name AND replaces `-` with `_` when it exports
            // `CARGO_FEATURE_*`. Uppercasing alone sufficed while every feature here was a
            // single word; the first hyphenated one (`ciso-assistant`,
            // contreforts/contreforts-workspace#3) looked for `CARGO_FEATURE_CISO-ASSISTANT`,
            // which cargo never sets.
            //
            // The silence is the part worth fixing ahead of the connector that exposed it: the
            // "enabled but contributed nothing" completeness lint below cannot catch this,
            // because that lint reads the same `enabled` flag this line computes. A feature
            // that is on but reads as off contributes nothing AND reports nothing -- the graph
            // simply assembles from one fewer contributor and says so cheerfully.
            let feature_env = format!(
                "CARGO_FEATURE_{}",
                wiring.feature.to_uppercase().replace('-', "_")
            );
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
        Err(errors) => panic!(
            "{}",
            assemble::render_numbered_failures("the product graph could not be assembled", &errors)
        ),
    };

    // contreforts/contreforts-config-api#41 (phase F item W5): the graph
    // assembles -- but can it be turned into a form? W4's digest is TOTAL:
    // an unrecognised SHACL construct becomes a named `DigestError`, never a
    // silently missing field. Without this call that named error first
    // surfaces when a human loads the config UI, in a running server, as a
    // 500 -- "absence presenting as success", moved one layer out.
    //
    // Deliberately an ASSERTION and nothing more: the `Result` is looked at
    // and then dropped. Nothing is written. W7's route digests
    // `PRODUCT_GRAPH_TTL` at runtime, so nothing downstream consumes a
    // build-produced digest, and a product whose `build.rs` omits this call
    // still gets a working form -- it only loses the early failure. That is
    // the price of `product/` belonging to the product developer rather than
    // to contreforts, and it is the point: the moment this wrote a third
    // file into OUT_DIR it would stop being optional (see `src/lib.rs`'s
    // `the_build_writes_exactly_two_files_to_out_dir_and_no_digest_artifact`).
    //
    // Rendered through the same `render_numbered_failures` the assembly path
    // above uses -- one renderer, so the two messages cannot drift.
    // Skipped when nothing was compiled in, and that is not a loophole in the
    // assertion above it -- it is the one input for which the assertion is
    // wrong (contreforts/contreforts-config-api#52).
    //
    // `default = []`, so `cargo build -p contreforts-product` with no features
    // assembles an *empty* graph. An empty graph has no `sh:NodeShape` carrying
    // `sh:targetClass`, which `form_schemas` rightly refuses -- and the digest
    // is right to: a declaration with no target class is invalid, and W4's
    // totality is the point. What was wrong was applying it to a product that
    // declared nothing.
    //
    // **The empty product is a supported configuration**, and this crate says
    // so in its own tests: `src/lib.rs` asserts
    // `CONTRIBUTORS.is_empty() == (PRODUCT_GRAPH_TRIPLE_COUNT == 0)` and has a
    // branch for it, because `product/` belongs to the product developer, who
    // chooses which connectors to ship. So the build script was failing for the
    // one case the library is written to support, and
    // `cargo clippy -p contreforts-product` -- with no `--features` -- could not
    // run at all.
    //
    // Guarded on `contributors`, not on the graph being empty: a contributor
    // that assembled *some* triples but no node shape is a real defect and must
    // still fail here.
    if assembled.contributors.is_empty() {
        println!(
            "cargo:warning=contreforts-product: no connector features enabled, so there is no \
             product graph to digest. Enable the features this product ships."
        );
    } else if let Err(errors) = contreforts_declaration::form_schemas(&assembled.graph_turtle) {
        panic!(
            "{}",
            assemble::render_numbered_failures(
                "the product graph could not be digested into form schemas",
                &errors
            )
        );
    }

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
