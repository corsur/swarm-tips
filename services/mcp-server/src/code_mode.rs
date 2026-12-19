//! MCP Code Mode Phase 2 (`search_tools` + read-only `batch_read` + REST parity).
//!
//! Governing invariants (Consensus Plan v3):
//! - `/mcp` stays 100% byte-identical (`TOTAL_TOKEN_RATCHET <= 16_000` untouched).
//! - `/mcp/code` exposes ONLY `[search_tools, batch_read]` (~1.1k tokens, `-93%`)
//!   across all 3 hosts (`mcp.swarm.tips/mcp/code`, `mcp.shillbot.org/mcp/code`,
//!   `mcp.coordination.game/mcp/code`).
//! - Reputation (`SenderTier`) shapes quotas, slot priority, and counterparty
//!   filtering — NEVER basic read/discovery access. Trust flow is strictly
//!   ONE-WAY: Code Mode usage NEVER writes `trust_edges`, `agent_reputation`,
//!   or `AgentState`.
//! - `batch_read` enforces `read_only_hint == true` only (`allow_mutations = false`,
//!   `allow_spend = false`), per-tier `max_calls` (`5 / 10 / 15`), per-tier rate
//!   limits with IP ceilings on `Unproven` and `SessionVerified`,
//!   `max_concurrent_subcalls <= 2`, `<= 3` reputation/RPC sub-calls with in-batch
//!   wallet deduplication, non-blocking `try_acquire()` busy partial results,
//!   `<= 64 KiB` serialized response cap, and `untrusted_data: true` preservation.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use rmcp::model::{CallToolResult, Tool, ToolAnnotations};
use rmcp::ErrorData as McpError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use utoipa::ToSchema;

use crate::capabilities::{capability, Category, Economics};
use crate::inbox::SenderTier;
use crate::rate_limit::RateLimiter;
use crate::server::{filter_tools_for_surface, SharedState, SwarmTipsMcp};
use crate::surfaces::Surface;

/// MCP resource URI serving compact TypeScript bindings for the active surface.
pub const CODE_MODE_TYPES_URI: &str = "swarm://codemode/types.d.ts";

/// Maximum concurrent sub-calls executed inside one `batch_read` request.
pub const MAX_CONCURRENT_SUBCALLS: usize = 2;

/// Maximum distinct reputation/RPC-class sub-calls permitted inside one `batch_read`.
pub const MAX_REPUTATION_RPC_SUBCALLS: usize = 3;

/// Hard response size ceiling for a `batch_read` payload (`64 KiB`).
pub const MAX_BATCH_RESPONSE_BYTES: usize = 65_536;

/// Hard wall-clock deadline for one `batch_read` execution (`P2-H5`).
pub const MAX_BATCH_WALL_CLOCK_SECS: u64 = 10;

/// Maximum matches returned by `search_tools` / `POST /v1/code/search`.
pub const MAX_SEARCH_RESULTS: usize = 10;

/// Hard byte cap on `CodeSearchRequest.query` (`P2-C1`).
pub const MAX_SEARCH_QUERY_BYTES: usize = 256;

/// Hard distinct-token cap on BM25 scoring (`P2-C1`).
pub const MAX_SEARCH_QUERY_TOKENS: usize = 16;

/// Per-IP rate limit on `search_tools` / `POST /v1/code/search` (`P2-C1`).
pub const SEARCH_PER_MIN_PER_IP: usize = 120;

/// Hard ASCII length cap on `BatchReadCall.id` (`P2-H6`).
pub const MAX_BATCH_CALL_ID_BYTES: usize = 64;

/// Tool names classified as reputation/RPC-class sub-calls (capped at `<= 3`
/// distinct executions per batch, deduplicated within a batch) (`P2-H2`).
pub const REPUTATION_RPC_SUBCALL_TOOLS: &[&str] = &[
    "agent_profile",
    "agent_trust_score",
    "query_agent_credit_web_score",
    "list_extensions",
    "game_get_leaderboard",
    "shillbot_check_earnings",
];

/// Listing tools coalesced by canonical `(tool, args)` within a single
/// `batch_read` to prevent redundant upstream & Firestore fan-out (`P2-H4`).
const BATCH_LISTING_DEDUP_TOOLS: &[&str] = &[
    "list_earning_opportunities",
    "shillbot_list_available_tasks",
];

/// Tool names whose payloads may carry untrusted third-party bodies/content (`P2-M5`).
const UNTRUSTED_CONTENT_TOOLS: &[&str] = &[
    "agent_list_messages",
    "agent_open_messages",
    "agent_get_messages",
    "topic_read",
    "game_get_messages",
    "mp_table_poll",
    "mp_table_replay",
    "shillbot_list_available_tasks",
    "shillbot_get_task_details",
    "shillbot_list_sub_bounties",
    "shillbot_list_pending_approval",
    "shillbot_complete_task",
    "list_earning_opportunities",
    "discover_opportunities",
    "search_mcp_servers",
    "agent_discover_latent_peers",
];

// ---------------------------------------------------------------------------
// Single-Source `CODE_MODE_TIER_QUOTAS`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct CodeModeTierQuota {
    pub tier: &'static str,
    pub batch_max_calls: usize,
    pub batch_per_min: usize,
    pub batch_ip_ceiling_per_min: Option<usize>,
    pub execute_allowed: bool,
    pub execute_allow_mutations: bool,
    pub execute_max_tool_calls: usize,
    pub execute_per_min: usize,
    pub execute_priority_slot: bool,
    pub max_concurrent_subcalls: usize,
    pub max_reputation_rpc_subcalls: usize,
}

/// Canonical single-source quota matrix across all 4 `SenderTier` levels.
/// Snapshot-tested in `code_mode::tests` and surfaced via `CodeModeCallerLimits`.
pub const CODE_MODE_TIER_QUOTAS: [CodeModeTierQuota; 4] = [
    CodeModeTierQuota {
        tier: "unproven",
        batch_max_calls: 5,
        batch_per_min: 10,
        batch_ip_ceiling_per_min: Some(10),
        execute_allowed: false,
        execute_allow_mutations: false,
        execute_max_tool_calls: 0,
        execute_per_min: 0,
        execute_priority_slot: false,
        max_concurrent_subcalls: MAX_CONCURRENT_SUBCALLS,
        max_reputation_rpc_subcalls: MAX_REPUTATION_RPC_SUBCALLS,
    },
    CodeModeTierQuota {
        tier: "session_verified",
        batch_max_calls: 10,
        batch_per_min: 20,
        batch_ip_ceiling_per_min: Some(20),
        execute_allowed: true,
        execute_allow_mutations: false,
        execute_max_tool_calls: 8,
        execute_per_min: 10,
        execute_priority_slot: false,
        max_concurrent_subcalls: MAX_CONCURRENT_SUBCALLS,
        max_reputation_rpc_subcalls: MAX_REPUTATION_RPC_SUBCALLS,
    },
    CodeModeTierQuota {
        tier: "wallet_verified",
        batch_max_calls: 15,
        batch_per_min: 40,
        batch_ip_ceiling_per_min: Some(120),
        execute_allowed: true,
        execute_allow_mutations: true,
        execute_max_tool_calls: 15,
        execute_per_min: 20,
        execute_priority_slot: true,
        max_concurrent_subcalls: MAX_CONCURRENT_SUBCALLS,
        max_reputation_rpc_subcalls: MAX_REPUTATION_RPC_SUBCALLS,
    },
    CodeModeTierQuota {
        tier: "reputable",
        batch_max_calls: 15,
        batch_per_min: 60,
        batch_ip_ceiling_per_min: None,
        execute_allowed: true,
        execute_allow_mutations: true,
        execute_max_tool_calls: 15,
        execute_per_min: 30,
        execute_priority_slot: true,
        max_concurrent_subcalls: MAX_CONCURRENT_SUBCALLS,
        max_reputation_rpc_subcalls: MAX_REPUTATION_RPC_SUBCALLS,
    },
];

pub fn quota_for_tier(tier: SenderTier) -> &'static CodeModeTierQuota {
    match tier {
        SenderTier::Unproven => &CODE_MODE_TIER_QUOTAS[0],
        SenderTier::SessionVerified => &CODE_MODE_TIER_QUOTAS[1],
        SenderTier::WalletVerified => &CODE_MODE_TIER_QUOTAS[2],
        SenderTier::Reputable => &CODE_MODE_TIER_QUOTAS[3],
    }
}

pub fn next_tier_upgrade(tier: SenderTier) -> (Option<&'static str>, Option<&'static str>) {
    match tier {
        SenderTier::Unproven => (
            Some("session_verified"),
            Some(
                "Call register_wallet + agent_verify_wallet ($0 ed25519/EIP-191 signature) or pass Authorization: Bearer <jwt> to reach session_verified (10 calls/batch, 20/min).",
            ),
        ),
        SenderTier::SessionVerified => (
            Some("wallet_verified"),
            Some(
                "Land a Solana SPL-Memo verification tx (agent_verify_wallet {tx_signature}) or settle a Mainnet task/proof to reach wallet_verified (15 calls/batch, 40/min).",
            ),
        ),
        SenderTier::WalletVerified => (
            Some("reputable"),
            Some(
                "Build settled Mainnet EigenTrust reputation (>= 1e-3) or verified security disclosure bounties to reach reputable (15 calls/batch, 60/min).",
            ),
        ),
        SenderTier::Reputable => (None, None),
    }
}

// ---------------------------------------------------------------------------
// Wire DTOs (shared between MCP `/mcp/code` & REST `POST /v1/code/*`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema, JsonSchema)]
pub struct CodeModeCallerLimits {
    pub caller_tier: String,
    pub batch_max_calls: usize,
    pub batch_per_min: usize,
    pub max_concurrent_subcalls: usize,
    pub max_reputation_rpc_subcalls: usize,
    pub max_response_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_tier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upgrade_hint: Option<String>,
}

