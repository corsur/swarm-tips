use crate::mcp_bridge::{
    egress_mcp_call_handler, new_vendor_circuit_breakers, McpIdempotencyCache,
    SchemaValidatorCache, VendorBulkheadPool, DEFAULT_3P_VENDOR_MAX_CONCURRENT,
    MAX_VENDOR_BULKHEADS, SCHEMA_CACHE_MAX_ENTRIES,
};
use crate::registry::{
    compute_request_cost_micro_usdc, PathBuildError, ProviderPublicCatalogEntry, ProviderRegistry,
    SecretStore, MAX_EGRESS_RESP_BYTES, MAX_TIMEOUT_MS, MIN_TIMEOUT_MS,
};
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use jsonwebtoken::jwk::{AlgorithmParameters, JwkSet, KeyAlgorithm, PublicKeyUse};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use reqwest::Method;
use safe_http_fetch::reqwest_client::{read_response_bounded, safe_request_with_policy_tracked};
use safe_http_fetch::{is_forbidden_caller_header, ExternalFetchError, SafeFetchError};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::sync::{Mutex, RwLock, Semaphore};
use url::Url;

/// Maximum JSON request envelope accepted by `POST /v1/egress/call` (256 KiB).
/// Allows an oversized (> 64 KiB) nested `body` to parse cleanly and return a structured
/// `413 request_too_large` error while preventing unbounded JSON buffering.
pub const MAX_HTTP_ENVELOPE_BYTES: usize = 256 * 1024;
/// Maximum number of caller-supplied headers accepted on a single egress call.
pub const MAX_CALLER_HEADERS: usize = 32;
/// Service identifier returned in `/health`.
pub const SERVICE_NAME: &str = "mcp-external-egress";
/// Default User-Agent sent on outbound external provider calls.
pub const EGRESS_USER_AGENT: &str = "swarm-tips-mcp-external-egress/0.1";
/// Default Google OIDC JWKS certificate endpoint for Cloud Run IAM RS256 verification.
pub const GOOGLE_OIDC_JWKS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";
/// Default maximum concurrent in-flight `/v1/egress/call` requests when overridden globally.
pub const DEFAULT_MAX_CONCURRENT_CALLS: usize = 32;
/// Lower bound for `EGRESS_MAX_CONCURRENT_CALLS`.
pub const MIN_CONCURRENT_CALLS: usize = 1;
/// Upper bound for `EGRESS_MAX_CONCURRENT_CALLS`.
pub const MAX_CONCURRENT_CALLS: usize = 128;
/// Consecutive upstream failure threshold before opening a provider's circuit breaker (Track 1D Bug #1).
pub const CIRCUIT_BREAKER_FAILURE_THRESHOLD: u32 = 5;
/// Open duration for a tripped per-provider circuit breaker (`30s`).
pub const CIRCUIT_BREAKER_OPEN_DURATION: Duration = Duration::from_secs(30);
/// Maximum entries retained in the in-memory idempotency LRU/TTL cache (Track 1D Bug #2).
pub const IDEMPOTENCY_CACHE_MAX_ENTRIES: usize = 4_096;
/// TTL for cached idempotent responses (`5` minutes).
pub const IDEMPOTENCY_CACHE_TTL: Duration = Duration::from_secs(300);
/// Maximum accepted length of caller-supplied `idempotency_key` (bytes).
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 128;
/// Maximum accepted length of caller-supplied `caller_id` / `X-Egress-Caller` (bytes).
pub const MAX_CALLER_ID_BYTES: usize = 128;

const GOOGLE_OIDC_ISSUERS: &[&str] = &["https://accounts.google.com", "accounts.google.com"];
const JWKS_DEFAULT_TTL: Duration = Duration::from_secs(3600);
const JWKS_MIN_TTL: Duration = Duration::from_secs(60);
const JWKS_MIN_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const MAX_JWKS_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_OIDC_TOKEN_BYTES: usize = 16 * 1024;

/// Strict allowlist of caller-supplied HTTP headers permitted on `POST /v1/egress/call`.
/// Every other header (including any header colliding with provider auth injection) is rejected.
pub const ALLOWED_CALLER_HEADERS: &[&str] = &[
    "accept",
    "accept-language",
    "content-type",
    "if-none-match",
    "if-modified-since",
    "x-github-api-version",
];

#[derive(Default)]
struct JwksCacheState {
    keys: BTreeMap<String, DecodingKey>,
    last_fetched: Option<Instant>,
    expires_at: Option<Instant>,
}

#[derive(Debug, Deserialize)]
struct GoogleOidcClaims {
    iss: String,
    aud: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<bool>,
}

/// Cryptographic Google RS256 OIDC ID token verifier for `EgressAuthConfig::CloudRunIam`.
///
/// Verifies:
/// - JWT header `alg == RS256` and non-empty `kid`
/// - Cryptographic RS256 signature against cached Google JWKS (`https://www.googleapis.com/oauth2/v3/certs`)
///   with TTL caching and bounded single-flight refresh on unknown `kid`
/// - `iss` in `["https://accounts.google.com", "accounts.google.com"]`
/// - `aud == expected_audience` (exact single-string match)
/// - `exp` (and `nbf` when present) validity
/// - `email_verified == true` and `email == allowed_caller_sa`
#[derive(Clone)]
pub struct OidcVerifierConfig {
    pub expected_audience: String,
    pub allowed_caller_sa: String,
    pub jwks_url: String,
    cache_ttl: Duration,
    min_refresh_interval: Duration,
    cache: Arc<RwLock<JwksCacheState>>,
    refresh_lock: Arc<Mutex<()>>,
    static_keys: Option<Arc<BTreeMap<String, DecodingKey>>>,
    http_client: reqwest::Client,
}

impl fmt::Debug for OidcVerifierConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OidcVerifierConfig")
            .field("expected_audience", &self.expected_audience)
            .field("allowed_caller_sa", &self.allowed_caller_sa)
            .field("jwks_url", &self.jwks_url)
            .field("has_static_keys", &self.static_keys.is_some())
            .finish()
    }
}

fn build_jwks_http_client(https_only: bool) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .https_only(https_only)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| format!("failed to build OIDC JWKS HTTP client: {e}"))
}

fn is_loopback_jwks_url(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(v4)) => v4.is_loopback(),
        Some(url::Host::Ipv6(v6)) => v6.is_loopback(),
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

fn parse_cache_control_max_age(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let raw = headers.get(reqwest::header::CACHE_CONTROL)?.to_str().ok()?;
    for directive in raw.split(',') {
        let trimmed = directive.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim().eq_ignore_ascii_case("max-age") {
                if let Ok(secs) = v.trim().trim_matches('"').parse::<u64>() {
                    return Some(Duration::from_secs(secs).clamp(JWKS_MIN_TTL, JWKS_DEFAULT_TTL));
                }
            }
        }
    }
    None
}

impl OidcVerifierConfig {
    /// Production verifier pinned to Google's official OIDC JWKS endpoint.
    pub fn new(
        expected_audience: impl Into<String>,
        allowed_caller_sa: impl Into<String>,
    ) -> Result<Self, String> {
        Self::with_jwks_url(expected_audience, allowed_caller_sa, GOOGLE_OIDC_JWKS_URL)
    }

    /// Construct a verifier pointing at a custom JWKS URL (`https://`, or loopback `http://` for offline tests).
    pub fn with_jwks_url(
        expected_audience: impl Into<String>,
        allowed_caller_sa: impl Into<String>,
        jwks_url: impl Into<String>,
    ) -> Result<Self, String> {
        let aud = expected_audience.into().trim().to_string();
        if aud.is_empty() {
            return Err("EGRESS_OIDC_AUDIENCE must not be empty".to_string());
        }
        let sa = allowed_caller_sa.into().trim().to_string();
        if sa.is_empty() {
            return Err("EGRESS_ALLOWED_CALLER_SA must not be empty".to_string());
        }
        let jwks = jwks_url.into().trim().to_string();
        let parsed = Url::parse(&jwks).map_err(|e| format!("invalid JWKS URL {jwks:?}: {e}"))?;
        let https_only = if parsed.scheme() == "https" {
            true
        } else if parsed.scheme() == "http" && is_loopback_jwks_url(&parsed) {
            false
        } else {
            return Err(format!(
                "JWKS URL {jwks:?} must use https (or loopback http for tests)"
            ));
        };
        let http_client = build_jwks_http_client(https_only)?;
        Ok(Self {
            expected_audience: aud,
            allowed_caller_sa: sa,
            jwks_url: jwks,
            cache_ttl: JWKS_DEFAULT_TTL,
            min_refresh_interval: JWKS_MIN_REFRESH_INTERVAL,
            cache: Arc::new(RwLock::new(JwksCacheState::default())),
            refresh_lock: Arc::new(Mutex::new(())),
            static_keys: None,
            http_client,
        })
    }

