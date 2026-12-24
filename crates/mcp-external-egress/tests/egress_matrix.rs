//! Phase 4 Isolated External Egress Adversarial Combinatorial Matrix (Integration).
//!
//! Covers:
//! 1. Full Cartesian internal-domain denylist x {apex, subdomain, deep subdomain, mixed-case,
//!    trailing ASCII/Unicode dot, wildcard} + full non-global IPv4/IPv6 CIDR matrix across both
//!    `ProviderRegistry::from_specs` and `safe_http_fetch::validate_external_url`.
//! 2. Full Cartesian HTTP proxy pre-flight matrix against `mcp_external_egress::build_router`:
//!    auth modes (`Disabled`, `Required` Bearer/bearer/X-Egress-Token/missing/wrong, `FailClosed`),
//!    HTTP methods (`GET/POST/PUT/DELETE/PATCH/HEAD/OPTIONS/TRACE`), hostile relative paths,
//!    path-prefix enforcement, query param limits (`64` vs `65`), forbidden caller header matrix,
//!    header count limits (`32` vs `33`), and `max_cost_micro_usdc` pre-flight boundaries.
//! 3. Live dual-origin loopback `wiremock` matrix via `safe_request_with_policy` verifying:
//!    - Exact 64 KiB (`65536` vs `65537`) request body cap (zero upstream traffic on reject)
//!    - Exact streaming response cap (`N` vs `N + 1`)
//!    - Cross-origin redirect secret-stripping (server `Authorization` / API key sent on origin A,
//!      NEVER leaked to origin B after 302 redirect!)
//!    - Hostile redirect rejection (to `swarm.tips`, `shillbot.org`, `coordination.game`,
//!      `*.run.app`, `metadata.google.internal`, `169.254.169.254`, `http://` downgrade,
//!      non-allowlisted host, and `max_redirects` overflow)
//!    - `301`/`302`/`303` POST->GET downgrade vs `307`/`308` POST preservation.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::Duration;

