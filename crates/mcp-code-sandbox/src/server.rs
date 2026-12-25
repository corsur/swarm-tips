//! Axum WebSocket server for `mcp-code-sandbox`.
//!
//! Exposes strictly:
//! - `GET /health` -> `200 OK { "status": "ok", "engine": "wasmtime-quickjs" }`
//! - `GET /v1/run`  -> WebSocket upgrade running one isolated script execution

use std::collections::BTreeMap;
use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use jsonwebtoken::jwk::{AlgorithmParameters, JwkSet, KeyAlgorithm, PublicKeyUse};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use tokio::sync::{mpsc, Mutex, RwLock, Semaphore};
use tracing::{debug, warn};
use url::Url;

use crate::engine::SandboxEngine;
use crate::protocol::{
    HealthResponse, SandboxToHostFrame, StartRequest, ToolResultFrame, MAX_WS_MESSAGE_BYTES,
};

/// Default concurrency bulkhead across simultaneous WebSocket runs on one pod.
pub const DEFAULT_MAX_CONCURRENT_RUNS: usize = 16;

/// Hard upper bound on simultaneous WebSocket runs on one pod (`P3-L2`).
pub const MAX_CONCURRENT_RUNS_CEILING: usize = 64;

/// Default Google OIDC JWKS certificate endpoint for Cloud Run IAM RS256 verification.
pub const GOOGLE_OIDC_JWKS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";

/// Handshake deadline waiting for the initial `Start` frame after WS upgrade.
const START_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Per-frame outbound WebSocket write timeout preventing slow-reader slot exhaustion (`P3-H4`).
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

const GOOGLE_OIDC_ISSUERS: &[&str] = &["https://accounts.google.com", "accounts.google.com"];
const MAX_OIDC_TOKEN_BYTES: usize = 16 * 1024;
const OIDC_CLOCK_SKEW_SECS: u64 = 30;
const JWKS_DEFAULT_TTL: Duration = Duration::from_secs(3600);
const JWKS_MIN_TTL: Duration = Duration::from_secs(60);
const JWKS_MIN_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const MAX_JWKS_RESPONSE_BYTES: usize = 64 * 1024;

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
    exp: u64,
    #[serde(default)]
    nbf: Option<u64>,
    #[serde(default)]
    iat: Option<u64>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<bool>,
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
        .map_err(|e| format!("failed to build sandbox OIDC JWKS HTTP client: {e}"))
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

async fn read_jwks_body_bounded(mut resp: reqwest::Response) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("failed to read OIDC JWKS body: {e}"))?
    {
        if buf.len().saturating_add(chunk.len()) > MAX_JWKS_RESPONSE_BYTES {
            return Err(format!(
                "OIDC JWKS response exceeded {MAX_JWKS_RESPONSE_BYTES} bytes"
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// Cryptographic Google RS256 OIDC ID token verifier for `SandboxAuthPolicy::CloudRunIam` (`P1-01`).
///
/// Always performs real cryptographic RS256 signature verification against either:
/// - Cached live Google JWKS (`https://www.googleapis.com/oauth2/v3/certs`, with TTL caching
///   and single-flight unknown-`kid` refresh throttling), OR
/// - Explicit offline static RS256 keys (`SANDBOX_OIDC_JWKS_JSON` / `with_static_keys`).
///
/// Enforces mandatory non-empty `expected_audience` and `allowed_caller_sa`, Google `iss`,
/// `exp`/`nbf`, and `email_verified == true`.
#[derive(Clone)]
pub struct SandboxOidcVerifier {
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

impl fmt::Debug for SandboxOidcVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SandboxOidcVerifier")
            .field("expected_audience", &self.expected_audience)
            .field("allowed_caller_sa", &self.allowed_caller_sa)
            .field("jwks_url", &self.jwks_url)
            .field("has_static_keys", &self.static_keys.is_some())
            .finish()
    }
}

impl SandboxOidcVerifier {
    /// Production verifier pinned to Google's official OIDC JWKS endpoint.
    pub fn new(
        expected_audience: impl Into<String>,
        allowed_caller_sa: impl Into<String>,
    ) -> Result<Self, String> {
        Self::with_jwks_url(expected_audience, allowed_caller_sa, GOOGLE_OIDC_JWKS_URL)
    }

    /// Construct a verifier pointing at a custom JWKS URL (`https://`, or loopback `http://` for tests).
    pub fn with_jwks_url(
        expected_audience: impl Into<String>,
        allowed_caller_sa: impl Into<String>,
        jwks_url: impl Into<String>,
    ) -> Result<Self, String> {
        let aud = expected_audience.into().trim().to_string();
        if aud.is_empty() {
            return Err("SANDBOX_OIDC_AUDIENCE must not be empty".to_string());
        }
        let sa = allowed_caller_sa.into().trim().to_string();
        if sa.is_empty() {
            return Err("SANDBOX_ALLOWED_CALLER_SA must not be empty".to_string());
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
            return Err("SANDBOX_OIDC_AUDIENCE must not be empty".to_string());
        }
        let sa = allowed_caller_sa.into().trim().to_string();
        if sa.is_empty() {
            return Err("SANDBOX_ALLOWED_CALLER_SA must not be empty".to_string());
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
        let body = read_jwks_body_bounded(resp).await?;
        let raw = std::str::from_utf8(&body)
            .map_err(|e| format!("invalid UTF-8 in OIDC JWKS response: {e}"))?;
        let keys = SandboxAuthPolicy::parse_jwks_json(raw).map_err(|e| e.to_string())?;
        Ok((keys, ttl))
    }

    async fn resolve_key(&self, kid: &str) -> Result<DecodingKey, String> {
        if let Some(ref static_keys) = self.static_keys {
            return static_keys
                .get(kid)
                .cloned()
                .ok_or_else(|| "OIDC JWT signed by unknown key id (kid)".to_string());
        }

        {
            let guard = self.cache.read().await;
            if guard.expires_at.is_some_and(|exp| Instant::now() < exp) {
                if let Some(key) = guard.keys.get(kid) {
                    return Ok(key.clone());
                }
            }
        }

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
        matched.ok_or_else(|| "OIDC JWT signed by unknown key id (kid)".to_string())
    }

    /// Cryptographically verify a Google RS256 OIDC JWT against JWKS and expected claims.
    pub async fn verify_token(&self, token: &str) -> Result<(), String> {
        let _ = jsonwebtoken::crypto::aws_lc::DEFAULT_PROVIDER.install_default();
        if token.is_empty() || token.len() > MAX_OIDC_TOKEN_BYTES {
            return Err("OIDC Bearer token exceeds maximum allowed size".to_string());
        }
        let header = jsonwebtoken::decode_header(token)
            .map_err(|_| "malformed Cloud Run IAM OIDC JWT header".to_string())?;
        if header.alg != Algorithm::RS256 {
            return Err("OIDC JWT must use RS256 algorithm".to_string());
        }
        let Some(kid) = header
            .kid
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
        else {
            return Err("OIDC JWT missing key id (kid)".to_string());
        };
        let key = self.resolve_key(kid).await?;

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(GOOGLE_OIDC_ISSUERS);
        validation.set_audience(&[self.expected_audience.as_str()]);
        validation.set_required_spec_claims(&["exp", "iss", "aud"]);
        validation.validate_exp = true;
        validation.validate_aud = true;
        validation.validate_nbf = true;
        validation.leeway = OIDC_CLOCK_SKEW_SECS;

        let token_data = jsonwebtoken::decode::<GoogleOidcClaims>(token, &key, &validation)
            .map_err(|_| "OIDC JWT signature or claims verification failed".to_string())?;

        if !GOOGLE_OIDC_ISSUERS.contains(&token_data.claims.iss.as_str()) {
            return Err("OIDC JWT issuer is not Google".to_string());
        }
        if token_data.claims.aud != self.expected_audience {
            return Err("OIDC JWT audience mismatch".to_string());
        }
        if token_data.claims.email_verified != Some(true) {
            return Err("OIDC JWT caller email is not verified".to_string());
        }
        let caller_ok = token_data
            .claims
            .email
            .as_deref()
            .is_some_and(|e| e.trim().eq_ignore_ascii_case(&self.allowed_caller_sa));
        if !caller_ok {
            return Err("OIDC JWT caller service account is not allowed".to_string());
        }
        Ok(())
    }
}

/// Authentication policy for `GET /v1/run` on `mcp-code-sandbox` (`P1-01`).
///
/// **FAIL CLOSED BY DEFAULT EVERYWHERE** (matching `mcp-external-egress`):
/// - `FailClosed` refuses startup in `validate_startup_config` and returns `503` if reached.
/// - `CloudRunIam(SandboxOidcVerifier)` enforces mandatory `expected_audience` +
///   `allowed_caller_sa` and full cryptographic RS256 JWT signature verification via live
///   Google JWKS fetch/cache (or explicit `SANDBOX_OIDC_JWKS_JSON` static keys). Use this
///   when the pod has outbound HTTPS access to Google's JWKS endpoint or mounted static keys.
/// - `CloudRunGfeZeroEgress` is for Cloud Run pods inside a deny-all-egress VPC
///   (`lean-sandbox-vpc`, `egress = "ALL_TRAFFIC"`, `private_ip_google_access = false`,
///   no Cloud NAT) where outbound HTTPS to `www.googleapis.com` is physically blocked.
///   Requires `K_SERVICE` at startup (refusing activation off Cloud Run), relies on Cloud
///   Run GFE's mandatory RS256 OIDC + authoritative `roles/run.invoker` gate at ingress,
///   and strictly validates JWS structure, `RS256` + `kid`, `iss`, `aud`, `email`,
///   `email_verified`, `exp`, `nbf`, and `iat` inside the container.
/// - `Ed25519Sig(ed25519_dalek::VerifyingKey)` (`SANDBOX_AUTH_POLICY=ed25519_sig`) verifies
///   offline Ed25519 request signatures (`X-Sandbox-Timestamp` + `X-Sandbox-Signature`) against
///   `SANDBOX_CALLER_ED25519_PUBKEY` with zero internet egress and zero private secrets inside
///   the sandbox (`P1-01`).
/// - `Disabled` is ONLY permitted outside Cloud Run (`K_SERVICE` unset) with explicit
///   `SANDBOX_ALLOW_INSECURE_NO_AUTH=1` AND a loopback-only bind address (`127.0.0.1` / `::1`).
#[derive(Clone, Debug, Default)]
pub enum SandboxAuthPolicy {
    /// Fail-closed default whenever no valid authentication configuration is present.
    #[default]
    FailClosed,
    /// Cloud Run IAM OIDC verification with cryptographic RS256 JWKS signature validation.
    CloudRunIam(SandboxOidcVerifier),
    /// Cloud Run GFE IAM RS256 verification paired with strict in-container OIDC claim checks
    /// for deny-all-egress VPC pods (`K_SERVICE` required at env resolution).
    CloudRunGfeZeroEgress {
        expected_audience: String,
        allowed_caller_sa: String,
    },
    /// Offline Ed25519 request-signature verification (zero egress, zero secrets in sandbox).
    Ed25519Sig(ed25519_dalek::VerifyingKey),
    /// Local loopback / unit-test mode only (no Bearer validation).
    Disabled,
}

fn extract_bearer_token(
    headers: &axum::http::HeaderMap,
) -> Result<&str, (StatusCode, &'static str, String)> {
    let raw_auth = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "missing Cloud Run IAM OIDC Bearer token".to_string(),
            )
        })?;
    raw_auth
        .strip_prefix("Bearer ")
        .or_else(|| raw_auth.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "missing Cloud Run IAM OIDC Bearer token".to_string(),
            )
        })
}

