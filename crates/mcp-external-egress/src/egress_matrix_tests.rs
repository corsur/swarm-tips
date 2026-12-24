//! Loopback end-to-end HTTP proxy combinatorial boundary tests for `mcp-external-egress`.
//!
//! Uses `ProviderRegistry::from_specs_allow_loopback_for_tests` to verify exact byte-level
//! request/response caps (`65536` vs `65537`), `max_cost_micro_usdc` (`unit - 1` vs `unit` vs `None`),
//! zero upstream hits on every pre-flight rejection, and server-side Bearer/Header secret
//! overwriting through the full Axum `POST /v1/egress/call` route.

use std::collections::BTreeMap;

use tokio::net::TcpListener;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::{
    build_router, AuthInjection, EgressAuthConfig, EgressCallResponse, EgressState, ErrorEnvelope,
    ExternalToolSpec, ProviderRegistry, SecretStore, DEFAULT_PROVIDER_MAX_CONCURRENT,
    MAX_EGRESS_REQ_BYTES,
};

async fn spawn_proxy(state: EgressState) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind proxy test listener");
    let addr = listener.local_addr().expect("proxy local addr");
    let app = build_router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

#[tokio::test]
async fn proxy_exact_64kib_body_boundary_cost_boundary_and_secret_overwrite_matrix() {
    let upstream = MockServer::start().await;
    let upstream_port = upstream.address().port();

    Mock::given(method("POST"))
        .and(path("/v1/blob"))
        .and(header("x-provider-key", "server-only-secret-999"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'Z'; 2048]))
        .mount(&upstream)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/bearer-check"))
        .and(header("authorization", "Bearer server-bearer-secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": true })))
        .mount(&upstream)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/resp-2049"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'Y'; 2049]))
        .mount(&upstream)
        .await;

    let spec_header_auth = ExternalToolSpec {
        provider_id: "header_provider".to_string(),
        allowed_hosts: vec!["127.0.0.1".to_string()],
        base_url: upstream.uri(),
        allowed_path_prefixes: vec!["/v1/".to_string()],
        allowed_methods: vec!["GET".to_string(), "POST".to_string()],
        max_req_bytes: MAX_EGRESS_REQ_BYTES + 10_000, // Must clamp to exact 65536!
        max_resp_bytes: 2048,
        unit_cost_micro_usdc: 5_000,
        timeout_ms: 5_000,
        auth_env_var: Some("HEADER_PROVIDER_KEY".to_string()),
        auth_required: false,
        auth_injection: Some(AuthInjection::Header {
            name: "X-Provider-Key".to_string(),
        }),
        max_redirects: 2,
        max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
    };

    let spec_bearer_auth = ExternalToolSpec {
        provider_id: "bearer_provider".to_string(),
        allowed_hosts: vec!["127.0.0.1".to_string()],
        base_url: upstream.uri(),
        allowed_path_prefixes: vec!["/v1/".to_string()],
        allowed_methods: vec!["GET".to_string()],
        max_req_bytes: 0,
        max_resp_bytes: 2048,
        unit_cost_micro_usdc: 7_500,
        timeout_ms: 5_000,
        auth_env_var: Some("BEARER_PROVIDER_KEY".to_string()),
        auth_required: false,
        auth_injection: Some(AuthInjection::Bearer),
        max_redirects: 2,
        max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
    };

    let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
        vec![spec_header_auth, spec_bearer_auth],
        upstream_port,
    )
    .expect("loopback registry");

    let mut secrets = BTreeMap::new();
    secrets.insert(
        "HEADER_PROVIDER_KEY".to_string(),
        "server-only-secret-999".to_string(),
    );
    secrets.insert(
        "BEARER_PROVIDER_KEY".to_string(),
        "server-bearer-secret".to_string(),
    );

    let state = EgressState::new(
        registry,
        SecretStore::from_map(secrets),
        EgressAuthConfig::BearerOrHeaderToken("proxy-tok".to_string()),
    );
    let (proxy_url, handle) = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // 1. Pre-flight rejection sweep: 65537-byte text/plain body + unit_cost-1 + auth-header collision -> ZERO upstream requests!
    let over_64k = "a".repeat(MAX_EGRESS_REQ_BYTES + 1);
    let r_over = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .header("X-Egress-Token", "proxy-tok")
        .json(&serde_json::json!({
            "provider_id": "header_provider",
            "method": "POST",
            "path": "/v1/blob",
            "headers": { "Content-Type": "text/plain" },
            "body": over_64k
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_over.status(), 413);
    let over_env = r_over.json::<ErrorEnvelope>().await.unwrap();
    assert_eq!(over_env.error, "request_too_large");
    assert!(!over_env.upstream_dispatched);
    assert_eq!(over_env.actual_cost_micro_usdc, None);

    let r_under_cost = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .header("X-Egress-Token", "proxy-tok")
        .json(&serde_json::json!({
            "provider_id": "header_provider",
            "method": "POST",
            "path": "/v1/blob",
            "max_cost_micro_usdc": 4999
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_under_cost.status(), 402);
    let cost_env = r_under_cost.json::<ErrorEnvelope>().await.unwrap();
    assert_eq!(cost_env.error, "cost_limit_exceeded");
    assert!(!cost_env.upstream_dispatched);

    // Caller attempting to pass the provider's auth_injection header (`X-Provider-Key`) is rejected pre-flight.
    let r_auth_collide = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .header("X-Egress-Token", "proxy-tok")
        .json(&serde_json::json!({
            "provider_id": "header_provider",
            "method": "POST",
            "path": "/v1/blob",
            "headers": {
                "Content-Type": "text/plain",
                "X-Provider-Key": "caller-spoofed-key"
            },
            "body": "ok"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_auth_collide.status(), 400);
    let collide_env = r_auth_collide.json::<ErrorEnvelope>().await.unwrap();
    assert_eq!(collide_env.error, "forbidden_header");
    assert!(!collide_env.upstream_dispatched);

    assert!(
        upstream.received_requests().await.unwrap().is_empty(),
        "pre-flight 413, 402, and 400 rejections must trigger zero upstream calls"
    );

    // 2. Exact 65536-byte text/plain body with exact unit_cost (5000) succeeds AND injects
    //    only the server-side `X-Provider-Key` secret, receiving exact 2048 bytes!
    let exact_64k = "a".repeat(MAX_EGRESS_REQ_BYTES);
    let r_exact = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .header("X-Egress-Token", "proxy-tok")
        .json(&serde_json::json!({
            "provider_id": "header_provider",
            "method": "POST",
            "path": "/v1/blob",
            "headers": {
                "Content-Type": "text/plain"
            },
            "body": exact_64k,
            "max_cost_micro_usdc": 5000
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_exact.status(), 200);
    let exact_resp: EgressCallResponse = r_exact.json().await.unwrap();
    assert_eq!(exact_resp.status, 200);
    assert_eq!(exact_resp.bytes_read, 2048);
    assert_eq!(exact_resp.actual_cost_micro_usdc, 5_000);

    // 3. Response of 2049 bytes (> max_resp_bytes 2048) fails with 502 response_too_large
    //    and reports upstream_dispatched=true + actual_cost_micro_usdc=Some(5000).
    let r_resp_over = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .header("X-Egress-Token", "proxy-tok")
        .json(&serde_json::json!({
            "provider_id": "header_provider",
            "method": "GET",
            "path": "/v1/resp-2049"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_resp_over.status(), 502);
    let resp_over_env = r_resp_over.json::<ErrorEnvelope>().await.unwrap();
    assert_eq!(resp_over_env.error, "response_too_large");
    assert!(resp_over_env.upstream_dispatched);
    assert_eq!(resp_over_env.actual_cost_micro_usdc, Some(5_000));

    // 4. Bearer provider with `max_cost_micro_usdc: None` succeeds with server Bearer secret
    //    and NEVER leaks proxy `Authorization: Bearer proxy-tok`!
    let r_bearer = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .header("Authorization", "Bearer proxy-tok")
        .json(&serde_json::json!({
            "provider_id": "bearer_provider",
            "method": "GET",
            "path": "/v1/bearer-check"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_bearer.status(), 200);
    let bearer_resp: EgressCallResponse = r_bearer.json().await.unwrap();
    assert_eq!(bearer_resp.actual_cost_micro_usdc, 7_500);
    assert_eq!(
        bearer_resp.body_as_value().unwrap(),
        serde_json::json!({ "ok": true })
    );

    // Inspect all received upstream requests: zero proxy token leakage, exact server secret on POST.
    let received = upstream.received_requests().await.unwrap();
    assert_eq!(received.len(), 3);
    for req in &received {
        assert!(!req.headers.contains_key("x-egress-token"));
        if let Some(auth_val) = req.headers.get("authorization") {
            assert_ne!(auth_val.to_str().unwrap(), "Bearer proxy-tok");
        }
    }

    handle.abort();
}

#[tokio::test]
async fn track1d_bug1_zero_billing_on_upstream_401_403_429_5xx_and_per_provider_circuit_breaker() {
    use std::time::Duration;

    let upstream = MockServer::start().await;
    let upstream_port = upstream.address().port();

    Mock::given(method("GET"))
        .and(path("/v1/status-401"))
        .respond_with(ResponseTemplate::new(401).set_body_string("bad api key"))
        .mount(&upstream)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/status-403"))
        .respond_with(ResponseTemplate::new(403).set_body_string("forbidden"))
        .mount(&upstream)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/status-429"))
        .respond_with(ResponseTemplate::new(429).set_body_string("rate limited"))
        .mount(&upstream)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/status-500"))
        .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
        .mount(&upstream)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/status-503"))
        .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
        .mount(&upstream)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/ok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "ok": true })))
        .mount(&upstream)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/slow-timeout"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(600))
                .set_body_json(serde_json::json!({ "slow": true })),
        )
        .mount(&upstream)
        .await;

    let mk_spec = |id: &str| ExternalToolSpec {
        provider_id: id.to_string(),
        allowed_hosts: vec!["127.0.0.1".to_string()],
        base_url: upstream.uri(),
        allowed_path_prefixes: vec!["/v1/".to_string()],
        allowed_methods: vec!["GET".to_string(), "POST".to_string()],
        max_req_bytes: 4096,
        max_resp_bytes: 4096,
        unit_cost_micro_usdc: 12_000,
        timeout_ms: 15_000,
        auth_env_var: None,
        auth_required: false,
        auth_injection: None,
        max_redirects: 0,
        max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
    };

    let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
        vec![mk_spec("flaky_provider"), mk_spec("healthy_provider")],
        upstream_port,
    )
    .expect("registry");
    // Use 5 consecutive failures threshold with short 120ms open window to test half-open recovery cleanly.
    let state = EgressState::new(
        registry,
        SecretStore::from_map(BTreeMap::new()),
        EgressAuthConfig::Disabled,
    )
    .with_circuit_breaker_config(5, Duration::from_millis(120));
    let (proxy_url, handle) = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // 1. Upstream 401/403/429/500/503 map to 502 (or 429 for 429) with upstream_dispatched=true,
    //    actual_cost_micro_usdc=Some(0). After 4 consecutive failures, 1 success resets counter!
    for (p, expected_status, expected_code, expected_retryable) in [
        ("/v1/status-401", 502u16, "upstream_auth_error", false),
        ("/v1/status-403", 502, "upstream_auth_error", false),
        ("/v1/status-429", 429, "upstream_rate_limited", true),
        ("/v1/status-500", 502, "upstream_server_error", true),
    ] {
        let resp = client
            .post(format!("{proxy_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "flaky_provider",
                "method": "GET",
                "path": p
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), expected_status, "path={p}");
        let env: ErrorEnvelope = resp.json().await.unwrap();
        assert_eq!(env.error, expected_code, "path={p}");
        assert_eq!(env.retryable, expected_retryable, "path={p}");
        assert!(env.upstream_dispatched, "path={p}");
        assert_eq!(
            env.actual_cost_micro_usdc,
            Some(0),
            "path={p} must report $0 actual_cost_micro_usdc"
        );
    }

    // 5th call succeeds -> resets consecutive failure count back to 0!
    let ok_reset = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "flaky_provider",
            "method": "GET",
            "path": "/v1/ok"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_reset.status(), 200);

    // 2. Now trigger 5 consecutive upstream failures -> opens circuit breaker for flaky_provider.
    for _ in 0..5 {
        let r = client
            .post(format!("{proxy_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "flaky_provider",
                "method": "GET",
                "path": "/v1/status-503"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 502);
        let env: ErrorEnvelope = r.json().await.unwrap();
        assert!(env.upstream_dispatched);
        assert_eq!(env.actual_cost_micro_usdc, Some(0));
    }

    let hits_before_open = upstream.received_requests().await.unwrap().len();
    // 6th call to flaky_provider MUST short-circuit with 503 provider_circuit_open,
    // upstream_dispatched=false, actual_cost_micro_usdc=Some(0), and ZERO upstream calls!
    let circuit_open = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "flaky_provider",
            "method": "GET",
            "path": "/v1/ok"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(circuit_open.status(), 503);
    let open_env: ErrorEnvelope = circuit_open.json().await.unwrap();
    assert_eq!(open_env.error, "provider_circuit_open");
    assert!(open_env.retryable);
    assert!(!open_env.upstream_dispatched);
    assert_eq!(open_env.actual_cost_micro_usdc, Some(0));
    assert_eq!(
        upstream.received_requests().await.unwrap().len(),
        hits_before_open,
        "open circuit must not dispatch upstream"
    );

    // Meanwhile healthy_provider is completely isolated and returns 200 OK!
    let healthy = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "healthy_provider",
            "method": "GET",
            "path": "/v1/ok"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(healthy.status(), 200);

    // 3. After open window elapses, half-open probe succeeds and closes circuit!
    tokio::time::sleep(Duration::from_millis(150)).await;
    let recovered = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "flaky_provider",
            "method": "GET",
            "path": "/v1/ok"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(recovered.status(), 200);

    // 4. Caller-supplied `timeout_ms` clamps downward below provider's 15s spec timeout!
    let timed_out = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "healthy_provider",
            "method": "GET",
            "path": "/v1/slow-timeout",
            "timeout_ms": 150
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(timed_out.status(), 504);
    let to_env: ErrorEnvelope = timed_out.json().await.unwrap();
    assert_eq!(to_env.error, "upstream_timeout");
    assert!(to_env.retryable, "GET timeout stays retryable");

    handle.abort();
}

#[tokio::test]
async fn track1d_bug2_post_504_non_retryable_and_caller_scoped_idempotency_lru_ttl_cache() {
    use std::time::Duration;

    let upstream = MockServer::start().await;
    let upstream_port = upstream.address().port();

    Mock::given(method("POST"))
        .and(path("/v1/search"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "results": ["r1"] })),
        )
        .mount(&upstream)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/slow-post"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(500))
                .set_body_json(serde_json::json!({ "late": true })),
        )
        .mount(&upstream)
        .await;

    let mk_spec = |id: &str| ExternalToolSpec {
        provider_id: id.to_string(),
        allowed_hosts: vec!["127.0.0.1".to_string()],
        base_url: upstream.uri(),
        allowed_path_prefixes: vec!["/v1/".to_string()],
        allowed_methods: vec!["GET".to_string(), "POST".to_string()],
        max_req_bytes: 4096,
        max_resp_bytes: 4096,
        unit_cost_micro_usdc: 12_000,
        timeout_ms: 5_000,
        auth_env_var: None,
        auth_required: false,
        auth_injection: None,
        max_redirects: 0,
        max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
    };

    let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
        vec![mk_spec("post_provider_a"), mk_spec("post_provider_b")],
        upstream_port,
    )
    .expect("registry");
    // Cap LRU to 2 entries & 250ms TTL so we test bounded LRU eviction + TTL expiration cleanly.
    let state = EgressState::new(
        registry,
        SecretStore::from_map(BTreeMap::new()),
        EgressAuthConfig::Disabled,
    )
    .with_idempotency_cache_config(2, Duration::from_millis(250));
    let (proxy_url, handle) = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // 1. Dispatched POST 504 timeout WITHOUT idempotency_key -> retryable == false!
    let post_to_no_key = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "post_provider_a",
            "method": "POST",
            "path": "/v1/slow-post",
            "body": { "q": "a" },
            "timeout_ms": 150
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(post_to_no_key.status(), 504);
    let env_no_key: ErrorEnvelope = post_to_no_key.json().await.unwrap();
    assert_eq!(env_no_key.error, "upstream_timeout");
    assert!(env_no_key.upstream_dispatched);
    assert!(
        !env_no_key.retryable,
        "dispatched POST 504 without idempotency_key MUST set retryable=false"
    );

    // 2. Dispatched POST 504 timeout WITH idempotency_key -> retryable == true!
    let post_to_with_key = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "post_provider_a",
            "method": "POST",
            "path": "/v1/slow-post",
            "body": { "q": "b" },
            "timeout_ms": 150,
            "idempotency_key": "idem-timeout-1",
            "caller_id": "wallet_alice"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(post_to_with_key.status(), 504);
    let env_with_key: ErrorEnvelope = post_to_with_key.json().await.unwrap();
    assert!(
        env_with_key.retryable,
        "dispatched POST 504 WITH idempotency_key MUST set retryable=true"
    );

    // 3. Successful POST with idempotency_key caches response; same caller+provider+key replays
    //    WITHOUT re-dispatching upstream and bills 0 micro-USDC on replay!
    let before_cache_hits = upstream.received_requests().await.unwrap().len();
    let first = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "post_provider_a",
            "method": "POST",
            "path": "/v1/search",
            "body": { "q": "lean4" },
            "idempotency_key": "k-shared",
            "caller_id": "wallet_alice"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), 200);
    let first_body: EgressCallResponse = first.json().await.unwrap();
    assert_eq!(first_body.actual_cost_micro_usdc, 12_000);
    assert!(!first_body.idempotent_replay);
    assert_eq!(
        upstream.received_requests().await.unwrap().len(),
        before_cache_hits + 1
    );

    // Replay with identical (wallet_alice, post_provider_a, k-shared) -> cache hit, 0 new upstream calls!
    let replay = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "post_provider_a",
            "method": "POST",
            "path": "/v1/search",
            "body": { "q": "lean4" },
            "idempotency_key": "k-shared",
            "caller_id": "wallet_alice"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 200);
    let replay_body: EgressCallResponse = replay.json().await.unwrap();
    assert_eq!(replay_body.actual_cost_micro_usdc, 0);
    assert!(replay_body.idempotent_replay);
    assert_eq!(
        replay_body.body_as_value().unwrap(),
        first_body.body_as_value().unwrap()
    );
    assert_eq!(
        upstream.received_requests().await.unwrap().len(),
        before_cache_hits + 1,
        "idempotent replay must NOT re-dispatch upstream"
    );

    // Same (wallet_alice, post_provider_a, k-shared) with DIFFERENT body -> 409 idempotency_conflict!
    let conflict = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "post_provider_a",
            "method": "POST",
            "path": "/v1/search",
            "body": { "q": "different-query" },
            "idempotency_key": "k-shared",
            "caller_id": "wallet_alice"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), 409);
    assert_eq!(
        conflict.json::<ErrorEnvelope>().await.unwrap().error,
        "idempotency_conflict"
    );

    // Different caller (wallet_bob) with SAME (post_provider_a, k-shared) MUST NOT collide!
    let bob_resp = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "post_provider_a",
            "method": "POST",
            "path": "/v1/search",
            "body": { "q": "lean4" },
            "idempotency_key": "k-shared",
            "caller_id": "wallet_bob"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_resp.status(), 200);
    let bob_body: EgressCallResponse = bob_resp.json().await.unwrap();
    assert_eq!(bob_body.actual_cost_micro_usdc, 12_000);
    assert!(!bob_body.idempotent_replay);
    assert_eq!(
        upstream.received_requests().await.unwrap().len(),
        before_cache_hits + 2,
        "different caller_id must never hit another caller's idempotency entry"
    );

    // 4. Bounded LRU eviction (max_entries = 2): inserting a 3rd entry (post_provider_b)
    //    evicts the least-recently-used entry (wallet_alice)!
    let prov_b = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "post_provider_b",
            "method": "POST",
            "path": "/v1/search",
            "body": { "q": "lean4" },
            "idempotency_key": "k-shared",
            "caller_id": "wallet_alice"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(prov_b.status(), 200);
    assert!(
        !prov_b
            .json::<EgressCallResponse>()
            .await
            .unwrap()
            .idempotent_replay
    );

    // wallet_alice on post_provider_a was evicted (LRU) -> dispatches fresh!
    let after_evict = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "post_provider_a",
            "method": "POST",
            "path": "/v1/search",
            "body": { "q": "lean4" },
            "idempotency_key": "k-shared",
            "caller_id": "wallet_alice"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(after_evict.status(), 200);
    assert!(
        !after_evict
            .json::<EgressCallResponse>()
            .await
            .unwrap()
            .idempotent_replay
    );

    // 5. After TTL (250ms) elapses, entry expires and re-dispatches cleanly.
    tokio::time::sleep(Duration::from_millis(280)).await;
    let after_ttl = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "post_provider_a",
            "method": "POST",
            "path": "/v1/search",
            "body": { "q": "lean4" },
            "idempotency_key": "k-shared",
            "caller_id": "wallet_alice"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(after_ttl.status(), 200);
    assert!(
        !after_ttl
            .json::<EgressCallResponse>()
            .await
            .unwrap()
            .idempotent_replay
    );

    handle.abort();
}

