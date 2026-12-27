use safe_http_fetch::{
    is_internal_domain_host, path_matches_allowed_prefix, validate_allowed_host_pattern,
    validate_external_url, ExternalFetchError, ExternalProviderPolicy, DEFAULT_MAX_REDIRECTS,
    DEFAULT_MAX_URL_BYTES, HARD_MAX_EXTERNAL_REQUEST_BYTES, HARD_MAX_EXTERNAL_RESPONSE_BYTES,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;
use url::Url;

/// Hard request body byte ceiling enforced across every registered external tool (64 KiB).
pub const MAX_EGRESS_REQ_BYTES: usize = HARD_MAX_EXTERNAL_REQUEST_BYTES;
/// Hard response body byte ceiling enforced across every registered external tool (1 MiB).
pub const MAX_EGRESS_RESP_BYTES: usize = HARD_MAX_EXTERNAL_RESPONSE_BYTES;
/// Minimum allowed per-provider timeout (100 ms).
pub const MIN_TIMEOUT_MS: u64 = 100;
/// Maximum allowed per-provider timeout (30 s).
pub const MAX_TIMEOUT_MS: u64 = 30_000;
/// Hard cap on query parameter pairs accepted per egress call.
pub const MAX_QUERY_PARAMS: usize = 64;
/// Hard cap on redirect hops allowed for any registered provider.
pub const MAX_EGRESS_REDIRECTS: usize = 5;
/// Default per-provider concurrency bulkhead (`max_concurrent`) so one slow/throttled
/// provider can never starve other providers (Track 1D Bug #3).
pub const DEFAULT_PROVIDER_MAX_CONCURRENT: usize = 8;
/// Minimum allowed per-provider concurrency bulkhead.
pub const MIN_PROVIDER_MAX_CONCURRENT: usize = 1;
/// Maximum allowed per-provider concurrency bulkhead.
pub const MAX_PROVIDER_MAX_CONCURRENT: usize = 128;
/// Minimum list price for any registered 3P paid MCP tool (`$0.002`).
pub const MIN_3P_VENDOR_PRICE_MICRO_USDC: u64 = 2_000;
/// Maximum per-call list price for a 3P paid MCP tool (`$5.00`).
pub const MAX_3P_VENDOR_PRICE_MICRO_USDC: u64 = 5_000_000;
/// Minimum protocol gateway fee deducted from 3P vendor list price (`$0.0004`).
pub const MIN_3P_GATEWAY_FEE_MICRO_USDC: u64 = 400;
/// Protocol take rate on 3P MCP calls in basis points (`15%`).
pub const THREE_P_TAKE_RATE_BPS: u128 = 1_500;
/// Minimum call price eligible for stateless inline `HTTP 402` x402 payment (`$0.01`).
pub const INLINE_402_MIN_CALL_MICRO_USDC: u64 = 10_000;
/// Non-refundable buyer-paid rail surcharge on stateless inline `HTTP 402` calls (`$0.0015`).
pub const INLINE_402_RAIL_SURCHARGE_MICRO_USDC: u64 = 1_500;

/// Compute exact zero-dust integer split for a 3P MCP call:
/// `protocol_fee = max(400, ceil(15% * vendor_price))`, `vendor_net = vendor_price - protocol_fee`.
/// Invariant: `protocol_fee + vendor_net == vendor_price` with `0` rounding dust.
pub fn compute_3p_fee_split(vendor_price: u64) -> Result<(u64, u64), &'static str> {
    if vendor_price < MIN_3P_VENDOR_PRICE_MICRO_USDC {
        return Err("vendor_price_micro_usdc must be >= 2000 ($0.002)");
    }
    if vendor_price > MAX_3P_VENDOR_PRICE_MICRO_USDC {
        return Err("vendor_price_micro_usdc must be <= 5000000 ($5.00)");
    }
    let pct_fee = ((vendor_price as u128) * THREE_P_TAKE_RATE_BPS).div_ceil(10_000) as u64;
    let protocol_fee = pct_fee.max(MIN_3P_GATEWAY_FEE_MICRO_USDC);
    let vendor_net = vendor_price
        .checked_sub(protocol_fee)
        .ok_or("protocol_fee exceeds vendor_price")?;
    Ok((protocol_fee, vendor_net))
}

/// Public self-routing catalog entry returned by `GET /v1/egress/providers`
/// and forwarded through `GET /v1/code/external-providers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderPublicCatalogEntry {
    pub provider_id: String,
    /// `"rest_api"` for 1P REST providers, `"mcp_tool"` for 3P paid MCP tools.
    pub kind: String,
    /// Canonical gateway route to invoke this provider (`"/v1/code/external-fetch"` or `"/v1/code/mcp-call"`).
    pub dispatch_endpoint: String,
    pub unit_cost_micro_usdc: u64,
    pub inline_402_eligible: bool,
    pub allowed_methods: Vec<String>,
    pub allowed_path_prefixes: Vec<String>,
    pub max_resp_bytes: usize,
    pub timeout_ms: u64,
    pub configured: bool,
    pub circuit_open: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub example_call: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor_payout_wallet: Option<String>,
}

fn default_max_redirects() -> usize {
    DEFAULT_MAX_REDIRECTS
}

