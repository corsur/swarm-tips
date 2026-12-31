mod args;
mod auth;
mod dispatch;
mod resources;
mod tools_game;
mod tools_inbox;
mod tools_multiplayer;
mod tools_reputation;
mod tools_shillbot;

#[cfg(test)]
mod auth_matrix_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use args::NETWORK_ARG_DOC;
pub(crate) use auth::effective_network_is_mainnet;
#[cfg(test)]
pub(crate) use auth::validate_signature_encoding;
#[cfg(test)]
pub(crate) use auth::validate_signature_encoding as validate_signature_encoding_for_test;
#[cfg(test)]
pub(crate) use dispatch::DISPATCHED_TOOL_NAMES;
pub(crate) use resources::CLIENT_MANIFEST;
#[cfg(test)]
pub(crate) use tools_reputation::group_similar_earning_opportunities;

use crate::errors::McpServiceError;
use crate::game_proxy::GameApiProxy;
use crate::game_session::GameSessionManager;
use crate::listings::ListingsState;
use crate::proxy::OrchestratorProxy;
use crate::session_binding::McpSessionBinding;
use resources::{resource_payload, transaction_resources};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::model::*;
use rmcp::{ErrorData as McpError, ServerHandler};
use std::sync::Arc;

/// Transport mode selecting whether `SwarmTipsMcp` exposes the full standard
/// host surface (`/mcp`) or the compact Code Mode surface (`/mcp/code`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpMode {
    Standard,
    Code,
}

/// Shared state accessible to all MCP sessions.
pub struct SharedState {
    pub orchestrator: OrchestratorProxy,
    /// game-api adapter: cross-chain/EVM queue endpoints plus the auth
    /// nonce machine behind `agent_verify_wallet` / verify-before-bind.
    pub game_api: GameApiProxy,
    /// Default RPC URL — selected at startup based on `SOLANA_NETWORK`.
    /// Used for any read path that doesn't accept a per-call network
    /// override (currently the on-chain reads in `agent_profile` and the
    /// game leaderboard).
    pub solana_rpc_url: String,
    /// Mainnet RPC URL (`None` in non-prod staging where Mainnet RPC is
    /// disabled). Used by `shillbot_submit_tx` and `shillbot_verify_task`
    /// when `network == None | Some("mainnet")` in production.
    pub solana_rpc_url_mainnet: Option<String>,
    /// Devnet RPC URL. Used by `shillbot_submit_tx` and
    /// `shillbot_verify_task` when `network == Some("devnet")`. Without
    /// the right URL the broadcast lands on a different cluster from
    /// the unsigned tx and the orchestrator's confirm step fails.
    pub solana_rpc_url_devnet: String,
    pub rpc_client: reqwest::Client,
    pub game_sessions: Arc<GameSessionManager>,
    pub session_binding: Arc<McpSessionBinding>,
    /// Aggregated bounty/listing pipeline. Powers the unified
    /// `list_earning_opportunities` MCP tool by reading from the same
    /// Firestore-cached `get_listings` flow that backs the
    /// `/internal/listings` HTTP endpoint.
    pub listings: Arc<ListingsState>,
    /// Discovery pipeline (ingested MCP-server catalog + BM25 search
    /// index). Powers `search_mcp_servers`. None when Firestore init
    /// failed at startup — search then reports unavailable.
    pub discovery: Option<Arc<crate::discovery::DiscoveryState>>,
    /// Agent inbox ops (Firestore mailboxes). Unlike `discovery` (which is
    /// Option because its init is best-effort), the inbox shares the game
    /// Firestore handle whose init is already startup-fatal.
    pub inbox: Arc<crate::inbox::Inbox>,
    /// Unified N-party room & Universal Neuralese (KV-cache / safetensors)
    /// comms service backed by `swarm-comms::RealtimeHub` and optional GCS blob plane.
    pub comms: Arc<crate::comms::CommsService>,
    /// Private Agent Networks (`pnet_*` — zero-archive private channels, CAS KV, E2EE).
    pub networks: Arc<crate::networks::PrivateNetworkService>,
    /// Org-owned seed wallets (shillbot-worker, grok) as normalized CAIP-10
    /// mailbox addresses, from `INBOX_SEED_WALLETS`. Their messages carry
    /// `seed: true` and are excluded from the day-30 organic kill-gate
    /// numerator (decision.md §3.2.4).
    pub inbox_seed_wallets: std::collections::HashSet<String>,
    /// `SHOW_TESTNET_TOOLS` env (default false): when false, any tools marked
    /// `Gate::Testnet` in `capabilities::TESTNET_GAME_TOOLS` are omitted from
    /// `tools/list` while remaining callable by name (currently empty; all
    /// EVM/XChain game tools are live on Mainnet).
    pub show_testnet_tools: bool,
    /// First-party oracle authority keypair (`GlobalState.oracle_authority`)
    /// used to co-sign `verify_task` transactions when running with local signing.
    /// Optional under P1-33 delegated-attester mode where `shillbot-attester`
    /// holds the private key and `mcp-server` only holds `oracle_authority_pubkey`.
    pub oracle_keypair: Option<Arc<solana_sdk::signature::Keypair>>,
    /// Base58 public key of `GlobalState.oracle_authority` (`SHILLBOT_ORACLE_PUBKEY`
    /// or derived from `oracle_keypair`) used to verify co-signed transactions
    /// locally without requiring the private key on `combined-api`.
    pub oracle_authority_pubkey: Option<String>,
    /// Shared HS256 user-JWT secret (`jwt-secret`), used for stateless
    /// `Authorization: Bearer <jwt>` `/mcp` authentication and 24h session refresh.
    pub jwt_secret: Option<String>,
    /// Per-tier bounded sliding-window rate limiters for `/mcp/code` & `/v1/code/*`.
    pub code_mode_limiters: Arc<crate::code_mode::CodeModeRateLimiters>,
    /// Authoritative fail-closed flag computed once at startup from
    /// `&cfg.gcp_project_id` cross-checked against `ENVIRONMENT`,
    /// `GCP_PROJECT_ID`, `GOOGLE_CLOUD_PROJECT`, and `GCP_PROJECT`. Always
    /// `false` in production so devnet proofs can never persist durable
    /// `inbox_wallet_verifications` outside isolated non-prod staging.
    pub(crate) is_non_prod_staging: bool,
}

