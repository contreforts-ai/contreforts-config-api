use anyhow::Result;
use tracing_subscriber::EnvFilter;

use contreforts_config_api::server::{ApiServerConfig, run};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,contreforts_config_api=debug")),
        )
        .init();

    run(ApiServerConfig::from_env()?).await
}
