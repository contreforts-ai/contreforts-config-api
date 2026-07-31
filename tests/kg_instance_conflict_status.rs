//! D8 part 2c, item 2 (contreforts/contreforts-workspace#58, comment 8127, "carried forward
//! rather than fixed"): `ConfigGraphError::KgInstanceLabelConflict`, `KgInstancePrefixConflict`
//! and `KgInstanceDatadirConflict` currently fall through `ApiError::status`'s catch-all to
//! **500**. A uniqueness conflict is a client error; `ApiError` already has a `Conflict` variant
//! answering **409**. This file pins all three to 409.
//!
//! ## Why this file cannot drive a real route, unlike `tests/guard_rejection_status.rs`
//!
//! The task's own instruction is to assert status "through the route, not the error variant
//! alone." Checked concretely, not assumed: `grep -rn "set_kg_instance"
//! crates/contreforts-config-api/src` finds no route and no `ConfigService` method -- KG instance
//! CRUD has never been wired to HTTP in this crate (`src/error.rs`'s own module-doc precedent
//! says the same thing about the D4 pair: "even though no route exercises `set_kg_instance`
//! through that shim today"). There is therefore no route this file can drive to produce these
//! three variants over HTTP.
//!
//! **Flagged for a2, not decided here**: this could mean either (a) wiring an HTTP route for KG
//! instance CRUD belongs in this same sweep, so these three variants become genuinely
//! HTTP-reachable and testable through a route, or (b) status-mapping correctness stands on its
//! own regardless of current reachability (matching the precedent the D4 pair's own module doc
//! already sets: a status arm was asked for before any route reached them). This chain treats (b)
//! as the reading in scope -- the task described this as a status-mapping gap in `ApiError`, not
//! as "add KG instance CRUD to the HTTP API" -- but a2 should treat the choice as open, not
//! foreclosed by this file's approach.
//!
//! What this file does instead: construct the `ApiError` directly and call the exact,
//! production `IntoResponse::into_response()` conversion `axum` invokes for every handler error
//! that reaches it -- the same trait implementation a real route's failure would go through, just
//! without a router in front of it. This is deliberately not "the error variant alone" (i.e. not
//! `assert_eq!(some_hand_rolled_status_fn(&err), StatusCode::CONFLICT)`): it drives the actual
//! `Response` the wire would carry and reads its real `.status()`.
//!
//! ## The premise correction this file also carries (item 1's third bullet)
//!
//! The task frames D5/D6's guard rejections as including "a write into the reserved product
//! graph," alongside the two KB-graph cases `contreforts-config/tests/error_variant_identity.rs`
//! renames. That one does not exist as an `InvalidIri` site (see that file's own doc comment for
//! the full grep). What D6's reserved-graph write guard actually raises is
//! `ConfigStoreError::ReservedGraphWrite` -- a distinct variant since it was created, wrapped as
//! `ConfigGraphError::Store(..)` -- which today has no dedicated `ApiError::status` arm either and
//! so also falls through to the 500 catch-all. It is not reachable through this crate's HTTP
//! surface today (every `ConfigGraph` write targets `CONFIG_GRAPH`, never `PRODUCT_GRAPH`; the raw
//! SPARQL route's own guard, D7, already constructs `ApiError::BadRequest` directly and never
//! routes through this arm at all) -- but neither were the three KG-instance conflicts before this
//! chain, and giving it a 400 arm now is cheap defense-in-depth against the exact "nothing calls it
//! yet" trap `src/error.rs`'s own module doc already names as having burned this phase once
//! (`SparqlSyntax` folded into `Adapter` and silently turned a 400 into a 500 on an unasserted
//! path). Pinned here, alongside the conflict trio, for the same reason and the same way.

use axum::http::StatusCode;
use axum::response::IntoResponse;

use contreforts_config::{ConfigGraphError, ConfigStoreError};
use contreforts_config_api::ApiError;

