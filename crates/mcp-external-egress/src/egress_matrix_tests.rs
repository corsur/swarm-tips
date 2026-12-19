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
    ExternalToolSpec, ProviderRegistry, SecretStore, MAX_EGRESS_REQ_BYTES,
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
        auth_injection: Some(AuthInjection::Header {
            name: "X-Provider-Key".to_string(),
        }),
        max_redirects: 2,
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
        auth_injection: Some(AuthInjection::Bearer),
        max_redirects: 2,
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
        EgressAuthConfig::Required("proxy-tok".to_string()),
    );
    let (proxy_url, handle) = spawn_proxy(state).await;
    let client = reqwest::Client::new();

    // 1. Pre-flight rejection sweep: 65537-byte text/plain body + unit_cost-1 -> ZERO upstream requests!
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
    assert_eq!(
        r_over.json::<ErrorEnvelope>().await.unwrap().error,
        "request_too_large"
    );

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
    assert_eq!(
        r_under_cost.json::<ErrorEnvelope>().await.unwrap().error,
        "cost_limit_exceeded"
    );

    assert!(
        upstream.received_requests().await.unwrap().is_empty(),
        "pre-flight 413 and 402 rejections must trigger zero upstream calls"
    );

    // 2. Exact 65536-byte text/plain body with exact unit_cost (5000) succeeds AND overwrites
    //    any caller-supplied `X-Provider-Key` with the server-side secret, receiving exact 2048 bytes!
    let exact_64k = "a".repeat(MAX_EGRESS_REQ_BYTES);
    let r_exact = client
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

    // 3. Response of 2049 bytes (> max_resp_bytes 2048) fails with 502 response_too_large.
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
    assert_eq!(
        r_resp_over.json::<ErrorEnvelope>().await.unwrap().error,
        "response_too_large"
    );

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
    assert_eq!(bearer_resp.body, serde_json::json!({ "ok": true }));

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