#[tokio::test]
async fn track1d_bug3_per_provider_bulkhead_prevents_slow_provider_from_starving_fast_provider() {
    use std::time::Duration;

    let upstream = MockServer::start().await;
    let upstream_port = upstream.address().port();

    Mock::given(method("GET"))
        .and(path("/v1/slow"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(400))
                .set_body_json(serde_json::json!({ "provider": "slow" })),
        )
        .mount(&upstream)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/fast"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "provider": "fast" })),
        )
        .mount(&upstream)
        .await;

    let slow_spec = ExternalToolSpec {
        provider_id: "slow_provider".to_string(),
        allowed_hosts: vec!["127.0.0.1".to_string()],
        base_url: upstream.uri(),
        allowed_path_prefixes: vec!["/v1/".to_string()],
        allowed_methods: vec!["GET".to_string()],
        max_req_bytes: 0,
        max_resp_bytes: 4096,
        unit_cost_micro_usdc: 1_000,
        timeout_ms: 5_000,
        auth_env_var: None,
        auth_required: false,
        auth_injection: None,
        max_redirects: 0,
        max_concurrent: 1,
    };
    let fast_spec = ExternalToolSpec {
        provider_id: "fast_provider".to_string(),
        max_concurrent: 4,
        ..slow_spec.clone()
    };

    let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
        vec![slow_spec, fast_spec],
        upstream_port,
    )
    .expect("registry");
    let state = EgressState::new(
        registry,
        SecretStore::from_map(BTreeMap::new()),
        EgressAuthConfig::Disabled,
    );
    let (proxy_url, handle) = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // Start 1 slow request saturating slow_provider (max_concurrent=1), then concurrently fire:
    // - a 2nd slow_provider request -> MUST fail fast with 503 overloaded
    // - a fast_provider request -> MUST succeed with 200 OK without being starved!
    let slow_1 = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "slow_provider",
            "method": "GET",
            "path": "/v1/slow"
        }))
        .send();

    let client_a = client.clone();
    let url_a = proxy_url.clone();
    let slow_2 = async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        client_a
            .post(format!("{url_a}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "slow_provider",
                "method": "GET",
                "path": "/v1/slow"
            }))
            .send()
            .await
            .unwrap()
    };

    let client_b = client.clone();
    let url_b = proxy_url.clone();
    let fast_call = async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        client_b
            .post(format!("{url_b}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "fast_provider",
                "method": "GET",
                "path": "/v1/fast"
            }))
            .send()
            .await
            .unwrap()
    };

    let (r_slow_1, r_slow_2, r_fast) = tokio::join!(slow_1, slow_2, fast_call);
    assert_eq!(r_slow_1.unwrap().status(), 200);
    assert_eq!(r_slow_2.status(), 503);
    let slow_2_env: ErrorEnvelope = r_slow_2.json().await.unwrap();
    assert_eq!(slow_2_env.error, "overloaded");
    assert!(!slow_2_env.upstream_dispatched);
    assert_eq!(
        r_fast.status(),
        200,
        "saturating slow_provider bulkhead MUST NEVER starve fast_provider"
    );

    handle.abort();
}

