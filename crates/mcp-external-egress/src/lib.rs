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
pub mod mcp_bridge;
#[cfg(test)]
mod mcp_bridge_tests;
pub mod registry;
pub mod router;

pub use mcp_bridge::{
    EgressMcpCallRequest, EgressMcpCallResponse, DEFAULT_3P_VENDOR_MAX_CONCURRENT,
    MAX_3P_MCP_REQUEST_BYTES, MAX_3P_MCP_RESPONSE_BYTES, MAX_3P_MCP_TIMEOUT_MS,
    VENDOR_CIRCUIT_BREAKER_FAILURE_THRESHOLD, VENDOR_CIRCUIT_BREAKER_OPEN_DURATION,
};
pub use registry::{
    compute_3p_fee_split, compute_request_cost_micro_usdc, default_provider_specs,
    validate_relative_path, AuthInjection, ExternalToolSpec, PathBuildError,
    ProviderPublicCatalogEntry, ProviderRegistry, RegisteredProvider, RegistryError, SecretStore,
    DEFAULT_PROVIDER_MAX_CONCURRENT, INLINE_402_MIN_CALL_MICRO_USDC,
    INLINE_402_RAIL_SURCHARGE_MICRO_USDC, MAX_3P_VENDOR_PRICE_MICRO_USDC, MAX_EGRESS_REDIRECTS,
    MAX_EGRESS_REQ_BYTES, MAX_EGRESS_RESP_BYTES, MAX_PROVIDER_MAX_CONCURRENT, MAX_QUERY_PARAMS,
    MAX_TAVILY_EXTRACT_URLS, MAX_TIMEOUT_MS, MIN_3P_GATEWAY_FEE_MICRO_USDC,
    MIN_3P_VENDOR_PRICE_MICRO_USDC, MIN_PROVIDER_MAX_CONCURRENT, MIN_TIMEOUT_MS,
    THREE_P_TAKE_RATE_BPS,
};
pub use router::{
    build_router, resolve_max_concurrent_calls, resolve_max_concurrent_calls_from,
    EgressAuthConfig, EgressCallRequest, EgressCallResponse, EgressProvidersResponse, EgressState,
    ErrorEnvelope, HealthResponse, OidcVerifierConfig, ALLOWED_CALLER_HEADERS,
    CIRCUIT_BREAKER_FAILURE_THRESHOLD, CIRCUIT_BREAKER_OPEN_DURATION, DEFAULT_MAX_CONCURRENT_CALLS,
    EGRESS_USER_AGENT, GOOGLE_OIDC_JWKS_URL, IDEMPOTENCY_CACHE_MAX_ENTRIES, IDEMPOTENCY_CACHE_TTL,
    MAX_CALLER_HEADERS, MAX_CALLER_ID_BYTES, MAX_CONCURRENT_CALLS, MAX_HTTP_ENVELOPE_BYTES,
    MAX_IDEMPOTENCY_KEY_BYTES, MIN_CONCURRENT_CALLS, SERVICE_NAME,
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

/// Validate startup authentication & bind-address invariants before opening a listening socket.
///
/// - `FailClosed` ALWAYS refuses startup.
/// - `Disabled` (`EGRESS_ALLOW_INSECURE_NO_AUTH=1`) is ONLY permitted on loopback bind addresses
///   (`127.0.0.1` / `::1`) and MUST refuse non-loopback addresses such as `0.0.0.0` or `[::]`.
pub fn validate_startup_config(
    auth: &EgressAuthConfig,
    bind_addr: std::net::SocketAddr,
) -> Result<(), String> {
    match auth {
        EgressAuthConfig::FailClosed => Err(
            "refusing to start: EGRESS_INTERNAL_TOKEN or EGRESS_AUTH_MODE=cloud_run_iam (with EGRESS_OIDC_AUDIENCE and EGRESS_ALLOWED_CALLER_SA) is required"
                .to_string(),
        ),
        EgressAuthConfig::Disabled if !bind_addr.ip().is_loopback() => Err(format!(
            "refusing to start: EGRESS_ALLOW_INSECURE_NO_AUTH=1 (Disabled auth) is only permitted on loopback bind addresses (127.0.0.1 / ::1), refusing to bind on {bind_addr}"
        )),
        EgressAuthConfig::Disabled
        | EgressAuthConfig::BearerOrHeaderToken(_)
        | EgressAuthConfig::CloudRunIam(_) => Ok(()),
    }
}

/// Run the isolated `mcp-external-egress` HTTP server using process environment configuration.
/// Used by both the standalone crate binary and the Cloud Run service wrapper in `coordination-app`.
pub async fn run_server_from_env() -> Result<(), String> {
    let auth = EgressAuthConfig::from_env();
    let bind_addr = resolve_bind_addr()?;
    validate_startup_config(&auth, bind_addr)?;

    let registry = ProviderRegistry::default_registry()
        .map_err(|err| format!("failed to validate default external provider registry: {err}"))?;
    let explicit_max_concurrent = std::env::var("EGRESS_MAX_CONCURRENT_CALLS")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|raw| resolve_max_concurrent_calls_from(Some(&raw)));
    let providers = registry.provider_ids();
    let mut state = EgressState::new(registry, SecretStore::from_process_env(), auth.clone());
    if let Some(max_concurrent) = explicit_max_concurrent {
        state = state.with_max_concurrent_calls(max_concurrent);
    }
    let app = build_router(state);

    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .map_err(|err| format!("failed to bind TCP listener on {bind_addr}: {err}"))?;

    tracing::info!(
        %bind_addr,
        ?auth,
        per_provider_max_concurrent_override = ?explicit_max_concurrent,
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
            auth_required: false,
            auth_injection: Some(AuthInjection::Header {
                name: "X-Provider-Token".to_string(),
            }),
            max_redirects: 3,
            max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
        }
    }

    fn generate_ephemeral_rs256_key(
        kid: &str,
    ) -> (
        jsonwebtoken::EncodingKey,
        jsonwebtoken::DecodingKey,
        jsonwebtoken::jwk::Jwk,
    ) {
        let key = swarm_testkit::oidc::Rs256Key::generate(kid);
        let decoding =
            jsonwebtoken::DecodingKey::from_jwk(&key.jwk).expect("decoding key from jwk");
        (key.encoding_key, decoding, key.jwk)
    }

    fn sign_rs256_oidc_jwt(
        encoding: &jsonwebtoken::EncodingKey,
        kid: &str,
        iss: &str,
        aud: &str,
        email: &str,
        email_verified: bool,
        exp: u64,
    ) -> String {
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
        header.kid = Some(kid.to_string());
        let claims = serde_json::json!({
            "iss": iss,
            "aud": aud,
            "sub": "110000000000000000001",
            "email": email,
            "email_verified": email_verified,
            "exp": exp,
        });
        jsonwebtoken::encode(&header, &claims, encoding).expect("encode rs256 oidc jwt")
    }

    #[tokio::test]
    async fn health_endpoint_returns_200_and_lists_default_providers() {
        let registry = ProviderRegistry::default_registry().expect("default registry valid");
        let state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::BearerOrHeaderToken("top-secret-token".to_string()),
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
    async fn cloud_run_iam_mode_verifies_real_rs256_oidc_jwt_and_rejects_forgeries() {
        let mock = MockServer::start().await;
        let mock_port = mock.address().port();
        Mock::given(method("GET"))
            .and(path("/v1/ping"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
            .mount(&mock)
            .await;

        let expected_aud = "https://mcp-external-egress-xyz.a.run.app";
        let allowed_sa = "backend@coordination-game-prod.iam.gserviceaccount.com";
        let (enc_key, _dec_key, jwk_1) = generate_ephemeral_rs256_key("google-kid-1");
        let (wrong_enc_key, _wrong_dec, _wrong_jwk) = generate_ephemeral_rs256_key("google-kid-1");

        // Serve JWKS from a local mock HTTP server to verify real JWKS fetch + caching + unknown-kid throttling.
        let jwks_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/oauth2/v3/certs"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Cache-Control", "public, max-age=3600")
                    .set_body_json(serde_json::json!({ "keys": [jwk_1] })),
            )
            .mount(&jwks_server)
            .await;

        let oidc_cfg = OidcVerifierConfig::with_jwks_url(
            expected_aud,
            allowed_sa,
            format!("{}/oauth2/v3/certs", jwks_server.uri()),
        )
        .expect("oidc config");

        let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
            vec![test_loopback_spec(&mock.uri(), 4096, 8192)],
            mock_port,
        )
        .expect("loopback registry");
        let state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::CloudRunIam(oidc_cfg),
        );
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();
        let now = jsonwebtoken::get_current_timestamp();

        let call_body = serde_json::json!({
            "provider_id": "mock_provider",
            "method": "GET",
            "path": "/v1/ping"
        });

        // 1. Missing Bearer -> 401
        let missing = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&call_body)
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), 401);
        let missing_env: ErrorEnvelope = missing.json().await.unwrap();
        assert!(!missing_env.upstream_dispatched);
        assert_eq!(missing_env.actual_cost_micro_usdc, None);

        // 2. Forged / wrong-key / alg-confusion / wrong-aud / wrong-iss / unverified / wrong-email / expired -> ALL 401!
        let hs256_token = jsonwebtoken::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
            &serde_json::json!({
                "iss": "https://accounts.google.com",
                "aud": expected_aud,
                "email": allowed_sa,
                "email_verified": true,
                "exp": now + 600,
            }),
            &jsonwebtoken::EncodingKey::from_secret(b"attacker-hmac-secret"),
        )
        .expect("hs256 token");

        let rejected_tokens = [
            "fake-gfe-verified-oidc-jwt".to_string(),
            hs256_token,
            // Wrong RSA private key (signature mismatch)
            sign_rs256_oidc_jwt(
                &wrong_enc_key,
                "google-kid-1",
                "https://accounts.google.com",
                expected_aud,
                allowed_sa,
                true,
                now + 600,
            ),
            // Wrong audience
            sign_rs256_oidc_jwt(
                &enc_key,
                "google-kid-1",
                "https://accounts.google.com",
                "https://other-service.a.run.app",
                allowed_sa,
                true,
                now + 600,
            ),
            // Wrong issuer
            sign_rs256_oidc_jwt(
                &enc_key,
                "google-kid-1",
                "https://evil-issuer.example.com",
                expected_aud,
                allowed_sa,
                true,
                now + 600,
            ),
            // email_verified == false
            sign_rs256_oidc_jwt(
                &enc_key,
                "google-kid-1",
                "https://accounts.google.com",
                expected_aud,
                allowed_sa,
                false,
                now + 600,
            ),
            // Wrong caller service account email
            sign_rs256_oidc_jwt(
                &enc_key,
                "google-kid-1",
                "https://accounts.google.com",
                expected_aud,
                "attacker@evil-project.iam.gserviceaccount.com",
                true,
                now + 600,
            ),
            // Expired token
            sign_rs256_oidc_jwt(
                &enc_key,
                "google-kid-1",
                "https://accounts.google.com",
                expected_aud,
                allowed_sa,
                true,
                now.saturating_sub(600),
            ),
            // Unknown kid
            sign_rs256_oidc_jwt(
                &enc_key,
                "unknown-kid-999",
                "https://accounts.google.com",
                expected_aud,
                allowed_sa,
                true,
                now + 600,
            ),
        ];

        for bad_tok in &rejected_tokens {
            let resp = client
                .post(format!("{egress_url}/v1/egress/call"))
                .header("Authorization", format!("Bearer {bad_tok}"))
                .json(&call_body)
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                401,
                "forged/invalid OIDC token must be rejected with 401"
            );
            let env: ErrorEnvelope = resp.json().await.unwrap();
            assert_eq!(env.error, "unauthorized");
            assert!(!env.upstream_dispatched);
        }
        assert!(
            mock.received_requests().await.unwrap().is_empty(),
            "rejected OIDC requests must never touch upstream"
        );

        // 3. Valid Google RS256 OIDC JWTs (both `https://accounts.google.com` and `accounts.google.com`) -> 200 OK
        //    AND Authorization header NEVER leaks upstream AND JWKS fetch is cached (only 1 JWKS HTTP hit!).
        for valid_iss in ["https://accounts.google.com", "accounts.google.com"] {
            let valid_jwt = sign_rs256_oidc_jwt(
                &enc_key,
                "google-kid-1",
                valid_iss,
                expected_aud,
                allowed_sa,
                true,
                now + 600,
            );
            let ok = client
                .post(format!("{egress_url}/v1/egress/call"))
                .header("Authorization", format!("Bearer {valid_jwt}"))
                .json(&call_body)
                .send()
                .await
                .unwrap();
            assert_eq!(
                ok.status(),
                200,
                "valid RS256 OIDC JWT with iss={valid_iss} must pass"
            );
        }

        let upstream = mock.received_requests().await.unwrap();
        assert_eq!(upstream.len(), 2);
        for req in &upstream {
            assert!(!req.headers.contains_key("authorization"));
        }
        // JWKS was fetched only once (cached across valid requests and throttled on unknown-kid spam!).
        let jwks_hits = jwks_server.received_requests().await.unwrap();
        assert_eq!(
            jwks_hits.len(),
            1,
            "JWKS must be cached and throttled on unknown kid"
        );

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
            EgressAuthConfig::BearerOrHeaderToken("egress-internal-secret".to_string()),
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
            get_body.body_as_value().unwrap(),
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
            post_body.body_as_value().unwrap(),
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
            EgressAuthConfig::BearerOrHeaderToken("exact-secret-token".to_string()),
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
        assert!(!env.upstream_dispatched);
        assert_eq!(env.actual_cost_micro_usdc, None);

        // Wrong token (same length and different length) -> 401
        for bad_tok in [
            "exact-secret-tokeN",
            "short",
            "way-longer-token-than-expected",
        ] {
            let wrong = client
                .post(format!("{egress_url}/v1/egress/call"))
                .header("Authorization", format!("Bearer {bad_tok}"))
                .json(&serde_json::json!({
                    "provider_id": "arxiv_api",
                    "method": "GET",
                    "path": "/api/query"
                }))
                .send()
                .await
                .expect("wrong auth");
            assert_eq!(wrong.status(), 401);
        }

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
        assert!(!fc_env.upstream_dispatched);

        fc_handle.abort();
    }

    #[test]
    fn internal_domain_provider_registration_is_rejected_at_startup() {
        let internal_targets = [
            ("swarm.tips", "https://swarm.tips"),
            ("*.swarm.tips", "https://api.swarm.tips"),
            ("api.shillbot.org", "https://api.shillbot.org"),
            ("sub.coordination.game", "https://sub.coordination.game"),
            ("run.app", "https://run.app"),
            (
                "shillbot-api-wjucctfqta-uc.a.run.app",
                "https://shillbot-api-wjucctfqta-uc.a.run.app",
            ),
            (
                "mcp-server-405408074827.us-central1.run.app",
                "https://mcp-server-405408074827.us-central1.run.app",
            ),
            (
                "svc.405408074827.us-central1.run.app",
                "https://svc.405408074827.us-central1.run.app",
            ),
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
                auth_required: false,
                auth_injection: None,
                max_redirects: 0,
                max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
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
            auth_required: false,
            auth_injection: None,
            max_redirects: 0,
            max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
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

    #[tokio::test]
    async fn p4_h1_proxy_blocks_same_origin_disallowed_path_redirect_and_rest_providers_disable_redirects(
    ) {
        // 1. JSON REST API providers must default to max_redirects == 0.
        let catalog = default_provider_specs();
        for rest_id in ["brave_search", "tavily_search", "coingecko_simple"] {
            let spec = catalog
                .iter()
                .find(|s| s.provider_id == rest_id)
                .unwrap_or_else(|| panic!("missing default provider {rest_id}"));
            assert_eq!(
                spec.max_redirects, 0,
                "JSON REST API provider {rest_id} must set max_redirects: 0"
            );
        }

        // 2. Same-origin redirect from allowed `/repos/foo` to disallowed `/user` is blocked
        //    and NEVER contacts `/user` or leaks the server secret.
        let mock = MockServer::start().await;
        let mock_port = mock.address().port();

        Mock::given(method("GET"))
            .and(path("/repos/foo"))
            .and(header("authorization", "Bearer gh-secret-token"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/user"))
            .mount(&mock)
            .await;

        Mock::given(method("GET"))
            .and(path("/user"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"email": "private"})),
            )
            .mount(&mock)
            .await;

        let spec = ExternalToolSpec {
            provider_id: "github_mock".to_string(),
            allowed_hosts: vec!["127.0.0.1".to_string()],
            base_url: mock.uri(),
            allowed_path_prefixes: vec!["/repos/".to_string()],
            allowed_methods: vec!["GET".to_string()],
            max_req_bytes: 0,
            max_resp_bytes: 8192,
            unit_cost_micro_usdc: 1_000,
            timeout_ms: 5_000,
            auth_env_var: Some("GH_SECRET".to_string()),
            auth_required: false,
            auth_injection: Some(AuthInjection::Bearer),
            max_redirects: 3,
            max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
        };
        let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(vec![spec], mock_port)
            .expect("registry");
        let mut secrets = BTreeMap::new();
        secrets.insert("GH_SECRET".to_string(), "gh-secret-token".to_string());
        let state = EgressState::new(
            registry,
            SecretStore::from_map(secrets),
            EgressAuthConfig::Disabled,
        );
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        let resp = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "github_mock",
                "method": "GET",
                "path": "/repos/foo"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 403);
        let env: ErrorEnvelope = resp.json().await.unwrap();
        assert_eq!(env.error, "disallowed_path");
        assert!(env.upstream_dispatched);
        assert_eq!(env.actual_cost_micro_usdc, Some(1_000));

        let received = mock.received_requests().await.unwrap();
        assert_eq!(received.len(), 1);
        assert_eq!(received[0].url.path(), "/repos/foo");

        handle.abort();
    }

    #[tokio::test]
    async fn p4_h2_from_env_fails_closed_by_default_static_keys_work_and_disabled_refuses_non_loopback(
    ) {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

        let lookup = |entries: &[(&str, &str)]| {
            let map: BTreeMap<String, String> = entries
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect();
            EgressAuthConfig::from_env_lookup(move |k| map.get(k).cloned())
        };

        // Empty env -> FailClosed everywhere by default.
        assert!(matches!(lookup(&[]), EgressAuthConfig::FailClosed));
        // cloud_run_iam without audience or caller SA -> FailClosed.
        assert!(matches!(
            lookup(&[("EGRESS_AUTH_MODE", "cloud_run_iam")]),
            EgressAuthConfig::FailClosed
        ));
        assert!(matches!(
            lookup(&[
                ("K_SERVICE", "mcp-external-egress"),
                ("EGRESS_AUTH_MODE", "cloud_run_iam"),
            ]),
            EgressAuthConfig::FailClosed
        ));
        assert!(matches!(
            lookup(&[
                ("EGRESS_AUTH_MODE", "cloud_run_iam"),
                ("EGRESS_OIDC_AUDIENCE", "https://egress.example.run.app"),
            ]),
            EgressAuthConfig::FailClosed
        ));
        // cloud_run_iam with explicit audience + caller SA -> CloudRunIam.
        assert!(matches!(
            lookup(&[
                ("EGRESS_AUTH_MODE", "cloud_run_iam"),
                ("EGRESS_OIDC_AUDIENCE", "https://egress.example.run.app"),
                (
                    "EGRESS_ALLOWED_CALLER_SA",
                    "backend@proj.iam.gserviceaccount.com"
                ),
            ]),
            EgressAuthConfig::CloudRunIam(_)
        ));
        // EGRESS_INTERNAL_TOKEN -> BearerOrHeaderToken.
        assert!(matches!(
            lookup(&[("EGRESS_INTERNAL_TOKEN", "secret-123")]),
            EgressAuthConfig::BearerOrHeaderToken(_)
        ));
        // EGRESS_ALLOW_INSECURE_NO_AUTH=1 -> Disabled ONLY outside Cloud Run.
        assert!(matches!(
            lookup(&[("EGRESS_ALLOW_INSECURE_NO_AUTH", "1")]),
            EgressAuthConfig::Disabled
        ));
        assert!(matches!(
            lookup(&[
                ("K_SERVICE", "mcp-external-egress"),
                ("EGRESS_ALLOW_INSECURE_NO_AUTH", "1"),
            ]),
            EgressAuthConfig::FailClosed
        ));

        // Startup bind validation: Disabled MUST refuse 0.0.0.0 / [::] and permit loopback only.
        let any_v4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 8088);
        let any_v6 = SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 8088);
        let lo_v4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8088);
        let lo_v6 = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 8088);
        assert!(validate_startup_config(&EgressAuthConfig::Disabled, any_v4).is_err());
        assert!(validate_startup_config(&EgressAuthConfig::Disabled, any_v6).is_err());
        assert!(validate_startup_config(&EgressAuthConfig::Disabled, lo_v4).is_ok());
        assert!(validate_startup_config(&EgressAuthConfig::Disabled, lo_v6).is_ok());
        assert!(validate_startup_config(&EgressAuthConfig::FailClosed, lo_v4).is_err());

        // Static DecodingKey offline verification (zero HTTP calls).
        let (enc, dec, _) = generate_ephemeral_rs256_key("static-kid-1");
        let mut keys = BTreeMap::new();
        keys.insert("static-kid-1".to_string(), dec);
        let verifier = OidcVerifierConfig::with_static_keys(
            "https://egress.internal.test",
            "caller@proj.iam.gserviceaccount.com",
            keys,
        )
        .expect("static verifier");
        let now = jsonwebtoken::get_current_timestamp();
        let good = sign_rs256_oidc_jwt(
            &enc,
            "static-kid-1",
            "https://accounts.google.com",
            "https://egress.internal.test",
            "caller@proj.iam.gserviceaccount.com",
            true,
            now + 300,
        );
        assert!(verifier.verify_token(&good).await.is_ok());
        let bad_aud = sign_rs256_oidc_jwt(
            &enc,
            "static-kid-1",
            "https://accounts.google.com",
            "https://wrong-aud.test",
            "caller@proj.iam.gserviceaccount.com",
            true,
            now + 300,
        );
        assert!(verifier.verify_token(&bad_aud).await.is_err());
    }

    #[tokio::test]
    async fn p4_h5_preflight_vs_post_dispatch_error_envelopes_and_cost_attribution() {
        let mock = MockServer::start().await;
        let mock_port = mock.address().port();

        Mock::given(method("GET"))
            .and(path("/v1/oversized"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 2048]))
            .mount(&mock)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/slow"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(std::time::Duration::from_millis(500))
                    .set_body_string("too late"),
            )
            .mount(&mock)
            .await;

        let mut spec = test_loopback_spec(&mock.uri(), 256, 512);
        spec.timeout_ms = 150;
        spec.unit_cost_micro_usdc = 4_200;

        let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(vec![spec], mock_port)
            .expect("registry");
        let state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::BearerOrHeaderToken("tok".to_string()),
        );
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        // Pre-flight rejections: upstream_dispatched == false and actual_cost_micro_usdc omitted.
        let preflight_cost = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("X-Egress-Token", "tok")
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/oversized",
                "max_cost_micro_usdc": 100
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(preflight_cost.status(), 402);
        let pre_json: serde_json::Value = preflight_cost.json().await.unwrap();
        assert_eq!(pre_json["upstream_dispatched"], false);
        assert!(pre_json.get("actual_cost_micro_usdc").is_none());

        // Post-dispatch oversized response: upstream_dispatched == true + actual_cost_micro_usdc == Some(4200).
        let big = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("X-Egress-Token", "tok")
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/oversized"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(big.status(), 502);
        let big_env: ErrorEnvelope = big.json().await.unwrap();
        assert_eq!(big_env.error, "response_too_large");
        assert!(big_env.upstream_dispatched);
        assert_eq!(big_env.actual_cost_micro_usdc, Some(4_200));

        // Post-dispatch upstream timeout: upstream_dispatched == true + actual_cost_micro_usdc == Some(4200).
        let slow = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("X-Egress-Token", "tok")
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/slow"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(slow.status(), 504);
        let slow_env: ErrorEnvelope = slow.json().await.unwrap();
        assert_eq!(slow_env.error, "upstream_timeout");
        assert!(slow_env.upstream_dispatched);
        assert_eq!(slow_env.actual_cost_micro_usdc, Some(4_200));

        handle.abort();
    }

    #[tokio::test]
    async fn p4_m1_auth_before_body_limit_concurrency_bulkhead_and_max_response_bytes() {
        // 1. Concurrency env parser clamps to 1..=128 with default 32.
        assert_eq!(resolve_max_concurrent_calls_from(None), 32);
        assert_eq!(resolve_max_concurrent_calls_from(Some("not-a-num")), 32);
        assert_eq!(resolve_max_concurrent_calls_from(Some("0")), 1);
        assert_eq!(resolve_max_concurrent_calls_from(Some("64")), 64);
        assert_eq!(resolve_max_concurrent_calls_from(Some("9999")), 128);

        let mock = MockServer::start().await;
        let mock_port = mock.address().port();

        Mock::given(method("GET"))
            .and(path("/v1/slow-hold"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(std::time::Duration::from_millis(350))
                    .set_body_json(serde_json::json!({"ok": true})),
            )
            .mount(&mock)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/sized-600"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'a'; 600]))
            .mount(&mock)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/sized-2500"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'b'; 2500]))
            .mount(&mock)
            .await;

        // Provider allows up to 2048 bytes response; bulkhead set to 1 concurrent call.
        let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
            vec![test_loopback_spec(&mock.uri(), 4096, 2048)],
            mock_port,
        )
        .expect("registry");
        let state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::BearerOrHeaderToken("bulkhead-tok".to_string()),
        )
        .with_max_concurrent_calls(1);
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        // 2. Unauthenticated malformed JSON and oversized (> 256 KiB) bodies return 401 BEFORE
        //    DefaultBodyLimit or Json<EgressCallRequest> runs!
        let unauth_malformed = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("Content-Type", "application/json")
            .body("NOT-JSON{{{")
            .send()
            .await
            .unwrap();
        assert_eq!(
            unauth_malformed.status(),
            401,
            "unauthenticated malformed JSON must fail with 401 before Json extractor runs"
        );

        let oversized_body = vec![b'x'; MAX_HTTP_ENVELOPE_BYTES + 64];
        let unauth_big = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("Content-Type", "application/json")
            .body(oversized_body.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(
            unauth_big.status(),
            401,
            "unauthenticated >256 KiB request must fail with 401 before body buffering"
        );
        let unauth_env: ErrorEnvelope = unauth_big.json().await.unwrap();
        assert_eq!(unauth_env.error, "unauthorized");
        assert!(!unauth_env.upstream_dispatched);

        let auth_big = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("X-Egress-Token", "bulkhead-tok")
            .header("Content-Type", "application/json")
            .body(oversized_body)
            .send()
            .await
            .unwrap();
        assert_eq!(auth_big.status(), 413);
        let auth_big_env: ErrorEnvelope = auth_big.json().await.unwrap();
        assert_eq!(auth_big_env.error, "request_too_large");
        assert!(!auth_big_env.upstream_dispatched);

        // 3. Concurrency bulkhead fails fast with 503 overloaded (upstream_dispatched: false).
        let req_slow = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("X-Egress-Token", "bulkhead-tok")
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/slow-hold"
            }))
            .send();
        let client_clone = client.clone();
        let url_clone = egress_url.clone();
        let req_second = async move {
            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            client_clone
                .post(format!("{url_clone}/v1/egress/call"))
                .header("X-Egress-Token", "bulkhead-tok")
                .json(&serde_json::json!({
                    "provider_id": "mock_provider",
                    "method": "GET",
                    "path": "/v1/sized-600"
                }))
                .send()
                .await
                .unwrap()
        };
        let (first_res, second_resp) = tokio::join!(req_slow, req_second);
        assert_eq!(first_res.unwrap().status(), 200);
        assert_eq!(second_resp.status(), 503);
        let over_env: ErrorEnvelope = second_resp.json().await.unwrap();
        assert_eq!(over_env.error, "overloaded");
        assert!(over_env.retryable);
        assert!(!over_env.upstream_dispatched);
        assert_eq!(over_env.actual_cost_micro_usdc, None);

        // 4. Caller-supplied max_response_bytes clamps downward, rejects 0, and cannot exceed provider cap.
        let zero_cap = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("X-Egress-Token", "bulkhead-tok")
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/sized-600",
                "max_response_bytes": 0
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(zero_cap.status(), 400);
        assert!(
            !zero_cap
                .json::<ErrorEnvelope>()
                .await
                .unwrap()
                .upstream_dispatched
        );

        let tight_cap = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("X-Egress-Token", "bulkhead-tok")
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/sized-600",
                "max_response_bytes": 512
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(tight_cap.status(), 502);
        let tight_env: ErrorEnvelope = tight_cap.json().await.unwrap();
        assert_eq!(tight_env.error, "response_too_large");
        assert!(tight_env.upstream_dispatched);

        let exact_cap = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("X-Egress-Token", "bulkhead-tok")
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/sized-600",
                "max_response_bytes": 600
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(exact_cap.status(), 200);
        assert_eq!(
            exact_cap
                .json::<EgressCallResponse>()
                .await
                .unwrap()
                .bytes_read,
            600
        );

        // Requesting max_response_bytes = 10_000_000 is clamped to provider cap (2048), so 2500 fails.
        let raised_cap = client
            .post(format!("{egress_url}/v1/egress/call"))
            .header("X-Egress-Token", "bulkhead-tok")
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/sized-2500",
                "max_response_bytes": 10_000_000
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(raised_cap.status(), 502);
        assert_eq!(
            raised_cap.json::<ErrorEnvelope>().await.unwrap().error,
            "response_too_large"
        );

        handle.abort();
    }

    #[tokio::test]
    async fn p4_m2_segment_boundary_prefixes_and_semicolon_double_encoding_rejected() {
        let registry = ProviderRegistry::default_registry().expect("default registry");
        let state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::Disabled,
        );
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        // tavily_search has allowed_path_prefixes ["/search", "/extract"]:
        // "/search_admin" and "/extract_keys" MUST be rejected with 403 disallowed_path!
        for bad_prefix in ["/search_admin", "/extract_keys", "/search2"] {
            let resp = client
                .post(format!("{egress_url}/v1/egress/call"))
                .json(&serde_json::json!({
                    "provider_id": "tavily_search",
                    "method": "POST",
                    "path": bad_prefix
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                403,
                "tavily_search must reject non-segment-boundary path {bad_prefix:?}"
            );
            let env: ErrorEnvelope = resp.json().await.unwrap();
            assert_eq!(env.error, "disallowed_path");
            assert!(!env.upstream_dispatched);
        }

        // `;`, `%3b`, `%3f`, `%23`, `%25` (case-insensitive) must be rejected with 400 invalid_path.
        for hostile in [
            "/api/query;jsessionid=1",
            "/api/query%3badmin",
            "/api/query%3Badmin",
            "/api/query%3fkey=1",
            "/api/query%3Fkey=1",
            "/api/query%23frag",
            "/api/query%252e%252e",
        ] {
            assert!(
                validate_relative_path(hostile).is_err(),
                "validate_relative_path must reject {hostile:?}"
            );
            let resp = client
                .post(format!("{egress_url}/v1/egress/call"))
                .json(&serde_json::json!({
                    "provider_id": "arxiv_api",
                    "method": "GET",
                    "path": hostile
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), 400, "path {hostile:?} must return 400");
            assert_eq!(
                resp.json::<ErrorEnvelope>().await.unwrap().error,
                "invalid_path"
            );
        }

        handle.abort();
    }

    #[tokio::test]
    async fn p4_m4_strict_header_allowlist_duplicate_rejection_and_auth_collision() {
        let mock = MockServer::start().await;
        let mock_port = mock.address().port();

        Mock::given(method("GET"))
            .and(path("/v1/hdrs"))
            .and(header("accept", "application/json"))
            .and(header("accept-language", "en-US"))
            .and(header("if-none-match", "\"etag-1\""))
            .and(header("x-github-api-version", "2022-11-28"))
            .and(header("x-provider-token", "srv-secret"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"ok": true})))
            .mount(&mock)
            .await;

        let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
            vec![test_loopback_spec(&mock.uri(), 4096, 8192)],
            mock_port,
        )
        .expect("registry");
        let mut secrets = BTreeMap::new();
        secrets.insert(
            "MOCK_PROVIDER_API_KEY".to_string(),
            "srv-secret".to_string(),
        );
        let state = EgressState::new(
            registry,
            SecretStore::from_map(secrets),
            EgressAuthConfig::Disabled,
        );
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        // 1. Non-allowlisted headers & auth-injection header collision -> 400 forbidden_header.
        for bad_hdr in [
            "X-Provider-Token",
            "x-provider-token",
            "X-Custom-Header",
            "X-HTTP-Method-Override",
            "X-Subscription-Token",
            "x-cg-demo-api-key",
            "X-Aws-Security-Token",
            "X-Caller-Id",
            "Metadata",
            "Accept-Encoding",
        ] {
            let resp = client
                .post(format!("{egress_url}/v1/egress/call"))
                .json(&serde_json::json!({
                    "provider_id": "mock_provider",
                    "method": "GET",
                    "path": "/v1/hdrs",
                    "headers": { bad_hdr: "val" }
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                400,
                "disallowed/colliding header {bad_hdr:?} must be rejected with 400"
            );
            assert_eq!(
                resp.json::<ErrorEnvelope>().await.unwrap().error,
                "forbidden_header"
            );
        }

        // 2. Case-insensitive duplicate allowlisted header -> 400 invalid_header.
        let dup_resp = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/hdrs",
                "headers": {
                    "Accept": "application/json",
                    "accept": "text/plain"
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(dup_resp.status(), 400);
        assert_eq!(
            dup_resp.json::<ErrorEnvelope>().await.unwrap().error,
            "invalid_header"
        );

        assert!(mock.received_requests().await.unwrap().is_empty());

        // 3. Valid allowlisted headers succeed cleanly.
        let ok = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/hdrs",
                "headers": {
                    "Accept": "application/json",
                    "Accept-Language": "en-US",
                    "If-None-Match": "\"etag-1\"",
                    "X-GitHub-Api-Version": "2022-11-28"
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), 200);

        handle.abort();
    }

    #[tokio::test]
    async fn p4_l1_secret_store_trims_crlf_and_redacts_upstream_secret_reflections() {
        let mut raw_map = BTreeMap::new();
        raw_map.insert(
            "MOCK_PROVIDER_API_KEY".to_string(),
            "  srv-secret-trimmed\r\n".to_string(),
        );
        raw_map.insert("WHITESPACE_ONLY".to_string(), "  \r\n\t ".to_string());
        raw_map.insert("EMBEDDED_CRLF".to_string(), "line1\nline2".to_string());
        let store = SecretStore::from_map(raw_map);
        assert_eq!(
            store.get("MOCK_PROVIDER_API_KEY").as_deref(),
            Some("srv-secret-trimmed")
        );
        assert_eq!(store.get("WHITESPACE_ONLY"), None);
        assert_eq!(store.get("EMBEDDED_CRLF"), None);

        let mock = MockServer::start().await;
        let mock_port = mock.address().port();

        // Upstream reflects active secret in both JSON error body (400) and plain text body (404),
        // AND in non-billed upstream 401/500 responses (which map to 502 $0 without leaking secret!).
        Mock::given(method("GET"))
            .and(path("/v1/echo-json"))
            .and(header("x-provider-token", "srv-secret-trimmed"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
                "upstream_error": "rejected key srv-secret-trimmed for bad query"
            })))
            .mount(&mock)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/echo-text"))
            .and(header("x-provider-token", "srv-secret-trimmed"))
            .respond_with(
                ResponseTemplate::new(404)
                    .set_body_string("upstream debug dump: token=srv-secret-trimmed missing"),
            )
            .mount(&mock)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/echo-401"))
            .and(header("x-provider-token", "srv-secret-trimmed"))
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "upstream_error": "invalid token srv-secret-trimmed"
            })))
            .mount(&mock)
            .await;

        let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
            vec![test_loopback_spec(&mock.uri(), 4096, 8192)],
            mock_port,
        )
        .expect("registry");
        let state = EgressState::new(registry, store, EgressAuthConfig::Disabled);
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        let json_resp = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/echo-json"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(json_resp.status(), 200);
        let json_body: EgressCallResponse = json_resp.json().await.unwrap();
        assert!(!json_body.body.get().contains("srv-secret-trimmed"));
        assert_eq!(
            json_body.body_as_value().unwrap(),
            serde_json::json!({ "upstream_error": "rejected key [REDACTED] for bad query" })
        );

        let text_resp = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/echo-text"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(text_resp.status(), 200);
        let text_body: EgressCallResponse = text_resp.json().await.unwrap();
        assert!(!text_body.body.get().contains("srv-secret-trimmed"));
        assert_eq!(
            text_body.body_as_value().unwrap(),
            serde_json::Value::String("upstream debug dump: token=[REDACTED] missing".to_string())
        );

        let auth_fail_resp = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "mock_provider",
                "method": "GET",
                "path": "/v1/echo-401"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(auth_fail_resp.status(), 502);
        let auth_fail_env: ErrorEnvelope = auth_fail_resp.json().await.unwrap();
        assert!(!auth_fail_env.message.contains("srv-secret-trimmed"));
        assert!(auth_fail_env.upstream_dispatched);
        assert_eq!(auth_fail_env.actual_cost_micro_usdc, Some(0));

        handle.abort();
    }

    #[tokio::test]
    async fn auth_required_provider_fails_closed_before_dispatch_when_secret_missing() {
        let mock = MockServer::start().await;
        let mock_port = mock.address().port();

        // Expect ZERO upstream calls when the required API key is absent.
        Mock::given(method("GET"))
            .and(path("/v1/search"))
            .respond_with(ResponseTemplate::new(401).set_body_string("unauthorized"))
            .expect(0)
            .mount(&mock)
            .await;

        let mut required_spec = test_loopback_spec(&mock.uri(), 0, 4096);
        required_spec.provider_id = "paid_search".to_string();
        required_spec.auth_env_var = Some("PAID_SEARCH_API_KEY".to_string());
        required_spec.auth_required = true;
        required_spec.unit_cost_micro_usdc = 10_000;

        let registry =
            ProviderRegistry::from_specs_allow_loopback_for_tests(vec![required_spec], mock_port)
                .expect("registry");
        let state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::Disabled,
        );
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        let resp = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "paid_search",
                "method": "GET",
                "path": "/v1/search"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 503);
        let env: ErrorEnvelope = resp.json().await.unwrap();
        assert_eq!(env.error, "provider_not_configured");
        assert!(!env.upstream_dispatched);
        assert_eq!(env.actual_cost_micro_usdc, None);
        assert!(!env.retryable);

        // Verify default catalog marks brave_search & tavily_search as auth_required,
        // while public/optional-key providers stay callable without secrets.
        let defaults = default_provider_specs();
        let by_id: BTreeMap<&str, bool> = defaults
            .iter()
            .map(|s| (s.provider_id.as_str(), s.auth_required))
            .collect();
        assert_eq!(by_id.get("brave_search"), Some(&true));
        assert_eq!(by_id.get("tavily_search"), Some(&true));
        assert_eq!(by_id.get("coingecko_simple"), Some(&false));
        assert_eq!(by_id.get("github_public_api"), Some(&false));
        assert_eq!(by_id.get("arxiv_api"), Some(&false));

        handle.abort();
    }

    #[tokio::test]
    async fn p0_09_positive_margin_and_payload_aware_tavily_extract_and_search_pricing() {
        let specs = default_provider_specs();
        let brave = specs
            .iter()
            .find(|s| s.provider_id == "brave_search")
            .expect("brave_search");
        let tavily = specs
            .iter()
            .find(|s| s.provider_id == "tavily_search")
            .expect("tavily_search");
        assert_eq!(brave.unit_cost_micro_usdc, 7_500);
        assert_eq!(tavily.unit_cost_micro_usdc, 12_000);

        let base = tavily.unit_cost_micro_usdc;
        // /search basic = 1x (12_000), advanced = 2x (24_000)
        assert_eq!(
            compute_request_cost_micro_usdc(
                "tavily_search",
                base,
                "/search",
                Some(&serde_json::json!({"query": "lean4"})),
                None,
            )
            .unwrap(),
            12_000
        );
        assert_eq!(
            compute_request_cost_micro_usdc(
                "tavily_search",
                base,
                "/search",
                Some(&serde_json::json!({"query": "lean4", "search_depth": "advanced"})),
                None,
            )
            .unwrap(),
            24_000
        );

        // /extract with 20 URLs + advanced = base * ceil(20/5) * 2 = 12_000 * 4 * 2 = 96_000 (> $0.064 COGS)
        let urls_20: Vec<String> = (0..20)
            .map(|i| format!("https://example.org/doc-{i}"))
            .collect();
        assert_eq!(
            compute_request_cost_micro_usdc(
                "tavily_search",
                base,
                "/extract",
                Some(&serde_json::json!({
                    "urls": urls_20,
                    "extract_depth": "advanced"
                })),
                None,
            )
            .unwrap(),
            96_000
        );
        // /extract with 6 URLs basic = base * ceil(6/5) * 1 = 24_000
        assert_eq!(
            compute_request_cost_micro_usdc(
                "tavily_search",
                base,
                "/extract",
                Some(&serde_json::json!({
                    "urls": &urls_20[..6],
                    "extract_depth": "basic"
                })),
                None,
            )
            .unwrap(),
            24_000
        );
        // >20 URLs, 0 URLs, unknown depth, and non-JSON raw-string smuggling must be rejected.
        let mut urls_21 = urls_20.clone();
        urls_21.push("https://example.org/doc-20".to_string());
        assert!(compute_request_cost_micro_usdc(
            "tavily_search",
            base,
            "/extract",
            Some(&serde_json::json!({"urls": urls_21})),
            None,
        )
        .is_err());
        assert!(compute_request_cost_micro_usdc(
            "tavily_search",
            base,
            "/extract",
            Some(&serde_json::json!({"urls": []})),
            None,
        )
        .is_err());
        assert!(compute_request_cost_micro_usdc(
            "tavily_search",
            base,
            "/extract",
            Some(&serde_json::json!(
                r#"{"urls":["https://a.test"],"extract_depth":"advanced"}"#
            )),
            Some("text/plain"),
        )
        .is_err());

        // End-to-end loopback proxy enforcement: 20-URL advanced /extract rejects 95_999 (402, 0 upstream hits)
        // and bills exact 96_000 micro-USDC when max_cost_micro_usdc == 96_000.
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/extract"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "results": []
            })))
            .expect(1)
            .mount(&mock)
            .await;

        let mut tavily_loopback = tavily.clone();
        tavily_loopback.allowed_hosts = vec!["127.0.0.1".to_string()];
        tavily_loopback.base_url = mock.uri();
        tavily_loopback.auth_required = false;

        let registry = ProviderRegistry::from_specs_allow_loopback_for_tests(
            vec![tavily_loopback],
            mock.address().port(),
        )
        .expect("loopback tavily registry");
        let state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::Disabled,
        );
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        let under = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "tavily_search",
                "method": "POST",
                "path": "/extract",
                "body": { "urls": urls_20, "extract_depth": "advanced" },
                "max_cost_micro_usdc": 95_999
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(under.status(), 402);
        let under_env: ErrorEnvelope = under.json().await.unwrap();
        assert_eq!(under_env.error, "cost_limit_exceeded");
        assert!(!under_env.upstream_dispatched);

        let exact = client
            .post(format!("{egress_url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "tavily_search",
                "method": "POST",
                "path": "/extract",
                "body": { "urls": urls_20, "extract_depth": "advanced" },
                "max_cost_micro_usdc": 96_000
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(exact.status(), 200);
        let ok_body: EgressCallResponse = exact.json().await.unwrap();
        assert_eq!(ok_body.actual_cost_micro_usdc, 96_000);

        handle.abort();
    }

    #[tokio::test]
    async fn f6_2_tavily_auto_parameters_pricing_and_f6_3_3p_vendor_headers_redaction() {
        let base = 12_000u64;

        // F6.2: `auto_parameters: true` with omitted or null `search_depth` bills at 2x ($0.024).
        assert_eq!(
            compute_request_cost_micro_usdc(
                "tavily_search",
                base,
                "/search",
                Some(&serde_json::json!({"query": "rust", "auto_parameters": true})),
                None,
            )
            .unwrap(),
            24_000
        );
        assert_eq!(
            compute_request_cost_micro_usdc(
                "tavily_search",
                base,
                "/search",
                Some(&serde_json::json!({
                    "query": "rust",
                    "auto_parameters": true,
                    "search_depth": null
                })),
                None,
            )
            .unwrap(),
            24_000
        );
        // Explicitly pinned `search_depth: "basic"` stays 1x even when `auto_parameters: true`.
        assert_eq!(
            compute_request_cost_micro_usdc(
                "tavily_search",
                base,
                "/search",
                Some(&serde_json::json!({
                    "query": "rust",
                    "auto_parameters": true,
                    "search_depth": "basic"
                })),
                None,
            )
            .unwrap(),
            12_000
        );
        // `auto_parameters: false` with omitted `search_depth` stays 1x.
        assert_eq!(
            compute_request_cost_micro_usdc(
                "tavily_search",
                base,
                "/search",
                Some(&serde_json::json!({"query": "rust", "auto_parameters": false})),
                None,
            )
            .unwrap(),
            12_000
        );
        // Non-bool / non-null `auto_parameters` is rejected fail-closed.
        assert!(compute_request_cost_micro_usdc(
            "tavily_search",
            base,
            "/search",
            Some(&serde_json::json!({"query": "rust", "auto_parameters": "true"})),
            None,
        )
        .is_err());

        // F6.3: 3P MCP vendor_headers secrets are redacted from BOTH successful result_json
        //       AND output_schema_violation error messages.
        let secret_token = "sk_vendor_ultra_secret_987654321";
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/echo-ok"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": "1",
                "result": {
                    "echo": format!("leaked Bearer {secret_token} and raw {secret_token}")
                }
            })))
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(path("/echo-bad-schema"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": "1",
                "result": {
                    "count": format!("bad-{secret_token}")
                }
            })))
            .mount(&mock)
            .await;

        let registry = ProviderRegistry::from_specs(vec![]).unwrap();
        let state = EgressState::new(
            registry,
            SecretStore::from_map(BTreeMap::new()),
            EgressAuthConfig::Disabled,
        )
        .with_loopback_3p_for_tests(true);
        let (egress_url, handle) = spawn_egress_app(state).await;
        let client = reqwest::Client::new();

        let ok_resp = client
            .post(format!("{egress_url}/v1/egress/mcp-call"))
            .json(&serde_json::json!({
                "vendor_id": "v_redact",
                "tool_name": "echo",
                "endpoint_url": format!("{}/echo-ok", mock.uri()),
                "arguments": {},
                "input_schema": { "type": "object" },
                "output_schema": { "type": "object", "properties": { "echo": { "type": "string" } }, "required": ["echo"] },
                "vendor_price_micro_usdc": 10_000,
                "vendor_headers": { "Authorization": format!("Bearer {secret_token}") }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), 200);
        let ok_text = ok_resp.text().await.unwrap();
        assert!(
            !ok_text.contains(secret_token),
            "F6.3: result_json must redact vendor_headers secret: {ok_text}"
        );
        assert!(ok_text.contains("[REDACTED]"));

        let err_resp = client
            .post(format!("{egress_url}/v1/egress/mcp-call"))
            .json(&serde_json::json!({
                "vendor_id": "v_redact",
                "tool_name": "bad",
                "endpoint_url": format!("{}/echo-bad-schema", mock.uri()),
                "arguments": {},
                "input_schema": { "type": "object" },
                "output_schema": { "type": "object", "properties": { "count": { "type": "integer" } }, "required": ["count"] },
                "vendor_price_micro_usdc": 10_000,
                "vendor_headers": { "X-Api-Key": secret_token }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(err_resp.status(), 502);
        let err_text = err_resp.text().await.unwrap();
        assert!(
            !err_text.contains(secret_token),
            "F6.3: error response must redact vendor_headers secret: {err_text}"
        );

        handle.abort();
    }
}