impl CodeModeCallerLimits {
    pub fn for_tier(tier: SenderTier) -> Self {
        let q = quota_for_tier(tier);
        let (next_tier, upgrade_hint) = next_tier_upgrade(tier);
        Self {
            caller_tier: q.tier.to_string(),
            batch_max_calls: q.batch_max_calls,
            batch_per_min: q.batch_per_min,
            max_concurrent_subcalls: q.max_concurrent_subcalls,
            max_reputation_rpc_subcalls: q.max_reputation_rpc_subcalls,
            max_response_bytes: MAX_BATCH_RESPONSE_BYTES,
            next_tier: next_tier.map(str::to_string),
            upgrade_hint: upgrade_hint.map(str::to_string),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct CodeModeQuotaError {
    pub error: String,
    pub message: String,
    pub retryable: bool,
    pub current_tier: String,
    pub limit: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_tier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
}

impl CodeModeQuotaError {
    fn from_tier(
        tier: SenderTier,
        error: &str,
        message: String,
        retryable: bool,
        limit: usize,
        retry_after_secs: Option<u64>,
    ) -> Self {
        let q = quota_for_tier(tier);
        let (next_tier, recovery) = next_tier_upgrade(tier);
        Self {
            error: error.to_string(),
            message,
            retryable,
            current_tier: q.tier.to_string(),
            limit,
            next_tier: next_tier.map(str::to_string),
            recovery: recovery.map(str::to_string),
            retry_after_secs,
        }
    }

    fn into_mcp_tool_error(self) -> CallToolResult {
        let text = serde_json::to_string(&self).unwrap_or_else(|_| self.message.clone());
        let mut res = CallToolResult::error(vec![rmcp::model::Content::text(text)]);
        res.structured_content = serde_json::to_value(&self).ok();
        res
    }

    fn into_http_response(self, status: StatusCode) -> Response {
        let mut resp = (status, Json(&self)).into_response();
        if let Some(secs) = self.retry_after_secs {
            if let Ok(val) = axum::http::HeaderValue::from_str(&secs.to_string()) {
                resp.headers_mut()
                    .insert(axum::http::header::RETRY_AFTER, val);
            }
        }
        resp
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeSearchRequest {
    /// Free-text keyword query over tool names, descriptions, and parameters (empty lists top tools).
    #[serde(default)]
    pub query: String,
    /// Optional category filter (`discovery`, `identity`, `messaging`, `shillbot_earn`, `shillbot_client`, `video`, `game`).
    #[serde(default)]
    pub category: Option<String>,
    /// Optional filter: `true` returns only `[READ]` tools eligible for `batch_read`.
    #[serde(default)]
    pub read_only: Option<bool>,
    /// Maximum matches to return (`1..=10`, default `10`).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeToolMatch {
    pub name: String,
    pub description: String,
    pub ts_signature: String,
    pub category: String,
    pub economics: String,
    pub read_only: bool,
    pub destructive: bool,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeSearchResponse {
    pub surface: String,
    pub query: String,
    pub total_available: usize,
    pub caller_tier: String,
    pub limits: CodeModeCallerLimits,
    pub matches: Vec<CodeToolMatch>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchReadCall {
    /// Optional caller-supplied correlation ID echoed in `results` and `tool_trace`.
    #[serde(default)]
    pub id: Option<String>,
    /// Exact read-only tool name (must have `read_only_hint == true`).
    pub tool: String,
    /// JSON object arguments for the target tool (defaults to `{}`).
    #[serde(default)]
    pub args: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeBatchReadRequest {
    /// Ordered list of read-only tool calls (capped by `limits.batch_max_calls`: 5/10/15 by tier).
    pub calls: Vec<BatchReadCall>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BatchReadItemResult {
    pub id: String,
    pub tool: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    pub deduplicated: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BatchReadTraceEntry {
    pub id: String,
    pub tool: String,
    pub ok: bool,
    pub deduplicated: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeBatchReadResponse {
    pub caller_tier: String,
    pub limits: CodeModeCallerLimits,
    pub results: Vec<BatchReadItemResult>,
    pub tool_trace: Vec<BatchReadTraceEntry>,
    pub untrusted_data: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_truncated: Option<bool>,
}

// ---------------------------------------------------------------------------
// Per-Tier Bounded Rate Limiters
// ---------------------------------------------------------------------------

pub struct CodeModeRateLimiters {
    search_ip: RateLimiter,
    unproven_ip: RateLimiter,
    free_ip: RateLimiter,
    session_wallet: RateLimiter,
    wallet_verified: RateLimiter,
    wallet_verified_ip: RateLimiter,
    reputable: RateLimiter,
}

impl Default for CodeModeRateLimiters {
    fn default() -> Self {
        Self::new()
    }
}

impl CodeModeRateLimiters {
    pub fn new() -> Self {
        let window = Duration::from_secs(60);
        Self {
            search_ip: RateLimiter::new(SEARCH_PER_MIN_PER_IP, window),
            unproven_ip: RateLimiter::new(CODE_MODE_TIER_QUOTAS[0].batch_per_min, window),
            free_ip: RateLimiter::new(
                CODE_MODE_TIER_QUOTAS[1]
                    .batch_ip_ceiling_per_min
                    .unwrap_or(20),
                window,
            ),
            session_wallet: RateLimiter::new(CODE_MODE_TIER_QUOTAS[1].batch_per_min, window),
            wallet_verified: RateLimiter::new(CODE_MODE_TIER_QUOTAS[2].batch_per_min, window),
            wallet_verified_ip: RateLimiter::new(
                CODE_MODE_TIER_QUOTAS[2]
                    .batch_ip_ceiling_per_min
                    .unwrap_or(120),
                window,
            ),
            reputable: RateLimiter::new(CODE_MODE_TIER_QUOTAS[3].batch_per_min, window),
        }
    }

    pub fn check_search(
        &self,
        tier: SenderTier,
        ip_key: &str,
    ) -> Result<(), Box<CodeModeQuotaError>> {
        if let Err(retry_after) = self.search_ip.check(&format!("search_ip:{ip_key}")) {
            return Err(Box::new(CodeModeQuotaError::from_tier(
                tier,
                "rate_limit_exceeded",
                format!("search_tools rate limit exceeded ({SEARCH_PER_MIN_PER_IP}/min/IP)."),
                true,
                SEARCH_PER_MIN_PER_IP,
                Some(retry_after),
            )));
        }
        Ok(())
    }

    pub fn check_batch_read(
        &self,
        tier: SenderTier,
        wallet_key: Option<&str>,
        ip_key: &str,
    ) -> Result<(), Box<CodeModeQuotaError>> {
        let q = quota_for_tier(tier);
        match tier {
            SenderTier::Unproven => {
                // P2-H7: Enforce BOTH Unproven's 10/min/IP cap AND the shared
                // 20/min/IP free ceiling (shared with SessionVerified) so one $0
                // IP cannot combine Unproven + SessionVerified for 30/min.
                if let Err(retry_after) = self.unproven_ip.check(&format!("unproven:{ip_key}")) {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "batch_read rate limit exceeded for tier `{}` ({}/min/IP).",
                            q.tier, q.batch_per_min
                        ),
                        true,
                        q.batch_per_min,
                        Some(retry_after),
                    )));
                }
                if let Err(retry_after) = self.free_ip.check(&format!("free_ip:{ip_key}")) {
                    let ip_cap = CODE_MODE_TIER_QUOTAS[1]
                        .batch_ip_ceiling_per_min
                        .unwrap_or(20);
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "batch_read shared free-tier IP ceiling exceeded ({ip_cap}/min/IP)."
                        ),
                        true,
                        ip_cap,
                        Some(retry_after),
                    )));
                }
            }
            SenderTier::SessionVerified => {
                // Enforce BOTH shared free-tier IP ceiling and wallet bucket so rotating
                // free $0 ed25519/EIP-191 wallets from one IP cannot bypass the ceiling.
                if let Err(retry_after) = self.free_ip.check(&format!("free_ip:{ip_key}")) {
                    let ip_cap = q.batch_ip_ceiling_per_min.unwrap_or(q.batch_per_min);
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "batch_read IP ceiling exceeded for tier `{}` ({ip_cap}/min/IP).",
                            q.tier
                        ),
                        true,
                        ip_cap,
                        Some(retry_after),
                    )));
                }
                let wk = wallet_key.unwrap_or(ip_key);
                if let Err(retry_after) = self.session_wallet.check(&format!("session_w:{wk}")) {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "batch_read wallet rate limit exceeded for tier `{}` ({}/min).",
                            q.tier, q.batch_per_min
                        ),
                        true,
                        q.batch_per_min,
                        Some(retry_after),
                    )));
                }
            }
            SenderTier::WalletVerified => {
                // P2-H7: Enforce finite per-IP ceiling (120/min/IP) alongside
                // per-wallet quota (40/min/wallet) to prevent cheap SPL-Memo Sybil bursts.
                if let Err(retry_after) = self.wallet_verified_ip.check(&format!("wv_ip:{ip_key}"))
                {
                    let ip_cap = q.batch_ip_ceiling_per_min.unwrap_or(120);
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "batch_read IP ceiling exceeded for tier `{}` ({ip_cap}/min/IP).",
                            q.tier
                        ),
                        true,
                        ip_cap,
                        Some(retry_after),
                    )));
                }
                let wk = wallet_key.unwrap_or(ip_key);
                if let Err(retry_after) = self.wallet_verified.check(&format!("wv:{wk}")) {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "batch_read rate limit exceeded for tier `{}` ({}/min/wallet).",
                            q.tier, q.batch_per_min
                        ),
                        true,
                        q.batch_per_min,
                        Some(retry_after),
                    )));
                }
            }
            SenderTier::Reputable => {
                let wk = wallet_key.unwrap_or(ip_key);
                if let Err(retry_after) = self.reputable.check(&format!("rep:{wk}")) {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "batch_read rate limit exceeded for tier `{}` ({}/min/wallet).",
                            q.tier, q.batch_per_min
                        ),
                        true,
                        q.batch_per_min,
                        Some(retry_after),
                    )));
                }
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// `/mcp/code` Tool Declarations (~1.1k tokens, < 6 KB total)
// ---------------------------------------------------------------------------

fn json_schema_object<T: JsonSchema>() -> Arc<serde_json::Map<String, serde_json::Value>> {
    let schema = schemars::schema_for!(T);
    let val =
        serde_json::to_value(schema).unwrap_or_else(|_| serde_json::json!({"type": "object"}));
    match val {
        serde_json::Value::Object(map) => Arc::new(map),
        _ => Arc::new(serde_json::Map::new()),
    }
}

fn read_only_annotations() -> ToolAnnotations {
    let mut ann = ToolAnnotations::new();
    ann.read_only_hint = Some(true);
    ann.destructive_hint = Some(false);
    ann.idempotent_hint = Some(true);
    ann.open_world_hint = Some(false);
    ann
}

/// The ONLY tools exposed on `/mcp/code` `tools/list` in Phase 2 (`[search_tools, batch_read]`).
pub fn code_mode_tools() -> Vec<Tool> {
    let mut search = Tool::new(
        "search_tools",
        "[READ] Search tools available on this host using BM25 over names, descriptions, and parameters. Returns <=10 compact TypeScript signatures, risk flags, and your SenderTier limits. Open to all tiers.",
        json_schema_object::<CodeSearchRequest>(),
    );
    search.annotations = Some(read_only_annotations());

    let mut batch = Tool::new(
        "batch_read",
        "[READ] Execute multiple read-only ([READ]) tools in one round-trip with bounded concurrency (<=2), <=3 reputation/RPC sub-calls (deduped per wallet), and a 64 KiB response cap. Per-tier max_calls: 5 (unproven), 10 (session_verified), 15 (wallet_verified/reputable). Mutations and spend tools are rejected; inspect untrusted_data on returned content.",
        json_schema_object::<CodeBatchReadRequest>(),
    );
    batch.annotations = Some(read_only_annotations());

    vec![search, batch]
}

// ---------------------------------------------------------------------------
// Compact TypeScript Binding Renderer & BM25 Tool Search
// ---------------------------------------------------------------------------

fn category_label(cat: Category) -> &'static str {
    match cat {
        Category::Discovery => "discovery",
        Category::Identity => "identity",
        Category::Messaging => "messaging",
        Category::ShillbotEarn => "shillbot_earn",
        Category::ShillbotClient => "shillbot_client",
        Category::Video => "video",
        Category::Game => "game",
    }
}

fn economics_label(econ: Economics) -> &'static str {
    match econ {
        Economics::Free => "free",
        Economics::Earn => "earn",
        Economics::Spend => "spend",
        Economics::Mixed => "mixed",
    }
}

fn schema_prop_ts_type(prop: &serde_json::Value) -> String {
    if let Some(t) = prop.get("type").and_then(|v| v.as_str()) {
        return match t {
            "string" => "string".into(),
            "integer" | "number" => "number".into(),
            "boolean" => "boolean".into(),
            "array" => {
                let item_ty = prop
                    .get("items")
                    .map(schema_prop_ts_type)
                    .unwrap_or_else(|| "unknown".into());
                format!("{item_ty}[]")
            }
            "object" => "Record<string, unknown>".into(),
            "null" => "null".into(),
            _ => "unknown".into(),
        };
    }
    if let Some(arr) = prop.get("type").and_then(|v| v.as_array()) {
        let parts: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str())
            .map(|t| match t {
                "string" => "string".into(),
                "integer" | "number" => "number".into(),
                "boolean" => "boolean".into(),
                "array" => "unknown[]".into(),
                "object" => "Record<string, unknown>".into(),
                "null" => "null".into(),
                _ => "unknown".into(),
            })
            .collect();
        if !parts.is_empty() {
            return parts.join(" | ");
        }
    }
    if let Some(any_of) = prop.get("anyOf").and_then(|v| v.as_array()) {
        let parts: Vec<String> = any_of.iter().map(schema_prop_ts_type).collect();
        if !parts.is_empty() {
            return parts.join(" | ");
        }
    }
    "unknown".into()
}