#[tokio::test]
async fn wave3_1p_idempotency_inflight_coalescing_conflict_and_leader_failure_recovery() {
    use std::time::Duration;

    let upstream = MockServer::start().await;
    let upstream_port = upstream.address().port();

    Mock::given(method("POST"))
        .and(path("/v1/slow-search"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(120))
                .set_body_json(serde_json::json!({ "answer": "coalesced-1p" })),
        )
        .mount(&upstream)
        .await;

    // First call to /v1/flaky-search returns 502 after 120ms; second call succeeds 200.
    Mock::given(method("POST"))
        .and(path("/v1/flaky-search"))
        .respond_with(ResponseTemplate::new(502).set_delay(Duration::from_millis(120)))
        .up_to_n_times(1)
        .mount(&upstream)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/flaky-search"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "answer": "recovered-1p" })),
        )
        .mount(&upstream)
        .await;

    let spec = ExternalToolSpec {
        provider_id: "coalesce_provider".to_string(),
        allowed_hosts: vec!["127.0.0.1".to_string()],
        base_url: upstream.uri(),
        allowed_path_prefixes: vec!["/v1/".to_string()],
        allowed_methods: vec!["POST".to_string()],
        max_req_bytes: 4096,
        max_resp_bytes: 4096,
        unit_cost_micro_usdc: 12_000,
        timeout_ms: 5_000,
        auth_env_var: None,
        auth_required: false,
        auth_injection: None,
        max_redirects: 0,
        max_concurrent: 4,
    };

    let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(vec![spec], upstream_port)
        .expect("registry");
    let state = EgressState::new(
        registry,
        SecretStore::from_map(BTreeMap::new()),
        EgressAuthConfig::Disabled,
    );
    let (proxy_url, handle) = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // 1. Spawn 3 concurrent identical requests -> strictly 1 upstream hit; 1 billed leader + 2 $0 replays.
    let payload = serde_json::json!({
        "provider_id": "coalesce_provider",
        "method": "POST",
        "path": "/v1/slow-search",
        "body": { "q": "concurrent-1p" },
        "idempotency_key": "k-1p-coalesce",
        "caller_id": "wallet_alice"
    });
    let mut futs = Vec::new();
    for _ in 0..3 {
        let c = client.clone();
        let u = format!("{proxy_url}/v1/egress/call");
        let p = payload.clone();
        futs.push(tokio::spawn(async move {
            let r = c.post(u).json(&p).send().await.unwrap();
            assert_eq!(r.status(), 200);
            r.json::<EgressCallResponse>().await.unwrap()
        }));
    }
    let mut responses = Vec::new();
    for f in futs {
        responses.push(f.await.unwrap());
    }
    let slow_hits = upstream
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/v1/slow-search")
        .count();
    assert_eq!(
        slow_hits, 1,
        "3 concurrent identical 1P requests MUST coalesce to strictly 1 upstream call"
    );
    let leaders: Vec<_> = responses.iter().filter(|r| !r.idempotent_replay).collect();
    let replays: Vec<_> = responses.iter().filter(|r| r.idempotent_replay).collect();
    assert_eq!(leaders.len(), 1);
    assert_eq!(replays.len(), 2);
    assert_eq!(leaders[0].actual_cost_micro_usdc, 12_000);
    for rep in replays {
        assert_eq!(rep.actual_cost_micro_usdc, 0);
        assert_eq!(
            rep.body_as_value().unwrap(),
            serde_json::json!({ "answer": "coalesced-1p" })
        );
    }

    // 2. Concurrent conflicting payload with same idempotency_key while leader is in-flight -> 409 immediately.
    let leader_c = client.clone();
    let leader_url = format!("{proxy_url}/v1/egress/call");
    let leader_task = tokio::spawn(async move {
        leader_c
            .post(leader_url)
            .json(&serde_json::json!({
                "provider_id": "coalesce_provider",
                "method": "POST",
                "path": "/v1/slow-search",
                "body": { "q": "original-payload" },
                "idempotency_key": "k-1p-conflict-inflight",
                "caller_id": "wallet_alice"
            }))
            .send()
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    let conflict_resp = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "coalesce_provider",
            "method": "POST",
            "path": "/v1/slow-search",
            "body": { "q": "conflicting-payload" },
            "idempotency_key": "k-1p-conflict-inflight",
            "caller_id": "wallet_alice"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_resp.status(), 409);
    let conflict_env: ErrorEnvelope = conflict_resp.json().await.unwrap();
    assert_eq!(conflict_env.error, "idempotency_conflict");
    assert_eq!(leader_task.await.unwrap().status(), 200);
    let slow_hits_after_conflict = upstream
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/v1/slow-search")
        .count();
    assert_eq!(
        slow_hits_after_conflict, 2,
        "conflicting concurrent request must not dispatch upstream"
    );

    // 3. Leader fails with upstream 502 while follower waits -> follower wakes with 503
    //    idempotency_leader_failed ($0, upstream_dispatched=false), and retry succeeds!
    let fail_payload = serde_json::json!({
        "provider_id": "coalesce_provider",
        "method": "POST",
        "path": "/v1/flaky-search",
        "body": { "q": "flaky" },
        "idempotency_key": "k-1p-fail-recover",
        "caller_id": "wallet_alice"
    });
    let c_lead = client.clone();
    let u_lead = format!("{proxy_url}/v1/egress/call");
    let p_lead = fail_payload.clone();
    let flaky_leader =
        tokio::spawn(async move { c_lead.post(u_lead).json(&p_lead).send().await.unwrap() });
    tokio::time::sleep(Duration::from_millis(30)).await;
    let c_fol = client.clone();
    let u_fol = format!("{proxy_url}/v1/egress/call");
    let p_fol = fail_payload.clone();
    let flaky_follower =
        tokio::spawn(async move { c_fol.post(u_fol).json(&p_fol).send().await.unwrap() });

    let lead_res = flaky_leader.await.unwrap();
    assert_eq!(lead_res.status(), 502);
    let fol_res = flaky_follower.await.unwrap();
    assert_eq!(fol_res.status(), 503);
    let fol_env: ErrorEnvelope = fol_res.json().await.unwrap();
    assert_eq!(fol_env.error, "idempotency_leader_failed");
    assert!(fol_env.retryable);
    assert!(!fol_env.upstream_dispatched);
    assert_eq!(fol_env.actual_cost_micro_usdc, Some(0));

    let flaky_hits_before_retry = upstream
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/v1/flaky-search")
        .count();
    assert_eq!(flaky_hits_before_retry, 1);

    // Subsequent retry succeeds cleanly because failed leader slot was cleaned up on Drop!
    let retry_res = client
        .post(format!("{proxy_url}/v1/egress/call"))
        .json(&fail_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(retry_res.status(), 200);
    let retry_body: EgressCallResponse = retry_res.json().await.unwrap();
    assert!(!retry_body.idempotent_replay);
    assert_eq!(retry_body.actual_cost_micro_usdc, 12_000);
    assert_eq!(
        retry_body.body_as_value().unwrap(),
        serde_json::json!({ "answer": "recovered-1p" })
    );

    handle.abort();
}
