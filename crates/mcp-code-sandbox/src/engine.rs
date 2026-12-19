//! Wasmtime 36 + pinned Zero-WASI QuickJS-NG execution engine.
//!
//! Security & determinism invariants enforced here:
//! 1. Embedded `guest/quickjs_guest.wasm` SHA-256 is verified at engine creation.
//! 2. `module.imports()` is verified at startup to contain ZERO WASI imports —
//!    strictly `env::host_start_call` and `env::host_wait_result` only.
//! 3. Every run constructs a fresh `wasmtime::Store` + `Instance` (zero
//!    cross-request state), bounded by `StoreLimitsBuilder` (`<= 16 MiB`),
//!    Wasmtime CPU fuel (`<= 50_000_000`), relative epoch interruption (`50ms`
//!    ticker), and `tokio::time::timeout` (`<= 15s`).
//! 4. Recursive `execute_code`, unadvertised tools, `max_tool_calls`, and
//!    `max_concurrent_subcalls <= 2` are enforced inside the sandbox bridge.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use wasmtime::{
    Caller, Config, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, Trap,
};

use crate::protocol::{
    SandboxRunLimits, SandboxToHostFrame, StartRequest, ToolResultFrame, HARD_MAX_MEMORY_BYTES,
    HARD_MAX_RETURN_BYTES, HARD_MAX_SCRIPT_BYTES,
};

/// Embedded pinned QuickJS-NG zero-WASI guest module built via `guest/build-guest.sh`.
pub const GUEST_WASM_BYTES: &[u8] = include_bytes!("../guest/quickjs_guest.wasm");

/// Exact pinned SHA-256 hex digest of `guest/quickjs_guest.wasm` (updated on rebuild).
pub const PINNED_GUEST_WASM_SHA256: &str =
    "7c3be3e0ed65bfdd237b630cd68af61c5d334e56fc10fe603b836b27d3946e02";

/// Background epoch ticker cadence (ms) used for per-run relative epoch deadlines.
const EPOCH_TICK_MS: u64 = 50;

/// Cooperative async yield cadence in Wasmtime fuel units (`P3-H1`) so pure-CPU JS
/// never starves Tokio workers, `/healthz`, or WebSocket disconnect cancellation.
const FUEL_ASYNC_YIELD_INTERVAL: u64 = 100_000;

/// Maximum serialized request payload accepted from the guest for a single tool call.
const MAX_GUEST_TOOL_REQ_BYTES: usize = 64 * 1024;

/// Maximum serialized tool result written back into guest memory (`bridge.c` buffer = 128 KiB).
const MAX_GUEST_TOOL_RESULT_BYTES: usize = 124 * 1024;

const ERR_CODE_MAX_TOOL_CALLS: i64 = -1;
const ERR_CODE_RECURSIVE_EXECUTE_CODE: i64 = -2;
const ERR_CODE_TOOL_NOT_AVAILABLE: i64 = -3;
const ERR_CODE_INVALID_TOOL_REQUEST: i64 = -4;
const ERR_CODE_HOST_DISCONNECTED: i64 = -5;

/// Shared compiled Wasmtime engine + pre-validated QuickJS-NG WASM module.
pub struct SandboxEngine {
    engine: Engine,
    module: Module,
    linker: Linker<RunHostState>,
    ticker_stop: Arc<AtomicBool>,
    epoch_thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for SandboxEngine {
    fn drop(&mut self) {
        self.ticker_stop.store(true, Ordering::Release);
        if let Some(handle) = self.epoch_thread.take() {
            let _ = handle.join();
        }
    }
}

struct RunHostState {
    store_limits: StoreLimits,
    limits: SandboxRunLimits,
    available_tools: HashSet<String>,
    tx_out: mpsc::Sender<SandboxToHostFrame>,
    rx_in: mpsc::Receiver<ToolResultFrame>,
    next_call_id: u64,
    tool_calls_made: u32,
    in_flight: HashSet<u64>,
    ready_results: VecDeque<(u64, ToolResultFrame)>,
}

#[derive(Debug, Deserialize)]
struct GuestToolRequest {
    name: String,
    #[serde(default)]
    args: Value,
}

#[derive(Debug, Serialize)]
struct GuestConfig<'a> {
    max_tool_calls: u32,
    max_return_bytes: usize,
    qjs_memory_limit_bytes: usize,
    available_tools: &'a [String],
}