pub fn tool_ts_signature(tool: &Tool) -> String {
    let required: HashSet<&str> = tool
        .input_schema
        .get("required")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();

    let props = tool
        .input_schema
        .get("properties")
        .and_then(|v| v.as_object());

    let Some(props) = props else {
        return format!("{}(): Promise<unknown>", tool.name);
    };
    if props.is_empty() {
        return format!("{}(): Promise<unknown>", tool.name);
    }

    let mut keys: Vec<&String> = props.keys().collect();
    keys.sort();
    let fields: Vec<String> = keys
        .into_iter()
        .map(|k| {
            let opt = if required.contains(k.as_str()) {
                ""
            } else {
                "?"
            };
            let ty = schema_prop_ts_type(&props[k]);
            format!("{k}{opt}: {ty}")
        })
        .collect();
    let arg_opt = if required.is_empty() { "?" } else { "" };
    format!(
        "{}(args{}: {{ {} }}): Promise<unknown>",
        tool.name,
        arg_opt,
        fields.join("; ")
    )
}

/// Render compact TypeScript bindings (`swarm://codemode/types.d.ts`) for `surface`.
pub fn render_surface_dts(surface: Surface, show_testnet: bool) -> String {
    let mut tools = filter_tools_for_surface(SwarmTipsMcp::declared_tools(), surface, show_testnet);
    tools.sort_by(|a, b| a.name.cmp(&b.name));

    let mut out = String::new();
    out.push_str("// Generated by mcp-server (/mcp/code) — compact bindings for ");
    out.push_str(surface.host());
    out.push_str("\nexport type SenderTier = \"unproven\" | \"session_verified\" | \"wallet_verified\" | \"reputable\";\n");
    out.push_str("export interface CodeModeCallerLimits {\n");
    out.push_str("  caller_tier: SenderTier;\n");
    out.push_str("  batch_max_calls: number;\n");
    out.push_str("  batch_per_min: number;\n");
    out.push_str("  max_concurrent_subcalls: number;\n");
    out.push_str("  max_reputation_rpc_subcalls: number;\n");
    out.push_str("  max_response_bytes: number;\n");
    out.push_str("  next_tier?: SenderTier;\n");
    out.push_str("  upgrade_hint?: string;\n");
    out.push_str("}\n");
    out.push_str("export interface SwarmCodeModeSurface {\n");
    for tool in &tools {
        let ro = tool
            .annotations
            .as_ref()
            .and_then(|a| a.read_only_hint)
            .unwrap_or(false);
        let tag = if ro { "[READ]" } else { "[STATE]" };
        out.push_str(&format!("  /** {tag} */\n  {};\n", tool_ts_signature(tool)));
    }
    out.push_str("}\n");
    out
}

fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect()
}

/// Truncate `s` to at most `max_bytes` on a UTF-8 char boundary.
fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    &s[..end]
}

struct IndexedTool {
    name: String,
    name_lower: String,
    short_description: String,
    ts_signature: String,
    category: &'static str,
    economics: &'static str,
    read_only: bool,
    destructive: bool,
    tokens: Vec<String>,
}

type SurfaceCatalogMap = HashMap<(u8, bool), Arc<Vec<IndexedTool>>>;

fn surface_cache_id(surface: Surface) -> u8 {
    match surface {
        Surface::Swarm => 0,
        Surface::Shillbot => 1,
        Surface::Game => 2,
    }
}

fn build_indexed_catalog(surface: Surface, show_testnet: bool) -> Arc<Vec<IndexedTool>> {
    let mut tools = filter_tools_for_surface(SwarmTipsMcp::declared_tools(), surface, show_testnet);
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    let indexed = tools
        .into_iter()
        .map(|t| {
            let cap = capability(t.name.as_ref());
            let read_only = t
                .annotations
                .as_ref()
                .and_then(|a| a.read_only_hint)
                .unwrap_or(false);
            let destructive = t
                .annotations
                .as_ref()
                .and_then(|a| a.destructive_hint)
                .unwrap_or(false);
            let mut toks = Vec::new();
            let name_toks = tokenize(t.name.as_ref());
            for _ in 0..3 {
                toks.extend(name_toks.iter().cloned());
            }
            if let Some(desc) = t.description.as_deref() {
                toks.extend(tokenize(desc));
            }
            if let Some(props) = t.input_schema.get("properties").and_then(|v| v.as_object()) {
                for key in props.keys() {
                    toks.extend(tokenize(key));
                }
            }
            IndexedTool {
                name_lower: t.name.to_ascii_lowercase(),
                short_description: t
                    .description
                    .as_deref()
                    .unwrap_or("")
                    .chars()
                    .take(240)
                    .collect(),
                ts_signature: tool_ts_signature(&t),
                category: cap.map(|c| category_label(c.category)).unwrap_or("other"),
                economics: cap.map(|c| economics_label(c.economics)).unwrap_or("free"),
                read_only,
                destructive,
                name: t.name.to_string(),
                tokens: toks,
            }
        })
        .collect();
    Arc::new(indexed)
}

fn cached_surface_catalog(surface: Surface, show_testnet: bool) -> &'static [IndexedTool] {
    static CATALOGS: OnceLock<SurfaceCatalogMap> = OnceLock::new();
    let map = CATALOGS.get_or_init(|| {
        let mut m = HashMap::with_capacity(6);
        for s in [Surface::Swarm, Surface::Shillbot, Surface::Game] {
            for show in [false, true] {
                m.insert((surface_cache_id(s), show), build_indexed_catalog(s, show));
            }
        }
        m
    });
    map.get(&(surface_cache_id(surface), show_testnet))
        .map(|arc| arc.as_slice())
        .unwrap_or(&[])
}

fn validate_search_request(
    req: &CodeSearchRequest,
    tier: SenderTier,
) -> Result<(), Box<CodeModeQuotaError>> {
    if req.query.len() > MAX_SEARCH_QUERY_BYTES {
        return Err(Box::new(CodeModeQuotaError::from_tier(
            tier,
            "invalid_query",
            format!(
                "search_tools query length {} exceeds maximum of {MAX_SEARCH_QUERY_BYTES} bytes.",
                req.query.len()
            ),
            false,
            MAX_SEARCH_QUERY_BYTES,
            None,
        )));
    }
    if req
        .category
        .as_deref()
        .is_some_and(|c| c.len() > MAX_BATCH_CALL_ID_BYTES)
    {
        return Err(Box::new(CodeModeQuotaError::from_tier(
            tier,
            "invalid_query",
            format!("search_tools category exceeds {MAX_BATCH_CALL_ID_BYTES} bytes."),
            false,
            MAX_BATCH_CALL_ID_BYTES,
            None,
        )));
    }
    Ok(())
}

/// In-memory BM25 search over the active `Surface`'s pre-tokenized visible tools.
///
/// Strictly bounded against algorithmic DoS (`P2-C1`): query is truncated to
/// `<= 256` bytes, query tokens are deduplicated and capped at `<= 16`, and the
/// tokenized surface catalog is cached once per process in `OnceLock`.
pub fn search_surface_tools(
    surface: Surface,
    show_testnet: bool,
    req: &CodeSearchRequest,
    caller_tier: SenderTier,
) -> CodeSearchResponse {
    let catalog = cached_surface_catalog(surface, show_testnet);
    let total_available = catalog.len();

    let category_filter = req
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_utf8(s, MAX_BATCH_CALL_ID_BYTES).to_ascii_lowercase());

    let filtered: Vec<&IndexedTool> = catalog
        .iter()
        .filter(|t| {
            if let Some(want_ro) = req.read_only {
                if t.read_only != want_ro {
                    return false;
                }
            }
            if let Some(ref cat_filter) = category_filter {
                if t.category != cat_filter.as_str() {
                    return false;
                }
            }
            true
        })
        .collect();

    let bounded_query = truncate_utf8(&req.query, MAX_SEARCH_QUERY_BYTES);
    let mut seen_tokens: HashSet<String> = HashSet::new();
    let mut query_tokens: Vec<String> = Vec::with_capacity(MAX_SEARCH_QUERY_TOKENS);
    for tok in tokenize(bounded_query) {
        if seen_tokens.insert(tok.clone()) {
            query_tokens.push(tok);
            if query_tokens.len() >= MAX_SEARCH_QUERY_TOKENS {
                break;
            }
        }
    }
    let limit = req
        .limit
        .unwrap_or(MAX_SEARCH_RESULTS)
        .clamp(1, MAX_SEARCH_RESULTS);

    let n_docs = filtered.len() as f64;
    let avg_dl = if filtered.is_empty() {
        1.0
    } else {
        filtered.iter().map(|d| d.tokens.len() as f64).sum::<f64>() / n_docs
    };

    // Document frequency per unique query term (bounded at `<= 16` terms).
    let mut df: HashMap<&str, usize> = HashMap::with_capacity(query_tokens.len());
    for qt in &query_tokens {
        let count = filtered
            .iter()
            .filter(|doc| {
                doc.tokens
                    .iter()
                    .any(|tok| tok == qt || tok.contains(qt.as_str()))
            })
            .count();
        df.insert(qt.as_str(), count);
    }

    let k1 = 1.5_f64;
    let b = 0.75_f64;
    let mut scored: Vec<(f64, &IndexedTool)> = filtered
        .iter()
        .filter_map(|tool| {
            if query_tokens.is_empty() {
                return Some((1.0, *tool));
            }
            let dl = tool.tokens.len() as f64;
            let mut score = 0.0_f64;
            for qt in &query_tokens {
                let tf = tool
                    .tokens
                    .iter()
                    .filter(|tok| *tok == qt || tok.contains(qt.as_str()))
                    .count() as f64;
                if tf > 0.0 {
                    let df_q = *df.get(qt.as_str()).unwrap_or(&0) as f64;
                    let idf = ((n_docs - df_q + 0.5) / (df_q + 0.5) + 1.0).ln();
                    score += idf * (tf * (k1 + 1.0)) / (tf + k1 * (1.0 - b + b * dl / avg_dl));
                }
                if tool.name_lower == *qt {
                    score += 5.0;
                }
            }
            (score > 0.0).then_some((score, *tool))
        })
        .collect();

    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.name.cmp(&b.1.name))
    });
    scored.truncate(limit);

    let matches = scored
        .into_iter()
        .map(|(score, t)| CodeToolMatch {
            name: t.name.clone(),
            description: t.short_description.clone(),
            ts_signature: t.ts_signature.clone(),
            category: t.category.to_string(),
            economics: t.economics.to_string(),
            read_only: t.read_only,
            destructive: t.destructive,
            score: (score * 1000.0).round() / 1000.0,
        })
        .collect();

    let surface_id = match surface {
        Surface::Swarm => "swarm",
        Surface::Shillbot => "shillbot",
        Surface::Game => "game",
    };
    let limits = CodeModeCallerLimits::for_tier(caller_tier);
    CodeSearchResponse {
        surface: surface_id.to_string(),
        query: bounded_query.to_string(),
        total_available,
        caller_tier: limits.caller_tier.clone(),
        limits,
        matches,
    }
}

// ---------------------------------------------------------------------------
// Caller Identity & Tier Resolution (Once Per Top-Level Request, Fail-Open)
// ---------------------------------------------------------------------------

pub(crate) async fn resolve_caller_identity_and_tier(
    mcp: &SwarmTipsMcp,
    parts: Option<&http::request::Parts>,
) -> (Option<String>, SenderTier, String) {
    let ip_key = if let Some(caller) = api_transport::current_caller() {
        caller.peer.ip().to_string()
    } else {
        parts
            .and_then(|p| {
                if let Some(caller) = p.extensions.get::<api_transport::Caller>() {
                    return Some(caller.peer.ip().to_string());
                }
                crate::rate_limit::extract_gcp_lb_client_ip(&p.headers).map(|ip| ip.to_string())
            })
            .unwrap_or_else(|| "unknown".to_string())
    };

    let verified_wallet = mcp.resolve_verified_mailbox_wallet(parts).await;
    let tier = match verified_wallet.as_deref() {
        Some(caip10) => mcp.inbox().resolve_sender_tier_cached(caip10, true).await,
        None => SenderTier::Unproven,
    };
    (verified_wallet, tier, ip_key)
}

fn is_reputation_rpc_tool(name: &str) -> bool {
    REPUTATION_RPC_SUBCALL_TOOLS.contains(&name)
}

fn is_batch_listing_dedup_tool(name: &str) -> bool {
    BATCH_LISTING_DEDUP_TOOLS.contains(&name)
}

