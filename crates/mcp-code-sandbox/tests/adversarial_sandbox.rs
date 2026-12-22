//! Adversarial and end-to-end WebSocket test suite for `mcp-code-sandbox`.

#![cfg(feature = "runtime")]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use mcp_code_sandbox::engine::{SandboxEngine, GUEST_WASM_BYTES, PINNED_GUEST_WASM_SHA256};
use mcp_code_sandbox::protocol::{
    HealthResponse, SandboxRunLimits, SandboxToHostFrame, StartRequest, HARD_MAX_SCRIPT_BYTES,
    SANDBOX_ENGINE_ID,
};
use mcp_code_sandbox::server::{
    build_router, AppState, SandboxAuthPolicy, DEFAULT_MAX_CONCURRENT_RUNS,
};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

struct TestServer {
    addr: SocketAddr,
    _handle: tokio::task::JoinHandle<()>,
}

async fn spawn_test_server(max_concurrent_runs: usize) -> TestServer {
    let engine = SandboxEngine::new().expect("SandboxEngine::new must succeed");
    let state =
        AppState::new(engine, max_concurrent_runs).with_auth_policy(SandboxAuthPolicy::Disabled);
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    TestServer {
        addr,
        _handle: handle,
    }
}

async fn run_ws_script<F>(
    addr: SocketAddr,
    start: StartRequest,
    mut on_tool_call: F,
) -> (SandboxToHostFrame, usize)
where
    F: FnMut(String, String, Value) -> Result<Value, String>,
{
    let url = format!("ws://{addr}/v1/run");
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("WS connect must succeed");

    let start_json = serde_json::to_string(&start).expect("serialize Start");
    ws.send(Message::Text(start_json.into()))
        .await
        .expect("send Start");

    let mut observed_tool_calls = 0usize;
    while let Some(msg) = ws.next().await {
        let msg = msg.expect("ws frame ok");
        let Message::Text(text) = msg else {
            continue;
        };
        let frame: SandboxToHostFrame =
            serde_json::from_str(&text).expect("valid SandboxToHostFrame JSON");
        match frame {
            SandboxToHostFrame::CallTool { id, name, args } => {
                observed_tool_calls += 1;
                let reply = match on_tool_call(id.clone(), name, args) {
                    Ok(res) => json!({
                        "op": "tool_result",
                        "id": id,
                        "ok": true,
                        "result": res
                    }),
                    Err(err) => json!({
                        "op": "tool_result",
                        "id": id,
                        "ok": false,
                        "error": err
                    }),
                };
                ws.send(Message::Text(reply.to_string().into()))
                    .await
                    .expect("send tool_result");
            }
            done @ SandboxToHostFrame::Done { .. } => {
                return (done, observed_tool_calls);
            }
        }
    }

    panic!("WebSocket closed before sending terminal done frame");
}

#[tokio::test]
async fn guest_wasm_has_zero_wasi_imports_and_enforces_sha256_pin() {
    let engine = SandboxEngine::new().expect("pinned guest must compile");
    let imports = engine.guest_imports();
    assert_eq!(
        imports.len(),
        2,
        "expected strictly 2 env imports: {imports:?}"
    );
    for (module, name) in &imports {
        assert_eq!(
            module, "env",
            "WASI or non-env import forbidden: {module}::{name}"
        );
        assert!(
            matches!(name.as_str(), "host_start_call" | "host_wait_result"),
            "unexpected import name: {name}"
        );
    }

    // Tampered SHA-256 pin must fail closed.
    let err = SandboxEngine::from_wasm_bytes(
        GUEST_WASM_BYTES,
        Some("0000000000000000000000000000000000000000000000000000000000000000"),
    )
    .err()
    .expect("mismatched sha256 must fail");
    assert!(
        err.to_string().contains("sha256 mismatch"),
        "unexpected err: {err}"
    );
    assert_eq!(PINNED_GUEST_WASM_SHA256.len(), 64);
}

