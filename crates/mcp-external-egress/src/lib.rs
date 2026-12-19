#![forbid(unsafe_code)]
#![deny(warnings)]
#![deny(clippy::all)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

//! Isolated, SSRF-hardened external API egress proxy for declarative MCP provider tools.
//!
//! Security boundary:
//! - Never accepts arbitrary caller URLs; every request references a registered `provider_id`
//!   plus a strictly validated relative `path` joined onto the provider's declarative `base_url`.
//! - Validates every provider spec at startup against `safe-http-fetch`'s internal-domain denylist
//!   (`swarm.tips`, `shillbot.org`, `coordination.game`, `*.run.app`, `*.internal`, `*.googleapis.com`).
//! - Strips/rejects caller `Authorization`, `Cookie`, `Host`, `X-Forwarded-*`, `Proxy-*`, and
//!   internal Swarm headers; injects ONLY server-side provider API keys from `auth_env_var`.
//! - Bounds every request body (`<= 64 KiB`) before sending bytes and streams every response
//!   body up to the provider limit (hard ceiling `<= 1 MiB`), re-validating every redirect hop
//!   and DNS-pinning public IPs via `safe-http-fetch`.

#[cfg(test)]
mod egress_matrix_tests;
pub mod registry;
pub mod router;

pub use registry::{
    default_provider_specs, validate_relative_path, AuthInjection, ExternalToolSpec,
    PathBuildError, ProviderRegistry, RegisteredProvider, RegistryError, SecretStore,
    MAX_EGRESS_REDIRECTS, MAX_EGRESS_REQ_BYTES, MAX_EGRESS_RESP_BYTES, MAX_QUERY_PARAMS,
    MAX_TIMEOUT_MS, MIN_TIMEOUT_MS,
};
pub use router::{
    build_router, EgressAuthConfig, EgressCallRequest, EgressCallResponse, EgressState,
    ErrorEnvelope, HealthResponse, EGRESS_USER_AGENT, MAX_CALLER_HEADERS, MAX_HTTP_ENVELOPE_BYTES,
    SERVICE_NAME,
};

fn resolve_bind_addr() -> Result<std::net::SocketAddr, String> {
    if let Ok(explicit) = std::env::var("EGRESS_BIND_ADDR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return trimmed
                .parse::<std::net::SocketAddr>()
                .map_err(|e| format!("invalid EGRESS_BIND_ADDR {trimmed:?}: {e}"));
        }
    }
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .unwrap_or(8088);
    Ok(std::net::SocketAddr::from(([0, 0, 0, 0], port)))
}

