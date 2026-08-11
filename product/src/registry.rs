//! Load-time connector registry (contreforts/contreforts-config-api#6, phase C item
//! C5 of the bootstrap epic, contreforts/contreforts-workspace#20).
//!
//! Turns a connector's declared `kind` (e.g. `"forgejo"`) plus a field map -- exactly
//! the `BTreeMap<String, String>` shape `contreforts-kg`'s generic `fetch_connector`
//! engine already returns (see `config_graph.rs::get_forgejo_connector` et al.), keyed
//! by the same short field names the declaration's own `sh:path`s use -- into a
//! working `Box<dyn ContrefortsConnector>`.
//!
//! ## Design decision 1: a generic builder, reversing this module's original stance
//!
//! **This reverses the design this module used to document here** -- the previous
//! version of this comment argued *against* a generic serde-based bridge, in favour
//! of a small hand-written adapter per connector (`build_forgejo`, reading
//! `"instanceUrl"`/`"token"` as Rust literals). contreforts/contreforts-config-api#9
//! is why that reversal is now correct rather than merely convenient, and it is
//! worth saying plainly why the earlier reasoning does not survive, rather than
//! leaving a future reader to wonder:
//!
//!   - The original comment's first ground was that "a uniform serde-based bridge
//!     would need every connector crate to align its field names". That is exactly
//!     what `contreforts:configField` (contreforts-core#16, D15) removes: a
//!     declaration now *states*, next to the field it describes, which config
//!     struct field it feeds (`forgejo:instanceUrl` -> `"url"`) -- so no alignment is
//!     needed, and the fact lives in the one place that can go stale loudly (a
//!     failed build, Part 3 below) rather than in a hand-written adapter no lint
//!     checks against the declaration at all.
//!   - The second ground was needing every connector to "derive `Deserialize`,
//!     ... a change to other repos this crate does not control the timing of". True,
//!     and irrelevant: `erpnext` and `pennylane` lack the derive, but they also
//!     publish no declaration, so they are not wired into this registry and cannot
//!     be reached through it. A connector only ever reaches [`KNOWN_KINDS`] /
//!     [`real_builders`] by publishing a declaration, and the same issue that adds
//!     a connector's declaration adds its `Deserialize`/`Serialize` derives (C7).
//!     There is no reachable state where a connector needs a bespoke adapter
//!     *because* the derive is missing.
//!
//! **Resolution now**: [`build_generic`] below, one function parameterised over a
//! connector's config type, its connector type and its constructor. It translates
//! the caller's field map through the *declared* configField mapping (Part 1, read
//! off `crate::CONTRIBUTORS`, generated at build time from the declaration itself --
//! never a hand-listed field name), deserializes the connector's own config type
//! from the result, and calls the constructor. `label` -- identity, not
//! configuration, per the same reasoning the old comment gave -- is simply absent
//! from the configField mapping and is never read; that is not special-cased here,
//! it falls out of only ever consulting the declared mapping (see
//! `registry_tests`/`tests` below for the test this issue asked to make that
//! property explicit rather than assumed).
//!
//! `contreforts-kg`'s own `set_forgejo_connector` still hand-lists `("label", ...),
//! ("instanceUrl", config.url.as_str()), ("token", ...)` for the opposite direction
//! (writing) -- that is untouched by this issue (out of scope: no change to
//! `contreforts-kg`), and is a reminder that the write side has not yet had its own
//! D15 moment.
//!
//! **The constructors are uniform**, checked across every connector that could ever
//! be wired here: `ForgejoConnector::new(&ForgejoConfig)`, `GitlabConnector::new(&GitlabConfig)`,
//! `O365Connector::new(&O365Config)`, `CaldavConnector::new(&CaldavConfig)` are all
//! `fn new(config: &Config) -> Result<Self, ConnectorError>` -- which is what makes
//! one generic function possible instead of four near-identical ones.
//!
//! ## Design decision 2: four distinguishable "no such kind" errors
//!
//! [`NoSuchKind`] has four variants, not one `None`:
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
//!   - [`NoSuchKind::DeclarationOnly`] -- new in contreforts/contreforts-config-api#17,
//!     the case the other three cannot express: known to this crate, declared, and a
//!     [`crate::CONTRIBUTORS`] entry (so its stored configuration *is* validated), but
//!     positively stated in `assemble::DECLARATION_ONLY_KINDS` to never have a
//!     registry builder, by design -- not a missing feature (the feature can be on),
//!     not a bug in this crate (nothing is out of sync), and not unknown (it is known
//!     and declared). `"stalwart"` is the first real instance: it publishes a
//!     declaration but does not implement `ContrefortsConnector` and cannot, since it
//!     depends on `contreforts-kg`. Checked in [`resolve`] before consulting
//!     [`KNOWN_KINDS`] at all, so it wins even for a kind [`KNOWN_KINDS`] has never
//!     heard of -- a declaration-only kind's [`NoSuchKind`] must never depend on
//!     whether someone also remembered to add it there.
//!
//! ## Design decision 3: registry keys and the product graph's connectors are checked
//! from both sides, not asserted equal (revised by
//! contreforts/contreforts-config-api#11)
//!
//! This module used to assert that [`registered_kinds`] and [`crate::CONTRIBUTORS`]
//! were the *identical* set, on the grounds that [`KNOWN_KINDS`]'s single entry today,
//! [`real_builders`]'s single `#[cfg]`-gated push, and `build.rs`'s own `CONNECTORS`
//! table all key off the same literal Cargo feature name `"forgejo"`, read via
//! `CARGO_FEATURE_FORGEJO` -- three independent mechanisms that, for a fixed set of
//! Cargo features, could only disagree by accident.
//!
//! **That equality stops being true the moment a connector's configuration is stored
//! in the product graph without this crate being able to construct it** --
//! `contreforts-connector-stalwart` is exactly this: it has a `ConnectorDescriptor` in
//! `contreforts-kg` (so its config is validated and stored like any other), but does
//! not implement `ContrefortsConnector` at all (contreforts/contreforts-config-api#6's
//! issue text, verified against its own source), and depends on `contreforts-kg`, so
//! this crate could not construct it even if the trait existed. Giving it a
//! declaration (contreforts/contreforts-config-api#17, C7 of the bootstrap epic,
//! contreforts/contreforts-workspace#20) adds it to [`crate::CONTRIBUTORS`] with
//! no [`real_builders`] entry to match, and the old strict equality would have
//! failed -- correctly, but for a case that is not a bug.
//!
//! The replacement is **not** "contributors may contain extra kinds", which is the
//! failure mode this epic has hit repeatedly: a forgotten [`real_builders`] entry and a
//! kind that legitimately has no builder must stay distinguishable, or the whole check
//! stops catching the bug it exists for. Instead, [`check_registry_and_contributors_agree`]
//! checks three things, none inferred from the others:
//!
//!   - every registry kind ([`registered_kinds`]'s keys) is a contributor -- unchanged,
//!     still strict. A builder for a kind whose declaration never landed, or was
//!     removed, is a bug in this crate's wiring.
//!   - every contributor that is **not** a registry kind must be one this crate has
//!     **positively declared** declaration-only -- `assemble::DECLARATION_ONLY_KINDS`,
//!     alongside [`KNOWN_KINDS`] here and `CONNECTORS` in `build.rs` as this crate's
//!     third piece of connector wiring. Never inferred from [`real_builders`] simply
//!     having no entry: that inference is precisely what would make a forgotten entry
//!     indistinguishable from a deliberate one.
//!   - no kind declared declaration-only may itself have a registry builder -- the
//!     statement and a builder existing are a direct contradiction, caught rather than
//!     silently letting the builder win.
//!
//! [`tests::registered_kinds_match_product_graph_contributors`] runs this against the
//! real [`registered_kinds`], [`crate::CONTRIBUTORS`] and `assemble::DECLARATION_ONLY_KINDS`
//! for whatever feature set the current test binary was built with, every time `cargo
//! test` runs -- exactly as the old strict-equality test did. `DECLARATION_ONLY_KINDS`
//! was empty from contreforts/contreforts-config-api#11, when this was written, until
//! contreforts/contreforts-config-api#17 gave it its first entry (`"stalwart"`) -- so
//! for a long stretch that real-data test could not exercise any of the three failure
//! modes no matter how the code drifted; only run with `--features stalwart` does it
//! see a non-empty list for the first time. See this module's own `tests` for the
//! synthetic tables that exercised every failure mode before that, the same way
//! [`SYNTHETIC_KNOWN`] exists so design decision 2's four `NoSuchKind` cases don't
//! need the real tables to be broken to be tested.

use std::collections::BTreeMap;
use std::fmt;

#[cfg(any(
    feature = "forgejo",
    feature = "gitlab",
    feature = "caldav",
    feature = "o365",
    feature = "erpnext",
    feature = "pennylane",
    feature = "visio"
))]
use contreforts_core::ConnectorError;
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