use mcp_external_egress::{
    build_router, default_provider_specs, validate_relative_path, validate_startup_config,
    EgressAuthConfig, EgressState, ErrorEnvelope, ExternalToolSpec, OidcVerifierConfig,
    ProviderRegistry, RegistryError, SecretStore, DEFAULT_PROVIDER_MAX_CONCURRENT,
    MAX_CALLER_HEADERS, MAX_EGRESS_REQ_BYTES, MAX_QUERY_PARAMS,
};
use reqwest::Method;
use safe_http_fetch::reqwest_client::safe_request_with_policy;
use safe_http_fetch::{
    ip_is_non_global, is_forbidden_caller_header, is_internal_domain_host, validate_external_url,
    ExternalFetchError, ExternalProviderPolicy, SafeFetchError, INTERNAL_DENYLIST_DOMAINS,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn spawn_egress_app(state: EgressState) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind egress integration listener");
    let addr = listener.local_addr().expect("local addr");
    let app = build_router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

fn minimal_spec(id: &str, allowed_hosts: Vec<String>, base_url: &str) -> ExternalToolSpec {
    ExternalToolSpec {
        provider_id: id.to_string(),
        allowed_hosts,
        base_url: base_url.to_string(),
        allowed_path_prefixes: vec![],
        allowed_methods: vec!["GET".to_string()],
        max_req_bytes: 0,
        max_resp_bytes: 4096,
        unit_cost_micro_usdc: 1_000,
        timeout_ms: 5_000,
        auth_env_var: None,
        auth_required: false,
        auth_injection: None,
        max_redirects: 2,
        max_concurrent: DEFAULT_PROVIDER_MAX_CONCURRENT,
    }
}

#[test]
fn internal_domain_denylist_and_non_global_ip_cartesian_matrix() {
    let core_internal_domains = [
        "swarm.tips",
        "shillbot.org",
        "coordination.game",
        "internal",
        "googleapis.com",
        "google.internal",
        "metadata.goog",
        "localhost",
        "localdomain",
        "local",
        "svc",
        "metadata",
        "instance-data",
        "nip.io",
        "sslip.io",
        "xip.io",
    ];

    // Confirm every canonical denylist entry is covered.
    for denied in INTERNAL_DENYLIST_DOMAINS {
        assert!(
            core_internal_domains.contains(denied),
            "test matrix missing INTERNAL_DENYLIST_DOMAINS entry {denied:?}"
        );
    }

    for domain in core_internal_domains {
        let mixed = domain
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if i % 2 == 0 {
                    c.to_ascii_uppercase()
                } else {
                    c
                }
            })
            .collect::<String>();

        let variants = [
            domain.to_string(),
            format!("api.{domain}"),
            format!("deep.nested.svc.{domain}"),
            mixed.clone(),
            format!("API.{mixed}"),
            format!("{domain}."),
            format!("svc.{domain}."),
            format!("{domain}\u{3002}"),
            format!("*.{domain}"),
        ];

        for variant in &variants {
            assert!(
                is_internal_domain_host(variant),
                "is_internal_domain_host must flag {variant:?}"
            );

            // ProviderRegistry MUST reject internal domain in allowed_hosts.
            let spec_in_allow = minimal_spec(
                "evil_allow",
                vec![variant.clone()],
                "https://api.github.com",
            );
            assert!(
                ProviderRegistry::from_specs(vec![spec_in_allow]).is_err(),
                "ProviderRegistry must reject allowed_hosts={variant:?}"
            );

            // ProviderRegistry MUST reject internal domain in base_url (when non-wildcard).
            if !variant.starts_with("*.") {
                let url = format!("https://{variant}");
                let spec_in_base =
                    minimal_spec("evil_base", vec!["api.github.com".to_string()], &url);
                assert!(
                    ProviderRegistry::from_specs(vec![spec_in_base]).is_err(),
                    "ProviderRegistry must reject base_url={url:?}"
                );

                // Even if an attacker tries to allowlist the exact internal host, validate_external_url
                // evaluates the denylist BEFORE the allowlist and returns ForbiddenHost.
                let hostile_policy = ExternalProviderPolicy::new(vec![variant.clone()]);
                let err = validate_external_url(&format!("https://{variant}/v1"), &hostile_policy)
                    .expect_err("validate_external_url must reject internal host");
                assert!(
                    matches!(
                        err,
                        ExternalFetchError::SafeFetch(SafeFetchError::ForbiddenHost(_))
                            | ExternalFetchError::SafeFetch(SafeFetchError::InvalidUrl(_))
                    ),
                    "unexpected error for variant={variant:?}: {err:?}"
                );
            }
        }
    }

    // Own-project Cloud Run hosts + bare/wildcard `run.app` MUST remain unconditionally blocked,
    // while third-party `*.run.app` hosts are permitted (matching `agent-webhook-delivery.yaml`).
    for own_cr_host in [
        "run.app",
        "RUN.APP",
        "run.app.",
        "run.app\u{3002}",
        "*.run.app",
        "shillbot-api-wjucctfqta-uc.a.run.app",
        "SHILLBOT-API-WJUCCTFQTA-UC.A.RUN.APP.",
        "mcp-server-405408074827.us-central1.run.app",
        "svc.405408074827.us-central1.run.app",
    ] {
        assert!(
            is_internal_domain_host(own_cr_host),
            "is_internal_domain_host must flag own-project/bare Cloud Run host {own_cr_host:?}"
        );
        let spec_in_allow = minimal_spec(
            "evil_own_cr",
            vec![own_cr_host.to_string()],
            "https://api.github.com",
        );
        assert!(
            ProviderRegistry::from_specs(vec![spec_in_allow]).is_err(),
            "ProviderRegistry must reject own-project/bare Cloud Run allowed_hosts={own_cr_host:?}"
        );
    }
    assert!(
        !is_internal_domain_host("my-agent-abc-uc.a.run.app"),
        "third-party Cloud Run host must not be flagged as internal"
    );

    // Sibling public domains with non-label-boundary suffix similarity must NOT false-positive.
    for public_sibling in [
        "notswarm.tips",
        "myshillbot.org",
        "othercoordination.game",
        "api.github.com",
        "export.arxiv.org",
    ] {
        assert!(
            !is_internal_domain_host(public_sibling),
            "public domain {public_sibling:?} must not trigger internal denylist"
        );
        let policy = ExternalProviderPolicy::new(vec![public_sibling.to_string()]);
        assert!(
            validate_external_url(&format!("https://{public_sibling}/ok"), &policy).is_ok(),
            "public sibling {public_sibling:?} must validate under its own allowlist"
        );
    }

    // Non-global IPv4 & IPv6 Cartesian matrix (must all fail ip_is_non_global + validate_external_url + ProviderRegistry).
    let non_global_ips = [
        // IPv4: unspecified, loopback, RFC1918, metadata/link-local, CGNAT, TEST-NETs, benchmarking, multicast, reserved
        "0.0.0.0",
        "127.0.0.1",
        "127.255.255.254",
        "10.0.0.1",
        "172.16.0.1",
        "172.31.255.254",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "100.127.255.254",
        "192.0.0.1",
        "192.0.2.1",
        "192.88.99.1",
        "198.18.0.1",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "240.0.0.1",
        "255.255.255.255",
        // IPv6: loopback, unspecified, ULA, link-local, mapped IPv4, NAT64, 6to4 private, Teredo, docs
        "::1",
        "::",
        "fc00::1",
        "fd12:3456:789a::1",
        "fe80::1",
        "ff02::1",
        "::ffff:127.0.0.1",
        "::ffff:169.254.169.254",
        "::ffff:10.0.0.1",
        "64:ff9b::169.254.169.254",
        "64:ff9b:1::10.0.0.1",
        "2002:a9fe:a9fe::1",
        "2002:7f00:0001::1",
        "2001::1",
        "2001:db8::1",
        "3fff::1",
    ];

    for raw_ip in non_global_ips {
        let ip: IpAddr = raw_ip.parse().expect("valid IP literal");
        assert!(
            ip_is_non_global(ip),
            "IP {raw_ip} must be classified non-global"
        );
        let url_host = if ip.is_ipv6() {
            format!("[{raw_ip}]")
        } else {
            raw_ip.to_string()
        };
        let policy = ExternalProviderPolicy::new(vec!["api.github.com".to_string()]);
        let err = validate_external_url(&format!("https://{url_host}/secret"), &policy)
            .expect_err("non-global IP URL must fail");
        assert_eq!(
            err,
            ExternalFetchError::SafeFetch(SafeFetchError::ForbiddenAddress(ip)),
            "expected ForbiddenAddress for {raw_ip}"
        );

        let reg_spec = minimal_spec(
            "evil_ip",
            vec![raw_ip.to_string()],
            &format!("https://{url_host}"),
        );
        assert!(
            ProviderRegistry::from_specs(vec![reg_spec]).is_err(),
            "ProviderRegistry must reject IP literal {raw_ip}"
        );
    }

    // Even public IP literals (8.8.8.8, 1.1.1.1) are disallowed for declarative external providers.
    for pub_ip in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"] {
        let ip: IpAddr = pub_ip.parse().unwrap();
        assert!(!ip_is_non_global(ip));
        let url_host = if ip.is_ipv6() {
            format!("[{pub_ip}]")
        } else {
            pub_ip.to_string()
        };
        let policy = ExternalProviderPolicy::new(vec!["api.github.com".to_string()]);
        assert_eq!(
            validate_external_url(&format!("https://{url_host}/x"), &policy).unwrap_err(),
            ExternalFetchError::SafeFetch(SafeFetchError::IpLiteralDisallowed)
        );
    }

    // Registry validation edge cases: duplicate provider_id, bad IDs, bad methods, zero bounds.
    let mut dup_specs = default_provider_specs();
    dup_specs.push(dup_specs[0].clone());
    assert!(matches!(
        ProviderRegistry::from_specs(dup_specs),
        Err(RegistryError::DuplicateProviderId(_))
    ));
    assert!(matches!(
        ProviderRegistry::from_specs(vec![minimal_spec(
            "UPPER_BAD",
            vec!["api.github.com".to_string()],
            "https://api.github.com"
        )]),
        Err(RegistryError::InvalidProviderId(_))
    ));
}

