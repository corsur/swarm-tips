//! Axum WebSocket server for `mcp-code-sandbox`.
//!
//! Exposes strictly:
//! - `GET /health` -> `200 OK { "status": "ok", "engine": "wasmtime-quickjs" }`
//! - `GET /v1/run`  -> WebSocket upgrade running one isolated script execution

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use jsonwebtoken::jwk::{AlgorithmParameters, JwkSet, KeyAlgorithm, PublicKeyUse};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use tokio::sync::{mpsc, Semaphore};
use tracing::{debug, warn};

use crate::engine::SandboxEngine;
use crate::protocol::{
    HealthResponse, SandboxToHostFrame, StartRequest, ToolResultFrame, MAX_WS_MESSAGE_BYTES,
};

/// Default concurrency bulkhead across simultaneous WebSocket runs on one pod.
pub const DEFAULT_MAX_CONCURRENT_RUNS: usize = 16;

/// Hard upper bound on simultaneous WebSocket runs on one pod (`P3-L2`).
pub const MAX_CONCURRENT_RUNS_CEILING: usize = 64;

/// Handshake deadline waiting for the initial `Start` frame after WS upgrade.
const START_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Per-frame outbound WebSocket write timeout preventing slow-reader slot exhaustion (`P3-H4`).
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

const GOOGLE_OIDC_ISSUERS: &[&str] = &["https://accounts.google.com", "accounts.google.com"];
const MAX_OIDC_TOKEN_BYTES: usize = 16 * 1024;
const OIDC_CLOCK_SKEW_SECS: i64 = 60;

#[derive(Debug, Deserialize)]
struct GoogleOidcClaims {
    iss: String,
    aud: String,
    exp: i64,
    #[serde(default)]
    nbf: Option<i64>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<bool>,
}

/// Authentication policy for `GET /v1/run` on `mcp-code-sandbox`.
///
/// Architectural boundary: in production `mcp-code-sandbox` runs inside the
/// deny-all-egress `lean-sandbox-vpc` (`egress = ALL_TRAFFIC`, no NAT, Private
/// Google Access off), so it MUST NEVER make outbound HTTPS requests (including
/// live JWKS fetches). Cloud Run GFE cryptographically verifies the Google
/// RS256 OIDC signature + authoritative `roles/run.invoker` IAM before ingress,
/// and `CloudRunIam` enforces defense-in-depth in-process verification of the
/// forwarded JWT (`alg == RS256`, non-empty `kid`, Google `iss`, `exp`/`nbf`,
/// `email_verified == true`, plus pinned `aud` and caller `email` when
/// configured, and full cryptographic RS256 signature verification whenever
/// offline static JWKS keys are supplied).
#[derive(Clone, Default)]
pub enum SandboxAuthPolicy {
    /// Local / unit-test mode only (no Bearer validation).
    #[default]
    Disabled,
    /// Cloud Run IAM OIDC verification (zero outbound network calls).
    CloudRunIam {
        expected_audience: Option<String>,
        allowed_caller_sa: Option<String>,
        static_keys: Option<Arc<BTreeMap<String, DecodingKey>>>,
    },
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

    /// Build `SandboxAuthPolicy` from standard Cloud Run env vars (`SANDBOX_AUTH_MODE`,
    /// `SANDBOX_OIDC_AUDIENCE`, `SANDBOX_ALLOWED_CALLER_SA`, optional `SANDBOX_OIDC_JWKS_JSON`).
    pub fn from_env() -> anyhow::Result<Self> {
        let mode = std::env::var("SANDBOX_AUTH_MODE")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if mode != "cloud_run_iam" {
            return Ok(Self::Disabled);
        }
        let expected_audience = std::env::var("SANDBOX_OIDC_AUDIENCE")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let allowed_caller_sa = std::env::var("SANDBOX_ALLOWED_CALLER_SA")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let static_keys = match std::env::var("SANDBOX_OIDC_JWKS_JSON") {
            Ok(raw) if !raw.trim().is_empty() => Some(Arc::new(Self::parse_jwks_json(&raw)?)),
            _ => None,
        };
        Ok(Self::CloudRunIam {
            expected_audience,
            allowed_caller_sa,
            static_keys,
        })
    }

