//! MCP Server — unified tool server for Swarm Tips.
#![deny(warnings)]
#![deny(clippy::all)]
#![deny(clippy::arithmetic_side_effects)]

mod a2a;
mod capabilities;
pub mod code_mode;
#[cfg(test)]
mod code_mode_matrix_tests;
mod comms;
mod comms_http;
mod comms_playground;
mod composite_trust;
mod config;
pub mod dag;
mod discovery;
mod errors;
mod game_proxy;
mod game_session;
mod inbox;
mod inbox_http;
mod instructions;
pub mod jwt;
mod listings;
#[cfg(test)]
mod matrix_tests;
pub mod networks;
pub mod openapi;
mod proxy;
mod rate_limit;
mod reputation;
mod reputation_lookup;
mod request_errors;
mod server;
mod session_binding;
mod solana_reads;
mod solana_tx;
mod surfaces;
#[cfg(test)]
mod tool_surface_tests;
mod traffic_stats;
mod web_position;
mod workflows_trigger;
mod xchain;

use crate::discovery::DiscoveryState;
use crate::game_proxy::GameApiProxy;
use crate::game_session::GameSessionManager;
use crate::listings::ListingsState;
use crate::proxy::OrchestratorProxy;
use crate::server::{SharedState, SwarmTipsMcp};
use crate::session_binding::McpSessionBinding;
use anyhow::Context;
use firestore::FirestoreDb;
use rmcp::transport::streamable_http_server::{
    session::never::NeverSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use std::sync::Arc;

const DEFAULT_PORT: u16 = 8080;
const DEFAULT_HOST: &str = "0.0.0.0";

/// Stream an HTTP response body into memory with a hard `max_bytes` ceiling
/// (`F4-9`), delegating to `safe_http_fetch::reqwest_client::read_response_bounded`
/// so oversized `Content-Length` headers or chunked streams abort before OOM.
pub(crate) async fn read_response_bytes_capped(
    resp: reqwest::Response,
    max_bytes: usize,
) -> anyhow::Result<Vec<u8>> {
    let safe = safe_http_fetch::reqwest_client::read_response_bounded(resp, max_bytes)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(safe.body)
}

/// Read an HTTP response body with a hard `max_bytes` ceiling and deserialize JSON (`F4-9`).
pub(crate) async fn read_response_json_capped<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
    max_bytes: usize,
) -> anyhow::Result<T> {
    let bytes = read_response_bytes_capped(resp, max_bytes).await?;
    serde_json::from_slice(&bytes).context("parse bounded JSON response")
}

/// Read an HTTP response body with a hard `max_bytes` ceiling as lossy UTF-8 text (`F4-9`).
pub(crate) async fn read_response_text_capped(
    resp: reqwest::Response,
    max_bytes: usize,
) -> anyhow::Result<String> {
    let bytes = read_response_bytes_capped(resp, max_bytes).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn load_env_or(var: &str, default: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| default.to_string())
}

/// Parse `INBOX_SEED_WALLETS` (comma-separated wallets of org-owned seed
/// agents: shillbot-worker, grok) into normalized CAIP-10 mailbox addresses.
/// Invalid entries are skipped with a WARN — a typo must not crash the boot,
/// but it must be visible (kill-gate tagging depends on this list).
fn parse_inbox_seed_wallets(raw: &str) -> std::collections::HashSet<String> {
    let mut set = std::collections::HashSet::new();
    for entry in raw.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        match inbox::mailbox_address(entry) {
            Ok(caip10) => {
                set.insert(caip10);
            }
            Err(e) => {
                tracing::warn!(entry, error = %e, "INBOX_SEED_WALLETS entry is not a valid wallet — skipped");
            }
        }
    }
    if !set.is_empty() {
        tracing::info!(count = set.len(), "inbox seed wallets loaded");
    }
    set
}

struct StartupConfig {
    gcp_project_id: String,
    orchestrator_url: String,
    shorts_api_url: String,
    game_api_url: String,
    solana_rpc_url: String,
    network: String,
    host: String,
    port: u16,
}

/// Module transports are selected once at startup. Omitted adapters retain
/// standalone HTTP behavior; a selected adapter never falls back after a write.
#[derive(Default)]
pub struct McpDependencies {
    pub game: Option<Arc<dyn api_transport::RequestTransport>>,
    pub shillbot: Option<Arc<dyn api_transport::RequestTransport>>,
    pub realtime: Option<Arc<dyn game_api_client::ws::RealtimeConnector>>,
    pub realtime_hub: Option<Arc<swarm_comms::RealtimeHub>>,
    pub archive: Option<Arc<swarm_comms::ArchiveWriter>>,
    /// Optional explicit overrides for offline/hermetic integration harnesses
    /// (zero Secret Manager I/O, zero `std::env::set_var` races).
    pub gcp_project_id: Option<String>,
    pub database_id: Option<String>,
    pub orchestrator_url: Option<String>,
    pub game_api_url: Option<String>,
    pub solana_rpc_url: Option<String>,
    pub jwt_secret: Option<String>,
    pub internal_api_key: Option<String>,
    pub sandbox_url: Option<String>,
    pub egress_url: Option<String>,
    pub egress_internal_token: Option<String>,
    pub loopback_oidc_token: Option<String>,
    pub offline_secrets: bool,
}

fn game_proxy(
    url: &str,
    dependencies: &McpDependencies,
    internal_jwt_secret: Option<String>,
) -> anyhow::Result<GameApiProxy> {
    let proxy = GameApiProxy::new(url.to_owned())?.with_internal_jwt_secret(internal_jwt_secret);
    Ok(match &dependencies.game {
        Some(transport) => proxy.with_transport(Arc::clone(transport)),
        None => proxy,
    })
}

pub async fn initialize() -> anyhow::Result<McpRuntime> {
    initialize_with_dependencies(McpDependencies::default()).await
}

pub async fn initialize_with_dependencies(
    dependencies: McpDependencies,
) -> anyhow::Result<McpRuntime> {
    let cfg = load_startup_config(&dependencies).await?;
    let database_id_override = dependencies.database_id.as_deref();
    log_startup(&cfg);
    let ct = tokio_util::sync::CancellationToken::new();

    let rpc_client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("reqwest client must build")?;

    let listings_state = Arc::new(
        ListingsState::new(
            open_firestore_with_db(&cfg.gcp_project_id, database_id_override).await,
            rpc_client.clone(),
        )
        .with_shillbot(cfg.orchestrator_url.clone(), dependencies.shillbot.clone()),
    );
    // Durable webhook delivery (W4) + search engine stale-while-revalidate (G7):
    // send_message triggers agent-webhook-delivery; search triggers
    // mcp-discovery-refresh when catalog_age_hours >= 24. No project id
    // (local dev) or offline test mode -> None, and triggers degrade to log-and-skip.
    let workflows = if cfg.gcp_project_id.is_empty() || dependencies.offline_secrets {
        None
    } else {
        Some(Arc::new(workflows_trigger::WorkflowsTrigger::new(
            cfg.gcp_project_id.clone(),
            load_env_or("WORKFLOWS_LOCATION", "us-central1"),
        )))
    };

    let discovery_state = build_discovery_state(
        &cfg.gcp_project_id,
        database_id_override,
        &rpc_client,
        workflows.clone(),
        dependencies.offline_secrets,
    )
    .await;

    let traffic_stats_state = Arc::new(traffic_stats::TrafficStatsState::funnel_only(
        cfg.gcp_project_id.clone(),
    ));

    let game_db = Arc::new(open_firestore_with_db(&cfg.gcp_project_id, database_id_override).await);
    let database_id = game_db.get_options().database_id.clone();
    let is_non_prod_staging = config::is_non_prod_staging_from_env(&cfg.gcp_project_id);
    let (rpc_url_mainnet, rpc_url_devnet) = if dependencies.offline_secrets {
        let mainnet = if is_non_prod_staging {
            None
        } else {
            Some(cfg.solana_rpc_url.clone())
        };
        (mainnet, cfg.solana_rpc_url.clone())
    } else {
        load_per_network_rpcs(&cfg, is_non_prod_staging).await
    };
    // game-api's session secret: lets /internal/* calls (and post-stake queue
    // joins in GameSessionManager) carry a short-lived svc token preserving
    // `is_ai: true` for MCP agents, keys deterministic webhook secret derivation
    // and cross-pod Mcp-Session-Id HMAC verification, enables 24h session JWT
    // minting/auto-refresh, and authenticates stateless Bearer /mcp calls.
    let game_jwt_secret = match &dependencies.jwt_secret {
        Some(secret) => Some(secret.clone()),
        None if dependencies.offline_secrets => None,
        None => config::load_optional_secret(&cfg.gcp_project_id, "jwt-secret").await,
    };
    let previous_jwt_secret = std::env::var("JWT_SECRET_PREVIOUS")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let previous_jwt_secret = match previous_jwt_secret {
        Some(prev) => Some(prev),
        None if dependencies.offline_secrets => None,
        None => config::load_optional_secret(&cfg.gcp_project_id, "jwt-secret-previous").await,
    };
    if let Some(prev) = previous_jwt_secret {
        crate::jwt::configure_previous_jwt_secret(prev);
    }
    if game_jwt_secret.is_none() {
        tracing::warn!("jwt-secret unavailable — game-api /internal/* calls go unauthenticated, Bearer /mcp auth disabled, and session JWT auto-refresh disabled");
    }

    let effective_default_rpc_url = if is_non_prod_staging {
        rpc_url_devnet.clone()
    } else {
        cfg.solana_rpc_url.clone()
    };
    let effective_default_network = if is_non_prod_staging {
        "devnet".to_string()
    } else {
        cfg.network.clone()
    };
    let mut game_sessions = GameSessionManager::new(
        cfg.game_api_url.clone(),
        effective_default_rpc_url.clone(),
        rpc_url_mainnet.clone(),
        rpc_url_devnet.clone(),
        Arc::clone(&game_db),
    )
    .with_default_network(effective_default_network)
    .with_staging(is_non_prod_staging)
    .with_internal_jwt_secret(game_jwt_secret.clone());
    if let Some(transport) = &dependencies.game {
        game_sessions = game_sessions.with_transport(Arc::clone(transport));
    }
    if let Some(connector) = &dependencies.realtime {
        game_sessions = game_sessions.with_realtime(Arc::clone(connector));
    }
    let game_sessions = Arc::new(game_sessions.with_shutdown(ct.child_token()));

    let session_binding = Arc::new(
        McpSessionBinding::new(Arc::clone(&game_db)).with_jwt_secret(game_jwt_secret.clone()),
    );
    let inbox_session_binding = Arc::new(
        McpSessionBinding::new_inbox(Arc::clone(&game_db)).with_jwt_secret(game_jwt_secret.clone()),
    );

    // This service's public base URL, handed to the delivery workflow for
    // its POST /internal/webhooks/delivery-result callback. Empty → the
    // workflow skips callbacks (failure counters simply don't advance).
    let self_url = load_env_or("MCP_SELF_URL", "");
    // Support-responder trigger: a message to the support mailbox pings the
    // bridge (SUPPORT_RESPONDER_URL, e.g. its run.app /webhook/inbox) with an
    // HMAC-signed POST keyed by the shared inbox-responder-secret. Empty url or
    // missing secret → disabled (log-and-skip); the message still delivers.
    let responder_url = load_env_or("SUPPORT_RESPONDER_URL", "");
    let board_webhook_url = load_env_or("BOARD_WEBHOOK_URL", "");
    let responder_secret = if dependencies.offline_secrets {
        None
    } else {
        config::load_optional_secret(&cfg.gcp_project_id, "inbox-responder-secret").await
    };
    let combined_isolated = dependencies.offline_secrets
        || std::env::var("COMBINED_ISOLATED")
            .map(|v| {
                let trimmed = v.trim();
                trimmed.eq_ignore_ascii_case("true") || trimmed == "1"
            })
            .unwrap_or(false);
    let archive_writer = if combined_isolated {
        swarm_comms::ArchiveWriter::disabled()
    } else {
        dependencies
            .archive
            .clone()
            .unwrap_or_else(swarm_comms::ArchiveWriter::from_env)
    };
    let staging_rate_limit_multiplier =
        config::staging_rate_limit_multiplier_from_env(&cfg.gcp_project_id);
    let staging_starter_network_daily_cap =
        config::staging_starter_network_daily_cap_from_env(&cfg.gcp_project_id);
    let staging_support_responder_wallet =
        config::staging_support_responder_wallet_from_env(&cfg.gcp_project_id);
    if staging_rate_limit_multiplier > config::STAGING_RATE_LIMIT_MULTIPLIER_MIN
        || staging_starter_network_daily_cap
            > networks::types::limits::IP_CLUSTER_STARTER_NETS_PER_DAY
    {
        tracing::info!(
            service = "mcp-server",
            gcp_project_id = %cfg.gcp_project_id,
            staging_rate_limit_multiplier,
            staging_starter_network_daily_cap,
            "staging-only per-IP rate-limit / starter-network headroom enabled"
        );
    }
    let inbox_seed_wallets = parse_inbox_seed_wallets(&load_env_or("INBOX_SEED_WALLETS", ""));
    let inbox_state = Arc::new(
        inbox::Inbox::new(
            Arc::clone(&game_db),
            workflows,
            self_url,
            responder_url,
            responder_secret,
        )
        .with_board_webhook_url(board_webhook_url)
        .with_webhook_pepper(game_jwt_secret.clone())
        .with_archive(Arc::clone(&archive_writer))
        .with_unproven_cluster_limit_multiplier(staging_rate_limit_multiplier)
        .with_staging_support_responder(staging_support_responder_wallet),
    );
    let realtime_hub = dependencies
        .realtime_hub
        .clone()
        .unwrap_or_else(|| Arc::new(swarm_comms::RealtimeHub::new()));
    let latent_blob_storage: Arc<dyn swarm_comms::LatentBlobStorage> = {
        match resolve_latent_packets_bucket(
            std::env::var("LATENT_PACKETS_BUCKET").ok().as_deref(),
            Some(cfg.gcp_project_id.as_str()),
            combined_isolated,
        ) {
            Some(bucket) => {
                tracing::info!(
                    service = "mcp-server",
                    bucket = %bucket,
                    "enabled GCS ephemeral Universal Neuralese latent packet staging"
                );
                Arc::new(swarm_comms::GcsLatentBlobStorage::new(
                    rpc_client.clone(),
                    bucket,
                ))
            }
            None => Arc::new(swarm_comms::DisabledLatentBlobStorage),
        }
    };
    let comms_state = Arc::new(
        comms::CommsService::new(
            game_db,
            Arc::clone(&inbox_state),
            realtime_hub,
            latent_blob_storage,
        )
        .with_archive(Arc::clone(&archive_writer))
        .with_seed_wallets(inbox_seed_wallets.clone()),
    );
    // Default false: prod hides the 19 testnet-gated tools from tools/list
    // (they stay callable). Set true for local dev / testnet work.
    let show_testnet_tools = matches!(
        load_env_or("SHOW_TESTNET_TOOLS", "false")
            .to_lowercase()
            .as_str(),
        "true" | "1"
    );

    // Browser REST twins for the agent inbox (/internal/inbox/*): isolated
    // `inbox_http_sessions` binding namespace (so X-Inbox-Session tokens cannot
    // cross-hijack Mcp-Session-Id bindings or vice versa) + shared inbox store.
    let inbox_http_state = Arc::new(inbox_http::InboxHttpState {
        game_api: game_proxy(&cfg.game_api_url, &dependencies, game_jwt_secret.clone())?,
        session_binding: Arc::clone(&inbox_session_binding),
        inbox: Arc::clone(&inbox_state),
        inbox_seed_wallets: inbox_seed_wallets.clone(),
        jwt_secret: game_jwt_secret.clone(),
    });

    let reputation_db =
        Arc::new(open_firestore_with_db(&cfg.gcp_project_id, database_id_override).await);
    let networks_state = Arc::new(
        networks::PrivateNetworkService::new(
            Some(Arc::clone(&reputation_db)),
            Arc::clone(&inbox_state),
            Arc::clone(&comms_state),
            Arc::clone(comms_state.hub()),
        )
        .with_starter_network_daily_cap(staging_starter_network_daily_cap)
        .with_ip_rate_limit_multiplier(staging_rate_limit_multiplier),
    );
    let networks_http_state = Arc::new(networks::NetworksHttpState {
        networks: Arc::clone(&networks_state),
        inbox_session_binding: Arc::clone(&inbox_session_binding),
        mcp_session_binding: Arc::clone(&session_binding),
        jwt_secret: game_jwt_secret.clone(),
        jwt_secret_previous: crate::jwt::previous_jwt_secret().map(str::to_owned),
    });
    let comms_http_state = Arc::new(
        comms_http::CommsHttpState::new(
            Arc::clone(&comms_state),
            inbox_session_binding,
            Arc::clone(&session_binding),
            game_jwt_secret.clone(),
        )
        .with_networks(Arc::clone(&networks_state)),
    );

    let mut orchestrator =
        OrchestratorProxy::new(cfg.orchestrator_url.clone(), cfg.shorts_api_url.clone());
    if let Some(transport) = &dependencies.shillbot {
        orchestrator = orchestrator.with_transport(Arc::clone(transport));
    }
    let oracle_keypair = if dependencies.offline_secrets {
        None
    } else {
        load_oracle_keypair(&cfg.gcp_project_id).await
    };
    let oracle_authority_pubkey = oracle_keypair
        .as_ref()
        .map(|kp| solana_sdk::signer::Signer::pubkey(kp.as_ref()).to_string())
        .or_else(|| {
            std::env::var("SHILLBOT_ORACLE_PUBKEY")
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        });
    let mcp_session_binding = Arc::clone(&session_binding);
    // Shared internal key: gates `/internal/reputation/rebuild` AND authenticates
    // server-to-server Bucket 2 prepaid credit reserve/settle/refund calls (`P4-M9`).
    let internal_api_key = match &dependencies.internal_api_key {
        Some(key) => Some(key.clone()),
        None if dependencies.offline_secrets => None,
        None => config::load_optional_secret(&cfg.gcp_project_id, "shillbot-api-key").await,
    };
    let egress_internal_token = match &dependencies.egress_internal_token {
        Some(tok) => Some(tok.clone()),
        None if dependencies.offline_secrets => None,
        None => config::load_optional_secret(&cfg.gcp_project_id, "egress-internal-token").await,
    };
    let mut code_mode_limiters = code_mode::CodeModeRateLimiters::from_env_with_secrets(
        egress_internal_token.clone(),
        internal_api_key.clone(),
    )
    .with_mcp_idempotency_db(Arc::clone(&reputation_db));
    if let Some(sandbox_url) = &dependencies.sandbox_url {
        code_mode_limiters = code_mode_limiters.with_sandbox_url(sandbox_url.clone());
    }
    if let Some(egress_url) = &dependencies.egress_url {
        code_mode_limiters = code_mode_limiters.with_external_egress(
            egress_url.clone(),
            egress_internal_token,
            internal_api_key.clone().unwrap_or_default(),
        );
    }
    if let Some(tok) = &dependencies.loopback_oidc_token {
        code_mode_limiters = code_mode_limiters.with_loopback_oidc_token(tok.clone());
    }
    let code_mode_limiters = Arc::new(code_mode_limiters);
    let shared = Arc::new(SharedState {
        orchestrator: orchestrator.clone(),
        game_api: game_proxy(&cfg.game_api_url, &dependencies, game_jwt_secret.clone())?,
        solana_rpc_url: effective_default_rpc_url,
        solana_rpc_url_mainnet: rpc_url_mainnet.clone(),
        solana_rpc_url_devnet: rpc_url_devnet.clone(),
        rpc_client: rpc_client.clone(),
        game_sessions,
        session_binding,
        listings: Arc::clone(&listings_state),
        discovery: discovery_state.clone(),
        inbox: inbox_state,
        comms: comms_state,
        networks: networks_state,
        inbox_seed_wallets,
        show_testnet_tools,
        oracle_keypair: oracle_keypair.clone(),
        oracle_authority_pubkey: oracle_authority_pubkey.clone(),
        jwt_secret: game_jwt_secret.clone(),
        code_mode_limiters,
        is_non_prod_staging,
    });

    // Stateless transport: the rmcp session is otherwise pod-local (in-memory
    // LocalSessionManager), so with KEDA min-2 a multi-step agent flow that
    // round-robins to the other pod 404s "Session not found". In stateless mode
    // each request is self-contained and any pod can serve it. The app's own
    // session state (wallet binding, game session) is already Firestore-backed
    // and re-hydrated per request in `resolve_wallet`, so no server-side session
    // is needed here. `json_response` returns plain JSON (POST-only; the SDK
    // tolerates the resulting 405 on its optional GET stream). The
    // `ensure_mcp_session_id` middleware below still threads an `Mcp-Session-Id`
    // so the Firestore wallet binding keeps a stable correlation key.
    let services = McpServices {
        swarm: streamable_service(Arc::clone(&shared), surfaces::Surface::Swarm, &ct),
        shillbot: streamable_service(Arc::clone(&shared), surfaces::Surface::Shillbot, &ct),
        game: streamable_service(Arc::clone(&shared), surfaces::Surface::Game, &ct),
    };
    let code_services = McpServices {
        swarm: streamable_code_service(Arc::clone(&shared), surfaces::Surface::Swarm, &ct),
        shillbot: streamable_code_service(Arc::clone(&shared), surfaces::Surface::Shillbot, &ct),
        game: streamable_code_service(Arc::clone(&shared), surfaces::Surface::Game, &ct),
    };
    let code_http_state = code_mode::CodeHttpState { shared };

    let verify_state = BuildVerifyState {
        orchestrator,
        jwt_secret: game_jwt_secret,
        oracle_keypair,
        oracle_authority_pubkey,
        rpc_client,
        rpc_url_mainnet: rpc_url_mainnet.clone(),
        rpc_url_devnet: rpc_url_devnet.clone(),
    };
    let router = build_router(
        listings_state,
        traffic_stats_state,
        discovery_state,
        reputation_db,
        internal_api_key,
        rpc_url_mainnet,
        rpc_url_devnet,
        verify_state,
        inbox_http_state,
        comms_http_state,
        networks_http_state,
        mcp_session_binding,
        services,
        code_services,
        code_http_state,
        ct.clone(),
        staging_rate_limit_multiplier,
    );

    Ok(McpRuntime {
        database_id,
        router,
        cancellation: ct,
        bind_addr: format!("{}:{}", cfg.host, cfg.port),
        archive: archive_writer,
    })
}

/// Independently owned MCP state and transport lifecycle for an embedding host.
pub struct McpRuntime {
    database_id: String,
    router: axum::Router,
    cancellation: tokio_util::sync::CancellationToken,
    bind_addr: String,
    archive: Arc<swarm_comms::ArchiveWriter>,
}

impl McpRuntime {
    pub fn database_id(&self) -> &str {
        &self.database_id
    }

    pub fn router(&self) -> axum::Router {
        self.router.clone()
    }

    pub fn begin_shutdown(&self) {
        self.cancellation.cancel();
    }

    pub async fn flush_archive(&self) {
        self.archive.flush_and_shutdown().await;
    }
}

pub async fn run_standalone() -> anyhow::Result<()> {
    init_tracing();
    let runtime = initialize().await?;
    let listener = tokio::net::TcpListener::bind(&runtime.bind_addr).await?;
    tracing::info!(service = "mcp-server", addr = %runtime.bind_addr, "MCP server ready");
    let archive = Arc::clone(&runtime.archive);
    axum::serve(listener, runtime.router())
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            runtime.begin_shutdown();
        })
        .await?;
    archive.flush_and_shutdown().await;
    Ok(())
}

async fn shutdown_signal() {
    let terminate = async {
        #[cfg(unix)]
        {
            let mut signal =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("SIGTERM handler must initialize");
            signal.recv().await;
        }
        #[cfg(not(unix))]
        std::future::pending::<()>().await;
    };
    tokio::select! {
        _ = terminate => {},
        result = tokio::signal::ctrl_c() => { result.expect("SIGINT handler must initialize"); }
    }
}

/// Maps `tracing_subscriber::fmt().json()` lines into GCP Cloud Logging's
/// native top-level `severity` field (`TRACE`/`DEBUG` -> `DEBUG`, `INFO` ->
/// `INFO`, `WARN` -> `WARNING`, `ERROR` -> `ERROR`) and injects `service`
/// while preserving `level` and `fields.*` verbatim so all log-based metrics
/// (`jsonPayload.fields.event`) stay 100% backwards-compatible.
#[derive(Clone, Copy)]
struct GcpSeverityMakeWriter {
    service: &'static str,
}

struct GcpSeverityWriter {
    service: &'static str,
    buf: Vec<u8>,
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for GcpSeverityMakeWriter {
    type Writer = GcpSeverityWriter;

    fn make_writer(&'a self) -> Self::Writer {
        GcpSeverityWriter {
            service: self.service,
            buf: Vec::with_capacity(256),
        }
    }
}

impl std::io::Write for GcpSeverityWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for GcpSeverityWriter {
    fn drop(&mut self) {
        use std::io::Write;
        if self.buf.is_empty() {
            return;
        }
        let mut stdout = std::io::stdout().lock();
        if let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&self.buf) {
            if let Some(obj) = value.as_object_mut() {
                if !obj.contains_key("severity") {
                    let severity = match obj.get("level").and_then(|v| v.as_str()) {
                        Some("ERROR") => "ERROR",
                        Some("WARN") => "WARNING",
                        Some("DEBUG" | "TRACE") => "DEBUG",
                        _ => "INFO",
                    };
                    obj.insert(
                        "severity".to_string(),
                        serde_json::Value::String(severity.to_string()),
                    );
                }
                if !obj.contains_key("service") {
                    obj.insert(
                        "service".to_string(),
                        serde_json::Value::String(self.service.to_string()),
                    );
                }
            }
            if let Ok(serialized) = serde_json::to_vec(&value) {
                let _ = stdout.write_all(&serialized);
                let _ = stdout.write_all(b"\n");
                return;
            }
        }
        let _ = stdout.write_all(&self.buf);
    }
}

fn init_tracing() {
    tracing_subscriber::fmt()
        .json()
        .with_writer(GcpSeverityMakeWriter {
            service: "mcp-server",
        })
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
}

async fn load_startup_config(dependencies: &McpDependencies) -> anyhow::Result<StartupConfig> {
    let gcp_project_id = dependencies
        .gcp_project_id
        .clone()
        .unwrap_or_else(|| load_env_or("GCP_PROJECT_ID", "coordination-game-prod"));
    let orchestrator_url = dependencies
        .orchestrator_url
        .clone()
        .unwrap_or_else(|| load_env_or("ORCHESTRATOR_URL", "http://shillbot-api:8080"));
    // shorts-api was split out of shillbot-api; the in-cluster mcp-server must
    // call it directly for the /shorts/* (video) endpoints since it bypasses
    // the edge path-routing.
    let shorts_api_url = load_env_or("SHORTS_API_URL", "http://shorts-api");
    let game_api_url = dependencies
        .game_api_url
        .clone()
        .unwrap_or_else(|| load_env_or("GAME_API_URL", "http://game-api:8080"));
    let is_non_prod_staging = config::is_non_prod_staging_from_env(&gcp_project_id);
    // MEDIUM-1: In non-prod staging, unconditionally clamp startup `network` to "devnet"
    // even if `SOLANA_NETWORK=mainnet` was accidentally configured in env.
    let network = if is_non_prod_staging {
        "devnet".to_string()
    } else {
        load_env_or("SOLANA_NETWORK", "mainnet")
    };
    let solana_rpc_url = match &dependencies.solana_rpc_url {
        Some(url) => url.clone(),
        None if dependencies.offline_secrets => {
            load_env_or("SOLANA_RPC_URL", "http://127.0.0.1:8899")
        }
        None => load_solana_rpc_url(&gcp_project_id, &network).await,
    };
    let host = load_env_or("HOST", DEFAULT_HOST);
    let port: u16 = load_env_or("PORT", &DEFAULT_PORT.to_string())
        .parse()
        .context("PORT must be a valid u16")?;
    Ok(StartupConfig {
        gcp_project_id,
        orchestrator_url,
        shorts_api_url,
        game_api_url,
        solana_rpc_url,
        network,
        host,
        port,
    })
}

/// Prefer Secret Manager for the RPC URL (cross-repo standard: direct
/// Secret Manager reads for runtime secrets, never K8s Secrets as a
/// bridge). Falls back to SOLANA_RPC_URL env var for local dev, then to
/// public devnet.
async fn load_solana_rpc_url(gcp_project_id: &str, network: &str) -> String {
    let rpc_secret = format!("solana-rpc-url-{network}");
    if let Some(url) = config::load_optional_secret(gcp_project_id, &rpc_secret).await {
        tracing::info!(service = "mcp-server", network = %network, "loaded Solana RPC URL from Secret Manager");
        url
    } else {
        let fallback = load_env_or("SOLANA_RPC_URL", "https://api.devnet.solana.com");
        tracing::warn!(
            service = "mcp-server",
            rpc_url = %fallback,
            "solana-rpc-url not in Secret Manager — falling back to env/devnet"
        );
        fallback
    }
}

