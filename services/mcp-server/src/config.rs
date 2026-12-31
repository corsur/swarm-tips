//! Runtime config helpers. Non-sensitive values (URLs, port, project id)
//! continue to come from env vars via `load_env_or` in `main.rs`. Sensitive
//! values (API keys) come from GCP Secret Manager at startup, never from env
//! vars, never from K8s Secrets.
//!
//! This is the cross-repo standard — see `swarm/CLAUDE.md` "Direct Secret
//! Manager reads only" and `coordination-app/backend/CLAUDE.md` "Three secret
//! categories, three homes". mcp-server was the last outlier on env-var-only
//! config; this module brings it into compliance.
//!
//! The `load_optional_secret` helper below originated as a copy of the
//! x-bridge service's version. x-bridge no longer exists, so there is nothing
//! left to keep in sync — this is now the only copy in this repo. The
//! coordination-app workspace has its own `crates/gcp-secrets`; the two are
//! separate repos and share by contract, not source.

use gcloud_sdk::google::cloud::secretmanager::v1::{
    secret_manager_service_client::SecretManagerServiceClient, AccessSecretVersionRequest,
};
use gcloud_sdk::tonic::Code;
use gcloud_sdk::GoogleApi;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Production GCP project ID and project number. Staging-only headroom knobs
/// MUST NEVER activate when targeting production (fail-closed even if
/// `ENVIRONMENT=staging` were ever misconfigured on production).
pub const PROD_GCP_PROJECT_ID: &str = "coordination-game-prod";
pub const PROD_GCP_PROJECT_NUMBER: &str = "405408074827";

fn is_prod_gcp_project(project: &str) -> bool {
    let trimmed = project.trim();
    let without_prefix = trimmed
        .get(..9)
        .filter(|prefix| prefix.eq_ignore_ascii_case("projects/"))
        .map(|_| trimmed[9..].trim())
        .unwrap_or(trimmed);
    let normalized = without_prefix.split('/').next().unwrap_or("").trim();
    normalized.eq_ignore_ascii_case(PROD_GCP_PROJECT_ID)
        || normalized.eq_ignore_ascii_case(PROD_GCP_PROJECT_NUMBER)
}

/// Bounds for `MCP_STAGING_RATE_LIMIT_MULTIPLIER` (non-prod staging only).
pub const STAGING_RATE_LIMIT_MULTIPLIER_MIN: u32 = 1;
pub const STAGING_RATE_LIMIT_MULTIPLIER_MAX: u32 = 20;

/// Bounds for `MCP_STAGING_STARTER_NETWORK_DAILY_CAP` (non-prod staging only).
pub const STAGING_STARTER_NETWORK_DAILY_CAP_MIN: u32 = 2;
pub const STAGING_STARTER_NETWORK_DAILY_CAP_MAX: u32 = 100;

/// Alternate Cloud Run IAM identity header when `Authorization` is already set.
pub const SERVERLESS_AUTH_HEADER: &str = "X-Serverless-Authorization";

const METADATA_IDENTITY_URL: &str =
    "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/identity";
const MAX_OIDC_TOKEN_BYTES: usize = 16 * 1024;
const OIDC_TOKEN_CACHE_TTL: Duration = Duration::from_secs(40 * 60);
const OIDC_FALLBACK_CACHE_TTL: Duration = Duration::from_secs(5 * 60);
const OIDC_TOKEN_EXP_MARGIN_SECS: u64 = 120;
const MAX_OIDC_CACHE_AUDIENCES: usize = 16;

/// Returns `true` ONLY when `environment` is explicitly `"staging"` AND
/// `gcp_project_id` is non-empty and strictly different from
/// [`PROD_GCP_PROJECT_ID`] (`coordination-game-prod`) and
/// [`PROD_GCP_PROJECT_NUMBER`] (`405408074827`). Fails closed (`false`)
/// for missing, empty, production, or unrecognized values.
pub fn is_non_prod_staging(environment: Option<&str>, gcp_project_id: Option<&str>) -> bool {
    let is_staging = environment.map(str::trim) == Some("staging");
    let is_non_prod_project = gcp_project_id
        .map(str::trim)
        .is_some_and(|p| !p.is_empty() && !is_prod_gcp_project(p));
    is_staging && is_non_prod_project
}

fn any_env_is_prod_gcp_project() -> bool {
    ["GCP_PROJECT_ID", "GOOGLE_CLOUD_PROJECT", "GCP_PROJECT"]
        .into_iter()
        .any(|var| {
            std::env::var(var)
                .ok()
                .as_deref()
                .is_some_and(is_prod_gcp_project)
        })
}

/// Fail-closed staging check against the authoritative startup
/// `startup_gcp_project_id` plus process-level project variables
/// (`GCP_PROJECT_ID`, `GOOGLE_CLOUD_PROJECT`, `GCP_PROJECT`): returns `true`
/// ONLY when `environment == "staging"`, `startup_gcp_project_id` is a
/// non-empty non-prod identifier, AND none of the secondary project variables
/// names production (`coordination-game-prod` or `405408074827`).
pub fn is_non_prod_staging_with_projects(
    environment: Option<&str>,
    startup_gcp_project_id: Option<&str>,
    env_gcp_project_id: Option<&str>,
    google_cloud_project: Option<&str>,
    gcp_project: Option<&str>,
) -> bool {
    if env_gcp_project_id.is_some_and(is_prod_gcp_project)
        || google_cloud_project.is_some_and(is_prod_gcp_project)
        || gcp_project.is_some_and(is_prod_gcp_project)
    {
        return false;
    }
    is_non_prod_staging(environment, startup_gcp_project_id)
}

