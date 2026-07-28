//! Load-time connector registry (contreforts/contreforts-config-api#6, phase C item
//! C5 of the bootstrap epic, contreforts/contreforts-workspace#20).
//!
//! Turns a connector's declared `kind` (e.g. `"forgejo"`) plus a field map -- exactly
//! the `BTreeMap<String, String>` shape `contreforts-kg`'s generic `fetch_connector`
//! engine already returns (see `config_graph.rs::get_forgejo_connector` et al.), keyed
//! by the same short field names the declaration's own `sh:path`s use -- into a
//! working `Box<dyn ContrefortsConnector>`.
//!
//! ## Design decision 1: the field-name / identity mismatch
//!
//! `ForgejoConfig` (the runtime type `ForgejoConnector::new` actually takes) is `{
//! url, token }`. The config graph's field map is keyed by `{ label, instanceUrl,
//! token }`, per `declaration.ttl`. Two things are true and neither can be fixed by
//! renaming *one* side to match the other:
//!
//!   - `instanceUrl` (declared) and `url` (`ForgejoConfig`'s field) name the same
//!     value, just differently. A `#[serde(rename = "instanceUrl")]` on
//!     `ForgejoConfig::url` would bridge this in one line -- but that edit lives in
//!     `contreforts-connector-forgejo`, a different repo, and is explicitly out of
//!     scope for this issue (as is any change to a declaration). So the bridge has to
//!     live here, in the registry, not in either of the two things it bridges.
//!   - `label` is not a naming mismatch at all: it has no counterpart in
//!     `ForgejoConfig` because it is not configuration. It is *identity* -- which
//!     Forgejo instance this is, the thing that scoped the field map's own lookup
//!     (`connector_iri(kind, company, label)`) before the registry ever saw it. Adding
//!     it to `ForgejoConfig` would be adding a field the connector never reads.
//!
//! **Resolution**: a small, hand-written per-connector adapter function (`build_forgejo`
//! below) that reads exactly the fields its connector's config type needs, under
//! their *declared* names, and constructs that type directly -- never a generic
//! serde-from-the-whole-map bridge. `contreforts-kg`'s own `set_forgejo_connector`
//! independently arrived at the identical shape for the opposite direction (writing):
//! it hand-lists `("label", ...), ("instanceUrl", config.url.as_str()), ("token",
//! ...)]` rather than deriving field names mechanically. That is not a coincidence --
//! it is the same mismatch, seen from the other side, resolved the same way.
//!
//! **Why this generalises**: every future connector will have *some* version of this
//! mismatch (contreforts-config-api#6's "verified inventory" found six distinct
//! runtime config types, and only four derive `Deserialize` at all) -- a uniform
//! serde-based bridge would need every connector crate to align its field names and
//! derive `Deserialize`, both of which are changes to *other* repos this crate does
//! not control the timing of. A one-function-per-connector adapter needs none of
//! that: it costs one small, obvious function per connector (mirroring
//! `build.rs`'s `CONNECTORS` table, one entry per wired connector), reads the
//! declared names the field map actually uses, and drops whatever is identity rather
//! than configuration -- a judgement call the connector's own config type already
//! encodes structurally (identity fields are exactly the ones missing from it).
//!
//! ## Design decision 2: three distinguishable "no such kind" errors
//!
//! [`NoSuchKind`] has three variants, not one `None`:
//!
//!   - [`NoSuchKind::FeatureNotCompiledIn`] -- known to this crate (it is in
//!     [`KNOWN_KINDS`]), but its gating Cargo feature is off for this build.
//!     Legitimate: the binary was built without it. Names the feature.
//!   - [`NoSuchKind::NotRegistered`] -- the gating feature *is* on (so the connector
//!     crate is compiled in and, per [`crate::CONTRIBUTORS`], contributed to
//!     [`crate::PRODUCT_GRAPH_TTL`]), but [`real_builders`] has no entry for it. A bug
//!     in this crate: `KNOWN_KINDS.compiled_in` and `real_builders`'s `#[cfg]` gate
//!     are two independent mechanisms reading the same Cargo feature, so they *can*
//!     drift if someone edits one and not the other. This case exists so that drift
//!     produces a distinct, honest error instead of silently looking like a typo.
//!     [`tests::registered_kinds_match_product_graph_contributors`] is the test that
//!     makes this practically unreachable in a real build; [`resolve`] is factored out
//!     of [`build`] specifically so the case can still be exercised directly with a
//!     synthetic table, without needing to actually break that invariant to test it.
//!   - [`NoSuchKind::UnknownKind`] -- not in [`KNOWN_KINDS`] at all, feature question
//!     or not. Stale config, or a typo.
//!
//! ## Design decision 3: registry keys and the product graph's connectors are the
//! same set by construction
//!
//! [`KNOWN_KINDS`]'s single entry today, and [`real_builders`]'s single `#[cfg]`-gated
//! push, both key off the literal Cargo feature name `"forgejo"` -- the same feature
//! `build.rs`'s own `CONNECTORS` table (in this crate's `build.rs`) reads via
//! `CARGO_FEATURE_FORGEJO` to decide whether `contreforts-connector-forgejo`
//! contributes to [`crate::PRODUCT_GRAPH_TTL`] at all. Because all three reads
//! resolve to the same underlying Cargo feature flag for a given build, the registry's
//! key set and the product graph's contributor set cannot diverge *for a fixed set of
//! Cargo features* -- but nothing in the type system stops a future edit from adding a
//! connector to one of the three places and not the other two by accident. That is
//! exactly what [`tests::registered_kinds_match_product_graph_contributors`] exists to
//! catch: it compares [`registered_kinds`] against [`crate::CONTRIBUTORS`] for
//! whatever feature set the current test binary was actually built with, every time
//! `cargo test` runs.
//!
//! `contreforts-connector-stalwart` does not implement `ContrefortsConnector`
//! (contreforts/contreforts-config-api#6's issue text, verified against its own
//! source) and so never appears in [`KNOWN_KINDS`], [`real_builders`], or any test
//! here.

