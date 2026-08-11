//! # contreforts-product
//!
//! The build-time product graph: a truthful statement of what this binary
//! actually contains, assembled from the enabled connectors' own
//! declarations (contreforts/contreforts-config-api#4, phase C item C3 of
//! the bootstrap epic, contreforts/contreforts-workspace#20).
//!
//! Connectors describe themselves in Turtle
//! (contreforts-connector-forgejo#9 is the only one that does today), and
//! `contreforts-declaration` (contreforts-core#14) defines what a valid
//! self-description *is*. This crate is the aggregator: its `build.rs`
//! collects every enabled connector's declaration, validates each one,
//! rejects two connectors that mint the same term, and unions the rest
//! into one product graph -- see `src/assemble.rs` for the full design
//! writeup (it is compiled both into `build.rs` and into this library, so
//! this crate's own tests exercise the exact code the build ran).
//!
//! ## This nesting is provisional
//!
//! `contreforts-product` is a separate crate, but it currently lives
//! *nested inside* `contreforts-config-api`, at `product/` -- the
//! workspace member path is `crates/contreforts-config-api/product`.
//! Every other crate in this org is one-crate-per-repo; this one breaks
//! that deliberately, for the same reason `contreforts-declaration` does
//! (`crates/contreforts-core/declaration`, contreforts-core#14): it avoids
//! standing up a new repository before the mechanism has proven itself.
//! It is expected to be replaced by, or extended into, its own repository
//! once phase C is complete and the shape of this crate has stopped
//! moving -- do not mistake this nesting for a considered end state.
//!
//! Two things are true so that promotion is a `git mv` plus one
//! `Cargo.toml` line, not a rewrite:
//!   - This crate does not depend on `contreforts-config-api` in any way,
//!     and uses nothing it exports. `contreforts-config-api`'s own
//!     manifest only gains `exclude = ["product"]`.
//!   - Nothing about this crate's own manifest assumes it is a member of
//!     the outer `contreforts-workspace` superproject it happens to sit
//!     inside today (see `Cargo.toml`'s dependency comments -- no
//!     `{ workspace = true }` anywhere).
//!
//! See contreforts/contreforts-config-api#4 for the full design
//! discussion.
//!
//! ## Why not `contreforts-kg` or `contreforts-config-api` itself
//!
//! `contreforts-kg` cannot host this: `contreforts-kg` must never depend
//! on the connectors (to read their declarations) -- that dependency
//! direction is banned regardless (contreforts-config-api#26). `kg`
//! cannot generate the product graph -- it can only receive it as data,
//! which is exactly [`PRODUCT_GRAPH_TTL`]'s shape below: a plain
//! `&'static str`, zero dependency on this crate or any connector.
//!
//! CORRECTED 2026-08-01 (contreforts-kg#45 item 3, stale-claim instance 5): this paragraph
//! previously read "`contreforts-connector-stalwart` already depends on `contreforts-kg`, so
//! `contreforts-kg` depending on the connectors ... would be a cycle". That premise is false:
//! no connector's `Cargo.toml` depends on `contreforts-kg` today (verified across all seven;
//! stalwart's dependency was dropped by a prior D8 rewiring -- see
//! `tests/declaration_ttl_supply_seam.rs`'s doc comment for the verification). The conclusion
//! (`contreforts-kg` cannot host this crate) is unaffected -- it does not need a cycle as its
//! reason.
//!
//! `contreforts-config-api` itself does need the product graph (it is the
//! composition root), but so does `dslabs/erp-sync`, which must not
//! depend on a web server just to learn which connectors were compiled
//! in. Hence a separate crate.
//!
//! ## What is explicitly out of scope here
//!
//! No loading into the config store (C4). No SHACL validation of config
//! *instances*, as opposed to declarations (C6, though see `registry`'s own
//! doc comment for the end-to-end test that exercises C6's
//! `contreforts_kg::ConnectorValidator` against this crate's real product
//! graph). No Turtle-to-Rust struct codegen (still deliberately unbuilt --
//! nothing consumes generated structs until `contreforts-kg` is generalised
//! in phase D). No change to any connector, and none to
//! `contreforts-config-api` beyond `exclude = ["product"]`.
//!
//! C5 -- instantiating a connector from its declared kind -- **is** in
//! scope: see the `registry` module (contreforts/contreforts-config-api#6).

