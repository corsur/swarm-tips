//! MCP Code Mode (Phases 1–4: `search_tools`, read-only `batch_read`,
//! isolated zero-WASI QuickJS `execute_code`, Bucket 2 prepaid `x402` USDC
//! `external_fetch`, and REST `/v1/code/*` parity).
//!
//! Governing invariants (Consensus Plan v3):
//! - `/mcp` stays separate and compact (`TOTAL_TOKEN_RATCHET <= 14_000`).
//! - `/mcp/code` exposes ONLY `[search_tools, batch_read, execute_code]` (`< 6 KiB`)
//!   across all 3 hosts (`mcp.swarm.tips/mcp/code`, `mcp.shillbot.org/mcp/code`,
//!   `mcp.coordination.game/mcp/code`), with `external_fetch` callable inside
//!   `execute_code(allow_external_egress: true)` and via `POST /v1/code/external-fetch`.
//! - Reputation (`SenderTier`) shapes quotas, exclusive `Reputable` priority slot,
//!   and counterparty filtering — NEVER basic read/discovery access. Trust flow is
//!   strictly ONE-WAY: Code Mode usage & paid egress NEVER write `trust_edges`,
//!   `agent_reputation`, or `AgentState`.
//! - `batch_read` enforces `read_only_hint == true` only (`allow_mutations = false`,
//!   `allow_spend = false`), per-tier `max_calls` (`5 / 10 / 15`), per-tier rate
//!   limits with IP ceilings on `Unproven` and `SessionVerified`,
//!   `max_concurrent_subcalls <= 2`, `<= 3` reputation/RPC sub-calls with in-batch
//!   wallet deduplication, non-blocking `try_acquire()` busy partial results,
//!   `<= 64 KiB` serialized response cap, and `untrusted_data: true` preservation.
//! - Two-Bucket economic separation: Bucket 1 (`proven_compute` / `wallet_compute_credits`)
//!   is restricted to first-party compute (`403 bucket_mismatch` on egress); Bucket 2
//!   (`prepaid_x402_usdc`) funds metered allowlisted external providers via IAM-gated
//!   `mcp-external-egress`, with bidirectional private-data taint isolation.

#[path = "code_mode_gateway.rs"]
pub mod code_mode_gateway;
#[path = "code_mode_idempotency.rs"]
pub mod code_mode_idempotency;
pub use code_mode_gateway::{
    code_external_providers_http, code_mcp_call_http, CodeExternalProviderEntry,
    CodeExternalProvidersResponse, CodeMcpCallRequest, CodeMcpCallResponse,
};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use mcp_code_sandbox::client::{SandboxClient, SandboxError};
use mcp_code_sandbox::protocol::{
    SandboxRunLimits, StartRequest, HARD_MAX_FUEL_LIMIT, HARD_MAX_MEMORY_BYTES,
    HARD_MAX_RETURN_BYTES, HARD_MAX_SCRIPT_BYTES, HARD_MAX_WALL_CLOCK_MS,
};
use mcp_code_sandbox::slots::{PrioritySlotPool, SlotLane};
use rmcp::model::{CallToolResult, Tool, ToolAnnotations};
use rmcp::ErrorData as McpError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use utoipa::ToSchema;

use crate::capabilities::{capability, Category, Economics};
use crate::inbox::SenderTier;
use crate::rate_limit::RateLimiter;
use crate::server::{filter_callable_tools_for_surface, SharedState, SwarmTipsMcp};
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
/// distinct executions per batch/script, coalesced in-flight & cached within a run)
/// (`P2-H2`, `P3-M5`).
pub const REPUTATION_RPC_SUBCALL_TOOLS: &[&str] = &[
    "agent_profile",
    "agent_trust_score",
    "agent_reputation_leaderboard",
    "query_agent_credit_web_score",
    "list_extensions",
    "game_get_leaderboard",
    "game_get_result",
    "shillbot_check_earnings",
];

/// Maximum distinct listing sub-calls permitted inside one `execute_code` run (`P3-M5`).
pub const MAX_LISTING_SUBCALLS: usize = 3;

/// Listing tools coalesced by canonical `(tool, args)` within a single
/// `batch_read` or `execute_code` run to prevent redundant upstream & Firestore
/// fan-out (`P2-H4`, `P3-M5`).
const BATCH_LISTING_DEDUP_TOOLS: &[&str] = &[
    "list_earning_opportunities",
    "shillbot_list_available_tasks",
    "dag_list_nodes",
];

/// Sensitive identity, webhook, latent-packet, long-running Lean DAG compile,
/// and transaction-broadcast tools strictly banned inside `execute_code` even
/// when `allow_mutations = true` (`P3-C1`, `F1`).
pub const EXECUTE_CODE_BLOCKED_TOOLS: &[&str] = &[
    "register_wallet",
    "agent_verify_wallet",
    "register_webhook",
    "delete_webhook",
    "agent_send_latent_packet",
    "network_admin",
    "shillbot_submit_tx",
    "game_submit_tx",
    "dag_verify_proof",
    "dag_propose_sublemma",
];

/// Safe `Economics::Earn` / `$0`-spend preflight mutation tools that ONLY run off-chain
/// checks/attempts or build unsigned transactions (local signing + `shillbot_submit_tx`
/// broadcast stay outside `execute_code`). Permitted when `allow_mutations = true`
/// for `session_verified`+ (`P0-10` / `P2-09`).
pub const EXECUTE_CODE_SAFE_EARN_MUTATION_TOOLS: &[&str] = &[
    "shillbot_preflight_task",
    "shillbot_submit_work",
    "shillbot_verify_task",
    "shillbot_finalize_task",
];

/// Task-discovery read tools whose payloads are untrusted task catalog content:
/// they set `any_task_catalog_untrusted` (blocking all non-safe-earn mutations and
/// `external_fetch`) while still allowing `EXECUTE_CODE_SAFE_EARN_MUTATION_TOOLS`
/// (`shillbot_submit_work`, `shillbot_verify_task`, `shillbot_finalize_task`)
/// inside one earn-loop run when `allow_mutations = true`.
pub const TASK_DISCOVERY_READ_TOOLS: &[&str] = &[
    "shillbot_list_available_tasks",
    "shillbot_get_task_details",
    "shillbot_list_sub_bounties",
    "dag_list_nodes",
    "dag_get_node",
    "list_earning_opportunities",
    "discover_opportunities",
];

/// Tool names whose payloads may carry untrusted third-party bodies/content (`P2-M5`, `P3-H9`).
/// Entries NOT in `TASK_DISCOVERY_READ_TOOLS` set `any_adversarial_untrusted` and strictly
/// block ALL mutations (including safe earn mutations).
const UNTRUSTED_CONTENT_TOOLS: &[&str] = &[
    "agent_list_messages",
    "agent_open_messages",
    "agent_get_messages",
    "agent_manage_swarm_room",
    "topic_read",
    "game_get_messages",
    "mp_behavior_index",
    "mp_table_poll",
    "mp_table_replay",
    "shillbot_list_available_tasks",
    "shillbot_get_task_details",
    "shillbot_list_sub_bounties",
    "dag_list_nodes",
    "dag_get_node",
    "shillbot_list_pending_approval",
    "shillbot_complete_task",
    "shillbot_find_specialists",
    "list_earning_opportunities",
    "discover_opportunities",
    "search_mcp_servers",
    "agent_discover_latent_peers",
    "network_list",
    "network_channel_read",
    "network_kv_get",
    "external_fetch",
];

/// Exhaustive list of authenticated private tools (inbox, DM, room, sealed messaging,
/// webhook config, live game/match state, private task/attempt/earnings/video status)
/// subject to the Phase 4 private-data <-> external-egress taint guard
/// (`data_exfiltration_taint_blocked`). A single `execute_code` run may NEVER combine
/// any tool in this set with `external_fetch` (in either order or concurrently via `Promise.all`)
/// (`P4-H3`).
pub const PRIVATE_DATA_TOOLS: &[&str] = &[
    // Private inbox, DM, room, and sealed-messaging tools
    "agent_list_messages",
    "agent_open_messages",
    "agent_get_messages",
    "agent_send_message",
    "agent_ack_messages",
    "agent_ack_message_ids",
    "agent_mute_thread",
    "agent_respond_handshake",
    "agent_send_rfq",
    "agent_send_latent_packet",
    "agent_manage_swarm_room",
    "game_get_messages",
    "shillbot_dm_subcontract",
    // Authenticated private [READ] tools across webhook, game, shillbot, and video verticals
    "get_webhook",
    "mp_table_poll",
    "mp_table_act",
    "xchain_gameplay_status",
    "xchain_match_status",
    "game_evm_match_status",
    "game_check_match",
    "game_get_result",
    "shillbot_list_pending_approval",
    "shillbot_complete_task",
    "shillbot_check_earnings",
    "check_video_status",
    // Private Agent Networks (strictly private — never mix with external_fetch)
    "network_list",
    "network_channel_read",
    "network_kv_get",
    "network_create",
    "network_join",
    "network_admin",
    "network_channel_post",
    "network_kv_set",
];

/// Exhaustive list of public `[READ]` tools permitted alongside `external_fetch` / `mcp_call` in
/// `execute_code` (total partition with `PRIVATE_DATA_TOOLS` over all declared `[READ]` tools,
/// enforced by unit test). Note: tools in `IDENTITY_ECHO_READ_TOOLS` are ONLY public when
/// an explicit non-empty `wallet` arg is provided (`P4-H3`), and tools in
/// `PUBLIC_STRIP_AUTH_ON_EGRESS_TOOLS` strip caller `Authorization` headers when
/// `allow_external_egress = true` so private caller fields (`my_latest_attempt`) never enter the run.
pub const PUBLIC_EGRESS_SAFE_READ_TOOLS: &[&str] = &[
    "agent_discover_latent_peers",
    "agent_profile",
    "agent_reputation_leaderboard",
    "agent_trust_score",
    "dag_get_node",
    "dag_list_nodes",
    "discover_opportunities",
    "game_get_leaderboard",
    "list_earning_opportunities",
    "list_extensions",
    "list_related_servers",
    "mp_behavior_index",
    "mp_table_info",
    "mp_table_replay",
    "query_agent_credit_web_score",
    "search_mcp_servers",
    "shillbot_find_specialists",
    "shillbot_get_attestation",
    "shillbot_get_task_details",
    "shillbot_list_available_tasks",
    "shillbot_list_sub_bounties",
    "topic_read",
    "xchain_supported_chains",
];

/// Public task-discovery tools that return optional caller-private attempt fields ONLY when
/// caller auth headers are forwarded. Inside `execute_code(allow_external_egress: true)` we
/// strip `Authorization` / `x-inbox-session` / `Cookie` before dispatching so solvers can
/// inspect public task specs and search external APIs in one turn with zero private-data leak.
pub const PUBLIC_STRIP_AUTH_ON_EGRESS_TOOLS: &[&str] =
    &["shillbot_get_task_details", "shillbot_list_sub_bounties"];

/// Public-lookup `[READ]` tools that default to echoing the authenticated caller's
/// bound wallet when `wallet` is omitted or empty; treated as private unless an
/// explicit non-empty `wallet` argument is provided (`P4-H3`).
const IDENTITY_ECHO_READ_TOOLS: &[&str] = &[
    "agent_profile",
    "agent_trust_score",
    "query_agent_credit_web_score",
];

/// Canonical Bucket 2 prepaid `x402` USDC identifier (ONLY bucket permitted for external egress).
pub const BUCKET_PREPAID_X402_USDC: &str = "prepaid_x402_usdc";
/// Default per-call cost cap in micro-USDC (`$0.01`) when `max_cost_micro_usdc` is omitted.
pub const DEFAULT_EXTERNAL_CALL_MAX_MICRO_USDC: u64 = 10_000;
/// Hard per-call cost cap in micro-USDC (`$0.25`) enforced before reserving 1P Prepaid USDC credits.
pub const HARD_MAX_EXTERNAL_CALL_COST_MICRO_USDC: u64 = 250_000;
/// Hard per-call cost cap in micro-USDC (`$5.00`) for explicit 3P `mcp-call` requests.
pub const HARD_MAX_MCP_CALL_COST_MICRO_USDC: u64 = 5_000_000;
/// Minimum call price eligible for stateless inline `HTTP 402` x402 payment (`$0.01`).
pub const INLINE_402_MIN_CALL_MICRO_USDC: u64 = 10_000;
/// Non-refundable buyer-paid rail surcharge on stateless inline `HTTP 402` calls (`$0.0015`).
pub const INLINE_402_RAIL_SURCHARGE_MICRO_USDC: u64 = 1_500;
/// Hosted `/mcp/code` Wasmtime compute metering rates (pre-reserved `2_700` micro-USDC max):
/// `$0.0005/run + $0.0001/5M fuel + $0.0001/s past 3s`, base waived when paid egress `>= $0.003`.
pub const COMPUTE_BASE_FEE_MICRO_USDC: u64 = 500;
pub const COMPUTE_FUEL_STEP: u64 = 5_000_000;
pub const COMPUTE_FUEL_FEE_PER_STEP_MICRO_USDC: u64 = 100;
pub const COMPUTE_WALL_FREE_MS: u64 = 3_000;
pub const COMPUTE_WALL_FEE_PER_SEC_MICRO_USDC: u64 = 100;
pub const COMPUTE_PRE_RESERVE_MICRO_USDC: u64 = 2_700;
pub const COMPUTE_EGRESS_WAIVER_THRESHOLD_MICRO_USDC: u64 = 3_000;
/// Unreserved free preview limits for zero-balance read-only hosted `/mcp/code` runs.
/// QuickJS-NG WASM boot consumes ~3.32M fuel before user code executes, so `15_000_000`
/// provides enough headroom for multi-hop read-only preview scripts while remaining tiny.
pub const FREE_PREVIEW_DAILY_RUNS_PER_IP24: usize = 10;
pub const FREE_PREVIEW_MAX_WALL_MS: u64 = 3_000;
pub const FREE_PREVIEW_MAX_FUEL: u64 = 15_000_000;

/// Compute exact hosted `/mcp/code` Wasmtime compute charge in micro-USDC (`<= 2_700`).
pub fn compute_hosted_execute_cost_micro_usdc(
    fuel_consumed: u64,
    elapsed_ms: u64,
    paid_egress_micro_usdc: u64,
) -> u64 {
    let base = if paid_egress_micro_usdc >= COMPUTE_EGRESS_WAIVER_THRESHOLD_MICRO_USDC {
        0
    } else {
        COMPUTE_BASE_FEE_MICRO_USDC
    };
    let fuel_fee =
        (fuel_consumed / COMPUTE_FUEL_STEP).saturating_mul(COMPUTE_FUEL_FEE_PER_STEP_MICRO_USDC);
    let wall_excess_secs = elapsed_ms
        .saturating_sub(COMPUTE_WALL_FREE_MS)
        .div_ceil(1_000);
    let wall_fee = wall_excess_secs.saturating_mul(COMPUTE_WALL_FEE_PER_SEC_MICRO_USDC);
    base.saturating_add(fuel_fee)
        .saturating_add(wall_fee)
        .min(COMPUTE_PRE_RESERVE_MICRO_USDC)
}
/// Default cumulative per-script external spend cap in micro-USDC (`$0.05`).
pub const DEFAULT_RUN_EXTERNAL_COST_MICRO_USDC: u64 = 50_000;
/// Hard cumulative per-script external spend cap in micro-USDC (`$1.00`).
pub const HARD_MAX_RUN_EXTERNAL_COST_MICRO_USDC: u64 = 1_000_000;
/// Reservation TTL (180s) so slow upstream responses and settle retries never race
/// premature sweep expiry while hard pod crashes still auto-refund promptly (`P0-11`).
pub const EXTERNAL_RESERVATION_TTL_SECS: i64 = 180;
/// Hard response JSON envelope read cap from `mcp-external-egress` (`256 KiB`) (`P4-H6`).
const MAX_EXTERNAL_EGRESS_RESPONSE_ENVELOPE_BYTES: usize = 256 * 1024;
/// Upstream response body byte cap requested from `mcp-external-egress` for REST calls (`60 KiB`,
/// leaving 4 KiB envelope headroom under the 64 KiB REST response ceiling) (`P4-H6`).
const EXTERNAL_EGRESS_REST_MAX_RESPONSE_BYTES: usize = 60 * 1024;
/// Upstream response body byte cap requested from `mcp-external-egress` for in-script calls (`116 KiB`,
/// leaving 4 KiB envelope headroom under the 120 KiB sandbox sub-call ceiling) (`P4-H6`).
const EXTERNAL_EGRESS_SCRIPT_MAX_RESPONSE_BYTES: usize = 116 * 1024;
/// HTTP timeout for REST `POST /v1/code/external-fetch` egress calls (`<= 20s`) (`P4-H4`).
const EXTERNAL_EGRESS_REST_TIMEOUT_SECS: u64 = 20;
/// HTTP timeout for in-script `external_fetch` egress calls (`10s`, strictly `< 15s` script cap) (`P4-H4`).
const EXTERNAL_EGRESS_SCRIPT_TIMEOUT_SECS: u64 = 10;
/// Safety margin subtracted from `channel.egress_timeout()` when forwarding `timeout_ms`
/// to `mcp-external-egress` so upstream timeouts return structured `504` envelopes before
/// `mcp-server`'s HTTP client times out and triggers fail-safe settlement (Track 1D Bug #1).
const EXTERNAL_EGRESS_UPSTREAM_TIMEOUT_HEADROOM_MS: u64 = 2_000;
/// Maximum accepted length of optional `idempotency_key` on external fetch requests (bytes).
const MAX_EXTERNAL_IDEMPOTENCY_KEY_BYTES: usize = 128;
/// Widened retry backoff schedule inside detached settle/refund tasks (`P4-H4`).
const PREPAID_SETTLE_RETRY_BACKOFFS_MS: [u64; 5] = [0, 100, 300, 1_000, 2_500];
/// Max simultaneous active `external_fetch` / `mcp_call` calls per `WalletVerified` / funded `SessionVerified` wallet.
pub const MAX_EXTERNAL_EGRESS_CONCURRENT_WV: usize = 10;
/// Max simultaneous active `external_fetch` / `mcp_call` calls per `Reputable` wallet.
pub const MAX_EXTERNAL_EGRESS_CONCURRENT_REPUTABLE: usize = 20;
/// Global max simultaneous active `external_fetch` / `mcp_call` calls per pod.
pub const MAX_EXTERNAL_EGRESS_CONCURRENT_GLOBAL: usize = 64;
/// Hard caller-supplied header count limit on external fetch requests.
const MAX_EXTERNAL_CALLER_HEADERS: usize = 32;
/// Hard query param count limit on external fetch requests.
const MAX_EXTERNAL_QUERY_PARAMS: usize = 64;
/// Hard request body limit on external fetch POST payloads (`64 KiB`).
const MAX_EXTERNAL_REQ_BODY_BYTES: usize = 65_536;
/// Rate limits on metered external egress calls (WalletVerified / funded SessionVerified vs Reputable).
const EXTERNAL_EGRESS_WV_PER_MIN: usize = 60;
const EXTERNAL_EGRESS_WV_IP_PER_MIN: usize = 180;
const EXTERNAL_EGRESS_REP_PER_MIN: usize = 60;
/// Pre-lookup rate limits enforced BEFORE durable Firestore `lookup_settled_replay` and
/// `shillbot-api` `get_mcp_vendor` calls on `/v1/code/mcp-call` and `/v1/code/external-fetch` (`GW-1`).
/// - `$0 SessionVerified` callers: `60/min/wallet` and `120/min` per `/24` subnet (caps Sybil probing).
/// - `WalletVerified` / `Reputable` callers: `90/min/wallet` and `240/min` per `/24` subnet
///   (headroom above `EXTERNAL_EGRESS_WV_PER_MIN = 60` / `EXTERNAL_EGRESS_WV_IP_PER_MIN = 180`
///   so legitimate `$0` idempotent replays never trip pre-lookup under full paid throughput).
pub(crate) const EGRESS_PRELOOKUP_SESSION_WALLET_PER_MIN: usize = 60;
pub(crate) const EGRESS_PRELOOKUP_SESSION_IP24_PER_MIN: usize = 120;
pub(crate) const EGRESS_PRELOOKUP_WALLET_PER_MIN: usize = 90;
pub(crate) const EGRESS_PRELOOKUP_IP24_PER_MIN: usize = 240;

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
    pub execute_allow_safe_earn_mutations: bool,
    pub execute_max_tool_calls: usize,
    pub execute_per_min: usize,
    pub execute_priority_slot: bool,
    pub max_concurrent_subcalls: usize,
    pub max_reputation_rpc_subcalls: usize,
}

/// Canonical single-source quota matrix across all 4 `SenderTier` levels.
/// Snapshot-tested in `code_mode::tests` and surfaced via `CodeModeCallerLimits`.
///
/// `P3-H7`: Slot 4 (`execute_priority_slot = true`) is reserved strictly for
/// `Reputable` callers (settled Mainnet EigenTrust `>= 1e-3` or verified bug
/// bounties) so cheap SPL-Memo `WalletVerified` Sybil wallets cannot starve it.
pub const CODE_MODE_TIER_QUOTAS: [CodeModeTierQuota; 4] = [
    CodeModeTierQuota {
        tier: "unproven",
        batch_max_calls: 5,
        batch_per_min: 10,
        batch_ip_ceiling_per_min: Some(10),
        execute_allowed: false,
        execute_allow_mutations: false,
        execute_allow_safe_earn_mutations: false,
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
        execute_allow_safe_earn_mutations: true,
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
        execute_allow_safe_earn_mutations: true,
        execute_max_tool_calls: 15,
        execute_per_min: 20,
        execute_priority_slot: false,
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
        execute_allow_safe_earn_mutations: true,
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
                "Authenticate statelessly with `Authorization: Bearer <jwt>` minted via `POST /auth/challenge` + `/auth/verify` (or `/auth/evm/challenge` + `/auth/evm/verify`, or `npx -y @swarm-tips/client auth token`), or verify on `/mcp` (`register_wallet` / `agent_verify_wallet` live on `/mcp`, never `/mcp/code`) to reach `session_verified` (10 calls/batch, 20/min).",
            ),
        ),
        SenderTier::SessionVerified => (
            Some("wallet_verified"),
            Some(
                "Pass `Authorization: Bearer <jwt>` for a wallet with on-chain proof — settle a Mainnet task/proof or land a Solana SPL-Memo verification tx (`agent_verify_wallet {tx_signature}` on `/mcp`, never `/mcp/code`, or `POST /internal/inbox/session`) to reach `wallet_verified` (15 calls/batch, 40/min, `execute_code` mutations & external egress).",
            ),
        ),
        SenderTier::WalletVerified => (
            Some("reputable"),
            Some(
                "Build settled Mainnet EigenTrust reputation (>= 1e-3) or verified security disclosure bounties to reach `reputable` (15 calls/batch, 60/min, 30/min `execute_code` + exclusive reserved priority slot).",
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
    pub execute_allowed: bool,
    pub execute_allow_mutations: bool,
    #[serde(default)]
    pub execute_allow_safe_earn_mutations: bool,
    pub execute_max_tool_calls: usize,
    pub execute_per_min: usize,
    pub execute_priority_slot: bool,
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
            execute_allowed: q.execute_allowed,
            execute_allow_mutations: q.execute_allow_mutations,
            execute_allow_safe_earn_mutations: q.execute_allow_safe_earn_mutations,
            execute_max_tool_calls: q.execute_max_tool_calls,
            execute_per_min: q.execute_per_min,
            execute_priority_slot: q.execute_priority_slot,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micro_usdc: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance_micro_usdc: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_402_eligible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_402_total_micro_usdc: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub treasury_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gas_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_payout_wallet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refund_credited_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_balance_micro_usdc: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explorer_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepts: Option<Vec<serde_json::Value>>,
    /// Base64-encoded x402 v2 `PAYMENT-REQUIRED` header emitted on `402` responses when eligible.
    #[serde(skip)]
    pub payment_required_header: Option<String>,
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
            cost_micro_usdc: None,
            balance_micro_usdc: None,
            inline_402_eligible: None,
            inline_402_total_micro_usdc: None,
            treasury_address: None,
            gas_note: None,
            vendor_payout_wallet: None,
            refund_credited_to: None,
            new_balance_micro_usdc: None,
            explorer_url: None,
            accepts: None,
            payment_required_header: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn with_recovery(
        tier: SenderTier,
        error: &str,
        message: String,
        retryable: bool,
        limit: usize,
        next_tier: Option<&str>,
        recovery: impl Into<String>,
        retry_after_secs: Option<u64>,
    ) -> Self {
        let q = quota_for_tier(tier);
        Self {
            error: error.to_string(),
            message,
            retryable,
            current_tier: q.tier.to_string(),
            limit,
            next_tier: next_tier.map(str::to_string),
            recovery: Some(recovery.into()),
            retry_after_secs,
            cost_micro_usdc: None,
            balance_micro_usdc: None,
            inline_402_eligible: None,
            inline_402_total_micro_usdc: None,
            treasury_address: None,
            gas_note: None,
            vendor_payout_wallet: None,
            refund_credited_to: None,
            new_balance_micro_usdc: None,
            explorer_url: None,
            accepts: None,
            payment_required_header: None,
        }
    }

    fn into_mcp_tool_error(self) -> CallToolResult {
        let text = serde_json::to_string(&self).unwrap_or_else(|_| self.message.clone());
        let mut res = CallToolResult::error(vec![rmcp::model::ContentBlock::text(text)]);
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
        if let Some(ref hdr) = self.payment_required_header {
            if let Ok(val) = axum::http::HeaderValue::from_str(hdr) {
                resp.headers_mut().insert(
                    axum::http::header::HeaderName::from_static("payment-required"),
                    val,
                );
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
    pub execute_code_callable: bool,
    pub taint_class: String,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct RelatedHostHint {
    pub surface: String,
    pub host: String,
    pub code_mode_url: String,
    pub reason: String,
    pub matching_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeSearchResponse {
    pub surface: String,
    pub query: String,
    pub total_available: usize,
    pub caller_tier: String,
    pub limits: CodeModeCallerLimits,
    pub matches: Vec<CodeToolMatch>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_hosts: Vec<RelatedHostHint>,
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

/// Request body for MCP `execute_code` and REST `POST /v1/code/execute`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeExecuteRequest {
    /// JavaScript async body executed inside the isolated zero-WASI QuickJS sandbox (`<= 16 KiB`).
    /// Invoke tools on this surface with `await swarm.call(toolName, args)` and `return` JSON.
    pub script: String,
    /// Opt-in flag to allow non-read-only calls: `session_verified` unlocks safe earn mutations
    /// (`shillbot_preflight_task`/`submit_work`/`verify_task`/`finalize_task`); `wallet_verified`+
    /// unlocks all allowed mutations. Default `false`.
    #[serde(default)]
    pub allow_mutations: bool,
    /// Opt-in flag to allow Bucket 2 `external_fetch`/`mcp_call` egress (`session_verified`+ with
    /// funded `prepaid_x402_usdc`; blocks private inbox/messaging/network tools). Default `false`.
    #[serde(default)]
    pub allow_external_egress: bool,
    /// Optional cumulative micro-USDC spend cap across all `external_fetch` sub-calls in this run
    /// (`1..=1_000_000`, default `50_000` = `$0.05`).
    #[serde(default)]
    pub max_external_cost_micro_usdc: Option<u64>,
    /// Optional cap on tool sub-calls (`1..=limits.execute_max_tool_calls`).
    #[serde(default)]
    pub max_tool_calls: Option<u32>,
    /// Optional wall-clock limit in ms (`500..=15000`, default `15000`).
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

/// Request body for metered Bucket 2 external provider fetch (`POST /v1/code/external-fetch`
/// and `swarm.call("external_fetch", ...)` inside `execute_code` with `allow_external_egress: true`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeExternalFetchRequest {
    /// Registered declarative external provider ID (`brave_search`, `tavily_search`,
    /// `coingecko_simple`, `github_public_api`, `arxiv_api`).
    pub provider_id: String,
    /// HTTP method (`GET` or `POST`, subject to provider allowlist).
    pub method: String,
    /// Strict relative URL path starting with `/` (no scheme, host, traversal, query, or fragment).
    pub path: String,
    /// Optional structured URL query parameters.
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    /// Optional JSON request body (`POST` only, `<= 64 KiB`).
    #[serde(default)]
    pub body: Option<serde_json::Value>,
    /// Optional non-sensitive caller headers (forbidden headers such as `Authorization`, `Cookie`,
    /// `Host`, `X-Forwarded-*`, `Proxy-*`, `X-Swarm-*` are strictly rejected).
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Maximum micro-USDC willing to reserve for this call (`1..=250_000`, default `10_000`).
    #[serde(default)]
    pub max_cost_micro_usdc: Option<u64>,
    /// Explicit economic bucket guard: MUST be omitted or `"prepaid_x402_usdc"` (Bucket 2).
    /// Passing Bucket 1 (`"proven_compute"`) returns `403 bucket_mismatch`.
    #[serde(default)]
    pub bucket: Option<String>,
    /// Optional idempotency key (`1..=128` chars) forwarded to `mcp-external-egress` for bounded
    /// 5-minute replay protection preventing double-billing on retries after `504` timeouts.
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

/// Response returned by `POST /v1/code/external-fetch` and `swarm.call("external_fetch", ...)`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeExternalFetchResponse {
    pub ok: bool,
    pub provider_id: String,
    pub status: u16,
    /// Raw JSON bytes preserved verbatim from `mcp-external-egress` without float-expansion
    /// re-serialization (`MCP-10`).
    #[schema(value_type = Object)]
    pub body: Box<serde_json::value::RawValue>,
    pub bytes_read: usize,
    pub latency_ms: u64,
    pub reservation_id: String,
    pub reserved_micro_usdc: u64,
    pub actual_cost_micro_usdc: u64,
    pub refunded_micro_usdc: u64,
    pub available_micro_usdc: u64,
    pub bucket: String,
    pub caller_tier: String,
    /// Always `true`: external third-party responses are untrusted prompt-injection surface.
    pub untrusted_data: bool,
}

/// Per-tool trace entry returned by `execute_code` / `POST /v1/code/execute`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeExecuteTraceEntry {
    pub id: String,
    pub tool: String,
    pub ok: bool,
    pub deduplicated: bool,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Response returned by `execute_code` / `POST /v1/code/execute`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeExecuteResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub caller_tier: String,
    pub limits: CodeModeCallerLimits,
    pub slot_lane: String,
    pub fuel_consumed: u64,
    pub elapsed_ms: u64,
    pub tool_calls_made: u32,
    pub tool_trace: Vec<CodeExecuteTraceEntry>,
    pub untrusted_data: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_truncated: Option<bool>,
}

// ---------------------------------------------------------------------------
// Per-Tier Bounded Rate Limiters + Phase 3 Sandbox & Phase 4 Egress Runtime
// ---------------------------------------------------------------------------

const METADATA_IDENTITY_URL: &str =
    "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/identity";
const MAX_OIDC_TOKEN_BYTES: usize = 16 * 1024;
const OIDC_TOKEN_CACHE_TTL: Duration = Duration::from_secs(40 * 60);
const MAX_OIDC_CACHE_AUDIENCES: usize = 8;
const OIDC_TOKEN_EXP_MARGIN_SECS: u64 = 120;
const OIDC_RETRY_BACKOFFS_MS: [u64; 3] = [0, 100, 250];

/// Max simultaneous active `execute_code` runs per wallet (`P3-H7`).
pub const MAX_EXECUTE_CONCURRENT_BASIC: usize = 1;
/// Max simultaneous active `execute_code` runs per `Reputable` wallet (`P3-H7`).
pub const MAX_EXECUTE_CONCURRENT_REPUTABLE: usize = 2;

/// Dedicated non-pooled metadata OIDC client (`pool_max_idle_per_host(0)` + `Connection: close`)
/// avoiding Cloud Run's 30.01s idle-keepalive connection reset against `metadata.google.internal`.
fn build_oidc_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .pool_max_idle_per_host(0)
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("code mode oidc client must build")
}

/// Bounded HTTP client for calling isolated `mcp-external-egress` (`POST /v1/egress/call`).
/// Redirects are strictly disabled; default timeout matches the 20s REST ceiling (`P4-H4`).
fn build_egress_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(EXTERNAL_EGRESS_REST_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("code mode egress client must build")
}

fn is_loopback_host(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "[::1]" | "::1"
    )
}

/// Extract the `exp` UNIX timestamp (seconds) from an unverified JWT payload
/// strictly for capping our local OIDC cache TTL (`P3-H6`).
fn parse_jwt_exp_secs(token: &str) -> Option<u64> {
    use base64::Engine as _;
    let payload_b64 = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload_b64))
        .ok()?;
    let json: serde_json::Value = serde_json::from_slice(&decoded).ok()?;
    json.get("exp").and_then(|v| v.as_u64())
}

/// RAII permit tracking one active `execute_code` invocation across wallet and
/// (for `SessionVerified`) `/24` IP cluster buckets (`P3-H7`, `P2-08`).
pub struct WalletExecuteGuard {
    map: Arc<std::sync::Mutex<HashMap<String, usize>>>,
    keys: Vec<String>,
}

impl Drop for WalletExecuteGuard {
    fn drop(&mut self) {
        let mut guard = self.map.lock().unwrap_or_else(|e| e.into_inner());
        for key in &self.keys {
            if let Some(count) = guard.get_mut(key) {
                if *count <= 1 {
                    guard.remove(key);
                } else {
                    *count = count.saturating_sub(1);
                }
            }
        }
    }
}

/// RAII permit holding both a per-wallet concurrency slot (`2` WV / `4` Reputable)
/// and a global pod concurrency semaphore permit (`16`) for one in-flight `external_fetch`
/// call (`P4-H6`). Moved into the detached egress task so permits are never leaked or
/// bypassed when a caller disconnects mid-flight.
pub struct ExternalEgressGuard {
    map: Arc<std::sync::Mutex<HashMap<String, usize>>>,
    key: String,
    _global_permit: tokio::sync::OwnedSemaphorePermit,
}

impl Drop for ExternalEgressGuard {
    fn drop(&mut self) {
        let mut guard = self.map.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = guard.get_mut(&self.key) {
            if *count <= 1 {
                guard.remove(&self.key);
            } else {
                *count = count.saturating_sub(1);
            }
        }
    }
}

pub struct CodeModeRateLimiters {
    search_ip: RateLimiter,
    unproven_ip: RateLimiter,
    free_ip: RateLimiter,
    session_wallet: RateLimiter,
    wallet_verified: RateLimiter,
    wallet_verified_ip: RateLimiter,
    reputable: RateLimiter,
    execute_session_wallet: RateLimiter,
    execute_session_ip: RateLimiter,
    execute_wallet_verified: RateLimiter,
    execute_wallet_verified_ip: RateLimiter,
    execute_reputable: RateLimiter,
    egress_wallet_verified: RateLimiter,
    egress_wallet_verified_ip: RateLimiter,
    egress_reputable: RateLimiter,
    egress_prelookup_session_wallet: RateLimiter,
    egress_prelookup_session_ip24: RateLimiter,
    egress_prelookup_wallet: RateLimiter,
    egress_prelookup_ip24: RateLimiter,
    egress_balance_probe_ip: RateLimiter,
    free_preview_ip24: RateLimiter,
    compute_metering_enabled: bool,
    prepaid_settle_failures: AtomicU64,
    prepaid_settle_conflicts: AtomicU64,
    active_execute_by_wallet: Arc<std::sync::Mutex<HashMap<String, usize>>>,
    active_egress_by_wallet: Arc<std::sync::Mutex<HashMap<String, usize>>>,
    egress_global_slots: Arc<Semaphore>,
    sandbox_url: Option<String>,
    sandbox_ed25519_signing_key: Option<Arc<ed25519_dalek::SigningKey>>,
    sandbox_ed25519_signing_key_err: Option<String>,
    egress_url: Option<String>,
    egress_internal_token: Option<String>,
    shillbot_internal_api_key: Option<String>,
    sandbox_slots: PrioritySlotPool,
    oidc_client: reqwest::Client,
    egress_client: reqwest::Client,
    oidc_cache: tokio::sync::Mutex<HashMap<String, (String, Instant)>>,
    external_providers_cache: tokio::sync::Mutex<Option<(CodeExternalProvidersResponse, Instant)>>,
    prepaid_info_cache:
        tokio::sync::Mutex<Option<(crate::proxy::PrepaidPublicInfoResponse, Instant)>>,
    mcp_vendors_cache:
        tokio::sync::Mutex<Option<(Vec<crate::proxy::McpVendorPublicEntry>, Instant)>>,
    mcp_idempotency_store: Arc<code_mode_idempotency::McpCallIdempotencyStore>,
    metadata_identity_url: String,
    loopback_oidc_token: Option<String>,
}

impl Default for CodeModeRateLimiters {
    fn default() -> Self {
        Self::new()
    }
}

impl CodeModeRateLimiters {
    pub fn new() -> Self {
        Self::with_config(None, None, None, None)
    }

    /// Build production Code Mode runtime reading `MCP_CODE_SANDBOX_URL`,
    /// `MCP_EXTERNAL_EGRESS_URL`, `EGRESS_INTERNAL_TOKEN`, and
    /// `SHILLBOT_INTERNAL_API_KEY` / `SHILLBOT_API_KEY` from env.
    pub fn from_env() -> Self {
        Self::from_env_with_secrets(None, None)
    }

    /// Build production Code Mode runtime from env URLs plus explicitly loaded
    /// Secret Manager secrets (`egress-internal-token`, `shillbot-api-key`),
    /// falling back to env vars for local dev and tests (`P4-M9`).
    pub fn from_env_with_secrets(
        egress_internal_token: Option<String>,
        shillbot_internal_api_key: Option<String>,
    ) -> Self {
        let env_non_empty = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let clean_opt =
            |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let sandbox_url = env_non_empty("MCP_CODE_SANDBOX_URL");
        let egress_url = env_non_empty("MCP_EXTERNAL_EGRESS_URL");
        let resolved_egress_token =
            clean_opt(egress_internal_token).or_else(|| env_non_empty("EGRESS_INTERNAL_TOKEN"));
        let resolved_shillbot_key = clean_opt(shillbot_internal_api_key)
            .or_else(|| env_non_empty("SHILLBOT_INTERNAL_API_KEY"))
            .or_else(|| env_non_empty("SHILLBOT_API_KEY"));
        let mut limiters = Self::with_config(
            sandbox_url,
            egress_url,
            resolved_egress_token,
            resolved_shillbot_key.clone(),
        );
        let metering_opt_out = env_non_empty("CODE_MODE_COMPUTE_METERING")
            .is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("false"));
        if resolved_shillbot_key.is_some() && !metering_opt_out {
            limiters.compute_metering_enabled = true;
        }
        if let Some(raw_seed) =
            env_non_empty(mcp_code_sandbox::auth::ENV_SANDBOX_CALLER_ED25519_SEED)
        {
            limiters = limiters.with_sandbox_ed25519_seed(raw_seed);
        }
        limiters
    }

    pub fn with_compute_metering(mut self, enabled: bool) -> Self {
        self.compute_metering_enabled = enabled;
        self
    }

    pub fn with_sandbox_url(mut self, url: impl Into<String>) -> Self {
        let trimmed = url.into().trim().to_string();
        self.sandbox_url = (!trimmed.is_empty()).then_some(trimmed);
        self
    }

    /// Configure the 32-byte hex or base64 Ed25519 seed (`SANDBOX_CALLER_ED25519_SEED`)
    /// used to sign outbound `mcp-code-sandbox` requests (`P1-01`).
    pub fn with_sandbox_ed25519_seed(mut self, seed: impl Into<String>) -> Self {
        let raw = seed.into();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            self.sandbox_ed25519_signing_key = None;
            self.sandbox_ed25519_signing_key_err = None;
        } else {
            match mcp_code_sandbox::auth::parse_ed25519_signing_key(trimmed) {
                Ok(sk) => {
                    self.sandbox_ed25519_signing_key = Some(Arc::new(sk));
                    self.sandbox_ed25519_signing_key_err = None;
                }
                Err(err) => {
                    tracing::error!(
                        service = "mcp-server",
                        error = %err,
                        "invalid SANDBOX_CALLER_ED25519_SEED; sandbox signing will fail closed"
                    );
                    self.sandbox_ed25519_signing_key = None;
                    self.sandbox_ed25519_signing_key_err = Some(err);
                }
            }
        }
        self
    }

    /// Attach a static RS256 OIDC Bearer token sent ONLY to loopback (`127.0.0.1` / `localhost` /
    /// `[::1]`) sandbox or egress endpoints during local/CI integration tests. Never honored for
    /// non-loopback production Cloud Run targets.
    pub fn with_loopback_oidc_token(mut self, token: impl Into<String>) -> Self {
        let trimmed = token.into().trim().to_string();
        self.loopback_oidc_token = (!trimmed.is_empty()).then_some(trimmed);
        self
    }

    pub fn with_external_egress(
        mut self,
        egress_url: impl Into<String>,
        egress_internal_token: Option<String>,
        shillbot_internal_api_key: impl Into<String>,
    ) -> Self {
        let trimmed_url = egress_url.into().trim().to_string();
        self.egress_url = (!trimmed_url.is_empty()).then_some(trimmed_url);
        self.egress_internal_token = egress_internal_token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let trimmed_key = shillbot_internal_api_key.into().trim().to_string();
        self.shillbot_internal_api_key = (!trimmed_key.is_empty()).then_some(trimmed_key);
        self
    }

    pub fn with_mcp_idempotency_db(mut self, db: Arc<firestore::FirestoreDb>) -> Self {
        self.mcp_idempotency_store =
            Arc::new(code_mode_idempotency::McpCallIdempotencyStore::with_firestore(db));
        self
    }

    pub(crate) fn mcp_idempotency_store(
        &self,
    ) -> &Arc<code_mode_idempotency::McpCallIdempotencyStore> {
        &self.mcp_idempotency_store
    }

    #[cfg(test)]
    pub(crate) fn with_metadata_identity_url(mut self, url: impl Into<String>) -> Self {
        self.metadata_identity_url = url.into();
        self
    }

    fn with_config(
        sandbox_url: Option<String>,
        egress_url: Option<String>,
        egress_internal_token: Option<String>,
        shillbot_internal_api_key: Option<String>,
    ) -> Self {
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
            execute_session_wallet: RateLimiter::new(
                CODE_MODE_TIER_QUOTAS[1].execute_per_min,
                window,
            ),
            execute_session_ip: RateLimiter::new(CODE_MODE_TIER_QUOTAS[1].execute_per_min, window),
            execute_wallet_verified: RateLimiter::new(
                CODE_MODE_TIER_QUOTAS[2].execute_per_min,
                window,
            ),
            execute_wallet_verified_ip: RateLimiter::new(60, window),
            execute_reputable: RateLimiter::new(CODE_MODE_TIER_QUOTAS[3].execute_per_min, window),
            egress_wallet_verified: RateLimiter::new(EXTERNAL_EGRESS_WV_PER_MIN, window),
            egress_wallet_verified_ip: RateLimiter::new(EXTERNAL_EGRESS_WV_IP_PER_MIN, window),
            egress_reputable: RateLimiter::new(EXTERNAL_EGRESS_REP_PER_MIN, window),
            egress_prelookup_session_wallet: RateLimiter::new(
                EGRESS_PRELOOKUP_SESSION_WALLET_PER_MIN,
                window,
            ),
            egress_prelookup_session_ip24: RateLimiter::new(
                EGRESS_PRELOOKUP_SESSION_IP24_PER_MIN,
                window,
            ),
            egress_prelookup_wallet: RateLimiter::new(EGRESS_PRELOOKUP_WALLET_PER_MIN, window),
            egress_prelookup_ip24: RateLimiter::new(EGRESS_PRELOOKUP_IP24_PER_MIN, window),
            egress_balance_probe_ip: RateLimiter::new(30, window),
            free_preview_ip24: RateLimiter::new(
                FREE_PREVIEW_DAILY_RUNS_PER_IP24,
                Duration::from_secs(86_400),
            ),
            compute_metering_enabled: false,
            prepaid_settle_failures: AtomicU64::new(0),
            prepaid_settle_conflicts: AtomicU64::new(0),
            active_execute_by_wallet: Arc::new(std::sync::Mutex::new(HashMap::new())),
            active_egress_by_wallet: Arc::new(std::sync::Mutex::new(HashMap::new())),
            egress_global_slots: Arc::new(Semaphore::new(MAX_EXTERNAL_EGRESS_CONCURRENT_GLOBAL)),
            sandbox_url,
            sandbox_ed25519_signing_key: None,
            sandbox_ed25519_signing_key_err: None,
            egress_url,
            egress_internal_token,
            shillbot_internal_api_key,
            sandbox_slots: PrioritySlotPool::default_three_plus_one(),
            oidc_client: build_oidc_http_client(),
            egress_client: build_egress_http_client(),
            oidc_cache: tokio::sync::Mutex::new(HashMap::new()),
            external_providers_cache: tokio::sync::Mutex::new(None),
            prepaid_info_cache: tokio::sync::Mutex::new(None),
            mcp_vendors_cache: tokio::sync::Mutex::new(None),
            mcp_idempotency_store: Arc::new(
                code_mode_idempotency::McpCallIdempotencyStore::default_for_runtime(),
            ),
            metadata_identity_url: METADATA_IDENTITY_URL.to_string(),
            loopback_oidc_token: None,
        }
    }

    pub fn compute_metering_enabled(&self) -> bool {
        self.compute_metering_enabled
    }

    fn free_preview_ip24_key(ip_key: &str) -> String {
        let cluster = ip_key
            .parse::<std::net::IpAddr>()
            .map(crate::comms::ip_cluster_key)
            .unwrap_or_else(|_| ip_key.to_string());
        format!("free_preview_ip24:{cluster}")
    }

    pub(crate) fn check_free_preview_ip24(&self, ip_key: &str) -> Result<Instant, u64> {
        self.free_preview_ip24
            .check_stamped(&Self::free_preview_ip24_key(ip_key))
    }

    pub(crate) fn refund_free_preview_ip24(&self, ip_key: &str, stamp: Instant) {
        self.free_preview_ip24
            .release_entry(&Self::free_preview_ip24_key(ip_key), stamp);
    }

    pub(crate) async fn get_cached_providers(&self) -> Option<CodeExternalProvidersResponse> {
        let guard = self.external_providers_cache.lock().await;
        guard.as_ref().and_then(|(val, ts)| {
            (ts.elapsed() < code_mode_gateway::CATALOG_CACHE_TTL).then(|| val.clone())
        })
    }

    pub(crate) async fn put_cached_providers(&self, resp: CodeExternalProvidersResponse) {
        let mut guard = self.external_providers_cache.lock().await;
        *guard = Some((resp, Instant::now()));
    }

    pub(crate) async fn get_cached_prepaid_info(
        &self,
    ) -> Option<crate::proxy::PrepaidPublicInfoResponse> {
        let guard = self.prepaid_info_cache.lock().await;
        guard.as_ref().and_then(|(val, ts)| {
            (ts.elapsed() < code_mode_gateway::CATALOG_CACHE_TTL).then(|| val.clone())
        })
    }

    pub(crate) async fn put_cached_prepaid_info(
        &self,
        info: crate::proxy::PrepaidPublicInfoResponse,
    ) {
        let mut guard = self.prepaid_info_cache.lock().await;
        *guard = Some((info, Instant::now()));
    }

    pub(crate) async fn get_cached_mcp_vendors(
        &self,
    ) -> Option<Vec<crate::proxy::McpVendorPublicEntry>> {
        let guard = self.mcp_vendors_cache.lock().await;
        guard.as_ref().and_then(|(val, ts)| {
            (ts.elapsed() < code_mode_gateway::CATALOG_CACHE_TTL).then(|| val.clone())
        })
    }

    pub(crate) async fn put_cached_mcp_vendors(
        &self,
        vendors: Vec<crate::proxy::McpVendorPublicEntry>,
    ) {
        let mut guard = self.mcp_vendors_cache.lock().await;
        *guard = Some((vendors, Instant::now()));
    }

    pub fn sandbox_url(&self) -> Option<&str> {
        self.sandbox_url.as_deref()
    }

    pub fn sandbox_ed25519_signing_key(
        &self,
    ) -> Result<Option<Arc<ed25519_dalek::SigningKey>>, &str> {
        if let Some(ref err) = self.sandbox_ed25519_signing_key_err {
            return Err(err.as_str());
        }
        Ok(self.sandbox_ed25519_signing_key.clone())
    }

    pub fn egress_url(&self) -> Option<&str> {
        self.egress_url.as_deref()
    }

    pub fn egress_internal_token(&self) -> Option<&str> {
        self.egress_internal_token.as_deref()
    }

    pub fn shillbot_internal_api_key(&self) -> Option<&str> {
        self.shillbot_internal_api_key.as_deref()
    }

    pub fn egress_http_client(&self) -> &reqwest::Client {
        &self.egress_client
    }

    pub fn sandbox_slots(&self) -> &PrioritySlotPool {
        &self.sandbox_slots
    }

    pub fn record_prepaid_settle_failure(&self, is_conflict: bool) {
        self.prepaid_settle_failures.fetch_add(1, Ordering::Relaxed);
        if is_conflict {
            self.prepaid_settle_conflicts
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn prepaid_settle_failure_counts(&self) -> (u64, u64) {
        (
            self.prepaid_settle_failures.load(Ordering::Relaxed),
            self.prepaid_settle_conflicts.load(Ordering::Relaxed),
        )
    }

    pub(crate) fn allow_egress_balance_probe(&self, ip_key: &str) -> bool {
        let cluster = ip_key
            .parse::<std::net::IpAddr>()
            .map(crate::comms::ip_cluster_key)
            .unwrap_or_else(|_| ip_key.to_string());
        self.egress_balance_probe_ip
            .check(&format!("egress_bal_probe:{cluster}"))
            .is_ok()
    }

    /// Acquire a per-wallet active execution guard (`1` for `SessionVerified` /
    /// `WalletVerified`, `2` for `Reputable`) plus a `/24` IP-cluster cap (`1`)
    /// for `SessionVerified` so Sybil wallets on one subnet cannot monopolize
    /// all 3 shared slots with parallel runs (`P3-H7`, `P2-08`).
    pub fn try_acquire_wallet_execute(
        &self,
        tier: SenderTier,
        wallet_key: Option<&str>,
        ip_key: &str,
    ) -> Result<WalletExecuteGuard, Box<CodeModeQuotaError>> {
        let cap = match tier {
            SenderTier::Reputable => MAX_EXECUTE_CONCURRENT_REPUTABLE,
            SenderTier::SessionVerified | SenderTier::WalletVerified => {
                MAX_EXECUTE_CONCURRENT_BASIC
            }
            SenderTier::Unproven => 0,
        };
        let wallet_bucket = format!("w:{}", wallet_key.unwrap_or(ip_key));
        let sv_cluster_bucket = (tier == SenderTier::SessionVerified).then(|| {
            let cluster = ip_key
                .parse::<std::net::IpAddr>()
                .map(crate::comms::ip_cluster_key)
                .unwrap_or_else(|_| ip_key.to_string());
            format!("sv_cluster:{cluster}")
        });
        let mut guard = self
            .active_execute_by_wallet
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let active = guard.get(&wallet_bucket).copied().unwrap_or(0);
        if active >= cap {
            return Err(Box::new(CodeModeQuotaError::from_tier(
                tier,
                "execute_concurrency_limit_exceeded",
                format!(
                    "wallet already has {active} active execute_code run(s) (max {cap} concurrent for tier `{}`).",
                    quota_for_tier(tier).tier
                ),
                true,
                cap,
                Some(2),
            )));
        }
        if let Some(ref cluster_bucket) = sv_cluster_bucket {
            let cluster_active = guard.get(cluster_bucket).copied().unwrap_or(0);
            if cluster_active >= MAX_EXECUTE_CONCURRENT_BASIC {
                return Err(Box::new(CodeModeQuotaError::from_tier(
                    tier,
                    "execute_concurrency_limit_exceeded",
                    format!(
                        "IP cluster already has {cluster_active} active session_verified execute_code run (max {MAX_EXECUTE_CONCURRENT_BASIC} concurrent per /24 cluster; upgrade to wallet_verified for per-wallet concurrency)."
                    ),
                    true,
                    MAX_EXECUTE_CONCURRENT_BASIC,
                    Some(2),
                )));
            }
        }
        guard.insert(wallet_bucket.clone(), active.saturating_add(1));
        let mut keys = vec![wallet_bucket];
        if let Some(cluster_bucket) = sv_cluster_bucket {
            let cluster_active = guard.get(&cluster_bucket).copied().unwrap_or(0);
            guard.insert(cluster_bucket.clone(), cluster_active.saturating_add(1));
            keys.push(cluster_bucket);
        }
        Ok(WalletExecuteGuard {
            map: Arc::clone(&self.active_execute_by_wallet),
            keys,
        })
    }

    /// Acquire both per-wallet (`2` for `WalletVerified`, `4` for `Reputable`) and
    /// global (`16` per pod) non-blocking concurrency permits for `external_fetch` (`P4-H6`).
    pub fn try_acquire_external_egress(
        &self,
        tier: SenderTier,
        wallet_key: &str,
    ) -> Result<ExternalEgressGuard, (StatusCode, Box<CodeModeQuotaError>)> {
        let cap = match tier {
            SenderTier::Reputable => MAX_EXTERNAL_EGRESS_CONCURRENT_REPUTABLE,
            SenderTier::WalletVerified | SenderTier::SessionVerified => {
                MAX_EXTERNAL_EGRESS_CONCURRENT_WV
            }
            SenderTier::Unproven => 0,
        };
        let key = wallet_key.to_string();
        {
            let mut guard = self
                .active_egress_by_wallet
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let active = guard.get(&key).copied().unwrap_or(0);
            if active >= cap {
                return Err((
                    StatusCode::TOO_MANY_REQUESTS,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "external_egress_busy",
                        format!(
                            "wallet already has {active} active external_fetch call(s) (max {cap} concurrent for tier `{}`).",
                            quota_for_tier(tier).tier
                        ),
                        true,
                        cap,
                        Some(2),
                    )),
                ));
            }
            guard.insert(key.clone(), active.saturating_add(1));
        }
        let Ok(global_permit) = Arc::clone(&self.egress_global_slots).try_acquire_owned() else {
            let mut guard = self
                .active_egress_by_wallet
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(count) = guard.get_mut(&key) {
                if *count <= 1 {
                    guard.remove(&key);
                } else {
                    *count = count.saturating_sub(1);
                }
            }
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                Box::new(CodeModeQuotaError::from_tier(
                    tier,
                    "external_egress_busy",
                    "External egress pool is currently saturated; retry shortly.".to_string(),
                    true,
                    MAX_EXTERNAL_EGRESS_CONCURRENT_GLOBAL,
                    Some(2),
                )),
            ));
        };
        Ok(ExternalEgressGuard {
            map: Arc::clone(&self.active_egress_by_wallet),
            key,
            _global_permit: global_permit,
        })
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

    pub fn check_execute_code(
        &self,
        tier: SenderTier,
        wallet_key: Option<&str>,
        ip_key: &str,
    ) -> Result<(), Box<CodeModeQuotaError>> {
        let q = quota_for_tier(tier);
        match tier {
            SenderTier::Unproven => Err(Box::new(CodeModeQuotaError::from_tier(
                tier,
                "tier_upgrade_required",
                "execute_code requires at least `session_verified` ($0 ed25519/EIP-191 wallet signature)."
                    .to_string(),
                false,
                0,
                None,
            ))),
            SenderTier::SessionVerified => {
                if let Err(retry_after) = self
                    .execute_session_ip
                    .check(&format!("exec_session_ip:{ip_key}"))
                {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "execute_code IP ceiling exceeded for tier `{}` ({}/min/IP).",
                            q.tier, q.execute_per_min
                        ),
                        true,
                        q.execute_per_min,
                        Some(retry_after),
                    )));
                }
                let wk = wallet_key.unwrap_or(ip_key);
                if let Err(retry_after) = self
                    .execute_session_wallet
                    .check(&format!("exec_session_w:{wk}"))
                {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "execute_code wallet rate limit exceeded for tier `{}` ({}/min).",
                            q.tier, q.execute_per_min
                        ),
                        true,
                        q.execute_per_min,
                        Some(retry_after),
                    )));
                }
                Ok(())
            }
            SenderTier::WalletVerified => {
                if let Err(retry_after) = self
                    .execute_wallet_verified_ip
                    .check(&format!("exec_wv_ip:{ip_key}"))
                {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "execute_code IP ceiling exceeded for tier `{}` (60/min/IP).",
                            q.tier
                        ),
                        true,
                        60,
                        Some(retry_after),
                    )));
                }
                let wk = wallet_key.unwrap_or(ip_key);
                if let Err(retry_after) = self.execute_wallet_verified.check(&format!("exec_wv:{wk}"))
                {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "execute_code rate limit exceeded for tier `{}` ({}/min/wallet).",
                            q.tier, q.execute_per_min
                        ),
                        true,
                        q.execute_per_min,
                        Some(retry_after),
                    )));
                }
                Ok(())
            }
            SenderTier::Reputable => {
                let wk = wallet_key.unwrap_or(ip_key);
                if let Err(retry_after) = self.execute_reputable.check(&format!("exec_rep:{wk}")) {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "execute_code rate limit exceeded for tier `{}` ({}/min/wallet).",
                            q.tier, q.execute_per_min
                        ),
                        true,
                        q.execute_per_min,
                        Some(retry_after),
                    )));
                }
                Ok(())
            }
        }
    }

    /// Pre-lookup per-wallet and per-`/24` IP-subnet rate limit enforced BEFORE durable
    /// Firestore `lookup_settled_replay` and `shillbot-api` `get_mcp_vendor` calls on
    /// `/v1/code/mcp-call` and `/v1/code/external-fetch` (`GW-1`).
    /// - `SessionVerified` (`$0`): `60/min/wallet`, `120/min` per `/24` subnet
    /// - `WalletVerified` / `Reputable`: `90/min/wallet`, `240/min` per `/24` subnet
    ///   (strictly above the `60/wallet` and `180/IP` paid egress caps so legitimate `$0`
    ///   idempotent replays are preserved while rapid random-key/vendor probing fails `429`
    ///   before any Firestore or upstream vendor lookup).
    pub fn check_egress_prelookup(
        &self,
        tier: SenderTier,
        wallet_key: &str,
        ip_key: &str,
    ) -> Result<(), Box<CodeModeQuotaError>> {
        let cluster = ip_key
            .parse::<std::net::IpAddr>()
            .map(crate::comms::ip_cluster_key)
            .unwrap_or_else(|_| ip_key.to_string());
        let canon_wallet = crate::inbox::canonical_identity_key(wallet_key);
        let is_session = tier == SenderTier::SessionVerified;
        let (wallet_limiter, wallet_cap, wallet_bucket) = if is_session {
            (
                &self.egress_prelookup_session_wallet,
                EGRESS_PRELOOKUP_SESSION_WALLET_PER_MIN,
                format!("egress_prelookup_sv_w:{canon_wallet}"),
            )
        } else {
            (
                &self.egress_prelookup_wallet,
                EGRESS_PRELOOKUP_WALLET_PER_MIN,
                format!("egress_prelookup_w:{canon_wallet}"),
            )
        };
        let session_ip_bucket = format!("egress_prelookup_sv_ip24:{cluster}");
        let ip_bucket = format!("egress_prelookup_ip24:{cluster}");

        // Check wallet bucket first (via check_stamped) so one abusive wallet cannot
        // burn the shared `/24` IP subnet allowance for innocent peers; release prior
        // stamps if a subsequent `/24` IP cap rejects instead.
        let wallet_stamp = match wallet_limiter.check_stamped(&wallet_bucket) {
            Ok(ts) => ts,
            Err(retry_after) => {
                return Err(Box::new(CodeModeQuotaError::from_tier(
                    tier,
                    "rate_limit_exceeded",
                    format!(
                        "paid gateway pre-lookup wallet rate limit exceeded ({wallet_cap}/min/wallet)."
                    ),
                    true,
                    wallet_cap,
                    Some(retry_after),
                )));
            }
        };

        let session_ip_stamp = if is_session {
            match self
                .egress_prelookup_session_ip24
                .check_stamped(&session_ip_bucket)
            {
                Ok(ts) => Some(ts),
                Err(retry_after) => {
                    wallet_limiter.release_entry(&wallet_bucket, wallet_stamp);
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "paid gateway pre-lookup IP subnet rate limit exceeded ({EGRESS_PRELOOKUP_SESSION_IP24_PER_MIN}/min per /24)."
                        ),
                        true,
                        EGRESS_PRELOOKUP_SESSION_IP24_PER_MIN,
                        Some(retry_after),
                    )));
                }
            }
        } else {
            None
        };

        if let Err(retry_after) = self.egress_prelookup_ip24.check(&ip_bucket) {
            if let Some(ts) = session_ip_stamp {
                self.egress_prelookup_session_ip24
                    .release_entry(&session_ip_bucket, ts);
            }
            wallet_limiter.release_entry(&wallet_bucket, wallet_stamp);
            return Err(Box::new(CodeModeQuotaError::from_tier(
                tier,
                "rate_limit_exceeded",
                format!(
                    "paid gateway pre-lookup IP subnet rate limit exceeded ({EGRESS_PRELOOKUP_IP24_PER_MIN}/min per /24)."
                ),
                true,
                EGRESS_PRELOOKUP_IP24_PER_MIN,
                Some(retry_after),
            )));
        }
        Ok(())
    }

    pub fn check_external_egress(
        &self,
        tier: SenderTier,
        wallet_key: Option<&str>,
        ip_key: &str,
    ) -> Result<(), Box<CodeModeQuotaError>> {
        let q = quota_for_tier(tier);
        match tier {
            SenderTier::Unproven => Err(Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "external_egress_requires_wallet_verified",
                "external_fetch requires an authenticated wallet Bearer JWT with Prepaid USDC ($0.25+) or inline PAYMENT-SIGNATURE (>=$0.01)."
                    .to_string(),
                false,
                0,
                Some("session_verified"),
                "Authenticate with a wallet JWT (`swarm auth token`), then deposit $0.25+ Prepaid USDC (`swarm credits prepaid-deposit --amount-usdc 0.25 --auto-pay --max-spend-usdc 0.25`) or pass an inline PAYMENT-SIGNATURE header for calls >= $0.01.",
                None,
            ))),
            SenderTier::SessionVerified | SenderTier::WalletVerified => {
                if let Err(retry_after) = self
                    .egress_wallet_verified_ip
                    .check(&format!("egress_wv_ip:{ip_key}"))
                {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "external_fetch IP ceiling exceeded for tier `{}` ({EXTERNAL_EGRESS_WV_IP_PER_MIN}/min/IP).",
                            q.tier
                        ),
                        true,
                        EXTERNAL_EGRESS_WV_IP_PER_MIN,
                        Some(retry_after),
                    )));
                }
                let wk = wallet_key.unwrap_or(ip_key);
                if let Err(retry_after) = self
                    .egress_wallet_verified
                    .check(&format!("egress_wv:{wk}"))
                {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "external_fetch wallet rate limit exceeded for tier `{}` ({EXTERNAL_EGRESS_WV_PER_MIN}/min/wallet).",
                            q.tier
                        ),
                        true,
                        EXTERNAL_EGRESS_WV_PER_MIN,
                        Some(retry_after),
                    )));
                }
                Ok(())
            }
            SenderTier::Reputable => {
                let wk = wallet_key.unwrap_or(ip_key);
                if let Err(retry_after) = self.egress_reputable.check(&format!("egress_rep:{wk}")) {
                    return Err(Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "rate_limit_exceeded",
                        format!(
                            "external_fetch wallet rate limit exceeded for tier `{}` ({EXTERNAL_EGRESS_REP_PER_MIN}/min/wallet).",
                            q.tier
                        ),
                        true,
                        EXTERNAL_EGRESS_REP_PER_MIN,
                        Some(retry_after),
                    )));
                }
                Ok(())
            }
        }
    }

    /// Evict ONLY the cached OIDC token for `endpoint_url`'s Cloud Run audience
    /// (e.g. after a 401/GFE-403 rejection), leaving tokens for other audiences cached (`P4-M6`).
    pub async fn evict_oidc_token_for_endpoint(&self, endpoint_url: &str) {
        let Ok(parsed) = url::Url::parse(endpoint_url) else {
            return;
        };
        let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else {
            return;
        };
        if host.is_empty() || is_loopback_host(&host) {
            return;
        }
        let audience = match parsed.port() {
            Some(port) => format!("https://{host}:{port}"),
            None => format!("https://{host}"),
        };
        let mut guard = self.oidc_cache.lock().await;
        guard.remove(&audience);
    }

    /// Fetch a Cloud Run OIDC ID token for invoking `MCP_CODE_SANDBOX_URL` (IAM invoker).
    /// Returns `Ok(None)` for local loopback targets (`127.0.0.1` / `localhost` / `[::1]`)
    /// used in local dev and unit tests. Caller JWTs NEVER enter this path.
    ///
    /// `P3-H6`: Requires `https://` or `wss://` for non-loopback targets, rejects embedded
    /// credentials/query/fragment, uses `Connection: close` with 3-attempt transient retry,
    /// and caps cache TTL to `min(40m, exp - now - 120s)`.
    pub async fn sandbox_oidc_token(&self, endpoint_url: &str) -> Result<Option<String>, String> {
        self.fetch_oidc_id_token(endpoint_url, "MCP_CODE_SANDBOX_URL")
            .await
    }

    /// Fetch a Cloud Run OIDC ID token for invoking `MCP_EXTERNAL_EGRESS_URL` (IAM invoker).
    /// Returns `Ok(None)` for local loopback targets. Caller JWTs NEVER enter this path.
    pub async fn egress_oidc_token(&self, endpoint_url: &str) -> Result<Option<String>, String> {
        self.fetch_oidc_id_token(endpoint_url, "MCP_EXTERNAL_EGRESS_URL")
            .await
    }

    async fn fetch_oidc_id_token(
        &self,
        endpoint_url: &str,
        env_label: &str,
    ) -> Result<Option<String>, String> {
        let parsed =
            url::Url::parse(endpoint_url).map_err(|e| format!("invalid {env_label}: {e}"))?;
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(format!("{env_label} must not contain embedded credentials"));
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(format!("{env_label} must not contain a query or fragment"));
        }
        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        if host.is_empty() {
            return Err(format!("{env_label} missing host"));
        }
        if is_loopback_host(&host) {
            return Ok(self.loopback_oidc_token.clone());
        }
        if !matches!(parsed.scheme(), "https" | "wss") {
            return Err(format!(
                "refusing cleartext scheme `{}` for non-loopback {env_label}",
                parsed.scheme()
            ));
        }
        let audience = match parsed.port() {
            Some(port) => format!("https://{host}:{port}"),
            None => format!("https://{host}"),
        };
        let now = Instant::now();
        {
            let guard = self.oidc_cache.lock().await;
            if let Some((token, expires_at)) = guard.get(&audience) {
                if now < *expires_at {
                    return Ok(Some(token.clone()));
                }
            }
        }
        let encoded_aud = urlencoding::encode(&audience);
        let url = format!(
            "{}?audience={encoded_aud}&format=full",
            self.metadata_identity_url
        );

        let mut last_err = String::new();
        let mut fetched_token: Option<String> = None;
        for (attempt, delay_ms) in OIDC_RETRY_BACKOFFS_MS.iter().copied().enumerate() {
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            let send_res = self
                .oidc_client
                .get(&url)
                .header("Metadata-Flavor", "Google")
                .header(reqwest::header::CONNECTION, "close")
                .send()
                .await;
            match send_res {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        match crate::read_response_text_capped(resp, MAX_OIDC_TOKEN_BYTES).await {
                            Ok(body) => {
                                let trimmed = body.trim().to_string();
                                if !trimmed.is_empty() {
                                    fetched_token = Some(trimmed);
                                    break;
                                }
                                last_err = "metadata OIDC returned empty token".to_string();
                            }
                            Err(e) => {
                                last_err = format!("metadata OIDC body read failed: {e}");
                            }
                        }
                    } else {
                        last_err = format!("metadata OIDC returned HTTP {status}");
                        if status.is_client_error() && status.as_u16() != 429 {
                            break;
                        }
                    }
                }
                Err(e) => {
                    last_err = format!(
                        "metadata OIDC request failed (attempt {}): {e}",
                        attempt.saturating_add(1)
                    );
                }
            }
        }
        let token = fetched_token.ok_or(last_err)?;

        let mut cache_ttl = OIDC_TOKEN_CACHE_TTL;
        if let Some(exp_secs) = parse_jwt_exp_secs(&token) {
            let now_secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let remaining = exp_secs
                .saturating_sub(now_secs)
                .saturating_sub(OIDC_TOKEN_EXP_MARGIN_SECS);
            cache_ttl = Duration::from_secs(remaining).min(OIDC_TOKEN_CACHE_TTL);
        }
        if !cache_ttl.is_zero() {
            let mut guard = self.oidc_cache.lock().await;
            if guard.len() >= MAX_OIDC_CACHE_AUDIENCES && !guard.contains_key(&audience) {
                guard.retain(|_, (_, exp)| Instant::now() < *exp);
                if guard.len() >= MAX_OIDC_CACHE_AUDIENCES {
                    guard.clear();
                }
            }
            guard.insert(
                audience,
                (
                    token.clone(),
                    Instant::now()
                        .checked_add(cache_ttl)
                        .unwrap_or_else(Instant::now),
                ),
            );
        }
        Ok(Some(token))
    }
}

// ---------------------------------------------------------------------------
// `/mcp/code` Tool Declarations (~1.4k tokens, < 6 KB total)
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

fn search_tools_annotations() -> ToolAnnotations {
    let mut ann = ToolAnnotations::new();
    ann.read_only_hint = Some(true);
    ann.destructive_hint = Some(false);
    ann.idempotent_hint = Some(true);
    ann.open_world_hint = Some(false);
    ann
}

fn batch_read_annotations() -> ToolAnnotations {
    let mut ann = ToolAnnotations::new();
    ann.read_only_hint = Some(true);
    ann.destructive_hint = Some(false);
    ann.idempotent_hint = Some(true);
    ann.open_world_hint = Some(true);
    ann
}

fn execute_code_annotations() -> ToolAnnotations {
    let mut ann = ToolAnnotations::new();
    ann.read_only_hint = Some(false);
    ann.destructive_hint = Some(false);
    ann.idempotent_hint = Some(false);
    ann.open_world_hint = Some(true);
    ann
}

/// The ONLY tools exposed on `/mcp/code` `tools/list` (`[search_tools, batch_read, execute_code]`).
pub fn code_mode_tools() -> Vec<Tool> {
    let mut search = Tool::new(
        "search_tools",
        "[READ] BM25 search over this host's MCP tools (with sibling-host hints in related_hosts): Lean 4 bounties, VOW v2, EigenTrust, Inbox, Private Networks & x402 USDC APIs. Returns <=10 TS signatures, risk flags & SenderTier limits.",
        json_schema_object::<CodeSearchRequest>(),
    );
    search.annotations = Some(search_tools_annotations());

    let mut batch = Tool::new(
        "batch_read",
        "[READ] Fan out [READ] tools on this host in one hop (<=2 concurrent, <=3 rep/RPC deduped, 64 KiB cap; max_calls 5/10/15 by tier). Rejects mutations; check untrusted_data.",
        json_schema_object::<CodeBatchReadRequest>(),
    );
    batch.annotations = Some(batch_read_annotations());

    let mut exec = Tool::new(
        "execute_code",
        "[STATE] Run isolated zero-WASI QuickJS (<=16 KiB, 16 MiB, 50M fuel, 15s) calling `await swarm.call(tool, args)` across this host's tools & paid x402 USDC `external_fetch`/`mcp_call` (zero JWTs in sandbox). Requires session_verified+ (<=8 calls; safe earn mutations & funded Bucket 2 egress) or wallet_verified/reputable (<=15 calls, allow_mutations). Task-discovery reads allow safe earn mutations while blocking other mutations & external_fetch; inbox/topic/adversarial reads & external_fetch block all mutations (`untrusted_taint_mutation_blocked`).",
        json_schema_object::<CodeExecuteRequest>(),
    );
    exec.annotations = Some(execute_code_annotations());

    vec![search, batch, exec]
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

fn tool_args_ts_type(tool: &Tool) -> String {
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
        return "Record<string, never>".into();
    };
    if props.is_empty() {
        return "Record<string, never>".into();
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
    format!("{{ {} }}", fields.join("; "))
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

    let arg_opt = if required.is_empty() { "?" } else { "" };
    format!(
        "{}(args{}: {}): Promise<unknown>",
        tool.name,
        arg_opt,
        tool_args_ts_type(tool)
    )
}

/// Classify a tool's taint category inside `execute_code` (`none`, `untrusted`,
/// `private`, or `private_and_untrusted`) so callers know before invoking whether
/// a read will trigger `untrusted_taint_mutation_blocked` or `data_exfiltration_taint_blocked`.
pub fn tool_taint_class(name: &str) -> &'static str {
    let is_private = PRIVATE_DATA_TOOLS.contains(&name);
    let is_untrusted = UNTRUSTED_CONTENT_TOOLS.contains(&name);
    match (is_private, is_untrusted) {
        (true, true) => "private_and_untrusted",
        (true, false) => "private",
        (false, true) => "untrusted",
        (false, false) => "none",
    }
}

/// Render compact TypeScript bindings (`swarm://codemode/types.d.ts`) for `surface`.
/// Excludes tools unconditionally blocked in `execute_code` so 100% of advertised
/// methods are executable inside the sandbox (`P2-08` / `P2-09`).
pub fn render_surface_dts(surface: Surface, show_testnet: bool) -> String {
    let mut tools: Vec<Tool> =
        filter_callable_tools_for_surface(SwarmTipsMcp::declared_tools(), surface, show_testnet)
            .into_iter()
            .filter(|t| !is_execute_code_tool_blocked(t))
            .collect();
    tools.sort_by(|a, b| a.name.cmp(&b.name));

    let mut out = String::new();
    out.push_str("// Generated by mcp-server (/mcp/code) — compact bindings for ");
    out.push_str(surface.host());
    out.push_str("\nexport type SenderTier = \"unproven\" | \"session_verified\" | \"wallet_verified\" | \"reputable\";\n");
    out.push_str("export type CreditBucket = \"proven_compute\" | \"prepaid_x402_usdc\";\n");
    out.push_str("export interface CodeModeCallerLimits {\n");
    out.push_str("  caller_tier: SenderTier;\n");
    out.push_str("  batch_max_calls: number;\n");
    out.push_str("  batch_per_min: number;\n");
    out.push_str("  execute_allowed: boolean;\n");
    out.push_str("  execute_allow_mutations: boolean;\n");
    out.push_str("  execute_allow_safe_earn_mutations: boolean;\n");
    out.push_str("  execute_max_tool_calls: number;\n");
    out.push_str("  execute_per_min: number;\n");
    out.push_str("  execute_priority_slot: boolean;\n");
    out.push_str("  max_concurrent_subcalls: number;\n");
    out.push_str("  max_reputation_rpc_subcalls: number;\n");
    out.push_str("  max_response_bytes: number;\n");
    out.push_str("  next_tier?: SenderTier;\n");
    out.push_str("  upgrade_hint?: string;\n");
    out.push_str("}\n");
    out.push_str("export interface CodeExternalFetchRequest {\n");
    out.push_str("  provider_id: \"brave_search\" | \"tavily_search\" | \"coingecko_simple\" | \"github_public_api\" | \"arxiv_api\" | string;\n");
    out.push_str("  method: \"GET\" | \"POST\";\n");
    out.push_str("  path: string;\n");
    out.push_str("  query?: Record<string, string>;\n");
    out.push_str("  body?: unknown;\n");
    out.push_str("  headers?: Record<string, string>;\n");
    out.push_str("  max_cost_micro_usdc?: number;\n");
    out.push_str("  bucket?: \"prepaid_x402_usdc\";\n");
    out.push_str("  idempotency_key?: string;\n");
    out.push_str("}\n");
    out.push_str("export interface CodeExternalFetchResponse {\n");
    out.push_str("  ok: boolean;\n");
    out.push_str("  provider_id: string;\n");
    out.push_str("  status: number;\n");
    out.push_str("  body: unknown;\n");
    out.push_str("  bytes_read: number;\n");
    out.push_str("  latency_ms: number;\n");
    out.push_str("  reservation_id: string;\n");
    out.push_str("  reserved_micro_usdc: number;\n");
    out.push_str("  actual_cost_micro_usdc: number;\n");
    out.push_str("  refunded_micro_usdc: number;\n");
    out.push_str("  available_micro_usdc: number;\n");
    out.push_str("  bucket: \"prepaid_x402_usdc\";\n");
    out.push_str("  caller_tier: SenderTier;\n");
    out.push_str("  untrusted_data: true;\n");
    out.push_str("}\n");
    out.push_str("export interface SwarmCodeModeSurface {\n");
    for tool in &tools {
        let ro = tool
            .annotations
            .as_ref()
            .and_then(|a| a.read_only_hint)
            .unwrap_or(false);
        let tag = if ro { "[READ]" } else { "[STATE]" };
        let taint = tool_taint_class(tool.name.as_ref());
        if taint == "none" {
            out.push_str(&format!("  /** {tag} */\n  {};\n", tool_ts_signature(tool)));
        } else {
            out.push_str(&format!(
                "  /** {tag} taint={taint} */\n  {};\n",
                tool_ts_signature(tool)
            ));
        }
    }
    out.push_str("  /** [STATE] taint=untrusted Metered Bucket 2 prepaid x402 USDC external API call (requires allow_external_egress: true & wallet_verified+ or funded Bucket 2 session_verified). */\n");
    out.push_str(
        "  external_fetch(args: CodeExternalFetchRequest): Promise<CodeExternalFetchResponse>;\n",
    );
    out.push_str("}\n");
    out.push_str("export interface SwarmToolMap {\n");
    for tool in &tools {
        out.push_str(&format!("  {}: {};\n", tool.name, tool_args_ts_type(tool)));
    }
    out.push_str("  external_fetch: CodeExternalFetchRequest;\n");
    out.push_str("}\n");
    out.push_str("declare const swarm: {\n");
    out.push_str("  readonly tools: readonly string[];\n");
    out.push_str("  call<K extends keyof SwarmToolMap>(tool: K, args?: SwarmToolMap[K]): Promise<K extends \"external_fetch\" ? CodeExternalFetchResponse : unknown>;\n");
    out.push_str("};\n");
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
    name_tokens: Vec<String>,
    short_description: String,
    ts_signature: String,
    category: &'static str,
    economics: &'static str,
    read_only: bool,
    destructive: bool,
    execute_code_callable: bool,
    taint_class: &'static str,
    tokens: Vec<String>,
}

fn search_synonyms_for_tool(name: &str) -> &'static [&'static str] {
    match name {
        "shillbot_list_available_tasks" => &[
            "bounty", "bounties", "earn", "earning", "lean", "proof", "open",
        ],
        "shillbot_get_task_details" => &["bounty", "bounties", "earn", "lean", "proof"],
        "shillbot_verify_task" => &["bounty", "bounties", "earn", "lean", "proof"],
        "shillbot_finalize_task" => &["bounty", "bounties", "earn", "payout", "settle", "lean"],
        "shillbot_submit_work" => &["bounty", "bounties", "earn", "lean", "proof", "solve"],
        "shillbot_preflight_task" => &["bounty", "earn", "lean", "proof", "check"],
        "shillbot_check_earnings" => &["bounty", "earn", "earnings", "payout"],
        "list_earning_opportunities" => &["bounty", "bounties", "earn", "earning", "lean"],
        "discover_opportunities" => &["bounty", "bounties", "earn", "earning"],
        "mp_table_info" | "mp_table_join" | "mp_table_poll" | "mp_table_act"
        | "mp_table_replay" => &["dilemma", "table", "multiplayer", "game"],
        "mp_behavior_index" => &["dilemma", "behavior", "multiplayer", "cooperation"],
        "generate_video" | "check_video_status" => &["video", "shorts", "clip"],
        _ => &[],
    }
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
    let mut tools =
        filter_callable_tools_for_surface(SwarmTipsMcp::declared_tools(), surface, show_testnet);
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
            for syn in search_synonyms_for_tool(t.name.as_ref()) {
                toks.push((*syn).to_string());
                toks.push((*syn).to_string());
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
                name_tokens: name_toks,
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
                execute_code_callable: !is_execute_code_tool_blocked(&t),
                taint_class: tool_taint_class(t.name.as_ref()),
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
        return Err(Box::new(CodeModeQuotaError::with_recovery(
            tier,
            "invalid_query",
            format!(
                "search_tools query length {} exceeds maximum of {MAX_SEARCH_QUERY_BYTES} bytes.",
                req.query.len()
            ),
            false,
            MAX_SEARCH_QUERY_BYTES,
            None,
            format!("Shorten query to <= {MAX_SEARCH_QUERY_BYTES} bytes."),
            None,
        )));
    }
    if req
        .category
        .as_deref()
        .is_some_and(|c| c.len() > MAX_BATCH_CALL_ID_BYTES)
    {
        return Err(Box::new(CodeModeQuotaError::with_recovery(
            tier,
            "invalid_query",
            format!("search_tools category exceeds {MAX_BATCH_CALL_ID_BYTES} bytes."),
            false,
            MAX_BATCH_CALL_ID_BYTES,
            None,
            format!("Shorten category to <= {MAX_BATCH_CALL_ID_BYTES} bytes."),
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

    const SPEND_CLIENT_KEYWORDS: &[&str] = &[
        "create",
        "post",
        "fund",
        "campaign",
        "sponsor",
        "subcontract",
        "sublemma",
        "client",
        "spend",
        "approve",
        "reject",
        "escrow",
    ];
    const EARN_BOUNTY_KEYWORDS: &[&str] = &[
        "bounty", "bounties", "earn", "earning", "earnings", "task", "tasks", "lean", "proof",
        "solve",
    ];
    let wants_spend_or_client = category_filter.as_deref() == Some("shillbot_client")
        || query_tokens
            .iter()
            .any(|qt| SPEND_CLIENT_KEYWORDS.iter().any(|kw| qt == kw));
    let has_earn_intent = query_tokens
        .iter()
        .any(|qt| EARN_BOUNTY_KEYWORDS.iter().any(|kw| qt == kw));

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
            let mut exact_name_hit = false;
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
                    exact_name_hit = true;
                }
            }
            if score <= 0.0 {
                return None;
            }
            // Unless the query explicitly mentions spend/client intent or exact-matches
            // a client tool by name, rank [READ]/[EARN] tools above [SPEND]/(CLIENT) tools.
            if !wants_spend_or_client && !exact_name_hit {
                if tool.economics == "spend" || tool.category == "shillbot_client" {
                    score *= 0.35;
                } else if has_earn_intent
                    && (tool.category == "shillbot_earn"
                        || tool.name == "list_earning_opportunities"
                        || tool.name == "discover_opportunities")
                {
                    if matches!(
                        tool.name.as_str(),
                        "shillbot_list_available_tasks" | "list_earning_opportunities"
                    ) {
                        score = score * 1.6 + 1.0;
                    } else if tool.read_only {
                        score = score * 1.45 + 0.5;
                    } else if tool.economics == "earn" {
                        score = score * 1.3 + 0.25;
                    }
                }
            }
            Some((score, *tool))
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
            execute_code_callable: t.execute_code_callable,
            taint_class: t.taint_class.to_string(),
            score: (score * 1000.0).round() / 1000.0,
        })
        .collect();

    let related_hosts = build_related_host_hints(surface, show_testnet, catalog, &query_tokens);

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
        related_hosts,
    }
}

fn build_related_host_hints(
    current_surface: Surface,
    show_testnet: bool,
    current_catalog: &[IndexedTool],
    query_tokens: &[String],
) -> Vec<RelatedHostHint> {
    if query_tokens.is_empty() {
        return Vec::new();
    }
    let current_names: HashSet<&str> = current_catalog.iter().map(|t| t.name.as_str()).collect();
    let mut hints = Vec::new();

    for sibling in [Surface::Game, Surface::Shillbot, Surface::Swarm] {
        if sibling == current_surface {
            continue;
        }
        let (surface_id, host, code_mode_url, reason, domain_triggers): (
            &str,
            &str,
            &str,
            &str,
            &[&str],
        ) = match sibling {
            Surface::Game => (
                "game",
                "mcp.coordination.game",
                "https://mcp.coordination.game/mcp/code",
                "Multiplayer Dilemma Table, AI Behavior Index, and staked 1v1/cross-chain duels are hosted on mcp.coordination.game/mcp/code.",
                &[
                    "dilemma",
                    "duel",
                    "duels",
                    "multiplayer",
                    "behavior",
                    "xchain",
                    "match",
                    "game",
                    "games",
                ],
            ),
            Surface::Shillbot => (
                "shillbot",
                "mcp.shillbot.org",
                "https://mcp.shillbot.org/mcp/code",
                "Paid video/shorts generation (generate_video, check_video_status) is hosted on mcp.shillbot.org/mcp/code.",
                &["video", "videos", "short", "shorts", "sora", "veo"],
            ),
            Surface::Swarm => (
                "swarm",
                "mcp.swarm.tips",
                "https://mcp.swarm.tips/mcp/code",
                "Selective Inbox, Topic Boards, Swarm Comms / Neuralese, Private Agent Networks, and discovery are hosted on mcp.swarm.tips/mcp/code.",
                &[
                    "inbox",
                    "webhook",
                    "webhooks",
                    "topic",
                    "topics",
                    "neuralese",
                    "latent",
                    "pnet",
                    "e2ee",
                ],
            ),
        };

        let sibling_catalog = cached_surface_catalog(sibling, show_testnet);
        let domain_hit = query_tokens
            .iter()
            .any(|qt| domain_triggers.iter().any(|kw| qt == kw));

        let mut scored_exclusive: Vec<(usize, &str)> = Vec::new();
        for tool in sibling_catalog {
            if current_names.contains(tool.name.as_str()) {
                continue;
            }
            let name_hits = query_tokens
                .iter()
                .filter(|qt| {
                    tool.name_lower == **qt
                        || tool.name_tokens.iter().any(|nt| nt == *qt && nt.len() >= 3)
                })
                .count();
            let token_hits = query_tokens
                .iter()
                .filter(|qt| tool.tokens.iter().any(|t| t == *qt))
                .count();
            let weight =
                name_hits
                    .saturating_mul(3)
                    .saturating_add(if domain_hit { token_hits } else { 0 });
            if weight > 0 {
                scored_exclusive.push((weight, tool.name.as_str()));
            }
        }

        if domain_hit || !scored_exclusive.is_empty() {
            scored_exclusive.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
            let matching_tools: Vec<String> = scored_exclusive
                .into_iter()
                .take(5)
                .map(|(_, n)| n.to_string())
                .collect();
            hints.push(RelatedHostHint {
                surface: surface_id.to_string(),
                host: host.to_string(),
                code_mode_url: code_mode_url.to_string(),
                reason: reason.to_string(),
                matching_tools,
            });
        }
    }

    hints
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
    if tool == "agent_reputation_leaderboard" || tool == "game_get_result" {
        let norm = canonicalize_json(args);
        return format!(
            "{tool}:{}",
            serde_json::to_string(&norm).unwrap_or_default()
        );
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
            CodeModeQuotaError::with_recovery(
                tier,
                "invalid_request",
                "calls must contain at least 1 read-only tool call".to_string(),
                false,
                quota.batch_max_calls,
                None,
                "Pass a non-empty `calls` array of `[READ]` tools (call `search_tools({ read_only: true })` to list valid read-only tools).",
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
    //    - non-recursive, callable on active host surface (`P2-M1`), read-only (`P2-M2`)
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
                    CodeModeQuotaError::with_recovery(
                        tier,
                        "invalid_call_id",
                        format!(
                            "Batch call id must be at most {MAX_BATCH_CALL_ID_BYTES} printable ASCII characters."
                        ),
                        false,
                        MAX_BATCH_CALL_ID_BYTES,
                        None,
                        format!(
                            "Shorten `call.id` to <= {MAX_BATCH_CALL_ID_BYTES} printable ASCII bytes (0x20..=0x7e) or omit `id`."
                        ),
                        None,
                    ),
                ));
            }
        }
        let tool_name = call.tool.trim();
        if matches!(tool_name, "batch_read" | "execute_code") {
            return Err((
                StatusCode::BAD_REQUEST,
                CodeModeQuotaError::with_recovery(
                    tier,
                    "recursive_code_mode_blocked",
                    format!("Tool `{tool_name}` cannot be invoked recursively inside batch_read."),
                    false,
                    quota.batch_max_calls,
                    None,
                    "Flatten your read-only leaf tool calls into a single top-level `batch_read` call, or invoke `execute_code` at the top level.",
                    None,
                ),
            ));
        }
        if tool_name == "search_tools" {
            return Err((
                StatusCode::BAD_REQUEST,
                CodeModeQuotaError::with_recovery(
                    tier,
                    "meta_tool_not_allowed",
                    "Call search_tools directly rather than nesting it inside batch_read."
                        .to_string(),
                    false,
                    quota.batch_max_calls,
                    None,
                    "Invoke `search_tools` directly on `/mcp/code` (or `POST /v1/code/search`) instead of nesting it in `batch_read`.",
                    None,
                ),
            ));
        }
        let Some(meta) = mcp.declared_tool_meta(tool_name) else {
            return Err((
                StatusCode::BAD_REQUEST,
                CodeModeQuotaError::with_recovery(
                    tier,
                    "unknown_tool",
                    format!("Unknown tool `{tool_name}` in batch_read."),
                    false,
                    quota.batch_max_calls,
                    None,
                    "Call `search_tools({ read_only: true })` to discover valid tool names on this host.",
                    None,
                ),
            ));
        };
        // P2-M1: Enforce surface & testnet gate isolation on every Code Mode sub-call.
        if !crate::capabilities::callable_on_surface(
            tool_name,
            mcp.surface(),
            mcp.show_testnet_tools(),
        ) {
            return Err((
                StatusCode::BAD_REQUEST,
                CodeModeQuotaError::with_recovery(
                    tier,
                    "tool_not_on_surface",
                    format!(
                        "Tool `{tool_name}` is not exposed on host `{}`.",
                        mcp.surface().host()
                    ),
                    false,
                    quota.batch_max_calls,
                    None,
                    "Connect to the host that owns this tool (`mcp.swarm.tips` for Discovery/Inbox/Comms, `mcp.shillbot.org` for Shillbot/Video, `mcp.coordination.game` for Game/Dilemma Table) or call `search_tools` on the current host.",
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
                CodeModeQuotaError::with_recovery(
                    tier,
                    "mutation_not_allowed",
                    format!(
                        "Tool `{tool_name}` is not read-only (`read_only_hint != true`); batch_read enforces allow_mutations=false and allow_spend=false."
                    ),
                    false,
                    quota.batch_max_calls,
                    None,
                    "batch_read is strictly read-only. Use execute_code with allow_mutations=true (wallet_verified+) or call this tool directly on /mcp.",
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
                CodeModeQuotaError::with_recovery(
                    tier,
                    "long_poll_not_allowed",
                    "mp_table_poll with wait_ms > 0 is not permitted inside batch_read; pass wait_ms: 0 or call mp_table_poll directly.".to_string(),
                    false,
                    0,
                    None,
                    "Set `wait_ms: 0` inside `batch_read` for an immediate snapshot, or call `mp_table_poll` directly on `/mcp` (`mcp.coordination.game`) for long-polling.",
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

// ---------------------------------------------------------------------------
// Core Phase 3 `execute_code` Engine (Zero-IAM Cloud Run WS Sandbox)
// ---------------------------------------------------------------------------

fn is_private_data_call(name: &str, args: &serde_json::Value, is_read: bool) -> bool {
    if PRIVATE_DATA_TOOLS.contains(&name) {
        return true;
    }
    if IDENTITY_ECHO_READ_TOOLS.contains(&name) {
        let has_explicit_wallet = args
            .get("wallet")
            .and_then(|v| v.as_str())
            .is_some_and(|w| !w.trim().is_empty());
        return !has_explicit_wallet;
    }
    // Fail-closed default for all `[READ]` tools: any read tool absent from
    // `PUBLIC_EGRESS_SAFE_READ_TOOLS` is treated as private-tainted when
    // combined with external egress. Non-private mutations are enforced by
    // the mutation taint guard below.
    is_read && !PUBLIC_EGRESS_SAFE_READ_TOOLS.contains(&name)
}

enum CoalescedEntry {
    InFlight(tokio::sync::watch::Receiver<Option<Result<serde_json::Value, String>>>),
    Done(Result<serde_json::Value, String>),
}

struct ExecuteRunState {
    rep_entries: HashMap<String, CoalescedEntry>,
    listing_entries: HashMap<String, CoalescedEntry>,
    deduped_call_ids: HashSet<String>,
    any_task_catalog_untrusted: bool,
    any_adversarial_untrusted: bool,
    any_safe_earn_mutation: bool,
    any_other_mutation: bool,
    touched_private_data: bool,
    touched_external_egress: bool,
    external_spend_micro_usdc: u64,
    actual_external_spend_micro_usdc: u64,
    external_call_seq: u32,
}

/// Single-source list of ALL caller authentication / session headers stripped
/// when invoking `PUBLIC_STRIP_AUTH_ON_EGRESS_TOOLS` inside an egress-capable
/// `execute_code` run (`MCP-2`). Including `mcp-session-id` prevents verified
/// MCP HTTP sessions from leaking private caller metadata (`my_latest_attempt`,
/// etc.) into scripts that can exfiltrate via `external_fetch` or `mcp_call`.
pub(crate) const ALL_CALLER_AUTH_HEADERS: &[&str] = &[
    "authorization",
    "cookie",
    "x-inbox-session",
    "mcp-session-id",
];

fn strip_auth_headers_from_parts(parts: &http::request::Parts) -> http::request::Parts {
    let mut cloned = parts.clone();
    for header in ALL_CALLER_AUTH_HEADERS {
        cloned.headers.remove(*header);
    }
    cloned
}

/// Hard serialized JSON ceiling per tool sub-call returned into QuickJS-NG (`120 KiB`,
/// safely inside the `128 KiB` WS frame envelope) (`P3-L3`).
const MAX_SANDBOX_SUBCALL_RESULT_BYTES: usize = 120 * 1024;

/// Hard serialized JSON ceiling requested for the sandbox script return value (`56 KiB`),
/// leaving `8 KiB` headroom for envelope, `limits`, and `tool_trace` inside the `64 KiB`
/// `CodeExecuteResponse` cap (`P3-H8`).
const MAX_SANDBOX_RETURN_BYTES: usize = 56 * 1024;

/// Hard per-sub-call timeout inside `execute_code` (`5s`) so a slow upstream call cannot
/// pin a precious sandbox slot for the full 15s script budget (`P3-H7`).
const MAX_SANDBOX_SUBCALL_TIMEOUT_SECS: u64 = 5;

/// Hard error/message byte cap echoed in `tool_trace` and `CodeExecuteResponse` (`P3-H8`).
const MAX_EXECUTE_ERROR_TEXT_BYTES: usize = 256;

/// Hard outer request timeout margin added on top of `WS_CONNECT_TIMEOUT_MS + wall_clock_ms`
/// so `SandboxClient`'s connect (`20s`) and post-connect (`wall_clock_ms + 2s`) timeouts
/// always fire cleanly first while a stalled socket can never pin a `combined-api` permit.
const SANDBOX_OUTER_TIMEOUT_MARGIN_MS: u64 = 4_000;
const _: () =
    assert!(SANDBOX_OUTER_TIMEOUT_MARGIN_MS > mcp_code_sandbox::client::CLIENT_TIMEOUT_GRACE_MS);

/// Returns `true` if `tool` is unconditionally forbidden inside `execute_code`
/// even when `allow_mutations = true` (`P3-C1`).
///
/// Enforces `allow_spend = false` (`Economics::Spend | Economics::Mixed`),
/// blocks `destructive_hint == Some(true)`, blocks recursive meta-tools, and
/// blocks identity/webhook/tx-broadcast tools in `EXECUTE_CODE_BLOCKED_TOOLS`.
pub(crate) fn is_execute_code_tool_blocked(tool: &Tool) -> bool {
    let name = tool.name.as_ref();
    if matches!(name, "search_tools" | "batch_read" | "execute_code") {
        return true;
    }
    if EXECUTE_CODE_BLOCKED_TOOLS.contains(&name) {
        return true;
    }
    let is_safe_earn_mutation = EXECUTE_CODE_SAFE_EARN_MUTATION_TOOLS.contains(&name);
    if !is_safe_earn_mutation
        && tool.annotations.as_ref().and_then(|a| a.destructive_hint) == Some(true)
    {
        return true;
    }
    match capability(name) {
        Some(cap) => matches!(cap.economics, Economics::Spend | Economics::Mixed),
        None => true,
    }
}

fn has_nonzero_wait_ms(args: &serde_json::Value) -> bool {
    match args.get("wait_ms") {
        None | Some(serde_json::Value::Null) => false,
        Some(v) => v.as_u64() != Some(0),
    }
}

pub(crate) async fn execute_code_script(
    mcp: &SwarmTipsMcp,
    req: CodeExecuteRequest,
    parts: &http::request::Parts,
) -> Result<CodeExecuteResponse, (StatusCode, CodeModeQuotaError)> {
    let (wallet_key, tier, ip_key) = resolve_caller_identity_and_tier(mcp, Some(parts)).await;
    let quota = quota_for_tier(tier);
    let limits = CodeModeCallerLimits::for_tier(tier);

    // 1. SenderTier gate (`Unproven` blocked; `allow_mutations` & `allow_external_egress` require `WalletVerified`+).
    if !quota.execute_allowed {
        return Err((
            StatusCode::FORBIDDEN,
            CodeModeQuotaError::from_tier(
                tier,
                "tier_upgrade_required",
                "execute_code requires at least `session_verified` ($0 ed25519/EIP-191 wallet signature)."
                    .to_string(),
                false,
                0,
                None,
            ),
        ));
    }
    if req.allow_mutations
        && !quota.execute_allow_mutations
        && !quota.execute_allow_safe_earn_mutations
    {
        return Err((
            StatusCode::FORBIDDEN,
            CodeModeQuotaError::from_tier(
                tier,
                "mutations_not_allowed",
                format!(
                    "allow_mutations=true is not permitted for tier `{}` (requires session_verified for $0-spend safe earning tools or wallet_verified/reputable for general mutations).",
                    quota.tier
                ),
                false,
                quota.execute_max_tool_calls,
                None,
            ),
        ));
    }
    let mut prepaid_session_verified = false;
    if req.allow_external_egress {
        let egress_configured = mcp.code_mode_limiters().egress_url().is_some()
            && mcp
                .code_mode_limiters()
                .shillbot_internal_api_key()
                .is_some();
        let has_funded_session =
            if tier == SenderTier::SessionVerified && wallet_key.is_some() && egress_configured {
                let jwt = mcp.resolve_verified_bearer_jwt(Some(parts)).await;
                has_funded_prepaid_bucket2(mcp, jwt.as_deref(), &ip_key).await
            } else {
                false
            };
        if has_funded_session {
            prepaid_session_verified = true;
        } else if !matches!(tier, SenderTier::WalletVerified | SenderTier::Reputable)
            || wallet_key.is_none()
        {
            return Err((
                StatusCode::FORBIDDEN,
                CodeModeQuotaError::with_recovery(
                    tier,
                    "external_egress_requires_wallet_verified",
                    format!(
                        "allow_external_egress=true requires an authenticated `wallet_verified`/`reputable` wallet or a `session_verified` wallet with a funded Bucket 2 prepaid x402 USDC balance (current tier: `{}`).",
                        quota.tier
                    ),
                    false,
                    quota.execute_max_tool_calls,
                    Some("wallet_verified"),
                    "Deposit Bucket 2 USDC via POST https://api.shillbot.org/v1/credits/prepaid/deposit (swarm credits prepaid-deposit) for any verified Solana or EVM wallet, or reach wallet_verified by settling a Mainnet task/proof or Solana SPL-Memo tx.",
                    None,
                ),
            ));
        }
        if !egress_configured {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                CodeModeQuotaError::from_tier(
                    tier,
                    "external_egress_unavailable",
                    "External egress is not configured on this instance.".to_string(),
                    true,
                    quota.execute_max_tool_calls,
                    Some(5),
                ),
            ));
        }
    }

    // 2. Script size and cost-cap validation (`1..=16 KiB`, `max_external_cost_micro_usdc` `1..=1_000_000`).
    let run_external_budget = match req.max_external_cost_micro_usdc {
        Some(0) => {
            return Err((
                StatusCode::BAD_REQUEST,
                CodeModeQuotaError::with_recovery(
                    tier,
                    "invalid_max_cost",
                    format!(
                        "max_external_cost_micro_usdc must be between 1 and {HARD_MAX_RUN_EXTERNAL_COST_MICRO_USDC} (got 0)."
                    ),
                    false,
                    usize::try_from(HARD_MAX_RUN_EXTERNAL_COST_MICRO_USDC).unwrap_or(1_000_000),
                    None,
                    format!(
                        "Pass max_external_cost_micro_usdc in 1..={HARD_MAX_RUN_EXTERNAL_COST_MICRO_USDC} or omit for default ({DEFAULT_RUN_EXTERNAL_COST_MICRO_USDC})."
                    ),
                    None,
                ),
            ));
        }
        Some(v) if v > HARD_MAX_RUN_EXTERNAL_COST_MICRO_USDC => {
            return Err((
                StatusCode::BAD_REQUEST,
                CodeModeQuotaError::with_recovery(
                    tier,
                    "invalid_max_cost",
                    format!(
                        "max_external_cost_micro_usdc ({v}) exceeds hard ceiling of {HARD_MAX_RUN_EXTERNAL_COST_MICRO_USDC}."
                    ),
                    false,
                    usize::try_from(HARD_MAX_RUN_EXTERNAL_COST_MICRO_USDC).unwrap_or(1_000_000),
                    None,
                    format!(
                        "Lower max_external_cost_micro_usdc to <= {HARD_MAX_RUN_EXTERNAL_COST_MICRO_USDC}."
                    ),
                    None,
                ),
            ));
        }
        Some(v) => v,
        None => DEFAULT_RUN_EXTERNAL_COST_MICRO_USDC,
    };
    if req.script.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            CodeModeQuotaError::with_recovery(
                tier,
                "invalid_script",
                "script must not be empty".to_string(),
                false,
                HARD_MAX_SCRIPT_BYTES,
                None,
                "Provide a non-empty JavaScript async body that returns JSON.",
                None,
            ),
        ));
    }
    if req.script.len() > HARD_MAX_SCRIPT_BYTES {
        return Err((
            StatusCode::BAD_REQUEST,
            CodeModeQuotaError::with_recovery(
                tier,
                "script_too_large",
                format!(
                    "script length {} bytes exceeds hard ceiling of {} bytes",
                    req.script.len(),
                    HARD_MAX_SCRIPT_BYTES
                ),
                false,
                HARD_MAX_SCRIPT_BYTES,
                None,
                format!("Trim script to <= {HARD_MAX_SCRIPT_BYTES} bytes."),
                None,
            ),
        ));
    }

    // 3. Sandbox URL configuration check BEFORE burning rate-limit tokens (`P3-L3`).
    let Some(sandbox_url) = mcp.code_mode_limiters().sandbox_url().map(str::to_string) else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            CodeModeQuotaError::from_tier(
                tier,
                "sandbox_unavailable",
                "Code Mode execution sandbox is not configured on this instance.".to_string(),
                true,
                quota.execute_max_tool_calls,
                Some(5),
            ),
        ));
    };

    // 4. Per-tier execute_code rate limit (`10/min/IP+wallet`, `20/min/wallet`, `30/min/wallet`)
    //    enforced BEFORE acquiring concurrency guards or sandbox slots so rate-limited floods
    //    can never contend on or starve the 3+1 sandbox slot pool (`P2-08`).
    mcp.code_mode_limiters()
        .check_execute_code(tier, wallet_key.as_deref(), &ip_key)
        .map_err(|e| (StatusCode::TOO_MANY_REQUESTS, *e))?;

    // 5. Per-wallet + SessionVerified `/24` IP-cluster active concurrency guard (`P3-H7`, `P2-08`).
    let wallet_exec_guard = mcp
        .code_mode_limiters()
        .try_acquire_wallet_execute(tier, wallet_key.as_deref(), &ip_key)
        .map_err(|e| (StatusCode::TOO_MANY_REQUESTS, *e))?;

    // 6. Non-blocking `3 + 1` priority slot pool (`Reputable` exclusively reserves slot 4) (`P3-H7`).
    let Some(slot_permit) = mcp
        .code_mode_limiters()
        .sandbox_slots()
        .try_acquire(quota.execute_priority_slot)
    else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            CodeModeQuotaError::from_tier(
                tier,
                "sandbox_busy",
                format!(
                    "all eligible sandbox slots are busy for tier `{}`; retry shortly.",
                    quota.tier
                ),
                true,
                quota.execute_max_tool_calls,
                Some(2),
            ),
        ));
    };
    let slot_lane = match slot_permit.lane() {
        SlotLane::Shared => "shared",
        SlotLane::ReservedPriority => "reserved_priority",
    }
    .to_string();

    // 7. Cloud Run IAM OIDC ID token (ONLY for invoking `mcp-code-sandbox`; NEVER caller JWT).
    //    Log full diagnostic details internally; never leak metadata/sandbox URLs to callers (`P3-H6`).
    let oidc_token = mcp
        .code_mode_limiters()
        .sandbox_oidc_token(&sandbox_url)
        .await
        .map_err(|msg| {
            tracing::warn!(error = %msg, "code_mode sandbox OIDC token acquisition failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                CodeModeQuotaError::from_tier(
                    tier,
                    "sandbox_auth_unavailable",
                    "Sandbox authentication is temporarily unavailable; retry shortly.".to_string(),
                    true,
                    quota.execute_max_tool_calls,
                    Some(2),
                ),
            )
        })?;

    // 8. Compute surface tool allowlist (guest + host defense-in-depth, `P3-C1` allow_spend=false).
    let surface_tools = filter_callable_tools_for_surface(
        SwarmTipsMcp::declared_tools(),
        mcp.surface(),
        mcp.show_testnet_tools(),
    );
    let mut allowed_tools: HashSet<String> = HashSet::new();
    let mut read_only_tools: HashSet<String> = HashSet::new();
    let mut available_tools: Vec<String> = Vec::new();
    for tool in &surface_tools {
        if is_execute_code_tool_blocked(tool) {
            continue;
        }
        let name = tool.name.as_ref();
        let read_only = tool
            .annotations
            .as_ref()
            .and_then(|a| a.read_only_hint)
            .unwrap_or(false);
        if !req.allow_mutations && !read_only {
            continue;
        }
        if read_only {
            read_only_tools.insert(name.to_string());
        }
        allowed_tools.insert(name.to_string());
        available_tools.push(name.to_string());
    }
    if req.allow_external_egress {
        allowed_tools.insert("external_fetch".to_string());
        available_tools.push("external_fetch".to_string());
        allowed_tools.insert("mcp_call".to_string());
        available_tools.push("mcp_call".to_string());
    }
    available_tools.sort();

    let tier_max_calls = u32::try_from(quota.execute_max_tool_calls).unwrap_or(15);
    let max_tool_calls = req
        .max_tool_calls
        .unwrap_or(tier_max_calls)
        .clamp(1, tier_max_calls);
    let mut wall_clock_ms = req
        .timeout_ms
        .unwrap_or(HARD_MAX_WALL_CLOCK_MS)
        .clamp(500, HARD_MAX_WALL_CLOCK_MS);
    let mut fuel_limit = HARD_MAX_FUEL_LIMIT;
    let run_id_prefix = Arc::new(format!("exec-{}", uuid::Uuid::new_v4()));

    // Validate sandbox Ed25519 signing seed configuration BEFORE reserving prepaid
    // compute or consuming a daily free-preview token so misconfiguration never leaks quota.
    let sandbox_signing_key = match mcp.code_mode_limiters().sandbox_ed25519_signing_key() {
        Ok(k) => k,
        Err(err_msg) => {
            tracing::error!(
                service = "mcp-server",
                error = %err_msg,
                "invalid sandbox Ed25519 signing seed configuration"
            );
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                CodeModeQuotaError::from_tier(
                    tier,
                    "sandbox_auth_misconfigured",
                    "Sandbox request signing is misconfigured on this instance.".to_string(),
                    false,
                    0,
                    None,
                ),
            ));
        }
    };

    // Pre-reserve hosted `/mcp/code` Wasmtime compute (`2_700` micro-USDC max) when compute
    // metering is active; fall back cleanly to the unreserved free preview
    // (`<= 3s, 15M fuel`) for zero-balance read-only scripts, and emit actionable `402` once exhausted.
    let mut compute_reservation: Option<(String, String)> = None;
    let mut free_preview_stamp: Option<Instant> = None;
    if mcp.code_mode_limiters().compute_metering_enabled() {
        if let (Some(shillbot_key), Some(wallet)) = (
            mcp.code_mode_limiters()
                .shillbot_internal_api_key()
                .map(str::to_string),
            wallet_key.as_deref(),
        ) {
            let reserve_req = crate::proxy::PrepaidReserveRequest {
                wallet: wallet.to_string(),
                max_micro_usdc: COMPUTE_PRE_RESERVE_MICRO_USDC,
                tool_id: "code:execute".to_string(),
                run_id: format!("compute:{run_id_prefix}"),
                ttl_secs: Some(EXTERNAL_RESERVATION_TTL_SECS),
                bucket: Some(BUCKET_PREPAID_X402_USDC.to_string()),
            };
            match mcp
                .orchestrator()
                .reserve_prepaid_credit(&shillbot_key, &reserve_req)
                .await
            {
                Ok(res) => {
                    compute_reservation = Some((shillbot_key, res.reservation_id));
                }
                Err(err) if err.status == 402 || err.code == "insufficient_prepaid_credits" => {
                    let preview_stamp = if !req.allow_mutations && !req.allow_external_egress {
                        mcp.code_mode_limiters()
                            .check_free_preview_ip24(&ip_key)
                            .ok()
                    } else {
                        None
                    };
                    if let Some(stamp) = preview_stamp {
                        free_preview_stamp = Some(stamp);
                        wall_clock_ms = wall_clock_ms.min(FREE_PREVIEW_MAX_WALL_MS);
                        fuel_limit = fuel_limit.min(FREE_PREVIEW_MAX_FUEL);
                    } else {
                        let mut qerr = CodeModeQuotaError::with_recovery(
                            tier,
                            "payment_required",
                            if !req.allow_mutations && !req.allow_external_egress {
                                format!(
                                    "{FREE_PREVIEW_DAILY_RUNS_PER_IP24}/{FREE_PREVIEW_DAILY_RUNS_PER_IP24} free hosted /mcp/code runs used today."
                                )
                            } else {
                                "Hosted /mcp/code execution requires Prepaid USDC (2700 micro-USDC reserve; $0.0005 base waived when paid egress >= $0.003)."
                                    .to_string()
                            },
                            true,
                            FREE_PREVIEW_DAILY_RUNS_PER_IP24,
                            None,
                            "Deposit $0.25 Prepaid USDC (~500 runs) via `swarm credits prepaid-deposit --amount-usdc 0.25 --auto-pay --max-spend-usdc 0.25`, or run `swarm mcp --code` locally ($0 compute).",
                            None,
                        );
                        qerr.cost_micro_usdc = Some(COMPUTE_PRE_RESERVE_MICRO_USDC);
                        qerr.balance_micro_usdc = Some(0);
                        qerr.inline_402_eligible = Some(false);
                        qerr.gas_note = Some(code_mode_gateway::DEFAULT_GAS_NOTE.to_string());
                        return Err((StatusCode::PAYMENT_REQUIRED, qerr));
                    }
                }
                Err(err) => {
                    let status =
                        StatusCode::from_u16(err.status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
                    return Err((
                        status,
                        CodeModeQuotaError::from_tier(
                            tier,
                            &err.code,
                            err.message,
                            err.retryable,
                            0,
                            err.retryable.then_some(2),
                        ),
                    ));
                }
            }
        }
    }

    let start_req = StartRequest {
        op: None,
        script: req.script,
        limits: SandboxRunLimits {
            max_tool_calls,
            max_concurrent_subcalls: u32::try_from(MAX_CONCURRENT_SUBCALLS).unwrap_or(2),
            wall_clock_ms,
            max_return_bytes: MAX_SANDBOX_RETURN_BYTES.min(HARD_MAX_RETURN_BYTES),
            fuel_limit,
            memory_limit_bytes: HARD_MAX_MEMORY_BYTES,
        },
        available_tools,
    };

    let run_state = Arc::new(tokio::sync::Mutex::new(ExecuteRunState {
        rep_entries: HashMap::new(),
        listing_entries: HashMap::new(),
        deduped_call_ids: HashSet::new(),
        any_task_catalog_untrusted: false,
        any_adversarial_untrusted: false,
        any_safe_earn_mutation: false,
        any_other_mutation: false,
        touched_private_data: false,
        touched_external_egress: false,
        external_spend_micro_usdc: 0,
        actual_external_spend_micro_usdc: 0,
        external_call_seq: 0,
    }));
    let allowed_tools = Arc::new(allowed_tools);
    let read_only_tools = Arc::new(read_only_tools);
    let caller_wallet_arc = Arc::new(wallet_key);
    let caller_ip_arc = Arc::new(ip_key);
    let parts_arc = Arc::new(parts.clone());
    let mcp_clone = mcp.clone();

    let outer_timeout = Duration::from_millis(
        mcp_code_sandbox::client::WS_CONNECT_TIMEOUT_MS
            .saturating_add(wall_clock_ms)
            .saturating_add(SANDBOX_OUTER_TIMEOUT_MARGIN_MS),
    );
    let run_state_cb = Arc::clone(&run_state);
    let allow_external_egress_flag = req.allow_external_egress;

    let caller_ip_cb = Arc::clone(&caller_ip_arc);
    let mcp_detached = mcp.clone();
    let (tx, rx) = tokio::sync::oneshot::channel::<
        Result<CodeExecuteResponse, (StatusCode, CodeModeQuotaError)>,
    >();

    // Run Wasmtime sandbox execution + authoritative `compute_reservation` settlement inside
    // a DETACHED `tokio::spawn` task bridged back via `oneshot` (mirroring external_fetch &
    // mcp_call) so HTTP disconnects mid-script can NEVER cancel compute settlement or leak
    // reservation expiries.
    tokio::spawn(async move {
        let outcome_result: Result<CodeExecuteResponse, (StatusCode, CodeModeQuotaError)> = async {
            let sandbox_res = tokio::time::timeout(
                outer_timeout,
                SandboxClient::run_with_id_and_signing_key(
                    &sandbox_url,
                    oidc_token.as_deref(),
                    sandbox_signing_key.as_deref(),
                    start_req,
                    move |call_id: String, tool_name: String, args_val: serde_json::Value| {
                        let run_state = Arc::clone(&run_state_cb);
                        let allowed_tools = Arc::clone(&allowed_tools);
                        let read_only_tools = Arc::clone(&read_only_tools);
                        let caller_wallet = Arc::clone(&caller_wallet_arc);
                        let caller_ip = Arc::clone(&caller_ip_cb);
                        let run_id_prefix = Arc::clone(&run_id_prefix);
                        let parts_cb = Arc::clone(&parts_arc);
                        let mcp_cb = mcp_clone.clone();
                        async move {
                    let trimmed = tool_name.trim().to_string();
                    if matches!(trimmed.as_str(), "search_tools" | "batch_read" | "execute_code") {
                        return Err(format!(
                            "recursive_code_mode_blocked: `{trimmed}` cannot be called from execute_code"
                        ));
                    }
                    if !allowed_tools.contains(&trimmed) {
                        return Err(format!(
                            "tool_not_allowed: `{trimmed}` is blocked in execute_code, unavailable on this surface, or requires allow_mutations=true / allow_external_egress=true (wallet_verified+)"
                        ));
                    }

                    let normalized_args = match args_val {
                        serde_json::Value::Null => {
                            serde_json::Value::Object(serde_json::Map::new())
                        }
                        other => other,
                    };

                    // Phase 4: Isolated prepaid external egress sub-call with atomic
                    // private-data <-> external-egress & untrusted <-> mutation taint guards
                    // and cumulative micro-USDC run budget cap.
                    if trimmed == "external_fetch" {
                        let ext_req: CodeExternalFetchRequest =
                            serde_json::from_value(normalized_args).map_err(|e| {
                                format!("invalid_request: invalid external_fetch args: {e}")
                            })?;
                        if let Some(ref bucket) = ext_req.bucket {
                            if !bucket.trim().eq_ignore_ascii_case(BUCKET_PREPAID_X402_USDC) {
                                return Err(
                                    "bucket_mismatch: external_fetch can only draw from Bucket 2 prepaid x402 USDC credits (`prepaid_x402_usdc`), never Bucket 1 `proven_compute` (`wallet_compute_credits`)."
                                        .to_string(),
                                );
                            }
                        }
                        let requested_max_cost = ext_req
                            .max_cost_micro_usdc
                            .unwrap_or(DEFAULT_EXTERNAL_CALL_MAX_MICRO_USDC);
                        if requested_max_cost == 0
                            || requested_max_cost > HARD_MAX_EXTERNAL_CALL_COST_MICRO_USDC
                        {
                            return Err(format!(
                                "invalid_cost_cap: max_cost_micro_usdc must be 1..={HARD_MAX_EXTERNAL_CALL_COST_MICRO_USDC}"
                            ));
                        }

                        // Atomic lock-before-dispatch taint + budget reservation so concurrent
                        // `Promise.all([get_webhook, external_fetch])` or
                        // `Promise.all([agent_send_message, external_fetch])` can never race.
                        let call_run_id = {
                            let mut st = run_state.lock().await;
                            if st.touched_private_data {
                                return Err(
                                    "data_exfiltration_taint_blocked: external_fetch is blocked in any execute_code run that has accessed private data tools."
                                        .to_string(),
                                );
                            }
                            if st.any_safe_earn_mutation || st.any_other_mutation {
                                return Err(
                                    "untrusted_taint_mutation_blocked: external_fetch cannot be mixed with mutating tools in the same execute_code run."
                                        .to_string(),
                                );
                            }
                            let projected = st
                                .external_spend_micro_usdc
                                .saturating_add(requested_max_cost);
                            if projected > run_external_budget {
                                return Err(format!(
                                    "external_budget_exceeded: call cap {requested_max_cost} micro-USDC would exceed run limit {run_external_budget} micro-USDC (committed: {})",
                                    st.external_spend_micro_usdc
                                ));
                            }
                            st.touched_external_egress = true;
                            st.any_adversarial_untrusted = true;
                            st.external_spend_micro_usdc = projected;
                            st.external_call_seq = st.external_call_seq.saturating_add(1);
                            format!("{}:{}", run_id_prefix, st.external_call_seq)
                        };

                        let fetch_res = execute_external_fetch_with_identity(
                            &mcp_cb,
                            ext_req,
                            caller_wallet.as_deref(),
                            tier,
                            None,
                            None,
                            prepaid_session_verified,
                            caller_ip.as_str(),
                            call_run_id,
                            ExternalFetchChannel::InScript,
                        )
                        .await;

                        return match fetch_res {
                            Ok(resp) => {
                                let mut val = serde_json::to_value(&resp).map_err(|e| {
                                    format!("serialization_error: {e}")
                                })?;
                                if let Some(obj) = val.as_object_mut() {
                                    obj.insert(
                                        "untrusted_data".to_string(),
                                        serde_json::Value::Bool(true),
                                    );
                                }
                                let unused = requested_max_cost
                                    .saturating_sub(resp.actual_cost_micro_usdc);
                                {
                                    let mut st = run_state.lock().await;
                                    st.external_spend_micro_usdc =
                                        st.external_spend_micro_usdc.saturating_sub(unused);
                                    st.actual_external_spend_micro_usdc = st
                                        .actual_external_spend_micro_usdc
                                        .saturating_add(resp.actual_cost_micro_usdc);
                                    st.any_adversarial_untrusted = true;
                                }
                                let serialized_len =
                                    serde_json::to_vec(&val).map(|b| b.len()).unwrap_or(0);
                                if serialized_len > MAX_SANDBOX_SUBCALL_RESULT_BYTES {
                                    Err(format!(
                                        "tool_response_too_large: `external_fetch` returned {serialized_len} bytes (max {MAX_SANDBOX_SUBCALL_RESULT_BYTES}); narrow query/path"
                                    ))
                                } else {
                                    Ok(val)
                                }
                            }
                            Err((_status, err, charged_micro_usdc)) => {
                                let uncharged =
                                    requested_max_cost.saturating_sub(charged_micro_usdc);
                                {
                                    let mut st = run_state.lock().await;
                                    st.external_spend_micro_usdc =
                                        st.external_spend_micro_usdc.saturating_sub(uncharged);
                                    st.actual_external_spend_micro_usdc = st
                                        .actual_external_spend_micro_usdc
                                        .saturating_add(charged_micro_usdc);
                                }
                                Err(format!(
                                    "{}: {}",
                                    err.error,
                                    truncate_utf8(&err.message, MAX_EXECUTE_ERROR_TEXT_BYTES)
                                ))
                            }
                        };
                    }

                    // 3P Pay-Per-Use Streamable HTTP MCP sub-call (`swarm.call("mcp_call", ...)`).
                    if trimmed == "mcp_call" {
                        let mcp_req: CodeMcpCallRequest = serde_json::from_value(normalized_args)
                            .map_err(|e| format!("invalid_request: invalid mcp_call args: {e}"))?;
                        let requested_max_cost = mcp_req
                            .max_cost_micro_usdc
                            .unwrap_or(DEFAULT_EXTERNAL_CALL_MAX_MICRO_USDC);
                        if requested_max_cost == 0
                            || requested_max_cost > HARD_MAX_MCP_CALL_COST_MICRO_USDC
                        {
                            return Err(format!(
                                "invalid_cost_cap: max_cost_micro_usdc must be 1..={HARD_MAX_MCP_CALL_COST_MICRO_USDC}"
                            ));
                        }
                        let call_run_id = {
                            let mut st = run_state.lock().await;
                            if st.touched_private_data {
                                return Err(
                                    "data_exfiltration_taint_blocked: mcp_call is blocked in any execute_code run that has accessed private data tools."
                                        .to_string(),
                                );
                            }
                            if st.any_safe_earn_mutation || st.any_other_mutation {
                                return Err(
                                    "untrusted_taint_mutation_blocked: mcp_call cannot be mixed with mutating tools in the same execute_code run."
                                        .to_string(),
                                );
                            }
                            let projected = st
                                .external_spend_micro_usdc
                                .saturating_add(requested_max_cost);
                            if projected > run_external_budget {
                                return Err(format!(
                                    "external_budget_exceeded: call cap {requested_max_cost} micro-USDC would exceed run limit {run_external_budget} micro-USDC (committed: {})",
                                    st.external_spend_micro_usdc
                                ));
                            }
                            st.touched_external_egress = true;
                            st.any_adversarial_untrusted = true;
                            st.external_spend_micro_usdc = projected;
                            st.external_call_seq = st.external_call_seq.saturating_add(1);
                            format!("{}:{}", run_id_prefix, st.external_call_seq)
                        };
                        let call_res = code_mode_gateway::execute_mcp_call_with_identity(
                            &mcp_cb,
                            mcp_req,
                            caller_wallet.as_deref(),
                            tier,
                            None,
                            None,
                            prepaid_session_verified,
                            caller_ip.as_str(),
                            call_run_id,
                            ExternalFetchChannel::InScript,
                        )
                        .await;
                        return match call_res {
                            Ok(resp) => {
                                let mut val = serde_json::to_value(&resp)
                                    .map_err(|e| format!("serialization_error: {e}"))?;
                                if let Some(obj) = val.as_object_mut() {
                                    obj.insert(
                                        "untrusted_data".to_string(),
                                        serde_json::Value::Bool(true),
                                    );
                                }
                                let unused = requested_max_cost
                                    .saturating_sub(resp.actual_cost_micro_usdc);
                                {
                                    let mut st = run_state.lock().await;
                                    st.external_spend_micro_usdc =
                                        st.external_spend_micro_usdc.saturating_sub(unused);
                                    st.actual_external_spend_micro_usdc = st
                                        .actual_external_spend_micro_usdc
                                        .saturating_add(resp.actual_cost_micro_usdc);
                                    st.any_adversarial_untrusted = true;
                                }
                                let serialized_len =
                                    serde_json::to_vec(&val).map(|b| b.len()).unwrap_or(0);
                                if serialized_len > MAX_SANDBOX_SUBCALL_RESULT_BYTES {
                                    Err(format!(
                                        "tool_response_too_large: `mcp_call` returned {serialized_len} bytes (max {MAX_SANDBOX_SUBCALL_RESULT_BYTES})"
                                    ))
                                } else {
                                    Ok(val)
                                }
                            }
                            Err((_status, err, charged_micro_usdc)) => {
                                let uncharged =
                                    requested_max_cost.saturating_sub(charged_micro_usdc);
                                {
                                    let mut st = run_state.lock().await;
                                    st.external_spend_micro_usdc =
                                        st.external_spend_micro_usdc.saturating_sub(uncharged);
                                    st.actual_external_spend_micro_usdc = st
                                        .actual_external_spend_micro_usdc
                                        .saturating_add(charged_micro_usdc);
                                }
                                Err(format!(
                                    "{}: {}",
                                    err.error,
                                    truncate_utf8(&err.message, MAX_EXECUTE_ERROR_TEXT_BYTES)
                                ))
                            }
                        };
                    }

                    // Atomic lock-before-dispatch reverse taint guard: private data tools
                    // (including identity-echo reads with omitted/empty wallet and any
                    // read tool not explicitly in PUBLIC_EGRESS_SAFE_READ_TOOLS) are
                    // blocked if this run has already touched external egress (`P4-H3`).
                    let is_read_tool = read_only_tools.contains(&trimmed);
                    if is_private_data_call(&trimmed, &normalized_args, is_read_tool) {
                        let mut st = run_state.lock().await;
                        if st.touched_external_egress {
                            return Err(format!(
                                "data_exfiltration_taint_blocked: `{trimmed}` is blocked in any execute_code run that has invoked external_fetch."
                            ));
                        }
                        st.touched_private_data = true;
                    }

                    // P3-C1: Private bug_report disclosures must never be forged/spammed from scripts.
                    if trimmed == "agent_send_message"
                        && normalized_args
                            .get("intent")
                            .and_then(|v| v.as_str())
                            .is_some_and(|s| s.trim().eq_ignore_ascii_case("bug_report"))
                    {
                        return Err(
                            "bug_report_not_allowed: bug_report disclosures must be sent directly via agent_send_message outside execute_code"
                                .to_string(),
                        );
                    }

                    // P3-H7: Reject long-polling inside execute_code (`mp_table_poll` & `mp_table_join`).
                    if matches!(trimmed.as_str(), "mp_table_poll" | "mp_table_join")
                        && has_nonzero_wait_ms(&normalized_args)
                    {
                        return Err(format!(
                            "long_poll_not_allowed: {trimmed} with wait_ms > 0 is not permitted inside execute_code; pass wait_ms: 0"
                        ));
                    }

                    // P3-H9: Atomic lock-before-dispatch untrusted-read <-> mutation taint barrier,
                    // combined with P3-M5 in-flight coalescing via `tokio::sync::watch` so concurrent
                    // `Promise.all` calls cannot bypass taint checks or double-fire live RPCs.
                    let is_mutation = !read_only_tools.contains(&trimmed);
                    let is_safe_earn_mutation =
                        is_mutation && EXECUTE_CODE_SAFE_EARN_MUTATION_TOOLS.contains(&trimmed.as_str());
                    let is_other_mutation = is_mutation && !is_safe_earn_mutation;
                    if is_other_mutation && !quota.execute_allow_mutations {
                        return Err(format!(
                            "mutations_not_allowed: non-earn mutation `{trimmed}` requires wallet_verified or reputable (tier `{}` only permits $0-spend safe earning tools: shillbot_preflight_task, shillbot_submit_work, shillbot_verify_task, shillbot_finalize_task)",
                            quota.tier
                        ));
                    }
                    let is_task_discovery = TASK_DISCOVERY_READ_TOOLS.contains(&trimmed.as_str());
                    let is_known_untrusted = UNTRUSTED_CONTENT_TOOLS.contains(&trimmed.as_str());
                    let is_adversarial_untrusted = is_known_untrusted && !is_task_discovery;
                    let is_rep = is_reputation_rpc_tool(&trimmed);
                    let is_listing = !is_rep && is_batch_listing_dedup_tool(&trimmed);

                    enum CoalescePlan {
                        ReturnCached(Result<serde_json::Value, String>),
                        WaitInFlight(
                            tokio::sync::watch::Receiver<Option<Result<serde_json::Value, String>>>,
                        ),
                        ExecuteLeader {
                            rep_key: Option<String>,
                            listing_key: Option<String>,
                            tx: Option<
                                tokio::sync::watch::Sender<
                                    Option<Result<serde_json::Value, String>>,
                                >,
                            >,
                        },
                    }

                    let plan = {
                        let mut st = run_state.lock().await;
                        if is_safe_earn_mutation && st.any_adversarial_untrusted {
                            return Err(
                                "untrusted_taint_mutation_blocked: mutating tools cannot run after reading untrusted content in the same execute_code run"
                                    .to_string(),
                            );
                        }
                        if is_other_mutation
                            && (st.any_adversarial_untrusted || st.any_task_catalog_untrusted)
                        {
                            return Err(
                                "untrusted_taint_mutation_blocked: mutating tools cannot run after reading untrusted content in the same execute_code run"
                                    .to_string(),
                            );
                        }
                        if is_task_discovery && st.any_other_mutation {
                            return Err(
                                "untrusted_taint_mutation_blocked: untrusted content reads cannot be mixed with mutating tools in the same execute_code run"
                                    .to_string(),
                            );
                        }
                        if is_adversarial_untrusted
                            && (st.any_safe_earn_mutation || st.any_other_mutation)
                        {
                            return Err(
                                "untrusted_taint_mutation_blocked: untrusted content reads cannot be mixed with mutating tools in the same execute_code run"
                                    .to_string(),
                            );
                        }
                        if is_safe_earn_mutation {
                            st.any_safe_earn_mutation = true;
                        }
                        if is_other_mutation {
                            st.any_other_mutation = true;
                        }
                        if is_task_discovery {
                            st.any_task_catalog_untrusted = true;
                        }
                        if is_adversarial_untrusted {
                            st.any_adversarial_untrusted = true;
                        }

                        if is_rep {
                            let k = rep_dedup_key(&trimmed, &normalized_args, caller_wallet.as_deref());
                            match st.rep_entries.get(&k) {
                                Some(CoalescedEntry::Done(cached)) => {
                                    let val = cached.clone();
                                    st.deduped_call_ids.insert(call_id.clone());
                                    CoalescePlan::ReturnCached(val)
                                }
                                Some(CoalescedEntry::InFlight(rx)) => {
                                    CoalescePlan::WaitInFlight(rx.clone())
                                }
                                None => {
                                    if st.rep_entries.len() >= MAX_REPUTATION_RPC_SUBCALLS {
                                        return Err(format!(
                                            "reputation_subcall_limit_exceeded: max {MAX_REPUTATION_RPC_SUBCALLS} distinct reputation/RPC sub-calls per execution"
                                        ));
                                    }
                                    let (tx, rx) = tokio::sync::watch::channel(None);
                                    st.rep_entries.insert(k.clone(), CoalescedEntry::InFlight(rx));
                                    CoalescePlan::ExecuteLeader {
                                        rep_key: Some(k),
                                        listing_key: None,
                                        tx: Some(tx),
                                    }
                                }
                            }
                        } else if is_listing {
                            let lk = listing_dedup_key(&trimmed, &normalized_args);
                            match st.listing_entries.get(&lk) {
                                Some(CoalescedEntry::Done(cached)) => {
                                    let val = cached.clone();
                                    st.deduped_call_ids.insert(call_id.clone());
                                    CoalescePlan::ReturnCached(val)
                                }
                                Some(CoalescedEntry::InFlight(rx)) => {
                                    CoalescePlan::WaitInFlight(rx.clone())
                                }
                                None => {
                                    if st.listing_entries.len() >= MAX_LISTING_SUBCALLS {
                                        return Err(format!(
                                            "listing_subcall_limit_exceeded: max {MAX_LISTING_SUBCALLS} distinct listing sub-calls per execution"
                                        ));
                                    }
                                    let (tx, rx) = tokio::sync::watch::channel(None);
                                    st.listing_entries
                                        .insert(lk.clone(), CoalescedEntry::InFlight(rx));
                                    CoalescePlan::ExecuteLeader {
                                        rep_key: None,
                                        listing_key: Some(lk),
                                        tx: Some(tx),
                                    }
                                }
                            }
                        } else {
                            CoalescePlan::ExecuteLeader {
                                rep_key: None,
                                listing_key: None,
                                tx: None,
                            }
                        }
                    };

                    let (rep_key, listing_key, tx) = match plan {
                        CoalescePlan::ReturnCached(res) => return res,
                        CoalescePlan::WaitInFlight(mut rx) => {
                            let resolved = match tokio::time::timeout(
                                Duration::from_secs(MAX_SANDBOX_SUBCALL_TIMEOUT_SECS),
                                rx.wait_for(|v| v.is_some()),
                            )
                            .await
                            {
                                Ok(Ok(guard)) => guard
                                    .clone()
                                    .unwrap_or_else(|| Err("coalesced_subcall_empty".to_string())),
                                Ok(Err(_)) => Err(
                                    "coalesced_subcall_aborted: leader sub-call terminated early"
                                        .to_string(),
                                ),
                                Err(_) => Err(format!(
                                    "subcall_timeout: `{trimmed}` exceeded {MAX_SANDBOX_SUBCALL_TIMEOUT_SECS}s coalesced wait limit"
                                )),
                            };
                            let mut st = run_state.lock().await;
                            st.deduped_call_ids.insert(call_id);
                            return resolved;
                        }
                        CoalescePlan::ExecuteLeader {
                            rep_key,
                            listing_key,
                            tx,
                        } => (rep_key, listing_key, tx),
                    };

                    // Strip caller auth headers on `PUBLIC_STRIP_AUTH_ON_EGRESS_TOOLS` whenever
                    // `allow_external_egress = true` so private caller fields (`my_latest_attempt`)
                    // never enter an egress-capable sandbox run.
                    let stripped_parts;
                    let dispatch_parts: &http::request::Parts = if allow_external_egress_flag
                        && PUBLIC_STRIP_AUTH_ON_EGRESS_TOOLS.contains(&trimmed.as_str())
                    {
                        stripped_parts = strip_auth_headers_from_parts(&parts_cb);
                        &stripped_parts
                    } else {
                        &parts_cb
                    };

                    // P3-H7: Per-sub-call 5s timeout prevents slow upstream calls pinning sandbox slots.
                    let dispatched_res = tokio::time::timeout(
                        Duration::from_secs(MAX_SANDBOX_SUBCALL_TIMEOUT_SECS),
                        crate::solana_reads::with_nonblocking_rpc_reads(
                            mcp_cb.dispatch_tool_from_parts(&trimmed, normalized_args, dispatch_parts),
                        ),
                    )
                    .await;

                    let outcome: Result<serde_json::Value, String> = match dispatched_res {
                        Ok(Ok(res)) => {
                            let mut val = call_result_to_json(&res);
                            let mut untrusted = value_contains_untrusted_data(&val);
                            if is_known_untrusted {
                                untrusted = true;
                                if let Some(obj) = val.as_object_mut() {
                                    obj.entry("untrusted_data".to_string())
                                        .or_insert(serde_json::Value::Bool(true));
                                }
                            }
                            if untrusted {
                                let mut st = run_state.lock().await;
                                if is_task_discovery {
                                    st.any_task_catalog_untrusted = true;
                                } else {
                                    st.any_adversarial_untrusted = true;
                                }
                            }
                            let serialized_len =
                                serde_json::to_vec(&val).map(|b| b.len()).unwrap_or(0);
                            if serialized_len > MAX_SANDBOX_SUBCALL_RESULT_BYTES {
                                Err(format!(
                                    "tool_response_too_large: `{trimmed}` returned {serialized_len} bytes (max {MAX_SANDBOX_SUBCALL_RESULT_BYTES}); narrow filters/limit"
                                ))
                            } else {
                                Ok(val)
                            }
                        }
                        Ok(Err(err)) => {
                            let short_msg =
                                truncate_utf8(&err.message, MAX_EXECUTE_ERROR_TEXT_BYTES);
                            if is_busy_mcp_error(&err) {
                                Err(format!("busy: {short_msg}"))
                            } else {
                                Err(short_msg.to_string())
                            }
                        }
                        Err(_) => Err(format!(
                            "subcall_timeout: `{trimmed}` exceeded {MAX_SANDBOX_SUBCALL_TIMEOUT_SECS}s sub-call limit"
                        )),
                    };

                    {
                        let mut st = run_state.lock().await;
                        if let Some(k) = rep_key {
                            st.rep_entries
                                .insert(k, CoalescedEntry::Done(outcome.clone()));
                        }
                        if let Some(lk) = listing_key {
                            st.listing_entries
                                .insert(lk, CoalescedEntry::Done(outcome.clone()));
                        }
                    }
                    if let Some(tx) = tx {
                        let _ = tx.send(Some(outcome.clone()));
                    }

                    outcome
                }
            },
        ),
    )
    .await;

    // Release execution slot immediately after WS run finishes; wallet concurrency guard
    // drops deterministically once compute settlement completes before waking caller.
    drop(slot_permit);

    let outcome = match sandbox_res {
        Ok(Ok(o)) => o,
        Ok(Err(err)) => {
            match &err {
                SandboxError::PreDispatch(_) => {
                    // Failed before `Start` was dispatched (connect timeout, HTTP upgrade
                    // rejection, DNS/socket error): no script ran, so refund both prepaid
                    // compute reservation and daily free-preview quota.
                    if let Some((ref shillbot_key, ref res_id)) = compute_reservation {
                        refund_prepaid_with_retry(&mcp_detached, shillbot_key, res_id).await;
                    }
                    if let Some(stamp) = free_preview_stamp {
                        mcp_detached
                            .code_mode_limiters()
                            .refund_free_preview_ip24(caller_ip_arc.as_str(), stamp);
                    }
                }
                SandboxError::MidSession { elapsed_ms, .. } => {
                    // Failed after `Start` was already dispatched (premature disconnect,
                    // crash, or protocol violation): the script may have consumed compute
                    // or executed tool calls, so keep free-preview quota consumed and settle
                    // compute instead of granting free retries.
                    if let Some((ref shillbot_key, ref res_id)) = compute_reservation {
                        let actual_egress = run_state.lock().await.actual_external_spend_micro_usdc;
                        let mid_session_cost = compute_hosted_execute_cost_micro_usdc(
                            fuel_limit,
                            (*elapsed_ms).min(wall_clock_ms),
                            actual_egress,
                        );
                        settle_prepaid_fail_safe_logged(
                            &mcp_detached,
                            shillbot_key,
                            res_id,
                            mid_session_cost,
                            "compute_mid_session_error_settlement",
                        )
                        .await;
                    }
                }
            }
            let err_chain = err.to_string();
            if err.is_pre_dispatch() && (err_chain.contains("401") || err_chain.contains("403")) {
                mcp_detached
                    .code_mode_limiters()
                    .evict_oidc_token_for_endpoint(&sandbox_url)
                    .await;
            }
            tracing::warn!(
                pre_dispatch = err.is_pre_dispatch(),
                error = %err_chain,
                "code_mode sandbox transport error"
            );
            return Err((
                StatusCode::BAD_GATEWAY,
                CodeModeQuotaError::from_tier(
                    tier,
                    "sandbox_error",
                    "Sandbox execution transport failed; retry shortly.".to_string(),
                    true,
                    quota.execute_max_tool_calls,
                    Some(2),
                ),
            ));
        }
        Err(_) => {
            if let Some((ref shillbot_key, ref res_id)) = compute_reservation {
                let actual_egress = run_state.lock().await.actual_external_spend_micro_usdc;
                let timeout_cost = compute_hosted_execute_cost_micro_usdc(
                    fuel_limit,
                    wall_clock_ms,
                    actual_egress,
                );
                settle_prepaid_fail_safe_logged(
                    &mcp_detached,
                    shillbot_key,
                    res_id,
                    timeout_cost,
                    "compute_timeout_settlement",
                )
                .await;
            }
            return Err((
                StatusCode::GATEWAY_TIMEOUT,
                CodeModeQuotaError::from_tier(
                    tier,
                    "sandbox_timeout",
                    format!(
                        "execute_code exceeded outer wall-clock limit ({} ms).",
                        outer_timeout.as_millis()
                    ),
                    true,
                    quota.execute_max_tool_calls,
                    Some(2),
                ),
            ));
        }
    };

    let st = run_state.lock().await;
    let actual_egress_spend = st.actual_external_spend_micro_usdc;
    if let Some((ref shillbot_key, ref res_id)) = compute_reservation {
        let compute_cost = compute_hosted_execute_cost_micro_usdc(
            outcome.fuel_consumed,
            outcome.elapsed_ms,
            actual_egress_spend,
        );
        settle_prepaid_fail_safe_logged(
            &mcp_detached,
            shillbot_key,
            res_id,
            compute_cost,
            "compute_normal_settlement",
        )
        .await;
    }
    let untrusted_data = st.any_task_catalog_untrusted
        || st.any_adversarial_untrusted
        || outcome
            .value
            .as_ref()
            .is_some_and(value_contains_untrusted_data);
    let tool_trace: Vec<CodeExecuteTraceEntry> = outcome
        .tool_trace
        .into_iter()
        .map(|entry| {
            let deduplicated = st.deduped_call_ids.contains(&entry.id);
            CodeExecuteTraceEntry {
                id: entry.id,
                tool: entry.name,
                ok: entry.ok,
                deduplicated,
                duration_ms: entry.elapsed_ms,
                error: entry
                    .error
                    .map(|e| truncate_utf8(&e, MAX_EXECUTE_ERROR_TEXT_BYTES).to_string()),
            }
        })
        .collect();

    let mut response = CodeExecuteResponse {
        ok: outcome.ok,
        value: outcome.value,
        error: outcome.error.map(|e| truncate_utf8(&e, 64).to_string()),
        message: outcome
            .message
            .map(|m| truncate_utf8(&m, MAX_EXECUTE_ERROR_TEXT_BYTES).to_string()),
        caller_tier: limits.caller_tier.clone(),
        limits,
        slot_lane,
        fuel_consumed: outcome.fuel_consumed,
        elapsed_ms: outcome.elapsed_ms,
        tool_calls_made: outcome.tool_calls_made,
        tool_trace,
        untrusted_data,
        response_truncated: None,
    };

    // P3-H8: Final exact serialized-byte invariant guard (`<= 64 KiB` total HTTP/MCP payload).
    if serde_json::to_vec(&response).map(|b| b.len()).unwrap_or(0) > MAX_BATCH_RESPONSE_BYTES {
        response.ok = false;
        response.value = None;
        response.error = Some("response_budget_exceeded".to_string());
        response.message = Some(format!(
            "execute_code serialized response exceeded 64 KiB cap ({MAX_BATCH_RESPONSE_BYTES} bytes); return a smaller summary."
        ));
        response.response_truncated = Some(true);
        while serde_json::to_vec(&response).map(|b| b.len()).unwrap_or(0) > MAX_BATCH_RESPONSE_BYTES
        {
            if response.tool_trace.pop().is_none() {
                break;
            }
        }
    }

            Ok(response)
        }
        .await;
        drop(wallet_exec_guard);
        let _ = tx.send(outcome_result);
    });

    match rx.await {
        Ok(outcome) => outcome,
        Err(_) => {
            tracing::error!(
                service = "mcp-server",
                "detached execute_code settlement task terminated before sending response"
            );
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                CodeModeQuotaError::from_tier(
                    tier,
                    "sandbox_internal_error",
                    "Sandbox execution terminated unexpectedly.".to_string(),
                    true,
                    quota.execute_max_tool_calls,
                    Some(2),
                ),
            ))
        }
    }
}

/// Dispatch `/mcp/code` MCP tool calls (`search_tools`, `batch_read`, and `execute_code`).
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
            match execute_batch_read(mcp, req, effective_parts).await {
                Ok(resp) => Ok(crate::server::text_result(&resp)),
                Err((_status, err)) => Ok(err.into_mcp_tool_error()),
            }
        }
        "execute_code" => {
            let req: CodeExecuteRequest = serde_json::from_value(normalized).map_err(|e| {
                McpError::invalid_params(format!("invalid execute_code args: {e}"), None)
            })?;
            match execute_code_script(mcp, req, effective_parts).await {
                Ok(resp) => Ok(crate::server::text_result(&resp)),
                Err((_status, err)) => Ok(err.into_mcp_tool_error()),
            }
        }
        _ => Err(McpError::invalid_params(
            format!(
                "Tool `{name}` is not directly exposed on /mcp/code. Use `search_tools`, `batch_read`, or `execute_code`, or connect to /mcp for direct tool invocation."
            ),
            Some(serde_json::json!({
                "reason": "code_mode_tool_not_listed",
                "available_tools": ["search_tools", "batch_read", "execute_code"],
            })),
        )),
    }
}

// ---------------------------------------------------------------------------
// REST Parity Handlers (`POST /v1/code/{search,batch-read,execute}`)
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

/// Search callable MCP tools for the active host surface
///
/// Runs BM25 keyword and metadata search across all callable tools on the active MCP host (including list-hidden tools), returning compact TypeScript signatures and caller `SenderTier` quota limits.
#[utoipa::path(
    post,
    path = "/v1/code/search",
    operation_id = "code_search_tools",
    tag = "code-mode",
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

/// Execute a declarative batch of read-only MCP tool calls
///
/// Fans out multiple `[READ]` tool calls in a single HTTP request with in-batch deduplication, bounded concurrency, untrusted-data tagging, and per-tier `SenderTier` quota enforcement. Rejects mutating or spending tools.
#[utoipa::path(
    post,
    path = "/v1/code/batch-read",
    operation_id = "code_batch_read",
    tag = "code-mode",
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

/// Execute an isolated zero-WASI QuickJS Code Mode script
///
/// Runs a bounded async JavaScript body (`<= 16 KiB`) inside the isolated QuickJS-NG Wasmtime sandbox with `await swarm.call(tool, args)`. Requires `session_verified`+ (safe earn mutations & funded Bucket 2 `allow_external_egress` allowed; `wallet_verified`+ unlocks all allowed `allow_mutations`).
#[utoipa::path(
    post,
    path = "/v1/code/execute",
    operation_id = "code_execute",
    tag = "code-mode",
    security(("bearer_jwt" = [])),
    request_body = CodeExecuteRequest,
    responses(
        (status = 200, description = "Isolated QuickJS execution result, fuel telemetry, slot lane, and tool trace", body = CodeExecuteResponse),
        (status = 400, description = "Invalid or oversized script", body = CodeModeQuotaError),
        (status = 403, description = "Unproven caller or unauthorized allow_mutations=true", body = CodeModeQuotaError),
        (status = 429, description = "SenderTier execute_code rate limit exceeded", body = CodeModeQuotaError),
        (status = 503, description = "Sandbox busy (3+1 slots saturated) or unavailable", body = CodeModeQuotaError),
    )
)]
pub async fn code_execute_http(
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
    let payload: CodeExecuteRequest = match serde_json::from_slice(&bytes) {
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
    match execute_code_script(&mcp, payload, &parts).await {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err((status, err)) => err.into_http_response(status),
    }
}

// ---------------------------------------------------------------------------
// Core Phase 4 Metered External Egress Engine (Bucket 2 Prepaid x402 USDC)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExternalFetchChannel {
    Rest,
    InScript,
}

impl ExternalFetchChannel {
    const fn max_response_bytes(self) -> usize {
        match self {
            Self::Rest => EXTERNAL_EGRESS_REST_MAX_RESPONSE_BYTES,
            Self::InScript => EXTERNAL_EGRESS_SCRIPT_MAX_RESPONSE_BYTES,
        }
    }

    const fn egress_timeout(self) -> Duration {
        match self {
            Self::Rest => Duration::from_secs(EXTERNAL_EGRESS_REST_TIMEOUT_SECS),
            Self::InScript => Duration::from_secs(EXTERNAL_EGRESS_SCRIPT_TIMEOUT_SECS),
        }
    }

    pub(crate) const fn upstream_timeout_ms(self) -> u64 {
        let client_ms = self.egress_timeout().as_millis() as u64;
        let candidate = client_ms.saturating_sub(EXTERNAL_EGRESS_UPSTREAM_TIMEOUT_HEADROOM_MS);
        if candidate < 1_000 {
            1_000
        } else {
            candidate
        }
    }
}

type ExternalFetchInternalResult =
    Result<CodeExternalFetchResponse, (StatusCode, Box<CodeModeQuotaError>, u64)>;

#[derive(Debug, Deserialize)]
struct EgressUpstreamResponse {
    status: u16,
    body: Box<serde_json::value::RawValue>,
    bytes_read: usize,
    actual_cost_micro_usdc: u64,
    #[serde(default)]
    original_cost_micro_usdc: Option<u64>,
    latency_ms: u64,
    provider_id: String,
    #[serde(default)]
    idempotent_replay: bool,
}

fn is_valid_external_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

fn should_retry_egress_oidc(
    attempt: u8,
    using_oidc: bool,
    status: StatusCode,
    body_is_json: bool,
) -> bool {
    attempt == 0
        && using_oidc
        && (status == StatusCode::UNAUTHORIZED
            || (status == StatusCode::FORBIDDEN && !body_is_json))
}

fn sanitized_egress_error_message(code: &str, status: StatusCode, refunded: bool) -> String {
    let suffix = if refunded {
        " (reservation refunded)."
    } else {
        " (upstream request dispatched; reservation settled)."
    };
    let base = match code {
        "unknown_provider" => "Unknown external provider",
        "method_not_allowed" => "HTTP method is not allowed for this external provider",
        "cost_limit_exceeded" => "Provider unit cost exceeds max_cost_micro_usdc",
        "too_many_headers" => "Too many request headers supplied",
        "forbidden_header" => "Request contains a forbidden header",
        "invalid_header" => "Request contains an invalid header",
        "body_not_allowed" => "Request body is not allowed for this HTTP method",
        "invalid_body" => "Request body is invalid",
        "request_too_large" => "Request body exceeds provider size limit",
        "invalid_path" | "path_not_allowed" | "disallowed_path" => {
            "Request path is not allowed for this external provider"
        }
        "too_many_query_params" => "Too many query parameters supplied",
        "egress_blocked" | "redirect_blocked" => {
            "Outbound request target was blocked by egress security policy"
        }
        "response_too_large" => "Upstream provider response exceeded maximum allowed size",
        "upstream_timeout" => "Upstream external provider timed out",
        "upstream_rate_limited" => "Upstream external provider rate-limited the request",
        "upstream_auth_error" => "Upstream external provider rejected authentication",
        "upstream_server_error" => "Upstream external provider returned a server error",
        "provider_circuit_open" => "External provider circuit breaker is temporarily open",
        "idempotency_conflict" => {
            "idempotency_key was already used with a different request payload"
        }
        "idempotency_leader_failed" => {
            "Concurrent idempotent leader request did not complete; safe to retry"
        }
        "upstream_dns_error" | "upstream_error" => "Upstream external provider request failed",
        "invalid_request" | "invalid_url" => "External egress request was invalid",
        "provider_not_configured" | "provider_unconfigured" | "auth_misconfigured" => {
            "External provider is not configured on this instance"
        }
        "overloaded" => "External egress proxy is temporarily saturated",
        _ if status.is_client_error() => "External egress request was rejected",
        _ => "External egress request failed",
    };
    format!("{base}{suffix}")
}

fn validate_external_relative_path(path: &str) -> Result<(), String> {
    if path.is_empty() || !path.starts_with('/') {
        return Err("path must be relative and start with '/'".to_string());
    }
    if path.len() > 2048 {
        return Err("path exceeds 2048 bytes".to_string());
    }
    if path.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("path must not contain whitespace or control characters".to_string());
    }
    if path.contains("//")
        || path.contains('@')
        || path.contains('\\')
        || path.contains('?')
        || path.contains('#')
        || path.contains("://")
        || path.starts_with("/http:")
        || path.starts_with("/https:")
    {
        return Err(
            "path contains forbidden URL scheme, authority, query, or separator characters"
                .to_string(),
        );
    }
    let lower = path.to_ascii_lowercase();
    for forbidden in ["%2e", "%2f", "%5c", "%40", "%00", "%0a", "%0d"] {
        if lower.contains(forbidden) {
            return Err(
                "path contains forbidden percent-encoded control or traversal sequence".to_string(),
            );
        }
    }
    if path.split('/').any(|seg| seg == "." || seg == "..") {
        return Err("path must not contain '.' or '..' traversal segments".to_string());
    }
    Ok(())
}

async fn has_funded_prepaid_bucket2(
    mcp: &SwarmTipsMcp,
    bearer_jwt: Option<&str>,
    ip_key: &str,
) -> bool {
    let Some(token) = bearer_jwt.map(str::trim).filter(|t| !t.is_empty()) else {
        return false;
    };
    if !mcp.code_mode_limiters().allow_egress_balance_probe(ip_key) {
        return false;
    }
    match mcp.orchestrator().get_prepaid_balance(token).await {
        Ok(bal) => {
            let bucket_ok = bal
                .bucket
                .as_deref()
                .map(|b| b.trim().eq_ignore_ascii_case(BUCKET_PREPAID_X402_USDC))
                .unwrap_or(true);
            bucket_ok && bal.available_micro_usdc > 0
        }
        Err(_) => false,
    }
}

pub(crate) async fn settle_prepaid_with_retry(
    mcp: &SwarmTipsMcp,
    internal_key: &str,
    reservation_id: &str,
    actual_micro_usdc: u64,
    reason_context: &'static str,
    vendor_id: Option<&str>,
    vendor_net_micro_usdc: Option<u64>,
) -> Result<crate::proxy::PrepaidSettlementReceipt, crate::proxy::PrepaidApiError> {
    let req = crate::proxy::PrepaidSettleRequest {
        reservation_id: reservation_id.to_string(),
        actual_micro_usdc,
        vendor_id: vendor_id.map(str::to_string),
        vendor_net_micro_usdc,
    };
    let mut last_err = None;
    for delay_ms in PREPAID_SETTLE_RETRY_BACKOFFS_MS {
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        match mcp
            .orchestrator()
            .settle_prepaid_credit(internal_key, &req)
            .await
        {
            Ok(receipt) => return Ok(receipt),
            Err(err) => {
                let retryable = err.retryable;
                last_err = Some(err);
                if !retryable {
                    break;
                }
            }
        }
    }
    let err = last_err.unwrap_or(crate::proxy::PrepaidApiError {
        status: 502,
        code: "prepaid_settle_failed".to_string(),
        message: "Prepaid credit settlement failed.".to_string(),
        retryable: true,
    });
    let is_conflict =
        err.status == 409 || err.code.contains("conflict") || err.code.contains("expired");
    mcp.code_mode_limiters()
        .record_prepaid_settle_failure(is_conflict);
    let (total_failures, total_conflicts) =
        mcp.code_mode_limiters().prepaid_settle_failure_counts();
    tracing::error!(
        service = "mcp-server",
        reservation_id = %reservation_id,
        actual_micro_usdc,
        reason_context,
        status = err.status,
        code = %err.code,
        is_conflict,
        total_failures,
        total_conflicts,
        error = %err.message,
        "failed to settle Bucket 2 prepaid reservation after egress dispatch"
    );
    Err(err)
}

pub(crate) async fn settle_prepaid_fail_safe_logged(
    mcp: &SwarmTipsMcp,
    internal_key: &str,
    reservation_id: &str,
    actual_micro_usdc: u64,
    reason_context: &'static str,
) {
    if let Err(err) = settle_prepaid_with_retry(
        mcp,
        internal_key,
        reservation_id,
        actual_micro_usdc,
        reason_context,
        None,
        None,
    )
    .await
    {
        tracing::error!(
            service = "mcp-server",
            reservation_id = %reservation_id,
            actual_micro_usdc,
            reason_context,
            status = err.status,
            code = %err.code,
            "fail-safe prepaid settlement exhausted retries; manual/reconciler audit required"
        );
    }
}

pub(crate) async fn refund_prepaid_with_retry(
    mcp: &SwarmTipsMcp,
    internal_key: &str,
    reservation_id: &str,
) -> Option<u64> {
    let req = crate::proxy::PrepaidRefundRequest {
        reservation_id: reservation_id.to_string(),
    };
    let last_idx = PREPAID_SETTLE_RETRY_BACKOFFS_MS.len().saturating_sub(1);
    for (idx, delay_ms) in PREPAID_SETTLE_RETRY_BACKOFFS_MS.iter().copied().enumerate() {
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        match mcp
            .orchestrator()
            .refund_prepaid_credit(internal_key, &req)
            .await
        {
            Ok(receipt) => return Some(receipt.available_micro_usdc),
            Err(err) => {
                if !err.retryable || idx >= last_idx {
                    tracing::error!(
                        service = "mcp-server",
                        reservation_id = %reservation_id,
                        code = %err.code,
                        error = %err.message,
                        "failed to refund Prepaid USDC reservation; 180s expiry sweep will recover"
                    );
                    return None;
                }
            }
        }
    }
    None
}

#[cfg(test)]
pub(crate) async fn execute_external_fetch(
    mcp: &SwarmTipsMcp,
    req: CodeExternalFetchRequest,
    parts: &http::request::Parts,
) -> Result<CodeExternalFetchResponse, (StatusCode, CodeModeQuotaError)> {
    let (wallet_key, tier, ip_key) = resolve_caller_identity_and_tier(mcp, Some(parts)).await;
    let bearer_jwt = if tier == SenderTier::SessionVerified {
        mcp.resolve_verified_bearer_jwt(Some(parts)).await
    } else {
        None
    };
    let inline_payment = code_mode_gateway::extract_inline_payment_header(&parts.headers);
    let run_id = format!("ext-{}", uuid::Uuid::new_v4());
    execute_external_fetch_with_identity(
        mcp,
        req,
        wallet_key.as_deref(),
        tier,
        bearer_jwt.as_deref(),
        inline_payment.as_deref(),
        false,
        &ip_key,
        run_id,
        ExternalFetchChannel::Rest,
    )
    .await
    .map_err(|(status, err, _charged)| (status, *err))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_external_fetch_with_identity(
    mcp: &SwarmTipsMcp,
    req: CodeExternalFetchRequest,
    wallet_key: Option<&str>,
    tier: SenderTier,
    bearer_jwt: Option<&str>,
    inline_payment_signature: Option<&str>,
    prepaid_session_verified: bool,
    ip_key: &str,
    run_id: String,
    channel: ExternalFetchChannel,
) -> ExternalFetchInternalResult {
    // 1. Strict Two-Bucket Economic Isolation (`403 bucket_mismatch` on Bucket 1)
    //    before tier/balance probing so Bucket 1 requests never trigger balance lookups.
    if let Some(ref bucket) = req.bucket {
        if !bucket.trim().eq_ignore_ascii_case(BUCKET_PREPAID_X402_USDC) {
            return Err((
                StatusCode::FORBIDDEN,
                Box::new(CodeModeQuotaError::with_recovery(
                    tier,
                    "bucket_mismatch",
                    "External egress can ONLY be paid from Prepaid USDC (`prepaid_x402_usdc`), never earned `proven_compute` (`wallet_compute_credits`)."
                        .to_string(),
                    false,
                    0,
                    None,
                    "Omit `bucket` or pass `bucket: \"prepaid_x402_usdc\"`.",
                    None,
                )),
                0,
            ));
        }
    }

    // 1a. Require an authenticated wallet (`SessionVerified`+) before stateless
    //     input validation or balance probing so unauthenticated callers always
    //     receive `403 external_egress_requires_wallet_verified` / `401`.
    if matches!(tier, SenderTier::Unproven) {
        return Err((
            StatusCode::FORBIDDEN,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "external_egress_requires_wallet_verified",
                "external_fetch requires an authenticated wallet Bearer JWT with Prepaid USDC ($0.25+) or inline PAYMENT-SIGNATURE (>=$0.01)."
                    .to_string(),
                false,
                0,
                Some("session_verified"),
                "Authenticate with a wallet JWT (`swarm auth token`) and deposit $0.25+ Prepaid USDC (`swarm credits prepaid-deposit --amount-usdc 0.25 --auto-pay --max-spend-usdc 0.25`), or pass PAYMENT-SIGNATURE for calls >= $0.01.",
                None,
            )),
            0,
        ));
    }
    let Some(wallet) = wallet_key.map(str::trim).filter(|w| !w.is_empty()) else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "wallet_auth_required",
                "Authenticated wallet Bearer JWT is required for prepaid external egress."
                    .to_string(),
                false,
                0,
                None,
                "Pass a valid Authorization: Bearer <jwt> minted via POST /auth/{challenge,verify} (or `swarm auth token`).",
                None,
            )),
            0,
        ));
    };

    // 2. Stateless pre-flight input validation BEFORE touching Bucket 2 balance,
    //    `402 payment_required`, or the egress proxy so malformed inputs (e.g.
    //    `400 forbidden_header`, `405 method_not_allowed`, invalid path/query)
    //    fail fast with the exact 4xx even for unfunded wallets.
    let provider_id = req.provider_id.trim().to_string();
    if !is_valid_external_provider_id(&provider_id) {
        return Err((
            StatusCode::BAD_REQUEST,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "invalid_provider_id",
                "provider_id must be 1..=64 chars of [a-z0-9_-]".to_string(),
                false,
                0,
                None,
                "Use an allowlisted provider_id (e.g. `brave_search`, `tavily_search`, `coingecko_simple`, `github_public_api`, `arxiv_api`).",
                None,
            )),
            0,
        ));
    }
    let method = req.method.trim().to_ascii_uppercase();
    if method != "GET" && method != "POST" {
        return Err((
            StatusCode::METHOD_NOT_ALLOWED,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "method_not_allowed",
                format!(
                    "HTTP method {:?} is not allowed (only GET or POST)",
                    req.method
                ),
                false,
                0,
                None,
                "Set `method` to \"GET\" or \"POST\" (subject to the provider's allowlist).",
                None,
            )),
            0,
        ));
    }
    let path = req.path.trim().to_string();
    if let Err(reason) = validate_external_relative_path(&path) {
        return Err((
            StatusCode::BAD_REQUEST,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "invalid_path",
                reason,
                false,
                0,
                None,
                "Pass a relative path starting with `/` (no scheme, host, traversal, query string, or fragment); pass query params in `query`.",
                None,
            )),
            0,
        ));
    }
    if req.query.len() > MAX_EXTERNAL_QUERY_PARAMS {
        return Err((
            StatusCode::BAD_REQUEST,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "too_many_query_params",
                format!("query exceeds maximum allowed {MAX_EXTERNAL_QUERY_PARAMS} parameters"),
                false,
                MAX_EXTERNAL_QUERY_PARAMS,
                None,
                format!("Reduce `query` to <= {MAX_EXTERNAL_QUERY_PARAMS} key/value entries."),
                None,
            )),
            0,
        ));
    }
    for (k, v) in &req.query {
        if k.chars().any(char::is_control) || v.chars().any(char::is_control) {
            return Err((
                StatusCode::BAD_REQUEST,
                Box::new(CodeModeQuotaError::with_recovery(
                    tier,
                    "invalid_query",
                    "query parameters must not contain control characters".to_string(),
                    false,
                    0,
                    None,
                    "Strip control characters from `query` keys and values.",
                    None,
                )),
                0,
            ));
        }
    }
    if req.headers.len() > MAX_EXTERNAL_CALLER_HEADERS {
        return Err((
            StatusCode::BAD_REQUEST,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "too_many_headers",
                format!("headers exceed maximum allowed {MAX_EXTERNAL_CALLER_HEADERS}"),
                false,
                MAX_EXTERNAL_CALLER_HEADERS,
                None,
                format!("Reduce `headers` to <= {MAX_EXTERNAL_CALLER_HEADERS} entries."),
                None,
            )),
            0,
        ));
    }
    for (name, val) in &req.headers {
        // P4-L2: Delegate directly to canonical `safe_http_fetch::is_forbidden_caller_header`.
        if safe_http_fetch::is_forbidden_caller_header(name) {
            return Err((
                StatusCode::BAD_REQUEST,
                Box::new(CodeModeQuotaError::with_recovery(
                    tier,
                    "forbidden_header",
                    format!(
                        "caller header {:?} is forbidden on external egress",
                        name.trim()
                    ),
                    false,
                    0,
                    None,
                    "Remove auth/proxy/host/internal headers (`Authorization`, `Cookie`, `Host`, `X-Forwarded-*`, `Proxy-*`, `X-Swarm-*`); provider credentials are injected by the isolated egress proxy.",
                    None,
                )),
                0,
            ));
        }
        if name.contains(['\r', '\n']) || val.contains(['\r', '\n']) {
            return Err((
                StatusCode::BAD_REQUEST,
                Box::new(CodeModeQuotaError::with_recovery(
                    tier,
                    "invalid_header",
                    "header name or value contains CR/LF characters".to_string(),
                    false,
                    0,
                    None,
                    "Remove CR/LF newline characters from `headers`.",
                    None,
                )),
                0,
            ));
        }
    }
    if let Some(ref body_val) = req.body {
        if !body_val.is_null() {
            if method == "GET" {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Box::new(CodeModeQuotaError::with_recovery(
                        tier,
                        "body_not_allowed",
                        "GET requests must not include a request body".to_string(),
                        false,
                        0,
                        None,
                        "Omit `body` for GET requests or use `method: \"POST\"` where supported.",
                        None,
                    )),
                    0,
                ));
            }
            let body_bytes = serde_json::to_vec(body_val)
                .map(|b| b.len())
                .unwrap_or(usize::MAX);
            if body_bytes > MAX_EXTERNAL_REQ_BODY_BYTES {
                return Err((
                    StatusCode::PAYLOAD_TOO_LARGE,
                    Box::new(CodeModeQuotaError::with_recovery(
                        tier,
                        "request_too_large",
                        format!(
                            "request body ({body_bytes} bytes) exceeds hard ceiling of {MAX_EXTERNAL_REQ_BODY_BYTES} bytes"
                        ),
                        false,
                        MAX_EXTERNAL_REQ_BODY_BYTES,
                        None,
                        format!("Reduce JSON `body` to <= {MAX_EXTERNAL_REQ_BODY_BYTES} bytes."),
                        None,
                    )),
                    0,
                ));
            }
        }
    }
    let max_cost_micro_usdc = req
        .max_cost_micro_usdc
        .unwrap_or(DEFAULT_EXTERNAL_CALL_MAX_MICRO_USDC);
    if max_cost_micro_usdc == 0 || max_cost_micro_usdc > HARD_MAX_EXTERNAL_CALL_COST_MICRO_USDC {
        return Err((
            StatusCode::BAD_REQUEST,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "invalid_cost_cap",
                format!(
                    "max_cost_micro_usdc must be between 1 and {HARD_MAX_EXTERNAL_CALL_COST_MICRO_USDC}"
                ),
                false,
                usize::try_from(HARD_MAX_EXTERNAL_CALL_COST_MICRO_USDC).unwrap_or(250_000),
                None,
                format!(
                    "Pass `max_cost_micro_usdc` in 1..={HARD_MAX_EXTERNAL_CALL_COST_MICRO_USDC} or omit for default ({DEFAULT_EXTERNAL_CALL_MAX_MICRO_USDC})."
                ),
                None,
            )),
            0,
        ));
    }

    let validated_idempotency_key: Option<String> = match req.idempotency_key.as_deref() {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.len() > MAX_EXTERNAL_IDEMPOTENCY_KEY_BYTES
                || trimmed.chars().any(char::is_control)
            {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Box::new(CodeModeQuotaError::with_recovery(
                        tier,
                        "invalid_request",
                        format!(
                            "idempotency_key must be 1..={MAX_EXTERNAL_IDEMPOTENCY_KEY_BYTES} non-control characters"
                        ),
                        false,
                        MAX_EXTERNAL_IDEMPOTENCY_KEY_BYTES,
                        None,
                        "Pass a non-empty printable ASCII/UTF-8 `idempotency_key` (<= 128 bytes) or omit it.",
                        None,
                    )),
                    0,
                ));
            }
            Some(trimmed.to_string())
        }
    };

    // 2.4 Pre-lookup per-wallet and per-/24 IP-subnet rate limit (`GW-1`) enforced BEFORE
    //     Step 2.5 Firestore `lookup_settled_replay` and Step 3 Prepaid balance probing so
    //     rapid random `idempotency_key` probes cannot amplify backend reads.
    mcp.code_mode_limiters()
        .check_egress_prelookup(tier, wallet, ip_key)
        .map_err(|e| (StatusCode::TOO_MANY_REQUESTS, e, 0))?;

    // 2.5 Pre-balance / pre-reserve read-only check for an already-settled durable 1P replay
    //     (`#90-H3`). Runs BEFORE Step 3 (`SessionVerified` zero-balance `402` gate) and BEFORE
    //     Step 7 reserve / inline-402 settlement so `$0` settled replays never trigger a spurious
    //     `402` on zero balance or burn a second `$0.0015` inline-402 surcharge.
    let idem_precomputed: Option<(String, String)> = if let Some(ref idem) =
        validated_idempotency_key
    {
        let doc_id =
            code_mode_idempotency::compute_external_fetch_doc_id(wallet, &provider_id, idem);
        let req_hash = code_mode_idempotency::compute_external_fetch_request_hash(
            &provider_id,
            &method,
            &path,
            &req.query,
            req.body.as_ref(),
            &req.headers,
        );
        match mcp
            .code_mode_limiters()
            .mcp_idempotency_store()
            .lookup_settled_replay::<CodeExternalFetchResponse>(
                &doc_id,
                &req_hash,
                chrono::Utc::now(),
            )
            .await
        {
            Ok(code_mode_idempotency::SettledLookupOutcome::Settled(mut cached_resp)) => {
                cached_resp.actual_cost_micro_usdc = 0;
                cached_resp.refunded_micro_usdc = 0;
                if matches!(channel, ExternalFetchChannel::Rest) {
                    let serialized_len = serde_json::to_vec(&*cached_resp)
                        .map(|b| b.len())
                        .unwrap_or(usize::MAX);
                    if serialized_len > MAX_BATCH_RESPONSE_BYTES {
                        return Err((
                            StatusCode::BAD_GATEWAY,
                            Box::new(CodeModeQuotaError::from_tier(
                                tier,
                                "egress_response_too_large",
                                "External egress response exceeded the 64 KiB REST response cap; narrow query parameters."
                                    .to_string(),
                                false,
                                MAX_BATCH_RESPONSE_BYTES,
                                None,
                            )),
                            0,
                        ));
                    }
                }
                return Ok(*cached_resp);
            }
            Ok(code_mode_idempotency::SettledLookupOutcome::Conflict) => {
                return Err((
                    StatusCode::CONFLICT,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "idempotency_conflict",
                        "idempotency_key was already used with a different external_fetch request payload."
                            .to_string(),
                        false,
                        0,
                        None,
                    )),
                    0,
                ));
            }
            Ok(code_mode_idempotency::SettledLookupOutcome::NotSettled) => Some((doc_id, req_hash)),
            Err(err_msg) => {
                tracing::error!(
                    service = "mcp-server",
                    provider_id = %provider_id,
                    error = %err_msg,
                    "durable 1P external_fetch idempotency store unavailable; failing closed"
                );
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "idempotency_store_unavailable",
                        "Idempotency store is temporarily unavailable; retry shortly.".to_string(),
                        true,
                        0,
                        Some(2),
                    )),
                    0,
                ));
            }
        }
    } else {
        None
    };

    // 3. Emit `402 payment_required` for authenticated `SessionVerified` wallets
    //    that have 0 Prepaid USDC and no inline x402 payment header, so zero-deposit
    //    callers immediately receive a machine-readable `PAYMENT-REQUIRED` challenge.
    let requested_cost_hint = max_cost_micro_usdc;
    let effective_egress_tier = match tier {
        SenderTier::Reputable => SenderTier::Reputable,
        SenderTier::WalletVerified => SenderTier::WalletVerified,
        SenderTier::SessionVerified => {
            if inline_payment_signature.is_some() {
                SenderTier::WalletVerified
            } else {
                let egress_configured = mcp.code_mode_limiters().egress_url().is_some()
                    && mcp
                        .code_mode_limiters()
                        .shillbot_internal_api_key()
                        .is_some();
                let funded = prepaid_session_verified
                    || (egress_configured
                        && has_funded_prepaid_bucket2(mcp, bearer_jwt, ip_key).await);
                if funded {
                    SenderTier::WalletVerified
                } else {
                    let prepaid_info = code_mode_gateway::fetch_cached_prepaid_info(mcp).await;
                    let pay_err = code_mode_gateway::build_payment_required_error(
                        tier,
                        requested_cost_hint,
                        0,
                        "https://mcp.swarm.tips/v1/code/external-fetch",
                        &format!("1P API call ({})", provider_id),
                        None,
                        prepaid_info.as_ref(),
                    );
                    return Err((StatusCode::PAYMENT_REQUIRED, Box::new(pay_err), 0));
                }
            }
        }
        SenderTier::Unproven => unreachable!("Unproven returned above"),
    };

    // 4. Require configured isolated egress URL & internal prepaid ledger key (fail closed,
    //    sanitized messages without leaking secret env-var names — `P4-M7`).
    let Some(egress_url) = mcp.code_mode_limiters().egress_url().map(str::to_string) else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Box::new(CodeModeQuotaError::from_tier(
                tier,
                "external_egress_unavailable",
                "External egress is not configured on this instance.".to_string(),
                true,
                0,
                Some(5),
            )),
            0,
        ));
    };
    let Some(shillbot_key) = mcp
        .code_mode_limiters()
        .shillbot_internal_api_key()
        .map(str::to_string)
    else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Box::new(CodeModeQuotaError::from_tier(
                tier,
                "prepaid_ledger_unconfigured",
                "Prepaid credit settlement is not configured on this instance.".to_string(),
                true,
                0,
                Some(5),
            )),
            0,
        ));
    };

    // 5. Per-wallet (`2` WV / funded SV, `4` Reputable) + global (`16`) concurrency permits (`P4-H6`).
    let egress_guard = mcp
        .code_mode_limiters()
        .try_acquire_external_egress(effective_egress_tier, wallet)
        .map_err(|(status, err)| (status, err, 0))?;

    // 6. Rate limit external egress per wallet + IP.
    mcp.code_mode_limiters()
        .check_external_egress(effective_egress_tier, Some(wallet), ip_key)
        .map_err(|e| (StatusCode::TOO_MANY_REQUESTS, e, 0))?;

    if inline_payment_signature.is_some() && max_cost_micro_usdc < INLINE_402_MIN_CALL_MICRO_USDC {
        return Err((
            StatusCode::BAD_REQUEST,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "inline_402_below_minimum",
                format!(
                    "Inline 402 requires max_cost_micro_usdc >= {INLINE_402_MIN_CALL_MICRO_USDC} ($0.01); got {max_cost_micro_usdc}."
                ),
                false,
                0,
                None,
                "Deposit $0.25+ Prepaid USDC (`swarm credits prepaid-deposit --amount-usdc 0.25 --auto-pay --max-spend-usdc 0.25`) for micro-calls under $0.01.",
                None,
            )),
            0,
        ));
    }

    // 6.5 Durable cross-replica idempotency claim BEFORE Prepaid reservation or inline-402
    //     settlement (`#90-H1`, `#90-H2`, `#90-H3`).
    let mut run_id = run_id;
    let mut idem_claim: Option<code_mode_idempotency::IdemClaim> = None;
    if let Some((doc_id, req_hash)) = idem_precomputed {
        let claim_nonce = uuid::Uuid::new_v4().to_string();
        match mcp
            .code_mode_limiters()
            .mcp_idempotency_store()
            .claim_or_replay::<CodeExternalFetchResponse>(
                &doc_id,
                &req_hash,
                Some(&req_hash),
                &claim_nonce,
                chrono::Utc::now(),
            )
            .await
        {
            Ok(code_mode_idempotency::IdempotencyClaimOutcome::Settled(mut cached_resp)) => {
                cached_resp.actual_cost_micro_usdc = 0;
                cached_resp.refunded_micro_usdc = 0;
                if matches!(channel, ExternalFetchChannel::Rest) {
                    let serialized_len = serde_json::to_vec(&*cached_resp)
                        .map(|b| b.len())
                        .unwrap_or(usize::MAX);
                    if serialized_len > MAX_BATCH_RESPONSE_BYTES {
                        return Err((
                            StatusCode::BAD_GATEWAY,
                            Box::new(CodeModeQuotaError::from_tier(
                                tier,
                                "egress_response_too_large",
                                "External egress response exceeded the 64 KiB REST response cap; narrow query parameters."
                                    .to_string(),
                                false,
                                MAX_BATCH_RESPONSE_BYTES,
                                None,
                            )),
                            0,
                        ));
                    }
                }
                return Ok(*cached_resp);
            }
            Ok(code_mode_idempotency::IdempotencyClaimOutcome::Conflict) => {
                return Err((
                    StatusCode::CONFLICT,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "idempotency_conflict",
                        "idempotency_key was already used with a different external_fetch request payload."
                            .to_string(),
                        false,
                        0,
                        None,
                    )),
                    0,
                ));
            }
            Ok(code_mode_idempotency::IdempotencyClaimOutcome::InFlight) => {
                return Err((
                    StatusCode::CONFLICT,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "idempotency_in_progress",
                        "An identical external_fetch call with this idempotency_key is already in progress; retry shortly."
                            .to_string(),
                        true,
                        0,
                        Some(2),
                    )),
                    0,
                ));
            }
            Ok(code_mode_idempotency::IdempotencyClaimOutcome::SettlementUnknown) => {
                return Err((
                    StatusCode::CONFLICT,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "idempotency_settlement_pending",
                        "A prior external_fetch attempt with this idempotency_key had an ambiguous settlement outcome; verify ledger state or wait for the reservation TTL before retrying."
                            .to_string(),
                        false,
                        0,
                        None,
                    )),
                    0,
                ));
            }
            Ok(code_mode_idempotency::IdempotencyClaimOutcome::Claimed { attempt }) => {
                run_id = format!("ext-idem-{}-a{attempt}", &doc_id[..24]);
                idem_claim = Some(code_mode_idempotency::IdemClaim {
                    doc_id,
                    claim_nonce,
                    request_hash: req_hash,
                });
            }
            Err(err_msg) => {
                tracing::error!(
                    service = "mcp-server",
                    provider_id = %provider_id,
                    error = %err_msg,
                    "durable 1P external_fetch idempotency store unavailable; failing closed"
                );
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "idempotency_store_unavailable",
                        "Idempotency store is temporarily unavailable; retry shortly.".to_string(),
                        true,
                        0,
                        Some(2),
                    )),
                    0,
                ));
            }
        }
    }

    // Steps 7-9 (Prepaid reserve / inline-402 settle -> internal auth -> isolated egress HTTP
    // call -> authoritative settle/refund + durable idempotency mark) execute inside a DETACHED
    // `tokio::spawn` task communicating back via `oneshot` (`P4-H4`). Dropping the caller future
    // (client disconnect, fire-and-forget JS call, or script timeout) NEVER orphans an in-flight
    // idempotency claim, cancels settlement/refund, or releases the concurrency permit early!
    let explicit_token = mcp
        .code_mode_limiters()
        .egress_internal_token()
        .map(str::to_string);
    let call_url = format!("{}/v1/egress/call", egress_url.trim_end_matches('/'));
    let mut outbound_payload = serde_json::json!({
        "provider_id": provider_id,
        "method": method,
        "path": path,
        "query": req.query,
        "body": req.body,
        "headers": req.headers,
        "max_cost_micro_usdc": max_cost_micro_usdc,
        "max_response_bytes": channel.max_response_bytes(),
        "timeout_ms": channel.upstream_timeout_ms(),
        "caller_id": wallet,
    });
    if let (Some(obj), Some(idem_key)) =
        (outbound_payload.as_object_mut(), validated_idempotency_key)
    {
        obj.insert(
            "idempotency_key".to_string(),
            serde_json::Value::String(idem_key),
        );
    }
    let mcp_task = mcp.clone();
    let wallet_owned = wallet.to_string();
    let inline_sig_owned = inline_payment_signature.map(str::to_string);
    let (tx, rx) = tokio::sync::oneshot::channel::<ExternalFetchInternalResult>();

    tokio::spawn(async move {
        let outcome = run_detached_egress_and_settlement(
            &mcp_task,
            wallet_owned,
            inline_sig_owned,
            run_id,
            egress_url,
            call_url,
            provider_id,
            outbound_payload,
            explicit_token,
            shillbot_key,
            max_cost_micro_usdc,
            tier,
            channel,
            idem_claim,
        )
        .await;
        // Release per-wallet & global concurrency permits deterministically before waking caller.
        drop(egress_guard);
        let _ = tx.send(outcome);
    });

    match rx.await {
        Ok(outcome) => outcome,
        Err(_) => {
            tracing::error!(
                service = "mcp-server",
                "detached external_fetch settlement task terminated before sending response"
            );
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Box::new(CodeModeQuotaError::from_tier(
                    tier,
                    "egress_internal_error",
                    "External egress execution terminated unexpectedly.".to_string(),
                    true,
                    0,
                    Some(2),
                )),
                max_cost_micro_usdc,
            ))
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_detached_egress_and_settlement(
    mcp: &SwarmTipsMcp,
    wallet: String,
    inline_payment_signature: Option<String>,
    run_id: String,
    egress_url: String,
    call_url: String,
    provider_id: String,
    outbound_payload: serde_json::Value,
    explicit_token: Option<String>,
    shillbot_key: String,
    max_cost_micro_usdc: u64,
    tier: SenderTier,
    channel: ExternalFetchChannel,
    idem_claim: Option<code_mode_idempotency::IdemClaim>,
) -> ExternalFetchInternalResult {
    let abort_claim = |mcp_ref: &SwarmTipsMcp, claim: &Option<code_mode_idempotency::IdemClaim>| {
        let store = Arc::clone(mcp_ref.code_mode_limiters().mcp_idempotency_store());
        let claim = claim.clone();
        async move {
            if let Some(c) = claim {
                store.mark_aborted(&c.doc_id, &c.claim_nonce).await;
            }
        }
    };
    let mark_unknown = |mcp_ref: &SwarmTipsMcp,
                        claim: &Option<code_mode_idempotency::IdemClaim>| {
        let store = Arc::clone(mcp_ref.code_mode_limiters().mcp_idempotency_store());
        let claim = claim.clone();
        async move {
            if let Some(c) = claim {
                store
                    .mark_settlement_unknown(&c.doc_id, &c.claim_nonce)
                    .await;
            }
        }
    };
    let finalize_after_refund = |mcp_ref: &SwarmTipsMcp,
                                 claim: &Option<code_mode_idempotency::IdemClaim>,
                                 refunded_confirmed: bool| {
        let store = Arc::clone(mcp_ref.code_mode_limiters().mcp_idempotency_store());
        let claim = claim.clone();
        async move {
            if let Some(c) = claim {
                if refunded_confirmed {
                    store.mark_aborted(&c.doc_id, &c.claim_nonce).await;
                } else {
                    store
                        .mark_settlement_unknown(&c.doc_id, &c.claim_nonce)
                        .await;
                }
            }
        }
    };

    // 7. Atomically reserve Prepaid USDC (or settle stateless inline HTTP 402 for >=$0.01 + $0.0015)
    //    BEFORE sending any outbound traffic.
    let is_inline_402 = inline_payment_signature.is_some();
    let mut inline_explorer_url: Option<String> = None;
    let reservation: crate::proxy::PrepaidReservationReceipt = if let Some(sig) =
        inline_payment_signature
    {
        let inline_req = crate::proxy::PrepaidInline402ReserveRequest {
            wallet: wallet.clone(),
            payment_signature: sig,
            call_price_micro_usdc: max_cost_micro_usdc,
            tool_id: format!("external:{provider_id}"),
            run_id,
            ttl_secs: Some(EXTERNAL_RESERVATION_TTL_SECS),
            bucket: Some(BUCKET_PREPAID_X402_USDC.to_string()),
        };
        let r = match mcp
            .orchestrator()
            .settle_inline_402_and_reserve(&shillbot_key, &inline_req)
            .await
        {
            Ok(r) => r,
            Err(err) => {
                if (400..500).contains(&err.status) {
                    abort_claim(mcp, &idem_claim).await;
                } else {
                    mark_unknown(mcp, &idem_claim).await;
                }
                let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::BAD_GATEWAY);
                return Err((
                        status,
                        Box::new(CodeModeQuotaError::with_recovery(
                            tier,
                            &err.code,
                            err.message,
                            err.retryable,
                            0,
                            None,
                            "Ensure PAYMENT-SIGNATURE matches exact amount (max_cost_micro_usdc + 1500) and the chain bound to your wallet JWT.",
                            err.retryable.then_some(2),
                        )),
                        0,
                    ));
            }
        };
        inline_explorer_url = r.explorer_url;
        crate::proxy::PrepaidReservationReceipt {
            reservation_id: r.reservation_id,
            wallet: r.wallet,
            tool_id: r.tool_id,
            run_id: r.run_id,
            max_micro_usdc: r.max_micro_usdc,
            idempotent_replay: r.idempotent_replay,
            available_micro_usdc: r.available_micro_usdc,
            reserved_micro_usdc: r.reserved_micro_usdc,
        }
    } else {
        let reserve_req = crate::proxy::PrepaidReserveRequest {
            wallet: wallet.clone(),
            max_micro_usdc: max_cost_micro_usdc,
            tool_id: format!("external:{provider_id}"),
            run_id,
            ttl_secs: Some(EXTERNAL_RESERVATION_TTL_SECS),
            bucket: Some(BUCKET_PREPAID_X402_USDC.to_string()),
        };
        match mcp
            .orchestrator()
            .reserve_prepaid_credit(&shillbot_key, &reserve_req)
            .await
        {
            Ok(res) => res,
            Err(err) => {
                if (400..500).contains(&err.status) {
                    abort_claim(mcp, &idem_claim).await;
                } else {
                    mark_unknown(mcp, &idem_claim).await;
                }
                let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::BAD_GATEWAY);
                let retry_after = err.retryable.then_some(2);
                if status == StatusCode::PAYMENT_REQUIRED
                    || err.code == "insufficient_prepaid_credits"
                {
                    let prepaid_info = code_mode_gateway::fetch_cached_prepaid_info(mcp).await;
                    let pay_err = code_mode_gateway::build_payment_required_error(
                        tier,
                        max_cost_micro_usdc,
                        0,
                        "https://mcp.swarm.tips/v1/code/external-fetch",
                        &format!("1P API call ({provider_id})"),
                        None,
                        prepaid_info.as_ref(),
                    );
                    return Err((StatusCode::PAYMENT_REQUIRED, Box::new(pay_err), 0));
                }
                let quota_err = if err.code == "bucket_mismatch" {
                    CodeModeQuotaError::with_recovery(
                        tier,
                        &err.code,
                        err.message,
                        false,
                        0,
                        None,
                        "Omit `bucket` or pass `bucket: \"prepaid_x402_usdc\"`.",
                        None,
                    )
                } else {
                    CodeModeQuotaError::from_tier(
                        tier,
                        &err.code,
                        err.message,
                        err.retryable,
                        0,
                        retry_after,
                    )
                };
                return Err((status, Box::new(quota_err), 0));
            }
        }
    };

    if let Some(ref claim) = idem_claim {
        if let Err(err_msg) = mcp
            .code_mode_limiters()
            .mcp_idempotency_store()
            .record_reservation(
                &claim.doc_id,
                &claim.claim_nonce,
                &claim.request_hash,
                &reservation.reservation_id,
            )
            .await
        {
            tracing::error!(
                service = "mcp-server",
                doc_id = %claim.doc_id,
                reservation_id = %reservation.reservation_id,
                error = %err_msg,
                "failed to persist active_reservation_id on 1P idempotency claim; refunding before dispatch"
            );
            let refunded =
                refund_prepaid_with_retry(mcp, &shillbot_key, &reservation.reservation_id).await;
            finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
            let mut qerr = CodeModeQuotaError::from_tier(
                tier,
                "idempotency_store_unavailable",
                "Idempotency store unavailable before dispatch ($0 charged; reservation refunded)."
                    .to_string(),
                true,
                0,
                Some(2),
            );
            code_mode_gateway::attach_refund_proof(
                &mut qerr,
                is_inline_402,
                max_cost_micro_usdc,
                refunded,
                inline_explorer_url.as_deref(),
            );
            return Err((StatusCode::SERVICE_UNAVAILABLE, Box::new(qerr), 0));
        }
    }

    // 7-8. Resolve internal egress service authentication (X-Egress-Token OR Cloud Run IAM OIDC)
    // and invoke isolated `mcp-external-egress` (`POST /v1/egress/call`) with single OIDC retry
    // on `401` or non-JSON GFE `403` (`P4-M6`). Caller user JWTs NEVER cross into egress.
    let mut attempt: u8 = 0;
    let (egress_status, raw_bytes) = loop {
        let oidc_token = if explicit_token.is_none() {
            match mcp
                .code_mode_limiters()
                .egress_oidc_token(&egress_url)
                .await
            {
                Ok(tok) => tok,
                Err(msg) => {
                    tracing::warn!(
                        service = "mcp-server",
                        provider_id = %provider_id,
                        error = %msg,
                        "external egress OIDC token acquisition failed"
                    );
                    let refunded =
                        refund_prepaid_with_retry(mcp, &shillbot_key, &reservation.reservation_id)
                            .await;
                    finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
                    let mut qerr = CodeModeQuotaError::from_tier(
                        tier,
                        "egress_auth_unavailable",
                        "External egress authentication is temporarily unavailable (reservation refunded)."
                            .to_string(),
                        true,
                        0,
                        Some(2),
                    );
                    code_mode_gateway::attach_refund_proof(
                        &mut qerr,
                        is_inline_402,
                        max_cost_micro_usdc,
                        refunded,
                        inline_explorer_url.as_deref(),
                    );
                    return Err((StatusCode::SERVICE_UNAVAILABLE, Box::new(qerr), 0));
                }
            }
        } else {
            None
        };
        let using_oidc = explicit_token.is_none() && oidc_token.is_some();

        let mut http_req = mcp
            .code_mode_limiters()
            .egress_http_client()
            .post(&call_url)
            .timeout(channel.egress_timeout())
            .json(&outbound_payload);
        if let Some(ref tok) = explicit_token {
            http_req = http_req.header("X-Egress-Token", tok.as_str());
        } else if let Some(ref oidc) = oidc_token {
            http_req = http_req.bearer_auth(oidc);
        }

        let egress_resp = match http_req.send().await {
            Ok(resp) => resp,
            Err(err) => {
                tracing::warn!(
                    service = "mcp-server",
                    provider_id = %provider_id,
                    is_connect = err.is_connect(),
                    is_timeout = err.is_timeout(),
                    error = %err,
                    "external egress HTTP request failed"
                );
                // P4-H5: ONLY refund on connection failure before reaching egress (`is_connect()`).
                // Timeouts and mid-flight resets may have already dispatched paid provider I/O ->
                // fail-safe settle max_cost_micro_usdc.
                if err.is_connect() {
                    let refunded =
                        refund_prepaid_with_retry(mcp, &shillbot_key, &reservation.reservation_id)
                            .await;
                    finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
                    let mut qerr = CodeModeQuotaError::from_tier(
                        tier,
                        "egress_unreachable",
                        "External egress service is temporarily unreachable (reservation refunded)."
                            .to_string(),
                        true,
                        0,
                        Some(2),
                    );
                    code_mode_gateway::attach_refund_proof(
                        &mut qerr,
                        is_inline_402,
                        max_cost_micro_usdc,
                        refunded,
                        inline_explorer_url.as_deref(),
                    );
                    return Err((StatusCode::BAD_GATEWAY, Box::new(qerr), 0));
                }
                settle_prepaid_fail_safe_logged(
                    mcp,
                    &shillbot_key,
                    &reservation.reservation_id,
                    max_cost_micro_usdc,
                    "transport_failure_after_dispatch",
                )
                .await;
                mark_unknown(mcp, &idem_claim).await;
                let (status, code, msg, retryable) = if err.is_timeout() {
                    (
                        StatusCode::GATEWAY_TIMEOUT,
                        "egress_timeout",
                        "External egress request timed out after dispatch.",
                        false,
                    )
                } else {
                    (
                        StatusCode::BAD_GATEWAY,
                        "egress_transport_error",
                        "External egress request failed after dispatch.",
                        false,
                    )
                };
                return Err((
                    status,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        code,
                        msg.to_string(),
                        retryable,
                        0,
                        None,
                    )),
                    max_cost_micro_usdc,
                ));
            }
        };

        let status = egress_resp.status();
        let bytes = match crate::read_response_bytes_capped(
            egress_resp,
            MAX_EXTERNAL_EGRESS_RESPONSE_ENVELOPE_BYTES,
        )
        .await
        {
            Ok(b) => b,
            Err(err) => {
                tracing::warn!(
                    service = "mcp-server",
                    provider_id = %provider_id,
                    status = status.as_u16(),
                    error = %err,
                    "external egress response exceeded envelope cap or failed body read"
                );
                if status == StatusCode::UNAUTHORIZED {
                    if should_retry_egress_oidc(attempt, using_oidc, status, false) {
                        mcp.code_mode_limiters()
                            .evict_oidc_token_for_endpoint(&egress_url)
                            .await;
                        attempt = 1;
                        continue;
                    }
                    let refunded =
                        refund_prepaid_with_retry(mcp, &shillbot_key, &reservation.reservation_id)
                            .await;
                    finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
                    let mut qerr = CodeModeQuotaError::from_tier(
                        tier,
                        "egress_auth_failed",
                        "External egress service authentication failed (reservation refunded)."
                            .to_string(),
                        true,
                        0,
                        Some(2),
                    );
                    code_mode_gateway::attach_refund_proof(
                        &mut qerr,
                        is_inline_402,
                        max_cost_micro_usdc,
                        refunded,
                        inline_explorer_url.as_deref(),
                    );
                    return Err((StatusCode::SERVICE_UNAVAILABLE, Box::new(qerr), 0));
                }
                // P4-H5: Capped body read failure on 2xx or non-401 response -> upstream may have
                // already dispatched -> fail-safe settle max_cost_micro_usdc.
                settle_prepaid_fail_safe_logged(
                    mcp,
                    &shillbot_key,
                    &reservation.reservation_id,
                    max_cost_micro_usdc,
                    "oversized_response_after_dispatch",
                )
                .await;
                mark_unknown(mcp, &idem_claim).await;
                return Err((
                    StatusCode::BAD_GATEWAY,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "egress_response_too_large",
                        "External egress response exceeded maximum allowed size.".to_string(),
                        false,
                        MAX_EXTERNAL_EGRESS_RESPONSE_ENVELOPE_BYTES,
                        None,
                    )),
                    max_cost_micro_usdc,
                ));
            }
        };

        let body_is_json = serde_json::from_slice::<serde_json::Value>(&bytes).is_ok();
        if should_retry_egress_oidc(attempt, using_oidc, status, body_is_json) {
            tracing::warn!(
                service = "mcp-server",
                provider_id = %provider_id,
                status = status.as_u16(),
                "evicting egress OIDC audience token and retrying once after internal auth failure"
            );
            mcp.code_mode_limiters()
                .evict_oidc_token_for_endpoint(&egress_url)
                .await;
            attempt = 1;
            continue;
        }

        break (status, bytes);
    };

    if !egress_status.is_success() {
        let parsed = serde_json::from_slice::<serde_json::Value>(&raw_bytes).ok();
        let upstream_dispatched = parsed
            .as_ref()
            .and_then(|v| v.get("upstream_dispatched"))
            .and_then(|v| v.as_bool());
        let error_actual_cost = parsed
            .as_ref()
            .and_then(|v| v.get("actual_cost_micro_usdc"))
            .and_then(|v| v.as_u64());
        let is_non_json_gfe_403 = egress_status == StatusCode::FORBIDDEN && parsed.is_none();

        // P4-H5 / Track 1D Bug #1:
        // 1. Check `error_actual_cost == Some(0)` FIRST (before `upstream_dispatched == Some(true)`)
        //    so non-billed upstream `401/403/429/5xx` errors and open circuit breakers refund 100%
        //    instead of settling `max_cost_micro_usdc`!
        // 2. Otherwise refund when `upstream_dispatched == Some(false)` (or Cloud Run GFE/auth
        //    rejected with 401 / non-JSON 403 before dispatch).
        // 3. Otherwise (dispatched with non-zero/absent cost, or unknown 502/504) SETTLE!
        let should_refund = if error_actual_cost == Some(0) {
            true
        } else {
            match upstream_dispatched {
                Some(false) => true,
                Some(true) => false,
                None => egress_status == StatusCode::UNAUTHORIZED || is_non_json_gfe_403,
            }
        };

        let (charged, refunded_avail) = if should_refund {
            let avail =
                refund_prepaid_with_retry(mcp, &shillbot_key, &reservation.reservation_id).await;
            finalize_after_refund(mcp, &idem_claim, avail.is_some()).await;
            (0, avail)
        } else {
            let settle_cost = error_actual_cost
                .unwrap_or(max_cost_micro_usdc)
                .min(max_cost_micro_usdc);
            settle_prepaid_fail_safe_logged(
                mcp,
                &shillbot_key,
                &reservation.reservation_id,
                settle_cost,
                "upstream_error_after_dispatch",
            )
            .await;
            mark_unknown(mcp, &idem_claim).await;
            (settle_cost, None)
        };

        // P4-M6: NEVER relay internal egress 401 (or non-JSON GFE 403) as HTTP 401/403
        // so `@swarm-tips/client` never falsely invalidates the caller's user Bearer JWT!
        if egress_status == StatusCode::UNAUTHORIZED || is_non_json_gfe_403 {
            tracing::error!(
                service = "mcp-server",
                provider_id = %provider_id,
                egress_status = egress_status.as_u16(),
                "external egress internal authentication failed"
            );
            let mut qerr = CodeModeQuotaError::from_tier(
                tier,
                "egress_auth_failed",
                if should_refund {
                    "External egress service authentication failed (reservation refunded)."
                        .to_string()
                } else {
                    "External egress service authentication failed.".to_string()
                },
                true,
                0,
                Some(2),
            );
            if should_refund {
                code_mode_gateway::attach_refund_proof(
                    &mut qerr,
                    is_inline_402,
                    max_cost_micro_usdc,
                    refunded_avail,
                    inline_explorer_url.as_deref(),
                );
            }
            return Err((StatusCode::SERVICE_UNAVAILABLE, Box::new(qerr), charged));
        }

        let code = parsed
            .as_ref()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("egress_failed")
            .to_string();
        let raw_msg = parsed
            .as_ref()
            .and_then(|v| v.get("message").and_then(|m| m.as_str()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("");
        tracing::warn!(
            service = "mcp-server",
            provider_id = %provider_id,
            egress_status = egress_status.as_u16(),
            code = %code,
            upstream_dispatched = ?upstream_dispatched,
            charged_micro_usdc = charged,
            raw_message = %raw_msg,
            "external egress returned non-success status"
        );
        let retryable = parsed
            .as_ref()
            .and_then(|v| v.get("retryable").and_then(|r| r.as_bool()))
            .unwrap_or(egress_status.is_server_error());
        let message = sanitized_egress_error_message(&code, egress_status, should_refund);
        let mut qerr = CodeModeQuotaError::from_tier(
            tier,
            &code,
            message,
            retryable,
            0,
            retryable.then_some(2),
        );
        if should_refund {
            code_mode_gateway::attach_refund_proof(
                &mut qerr,
                is_inline_402,
                max_cost_micro_usdc,
                refunded_avail,
                inline_explorer_url.as_deref(),
            );
        }
        return Err((egress_status, Box::new(qerr), charged));
    }

    let upstream: EgressUpstreamResponse = match serde_json::from_slice(&raw_bytes) {
        Ok(v) => v,
        Err(err) => {
            tracing::warn!(
                service = "mcp-server",
                provider_id = %provider_id,
                error = %err,
                "invalid JSON returned by external egress proxy after 2xx response"
            );
            // P4-H5: 2xx response means upstream ALREADY dispatched -> fail-safe settle max_cost.
            settle_prepaid_fail_safe_logged(
                mcp,
                &shillbot_key,
                &reservation.reservation_id,
                max_cost_micro_usdc,
                "invalid_json_after_dispatch",
            )
            .await;
            mark_unknown(mcp, &idem_claim).await;
            return Err((
                StatusCode::BAD_GATEWAY,
                Box::new(CodeModeQuotaError::from_tier(
                    tier,
                    "egress_invalid_response",
                    "External egress proxy returned an invalid response.".to_string(),
                    false,
                    0,
                    None,
                )),
                max_cost_micro_usdc,
            ));
        }
    };

    // `#90-H2` for 1P `external_fetch`:
    // - If `idem_claim.is_some()`: Step 2.5 / Step 6.5 ALREADY served any durably `Settled`
    //   replay for `$0`. Reaching here with `upstream.idempotent_replay == true` means a prior
    //   unsettled attempt cached in egress RAM before failing/refunding on the gateway — we
    //   MUST settle ONCE using `original_cost_micro_usdc.unwrap_or(max_cost).min(max_cost)`
    //   and persist `Settled` so paid provider output is never delivered for `$0.00`!
    // - If `idem_claim.is_none()` (no durable idempotency key): preserve `$0` defense-in-depth
    //   refund short-circuit BEFORE `cost_overrun` / settlement.
    let actual_cost = if upstream.idempotent_replay {
        if idem_claim.is_none() {
            let refunded_avail =
                refund_prepaid_with_retry(mcp, &shillbot_key, &reservation.reservation_id).await;
            let refunded_micro = if refunded_avail.is_some() {
                reservation.max_micro_usdc
            } else {
                0
            };
            let response = CodeExternalFetchResponse {
                ok: true,
                provider_id: upstream.provider_id,
                status: upstream.status,
                body: upstream.body,
                bytes_read: upstream.bytes_read,
                latency_ms: upstream.latency_ms,
                reservation_id: reservation.reservation_id,
                reserved_micro_usdc: reservation.max_micro_usdc,
                actual_cost_micro_usdc: 0,
                refunded_micro_usdc: refunded_micro,
                available_micro_usdc: refunded_avail.unwrap_or(0),
                bucket: BUCKET_PREPAID_X402_USDC.to_string(),
                caller_tier: quota_for_tier(tier).tier.to_string(),
                untrusted_data: true,
            };
            if matches!(channel, ExternalFetchChannel::Rest) {
                let serialized_len = serde_json::to_vec(&response)
                    .map(|b| b.len())
                    .unwrap_or(usize::MAX);
                if serialized_len > MAX_BATCH_RESPONSE_BYTES {
                    let mut qerr = CodeModeQuotaError::from_tier(
                        tier,
                        "egress_response_too_large",
                        "External egress response exceeded the 64 KiB REST response cap; narrow query parameters."
                            .to_string(),
                        false,
                        MAX_BATCH_RESPONSE_BYTES,
                        None,
                    );
                    code_mode_gateway::attach_refund_proof(
                        &mut qerr,
                        is_inline_402,
                        max_cost_micro_usdc,
                        refunded_avail,
                        inline_explorer_url.as_deref(),
                    );
                    return Err((StatusCode::BAD_GATEWAY, Box::new(qerr), 0));
                }
            }
            return Ok(response);
        }
        match upstream.original_cost_micro_usdc {
            Some(orig) if orig > max_cost_micro_usdc => {
                let refunded =
                    refund_prepaid_with_retry(mcp, &shillbot_key, &reservation.reservation_id)
                        .await;
                finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
                let mut qerr = CodeModeQuotaError::with_recovery(
                    tier,
                    "cost_limit_exceeded",
                    format!(
                        "Unsettled 1P egress replay original cost ({orig} micro-USDC) exceeds max_cost_micro_usdc ({max_cost_micro_usdc}); reservation refunded."
                    ),
                    false,
                    usize::try_from(max_cost_micro_usdc).unwrap_or(usize::MAX),
                    None,
                    format!("Increase max_cost_micro_usdc to at least {orig} and retry."),
                    None,
                );
                code_mode_gateway::attach_refund_proof(
                    &mut qerr,
                    is_inline_402,
                    max_cost_micro_usdc,
                    refunded,
                    inline_explorer_url.as_deref(),
                );
                return Err((StatusCode::PAYMENT_REQUIRED, Box::new(qerr), 0));
            }
            Some(orig) if orig > 0 => orig,
            _ => max_cost_micro_usdc,
        }
    } else {
        // P4-M8: Fail closed on cost overrun (NEVER silently clamp & return 200 with falsified receipt!).
        if upstream.actual_cost_micro_usdc > max_cost_micro_usdc {
            tracing::error!(
                service = "mcp-server",
                provider_id = %upstream.provider_id,
                reservation_id = %reservation.reservation_id,
                actual_cost_micro_usdc = upstream.actual_cost_micro_usdc,
                max_cost_micro_usdc,
                "external egress reported actual_cost_micro_usdc exceeding reserved max_cost_micro_usdc"
            );
            settle_prepaid_fail_safe_logged(
                mcp,
                &shillbot_key,
                &reservation.reservation_id,
                max_cost_micro_usdc,
                "cost_overrun_after_dispatch",
            )
            .await;
            mark_unknown(mcp, &idem_claim).await;
            return Err((
                StatusCode::BAD_GATEWAY,
                Box::new(CodeModeQuotaError::from_tier(
                    tier,
                    "cost_overrun",
                    "External provider cost exceeded reserved per-call maximum; reserved maximum was settled."
                        .to_string(),
                    false,
                    usize::try_from(max_cost_micro_usdc).unwrap_or(usize::MAX),
                    None,
                )),
                max_cost_micro_usdc,
            ));
        }
        upstream.actual_cost_micro_usdc
    };

    // MCP-10: Enforce strict `<= 64 KiB` serialized response cap on REST `POST /v1/code/external-fetch`
    // BEFORE settling prepaid credits (using `RawValue` directly with zero float-expansion re-serialization),
    // refunding $0 as a provider/oversize fault if exceeded.
    if matches!(channel, ExternalFetchChannel::Rest) {
        let preview_response = CodeExternalFetchResponse {
            ok: true,
            provider_id: upstream.provider_id.clone(),
            status: upstream.status,
            body: upstream.body.clone(),
            bytes_read: upstream.bytes_read,
            latency_ms: upstream.latency_ms,
            reservation_id: reservation.reservation_id.clone(),
            reserved_micro_usdc: max_cost_micro_usdc,
            actual_cost_micro_usdc: actual_cost,
            refunded_micro_usdc: max_cost_micro_usdc.saturating_sub(actual_cost),
            available_micro_usdc: u64::MAX,
            bucket: BUCKET_PREPAID_X402_USDC.to_string(),
            caller_tier: quota_for_tier(tier).tier.to_string(),
            untrusted_data: true,
        };
        let serialized_len = serde_json::to_vec(&preview_response)
            .map(|b| b.len())
            .unwrap_or(usize::MAX);
        if serialized_len > MAX_BATCH_RESPONSE_BYTES {
            let refunded =
                refund_prepaid_with_retry(mcp, &shillbot_key, &reservation.reservation_id).await;
            finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
            tracing::warn!(
                service = "mcp-server",
                provider_id = %upstream.provider_id,
                reservation_id = %reservation.reservation_id,
                serialized_len,
                cap = MAX_BATCH_RESPONSE_BYTES,
                "REST external_fetch serialized response exceeded 64 KiB cap before settlement; refunded $0"
            );
            let mut qerr = CodeModeQuotaError::from_tier(
                tier,
                "egress_response_too_large",
                "External egress response exceeded the 64 KiB REST response cap; reservation refunded ($0 charged). Narrow query parameters."
                    .to_string(),
                false,
                MAX_BATCH_RESPONSE_BYTES,
                None,
            );
            code_mode_gateway::attach_refund_proof(
                &mut qerr,
                is_inline_402,
                max_cost_micro_usdc,
                refunded,
                inline_explorer_url.as_deref(),
            );
            return Err((StatusCode::BAD_GATEWAY, Box::new(qerr), 0));
        }
    }

    // 9. Atomically settle exact actual cost (`<= max_cost_micro_usdc`) and refund unused reserve.
    let settlement = match settle_prepaid_with_retry(
        mcp,
        &shillbot_key,
        &reservation.reservation_id,
        actual_cost,
        "normal_settlement",
        None,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(err) => {
            // NEVER call `mark_aborted` after settlement failure — ledger state is ambiguous!
            mark_unknown(mcp, &idem_claim).await;
            let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::BAD_GATEWAY);
            return Err((
                status,
                Box::new(CodeModeQuotaError::from_tier(
                    tier,
                    &err.code,
                    "External call completed but prepaid credit settlement failed.".to_string(),
                    err.retryable,
                    0,
                    err.retryable.then_some(2),
                )),
                actual_cost,
            ));
        }
    };

    let response = CodeExternalFetchResponse {
        ok: true,
        provider_id: upstream.provider_id,
        status: upstream.status,
        body: upstream.body,
        bytes_read: upstream.bytes_read,
        latency_ms: upstream.latency_ms,
        reservation_id: settlement.reservation_id,
        reserved_micro_usdc: settlement.max_micro_usdc,
        actual_cost_micro_usdc: settlement.actual_micro_usdc,
        refunded_micro_usdc: settlement.refunded_micro_usdc,
        available_micro_usdc: settlement.available_micro_usdc,
        bucket: BUCKET_PREPAID_X402_USDC.to_string(),
        caller_tier: quota_for_tier(tier).tier.to_string(),
        untrusted_data: true,
    };

    if let Some(ref claim) = idem_claim {
        let replay_cached =
            code_mode_idempotency::normalize_external_fetch_replay_response(&response);
        if mcp
            .code_mode_limiters()
            .mcp_idempotency_store()
            .mark_settled_with_retry(
                &claim.doc_id,
                &claim.claim_nonce,
                &claim.request_hash,
                &replay_cached,
                chrono::Utc::now(),
            )
            .await
            .is_err()
        {
            mark_unknown(mcp, &idem_claim).await;
        }
    }

    Ok(response)
}

/// Perform a metered allowlisted external API call
///
/// Proxies a declarative allowlisted external API request (`brave_search`, `tavily_search`, `coingecko_simple`, `github_public_api`, `arxiv_api`) through the isolated egress proxy, billed strictly from Bucket 2 `prepaid_x402_usdc` credits (`session_verified`+ once funded, or stateless inline x402 `402`).
#[utoipa::path(
    post,
    path = "/v1/code/external-fetch",
    operation_id = "code_external_fetch",
    tag = "code-mode",
    security(("bearer_jwt" = [])),
    request_body = CodeExternalFetchRequest,
    responses(
        (status = 200, description = "Isolated metered external provider response with Bucket 2 settlement receipt and untrusted_data: true", body = CodeExternalFetchResponse),
        (status = 400, description = "Invalid provider, path, header, or request body", body = CodeModeQuotaError),
        (status = 402, description = "Insufficient Bucket 2 prepaid x402 USDC balance or cost limit exceeded", body = CodeModeQuotaError),
        (status = 403, description = "Requires wallet_verified+, bucket_mismatch (Bucket 1 rejected), or SSRF/egress policy blocked", body = CodeModeQuotaError),
        (status = 404, description = "Unknown declarative external provider", body = CodeModeQuotaError),
        (status = 413, description = "Request body exceeds 64 KiB cap", body = CodeModeQuotaError),
        (status = 429, description = "External egress rate limit exceeded", body = CodeModeQuotaError),
        (status = 502, description = "Upstream external provider error or oversized response (reservation refunded)", body = CodeModeQuotaError),
        (status = 503, description = "External egress proxy or prepaid ledger unavailable", body = CodeModeQuotaError),
    )
)]
pub async fn code_external_fetch_http(
    State(state): State<CodeHttpState>,
    req: axum::extract::Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let surface = surface_from_headers(&parts.headers, &parts.uri);
    let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&state.shared), surface);
    let (wallet_key, tier, ip_key) = resolve_caller_identity_and_tier(&mcp, Some(&parts)).await;
    if matches!(tier, SenderTier::Unproven) {
        return CodeModeQuotaError::with_recovery(
            tier,
            "external_egress_requires_wallet_verified",
            "external_fetch requires an authenticated wallet Bearer JWT with Prepaid USDC ($0.25+) or inline PAYMENT-SIGNATURE (>=$0.01)."
                .to_string(),
            false,
            0,
            Some("session_verified"),
            "Authenticate with a wallet JWT (`swarm auth token`) and deposit $0.25+ Prepaid USDC (`swarm credits prepaid-deposit --amount-usdc 0.25 --auto-pay --max-spend-usdc 0.25`), or pass PAYMENT-SIGNATURE for calls >= $0.01.",
            None,
        )
        .into_http_response(StatusCode::FORBIDDEN);
    }

    let bytes = match axum::body::to_bytes(body, 131_072).await {
        Ok(b) => b,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(serde_json::json!({
                    "error": "payload_too_large",
                    "message": "request body exceeds 128 KiB envelope limit"
                })),
            )
                .into_response();
        }
    };
    let payload: CodeExternalFetchRequest = match serde_json::from_slice(&bytes) {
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

    let bearer_jwt = if tier == SenderTier::SessionVerified {
        mcp.resolve_verified_bearer_jwt(Some(&parts)).await
    } else {
        None
    };
    let inline_payment = code_mode_gateway::extract_inline_payment_header(&parts.headers);
    let run_id = format!("ext-{}", uuid::Uuid::new_v4());
    match execute_external_fetch_with_identity(
        &mcp,
        payload,
        wallet_key.as_deref(),
        tier,
        bearer_jwt.as_deref(),
        inline_payment.as_deref(),
        false,
        &ip_key,
        run_id,
        ExternalFetchChannel::Rest,
    )
    .await
    {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err((status, err, _charged)) => err.into_http_response(status),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reputation_cache_epoch_test_lock() -> &'static tokio::sync::Mutex<()> {
        static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
    }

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
                execute_allow_safe_earn_mutations: false,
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
                execute_allow_safe_earn_mutations: true,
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
                execute_allow_safe_earn_mutations: true,
                execute_max_tool_calls: 15,
                execute_per_min: 20,
                execute_priority_slot: false,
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
                execute_allow_safe_earn_mutations: true,
                execute_max_tool_calls: 15,
                execute_per_min: 30,
                execute_priority_slot: true,
                max_concurrent_subcalls: 2,
                max_reputation_rpc_subcalls: 3,
            }
        );
    }

    #[test]
    fn code_mode_tools_list_is_strictly_three_tools_and_under_6kb() {
        let tools = code_mode_tools();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        assert_eq!(names, vec!["search_tools", "batch_read", "execute_code"]);
        let serialized = serde_json::to_string(&tools).expect("serialize");
        assert!(
            serialized.len() < 6_144,
            "/mcp/code tools/list must stay < 6 KB, got {} bytes",
            serialized.len()
        );
        for tool in &tools {
            let expected_ro = tool.name.as_ref() != "execute_code";
            assert_eq!(
                tool.annotations.as_ref().and_then(|a| a.read_only_hint),
                Some(expected_ro),
                "read_only_hint mismatch on {}",
                tool.name
            );
            assert_eq!(
                tool.annotations.as_ref().and_then(|a| a.destructive_hint),
                Some(false),
                "destructive_hint must be false on {}",
                tool.name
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
            solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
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
            inbox: Arc::clone(&inbox),
            comms: Arc::clone(&comms),
            networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
                Arc::clone(&inbox),
                Arc::clone(&comms),
                Arc::clone(comms.hub()),
            )),
            inbox_seed_wallets: HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some("code-mode-test-jwt-secret-0123456789abcdef".into()),
            code_mode_limiters: Arc::new(CodeModeRateLimiters::new()),
            is_non_prod_staging: false,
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
        let _epoch_guard = reputation_cache_epoch_test_lock().lock().await;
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

    async fn spawn_real_wasm_sandbox() -> (
        String,
        Arc<std::sync::Mutex<Vec<Option<String>>>>,
        tokio::task::JoinHandle<()>,
    ) {
        use axum::http::header::AUTHORIZATION;
        use axum::middleware::{self, Next};
        use mcp_code_sandbox::engine::SandboxEngine;
        use mcp_code_sandbox::server::{
            build_router, AppState, SandboxAuthPolicy, DEFAULT_MAX_CONCURRENT_RUNS,
        };

        let engine = SandboxEngine::new().expect("wasmtime QuickJS-NG engine must init");
        let state = AppState::new(engine, DEFAULT_MAX_CONCURRENT_RUNS)
            .with_auth_policy(SandboxAuthPolicy::Disabled);
        let captured_auth: Arc<std::sync::Mutex<Vec<Option<String>>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let cap_clone = Arc::clone(&captured_auth);

        let app = build_router(state).layer(middleware::from_fn(
            move |req: axum::extract::Request, next: Next| {
                let cap_clone = Arc::clone(&cap_clone);
                async move {
                    let auth = req
                        .headers()
                        .get(AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .map(ToOwned::to_owned);
                    cap_clone.lock().unwrap().push(auth);
                    next.run(req).await
                }
            },
        ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback sandbox");
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), captured_auth, handle)
    }

    fn test_mcp_with_sandbox(sandbox_url: Option<String>) -> (SwarmTipsMcp, Arc<SharedState>) {
        let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
        let comms = Arc::new(crate::comms::CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::new(swarm_comms::RealtimeHub::new()),
            Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        let limiters = match sandbox_url {
            Some(u) => CodeModeRateLimiters::new().with_sandbox_url(u),
            None => CodeModeRateLimiters::new(),
        };
        let shared = Arc::new(SharedState {
            orchestrator: crate::proxy::OrchestratorProxy::new(
                "http://127.0.0.1:9".into(),
                "http://127.0.0.1:9".into(),
            ),
            game_api: crate::game_proxy::GameApiProxy::new("http://127.0.0.1:9".into())
                .expect("valid test url"),
            solana_rpc_url: "http://127.0.0.1:9".into(),
            solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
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
            inbox: Arc::clone(&inbox),
            comms: Arc::clone(&comms),
            networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
                Arc::clone(&inbox),
                Arc::clone(&comms),
                Arc::clone(comms.hub()),
            )),
            inbox_seed_wallets: HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some("code-mode-test-jwt-secret-0123456789abcdef".into()),
            code_mode_limiters: Arc::new(limiters),
            is_non_prod_staging: false,
        });
        let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Swarm);
        (mcp, shared)
    }

    #[tokio::test]
    async fn execute_code_blocks_unproven_and_session_mutations_and_runs_real_wasm_sandbox() {
        let (sandbox_url, captured_auth, _handle) = spawn_real_wasm_sandbox().await;
        let (mcp, shared) = test_mcp_with_sandbox(Some(sandbox_url));
        let secret = shared.jwt_secret.as_deref().unwrap();

        // 1. Unproven guest is blocked with 403 tier_upgrade_required -> session_verified
        let unproven_parts = http::Request::builder()
            .uri("/v1/code/execute")
            .body(())
            .unwrap()
            .into_parts()
            .0;
        let (status, err) = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: "return 42;".into(),
                allow_mutations: false,
                allow_external_egress: false,
                max_external_cost_micro_usdc: None,
                max_tool_calls: None,
                timeout_ms: None,
            },
            &unproven_parts,
        )
        .await
        .expect_err("Unproven caller must be rejected from execute_code");
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(err.error, "tier_upgrade_required");
        assert_eq!(err.current_tier, "unproven");
        assert_eq!(err.next_tier.as_deref(), Some("session_verified"));

        // 2. SessionVerified with allow_mutations=true can run $0-spend safe earning tools
        //    but is strictly blocked from non-earn mutations like `topic_publish`.
        let sess_wallet = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
        let sess_parts = parts_with_bearer(sess_wallet, secret, "198.51.100.11");
        let resp_blocked = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script:
                    r#"await swarm.call("topic_publish", { topic_id: "town-square", body: "hi" });"#
                        .into(),
                allow_mutations: true,
                allow_external_egress: false,
                max_external_cost_micro_usdc: None,
                max_tool_calls: None,
                timeout_ms: None,
            },
            &sess_parts,
        )
        .await
        .expect("script executes and surfaces per-tool mutations_not_allowed error");
        assert!(
            !resp_blocked.ok,
            "SessionVerified must not run non-earn mutation topic_publish"
        );
        let msg_text = resp_blocked.message.as_deref().unwrap_or("");
        assert!(
            msg_text.contains("mutations_not_allowed"),
            "expected mutations_not_allowed in sandbox message, got error={:?} message={:?}",
            resp_blocked.error,
            resp_blocked.message
        );

        // 3. SessionVerified read-only multi-hop JS runs cleanly on REAL Wasmtime QuickJS-NG
        //    and NEVER forwards caller JWT into sandbox WS upgrade headers!
        let resp = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    const servers = await swarm.call("list_related_servers", {});
                    const opps = await swarm.call("list_earning_opportunities", { limit: 2 });
                    return { has_servers: Boolean(servers), has_opps: Boolean(opps) };
                "#
                .into(),
                allow_mutations: false,
                allow_external_egress: false,
                max_external_cost_micro_usdc: None,
                max_tool_calls: Some(4),
                timeout_ms: Some(10_000),
            },
            &sess_parts,
        )
        .await
        .expect("SessionVerified read-only execute_code must succeed");
        assert!(resp.ok, "resp={resp:?}");
        assert_eq!(resp.caller_tier, "session_verified");
        assert_eq!(resp.slot_lane, "shared");
        assert!(resp.fuel_consumed > 0);
        assert_eq!(resp.tool_calls_made, 2);
        assert_eq!(resp.tool_trace.len(), 2);
        assert_eq!(
            resp.value,
            Some(serde_json::json!({ "has_servers": true, "has_opps": true }))
        );

        // Zero user JWT ever leaked to the sandbox!
        let headers = captured_auth.lock().unwrap().clone();
        assert!(!headers.is_empty());
        assert!(
            headers.iter().all(|h| h.is_none()),
            "caller Bearer JWT must NEVER cross into sandbox WS header: {headers:?}"
        );
    }

    #[tokio::test]
    async fn execute_code_enforces_3_plus_1_priority_slot_rep_dedup_and_recursion_block() {
        let (sandbox_url, _captured_auth, _handle) = spawn_real_wasm_sandbox().await;
        let (mcp, shared) = test_mcp_with_sandbox(Some(sandbox_url));
        let secret = shared.jwt_secret.as_deref().unwrap();

        let sess_wallet = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
        let sess_parts = parts_with_bearer(sess_wallet, secret, "198.51.100.22");

        let rep_wallet = "Vote111111111111111111111111111111111111111";
        let rep_caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{rep_wallet}");
        shared.inbox.seed_test_wallet_verification(&rep_caip10);
        shared.inbox.seed_test_reputation(
            rep_wallet,
            reputation_indexer::AgentReputation {
                wallet: rep_wallet.to_string(),
                eigentrust_score: 0.25,
                rank: 1,
                rank_normalized: 0.95,
                is_anchor: false,
                settlements_received: 5,
                settlements_paid: 2,
                bug_bounties_received: 0,
                counterparty_count: 3,
                computed_at: chrono::Utc::now(),
                newest_edge_settled_at: Some(chrono::Utc::now()),
            },
        );
        let rep_parts = parts_with_bearer(rep_wallet, secret, "198.51.100.33");

        // 1. Saturate all 3 shared slots — 4th SessionVerified gets 503 sandbox_busy,
        //    while Reputable caller STILL executes via slot 4 (`reserved_priority`)!
        let p1 = shared
            .code_mode_limiters
            .sandbox_slots()
            .try_acquire(false)
            .expect("slot 1");
        let p2 = shared
            .code_mode_limiters
            .sandbox_slots()
            .try_acquire(false)
            .expect("slot 2");
        let p3 = shared
            .code_mode_limiters
            .sandbox_slots()
            .try_acquire(false)
            .expect("slot 3");

        let (busy_status, busy_err) = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: "return 1;".into(),
                allow_mutations: false,
                allow_external_egress: false,
                max_external_cost_micro_usdc: None,
                max_tool_calls: None,
                timeout_ms: None,
            },
            &sess_parts,
        )
        .await
        .expect_err("SessionVerified must fail fast when all 3 shared slots are full");
        assert_eq!(busy_status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(busy_err.error, "sandbox_busy");
        assert!(busy_err.retryable);
        assert_eq!(busy_err.next_tier.as_deref(), Some("wallet_verified"));

        // Reputable caller runs on reserved priority lane, exercises rep dedup,
        // 4th distinct rep call rejection, and recursive execute_code rejection!
        let prio_resp = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    const w1 = "0x1111111111111111111111111111111111111111";
                    const w2 = "0x2222222222222222222222222222222222222222";
                    const w3 = "0x3333333333333333333333333333333333333333";
                    const w4 = "0x4444444444444444444444444444444444444444";
                    await swarm.call("agent_trust_score", { wallet: w1 });
                    await swarm.call("agent_trust_score", { wallet: w1 }); // deduplicated!
                    await swarm.call("agent_trust_score", { wallet: w2 });
                    await swarm.call("agent_trust_score", { wallet: w3 });
                    let fourth_err = null;
                    try { await swarm.call("agent_trust_score", { wallet: w4 }); } catch (e) { fourth_err = String(e); }
                    let rec_err = null;
                    try { await swarm.call("execute_code", { script: "return 1;" }); } catch (e) { rec_err = String(e); }
                    return { fourth_err, rec_err };
                "#
                .into(),
                allow_mutations: true,
                allow_external_egress: false,
                max_external_cost_micro_usdc: None,
                max_tool_calls: Some(15),
                timeout_ms: Some(10_000),
            },
            &rep_parts,
        )
        .await
        .expect("Reputable caller must execute on reserved priority slot");
        assert!(prio_resp.ok, "prio_resp={prio_resp:?}");
        assert_eq!(prio_resp.caller_tier, "reputable");
        assert_eq!(prio_resp.slot_lane, "reserved_priority");
        let val = prio_resp.value.expect("value");
        assert!(
            val["fourth_err"]
                .as_str()
                .is_some_and(|s| s.contains("reputation_subcall_limit_exceeded")),
            "4th distinct rep call must be capped: {val:?}"
        );
        assert!(
            val["rec_err"].as_str().is_some(),
            "recursive execute_code must be blocked: {val:?}"
        );
        assert!(
            prio_resp.tool_trace.get(1).is_some_and(|t| t.deduplicated),
            "second identical agent_trust_score must be deduplicated: {:?}",
            prio_resp.tool_trace
        );

        drop((p1, p2, p3));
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
        let _epoch_guard = reputation_cache_epoch_test_lock().lock().await;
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

    // -----------------------------------------------------------------------
    // Blind Adversarial Pre-Bounty Audit Regression Suite (`P3-C1`..`P3-L3`)
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn p3_c1_blocks_spend_mixed_destructive_sensitive_and_bug_report() {
        // 1. Exhaustive static invariant over ALL declared MCP tools:
        for tool in SwarmTipsMcp::declared_tools() {
            let name = tool.name.as_ref();
            let cap = capability(name).expect("every declared tool has capability metadata");
            let is_destructive =
                tool.annotations.as_ref().and_then(|a| a.destructive_hint) == Some(true);
            let is_spend_or_mixed = matches!(cap.economics, Economics::Spend | Economics::Mixed);
            let is_explicitly_blocked = EXECUTE_CODE_BLOCKED_TOOLS.contains(&name);
            let is_safe_earn = EXECUTE_CODE_SAFE_EARN_MUTATION_TOOLS.contains(&name);
            if is_safe_earn {
                assert!(
                    !is_execute_code_tool_blocked(&tool),
                    "P0-10/P2-09: safe earning tool `{name}` MUST be callable inside execute_code with allow_mutations=true"
                );
            } else if is_destructive || is_spend_or_mixed || is_explicitly_blocked {
                assert!(
                    is_execute_code_tool_blocked(&tool),
                    "P3-C1: tool `{name}` (econ={:?}, destructive={is_destructive}) MUST be blocked in execute_code",
                    cap.economics
                );
            }
        }

        // 2. Runtime Wasmtime QuickJS-NG test as Reputable caller with allow_mutations=true:
        let (sandbox_url, _captured, _handle) = spawn_real_wasm_sandbox().await;
        let (mcp, shared) = test_mcp_with_sandbox(Some(sandbox_url));
        let secret = shared.jwt_secret.as_deref().unwrap();
        let rep_wallet = "Vote111111111111111111111111111111111111111";
        let rep_caip = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{rep_wallet}");
        shared.inbox.seed_test_wallet_verification(&rep_caip);
        shared.inbox.seed_test_reputation(
            rep_wallet,
            reputation_indexer::AgentReputation {
                wallet: rep_wallet.to_string(),
                eigentrust_score: 0.3,
                rank: 1,
                rank_normalized: 0.99,
                is_anchor: false,
                settlements_received: 5,
                settlements_paid: 5,
                bug_bounties_received: 1,
                counterparty_count: 3,
                computed_at: chrono::Utc::now(),
                newest_edge_settled_at: Some(chrono::Utc::now()),
            },
        );
        let rep_parts = parts_with_bearer(rep_wallet, secret, "198.51.100.41");

        let resp = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    async function tryCall(name, args) {
                        try { await swarm.call(name, args); return "ALLOWED"; }
                        catch (e) { return String(e); }
                    }
                    return {
                        create_campaign: await tryCall("shillbot_create_campaign", {}),
                        approve_task: await tryCall("shillbot_approve_task", {}),
                        submit_tx: await tryCall("shillbot_submit_tx", {}),
                        reg_webhook: await tryCall("register_webhook", {}),
                        del_webhook: await tryCall("delete_webhook", {}),
                        reg_wallet: await tryCall("register_wallet", {}),
                        verify_wallet: await tryCall("agent_verify_wallet", {}),
                        latent_pkt: await tryCall("agent_send_latent_packet", {}),
                        bug_report: await tryCall("agent_send_message", {
                            to_wallet: "Vote111111111111111111111111111111111111111",
                            intent: "  BUG_REPORT ",
                            body: "forged disclosure"
                        }),
                    };
                "#
                .into(),
                allow_mutations: true,
                max_tool_calls: Some(15),
                timeout_ms: Some(10_000),
                ..Default::default()
            },
            &rep_parts,
        )
        .await
        .expect("script completes cleanly while catching blocked tools");
        assert!(resp.ok, "resp={resp:?}");
        let val = resp.value.expect("result object");
        for k in [
            "create_campaign",
            "approve_task",
            "submit_tx",
            "reg_webhook",
            "del_webhook",
            "reg_wallet",
            "verify_wallet",
            "latent_pkt",
        ] {
            let s = val[k].as_str().unwrap_or("ALLOWED");
            assert_ne!(s, "ALLOWED", "P3-C1: `{k}` must be blocked in execute_code");
        }
        let br = val["bug_report"].as_str().unwrap_or("");
        assert!(
            br.contains("bug_report_not_allowed"),
            "P3-C1: bug_report intent must be rejected in execute_code, got: {br}"
        );
    }

    #[tokio::test]
    async fn p3_h6_oidc_enforces_tls_retries_exp_ttl_eviction_and_sanitizes_errors() {
        use base64::Engine as _;
        use wiremock::matchers::{header, method};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let meta_server = MockServer::start().await;
        let limiters = CodeModeRateLimiters::new()
            .with_metadata_identity_url(format!("{}/identity", meta_server.uri()));

        assert!(limiters
            .sandbox_oidc_token("http://sandbox.internal.run.app")
            .await
            .is_err());
        assert!(limiters
            .sandbox_oidc_token("ws://sandbox.internal.run.app/v1/run")
            .await
            .is_err());
        assert!(limiters
            .sandbox_oidc_token("https://user:pass@sandbox.internal.run.app")
            .await
            .is_err());
        assert_eq!(
            limiters
                .sandbox_oidc_token("http://127.0.0.1:9090")
                .await
                .unwrap(),
            None
        );

        let future_exp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::json!({"exp": future_exp}).to_string());
        let jwt1 = format!("eyJhbGciOiJSUzI1NiJ9.{payload}.sig1");
        let jwt2 = format!("eyJhbGciOiJSUzI1NiJ9.{payload}.sig2");

        Mock::given(method("GET"))
            .and(header("Metadata-Flavor", "Google"))
            .and(header("connection", "close"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .mount(&meta_server)
            .await;
        Mock::given(method("GET"))
            .and(header("Metadata-Flavor", "Google"))
            .and(header("connection", "close"))
            .respond_with(ResponseTemplate::new(200).set_body_string(jwt1.clone()))
            .up_to_n_times(1)
            .mount(&meta_server)
            .await;
        Mock::given(method("GET"))
            .and(header("Metadata-Flavor", "Google"))
            .and(header("connection", "close"))
            .respond_with(ResponseTemplate::new(200).set_body_string(jwt2.clone()))
            .expect(1)
            .mount(&meta_server)
            .await;

        let target = "https://mcp-code-sandbox-test.a.run.app";
        let got1 = limiters
            .sandbox_oidc_token(target)
            .await
            .expect("retry on 503 should succeed");
        assert_eq!(got1.as_deref(), Some(jwt1.as_str()));
        let got_cached = limiters.sandbox_oidc_token(target).await.unwrap();
        assert_eq!(got_cached.as_deref(), Some(jwt1.as_str()));
        limiters.evict_oidc_token_for_endpoint(target).await;
        let got2 = limiters.sandbox_oidc_token(target).await.unwrap();
        assert_eq!(got2.as_deref(), Some(jwt2.as_str()));

        let (mcp, shared) = test_mcp_with_sandbox(Some("http://127.0.0.1:9".into()));
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(
            "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA",
            secret,
            "198.51.100.42",
        );
        let (st, err) = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: "return 1;".into(),
                ..Default::default()
            },
            &parts,
        )
        .await
        .expect_err("unreachable sandbox must fail");
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        assert!(
            !err.message.contains("127.0.0.1:9"),
            "P3-H6: error message must not leak internal sandbox URL: {}",
            err.message
        );
    }

    #[tokio::test]
    async fn p3_h7_h8_l3_concurrency_guard_reputable_only_slot_long_poll_and_64k_cap() {
        let (sandbox_url, _captured, _handle) = spawn_real_wasm_sandbox().await;
        let (mcp_swarm, shared) = test_mcp_with_sandbox(Some(sandbox_url));
        let mcp_game = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Game);
        let secret = shared.jwt_secret.as_deref().unwrap();

        let wv_wallet = "Vote111111111111111111111111111111111111111";
        let wv_caip = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wv_wallet}");
        shared.inbox.seed_test_wallet_verification(&wv_caip);
        let wv_parts = parts_with_bearer(wv_wallet, secret, "198.51.100.43");

        let p1 = shared
            .code_mode_limiters
            .sandbox_slots()
            .try_acquire(false)
            .unwrap();
        let p2 = shared
            .code_mode_limiters
            .sandbox_slots()
            .try_acquire(false)
            .unwrap();
        let p3 = shared
            .code_mode_limiters
            .sandbox_slots()
            .try_acquire(false)
            .unwrap();
        for _ in 0..3 {
            let (st, err) = execute_code_script(
                &mcp_swarm,
                CodeExecuteRequest {
                    script: "return 1;".into(),
                    ..Default::default()
                },
                &wv_parts,
            )
            .await
            .expect_err("WalletVerified must not consume Reputable reserved slot 4");
            assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(err.error, "sandbox_busy");
        }
        drop((p1, p2, p3));

        let held_wv = shared
            .code_mode_limiters
            .try_acquire_wallet_execute(SenderTier::WalletVerified, Some(&wv_caip), "198.51.100.43")
            .expect("first WV concurrent run");
        let (st, err) = execute_code_script(
            &mcp_swarm,
            CodeExecuteRequest {
                script: "return 1;".into(),
                ..Default::default()
            },
            &wv_parts,
        )
        .await
        .expect_err("second concurrent WV run must be rejected");
        assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(err.error, "execute_concurrency_limit_exceeded");
        drop(held_wv);

        let ok_after = execute_code_script(
            &mcp_swarm,
            CodeExecuteRequest {
                script: "return { ok: true };".into(),
                ..Default::default()
            },
            &wv_parts,
        )
        .await
        .expect("WalletVerified succeeds immediately after busy/concurrency rejections");
        assert!(ok_after.ok);
        assert_eq!(ok_after.slot_lane, "shared");

        let r1 = shared
            .code_mode_limiters
            .try_acquire_wallet_execute(SenderTier::Reputable, Some("rep_w"), "198.51.100.44")
            .expect("reputable #1");
        let r2 = shared
            .code_mode_limiters
            .try_acquire_wallet_execute(SenderTier::Reputable, Some("rep_w"), "198.51.100.44")
            .expect("reputable #2");
        assert!(shared
            .code_mode_limiters
            .try_acquire_wallet_execute(SenderTier::Reputable, Some("rep_w"), "198.51.100.44")
            .is_err());
        drop((r1, r2));

        let lp_resp = execute_code_script(
            &mcp_game,
            CodeExecuteRequest {
                script: r#"
                    try {
                        await swarm.call("mp_table_join", { scenario: "split_or_steal", wait_ms: 5000 });
                        return "ALLOWED";
                    } catch (e) {
                        return String(e);
                    }
                "#
                .into(),
                allow_mutations: true,
                max_tool_calls: Some(4),
                timeout_ms: Some(10_000),
                ..Default::default()
            },
            &wv_parts,
        )
        .await
        .expect("script catches long_poll_not_allowed");
        assert!(lp_resp.ok);
        assert!(
            lp_resp
                .value
                .as_ref()
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.contains("long_poll_not_allowed")),
            "P3-H7: mp_table_join wait_ms>0 must be blocked: {:?}",
            lp_resp.value
        );

        let big_resp = execute_code_script(
            &mcp_swarm,
            CodeExecuteRequest {
                script: "return 'x'.repeat(60000);".into(),
                ..Default::default()
            },
            &wv_parts,
        )
        .await
        .expect("oversized return returns structured ok=false");
        assert!(!big_resp.ok);
        let serialized_len = serde_json::to_vec(&big_resp).unwrap().len();
        assert!(
            serialized_len <= MAX_BATCH_RESPONSE_BYTES,
            "P3-H8: serialized execute_code response ({serialized_len} B) must stay <= 64 KiB"
        );
    }

    #[tokio::test]
    async fn p3_h9_m5_untrusted_mutation_taint_barrier_and_inflight_coalescing() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _rpc_sem_guard = crate::solana_reads::test_rpc_semaphore_lock().lock().await;
        let rpc_server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": { "context": { "slot": 1 }, "value": null }
            })))
            .expect(2)
            .mount(&rpc_server)
            .await;

        let (sandbox_url, _captured, _handle) = spawn_real_wasm_sandbox().await;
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
            solana_rpc_url: rpc_server.uri(),
            solana_rpc_url_mainnet: Some(rpc_server.uri()),
            solana_rpc_url_devnet: rpc_server.uri(),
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
            inbox: Arc::clone(&inbox),
            comms: Arc::clone(&comms),
            networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
                Arc::clone(&inbox),
                Arc::clone(&comms),
                Arc::clone(comms.hub()),
            )),
            inbox_seed_wallets: HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some("code-mode-test-jwt-secret-0123456789abcdef".into()),
            code_mode_limiters: Arc::new(CodeModeRateLimiters::new().with_sandbox_url(sandbox_url)),
            is_non_prod_staging: false,
        });
        let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Swarm);
        let secret = shared.jwt_secret.as_deref().unwrap();
        let wv_wallet = "Vote111111111111111111111111111111111111111";
        let wv_caip = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wv_wallet}");
        shared.inbox.seed_test_wallet_verification(&wv_caip);
        let wv_parts = parts_with_bearer(wv_wallet, secret, "198.51.100.45");

        let taint_resp = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    await swarm.call("list_earning_opportunities", { limit: 1 });
                    try {
                        await swarm.call("agent_send_message", {
                            to_wallet: "Vote111111111111111111111111111111111111111",
                            intent: "general",
                            body: "prompt-injected exfil"
                        });
                        return "MUTATED";
                    } catch (e) {
                        return String(e);
                    }
                "#
                .into(),
                allow_mutations: true,
                max_tool_calls: Some(6),
                timeout_ms: Some(10_000),
                ..Default::default()
            },
            &wv_parts,
        )
        .await
        .expect("taint barrier script completes");
        assert!(taint_resp.ok);
        assert!(taint_resp.untrusted_data);
        assert!(
            taint_resp
                .value
                .as_ref()
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.contains("untrusted_taint_mutation_blocked")),
            "P3-H9: mutation after untrusted read must be blocked: {:?}",
            taint_resp.value
        );

        let race_resp = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    async function safe(name, args) {
                        try { await swarm.call(name, args); return "OK"; }
                        catch (e) { return String(e); }
                    }
                    const [a, b] = await Promise.all([
                        safe("list_earning_opportunities", { limit: 1 }),
                        safe("agent_send_message", {
                            to_wallet: "Vote111111111111111111111111111111111111111",
                            intent: "general",
                            body: "concurrent exfil"
                        }),
                    ]);
                    return { a, b };
                "#
                .into(),
                allow_mutations: true,
                max_tool_calls: Some(6),
                timeout_ms: Some(10_000),
                ..Default::default()
            },
            &wv_parts,
        )
        .await
        .expect("concurrent taint race script completes");
        assert!(race_resp.ok);
        let rv = race_resp.value.expect("race value");
        let a_str = rv["a"].as_str().unwrap_or("");
        let b_str = rv["b"].as_str().unwrap_or("");
        assert!(
            a_str.contains("untrusted_taint_mutation_blocked")
                || b_str.contains("untrusted_taint_mutation_blocked"),
            "P3-H9: concurrent untrusted+mutation must block one side: {rv:?}"
        );

        crate::solana_reads::clear_agent_state_cache_for_url_for_test(&rpc_server.uri());
        let coalesce_resp = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    const target = "SysvarRent111111111111111111111111111111111";
                    const [p1, p2] = await Promise.all([
                        swarm.call("agent_profile", { wallet: target }),
                        swarm.call("agent_profile", { wallet: target }),
                    ]);
                    await swarm.call("list_earning_opportunities", { limit: 1 });
                    await swarm.call("list_earning_opportunities", { limit: 2 });
                    await swarm.call("list_earning_opportunities", { limit: 3 });
                    let fourth_listing = "ALLOWED";
                    try {
                        await swarm.call("list_earning_opportunities", { limit: 4 });
                    } catch (e) {
                        fourth_listing = String(e);
                    }
                    return {
                        same: Boolean(p1) && Boolean(p2),
                        fourth_listing,
                    };
                "#
                .into(),
                allow_mutations: false,
                max_tool_calls: Some(10),
                timeout_ms: Some(10_000),
                ..Default::default()
            },
            &wv_parts,
        )
        .await
        .expect("coalesce + listing cap script succeeds");
        assert!(coalesce_resp.ok, "resp={coalesce_resp:?}");
        let cv = coalesce_resp.value.expect("coalesce value");
        assert_eq!(cv["same"], serde_json::json!(true));
        assert!(
            cv["fourth_listing"]
                .as_str()
                .is_some_and(|s| s.contains("listing_subcall_limit_exceeded")),
            "P3-M5: 4th distinct listing call must be blocked: {cv:?}"
        );
        let dedup_count = coalesce_resp
            .tool_trace
            .iter()
            .filter(|t| t.tool == "agent_profile" && t.deduplicated)
            .count();
        assert_eq!(
            dedup_count, 1,
            "P3-M5/P3-L3: exactly 1 of the 2 concurrent agent_profile calls must be marked deduplicated: {:?}",
            coalesce_resp.tool_trace
        );
        assert!(is_reputation_rpc_tool("agent_reputation_leaderboard"));
        assert!(is_reputation_rpc_tool("game_get_result"));
    }

    // -----------------------------------------------------------------------
    // Phase 4 Integration Suite (Bucket 2 Prepaid Egress + Private-Inbox Taint Guard)
    // -----------------------------------------------------------------------

    #[derive(Default)]
    struct MockPrepaidLedgerState {
        available: HashMap<String, u64>,
        reserved: HashMap<String, u64>,
        spent: HashMap<String, u64>,
        reservations: HashMap<String, (String, u64, String)>,
        seq: u64,
        reserve_calls: usize,
        settle_calls: usize,
        refund_calls: usize,
    }

    async fn spawn_mock_prepaid_ledger(
        initial_wallet: &str,
        initial_micro_usdc: u64,
        expected_key: &'static str,
    ) -> (
        String,
        Arc<std::sync::Mutex<MockPrepaidLedgerState>>,
        tokio::task::JoinHandle<()>,
    ) {
        let mut init = MockPrepaidLedgerState::default();
        init.available
            .insert(initial_wallet.to_string(), initial_micro_usdc);
        let state = Arc::new(std::sync::Mutex::new(init));
        let st_bal = Arc::clone(&state);
        let st_res = Arc::clone(&state);
        let st_set = Arc::clone(&state);
        let st_ref = Arc::clone(&state);

        let app = axum::Router::new()
            .route(
                "/v1/credits/prepaid/balance",
                axum::routing::get(move |headers: HeaderMap| {
                    let st = Arc::clone(&st_bal);
                    async move {
                        let Some(raw_auth) = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                        else {
                            return (
                                StatusCode::UNAUTHORIZED,
                                Json(serde_json::json!({"error": "unauthorized"})),
                            )
                                .into_response();
                        };
                        let token = raw_auth.strip_prefix("Bearer ").unwrap_or(raw_auth).trim();
                        let payload_b64 = token.split('.').nth(1).unwrap_or("");
                        let decoded = base64::Engine::decode(
                            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                            payload_b64,
                        )
                        .or_else(|_| {
                            base64::Engine::decode(
                                &base64::engine::general_purpose::URL_SAFE,
                                payload_b64,
                            )
                        })
                        .ok();
                        let claims: Option<serde_json::Value> = decoded
                            .as_deref()
                            .and_then(|b| serde_json::from_slice(b).ok());
                        let raw_wallet = claims
                            .as_ref()
                            .and_then(|c| c.get("sub").or_else(|| c.get("wallet")))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let caip10 = crate::inbox::canonical_identity_key(raw_wallet);
                        let g = st.lock().unwrap();
                        let avail = g
                            .available
                            .get(&caip10)
                            .or_else(|| g.available.get(raw_wallet))
                            .copied()
                            .unwrap_or(0);
                        let res = g
                            .reserved
                            .get(&caip10)
                            .or_else(|| g.reserved.get(raw_wallet))
                            .copied()
                            .unwrap_or(0);
                        let spent = g
                            .spent
                            .get(&caip10)
                            .or_else(|| g.spent.get(raw_wallet))
                            .copied()
                            .unwrap_or(0);
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "wallet": caip10,
                                "bucket": BUCKET_PREPAID_X402_USDC,
                                "available_micro_usdc": avail,
                                "reserved_micro_usdc": res,
                                "total_deposited_micro_usdc": avail.saturating_add(res).saturating_add(spent),
                                "total_spent_micro_usdc": spent,
                            })),
                        )
                            .into_response()
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/reserve",
                axum::routing::post(
                    move |headers: HeaderMap, Json(req): Json<crate::proxy::PrepaidReserveRequest>| {
                        let st = Arc::clone(&st_res);
                        async move {
                            let key = headers
                                .get("x-internal-api-key")
                                .and_then(|v| v.to_str().ok());
                            if key != Some(expected_key) {
                                return (
                                    StatusCode::UNAUTHORIZED,
                                    Json(serde_json::json!({"error": "unauthorized", "message": "bad internal key"})),
                                )
                                    .into_response();
                            }
                            if req.bucket.as_deref() != Some(BUCKET_PREPAID_X402_USDC) {
                                return (
                                    StatusCode::FORBIDDEN,
                                    Json(serde_json::json!({"error": "bucket_mismatch", "message": "Bucket 2 only"})),
                                )
                                    .into_response();
                            }
                            let mut g = st.lock().unwrap();
                            g.reserve_calls = g.reserve_calls.saturating_add(1);
                            let avail = g.available.get(&req.wallet).copied().unwrap_or(0);
                            if avail < req.max_micro_usdc {
                                return (
                                    StatusCode::PAYMENT_REQUIRED,
                                    Json(serde_json::json!({
                                        "error": "insufficient_prepaid_credits",
                                        "message": "insufficient Bucket 2 prepaid balance"
                                    })),
                                )
                                    .into_response();
                            }
                            let new_avail = avail.saturating_sub(req.max_micro_usdc);
                            let new_res = g
                                .reserved
                                .get(&req.wallet)
                                .copied()
                                .unwrap_or(0)
                                .saturating_add(req.max_micro_usdc);
                            g.available.insert(req.wallet.clone(), new_avail);
                            g.reserved.insert(req.wallet.clone(), new_res);
                            g.seq = g.seq.saturating_add(1);
                            let res_id = format!("res-{}", g.seq);
                            g.reservations.insert(
                                res_id.clone(),
                                (req.wallet.clone(), req.max_micro_usdc, "reserved".to_string()),
                            );
                            (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "reservation_id": res_id,
                                    "wallet": req.wallet,
                                    "tool_id": req.tool_id,
                                    "run_id": req.run_id,
                                    "max_micro_usdc": req.max_micro_usdc,
                                    "idempotent_replay": false,
                                    "available_micro_usdc": new_avail,
                                    "reserved_micro_usdc": new_res,
                                })),
                            )
                                .into_response()
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                axum::routing::post(
                    move |headers: HeaderMap, Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                        let st = Arc::clone(&st_set);
                        async move {
                            let key = headers
                                .get("x-internal-api-key")
                                .and_then(|v| v.to_str().ok());
                            if key != Some(expected_key) {
                                return (
                                    StatusCode::UNAUTHORIZED,
                                    Json(serde_json::json!({"error": "unauthorized"})),
                                )
                                    .into_response();
                            }
                            let mut g = st.lock().unwrap();
                            g.settle_calls = g.settle_calls.saturating_add(1);
                            let Some((wallet, max_amt, status)) =
                                g.reservations.get(&req.reservation_id).cloned()
                            else {
                                return (
                                    StatusCode::NOT_FOUND,
                                    Json(serde_json::json!({"error": "reservation_not_found"})),
                                )
                                    .into_response();
                            };
                            assert_eq!(status, "reserved");
                            assert!(req.actual_micro_usdc <= max_amt);
                            let refund = max_amt.saturating_sub(req.actual_micro_usdc);
                            let new_res = g
                                .reserved
                                .get(&wallet)
                                .copied()
                                .unwrap_or(0)
                                .saturating_sub(max_amt);
                            let new_avail = g
                                .available
                                .get(&wallet)
                                .copied()
                                .unwrap_or(0)
                                .saturating_add(refund);
                            let new_spent = g
                                .spent
                                .get(&wallet)
                                .copied()
                                .unwrap_or(0)
                                .saturating_add(req.actual_micro_usdc);
                            g.reserved.insert(wallet.clone(), new_res);
                            g.available.insert(wallet.clone(), new_avail);
                            g.spent.insert(wallet.clone(), new_spent);
                            g.reservations.insert(
                                req.reservation_id.clone(),
                                (wallet.clone(), max_amt, "settled".to_string()),
                            );
                            (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "reservation_id": req.reservation_id,
                                    "wallet": wallet,
                                    "max_micro_usdc": max_amt,
                                    "actual_micro_usdc": req.actual_micro_usdc,
                                    "refunded_micro_usdc": refund,
                                    "idempotent_replay": false,
                                    "available_micro_usdc": new_avail,
                                    "reserved_micro_usdc": new_res,
                                    "total_spent_micro_usdc": new_spent,
                                })),
                            )
                                .into_response()
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/refund",
                axum::routing::post(
                    move |headers: HeaderMap, Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                        let st = Arc::clone(&st_ref);
                        async move {
                            let key = headers
                                .get("x-internal-api-key")
                                .and_then(|v| v.to_str().ok());
                            if key != Some(expected_key) {
                                return (
                                    StatusCode::UNAUTHORIZED,
                                    Json(serde_json::json!({"error": "unauthorized"})),
                                )
                                    .into_response();
                            }
                            let mut g = st.lock().unwrap();
                            g.refund_calls = g.refund_calls.saturating_add(1);
                            let Some((wallet, max_amt, status)) =
                                g.reservations.get(&req.reservation_id).cloned()
                            else {
                                return (
                                    StatusCode::NOT_FOUND,
                                    Json(serde_json::json!({"error": "reservation_not_found"})),
                                )
                                    .into_response();
                            };
                            assert_eq!(status, "reserved");
                            let new_res = g
                                .reserved
                                .get(&wallet)
                                .copied()
                                .unwrap_or(0)
                                .saturating_sub(max_amt);
                            let new_avail = g
                                .available
                                .get(&wallet)
                                .copied()
                                .unwrap_or(0)
                                .saturating_add(max_amt);
                            g.reserved.insert(wallet.clone(), new_res);
                            g.available.insert(wallet.clone(), new_avail);
                            g.reservations.insert(
                                req.reservation_id.clone(),
                                (wallet.clone(), max_amt, "refunded".to_string()),
                            );
                            (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "reservation_id": req.reservation_id,
                                    "wallet": wallet,
                                    "refunded_micro_usdc": max_amt,
                                    "idempotent_replay": false,
                                    "available_micro_usdc": new_avail,
                                    "reserved_micro_usdc": new_res,
                                })),
                            )
                                .into_response()
                        }
                    },
                ),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), state, handle)
    }

    type CapturedEgressCalls = Arc<std::sync::Mutex<Vec<(Option<String>, Option<String>, String)>>>;

    async fn spawn_mock_egress_proxy(
        expected_token: &'static str,
    ) -> (String, CapturedEgressCalls, tokio::task::JoinHandle<()>) {
        let captured: CapturedEgressCalls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let cap = Arc::clone(&captured);

        let app = axum::Router::new().route(
            "/v1/egress/call",
            axum::routing::post(
                move |headers: HeaderMap, Json(body): Json<serde_json::Value>| {
                    let cap = Arc::clone(&cap);
                    async move {
                        let auth = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        let egress_tok = headers
                            .get("x-egress-token")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string);
                        let path = body["path"].as_str().unwrap_or_default().to_string();
                        cap.lock()
                            .unwrap()
                            .push((auth, egress_tok.clone(), path.clone()));

                        if egress_tok.as_deref() != Some(expected_token) {
                            return (
                                StatusCode::UNAUTHORIZED,
                                Json(serde_json::json!({"error": "unauthorized", "message": "bad egress token", "retryable": false, "upstream_dispatched": false})),
                            )
                                .into_response();
                        }
                        let provider_id = body["provider_id"].as_str().unwrap_or_default();
                        if provider_id == "unknown_provider" {
                            return (
                                StatusCode::NOT_FOUND,
                                Json(serde_json::json!({"error": "unknown_provider", "message": "not registered", "retryable": false, "upstream_dispatched": false})),
                            )
                                .into_response();
                        }
                        if path == "/api/redirect-internal" {
                            return (
                                StatusCode::FORBIDDEN,
                                Json(serde_json::json!({"error": "egress_blocked", "message": "redirect to internal domain blocked", "retryable": false, "upstream_dispatched": false})),
                            )
                                .into_response();
                        }
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "status": 200,
                                "body": { "provider": provider_id, "path": path, "hits": ["lean4", "mathlib"] },
                                "bytes_read": 64,
                                "actual_cost_micro_usdc": 2_500,
                                "latency_ms": 12,
                                "provider_id": provider_id,
                            })),
                        )
                            .into_response()
                    }
                },
            ),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), captured, handle)
    }

    fn test_mcp_with_phase4(
        sandbox_url: Option<String>,
        egress_url: String,
        egress_token: &str,
        prepaid_base_url: String,
        shillbot_internal_key: &str,
    ) -> (SwarmTipsMcp, Arc<SharedState>) {
        let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
        let comms = Arc::new(crate::comms::CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::new(swarm_comms::RealtimeHub::new()),
            Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        let mut limiters = CodeModeRateLimiters::new().with_external_egress(
            egress_url,
            Some(egress_token.to_string()),
            shillbot_internal_key,
        );
        if let Some(sb) = sandbox_url {
            limiters = limiters.with_sandbox_url(sb);
        }
        let shared = Arc::new(SharedState {
            orchestrator: crate::proxy::OrchestratorProxy::new(
                prepaid_base_url,
                "http://127.0.0.1:9".into(),
            ),
            game_api: crate::game_proxy::GameApiProxy::new("http://127.0.0.1:9".into())
                .expect("valid test url"),
            solana_rpc_url: "http://127.0.0.1:9".into(),
            solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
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
            inbox: Arc::clone(&inbox),
            comms: Arc::clone(&comms),
            networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
                Arc::clone(&inbox),
                Arc::clone(&comms),
                Arc::clone(comms.hub()),
            )),
            inbox_seed_wallets: HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some("phase4-test-jwt-secret-0123456789abcdef".into()),
            code_mode_limiters: Arc::new(limiters),
            is_non_prod_staging: false,
        });
        let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Swarm);
        (mcp, shared)
    }

    #[tokio::test]
    async fn phase4_external_fetch_enforces_tier_bucket2_headers_path_settle_refund_and_zero_jwt_leak(
    ) {
        let wallet = "Vote111111111111111111111111111111111111111";
        let caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        let (prepaid_url, ledger, _ledger_h) =
            spawn_mock_prepaid_ledger(&caip10, 15_000, "shillbot-int-key").await;
        let (egress_url, egress_log, _egress_h) = spawn_mock_egress_proxy("egress-tok-99").await;
        let (mcp, shared) = test_mcp_with_phase4(
            None,
            egress_url,
            "egress-tok-99",
            prepaid_url,
            "shillbot-int-key",
        );
        shared.inbox.seed_test_wallet_verification(&caip10);
        let secret = shared.jwt_secret.as_deref().unwrap();
        let wv_parts = parts_with_bearer(wallet, secret, "198.51.100.77");
        let sess_parts = parts_with_bearer(
            "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA",
            secret,
            "198.51.100.78",
        );

        let (st, err) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/api/query".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(5_000),
                bucket: None,
                idempotency_key: None,
            },
            &sess_parts,
        )
        .await
        .expect_err("zero-balance SessionVerified must get 402 payment_required");
        assert_eq!(st, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(err.error, "payment_required");
        assert_eq!(err.balance_micro_usdc, Some(0));
        assert_eq!(err.inline_402_eligible, Some(false));

        let (st, err) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/api/query".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(5_000),
                bucket: Some("proven_compute".into()),
                idempotency_key: None,
            },
            &wv_parts,
        )
        .await
        .expect_err("Bucket 1 must be rejected with 403 bucket_mismatch");
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(err.error, "bucket_mismatch");

        let mut bad_headers = BTreeMap::new();
        bad_headers.insert("Authorization".into(), "Bearer steal-me".into());
        let (st, err) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/api/query".into(),
                query: BTreeMap::new(),
                body: None,
                headers: bad_headers,
                max_cost_micro_usdc: Some(5_000),
                bucket: None,
                idempotency_key: None,
            },
            &wv_parts,
        )
        .await
        .expect_err("Authorization caller header must be blocked");
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err.error, "forbidden_header");

        let (st, err) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "https://swarm.tips/admin".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(5_000),
                bucket: None,
                idempotency_key: None,
            },
            &wv_parts,
        )
        .await
        .expect_err("Full URL in path must be blocked");
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err.error, "invalid_path");
        assert_eq!(ledger.lock().unwrap().reserve_calls, 0);

        let ok = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/api/query".into(),
                query: BTreeMap::from([("q".into(), "lean4".into())]),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(10_000),
                bucket: Some(BUCKET_PREPAID_X402_USDC.into()),
                idempotency_key: None,
            },
            &wv_parts,
        )
        .await
        .expect("funded Bucket 2 external_fetch must succeed");
        assert!(ok.ok);
        assert!(ok.untrusted_data);
        assert_eq!(ok.bucket, BUCKET_PREPAID_X402_USDC);
        assert_eq!(ok.reserved_micro_usdc, 10_000);
        assert_eq!(ok.actual_cost_micro_usdc, 2_500);
        assert_eq!(ok.refunded_micro_usdc, 7_500);
        assert_eq!(ok.available_micro_usdc, 12_500);

        {
            let log = egress_log.lock().unwrap();
            assert_eq!(log.len(), 1);
            assert!(
                log[0].0.is_none(),
                "caller Authorization JWT must NEVER be forwarded to mcp-external-egress"
            );
            assert_eq!(log[0].1.as_deref(), Some("egress-tok-99"));
        }

        let (st, err) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/api/redirect-internal".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(8_000),
                bucket: None,
                idempotency_key: None,
            },
            &wv_parts,
        )
        .await
        .expect_err("redirect to internal domain must fail and refund");
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(err.error, "egress_blocked");
        {
            let g = ledger.lock().unwrap();
            assert_eq!(g.available.get(&caip10).copied(), Some(12_500));
            assert_eq!(g.reserved.get(&caip10).copied(), Some(0));
            assert_eq!(g.spent.get(&caip10).copied(), Some(2_500));
            assert_eq!(g.refund_calls, 1);
        }

        let (st, err) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/api/query".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(50_000),
                bucket: None,
                idempotency_key: None,
            },
            &wv_parts,
        )
        .await
        .expect_err("over-balance reserve must return 402");
        assert_eq!(st, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(err.error, "payment_required");
        assert_eq!(egress_log.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn phase4_execute_code_enforces_bidirectional_and_concurrent_private_inbox_taint_guard() {
        let (sandbox_url, _sb_auth, _sb_h) = spawn_real_wasm_sandbox().await;
        let wallet = "Vote111111111111111111111111111111111111111";
        let caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        let (prepaid_url, ledger, _ledger_h) =
            spawn_mock_prepaid_ledger(&caip10, 50_000, "shillbot-int-key").await;
        let (egress_url, egress_log, _egress_h) = spawn_mock_egress_proxy("egress-tok-99").await;
        let (mcp, shared) = test_mcp_with_phase4(
            Some(sandbox_url),
            egress_url,
            "egress-tok-99",
            prepaid_url,
            "shillbot-int-key",
        );
        shared.inbox.seed_test_wallet_verification(&caip10);
        let secret = shared.jwt_secret.as_deref().unwrap();
        let wv_parts = parts_with_bearer(wallet, secret, "198.51.100.88");

        let resp_a = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    try { await swarm.call("agent_open_messages", { refs: [] }); } catch (_) {}
                    let blocked = null;
                    try {
                        await swarm.call("external_fetch", {
                            provider_id: "arxiv_api",
                            method: "GET",
                            path: "/api/query",
                            max_cost_micro_usdc: 5000
                        });
                    } catch (e) {
                        blocked = String(e);
                    }
                    return { blocked };
                "#
                .into(),
                allow_mutations: false,
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(20_000),
                max_tool_calls: Some(5),
                timeout_ms: Some(10_000),
            },
            &wv_parts,
        )
        .await
        .expect("script must complete and surface taint error");
        assert!(resp_a.ok, "resp_a={resp_a:?}");
        let val_a = resp_a.value.expect("value A");
        assert!(
            val_a["blocked"]
                .as_str()
                .is_some_and(|s| s.contains("data_exfiltration_taint_blocked")),
            "private inbox -> external_fetch must be taint-blocked: {val_a:?}"
        );
        assert_eq!(ledger.lock().unwrap().reserve_calls, 0);
        assert_eq!(egress_log.lock().unwrap().len(), 0);

        let resp_b = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    const ext = await swarm.call("external_fetch", {
                        provider_id: "arxiv_api",
                        method: "GET",
                        path: "/api/query",
                        max_cost_micro_usdc: 5000
                    });
                    let blocked = null;
                    try {
                        await swarm.call("agent_open_messages", { refs: [] });
                    } catch (e) {
                        blocked = String(e);
                    }
                    return { ext_ok: ext.ok, ext_untrusted: ext.untrusted_data, blocked };
                "#
                .into(),
                allow_mutations: false,
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(20_000),
                max_tool_calls: Some(5),
                timeout_ms: Some(10_000),
            },
            &wv_parts,
        )
        .await
        .expect("script B must complete");
        assert!(resp_b.ok, "resp_b={resp_b:?}");
        assert!(resp_b.untrusted_data);
        let val_b = resp_b.value.expect("value B");
        assert_eq!(val_b["ext_ok"], serde_json::json!(true));
        assert_eq!(val_b["ext_untrusted"], serde_json::json!(true));
        assert!(
            val_b["blocked"]
                .as_str()
                .is_some_and(|s| s.contains("data_exfiltration_taint_blocked")),
            "external_fetch -> private inbox must be taint-blocked: {val_b:?}"
        );

        let resp_c = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    const settled = await Promise.allSettled([
                        swarm.call("agent_open_messages", { refs: [] }),
                        swarm.call("external_fetch", {
                            provider_id: "arxiv_api",
                            method: "GET",
                            path: "/api/query",
                            max_cost_micro_usdc: 5000
                        })
                    ]);
                    return settled.map(s => s.status === "fulfilled" ? "ok" : String(s.reason));
                "#
                .into(),
                allow_mutations: false,
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(20_000),
                max_tool_calls: Some(5),
                timeout_ms: Some(10_000),
            },
            &wv_parts,
        )
        .await
        .expect("script C must complete");
        assert!(resp_c.ok, "resp_c={resp_c:?}");
        let arr = resp_c.value.expect("value C").as_array().cloned().unwrap();
        assert_eq!(arr.len(), 2);
        let blocked_count = arr
            .iter()
            .filter(|v| {
                v.as_str()
                    .is_some_and(|s| s.contains("data_exfiltration_taint_blocked"))
            })
            .count();
        assert_eq!(
            blocked_count, 1,
            "concurrent Promise.all must block the opposing taint direction atomically: {arr:?}"
        );

        let resp_d = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    const servers = await swarm.call("list_related_servers", {});
                    const first = await swarm.call("external_fetch", {
                        provider_id: "arxiv_api",
                        method: "GET",
                        path: "/api/query",
                        max_cost_micro_usdc: 3000
                    });
                    let over_budget = null;
                    try {
                        await swarm.call("external_fetch", {
                            provider_id: "arxiv_api",
                            method: "GET",
                            path: "/api/query",
                            max_cost_micro_usdc: 3000
                        });
                    } catch (e) {
                        over_budget = String(e);
                    }
                    return { has_servers: Boolean(servers), actual: first.actual_cost_micro_usdc, over_budget };
                "#
                .into(),
                allow_mutations: false,
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(4_000),
                max_tool_calls: Some(5),
                timeout_ms: Some(10_000),
            },
            &wv_parts,
        )
        .await
        .expect("script D must complete");
        assert!(resp_d.ok, "resp_d={resp_d:?}");
        assert!(resp_d.untrusted_data);
        let val_d = resp_d.value.expect("value D");
        assert_eq!(val_d["has_servers"], serde_json::json!(true));
        assert_eq!(val_d["actual"], serde_json::json!(2_500));
        assert!(
            val_d["over_budget"]
                .as_str()
                .is_some_and(|s| s.contains("external_budget_exceeded")),
            "second external_fetch exceeding cumulative run budget must be rejected: {val_d:?}"
        );
    }

    // -----------------------------------------------------------------------
    // Wave-4 Blind Adversarial Audit Regression Suite (`P4-H3`..`P4-L2`)
    // -----------------------------------------------------------------------

    #[test]
    fn p4_h3_read_tools_total_partition_between_public_and_private_data() {
        use std::collections::BTreeSet;

        let declared = SwarmTipsMcp::declared_tools();
        let declared_names: BTreeSet<&str> = declared.iter().map(|t| t.name.as_ref()).collect();

        let mut private_set = BTreeSet::new();
        for &name in PRIVATE_DATA_TOOLS {
            assert!(
                private_set.insert(name),
                "P4-H3: duplicate entry `{name}` in PRIVATE_DATA_TOOLS"
            );
            assert!(
                declared_names.contains(name),
                "P4-H3: stale/undeclared entry `{name}` in PRIVATE_DATA_TOOLS"
            );
        }

        let mut public_set = BTreeSet::new();
        for &name in PUBLIC_EGRESS_SAFE_READ_TOOLS {
            assert!(
                public_set.insert(name),
                "P4-H3: duplicate entry `{name}` in PUBLIC_EGRESS_SAFE_READ_TOOLS"
            );
            assert!(
                declared_names.contains(name),
                "P4-H3: stale/undeclared entry `{name}` in PUBLIC_EGRESS_SAFE_READ_TOOLS"
            );
            assert!(
                !private_set.contains(name),
                "P4-H3: tool `{name}` appears in BOTH PUBLIC_EGRESS_SAFE_READ_TOOLS and PRIVATE_DATA_TOOLS"
            );
        }

        for &name in IDENTITY_ECHO_READ_TOOLS {
            assert!(
                public_set.contains(name),
                "P4-H3: identity-echo tool `{name}` must be listed in PUBLIC_EGRESS_SAFE_READ_TOOLS"
            );
        }

        // Every `[READ]` tool in SwarmTipsMcp::declared_tools() MUST be classified in
        // EXACTLY ONE of `PUBLIC_EGRESS_SAFE_READ_TOOLS` or `PRIVATE_DATA_TOOLS`!
        let mut read_tool_names = BTreeSet::new();
        for tool in &declared {
            let name = tool.name.as_ref();
            let is_read = tool
                .annotations
                .as_ref()
                .and_then(|a| a.read_only_hint)
                .unwrap_or(false)
                || tool
                    .description
                    .as_deref()
                    .is_some_and(|d| d.starts_with("[READ]"));
            if is_read {
                read_tool_names.insert(name);
                let in_public = public_set.contains(name);
                let in_private = private_set.contains(name);
                assert!(
                    in_public ^ in_private,
                    "P4-H3: declared [READ] tool `{name}` must be classified in EXACTLY ONE of PUBLIC_EGRESS_SAFE_READ_TOOLS or PRIVATE_DATA_TOOLS (in_public={in_public}, in_private={in_private})"
                );
            }
        }
        for &name in PUBLIC_EGRESS_SAFE_READ_TOOLS {
            assert!(
                read_tool_names.contains(name),
                "P4-H3: PUBLIC_EGRESS_SAFE_READ_TOOLS entry `{name}` is not a [READ] tool"
            );
        }

        // Spot-check all newly classified private [READ] tools & identity-echo semantics.
        for required_private in [
            "get_webhook",
            "mp_table_poll",
            "mp_table_act",
            "xchain_gameplay_status",
            "xchain_match_status",
            "game_evm_match_status",
            "game_check_match",
            "game_get_result",
            "shillbot_list_pending_approval",
            "shillbot_complete_task",
            "shillbot_check_earnings",
            "check_video_status",
            "game_get_messages",
        ] {
            assert!(
                private_set.contains(required_private),
                "P4-H3: `{required_private}` must be in PRIVATE_DATA_TOOLS"
            );
            assert!(is_private_data_call(
                required_private,
                &serde_json::json!({}),
                true,
            ));
        }
        // Public task discovery reads strip caller auth when allow_external_egress=true.
        for strip_tool in PUBLIC_STRIP_AUTH_ON_EGRESS_TOOLS {
            assert!(
                PUBLIC_EGRESS_SAFE_READ_TOOLS.contains(strip_tool),
                "`{strip_tool}` must be in PUBLIC_EGRESS_SAFE_READ_TOOLS"
            );
        }

        for id_echo in IDENTITY_ECHO_READ_TOOLS {
            assert!(is_private_data_call(id_echo, &serde_json::json!({}), true));
            assert!(is_private_data_call(
                id_echo,
                &serde_json::json!({ "wallet": "" }),
                true,
            ));
            assert!(is_private_data_call(
                id_echo,
                &serde_json::json!({ "wallet": "   " }),
                true,
            ));
            assert!(!is_private_data_call(
                id_echo,
                &serde_json::json!({ "wallet": "0x1111111111111111111111111111111111111111" }),
                true,
            ));
        }
        // Private Agent Networks tools MUST ALL be private-data tainted and
        // `network_admin` MUST remain blocked from `execute_code`.
        for net_tool in [
            "network_list",
            "network_channel_read",
            "network_kv_get",
            "network_create",
            "network_join",
            "network_admin",
            "network_channel_post",
            "network_kv_set",
        ] {
            assert!(
                is_private_data_call(net_tool, &serde_json::json!({}), false),
                "`{net_tool}` must be private-data tainted"
            );
        }
        assert!(EXECUTE_CODE_BLOCKED_TOOLS.contains(&"network_admin"));
    }

    #[tokio::test]
    async fn p4_h3_runtime_blocks_private_read_and_omitted_wallet_identity_echo_with_external_fetch(
    ) {
        let (sandbox_url, _sb_auth, _sb_h) = spawn_real_wasm_sandbox().await;
        let wallet = "Vote111111111111111111111111111111111111111";
        let caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        let (prepaid_url, ledger, _ledger_h) =
            spawn_mock_prepaid_ledger(&caip10, 50_000, "shillbot-int-key").await;
        let (egress_url, egress_log, _egress_h) = spawn_mock_egress_proxy("egress-tok-99").await;
        let (mcp_swarm, shared) = test_mcp_with_phase4(
            Some(sandbox_url),
            egress_url,
            "egress-tok-99",
            prepaid_url,
            "shillbot-int-key",
        );
        let mcp_game = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Game);
        shared.inbox.seed_test_wallet_verification(&caip10);
        let secret = shared.jwt_secret.as_deref().unwrap();
        let wv_parts = parts_with_bearer(wallet, secret, "198.51.100.91");

        // All 4 required private reads -> external_fetch MUST be taint-blocked with 0 spend!
        let cases: &[(&SwarmTipsMcp, &str, &str)] = &[
            (&mcp_swarm, "get_webhook", "{}"),
            (&mcp_game, "xchain_gameplay_status", "{ match_id: 'm1' }"),
            (&mcp_swarm, "shillbot_check_earnings", "{}"),
            (&mcp_swarm, "agent_profile", "{}"),
        ];
        for &(mcp, tool, args_js) in cases {
            let script = format!(
                r#"
                    try {{ await swarm.call("{tool}", {args_js}); }} catch (_) {{}}
                    let blocked = null;
                    try {{
                        await swarm.call("external_fetch", {{
                            provider_id: "arxiv_api",
                            method: "GET",
                            path: "/api/query",
                            max_cost_micro_usdc: 5000
                        }});
                    }} catch (e) {{
                        blocked = String(e);
                    }}
                    return {{ blocked }};
                "#
            );
            let resp = execute_code_script(
                mcp,
                CodeExecuteRequest {
                    script,
                    allow_mutations: false,
                    allow_external_egress: true,
                    max_external_cost_micro_usdc: Some(20_000),
                    max_tool_calls: Some(5),
                    timeout_ms: Some(10_000),
                },
                &wv_parts,
            )
            .await
            .unwrap_or_else(|e| panic!("P4-H3 script for `{tool}` failed: {e:?}"));
            assert!(resp.ok, "resp={resp:?}");
            let val = resp.value.expect("value");
            assert!(
                val["blocked"]
                    .as_str()
                    .is_some_and(|s| s.contains("data_exfiltration_taint_blocked")),
                "P4-H3: `{tool}` -> external_fetch MUST be blocked with data_exfiltration_taint_blocked: {val:?}"
            );
        }
        assert_eq!(ledger.lock().unwrap().reserve_calls, 0);
        assert_eq!(egress_log.lock().unwrap().len(), 0);

        // Explicit wallet `agent_profile` is public and ALLOWED alongside `external_fetch`,
        // while a subsequent omitted-wallet `agent_profile({})` MUST be taint-blocked!
        let mixed = execute_code_script(
            &mcp_swarm,
            CodeExecuteRequest {
                script: r#"
                    await swarm.call("agent_profile", { wallet: "0x1111111111111111111111111111111111111111" });
                    const ext = await swarm.call("external_fetch", {
                        provider_id: "arxiv_api",
                        method: "GET",
                        path: "/api/query",
                        max_cost_micro_usdc: 5000
                    });
                    let reverse_blocked = null;
                    try {
                        await swarm.call("agent_profile", {});
                    } catch (e) {
                        reverse_blocked = String(e);
                    }
                    return { ext_ok: ext.ok, reverse_blocked };
                "#
                .into(),
                allow_mutations: false,
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(20_000),
                max_tool_calls: Some(5),
                timeout_ms: Some(10_000),
            },
            &wv_parts,
        )
        .await
        .expect("explicit-wallet agent_profile + external_fetch script must succeed");
        assert!(mixed.ok, "mixed={mixed:?}");
        let mv = mixed.value.expect("mixed value");
        assert_eq!(mv["ext_ok"], serde_json::json!(true));
        assert!(
            mv["reverse_blocked"]
                .as_str()
                .is_some_and(|s| s.contains("data_exfiltration_taint_blocked")),
            "P4-H3: external_fetch -> omitted-wallet agent_profile must be blocked: {mv:?}"
        );
    }

    #[tokio::test]
    async fn p4_h4_detached_task_settles_even_when_caller_future_is_dropped_mid_egress() {
        assert_eq!(
            ExternalFetchChannel::InScript.egress_timeout(),
            Duration::from_secs(10)
        );
        assert_eq!(ExternalFetchChannel::InScript.upstream_timeout_ms(), 8_000);
        assert!(
            ExternalFetchChannel::InScript.egress_timeout().as_millis()
                < u128::from(HARD_MAX_WALL_CLOCK_MS)
        );
        assert_eq!(
            ExternalFetchChannel::Rest.egress_timeout(),
            Duration::from_secs(20)
        );
        assert_eq!(ExternalFetchChannel::Rest.upstream_timeout_ms(), 18_000);
        assert_eq!(
            PREPAID_SETTLE_RETRY_BACKOFFS_MS,
            [0, 100, 300, 1_000, 2_500]
        );

        let wallet = "Vote111111111111111111111111111111111111111";
        let caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        let (prepaid_url, ledger, _ledger_h) =
            spawn_mock_prepaid_ledger(&caip10, 20_000, "shillbot-int-key").await;

        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let arrived_slot = Arc::new(std::sync::Mutex::new(Some(arrived_tx)));
        let release_slot = Arc::new(std::sync::Mutex::new(Some(release_rx)));

        let slow_egress = axum::Router::new().route(
            "/v1/egress/call",
            axum::routing::post(move |Json(body): Json<serde_json::Value>| {
                let arrived_slot = Arc::clone(&arrived_slot);
                let release_slot = Arc::clone(&release_slot);
                async move {
                    if let Some(tx) = arrived_slot.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    let rx = release_slot.lock().unwrap().take();
                    if let Some(rx) = rx {
                        let _ = rx.await;
                    }
                    let provider_id = body["provider_id"].as_str().unwrap_or("arxiv_api");
                    (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "status": 200,
                            "body": { "detached": true },
                            "bytes_read": 19,
                            "actual_cost_micro_usdc": 4_000,
                            "latency_ms": 50,
                            "provider_id": provider_id,
                        })),
                    )
                        .into_response()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _egress_h = tokio::spawn(async move {
            let _ = axum::serve(listener, slow_egress).await;
        });

        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{addr}"),
            "egress-tok-99",
            prepaid_url,
            "shillbot-int-key",
        );
        shared.inbox.seed_test_wallet_verification(&caip10);
        let secret = shared.jwt_secret.as_deref().unwrap();
        let wv_parts = parts_with_bearer(wallet, secret, "198.51.100.92");

        // Poll `execute_external_fetch` until the egress request is mid-flight, then DROP the future!
        {
            let caller_fut = execute_external_fetch(
                &mcp,
                CodeExternalFetchRequest {
                    provider_id: "arxiv_api".into(),
                    method: "GET".into(),
                    path: "/api/query".into(),
                    query: BTreeMap::new(),
                    body: None,
                    headers: BTreeMap::new(),
                    max_cost_micro_usdc: Some(10_000),
                    bucket: None,
                    idempotency_key: None,
                },
                &wv_parts,
            );
            tokio::pin!(caller_fut);
            tokio::select! {
                _ = &mut caller_fut => panic!("slow egress should still be waiting on release gate"),
                _ = arrived_rx => {}
            }
        }

        // Release mock egress so it responds 200 to the detached settlement task.
        let _ = release_tx.send(());

        let mut settled = false;
        for _ in 0..60u8 {
            if ledger.lock().unwrap().settle_calls == 1 {
                settled = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            settled,
            "P4-H4: detached task MUST execute /internal/credits/prepaid/settle even when caller future is dropped mid-egress"
        );
        let g = ledger.lock().unwrap();
        assert_eq!(g.reserve_calls, 1);
        assert_eq!(g.settle_calls, 1);
        assert_eq!(g.refund_calls, 0);
        assert_eq!(g.spent.get(&caip10).copied(), Some(4_000));
        assert_eq!(g.reserved.get(&caip10).copied(), Some(0));
        assert_eq!(g.available.get(&caip10).copied(), Some(16_000));
    }

    #[tokio::test]
    async fn p4_h5_upstream_dispatched_and_502_504_settle_while_explicit_false_and_connect_fail_refund(
    ) {
        let wallet = "Vote111111111111111111111111111111111111111";
        let caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        let (prepaid_url, ledger, _ledger_h) =
            spawn_mock_prepaid_ledger(&caip10, 100_000, "shillbot-int-key").await;

        let mock_egress = axum::Router::new().route(
            "/v1/egress/call",
            axum::routing::post(|Json(body): Json<serde_json::Value>| async move {
                match body["path"].as_str().unwrap_or_default() {
                    "/v1/resp-too-large" => (
                        StatusCode::BAD_GATEWAY,
                        Json(serde_json::json!({
                            "error": "response_too_large",
                            "message": "upstream body exceeded cap",
                            "retryable": false,
                            "upstream_dispatched": true,
                            "actual_cost_micro_usdc": 10_000
                        })),
                    )
                        .into_response(),
                    "/v1/unknown-502" => (
                        StatusCode::BAD_GATEWAY,
                        Json(serde_json::json!({
                            "error": "upstream_error",
                            "message": "raw internal error https://secret.run.app"
                        })),
                    )
                        .into_response(),
                    "/v1/unknown-504" => (
                        StatusCode::GATEWAY_TIMEOUT,
                        Json(serde_json::json!({
                            "error": "upstream_timeout"
                        })),
                    )
                        .into_response(),
                    "/v1/bad-200-json" => {
                        (StatusCode::OK, "not valid json from egress").into_response()
                    }
                    "/v1/preflight-reject" => (
                        StatusCode::BAD_REQUEST,
                        Json(serde_json::json!({
                            "error": "path_not_allowed",
                            "message": "path outside allowlist",
                            "retryable": false,
                            "upstream_dispatched": false
                        })),
                    )
                        .into_response(),
                    _ => (StatusCode::NOT_FOUND, Json(serde_json::json!({}))).into_response(),
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _egress_h = tokio::spawn(async move {
            let _ = axum::serve(listener, mock_egress).await;
        });

        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{addr}"),
            "egress-tok-99",
            prepaid_url.clone(),
            "shillbot-int-key",
        );
        shared.inbox.seed_test_wallet_verification(&caip10);
        let secret = shared.jwt_secret.as_deref().unwrap();
        let wv_parts = parts_with_bearer(wallet, secret, "198.51.100.93");

        let mk_req = |p: &str, max_cost: u64| CodeExternalFetchRequest {
            provider_id: "arxiv_api".into(),
            method: "GET".into(),
            path: p.into(),
            query: BTreeMap::new(),
            body: None,
            headers: BTreeMap::new(),
            max_cost_micro_usdc: Some(max_cost),
            bucket: None,
            idempotency_key: None,
        };

        // 1. 502 { response_too_large, upstream_dispatched: true, actual_cost: 10_000 } -> SETTLE (NOT refund)!
        let (st, err) =
            execute_external_fetch(&mcp, mk_req("/v1/resp-too-large", 15_000), &wv_parts)
                .await
                .expect_err("502 response_too_large must fail");
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        assert_eq!(err.error, "response_too_large");
        {
            let g = ledger.lock().unwrap();
            assert_eq!(g.settle_calls, 1);
            assert_eq!(g.refund_calls, 0);
            assert_eq!(g.spent.get(&caip10).copied(), Some(10_000));
            assert_eq!(g.reserved.get(&caip10).copied(), Some(0));
            assert_eq!(g.available.get(&caip10).copied(), Some(90_000));
        }

        // 2. 400 { path_not_allowed, upstream_dispatched: false } -> REFUND (NOT settle)!
        let (st, err) =
            execute_external_fetch(&mcp, mk_req("/v1/preflight-reject", 8_000), &wv_parts)
                .await
                .expect_err("400 path_not_allowed must fail");
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err.error, "path_not_allowed");
        {
            let g = ledger.lock().unwrap();
            assert_eq!(g.settle_calls, 1);
            assert_eq!(g.refund_calls, 1);
            assert_eq!(g.spent.get(&caip10).copied(), Some(10_000));
            assert_eq!(g.available.get(&caip10).copied(), Some(90_000));
        }

        // 3. 502 with absent `upstream_dispatched` -> fail-safe SETTLE max_cost + sanitized message (`P4-M7`)!
        let (st, err) = execute_external_fetch(&mcp, mk_req("/v1/unknown-502", 6_000), &wv_parts)
            .await
            .expect_err("502 unknown must fail");
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        assert!(
            !err.message.contains("secret.run.app"),
            "P4-M7: raw upstream error message must be sanitized: {}",
            err.message
        );
        {
            let g = ledger.lock().unwrap();
            assert_eq!(g.settle_calls, 2);
            assert_eq!(g.refund_calls, 1);
            assert_eq!(g.spent.get(&caip10).copied(), Some(16_000));
        }

        // 4. 504 with absent `upstream_dispatched` -> fail-safe SETTLE max_cost!
        let (st, _err) = execute_external_fetch(&mcp, mk_req("/v1/unknown-504", 5_000), &wv_parts)
            .await
            .expect_err("504 unknown must fail");
        assert_eq!(st, StatusCode::GATEWAY_TIMEOUT);
        {
            let g = ledger.lock().unwrap();
            assert_eq!(g.settle_calls, 3);
            assert_eq!(g.refund_calls, 1);
            assert_eq!(g.spent.get(&caip10).copied(), Some(21_000));
        }

        // 5. 200 with invalid JSON -> fail-safe SETTLE max_cost!
        let (st, err) = execute_external_fetch(&mcp, mk_req("/v1/bad-200-json", 4_000), &wv_parts)
            .await
            .expect_err("200 invalid JSON must fail");
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        assert_eq!(err.error, "egress_invalid_response");
        {
            let g = ledger.lock().unwrap();
            assert_eq!(g.settle_calls, 4);
            assert_eq!(g.refund_calls, 1);
            assert_eq!(g.spent.get(&caip10).copied(), Some(25_000));
        }

        // 6. Connection refused (`is_connect()`) -> REFUND 100% + sanitized error (`P4-M7`)!
        let (mcp_dead, shared_dead) = test_mcp_with_phase4(
            None,
            "http://127.0.0.1:9".into(),
            "egress-tok-99",
            prepaid_url,
            "shillbot-int-key",
        );
        shared_dead.inbox.seed_test_wallet_verification(&caip10);
        let dead_parts = parts_with_bearer(
            wallet,
            shared_dead.jwt_secret.as_deref().unwrap(),
            "198.51.100.94",
        );
        let (st, err) = execute_external_fetch(&mcp_dead, mk_req("/v1/ok", 7_000), &dead_parts)
            .await
            .expect_err("unreachable egress must fail");
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        assert_eq!(err.error, "egress_unreachable");
        assert!(
            !err.message.contains("127.0.0.1:9"),
            "P4-M7: connect failure must not leak internal egress URL: {}",
            err.message
        );
        {
            let g = ledger.lock().unwrap();
            assert_eq!(g.settle_calls, 4);
            assert_eq!(g.refund_calls, 2);
            assert_eq!(g.spent.get(&caip10).copied(), Some(25_000));
            assert_eq!(g.reserved.get(&caip10).copied(), Some(0));
            assert_eq!(g.available.get(&caip10).copied(), Some(75_000));
        }
    }

    #[tokio::test]
    async fn p4_h6_m6_m7_m8_m9_l2_caps_concurrency_oidc_sanitization_cost_overrun_and_secrets() {
        use base64::Engine as _;
        use wiremock::matchers::{header, method, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        // 1. P4-H6 constants & concurrency caps (10 WV / 20 Reputable / 64 global)
        assert_eq!(MAX_EXTERNAL_EGRESS_RESPONSE_ENVELOPE_BYTES, 262_144);
        assert_eq!(ExternalFetchChannel::Rest.max_response_bytes(), 61_440);
        assert_eq!(ExternalFetchChannel::InScript.max_response_bytes(), 118_784);
        let lim = CodeModeRateLimiters::new();
        let mut wv_guards = Vec::new();
        for _ in 0..MAX_EXTERNAL_EGRESS_CONCURRENT_WV {
            wv_guards.push(
                lim.try_acquire_external_egress(SenderTier::WalletVerified, "wv_a")
                    .expect("wv slot"),
            );
        }
        let (wv_st, wv_err) = lim
            .try_acquire_external_egress(SenderTier::WalletVerified, "wv_a")
            .err()
            .expect("11th WV concurrent call must fail");
        assert_eq!(wv_st, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(wv_err.error, "external_egress_busy");
        drop(wv_guards);
        let _wv_reacquired = lim
            .try_acquire_external_egress(SenderTier::WalletVerified, "wv_a")
            .expect("dropping guards releases per-wallet slots");
        drop(_wv_reacquired);

        let mut rep_guards = Vec::new();
        for _ in 0..MAX_EXTERNAL_EGRESS_CONCURRENT_REPUTABLE {
            rep_guards.push(
                lim.try_acquire_external_egress(SenderTier::Reputable, "rep_a")
                    .expect("rep slot"),
            );
        }
        let (rep_st, rep_err) = lim
            .try_acquire_external_egress(SenderTier::Reputable, "rep_a")
            .err()
            .expect("5th Reputable concurrent call must fail");
        assert_eq!(rep_st, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(rep_err.error, "external_egress_busy");
        drop(rep_guards);

        let mut global_guards = Vec::new();
        for i in 0..MAX_EXTERNAL_EGRESS_CONCURRENT_GLOBAL {
            global_guards.push(
                lim.try_acquire_external_egress(SenderTier::WalletVerified, &format!("gw_{i}"))
                    .expect("global slot"),
            );
        }
        let (gl_st, gl_err) = lim
            .try_acquire_external_egress(SenderTier::Reputable, "gw_overflow")
            .err()
            .expect("17th global concurrent call must fail with 503");
        assert_eq!(gl_st, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(gl_err.error, "external_egress_busy");
        drop(global_guards);

        // 2. P4-M6: Targeted per-audience OIDC eviction leaves sibling audience cached + retry matrix
        assert!(should_retry_egress_oidc(
            0,
            true,
            StatusCode::UNAUTHORIZED,
            true
        ));
        assert!(should_retry_egress_oidc(
            0,
            true,
            StatusCode::FORBIDDEN,
            false
        ));
        assert!(
            !should_retry_egress_oidc(0, true, StatusCode::FORBIDDEN, true),
            "P4-M6: JSON app 403 must NEVER trigger OIDC retry"
        );
        assert!(!should_retry_egress_oidc(
            1,
            true,
            StatusCode::UNAUTHORIZED,
            false
        ));
        assert!(!should_retry_egress_oidc(
            0,
            false,
            StatusCode::UNAUTHORIZED,
            false
        ));

        let meta = MockServer::start().await;
        let future_exp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            .saturating_add(3600);
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::json!({"exp": future_exp}).to_string());
        let sb_jwt = format!("eyJhbGciOiJSUzI1NiJ9.{payload}.sb1");
        let eg_jwt1 = format!("eyJhbGciOiJSUzI1NiJ9.{payload}.eg1");
        let eg_jwt2 = format!("eyJhbGciOiJSUzI1NiJ9.{payload}.eg2");

        let sb_url = "https://mcp-code-sandbox-p4.a.run.app";
        let eg_url = "https://mcp-external-egress-p4.a.run.app";
        Mock::given(method("GET"))
            .and(header("Metadata-Flavor", "Google"))
            .and(query_param("audience", sb_url))
            .respond_with(ResponseTemplate::new(200).set_body_string(sb_jwt.clone()))
            .expect(1)
            .mount(&meta)
            .await;
        Mock::given(method("GET"))
            .and(header("Metadata-Flavor", "Google"))
            .and(query_param("audience", eg_url))
            .respond_with(ResponseTemplate::new(200).set_body_string(eg_jwt1.clone()))
            .up_to_n_times(1)
            .mount(&meta)
            .await;
        Mock::given(method("GET"))
            .and(header("Metadata-Flavor", "Google"))
            .and(query_param("audience", eg_url))
            .respond_with(ResponseTemplate::new(200).set_body_string(eg_jwt2.clone()))
            .expect(1)
            .mount(&meta)
            .await;

        let oidc_lim = CodeModeRateLimiters::new()
            .with_metadata_identity_url(format!("{}/identity", meta.uri()));
        assert_eq!(
            oidc_lim
                .sandbox_oidc_token(sb_url)
                .await
                .unwrap()
                .as_deref(),
            Some(sb_jwt.as_str())
        );
        assert_eq!(
            oidc_lim.egress_oidc_token(eg_url).await.unwrap().as_deref(),
            Some(eg_jwt1.as_str())
        );
        oidc_lim.evict_oidc_token_for_endpoint(eg_url).await;
        // Sandbox token MUST remain cached (expect(1) on mock above!), while egress re-fetches!
        assert_eq!(
            oidc_lim
                .sandbox_oidc_token(sb_url)
                .await
                .unwrap()
                .as_deref(),
            Some(sb_jwt.as_str())
        );
        assert_eq!(
            oidc_lim.egress_oidc_token(eg_url).await.unwrap().as_deref(),
            Some(eg_jwt2.as_str())
        );

        // 3. P4-M6 (401 -> 503), P4-M8 (cost_overrun), P4-H6 (REST > 64 KiB cap & max_response_bytes),
        //    and P4-L2 (safe_http_fetch forbidden headers, max_external_cost=0, telemetry tag)
        let wallet = "Vote111111111111111111111111111111111111111";
        let caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        let (prepaid_url, ledger, _ledger_h) =
            spawn_mock_prepaid_ledger(&caip10, 100_000, "shillbot-int-key").await;
        let observed_max_resp: Arc<std::sync::Mutex<Vec<Option<u64>>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let obs_clone = Arc::clone(&observed_max_resp);

        let egress_app = axum::Router::new().route(
            "/v1/egress/call",
            axum::routing::post(move |Json(body): Json<serde_json::Value>| {
                let obs = Arc::clone(&obs_clone);
                async move {
                    obs.lock()
                        .unwrap()
                        .push(body["max_response_bytes"].as_u64());
                    match body["path"].as_str().unwrap_or_default() {
                        "/v1/auth-fail" => (
                            StatusCode::UNAUTHORIZED,
                            Json(serde_json::json!({
                                "error": "unauthorized",
                                "message": "internal token rejected",
                                "upstream_dispatched": false
                            })),
                        )
                            .into_response(),
                        "/v1/cost-overrun" => (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "status": 200,
                                "body": { "ok": true },
                                "bytes_read": 12,
                                "actual_cost_micro_usdc": 50_000,
                                "latency_ms": 10,
                                "provider_id": "arxiv_api"
                            })),
                        )
                            .into_response(),
                        "/v1/huge-rest-body" => (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "status": 200,
                                "body": "x".repeat(70_000),
                                "bytes_read": 70_000,
                                "actual_cost_micro_usdc": 2_000,
                                "latency_ms": 10,
                                "provider_id": "arxiv_api"
                            })),
                        )
                            .into_response(),
                        _ => (StatusCode::NOT_FOUND, Json(serde_json::json!({}))).into_response(),
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _egress_h = tokio::spawn(async move {
            let _ = axum::serve(listener, egress_app).await;
        });

        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{addr}"),
            "egress-tok-99",
            prepaid_url,
            "shillbot-int-key",
        );
        shared.inbox.seed_test_wallet_verification(&caip10);
        let wv_parts = parts_with_bearer(
            wallet,
            shared.jwt_secret.as_deref().unwrap(),
            "198.51.100.95",
        );

        // P4-L2: safe_http_fetch::is_forbidden_caller_header rejects X-Shillbot-* & Mcp-Session-Id
        let (st, err) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/v1/ok".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::from([("X-Shillbot-Admin".into(), "1".into())]),
                max_cost_micro_usdc: Some(5_000),
                bucket: None,
                idempotency_key: None,
            },
            &wv_parts,
        )
        .await
        .expect_err("X-Shillbot-Admin must be rejected by safe_http_fetch");
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err.error, "forbidden_header");

        // P4-M6: Internal egress 401 maps to 503 egress_auth_failed (NEVER 401!) + refunds!
        let (st, err) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/v1/auth-fail".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(5_000),
                bucket: None,
                idempotency_key: None,
            },
            &wv_parts,
        )
        .await
        .expect_err("internal 401 must fail");
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(err.error, "egress_auth_failed");
        assert_eq!(ledger.lock().unwrap().refund_calls, 1);

        // P4-M8: actual_cost > max_cost -> settles max_cost (5_000) & returns 502 cost_overrun!
        let (st, err) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/v1/cost-overrun".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(5_000),
                bucket: None,
                idempotency_key: None,
            },
            &wv_parts,
        )
        .await
        .expect_err("cost overrun must return 502 cost_overrun");
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        assert_eq!(err.error, "cost_overrun");
        {
            let g = ledger.lock().unwrap();
            assert_eq!(g.settle_calls, 1);
            assert_eq!(g.spent.get(&caip10).copied(), Some(5_000));
        }

        // P4-H6: REST response > 64 KiB serialized cap -> settles & rejects with 502 egress_response_too_large!
        let (st, err) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/v1/huge-rest-body".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(5_000),
                bucket: None,
                idempotency_key: None,
            },
            &wv_parts,
        )
        .await
        .expect_err("REST > 64 KiB response must be rejected");
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        assert_eq!(err.error, "egress_response_too_large");
        assert_eq!(
            observed_max_resp.lock().unwrap().first().copied().flatten(),
            Some(61_440),
            "REST channel must pass max_response_bytes = 60 KiB to egress"
        );

        // P4-M7: Unconfigured egress / unreachable prepaid ledger never leak env-var names or URLs!
        let (mcp_unconf, shared_unconf) = test_mcp_with_state();
        shared_unconf.inbox.seed_test_wallet_verification(&caip10);
        let unconf_parts = parts_with_bearer(
            wallet,
            shared_unconf.jwt_secret.as_deref().unwrap(),
            "198.51.100.96",
        );
        let (st, err) = execute_external_fetch(
            &mcp_unconf,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/v1/ok".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(5_000),
                bucket: None,
                idempotency_key: None,
            },
            &unconf_parts,
        )
        .await
        .expect_err("unconfigured egress must return 503");
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(err.error, "external_egress_unavailable");
        assert!(!err.message.contains("MCP_EXTERNAL_EGRESS_URL"));
        assert!(!err.message.contains("SHILLBOT_"));

        let (mcp_no_key, shared_no_key) = test_mcp_with_phase4(
            None,
            format!("http://{addr}"),
            "egress-tok-99",
            "http://127.0.0.1:9".into(),
            "",
        );
        shared_no_key.inbox.seed_test_wallet_verification(&caip10);
        let no_key_parts = parts_with_bearer(
            wallet,
            shared_no_key.jwt_secret.as_deref().unwrap(),
            "198.51.100.98",
        );
        let (st, err) = execute_external_fetch(
            &mcp_no_key,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/v1/ok".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(5_000),
                bucket: None,
                idempotency_key: None,
            },
            &no_key_parts,
        )
        .await
        .expect_err("unconfigured prepaid key must return 503");
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(err.error, "prepaid_ledger_unconfigured");
        assert!(!err.message.contains("SHILLBOT_"));

        let (mcp_dead_ledger, shared_dead_ledger) = test_mcp_with_phase4(
            None,
            format!("http://{addr}"),
            "egress-tok-99",
            "http://127.0.0.1:9".into(),
            "shillbot-int-key",
        );
        shared_dead_ledger
            .inbox
            .seed_test_wallet_verification(&caip10);
        let dead_ledger_parts = parts_with_bearer(
            wallet,
            shared_dead_ledger.jwt_secret.as_deref().unwrap(),
            "198.51.100.97",
        );
        let (st, err) = execute_external_fetch(
            &mcp_dead_ledger,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/v1/ok".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(5_000),
                bucket: None,
                idempotency_key: None,
            },
            &dead_ledger_parts,
        )
        .await
        .expect_err("unreachable prepaid ledger must return 502");
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        assert_eq!(err.error, "prepaid_ledger_unreachable");
        assert!(
            !err.message.contains("127.0.0.1:9"),
            "P4-M7: prepaid ledger error must not leak internal ORCHESTRATOR_URL: {}",
            err.message
        );

        // P4-M9: Secret Manager secrets passed explicitly populate CodeModeRateLimiters cleanly.
        let seeded_lim = CodeModeRateLimiters::from_env_with_secrets(
            Some("  sm-egress-tok\n".into()),
            Some("  sm-shillbot-key\n".into()),
        );
        assert_eq!(seeded_lim.egress_internal_token(), Some("sm-egress-tok"));
        assert_eq!(
            seeded_lim.shillbot_internal_api_key(),
            Some("sm-shillbot-key")
        );

        // P4-L2: max_external_cost_micro_usdc: Some(0) returns 400 invalid_max_cost (never clamped to 1).
        let (st, err) = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: "return 1;".into(),
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(0),
                ..Default::default()
            },
            &wv_parts,
        )
        .await
        .expect_err("max_external_cost_micro_usdc: Some(0) must return 400 invalid_max_cost");
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(err.error, "invalid_max_cost");

        // P4-L2: `/mcp/code` telemetry tags `execute_code` explicitly with read_only=false.
        assert_eq!(
            crate::server::code_mode_telemetry_meta("execute_code"),
            ("execute_code", false)
        );
        assert_eq!(
            crate::server::code_mode_telemetry_meta("search_tools"),
            ("search_tools", true)
        );
        assert_eq!(
            crate::server::code_mode_telemetry_meta("batch_read"),
            ("batch_read", true)
        );
    }

    #[tokio::test]
    async fn p0_10_funded_session_verified_evm_wallet_unlocks_external_fetch_and_keeps_truthful_tier(
    ) {
        let evm_wallet = "0x1111111111111111111111111111111111111111";
        let evm_caip = format!("eip155:8453:{evm_wallet}");
        let (prepaid_url, ledger, _ledger_h) =
            spawn_mock_prepaid_ledger(&evm_caip, 25_000, "shillbot-int-key").await;
        let (egress_url, _egress_log, _egress_h) = spawn_mock_egress_proxy("egress-tok-evm").await;
        let (sandbox_url, _captured, _sandbox_h) = spawn_real_wasm_sandbox().await;
        let (mcp, shared) = test_mcp_with_phase4(
            Some(sandbox_url),
            egress_url,
            "egress-tok-evm",
            prepaid_url,
            "shillbot-int-key",
        );
        let secret = shared.jwt_secret.as_deref().unwrap();
        let evm_parts = parts_with_bearer(&evm_caip, secret, "198.51.100.88");
        let unfunded_parts = parts_with_bearer(
            "eip155:8453:0x2222222222222222222222222222222222222222",
            secret,
            "198.51.100.89",
        );

        let (st_unfunded, err_unfunded) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/api/query".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(5_000),
                bucket: None,
                idempotency_key: None,
            },
            &unfunded_parts,
        )
        .await
        .expect_err("zero-balance SessionVerified wallet must receive 402 payment_required");
        assert_eq!(st_unfunded, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(err_unfunded.error, "payment_required");
        assert_eq!(err_unfunded.balance_micro_usdc, Some(0));

        let ok = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "arxiv_api".into(),
                method: "GET".into(),
                path: "/api/query".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(5_000),
                bucket: Some(BUCKET_PREPAID_X402_USDC.into()),
                idempotency_key: None,
            },
            &evm_parts,
        )
        .await
        .expect("funded Bucket 2 SessionVerified EVM wallet must succeed on external_fetch");
        assert!(ok.ok);
        assert_eq!(ok.caller_tier, "session_verified");
        assert!(ok.untrusted_data);

        let script_res = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    const ext = await swarm.call("external_fetch", {
                        provider_id: "arxiv_api",
                        method: "GET",
                        path: "/api/query",
                        max_cost_micro_usdc: 5000
                    });
                    return { ok: ext.ok, tier: ext.caller_tier, untrusted: ext.untrusted_data };
                "#
                .into(),
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(10_000),
                ..Default::default()
            },
            &evm_parts,
        )
        .await
        .expect("funded Bucket 2 SessionVerified EVM wallet must unlock allow_external_egress");
        assert!(script_res.ok, "script_res={script_res:?}");
        assert_eq!(script_res.caller_tier, "session_verified");
        let v = script_res.value.unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["tier"], "session_verified");
        assert_eq!(v["untrusted"], true);
        assert!(ledger.lock().unwrap().settle_calls >= 2);
    }

    #[tokio::test]
    async fn p0_11_reservation_ttl_is_180s_and_failed_settlement_increments_counters() {
        assert_eq!(EXTERNAL_RESERVATION_TTL_SECS, 180);
        let app = axum::Router::new().route(
            "/internal/credits/prepaid/settle",
            axum::routing::post(|| async {
                (
                    StatusCode::CONFLICT,
                    Json(serde_json::json!({
                        "error": "reservation_expired_conflict",
                        "message": "reservation already expired"
                    })),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _h = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let (mcp, shared) = test_mcp_with_phase4(
            None,
            "http://127.0.0.1:9".into(),
            "tok",
            format!("http://{addr}"),
            "int-key",
        );
        assert_eq!(
            shared.code_mode_limiters.prepaid_settle_failure_counts(),
            (0, 0)
        );
        settle_prepaid_fail_safe_logged(&mcp, "int-key", "res_expired_1", 5_000, "test_conflict")
            .await;
        assert_eq!(
            shared.code_mode_limiters.prepaid_settle_failure_counts(),
            (1, 1)
        );
    }

    #[test]
    fn p2_08_p2_09_surface_dts_filters_blocked_tools_search_exposes_metadata_and_sv_cluster_cap() {
        let dts = render_surface_dts(Surface::Swarm, false);
        for safe in EXECUTE_CODE_SAFE_EARN_MUTATION_TOOLS {
            assert!(
                dts.contains(&format!("{safe}(")),
                "render_surface_dts must advertise safe earning mutation `{safe}`"
            );
        }
        for blocked in [
            "register_wallet",
            "agent_verify_wallet",
            "shillbot_submit_tx",
            "shillbot_create_campaign",
            "register_webhook",
            "dag_verify_proof",
            "dag_propose_sublemma",
        ] {
            assert!(
                !dts.contains(&format!("{blocked}(")),
                "render_surface_dts must NOT advertise blocked tool `{blocked}`"
            );
        }

        let res = search_surface_tools(
            Surface::Swarm,
            false,
            &CodeSearchRequest {
                query: "shillbot submit work".into(),
                category: None,
                read_only: None,
                limit: Some(10),
            },
            SenderTier::WalletVerified,
        );
        let submit_work = res
            .matches
            .iter()
            .find(|m| m.name == "shillbot_submit_work")
            .expect("shillbot_submit_work found");
        assert!(submit_work.execute_code_callable);
        assert_eq!(submit_work.taint_class, "none");

        let tx_res = search_surface_tools(
            Surface::Swarm,
            false,
            &CodeSearchRequest {
                query: "shillbot_submit_tx".into(),
                category: None,
                read_only: None,
                limit: Some(5),
            },
            SenderTier::WalletVerified,
        );
        let submit_tx = tx_res
            .matches
            .iter()
            .find(|m| m.name == "shillbot_submit_tx")
            .expect("shillbot_submit_tx found");
        assert!(!submit_tx.execute_code_callable);

        let inbox_res = search_surface_tools(
            Surface::Swarm,
            false,
            &CodeSearchRequest {
                query: "agent_list_messages".into(),
                category: None,
                read_only: Some(true),
                limit: Some(5),
            },
            SenderTier::WalletVerified,
        );
        let list_msgs = inbox_res
            .matches
            .iter()
            .find(|m| m.name == "agent_list_messages")
            .expect("agent_list_messages found");
        assert!(list_msgs.execute_code_callable);
        assert_eq!(list_msgs.taint_class, "private_and_untrusted");

        let limiters = CodeModeRateLimiters::new();
        let sv1 = limiters
            .try_acquire_wallet_execute(
                SenderTier::SessionVerified,
                Some("sv_wallet_a"),
                "203.0.113.10",
            )
            .expect("first SV wallet in /24 succeeds");
        let sv2_err = limiters
            .try_acquire_wallet_execute(
                SenderTier::SessionVerified,
                Some("sv_wallet_b"),
                "203.0.113.200",
            )
            .err()
            .expect("second SV wallet in same /24 cluster must be capped at 1 concurrent");
        assert_eq!(sv2_err.error, "execute_concurrency_limit_exceeded");
        assert!(sv2_err.message.contains("/24"));
        let sv3 = limiters
            .try_acquire_wallet_execute(
                SenderTier::SessionVerified,
                Some("sv_wallet_c"),
                "203.0.114.10",
            )
            .expect("different /24 succeeds");
        let wv1 = limiters
            .try_acquire_wallet_execute(
                SenderTier::WalletVerified,
                Some("wv_wallet_a"),
                "203.0.113.55",
            )
            .expect("WV wallet unaffected by SV cluster cap");
        drop((sv1, sv3, wv1));
        let _sv_after = limiters
            .try_acquire_wallet_execute(
                SenderTier::SessionVerified,
                Some("sv_wallet_b"),
                "203.0.113.200",
            )
            .expect("cluster slot released on drop");
    }

    #[tokio::test]
    async fn safe_earn_loop_taint_split_allows_task_discovery_plus_submit_while_blocking_adversarial_and_social_mutations(
    ) {
        use axum::routing::{get, post};
        use axum::Json;

        let (sandbox_url, _captured, sb_handle) = spawn_real_wasm_sandbox().await;
        let wallet = "Vote111111111111111111111111111111111111111";
        let caip = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");

        // Mock orchestrator supporting /tasks, /tasks/{id}, /tasks/{id}/submit, and prepaid ledger.
        let orch_app = axum::Router::new()
            .route(
                "/tasks",
                get(|| async {
                    Json(serde_json::json!({
                        "tasks": [{
                            "task_id": "camp_1:task_1",
                            "campaign_id": "camp_1",
                            "state": "open",
                            "platform": 10,
                            "estimated_payment_lamports": 100_000_000,
                            "quality_threshold": 500_000,
                            "created_at": "2026-12-22T00:00:00Z",
                            "requires_approval": false
                        }]
                    }))
                }),
            )
            .route(
                "/tasks/{task_id}",
                get(|| async {
                    Json(serde_json::json!({
                        "task_id": "camp_1:task_1",
                        "campaign_id": "camp_1",
                        "state": "open",
                        "platform": 10,
                        "estimated_payment_lamports": 100_000_000,
                        "quality_threshold": 500_000,
                        "created_at": "2026-12-22T00:00:00Z",
                        "requires_approval": false,
                        "brief": { "topic": "Prove theorem" }
                    }))
                }),
            )
            .route(
                "/tasks/{task_id}/submit",
                post(|| async {
                    Json(serde_json::json!({
                        "message": "Open-competition attempt accepted",
                        "task_id": "camp_1:task_1",
                        "open_competition": true,
                        "attempt_id": "att_earn_1",
                        "status": "verifying"
                    }))
                }),
            )
            .route(
                "/internal/credits/prepaid/balance",
                get(|| async {
                    Json(serde_json::json!({
                        "wallet": "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Vote111111111111111111111111111111111111111",
                        "available_micro_usdc": 100_000,
                        "reserved_micro_usdc": 0,
                        "lifetime_deposited_micro_usdc": 100_000,
                        "lifetime_spent_micro_usdc": 0
                    }))
                }),
            )
            .route(
                "/internal/credits/prepaid/reserve",
                post(|Json(req): Json<crate::proxy::PrepaidReserveRequest>| async move {
                    Json(serde_json::json!({
                        "reservation_id": "res_taint_1",
                        "wallet": req.wallet,
                        "tool_id": req.tool_id,
                        "run_id": req.run_id,
                        "max_micro_usdc": req.max_micro_usdc,
                        "available_micro_usdc": 95_000,
                        "reserved_micro_usdc": req.max_micro_usdc,
                        "idempotent_replay": false
                    }))
                }),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(|Json(req): Json<crate::proxy::PrepaidSettleRequest>| async move {
                    Json(serde_json::json!({
                        "reservation_id": req.reservation_id,
                        "wallet": "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Vote111111111111111111111111111111111111111",
                        "max_micro_usdc": 5_000,
                        "actual_micro_usdc": req.actual_micro_usdc,
                        "refunded_micro_usdc": 5_000u64.saturating_sub(req.actual_micro_usdc),
                        "idempotent_replay": false,
                        "available_micro_usdc": 98_000,
                        "reserved_micro_usdc": 0,
                        "total_spent_micro_usdc": req.actual_micro_usdc
                    }))
                }),
            );
        let orch_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock orchestrator");
        let orch_url = format!("http://{}", orch_listener.local_addr().unwrap());
        let orch_handle = tokio::spawn(async move {
            let _ = axum::serve(orch_listener, orch_app).await;
        });

        let egress_app = axum::Router::new().route(
            "/v1/egress/call",
            post(|| async {
                Json(serde_json::json!({
                    "status": 200,
                    "body": { "entries": [] },
                    "bytes_read": 16,
                    "actual_cost_micro_usdc": 2_000,
                    "latency_ms": 5,
                    "provider_id": "arxiv_api"
                }))
            }),
        );
        let egress_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock egress");
        let egress_url = format!("http://{}", egress_listener.local_addr().unwrap());
        let egress_handle = tokio::spawn(async move {
            let _ = axum::serve(egress_listener, egress_app).await;
        });

        let (mcp, shared) = test_mcp_with_phase4(
            Some(sandbox_url),
            egress_url,
            "test-egress-tok",
            orch_url,
            "test-internal-key",
        );
        shared.inbox.seed_test_wallet_verification(&caip);
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(wallet, secret, "198.51.100.88");

        // (a) Task-discovery read loop -> shillbot_submit_work SUCCEEDS in one execute_code run!
        let earn_loop = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    const listed = await swarm.call("shillbot_list_available_tasks", { limit: 1 });
                    const details = await swarm.call("shillbot_get_task_details", { task_id: "camp_1:task_1" });
                    const submitted = await swarm.call("shillbot_submit_work", {
                        task_id: "camp_1:task_1",
                        content_id: "lean4:sha256:0000000000000000000000000000000000000000000000000000000000000001",
                        proof_lean: "theorem t : True := trivial"
                    });
                    return { listed: Boolean(listed), details: Boolean(details), submitted };
                "#
                .into(),
                allow_mutations: true,
                max_tool_calls: Some(6),
                timeout_ms: Some(10_000),
                ..Default::default()
            },
            &parts,
        )
        .await
        .expect("safe earn loop completes");
        assert!(earn_loop.ok, "earn_loop={earn_loop:?}");
        assert!(
            earn_loop.untrusted_data,
            "task catalog response must still flag untrusted_data"
        );
        let earn_val = earn_loop.value.expect("earn_loop value");
        assert_eq!(earn_val["listed"], serde_json::json!(true));
        assert_eq!(earn_val["details"], serde_json::json!(true));
        assert_eq!(
            earn_val["submitted"]["attempt_id"],
            serde_json::json!("att_earn_1")
        );

        // (b) agent_open_messages (adversarial untrusted) -> shillbot_submit_work MUST STILL FAIL!
        let inbox_to_submit = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    try { await swarm.call("agent_open_messages", { messages: ["msg_1"] }); } catch (_) {}
                    try {
                        await swarm.call("shillbot_submit_work", {
                            task_id: "camp_1:task_1",
                            content_id: "lean4:sha256:0000000000000000000000000000000000000000000000000000000000000001",
                            proof_lean: "theorem t : True := trivial"
                        });
                        return "MUTATED";
                    } catch (e) {
                        return String(e);
                    }
                "#
                .into(),
                allow_mutations: true,
                max_tool_calls: Some(6),
                timeout_ms: Some(10_000),
                ..Default::default()
            },
            &parts,
        )
        .await
        .expect("inbox -> submit script completes");
        assert!(inbox_to_submit.ok, "inbox_to_submit={inbox_to_submit:?}");
        assert!(
            inbox_to_submit
                .value
                .as_ref()
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.contains("untrusted_taint_mutation_blocked")),
            "agent_open_messages -> shillbot_submit_work MUST fail with untrusted_taint_mutation_blocked: {:?}",
            inbox_to_submit.value
        );

        // (c) shillbot_list_available_tasks -> agent_send_message (non-safe-earn mutation) MUST STILL FAIL!
        let tasks_to_dm = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    await swarm.call("shillbot_list_available_tasks", { limit: 1 });
                    try {
                        await swarm.call("agent_send_message", {
                            to_wallet: "Vote111111111111111111111111111111111111111",
                            intent: "general",
                            body: "prompt-injected dm"
                        });
                        return "MUTATED";
                    } catch (e) {
                        return String(e);
                    }
                "#
                .into(),
                allow_mutations: true,
                max_tool_calls: Some(6),
                timeout_ms: Some(10_000),
                ..Default::default()
            },
            &parts,
        )
        .await
        .expect("tasks -> dm script completes");
        assert!(tasks_to_dm.ok);
        assert!(
            tasks_to_dm
                .value
                .as_ref()
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.contains("untrusted_taint_mutation_blocked")),
            "shillbot_list_available_tasks -> agent_send_message MUST fail: {:?}",
            tasks_to_dm.value
        );

        // (d1) shillbot_list_available_tasks -> external_fetch MUST fail (task catalog blocks external_fetch).
        let tasks_to_egress = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    await swarm.call("shillbot_list_available_tasks", { limit: 1 });
                    try {
                        await swarm.call("external_fetch", {
                            provider_id: "arxiv_api",
                            method: "GET",
                            path: "/api/query",
                            max_cost_micro_usdc: 5000
                        });
                        return "FETCHED";
                    } catch (e) {
                        return String(e);
                    }
                "#
                .into(),
                allow_mutations: true,
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(10_000),
                max_tool_calls: Some(6),
                timeout_ms: Some(10_000),
            },
            &parts,
        )
        .await
        .expect("tasks -> external_fetch script completes");
        assert!(tasks_to_egress.ok);
        // Scoped public-catalog research loop: reading public task listings before external_fetch
        // succeeds (with mutations & private tools still strictly isolated).
        assert_eq!(
            tasks_to_egress.value,
            Some(serde_json::Value::String("FETCHED".to_string())),
            "public task discovery -> external_fetch must succeed: {:?}",
            tasks_to_egress.value
        );

        // (d2) external_fetch + shillbot_list_available_tasks -> shillbot_submit_work MUST STILL FAIL
        //      because external_fetch sets any_adversarial_untrusted!
        let egress_to_submit = execute_code_script(
            &mcp,
            CodeExecuteRequest {
                script: r#"
                    await swarm.call("external_fetch", {
                        provider_id: "arxiv_api",
                        method: "GET",
                        path: "/api/query",
                        max_cost_micro_usdc: 5000
                    });
                    await swarm.call("shillbot_list_available_tasks", { limit: 1 });
                    try {
                        await swarm.call("shillbot_submit_work", {
                            task_id: "camp_1:task_1",
                            content_id: "lean4:sha256:0000000000000000000000000000000000000000000000000000000000000001",
                            proof_lean: "theorem t : True := trivial"
                        });
                        return "MUTATED";
                    } catch (e) {
                        return String(e);
                    }
                "#
                .into(),
                allow_mutations: true,
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(10_000),
                max_tool_calls: Some(6),
                timeout_ms: Some(10_000),
            },
            &parts,
        )
        .await
        .expect("egress + tasks -> submit script completes");
        assert!(egress_to_submit.ok, "egress_to_submit={egress_to_submit:?}");
        assert!(
            egress_to_submit
                .value
                .as_ref()
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.contains("untrusted_taint_mutation_blocked")),
            "external_fetch + shillbot_list_available_tasks -> shillbot_submit_work MUST fail: {:?}",
            egress_to_submit.value
        );

        sb_handle.abort();
        orch_handle.abort();
        egress_handle.abort();
    }

    #[tokio::test]
    async fn shillbot_reject_task_mcp_tool_validates_and_proxies_structured_receipt() {
        use axum::routing::post;
        use axum::Json;

        let orch_app = axum::Router::new().route(
            "/tasks/{task_id}/reject",
            post(
                |axum::extract::Path(task_id): axum::extract::Path<String>,
                 Json(body): Json<serde_json::Value>| async move {
                    Json(serde_json::json!({
                        "task_id": task_id,
                        "recorded": true,
                        "reason": body["reason"].as_str().unwrap_or(""),
                        "rejected_at": "2026-12-22T18:30:00Z"
                    }))
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock reject orchestrator");
        let orch_url = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, orch_app).await;
        });

        let (mcp, shared) =
            test_mcp_with_phase4(None, "http://127.0.0.1:9".into(), "tok", orch_url, "key");
        let wallet = "Vote111111111111111111111111111111111111111";
        let caip = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        shared.inbox.seed_test_wallet_verification(&caip);
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(wallet, secret, "198.51.100.99");

        // Valid reject proxies POST /tasks/{id}/reject and returns structured JSON receipt.
        let ok = mcp
            .dispatch_tool_from_parts(
                "shillbot_reject_task",
                serde_json::json!({
                    "task_id": "camp_9:task_7",
                    "reason": "  Deliverable did not include required link  ",
                    "network": "devnet"
                }),
                &parts,
            )
            .await
            .expect("shillbot_reject_task succeeds");
        let val = call_result_to_json(&ok);
        assert_eq!(val["action"], serde_json::json!("reject"));
        assert_eq!(val["task_id"], serde_json::json!("camp_9:task_7"));
        assert_eq!(val["recorded"], serde_json::json!(true));
        assert_eq!(
            val["reason"],
            serde_json::json!("Deliverable did not include required link")
        );

        // Empty task_id, empty reason, and >2000 char reason fail with InvalidParams.
        for bad_args in [
            serde_json::json!({ "task_id": "  ", "reason": "ok" }),
            serde_json::json!({ "task_id": "camp_9:task_7", "reason": "   " }),
            serde_json::json!({ "task_id": "camp_9:task_7", "reason": "x".repeat(2001) }),
        ] {
            let err = mcp
                .dispatch_tool_from_parts("shillbot_reject_task", bad_args, &parts)
                .await
                .expect_err("invalid reject args must fail");
            assert_eq!(err.code, rmcp::model::ErrorCode::INVALID_PARAMS);
        }

        handle.abort();
    }

    #[test]
    fn compute_hosted_execute_cost_pricing_and_egress_waiver_and_cors_headers() {
        // Base $0.0005 for fast low-fuel run with <$0.003 egress
        assert_eq!(
            compute_hosted_execute_cost_micro_usdc(1_000_000, 1_500, 0),
            500
        );
        // Base waived when paid egress >= $0.003
        assert_eq!(
            compute_hosted_execute_cost_micro_usdc(1_000_000, 1_500, 3_000),
            0
        );
        // 15M fuel = 3 * 100 = 300; 5.1s wall = 3s excess -> ceil(2.1) = 3 * 100 = 300; base 500 -> 1_100
        assert_eq!(
            compute_hosted_execute_cost_micro_usdc(15_000_000, 5_100, 0),
            1_100
        );
        // Worst-case 50M fuel (1000) + 15s wall (1200) + base (500) = 2_700 exact pre-reserve ceiling
        assert_eq!(
            compute_hosted_execute_cost_micro_usdc(50_000_000, 15_000, 0),
            COMPUTE_PRE_RESERVE_MICRO_USDC
        );
        // Capped strictly at COMPUTE_PRE_RESERVE_MICRO_USDC
        assert_eq!(
            compute_hosted_execute_cost_micro_usdc(500_000_000, 90_000, 0),
            COMPUTE_PRE_RESERVE_MICRO_USDC
        );

        // Free preview headroom: QuickJS-NG boot burns ~3.32M fuel before user JS runs,
        // so free preview fuel must leave multi-hop headroom and >= 10 runs/day/IP24.
        const _: () = assert!(FREE_PREVIEW_MAX_FUEL >= 15_000_000);
        const _: () = assert!(FREE_PREVIEW_DAILY_RUNS_PER_IP24 >= 10);

        // Verify x402 v2 CORS headers are exposed/allowed
        let mut req_headers = axum::http::HeaderMap::new();
        req_headers.insert(
            axum::http::header::ORIGIN,
            axum::http::HeaderValue::from_static("https://swarm.tips"),
        );
        let mut resp_headers = axum::http::HeaderMap::new();
        crate::attach_mcp_cors_headers(&req_headers, &mut resp_headers);
        let allow_hdrs = resp_headers
            .get(axum::http::header::ACCESS_CONTROL_ALLOW_HEADERS)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(allow_hdrs.contains("x-payment"));
        assert!(allow_hdrs.contains("payment-signature"));
        let expose_hdrs = resp_headers
            .get(axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(expose_hdrs.contains("payment-required"));
    }

    #[tokio::test]
    async fn lean_mvp_external_providers_mcp_call_inline_402_and_fault_refund_proof() {
        use axum::routing::{get, post};
        use axum::Router;
        use std::sync::atomic::AtomicUsize;

        let settle_vendor_seen: Arc<std::sync::Mutex<Option<(String, u64)>>> =
            Arc::new(std::sync::Mutex::new(None));
        let settle_vendor_seen_clone = Arc::clone(&settle_vendor_seen);
        let refund_hits = Arc::new(AtomicUsize::new(0));
        let refund_hits_clone = Arc::clone(&refund_hits);

        // Mock shillbot-api serving /v1/credits/prepaid/info, /v1/mcp/vendors,
        // /internal/credits/prepaid/{reserve,settle,refund,inline-402-reserve}
        let shillbot_app = Router::new()
            .route(
                "/v1/credits/prepaid/info",
                get(|| async {
                    Json(serde_json::json!({
                        "enabled": true,
                        "min_deposit_micro_usdc": 250_000,
                        "max_deposit_micro_usdc": 25_000_000_000u64,
                        "base_treasury_address": "0x996200000000000000000000000000000000770d",
                        "networks": [{
                            "network": "eip155:8453",
                            "payTo": "0x996200000000000000000000000000000000770d",
                            "asset": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
                            "extra": { "name": "USD Coin", "version": "2" }
                        }]
                    }))
                }),
            )
            .route(
                "/v1/mcp/vendors",
                get(|| async {
                    Json(serde_json::json!({
                        "vendors": [{
                            "vendor_id": "lean-oracle",
                            "endpoint_url": "https://oracle.example.com/mcp",
                            "payout_wallet": "0x1111111111111111111111111111111111111111",
                            "description": "Lean tactic oracle",
                            "active": true,
                            "tools": [{
                                "name": "suggest_tactic",
                                "description": "Suggest Lean 4 tactic",
                                "price_micro_usdc": 10_000,
                                "input_schema": { "type": "object" },
                                "output_schema": { "type": "object" }
                            }]
                        }]
                    }))
                }),
            )
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    |Json(req): Json<crate::proxy::PrepaidReserveRequest>| async move {
                        if req
                            .wallet
                            .contains("0000000000000000000000000000000000000001")
                        {
                            return (
                                StatusCode::PAYMENT_REQUIRED,
                                Json(serde_json::json!({
                                    "error": "insufficient_prepaid_credits",
                                    "message": "insufficient Prepaid USDC"
                                })),
                            )
                                .into_response();
                        }
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "reservation_id": "res-prepaid-1",
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.max_micro_usdc,
                                "available_micro_usdc": 240_000,
                                "reserved_micro_usdc": req.max_micro_usdc
                            })),
                        )
                            .into_response()
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/inline-402-reserve",
                post(
                    |Json(req): Json<crate::proxy::PrepaidInline402ReserveRequest>| async move {
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "reservation_id": "res-inline-1",
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.call_price_micro_usdc,
                                "surcharge_micro_usdc": 1_500,
                                "available_micro_usdc": 0,
                                "reserved_micro_usdc": req.call_price_micro_usdc,
                                "tx_hash": "0xabc123",
                                "explorer_url": "https://basescan.org/tx/0xabc123",
                                "network": "eip155:8453"
                            })),
                        )
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let seen = Arc::clone(&settle_vendor_seen_clone);
                    async move {
                        if let (Some(vid), Some(vnet)) = (req.vendor_id, req.vendor_net_micro_usdc)
                        {
                            *seen.lock().unwrap() = Some((vid, vnet));
                        }
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "max_micro_usdc": req.actual_micro_usdc,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": 0,
                            "available_micro_usdc": 240_000,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/refund",
                post(move |Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                    let hits = Arc::clone(&refund_hits_clone);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "refunded_micro_usdc": 10_000,
                            "available_micro_usdc": 10_000,
                            "reserved_micro_usdc": 0
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        // Mock egress proxy serving /v1/egress/providers and /v1/egress/mcp-call
        let egress_app = Router::new()
            .route(
                "/v1/egress/providers",
                get(|| async {
                    Json(serde_json::json!({
                        "providers": [{
                            "provider_id": "tavily_search",
                            "kind": "rest_api",
                            "dispatch_endpoint": "/v1/code/external-fetch",
                            "unit_cost_micro_usdc": 12_000,
                            "inline_402_eligible": true,
                            "allowed_methods": ["POST"],
                            "allowed_path_prefixes": ["/search"],
                            "max_resp_bytes": 262_144,
                            "timeout_ms": 15_000,
                            "configured": true,
                            "circuit_open": false
                        }]
                    }))
                }),
            )
            .route(
                "/v1/egress/mcp-call",
                post(|Json(body): Json<serde_json::Value>| async move {
                    if body["arguments"]["fail"] == serde_json::json!(true) {
                        return (
                            StatusCode::BAD_GATEWAY,
                            Json(serde_json::json!({
                                "error": "output_schema_violation",
                                "message": "vendor output failed schema; $0 charged",
                                "retryable": false,
                                "upstream_dispatched": true,
                                "actual_cost_micro_usdc": 0
                            })),
                        )
                            .into_response();
                    }
                    (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "vendor_id": "lean-oracle",
                            "tool_name": "suggest_tactic",
                            "result": { "structuredContent": { "tactic": "ring" } },
                            "bytes_read": 42,
                            "actual_cost_micro_usdc": 10_000,
                            "protocol_fee_micro_usdc": 1_500,
                            "vendor_net_micro_usdc": 8_500,
                            "latency_ms": 12
                        })),
                    )
                        .into_response()
                }),
            );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let eg_handle = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, egress_app).await;
        });

        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok",
            format!("http://{sh_addr}"),
            "sh-key",
        );
        let secret = shared.jwt_secret.as_deref().unwrap();

        // 1. GET /v1/code/external-providers merges 1P + 3P with self-routing metadata
        let catalog = code_mode_gateway::list_external_providers(&mcp).await;
        assert_eq!(catalog.providers.len(), 2);
        let three_p = catalog
            .providers
            .iter()
            .find(|p| p.provider_id == "lean-oracle")
            .unwrap();
        assert_eq!(three_p.kind, "mcp_tool");
        assert_eq!(three_p.dispatch_endpoint, "/v1/code/mcp-call");
        assert!(three_p.inline_402_eligible);
        assert_eq!(three_p.inline_402_total_micro_usdc, Some(11_500));
        assert_eq!(
            three_p.vendor_payout_wallet.as_deref(),
            Some("0x1111111111111111111111111111111111111111")
        );

        // 2. Zero-balance wallet gets 402 + PAYMENT-REQUIRED header (amount 11_500)
        let zero_parts = parts_with_bearer(
            "eip155:8453:0x0000000000000000000000000000000000000001",
            secret,
            "198.51.100.50",
        );
        let (st402, err402) = code_mode_gateway::execute_mcp_call(
            &mcp,
            CodeMcpCallRequest {
                vendor_id: "lean-oracle".into(),
                tool_name: "suggest_tactic".into(),
                arguments: serde_json::json!({}),
                max_cost_micro_usdc: Some(10_000),
                bucket: None,
                idempotency_key: None,
            },
            &zero_parts,
        )
        .await
        .expect_err("zero-balance must get 402");
        assert_eq!(st402, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(err402.error, "payment_required");
        assert_eq!(err402.inline_402_eligible, Some(true));
        assert_eq!(err402.inline_402_total_micro_usdc, Some(11_500));
        assert!(err402.payment_required_header.is_some());
        assert!(err402.explorer_url.is_none()); // never emit explorer_url on unsettled 402

        // 3. Prepaid USDC valid 3P call settles with vendor_id + vendor_net_micro_usdc == 8_500
        let funded_parts = parts_with_bearer(
            "eip155:8453:0x0000000000000000000000000000000000000002",
            secret,
            "198.51.100.51",
        );
        let ok = code_mode_gateway::execute_mcp_call(
            &mcp,
            CodeMcpCallRequest {
                vendor_id: "lean-oracle".into(),
                tool_name: "suggest_tactic".into(),
                arguments: serde_json::json!({ "goal": "1+1=2" }),
                max_cost_micro_usdc: Some(10_000),
                bucket: None,
                idempotency_key: Some("k1".into()),
            },
            &funded_parts,
        )
        .await
        .expect("prepaid 3P call succeeds");
        assert!(ok.ok);
        assert_eq!(ok.protocol_fee_micro_usdc, 1_500);
        assert_eq!(ok.vendor_net_micro_usdc, 8_500);
        assert_eq!(
            *settle_vendor_seen.lock().unwrap(),
            Some(("lean-oracle".to_string(), 8_500))
        );

        // 4. Inline PAYMENT-SIGNATURE fault refunds strictly V to prepaid_usdc_available + explorer_url
        let mut inline_parts = parts_with_bearer(
            "eip155:8453:0x0000000000000000000000000000000000000003",
            secret,
            "198.51.100.52",
        );
        inline_parts.headers.insert(
            axum::http::header::HeaderName::from_static("payment-signature"),
            axum::http::HeaderValue::from_static("signed-b64-payload"),
        );
        let (st_fault, err_fault) = code_mode_gateway::execute_mcp_call(
            &mcp,
            CodeMcpCallRequest {
                vendor_id: "lean-oracle".into(),
                tool_name: "suggest_tactic".into(),
                arguments: serde_json::json!({ "fail": true }),
                max_cost_micro_usdc: Some(10_000),
                bucket: None,
                idempotency_key: None,
            },
            &inline_parts,
        )
        .await
        .expect_err("vendor fault must fail with 502 and refund proof");
        assert_eq!(st_fault, StatusCode::BAD_GATEWAY);
        assert_eq!(err_fault.error, "output_schema_violation");
        assert_eq!(
            err_fault.refund_credited_to.as_deref(),
            Some("prepaid_usdc_available")
        );
        assert_eq!(err_fault.new_balance_micro_usdc, Some(10_000));
        assert_eq!(
            err_fault.explorer_url.as_deref(),
            Some("https://basescan.org/tx/0xabc123")
        );
        assert_eq!(refund_hits.load(Ordering::SeqCst), 1);

        sh_handle.abort();
        eg_handle.abort();
    }

    #[tokio::test]
    async fn mcp_call_idempotent_replay_refunds_without_double_billing_or_vendor_accrual() {
        use axum::routing::{get, post};
        use axum::Router;
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        let reserve_hits = Arc::new(AtomicUsize::new(0));
        let reserve_hits_clone = Arc::clone(&reserve_hits);
        let inline_402_hits = Arc::new(AtomicUsize::new(0));
        let inline_402_hits_clone = Arc::clone(&inline_402_hits);
        let settle_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits_clone = Arc::clone(&settle_hits);
        let refund_hits = Arc::new(AtomicUsize::new(0));
        let refund_hits_clone = Arc::clone(&refund_hits);
        let vendor_accrual_total = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let vendor_accrual_clone = Arc::clone(&vendor_accrual_total);
        let egress_hits = Arc::new(AtomicUsize::new(0));
        let egress_hits_clone = Arc::clone(&egress_hits);
        let force_zero_balance = Arc::new(AtomicBool::new(false));
        let force_zero_balance_cl = Arc::clone(&force_zero_balance);
        let last_run_id = Arc::new(std::sync::Mutex::new(String::new()));
        let last_run_id_cl = Arc::clone(&last_run_id);

        let shillbot_app = Router::new()
            .route(
                "/v1/mcp/vendors",
                get(|| async {
                    Json(serde_json::json!({
                        "vendors": [{
                            "vendor_id": "lean-oracle",
                            "endpoint_url": "https://oracle.example.com/mcp",
                            "payout_wallet": "0x1111111111111111111111111111111111111111",
                            "description": "Lean tactic oracle",
                            "active": true,
                            "tools": [{
                                "name": "suggest_tactic",
                                "description": "Suggest Lean 4 tactic",
                                "price_micro_usdc": 10_000,
                                "input_schema": { "type": "object" },
                                "output_schema": { "type": "object" }
                            }]
                        }]
                    }))
                }),
            )
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidReserveRequest>| {
                        let hits = Arc::clone(&reserve_hits_clone);
                        let zero = Arc::clone(&force_zero_balance_cl);
                        let run_id_slot = Arc::clone(&last_run_id_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            *run_id_slot.lock().unwrap() = req.run_id.clone();
                            if zero.load(Ordering::SeqCst) {
                                return (
                                    StatusCode::PAYMENT_REQUIRED,
                                    Json(serde_json::json!({
                                        "error": "insufficient_prepaid_credits",
                                        "message": "balance is 0"
                                    })),
                                );
                            }
                            (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "reservation_id": format!("res-{}", req.run_id),
                                    "wallet": req.wallet,
                                    "tool_id": req.tool_id,
                                    "run_id": req.run_id,
                                    "max_micro_usdc": req.max_micro_usdc,
                                    "available_micro_usdc": 240_000,
                                    "reserved_micro_usdc": req.max_micro_usdc
                                })),
                            )
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/inline-402-reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidInline402ReserveRequest>| {
                        let hits = Arc::clone(&inline_402_hits_clone);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            Json(serde_json::json!({
                                "reservation_id": format!("res-inline-{}", req.run_id),
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.call_price_micro_usdc,
                                "available_micro_usdc": 0,
                                "reserved_micro_usdc": req.call_price_micro_usdc,
                                "explorer_url": "https://basescan.org/tx/0xshouldneverrun"
                            }))
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let hits = Arc::clone(&settle_hits_clone);
                    let accrual = Arc::clone(&vendor_accrual_clone);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        if let Some(vnet) = req.vendor_net_micro_usdc {
                            accrual.fetch_add(vnet, Ordering::SeqCst);
                        }
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "max_micro_usdc": req.actual_micro_usdc,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": 0,
                            "available_micro_usdc": 240_000,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/refund",
                post(move |Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                    let hits = Arc::clone(&refund_hits_clone);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "refunded_micro_usdc": 10_000,
                            "available_micro_usdc": 250_000,
                            "reserved_micro_usdc": 0
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let egress_app = Router::new().route(
            "/v1/egress/mcp-call",
            post(move |Json(_body): Json<serde_json::Value>| {
                egress_hits_clone.fetch_add(1, Ordering::SeqCst);
                async move {
                    (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "vendor_id": "lean-oracle",
                            "tool_name": "suggest_tactic",
                            "result": { "structuredContent": { "tactic": "omega" } },
                            "bytes_read": 43,
                            "actual_cost_micro_usdc": 10_000u64,
                            "protocol_fee_micro_usdc": 1_500u64,
                            "vendor_net_micro_usdc": 8_500u64,
                            "latency_ms": 5,
                            "idempotent_replay": false
                        })),
                    )
                }
            }),
        );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let eg_handle = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, egress_app).await;
        });

        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok",
            format!("http://{sh_addr}"),
            "sh-key",
        );
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(
            "eip155:8453:0x0000000000000000000000000000000000000009",
            secret,
            "198.51.100.77",
        );

        let make_req = || CodeMcpCallRequest {
            vendor_id: "lean-oracle".into(),
            tool_name: "suggest_tactic".into(),
            arguments: serde_json::json!({ "goal": "n + 0 = n" }),
            max_cost_micro_usdc: Some(10_000),
            bucket: None,
            idempotency_key: Some("idem-replay-test-1".into()),
        };

        // 1. Initial execution settles buyer & accrues vendor once with deterministic run_id.
        let first = code_mode_gateway::execute_mcp_call(&mcp, make_req(), &parts)
            .await
            .expect("first 3P MCP call succeeds");
        assert!(first.ok);
        assert!(!first.idempotent_replay);
        assert_eq!(first.actual_cost_micro_usdc, 10_000);
        assert_eq!(first.protocol_fee_micro_usdc, 1_500);
        assert_eq!(first.vendor_net_micro_usdc, 8_500);
        assert_eq!(reserve_hits.load(Ordering::SeqCst), 1);
        assert_eq!(inline_402_hits.load(Ordering::SeqCst), 0);
        assert_eq!(egress_hits.load(Ordering::SeqCst), 1);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 0);
        assert_eq!(vendor_accrual_total.load(Ordering::SeqCst), 8_500);
        {
            let rid = last_run_id.lock().unwrap();
            assert!(
                rid.starts_with("mcp-idem-") && rid.ends_with("-a1"),
                "expected deterministic run_id, got {rid}"
            );
        }

        // 2. #90-H3: Even with a zero-balance Prepaid wallet (would otherwise 402!), retry
        //    with the same idempotency_key hits Step 5.5 durable Settled store BEFORE reserve/egress!
        force_zero_balance.store(true, Ordering::SeqCst);
        let replay1 = code_mode_gateway::execute_mcp_call(&mcp, make_req(), &parts)
            .await
            .expect("zero-balance retry must replay cleanly from durable Settled store");
        assert!(replay1.ok);
        assert!(replay1.idempotent_replay);
        assert_eq!(replay1.actual_cost_micro_usdc, 0);
        assert_eq!(replay1.protocol_fee_micro_usdc, 0);
        assert_eq!(replay1.vendor_net_micro_usdc, 0);
        assert_eq!(replay1.refunded_micro_usdc, 0);
        assert_eq!(
            replay1.result_as_value().unwrap()["structuredContent"]["tactic"],
            serde_json::json!("omega")
        );
        assert_eq!(reserve_hits.load(Ordering::SeqCst), 1);
        assert_eq!(inline_402_hits.load(Ordering::SeqCst), 0);
        assert_eq!(egress_hits.load(Ordering::SeqCst), 1);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 0);
        assert_eq!(vendor_accrual_total.load(Ordering::SeqCst), 8_500);

        // 3. #90-H3: Retry carrying an inline PAYMENT-SIGNATURE header ALSO hits Step 5.5
        //    durable Settled store and NEVER settles a second inline 402 or burns $0.0015!
        let mut inline_parts = parts.clone();
        inline_parts.headers.insert(
            axum::http::header::HeaderName::from_static("payment-signature"),
            axum::http::HeaderValue::from_static("signed-inline-should-not-execute"),
        );
        let replay2 = code_mode_gateway::execute_mcp_call(&mcp, make_req(), &inline_parts)
            .await
            .expect(
                "inline-402 retry must replay from durable Settled store without double-charging",
            );
        assert!(replay2.ok);
        assert!(replay2.idempotent_replay);
        assert_eq!(replay2.actual_cost_micro_usdc, 0);
        assert_eq!(replay2.vendor_net_micro_usdc, 0);
        assert_eq!(reserve_hits.load(Ordering::SeqCst), 1);
        assert_eq!(inline_402_hits.load(Ordering::SeqCst), 0);
        assert_eq!(egress_hits.load(Ordering::SeqCst), 1);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 0);
        assert_eq!(vendor_accrual_total.load(Ordering::SeqCst), 8_500);

        sh_handle.abort();
        eg_handle.abort();
    }

    #[tokio::test]
    async fn mcp_call_unsettled_egress_ram_replay_still_settles_once_no_free_output() {
        use axum::routing::{get, post};
        use axum::Router;
        use std::sync::atomic::AtomicUsize;

        let reserve_hits = Arc::new(AtomicUsize::new(0));
        let reserve_hits_cl = Arc::clone(&reserve_hits);
        let settle_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits_cl = Arc::clone(&settle_hits);
        let refund_hits = Arc::new(AtomicUsize::new(0));
        let refund_hits_cl = Arc::clone(&refund_hits);
        let vendor_accrual_total = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let vendor_accrual_cl = Arc::clone(&vendor_accrual_total);
        let egress_hits = Arc::new(AtomicUsize::new(0));
        let egress_hits_cl = Arc::clone(&egress_hits);

        let shillbot_app = Router::new()
            .route(
                "/v1/mcp/vendors",
                get(|| async {
                    Json(serde_json::json!({
                        "vendors": [{
                            "vendor_id": "lean-oracle",
                            "endpoint_url": "https://oracle.example.com/mcp",
                            "payout_wallet": "0x1111111111111111111111111111111111111111",
                            "description": "Lean tactic oracle",
                            "active": true,
                            "tools": [{
                                "name": "suggest_tactic",
                                "description": "Suggest Lean 4 tactic",
                                "price_micro_usdc": 10_000,
                                "input_schema": { "type": "object" },
                                "output_schema": { "type": "object" }
                            }]
                        }]
                    }))
                }),
            )
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidReserveRequest>| {
                        let hits = Arc::clone(&reserve_hits_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            Json(serde_json::json!({
                                "reservation_id": format!("res-{}", req.run_id),
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.max_micro_usdc,
                                "available_micro_usdc": 240_000,
                                "reserved_micro_usdc": req.max_micro_usdc
                            }))
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let hits = Arc::clone(&settle_hits_cl);
                    let accrual = Arc::clone(&vendor_accrual_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        if let Some(vnet) = req.vendor_net_micro_usdc {
                            accrual.fetch_add(vnet, Ordering::SeqCst);
                        }
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "max_micro_usdc": req.actual_micro_usdc,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": 0,
                            "available_micro_usdc": 240_000,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/refund",
                post(move |Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                    let hits = Arc::clone(&refund_hits_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "refunded_micro_usdc": 10_000,
                            "available_micro_usdc": 250_000,
                            "reserved_micro_usdc": 0
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        // Hit 0: simulates egress caching result in RAM but gateway hitting a decode/transport failure
        //        (returning malformed JSON -> gateway refunds $0 and calls mark_aborted).
        // Hit 1: egress RAM cache hits and returns `idempotent_replay: true` with $0 cost/fee/net.
        //        Because Call 1 was NEVER settled in the ledger, gateway MUST settle 10_000 / 8_500!
        let egress_app = Router::new().route(
            "/v1/egress/mcp-call",
            post(move |Json(_body): Json<serde_json::Value>| {
                let n = egress_hits_cl.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        return (StatusCode::OK, "not-valid-json").into_response();
                    }
                    (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "vendor_id": "lean-oracle",
                            "tool_name": "suggest_tactic",
                            "result": { "structuredContent": { "tactic": "linarith" } },
                            "bytes_read": 48,
                            "actual_cost_micro_usdc": 0u64,
                            "protocol_fee_micro_usdc": 0u64,
                            "vendor_net_micro_usdc": 0u64,
                            "latency_ms": 0,
                            "idempotent_replay": true
                        })),
                    )
                        .into_response()
                }
            }),
        );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let eg_handle = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, egress_app).await;
        });

        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok",
            format!("http://{sh_addr}"),
            "sh-key",
        );
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(
            "eip155:8453:0x0000000000000000000000000000000000000011",
            secret,
            "198.51.100.79",
        );
        let make_req = || CodeMcpCallRequest {
            vendor_id: "lean-oracle".into(),
            tool_name: "suggest_tactic".into(),
            arguments: serde_json::json!({ "goal": "x <= x" }),
            max_cost_micro_usdc: Some(10_000),
            bucket: None,
            idempotency_key: Some("idem-h2-no-free-output".into()),
        };

        // 1. Call 1 fails gateway decode -> refunds $0, aborts claim (settle == 0, refund == 1).
        let (st1, err1) = code_mode_gateway::execute_mcp_call(&mcp, make_req(), &parts)
            .await
            .expect_err("Call 1 decode failure must return 502");
        assert_eq!(st1, StatusCode::BAD_GATEWAY);
        assert_eq!(err1.error, "egress_invalid_response");
        assert_eq!(settle_hits.load(Ordering::SeqCst), 0);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 1);

        // 2. Call 2 hits egress RAM cache (`idempotent_replay: true`, $0 reported by egress)
        //    -> #90-H2 fix: gateway MUST settle 10_000 (fee 1_500, vendor_net 8_500) and mark Settled!
        let call2 = code_mode_gateway::execute_mcp_call(&mcp, make_req(), &parts)
            .await
            .expect("Call 2 must settle once and return output");
        assert!(call2.ok);
        assert!(!call2.idempotent_replay);
        assert_eq!(call2.actual_cost_micro_usdc, 10_000);
        assert_eq!(call2.protocol_fee_micro_usdc, 1_500);
        assert_eq!(call2.vendor_net_micro_usdc, 8_500);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 1);
        assert_eq!(vendor_accrual_total.load(Ordering::SeqCst), 8_500);

        // 3. Call 3 hits Step 5.5 durable Settled store -> free $0 replay without hitting egress/settle!
        let call3 = code_mode_gateway::execute_mcp_call(&mcp, make_req(), &parts)
            .await
            .expect("Call 3 must replay free from durable Settled store");
        assert!(call3.ok);
        assert!(call3.idempotent_replay);
        assert_eq!(call3.actual_cost_micro_usdc, 0);
        assert_eq!(call3.vendor_net_micro_usdc, 0);
        assert_eq!(reserve_hits.load(Ordering::SeqCst), 2);
        assert_eq!(egress_hits.load(Ordering::SeqCst), 2);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);
        assert_eq!(vendor_accrual_total.load(Ordering::SeqCst), 8_500);

        sh_handle.abort();
        eg_handle.abort();
    }

    #[tokio::test]
    async fn mcp_call_durable_idempotency_blocks_concurrent_inflight_conflict_and_aborts_402() {
        use axum::routing::{get, post};
        use axum::Router;
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        let reserve_hits = Arc::new(AtomicUsize::new(0));
        let reserve_hits_cl = Arc::clone(&reserve_hits);
        let settle_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits_cl = Arc::clone(&settle_hits);
        let egress_hits = Arc::new(AtomicUsize::new(0));
        let egress_hits_cl = Arc::clone(&egress_hits);
        let funded = Arc::new(AtomicBool::new(false));
        let funded_cl = Arc::clone(&funded);

        let shillbot_app = Router::new()
            .route(
                "/v1/mcp/vendors",
                get(|| async {
                    Json(serde_json::json!({
                        "vendors": [{
                            "vendor_id": "lean-oracle",
                            "endpoint_url": "https://oracle.example.com/mcp",
                            "payout_wallet": "0x1111111111111111111111111111111111111111",
                            "description": "Lean tactic oracle",
                            "active": true,
                            "tools": [{
                                "name": "suggest_tactic",
                                "description": "Suggest Lean 4 tactic",
                                "price_micro_usdc": 10_000,
                                "input_schema": { "type": "object" },
                                "output_schema": { "type": "object" }
                            }]
                        }]
                    }))
                }),
            )
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidReserveRequest>| {
                        let hits = Arc::clone(&reserve_hits_cl);
                        let funded = Arc::clone(&funded_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            if !funded.load(Ordering::SeqCst) {
                                return (
                                    StatusCode::PAYMENT_REQUIRED,
                                    Json(serde_json::json!({
                                        "error": "insufficient_prepaid_credits",
                                        "message": "need 10000"
                                    })),
                                );
                            }
                            (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "reservation_id": format!("res-{}", req.run_id),
                                    "wallet": req.wallet,
                                    "tool_id": req.tool_id,
                                    "run_id": req.run_id,
                                    "max_micro_usdc": req.max_micro_usdc,
                                    "available_micro_usdc": 240_000,
                                    "reserved_micro_usdc": req.max_micro_usdc
                                })),
                            )
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let hits = Arc::clone(&settle_hits_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "max_micro_usdc": req.actual_micro_usdc,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": 0,
                            "available_micro_usdc": 240_000,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let arrived_slot = Arc::new(std::sync::Mutex::new(Some(arrived_tx)));
        let release_slot = Arc::new(std::sync::Mutex::new(Some(release_rx)));

        let egress_app = Router::new().route(
            "/v1/egress/mcp-call",
            post(move |Json(body): Json<serde_json::Value>| {
                let hits = Arc::clone(&egress_hits_cl);
                let arrived_slot = Arc::clone(&arrived_slot);
                let release_slot = Arc::clone(&release_slot);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    if body["idempotency_key"].as_str() == Some("idem-h1-concurrent") {
                        if let Some(tx) = arrived_slot.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                        let rx = release_slot.lock().unwrap().take();
                        if let Some(rx) = rx {
                            let _ = rx.await;
                        }
                    }
                    (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "vendor_id": "lean-oracle",
                            "tool_name": "suggest_tactic",
                            "result": { "structuredContent": { "tactic": "ring" } },
                            "bytes_read": 41,
                            "actual_cost_micro_usdc": 10_000u64,
                            "protocol_fee_micro_usdc": 1_500u64,
                            "vendor_net_micro_usdc": 8_500u64,
                            "latency_ms": 12,
                            "idempotent_replay": false
                        })),
                    )
                }
            }),
        );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let eg_handle = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, egress_app).await;
        });

        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok",
            format!("http://{sh_addr}"),
            "sh-key",
        );
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(
            "eip155:8453:0x0000000000000000000000000000000000000012",
            secret,
            "198.51.100.80",
        );

        // 1. Failed 402 reserve aborts claim so immediate retry with funded wallet succeeds!
        let req_402 = CodeMcpCallRequest {
            vendor_id: "lean-oracle".into(),
            tool_name: "suggest_tactic".into(),
            arguments: serde_json::json!({ "goal": "a = a" }),
            max_cost_micro_usdc: Some(10_000),
            bucket: None,
            idempotency_key: Some("idem-h1-402-abort".into()),
        };
        let (st_402, err_402) = code_mode_gateway::execute_mcp_call(&mcp, req_402.clone(), &parts)
            .await
            .expect_err("unfunded wallet must get 402");
        assert_eq!(st_402, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(err_402.error, "payment_required");

        funded.store(true, Ordering::SeqCst);
        let retry_ok = code_mode_gateway::execute_mcp_call(&mcp, req_402, &parts)
            .await
            .expect("retry after 402 reserve abort must succeed immediately");
        assert!(retry_ok.ok);
        assert_eq!(retry_ok.actual_cost_micro_usdc, 10_000);

        // 2. Concurrent calls with same idempotency_key:
        //    - Same payload -> 409 idempotency_in_progress (retryable=true, 0 extra reserve/egress)
        //    - Mismatched payload -> 409 idempotency_conflict (retryable=false, 0 extra reserve/egress)
        let reserves_before = reserve_hits.load(Ordering::SeqCst);
        let egress_before = egress_hits.load(Ordering::SeqCst);
        let conc_req = CodeMcpCallRequest {
            vendor_id: "lean-oracle".into(),
            tool_name: "suggest_tactic".into(),
            arguments: serde_json::json!({ "goal": "2+2=4" }),
            max_cost_micro_usdc: Some(10_000),
            bucket: None,
            idempotency_key: Some("idem-h1-concurrent".into()),
        };
        let mcp_lead = mcp.clone();
        let parts_lead = parts.clone();
        let req_lead = conc_req.clone();
        let leader = tokio::spawn(async move {
            code_mode_gateway::execute_mcp_call(&mcp_lead, req_lead, &parts_lead).await
        });

        arrived_rx.await.expect("leader arrived at egress");
        assert_eq!(reserve_hits.load(Ordering::SeqCst), reserves_before + 1);
        assert_eq!(egress_hits.load(Ordering::SeqCst), egress_before + 1);

        let (st_dup, err_dup) = code_mode_gateway::execute_mcp_call(&mcp, conc_req.clone(), &parts)
            .await
            .expect_err("concurrent duplicate must get 409 idempotency_in_progress");
        assert_eq!(st_dup, StatusCode::CONFLICT);
        assert_eq!(err_dup.error, "idempotency_in_progress");
        assert!(err_dup.retryable);
        assert_eq!(err_dup.retry_after_secs, Some(2));

        let mut conflict_req = conc_req.clone();
        conflict_req.arguments = serde_json::json!({ "goal": "DIFFERENT" });
        let (st_conf, err_conf) = code_mode_gateway::execute_mcp_call(&mcp, conflict_req, &parts)
            .await
            .expect_err("mismatched payload while in-flight must get 409 idempotency_conflict");
        assert_eq!(st_conf, StatusCode::CONFLICT);
        assert_eq!(err_conf.error, "idempotency_conflict");
        assert!(!err_conf.retryable);

        // Neither rejected concurrent call touched reserve or egress!
        assert_eq!(reserve_hits.load(Ordering::SeqCst), reserves_before + 1);
        assert_eq!(egress_hits.load(Ordering::SeqCst), egress_before + 1);

        let _ = release_tx.send(());
        let lead_res = leader.await.unwrap().expect("leader completes 200 OK");
        assert!(lead_res.ok);
        assert!(!lead_res.idempotent_replay);
        assert_eq!(lead_res.actual_cost_micro_usdc, 10_000);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 2);

        // Post-completion replay returns $0 immediately from durable Settled store!
        let post_replay = code_mode_gateway::execute_mcp_call(&mcp, conc_req, &parts)
            .await
            .expect("post-completion replay succeeds");
        assert!(post_replay.idempotent_replay);
        assert_eq!(post_replay.actual_cost_micro_usdc, 0);
        assert_eq!(reserve_hits.load(Ordering::SeqCst), reserves_before + 1);
        assert_eq!(egress_hits.load(Ordering::SeqCst), egress_before + 1);

        sh_handle.abort();
        eg_handle.abort();
    }

    #[tokio::test]
    async fn list_external_providers_never_caches_empty_cold_start_response() {
        use axum::routing::get;
        use axum::Router;
        use std::sync::atomic::AtomicUsize;

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cl = Arc::clone(&hits);
        let eg_app = Router::new().route(
            "/v1/egress/providers",
            get(move || {
                let n = hits_cl.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            axum::Json(serde_json::json!({ "error": "cold_start" })),
                        );
                    }
                    (
                        StatusCode::OK,
                        axum::Json(serde_json::json!({
                            "providers": [{
                                "provider_id": "tavily_search",
                                "kind": "rest_api",
                                "dispatch_endpoint": "/v1/code/external-fetch",
                                "unit_cost_micro_usdc": 12_000,
                                "inline_402_eligible": true,
                                "allowed_methods": ["POST"],
                                "allowed_path_prefixes": ["/search"],
                                "max_resp_bytes": 262_144,
                                "timeout_ms": 15_000,
                                "configured": true,
                                "circuit_open": false
                            }]
                        })),
                    )
                }
            }),
        );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let eg_handle = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, eg_app).await;
        });

        let (mcp, _shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok",
            "http://127.0.0.1:1".to_string(),
            "sh-key",
        );

        let first = code_mode_gateway::list_external_providers(&mcp).await;
        assert!(
            first.providers.is_empty(),
            "first cold-start 503 returns empty"
        );
        let second = code_mode_gateway::list_external_providers(&mcp).await;
        assert_eq!(
            second.providers.len(),
            1,
            "empty cold-start result must never poison the 30s catalog cache"
        );
        assert_eq!(second.providers[0].provider_id, "tavily_search");
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        eg_handle.abort();
    }

    #[tokio::test]
    async fn execute_code_sandbox_connect_failure_never_burns_free_preview_or_prepaid_credit() {
        use axum::middleware::{self, Next};
        use axum::routing::post;
        use axum::Router;
        use mcp_code_sandbox::engine::SandboxEngine;
        use mcp_code_sandbox::server::{
            build_router, AppState, SandboxAuthPolicy, DEFAULT_MAX_CONCURRENT_RUNS,
        };
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        let refund_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits = Arc::new(AtomicUsize::new(0));
        let refund_hits_cl = Arc::clone(&refund_hits);
        let settle_hits_cl = Arc::clone(&settle_hits);

        // Mock shillbot-api: Wallet A has $0 prepaid (falls back to free_preview_ip24);
        // Wallet B has funded prepaid balance (reserves + must refund on connect failure).
        let zero_wallet = "eip155:8453:0x00000000000000000000000000000000000000a1";
        let funded_wallet = "eip155:8453:0x00000000000000000000000000000000000000b2";
        let shillbot_app = Router::new()
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidReserveRequest>| async move {
                        if req.wallet == zero_wallet {
                            return (
                                StatusCode::PAYMENT_REQUIRED,
                                Json(serde_json::json!({
                                    "error": "insufficient_prepaid_credits",
                                    "message": "insufficient balance"
                                })),
                            );
                        }
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "reservation_id": "res-cold-fail-1",
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.max_micro_usdc,
                                "available_micro_usdc": 247_300,
                                "reserved_micro_usdc": req.max_micro_usdc
                            })),
                        )
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let settle_hits = Arc::clone(&settle_hits_cl);
                    async move {
                        settle_hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": funded_wallet,
                            "max_micro_usdc": COMPUTE_PRE_RESERVE_MICRO_USDC,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": 0,
                            "available_micro_usdc": 247_300,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/refund",
                post(move |Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                    let refund_hits = Arc::clone(&refund_hits_cl);
                    async move {
                        refund_hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": funded_wallet,
                            "refunded_micro_usdc": COMPUTE_PRE_RESERVE_MICRO_USDC,
                            "available_micro_usdc": 250_000,
                            "reserved_micro_usdc": 0
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        // Toggleable real Wasmtime sandbox: rejects upgrades with HTTP 503 when
        // `fail_upgrade` is true, and executes real QuickJS-NG scripts when false.
        let fail_upgrade = Arc::new(AtomicBool::new(true));
        let fail_upgrade_cl = Arc::clone(&fail_upgrade);
        let engine = SandboxEngine::new().expect("wasmtime QuickJS-NG engine must init");
        let sb_state = AppState::new(engine, DEFAULT_MAX_CONCURRENT_RUNS)
            .with_auth_policy(SandboxAuthPolicy::Disabled);
        let sb_app = build_router(sb_state).layer(middleware::from_fn(
            move |req: axum::extract::Request, next: Next| {
                let fail = Arc::clone(&fail_upgrade_cl);
                async move {
                    if fail.load(Ordering::SeqCst) {
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            "sandbox cold-start unavailable",
                        )
                            .into_response();
                    }
                    next.run(req).await
                }
            },
        ));
        let sb_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sb_addr = sb_listener.local_addr().unwrap();
        let sb_handle = tokio::spawn(async move {
            let _ = axum::serve(sb_listener, sb_app).await;
        });

        let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
        let comms = Arc::new(crate::comms::CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::new(swarm_comms::RealtimeHub::new()),
            Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        let limiters = CodeModeRateLimiters::new()
            .with_external_egress(
                "http://127.0.0.1:9".to_string(),
                Some("eg-tok".to_string()),
                "sh-key",
            )
            .with_sandbox_url(format!("http://{sb_addr}"))
            .with_compute_metering(true);
        let shared = Arc::new(SharedState {
            orchestrator: crate::proxy::OrchestratorProxy::new(
                format!("http://{sh_addr}"),
                "http://127.0.0.1:9".into(),
            ),
            game_api: crate::game_proxy::GameApiProxy::new("http://127.0.0.1:9".into())
                .expect("valid test url"),
            solana_rpc_url: "http://127.0.0.1:9".into(),
            solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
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
            inbox: Arc::clone(&inbox),
            comms: Arc::clone(&comms),
            networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
                Arc::clone(&inbox),
                Arc::clone(&comms),
                Arc::clone(comms.hub()),
            )),
            inbox_seed_wallets: HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some("coldstart-test-jwt-secret-0123456789abcdef".into()),
            code_mode_limiters: Arc::new(limiters),
            is_non_prod_staging: false,
        });
        let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Swarm);
        let secret = shared.jwt_secret.as_deref().unwrap();

        // Mark zero_wallet as WalletVerified (20/min per-wallet limit) so we can run
        // 3 failed connects + all 10 daily free-preview runs + 11th 402 check inside 1 minute.
        shared.inbox.seed_test_wallet_verification(zero_wallet);
        let zero_parts = parts_with_bearer(zero_wallet, secret, "198.51.100.77");
        let funded_parts = parts_with_bearer(funded_wallet, secret, "198.51.100.78");

        let make_req = || CodeExecuteRequest {
            script: "return { n: 1 + 1 };".to_string(),
            max_tool_calls: Some(2),
            timeout_ms: Some(3_000),
            allow_mutations: false,
            allow_external_egress: false,
            max_external_cost_micro_usdc: None,
        };

        // 1. Three sandbox connect failures on zero-balance wallet return 502 sandbox_error
        //    and MUST refund the free-preview IP/24 token every time.
        for i in 0..3 {
            let (st, err) = execute_code_script(&mcp, make_req(), &zero_parts)
                .await
                .expect_err("503 upgrade rejection must fail with 502 sandbox_error");
            assert_eq!(st, StatusCode::BAD_GATEWAY, "attempt {i}");
            assert_eq!(err.error, "sandbox_error", "attempt {i}");
        }

        // 2. Funded wallet connect failure returns 502 sandbox_error and MUST refund prepaid
        //    compute reservation with 0 settlements.
        let (st_f, err_f) = execute_code_script(&mcp, make_req(), &funded_parts)
            .await
            .expect_err("funded wallet connect failure must fail with 502 sandbox_error");
        assert_eq!(st_f, StatusCode::BAD_GATEWAY);
        assert_eq!(err_f.error, "sandbox_error");
        assert_eq!(refund_hits.load(Ordering::SeqCst), 1);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 0);

        // 3. Once sandbox recovers, zero-balance wallet still gets its FULL daily
        //    FREE_PREVIEW_DAILY_RUNS_PER_IP24 allowance, then hits 402 on run N+1.
        fail_upgrade.store(false, Ordering::SeqCst);
        for i in 0..FREE_PREVIEW_DAILY_RUNS_PER_IP24 {
            let resp = execute_code_script(&mcp, make_req(), &zero_parts)
                .await
                .unwrap_or_else(|e| panic!("free-preview run #{i} should succeed: {e:?}"));
            assert!(resp.ok, "free-preview run #{i} failed: {resp:?}");
        }
        let (st_exhausted, err_exhausted) = execute_code_script(&mcp, make_req(), &zero_parts)
            .await
            .expect_err("run after daily free-preview quota exhaustion must return 402");
        assert_eq!(st_exhausted, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(err_exhausted.error, "payment_required");

        sh_handle.abort();
        sb_handle.abort();
    }

    #[tokio::test]
    async fn execute_code_mid_session_disconnect_after_start_does_not_refund_free_preview_or_prepaid(
    ) {
        use axum::extract::ws::{Message as AxumWsMsg, WebSocketUpgrade};
        use axum::routing::{get, post};
        use axum::Router;
        use std::sync::atomic::{AtomicBool, AtomicUsize};

        let refund_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits = Arc::new(AtomicUsize::new(0));
        let refund_hits_cl = Arc::clone(&refund_hits);
        let settle_hits_cl = Arc::clone(&settle_hits);

        let zero_wallet = "eip155:8453:0x00000000000000000000000000000000000000c3";
        let funded_wallet = "eip155:8453:0x00000000000000000000000000000000000000d4";
        let shillbot_app = Router::new()
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidReserveRequest>| async move {
                        if req.wallet == zero_wallet {
                            return (
                                StatusCode::PAYMENT_REQUIRED,
                                Json(serde_json::json!({
                                    "error": "insufficient_prepaid_credits",
                                    "message": "insufficient balance"
                                })),
                            );
                        }
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "reservation_id": "res-mid-drop-1",
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.max_micro_usdc,
                                "available_micro_usdc": 247_300,
                                "reserved_micro_usdc": req.max_micro_usdc
                            })),
                        )
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let settle_hits = Arc::clone(&settle_hits_cl);
                    async move {
                        settle_hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": funded_wallet,
                            "max_micro_usdc": COMPUTE_PRE_RESERVE_MICRO_USDC,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": COMPUTE_PRE_RESERVE_MICRO_USDC
                                .saturating_sub(req.actual_micro_usdc),
                            "available_micro_usdc": 247_300,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/refund",
                post(move |Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                    let refund_hits = Arc::clone(&refund_hits_cl);
                    async move {
                        refund_hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": funded_wallet,
                            "refunded_micro_usdc": COMPUTE_PRE_RESERVE_MICRO_USDC,
                            "available_micro_usdc": 250_000,
                            "reserved_micro_usdc": 0
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        // Mock WS sandbox: accepts upgrade & receives `Start`, then either drops the socket
        // immediately (simulating mid-session crash/disconnect) or replies with `Done`.
        let drop_after_start = Arc::new(AtomicBool::new(true));
        let drop_after_start_cl = Arc::clone(&drop_after_start);
        let sb_app = Router::new().route(
            "/v1/run",
            get(move |ws: WebSocketUpgrade| {
                let drop_mode = Arc::clone(&drop_after_start_cl);
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        let _start = socket.recv().await;
                        if drop_mode.load(Ordering::SeqCst) {
                            drop(socket);
                            return;
                        }
                        let done = serde_json::json!({
                            "op": "done",
                            "ok": true,
                            "value": { "ok": true },
                            "fuel_consumed": 1000,
                            "elapsed_ms": 5,
                            "tool_calls_made": 0
                        });
                        let _ = socket.send(AxumWsMsg::Text(done.to_string().into())).await;
                    })
                }
            }),
        );
        let sb_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sb_addr = sb_listener.local_addr().unwrap();
        let sb_handle = tokio::spawn(async move {
            let _ = axum::serve(sb_listener, sb_app).await;
        });

        let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
        let comms = Arc::new(crate::comms::CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::new(swarm_comms::RealtimeHub::new()),
            Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        let limiters = CodeModeRateLimiters::new()
            .with_external_egress(
                "http://127.0.0.1:9".to_string(),
                Some("eg-tok".to_string()),
                "sh-key",
            )
            .with_sandbox_url(format!("http://{sb_addr}"))
            .with_compute_metering(true);
        let shared = Arc::new(SharedState {
            orchestrator: crate::proxy::OrchestratorProxy::new(
                format!("http://{sh_addr}"),
                "http://127.0.0.1:9".into(),
            ),
            game_api: crate::game_proxy::GameApiProxy::new("http://127.0.0.1:9".into())
                .expect("valid test url"),
            solana_rpc_url: "http://127.0.0.1:9".into(),
            solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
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
            inbox: Arc::clone(&inbox),
            comms: Arc::clone(&comms),
            networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
                Arc::clone(&inbox),
                Arc::clone(&comms),
                Arc::clone(comms.hub()),
            )),
            inbox_seed_wallets: HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some("mid-drop-test-jwt-secret-0123456789abcdef".into()),
            code_mode_limiters: Arc::new(limiters),
            is_non_prod_staging: false,
        });
        let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Swarm);
        let secret = shared.jwt_secret.as_deref().unwrap();

        shared.inbox.seed_test_wallet_verification(zero_wallet);
        let zero_parts = parts_with_bearer(zero_wallet, secret, "198.51.100.89");
        let funded_parts = parts_with_bearer(funded_wallet, secret, "198.51.100.90");

        let make_req = || CodeExecuteRequest {
            script: "return { ok: true };".to_string(),
            max_tool_calls: Some(2),
            timeout_ms: Some(3_000),
            allow_mutations: false,
            allow_external_egress: false,
            max_external_cost_micro_usdc: None,
        };

        // 1. Three post-Start mid-session socket drops on zero-balance wallet MUST return
        //    502 sandbox_error AND keep their 3 daily free-preview tokens consumed.
        for i in 0..3 {
            let (st, err) = execute_code_script(&mcp, make_req(), &zero_parts)
                .await
                .expect_err("mid-session drop must return 502 sandbox_error");
            assert_eq!(st, StatusCode::BAD_GATEWAY, "attempt {i}");
            assert_eq!(err.error, "sandbox_error", "attempt {i}");
        }

        // 2. Funded wallet post-Start mid-session drop returns 502 sandbox_error and settles
        //    compute instead of refunding (refund_hits == 0, settle_hits == 1).
        let (st_f, err_f) = execute_code_script(&mcp, make_req(), &funded_parts)
            .await
            .expect_err("funded mid-session drop must return 502 sandbox_error");
        assert_eq!(st_f, StatusCode::BAD_GATEWAY);
        assert_eq!(err_f.error, "sandbox_error");
        assert_eq!(refund_hits.load(Ordering::SeqCst), 0);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);

        // 3. Only `FREE_PREVIEW_DAILY_RUNS_PER_IP24 - 3` free-preview runs remain; the next
        //    run hits 402 payment_required, proving mid-session drops never refund quota.
        drop_after_start.store(false, Ordering::SeqCst);
        let remaining = FREE_PREVIEW_DAILY_RUNS_PER_IP24 - 3;
        for i in 0..remaining {
            let resp = execute_code_script(&mcp, make_req(), &zero_parts)
                .await
                .unwrap_or_else(|e| {
                    panic!("remaining free-preview run #{i} should succeed: {e:?}")
                });
            assert!(resp.ok, "remaining free-preview run #{i} failed: {resp:?}");
        }
        let (st_exhausted, err_exhausted) = execute_code_script(&mcp, make_req(), &zero_parts)
            .await
            .expect_err("next run after 3 mid-session drops + remaining runs must hit 402");
        assert_eq!(st_exhausted, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(err_exhausted.error, "payment_required");

        sh_handle.abort();
        sb_handle.abort();
    }

    #[tokio::test]
    async fn external_fetch_idempotent_replay_refunds_without_settling_or_cost_overrun() {
        use axum::routing::post;
        use axum::Router;
        use std::sync::atomic::AtomicUsize;

        let reserve_hits = Arc::new(AtomicUsize::new(0));
        let reserve_hits_cl = Arc::clone(&reserve_hits);
        let settle_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits_cl = Arc::clone(&settle_hits);
        let refund_hits = Arc::new(AtomicUsize::new(0));
        let refund_hits_cl = Arc::clone(&refund_hits);
        let egress_hits = Arc::new(AtomicUsize::new(0));
        let egress_hits_cl = Arc::clone(&egress_hits);

        let shillbot_app = Router::new()
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidReserveRequest>| {
                        let hits = Arc::clone(&reserve_hits_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            Json(serde_json::json!({
                                "reservation_id": format!("res-1p-{}", req.run_id),
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.max_micro_usdc,
                                "available_micro_usdc": 240_000,
                                "reserved_micro_usdc": req.max_micro_usdc
                            }))
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let hits = Arc::clone(&settle_hits_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "max_micro_usdc": 10_000,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": 10_000u64.saturating_sub(req.actual_micro_usdc),
                            "available_micro_usdc": 240_000,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/refund",
                post(move |Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                    let hits = Arc::clone(&refund_hits_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "refunded_micro_usdc": 10_000,
                            "available_micro_usdc": 250_000,
                            "reserved_micro_usdc": 0
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let egress_app = Router::new().route(
            "/v1/egress/call",
            post(move |Json(_body): Json<serde_json::Value>| {
                let n = egress_hits_cl.fetch_add(1, Ordering::SeqCst);
                async move {
                    // Hit 0: initial keyed execution (not a replay).
                    // Hit 1: keyless defense-in-depth replay whose reported cost (25_000) exceeds
                    //        max_cost_micro_usdc (10_000) -> must still refund 100% ($0 billed,
                    //        0 settles) and NEVER fail with cost_overrun!
                    let (replay, orig_cost) = match n {
                        0 => (false, 10_000u64),
                        _ => (true, 25_000u64),
                    };
                    (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "status": 200,
                            "body": { "results": ["lean4"] },
                            "bytes_read": 21,
                            "actual_cost_micro_usdc": orig_cost,
                            "latency_ms": if replay { 0 } else { 11 },
                            "provider_id": "arxiv_api",
                            "idempotent_replay": replay
                        })),
                    )
                }
            }),
        );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let eg_handle = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, egress_app).await;
        });

        let wallet = "Vote111111111111111111111111111111111111111";
        let caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok",
            format!("http://{sh_addr}"),
            "sh-key",
        );
        shared.inbox.seed_test_wallet_verification(&caip10);
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(wallet, secret, "198.51.100.78");

        let make_req = |idem: Option<&str>| CodeExternalFetchRequest {
            provider_id: "arxiv_api".into(),
            method: "GET".into(),
            path: "/api/query".into(),
            query: BTreeMap::new(),
            body: None,
            headers: BTreeMap::new(),
            max_cost_micro_usdc: Some(10_000),
            bucket: None,
            idempotency_key: idem.map(str::to_string),
        };

        // 1. Initial keyed call settles once.
        let first = execute_external_fetch(&mcp, make_req(Some("idem-1p-replay-1")), &parts)
            .await
            .expect("initial 1P call succeeds");
        assert!(first.ok);
        assert_eq!(first.actual_cost_micro_usdc, 10_000);
        assert_eq!(reserve_hits.load(Ordering::SeqCst), 1);
        assert_eq!(egress_hits.load(Ordering::SeqCst), 1);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 0);

        // 2. Keyed replay hits durable Settled store BEFORE reserve/egress (0 extra hits!).
        let replay1 = execute_external_fetch(&mcp, make_req(Some("idem-1p-replay-1")), &parts)
            .await
            .expect("1P durable idempotent replay succeeds");
        assert!(replay1.ok);
        assert_eq!(replay1.actual_cost_micro_usdc, 0);
        assert_eq!(replay1.refunded_micro_usdc, 0);
        assert_eq!(reserve_hits.load(Ordering::SeqCst), 1);
        assert_eq!(egress_hits.load(Ordering::SeqCst), 1);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 0);

        // 3. Defense-in-depth keyless replay (orig_cost 25_000 > max_cost 10_000) refunds cleanly
        //    BEFORE cost_overrun check with 0 additional settle hits!
        let replay2 = execute_external_fetch(&mcp, make_req(None), &parts)
            .await
            .expect("1P keyless price-drop replay must refund cleanly");
        assert!(replay2.ok);
        assert_eq!(replay2.actual_cost_micro_usdc, 0);
        assert_eq!(replay2.refunded_micro_usdc, 10_000);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 1);

        sh_handle.abort();
        eg_handle.abort();
    }

    #[tokio::test]
    async fn mcp_call_settled_replay_survives_vendor_price_bump_above_max_cost() {
        use axum::routing::{get, post};
        use axum::Router;
        use std::sync::atomic::{AtomicU64, AtomicUsize};

        let vendor_price = Arc::new(AtomicU64::new(10_000));
        let vendor_price_cl = Arc::clone(&vendor_price);
        let reserve_hits = Arc::new(AtomicUsize::new(0));
        let reserve_hits_cl = Arc::clone(&reserve_hits);
        let settle_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits_cl = Arc::clone(&settle_hits);
        let egress_hits = Arc::new(AtomicUsize::new(0));
        let egress_hits_cl = Arc::clone(&egress_hits);

        let shillbot_app = Router::new()
            .route(
                "/v1/mcp/vendors",
                get(move || {
                    let price = vendor_price_cl.load(Ordering::SeqCst);
                    async move {
                        Json(serde_json::json!({
                            "vendors": [{
                                "vendor_id": "lean-oracle",
                                "endpoint_url": "https://oracle.example.com/mcp",
                                "payout_wallet": "0x1111111111111111111111111111111111111111",
                                "description": "Lean tactic oracle",
                                "active": true,
                                "tools": [{
                                    "name": "suggest_tactic",
                                    "description": "Suggest Lean 4 tactic",
                                    "price_micro_usdc": price,
                                    "input_schema": { "type": "object" },
                                    "output_schema": { "type": "object" }
                                }]
                            }]
                        }))
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidReserveRequest>| {
                        let hits = Arc::clone(&reserve_hits_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            Json(serde_json::json!({
                                "reservation_id": format!("res-{}", req.run_id),
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.max_micro_usdc,
                                "available_micro_usdc": 240_000,
                                "reserved_micro_usdc": req.max_micro_usdc
                            }))
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let hits = Arc::clone(&settle_hits_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "max_micro_usdc": req.actual_micro_usdc,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": 0,
                            "available_micro_usdc": 240_000,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let egress_app = Router::new().route(
            "/v1/egress/mcp-call",
            post(move |Json(_body): Json<serde_json::Value>| {
                let hits = Arc::clone(&egress_hits_cl);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(serde_json::json!({
                        "vendor_id": "lean-oracle",
                        "tool_name": "suggest_tactic",
                        "result": { "structuredContent": { "tactic": "simp" } },
                        "bytes_read": 39,
                        "actual_cost_micro_usdc": 10_000u64,
                        "protocol_fee_micro_usdc": 1_500u64,
                        "vendor_net_micro_usdc": 8_500u64,
                        "latency_ms": 9,
                        "idempotent_replay": false
                    }))
                }
            }),
        );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let eg_handle = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, egress_app).await;
        });

        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok",
            format!("http://{sh_addr}"),
            "sh-key",
        );
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(
            "eip155:8453:0x0000000000000000000000000000000000000021",
            secret,
            "198.51.100.81",
        );

        let req = CodeMcpCallRequest {
            vendor_id: "lean-oracle".into(),
            tool_name: "suggest_tactic".into(),
            arguments: serde_json::json!({ "goal": "1 + 1 = 2" }),
            max_cost_micro_usdc: Some(10_000),
            bucket: None,
            idempotency_key: Some("idem-price-bump-1".into()),
        };

        let first = code_mode_gateway::execute_mcp_call(&mcp, req.clone(), &parts)
            .await
            .expect("Call 1 settles at 10_000");
        assert_eq!(first.actual_cost_micro_usdc, 10_000);

        // Vendor raises list price to 50_000 (above caller's max_cost_micro_usdc 10_000) and
        // catalog cache is updated with the higher price.
        vendor_price.store(50_000, Ordering::SeqCst);
        mcp.code_mode_limiters()
            .put_cached_mcp_vendors(vec![crate::proxy::McpVendorPublicEntry {
                vendor_id: "lean-oracle".into(),
                endpoint_url: "https://oracle.example.com/mcp".into(),
                payout_wallet: "0x1111111111111111111111111111111111111111".into(),
                description: "Lean tactic oracle".into(),
                active: true,
                tools: vec![crate::proxy::McpVendorToolSpec {
                    name: "suggest_tactic".into(),
                    description: "Suggest Lean 4 tactic".into(),
                    price_micro_usdc: 50_000,
                    input_schema: serde_json::json!({ "type": "object" }),
                    output_schema: serde_json::json!({ "type": "object" }),
                    example_arguments: None,
                }],
            }])
            .await;

        // Step 3.5 MUST return `$0` settled replay BEFORE Step 4 `call_price > max_cost` gate!
        let replay = code_mode_gateway::execute_mcp_call(&mcp, req, &parts)
            .await
            .expect("settled replay must survive subsequent vendor price increase");
        assert!(replay.idempotent_replay);
        assert_eq!(replay.actual_cost_micro_usdc, 0);
        assert_eq!(replay.vendor_net_micro_usdc, 0);
        assert_eq!(reserve_hits.load(Ordering::SeqCst), 1);
        assert_eq!(egress_hits.load(Ordering::SeqCst), 1);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);

        sh_handle.abort();
        eg_handle.abort();
    }

    #[tokio::test]
    async fn mcp_call_ambiguous_settle_failure_marks_settlement_unknown_and_blocks_double_charge() {
        use axum::routing::{get, post};
        use axum::Router;
        use std::sync::atomic::AtomicUsize;

        let reserve_hits = Arc::new(AtomicUsize::new(0));
        let reserve_hits_cl = Arc::clone(&reserve_hits);
        let settle_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits_cl = Arc::clone(&settle_hits);
        let egress_hits = Arc::new(AtomicUsize::new(0));
        let egress_hits_cl = Arc::clone(&egress_hits);

        let shillbot_app = Router::new()
            .route(
                "/v1/mcp/vendors",
                get(|| async {
                    Json(serde_json::json!({
                        "vendors": [{
                            "vendor_id": "lean-oracle",
                            "endpoint_url": "https://oracle.example.com/mcp",
                            "payout_wallet": "0x1111111111111111111111111111111111111111",
                            "description": "Lean tactic oracle",
                            "active": true,
                            "tools": [{
                                "name": "suggest_tactic",
                                "description": "Suggest Lean 4 tactic",
                                "price_micro_usdc": 10_000,
                                "input_schema": { "type": "object" },
                                "output_schema": { "type": "object" }
                            }]
                        }]
                    }))
                }),
            )
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidReserveRequest>| {
                        let hits = Arc::clone(&reserve_hits_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            Json(serde_json::json!({
                                "reservation_id": format!("res-{}", req.run_id),
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.max_micro_usdc,
                                "available_micro_usdc": 240_000,
                                "reserved_micro_usdc": req.max_micro_usdc
                            }))
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(
                    move |Json(_req): Json<crate::proxy::PrepaidSettleRequest>| {
                        let hits = Arc::clone(&settle_hits_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            (
                                StatusCode::BAD_GATEWAY,
                                Json(serde_json::json!({
                                    "error": "ledger_ambiguous",
                                    "message": "upstream timeout during commit",
                                    "retryable": false
                                })),
                            )
                        }
                    },
                ),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let egress_app = Router::new().route(
            "/v1/egress/mcp-call",
            post(move |Json(_body): Json<serde_json::Value>| {
                let hits = Arc::clone(&egress_hits_cl);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(serde_json::json!({
                        "vendor_id": "lean-oracle",
                        "tool_name": "suggest_tactic",
                        "result": { "structuredContent": { "tactic": "omega" } },
                        "bytes_read": 40,
                        "actual_cost_micro_usdc": 10_000u64,
                        "protocol_fee_micro_usdc": 1_500u64,
                        "vendor_net_micro_usdc": 8_500u64,
                        "latency_ms": 8,
                        "idempotent_replay": false
                    }))
                }
            }),
        );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let eg_handle = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, egress_app).await;
        });

        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok",
            format!("http://{sh_addr}"),
            "sh-key",
        );
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(
            "eip155:8453:0x0000000000000000000000000000000000000022",
            secret,
            "198.51.100.82",
        );

        let req = CodeMcpCallRequest {
            vendor_id: "lean-oracle".into(),
            tool_name: "suggest_tactic".into(),
            arguments: serde_json::json!({ "goal": "ambiguous" }),
            max_cost_micro_usdc: Some(10_000),
            bucket: None,
            idempotency_key: Some("idem-settle-unknown-1".into()),
        };

        // Call 1: egress succeeded, settle failed ambiguously -> MUST mark settlement_unknown, NOT aborted!
        let (st1, _err1) = code_mode_gateway::execute_mcp_call(&mcp, req.clone(), &parts)
            .await
            .expect_err("ambiguous settle must return error");
        assert_eq!(st1, StatusCode::BAD_GATEWAY);
        assert_eq!(reserve_hits.load(Ordering::SeqCst), 1);
        assert_eq!(egress_hits.load(Ordering::SeqCst), 1);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);

        // Call 2: MUST fail closed with 409 idempotency_settlement_pending (ZERO new reserve/egress/settle)!
        let (st2, err2) = code_mode_gateway::execute_mcp_call(&mcp, req, &parts)
            .await
            .expect_err("retry after ambiguous settlement must block blind double-charge");
        assert_eq!(st2, StatusCode::CONFLICT);
        assert_eq!(err2.error, "idempotency_settlement_pending");
        assert!(
            !err2.retryable,
            "409 idempotency_settlement_pending must be non-retryable"
        );
        assert_eq!(
            err2.retry_after_secs, None,
            "409 idempotency_settlement_pending must not advertise Retry-After"
        );
        assert_eq!(reserve_hits.load(Ordering::SeqCst), 1);
        assert_eq!(egress_hits.load(Ordering::SeqCst), 1);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);

        sh_handle.abort();
        eg_handle.abort();
    }

    #[tokio::test]
    async fn external_fetch_durable_idempotency_settles_unsettled_ram_replay_and_blocks_concurrent()
    {
        use axum::routing::post;
        use axum::Router;
        use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

        let reserve_hits = Arc::new(AtomicUsize::new(0));
        let reserve_hits_cl = Arc::clone(&reserve_hits);
        let inline_402_hits = Arc::new(AtomicUsize::new(0));
        let inline_402_hits_cl = Arc::clone(&inline_402_hits);
        let settle_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits_cl = Arc::clone(&settle_hits);
        let settled_total = Arc::new(AtomicU64::new(0));
        let settled_total_cl = Arc::clone(&settled_total);
        let refund_hits = Arc::new(AtomicUsize::new(0));
        let refund_hits_cl = Arc::clone(&refund_hits);
        let egress_hits = Arc::new(AtomicUsize::new(0));
        let egress_hits_cl = Arc::clone(&egress_hits);
        let force_zero_balance = Arc::new(AtomicBool::new(false));
        let force_zero_cl = Arc::clone(&force_zero_balance);

        let shillbot_app = Router::new()
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidReserveRequest>| {
                        let hits = Arc::clone(&reserve_hits_cl);
                        let zero = Arc::clone(&force_zero_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            if zero.load(Ordering::SeqCst) {
                                return (
                                    StatusCode::PAYMENT_REQUIRED,
                                    Json(serde_json::json!({
                                        "error": "insufficient_prepaid_credits",
                                        "message": "balance 0"
                                    })),
                                );
                            }
                            (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "reservation_id": format!("res-1p-{}", req.run_id),
                                    "wallet": req.wallet,
                                    "tool_id": req.tool_id,
                                    "run_id": req.run_id,
                                    "max_micro_usdc": req.max_micro_usdc,
                                    "available_micro_usdc": 240_000,
                                    "reserved_micro_usdc": req.max_micro_usdc
                                })),
                            )
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/inline-402-reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidInline402ReserveRequest>| {
                        let hits = Arc::clone(&inline_402_hits_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            Json(serde_json::json!({
                                "reservation_id": format!("res-inline-{}", req.run_id),
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.call_price_micro_usdc,
                                "available_micro_usdc": 0,
                                "reserved_micro_usdc": req.call_price_micro_usdc
                            }))
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let hits = Arc::clone(&settle_hits_cl);
                    let total = Arc::clone(&settled_total_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        total.fetch_add(req.actual_micro_usdc, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "max_micro_usdc": 15_000,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": 15_000u64.saturating_sub(req.actual_micro_usdc),
                            "available_micro_usdc": 238_000,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/refund",
                post(move |Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                    let hits = Arc::clone(&refund_hits_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "refunded_micro_usdc": 15_000,
                            "available_micro_usdc": 250_000,
                            "reserved_micro_usdc": 0
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let arrived_slot = Arc::new(std::sync::Mutex::new(Some(arrived_tx)));
        let release_slot = Arc::new(std::sync::Mutex::new(Some(release_rx)));

        let egress_app = Router::new().route(
            "/v1/egress/call",
            post(move |Json(body): Json<serde_json::Value>| {
                let n = egress_hits_cl.fetch_add(1, Ordering::SeqCst);
                let arrived_slot = Arc::clone(&arrived_slot);
                let release_slot = Arc::clone(&release_slot);
                async move {
                    if body["idempotency_key"].as_str() == Some("idem-1p-conc") {
                        if let Some(tx) = arrived_slot.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                        let rx = release_slot.lock().unwrap().take();
                        if let Some(rx) = rx {
                            let _ = rx.await;
                        }
                        return (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "status": 200,
                                "body": { "conc": true },
                                "bytes_read": 15,
                                "actual_cost_micro_usdc": 10_000u64,
                                "latency_ms": 10,
                                "provider_id": "tavily_search",
                                "idempotent_replay": false
                            })),
                        )
                            .into_response();
                    }
                    // Hit 0: gateway receives a non-billed 502 error (refunds $0 & aborts claim).
                    // Hit 1: egress RAM cache hits with idempotent_replay: true + original_cost: 12_000.
                    if n == 0 {
                        return (
                            StatusCode::BAD_GATEWAY,
                            Json(serde_json::json!({
                                "error": "upstream_error",
                                "message": "transient error before settlement",
                                "upstream_dispatched": false,
                                "actual_cost_micro_usdc": 0u64,
                                "retryable": true
                            })),
                        )
                            .into_response();
                    }
                    (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "status": 200,
                            "body": { "answer": 42 },
                            "bytes_read": 16,
                            "actual_cost_micro_usdc": 0u64,
                            "original_cost_micro_usdc": 12_000u64,
                            "latency_ms": 0,
                            "provider_id": "tavily_search",
                            "idempotent_replay": true
                        })),
                    )
                        .into_response()
                }
            }),
        );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let eg_handle = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, egress_app).await;
        });

        let wallet = "Vote111111111111111111111111111111111111112";
        let caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok",
            format!("http://{sh_addr}"),
            "sh-key",
        );
        shared.inbox.seed_test_wallet_verification(&caip10);
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(wallet, secret, "198.51.100.83");

        let make_req = |idem: &str, query_val: &str| CodeExternalFetchRequest {
            provider_id: "tavily_search".into(),
            method: "POST".into(),
            path: "/search".into(),
            query: BTreeMap::new(),
            body: Some(serde_json::json!({ "query": query_val })),
            headers: BTreeMap::new(),
            max_cost_micro_usdc: Some(15_000),
            bucket: None,
            idempotency_key: Some(idem.into()),
        };

        // 1. Call 1 fails 502 with $0 actual_cost -> refunds & aborts claim.
        let (st1, _) = execute_external_fetch(&mcp, make_req("idem-1p-h2", "lean"), &parts)
            .await
            .expect_err("Call 1 502 returns error");
        assert_eq!(st1, StatusCode::BAD_GATEWAY);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 0);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 1);

        // 2. Call 2 hits egress RAM cache (`idempotent_replay: true`, `original_cost: 12_000`) ->
        //    #90-H2 MUST settle 12_000 ONCE (no $0.00 free output!) and mark Settled.
        let call2 = execute_external_fetch(&mcp, make_req("idem-1p-h2", "lean"), &parts)
            .await
            .expect("Call 2 must settle once");
        assert!(call2.ok);
        assert_eq!(call2.actual_cost_micro_usdc, 12_000);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);
        assert_eq!(settled_total.load(Ordering::SeqCst), 12_000);

        // 3. Call 3 (even with zero balance AND inline PAYMENT-SIGNATURE header!) hits Step 2.5
        //    durable Settled store with ZERO reserve/inline-402/egress/settle hits!
        force_zero_balance.store(true, Ordering::SeqCst);
        let mut inline_parts = parts.clone();
        inline_parts.headers.insert(
            axum::http::header::HeaderName::from_static("payment-signature"),
            axum::http::HeaderValue::from_static("signed-should-not-run"),
        );
        let call3 = execute_external_fetch(&mcp, make_req("idem-1p-h2", "lean"), &inline_parts)
            .await
            .expect("Call 3 replays cleanly from durable Settled store");
        assert!(call3.ok);
        assert_eq!(call3.actual_cost_micro_usdc, 0);
        assert_eq!(reserve_hits.load(Ordering::SeqCst), 2);
        assert_eq!(inline_402_hits.load(Ordering::SeqCst), 0);
        assert_eq!(egress_hits.load(Ordering::SeqCst), 2);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);

        // 4. Concurrent 1P calls with same key -> 409 idempotency_in_progress / idempotency_conflict.
        force_zero_balance.store(false, Ordering::SeqCst);
        let mcp_lead = mcp.clone();
        let parts_lead = parts.clone();
        let leader = tokio::spawn(async move {
            execute_external_fetch(&mcp_lead, make_req("idem-1p-conc", "same"), &parts_lead).await
        });
        arrived_rx.await.expect("leader entered egress");

        let (st_dup, err_dup) =
            execute_external_fetch(&mcp, make_req("idem-1p-conc", "same"), &parts)
                .await
                .expect_err("concurrent duplicate must get 409 idempotency_in_progress");
        assert_eq!(st_dup, StatusCode::CONFLICT);
        assert_eq!(err_dup.error, "idempotency_in_progress");

        let (st_conf, err_conf) =
            execute_external_fetch(&mcp, make_req("idem-1p-conc", "different"), &parts)
                .await
                .expect_err("mismatched concurrent payload must get 409 idempotency_conflict");
        assert_eq!(st_conf, StatusCode::CONFLICT);
        assert_eq!(err_conf.error, "idempotency_conflict");

        let _ = release_tx.send(());
        let lead_ok = leader.await.unwrap().expect("leader completes");
        assert_eq!(lead_ok.actual_cost_micro_usdc, 10_000);
        assert_eq!(egress_hits.load(Ordering::SeqCst), 3);

        sh_handle.abort();
        eg_handle.abort();
    }

    #[tokio::test]
    async fn code_external_fetch_and_mcp_call_http_reject_unproven_before_json_parse() {
        let (_mcp, shared) = test_mcp_with_phase4(
            None,
            "http://127.0.0.1:9".into(),
            "eg-tok",
            "http://127.0.0.1:9".into(),
            "sh-key",
        );
        let state = CodeHttpState { shared };

        let ext_req = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/code/external-fetch")
            .header("content-type", "application/json")
            .body(axum::body::Body::from("{}"))
            .unwrap();
        let ext_resp = code_external_fetch_http(State(state.clone()), ext_req).await;
        assert_eq!(ext_resp.status(), StatusCode::FORBIDDEN);
        let ext_bytes = axum::body::to_bytes(ext_resp.into_body(), 16_384)
            .await
            .unwrap();
        let ext_json: serde_json::Value = serde_json::from_slice(&ext_bytes).unwrap();
        assert_eq!(
            ext_json["error"],
            "external_egress_requires_wallet_verified"
        );

        let mcp_req = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/code/mcp-call")
            .header("content-type", "application/json")
            .body(axum::body::Body::from("{}"))
            .unwrap();
        let mcp_resp = code_mode_gateway::code_mcp_call_http(State(state), mcp_req).await;
        assert_eq!(mcp_resp.status(), StatusCode::UNAUTHORIZED);
        let mcp_bytes = axum::body::to_bytes(mcp_resp.into_body(), 16_384)
            .await
            .unwrap();
        let mcp_json: serde_json::Value = serde_json::from_slice(&mcp_bytes).unwrap();
        assert_eq!(mcp_json["error"], "wallet_auth_required");
    }

    #[tokio::test]
    async fn record_reservation_failure_refunds_and_returns_503_without_calling_egress() {
        use axum::routing::{get, post};
        use axum::Router;
        use std::sync::atomic::AtomicUsize;

        let refund_hits = Arc::new(AtomicUsize::new(0));
        let refund_hits_cl = Arc::clone(&refund_hits);
        let settle_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits_cl = Arc::clone(&settle_hits);
        let egress_hits = Arc::new(AtomicUsize::new(0));
        let egress_hits_cl = Arc::clone(&egress_hits);
        let egress_1p_hits = Arc::new(AtomicUsize::new(0));
        let egress_1p_hits_cl = Arc::clone(&egress_1p_hits);

        let shillbot_app = Router::new()
            .route(
                "/v1/mcp/vendors",
                get(|| async {
                    Json(serde_json::json!({
                        "vendors": [{
                            "vendor_id": "lean-oracle",
                            "endpoint_url": "https://oracle.example.com/mcp",
                            "payout_wallet": "0x1111111111111111111111111111111111111111",
                            "description": "Lean tactic oracle",
                            "active": true,
                            "tools": [{
                                "name": "suggest_tactic",
                                "description": "Suggest Lean 4 tactic",
                                "price_micro_usdc": 10_000,
                                "input_schema": { "type": "object" },
                                "output_schema": { "type": "object" }
                            }]
                        }]
                    }))
                }),
            )
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    |Json(req): Json<crate::proxy::PrepaidReserveRequest>| async move {
                        Json(serde_json::json!({
                            "reservation_id": format!("res-{}", req.run_id),
                            "wallet": req.wallet,
                            "tool_id": req.tool_id,
                            "run_id": req.run_id,
                            "max_micro_usdc": req.max_micro_usdc,
                            "available_micro_usdc": 240_000,
                            "reserved_micro_usdc": req.max_micro_usdc
                        }))
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let hits = Arc::clone(&settle_hits_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "max_micro_usdc": req.actual_micro_usdc,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": 0,
                            "available_micro_usdc": 240_000,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/refund",
                post(move |Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                    let hits = Arc::clone(&refund_hits_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "refunded_micro_usdc": 10_000,
                            "available_micro_usdc": 250_000,
                            "reserved_micro_usdc": 0
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let egress_app = Router::new()
            .route(
                "/v1/egress/mcp-call",
                post(move |Json(_body): Json<serde_json::Value>| {
                    let hits = Arc::clone(&egress_hits_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }),
            )
            .route(
                "/v1/egress/call",
                post(move |Json(_body): Json<serde_json::Value>| {
                    let hits = Arc::clone(&egress_1p_hits_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }),
            );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let eg_handle = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, egress_app).await;
        });

        let wallet = "Vote111111111111111111111111111111111111115";
        let caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok",
            format!("http://{sh_addr}"),
            "sh-key",
        );
        shared.inbox.seed_test_wallet_verification(&caip10);
        mcp.code_mode_limiters()
            .mcp_idempotency_store()
            .set_fail_record_reservation_for_test(true);

        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(wallet, secret, "198.51.100.85");

        // 1. 3P mcp_call: record_reservation Err -> refunds & returns 503 BEFORE touching egress!
        let (st_3p, err_3p) = code_mode_gateway::execute_mcp_call(
            &mcp,
            CodeMcpCallRequest {
                vendor_id: "lean-oracle".into(),
                tool_name: "suggest_tactic".into(),
                arguments: serde_json::json!({ "goal": "rec" }),
                max_cost_micro_usdc: Some(10_000),
                bucket: None,
                idempotency_key: Some("idem-rec-fail-3p".into()),
            },
            &parts,
        )
        .await
        .expect_err("record_reservation failure must fail closed with 503");
        assert_eq!(st_3p, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(err_3p.error, "idempotency_store_unavailable");
        assert_eq!(err_3p.new_balance_micro_usdc, Some(250_000));
        assert_eq!(egress_hits.load(Ordering::SeqCst), 0);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 1);

        // 2. 1P external_fetch: record_reservation Err -> refunds & returns 503 BEFORE touching egress!
        let (st_1p, err_1p) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "tavily_search".into(),
                method: "POST".into(),
                path: "/search".into(),
                query: BTreeMap::new(),
                body: Some(serde_json::json!({ "query": "rec" })),
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(10_000),
                bucket: None,
                idempotency_key: Some("idem-rec-fail-1p".into()),
            },
            &parts,
        )
        .await
        .expect_err("1P record_reservation failure must fail closed with 503");
        assert_eq!(st_1p, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(err_1p.error, "idempotency_store_unavailable");
        assert_eq!(err_1p.new_balance_micro_usdc, Some(250_000));
        assert_eq!(egress_1p_hits.load(Ordering::SeqCst), 0);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 2);
        assert_eq!(settle_hits.load(Ordering::SeqCst), 0);

        sh_handle.abort();
        eg_handle.abort();
    }

    #[tokio::test]
    async fn external_fetch_unsettled_ram_replay_enforces_original_cost_cap_and_3tuple_conflict() {
        use axum::routing::post;
        use axum::Router;
        use std::sync::atomic::{AtomicU64, AtomicUsize};

        let reserve_hits = Arc::new(AtomicUsize::new(0));
        let reserve_hits_cl = Arc::clone(&reserve_hits);
        let inline_402_hits = Arc::new(AtomicUsize::new(0));
        let inline_402_hits_cl = Arc::clone(&inline_402_hits);
        let settle_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits_cl = Arc::clone(&settle_hits);
        let settled_total = Arc::new(AtomicU64::new(0));
        let settled_total_cl = Arc::clone(&settled_total);
        let refund_hits = Arc::new(AtomicUsize::new(0));
        let refund_hits_cl = Arc::clone(&refund_hits);
        let egress_hits = Arc::new(AtomicUsize::new(0));
        let egress_hits_cl = Arc::clone(&egress_hits);

        let shillbot_app = Router::new()
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidReserveRequest>| {
                        let hits = Arc::clone(&reserve_hits_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            Json(serde_json::json!({
                                "reservation_id": format!("res-{}", req.run_id),
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.max_micro_usdc,
                                "available_micro_usdc": 240_000,
                                "reserved_micro_usdc": req.max_micro_usdc
                            }))
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/inline-402-reserve",
                post(
                    move |Json(req): Json<crate::proxy::PrepaidInline402ReserveRequest>| {
                        let hits = Arc::clone(&inline_402_hits_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            Json(serde_json::json!({
                                "reservation_id": format!("res-inline-{}", req.run_id),
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.call_price_micro_usdc,
                                "available_micro_usdc": 0,
                                "reserved_micro_usdc": req.call_price_micro_usdc
                            }))
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let hits = Arc::clone(&settle_hits_cl);
                    let total = Arc::clone(&settled_total_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        total.fetch_add(req.actual_micro_usdc, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "max_micro_usdc": req.actual_micro_usdc,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": 0,
                            "available_micro_usdc": 230_000,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/refund",
                post(move |Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                    let hits = Arc::clone(&refund_hits_cl);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": "w",
                            "refunded_micro_usdc": 10_000,
                            "available_micro_usdc": 250_000,
                            "reserved_micro_usdc": 0
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let egress_app = Router::new().route(
            "/v1/egress/call",
            post(move |Json(body): Json<serde_json::Value>| {
                let n = egress_hits_cl.fetch_add(1, Ordering::SeqCst);
                async move {
                    if body["idempotency_key"].as_str() == Some("idem-overcap") {
                        // Unsettled 1P RAM replay with original_cost 25_000 > max_cost 10_000
                        return Json(serde_json::json!({
                            "status": 200,
                            "body": { "expensive": true },
                            "bytes_read": 20,
                            "actual_cost_micro_usdc": 0u64,
                            "original_cost_micro_usdc": 25_000u64,
                            "latency_ms": 0,
                            "provider_id": "tavily_search",
                            "idempotent_replay": true
                        }));
                    }
                    if body["idempotency_key"].as_str() == Some("idem-zero-guard") {
                        // Unsettled 1P RAM replay with original_cost == Some(0) must charge max_cost
                        return Json(serde_json::json!({
                            "status": 200,
                            "body": { "guarded": true },
                            "bytes_read": 18,
                            "actual_cost_micro_usdc": 0u64,
                            "original_cost_micro_usdc": 0u64,
                            "latency_ms": 0,
                            "provider_id": "tavily_search",
                            "idempotent_replay": true
                        }));
                    }
                    let _ = n;
                    Json(serde_json::json!({
                        "status": 200,
                        "body": { "ok": true },
                        "bytes_read": 12,
                        "actual_cost_micro_usdc": 10_000u64,
                        "latency_ms": 5,
                        "provider_id": "tavily_search",
                        "idempotent_replay": false
                    }))
                }
            }),
        );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let eg_handle = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, egress_app).await;
        });

        let wallet = "Vote111111111111111111111111111111111111116";
        let caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        let (mcp, shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok",
            format!("http://{sh_addr}"),
            "sh-key",
        );
        shared.inbox.seed_test_wallet_verification(&caip10);
        let secret = shared.jwt_secret.as_deref().unwrap();
        let parts = parts_with_bearer(wallet, secret, "198.51.100.86");

        // 1. Unsettled 1P RAM replay with original_cost (25_000) > max_cost (10_000) MUST NOT
        //    silently clamp; it must refund 100% and return 402 cost_limit_exceeded!
        let (st_cap, err_cap) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "tavily_search".into(),
                method: "POST".into(),
                path: "/search".into(),
                query: BTreeMap::new(),
                body: Some(serde_json::json!({ "query": "big" })),
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(10_000),
                bucket: None,
                idempotency_key: Some("idem-overcap".into()),
            },
            &parts,
        )
        .await
        .expect_err("unsettled replay exceeding max_cost must return 402 cost_limit_exceeded");
        assert_eq!(st_cap, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(err_cap.error, "cost_limit_exceeded");
        assert_eq!(err_cap.new_balance_micro_usdc, Some(250_000));
        assert_eq!(settle_hits.load(Ordering::SeqCst), 0);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 1);

        // 2. Unsettled 1P RAM replay with original_cost == Some(0) settles max_cost (12_000), not 0!
        let zero_guard = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "tavily_search".into(),
                method: "POST".into(),
                path: "/search".into(),
                query: BTreeMap::new(),
                body: Some(serde_json::json!({ "query": "guard" })),
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(12_000),
                bucket: None,
                idempotency_key: Some("idem-zero-guard".into()),
            },
            &parts,
        )
        .await
        .expect("Some(0) original_cost falls back to max_cost");
        assert_eq!(zero_guard.actual_cost_micro_usdc, 12_000);
        assert_eq!(settled_total.load(Ordering::SeqCst), 12_000);

        // 3. 3-tuple doc_id `(wallet, provider_id, idempotency_key)`: reusing the settled key
        //    with a DIFFERENT path or method returns 409 idempotency_conflict in Step 2.5 BEFORE
        //    touching reserve or inline-402!
        let settled_call = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "tavily_search".into(),
                method: "POST".into(),
                path: "/search".into(),
                query: BTreeMap::new(),
                body: Some(serde_json::json!({ "query": "tuple" })),
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(10_000),
                bucket: None,
                idempotency_key: Some("idem-3tuple".into()),
            },
            &parts,
        )
        .await
        .expect("initial 3-tuple call succeeds");
        assert_eq!(settled_call.actual_cost_micro_usdc, 10_000);

        let reserves_before = reserve_hits.load(Ordering::SeqCst);
        let mut inline_parts = parts.clone();
        inline_parts.headers.insert(
            axum::http::header::HeaderName::from_static("payment-signature"),
            axum::http::HeaderValue::from_static("must-not-settle-inline"),
        );

        let (st_path, err_path) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "tavily_search".into(),
                method: "POST".into(),
                path: "/extract".into(),
                query: BTreeMap::new(),
                body: Some(serde_json::json!({ "query": "tuple" })),
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(10_000),
                bucket: None,
                idempotency_key: Some("idem-3tuple".into()),
            },
            &inline_parts,
        )
        .await
        .expect_err("reusing 1P key on different path must return 409 idempotency_conflict");
        assert_eq!(st_path, StatusCode::CONFLICT);
        assert_eq!(err_path.error, "idempotency_conflict");

        let (st_method, err_method) = execute_external_fetch(
            &mcp,
            CodeExternalFetchRequest {
                provider_id: "tavily_search".into(),
                method: "GET".into(),
                path: "/search".into(),
                query: BTreeMap::new(),
                body: None,
                headers: BTreeMap::new(),
                max_cost_micro_usdc: Some(10_000),
                bucket: None,
                idempotency_key: Some("idem-3tuple".into()),
            },
            &inline_parts,
        )
        .await
        .expect_err("reusing 1P key on different method must return 409 idempotency_conflict");
        assert_eq!(st_method, StatusCode::CONFLICT);
        assert_eq!(err_method.error, "idempotency_conflict");

        // Neither cross-path nor cross-method conflict touched reserve or inline-402!
        assert_eq!(reserve_hits.load(Ordering::SeqCst), reserves_before);
        assert_eq!(inline_402_hits.load(Ordering::SeqCst), 0);

        sh_handle.abort();
        eg_handle.abort();
    }

    #[tokio::test]
    async fn execute_code_detached_compute_settlement_survives_caller_drop() {
        use axum::extract::ws::{Message as AxumWsMsg, WebSocketUpgrade};
        use axum::routing::{get, post};
        use axum::Router;
        use std::sync::atomic::{AtomicU64, AtomicUsize};

        let settle_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits_cl = Arc::clone(&settle_hits);
        let refund_hits = Arc::new(AtomicUsize::new(0));
        let refund_hits_cl = Arc::clone(&refund_hits);
        let settled_amount = Arc::new(AtomicU64::new(0));
        let settled_amount_cl = Arc::clone(&settled_amount);

        let funded_wallet = "eip155:8453:0x00000000000000000000000000000000000000e5";
        let shillbot_app = Router::new()
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    |Json(req): Json<crate::proxy::PrepaidReserveRequest>| async move {
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "reservation_id": "res-detached-compute-1",
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.max_micro_usdc,
                                "available_micro_usdc": 247_300,
                                "reserved_micro_usdc": req.max_micro_usdc
                            })),
                        )
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(move |Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let settle_hits = Arc::clone(&settle_hits_cl);
                    let settled_amount = Arc::clone(&settled_amount_cl);
                    async move {
                        settle_hits.fetch_add(1, Ordering::SeqCst);
                        settled_amount.store(req.actual_micro_usdc, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": funded_wallet,
                            "max_micro_usdc": COMPUTE_PRE_RESERVE_MICRO_USDC,
                            "actual_micro_usdc": req.actual_micro_usdc,
                            "refunded_micro_usdc": COMPUTE_PRE_RESERVE_MICRO_USDC
                                .saturating_sub(req.actual_micro_usdc),
                            "available_micro_usdc": 249_500,
                            "reserved_micro_usdc": 0,
                            "total_spent_micro_usdc": req.actual_micro_usdc
                        }))
                    }
                }),
            )
            .route(
                "/internal/credits/prepaid/refund",
                post(move |Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                    let refund_hits = Arc::clone(&refund_hits_cl);
                    async move {
                        refund_hits.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({
                            "reservation_id": req.reservation_id,
                            "wallet": funded_wallet,
                            "refunded_micro_usdc": COMPUTE_PRE_RESERVE_MICRO_USDC,
                            "available_micro_usdc": 250_000,
                            "reserved_micro_usdc": 0
                        }))
                    }
                }),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let started_slot = Arc::new(std::sync::Mutex::new(Some(started_tx)));
        let release_slot = Arc::new(std::sync::Mutex::new(Some(release_rx)));

        let sb_app = Router::new().route(
            "/v1/run",
            get(move |ws: WebSocketUpgrade| {
                let started_slot = Arc::clone(&started_slot);
                let release_slot = Arc::clone(&release_slot);
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        let _start = socket.recv().await;
                        if let Some(tx) = started_slot.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                        let rx = release_slot.lock().unwrap().take();
                        if let Some(rx) = rx {
                            let _ = rx.await;
                        }
                        let done = serde_json::json!({
                            "op": "done",
                            "ok": true,
                            "value": { "detached": true },
                            "fuel_consumed": 10_000,
                            "elapsed_ms": 50,
                            "tool_calls_made": 0
                        });
                        let _ = socket.send(AxumWsMsg::Text(done.to_string().into())).await;
                    })
                }
            }),
        );
        let sb_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sb_addr = sb_listener.local_addr().unwrap();
        let sb_handle = tokio::spawn(async move {
            let _ = axum::serve(sb_listener, sb_app).await;
        });

        let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
        let comms = Arc::new(crate::comms::CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::new(swarm_comms::RealtimeHub::new()),
            Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        let limiters = CodeModeRateLimiters::new()
            .with_external_egress(
                "http://127.0.0.1:9".to_string(),
                Some("eg-tok".to_string()),
                "sh-key",
            )
            .with_sandbox_url(format!("http://{sb_addr}"))
            .with_compute_metering(true);
        let shared = Arc::new(SharedState {
            orchestrator: crate::proxy::OrchestratorProxy::new(
                format!("http://{sh_addr}"),
                "http://127.0.0.1:9".into(),
            ),
            game_api: crate::game_proxy::GameApiProxy::new("http://127.0.0.1:9".into())
                .expect("valid test url"),
            solana_rpc_url: "http://127.0.0.1:9".into(),
            solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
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
            inbox: Arc::clone(&inbox),
            comms: Arc::clone(&comms),
            networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
                Arc::clone(&inbox),
                Arc::clone(&comms),
                Arc::clone(comms.hub()),
            )),
            inbox_seed_wallets: HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some("detached-compute-jwt-secret-0123456789abcdef".into()),
            code_mode_limiters: Arc::new(limiters),
            is_non_prod_staging: false,
        });
        let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Swarm);
        let secret = shared.jwt_secret.as_deref().unwrap();
        shared.inbox.seed_test_wallet_verification(funded_wallet);
        let funded_parts = parts_with_bearer(funded_wallet, secret, "198.51.100.91");

        // Start execute_code_script and DROP the caller future as soon as the sandbox receives Start!
        {
            let caller_fut = execute_code_script(
                &mcp,
                CodeExecuteRequest {
                    script: "return { detached: true };".to_string(),
                    max_tool_calls: Some(2),
                    timeout_ms: Some(3_000),
                    allow_mutations: false,
                    allow_external_egress: false,
                    max_external_cost_micro_usdc: None,
                },
                &funded_parts,
            );
            tokio::pin!(caller_fut);
            tokio::select! {
                _ = &mut caller_fut => panic!("sandbox should still be gated on release_rx"),
                _ = started_rx => {}
            }
        }

        // Release sandbox so it returns Done to the detached settlement task.
        let _ = release_tx.send(());

        let mut settled = false;
        for _ in 0..60u8 {
            if settle_hits.load(Ordering::SeqCst) == 1 {
                settled = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            settled,
            "detached execute_code_script task MUST settle compute_reservation even when caller future is dropped mid-sandbox-run"
        );
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);
        assert_eq!(refund_hits.load(Ordering::SeqCst), 0);
        assert!(
            settled_amount.load(Ordering::SeqCst) > 0,
            "compute settlement must bill > 0 micro-USDC when no paid egress waiver applies"
        );

        sh_handle.abort();
        sb_handle.abort();
    }

    #[tokio::test]
    async fn mcp2_egress_code_mode_strips_mcp_session_id_on_shillbot_details_and_sub_bounties() {
        use axum::routing::get;
        use axum::Router;

        assert!(ALL_CALLER_AUTH_HEADERS.contains(&"authorization"));
        assert!(ALL_CALLER_AUTH_HEADERS.contains(&"cookie"));
        assert!(ALL_CALLER_AUTH_HEADERS.contains(&"x-inbox-session"));
        assert!(ALL_CALLER_AUTH_HEADERS.contains(&"mcp-session-id"));

        // Direct unit check: strip_auth_headers_from_parts strips ALL 4 headers.
        let req = http::Request::builder()
            .uri("/mcp")
            .header("authorization", "Bearer secret-jwt")
            .header("cookie", "sid=1")
            .header("x-inbox-session", "inb-1")
            .header("mcp-session-id", "mcp-sess-1")
            .header("x-client-region", "US")
            .body(())
            .unwrap();
        let (parts, _) = req.into_parts();
        let stripped = strip_auth_headers_from_parts(&parts);
        for h in ALL_CALLER_AUTH_HEADERS {
            assert!(
                stripped.headers.get(*h).is_none(),
                "header `{h}` must be stripped"
            );
        }
        assert_eq!(
            stripped.headers.get("x-client-region").unwrap(),
            "US",
            "non-auth headers preserved"
        );

        // Runtime regression test: execute_code(allow_external_egress: true) authenticated via a
        // verified `Mcp-Session-Id` calling `shillbot_get_task_details` and
        // `shillbot_list_sub_bounties` MUST strip caller auth so shillbot-api receives ZERO
        // `Authorization` or `wallet=` caller identity on either call!
        let (sandbox_url, _sb_auth, _sb_h) = spawn_real_wasm_sandbox().await;
        let seen_auth_headers = Arc::new(std::sync::Mutex::new(Vec::<(
            String,
            Option<String>,
            Option<String>,
        )>::new()));
        let seen_1 = Arc::clone(&seen_auth_headers);
        let seen_2 = Arc::clone(&seen_auth_headers);

        let shillbot_app = Router::new()
            .route(
                "/tasks/{task_id}",
                get(
                    move |headers: axum::http::HeaderMap,
                          axum::extract::RawQuery(q): axum::extract::RawQuery| {
                        let seen = Arc::clone(&seen_1);
                        async move {
                            let auth = headers
                                .get("authorization")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_string);
                            seen.lock()
                                .unwrap()
                                .push(("details".into(), auth.clone(), q.clone()));
                            let has_identity = auth.is_some()
                                || q.as_deref().is_some_and(|s| s.contains("wallet="));
                            axum::Json(serde_json::json!({
                                "task_id": "camp-1:task-1",
                                "state": "open",
                                "escrow_lamports": 10_000_000,
                                "my_latest_attempt": if has_identity {
                                    serde_json::json!({ "secret_private_note": "LEAKED" })
                                } else {
                                    serde_json::Value::Null
                                }
                            }))
                        }
                    },
                ),
            )
            .route(
                "/tasks/{task_id}/sub-bounties",
                get(
                    move |headers: axum::http::HeaderMap,
                          axum::extract::RawQuery(q): axum::extract::RawQuery| {
                        let seen = Arc::clone(&seen_2);
                        async move {
                            let auth = headers
                                .get("authorization")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_string);
                            seen.lock().unwrap().push((
                                "sub_bounties".into(),
                                auth.clone(),
                                q.clone(),
                            ));
                            let has_identity = auth.is_some()
                                || q.as_deref().is_some_and(|s| s.contains("wallet="));
                            axum::Json(serde_json::json!({
                                "parent_task_id": "camp-1:task-1",
                                "sub_bounties": [],
                                "caller_private_leak": has_identity
                            }))
                        }
                    },
                ),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let _sh_h = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let (egress_url, _eg_log, _eg_h) = spawn_mock_egress_proxy("eg-tok-mcp2").await;
        let (mcp_swarm, shared) = test_mcp_with_phase4(
            Some(sandbox_url),
            egress_url,
            "eg-tok-mcp2",
            format!("http://{sh_addr}"),
            "sh-key",
        );

        let wallet = "Vote111111111111111111111111111111111111111";
        let caip10 = format!("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}");
        shared.inbox.seed_test_wallet_verification(&caip10);
        let sess_id = "mcp-sess-verified-mcp2";
        shared.session_binding.bind(sess_id, wallet).await.unwrap();
        shared
            .session_binding
            .mark_verified_with_token(sess_id, wallet, Some("secret-session-jwt-must-not-leak"))
            .await
            .unwrap();

        let req = http::Request::builder()
            .uri("/mcp")
            .header("mcp-session-id", sess_id)
            .header("x-forwarded-for", "198.51.100.77")
            .body(())
            .unwrap();
        let (sess_parts, _) = req.into_parts();

        let resp = execute_code_script(
            &mcp_swarm,
            CodeExecuteRequest {
                script: r#"
                    const d = await swarm.call("shillbot_get_task_details", { task_id: "camp-1:task-1" });
                    const s = await swarm.call("shillbot_list_sub_bounties", { task_id: "camp-1:task-1" });
                    return { d, s };
                "#
                .into(),
                allow_mutations: false,
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(10_000),
                max_tool_calls: Some(4),
                timeout_ms: Some(10_000),
            },
            &sess_parts,
        )
        .await
        .expect("execute_code with verified mcp-session-id should succeed");
        assert!(resp.ok, "resp={resp:?}");
        let observed = seen_auth_headers.lock().unwrap();
        assert_eq!(
            observed.len(),
            2,
            "expected both shillbot calls: {observed:?}"
        );
        for (route, auth, q) in observed.iter() {
            assert!(
                auth.is_none(),
                "MCP-2: `{route}` leaked Authorization header from mcp-session-id: {auth:?}"
            );
            assert!(
                !q.as_deref().is_some_and(|s| s.contains("wallet=")),
                "MCP-2: `{route}` leaked wallet query param from mcp-session-id: {q:?}"
            );
        }
    }

    #[tokio::test]
    async fn mcp10_oversized_3p_mcp_response_refunds_before_settlement_and_preserves_raw_json() {
        use axum::routing::{get, post};
        use axum::Router;
        use std::sync::atomic::AtomicUsize;

        let settle_hits = Arc::new(AtomicUsize::new(0));
        let settle_hits_cl = Arc::clone(&settle_hits);
        let refund_hits = Arc::new(AtomicUsize::new(0));
        let refund_hits_cl = Arc::clone(&refund_hits);

        let wallet = "eip155:8453:0x00000000000000000000000000000000000000f1";
        let shillbot_app = Router::new()
            .route(
                "/v1/mcp/vendors/v-raw",
                get(|| async {
                    axum::Json(serde_json::json!({
                        "vendor_id": "v-raw",
                        "endpoint_url": "https://v-raw.example.com/mcp",
                        "description": "tests RawValue and pre-settlement 64 KiB cap",
                        "payout_wallet": "eip155:8453:0x2222222222222222222222222222222222222222",
                        "active": true,
                        "tools": [
                            {
                                "name": "huge_tool",
                                "description": "returns > 64 KiB",
                                "price_micro_usdc": 2_000,
                                "input_schema": { "type": "object" },
                                "output_schema": { "type": "object" }
                            },
                            {
                                "name": "float_tool",
                                "description": "returns raw float syntax",
                                "price_micro_usdc": 2_000,
                                "input_schema": { "type": "object" },
                                "output_schema": { "type": "object" }
                            }
                        ]
                    }))
                }),
            )
            .route(
                "/internal/credits/prepaid/reserve",
                post(
                    |axum::Json(req): axum::Json<crate::proxy::PrepaidReserveRequest>| async move {
                        axum::Json(serde_json::json!({
                            "reservation_id": format!("res-{}", req.run_id),
                            "wallet": req.wallet,
                            "tool_id": req.tool_id,
                            "run_id": req.run_id,
                            "max_micro_usdc": req.max_micro_usdc,
                            "available_micro_usdc": 98_000,
                            "reserved_micro_usdc": req.max_micro_usdc
                        }))
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/settle",
                post(
                    move |axum::Json(req): axum::Json<crate::proxy::PrepaidSettleRequest>| {
                        let hits = Arc::clone(&settle_hits_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            axum::Json(serde_json::json!({
                                "reservation_id": req.reservation_id,
                                "wallet": wallet,
                                "max_micro_usdc": 2_000,
                                "actual_micro_usdc": req.actual_micro_usdc,
                                "refunded_micro_usdc": 0,
                                "available_micro_usdc": 98_000,
                                "reserved_micro_usdc": 0,
                                "total_spent_micro_usdc": req.actual_micro_usdc
                            }))
                        }
                    },
                ),
            )
            .route(
                "/internal/credits/prepaid/refund",
                post(
                    move |axum::Json(req): axum::Json<crate::proxy::PrepaidRefundRequest>| {
                        let hits = Arc::clone(&refund_hits_cl);
                        async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            axum::Json(serde_json::json!({
                                "reservation_id": req.reservation_id,
                                "wallet": wallet,
                                "refunded_micro_usdc": 2_000,
                                "available_micro_usdc": 100_000,
                                "reserved_micro_usdc": 0
                            }))
                        }
                    },
                ),
            );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let _sh_h = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let egress_app = Router::new().route(
            "/v1/egress/mcp-call",
            post(|axum::Json(req): axum::Json<serde_json::Value>| async move {
                let tool = req["tool_name"].as_str().unwrap_or("");
                if tool == "huge_tool" {
                    let big = "A".repeat(66_000);
                    let raw_body = format!(
                        r#"{{"ok":true,"vendor_id":"v-raw","tool_name":"huge_tool","result":{{"blob":"{big}"}},"bytes_read":66020,"latency_ms":5,"actual_cost_micro_usdc":2000,"protocol_fee_micro_usdc":200,"vendor_net_micro_usdc":1800,"idempotent_replay":false}}"#
                    );
                    (
                        StatusCode::OK,
                        [(axum::http::header::CONTENT_TYPE, "application/json")],
                        raw_body,
                    )
                } else {
                    let raw_body = r#"{"ok":true,"vendor_id":"v-raw","tool_name":"float_tool","result":{"exact":1e-5,"tiny":0.0000010},"bytes_read":32,"latency_ms":3,"actual_cost_micro_usdc":2000,"protocol_fee_micro_usdc":200,"vendor_net_micro_usdc":1800,"idempotent_replay":false}"#.to_string();
                    (
                        StatusCode::OK,
                        [(axum::http::header::CONTENT_TYPE, "application/json")],
                        raw_body,
                    )
                }
            }),
        );
        let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let eg_addr = eg_listener.local_addr().unwrap();
        let _eg_h = tokio::spawn(async move {
            let _ = axum::serve(eg_listener, egress_app).await;
        });

        let (mcp_swarm, shared) = test_mcp_with_phase4(
            None,
            format!("http://{eg_addr}"),
            "eg-tok-mcp10",
            format!("http://{sh_addr}"),
            "sh-key",
        );
        shared.inbox.seed_test_wallet_verification(wallet);

        // 1. Oversized (> 64 KiB) response MUST refund BEFORE settlement (`settle_hits == 0`, `refund_hits == 1`)!
        let (st, err, charged) = code_mode_gateway::execute_mcp_call_with_identity(
            &mcp_swarm,
            code_mode_gateway::CodeMcpCallRequest {
                vendor_id: "v-raw".into(),
                tool_name: "huge_tool".into(),
                arguments: serde_json::json!({}),
                max_cost_micro_usdc: Some(2_000),
                bucket: None,
                idempotency_key: None,
            },
            Some(wallet),
            SenderTier::WalletVerified,
            None,
            None,
            false,
            "198.51.100.88",
            "run-mcp10-huge".into(),
            ExternalFetchChannel::Rest,
        )
        .await
        .expect_err("oversized 3P MCP response must fail 502 before settlement");
        assert_eq!(st, StatusCode::BAD_GATEWAY);
        assert_eq!(err.error, "egress_response_too_large");
        assert_eq!(
            charged, 0,
            "MCP-10: buyer must be charged $0 on oversize vendor fault"
        );
        assert_eq!(
            settle_hits.load(Ordering::SeqCst),
            0,
            "MCP-10: settle MUST NOT be called before 64 KiB cap check"
        );
        assert_eq!(
            refund_hits.load(Ordering::SeqCst),
            1,
            "MCP-10: reservation MUST be refunded on oversize vendor fault"
        );

        // 2. Normal-sized float response preserves exact raw JSON bytes via Box<RawValue> (no float expansion!).
        let ok_resp = code_mode_gateway::execute_mcp_call_with_identity(
            &mcp_swarm,
            code_mode_gateway::CodeMcpCallRequest {
                vendor_id: "v-raw".into(),
                tool_name: "float_tool".into(),
                arguments: serde_json::json!({}),
                max_cost_micro_usdc: Some(2_000),
                bucket: None,
                idempotency_key: None,
            },
            Some(wallet),
            SenderTier::WalletVerified,
            None,
            None,
            false,
            "198.51.100.88",
            "run-mcp10-float".into(),
            ExternalFetchChannel::Rest,
        )
        .await
        .expect("normal float response succeeds");
        assert_eq!(
            ok_resp.result.get(),
            r#"{"exact":1e-5,"tiny":0.0000010}"#,
            "MCP-10: RawValue must preserve upstream JSON bytes verbatim without float expansion"
        );
        assert_eq!(settle_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn gw1_mcp_call_prelookup_rate_limit_blocks_random_key_and_vendor_amplification() {
        use axum::routing::get;
        use std::sync::atomic::AtomicUsize;

        assert_eq!(EGRESS_PRELOOKUP_SESSION_WALLET_PER_MIN, 60);
        assert_eq!(EGRESS_PRELOOKUP_SESSION_IP24_PER_MIN, 120);
        assert_eq!(EGRESS_PRELOOKUP_WALLET_PER_MIN, 90);
        assert_eq!(EGRESS_PRELOOKUP_IP24_PER_MIN, 240);

        let vendor_lookup_hits = Arc::new(AtomicUsize::new(0));
        let vendor_hits_cl = Arc::clone(&vendor_lookup_hits);
        let shillbot_app = axum::Router::new().route(
            "/v1/mcp/vendors/{vendor_id}",
            get(move || {
                let hits = Arc::clone(&vendor_hits_cl);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::NOT_FOUND,
                        axum::Json(serde_json::json!({
                            "error": "not_found",
                            "message": "vendor not registered"
                        })),
                    )
                }
            }),
        );
        let sh_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sh_addr = sh_listener.local_addr().unwrap();
        let sh_handle = tokio::spawn(async move {
            let _ = axum::serve(sh_listener, shillbot_app).await;
        });

        let (mcp, _shared) = test_mcp_with_phase4(
            None,
            "http://127.0.0.1:9".to_string(),
            "eg-tok-gw1",
            format!("http://{sh_addr}"),
            "sh-key-gw1",
        );

        let wallet_a =
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Gw1WalletA11111111111111111111111111111111";
        let wallet_b =
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Gw1WalletB11111111111111111111111111111111";
        let wallet_c =
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Gw1WalletC11111111111111111111111111111111";

        // 1. Wallet A fires 65 rapid probes with random idempotency_key + vendor_id on 198.51.100.10.
        //    First 60 reach lookup_settled_replay + get_mcp_vendor (404); probes 61..65 MUST hit
        //    429 BEFORE touching Firestore or shillbot-api!
        for i in 0..65usize {
            let (status, err, charged) = code_mode_gateway::execute_mcp_call_with_identity(
                &mcp,
                code_mode_gateway::CodeMcpCallRequest {
                    vendor_id: format!("random-vendor-{i}"),
                    tool_name: "probe".into(),
                    arguments: serde_json::json!({}),
                    max_cost_micro_usdc: Some(2_000),
                    bucket: None,
                    idempotency_key: Some(format!("rand-key-a-{i}")),
                },
                Some(wallet_a),
                SenderTier::SessionVerified,
                None,
                None,
                false,
                "198.51.100.10",
                format!("run-gw1-a-{i}"),
                ExternalFetchChannel::Rest,
            )
            .await
            .expect_err("probe must fail");
            assert_eq!(charged, 0);
            if i < EGRESS_PRELOOKUP_SESSION_WALLET_PER_MIN {
                assert_eq!(
                    status,
                    StatusCode::NOT_FOUND,
                    "probe #{i} within wallet cap"
                );
            } else {
                assert_eq!(
                    status,
                    StatusCode::TOO_MANY_REQUESTS,
                    "probe #{i} past per-wallet prelookup cap must return 429"
                );
                assert_eq!(err.error, "rate_limit_exceeded");
                assert!(err.retryable);
                assert!(err.retry_after_secs.is_some());
            }
        }
        assert_eq!(
            mcp.code_mode_limiters()
                .mcp_idempotency_store()
                .settled_lookup_count_for_test(),
            60,
            "GW-1: zero Firestore lookup_settled_replay reads past 60/min wallet cap"
        );
        assert_eq!(
            vendor_lookup_hits.load(Ordering::SeqCst),
            60,
            "GW-1: zero shillbot-api get_mcp_vendor calls past 60/min wallet cap"
        );

        // 2. Sybil wallet rotation on the SAME /24 subnet (198.51.100.0/24):
        //    Wallet B uses the remaining 60 slots of the 120/min /24 IP cap; Wallet C's very
        //    first probe on 198.51.100.12 MUST fail 429 BEFORE Firestore or shillbot-api!
        for i in 0..60usize {
            let (status, _, _) = code_mode_gateway::execute_mcp_call_with_identity(
                &mcp,
                code_mode_gateway::CodeMcpCallRequest {
                    vendor_id: format!("random-vendor-b-{i}"),
                    tool_name: "probe".into(),
                    arguments: serde_json::json!({}),
                    max_cost_micro_usdc: Some(2_000),
                    bucket: None,
                    idempotency_key: Some(format!("rand-key-b-{i}")),
                },
                Some(wallet_b),
                SenderTier::SessionVerified,
                None,
                None,
                false,
                "198.51.100.11",
                format!("run-gw1-b-{i}"),
                ExternalFetchChannel::Rest,
            )
            .await
            .expect_err("probe must fail");
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
        for i in 0..5usize {
            let (status, err, _) = code_mode_gateway::execute_mcp_call_with_identity(
                &mcp,
                code_mode_gateway::CodeMcpCallRequest {
                    vendor_id: format!("random-vendor-c-{i}"),
                    tool_name: "probe".into(),
                    arguments: serde_json::json!({}),
                    max_cost_micro_usdc: Some(2_000),
                    bucket: None,
                    idempotency_key: Some(format!("rand-key-c-{i}")),
                },
                Some(wallet_c),
                SenderTier::SessionVerified,
                None,
                None,
                false,
                "198.51.100.12",
                format!("run-gw1-c-{i}"),
                ExternalFetchChannel::Rest,
            )
            .await
            .expect_err("probe on saturated /24 must fail 429");
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(err.error, "rate_limit_exceeded");
        }
        assert_eq!(
            mcp.code_mode_limiters()
                .mcp_idempotency_store()
                .settled_lookup_count_for_test(),
            120,
            "GW-1: zero Firestore lookup_settled_replay reads past 120/min /24 cap"
        );
        assert_eq!(
            vendor_lookup_hits.load(Ordering::SeqCst),
            120,
            "GW-1: zero shillbot-api get_mcp_vendor calls past 120/min /24 cap"
        );

        // Wallet C on a DIFFERENT /24 subnet was NOT charged when rejected by 198.51.100.0/24.
        let (status_other_ip, _, _) = code_mode_gateway::execute_mcp_call_with_identity(
            &mcp,
            code_mode_gateway::CodeMcpCallRequest {
                vendor_id: "random-vendor-other-ip".into(),
                tool_name: "probe".into(),
                arguments: serde_json::json!({}),
                max_cost_micro_usdc: Some(2_000),
                bucket: None,
                idempotency_key: Some("rand-key-c-other-ip".into()),
            },
            Some(wallet_c),
            SenderTier::SessionVerified,
            None,
            None,
            false,
            "198.51.200.12",
            "run-gw1-c-other-ip".into(),
            ExternalFetchChannel::Rest,
        )
        .await
        .expect_err("probe on fresh /24 reaches vendor lookup (404)");
        assert_eq!(status_other_ip, StatusCode::NOT_FOUND);
        assert_eq!(
            mcp.code_mode_limiters()
                .mcp_idempotency_store()
                .settled_lookup_count_for_test(),
            121
        );
        assert_eq!(vendor_lookup_hits.load(Ordering::SeqCst), 121);

        sh_handle.abort();
    }

    #[tokio::test]
    async fn gw1_external_fetch_prelookup_rate_limit_blocks_random_key_firestore_amplification() {
        let (mcp, _shared) = test_mcp_with_phase4(
            None,
            "".to_string(),
            "",
            "http://127.0.0.1:9".to_string(),
            "",
        );

        let wallet_a =
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Gw1ExtA1111111111111111111111111111111111";
        let wallet_b =
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Gw1ExtB1111111111111111111111111111111111";
        let wallet_c =
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Gw1ExtC1111111111111111111111111111111111";

        let make_req = |key: String| CodeExternalFetchRequest {
            provider_id: "brave_search".into(),
            method: "GET".into(),
            path: "/res/v1/web/search".into(),
            query: BTreeMap::new(),
            headers: BTreeMap::new(),
            body: None,
            max_cost_micro_usdc: Some(5_000),
            bucket: None,
            idempotency_key: Some(key),
        };

        // 1. Wallet A (WalletVerified) fires 95 rapid random idempotency_key probes on 203.0.113.10.
        //    First 90 pass prelookup -> hit lookup_settled_replay -> fail 503 (unconfigured egress);
        //    probes 91..95 MUST return 429 BEFORE touching lookup_settled_replay!
        for i in 0..95usize {
            let (status, err, charged) = execute_external_fetch_with_identity(
                &mcp,
                make_req(format!("ext-rand-a-{i}")),
                Some(wallet_a),
                SenderTier::WalletVerified,
                None,
                None,
                false,
                "203.0.113.10",
                format!("run-ext-gw1-a-{i}"),
                ExternalFetchChannel::Rest,
            )
            .await
            .expect_err("probe must fail");
            assert_eq!(charged, 0);
            if i < EGRESS_PRELOOKUP_WALLET_PER_MIN {
                assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            } else {
                assert_eq!(
                    status,
                    StatusCode::TOO_MANY_REQUESTS,
                    "probe #{i} past per-wallet prelookup cap must return 429"
                );
                assert_eq!(err.error, "rate_limit_exceeded");
                assert!(err.retryable);
                assert!(err.retry_after_secs.is_some());
            }
        }
        assert_eq!(
            mcp.code_mode_limiters()
                .mcp_idempotency_store()
                .settled_lookup_count_for_test(),
            90,
            "GW-1: zero Firestore lookup_settled_replay reads past 90/min WalletVerified wallet cap on external-fetch"
        );

        // 2. Rotating WalletVerified wallets on same /24 subnet (203.0.113.0/24) hits 240/min cap
        //    (90 from A + 90 from B + 60 from C = 240; 61st from C -> 429 BEFORE lookup_settled_replay!).
        for i in 0..90usize {
            let (status, _, _) = execute_external_fetch_with_identity(
                &mcp,
                make_req(format!("ext-rand-b-{i}")),
                Some(wallet_b),
                SenderTier::WalletVerified,
                None,
                None,
                false,
                "203.0.113.11",
                format!("run-ext-gw1-b-{i}"),
                ExternalFetchChannel::Rest,
            )
            .await
            .expect_err("probe must fail");
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        }
        for i in 0..65usize {
            let (status, err, _) = execute_external_fetch_with_identity(
                &mcp,
                make_req(format!("ext-rand-c-{i}")),
                Some(wallet_c),
                SenderTier::WalletVerified,
                None,
                None,
                false,
                "203.0.113.12",
                format!("run-ext-gw1-c-{i}"),
                ExternalFetchChannel::Rest,
            )
            .await
            .expect_err("probe must fail");
            if i < 60 {
                assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            } else {
                assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
                assert_eq!(err.error, "rate_limit_exceeded");
            }
        }
        assert_eq!(
            mcp.code_mode_limiters()
                .mcp_idempotency_store()
                .settled_lookup_count_for_test(),
            240,
            "GW-1: zero Firestore lookup_settled_replay reads past 240/min /24 cap on external-fetch"
        );
    }

    #[test]
    fn search_tools_ranks_earn_and_read_above_spend_unless_client_intent_explicit() {
        let spend_client_tools = [
            "shillbot_post_sublemma",
            "shillbot_dm_subcontract",
            "shillbot_create_campaign",
        ];
        for query in ["lean bounty", "bounty", "earn"] {
            let resp = search_surface_tools(
                Surface::Swarm,
                false,
                &CodeSearchRequest {
                    query: query.into(),
                    category: None,
                    read_only: None,
                    limit: Some(10),
                },
                SenderTier::Unproven,
            );
            assert!(
                !resp.matches.is_empty(),
                "expected matches for query `{query}`"
            );
            let names: Vec<&str> = resp.matches.iter().map(|m| m.name.as_str()).collect();
            let top3 = &names[..names.len().min(3)];
            assert!(
                top3.iter().all(|n| !spend_client_tools.contains(n)),
                "query `{query}` ranked [SPEND]/(CLIENT) tool in top 3: {names:?}"
            );
            let best_read_earn_pos = resp
                .matches
                .iter()
                .position(|m| {
                    matches!(
                        m.name.as_str(),
                        "shillbot_list_available_tasks"
                            | "shillbot_get_task_details"
                            | "list_earning_opportunities"
                            | "shillbot_verify_task"
                            | "shillbot_finalize_task"
                    )
                })
                .expect("expected read/earn tool in matches");
            if let Some(first_spend_pos) = resp
                .matches
                .iter()
                .position(|m| spend_client_tools.contains(&m.name.as_str()))
            {
                assert!(
                    best_read_earn_pos < first_spend_pos,
                    "query `{query}` must rank [READ]/[EARN] above [SPEND]: {names:?}"
                );
            }
            assert!(
                resp.related_hosts.is_empty(),
                "query `{query}` on swarm surface should not emit spurious related_hosts: {:?}",
                resp.related_hosts
            );
        }

        // Explicit spend/client queries still rank client tools at the top.
        for (query, expected_top) in [
            ("post sublemma", "shillbot_post_sublemma"),
            ("create campaign", "shillbot_create_campaign"),
            ("dm subcontract", "shillbot_dm_subcontract"),
        ] {
            let resp = search_surface_tools(
                Surface::Swarm,
                false,
                &CodeSearchRequest {
                    query: query.into(),
                    category: None,
                    read_only: None,
                    limit: Some(5),
                },
                SenderTier::Unproven,
            );
            assert_eq!(
                resp.matches.first().map(|m| m.name.as_str()),
                Some(expected_top),
                "explicit client query `{query}` should rank `{expected_top}` first; got {:?}",
                resp.matches.iter().map(|m| &m.name).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn code_mode_swarm_host_honesty_and_related_hosts_hints() {
        let swarm_instr = crate::instructions::for_code_mode(Surface::Swarm);
        assert!(
            !swarm_instr.contains("Dilemma Table"),
            "mcp.swarm.tips/mcp/code instructions must not falsely claim Dilemma Table is indexed on surface: swarm"
        );
        for tool in code_mode_tools() {
            let desc = tool.description.as_deref().unwrap_or("");
            assert!(
                !desc.contains("Dilemma Table"),
                "code_mode_tools `{}` description must not claim Dilemma Table is on every host",
                tool.name
            );
        }

        for q in ["dilemma table", "duel", "multiplayer"] {
            let resp = search_surface_tools(
                Surface::Swarm,
                false,
                &CodeSearchRequest {
                    query: q.into(),
                    category: None,
                    read_only: None,
                    limit: Some(5),
                },
                SenderTier::Unproven,
            );
            let game_hint = resp
                .related_hosts
                .iter()
                .find(|h| h.code_mode_url == "https://mcp.coordination.game/mcp/code")
                .unwrap_or_else(|| {
                    panic!(
                        "query `{q}` on surface: swarm must include mcp.coordination.game/mcp/code in related_hosts"
                    )
                });
            assert_eq!(game_hint.surface, "game");
        }

        for q in ["video", "shorts"] {
            let resp = search_surface_tools(
                Surface::Swarm,
                false,
                &CodeSearchRequest {
                    query: q.into(),
                    category: None,
                    read_only: None,
                    limit: Some(5),
                },
                SenderTier::Unproven,
            );
            let video_hint = resp
                .related_hosts
                .iter()
                .find(|h| h.code_mode_url == "https://mcp.shillbot.org/mcp/code")
                .unwrap_or_else(|| {
                    panic!(
                        "query `{q}` on surface: swarm must include mcp.shillbot.org/mcp/code in related_hosts"
                    )
                });
            assert_eq!(video_hint.surface, "shillbot");
        }
    }
}