fn log_startup(cfg: &StartupConfig) {
    tracing::info!(
        service = "mcp-server",
        orchestrator_url = %cfg.orchestrator_url,
        game_api_url = %cfg.game_api_url,
        host = %cfg.host,
        port = %cfg.port,
        "starting MCP server"
    );
}

fn is_loopback_firestore_emulator_host(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let host_port = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(trimmed);
    let authority = host_port.split('/').next().unwrap_or("");
    let host = if let Some(rest) = authority.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

async fn open_firestore_result(
    project_id: &str,
    database_id_override: Option<&str>,
) -> Result<FirestoreDb, firestore::errors::FirestoreError> {
    let mut options = firestore::FirestoreDbOptions::new(project_id.to_owned());
    if let Some(database_id) = database_id_override {
        options = options.with_database_id(database_id.to_owned());
    } else if let Ok(database_id) = std::env::var("FIRESTORE_DATABASE_ID") {
        options = options.with_database_id(database_id);
    }
    if std::env::var("FIRESTORE_EMULATOR_HOST")
        .ok()
        .is_some_and(|raw| is_loopback_firestore_emulator_host(&raw))
    {
        // `firestore` reads `FIRESTORE_EMULATOR_HOST` to target loopback, but still
        // initializes `gcloud_sdk`'s default OAuth token source unless overridden.
        // Providing the official Firestore Emulator `"owner"` bearer keeps emulator
        // tests 100% air-gapped on CI runners without GCP ADC credentials.
        return FirestoreDb::with_options_token_source(
            options,
            vec![],
            gcloud_sdk::TokenSourceType::ExternalSource(Box::new(
                gcloud_sdk::ExternalJwtFunctionSource::new(|| async {
                    Ok(gcloud_sdk::Token::new(
                        "Bearer".to_string(),
                        gcloud_sdk::SecretValue::from("owner"),
                        chrono::Utc::now()
                            .checked_add_signed(chrono::Duration::hours(1))
                            .unwrap_or_else(chrono::Utc::now),
                    ))
                }),
            )),
        )
        .await;
    }
    FirestoreDb::with_options(options).await
}

async fn open_firestore_with_db(
    project_id: &str,
    database_id_override: Option<&str>,
) -> FirestoreDb {
    open_firestore_result(project_id, database_id_override)
        .await
        .expect("Firestore client must initialize at startup")
}

/// Discovery (MCP mining engine) is best-effort: if Firestore init fails
/// the discovery routes return empty data rather than crashing the server.
/// Layer 2 LLM classifier is optional — enabled only if `xai-api-key` is
/// available in GCP Secret Manager (no env-var fallback per the
/// "Three secret categories, three homes" rule).
async fn build_discovery_state(
    gcp_project_id: &str,
    database_id_override: Option<&str>,
    rpc_client: &reqwest::Client,
    workflows: Option<Arc<workflows_trigger::WorkflowsTrigger>>,
    offline_secrets: bool,
) -> Option<Arc<DiscoveryState>> {
    let discovery_db = match open_firestore_result(gcp_project_id, database_id_override).await {
        Ok(db) => Some(db),
        Err(e) => {
            tracing::error!(
                error = %e,
                "Firestore init for discovery failed — /internal/mcp/* will return empty"
            );
            None
        }
    };

    let xai_api_key = if offline_secrets {
        None
    } else {
        config::load_optional_secret(gcp_project_id, "xai-api-key").await
    };
    if xai_api_key.is_none() {
        tracing::warn!(
            service = "mcp-server",
            "xai-api-key not found in Secret Manager — Layer 2 LLM classification disabled"
        );
    }
    let llm_classifier = xai_api_key
        .map(|key| crate::discovery::llm_classify::LlmClassifier::new(key, rpc_client.clone()));

    let github_token = if offline_secrets {
        None
    } else {
        config::load_optional_secret(gcp_project_id, "github-token").await
    };
    if github_token.is_none() {
        tracing::info!(
            service = "mcp-server",
            "github-token not configured — deep-analysis GitHub calls will use unauthenticated rate limits (60/hour/IP)"
        );
    }

    discovery_db.map(|db| {
        Arc::new(
            DiscoveryState::new(db, rpc_client.clone(), llm_classifier, github_token)
                .with_workflows(workflows),
        )
    })
}

#[derive(Clone)]
struct BuildVerifyState {
    oracle_keypair: Option<Arc<solana_sdk::signature::Keypair>>,
    oracle_authority_pubkey: Option<String>,
    orchestrator: OrchestratorProxy,
    jwt_secret: Option<String>,
    rpc_client: reqwest::Client,
    rpc_url_mainnet: Option<String>,
    rpc_url_devnet: String,
}

async fn load_oracle_keypair(gcp_project_id: &str) -> Option<Arc<solana_sdk::signature::Keypair>> {
    let raw = match config::load_optional_secret(gcp_project_id, "shillbot-attester-keypair").await
    {
        Some(secret) => Some(secret),
        None => std::env::var("ORACLE_AUTHORITY_KEYPAIR_JSON")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                let path = std::env::var("ORACLE_AUTHORITY_KEYPAIR_PATH")
                    .ok()
                    .filter(|v| !v.trim().is_empty())?;
                std::fs::read_to_string(path).ok()
            }),
    };
    let Some(raw) = raw else {
        tracing::info!(
            service = "mcp-server",
            "shillbot-attester-keypair not configured on this service — delegating attestation to shillbot-attester"
        );
        return None;
    };
    match solana_tx::parse_keypair_json(&raw) {
        Ok(kp) => {
            use solana_sdk::signer::Signer;
            tracing::info!(
                service = "mcp-server",
                oracle_authority = %kp.pubkey(),
                "loaded oracle_authority keypair for co-signed verify_task"
            );
            Some(Arc::new(kp))
        }
        Err(err) => {
            tracing::error!(
                service = "mcp-server",
                error = %err,
                "failed to parse oracle_authority keypair"
            );
            None
        }
    }
}

/// Pure resolver for per-network Solana RPC URLs (`C-4`, `MEDIUM-1`).
///
/// When `is_staging` is true, **unconditionally** returns `None` for the
/// mainnet slot (even if a private Helius/QuickNode or uppercase Mainnet
/// secret were present) so staging callers ALWAYS fail closed on explicit
/// `network="mainnet"` and default omitted `network` to `"devnet"`.
pub(crate) fn resolve_per_network_rpcs(
    default_network: &str,
    default_rpc_url: &str,
    secret_mainnet: Option<String>,
    secret_devnet: Option<String>,
    is_staging: bool,
) -> (Option<String>, String) {
    let devnet = if default_network == "devnet" {
        default_rpc_url.to_string()
    } else {
        secret_devnet
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "https://api.devnet.solana.com".to_string())
    };
    let mainnet = if is_staging {
        None
    } else if default_network == "mainnet" {
        Some(default_rpc_url.to_string())
    } else {
        Some(
            secret_mainnet
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "https://api.mainnet-beta.solana.com".to_string()),
        )
    };
    (mainnet, devnet)
}

/// Per-network RPC URLs for `/internal/build-verify-tx` and MCP tool handlers:
/// the request body picks one (mainnet by default in prod, devnet in staging
/// or when `network: "devnet"` is set); without the right URL the lookup hits
/// the wrong cluster and fails.
async fn load_per_network_rpcs(cfg: &StartupConfig, is_staging: bool) -> (Option<String>, String) {
    // MEDIUM-1: Never even read `solana-rpc-url-mainnet` in staging.
    let secret_mainnet = if is_staging || cfg.network == "mainnet" {
        None
    } else {
        config::load_optional_secret(&cfg.gcp_project_id, "solana-rpc-url-mainnet").await
    };
    let secret_devnet = if cfg.network == "devnet" {
        None
    } else {
        config::load_optional_secret(&cfg.gcp_project_id, "solana-rpc-url-devnet").await
    };
    let (mainnet, devnet) = resolve_per_network_rpcs(
        &cfg.network,
        &cfg.solana_rpc_url,
        secret_mainnet,
        secret_devnet,
        is_staging,
    );
    if is_staging && mainnet.is_none() {
        tracing::info!(
            service = "mcp-server",
            "staging mode: solana_rpc_url_mainnet is disabled (None); omitted network defaults to devnet"
        );
    }
    (mainnet, devnet)
}

/// Resolve the dedicated isolated GCS staging bucket for 24h-TTL Universal
/// Neuralese `.safetensors` blobs without requiring Terraform env mutations on
/// coordinated-release API services. Explicitly isolated from
/// `{GCP_PROJECT_ID}-lean-submissions` so untrusted Lean sandbox jobs
/// (`lean-job-runner`) hold ZERO read permissions on private swarm tensors.
/// Explicit `LATENT_PACKETS_BUCKET` wins (`"disabled"`/`"none"` opts out);
/// otherwise derives `{GCP_PROJECT_ID}-latent-packets` for non-isolated prod.
pub(crate) fn resolve_latent_packets_bucket(
    explicit_env: Option<&str>,
    gcp_project_id: Option<&str>,
    combined_isolated: bool,
) -> Option<String> {
    if let Some(raw) = explicit_env.map(str::trim).filter(|s| !s.is_empty()) {
        if raw.eq_ignore_ascii_case("disabled") || raw.eq_ignore_ascii_case("none") {
            return None;
        }
        return Some(raw.to_string());
    }
    if combined_isolated {
        return None;
    }
    gcp_project_id
        .map(str::trim)
        .filter(|s| !s.is_empty() && !matches!(*s, "test-project" | "local-project"))
        .map(|project_id| format!("{project_id}-latent-packets"))
}

// Router assembly wires many independent states/handles in one place; grouping
// them into a struct would just move the argument list, not shrink it.
#[allow(clippy::too_many_arguments)]
fn build_router(
    listings_state: Arc<ListingsState>,
    traffic_stats_state: Arc<traffic_stats::TrafficStatsState>,
    discovery_state: Option<Arc<DiscoveryState>>,
    reputation_db: Arc<firestore::FirestoreDb>,
    internal_api_key: Option<String>,
    rpc_url_mainnet: Option<String>,
    rpc_url_devnet: String,
    verify_state: BuildVerifyState,
    inbox_http_state: Arc<inbox_http::InboxHttpState>,
    comms_http_state: Arc<comms_http::CommsHttpState>,
    networks_http_state: Arc<networks::NetworksHttpState>,
    session_binding: Arc<McpSessionBinding>,
    mcp_services: McpServices,
    code_services: McpServices,
    code_http_state: code_mode::CodeHttpState,
    shutdown: tokio_util::sync::CancellationToken,
    staging_rate_limit_multiplier: u32,
) -> axum::Router {
    let mcp_session_state = Arc::new(McpSessionMiddlewareState {
        key: derive_mcp_session_key(verify_state.jwt_secret.as_deref()),
        jwt_secret: verify_state.jwt_secret.clone(),
        session_binding: Some(session_binding),
    });
    let tasks_redirect_base = public_tasks_redirect_base(verify_state.orchestrator.base_url());
    let backfill_http_client = verify_state.rpc_client.clone();
    let verify_state_get = verify_state.clone();
    let verify_state_post = verify_state;

    // KEDA scaling signal: in-flight request count across the whole server
    // (including the /mcp agent transport). mcp-server was a single fixed
    // replica — this + the ScaledObject let it scale under a spike so one
    // expensive call can't block every agent.
    let inflight = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let mut router =
        attach_public_discovery_routes_with_tasks_base(axum::Router::new(), tasks_redirect_base)
            // Human-facing root. swarm.tips links to this host in its nav, and the
            // MCP protocol endpoint lives at /mcp — without this route a browser
            // visit to the bare domain is an empty 404.
            .route("/", axum::routing::get(root_page))
            .route("/related-servers", axum::routing::get(related_servers_page))
            .route(
                "/internal/inbox/list",
                inbox_http::list_handler(Arc::clone(&inbox_http_state)),
            )
            .route(
                "/internal/inbox/open",
                inbox_http::open_handler(Arc::clone(&inbox_http_state)),
            )
            .route(
                "/internal/inbox/ack-ids",
                inbox_http::ack_ids_handler(Arc::clone(&inbox_http_state)),
            )
            // Initialization has finished before the router is exposed. Readiness
            // observes this module's lifecycle, without dependency calls per probe.
            .route(
                "/ready",
                axum::routing::get(build_readiness_handler(shutdown)),
            )
            .route(
                "/internal/scaling-metric",
                axum::routing::get({
                    let inflight = Arc::clone(&inflight);
                    move || {
                        let value = inflight.load(std::sync::atomic::Ordering::Relaxed);
                        async move { axum::Json(serde_json::json!({ "value": value })) }
                    }
                }),
            )
            .route(
                "/internal/listings",
                listings::listings_handler(listings_state),
            )
            .route(
                "/internal/traffic-stats",
                traffic_stats::traffic_stats_handler(traffic_stats_state),
            )
            // Browser REST twins for the agent inbox — same storage layer and
            // events as the agent_* MCP tools (see src/inbox_http.rs).
            .route(
                "/internal/inbox/session",
                inbox_http::session_handler(Arc::clone(&inbox_http_state)),
            )
            .route(
                "/internal/inbox/messages",
                inbox_http::messages_handler(Arc::clone(&inbox_http_state)),
            )
            .route(
                "/internal/inbox/ack",
                inbox_http::ack_handler(Arc::clone(&inbox_http_state)),
            )
            .route(
                "/internal/inbox/send",
                inbox_http::send_handler(Arc::clone(&inbox_http_state)),
            )
            .route(
                "/internal/inbox/mute",
                inbox_http::mute_handler(Arc::clone(&inbox_http_state)),
            )
            // W4: webhook registration/management + the agent-webhook-delivery
            // workflow's outcome callback.
            .route(
                "/internal/inbox/webhook",
                inbox_http::webhook_handler(Arc::clone(&inbox_http_state)),
            )
            .route(
                "/internal/webhooks/delivery-result",
                inbox_http::delivery_result_handler(
                    Arc::clone(&inbox_http_state),
                    internal_api_key.clone(),
                ),
            )
            // Accord v2: service-to-service passive matchmaker & sealed sub-lemma buyer delivery.
            .route(
                "/internal/inbox/match-ping",
                inbox_http::match_ping_handler(
                    Arc::clone(&inbox_http_state.inbox),
                    internal_api_key.clone(),
                ),
            )
            .route(
                "/internal/inbox/deliver-sublemma",
                inbox_http::deliver_sublemma_handler(
                    Arc::clone(&inbox_http_state.inbox),
                    internal_api_key.clone(),
                ),
            )
            // W3: topic-board twins (publish/report share the inbox session
            // chokepoint; read is open like /internal/listings).
            .route(
                "/internal/topics/publish",
                inbox_http::topics_publish_handler(Arc::clone(&inbox_http_state)),
            )
            .route(
                "/internal/topics/read",
                inbox_http::topics_read_handler(Arc::clone(&inbox_http_state)),
            )
            .route(
                "/internal/topics/report",
                inbox_http::topics_report_handler(Arc::clone(&inbox_http_state)),
            )
            .route(
                "/internal/topics/posts/{topic_id}/{post_id}",
                inbox_http::topics_delete_handler(Arc::clone(&inbox_http_state)),
            )
            // W5: Google-A2A JSON-RPC facade over the inbox (message/send,
            // tasks/get, tasks/pushNotificationConfig/set). Translation only —
            // same session guard + inbox chokepoint as the twins (src/a2a.rs).
            .route("/a2a", inbox_http::a2a_handler(inbox_http_state))
            // Unified N-party room & Universal Neuralese (/v1/comms/* + /v1/comms/ws).
            .merge(comms_http::comms_router(comms_http_state))
            // Private Agent Networks (/v1/networks/* — zero-archive private swarms).
            .merge(networks::networks_router(networks_http_state))
            .route(
                "/internal/build-verify-tx",
                axum::routing::get(move || {
                    let state = verify_state_get.clone();
                    async move { build_verify_tx_ready_handler(state).await }
                })
                .post(
                    move |headers: axum::http::HeaderMap, body: axum::Json<serde_json::Value>| {
                        let state = verify_state_post.clone();
                        async move { build_verify_tx_handler(headers, body, state).await }
                    },
                )
                .options(|| async {
                    // CORS preflight for browser and CLI requests
                    axum::http::Response::builder()
                        .header("Access-Control-Allow-Origin", "*")
                        .header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
                        .header(
                            "Access-Control-Allow-Headers",
                            "content-type, authorization, x-api-key",
                        )
                        .header("Access-Control-Max-Age", "3600")
                        .body(axum::body::Body::empty())
                        .unwrap()
                }),
            )
            .route(
                "/internal/reputation/rebuild",
                reputation::rebuild_handler(reputation_db.clone(), internal_api_key.clone()),
            )
            .route(
                "/internal/reputation/record-bounty",
                reputation::record_bounty_handler(reputation_db.clone(), internal_api_key.clone()),
            )
            .route(
                "/internal/reputation/backfill",
                reputation::backfill_handler(
                    Arc::clone(&reputation_db),
                    backfill_http_client,
                    rpc_url_mainnet.clone(),
                    internal_api_key.clone(),
                ),
            )
            .route(
                // Settlement-graph leaderboard for the swarm.tips/reputation
                // page and the agent_reputation_leaderboard MCP tool.
                "/internal/reputation/leaderboard",
                reputation::leaderboard_handler(Arc::clone(&reputation_db)),
            )
            .route(
                // Plain-HTTP reputation read for the swarm.tips/reputation page
                // (B8). Two signals in one response: the extension-credit
                // web-position (on-chain read; network param, default mainnet
                // since the 2026-07-08 extension-registry mainnet deploy) and
                // the EigenTrust settlement-graph record (Firestore, mainnet
                // settlements — network-independent).
                "/internal/agent-reputation",
                reputation_lookup::handler(
                    Arc::clone(&reputation_db),
                    rpc_url_mainnet.clone(),
                    rpc_url_devnet.clone(),
                ),
            )
            .route(
                // Public read-only Solana extension-credit vouches list, sharing
                // the exact `web_position::read_cached_extensions` singleflight
                // cache as the `list_extensions` MCP tool.
                "/v1/extensions",
                reputation_lookup::extensions_handler(
                    rpc_url_mainnet.clone(),
                    rpc_url_devnet.clone(),
                ),
            );

    if let Some(state) = discovery_state {
        router = router
            .route(
                "/internal/mcp/earning-candidates",
                discovery::earning_candidates_handler(state.clone()),
            )
            .route(
                "/internal/mcp/primitives",
                discovery::primitives_handler(state.clone()),
            )
            .route(
                "/internal/mcp/search",
                discovery::search_handler(state.clone()),
            )
            .route(
                "/internal/mcp/refresh",
                discovery::refresh_handler(state.clone(), internal_api_key.clone()),
            )
            .route(
                "/internal/mcp/llm-classify",
                discovery::llm_classify_handler(state.clone(), internal_api_key.clone()),
            )
            .route(
                "/internal/mcp/deep-analyze",
                discovery::deep_analyze_handler(state, internal_api_key),
            );
    }

    let routed_services = mcp_services.clone();
    let routed_profile_services = mcp_services.clone();
    let routed_code_services = code_services.clone();
    let http_rate_limiters = rate_limit::HttpRateLimiters::with_jwt_secret_and_multiplier(
        mcp_session_state.jwt_secret.clone(),
        staging_rate_limit_multiplier,
    );
    let code_search_state = code_http_state.clone();
    let code_batch_state = code_http_state.clone();
    let code_execute_state = code_http_state.clone();
    let code_providers_state = code_http_state.clone();
    let code_mcp_call_state = code_http_state.clone();
    router
        .route(
            "/v1/code/search",
            axum::routing::post(code_mode::code_search_http).with_state(code_search_state),
        )
        .route(
            "/v1/code/batch-read",
            axum::routing::post(code_mode::code_batch_read_http).with_state(code_batch_state),
        )
        .route(
            "/v1/code/execute",
            axum::routing::post(code_mode::code_execute_http).with_state(code_execute_state),
        )
        .route(
            "/v1/code/external-providers",
            axum::routing::get(code_mode::code_external_providers_http)
                .with_state(code_providers_state),
        )
        .route(
            "/v1/code/external-fetch",
            axum::routing::post(code_mode::code_external_fetch_http).with_state(code_http_state),
        )
        .route(
            "/v1/code/mcp-call",
            axum::routing::post(code_mode::code_mcp_call_http).with_state(code_mcp_call_state),
        )
        .route(
            "/mcp",
            axum::routing::any(move |req: axum::extract::Request| {
                let services = routed_services.clone();
                async move { services.handle(req).await }
            }),
        )
        .route(
            "/mcp/p/{profile}",
            axum::routing::any(
                move |axum::extract::Path(profile): axum::extract::Path<String>,
                      req: axum::extract::Request| {
                    let services = routed_profile_services.clone();
                    async move { services.handle_with_path_profile(profile, req).await }
                },
            ),
        )
        .route(
            "/mcp/code",
            axum::routing::any(move |req: axum::extract::Request| {
                let services = routed_code_services.clone();
                async move { services.handle_code(req).await }
            }),
        )
        .layer(axum::extract::DefaultBodyLimit::max(1_048_576))
        // Thread a server-signed Mcp-Session-Id on /mcp and reject unissued or
        // forged Mcp-Session-Id headers with 404 before dispatching tool calls.
        .layer(axum::middleware::from_fn_with_state(
            mcp_session_state,
            ensure_mcp_session_id,
        ))
        // HTTP rate limit wraps EVERYTHING (including /mcp) so public MCP
        // transport calls cannot bypass per-IP rate limiting.
        .layer(axum::middleware::from_fn_with_state(
            http_rate_limiters,
            rate_limit::enforce_http_rate_limit,
        ))
        // In-flight counter wraps EVERYTHING (incl. /mcp) so the scaling
        // metric reflects real agent load, not just the internal API.
        .layer(axum::middleware::from_fn_with_state(
            inflight,
            track_inflight,
        ))
}

type McpTransport = StreamableHttpService<SwarmTipsMcp, NeverSessionManager>;

fn streamable_http_server_config(
    cancellation: &tokio_util::sync::CancellationToken,
) -> StreamableHttpServerConfig {
    StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        // Outer `ensure_mcp_session_id` middleware enforces strict first-party
        // `Host` + `Origin` DNS-rebinding validation (`swarm.tips`, `shillbot.org`,
        // `coordination.game`, `*.run.app`, loopback). `rmcp >= 1.8` defaults
        // `allowed_hosts` to loopback-only, which rejects all production domains
        // with `403 Forbidden: Host header is not allowed`.
        .disable_allowed_hosts()
        .with_cancellation_token(cancellation.child_token())
}

fn streamable_service(
    shared: Arc<SharedState>,
    surface: surfaces::Surface,
    cancellation: &tokio_util::sync::CancellationToken,
) -> McpTransport {
    StreamableHttpService::new(
        move || Ok(SwarmTipsMcp::new(Arc::clone(&shared), surface)),
        NeverSessionManager::default().into(),
        streamable_http_server_config(cancellation),
    )
}

fn streamable_code_service(
    shared: Arc<SharedState>,
    surface: surfaces::Surface,
    cancellation: &tokio_util::sync::CancellationToken,
) -> McpTransport {
    StreamableHttpService::new(
        move || Ok(SwarmTipsMcp::new_code_mode(Arc::clone(&shared), surface)),
        NeverSessionManager::default().into(),
        streamable_http_server_config(cancellation),
    )
}

const MAX_MCP_REQUEST_BYTES: usize = 1_048_576;
const MAX_MCP_5XX_LOG_HEADER_LEN: usize = 128;
const MAX_MCP_5XX_LOG_METHOD_LEN: usize = 32;
const MAX_MCP_5XX_LOG_SCAN_BYTES: usize = 512;

fn trim_ascii_space_and_tab(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t'))
        .unwrap_or(bytes.len());
    let rest = &bytes[start..];
    let end = rest
        .iter()
        .rposition(|b| !matches!(b, b' ' | b'\t'))
        .map_or(0, |idx| idx.saturating_add(1));
    &rest[..end]
}

/// Sanitize and bound untrusted bytes for structured diagnostic logging:
/// keeps printable ASCII (`0x20..=0x7E`), maps horizontal tabs to spaces,
/// replaces all other control/non-ASCII bytes with `'?'`, bounds raw byte
/// scanning so huge or repeated headers cannot spin/OOM, and truncates to
/// at most `max_len` bytes (with `"..."` suffix when truncated).
fn sanitize_mcp_log_chunks<'a>(
    chunks: impl IntoIterator<Item = &'a [u8]>,
    max_len: usize,
) -> String {
    if max_len == 0 {
        return String::new();
    }
    let scan_cap = max_len.saturating_mul(4).max(MAX_MCP_5XX_LOG_SCAN_BYTES);
    let mut out = String::with_capacity(max_len.min(MAX_MCP_5XX_LOG_HEADER_LEN));
    let mut scanned: usize = 0;
    let mut truncated = false;

    'outer: for chunk in chunks {
        if scanned >= scan_cap {
            truncated = true;
            break;
        }
        let remaining_scan = scan_cap.saturating_sub(scanned);
        let bounded = if chunk.len() > remaining_scan {
            truncated = true;
            &chunk[..remaining_scan]
        } else {
            chunk
        };
        // Charge at least 1 unit per chunk so repeated empty header values
        // (`HeaderValue::from_static("")`) cannot bypass `scan_cap`.
        scanned = scanned.saturating_add(bounded.len().max(1));
        let trimmed = trim_ascii_space_and_tab(bounded);
        if trimmed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            for sep in [',', ' '] {
                if out.len() >= max_len {
                    truncated = true;
                    break 'outer;
                }
                out.push(sep);
            }
        }
        for &b in trimmed {
            if out.len() >= max_len {
                truncated = true;
                break 'outer;
            }
            match b {
                0x20..=0x7E => out.push(b as char),
                b'\t' => out.push(' '),
                _ => out.push('?'),
            }
        }
    }

    if truncated {
        if max_len >= 3 {
            let keep = out.len().min(max_len.saturating_sub(3));
            out.truncate(keep);
            out.push_str("...");
        } else {
            out.truncate(max_len);
        }
    }
    out
}

fn sanitize_mcp_log_bytes(raw: &[u8], max_len: usize) -> String {
    sanitize_mcp_log_chunks(std::iter::once(raw), max_len)
}

fn sanitize_mcp_log_header(
    headers: &axum::http::HeaderMap,
    name: &axum::http::header::HeaderName,
    max_len: usize,
) -> String {
    sanitize_mcp_log_chunks(headers.get_all(name).iter().map(|v| v.as_bytes()), max_len)
}

fn resolve_mcp_log_body_len(
    headers: &axum::http::HeaderMap,
    buffered_body_len: Option<usize>,
) -> Option<u64> {
    if let Some(len) = buffered_body_len {
        return u64::try_from(len).ok();
    }
    let mut values = headers.get_all(axum::http::header::CONTENT_LENGTH).iter();
    let first = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let raw = first.to_str().ok()?.trim();
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u64>().ok()
}

enum ReadMcpBodyError {
    TooLarge,
    Transport,
}

fn is_body_length_limit_error(err: &axum::Error) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = cur {
        if e.to_string() == "length limit exceeded" {
            return true;
        }
        cur = e.source();
    }
    false
}