/// Run the isolated `mcp-external-egress` HTTP server using process environment configuration.
/// Used by both the standalone crate binary and the Cloud Run service wrapper in `coordination-app`.
pub async fn run_server_from_env() -> Result<(), String> {
    let auth = EgressAuthConfig::from_env();
    if matches!(auth, EgressAuthConfig::FailClosed) {
        return Err(
            "refusing to start: EGRESS_INTERNAL_TOKEN or EGRESS_AUTH_MODE=cloud_run_iam (on Cloud Run) is required"
                .to_string(),
        );
    }

    let registry = ProviderRegistry::default_registry()
        .map_err(|err| format!("failed to validate default external provider registry: {err}"))?;
    let bind_addr = resolve_bind_addr()?;
    let providers = registry.provider_ids();
    let state = EgressState::new(registry, SecretStore::from_process_env(), auth.clone());
    let app = build_router(state);

    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .map_err(|err| format!("failed to bind TCP listener on {bind_addr}: {err}"))?;

    tracing::info!(
        %bind_addr,
        ?auth,
        provider_count = providers.len(),
        ?providers,
        "mcp-external-egress listening"
    );

    axum::serve(listener, app)
        .await
        .map_err(|err| format!("egress server exited with error: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tokio::net::TcpListener;
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn spawn_egress_app(state: EgressState) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind egress test listener");
        let addr = listener.local_addr().expect("local addr");
        let app = build_router(state);
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), handle)
    }

    fn test_loopback_spec(
        mock_uri: &str,
        max_req_bytes: usize,
        max_resp_bytes: usize,
    ) -> ExternalToolSpec {
        ExternalToolSpec {
            provider_id: "mock_provider".to_string(),
            allowed_hosts: vec!["127.0.0.1".to_string()],
            base_url: mock_uri.to_string(),
            allowed_path_prefixes: vec!["/v1/".to_string()],
            allowed_methods: vec!["GET".to_string(), "POST".to_string()],
            max_req_bytes,
            max_resp_bytes,
            unit_cost_micro_usdc: 2_500,
            timeout_ms: 5_000,
            auth_env_var: Some("MOCK_PROVIDER_API_KEY".to_string()),
            auth_injection: Some(AuthInjection::Header {
                name: "X-Provider-Token".to_string(),
            }),
            max_redirects: 3,
        }
    }

    #[tokio::test]
    async fn health_endpoint_returns_200_and_lists_default_providers() {
        let registry = ProviderRegistry::default_registry().expect("default registry valid");
        let state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::Required("top-secret-token".to_string()),
        );
        let (base_url, handle) = spawn_egress_app(state).await;

        for route in ["/health", "/healthz"] {
            let resp = reqwest::get(format!("{base_url}{route}"))
                .await
                .expect("GET health");
            assert_eq!(resp.status(), 200);
            let body: HealthResponse = resp.json().await.expect("parse health json");
            assert_eq!(body.status, "ok");
            assert_eq!(body.service, "mcp-external-egress");
            assert_eq!(
                body.providers,
                vec![
                    "arxiv_api".to_string(),
                    "brave_search".to_string(),
                    "coingecko_simple".to_string(),
                    "github_public_api".to_string(),
                    "tavily_search".to_string(),
                ]
            );
        }

        handle.abort();
    }

    #[tokio::test]
    async fn cloud_run_iam_mode_requires_bearer_token_and_never_forwards_it() {
        let mock = MockServer::start().await;
        let mock_port = mock.address().port();
        Mock::given(method("GET"))
            .and(path("/v1/ping"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
            .mount(&mock)
            .await;

        let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
            vec![test_loopback_spec(&mock.uri(), 4096, 8192)],
            mock_port,
        )
        .expect("loopback registry");
        let state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::CloudRunIam,
        );
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        // Missing Bearer -> 401 even under CloudRunIam
        let missing = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/ping"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), 401);

        // With Cloud Run GFE-verified OIDC Bearer -> 200 and header never leaks upstream
        let ok = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("Authorization", "Bearer fake-gfe-verified-oidc-jwt")
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/ping"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), 200);
        let upstream = mock.received_requests().await.unwrap();
        assert_eq!(upstream.len(), 1);
        assert!(!upstream[0].headers.contains_key("authorization"));

        handle.abort();
    }

    #[tokio::test]
    async fn loopback_mock_get_and_post_execution_and_server_secret_injection() {
        let mock = MockServer::start().await;
        let mock_port = mock.address().port();

        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .and(query_param("q", "lean4"))
            .and(header("x-provider-token", "srv-secret-42"))
            .and(header("accept", "application/json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "hits": ["Mathlib", "Std"] })),
            )
            .mount(&mock)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/extract"))
            .and(header("x-provider-token", "srv-secret-42"))
            .and(body_json(serde_json::json!({ "query": "swarm" })))
            .respond_with(ResponseTemplate::new(201).set_body_string("plain text result"))
            .mount(&mock)
            .await;

        let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
            vec![test_loopback_spec(&mock.uri(), 4096, 8192)],
            mock_port,
        )
        .expect("loopback registry");
        let mut secrets_map = BTreeMap::new();
        secrets_map.insert(
            "MOCK_PROVIDER_API_KEY".to_string(),
            "srv-secret-42".to_string(),
        );
        let state = EgressState::new(
            registry,
            SecretStore::from_map(secrets_map),
            EgressAuthConfig::Required("egress-internal-secret".to_string()),
        );
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        // 1. GET with query & valid internal auth token succeeds and never leaks proxy auth upstream.
        let get_resp = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("Authorization", "Bearer egress-internal-secret")
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/search",
                "query": { "q": "lean4" },
                "headers": { "Accept": "application/json" },
                "max_cost_micro_usdc": 5000
            }))
            .send()
            .await
            .expect("call GET");
        assert_eq!(get_resp.status(), 200);
        let get_body: EgressCallResponse = get_resp.json().await.expect("parse GET response");
        assert_eq!(get_body.status, 200);
        assert_eq!(
            get_body.body,
            serde_json::json!({ "hits": ["Mathlib", "Std"] })
        );
        assert_eq!(
            get_body.bytes_read,
            serde_json::to_vec(&serde_json::json!({ "hits": ["Mathlib", "Std"] }))
                .unwrap()
                .len()
        );
        assert_eq!(get_body.actual_cost_micro_usdc, 2_500);
        assert_eq!(get_body.provider_id, "mock_provider");
        assert!(get_body.latency_ms < 5_000);

        // 2. POST with JSON body and plain-text upstream response succeeds via X-Egress-Token.
        let post_resp = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("X-Egress-Token", "egress-internal-secret")
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "POST",
                "path": "/v1/extract",
                "body": { "query": "swarm" },
                "max_cost_micro_usdc": 2500
            }))
            .send()
            .await
            .expect("call POST");
        assert_eq!(post_resp.status(), 200);
        let post_body: EgressCallResponse = post_resp.json().await.expect("parse POST response");
        assert_eq!(post_body.status, 201);
        assert_eq!(
            post_body.body,
            serde_json::Value::String("plain text result".to_string())
        );
        assert_eq!(post_body.bytes_read, "plain text result".len());
        assert_eq!(post_body.actual_cost_micro_usdc, 2_500);
        assert_eq!(post_body.provider_id, "mock_provider");

        // Confirm incoming proxy Authorization / X-Egress-Token never leaked to upstream mock!
        let upstream_reqs = mock.received_requests().await.unwrap();
        assert_eq!(upstream_reqs.len(), 2);
        for req in &upstream_reqs {
            assert!(
                !req.headers.contains_key("authorization"),
                "proxy Authorization must never leak upstream"
            );
            assert!(
                !req.headers.contains_key("x-egress-token"),
                "proxy X-Egress-Token must never leak upstream"
            );
        }

        handle.abort();
    }

    #[tokio::test]
    async fn internal_auth_guard_enforces_constant_time_token_and_fail_closed_mode() {
        let registry = ProviderRegistry::default_registry().expect("default registry");
        let state = EgressState::new(
            registry.clone(),
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::Required("exact-secret-token".to_string()),
        );
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        // Missing token -> 401
        let missing = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "arxiv_api",
                "method": "GET",
                "path": "/api/query"
            }))
            .send()
            .await
            .expect("missing auth");
        assert_eq!(missing.status(), 401);
        let env: ErrorEnvelope = missing.json().await.unwrap();
        assert_eq!(env.error, "unauthorized");

        // Wrong token -> 401
        let wrong = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("Authorization", "Bearer exact-secret-tokeN")
            .json(&serde_json::json!({
                "provider_id": "arxiv_api",
                "method": "GET",
                "path": "/api/query"
            }))
            .send()
            .await
            .expect("wrong auth");
        assert_eq!(wrong.status(), 401);

        handle.abort();

        // FailClosed mode -> 503 auth_misconfigured
        let fail_closed_state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::FailClosed,
        );
        let (fc_url, fc_handle) = spawn_egress_app(fail_closed_state).await;
        let fc_resp = client
            .post(format!("{fc_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "arxiv_api",
                "method": "GET",
                "path": "/api/query"
            }))
            .send()
            .await
            .expect("fail closed");
        assert_eq!(fc_resp.status(), 503);
        let fc_env: ErrorEnvelope = fc_resp.json().await.unwrap();
        assert_eq!(fc_env.error, "auth_misconfigured");

        fc_handle.abort();
    }

    #[test]
    fn internal_domain_provider_registration_is_rejected_at_startup() {
        let internal_targets = [
            ("swarm.tips", "https://swarm.tips"),
            ("*.swarm.tips", "https://api.swarm.tips"),
            ("api.shillbot.org", "https://api.shillbot.org"),
            ("sub.coordination.game", "https://sub.coordination.game"),
            ("svc.run.app", "https://svc.run.app"),
            (
                "metadata.google.internal",
                "https://metadata.google.internal",
            ),
            ("storage.googleapis.com", "https://storage.googleapis.com"),
            ("swarm.tips.", "https://swarm.tips."),
            ("169.254.169.254", "https://169.254.169.254"),
            ("127.0.0.1", "http://127.0.0.1:8080"),
        ];

        for (allowed_host, base_url) in internal_targets {
            let spec = ExternalToolSpec {
                provider_id: "evil_internal".to_string(),
                allowed_hosts: vec![allowed_host.to_string()],
                base_url: base_url.to_string(),
                allowed_path_prefixes: vec![],
                allowed_methods: vec!["GET".to_string()],
                max_req_bytes: 0,
                max_resp_bytes: 4096,
                unit_cost_micro_usdc: 0,
                timeout_ms: 5000,
                auth_env_var: None,
                auth_injection: None,
                max_redirects: 0,
            };
            assert!(
                ProviderRegistry::from_specs(vec![spec]).is_err(),
                "must refuse registering internal/IP target host={allowed_host:?} base_url={base_url:?}"
            );
        }

        // Also reject when allowed_hosts is public but base_url points to internal domain.
        let mismatched = ExternalToolSpec {
            provider_id: "sneaky".to_string(),
            allowed_hosts: vec!["api.github.com".to_string()],
            base_url: "https://api.swarm.tips".to_string(),
            allowed_path_prefixes: vec![],
            allowed_methods: vec!["GET".to_string()],
            max_req_bytes: 0,
            max_resp_bytes: 4096,
            unit_cost_micro_usdc: 0,
            timeout_ms: 5000,
            auth_env_var: None,
            auth_injection: None,
            max_redirects: 0,
        };
        assert!(matches!(
            ProviderRegistry::from_specs(vec![mismatched]),
            Err(RegistryError::ForbiddenInternalHost { .. })
        ));
    }

    #[tokio::test]
    async fn ssrf_path_injection_oversized_bodies_forbidden_headers_cost_and_redirects_are_rejected(
    ) {
        let mock = MockServer::start().await;
        let mock_port = mock.address().port();

        // Mount response endpoints for oversized response & hostile redirects.
        Mock::given(method("GET"))
            .and(path("/v1/oversized"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 2048]))
            .mount(&mock)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/redirect-swarm"))
            .respond_with(
                ResponseTemplate::new(302).insert_header("Location", "https://swarm.tips/admin"),
            )
            .mount(&mock)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/redirect-metadata"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", "http://169.254.169.254/latest/meta-data"),
            )
            .mount(&mock)
            .await;

        // Provider caps: max_req_bytes = 256, max_resp_bytes = 1024, unit_cost = 2_500.
        let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
            vec![test_loopback_spec(&mock.uri(), 256, 1024)],
            mock_port,
        )
        .expect("loopback registry");
        let state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::Disabled,
        );
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        // 1. Unknown provider_id -> 404 unknown_provider
        let unknown = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "nonexistent_tool",
                "method": "GET",
                "path": "/v1/ok"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(unknown.status(), 404);
        assert_eq!(
            unknown.json::<ErrorEnvelope>().await.unwrap().error,
            "unknown_provider"
        );

        // 2. Path traversal / scheme injection / authority confusion -> 400 / 403
        for hostile_path in [
            "https://swarm.tips/admin",
            "http://169.254.169.254/latest/meta-data",
            "//shillbot.org/api",
            "@coordination.game",
            "/@coordination.game/api",
            "/v1/search@coordination.game",
            "/v1/../admin",
            "/v1/%2e%2e/admin",
            "/v1/\\swarm.tips",
            "/v1/search?injected=1",
            "/v1/search#frag",
            "v1/missing-leading-slash",
        ] {
            let resp = client
                .post(format!("{egress_url}/v1/egress/call"))
                .json(&serde_json::json!({
                    "provider_id": "mock_provider",
                    "method": "GET",
                    "path": hostile_path
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                400,
                "hostile path {hostile_path:?} must be rejected with 400"
            );
            assert_eq!(
                resp.json::<ErrorEnvelope>().await.unwrap().error,
                "invalid_path"
            );
        }

        // Prefix violation (valid relative path outside `/v1/`) -> 403 disallowed_path
        let bad_prefix = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v2/secret"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_prefix.status(), 403);
        assert_eq!(
            bad_prefix.json::<ErrorEnvelope>().await.unwrap().error,
            "disallowed_path"
        );

        // 3. Oversized POST body (> max_req_bytes = 256) -> 413 request_too_large (before send)
        let big_post = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "POST",
                "path": "/v1/submit",
                "body": { "blob": "a".repeat(512) }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(big_post.status(), 413);
        assert_eq!(
            big_post.json::<ErrorEnvelope>().await.unwrap().error,
            "request_too_large"
        );

        // 4. Forbidden caller headers -> 400 forbidden_header (before send)
        for (hdr_name, hdr_val) in [
            ("Authorization", "Bearer user-jwt-must-not-forward"),
            ("Cookie", "sid=secret"),
            ("Host", "swarm.tips"),
            ("X-Forwarded-For", "127.0.0.1"),
            ("Proxy-Authorization", "Basic abc"),
            ("X-Swarm-Internal", "true"),
        ] {
            let hdr_resp = client
                .post(format!("{egress_url}/v1/egress/call"))
                .json(&serde_json::json!({
                    "provider_id": "mock_provider",
                    "method": "GET",
                    "path": "/v1/ok",
                    "headers": { hdr_name: hdr_val }
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(
                hdr_resp.status(),
                400,
                "forbidden header {hdr_name:?} must be rejected with 400"
            );
            assert_eq!(
                hdr_resp.json::<ErrorEnvelope>().await.unwrap().error,
                "forbidden_header"
            );
        }

        // 5. max_cost_micro_usdc < unit_cost_micro_usdc -> 402 cost_limit_exceeded (before send)
        let cost_resp = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/ok",
                "max_cost_micro_usdc": 1000
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(cost_resp.status(), 402);
        assert_eq!(
            cost_resp.json::<ErrorEnvelope>().await.unwrap().error,
            "cost_limit_exceeded"
        );

        // None of the pre-send rejections above may have touched the upstream mock server!
        assert!(
            mock.received_requests().await.unwrap().is_empty(),
            "all pre-flight rejections must send zero upstream requests"
        );

        // 6. Oversized response (> max_resp_bytes = 1024) -> 502 response_too_large
        let big_resp = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/oversized"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(big_resp.status(), 502);
        assert_eq!(
            big_resp.json::<ErrorEnvelope>().await.unwrap().error,
            "response_too_large"
        );

        // 7. Redirect from mock server to https://swarm.tips/admin -> 403 egress_blocked
        let redir_swarm = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/redirect-swarm"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(redir_swarm.status(), 403);
        assert_eq!(
            redir_swarm.json::<ErrorEnvelope>().await.unwrap().error,
            "egress_blocked"
        );

        // 8. Redirect from mock server to http://169.254.169.254/latest/meta-data -> 403 egress_blocked
        let redir_meta = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/redirect-metadata"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(redir_meta.status(), 403);
        assert_eq!(
            redir_meta.json::<ErrorEnvelope>().await.unwrap().error,
            "egress_blocked"
        );

        // 9. Disallowed method (DELETE) -> 405 method_not_allowed; GET with body -> 400 body_not_allowed.
        let bad_method = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "DELETE",
                "path": "/v1/ok"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_method.status(), 405);
        assert_eq!(
            bad_method.json::<ErrorEnvelope>().await.unwrap().error,
            "method_not_allowed"
        );

        let get_with_body = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/ok",
                "body": { "unexpected": true }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(get_with_body.status(), 400);
        assert_eq!(
            get_with_body.json::<ErrorEnvelope>().await.unwrap().error,
            "body_not_allowed"
        );

        // 10. Hard ceiling clamping: spec claiming 10 MiB req/resp is clamped to 64 KiB / 1 MiB.
        let clamped_reg = ProviderRegistry::from_specs_allow_loopback_for_tests(
            vec![test_loopback_spec(
                &mock.uri(),
                10 * 1024 * 1024,
                10 * 1024 * 1024,
            )],
            mock_port,
        )
        .expect("clamped registry");
        let clamped_provider = clamped_reg.get("mock_provider").unwrap();
        assert_eq!(
            clamped_provider.effective_max_req_bytes(),
            MAX_EGRESS_REQ_BYTES
        );
        assert_eq!(
            clamped_provider.effective_max_resp_bytes(),
            MAX_EGRESS_RESP_BYTES
        );

        handle.abort();
    }
}
