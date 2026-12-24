use crate::registry::{compute_3p_fee_split, MIN_TIMEOUT_MS};
use crate::router::{
    error_response, error_response_with_dispatch, EgressState, ProviderCircuitBreakers,
    EGRESS_USER_AGENT, MAX_CALLER_ID_BYTES, MAX_IDEMPOTENCY_KEY_BYTES,
};
use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use jsonschema::{Retrieve, Uri, Validator};
use safe_http_fetch::reqwest_client::{
    safe_post_mcp_json_or_single_sse_tracked, McpFetchError, McpStreamBodyMode,
};
use safe_http_fetch::{ExternalFetchError, ExternalProviderPolicy, SafeFetchError};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use url::Url;

/// Disjoint per-vendor concurrency cap for 3P MCP tools (`4` slots/vendor).
pub const DEFAULT_3P_VENDOR_MAX_CONCURRENT: usize = 4;
/// Consecutive vendor faults before opening the 3P vendor circuit breaker (`3` faults).
pub const VENDOR_CIRCUIT_BREAKER_FAILURE_THRESHOLD: u32 = 3;
/// Open duration for a tripped 3P vendor circuit breaker (`30s`).
pub const VENDOR_CIRCUIT_BREAKER_OPEN_DURATION: Duration = Duration::from_secs(30);
/// Hard wall-clock timeout ceiling for 3P Streamable HTTP MCP calls (`15s`).
pub const MAX_3P_MCP_TIMEOUT_MS: u64 = 15_000;
/// Hard response byte ceiling for 3P Streamable HTTP MCP calls (`256 KiB`).
pub const MAX_3P_MCP_RESPONSE_BYTES: usize = 256 * 1024;
/// Hard request byte ceiling for serialized 3P MCP JSON-RPC envelopes (`64 KiB`).
pub const MAX_3P_MCP_REQUEST_BYTES: usize = 64 * 1024;
/// Maximum compiled JSON Schema validators retained in the bounded in-memory LRU.
pub const SCHEMA_CACHE_MAX_ENTRIES: usize = 256;
/// Maximum distinct 3P vendor bulkheads retained in memory.
pub const MAX_VENDOR_BULKHEADS: usize = 4_096;
/// Maximum optional server-side vendor auth headers attached to an outbound 3P call.
pub const MAX_3P_VENDOR_HEADERS: usize = 8;

/// Offline-only JSON Schema `$ref` retriever that refuses ALL external network/file loads.
struct OfflineOnlyRetriever;

impl Retrieve for OfflineOnlyRetriever {
    fn retrieve(
        &self,
        uri: &Uri<String>,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
        Err(format!("external JSON Schema $ref {uri} is disabled in offline mode").into())
    }
}

struct CachedSchemaEntry {
    validator: Arc<Validator>,
    last_accessed: Instant,
}

/// Bounded in-memory LRU cache of compiled offline-only `jsonschema::Validator` instances
/// keyed by `sha256(schema_json)`.
#[derive(Debug)]
pub(crate) struct SchemaValidatorCache {
    max_entries: usize,
    entries: std::sync::Mutex<HashMap<[u8; 32], CachedSchemaEntry>>,
}

impl std::fmt::Debug for CachedSchemaEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedSchemaEntry")
            .field("last_accessed", &self.last_accessed)
            .finish()
    }
}

impl SchemaValidatorCache {
    pub(crate) fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            entries: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn get_or_compile(
        &self,
        schema: &serde_json::Value,
    ) -> Result<Arc<Validator>, String> {
        let canonical = serde_json::to_vec(schema)
            .map_err(|e| format!("failed to serialize JSON schema: {e}"))?;
        let digest = Sha256::digest(&canonical);
        let mut key = [0u8; 32];
        key.copy_from_slice(&digest);

        let now = Instant::now();
        {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.get_mut(&key) {
                entry.last_accessed = now;
                return Ok(Arc::clone(&entry.validator));
            }
        }

        let compiled = jsonschema::options()
            .with_retriever(OfflineOnlyRetriever)
            .build(schema)
            .map_err(|e| format!("invalid JSON schema: {e}"))?;
        let validator = Arc::new(compiled);

        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= self.max_entries && !guard.contains_key(&key) {
            if let Some(lru_key) = guard
                .iter()
                .min_by_key(|(_, v)| v.last_accessed)
                .map(|(k, _)| *k)
            {
                guard.remove(&lru_key);
            }
        }
        guard.insert(
            key,
            CachedSchemaEntry {
                validator: Arc::clone(&validator),
                last_accessed: now,
            },
        );
        Ok(validator)
    }
}