fn default_max_concurrent() -> usize {
    DEFAULT_PROVIDER_MAX_CONCURRENT
}

/// How a server-side provider API key (`auth_env_var`) is injected onto outbound provider requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthInjection {
    /// Injects `Authorization: Bearer <secret>`.
    Bearer,
    /// Injects `<name>: <secret>` (e.g. `X-Subscription-Token` for Brave Search).
    Header { name: String },
}

/// Declarative specification for an external provider accessible via `mcp-external-egress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalToolSpec {
    pub provider_id: String,
    pub allowed_hosts: Vec<String>,
    pub base_url: String,
    /// Optional allowed relative path prefixes (when non-empty, caller `path` must start with one).
    #[serde(default)]
    pub allowed_path_prefixes: Vec<String>,
    pub allowed_methods: Vec<String>,
    /// Maximum request body size in bytes (clamped to `<= 64 KiB`).
    pub max_req_bytes: usize,
    /// Maximum response body size in bytes (clamped to `<= 1 MiB`).
    pub max_resp_bytes: usize,
    /// Fixed unit cost in micro-USDC (`1_000_000` = 1 USDC) enforced against caller `max_cost_micro_usdc`.
    pub unit_cost_micro_usdc: u64,
    /// Wall-clock timeout in milliseconds (clamped to `100..=30_000`).
    pub timeout_ms: u64,
    /// Optional server-side environment variable holding the provider API key.
    /// NEVER populated from caller headers or user JWTs.
    #[serde(default)]
    pub auth_env_var: Option<String>,
    /// When `true`, requests fail closed (`503 provider_not_configured`, `upstream_dispatched: false`)
    /// before any outbound network I/O if `auth_env_var` is unset or empty in `SecretStore`.
    #[serde(default)]
    pub auth_required: bool,
    /// Header injection strategy when `auth_env_var` is present (defaults to `AuthInjection::Bearer`).
    #[serde(default)]
    pub auth_injection: Option<AuthInjection>,
    /// Maximum validated redirect hops for this provider (clamped to `<= 5`).
    #[serde(default = "default_max_redirects")]
    pub max_redirects: usize,
    /// Per-provider concurrency bulkhead (default `8`, clamped to `1..=128`) so one slow or
    /// throttled provider can never starve other providers.
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: usize,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RegistryError {
    #[error("invalid provider_id {0:?}: must be 1..=64 chars of [a-z0-9_-]")]
    InvalidProviderId(String),
    #[error("duplicate provider_id {0:?}")]
    DuplicateProviderId(String),
    #[error("provider {provider_id:?} has invalid allowed_hosts: {reason}")]
    InvalidAllowedHosts { provider_id: String, reason: String },
    #[error("provider {provider_id:?} attempted to register forbidden internal host {host:?}")]
    ForbiddenInternalHost { provider_id: String, host: String },
    #[error("provider {provider_id:?} has invalid base_url {base_url:?}: {reason}")]
    InvalidBaseUrl {
        provider_id: String,
        base_url: String,
        reason: String,
    },
    #[error("provider {provider_id:?} has invalid allowed_methods: {reason}")]
    InvalidAllowedMethods { provider_id: String, reason: String },
    #[error("provider {provider_id:?} has invalid allowed_path_prefixes: {reason}")]
    InvalidPathPrefix { provider_id: String, reason: String },
    #[error("provider {provider_id:?} has invalid bounds: {reason}")]
    InvalidBounds { provider_id: String, reason: String },
    #[error("provider {provider_id:?} has invalid auth configuration: {reason}")]
    InvalidAuthConfig { provider_id: String, reason: String },
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PathBuildError {
    #[error("invalid relative path: {0}")]
    InvalidPath(String),
    #[error("path {0:?} is outside allowed prefixes for this provider")]
    DisallowedPathPrefix(String),
    #[error("too many query parameters (max {max})")]
    TooManyQueryParams { max: usize },
    #[error("constructed url blocked by egress policy: {0}")]
    PolicyBlocked(#[from] ExternalFetchError),
}

fn is_valid_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

fn is_valid_env_var_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| matches!(b, b'A'..=b'Z' | b'0'..=b'9' | b'_'))
        && !name.as_bytes()[0].is_ascii_digit()
}

fn contains_forbidden_percent_escape(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    for forbidden in [
        "%2e", "%2f", "%5c", "%40", "%00", "%0a", "%0d", "%3b", "%3f", "%23", "%25",
    ] {
        if lower.contains(forbidden) {
            return true;
        }
    }
    false
}