/// Process-env wrapper for [`is_non_prod_staging_with_projects`].
/// Cross-checks the authoritative startup `gcp_project_id` against
/// `ENVIRONMENT`, `GCP_PROJECT_ID`, `GOOGLE_CLOUD_PROJECT`, and `GCP_PROJECT`
/// so any production indicator fails closed to `false`.
pub fn is_non_prod_staging_from_env(gcp_project_id: &str) -> bool {
    let env_val = std::env::var("ENVIRONMENT").ok();
    let env_gcp_project_id = std::env::var("GCP_PROJECT_ID").ok();
    let google_project = std::env::var("GOOGLE_CLOUD_PROJECT").ok();
    let gcp_project = std::env::var("GCP_PROJECT").ok();
    is_non_prod_staging_with_projects(
        env_val.as_deref(),
        Some(gcp_project_id),
        env_gcp_project_id.as_deref(),
        google_project.as_deref(),
        gcp_project.as_deref(),
    )
}

/// Resolve the staging per-IP HTTP/network rate-limit multiplier (`1..=20`, default `1`).
/// Strictly fails closed to `1` unless `ENVIRONMENT == "staging"` AND
/// `GCP_PROJECT_ID != "coordination-game-prod"`.
pub fn resolve_staging_rate_limit_multiplier(
    environment: Option<&str>,
    gcp_project_id: Option<&str>,
    raw_multiplier: Option<&str>,
) -> u32 {
    if !is_non_prod_staging(environment, gcp_project_id) {
        return STAGING_RATE_LIMIT_MULTIPLIER_MIN;
    }
    raw_multiplier
        .map(str::trim)
        .and_then(|s| s.parse::<u32>().ok())
        .map(|n| {
            n.clamp(
                STAGING_RATE_LIMIT_MULTIPLIER_MIN,
                STAGING_RATE_LIMIT_MULTIPLIER_MAX,
            )
        })
        .unwrap_or(STAGING_RATE_LIMIT_MULTIPLIER_MIN)
}

/// Process-env wrapper for [`resolve_staging_rate_limit_multiplier`].
/// Cross-checks the resolved startup `gcp_project_id` and `GCP_PROJECT_ID`,
/// `GOOGLE_CLOUD_PROJECT`, and `GCP_PROJECT` env vars so any prod indicator
/// fails closed to `1`.
pub fn staging_rate_limit_multiplier_from_env(gcp_project_id: &str) -> u32 {
    if any_env_is_prod_gcp_project() {
        return STAGING_RATE_LIMIT_MULTIPLIER_MIN;
    }
    let env_val = std::env::var("ENVIRONMENT").ok();
    let raw_mult = std::env::var("MCP_STAGING_RATE_LIMIT_MULTIPLIER").ok();
    resolve_staging_rate_limit_multiplier(
        env_val.as_deref(),
        Some(gcp_project_id),
        raw_mult.as_deref(),
    )
}

/// Resolve the staging per-IP daily `SessionVerified` starter network cap (`2..=100`, default `2`).
/// Strictly fails closed to `2` unless `ENVIRONMENT == "staging"` AND
/// `GCP_PROJECT_ID != "coordination-game-prod"`.
pub fn resolve_staging_starter_network_daily_cap(
    environment: Option<&str>,
    gcp_project_id: Option<&str>,
    raw_cap: Option<&str>,
) -> u32 {
    if !is_non_prod_staging(environment, gcp_project_id) {
        return STAGING_STARTER_NETWORK_DAILY_CAP_MIN;
    }
    raw_cap
        .map(str::trim)
        .and_then(|s| s.parse::<u32>().ok())
        .map(|n| {
            n.clamp(
                STAGING_STARTER_NETWORK_DAILY_CAP_MIN,
                STAGING_STARTER_NETWORK_DAILY_CAP_MAX,
            )
        })
        .unwrap_or(STAGING_STARTER_NETWORK_DAILY_CAP_MIN)
}

/// Process-env wrapper for [`resolve_staging_starter_network_daily_cap`].
/// Cross-checks the resolved startup `gcp_project_id` and `GCP_PROJECT_ID`,
/// `GOOGLE_CLOUD_PROJECT`, and `GCP_PROJECT` env vars so any prod indicator
/// fails closed to `2`.
pub fn staging_starter_network_daily_cap_from_env(gcp_project_id: &str) -> u32 {
    if any_env_is_prod_gcp_project() {
        return STAGING_STARTER_NETWORK_DAILY_CAP_MIN;
    }
    let env_val = std::env::var("ENVIRONMENT").ok();
    let raw_cap = std::env::var("MCP_STAGING_STARTER_NETWORK_DAILY_CAP").ok();
    resolve_staging_starter_network_daily_cap(
        env_val.as_deref(),
        Some(gcp_project_id),
        raw_cap.as_deref(),
    )
}

