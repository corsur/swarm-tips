//! Single outbound internal WebSocket RPC client for `mcp-server` -> `mcp-code-sandbox`.
//!
//! Security boundary:
//! - Optional `bearer_id_token` (GCP OIDC ID token for Cloud Run IAM invocation) is
//!   attached ONLY to the HTTP WebSocket upgrade `Authorization` header.
//! - Caller/user JWTs NEVER leave `mcp-server` or enter any WebSocket frame; tool
//!   callbacks execute locally inside `mcp-server` via the `on_tool_call` closure.
//! - Host-side defense-in-depth blocks recursive `execute_code` and enforces
//!   `max_tool_calls`, `max_concurrent_subcalls <= 2`, and wall-clock deadline.

use std::collections::HashSet;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::stream::FuturesUnordered;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{HeaderValue, AUTHORIZATION};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;

use crate::protocol::{
    SandboxToHostFrame, StartRequest, ToolResultFrame, HARD_MAX_SCRIPT_BYTES, MAX_WS_MESSAGE_BYTES,
};

/// Cold-start WebSocket handshake + `Start` frame timeout (`20s`).
///
/// Covers Cloud Run Gen2 scale-to-zero cold starts (`~12.5s` observed) while remaining
/// well inside `crate::auth::MAX_TIMESTAMP_SKEW_SECS` (`60s`). Kept strictly separate
/// from the post-connect script wall-clock timer so container boot time neither eats
/// into nor extends user script execution.
pub const WS_CONNECT_TIMEOUT_MS: u64 = 20_000;
/// Grace period added on top of `limits.wall_clock_ms` for post-connect client-side WS timeout.
pub const CLIENT_TIMEOUT_GRACE_MS: u64 = 2_000;
/// Maximum rejected `CallTool` frames tolerated before aborting a misbehaving sandbox (`P3-H5`).
const MAX_REJECTED_CALL_FRAMES: usize = 4;
/// Maximum non-text control frames (Ping/Pong) tolerated before aborting (`P3-M4`).
const MAX_CONTROL_FRAMES: usize = 32;
/// Maximum `id` length accepted on `CallTool` frames (`P3-H5`).
const MAX_CALL_ID_BYTES: usize = 64;
/// Maximum `name` length accepted on `CallTool` frames (`P3-H5`).
const MAX_TOOL_NAME_BYTES: usize = 128;
/// Maximum error/message string length kept from sandbox `Done` or trace frames (`P3-H5`/`P3-H8`).
const MAX_ERROR_MESSAGE_BYTES: usize = 256;

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

/// Single tool invocation record returned in [`SandboxRunOutcome::tool_trace`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolTraceEntry {
    pub id: String,
    pub name: String,
    pub ok: bool,
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Complete terminal outcome returned by [`SandboxClient::run`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SandboxRunOutcome {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub fuel_consumed: u64,
    pub elapsed_ms: u64,
    pub tool_calls_made: u32,
    pub tool_trace: Vec<ToolTraceEntry>,
}

/// Typed transport/protocol failure returned by [`SandboxClient`].
///
/// Separates pre-dispatch errors (where no user script ever ran, so callers may
/// safely refund daily free-preview quota and prepaid compute reservations) from
/// post-`Start` mid-session errors (where the script was already dispatched and
/// may have consumed compute or invoked tools, so callers MUST NOT refund quota
/// or grant free retries).
#[derive(Debug)]
pub enum SandboxError {
    /// Failed before the `Start` frame was dispatched (URL/header validation,
    /// cleartext OIDC guard, Ed25519 signing, TCP/TLS/WS upgrade rejection,
    /// connect timeout, or `Start` send failure).
    PreDispatch(anyhow::Error),
    /// Failed after `Start` was dispatched (premature socket close, Close frame
    /// before `Done`, read error, malformed/oversized/duplicate frame, control-frame
    /// limit, or rejected-call limit).
    MidSession {
        source: anyhow::Error,
        elapsed_ms: u64,
    },
}

impl SandboxError {
    pub fn is_pre_dispatch(&self) -> bool {
        matches!(self, Self::PreDispatch(_))
    }

    pub fn elapsed_ms(&self) -> u64 {
        match self {
            Self::PreDispatch(_) => 0,
            Self::MidSession { elapsed_ms, .. } => *elapsed_ms,
        }
    }
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PreDispatch(err) => write!(f, "{err:#}"),
            Self::MidSession { source, .. } => write!(f, "{source:#}"),
        }
    }
}