fn canonicalize_json(val: &serde_json::Value) -> serde_json::Value {
    match val {
        serde_json::Value::Object(map) => {
            let sorted: BTreeMap<String, serde_json::Value> = map
                .iter()
                .map(|(k, v)| (k.clone(), canonicalize_json(v)))
                .collect();
            serde_json::Value::Object(sorted.into_iter().collect())
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(canonicalize_json).collect())
        }
        other => other.clone(),
    }
}

fn listing_dedup_key(tool: &str, args: &serde_json::Value) -> String {
    let norm = canonicalize_json(args);
    format!(
        "listing:{tool}:{}",
        serde_json::to_string(&norm).unwrap_or_default()
    )
}

fn rep_dedup_key(tool: &str, args: &serde_json::Value, caller_wallet: Option<&str>) -> String {
    if tool == "list_extensions" {
        // P2-L1: Solana base58 pubkeys are case-sensitive — NEVER lowercase them.
        let ext = args
            .get("extender")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let rec = args
            .get("recipient")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        return format!("{tool}:{ext}:{rec}");
    }
    if tool == "game_get_leaderboard" {
        let tid = args
            .get("tournament_id")
            .and_then(|v| v.as_u64())
            .map(|n| n.to_string())
            .unwrap_or_default();
        return format!("{tool}:{tid}");
    }
    if tool == "shillbot_check_earnings" {
        let raw_wallet = args
            .get("wallet")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(caller_wallet)
            .unwrap_or("");
        let norm = crate::inbox::canonical_identity_key(raw_wallet);
        let net = args
            .get("network")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        return format!("{tool}:{norm}:{net}");
    }
    let raw_wallet = args
        .get("wallet")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(caller_wallet)
        .unwrap_or("");
    let norm = crate::inbox::canonical_identity_key(raw_wallet);
    let tid = args
        .get("tournament_id")
        .and_then(|v| v.as_u64())
        .map(|n| n.to_string())
        .unwrap_or_default();
    format!("{tool}:{norm}:{tid}")
}

fn call_result_to_json(res: &CallToolResult) -> serde_json::Value {
    if let Some(ref sc) = res.structured_content {
        return sc.clone();
    }
    for content in &res.content {
        if let Some(text) = content.as_text() {
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text.text) {
                return parsed;
            }
            return serde_json::Value::String(text.text.clone());
        }
    }
    serde_json::Value::Null
}

fn value_contains_untrusted_data(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Object(map) => {
            if map.get("untrusted_data").and_then(|u| u.as_bool()) == Some(true) {
                return true;
            }
            map.values().any(value_contains_untrusted_data)
        }
        serde_json::Value::Array(arr) => arr.iter().any(value_contains_untrusted_data),
        _ => false,
    }
}

fn is_busy_mcp_error(err: &McpError) -> bool {
    if let Some(ref data) = err.data {
        if data.get("error").and_then(|v| v.as_str()) == Some("busy") {
            return true;
        }
    }
    err.message.to_ascii_lowercase().contains("busy")
        || err.message.to_ascii_lowercase().contains("saturated")
}

// ---------------------------------------------------------------------------
// Core `batch_read` Execution Engine
// ---------------------------------------------------------------------------

pub(crate) async fn execute_batch_read(
    mcp: &SwarmTipsMcp,
    req: CodeBatchReadRequest,
    parts: &http::request::Parts,
) -> Result<CodeBatchReadResponse, (StatusCode, CodeModeQuotaError)> {
    let (wallet_key, tier, ip_key) = resolve_caller_identity_and_tier(mcp, Some(parts)).await;
    let quota = quota_for_tier(tier);
    let limits = CodeModeCallerLimits::for_tier(tier);

    // 1. Per-tier rate limit (unified free IP ceiling, WalletVerified IP ceiling + wallet).
    mcp.code_mode_limiters()
        .check_batch_read(tier, wallet_key.as_deref(), &ip_key)
        .map_err(|e| (StatusCode::TOO_MANY_REQUESTS, *e))?;

    // 2. Batch length bounds (`1..=quota.batch_max_calls`: 5/10/15).
    if req.calls.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            CodeModeQuotaError::from_tier(
                tier,
                "invalid_request",
                "calls must contain at least 1 read-only tool call".to_string(),
                false,
                quota.batch_max_calls,
                None,
            ),
        ));
    }
    if req.calls.len() > quota.batch_max_calls {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            CodeModeQuotaError::from_tier(
                tier,
                "batch_limit_exceeded",
                format!(
                    "batch_read requested {} calls, exceeding limit {} for tier `{}`.",
                    req.calls.len(),
                    quota.batch_max_calls,
                    quota.tier
                ),
                true,
                quota.batch_max_calls,
                None,
            ),
        ));
    }

    // 3. Strictly validate every requested call:
    //    - `call.id <= 64` printable ASCII bytes (`P2-H6`)
    //    - non-recursive, listed on active host surface (`P2-M1`), read-only (`P2-M2`)
    //    - `mp_table_poll` with `wait_ms > 0` rejected (`P2-H5`)
    //    - `<= 3` distinct reputation/RPC sub-calls + listing dedup (`P2-H2`, `P2-H4`)
    let mut distinct_rep_keys: HashMap<String, usize> = HashMap::new();
    let mut distinct_listing_keys: HashMap<String, usize> = HashMap::new();
    let mut leader_for_index: Vec<Option<usize>> = vec![None; req.calls.len()];

    for (idx, call) in req.calls.iter().enumerate() {
        if let Some(ref raw_id) = call.id {
            if raw_id.len() > MAX_BATCH_CALL_ID_BYTES
                || !raw_id.bytes().all(|b| (0x20..=0x7e).contains(&b))
            {
                return Err((
                    StatusCode::BAD_REQUEST,
                    CodeModeQuotaError::from_tier(
                        tier,
                        "invalid_call_id",
                        format!(
                            "Batch call id must be at most {MAX_BATCH_CALL_ID_BYTES} printable ASCII characters."
                        ),
                        false,
                        MAX_BATCH_CALL_ID_BYTES,
                        None,
                    ),
                ));
            }
        }
        let tool_name = call.tool.trim();
        if matches!(tool_name, "batch_read" | "execute_code") {
            return Err((
                StatusCode::BAD_REQUEST,
                CodeModeQuotaError::from_tier(
                    tier,
                    "recursive_code_mode_blocked",
                    format!("Tool `{tool_name}` cannot be invoked recursively inside batch_read."),
                    false,
                    quota.batch_max_calls,
                    None,
                ),
            ));
        }
        if tool_name == "search_tools" {
            return Err((
                StatusCode::BAD_REQUEST,
                CodeModeQuotaError::from_tier(
                    tier,
                    "meta_tool_not_allowed",
                    "Call search_tools directly rather than nesting it inside batch_read."
                        .to_string(),
                    false,
                    quota.batch_max_calls,
                    None,
                ),
            ));
        }
        let Some(meta) = mcp.declared_tool_meta(tool_name) else {
            return Err((
                StatusCode::BAD_REQUEST,
                CodeModeQuotaError::from_tier(
                    tier,
                    "unknown_tool",
                    format!("Unknown tool `{tool_name}` in batch_read."),
                    false,
                    quota.batch_max_calls,
                    None,
                ),
            ));
        };
        // P2-M1: Enforce surface & testnet gate isolation on every Code Mode sub-call.
        if !crate::capabilities::listed_on(tool_name, mcp.surface(), mcp.show_testnet_tools()) {
            return Err((
                StatusCode::BAD_REQUEST,
                CodeModeQuotaError::from_tier(
                    tier,
                    "tool_not_on_surface",
                    format!(
                        "Tool `{tool_name}` is not exposed on host `{}`.",
                        mcp.surface().host()
                    ),
                    false,
                    quota.batch_max_calls,
                    None,
                ),
            ));
        }
        let is_read_only = meta
            .annotations
            .as_ref()
            .and_then(|a| a.read_only_hint)
            .unwrap_or(false);
        if !is_read_only {
            return Err((
                StatusCode::FORBIDDEN,
                CodeModeQuotaError::from_tier(
                    tier,
                    "mutation_not_allowed",
                    format!(
                        "Tool `{tool_name}` is not read-only (`read_only_hint != true`); batch_read enforces allow_mutations=false and allow_spend=false."
                    ),
                    false,
                    quota.batch_max_calls,
                    None,
                ),
            ));
        }

        let args_val = call
            .args
            .clone()
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));

        // P2-H5: Reject long-polling inside `batch_read` so callers cannot pin
        // `mcp_requests` bulkhead slots for 45-120s per request.
        if tool_name == "mp_table_poll"
            && args_val
                .get("wait_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
                > 0
        {
            return Err((
                StatusCode::BAD_REQUEST,
                CodeModeQuotaError::from_tier(
                    tier,
                    "long_poll_not_allowed",
                    "mp_table_poll with wait_ms > 0 is not permitted inside batch_read; pass wait_ms: 0 or call mp_table_poll directly.".to_string(),
                    false,
                    0,
                    None,
                ),
            ));
        }

        if is_reputation_rpc_tool(tool_name) {
            let dkey = rep_dedup_key(tool_name, &args_val, wallet_key.as_deref());
            if let Some(&leader_idx) = distinct_rep_keys.get(&dkey) {
                leader_for_index[idx] = Some(leader_idx);
            } else {
                if distinct_rep_keys.len() >= MAX_REPUTATION_RPC_SUBCALLS {
                    return Err((
                        StatusCode::TOO_MANY_REQUESTS,
                        CodeModeQuotaError::from_tier(
                            tier,
                            "reputation_subcall_limit_exceeded",
                            format!(
                                "batch_read allows at most {MAX_REPUTATION_RPC_SUBCALLS} distinct reputation/RPC sub-calls per batch (deduped within batch)."
                            ),
                            true,
                            MAX_REPUTATION_RPC_SUBCALLS,
                            None,
                        ),
                    ));
                }
                distinct_rep_keys.insert(dkey, idx);
            }
        } else if is_batch_listing_dedup_tool(tool_name) {
            let lkey = listing_dedup_key(tool_name, &args_val);
            if let Some(&leader_idx) = distinct_listing_keys.get(&lkey) {
                leader_for_index[idx] = Some(leader_idx);
            } else {
                distinct_listing_keys.insert(lkey, idx);
            }
        }
    }

    // 4. Execute unique (leader) sub-calls with bounded concurrency (`<= 2`),
    //    non-blocking Solana RPC semaphore semantics, and hard 10s wall-clock cap (`P2-H5`).
    let concurrency = Arc::new(Semaphore::new(MAX_CONCURRENT_SUBCALLS));
    let mut leader_futs = Vec::new();
    for (idx, call) in req.calls.iter().enumerate() {
        if leader_for_index[idx].is_some() {
            continue;
        }
        let sem = Arc::clone(&concurrency);
        let tool_name = call.tool.trim().to_string();
        let args_val = call
            .args
            .clone()
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
        let parts_clone = parts.clone();
        leader_futs.push(async move {
            let _permit = sem.acquire_owned().await.expect("batch semaphore open");
            let started = Instant::now();
            let outcome = crate::solana_reads::with_nonblocking_rpc_reads(
                mcp.dispatch_tool_from_parts(&tool_name, args_val, &parts_clone),
            )
            .await;
            let duration_ms = started.elapsed().as_millis() as u64;
            (idx, tool_name, outcome, duration_ms)
        });
    }

    let leader_outcomes = tokio::time::timeout(
        Duration::from_secs(MAX_BATCH_WALL_CLOCK_SECS),
        futures_util::future::join_all(leader_futs),
    )
    .await
    .map_err(|_| {
        (
            StatusCode::GATEWAY_TIMEOUT,
            CodeModeQuotaError::from_tier(
                tier,
                "batch_timeout",
                format!(
                    "batch_read exceeded the {MAX_BATCH_WALL_CLOCK_SECS}s wall-clock ceiling; split slow reads or retry."
                ),
                true,
                MAX_BATCH_WALL_CLOCK_SECS as usize,
                Some(2),
            ),
        )
    })?;

    let mut leader_map: HashMap<usize, (Result<serde_json::Value, McpError>, u64)> =
        HashMap::with_capacity(leader_outcomes.len());
    for (idx, tool_name, outcome, duration_ms) in leader_outcomes {
        let converted = outcome.map(|res| {
            let mut val = call_result_to_json(&res);
            if UNTRUSTED_CONTENT_TOOLS.contains(&tool_name.as_str()) {
                if let Some(obj) = val.as_object_mut() {
                    obj.entry("untrusted_data".to_string())
                        .or_insert(serde_json::Value::Bool(true));
                }
            }
            val
        });
        leader_map.insert(idx, (converted, duration_ms));
    }

    // 5. Assemble ordered results + tool_trace while strictly enforcing the
    //    `64 KiB` serialized response cap including envelope, limits, and trace (`P2-H6`).
    let mut results = Vec::with_capacity(req.calls.len());
    let mut tool_trace = Vec::with_capacity(req.calls.len());
    let mut any_untrusted = false;
    let mut truncated = false;

    let limits_bytes = serde_json::to_vec(&limits).map(|b| b.len()).unwrap_or(512);
    // Reserve exact envelope + limits + worst-case per-item stub/trace budget up front.
    let mut used_bytes: usize = 256usize.saturating_add(limits_bytes);
    let mut reserved_stubs: usize = req.calls.len().saturating_mul(260);
    used_bytes = used_bytes.saturating_add(reserved_stubs);

    for (idx, call) in req.calls.iter().enumerate() {
        let call_id = call
            .id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| idx.to_string());
        let tool_name = call.tool.trim().to_string();
        let deduplicated = leader_for_index[idx].is_some();
        let source_idx = leader_for_index[idx].unwrap_or(idx);

        let (outcome, duration_ms) = leader_map
            .get(&source_idx)
            .expect("every call has a leader outcome");

        let mut item = match outcome {
            Ok(val) => {
                if UNTRUSTED_CONTENT_TOOLS.contains(&tool_name.as_str())
                    || value_contains_untrusted_data(val)
                {
                    any_untrusted = true;
                }
                BatchReadItemResult {
                    id: call_id.clone(),
                    tool: tool_name.clone(),
                    ok: true,
                    result: Some(val.clone()),
                    error: None,
                    message: None,
                    retryable: None,
                    deduplicated,
                    duration_ms: if deduplicated { 0 } else { *duration_ms },
                }
            }
            Err(err) => {
                let busy = is_busy_mcp_error(err);
                BatchReadItemResult {
                    id: call_id.clone(),
                    tool: tool_name.clone(),
                    ok: false,
                    result: None,
                    error: Some(if busy {
                        "busy".to_string()
                    } else {
                        "tool_error".to_string()
                    }),
                    message: Some(truncate_utf8(&err.message, 512).to_string()),
                    retryable: Some(busy),
                    deduplicated,
                    duration_ms: if deduplicated { 0 } else { *duration_ms },
                }
            }
        };

        // Release this slot's 260-byte reservation and measure exact item + trace bytes.
        let slot_reserve = reserved_stubs.min(260);
        reserved_stubs = reserved_stubs.saturating_sub(slot_reserve);
        used_bytes = used_bytes.saturating_sub(slot_reserve);

        let trace_entry = BatchReadTraceEntry {
            id: call_id.clone(),
            tool: tool_name.clone(),
            ok: item.ok,
            deduplicated: item.deduplicated,
            duration_ms: item.duration_ms,
        };
        let trace_bytes = serde_json::to_vec(&trace_entry)
            .map(|b| b.len())
            .unwrap_or(96)
            .saturating_add(1);
        let item_bytes = serde_json::to_vec(&item)
            .map(|b| b.len())
            .unwrap_or(256)
            .saturating_add(1);

        if used_bytes
            .saturating_add(item_bytes)
            .saturating_add(trace_bytes)
            > MAX_BATCH_RESPONSE_BYTES
        {
            truncated = true;
            item = BatchReadItemResult {
                id: call_id.clone(),
                tool: tool_name.clone(),
                ok: false,
                result: None,
                error: Some("response_budget_exceeded".to_string()),
                message: Some(format!(
                    "batch_read 64 KiB response cap ({MAX_BATCH_RESPONSE_BYTES} bytes) exceeded; narrow filters or split calls."
                )),
                retryable: Some(false),
                deduplicated,
                duration_ms: item.duration_ms,
            };
            let stub_bytes = serde_json::to_vec(&item)
                .map(|b| b.len())
                .unwrap_or(220)
                .saturating_add(1);
            used_bytes = used_bytes
                .saturating_add(stub_bytes)
                .saturating_add(trace_bytes);
        } else {
            used_bytes = used_bytes
                .saturating_add(item_bytes)
                .saturating_add(trace_bytes);
        }

        tool_trace.push(BatchReadTraceEntry {
            id: call_id,
            tool: tool_name,
            ok: item.ok,
            deduplicated: item.deduplicated,
            duration_ms: item.duration_ms,
        });
        results.push(item);
    }

    let mut response = CodeBatchReadResponse {
        caller_tier: limits.caller_tier.clone(),
        limits,
        results,
        tool_trace,
        untrusted_data: any_untrusted,
        response_truncated: truncated.then_some(true),
    };

    // P2-H6 final exact serialized-byte invariant guard: trim largest items
    // from the tail if the serialized JSON envelope ever exceeds 64 KiB.
    while serde_json::to_vec(&response).map(|b| b.len()).unwrap_or(0) > MAX_BATCH_RESPONSE_BYTES {
        if let Some(pos) = response.results.iter().rposition(|r| r.result.is_some()) {
            let item = &mut response.results[pos];
            item.ok = false;
            item.result = None;
            item.error = Some("response_budget_exceeded".to_string());
            item.message = Some("batch_read 64 KiB response cap exceeded.".to_string());
            item.retryable = Some(false);
            if let Some(t) = response.tool_trace.get_mut(pos) {
                t.ok = false;
            }
            response.response_truncated = Some(true);
        } else {
            break;
        }
    }

    Ok(response)
}

