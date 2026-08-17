use std::sync::Arc;

use crate::auth::AuthVerifier;
use crate::service::ConfigService;

/// Shared application state injected into every handler.
///
/// `AppState` is `Clone` (cheap — both fields are `Arc`s) so that axum's
/// `State<AppState>` extractor works without further indirection. It is
/// deliberately thin: this crate owns the *configuration* graph and nothing
/// else, so there are no adapter caches or vector-store registries here. A
/// product that needs those composes them alongside its own state and merges
/// [`crate::build_router`] into its router.
///
/// contreforts-config-api#61: `auth` is what turns "no user, no role, no permission" (the
/// issue's own description of this struct before this field existed) into an actual identity
/// primitive `crate::auth::auth_gate` and, eventually, individual handlers can reach. It does
/// *not* carry the current request's caller -- that would mean one shared, `Clone`d value
/// racing across every concurrent request. The per-request identity is instead the
/// [`crate::auth::AuthUser`] `auth_gate` inserts into that request's own extensions once a token
/// verifies; `auth` here is only the verifier every request's token is checked against.
#[derive(Clone)]
pub struct AppState {
    pub service: Arc<ConfigService>,
    pub auth: Arc<AuthVerifier>,
}

impl AppState {
    pub fn new(service: Arc<ConfigService>, auth: Arc<AuthVerifier>) -> Self {
        Self { service, auth }
    }
}