/// Every connector kind this crate has wired that *could* have a registry builder --
/// i.e. one more entry here, plus one more `#[cfg(feature = "...")]`-gated
/// `build_*`/`real_builders` push below, is what extending this to a new
/// constructible connector looks like. **Not** every connector `build.rs`'s
/// `CONNECTORS` table wires, though: a declaration-only kind (`"stalwart"`,
/// `assemble::DECLARATION_ONLY_KINDS`) never belongs here, because [`resolve`] checks
/// `declaration_only_kinds` before ever consulting this table -- an entry here for a
/// kind that will never have a builder would be dead weight, not a second source of
/// truth. Six entries today: `contreforts-connector-forgejo`
/// (contreforts/contreforts-config-api#4) plus, added by
/// contreforts/contreforts-config-api#21 (C7 step 2), `contreforts-connector-gitlab`,
/// `contreforts-connector-caldav` and `contreforts-connector-o365` -- and, added by
/// contreforts/contreforts-config-api#23 (C7's last issue), `contreforts-connector-erpnext`
/// and `contreforts-connector-pennylane`, the two singleton connectors -- all six
/// implement `ContrefortsConnector` and derive `Serialize`/`Deserialize`, unlike
/// `"stalwart"` above.
const KNOWN_KINDS: &[KnownKind] = &[
    KnownKind {
        kind: "forgejo",
        feature: "forgejo",
        compiled_in: cfg!(feature = "forgejo"),
    },
    KnownKind {
        kind: "gitlab",
        feature: "gitlab",
        compiled_in: cfg!(feature = "gitlab"),
    },
    KnownKind {
        kind: "caldav",
        feature: "caldav",
        compiled_in: cfg!(feature = "caldav"),
    },
    KnownKind {
        kind: "o365",
        feature: "o365",
        compiled_in: cfg!(feature = "o365"),
    },
    KnownKind {
        kind: "erpnext",
        feature: "erpnext",
        compiled_in: cfg!(feature = "erpnext"),
    },
    KnownKind {
        kind: "pennylane",
        feature: "pennylane",
        compiled_in: cfg!(feature = "pennylane"),
    },
];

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

/// The generic builder (contreforts/contreforts-config-api#9, Part 2): one function,
/// parameterised over a connector's runtime config type `C`, its connector type `T`
/// and its constructor -- see this module's design decision 1 for why a single
/// generic function is possible where previously it was not.
///
/// `config_fields` is `(declared local field name, contreforts:configField target)`
/// pairs -- exactly `crate::ContributorInfo::config_fields`, generated at build time
/// from the declaration's own annotations (Part 1,
/// `assemble.rs::render_generated_rs`). A property with no annotation (identity,
/// like forgejo's `label`, or platform-stored state, like `groupMapping`) is simply
/// not in this slice and is never read here -- this is how "identity fields must
/// not be passed" falls out rather than being special-cased, per this issue's own
/// requirement.
///
/// Two checks live here, both new in this issue:
///   - an empty `config_fields` is refused outright (Part 3) rather than silently
///     building a connector from an empty config. The *primary* enforcement of this
///     is `assemble.rs`'s build-time completeness lint
///     (`check_every_contributor_names_a_config_field`), which stops a
///     zero-configField wired kind from ever reaching a real `cargo build` in the
///     first place -- unreachable via [`real_builders`] in practice, the same way
///     [`NoSuchKind::NotRegistered`] is. This is the defense that fires if that
///     invariant is ever bypassed, so it still fails loud rather than reporting a
///     false success.
///   - after deserializing `C`, `serde_json::to_value(&config)` recovers `C`'s real
///     field names, and every declared `configField` target is checked against them
///     (Part 4). `serde`'s default unknown-field tolerance means a `configField`
///     naming a struct field that does not exist would otherwise vanish without a
///     trace whenever the real field is `Option` -- see this module's own tests for
///     the mutation that proves it.
///
/// Runs on every call, not just the first -- see this module's own doc comment
/// above ("this crate does") for why a true `cargo build`-time check is not
/// reachable here: `build.rs` has no dependency on any connector crate's real
/// config type, only on its declaration's Turtle, so it cannot itself call
/// `serde_json::to_value` on anything. This is the earliest point in the crate's
/// own compiled code that a real `C` value exists to check against. The cost is one
/// small JSON round-trip per connector construction, which is not on any hot path
/// in this crate.
///
/// ## contreforts/contreforts-config-api#19: dotted `configField`s, for nested config
///
/// Added the moment a connector's own config type nests -- `CaldavConfig.auth` and
/// `O365Config.auth` are both a `#[serde(tag = "type", rename_all = "snake_case")]`
/// enum, not `#[serde(flatten)]`, so the JSON they deserialize from is nested
/// (`{"auth": {"type": "basic", ...}}`), and the flat object this function built
/// before #19 could never produce that shape. A `configField` may now contain one
/// `.`, e.g. `"auth.username"`, which builds a nested object instead of a flat key
/// with a literal dot in it.
///
/// **Only one level of nesting is supported.** Every dotted `configField` any
/// connector's declaration actually needs today -- checked against CalDAV's and
/// O365's real config types, not assumed, per #19's own issue text -- is exactly one
/// level deep (`auth.username`, never `auth.foo.bar`). Generalising to arbitrary
/// depth before a second level is ever needed would be exactly the speculative
/// generality this module's other design decisions argue against elsewhere in this
/// file (see [`KNOWN_KINDS`]'s doc comment on not adding an entry before a connector
/// is constructible). `config_field_name.split_once('.')` is the concrete choice:
/// it splits on the *first* dot only, so a hypothetical `"a.b.c"` would build
/// `{"a": {"b.c": ...}}` -- a literal dot inside the leaf key -- rather than a
/// second level of nesting. If a future connector genuinely needs two levels, this
/// is the one place to extend, and this function's own tests should gain a case
/// proving it before the split changes.
///
/// **Conflicts are new with dotted paths and must never be resolved silently.** Two
/// declared `configField`s can now disagree about the same JSON path in a way flat
/// keys never could: one names a path a plain value (`"auth"`) while another names
/// it, or a child of it, a nested object (`"auth.username"`). `flat_owner` and
/// `nested_owner` below record, per top-level key, which declared property/
/// `configField` first wrote to it which way, purely so a conflict's error can name
/// both offenders -- `object` itself is the only state construction needs. A
/// conflict fails the build outright, before any deserialization is attempted.
/// contreforts/contreforts-core#16's rule 1 lint already rejects two property shapes
/// naming the *identical* `configField` string, but compares whole strings and does
/// not see `"auth"` and `"auth.username"` as related at all -- this function is the
/// only place today that catches this shape of conflict. Whether rule 1 should be
/// extended to catch it earlier, at declaration-lint time, in `contreforts-declaration`,
/// is a question for that repo -- out of scope here, see the PR description for #19.
///
/// **Part 4's existence check also walks one dot now** ([`config_field_exists`]),
/// for the same reason it was added in the first place: a `configField` of
/// `"auth.typo"` must be caught as naming no real field exactly as a flat typo
/// already was, not exempted from the one guard that exists to catch it, and not
/// falsely rejected by looking for a literal top-level key `"auth.typo"` that a
/// correct nested annotation would never produce either.
///
/// `#[cfg(any(feature = "forgejo", feature = "gitlab", feature = "caldav", feature =
/// "o365", feature = "erpnext", feature = "pennylane"))]`, matching every connector
/// that calls it today (`build_forgejo`, `build_gitlab`, `build_caldav`, `build_o365`,
/// `build_erpnext`, `build_pennylane`, below) -- the same reason `require_field`
/// carried this gate before this issue. A new connector's own `#[cfg(feature =
/// "...")]`-gated table entry would call this too, without needing a new variant added
/// to this gate if it happened to share an existing feature name, but a genuinely new
/// feature must be added here: Rust only requires *a* caller to exist under the active
/// feature set, not a specific one, but the function itself must still be compiled in
/// for that feature.
#[cfg(any(
    feature = "forgejo",
    feature = "gitlab",
    feature = "caldav",
    feature = "o365",
    feature = "erpnext",
    feature = "pennylane",
    feature = "visio"
))]
fn build_generic<C, T>(
    kind: &str,
    fields: &BTreeMap<String, String>,
    config_fields: &[(&'static str, &'static str)],
    ctor: impl FnOnce(&C) -> Result<T, ConnectorError>,
) -> Result<Box<dyn ContrefortsConnector>, BuildError>
where
    C: serde::de::DeserializeOwned + serde::Serialize,
    T: ContrefortsConnector + 'static,
{
    if config_fields.is_empty() {
        return Err(BuildError(format!(
            "{kind}: its declaration names zero contreforts:configField properties, so \
             there is nothing to build a runtime config from -- this should already have \
             failed the product graph's build-time completeness check (contreforts-product's \
             assemble.rs); reaching this guard at all is itself a bug in contreforts-product, \
             not a configuration problem"
        )));
    }

    let mut object = serde_json::Map::with_capacity(config_fields.len());
    // Per top-level key, which declared property/configField first wrote to it as a
    // plain value ("auth") vs. as the parent of a nested object ("auth.username") --
    // #19, Part 2. Conflict detection and error messages only; `object` is the only
    // state construction itself needs.
    let mut flat_owner: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    let mut nested_owner: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    // Which configFields this instance actually supplied -- see the Part 4 loop below.
    let mut applied: Vec<&str> = Vec::new();

    for (declared_name, config_field_name) in config_fields {
        let declared_name = *declared_name;
        let config_field_name = *config_field_name;
        // A declared field absent from the map is NORMAL for a tagged union: only the
        // selected variant's fields are ever stored, so caldav's `username`/`password`
        // are absent whenever `authMode` is `"bearer"`, and present whenever it is
        // `"basic"` (contreforts/contreforts-config-api#21, found by the first real
        // union -- the synthetic fixture in #19 supplied every field, so this never
        // surfaced). A flat list of configFields cannot know which subset a given
        // instance ought to carry; the connector's own config type does. So skip the
        // absent field and let deserialization decide, translating its complaint back
        // to the declared name below.
        let Some(value) = fields.get(declared_name) else {
            continue;
        };
        applied.push(config_field_name);

        // #19, Part 1: split on the *first* dot only -- one level of nesting, see
        // this function's doc comment above for why.
        match config_field_name.split_once('.') {
            None => {
                if let Some((other_declared, other_field)) = nested_owner.get(config_field_name) {
                    return Err(BuildError(format!(
                        "{kind}: contreforts:configField \"{config_field_name}\" (declared on \
                         property \"{declared_name}\") conflicts with \"{other_field}\" \
                         (declared on property \"{other_declared}\") -- one names \
                         \"{config_field_name}\" a plain value, the other a nested object under \
                         it; contreforts-product will not silently pick one"
                    )));
                }
                flat_owner.insert(config_field_name, (declared_name, config_field_name));
                object.insert(
                    config_field_name.to_string(),
                    serde_json::Value::String(value.clone()),
                );
            }
            Some((outer, inner)) => {
                if let Some((other_declared, other_field)) = flat_owner.get(outer) {
                    return Err(BuildError(format!(
                        "{kind}: contreforts:configField \"{config_field_name}\" (declared on \
                         property \"{declared_name}\") conflicts with \"{other_field}\" \
                         (declared on property \"{other_declared}\") -- one names \"{outer}\" a \
                         nested object, the other a plain value; contreforts-product will not \
                         silently pick one"
                    )));
                }
                nested_owner
                    .entry(outer)
                    .or_insert((declared_name, config_field_name));
                let entry = object
                    .entry(outer.to_string())
                    .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
                match entry {
                    serde_json::Value::Object(inner_map) => {
                        inner_map
                            .insert(inner.to_string(), serde_json::Value::String(value.clone()));
                    }
                    _ => {
                        // Unreachable given the flat_owner check just above: the only way
                        // `entry` is not already an object is if a flat write to `outer`
                        // landed here first, which that check refuses. Defensive, not a
                        // real code path -- fails loudly rather than assuming.
                        return Err(BuildError(format!(
                            "{kind}: contreforts:configField \"{config_field_name}\" (declared \
                             on property \"{declared_name}\") expects \"{outer}\" to be a \
                             nested object, but it was already written some other way -- this \
                             should be unreachable given the checks above; this is a bug in \
                             contreforts-product, not a configuration problem"
                        )));
                    }
                }
            }
        }
    }

    let config: C = serde_json::from_value(serde_json::Value::Object(object)).map_err(|e| {
        let detail = e.to_string();
        BuildError(format!(
            "{kind}: could not build its runtime config: {detail}{}",
            declared_name_hint(&detail, config_fields)
        ))
    })?;

    // Part 4: `serde_json::to_value` on the constructed config recovers C's real
    // field names -- a configField naming anything else is a typo the connector
    // will otherwise silently never see. #19: walks one dot, same depth the
    // construction above supports, via `config_field_exists`.
    let real_fields = serde_json::to_value(&config)
        .ok()
        .and_then(|v| match v {
            serde_json::Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default();
    for (declared_name, config_field_name) in config_fields {
        // Only check the configFields this instance actually supplied. For a tagged
        // union the constructed config exposes exactly one variant, so `auth.username`
        // genuinely does not exist on a `bearer` instance -- checking it there would
        // reject every valid union write (contreforts/contreforts-config-api#21).
        // A typo in a field the caller did not supply had no effect on *this*
        // construction, and is caught the moment a write does supply it.
        if !applied.contains(config_field_name) {
            continue;
        }
        if !config_field_exists(&real_fields, config_field_name) {
            return Err(BuildError(format!(
                "{kind}: contreforts:configField \"{config_field_name}\" (declared on property \
                 \"{declared_name}\") names no field on {kind}'s runtime config struct -- check \
                 the declaration for a typo against the connector's own config type"
            )));
        }
    }

    ctor(&config)
        .map(|c| Box::new(c) as Box<dyn ContrefortsConnector>)
        .map_err(|e| BuildError(format!("{kind}: {e}")))
}

/// Whether `configField` names a real field on `real` -- `serde_json::to_value`'d
/// off a connector's actual constructed config, per [`build_generic`]'s Part 4.
/// Walks one dot, matching the one level of nesting [`build_generic`]'s own
/// construction supports (see that function's doc comment): a flat `configField` is
/// a direct key lookup; a dotted one requires the outer key to itself be a JSON
/// object and the inner key to be one of its keys. A missing outer key, an outer key
/// present but not an object, or a missing inner key all mean the annotation names
/// nothing real.
#[cfg(any(
    feature = "forgejo",
    feature = "gitlab",
    feature = "caldav",
    feature = "o365",
    feature = "erpnext",
    feature = "pennylane",
    feature = "visio"
))]
fn config_field_exists(
    real: &serde_json::Map<String, serde_json::Value>,
    config_field_name: &str,
) -> bool {
    match config_field_name.split_once('.') {
        None => real.contains_key(config_field_name),
        Some((outer, inner)) => real
            .get(outer)
            .and_then(|v| v.as_object())
            .map(|inner_map| inner_map.contains_key(inner))
            .unwrap_or(false),
    }
}