#[tokio::test]
async fn health_endpoint_returns_wasmtime_quickjs() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;
    for path in ["/health", "/healthz"] {
        let mut stream = tokio::net::TcpStream::connect(srv.addr)
            .await
            .expect("connect tcp");
        let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).await.expect("write req");
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.expect("read resp");
        assert!(
            resp.starts_with("HTTP/1.1 200 OK"),
            "path={path} resp={resp}"
        );
        let body = resp.split("\r\n\r\n").nth(1).expect("http body");
        let health: HealthResponse = serde_json::from_str(body).expect("parse health json");
        assert_eq!(health.status, "ok");
        assert_eq!(health.engine, SANDBOX_ENGINE_ID);
    }
}

#[tokio::test]
async fn infinite_loop_traps_on_fuel_under_100ms() {
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;

    // Warm one tiny run first so JIT/allocator cold-start is out of the timing path.
    let (warm, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "return 1 + 1;".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    assert!(matches!(warm, SandboxToHostFrame::Done { ok: true, .. }));

    let t0 = Instant::now();
    let (done, calls) = run_ws_script(
        srv.addr,
        StartRequest {
            op: None,
            script: "while (true) {}".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    let wall = t0.elapsed();

    assert_eq!(calls, 0);
    match done {
        SandboxToHostFrame::Done {
            ok,
            error,
            fuel_consumed,
            ..
        } => {
            assert!(!ok, "infinite loop must fail");
            assert_eq!(error.as_deref(), Some("fuel_exhausted"));
            assert!(fuel_consumed > 0, "fuel_consumed must be recorded");
            assert!(
                wall < Duration::from_millis(100),
                "infinite loop took {wall:?}, expected < 100ms"
            );
        }
        other => panic!("expected Done, got {other:?}"),
    }
}

#[tokio::test]
async fn oom_100mb_and_string_doubling_trap_cleanly_without_crashing_server() {
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;

    // 1. Direct 100 MB TypedArray allocation.
    let (done1, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "const b = new Uint8Array(100 * 1024 * 1024); return b.length;".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match done1 {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok, "100MB allocation must fail");
            assert_eq!(error.as_deref(), Some("memory_limit_exceeded"));
        }
        other => panic!("expected Done, got {other:?}"),
    }

    // 2. Exponential string doubling allocation.
    let (done2, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "let s = 'A'.repeat(1024); while (true) { s = s + s; }".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match done2 {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok, "string doubling OOM must fail");
            assert_eq!(error.as_deref(), Some("memory_limit_exceeded"));
        }
        other => panic!("expected Done, got {other:?}"),
    }

    // 3. Server process must still cleanly execute a subsequent healthy script.
    let (done3, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "return { alive: true, sum: 21 + 21 };".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match done3 {
        SandboxToHostFrame::Done { ok, value, .. } => {
            assert!(ok, "server must remain healthy after OOM traps");
            assert_eq!(value, Some(json!({ "alive": true, "sum": 42 })));
        }
        other => panic!("expected Done, got {other:?}"),
    }
}

#[tokio::test]
async fn deep_recursion_traps_stack_overflow_without_crashing_server() {
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;

    let (done, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "function boom(n) { return boom(n + 1); } return boom(0);".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match done {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok, "deep recursion must fail");
            assert_eq!(error.as_deref(), Some("stack_overflow"));
        }
        other => panic!("expected Done, got {other:?}"),
    }

    // Server must remain alive after stack overflow trap.
    let (after, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: None,
            script: "return 'still-up';".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    assert!(matches!(
        after,
        SandboxToHostFrame::Done {
            ok: true,
            value: Some(Value::String(ref s)),
            ..
        } if s == "still-up"
    ));
}

#[tokio::test]
async fn dangerous_host_globals_are_strictly_undefined() {
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;

    let script = r#"
        return {
            fetch: typeof fetch,
            process: typeof process,
            Deno: typeof Deno,
            require: typeof require,
            XMLHttpRequest: typeof XMLHttpRequest,
            WebSocket: typeof WebSocket,
            Bun: typeof Bun
        };
    "#;

    let (done, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: script.to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;

    match done {
        SandboxToHostFrame::Done { ok, value, .. } => {
            assert!(ok, "global inspection script must succeed");
            assert_eq!(
                value,
                Some(json!({
                    "fetch": "undefined",
                    "process": "undefined",
                    "Deno": "undefined",
                    "require": "undefined",
                    "XMLHttpRequest": "undefined",
                    "WebSocket": "undefined",
                    "Bun": "undefined"
                }))
            );
        }
        other => panic!("expected Done, got {other:?}"),
    }
}

#[tokio::test]
async fn script_over_16kib_and_return_over_64kib_are_rejected() {
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;

    // 1. Script > 16 KiB.
    let oversized_script = format!("// {}\nreturn 1;", "a".repeat(HARD_MAX_SCRIPT_BYTES + 1));
    assert!(oversized_script.len() > HARD_MAX_SCRIPT_BYTES);
    let (done1, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: oversized_script,
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match done1 {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok);
            assert_eq!(error.as_deref(), Some("script_too_large"));
        }
        other => panic!("expected Done, got {other:?}"),
    }

    // 2. Return > 64 KiB.
    let (done2, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "return 'x'.repeat(70000);".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match done2 {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok);
            assert_eq!(error.as_deref(), Some("return_too_large"));
        }
        other => panic!("expected Done, got {other:?}"),
    }
}

#[tokio::test]
async fn recursive_execute_code_and_unadvertised_tools_are_blocked_without_ws_frames() {
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;

    // Even if `execute_code` is mistakenly passed in `available_tools`, the sandbox
    // strips and blocks it without ever sending a WS `call_tool` frame.
    let script = r#"
        let recErr = null;
        try {
            await swarm.call("execute_code", { script: "return 1;" });
        } catch (e) {
            recErr = String(e.message || e);
        }
        let unadvErr = null;
        try {
            await swarm.call("secret_admin_tool", {});
        } catch (e) {
            unadvErr = String(e.message || e);
        }
        return {
            hasExecuteCodeInTools: swarm.tools.includes("execute_code"),
            recErr,
            unadvErr
        };
    "#;

    let (done, calls) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: script.to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec!["execute_code".to_string(), "search_tools".to_string()],
        },
        |_, _, _| panic!("host must never receive blocked tool calls"),
    )
    .await;

    assert_eq!(calls, 0);
    match done {
        SandboxToHostFrame::Done {
            ok,
            value,
            tool_calls_made,
            ..
        } => {
            assert!(ok, "caught errors should return cleanly");
            assert_eq!(tool_calls_made, 0);
            let v = value.expect("value");
            assert_eq!(v["hasExecuteCodeInTools"], json!(false));
            assert!(
                v["recErr"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("recursive_execute_code_blocked"),
                "recErr={}",
                v["recErr"]
            );
            assert!(
                v["unadvErr"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("tool_not_available"),
                "unadvErr={}",
                v["unadvErr"]
            );
        }
        other => panic!("expected Done, got {other:?}"),
    }
}

#[tokio::test]
async fn multihop_5_sequential_tool_calls_pass_outputs_end_to_end() {
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;

    let script = r#"
        const s1 = await swarm.call("list_earning_opportunities", { limit: 5 });
        const topTask = s1.tasks[0];
        const s2 = await swarm.call("shillbot_get_task_details", { task_id: topTask.id });
        const s3 = await swarm.call("agent_profile", { wallet: s2.poster_wallet });
        const s4 = await swarm.call("agent_trust_score", { wallet: s2.poster_wallet });
        const s5 = await swarm.call("shillbot_preflight_task", {
            task_id: topTask.id,
            poster_tier: s3.tier,
            trust: s4.score
        });
        return {
            task_id: topTask.id,
            poster: s2.poster_wallet,
            tier: s3.tier,
            trust: s4.score,
            preflight_ok: s5.ready,
            chain_proof: s5.echo
        };
    "#;

    let (done, observed_calls) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: script.to_string(),
            limits: SandboxRunLimits {
                max_tool_calls: 8,
                ..SandboxRunLimits::default()
            },
            available_tools: vec![
                "list_earning_opportunities".to_string(),
                "shillbot_get_task_details".to_string(),
                "agent_profile".to_string(),
                "agent_trust_score".to_string(),
                "shillbot_preflight_task".to_string(),
            ],
        },
        |_id, name, args| match name.as_str() {
            "list_earning_opportunities" => Ok(json!({
                "tasks": [{ "id": "task-alpha-99", "bounty_sol": 0.25 }]
            })),
            "shillbot_get_task_details" => {
                assert_eq!(args["task_id"], "task-alpha-99");
                Ok(json!({ "poster_wallet": "PosterWallet111" }))
            }
            "agent_profile" => {
                assert_eq!(args["wallet"], "PosterWallet111");
                Ok(json!({ "tier": "Reputable", "bug_bounties": 2 }))
            }
            "agent_trust_score" => {
                assert_eq!(args["wallet"], "PosterWallet111");
                Ok(json!({ "score": 0.91 }))
            }
            "shillbot_preflight_task" => {
                assert_eq!(args["task_id"], "task-alpha-99");
                assert_eq!(args["poster_tier"], "Reputable");
                assert_eq!(args["trust"], 0.91);
                Ok(json!({
                    "ready": true,
                    "echo": format!("{}|{}|{}", args["task_id"], args["poster_tier"], args["trust"])
                }))
            }
            other => Err(format!("unexpected tool {other}")),
        },
    )
    .await;

    assert_eq!(observed_calls, 5);
    match done {
        SandboxToHostFrame::Done {
            ok,
            value,
            fuel_consumed,
            tool_calls_made,
            ..
        } => {
            assert!(ok, "5-hop chain must succeed");
            assert_eq!(tool_calls_made, 5);
            assert!(fuel_consumed > 0);
            assert_eq!(
                value,
                Some(json!({
                    "task_id": "task-alpha-99",
                    "poster": "PosterWallet111",
                    "tier": "Reputable",
                    "trust": 0.91,
                    "preflight_ok": true,
                    "chain_proof": "\"task-alpha-99\"|\"Reputable\"|0.91"
                }))
            );
        }
        other => panic!("expected Done, got {other:?}"),
    }
}