/// Strictly validate a caller-supplied relative path:
/// - Must start with `/`
/// - No `//`, `@`, `\`, `;`, `:`, `?`, `#`, whitespace, or control characters
/// - No `.` or `..` traversal segments and no percent-encoded traversal/separators/double-encoding
pub fn validate_relative_path(path: &str) -> Result<(), PathBuildError> {
    if path.is_empty() {
        return Err(PathBuildError::InvalidPath(
            "path must not be empty".to_string(),
        ));
    }
    if !path.starts_with('/') {
        return Err(PathBuildError::InvalidPath(
            "path must be relative and start with '/'".to_string(),
        ));
    }
    if path.len() > DEFAULT_MAX_URL_BYTES {
        return Err(PathBuildError::InvalidPath(format!(
            "path exceeds {DEFAULT_MAX_URL_BYTES} bytes"
        )));
    }
    if path.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(PathBuildError::InvalidPath(
            "path must not contain whitespace or control characters".to_string(),
        ));
    }
    if path.contains("//") {
        return Err(PathBuildError::InvalidPath(
            "path must not contain '//'".to_string(),
        ));
    }
    if path.contains('@') {
        return Err(PathBuildError::InvalidPath(
            "path must not contain '@'".to_string(),
        ));
    }
    if path.contains('\\') {
        return Err(PathBuildError::InvalidPath(
            "path must not contain '\\'".to_string(),
        ));
    }
    if path.contains(';') {
        return Err(PathBuildError::InvalidPath(
            "path must not contain ';'".to_string(),
        ));
    }
    if path.contains("://") || path.starts_with("/http:") || path.starts_with("/https:") {
        return Err(PathBuildError::InvalidPath(
            "path must not embed a URL scheme".to_string(),
        ));
    }
    if path.contains('?') || path.contains('#') {
        return Err(PathBuildError::InvalidPath(
            "path must not contain '?' or '#' (pass query parameters via the `query` object)"
                .to_string(),
        ));
    }
    if contains_forbidden_percent_escape(path) {
        return Err(PathBuildError::InvalidPath(
            "path contains forbidden percent-encoded control or traversal sequence".to_string(),
        ));
    }
    for seg in path.split('/') {
        if seg == "." || seg == ".." {
            return Err(PathBuildError::InvalidPath(
                "path must not contain '.' or '..' traversal segments".to_string(),
            ));
        }
    }
    Ok(())
}

fn sanitize_secret_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(['\r', '\n']) {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Server-side secret lookup table for provider API keys.
/// In production this reads from process environment (`std::env::var`); tests may pass
/// isolated overrides to avoid racing on process-global environment variables.
#[derive(Clone, Default)]
pub struct SecretStore {
    overrides: BTreeMap<String, String>,
    allow_process_env: bool,
}

impl std::fmt::Debug for SecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let keys: Vec<&str> = self.overrides.keys().map(String::as_str).collect();
        f.debug_struct("SecretStore")
            .field("override_keys", &keys)
            .field("allow_process_env", &self.allow_process_env)
            .finish()
    }
}

impl SecretStore {
    /// Production secret resolver backed by process environment variables.
    pub fn from_process_env() -> Self {
        Self {
            overrides: BTreeMap::new(),
            allow_process_env: true,
        }
    }

    /// Deterministic in-memory secret resolver (useful for isolated tests).
    pub fn from_map(overrides: BTreeMap<String, String>) -> Self {
        Self {
            overrides,
            allow_process_env: false,
        }
    }

    /// Resolve a server-side secret, trimming leading/trailing whitespace, `\r`, and `\n`.
    pub fn get(&self, env_var: &str) -> Option<String> {
        if let Some(val) = self.overrides.get(env_var) {
            return sanitize_secret_value(val);
        }
        if self.allow_process_env {
            return std::env::var(env_var)
                .ok()
                .and_then(|v| sanitize_secret_value(&v));
        }
        None
    }
}

/// Validated, immutable registered provider entry stored inside [`ProviderRegistry`].
#[derive(Debug, Clone)]
pub struct RegisteredProvider {
    pub spec: ExternalToolSpec,
    parsed_base_url: Url,
    #[cfg(test)]
    loopback_port_for_tests: Option<u16>,
}

impl RegisteredProvider {
    pub fn effective_max_req_bytes(&self) -> usize {
        self.spec.max_req_bytes.min(MAX_EGRESS_REQ_BYTES)
    }

    pub fn effective_max_resp_bytes(&self) -> usize {
        self.spec.max_resp_bytes.min(MAX_EGRESS_RESP_BYTES)
    }