// `assemble` is the shared-source module `build.rs` also compiles (see its
// own doc comment): `build.rs` is the real, non-test caller of most of
// what lives there (`assemble::run`, `assemble::render_generated_rs`,
// `Contributor`, `FeatureInput`, ...). This library target only
// re-exports `AssembleError` and surfaces the *result* of that call as
// the generated consts below -- it never calls `assemble::run` itself
// outside of `#[cfg(test)]`. That is by design (see this crate's own
// tests in `src/assemble.rs`, which exercise the rest directly), not
// dead code -- hence the blanket allow, scoped to this one module rather
// than silencing the lint crate-wide.
#[allow(dead_code)]
mod assemble;
mod registry;

pub use assemble::AssembleError;
// contreforts/contreforts-config-api#41 (phase F item W5): `build.rs`'s
// numbered failure renderer, extracted into the shared-source module so it
// can be tested at all -- and re-exported here so `product/tests/` can
// assert on *the same* helper `build.rs` calls rather than on a second copy
// of the numbering, which would assert nothing about what the build prints.
// `mod assemble` is private; this is the same treatment `AssembleError`
// already gets, and for the same reason.
pub use assemble::render_numbered_failures;
pub use registry::{BuildError, NoSuchKind, RegistryError, build, registered_kinds};

/// Part 4's minimal runtime API: one connector that contributed to
/// [`PRODUCT_GRAPH_TTL`]. Deliberately just three `&'static str`-shaped
/// fields, not a registry entry -- `contreforts-kg` cannot depend on this
/// crate or on the connectors, so it can only ever receive data like this,
/// and the config API's own need (joining a config instance's `rdf:type`
/// against its declaration, D5) does not require more than this either.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContributorInfo {
    /// The connector crate's package name, e.g.
    /// `"contreforts-connector-forgejo"`.
    pub crate_name: &'static str,
    /// Short connector kind, e.g. `"forgejo"` -- matches the `kind` string
    /// already used elsewhere in this workspace
    /// (`contreforts-kg`'s `config_graph.rs::connector_type()`).
    pub kind: &'static str,
    /// `contreforts:category`'s value off the connector's own node shape,
    /// e.g. `Some("git-forge")`.
    pub category: Option<&'static str>,
    /// `(declared local field name, contreforts:configField target)` pairs
    /// for every property on this connector's declaration that carries a
    /// `contreforts:configField` annotation (contreforts-core#16, D15;
    /// contreforts/contreforts-config-api#9 Part 1). The declared name is
    /// the property's `sh:path` local name -- what a config-graph field map
    /// (`contreforts-kg`'s `fetch_connector`/`get_forgejo_connector`) keys
    /// its rows by -- and the target is the runtime config struct field it
    /// supplies, e.g. `[("instanceUrl", "url"), ("token", "token")]` for
    /// forgejo. A property with no annotation (identity, like `label`, or
    /// platform-stored state read back some other way, like
    /// `groupMapping`) is simply absent here. `registry.rs`'s generic
    /// builder is this mapping's one runtime reader.
    pub config_fields: &'static [(&'static str, &'static str)],
}

// Generated by build.rs from the validated, collision-checked union of
// every enabled connector's declaration (see src/assemble.rs and
// build.rs). Provides:
//   - `pub const PRODUCT_GRAPH_TTL: &str`
//   - `pub const PRODUCT_GRAPH_TRIPLE_COUNT: usize`
//   - `pub const CONTRIBUTORS: &[ContributorInfo]`
//
// With every connector feature off (this crate's default), the graph is
// empty and these are `""`, `0`, `&[]` -- correct, not a build failure:
// see build.rs and src/assemble.rs's completeness lints for why an
// *enabled* feature contributing nothing is treated differently.
include!(concat!(env!("OUT_DIR"), "/generated.rs"));

