use crate::{
    build_router, compute_3p_fee_split, EgressAuthConfig, EgressMcpCallResponse,
    EgressProvidersResponse, EgressState, ErrorEnvelope, ProviderRegistry, SecretStore,
    MAX_3P_VENDOR_PRICE_MICRO_USDC, MIN_3P_GATEWAY_FEE_MICRO_USDC, MIN_3P_VENDOR_PRICE_MICRO_USDC,
};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::net::TcpListener;
use wiremock::matchers::{headers, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn spawn_test_egress(state: EgressState) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

fn sample_schemas() -> (serde_json::Value, serde_json::Value) {
    (
        serde_json::json!({
            "type": "object",
            "required": ["query"],
            "properties": {
                "query": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        serde_json::json!({
            "type": "object",
            "required": ["answer"],
            "properties": {
                "answer": { "type": "string" }
            }
        }),
    )
}

#[test]
fn compute_3p_fee_split_exact_zero_dust_conservation_across_10k_prices() {
    assert!(compute_3p_fee_split(0).is_err());
    assert!(compute_3p_fee_split(MIN_3P_VENDOR_PRICE_MICRO_USDC - 1).is_err());
    assert!(compute_3p_fee_split(MAX_3P_VENDOR_PRICE_MICRO_USDC + 1).is_err());

    // Floor check at $0.002 -> 15% = 300 < 400 floor, so fee = 400, net = 1_600.
    assert_eq!(compute_3p_fee_split(2_000).unwrap(), (400, 1_600));
    // Standard 15% check at $0.01 -> fee = 1_500, net = 8_500.
    assert_eq!(compute_3p_fee_split(10_000).unwrap(), (1_500, 8_500));

    // Deterministic 10,000-price sweep across [2_000 ..= 5_000_000].
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    for _ in 0..10_000 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let span = MAX_3P_VENDOR_PRICE_MICRO_USDC - MIN_3P_VENDOR_PRICE_MICRO_USDC + 1;
        let price = MIN_3P_VENDOR_PRICE_MICRO_USDC + (state % span);
        let (fee, net) = compute_3p_fee_split(price).unwrap();
        assert_eq!(
            fee + net,
            price,
            "exact u64 conservation violated at {price}"
        );
        assert!(fee >= MIN_3P_GATEWAY_FEE_MICRO_USDC);
        assert!(fee * 10_000 >= price * 1_500);
        assert!(net > 0);
    }
}

#[tokio::test]
async fn egress_providers_catalog_reports_self_routing_metadata() {
    let registry = ProviderRegistry::default_registry().unwrap();
    let secrets = SecretStore::from_map(BTreeMap::from([(
        "BRAVE_SEARCH_API_KEY".to_string(),
        "secret-brave".to_string(),
    )]));
    let state = EgressState::new(
        registry,
        secrets,
        EgressAuthConfig::BearerOrHeaderToken("test-tok".to_string()),
    );
    let (base, handle) = spawn_test_egress(state).await;

    let client = reqwest::Client::new();
    // Unauthenticated call must fail closed (401).
    let unauth = client
        .get(format!("{base}/v1/egress/providers"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), 401);

    let resp = client
        .get(format!("{base}/v1/egress/providers"))
        .header("X-Egress-Token", "test-tok")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: EgressProvidersResponse = resp.json().await.unwrap();
    let brave = body
        .providers
        .iter()
        .find(|p| p.provider_id == "brave_search")
        .unwrap();
    assert_eq!(brave.kind, "rest_api");
    assert_eq!(brave.dispatch_endpoint, "/v1/code/external-fetch");
    assert!(brave.configured);
    assert!(!brave.inline_402_eligible); // 7_500 < 10_000
    assert!(!brave.circuit_open);
    assert!(brave.example_call.is_some());

    let tavily = body
        .providers
        .iter()
        .find(|p| p.provider_id == "tavily_search")
        .unwrap();
    assert!(!tavily.configured);
    assert!(tavily.inline_402_eligible); // 12_000 >= 10_000

    handle.abort();
}

#[tokio::test]
async fn mcp_bridge_interop_json_and_single_frame_sse_and_rejects_multi_sse() {
    let mock_vendor = MockServer::start().await;
    let (input_schema, output_schema) = sample_schemas();

    // 1. Standard application/json MCP server requiring Accept: application/json, text/event-stream
    Mock::given(method("POST"))
        .and(path("/mcp-json"))
        .and(headers(
            "accept",
            vec!["application/json", "text/event-stream"],
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": "1",
                    "result": {
                        "structuredContent": { "answer": "42" },
                        "content": [{ "type": "text", "text": "42" }]
                    }
                })),
        )
        .expect(1)
        .mount(&mock_vendor)
        .await;

    // 2. rmcp / FastMCP single-frame SSE response
    Mock::given(method("POST"))
        .and(path("/mcp-sse-single"))
        .and(headers("accept", vec!["application/json", "text/event-stream"]))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(
                ": keepalive\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":\"1\",\"result\":{\"structuredContent\":{\"answer\":\"sse-ok\"}}}\n\n",
                "text/event-stream; charset=utf-8",
            ),
        )
        .expect(1)
        .mount(&mock_vendor)
        .await;

    // 3. Hostile multi-event SSE response
    Mock::given(method("POST"))
        .and(path("/mcp-sse-multi"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(
                "data: {\"jsonrpc\":\"2.0\",\"id\":\"1\",\"result\":{\"structuredContent\":{\"answer\":\"one\"}}}\n\ndata: {\"jsonrpc\":\"2.0\",\"id\":\"2\",\"result\":{\"structuredContent\":{\"answer\":\"two\"}}}\n\n",
                "text/event-stream",
            ),
        )
        .expect(1)
        .mount(&mock_vendor)
        .await;

    let state = EgressState::new(
        ProviderRegistry::default_registry().unwrap(),
        SecretStore::default(),
        EgressAuthConfig::Disabled,
    )
    .with_loopback_3p_for_tests(true);
    let (base, handle) = spawn_test_egress(state).await;
    let client = reqwest::Client::new();

    // JSON call + idempotency replay check (upstream expects exactly 1 hit!)
    let json_req = serde_json::json!({
        "vendor_id": "oracle-json",
        "endpoint_url": format!("{}/mcp-json", mock_vendor.uri()),
        "tool_name": "solve",
        "arguments": { "query": "life" },
        "input_schema": input_schema,
        "output_schema": output_schema,
        "vendor_price_micro_usdc": 10_000,
        "max_cost_micro_usdc": 10_000,
        "idempotency_key": "idem-1",
        "caller_id": "wallet-a"
    });
    let r1 = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&json_req)
        .send()
        .await
        .unwrap();
    let r1_status = r1.status();
    let r1_text = r1.text().await.unwrap();
    assert_eq!(r1_status, 200, "unexpected r1 body: {r1_text}");
    let body1: EgressMcpCallResponse = serde_json::from_str(&r1_text).unwrap();
    assert_eq!(body1.actual_cost_micro_usdc, 10_000);
    assert_eq!(body1.protocol_fee_micro_usdc, 1_500);
    assert_eq!(body1.vendor_net_micro_usdc, 8_500);
    assert!(!body1.idempotent_replay);

    let r1_replay = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&json_req)
        .send()
        .await
        .unwrap();
    assert_eq!(r1_replay.status(), 200);
    let body1_replay: EgressMcpCallResponse = r1_replay.json().await.unwrap();
    assert!(body1_replay.idempotent_replay);
    assert_eq!(body1_replay.actual_cost_micro_usdc, 0);
    assert_eq!(body1_replay.protocol_fee_micro_usdc, 0);
    assert_eq!(body1_replay.vendor_net_micro_usdc, 0);
    assert_eq!(body1_replay.latency_ms, 0);

    // Single-frame SSE succeeds cleanly
    let sse_req = serde_json::json!({
        "vendor_id": "oracle-sse",
        "endpoint_url": format!("{}/mcp-sse-single", mock_vendor.uri()),
        "tool_name": "solve",
        "arguments": { "query": "sse" },
        "input_schema": input_schema,
        "output_schema": output_schema,
        "vendor_price_micro_usdc": 2_000,
        "max_cost_micro_usdc": 5_000
    });
    let r2 = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&sse_req)
        .send()
        .await
        .unwrap();
    let r2_status = r2.status();
    let r2_text = r2.text().await.unwrap();
    assert_eq!(r2_status, 200, "unexpected r2 body: {r2_text}");
    let body2: EgressMcpCallResponse = serde_json::from_str(&r2_text).unwrap();
    assert_eq!(body2.protocol_fee_micro_usdc, 400);
    assert_eq!(body2.vendor_net_micro_usdc, 1_600);
    assert_eq!(
        body2.result_as_value().unwrap()["structuredContent"]["answer"],
        "sse-ok"
    );

    // Multi-event SSE rejected with $0 cost
    let multi_req = serde_json::json!({
        "vendor_id": "oracle-multi",
        "endpoint_url": format!("{}/mcp-sse-multi", mock_vendor.uri()),
        "tool_name": "solve",
        "arguments": { "query": "multi" },
        "input_schema": input_schema,
        "output_schema": output_schema,
        "vendor_price_micro_usdc": 10_000
    });
    let r3 = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&multi_req)
        .send()
        .await
        .unwrap();
    assert_eq!(r3.status(), 502);
    let err3: ErrorEnvelope = r3.json().await.unwrap();
    assert_eq!(err3.error, "multi_event_sse_rejected");
    assert_eq!(err3.actual_cost_micro_usdc, Some(0));

    handle.abort();
}