/// P3-M1: Always serialize `result` and `error` keys (even when null) so the guest never
/// falls through to `Object.prototype` lookups on missing properties.
#[derive(Debug, Serialize)]
struct GuestToolResultWire {
    id: u64,
    ok: bool,
    result: Option<Value>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GuestRunEnvelope {
    ok: bool,
    #[serde(default)]
    value: Option<Value>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

impl SandboxEngine {
    /// Compile and validate the pinned zero-WASI QuickJS-NG guest module.
    pub fn new() -> Result<Arc<Self>> {
        Self::from_wasm_bytes(GUEST_WASM_BYTES, Some(PINNED_GUEST_WASM_SHA256))
    }

    /// Construct an engine from raw WASM bytes, optionally enforcing an exact SHA-256 pin.
    pub fn from_wasm_bytes(wasm_bytes: &[u8], expected_sha256: Option<&str>) -> Result<Arc<Self>> {
        let actual_sha256 = hex::encode(Sha256::digest(wasm_bytes));
        if let Some(expected) = expected_sha256 {
            if actual_sha256 != expected {
                bail!("guest wasm sha256 mismatch: actual={actual_sha256}, expected={expected}");
            }
        }

        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        config.async_support(true);
        config.max_wasm_stack(1024 * 1024);
        // P3-L1: Disable unused Wasm proposals (SIMD, relaxed SIMD, multi-memory, memory64).
        // QuickJS + bridge + memset/memcpy/memmove/calloc are compiled with `-mcpu=mvp -mno-bulk-memory`
        // so TypedArray.fill/copy/alloc burn O(N) Wasmtime fuel (musl libc.a retains bulk-memory for printf).
        config.wasm_simd(false);
        config.wasm_relaxed_simd(false);
        config.wasm_multi_memory(false);
        config.wasm_memory64(false);

        let engine = Engine::new(&config).context("failed to initialize wasmtime Engine")?;
        let module = Module::new(&engine, wasm_bytes)
            .context("failed to compile pinned QuickJS-NG WASM module")?;

        // Fail closed if ANY WASI import or unexpected host import is present.
        verify_zero_wasi_imports(&module)?;

        let mut linker: Linker<RunHostState> = Linker::new(&engine);
        linker
            .func_wrap_async(
                "env",
                "host_start_call",
                |mut caller: Caller<'_, RunHostState>, (req_ptr, req_len): (u32, u32)| {
                    Box::new(
                        async move { handle_host_start_call(&mut caller, req_ptr, req_len).await },
                    )
                },
            )
            .context("failed to register env.host_start_call")?;

        linker
            .func_wrap_async(
                "env",
                "host_wait_result",
                |mut caller: Caller<'_, RunHostState>, (buf_ptr, buf_cap): (u32, u32)| {
                    Box::new(
                        async move { handle_host_wait_result(&mut caller, buf_ptr, buf_cap).await },
                    )
                },
            )
            .context("failed to register env.host_wait_result")?;

        // P3-H1: Dedicated OS thread advances the Wasmtime epoch clock independently of the
        // Tokio worker pool using monotonic wall-clock deltas so CPU-heavy WASM can never
        // deadlock epoch interruption.
        let ticker_engine = engine.clone();
        let ticker_stop = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&ticker_stop);
        let epoch_thread = std::thread::Builder::new()
            .name("sandbox-epoch-ticker".to_string())
            .spawn(move || {
                let step = Duration::from_millis(EPOCH_TICK_MS);
                let mut last = Instant::now();
                let mut carry_ms: u64 = 0;
                while !stop_clone.load(Ordering::Acquire) {
                    std::thread::sleep(step);
                    if stop_clone.load(Ordering::Acquire) {
                        break;
                    }
                    let now = Instant::now();
                    let elapsed_ms = now.saturating_duration_since(last).as_millis() as u64;
                    last = now;
                    carry_ms = carry_ms.saturating_add(elapsed_ms);
                    let ticks = carry_ms / EPOCH_TICK_MS;
                    carry_ms %= EPOCH_TICK_MS;
                    for _ in 0..ticks.min(100) {
                        ticker_engine.increment_epoch();
                    }
                }
            })
            .context("failed to spawn sandbox epoch ticker OS thread")?;

