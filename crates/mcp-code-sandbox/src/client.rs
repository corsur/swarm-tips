//! Single outbound internal WebSocket RPC client for `mcp-server` -> `mcp-code-sandbox`.
//!
//! Security boundary:
//! - Optional `bearer_id_token` (GCP OIDC ID token for Cloud Run IAM invocation) is
//!   attached ONLY to the HTTP WebSocket upgrade `Authorization` header.
//! - Caller/user JWTs NEVER leave `mcp-server` or enter any WebSocket frame; tool
//!   callbacks execute locally inside `mcp-server` via the `on_tool_call` closure.
//! - Host-side defense-in-depth blocks recursive `execute_code` and enforces
//!   `max_tool_calls`, `max_concurrent_subcalls <= 2`, and wall-clock deadline.

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::stream::FuturesUnordered;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{HeaderValue, AUTHORIZATION};
use tokio_tungstenite::tungstenite::Message;

use crate::protocol::{SandboxToHostFrame, StartRequest, ToolResultFrame, HARD_MAX_SCRIPT_BYTES};

/// Grace period added on top of `limits.wall_clock_ms` for client-side WS timeout.
const CLIENT_TIMEOUT_GRACE_MS: u64 = 2_000;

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

/// Normalize a sandbox base URL or full WS URL into a `ws://` or `wss://` `/v1/run` endpoint.
pub fn normalize_ws_run_url(endpoint_url: &str) -> Result<String> {
    let trimmed = endpoint_url.trim();
    if trimmed.is_empty() {
        bail!("sandbox endpoint_url must not be empty");
    }

    let ws_url = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if trimmed.starts_with("wss://") || trimmed.starts_with("ws://") {
        trimmed.to_string()
    } else {
        bail!("unsupported sandbox endpoint_url scheme: {trimmed}");
    };

    let without_trailing = ws_url.trim_end_matches('/');
    if without_trailing.ends_with("/v1/run") {
        Ok(without_trailing.to_string())
    } else {
        Ok(format!("{without_trailing}/v1/run"))
    }
}

/// Stateless WebSocket RPC client for invoking `mcp-code-sandbox`.
pub struct SandboxClient;

impl SandboxClient {
    /// Execute `start` against `endpoint_url` (`wss://.../v1/run` or `ws://127.0.0.1:.../v1/run`).
    ///
    /// - `bearer_id_token`: optional GCP OIDC ID token sent ONLY in the HTTP WS upgrade
    ///   `Authorization: Bearer <token>` header (never in JSON frames).
    /// - `on_tool_call`: async host callback invoked locally for each `call_tool` frame
    ///   (up to `limits.max_concurrent_subcalls <= 2` concurrently via `FuturesUnordered`).
    pub async fn run<F, Fut>(
        endpoint_url: &str,
        bearer_id_token: Option<&str>,
        mut start: StartRequest,
        on_tool_call: F,
    ) -> Result<SandboxRunOutcome>
    where
        F: Fn(String, Value) -> Fut + Sync,
        Fut: Future<Output = Result<Value, String>> + Send,
    {
        let started = Instant::now();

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

        let ws_url = normalize_ws_run_url(endpoint_url)?;
        let mut req = ws_url
            .as_str()
            .into_client_request()
            .with_context(|| format!("invalid sandbox WebSocket URL: {ws_url}"))?;

        if let Some(token) = bearer_id_token.map(str::trim).filter(|t| !t.is_empty()) {
            let value = HeaderValue::from_str(&format!("Bearer {token}"))
                .context("invalid bearer_id_token header value")?;
            req.headers_mut().insert(AUTHORIZATION, value);
        }

        let overall_timeout =
            Duration::from_millis(limits.wall_clock_ms.saturating_add(CLIENT_TIMEOUT_GRACE_MS));

        let result = tokio::time::timeout(
            overall_timeout,
            Self::drive_ws_session(req, start, limits, &on_tool_call),
        )
        .await;

        match result {
            Ok(inner) => inner,
            Err(_) => Ok(SandboxRunOutcome {
                ok: false,
                value: None,
                error: Some("wall_clock_timeout".to_string()),
                message: Some("sandbox WebSocket RPC exceeded client timeout".to_string()),
                fuel_consumed: 0,
                elapsed_ms: started.elapsed().as_millis() as u64,
                tool_calls_made: 0,
                tool_trace: Vec::new(),
            }),
        }
    }