    pub fn effective_timeout(&self) -> Duration {
        Duration::from_millis(self.spec.timeout_ms.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS))
    }

    pub fn effective_max_concurrent(&self) -> usize {
        self.spec
            .max_concurrent
            .clamp(MIN_PROVIDER_MAX_CONCURRENT, MAX_PROVIDER_MAX_CONCURRENT)
    }

    pub fn is_configured(&self, secrets: &SecretStore) -> bool {
        if !self.spec.auth_required {
            return true;
        }
        self.spec
            .auth_env_var
            .as_deref()
            .and_then(|var| secrets.get(var))
            .is_some()
    }

    pub fn to_public_catalog_entry(
        &self,
        secrets: &SecretStore,
        circuit_open: bool,
    ) -> ProviderPublicCatalogEntry {
        let example_call = match self.spec.provider_id.as_str() {
            "brave_search" => Some(serde_json::json!({
                "provider_id": "brave_search",
                "method": "GET",
                "path": "/res/v1/web/search",
                "query": { "q": "lean4 mathlib" },
                "max_cost_micro_usdc": self.spec.unit_cost_micro_usdc
            })),
            "tavily_search" => Some(serde_json::json!({
                "provider_id": "tavily_search",
                "method": "POST",
                "path": "/search",
                "body": { "query": "lean4 formal verification", "search_depth": "basic" },
                "max_cost_micro_usdc": self.spec.unit_cost_micro_usdc
            })),
            "coingecko_simple" => Some(serde_json::json!({
                "provider_id": "coingecko_simple",
                "method": "GET",
                "path": "/api/v3/simple/price",
                "query": { "ids": "solana", "vs_currencies": "usd" },
                "max_cost_micro_usdc": self.spec.unit_cost_micro_usdc
            })),
            "github_public_api" => Some(serde_json::json!({
                "provider_id": "github_public_api",
                "method": "GET",
                "path": "/repos/leanprover-community/mathlib4",
                "max_cost_micro_usdc": self.spec.unit_cost_micro_usdc
            })),
            "arxiv_api" => Some(serde_json::json!({
                "provider_id": "arxiv_api",
                "method": "GET",
                "path": "/api/query",
                "query": { "search_query": "all:lean4", "max_results": "3" },
                "max_cost_micro_usdc": self.spec.unit_cost_micro_usdc
            })),
            _ => None,
        };
        ProviderPublicCatalogEntry {
            provider_id: self.spec.provider_id.clone(),
            kind: "rest_api".to_string(),
            dispatch_endpoint: "/v1/code/external-fetch".to_string(),
            unit_cost_micro_usdc: self.spec.unit_cost_micro_usdc,
            inline_402_eligible: self.spec.unit_cost_micro_usdc >= INLINE_402_MIN_CALL_MICRO_USDC,
            allowed_methods: self.spec.allowed_methods.clone(),
            allowed_path_prefixes: self.spec.allowed_path_prefixes.clone(),
            max_resp_bytes: self.effective_max_resp_bytes(),
            timeout_ms: self.effective_timeout().as_millis() as u64,
            configured: self.is_configured(secrets),
            circuit_open,
            example_call,
            vendor_payout_wallet: None,
        }
    }

    pub fn allows_method(&self, method: &str) -> bool {
        let upper = method.trim().to_ascii_uppercase();
        self.spec.allowed_methods.iter().any(|m| m == &upper)
    }

    /// Return the lowercased HTTP header name reserved for server-side auth injection on this provider,
    /// if configured (either explicit `auth_injection` or default `authorization` when `auth_env_var` is set).
    pub fn auth_injection_header_name(&self) -> Option<String> {
        match &self.spec.auth_injection {
            Some(AuthInjection::Header { name }) => Some(name.trim().to_ascii_lowercase()),
            Some(AuthInjection::Bearer) => Some("authorization".to_string()),
            None if self.spec.auth_env_var.is_some() => Some("authorization".to_string()),
            None => None,
        }
    }

    /// Return active server-side secret values for this provider so outbound error/body
    /// reflections can be redacted before returning to callers.
    pub fn active_secret_values(&self, secrets: &SecretStore) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(ref env_var) = self.spec.auth_env_var {
            if let Some(secret_val) = secrets.get(env_var) {
                out.push(secret_val);
            }
        }
        out
    }

    /// Effective URL path prefixes combining any non-root `base_url` path with `spec.allowed_path_prefixes`.
    fn effective_allowed_url_path_prefixes(&self) -> Vec<String> {
        let base_path = self.parsed_base_url.path().trim_end_matches('/');
        self.spec
            .allowed_path_prefixes
            .iter()
            .map(|p| {
                if base_path.is_empty() {
                    p.clone()
                } else {
                    format!("{base_path}{p}")
                }
            })
            .collect()
    }

    /// Build the `ExternalProviderPolicy` for an outbound request to this provider,
    /// wiring allowed path prefixes onto every hop and injecting ONLY server-side secrets
    /// resolved from `spec.auth_env_var`.
    pub fn build_policy(&self, secrets: &SecretStore) -> ExternalProviderPolicy {
        let timeout = self.effective_timeout();
        let connect_timeout = Duration::from_secs(5).min(timeout);
        let mut policy = ExternalProviderPolicy::new(self.spec.allowed_hosts.clone())
            .with_allowed_path_prefixes(self.effective_allowed_url_path_prefixes())
            .with_max_request_bytes(self.effective_max_req_bytes())
            .with_max_response_bytes(self.effective_max_resp_bytes())
            .with_timeout(timeout)
            .with_connect_timeout(connect_timeout)
            .with_max_redirects(self.spec.max_redirects.min(MAX_EGRESS_REDIRECTS));

        #[cfg(test)]
        if let Some(port) = self.loopback_port_for_tests {
            policy = policy.with_allow_loopback_for_tests(port);
        }

        if let Some(ref env_var) = self.spec.auth_env_var {
            if let Some(secret_val) = secrets.get(env_var) {
                match self
                    .spec
                    .auth_injection
                    .as_ref()
                    .unwrap_or(&AuthInjection::Bearer)
                {
                    AuthInjection::Bearer => {
                        policy = policy
                            .with_injected_header("Authorization", format!("Bearer {secret_val}"));
                    }
                    AuthInjection::Header { name } => {
                        policy = policy.with_injected_header(name.clone(), secret_val);
                    }
                }
            }
        }
        policy
    }

    /// Construct a fully validated destination URL from this provider's registered `base_url`
    /// plus a strictly validated caller-supplied relative `path` and structured `query` map.
    ///
    /// Guarantees that the resulting URL:
    /// 1. Preserves the exact `(scheme, host, port)` of `spec.base_url` with zero userinfo
    /// 2. Matches `spec.allowed_path_prefixes` at segment boundaries when configured
    /// 3. Preserves exact canonical path with zero injected query/fragment prior to appending structured `query`
    /// 4. Re-passes `safe_http_fetch::validate_external_url` (internal-domain denylist + host & path allowlists)
    pub fn build_target_url(
        &self,
        path: &str,
        query: &BTreeMap<String, String>,
        policy: &ExternalProviderPolicy,
    ) -> Result<Url, PathBuildError> {
        validate_relative_path(path)?;
        if !self.spec.allowed_path_prefixes.is_empty()
            && !self
                .spec
                .allowed_path_prefixes
                .iter()
                .any(|prefix| path_matches_allowed_prefix(path, prefix))
        {
            return Err(PathBuildError::DisallowedPathPrefix(path.to_string()));
        }
        if query.len() > MAX_QUERY_PARAMS {
            return Err(PathBuildError::TooManyQueryParams {
                max: MAX_QUERY_PARAMS,
            });
        }

        let base_trimmed = self.parsed_base_url.as_str().trim_end_matches('/');
        let candidate = format!("{base_trimmed}{path}");
        let mut constructed =
            Url::parse(&candidate).map_err(|e| PathBuildError::InvalidPath(e.to_string()))?;

        // Post-construction origin lock: caller path must never alter scheme, host, port, or credentials.
        if constructed.scheme() != self.parsed_base_url.scheme()
            || constructed.host_str() != self.parsed_base_url.host_str()
            || constructed.port_or_known_default() != self.parsed_base_url.port_or_known_default()
            || !constructed.username().is_empty()
            || constructed.password().is_some()
        {
            return Err(PathBuildError::InvalidPath(
                "path attempted to escape provider base_url origin".to_string(),
            ));
        }

        // Post-parse path/query/fragment fidelity check BEFORE appending structured query params.
        let base_path = self.parsed_base_url.path().trim_end_matches('/');
        let expected_path = if base_path.is_empty() {
            path.to_string()
        } else {
            format!("{base_path}{path}")
        };
        if constructed.path() != expected_path
            || constructed.query().is_some()
            || constructed.fragment().is_some()
        {
            return Err(PathBuildError::InvalidPath(
                "constructed URL path, query, or fragment diverged from validated relative path"
                    .to_string(),
            ));
        }

        if !query.is_empty() {
            let mut pairs = constructed.query_pairs_mut();
            for (k, v) in query {
                if k.chars().any(|c| c.is_control()) || v.chars().any(|c| c.is_control()) {
                    return Err(PathBuildError::InvalidPath(
                        "query parameter contains control characters".to_string(),
                    ));
                }
                pairs.append_pair(k, v);
            }
        }

        // Re-verify constructed URL against internal-domain denylist + provider host/path allowlists.
        let _ = validate_external_url(constructed.as_str(), policy)?;
        Ok(constructed)
    }
}

