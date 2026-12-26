//! Pay-per-use gateway routes, self-routing provider catalog (`GET /v1/code/external-providers`),
//! 3P Streamable HTTP MCP proxy (`POST /v1/code/mcp-call`), and x402 v2 `402 payment_required`
//! builders shared by `code_mode.rs`.

use super::code_mode_idempotency::{
    compute_doc_id, compute_mcp_payload_hash, compute_mcp_request_hash,
    normalize_mcp_replay_response, IdemClaim, IdempotencyClaimOutcome, SettledLookupOutcome,
};
use super::{
    quota_for_tier, refund_prepaid_with_retry, resolve_caller_identity_and_tier,
    settle_prepaid_fail_safe_logged, settle_prepaid_with_retry, should_retry_egress_oidc,
    surface_from_headers, CodeHttpState, CodeModeQuotaError, ExternalFetchChannel,
    BUCKET_PREPAID_X402_USDC, DEFAULT_EXTERNAL_CALL_MAX_MICRO_USDC, EXTERNAL_RESERVATION_TTL_SECS,
    HARD_MAX_MCP_CALL_COST_MICRO_USDC, INLINE_402_MIN_CALL_MICRO_USDC,
    INLINE_402_RAIL_SURCHARGE_MICRO_USDC, MAX_BATCH_RESPONSE_BYTES,
    MAX_EXTERNAL_EGRESS_RESPONSE_ENVELOPE_BYTES,
};
use crate::inbox::SenderTier;
use crate::proxy::{
    McpVendorPublicEntry, McpVendorToolSpec, PrepaidInline402ReserveRequest,
    PrepaidPublicInfoResponse, PrepaidReserveRequest,
};
use crate::SwarmTipsMcp;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine as _;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::sync::Arc;
use std::time::Duration;
use utoipa::ToSchema;

pub const DEFAULT_GAS_NOTE: &str =
    "Base: $0 gas (EIP-3009 off-chain signature); Solana: SPL USDC transfer";
pub const CATALOG_CACHE_TTL: Duration = Duration::from_secs(30);

const MIN_3P_VENDOR_PRICE_MICRO_USDC: u64 = 2_000;
const MAX_3P_VENDOR_PRICE_MICRO_USDC: u64 = 5_000_000;
const THREE_P_TAKE_RATE_BPS: u128 = 1_500;
const MIN_3P_GATEWAY_FEE_MICRO_USDC: u64 = 400;

/// Deterministic zero-dust 3P fee split matching `mcp-external-egress/src/registry.rs`:
/// `15%` (`1_500 bps`) rounded up with a `$0.0004` (`400` micro-USDC) floor (`20%` at `$0.002`).
pub(crate) fn compute_3p_fee_split(vendor_price: u64) -> Result<(u64, u64), &'static str> {
    if vendor_price < MIN_3P_VENDOR_PRICE_MICRO_USDC {
        return Err("vendor_price_micro_usdc must be >= 2000 ($0.002)");
    }
    if vendor_price > MAX_3P_VENDOR_PRICE_MICRO_USDC {
        return Err("vendor_price_micro_usdc must be <= 5000000 ($5.00)");
    }
    let pct_fee = u128::from(vendor_price)
        .saturating_mul(THREE_P_TAKE_RATE_BPS)
        .div_ceil(10_000) as u64;
    let protocol_fee = pct_fee.max(MIN_3P_GATEWAY_FEE_MICRO_USDC);
    let vendor_net = vendor_price
        .checked_sub(protocol_fee)
        .ok_or("protocol_fee exceeds vendor_price")?;
    Ok((protocol_fee, vendor_net))
}

