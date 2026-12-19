use crate::registry::{PathBuildError, ProviderRegistry, SecretStore};
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use reqwest::Method;
use safe_http_fetch::{
    is_forbidden_caller_header, reqwest_client::safe_request_with_policy, ExternalFetchError,
    SafeFetchError,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Instant;
use subtle::ConstantTimeEq;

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

/// Internal service-to-service authentication policy for `POST /v1/egress/call`.
#[derive(Clone)]
pub enum EgressAuthConfig {
    /// Require constant-time match against `Authorization: Bearer <token>` or `X-Egress-Token: <token>`.
    Required(String),
    /// Cloud Run IAM mode: GFE cryptographically verifies the Google OIDC ID token against the
    /// authoritative `roles/run.invoker` IAM policy (exclusively `backend@`) and forwards
    /// `Authorization: Bearer <oidc_jwt>`. Defense-in-depth still requires a non-empty Bearer token.
    CloudRunIam,
    /// Production fail-closed mode when auth is required but neither `EGRESS_INTERNAL_TOKEN` nor
    /// explicit `EGRESS_AUTH_MODE=cloud_run_iam` (on Cloud Run) is configured.
    FailClosed,
    /// Unauthenticated local dev / unit-test mode.
    Disabled,
}

impl fmt::Debug for EgressAuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Required(_) => f.write_str("EgressAuthConfig::Required(<redacted>)"),
            Self::CloudRunIam => f.write_str("EgressAuthConfig::CloudRunIam"),
            Self::FailClosed => f.write_str("EgressAuthConfig::FailClosed"),
            Self::Disabled => f.write_str("EgressAuthConfig::Disabled"),
        }
    }
}

impl EgressAuthConfig {
    /// Resolve internal auth policy from process environment:
    /// - If `EGRESS_INTERNAL_TOKEN` is set and non-empty -> `Required(token)`
    /// - Else if `K_SERVICE` is set and `EGRESS_AUTH_MODE=cloud_run_iam` -> `CloudRunIam`
    /// - Else if `EGRESS_REQUIRE_AUTH=true|1` or `K_SERVICE` (Cloud Run) is set -> `FailClosed`
    /// - Else -> `Disabled`
    pub fn from_env() -> Self {
        let token = std::env::var("EGRESS_INTERNAL_TOKEN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(tok) = token {
            return Self::Required(tok);
        }
        let running_on_cloud_run = std::env::var("K_SERVICE")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        let auth_mode = std::env::var("EGRESS_AUTH_MODE")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase());
        if running_on_cloud_run && auth_mode.as_deref() == Some("cloud_run_iam") {
            return Self::CloudRunIam;
        }
        let require_flag = std::env::var("EGRESS_REQUIRE_AUTH")
            .ok()
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
        if require_flag || running_on_cloud_run {
            Self::FailClosed
        } else {
            Self::Disabled
        }
    }
}

/// Shared Axum application state.
#[derive(Debug, Clone)]
pub struct EgressState {
    pub registry: Arc<ProviderRegistry>,
    pub secrets: Arc<SecretStore>,
    pub auth: EgressAuthConfig,
}

impl EgressState {
    pub fn new(registry: ProviderRegistry, secrets: SecretStore, auth: EgressAuthConfig) -> Self {
        Self {
            registry: Arc::new(registry),
            secrets: Arc::new(secrets),
            auth,
        }
    }
}

/// Canonical Swarm JSON error envelope (`{ "error", "message", "retryable" }`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ErrorEnvelope {
    pub error: String,
    pub message: String,
    pub retryable: bool,
}