/// Validated registry of declarative external tool providers.
#[derive(Debug, Clone)]
pub struct ProviderRegistry {
    providers: BTreeMap<String, RegisteredProvider>,
}

impl ProviderRegistry {
    /// Construct the default production provider registry (`brave_search`, `tavily_search`,
    /// `coingecko_simple`, `github_public_api`, `arxiv_api`).
    pub fn default_registry() -> Result<Self, RegistryError> {
        Self::from_specs(default_provider_specs())
    }

    /// Validate and register declarative provider specs.
    /// Fails closed if ANY spec tries to register an internal domain, non-HTTPS `base_url`,
    /// IP literal, or invalid bounds.
    pub fn from_specs(specs: Vec<ExternalToolSpec>) -> Result<Self, RegistryError> {
        Self::from_specs_internal(
            specs,
            #[cfg(test)]
            None,
        )
    }

    /// Test-only constructor enabling loopback mock HTTP providers on a specific ephemeral port,
    /// while still enforcing the internal-domain denylist and all other invariants.
    #[cfg(test)]
    pub fn from_specs_allow_loopback_for_tests(
        specs: Vec<ExternalToolSpec>,
        loopback_port: u16,
    ) -> Result<Self, RegistryError> {
        Self::from_specs_internal(specs, Some(loopback_port))
    }