    /// Offline verifier backed by an explicit static map of `kid -> DecodingKey` (zero network I/O).
    pub fn with_static_keys(
        expected_audience: impl Into<String>,
        allowed_caller_sa: impl Into<String>,
        keys: BTreeMap<String, DecodingKey>,
    ) -> Result<Self, String> {
        let aud = expected_audience.into().trim().to_string();
        if aud.is_empty() {
            return Err("EGRESS_OIDC_AUDIENCE must not be empty".to_string());
        }
        let sa = allowed_caller_sa.into().trim().to_string();
        if sa.is_empty() {
            return Err("EGRESS_ALLOWED_CALLER_SA must not be empty".to_string());
        }
        if keys.is_empty() {
            return Err("static OIDC keys map must not be empty".to_string());
        }
        let http_client = build_jwks_http_client(true)?;
        Ok(Self {
            expected_audience: aud,
            allowed_caller_sa: sa,
            jwks_url: GOOGLE_OIDC_JWKS_URL.to_string(),
            cache_ttl: JWKS_DEFAULT_TTL,
            min_refresh_interval: JWKS_MIN_REFRESH_INTERVAL,
            cache: Arc::new(RwLock::new(JwksCacheState::default())),
            refresh_lock: Arc::new(Mutex::new(())),
            static_keys: Some(Arc::new(keys)),
            http_client,
        })
    }

    /// Override the minimum interval between unknown-`kid` JWKS refreshes (primarily for tests).
    pub fn with_min_refresh_interval(mut self, interval: Duration) -> Self {
        self.min_refresh_interval = interval;
        self
    }

    async fn fetch_jwks_keys(&self) -> Result<(BTreeMap<String, DecodingKey>, Duration), String> {
        let resp = self
            .http_client
            .get(&self.jwks_url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(|e| format!("failed to fetch OIDC JWKS: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "OIDC JWKS endpoint returned HTTP {}",
                resp.status()
            ));
        }
        let ttl = parse_cache_control_max_age(resp.headers()).unwrap_or(self.cache_ttl);
        let safe_resp = read_response_bounded(resp, MAX_JWKS_RESPONSE_BYTES)
            .await
            .map_err(|e| format!("failed to read OIDC JWKS body: {e}"))?;
        let jwk_set: JwkSet = serde_json::from_slice(&safe_resp.body)
            .map_err(|e| format!("invalid OIDC JWKS JSON: {e}"))?;
        let mut keys = BTreeMap::new();
        for jwk in &jwk_set.keys {
            let Some(kid) = jwk
                .common
                .key_id
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
            else {
                continue;
            };
            if !matches!(
                jwk.common.public_key_use,
                None | Some(PublicKeyUse::Signature)
            ) {
                continue;
            }
            if !matches!(jwk.common.key_algorithm, None | Some(KeyAlgorithm::RS256)) {
                continue;
            }
            if !matches!(jwk.algorithm, AlgorithmParameters::RSA(_)) {
                continue;
            }
            if let Ok(decoding_key) = DecodingKey::from_jwk(jwk) {
                keys.insert(kid.to_string(), decoding_key);
            }
        }
        if keys.is_empty() {
            return Err("OIDC JWKS contained zero usable RS256 signing keys".to_string());
        }
        Ok((keys, ttl))
    }

    async fn resolve_key(&self, kid: &str) -> Result<DecodingKey, String> {
        if let Some(ref static_keys) = self.static_keys {
            return static_keys
                .get(kid)
                .cloned()
                .ok_or_else(|| "unknown OIDC signing key id".to_string());
        }

        // Fast read path when cache is still valid and contains `kid`.
        {
            let guard = self.cache.read().await;
            if guard.expires_at.is_some_and(|exp| Instant::now() < exp) {
                if let Some(key) = guard.keys.get(kid) {
                    return Ok(key.clone());
                }
            }
        }

        // Single-flight bounded refresh path (prevents unknown-kid JWKS amplification DoS).
        let _refresh_guard = self.refresh_lock.lock().await;
        {
            let guard = self.cache.read().await;
            let now = Instant::now();
            let cache_fresh = guard.expires_at.is_some_and(|exp| now < exp);
            if cache_fresh {
                if let Some(key) = guard.keys.get(kid) {
                    return Ok(key.clone());
                }
                if guard.last_fetched.is_some_and(|last| {
                    now.saturating_duration_since(last) < self.min_refresh_interval
                }) {
                    return Err("unknown OIDC signing key id (JWKS refresh throttled)".to_string());
                }
            }
        }

        let (keys, ttl) = self.fetch_jwks_keys().await?;
        let fetched_at = Instant::now();
        let matched = keys.get(kid).cloned();
        {
            let mut guard = self.cache.write().await;
            guard.keys = keys;
            guard.last_fetched = Some(fetched_at);
            guard.expires_at = Some(fetched_at + ttl);
        }
        matched.ok_or_else(|| "unknown OIDC signing key id".to_string())
    }

    /// Cryptographically verify a Google RS256 OIDC JWT against JWKS and expected claims.
    pub async fn verify_token(&self, token: &str) -> Result<(), String> {
        let _ = jsonwebtoken::crypto::aws_lc::DEFAULT_PROVIDER.install_default();
        if token.is_empty() || token.len() > MAX_OIDC_TOKEN_BYTES {
            return Err("invalid OIDC JWT size".to_string());
        }
        let header = jsonwebtoken::decode_header(token)
            .map_err(|_| "malformed OIDC JWT header".to_string())?;
        if header.alg != Algorithm::RS256 {
            return Err("OIDC JWT must use RS256".to_string());
        }
        let Some(kid) = header
            .kid
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
        else {
            return Err("OIDC JWT missing kid header".to_string());
        };
        let decoding_key = self.resolve_key(kid).await?;

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(GOOGLE_OIDC_ISSUERS);
        validation.set_audience(&[self.expected_audience.as_str()]);
        validation.set_required_spec_claims(&["exp", "iss", "aud"]);
        validation.validate_exp = true;
        validation.validate_aud = true;
        validation.validate_nbf = true;
        validation.leeway = 30;

        let token_data =
            jsonwebtoken::decode::<GoogleOidcClaims>(token, &decoding_key, &validation)
                .map_err(|_| "invalid OIDC JWT signature or claims".to_string())?;

        if !GOOGLE_OIDC_ISSUERS.contains(&token_data.claims.iss.as_str()) {
            return Err("OIDC JWT issuer mismatch".to_string());
        }
        if token_data.claims.aud != self.expected_audience {
            return Err("OIDC JWT audience mismatch".to_string());
        }
        if token_data.claims.email_verified != Some(true) {
            return Err("OIDC JWT email_verified must be true".to_string());
        }
        let caller_ok = token_data
            .claims
            .email
            .as_deref()
            .is_some_and(|e| e.trim().eq_ignore_ascii_case(&self.allowed_caller_sa));
        if !caller_ok {
            return Err("OIDC JWT caller service account not allowed".to_string());
        }
        Ok(())
    }
}

/// Internal service-to-service authentication policy for `POST /v1/egress/call`.
#[derive(Clone)]
pub enum EgressAuthConfig {
    /// Require SHA-256 constant-time match against `Authorization: Bearer <token>` or `X-Egress-Token: <token>`.
    BearerOrHeaderToken(String),
    /// Cloud Run IAM mode with real cryptographic Google RS256 OIDC JWT verification against
    /// cached Google JWKS (`iss`, `aud`, `exp`, `email_verified == true`, `email == allowed_caller_sa`).
    CloudRunIam(OidcVerifierConfig),
    /// Fail-closed default whenever no valid authentication configuration is present.
    FailClosed,
    /// Unauthenticated local dev / unit-test mode (requires explicit `EGRESS_ALLOW_INSECURE_NO_AUTH=1`
    /// outside Cloud Run AND a loopback-only bind address at startup).
    Disabled,
}

impl fmt::Debug for EgressAuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BearerOrHeaderToken(_) => {
                f.write_str("EgressAuthConfig::BearerOrHeaderToken(<redacted>)")
            }
            Self::CloudRunIam(cfg) => f
                .debug_tuple("EgressAuthConfig::CloudRunIam")
                .field(cfg)
                .finish(),
            Self::FailClosed => f.write_str("EgressAuthConfig::FailClosed"),
            Self::Disabled => f.write_str("EgressAuthConfig::Disabled"),
        }
    }
}

