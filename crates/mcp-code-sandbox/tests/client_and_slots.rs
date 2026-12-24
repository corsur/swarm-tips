//! End-to-end integration tests for `SandboxClient` and `PrioritySlotPool`
//! against a live loopback `mcp-code-sandbox` WebSocket server.

#![cfg(feature = "runtime")]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::header::AUTHORIZATION;
use axum::middleware::{self, Next};
use axum::response::Response;
use mcp_code_sandbox::client::SandboxClient;
use mcp_code_sandbox::engine::SandboxEngine;
use mcp_code_sandbox::protocol::{SandboxRunLimits, StartRequest};
use mcp_code_sandbox::server::{
    build_router, AppState, SandboxAuthPolicy, DEFAULT_MAX_CONCURRENT_RUNS,
};
use mcp_code_sandbox::slots::{PrioritySlotPool, SlotLane};
use serde_json::{json, Value};
use tokio::net::TcpListener;

async fn spawn_header_capturing_server() -> (
    SocketAddr,
    Arc<Mutex<Vec<Option<String>>>>,
    tokio::task::JoinHandle<()>,
) {
    let engine = SandboxEngine::new().expect("engine init");
    let state = AppState::new(engine, DEFAULT_MAX_CONCURRENT_RUNS)
        .with_auth_policy(SandboxAuthPolicy::Disabled);
    let captured: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_layer = captured.clone();

    let app = build_router(state).layer(middleware::from_fn(
        move |req: axum::extract::Request, next: Next| {
            let captured_layer = captured_layer.clone();
            async move {
                let auth = req
                    .headers()
                    .get(AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(ToOwned::to_owned);
                captured_layer.lock().unwrap().push(auth);
                let resp: Response = next.run(req).await;
                resp
            }
        },
    ));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, captured, handle)
}

#[tokio::test]
async fn sandbox_client_sends_oidc_bearer_header_and_collects_5hop_tool_trace() {
    let (addr, captured_headers, _handle) = spawn_header_capturing_server().await;
    let oidc_token = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.oidc-test-token";

    let script = r#"
        const a = await swarm.call("step_one", { seed: 7 });
        const b = await swarm.call("step_two", { v: a.n });
        const c = await swarm.call("step_three", { v: b.n });
        const d = await swarm.call("step_four", { v: c.n });
        const e = await swarm.call("step_five", { v: d.n });
        return { final_n: e.n };
    "#;

    let outcome = SandboxClient::run(
        &format!("http://{addr}"),
        Some(oidc_token),
        StartRequest {
            op: None,
            script: script.to_string(),
            limits: SandboxRunLimits {
                max_tool_calls: 8,
                ..SandboxRunLimits::default()
            },
            available_tools: vec![
                "step_one".to_string(),
                "step_two".to_string(),
                "step_three".to_string(),
                "step_four".to_string(),
                "step_five".to_string(),
            ],
        },
        |name: String, args: Value| async move {
            match name.as_str() {
                "step_one" => Ok(json!({ "n": args["seed"].as_i64().unwrap() + 1 })),
                "step_two" => Ok(json!({ "n": args["v"].as_i64().unwrap() * 2 })),
                "step_three" => Ok(json!({ "n": args["v"].as_i64().unwrap() + 10 })),
                "step_four" => Ok(json!({ "n": args["v"].as_i64().unwrap() * 3 })),
                "step_five" => Ok(json!({ "n": args["v"].as_i64().unwrap() - 5 })),
                other => Err(format!("unknown tool {other}")),
            }
        },
    )
    .await
    .expect("SandboxClient::run must succeed");

    assert!(outcome.ok, "outcome={outcome:?}");
    // (((7 + 1) * 2 + 10) * 3) - 5 = 73
    assert_eq!(outcome.value, Some(json!({ "final_n": 73 })));
    assert_eq!(outcome.tool_calls_made, 5);
    assert!(outcome.fuel_consumed > 0);
    assert_eq!(outcome.tool_trace.len(), 5);
    assert_eq!(
        outcome
            .tool_trace
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        vec![
            "step_one",
            "step_two",
            "step_three",
            "step_four",
            "step_five"
        ]
    );
    assert!(outcome.tool_trace.iter().all(|e| e.ok && e.error.is_none()));

    // Verify GCP OIDC ID token was transmitted strictly on the HTTP upgrade Authorization header.
    let headers = captured_headers.lock().unwrap().clone();
    assert_eq!(headers.len(), 1);
    assert_eq!(
        headers[0].as_deref(),
        Some("Bearer eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.oidc-test-token")
    );
}