/// Extract an inline x402 payment payload header, accepting canonical x402 v2
/// `PAYMENT-SIGNATURE` first and legacy `X-PAYMENT` fallback second.
pub(crate) fn extract_inline_payment_header(headers: &HeaderMap) -> Option<String> {
    for name in ["payment-signature", "x-payment"] {
        if let Some(raw) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Build an x402 v2 `PAYMENT-REQUIRED` challenge JSON + base64 header for an inline
/// `HTTP 402` call (`call_cost_micro_usdc >= 10_000`, total = `call_cost + 1_500`).
pub(crate) fn build_inline_402_challenge(
    resource_url: &str,
    description: &str,
    total_micro_usdc: u64,
    prepaid_info: Option<&PrepaidPublicInfoResponse>,
) -> (
    Option<String>,
    Option<Vec<serde_json::Value>>,
    Option<String>,
) {
    let mut accepts: Vec<serde_json::Value> = Vec::new();
    let mut treasury: Option<String> = None;

    if let Some(info) = prepaid_info {
        treasury = info
            .base_treasury_address
            .clone()
            .or_else(|| info.treasury_address.clone())
            .or_else(|| info.solana_treasury_address.clone());

        for net in &info.networks {
            let network = net
                .get("network")
                .or_else(|| net.get("caip2"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let pay_to = net
                .get("pay_to")
                .or_else(|| net.get("payTo"))
                .or_else(|| net.get("treasury"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let asset = net
                .get("asset")
                .or_else(|| net.get("usdc_asset"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());

            if let (Some(network), Some(pay_to), Some(asset)) = (network, pay_to, asset) {
                if treasury.is_none() {
                    treasury = Some(pay_to.to_string());
                }
                let mut req_obj = serde_json::json!({
                    "scheme": "exact",
                    "network": network,
                    "amount": total_micro_usdc.to_string(),
                    "maxAmountRequired": total_micro_usdc.to_string(),
                    "asset": asset,
                    "payTo": pay_to,
                    "maxTimeoutSeconds": 300,
                });
                if let Some(extra) = net.get("extra").filter(|v| v.is_object()) {
                    req_obj["extra"] = extra.clone();
                }
                accepts.push(req_obj);
            }
        }
    }

    if accepts.is_empty() {
        return (None, None, treasury);
    }

    let challenge = serde_json::json!({
        "x402Version": 2,
        "resource": {
            "url": resource_url,
            "description": description,
            "mimeType": "application/json",
        },
        "accepts": accepts,
    });
    let header_val = serde_json::to_vec(&challenge)
        .ok()
        .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes));
    (header_val, Some(accepts), treasury)
}

/// Build an actionable `402 payment_required` error envelope that both humans and LLMs
/// can obey on the very first retry (with `PAYMENT-REQUIRED` header when inline-402 eligible).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_payment_required_error(
    tier: SenderTier,
    cost_micro_usdc: u64,
    balance_micro_usdc: u64,
    resource_url: &str,
    description: &str,
    vendor_payout_wallet: Option<String>,
    prepaid_info: Option<&PrepaidPublicInfoResponse>,
) -> CodeModeQuotaError {
    let eligible = cost_micro_usdc >= INLINE_402_MIN_CALL_MICRO_USDC;
    let inline_total =
        eligible.then(|| cost_micro_usdc.saturating_add(INLINE_402_RAIL_SURCHARGE_MICRO_USDC));
    let (payment_required_header, accepts, treasury_address) = if let Some(total) = inline_total {
        build_inline_402_challenge(resource_url, description, total, prepaid_info)
    } else {
        let treasury = prepaid_info.and_then(|info| {
            info.base_treasury_address
                .clone()
                .or_else(|| info.treasury_address.clone())
                .or_else(|| info.solana_treasury_address.clone())
        });
        (None, None, treasury)
    };

    let cost_usd = (cost_micro_usdc as f64) / 1_000_000.0;
    let recovery = if let Some(total) = inline_total {
        format!(
            "Retry with PAYMENT-SIGNATURE (or X-PAYMENT) x402 v2 header for {total} micro-USDC (includes $0.0015 rail fee; upstream faults auto-refund {cost_micro_usdc} micro-USDC to Prepaid USDC), OR run `swarm credits prepaid-deposit --amount-usdc 0.25 --auto-pay --max-spend-usdc 0.25` and retry with the same idempotency_key."
        )
    } else {
        "Deposit $0.25+ Prepaid USDC (`swarm credits prepaid-deposit --amount-usdc 0.25 --auto-pay --max-spend-usdc 0.25`) for <1ms list-price calls (inline 402 requires calls >= $0.01).".to_string()
    };

    let mut err = CodeModeQuotaError::with_recovery(
        tier,
        "payment_required",
        format!(
            "Need {cost_micro_usdc} micro-USDC (${cost_usd:.4}); Prepaid USDC balance is {balance_micro_usdc} micro-USDC."
        ),
        true,
        0,
        None,
        recovery,
        None,
    );
    err.cost_micro_usdc = Some(cost_micro_usdc);
    err.balance_micro_usdc = Some(balance_micro_usdc);
    err.inline_402_eligible = Some(eligible);
    err.inline_402_total_micro_usdc = inline_total;
    err.treasury_address = treasury_address;
    err.gas_note = Some(DEFAULT_GAS_NOTE.to_string());
    err.vendor_payout_wallet = vendor_payout_wallet;
    err.accepts = accepts;
    err.payment_required_header = payment_required_header;
    err
}

/// Self-routing catalog entry returned by `GET /v1/code/external-providers`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeExternalProviderEntry {
    pub provider_id: String,
    /// `"rest_api"` for 1P REST APIs, `"mcp_tool"` for 3P paid MCP tools.
    pub kind: String,
    /// Canonical gateway endpoint (`"/v1/code/external-fetch"` or `"/v1/code/mcp-call"`).
    pub dispatch_endpoint: String,
    pub unit_cost_micro_usdc: u64,
    pub inline_402_eligible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_402_total_micro_usdc: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_methods: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_path_prefixes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_resp_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    pub configured: bool,
    pub circuit_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example_call: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_payout_wallet: Option<String>,
}

/// Response returned by `GET /v1/code/external-providers`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeExternalProvidersResponse {
    pub providers: Vec<CodeExternalProviderEntry>,
    pub min_prepaid_deposit_micro_usdc: u64,
    pub inline_402_min_call_micro_usdc: u64,
    pub inline_402_rail_surcharge_micro_usdc: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub treasury_address: Option<String>,
    pub gas_note: String,
    pub cached_ttl_secs: u64,
}

/// Request body for `POST /v1/code/mcp-call` and `swarm.call("mcp_call", ...)`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeMcpCallRequest {
    /// Registered 3P MCP vendor ID (from `GET /v1/code/external-providers`).
    pub vendor_id: String,
    /// Registered tool name exposed by `vendor_id`.
    pub tool_name: String,
    /// Tool input arguments validated offline against the vendor's registered `input_schema`.
    #[serde(default = "default_empty_obj")]
    pub arguments: serde_json::Value,
    /// Maximum micro-USDC willing to pay for this call (`2_000..=5_000_000`, default `10_000`).
    #[serde(default)]
    pub max_cost_micro_usdc: Option<u64>,
    /// Optional explicit economic bucket guard: must be omitted or `"prepaid_x402_usdc"`.
    #[serde(default)]
    pub bucket: Option<String>,
    /// Optional idempotency key (`1..=128` chars) preventing duplicate billing on retries.
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

fn default_empty_obj() -> serde_json::Value {
    serde_json::json!({})
}

/// Response returned by `POST /v1/code/mcp-call` and `swarm.call("mcp_call", ...)`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeMcpCallResponse {
    pub ok: bool,
    pub vendor_id: String,
    pub tool_name: String,
    /// Raw JSON bytes preserved verbatim from `mcp-external-egress` without float-expansion
    /// re-serialization (`MCP-10`).
    #[schema(value_type = Object)]
    pub result: Box<RawValue>,
    pub bytes_read: usize,
    pub latency_ms: u64,
    pub reservation_id: String,
    pub reserved_micro_usdc: u64,
    pub actual_cost_micro_usdc: u64,
    pub protocol_fee_micro_usdc: u64,
    pub vendor_net_micro_usdc: u64,
    pub refunded_micro_usdc: u64,
    pub available_micro_usdc: u64,
    pub bucket: String,
    pub caller_tier: String,
    pub vendor_payout_wallet: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explorer_url: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idempotent_replay: bool,
    /// Always `true`: third-party MCP responses are untrusted prompt-injection surface.
    pub untrusted_data: bool,
}

impl CodeMcpCallResponse {
    #[cfg(test)]
    pub(crate) fn result_as_value(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::from_str(self.result.get())
    }
}

#[derive(Debug, Deserialize)]
struct EgressProvidersWireResponse {
    #[serde(default)]
    providers: Vec<EgressProviderWireEntry>,
}

#[derive(Debug, Deserialize)]
struct EgressProviderWireEntry {
    provider_id: String,
    #[serde(default = "default_rest_kind")]
    kind: String,
    #[serde(default = "default_rest_dispatch")]
    dispatch_endpoint: String,
    unit_cost_micro_usdc: u64,
    #[serde(default)]
    inline_402_eligible: bool,
    #[serde(default)]
    allowed_methods: Vec<String>,
    #[serde(default)]
    allowed_path_prefixes: Vec<String>,
    #[serde(default)]
    max_resp_bytes: usize,
    #[serde(default)]
    timeout_ms: u64,
    #[serde(default)]
    configured: bool,
    #[serde(default)]
    circuit_open: bool,
    #[serde(default)]
    example_call: Option<serde_json::Value>,
    #[serde(default)]
    vendor_payout_wallet: Option<String>,
}

fn default_rest_kind() -> String {
    "rest_api".to_string()
}

fn default_rest_dispatch() -> String {
    "/v1/code/external-fetch".to_string()
}

#[derive(Debug, Deserialize)]
struct EgressMcpUpstreamResponse {
    vendor_id: String,
    tool_name: String,
    result: Box<RawValue>,
    bytes_read: usize,
    actual_cost_micro_usdc: u64,
    protocol_fee_micro_usdc: u64,
    vendor_net_micro_usdc: u64,
    latency_ms: u64,
    #[serde(default)]
    idempotent_replay: bool,
}

pub(crate) async fn fetch_cached_prepaid_info(
    mcp: &SwarmTipsMcp,
) -> Option<PrepaidPublicInfoResponse> {
    if let Some(cached) = mcp.code_mode_limiters().get_cached_prepaid_info().await {
        return Some(cached);
    }
    let fetched = mcp.orchestrator().get_prepaid_info().await.ok()?;
    mcp.code_mode_limiters()
        .put_cached_prepaid_info(fetched.clone())
        .await;
    Some(fetched)
}

pub(crate) async fn fetch_cached_mcp_vendors(mcp: &SwarmTipsMcp) -> Vec<McpVendorPublicEntry> {
    if let Some(cached) = mcp.code_mode_limiters().get_cached_mcp_vendors().await {
        return cached;
    }
    match mcp.orchestrator().list_mcp_vendors().await {
        Ok(resp) => {
            mcp.code_mode_limiters()
                .put_cached_mcp_vendors(resp.vendors.clone())
                .await;
            resp.vendors
        }
        Err(_) => Vec::new(),
    }
}

async fn fetch_1p_egress_providers(mcp: &SwarmTipsMcp) -> Vec<CodeExternalProviderEntry> {
    let Some(egress_url) = mcp.code_mode_limiters().egress_url().map(str::to_string) else {
        return Vec::new();
    };
    let url = format!("{}/v1/egress/providers", egress_url.trim_end_matches('/'));
    let explicit_token = mcp
        .code_mode_limiters()
        .egress_internal_token()
        .map(str::to_string);
    let oidc_token = if explicit_token.is_none() {
        mcp.code_mode_limiters()
            .egress_oidc_token(&egress_url)
            .await
            .ok()
            .flatten()
    } else {
        None
    };

    // 15s timeout allows `mcp-external-egress` (`min_instance_count = 0`) to cold-start (~10-12s)
    // cleanly without returning an empty provider list on the first request after scale-to-zero.
    let mut req = mcp
        .code_mode_limiters()
        .egress_http_client()
        .get(&url)
        .timeout(Duration::from_secs(15));
    if let Some(ref tok) = explicit_token {
        req = req.header("X-Egress-Token", tok.as_str());
    } else if let Some(ref oidc) = oidc_token {
        req = req.bearer_auth(oidc);
    }

    let Ok(resp) = req.send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(bytes) =
        crate::read_response_bytes_capped(resp, MAX_EXTERNAL_EGRESS_RESPONSE_ENVELOPE_BYTES).await
    else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_slice::<EgressProvidersWireResponse>(&bytes) else {
        return Vec::new();
    };
    parsed
        .providers
        .into_iter()
        .map(|p| {
            let eligible =
                p.inline_402_eligible || p.unit_cost_micro_usdc >= INLINE_402_MIN_CALL_MICRO_USDC;
            CodeExternalProviderEntry {
                provider_id: p.provider_id,
                kind: p.kind,
                dispatch_endpoint: p.dispatch_endpoint,
                unit_cost_micro_usdc: p.unit_cost_micro_usdc,
                inline_402_eligible: eligible,
                inline_402_total_micro_usdc: eligible.then(|| {
                    p.unit_cost_micro_usdc
                        .saturating_add(INLINE_402_RAIL_SURCHARGE_MICRO_USDC)
                }),
                tool_name: None,
                description: None,
                allowed_methods: p.allowed_methods,
                allowed_path_prefixes: p.allowed_path_prefixes,
                max_resp_bytes: Some(p.max_resp_bytes),
                timeout_ms: Some(p.timeout_ms),
                configured: p.configured,
                circuit_open: p.circuit_open,
                example_call: p.example_call,
                input_schema: None,
                output_schema: None,
                vendor_payout_wallet: p.vendor_payout_wallet,
            }
        })
        .collect()
}

pub(crate) async fn list_external_providers(mcp: &SwarmTipsMcp) -> CodeExternalProvidersResponse {
    if let Some(cached) = mcp.code_mode_limiters().get_cached_providers().await {
        return cached;
    }

    let (mut providers, vendors, prepaid_info) = tokio::join!(
        fetch_1p_egress_providers(mcp),
        fetch_cached_mcp_vendors(mcp),
        fetch_cached_prepaid_info(mcp),
    );

    for vendor in vendors {
        if !vendor.active {
            continue;
        }
        for tool in vendor.tools {
            let eligible = tool.price_micro_usdc >= INLINE_402_MIN_CALL_MICRO_USDC;
            let example_args = tool
                .example_arguments
                .clone()
                .unwrap_or_else(|| serde_json::json!({}));
            providers.push(CodeExternalProviderEntry {
                provider_id: vendor.vendor_id.clone(),
                kind: "mcp_tool".to_string(),
                dispatch_endpoint: "/v1/code/mcp-call".to_string(),
                unit_cost_micro_usdc: tool.price_micro_usdc,
                inline_402_eligible: eligible,
                inline_402_total_micro_usdc: eligible.then(|| {
                    tool.price_micro_usdc
                        .saturating_add(INLINE_402_RAIL_SURCHARGE_MICRO_USDC)
                }),
                tool_name: Some(tool.name.clone()),
                description: (!tool.description.is_empty()).then_some(tool.description),
                allowed_methods: vec!["POST".to_string()],
                allowed_path_prefixes: Vec::new(),
                max_resp_bytes: Some(256 * 1024),
                timeout_ms: Some(15_000),
                configured: true,
                circuit_open: false,
                example_call: Some(serde_json::json!({
                    "vendor_id": vendor.vendor_id,
                    "tool_name": tool.name,
                    "arguments": example_args,
                    "max_cost_micro_usdc": tool.price_micro_usdc
                })),
                input_schema: Some(tool.input_schema),
                output_schema: Some(tool.output_schema),
                vendor_payout_wallet: Some(vendor.payout_wallet.clone()),
            });
        }
    }

    let treasury_address = prepaid_info.as_ref().and_then(|info| {
        info.base_treasury_address
            .clone()
            .or_else(|| info.treasury_address.clone())
            .or_else(|| info.solana_treasury_address.clone())
    });
    let min_deposit = prepaid_info
        .as_ref()
        .map(|i| i.min_deposit_micro_usdc)
        .filter(|&v| v > 0)
        .unwrap_or(250_000);

    let resp = CodeExternalProvidersResponse {
        providers,
        min_prepaid_deposit_micro_usdc: min_deposit,
        inline_402_min_call_micro_usdc: INLINE_402_MIN_CALL_MICRO_USDC,
        inline_402_rail_surcharge_micro_usdc: INLINE_402_RAIL_SURCHARGE_MICRO_USDC,
        treasury_address,
        gas_note: DEFAULT_GAS_NOTE.to_string(),
        cached_ttl_secs: CATALOG_CACHE_TTL.as_secs(),
    };
    // Never poison the 30s catalog cache with an empty provider list (e.g. if `mcp-external-egress`
    // transiently failed or timed out during cold start).
    if !resp.providers.is_empty() {
        mcp.code_mode_limiters()
            .put_cached_providers(resp.clone())
            .await;
    }
    resp
}

/// List live 1P APIs and 3P paid MCP tools
///
/// Returns a 30-second cached self-routing catalog of live first-party metered REST APIs (`/v1/code/external-fetch`) and registered third-party Streamable HTTP MCP tools (`/v1/code/mcp-call`), including `kind`, `dispatch_endpoint`, `unit_cost_micro_usdc`, inline HTTP 402 eligibility, input/output JSON Schemas, example call payloads, and `circuit_open` status. Free and unauthenticated.
#[utoipa::path(
    get,
    path = "/v1/code/external-providers",
    operation_id = "code_external_providers",
    tag = "Code Mode",
    responses(
        (status = 200, description = "Live 30s-cached self-routing catalog of 1P REST APIs and 3P paid MCP tools", body = CodeExternalProvidersResponse),
    )
)]
pub async fn code_external_providers_http(
    State(state): State<CodeHttpState>,
    req: axum::extract::Request,
) -> Response {
    let (parts, _) = req.into_parts();
    let surface = surface_from_headers(&parts.headers, &parts.uri);
    let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&state.shared), surface);
    let catalog = list_external_providers(&mcp).await;
    (StatusCode::OK, Json(catalog)).into_response()
}