impl EgressAuthConfig {
    /// Resolve internal auth policy from process environment.
    ///
    /// **FAIL CLOSED BY DEFAULT EVERYWHERE** unless one of:
    /// 1. `EGRESS_INTERNAL_TOKEN` is non-empty -> `BearerOrHeaderToken(token)`
    /// 2. `EGRESS_AUTH_MODE=cloud_run_iam` with BOTH `EGRESS_OIDC_AUDIENCE` and
    ///    `EGRESS_ALLOWED_CALLER_SA` non-empty -> `CloudRunIam(OidcVerifierConfig)`
    /// 3. `EGRESS_ALLOW_INSECURE_NO_AUTH=1` (ONLY when `K_SERVICE` is unset; startup still
    ///    refuses non-loopback bind addresses!) -> `Disabled`
    pub fn from_env() -> Self {
        Self::from_env_lookup(|k| std::env::var(k).ok())
    }

    /// Pure deterministic env resolver for startup and unit testing without mutating global env.
    pub fn from_env_lookup<F>(get: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let non_empty = |key: &str| -> Option<String> {
            get(key)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };

        if let Some(tok) = non_empty("EGRESS_INTERNAL_TOKEN") {
            return Self::BearerOrHeaderToken(tok);
        }

        let auth_mode = non_empty("EGRESS_AUTH_MODE").map(|v| v.to_ascii_lowercase());
        if auth_mode.as_deref() == Some("cloud_run_iam") {
            let aud = non_empty("EGRESS_OIDC_AUDIENCE");
            let sa = non_empty("EGRESS_ALLOWED_CALLER_SA");
            match (aud, sa) {
                (Some(expected_aud), Some(allowed_sa)) => {
                    match OidcVerifierConfig::new(expected_aud, allowed_sa) {
                        Ok(cfg) => return Self::CloudRunIam(cfg),
                        Err(err) => {
                            tracing::error!(error = %err, "invalid cloud_run_iam OIDC verifier config; failing closed");
                            return Self::FailClosed;
                        }
                    }
                }
                _ => {
                    tracing::error!(
                        "EGRESS_AUTH_MODE=cloud_run_iam requires non-empty EGRESS_OIDC_AUDIENCE and EGRESS_ALLOWED_CALLER_SA; failing closed"
                    );
                    return Self::FailClosed;
                }
            }
        }

        let running_on_cloud_run = non_empty("K_SERVICE").is_some();
        let allow_insecure_no_auth =
            non_empty("EGRESS_ALLOW_INSECURE_NO_AUTH").as_deref() == Some("1");
        if !running_on_cloud_run && allow_insecure_no_auth {
            return Self::Disabled;
        }

        Self::FailClosed
    }
}

/// Resolve `EGRESS_MAX_CONCURRENT_CALLS` (default `32`, clamped to `1..=128`).
pub fn resolve_max_concurrent_calls_from(raw: Option<&str>) -> usize {
    raw.and_then(|v| v.trim().parse::<usize>().ok())
        .map(|n| n.clamp(MIN_CONCURRENT_CALLS, MAX_CONCURRENT_CALLS))
        .unwrap_or(DEFAULT_MAX_CONCURRENT_CALLS)
}

/// Read `EGRESS_MAX_CONCURRENT_CALLS` from process environment (default `32`, clamped to `1..=128`).
pub fn resolve_max_concurrent_calls() -> usize {
    let raw = std::env::var("EGRESS_MAX_CONCURRENT_CALLS").ok();
    resolve_max_concurrent_calls_from(raw.as_deref())
}

#[derive(Debug, Default)]
struct CircuitBreakerEntry {
    consecutive_failures: u32,
    open_until: Option<Instant>,
}

/// Per-provider consecutive-failure circuit breaker (`5` consecutive fails -> `30s` open)
/// protecting callers and upstream providers from failure cascades (Track 1D Bug #1).
#[derive(Debug)]
pub(crate) struct ProviderCircuitBreakers {
    failure_threshold: u32,
    open_duration: Duration,
    entries: std::sync::Mutex<BTreeMap<String, CircuitBreakerEntry>>,
}

impl ProviderCircuitBreakers {
    pub(crate) fn new(failure_threshold: u32, open_duration: Duration) -> Self {
        Self {
            failure_threshold: failure_threshold.max(1),
            open_duration,
            entries: std::sync::Mutex::new(BTreeMap::new()),
        }
    }

    pub(crate) fn check_allowed(&self, provider_id: &str) -> Result<(), Duration> {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = guard.get_mut(provider_id) else {
            return Ok(());
        };
        if let Some(until) = entry.open_until {
            let now = Instant::now();
            if now < until {
                return Err(until.saturating_duration_since(now));
            }
            // Open window elapsed: permit half-open probe; a failure re-opens immediately.
            entry.open_until = None;
        }
        Ok(())
    }

    pub(crate) fn is_open(&self, provider_id: &str) -> bool {
        let guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get(provider_id)
            .and_then(|e| e.open_until)
            .is_some_and(|until| Instant::now() < until)
    }

    pub(crate) fn record_failure(&self, provider_id: &str) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(provider_id.to_string()).or_default();
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        if entry.consecutive_failures >= self.failure_threshold {
            entry.open_until = Some(Instant::now() + self.open_duration);
        }
    }

    pub(crate) fn record_success(&self, provider_id: &str) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get_mut(provider_id) {
            entry.consecutive_failures = 0;
            entry.open_until = None;
        }
    }
}

#[derive(Debug, Clone)]
struct IdempotencyCacheEntry {
    request_hash: [u8; 32],
    status: u16,
    body_json: String,
    bytes_read: usize,
    provider_id: String,
    original_cost_micro_usdc: u64,
    inserted_at: Instant,
    last_accessed: Instant,
}

impl IdempotencyCacheEntry {
    fn to_replay_response(&self) -> EgressCallResponse {
        let body = RawValue::from_string(self.body_json.clone())
            .unwrap_or_else(|_| RawValue::NULL.to_owned());
        EgressCallResponse {
            status: self.status,
            body,
            bytes_read: self.bytes_read,
            actual_cost_micro_usdc: 0,
            original_cost_micro_usdc: Some(self.original_cost_micro_usdc),
            latency_ms: 0,
            provider_id: self.provider_id.clone(),
            idempotent_replay: true,
        }
    }
}

#[derive(Debug, Clone)]
enum IdempotencyInFlightOutcome {
    Completed(EgressCallResponse),
    Failed,
}

#[derive(Debug)]
enum IdempotencySlot {
    InFlight {
        leader_id: u64,
        request_hash: [u8; 32],
        rx: tokio::sync::watch::Receiver<Option<IdempotencyInFlightOutcome>>,
    },
    Completed(IdempotencyCacheEntry),
}

enum IdempotencyAcquire {
    Hit(EgressCallResponse),
    Conflict,
    InFlight(tokio::sync::watch::Receiver<Option<IdempotencyInFlightOutcome>>),
    Leader(IdempotencyLeaderGuard),
}

type IdempotencyKey = (String, String, String);

/// RAII guard for an in-flight idempotency leader slot.
/// Dropping without calling [`Self::complete`] removes the `InFlight` slot (only if the same
/// `leader_id` still occupies it) and broadcasts `Failed` so waiting followers never hang.
struct IdempotencyLeaderGuard {
    cache: Arc<IdempotencyCache>,
    key: IdempotencyKey,
    leader_id: u64,
    request_hash: [u8; 32],
    tx: Option<tokio::sync::watch::Sender<Option<IdempotencyInFlightOutcome>>>,
    completed: bool,
}

impl IdempotencyLeaderGuard {
    fn complete(
        mut self,
        status: u16,
        body_json: String,
        bytes_read: usize,
        original_cost_micro_usdc: u64,
    ) {
        self.completed = true;
        let tx = self.tx.take();
        let now = Instant::now();
        let entry = IdempotencyCacheEntry {
            request_hash: self.request_hash,
            status,
            body_json,
            bytes_read,
            provider_id: self.key.1.clone(),
            original_cost_micro_usdc,
            inserted_at: now,
            last_accessed: now,
        };
        let replay = entry.to_replay_response();
        {
            let mut guard = self.cache.entries.lock().unwrap_or_else(|e| e.into_inner());
            self.cache
                .evict_completed_if_full(&mut guard, &self.key, now);
            guard.insert(self.key.clone(), IdempotencySlot::Completed(entry));
        }
        if let Some(tx) = tx {
            let _ = tx.send(Some(IdempotencyInFlightOutcome::Completed(replay)));
        }
    }
}

