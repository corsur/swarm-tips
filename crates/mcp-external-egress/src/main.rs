#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(clippy::all)]
#![deny(clippy::unwrap_used, clippy::expect_used)]

use mcp_external_egress::{
    build_router, EgressAuthConfig, EgressState, ProviderRegistry, SecretStore,
};
use std::net::SocketAddr;
use std::process::ExitCode;
use tracing::{error, info};

fn resolve_bind_addr() -> Result<SocketAddr, String> {
    if let Ok(explicit) = std::env::var("EGRESS_BIND_ADDR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return trimmed
                .parse::<SocketAddr>()
                .map_err(|e| format!("invalid EGRESS_BIND_ADDR {trimmed:?}: {e}"));
        }
    }
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .unwrap_or(8088);
    Ok(SocketAddr::from(([0, 0, 0, 0], port)))
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .json()
        .init();

    let auth = EgressAuthConfig::from_env();
    if matches!(auth, EgressAuthConfig::FailClosed) {
        error!(
            "refusing to start: EGRESS_INTERNAL_TOKEN must be configured when EGRESS_REQUIRE_AUTH=true or K_SERVICE is set"
        );
        return ExitCode::FAILURE;
    }

    let registry = match ProviderRegistry::default_registry() {
        Ok(reg) => reg,
        Err(err) => {
            error!(error = %err, "failed to validate default external provider registry");
            return ExitCode::FAILURE;
        }
    };

    let bind_addr = match resolve_bind_addr() {
        Ok(addr) => addr,
        Err(err) => {
            error!(error = %err, "failed to resolve bind address");
            return ExitCode::FAILURE;
        }
    };

    let providers = registry.provider_ids();
    let state = EgressState::new(registry, SecretStore::from_process_env(), auth);
    let app = build_router(state);

    let listener = match tokio::net::TcpListener::bind(bind_addr).await {
        Ok(l) => l,
        Err(err) => {
            error!(%bind_addr, error = %err, "failed to bind TCP listener");
            return ExitCode::FAILURE;
        }
    };

    info!(
        %bind_addr,
        provider_count = providers.len(),
        ?providers,
        "mcp-external-egress listening"
    );

    if let Err(err) = axum::serve(listener, app).await {
        error!(error = %err, "egress server exited with error");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