    fn from_specs_internal(
        specs: Vec<ExternalToolSpec>,
        #[cfg(test)] loopback_port_for_tests: Option<u16>,
    ) -> Result<Self, RegistryError> {
        let mut providers = BTreeMap::new();
        for mut spec in specs {
            if !is_valid_provider_id(&spec.provider_id) {
                return Err(RegistryError::InvalidProviderId(spec.provider_id));
            }
            if providers.contains_key(&spec.provider_id) {
                return Err(RegistryError::DuplicateProviderId(spec.provider_id));
            }
            if spec.allowed_hosts.is_empty() {
                return Err(RegistryError::InvalidAllowedHosts {
                    provider_id: spec.provider_id,
                    reason: "allowed_hosts must not be empty".to_string(),
                });
            }

            // Validate every allowed_hosts entry against the internal-domain denylist.
            for host in &spec.allowed_hosts {
                if is_internal_domain_host(host) {
                    return Err(RegistryError::ForbiddenInternalHost {
                        provider_id: spec.provider_id,
                        host: host.clone(),
                    });
                }
                #[cfg(test)]
                let is_test_loopback = loopback_port_for_tests.is_some()
                    && host
                        .trim()
                        .parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback());
                #[cfg(not(test))]
                let is_test_loopback = false;

                if !is_test_loopback {
                    validate_allowed_host_pattern(host).map_err(|e| match e {
                        ExternalFetchError::SafeFetch(
                            safe_http_fetch::SafeFetchError::ForbiddenHost(h),
                        ) => RegistryError::ForbiddenInternalHost {
                            provider_id: spec.provider_id.clone(),
                            host: h,
                        },
                        other => RegistryError::InvalidAllowedHosts {
                            provider_id: spec.provider_id.clone(),
                            reason: other.to_string(),
                        },
                    })?;
                }
            }

            // Validate methods: non-empty, normalized uppercase, strictly GET or POST.
            if spec.allowed_methods.is_empty() {
                return Err(RegistryError::InvalidAllowedMethods {
                    provider_id: spec.provider_id,
                    reason: "allowed_methods must not be empty".to_string(),
                });
            }
            let mut normalized_methods = Vec::with_capacity(spec.allowed_methods.len());
            for method in &spec.allowed_methods {
                let upper = method.trim().to_ascii_uppercase();
                if upper != "GET" && upper != "POST" {
                    return Err(RegistryError::InvalidAllowedMethods {
                        provider_id: spec.provider_id,
                        reason: format!("unsupported method {method:?} (only GET/POST allowed)"),
                    });
                }
                if !normalized_methods.contains(&upper) {
                    normalized_methods.push(upper);
                }
            }
            spec.allowed_methods = normalized_methods;

            // Validate optional path prefixes.
            for prefix in &spec.allowed_path_prefixes {
                validate_relative_path(prefix).map_err(|e| RegistryError::InvalidPathPrefix {
                    provider_id: spec.provider_id.clone(),
                    reason: e.to_string(),
                })?;
            }

            // Enforce hard ceilings on request/response bytes and timeouts.
            if spec.max_resp_bytes == 0 {
                return Err(RegistryError::InvalidBounds {
                    provider_id: spec.provider_id,
                    reason: "max_resp_bytes must be > 0".to_string(),
                });
            }
            if spec.timeout_ms == 0 {
                return Err(RegistryError::InvalidBounds {
                    provider_id: spec.provider_id,
                    reason: "timeout_ms must be > 0".to_string(),
                });
            }
            if spec.max_concurrent == 0 {
                return Err(RegistryError::InvalidBounds {
                    provider_id: spec.provider_id,
                    reason: "max_concurrent must be > 0".to_string(),
                });
            }
            spec.max_req_bytes = spec.max_req_bytes.min(MAX_EGRESS_REQ_BYTES);
            spec.max_resp_bytes = spec.max_resp_bytes.min(MAX_EGRESS_RESP_BYTES);
            spec.timeout_ms = spec.timeout_ms.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS);
            spec.max_redirects = spec.max_redirects.min(MAX_EGRESS_REDIRECTS);
            spec.max_concurrent = spec
                .max_concurrent
                .clamp(MIN_PROVIDER_MAX_CONCURRENT, MAX_PROVIDER_MAX_CONCURRENT);

            // Validate auth_env_var and custom header name if configured.
            if spec.auth_required && spec.auth_env_var.is_none() {
                return Err(RegistryError::InvalidAuthConfig {
                    provider_id: spec.provider_id,
                    reason: "auth_required=true requires auth_env_var to be set".to_string(),
                });
            }
            if let Some(ref var_name) = spec.auth_env_var {
                if !is_valid_env_var_name(var_name) {
                    return Err(RegistryError::InvalidAuthConfig {
                        provider_id: spec.provider_id,
                        reason: format!("invalid auth_env_var {var_name:?}"),
                    });
                }
            }
            if let Some(AuthInjection::Header { ref name }) = spec.auth_injection {
                if name.trim().is_empty()
                    || name.contains(['\r', '\n'])
                    || http::header::HeaderName::from_bytes(name.trim().as_bytes()).is_err()
                {
                    return Err(RegistryError::InvalidAuthConfig {
                        provider_id: spec.provider_id,
                        reason: format!("invalid auth header name {name:?}"),
                    });
                }
            }

            // Parse and strictly validate `base_url` against ExternalProviderPolicy.
            let parsed_base =
                Url::parse(spec.base_url.trim()).map_err(|e| RegistryError::InvalidBaseUrl {
                    provider_id: spec.provider_id.clone(),
                    base_url: spec.base_url.clone(),
                    reason: e.to_string(),
                })?;
            if parsed_base.query().is_some() || parsed_base.fragment().is_some() {
                return Err(RegistryError::InvalidBaseUrl {
                    provider_id: spec.provider_id,
                    base_url: spec.base_url,
                    reason: "base_url must not include query string or fragment".to_string(),
                });
            }
            if let Some(host_str) = parsed_base.host_str() {
                if is_internal_domain_host(host_str) {
                    return Err(RegistryError::ForbiddenInternalHost {
                        provider_id: spec.provider_id,
                        host: host_str.to_string(),
                    });
                }
            }

