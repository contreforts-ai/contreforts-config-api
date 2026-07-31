//! Builds the server's one [`ConnectorValidator`], once, from the compiled-in product graph
//! (contreforts-config-api#13).
//!
//! Everything C6 (contreforts-kg#19) and the predicate migration that made it non-vacuous
//! (contreforts-kg#21) built runs in tests and nowhere else until something at the composition
//! root actually calls [`ConnectorValidator::new`] and threads the result through the one
//! write choke point (`worker.rs:152`). This module is that step: [`build_connector_validator`]
//! is meant to be called once, at process startup (see `server::run`), and the result held for
//! the process's lifetime and handed to [`crate::worker::spawn_writer`] -- never rebuilt per
//! write. contreforts-workspace#21 measured ~16µs per validation with shapes cached, a full
//! reparse if not; rebuilding per write would throw that saving away.

use contreforts_declaration::ConnectorValidator;

/// Build the connector-write validator from `contreforts-product`'s compiled-in product graph.
///
/// This crate depends on `contreforts-product` with `features = ["forgejo"]` (see
/// `Cargo.toml`'s dependency comment) rather than that crate's own `default = []`: `forgejo` is
/// the only connector feature that publishes a declaration today
/// (contreforts-connector-forgejo#9), so it is the only one that can contribute a validated
/// shape. Building without it would compile fine and leave `PRODUCT_GRAPH_TTL` empty --
/// [`build_connector_validator_from`]'s zero-kinds check below is the backstop for that, not
/// the primary defence; the primary defence is the `Cargo.toml` line itself.
pub fn build_connector_validator() -> anyhow::Result<ConnectorValidator> {
    build_connector_validator_from(contreforts_product::PRODUCT_GRAPH_TTL)
}

/// The testable half of [`build_connector_validator`]: takes the shapes Turtle as a parameter
/// so a test can hand it a deliberately empty graph without needing `contreforts-product` built
/// with no features (not something this crate's own Cargo.toml permits any more).
///
/// A validator that ends up covering zero connector kinds -- despite validation being nominally
/// wired in -- is refused as a **hard startup failure**, not a log line nobody reads
/// (`ConnectorValidator::new` already emits an `info!`-level per-kind report; that is not
/// enough here). A server that started anyway would look wired while validating exactly as much
/// as it did before this issue -- nothing -- which is precisely the "absence presenting as
/// success" failure mode contreforts-config-api#13 names as the ninth/tenth instance of in this
/// epic and the easiest one yet to ship green. In practice this should never trigger, because
/// `forgejo` is a hard (non-optional) feature of the dependency, not an opt-in a build could
/// forget -- but if `contreforts-product` were ever built here with `default-features = false`
/// and no features (a `Cargo.toml` edit gone wrong), this turns that into a startup failure
/// instead of a silently inert validator.
fn build_connector_validator_from(shapes_ttl: &str) -> anyhow::Result<ConnectorValidator> {
    let all_kinds = contreforts_config::all_connector_kinds();
    let validator = ConnectorValidator::new(shapes_ttl, &all_kinds)
        .map_err(|e| anyhow::anyhow!("product graph shapes graph is invalid: {e}"))?;

    if validator.unvalidated_kinds().len() == all_kinds.len() {
        let kind_names: Vec<&str> = all_kinds.iter().map(|(kind, _)| *kind).collect();
        tracing::error!(
            kinds = ?kind_names,
            "connector write validation is nominally wired in but the product graph declares \
             zero connector kinds -- every write would pass unvalidated. Refusing to start; \
             this usually means contreforts-product was built without its `forgejo` feature \
             (or any connector feature) enabled."
        );
        anyhow::bail!(
            "connector write validation covers zero of {} connector kind(s) -- refusing to \
             start with validation silently inert (contreforts-config-api#13)",
            all_kinds.len(),
        );
    }

    Ok(validator)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real, compiled-in product graph: with the `forgejo` feature always enabled (see
    /// `Cargo.toml`), this must build and must not hit the zero-kinds case -- proof, through the
    /// real validator rather than a synthetic one, that the feature choice above actually
    /// contributes a declared shape.
    #[test]
    fn real_product_graph_builds_and_declares_at_least_one_kind() {
        let validator = build_connector_validator().expect("real product graph validates");
        let all_kinds = contreforts_config::all_connector_kinds();
        assert!(
            validator.unvalidated_kinds().len() < all_kinds.len(),
            "expected at least one declared connector kind (forgejo); got all {} undeclared",
            all_kinds.len()
        );
    }

    /// The failure mode this issue exists to close: an empty shapes graph (equivalent to
    /// `contreforts-product` built with no connector features) must refuse to start, not log
    /// quietly and run with validation inert.
    #[test]
    fn empty_product_graph_is_a_hard_startup_failure() {
        // Not `.expect_err(...)`: `ConnectorValidator` (the `Ok` side) has no `Debug` impl
        // (it holds an `AtomicUsize`-backed write counter that is deliberately not
        // introspectable that way), so a plain match is used instead.
        match build_connector_validator_from("") {
            Ok(_) => panic!("empty shapes graph must be a hard failure, not Ok"),
            Err(e) => assert!(
                e.to_string().contains("zero"),
                "error should name the zero-kinds case, got: {e}"
            ),
        }
    }
}