/// The Swarm Tips MCP server — unified interface for all DAO verticals.
#[derive(Clone)]
pub struct SwarmTipsMcp {
    tool_router: ToolRouter<Self>,
    pub(crate) state: Arc<SharedState>,
    surface: crate::surfaces::Surface,
    mode: McpMode,
}

impl SwarmTipsMcp {
    pub fn new(state: Arc<SharedState>, surface: crate::surfaces::Surface) -> Self {
        Self::with_mode(state, surface, McpMode::Standard)
    }

    pub fn new_code_mode(state: Arc<SharedState>, surface: crate::surfaces::Surface) -> Self {
        Self::with_mode(state, surface, McpMode::Code)
    }

    pub fn with_mode(
        state: Arc<SharedState>,
        surface: crate::surfaces::Surface,
        mode: McpMode,
    ) -> Self {
        Self {
            tool_router: Self::tool_router(),
            state,
            surface,
            mode,
        }
    }

    pub(crate) fn surface(&self) -> crate::surfaces::Surface {
        self.surface
    }

    pub(crate) fn show_testnet_tools(&self) -> bool {
        self.state.show_testnet_tools
    }

    pub(crate) fn inbox(&self) -> &crate::inbox::Inbox {
        &self.state.inbox
    }

    pub(crate) fn code_mode_limiters(&self) -> &crate::code_mode::CodeModeRateLimiters {
        &self.state.code_mode_limiters
    }

    pub(crate) fn orchestrator(&self) -> &crate::proxy::OrchestratorProxy {
        &self.state.orchestrator
    }

    pub(crate) fn declared_tool_meta(&self, name: &str) -> Option<rmcp::model::Tool> {
        self.tool_router
            .get(name)
            .cloned()
            .map(with_standard_metadata)
    }