            let validation_policy = ExternalProviderPolicy::new(spec.allowed_hosts.clone())
                .with_max_request_bytes(spec.max_req_bytes)
                .with_max_response_bytes(spec.max_resp_bytes)
                .with_timeout(Duration::from_millis(spec.timeout_ms))
                .with_max_redirects(spec.max_redirects);
            #[cfg(test)]
            let validation_policy = if let Some(port) = loopback_port_for_tests {
                validation_policy.with_allow_loopback_for_tests(port)
            } else {
                validation_policy
            };

            validate_external_url(parsed_base.as_str(), &validation_policy).map_err(
                |e| match e {
                    ExternalFetchError::SafeFetch(
                        safe_http_fetch::SafeFetchError::ForbiddenHost(h),
                    ) => RegistryError::ForbiddenInternalHost {
                        provider_id: spec.provider_id.clone(),
                        host: h,
                    },
                    other => RegistryError::InvalidBaseUrl {
                        provider_id: spec.provider_id.clone(),
                        base_url: spec.base_url.clone(),
                        reason: other.to_string(),
                    },
                },
            )?;

            let id = spec.provider_id.clone();
            providers.insert(
                id,
                RegisteredProvider {
                    spec,
                    parsed_base_url: parsed_base,
                    #[cfg(test)]
                    loopback_port_for_tests,
                },
            );
        }

        Ok(Self { providers })
    }

    pub fn get(&self, provider_id: &str) -> Option<&RegisteredProvider> {
        self.providers.get(provider_id)
    }

    pub fn provider_ids(&self) -> Vec<String> {
        self.providers.keys().cloned().collect()
    }
}

/// Maximum number of URLs accepted in a single Tavily `/extract` request (`P0-09`).
pub const MAX_TAVILY_EXTRACT_URLS: usize = 20;

/// Compute dynamic payload-aware micro-USDC cost for a validated egress call (`P0-09`).
///
/// For `tavily_search`, inspects the JSON POST payload so multi-URL `/extract` batches
/// and `advanced` depth modes cannot be under-billed below upstream COGS:
/// - `/extract`: `base * ceil(urls.len() / 5) * (2 if extract_depth == "advanced" else 1)`
///   (capped at `MAX_TAVILY_EXTRACT_URLS = 20`).
/// - `/search`: `base * (2 if search_depth == "advanced" else 1)`.
///
/// Rejects non-object bodies or non-JSON content types on `tavily_search` so callers
/// cannot smuggle expensive parameters past payload inspection.
pub fn compute_request_cost_micro_usdc(
    provider_id: &str,
    base_unit_cost_micro_usdc: u64,
    normalized_path: &str,
    body: Option<&serde_json::Value>,
    caller_content_type: Option<&str>,
) -> Result<u64, String> {
    if provider_id != "tavily_search" {
        return Ok(base_unit_cost_micro_usdc);
    }
    if let Some(ct) = caller_content_type {
        if !ct.to_ascii_lowercase().contains("json") {
            return Err("tavily_search requires application/json content-type".to_string());
        }
    }
    let Some(obj) = body.and_then(|v| v.as_object()) else {
        return Err("tavily_search requires a JSON object request body".to_string());
    };

    let is_extract = normalized_path == "/extract" || normalized_path.starts_with("/extract/");
    let is_search = normalized_path == "/search" || normalized_path.starts_with("/search/");

    if is_extract {
        let url_count: u64 = match obj.get("urls") {
            Some(serde_json::Value::Array(arr)) => {
                if arr.is_empty() {
                    return Err("tavily /extract requires a non-empty `urls` array".to_string());
                }
                if arr.len() > MAX_TAVILY_EXTRACT_URLS {
                    return Err(format!(
                        "tavily /extract supports at most {MAX_TAVILY_EXTRACT_URLS} urls per request (got {})",
                        arr.len()
                    ));
                }
                u64::try_from(arr.len()).unwrap_or(MAX_TAVILY_EXTRACT_URLS as u64)
            }
            Some(serde_json::Value::String(s)) if !s.trim().is_empty() => 1,
            _ => {
                return Err(format!(
                    "tavily /extract requires `urls` (non-empty string or array of 1..={MAX_TAVILY_EXTRACT_URLS} URLs)"
                ));
            }
        };
        let depth_mult: u64 = match obj.get("extract_depth") {
            None | Some(serde_json::Value::Null) => 1,
            Some(serde_json::Value::String(s)) if s.trim().eq_ignore_ascii_case("basic") => 1,
            Some(serde_json::Value::String(s)) if s.trim().eq_ignore_ascii_case("advanced") => 2,
            _ => {
                return Err(
                    "tavily /extract `extract_depth` must be \"basic\" or \"advanced\"".to_string(),
                );
            }
        };
        let batches = url_count.div_ceil(5).max(1);
        return Ok(base_unit_cost_micro_usdc
            .saturating_mul(batches)
            .saturating_mul(depth_mult));
    }

    if is_search {
        let auto_parameters: bool = match obj.get("auto_parameters") {
            None | Some(serde_json::Value::Null) => false,
            Some(serde_json::Value::Bool(b)) => *b,
            _ => {
                return Err("tavily /search `auto_parameters` must be a boolean".to_string());
            }
        };
        let (explicit_basic, depth_mult): (bool, u64) = match obj.get("search_depth") {
            None | Some(serde_json::Value::Null) => (false, 1),
            Some(serde_json::Value::String(s)) if s.trim().eq_ignore_ascii_case("basic") => {
                (true, 1)
            }
            Some(serde_json::Value::String(s)) if s.trim().eq_ignore_ascii_case("advanced") => {
                (false, 2)
            }
            _ => {
                return Err(
                    "tavily /search `search_depth` must be \"basic\" or \"advanced\"".to_string(),
                );
            }
        };
        let effective_depth_mult = if auto_parameters && !explicit_basic {
            2
        } else {
            depth_mult
        };
        return Ok(base_unit_cost_micro_usdc.saturating_mul(effective_depth_mult));
    }

    Ok(base_unit_cost_micro_usdc)
}