#[tokio::test]
async fn sandbox_client_drives_concurrent_promise_all_callbacks_and_records_errors() {
    let (addr, _captured, _handle) = spawn_header_capturing_server().await;
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));

    let script = r#"
        const [r1, r2, r3] = await Promise.all([
            swarm.call("work", { id: 1 }),
            swarm.call("work", { id: 2 }),
            swarm.call("work", { id: 3 })
        ]);
        let recovered = null;
        try {
            await swarm.call("fail_me", {});
        } catch (e) {
            recovered = String(e.message || e);
        }
        return { sum: r1 + r2 + r3, recovered };
    "#;

    let t0 = Instant::now();
    let active_c = active.clone();
    let peak_c = peak.clone();
    let outcome = SandboxClient::run(
        &format!("ws://{addr}/v1/run"),
        None,
        StartRequest {
            op: Some("start".to_string()),
            script: script.to_string(),
            limits: SandboxRunLimits {
                max_tool_calls: 6,
                max_concurrent_subcalls: 2,
                ..SandboxRunLimits::default()
            },
            available_tools: vec!["work".to_string(), "fail_me".to_string()],
        },
        move |name: String, args: Value| {
            let active = active_c.clone();
            let peak = peak_c.clone();
            async move {
                if name == "fail_me" {
                    return Err("busy".to_string());
                }
                let cur = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(cur, Ordering::SeqCst);
                // Wide enough for slow debug-mode CI runners to dispatch the
                // second concurrent Promise.all subcall before the first completes.
                tokio::time::sleep(Duration::from_millis(250)).await;
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(json!(args["id"].as_i64().unwrap_or(0) * 100))
            }
        },
    )
    .await
    .expect("SandboxClient::run ok");

    let elapsed = t0.elapsed();
    assert!(outcome.ok, "outcome={outcome:?}");
    assert_eq!(
        outcome.value,
        Some(json!({ "sum": 600, "recovered": "busy" }))
    );
    assert_eq!(outcome.tool_calls_made, 4);
    assert_eq!(outcome.tool_trace.len(), 4);
    assert_eq!(peak.load(Ordering::SeqCst), 2);
    assert!(
        elapsed < Duration::from_secs(5),
        "concurrent batch took too long: {elapsed:?}"
    );
    let err_entry = outcome
        .tool_trace
        .iter()
        .find(|t| t.name == "fail_me")
        .expect("fail_me trace entry");
    assert!(!err_entry.ok);
    assert_eq!(err_entry.error.as_deref(), Some("busy"));
}