/// Strictly validate a Cloud Run GFE-forwarded Google RS256 OIDC token inside a zero-egress
/// VPC container where outbound HTTPS to Google's JWKS endpoint is physically blocked.
///
/// Cloud Run's GFE verifies the RS256 cryptographic signature and authoritative
/// `roles/run.invoker` IAM binding before the request can reach the container; this check
/// provides fail-closed defense-in-depth over JWS shape, header (`RS256` + non-empty `kid`),
/// Google `iss`, exact `aud`, `email_verified == true`, exact `allowed_caller_sa`, and
/// `exp`/`nbf`/`iat` clock bounds.
fn verify_gfe_forwarded_oidc_token(
    token: &str,
    expected_audience: &str,
    allowed_caller_sa: &str,
) -> Result<(), String> {
    if token.is_empty() || token.len() > MAX_OIDC_TOKEN_BYTES {
        return Err("OIDC Bearer token exceeds maximum allowed size".to_string());
    }
    let mut parts = token.split('.');
    let (Some(hdr_b64), Some(payload_b64), Some(sig_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("malformed Cloud Run IAM OIDC JWT compact structure".to_string());
    };
    if hdr_b64.is_empty()
        || payload_b64.is_empty()
        || sig_b64.len() < 16
        || !sig_b64
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("OIDC JWT missing valid signature segment".to_string());
    }

    let header = jsonwebtoken::decode_header(token)
        .map_err(|_| "malformed Cloud Run IAM OIDC JWT header".to_string())?;
    if header.alg != Algorithm::RS256 {
        return Err("OIDC JWT must use RS256 algorithm".to_string());
    }
    if header
        .kid
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .is_none()
    {
        return Err("OIDC JWT missing key id (kid)".to_string());
    }

    // GFE has already verified the RS256 signature at Cloud Run ingress; inside the
    // deny-all-egress VPC we decode claims without network JWKS fetches and validate
    // every identity and timestamp claim fail-closed.
    let token_data = jsonwebtoken::dangerous::insecure_decode::<GoogleOidcClaims>(token)
        .map_err(|_| "malformed Cloud Run IAM OIDC JWT claims".to_string())?;
    let claims = token_data.claims;

    if !GOOGLE_OIDC_ISSUERS.contains(&claims.iss.as_str()) {
        return Err("OIDC JWT issuer is not Google".to_string());
    }
    if claims.aud != expected_audience {
        return Err("OIDC JWT audience mismatch".to_string());
    }
    if claims.email_verified != Some(true) {
        return Err("OIDC JWT caller email is not verified".to_string());
    }
    let caller_ok = claims
        .email
        .as_deref()
        .is_some_and(|e| e.trim().eq_ignore_ascii_case(allowed_caller_sa));
    if !caller_ok {
        return Err("OIDC JWT caller service account is not allowed".to_string());
    }

    let now = jsonwebtoken::get_current_timestamp();
    if claims.exp.saturating_add(OIDC_CLOCK_SKEW_SECS) <= now {
        return Err("OIDC JWT has expired".to_string());
    }
    if let Some(nbf) = claims.nbf {
        if nbf > now.saturating_add(OIDC_CLOCK_SKEW_SECS) {
            return Err("OIDC JWT is not yet valid (nbf)".to_string());
        }
    }
    if let Some(iat) = claims.iat {
        if iat > now.saturating_add(OIDC_CLOCK_SKEW_SECS) {
            return Err("OIDC JWT issued-at (iat) is in the future".to_string());
        }
    }
    Ok(())
}

impl SandboxAuthPolicy {
    /// Parse static RS256 JWKS JSON into a `kid -> DecodingKey` map (zero network I/O).
    pub fn parse_jwks_json(raw: &str) -> anyhow::Result<BTreeMap<String, DecodingKey>> {
        let jwks: JwkSet = serde_json::from_str(raw)
            .map_err(|e| anyhow::anyhow!("invalid SANDBOX_OIDC_JWKS_JSON: {e}"))?;
        let mut keys = BTreeMap::new();
        for jwk in jwks.keys {
            if let Some(use_kind) = &jwk.common.public_key_use {
                if *use_kind != PublicKeyUse::Signature {
                    continue;
                }
            }
            if let Some(alg) = jwk.common.key_algorithm {
                if alg != KeyAlgorithm::RS256 {
                    continue;
                }
            }
            if !matches!(jwk.algorithm, AlgorithmParameters::RSA(_)) {
                continue;
            }
            let Some(kid) = jwk
                .common
                .key_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if let Ok(key) = DecodingKey::from_jwk(&jwk) {
                keys.insert(kid.to_string(), key);
            }
        }
        anyhow::ensure!(
            !keys.is_empty(),
            "SANDBOX_OIDC_JWKS_JSON contained zero usable RS256 signing keys"
        );
        Ok(keys)
    }