    async fn drive_ws_session<F, Fut>(
        req: http::Request<()>,
        start: StartRequest,
        limits: crate::protocol::SandboxRunLimits,
        on_tool_call: &F,
    ) -> Result<SandboxRunOutcome>
    where
        F: Fn(String, Value) -> Fut + Sync,
        Fut: Future<Output = Result<Value, String>> + Send,
    {
        let (ws_stream, _resp) = tokio_tungstenite::connect_async(req)
            .await
            .context("failed to connect to mcp-code-sandbox WebSocket")?;
        let (mut ws_tx, mut ws_rx) = ws_stream.split();

        let start_json =
            serde_json::to_string(&start).context("failed to serialize Start frame")?;
        ws_tx
            .send(Message::Text(start_json.into()))
            .await
            .context("failed to send Start frame to sandbox")?;

        type PendingToolFut<'a> =
            Pin<Box<dyn Future<Output = (String, String, u64, Result<Value, String>)> + Send + 'a>>;
        let mut inflight: FuturesUnordered<PendingToolFut<'_>> = FuturesUnordered::new();
        let mut tool_trace: Vec<ToolTraceEntry> = Vec::new();
        let mut host_calls_seen: u32 = 0;

        let max_conc = limits.max_concurrent_subcalls as usize;

        loop {
            tokio::select! {
                Some((id, name, call_elapsed_ms, outcome)) = inflight.next(), if !inflight.is_empty() => {
                    let frame = match outcome {
                        Ok(result_val) => {
                            tool_trace.push(ToolTraceEntry {
                                id: id.clone(),
                                name,
                                ok: true,
                                elapsed_ms: call_elapsed_ms,
                                error: None,
                            });
                            ToolResultFrame {
                                op: "tool_result".to_string(),
                                id,
                                ok: true,
                                result: Some(result_val),
                                error: None,
                            }
                        }
                        Err(err_msg) => {
                            tool_trace.push(ToolTraceEntry {
                                id: id.clone(),
                                name,
                                ok: false,
                                elapsed_ms: call_elapsed_ms,
                                error: Some(err_msg.clone()),
                            });
                            ToolResultFrame {
                                op: "tool_result".to_string(),
                                id,
                                ok: false,
                                result: None,
                                error: Some(err_msg),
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
                    let Message::Text(text) = msg else {
                        if matches!(msg, Message::Close(_)) {
                            return Err(anyhow!("sandbox sent Close frame before terminal done frame"));
                        }
                        continue;
                    };

                    let frame: SandboxToHostFrame = serde_json::from_str(&text)
                        .with_context(|| format!("malformed frame from sandbox: {text}"))?;

                    match frame {
                        SandboxToHostFrame::CallTool { id, name, args } => {
                            // Host-side defense-in-depth enforcement (mirrors sandbox checks).
                            if name == "execute_code" {
                                tool_trace.push(ToolTraceEntry {
                                    id: id.clone(),
                                    name,
                                    ok: false,
                                    elapsed_ms: 0,
                                    error: Some("recursive_execute_code_blocked".to_string()),
                                });
                                let reject = ToolResultFrame {
                                    op: "tool_result".to_string(),
                                    id,
                                    ok: false,
                                    result: None,
                                    error: Some("recursive_execute_code_blocked".to_string()),
                                };
                                ws_tx
                                    .send(Message::Text(serde_json::to_string(&reject)?.into()))
                                    .await?;
                                continue;
                            }
                            if host_calls_seen >= limits.max_tool_calls {
                                tool_trace.push(ToolTraceEntry {
                                    id: id.clone(),
                                    name,
                                    ok: false,
                                    elapsed_ms: 0,
                                    error: Some("max_tool_calls_exceeded".to_string()),
                                });
                                let reject = ToolResultFrame {
                                    op: "tool_result".to_string(),
                                    id,
                                    ok: false,
                                    result: None,
                                    error: Some("max_tool_calls_exceeded".to_string()),
                                };
                                ws_tx
                                    .send(Message::Text(serde_json::to_string(&reject)?.into()))
                                    .await?;
                                continue;
                            }
                            if inflight.len() >= max_conc {
                                tool_trace.push(ToolTraceEntry {
                                    id: id.clone(),
                                    name,
                                    ok: false,
                                    elapsed_ms: 0,
                                    error: Some("max_concurrent_subcalls_exceeded".to_string()),
                                });
                                let reject = ToolResultFrame {
                                    op: "tool_result".to_string(),
                                    id,
                                    ok: false,
                                    result: None,
                                    error: Some("max_concurrent_subcalls_exceeded".to_string()),
                                };
                                ws_tx
                                    .send(Message::Text(serde_json::to_string(&reject)?.into()))
                                    .await?;
                                continue;
                            }

                            host_calls_seen = host_calls_seen.saturating_add(1);
                            let fut = on_tool_call(name.clone(), args);
                            inflight.push(Box::pin(async move {
                                let t0 = Instant::now();
                                let res = fut.await;
                                (id, name, t0.elapsed().as_millis() as u64, res)
                            }));
                        }
                        SandboxToHostFrame::Done {
                            ok,
                            value,
                            error,
                            message,
                            fuel_consumed,
                            elapsed_ms,
                            tool_calls_made,
                        } => {
                            let _ = ws_tx.send(Message::Close(None)).await;
                            return Ok(SandboxRunOutcome {
                                ok,
                                value,
                                error,
                                message,
                                fuel_consumed,
                                elapsed_ms,
                                tool_calls_made,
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
    fn normalize_ws_run_url_handles_http_https_ws_wss() {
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
    }
}