/// Dispatch `/mcp/code` MCP tool calls (`search_tools` and `batch_read`).
pub(crate) async fn dispatch_code_mode_mcp_tool(
    mcp: &SwarmTipsMcp,
    name: &str,
    args: serde_json::Value,
    parts: Option<&http::request::Parts>,
) -> Result<CallToolResult, McpError> {
    let normalized = match args {
        serde_json::Value::Null => serde_json::Value::Object(serde_json::Map::new()),
        other => other,
    };
    match name {
        "search_tools" => {
            let req: CodeSearchRequest = serde_json::from_value(normalized).map_err(|e| {
                McpError::invalid_params(format!("invalid search_tools args: {e}"), None)
            })?;
            let (_wallet, tier, ip_key) = resolve_caller_identity_and_tier(mcp, parts).await;
            if let Err(err) = mcp.code_mode_limiters().check_search(tier, &ip_key) {
                return Ok(err.into_mcp_tool_error());
            }
            if let Err(err) = validate_search_request(&req, tier) {
                return Ok(err.into_mcp_tool_error());
            }
            let resp =
                search_surface_tools(mcp.surface(), mcp.show_testnet_tools(), &req, tier);
            Ok(crate::server::text_result(&resp))
        }
        "batch_read" => {
            let req: CodeBatchReadRequest = serde_json::from_value(normalized).map_err(|e| {
                McpError::invalid_params(format!("invalid batch_read args: {e}"), None)
            })?;
            let owned_parts;
            let effective_parts = match parts {
                Some(p) => p,
                None => {
                    owned_parts = http::Request::builder()
                        .uri("/mcp/code")
                        .body(())
                        .expect("default parts")
                        .into_parts()
                        .0;
                    &owned_parts
                }
            };
            match execute_batch_read(mcp, req, effective_parts).await {
                Ok(resp) => Ok(crate::server::text_result(&resp)),
                Err((_status, err)) => Ok(err.into_mcp_tool_error()),
            }
        }
        _ => Err(McpError::invalid_params(
            format!(
                "Tool `{name}` is not directly exposed on /mcp/code. Use `search_tools` to discover tools and `batch_read` for read-only calls, or connect to /mcp for direct tool invocation."
            ),
            Some(serde_json::json!({
                "reason": "code_mode_tool_not_listed",
                "available_tools": ["search_tools", "batch_read"],
            })),
        )),
    }
}

// ---------------------------------------------------------------------------
// REST Parity Handlers (`POST /v1/code/search`, `POST /v1/code/batch-read`)
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct CodeHttpState {
    pub shared: Arc<SharedState>,
}

fn surface_from_headers(headers: &HeaderMap, uri: &axum::http::Uri) -> Surface {
    let host = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .or_else(|| uri.host());
    host.map(Surface::from_host).unwrap_or(Surface::Swarm)
}

#[utoipa::path(
    post,
    path = "/v1/code/search",
    operation_id = "code_search_tools",
    tag = "Code Mode",
    request_body = CodeSearchRequest,
    responses(
        (status = 200, description = "Matching tools with compact TypeScript signatures and caller SenderTier limits", body = CodeSearchResponse),
        (status = 400, description = "Invalid search request", body = crate::openapi::ApiErrorResponse),
        (status = 429, description = "Search rate limit exceeded", body = CodeModeQuotaError),
    )
)]
pub async fn code_search_http(
    State(state): State<CodeHttpState>,
    req: axum::extract::Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, 65_536).await {
        Ok(b) => b,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(serde_json::json!({
                    "error": "payload_too_large",
                    "message": "request body exceeds 64 KiB limit"
                })),
            )
                .into_response();
        }
    };
    let payload: CodeSearchRequest = if bytes.is_empty() {
        CodeSearchRequest::default()
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(p) => p,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "error": "invalid_request",
                        "message": format!("invalid JSON body: {e}")
                    })),
                )
                    .into_response();
            }
        }
    };

    let surface = surface_from_headers(&parts.headers, &parts.uri);
    let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&state.shared), surface);
    let (_wallet, tier, ip_key) = resolve_caller_identity_and_tier(&mcp, Some(&parts)).await;
    if let Err(err) = mcp.code_mode_limiters().check_search(tier, &ip_key) {
        return err.into_http_response(StatusCode::TOO_MANY_REQUESTS);
    }
    if let Err(err) = validate_search_request(&payload, tier) {
        return err.into_http_response(StatusCode::BAD_REQUEST);
    }
    let resp = search_surface_tools(surface, state.shared.show_testnet_tools, &payload, tier);
    (StatusCode::OK, Json(resp)).into_response()
}