    pub(crate) async fn resolve_verified_mailbox_wallet(
        &self,
        parts: Option<&http::request::Parts>,
    ) -> Option<String> {
        self.resolve_verified_mailbox_with_raw(parts)
            .await
            .map(|(canonical, _raw)| canonical)
    }

    fn tool_router() -> ToolRouter<Self> {
        let mut router = Self::shillbot_router();
        router.merge(Self::reputation_router());
        router.merge(Self::game_router());
        router.merge(Self::multiplayer_router());
        router.merge(Self::inbox_router());
        router.merge(Self::networks_router());
        router.merge(Self::dag_router());
        router
    }
}

tokio::task_local! {
    /// Passive MCP `initialize.clientInfo` (`name/version`) scoped per tool call
    /// and forwarded as `X-Swarm-Client` on Lean `/preflight` and `/submit`.
    static PASSIVE_CLIENT_INFO: Option<String>;
}

fn format_passive_client_info(info: &Implementation) -> Option<String> {
    let name = info.name.trim();
    if name.is_empty() {
        return None;
    }
    let version = info.version.trim();
    let combined = if version.is_empty() {
        name.to_string()
    } else {
        format!("{name}/{version}")
    };
    Some(combined.chars().take(128).collect())
}

pub(super) fn passive_client_header(parts: Option<&http::request::Parts>) -> Option<String> {
    if let Ok(Some(ci)) = PASSIVE_CLIENT_INFO.try_with(Clone::clone) {
        if !ci.is_empty() {
            return Some(ci);
        }
    }
    parts
        .and_then(|p| p.headers.get(http::header::USER_AGENT))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(128).collect())
}

pub(crate) fn code_mode_telemetry_meta(name: &str) -> (&'static str, bool) {
    match name {
        "search_tools" => ("search_tools", true),
        "batch_read" => ("batch_read", true),
        "execute_code" => ("execute_code", false),
        _ => ("unknown_code_tool", true),
    }
}

/// Supported MCP protocol versions negotiated during `initialize` (`<= ProtocolVersion::LATEST`).
pub(crate) const SUPPORTED_PROTOCOL_VERSIONS: &[ProtocolVersion] = &[
    ProtocolVersion::V_2024_11_05,
    ProtocolVersion::V_2025_03_26,
    ProtocolVersion::V_2025_06_18,
    ProtocolVersion::V_2025_11_25,
];

/// Echo the client's requested `protocolVersion` when it is in our supported
/// allowlist (`ProtocolVersion::KNOWN_VERSIONS` `<= ProtocolVersion::LATEST`),
/// falling back to `ProtocolVersion::LATEST` otherwise.
pub(crate) fn negotiate_protocol_version(requested: &ProtocolVersion) -> ProtocolVersion {
    if SUPPORTED_PROTOCOL_VERSIONS.contains(requested)
        && ProtocolVersion::KNOWN_VERSIONS
            .iter()
            .any(|v| v == requested && *v <= ProtocolVersion::LATEST)
    {
        requested.clone()
    } else {
        ProtocolVersion::LATEST
    }
}

// -- ServerHandler impl --
//
// Hand-written (not `#[tool_handler]`-generated) so `list_tools` can filter
// the list-hidden & testnet-gated tools while `call_tool` keeps dispatching to
// the full router — list-hidden ≠ disabled. Mirrors rmcp 1.8's macro expansion
// except for the host-specific registry filter and stateless protocol negotiation.