impl std::error::Error for SandboxError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::PreDispatch(err) => Some(err.as_ref()),
            Self::MidSession { source, .. } => Some(source.as_ref()),
        }
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "[::1]" | "::1"
    )
}

/// Normalize a sandbox base URL or full WS URL into a strict `ws://` or `wss://` `/v1/run` endpoint.
///
/// `P3-H6`: Parses strictly with `http::Uri`, rejects embedded credentials (`@`), query strings,
/// fragments, and unsupported schemes without echoing credentials in errors.
pub fn normalize_ws_run_url(endpoint_url: &str) -> Result<String> {
    let trimmed = endpoint_url.trim();
    if trimmed.is_empty() {
        bail!("sandbox endpoint_url must not be empty");
    }
    if trimmed.contains('#') {
        bail!("sandbox endpoint_url must not contain a fragment");
    }

    let uri: http::Uri = trimmed
        .parse()
        .map_err(|_| anyhow!("invalid sandbox endpoint_url syntax"))?;
    let scheme = uri
        .scheme_str()
        .ok_or_else(|| anyhow!("sandbox endpoint_url missing scheme"))?;
    let ws_scheme = match scheme {
        "https" | "wss" => "wss",
        "http" | "ws" => "ws",
        other => bail!("unsupported sandbox endpoint_url scheme: {other}"),
    };
    let authority = uri
        .authority()
        .ok_or_else(|| anyhow!("sandbox endpoint_url missing host authority"))?;
    if authority.as_str().contains('@') {
        bail!("sandbox endpoint_url must not contain embedded userinfo credentials");
    }
    if uri.query().is_some() {
        bail!("sandbox endpoint_url must not contain a query string");
    }
    let path_clean = uri.path().trim_end_matches('/');
    let normalized_path = if path_clean.is_empty() {
        "/v1/run".to_string()
    } else if path_clean.ends_with("/v1/run") {
        path_clean.to_string()
    } else {
        format!("{path_clean}/v1/run")
    };

    Ok(format!("{ws_scheme}://{authority}{normalized_path}"))
}

#[derive(Default)]
struct SharedSessionAudit {
    host_calls_seen: u32,
    tool_trace: Vec<ToolTraceEntry>,
    in_flight_meta: Vec<(String, String)>,
}

/// Stateless WebSocket RPC client for invoking `mcp-code-sandbox`.
pub struct SandboxClient;

impl SandboxClient {
    /// Execute `start` against `endpoint_url` (`wss://.../v1/run` or `ws://127.0.0.1:.../v1/run`).
    pub async fn run<F, Fut>(
        endpoint_url: &str,
        bearer_id_token: Option<&str>,
        start: StartRequest,
        on_tool_call: F,
    ) -> std::result::Result<SandboxRunOutcome, SandboxError>
    where
        F: Fn(String, Value) -> Fut + Sync,
        Fut: Future<Output = Result<Value, String>> + Send,
    {
        Self::run_with_id(
            endpoint_url,
            bearer_id_token,
            start,
            move |_id, name, args| on_tool_call(name, args),
        )
        .await
    }

    /// Execute `start`, passing `(call_id, tool_name, args)` into `on_tool_call` so callers can
    /// correlate per-call metadata (such as deduplication tags) strictly by `call_id` (`P3-L3`).
    ///
    /// Automatically attaches `X-Sandbox-Timestamp` and `X-Sandbox-Signature` headers when
    /// `SANDBOX_CALLER_ED25519_SEED` is configured in the environment.
    pub async fn run_with_id<F, Fut>(
        endpoint_url: &str,
        bearer_id_token: Option<&str>,
        start: StartRequest,
        on_tool_call: F,
    ) -> std::result::Result<SandboxRunOutcome, SandboxError>
    where
        F: Fn(String, String, Value) -> Fut + Sync,
        Fut: Future<Output = Result<Value, String>> + Send,
    {
        let env_signing_key = crate::auth::signing_key_from_env()
            .map_err(|msg| SandboxError::PreDispatch(anyhow::Error::msg(msg)))?;
        Self::run_with_id_and_signing_key(
            endpoint_url,
            bearer_id_token,
            env_signing_key.as_ref(),
            start,
            on_tool_call,
        )
        .await
    }

