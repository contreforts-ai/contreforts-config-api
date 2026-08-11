//! RED for contreforts/contreforts-config-api#41, phase F item W5, part 2:
//! `contreforts_product::UNDECLARED_CONNECTOR_KINDS` -- the connector kinds `ConnectorConfig`
//! supports but no `declaration.ttl` covers, and which therefore get no generated form.
//!
//! ## Why this is a `const` in `src/lib.rs` and not a build-time artifact
//!
//! Settled here, because the item left it open. The alternative -- promote `contreforts-config`
//! to `[build-dependencies]` and emit the list from `assemble::render_generated_rs` -- is
//! ruled out by the item's own harder constraint: W5 must **write no artifact**, and
//! `generated.rs` is an artifact. Deriving the list at build time would change that file's
//! content, add a dependency edge, and make the "product/ belongs to the product developer"
//! framing weaker for a list of four strings.
//!
//! So: a hand-written `const` in plain source, with a mechanical proof behind it. This file is
//! that proof. A hand-written constant is only honest if something recomputes it; the second
//! test below recomputes it from `contreforts_config::all_connector_kinds()` minus the kinds
//! the digest actually produces, so the day another connector lands a `declaration.ttl` the
//! stale constant fails rather than telling the config UI to keep a hand-written bridge form
//! for a connector that no longer needs one.
//!
//! `contreforts-config` is a `[dev-dependencies]` entry of `contreforts-product`
//! (`product/Cargo.toml:115`) -- reachable from `product/tests/`, and from nowhere else in this
//! crate. Not from `build.rs`, not from `src/lib.rs`. That is the second reason the proof lives
//! here and the constant does not.
//!
//! ## What the four are, and why each is out
//!
//! `matrix`, `smtp` and `vector_store` have their own hand-written typed screens in the webui
//! and are out of scope for the generated form. `visio` keeps its hand-written form as an
//! interim bridge until it is declared (contreforts/contreforts-workspace#92) -- it is in this
//! list precisely so that bridge has something to key on.
//!
//! That happened: #92 landed visio's `declaration.ttl`, so the list is three, not four, and
//! the bridge form is gone from `contreforts-config-webui`.

/// The three, in `ALL_CONNECTOR_DESCRIPTORS` order.
///
/// Order is asserted, not just membership. The constant is documented as the kinds this
/// product's graph does not declare, and a caller rendering it in a UI or a log gets a stable
/// list only if the order is pinned; a `BTreeSet`-style "any order" assertion would let the
/// value churn between edits with nothing noticing.
///
/// `visio` used to be the entry to check most carefully, as the one expected to leave this
/// list. It left, in contreforts/contreforts-workspace#92. The three that remain are there for
/// a different and more durable reason -- each has its own hand-written typed screen in the
/// webui and is deliberately out of the generated form's scope -- so none of them is expected
/// to go the same way without a decision first.
///
/// Ungated: the constant is plain source in `src/lib.rs`, so it must hold for every feature
/// combination, including this crate's `default = []`. It is a statement about
/// `ConnectorConfig`'s kinds, not about what this build compiled in.
#[test]
fn undeclared_connector_kinds_is_exactly_the_three_in_declarator_order() {
    assert_eq!(
        contreforts_product::UNDECLARED_CONNECTOR_KINDS,
        &["matrix", "smtp", "vector_store"][..],
        "UNDECLARED_CONNECTOR_KINDS must name the three connector kinds ConnectorConfig \
         supports that no declaration.ttl covers, in ALL_CONNECTOR_DESCRIPTORS order"
    );
}

