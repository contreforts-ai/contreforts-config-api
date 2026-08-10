//! RED for contreforts/contreforts-config-api#27 (phase F: expose the product graph over
//! HTTP): this file pins the three concrete gaps found while filing that issue, each
//! confirmed here against the real, on-disk `declaration.ttl` and/or the real, build-time
//! assembled [`contreforts_product::PRODUCT_GRAPH_TTL`] -- zero hand-copied Turtle, matching
//! `tests/end_to_end.rs`'s own precedent.
//!
//! Every test here calls only `contreforts_declaration`'s existing public API
//! (`validate`, `Declaration`, `PropertyShape`) -- no production code changes were made to
//! write these; that is the point. They failed when written because of what that API did (and
//! did not) capture, not because anything was missing to compile.
//!
//! Defect 1 has since been fixed (contreforts-config-api#37) and its test inverted in place --
//! see the banner above it. The remaining defects below still describe real gaps.
//!
//! Gated on every connector feature contreforts-config-api enables in its own `Cargo.toml`
//! (`forgejo`, `stalwart`, `gitlab`, `caldav`, `o365`, `erpnext`, `pennylane`) -- run with
//! `cargo test -p contreforts-product --all-features`, matching contreforts-config-api#27's
//! own gates.

#![cfg(all(
    feature = "forgejo",
    feature = "stalwart",
    feature = "gitlab",
    feature = "caldav",
    feature = "o365",
    feature = "erpnext",
    feature = "pennylane",
    feature = "visio"
))]

// ── Defect 1, FIXED (contreforts-config-api#37) ───────────────────────────────────────────
// `sh:NodeShape` carrying `sh:targetClass` in parse order, documented there as safe only
// because "no real declaration does [have more than one] today". `PRODUCT_GRAPH_TTL`, with
// every connector feature enabled, is the union of all 7 connectors' own declarations, each
// contributing exactly one such node shape -- the first multi-shape graph this function has
// ever seen. contreforts-config-api#27 item 3 warns that calling
// `contreforts_declaration::validate(PRODUCT_GRAPH_TTL)` directly "would silently return a
// Declaration for one connector and Ok, discarding the other six" -- this test proves that is
// exactly what happens today, not a hypothesis.

#[test]
fn validate_on_the_aggregate_product_graph_describes_every_contributor() {
    let declaration = contreforts_declaration::validate(contreforts_product::PRODUCT_GRAPH_TTL)
        .expect(
            "the aggregate product graph is well-formed SHACL -- every connector's own \
             declaration.ttl already validated cleanly in isolation at build time (assemble.rs), \
             and the structural lint only requires 'at least one' sh:NodeShape with \
             sh:targetClass, not 'exactly one' -- so validate() returns Ok here. That Ok is \
             itself half of the bug: it looks like success while silently describing only one \
             of the seven connectors that actually contributed to this graph.",
        );

    // One property path unique to each of the 7 connectors that contributed to
    // PRODUCT_GRAPH_TTL (PropertyShape::path is the property's full sh:path IRI, so these
    // are unambiguous across connectors even where the local name repeats, e.g.
    // "instanceUrl" on forgejo/gitlab/erpnext).
    let distinguishing_fields = [
        (
            "forgejo",
            "https://contreforts.ds-labs.org/ontologies/forgejo#instanceUrl",
        ),
        (
            "stalwart",
            "https://contreforts.ds-labs.org/ontologies/stalwart#listenPort",
        ),
        (
            "gitlab",
            "https://contreforts.ds-labs.org/ontologies/gitlab#instanceUrl",
        ),
        (
            "caldav",
            "https://contreforts.ds-labs.org/ontologies/caldav#calendarHome",
        ),
        (
            "o365",
            "https://contreforts.ds-labs.org/ontologies/o365#userPrincipal",
        ),
        (
            "erpnext",
            "https://contreforts.ds-labs.org/ontologies/erpnext#companyName",
        ),
        (
            "visio",
            "https://contreforts.ds-labs.org/ontologies/visio#kuttBaseUrl",
        ),
        (
            "pennylane",
            "https://contreforts.ds-labs.org/ontologies/pennylane#baseUrl",
        ),
    ];

    let paths: Vec<&str> = declaration
        .properties
        .iter()
        .map(|p| p.path.as_str())
        .collect();

    let present: Vec<&str> = distinguishing_fields
        .iter()
        .filter(|(_, iri)| paths.contains(iri))
        .map(|(kind, _)| *kind)
        .collect();

    // A Declaration that genuinely reflected the whole aggregate graph would carry a
    // distinguishing field from all 7 connectors. `find_connector_shape` (model.rs:292-296)
    // returns only the first sh:NodeShape it finds, so `build_declaration` can only ever
    // populate `properties` from that one connector -- at most one of the 7 names above can
    // appear.
    let present_count = present.len();
    assert_eq!(
        present_count, 8,
        "validate(PRODUCT_GRAPH_TTL).properties should carry a connector-distinguishing \
         field from every one of the 7 connectors that contributed to the aggregate graph; \
         got only {present_count} of 7 ({present:?}). This is model.rs:292-296's \
         find_connector_shape picking one arbitrary sh:NodeShape and model.rs:328-332's \
         build_declaration walking only that one shape's own sh:property children -- the \
         other six connectors' properties are silently absent from this Declaration, which \
         nonetheless reports Ok. Full property path list actually returned: {paths:?}"
    );
}