    pub fn is_enforced(&self) -> bool {
        !matches!(self, Self::Disabled)
    }

    pub fn verify_headers(&self, headers: &axum::http::HeaderMap) -> Result<(), &'static str> {
        let Self::CloudRunIam {
            expected_audience,
            allowed_caller_sa,
            static_keys,
        } = self
        else {
            return Ok(());
        };

        let raw_auth = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .ok_or("missing Cloud Run IAM OIDC Bearer token")?;
        let token = raw_auth
            .strip_prefix("Bearer ")
            .or_else(|| raw_auth.strip_prefix("bearer "))
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or("missing Cloud Run IAM OIDC Bearer token")?;
        if token.len() > MAX_OIDC_TOKEN_BYTES {
            return Err("OIDC Bearer token exceeds maximum allowed size");
        }

        let header = jsonwebtoken::decode_header(token)
            .map_err(|_| "malformed Cloud Run IAM OIDC JWT header")?;
        if header.alg != Algorithm::RS256 {
            return Err("OIDC JWT must use RS256 algorithm");
        }
        let kid = header
            .kid
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .ok_or("OIDC JWT missing key id (kid)")?;

        let claims: GoogleOidcClaims = if let Some(keys) = static_keys {
            let key = keys
                .get(kid)
                .ok_or("OIDC JWT signed by unknown key id (kid)")?;
            let mut validation = Validation::new(Algorithm::RS256);
            validation.set_issuer(GOOGLE_OIDC_ISSUERS);
            validation.validate_exp = true;
            validation.validate_nbf = true;
            validation.leeway = OIDC_CLOCK_SKEW_SECS as u64;
            if let Some(aud) = expected_audience {
                validation.set_audience(&[aud.as_str()]);
            } else {
                validation.validate_aud = false;
            }
            jsonwebtoken::decode::<GoogleOidcClaims>(token, key, &validation)
                .map_err(|_| "OIDC JWT signature or claims verification failed")?
                .claims
        } else {
            // Air-gapped deny-all VPC mode: Cloud Run GFE has already verified the
            // Google RS256 signature + `roles/run.invoker` IAM; validate JWT
            // structure, issuer, expiry, audience, and caller SA in-process.
            let mut parts = token.split('.');
            let (_h, payload_b64, sig_b64) =
                match (parts.next(), parts.next(), parts.next(), parts.next()) {
                    (Some(h), Some(p), Some(s), None)
                        if !h.is_empty() && !p.is_empty() && !s.is_empty() =>
                    {
                        (h, p, s)
                    }
                    _ => return Err("malformed Cloud Run IAM OIDC JWT"),
                };
            if base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(sig_b64)
                .is_err()
            {
                return Err("malformed Cloud Run IAM OIDC JWT signature encoding");
            }
            let payload_bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload_b64)
                .map_err(|_| "malformed Cloud Run IAM OIDC JWT payload")?;
            let parsed: GoogleOidcClaims = serde_json::from_slice(&payload_bytes)
                .map_err(|_| "malformed Cloud Run IAM OIDC JWT claims")?;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if !GOOGLE_OIDC_ISSUERS.contains(&parsed.iss.as_str()) {
                return Err("OIDC JWT issuer is not Google");
            }
            if parsed.exp.saturating_add(OIDC_CLOCK_SKEW_SECS) < now {
                return Err("OIDC JWT is expired");
            }
            if let Some(nbf) = parsed.nbf {
                if nbf.saturating_sub(OIDC_CLOCK_SKEW_SECS) > now {
                    return Err("OIDC JWT is not yet valid");
                }
            }
            if let Some(aud) = expected_audience {
                if parsed.aud != *aud {
                    return Err("OIDC JWT audience mismatch");
                }
            }
            parsed
        };

        if claims.email_verified != Some(true) {
            return Err("OIDC JWT caller email is not verified");
        }
        if let Some(expected_sa) = allowed_caller_sa {
            match claims.email.as_deref() {
                Some(email) if email.eq_ignore_ascii_case(expected_sa) => {}
                _ => return Err("OIDC JWT caller service account is not allowed"),
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<SandboxEngine>,
    pub run_slots: Arc<Semaphore>,
    pub server_ceilings: crate::protocol::SandboxRunLimits,
    /// Authentication policy enforced on `GET /v1/run` (`P3-L2` / OIDC claim + optional static-JWKS RS256).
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
            auth_policy: SandboxAuthPolicy::Disabled,
        }
    }

    pub fn with_require_bearer(mut self, require_bearer: bool) -> Self {
        self.auth_policy = if require_bearer {
            SandboxAuthPolicy::CloudRunIam {
                expected_audience: None,
                allowed_caller_sa: None,
                static_keys: None,
            }
        } else {
            SandboxAuthPolicy::Disabled
        };
        self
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
    headers: axum::http::HeaderMap,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    if let Err(reason) = state.auth_policy.verify_headers(&headers) {
        warn!(reason, "rejected mcp-code-sandbox /v1/run caller");
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": "unauthorized",
                "message": reason,
                "retryable": false
            })),
        )
            .into_response();
    }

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
    use std::net::SocketAddr;
    use tracing::info;

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(8080);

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

    let auth_policy = SandboxAuthPolicy::from_env()?;
    let require_bearer = auth_policy.is_enforced();

    let engine = SandboxEngine::new().context("failed to initialize SandboxEngine")?;
    let ceilings = crate::protocol::SandboxRunLimits::from_env();
    let state = AppState::with_ceilings(engine, max_concurrent_runs, ceilings.clone())
        .with_auth_policy(auth_policy);
    let app = build_router(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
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
    use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
    use aws_lc_rs::rsa::{KeyPair, KeySize};
    use axum::http::header::AUTHORIZATION;
    use axum::http::{HeaderMap, HeaderValue};
    use jsonwebtoken::{EncodingKey, Header};

    fn generate_rs256_pair(kid: &str) -> (EncodingKey, String) {
        let _ = jsonwebtoken::crypto::aws_lc::DEFAULT_PROVIDER.install_default();
        let kp = KeyPair::generate(KeySize::Rsa2048).expect("generate ephemeral rsa-2048");
        let pkcs8 = AsDer::<Pkcs8V1Der<'static>>::as_der(&kp).expect("pkcs8 der");
        let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
        let mut pem = String::from(concat!("-----BEGIN ", "PRIVATE KEY-----\n"));
        for chunk in b64.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(chunk).expect("ascii b64"));
            pem.push('\n');
        }
        pem.push_str(concat!("-----END ", "PRIVATE KEY-----\n"));
        let enc = EncodingKey::from_rsa_pem(pem.as_bytes()).expect("rsa encoding key");
        let mut jwk = jsonwebtoken::jwk::Jwk::from_encoding_key(&enc, Algorithm::RS256)
            .expect("extract rsa jwk");
        jwk.common.key_id = Some(kid.to_string());
        jwk.common.public_key_use = Some(PublicKeyUse::Signature);
        jwk.common.key_algorithm = Some(KeyAlgorithm::RS256);
        let jwks_json = serde_json::json!({ "keys": [jwk] }).to_string();
        (enc, jwks_json)
    }

    fn bearer_headers(token: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).expect("header"),
        );
        h
    }

    fn now_secs() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_secs() as i64
    }

    fn sign_claims(enc: &EncodingKey, kid: &str, claims: &serde_json::Value) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(kid.to_string());
        jsonwebtoken::encode(&header, claims, enc).expect("sign rs256 jwt")
    }

    #[test]
    fn cloud_run_iam_policy_enforces_rs256_jwt_claims_and_static_jwks_signature() {
        let (enc, jwks_json) = generate_rs256_pair("sandbox-kid-1");
        let keys = SandboxAuthPolicy::parse_jwks_json(&jwks_json).expect("parse jwks");
        let aud = "https://mcp-code-sandbox-example.a.run.app";
        let sa = "backend@coordination-game-prod.iam.gserviceaccount.com";

        let crypto_policy = SandboxAuthPolicy::CloudRunIam {
            expected_audience: Some(aud.to_string()),
            allowed_caller_sa: Some(sa.to_string()),
            static_keys: Some(Arc::new(keys)),
        };
        let gfe_policy = SandboxAuthPolicy::CloudRunIam {
            expected_audience: Some(aud.to_string()),
            allowed_caller_sa: Some(sa.to_string()),
            static_keys: None,
        };

        let valid_token = sign_claims(
            &enc,
            "sandbox-kid-1",
            &serde_json::json!({
                "iss": "https://accounts.google.com",
                "aud": aud,
                "exp": now_secs() + 300,
                "email": sa,
                "email_verified": true,
            }),
        );
        assert!(crypto_policy
            .verify_headers(&bearer_headers(&valid_token))
            .is_ok());
        assert!(gfe_policy
            .verify_headers(&bearer_headers(&valid_token))
            .is_ok());

        // Garbage / non-JWT bearer must be rejected (closing has_non_empty_bearer gap).
        assert!(gfe_policy
            .verify_headers(&bearer_headers("not-a-jwt"))
            .is_err());

        // Tampered signature must be rejected by static-JWKS RS256 verification.
        let mut parts: Vec<&str> = valid_token.split('.').collect();
        parts[2] = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let tampered = parts.join(".");
        assert!(crypto_policy
            .verify_headers(&bearer_headers(&tampered))
            .is_err());

        // Expired token rejected.
        let expired = sign_claims(
            &enc,
            "sandbox-kid-1",
            &serde_json::json!({
                "iss": "https://accounts.google.com",
                "aud": aud,
                "exp": now_secs() - 600,
                "email": sa,
                "email_verified": true,
            }),
        );
        assert!(crypto_policy
            .verify_headers(&bearer_headers(&expired))
            .is_err());
        assert!(gfe_policy
            .verify_headers(&bearer_headers(&expired))
            .is_err());

        // Wrong audience & wrong service account rejected.
        let wrong_aud = sign_claims(
            &enc,
            "sandbox-kid-1",
            &serde_json::json!({
                "iss": "https://accounts.google.com",
                "aud": "https://wrong.a.run.app",
                "exp": now_secs() + 300,
                "email": sa,
                "email_verified": true,
            }),
        );
        assert!(gfe_policy
            .verify_headers(&bearer_headers(&wrong_aud))
            .is_err());

        let wrong_sa = sign_claims(
            &enc,
            "sandbox-kid-1",
            &serde_json::json!({
                "iss": "https://accounts.google.com",
                "aud": aud,
                "exp": now_secs() + 300,
                "email": "attacker@coordination-game-prod.iam.gserviceaccount.com",
                "email_verified": true,
            }),
        );
        assert!(crypto_policy
            .verify_headers(&bearer_headers(&wrong_sa))
            .is_err());
        assert!(gfe_policy
            .verify_headers(&bearer_headers(&wrong_sa))
            .is_err());

        // HS256 / non-RS256 token rejected.
        let hs_token = jsonwebtoken::encode(
            &Header::new(Algorithm::HS256),
            &serde_json::json!({
                "iss": "https://accounts.google.com",
                "aud": aud,
                "exp": now_secs() + 300,
                "email": sa,
                "email_verified": true,
            }),
            &EncodingKey::from_secret(b"secret"),
        )
        .expect("hs256");
        assert!(gfe_policy
            .verify_headers(&bearer_headers(&hs_token))
            .is_err());
    }
}