use std::collections::BTreeMap;
use std::fmt;

use contreforts_core::ContrefortsConnector;

/// One connector kind this crate has ever wired, independent of whether its gating
/// Cargo feature happens to be on for *this* build -- see this module's design note 2.
/// `compiled_in` is `cfg!(feature = ...)`, evaluated once, at compile time, for
/// whatever feature set this build actually has.
struct KnownKind {
    /// Declared kind, matching `declaration.ttl`'s `sh:targetClass` short name
    /// lower-cased with its `Connector` suffix dropped -- the same string
    /// `contreforts-kg`'s `config_graph.rs::connector_type()`/`kind_from_crate_name`
    /// (this crate's own `assemble.rs`) use.
    kind: &'static str,
    /// This crate's own Cargo feature name gating the connector.
    feature: &'static str,
    compiled_in: bool,
}

/// Every connector kind this crate has wired, whether or not its feature is on for
/// this build. Extending this to a new connector (C7) is: one more entry here, plus
/// one more `#[cfg(feature = "...")]`-gated `build_*`/`real_builders` push below --
/// nothing else in this module changes. Deliberately just one entry today, matching
/// `build.rs`'s own `CONNECTORS` table and for the identical reason: only
/// `contreforts-connector-forgejo` publishes a declaration
/// (contreforts/contreforts-config-api#4).
const KNOWN_KINDS: &[KnownKind] = &[KnownKind {
    kind: "forgejo",
    feature: "forgejo",
    compiled_in: cfg!(feature = "forgejo"),
}];

/// Builds one connector from its field map. A plain `fn` pointer (not a boxed
/// closure) so [`real_builders`] can be a flat data table -- looked up, not matched.
type BuildFn = fn(&BTreeMap<String, String>) -> Result<Box<dyn ContrefortsConnector>, BuildError>;