/// The connector kinds `contreforts_config::ConnectorConfig` supports that
/// this product's graph does **not** declare -- so no `declaration.ttl`
/// covers them, they contribute nothing to [`PRODUCT_GRAPH_TTL`], and the
/// generated config form has no screen for them
/// (contreforts/contreforts-config-api#41, phase F item W5).
///
/// `matrix`, `smtp` and `vector_store` have their own hand-written typed
/// screens in the webui and are deliberately out of scope for the generated
/// form.
///
/// `visio` was the fourth entry until contreforts/contreforts-workspace#92
/// gave it a `declaration.ttl`. It is now digested like every other
/// contributor, its form is generated, and the hand-written bridge form it
/// was named here to key on is gone -- which is what closed phase F's
/// acceptance criterion (contreforts/contreforts-workspace#60: no
/// connector-name branching left in `contreforts-config-webui`). The
/// prediction in the last paragraph below is exactly what happened: the
/// recomputation test failed, and this list is one shorter for it.
///
/// In `contreforts_config::all_connector_kinds()`'s order (that is,
/// `ALL_CONNECTOR_DESCRIPTORS`'s), so a caller rendering it in a UI or a log
/// gets a stable list.
///
/// **Hand-written, on purpose.** `contreforts-config` is a
/// `[dev-dependencies]` entry of this crate, reachable from `product/tests/`
/// and nowhere else -- not from `build.rs`, not from here -- so this cannot
/// be derived in source. Deriving it at build time would mean promoting
/// that dependency and emitting the list from
/// `assemble::render_generated_rs`, i.e. changing an artifact's content;
/// W5's harder constraint is that it writes no artifact. What keeps a
/// hand-written constant honest is that something recomputes it:
/// `product/tests/undeclared_connector_kinds.rs` derives the same list from
/// `all_connector_kinds()` minus the kinds
/// `contreforts_declaration::form_schemas(PRODUCT_GRAPH_TTL)` returns, so
/// the day an eighth connector lands a `declaration.ttl` this constant
/// fails rather than quietly telling the webui to keep a bridge form for a
/// connector that no longer needs one.
pub const UNDECLARED_CONNECTOR_KINDS: &[&str] = &["matrix", "smtp", "vector_store"];

#[cfg(test)]
mod tests {
    use super::*;

    /// **The one place a new connector's kind is written down.**
    ///
    /// Everything else that needs to know which kinds contribute -- and there are ten test
    /// files that do -- derives from `CONTRIBUTORS` instead of restating a number. That is
    /// deliberate, and it is *not* the "re-derived expectation compares the implementation to
    /// itself" trap `tests/common/mod.rs` rightly warns about: `CONTRIBUTORS` is generated by
    /// `build.rs` from the Cargo feature set and the `DEP_*_TTL_PATH` values it was handed,
    /// while the digested surface is produced by walking the assembled Turtle. Two independent
    /// mechanisms; agreement between them is evidence.
    ///
    /// What must stay literal is anything that is a fact about a *connector* -- its field set,
    /// its secret set, its group count. Those live in `tests/common/mod.rs` and
    /// `group_table.rs` and a new connector rightly adds a row to each. The contributor
    /// *count* is not such a fact; it is `CONTRIBUTORS.len()` restated, and restating it in
    /// ten files cost contreforts/contreforts-workspace#92 more lines than the wiring it was
    /// testing.
    #[cfg(all(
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
    #[test]
    fn contributor_kinds_are_exactly_these() {
        let mut kinds: Vec<&str> = CONTRIBUTORS.iter().map(|c| c.kind).collect();
        kinds.sort_unstable();
        assert_eq!(
            kinds,
            [
                "caldav",
                "ciso-assistant",
                "erpnext",
                "forgejo",
                "gitlab",
                "o365",
                "pennylane",
                "stalwart",
                "text-mirror",
                "visio",
            ],
            "add the new kind here -- and check that nothing else needed a number changed, \
             which is the property this single pin exists to preserve"
        );
    }