    /// Execute `start` with an explicit optional Ed25519 caller signing key (`P1-01`),
    /// attaching `X-Sandbox-Timestamp` and `X-Sandbox-Signature` alongside any Cloud Run IAM
    /// `Authorization: Bearer` OIDC token.
    pub async fn run_with_id_and_signing_key<F, Fut>(
        endpoint_url: &str,
        bearer_id_token: Option<&str>,
        signing_key: Option<&ed25519_dalek::SigningKey>,
        start: StartRequest,
        on_tool_call: F,
    ) -> std::result::Result<SandboxRunOutcome, SandboxError>
    where
        F: Fn(String, String, Value) -> Fut + Sync,
        Fut: Future<Output = Result<Value, String>> + Send,
    {
        Self::run_with_timeouts(
            endpoint_url,
            bearer_id_token,
            signing_key,
            start,
            Duration::from_millis(WS_CONNECT_TIMEOUT_MS),
            Duration::from_millis(CLIENT_TIMEOUT_GRACE_MS),
            on_tool_call,
        )
        .await
    }

    async fn run_with_timeouts<F, Fut>(
        endpoint_url: &str,
        bearer_id_token: Option<&str>,
        signing_key: Option<&ed25519_dalek::SigningKey>,
        mut start: StartRequest,
        connect_timeout: Duration,
        client_timeout_grace: Duration,
        on_tool_call: F,
    ) -> std::result::Result<SandboxRunOutcome, SandboxError>
    where
        F: Fn(String, String, Value) -> Fut + Sync,
        Fut: Future<Output = Result<Value, String>> + Send,
    {
        if start.script.is_empty() {
            return Ok(SandboxRunOutcome {
                ok: false,
                value: None,
                error: Some("invalid_script".to_string()),
                message: Some("script must not be empty".to_string()),
                fuel_consumed: 0,
                elapsed_ms: 0,
                tool_calls_made: 0,
                tool_trace: Vec::new(),
            });
        }
        if start.script.len() > HARD_MAX_SCRIPT_BYTES {
            return Ok(SandboxRunOutcome {
                ok: false,
                value: None,
                error: Some("script_too_large".to_string()),
                message: Some(format!(
                    "script length {} bytes exceeds hard limit of {} bytes",
                    start.script.len(),
                    HARD_MAX_SCRIPT_BYTES
                )),
                fuel_consumed: 0,
                elapsed_ms: 0,
                tool_calls_made: 0,
                tool_trace: Vec::new(),
            });
        }

        // Clamp limits and strip `execute_code` before sending Start over the wire.
        let limits = start.limits.clamp_to_hard_limits();
        start.limits = limits.clone();
        if start.op.is_none() {
            start.op = Some("start".to_string());
        }
        start
            .available_tools
            .retain(|t| !t.is_empty() && t != "execute_code");

        let ws_url = normalize_ws_run_url(endpoint_url).map_err(SandboxError::PreDispatch)?;
        let parsed_ws: http::Uri = ws_url.parse().map_err(|_| {
            SandboxError::PreDispatch(anyhow!("invalid normalized sandbox WebSocket URL"))
        })?;
        let host = parsed_ws.host().unwrap_or_default();

        // P3-H6: NEVER transmit a GCP OIDC Bearer token over cleartext `ws://` to non-loopback hosts.
        let clean_token = bearer_id_token.map(str::trim).filter(|t| !t.is_empty());
        if clean_token.is_some() && parsed_ws.scheme_str() != Some("wss") && !is_loopback_host(host)
        {
            return Err(SandboxError::PreDispatch(anyhow!(
                "refusing to transmit OIDC bearer token over cleartext WebSocket to non-loopback host"
            )));
        }

        let mut req = ws_url
            .as_str()
            .into_client_request()
            .context("invalid sandbox WebSocket request")
            .map_err(SandboxError::PreDispatch)?;

        if let Some(token) = clean_token {
            let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
                .context("invalid bearer_id_token header value")
                .map_err(SandboxError::PreDispatch)?;
            value.set_sensitive(true);
            req.headers_mut().insert(AUTHORIZATION, value);
        }

        if let Some(sk) = signing_key {
            let method = req.method().as_str().to_string();
            let path_and_query = req
                .uri()
                .path_and_query()
                .map(|pq| pq.as_str())
                .unwrap_or("/")
                .to_string();
            let ts = crate::auth::current_unix_secs();
            crate::auth::attach_signature_headers(
                req.headers_mut(),
                sk,
                &method,
                &path_and_query,
                &[],
                ts,
            )
            .map_err(SandboxError::PreDispatch)?;
        }

        // P3-H5: Enforce strict 256 KiB tungstenite frame/message cap so a compromised sandbox
        // cannot OOM `combined-api` with tungstenite's default 64 MiB frame buffer.
        let mut ws_cfg = WebSocketConfig::default();
        ws_cfg.max_message_size = Some(MAX_WS_MESSAGE_BYTES);
        ws_cfg.max_frame_size = Some(MAX_WS_MESSAGE_BYTES);

        let allowed_set: HashSet<String> = start.available_tools.iter().cloned().collect();
        let start_json = serde_json::to_string(&start)
            .context("failed to serialize Start frame")
            .map_err(SandboxError::PreDispatch)?;

        // Phase 1: Establish WebSocket upgrade and dispatch the `Start` frame under a
        // dedicated `connect_timeout` so Cloud Run scale-to-zero cold starts (~12.5s)
        // never fail short-budget scripts as `wall_clock_timeout`, and connect failures
        // surface strictly as `SandboxError::PreDispatch` (safe to refund quota/credit).
        let ws_stream = tokio::time::timeout(connect_timeout, async {
            let (mut ws_stream, _resp) =
                tokio_tungstenite::connect_async_with_config(req, Some(ws_cfg), false)
                    .await
                    .map_err(|e| match e {
                        tokio_tungstenite::tungstenite::Error::Http(resp) => anyhow!(
                            "sandbox WebSocket upgrade rejected with HTTP {}",
                            resp.status().as_u16()
                        ),
                        other => {
                            anyhow!("failed to connect to mcp-code-sandbox WebSocket: {other}")
                        }
                    })?;
            ws_stream
                .send(Message::Text(start_json.into()))
                .await
                .context("failed to send Start frame to sandbox")?;
            Ok::<_, anyhow::Error>(ws_stream)
        })
        .await
        .map_err(|_| {
            SandboxError::PreDispatch(anyhow!(
                "timed out connecting to mcp-code-sandbox WebSocket after {}ms",
                connect_timeout.as_millis()
            ))
        })?
        .map_err(SandboxError::PreDispatch)?;

        // Phase 2: Start the strict post-connect script wall-clock timer ONLY after the
        // WebSocket handshake has completed and `Start` has been sent so cold starts can
        // never reduce or extend user script execution beyond `wall_clock_ms + grace`.
        let started = Instant::now();
        let overall_timeout =
            Duration::from_millis(limits.wall_clock_ms).saturating_add(client_timeout_grace);
        let audit = Arc::new(Mutex::new(SharedSessionAudit::default()));

        let result = tokio::time::timeout(
            overall_timeout,
            Self::drive_ws_session(
                ws_stream,
                allowed_set,
                limits,
                &on_tool_call,
                Arc::clone(&audit),
            ),
        )
        .await;

        match result {
            Ok(Ok(outcome)) => Ok(outcome),
            Ok(Err(source)) => Err(SandboxError::MidSession {
                source,
                elapsed_ms: started.elapsed().as_millis() as u64,
            }),
            Err(_) => {
                // P3-M4: Preserve all executed and in-flight tool calls in the audit trail on timeout.
                let (host_calls_seen, mut tool_trace) = match audit.lock() {
                    Ok(mut g) => {
                        let abandoned = std::mem::take(&mut g.in_flight_meta);
                        for (id, name) in abandoned {
                            g.tool_trace.push(ToolTraceEntry {
                                id,
                                name,
                                ok: false,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                                error: Some("aborted_on_client_timeout".to_string()),
                            });
                        }
                        (g.host_calls_seen, std::mem::take(&mut g.tool_trace))
                    }
                    Err(_) => (0, Vec::new()),
                };
                if tool_trace.len() > 64 {
                    tool_trace.truncate(64);
                }
                Ok(SandboxRunOutcome {
                    ok: false,
                    value: None,
                    error: Some("wall_clock_timeout".to_string()),
                    message: Some("sandbox WebSocket RPC exceeded client timeout".to_string()),
                    fuel_consumed: 0,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    tool_calls_made: host_calls_seen,
                    tool_trace,
                })
            }
        }
    }