impl Drop for IdempotencyLeaderGuard {
    fn drop(&mut self) {
        if !self.completed {
            {
                let mut guard = self.cache.entries.lock().unwrap_or_else(|e| e.into_inner());
                let is_same_leader = matches!(
                    guard.get(&self.key),
                    Some(IdempotencySlot::InFlight { leader_id, .. }) if *leader_id == self.leader_id
                );
                if is_same_leader {
                    guard.remove(&self.key);
                }
            }
            if let Some(tx) = self.tx.take() {
                let _ = tx.send(Some(IdempotencyInFlightOutcome::Failed));
            }
        }
    }
}

/// Bounded in-memory LRU/TTL idempotency cache with atomic in-flight coalescing,
/// keyed strictly by `(wallet_or_caller, provider_id, idempotency_key)` (Track 1D Bug #2).
#[derive(Debug)]
struct IdempotencyCache {
    max_entries: usize,
    ttl: Duration,
    next_leader_id: AtomicU64,
    entries: std::sync::Mutex<HashMap<IdempotencyKey, IdempotencySlot>>,
}

impl IdempotencyCache {
    fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            max_entries: max_entries.max(1),
            ttl,
            next_leader_id: AtomicU64::new(1),
            entries: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn evict_completed_if_full(
        &self,
        guard: &mut HashMap<IdempotencyKey, IdempotencySlot>,
        incoming_key: &IdempotencyKey,
        now: Instant,
    ) {
        if guard.len() >= self.max_entries && !guard.contains_key(incoming_key) {
            guard.retain(|_, slot| match slot {
                IdempotencySlot::Completed(e) => {
                    now.saturating_duration_since(e.inserted_at) < self.ttl
                }
                IdempotencySlot::InFlight { .. } => true,
            });
        }
        if guard.len() >= self.max_entries && !guard.contains_key(incoming_key) {
            if let Some(lru_key) = guard
                .iter()
                .filter_map(|(k, slot)| match slot {
                    IdempotencySlot::Completed(e) if k != incoming_key => {
                        Some((k, e.last_accessed))
                    }
                    _ => None,
                })
                .min_by_key(|(_, ts)| *ts)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&lru_key);
            }
        }
    }

    fn acquire(
        self: &Arc<Self>,
        caller: &str,
        provider_id: &str,
        idempotency_key: &str,
        request_hash: [u8; 32],
    ) -> IdempotencyAcquire {
        let key = (
            caller.to_string(),
            provider_id.to_string(),
            idempotency_key.to_string(),
        );
        let now = Instant::now();
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut expired = false;
        if let Some(slot) = guard.get_mut(&key) {
            match slot {
                IdempotencySlot::Completed(entry) => {
                    if now.saturating_duration_since(entry.inserted_at) >= self.ttl {
                        expired = true;
                    } else if entry.request_hash != request_hash {
                        return IdempotencyAcquire::Conflict;
                    } else {
                        entry.last_accessed = now;
                        return IdempotencyAcquire::Hit(entry.to_replay_response());
                    }
                }
                IdempotencySlot::InFlight {
                    request_hash: existing_hash,
                    rx,
                    ..
                } => {
                    if *existing_hash != request_hash {
                        return IdempotencyAcquire::Conflict;
                    }
                    return IdempotencyAcquire::InFlight(rx.clone());
                }
            }
        }
        if expired {
            guard.remove(&key);
        }

        self.evict_completed_if_full(&mut guard, &key, now);
        let leader_id = self.next_leader_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = tokio::sync::watch::channel(None);
        guard.insert(
            key.clone(),
            IdempotencySlot::InFlight {
                leader_id,
                request_hash,
                rx,
            },
        );
        IdempotencyAcquire::Leader(IdempotencyLeaderGuard {
            cache: Arc::clone(self),
            key,
            leader_id,
            request_hash,
            tx: Some(tx),
            completed: false,
        })
    }
}

fn build_provider_bulkheads(
    registry: &ProviderRegistry,
    override_max: Option<usize>,
) -> BTreeMap<String, Arc<Semaphore>> {
    let mut bulkheads = BTreeMap::new();
    for id in registry.provider_ids() {
        let cap = match override_max {
            Some(max) => max.clamp(MIN_CONCURRENT_CALLS, MAX_CONCURRENT_CALLS),
            None => registry
                .get(&id)
                .map(|p| p.effective_max_concurrent())
                .unwrap_or(crate::registry::DEFAULT_PROVIDER_MAX_CONCURRENT),
        };
        bulkheads.insert(id, Arc::new(Semaphore::new(cap)));
    }
    bulkheads
}

/// Shared Axum application state.
#[derive(Debug, Clone)]
pub struct EgressState {
    pub registry: Arc<ProviderRegistry>,
    pub secrets: Arc<SecretStore>,
    pub auth: EgressAuthConfig,
    /// Per-provider concurrency bulkheads (`Semaphore::new(spec.max_concurrent)`) so one slow
    /// or throttled provider can never starve other providers (Track 1D Bug #3).
    pub provider_bulkheads: Arc<BTreeMap<String, Arc<Semaphore>>>,
    pub(crate) circuit_breakers: Arc<ProviderCircuitBreakers>,
    idempotency_cache: Arc<IdempotencyCache>,
    /// Disjoint 4-slot per-vendor concurrency pool for 3P MCP tools (never shared with 1P).
    pub(crate) vendor_bulkheads: Arc<VendorBulkheadPool>,
    /// Disjoint 3-fault / 30s per-vendor circuit breaker for 3P MCP tools.
    pub(crate) vendor_circuit_breakers: Arc<ProviderCircuitBreakers>,
    /// Bounded LRU cache of offline-only JSON Schema validators for 3P input/output gates.
    pub(crate) schema_cache: Arc<SchemaValidatorCache>,
    /// Bounded 5-minute idempotency LRU cache for 3P MCP calls.
    pub(crate) mcp_idempotency_cache: Arc<McpIdempotencyCache>,
    #[cfg(test)]
    pub allow_loopback_3p_for_tests: bool,
}

impl EgressState {
    pub fn new(registry: ProviderRegistry, secrets: SecretStore, auth: EgressAuthConfig) -> Self {
        let provider_bulkheads = Arc::new(build_provider_bulkheads(&registry, None));
        Self {
            registry: Arc::new(registry),
            secrets: Arc::new(secrets),
            auth,
            provider_bulkheads,
            circuit_breakers: Arc::new(ProviderCircuitBreakers::new(
                CIRCUIT_BREAKER_FAILURE_THRESHOLD,
                CIRCUIT_BREAKER_OPEN_DURATION,
            )),
            idempotency_cache: Arc::new(IdempotencyCache::new(
                IDEMPOTENCY_CACHE_MAX_ENTRIES,
                IDEMPOTENCY_CACHE_TTL,
            )),
            vendor_bulkheads: Arc::new(VendorBulkheadPool::new(
                DEFAULT_3P_VENDOR_MAX_CONCURRENT,
                MAX_VENDOR_BULKHEADS,
            )),
            vendor_circuit_breakers: Arc::new(new_vendor_circuit_breakers()),
            schema_cache: Arc::new(SchemaValidatorCache::new(SCHEMA_CACHE_MAX_ENTRIES)),
            mcp_idempotency_cache: Arc::new(McpIdempotencyCache::new(
                IDEMPOTENCY_CACHE_MAX_ENTRIES,
                IDEMPOTENCY_CACHE_TTL,
            )),
            #[cfg(test)]
            allow_loopback_3p_for_tests: false,
        }
    }

    #[cfg(test)]
    pub fn with_loopback_3p_for_tests(mut self, allow: bool) -> Self {
        self.allow_loopback_3p_for_tests = allow;
        self
    }

    /// Override per-vendor 3P MCP concurrency cap (primarily for tests).
    pub fn with_vendor_max_concurrent(mut self, per_vendor_slots: usize) -> Self {
        self.vendor_bulkheads = Arc::new(VendorBulkheadPool::new(
            per_vendor_slots,
            MAX_VENDOR_BULKHEADS,
        ));
        self
    }

    /// Override 3P vendor circuit breaker thresholds (primarily for tests).
    pub fn with_vendor_circuit_breaker_config(
        mut self,
        failure_threshold: u32,
        open_duration: Duration,
    ) -> Self {
        self.vendor_circuit_breakers = Arc::new(ProviderCircuitBreakers::new(
            failure_threshold,
            open_duration,
        ));
        self
    }