/// Translates serde's ``missing field `url` `` back into the name the *declaration*
/// uses for it (`instanceUrl`), so an operator reading the error sees the field they
/// configured rather than a Rust struct member they have never heard of.
///
/// Needed because contreforts/contreforts-config-api#21 stopped treating an absent
/// declared field as an error in `build_generic` -- absence is normal for a tagged
/// union -- which moved "this was actually required" from that loop to the connector's
/// own `Deserialize`. Serde knows the truth; it just reports it in the config type's
/// vocabulary. Matching on the last path segment covers both flat (`url`) and dotted
/// (`auth.access_token`) configFields.
///
/// Returns an empty string when nothing matches, so the caller can append it blindly.
///
/// Gated exactly like `build_generic`, its only caller, and for the same reason: the list
/// names the **constructible** connectors, not all of them — a declaration-only connector
/// (stalwart, visio, ciso-assistant, text-mirror) never reaches this path. Without the gate
/// this was dead code under `default = []`, which `cargo clippy -p contreforts-product
/// -- -D warnings` refuses; nobody saw it because that command could not run at all until
/// contreforts/contreforts-config-api#52.
///
/// Preferred over `#[allow(dead_code)]`: forgetting to extend this list when a constructible
/// connector is added produces a warning, where an `allow` would blind the check permanently.
#[cfg(any(
    feature = "forgejo",
    feature = "gitlab",
    feature = "caldav",
    feature = "o365",
    feature = "erpnext",
    feature = "pennylane",
    feature = "visio"
))]
fn declared_name_hint(detail: &str, config_fields: &[(&'static str, &'static str)]) -> String {
    let Some(rest) = detail.split_once("missing field `").map(|(_, r)| r) else {
        return String::new();
    };
    let Some(missing) = rest.split_once('`').map(|(f, _)| f) else {
        return String::new();
    };
    let declared: Vec<&str> = config_fields
        .iter()
        .filter(|(_, path)| path.rsplit('.').next() == Some(missing))
        .map(|(declared, _)| *declared)
        .collect();
    match declared.as_slice() {
        [] => String::new(),
        names => format!(" -- declared as '{}'", names.join("' / '")),
    }
}

/// forgejo's table entry -- design decision 1 above. Names only its config type,
/// connector type and constructor, plus the `config_fields` slice read off the
/// build-time-generated `crate::CONTRIBUTORS`; no connector field name (e.g.
/// `"instanceUrl"`, `"token"`) appears anywhere in this crate any more -- those live
/// only in `declaration.ttl`, in `contreforts-connector-forgejo`.
#[cfg(feature = "forgejo")]
fn build_forgejo(
    fields: &BTreeMap<String, String>,
) -> Result<Box<dyn ContrefortsConnector>, BuildError> {
    use contreforts_connector_forgejo::{ForgejoConfig, ForgejoConnector};

    let config_fields = crate::CONTRIBUTORS
        .iter()
        .find(|c| c.kind == "forgejo")
        .map(|c| c.config_fields)
        .unwrap_or(&[]);

    build_generic::<ForgejoConfig, ForgejoConnector>(
        "forgejo",
        fields,
        config_fields,
        ForgejoConnector::new,
    )
}