    async fn drive_ws_session<F, Fut>(
        ws_stream: tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        allowed_set: HashSet<String>,
        limits: crate::protocol::SandboxRunLimits,
        on_tool_call: &F,
        audit: Arc<Mutex<SharedSessionAudit>>,
    ) -> Result<SandboxRunOutcome>
    where
        F: Fn(String, String, Value) -> Fut + Sync,
        Fut: Future<Output = Result<Value, String>> + Send,
    {
        let (mut ws_tx, mut ws_rx) = ws_stream.split();

        type PendingToolFut<'a> =
            Pin<Box<dyn Future<Output = (String, String, u64, Result<Value, String>)> + Send + 'a>>;
        let mut inflight: FuturesUnordered<PendingToolFut<'_>> = FuturesUnordered::new();
        let mut seen_call_ids: HashSet<String> = HashSet::new();
        let mut rejected_frames: usize = 0;
        let mut control_frames: usize = 0;

        let max_conc = limits.max_concurrent_subcalls as usize;

        loop {
            tokio::select! {
                Some((id, name, call_elapsed_ms, outcome)) = inflight.next(), if !inflight.is_empty() => {
                    if let Ok(mut g) = audit.lock() {
                        g.in_flight_meta.retain(|(fid, _)| fid != &id);
                    }
                    let frame = match outcome {
                        Ok(result_val) => {
                            if let Ok(mut g) = audit.lock() {
                                g.tool_trace.push(ToolTraceEntry {
                                    id: id.clone(),
                                    name,
                                    ok: true,
                                    elapsed_ms: call_elapsed_ms,
                                    error: None,
                                });
                            }
                            ToolResultFrame {
                                op: "tool_result".to_string(),
                                id,
                                ok: true,
                                result: Some(result_val),
                                error: None,
                            }
                        }
                        Err(err_msg) => {
                            let bounded_err = truncate_utf8(&err_msg, MAX_ERROR_MESSAGE_BYTES);
                            if let Ok(mut g) = audit.lock() {
                                g.tool_trace.push(ToolTraceEntry {
                                    id: id.clone(),
                                    name,
                                    ok: false,
                                    elapsed_ms: call_elapsed_ms,
                                    error: Some(bounded_err.clone()),
                                });
                            }
                            ToolResultFrame {
                                op: "tool_result".to_string(),
                                id,
                                ok: false,
                                result: None,
                                error: Some(bounded_err),
                            }
                        }
                    };
                    let payload = serde_json::to_string(&frame)
                        .context("failed to serialize tool_result frame")?;
                    ws_tx
                        .send(Message::Text(payload.into()))
                        .await
                        .context("failed to send tool_result frame to sandbox")?;
                }
                maybe_msg = ws_rx.next() => {
                    let Some(msg_res) = maybe_msg else {
                        return Err(anyhow!("sandbox closed WebSocket before sending terminal done frame"));
                    };
                    let msg = msg_res.context("sandbox WebSocket read error")?;
                    let text = match msg {
                        Message::Text(t) => t,
                        Message::Close(_) => {
                            return Err(anyhow!("sandbox sent Close frame before terminal done frame"));
                        }
                        Message::Binary(_) => {
                            return Err(anyhow!("sandbox sent unexpected binary WebSocket frame"));
                        }
                        Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {
                            control_frames = control_frames.saturating_add(1);
                            if control_frames > MAX_CONTROL_FRAMES {
                                return Err(anyhow!("sandbox exceeded control frame limit"));
                            }
                            continue;
                        }
                    };

                    // P3-H5: Never reflect full raw wire frames into errors.
                    let frame: SandboxToHostFrame = serde_json::from_str(&text).map_err(|e| {
                        let preview = truncate_utf8(&text, 128);
                        anyhow!("malformed frame from sandbox ({e}): {preview}")
                    })?;

                    match frame {
                        SandboxToHostFrame::CallTool { id, name, args } => {
                            let trimmed_id = id.trim();
                            let trimmed_name = name.trim();
                            if trimmed_id.is_empty()
                                || trimmed_id.len() > MAX_CALL_ID_BYTES
                                || trimmed_name.is_empty()
                                || trimmed_name.len() > MAX_TOOL_NAME_BYTES
                            {
                                return Err(anyhow!("sandbox sent CallTool with invalid or oversized id/name"));
                            }
                            if !seen_call_ids.insert(trimmed_id.to_string()) {
                                return Err(anyhow!("sandbox sent duplicate CallTool id"));
                            }

                            let host_calls_seen = audit
                                .lock()
                                .map(|g| g.host_calls_seen)
                                .unwrap_or(u32::MAX);

                            let reject_reason: Option<&'static str> = if trimmed_name == "execute_code" {
                                Some("recursive_execute_code_blocked")
                            } else if !allowed_set.contains(trimmed_name) {
                                Some("tool_not_available")
                            } else if host_calls_seen >= limits.max_tool_calls {
                                Some("max_tool_calls_exceeded")
                            } else if inflight.len() >= max_conc {
                                Some("max_concurrent_subcalls_exceeded")
                            } else {
                                None
                            };

                            if let Some(reason) = reject_reason {
                                rejected_frames = rejected_frames.saturating_add(1);
                                if rejected_frames > MAX_REJECTED_CALL_FRAMES {
                                    return Err(anyhow!(
                                        "sandbox exceeded rejected CallTool frame limit ({MAX_REJECTED_CALL_FRAMES})"
                                    ));
                                }
                                if let Ok(mut g) = audit.lock() {
                                    g.tool_trace.push(ToolTraceEntry {
                                        id: trimmed_id.to_string(),
                                        name: trimmed_name.to_string(),
                                        ok: false,
                                        elapsed_ms: 0,
                                        error: Some(reason.to_string()),
                                    });
                                }
                                let reject = ToolResultFrame {
                                    op: "tool_result".to_string(),
                                    id: trimmed_id.to_string(),
                                    ok: false,
                                    result: None,
                                    error: Some(reason.to_string()),
                                };
                                ws_tx
                                    .send(Message::Text(serde_json::to_string(&reject)?.into()))
                                    .await?;
                                continue;
                            }

                            let clean_id = trimmed_id.to_string();
                            let clean_name = trimmed_name.to_string();
                            if let Ok(mut g) = audit.lock() {
                                g.host_calls_seen = g.host_calls_seen.saturating_add(1);
                                g.in_flight_meta.push((clean_id.clone(), clean_name.clone()));
                            }
                            let fut = on_tool_call(clean_id.clone(), clean_name.clone(), args);
                            inflight.push(Box::pin(async move {
                                let t0 = Instant::now();
                                let res = fut.await;
                                (clean_id, clean_name, t0.elapsed().as_millis() as u64, res)
                            }));
                        }
                        SandboxToHostFrame::Done {
                            ok,
                            value,
                            error,
                            message,
                            fuel_consumed,
                            elapsed_ms,
                            tool_calls_made: _,
                        } => {
                            let _ = ws_tx.send(Message::Close(None)).await;

                            // P3-H5 + P3-M4: Authoritative host call count, preserve any abandoned
                            // in-flight calls in trace, bound Done.value / error / message sizes.
                            let (host_calls_seen, tool_trace) = match audit.lock() {
                                Ok(mut g) => {
                                    let abandoned = std::mem::take(&mut g.in_flight_meta);
                                    for (fid, fname) in abandoned {
                                        g.tool_trace.push(ToolTraceEntry {
                                            id: fid,
                                            name: fname,
                                            ok: false,
                                            elapsed_ms: 0,
                                            error: Some("abandoned_before_done".to_string()),
                                        });
                                    }
                                    (g.host_calls_seen, std::mem::take(&mut g.tool_trace))
                                }
                                Err(_) => (0, Vec::new()),
                            };

                            let (final_ok, final_val, final_err, final_msg) = if ok {
                                let val_len = value
                                    .as_ref()
                                    .and_then(|v| serde_json::to_vec(v).ok())
                                    .map(|b| b.len())
                                    .unwrap_or(0);
                                if val_len > limits.max_return_bytes {
                                    (
                                        false,
                                        None,
                                        Some("return_too_large".to_string()),
                                        Some(format!(
                                            "sandbox return value ({val_len} bytes) exceeded max_return_bytes ({})",
                                            limits.max_return_bytes
                                        )),
                                    )
                                } else {
                                    (true, value, None, None)
                                }
                            } else {
                                (
                                    false,
                                    None,
                                    error.map(|e| truncate_utf8(&e, 64)),
                                    message.map(|m| truncate_utf8(&m, MAX_ERROR_MESSAGE_BYTES)),
                                )
                            };

                            return Ok(SandboxRunOutcome {
                                ok: final_ok,
                                value: final_val,
                                error: final_err,
                                message: final_msg,
                                fuel_consumed,
                                elapsed_ms,
                                tool_calls_made: host_calls_seen,
                                tool_trace,
                            });
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_ws_run_url_handles_http_https_ws_wss_and_blocks_userinfo_or_query() {
        assert_eq!(
            normalize_ws_run_url("https://mcp-code-sandbox-abc.a.run.app").unwrap(),
            "wss://mcp-code-sandbox-abc.a.run.app/v1/run"
        );
        assert_eq!(
            normalize_ws_run_url("https://mcp-code-sandbox-abc.a.run.app/").unwrap(),
            "wss://mcp-code-sandbox-abc.a.run.app/v1/run"
        );
        assert_eq!(
            normalize_ws_run_url("https://mcp-code-sandbox-abc.a.run.app/v1/run").unwrap(),
            "wss://mcp-code-sandbox-abc.a.run.app/v1/run"
        );
        assert_eq!(
            normalize_ws_run_url("http://127.0.0.1:8080").unwrap(),
            "ws://127.0.0.1:8080/v1/run"
        );
        assert_eq!(
            normalize_ws_run_url("ws://127.0.0.1:8080/v1/run").unwrap(),
            "ws://127.0.0.1:8080/v1/run"
        );
        assert_eq!(
            normalize_ws_run_url("wss://sandbox.internal/v1/run/").unwrap(),
            "wss://sandbox.internal/v1/run"
        );
        assert!(normalize_ws_run_url("").is_err());
        assert!(normalize_ws_run_url("ftp://example.com").is_err());
        assert!(normalize_ws_run_url("https://user:pass@sandbox.internal").is_err());
        assert!(normalize_ws_run_url("https://sandbox.internal/v1/run?foo=1").is_err());
        assert!(normalize_ws_run_url("https://sandbox.internal/v1/run#frag").is_err());
    }

    #[tokio::test]
    async fn p3_h6_refuses_cleartext_oidc_token_to_non_loopback_host() {
        let req = StartRequest {
            op: Some("start".to_string()),
            script: "return 1;".to_string(),
            limits: crate::protocol::SandboxRunLimits::default(),
            available_tools: vec![],
        };
        let err = SandboxClient::run(
            "http://sandbox.example.com",
            Some("secret-oidc-jwt"),
            req,
            |_, _| async { Ok(Value::Null) },
        )
        .await
        .expect_err("must refuse cleartext OIDC token over ws:// to non-loopback");
        assert!(
            err.to_string().contains("cleartext"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn cold_start_connect_delay_does_not_eat_script_wall_clock_budget() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            // Simulate Cloud Run scale-to-zero cold start longer than the script's own
            // `wall_clock_ms + grace` budget (`300ms > 150ms`).
            tokio::time::sleep(Duration::from_millis(300)).await;
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let _start = ws.next().await.expect("start frame").unwrap();
            let done = serde_json::json!({
                "op": "done",
                "ok": true,
                "value": { "cold_start_ok": true },
                "fuel_consumed": 1234,
                "elapsed_ms": 12,
                "tool_calls_made": 0
            });
            ws.send(Message::Text(done.to_string().into()))
                .await
                .unwrap();
        });

        let req = StartRequest {
            op: Some("start".to_string()),
            script: "return { cold_start_ok: true };".to_string(),
            limits: crate::protocol::SandboxRunLimits {
                wall_clock_ms: 120,
                ..crate::protocol::SandboxRunLimits::default()
            },
            available_tools: vec![],
        };
        let outcome = SandboxClient::run_with_timeouts(
            &format!("http://{addr}"),
            None,
            None,
            req,
            Duration::from_millis(2_000),
            Duration::from_millis(30),
            |_, _, _| async { Ok(Value::Null) },
        )
        .await
        .expect("cold-start connect delay within connect_timeout must succeed");
        assert!(outcome.ok, "unexpected failure outcome: {outcome:?}");
        assert_eq!(
            outcome.value,
            Some(serde_json::json!({ "cold_start_ok": true }))
        );
        assert_eq!(outcome.elapsed_ms, 12);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn post_connect_stalled_script_still_enforces_strict_wall_clock_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let _start = ws.next().await.expect("start frame").unwrap();
            // Script stalls after Start; server never sends Done.
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let t0 = Instant::now();
        let req = StartRequest {
            op: Some("start".to_string()),
            script: "while (true) {}".to_string(),
            limits: crate::protocol::SandboxRunLimits {
                wall_clock_ms: 120,
                ..crate::protocol::SandboxRunLimits::default()
            },
            available_tools: vec![],
        };
        let outcome = SandboxClient::run_with_timeouts(
            &format!("http://{addr}"),
            None,
            None,
            req,
            Duration::from_millis(2_000),
            Duration::from_millis(40),
            |_, _, _| async { Ok(Value::Null) },
        )
        .await
        .expect("post-connect stall returns structured wall_clock_timeout outcome");
        let total = t0.elapsed();
        assert!(!outcome.ok);
        assert_eq!(outcome.error.as_deref(), Some("wall_clock_timeout"));
        // Post-connect script execution timer started after the 200ms cold start and
        // fired at ~160ms (never stretched to the 2000ms connect budget).
        assert!(
            outcome.elapsed_ms >= 140 && outcome.elapsed_ms < 500,
            "post-connect elapsed_ms should track script budget only, got {}ms",
            outcome.elapsed_ms
        );
        assert!(
            total >= Duration::from_millis(340) && total < Duration::from_millis(900),
            "total duration should be connect (~200ms) + script (~160ms), got {total:?}"
        );
        server.abort();
    }

    #[tokio::test]
    async fn connect_timeout_returns_transport_error_not_wall_clock_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_tcp, _) = listener.accept().await.unwrap();
            // Hold TCP socket open without completing HTTP 101 WS upgrade.
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let t0 = Instant::now();
        let req = StartRequest {
            op: Some("start".to_string()),
            script: "return 1;".to_string(),
            limits: crate::protocol::SandboxRunLimits {
                wall_clock_ms: 3_000,
                ..crate::protocol::SandboxRunLimits::default()
            },
            available_tools: vec![],
        };
        let err = SandboxClient::run_with_timeouts(
            &format!("http://{addr}"),
            None,
            None,
            req,
            Duration::from_millis(150),
            Duration::from_millis(2_000),
            |_, _, _| async { Ok(Value::Null) },
        )
        .await
        .expect_err("hung WS upgrade must return PreDispatch Err so quota/credits are refunded");
        assert!(
            err.is_pre_dispatch(),
            "connect timeout must be PreDispatch, got {err:?}"
        );
        assert!(
            err.to_string().contains("timed out connecting"),
            "unexpected error: {err}"
        );
        assert!(
            t0.elapsed() < Duration::from_millis(1_000),
            "connect timeout should fire at ~150ms, not wait for script timeout"
        );
        server.abort();
    }

    #[tokio::test]
    async fn mid_session_disconnect_after_start_returns_mid_session_error() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let _start = ws.next().await.expect("start frame").unwrap();
            // Drop socket abruptly after Start without sending Done.
            drop(ws);
        });

        let req = StartRequest {
            op: Some("start".to_string()),
            script: "return 1;".to_string(),
            limits: crate::protocol::SandboxRunLimits::default(),
            available_tools: vec![],
        };
        let err = SandboxClient::run_with_timeouts(
            &format!("http://{addr}"),
            None,
            None,
            req,
            Duration::from_millis(2_000),
            Duration::from_millis(2_000),
            |_, _, _| async { Ok(Value::Null) },
        )
        .await
        .expect_err("post-Start socket drop must return MidSession error");
        assert!(
            matches!(err, SandboxError::MidSession { .. }),
            "expected SandboxError::MidSession, got {err:?}"
        );
        server.await.unwrap();
    }
}