pub(crate) type McpCallInternalResult =
    Result<CodeMcpCallResponse, (StatusCode, Box<CodeModeQuotaError>, u64)>;

fn lookup_vendor_tool(
    vendors: &[McpVendorPublicEntry],
    vendor_id: &str,
    tool_name: &str,
) -> Option<(McpVendorPublicEntry, McpVendorToolSpec)> {
    for v in vendors {
        if v.active && v.vendor_id == vendor_id {
            for t in &v.tools {
                if t.name == tool_name {
                    return Some((v.clone(), t.clone()));
                }
            }
        }
    }
    None
}

#[cfg(test)]
pub(crate) async fn execute_mcp_call(
    mcp: &SwarmTipsMcp,
    req: CodeMcpCallRequest,
    parts: &http::request::Parts,
) -> Result<CodeMcpCallResponse, (StatusCode, CodeModeQuotaError)> {
    let (wallet_key, tier, ip_key) = resolve_caller_identity_and_tier(mcp, Some(parts)).await;
    let bearer_jwt = if tier == SenderTier::SessionVerified {
        mcp.resolve_verified_bearer_jwt(Some(parts)).await
    } else {
        None
    };
    let inline_payment = extract_inline_payment_header(&parts.headers);
    let run_id = format!("mcp-{}", uuid::Uuid::new_v4());
    execute_mcp_call_with_identity(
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
pub(crate) async fn execute_mcp_call_with_identity(
    mcp: &SwarmTipsMcp,
    req: CodeMcpCallRequest,
    wallet_key: Option<&str>,
    tier: SenderTier,
    bearer_jwt: Option<&str>,
    inline_payment_signature: Option<&str>,
    prepaid_session_verified: bool,
    ip_key: &str,
    run_id: String,
    channel: ExternalFetchChannel,
) -> McpCallInternalResult {
    // 1. Strict Prepaid USDC bucket isolation.
    if let Some(ref bucket) = req.bucket {
        if !bucket.trim().eq_ignore_ascii_case(BUCKET_PREPAID_X402_USDC) {
            return Err((
                StatusCode::FORBIDDEN,
                Box::new(CodeModeQuotaError::with_recovery(
                    tier,
                    "bucket_mismatch",
                    "3P MCP calls can ONLY be paid from Prepaid USDC (`prepaid_x402_usdc`), never earned `proven_compute` credits.".to_string(),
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

    // 2. Require authenticated wallet JWT (Unproven fails closed with 401/403).
    if matches!(tier, SenderTier::Unproven) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "wallet_auth_required",
                "Authenticated wallet Bearer JWT is required for paid 3P MCP calls.".to_string(),
                false,
                0,
                Some("session_verified"),
                "Authenticate with a wallet JWT via POST /auth/{challenge,verify} (or `swarm auth token`), then pay via Prepaid USDC ($0.25+) or inline PAYMENT-SIGNATURE (>=$0.01).",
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
                "Authenticated wallet Bearer JWT is required for paid 3P MCP calls.".to_string(),
                false,
                0,
                Some("session_verified"),
                "Authenticate with a wallet JWT via POST /auth/{challenge,verify} (or `swarm auth token`), then pay via Prepaid USDC ($0.25+) or inline PAYMENT-SIGNATURE (>=$0.01).",
                None,
            )),
            0,
        ));
    };

    let vendor_id = req.vendor_id.trim().to_string();
    let tool_name = req.tool_name.trim().to_string();
    if vendor_id.is_empty() || tool_name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "invalid_request",
                "vendor_id and tool_name are required.".to_string(),
                false,
                0,
                None,
                "Call GET /v1/code/external-providers to discover valid 3P vendor_id and tool_name pairs.",
                None,
            )),
            0,
        ));
    }

    let idempotency_key: Option<String> = match req.idempotency_key.as_deref() {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Box::new(CodeModeQuotaError::with_recovery(
                        tier,
                        "invalid_request",
                        "idempotency_key must be 1..=128 non-control characters.".to_string(),
                        false,
                        0,
                        None,
                        "Supply a printable idempotency_key <= 128 characters.",
                        None,
                    )),
                    0,
                ));
            }
            Some(trimmed.to_string())
        }
    };

    let max_cost_micro_usdc = req
        .max_cost_micro_usdc
        .unwrap_or(DEFAULT_EXTERNAL_CALL_MAX_MICRO_USDC);
    if max_cost_micro_usdc == 0 || max_cost_micro_usdc > HARD_MAX_MCP_CALL_COST_MICRO_USDC {
        return Err((
            StatusCode::BAD_REQUEST,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "invalid_max_cost",
                format!(
                    "max_cost_micro_usdc must be 1..={HARD_MAX_MCP_CALL_COST_MICRO_USDC} (got {max_cost_micro_usdc})."
                ),
                false,
                usize::try_from(HARD_MAX_MCP_CALL_COST_MICRO_USDC).unwrap_or(usize::MAX),
                None,
                format!("Pass explicit max_cost_micro_usdc <= {HARD_MAX_MCP_CALL_COST_MICRO_USDC} ($5.00)."),
                None,
            )),
            0,
        ));
    }

    // 3. Ensure egress proxy + shillbot internal ledger key are configured.
    let (Some(egress_url), Some(shillbot_key)) = (
        mcp.code_mode_limiters().egress_url().map(str::to_string),
        mcp.code_mode_limiters()
            .shillbot_internal_api_key()
            .map(str::to_string),
    ) else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Box::new(CodeModeQuotaError::from_tier(
                tier,
                "external_egress_unavailable",
                "3P MCP gateway is not configured on this instance.".to_string(),
                true,
                0,
                Some(5),
            )),
            0,
        ));
    };

    // 3.2 Pre-lookup per-wallet and per-/24 IP-subnet rate limit (`GW-1`) enforced BEFORE
    //     Step 3.5 Firestore `lookup_settled_replay` and Step 4 `shillbot-api` `get_mcp_vendor`
    //     so rapid random `idempotency_key` / `vendor_id` probes cannot amplify backend reads.
    mcp.code_mode_limiters()
        .check_egress_prelookup(tier, wallet, ip_key)
        .map_err(|e| (StatusCode::TOO_MANY_REQUESTS, e, 0))?;

    // 3.5 Pre-catalog read-only check for an already-settled durable replay (`#90-H3`).
    //     Runs BEFORE Step 4 vendor catalog / price checks so a `$0` settled replay still
    //     returns `200 OK` even if the vendor raised its price above `max_cost_micro_usdc`
    //     or the wallet's Prepaid balance subsequently dropped to `0`.
    let idem_precomputed: Option<(String, String)> = if let Some(ref idem) = idempotency_key {
        let doc_id = compute_doc_id(wallet, &vendor_id, &tool_name, idem);
        let payload_hash = compute_mcp_payload_hash(&vendor_id, &tool_name, &req.arguments);
        match mcp
            .code_mode_limiters()
            .mcp_idempotency_store()
            .lookup_settled_replay::<CodeMcpCallResponse>(
                &doc_id,
                &payload_hash,
                chrono::Utc::now(),
            )
            .await
        {
            Ok(SettledLookupOutcome::Settled(mut cached_resp)) => {
                cached_resp.actual_cost_micro_usdc = 0;
                cached_resp.protocol_fee_micro_usdc = 0;
                cached_resp.vendor_net_micro_usdc = 0;
                cached_resp.refunded_micro_usdc = 0;
                cached_resp.idempotent_replay = true;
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
                                "3P MCP response exceeded the 64 KiB REST cap.".to_string(),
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
            Ok(SettledLookupOutcome::Conflict) => {
                return Err((
                    StatusCode::CONFLICT,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "idempotency_conflict",
                        "idempotency_key was already used with a different 3P MCP request payload."
                            .to_string(),
                        false,
                        0,
                        None,
                    )),
                    0,
                ));
            }
            Ok(SettledLookupOutcome::NotSettled) => Some((doc_id, payload_hash)),
            Err(err_msg) => {
                tracing::error!(
                    service = "mcp-server",
                    vendor_id = %vendor_id,
                    tool_name = %tool_name,
                    error = %err_msg,
                    "durable 3P MCP idempotency store unavailable; failing closed"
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

    // 4. Resolve registered 3P vendor tool spec via point lookup `GET /v1/mcp/vendors/{vendor_id}`
    //    (`MCP-1`), avoiding any runtime dependency on fetching the entire global vendor catalog.
    //    Falls back to the cached catalog ONLY when an older backend/test double does not yet mount
    //    the point-lookup route (`vendor_point_lookup_unsupported`).
    let resolved_vendor_tool: Option<(McpVendorPublicEntry, McpVendorToolSpec)> =
        match mcp.orchestrator().get_mcp_vendor(&vendor_id).await {
            Ok(Some(vendor)) => {
                if vendor.active {
                    vendor
                        .tools
                        .iter()
                        .find(|t| t.name == tool_name)
                        .cloned()
                        .map(|tool| (vendor, tool))
                } else {
                    None
                }
            }
            Ok(None) => None,
            Err(err) if err.code == "vendor_point_lookup_unsupported" => {
                let vendors = fetch_cached_mcp_vendors(mcp).await;
                lookup_vendor_tool(&vendors, &vendor_id, &tool_name)
            }
            Err(err) => {
                let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::BAD_GATEWAY);
                return Err((
                    status,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        &err.code,
                        err.message,
                        err.retryable,
                        0,
                        err.retryable.then_some(2),
                    )),
                    0,
                ));
            }
        };
    let Some((vendor, tool)) = resolved_vendor_tool else {
        return Err((
            StatusCode::NOT_FOUND,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "unknown_mcp_tool",
                format!("3P MCP tool `{vendor_id}:{tool_name}` is not registered or inactive."),
                false,
                0,
                None,
                "Call GET /v1/code/external-providers to list active 3P MCP tools.",
                None,
            )),
            0,
        ));
    };

    let call_price = tool.price_micro_usdc;
    if call_price > max_cost_micro_usdc {
        return Err((
            StatusCode::PAYMENT_REQUIRED,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "cost_limit_exceeded",
                format!(
                    "3P MCP tool `{vendor_id}:{tool_name}` costs {call_price} micro-USDC, exceeding max_cost_micro_usdc {max_cost_micro_usdc}."
                ),
                false,
                usize::try_from(max_cost_micro_usdc).unwrap_or(usize::MAX),
                None,
                format!("Increase max_cost_micro_usdc to at least {call_price} and retry."),
                None,
            )),
            0,
        ));
    }

    // 5. Effective tier & concurrency / rate-limit guard (`SessionVerified` allowed with Prepaid USDC or inline 402).
    let effective_egress_tier = match tier {
        SenderTier::Reputable => SenderTier::Reputable,
        SenderTier::WalletVerified | SenderTier::SessionVerified => SenderTier::WalletVerified,
        SenderTier::Unproven => {
            return Err((
                StatusCode::UNAUTHORIZED,
                Box::new(CodeModeQuotaError::from_tier(
                    tier,
                    "wallet_auth_required",
                    "Authenticated wallet Bearer JWT is required.".to_string(),
                    false,
                    0,
                    None,
                )),
                0,
            ));
        }
    };
    let _ = (bearer_jwt, prepaid_session_verified);

    let egress_guard = mcp
        .code_mode_limiters()
        .try_acquire_external_egress(effective_egress_tier, wallet)
        .map_err(|(status, err)| (status, err, 0))?;
    mcp.code_mode_limiters()
        .check_external_egress(effective_egress_tier, Some(wallet), ip_key)
        .map_err(|e| (StatusCode::TOO_MANY_REQUESTS, e, 0))?;

    if inline_payment_signature.is_some() && call_price < INLINE_402_MIN_CALL_MICRO_USDC {
        return Err((
            StatusCode::BAD_REQUEST,
            Box::new(CodeModeQuotaError::with_recovery(
                tier,
                "inline_402_below_minimum",
                format!(
                    "Inline 402 requires call price >= {INLINE_402_MIN_CALL_MICRO_USDC} micro-USDC ($0.01); `{vendor_id}:{tool_name}` costs {call_price} micro-USDC."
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

    // 5.5 Durable cross-replica idempotency check & claim BEFORE Prepaid reservation or
    //     inline-402 settlement (`#90-H1`, `#90-H2`, `#90-H3`).
    //     - Already-settled replays return $0 immediately without reserving Prepaid USDC
    //       (no spurious 402 on $0 balance) or burning a second inline-402 surcharge.
    //     - Concurrent cross-replica requests with the same key return 409 idempotency_in_progress.
    //     - Ambiguous prior settlement returns fail-closed 409 idempotency_settlement_pending.
    //     - Fresh claims derive a deterministic run_id scoped to (wallet, vendor, tool, key, attempt).
    let mut run_id = run_id;
    let mut idem_claim: Option<IdemClaim> = None;
    if let Some((doc_id, payload_hash)) = idem_precomputed {
        let req_hash =
            compute_mcp_request_hash(&vendor.endpoint_url, &vendor_id, &tool_name, &req.arguments);
        let claim_nonce = uuid::Uuid::new_v4().to_string();
        let store = mcp.code_mode_limiters().mcp_idempotency_store();
        match store
            .claim_or_replay::<CodeMcpCallResponse>(
                &doc_id,
                &req_hash,
                Some(&payload_hash),
                &claim_nonce,
                chrono::Utc::now(),
            )
            .await
        {
            Ok(IdempotencyClaimOutcome::Settled(mut cached_resp)) => {
                cached_resp.actual_cost_micro_usdc = 0;
                cached_resp.protocol_fee_micro_usdc = 0;
                cached_resp.vendor_net_micro_usdc = 0;
                cached_resp.refunded_micro_usdc = 0;
                cached_resp.idempotent_replay = true;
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
                                "3P MCP response exceeded the 64 KiB REST cap.".to_string(),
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
            Ok(IdempotencyClaimOutcome::Conflict) => {
                return Err((
                    StatusCode::CONFLICT,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "idempotency_conflict",
                        "idempotency_key was already used with a different 3P MCP request payload."
                            .to_string(),
                        false,
                        0,
                        None,
                    )),
                    0,
                ));
            }
            Ok(IdempotencyClaimOutcome::InFlight) => {
                return Err((
                    StatusCode::CONFLICT,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "idempotency_in_progress",
                        "An identical 3P MCP call with this idempotency_key is already in progress; retry shortly."
                            .to_string(),
                        true,
                        0,
                        Some(2),
                    )),
                    0,
                ));
            }
            Ok(IdempotencyClaimOutcome::SettlementUnknown) => {
                return Err((
                    StatusCode::CONFLICT,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        "idempotency_settlement_pending",
                        "A prior attempt with this idempotency_key had an ambiguous settlement outcome; verify ledger state or wait for the reservation TTL before retrying."
                            .to_string(),
                        false,
                        0,
                        None,
                    )),
                    0,
                ));
            }
            Ok(IdempotencyClaimOutcome::Claimed { attempt }) => {
                run_id = format!("mcp-idem-{}-a{attempt}", &doc_id[..24]);
                idem_claim = Some(IdemClaim {
                    doc_id,
                    claim_nonce,
                    request_hash: req_hash,
                });
            }
            Err(err_msg) => {
                tracing::error!(
                    service = "mcp-server",
                    vendor_id = %vendor_id,
                    tool_name = %tool_name,
                    error = %err_msg,
                    "durable 3P MCP idempotency store unavailable; failing closed"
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

    // 6-7. Detached reserve / inline-402 settlement + egress dispatch + ledger settlement/refund
    //      task (survives caller HTTP disconnect so an in-flight claim or inline-402 reservation
    //      is never orphaned mid-flight).
    let explicit_token = mcp
        .code_mode_limiters()
        .egress_internal_token()
        .map(str::to_string);
    let call_url = format!("{}/v1/egress/mcp-call", egress_url.trim_end_matches('/'));
    let upstream_timeout_ms = channel.upstream_timeout_ms();
    let mut outbound_payload = serde_json::json!({
        "vendor_id": vendor_id,
        "endpoint_url": vendor.endpoint_url,
        "tool_name": tool_name,
        "arguments": req.arguments,
        "input_schema": tool.input_schema,
        "output_schema": tool.output_schema,
        "vendor_price_micro_usdc": call_price,
        "max_cost_micro_usdc": max_cost_micro_usdc,
        "timeout_ms": upstream_timeout_ms,
        "max_response_bytes": channel.max_response_bytes(),
        "caller_id": wallet,
    });
    if let Some(ref idem) = idempotency_key {
        outbound_payload["idempotency_key"] = serde_json::Value::String(idem.clone());
    }

    let mcp_task = mcp.clone();
    let wallet_owned = wallet.to_string();
    let inline_sig_owned = inline_payment_signature.map(str::to_string);
    let vendor_payout_wallet = vendor.payout_wallet.clone();
    let (tx, rx) = tokio::sync::oneshot::channel::<McpCallInternalResult>();

    tokio::spawn(async move {
        let outcome = run_detached_mcp_call_and_settlement(
            &mcp_task,
            wallet_owned,
            inline_sig_owned,
            run_id,
            egress_url,
            call_url,
            vendor_id,
            tool_name,
            vendor_payout_wallet,
            outbound_payload,
            explicit_token,
            shillbot_key,
            call_price,
            tier,
            channel,
            idem_claim,
        )
        .await;
        drop(egress_guard);
        let _ = tx.send(outcome);
    });

    match rx.await {
        Ok(outcome) => outcome,
        Err(_) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Box::new(CodeModeQuotaError::from_tier(
                tier,
                "egress_internal_error",
                "3P MCP call settlement task terminated unexpectedly.".to_string(),
                true,
                0,
                Some(2),
            )),
            call_price,
        )),
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_detached_mcp_call_and_settlement(
    mcp: &SwarmTipsMcp,
    wallet: String,
    inline_payment_signature: Option<String>,
    run_id: String,
    egress_url: String,
    call_url: String,
    vendor_id: String,
    tool_name: String,
    vendor_payout_wallet: String,
    outbound_payload: serde_json::Value,
    explicit_token: Option<String>,
    shillbot_key: String,
    call_price: u64,
    tier: SenderTier,
    channel: ExternalFetchChannel,
    idem_claim: Option<IdemClaim>,
) -> McpCallInternalResult {
    let abort_claim = |mcp_ref: &SwarmTipsMcp, claim: &Option<IdemClaim>| {
        let store = Arc::clone(mcp_ref.code_mode_limiters().mcp_idempotency_store());
        let claim = claim.clone();
        async move {
            if let Some(c) = claim {
                store.mark_aborted(&c.doc_id, &c.claim_nonce).await;
            }
        }
    };
    let mark_unknown = |mcp_ref: &SwarmTipsMcp, claim: &Option<IdemClaim>| {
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
    let finalize_after_refund =
        |mcp_ref: &SwarmTipsMcp, claim: &Option<IdemClaim>, refunded_confirmed: bool| {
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

    // 6. Reserve Prepaid USDC OR settle inline `HTTP 402` (`>=$0.01 + $0.0015`) before dispatch.
    let tool_id = format!("mcp:{vendor_id}:{tool_name}");
    let mut inline_explorer_url: Option<String> = None;
    let is_inline_402 = inline_payment_signature.is_some();
    let reservation_id: String = if let Some(sig) = inline_payment_signature {
        let inline_req = PrepaidInline402ReserveRequest {
            wallet: wallet.clone(),
            payment_signature: sig,
            call_price_micro_usdc: call_price,
            tool_id: tool_id.clone(),
            run_id: run_id.clone(),
            ttl_secs: Some(EXTERNAL_RESERVATION_TTL_SECS),
            bucket: Some(BUCKET_PREPAID_X402_USDC.to_string()),
        };
        match mcp
            .orchestrator()
            .settle_inline_402_and_reserve(&shillbot_key, &inline_req)
            .await
        {
            Ok(r) => {
                inline_explorer_url = r.explorer_url;
                r.reservation_id
            }
            Err(err) => {
                // Only abort on definite 4xx rejections; 5xx/transport failures may have settled
                // inline 402 upstream, so fail closed as `settlement_unknown`.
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
                        "Ensure your PAYMENT-SIGNATURE matches the exact amount (call_price + 1500 micro-USDC) and chain bound to your wallet JWT.",
                        err.retryable.then_some(2),
                    )),
                    0,
                ));
            }
        }
    } else {
        let reserve_req = PrepaidReserveRequest {
            wallet: wallet.clone(),
            max_micro_usdc: call_price,
            tool_id: tool_id.clone(),
            run_id: run_id.clone(),
            ttl_secs: Some(EXTERNAL_RESERVATION_TTL_SECS),
            bucket: Some(BUCKET_PREPAID_X402_USDC.to_string()),
        };
        match mcp
            .orchestrator()
            .reserve_prepaid_credit(&shillbot_key, &reserve_req)
            .await
        {
            Ok(res) => res.reservation_id,
            Err(err) => {
                if (400..500).contains(&err.status) {
                    abort_claim(mcp, &idem_claim).await;
                } else {
                    mark_unknown(mcp, &idem_claim).await;
                }
                let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::BAD_GATEWAY);
                if status == StatusCode::PAYMENT_REQUIRED
                    || err.code == "insufficient_prepaid_credits"
                {
                    let prepaid_info = fetch_cached_prepaid_info(mcp).await;
                    let pay_err = build_payment_required_error(
                        tier,
                        call_price,
                        0,
                        "https://mcp.swarm.tips/v1/code/mcp-call",
                        &format!("3P MCP tool {vendor_id}:{tool_name}"),
                        Some(vendor_payout_wallet.clone()),
                        prepaid_info.as_ref(),
                    );
                    return Err((StatusCode::PAYMENT_REQUIRED, Box::new(pay_err), 0));
                }
                return Err((
                    status,
                    Box::new(CodeModeQuotaError::from_tier(
                        tier,
                        &err.code,
                        err.message,
                        err.retryable,
                        0,
                        err.retryable.then_some(2),
                    )),
                    0,
                ));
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
                &reservation_id,
            )
            .await
        {
            tracing::error!(
                service = "mcp-server",
                doc_id = %claim.doc_id,
                reservation_id = %reservation_id,
                error = %err_msg,
                "failed to persist active_reservation_id on 3P idempotency claim; refunding before dispatch"
            );
            let refunded = refund_prepaid_with_retry(mcp, &shillbot_key, &reservation_id).await;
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
            attach_refund_proof(
                &mut qerr,
                is_inline_402,
                call_price,
                refunded,
                inline_explorer_url.as_deref(),
            );
            return Err((StatusCode::SERVICE_UNAVAILABLE, Box::new(qerr), 0));
        }
    }

    let mut attempt: u8 = 0;
    let (egress_status, raw_bytes) = loop {
        let oidc_token = if explicit_token.is_none() {
            match mcp
                .code_mode_limiters()
                .egress_oidc_token(&egress_url)
                .await
            {
                Ok(tok) => tok,
                Err(_) => {
                    let refunded =
                        refund_prepaid_with_retry(mcp, &shillbot_key, &reservation_id).await;
                    finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
                    let mut err = CodeModeQuotaError::from_tier(
                        tier,
                        "egress_auth_unavailable",
                        "3P MCP egress authentication unavailable ($0 charged; reservation refunded)."
                            .to_string(),
                        true,
                        0,
                        Some(2),
                    );
                    attach_refund_proof(
                        &mut err,
                        is_inline_402,
                        call_price,
                        refunded,
                        inline_explorer_url.as_deref(),
                    );
                    return Err((StatusCode::SERVICE_UNAVAILABLE, Box::new(err), 0));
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
            Ok(r) => r,
            Err(err) => {
                // 3P MCP contract: transport / timeout faults ALWAYS bill $0 to buyer and $0 to vendor.
                let refunded = refund_prepaid_with_retry(mcp, &shillbot_key, &reservation_id).await;
                finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
                let (status, code, msg) = if err.is_timeout() {
                    (
                        StatusCode::GATEWAY_TIMEOUT,
                        "vendor_timeout",
                        format!("3P MCP tool `{vendor_id}:{tool_name}` timed out; $0 charged."),
                    )
                } else {
                    (
                        StatusCode::BAD_GATEWAY,
                        "vendor_transport_error",
                        format!("3P MCP tool `{vendor_id}:{tool_name}` failed to reach egress; $0 charged."),
                    )
                };
                let mut qerr = CodeModeQuotaError::from_tier(tier, code, msg, true, 0, Some(2));
                attach_refund_proof(
                    &mut qerr,
                    is_inline_402,
                    call_price,
                    refunded,
                    inline_explorer_url.as_deref(),
                );
                return Err((status, Box::new(qerr), 0));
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
            Err(_) => {
                if status == StatusCode::UNAUTHORIZED
                    && should_retry_egress_oidc(attempt, using_oidc, status, false)
                {
                    mcp.code_mode_limiters()
                        .evict_oidc_token_for_endpoint(&egress_url)
                        .await;
                    attempt = 1;
                    continue;
                }
                let refunded = refund_prepaid_with_retry(mcp, &shillbot_key, &reservation_id).await;
                finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
                let mut qerr = CodeModeQuotaError::from_tier(
                    tier,
                    "egress_response_too_large",
                    "3P MCP response exceeded maximum envelope cap; $0 charged.".to_string(),
                    false,
                    MAX_EXTERNAL_EGRESS_RESPONSE_ENVELOPE_BYTES,
                    None,
                );
                attach_refund_proof(
                    &mut qerr,
                    is_inline_402,
                    call_price,
                    refunded,
                    inline_explorer_url.as_deref(),
                );
                return Err((StatusCode::BAD_GATEWAY, Box::new(qerr), 0));
            }
        };

        let body_is_json = serde_json::from_slice::<serde_json::Value>(&bytes).is_ok();
        if should_retry_egress_oidc(attempt, using_oidc, status, body_is_json) {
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
        let code = parsed
            .as_ref()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("vendor_fault")
            .to_string();
        let msg = parsed
            .as_ref()
            .and_then(|v| v.get("message").and_then(|m| m.as_str()))
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                format!("3P MCP tool `{vendor_id}:{tool_name}` failed; $0 charged.")
            });
        let retryable = parsed
            .as_ref()
            .and_then(|v| v.get("retryable").and_then(|r| r.as_bool()))
            .unwrap_or(egress_status.is_server_error());

        // 3P MCP Day-1 safety rail: every non-2xx / schema-fail / isError / SSE fault refunds 100% of V.
        let refunded = refund_prepaid_with_retry(mcp, &shillbot_key, &reservation_id).await;
        finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
        let out_status = if egress_status == StatusCode::UNAUTHORIZED {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            egress_status
        };
        let mut qerr =
            CodeModeQuotaError::from_tier(tier, &code, msg, retryable, 0, retryable.then_some(2));
        qerr.vendor_payout_wallet = Some(vendor_payout_wallet);
        attach_refund_proof(
            &mut qerr,
            is_inline_402,
            call_price,
            refunded,
            inline_explorer_url.as_deref(),
        );
        return Err((out_status, Box::new(qerr), 0));
    }

    let upstream: EgressMcpUpstreamResponse = match serde_json::from_slice(&raw_bytes) {
        Ok(v) => v,
        Err(_) => {
            let refunded = refund_prepaid_with_retry(mcp, &shillbot_key, &reservation_id).await;
            finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
            let mut qerr = CodeModeQuotaError::from_tier(
                tier,
                "egress_invalid_response",
                "3P MCP bridge returned invalid JSON; $0 charged.".to_string(),
                false,
                0,
                None,
            );
            attach_refund_proof(
                &mut qerr,
                is_inline_402,
                call_price,
                refunded,
                inline_explorer_url.as_deref(),
            );
            return Err((StatusCode::BAD_GATEWAY, Box::new(qerr), 0));
        }
    };

    // `#90-H2`: Step 3.5 / Step 5.5 ALREADY served any durably `Settled` idempotency replay for `$0`.
    // Reaching Step 7 means this attempt has NOT yet been settled in the prepaid ledger
    // (`ledger_settled == false`). If egress returned `idempotent_replay: true` (for example,
    // Call 1 cached in egress RAM before Call 1 hit a gateway transport/decode/settle failure
    // and refunded `$0`), we MUST still settle `call_price` + deterministic `vendor_net` once
    // and record `Settled` so paid vendor output is never delivered for `$0.00`!
    let (settle_cost, protocol_fee_micro_usdc, vendor_net_micro_usdc) = if upstream
        .idempotent_replay
    {
        match compute_3p_fee_split(call_price) {
            Ok((fee, vnet)) => (call_price, fee, vnet),
            Err(err_msg) => {
                let refunded = refund_prepaid_with_retry(mcp, &shillbot_key, &reservation_id).await;
                finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
                let mut qerr = CodeModeQuotaError::from_tier(
                    tier,
                    "invalid_vendor_price",
                    format!("3P MCP tool price invariant violated ({err_msg}); $0 charged."),
                    false,
                    0,
                    None,
                );
                attach_refund_proof(
                    &mut qerr,
                    is_inline_402,
                    call_price,
                    refunded,
                    inline_explorer_url.as_deref(),
                );
                return Err((StatusCode::BAD_GATEWAY, Box::new(qerr), 0));
            }
        }
    } else {
        if upstream.actual_cost_micro_usdc > call_price
            || upstream.vendor_net_micro_usdc > upstream.actual_cost_micro_usdc
        {
            settle_prepaid_fail_safe_logged(
                mcp,
                &shillbot_key,
                &reservation_id,
                call_price,
                "mcp_cost_invariant_violation",
            )
            .await;
            mark_unknown(mcp, &idem_claim).await;
            return Err((
                StatusCode::BAD_GATEWAY,
                Box::new(CodeModeQuotaError::from_tier(
                    tier,
                    "cost_overrun",
                    "3P MCP cost exceeded reserved price.".to_string(),
                    false,
                    0,
                    None,
                )),
                call_price,
            ));
        }
        (
            upstream.actual_cost_micro_usdc,
            upstream.protocol_fee_micro_usdc,
            upstream.vendor_net_micro_usdc,
        )
    };

    // `MCP-10`: Enforce the 64 KiB serialized REST envelope cap BEFORE settling Prepaid USDC
    // so an oversized 3P MCP vendor response is treated as a vendor fault ($0 buyer charge,
    // 100% reservation refund) rather than billing the buyer and then failing with 502.
    // Using `u64::MAX` for unsettled balance/refund fields bounds worst-case decimal width.
    if matches!(channel, ExternalFetchChannel::Rest) {
        let candidate = CodeMcpCallResponse {
            ok: true,
            vendor_id: upstream.vendor_id.clone(),
            tool_name: upstream.tool_name.clone(),
            result: upstream.result.clone(),
            bytes_read: upstream.bytes_read,
            latency_ms: upstream.latency_ms,
            reservation_id: reservation_id.clone(),
            reserved_micro_usdc: call_price,
            actual_cost_micro_usdc: settle_cost,
            protocol_fee_micro_usdc,
            vendor_net_micro_usdc,
            refunded_micro_usdc: u64::MAX,
            available_micro_usdc: u64::MAX,
            bucket: BUCKET_PREPAID_X402_USDC.to_string(),
            caller_tier: quota_for_tier(tier).tier.to_string(),
            vendor_payout_wallet: vendor_payout_wallet.clone(),
            explorer_url: inline_explorer_url.clone(),
            idempotent_replay: false,
            untrusted_data: true,
        };
        let serialized_len = serde_json::to_vec(&candidate)
            .map(|b| b.len())
            .unwrap_or(usize::MAX);
        if serialized_len > MAX_BATCH_RESPONSE_BYTES {
            let refunded = refund_prepaid_with_retry(mcp, &shillbot_key, &reservation_id).await;
            finalize_after_refund(mcp, &idem_claim, refunded.is_some()).await;
            let mut qerr = CodeModeQuotaError::from_tier(
                tier,
                "egress_response_too_large",
                "3P MCP response exceeded the 64 KiB REST cap; $0 charged.".to_string(),
                false,
                MAX_BATCH_RESPONSE_BYTES,
                None,
            );
            qerr.vendor_payout_wallet = Some(vendor_payout_wallet);
            attach_refund_proof(
                &mut qerr,
                is_inline_402,
                call_price,
                refunded,
                inline_explorer_url.as_deref(),
            );
            return Err((StatusCode::BAD_GATEWAY, Box::new(qerr), 0));
        }
    }

    // Atomically settle exact price + record 3P vendor accrual (`vendor_net_micro_usdc` held 24h).
    let settlement = match settle_prepaid_with_retry(
        mcp,
        &shillbot_key,
        &reservation_id,
        settle_cost,
        "mcp_3p_settlement",
        Some(vendor_id.as_str()),
        Some(vendor_net_micro_usdc),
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
                    "3P MCP call completed but Prepaid USDC settlement failed.".to_string(),
                    err.retryable,
                    0,
                    err.retryable.then_some(2),
                )),
                settle_cost,
            ));
        }
    };

    let response = CodeMcpCallResponse {
        ok: true,
        vendor_id: upstream.vendor_id,
        tool_name: upstream.tool_name,
        result: upstream.result,
        bytes_read: upstream.bytes_read,
        latency_ms: upstream.latency_ms,
        reservation_id: settlement.reservation_id,
        reserved_micro_usdc: settlement.max_micro_usdc,
        actual_cost_micro_usdc: settlement.actual_micro_usdc,
        protocol_fee_micro_usdc,
        vendor_net_micro_usdc,
        refunded_micro_usdc: settlement.refunded_micro_usdc,
        available_micro_usdc: settlement.available_micro_usdc,
        bucket: BUCKET_PREPAID_X402_USDC.to_string(),
        caller_tier: quota_for_tier(tier).tier.to_string(),
        vendor_payout_wallet,
        explorer_url: inline_explorer_url,
        idempotent_replay: false,
        untrusted_data: true,
    };

    if let Some(ref claim) = idem_claim {
        let replay_cached = normalize_mcp_replay_response(&response);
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

    // Defense-in-depth post-settlement check (pre-settlement worst-case check guarantees this holds).
    if matches!(channel, ExternalFetchChannel::Rest) {
        let serialized_len = serde_json::to_vec(&response)
            .map(|b| b.len())
            .unwrap_or(usize::MAX);
        if serialized_len > MAX_BATCH_RESPONSE_BYTES {
            return Err((
                StatusCode::BAD_GATEWAY,
                Box::new(CodeModeQuotaError::from_tier(
                    tier,
                    "egress_response_too_large",
                    "3P MCP response exceeded the 64 KiB REST cap.".to_string(),
                    false,
                    MAX_BATCH_RESPONSE_BYTES,
                    None,
                )),
                response.actual_cost_micro_usdc,
            ));
        }
    }

    Ok(response)
}