        Ok(Arc::new(Self {
            engine,
            module,
            linker,
            ticker_stop,
            epoch_thread: Some(epoch_thread),
        }))
    }

    /// Return the exact list of `(module, name)` imports required by the compiled guest.
    pub fn guest_imports(&self) -> Vec<(String, String)> {
        self.module
            .imports()
            .map(|imp| (imp.module().to_string(), imp.name().to_string()))
            .collect()
    }

    /// Execute a single untrusted JavaScript snippet inside an isolated Wasmtime `Store`.
    /// Never panics; always returns a terminal `SandboxToHostFrame::Done`.
    pub async fn execute(
        self: &Arc<Self>,
        start: StartRequest,
        tx_out: mpsc::Sender<SandboxToHostFrame>,
        rx_in: mpsc::Receiver<ToolResultFrame>,
    ) -> SandboxToHostFrame {
        let started = Instant::now();

        if start.script.is_empty() {
            return SandboxToHostFrame::done_err(
                "invalid_script",
                "script must not be empty",
                0,
                started.elapsed().as_millis() as u64,
                0,
            );
        }
        if start.script.len() > HARD_MAX_SCRIPT_BYTES {
            return SandboxToHostFrame::done_err(
                "script_too_large",
                format!(
                    "script length {} bytes exceeds hard limit of {} bytes",
                    start.script.len(),
                    HARD_MAX_SCRIPT_BYTES
                ),
                0,
                started.elapsed().as_millis() as u64,
                0,
            );
        }

        let limits = start.limits.clamp_to_hard_limits();

        // Filter out `execute_code` from available_tools (defense-in-depth).
        let filtered_tools: Vec<String> = start
            .available_tools
            .into_iter()
            .filter(|t| !t.is_empty() && t != "execute_code")
            .collect();
        let available_set: HashSet<String> = filtered_tools.iter().cloned().collect();

        // Keep QuickJS JS heap safely below Wasmtime linear memory cap (leaving headroom
        // for the 1 MiB WASM C stack + static BSS/data buffers).
        let qjs_mem_limit = limits
            .memory_limit_bytes
            .min(HARD_MAX_MEMORY_BYTES)
            .saturating_sub(4 * 1024 * 1024)
            .max(2 * 1024 * 1024);

        let store_limits = StoreLimitsBuilder::new()
            .memory_size(limits.memory_limit_bytes)
            .table_elements(10_000)
            .instances(2)
            .tables(4)
            .memories(1)
            .trap_on_grow_failure(false)
            .build();

        let host_state = RunHostState {
            store_limits,
            limits: limits.clone(),
            available_tools: available_set,
            tx_out,
            rx_in,
            next_call_id: 1,
            tool_calls_made: 0,
            in_flight: HashSet::new(),
            ready_results: VecDeque::new(),
        };

        let mut store = Store::new(&self.engine, host_state);
        store.limiter(|s| &mut s.store_limits);
        if let Err(e) = store.set_fuel(limits.fuel_limit) {
            return SandboxToHostFrame::done_err(
                "engine_error",
                format!("failed to set fuel: {e}"),
                0,
                started.elapsed().as_millis() as u64,
                0,
            );
        }
        // P3-H1: Yield cooperatively to Tokio every 100k fuel so pure-CPU JS cannot
        // monopolize worker threads or block `/healthz` / WS disconnect cancellation.
        let yield_interval = FUEL_ASYNC_YIELD_INTERVAL.min(limits.fuel_limit.max(1));
        if let Err(e) = store.fuel_async_yield_interval(Some(yield_interval)) {
            return SandboxToHostFrame::done_err(
                "engine_error",
                format!("failed to configure fuel async yield interval: {e}"),
                0,
                started.elapsed().as_millis() as u64,
                0,
            );
        }

        // Relative epoch deadline ensures concurrent runs never interfere.
        let epoch_ticks = limits.wall_clock_ms.div_ceil(EPOCH_TICK_MS).max(1);
        store.set_epoch_deadline(epoch_ticks);
        store.epoch_deadline_trap();

        let wall_timeout = Duration::from_millis(limits.wall_clock_ms);
        let run_future = self.run_inside_store(
            &mut store,
            &start.script,
            &limits,
            qjs_mem_limit,
            &filtered_tools,
        );

        let outcome = tokio::time::timeout(wall_timeout, run_future).await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let fuel_remaining = store.get_fuel().unwrap_or(0);
        let fuel_consumed = limits.fuel_limit.saturating_sub(fuel_remaining);
        let tool_calls_made = store.data().tool_calls_made;

        match outcome {
            Err(_elapsed) => SandboxToHostFrame::done_err(
                "wall_clock_timeout",
                format!(
                    "script exceeded wall-clock limit ({}ms)",
                    limits.wall_clock_ms
                ),
                fuel_consumed,
                elapsed_ms,
                tool_calls_made,
            ),
            Ok(Ok(env)) => {
                if env.ok {
                    let val = env.value.unwrap_or(Value::Null);
                    // Host-side defense-in-depth verification of serialized return size.
                    match serde_json::to_vec(&val) {
                        Ok(bytes)
                            if bytes.len()
                                <= limits.max_return_bytes.min(HARD_MAX_RETURN_BYTES) =>
                        {
                            SandboxToHostFrame::done_ok(
                                val,
                                fuel_consumed,
                                elapsed_ms,
                                tool_calls_made,
                            )
                        }
                        Ok(bytes) => SandboxToHostFrame::done_err(
                            "return_too_large",
                            format!(
                                "serialized return value ({} bytes) exceeds max_return_bytes ({})",
                                bytes.len(),
                                limits.max_return_bytes
                            ),
                            fuel_consumed,
                            elapsed_ms,
                            tool_calls_made,
                        ),
                        Err(e) => SandboxToHostFrame::done_err(
                            "non_serializable_return",
                            format!("failed to serialize return value: {e}"),
                            fuel_consumed,
                            elapsed_ms,
                            tool_calls_made,
                        ),
                    }
                } else {
                    SandboxToHostFrame::done_err(
                        env.error.unwrap_or_else(|| "script_error".to_string()),
                        env.message
                            .unwrap_or_else(|| "script execution failed".to_string()),
                        fuel_consumed,
                        elapsed_ms,
                        tool_calls_made,
                    )
                }
            }
            Ok(Err(err)) => {
                let (code, msg) = classify_wasm_error(&err, &limits);
                SandboxToHostFrame::done_err(code, msg, fuel_consumed, elapsed_ms, tool_calls_made)
            }
        }
    }

    async fn run_inside_store(
        &self,
        store: &mut Store<RunHostState>,
        script: &str,
        limits: &SandboxRunLimits,
        qjs_mem_limit: usize,
        available_tools: &[String],
    ) -> Result<GuestRunEnvelope> {
        let instance = self
            .linker
            .instantiate_async(&mut *store, &self.module)
            .await
            .context("failed to instantiate QuickJS-NG WASM module")?;

        if let Ok(init_fn) = instance.get_typed_func::<(), ()>(&mut *store, "_initialize") {
            init_fn
                .call_async(&mut *store, ())
                .await
                .context("guest reactor _initialize failed")?;
        }

        let memory = instance
            .get_memory(&mut *store, "memory")
            .context("guest module missing exported linear memory")?;
        let guest_alloc = instance
            .get_typed_func::<u32, u32>(&mut *store, "guest_alloc")
            .context("guest module missing guest_alloc")?;
        let guest_run = instance
            .get_typed_func::<(u32, u32, u32, u32), u64>(&mut *store, "guest_run")
            .context("guest module missing guest_run")?;

        // Write script into guest linear memory.
        let script_bytes = script.as_bytes();
        let script_len = u32::try_from(script_bytes.len()).context("script length overflow")?;
        let script_ptr = guest_alloc.call_async(&mut *store, script_len).await?;
        if script_ptr == 0 {
            bail!("memory_limit_exceeded: guest_alloc failed for script");
        }
        memory.write(&mut *store, script_ptr as usize, script_bytes)?;

        // Write config JSON into guest linear memory.
        let cfg = GuestConfig {
            max_tool_calls: limits.max_tool_calls,
            max_return_bytes: limits.max_return_bytes,
            qjs_memory_limit_bytes: qjs_mem_limit,
            available_tools,
        };
        let cfg_bytes = serde_json::to_vec(&cfg)?;
        let cfg_len = u32::try_from(cfg_bytes.len()).context("config length overflow")?;
        let cfg_ptr = guest_alloc.call_async(&mut *store, cfg_len).await?;
        if cfg_ptr == 0 {
            bail!("memory_limit_exceeded: guest_alloc failed for config");
        }
        memory.write(&mut *store, cfg_ptr as usize, &cfg_bytes)?;

        // Execute guest QuickJS script.
        let packed = guest_run
            .call_async(&mut *store, (script_ptr, script_len, cfg_ptr, cfg_len))
            .await?;

        let out_ptr = (packed >> 32) as usize;
        let out_len = (packed & 0xffff_ffff) as usize;
        if out_ptr == 0 || out_len == 0 || out_len > HARD_MAX_RETURN_BYTES + 4096 {
            bail!("memory_limit_exceeded: guest returned empty or oversized output envelope");
        }

        let mut out_bytes = vec![0u8; out_len];
        memory.read(&*store, out_ptr, &mut out_bytes)?;

        let env: GuestRunEnvelope = serde_json::from_slice(&out_bytes)
            .context("failed to decode guest output JSON envelope")?;
        Ok(env)
    }
}