    /// Override per-provider concurrency cap across all registered providers (clamped to `1..=128`).
    pub fn with_max_concurrent_calls(mut self, max: usize) -> Self {
        self.provider_bulkheads = Arc::new(build_provider_bulkheads(&self.registry, Some(max)));
        self
    }

    /// Return the isolated concurrency bulkhead semaphore for a registered provider.
    pub fn provider_bulkhead(&self, provider_id: &str) -> Option<Arc<Semaphore>> {
        self.provider_bulkheads.get(provider_id).cloned()
    }

    /// Override circuit breaker failure threshold and open duration (primarily for tests).
    pub fn with_circuit_breaker_config(
        mut self,
        failure_threshold: u32,
        open_duration: Duration,
    ) -> Self {
        self.circuit_breakers = Arc::new(ProviderCircuitBreakers::new(
            failure_threshold,
            open_duration,
        ));
        self
    }

    /// Override bounded idempotency LRU/TTL cache capacity and TTL (primarily for tests).
    pub fn with_idempotency_cache_config(mut self, max_entries: usize, ttl: Duration) -> Self {
        self.idempotency_cache = Arc::new(IdempotencyCache::new(max_entries, ttl));
        self
    }
}

/// Canonical Swarm JSON error envelope with outbound dispatch & billing attribution metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ErrorEnvelope {
    pub error: String,
    pub message: String,
    pub retryable: bool,
    #[serde(default)]
    pub upstream_dispatched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_cost_micro_usdc: Option<u64>,
}

impl ErrorEnvelope {
    pub fn new(error: impl Into<String>, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            error: error.into(),
            message: message.into(),
            retryable,
            upstream_dispatched: false,
            actual_cost_micro_usdc: None,
        }
    }

    pub fn with_dispatch(
        error: impl Into<String>,
        message: impl Into<String>,
        retryable: bool,
        upstream_dispatched: bool,
        actual_cost_micro_usdc: Option<u64>,
    ) -> Self {
        Self {
            error: error.into(),
            message: message.into(),
            retryable,
            upstream_dispatched,
            actual_cost_micro_usdc: if upstream_dispatched {
                actual_cost_micro_usdc
            } else {
                actual_cost_micro_usdc.filter(|&c| c == 0)
            },
        }
    }
}

pub(crate) fn error_response(
    status: StatusCode,
    code: &'static str,
    message: impl Into<String>,
    retryable: bool,
) -> Response {
    (status, Json(ErrorEnvelope::new(code, message, retryable))).into_response()
}

pub(crate) fn error_response_with_dispatch(
    status: StatusCode,
    code: &'static str,
    message: impl Into<String>,
    retryable: bool,
    upstream_dispatched: bool,
    actual_cost_micro_usdc: Option<u64>,
) -> Response {
    (
        status,
        Json(ErrorEnvelope::with_dispatch(
            code,
            message,
            retryable,
            upstream_dispatched,
            actual_cost_micro_usdc,
        )),
    )
        .into_response()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HealthResponse {
    pub status: String,
    pub service: String,
    pub providers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgressCallRequest {
    pub provider_id: String,
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    #[serde(default)]
    pub body: Option<serde_json::Value>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub max_cost_micro_usdc: Option<u64>,
    /// Optional caller-requested response byte ceiling (clamped to `<= provider.max_resp_bytes`
    /// and `<= HARD_MAX_EXTERNAL_RESPONSE_BYTES`).
    #[serde(default)]
    pub max_response_bytes: Option<usize>,
    /// Optional caller-requested upstream timeout in milliseconds (clamped strictly downward
    /// to `<= provider.timeout_ms` and `>= MIN_TIMEOUT_MS`) so in-script calls finish before
    /// the caller's HTTP timeout.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// Optional idempotency key (`1..=128` chars) backed by a bounded 5-minute LRU/TTL cache
    /// scoped by `(caller, provider_id, idempotency_key)` preventing double-billing on retries.
    #[serde(default)]
    pub idempotency_key: Option<String>,
    /// Optional authenticated caller/wallet identifier used to scope idempotency cache entries.
    #[serde(default)]
    pub caller_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgressCallResponse {
    pub status: u16,
    /// Validated raw JSON payload (avoids `serde_json::Value` DOM inflation on large upstream JSON).
    /// Non-JSON upstream bodies are safely JSON-string-encoded so wire JSON stays 100% identical.
    pub body: Box<RawValue>,
    pub bytes_read: usize,
    pub actual_cost_micro_usdc: u64,
    /// Original billed provider cost cached on the leader execution (populated ONLY on
    /// `idempotent_replay: true` so gateway `#90-H2` recovery can settle unsettled replays).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_cost_micro_usdc: Option<u64>,
    pub latency_ms: u64,
    pub provider_id: String,
    /// `true` when returned from the bounded idempotency cache without re-dispatching upstream.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idempotent_replay: bool,
}

impl EgressCallResponse {
    /// Parse `self.body` into a `serde_json::Value` (convenience helper for callers/tests).
    pub fn body_as_value(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::from_str(self.body.get())
    }
}

/// Build the Axum router exposing `GET /health`, `GET /healthz`,
/// `GET /v1/egress/providers`, `POST /v1/egress/call`, and `POST /v1/egress/mcp-call`.
pub fn build_router(state: EgressState) -> Router {
    let auth_layer = axum::middleware::from_fn_with_state(state.clone(), internal_auth_middleware);
    Router::new()
        .route("/health", get(health_handler))
        .route("/healthz", get(health_handler))
        .route(
            "/v1/egress/providers",
            get(egress_providers_handler).layer(auth_layer.clone()),
        )
        .route(
            "/v1/egress/call",
            post(egress_call_handler)
                .layer(DefaultBodyLimit::max(MAX_HTTP_ENVELOPE_BYTES))
                .layer(auth_layer.clone()),
        )
        .route(
            "/v1/egress/mcp-call",
            post(egress_mcp_call_handler)
                .layer(DefaultBodyLimit::max(MAX_HTTP_ENVELOPE_BYTES))
                .layer(auth_layer),
        )
        .with_state(state)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EgressProvidersResponse {
    pub providers: Vec<ProviderPublicCatalogEntry>,
}

async fn egress_providers_handler(
    State(state): State<EgressState>,
) -> Json<EgressProvidersResponse> {
    let mut providers = Vec::new();
    for id in state.registry.provider_ids() {
        if let Some(p) = state.registry.get(&id) {
            let circuit_open = state.circuit_breakers.is_open(&id);
            providers.push(p.to_public_catalog_entry(&state.secrets, circuit_open));
        }
    }
    Json(EgressProvidersResponse { providers })
}

async fn health_handler(State(state): State<EgressState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        service: SERVICE_NAME.to_string(),
        providers: state.registry.provider_ids(),
    })
}

/// Constant-time comparison using SHA-256 digests so token byte length is never leaked via timing.
fn constant_time_eq_str(a: &str, b: &str) -> bool {
    let hash_a = Sha256::digest(a.as_bytes());
    let hash_b = Sha256::digest(b.as_bytes());
    hash_a[..].ct_eq(&hash_b[..]).into()
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let auth = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())?;
    let trimmed = auth.trim();
    let rest = trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))?;
    let tok = rest.trim();
    (!tok.is_empty()).then_some(tok)
}

fn extract_internal_token(headers: &HeaderMap) -> Option<&str> {
    if let Some(val) = headers.get("x-egress-token").and_then(|v| v.to_str().ok()) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    extract_bearer_token(headers)
}

async fn verify_internal_auth(auth: &EgressAuthConfig, headers: &HeaderMap) -> Option<Response> {
    match auth {
        EgressAuthConfig::Disabled => None,
        EgressAuthConfig::CloudRunIam(verifier) => {
            let Some(token) = extract_bearer_token(headers) else {
                return Some(error_response(
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                    "missing Cloud Run IAM OIDC Bearer token",
                    false,
                ));
            };
            match verifier.verify_token(token).await {
                Ok(()) => None,
                Err(reason) => {
                    tracing::warn!(reason = %reason, "rejected Cloud Run IAM OIDC token");
                    Some(error_response(
                        StatusCode::UNAUTHORIZED,
                        "unauthorized",
                        "invalid Cloud Run IAM OIDC Bearer token",
                        false,
                    ))
                }
            }
        }
        EgressAuthConfig::FailClosed => Some(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "auth_misconfigured",
            "EGRESS_INTERNAL_TOKEN or EGRESS_AUTH_MODE=cloud_run_iam (with EGRESS_OIDC_AUDIENCE and EGRESS_ALLOWED_CALLER_SA) is required",
            false,
        )),
        EgressAuthConfig::BearerOrHeaderToken(expected) => {
            let Some(provided) = extract_internal_token(headers) else {
                return Some(error_response(
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                    "missing internal egress authentication token",
                    false,
                ));
            };
            if constant_time_eq_str(provided, expected) {
                None
            } else {
                Some(error_response(
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                    "invalid internal egress authentication token",
                    false,
                ))
            }
        }
    }
}