    /// The manifest and the graph agree about what the graph **holds**, which
    /// is not the same as agreeing about whether it is empty (#55).
    ///
    /// This asserted `CONTRIBUTORS.is_empty() == (PRODUCT_GRAPH_TRIPLE_COUNT
    /// == 0)`, and that is **false**: with `default = []` the build reports
    /// `assembled 47 triple(s) from 0 connector(s)`. Those 47 are core's own
    /// canonical SKOS concept scheme, which `assemble` unions in
    /// **unconditionally** — not just when a connector contributes something,
    /// and not just when a connector's alignment references it
    /// (`contreforts-config-api#35`, and `contreforts-workspace#83` before it,
    /// which stopped each connector hand-restating the scheme).
    ///
    /// So the graph is never empty and the old assertion could only ever hold
    /// by accident. Its own comment half-knew — *"an empty manifest implies an
    /// empty (**or at least connector-free**) graph"* — and then asserted the
    /// stricter of the two.
    ///
    /// Nobody saw it because `cargo test -p contreforts-product` with no
    /// features could not get past `build.rs`, which panicked digesting that
    /// same graph. `contreforts-config-api#52` fixed that and made this
    /// reachable for the first time.
    ///
    /// What is asserted now is the property that is actually true and actually
    /// worth having: **a contributor always puts triples in the graph, and with
    /// no contributor the graph carries no connector's declaration.** Stated
    /// against `targetClass` rather than against 47, because a literal here
    /// would need editing every time core's scheme grows a concept — which is
    /// the restated-count trap `undeclared_connector_kinds.rs` documents.
    ///
    /// Regardless of features, this must never panic just from being
    /// referenced: the generated consts must always exist.
    #[test]
    // `PRODUCT_GRAPH_TRIPLE_COUNT` is a `build.rs`-generated `const`, so clippy's
    // constant folder sees through `> 0` and calls it pointless. Same reasoning
    // as `forgejo_feature_on_contributes_to_the_product_graph` below: proving
    // `build.rs` generated a non-trivial value is exactly the intent.
    #[allow(clippy::assertions_on_constants)]
    fn product_graph_ttl_and_contributors_agree_on_what_the_graph_holds() {
        if CONTRIBUTORS.is_empty() {
            assert!(
                !PRODUCT_GRAPH_TTL.trim().is_empty(),
                "the graph is never empty: core's SKOS concept scheme is unioned in \
                 unconditionally (contreforts-config-api#35)"
            );
            assert!(
                PRODUCT_GRAPH_TRIPLE_COUNT > 0,
                "…and the count has to agree with the text it counts"
            );
            // `sh:targetClass` is what makes a declaration a connector's: it is
            // the marker `form_schemas` refuses a graph for lacking, and the
            // reason the empty product cannot be digested at all. Matched on
            // the local name so the assertion survives however the re-serialised
            // Turtle spells the namespace.
            assert!(
                !PRODUCT_GRAPH_TTL.contains("targetClass"),
                "no connector is wired in, so nothing in the graph may declare a target \
                 class -- if this fires, something is contributing without appearing in \
                 CONTRIBUTORS, which is the leak this test could not previously see"
            );
            return;
        }

        assert!(
            PRODUCT_GRAPH_TRIPLE_COUNT > 0,
            "a wired contributor always contributes triples"
        );
        assert!(
            PRODUCT_GRAPH_TTL.contains("targetClass"),
            "…and every contributor's declaration carries a target class, so a non-empty \
             manifest implies at least one in the graph"
        );
    }

    #[cfg(feature = "forgejo")]
    #[test]
    // `PRODUCT_GRAPH_TRIPLE_COUNT` is a `build.rs`-generated `const`, so
    // clippy's constant folder can see straight through `> 0` at lint
    // time and calls it pointless -- but the whole point of this test is
    // to prove that `build.rs` actually generated a non-trivial value
    // when the feature is enabled, so asserting on it is exactly the
    // intent, not a mistake.
    #[allow(clippy::assertions_on_constants)]
    fn forgejo_feature_on_contributes_to_the_product_graph() {
        assert!(
            CONTRIBUTORS
                .iter()
                .any(|c| c.crate_name == "contreforts-connector-forgejo"),
            "with the forgejo feature enabled, contreforts-connector-forgejo must appear \
             in CONTRIBUTORS; got: {CONTRIBUTORS:?}"
        );
        let forgejo = CONTRIBUTORS
            .iter()
            .find(|c| c.kind == "forgejo")
            .expect("forgejo contributor present");
        assert_eq!(forgejo.category, Some("git-forge"));
        assert!(PRODUCT_GRAPH_TRIPLE_COUNT > 0);
        assert!(PRODUCT_GRAPH_TTL.contains("forgejo"));
    }