fn verify_zero_wasi_imports(module: &Module) -> Result<()> {
    let mut allowed = HashSet::from(["host_start_call", "host_wait_result"]);
    for import in module.imports() {
        let m = import.module();
        let name = import.name();
        if m != "env" || !allowed.remove(name) {
            bail!(
                "disallowed guest WASM import detected: {m}::{name} (zero WASI imports permitted)"
            );
        }
    }
    if !allowed.is_empty() {
        bail!("guest WASM missing expected host imports: {allowed:?}");
    }
    Ok(())
}

async fn handle_host_start_call(
    caller: &mut Caller<'_, RunHostState>,
    req_ptr: u32,
    req_len: u32,
) -> i64 {
    let len = req_len as usize;
    if len == 0 || len > MAX_GUEST_TOOL_REQ_BYTES {
        return ERR_CODE_INVALID_TOOL_REQUEST;
    }

    let Some(wasmtime::Extern::Memory(memory)) = caller.get_export("memory") else {
        return ERR_CODE_INVALID_TOOL_REQUEST;
    };

    let mut buf = vec![0u8; len];
    if memory.read(&*caller, req_ptr as usize, &mut buf).is_err() {
        return ERR_CODE_INVALID_TOOL_REQUEST;
    }

    let req: GuestToolRequest = match serde_json::from_slice(&buf) {
        Ok(r) => r,
        Err(_) => return ERR_CODE_INVALID_TOOL_REQUEST,
    };

    if req.name.is_empty() || req.name.len() > 128 {
        return ERR_CODE_INVALID_TOOL_REQUEST;
    }
    // Sandbox-side hard block on recursive execute_code.
    if req.name == "execute_code" {
        return ERR_CODE_RECURSIVE_EXECUTE_CODE;
    }

    let state = caller.data_mut();
    if !state.available_tools.contains(&req.name) {
        return ERR_CODE_TOOL_NOT_AVAILABLE;
    }
    if state.tool_calls_made >= state.limits.max_tool_calls {
        return ERR_CODE_MAX_TOOL_CALLS;
    }

    // Enforce max_concurrent_subcalls (<= 2) on the wire by awaiting a completed
    // in-flight tool_result before dispatching another call_tool frame.
    let max_conc = state.limits.max_concurrent_subcalls as usize;
    while state.in_flight.len() >= max_conc {
        let Some(frame) = state.rx_in.recv().await else {
            return ERR_CODE_HOST_DISCONNECTED;
        };
        if let Ok(id_num) = frame.id.parse::<u64>() {
            if state.in_flight.remove(&id_num) {
                state.ready_results.push_back((id_num, frame));
            }
        }
    }

    let call_id = state.next_call_id;
    state.next_call_id = state.next_call_id.saturating_add(1);
    state.tool_calls_made = state.tool_calls_made.saturating_add(1);
    state.in_flight.insert(call_id);

    let frame = SandboxToHostFrame::CallTool {
        id: call_id.to_string(),
        name: req.name,
        args: req.args,
    };
    let tx = state.tx_out.clone();
    if tx.send(frame).await.is_err() {
        caller.data_mut().in_flight.remove(&call_id);
        return ERR_CODE_HOST_DISCONNECTED;
    }

    call_id as i64
}

