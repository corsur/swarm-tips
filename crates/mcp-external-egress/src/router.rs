use crate::registry::{
    compute_request_cost_micro_usdc, PathBuildError, ProviderRegistry, SecretStore,
    MAX_EGRESS_RESP_BYTES,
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
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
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
/// Default maximum concurrent in-flight `/v1/egress/call` requests.
pub const DEFAULT_MAX_CONCURRENT_CALLS: usize = 32;
/// Lower bound for `EGRESS_MAX_CONCURRENT_CALLS`.
pub const MIN_CONCURRENT_CALLS: usize = 1;
/// Upper bound for `EGRESS_MAX_CONCURRENT_CALLS`.
pub const MAX_CONCURRENT_CALLS: usize = 128;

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

/// Shared Axum application state.
#[derive(Debug, Clone)]
pub struct EgressState {
    pub registry: Arc<ProviderRegistry>,
    pub secrets: Arc<SecretStore>,
    pub auth: EgressAuthConfig,
    pub concurrency: Arc<Semaphore>,
}

impl EgressState {
    pub fn new(registry: ProviderRegistry, secrets: SecretStore, auth: EgressAuthConfig) -> Self {
        Self {
            registry: Arc::new(registry),
            secrets: Arc::new(secrets),
            auth,
            concurrency: Arc::new(Semaphore::new(DEFAULT_MAX_CONCURRENT_CALLS)),
        }
    }

    pub fn with_max_concurrent_calls(mut self, max: usize) -> Self {
        let clamped = max.clamp(MIN_CONCURRENT_CALLS, MAX_CONCURRENT_CALLS);
        self.concurrency = Arc::new(Semaphore::new(clamped));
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
                None
            },
        }
    }
}

fn error_response(
    status: StatusCode,
    code: &'static str,
    message: impl Into<String>,
    retryable: bool,
) -> Response {
    (status, Json(ErrorEnvelope::new(code, message, retryable))).into_response()
}

fn error_response_with_dispatch(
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgressCallResponse {
    pub status: u16,
    /// Validated raw JSON payload (avoids `serde_json::Value` DOM inflation on large upstream JSON).
    /// Non-JSON upstream bodies are safely JSON-string-encoded so wire JSON stays 100% identical.
    pub body: Box<RawValue>,
    pub bytes_read: usize,
    pub actual_cost_micro_usdc: u64,
    pub latency_ms: u64,
    pub provider_id: String,
}

impl EgressCallResponse {
    /// Parse `self.body` into a `serde_json::Value` (convenience helper for callers/tests).
    pub fn body_as_value(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::from_str(self.body.get())
    }
}

/// Build the Axum router exposing `GET /health`, `GET /healthz`, and `POST /v1/egress/call`.
///
/// Middleware ordering on `/v1/egress/call`:
/// 1. `internal_auth_and_bulkhead_middleware` runs FIRST (rejects unauthenticated requests and
///    excess concurrency BEFORE `DefaultBodyLimit` or `Json<EgressCallRequest>` buffers the body).
/// 2. `DefaultBodyLimit::max(MAX_HTTP_ENVELOPE_BYTES)` bounds buffered envelope size.
/// 3. `egress_call_handler` executes provider policy validation and bounded outbound fetch.
pub fn build_router(state: EgressState) -> Router {
    let auth_and_bulkhead =
        axum::middleware::from_fn_with_state(state.clone(), internal_auth_and_bulkhead_middleware);
    Router::new()
        .route("/health", get(health_handler))
        .route("/healthz", get(health_handler))
        .route(
            "/v1/egress/call",
            post(egress_call_handler)
                .layer(DefaultBodyLimit::max(MAX_HTTP_ENVELOPE_BYTES))
                .layer(auth_and_bulkhead),
        )
        .with_state(state)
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

async fn internal_auth_and_bulkhead_middleware(
    State(state): State<EgressState>,
    request: Request,
    next: Next,
) -> Response {
    if let Some(auth_resp) = verify_internal_auth(&state.auth, request.headers()).await {
        return auth_resp;
    }
    let Ok(_permit) = Arc::clone(&state.concurrency).try_acquire_owned() else {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "overloaded",
            "egress proxy concurrency limit reached",
            true,
        );
    };
    next.run(request).await
}

fn redact_secrets_str(input: &str, secrets: &[String]) -> String {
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

fn redact_secrets_bytes(mut bytes: Vec<u8>, secrets: &[String]) -> Vec<u8> {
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
                    (StatusCode::GATEWAY_TIMEOUT, "upstream_timeout", msg, true)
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

async fn egress_call_handler(
    State(state): State<EgressState>,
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
            return map_external_fetch_error(err, false, None, &active_secrets);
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

    // 8. Execute bounded, fail-closed DNS-pinned outbound call via hardened safe-http-fetch.
    let started = Instant::now();
    let outbound_dispatched = AtomicBool::new(false);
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
            let dispatched = outbound_dispatched.load(Ordering::Acquire);
            let billed_cost = dispatched.then_some(effective_cost_micro_usdc);
            return map_external_fetch_error(err, dispatched, billed_cost, &active_secrets);
        }
    };

    let latency_ms = started.elapsed().as_millis() as u64;
    let bytes_read = resp.body.len();
    let redacted_body = redact_secrets_bytes(resp.body, &active_secrets);
    let body = bytes_to_raw_json_body(redacted_body);

    (
        StatusCode::OK,
        Json(EgressCallResponse {
            status: resp.status,
            body,
            bytes_read,
            actual_cost_micro_usdc: effective_cost_micro_usdc,
            latency_ms,
            provider_id: provider.spec.provider_id.clone(),
        }),
    )
        .into_response()
}