    /// Build a `CloudRunIam` policy backed by explicit offline static RS256 JWKS keys.
    pub fn cloud_run_iam_static(
        expected_audience: impl Into<String>,
        allowed_caller_sa: impl Into<String>,
        keys: BTreeMap<String, DecodingKey>,
    ) -> anyhow::Result<Self> {
        let verifier =
            SandboxOidcVerifier::with_static_keys(expected_audience, allowed_caller_sa, keys)
                .map_err(anyhow::Error::msg)?;
        Ok(Self::CloudRunIam(verifier))
    }

    /// Build a `CloudRunGfeZeroEgress` policy for Cloud Run pods inside a deny-all-egress VPC.
    pub fn cloud_run_gfe_zero_egress(
        expected_audience: impl Into<String>,
        allowed_caller_sa: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let aud = expected_audience.into().trim().to_string();
        anyhow::ensure!(!aud.is_empty(), "SANDBOX_OIDC_AUDIENCE must not be empty");
        let sa = allowed_caller_sa.into().trim().to_string();
        anyhow::ensure!(
            !sa.is_empty(),
            "SANDBOX_ALLOWED_CALLER_SA must not be empty"
        );
        Ok(Self::CloudRunGfeZeroEgress {
            expected_audience: aud,
            allowed_caller_sa: sa,
        })
    }

    /// Build an `Ed25519Sig` policy from a 32-byte hex or base64 public verifying key.
    pub fn ed25519_sig(raw_pubkey: &str) -> anyhow::Result<Self> {
        let vk =
            crate::auth::parse_ed25519_verifying_key(raw_pubkey).map_err(anyhow::Error::msg)?;
        Ok(Self::Ed25519Sig(vk))
    }

    /// Build an `Ed25519Sig` policy directly from a parsed verifying key.
    pub fn from_verifying_key(verifying_key: ed25519_dalek::VerifyingKey) -> Self {
        Self::Ed25519Sig(verifying_key)
    }

    /// Build `SandboxAuthPolicy` from standard Cloud Run env vars (`SANDBOX_AUTH_POLICY` /
    /// `SANDBOX_AUTH_MODE`, `SANDBOX_CALLER_ED25519_PUBKEY`, `SANDBOX_OIDC_AUDIENCE`,
    /// `SANDBOX_ALLOWED_CALLER_SA`, optional `SANDBOX_OIDC_JWKS_JSON` /
    /// `SANDBOX_OIDC_JWKS_URL`, `SANDBOX_ALLOW_INSECURE_NO_AUTH`, `K_SERVICE`).
    pub fn from_env() -> anyhow::Result<Self> {
        Ok(Self::from_env_lookup(|k| std::env::var(k).ok()))
    }

    /// Pure deterministic env resolver for startup and unit testing without mutating process env.
    pub fn from_env_lookup<F>(get: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let non_empty = |key: &str| -> Option<String> {
            get(key)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };

        let running_on_cloud_run = non_empty("K_SERVICE").is_some();
        let mode = non_empty("SANDBOX_AUTH_POLICY")
            .or_else(|| non_empty("SANDBOX_AUTH_MODE"))
            .map(|v| v.to_ascii_lowercase());
        if mode.as_deref() == Some("ed25519_sig") {
            let Some(raw_pubkey) = non_empty(crate::auth::ENV_SANDBOX_CALLER_ED25519_PUBKEY) else {
                tracing::error!(
                    "SANDBOX_AUTH_POLICY=ed25519_sig requires non-empty SANDBOX_CALLER_ED25519_PUBKEY; failing closed"
                );
                return Self::FailClosed;
            };
            return match crate::auth::parse_ed25519_verifying_key(&raw_pubkey) {
                Ok(vk) => Self::Ed25519Sig(vk),
                Err(err) => {
                    tracing::error!(
                        error = %err,
                        "invalid SANDBOX_CALLER_ED25519_PUBKEY; failing closed"
                    );
                    Self::FailClosed
                }
            };
        }
        if mode.as_deref() == Some("cloud_run_gfe_zero_egress") {
            if !running_on_cloud_run {
                tracing::error!(
                    "SANDBOX_AUTH_MODE=cloud_run_gfe_zero_egress requires K_SERVICE (Cloud Run GFE); failing closed"
                );
                return Self::FailClosed;
            }
            let Some(expected_audience) = non_empty("SANDBOX_OIDC_AUDIENCE") else {
                tracing::error!(
                    "SANDBOX_AUTH_MODE=cloud_run_gfe_zero_egress requires non-empty SANDBOX_OIDC_AUDIENCE; failing closed"
                );
                return Self::FailClosed;
            };
            let Some(allowed_caller_sa) = non_empty("SANDBOX_ALLOWED_CALLER_SA") else {
                tracing::error!(
                    "SANDBOX_AUTH_MODE=cloud_run_gfe_zero_egress requires non-empty SANDBOX_ALLOWED_CALLER_SA; failing closed"
                );
                return Self::FailClosed;
            };
            return Self::CloudRunGfeZeroEgress {
                expected_audience,
                allowed_caller_sa,
            };
        }

        if mode.as_deref() == Some("cloud_run_iam") {
            let Some(expected_audience) = non_empty("SANDBOX_OIDC_AUDIENCE") else {
                tracing::error!(
                    "SANDBOX_AUTH_MODE=cloud_run_iam requires non-empty SANDBOX_OIDC_AUDIENCE; failing closed"
                );
                return Self::FailClosed;
            };
            let Some(allowed_caller_sa) = non_empty("SANDBOX_ALLOWED_CALLER_SA") else {
                tracing::error!(
                    "SANDBOX_AUTH_MODE=cloud_run_iam requires non-empty SANDBOX_ALLOWED_CALLER_SA; failing closed"
                );
                return Self::FailClosed;
            };
            if let Some(raw_jwks) = non_empty("SANDBOX_OIDC_JWKS_JSON") {
                return match Self::parse_jwks_json(&raw_jwks).and_then(|keys| {
                    SandboxOidcVerifier::with_static_keys(
                        expected_audience,
                        allowed_caller_sa,
                        keys,
                    )
                    .map_err(anyhow::Error::msg)
                }) {
                    Ok(verifier) => Self::CloudRunIam(verifier),
                    Err(err) => {
                        tracing::error!(error = %err, "invalid SANDBOX_OIDC_JWKS_JSON; failing closed");
                        Self::FailClosed
                    }
                };
            }
            let verifier = if let Some(jwks_url) = non_empty("SANDBOX_OIDC_JWKS_URL") {
                SandboxOidcVerifier::with_jwks_url(expected_audience, allowed_caller_sa, jwks_url)
            } else {
                SandboxOidcVerifier::new(expected_audience, allowed_caller_sa)
            };
            return match verifier {
                Ok(v) => Self::CloudRunIam(v),
                Err(err) => {
                    tracing::error!(error = %err, "invalid cloud_run_iam OIDC verifier config; failing closed");
                    Self::FailClosed
                }
            };
        }

        let allow_insecure_no_auth =
            non_empty("SANDBOX_ALLOW_INSECURE_NO_AUTH").as_deref() == Some("1");
        let mode_allows_disabled = matches!(mode.as_deref(), None | Some("disabled"));
        if !running_on_cloud_run && allow_insecure_no_auth && mode_allows_disabled {
            return Self::Disabled;
        }

        Self::FailClosed
    }

    pub fn is_enforced(&self) -> bool {
        !matches!(self, Self::Disabled)
    }