async fn internal_auth_middleware(
    State(state): State<EgressState>,
    request: Request,
    next: Next,
) -> Response {
    if let Some(auth_resp) = verify_internal_auth(&state.auth, request.headers()).await {
        return auth_resp;
    }
    next.run(request).await
}

pub(crate) fn redact_secrets_str(input: &str, secrets: &[String]) -> String {
    let mut out = input.to_string();
    for secret in secrets {
        if !secret.is_empty() && out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "[REDACTED]");
        }
    }
    out
}

fn replace_bytes_all(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Option<Vec<u8>> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    let mut out: Option<Vec<u8>> = None;
    let mut i = 0;
    let mut last_copy = 0;
    while i + needle.len() <= haystack.len() {
        if &haystack[i..i + needle.len()] == needle {
            let buf = out.get_or_insert_with(|| Vec::with_capacity(haystack.len()));
            buf.extend_from_slice(&haystack[last_copy..i]);
            buf.extend_from_slice(replacement);
            i += needle.len();
            last_copy = i;
        } else {
            i += 1;
        }
    }
    if let Some(mut buf) = out {
        buf.extend_from_slice(&haystack[last_copy..]);
        Some(buf)
    } else {
        None
    }
}

pub(crate) fn redact_secrets_bytes(mut bytes: Vec<u8>, secrets: &[String]) -> Vec<u8> {
    for secret in secrets {
        if secret.is_empty() {
            continue;
        }
        if let Some(replaced) = replace_bytes_all(&bytes, secret.as_bytes(), b"[REDACTED]") {
            bytes = replaced;
        }
        if let Ok(json_quoted) = serde_json::to_string(secret) {
            if let Some(escaped) = json_quoted
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
            {
                if escaped != secret && !escaped.is_empty() {
                    if let Some(replaced) =
                        replace_bytes_all(&bytes, escaped.as_bytes(), b"[REDACTED]")
                    {
                        bytes = replaced;
                    }
                }
            }
        }
    }
    bytes
}

fn encode_str_as_raw_value(text: &str) -> Box<RawValue> {
    serde_json::to_string(text)
        .ok()
        .and_then(|json_str| RawValue::from_string(json_str).ok())
        .unwrap_or_else(|| RawValue::NULL.to_owned())
}

fn bytes_to_raw_json_body(bytes: Vec<u8>) -> Box<RawValue> {
    match String::from_utf8(bytes) {
        Ok(utf8) => {
            if let Ok(valid_raw) = serde_json::from_str::<&RawValue>(&utf8) {
                return valid_raw.to_owned();
            }
            encode_str_as_raw_value(&utf8)
        }
        Err(err) => {
            let lossy = String::from_utf8_lossy(err.as_bytes());
            encode_str_as_raw_value(&lossy)
        }
    }
}

fn map_external_fetch_error(
    err: ExternalFetchError,
    upstream_dispatched: bool,
    actual_cost_micro_usdc: Option<u64>,
    active_secrets: &[String],
    is_post: bool,
    has_idempotency_key: bool,
) -> Response {
    let (status, code, raw_msg, retryable) = match err {
        ExternalFetchError::RequestTooLarge { max } => (
            StatusCode::PAYLOAD_TOO_LARGE,
            "request_too_large",
            format!("request body exceeds maximum allowed {max} bytes"),
            false,
        ),
        ExternalFetchError::ForbiddenHeader(h) => (
            StatusCode::BAD_REQUEST,
            "forbidden_header",
            format!("caller header {h:?} is not permitted"),
            false,
        ),
        ExternalFetchError::InvalidHeader(msg) => {
            (StatusCode::BAD_REQUEST, "invalid_header", msg, false)
        }
        ExternalFetchError::MethodNotAllowed(m) => (
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            format!("HTTP method {m:?} is not allowed"),
            false,
        ),
        ExternalFetchError::HostNotAllowlisted(host) => (
            StatusCode::FORBIDDEN,
            "egress_blocked",
            format!("destination host {host:?} is not in provider allowlist"),
            false,
        ),
        ExternalFetchError::PathNotAllowlisted(path) => (
            StatusCode::FORBIDDEN,
            "disallowed_path",
            format!("destination path {path:?} is outside provider allowed_path_prefixes"),
            false,
        ),
        ExternalFetchError::InvalidPolicy(msg) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "invalid_policy",
            msg,
            false,
        ),
        ExternalFetchError::SafeFetch(sf) => match sf {
            SafeFetchError::ResponseTooLarge { max } => (
                StatusCode::BAD_GATEWAY,
                "response_too_large",
                format!("upstream response exceeded maximum allowed {max} bytes"),
                false,
            ),
            SafeFetchError::ForbiddenHost(_)
            | SafeFetchError::ForbiddenAddress(_)
            | SafeFetchError::NonHttpsScheme
            | SafeFetchError::IpLiteralDisallowed
            | SafeFetchError::DisallowedPort(_)
            | SafeFetchError::EmbeddedCredentials => (
                StatusCode::FORBIDDEN,
                "egress_blocked",
                format!("outbound target blocked by SSRF policy: {sf}"),
                false,
            ),
            SafeFetchError::TooManyRedirects { .. }
            | SafeFetchError::InvalidRedirectLocation(_) => (
                StatusCode::BAD_GATEWAY,
                "redirect_blocked",
                format!("upstream redirect rejected: {sf}"),
                false,
            ),
            SafeFetchError::EmptyUrl
            | SafeFetchError::UrlTooLong { .. }
            | SafeFetchError::InvalidUrl(_)
            | SafeFetchError::MissingHost => (
                StatusCode::BAD_REQUEST,
                "invalid_url",
                sf.to_string(),
                false,
            ),
            SafeFetchError::DnsResolutionFailed(_) | SafeFetchError::EmptyDnsResolution => (
                StatusCode::BAD_GATEWAY,
                "upstream_dns_error",
                sf.to_string(),
                true,
            ),
            SafeFetchError::HttpClient(msg) => {
                let lower = msg.to_ascii_lowercase();
                let is_timeout = lower.contains("timeout")
                    || lower.contains("timed out")
                    || lower.contains("deadline");
                if is_timeout {
                    // Track 1D Bug #2: Dispatched POST timeouts may have already executed
                    // paid side effects upstream; never advertise `retryable = true` unless
                    // the caller supplied an `idempotency_key`.
                    let retryable = !(upstream_dispatched && is_post && !has_idempotency_key);
                    (
                        StatusCode::GATEWAY_TIMEOUT,
                        "upstream_timeout",
                        msg,
                        retryable,
                    )
                } else {
                    (StatusCode::BAD_GATEWAY, "upstream_error", msg, true)
                }
            }
        },
    };
    let redacted_msg = redact_secrets_str(&raw_msg, active_secrets);
    error_response_with_dispatch(
        status,
        code,
        redacted_msg,
        retryable,
        upstream_dispatched,
        actual_cost_micro_usdc,
    )
}