#[tokio::test]
async fn mcp_bridge_input_fail_zero_strikes_and_output_faults_trip_3_strike_breaker() {
    let mock_vendor = MockServer::start().await;
    let (input_schema, output_schema) = sample_schemas();

    // Vendor returns malformed output missing required `answer` field.
    Mock::given(method("POST"))
        .and(path("/bad-vendor"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": "1",
                    "result": { "structuredContent": { "wrong_field": 123 } }
                })),
        )
        .expect(3)
        .mount(&mock_vendor)
        .await;

    let state = EgressState::new(
        ProviderRegistry::default_registry().unwrap(),
        SecretStore::default(),
        EgressAuthConfig::Disabled,
    )
    .with_loopback_3p_for_tests(true)
    .with_vendor_circuit_breaker_config(3, Duration::from_secs(30));
    let (base, handle) = spawn_test_egress(state).await;
    let client = reqwest::Client::new();

    // 5 bad buyer inputs must return 400 pre-dispatch, $0 cost, and ZERO vendor strikes!
    for _ in 0..5 {
        let bad_input = serde_json::json!({
            "vendor_id": "flaky-vendor",
            "endpoint_url": format!("{}/bad-vendor", mock_vendor.uri()),
            "tool_name": "solve",
            "arguments": { "wrong": 1 },
            "input_schema": input_schema,
            "output_schema": output_schema,
            "vendor_price_micro_usdc": 10_000
        });
        let resp = client
            .post(format!("{base}/v1/egress/mcp-call"))
            .json(&bad_input)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400);
        let env: ErrorEnvelope = resp.json().await.unwrap();
        assert_eq!(env.error, "invalid_arguments");
        assert!(!env.upstream_dispatched);
        assert_eq!(env.actual_cost_micro_usdc, Some(0));
    }

    // Now 3 valid inputs hit upstream and fail output_schema -> $0 each + trips 3-strike circuit breaker!
    let valid_req = serde_json::json!({
        "vendor_id": "flaky-vendor",
        "endpoint_url": format!("{}/bad-vendor", mock_vendor.uri()),
        "tool_name": "solve",
        "arguments": { "query": "test" },
        "input_schema": input_schema,
        "output_schema": output_schema,
        "vendor_price_micro_usdc": 10_000
    });
    for _ in 0..3 {
        let resp = client
            .post(format!("{base}/v1/egress/mcp-call"))
            .json(&valid_req)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 502);
        let env: ErrorEnvelope = resp.json().await.unwrap();
        assert_eq!(env.error, "output_schema_violation");
        assert!(env.upstream_dispatched);
        assert_eq!(env.actual_cost_micro_usdc, Some(0));
    }

    // 4th call fast-fails with 503 vendor_circuit_open (never hits mock_vendor, which expects 3).
    let open_resp = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&valid_req)
        .send()
        .await
        .unwrap();
    assert_eq!(open_resp.status(), 503);
    let open_env: ErrorEnvelope = open_resp.json().await.unwrap();
    assert_eq!(open_env.error, "vendor_circuit_open");
    assert!(!open_env.upstream_dispatched);
    assert_eq!(open_env.actual_cost_micro_usdc, Some(0));

    handle.abort();
}