    pub async fn verify_headers(
        &self,
        headers: &axum::http::HeaderMap,
    ) -> Result<(), (StatusCode, &'static str, String)> {
        let method = axum::http::Method::GET;
        let uri = axum::http::Uri::from_static("/v1/run");
        self.verify_request(&method, &uri, headers, &[]).await
    }

    /// Verify an incoming request (method, URI path+query, headers, and raw body bytes)
    /// against the configured authentication policy.
    pub async fn verify_request(
        &self,
        method: &axum::http::Method,
        uri: &axum::http::Uri,
        headers: &axum::http::HeaderMap,
        body: &[u8],
    ) -> Result<(), (StatusCode, &'static str, String)> {
        match self {
            Self::Disabled => Ok(()),
            Self::FailClosed => Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "auth_misconfigured",
                "SANDBOX_AUTH_POLICY=ed25519_sig (with SANDBOX_CALLER_ED25519_PUBKEY) or SANDBOX_AUTH_MODE=cloud_run_iam|cloud_run_gfe_zero_egress (with SANDBOX_OIDC_AUDIENCE and SANDBOX_ALLOWED_CALLER_SA) is required"
                    .to_string(),
            )),
            Self::CloudRunIam(verifier) => {
                let token = extract_bearer_token(headers)?;
                verifier
                    .verify_token(token)
                    .await
                    .map_err(|reason| (StatusCode::UNAUTHORIZED, "unauthorized", reason))
            }
            Self::CloudRunGfeZeroEgress {
                expected_audience,
                allowed_caller_sa,
            } => {
                let token = extract_bearer_token(headers)?;
                verify_gfe_forwarded_oidc_token(token, expected_audience, allowed_caller_sa)
                    .map_err(|reason| (StatusCode::UNAUTHORIZED, "unauthorized", reason))
            }
            Self::Ed25519Sig(verifying_key) => {
                if body.is_empty() {
                    if headers.contains_key(axum::http::header::TRANSFER_ENCODING) {
                        return Err((
                            StatusCode::UNAUTHORIZED,
                            "unauthorized",
                            "unexpected Transfer-Encoding on bodyless signed sandbox request"
                                .to_string(),
                        ));
                    }
                    if let Some(cl) = headers.get(axum::http::header::CONTENT_LENGTH) {
                        let parsed_len = cl
                            .to_str()
                            .ok()
                            .and_then(|s| s.trim().parse::<u64>().ok());
                        if parsed_len != Some(0) {
                            return Err((
                                StatusCode::UNAUTHORIZED,
                                "unauthorized",
                                "unexpected non-zero Content-Length on bodyless signed sandbox request"
                                    .to_string(),
                            ));
                        }
                    }
                }
                let path_and_query = uri
                    .path_and_query()
                    .map(|pq| pq.as_str())
                    .unwrap_or("/");
                crate::auth::verify_request_headers(
                    verifying_key,
                    method.as_str(),
                    path_and_query,
                    body,
                    headers,
                    crate::auth::current_unix_secs(),
                )
                .map_err(|reason| (StatusCode::UNAUTHORIZED, "unauthorized", reason))
            }
        }
    }
}

/// Validate startup authentication & bind-address invariants before opening a listening socket (`P1-01`).
///
/// - `FailClosed` ALWAYS refuses startup.
/// - `Disabled` (`SANDBOX_ALLOW_INSECURE_NO_AUTH=1`) is ONLY permitted on loopback bind addresses
///   (`127.0.0.1` / `::1`) and MUST refuse non-loopback addresses such as `0.0.0.0` or `[::]`.
pub fn validate_startup_config(
    auth: &SandboxAuthPolicy,
    bind_addr: SocketAddr,
) -> anyhow::Result<()> {
    match auth {
        SandboxAuthPolicy::FailClosed => anyhow::bail!(
            "refusing to start: SANDBOX_AUTH_POLICY=ed25519_sig (with SANDBOX_CALLER_ED25519_PUBKEY) or SANDBOX_AUTH_MODE=cloud_run_iam|cloud_run_gfe_zero_egress (with SANDBOX_OIDC_AUDIENCE and SANDBOX_ALLOWED_CALLER_SA) is required"
        ),
        SandboxAuthPolicy::Disabled if !bind_addr.ip().is_loopback() => anyhow::bail!(
            "refusing to start: SANDBOX_ALLOW_INSECURE_NO_AUTH=1 (Disabled auth) is only permitted on loopback bind addresses (127.0.0.1 / ::1), refusing to bind on {bind_addr}"
        ),
        SandboxAuthPolicy::Disabled
        | SandboxAuthPolicy::CloudRunIam(_)
        | SandboxAuthPolicy::CloudRunGfeZeroEgress { .. }
        | SandboxAuthPolicy::Ed25519Sig(_) => Ok(()),
    }
}

fn resolve_bind_addr() -> anyhow::Result<SocketAddr> {
    if let Ok(explicit) = std::env::var("SANDBOX_BIND_ADDR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return trimmed
                .parse::<SocketAddr>()
                .map_err(|e| anyhow::anyhow!("invalid SANDBOX_BIND_ADDR {trimmed:?}: {e}"));
        }
    }
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(8080);
    Ok(SocketAddr::from(([0, 0, 0, 0], port)))
}

#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<SandboxEngine>,
    pub run_slots: Arc<Semaphore>,
    pub server_ceilings: crate::protocol::SandboxRunLimits,
    /// Authentication policy enforced on `GET /v1/run` (`P1-01` fail-closed / cryptographic RS256 JWKS).
    pub auth_policy: SandboxAuthPolicy,
}

impl AppState {
    pub fn new(engine: Arc<SandboxEngine>, max_concurrent_runs: usize) -> Self {
        Self::with_ceilings(
            engine,
            max_concurrent_runs,
            crate::protocol::SandboxRunLimits::default(),
        )
    }

    pub fn with_ceilings(
        engine: Arc<SandboxEngine>,
        max_concurrent_runs: usize,
        ceilings: crate::protocol::SandboxRunLimits,
    ) -> Self {
        Self {
            engine,
            run_slots: Arc::new(Semaphore::new(
                max_concurrent_runs.clamp(1, MAX_CONCURRENT_RUNS_CEILING),
            )),
            server_ceilings: ceilings.clamp_to_hard_limits(),
            auth_policy: SandboxAuthPolicy::FailClosed,
        }
    }

    pub fn with_auth_policy(mut self, auth_policy: SandboxAuthPolicy) -> Self {
        self.auth_policy = auth_policy;
        self
    }
}

/// Build the Axum router (`GET /health`, `GET /healthz`, `GET /v1/run`).
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health_handler))
        .route("/healthz", get(health_handler))
        .route("/v1/run", get(ws_run_handler))
        .with_state(state)
}

async fn health_handler() -> Json<HealthResponse> {
    Json(HealthResponse::ok())
}

async fn ws_run_handler(
    State(state): State<AppState>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> impl IntoResponse {
    if let Err((status, code, reason)) = state
        .auth_policy
        .verify_request(&method, &uri, &headers, &[])
        .await
    {
        warn!(%status, code, reason = %reason, "rejected mcp-code-sandbox /v1/run caller");
        return (
            status,
            Json(serde_json::json!({
                "error": code,
                "message": reason,
                "retryable": false
            })),
        )
            .into_response();
    }

    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => return rejection.into_response(),
    };

    // Non-blocking fail-fast bulkhead so slow/flooding callers never OOM the pod.
    let Ok(permit) = state.run_slots.clone().try_acquire_owned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({
                "error": "sandbox_busy",
                "message": "all sandbox execution slots are currently busy",
                "retryable": true
            })),
        )
            .into_response();
    };

    ws.max_message_size(MAX_WS_MESSAGE_BYTES)
        .max_frame_size(MAX_WS_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            handle_ws_session(state.engine, state.server_ceilings, socket).await;
        })
        .into_response()
}

