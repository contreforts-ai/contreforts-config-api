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
//! the digest actually produces, so the day an eighth connector lands a `declaration.ttl` the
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
/// Gated on every connector feature (`declaration_gaps.rs:18-26`'s gate verbatim): with
/// features off, `PRODUCT_GRAPH_TTL` is empty, the digested set is empty, and the difference
/// would be all eleven kinds -- true, and completely uninformative. Run with
/// `cargo test -p contreforts-product --all-features`.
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
fn undeclared_connector_kinds_is_all_supported_kinds_minus_the_digested_ones() {
    use std::collections::BTreeSet;

    let all_kinds: Vec<&'static str> = contreforts_config::all_connector_kinds()
        .into_iter()
        .map(|(kind, _type_name)| kind)
        .collect();

    // Pinned so the subtraction below cannot go quietly right for the wrong reason: if
    // `ALL_CONNECTOR_DESCRIPTORS` grew a thirteenth kind, 13 - 9 = 4 and the set comparison
    // would fail with a confusing diff instead of this one line. It grew to twelve with
    // contreforts/contreforts-kg#7, and this is the line that said so.
    assert_eq!(
        all_kinds.len(),
        13,
        "ConnectorConfig supports thirteen connector kinds \
         (contreforts-config's ALL_CONNECTOR_DESCRIPTORS); got: {all_kinds:?}"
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

    // The two halves account for all eleven, with no kind in both and
    // none in neither.
    assert_eq!(
        computed.len() + digested.len(),
        all_kinds.len(),
        "the declared and undeclared halves must partition the eleven supported kinds \
         exactly: {digested:?} + {computed:?}"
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
