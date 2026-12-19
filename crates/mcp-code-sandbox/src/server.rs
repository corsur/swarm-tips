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

/// Handshake deadline waiting for the initial `Start` frame after WS upgrade.
const START_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<SandboxEngine>,
    pub run_slots: Arc<Semaphore>,
    pub server_ceilings: crate::protocol::SandboxRunLimits,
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
            run_slots: Arc::new(Semaphore::new(max_concurrent_runs.max(1))),
            server_ceilings: ceilings.clamp_to_hard_limits(),
        }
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

async fn ws_run_handler(State(state): State<AppState>, ws: WebSocketUpgrade) -> impl IntoResponse {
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

    // Outbound task: forward sandbox -> host `call_tool` / `done` frames to WS sink.
    let writer_task = tokio::spawn(async move {
        while let Some(frame) = rx_out.recv().await {
            if send_frame(&mut ws_tx, &frame).await.is_err() {
                break;
            }
        }
        let _ = ws_tx.send(Message::Close(None)).await;
    });

    // Inbound task: forward host -> sandbox `tool_result` frames into engine channel.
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
    });

    let done = engine.execute(start_req, tx_out.clone(), rx_in).await;
    let _ = tx_out.send(done).await;
    drop(tx_out);

    reader_task.abort();
    let _ = writer_task.await;
}

async fn send_frame<S>(ws_tx: &mut S, frame: &SandboxToHostFrame) -> Result<(), axum::Error>
where
    S: SinkExt<Message, Error = axum::Error> + Unpin,
{
    let text = serde_json::to_string(frame).unwrap_or_else(|_| {
        r#"{"op":"done","ok":false,"error":"serialization_error","message":"failed to encode frame","fuel_consumed":0,"elapsed_ms":0,"tool_calls_made":0}"#.to_string()
    });
    ws_tx.send(Message::Text(text.into())).await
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

    let max_concurrent_runs: usize = std::env::var("SANDBOX_MAX_CONCURRENT_RUNS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_MAX_CONCURRENT_RUNS);

    let engine = SandboxEngine::new().context("failed to initialize SandboxEngine")?;
    let ceilings = crate::protocol::SandboxRunLimits::from_env();
    let state = AppState::with_ceilings(engine, max_concurrent_runs, ceilings.clone());
    let app = build_router(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("failed to bind {addr}"))?;

    info!(
        %addr,
        max_concurrent_runs,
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