/// Default declarative external tool provider catalog.
pub fn default_provider_specs() -> Vec<ExternalToolSpec> {
    vec![
        ExternalToolSpec {
            provider_id: "brave_search".to_string(),
            allowed_hosts: vec!["api.search.brave.com".to_string()],
            base_url: "https://api.search.brave.com".to_string(),
            allowed_path_prefixes: vec!["/res/v1/".to_string()],
            allowed_methods: vec!["GET".to_string()],
            max_req_bytes: 0,
            max_resp_bytes: 262_144,
            // +50% positive margin over $0.005 Brave Search COGS (`P0-09`).
            unit_cost_micro_usdc: 7_500,
            timeout_ms: 10_000,
            auth_env_var: Some("BRAVE_SEARCH_API_KEY".to_string()),
            auth_required: true,
            auth_injection: Some(AuthInjection::Header {
                name: "X-Subscription-Token".to_string(),
            }),
            max_redirects: 0,
            max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
        },
        ExternalToolSpec {
            provider_id: "tavily_search".to_string(),
            allowed_hosts: vec!["api.tavily.com".to_string()],
            base_url: "https://api.tavily.com".to_string(),
            allowed_path_prefixes: vec!["/search".to_string(), "/extract".to_string()],
            allowed_methods: vec!["POST".to_string()],
            max_req_bytes: 16_384,
            max_resp_bytes: 262_144,
            // +50% positive margin over $0.008 Tavily basic credit COGS (`P0-09`).
            unit_cost_micro_usdc: 12_000,
            timeout_ms: 15_000,
            auth_env_var: Some("TAVILY_API_KEY".to_string()),
            auth_required: true,
            auth_injection: Some(AuthInjection::Bearer),
            max_redirects: 0,
            max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
        },
        ExternalToolSpec {
            provider_id: "coingecko_simple".to_string(),
            allowed_hosts: vec!["api.coingecko.com".to_string()],
            base_url: "https://api.coingecko.com".to_string(),
            allowed_path_prefixes: vec!["/api/v3/simple/".to_string()],
            allowed_methods: vec!["GET".to_string()],
            max_req_bytes: 0,
            max_resp_bytes: 131_072,
            unit_cost_micro_usdc: 1_000,
            timeout_ms: 10_000,
            auth_env_var: Some("COINGECKO_DEMO_API_KEY".to_string()),
            auth_required: false,
            auth_injection: Some(AuthInjection::Header {
                name: "x-cg-demo-api-key".to_string(),
            }),
            max_redirects: 0,
            max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
        },
        ExternalToolSpec {
            provider_id: "github_public_api".to_string(),
            allowed_hosts: vec!["api.github.com".to_string()],
            base_url: "https://api.github.com".to_string(),
            allowed_path_prefixes: vec![
                "/repos/".to_string(),
                "/search/".to_string(),
                "/users/".to_string(),
                "/gists/".to_string(),
            ],
            allowed_methods: vec!["GET".to_string()],
            max_req_bytes: 0,
            max_resp_bytes: 524_288,
            unit_cost_micro_usdc: 1_000,
            timeout_ms: 10_000,
            auth_env_var: Some("GITHUB_PUBLIC_API_TOKEN".to_string()),
            auth_required: false,
            auth_injection: Some(AuthInjection::Bearer),
            max_redirects: DEFAULT_MAX_REDIRECTS,
            max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
        },
        ExternalToolSpec {
            provider_id: "arxiv_api".to_string(),
            allowed_hosts: vec!["export.arxiv.org".to_string()],
            base_url: "https://export.arxiv.org".to_string(),
            allowed_path_prefixes: vec!["/api/".to_string()],
            allowed_methods: vec!["GET".to_string()],
            max_req_bytes: 0,
            max_resp_bytes: 524_288,
            unit_cost_micro_usdc: 500,
            timeout_ms: 15_000,
            auth_env_var: None,
            auth_required: false,
            auth_injection: None,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
        },
    ]
}