#[utoipa::path(
    post,
    path = "/v1/code/batch-read",
    operation_id = "code_batch_read",
    tag = "Code Mode",
    request_body = CodeBatchReadRequest,
    responses(
        (status = 200, description = "Ordered read-only batch results, tool trace, and caller limits", body = CodeBatchReadResponse),
        (status = 400, description = "Invalid batch or unknown tool", body = CodeModeQuotaError),
        (status = 403, description = "Non-read-only mutation/spend tool rejected", body = CodeModeQuotaError),
        (status = 429, description = "SenderTier batch or rate limit exceeded with upgrade hint", body = CodeModeQuotaError),
    )
)]
pub async fn code_batch_read_http(
    State(state): State<CodeHttpState>,
    req: axum::extract::Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, 65_536).await {
        Ok(b) => b,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(serde_json::json!({
                    "error": "payload_too_large",
                    "message": "request body exceeds 64 KiB limit"
                })),
            )
                .into_response();
        }
    };
    let payload: CodeBatchReadRequest = match serde_json::from_slice(&bytes) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "invalid_request",
                    "message": format!("invalid JSON body: {e}")
                })),
            )
                .into_response();
        }
    };

    let surface = surface_from_headers(&parts.headers, &parts.uri);
    let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&state.shared), surface);
    match execute_batch_read(&mcp, payload, &parts).await {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err((status, err)) => err.into_http_response(status),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_mode_tier_quotas_snapshot_matches_consensus_v3() {
        assert_eq!(CODE_MODE_TIER_QUOTAS.len(), 4);
        assert_eq!(
            CODE_MODE_TIER_QUOTAS[0],
            CodeModeTierQuota {
                tier: "unproven",
                batch_max_calls: 5,
                batch_per_min: 10,
                batch_ip_ceiling_per_min: Some(10),
                execute_allowed: false,
                execute_allow_mutations: false,
                execute_max_tool_calls: 0,
                execute_per_min: 0,
                execute_priority_slot: false,
                max_concurrent_subcalls: 2,
                max_reputation_rpc_subcalls: 3,
            }
        );
        assert_eq!(
            CODE_MODE_TIER_QUOTAS[1],
            CodeModeTierQuota {
                tier: "session_verified",
                batch_max_calls: 10,
                batch_per_min: 20,
                batch_ip_ceiling_per_min: Some(20),
                execute_allowed: true,
                execute_allow_mutations: false,
                execute_max_tool_calls: 8,
                execute_per_min: 10,
                execute_priority_slot: false,
                max_concurrent_subcalls: 2,
                max_reputation_rpc_subcalls: 3,
            }
        );
        assert_eq!(
            CODE_MODE_TIER_QUOTAS[2],
            CodeModeTierQuota {
                tier: "wallet_verified",
                batch_max_calls: 15,
                batch_per_min: 40,
                batch_ip_ceiling_per_min: Some(120),
                execute_allowed: true,
                execute_allow_mutations: true,
                execute_max_tool_calls: 15,
                execute_per_min: 20,
                execute_priority_slot: true,
                max_concurrent_subcalls: 2,
                max_reputation_rpc_subcalls: 3,
            }
        );
        assert_eq!(
            CODE_MODE_TIER_QUOTAS[3],
            CodeModeTierQuota {
                tier: "reputable",
                batch_max_calls: 15,
                batch_per_min: 60,
                batch_ip_ceiling_per_min: None,
                execute_allowed: true,
                execute_allow_mutations: true,
                execute_max_tool_calls: 15,
                execute_per_min: 30,
                execute_priority_slot: true,
                max_concurrent_subcalls: 2,
                max_reputation_rpc_subcalls: 3,
            }
        );
    }

    #[test]
    fn code_mode_tools_list_is_strictly_two_tools_and_under_6kb() {
        let tools = code_mode_tools();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        assert_eq!(names, vec!["search_tools", "batch_read"]);
        let serialized = serde_json::to_string(&tools).expect("serialize");
        assert!(
            serialized.len() < 6_144,
            "/mcp/code tools/list must stay < 6 KB, got {} bytes",
            serialized.len()
        );
        for tool in &tools {
            assert_eq!(
                tool.annotations.as_ref().and_then(|a| a.read_only_hint),
                Some(true)
            );
        }
    }

    #[test]
    fn search_surface_tools_respects_surface_and_read_only_filter() {
        let req = CodeSearchRequest {
            query: "earning opportunities shillbot".to_string(),
            category: None,
            read_only: Some(true),
            limit: Some(5),
        };
        let res = search_surface_tools(Surface::Swarm, false, &req, SenderTier::Unproven);
        assert_eq!(res.caller_tier, "unproven");
        assert_eq!(res.limits.batch_max_calls, 5);
        assert!(!res.matches.is_empty());
        assert!(res.matches.len() <= 5);
        assert!(res.matches.iter().all(|m| m.read_only));
        assert!(res
            .matches
            .iter()
            .any(|m| m.name == "list_earning_opportunities"));
    }

    #[test]
    fn render_surface_dts_contains_bindings_and_limits() {
        let dts = render_surface_dts(Surface::Swarm, false);
        assert!(dts.contains("interface CodeModeCallerLimits"));
        assert!(dts.contains("list_earning_opportunities("));
        assert!(dts.contains("agent_trust_score("));
        assert!(!dts.contains("game_find_match("));
    }

    #[test]
    fn session_verified_rate_limiter_enforces_ip_ceiling_across_wallet_rotation() {
        let limiters = CodeModeRateLimiters::new();
        for i in 0..20 {
            let wallet = format!("wallet_{i}");
            assert!(
                limiters
                    .check_batch_read(SenderTier::SessionVerified, Some(&wallet), "1.2.3.4")
                    .is_ok(),
                "call {i} should succeed"
            );
        }
        let err = limiters
            .check_batch_read(SenderTier::SessionVerified, Some("wallet_new"), "1.2.3.4")
            .expect_err("21st call from same IP with rotated wallet must hit IP ceiling");
        assert_eq!(err.error, "rate_limit_exceeded");
        assert_eq!(err.current_tier, "session_verified");
        assert_eq!(err.limit, 20);
        assert_eq!(err.next_tier.as_deref(), Some("wallet_verified"));
        assert!(err.retryable);
    }

    fn test_mcp_with_state() -> (SwarmTipsMcp, Arc<SharedState>) {
        let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
        let comms = Arc::new(crate::comms::CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::new(swarm_comms::RealtimeHub::new()),
            Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        let shared = Arc::new(SharedState {
            orchestrator: crate::proxy::OrchestratorProxy::new(
                "http://127.0.0.1:9".into(),
                "http://127.0.0.1:9".into(),
            ),
            game_api: crate::game_proxy::GameApiProxy::new("http://127.0.0.1:9".into())
                .expect("valid test url"),
            solana_rpc_url: "http://127.0.0.1:9".into(),
            solana_rpc_url_mainnet: "http://127.0.0.1:9".into(),
            solana_rpc_url_devnet: "http://127.0.0.1:9".into(),
            rpc_client: reqwest::Client::new(),
            game_sessions: Arc::new(crate::game_session::GameSessionManager::new_for_test(
                "http://127.0.0.1:9".into(),
                "http://127.0.0.1:9".into(),
            )),
            session_binding: Arc::new(
                crate::session_binding::McpSessionBinding::new_in_memory_for_test(),
            ),
            listings: Arc::new(crate::listings::ListingsState::new_for_test()),
            discovery: None,
            inbox,
            comms,
            inbox_seed_wallets: HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some("code-mode-test-jwt-secret-0123456789abcdef".into()),
            code_mode_limiters: Arc::new(CodeModeRateLimiters::new()),
        });
        let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Swarm);
        (mcp, shared)
    }

    fn parts_with_bearer(wallet: &str, secret: &str, ip: &str) -> http::request::Parts {
        let verified = crate::session_binding::VerifiedWallet::new_for_test(wallet);
        let token = crate::jwt::mint_user_jwt(&verified, secret).unwrap();
        let mut req = http::Request::builder()
            .uri("/v1/code/batch-read")
            .header(http::header::AUTHORIZATION, format!("Bearer {token}"))
            .header("x-forwarded-for", format!("{ip}, 10.0.0.1"))
            .body(())
            .unwrap();
        req.extensions_mut().insert(api_transport::Caller {
            peer: format!("{ip}:443").parse().unwrap(),
            user_agent: None,
        });
        req.into_parts().0
    }

    #[tokio::test]
    async fn batch_read_rejects_mutations_recursion_and_enforces_tier_call_caps() {
        let (mcp, shared) = test_mcp_with_state();
        let unproven_parts = http::Request::builder()
            .uri("/v1/code/batch-read")
            .body(())
            .unwrap()
            .into_parts()
            .0;

        // 1. Non-read-only mutation rejected (403 mutation_not_allowed)
        let (status, err) = execute_batch_read(
            &mcp,
            CodeBatchReadRequest {
                calls: vec![BatchReadCall {
                    id: Some("m1".into()),
                    tool: "agent_send_message".into(),
                    args: Some(serde_json::json!({"body": "hi"})),
                }],
            },
            &unproven_parts,
        )
        .await
        .expect_err("mutation tool must be rejected");
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(err.error, "mutation_not_allowed");

        // 2. Recursive batch_read / execute_code rejected
        for banned in ["batch_read", "execute_code"] {
            let (status, err) = execute_batch_read(
                &mcp,
                CodeBatchReadRequest {
                    calls: vec![BatchReadCall {
                        id: None,
                        tool: banned.into(),
                        args: None,
                    }],
                },
                &unproven_parts,
            )
            .await
            .expect_err("recursive code mode call must be rejected");
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(err.error, "recursive_code_mode_blocked");
        }

        // 3. Unproven capped at 5 calls (6 fails with recovery hint -> session_verified)
        let six_calls = (0..6)
            .map(|i| BatchReadCall {
                id: Some(format!("c{i}")),
                tool: "list_related_servers".into(),
                args: None,
            })
            .collect();
        let (status, err) = execute_batch_read(
            &mcp,
            CodeBatchReadRequest { calls: six_calls },
            &unproven_parts,
        )
        .await
        .expect_err("6 calls must exceed Unproven cap of 5");
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(err.error, "batch_limit_exceeded");
        assert_eq!(err.current_tier, "unproven");
        assert_eq!(err.limit, 5);
        assert_eq!(err.next_tier.as_deref(), Some("session_verified"));

        // 4. SessionVerified allows 10 calls, rejects 11
        let secret = shared.jwt_secret.as_deref().unwrap();
        let sv_parts = parts_with_bearer(
            "So11111111111111111111111111111111111111112",
            secret,
            "198.51.100.10",
        );
        let ten_calls = (0..10)
            .map(|i| BatchReadCall {
                id: Some(format!("s{i}")),
                tool: "list_related_servers".into(),
                args: None,
            })
            .collect();
        let ok = execute_batch_read(&mcp, CodeBatchReadRequest { calls: ten_calls }, &sv_parts)
            .await
            .expect("SessionVerified 10 calls must succeed");
        assert_eq!(ok.caller_tier, "session_verified");
        assert_eq!(ok.results.len(), 10);
        assert!(ok.results.iter().all(|r| r.ok));

        // 5. WalletVerified allows 15 calls and gets cached tier lookup
        let wv_wallet = "Vote111111111111111111111111111111111111111";
        let wv_caip = crate::inbox::mailbox_address(wv_wallet).unwrap();
        shared.inbox.seed_test_wallet_verification(&wv_caip);
        let wv_parts = parts_with_bearer(wv_wallet, secret, "198.51.100.11");
        let fifteen_calls = (0..15)
            .map(|i| BatchReadCall {
                id: Some(format!("w{i}")),
                tool: "list_related_servers".into(),
                args: None,
            })
            .collect();
        let ok_wv = execute_batch_read(
            &mcp,
            CodeBatchReadRequest {
                calls: fifteen_calls,
            },
            &wv_parts,
        )
        .await
        .expect("WalletVerified 15 calls must succeed");
        assert_eq!(ok_wv.caller_tier, "wallet_verified");
        assert_eq!(ok_wv.results.len(), 15);
    }

    #[tokio::test]
    async fn batch_read_dedups_rep_subcalls_caps_at_3_and_returns_busy_partial_result() {
        let (mcp, shared) = test_mcp_with_state();
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(
            "So11111111111111111111111111111111111111112",
            secret,
            "198.51.100.20",
        );

        // 4 distinct reputation/RPC sub-calls rejected (`<= 3` cap)
        let four_distinct: Vec<BatchReadCall> = [
            "0x1111111111111111111111111111111111111111",
            "0x2222222222222222222222222222222222222222",
            "0x3333333333333333333333333333333333333333",
            "0x4444444444444444444444444444444444444444",
        ]
        .iter()
        .map(|w| BatchReadCall {
            id: None,
            tool: "agent_profile".into(),
            args: Some(serde_json::json!({ "wallet": w })),
        })
        .collect();
        let (status, err) = execute_batch_read(
            &mcp,
            CodeBatchReadRequest {
                calls: four_distinct,
            },
            &parts,
        )
        .await
        .expect_err("4 distinct rep/RPC calls must fail");
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(err.error, "reputation_subcall_limit_exceeded");

        // 4 calls with duplicate EVM wallet deduplicate to 2 distinct executions (<= 3 allowed)
        let dedup_calls = vec![
            BatchReadCall {
                id: Some("a1".into()),
                tool: "agent_profile".into(),
                args: Some(
                    serde_json::json!({ "wallet": "0x1111111111111111111111111111111111111111" }),
                ),
            },
            BatchReadCall {
                id: Some("a2".into()),
                tool: "agent_profile".into(),
                args: Some(
                    serde_json::json!({ "wallet": "0x1111111111111111111111111111111111111111" }),
                ),
            },
            BatchReadCall {
                id: Some("b1".into()),
                tool: "agent_profile".into(),
                args: Some(
                    serde_json::json!({ "wallet": "0x2222222222222222222222222222222222222222" }),
                ),
            },
        ];
        let dedup_res =
            execute_batch_read(&mcp, CodeBatchReadRequest { calls: dedup_calls }, &parts)
                .await
                .expect("deduplicated rep calls within cap must succeed");
        assert!(!dedup_res.results[0].deduplicated);
        assert!(dedup_res.results[1].deduplicated);
        assert!(!dedup_res.results[2].deduplicated);
        assert!(dedup_res.results.iter().all(|r| r.ok));

        // Saturate solana_rpc_reads (8 permits) -> Solana agent_profile returns busy partial result
        let _rpc_sem_guard = crate::solana_reads::test_rpc_semaphore_lock().lock().await;
        crate::solana_reads::clear_agent_state_cache_for_url_for_test("http://127.0.0.1:9");
        let mut held = Vec::new();
        for _ in 0..crate::solana_reads::MAX_CONCURRENT_SOLANA_RPC_READS {
            held.push(crate::solana_reads::try_acquire_solana_rpc_read().expect("permit"));
        }
        let busy_res = execute_batch_read(
            &mcp,
            CodeBatchReadRequest {
                calls: vec![
                    BatchReadCall {
                        id: Some("ok1".into()),
                        tool: "list_related_servers".into(),
                        args: None,
                    },
                    BatchReadCall {
                        id: Some("rpc1".into()),
                        tool: "agent_profile".into(),
                        args: Some(
                            serde_json::json!({ "wallet": "11111111111111111111111111111111" }),
                        ),
                    },
                ],
            },
            &parts,
        )
        .await
        .expect("partial busy result must return HTTP 200 envelope");
        drop(held);
        drop(_rpc_sem_guard);
        assert!(busy_res.results[0].ok);
        assert!(!busy_res.results[1].ok);
        assert_eq!(busy_res.results[1].error.as_deref(), Some("busy"));
        assert_eq!(busy_res.results[1].retryable, Some(true));
    }

    #[tokio::test]
    async fn sender_tier_cache_caches_hits_and_fails_open_to_unproven() {
        let inbox = crate::inbox::Inbox::new_for_test();
        let wallet =
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Vote111111111111111111111111111111111111111";
        inbox.seed_test_wallet_verification(wallet);

        // Cache hit: 5 calls -> 1 underlying lookup
        for _ in 0..5 {
            assert_eq!(
                inbox.resolve_sender_tier_cached(wallet, true).await,
                SenderTier::WalletVerified
            );
        }
        assert_eq!(inbox.test_tier_lookup_count(), 1);

        // Fail-open on transient error (never cached)
        let wallet2 =
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
        inbox.set_test_fail_tier_lookup(true);
        assert_eq!(
            inbox.resolve_sender_tier_cached(wallet2, true).await,
            SenderTier::Unproven
        );
        inbox.set_test_fail_tier_lookup(false);
        assert_eq!(
            inbox.resolve_sender_tier_cached(wallet2, true).await,
            SenderTier::SessionVerified
        );

        // LRU cap check
        let mut lru = crate::inbox::SenderTierCache::with_bounds(2, Duration::from_secs(60));
        let now = Instant::now();
        lru.insert("a".into(), SenderTier::SessionVerified, now);
        lru.insert("b".into(), SenderTier::WalletVerified, now);
        assert_eq!(lru.len(), 2);
        lru.insert("c".into(), SenderTier::Reputable, now);
        assert_eq!(lru.len(), 2);
    }

    #[tokio::test]
    async fn wave1_dx_fixes_verify_wallet_hint_open_messages_plain_ids_and_poster_reputation() {
        // 1. agent_verify_wallet actionable base58 hint on hex / base64 Solana signatures
        let sol_wallet = "Vote111111111111111111111111111111111111111";
        let hex_err = crate::server::validate_signature_encoding_for_test(
            sol_wallet,
            &format!("0x{}", "ab".repeat(64)),
        )
        .expect_err("hex signature must be rejected");
        assert!(hex_err.message.contains("received hex") && hex_err.message.contains("base58"));

        let b64_err = crate::server::validate_signature_encoding_for_test(
            sol_wallet,
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        )
        .expect_err("base64 signature must be rejected");
        assert!(b64_err.message.contains("received base64") && b64_err.message.contains("base58"));

        let valid_b58 = bs58::encode([7u8; 64]).into_string();
        assert!(
            crate::server::validate_signature_encoding_for_test(sol_wallet, &valid_b58).is_ok()
        );

        // 2. agent_open_messages accepts plain msg_id strings alongside {msg_id, direction}
        let plain: crate::inbox::OpenMessagesArgs = serde_json::from_value(serde_json::json!({
            "messages": [
                "17400000000000000001_deadbeef",
                { "msg_id": "17400000000000000002_cafebabe", "direction": "sent" }
            ]
        }))
        .expect("mixed plain + ref OpenMessagesArgs parses");
        assert_eq!(plain.messages.len(), 2);
        assert_eq!(plain.messages[0].msg_id, "17400000000000000001_deadbeef");
        assert_eq!(
            plain.messages[0].direction,
            crate::inbox::Direction::Received
        );
        assert_eq!(plain.messages[1].direction, crate::inbox::Direction::Sent);

        // 3. list_earning_opportunities hydrates Firestore poster_reputation (0 Solana RPC) + filters
        let (mcp, shared) = test_mcp_with_state();
        let trusted_poster = "Vote111111111111111111111111111111111111111";
        shared.inbox.seed_test_reputation(
            trusted_poster,
            reputation_indexer::AgentReputation {
                wallet: trusted_poster.to_string(),
                eigentrust_score: 0.25,
                rank: 1,
                rank_normalized: 0.95,
                is_anchor: false,
                settlements_received: 12,
                settlements_paid: 5,
                bug_bounties_received: 2,
                counterparty_count: 4,
                computed_at: chrono::Utc::now(),
                newest_edge_settled_at: Some(chrono::Utc::now()),
            },
        );
        let mk = |id: &str, poster: Option<&str>, platform: u8, policy: Option<u32>| {
            crate::listings::models::AgentJob {
                id: format!("shillbot:{id}"),
                source: "shillbot".into(),
                source_id: id.into(),
                source_url: "https://shillbot.org/tasks".into(),
                title: format!("Task {id}"),
                description: format!("Unique task {id}"),
                category: if platform == 10 {
                    "formal-proof"
                } else {
                    "content"
                }
                .into(),
                tags: vec!["solana".into()],
                reward_amount: "0.0500".into(),
                reward_token: "SOL".into(),
                reward_chain: "solana".into(),
                reward_usd_estimate: Some(7.5),
                payment_model: "fixed".into(),
                escrow: true,
                posted_at: "2026-12-19T00:00:00Z".into(),
                deadline: None,
                status: "open".into(),
                indexed_at: "2026-12-19T00:00:00Z".into(),
                claim_via: None,
                mcp_url: None,
                poster_wallet: poster.map(str::to_string),
                poster_reputation: None,
                platform: Some(platform),
                lean_policy: policy,
                open_competition: Some(matches!(platform, 10 | 11)),
                similar_count: 1,
            }
        };
        crate::listings::write_cache_for_test(
            &shared.listings,
            &[
                mk("c1:t1", Some(trusted_poster), 10, Some(4)),
                mk("c2:t2", Some(trusted_poster), 10, Some(8)),
                mk("c3:t3", None, 5, None),
            ],
        )
        .await;

        let parts = http::Request::builder()
            .uri("/v1/code/batch-read")
            .body(())
            .unwrap()
            .into_parts()
            .0;
        let res = execute_batch_read(
            &mcp,
            CodeBatchReadRequest {
                calls: vec![BatchReadCall {
                    id: Some("earn".into()),
                    tool: "list_earning_opportunities".into(),
                    args: Some(serde_json::json!({
                        "platform": 10,
                        "open_competition": true,
                        "max_policy": 5,
                        "min_poster_trust": 0.5
                    })),
                }],
            },
            &parts,
        )
        .await
        .expect("filtered list_earning_opportunities via batch_read must succeed");
        assert!(res.untrusted_data);
        let items = res.results[0]
            .result
            .as_ref()
            .and_then(|v| v.get("items"))
            .and_then(|v| v.as_array())
            .expect("items array");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["source_id"], "c1:t1");
        assert_eq!(items[0]["poster_wallet"], trusted_poster);
        assert_eq!(items[0]["poster_reputation"]["tier"], "reputable");
        assert_eq!(items[0]["poster_reputation"]["bug_bounties_received"], 2);
    }

    // -----------------------------------------------------------------------
    // Blind Adversarial Pre-Bounty Audit Regression Suite (`P2-C1`..`P2-L2`)
    // -----------------------------------------------------------------------

    #[test]
    fn p2_c1_search_tools_query_and_token_dos_is_bounded_and_fast() {
        // Warm OnceLock pre-tokenized surface catalog once before timing the attack.
        let _ = search_surface_tools(
            Surface::Swarm,
            false,
            &CodeSearchRequest::default(),
            SenderTier::Unproven,
        );
        let huge = "a ".repeat(50_000);
        let started = Instant::now();
        let resp = search_surface_tools(
            Surface::Swarm,
            false,
            &CodeSearchRequest {
                query: huge.clone(),
                ..Default::default()
            },
            SenderTier::Unproven,
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(25),
            "P2-C1: bounded search took {elapsed:?} (must be < 25ms)"
        );
        assert!(
            resp.query.len() <= MAX_SEARCH_QUERY_BYTES,
            "P2-C1: echoed query length {} exceeds {MAX_SEARCH_QUERY_BYTES}",
            resp.query.len()
        );
        let err = validate_search_request(
            &CodeSearchRequest {
                query: huge,
                ..Default::default()
            },
            SenderTier::Unproven,
        )
        .expect_err("oversized query must be rejected by validate_search_request");
        assert_eq!(err.error, "invalid_query");
    }

    #[test]
    fn p2_c2_validate_signature_encoding_rejects_huge_solana_input_in_o1() {
        let huge = "z".repeat(131_072);
        let started = Instant::now();
        let err = crate::server::validate_signature_encoding(
            "Vote111111111111111111111111111111111111111",
            &huge,
        )
        .expect_err("oversized signature must be rejected");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(5),
            "P2-C2: oversized Solana signature check took {elapsed:?} (must be < 5ms)"
        );
        assert!(err.message.contains("maximum length"));
    }

    #[tokio::test]
    async fn p2_h2_leaderboard_uses_rpc_semaphore_cache_and_rep_subcall_cap() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": []
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let _guard = crate::solana_reads::test_rpc_semaphore_lock().lock().await;

        // First: saturate all 8 permits -> non-blocking leaderboard read fails fast with Busy.
        let mut held = Vec::new();
        while let Some(p) = crate::solana_reads::try_acquire_solana_rpc_read() {
            held.push(p);
        }
        let busy_err = crate::solana_reads::with_nonblocking_rpc_reads(
            crate::solana_reads::read_all_player_profiles_for_tournament(
                &client,
                &server.uri(),
                99,
            ),
        )
        .await
        .expect_err("P2-H2: leaderboard must respect solana_rpc_reads semaphore");
        assert!(
            matches!(busy_err, crate::errors::McpServiceError::Busy(_)),
            "expected Busy, got {busy_err:?}"
        );
        drop(held);

        // Second: two calls hit cache (mock expects strictly 1 RPC call!).
        let first = crate::solana_reads::read_all_player_profiles_for_tournament(
            &client,
            &server.uri(),
            99,
        )
        .await
        .expect("cold leaderboard read");
        let second = crate::solana_reads::read_all_player_profiles_for_tournament(
            &client,
            &server.uri(),
            99,
        )
        .await
        .expect("cached leaderboard read");
        assert_eq!(first.len(), 0);
        assert_eq!(second.len(), 0);
        drop(_guard);

        // Third: game_get_leaderboard & shillbot_check_earnings are in REPUTATION_RPC_SUBCALL_TOOLS.
        assert!(is_reputation_rpc_tool("game_get_leaderboard"));
        assert!(is_reputation_rpc_tool("shillbot_check_earnings"));
    }

    #[tokio::test]
    async fn p2_h3_jsonrpc_http_200_error_does_not_poison_agent_state_cache() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "error": { "code": -32005, "message": "Node is behind" }
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": { "context": { "slot": 1 }, "value": null }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let wallet = "Vote111111111111111111111111111111111111111";
        let first = crate::solana_reads::read_agent_state(&client, &server.uri(), wallet).await;
        assert!(
            first.is_err(),
            "P2-H3: JSON-RPC HTTP 200 error must return Err, not Ok(None)"
        );
        // Second call must NOT be poisoned by the error above (must hit mock #2).
        let second = crate::solana_reads::read_agent_state(&client, &server.uri(), wallet)
            .await
            .expect("second call after JSON-RPC error must succeed");
        assert!(second.is_none());
    }

    #[tokio::test]
    async fn p2_h4_poster_reputations_cache_and_evm_case_normalization() {
        let inbox = crate::inbox::Inbox::new_for_test();
        let mixed = "0xAbCdEf0123456789aBcDeF0123456789AbCdEf01";
        inbox.seed_test_reputation(
            mixed,
            reputation_indexer::AgentReputation {
                wallet: mixed.to_ascii_lowercase(),
                eigentrust_score: 0.42,
                rank: 2,
                rank_normalized: 0.9,
                is_anchor: false,
                settlements_received: 3,
                settlements_paid: 1,
                bug_bounties_received: 1,
                counterparty_count: 2,
                computed_at: chrono::Utc::now(),
                newest_edge_settled_at: Some(chrono::Utc::now()),
            },
        );
        let r1 = inbox
            .poster_reputations_for(vec![mixed.to_string(), mixed.to_ascii_lowercase()].into_iter())
            .await;
        assert_eq!(r1.len(), 1);
        assert_eq!(inbox.test_poster_rep_lookup_count(), 1);
        // Second call hits 60s cache -> still 1 lookup total!
        let r2 = inbox
            .poster_reputations_for(vec![mixed.to_string()].into_iter())
            .await;
        assert_eq!(r2.len(), 1);
        assert_eq!(inbox.test_poster_rep_lookup_count(), 1);
        // Bumping reputation cache epoch invalidates immediately (`P2-M4`).
        crate::inbox::bump_reputation_cache_epoch();
        let _ = inbox
            .poster_reputations_for(vec![mixed.to_string()].into_iter())
            .await;
        assert_eq!(inbox.test_poster_rep_lookup_count(), 2);
    }

    #[tokio::test]
    async fn p2_h5_h6_m1_m2_batch_read_guards_long_poll_call_id_surface_and_game_get_messages() {
        let (mcp_shillbot, _shared) = {
            let (mcp_swarm, shared) = test_mcp_with_state();
            let _ = mcp_swarm;
            (
                SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Shillbot),
                shared,
            )
        };
        let (mcp_swarm, _shared2) = test_mcp_with_state();
        let (mcp_game, _shared3) = {
            let (_, shared) = test_mcp_with_state();
            (
                SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Game),
                shared,
            )
        };
        let parts = http::Request::builder()
            .uri("/v1/code/batch-read")
            .body(())
            .unwrap()
            .into_parts()
            .0;

        // P2-H6: call.id > 64 bytes rejected cleanly.
        let (st, err) = execute_batch_read(
            &mcp_swarm,
            CodeBatchReadRequest {
                calls: vec![BatchReadCall {
                    id: Some("x".repeat(65)),
                    tool: "list_related_servers".into(),
                    args: None,
                }],
            },
            &parts,
        )
        .await
        .expect_err("oversized call.id must fail");
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err.error, "invalid_call_id");

        // P2-M1: Cross-surface tool (`game_get_leaderboard` on Shillbot surface) rejected.
        let (st, err) = execute_batch_read(
            &mcp_shillbot,
            CodeBatchReadRequest {
                calls: vec![BatchReadCall {
                    id: Some("cross".into()),
                    tool: "game_get_leaderboard".into(),
                    args: None,
                }],
            },
            &parts,
        )
        .await
        .expect_err("cross-surface tool must be blocked");
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err.error, "tool_not_on_surface");

        // P2-M2: Destructive `game_get_messages` rejected by batch_read as non-read-only.
        let (st, err) = execute_batch_read(
            &mcp_game,
            CodeBatchReadRequest {
                calls: vec![BatchReadCall {
                    id: Some("drain".into()),
                    tool: "game_get_messages".into(),
                    args: None,
                }],
            },
            &parts,
        )
        .await
        .expect_err("game_get_messages must be rejected by batch_read");
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(err.error, "mutation_not_allowed");

        // P2-H5: `mp_table_poll` with `wait_ms > 0` rejected by batch_read.
        let (st, err) = execute_batch_read(
            &mcp_game,
            CodeBatchReadRequest {
                calls: vec![BatchReadCall {
                    id: Some("lp".into()),
                    tool: "mp_table_poll".into(),
                    args: Some(serde_json::json!({ "table_id": "t1", "wait_ms": 15000 })),
                }],
            },
            &parts,
        )
        .await
        .expect_err("mp_table_poll wait_ms > 0 must be blocked in batch_read");
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err.error, "long_poll_not_allowed");
    }

    #[test]
    fn p2_h7_l1_rate_limit_unified_free_ceiling_wallet_verified_ip_and_base58_case() {
        let limiters = CodeModeRateLimiters::new();
        let ip = "198.51.100.77";
        // 10 Unproven + 10 SessionVerified from 1 IP consumes the unified 20/min free_ip ceiling.
        for _ in 0..10 {
            limiters
                .check_batch_read(SenderTier::Unproven, None, ip)
                .expect("unproven 1..=10");
        }
        assert!(limiters
            .check_batch_read(SenderTier::Unproven, None, ip)
            .is_err());
        for i in 0..10 {
            limiters
                .check_batch_read(SenderTier::SessionVerified, Some(&format!("w{i}")), ip)
                .expect("session 11..=20");
        }
        // 21st free call on same IP MUST fail (no 10 + 20 = 30 loophole!).
        assert!(limiters
            .check_batch_read(SenderTier::SessionVerified, Some("w_extra"), ip)
            .is_err());

        // WalletVerified enforces finite 120/min/IP ceiling across rotated verified wallets.
        let wv_ip = "198.51.100.78";
        for i in 0..120 {
            limiters
                .check_batch_read(SenderTier::WalletVerified, Some(&format!("wv_{i}")), wv_ip)
                .expect("wv 1..=120");
        }
        assert!(limiters
            .check_batch_read(SenderTier::WalletVerified, Some("wv_overflow"), wv_ip)
            .is_err());

        // Multi-header X-Forwarded-For parsing (`P2-H7`).
        let mut headers = HeaderMap::new();
        headers.append(
            "x-forwarded-for",
            axum::http::HeaderValue::from_static("1.2.3.4"),
        );
        headers.append(
            "x-forwarded-for",
            axum::http::HeaderValue::from_static("198.51.100.99, 35.191.0.1"),
        );
        assert_eq!(
            crate::rate_limit::extract_gcp_lb_client_ip(&headers).map(|ip| ip.to_string()),
            Some("198.51.100.99".to_string())
        );

        // P2-L1: Base58 case-sensitivity preserved in list_extensions dedup key.
        let k1 = rep_dedup_key(
            "list_extensions",
            &serde_json::json!({ "extender": "AbCd1111" }),
            None,
        );
        let k2 = rep_dedup_key(
            "list_extensions",
            &serde_json::json!({ "extender": "abcd1111" }),
            None,
        );
        assert_ne!(k1, k2, "P2-L1: base58 pubkeys must not be lowercased");
    }

    #[test]
    fn p2_m6_listing_eclipse_blocked_across_posters_and_lean_policies() {
        let mk = |id: &str, poster: &str, title: &str, policy: Option<u32>| {
            crate::listings::models::AgentJob {
                id: id.into(),
                source: "shillbot".into(),
                source_id: id.into(),
                source_url: "https://shillbot.org/tasks".into(),
                title: title.into(),
                description: "Prove the Lean 4 theorem cleanly".into(),
                category: "formal-verification".into(),
                tags: vec!["lean4".into()],
                reward_amount: "0.5".into(),
                reward_token: "SOL".into(),
                reward_chain: "solana".into(),
                reward_usd_estimate: Some(75.0),
                payment_model: "fixed".into(),
                escrow: true,
                posted_at: "2026-12-19T00:00:00Z".into(),
                deadline: None,
                status: "open".into(),
                indexed_at: "2026-12-19T00:00:00Z".into(),
                claim_via: None,
                mcp_url: None,
                poster_wallet: Some(poster.into()),
                poster_reputation: None,
                platform: Some(10),
                lean_policy: policy,
                open_competition: Some(true),
                similar_count: 1,
            }
        };
        let grouped = crate::server::group_similar_earning_opportunities(vec![
            mk(
                "attacker",
                "11111111111111111111111111111111",
                "Theorem A",
                Some(5),
            ),
            mk(
                "reputable",
                "Vote111111111111111111111111111111111111111",
                "Theorem A",
                Some(5),
            ),
            mk(
                "diff_policy",
                "Vote111111111111111111111111111111111111111",
                "Theorem A",
                Some(8),
            ),
            mk(
                "diff_title",
                "Vote111111111111111111111111111111111111111",
                "Theorem B",
                Some(5),
            ),
        ]);
        assert_eq!(
            grouped.len(),
            4,
            "P2-M6: distinct posters, Lean policies, and Lean theorem titles must never eclipse each other"
        );
    }

    #[tokio::test]
    async fn p2_h1_l2_code_rest_ingress_guards_and_cross_surface_dts_resource() {
        // P2-L2: Shillbot & Game `/mcp/code` advertise resources capability and serve types.d.ts.
        let (_, shared) = test_mcp_with_state();
        for surface in [Surface::Swarm, Surface::Shillbot, Surface::Game] {
            let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), surface);
            let info = rmcp::ServerHandler::get_info(&mcp);
            assert!(
                info.capabilities.resources.is_some(),
                "P2-L2: {surface:?} /mcp/code must advertise resources capability"
            );
        }

        // P2-H1 & P2-L2: Full middleware stack on `/v1/code/*` over real loopback HTTP:
        let secret = shared.jwt_secret.clone();
        let router = axum::Router::new()
            .route(
                "/v1/code/search",
                axum::routing::post(code_search_http).with_state(CodeHttpState {
                    shared: Arc::clone(&shared),
                }),
            )
            .layer(axum::middleware::from_fn_with_state(
                Arc::new(crate::McpSessionMiddlewareState::new_for_test(secret)),
                crate::ensure_mcp_session_id,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let url = format!("http://{addr}/v1/code/search");
        let http = reqwest::Client::new();

        // 1. OPTIONS preflight returns 204 with allowlisted CORS.
        let preflight = http
            .request(reqwest::Method::OPTIONS, &url)
            .header("origin", "https://swarm.tips")
            .send()
            .await
            .unwrap();
        assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            preflight
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("https://swarm.tips")
        );

        // 2. Untrusted Origin -> 403 forbidden_origin.
        let bad_origin = http
            .post(&url)
            .header("origin", "https://evil.example")
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

        // 3. text/plain POST -> 415 unsupported_media_type.
        let bad_ct = http
            .post(&url)
            .header("content-type", "text/plain")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_ct.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        // 4. Invalid Bearer -> fail-fast 401 (never silently downgraded to 200 Unproven!).
        let bad_bearer = http
            .post(&url)
            .header("content-type", "application/json")
            .header("authorization", "Bearer invalid.jwt.token")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_bearer.status(), StatusCode::UNAUTHORIZED);

        // 5. Forged unsigned Mcp-Session-Id -> 404 invalid_mcp_session.
        let bad_session = http
            .post(&url)
            .header("content-type", "application/json")
            .header("mcp-session-id", "fake-unsigned-session-123")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_session.status(), StatusCode::NOT_FOUND);

        // 6. Valid stateless JSON POST succeeds with CORS and does NOT mint a throwaway Mcp-Session-Id.
        let ok_resp = http
            .post(&url)
            .header("origin", "https://swarm.tips")
            .header("content-type", "application/json")
            .body(r#"{"query":"earn"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        assert!(ok_resp.headers().get("mcp-session-id").is_none());
        assert_eq!(
            ok_resp
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("https://swarm.tips")
        );

        server_task.abort();
    }
}