fn compute_idempotency_request_hash(
    method_upper: &str,
    target_url: &str,
    headers: &[(String, String)],
    body_bytes: Option<&[u8]>,
) -> [u8; 32] {
    let mut normalized_headers: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in headers {
        normalized_headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
    }
    let mut hasher = Sha256::new();
    hasher.update(method_upper.as_bytes());
    hasher.update(b"\n");
    hasher.update(target_url.as_bytes());
    hasher.update(b"\n");
    for (k, v) in &normalized_headers {
        hasher.update((k.len() as u64).to_be_bytes());
        hasher.update(k.as_bytes());
        hasher.update((v.len() as u64).to_be_bytes());
        hasher.update(v.as_bytes());
    }
    hasher.update(b"\n");
    if let Some(bytes) = body_bytes {
        hasher.update(bytes);
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn is_non_billed_upstream_status(status: u16) -> bool {
    matches!(status, 401 | 403 | 429) || (500..=599).contains(&status)
}

fn is_circuit_breaker_transport_error(err: &ExternalFetchError) -> bool {
    matches!(
        err,
        ExternalFetchError::SafeFetch(
            SafeFetchError::HttpClient(_)
                | SafeFetchError::DnsResolutionFailed(_)
                | SafeFetchError::EmptyDnsResolution
        )
    )
}

async fn egress_call_handler(
    State(state): State<EgressState>,
    headers: HeaderMap,
    payload: Result<Json<EgressCallRequest>, JsonRejection>,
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

    if req.max_response_bytes == Some(0) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "max_response_bytes must be > 0",
            false,
        );
    }
    if req.timeout_ms == Some(0) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "timeout_ms must be > 0",
            false,
        );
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

    // 1. Resolve declarative provider spec (never accepts arbitrary user URLs).
    let Some(provider) = state.registry.get(req.provider_id.trim()) else {
        return error_response(
            StatusCode::NOT_FOUND,
            "unknown_provider",
            format!("provider {:?} is not registered", req.provider_id),
            false,
        );
    };

    // 2. Validate HTTP method against provider's allowed_methods.
    let method_upper = req.method.trim().to_ascii_uppercase();
    if !provider.allows_method(&method_upper) {
        return error_response(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            format!(
                "method {:?} is not permitted for provider {:?}",
                req.method, provider.spec.provider_id
            ),
            false,
        );
    }
    let http_method = match method_upper.as_str() {
        "GET" => Method::GET,
        "POST" => Method::POST,
        _ => {
            return error_response(
                StatusCode::METHOD_NOT_ALLOWED,
                "method_not_allowed",
                format!("unsupported HTTP method {:?}", req.method),
                false,
            );
        }
    };

    // 3. Enforce max_cost_micro_usdc pre-check before any external network I/O.
    if let Some(max_cost) = req.max_cost_micro_usdc {
        if provider.spec.unit_cost_micro_usdc > max_cost {
            return error_response(
                StatusCode::PAYMENT_REQUIRED,
                "cost_limit_exceeded",
                format!(
                    "provider {:?} unit cost {} micro-USDC exceeds max_cost_micro_usdc {}",
                    provider.spec.provider_id, provider.spec.unit_cost_micro_usdc, max_cost
                ),
                false,
            );
        }
    }

    // 4. Enforce strict caller header allowlist, reject case-insensitive duplicates, and
    //    reject any header colliding with provider auth injection or forbidden denylists.
    if req.headers.len() > MAX_CALLER_HEADERS {
        return error_response(
            StatusCode::BAD_REQUEST,
            "too_many_headers",
            format!("caller supplied more than {MAX_CALLER_HEADERS} headers"),
            false,
        );
    }
    let reserved_auth_header = provider.auth_injection_header_name();
    let mut seen_headers: HashSet<String> = HashSet::with_capacity(req.headers.len());
    let mut safe_caller_headers: Vec<(String, String)> = Vec::with_capacity(req.headers.len() + 1);
    let mut caller_content_type: Option<String> = None;

    for (raw_name, raw_value) in &req.headers {
        let name_trimmed = raw_name.trim();
        let lower = name_trimmed.to_ascii_lowercase();
        if raw_name.contains(['\r', '\n']) || raw_value.contains(['\r', '\n']) {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_header",
                "header name or value contains CR/LF characters",
                false,
            );
        }
        let collides_with_auth = reserved_auth_header.as_deref() == Some(lower.as_str());
        if is_forbidden_caller_header(name_trimmed)
            || collides_with_auth
            || !ALLOWED_CALLER_HEADERS.contains(&lower.as_str())
        {
            return error_response(
                StatusCode::BAD_REQUEST,
                "forbidden_header",
                format!("caller header {name_trimmed:?} is forbidden"),
                false,
            );
        }
        if !seen_headers.insert(lower.clone()) {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_header",
                format!("duplicate caller header {lower:?} is not allowed"),
                false,
            );
        }
        if http::header::HeaderName::from_bytes(name_trimmed.as_bytes()).is_err()
            || http::header::HeaderValue::from_str(raw_value.trim()).is_err()
        {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_header",
                format!("invalid HTTP header {name_trimmed:?}"),
                false,
            );
        }
        if lower == "content-type" {
            caller_content_type = Some(raw_value.trim().to_string());
        }
        safe_caller_headers.push((lower, raw_value.trim().to_string()));
    }

    // 5. Validate and serialize request body against provider's max_req_bytes (<= 64 KiB).
    let request_body_bytes: Option<Vec<u8>> = match (&http_method, &req.body) {
        (_, None) | (_, Some(serde_json::Value::Null)) => None,
        (m, Some(_)) if *m == Method::GET => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "body_not_allowed",
                "GET requests must not include a request body",
                false,
            );
        }
        (_, Some(val)) => {
            let bytes = match val {
                serde_json::Value::String(s)
                    if caller_content_type
                        .as_deref()
                        .is_some_and(|ct| !ct.to_ascii_lowercase().contains("json")) =>
                {
                    s.as_bytes().to_vec()
                }
                other => match serde_json::to_vec(other) {
                    Ok(v) => v,
                    Err(e) => {
                        return error_response(
                            StatusCode::BAD_REQUEST,
                            "invalid_body",
                            format!("failed to serialize request body: {e}"),
                            false,
                        );
                    }
                },
            };
            let max_req = provider.effective_max_req_bytes();
            if bytes.len() > max_req {
                return error_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "request_too_large",
                    format!(
                        "request body ({} bytes) exceeds provider limit of {max_req} bytes",
                        bytes.len()
                    ),
                    false,
                );
            }
            if caller_content_type.is_none() {
                safe_caller_headers
                    .push(("content-type".to_string(), "application/json".to_string()));
            }
            Some(bytes)
        }
    };

    // 6. Build ExternalProviderPolicy (with server-side secret + path prefixes + clamped response cap)
    //    and construct/re-verify target URL.
    let active_secrets = provider.active_secret_values(&state.secrets);
    let mut policy = provider.build_policy(&state.secrets);
    if let Some(requested_max) = req.max_response_bytes {
        let clamped = requested_max
            .min(provider.effective_max_resp_bytes())
            .min(MAX_EGRESS_RESP_BYTES);
        policy = policy.with_max_response_bytes(clamped);
    }
    if let Some(requested_timeout_ms) = req.timeout_ms {
        let provider_timeout_ms = provider
            .spec
            .timeout_ms
            .clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS);
        let clamped_ms = requested_timeout_ms
            .clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS)
            .min(provider_timeout_ms);
        let clamped_timeout = Duration::from_millis(clamped_ms);
        policy = policy
            .with_timeout(clamped_timeout)
            .with_connect_timeout(Duration::from_secs(5).min(clamped_timeout));
    }

    let target_url = match provider.build_target_url(&req.path, &req.query, &policy) {
        Ok(url) => url,
        Err(PathBuildError::InvalidPath(msg)) => {
            return error_response(StatusCode::BAD_REQUEST, "invalid_path", msg, false);
        }
        Err(PathBuildError::DisallowedPathPrefix(path)) => {
            return error_response(
                StatusCode::FORBIDDEN,
                "disallowed_path",
                format!(
                    "path {path:?} is not allowed for provider {:?}",
                    provider.spec.provider_id
                ),
                false,
            );
        }
        Err(PathBuildError::TooManyQueryParams { max }) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "too_many_query_params",
                format!("query exceeds maximum allowed {max} parameters"),
                false,
            );
        }
        Err(PathBuildError::PolicyBlocked(err)) => {
            return map_external_fetch_error(
                err,
                false,
                None,
                &active_secrets,
                http_method == Method::POST,
                idempotency_key.is_some(),
            );
        }
    };

    // 6b. Payload-aware dynamic cost computation (`P0-09`) BEFORE checking secrets or dispatching I/O.
    let effective_cost_micro_usdc = match compute_request_cost_micro_usdc(
        &provider.spec.provider_id,
        provider.spec.unit_cost_micro_usdc,
        target_url.path(),
        req.body.as_ref(),
        caller_content_type.as_deref(),
    ) {
        Ok(cost) => cost,
        Err(msg) => {
            return error_response(StatusCode::BAD_REQUEST, "invalid_body", msg, false);
        }
    };
    if let Some(max_cost) = req.max_cost_micro_usdc {
        if effective_cost_micro_usdc > max_cost {
            return error_response(
                StatusCode::PAYMENT_REQUIRED,
                "cost_limit_exceeded",
                format!(
                    "provider {:?} computed cost {} micro-USDC exceeds max_cost_micro_usdc {}",
                    provider.spec.provider_id, effective_cost_micro_usdc, max_cost
                ),
                false,
            );
        }
    }

    // 7. Fail closed BEFORE any outbound I/O if a provider requires an API key that is not provisioned.
    if provider.spec.auth_required {
        let secret_present = provider
            .spec
            .auth_env_var
            .as_deref()
            .and_then(|var| state.secrets.get(var))
            .is_some();
        if !secret_present {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "provider_not_configured",
                format!(
                    "provider {:?} is not configured on this deployment",
                    provider.spec.provider_id
                ),
                false,
            );
        }
    }

    // 7b. Idempotency cache & in-flight coalescing (Track 1D Bug #2 / Wave 3):
    //     atomically deduplicate concurrent identical requests BEFORE upstream dispatch so
    //     only one leader hits upstream and waiting followers receive a $0 idempotent replay.
    let request_hash = idempotency_key.as_ref().map(|_| {
        compute_idempotency_request_hash(
            &method_upper,
            target_url.as_str(),
            &safe_caller_headers,
            request_body_bytes.as_deref(),
        )
    });
    let mut idempotency_guard: Option<IdempotencyLeaderGuard> = None;
    if let (Some(ref idem_key), Some(hash)) = (&idempotency_key, request_hash) {
        match state.idempotency_cache.acquire(
            &caller_scope,
            &provider.spec.provider_id,
            idem_key,
            hash,
        ) {
            IdempotencyAcquire::Hit(cached) => {
                return (StatusCode::OK, Json(cached)).into_response();
            }
            IdempotencyAcquire::Conflict => {
                return error_response(
                    StatusCode::CONFLICT,
                    "idempotency_conflict",
                    "idempotency_key was already used with a different request payload",
                    false,
                );
            }
            IdempotencyAcquire::InFlight(mut rx) => {
                let waited = rx
                    .wait_for(|v| v.is_some())
                    .await
                    .ok()
                    .and_then(|v| v.clone());
                let outcome = waited.or_else(|| rx.borrow().clone());
                return match outcome {
                    Some(IdempotencyInFlightOutcome::Completed(cached)) => {
                        (StatusCode::OK, Json(cached)).into_response()
                    }
                    Some(IdempotencyInFlightOutcome::Failed) | None => {
                        error_response_with_dispatch(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "idempotency_leader_failed",
                            "in-flight idempotent leader request did not complete; safe to retry",
                            true,
                            false,
                            Some(0),
                        )
                    }
                };
            }
            IdempotencyAcquire::Leader(guard) => {
                idempotency_guard = Some(guard);
            }
        }
    }

    // 7c. Per-provider consecutive-failure circuit breaker (Track 1D Bug #1):
    //     open after 5 consecutive failures for 30s -> fast 503 with $0 cost and no dispatch.
    if let Err(remaining) = state
        .circuit_breakers
        .check_allowed(&provider.spec.provider_id)
    {
        return error_response_with_dispatch(
            StatusCode::SERVICE_UNAVAILABLE,
            "provider_circuit_open",
            format!(
                "provider {:?} circuit breaker is open ({}s remaining)",
                provider.spec.provider_id,
                remaining.as_secs().max(1)
            ),
            true,
            false,
            Some(0),
        );
    }

    // 7d. Per-provider concurrency bulkhead (Track 1D Bug #3): isolate slow/throttled
    //     providers so one provider can never starve others.
    let Some(bulkhead) = state.provider_bulkhead(&provider.spec.provider_id) else {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "invalid_policy",
            "missing concurrency bulkhead for registered provider",
            false,
        );
    };
    let Ok(_provider_permit) = bulkhead.try_acquire_owned() else {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "overloaded",
            format!(
                "egress concurrency limit reached for provider {:?}",
                provider.spec.provider_id
            ),
            true,
        );
    };

    // 8. Execute bounded, fail-closed DNS-pinned outbound call via hardened safe-http-fetch.
    let started = Instant::now();
    let outbound_dispatched = AtomicBool::new(false);
    let is_post = http_method == Method::POST;
    let resp = match safe_request_with_policy_tracked(
        http_method,
        target_url.as_str(),
        &policy,
        &safe_caller_headers,
        request_body_bytes.as_deref(),
        Some(EGRESS_USER_AGENT),
        &outbound_dispatched,
    )
    .await
    {
        Ok(r) => r,
        Err(err) => {
            if is_circuit_breaker_transport_error(&err) {
                state
                    .circuit_breakers
                    .record_failure(&provider.spec.provider_id);
            }
            let dispatched = outbound_dispatched.load(Ordering::Acquire);
            let billed_cost = dispatched.then_some(effective_cost_micro_usdc);
            return map_external_fetch_error(
                err,
                dispatched,
                billed_cost,
                &active_secrets,
                is_post,
                idempotency_key.is_some(),
            );
        }
    };

    // 8b. Track 1D Bug #1: Upstream 401/403/429/5xx are NEVER billed (`actual_cost_micro_usdc: Some(0)`),
    //     return structured 429 (for upstream 429) or 502 (for 401/403/5xx), and increment the
    //     per-provider consecutive-failure circuit breaker.
    if is_non_billed_upstream_status(resp.status) {
        state
            .circuit_breakers
            .record_failure(&provider.spec.provider_id);
        let (out_status, code, retryable, msg) = if resp.status == 429 {
            (
                StatusCode::TOO_MANY_REQUESTS,
                "upstream_rate_limited",
                true,
                format!(
                    "upstream provider {:?} rate-limited request (HTTP 429)",
                    provider.spec.provider_id
                ),
            )
        } else if matches!(resp.status, 401 | 403) {
            (
                StatusCode::BAD_GATEWAY,
                "upstream_auth_error",
                false,
                format!(
                    "upstream provider {:?} rejected request with HTTP {}",
                    provider.spec.provider_id, resp.status
                ),
            )
        } else {
            (
                StatusCode::BAD_GATEWAY,
                "upstream_server_error",
                true,
                format!(
                    "upstream provider {:?} failed with HTTP {}",
                    provider.spec.provider_id, resp.status
                ),
            )
        };
        return error_response_with_dispatch(out_status, code, msg, retryable, true, Some(0));
    }

    state
        .circuit_breakers
        .record_success(&provider.spec.provider_id);

    let latency_ms = started.elapsed().as_millis() as u64;
    let bytes_read = resp.body.len();
    let redacted_body = redact_secrets_bytes(resp.body, &active_secrets);
    let body = bytes_to_raw_json_body(redacted_body);

    if let Some(guard) = idempotency_guard.take() {
        guard.complete(
            resp.status,
            body.get().to_string(),
            bytes_read,
            effective_cost_micro_usdc,
        );
    }

    (
        StatusCode::OK,
        Json(EgressCallResponse {
            status: resp.status,
            body,
            bytes_read,
            actual_cost_micro_usdc: effective_cost_micro_usdc,
            original_cost_micro_usdc: None,
            latency_ms,
            provider_id: provider.spec.provider_id.clone(),
            idempotent_replay: false,
        }),
    )
        .into_response()
}