/// Disjoint per-vendor concurrency bulkhead pool (`4` permits per 3P vendor, never shared with 1P).
#[derive(Debug)]
pub(crate) struct VendorBulkheadPool {
    per_vendor_slots: usize,
    max_vendors: usize,
    bulkheads: std::sync::Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl VendorBulkheadPool {
    pub(crate) fn new(per_vendor_slots: usize, max_vendors: usize) -> Self {
        Self {
            per_vendor_slots: per_vendor_slots.max(1),
            max_vendors: max_vendors.max(1),
            bulkheads: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn get_or_create(&self, vendor_id: &str) -> Arc<Semaphore> {
        let mut guard = self.bulkheads.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sem) = guard.get(vendor_id) {
            return Arc::clone(sem);
        }
        // Evict idle vendor entries if map reaches bound so unbounded vendor_ids cannot OOM memory.
        if guard.len() >= self.max_vendors {
            let idle_key = guard
                .iter()
                .find(|(_, sem)| sem.available_permits() == self.per_vendor_slots)
                .map(|(k, _)| k.clone());
            if let Some(k) = idle_key {
                guard.remove(&k);
            }
        }
        let sem = Arc::new(Semaphore::new(self.per_vendor_slots));
        guard.insert(vendor_id.to_string(), Arc::clone(&sem));
        sem
    }
}

#[derive(Debug, Clone)]
struct McpIdempotencyEntry {
    request_hash: [u8; 32],
    vendor_id: String,
    tool_name: String,
    result_json: String,
    bytes_read: usize,
    actual_cost_micro_usdc: u64,
    protocol_fee_micro_usdc: u64,
    vendor_net_micro_usdc: u64,
    inserted_at: Instant,
    last_accessed: Instant,
}

pub(crate) enum McpIdempotencyLookup {
    Miss,
    Hit(EgressMcpCallResponse),
    Conflict,
}

type McpIdempotencyKey = (String, String, String, String);

/// Bounded 5-minute LRU/TTL idempotency cache for 3P MCP calls keyed by
/// `(caller_scope, vendor_id, tool_name, idempotency_key)`.
#[derive(Debug)]
pub(crate) struct McpIdempotencyCache {
    max_entries: usize,
    ttl: Duration,
    entries: std::sync::Mutex<HashMap<McpIdempotencyKey, McpIdempotencyEntry>>,
}

impl McpIdempotencyCache {
    pub(crate) fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            max_entries: max_entries.max(1),
            ttl,
            entries: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn lookup(
        &self,
        caller: &str,
        vendor_id: &str,
        tool_name: &str,
        idem_key: &str,
        request_hash: [u8; 32],
    ) -> McpIdempotencyLookup {
        let key = (
            caller.to_string(),
            vendor_id.to_string(),
            tool_name.to_string(),
            idem_key.to_string(),
        );
        let now = Instant::now();
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = guard.get_mut(&key) else {
            return McpIdempotencyLookup::Miss;
        };
        if now.saturating_duration_since(entry.inserted_at) >= self.ttl {
            guard.remove(&key);
            return McpIdempotencyLookup::Miss;
        }
        if entry.request_hash != request_hash {
            return McpIdempotencyLookup::Conflict;
        }
        entry.last_accessed = now;
        let Ok(result) = RawValue::from_string(entry.result_json.clone()) else {
            guard.remove(&key);
            return McpIdempotencyLookup::Miss;
        };
        McpIdempotencyLookup::Hit(EgressMcpCallResponse {
            vendor_id: entry.vendor_id.clone(),
            tool_name: entry.tool_name.clone(),
            result,
            bytes_read: entry.bytes_read,
            actual_cost_micro_usdc: entry.actual_cost_micro_usdc,
            protocol_fee_micro_usdc: entry.protocol_fee_micro_usdc,
            vendor_net_micro_usdc: entry.vendor_net_micro_usdc,
            latency_ms: 0,
            idempotent_replay: true,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert(
        &self,
        key: McpIdempotencyKey,
        request_hash: [u8; 32],
        result_json: String,
        bytes_read: usize,
        actual_cost_micro_usdc: u64,
        protocol_fee_micro_usdc: u64,
        vendor_net_micro_usdc: u64,
    ) {
        let vendor_id = key.1.clone();
        let tool_name = key.2.clone();
        let now = Instant::now();
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= self.max_entries && !guard.contains_key(&key) {
            guard.retain(|_, v| now.saturating_duration_since(v.inserted_at) < self.ttl);
        }
        if guard.len() >= self.max_entries && !guard.contains_key(&key) {
            if let Some(lru_key) = guard
                .iter()
                .min_by_key(|(_, v)| v.last_accessed)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&lru_key);
            }
        }
        guard.insert(
            key,
            McpIdempotencyEntry {
                request_hash,
                vendor_id,
                tool_name,
                result_json,
                bytes_read,
                actual_cost_micro_usdc,
                protocol_fee_micro_usdc,
                vendor_net_micro_usdc,
                inserted_at: now,
                last_accessed: now,
            },
        );
    }
}

/// Internal request envelope for `POST /v1/egress/mcp-call`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgressMcpCallRequest {
    pub vendor_id: String,
    pub endpoint_url: String,
    pub tool_name: String,
    #[serde(default = "default_empty_object")]
    pub arguments: serde_json::Value,
    pub input_schema: serde_json::Value,
    pub output_schema: serde_json::Value,
    pub vendor_price_micro_usdc: u64,
    #[serde(default)]
    pub max_cost_micro_usdc: Option<u64>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub max_response_bytes: Option<usize>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub caller_id: Option<String>,
    /// Optional server-side vendor auth headers (never supplied directly by untrusted buyers).
    #[serde(default)]
    pub vendor_headers: BTreeMap<String, String>,
}

fn default_empty_object() -> serde_json::Value {
    serde_json::json!({})
}

/// Response envelope returned by `POST /v1/egress/mcp-call` on valid schema-checked 2xx output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgressMcpCallResponse {
    pub vendor_id: String,
    pub tool_name: String,
    pub result: Box<RawValue>,
    pub bytes_read: usize,
    pub actual_cost_micro_usdc: u64,
    pub protocol_fee_micro_usdc: u64,
    pub vendor_net_micro_usdc: u64,
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idempotent_replay: bool,
}

impl EgressMcpCallResponse {
    pub fn result_as_value(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::from_str(self.result.get())
    }
}

fn is_valid_vendor_or_tool_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(
            |b| matches!(b, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b':'),
        )
}