    #[cfg(feature = "stalwart")]
    #[test]
    // Same reasoning as `forgejo_feature_on_contributes_to_the_product_graph` above
    // for the `> 0` assertion on a build.rs-generated const.
    #[allow(clippy::assertions_on_constants)]
    fn stalwart_feature_on_contributes_to_the_product_graph() {
        // contreforts/contreforts-config-api#17: stalwart is the first
        // declaration-only contributor -- its declaration is still assembled into
        // the product graph and its stored configuration is still validated, even
        // though `registry::build("stalwart", ..)` can never construct one (see
        // `registry.rs`'s `NoSuchKind::DeclarationOnly`).
        assert!(
            CONTRIBUTORS
                .iter()
                .any(|c| c.crate_name == "contreforts-connector-stalwart"),
            "with the stalwart feature enabled, contreforts-connector-stalwart must \
             appear in CONTRIBUTORS; got: {CONTRIBUTORS:?}"
        );
        let stalwart = CONTRIBUTORS
            .iter()
            .find(|c| c.kind == "stalwart")
            .expect("stalwart contributor present");
        assert_eq!(stalwart.category, Some("sidecar"));
        // Stalwart's declaration.ttl annotates four contreforts:configFields
        // (contreforts-config-api#17's own verified inventory) -- present in
        // CONTRIBUTORS even though nothing in this crate ever reads them for
        // stalwart, since it has no registry builder to feed them to.
        assert_eq!(stalwart.config_fields.len(), 4);
        assert!(PRODUCT_GRAPH_TRIPLE_COUNT > 0);
        assert!(PRODUCT_GRAPH_TTL.contains("stalwart"));
    }

    /// contreforts/contreforts-config-api#41 (phase F item W5): W5 adds a
    /// build-time call to `contreforts_declaration::form_schemas` as an
    /// **assertion** -- `build.rs` looks at the `Result` and either
    /// continues or panics. It must not write the digest anywhere.
    ///
    /// That distinction is the whole framing of the item: nothing
    /// downstream consumes a build-produced digest (W7's route digests
    /// [`PRODUCT_GRAPH_TTL`] at runtime), so a product whose `build.rs`
    /// omits the call still gets a working form -- it only loses the
    /// early failure. The moment a third file appears in `OUT_DIR`, that
    /// stops being true: something now *depends* on the build having
    /// digested, and `product/` has quietly acquired a mandatory
    /// contreforts-owned pipeline step.
    ///
    /// `env!("OUT_DIR")` is the same one `include!` above uses, so this
    /// inspects the directory this very build wrote, not a guess at
    /// where it might be. Ungated: `build.rs` writes exactly these two
    /// files with every connector feature off just as it does with all
    /// seven on.
    #[test]
    fn the_build_writes_exactly_two_files_to_out_dir_and_no_digest_artifact() {
        let out_dir = std::path::Path::new(env!("OUT_DIR"));

        let mut found: Vec<String> = std::fs::read_dir(out_dir)
            .unwrap_or_else(|e| panic!("OUT_DIR {} is not readable: {e}", out_dir.display()))
            .map(|entry| {
                entry
                    .expect("OUT_DIR entry readable")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        found.sort();

        assert_eq!(
            found,
            vec!["generated.rs".to_string(), "product-graph.ttl".to_string()],
            "build.rs must write exactly `product-graph.ttl` and `generated.rs` to OUT_DIR \
             ({}); W5's form-schema digest is an assertion, not an artifact, so a third file \
             here means the build now emits a digest something downstream can come to depend \
             on. Found: {found:?}",
            out_dir.display()
        );
    }
}