#[tokio::test]
async fn promise_all_enforces_max_concurrent_subcalls_le_2_and_max_tool_calls() {
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;
    let url = format!("ws://{}/v1/run", srv.addr);
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");

    let script = r#"
        const results = await Promise.all([
            swarm.call("slow_echo", { n: 1 }),
            swarm.call("slow_echo", { n: 2 }),
            swarm.call("slow_echo", { n: 3 }),
            swarm.call("slow_echo", { n: 4 })
        ]);
        let fifthErr = null;
        try {
            await swarm.call("slow_echo", { n: 5 });
        } catch (e) {
            fifthErr = String(e.message || e);
        }
        return { results, fifthErr };
    "#;

    let start = StartRequest {
        op: Some("start".to_string()),
        script: script.to_string(),
        limits: SandboxRunLimits {
            max_tool_calls: 4,
            max_concurrent_subcalls: 10, // Sandbox must clamp to HARD_MAX_CONCURRENT_SUBCALLS (2)
            ..SandboxRunLimits::default()
        },
        available_tools: vec!["slow_echo".to_string()],
    };
    ws.send(Message::Text(serde_json::to_string(&start).unwrap().into()))
        .await
        .unwrap();

    // Handle WS frames with a small delay so overlapping in-flight calls are observed cleanly.
    let (mut ws_tx, mut ws_rx) = ws.split();
    let (reply_tx, mut reply_rx) = tokio::sync::mpsc::channel::<String>(16);
    let in_flight = Arc::new(AtomicUsize::new(0));
    let peak_in_flight = Arc::new(AtomicUsize::new(0));

    let done_frame = loop {
        tokio::select! {
            Some(reply_json) = reply_rx.recv() => {
                ws_tx.send(Message::Text(reply_json.into())).await.unwrap();
            }
            Some(item) = ws_rx.next() => {
                let Message::Text(text) = item.expect("ws frame") else { continue };
                let frame: SandboxToHostFrame = serde_json::from_str(&text).unwrap();
                match frame {
                    SandboxToHostFrame::CallTool { id, args, .. } => {
                        let cur = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        peak_in_flight.fetch_max(cur, Ordering::SeqCst);
                        let reply_tx = reply_tx.clone();
                        let in_flight = in_flight.clone();
                        tokio::spawn(async move {
                            // Wide enough for slow debug-mode CI runners to dispatch the
                            // second concurrent Promise.all subcall before the first finishes.
                            tokio::time::sleep(Duration::from_millis(250)).await;
                            in_flight.fetch_sub(1, Ordering::SeqCst);
                            let n = args["n"].as_i64().unwrap_or(0);
                            let reply = json!({
                                "op": "tool_result",
                                "id": id,
                                "ok": true,
                                "result": n * 10
                            });
                            let _ = reply_tx.send(reply.to_string()).await;
                        });
                    }
                    done @ SandboxToHostFrame::Done { .. } => break done,
                }
            }
            else => panic!("ws stream ended without done"),
        }
    };

    let peak = peak_in_flight.load(Ordering::SeqCst);
    assert!(
        peak <= 2,
        "peak in-flight subcalls ({peak}) exceeded hard limit 2"
    );
    assert_eq!(
        peak, 2,
        "Promise.all should utilize up to 2 concurrent subcalls"
    );

    match done_frame {
        SandboxToHostFrame::Done {
            ok,
            value,
            tool_calls_made,
            ..
        } => {
            assert!(ok);
            assert_eq!(tool_calls_made, 4);
            let v = value.expect("value");
            assert_eq!(v["results"], json!([10, 20, 30, 40]));
            assert!(
                v["fifthErr"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("max_tool_calls_exceeded"),
                "fifthErr={}",
                v["fifthErr"]
            );
        }
        other => panic!("expected Done, got {other:?}"),
    }
}

#[tokio::test]
async fn cross_run_isolation_and_wrapper_breakout_defense() {
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;

    // 1. Mutate globalThis and Object.prototype in Run 1.
    let (r1, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "globalThis.leaked = 'secret'; Object.prototype.polluted = 123; return 1;"
                .to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    assert!(matches!(r1, SandboxToHostFrame::Done { ok: true, .. }));

    // 2. Run 2 must see a pristine isolated Store/JSContext.
    let (r2, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "return { leaked: typeof globalThis.leaked, polluted: typeof ({}).polluted };"
                .to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match r2 {
        SandboxToHostFrame::Done { ok, value, .. } => {
            assert!(ok);
            assert_eq!(
                value,
                Some(json!({ "leaked": "undefined", "polluted": "undefined" }))
            );
        }
        other => panic!("expected Done, got {other:?}"),
    }

    // 3. Syntax-breakout injection attempt must fail cleanly as syntax_error.
    let (r3, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "})(); return 'breakout'; (async () => {".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match r3 {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok);
            assert_eq!(error.as_deref(), Some("syntax_error"));
        }
        other => panic!("expected Done, got {other:?}"),
    }
}

#[tokio::test]
async fn wall_clock_timeout_and_concurrency_bulkhead_work_cleanly() {
    let srv = spawn_test_server(1).await; // Only 1 concurrent run slot!

    let url = format!("ws://{}/v1/run", srv.addr);
    let (mut ws1, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws1 connect");

    let start1 = StartRequest {
        op: Some("start".to_string()),
        script: "return await swarm.call('hang_tool', {});".to_string(),
        limits: SandboxRunLimits {
            wall_clock_ms: 250,
            ..SandboxRunLimits::default()
        },
        available_tools: vec!["hang_tool".to_string()],
    };
    ws1.send(Message::Text(
        serde_json::to_string(&start1).unwrap().into(),
    ))
    .await
    .unwrap();

    // Wait until ws1 emits `call_tool`, confirming slot 1 is held active.
    let first = ws1.next().await.expect("call_tool frame").expect("ok");
    let Message::Text(first_txt) = first else {
        panic!("expected text frame");
    };
    assert!(
        matches!(
            serde_json::from_str::<SandboxToHostFrame>(&first_txt).unwrap(),
            SandboxToHostFrame::CallTool { .. }
        ),
        "expected CallTool"
    );

    // Second concurrent WS upgrade while slot 1 is held must fail fast with 503.
    let second_res = tokio_tungstenite::connect_async(&url).await;
    match second_res {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status().as_u16(), 503);
        }
        other => panic!("expected HTTP 503 bulkhead rejection, got {other:?}"),
    }

    // Never reply to `hang_tool`: ws1 must abort via wall_clock_timeout.
    let terminal = tokio::time::timeout(Duration::from_secs(2), ws1.next())
        .await
        .expect("must timeout well under 2s")
        .expect("done frame")
        .expect("ws ok");
    let Message::Text(done_txt) = terminal else {
        panic!("expected text done frame");
    };
    let done: SandboxToHostFrame = serde_json::from_str(&done_txt).unwrap();
    match done {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok);
            assert_eq!(error.as_deref(), Some("wall_clock_timeout"));
        }
        other => panic!("expected Done, got {other:?}"),
    }
}