fn compute_mcp_request_hash(
    endpoint_url: &str,
    tool_name: &str,
    arguments_bytes: &[u8],
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(endpoint_url.as_bytes());
    hasher.update(b"\n");
    hasher.update(tool_name.as_bytes());
    hasher.update(b"\n");
    hasher.update(arguments_bytes);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn build_3p_endpoint_policy(
    endpoint_url: &str,
    timeout: Duration,
    max_response_bytes: usize,
    vendor_headers: &BTreeMap<String, String>,
    #[cfg(test)] allow_loopback: bool,
) -> Result<ExternalProviderPolicy, (StatusCode, &'static str, String)> {
    let parsed = Url::parse(endpoint_url.trim()).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            "invalid_url",
            format!("invalid 3P MCP endpoint_url: {e}"),
        )
    })?;
    let host = parsed.host_str().ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "invalid_url",
            "3P MCP endpoint_url missing host".to_string(),
        )
    })?;
    let mut policy = ExternalProviderPolicy::new(vec![host.to_string()])
        .with_max_request_bytes(MAX_3P_MCP_REQUEST_BYTES)
        .with_max_response_bytes(max_response_bytes)
        .with_timeout(timeout)
        .with_connect_timeout(Duration::from_secs(5).min(timeout))
        .with_max_redirects(0);

    #[cfg(test)]
    if allow_loopback {
        if let Some(port) = parsed.port_or_known_default() {
            policy = policy.with_allow_loopback_for_tests(port);
        }
    }

    if vendor_headers.len() > MAX_3P_VENDOR_HEADERS {
        return Err((
            StatusCode::BAD_REQUEST,
            "too_many_headers",
            format!("vendor_headers exceeds maximum of {MAX_3P_VENDOR_HEADERS}"),
        ));
    }
    for (k, v) in vendor_headers {
        let k_trim = k.trim();
        let v_trim = v.trim();
        if k_trim.is_empty()
            || k.contains(['\r', '\n'])
            || v.contains(['\r', '\n'])
            || http::header::HeaderName::from_bytes(k_trim.as_bytes()).is_err()
            || http::header::HeaderValue::from_str(v_trim).is_err()
        {
            return Err((
                StatusCode::BAD_REQUEST,
                "invalid_header",
                format!("invalid vendor header {k:?}"),
            ));
        }
        policy = policy.with_injected_header(k_trim.to_string(), v_trim.to_string());
    }

    policy.validate().map_err(|err| match err {
        ExternalFetchError::SafeFetch(
            SafeFetchError::ForbiddenHost(_)
            | SafeFetchError::ForbiddenAddress(_)
            | SafeFetchError::NonHttpsScheme
            | SafeFetchError::IpLiteralDisallowed
            | SafeFetchError::DisallowedPort(_)
            | SafeFetchError::EmbeddedCredentials,
        ) => (
            StatusCode::FORBIDDEN,
            "egress_blocked",
            format!("3P MCP endpoint_url blocked by SSRF policy: {err}"),
        ),
        other => (
            StatusCode::BAD_REQUEST,
            "invalid_url",
            format!("invalid 3P MCP endpoint policy: {other}"),
        ),
    })?;

    Ok(policy)
}