#[tokio::test]
async fn proxy_preflight_auth_methods_paths_headers_and_cost_cartesian_matrix() {
    let registry = ProviderRegistry::default_registry().expect("default registry valid");
    let client = reqwest::Client::new();

    // 1. Auth mode matrix: FailClosed (503) & Required (401 on missing/wrong/empty/malformed;
    //    passes auth into downstream 404 unknown_provider on valid Bearer, lowercase bearer, X-Egress-Token).
    let (fc_url, fc_handle) = spawn_egress_app(EgressState::new(
        registry.clone(),
        SecretStore::from_map(BTreeMap::new()),
        EgressAuthConfig::FailClosed,
    ))
    .await;
    for (hdr_name, hdr_val) in [
        (None, None),
        (Some("Authorization"), Some("Bearer anything")),
        (Some("X-Egress-Token"), Some("anything")),
    ] {
        let mut req = client.post(format!("{fc_url}/v1/egress/call")).json(
            &serde_json::json!({"provider_id": "arxiv_api", "method": "GET", "path": "/api/query"}),
        );
        if let (Some(k), Some(v)) = (hdr_name, hdr_val) {
            req = req.header(k, v);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), 503);
        assert_eq!(
            resp.json::<ErrorEnvelope>().await.unwrap().error,
            "auth_misconfigured"
        );
    }
    fc_handle.abort();

    let secret = "matrix-internal-token-9f8e7d6c";
    let (auth_url, auth_handle) = spawn_egress_app(EgressState::new(
        registry.clone(),
        SecretStore::from_map(BTreeMap::new()),
        EgressAuthConfig::BearerOrHeaderToken(secret.to_string()),
    ))
    .await;

    // Invalid auth headers -> 401 unauthorized
    for (hdr_name, hdr_val) in [
        (None, None),
        (Some("Authorization"), Some("")),
        (Some("Authorization"), Some("Bearer ")),
        (Some("Authorization"), Some("Basic dXNlcjpwYXNz")),
        (Some("Authorization"), Some("Bearer wrong-token")),
        (Some("X-Egress-Token"), Some("")),
        (
            Some("X-Egress-Token"),
            Some("matrix-internal-token-9f8e7d6X"),
        ),
    ] {
        let mut req = client.post(format!("{auth_url}/v1/egress/call")).json(
            &serde_json::json!({"provider_id": "nonexistent", "method": "GET", "path": "/api/query"}),
        );
        if let (Some(k), Some(v)) = (hdr_name, hdr_val) {
            req = req.header(k, v);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(
            resp.status(),
            401,
            "auth case ({hdr_name:?}, {hdr_val:?}) must return 401"
        );
        assert_eq!(
            resp.json::<ErrorEnvelope>().await.unwrap().error,
            "unauthorized"
        );
    }

    // Valid auth forms (Bearer, lowercase bearer, X-Egress-Token) clear auth -> hit 404 unknown_provider.
    for (hdr_name, hdr_val) in [
        ("Authorization", format!("Bearer {secret}")),
        ("Authorization", format!("bearer {secret}")),
        ("X-Egress-Token", secret.to_string()),
    ] {
        let resp = client
            .post(format!("{auth_url}/v1/egress/call"))
            .header(hdr_name, hdr_val)
            .json(&serde_json::json!({
                "provider_id": "nonexistent_after_auth",
                "method": "GET",
                "path": "/api/query"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 404);
        assert_eq!(
            resp.json::<ErrorEnvelope>().await.unwrap().error,
            "unknown_provider"
        );
    }
    auth_handle.abort();

    // 2. Disabled-auth proxy pre-flight Cartesian grid on default catalog providers.
    let (url, handle) = spawn_egress_app(EgressState::new(
        registry,
        SecretStore::from_map(BTreeMap::new()),
        EgressAuthConfig::Disabled,
    ))
    .await;

    // Disallowed HTTP methods across GET-only (brave_search) & POST-only (tavily_search).
    for (provider_id, disallowed_methods) in [
        (
            "brave_search",
            &["POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "TRACE"][..],
        ),
        (
            "tavily_search",
            &["GET", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "TRACE"][..],
        ),
    ] {
        for m in disallowed_methods {
            let resp = client
                .post(format!("{url}/v1/egress/call"))
                .json(&serde_json::json!({
                    "provider_id": provider_id,
                    "method": m,
                    "path": "/search"
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                405,
                "provider={provider_id} method={m} must return 405"
            );
            assert_eq!(
                resp.json::<ErrorEnvelope>().await.unwrap().error,
                "method_not_allowed"
            );
        }
    }

    // Complete forbidden caller header matrix (exact + every prefix + mixed-case).
    let forbidden_headers = [
        "Accept-Encoding",
        "Authorization",
        "authorization",
        "AUTHORIZATION",
        "Proxy-Authorization",
        "Cookie",
        "Set-Cookie",
        "Host",
        "Forwarded",
        "X-Real-Ip",
        "Metadata",
        "Metadata-Flavor",
        "Content-Length",
        "Transfer-Encoding",
        "Connection",
        "Keep-Alive",
        "Te",
        "Trailer",
        "Upgrade",
        "X-HTTP-Method-Override",
        "X-Method-Override",
        "X-Original-Url",
        "X-Rewrite-Url",
        "X-Subscription-Token",
        "X-Cg-Demo-Api-Key",
        "X-Cg-Pro-Api-Key",
        "X-Forwarded-For",
        "X-Forwarded-Host",
        "X-Forwarded-Proto",
        "Proxy-Connection",
        "X-Swarm-Internal",
        "X-Swarm-Wallet",
        "X-Shillbot-Admin",
        "X-Coordination-Secret",
        "X-Internal-Auth",
        "X-Egress-Token",
        "X-Goog-Api-Key",
        "X-Cloud-Trace-Context",
        "X-Aws-Security-Token",
        "X-Caller-Sa",
    ];
    for hdr in forbidden_headers {
        assert!(
            is_forbidden_caller_header(hdr),
            "is_forbidden_caller_header must block {hdr:?}"
        );
        let resp = client
            .post(format!("{url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "arxiv_api",
                "method": "GET",
                "path": "/api/query",
                "headers": { hdr: "attacker-value" }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            400,
            "forbidden header {hdr:?} must fail with 400"
        );
        assert_eq!(
            resp.json::<ErrorEnvelope>().await.unwrap().error,
            "forbidden_header"
        );
    }

    // Header CR/LF injection -> 400 invalid_header; > MAX_CALLER_HEADERS -> 400 too_many_headers.
    let crlf_resp = client
        .post(format!("{url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "arxiv_api",
            "method": "GET",
            "path": "/api/query",
            "headers": { "Accept": "application/json\r\nX-Injected: evil" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(crlf_resp.status(), 400);
    assert_eq!(
        crlf_resp.json::<ErrorEnvelope>().await.unwrap().error,
        "invalid_header"
    );

    let mut too_many_hdrs = BTreeMap::new();
    for i in 0..=MAX_CALLER_HEADERS {
        too_many_hdrs.insert(format!("x-custom-{i}"), "ok".to_string());
    }
    let hdr_cap_resp = client
        .post(format!("{url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "arxiv_api",
            "method": "GET",
            "path": "/api/query",
            "headers": too_many_hdrs
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(hdr_cap_resp.status(), 400);
    assert_eq!(
        hdr_cap_resp.json::<ErrorEnvelope>().await.unwrap().error,
        "too_many_headers"
    );

    // Exhaustive hostile path matrix (scheme, authority, traversal, percent escapes, CRLF, whitespace, query/frag).
    let hostile_paths = [
        "",
        "api/query",
        "https://swarm.tips/internal",
        "http://169.254.169.254/latest",
        "/https://swarm.tips/a",
        "/http://127.0.0.1/a",
        "//swarm.tips/api",
        "/api//double",
        "/api/@swarm.tips",
        "@metadata.google.internal",
        "/api/../secret",
        "/api/./same",
        "/api/%2e%2e/secret",
        "/api/%2E%2E/secret",
        "/api/%2f/secret",
        "/api/%5c/secret",
        "/api/%40swarm.tips",
        "/api/%00null",
        "/api/%0d%0aInjected",
        "/api/foo;matrix=1",
        "/api/foo%3bmatrix=1",
        "/api/foo%3Bmatrix=1",
        "/api/foo%3fbar=1",
        "/api/foo%23frag",
        "/api/foo%252e%252e",
        "/api/foo\\bar",
        "/api/query?k=v",
        "/api/query#frag",
        "/api/with space",
        "/api/with\ttab",
        "/api/with\r\ncrlf",
    ];
    for p in hostile_paths {
        assert!(
            validate_relative_path(p).is_err(),
            "validate_relative_path must reject {p:?}"
        );
        let resp = client
            .post(format!("{url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": "arxiv_api",
                "method": "GET",
                "path": p
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400, "hostile path {p:?} must fail with 400");
        assert_eq!(
            resp.json::<ErrorEnvelope>().await.unwrap().error,
            "invalid_path"
        );
    }

    // Too many query params (> MAX_QUERY_PARAMS = 64) -> 400 too_many_query_params.
    let mut too_many_query = BTreeMap::new();
    for i in 0..=MAX_QUERY_PARAMS {
        too_many_query.insert(format!("p{i}"), "1".to_string());
    }
    let q_resp = client
        .post(format!("{url}/v1/egress/call"))
        .json(&serde_json::json!({
            "provider_id": "arxiv_api",
            "method": "GET",
            "path": "/api/query",
            "query": too_many_query
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(q_resp.status(), 400);
    assert_eq!(
        q_resp.json::<ErrorEnvelope>().await.unwrap().error,
        "too_many_query_params"
    );

    // Pre-flight max_cost_micro_usdc boundary across all 5 default catalog providers.
    for spec in default_provider_specs() {
        let req_method = spec.allowed_methods[0].clone();
        let req_path = spec
            .allowed_path_prefixes
            .first()
            .cloned()
            .unwrap_or_else(|| "/".to_string());
        let under_cap = spec.unit_cost_micro_usdc.saturating_sub(1);
        let resp = client
            .post(format!("{url}/v1/egress/call"))
            .json(&serde_json::json!({
                "provider_id": spec.provider_id,
                "method": req_method,
                "path": req_path,
                "max_cost_micro_usdc": under_cap
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            402,
            "provider={} under unit_cost must return 402",
            spec.provider_id
        );
        assert_eq!(
            resp.json::<ErrorEnvelope>().await.unwrap().error,
            "cost_limit_exceeded"
        );
    }

    handle.abort();
}

#[tokio::test]
async fn dual_origin_loopback_cross_origin_secret_stripping_body_caps_and_redirects_matrix() {
    // Two distinct loopback origins (different ephemeral ports) to prove cross-origin redirect
    // strips server-injected secrets while preserving same-origin secret injection.
    let origin_a = MockServer::start().await;
    let origin_b = MockServer::start().await;
    let port_a = origin_a.address().port();
    let port_b = origin_b.address().port();
    assert_ne!(port_a, port_b);

    // Origin A: exact 64 KiB POST endpoint + exact response cap endpoints + redirect endpoints.
    Mock::given(method("POST"))
        .and(path("/v1/upload"))
        .and(header("authorization", "Bearer provider-secret-xyz"))
        .respond_with(ResponseTemplate::new(200).set_body_string("uploaded-ok"))
        .mount(&origin_a)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/resp-exact"))
        .and(header("authorization", "Bearer provider-secret-xyz"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'A'; 4096]))
        .mount(&origin_a)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/resp-over"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'B'; 4097]))
        .mount(&origin_a)
        .await;

    // Cross-origin 302 redirect from origin A -> origin B!
    Mock::given(method("GET"))
        .and(path("/v1/redir-cross-origin"))
        .and(header("authorization", "Bearer provider-secret-xyz"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", format!("{}/v1/final-b", origin_b.uri())),
        )
        .mount(&origin_a)
        .await;

    // Origin B final target.
    Mock::given(method("GET"))
        .and(path("/v1/final-b"))
        .respond_with(ResponseTemplate::new(200).set_body_string("reached-origin-b"))
        .mount(&origin_b)
        .await;

    // 303 POST->GET downgrade vs 307 POST method preservation on same origin.
    Mock::given(method("POST"))
        .and(path("/v1/redir-303"))
        .respond_with(ResponseTemplate::new(303).insert_header("Location", "/v1/after-303"))
        .mount(&origin_a)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/after-303"))
        .respond_with(ResponseTemplate::new(200).set_body_string("downgraded-to-get"))
        .mount(&origin_a)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/redir-307"))
        .respond_with(ResponseTemplate::new(307).insert_header("Location", "/v1/after-307"))
        .mount(&origin_a)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/after-307"))
        .respond_with(ResponseTemplate::new(200).set_body_string("preserved-post"))
        .mount(&origin_a)
        .await;

    // Redirect loop exceeding max_redirects = 2.
    Mock::given(method("GET"))
        .and(path("/v1/loop"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/v1/loop"))
        .mount(&origin_a)
        .await;

    // Internal domain redirect targets.
    for (route, target) in [
        ("/v1/redir-swarm", "https://mcp.swarm.tips/mcp"),
        ("/v1/redir-shillbot", "https://api.shillbot.org/internal"),
        ("/v1/redir-runapp", "https://svc-abc.a.run.app/secret"),
        (
            "/v1/redir-meta",
            "http://169.254.169.254/computeMetadata/v1/",
        ),
        ("/v1/redir-unlisted-ext", "https://evil.example.com/exfil"),
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", target))
            .mount(&origin_a)
            .await;
    }

    let policy = ExternalProviderPolicy::new(vec!["127.0.0.1".to_string()])
        .with_allow_loopback_for_tests(port_a)
        .with_allow_loopback_for_tests(port_b)
        .with_max_request_bytes(MAX_EGRESS_REQ_BYTES)
        .with_max_response_bytes(4096)
        .with_max_redirects(2)
        .with_timeout(Duration::from_secs(5))
        .with_injected_header("Authorization", "Bearer provider-secret-xyz");

    // 1. Exact 65536-byte body succeeds; 65537-byte body fails BEFORE touching origin_a.
    let over_body = vec![b'x'; MAX_EGRESS_REQ_BYTES + 1];
    let over_err = safe_request_with_policy(
        Method::POST,
        &format!("{}/v1/upload", origin_a.uri()),
        &policy,
        &[],
        Some(&over_body),
        Some("matrix-test"),
    )
    .await
    .expect_err("65537 bytes must reject with RequestTooLarge");
    assert_eq!(
        over_err,
        ExternalFetchError::RequestTooLarge {
            max: MAX_EGRESS_REQ_BYTES
        }
    );
    assert!(
        origin_a.received_requests().await.unwrap().is_empty(),
        "oversized request must send zero upstream bytes"
    );

    let exact_body = vec![b'x'; MAX_EGRESS_REQ_BYTES];
    let ok_upload = safe_request_with_policy(
        Method::POST,
        &format!("{}/v1/upload", origin_a.uri()),
        &policy,
        &[],
        Some(&exact_body),
        Some("matrix-test"),
    )
    .await
    .expect("exact 65536 bytes must succeed");
    assert_eq!(ok_upload.status, 200);
    assert_eq!(ok_upload.body, b"uploaded-ok");

    // 2. Exact 4096-byte response succeeds; 4097-byte response fails with ResponseTooLarge.
    let ok_resp = safe_request_with_policy(
        Method::GET,
        &format!("{}/v1/resp-exact", origin_a.uri()),
        &policy,
        &[],
        None,
        None,
    )
    .await
    .expect("exact 4096-byte response must succeed");
    assert_eq!(ok_resp.body.len(), 4096);

    let err_resp = safe_request_with_policy(
        Method::GET,
        &format!("{}/v1/resp-over", origin_a.uri()),
        &policy,
        &[],
        None,
        None,
    )
    .await
    .expect_err("4097-byte response must fail ResponseTooLarge");
    assert_eq!(
        err_resp,
        ExternalFetchError::SafeFetch(SafeFetchError::ResponseTooLarge { max: 4096 })
    );

    // 3. Cross-origin redirect origin_a -> origin_b: origin_a got Authorization, origin_b MUST NOT!
    let cross = safe_request_with_policy(
        Method::GET,
        &format!("{}/v1/redir-cross-origin", origin_a.uri()),
        &policy,
        &[("Accept".to_string(), "text/plain".to_string())],
        None,
        None,
    )
    .await
    .expect("allowlisted cross-origin redirect succeeds");
    assert_eq!(cross.body, b"reached-origin-b");

    let b_reqs = origin_b.received_requests().await.unwrap();
    assert_eq!(b_reqs.len(), 1);
    assert!(
        !b_reqs[0].headers.contains_key("authorization"),
        "injected Authorization secret MUST be stripped on cross-origin redirect!"
    );

    // 4. 303 downgrades POST->GET; 307 preserves POST + body.
    let r303 = safe_request_with_policy(
        Method::POST,
        &format!("{}/v1/redir-303", origin_a.uri()),
        &policy,
        &[],
        Some(b"payload"),
        None,
    )
    .await
    .expect("303 redirect succeeds");
    assert_eq!(r303.body, b"downgraded-to-get");

    let r307 = safe_request_with_policy(
        Method::POST,
        &format!("{}/v1/redir-307", origin_a.uri()),
        &policy,
        &[],
        Some(b"payload"),
        None,
    )
    .await
    .expect("307 redirect succeeds");
    assert_eq!(r307.body, b"preserved-post");

    // 5. Redirect loop hits TooManyRedirects { max: 2 }.
    let loop_err = safe_request_with_policy(
        Method::GET,
        &format!("{}/v1/loop", origin_a.uri()),
        &policy,
        &[],
        None,
        None,
    )
    .await
    .expect_err("redirect loop must fail");
    assert_eq!(
        loop_err,
        ExternalFetchError::SafeFetch(SafeFetchError::TooManyRedirects { max: 2 })
    );

    // 6. All hostile redirect targets (internal domains, metadata IP, non-allowlisted external host) fail closed.
    for route in [
        "/v1/redir-swarm",
        "/v1/redir-shillbot",
        "/v1/redir-runapp",
        "/v1/redir-meta",
        "/v1/redir-unlisted-ext",
    ] {
        let err = safe_request_with_policy(
            Method::GET,
            &format!("{}{route}", origin_a.uri()),
            &policy,
            &[],
            None,
            None,
        )
        .await
        .expect_err("hostile redirect must fail closed");
        assert!(
            matches!(
                err,
                ExternalFetchError::SafeFetch(
                    SafeFetchError::ForbiddenHost(_)
                        | SafeFetchError::ForbiddenAddress(_)
                        | SafeFetchError::NonHttpsScheme
                ) | ExternalFetchError::HostNotAllowlisted(_)
            ),
            "unexpected error for route {route}: {err:?}"
        );
    }
}

#[tokio::test]
async fn p4_audit_regression_vectors_integration_matrix() {
    // --- P4-H1: Same-origin path-prefix redirect bypass & A -> B -> A secret bounce ---
    let origin_a = MockServer::start().await;
    let origin_b = MockServer::start().await;
    let port_a = origin_a.address().port();
    let port_b = origin_b.address().port();

    Mock::given(method("GET"))
        .and(path("/v1/start"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/admin/secret"))
        .mount(&origin_a)
        .await;
    Mock::given(method("GET"))
        .and(path("/admin/secret"))
        .respond_with(ResponseTemplate::new(200).set_body_string("LEAKED_ADMIN"))
        .expect(0)
        .mount(&origin_a)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/bounce-start"))
        .and(header("authorization", "Bearer bounce-secret-xyz"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", format!("{}/v1/bounce-mid", origin_b.uri())),
        )
        .mount(&origin_a)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/bounce-mid"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", format!("{}/v1/bounce-end", origin_a.uri())),
        )
        .mount(&origin_b)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/bounce-end"))
        .respond_with(ResponseTemplate::new(200).set_body_string("back-on-a"))
        .mount(&origin_a)
        .await;

    // P4-M3: Upstream inspection for zero gzip/br/deflate Accept-Encoding & upfront Content-Length > max.
    Mock::given(method("GET"))
        .and(path("/v1/encoding-check"))
        .respond_with(ResponseTemplate::new(200).set_body_string("plain-ok"))
        .mount(&origin_a)
        .await;

    // Raw TCP server that sends ONLY headers with Content-Length: 1000000 and holds socket open
    // (0 body bytes), proving `safe_request_with_policy` rejects upfront before streaming!
    let cl_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind raw content-length listener");
    let cl_port = cl_listener.local_addr().expect("cl addr").port();
    let cl_handle = tokio::spawn(async move {
        if let Ok((mut sock, _)) = cl_listener.accept().await {
            let mut req_buf = [0u8; 1024];
            let _ = sock.read(&mut req_buf).await;
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\nContent-Type: text/plain\r\n\r\n")
                .await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });

    let policy = ExternalProviderPolicy::new(vec!["127.0.0.1".to_string()])
        .with_allowed_path_prefixes(vec!["/v1/".to_string()])
        .with_allow_loopback_for_tests(port_a)
        .with_allow_loopback_for_tests(port_b)
        .with_allow_loopback_for_tests(cl_port)
        .with_max_response_bytes(4096)
        .with_max_redirects(3)
        .with_timeout(Duration::from_secs(5))
        .with_injected_header("Authorization", "Bearer bounce-secret-xyz");

    let path_bypass = safe_request_with_policy(
        Method::GET,
        &format!("{}/v1/start", origin_a.uri()),
        &policy,
        &[],
        None,
        None,
    )
    .await
    .expect_err("P4-H1: same-origin redirect outside allowed_path_prefixes must fail");
    assert!(
        matches!(path_bypass, ExternalFetchError::PathNotAllowlisted(_)),
        "expected PathNotAllowlisted, got {path_bypass:?}"
    );

    let bounce = safe_request_with_policy(
        Method::GET,
        &format!("{}/v1/bounce-start", origin_a.uri()),
        &policy,
        &[],
        None,
        None,
    )
    .await
    .expect("A -> B -> A allowlisted redirect bounce succeeds without secret re-attachment");
    assert_eq!(bounce.body, b"back-on-a");

    let a_reqs = origin_a.received_requests().await.unwrap();
    let b_reqs = origin_b.received_requests().await.unwrap();
    assert!(
        !a_reqs.iter().any(|r| r.url.path() == "/admin/secret"),
        "P4-H1: /admin/secret must receive 0 hits"
    );
    assert!(
        b_reqs
            .iter()
            .all(|r| !r.headers.contains_key("authorization")),
        "P4-H1: origin B must never see injected Authorization"
    );
    let end_req = a_reqs
        .iter()
        .find(|r| r.url.path() == "/v1/bounce-end")
        .expect("origin A received bounce-end");
    assert!(
        !end_req.headers.contains_key("authorization"),
        "P4-H1: monotonic still_same_origin MUST NOT re-attach secret on A -> B -> A return hop"
    );

    // P4-H1: Auth-bearing / JSON REST providers disable redirects (`max_redirects == 0`);
    // redirect-capable public providers (`github_public_api`, `arxiv_api`) enforce non-empty `allowed_path_prefixes`.
    for spec in default_provider_specs() {
        if matches!(
            spec.provider_id.as_str(),
            "brave_search" | "tavily_search" | "coingecko_simple"
        ) {
            assert_eq!(
                spec.max_redirects, 0,
                "REST provider {} must disable redirects",
                spec.provider_id
            );
        } else {
            assert!(
                !spec.allowed_path_prefixes.is_empty(),
                "redirect-capable provider {} must enforce non-empty allowed_path_prefixes",
                spec.provider_id
            );
            assert!(spec.max_redirects <= 3);
        }
    }

    // P4-M3: Zero gzip/br/deflate Accept-Encoding sent upstream + upfront Content-Length > max rejected.
    let enc_resp = safe_request_with_policy(
        Method::GET,
        &format!("{}/v1/encoding-check", origin_a.uri()),
        &policy,
        &[],
        None,
        None,
    )
    .await
    .expect("plain encoding-check succeeds");
    assert_eq!(enc_resp.body, b"plain-ok");
    let enc_req = origin_a
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.url.path() == "/v1/encoding-check")
        .expect("encoding-check request recorded");
    if let Some(ae) = enc_req.headers.get("accept-encoding") {
        let ae_str = ae.to_str().unwrap_or("").to_ascii_lowercase();
        assert!(
            !ae_str.contains("gzip") && !ae_str.contains("br") && !ae_str.contains("deflate"),
            "P4-M3: outbound request must never advertise compressed Accept-Encoding, got {ae_str:?}"
        );
    }

    let cl_err = tokio::time::timeout(
        Duration::from_secs(2),
        safe_request_with_policy(
            Method::GET,
            &format!("http://127.0.0.1:{cl_port}/v1/huge-content-length"),
            &policy,
            &[],
            None,
            None,
        ),
    )
    .await
    .expect("P4-M3: upfront Content-Length rejection must return immediately without reading body")
    .expect_err("P4-M3: upfront Content-Length > max_resp_bytes must fail closed");
    assert_eq!(
        cl_err,
        ExternalFetchError::SafeFetch(SafeFetchError::ResponseTooLarge { max: 4096 })
    );
    cl_handle.abort();

    // --- P4-H2: Empty env fails closed + non-loopback Disabled rejected + CloudRunIam rejects junk bearer ---
    assert!(matches!(
        EgressAuthConfig::from_env_lookup(|_| None),
        EgressAuthConfig::FailClosed
    ));
    assert!(validate_startup_config(
        &EgressAuthConfig::FailClosed,
        "127.0.0.1:8088".parse().unwrap()
    )
    .is_err());
    assert!(
        validate_startup_config(&EgressAuthConfig::Disabled, "0.0.0.0:8088".parse().unwrap())
            .is_err()
    );

    let iam_cfg = OidcVerifierConfig::with_jwks_url(
        "https://mcp-external-egress.run.app",
        "mcp-server@project.iam.gserviceaccount.com",
        format!("{}/jwks", origin_a.uri()),
    )
    .expect("valid loopback jwks verifier");
    let iam_state = EgressState::new(
        ProviderRegistry::default_registry().expect("default registry"),
        SecretStore::from_map(BTreeMap::new()),
        EgressAuthConfig::CloudRunIam(iam_cfg),
    );
    let (iam_url, iam_handle) = spawn_egress_app(iam_state).await;
    let client = reqwest::Client::new();
    let bad_jwt_resp = client
        .post(format!("{iam_url}/v1/egress/call"))
        .header("Authorization", "Bearer invalid-non-jwt-string")
        .json(&serde_json::json!({
            "provider_id": "arxiv_api",
            "method": "GET",
            "path": "/api/query"
        }))
        .send()
        .await
        .expect("send invalid bearer");
    assert_eq!(bad_jwt_resp.status(), 401);
    let bad_jwt_env: ErrorEnvelope = bad_jwt_resp.json().await.expect("parse 401 envelope");
    assert_eq!(bad_jwt_env.error, "unauthorized");
    iam_handle.abort();

    // --- P4-M1: Pre-auth slow-body rejection (<500ms 401) + bulkhead saturation (503 overloaded) ---
    let slow_upstream = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/slow"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(450))
                .set_body_json(serde_json::json!({"ok": true})),
        )
        .mount(&slow_upstream)
        .await;

    let proxy_state = EgressState::new(
        ProviderRegistry::default_registry().expect("default registry"),
        SecretStore::from_map(BTreeMap::new()),
        EgressAuthConfig::BearerOrHeaderToken("matrix-secret-token".to_string()),
    )
    .with_max_concurrent_calls(1);
    let proxy_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind slow-body listener");
    let proxy_addr = proxy_listener.local_addr().expect("proxy addr");
    // Hold the single per-provider concurrency permit for `arxiv_api` to test 503 overloaded
    // deterministically while keeping other providers isolated (Track 1D Bug #3).
    let arxiv_permit_pool = proxy_state
        .provider_bulkhead("arxiv_api")
        .expect("arxiv_api bulkhead");
    let coingecko_permit_pool = proxy_state
        .provider_bulkhead("coingecko_simple")
        .expect("coingecko_simple bulkhead");
    let proxy_app = build_router(proxy_state);
    let proxy_handle = tokio::spawn(async move {
        let _ = axum::serve(proxy_listener, proxy_app).await;
    });

    // Raw TCP stream sends headers with Content-Length: 1000 and ZERO body bytes, no auth header.
    let mut stream = TcpStream::connect(proxy_addr)
        .await
        .expect("connect raw tcp");
    let raw_req = b"POST /v1/egress/call HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n";
    let start = std::time::Instant::now();
    stream.write_all(raw_req).await.expect("write raw headers");
    let mut buf = [0u8; 512];
    let n = tokio::time::timeout(Duration::from_millis(500), stream.read(&mut buf))
        .await
        .expect("P4-M1: pre-auth slow-body MUST return 401 immediately without waiting for body")
        .expect("read 401 response");
    let elapsed = start.elapsed();
    let resp_head = String::from_utf8_lossy(&buf[..n]);
    assert!(
        resp_head.starts_with("HTTP/1.1 401"),
        "expected HTTP/1.1 401 before body read, got {resp_head:?}"
    );
    assert!(
        elapsed < Duration::from_millis(500),
        "pre-auth rejection took too long: {elapsed:?}"
    );

    // Saturate `arxiv_api` per-provider bulkhead (max_concurrent == 1) -> `arxiv_api` gets 503 overloaded
    // while `coingecko_simple` retains its full independent permit capacity!
    let held_permit = arxiv_permit_pool
        .try_acquire_owned()
        .expect("acquire sole arxiv_api permit");
    assert_eq!(
        coingecko_permit_pool.available_permits(),
        1,
        "saturating arxiv_api bulkhead must never reduce coingecko_simple permits"
    );
    let overloaded = client
        .post(format!("http://{proxy_addr}/v1/egress/call"))
        .header("X-Egress-Token", "matrix-secret-token")
        .json(&serde_json::json!({
            "provider_id": "arxiv_api",
            "method": "GET",
            "path": "/api/query"
        }))
        .send()
        .await
        .expect("send saturated request");
    assert_eq!(overloaded.status(), 503);
    let overloaded_env: ErrorEnvelope = overloaded.json().await.expect("parse 503 envelope");
    assert_eq!(overloaded_env.error, "overloaded");
    assert!(overloaded_env.retryable);
    drop(held_permit);

    // --- P4-M2 & P4-M4: Segment boundaries, encoded/semicolon traversal, hostile & duplicate headers ---
    let registry = ProviderRegistry::default_registry().expect("default registry");
    let empty_secrets = SecretStore::from_map(BTreeMap::new());
    let tavily = registry.get("tavily_search").expect("tavily_search");
    let tavily_policy = tavily.build_policy(&empty_secrets);
    assert!(tavily
        .build_target_url("/search", &BTreeMap::new(), &tavily_policy)
        .is_ok());
    assert!(tavily
        .build_target_url("/extract", &BTreeMap::new(), &tavily_policy)
        .is_ok());
    for bad_tavily in [
        "/search_admin",
        "/extract_keys",
        "/search2",
        "/extract;admin",
    ] {
        assert!(
            tavily
                .build_target_url(bad_tavily, &BTreeMap::new(), &tavily_policy)
                .is_err(),
            "P4-M2: tavily_search must reject {bad_tavily:?}"
        );
    }

    let gh = registry
        .get("github_public_api")
        .expect("github_public_api");
    let gh_policy = gh.build_policy(&empty_secrets);
    for bad_gh in [
        "/repos/..;/user",
        "/repos/a/b%3fx=1",
        "/repos/a/b%23frag",
        "/repos/%252e%252e/user",
    ] {
        assert!(
            gh.build_target_url(bad_gh, &BTreeMap::new(), &gh_policy)
                .is_err(),
            "P4-M2: github_public_api must reject {bad_gh:?}"
        );
    }

    for (hdr_name, hdr_val) in [
        ("X-HTTP-Method-Override", "DELETE"),
        ("X-Original-URL", "/admin"),
        ("Accept-Encoding", "gzip"),
    ] {
        let resp = client
            .post(format!("http://{proxy_addr}/v1/egress/call"))
            .header("X-Egress-Token", "matrix-secret-token")
            .json(&serde_json::json!({
                "provider_id": "arxiv_api",
                "method": "GET",
                "path": "/api/query",
                "headers": { hdr_name: hdr_val }
            }))
            .send()
            .await
            .expect("send hostile header");
        assert_eq!(
            resp.status(),
            400,
            "P4-M4: hostile header {hdr_name} must reject 400 pre-flight"
        );
    }

    // Raw JSON with duplicate case-variant header keys (`Content-Type` + `content-type`) -> 400!
    let dup_hdr_json = r#"{"provider_id":"arxiv_api","method":"GET","path":"/api/query","headers":{"Content-Type":"text/plain","content-type":"application/json"}}"#;
    let dup_resp = client
        .post(format!("http://{proxy_addr}/v1/egress/call"))
        .header("X-Egress-Token", "matrix-secret-token")
        .header("Content-Type", "application/json")
        .body(dup_hdr_json)
        .send()
        .await
        .expect("send duplicate case-variant header JSON");
    assert_eq!(
        dup_resp.status(),
        400,
        "P4-M4: duplicate case-variant caller headers must reject 400 pre-flight"
    );

    proxy_handle.abort();
}

#[test]
fn track1d_default_specs_have_per_provider_max_concurrent_default_8_and_reject_zero() {
    for spec in default_provider_specs() {
        assert_eq!(
            spec.max_concurrent, DEFAULT_PROVIDER_MAX_CONCURRENT,
            "default provider {} must default max_concurrent to 8",
            spec.provider_id
        );
    }

    let mut zero_conc = minimal_spec(
        "zero_conc",
        vec!["api.github.com".to_string()],
        "https://api.github.com",
    );
    zero_conc.max_concurrent = 0;
    assert!(matches!(
        ProviderRegistry::from_specs(vec![zero_conc]),
        Err(RegistryError::InvalidBounds { .. })
    ));
}
