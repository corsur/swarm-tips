//! Wire protocol types and hard resource ceiling constants for `mcp-code-sandbox`.
//!
//! Zero user JWTs, zero GCP credentials, and zero WASI capabilities ever cross
//! this boundary. `mcp-server` dials `ws://mcp-code-sandbox/v1/run`, sends a
//! single `Start` frame, handles any `call_tool` callbacks locally with the
//! caller's scoped auth context, and receives one terminal `done` frame.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Engine identifier reported on `GET /health`.
pub const SANDBOX_ENGINE_ID: &str = "wasmtime-quickjs";

/// Hard upper bound on input JS script size (`16 KiB`).
pub const HARD_MAX_SCRIPT_BYTES: usize = 16 * 1024;

/// Hard upper bound on serialized JSON return value (`64 KiB`).
pub const HARD_MAX_RETURN_BYTES: usize = 64 * 1024;

/// Hard upper bound on WASM linear memory per execution (`16 MiB`).
pub const HARD_MAX_MEMORY_BYTES: usize = 16 * 1024 * 1024;

/// Minimum WASM linear memory allowed (must fit QuickJS runtime + 1 MiB C stack).
pub const HARD_MIN_MEMORY_BYTES: usize = 4 * 1024 * 1024;

/// Hard upper bound on Wasmtime CPU fuel per execution (`50,000,000`).
pub const HARD_MAX_FUEL_LIMIT: u64 = 50_000_000;

/// Hard upper bound on wall-clock execution duration (`15s`).
pub const HARD_MAX_WALL_CLOCK_MS: u64 = 15_000;

/// Hard upper bound on concurrent in-flight `call_tool` frames per run (`<= 2`).
pub const HARD_MAX_CONCURRENT_SUBCALLS: u32 = 2;

/// Hard upper bound on total `call_tool` invocations per run.
pub const HARD_MAX_TOOL_CALLS: u32 = 32;

/// Default `max_tool_calls` matching Phase 3 `WalletVerified`/`Reputable` tier cap.
pub const DEFAULT_MAX_TOOL_CALLS: u32 = 15;

/// Default maximum WebSocket message/frame size (`256 KiB`).
pub const MAX_WS_MESSAGE_BYTES: usize = 256 * 1024;

/// Response returned by `GET /health`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HealthResponse {
    pub status: String,
    pub engine: String,
}

impl HealthResponse {
    pub fn ok() -> Self {
        Self {
            status: "ok".to_string(),
            engine: SANDBOX_ENGINE_ID.to_string(),
        }
    }
}

/// Per-run resource and concurrency limits supplied by `mcp-server`.
/// Every field is clamped by the sandbox to its hard ceiling constant.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SandboxRunLimits {
    #[serde(default = "default_max_tool_calls")]
    pub max_tool_calls: u32,
    #[serde(default = "default_max_concurrent_subcalls")]
    pub max_concurrent_subcalls: u32,
    #[serde(default = "default_wall_clock_ms")]
    pub wall_clock_ms: u64,
    #[serde(default = "default_max_return_bytes")]
    pub max_return_bytes: usize,
    #[serde(default = "default_fuel_limit")]
    pub fuel_limit: u64,
    #[serde(default = "default_memory_limit_bytes")]
    pub memory_limit_bytes: usize,
}

const fn default_max_tool_calls() -> u32 {
    DEFAULT_MAX_TOOL_CALLS
}

const fn default_max_concurrent_subcalls() -> u32 {
    HARD_MAX_CONCURRENT_SUBCALLS
}

const fn default_wall_clock_ms() -> u64 {
    HARD_MAX_WALL_CLOCK_MS
}

const fn default_max_return_bytes() -> usize {
    HARD_MAX_RETURN_BYTES
}

const fn default_fuel_limit() -> u64 {
    HARD_MAX_FUEL_LIMIT
}

const fn default_memory_limit_bytes() -> usize {
    HARD_MAX_MEMORY_BYTES
}

impl Default for SandboxRunLimits {
    fn default() -> Self {
        Self {
            max_tool_calls: DEFAULT_MAX_TOOL_CALLS,
            max_concurrent_subcalls: HARD_MAX_CONCURRENT_SUBCALLS,
            wall_clock_ms: HARD_MAX_WALL_CLOCK_MS,
            max_return_bytes: HARD_MAX_RETURN_BYTES,
            fuel_limit: HARD_MAX_FUEL_LIMIT,
            memory_limit_bytes: HARD_MAX_MEMORY_BYTES,
        }
    }
}

