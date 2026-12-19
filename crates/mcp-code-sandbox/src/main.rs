//! Standalone Cloud Run binary for `mcp-code-sandbox` (Zero-IAM, zero secrets).

use std::net::SocketAddr;

use anyhow::Context;
use mcp_code_sandbox::engine::SandboxEngine;
use mcp_code_sandbox::server::{build_router, AppState, DEFAULT_MAX_CONCURRENT_RUNS};
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .json()
        .init();

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8080);

    let max_concurrent_runs: usize = std::env::var("SANDBOX_MAX_CONCURRENT_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_MAX_CONCURRENT_RUNS);

    let engine = SandboxEngine::new().context("failed to initialize SandboxEngine")?;
    let ceilings = mcp_code_sandbox::protocol::SandboxRunLimits::from_env();
    let state = AppState::with_ceilings(engine, max_concurrent_runs, ceilings);
    let app = build_router(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind {addr}"))?;

    info!(
        %addr,
        max_concurrent_runs,
        engine = mcp_code_sandbox::protocol::SANDBOX_ENGINE_ID,
        "mcp-code-sandbox listening"
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("axum server exited with error")?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