// ── Defect 2: the property-shape constraint match (model.rs:250-256) only handles ─────────
// `Constraint::Datatype`/`MinCount`/`MaxCount`; `Constraint::In`, `Constraint::Pattern`, and
// `Constraint::MinInclusive`/`MaxInclusive` all fall through the `_ => {}` arm and are
// silently dropped -- `PropertyShape` (model.rs:50-90) has no field to hold any of them at
// all, so they cannot survive into a served response no matter what a route built on top of
// this type does. Each test below validates ONE real connector's own declaration.ttl in
// isolation (not the aggregate, so defect 1 above cannot interfere) and shows the constraint
// value is nowhere in the built PropertyShape's own Debug output.

#[test]
fn stalwart_numeric_bounds_do_not_survive_into_property_shape() {
    // declaration.ttl:199-200: stalwart:listenPort carries
    // `sh:minInclusive 1 ; sh:maxInclusive 65535`.
    let declaration = contreforts_declaration::validate(contreforts_connector_stalwart::DECLARATION_TTL)
        .expect("stalwart's own declaration.ttl validates in isolation (it is already a build-time dependency of this crate)");

    let listen_port = declaration
        .properties
        .iter()
        .find(|p| p.path.ends_with("#listenPort"))
        .expect("stalwart declares listenPort (declaration.ttl:185-204)");

    let debug = format!("{listen_port:?}");
    assert!(
        debug.contains("65535"),
        "stalwart:listenPort declares sh:maxInclusive 65535 (declaration.ttl:200), but \
         PropertyShape (model.rs:50-90) has no field for sh:minInclusive/sh:maxInclusive at \
         all -- the constraint match at model.rs:250-256 drops both under its `_ => {{}}` \
         arm (line 255). Debug of the built PropertyShape (65535 must appear nowhere in it \
         today): {debug}"
    );
}

#[test]
fn caldav_sh_in_enum_does_not_survive_into_property_shape() {
    // declaration.ttl:209: caldav:authMode carries `sh:in ( "basic" "bearer" )`.
    let declaration =
        contreforts_declaration::validate(contreforts_connector_caldav::DECLARATION_TTL)
            .expect("caldav's own declaration.ttl validates in isolation");

    let auth_mode = declaration
        .properties
        .iter()
        .find(|p| p.path.ends_with("#authMode"))
        .expect("caldav declares authMode (declaration.ttl:205-224)");

    let debug = format!("{auth_mode:?}");
    assert!(
        debug.contains("basic") && debug.contains("bearer"),
        "caldav:authMode declares sh:in ( \"basic\" \"bearer\" ) (declaration.ttl:209), but \
         PropertyShape has no field for sh:in at all -- dropped by model.rs:255's `_ => {{}}` \
         arm. A form generator has no way to render the two legal values for this field. \
         Debug of the built PropertyShape: {debug}"
    );
}

#[test]
fn forgejo_sh_pattern_does_not_survive_into_property_shape() {
    // declaration.ttl:226: forgejo:instanceUrl carries sh:pattern "^https?://[^\\s]+$".
    let declaration =
        contreforts_declaration::validate(contreforts_connector_forgejo::DECLARATION_TTL)
            .expect("forgejo's own declaration.ttl validates in isolation");

    let instance_url = declaration
        .properties
        .iter()
        .find(|p| p.path.ends_with("#instanceUrl"))
        .expect("forgejo declares instanceUrl (declaration.ttl:215-234)");

    let debug = format!("{instance_url:?}");
    assert!(
        debug.contains("https?"),
        "forgejo:instanceUrl declares sh:pattern \"^https?://[^\\\\s]+$\" \
         (declaration.ttl:226), but PropertyShape has no field for sh:pattern at all -- \
         dropped by model.rs:255's `_ => {{}}` arm. A generated form would accept any string, \
         with no client-side validation hint at all. Debug of the built PropertyShape: {debug}"
    );
}

