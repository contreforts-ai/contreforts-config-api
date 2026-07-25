use std::sync::Arc;

use crate::service::ConfigService;

/// Shared application state injected into every handler.
///
/// `AppState` is `Clone` (cheap — the one field is an `Arc`) so that axum's
/// `State<AppState>` extractor works without further indirection. It is
/// deliberately thin: this crate owns the *configuration* graph and nothing
/// else, so there are no adapter caches or vector-store registries here. A
/// product that needs those composes them alongside its own state and merges
/// [`crate::build_router`] into its router.
#[derive(Clone)]
pub struct AppState {
    pub service: Arc<ConfigService>,
}

impl AppState {
    pub fn new(service: Arc<ConfigService>) -> Self {
        Self { service }
    }
}
