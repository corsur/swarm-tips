//! Axum WebSocket server for `mcp-code-sandbox`.
//!
//! Exposes strictly:
//! - `GET /health` -> `200 OK { "status": "ok", "engine": "wasmtime-quickjs" }`
//! - `GET /v1/run`  -> WebSocket upgrade running one isolated script execution

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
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

#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<SandboxEngine>,
    pub run_slots: Arc<Semaphore>,
    pub server_ceilings: crate::protocol::SandboxRunLimits,
    /// When `true` (enabled when `SANDBOX_AUTH_MODE=cloud_run_iam` on Cloud Run),
    /// require a non-empty `Authorization: Bearer <oidc-jwt>` header forwarded by GFE (`P3-L2`).
    pub require_bearer: bool,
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
            require_bearer: false,
        }
    }

    pub fn with_require_bearer(mut self, require_bearer: bool) -> Self {
        self.require_bearer = require_bearer;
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

fn has_non_empty_bearer(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .is_some_and(|tok| !tok.trim().is_empty())
}

async fn ws_run_handler(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    if state.require_bearer && !has_non_empty_bearer(&headers) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": "unauthorized",
                "message": "missing Cloud Run IAM OIDC Bearer token",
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

    let require_bearer = std::env::var("SANDBOX_AUTH_MODE")
        .ok()
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("cloud_run_iam"));

    let engine = SandboxEngine::new().context("failed to initialize SandboxEngine")?;
    let ceilings = crate::protocol::SandboxRunLimits::from_env();
    let state = AppState::with_ceilings(engine, max_concurrent_runs, ceilings.clone())
        .with_require_bearer(require_bearer);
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