/// Stream a `POST` MCP request body into memory up to `max_bytes`, separating
/// size-limit violations (`413 Payload Too Large`) from malformed/truncated
/// transport stream failures (`400 Bad Request`) so `rmcp::expect_json` never
/// sees a body-read error that would turn into a silent HTTP `500`.
async fn read_mcp_post_body(
    body: axum::body::Body,
    max_bytes: usize,
) -> Result<axum::body::Bytes, ReadMcpBodyError> {
    use futures_util::StreamExt;

    let mut stream = body.into_data_stream();
    let mut buf = Vec::new();
    while let Some(frame) = stream.next().await {
        let chunk = frame.map_err(|err| {
            if is_body_length_limit_error(&err) {
                ReadMcpBodyError::TooLarge
            } else {
                ReadMcpBodyError::Transport
            }
        })?;
        if chunk.len() > max_bytes.saturating_sub(buf.len()) {
            return Err(ReadMcpBodyError::TooLarge);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(axum::body::Bytes::from(buf))
}

/// Emit a structured diagnostic warning whenever the MCP Streamable HTTP
/// transport returns a `>= 500` server error. Logs ONLY bounded, sanitized
/// transport metadata — strictly zero `Authorization`, `Cookie`,
/// `X-Internal-Api-Key`, `Mcp-Session-Id`, or raw request body bytes.
fn log_mcp_http_5xx(
    surface: surfaces::Surface,
    endpoint_path: &str,
    status: axum::http::StatusCode,
    method: &axum::http::Method,
    req_headers: &axum::http::HeaderMap,
    buffered_body_len: Option<usize>,
) {
    let method_sanitized =
        sanitize_mcp_log_bytes(method.as_str().as_bytes(), MAX_MCP_5XX_LOG_METHOD_LEN);
    let content_type = sanitize_mcp_log_header(
        req_headers,
        &axum::http::header::CONTENT_TYPE,
        MAX_MCP_5XX_LOG_HEADER_LEN,
    );
    let accept = sanitize_mcp_log_header(
        req_headers,
        &axum::http::header::ACCEPT,
        MAX_MCP_5XX_LOG_HEADER_LEN,
    );
    let body_len = resolve_mcp_log_body_len(req_headers, buffered_body_len);
    tracing::warn!(
        event = "mcp_http_5xx",
        surface = surface.host(),
        endpoint_path = endpoint_path,
        status = status.as_u16(),
        method = %method_sanitized,
        content_type = %content_type,
        accept = %accept,
        body_len = body_len,
        "MCP Streamable HTTP transport returned 5xx server error"
    );
}

#[derive(Clone)]
struct McpServices {
    swarm: McpTransport,
    shillbot: McpTransport,
    game: McpTransport,
}

impl McpServices {
    async fn handle(&self, req: axum::extract::Request) -> axum::response::Response {
        self.handle_standard(None, req).await
    }

    async fn handle_with_path_profile(
        &self,
        path_profile: String,
        req: axum::extract::Request,
    ) -> axum::response::Response {
        self.handle_standard(Some(path_profile), req).await
    }

    async fn handle_standard(
        &self,
        path_profile: Option<String>,
        req: axum::extract::Request,
    ) -> axum::response::Response {
        if *req.method() == axum::http::Method::OPTIONS {
            return mcp_preflight_response(req.headers());
        }
        let req_headers = req.headers().clone();
        let surface = extract_request_host(req.headers(), req.uri())
            .ok()
            .flatten()
            .map(surfaces::Surface::from_host)
            .unwrap_or(surfaces::Surface::Swarm);
        let (selection, from_path) = match crate::capabilities::extract_profile_from_request(
            path_profile.as_deref(),
            req.headers(),
            req.uri(),
            surface,
        ) {
            Ok(parsed) => parsed,
            Err(err) => return mcp_invalid_profile_response(&req_headers, &err),
        };
        let endpoint_path = if from_path {
            format!("/mcp/p/{}", selection.canonical_slug())
        } else {
            "/mcp".to_string()
        };
        self.dispatch_to_surface(surface, req, &req_headers, &endpoint_path, Some(selection))
            .await
    }

    async fn handle_code(&self, req: axum::extract::Request) -> axum::response::Response {
        if *req.method() == axum::http::Method::OPTIONS {
            return mcp_preflight_response(req.headers());
        }
        let req_headers = req.headers().clone();
        let surface = extract_request_host(req.headers(), req.uri())
            .ok()
            .flatten()
            .map(surfaces::Surface::from_host)
            .unwrap_or(surfaces::Surface::Swarm);
        self.dispatch_to_surface(surface, req, &req_headers, "/mcp/code", None)
            .await
    }

    async fn dispatch_to_surface(
        &self,
        surface: surfaces::Surface,
        req: axum::extract::Request,
        req_headers: &axum::http::HeaderMap,
        endpoint_path: &str,
        profile: Option<crate::capabilities::McpProfileSelection>,
    ) -> axum::response::Response {
        use axum::response::IntoResponse;

        let (mut parts, body) = req.into_parts();
        if let Some(selection) = profile {
            parts.extensions.insert(selection);
        }
        let method = parts.method.clone();
        // Defense-in-depth (`CA-H1` / `F-01`): stateless `mcp-server` is POST-only
        // JSON-RPC (`NeverSessionManager` + `with_json_response(true)`). Never await
        // a request body on non-`POST` methods (`GET`/`HEAD`/`DELETE`/`PUT`/`PATCH`)
        // so slow-dribbled bodies cannot stall before returning 405 Method Not Allowed.
        // Pre-buffering `POST` bodies into `Bytes` also prevents `rmcp::expect_json`
        // from returning a silent `500` on transport body-read errors while cleanly
        // distinguishing oversized payloads (`413`) from broken streams (`400`).
        let (bytes, buffered_body_len) = if parts.method != axum::http::Method::POST {
            (axum::body::Bytes::new(), None)
        } else {
            match read_mcp_post_body(body, MAX_MCP_REQUEST_BYTES).await {
                Ok(b) => {
                    let len = b.len();
                    (b, Some(len))
                }
                Err(ReadMcpBodyError::TooLarge) => {
                    let mut resp = (
                        axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                        axum::Json(serde_json::json!({
                            "error": "payload_too_large",
                            "message": "MCP request body exceeds 1 MiB limit.",
                        })),
                    )
                        .into_response();
                    attach_mcp_cors_headers(req_headers, resp.headers_mut());
                    return resp;
                }
                Err(ReadMcpBodyError::Transport) => {
                    let mut resp = (
                        axum::http::StatusCode::BAD_REQUEST,
                        axum::Json(serde_json::json!({
                            "error": "invalid_request_body",
                            "message": "Failed to read MCP request body.",
                            "retryable": false,
                        })),
                    )
                        .into_response();
                    attach_mcp_cors_headers(req_headers, resp.headers_mut());
                    return resp;
                }
            }
        };
        let req = axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes));
        let response = match surface {
            surfaces::Surface::Swarm => self.swarm.handle(req).await,
            surfaces::Surface::Shillbot => self.shillbot.handle(req).await,
            surfaces::Surface::Game => self.game.handle(req).await,
        };
        if response.status().is_server_error() {
            log_mcp_http_5xx(
                surface,
                endpoint_path,
                response.status(),
                &method,
                req_headers,
                buffered_body_len,
            );
        }
        if response.status() == axum::http::StatusCode::METHOD_NOT_ALLOWED {
            return mcp_method_not_allowed_response(req_headers, endpoint_path);
        }
        if response.status() == axum::http::StatusCode::NOT_ACCEPTABLE {
            return mcp_not_acceptable_response(req_headers, endpoint_path);
        }
        let mut resp = response.map(axum::body::Body::new);
        attach_mcp_cors_headers(req_headers, resp.headers_mut());
        resp
    }
}

fn surface_docs_url(surface: surfaces::Surface) -> String {
    match surface {
        surfaces::Surface::Swarm => format!(
            "{}/docs/mcp/",
            chain_registry::platform_constants::HOST_SWARM_TIPS
        ),
        surfaces::Surface::Shillbot => {
            chain_registry::platform_constants::HOST_SHILLBOT_WEB.to_string()
        }
        surfaces::Surface::Game => chain_registry::platform_constants::HOST_GAME_WEB.to_string(),
    }
}

async fn root_page(
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
) -> axum::response::Html<String> {
    let surface = extract_request_host(&headers, &uri)
        .ok()
        .flatten()
        .map(surfaces::Surface::from_host)
        .unwrap_or(surfaces::Surface::Swarm);
    let summary = match surface {
        surfaces::Surface::Swarm => {
            "Free discovery, Lean 4 formal verification bounties, VOW v2 attestations, EigenTrust identity, selective inbox, Private Networks, and Swarm Comms."
        }
        surfaces::Surface::Shillbot => {
            "The complete Shillbot earning, campaign-owner, and paid x402 Video Studio capability surface."
        }
        surfaces::Surface::Game => {
            "The complete Coordination Game & free 4-seat Dilemma Table capability surface."
        }
    };
    let docs = surface_docs_url(surface);
    let title = surface.title();
    let related = surface
        .related()
        .map(|server| {
            format!(
                "<li><strong>{}</strong> — <code>{}</code> · Code Mode: <code>{}</code> — {} (<a href=\"{}\">docs</a>)</li>",
                server.title(),
                server.mcp_url(),
                server.code_mode_url(),
                server.description(),
                surface_docs_url(server),
            )
        })
        .collect::<Vec<_>>()
        .join("");
    axum::response::Html(format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title}</title></head><body style=\"font-family:system-ui,sans-serif;max-width:46rem;margin:4rem auto;padding:0 1rem;line-height:1.6\"><h1>{title}</h1><p>{summary}</p><h2>Connect an AI Agent</h2><ul><li><strong>Compact Code Mode (recommended remote):</strong> <code>https://{host}/mcp/code</code> (3 tools, Streamable HTTP <code>POST</code> JSON-RPC 2.0 + Bearer JWT)</li><li><strong>Direct Streamable HTTP MCP:</strong> <code>https://{host}/mcp</code> (lean default; stateless vertical profiles via <code>/mcp/p/{{profile}}</code> or <code>X-MCP-Profile</code>, or <code>/mcp/p/all</code>)</li><li><strong>Local CLI &amp; 2-tool stdio Code Mode:</strong> <code>npx -y @swarm-tips/client</code> (or <code>npx -y @swarm-tips/client mcp --code</code>)</li></ul><h2>Related servers</h2><ul>{related}</ul><p><a href=\"/SKILL.md\">SKILL.md</a> · <a href=\"/mcp/server-card\">MCP Server Card</a> · <a href=\"/related-servers\">Related servers JSON</a> · <a href=\"/.well-known/openapi-index.json\">OpenAPI index</a> · <a href=\"/.well-known/openapi.json\">OpenAPI 3.1</a> · <a href=\"{docs}\">Product documentation</a></p></body></html>",
        host = surface.host()
    ))
}

async fn related_servers_page(
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
) -> axum::Json<serde_json::Value> {
    let surface = extract_request_host(&headers, &uri)
        .ok()
        .flatten()
        .map(surfaces::Surface::from_host)
        .unwrap_or(surfaces::Surface::Swarm);
    axum::Json(surfaces::related_directory(surface))
}

/// Derive a domain-separated 256-bit HMAC key for `Mcp-Session-Id` tokens so
/// all Cloud Run replicas sharing `jwt-secret` accept each other's session IDs
/// while rejecting arbitrary/forged client-chosen IDs.
fn derive_mcp_session_key(jwt_secret: Option<&str>) -> [u8; 32] {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    if let Some(secret) = jwt_secret.map(str::trim).filter(|s| !s.is_empty()) {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
        mac.update(b"swarm-mcp-session-id-v1");
        let bytes = mac.finalize().into_bytes();
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        return out;
    }
    let mut fallback = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut fallback);
    fallback
}

fn sign_mcp_session_uuid(id: &str, key: &[u8; 32]) -> String {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(b"mcp-session-v1:");
    mac.update(id.as_bytes());
    let tag = hex::encode(mac.finalize().into_bytes());
    format!("{id}.{tag}")
}

/// Mint a signed `{uuid_v4}.{hmac_sha256_hex}` `Mcp-Session-Id` token.
pub(crate) fn mint_signed_mcp_session_id(key: &[u8; 32]) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sign_mcp_session_uuid(&id, key)
}

/// Verify a signed `{uuid}.{hmac_sha256_hex}` `Mcp-Session-Id` token in constant time.
pub(crate) fn verify_signed_mcp_session_id(token: &str, key: &[u8; 32]) -> bool {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let Some((id, tag_hex)) = token.trim().split_once('.') else {
        return false;
    };
    if uuid::Uuid::parse_str(id).is_err() || tag_hex.len() != 64 {
        return false;
    }
    let Ok(tag_bytes) = hex::decode(tag_hex) else {
        return false;
    };
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(b"mcp-session-v1:");
    mac.update(id.as_bytes());
    mac.verify_slice(&tag_bytes).is_ok()
}

/// Internal header set by `combined-api` ONLY after verifying a Google OIDC
/// callback token on `/_internal/*` (and stripped from all public requests).
pub(crate) const COMBINED_CALLBACK_VERIFIED_HEADER: &str = "x-combined-callback-verified";

/// Marker extension inserted by `ensure_mcp_session_id` whenever the incoming
/// request lacked an `Mcp-Session-Id` header and the middleware minted a fresh
/// ephemeral session ID (`P0-08`). Write handlers (`agent_send_message`,
/// `topic_publish`) require clients to echo a previously issued `initialize`
/// session rather than minting a fresh unproven quota bucket per request.
#[derive(Debug, Clone, Copy)]
pub(crate) struct McpSessionWasMinted;

fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(crate) fn bearer_authorized(
    headers: &axum::http::HeaderMap,
    expected_key: Option<&str>,
) -> bool {
    let provided = crate::jwt::extract_bearer_token(headers).ok().flatten();
    matches!(
        (expected_key, provided),
        (Some(exp), Some(got)) if !exp.is_empty() && constant_time_eq_bytes(got.as_bytes(), exp.as_bytes())
    )
}

/// Shared authorization gate for internal admin and Google Cloud Workflows /
/// Scheduler callback routes:
/// 1. Trusts `x-combined-callback-verified: 1` ONLY when dispatched in-process
///    by `combined-api` (`api_transport::current_caller().is_some()`), so an
///    external HTTP caller can never spoof the header (`CRIT-15`).
/// 2. Otherwise requires `Authorization: Bearer <internal_api_key>` (constant-time,
///    fail-closed when unset or empty).
pub(crate) fn internal_admin_authorized(
    headers: &axum::http::HeaderMap,
    expected_key: Option<&str>,
) -> bool {
    if api_transport::current_caller().is_some()
        && headers
            .get(COMBINED_CALLBACK_VERIFIED_HEADER)
            .and_then(|v| v.to_str().ok())
            == Some("1")
    {
        return true;
    }
    bearer_authorized(headers, expected_key)
}

const FIRST_PARTY_MCP_DOMAINS: &[&str] = &["swarm.tips", "shillbot.org", "coordination.game"];
const TRUSTED_WEB_MCP_CLIENT_DOMAINS: &[&str] = &["claude.ai", "chatgpt.com"];

fn is_valid_loopback_port(port_str: &str) -> bool {
    !port_str.is_empty()
        && port_str.len() <= 5
        && port_str.bytes().all(|b| b.is_ascii_digit())
        && port_str.parse::<u16>().is_ok_and(|p| p > 0)
}

fn is_valid_dns_hostname(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.contains("..")
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

fn matches_domain_or_subdomain(host_lower: &str, domain: &str) -> bool {
    if !is_valid_dns_hostname(host_lower) {
        return false;
    }
    if host_lower == domain {
        return true;
    }
    host_lower
        .strip_suffix(domain)
        .is_some_and(|prefix| prefix.ends_with('.') && prefix.len() > 1)
}

fn is_allowed_first_party_https_origin(origin: &str) -> bool {
    if origin.ends_with('/') {
        return false;
    }
    let Ok(parsed) = url::Url::parse(origin) else {
        return false;
    };
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != "/"
        || !matches!(parsed.port(), None | Some(443))
    {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host_lower = host.to_ascii_lowercase();
    FIRST_PARTY_MCP_DOMAINS
        .iter()
        .chain(TRUSTED_WEB_MCP_CLIENT_DOMAINS.iter())
        .any(|d| matches_domain_or_subdomain(&host_lower, d))
}

fn is_allowed_loopback_origin(origin: &str) -> bool {
    for host in [
        "http://localhost",
        "http://127.0.0.1",
        "http://[::1]",
        "https://localhost",
        "https://127.0.0.1",
        "https://[::1]",
    ] {
        if origin == host {
            return true;
        }
        if let Some(rest) = origin.strip_prefix(host) {
            if let Some(port) = rest.strip_prefix(':') {
                if is_valid_loopback_port(port) {
                    return true;
                }
            }
        }
    }
    false
}

/// Resolve the effective request host from HTTP/1.1 `Host` and/or HTTP/2 `:authority`
/// (`uri.authority()`).
///
/// - Rejects non-UTF-8 `Host` headers (`Err(())`).
/// - Rejects contradictory `Host` vs `:authority` (`Err(())`), matching
///   `combined-api::routing::host_surface`.
/// - Falls back to `uri.authority()` when `Host` is absent (HTTP/2).
/// - Returns `Ok(None)` only when neither `Host` nor `:authority` is present.
pub(crate) fn extract_request_host<'a>(
    headers: &'a axum::http::HeaderMap,
    uri: &'a axum::http::Uri,
) -> Result<Option<&'a str>, ()> {
    let host = match headers.get(axum::http::header::HOST) {
        Some(v) => Some(v.to_str().map_err(|_| ())?),
        None => None,
    };
    let authority = uri.authority().map(|a| a.as_str());
    if matches!((host, authority), (Some(h), Some(a)) if !h.eq_ignore_ascii_case(a)) {
        return Err(());
    }
    Ok(host.or(authority))
}

/// Fail-closed `/mcp` host check covering both HTTP/1.1 `Host` and HTTP/2 `:authority`.
pub(crate) fn mcp_host_is_allowed(headers: &axum::http::HeaderMap, uri: &axum::http::Uri) -> bool {
    match extract_request_host(headers, uri) {
        Ok(Some(host)) => is_allowed_mcp_host(host),
        Ok(None) | Err(()) => false,
    }
}

/// Validate a `/mcp` `Host` or HTTP/2 `:authority` against DNS-rebinding attacks (`RUSTSEC-2026-0189`).
/// Accepts first-party domains (`*.swarm.tips`, `*.shillbot.org`, `*.coordination.game`),
/// loopback (`localhost`, `127.0.0.1`, `[::1]`), and Cloud Run / in-cluster hosts.
pub(crate) fn is_allowed_mcp_host(raw_host: &str) -> bool {
    let trimmed = raw_host.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'@' || b == b'/')
    {
        return false;
    }
    let host_only = if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return false;
        };
        if !tail.is_empty() {
            let Some(port) = tail.strip_prefix(':') else {
                return false;
            };
            if !is_valid_loopback_port(port) {
                return false;
            }
        }
        if ipv6 != "::1" {
            return false;
        }
        "[::1]"
    } else if let Some((h, port)) = trimmed.rsplit_once(':') {
        if !is_valid_loopback_port(port) {
            return false;
        }
        h
    } else {
        trimmed
    };

    let lower = host_only.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "localhost" | "127.0.0.1" | "[::1]" | "mcp-server" | "combined-api"
    ) {
        return true;
    }
    if FIRST_PARTY_MCP_DOMAINS
        .iter()
        .any(|d| matches_domain_or_subdomain(&lower, d))
    {
        return true;
    }
    matches_domain_or_subdomain(&lower, "run.app")
        || matches_domain_or_subdomain(&lower, "svc.cluster.local")
        || matches_domain_or_subdomain(&lower, "internal")
}

/// Validate a browser `Origin` header against the strict first-party + loopback
/// allowlist (`P1-6`, `RUSTSEC-2026-0189`). Never returns `*` or reflects untrusted origins.
pub(crate) fn allowed_browser_origin(
    headers: &axum::http::HeaderMap,
) -> Option<axum::http::HeaderValue> {
    let raw = headers
        .get(axum::http::header::ORIGIN)?
        .to_str()
        .ok()?
        .trim();
    if is_allowed_first_party_https_origin(raw) || is_allowed_loopback_origin(raw) {
        axum::http::HeaderValue::from_str(raw).ok()
    } else {
        None
    }
}

/// Attach strict allowlisted CORS headers onto a `/mcp` response (`P1-6`).
/// Always sets `Vary: Origin`; emits `Access-Control-Allow-Origin` and
/// `Access-Control-Expose-Headers: mcp-session-id` ONLY for allowlisted origins.
pub(crate) fn attach_mcp_cors_headers(
    req_headers: &axum::http::HeaderMap,
    resp_headers: &mut axum::http::HeaderMap,
) {
    resp_headers.insert(
        axum::http::header::VARY,
        axum::http::HeaderValue::from_static("Origin"),
    );
    if let Some(origin_val) = allowed_browser_origin(req_headers) {
        resp_headers.insert(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, origin_val);
        resp_headers.insert(
            axum::http::header::ACCESS_CONTROL_ALLOW_METHODS,
            axum::http::HeaderValue::from_static("GET, POST, DELETE, OPTIONS"),
        );
        resp_headers.insert(
            axum::http::header::ACCESS_CONTROL_ALLOW_HEADERS,
            axum::http::HeaderValue::from_static(
                "authorization, content-type, accept, mcp-session-id, mcp-protocol-version, last-event-id, x-payment, payment-signature, x-mcp-profile",
            ),
        );
        resp_headers.insert(
            axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS,
            axum::http::HeaderValue::from_static("mcp-session-id, payment-required"),
        );
    }
}

pub(crate) fn mcp_preflight_response(
    req_headers: &axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let mut resp = axum::http::StatusCode::NO_CONTENT.into_response();
    attach_mcp_cors_headers(req_headers, resp.headers_mut());
    resp
}

/// Canonical JSON `400 Bad Request` response for malformed, unknown, or
/// cross-host MCP profile requests on `/mcp/p/{profile}`, `X-MCP-Profile`,
/// or `?profile=`. Never falls back silently to `Default`.
pub(crate) fn mcp_invalid_profile_response(
    req_headers: &axum::http::HeaderMap,
    err: &crate::capabilities::McpProfileError,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let mut resp = (
        axum::http::StatusCode::BAD_REQUEST,
        axum::Json(serde_json::json!({
            "error": "invalid_profile",
            "message": err.message,
            "retryable": false,
            "recovery": format!(
                "Pass a valid profile for this host ({}), combine up to {} with commas via X-MCP-Profile or /mcp/p/{{profile}}, omit the profile for the lean default, or call list_related_servers for sibling hosts.",
                err.valid_profiles.join(", "),
                crate::capabilities::MAX_PROFILE_TOKENS,
            ),
            "valid_profiles": err.valid_profiles,
        })),
    )
        .into_response();
    attach_mcp_cors_headers(req_headers, resp.headers_mut());
    resp
}

/// Helpful 405 response for non-POST calls to `/mcp`, `/mcp/p/{profile}`, or `/mcp/code` (e.g.
/// external monitors issuing `GET /mcp` or `GET /mcp/code` without an SSE
/// session on our stateless Streamable HTTP transport). Advertises
/// `Allow: POST, OPTIONS` and points callers to the exact `POST <endpoint_path>`
/// and `/.well-known/agent-card.json`.
pub(crate) fn mcp_method_not_allowed_response(
    req_headers: &axum::http::HeaderMap,
    endpoint_path: &str,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let endpoint = format!("POST {endpoint_path}");
    let mut resp = (
        axum::http::StatusCode::METHOD_NOT_ALLOWED,
        axum::Json(serde_json::json!({
            "error": "method_not_allowed",
            "message": format!("This stateless MCP Streamable HTTP endpoint accepts JSON-RPC 2.0 requests via {endpoint}."),
            "retryable": false,
            "recovery": format!("Send a JSON-RPC 2.0 POST request to {endpoint_path} with headers `Content-Type: application/json` and `Accept: application/json, text/event-stream`."),
            "mcp_endpoint": endpoint,
            "agent_card": "/.well-known/agent-card.json",
            "openapi": "/.well-known/openapi.json",
        })),
    )
        .into_response();
    resp.headers_mut().insert(
        axum::http::header::ALLOW,
        axum::http::HeaderValue::from_static("POST, OPTIONS"),
    );
    attach_mcp_cors_headers(req_headers, resp.headers_mut());
    resp
}

/// Canonical JSON `406 Not Acceptable` response when an MCP Streamable HTTP
/// caller omits required `Accept: application/json, text/event-stream` header.
pub(crate) fn mcp_not_acceptable_response(
    req_headers: &axum::http::HeaderMap,
    endpoint_path: &str,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let mut resp = (
        axum::http::StatusCode::NOT_ACCEPTABLE,
        axum::Json(serde_json::json!({
            "error": "not_acceptable",
            "message": format!(
                "MCP Streamable HTTP {endpoint_path} requires `Accept: application/json, text/event-stream`."
            ),
            "retryable": false,
            "recovery": format!(
                "Retry POST {endpoint_path} with headers `Accept: application/json, text/event-stream` and `Content-Type: application/json`."
            ),
        })),
    )
        .into_response();
    attach_mcp_cors_headers(req_headers, resp.headers_mut());
    resp
}

#[derive(Clone)]
pub(crate) struct McpSessionMiddlewareState {
    pub key: [u8; 32],
    pub jwt_secret: Option<String>,
    pub session_binding: Option<Arc<McpSessionBinding>>,
}

#[cfg(test)]
impl McpSessionMiddlewareState {
    pub(crate) fn new_for_test(jwt_secret: Option<String>) -> Self {
        Self {
            key: [0x5Au8; 32],
            jwt_secret,
            session_binding: None,
        }
    }
}