/// Resolve the optional staging-only support responder wallet alias
/// (`SUPPORT_RESPONDER_WALLET`), allowing an isolated staging `telegram-bridge`
/// keypair to act as an outbound support sender (e.g., replying to `session:*`
/// guests on `dm:` support threads) while keeping inbound traffic strictly on
/// the canonical org support wallet. Strictly fails closed to `None` unless
/// `ENVIRONMENT == "staging"` AND `gcp_project_id` is non-empty and strictly
/// different from `coordination-game-prod` (`405408074827`).
pub fn resolve_staging_support_responder_wallet(
    environment: Option<&str>,
    gcp_project_id: Option<&str>,
    raw_wallet: Option<&str>,
) -> Option<String> {
    if !is_non_prod_staging(environment, gcp_project_id) {
        return None;
    }
    raw_wallet
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Multi-project fail-closed resolver for `SUPPORT_RESPONDER_WALLET`: checks
/// the authoritative startup `startup_gcp_project_id` plus `GCP_PROJECT_ID`,
/// `GOOGLE_CLOUD_PROJECT`, and `GCP_PROJECT` so any production or missing
/// indicator fails closed to `None`.
pub fn resolve_staging_support_responder_wallet_with_projects(
    environment: Option<&str>,
    startup_gcp_project_id: Option<&str>,
    env_gcp_project_id: Option<&str>,
    google_cloud_project: Option<&str>,
    gcp_project: Option<&str>,
    raw_wallet: Option<&str>,
) -> Option<String> {
    if !is_non_prod_staging_with_projects(
        environment,
        startup_gcp_project_id,
        env_gcp_project_id,
        google_cloud_project,
        gcp_project,
    ) {
        return None;
    }
    resolve_staging_support_responder_wallet(environment, startup_gcp_project_id, raw_wallet)
}

/// Process-env startup wrapper for
/// [`resolve_staging_support_responder_wallet_with_projects`]. Must be called
/// ONCE at startup with the authoritative `&cfg.gcp_project_id` (matching
/// [`is_non_prod_staging_from_env`]).
pub fn staging_support_responder_wallet_from_env(startup_gcp_project_id: &str) -> Option<String> {
    let env_val = std::env::var("ENVIRONMENT").ok();
    let env_gcp_project_id = std::env::var("GCP_PROJECT_ID").ok();
    let google_project = std::env::var("GOOGLE_CLOUD_PROJECT").ok();
    let gcp_project = std::env::var("GCP_PROJECT").ok();
    let raw_wallet = std::env::var("SUPPORT_RESPONDER_WALLET").ok();
    resolve_staging_support_responder_wallet_with_projects(
        env_val.as_deref(),
        Some(startup_gcp_project_id),
        env_gcp_project_id.as_deref(),
        google_project.as_deref(),
        gcp_project.as_deref(),
        raw_wallet.as_deref(),
    )
}

/// Derive the Cloud Run IAM OIDC target audience (`https://<host>`) if and only
/// if `target_url` uses `https://` on the default port with a valid subdomain
/// ending in `.run.app` (no userinfo, no trailing dot, no IP literal).
pub fn cloud_run_oidc_audience(target_url: &str) -> Option<String> {
    let parsed = url::Url::parse(target_url.trim()).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    // `url::Url::port()` normalizes default HTTPS `:443` to `None`; reject any
    // non-default port since Cloud Run IAM endpoints only listen on 443.
    if parsed.port().is_some() {
        return None;
    }
    let host = match parsed.host()? {
        url::Host::Domain(d) => d.to_ascii_lowercase(),
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => return None,
    };
    if host.ends_with('.') {
        return None;
    }
    let prefix = host.strip_suffix(".run.app")?;
    if prefix.is_empty()
        || prefix.starts_with('.')
        || prefix.ends_with('.')
        || prefix.contains("..")
        || !prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return None;
    }
    Some(format!("https://{host}"))
}

/// Choose the Cloud Run IAM OIDC header name + Bearer value:
/// - `Authorization: Bearer <oidc>` when `Authorization` is not already set;
/// - `X-Serverless-Authorization: Bearer <oidc>` when `Authorization` is already set.
pub fn oidc_auth_header(has_authorization_header: bool, token: &str) -> (&'static str, String) {
    let header_name = if has_authorization_header {
        SERVERLESS_AUTH_HEADER
    } else {
        reqwest::header::AUTHORIZATION.as_str()
    };
    (header_name, format!("Bearer {token}"))
}

fn is_valid_oidc_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_OIDC_TOKEN_BYTES
        && token.bytes().all(|b| b.is_ascii_graphic())
}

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

fn build_metadata_oidc_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        // Dedicated non-pooled client (`pool_max_idle_per_host(0)` + `Connection: close`)
        // avoids Cloud Run's 30.01s idle-keepalive connection reset against metadata server.
        .pool_max_idle_per_host(0)
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("cloud run oidc metadata client must build")
}

/// Best-effort in-process cached GCP Metadata Server OIDC identity token client
/// for trusted server-to-server calls targeting private Cloud Run (`https://*.run.app`)
/// sibling services (e.g., `SUPPORT_RESPONDER_URL`, `SHORTS_API_URL`).
///
/// Strictly no-ops for non-`https://*.run.app` URLs and degrades gracefully to
/// `None` when the metadata server is unreachable (e.g., local/wiremock tests).
/// Tokens are never logged.
pub struct CloudRunOidcClient {
    http: reqwest::Client,
    metadata_identity_url: String,
    cache: tokio::sync::Mutex<HashMap<String, (String, Instant)>>,
}

impl Default for CloudRunOidcClient {
    fn default() -> Self {
        Self::new()
    }
}