async fn handle_host_wait_result(
    caller: &mut Caller<'_, RunHostState>,
    buf_ptr: u32,
    buf_cap: u32,
) -> i32 {
    let cap = (buf_cap as usize).min(MAX_GUEST_TOOL_RESULT_BYTES);
    if cap < 128 {
        return -4;
    }

    let (call_id, frame) = {
        let state = caller.data_mut();
        if let Some(pair) = state.ready_results.pop_front() {
            pair
        } else if state.in_flight.is_empty() {
            // P3-H3: Never block indefinitely on rx_in when zero host calls are in flight.
            return -5;
        } else {
            loop {
                let Some(next) = state.rx_in.recv().await else {
                    return -5;
                };
                if let Ok(id_num) = next.id.parse::<u64>() {
                    if state.in_flight.remove(&id_num) {
                        break (id_num, next);
                    }
                }
            }
        }
    };

    let wire = GuestToolResultWire {
        id: call_id,
        ok: frame.ok,
        result: frame.result,
        error: frame.error,
    };

    let bytes = match serde_json::to_vec(&wire) {
        Ok(b) if b.len() <= cap => b,
        _ => {
            let fallback = GuestToolResultWire {
                id: call_id,
                ok: false,
                result: None,
                error: Some("tool_result_too_large".to_string()),
            };
            match serde_json::to_vec(&fallback) {
                Ok(b) if b.len() <= cap => b,
                _ => return -4,
            }
        }
    };

    let Some(wasmtime::Extern::Memory(memory)) = caller.get_export("memory") else {
        return -4;
    };
    if memory
        .write(&mut *caller, buf_ptr as usize, &bytes)
        .is_err()
    {
        return -4;
    }
    bytes.len() as i32
}