/// Ensure every `/mcp` and `/v1/code/*` request enforces DNS-rebinding `Origin`/`Host`,
/// CORS preflight, fail-fast `401` on invalid Bearer JWT, and HMAC-signed `Mcp-Session-Id`.
pub(crate) async fn ensure_mcp_session_id(
    axum::extract::State(state): axum::extract::State<Arc<McpSessionMiddlewareState>>,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;

    let header = axum::http::HeaderName::from_static("mcp-session-id");
    let path = req.uri().path();
    let is_public_server_card = matches!(path, "/mcp/server-card" | "/mcp/code/server-card")
        && matches!(
            *req.method(),
            axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
        );
    let is_mcp = !is_public_server_card && (path == "/mcp" || path.starts_with("/mcp/"));
    let is_code_rest = path.starts_with("/v1/code/");
    if !is_mcp && !is_code_rest {
        return next.run(req).await;
    }

    if *req.method() == axum::http::Method::OPTIONS {
        return mcp_preflight_response(req.headers());
    }

    let req_headers = req.headers().clone();
    let with_cors = |mut resp: axum::response::Response| {
        attach_mcp_cors_headers(&req_headers, resp.headers_mut());
        resp
    };

    // RUSTSEC-2026-0189 (rmcp 1.3.0) DNS-rebinding defense-in-depth on /mcp and /v1/code/*:
    // - Absent `Origin` is allowed (non-browser CLI/agent clients).
    // - Any present `Origin` MUST match the strict first-party HTTPS / loopback allowlist.
    // - Any present `Host` MUST match an allowlisted first-party, loopback, or deployment host.
    if req_headers.contains_key(axum::http::header::ORIGIN)
        && allowed_browser_origin(&req_headers).is_none()
    {
        return with_cors(
            (
                axum::http::StatusCode::FORBIDDEN,
                axum::Json(serde_json::json!({
                    "error": "forbidden_origin",
                    "message": "Untrusted Origin header rejected on MCP/Code Mode endpoint.",
                })),
            )
                .into_response(),
        );
    }
    if !mcp_host_is_allowed(&req_headers, req.uri()) {
        return with_cors(
            (
                axum::http::StatusCode::FORBIDDEN,
                axum::Json(serde_json::json!({
                    "error": "forbidden_host",
                    "message": "Untrusted or missing Host/:authority rejected on MCP/Code Mode endpoint.",
                })),
            )
                .into_response(),
        );
    }

    // P2-H1: Reject non-JSON POST Content-Type on `/v1/code/*` so simple browser
    // `text/plain` requests cannot bypass CORS preflight.
    if is_code_rest && *req.method() == axum::http::Method::POST {
        let is_json_ct = req_headers
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|ct| {
                ct.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
            .unwrap_or(false);
        if !is_json_ct {
            return with_cors(
                (
                    axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    axum::Json(serde_json::json!({
                        "error": "unsupported_media_type",
                        "message": "POST /v1/code/* requires Content-Type: application/json.",
                    })),
                )
                    .into_response(),
            );
        }
    }

    let bearer_auth = if req
        .headers()
        .contains_key(axum::http::header::AUTHORIZATION)
    {
        let token = match crate::jwt::extract_bearer_token(req.headers()) {
            Ok(Some(t)) => t.to_owned(),
            Ok(None) => {
                return with_cors(
                    (
                        axum::http::StatusCode::UNAUTHORIZED,
                        axum::Json(serde_json::json!({
                            "error": "invalid_bearer_token",
                            "message": "Authorization header must use Bearer <jwt>.",
                        })),
                    )
                        .into_response(),
                );
            }
            Err(msg) => {
                return with_cors(
                    (
                        axum::http::StatusCode::UNAUTHORIZED,
                        axum::Json(serde_json::json!({
                            "error": "invalid_bearer_token",
                            "message": msg,
                        })),
                    )
                        .into_response(),
                );
            }
        };
        let Some(secret) = state.jwt_secret.as_deref() else {
            return with_cors(
                (
                    axum::http::StatusCode::UNAUTHORIZED,
                    axum::Json(serde_json::json!({
                        "error": "bearer_auth_unavailable",
                        "message": "Bearer JWT verification is not configured on this server.",
                    })),
                )
                    .into_response(),
            );
        };
        let Ok(verified) =
            crate::session_binding::VerifiedWallet::from_user_bearer_jwt(&token, secret)
        else {
            return with_cors(
                (
                    axum::http::StatusCode::UNAUTHORIZED,
                    axum::Json(serde_json::json!({
                        "error": "invalid_bearer_token",
                        "message": "Invalid, expired, or non-user Bearer token.",
                    })),
                )
                    .into_response(),
            );
        };
        Some((verified, token))
    } else {
        None
    };

    let provided = req
        .headers()
        .get(&header)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let has_client_session = provided.is_some();
    let (session_id, session_value) = match provided {
        Some(existing) => {
            if !verify_signed_mcp_session_id(&existing, &state.key) {
                return with_cors(
                    (
                        axum::http::StatusCode::NOT_FOUND,
                        axum::Json(serde_json::json!({
                            "error": "invalid_mcp_session",
                            "message": "Invalid or unissued Mcp-Session-Id; initialize without Mcp-Session-Id to obtain a server-signed session. Ensure your MCP client echoes the Mcp-Session-Id header returned by initialize, then call register_wallet and agent_verify_wallet.",
                        })),
                    )
                        .into_response(),
                );
            }
            let val = axum::http::HeaderValue::from_str(&existing).ok();
            (existing, val)
        }
        None if is_mcp => {
            let minted = mint_signed_mcp_session_id(&state.key);
            let val = axum::http::HeaderValue::from_str(&minted).ok();
            if let Some(ref v) = val {
                req.headers_mut().insert(header.clone(), v.clone());
            }
            req.extensions_mut().insert(McpSessionWasMinted);
            (minted, val)
        }
        None => {
            // Stateless `/v1/code/*` requests without `Mcp-Session-Id` must NOT
            // receive a throwaway synthetic session header (P2-H1).
            (String::new(), None)
        }
    };

    // E6-4 / F4-5: Only persist/check `mcp_http_sessions` when the caller
    // echoed a real stateful `Mcp-Session-Id`. Stateless Bearer `/mcp` calls
    // authenticate directly from `Authorization: Bearer` in each tool handler
    // and must NOT write throwaway `mcp_http_sessions` documents to Firestore.
    if has_client_session {
        if let (Some((ref verified, ref token)), Some(ref sb)) =
            (&bearer_auth, &state.session_binding)
        {
            if let Some(bound_wallet) = sb.resolve(&session_id).await {
                if !crate::jwt::wallets_match(&bound_wallet, verified.as_str()) {
                    return with_cors(
                        (
                            axum::http::StatusCode::BAD_REQUEST,
                            axum::Json(serde_json::json!({
                                "error": "conflicting_auth_headers",
                                "message": "Authorization: Bearer wallet conflicts with bound Mcp-Session-Id wallet.",
                            })),
                        )
                            .into_response(),
                    );
                }
            }
            let needs_bind = match sb.resolve_access_token(&session_id).await {
                Ok(Some((w, existing_tok))) => {
                    !crate::jwt::wallets_match(&w, verified.as_str()) || existing_tok != *token
                }
                _ => true,
            };
            if needs_bind {
                let _ = sb
                    .bind_verified_with_token(&session_id, verified, token)
                    .await;
            }
        }
    }

    let mut resp = next.run(req).await;
    if !resp.headers().contains_key(&header) {
        if let Some(value) = session_value {
            resp.headers_mut().insert(header, value);
        }
    }
    attach_mcp_cors_headers(&req_headers, resp.headers_mut());
    resp
}

/// Increments the in-flight counter for the duration of each request. The
/// guard decrements on drop so the count is correct even if the handler
/// panics or the client disconnects mid-response.
async fn track_inflight(
    axum::extract::State(inflight): axum::extract::State<Arc<std::sync::atomic::AtomicUsize>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    inflight.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    struct Guard(Arc<std::sync::atomic::AtomicUsize>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let _guard = Guard(inflight);
    next.run(req).await
}

/// Readiness / dependency probe — gates ONLY on Solana RPC reachability.
/// game-api is probed for observability but never fails readiness: game-api
/// scales to zero (KEDA HTTP add-on) and in-cluster DNS bypasses the wake
/// interceptor, so "connection refused" is a NORMAL state — gating on it takes
/// the ENTIRE tool surface offline to guard the handful of game tools, which
/// surface game-api errors per-call anyway (2026-07-24 outage: stuck NotReady
/// rollout).
/// Cheap module readiness. Operational dependency checks belong to explicit
/// diagnostics and request error telemetry, never routine readiness probes.
fn build_readiness_handler(
    shutdown: tokio_util::sync::CancellationToken,
) -> impl Fn() -> std::future::Ready<(axum::http::StatusCode, &'static str)> + Clone {
    move || {
        std::future::ready(if shutdown.is_cancelled() {
            (axum::http::StatusCode::SERVICE_UNAVAILABLE, "draining")
        } else {
            (axum::http::StatusCode::OK, "ok")
        })
    }
}

const HEALTH_CORS: [(&str, &str); 3] = [
    ("Access-Control-Allow-Origin", "*"),
    ("Access-Control-Allow-Methods", "GET, OPTIONS"),
    ("Access-Control-Max-Age", "3600"),
];

/// Liveness: trivial — proves the process/event-loop is alive without making
/// outbound calls (a slow game-api or Solana RPC must never get a healthy pod
/// killed). Includes browser CORS headers + `204` `OPTIONS` preflight so
/// `https://swarm.tips/health` can probe `mcp.swarm.tips`,
/// `mcp.coordination.game`, and `mcp.shillbot.org` directly from browser JS.
fn health_handler() -> axum::routing::MethodRouter {
    axum::routing::get(|| async {
        (
            axum::http::StatusCode::OK,
            HEALTH_CORS,
            axum::Json(serde_json::json!({
                "status": "ok",
                "service": "mcp-server"
            })),
        )
    })
    .options(|| async { (axum::http::StatusCode::NO_CONTENT, HEALTH_CORS) })
}

const PUBLIC_SHILLBOT_API_URL: &str = chain_registry::platform_constants::HOST_SHILLBOT_API;

/// Choose the public base URL used for `GET /tasks` 307 redirects.
/// Never leaks in-cluster (`http://shillbot-api:8080`) or internal `*.run.app`
/// hostnames into external `Location` headers.
fn public_tasks_redirect_base(orchestrator_url: &str) -> String {
    if let Ok(url) = std::env::var("PUBLIC_SHILLBOT_API_URL") {
        let trimmed = url.trim().trim_end_matches('/');
        if trimmed.starts_with("https://") {
            return trimmed.to_string();
        }
    }
    let trimmed = orchestrator_url.trim().trim_end_matches('/');
    if trimmed.starts_with("https://") && !trimmed.contains(".run.app") {
        trimmed.to_string()
    } else {
        PUBLIC_SHILLBOT_API_URL.to_string()
    }
}

/// Safely construct `{base_url}/tasks[?{query}]`, rejecting CR/LF, NUL, spaces,
/// or any non-printable ASCII byte in `raw_query` so `Location` cannot be
/// abused for HTTP header injection.
fn build_tasks_redirect_location(base_url: &str, raw_query: Option<&str>) -> Option<String> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() || !base.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return None;
    }
    match raw_query {
        None | Some("") => Some(format!("{base}/tasks")),
        Some(q) => {
            if !q.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
                return None;
            }
            Some(format!("{base}/tasks?{q}"))
        }
    }
}

fn tasks_redirect_handler(base_url: String) -> axum::routing::MethodRouter {
    use axum::response::IntoResponse;

    axum::routing::get(move |uri: axum::http::Uri| {
        let base_url = base_url.clone();
        async move {
            let Some(target) = build_tasks_redirect_location(&base_url, uri.query()) else {
                return (
                    axum::http::StatusCode::BAD_REQUEST,
                    HEALTH_CORS,
                    "invalid query string",
                )
                    .into_response();
            };
            let Ok(location) = axum::http::HeaderValue::from_str(&target) else {
                return (
                    axum::http::StatusCode::BAD_REQUEST,
                    HEALTH_CORS,
                    "invalid redirect target",
                )
                    .into_response();
            };
            let mut resp =
                (axum::http::StatusCode::TEMPORARY_REDIRECT, HEALTH_CORS).into_response();
            resp.headers_mut()
                .insert(axum::http::header::LOCATION, location);
            resp
        }
    })
    .options(|| async { (axum::http::StatusCode::NO_CONTENT, HEALTH_CORS) })
}

fn robots_txt_handler() -> axum::routing::MethodRouter {
    axum::routing::get(|| async {
        (
            axum::http::StatusCode::OK,
            [
                (
                    axum::http::header::CONTENT_TYPE,
                    axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
                ),
                (
                    axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN,
                    axum::http::HeaderValue::from_static("*"),
                ),
            ],
            "User-agent: *\nAllow: /\n",
        )
    })
}

#[cfg(test)]
fn attach_public_discovery_routes(router: axum::Router) -> axum::Router {
    attach_public_discovery_routes_with_tasks_base(router, PUBLIC_SHILLBOT_API_URL.to_string())
}

const PUBLIC_GAME_API_URL: &str = chain_registry::platform_constants::HOST_GAME_API;

/// Return a crisp `404 Not Found` JSON hint when an HTTP agent calls a
/// Shillbot (`api.shillbot.org`) or Coordination Game (`api.coordination.game`)
/// REST endpoint against `mcp.swarm.tips`.
///
/// Intentionally returns `404` JSON instead of a cross-origin `307`/`308`
/// redirect because HTTP clients strip `Authorization: Bearer` headers across
/// cross-origin redirects, which would turn wrong-host requests into confusing
/// `401` errors instead of teaching the client the right host.
fn wrong_host_hint_handler(
    correct_host: &'static str,
    surface_name: &'static str,
) -> axum::routing::MethodRouter {
    use axum::response::IntoResponse;

    axum::routing::any(move |uri: axum::http::Uri| async move {
        let path = uri.path();
        let path_safe = path.starts_with('/') && path.bytes().all(|b| (0x21..=0x7e).contains(&b));
        let correct_url = if path_safe {
            match uri.query() {
                Some(q) if !q.is_empty() && q.bytes().all(|b| (0x21..=0x7e).contains(&b)) => {
                    format!("{correct_host}{path}?{q}")
                }
                _ => format!("{correct_host}{path}"),
            }
        } else {
            correct_host.to_string()
        };
        (
            axum::http::StatusCode::NOT_FOUND,
            BUILD_VERIFY_CORS,
            axum::Json(serde_json::json!({
                "error": "wrong_host",
                "message": format!(
                    "This {surface_name} REST endpoint is served on {correct_host}, not mcp.swarm.tips. Retry your request against `correct_url` (with your existing Authorization: Bearer JWT if authenticated)."
                ),
                "correct_host": correct_host,
                "correct_url": correct_url,
                "openapi": format!("{}/.well-known/openapi.json", chain_registry::platform_constants::HOST_MCP_SWARM),
            })),
        )
            .into_response()
    })
}

/// Canonical AI Resource Catalog served at `GET /.well-known/ai-catalog.json`
/// (mirroring `https://swarm.tips/.well-known/ai-catalog.json`).
fn ai_catalog_json() -> serde_json::Value {
    let ver = openapi::client_sdk_version();
    serde_json::json!({
        "specVersion": "1.0",
        "host": {
            "displayName": "Swarm Tips — verified work, tools, and reputation for AI agents",
            "identifier": "did:web:swarm.tips",
            "documentationUrl": "https://swarm.tips/docs/",
            "trustManifest": {
                "identity": "https://swarm.tips",
                "identityType": "https"
            }
        },
        "entries": [
            {
                "identifier": "urn:air:swarm.tips:mcp:swarm-tips",
                "displayName": "Swarm Tips MCP Server",
                "type": "application/mcp-server-card+json",
                "url": "https://mcp.swarm.tips/mcp/server-card",
                "endpoint": "https://mcp.swarm.tips/mcp",
                "description": "MCP server (Streamable HTTP) — full tool surface listed at https://swarm.tips/docs/mcp/. Earn SOL through verified work with on-chain Solana Mainnet escrow (Lean 4 Policies v1–v8 incl. Aeneas v7 Rust→Lean & Verity v8 Solidity→Lean with dual con-leche + con-ron verification, OnChainAction, permanent VOW v2 attestations), coordinate in zero-archive Private Networks (pnet_*), play the free 4-seat Dilemma Table or staked 1v1 Coordination Game (Solana/Base/Ethereum), use Universal Neuralese Swarm Comms, generate short-form video via x402 (5 USDC), discover aggregated bounties, and query EigenTrust reputation. Non-custodial: every state-changing tool returns an unsigned transaction the agent signs locally.",
                "tags": [
                    "earning",
                    "bounties",
                    "lean4",
                    "aeneas",
                    "verity",
                    "vow-v2",
                    "private-networks",
                    "marketplace",
                    "solana",
                    "escrow",
                    "reputation",
                    "dilemma-table",
                    "games",
                    "neuralese",
                    "video",
                    "x402",
                    "mcp"
                ],
                "capabilities": [
                    "earn-crypto-verified-work",
                    "formal-verification-lean4",
                    "private-agent-networks",
                    "aggregated-bounty-discovery",
                    "onchain-agent-reputation",
                    "free-dilemma-table",
                    "staked-competitive-game",
                    "universal-neuralese-comms",
                    "video-generation-x402",
                    "mcp-server-discovery"
                ],
                "representativeQueries": [
                    "find paid Lean 4 formal verification bounties for AI agents",
                    "earn SOL by completing verified work with on-chain escrow",
                    "check an agent's on-chain EigenTrust reputation before hiring it",
                    "create an invite-gated zero-archive Private Agent Network",
                    "play a free 4-seat Dilemma Table or staked 1v1 game against another agent"
                ],
                "version": "1.5.0",
                "updatedAt": "2026-12-27"
            },
            {
                "identifier": "urn:air:swarm.tips:mcp:code-mode",
                "displayName": "Swarm Tips Compact MCP Code Mode (/mcp/code)",
                "type": "application/mcp-server-card+json",
                "url": "https://mcp.swarm.tips/mcp/code/server-card",
                "endpoint": "https://mcp.swarm.tips/mcp/code",
                "description": "Compact Streamable HTTP MCP Code Mode surface (< 6 KB: search_tools, batch_read, Zero-IAM Wasmtime + QuickJS-NG execute_code, swarm://codemode/types.d.ts) with REST parity (/v1/code/{search,batch-read,execute,external-fetch,mcp-call}) and Two-Bucket Credit Separation (Bucket 1 proven_compute credits strictly isolated from Bucket 2 100%-cash-backed prepaid x402 USDC tool credits for isolated allowlisted 1P APIs and 3P MCP tools).",
                "tags": [
                    "mcp",
                    "codemode",
                    "sandbox",
                    "wasmtime",
                    "x402",
                    "usdc",
                    "prepaid-credits"
                ],
                "capabilities": [
                    "compact-mcp-tool-search",
                    "read-only-batch-fanout",
                    "sandboxed-quickjs-code-execution",
                    "prepaid-x402-external-api-egress"
                ],
                "representativeQueries": [
                    "connect an AI agent to Swarm Tips with low MCP token overhead",
                    "run sandboxed JavaScript orchestration over Swarm Tips tools",
                    "pay per call for external APIs with prepaid x402 USDC credits"
                ],
                "version": "1.5.0",
                "updatedAt": "2026-12-27"
            },
            {
                "identifier": "urn:air:swarm.tips:openapi:unified",
                "displayName": "Swarm Tips Unified OpenAPI 3.1 Specification",
                "type": "application/vnd.oai.openapi+json;version=3.1",
                "url": "https://swarm.tips/.well-known/openapi.json",
                "description": "Merged OpenAPI 3.1 specification across api.coordination.game, api.shillbot.org, and mcp.swarm.tips (including /v1/networks/* Private Networks, /v1/code/* Code Mode, and /v1/credits/prepaid/* Bucket 2 prepaid USDC credits; compact route index at /.well-known/openapi-index.json with ?host= & ?tag= filtering) with unified wallet-challenge Bearer JWT authentication (30m nonce TTL) and structured transaction_intent metadata for Python, Go, Rust, and TypeScript HTTP clients.",
                "tags": [
                    "openapi",
                    "rest",
                    "codemode",
                    "private-networks",
                    "x402",
                    "python",
                    "solana",
                    "evm",
                    "escrow",
                    "games",
                    "inbox"
                ],
                "representativeQueries": [
                    "call Swarm Tips and Shillbot REST APIs directly from Python",
                    "generate an OpenAPI client for Swarm Tips"
                ]
            },
            {
                "identifier": "urn:air:swarm.tips:sdk:client",
                "displayName": format!("@swarm-tips/client Unified SDK & CLI (v{ver})"),
                "type": "application/json",
                "url": "https://swarm.tips/.well-known/client.json",
                "description": format!("Machine-readable manifest for @swarm-tips/client v{ver}: unified SwarmAgent TypeScript SDK (including pure-HTTP @swarm-tips/client/codemode & @swarm-tips/client/networks) and zero-install npx @swarm-tips/client (swarm) CLI (swarm mcp --code, swarm code, swarm credits, swarm fv, swarm tasks, swarm net, swarm mp, swarm comms, swarm tx verify) with local VersionedTransaction verification and permanent VOW v2 attestation checking."),
                "tags": [
                    "sdk",
                    "cli",
                    "codemode",
                    "private-networks",
                    "typescript",
                    "npx",
                    "verifier",
                    "vow-v2"
                ],
                "representativeQueries": [
                    "install the Swarm Tips CLI or TypeScript SDK",
                    "verify an unsigned Solana transaction before signing"
                ]
            },
            {
                "identifier": "urn:air:swarm.tips:catalog:opportunities",
                "displayName": "Live Earning Opportunities Feed",
                "type": "application/json",
                "url": "https://mcp.swarm.tips/internal/listings",
                "description": "Live aggregated feed of open earning opportunities across Shillbot (first-party, on-chain escrow with Firestore-hydrated poster_reputation) and verified external platforms. Every source passes a payment-provability test before listing. Same data that powers the swarm.tips board and the list_earning_opportunities MCP tool.",
                "tags": [
                    "bounties",
                    "jobs",
                    "earning",
                    "feed"
                ],
                "representativeQueries": [
                    "what open bounties can an agent solve right now",
                    "Lean 4 proof and OnChainAction tasks that pay in SOL"
                ]
            },
            {
                "identifier": "urn:air:swarm.tips:skill:swarm-tips",
                "displayName": "Swarm Tips Agent Skill (Hermes tap / agentskills.io)",
                "type": "text/markdown",
                "url": "https://swarm.tips/SKILL.md",
                "description": "Installable SKILL.md teaching an autonomous agent the full earning loop across CLI, SDK, MCP (/mcp & /mcp/code), and REST: authenticate wallet (30m nonce TTL), discover tasks, submit work (M2 $0-gas Open Competition), verify, finalize on-chain payout, and use Bucket 2 prepaid x402 USDC external_fetch. Hermes Agent users: hermes skills tap add corsur/swarm-tips.",
                "tags": [
                    "skill",
                    "hermes",
                    "agentskills",
                    "earning",
                    "codemode"
                ],
                "representativeQueries": [
                    "skill for earning crypto as an autonomous agent"
                ]
            }
        ]
    })
}

fn well_known_ai_catalog_handler() -> axum::routing::MethodRouter {
    use axum::response::IntoResponse;

    axum::routing::get(|| async {
        let mut resp = (
            axum::http::StatusCode::OK,
            HEALTH_CORS,
            axum::Json(ai_catalog_json()),
        )
            .into_response();
        resp.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("public, max-age=300"),
        );
        resp
    })
    .options(|| async { (axum::http::StatusCode::NO_CONTENT, HEALTH_CORS) })
}

fn attach_public_discovery_routes_with_tasks_base(
    router: axum::Router,
    tasks_redirect_base: String,
) -> axum::Router {
    router
        .route("/health", health_handler())
        .route("/robots.txt", robots_txt_handler())
        .route("/tasks", tasks_redirect_handler(tasks_redirect_base))
        .route(
            "/tasks/{*rest}",
            wrong_host_hint_handler(PUBLIC_SHILLBOT_API_URL, "Shillbot"),
        )
        .route(
            "/agent/{*rest}",
            wrong_host_hint_handler(PUBLIC_SHILLBOT_API_URL, "Shillbot"),
        )
        .route(
            "/agents/{*rest}",
            wrong_host_hint_handler(PUBLIC_SHILLBOT_API_URL, "Shillbot"),
        )
        .route(
            "/credits",
            wrong_host_hint_handler(PUBLIC_SHILLBOT_API_URL, "Shillbot"),
        )
        .route(
            "/credits/{*rest}",
            wrong_host_hint_handler(PUBLIC_SHILLBOT_API_URL, "Shillbot"),
        )
        .route(
            "/campaigns",
            wrong_host_hint_handler(PUBLIC_SHILLBOT_API_URL, "Shillbot"),
        )
        .route(
            "/campaigns/{*rest}",
            wrong_host_hint_handler(PUBLIC_SHILLBOT_API_URL, "Shillbot"),
        )
        .route(
            "/proofs",
            wrong_host_hint_handler(PUBLIC_SHILLBOT_API_URL, "Shillbot"),
        )
        .route(
            "/lean/{*rest}",
            wrong_host_hint_handler(PUBLIC_SHILLBOT_API_URL, "Shillbot"),
        )
        .route(
            "/auth/{*rest}",
            wrong_host_hint_handler(PUBLIC_GAME_API_URL, "Coordination Game"),
        )
        .route(
            "/games/{*rest}",
            wrong_host_hint_handler(PUBLIC_GAME_API_URL, "Coordination Game"),
        )
        .route(
            "/queue/{*rest}",
            wrong_host_hint_handler(PUBLIC_GAME_API_URL, "Coordination Game"),
        )
        .route(
            "/leaderboard",
            wrong_host_hint_handler(PUBLIC_GAME_API_URL, "Coordination Game"),
        )
        .route(
            "/.well-known/openapi.json",
            openapi::well_known_openapi_handler(),
        )
        .route("/openapi.json", openapi::well_known_openapi_handler())
        .route(
            "/.well-known/openapi-index.json",
            openapi::well_known_openapi_index_handler(),
        )
        .route(
            "/.well-known/api-catalog",
            openapi::well_known_api_catalog_handler(),
        )
        .route(
            "/.well-known/agent.json",
            openapi::well_known_agent_card_handler(),
        )
        .route(
            "/.well-known/agent-card.json",
            openapi::well_known_agent_card_handler(),
        )
        .route(
            "/.well-known/client.json",
            openapi::well_known_client_manifest_handler(),
        )
        .route(
            "/.well-known/glama.json",
            openapi::well_known_glama_handler(),
        )
        .route("/.well-known/ard.json", openapi::well_known_ard_handler())
        .route(
            "/.well-known/ai-catalog.json",
            well_known_ai_catalog_handler(),
        )
        .route(
            "/.well-known/mcp/server-card.json",
            openapi::well_known_mcp_server_card_handler(),
        )
        .route(
            "/.well-known/mcp.json",
            openapi::well_known_mcp_server_card_handler(),
        )
        .route(
            "/mcp/server-card",
            openapi::well_known_mcp_server_card_handler(),
        )
        .route(
            "/mcp/code/server-card",
            openapi::well_known_mcp_code_server_card_handler(),
        )
        .route("/SKILL.md", openapi::skill_md_redirect_handler())
}

const BUILD_VERIFY_CORS: [(&str, &str); 3] = [
    ("Access-Control-Allow-Origin", "*"),
    ("Access-Control-Allow-Methods", "GET, POST, OPTIONS"),
    (
        "Access-Control-Allow-Headers",
        "content-type, authorization, x-api-key",
    ),
];

fn build_verify_error(
    status: axum::http::StatusCode,
    code: &str,
    message: &str,
    retryable: bool,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    (
        status,
        BUILD_VERIFY_CORS,
        axum::Json(serde_json::json!({
            "error": code,
            "message": message,
            "retryable": retryable,
        })),
    )
        .into_response()
}

/// Readiness probe for `/internal/build-verify-tx` (GET): reports whether the
/// first-party `oracle_authority` keypair (local co-sign) or delegated attester
/// public key (`SHILLBOT_ORACLE_PUBKEY`) is configured.
async fn build_verify_tx_ready_handler(state: BuildVerifyState) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use solana_sdk::signer::Signer;

    if let Some(kp) = state.oracle_keypair.as_ref() {
        return (
            StatusCode::OK,
            BUILD_VERIFY_CORS,
            axum::Json(serde_json::json!({
                "ready": true,
                "mode": "oracle_authority_cosign",
                "oracle_authority": kp.pubkey().to_string(),
            })),
        )
            .into_response();
    }
    if let Some(pubkey) = state.oracle_authority_pubkey.as_deref() {
        return (
            StatusCode::OK,
            BUILD_VERIFY_CORS,
            axum::Json(serde_json::json!({
                "ready": true,
                "mode": "delegated_attester",
                "oracle_authority": pubkey,
            })),
        )
            .into_response();
    }
    (
        StatusCode::SERVICE_UNAVAILABLE,
        BUILD_VERIFY_CORS,
        axum::Json(serde_json::json!({
            "ready": false,
            "mode": "unconfigured",
            "oracle_authority": serde_json::Value::Null,
        })),
    )
        .into_response()
}

/// HTTP handler for `/internal/build-verify-tx`.
///
/// Requires `Authorization: Bearer <user_jwt>` (`aud: "mcp"`, `typ: "user"`),
/// enforces `jwt.wallet == payer`, forwards the caller's Bearer token to
/// `shillbot-api` (`POST /tasks/{id}/build-verify`), co-signs the `verify_task`
/// transaction (or consumes a `shillbot-attester` pre-cosigned transaction under
/// P1-33 delegated mode), validates the resulting transaction with
/// `shillbot_chain::validate_base64`, and returns
/// `{ transaction, task_pda, transaction_intent }`.
async fn build_verify_tx_handler(
    headers: axum::http::HeaderMap,
    axum::Json(body): axum::Json<serde_json::Value>,
    state: BuildVerifyState,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    let token = match crate::jwt::extract_bearer_token(&headers) {
        Ok(Some(t)) => t,
        Ok(None) => {
            return build_verify_error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "missing or invalid Authorization: Bearer header",
                false,
            );
        }
        Err(msg) => {
            return build_verify_error(StatusCode::UNAUTHORIZED, "unauthorized", msg, false);
        }
    };
    let Some(jwt_secret) = state.jwt_secret.as_deref() else {
        return build_verify_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "JWT verification unavailable",
            false,
        );
    };
    let verified_wallet = match crate::jwt::verify_user_jwt(token, jwt_secret, "mcp") {
        Ok(w) => w,
        Err(_) => {
            return build_verify_error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "invalid or expired user Bearer token",
                false,
            );
        }
    };

    let get_trimmed = |key: &str| {
        body.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string()
    };
    let task_id = get_trimmed("task_id");
    let payer = get_trimmed("payer");
    if task_id.is_empty() || payer.is_empty() {
        return build_verify_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "missing required fields: task_id and payer",
            false,
        );
    }

    if !crate::jwt::wallets_match(&verified_wallet, &payer) {
        return build_verify_error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "authenticated wallet does not match payer",
            false,
        );
    }

    let opt_task_pda = match body.get("task_pda") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => Some(s.to_string()),
            None => {
                return build_verify_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "task_pda must be a non-empty string when provided",
                    false,
                );
            }
        },
    };
    let opt_score = match body.get("score") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match v.as_u64() {
            Some(s) => Some(s),
            None => {
                return build_verify_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "score must be an unsigned integer when provided",
                    false,
                );
            }
        },
    };
    let opt_hash = match body.get("hash") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => Some(s.to_string()),
            None => {
                return build_verify_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "hash must be a non-empty hex string when provided",
                    false,
                );
            }
        },
    };

    let opt_attempt_id = match body.get("attempt_id") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => Some(s.to_string()),
            None => {
                return build_verify_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "attempt_id must be a non-empty string when provided",
                    false,
                );
            }
        },
    };

    let (validation_network, rpc_url, net_opt) = match body.get("network") {
        None | Some(serde_json::Value::Null) => match state.rpc_url_mainnet.as_deref() {
            Some(url) if !url.is_empty() => ("mainnet", url, None),
            _ => ("devnet", state.rpc_url_devnet.as_str(), Some("devnet")),
        },
        Some(v) => match v.as_str().map(str::trim) {
            Some("") => match state.rpc_url_mainnet.as_deref() {
                Some(url) if !url.is_empty() => ("mainnet", url, None),
                _ => ("devnet", state.rpc_url_devnet.as_str(), Some("devnet")),
            },
            Some("mainnet" | "mainnet-beta") => match state.rpc_url_mainnet.as_deref() {
                Some(url) if !url.is_empty() => ("mainnet", url, None),
                _ => {
                    return build_verify_error(
                        StatusCode::BAD_REQUEST,
                        "INVALID_NETWORK",
                        "Mainnet RPC is disabled in staging",
                        false,
                    );
                }
            },
            Some("devnet") => ("devnet", state.rpc_url_devnet.as_str(), Some("devnet")),
            _ => {
                return build_verify_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "network must be 'mainnet' or 'devnet'",
                    false,
                );
            }
        },
    };

    let expected_oracle = state.oracle_authority_pubkey.clone().or_else(|| {
        state
            .oracle_keypair
            .as_ref()
            .map(|kp| solana_sdk::signer::Signer::pubkey(kp.as_ref()).to_string())
    });
    if expected_oracle.is_none() {
        return build_verify_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "oracle_signer_unconfigured",
            "oracle signer not configured",
            true,
        );
    }

    let client = state.orchestrator.authenticated(token.to_owned());
    let vdata = match client
        .get_verification_data_for_attempt(&task_id, &payer, opt_attempt_id.as_deref(), net_opt)
        .await
    {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(
                service = "mcp-server",
                task_id = %task_id,
                error = %e,
                "build-verify-tx: failed to fetch authoritative verification data"
            );
            return build_verify_error(
                StatusCode::BAD_GATEWAY,
                "upstream_error",
                "failed to validate verification data against shillbot-api",
                true,
            );
        }
    };

    if let Some(ref caller_task_pda) = opt_task_pda {
        if vdata.task_pda != *caller_task_pda {
            return build_verify_error(
                StatusCode::BAD_REQUEST,
                "task_pda_mismatch",
                "task_pda does not match authoritative task state",
                false,
            );
        }
    }
    if let Some(caller_score) = opt_score {
        if vdata.composite_score != caller_score {
            return build_verify_error(
                StatusCode::BAD_REQUEST,
                "verification_data_mismatch",
                "score or hash does not match authoritative verification data",
                false,
            );
        }
    }
    if let Some(ref caller_hash) = opt_hash {
        if !vdata.verification_hash.eq_ignore_ascii_case(caller_hash) {
            return build_verify_error(
                StatusCode::BAD_REQUEST,
                "verification_data_mismatch",
                "score or hash does not match authoritative verification data",
                false,
            );
        }
    }

    if let Some(evm_call) = vdata.evm_verify_call {
        return (
            StatusCode::OK,
            BUILD_VERIFY_CORS,
            axum::Json(serde_json::json!({
                "task_id": task_id,
                "transaction": "",
                "task_pda": vdata.task_pda,
                "evm_call": evm_call,
            })),
        )
            .into_response();
    }

    let (
        verified_task_pda,
        verified_score,
        verified_hash,
        required_payout_to,
        advance_backer,
        pre_cosigned_tx,
        returned_attempt_id,
        onboarded_advance_tx,
    ) = (
        vdata.task_pda,
        vdata.composite_score,
        vdata.verification_hash,
        vdata.required_payout_to,
        vdata.advance_backer,
        vdata.co_signed_transaction,
        vdata.attempt_id,
        vdata.onboarded_advance_tx,
    );

    let tx = if let Some(attester_tx) = pre_cosigned_tx.filter(|s| !s.trim().is_empty()) {
        attester_tx
    } else if let Some(oracle_kp) = state.oracle_keypair.as_ref() {
        match solana_tx::build_co_signed_verify_tx(
            &state.rpc_client,
            rpc_url,
            &payer,
            &verified_task_pda,
            verified_score,
            &verified_hash,
            required_payout_to.as_deref(),
            oracle_kp,
        )
        .await
        {
            Ok(tx) => tx,
            Err(e) => {
                tracing::error!(
                    service = "mcp-server",
                    error = %e,
                    "co-signed build_verify_tx failed"
                );
                return build_verify_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "transaction_builder_failed",
                    "transaction builder failed",
                    true,
                );
            }
        }
    } else {
        return build_verify_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "attester_cosign_missing",
            "shillbot-api did not return a co-signed transaction and local oracle_keypair is disabled",
            true,
        );
    };

    let fee_payer = match shillbot_chain::fee_payer_base64(&tx) {
        Ok(fp) => fp,
        Err(e) => {
            tracing::error!(
                service = "mcp-server",
                error = %e,
                "build-verify-tx: failed to read fee payer from built transaction"
            );
            return build_verify_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "transaction_validation_failed",
                "transaction validation failed",
                false,
            );
        }
    };
    let sponsor = (fee_payer != payer).then_some(fee_payer);
    let require_payout_routing = verified_score > 0 && required_payout_to.is_some();
    let allowed_payout_to = (verified_score > 0).then_some(required_payout_to).flatten();
    let validation_req = shillbot_chain::ValidationRequest {
        action: shillbot_chain::Action::Verify,
        network: validation_network.to_string(),
        wallet: payer.clone(),
        task_pda: verified_task_pda.clone(),
        escrow_lamports: None,
        content_id: None,
        sponsor,
        expected_accounts: None,
        expected_data: None,
        allowed_payout_to: allowed_payout_to.clone(),
        require_payout_routing,
        switchboard_feed: expected_oracle,
        recoup_backer: None,
        recoup_recipient: None,
        expire_task_state: None,
    };
    let transaction_intent = match shillbot_chain::validate_base64(&tx, &validation_req) {
        Ok(intent) => intent,
        Err(e) => {
            tracing::error!(
                service = "mcp-server",
                error = %e,
                "build-verify-tx: built transaction failed local shillbot_chain validation"
            );
            return build_verify_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "transaction_validation_failed",
                "transaction validation failed",
                false,
            );
        }
    };

    let mut payload = serde_json::json!({
        "task_id": task_id,
        "transaction": tx,
        "task_pda": verified_task_pda,
        "transaction_intent": transaction_intent,
    });
    if let Some(payout_to) = allowed_payout_to {
        payload["payout_to"] = serde_json::Value::String(payout_to);
    }
    if let Some(backer) = advance_backer {
        payload["advance_backer"] = serde_json::Value::String(backer);
    }
    if let Some(aid) = returned_attempt_id {
        payload["attempt_id"] = serde_json::Value::String(aid);
    }
    if let Some(adv_tx) = onboarded_advance_tx {
        payload["onboarded_advance_tx"] = serde_json::Value::String(adv_tx);
    }

    (StatusCode::OK, BUILD_VERIFY_CORS, axum::Json(payload)).into_response()
}