#[tokio::test]
async fn limits_clamping_unresolved_promise_and_tool_error_propagation() {
    // 1. Verify hard ceiling clamping on SandboxRunLimits.
    let extreme = SandboxRunLimits {
        max_tool_calls: 999,
        max_concurrent_subcalls: 99,
        wall_clock_ms: 999_999,
        max_return_bytes: 999_999_999,
        fuel_limit: u64::MAX,
        memory_limit_bytes: 512 * 1024 * 1024,
    }
    .clamp_to_hard_limits();
    assert_eq!(
        extreme.max_tool_calls,
        mcp_code_sandbox::protocol::HARD_MAX_TOOL_CALLS
    );
    assert_eq!(
        extreme.max_concurrent_subcalls,
        mcp_code_sandbox::protocol::HARD_MAX_CONCURRENT_SUBCALLS
    );
    assert_eq!(
        extreme.wall_clock_ms,
        mcp_code_sandbox::protocol::HARD_MAX_WALL_CLOCK_MS
    );
    assert_eq!(
        extreme.max_return_bytes,
        mcp_code_sandbox::protocol::HARD_MAX_RETURN_BYTES
    );
    assert_eq!(
        extreme.fuel_limit,
        mcp_code_sandbox::protocol::HARD_MAX_FUEL_LIMIT
    );
    assert_eq!(
        extreme.memory_limit_bytes,
        mcp_code_sandbox::protocol::HARD_MAX_MEMORY_BYTES
    );

    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;

    // 2. Unresolved promise aborts immediately (< 500ms) instead of waiting 15s.
    let t0 = Instant::now();
    let (done_unres, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "await new Promise(() => {}); return 1;".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    assert!(t0.elapsed() < Duration::from_millis(500));
    match done_unres {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok);
            assert_eq!(error.as_deref(), Some("unresolved_promise"));
        }
        other => panic!("expected Done, got {other:?}"),
    }

    // 3. Host `tool_result` with `ok: false` rejects the JS promise cleanly for try/catch recovery.
    let (done_err_prop, calls) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: r#"
                try {
                    await swarm.call("flaky_tool", {});
                    return { recovered: false };
                } catch (e) {
                    return { recovered: true, msg: String(e.message || e) };
                }
            "#
            .to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec!["flaky_tool".to_string()],
        },
        |_, _, _| Err("busy".to_string()),
    )
    .await;
    assert_eq!(calls, 1);
    match done_err_prop {
        SandboxToHostFrame::Done { ok, value, .. } => {
            assert!(ok);
            assert_eq!(value, Some(json!({ "recovered": true, "msg": "busy" })));
        }
        other => panic!("expected Done, got {other:?}"),
    }

    // 4. Malformed Start JSON returns clean `invalid_start` done frame.
    let url = format!("ws://{}/v1/run", srv.addr);
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    ws.send(Message::Text("{not valid json".into()))
        .await
        .unwrap();
    let frame = ws.next().await.expect("frame").expect("ok");
    let Message::Text(txt) = frame else {
        panic!("expected text");
    };
    let done: SandboxToHostFrame = serde_json::from_str(&txt).unwrap();
    match done {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok);
            assert_eq!(error.as_deref(), Some("invalid_start"));
        }
        other => panic!("expected Done, got {other:?}"),
    }
}