/// A connector's own builder could not produce a connector from the field map handed
/// to it -- a required declared field was missing, or the connector's own constructor
/// itself failed. Distinct from [`NoSuchKind`]: the kind resolved to a real builder,
/// this is that builder failing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildError(String);

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for BuildError {}

#[cfg(feature = "forgejo")]
fn require_field<'a>(
    fields: &'a BTreeMap<String, String>,
    key: &str,
    kind: &str,
) -> Result<&'a str, BuildError> {
    fields.get(key).map(String::as_str).ok_or_else(|| {
        BuildError(format!(
            "{kind}: field map is missing '{key}', which its declaration requires"
        ))
    })
}

/// forgejo's adapter -- design decision 1 above. `label` is read by nothing here: it
/// identified which field-map row this is before the registry ever saw it, and
/// `ForgejoConfig` has no field for it.
#[cfg(feature = "forgejo")]
fn build_forgejo(
    fields: &BTreeMap<String, String>,
) -> Result<Box<dyn ContrefortsConnector>, BuildError> {
    use contreforts_connector_forgejo::{ForgejoConfig, ForgejoConnector};

    let url = require_field(fields, "instanceUrl", "forgejo")?;
    let token = require_field(fields, "token", "forgejo")?;

    let config = ForgejoConfig::new(url, token);
    ForgejoConnector::new(&config)
        .map(|c| Box::new(c) as Box<dyn ContrefortsConnector>)
        .map_err(|e| BuildError(format!("forgejo: {e}")))
}

/// The real, `#[cfg]`-gated builder table: exactly one entry per connector whose
/// Cargo feature is on for this build. This is the only table a real call to
/// [`build`] consults; [`resolve`] takes it (and [`KNOWN_KINDS`]) as plain
/// parameters purely so tests can supply synthetic tables instead -- see design note
/// 2 above.
fn real_builders() -> Vec<(&'static str, BuildFn)> {
    // One `#[cfg]`-gated element per connector. A `vec![]` literal rather than
    // `Vec::new()` + `push`: the attribute applies to the element itself, so the
    // list stays a list (clippy::vec_init_then_push flags the push form, and it
    // is right -- this reads as the table it is), and with every feature off it
    // is simply empty, with no `#[allow(unused_mut)]` needed to say so.
    vec![
        #[cfg(feature = "forgejo")]
        ("forgejo", build_forgejo as BuildFn),
    ]
}

/// The three distinguishable "no such kind" situations -- see this module's design
/// note 2. Never collapsed into one `Option::None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoSuchKind {
    /// Known to this crate, but built without the Cargo feature that gates it.
    FeatureNotCompiledIn { kind: String, feature: &'static str },
    /// The gating Cargo feature is on -- this crate's build compiled the connector in
    /// and it contributed to the product graph -- but the registry has no builder for
    /// it. A bug in `contreforts-product`, not a configuration problem.
    NotRegistered { kind: String },
    /// Not a kind this crate has ever wired, feature question or not. A typo, or
    /// stale config naming a connector whose declaration has not landed yet.
    UnknownKind { kind: String },
}

impl fmt::Display for NoSuchKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FeatureNotCompiledIn { kind, feature } => write!(
                f,
                "no connector of kind '{kind}': known to contreforts-product, but this \
                 build did not enable its '{feature}' Cargo feature -- rebuild with \
                 --features {feature}"
            ),
            Self::NotRegistered { kind } => write!(
                f,
                "no connector of kind '{kind}': its Cargo feature is enabled and it \
                 contributed to the product graph, but contreforts-product's registry \
                 has no builder registered for it -- this is a bug in \
                 contreforts-product, not in your configuration"
            ),
            Self::UnknownKind { kind } => write!(
                f,
                "no connector of kind '{kind}': not a kind contreforts-product has ever \
                 wired -- check for a typo, or a connector whose declaration has not \
                 landed yet"
            ),
        }
    }
}

impl std::error::Error for NoSuchKind {}