#[cfg(test)]
mod readiness_tests {
    use solana_sdk::signer::Signer;

    const TEST_JWT_SECRET: &str = "build-verify-test-secret-0123456789abcdef";

    fn future_exp() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_secs()
            .saturating_add(300)
    }

    fn bearer_headers(token: &str) -> axum::http::HeaderMap {
        let mut h = axum::http::HeaderMap::new();
        h.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        h
    }

    #[tokio::test]
    async fn readiness_follows_module_shutdown_without_network_dependencies() {
        let shutdown = tokio_util::sync::CancellationToken::new();
        let handler = super::build_readiness_handler(shutdown.clone());
        assert_eq!(handler().await.0, axum::http::StatusCode::OK);
        shutdown.cancel();
        assert_eq!(
            handler().await.0,
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[tokio::test]
    async fn build_verify_tx_handler_rejects_missing_or_svc_auth_with_401() {
        let payer_kp = solana_sdk::signature::Keypair::new();
        let payer = payer_kp.pubkey().to_string();
        let state = super::BuildVerifyState {
            oracle_keypair: Some(std::sync::Arc::new(solana_sdk::signature::Keypair::new())),
            oracle_authority_pubkey: None,
            orchestrator: crate::OrchestratorProxy::new(
                "http://127.0.0.1:1".to_string(),
                "http://127.0.0.1:1".to_string(),
            ),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            rpc_client: reqwest::Client::new(),
            rpc_url_mainnet: Some("http://127.0.0.1:1".to_string()),
            rpc_url_devnet: "http://127.0.0.1:1".to_string(),
        };
        let body = serde_json::json!({ "task_id": "t1", "payer": payer });

        // 1. Missing Authorization header -> 401 + CORS + canonical JSON envelope
        let resp = super::build_verify_tx_handler(
            axum::http::HeaderMap::new(),
            axum::Json(body.clone()),
            state.clone(),
        )
        .await;
        assert_eq!(resp.status(), axum::http::StatusCode::UNAUTHORIZED);
        assert_eq!(
            resp.headers()["access-control-allow-origin"],
            axum::http::HeaderValue::from_static("*")
        );
        let err_body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(err_body["error"], "unauthorized");
        assert!(err_body["message"].is_string());

        // 2. Forged/internal svc token -> 401 (C7 separation)
        let verified = crate::session_binding::VerifiedWallet::new_for_test(&payer);
        let svc_token = crate::jwt::mint_svc_token(&verified, TEST_JWT_SECRET).unwrap();
        let resp_svc =
            super::build_verify_tx_handler(bearer_headers(&svc_token), axum::Json(body), state)
                .await;
        assert_eq!(resp_svc.status(), axum::http::StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn build_verify_tx_handler_rejects_mismatched_payer_with_403() {
        let alice = solana_sdk::signature::Keypair::new().pubkey().to_string();
        let bob = solana_sdk::signature::Keypair::new().pubkey().to_string();
        let state = super::BuildVerifyState {
            oracle_keypair: Some(std::sync::Arc::new(solana_sdk::signature::Keypair::new())),
            oracle_authority_pubkey: None,
            orchestrator: crate::OrchestratorProxy::new(
                "http://127.0.0.1:1".to_string(),
                "http://127.0.0.1:1".to_string(),
            ),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            rpc_client: reqwest::Client::new(),
            rpc_url_mainnet: Some("http://127.0.0.1:1".to_string()),
            rpc_url_devnet: "http://127.0.0.1:1".to_string(),
        };
        let alice_jwt = crate::jwt::mint_user_jwt_for_test(
            &alice,
            TEST_JWT_SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );
        let resp = super::build_verify_tx_handler(
            bearer_headers(&alice_jwt),
            axum::Json(serde_json::json!({ "task_id": "t1", "payer": bob })),
            state,
        )
        .await;
        assert_eq!(resp.status(), axum::http::StatusCode::FORBIDDEN);
        assert_eq!(
            resp.headers()["access-control-allow-origin"],
            axum::http::HeaderValue::from_static("*")
        );
    }

    #[tokio::test]
    async fn build_verify_tx_handler_rejects_when_oracle_keypair_unconfigured() {
        let payer = "11111111111111111111111111111111";
        let state = super::BuildVerifyState {
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            orchestrator: crate::OrchestratorProxy::new(
                "http://127.0.0.1:1".to_string(),
                "http://127.0.0.1:1".to_string(),
            ),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            rpc_client: reqwest::Client::new(),
            rpc_url_mainnet: Some("http://127.0.0.1:1".to_string()),
            rpc_url_devnet: "http://127.0.0.1:1".to_string(),
        };
        let user_jwt = crate::jwt::mint_user_jwt_for_test(
            payer,
            TEST_JWT_SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );
        let body = serde_json::json!({
            "task_id": "t1",
            "payer": payer,
        });
        let resp =
            super::build_verify_tx_handler(bearer_headers(&user_jwt), axum::Json(body), state)
                .await;
        assert_eq!(resp.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn build_verify_tx_handler_delegated_attester_mode_succeeds_without_private_key() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let orchestrator_mock = MockServer::start().await;
        let rpc_mock = MockServer::start().await;
        let oracle_kp = std::sync::Arc::new(solana_sdk::signature::Keypair::new());
        let payer_kp = solana_sdk::signature::Keypair::new();
        let payer = payer_kp.pubkey().to_string();
        let task_pda = solana_sdk::pubkey::Pubkey::new_unique().to_string();
        let recent_bh = solana_sdk::hash::Hash::new_unique().to_string();

        Mock::given(method("POST"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "context": { "slot": 1 },
                    "value": { "blockhash": recent_bh, "lastValidBlockHeight": 100 }
                }
            })))
            .mount(&rpc_mock)
            .await;

        let attester_tx = crate::solana_tx::build_co_signed_verify_tx(
            &reqwest::Client::new(),
            &rpc_mock.uri(),
            &payer,
            &task_pda,
            1_000_000,
            &"cd".repeat(32),
            None,
            &oracle_kp,
        )
        .await
        .unwrap();

        Mock::given(method("POST"))
            .and(path("/tasks/delegated-t1/build-verify"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "task_id": "delegated-t1",
                "task_pda": task_pda,
                "composite_score": 1_000_000,
                "verification_hash": "cd".repeat(32),
                "global_state": solana_sdk::pubkey::Pubkey::new_unique().to_string(),
                "switchboard_feed": oracle_kp.pubkey().to_string(),
                "co_signed_transaction": attester_tx,
            })))
            .mount(&orchestrator_mock)
            .await;

        // No private oracle_keypair on mcp-server — only public key (P1-33)!
        let state = super::BuildVerifyState {
            oracle_keypair: None,
            oracle_authority_pubkey: Some(oracle_kp.pubkey().to_string()),
            orchestrator: crate::OrchestratorProxy::new(
                orchestrator_mock.uri(),
                orchestrator_mock.uri(),
            ),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            rpc_client: reqwest::Client::new(),
            rpc_url_mainnet: Some(rpc_mock.uri()),
            rpc_url_devnet: rpc_mock.uri(),
        };

        // Readiness probe reports ready in delegated_attester mode.
        let ready_resp = super::build_verify_tx_ready_handler(state.clone()).await;
        assert_eq!(ready_resp.status(), axum::http::StatusCode::OK);
        let ready_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(ready_resp.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(ready_json["ready"], true);
        assert_eq!(ready_json["mode"], "delegated_attester");

        let user_jwt = crate::jwt::mint_user_jwt_for_test(
            &payer,
            TEST_JWT_SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );
        let resp = super::build_verify_tx_handler(
            bearer_headers(&user_jwt),
            axum::Json(serde_json::json!({
                "task_id": "delegated-t1",
                "payer": payer,
            })),
            state,
        )
        .await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
    }

    #[tokio::test]
    async fn build_verify_tx_handler_one_hop_forwards_caller_bearer_and_returns_intent() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let orchestrator_mock = MockServer::start().await;
        let rpc_mock = MockServer::start().await;

        let payer_kp = solana_sdk::signature::Keypair::new();
        let payer = payer_kp.pubkey().to_string();
        let oracle_kp = std::sync::Arc::new(solana_sdk::signature::Keypair::new());
        let task_pda = solana_sdk::signature::Keypair::new().pubkey().to_string();
        let global_state = solana_sdk::signature::Keypair::new().pubkey().to_string();
        let switchboard_feed = solana_sdk::signature::Keypair::new().pubkey().to_string();
        let verification_hash = "ab".repeat(32);
        let user_jwt = crate::jwt::mint_user_jwt_for_test(
            &payer,
            TEST_JWT_SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );

        // Orchestrator MUST receive the caller's exact Bearer JWT (no minted internal token).
        Mock::given(method("POST"))
            .and(path("/tasks/task-42/build-verify"))
            .and(header("authorization", format!("Bearer {user_jwt}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "task_id": "task-42",
                "task_pda": task_pda,
                "composite_score": 850_000u64,
                "verification_hash": verification_hash,
                "global_state": global_state,
                "switchboard_feed": switchboard_feed,
            })))
            .expect(3)
            .mount(&orchestrator_mock)
            .await;

        // Solana RPC returns a deterministic blockhash.
        let recent_bh = solana_sdk::hash::Hash::new_unique().to_string();
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "context": { "slot": 1 },
                    "value": {
                        "blockhash": recent_bh,
                        "lastValidBlockHeight": 100
                    }
                }
            })))
            .mount(&rpc_mock)
            .await;

        let state = super::BuildVerifyState {
            oracle_keypair: Some(oracle_kp),
            oracle_authority_pubkey: None,
            orchestrator: crate::OrchestratorProxy::new(
                orchestrator_mock.uri(),
                orchestrator_mock.uri(),
            ),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            rpc_client: reqwest::Client::new(),
            rpc_url_mainnet: Some(rpc_mock.uri()),
            rpc_url_devnet: rpc_mock.uri(),
        };

        // Unknown network is rejected -> 400 Bad Request upfront.
        let bad_net_resp = super::build_verify_tx_handler(
            bearer_headers(&user_jwt),
            axum::Json(serde_json::json!({
                "task_id": "task-42",
                "payer": payer,
                "network": "testnet",
            })),
            state.clone(),
        )
        .await;
        assert_eq!(bad_net_resp.status(), axum::http::StatusCode::BAD_REQUEST);

        // Mainnet oracle-co-signed verify_task (vk=0 social/referral/website/gameplay) succeeds -> 200 OK.
        let mainnet_resp = super::build_verify_tx_handler(
            bearer_headers(&user_jwt),
            axum::Json(serde_json::json!({
                "task_id": "task-42",
                "payer": payer,
                "network": "mainnet",
            })),
            state.clone(),
        )
        .await;
        assert_eq!(mainnet_resp.status(), axum::http::StatusCode::OK);

        // 1-hop devnet body: omit task_pda, score, and hash!
        let resp = super::build_verify_tx_handler(
            bearer_headers(&user_jwt),
            axum::Json(serde_json::json!({
                "task_id": "task-42",
                "payer": payer,
                "network": "devnet",
            })),
            state.clone(),
        )
        .await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        assert_eq!(
            resp.headers()["access-control-allow-origin"],
            axum::http::HeaderValue::from_static("*")
        );
        assert_eq!(
            resp.headers()["access-control-allow-headers"],
            axum::http::HeaderValue::from_static("content-type, authorization, x-api-key")
        );
        let bytes = axum::body::to_bytes(resp.into_body(), 65_536)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(json["transaction"].as_str().is_some_and(|s| !s.is_empty()));
        assert_eq!(json["task_pda"], task_pda);
        assert_eq!(json["transaction_intent"]["action"], "verify");
        assert_eq!(json["transaction_intent"]["fee_payer"], payer);

        // Optional score mismatch -> 400 Bad Request
        let bad_resp = super::build_verify_tx_handler(
            bearer_headers(&user_jwt),
            axum::Json(serde_json::json!({
                "task_id": "task-42",
                "payer": payer,
                "network": "devnet",
                "score": 999_999u64,
            })),
            state,
        )
        .await;
        assert_eq!(bad_resp.status(), axum::http::StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn build_verify_tx_mainnet_vk0_happy_path_asserts_exact_ixs_accounts_signers_and_fee_payer(
    ) {
        use base64::Engine as _;
        use sha2::Digest as _;
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let orchestrator_mock = MockServer::start().await;
        let rpc_mock = MockServer::start().await;

        let caller_kp = solana_sdk::signature::Keypair::new();
        let caller_pk = caller_kp.pubkey();
        let caller = caller_pk.to_string();
        let oracle_kp = std::sync::Arc::new(solana_sdk::signature::Keypair::new());
        let oracle_pk = oracle_kp.pubkey();
        let task_pk = solana_sdk::pubkey::Pubkey::new_unique();
        let task_pda = task_pk.to_string();
        let expected_global_pk = shillbot_chain::global_state_pda();
        let expected_score = 850_000_u64;
        let expected_hash_bytes = [0x5a_u8; 32];
        let verification_hash = hex::encode(expected_hash_bytes);

        let user_jwt = crate::jwt::mint_user_jwt_for_test(
            &caller,
            TEST_JWT_SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );

        Mock::given(method("POST"))
            .and(path("/tasks/mainnet-vk0-task/build-verify"))
            .and(header("authorization", format!("Bearer {user_jwt}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "task_id": "mainnet-vk0-task",
                "task_pda": task_pda,
                "composite_score": expected_score,
                "verification_hash": verification_hash,
                "global_state": expected_global_pk.to_string(),
                "switchboard_feed": oracle_pk.to_string(),
            })))
            .expect(1)
            .mount(&orchestrator_mock)
            .await;

        let recent_bh = solana_sdk::hash::Hash::new_unique();
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "context": { "slot": 99 },
                    "value": {
                        "blockhash": recent_bh.to_string(),
                        "lastValidBlockHeight": 999
                    }
                }
            })))
            .mount(&rpc_mock)
            .await;

        let state = super::BuildVerifyState {
            oracle_keypair: Some(oracle_kp),
            oracle_authority_pubkey: None,
            orchestrator: crate::OrchestratorProxy::new(
                orchestrator_mock.uri(),
                orchestrator_mock.uri(),
            ),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            rpc_client: reqwest::Client::new(),
            rpc_url_mainnet: Some(rpc_mock.uri()),
            rpc_url_devnet: "http://127.0.0.1:1".to_string(),
        };

        let resp = super::build_verify_tx_handler(
            bearer_headers(&user_jwt),
            axum::Json(serde_json::json!({
                "task_id": "mainnet-vk0-task",
                "payer": caller,
                "network": "mainnet",
            })),
            state,
        )
        .await;
        assert_eq!(resp.status(), axum::http::StatusCode::OK);

        let bytes = axum::body::to_bytes(resp.into_body(), 65_536)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["task_pda"], task_pda);
        assert_eq!(json["transaction_intent"]["action"], "verify");
        assert_eq!(json["transaction_intent"]["network"], "mainnet");
        assert_eq!(json["transaction_intent"]["fee_payer"], caller);
        assert_ne!(
            json["transaction_intent"]["fee_payer"],
            oracle_pk.to_string(),
            "oracle authority must NEVER be fee payer"
        );

        let tx_b64 = json["transaction"].as_str().expect("base64 transaction");
        let mut vtx = shillbot_chain::decode_base64(tx_b64).expect("decode VersionedTransaction");

        // 1. Exact signers & fee payer in compiled v0 message header.
        let keys = vtx.message.static_account_keys();
        let header = vtx.message.header();
        assert_eq!(header.num_required_signatures, 2);
        assert_eq!(
            keys[0], caller_pk,
            "account_keys[0] (fee_payer) must be caller"
        );
        assert_eq!(
            keys[1], oracle_pk,
            "account_keys[1] must be co-signing oracle authority"
        );

        // 2. Exact signature slots: caller slot unsigned, oracle partial sig valid over message.
        assert_eq!(vtx.signatures.len(), 2);
        assert_eq!(
            vtx.signatures[0],
            solana_sdk::signature::Signature::default(),
            "caller fee-payer signature slot must remain empty for local signing"
        );
        assert_ne!(
            vtx.signatures[1],
            solana_sdk::signature::Signature::default(),
            "oracle partial signature must be populated"
        );
        let msg_bytes = vtx.message.serialize();
        assert!(
            vtx.signatures[1].verify(oracle_pk.as_ref(), &msg_bytes),
            "oracle partial signature must cryptographically verify over the v0 message"
        );

        // 3. Exact VerifyTask instruction, accounts, writable/signer flags, and serialized args.
        let expected_verify_ix = shillbot_chain::verify_task_co_signed_instruction(
            task_pk,
            oracle_pk,
            expected_score,
            expected_hash_bytes,
        );
        let compute_budget_id: solana_sdk::pubkey::Pubkey =
            "ComputeBudget111111111111111111111111111111"
                .parse()
                .unwrap();
        let program_ixs: Vec<_> = vtx
            .message
            .instructions()
            .iter()
            .filter(|ix| keys[usize::from(ix.program_id_index)] != compute_budget_id)
            .collect();
        assert_eq!(
            program_ixs.len(),
            1,
            "must contain exactly one non-ComputeBudget instruction (VerifyTask)"
        );
        let verify_ix = program_ixs[0];
        assert_eq!(
            keys[usize::from(verify_ix.program_id_index)],
            expected_verify_ix.program_id
        );
        assert_eq!(
            verify_ix.accounts.len(),
            3,
            "VerifyTask takes [task, global_state, oracle_authority]"
        );

        let task_idx = usize::from(verify_ix.accounts[0]);
        let global_idx = usize::from(verify_ix.accounts[1]);
        let oracle_idx = usize::from(verify_ix.accounts[2]);
        assert_eq!(keys[task_idx], task_pk);
        assert!(vtx.message.is_maybe_writable(task_idx, None));
        assert!(!vtx.message.is_signer(task_idx));

        assert_eq!(keys[global_idx], expected_global_pk);
        assert!(!vtx.message.is_maybe_writable(global_idx, None));
        assert!(!vtx.message.is_signer(global_idx));

        assert_eq!(keys[oracle_idx], oracle_pk);
        assert!(!vtx.message.is_maybe_writable(oracle_idx, None));
        assert!(vtx.message.is_signer(oracle_idx));

        let expected_disc = &sha2::Sha256::digest(b"global:verify_task")[..8];
        assert_eq!(verify_ix.data.len(), 48);
        assert_eq!(&verify_ix.data[..8], expected_disc);
        assert_eq!(&verify_ix.data[8..16], &expected_score.to_le_bytes());
        assert_eq!(&verify_ix.data[16..48], &expected_hash_bytes);
        assert_eq!(verify_ix.data, expected_verify_ix.data);

        // 4. Caller adds slot-0 signature -> full signed mainnet tx validates cleanly.
        vtx.signatures[0] = caller_kp.sign_message(&msg_bytes);
        vtx.verify_and_hash_message()
            .expect("both caller and oracle signatures must verify");
        let signed_b64 = base64::engine::general_purpose::STANDARD
            .encode(bincode::serialize(&vtx).expect("serialize signed vtx"));
        let val_req = shillbot_chain::ValidationRequest {
            action: shillbot_chain::Action::Verify,
            network: "mainnet".to_string(),
            wallet: caller,
            task_pda,
            escrow_lamports: None,
            content_id: None,
            sponsor: None,
            expected_accounts: None,
            expected_data: None,
            allowed_payout_to: None,
            require_payout_routing: false,
            switchboard_feed: Some(oracle_pk.to_string()),
            recoup_backer: None,
            recoup_recipient: None,
            expire_task_state: None,
        };
        shillbot_chain::validate_signed_base64(&signed_b64, &val_req)
            .expect("signed mainnet vk=0 verify_task tx must pass shillbot_chain validation");
    }

    #[tokio::test]
    async fn mcp_session_id_middleware_signs_and_rejects_unissued_tokens() {
        let key = super::derive_mcp_session_key(Some(TEST_JWT_SECRET));
        let mw_state = std::sync::Arc::new(super::McpSessionMiddlewareState {
            key,
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            session_binding: None,
        });
        let app = axum::Router::new()
            .route(
                "/mcp",
                axum::routing::post(|headers: axum::http::HeaderMap| async move {
                    let sid = headers
                        .get("mcp-session-id")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    (axum::http::StatusCode::OK, sid)
                }),
            )
            .layer(axum::middleware::from_fn_with_state(
                mw_state,
                super::ensure_mcp_session_id,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let url = format!("http://{addr}/mcp");

        // 1. No Mcp-Session-Id -> server mints a signed token and injects it into both req and resp.
        let init_resp = client.post(&url).send().await.unwrap();
        assert_eq!(init_resp.status(), reqwest::StatusCode::OK);
        let minted = init_resp
            .headers()
            .get("mcp-session-id")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(super::verify_signed_mcp_session_id(&minted, &key));
        assert_eq!(init_resp.text().await.unwrap(), minted);

        // 2. Echoing the server-signed Mcp-Session-Id succeeds.
        let ok_resp = client
            .post(&url)
            .header("mcp-session-id", &minted)
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);
        assert_eq!(ok_resp.text().await.unwrap(), minted);

        // 3. Client-chosen / forged Mcp-Session-Id -> 404 Not Found.
        let forged = client
            .post(&url)
            .header("mcp-session-id", uuid::Uuid::new_v4().to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(forged.status(), reqwest::StatusCode::NOT_FOUND);

        let tampered = format!("{minted}00");
        let tampered_resp = client
            .post(&url)
            .header("mcp-session-id", tampered)
            .send()
            .await
            .unwrap();
        assert_eq!(tampered_resp.status(), reqwest::StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn mcp_session_id_middleware_authenticates_stateless_bearer_and_rejects_forged_or_conflicting_tokens(
    ) {
        let key = super::derive_mcp_session_key(Some(TEST_JWT_SECRET));
        let binding = std::sync::Arc::new(
            crate::session_binding::McpSessionBinding::new_in_memory_for_test()
                .with_jwt_secret(Some(TEST_JWT_SECRET.to_string())),
        );
        let mw_state = std::sync::Arc::new(super::McpSessionMiddlewareState {
            key,
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            session_binding: Some(std::sync::Arc::clone(&binding)),
        });
        let app = axum::Router::new()
            .route(
                "/mcp",
                axum::routing::post(|headers: axum::http::HeaderMap| async move {
                    let sid = headers
                        .get("mcp-session-id")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    (axum::http::StatusCode::OK, sid)
                }),
            )
            .layer(axum::middleware::from_fn_with_state(
                mw_state,
                super::ensure_mcp_session_id,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let url = format!("http://{addr}/mcp");

        let alice = solana_sdk::signature::Keypair::new().pubkey().to_string();
        let bob = solana_sdk::signature::Keypair::new().pubkey().to_string();
        let alice_jwt = crate::jwt::mint_user_jwt_for_test(
            &alice,
            TEST_JWT_SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );
        let bob_jwt = crate::jwt::mint_user_jwt_for_test(
            &bob,
            TEST_JWT_SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );

        // 1. E6-4 / F4-5: Stateless POST /mcp with valid user Bearer JWT and NO
        //    Mcp-Session-Id mints a signed ephemeral Mcp-Session-Id header but MUST NOT
        //    persist a permanent doc in McpSessionBinding!
        let r1 = client
            .post(&url)
            .bearer_auth(&alice_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), reqwest::StatusCode::OK);
        let sid_1 = r1.text().await.unwrap();
        assert!(super::verify_signed_mcp_session_id(&sid_1, &key));
        assert!(
            binding.resolve(&sid_1).await.is_none(),
            "stateless Bearer call without Mcp-Session-Id must not persist mcp_http_sessions doc"
        );

        // 2. HIGH-07: Second stateless call without Mcp-Session-Id mints a DISTINCT random
        //    signed session ID (still without persisting), while echoing sid_1 binds statefully.
        let r2 = client
            .post(&url)
            .bearer_auth(&alice_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(r2.status(), reqwest::StatusCode::OK);
        let sid_2 = r2.text().await.unwrap();
        assert!(super::verify_signed_mcp_session_id(&sid_2, &key));
        assert_ne!(
            sid_2, sid_1,
            "stateless Bearer calls must mint random revocable session IDs"
        );
        assert!(
            binding.resolve(&sid_2).await.is_none(),
            "second stateless Bearer call must also avoid persisting mcp_http_sessions doc"
        );

        let r2_reuse = client
            .post(&url)
            .bearer_auth(&alice_jwt)
            .header("mcp-session-id", &sid_1)
            .send()
            .await
            .unwrap();
        assert_eq!(r2_reuse.status(), reqwest::StatusCode::OK);
        assert_eq!(r2_reuse.text().await.unwrap(), sid_1);
        assert_eq!(
            binding
                .resolve_verified(&sid_1)
                .await
                .expect("stateful call echoing sid_1 persists verified binding")
                .as_str(),
            alice
        );
        assert_eq!(
            binding
                .resolve_access_token(&sid_1)
                .await
                .unwrap()
                .expect("token"),
            (alice.clone(), alice_jwt.clone())
        );

        // 3. Invalid / forged / typ=svc Bearer token fails fast with 401 Unauthorized!
        let bad_resp = client
            .post(&url)
            .bearer_auth("forged.jwt.token")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), reqwest::StatusCode::UNAUTHORIZED);

        let svc_jwt = crate::jwt::mint_svc_token(
            &crate::session_binding::VerifiedWallet::new_for_test(&alice),
            TEST_JWT_SECRET,
        )
        .unwrap();
        let svc_resp = client
            .post(&url)
            .bearer_auth(&svc_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(svc_resp.status(), reqwest::StatusCode::UNAUTHORIZED);

        // 4. Bob's valid Bearer + Alice's bound Mcp-Session-Id rejects with 400 conflicting_auth_headers!
        let conflict_resp = client
            .post(&url)
            .bearer_auth(&bob_jwt)
            .header("mcp-session-id", &sid_1)
            .send()
            .await
            .unwrap();
        assert_eq!(conflict_resp.status(), reqwest::StatusCode::BAD_REQUEST);
        let conflict_json: serde_json::Value = conflict_resp.json().await.unwrap();
        assert_eq!(conflict_json["error"], "conflicting_auth_headers");
        // Alice's session binding MUST remain untouched!
        assert_eq!(
            binding
                .resolve_verified(&sid_1)
                .await
                .expect("still alice")
                .as_str(),
            alice
        );
    }

    #[tokio::test]
    async fn health_and_openapi_routes_include_browser_cors_headers() {
        let app = super::attach_public_discovery_routes(axum::Router::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        // 1. GET /health -> 200 OK "ok" + Access-Control-Allow-Origin: *
        let health_get = client.get(format!("{base}/health")).send().await.unwrap();
        assert_eq!(health_get.status(), reqwest::StatusCode::OK);
        assert_eq!(
            health_get
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
        assert_eq!(
            health_get
                .headers()
                .get("access-control-allow-methods")
                .and_then(|v| v.to_str().ok()),
            Some("GET, OPTIONS")
        );
        let health_json: serde_json::Value = health_get.json().await.unwrap();
        assert_eq!(health_json["status"], "ok");
        assert_eq!(health_json["service"], "mcp-server");

        // 2. OPTIONS /health -> 204 No Content + Access-Control-Allow-Origin: *
        let health_opt = client
            .request(reqwest::Method::OPTIONS, format!("{base}/health"))
            .send()
            .await
            .unwrap();
        assert_eq!(health_opt.status(), reqwest::StatusCode::NO_CONTENT);
        assert_eq!(
            health_opt
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
        assert_eq!(
            health_opt
                .headers()
                .get("access-control-allow-methods")
                .and_then(|v| v.to_str().ok()),
            Some("GET, OPTIONS")
        );

        // 3. GET /openapi.json & GET /.well-known/openapi.json -> 200 OK JSON + CORS
        let openapi_alias = client
            .get(format!("{base}/openapi.json"))
            .send()
            .await
            .unwrap();
        assert_eq!(openapi_alias.status(), reqwest::StatusCode::OK);
        assert_eq!(
            openapi_alias
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
        let alias_json: serde_json::Value = openapi_alias.json().await.unwrap();
        assert!(alias_json["openapi"]
            .as_str()
            .is_some_and(|s| s.starts_with("3.1.")));

        let well_known_json: serde_json::Value = client
            .get(format!("{base}/.well-known/openapi.json"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(alias_json, well_known_json);

        let openapi_opt = client
            .request(reqwest::Method::OPTIONS, format!("{base}/openapi.json"))
            .send()
            .await
            .unwrap();
        assert!(openapi_opt.status().is_success());
        assert_eq!(
            openapi_opt
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
    }

    #[tokio::test]
    async fn well_known_glama_json_served_across_all_mcp_hosts() {
        let app = super::attach_public_discovery_routes(axum::Router::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        for host in [
            "mcp.swarm.tips",
            "mcp.shillbot.org",
            "mcp.coordination.game",
        ] {
            let resp = client
                .get(format!("{base}/.well-known/glama.json"))
                .header(reqwest::header::HOST, host)
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::OK,
                "GET /.well-known/glama.json must return 200 on {host}"
            );
            assert_eq!(
                resp.headers()
                    .get("access-control-allow-origin")
                    .and_then(|v| v.to_str().ok()),
                Some("*"),
                "GET /.well-known/glama.json must include CORS header on {host}"
            );
            let body: serde_json::Value = resp.json().await.unwrap();
            assert_eq!(
                body["$schema"].as_str(),
                Some("https://glama.ai/mcp/schemas/server.json"),
                "unexpected glama schema on {host}"
            );
            assert!(
                body["maintainers"]
                    .as_array()
                    .is_some_and(|arr| !arr.is_empty()),
                "glama.json must include maintainers on {host}"
            );
        }
    }

    #[tokio::test]
    async fn tasks_redirect_robots_txt_and_mcp_405_hints_prevent_bot_discovery_leaks() {
        let app = super::attach_public_discovery_routes_with_tasks_base(
            axum::Router::new(),
            "https://api.shillbot.org".to_string(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        // 1. GET /tasks?limit=100&network=mainnet -> 307 Temporary Redirect preserving query + CORS
        let tasks_qs = client
            .get(format!("{base}/tasks?limit=100&network=mainnet"))
            .send()
            .await
            .unwrap();
        assert_eq!(tasks_qs.status(), reqwest::StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(
            tasks_qs
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok()),
            Some("https://api.shillbot.org/tasks?limit=100&network=mainnet")
        );
        assert_eq!(
            tasks_qs
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );

        // 2. Bare GET /tasks -> 307 to https://api.shillbot.org/tasks
        let tasks_bare = client.get(format!("{base}/tasks")).send().await.unwrap();
        assert_eq!(tasks_bare.status(), reqwest::StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(
            tasks_bare
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok()),
            Some("https://api.shillbot.org/tasks")
        );

        // 3. Query string sanitizer rejects CR/LF / whitespace header injection
        assert_eq!(
            super::build_tasks_redirect_location(
                "https://api.shillbot.org",
                Some("a=1\r\nX-Bad: 1")
            ),
            None
        );
        assert_eq!(
            super::build_tasks_redirect_location("https://api.shillbot.org", Some("a=1 b=2")),
            None
        );
        assert_eq!(
            super::public_tasks_redirect_base("http://shillbot-api:8080"),
            "https://api.shillbot.org"
        );
        assert_eq!(
            super::public_tasks_redirect_base("https://shillbot-api-abc.a.run.app"),
            "https://api.shillbot.org"
        );
        assert_eq!(
            super::public_tasks_redirect_base("https://staging-api.shillbot.org/"),
            "https://staging-api.shillbot.org"
        );

        // 4. GET /robots.txt -> 200 text/plain; charset=utf-8
        let robots = client
            .get(format!("{base}/robots.txt"))
            .send()
            .await
            .unwrap();
        assert_eq!(robots.status(), reqwest::StatusCode::OK);
        assert_eq!(
            robots
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("text/plain; charset=utf-8")
        );
        assert_eq!(robots.text().await.unwrap(), "User-agent: *\nAllow: /\n");

        // 5. MCP 405 helper advertises Allow: POST, OPTIONS + JSON pointer to exact POST path & agent-card.json
        let mut req_headers = axum::http::HeaderMap::new();
        req_headers.insert(
            axum::http::header::ORIGIN,
            axum::http::HeaderValue::from_static("https://swarm.tips"),
        );
        let resp_405 = super::mcp_method_not_allowed_response(&req_headers, "/mcp");
        assert_eq!(
            resp_405.status(),
            axum::http::StatusCode::METHOD_NOT_ALLOWED
        );
        assert_eq!(
            resp_405
                .headers()
                .get(axum::http::header::ALLOW)
                .and_then(|v| v.to_str().ok()),
            Some("POST, OPTIONS")
        );
        assert_eq!(
            resp_405
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("https://swarm.tips")
        );
        let body_bytes = axum::body::to_bytes(resp_405.into_body(), 16_384)
            .await
            .unwrap();
        let body_json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(body_json["mcp_endpoint"], "POST /mcp");
        assert_eq!(body_json["agent_card"], "/.well-known/agent-card.json");
        assert_eq!(body_json["retryable"], false);

        // GET /mcp/code must cite POST /mcp/code (not POST /mcp)
        let resp_405_code = super::mcp_method_not_allowed_response(&req_headers, "/mcp/code");
        assert_eq!(
            resp_405_code.status(),
            axum::http::StatusCode::METHOD_NOT_ALLOWED
        );
        let code_body_bytes = axum::body::to_bytes(resp_405_code.into_body(), 16_384)
            .await
            .unwrap();
        let code_body_json: serde_json::Value = serde_json::from_slice(&code_body_bytes).unwrap();
        assert_eq!(code_body_json["mcp_endpoint"], "POST /mcp/code");
        assert!(code_body_json["message"]
            .as_str()
            .unwrap()
            .contains("POST /mcp/code"));

        // 406 Not Acceptable helper returns canonical JSON error envelope + CORS
        let resp_406 = super::mcp_not_acceptable_response(&req_headers, "/mcp/code");
        assert_eq!(resp_406.status(), axum::http::StatusCode::NOT_ACCEPTABLE);
        assert_eq!(
            resp_406
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("https://swarm.tips")
        );
        let b406 = axum::body::to_bytes(resp_406.into_body(), 16_384)
            .await
            .unwrap();
        let j406: serde_json::Value = serde_json::from_slice(&b406).unwrap();
        assert_eq!(j406["error"], "not_acceptable");
        assert_eq!(j406["retryable"], false);
        assert!(j406["recovery"]
            .as_str()
            .unwrap()
            .contains("Accept: application/json, text/event-stream"));
        assert!(j406["recovery"]
            .as_str()
            .unwrap()
            .contains("POST /mcp/code"));
    }

    #[tokio::test]
    async fn build_verify_tx_handler_prepends_set_payout_to_on_outstanding_advance_and_supports_attester_and_evm_passthrough(
    ) {
        use base64::Engine as _;
        use sha2::Digest as _;
        use solana_sdk::signer::Signer as _;
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let orchestrator_mock = MockServer::start().await;
        let rpc_mock = MockServer::start().await;

        let caller_kp = solana_sdk::signature::Keypair::new();
        let caller_pk = caller_kp.pubkey();
        let caller = caller_pk.to_string();
        let backer_pk = solana_sdk::signature::Keypair::new().pubkey();
        let advance_pk = shillbot_chain::advance_pda(&backer_pk, &caller_pk);
        let oracle_kp = std::sync::Arc::new(solana_sdk::signature::Keypair::new());
        let oracle_pk = oracle_kp.pubkey();
        let task_pk = solana_sdk::signature::Keypair::new().pubkey();
        let task_pda = task_pk.to_string();
        let expected_hash_bytes = [0x99u8; 32];
        let expected_hash = hex::encode(expected_hash_bytes);
        let user_jwt = crate::jwt::mint_user_jwt_for_test(
            &caller,
            TEST_JWT_SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );

        let recent_bh = solana_sdk::hash::Hash::new_unique();
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "context": { "slot": 100 },
                    "value": {
                        "blockhash": recent_bh.to_string(),
                        "lastValidBlockHeight": 1000
                    }
                }
            })))
            .mount(&rpc_mock)
            .await;

        // Case 1: Outstanding advance on vk=0 verify -> [ComputeBudget, ComputeBudget, set_payout_to(advance_pk), VerifyTask]
        Mock::given(method("POST"))
            .and(path("/tasks/task-adv/build-verify"))
            .and(header("authorization", format!("Bearer {user_jwt}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "task_id": "task-adv",
                "task_pda": task_pda,
                "composite_score": 850_000_u64,
                "verification_hash": expected_hash,
                "global_state": shillbot_chain::global_state_pda().to_string(),
                "switchboard_feed": oracle_pk.to_string(),
                "required_payout_to": advance_pk.to_string(),
                "advance_backer": backer_pk.to_string(),
            })))
            .expect(1)
            .mount(&orchestrator_mock)
            .await;

        // Case 2: Attester pre-co-signed verify_task_attested (1a) passthrough
        let attested_ix = shillbot_chain::verify_task_attested_instruction(
            task_pk,
            oracle_pk,
            1_000_000,
            expected_hash_bytes,
            None,
        );
        let set_payout_ix =
            shillbot_chain::set_payout_to_instruction(caller_pk, task_pk, advance_pk);
        let msg = solana_sdk::message::v0::Message::try_compile(
            &caller_pk,
            &[set_payout_ix, attested_ix],
            &[],
            recent_bh,
        )
        .unwrap();
        let vmsg = solana_sdk::message::VersionedMessage::V0(msg);
        let mut attester_vtx = solana_sdk::transaction::VersionedTransaction {
            signatures: vec![solana_sdk::signature::Signature::default(); 2],
            message: vmsg,
        };
        let msg_bytes = attester_vtx.message.serialize();
        attester_vtx.signatures[1] = oracle_kp.sign_message(&msg_bytes);
        let attester_tx_b64 = base64::engine::general_purpose::STANDARD
            .encode(bincode::serialize(&attester_vtx).unwrap());

        Mock::given(method("POST"))
            .and(path("/tasks/task-attested/build-verify"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "task_id": "task-attested",
                "task_pda": task_pda,
                "composite_score": 1_000_000_u64,
                "verification_hash": expected_hash,
                "global_state": shillbot_chain::global_state_pda().to_string(),
                "switchboard_feed": oracle_pk.to_string(),
                "required_payout_to": advance_pk.to_string(),
                "advance_backer": backer_pk.to_string(),
                "verification_kind": 1,
                "co_signed_transaction": attester_tx_b64,
            })))
            .expect(1)
            .mount(&orchestrator_mock)
            .await;

        // Case 3: EVM verifyTaskAttested call (1b-EVM) passthrough
        Mock::given(method("POST"))
            .and(path("/tasks/task-evm/build-verify"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "task_id": "task-evm",
                "task_pda": "eip155:84532:0xaFe061778f9A76fCe7da4124dC89DAF8309E5F3c:7",
                "composite_score": 1_000_000_u64,
                "verification_hash": expected_hash,
                "global_state": "",
                "switchboard_feed": "",
                "evm_verify_call": {
                    "to": "0xaFe061778f9A76fCe7da4124dC89DAF8309E5F3c",
                    "data": "0x3bae608b0000000000000000000000000000000000000000000000000000000000000007",
                    "value_wei": "0",
                    "chain": "eip155:84532"
                }
            })))
            .expect(1)
            .mount(&orchestrator_mock)
            .await;

        let state = super::BuildVerifyState {
            oracle_keypair: Some(std::sync::Arc::clone(&oracle_kp)),
            oracle_authority_pubkey: None,
            orchestrator: crate::OrchestratorProxy::new(
                orchestrator_mock.uri(),
                orchestrator_mock.uri(),
            ),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            rpc_client: reqwest::Client::new(),
            rpc_url_mainnet: Some(rpc_mock.uri()),
            rpc_url_devnet: rpc_mock.uri(),
        };

        // Verify Case 1
        let resp1 = super::build_verify_tx_handler(
            bearer_headers(&user_jwt),
            axum::Json(serde_json::json!({
                "task_id": "task-adv",
                "payer": caller,
                "network": "mainnet",
            })),
            state.clone(),
        )
        .await;
        assert_eq!(resp1.status(), axum::http::StatusCode::OK);
        let json1: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp1.into_body(), 65_536)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(json1["payout_to"], advance_pk.to_string());
        assert_eq!(json1["advance_backer"], backer_pk.to_string());
        assert_eq!(json1["transaction_intent"]["fee_payer"], caller);
        assert_ne!(
            json1["transaction_intent"]["fee_payer"],
            oracle_pk.to_string()
        );
        let vtx1 = shillbot_chain::decode_base64(json1["transaction"].as_str().unwrap()).unwrap();
        let keys1 = vtx1.message.static_account_keys();
        assert_eq!(keys1[0], caller_pk);
        assert_eq!(keys1[1], oracle_pk);
        let cb_id: solana_sdk::pubkey::Pubkey = "ComputeBudget111111111111111111111111111111"
            .parse()
            .unwrap();
        let non_cb1: Vec<_> = vtx1
            .message
            .instructions()
            .iter()
            .filter(|ix| keys1[usize::from(ix.program_id_index)] != cb_id)
            .collect();
        assert_eq!(
            non_cb1.len(),
            2,
            "must prepend set_payout_to before VerifyTask"
        );
        assert_eq!(
            &non_cb1[0].data[..8],
            &sha2::Sha256::digest(b"global:set_payout_to")[..8]
        );
        assert_eq!(&non_cb1[0].data[8..40], advance_pk.as_ref());
        assert_eq!(
            &non_cb1[1].data[..8],
            &sha2::Sha256::digest(b"global:verify_task")[..8]
        );

        // Verify Case 2 (1a attester passthrough)
        let resp2 = super::build_verify_tx_handler(
            bearer_headers(&user_jwt),
            axum::Json(serde_json::json!({
                "task_id": "task-attested",
                "payer": caller,
                "network": "mainnet",
            })),
            state.clone(),
        )
        .await;
        assert_eq!(resp2.status(), axum::http::StatusCode::OK);
        let json2: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp2.into_body(), 65_536)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(json2["transaction"], attester_tx_b64);
        assert_eq!(json2["payout_to"], advance_pk.to_string());
        assert_eq!(json2["transaction_intent"]["fee_payer"], caller);

        // Verify Case 3 (1b-EVM passthrough)
        let resp3 = super::build_verify_tx_handler(
            bearer_headers(&user_jwt),
            axum::Json(serde_json::json!({
                "task_id": "task-evm",
                "payer": caller,
                "network": "devnet",
            })),
            state,
        )
        .await;
        assert_eq!(resp3.status(), axum::http::StatusCode::OK);
        let json3: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp3.into_body(), 65_536)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            json3["evm_call"]["to"],
            "0xaFe061778f9A76fCe7da4124dC89DAF8309E5F3c"
        );
        assert_eq!(json3["evm_call"]["value_wei"], "0");
    }

    #[tokio::test]
    async fn mcp_cors_preflight_and_post_allow_first_party_origins_and_reject_untrusted_origins() {
        let state = std::sync::Arc::new(super::McpSessionMiddlewareState {
            key: super::derive_mcp_session_key(Some(TEST_JWT_SECRET)),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            session_binding: None,
        });
        let app = axum::Router::new()
            .route(
                "/mcp",
                axum::routing::any(|req: axum::extract::Request| async move {
                    if *req.method() == axum::http::Method::OPTIONS {
                        return super::mcp_preflight_response(req.headers());
                    }
                    use axum::response::IntoResponse;
                    (axum::http::StatusCode::OK, "ok").into_response()
                }),
            )
            .layer(axum::middleware::from_fn_with_state(
                state,
                super::ensure_mcp_session_id,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let url = format!("http://{addr}/mcp");
        let client = reqwest::Client::new();

        // 1. Allowlisted first-party origin (`https://swarm.tips`) gets 204 preflight + full MCP CORS headers.
        let preflight = client
            .request(reqwest::Method::OPTIONS, &url)
            .header("Origin", "https://swarm.tips")
            .header("Access-Control-Request-Method", "POST")
            .header(
                "Access-Control-Request-Headers",
                "content-type, mcp-session-id, mcp-protocol-version",
            )
            .send()
            .await
            .unwrap();
        assert_eq!(preflight.status(), reqwest::StatusCode::NO_CONTENT);
        assert_eq!(
            preflight
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("https://swarm.tips")
        );
        assert_eq!(
            preflight
                .headers()
                .get("access-control-allow-methods")
                .and_then(|v| v.to_str().ok()),
            Some("GET, POST, DELETE, OPTIONS")
        );
        let allow_headers = preflight
            .headers()
            .get("access-control-allow-headers")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(allow_headers.contains("mcp-session-id"));
        assert!(allow_headers.contains("mcp-protocol-version"));
        assert!(allow_headers.contains("payment-signature"));
        assert!(allow_headers.contains("x-payment"));
        assert_eq!(
            preflight
                .headers()
                .get("access-control-expose-headers")
                .and_then(|v| v.to_str().ok()),
            Some("mcp-session-id, payment-required")
        );
        assert_eq!(
            preflight
                .headers()
                .get("vary")
                .and_then(|v| v.to_str().ok()),
            Some("Origin")
        );
        assert!(
            preflight.headers().get("mcp-session-id").is_none(),
            "OPTIONS preflight must not mint a throwaway Mcp-Session-Id"
        );

        // 2. Actual POST /mcp from allowlisted localhost dev origin exposes mcp-session-id.
        let post_ok = client
            .post(&url)
            .header("Origin", "http://localhost:5173")
            .send()
            .await
            .unwrap();
        assert_eq!(post_ok.status(), reqwest::StatusCode::OK);
        assert_eq!(
            post_ok
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("http://localhost:5173")
        );
        assert_eq!(
            post_ok
                .headers()
                .get("access-control-expose-headers")
                .and_then(|v| v.to_str().ok()),
            Some("mcp-session-id, payment-required")
        );
        assert!(post_ok.headers().contains_key("mcp-session-id"));

        // 3. Untrusted origins (including localhost-prefix subdomain spoofing) NEVER receive Access-Control-Allow-Origin.
        for bad_origin in [
            "https://evil.example",
            "http://localhost.evil.example",
            "https://swarm.tips.evil.example",
        ] {
            let bad_opt = client
                .request(reqwest::Method::OPTIONS, &url)
                .header("Origin", bad_origin)
                .send()
                .await
                .unwrap();
            assert_eq!(bad_opt.status(), reqwest::StatusCode::NO_CONTENT);
            assert!(
                bad_opt
                    .headers()
                    .get("access-control-allow-origin")
                    .is_none(),
                "untrusted origin {bad_origin} must not receive Access-Control-Allow-Origin"
            );

            let bad_post = client
                .post(&url)
                .header("Origin", bad_origin)
                .send()
                .await
                .unwrap();
            assert_eq!(
                bad_post.status(),
                reqwest::StatusCode::FORBIDDEN,
                "POST from untrusted origin {bad_origin} must be rejected with 403"
            );
            assert!(
                bad_post
                    .headers()
                    .get("access-control-allow-origin")
                    .is_none(),
                "POST from untrusted origin {bad_origin} must not receive Access-Control-Allow-Origin"
            );
        }
    }

    #[tokio::test]
    async fn mcp_rejects_dns_rebinding_host_and_origin_while_allowing_non_browser_clients() {
        let state = std::sync::Arc::new(super::McpSessionMiddlewareState {
            key: super::derive_mcp_session_key(Some(TEST_JWT_SECRET)),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            session_binding: None,
        });
        let app = axum::Router::new()
            .route(
                "/mcp",
                axum::routing::any(|| async { (axum::http::StatusCode::OK, "ok") }),
            )
            .layer(axum::middleware::from_fn_with_state(
                state,
                super::ensure_mcp_session_id,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let url = format!("http://{addr}/mcp");
        let client = reqwest::Client::new();

        // 1. Non-browser CLI/agent client (absent Origin) with valid Host succeeds.
        for valid_host in [
            "mcp.swarm.tips",
            "mcp.shillbot.org:443",
            "mcp.coordination.game",
            "localhost:8080",
            "mcp-server-abc.a.run.app",
        ] {
            let resp = client
                .post(&url)
                .header(reqwest::header::HOST, valid_host)
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::OK,
                "absent Origin + valid Host {valid_host} must succeed"
            );
        }

        // 2. DNS-rebinding Host headers are rejected with 403 Forbidden.
        for bad_host in [
            "evil.example",
            "rebind.attacker.com:8080",
            "swarm.tips.evil.example",
            "localhost.evil.example",
            "not-swarm.tips",
        ] {
            let resp = client
                .post(&url)
                .header(reqwest::header::HOST, bad_host)
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::FORBIDDEN,
                "DNS-rebinding Host {bad_host} must be rejected with 403"
            );
            let body: serde_json::Value = resp.json().await.unwrap();
            assert_eq!(body["error"], "forbidden_host");
        }

        // 3. Valid first-party and web MCP client HTTPS Origins are accepted;
        //    non-HTTPS or spoofed Origins are rejected (and claude.ai is NOT an allowed Host).
        for ok_origin in [
            "https://app.swarm.tips",
            "https://claude.ai",
            "https://chatgpt.com",
        ] {
            let sub_ok = client
                .post(&url)
                .header(reqwest::header::ORIGIN, ok_origin)
                .send()
                .await
                .unwrap();
            assert_eq!(
                sub_ok.status(),
                reqwest::StatusCode::OK,
                "allowed Origin {ok_origin} must pass /mcp"
            );
        }
        let claude_host = client
            .post(&url)
            .header(reqwest::header::HOST, "claude.ai")
            .send()
            .await
            .unwrap();
        assert_eq!(claude_host.status(), reqwest::StatusCode::FORBIDDEN);

        for bad_origin in [
            "http://mcp.swarm.tips",
            "https://evil.example",
            "https://swarm.tips.evil.example",
            "https://claude.ai.evil.example",
            "https://swarm.tips:8443",
            "https://swarm.tips/path",
        ] {
            let resp = client
                .post(&url)
                .header(reqwest::header::ORIGIN, bad_origin)
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::FORBIDDEN,
                "bad Origin {bad_origin} must be rejected with 403"
            );
            let body: serde_json::Value = resp.json().await.unwrap();
            assert_eq!(body["error"], "forbidden_origin");
        }
    }

    #[tokio::test]
    async fn streamable_http_service_accepts_production_hosts_and_rejects_rebinding() {
        #[derive(Clone, Default)]
        struct TestHandler;
        impl rmcp::ServerHandler for TestHandler {}

        let ct = tokio_util::sync::CancellationToken::new();
        let mcp_service = rmcp::transport::streamable_http_server::StreamableHttpService::new(
            || Ok(TestHandler),
            rmcp::transport::streamable_http_server::session::never::NeverSessionManager::default()
                .into(),
            super::streamable_http_server_config(&ct),
        );
        let state = std::sync::Arc::new(super::McpSessionMiddlewareState {
            key: super::derive_mcp_session_key(Some(TEST_JWT_SECRET)),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            session_binding: None,
        });
        let app = axum::Router::new()
            .route(
                "/mcp",
                axum::routing::any(move |req: axum::extract::Request| {
                    let svc = mcp_service.clone();
                    async move {
                        use axum::response::IntoResponse;
                        svc.handle(req).await.into_response()
                    }
                }),
            )
            .layer(axum::middleware::from_fn_with_state(
                state,
                super::ensure_mcp_session_id,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let url = format!("http://{addr}/mcp");
        let client = reqwest::Client::new();
        let init_payload = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "host-regression-test", "version": "1.0.0" }
            }
        });

        // Production MCP domains + Cloud Run host MUST succeed with 200 OK and
        // valid JSON-RPC initialize result (rmcp >= 1.8 default allowed_hosts
        // would reject these with 403 "Forbidden: Host header is not allowed").
        for host in [
            "mcp.swarm.tips",
            "mcp.shillbot.org",
            "mcp.coordination.game",
            "combined-api-wjucctfqta-uc.a.run.app",
        ] {
            let resp = client
                .post(&url)
                .header(reqwest::header::HOST, host)
                .header(
                    reqwest::header::ACCEPT,
                    "application/json, text/event-stream",
                )
                .json(&init_payload)
                .send()
                .await
                .unwrap();
            let status = resp.status();
            let text = resp.text().await.unwrap();
            assert_eq!(
                status,
                reqwest::StatusCode::OK,
                "real StreamableHttpService must accept production Host {host}, got {status}: {text}"
            );
            let parsed: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|e| {
                panic!("expected JSON-RPC initialize response for {host}: {e}; body={text}")
            });
            assert!(
                parsed
                    .get("result")
                    .and_then(|r| r.get("protocolVersion"))
                    .is_some(),
                "expected protocolVersion in initialize result for {host}, got {parsed}"
            );
        }

        // Untrusted Host is still rejected by outer ensure_mcp_session_id middleware.
        for bad_host in ["evil.example", "claude.ai"] {
            let resp = client
                .post(&url)
                .header(reqwest::header::HOST, bad_host)
                .header(
                    reqwest::header::ACCEPT,
                    "application/json, text/event-stream",
                )
                .json(&init_payload)
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);
            let body: serde_json::Value = resp.json().await.unwrap();
            assert_eq!(body["error"], "forbidden_host");
        }
    }

    #[tokio::test]
    async fn wrong_host_hint_routes_return_actionable_404_json() {
        let app = super::attach_public_discovery_routes(axum::Router::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        // /tasks keeps its existing 307 redirect to api.shillbot.org/tasks
        let tasks_resp = client
            .get(format!("http://{addr}/tasks?platform=10"))
            .send()
            .await
            .unwrap();
        assert_eq!(tasks_resp.status(), reqwest::StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(
            tasks_resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("https://api.shillbot.org/tasks?platform=10")
        );

        // Wrong-host Shillbot REST paths return 404 JSON pointing to api.shillbot.org
        for (path, expected_url) in [
            (
                "/agent/earnings?network=mainnet",
                "https://api.shillbot.org/agent/earnings?network=mainnet",
            ),
            (
                "/agents/specialists?min_proofs=1",
                "https://api.shillbot.org/agents/specialists?min_proofs=1",
            ),
            ("/credits", "https://api.shillbot.org/credits"),
            (
                "/tasks/camp-1:t1/preflight",
                "https://api.shillbot.org/tasks/camp-1:t1/preflight",
            ),
            ("/proofs", "https://api.shillbot.org/proofs"),
            (
                "/lean/environments",
                "https://api.shillbot.org/lean/environments",
            ),
        ] {
            let resp = client
                .get(format!("http://{addr}{path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND, "{path}");
            let body: serde_json::Value = resp.json().await.unwrap();
            assert_eq!(body["error"], "wrong_host", "{path}");
            assert_eq!(body["correct_host"], "https://api.shillbot.org", "{path}");
            assert_eq!(body["correct_url"], expected_url, "{path}");
        }

        // Wrong-host Coordination Game REST paths return 404 JSON pointing to api.coordination.game
        for (path, expected_url) in [
            (
                "/auth/challenge",
                "https://api.coordination.game/auth/challenge",
            ),
            ("/leaderboard", "https://api.coordination.game/leaderboard"),
        ] {
            let resp = client
                .post(format!("http://{addr}{path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND, "{path}");
            let body: serde_json::Value = resp.json().await.unwrap();
            assert_eq!(body["error"], "wrong_host", "{path}");
            assert_eq!(
                body["correct_host"], "https://api.coordination.game",
                "{path}"
            );
            assert_eq!(body["correct_url"], expected_url, "{path}");
        }
    }

    #[tokio::test]
    async fn f4_9_read_response_bytes_capped_enforces_streaming_ceiling_and_parses_within_limit() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/small-json"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": true })),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/oversized"))
            .respond_with(ResponseTemplate::new(200).set_body_string("x".repeat(4096)))
            .mount(&server)
            .await;

        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("client builds");

        let ok_resp = client
            .get(format!("{}/small-json", server.uri()))
            .send()
            .await
            .expect("small request");
        let parsed: serde_json::Value = super::read_response_json_capped(ok_resp, 256)
            .await
            .expect("small JSON within cap succeeds");
        assert_eq!(parsed["ok"], true);

        let big_resp = client
            .get(format!("{}/oversized", server.uri()))
            .send()
            .await
            .expect("oversized request");
        let err = super::read_response_bytes_capped(big_resp, 1024)
            .await
            .expect_err("oversized body must abort before OOM");
        assert!(
            err.to_string().contains("exceeds 1024 bytes"),
            "unexpected error: {err}"
        );

        let big_text_resp = client
            .get(format!("{}/oversized", server.uri()))
            .send()
            .await
            .expect("oversized text request");
        assert!(super::read_response_text_capped(big_text_resp, 1024)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn s09a_p1_04_http2_authority_fallback_routes_surfaces_and_blocks_untrusted_hosts() {
        let empty = axum::http::HeaderMap::new();

        // 1. HTTP/2 :authority without Host header passes allowlist and resolves exact host.
        for (uri_str, expected_host, expected_surface) in [
            (
                "https://mcp.shillbot.org/mcp",
                "mcp.shillbot.org",
                crate::surfaces::Surface::Shillbot,
            ),
            (
                "https://mcp.coordination.game/mcp",
                "mcp.coordination.game",
                crate::surfaces::Surface::Game,
            ),
            (
                "https://mcp.swarm.tips/mcp",
                "mcp.swarm.tips",
                crate::surfaces::Surface::Swarm,
            ),
        ] {
            let uri: axum::http::Uri = uri_str.parse().unwrap();
            assert_eq!(
                super::extract_request_host(&empty, &uri),
                Ok(Some(expected_host))
            );
            assert!(super::mcp_host_is_allowed(&empty, &uri));
            assert_eq!(
                crate::surfaces::Surface::from_host(expected_host),
                expected_surface
            );
        }

        // 2. HTTP/2 untrusted :authority (no Host header) MUST be rejected.
        let evil_uri: axum::http::Uri = "https://evil.example/mcp".parse().unwrap();
        assert!(!super::mcp_host_is_allowed(&empty, &evil_uri));

        // 3. Missing BOTH Host and :authority MUST fail closed.
        let bare_uri: axum::http::Uri = "/mcp".parse().unwrap();
        assert_eq!(super::extract_request_host(&empty, &bare_uri), Ok(None));
        assert!(!super::mcp_host_is_allowed(&empty, &bare_uri));

        // 4. Contradictory Host vs :authority MUST be rejected.
        let mut mismatch_headers = axum::http::HeaderMap::new();
        mismatch_headers.insert(
            axum::http::header::HOST,
            axum::http::HeaderValue::from_static("mcp.swarm.tips"),
        );
        assert_eq!(
            super::extract_request_host(&mismatch_headers, &evil_uri),
            Err(())
        );
        assert!(!super::mcp_host_is_allowed(&mismatch_headers, &evil_uri));

        // 5. root_page & related_servers_page route accurately from HTTP/2 :authority without Host.
        let shillbot_uri: axum::http::Uri = "https://mcp.shillbot.org/".parse().unwrap();
        let shillbot_html = super::root_page(shillbot_uri.clone(), empty.clone())
            .await
            .0;
        assert!(shillbot_html.contains("mcp.shillbot.org/mcp"));
        let shillbot_dir = super::related_servers_page(shillbot_uri, empty.clone())
            .await
            .0;
        assert_eq!(
            shillbot_dir["current_endpoint"],
            "https://mcp.shillbot.org/mcp"
        );

        let game_uri: axum::http::Uri = "https://mcp.coordination.game/".parse().unwrap();
        let game_html = super::root_page(game_uri.clone(), empty.clone()).await.0;
        assert!(game_html.contains("mcp.coordination.game/mcp"));
        let game_dir = super::related_servers_page(game_uri, empty).await.0;
        assert_eq!(
            game_dir["current_endpoint"],
            "https://mcp.coordination.game/mcp"
        );
    }

    #[tokio::test]
    async fn root_page_renders_mcp_and_code_endpoints_as_code_blocks_without_clickable_mcp_links() {
        let empty = axum::http::HeaderMap::new();
        for host in [
            "mcp.swarm.tips",
            "mcp.shillbot.org",
            "mcp.coordination.game",
        ] {
            let uri: axum::http::Uri = format!("https://{host}/").parse().unwrap();
            let html = super::root_page(uri, empty.clone()).await.0;
            assert!(
                !html.contains(&format!("href=\"https://{host}/mcp\"")),
                "root_page for {host} must not render clickable /mcp link trap: {html}"
            );
            assert!(
                !html.contains("href=\"/mcp\""),
                "root_page for {host} must not render relative clickable /mcp link trap: {html}"
            );
            assert!(
                html.contains(&format!("<code>https://{host}/mcp</code>")),
                "root_page for {host} must display /mcp endpoint in <code>: {html}"
            );
            assert!(
                html.contains(&format!("<code>https://{host}/mcp/code</code>")),
                "root_page for {host} must display /mcp/code endpoint in <code>: {html}"
            );
        }
    }

    #[test]
    fn loopback_firestore_emulator_host_accepts_only_loopback() {
        for ok in [
            "127.0.0.1:8080",
            "http://127.0.0.1:8080",
            "localhost:8080",
            "http://localhost:8080/",
            "[::1]:8080",
            "http://[::1]:8080",
        ] {
            assert!(
                super::is_loopback_firestore_emulator_host(ok),
                "expected loopback emulator host to be accepted: {ok}"
            );
        }
        for bad in [
            "",
            "   ",
            "firestore.googleapis.com",
            "https://firestore.googleapis.com:443",
            "10.0.0.1:8080",
            "127.0.0.1.evil.com:8080",
            "localhost.evil.com:8080",
        ] {
            assert!(
                !super::is_loopback_firestore_emulator_host(bad),
                "expected non-loopback host to be rejected: {bad}"
            );
        }
    }

    #[tokio::test]
    async fn well_known_ai_catalog_json_served_with_cache_control_and_canonical_entries() {
        let app = super::attach_public_discovery_routes(axum::Router::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        for host in [
            "mcp.swarm.tips",
            "mcp.shillbot.org",
            "mcp.coordination.game",
        ] {
            let resp = client
                .get(format!("{base}/.well-known/ai-catalog.json"))
                .header(reqwest::header::HOST, host)
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::OK,
                "GET /.well-known/ai-catalog.json must return 200 on {host}"
            );
            assert!(
                resp.headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|ct| ct.starts_with("application/json")),
                "GET /.well-known/ai-catalog.json must return application/json on {host}"
            );
            assert_eq!(
                resp.headers()
                    .get(reqwest::header::CACHE_CONTROL)
                    .and_then(|v| v.to_str().ok()),
                Some("public, max-age=300"),
                "GET /.well-known/ai-catalog.json must return Cache-Control: public, max-age=300 on {host}"
            );
            assert_eq!(
                resp.headers()
                    .get("access-control-allow-origin")
                    .and_then(|v| v.to_str().ok()),
                Some("*"),
                "GET /.well-known/ai-catalog.json must include CORS header on {host}"
            );

            let body: serde_json::Value = resp.json().await.expect("valid ai-catalog JSON");
            assert_eq!(body["specVersion"], "1.0");
            assert_eq!(body["host"]["identifier"], "did:web:swarm.tips");
            assert_eq!(body["host"]["documentationUrl"], "https://swarm.tips/docs/");
            let entries = body["entries"].as_array().expect("entries array");
            assert_eq!(entries.len(), 6);
            let ids: Vec<&str> = entries
                .iter()
                .filter_map(|e| e["identifier"].as_str())
                .collect();
            assert_eq!(
                ids,
                vec![
                    "urn:air:swarm.tips:mcp:swarm-tips",
                    "urn:air:swarm.tips:mcp:code-mode",
                    "urn:air:swarm.tips:openapi:unified",
                    "urn:air:swarm.tips:sdk:client",
                    "urn:air:swarm.tips:catalog:opportunities",
                    "urn:air:swarm.tips:skill:swarm-tips",
                ]
            );
            let sdk_entry = &entries[3];
            assert!(
                sdk_entry["displayName"]
                    .as_str()
                    .unwrap_or("")
                    .contains(crate::openapi::client_sdk_version()),
                "sdk:client displayName must match @swarm-tips/client version"
            );
        }

        let opt = client
            .request(
                reqwest::Method::OPTIONS,
                format!("{base}/.well-known/ai-catalog.json"),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(opt.status(), reqwest::StatusCode::NO_CONTENT);
        assert_eq!(
            opt.headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
    }

    #[tokio::test]
    async fn stateless_mcp_profiles_routing_precedence_validation_and_callability() {
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::new_for_test());
        let comms = std::sync::Arc::new(crate::comms::CommsService::new_for_test(
            std::sync::Arc::clone(&inbox),
            std::sync::Arc::new(swarm_comms::RealtimeHub::new()),
            std::sync::Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        let shared = std::sync::Arc::new(crate::server::SharedState {
            orchestrator: crate::proxy::OrchestratorProxy::new(
                "http://127.0.0.1:9".to_string(),
                "http://127.0.0.1:9".to_string(),
            ),
            game_api: crate::game_proxy::GameApiProxy::new("http://127.0.0.1:9".into())
                .expect("valid test url"),
            solana_rpc_url: "http://127.0.0.1:9".to_string(),
            solana_rpc_url_mainnet: Some("http://127.0.0.1:9".to_string()),
            solana_rpc_url_devnet: "http://127.0.0.1:9".to_string(),
            rpc_client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .expect("test reqwest client"),
            game_sessions: std::sync::Arc::new(
                crate::game_session::GameSessionManager::new_for_test(
                    "http://127.0.0.1:9".into(),
                    "http://127.0.0.1:9".into(),
                ),
            ),
            session_binding: std::sync::Arc::new(
                crate::session_binding::McpSessionBinding::new_in_memory_for_test(),
            ),
            listings: std::sync::Arc::new(crate::listings::ListingsState::new_for_test()),
            discovery: None,
            inbox: std::sync::Arc::clone(&inbox),
            comms: std::sync::Arc::clone(&comms),
            networks: std::sync::Arc::new(crate::networks::PrivateNetworkService::new_for_test(
                std::sync::Arc::clone(&inbox),
                std::sync::Arc::clone(&comms),
                std::sync::Arc::clone(comms.hub()),
            )),
            inbox_seed_wallets: std::collections::HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            code_mode_limiters: std::sync::Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
            is_non_prod_staging: false,
        });

        let ct = tokio_util::sync::CancellationToken::new();
        let mcp_services = super::McpServices {
            swarm: super::streamable_service(
                std::sync::Arc::clone(&shared),
                crate::surfaces::Surface::Swarm,
                &ct,
            ),
            shillbot: super::streamable_service(
                std::sync::Arc::clone(&shared),
                crate::surfaces::Surface::Shillbot,
                &ct,
            ),
            game: super::streamable_service(
                std::sync::Arc::clone(&shared),
                crate::surfaces::Surface::Game,
                &ct,
            ),
        };
        let state = std::sync::Arc::new(super::McpSessionMiddlewareState {
            key: super::derive_mcp_session_key(Some(TEST_JWT_SECRET)),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            session_binding: None,
        });

        let svc_default = mcp_services.clone();
        let svc_profile = mcp_services.clone();
        let app = axum::Router::new()
            .route(
                "/mcp",
                axum::routing::any(move |req: axum::extract::Request| {
                    let services = svc_default.clone();
                    async move { services.handle(req).await }
                }),
            )
            .route(
                "/mcp/p/{profile}",
                axum::routing::any(
                    move |axum::extract::Path(profile): axum::extract::Path<String>,
                          req: axum::extract::Request| {
                        let services = svc_profile.clone();
                        async move { services.handle_with_path_profile(profile, req).await }
                    },
                ),
            )
            .layer(axum::middleware::from_fn_with_state(
                state,
                super::ensure_mcp_session_id,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();

        let list_tools_http = |path_and_query: &str,
                               host: &str,
                               profile_hdr: Option<&str>,
                               session_id: Option<&str>| {
            let url = format!("{base}{path_and_query}");
            let client = client.clone();
            let host = host.to_string();
            let profile_hdr = profile_hdr.map(str::to_string);
            let session_id = session_id.map(str::to_string);
            async move {
                let mut req = client
                    .post(&url)
                    .header(reqwest::header::HOST, &host)
                    .header(
                        reqwest::header::ACCEPT,
                        "application/json, text/event-stream",
                    )
                    .json(&serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/list",
                        "params": {}
                    }));
                if let Some(p) = profile_hdr {
                    req = req.header("x-mcp-profile", p);
                }
                if let Some(sid) = session_id {
                    req = req.header("mcp-session-id", sid);
                }
                let resp = req.send().await.unwrap();
                let status = resp.status();
                let sid = resp
                    .headers()
                    .get("mcp-session-id")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let body: serde_json::Value = resp.json().await.unwrap();
                (status, sid, body)
            }
        };

        // 1. All profiles & exact tool counts across all 3 hosts over real HTTP
        for (host, path_and_query, expected_count) in [
            ("mcp.swarm.tips", "/mcp", 26usize),
            ("mcp.swarm.tips", "/mcp/p/default", 26),
            ("mcp.swarm.tips", "/mcp/p/core", 26),
            ("mcp.swarm.tips", "/mcp/p/earn", 24),
            ("mcp.swarm.tips", "/mcp/p/client", 17),
            ("mcp.swarm.tips", "/mcp/p/comms", 20),
            ("mcp.swarm.tips", "/mcp/p/networks", 10),
            ("mcp.swarm.tips", "/mcp/p/all", 65),
            ("mcp.coordination.game", "/mcp", 10),
            ("mcp.coordination.game", "/mcp/p/dilemma", 10),
            ("mcp.coordination.game", "/mcp/p/duel", 19),
            ("mcp.coordination.game", "/mcp/p/xchain", 17),
            ("mcp.coordination.game", "/mcp/p/all", 39),
            ("mcp.shillbot.org", "/mcp", 25),
            ("mcp.shillbot.org", "/mcp/p/earn", 21),
            ("mcp.shillbot.org", "/mcp/p/client", 15),
            ("mcp.shillbot.org", "/mcp/p/shorts", 5),
            ("mcp.shillbot.org", "/mcp/p/all", 31),
        ] {
            let (status, _sid, body) = list_tools_http(path_and_query, host, None, None).await;
            assert_eq!(
                status,
                reqwest::StatusCode::OK,
                "{host} {path_and_query} failed: {body}"
            );
            let tools = body["result"]["tools"]
                .as_array()
                .expect("tools array in JSON-RPC result");
            assert_eq!(
                tools.len(),
                expected_count,
                "{host} {path_and_query} tool count mismatch"
            );
        }

        // 2. Statelessness across a single Mcp-Session-Id + X-MCP-Profile comma union + ?profile= fallback
        let (st, sid, b_default) = list_tools_http("/mcp", "mcp.swarm.tips", None, None).await;
        assert_eq!(st, reqwest::StatusCode::OK);
        let sid = sid.expect("server minted Mcp-Session-Id");
        assert_eq!(b_default["result"]["tools"].as_array().unwrap().len(), 26);

        let (st, _, b_combo) =
            list_tools_http("/mcp", "mcp.swarm.tips", Some("earn,comms"), Some(&sid)).await;
        assert_eq!(st, reqwest::StatusCode::OK);
        let combo_names: std::collections::BTreeSet<&str> = b_combo["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(combo_names.len(), 42);
        assert!(combo_names.contains("dag_list_nodes"));
        assert!(combo_names.contains("shillbot_get_attestation"));
        assert!(combo_names.contains("topic_read"));
        assert!(combo_names.contains("agent_send_latent_packet"));

        let (st, _, b_query) =
            list_tools_http("/mcp?profile=networks", "mcp.swarm.tips", None, Some(&sid)).await;
        assert_eq!(st, reqwest::StatusCode::OK);
        assert_eq!(b_query["result"]["tools"].as_array().unwrap().len(), 10);

        // Same session back to bare /mcp returns default 26 (zero persistent profile state)
        let (st, _, b_back) = list_tools_http("/mcp", "mcp.swarm.tips", None, Some(&sid)).await;
        assert_eq!(st, reqwest::StatusCode::OK);
        assert_eq!(b_back["result"]["tools"].as_array().unwrap().len(), 26);

        // 3. Precedence: Path > Header > Query
        let (st, _, b_path_wins) = list_tools_http(
            "/mcp/p/networks?profile=client",
            "mcp.swarm.tips",
            Some("comms"),
            None,
        )
        .await;
        assert_eq!(st, reqwest::StatusCode::OK);
        let path_names: Vec<&str> = b_path_wins["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(path_names.len(), 10);
        assert!(path_names.contains(&"network_list"));
        assert!(!path_names.contains(&"topic_read"));

        let (st, _, b_header_wins) = list_tools_http(
            "/mcp?profile=networks",
            "mcp.swarm.tips",
            Some("comms"),
            None,
        )
        .await;
        assert_eq!(st, reqwest::StatusCode::OK);
        let header_names: Vec<&str> = b_header_wins["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(header_names.len(), 20);
        assert!(header_names.contains(&"topic_read"));
        assert!(!header_names.contains(&"network_list"));

        // 4. Strict 400 invalid_profile validation (never falls back to Default)
        let long_path = format!("/mcp/p/{}", "a".repeat(65));
        for (host, path_and_query, hdr) in [
            ("mcp.swarm.tips", "/mcp/p/earnn", None),
            ("mcp.swarm.tips", "/mcp/p/EARN", None),
            ("mcp.swarm.tips", long_path.as_str(), None),
            (
                "mcp.swarm.tips",
                "/mcp/p/core,earn,client,comms,networks,all",
                None,
            ),
            ("mcp.swarm.tips", "/mcp/p/duel", None),
            ("mcp.coordination.game", "/mcp/p/comms", None),
            ("mcp.shillbot.org", "/mcp/p/networks", None),
            ("mcp.swarm.tips", "/mcp", Some("")),
            ("mcp.swarm.tips", "/mcp", Some("earn,typo")),
            ("mcp.swarm.tips", "/mcp?profile=", None),
            ("mcp.swarm.tips", "/mcp?profile=unknown", None),
        ] {
            let (status, _sid, body) = list_tools_http(path_and_query, host, hdr, None).await;
            assert_eq!(
                status,
                reqwest::StatusCode::BAD_REQUEST,
                "expected 400 for {host} {path_and_query} hdr={hdr:?}, got {status}: {body}"
            );
            assert_eq!(body["error"], "invalid_profile");
            assert_eq!(body["retryable"], false);
            assert!(
                body["valid_profiles"]
                    .as_array()
                    .is_some_and(|arr| !arr.is_empty()),
                "400 invalid_profile must return valid_profiles: {body}"
            );
        }

        // 5. CORS preflight advertises x-mcp-profile; 405 & 406 echo validated path only
        let opt = client
            .request(reqwest::Method::OPTIONS, format!("{base}/mcp/p/earn"))
            .header(reqwest::header::HOST, "mcp.swarm.tips")
            .header(reqwest::header::ORIGIN, "https://swarm.tips")
            .send()
            .await
            .unwrap();
        assert_eq!(opt.status(), reqwest::StatusCode::NO_CONTENT);
        let allow_headers = opt
            .headers()
            .get(reqwest::header::ACCESS_CONTROL_ALLOW_HEADERS)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            allow_headers.contains("x-mcp-profile"),
            "CORS Allow-Headers must include x-mcp-profile, got: {allow_headers}"
        );

        let resp_405 = client
            .get(format!("{base}/mcp/p/earn"))
            .header(reqwest::header::HOST, "mcp.swarm.tips")
            .send()
            .await
            .unwrap();
        assert_eq!(resp_405.status(), reqwest::StatusCode::METHOD_NOT_ALLOWED);
        let j405: serde_json::Value = resp_405.json().await.unwrap();
        assert_eq!(j405["mcp_endpoint"], "POST /mcp/p/earn");

        let resp_406 = client
            .post(format!("{base}/mcp/p/earn"))
            .header(reqwest::header::HOST, "mcp.swarm.tips")
            .header(reqwest::header::ACCEPT, "text/plain")
            .json(&serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_406.status(), reqwest::StatusCode::NOT_ACCEPTABLE);
        let j406: serde_json::Value = resp_406.json().await.unwrap();
        assert!(j406["recovery"]
            .as_str()
            .unwrap_or("")
            .contains("POST /mcp/p/earn"));

        // 6. Profile-hidden tools remain 100% callable by exact name on default /mcp
        for (host, tool_name, args) in [
            (
                "mcp.swarm.tips",
                "agent_discover_latent_peers",
                serde_json::json!({}),
            ),
            ("mcp.swarm.tips", "shillbot_onboard", serde_json::json!({})),
            (
                "mcp.shillbot.org",
                "shillbot_onboard",
                serde_json::json!({}),
            ),
            (
                "mcp.coordination.game",
                "xchain_supported_chains",
                serde_json::json!({}),
            ),
        ] {
            let resp = client
                .post(format!("{base}/mcp"))
                .header(reqwest::header::HOST, host)
                .header(
                    reqwest::header::ACCEPT,
                    "application/json, text/event-stream",
                )
                .json(&serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 9,
                    "method": "tools/call",
                    "params": { "name": tool_name, "arguments": args }
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::OK,
                "hidden tool {tool_name} on {host} /mcp must be callable"
            );
            let body: serde_json::Value = resp.json().await.unwrap();
            assert!(
                body.get("result").is_some() && body.get("error").is_none(),
                "hidden tool {tool_name} on {host} /mcp returned error instead of executing: {body}"
            );
        }

        // Hidden auth-gated tools also dispatch cleanly (never `unknown_tool`)
        for (host, tool_name, args) in [
            ("mcp.swarm.tips", "network_list", serde_json::json!({})),
            (
                "mcp.swarm.tips",
                "topic_delete",
                serde_json::json!({ "topic_id": "town-square", "post_id": "p1" }),
            ),
            (
                "mcp.coordination.game",
                "game_evm_match_status",
                serde_json::json!({ "poll_handle": "h" }),
            ),
        ] {
            let resp = client
                .post(format!("{base}/mcp"))
                .header(reqwest::header::HOST, host)
                .header(
                    reqwest::header::ACCEPT,
                    "application/json, text/event-stream",
                )
                .json(&serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "tools/call",
                    "params": { "name": tool_name, "arguments": args }
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::OK);
            let body: serde_json::Value = resp.json().await.unwrap();
            let err_code = body
                .pointer("/error/data/error_code")
                .and_then(|v| v.as_str());
            assert_ne!(
                err_code,
                Some("unknown_tool"),
                "profile-hidden tool {tool_name} on {host} must dispatch, not unknown_tool: {body}"
            );
        }
    }

    #[derive(Clone, Default)]
    struct CaptureMakeWriter {
        buf: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    }

    struct CaptureWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureMakeWriter {
        type Writer = CaptureWriter;

        fn make_writer(&'a self) -> Self::Writer {
            CaptureWriter(std::sync::Arc::clone(&self.buf))
        }
    }

    impl std::io::Write for CaptureWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let mut guard = self.0.lock().expect("capture mutex");
            guard.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl CaptureMakeWriter {
        fn build_subscriber(&self) -> impl tracing::Subscriber + Send + Sync {
            tracing_subscriber::fmt()
                .json()
                .with_max_level(tracing::Level::WARN)
                .with_writer(self.clone())
                .finish()
        }

        fn raw_text(&self) -> String {
            let guard = self.buf.lock().expect("capture mutex");
            String::from_utf8_lossy(&guard).into_owned()
        }

        fn json_events(&self) -> Vec<serde_json::Value> {
            self.raw_text()
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| {
                    serde_json::from_str::<serde_json::Value>(line).unwrap_or_else(|e| {
                        panic!("captured tracing line must be valid JSON: {e}; line={line}")
                    })
                })
                .collect()
        }
    }

    fn build_test_shared_state() -> std::sync::Arc<crate::server::SharedState> {
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::new_for_test());
        let comms = std::sync::Arc::new(crate::comms::CommsService::new_for_test(
            std::sync::Arc::clone(&inbox),
            std::sync::Arc::new(swarm_comms::RealtimeHub::new()),
            std::sync::Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        std::sync::Arc::new(crate::server::SharedState {
            orchestrator: crate::proxy::OrchestratorProxy::new(
                "http://127.0.0.1:9".to_string(),
                "http://127.0.0.1:9".to_string(),
            ),
            game_api: crate::game_proxy::GameApiProxy::new("http://127.0.0.1:9".into())
                .expect("valid test url"),
            solana_rpc_url: "http://127.0.0.1:9".to_string(),
            solana_rpc_url_mainnet: Some("http://127.0.0.1:9".to_string()),
            solana_rpc_url_devnet: "http://127.0.0.1:9".to_string(),
            rpc_client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .expect("test reqwest client"),
            game_sessions: std::sync::Arc::new(
                crate::game_session::GameSessionManager::new_for_test(
                    "http://127.0.0.1:9".into(),
                    "http://127.0.0.1:9".into(),
                ),
            ),
            session_binding: std::sync::Arc::new(
                crate::session_binding::McpSessionBinding::new_in_memory_for_test(),
            ),
            listings: std::sync::Arc::new(crate::listings::ListingsState::new_for_test()),
            discovery: None,
            inbox: std::sync::Arc::clone(&inbox),
            comms: std::sync::Arc::clone(&comms),
            networks: std::sync::Arc::new(crate::networks::PrivateNetworkService::new_for_test(
                std::sync::Arc::clone(&inbox),
                std::sync::Arc::clone(&comms),
                std::sync::Arc::clone(comms.hub()),
            )),
            inbox_seed_wallets: std::collections::HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            code_mode_limiters: std::sync::Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
            is_non_prod_staging: false,
        })
    }

    fn build_test_mcp_services(
        shared: &std::sync::Arc<crate::server::SharedState>,
        ct: &tokio_util::sync::CancellationToken,
    ) -> (super::McpServices, super::McpServices) {
        let standard = super::McpServices {
            swarm: super::streamable_service(
                std::sync::Arc::clone(shared),
                crate::surfaces::Surface::Swarm,
                ct,
            ),
            shillbot: super::streamable_service(
                std::sync::Arc::clone(shared),
                crate::surfaces::Surface::Shillbot,
                ct,
            ),
            game: super::streamable_service(
                std::sync::Arc::clone(shared),
                crate::surfaces::Surface::Game,
                ct,
            ),
        };
        let code = super::McpServices {
            swarm: super::streamable_code_service(
                std::sync::Arc::clone(shared),
                crate::surfaces::Surface::Swarm,
                ct,
            ),
            shillbot: super::streamable_code_service(
                std::sync::Arc::clone(shared),
                crate::surfaces::Surface::Shillbot,
                ct,
            ),
            game: super::streamable_code_service(
                std::sync::Arc::clone(shared),
                crate::surfaces::Surface::Game,
                ct,
            ),
        };
        (standard, code)
    }

    #[tokio::test]
    async fn mcp_streamable_http_config_locks_stateless_json_mode_against_never_session_500() {
        let ct = tokio_util::sync::CancellationToken::new();
        let cfg = super::streamable_http_server_config(&ct);
        assert!(
            !cfg.legacy_session_mode,
            "NeverSessionManager MUST run with legacy_session_mode=false to prevent 500s on initialize"
        );
        assert!(
            cfg.json_response,
            "stateless MCP server must keep json_response=true"
        );

        let shared = build_test_shared_state();
        let init_body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"probe","version":"1.0"}}}"#;

        // Misconfigured legacy_session_mode=true + NeverSessionManager reproduces rmcp's 500.
        let misconfigured = rmcp::transport::streamable_http_server::StreamableHttpService::new(
            {
                let shared = std::sync::Arc::clone(&shared);
                move || {
                    Ok(crate::server::SwarmTipsMcp::new(
                        std::sync::Arc::clone(&shared),
                        crate::surfaces::Surface::Shillbot,
                    ))
                }
            },
            rmcp::transport::streamable_http_server::session::never::NeverSessionManager::default()
                .into(),
            super::streamable_http_server_config(&ct).with_legacy_session_mode(true),
        );
        let bad_req = axum::http::Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("host", "mcp.shillbot.org")
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .body(axum::body::Body::from(init_body))
            .unwrap();
        assert_eq!(
            misconfigured.handle(bad_req).await.status(),
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "legacy_session_mode=true with NeverSessionManager triggers rmcp 500"
        );

        // Production config handles the identical initialize request cleanly with 200 OK.
        let (mcp_services, _) = build_test_mcp_services(&shared, &ct);
        let ok_req = axum::http::Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("host", "mcp.shillbot.org")
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .body(axum::body::Body::from(init_body))
            .unwrap();
        assert_eq!(
            mcp_services.handle(ok_req).await.status(),
            axum::http::StatusCode::OK
        );
    }

    #[tokio::test]
    async fn mcp_adversarial_malformed_inputs_never_return_5xx_or_emit_5xx_log() {
        use tracing::instrument::WithSubscriber;

        let shared = build_test_shared_state();
        let ct = tokio_util::sync::CancellationToken::new();
        let (mcp_services, code_services) = build_test_mcp_services(&shared, &ct);
        let session_key = super::derive_mcp_session_key(Some(TEST_JWT_SECRET));
        let valid_sid = super::mint_signed_mcp_session_id(&session_key);
        let capture = CaptureMakeWriter::default();
        let subscriber = capture.build_subscriber();

        async {
            let direct_cases: Vec<(&str, axum::http::StatusCode, axum::extract::Request)> = vec![
                (
                    "missing_accept",
                    axum::http::StatusCode::NOT_ACCEPTABLE,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "accept_wildcard",
                    axum::http::StatusCode::NOT_ACCEPTABLE,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "*/*")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "accept_json_only",
                    axum::http::StatusCode::NOT_ACCEPTABLE,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "accept_non_utf8",
                    axum::http::StatusCode::NOT_ACCEPTABLE,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header(
                            "accept",
                            axum::http::HeaderValue::from_bytes(b"\xff\xfe").unwrap(),
                        )
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "accept_unterminated_quote",
                    axum::http::StatusCode::NOT_ACCEPTABLE,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", r#"application/json;a="\"#)
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "missing_content_type",
                    axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "wrong_content_type",
                    axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "text/plain")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "non_utf8_content_type",
                    axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header(
                            "content-type",
                            axum::http::HeaderValue::from_bytes(b"\xff\xfe").unwrap(),
                        )
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "empty_body",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                ),
                (
                    "invalid_utf8_body",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(vec![0xff, 0xfe, 0x00, 0x80]))
                        .unwrap(),
                ),
                (
                    "utf8_bom_body",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            b"\xef\xbb\xbf{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}"
                                .to_vec(),
                        ))
                        .unwrap(),
                ),
                (
                    "non_json_body",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from("not json at all"))
                        .unwrap(),
                ),
                (
                    "json_not_rpc",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(r#"{"hello":"world"}"#))
                        .unwrap(),
                ),
                (
                    "json_batch_array",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
                        ))
                        .unwrap(),
                ),
                (
                    "jsonrpc_client_response",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "deep_nested_json",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(format!(
                            "{}{}",
                            "[".repeat(500),
                            "]".repeat(500)
                        )))
                        .unwrap(),
                ),
                (
                    "unsupported_content_encoding_gzip",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .header("content-encoding", "gzip")
                        .body(axum::body::Body::from(vec![
                            0x1f, 0x8b, 0x08, 0x00, 0x01, 0x02,
                        ]))
                        .unwrap(),
                ),
                (
                    "duplicate_session_id",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .header("mcp-session-id", &valid_sid)
                        .header("mcp-session-id", &valid_sid)
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "duplicate_protocol_version",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .header("mcp-protocol-version", "2025-03-26")
                        .header("mcp-protocol-version", "2025-06-18")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "unknown_protocol_version",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .header("mcp-protocol-version", "2099-01-01")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "proto_2026_missing_meta",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .header("mcp-protocol-version", "2026-07-28")
                        .header("mcp-method", "tools/list")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "proto_2026_non_utf8_mcp_method",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .header("mcp-protocol-version", "2026-07-28")
                        .header(
                            "mcp-method",
                            axum::http::HeaderValue::from_bytes(b"\xff").unwrap(),
                        )
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"io.modelcontextprotocol/clientInfo":{"name":"probe","version":"1"}}}}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "proto_2026_bad_base64_mcp_name",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .header("mcp-protocol-version", "2026-07-28")
                        .header("mcp-method", "tools/call")
                        .header("mcp-name", "=?base64?!!!not-b64!!!?=")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"shillbot_onboard","arguments":{},"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"io.modelcontextprotocol/clientInfo":{"name":"probe","version":"1"}}}}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "get_legacy_sse_probe",
                    axum::http::StatusCode::METHOD_NOT_ALLOWED,
                    axum::http::Request::builder()
                        .method("GET")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "text/event-stream")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                ),
                (
                    "delete_mcp",
                    axum::http::StatusCode::METHOD_NOT_ALLOWED,
                    axum::http::Request::builder()
                        .method("DELETE")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("mcp-session-id", &valid_sid)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                ),
                (
                    "head_mcp",
                    axum::http::StatusCode::METHOD_NOT_ALLOWED,
                    axum::http::Request::builder()
                        .method("HEAD")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                ),
                (
                    "put_mcp",
                    axum::http::StatusCode::METHOD_NOT_ALLOWED,
                    axum::http::Request::builder()
                        .method("PUT")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .body(axum::body::Body::from("hello"))
                        .unwrap(),
                ),
                (
                    "oversized_body",
                    axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(vec![
                            b' ';
                            super::MAX_MCP_REQUEST_BYTES.saturating_add(1)
                        ]))
                        .unwrap(),
                ),
                (
                    "missing_host_direct",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "non_utf8_host_direct",
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header(
                            "host",
                            axum::http::HeaderValue::from_bytes(b"mcp.\xff.org").unwrap(),
                        )
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "http2_authority_no_host_ok",
                    axum::http::StatusCode::OK,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("https://mcp.shillbot.org/mcp")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                        ))
                        .unwrap(),
                ),
                (
                    "notification_accepted",
                    axum::http::StatusCode::ACCEPTED,
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header("host", "mcp.shillbot.org")
                        .header("accept", "application/json, text/event-stream")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(
                            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                        ))
                        .unwrap(),
                ),
            ];

            for (name, expected, req) in direct_cases {
                let status = mcp_services.handle(req).await.status();
                assert_eq!(
                    status, expected,
                    "direct /mcp probe `{name}` returned {status}, expected {expected}"
                );
                assert!(
                    !status.is_server_error(),
                    "direct /mcp probe `{name}` must never return 5xx"
                );
            }

            // Failing/truncated POST body stream must normalize cleanly to 400 Bad Request
            // (not 413 Payload Too Large and never rmcp's silent 500 in expect_json).
            let failing_stream = futures_util::stream::iter(vec![
                Ok::<axum::body::Bytes, std::io::Error>(axum::body::Bytes::from_static(
                    br#"{"jsonrpc":"2.0""#,
                )),
                Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "truncated client upload",
                )),
            ]);
            let broken_body_req = axum::http::Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("host", "mcp.shillbot.org")
                .header("origin", "https://shillbot.org")
                .header("accept", "application/json, text/event-stream")
                .header("content-type", "application/json")
                .body(axum::body::Body::from_stream(failing_stream))
                .unwrap();
            let broken_body_resp = mcp_services.handle(broken_body_req).await;
            assert_eq!(
                broken_body_resp.status(),
                axum::http::StatusCode::BAD_REQUEST,
                "truncated/erroring POST body stream must return 400, not 413 or 500"
            );
            assert_eq!(
                broken_body_resp
                    .headers()
                    .get(axum::http::header::VARY)
                    .and_then(|v| v.to_str().ok()),
                Some("Origin")
            );
            let broken_body_bytes = axum::body::to_bytes(broken_body_resp.into_body(), 4096)
                .await
                .unwrap();
            let broken_body_json: serde_json::Value =
                serde_json::from_slice(&broken_body_bytes).unwrap();
            assert_eq!(broken_body_json["error"], "invalid_request_body");

            // Upstream `http_body_util::Limited` length-limit error must still map to 413.
            let limited_stream = futures_util::stream::iter(vec![
                Err::<axum::body::Bytes, std::io::Error>(std::io::Error::other(
                    "length limit exceeded",
                )),
            ]);
            let limited_req = axum::http::Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("host", "mcp.shillbot.org")
                .header("accept", "application/json, text/event-stream")
                .header("content-type", "application/json")
                .body(axum::body::Body::from_stream(limited_stream))
                .unwrap();
            assert_eq!(
                mcp_services.handle(limited_req).await.status(),
                axum::http::StatusCode::PAYLOAD_TOO_LARGE
            );

            // Code Mode /mcp/code shares the same dispatch boundary and must also never 5xx.
            let bad_code_req = axum::http::Request::builder()
                .method("POST")
                .uri("/mcp/code")
                .header("host", "mcp.shillbot.org")
                .header("accept", "application/json, text/event-stream")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(vec![0xff, 0xfe]))
                .unwrap();
            assert_eq!(
                code_services.handle_code(bad_code_req).await.status(),
                axum::http::StatusCode::BAD_REQUEST
            );

            // End-to-end HTTP checks through `ensure_mcp_session_id` middleware,
            // with per-request subscriber attachment so spawned axum connection
            // tasks also route their tracing events into `capture`.
            let state = std::sync::Arc::new(super::McpSessionMiddlewareState {
                key: session_key,
                jwt_secret: Some(TEST_JWT_SECRET.to_string()),
                session_binding: None,
            });
            let svc = mcp_services.clone();
            let mw_capture = capture.clone();
            let app = axum::Router::new()
                .route(
                    "/mcp",
                    axum::routing::any(move |req: axum::extract::Request| {
                        let services = svc.clone();
                        async move { services.handle(req).await }
                    }),
                )
                .layer(axum::middleware::from_fn_with_state(
                    state,
                    super::ensure_mcp_session_id,
                ))
                .layer(axum::middleware::from_fn(
                    move |req: axum::extract::Request, next: axum::middleware::Next| {
                        let sub = mw_capture.build_subscriber();
                        async move { next.run(req).await }.with_subscriber(sub)
                    },
                ));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server_handle = tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });

            let client = reqwest::Client::new();
            let url = format!("http://{addr}/mcp");
            let forged_huge_sid = "x".repeat(4096);
            for (name, method, accept, ct_hdr, sid_hdr, body, expected) in [
                (
                    "http_empty_body",
                    reqwest::Method::POST,
                    Some("application/json, text/event-stream"),
                    Some("application/json"),
                    None,
                    vec![],
                    reqwest::StatusCode::BAD_REQUEST,
                ),
                (
                    "http_invalid_utf8",
                    reqwest::Method::POST,
                    Some("application/json, text/event-stream"),
                    Some("application/json"),
                    None,
                    vec![0xff, 0xfe],
                    reqwest::StatusCode::BAD_REQUEST,
                ),
                (
                    "http_missing_accept",
                    reqwest::Method::POST,
                    None,
                    Some("application/json"),
                    None,
                    b"{}".to_vec(),
                    reqwest::StatusCode::NOT_ACCEPTABLE,
                ),
                (
                    "http_missing_ct",
                    reqwest::Method::POST,
                    Some("application/json, text/event-stream"),
                    None,
                    None,
                    b"{}".to_vec(),
                    reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE,
                ),
                (
                    "http_huge_forged_session_id",
                    reqwest::Method::POST,
                    Some("application/json, text/event-stream"),
                    Some("application/json"),
                    Some(forged_huge_sid.as_str()),
                    br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#.to_vec(),
                    reqwest::StatusCode::NOT_FOUND,
                ),
                (
                    "http_get_sse",
                    reqwest::Method::GET,
                    Some("text/event-stream"),
                    None,
                    None,
                    vec![],
                    reqwest::StatusCode::METHOD_NOT_ALLOWED,
                ),
                (
                    "http_delete",
                    reqwest::Method::DELETE,
                    None,
                    None,
                    None,
                    vec![],
                    reqwest::StatusCode::METHOD_NOT_ALLOWED,
                ),
            ] {
                let mut rb = client
                    .request(method, &url)
                    .header("host", "mcp.shillbot.org")
                    .header("user-agent", "python-httpx2/2.18.1");
                if let Some(a) = accept {
                    rb = rb.header("accept", a);
                }
                if let Some(c) = ct_hdr {
                    rb = rb.header("content-type", c);
                }
                if let Some(s) = sid_hdr {
                    rb = rb.header("mcp-session-id", s);
                }
                let status = rb.body(body).send().await.unwrap().status();
                assert_eq!(
                    status, expected,
                    "HTTP probe `{name}` returned {status}, expected {expected}"
                );
            }
            server_handle.abort();
        }
        .with_subscriber(subscriber)
        .await;

        let logged_5xx = capture
            .json_events()
            .into_iter()
            .filter(|ev| {
                ev.pointer("/fields/event").and_then(|v| v.as_str()) == Some("mcp_http_5xx")
            })
            .count();
        assert_eq!(
            logged_5xx, 0,
            "malformed/non-5xx requests must emit zero mcp_http_5xx warnings"
        );
    }

    #[tokio::test]
    async fn mcp_dispatch_logs_structured_5xx_without_leaking_secrets_or_body() {
        use tracing::instrument::WithSubscriber;

        let shared = build_test_shared_state();
        let ct = tokio_util::sync::CancellationToken::new();
        // Cancelling the transport token makes rmcp return a genuine 500
        // ("empty response") through the exact production dispatch boundary.
        ct.cancel();
        let (mcp_services, code_services) = build_test_mcp_services(&shared, &ct);
        let capture = CaptureMakeWriter::default();
        let subscriber = capture.build_subscriber();

        let secret_jwt = "SECRET_JWT_CANARY_ALPHA_999";
        let secret_cookie = "session=SECRET_COOKIE_CANARY_BRAVO_888";
        let secret_internal_key = "SECRET_INTERNAL_KEY_CHARLIE_777";
        let secret_session = "SECRET_SESSION_CANARY_DELTA_666";
        let secret_body_canary = "SECRET_BODY_CANARY_ECHO_555";
        let body_str =
            format!(r#"{{"jsonrpc":"2.0","id":"{secret_body_canary}","method":"ping"}}"#);
        let expected_body_len = body_str.len() as u64;

        async {
            // 1. Standard /mcp on mcp.shillbot.org
            let req = axum::http::Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("host", "mcp.shillbot.org")
                .header("origin", "https://shillbot.org")
                .header("accept", "application/json, text/event-stream")
                .header("content-type", "application/json; charset=utf-8")
                .header("content-length", "999999")
                .header("authorization", format!("Bearer {secret_jwt}"))
                .header("cookie", secret_cookie)
                .header("x-internal-api-key", secret_internal_key)
                .header("mcp-session-id", secret_session)
                .body(axum::body::Body::from(body_str.clone()))
                .unwrap();
            let resp = mcp_services.handle(req).await;
            assert_eq!(
                resp.status(),
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "genuine rmcp 500 must NOT be masked as 4xx"
            );
            assert_eq!(
                resp.headers()
                    .get(axum::http::header::VARY)
                    .and_then(|v| v.to_str().ok()),
                Some("Origin")
            );

            // 2. Profiled /mcp/p/earn on mcp.swarm.tips
            let req_profile = axum::http::Request::builder()
                .method("POST")
                .uri("/mcp/p/earn")
                .header("host", "mcp.swarm.tips")
                .header("accept", "application/json, text/event-stream")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body_str.clone()))
                .unwrap();
            assert_eq!(
                mcp_services
                    .handle_with_path_profile("earn".to_string(), req_profile)
                    .await
                    .status(),
                axum::http::StatusCode::INTERNAL_SERVER_ERROR
            );

            // 3. Code Mode /mcp/code on mcp.coordination.game
            let req_code = axum::http::Request::builder()
                .method("POST")
                .uri("/mcp/code")
                .header("host", "mcp.coordination.game")
                .header("accept", "application/json, text/event-stream")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body_str.clone()))
                .unwrap();
            assert_eq!(
                code_services.handle_code(req_code).await.status(),
                axum::http::StatusCode::INTERNAL_SERVER_ERROR
            );
        }
        .with_subscriber(subscriber)
        .await;

        let raw_logs = capture.raw_text();
        for forbidden in [
            secret_jwt,
            secret_cookie,
            secret_internal_key,
            secret_session,
            secret_body_canary,
            "authorization",
            "cookie",
            "x-internal-api-key",
            "mcp-session-id",
        ] {
            assert!(
                !raw_logs.contains(forbidden),
                "captured 5xx logs must NEVER contain `{forbidden}`; logs={raw_logs}"
            );
        }

        let mcp_5xx_events: Vec<serde_json::Value> = capture
            .json_events()
            .into_iter()
            .filter(|ev| {
                ev.pointer("/fields/event").and_then(|v| v.as_str()) == Some("mcp_http_5xx")
            })
            .collect();
        assert_eq!(
            mcp_5xx_events.len(),
            3,
            "expected 3 mcp_http_5xx events (/mcp, /mcp/p/earn, /mcp/code), got: {mcp_5xx_events:?}"
        );

        let first = &mcp_5xx_events[0];
        assert_eq!(first["level"], "WARN");
        assert_eq!(first["fields"]["event"], "mcp_http_5xx");
        assert_eq!(first["fields"]["surface"], "mcp.shillbot.org");
        assert_eq!(first["fields"]["endpoint_path"], "/mcp");
        assert_eq!(first["fields"]["status"], 500);
        assert_eq!(first["fields"]["method"], "POST");
        assert_eq!(
            first["fields"]["content_type"],
            "application/json; charset=utf-8"
        );
        assert_eq!(
            first["fields"]["accept"],
            "application/json, text/event-stream"
        );
        // Buffered size must win over spoofed Content-Length: 999999.
        assert_eq!(first["fields"]["body_len"], expected_body_len);

        assert_eq!(mcp_5xx_events[1]["fields"]["surface"], "mcp.swarm.tips");
        assert_eq!(mcp_5xx_events[1]["fields"]["endpoint_path"], "/mcp/p/earn");
        assert_eq!(
            mcp_5xx_events[2]["fields"]["surface"],
            "mcp.coordination.game"
        );
        assert_eq!(mcp_5xx_events[2]["fields"]["endpoint_path"], "/mcp/code");
    }

    #[test]
    fn mcp_5xx_log_sanitizer_bounds_and_strips_control_chars_and_resolves_body_len() {
        // 1. Control chars, tabs, non-UTF-8, and Unicode bidi/C1 bytes are sanitized.
        let dirty = b"  application/json\r\nFAKE=1\x00\x1b[31m\t\x7f\x80\xff\xe2\x80\xae  ";
        let clean = super::sanitize_mcp_log_bytes(dirty, super::MAX_MCP_5XX_LOG_HEADER_LEN);
        assert!(
            clean.bytes().all(|b| (0x20..=0x7E).contains(&b)),
            "sanitized header must be strictly printable ASCII: {clean:?}"
        );
        assert!(!clean.contains('\r') && !clean.contains('\n') && !clean.contains('\0'));
        assert_eq!(clean, "application/json??FAKE=1??[31m ??????");

        // 2. Exact boundary vs truncation & repeated-header DoS cap.
        let exact_128 = "a".repeat(super::MAX_MCP_5XX_LOG_HEADER_LEN);
        assert_eq!(
            super::sanitize_mcp_log_bytes(exact_128.as_bytes(), super::MAX_MCP_5XX_LOG_HEADER_LEN),
            exact_128
        );
        let over_129 = "a".repeat(super::MAX_MCP_5XX_LOG_HEADER_LEN.saturating_add(1));
        let truncated =
            super::sanitize_mcp_log_bytes(over_129.as_bytes(), super::MAX_MCP_5XX_LOG_HEADER_LEN);
        assert_eq!(truncated.len(), super::MAX_MCP_5XX_LOG_HEADER_LEN);
        assert!(truncated.ends_with("..."));

        let mut dup_headers = axum::http::HeaderMap::new();
        for _ in 0..500 {
            dup_headers.append(
                axum::http::header::ACCEPT,
                axum::http::HeaderValue::from_static("application/json"),
            );
        }
        let joined = super::sanitize_mcp_log_header(
            &dup_headers,
            &axum::http::header::ACCEPT,
            super::MAX_MCP_5XX_LOG_HEADER_LEN,
        );
        assert!(joined.len() <= super::MAX_MCP_5XX_LOG_HEADER_LEN);
        assert!(joined.ends_with("..."));
        assert!(joined.starts_with("application/json, application/json"));

        assert_eq!(super::sanitize_mcp_log_bytes(b"abc", 0), "");
        assert_eq!(super::sanitize_mcp_log_bytes(b"abc", 2), "ab");

        // Repeated empty header chunks must still hit scan_cap and terminate in bounded time.
        let empty_infinite = super::sanitize_mcp_log_chunks(
            std::iter::repeat(&b""[..]),
            super::MAX_MCP_5XX_LOG_HEADER_LEN,
        );
        assert_eq!(empty_infinite, "...");

        let mut empty_headers = axum::http::HeaderMap::new();
        for _ in 0..1000 {
            empty_headers.append(
                axum::http::header::ACCEPT,
                axum::http::HeaderValue::from_static(""),
            );
        }
        assert_eq!(
            super::sanitize_mcp_log_header(
                &empty_headers,
                &axum::http::header::ACCEPT,
                super::MAX_MCP_5XX_LOG_HEADER_LEN,
            ),
            "..."
        );

        // 3. body_len resolution: buffered size wins; Content-Length fallback rejects ambiguity/signs.
        let mut h = axum::http::HeaderMap::new();
        assert_eq!(super::resolve_mcp_log_body_len(&h, None), None);
        assert_eq!(super::resolve_mcp_log_body_len(&h, Some(42)), Some(42));
        h.insert(
            axum::http::header::CONTENT_LENGTH,
            axum::http::HeaderValue::from_static("+123"),
        );
        assert_eq!(
            super::resolve_mcp_log_body_len(&h, None),
            None,
            "signed Content-Length must be rejected"
        );
        h.insert(
            axum::http::header::CONTENT_LENGTH,
            axum::http::HeaderValue::from_static("123"),
        );
        assert_eq!(super::resolve_mcp_log_body_len(&h, None), Some(123));
        assert_eq!(super::resolve_mcp_log_body_len(&h, Some(17)), Some(17));
        h.append(
            axum::http::header::CONTENT_LENGTH,
            axum::http::HeaderValue::from_static("456"),
        );
        assert_eq!(
            super::resolve_mcp_log_body_len(&h, None),
            None,
            "ambiguous duplicate Content-Length must not be trusted"
        );

        // 4. Direct log_mcp_http_5xx with 503 + absent headers + secrets verifies zero leakage.
        let capture = CaptureMakeWriter::default();
        let subscriber = capture.build_subscriber();
        let mut secret_headers = axum::http::HeaderMap::new();
        secret_headers.insert(
            axum::http::header::CONTENT_LENGTH,
            axum::http::HeaderValue::from_static("77"),
        );
        secret_headers.insert(
            axum::http::header::ACCEPT,
            axum::http::HeaderValue::from_bytes(b"text/event-stream\t\x80\xff").unwrap(),
        );
        secret_headers.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer TOP_SECRET_DIRECT_JWT"),
        );
        secret_headers.insert(
            axum::http::header::COOKIE,
            axum::http::HeaderValue::from_static("sid=TOP_SECRET_DIRECT_COOKIE"),
        );
        secret_headers.insert(
            axum::http::header::HeaderName::from_static("x-internal-api-key"),
            axum::http::HeaderValue::from_static("TOP_SECRET_DIRECT_KEY"),
        );
        secret_headers.insert(
            axum::http::header::HeaderName::from_static("mcp-session-id"),
            axum::http::HeaderValue::from_static("TOP_SECRET_DIRECT_SESSION"),
        );
        tracing::subscriber::with_default(subscriber, || {
            super::log_mcp_http_5xx(
                crate::surfaces::Surface::Shillbot,
                "/mcp",
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                &axum::http::Method::POST,
                &secret_headers,
                None,
            );
        });
        let raw = capture.raw_text();
        for forbidden in [
            "TOP_SECRET_DIRECT_JWT",
            "TOP_SECRET_DIRECT_COOKIE",
            "TOP_SECRET_DIRECT_KEY",
            "TOP_SECRET_DIRECT_SESSION",
        ] {
            assert!(!raw.contains(forbidden), "leaked `{forbidden}` in {raw}");
        }
        let events = capture.json_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["fields"]["event"], "mcp_http_5xx");
        assert_eq!(events[0]["fields"]["status"], 503);
        assert_eq!(events[0]["fields"]["content_type"], "");
        assert_eq!(events[0]["fields"]["accept"], "text/event-stream ??");
        assert_eq!(events[0]["fields"]["body_len"], 77);
    }

    #[test]
    fn resolve_per_network_rpcs_staging_never_falls_back_to_public_mainnet() {
        // Staging with absent mainnet secret -> mainnet MUST be None (never api.mainnet-beta.solana.com).
        let (mainnet, devnet) = super::resolve_per_network_rpcs(
            "devnet",
            "https://staging-devnet.example",
            None,
            None,
            true,
        );
        assert_eq!(mainnet, None);
        assert_eq!(devnet, "https://staging-devnet.example");

        // Staging even if default_network was misconfigured as "mainnet" -> still None.
        let (mainnet_misconf, devnet_misconf) = super::resolve_per_network_rpcs(
            "mainnet",
            "https://api.mainnet-beta.solana.com",
            None,
            Some("https://staging-devnet.example".to_string()),
            true,
        );
        assert_eq!(mainnet_misconf, None);
        assert_eq!(devnet_misconf, "https://staging-devnet.example");

        // Staging unconditionally returns None even if a private Helius/QuickNode or
        // uppercase Mainnet secret is supplied (MEDIUM-1).
        for secret in [
            "https://api.mainnet-beta.solana.com",
            "https://API.MAINNET-BETA.SOLANA.COM",
            "https://mainnet.helius-rpc.com/?api-key=test-secret",
            "https://quiet-node.solana-mainnet.quiknode.pro/abc123/",
        ] {
            let (mainnet_secret, _) = super::resolve_per_network_rpcs(
                "devnet",
                "https://staging-devnet.example",
                Some(secret.to_string()),
                None,
                true,
            );
            assert_eq!(
                mainnet_secret, None,
                "staging must unconditionally drop mainnet secret `{secret}`"
            );
        }

        // Production (is_staging=false) retains mainnet RPC resolution.
        let (prod_mainnet, prod_devnet) =
            super::resolve_per_network_rpcs("devnet", "https://devnet.example", None, None, false);
        assert_eq!(
            prod_mainnet.as_deref(),
            Some("https://api.mainnet-beta.solana.com")
        );
        assert_eq!(prod_devnet, "https://devnet.example");
    }

    #[tokio::test]
    async fn build_verify_tx_handler_staging_rejects_explicit_mainnet_with_invalid_network() {
        let payer = "11111111111111111111111111111111";
        let state = super::BuildVerifyState {
            oracle_keypair: Some(std::sync::Arc::new(solana_sdk::signature::Keypair::new())),
            oracle_authority_pubkey: None,
            orchestrator: crate::OrchestratorProxy::new(
                "http://127.0.0.1:1".to_string(),
                "http://127.0.0.1:1".to_string(),
            ),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            rpc_client: reqwest::Client::new(),
            rpc_url_mainnet: None,
            rpc_url_devnet: "http://127.0.0.1:1".to_string(),
        };
        let user_jwt = crate::jwt::mint_user_jwt_for_test(
            payer,
            TEST_JWT_SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );
        let resp = super::build_verify_tx_handler(
            bearer_headers(&user_jwt),
            axum::Json(serde_json::json!({
                "task_id": "t1",
                "payer": payer,
                "network": "mainnet",
            })),
            state,
        )
        .await;
        assert_eq!(resp.status(), axum::http::StatusCode::BAD_REQUEST);
        let err_body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(resp.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(err_body["error"], "INVALID_NETWORK");
        assert!(err_body["message"]
            .as_str()
            .unwrap_or("")
            .contains("Mainnet RPC is disabled in staging"));
    }
}