// ── Defect 3: `Declaration.properties` (model.rs:115-121) deliberately does not walk ──────
// into `sh:xone` alternatives, "by design" per its own comment. CalDAV and O365 both restate
// every auth-union field flat on their connector's own node shape (for label/description/
// order presentation), but WITHOUT the per-variant `sh:minCount` -- that requiredness is
// declared only inside the alternative NodeShapes (`caldav:BasicAuthShape`,
// `caldav:BearerAuthShape`, `o365:ClientCredentialsShape`, `o365:DelegatedShape`), which are
// reachable only via `sh:xone`, exactly what model.rs:115-121 says it does not walk into. A
// consumer of `Declaration.properties` alone therefore cannot tell "password is required
// whenever authMode=basic" -- every auth-union field looks equally optional.

#[test]
fn caldav_password_is_really_required_under_basic_auth_but_the_flat_model_reports_it_optional() {
    // declaration.ttl:240-259 restates `password` flat on CaldavConnectorShape with no
    // sh:minCount at all (by the file's own comment at :91-103: "requiredness lives only
    // inside the sh:xone alternatives below, per variant"). The real requirement --
    // sh:minCount 1 -- is declared only on caldav:BasicAuthShape's own copy of
    // caldav:password (declaration.ttl:300), a NodeShape reachable only through sh:xone
    // (declaration.ttl:286-289), which Declaration.properties never walks into.
    let declaration =
        contreforts_declaration::validate(contreforts_connector_caldav::DECLARATION_TTL)
            .expect("caldav's own declaration.ttl validates in isolation");

    let password = declaration
        .properties
        .iter()
        .find(|p| p.path.ends_with("#password"))
        .expect("caldav declares password (declaration.ttl:240-259)");

    assert_eq!(
        password.min_count,
        Some(1),
        "caldav:password is required whenever authMode=\"basic\" -- that requirement is \
         declared only inside caldav:BasicAuthShape (declaration.ttl:300: sh:minCount 1), a \
         node shape reachable only via sh:xone (declaration.ttl:286-289). \
         Declaration.properties (model.rs:115-121) deliberately never walks into sh:xone \
         alternatives, so the flat restatement of password (declaration.ttl:240-259, with no \
         sh:minCount at all) is the only copy this model surfaces -- reporting min_count = \
         {:?} instead of the real Some(1). A form generator relying on this flat list alone \
         would render password as optional even under Basic auth, where it is not.",
        password.min_count
    );
}

#[test]
fn o365_client_secret_is_really_required_under_client_credentials_but_the_flat_model_reports_it_optional()
 {
    // Same shape of gap as caldav's password test above, for O365's other real sh:xone
    // union: declaration.ttl:323-338 restates `clientSecret` flat with no sh:minCount; the
    // real requirement (sh:minCount 1) is declared only on
    // o365:ClientCredentialsShape's own copy (declaration.ttl:446), reachable only via
    // sh:xone (declaration.ttl:381-384).
    let declaration =
        contreforts_declaration::validate(contreforts_connector_o365::DECLARATION_TTL)
            .expect("o365's own declaration.ttl validates in isolation");

    let client_secret = declaration
        .properties
        .iter()
        .find(|p| p.path.ends_with("#clientSecret"))
        .expect("o365 declares clientSecret (declaration.ttl:323-338)");

    assert_eq!(
        client_secret.min_count,
        Some(1),
        "o365:clientSecret is required whenever authMode=\"client_credentials\" -- that \
         requirement is declared only inside o365:ClientCredentialsShape \
         (declaration.ttl:446: sh:minCount 1), reachable only via sh:xone \
         (declaration.ttl:381-384). Declaration.properties never walks into sh:xone \
         alternatives, so the flat restatement (declaration.ttl:323-338, no sh:minCount) is \
         the only copy surfaced -- reporting min_count = {:?} instead of the real Some(1).",
        client_secret.min_count
    );
}