/// Failure resolving and building a connector from [`build`]: either no such kind
/// ([`NoSuchKind`]), or the kind resolved to a real builder that itself failed
/// ([`BuildError`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    NoSuchKind(NoSuchKind),
    Build(BuildError),
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchKind(e) => write!(f, "{e}"),
            Self::Build(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RegistryError {}

/// The three-way "no such kind" decision, factored out of [`build`] purely so it can
/// be exercised directly against synthetic `known`/`builders` tables in tests -- see
/// this module's design note 2.
fn resolve(
    kind: &str,
    known: &[KnownKind],
    builders: &[(&'static str, BuildFn)],
) -> Result<BuildFn, NoSuchKind> {
    if let Some((_, build)) = builders.iter().find(|(k, _)| *k == kind) {
        return Ok(*build);
    }
    match known.iter().find(|k| k.kind == kind) {
        Some(k) if k.compiled_in => Err(NoSuchKind::NotRegistered {
            kind: kind.to_string(),
        }),
        Some(k) => Err(NoSuchKind::FeatureNotCompiledIn {
            kind: kind.to_string(),
            feature: k.feature,
        }),
        None => Err(NoSuchKind::UnknownKind {
            kind: kind.to_string(),
        }),
    }
}

/// Build a working connector from its declared `kind` and a field map keyed by
/// declared short field name -- `contreforts-kg`'s `fetch_connector`/
/// `get_forgejo_connector` shape. No hand-written `match` over connector names
/// anywhere in this call: the lookup goes entirely through the [`KNOWN_KINDS`] /
/// [`real_builders`] data tables via [`resolve`].
pub fn build(
    kind: &str,
    fields: &BTreeMap<String, String>,
) -> Result<Box<dyn ContrefortsConnector>, RegistryError> {
    let build_fn =
        resolve(kind, KNOWN_KINDS, &real_builders()).map_err(RegistryError::NoSuchKind)?;
    build_fn(fields).map_err(RegistryError::Build)
}

/// Every kind this build can actually construct right now -- [`real_builders`]'s key
/// set, exposed so a caller can enumerate what is available without probing kinds one
/// at a time.
pub fn registered_kinds() -> Vec<&'static str> {
    real_builders().into_iter().map(|(k, _)| k).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── the same-set-by-construction guarantee (design note 3) ──────────────────

    #[test]
    fn registered_kinds_match_product_graph_contributors() {
        // Both driven by the same Cargo feature flags, through two independent
        // mechanisms (`real_builders`'s `#[cfg]` here, `CONTRIBUTORS`'s `build.rs`
        // env-var read) that could in principle drift. This is the test that would
        // catch it, for whatever feature set this build actually has.
        let mut registry_kinds = registered_kinds();
        let mut graph_kinds: Vec<&str> = crate::CONTRIBUTORS.iter().map(|c| c.kind).collect();
        registry_kinds.sort_unstable();
        graph_kinds.sort_unstable();
        assert_eq!(
            registry_kinds, graph_kinds,
            "registry kinds and product graph contributors must be the identical set"
        );
    }

    // ── the three distinguishable "no such kind" cases (design note 2) ──────────

    const SYNTHETIC_KNOWN: &[KnownKind] = &[
        KnownKind {
            kind: "forgejo",
            feature: "forgejo",
            compiled_in: true,
        },
        KnownKind {
            kind: "gitlab",
            feature: "gitlab",
            compiled_in: false,
        },
    ];

    #[test]
    fn feature_not_compiled_in_is_distinguished_and_names_the_feature() {
        let err = resolve("gitlab", SYNTHETIC_KNOWN, &[]).unwrap_err();
        assert_eq!(
            err,
            NoSuchKind::FeatureNotCompiledIn {
                kind: "gitlab".into(),
                feature: "gitlab"
            }
        );
        let message = err.to_string();
        assert!(message.contains("gitlab"), "got: {message}");
    }

    #[test]
    fn not_registered_is_distinguished_and_names_the_bug() {
        // "forgejo" marked compiled-in by the synthetic table, but the builders table
        // handed in is empty -- the "a bug in this crate" case. This is the only way
        // to test it deliberately: if the *real* tables ever disagreed this way,
        // `registered_kinds_match_product_graph_contributors` above would already be
        // failing, which is the point of that test.
        let err = resolve("forgejo", SYNTHETIC_KNOWN, &[]).unwrap_err();
        assert_eq!(
            err,
            NoSuchKind::NotRegistered {
                kind: "forgejo".into()
            }
        );
        let message = err.to_string();
        assert!(
            message.contains("bug in contreforts-product"),
            "got: {message}"
        );
    }

    #[test]
    fn unknown_kind_is_distinguished_and_suggests_a_typo() {
        let err = resolve("not-a-real-connector", SYNTHETIC_KNOWN, &[]).unwrap_err();
        assert_eq!(
            err,
            NoSuchKind::UnknownKind {
                kind: "not-a-real-connector".into()
            }
        );
        let message = err.to_string();
        assert!(message.contains("typo"), "got: {message}");

        // Also true against the *real* tables today: "gitlab" has no declaration and
        // is not wired into KNOWN_KINDS at all yet (C7), so it is unknown, not merely
        // feature-gated-off.
        // `Box<dyn ContrefortsConnector>` is not `Debug`, so `unwrap_err` (which
        // requires the `Ok` side to be `Debug` too) does not work here -- `.err()`
        // does not have that requirement.
        let real_err = build("gitlab", &BTreeMap::new()).err().unwrap();
        assert!(matches!(
            real_err,
            RegistryError::NoSuchKind(NoSuchKind::UnknownKind { .. })
        ));
    }

    #[test]
    fn the_three_cases_are_pairwise_distinct_values() {
        // Not just "each case has a test" -- the three must actually differ, not be
        // the same message wearing three names.
        let a = resolve("gitlab", SYNTHETIC_KNOWN, &[]).unwrap_err();
        let b = resolve("forgejo", SYNTHETIC_KNOWN, &[]).unwrap_err();
        let c = resolve("nonesuch", SYNTHETIC_KNOWN, &[]).unwrap_err();
        assert_ne!(a, b);
        assert_ne!(b, c);
        assert_ne!(a, c);
    }

    // ── forgejo, wired end to end through this module alone ─────────────────────

    #[cfg(feature = "forgejo")]
    #[test]
    fn forgejo_kind_resolves_to_a_working_connector() {
        let mut fields = BTreeMap::new();
        fields.insert("label".to_string(), "main".to_string());
        fields.insert(
            "instanceUrl".to_string(),
            "https://git.example.com".to_string(),
        );
        fields.insert("token".to_string(), "tok".to_string());

        let connector = build("forgejo", &fields).expect("forgejo must build");
        assert_eq!(connector.source_name(), "forgejo");
    }

    #[cfg(feature = "forgejo")]
    #[test]
    fn forgejo_build_reports_a_missing_required_field_by_name() {
        let mut fields = BTreeMap::new();
        fields.insert("label".to_string(), "main".to_string());
        // instanceUrl deliberately missing.
        fields.insert("token".to_string(), "tok".to_string());

        let err = build("forgejo", &fields).err().unwrap();
        let message = err.to_string();
        assert!(message.contains("instanceUrl"), "got: {message}");
    }

    #[cfg(not(feature = "forgejo"))]
    #[test]
    fn forgejo_feature_off_is_reported_as_not_compiled_in() {
        let err = build("forgejo", &BTreeMap::new()).err().unwrap();
        match err {
            RegistryError::NoSuchKind(NoSuchKind::FeatureNotCompiledIn { kind, feature }) => {
                assert_eq!(kind, "forgejo");
                assert_eq!(feature, "forgejo");
            }
            other => panic!("expected FeatureNotCompiledIn, got {other:?}"),
        }
    }

    #[cfg(not(feature = "forgejo"))]
    #[test]
    fn empty_registry_with_no_features_has_no_registered_kinds() {
        assert!(registered_kinds().is_empty());
    }
}