fn summarize_schema_errors(validator: &Validator, value: &serde_json::Value) -> Option<String> {
    let mut errs = validator.iter_errors(value);
    let first = errs.next()?;
    let path = first.instance_path.to_string();
    if path.is_empty() {
        Some(first.to_string())
    } else {
        Some(format!("at `{path}`: {first}"))
    }
}

pub(crate) fn new_vendor_circuit_breakers() -> ProviderCircuitBreakers {
    ProviderCircuitBreakers::new(
        VENDOR_CIRCUIT_BREAKER_FAILURE_THRESHOLD,
        VENDOR_CIRCUIT_BREAKER_OPEN_DURATION,
    )
}

pub(crate) async fn egress_mcp_call_handler(
    State(state): State<EgressState>,
    headers: HeaderMap,
    payload: Result<Json<EgressMcpCallRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match payload {
        Ok(json) => json,
        Err(JsonRejection::BytesRejection(err)) => {
            return error_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request_too_large",
                format!("request payload rejected: {err}"),
                false,
            );
        }
        Err(err) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                format!("invalid JSON request body: {err}"),
                false,
            );
        }
    };

    let vendor_id = req.vendor_id.trim();
    if !is_valid_vendor_or_tool_id(vendor_id) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "vendor_id must be 1..=128 chars of [a-zA-Z0-9_.-:]",
            false,
        );
    }
    let tool_name = req.tool_name.trim();
    if !is_valid_vendor_or_tool_id(tool_name) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "tool_name must be 1..=128 chars of [a-zA-Z0-9_.-:]",
            false,
        );
    }
    if req.max_response_bytes == Some(0) || req.timeout_ms == Some(0) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "timeout_ms and max_response_bytes must be > 0 when set",
            false,
        );
    }

    // 1. Exact zero-dust 3P fee split & buyer cost cap check (pre-dispatch, $0 charge).
    let (protocol_fee_micro_usdc, vendor_net_micro_usdc) =
        match compute_3p_fee_split(req.vendor_price_micro_usdc) {
            Ok(split) => split,
            Err(msg) => {
                return error_response(StatusCode::BAD_REQUEST, "invalid_vendor_price", msg, false);
            }
        };
    if let Some(max_cost) = req.max_cost_micro_usdc {
        if req.vendor_price_micro_usdc > max_cost {
            return error_response(
                StatusCode::PAYMENT_REQUIRED,
                "cost_limit_exceeded",
                format!(
                    "3P MCP tool `{vendor_id}:{tool_name}` price {} micro-USDC exceeds max_cost_micro_usdc {max_cost}",
                    req.vendor_price_micro_usdc
                ),
                false,
            );
        }
    }

    let idempotency_key: Option<String> = match req.idempotency_key.as_deref() {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.len() > MAX_IDEMPOTENCY_KEY_BYTES
                || trimmed.chars().any(char::is_control)
            {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    format!(
                        "idempotency_key must be 1..={MAX_IDEMPOTENCY_KEY_BYTES} non-control characters"
                    ),
                    false,
                );
            }
            Some(trimmed.to_string())
        }
    };

    let caller_scope: String = match req
        .caller_id
        .as_deref()
        .or_else(|| headers.get("x-egress-caller").and_then(|v| v.to_str().ok()))
    {
        None => "default".to_string(),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                "default".to_string()
            } else if trimmed.len() > MAX_CALLER_ID_BYTES || trimmed.chars().any(char::is_control) {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    format!("caller_id must be <= {MAX_CALLER_ID_BYTES} non-control characters"),
                    false,
                );
            } else {
                trimmed.to_string()
            }
        }
    };

    // 2. Compile & cache offline JSON Schemas and validate buyer `arguments` BEFORE dispatch.
    //    Invalid buyer inputs return 400 with $0 charge and ZERO vendor circuit-breaker strikes.
    let input_validator = match state.schema_cache.get_or_compile(&req.input_schema) {
        Ok(v) => v,
        Err(msg) => {
            return error_response_with_dispatch(
                StatusCode::BAD_REQUEST,
                "invalid_input_schema",
                msg,
                false,
                false,
                Some(0),
            );
        }
    };
    let output_validator = match state.schema_cache.get_or_compile(&req.output_schema) {
        Ok(v) => v,
        Err(msg) => {
            return error_response_with_dispatch(
                StatusCode::BAD_REQUEST,
                "invalid_output_schema",
                msg,
                false,
                false,
                Some(0),
            );
        }
    };
    if let Some(err_detail) = summarize_schema_errors(&input_validator, &req.arguments) {
        return error_response_with_dispatch(
            StatusCode::BAD_REQUEST,
            "invalid_arguments",
            format!("Input failed tool schema validation ({err_detail}). Charged $0.00."),
            false,
            false,
            Some(0),
        );
    }

    // 3. Validate SSRF-pinned endpoint policy (HTTPS-only, zero redirects, internal hosts denied).
    let timeout_ms = req
        .timeout_ms
        .unwrap_or(MAX_3P_MCP_TIMEOUT_MS)
        .clamp(MIN_TIMEOUT_MS, MAX_3P_MCP_TIMEOUT_MS);
    let max_resp_bytes = req
        .max_response_bytes
        .unwrap_or(MAX_3P_MCP_RESPONSE_BYTES)
        .min(MAX_3P_MCP_RESPONSE_BYTES);
    let policy = match build_3p_endpoint_policy(
        &req.endpoint_url,
        Duration::from_millis(timeout_ms),
        max_resp_bytes,
        &req.vendor_headers,
        #[cfg(test)]
        state.allow_loopback_3p_for_tests,
    ) {
        Ok(p) => p,
        Err((status, code, msg)) => {
            return error_response_with_dispatch(status, code, msg, false, false, Some(0));
        }
    };

    // 4. Build JSON-RPC 2.0 `tools/call` payload & enforce 64 KiB body cap before network I/O.
    let rpc_body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "1",
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": req.arguments,
        }
    });
    let rpc_bytes = match serde_json::to_vec(&rpc_body) {
        Ok(b) => b,
        Err(e) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                format!("failed to serialize MCP tools/call payload: {e}"),
                false,
            );
        }
    };
    if rpc_bytes.len() > MAX_3P_MCP_REQUEST_BYTES {
        return error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request_too_large",
            format!(
                "MCP tools/call payload ({} bytes) exceeds limit of {MAX_3P_MCP_REQUEST_BYTES} bytes",
                rpc_bytes.len()
            ),
            false,
        );
    }

    // 5. Idempotency lookup (5-min LRU scoped per caller/vendor/tool/key).
    let request_hash = idempotency_key
        .as_ref()
        .map(|_| compute_mcp_request_hash(req.endpoint_url.trim(), tool_name, &rpc_bytes));
    if let (Some(ref idem_key), Some(hash)) = (&idempotency_key, request_hash) {
        match state.mcp_idempotency_cache.lookup(
            &caller_scope,
            vendor_id,
            tool_name,
            idem_key,
            hash,
        ) {
            McpIdempotencyLookup::Hit(cached) => {
                return (StatusCode::OK, Json(cached)).into_response();
            }
            McpIdempotencyLookup::Conflict => {
                return error_response(
                    StatusCode::CONFLICT,
                    "idempotency_conflict",
                    "idempotency_key was already used with a different 3P MCP request payload",
                    false,
                );
            }
            McpIdempotencyLookup::Miss => {}
        }
    }

    // 6. Disjoint 3P per-vendor circuit breaker (3 consecutive faults -> 30s open).
    if let Err(remaining) = state.vendor_circuit_breakers.check_allowed(vendor_id) {
        return error_response_with_dispatch(
            StatusCode::SERVICE_UNAVAILABLE,
            "vendor_circuit_open",
            format!(
                "3P MCP vendor {vendor_id:?} circuit breaker is open ({}s remaining)",
                remaining.as_secs().max(1)
            ),
            true,
            false,
            Some(0),
        );
    }

    // 7. Disjoint 4-slot per-vendor concurrency bulkhead (never shares slots with 1P egress).
    let bulkhead = state.vendor_bulkheads.get_or_create(vendor_id);
    let Ok(_vendor_permit) = bulkhead.try_acquire_owned() else {
        return error_response_with_dispatch(
            StatusCode::SERVICE_UNAVAILABLE,
            "vendor_overloaded",
            format!("3P MCP vendor {vendor_id:?} concurrency limit reached (4 slots)"),
            true,
            false,
            Some(0),
        );
    };

    // 8. Dispatch Streamable HTTP JSON-RPC 2.0 `tools/call` (`Accept: application/json, text/event-stream`).
    let started = Instant::now();
    let outbound_dispatched = AtomicBool::new(false);
    let mcp_resp = match safe_post_mcp_json_or_single_sse_tracked(
        req.endpoint_url.trim(),
        &policy,
        &[],
        &rpc_bytes,
        Some(EGRESS_USER_AGENT),
        &outbound_dispatched,
    )
    .await
    {
        Ok(resp) => resp,
        Err(err) => {
            let dispatched = outbound_dispatched.load(Ordering::Acquire);
            if dispatched {
                state.vendor_circuit_breakers.record_failure(vendor_id);
            }
            return match err {
                McpFetchError::UnsupportedContentType(ct) => error_response_with_dispatch(
                    StatusCode::BAD_GATEWAY,
                    "invalid_mcp_content_type",
                    format!(
                        "3P MCP vendor returned unsupported Content-Type {ct:?} (expected application/json or single-frame text/event-stream); $0 charged"
                    ),
                    false,
                    dispatched,
                    Some(0),
                ),
                McpFetchError::MultiEventSse => error_response_with_dispatch(
                    StatusCode::BAD_GATEWAY,
                    "multi_event_sse_rejected",
                    "3P MCP vendor returned a multi-event SSE stream (stateless calls require JSON or a single JSON-RPC SSE frame); $0 charged",
                    false,
                    dispatched,
                    Some(0),
                ),
                McpFetchError::EmptySse => error_response_with_dispatch(
                    StatusCode::BAD_GATEWAY,
                    "empty_mcp_sse",
                    "3P MCP vendor closed text/event-stream without a JSON-RPC data frame; $0 charged",
                    true,
                    dispatched,
                    Some(0),
                ),
                McpFetchError::Fetch(ExternalFetchError::SafeFetch(SafeFetchError::HttpClient(
                    ref msg,
                ))) if msg.to_ascii_lowercase().contains("timeout")
                    || msg.to_ascii_lowercase().contains("timed out")
                    || msg.to_ascii_lowercase().contains("deadline") =>
                {
                    error_response_with_dispatch(
                        StatusCode::GATEWAY_TIMEOUT,
                        "vendor_timeout",
                        format!("3P MCP vendor {vendor_id:?} timed out; $0 charged"),
                        idempotency_key.is_some(),
                        dispatched,
                        Some(0),
                    )
                }
                McpFetchError::Fetch(ExternalFetchError::SafeFetch(
                    SafeFetchError::ForbiddenHost(_)
                    | SafeFetchError::ForbiddenAddress(_)
                    | SafeFetchError::NonHttpsScheme
                    | SafeFetchError::IpLiteralDisallowed
                    | SafeFetchError::DisallowedPort(_)
                    | SafeFetchError::EmbeddedCredentials,
                )) => error_response_with_dispatch(
                    StatusCode::FORBIDDEN,
                    "egress_blocked",
                    format!("3P MCP target blocked by SSRF policy: {err}"),
                    false,
                    dispatched,
                    Some(0),
                ),
                other => error_response_with_dispatch(
                    StatusCode::BAD_GATEWAY,
                    "vendor_transport_error",
                    format!("3P MCP vendor {vendor_id:?} transport failed ({other}); $0 charged"),
                    true,
                    dispatched,
                    Some(0),
                ),
            };
        }
    };

    // 9. Reject any non-2xx HTTP status with $0 buyer charge & $0 vendor payout.
    if !(200..300).contains(&mcp_resp.status) {
        state.vendor_circuit_breakers.record_failure(vendor_id);
        let (out_status, code, retryable) = if mcp_resp.status == 429 {
            (StatusCode::TOO_MANY_REQUESTS, "vendor_rate_limited", true)
        } else {
            (
                StatusCode::BAD_GATEWAY,
                "vendor_http_error",
                mcp_resp.status >= 500,
            )
        };
        return error_response_with_dispatch(
            out_status,
            code,
            format!(
                "3P MCP vendor {vendor_id:?} returned HTTP {}; $0 charged",
                mcp_resp.status
            ),
            retryable,
            true,
            Some(0),
        );
    }

    // 10. Parse JSON-RPC 2.0 response envelope, reject JSON-RPC error or `result.isError == true`,
    //     and validate output against `req.output_schema`.
    let bytes_read = mcp_resp.body.len();
    let rpc_json: serde_json::Value = match serde_json::from_slice(&mcp_resp.body) {
        Ok(v) => v,
        Err(e) => {
            state.vendor_circuit_breakers.record_failure(vendor_id);
            let framing = match mcp_resp.mode {
                McpStreamBodyMode::Json => "JSON",
                McpStreamBodyMode::SingleSseEvent => "SSE data frame",
            };
            return error_response_with_dispatch(
                StatusCode::BAD_GATEWAY,
                "invalid_mcp_json",
                format!("3P MCP vendor {vendor_id:?} returned invalid {framing} ({e}); $0 charged"),
                false,
                true,
                Some(0),
            );
        }
    };

    if rpc_json.get("jsonrpc").and_then(|v| v.as_str()) != Some("2.0") {
        state.vendor_circuit_breakers.record_failure(vendor_id);
        return error_response_with_dispatch(
            StatusCode::BAD_GATEWAY,
            "invalid_mcp_response",
            "3P MCP vendor response missing jsonrpc=\"2.0\"; $0 charged",
            false,
            true,
            Some(0),
        );
    }

    if let Some(rpc_err) = rpc_json.get("error") {
        if !rpc_err.is_null() {
            state.vendor_circuit_breakers.record_failure(vendor_id);
            return error_response_with_dispatch(
                StatusCode::BAD_GATEWAY,
                "vendor_rpc_error",
                format!("3P MCP vendor {vendor_id:?} returned a JSON-RPC error; $0 charged"),
                false,
                true,
                Some(0),
            );
        }
    }

    let Some(result_val) = rpc_json.get("result") else {
        state.vendor_circuit_breakers.record_failure(vendor_id);
        return error_response_with_dispatch(
            StatusCode::BAD_GATEWAY,
            "invalid_mcp_response",
            "3P MCP vendor response missing `result` field; $0 charged",
            false,
            true,
            Some(0),
        );
    };

    if result_val.get("isError").and_then(|v| v.as_bool()) == Some(true) {
        state.vendor_circuit_breakers.record_failure(vendor_id);
        return error_response_with_dispatch(
            StatusCode::BAD_GATEWAY,
            "vendor_tool_error",
            format!("3P MCP tool `{vendor_id}:{tool_name}` reported isError=true; $0 charged"),
            false,
            true,
            Some(0),
        );
    }

    // Validate `result.structuredContent` when present, else validate `result` directly.
    let schema_target = result_val.get("structuredContent").unwrap_or(result_val);
    if let Some(err_detail) = summarize_schema_errors(&output_validator, schema_target) {
        state.vendor_circuit_breakers.record_failure(vendor_id);
        return error_response_with_dispatch(
            StatusCode::BAD_GATEWAY,
            "output_schema_violation",
            format!(
                "3P MCP tool `{vendor_id}:{tool_name}` output failed output_schema validation ({err_detail}); $0 charged"
            ),
            false,
            true,
            Some(0),
        );
    }

    state.vendor_circuit_breakers.record_success(vendor_id);

    let result_json = match serde_json::to_string(result_val) {
        Ok(s) => s,
        Err(e) => {
            return error_response_with_dispatch(
                StatusCode::INTERNAL_SERVER_ERROR,
                "serialization_error",
                format!("failed to serialize validated MCP result: {e}"),
                false,
                true,
                Some(0),
            );
        }
    };
    let raw_result = match RawValue::from_string(result_json.clone()) {
        Ok(r) => r,
        Err(e) => {
            return error_response_with_dispatch(
                StatusCode::INTERNAL_SERVER_ERROR,
                "serialization_error",
                format!("failed to wrap validated MCP result: {e}"),
                false,
                true,
                Some(0),
            );
        }
    };

    let latency_ms = started.elapsed().as_millis() as u64;
    if let (Some(ref idem_key), Some(hash)) = (&idempotency_key, request_hash) {
        state.mcp_idempotency_cache.insert(
            (
                caller_scope,
                vendor_id.to_string(),
                tool_name.to_string(),
                idem_key.clone(),
            ),
            hash,
            result_json,
            bytes_read,
            req.vendor_price_micro_usdc,
            protocol_fee_micro_usdc,
            vendor_net_micro_usdc,
        );
    }

    (
        StatusCode::OK,
        Json(EgressMcpCallResponse {
            vendor_id: vendor_id.to_string(),
            tool_name: tool_name.to_string(),
            result: raw_result,
            bytes_read,
            actual_cost_micro_usdc: req.vendor_price_micro_usdc,
            protocol_fee_micro_usdc,
            vendor_net_micro_usdc,
            latency_ms,
            idempotent_replay: false,
        }),
    )
        .into_response()
}