/// gitlab's table entry -- copies `build_forgejo`'s pattern exactly
/// (contreforts/contreforts-config-api#21, C7 step 2). No connector field name (e.g.
/// `"instanceUrl"`, `"token"`) appears anywhere in this crate -- those live only in
/// `declaration.ttl`, in `contreforts-connector-gitlab`.
#[cfg(feature = "gitlab")]
fn build_gitlab(
    fields: &BTreeMap<String, String>,
) -> Result<Box<dyn ContrefortsConnector>, BuildError> {
    use contreforts_connector_gitlab::{GitlabConfig, GitlabConnector};

    let config_fields = crate::CONTRIBUTORS
        .iter()
        .find(|c| c.kind == "gitlab")
        .map(|c| c.config_fields)
        .unwrap_or(&[]);

    build_generic::<GitlabConfig, GitlabConnector>(
        "gitlab",
        fields,
        config_fields,
        GitlabConnector::new,
    )
}

/// caldav's table entry -- copies `build_forgejo`'s pattern exactly
/// (contreforts/contreforts-config-api#21, C7 step 2). `CaldavConfig` nests its auth
/// union behind `auth: CaldavAuth` (`#[serde(tag = "type", rename_all =
/// "snake_case")]`), reached through `build_generic` via `declaration.ttl`'s dotted
/// `contreforts:configField "auth.type"` / `"auth.username"` / `"auth.password"` /
/// `"auth.token"` annotations (contreforts/contreforts-config-api#20) -- nothing
/// connector-specific here, `build_generic` alone is what makes the nested
/// deserialization work.
#[cfg(feature = "caldav")]
fn build_caldav(
    fields: &BTreeMap<String, String>,
) -> Result<Box<dyn ContrefortsConnector>, BuildError> {
    use contreforts_connector_caldav::{CaldavConfig, CaldavConnector};

    let config_fields = crate::CONTRIBUTORS
        .iter()
        .find(|c| c.kind == "caldav")
        .map(|c| c.config_fields)
        .unwrap_or(&[]);

    build_generic::<CaldavConfig, CaldavConnector>(
        "caldav",
        fields,
        config_fields,
        CaldavConnector::new,
    )
}

/// o365's table entry -- copies `build_forgejo`'s pattern exactly
/// (contreforts/contreforts-config-api#21, C7 step 2). `O365Config` nests its auth
/// union behind `auth: O365Auth` (`#[serde(tag = "type", rename_all =
/// "snake_case")]`), reached the same way `build_caldav` reaches `CaldavAuth`, via
/// dotted `contreforts:configField` paths on `declaration.ttl`.
#[cfg(feature = "o365")]
fn build_o365(
    fields: &BTreeMap<String, String>,
) -> Result<Box<dyn ContrefortsConnector>, BuildError> {
    use contreforts_connector_o365::{O365Config, O365Connector};

    let config_fields = crate::CONTRIBUTORS
        .iter()
        .find(|c| c.kind == "o365")
        .map(|c| c.config_fields)
        .unwrap_or(&[]);

    build_generic::<O365Config, O365Connector>("o365", fields, config_fields, O365Connector::new)
}

/// erpnext's table entry -- copies `build_forgejo`'s pattern exactly
/// (contreforts/contreforts-config-api#23, C7's last issue). ERPNext is a singleton
/// connector (`set_erpnext_connector` writes no `label`), but that changes nothing
/// here: `build_generic` only ever reads `config_fields`, and `label` was already
/// absent from every prior connector's config, never present-but-ignored -- see this
/// module's own tests for the assertion that a wholly absent `label` behaves
/// identically. `customer_group` and `territory` are required by `ErpNextConfig` but
/// never among the four fields `set_erpnext_connector` stores; their
/// `#[serde(default = "...")]` in `contreforts-connector-erpnext`'s own `config.rs`
/// carries construction from the four stored fields alone. No connector field name
/// (e.g. `"companyName"`, `"apiKey"`) appears anywhere in this crate -- those live
/// only in `declaration.ttl`, in `contreforts-connector-erpnext`.
#[cfg(feature = "erpnext")]
fn build_erpnext(
    fields: &BTreeMap<String, String>,
) -> Result<Box<dyn ContrefortsConnector>, BuildError> {
    use contreforts_connector_erpnext::{ERPNextConnector, ErpNextConfig};

    let config_fields = crate::CONTRIBUTORS
        .iter()
        .find(|c| c.kind == "erpnext")
        .map(|c| c.config_fields)
        .unwrap_or(&[]);

    build_generic::<ErpNextConfig, ERPNextConnector>(
        "erpnext",
        fields,
        config_fields,
        ERPNextConnector::new,
    )
}

/// pennylane's table entry -- copies `build_forgejo`'s pattern exactly
/// (contreforts/contreforts-config-api#23, C7's last issue). Pennylane is the second
/// singleton connector, same "no label" non-event as erpnext above. `baseUrl` is
/// written from an `Option<String>` by `set_pennylane_connector`, so a stored
/// connector may lack it entirely -- since contreforts/contreforts-config-api#22, an
/// absent declared field is skipped rather than erroring in `build_generic`'s loop
/// above, leaving `PennylaneConfig`'s own `#[serde(default = "...")]` to supply
/// `DEFAULT_BASE_URL`. No connector field name (e.g. `"token"`, `"baseUrl"`) appears
/// anywhere in this crate -- those live only in `declaration.ttl`, in
/// `contreforts-connector-pennylane`.
#[cfg(feature = "pennylane")]
fn build_pennylane(
    fields: &BTreeMap<String, String>,
) -> Result<Box<dyn ContrefortsConnector>, BuildError> {
    use contreforts_connector_pennylane::{PennylaneConfig, PennylaneConnector};

    let config_fields = crate::CONTRIBUTORS
        .iter()
        .find(|c| c.kind == "pennylane")
        .map(|c| c.config_fields)
        .unwrap_or(&[]);

    build_generic::<PennylaneConfig, PennylaneConnector>(
        "pennylane",
        fields,
        config_fields,
        PennylaneConnector::new,
    )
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
        #[cfg(feature = "gitlab")]
        ("gitlab", build_gitlab as BuildFn),
        #[cfg(feature = "caldav")]
        ("caldav", build_caldav as BuildFn),
        #[cfg(feature = "o365")]
        ("o365", build_o365 as BuildFn),
        #[cfg(feature = "erpnext")]
        ("erpnext", build_erpnext as BuildFn),
        #[cfg(feature = "pennylane")]
        ("pennylane", build_pennylane as BuildFn),
    ]
}