#[tokio::test]
async fn p3_h1_typed_array_fill_consumes_proportional_fuel_and_ws_disconnect_cancels() {
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;

    // 1. P3-H1: Repeated 4 MiB TypedArray.fill(i) MUST exhaust Wasmtime fuel quickly
    //    (proving -mcpu=mvp fuel-metered memset/calloc eliminated 1-fuel bulk-memory DoS!).
    let t0 = Instant::now();
    let (done, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "const a = new Uint8Array(4 * 1024 * 1024); for (let i = 0; i < 50; i++) { a.fill(i); } return a[0];"
                .to_string(),
            limits: SandboxRunLimits {
                fuel_limit: 50_000_000,
                wall_clock_ms: 5_000,
                ..SandboxRunLimits::default()
            },
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    let elapsed = t0.elapsed();
    match done {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok);
            assert_eq!(
                error.as_deref(),
                Some("fuel_exhausted"),
                "4 MiB fill loop must trap on fuel_exhausted, got {error:?}"
            );
            assert!(
                elapsed < Duration::from_secs(3),
                "fill loop took too long: {elapsed:?}"
            );
        }
        other => panic!("expected Done, got {other:?}"),
    }

    // 2. P3-H1: Dropping a WS client during a CPU-heavy run cancels execution promptly
    //    and releases the bulkhead slot for the next caller.
    let srv1 = spawn_test_server(1).await;
    let url = format!("ws://{}/v1/run", srv1.addr);
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    ws.send(Message::Text(
        serde_json::to_string(&StartRequest {
            op: Some("start".to_string()),
            script: "let x = 0; while (true) { x = (x + 1) | 0; }".to_string(),
            limits: SandboxRunLimits {
                fuel_limit: 50_000_000,
                wall_clock_ms: 10_000,
                ..SandboxRunLimits::default()
            },
            available_tools: vec![],
        })
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(25)).await;
    drop(ws);

    // Slot must free up rapidly after client drop!
    let mut reacquired = false;
    for _ in 0..40 {
        if let Ok((mut ws2, _)) = tokio_tungstenite::connect_async(&url).await {
            let _ = ws2.close(None).await;
            reacquired = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        reacquired,
        "sandbox slot must be released promptly after WS disconnect"
    );
}

#[tokio::test]
async fn p3_h2_h3_m1_m3_bridge_c_hardening_regressions() {
    let srv = spawn_test_server(DEFAULT_MAX_CONCURRENT_RUNS).await;

    // 1. P3-H2: `available_tools: ["abcde"]` produces `config_len % 16 == 12` (108 bytes).
    //    NUL-terminated config copy MUST parse cleanly and expose `swarm.tools == ["abcde"]`.
    let (r_cfg, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "return { tools: swarm.tools };".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec!["abcde".to_string()],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match r_cfg {
        SandboxToHostFrame::Done { ok, value, .. } => {
            assert!(ok, "P3-H2 config_len%16==12 must succeed: {value:?}");
            assert_eq!(value, Some(json!({ "tools": ["abcde"] })));
        }
        other => panic!("expected Done, got {other:?}"),
    }

    // 2. P3-H3: Re-entrant `swarm.call` inside `args.toJSON()` must be rejected cleanly
    //    without clobbering pending slots or deadlocking `host_wait_result` for 15s!
    let t_reent = Instant::now();
    let (r_reent, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: r#"
                let innerErr = null;
                const hostileArgs = {
                    toJSON() {
                        swarm.call("ping", { inner: true }).catch(e => { innerErr = String(e); });
                        return { outer: true };
                    }
                };
                const res = await swarm.call("ping", hostileArgs);
                return { res, innerErr };
            "#
            .to_string(),
            limits: SandboxRunLimits {
                wall_clock_ms: 4_000,
                ..SandboxRunLimits::default()
            },
            available_tools: vec!["ping".to_string()],
        },
        |_, _, args| Ok(json!({ "echo": args })),
    )
    .await;
    assert!(
        t_reent.elapsed() < Duration::from_secs(2),
        "re-entrant swarm.call must never hang"
    );
    match r_reent {
        SandboxToHostFrame::Done { ok, value, .. } => {
            assert!(ok, "outer call should complete cleanly: {value:?}");
            let v = value.unwrap();
            assert!(
                v["innerErr"]
                    .as_str()
                    .is_some_and(|s| s.contains("reentrant_tool_call_blocked")),
                "re-entrant inner swarm.call must be blocked: {v:?}"
            );
        }
        other => panic!("expected Done, got {other:?}"),
    }

    // 3. P3-M1: Hostile `Object.prototype.result` / `Object.prototype.error` getters
    //    must NEVER intercept `tool_result` settling!
    let (r_proto, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: r#"
                Object.defineProperty(Object.prototype, "result", {
                    get() { throw new Error("proto_getter_triggered"); }
                });
                Object.defineProperty(Object.prototype, "error", {
                    get() { throw new Error("proto_error_getter_triggered"); }
                });
                const okVal = await swarm.call("ok_tool", {});
                let caught = null;
                try { await swarm.call("fail_tool", {}); } catch (e) { caught = e.message; }
                return { okVal, caught };
            "#
            .to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec!["ok_tool".to_string(), "fail_tool".to_string()],
        },
        |_, name, _| {
            if name == "ok_tool" {
                Ok(json!({ "clean": true }))
            } else {
                Err("expected_tool_err".to_string())
            }
        },
    )
    .await;
    match r_proto {
        SandboxToHostFrame::Done { ok, value, .. } => {
            assert!(
                ok,
                "proto getter attack must not corrupt Promise settling: {value:?}"
            );
            assert_eq!(
                value,
                Some(json!({ "okVal": { "clean": true }, "caught": "expected_tool_err" }))
            );
        }
        other => panic!("expected Done, got {other:?}"),
    }

    // 4. P3-M3: `throw Object.create(null)`, `throw "out of memory"`, and long multi-byte UTF-8
    //    errors must NEVER spoof `memory_limit_exceeded` or produce invalid UTF-8 JSON!
    let (r_null_proto, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "throw Object.create(null);".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match r_null_proto {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok);
            assert_eq!(error.as_deref(), Some("script_error"));
        }
        other => panic!("expected Done, got {other:?}"),
    }

    let (r_spoof, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "throw 'out of memory';".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match r_spoof {
        SandboxToHostFrame::Done { ok, error, .. } => {
            assert!(!ok);
            assert_eq!(error.as_deref(), Some("script_error"));
        }
        other => panic!("expected Done, got {other:?}"),
    }

    let (r_utf8, _) = run_ws_script(
        srv.addr,
        StartRequest {
            op: Some("start".to_string()),
            script: "throw new Error('🔥'.repeat(300));".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| unreachable!(),
    )
    .await;
    match r_utf8 {
        SandboxToHostFrame::Done {
            ok, error, message, ..
        } => {
            assert!(!ok);
            assert_eq!(error.as_deref(), Some("script_error"));
            assert!(message.as_deref().is_some_and(|m| m.contains('🔥')));
        }
        other => panic!("expected Done, got {other:?}"),
    }
}