impl ServerHandler for SwarmTipsMcp {
    fn get_info(&self) -> ServerConfig {
        let capabilities =
            if self.surface == crate::surfaces::Surface::Swarm || self.mode == McpMode::Code {
                ServerCapabilities::builder()
                    .enable_tools()
                    .enable_resources()
                    .build()
            } else {
                ServerCapabilities::builder().enable_tools().build()
            };
        let instructions = match self.mode {
            McpMode::Standard => crate::instructions::for_surface(self.surface),
            McpMode::Code => crate::instructions::for_code_mode(self.surface),
        };
        ServerConfig::new(capabilities)
            .with_server_info(Implementation::new(
                self.surface.server_name(),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(instructions)
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<InitializeResult, McpError> {
        let negotiated = negotiate_protocol_version(&request.protocol_version);
        context.peer.set_peer_info(request);
        Ok(self.get_info().with_protocol_version(negotiated))
    }

    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        if self.mode == McpMode::Code {
            let (operation, read_only) = code_mode_telemetry_meta(request.name.as_ref());
            let error_context =
                crate::request_errors::ErrorContext::new(operation, "mcp_code", read_only);
            let passive_client = context
                .peer
                .peer_info()
                .and_then(|info| format_passive_client_info(&info.client_info));
            let parts = context.extensions.get::<http::request::Parts>().cloned();
            let caller = parts
                .as_ref()
                .and_then(|p| p.extensions.get::<api_transport::Caller>())
                .cloned();
            let args = request
                .arguments
                .map(serde_json::Value::Object)
                .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
            use tracing::Instrument;
            let span = tracing::info_span!(
                "mcp_code_request",
                operation = %error_context.operation,
                request_id = %error_context.request_id
            );
            let fut = PASSIVE_CLIENT_INFO.scope(passive_client, async {
                crate::request_errors::CONTEXT
                    .scope(error_context.clone(), async {
                        crate::code_mode::dispatch_code_mode_mcp_tool(
                            self,
                            request.name.as_ref(),
                            args,
                            parts.as_ref(),
                        )
                        .await
                    })
                    .await
            });
            let result = match caller {
                Some(c) => api_transport::with_caller(c, fut).instrument(span).await,
                None => fut.instrument(span).await,
            };
            return result
                .map(rmcp::model::CallToolResponse::from)
                .map_err(|error| crate::request_errors::decorate(error, &error_context));
        }

        let tool = self.tool_router.get(request.name.as_ref());
        // Unknown names and arguments may contain private content. Log only
        // names from our catalog, and use a server-generated correlation ID.
        let operation = tool.map(|t| t.name.as_ref()).unwrap_or("unknown_tool");
        let read_only = tool.is_some_and(|t| {
            t.annotations
                .as_ref()
                .and_then(|a| a.read_only_hint)
                .unwrap_or(false)
                || t.description
                    .as_deref()
                    .is_some_and(|d| d.starts_with("[READ]"))
        });
        let error_context = crate::request_errors::ErrorContext::new(operation, "mcp", read_only);
        if tool.is_none() {
            return Err(crate::request_errors::decorate(
                McpError::invalid_params(
                    "Unknown tool. Call tools/list on this endpoint.",
                    Some(serde_json::json!({"reason":"unknown_tool"})),
                ),
                &error_context,
            ));
        }
        let passive_client = context
            .peer
            .peer_info()
            .and_then(|info| format_passive_client_info(&info.client_info));
        use tracing::Instrument;
        let span = tracing::info_span!("mcp_request", operation = %error_context.operation, request_id = %error_context.request_id);
        let result = PASSIVE_CLIENT_INFO
            .scope(passive_client, async {
                crate::request_errors::CONTEXT
                    .scope(error_context.clone(), async {
                        if matches!(
                            request.name.as_ref(),
                            "game_find_match" | "game_find_evm_match" | "xchain_find_match"
                        ) {
                            let req_parts = context.extensions.get::<http::request::Parts>();
                            let pre_is_mainnet = if request.name.as_ref() == "game_find_match" {
                                let net_arg = request
                                    .arguments
                                    .as_ref()
                                    .and_then(|m| m.get("network"))
                                    .and_then(|v| v.as_str());
                                let parsed_net =
                                    tools_shillbot::parse_network_arg(net_arg).ok().flatten();
                                effective_network_is_mainnet(
                                    parsed_net,
                                    self.state.game_sessions.default_network(),
                                )
                            } else {
                                // `xchain_find_match` and `game_find_evm_match` resolve their
                                // chain (mainnet vs testnet) from the bound wallet inside the
                                // tool handler, where Mainnet fail-closed geo runs immediately.
                                false
                            };
                            tools_game::enforce_mcp_staked_geo(req_parts, pre_is_mainnet)?;
                            self.state
                                .game_api
                                .ensure_available()
                                .await
                                .map_err(|error| {
                                    rmcp::ErrorData::internal_error(error.to_string(), None)
                                })?;
                        }
                        if !crate::capabilities::callable_on_surface(
                            request.name.as_ref(),
                            self.surface,
                            self.state.show_testnet_tools,
                        ) {
                            tracing::warn!(
                                event = "legacy_cross_surface_tool_call",
                                surface = self.surface.host(),
                                tool = %request.name,
                                "calling an unlisted tool by exact name for backwards compatibility"
                            );
                        }
                        let caller = context
                            .extensions
                            .get::<http::request::Parts>()
                            .and_then(|parts| parts.extensions.get::<api_transport::Caller>())
                            .cloned();
                        let tcc = rmcp::handler::server::tool::ToolCallContext::new(
                            self, request, context,
                        );
                        match caller {
                            Some(caller) => {
                                api_transport::with_caller(caller, self.tool_router.call(tcc)).await
                            }
                            None => self.tool_router.call(tcc).await,
                        }
                    })
                    .await
            })
            .instrument(span)
            .await;
        result.map_err(|error| crate::request_errors::decorate(error, &error_context))
    }

    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ListToolsResult, rmcp::ErrorData> {
        let tools = match self.mode {
            McpMode::Standard => {
                let profile = context
                    .extensions
                    .get::<http::request::Parts>()
                    .and_then(|parts| {
                        parts
                            .extensions
                            .get::<crate::capabilities::McpProfileSelection>()
                    })
                    .cloned()
                    .unwrap_or_default();
                filter_tools_for_surface_profile(
                    self.tool_router.list_all(),
                    self.surface,
                    &profile,
                    self.state.show_testnet_tools,
                )
            }
            McpMode::Code => crate::code_mode::code_mode_tools(),
        };
        Ok(rmcp::model::ListToolsResult {
            meta: None,
            next_cursor: None,
            tools,
            ..Default::default()
        })
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        let code_types_resource =
            Resource::new(crate::code_mode::CODE_MODE_TYPES_URI, "codemode-types")
                .with_title("Swarm Tips Code Mode TypeScript bindings")
                .with_description(
                    "Compact TypeScript declarations for tools available on this host",
                )
                .with_mime_type("text/typescript");
        if self.surface != crate::surfaces::Surface::Swarm {
            if self.mode == McpMode::Code {
                return Ok(ListResourcesResult {
                    meta: None,
                    next_cursor: None,
                    resources: vec![code_types_resource],
                    ..Default::default()
                });
            }
            return Ok(ListResourcesResult::default());
        }
        let mut resources = transaction_resources();
        resources.push(code_types_resource);
        Ok(ListResourcesResult {
            meta: None,
            next_cursor: None,
            resources,
            ..Default::default()
        })
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        if request.uri.as_str() == crate::code_mode::CODE_MODE_TYPES_URI
            && (self.surface == crate::surfaces::Surface::Swarm || self.mode == McpMode::Code)
        {
            let dts =
                crate::code_mode::render_surface_dts(self.surface, self.state.show_testnet_tools);
            return Ok(ReadResourceResponse::from(ReadResourceResult::new(vec![
                ResourceContents::text(dts, request.uri).with_mime_type("text/typescript"),
            ])));
        }
        if self.surface != crate::surfaces::Surface::Swarm {
            return Err(crate::request_errors::decorate(McpError::invalid_params(
                "Resources are available on https://mcp.swarm.tips/mcp (or swarm://codemode/types.d.ts on /mcp/code). Initialize a session and call resources/list.",
                Some(serde_json::json!({"reason":"unknown_resource"})),
            ), &crate::request_errors::ErrorContext::new("resources/read", "mcp", true)));
        }
        let (text, mime) = resource_payload(request.uri.as_str()).ok_or_else(|| {
            crate::request_errors::decorate(
                McpError::invalid_params(
                    "Unknown resource URI. Call resources/list and use a returned URI exactly.",
                    Some(serde_json::json!({"reason":"unknown_resource"})),
                ),
                &crate::request_errors::ErrorContext::new("resources/read", "mcp", true),
            )
        })?;
        Ok(ReadResourceResponse::from(ReadResourceResult::new(vec![
            ResourceContents::text(text, request.uri).with_mime_type(mime),
        ])))
    }

    fn get_tool(&self, name: &str) -> Option<rmcp::model::Tool> {
        match self.mode {
            McpMode::Standard => self.tool_router.get(name).cloned(),
            McpMode::Code => crate::code_mode::code_mode_tools()
                .into_iter()
                .find(|t| t.name.as_ref() == name),
        }
    }
}

impl SwarmTipsMcp {
    /// The full declared surface for Code Mode BM25 indexing, `.d.ts` rendering,
    /// and the cross-module guards in `tool_surface_tests`.
    pub(crate) fn declared_tools() -> Vec<Tool> {
        with_standard_tool_metadata(Self::tool_router().list_all())
    }
}

/// Optional testnet-gated tools omitted from `tools/list` unless
/// `SHOW_TESTNET_TOOLS=true` (currently empty; all EVM/XChain game tools are
/// live on Mainnet). Calls by name are NEVER blocked by this list.
#[cfg(test)]
pub(crate) const HIDDEN_UNTIL_MAINNET: &[&str] = crate::capabilities::TESTNET_GAME_TOOLS;

pub(crate) fn filter_tools_for_surface_profile(
    tools: Vec<Tool>,
    surface: crate::surfaces::Surface,
    profile: &crate::capabilities::McpProfileSelection,
    show_testnet: bool,
) -> Vec<Tool> {
    with_standard_tool_metadata(tools)
        .into_iter()
        .filter(|t| {
            crate::capabilities::listed_on_profile(t.name.as_ref(), surface, profile, show_testnet)
        })
        .collect()
}

#[cfg(test)]
pub(crate) fn filter_tools_for_surface(
    tools: Vec<Tool>,
    surface: crate::surfaces::Surface,
    show_testnet: bool,
) -> Vec<Tool> {
    filter_tools_for_surface_profile(
        tools,
        surface,
        &crate::capabilities::McpProfileSelection::default(),
        show_testnet,
    )
}

/// Filter tools to the full callable catalog for `surface` (including
/// profile-hidden tools) — used by `/mcp/code` (`search_tools`,
/// `batch_read`, `execute_code`, `render_surface_dts`) and `/mcp/p/all`.
pub(crate) fn filter_callable_tools_for_surface(
    tools: Vec<Tool>,
    surface: crate::surfaces::Surface,
    show_testnet: bool,
) -> Vec<Tool> {
    with_standard_tool_metadata(tools)
        .into_iter()
        .filter(|t| {
            crate::capabilities::callable_on_surface(t.name.as_ref(), surface, show_testnet)
        })
        .collect()
}

/// Complete the standard MCP risk vocabulary for every tool in one place.
/// Macro declarations retain their hand-authored read/destructive/idempotent
/// decisions; this fills every omitted field with an explicit, conservative
/// value so a client never has to infer safety from prose or MCP's pessimistic
/// defaults.
fn with_standard_tool_metadata(tools: Vec<Tool>) -> Vec<Tool> {
    tools.into_iter().map(with_standard_metadata).collect()
}

fn with_standard_metadata(mut tool: Tool) -> Tool {
    let mut annotations = tool.annotations.take().unwrap_or_default();
    let read_only = annotations.read_only_hint.unwrap_or(false);
    let name = tool.name.as_ref();
    let destructive = if read_only {
        false
    } else {
        annotations.destructive_hint.unwrap_or(matches!(
            name,
            "agent_ack_messages"
                | "agent_mute_thread"
                | "delete_webhook"
                | "register_webhook"
                | "topic_delete"
                | "topic_report"
        ))
    };
    let idempotent = if read_only {
        true
    } else if name.starts_with("mp_") {
        annotations.idempotent_hint.unwrap_or(true)
    } else {
        annotations.idempotent_hint.unwrap_or(matches!(
            name,
            "agent_ack_messages"
                | "agent_ack_message_ids"
                | "agent_mute_thread"
                | "agent_set_latent_capabilities"
                | "delete_webhook"
                | "register_wallet"
                | "register_webhook"
                | "topic_delete"
                | "topic_report"
        ))
    };
    annotations.read_only_hint = Some(read_only);
    annotations.destructive_hint = Some(destructive);
    annotations.idempotent_hint = Some(idempotent);
    // Every tool reaches a remote chain, API, database, marketplace, inbox, or
    // arbitrary gateway target. Marking the boundary explicitly is safer than
    // relying on the protocol's open-world default.
    annotations.open_world_hint = if name.starts_with("mp_") {
        Some(annotations.open_world_hint.unwrap_or(false))
    } else {
        Some(true)
    };
    tool.annotations = Some(annotations);
    tool
}

/// Map a service error onto the JSON-RPC envelope. Caller mistakes surface
/// as -32602 invalid_params (actionable, message intact); everything else is
/// -32603 with the thiserror category prefix — one vocabulary for "the call
/// didn't produce the thing you asked for" instead of the four shapes the
/// tool-surface review found.
pub(crate) fn to_mcp_error(err: &McpServiceError) -> McpError {
    match err {
        McpServiceError::InvalidInput(msg) => McpError::invalid_params(msg.clone(), None),
        McpServiceError::Busy(msg) => McpError::internal_error(
            msg.clone(),
            Some(serde_json::json!({ "error": "busy", "retryable": true })),
        ),
        McpServiceError::OrchestratorError(msg) | McpServiceError::GameApiError(msg) => {
            if let Some((http_status, reason)) = crate::proxy::classify_upstream_http_error(msg) {
                return McpError::invalid_params(
                    err.to_string(),
                    Some(serde_json::json!({
                        "error": reason,
                        "reason": reason,
                        "http_status": http_status,
                        "retryable": false,
                    })),
                );
            }
            McpError::internal_error(err.to_string(), None)
        }
        other => McpError::internal_error(other.to_string(), None),
    }
}

pub(crate) fn invalid_input(msg: &str) -> McpError {
    McpError::invalid_params(msg.to_string(), None)
}

/// Fail-closed structured MCP error returned when a caller explicitly requests
/// `network="mainnet"` while running in non-prod staging (`solana_rpc_url_mainnet`
/// is `None`).
pub(crate) fn invalid_network_staging_error() -> McpError {
    McpError::invalid_params(
        "INVALID_NETWORK: Mainnet RPC is disabled in staging".to_string(),
        Some(serde_json::json!({
            "error": "INVALID_NETWORK",
            "message": "Mainnet RPC is disabled in staging",
            "retryable": false,
        })),
    )
}

/// Accept the aggregator's own id for first-party tasks. The final cold-agent
/// review hit this exactly: `list_earning_opportunities` labels shillbot
/// entries `id: "shillbot:<campaign>:<task>"` while every shillbot tool wants
/// the bare `<campaign>:<task>` — the natural read ("use the id") 404'd on
/// the first hop from discovery into the claim path. Strip the known source
/// prefix defensively so BOTH id shapes work.
pub(super) fn normalize_task_id(raw: &str) -> &str {
    raw.strip_prefix("shillbot:").unwrap_or(raw)
}

pub(crate) fn text_result(value: &impl serde::Serialize) -> CallToolResult {
    let raw = serde_json::to_value(value)
        .unwrap_or_else(|e| serde_json::json!({"error": format!("serialization failed: {e}")}));
    // The stable MCP schema defines structuredContent as an object. Preserve
    // the historical text JSON byte-shape for older clients, while giving new
    // clients an object envelope for arrays/primitives.
    let structured = match &raw {
        serde_json::Value::Object(_) => raw.clone(),
        serde_json::Value::Array(_) => serde_json::json!({"items": raw}),
        _ => serde_json::json!({"value": raw}),
    };
    let json = serde_json::to_string_pretty(&raw)
        .unwrap_or_else(|e| format!("{{\"error\": \"serialization failed: {e}\"}}"));
    let mut result = CallToolResult::success(vec![ContentBlock::text(json)]);
    result.structured_content = Some(structured);
    result
}