/// The four distinguishable "no such kind" situations -- see this module's design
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
    /// Known to this crate, declared, and a [`crate::CONTRIBUTORS`] entry -- but
    /// positively stated in `assemble::DECLARATION_ONLY_KINDS` to have no registry
    /// builder, by design. Not a missing feature, not a bug in this crate, and not an
    /// unknown kind: `"stalwart"` (contreforts/contreforts-config-api#17) is known,
    /// its stored configuration is validated, and no Cargo feature, no field map and
    /// no registry change will ever make it constructible through [`build`].
    DeclarationOnly { kind: String },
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
            Self::DeclarationOnly { kind } => write!(
                f,
                "no connector of kind '{kind}': known to contreforts-product and present \
                 in the product graph, so its stored configuration is validated -- but \
                 it is declared declaration-only (assemble::DECLARATION_ONLY_KINDS): no \
                 connector implementation is ever registered for it here, and no \
                 configuration or Cargo feature will make it constructible through this \
                 registry"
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

/// The four-way "no such kind" decision, factored out of [`build`] purely so it can
/// be exercised directly against synthetic `known`/`builders`/`declaration_only_kinds`
/// tables in tests -- see this module's design note 2.
///
/// Order matters: `declaration_only_kinds` is checked *before* `known`, not after --
/// [`NoSuchKind::DeclarationOnly`] is a positive statement about a kind, never an
/// inference from what `known` does or does not say about it (the same "statement,
/// not inference" reasoning `assemble::DECLARATION_ONLY_KINDS`'s own doc comment
/// gives), so a declaration-only kind gets its honest case whether or not it also
/// happens to appear in [`KNOWN_KINDS`] -- which, for every declaration-only kind
/// today, it deliberately does not (see [`KNOWN_KINDS`]'s own doc comment).
fn resolve(
    kind: &str,
    known: &[KnownKind],
    builders: &[(&'static str, BuildFn)],
    declaration_only_kinds: &[&str],
) -> Result<BuildFn, NoSuchKind> {
    if let Some((_, build)) = builders.iter().find(|(k, _)| *k == kind) {
        return Ok(*build);
    }
    if declaration_only_kinds.contains(&kind) {
        return Err(NoSuchKind::DeclarationOnly {
            kind: kind.to_string(),
        });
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
/// [`real_builders`] / `assemble::DECLARATION_ONLY_KINDS` data tables via [`resolve`].
pub fn build(
    kind: &str,
    fields: &BTreeMap<String, String>,
) -> Result<Box<dyn ContrefortsConnector>, RegistryError> {
    let build_fn = resolve(
        kind,
        KNOWN_KINDS,
        &real_builders(),
        crate::assemble::DECLARATION_ONLY_KINDS,
    )
    .map_err(RegistryError::NoSuchKind)?;
    build_fn(fields).map_err(RegistryError::Build)
}

/// Every kind this build can actually construct right now -- [`real_builders`]'s key
/// set, exposed so a caller can enumerate what is available without probing kinds one
/// at a time.
pub fn registered_kinds() -> Vec<&'static str> {
    real_builders().into_iter().map(|(k, _)| k).collect()
}

/// The three-way check design decision 3 (revised) describes: registry kinds, product
/// graph contributors and this crate's positive declaration-only statements, checked
/// pairwise so none of the three failure modes can be inferred away by another.
///
/// Every argument is a plain slice, not [`registered_kinds`] / [`crate::CONTRIBUTORS`]
/// / `assemble::DECLARATION_ONLY_KINDS` read directly -- the same reason [`resolve`]
/// takes `known`/`builders` as parameters rather than reading [`KNOWN_KINDS`] /
/// [`real_builders`] itself: so tests can drive every failure mode with a synthetic
/// table, without needing a real drift between the tables (which would mean this test
/// suite is already failing) to exist first -- the synthetic tests below predate
/// `"stalwart"` (contreforts/contreforts-config-api#17) becoming a real
/// declaration-only connector and still pass unchanged now that one exists.
/// [`tests::registered_kinds_match_product_graph_contributors`]
/// is the one caller that passes the real data; everything else in this module's own
/// tests passes synthetic data.
///
/// Every error names the kind and which of the three checks it failed, so a real
/// failure here is actionable without reading this function's source.
///
/// `#[cfg(test)]`: unlike [`resolve`], this has no production caller -- it is a
/// build-time consistency check between this crate's own tables, meaningful only to
/// `cargo test`, the same way the strict-equality check this replaces used to live
/// entirely inline inside its one test rather than as a standalone function.
#[cfg(test)]
fn check_registry_and_contributors_agree(
    registry_kinds: &[&str],
    graph_kinds: &[&str],
    declaration_only_kinds: &[&str],
) -> Vec<String> {
    let mut errors = Vec::new();

    // Unchanged direction of the old strict-equality check: a registry builder for a
    // kind that never contributed to the product graph at all is a bug in this
    // crate's wiring (a stale KNOWN_KINDS/real_builders entry, most likely).
    for kind in registry_kinds {
        if !graph_kinds.contains(kind) {
            errors.push(format!(
                "'{kind}' has a registry builder (real_builders) but is not a product-graph \
                 contributor -- its declaration is missing, or its contributor entry was \
                 removed without removing the matching builder"
            ));
        }
    }

    // The check this issue exists for: a contributor with no registry builder must be
    // positively declared declaration-only, never assumed to be from the builder's
    // mere absence -- that assumption is exactly what would make a forgotten
    // real_builders() entry indistinguishable from a deliberate one.
    for kind in graph_kinds {
        if !registry_kinds.contains(kind) && !declaration_only_kinds.contains(kind) {
            errors.push(format!(
                "'{kind}' is a product-graph contributor with no registry builder, and this \
                 crate has not declared it declaration-only (assemble::DECLARATION_ONLY_KINDS) \
                 -- likely a forgotten real_builders() entry; if '{kind}' truly has no builder \
                 by design, add it to DECLARATION_ONLY_KINDS instead"
            ));
        }
    }

    // The direct contradiction: a kind stated declaration-only must never also have a
    // registry builder -- otherwise the statement itself would be false.
    for kind in declaration_only_kinds {
        if registry_kinds.contains(kind) {
            errors.push(format!(
                "'{kind}' is declared declaration-only (assemble::DECLARATION_ONLY_KINDS) but \
                 also has a registry builder -- a declaration-only kind must never have one; \
                 either the declaration-only statement is stale, or the builder should not exist"
            ));
        }
    }

    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "forgejo")]
    use contreforts_connector_forgejo::{ForgejoConfig, ForgejoConnector};

    // ── design note 3 (revised, contreforts/contreforts-config-api#11): registry
    // kinds and product graph contributors checked from both sides, against the real
    // tables ─────────────────────────────────────────────────────────────────────

    #[test]
    fn registered_kinds_match_product_graph_contributors() {
        // Real registry kinds, real product-graph contributors, and this crate's real
        // declaration-only statements, run through the same three-way check as the
        // synthetic tests below. `DECLARATION_ONLY_KINDS` is empty today (no
        // declaration-only connector has landed yet), so in practice this is still
        // exactly the old strict-equality check for whatever feature set this build
        // actually has -- but it is no longer *only* that check, and the day a
        // declaration-only connector lands, this keeps working without editing this
        // test.
        let registry_kinds = registered_kinds();
        let graph_kinds: Vec<&str> = crate::CONTRIBUTORS.iter().map(|c| c.kind).collect();
        let errors = check_registry_and_contributors_agree(
            &registry_kinds,
            &graph_kinds,
            crate::assemble::DECLARATION_ONLY_KINDS,
        );
        assert!(
            errors.is_empty(),
            "registry kinds and product graph contributors disagree:\n{}",
            errors.join("\n")
        );
    }

    // ── the same check, driven by synthetic tables -- contreforts/contreforts-config-api#11
    // is explicit that a check only ever exercised by passing input is not tested, and
    // no real declaration-only connector exists yet to exercise these with real data
    // ─────────────────────────────────────────────────────────────────────────────

    #[test]
    fn matching_registry_and_contributors_with_no_declaration_only_kinds_passes() {
        // The base case, equivalent to the old strict-equality check: identical sets,
        // nothing declared declaration-only, must pass.
        let errors = check_registry_and_contributors_agree(&["forgejo"], &["forgejo"], &[]);
        assert!(errors.is_empty(), "got: {errors:?}");
    }

    #[test]
    fn a_declaration_only_contributor_not_in_the_registry_passes() {
        // Scenario 1: "stalwart" is a contributor (its config is stored) but has no
        // registry builder -- and is positively declared declaration-only. This must
        // pass: it is exactly the legitimate case #11 makes room for.
        let errors = check_registry_and_contributors_agree(
            &["forgejo"],
            &["forgejo", "stalwart"],
            &["stalwart"],
        );
        assert!(errors.is_empty(), "got: {errors:?}");
    }

    #[test]
    fn a_declaration_only_contributor_with_a_registry_builder_anyway_fails() {
        // Scenario 2: mutation of the passing case above -- "stalwart" is still
        // declared declaration-only, but now also has a registry builder. That is a
        // direct contradiction and must fail, naming "stalwart".
        let errors = check_registry_and_contributors_agree(
            &["forgejo", "stalwart"],
            &["forgejo", "stalwart"],
            &["stalwart"],
        );
        assert_eq!(errors.len(), 1, "got: {errors:?}");
        assert!(errors[0].contains("stalwart"), "got: {errors:?}");
    }

    #[test]
    fn a_constructible_kind_with_no_builder_fails() {
        // Scenario 3: mutation of the first passing case -- "stalwart" is a
        // contributor with no registry builder, but this time it is NOT declared
        // declaration-only. This is the exact hazard the issue exists to catch: a
        // forgotten real_builders() entry, indistinguishable from a legitimate
        // declaration-only kind unless this check is run. Must fail, naming
        // "stalwart", and must NOT be confused with the registry-kinds-missing
        // direction (that failure is the next test).
        let errors =
            check_registry_and_contributors_agree(&["forgejo"], &["forgejo", "stalwart"], &[]);
        assert_eq!(errors.len(), 1, "got: {errors:?}");
        assert!(errors[0].contains("stalwart"), "got: {errors:?}");
        assert!(
            errors[0].contains("forgotten"),
            "must point at the likely cause; got: {errors:?}"
        );
    }

    #[test]
    fn a_registry_kind_missing_from_contributors_still_fails() {
        // The unchanged direction of the old strict-equality check: a registry
        // builder for a kind that never contributed to the product graph at all.
        // Mutation: from the matching base case, add a registry-only "ghost" kind.
        let errors =
            check_registry_and_contributors_agree(&["forgejo", "ghost"], &["forgejo"], &[]);
        assert_eq!(errors.len(), 1, "got: {errors:?}");
        assert!(errors[0].contains("ghost"), "got: {errors:?}");
    }

    #[test]
    fn the_three_failure_modes_are_independent_and_can_all_fire_together() {
        // Not just "each failure mode has its own test" -- all three must be able to
        // fire in the same call, each naming its own kind, none masking another.
        let errors = check_registry_and_contributors_agree(
            // "ghost": registry kind, not a contributor.
            // "stalwart": declared declaration-only, but also has a builder.
            &["forgejo", "ghost", "stalwart"],
            // "visio": contributor, no builder, not declared declaration-only.
            &["forgejo", "stalwart", "visio"],
            &["stalwart"],
        );
        assert_eq!(errors.len(), 3, "got: {errors:?}");
        assert!(
            errors.iter().any(|e| e.contains("ghost")),
            "got: {errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("stalwart")),
            "got: {errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("visio")),
            "got: {errors:?}"
        );
    }

    // ── the four distinguishable "no such kind" cases (design note 2) ───────────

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
        let err = resolve("gitlab", SYNTHETIC_KNOWN, &[], &[]).unwrap_err();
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
        let err = resolve("forgejo", SYNTHETIC_KNOWN, &[], &[]).unwrap_err();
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
        let err = resolve("not-a-real-connector", SYNTHETIC_KNOWN, &[], &[]).unwrap_err();
        assert_eq!(
            err,
            NoSuchKind::UnknownKind {
                kind: "not-a-real-connector".into()
            }
        );
        let message = err.to_string();
        assert!(message.contains("typo"), "got: {message}");

        // Also true against the *real* tables today: "erpnext" used to stand in for
        // this case (it had no declaration yet, per contreforts/contreforts-config-api#21's
        // own "Explicitly out of scope") but contreforts/contreforts-config-api#23 (C7's
        // last issue) wired it into KNOWN_KINDS, the same way "gitlab" stopped standing
        // in for this case once #21 wired *it* in -- see that comment's own history
        // above. "salesforce" has no declaration at all and is not wired into
        // KNOWN_KINDS, so it is unknown, not merely feature-gated-off.
        // `Box<dyn ContrefortsConnector>` is not `Debug`, so `unwrap_err` (which
        // requires the `Ok` side to be `Debug` too) does not work here -- `.err()`
        // does not have that requirement.
        let real_err = build("salesforce", &BTreeMap::new()).err().unwrap();
        assert!(matches!(
            real_err,
            RegistryError::NoSuchKind(NoSuchKind::UnknownKind { .. })
        ));
    }

    #[test]
    fn declaration_only_is_distinguished_and_names_it() {
        // "stalwart" is declared declaration-only but is deliberately absent from
        // SYNTHETIC_KNOWN entirely -- proving DeclarationOnly is returned from the
        // positive statement alone, not inferred from (or dependent on) any entry in
        // the known-kinds table. See resolve()'s own doc comment.
        let err = resolve("stalwart", SYNTHETIC_KNOWN, &[], &["stalwart"]).unwrap_err();
        assert_eq!(
            err,
            NoSuchKind::DeclarationOnly {
                kind: "stalwart".into()
            }
        );
        let message = err.to_string();
        assert!(message.contains("stalwart"), "got: {message}");
        assert!(message.contains("declaration-only"), "got: {message}");
    }

    #[cfg(feature = "stalwart")]
    #[test]
    fn stalwart_kind_resolves_to_declaration_only_through_the_real_registry() {
        // Unlike `unknown_kind_is_distinguished_and_suggests_a_typo`'s "erpnext" check
        // above, this exercises the real `assemble::DECLARATION_ONLY_KINDS` and
        // `KNOWN_KINDS` tables, not synthetic ones -- the first real, non-synthetic
        // input this module's DeclarationOnly case has ever seen
        // (contreforts/contreforts-config-api#17's own framing).
        let real_err = build("stalwart", &BTreeMap::new()).err().unwrap();
        match real_err {
            RegistryError::NoSuchKind(NoSuchKind::DeclarationOnly { kind }) => {
                assert_eq!(kind, "stalwart");
            }
            other => panic!("expected DeclarationOnly, got {other:?}"),
        }
    }

    #[test]
    fn the_four_cases_are_pairwise_distinct_values() {
        // Not just "each case has a test" -- the four must actually differ, not be
        // the same message wearing four names.
        let a = resolve("gitlab", SYNTHETIC_KNOWN, &[], &[]).unwrap_err();
        let b = resolve("forgejo", SYNTHETIC_KNOWN, &[], &[]).unwrap_err();
        let c = resolve("nonesuch", SYNTHETIC_KNOWN, &[], &[]).unwrap_err();
        let d = resolve("stalwart", SYNTHETIC_KNOWN, &[], &["stalwart"]).unwrap_err();
        assert_ne!(a, b);
        assert_ne!(b, c);
        assert_ne!(a, c);
        assert_ne!(a, d);
        assert_ne!(b, d);
        assert_ne!(c, d);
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

    #[cfg(feature = "gitlab")]
    #[test]
    fn gitlab_kind_resolves_to_a_working_connector() {
        let mut fields = BTreeMap::new();
        fields.insert("label".to_string(), "main".to_string());
        fields.insert(
            "instanceUrl".to_string(),
            "https://gitlab.example.com".to_string(),
        );
        fields.insert("token".to_string(), "tok".to_string());

        let connector = build("gitlab", &fields).expect("gitlab must build");
        assert_eq!(connector.source_name(), "gitlab");
    }

    // ── the two tagged unions, both variants each ────────────────────────────
    //
    // contreforts/contreforts-config-api#21. These are the first construction of a
    // connector whose runtime config is *nested* -- `CaldavConfig.auth` and
    // `O365Config.auth` are `#[serde(tag = "type", rename_all = "snake_case")]` enums,
    // reached only through the dotted `contreforts:configField` paths added by
    // contreforts/contreforts-config-api#20, which until now had been exercised solely
    // against a synthetic config type in this module's own tests.
    //
    // Both variants of each union are built deliberately: a discriminator that only
    // ever selects one variant proves half the mechanism. The `authMode` values here
    // are the ones `contreforts-kg` really writes, and they work untranslated because
    // they are already serde's `rename_all = "snake_case"` variant names.

    #[cfg(feature = "caldav")]
    #[test]
    fn caldav_builds_its_basic_auth_variant_through_dotted_config_fields() {
        let mut fields = BTreeMap::new();
        fields.insert("label".to_string(), "main".to_string());
        fields.insert(
            "instanceUrl".to_string(),
            "https://dav.example.com".to_string(),
        );
        fields.insert("authMode".to_string(), "basic".to_string());
        fields.insert("username".to_string(), "alice".to_string());
        fields.insert("password".to_string(), "pw".to_string());

        let connector = build("caldav", &fields).expect("caldav basic must build");
        assert_eq!(connector.source_name(), "caldav");
    }

    #[cfg(feature = "caldav")]
    #[test]
    fn caldav_builds_its_bearer_auth_variant_too() {
        let mut fields = BTreeMap::new();
        fields.insert("label".to_string(), "main".to_string());
        fields.insert(
            "instanceUrl".to_string(),
            "https://dav.example.com".to_string(),
        );
        fields.insert("authMode".to_string(), "bearer".to_string());
        fields.insert("token".to_string(), "tok".to_string());

        let connector = build("caldav", &fields).expect("caldav bearer must build");
        assert_eq!(connector.source_name(), "caldav");
    }

    #[cfg(feature = "o365")]
    #[test]
    fn o365_builds_its_client_credentials_variant_through_dotted_config_fields() {
        let mut fields = BTreeMap::new();
        fields.insert("label".to_string(), "main".to_string());
        fields.insert("authMode".to_string(), "client_credentials".to_string());
        fields.insert("tenantId".to_string(), "tenant".to_string());
        fields.insert("clientId".to_string(), "client".to_string());
        fields.insert("clientSecret".to_string(), "secret".to_string());

        let connector = build("o365", &fields).expect("o365 client_credentials must build");
        assert_eq!(connector.source_name(), "o365");
    }

    #[cfg(feature = "o365")]
    #[test]
    fn o365_builds_its_delegated_variant_too() {
        let mut fields = BTreeMap::new();
        fields.insert("label".to_string(), "main".to_string());
        fields.insert("authMode".to_string(), "delegated".to_string());
        // `token` is declared, and maps to `auth.access_token` -- a genuine name
        // mismatch that exists nowhere but in the declaration's configField.
        fields.insert("token".to_string(), "access".to_string());

        let connector = build("o365", &fields).expect("o365 delegated must build");
        assert_eq!(connector.source_name(), "o365");
    }

    /// `label` carries no `contreforts:configField` in any of the five declarations,
    /// so it is absent from every configField mapping and can never reach a runtime
    /// config. Asserted here against a *real* connector with a nested config rather
    /// than assumed from the flat case.
    #[cfg(feature = "caldav")]
    #[test]
    fn label_reaches_no_config_field_on_a_nested_connector_either() {
        let mut fields = BTreeMap::new();
        fields.insert("label".to_string(), "identity-not-config".to_string());
        fields.insert(
            "instanceUrl".to_string(),
            "https://dav.example.com".to_string(),
        );
        fields.insert("authMode".to_string(), "bearer".to_string());
        fields.insert("token".to_string(), "tok".to_string());
        // Not declared by caldav at all -- must be ignored, not error.
        fields.insert("somethingUndeclared".to_string(), "x".to_string());

        let connector = build("caldav", &fields).expect("caldav must build");
        assert_eq!(connector.source_name(), "caldav");
    }

    // ── the two singletons -- contreforts/contreforts-config-api#23, C7's last issue
    // ─────────────────────────────────────────────────────────────────────────────
    //
    // Unlike every connector above, ERPNext and Pennylane never store a `label` at
    // all (`set_erpnext_connector`/`set_pennylane_connector` pass `label: None` and
    // no label field to `write_connector`) -- there is simply no key for `build_generic`
    // to skip, rather than a key present but ignored. The tests below build both from
    // their *real* stored field sets -- exactly what `contreforts-kg`'s
    // `get_erpnext_connector`/`get_pennylane_connector` would hand back -- to assert
    // that is a non-event, not assumed.

    /// ERPNext's real stored field set: `companyName`, `instanceUrl`, `apiKey`,
    /// `apiSecret` -- exactly the four fields `set_erpnext_connector` writes, no
    /// `label` key anywhere in the map (contrast every `#[cfg(feature = "forgejo")]`/
    /// `"caldav"` test above, which always includes one). `ErpNextConfig` additionally
    /// requires `customer_group` and `territory`, which `set_erpnext_connector` never
    /// stores at all -- `#[serde(default = "...")]` on both (config.rs) is what carries
    /// construction through from just these four fields, proven here by never
    /// supplying either.
    #[cfg(feature = "erpnext")]
    #[test]
    fn erpnext_kind_resolves_to_a_working_connector_from_its_real_stored_fields() {
        let mut fields = BTreeMap::new();
        fields.insert("companyName".to_string(), "Acme".to_string());
        fields.insert(
            "instanceUrl".to_string(),
            "https://acme.erpnext.com".to_string(),
        );
        fields.insert("apiKey".to_string(), "key".to_string());
        fields.insert("apiSecret".to_string(), "secret".to_string());

        let connector = build("erpnext", &fields)
            .expect("erpnext must build from its four real stored fields alone");
        assert_eq!(connector.source_name(), "erpnext");
    }

    #[cfg(feature = "erpnext")]
    #[test]
    fn erpnext_build_reports_a_missing_required_field_by_name() {
        // The mutation proving a new failure path can fail: drop apiKey, one of the
        // four fields ERPNext genuinely stores and ErpNextConfig genuinely requires
        // (unlike customer_group/territory above, which are required by the config
        // type but never stored -- this is the other kind of required field, the one
        // that *is* stored). Must fail, naming the declared field ("apiKey"), not the
        // Rust struct field ("api_key") -- `declared_name_hint` is what translates it.
        let mut fields = BTreeMap::new();
        fields.insert("companyName".to_string(), "Acme".to_string());
        fields.insert(
            "instanceUrl".to_string(),
            "https://acme.erpnext.com".to_string(),
        );
        // apiKey deliberately missing.
        fields.insert("apiSecret".to_string(), "secret".to_string());

        let err = build("erpnext", &fields).err().unwrap();
        let message = err.to_string();
        assert!(message.contains("apiKey"), "got: {message}");
    }

    /// Pennylane's real stored field set: `token`, `baseUrl`. Both variants of the
    /// absent-optional path (contreforts/contreforts-config-api#22) are built here --
    /// `baseUrl` present, and, in the next test, `baseUrl` wholly absent.
    #[cfg(feature = "pennylane")]
    #[test]
    fn pennylane_kind_resolves_to_a_working_connector_from_its_real_stored_fields() {
        let mut fields = BTreeMap::new();
        fields.insert("token".to_string(), "tok".to_string());
        fields.insert(
            "baseUrl".to_string(),
            "https://app.pennylane.com/api/external/v2".to_string(),
        );

        let connector =
            build("pennylane", &fields).expect("pennylane must build from its real stored fields");
        assert_eq!(connector.source_name(), "pennylane");
    }

    /// The absent-optional path end to end through the registry, for the first time
    /// (contreforts/contreforts-config-api#22 introduced the skip-rather-than-error
    /// behaviour; contreforts/contreforts-config-api#23's own issue text is explicit
    /// that this had, until now, only ever run inside contreforts-connector-pennylane's
    /// own tests). `set_pennylane_connector` writes `baseUrl` from an
    /// `Option<String>`, so a stored connector may lack it entirely -- `token` alone
    /// must still build, with `PennylaneConfig`'s `#[serde(default = "...")]` supplying
    /// `DEFAULT_BASE_URL`.
    #[cfg(feature = "pennylane")]
    #[test]
    fn pennylane_constructs_from_token_alone() {
        let mut fields = BTreeMap::new();
        fields.insert("token".to_string(), "tok-only".to_string());
        // baseUrl deliberately absent -- the whole point of this test.

        let connector = build("pennylane", &fields)
            .expect("pennylane must build from token alone, falling back to DEFAULT_BASE_URL");
        assert_eq!(connector.source_name(), "pennylane");
    }

    #[cfg(feature = "pennylane")]
    #[test]
    fn pennylane_build_reports_a_missing_required_field_by_name() {
        // token is the one field Pennylane's declaration requires (sh:minCount 1) --
        // an empty field map must fail naming it, not silently build from
        // DEFAULT_BASE_URL alone.
        let err = build("pennylane", &BTreeMap::new()).err().unwrap();
        let message = err.to_string();
        assert!(message.contains("token"), "got: {message}");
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

    // ── Part 2: identity fields fall out, they are not special-cased ────────────

    #[cfg(feature = "forgejo")]
    #[test]
    fn label_and_an_unrelated_field_never_reach_the_config() {
        // `label` carries no contreforts:configField in forgejo's real declaration.ttl
        // (it is identity, not configuration -- design decision 1 above). Proving
        // this is not special-cased anywhere in `build_generic`: a field map that
        // includes `label` *and* a field the declaration never mentions at all must
        // build exactly as well as one with only the two real configFields, because
        // the generic builder only ever reads `config_fields` -- nothing else in the
        // map is looked at, whatever it contains.
        let mut fields = BTreeMap::new();
        fields.insert("label".to_string(), "main".to_string());
        fields.insert(
            "instanceUrl".to_string(),
            "https://git.example.com".to_string(),
        );
        fields.insert("token".to_string(), "tok".to_string());
        fields.insert("totallyUnrelatedField".to_string(), "ignored".to_string());

        let connector =
            build("forgejo", &fields).expect("label and an unrelated field must be tolerated");
        assert_eq!(connector.source_name(), "forgejo");
    }

    // ── Part 3: a wired kind naming zero configFields must fail, not silently
    // succeed with an empty config ────────────────────────────────────────────

    #[cfg(feature = "forgejo")]
    #[test]
    fn build_generic_refuses_an_empty_config_fields_slice_without_calling_the_constructor() {
        // The primary enforcement of Part 3 is
        // `assemble::check_every_contributor_names_a_config_field`, which fails a
        // real `cargo build` before a zero-configField wired kind can ever reach
        // this function through `real_builders`. This test exercises
        // `build_generic`'s own defense directly, with a synthetic empty
        // `config_fields` slice standing in for that (otherwise unreachable) case --
        // and proves the constructor is never even called: the closure panics if it
        // runs at all.
        let fields = BTreeMap::new();
        let err = build_generic::<ForgejoConfig, ForgejoConnector>(
            "synthetic-empty",
            &fields,
            &[],
            |_: &ForgejoConfig| -> Result<ForgejoConnector, ConnectorError> {
                panic!("constructor must not run when config_fields is empty")
            },
        )
        .err()
        .expect("an empty config_fields slice must be refused");
        let message = err.to_string();
        assert!(message.contains("synthetic-empty"), "got: {message}");
        assert!(message.contains("zero"), "got: {message}");
    }

    // ── Part 4: a configField naming a nonexistent struct field must be caught,
    // even when the real field is Option and deserialize alone would stay silent
    // ─────────────────────────────────────────────────────────────────────────

    #[cfg(feature = "forgejo")]
    #[derive(serde::Serialize, serde::Deserialize)]
    struct SyntheticOptionalConfig {
        real_field: Option<String>,
    }

    #[cfg(feature = "forgejo")]
    #[test]
    fn build_generic_catches_a_config_field_naming_a_nonexistent_struct_field() {
        // The correct annotation would name "real_field", the struct's one actual
        // field. Mutation: name "typo_field" instead -- a field that does not exist
        // on SyntheticOptionalConfig at all. Because real_field is Option, serde's
        // default unknown-field tolerance means `serde_json::from_value` SUCCEEDS
        // despite the typo (real_field simply stays None) -- without Part 4's
        // `serde_json::to_value` check, this call would sail through to the
        // constructor with a config that silently never got the value the
        // declaration claims it set. The panic in the constructor closure proves it
        // is never reached: the check must fire first.
        let mut fields = BTreeMap::new();
        fields.insert("declaredName".to_string(), "some-value".to_string());

        let err = build_generic::<SyntheticOptionalConfig, ForgejoConnector>(
            "synthetic",
            &fields,
            &[("declaredName", "typo_field")],
            |_| -> Result<ForgejoConnector, ConnectorError> {
                panic!("constructor must not run once the typo is caught")
            },
        )
        .err()
        .expect("a configField naming a nonexistent struct field must be rejected");

        let message = err.to_string();
        assert!(message.contains("synthetic"), "got: {message}");
        assert!(message.contains("declaredName"), "got: {message}");
        assert!(message.contains("typo_field"), "got: {message}");
    }

    #[cfg(feature = "forgejo")]
    #[test]
    fn build_generic_accepts_a_config_field_naming_a_real_struct_field() {
        // The control case for the mutation test above: the *correct* annotation
        // ("real_field", not "typo_field") must build cleanly, proving the Part 4
        // check does not reject valid mappings along with invalid ones.
        let mut fields = BTreeMap::new();
        fields.insert("declaredName".to_string(), "some-value".to_string());

        let connector = build_generic::<SyntheticOptionalConfig, ForgejoConnector>(
            "synthetic",
            &fields,
            &[("declaredName", "real_field")],
            |_| ForgejoConnector::new(&ForgejoConfig::new("https://git.example.com", "tok")),
        );
        assert!(
            connector.is_ok(),
            "a configField naming a real struct field must be accepted: {:?}",
            connector.err()
        );
    }

    // ── contreforts/contreforts-config-api#19, Part 1: a dotted configField builds
    // a nested object, and a tagged-enum discriminator field ("auth.type") selects
    // the right variant end to end. Mirrors CaldavAuth's real shape --
    // `#[serde(tag = "type", rename_all = "snake_case")]` -- rather than a
    // simplified struct, per the issue's own testing note: the tag is what makes
    // the discriminator work, and a simplified fixture would not prove it. ────────

    #[cfg(feature = "forgejo")]
    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum SyntheticAuth {
        Basic { username: String, password: String },
        Bearer { token: String },
    }

    #[cfg(feature = "forgejo")]
    #[derive(serde::Serialize, serde::Deserialize)]
    struct SyntheticNestedConfig {
        url: String,
        auth: SyntheticAuth,
    }

    #[cfg(feature = "forgejo")]
    #[test]
    fn a_dotted_config_field_builds_a_nested_object_and_selects_a_tagged_enum_variant() {
        // "auth.type" -> "basic" is the discriminator: contreforts-kg already stores
        // it as exactly serde's rename_all = "snake_case" variant name (per the
        // issue's own table), so it needs no translation here -- it is an ordinary
        // declared field like any other.
        let mut fields = BTreeMap::new();
        fields.insert("declaredUrl".to_string(), "https://example.com".to_string());
        fields.insert("declaredAuthType".to_string(), "basic".to_string());
        fields.insert("declaredUsername".to_string(), "alice".to_string());
        fields.insert("declaredPassword".to_string(), "s3cret".to_string());

        let connector = build_generic::<SyntheticNestedConfig, ForgejoConnector>(
            "synthetic-nested",
            &fields,
            &[
                ("declaredUrl", "url"),
                ("declaredAuthType", "auth.type"),
                ("declaredUsername", "auth.username"),
                ("declaredPassword", "auth.password"),
            ],
            |config| {
                assert_eq!(config.url, "https://example.com");
                assert_eq!(
                    config.auth,
                    SyntheticAuth::Basic {
                        username: "alice".to_string(),
                        password: "s3cret".to_string(),
                    }
                );
                ForgejoConnector::new(&ForgejoConfig::new("https://git.example.com", "tok"))
            },
        );
        assert!(
            connector.is_ok(),
            "a dotted configField must deserialize into a nested tagged enum: {:?}",
            connector.err()
        );
    }

    #[cfg(feature = "forgejo")]
    #[test]
    fn the_tagged_enum_discriminator_selects_the_other_variant_too() {
        // Same synthetic type, the opposite variant -- proves "auth.type" really
        // drives which variant gets selected, rather than Basic simply happening to
        // be first / a default.
        let mut fields = BTreeMap::new();
        fields.insert("declaredUrl".to_string(), "https://example.com".to_string());
        fields.insert("declaredAuthType".to_string(), "bearer".to_string());
        fields.insert("declaredToken".to_string(), "tok-123".to_string());

        let connector = build_generic::<SyntheticNestedConfig, ForgejoConnector>(
            "synthetic-nested-bearer",
            &fields,
            &[
                ("declaredUrl", "url"),
                ("declaredAuthType", "auth.type"),
                ("declaredToken", "auth.token"),
            ],
            |config| {
                assert_eq!(
                    config.auth,
                    SyntheticAuth::Bearer {
                        token: "tok-123".to_string(),
                    }
                );
                ForgejoConnector::new(&ForgejoConfig::new("https://git.example.com", "tok"))
            },
        );
        assert!(connector.is_ok(), "got: {:?}", connector.err());
    }

    // ── Part 2: two configFields disagreeing about the same path -- a plain value
    // and a nested object -- must fail loudly, naming both offenders, from either
    // write order ─────────────────────────────────────────────────────────────────

    #[cfg(feature = "forgejo")]
    #[test]
    fn a_flat_config_field_then_a_nested_child_of_it_is_a_conflict() {
        // Mutation of the passing nested-construction test above: "declaredAuth" now
        // also names plain "auth", alongside "declaredUsername" naming
        // "auth.username" -- a value and an object at the same path.
        let mut fields = BTreeMap::new();
        fields.insert("declaredAuth".to_string(), "flat-value".to_string());
        fields.insert("declaredUsername".to_string(), "alice".to_string());

        let err = build_generic::<SyntheticNestedConfig, ForgejoConnector>(
            "synthetic-conflict",
            &fields,
            &[
                ("declaredAuth", "auth"),
                ("declaredUsername", "auth.username"),
            ],
            |_| -> Result<ForgejoConnector, ConnectorError> {
                panic!("constructor must not run once a conflict is detected")
            },
        )
        .err()
        .expect("a plain value and a nested object at the same path must conflict");

        let message = err.to_string();
        assert!(message.contains("\"auth\""), "got: {message}");
        assert!(message.contains("\"auth.username\""), "got: {message}");
        assert!(message.contains("declaredAuth"), "got: {message}");
        assert!(message.contains("declaredUsername"), "got: {message}");
    }

    #[cfg(feature = "forgejo")]
    #[test]
    fn a_nested_config_field_then_a_flat_write_to_its_parent_is_also_a_conflict() {
        // The reverse order of the test above -- the nested write arrives first in
        // config_fields, proving the check catches the conflict from either
        // direction, not only when the flat write happens to come first.
        let mut fields = BTreeMap::new();
        fields.insert("declaredUsername".to_string(), "alice".to_string());
        fields.insert("declaredAuth".to_string(), "flat-value".to_string());

        let err = build_generic::<SyntheticNestedConfig, ForgejoConnector>(
            "synthetic-conflict-reversed",
            &fields,
            &[
                ("declaredUsername", "auth.username"),
                ("declaredAuth", "auth"),
            ],
            |_| -> Result<ForgejoConnector, ConnectorError> {
                panic!("constructor must not run once a conflict is detected")
            },
        )
        .err()
        .expect("a nested object and a plain value at the same path must conflict");

        let message = err.to_string();
        assert!(message.contains("\"auth\""), "got: {message}");
        assert!(message.contains("\"auth.username\""), "got: {message}");
        assert!(message.contains("declaredAuth"), "got: {message}");
        assert!(message.contains("declaredUsername"), "got: {message}");
    }

    // ── Part 3/4: the existence check walks a dotted path -- a typo inside a
    // nested configField must be caught exactly as a flat one already was, and a
    // correct nested annotation must not be falsely rejected ────────────────────

    #[cfg(feature = "forgejo")]
    #[derive(serde::Serialize, serde::Deserialize)]
    struct SyntheticNestedOptionalAuth {
        real_inner_field: Option<String>,
    }

    #[cfg(feature = "forgejo")]
    #[derive(serde::Serialize, serde::Deserialize)]
    struct SyntheticNestedOptionalConfig {
        auth: SyntheticNestedOptionalAuth,
    }

    #[cfg(feature = "forgejo")]
    #[test]
    fn build_generic_catches_a_typo_inside_a_nested_config_field() {
        // The correct annotation would be "auth.real_inner_field". Mutation: name
        // "auth.typo_field" instead -- a key that does not exist inside the nested
        // auth struct at all. Because real_inner_field is Option, serde's default
        // unknown-field tolerance means `serde_json::from_value` SUCCEEDS despite
        // the typo (the inner object deserializes with real_inner_field simply
        // staying None) -- the same trap
        // `build_generic_catches_a_config_field_naming_a_nonexistent_struct_field`
        // proves at the top level, now one level down. The panic in the constructor
        // closure proves the check fires before construction is ever attempted.
        let mut fields = BTreeMap::new();
        fields.insert("declaredName".to_string(), "some-value".to_string());

        let err = build_generic::<SyntheticNestedOptionalConfig, ForgejoConnector>(
            "synthetic-nested-typo",
            &fields,
            &[("declaredName", "auth.typo_field")],
            |_| -> Result<ForgejoConnector, ConnectorError> {
                panic!("constructor must not run once the typo is caught")
            },
        )
        .err()
        .expect("a configField naming a nonexistent nested field must be rejected");

        let message = err.to_string();
        assert!(message.contains("synthetic-nested-typo"), "got: {message}");
        assert!(message.contains("declaredName"), "got: {message}");
        assert!(message.contains("auth.typo_field"), "got: {message}");
    }

    #[cfg(feature = "forgejo")]
    #[test]
    fn build_generic_accepts_a_config_field_naming_a_real_nested_field() {
        // The control case for the mutation above: the *correct* nested annotation
        // ("auth.real_inner_field") must build cleanly. Without Part 4 walking the
        // path, this would look for a literal top-level key "auth.real_inner_field"
        // (which never exists) and wrongly reject a correct nested annotation, not
        // just fail to catch a typo -- this is the false-positive regression the
        // issue warns about.
        let mut fields = BTreeMap::new();
        fields.insert("declaredName".to_string(), "some-value".to_string());

        let connector = build_generic::<SyntheticNestedOptionalConfig, ForgejoConnector>(
            "synthetic-nested-ok",
            &fields,
            &[("declaredName", "auth.real_inner_field")],
            |_| ForgejoConnector::new(&ForgejoConfig::new("https://git.example.com", "tok")),
        );
        assert!(
            connector.is_ok(),
            "a configField naming a real nested field must be accepted: {:?}",
            connector.err()
        );
    }
}