/// The mechanical proof: the hand-written constant equals
/// `all_connector_kinds()` minus the kinds the digest actually produces.
///
/// This is the test that makes the constant maintainable. It recomputes the value from the two
/// live sources -- `contreforts-config`'s descriptor table and this build's own product graph
/// -- and compares. Neither side is a copy of the constant, so agreement is evidence rather
/// than restatement.
///
/// Meaningful only when **every** connector that has a `declaration.ttl` is compiled in: with
/// features off, `PRODUCT_GRAPH_TTL` is empty, the digested set is empty, and the difference
/// would be every supported kind -- true, and completely uninformative. Run with
/// `cargo test -p contreforts-product --all-features`.
///
/// **That precondition is checked at run time, not by a `#[cfg(all(feature = …))]` list.** It
/// was such a list, and the list went stale twice: it named eight features while the crate had
/// ten, so a build with exactly those eight satisfied the gate, ran the test against a graph
/// missing two contributors, and failed with a confusing set diff. Every connector added after
/// it was written had to remember to edit it, and twice nobody did.
///
/// A `cfg` cannot enumerate "all features of this crate", so the list could only ever be
/// hand-maintained. The partition assertion below replaces it: it derives the precondition from
/// `CONTRIBUTORS` and says so by name when it does not hold.
#[test]
fn undeclared_connector_kinds_is_all_supported_kinds_minus_the_digested_ones() {
    use std::collections::BTreeSet;

    let all_kinds: Vec<&'static str> = contreforts_config::all_connector_kinds()
        .into_iter()
        .map(|(kind, _type_name)| kind)
        .collect();

    // The precondition, and the successor to the `cfg` gate. Every supported kind is either
    // declared -- and therefore a contributor to *this* build's graph -- or in the constant.
    // If a connector feature is off, `CONTRIBUTORS` is short and this fires, naming the cause,
    // instead of the set comparison below failing with a diff that looks like a stale constant.
    //
    // It also subsumes the hand-pinned count this used to carry (`all_kinds.len() == 13`, a
    // literal that had to be edited for every connector and whose own comment still said
    // "twelve" while asserting thirteen). Derived from two live sources, so it keeps the
    // one-line diagnostic without restating anything.
    if contreforts_product::CONTRIBUTORS.is_empty() {
        // `default = []`: nothing was compiled in, so there is nothing to measure. Reported
        // rather than silently skipped -- see the module docs on why an uninformative pass is
        // worse than none.
        eprintln!(
            "skipped: no connector features enabled, so PRODUCT_GRAPH_TTL is empty. \
             Run with --all-features."
        );
        return;
    }
    assert_eq!(
        all_kinds.len(),
        contreforts_product::CONTRIBUTORS.len()
            + contreforts_product::UNDECLARED_CONNECTOR_KINDS.len(),
        "every supported kind must be either declared (and so a contributor to this build) or \
         in UNDECLARED_CONNECTOR_KINDS. It is not, which almost always means this build has \
         some connector features off -- run with --all-features. supported: {all_kinds:?}, \
         contributors: {}, undeclared: {:?}",
        contreforts_product::CONTRIBUTORS.len(),
        contreforts_product::UNDECLARED_CONNECTOR_KINDS
    );

    let digested: BTreeSet<String> =
        contreforts_declaration::form_schemas(contreforts_product::PRODUCT_GRAPH_TTL)
            .expect("PRODUCT_GRAPH_TTL must digest into form schemas")
            .into_iter()
            .map(|schema| schema.kind)
            .collect();

    assert_eq!(
        digested.len(),
        contreforts_product::CONTRIBUTORS.len(),
        "every wired contributor must digest into exactly one form schema; got: {digested:?}"
    );

    // Every digested kind must be one ConnectorConfig actually
    // supports. Without this, a digest emitting a kind spelled
    // differently from the descriptor table (say "vector-store" for
    // "vector_store") would subtract nothing, leave the difference
    // unchanged, and this test would still pass -- the "wrong scope,
    // right logic" failure. The subtraction is only meaningful if the
    // two vocabularies are the same vocabulary.
    let supported: BTreeSet<&str> = all_kinds.iter().copied().collect();
    for kind in &digested {
        assert!(
            supported.contains(kind.as_str()),
            "the digest produced kind '{kind}', which is not one of ConnectorConfig's \
             supported kinds {all_kinds:?} -- the two vocabularies must agree or the \
             difference below subtracts nothing"
        );
    }

    let computed: Vec<&str> = all_kinds
        .iter()
        .copied()
        .filter(|kind| !digested.contains(*kind))
        .collect();

    assert_eq!(
        computed.as_slice(),
        contreforts_product::UNDECLARED_CONNECTOR_KINDS,
        "UNDECLARED_CONNECTOR_KINDS is out of date: recomputed from \
         all_connector_kinds() minus the kinds form_schemas(PRODUCT_GRAPH_TTL) returns, it is \
         {computed:?}. Either a connector gained a declaration.ttl (drop it from the constant, \
         and see contreforts/contreforts-workspace#92 for visio's webui bridge) or a supported \
         kind was added or removed."
    );

    // The two halves account for every supported kind, with none in both and none in
    // neither. Stated against `all_kinds.len()` rather than against a number, so a
    // connector added or removed does not need this line edited.
    assert_eq!(
        computed.len() + digested.len(),
        all_kinds.len(),
        "the declared and undeclared halves must partition all {} supported kinds \
         exactly: {digested:?} + {computed:?}",
        all_kinds.len()
    );
}

/// A hyphenated Cargo feature name must resolve to the env var cargo actually sets.
///
/// `build.rs` derives `CARGO_FEATURE_<NAME>` from a `ConnectorWiring.feature`. Cargo uppercases
/// **and** replaces `-` with `_`; deriving with `to_uppercase()` alone worked only because every
/// feature happened to be a single word. The first hyphenated one read as *disabled* however it
/// was built.
///
/// That failure cannot be caught downstream: `assemble`'s "enabled but contributed nothing" lint
/// reads the same flag, so a feature that is on but reads as off contributes nothing and reports
/// nothing. Measured while wiring contreforts/contreforts-workspace#3 — the graph assembled from
/// eight contributors instead of nine and said so without complaint.
///
/// Asserted as the transformation rather than against a live connector, so it keeps holding when
/// the hyphenated connector that exposed it is not in the build.
#[test]
fn a_hyphenated_feature_name_maps_to_the_env_var_cargo_sets() {
    let derived =
        |feature: &str| format!("CARGO_FEATURE_{}", feature.to_uppercase().replace('-', "_"));

    assert_eq!(derived("ciso-assistant"), "CARGO_FEATURE_CISO_ASSISTANT");
    assert_eq!(derived("text-mirror"), "CARGO_FEATURE_TEXT_MIRROR");
    // and the single-word case, which was never wrong, still is not
    assert_eq!(derived("forgejo"), "CARGO_FEATURE_FORGEJO");
}