fn classify_wasm_error(err: &anyhow::Error, limits: &SandboxRunLimits) -> (String, String) {
    if let Some(trap) = err.chain().find_map(|cause| cause.downcast_ref::<Trap>()) {
        return match trap {
            Trap::OutOfFuel => (
                "fuel_exhausted".to_string(),
                format!("script exceeded CPU fuel limit ({})", limits.fuel_limit),
            ),
            Trap::Interrupt => (
                "wall_clock_timeout".to_string(),
                format!(
                    "script exceeded wall-clock limit ({}ms)",
                    limits.wall_clock_ms
                ),
            ),
            Trap::StackOverflow => (
                "stack_overflow".to_string(),
                "script exceeded sandbox call stack limit".to_string(),
            ),
            Trap::MemoryOutOfBounds => (
                "memory_limit_exceeded".to_string(),
                "script attempted out-of-bounds memory access".to_string(),
            ),
            other => (
                "sandbox_trap".to_string(),
                format!("sandbox trapped: {other}"),
            ),
        };
    }

    let msg = err.to_string();
    if msg.contains("memory_limit_exceeded") || msg.contains("out of memory") {
        ("memory_limit_exceeded".to_string(), msg)
    } else if msg.contains("stack overflow") {
        ("stack_overflow".to_string(), msg)
    } else {
        ("sandbox_error".to_string(), msg)
    }
}
