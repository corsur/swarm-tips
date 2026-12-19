#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(clippy::all)]
#![deny(clippy::unwrap_used, clippy::expect_used)]

use std::process::ExitCode;
use tracing::error;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .json()
        .init();

    if let Err(err) = mcp_external_egress::run_server_from_env().await {
        error!(error = %err, "mcp-external-egress failed");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