async fn handle_ws_session(
    engine: Arc<SandboxEngine>,
    server_ceilings: crate::protocol::SandboxRunLimits,
    socket: WebSocket,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();

    // Wait for initial `Start` JSON text frame.
    let first_msg = match tokio::time::timeout(START_HANDSHAKE_TIMEOUT, ws_rx.next()).await {
        Ok(Some(Ok(Message::Text(txt)))) => txt,
        Ok(Some(Ok(Message::Close(_)))) | Ok(None) => return,
        Ok(Some(Ok(_))) => {
            let done = SandboxToHostFrame::done_err(
                "invalid_start",
                "first WebSocket frame must be a JSON text Start message",
                0,
                0,
                0,
            );
            let _ = send_frame(&mut ws_tx, &done).await;
            return;
        }
        Ok(Some(Err(e))) => {
            debug!("ws read error during Start handshake: {e}");
            return;
        }
        Err(_) => {
            let done = SandboxToHostFrame::done_err(
                "start_timeout",
                "timed out waiting for Start frame",
                0,
                0,
                0,
            );
            let _ = send_frame(&mut ws_tx, &done).await;
            return;
        }
    };

    let mut start_req: StartRequest = match serde_json::from_str(&first_msg) {
        Ok(req) => req,
        Err(e) => {
            let done = SandboxToHostFrame::done_err(
                "invalid_start",
                format!("malformed Start JSON: {e}"),
                0,
                0,
                0,
            );
            let _ = send_frame(&mut ws_tx, &done).await;
            return;
        }
    };

    start_req.limits = start_req.limits.intersect_with(&server_ceilings);

    if let Some(op) = start_req.op.as_deref() {
        if op != "start" {
            let done = SandboxToHostFrame::done_err(
                "invalid_start",
                format!("unexpected first frame op '{op}'; expected 'start'"),
                0,
                0,
                0,
            );
            let _ = send_frame(&mut ws_tx, &done).await;
            return;
        }
    }

    let (tx_out, mut rx_out) = mpsc::channel::<SandboxToHostFrame>(16);
    let (tx_in, rx_in) = mpsc::channel::<ToolResultFrame>(16);
    let (disconnect_tx, mut disconnect_rx) = tokio::sync::oneshot::channel::<()>();

    // Outbound task: forward sandbox -> host `call_tool` / `done` frames with strict 2s write timeout (`P3-H4`).
    // Returns `ws_tx` instead of immediately sending Close & dropping the socket so Cloud Run GFE
    // finishes delivering the terminal `Done` frame over TLS before the backend TCP socket closes.
    let writer_task = tokio::spawn(async move {
        while let Some(frame) = rx_out.recv().await {
            if send_frame(&mut ws_tx, &frame).await.is_err() {
                return ws_tx;
            }
        }
        ws_tx
    });

    // Inbound task: forward host -> sandbox `tool_result` frames into engine channel,
    // and notify disconnect immediately so CPU-bound WASM cancels on client drop (`P3-H1`).
    let reader_task = tokio::spawn(async move {
        while let Some(item) = ws_rx.next().await {
            match item {
                Ok(Message::Text(txt)) => match serde_json::from_str::<ToolResultFrame>(&txt) {
                    Ok(res) if res.op == "tool_result" => {
                        if tx_in.send(res).await.is_err() {
                            break;
                        }
                    }
                    Ok(other) => {
                        warn!("ignoring unexpected host frame op '{}'", other.op);
                    }
                    Err(e) => {
                        debug!("ignoring malformed tool_result frame: {e}");
                    }
                },
                Ok(Message::Close(_)) | Err(_) => break,
                Ok(_) => {}
            }
        }
        let _ = disconnect_tx.send(());
    });

    // P3-H1: Race engine execution against WS disconnect so dropped clients immediately
    // cancel WASM execution (at next 100k-fuel async yield point) and release `_permit`.
    let maybe_done = tokio::select! {
        done = engine.execute(start_req, tx_out.clone(), rx_in) => Some(done),
        _ = &mut disconnect_rx => {
            debug!("client WebSocket disconnected; cancelling sandbox execution");
            None
        }
    };

    let client_still_connected = maybe_done.is_some();
    if let Some(done) = maybe_done {
        if let SandboxToHostFrame::Done {
            ok,
            ref error,
            fuel_consumed,
            elapsed_ms,
            tool_calls_made,
            ..
        } = done
        {
            tracing::info!(
                ok,
                error = error.as_deref().unwrap_or(""),
                fuel_consumed,
                elapsed_ms,
                tool_calls_made,
                "sandbox run completed"
            );
        }
        // P3-H4: Bound terminal Done send & writer drain to 2s so slow readers never pin slots.
        let _ = tokio::time::timeout(WS_WRITE_TIMEOUT, tx_out.send(done)).await;
    }
    drop(tx_out);

    let mut writer_task = writer_task;
    let maybe_ws_tx = match tokio::time::timeout(WS_WRITE_TIMEOUT, &mut writer_task).await {
        Ok(Ok(ws_tx)) => Some(ws_tx),
        Ok(Err(_)) => None,
        Err(_) => {
            writer_task.abort();
            None
        }
    };

    // Wait up to 1s for the host client (`combined-api`) to receive the terminal `Done` frame
    // and close its side (typically ~5ms). Dropping the backend TCP socket immediately after
    // writing `Done` causes Cloud Run's GFE/Envoy proxy to tear down the client TLS stream
    // without TLS `close_notify` before forwarding the final WebSocket frame.
    if client_still_connected {
        let client_closed = tokio::time::timeout(Duration::from_secs(1), &mut disconnect_rx).await;
        if client_closed.is_err() {
            if let Some(mut ws_tx) = maybe_ws_tx {
                let _ = tokio::time::timeout(
                    Duration::from_millis(500),
                    ws_tx.send(Message::Close(None)),
                )
                .await;
            }
        }
    }

    reader_task.abort();
}

async fn send_frame<S>(ws_tx: &mut S, frame: &SandboxToHostFrame) -> Result<(), String>
where
    S: SinkExt<Message, Error = axum::Error> + Unpin,
{
    let text = serde_json::to_string(frame).unwrap_or_else(|_| {
        r#"{"op":"done","ok":false,"error":"serialization_error","message":"failed to encode frame","fuel_consumed":0,"elapsed_ms":0,"tool_calls_made":0}"#.to_string()
    });
    match tokio::time::timeout(WS_WRITE_TIMEOUT, ws_tx.send(Message::Text(text.into()))).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(format!("ws send error: {e}")),
        Err(_) => Err("ws send timed out".to_string()),
    }
}