fn status_of(err: ConfigGraphError) -> StatusCode {
    ApiError::from(err).into_response().status()
}

/// `KgInstanceLabelConflict` must answer 409, not the 500 the current catch-all produces. Run
/// against `develop` before this file existed: fails (`StatusCode::INTERNAL_SERVER_ERROR`),
/// confirming this pins a real gap, not a vacuous truth -- see the task report for the exact
/// observed status.
#[test]
fn kg_instance_label_conflict_is_409_not_500() {
    let err = ConfigGraphError::KgInstanceLabelConflict {
        label: "primary".to_string(),
        existing_prefix: "https://contreforts.ds-labs.org/data/instance/primary/".to_string(),
    };
    assert_eq!(
        status_of(err),
        StatusCode::CONFLICT,
        "a KG instance label conflict is a client error (a uniqueness violation), not a server \
         fault"
    );
}

/// `KgInstancePrefixConflict` must answer 409, not 500.
#[test]
fn kg_instance_prefix_conflict_is_409_not_500() {
    let err = ConfigGraphError::KgInstancePrefixConflict {
        prefix: "https://contreforts.ds-labs.org/data/instance/shared/".to_string(),
        existing_label: "primary".to_string(),
    };
    assert_eq!(
        status_of(err),
        StatusCode::CONFLICT,
        "a KG instance prefix conflict is a client error (a uniqueness violation), not a server \
         fault"
    );
}

/// `KgInstanceDatadirConflict` must answer 409, not 500.
#[test]
fn kg_instance_datadir_conflict_is_409_not_500() {
    let err = ConfigGraphError::KgInstanceDatadirConflict {
        datadir: "/var/lib/contreforts/kg-instances/shared".to_string(),
        existing_label: "primary".to_string(),
    };
    assert_eq!(
        status_of(err),
        StatusCode::CONFLICT,
        "a KG instance datadir conflict is a client error (a uniqueness violation), not a server \
         fault"
    );
}

/// Bonus, defense-in-depth (see this file's top doc comment): `ConfigStoreError::ReservedGraphWrite`,
/// wrapped as `ConfigGraphError::Store(..)`, must answer 400 rather than fall through to 500 --
/// the same "a client tried to write somewhere forbidden" shape as the guard rejections
/// `tests/guard_rejection_status.rs` pins, even though nothing calls this path over HTTP today.
#[test]
fn reserved_graph_write_is_400_not_500_even_though_unreached_today() {
    let err = ConfigGraphError::Store(ConfigStoreError::ReservedGraphWrite {
        graph: contreforts_config::PRODUCT_GRAPH.to_string(),
    });
    assert_eq!(
        status_of(err),
        StatusCode::BAD_REQUEST,
        "a write refused for targeting the reserved product graph is a client error, not a \
         server fault, regardless of whether any route reaches this path today"
    );
}

/// Control: an *unrelated* `ConfigGraphError::Store` case (a genuine server-side storage failure,
/// not a semantic rejection) must keep answering 500 -- proving the 400 arm above is specific to
/// `ReservedGraphWrite`, not a blanket "every `Store` variant is now a client error" change that
/// would misreport a real backend fault as the caller's fault.
#[test]
fn an_unrelated_store_error_still_answers_500() {
    // `NoDataDir` is used as the control because it is `ConfigStoreError`'s one unit variant --
    // every other non-`ReservedGraphWrite` variant wraps a real `oxigraph`/`std::io` error type
    // that is not straightforwardly constructible from a test with no store or query to fail.
    // The property under test (this arm is specific to `ReservedGraphWrite`, not a blanket
    // "every `Store` variant is now a 4xx") does not depend on which other variant is used.
    let err = ConfigGraphError::Store(ConfigStoreError::NoDataDir);
    assert_eq!(
        status_of(err),
        StatusCode::INTERNAL_SERVER_ERROR,
        "an unrelated store error must stay a 500 -- it is not the caller's fault"
    );
}