impl ErrorEnvelope {
    pub fn new(error: impl Into<String>, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            error: error.into(),
            message: message.into(),
            retryable,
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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EgressCallResponse {
    pub status: u16,
    pub body: serde_json::Value,
    pub bytes_read: usize,
    pub actual_cost_micro_usdc: u64,
    pub latency_ms: u64,
    pub provider_id: String,
}

/// Build the Axum router exposing `GET /health`, `GET /healthz`, and `POST /v1/egress/call`.
pub fn build_router(state: EgressState) -> Router {
    Router::new()
        .route("/health", get(health_handler))
        .route("/healthz", get(health_handler))
        .route(
            "/v1/egress/call",
            post(egress_call_handler).layer(DefaultBodyLimit::max(MAX_HTTP_ENVELOPE_BYTES)),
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

fn constant_time_eq_str(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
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

fn verify_internal_auth(auth: &EgressAuthConfig, headers: &HeaderMap) -> Option<Response> {
    match auth {
        EgressAuthConfig::Disabled => None,
        EgressAuthConfig::CloudRunIam => {
            if extract_bearer_token(headers).is_some() {
                None
            } else {
                Some(error_response(
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                    "missing Cloud Run IAM OIDC Bearer token",
                    false,
                ))
            }
        }
        EgressAuthConfig::FailClosed => Some(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "auth_misconfigured",
            "EGRESS_INTERNAL_TOKEN or EGRESS_AUTH_MODE=cloud_run_iam is required in production",
            false,
        )),
        EgressAuthConfig::Required(expected) => {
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

fn map_external_fetch_error(err: ExternalFetchError) -> Response {
    match err {
        ExternalFetchError::RequestTooLarge { max } => error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request_too_large",
            format!("request body exceeds maximum allowed {max} bytes"),
            false,
        ),
        ExternalFetchError::ForbiddenHeader(h) => error_response(
            StatusCode::BAD_REQUEST,
            "forbidden_header",
            format!("caller header {h:?} is not permitted"),
            false,
        ),
        ExternalFetchError::InvalidHeader(msg) => {
            error_response(StatusCode::BAD_REQUEST, "invalid_header", msg, false)
        }
        ExternalFetchError::MethodNotAllowed(m) => error_response(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            format!("HTTP method {m:?} is not allowed"),
            false,
        ),
        ExternalFetchError::HostNotAllowlisted(host) => error_response(
            StatusCode::FORBIDDEN,
            "egress_blocked",
            format!("destination host {host:?} is not in provider allowlist"),
            false,
        ),
        ExternalFetchError::InvalidPolicy(msg) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "invalid_policy",
            msg,
            false,
        ),
        ExternalFetchError::SafeFetch(sf) => match sf {
            SafeFetchError::ResponseTooLarge { max } => error_response(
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
            | SafeFetchError::EmbeddedCredentials => error_response(
                StatusCode::FORBIDDEN,
                "egress_blocked",
                format!("outbound target blocked by SSRF policy: {sf}"),
                false,
            ),
            SafeFetchError::TooManyRedirects { .. }
            | SafeFetchError::InvalidRedirectLocation(_) => error_response(
                StatusCode::BAD_GATEWAY,
                "redirect_blocked",
                format!("upstream redirect rejected: {sf}"),
                false,
            ),
            SafeFetchError::EmptyUrl
            | SafeFetchError::UrlTooLong { .. }
            | SafeFetchError::InvalidUrl(_)
            | SafeFetchError::MissingHost => error_response(
                StatusCode::BAD_REQUEST,
                "invalid_url",
                sf.to_string(),
                false,
            ),
            SafeFetchError::DnsResolutionFailed(_) | SafeFetchError::EmptyDnsResolution => {
                error_response(
                    StatusCode::BAD_GATEWAY,
                    "upstream_dns_error",
                    sf.to_string(),
                    true,
                )
            }
            SafeFetchError::HttpClient(msg) => {
                let is_timeout = msg.to_ascii_lowercase().contains("timeout");
                if is_timeout {
                    error_response(StatusCode::GATEWAY_TIMEOUT, "upstream_timeout", msg, true)
                } else {
                    error_response(StatusCode::BAD_GATEWAY, "upstream_error", msg, true)
                }
            }
        },
    }
}

async fn egress_call_handler(
    State(state): State<EgressState>,
    incoming_headers: HeaderMap,
    payload: Result<Json<EgressCallRequest>, JsonRejection>,
) -> Response {
    if let Some(auth_resp) = verify_internal_auth(&state.auth, &incoming_headers) {
        return auth_resp;
    }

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

    // 4. Reject forbidden or malformed caller headers (Authorization, Cookie, Host, X-Forwarded-*, Proxy-*, X-Swarm-*).
    if req.headers.len() > MAX_CALLER_HEADERS {
        return error_response(
            StatusCode::BAD_REQUEST,
            "too_many_headers",
            format!("caller supplied more than {MAX_CALLER_HEADERS} headers"),
            false,
        );
    }
    let mut safe_caller_headers: Vec<(String, String)> = Vec::with_capacity(req.headers.len() + 1);
    let mut caller_content_type: Option<String> = None;
    for (raw_name, raw_value) in &req.headers {
        let name_trimmed = raw_name.trim();
        if is_forbidden_caller_header(name_trimmed) {
            return error_response(
                StatusCode::BAD_REQUEST,
                "forbidden_header",
                format!("caller header {name_trimmed:?} is forbidden"),
                false,
            );
        }
        if name_trimmed.contains(['\r', '\n']) || raw_value.contains(['\r', '\n']) {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_header",
                "header name or value contains CR/LF characters",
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
        if name_trimmed.eq_ignore_ascii_case("content-type") {
            caller_content_type = Some(raw_value.trim().to_string());
        }
        safe_caller_headers.push((name_trimmed.to_string(), raw_value.trim().to_string()));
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

    // 6. Build ExternalProviderPolicy (with server-side secret ONLY) and construct/re-verify URL.
    let policy = provider.build_policy(&state.secrets);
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
        Err(PathBuildError::PolicyBlocked(err)) => return map_external_fetch_error(err),
    };

    // 7. Execute bounded, DNS-pinned outbound call via hardened safe-http-fetch.
    let started = Instant::now();
    let resp = match safe_request_with_policy(
        http_method,
        target_url.as_str(),
        &policy,
        &safe_caller_headers,
        request_body_bytes.as_deref(),
        Some(EGRESS_USER_AGENT),
    )
    .await
    {
        Ok(r) => r,
        Err(err) => return map_external_fetch_error(err),
    };

    let latency_ms = started.elapsed().as_millis() as u64;
    let bytes_read = resp.body.len();
    let body = match serde_json::from_slice::<serde_json::Value>(&resp.body) {
        Ok(json_val) => json_val,
        Err(_) => serde_json::Value::String(String::from_utf8_lossy(&resp.body).into_owned()),
    };

    (
        StatusCode::OK,
        Json(EgressCallResponse {
            status: resp.status,
            body,
            bytes_read,
            actual_cost_micro_usdc: provider.spec.unit_cost_micro_usdc,
            latency_ms,
            provider_id: provider.spec.provider_id.clone(),
        }),
    )
        .into_response()
}