#[tokio::test]
async fn priority_slot_pool_protects_wallet_verified_caller_under_session_verified_load() {
    let (addr, _captured, _handle) = spawn_header_capturing_server().await;
    let pool = PrioritySlotPool::default_three_plus_one();

    // Saturate all 3 shared slots as SessionVerified callers.
    let s1 = pool.try_acquire(false).expect("s1");
    let s2 = pool.try_acquire(false).expect("s2");
    let s3 = pool.try_acquire(false).expect("s3");
    assert!(pool.try_acquire(false).is_none());

    // Priority caller (WalletVerified/Reputable) acquires reserved 4th slot and executes cleanly.
    let p4 = pool.try_acquire(true).expect("reserved priority slot");
    assert_eq!(p4.lane(), SlotLane::ReservedPriority);
    assert!(pool.try_acquire(true).is_none());

    let outcome = SandboxClient::run(
        &format!("ws://{addr}/v1/run"),
        None,
        StartRequest {
            op: Some("start".to_string()),
            script: "return { priority_lane: true };".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _| async { unreachable!() },
    )
    .await
    .expect("priority run ok");
    assert!(outcome.ok);
    assert_eq!(outcome.value, Some(json!({ "priority_lane": true })));

    drop((s1, s2, s3, p4));
    assert_eq!(pool.in_use(), 0);
}

#[tokio::test]
async fn p1_01_ed25519_signed_ws_run_succeeds_alongside_oidc_bearer_and_rejects_wrong_key() {
    use ed25519_dalek::SigningKey;
    use mcp_code_sandbox::auth::{HEADER_SANDBOX_SIGNATURE, HEADER_SANDBOX_TIMESTAMP};

    let caller_sk = SigningKey::from_bytes(&[0x55u8; 32]);
    let caller_vk = caller_sk.verifying_key();
    let wrong_sk = SigningKey::from_bytes(&[0xAAu8; 32]);

    let engine = SandboxEngine::new().expect("engine init");
    let state = AppState::new(engine, DEFAULT_MAX_CONCURRENT_RUNS)
        .with_auth_policy(SandboxAuthPolicy::from_verifying_key(caller_vk));
    type CapturedSignedHeaders = (Option<String>, Option<String>, Option<String>);
    let seen_headers: Arc<Mutex<Vec<CapturedSignedHeaders>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = seen_headers.clone();

    let app = build_router(state).layer(middleware::from_fn(
        move |req: axum::extract::Request, next: Next| {
            let seen_clone = seen_clone.clone();
            async move {
                let auth = req
                    .headers()
                    .get(AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(ToOwned::to_owned);
                let ts = req
                    .headers()
                    .get(HEADER_SANDBOX_TIMESTAMP)
                    .and_then(|v| v.to_str().ok())
                    .map(ToOwned::to_owned);
                let sig = req
                    .headers()
                    .get(HEADER_SANDBOX_SIGNATURE)
                    .and_then(|v| v.to_str().ok())
                    .map(ToOwned::to_owned);
                seen_clone.lock().unwrap().push((auth, ts, sig));
                next.run(req).await
            }
        },
    ));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1. Valid Ed25519 signing key + Cloud Run OIDC Bearer header succeeds end-to-end.
    let outcome = SandboxClient::run_with_id_and_signing_key(
        &format!("http://{addr}"),
        Some("oidc-iam-invoker-token"),
        Some(&caller_sk),
        StartRequest {
            op: Some("start".to_string()),
            script: "return { signed: true, sum: 21 + 21 };".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| async { unreachable!() },
    )
    .await
    .expect("valid Ed25519 signed WS run must succeed");
    assert!(outcome.ok, "outcome={outcome:?}");
    assert_eq!(outcome.value, Some(json!({ "signed": true, "sum": 42 })));

    // Confirm BOTH OIDC Bearer AND X-Sandbox-Timestamp + X-Sandbox-Signature were attached.
    {
        let h = seen_headers.lock().unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].0.as_deref(), Some("Bearer oidc-iam-invoker-token"));
        assert!(h[0].1.as_deref().is_some_and(|s| !s.is_empty()));
        assert!(h[0].2.as_deref().is_some_and(|s| s.len() == 128));
    }

    // 2. Missing signature fails closed with HTTP 401.
    let missing_err = SandboxClient::run_with_id_and_signing_key(
        &format!("http://{addr}"),
        Some("oidc-iam-invoker-token"),
        None,
        StartRequest {
            op: Some("start".to_string()),
            script: "return 1;".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| async { unreachable!() },
    )
    .await
    .expect_err("unsigned request must fail with 401");
    assert!(
        missing_err.to_string().contains("401"),
        "expected HTTP 401, got {missing_err}"
    );

    // 3. Wrong Ed25519 key fails closed with HTTP 401.
    let wrong_err = SandboxClient::run_with_id_and_signing_key(
        &format!("http://{addr}"),
        Some("oidc-iam-invoker-token"),
        Some(&wrong_sk),
        StartRequest {
            op: Some("start".to_string()),
            script: "return 1;".to_string(),
            limits: SandboxRunLimits::default(),
            available_tools: vec![],
        },
        |_, _, _| async { unreachable!() },
    )
    .await
    .expect_err("wrong Ed25519 signing key must fail with 401");
    assert!(
        wrong_err.to_string().contains("401"),
        "expected HTTP 401, got {wrong_err}"
    );

    handle.abort();
}