pub(crate) fn attach_refund_proof(
    err: &mut CodeModeQuotaError,
    is_inline_402: bool,
    call_price: u64,
    refunded_available: Option<u64>,
    explorer_url: Option<&str>,
) {
    if !is_inline_402 {
        if let Some(avail) = refunded_available {
            err.new_balance_micro_usdc = Some(avail);
        }
        return;
    }
    err.refund_credited_to = Some("prepaid_usdc_available".to_string());
    if let Some(avail) = refunded_available {
        err.new_balance_micro_usdc = Some(avail);
    }
    if let Some(url) = explorer_url {
        err.explorer_url = Some(url.to_string());
    }
    let usd = (call_price as f64) / 1_000_000.0;
    let bal_note = refunded_available
        .map(|b| {
            format!(
                " (Prepaid USDC balance: ${:.4}, $0 return gas)",
                (b as f64) / 1_000_000.0
            )
        })
        .unwrap_or_default();
    err.recovery = Some(format!(
        "Upstream failed — your ${usd:.4} is safe in Prepaid USDC{bal_note}. Retry or switch vendor."
    ));
}

/// Call a registered 3P Streamable HTTP MCP tool
///
/// Invokes a registered third-party Streamable HTTP MCP tool (`tools/call`) at exact list price using Prepaid USDC (`prepaid_x402_usdc`), or statelessly via an inline x402 v2 `PAYMENT-SIGNATURE` header (for calls `>= $0.01`, adding a `$0.0015` rail surcharge). Input and output JSON Schemas are validated offline in Rust; any vendor timeout, schema violation, multi-event SSE stream, or `isError: true` response bills `$0` (auto-refunding inline 402 call value `V` to Prepaid USDC with `$0` return gas).
#[utoipa::path(
    post,
    path = "/v1/code/mcp-call",
    operation_id = "code_mcp_call",
    tag = "Code Mode",
    security(("bearer_jwt" = [])),
    request_body = CodeMcpCallRequest,
    responses(
        (status = 200, description = "Schema-validated 3P MCP tool response with Prepaid USDC settlement receipt", body = CodeMcpCallResponse),
        (status = 400, description = "Invalid buyer arguments ($0 charged, 0 vendor strikes) or inline 402 below $0.01", body = CodeModeQuotaError),
        (status = 402, description = "Insufficient Prepaid USDC balance — includes PAYMENT-REQUIRED header when call >= $0.01", body = CodeModeQuotaError),
        (status = 403, description = "Bucket mismatch or SSRF policy blocked", body = CodeModeQuotaError),
        (status = 404, description = "Unknown or inactive 3P MCP vendor/tool", body = CodeModeQuotaError),
        (status = 429, description = "Rate limit exceeded", body = CodeModeQuotaError),
        (status = 502, description = "3P vendor fault, SSE/schema violation, or error ($0 charged; inline 402 credited to Prepaid USDC)", body = CodeModeQuotaError),
        (status = 503, description = "3P vendor circuit open, overloaded, or gateway unavailable ($0 charged)", body = CodeModeQuotaError),
        (status = 504, description = "3P vendor timed out ($0 charged)", body = CodeModeQuotaError),
    )
)]
pub async fn code_mcp_call_http(
    State(state): State<CodeHttpState>,
    req: axum::extract::Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let surface = surface_from_headers(&parts.headers, &parts.uri);
    let mcp = SwarmTipsMcp::new_code_mode(Arc::clone(&state.shared), surface);
    let (wallet_key, tier, ip_key) = resolve_caller_identity_and_tier(&mcp, Some(&parts)).await;
    if matches!(tier, SenderTier::Unproven)
        || wallet_key
            .as_deref()
            .map(str::trim)
            .filter(|w| !w.is_empty())
            .is_none()
    {
        return CodeModeQuotaError::with_recovery(
            tier,
            "wallet_auth_required",
            "Authenticated wallet Bearer JWT is required for paid 3P MCP calls.".to_string(),
            false,
            0,
            Some("session_verified"),
            "Authenticate with a wallet JWT via POST /auth/{challenge,verify} (or `swarm auth token`), then pay via Prepaid USDC ($0.25+) or inline PAYMENT-SIGNATURE (>=$0.01).",
            None,
        )
        .into_http_response(StatusCode::UNAUTHORIZED);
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
    let payload: CodeMcpCallRequest = match serde_json::from_slice(&bytes) {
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
    let inline_payment = extract_inline_payment_header(&parts.headers);
    let run_id = format!("mcp-{}", uuid::Uuid::new_v4());
    match execute_mcp_call_with_identity(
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