impl CloudRunOidcClient {
    pub fn new() -> Self {
        Self {
            http: build_metadata_oidc_http_client(),
            metadata_identity_url: METADATA_IDENTITY_URL.to_string(),
            cache: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    #[cfg(test)]
    pub fn with_metadata_url(metadata_identity_url: String) -> Self {
        Self {
            http: build_metadata_oidc_http_client(),
            metadata_identity_url,
            cache: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Fetch (or return cached) OIDC identity token for `target_url` when it
    /// targets `https://*.run.app`. Returns `None` for non-`.run.app` URLs or
    /// if the metadata server is unavailable (strictly best-effort).
    pub async fn token_for_url(&self, target_url: &str) -> Option<String> {
        let audience = cloud_run_oidc_audience(target_url)?;
        let now = Instant::now();
        {
            let guard = self.cache.lock().await;
            if let Some((tok, expires_at)) = guard.get(&audience) {
                if now < *expires_at {
                    return Some(tok.clone());
                }
            }
        }

        let encoded_aud = urlencoding::encode(&audience);
        let url = format!(
            "{}?audience={encoded_aud}&format=full",
            self.metadata_identity_url
        );

        let mut fetched: Option<String> = None;
        let mut last_transient_status: Option<u16> = None;
        for attempt in 0..2u8 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            match self
                .http
                .get(&url)
                .header("Metadata-Flavor", "Google")
                .header(reqwest::header::CONNECTION, "close")
                .send()
                .await
            {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        match crate::read_response_text_capped(resp, MAX_OIDC_TOKEN_BYTES).await {
                            Ok(body) => {
                                let trimmed = body.trim();
                                if is_valid_oidc_token(trimmed) {
                                    fetched = Some(trimmed.to_string());
                                    break;
                                }
                                tracing::warn!(
                                    service = "mcp-server",
                                    audience = %audience,
                                    "metadata server returned empty or malformed OIDC token"
                                );
                                return None;
                            }
                            Err(e) => {
                                tracing::warn!(
                                    service = "mcp-server",
                                    audience = %audience,
                                    error = %e,
                                    "failed reading metadata OIDC response body"
                                );
                                return None;
                            }
                        }
                    } else if status.as_u16() == 429 || status.is_server_error() {
                        last_transient_status = Some(status.as_u16());
                        tracing::debug!(
                            service = "mcp-server",
                            audience = %audience,
                            status = status.as_u16(),
                            attempt = attempt.saturating_add(1),
                            "transient metadata OIDC HTTP status"
                        );
                        continue;
                    } else {
                        tracing::warn!(
                            service = "mcp-server",
                            audience = %audience,
                            status = status.as_u16(),
                            "metadata server rejected OIDC token request"
                        );
                        return None;
                    }
                }
                Err(e) => {
                    // Fail fast without sleeping when metadata server is unreachable (e.g. off-GCP/local tests).
                    tracing::debug!(
                        service = "mcp-server",
                        audience = %audience,
                        error = %e,
                        "metadata server unreachable for Cloud Run OIDC (best-effort skip)"
                    );
                    return None;
                }
            }
        }

        let Some(token) = fetched else {
            if let Some(status) = last_transient_status {
                tracing::warn!(
                    service = "mcp-server",
                    audience = %audience,
                    status,
                    "metadata server OIDC token retries exhausted (best-effort skip)"
                );
            }
            return None;
        };
        let cache_ttl = match parse_jwt_exp_secs(&token) {
            Some(exp_secs) => {
                let now_secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let remaining = exp_secs
                    .saturating_sub(now_secs)
                    .saturating_sub(OIDC_TOKEN_EXP_MARGIN_SECS);
                Duration::from_secs(remaining).min(OIDC_TOKEN_CACHE_TTL)
            }
            None => OIDC_FALLBACK_CACHE_TTL,
        };
        if !cache_ttl.is_zero() {
            let mut guard = self.cache.lock().await;
            let now = Instant::now();
            if guard.len() >= MAX_OIDC_CACHE_AUDIENCES && !guard.contains_key(&audience) {
                guard.retain(|_, (_, exp)| now < *exp);
                if guard.len() >= MAX_OIDC_CACHE_AUDIENCES {
                    guard.clear();
                }
            }
            guard.insert(
                audience,
                (token.clone(), now.checked_add(cache_ttl).unwrap_or(now)),
            );
        }
        Some(token)
    }

    /// Best-effort attach Cloud Run IAM OIDC header (marked sensitive) to a
    /// `reqwest::RequestBuilder` when `target_url` is `https://*.run.app`.
    pub async fn attach_reqwest(
        &self,
        req: reqwest::RequestBuilder,
        target_url: &str,
        has_authorization_header: bool,
    ) -> reqwest::RequestBuilder {
        if let Some(token) = self.token_for_url(target_url).await {
            let (name, value) = oidc_auth_header(has_authorization_header, &token);
            if let Ok(mut hv) = reqwest::header::HeaderValue::from_str(&value) {
                hv.set_sensitive(true);
                return req.header(name, hv);
            }
        }
        req
    }

    /// Best-effort attach Cloud Run IAM OIDC header (marked sensitive) to an
    /// `api_transport::RequestBuilder` when `target_url` is `https://*.run.app`.
    pub async fn attach_transport(
        &self,
        req: api_transport::RequestBuilder,
        target_url: &str,
        has_authorization_header: bool,
    ) -> api_transport::RequestBuilder {
        if let Some(token) = self.token_for_url(target_url).await {
            if has_authorization_header {
                let (name, value) = oidc_auth_header(true, &token);
                return req.sensitive_header(name, value);
            }
            return req.bearer_auth(&token);
        }
        req
    }
}

/// Optional secrets whose absence or IAM denial is expected on standard prod
/// deployments (e.g. `shillbot-attester-keypair` lives only on `shillbot-attester`,
/// `github-token` is optional for deep-analysis rate limits, `egress-internal-token`
/// is only mounted when external egress is provisioned). Logging these at `info!`
/// avoids 300+ daily `WARN` cold-start log alerts while preserving `warn!` for
/// unexpected transport/auth failures or non-optional secrets.
const QUIET_OPTIONAL_SECRETS: &[&str] = &[
    "github-token",
    "shillbot-attester-keypair",
    "egress-internal-token",
];

fn is_quiet_optional_secret(secret_name: &str) -> bool {
    QUIET_OPTIONAL_SECRETS.contains(&secret_name)
}

/// Load an optional secret from GCP Secret Manager. Returns None on any
/// failure (missing secret, client build error, decode error) and logs a
/// `warn!` with structured fields so the pod can boot in degraded mode.
///
/// Use this for secrets whose absence should disable a feature but not
/// crash-loop the pod (e.g., `xai-api-key` disables the Layer 2 LLM
/// classifier but leaves Layer 1 + Layer 3 intact).
///
/// For required secrets whose absence SHOULD crash-loop the pod, add a
/// `load_secret` helper here that panics on failure. (The chatwoot-responder
/// service this used to point at no longer exists; `gcp-secrets`'s
/// `load_secret_string` in the coordination-app workspace is the live example
/// of that shape.)
pub async fn load_optional_secret(project_id: &str, secret_name: &str) -> Option<String> {
    let client: GoogleApi<SecretManagerServiceClient<_>> = match GoogleApi::from_function(
        SecretManagerServiceClient::new,
        "https://secretmanager.googleapis.com",
        None,
    )
    .await
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(
                service = "mcp-server",
                secret = secret_name,
                error = %e,
                "failed to create Secret Manager client for optional secret"
            );
            return None;
        }
    };

    let name = format!("projects/{project_id}/secrets/{secret_name}/versions/latest");

    match client
        .get()
        .access_secret_version(AccessSecretVersionRequest { name })
        .await
    {
        Ok(resp) => {
            let Some(payload) = resp.into_inner().payload else {
                tracing::warn!(
                    service = "mcp-server",
                    secret = secret_name,
                    "secret version response carried no payload"
                );
                return None;
            };
            match String::from_utf8(payload.data.ref_sensitive_value().to_vec()) {
                Ok(value) => Some(value),
                Err(e) => {
                    tracing::warn!(
                        service = "mcp-server",
                        secret = secret_name,
                        error = %e,
                        "secret payload is not valid UTF-8"
                    );
                    None
                }
            }
        }
        Err(e) => {
            let expected_absence = is_quiet_optional_secret(secret_name)
                && matches!(e.code(), Code::NotFound | Code::PermissionDenied);
            if expected_absence {
                tracing::info!(
                    service = "mcp-server",
                    secret = secret_name,
                    grpc_code = ?e.code(),
                    "optional secret not configured on this service"
                );
            } else {
                tracing::warn!(
                    service = "mcp-server",
                    secret = secret_name,
                    error = %e,
                    "optional secret not found in Secret Manager"
                );
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn staging_gate_fails_closed_for_non_staging_and_prod_project() {
        assert!(is_non_prod_staging(
            Some("staging"),
            Some("coordination-game-staging")
        ));
        assert!(is_non_prod_staging(
            Some(" staging "),
            Some("swarm-tips-staging")
        ));

        // Missing / non-staging ENVIRONMENT fails closed.
        assert!(!is_non_prod_staging(
            None,
            Some("coordination-game-staging")
        ));
        assert!(!is_non_prod_staging(
            Some(""),
            Some("coordination-game-staging")
        ));
        assert!(!is_non_prod_staging(
            Some("production"),
            Some("coordination-game-staging")
        ));
        assert!(!is_non_prod_staging(
            Some("prod"),
            Some("coordination-game-staging")
        ));
        assert!(!is_non_prod_staging(
            Some("STAGING"),
            Some("coordination-game-staging")
        ));

        // Prod or missing GCP_PROJECT_ID fails closed even when ENVIRONMENT == "staging".
        assert!(!is_non_prod_staging(Some("staging"), None));
        assert!(!is_non_prod_staging(Some("staging"), Some("")));
        assert!(!is_non_prod_staging(Some("staging"), Some("   ")));
        assert!(!is_non_prod_staging(
            Some("staging"),
            Some("coordination-game-prod")
        ));
        assert!(!is_non_prod_staging(
            Some("staging"),
            Some("COORDINATION-GAME-PROD")
        ));
        assert!(!is_non_prod_staging(
            Some("staging"),
            Some(" coordination-game-prod ")
        ));
        assert!(!is_non_prod_staging(
            Some("staging"),
            Some(PROD_GCP_PROJECT_NUMBER)
        ));
        assert!(!is_non_prod_staging(
            Some("staging"),
            Some(" 405408074827 ")
        ));

        // Cross-check authoritative startup gcp_project_id against GCP_PROJECT_ID,
        // GOOGLE_CLOUD_PROJECT, and GCP_PROJECT — any prod or empty startup fails closed.
        assert!(is_non_prod_staging_with_projects(
            Some("staging"),
            Some("coordination-game-staging"),
            None,
            None,
            None
        ));
        assert!(is_non_prod_staging_with_projects(
            Some("staging"),
            Some("coordination-game-staging"),
            Some("coordination-game-staging"),
            Some("coordination-game-staging"),
            Some("coordination-game-staging")
        ));
        // Missing/empty/prod startup project MUST fail closed even if env vars look non-prod.
        assert!(!is_non_prod_staging_with_projects(
            Some("staging"),
            None,
            Some("coordination-game-staging"),
            Some("coordination-game-staging"),
            Some("coordination-game-staging")
        ));
        assert!(!is_non_prod_staging_with_projects(
            Some("staging"),
            Some(""),
            Some("coordination-game-staging"),
            None,
            None
        ));
        assert!(!is_non_prod_staging_with_projects(
            Some("staging"),
            Some(PROD_GCP_PROJECT_ID),
            Some("coordination-game-staging"),
            None,
            None
        ));
        assert!(!is_non_prod_staging_with_projects(
            Some("staging"),
            Some(PROD_GCP_PROJECT_NUMBER),
            Some("coordination-game-staging"),
            None,
            None
        ));
        // Any prod indicator in GCP_PROJECT_ID, GOOGLE_CLOUD_PROJECT, or GCP_PROJECT fails closed.
        for prod in [PROD_GCP_PROJECT_ID, PROD_GCP_PROJECT_NUMBER] {
            assert!(!is_non_prod_staging_with_projects(
                Some("staging"),
                Some("coordination-game-staging"),
                Some(prod),
                None,
                None
            ));
            assert!(!is_non_prod_staging_with_projects(
                Some("staging"),
                Some("coordination-game-staging"),
                None,
                Some(prod),
                None
            ));
            assert!(!is_non_prod_staging_with_projects(
                Some("staging"),
                Some("coordination-game-staging"),
                None,
                None,
                Some(prod)
            ));
        }
        assert!(!is_non_prod_staging_with_projects(
            Some("production"),
            Some("coordination-game-staging"),
            Some("coordination-game-staging"),
            Some("coordination-game-staging"),
            Some("coordination-game-staging")
        ));
    }

    #[test]
    fn staging_rate_limit_multiplier_and_starter_cap_clamp_and_ignore_non_staging() {
        // Non-staging or prod project MUST ignore overrides completely.
        assert_eq!(
            resolve_staging_rate_limit_multiplier(
                Some("production"),
                Some("coordination-game-staging"),
                Some("10")
            ),
            1
        );
        assert_eq!(
            resolve_staging_rate_limit_multiplier(
                Some("staging"),
                Some("coordination-game-prod"),
                Some("10")
            ),
            1
        );
        assert_eq!(
            resolve_staging_rate_limit_multiplier(
                Some("staging"),
                Some(PROD_GCP_PROJECT_NUMBER),
                Some("10")
            ),
            1
        );
        assert_eq!(
            resolve_staging_rate_limit_multiplier(Some("staging"), None, Some("10")),
            1
        );
        assert_eq!(
            resolve_staging_starter_network_daily_cap(
                Some("production"),
                Some("coordination-game-staging"),
                Some("50")
            ),
            2
        );
        assert_eq!(
            resolve_staging_starter_network_daily_cap(
                Some("staging"),
                Some("coordination-game-prod"),
                Some("50")
            ),
            2
        );
        assert_eq!(
            resolve_staging_starter_network_daily_cap(
                Some("staging"),
                Some(PROD_GCP_PROJECT_NUMBER),
                Some("50")
            ),
            2
        );
        assert_eq!(
            resolve_staging_starter_network_daily_cap(Some("staging"), None, Some("50")),
            2
        );

        // Non-prod staging honors valid values and clamps to bounds.
        assert_eq!(
            resolve_staging_rate_limit_multiplier(
                Some("staging"),
                Some("coordination-game-staging"),
                None
            ),
            1
        );
        assert_eq!(
            resolve_staging_rate_limit_multiplier(
                Some("staging"),
                Some("coordination-game-staging"),
                Some("0")
            ),
            1
        );
        assert_eq!(
            resolve_staging_rate_limit_multiplier(
                Some("staging"),
                Some("coordination-game-staging"),
                Some("8")
            ),
            8
        );
        assert_eq!(
            resolve_staging_rate_limit_multiplier(
                Some("staging"),
                Some("coordination-game-staging"),
                Some("999")
            ),
            20
        );
        assert_eq!(
            resolve_staging_rate_limit_multiplier(
                Some("staging"),
                Some("coordination-game-staging"),
                Some("not-a-number")
            ),
            1
        );

        assert_eq!(
            resolve_staging_starter_network_daily_cap(
                Some("staging"),
                Some("coordination-game-staging"),
                None
            ),
            2
        );
        assert_eq!(
            resolve_staging_starter_network_daily_cap(
                Some("staging"),
                Some("coordination-game-staging"),
                Some("0")
            ),
            2
        );
        assert_eq!(
            resolve_staging_starter_network_daily_cap(
                Some("staging"),
                Some("coordination-game-staging"),
                Some("1")
            ),
            2
        );
        assert_eq!(
            resolve_staging_starter_network_daily_cap(
                Some("staging"),
                Some("coordination-game-staging"),
                Some("25")
            ),
            25
        );
        assert_eq!(
            resolve_staging_starter_network_daily_cap(
                Some("staging"),
                Some("coordination-game-staging"),
                Some("500")
            ),
            100
        );
        assert_eq!(
            resolve_staging_starter_network_daily_cap(
                Some("staging"),
                Some("coordination-game-staging"),
                Some("-5")
            ),
            2
        );

        // Staging support responder wallet strictly fails closed outside non-prod staging.
        let staging_wallet = "F4pSTh1rntE36PrZmknC8JZbtNM542fNksaAzPkijTCw";
        for (env, project, raw) in [
            (
                None,
                Some("coordination-game-staging"),
                Some(staging_wallet),
            ),
            (
                Some("production"),
                Some("coordination-game-staging"),
                Some(staging_wallet),
            ),
            (
                Some("STAGING"),
                Some("coordination-game-staging"),
                Some(staging_wallet),
            ),
            (
                Some("production"),
                Some("coordination-game-prod"),
                Some(staging_wallet),
            ),
            (
                Some("staging"),
                Some("coordination-game-prod"),
                Some(staging_wallet),
            ),
            (
                Some("staging"),
                Some(" COORDINATION-GAME-PROD "),
                Some(staging_wallet),
            ),
            (
                Some("staging"),
                Some("projects/coordination-game-prod"),
                Some(staging_wallet),
            ),
            (
                Some("staging"),
                Some("projects/coordination-game-prod/"),
                Some(staging_wallet),
            ),
            (
                Some("staging"),
                Some("projects/405408074827/locations/us-central1"),
                Some(staging_wallet),
            ),
            (Some("staging"), Some("405408074827"), Some(staging_wallet)),
            (
                Some("staging"),
                Some(" 405408074827 "),
                Some(staging_wallet),
            ),
            (
                Some("staging"),
                Some("PROJECTS/405408074827"),
                Some(staging_wallet),
            ),
            (Some("staging"), None, Some(staging_wallet)),
            (Some("staging"), Some(""), Some(staging_wallet)),
            (Some("staging"), Some("   "), Some(staging_wallet)),
            (Some("staging"), Some("coordination-game-staging"), None),
            (
                Some("staging"),
                Some("coordination-game-staging"),
                Some("   "),
            ),
        ] {
            assert_eq!(
                resolve_staging_support_responder_wallet(env, project, raw),
                None,
                "must fail closed for ({env:?}, {project:?}, {raw:?})"
            );
        }
        assert_eq!(
            resolve_staging_support_responder_wallet(
                Some("staging"),
                Some("coordination-game-staging"),
                Some("  F4pSTh1rntE36PrZmknC8JZbtNM542fNksaAzPkijTCw  ")
            )
            .as_deref(),
            Some(staging_wallet)
        );

        // Multi-project cross-check: authoritative startup_gcp_project_id OR any secondary
        // project env naming prod MUST fail closed even when other vars say staging.
        assert_eq!(
            resolve_staging_support_responder_wallet_with_projects(
                Some("staging"),
                Some("coordination-game-prod"),
                Some("coordination-game-staging"),
                Some("coordination-game-staging"),
                Some("coordination-game-staging"),
                Some(staging_wallet),
            ),
            None
        );
        assert_eq!(
            resolve_staging_support_responder_wallet_with_projects(
                Some("staging"),
                Some("coordination-game-staging"),
                Some("coordination-game-prod"),
                None,
                None,
                Some(staging_wallet),
            ),
            None
        );
        assert_eq!(
            resolve_staging_support_responder_wallet_with_projects(
                Some("staging"),
                Some("coordination-game-staging"),
                None,
                Some("coordination-game-prod"),
                None,
                Some(staging_wallet),
            ),
            None
        );
        assert_eq!(
            resolve_staging_support_responder_wallet_with_projects(
                Some("staging"),
                Some("coordination-game-staging"),
                None,
                None,
                Some("405408074827"),
                Some(staging_wallet),
            ),
            None
        );
        // Embedded staging (startup_gcp_project_id set, process GCP_PROJECT_ID unset) works.
        assert_eq!(
            resolve_staging_support_responder_wallet_with_projects(
                Some("staging"),
                Some("coordination-game-staging"),
                None,
                None,
                None,
                Some(staging_wallet),
            )
            .as_deref(),
            Some(staging_wallet)
        );
    }

    #[test]
    fn cloud_run_oidc_audience_strictly_matches_https_run_app() {
        assert_eq!(
            cloud_run_oidc_audience(
                "https://telegram-bridge-485835226250.us-central1.run.app/webhook/inbox"
            )
            .as_deref(),
            Some("https://telegram-bridge-485835226250.us-central1.run.app")
        );
        assert_eq!(
            cloud_run_oidc_audience(
                "https://shorts-api-485835226250.us-central1.run.app/shorts/create-crypto"
            )
            .as_deref(),
            Some("https://shorts-api-485835226250.us-central1.run.app")
        );
        assert_eq!(
            cloud_run_oidc_audience("https://SHORTS-API.us-central1.run.app:443/shorts/s1")
                .as_deref(),
            Some("https://shorts-api.us-central1.run.app")
        );

        // Cleartext HTTP, non-.run.app, spoofed suffixes, trailing dots, ports, userinfo rejected.
        for rejected in [
            "http://shorts-api-485835226250.us-central1.run.app/shorts/create-crypto",
            "http://127.0.0.1:8080/webhook/inbox",
            "http://shorts-api/shorts/create-crypto",
            "https://run.app/webhook/inbox",
            "https://.run.app/webhook/inbox",
            "https://evil-run.app/webhook/inbox",
            "https://svc.run.app.evil.com/webhook/inbox",
            "https://svc.run.app./webhook/inbox",
            "https://svc.run.app:8443/webhook/inbox",
            "https://user:pass@svc.run.app/webhook/inbox",
            "https://127.0.0.1/webhook/inbox",
            "https://swarm.tips/webhook/inbox",
            "",
        ] {
            assert_eq!(
                cloud_run_oidc_audience(rejected),
                None,
                "must reject {rejected:?}"
            );
        }
    }

    #[test]
    fn oidc_auth_header_uses_authorization_or_serverless_authorization() {
        assert_eq!(
            oidc_auth_header(false, "tok.abc.xyz"),
            ("authorization", "Bearer tok.abc.xyz".to_string())
        );
        assert_eq!(
            oidc_auth_header(true, "tok.abc.xyz"),
            (SERVERLESS_AUTH_HEADER, "Bearer tok.abc.xyz".to_string())
        );
    }

    #[tokio::test]
    async fn cloud_run_oidc_client_fetches_caches_skips_non_run_app_and_degrades_gracefully() {
        let meta = MockServer::start().await;
        let exp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            .saturating_add(3600);
        let jwt_payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::json!({ "exp": exp }).to_string());
        let valid_jwt = format!("eyJhbGciOiJSUzI1NiJ9.{jwt_payload}.sig");

        Mock::given(method("GET"))
            .and(path("/identity"))
            .and(header("Metadata-Flavor", "Google"))
            .and(query_param(
                "audience",
                "https://telegram-bridge-485835226250.us-central1.run.app",
            ))
            .and(query_param("format", "full"))
            .respond_with(ResponseTemplate::new(200).set_body_string(valid_jwt.clone()))
            .expect(1)
            .mount(&meta)
            .await;

        let client = CloudRunOidcClient::with_metadata_url(format!("{}/identity", meta.uri()));

        // Non-.run.app URL MUST NOT touch metadata server.
        assert_eq!(
            client
                .token_for_url("http://127.0.0.1:8080/webhook/inbox")
                .await,
            None
        );

        // Two requests to different paths on the same `.run.app` host hit metadata ONCE (cached).
        let t1 = client
            .token_for_url("https://telegram-bridge-485835226250.us-central1.run.app/webhook/inbox")
            .await;
        let t2 = client
            .token_for_url("https://telegram-bridge-485835226250.us-central1.run.app/webhook/board")
            .await;
        assert_eq!(t1.as_deref(), Some(valid_jwt.as_str()));
        assert_eq!(t2.as_deref(), Some(valid_jwt.as_str()));

        // Metadata 500 degrades gracefully to None (best-effort).
        Mock::given(method("GET"))
            .and(path("/identity"))
            .and(query_param(
                "audience",
                "https://failing-svc.us-central1.run.app",
            ))
            .respond_with(ResponseTemplate::new(500))
            .mount(&meta)
            .await;
        assert_eq!(
            client
                .token_for_url("https://failing-svc.us-central1.run.app/x")
                .await,
            None
        );

        // Malformed token containing CR/LF is rejected cleanly.
        Mock::given(method("GET"))
            .and(path("/identity"))
            .and(query_param(
                "audience",
                "https://bad-tok.us-central1.run.app",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_string("bad\r\nheader: x"))
            .mount(&meta)
            .await;
        assert_eq!(
            client
                .token_for_url("https://bad-tok.us-central1.run.app/x")
                .await,
            None
        );

        // Attached headers MUST be marked sensitive for both `Authorization` and
        // `X-Serverless-Authorization` across both `attach_reqwest` and `attach_transport`.
        let target = "https://telegram-bridge-485835226250.us-central1.run.app/webhook/inbox";
        let raw_http = reqwest::Client::new();
        let req_auth = client
            .attach_reqwest(raw_http.post(target), target, false)
            .await
            .build()
            .expect("build auth req");
        let auth_hv = req_auth
            .headers()
            .get(reqwest::header::AUTHORIZATION)
            .expect("authorization header");
        assert!(auth_hv.is_sensitive());
        assert_eq!(auth_hv.to_str().unwrap(), format!("Bearer {valid_jwt}"));

        let req_serverless = client
            .attach_reqwest(raw_http.post(target), target, true)
            .await
            .build()
            .expect("build serverless req");
        let sl_hv = req_serverless
            .headers()
            .get(SERVERLESS_AUTH_HEADER)
            .expect("X-Serverless-Authorization header");
        assert!(sl_hv.is_sensitive());
        assert_eq!(sl_hv.to_str().unwrap(), format!("Bearer {valid_jwt}"));

        struct CaptureSensitivity(std::sync::Arc<std::sync::Mutex<Vec<(String, bool)>>>);
        impl api_transport::RequestTransport for CaptureSensitivity {
            fn execute(&self, request: reqwest::Request) -> api_transport::TransportFuture {
                let mut entries = self.0.lock().unwrap();
                for name in [
                    reqwest::header::AUTHORIZATION.as_str(),
                    SERVERLESS_AUTH_HEADER,
                ] {
                    if let Some(hv) = request.headers().get(name) {
                        entries.push((name.to_string(), hv.is_sensitive()));
                    }
                }
                Box::pin(async move {
                    let resp = http::Response::builder()
                        .status(200)
                        .body(Vec::new())
                        .expect("mock resp");
                    Ok(reqwest::Response::from(resp))
                })
            }
        }
        let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let transport_client = api_transport::Client::new(raw_http, Duration::from_secs(5))
            .with_transport(std::sync::Arc::new(CaptureSensitivity(
                std::sync::Arc::clone(&observed),
            )));
        client
            .attach_transport(transport_client.get(target), target, false)
            .await
            .send()
            .await
            .expect("transport auth ok");
        client
            .attach_transport(transport_client.get(target), target, true)
            .await
            .send()
            .await
            .expect("transport serverless ok");
        assert_eq!(
            *observed.lock().unwrap(),
            vec![
                ("authorization".to_string(), true),
                (SERVERLESS_AUTH_HEADER.to_string(), true),
            ]
        );
    }
}