#[cfg(test)]
mod router_hash_tests {
    use super::compute_idempotency_request_hash;

    #[test]
    fn compute_idempotency_request_hash_normalizes_header_case_and_whitespace() {
        let h_a = vec![
            ("Accept".to_string(), " application/json ".to_string()),
            ("X-Custom".to_string(), "v1".to_string()),
        ];
        let h_b = vec![
            ("x-custom".to_string(), " v1 ".to_string()),
            ("accept".to_string(), "application/json".to_string()),
        ];
        let h_diff = vec![
            ("accept".to_string(), "text/plain".to_string()),
            ("x-custom".to_string(), "v1".to_string()),
        ];

        let digest_a = compute_idempotency_request_hash(
            "POST",
            "https://api.example.com/search",
            &h_a,
            Some(br#"{"q":"lean"}"#),
        );
        let digest_b = compute_idempotency_request_hash(
            "POST",
            "https://api.example.com/search",
            &h_b,
            Some(br#"{"q":"lean"}"#),
        );
        let digest_diff = compute_idempotency_request_hash(
            "POST",
            "https://api.example.com/search",
            &h_diff,
            Some(br#"{"q":"lean"}"#),
        );

        assert_eq!(
            digest_a, digest_b,
            "case-differing and whitespace-padded headers must produce identical egress request hashes"
        );
        assert_ne!(
            digest_a, digest_diff,
            "distinct header values must diverge in egress request hash"
        );
    }
}