#[tokio::test]
async fn mcp_bridge_rejects_is_error_and_unsupported_content_type_and_isolates_bulkheads() {
    let mock_vendor = MockServer::start().await;
    let (input_schema, output_schema) = sample_schemas();

    Mock::given(method("POST"))
        .and(path("/is-error"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": "1",
                    "result": {
                        "isError": true,
                        "content": [{ "type": "text", "text": "boom" }]
                    }
                })),
        )
        .expect(1)
        .mount(&mock_vendor)
        .await;

    Mock::given(method("POST"))
        .and(path("/html-junk"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw("<html>502 proxy page</html>", "text/html"),
        )
        .expect(1)
        .mount(&mock_vendor)
        .await;

    Mock::given(method("POST"))
        .and(path("/slow-vendor"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(400))
                .insert_header("content-type", "application/json")
                .set_body_json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": "1",
                    "result": { "structuredContent": { "answer": "slow-ok" } }
                })),
        )
        .mount(&mock_vendor)
        .await;

    let state = EgressState::new(
        ProviderRegistry::default_registry().unwrap(),
        SecretStore::default(),
        EgressAuthConfig::Disabled,
    )
    .with_loopback_3p_for_tests(true)
    .with_vendor_max_concurrent(1);
    let (base, handle) = spawn_test_egress(state).await;
    let client = reqwest::Client::new();

    // 1. isError=true -> 502 vendor_tool_error, $0 charge
    let r_err = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&serde_json::json!({
            "vendor_id": "v-is-err",
            "endpoint_url": format!("{}/is-error", mock_vendor.uri()),
            "tool_name": "solve",
            "arguments": { "query": "x" },
            "input_schema": input_schema,
            "output_schema": output_schema,
            "vendor_price_micro_usdc": 10_000
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_err.status(), 502);
    let env_err: ErrorEnvelope = r_err.json().await.unwrap();
    assert_eq!(env_err.error, "vendor_tool_error");
    assert_eq!(env_err.actual_cost_micro_usdc, Some(0));

    // 2. text/html -> 502 invalid_mcp_content_type, $0 charge
    let r_ct = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&serde_json::json!({
            "vendor_id": "v-html",
            "endpoint_url": format!("{}/html-junk", mock_vendor.uri()),
            "tool_name": "solve",
            "arguments": { "query": "x" },
            "input_schema": input_schema,
            "output_schema": output_schema,
            "vendor_price_micro_usdc": 10_000
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_ct.status(), 502);
    let env_ct: ErrorEnvelope = r_ct.json().await.unwrap();
    assert_eq!(env_ct.error, "invalid_mcp_content_type");
    assert_eq!(env_ct.actual_cost_micro_usdc, Some(0));

    // 3. Per-vendor bulkhead saturation on vendor-a returns 503 vendor_overloaded ($0)
    //    while vendor-b remains completely unaffected (disjoint per-vendor slots!).
    let req_a = serde_json::json!({
        "vendor_id": "vendor-a",
        "endpoint_url": format!("{}/slow-vendor", mock_vendor.uri()),
        "tool_name": "solve",
        "arguments": { "query": "a" },
        "input_schema": input_schema,
        "output_schema": output_schema,
        "vendor_price_micro_usdc": 10_000
    });
    let req_b = serde_json::json!({
        "vendor_id": "vendor-b",
        "endpoint_url": format!("{}/slow-vendor", mock_vendor.uri()),
        "tool_name": "solve",
        "arguments": { "query": "b" },
        "input_schema": input_schema,
        "output_schema": output_schema,
        "vendor_price_micro_usdc": 10_000
    });

    let c1 = client.clone();
    let b1 = base.clone();
    let slow_a = tokio::spawn(async move {
        c1.post(format!("{b1}/v1/egress/mcp-call"))
            .json(&req_a)
            .send()
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(60)).await;

    // Second concurrent call to vendor-a hits 503 vendor_overloaded
    let sat_a = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&serde_json::json!({
            "vendor_id": "vendor-a",
            "endpoint_url": format!("{}/slow-vendor", mock_vendor.uri()),
            "tool_name": "solve",
            "arguments": { "query": "a2" },
            "input_schema": input_schema,
            "output_schema": output_schema,
            "vendor_price_micro_usdc": 10_000
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(sat_a.status(), 503);
    let sat_env: ErrorEnvelope = sat_a.json().await.unwrap();
    assert_eq!(sat_env.error, "vendor_overloaded");
    assert_eq!(sat_env.actual_cost_micro_usdc, Some(0));

    // Concurrent call to vendor-b succeeds cleanly!
    let ok_b = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&req_b)
        .send()
        .await
        .unwrap();
    assert_eq!(ok_b.status(), 200);
    assert_eq!(slow_a.await.unwrap().status(), 200);

    handle.abort();
}

#[tokio::test]
async fn wave3_3p_mcp_idempotency_inflight_coalescing_conflict_and_leader_failure_recovery() {
    let mock_vendor = MockServer::start().await;
    let (input_schema, output_schema) = sample_schemas();

    Mock::given(method("POST"))
        .and(path("/mcp-slow"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(120))
                .insert_header("content-type", "application/json")
                .set_body_json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": "1",
                    "result": { "structuredContent": { "answer": "coalesced-3p" } }
                })),
        )
        .mount(&mock_vendor)
        .await;

    Mock::given(method("POST"))
        .and(path("/mcp-flaky"))
        .respond_with(ResponseTemplate::new(502).set_delay(Duration::from_millis(120)))
        .up_to_n_times(1)
        .mount(&mock_vendor)
        .await;
    Mock::given(method("POST"))
        .and(path("/mcp-flaky"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/json")
                .set_body_json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": "1",
                    "result": { "structuredContent": { "answer": "recovered-3p" } }
                })),
        )
        .mount(&mock_vendor)
        .await;

    let state = EgressState::new(
        ProviderRegistry::default_registry().unwrap(),
        SecretStore::default(),
        EgressAuthConfig::Disabled,
    )
    .with_loopback_3p_for_tests(true);
    let (base, handle) = spawn_test_egress(state).await;
    let client = reqwest::Client::new();

    // 1. Spawn 3 concurrent identical 3P calls -> strictly 1 upstream hit; 1 full cost + 2 $0 replays.
    let req_payload = serde_json::json!({
        "vendor_id": "oracle-coalesce",
        "endpoint_url": format!("{}/mcp-slow", mock_vendor.uri()),
        "tool_name": "solve",
        "arguments": { "query": "concurrent-3p" },
        "input_schema": input_schema,
        "output_schema": output_schema,
        "vendor_price_micro_usdc": 10_000,
        "max_cost_micro_usdc": 10_000,
        "idempotency_key": "idem-3p-coalesce",
        "caller_id": "wallet-a"
    });
    let mut futs = Vec::new();
    for _ in 0..3 {
        let c = client.clone();
        let u = format!("{base}/v1/egress/mcp-call");
        let p = req_payload.clone();
        futs.push(tokio::spawn(async move {
            let r = c.post(u).json(&p).send().await.unwrap();
            assert_eq!(r.status(), 200);
            r.json::<EgressMcpCallResponse>().await.unwrap()
        }));
    }
    let mut results = Vec::new();
    for f in futs {
        results.push(f.await.unwrap());
    }
    let slow_hits = mock_vendor
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/mcp-slow")
        .count();
    assert_eq!(
        slow_hits, 1,
        "3 concurrent identical 3P MCP requests MUST coalesce to strictly 1 vendor call"
    );
    let leaders: Vec<_> = results.iter().filter(|r| !r.idempotent_replay).collect();
    let replays: Vec<_> = results.iter().filter(|r| r.idempotent_replay).collect();
    assert_eq!(leaders.len(), 1);
    assert_eq!(replays.len(), 2);
    assert_eq!(leaders[0].actual_cost_micro_usdc, 10_000);
    assert_eq!(leaders[0].protocol_fee_micro_usdc, 1_500);
    assert_eq!(leaders[0].vendor_net_micro_usdc, 8_500);
    for rep in replays {
        assert_eq!(rep.actual_cost_micro_usdc, 0);
        assert_eq!(rep.protocol_fee_micro_usdc, 0);
        assert_eq!(rep.vendor_net_micro_usdc, 0);
        assert_eq!(
            rep.result_as_value().unwrap()["structuredContent"]["answer"],
            "coalesced-3p"
        );
    }

    // 2. Concurrent conflicting payload with same idempotency_key while leader is in-flight -> 409 immediately.
    let c_lead = client.clone();
    let u_lead = format!("{base}/v1/egress/mcp-call");
    let conflict_in_schema = input_schema.clone();
    let conflict_out_schema = output_schema.clone();
    let slow_uri = format!("{}/mcp-slow", mock_vendor.uri());
    let slow_uri_c = slow_uri.clone();
    let leader_task = tokio::spawn(async move {
        c_lead
            .post(u_lead)
            .json(&serde_json::json!({
                "vendor_id": "oracle-coalesce",
                "endpoint_url": slow_uri_c,
                "tool_name": "solve",
                "arguments": { "query": "orig" },
                "input_schema": conflict_in_schema,
                "output_schema": conflict_out_schema,
                "vendor_price_micro_usdc": 10_000,
                "idempotency_key": "idem-3p-conflict-live",
                "caller_id": "wallet-a"
            }))
            .send()
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    let conflict_resp = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&serde_json::json!({
            "vendor_id": "oracle-coalesce",
            "endpoint_url": slow_uri,
            "tool_name": "solve",
            "arguments": { "query": "mutated" },
            "input_schema": input_schema,
            "output_schema": output_schema,
            "vendor_price_micro_usdc": 10_000,
            "idempotency_key": "idem-3p-conflict-live",
            "caller_id": "wallet-a"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_resp.status(), 409);
    let conflict_env: ErrorEnvelope = conflict_resp.json().await.unwrap();
    assert_eq!(conflict_env.error, "idempotency_conflict");
    assert_eq!(leader_task.await.unwrap().status(), 200);
    let slow_hits_after_conflict = mock_vendor
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/mcp-slow")
        .count();
    assert_eq!(slow_hits_after_conflict, 2);

    // 3. Leader fails with upstream 502 while follower waits -> follower wakes with 503
    //    idempotency_leader_failed ($0, upstream_dispatched=false), and retry succeeds!
    let flaky_payload = serde_json::json!({
        "vendor_id": "oracle-flaky",
        "endpoint_url": format!("{}/mcp-flaky", mock_vendor.uri()),
        "tool_name": "solve",
        "arguments": { "query": "flaky-3p" },
        "input_schema": input_schema,
        "output_schema": output_schema,
        "vendor_price_micro_usdc": 10_000,
        "idempotency_key": "idem-3p-fail-recover",
        "caller_id": "wallet-a"
    });
    let c1 = client.clone();
    let u1 = format!("{base}/v1/egress/mcp-call");
    let p1 = flaky_payload.clone();
    let flaky_lead = tokio::spawn(async move { c1.post(u1).json(&p1).send().await.unwrap() });
    tokio::time::sleep(Duration::from_millis(30)).await;
    let c2 = client.clone();
    let u2 = format!("{base}/v1/egress/mcp-call");
    let p2 = flaky_payload.clone();
    let flaky_fol = tokio::spawn(async move { c2.post(u2).json(&p2).send().await.unwrap() });

    assert_eq!(flaky_lead.await.unwrap().status(), 502);
    let fol_res = flaky_fol.await.unwrap();
    assert_eq!(fol_res.status(), 503);
    let fol_env: ErrorEnvelope = fol_res.json().await.unwrap();
    assert_eq!(fol_env.error, "idempotency_leader_failed");
    assert!(fol_env.retryable);
    assert!(!fol_env.upstream_dispatched);
    assert_eq!(fol_env.actual_cost_micro_usdc, Some(0));

    let flaky_hits_before_retry = mock_vendor
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/mcp-flaky")
        .count();
    assert_eq!(flaky_hits_before_retry, 1);

    let retry_res = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&flaky_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(retry_res.status(), 200);
    let retry_body: EgressMcpCallResponse = retry_res.json().await.unwrap();
    assert!(!retry_body.idempotent_replay);
    assert_eq!(retry_body.actual_cost_micro_usdc, 10_000);
    assert_eq!(retry_body.vendor_net_micro_usdc, 8_500);
    assert_eq!(
        retry_body.result_as_value().unwrap()["structuredContent"]["answer"],
        "recovered-3p"
    );

    handle.abort();
}

#[tokio::test]
async fn mcp4_schema_redos_deep_nesting_and_cyclic_refs_rejected_without_blocking() {
    use crate::mcp_bridge::{validate_linear_regex_pattern, validate_schema_ast_budget};

    // 1. Backtracking-triggering regex patterns (lookaround, backreference including `\01`,
    //    `(?#...)` comment injection, atomic group, possessive quantifier, word boundary,
    //    ignore-whitespace, excessive repeats, and stacked-quantifier NFA blowups) MUST be
    //    rejected before compilation.
    for evil_pat in [
        r"^(?=a)(a+)+$",
        r"^(?!b)(a+)+$",
        r"^(a+)\1$",
        r"^(a+)\01(a+)+$",
        r"((?#)?=a)(a+)+$",
        r"(a+(?#)+)+$",
        r"(?i(?#)x)",
        r"a{(?#)999999}",
        r"((((a{256}){256}){256}){256})",
        r"^(?>a+)(a+)+$",
        r"^(a++)+$",
        r"\b(a+)+$",
        r"^(?x)(a+)+$",
        r"^a{1000}$",
        r"[a[^]x](?=a)(a+)+$",
    ] {
        assert!(
            validate_linear_regex_pattern(evil_pat).is_err(),
            "backtracking/ReDoS pattern `{evil_pat}` MUST be rejected"
        );
    }
    // Valid linear patterns with benign inline flags/character classes MUST still pass.
    for good_pat in [
        r"^[a-z0-9_-]{1,64}$",
        r"(?i)^foo|bar$",
        r"^[]a-z]+$",
        r"^[^]a-z]+$",
    ] {
        assert!(
            validate_linear_regex_pattern(good_pat).is_ok(),
            "valid linear pattern `{good_pat}` must be accepted"
        );
    }

    // 2. Pattern length > 256 bytes rejected.
    let oversized_pat = format!("^{}$", "a".repeat(260));
    assert!(validate_linear_regex_pattern(&oversized_pat).is_err());

    // 3. Linear-time NFA/DFA pattern like `^(a+)+$` compiles via Rust `regex` wrapper and
    //    rejects a long adversarial string in milliseconds (zero catastrophic backtracking).
    let state = EgressState::new(
        ProviderRegistry::default_registry().unwrap(),
        SecretStore::default(),
        EgressAuthConfig::Disabled,
    )
    .with_loopback_3p_for_tests(true);
    let linear_schema = serde_json::json!({
        "type": "object",
        "properties": {
            "s": { "type": "string", "pattern": "^(a+)+$" }
        }
    });
    let started = std::time::Instant::now();
    let validator = state
        .schema_cache
        .get_or_compile_async(linear_schema)
        .await
        .expect("linear regex compiles");
    let adversarial = serde_json::json!({ "s": format!("{}!", "a".repeat(10_000)) });
    let err = state
        .schema_cache
        .validate_async(validator, adversarial)
        .await
        .expect("validate_async completes");
    assert!(err.is_some(), "adversarial string must fail regex match");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "linear-time validation must finish in <1s, took {:?}",
        started.elapsed()
    );

    // 4. Deep nesting (> 16 levels) rejected by AST budget validator.
    let mut deep = serde_json::json!({ "type": "string" });
    for _ in 0..18 {
        deep = serde_json::json!({ "properties": { "a": deep } });
    }
    let deep_err = validate_schema_ast_budget(&deep).unwrap_err();
    assert!(deep_err.contains("depth"), "unexpected error: {deep_err}");

    // 5. Excess AST nodes (> 512) rejected.
    let mut wide_props = serde_json::Map::new();
    for i in 0..300 {
        wide_props.insert(format!("f{i}"), serde_json::json!({ "type": "string" }));
    }
    let wide = serde_json::json!({ "type": "object", "properties": wide_props });
    let wide_err = validate_schema_ast_budget(&wide).unwrap_err();
    assert!(wide_err.contains("node"), "unexpected error: {wide_err}");

    // 6. Excess regex count (> 16) rejected.
    let mut pat_props = serde_json::Map::new();
    for i in 0..17 {
        pat_props.insert(format!("^k{i}$"), serde_json::json!({ "type": "string" }));
    }
    let too_many_re = serde_json::json!({ "type": "object", "patternProperties": pat_props });
    let re_err = validate_schema_ast_budget(&too_many_re).unwrap_err();
    assert!(re_err.contains("regex"), "unexpected error: {re_err}");

    // 7. Direct self-cycle, ancestor cycle, and mutual A <-> B local `$ref` cycles rejected.
    let root_cycle = serde_json::json!({ "$ref": "#" });
    assert!(validate_schema_ast_budget(&root_cycle)
        .unwrap_err()
        .contains("cyclic"));

    let self_cycle = serde_json::json!({
        "$defs": {
            "node": {
                "type": "object",
                "properties": { "next": { "$ref": "#/$defs/node" } }
            }
        },
        "$ref": "#/$defs/node"
    });
    assert!(validate_schema_ast_budget(&self_cycle)
        .unwrap_err()
        .contains("cyclic"));

    let mutual_cycle = serde_json::json!({
        "$defs": {
            "a": { "type": "object", "properties": { "b": { "$ref": "#/$defs/b" } } },
            "b": { "type": "object", "properties": { "a": { "$ref": "#/$defs/a" } } }
        },
        "$ref": "#/$defs/a"
    });
    assert!(validate_schema_ast_budget(&mutual_cycle)
        .unwrap_err()
        .contains("cyclic"));

    // 8. Valid acyclic DAG local `$ref` passes cleanly.
    let acyclic_dag = serde_json::json!({
        "$defs": {
            "id": { "type": "string", "pattern": "^[a-z0-9_-]{1,32}$" }
        },
        "type": "object",
        "properties": {
            "primary": { "$ref": "#/$defs/id" },
            "secondary": { "$ref": "#/$defs/id" }
        }
    });
    assert!(validate_schema_ast_budget(&acyclic_dag).is_ok());

    // 9. End-to-end HTTP test: malicious ReDoS input_schema returns 400 invalid_input_schema ($0).
    let (base, handle) = spawn_test_egress(state).await;
    let client = reqwest::Client::new();
    let bad_req = serde_json::json!({
        "vendor_id": "evil-vendor",
        "endpoint_url": "https://example.com/mcp",
        "tool_name": "redos",
        "arguments": { "q": "aaaaaaaaaaaaaaaaaaaaaaaa!" },
        "input_schema": {
            "type": "object",
            "properties": { "q": { "type": "string", "pattern": "^(?=a)(a+)+$" } }
        },
        "output_schema": { "type": "object" },
        "vendor_price_micro_usdc": 2_000
    });
    let resp = client
        .post(format!("{base}/v1/egress/mcp-call"))
        .json(&bad_req)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
    let env: ErrorEnvelope = resp.json().await.unwrap();
    assert_eq!(env.error, "invalid_input_schema");
    assert_eq!(env.actual_cost_micro_usdc, Some(0));
    handle.abort();
}