impl SandboxRunLimits {
    /// Load server-level ceilings from `infra/code-sandbox.tf` env vars, clamped to hard ceilings.
    pub fn from_env() -> Self {
        let env_u64 = |k: &str, d: u64| -> u64 {
            match std::env::var(k) {
                Ok(v) if !v.trim().is_empty() => match v.trim().parse::<u64>() {
                    Ok(n) => n,
                    Err(_) => {
                        tracing::warn!("ignoring invalid {k}={v:?}; using default {d}");
                        d
                    }
                },
                _ => d,
            }
        };
        let env_usize = |k: &str, d: usize| -> usize {
            match std::env::var(k) {
                Ok(v) if !v.trim().is_empty() => match v.trim().parse::<usize>() {
                    Ok(n) => n,
                    Err(_) => {
                        tracing::warn!("ignoring invalid {k}={v:?}; using default {d}");
                        d
                    }
                },
                _ => d,
            }
        };
        Self {
            max_tool_calls: DEFAULT_MAX_TOOL_CALLS,
            max_concurrent_subcalls: HARD_MAX_CONCURRENT_SUBCALLS,
            wall_clock_ms: env_u64("SANDBOX_MAX_WALL_MS", HARD_MAX_WALL_CLOCK_MS),
            max_return_bytes: env_usize("SANDBOX_MAX_RESULT_BYTES", HARD_MAX_RETURN_BYTES),
            fuel_limit: env_u64("SANDBOX_MAX_FUEL", HARD_MAX_FUEL_LIMIT),
            memory_limit_bytes: env_usize("SANDBOX_MAX_MEM_BYTES", HARD_MAX_MEMORY_BYTES),
        }
        .clamp_to_hard_limits()
    }

    /// Clamp every field to the sandbox's non-negotiable hard limits.
    pub fn clamp_to_hard_limits(&self) -> Self {
        Self {
            max_tool_calls: self.max_tool_calls.min(HARD_MAX_TOOL_CALLS),
            max_concurrent_subcalls: self
                .max_concurrent_subcalls
                .clamp(1, HARD_MAX_CONCURRENT_SUBCALLS),
            wall_clock_ms: self.wall_clock_ms.clamp(50, HARD_MAX_WALL_CLOCK_MS),
            max_return_bytes: self.max_return_bytes.clamp(64, HARD_MAX_RETURN_BYTES),
            fuel_limit: self.fuel_limit.clamp(1_000, HARD_MAX_FUEL_LIMIT),
            memory_limit_bytes: self
                .memory_limit_bytes
                .clamp(HARD_MIN_MEMORY_BYTES, HARD_MAX_MEMORY_BYTES),
        }
    }

    /// Intersect caller-requested limits with server-configured ceilings.
    pub fn intersect_with(&self, ceiling: &Self) -> Self {
        let a = self.clamp_to_hard_limits();
        let b = ceiling.clamp_to_hard_limits();
        Self {
            max_tool_calls: a.max_tool_calls.min(b.max_tool_calls),
            max_concurrent_subcalls: a
                .max_concurrent_subcalls
                .min(b.max_concurrent_subcalls)
                .max(1),
            wall_clock_ms: a.wall_clock_ms.min(b.wall_clock_ms),
            max_return_bytes: a.max_return_bytes.min(b.max_return_bytes),
            fuel_limit: a.fuel_limit.min(b.fuel_limit),
            memory_limit_bytes: a.memory_limit_bytes.min(b.memory_limit_bytes),
        }
    }
}

/// First JSON frame sent by `mcp-server` after upgrading `GET /v1/run`.
/// Accepts either `{ "op": "start", "script": ..., ... }` or bare `{ "script": ..., ... }`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<String>,
    pub script: String,
    #[serde(default)]
    pub limits: SandboxRunLimits,
    #[serde(default)]
    pub available_tools: Vec<String>,
}

/// Host -> Sandbox `tool_result` reply frame matching an earlier `call_tool` `id`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResultFrame {
    pub op: String,
    pub id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Outbound Sandbox -> Host WebSocket frames.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SandboxToHostFrame {
    CallTool {
        id: String,
        name: String,
        args: Value,
    },
    Done {
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        fuel_consumed: u64,
        elapsed_ms: u64,
        tool_calls_made: u32,
    },
}

impl SandboxToHostFrame {
    pub fn done_ok(
        value: Value,
        fuel_consumed: u64,
        elapsed_ms: u64,
        tool_calls_made: u32,
    ) -> Self {
        Self::Done {
            ok: true,
            value: Some(value),
            error: None,
            message: None,
            fuel_consumed,
            elapsed_ms,
            tool_calls_made,
        }
    }

    pub fn done_err(
        error: impl Into<String>,
        message: impl Into<String>,
        fuel_consumed: u64,
        elapsed_ms: u64,
        tool_calls_made: u32,
    ) -> Self {
        Self::Done {
            ok: false,
            value: None,
            error: Some(error.into()),
            message: Some(message.into()),
            fuel_consumed,
            elapsed_ms,
            tool_calls_made,
        }
    }
}