/// Boot and serve the Zero-IAM `mcp-code-sandbox` HTTP/WebSocket server using
/// standard Cloud Run / `infra/code-sandbox.tf` environment variables (`PORT`,
/// `SANDBOX_MAX_CONCURRENT_RUNS`, `SANDBOX_MAX_*`).
///
/// Does not initialize a global tracing subscriber so callers (such as
/// `coordination-app/backend/mcp-code-sandbox` using `gcp-logging`) can configure
/// their own structured logger prior to calling `run_server_from_env()`.
pub async fn run_server_from_env() -> anyhow::Result<()> {
    use anyhow::Context;
    use tracing::info;

    let auth_policy = SandboxAuthPolicy::from_env()?;
    let addr = resolve_bind_addr()?;
    validate_startup_config(&auth_policy, addr)?;
    let require_bearer = auth_policy.is_enforced();

    let max_concurrent_runs: usize = match std::env::var("SANDBOX_MAX_CONCURRENT_RUNS") {
        Ok(v) if !v.trim().is_empty() => match v.trim().parse::<usize>() {
            Ok(n) => n.clamp(1, MAX_CONCURRENT_RUNS_CEILING),
            Err(_) => {
                warn!("ignoring invalid SANDBOX_MAX_CONCURRENT_RUNS={v:?}; using default {DEFAULT_MAX_CONCURRENT_RUNS}");
                DEFAULT_MAX_CONCURRENT_RUNS
            }
        },
        _ => DEFAULT_MAX_CONCURRENT_RUNS,
    };

    let engine = SandboxEngine::new().context("failed to initialize SandboxEngine")?;
    let ceilings = crate::protocol::SandboxRunLimits::from_env();
    let state = AppState::with_ceilings(engine, max_concurrent_runs, ceilings.clone())
        .with_auth_policy(auth_policy);
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind {addr}"))?;

    info!(
        %addr,
        max_concurrent_runs,
        require_bearer,
        max_mem_bytes = ceilings.memory_limit_bytes,
        max_fuel = ceilings.fuel_limit,
        max_wall_ms = ceilings.wall_clock_ms,
        engine = crate::protocol::SANDBOX_ENGINE_ID,
        "mcp-code-sandbox listening"
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("axum server exited with error")?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}

#[cfg(test)]
mod auth_tests {
    use super::*;
    use axum::http::header::AUTHORIZATION;
    use axum::http::{HeaderMap, HeaderValue};
    use std::collections::HashMap;
    use swarm_testkit::oidc::{Rs256Key, TestOidcIdp};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn bearer_headers(token: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).expect("header"),
        );
        h
    }

    fn policy_from_pairs(pairs: &[(&str, &str)]) -> SandboxAuthPolicy {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        SandboxAuthPolicy::from_env_lookup(|k| map.get(k).cloned())
    }

    #[test]
    fn p1_01_from_env_fails_closed_on_cloud_run_unset_or_invalid_mode_and_refuses_non_loopback_disabled(
    ) {
        // 1. Empty env fails closed.
        assert!(matches!(
            policy_from_pairs(&[]),
            SandboxAuthPolicy::FailClosed
        ));

        // 2. K_SERVICE=1 with unset, invalid, or disabled mode ALWAYS fails closed,
        //    even when SANDBOX_ALLOW_INSECURE_NO_AUTH=1 is set!
        assert!(matches!(
            policy_from_pairs(&[("K_SERVICE", "mcp-code-sandbox")]),
            SandboxAuthPolicy::FailClosed
        ));
        assert!(matches!(
            policy_from_pairs(&[
                ("K_SERVICE", "mcp-code-sandbox"),
                ("SANDBOX_ALLOW_INSECURE_NO_AUTH", "1"),
            ]),
            SandboxAuthPolicy::FailClosed
        ));
        assert!(matches!(
            policy_from_pairs(&[
                ("K_SERVICE", "mcp-code-sandbox"),
                ("SANDBOX_AUTH_MODE", "bogus_mode"),
            ]),
            SandboxAuthPolicy::FailClosed
        ));

        // 3. Unknown SANDBOX_AUTH_MODE fails closed even off Cloud Run with insecure opt-in.
        assert!(matches!(
            policy_from_pairs(&[
                ("SANDBOX_AUTH_MODE", "unknown"),
                ("SANDBOX_ALLOW_INSECURE_NO_AUTH", "1"),
            ]),
            SandboxAuthPolicy::FailClosed
        ));

        // 4. cloud_run_iam missing audience or allowed_caller_sa fails closed.
        assert!(matches!(
            policy_from_pairs(&[
                ("SANDBOX_AUTH_MODE", "cloud_run_iam"),
                ("SANDBOX_OIDC_AUDIENCE", "https://sandbox.a.run.app"),
            ]),
            SandboxAuthPolicy::FailClosed
        ));
        assert!(matches!(
            policy_from_pairs(&[
                ("SANDBOX_AUTH_MODE", "cloud_run_iam"),
                (
                    "SANDBOX_ALLOWED_CALLER_SA",
                    "caller@proj.iam.gserviceaccount.com"
                ),
            ]),
            SandboxAuthPolicy::FailClosed
        ));
        assert!(matches!(
            policy_from_pairs(&[
                ("SANDBOX_AUTH_MODE", "cloud_run_iam"),
                ("SANDBOX_OIDC_AUDIENCE", "https://sandbox.a.run.app"),
                (
                    "SANDBOX_ALLOWED_CALLER_SA",
                    "caller@proj.iam.gserviceaccount.com"
                ),
            ]),
            SandboxAuthPolicy::CloudRunIam(_)
        ));

        // 5. Explicit insecure opt-in off Cloud Run yields Disabled ONLY for loopback bind addresses.
        let disabled = policy_from_pairs(&[("SANDBOX_ALLOW_INSECURE_NO_AUTH", "1")]);
        assert!(matches!(disabled, SandboxAuthPolicy::Disabled));
        assert!(validate_startup_config(&disabled, "127.0.0.1:8080".parse().unwrap()).is_ok());
        assert!(validate_startup_config(&disabled, "[::1]:8080".parse().unwrap()).is_ok());
        assert!(validate_startup_config(&disabled, "0.0.0.0:8080".parse().unwrap()).is_err());
        assert!(validate_startup_config(&disabled, "[::]:8080".parse().unwrap()).is_err());
        assert!(validate_startup_config(
            &SandboxAuthPolicy::FailClosed,
            "127.0.0.1:8080".parse().unwrap()
        )
        .is_err());
    }

    #[tokio::test]
    async fn cloud_run_iam_policy_enforces_rs256_jwt_claims_rotation_and_jwks_signature() {
        let idp = TestOidcIdp::new("sandbox-kid-1")
            .with_rotated_key("sandbox-kid-2")
            .await;
        let keys = SandboxAuthPolicy::parse_jwks_json(&idp.jwks_json()).expect("parse jwks");
        let aud = "https://mcp-code-sandbox-example.a.run.app";
        let sa = "backend@coordination-game-prod.iam.gserviceaccount.com";

        let crypto_policy = SandboxAuthPolicy::cloud_run_iam_static(aud, sa, keys).expect("policy");

        let valid_token = idp.mint_valid(aud, sa);
        assert!(crypto_policy
            .verify_headers(&bearer_headers(&valid_token))
            .await
            .is_ok());

        // Rotated secondary kid is also accepted by static JWKS.
        let rotated_token = idp.mint_with_secondary_key(aud, sa);
        assert!(crypto_policy
            .verify_headers(&bearer_headers(&rotated_token))
            .await
            .is_ok());

        // Missing Authorization header must fail closed.
        assert!(crypto_policy
            .verify_headers(&HeaderMap::new())
            .await
            .is_err());

        // Every fail-closed negative case (opaque "Bearer test", tampered sig, expired,
        // wrong aud, wrong iss, wrong SA, unverified email, unknown kid, HS256 downgrade)
        // MUST be rejected by cryptographic RS256 verification.
        for (case_name, bad_token) in idp.negative_cases(aud, sa) {
            assert!(
                crypto_policy
                    .verify_headers(&bearer_headers(&bad_token))
                    .await
                    .is_err(),
                "crypto_policy must reject negative OIDC case `{case_name}`"
            );
        }
    }

    #[tokio::test]
    async fn p1_01_live_jwks_fetch_caches_throttles_unknown_kid_and_rejects_forged_rs256_with_401()
    {
        let aud = "https://mcp-code-sandbox-live.a.run.app";
        let sa = "backend@coordination-game-prod.iam.gserviceaccount.com";
        let trusted_key = Rs256Key::generate("google-live-kid-1");
        let attacker_key = Rs256Key::generate("google-live-kid-1");

        let jwks_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/oauth2/v3/certs"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Cache-Control", "public, max-age=3600")
                    .set_body_json(serde_json::json!({ "keys": [trusted_key.jwk] })),
            )
            .expect(1)
            .mount(&jwks_server)
            .await;

        let verifier = SandboxOidcVerifier::with_jwks_url(
            aud,
            sa,
            format!("{}/oauth2/v3/certs", jwks_server.uri()),
        )
        .expect("verifier");
        let policy = SandboxAuthPolicy::CloudRunIam(verifier);

        let now = jsonwebtoken::get_current_timestamp();
        let sign_with = |key: &Rs256Key, kid: &str| {
            let mut hdr = jsonwebtoken::Header::new(Algorithm::RS256);
            hdr.kid = Some(kid.to_string());
            jsonwebtoken::encode(
                &hdr,
                &serde_json::json!({
                    "iss": "https://accounts.google.com",
                    "aud": aud,
                    "email": sa,
                    "email_verified": true,
                    "exp": now + 600
                }),
                &key.encoding_key,
            )
            .expect("sign jwt")
        };

        let valid = sign_with(&trusted_key, "google-live-kid-1");
        assert!(policy.verify_headers(&bearer_headers(&valid)).await.is_ok());

        // Unknown-kid burst is rejected AND throttled (expect(1) proves zero extra JWKS fetches!).
        let unknown_kid = sign_with(&trusted_key, "unknown-kid-999");
        for _ in 0..5 {
            assert!(policy
                .verify_headers(&bearer_headers(&unknown_kid))
                .await
                .is_err());
        }

        // Forged RS256 JWT with valid claims (iss/aud/email/exp/kid) signed by untrusted RSA key
        // MUST be rejected with HTTP 401 by the real Axum /v1/run handler!
        let forged = sign_with(&attacker_key, "google-live-kid-1");
        let engine = SandboxEngine::new().expect("engine");
        let state = AppState::new(engine, DEFAULT_MAX_CONCURRENT_RUNS).with_auth_policy(policy);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, build_router(state)).await;
        });

        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/v1/run"))
            .header("Authorization", format!("Bearer {forged}"))
            .send()
            .await
            .expect("GET /v1/run");
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let body: serde_json::Value = resp.json().await.expect("json");
        assert_eq!(body["error"], "unauthorized");

        handle.abort();
    }

    #[tokio::test]
    async fn cloud_run_gfe_zero_egress_requires_k_service_and_enforces_strict_oidc_claims() {
        let aud = "https://mcp-code-sandbox-zero-egress.a.run.app";
        let sa = "backend@coordination-game-prod.iam.gserviceaccount.com";

        // 1. Fails closed without K_SERVICE (cannot be enabled off Cloud Run GFE!).
        assert!(matches!(
            policy_from_pairs(&[
                ("SANDBOX_AUTH_MODE", "cloud_run_gfe_zero_egress"),
                ("SANDBOX_OIDC_AUDIENCE", aud),
                ("SANDBOX_ALLOWED_CALLER_SA", sa),
            ]),
            SandboxAuthPolicy::FailClosed
        ));

        // 2. Fails closed when aud or allowed_caller_sa is missing even with K_SERVICE.
        assert!(matches!(
            policy_from_pairs(&[
                ("K_SERVICE", "mcp-code-sandbox"),
                ("SANDBOX_AUTH_MODE", "cloud_run_gfe_zero_egress"),
                ("SANDBOX_OIDC_AUDIENCE", aud),
            ]),
            SandboxAuthPolicy::FailClosed
        ));
        assert!(matches!(
            policy_from_pairs(&[
                ("K_SERVICE", "mcp-code-sandbox"),
                ("SANDBOX_AUTH_MODE", "cloud_run_gfe_zero_egress"),
                ("SANDBOX_ALLOWED_CALLER_SA", sa),
            ]),
            SandboxAuthPolicy::FailClosed
        ));

        // 3. Resolves cleanly with K_SERVICE + aud + sa and passes 0.0.0.0 startup config check.
        let policy = policy_from_pairs(&[
            ("K_SERVICE", "mcp-code-sandbox"),
            ("SANDBOX_AUTH_MODE", "cloud_run_gfe_zero_egress"),
            ("SANDBOX_OIDC_AUDIENCE", aud),
            ("SANDBOX_ALLOWED_CALLER_SA", sa),
        ]);
        assert!(matches!(
            policy,
            SandboxAuthPolicy::CloudRunGfeZeroEgress { .. }
        ));
        assert!(policy.is_enforced());
        assert!(validate_startup_config(&policy, "0.0.0.0:8080".parse().unwrap()).is_ok());

        // 4. Accepts valid RS256 Google OIDC token with zero outbound network calls.
        let key = Rs256Key::generate("google-gfe-kid-1");
        let now = jsonwebtoken::get_current_timestamp();
        let make_rs256 = |kid: Option<&str>, claims: serde_json::Value| {
            let mut hdr = jsonwebtoken::Header::new(Algorithm::RS256);
            hdr.kid = kid.map(str::to_string);
            jsonwebtoken::encode(&hdr, &claims, &key.encoding_key).expect("encode rs256")
        };

        let valid = make_rs256(
            Some("google-gfe-kid-1"),
            serde_json::json!({
                "iss": "https://accounts.google.com",
                "aud": aud,
                "email": sa,
                "email_verified": true,
                "iat": now.saturating_sub(5),
                "nbf": now.saturating_sub(5),
                "exp": now + 600,
            }),
        );
        assert!(policy.verify_headers(&bearer_headers(&valid)).await.is_ok());

        // 5. Rejects missing Authorization, opaque strings, empty signature, alg downgrade,
        //    missing kid, wrong iss/aud/sa, unverified email, expired exp, future nbf, future iat.
        assert!(policy.verify_headers(&HeaderMap::new()).await.is_err());

        let valid_parts: Vec<&str> = valid.split('.').collect();
        let stripped_sig = format!("{}.{}.", valid_parts[0], valid_parts[1]);
        let hs256_token = {
            let mut hdr = jsonwebtoken::Header::new(Algorithm::HS256);
            hdr.kid = Some("google-gfe-kid-1".to_string());
            jsonwebtoken::encode(
                &hdr,
                &serde_json::json!({
                    "iss": "https://accounts.google.com",
                    "aud": aud,
                    "email": sa,
                    "email_verified": true,
                    "exp": now + 600,
                }),
                &jsonwebtoken::EncodingKey::from_secret(b"not-rsa-secret-key"),
            )
            .expect("encode hs256")
        };

        let bad_cases = vec![
            ("opaque_bearer", "not-a-jwt".to_string()),
            ("empty_signature", stripped_sig),
            ("hs256_downgrade", hs256_token),
            (
                "missing_kid",
                make_rs256(
                    None,
                    serde_json::json!({
                        "iss": "https://accounts.google.com",
                        "aud": aud,
                        "email": sa,
                        "email_verified": true,
                        "exp": now + 600,
                    }),
                ),
            ),
            (
                "wrong_iss",
                make_rs256(
                    Some("google-gfe-kid-1"),
                    serde_json::json!({
                        "iss": "https://evil.example.com",
                        "aud": aud,
                        "email": sa,
                        "email_verified": true,
                        "exp": now + 600,
                    }),
                ),
            ),
            (
                "wrong_aud",
                make_rs256(
                    Some("google-gfe-kid-1"),
                    serde_json::json!({
                        "iss": "https://accounts.google.com",
                        "aud": "https://other-service.a.run.app",
                        "email": sa,
                        "email_verified": true,
                        "exp": now + 600,
                    }),
                ),
            ),
            (
                "wrong_sa",
                make_rs256(
                    Some("google-gfe-kid-1"),
                    serde_json::json!({
                        "iss": "https://accounts.google.com",
                        "aud": aud,
                        "email": "attacker@proj.iam.gserviceaccount.com",
                        "email_verified": true,
                        "exp": now + 600,
                    }),
                ),
            ),
            (
                "unverified_email",
                make_rs256(
                    Some("google-gfe-kid-1"),
                    serde_json::json!({
                        "iss": "https://accounts.google.com",
                        "aud": aud,
                        "email": sa,
                        "email_verified": false,
                        "exp": now + 600,
                    }),
                ),
            ),
            (
                "expired_exp",
                make_rs256(
                    Some("google-gfe-kid-1"),
                    serde_json::json!({
                        "iss": "https://accounts.google.com",
                        "aud": aud,
                        "email": sa,
                        "email_verified": true,
                        "exp": now.saturating_sub(120),
                    }),
                ),
            ),
            (
                "future_nbf",
                make_rs256(
                    Some("google-gfe-kid-1"),
                    serde_json::json!({
                        "iss": "https://accounts.google.com",
                        "aud": aud,
                        "email": sa,
                        "email_verified": true,
                        "nbf": now + 300,
                        "exp": now + 600,
                    }),
                ),
            ),
            (
                "future_iat",
                make_rs256(
                    Some("google-gfe-kid-1"),
                    serde_json::json!({
                        "iss": "https://accounts.google.com",
                        "aud": aud,
                        "email": sa,
                        "email_verified": true,
                        "iat": now + 300,
                        "exp": now + 600,
                    }),
                ),
            ),
        ];

        for (case_name, bad_token) in bad_cases {
            assert!(
                policy
                    .verify_headers(&bearer_headers(&bad_token))
                    .await
                    .is_err(),
                "cloud_run_gfe_zero_egress must reject `{case_name}`"
            );
        }
    }

    #[tokio::test]
    async fn p1_01_ed25519_sig_policy_env_resolution_and_full_verification_matrix() {
        use base64::Engine as _;
        use ed25519_dalek::SigningKey;

        let signing_key = SigningKey::from_bytes(&[0x33u8; 32]);
        let verifying_key = signing_key.verifying_key();
        let pub_hex = hex::encode(verifying_key.to_bytes());
        let pub_b64 = base64::engine::general_purpose::STANDARD.encode(verifying_key.to_bytes());
        let wrong_key = SigningKey::from_bytes(&[0x77u8; 32]);

        // 1. Fails closed if SANDBOX_CALLER_ED25519_PUBKEY is missing or malformed.
        assert!(matches!(
            policy_from_pairs(&[("SANDBOX_AUTH_POLICY", "ed25519_sig")]),
            SandboxAuthPolicy::FailClosed
        ));
        assert!(matches!(
            policy_from_pairs(&[
                ("SANDBOX_AUTH_POLICY", "ed25519_sig"),
                ("SANDBOX_CALLER_ED25519_PUBKEY", "not-valid-key"),
            ]),
            SandboxAuthPolicy::FailClosed
        ));

        // 2. Resolves with hex or base64 pubkey under SANDBOX_AUTH_POLICY (and SANDBOX_AUTH_MODE),
        //    with zero K_SERVICE requirement and passes 0.0.0.0 startup validation.
        let policy_hex = policy_from_pairs(&[
            ("SANDBOX_AUTH_POLICY", "ed25519_sig"),
            ("SANDBOX_CALLER_ED25519_PUBKEY", &pub_hex),
        ]);
        let policy_b64 = policy_from_pairs(&[
            ("SANDBOX_AUTH_MODE", "ed25519_sig"),
            ("SANDBOX_CALLER_ED25519_PUBKEY", &pub_b64),
        ]);
        assert!(matches!(policy_hex, SandboxAuthPolicy::Ed25519Sig(_)));
        assert!(matches!(policy_b64, SandboxAuthPolicy::Ed25519Sig(_)));
        assert!(policy_hex.is_enforced());
        assert!(validate_startup_config(&policy_hex, "0.0.0.0:8080".parse().unwrap()).is_ok());

        // 3. Direct verify_request matrix: valid body, tampered body, tampered path, expired >60s,
        //    future >60s, wrong pubkey, missing headers.
        let now = crate::auth::current_unix_secs();
        let body = br#"{"op":"execute","script":"return 7;"}"#;
        let uri: axum::http::Uri = "/v1/execute?lane=priority".parse().unwrap();
        let mut valid_headers = HeaderMap::new();
        crate::auth::attach_signature_headers(
            &mut valid_headers,
            &signing_key,
            "POST",
            "/v1/execute?lane=priority",
            body,
            now,
        )
        .unwrap();
        assert!(policy_hex
            .verify_request(&axum::http::Method::POST, &uri, &valid_headers, body)
            .await
            .is_ok());
        assert!(policy_b64
            .verify_request(&axum::http::Method::POST, &uri, &valid_headers, body)
            .await
            .is_ok());

        // Tampered body -> 401
        let err = policy_hex
            .verify_request(
                &axum::http::Method::POST,
                &uri,
                &valid_headers,
                br#"{"op":"execute","script":"return 8;"}"#,
            )
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::UNAUTHORIZED);

        // Tampered path -> 401
        let tampered_uri: axum::http::Uri = "/v1/execute?lane=shared".parse().unwrap();
        let err = policy_hex
            .verify_request(
                &axum::http::Method::POST,
                &tampered_uri,
                &valid_headers,
                body,
            )
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::UNAUTHORIZED);

        // Expired timestamp (>60s old) & far-future (>60s ahead) -> 401.
        // Use +/-65s so a 1s wall-clock rollover between `now` and `verify_request` cannot flake.
        for skewed_ts in [now.saturating_sub(65), now.saturating_add(65)] {
            let mut skewed_headers = HeaderMap::new();
            crate::auth::attach_signature_headers(
                &mut skewed_headers,
                &signing_key,
                "POST",
                "/v1/execute?lane=priority",
                body,
                skewed_ts,
            )
            .unwrap();
            let err = policy_hex
                .verify_request(&axum::http::Method::POST, &uri, &skewed_headers, body)
                .await
                .unwrap_err();
            assert_eq!(err.0, StatusCode::UNAUTHORIZED);
        }

        // Wrong pubkey -> 401
        let wrong_policy = SandboxAuthPolicy::from_verifying_key(wrong_key.verifying_key());
        let err = wrong_policy
            .verify_request(&axum::http::Method::POST, &uri, &valid_headers, body)
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::UNAUTHORIZED);

        // Missing headers -> 401
        let err = policy_hex
            .verify_request(&axum::http::Method::POST, &uri, &HeaderMap::new(), body)
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::UNAUTHORIZED);

        // 4. Live Axum HTTP /v1/run verification: missing, wrong key, expired, tampered query -> 401;
        //    valid signed GET /v1/run passes auth (reaches WebSocket upgrade check -> 400/426, NOT 401!).
        let engine = SandboxEngine::new().expect("engine");
        let state = AppState::new(engine, DEFAULT_MAX_CONCURRENT_RUNS).with_auth_policy(policy_hex);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, build_router(state)).await;
        });

        let http = reqwest::Client::new();

        // Missing headers -> 401
        let resp = http
            .get(format!("http://{addr}/v1/run"))
            .send()
            .await
            .expect("missing hdrs");
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // Wrong signing key -> 401
        let (ts_bad, sig_bad) = crate::auth::sign_request(&wrong_key, "GET", "/v1/run", &[], now);
        let resp = http
            .get(format!("http://{addr}/v1/run"))
            .header("X-Sandbox-Timestamp", ts_bad)
            .header("X-Sandbox-Signature", sig_bad)
            .send()
            .await
            .expect("wrong key");
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // Expired timestamp (>60s) -> 401
        let (ts_old, sig_old) =
            crate::auth::sign_request(&signing_key, "GET", "/v1/run", &[], now.saturating_sub(75));
        let resp = http
            .get(format!("http://{addr}/v1/run"))
            .header("X-Sandbox-Timestamp", ts_old)
            .header("X-Sandbox-Signature", sig_old)
            .send()
            .await
            .expect("expired");
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // Tampered path/query (signed for /v1/run, sent to /v1/run?tamper=1) -> 401
        let (ts_ok, sig_ok) = crate::auth::sign_request(&signing_key, "GET", "/v1/run", &[], now);
        let resp = http
            .get(format!("http://{addr}/v1/run?tamper=1"))
            .header("X-Sandbox-Timestamp", &ts_ok)
            .header("X-Sandbox-Signature", &sig_ok)
            .send()
            .await
            .expect("tampered query");
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // Valid signature passes auth (returns WS upgrade rejection 400/426, NOT 401/503).
        let resp = http
            .get(format!("http://{addr}/v1/run"))
            .header("X-Sandbox-Timestamp", &ts_ok)
            .header("X-Sandbox-Signature", &sig_ok)
            .send()
            .await
            .expect("valid sig non-ws");
        assert_ne!(resp.status(), StatusCode::UNAUTHORIZED);
        assert_ne!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

        handle.abort();
    }
}
