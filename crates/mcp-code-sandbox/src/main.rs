//! Standalone Cloud Run binary for `mcp-code-sandbox` (Zero-IAM, zero secrets).

use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .json()
        .init();

    mcp_code_sandbox::server::run_server_from_env().await
}
