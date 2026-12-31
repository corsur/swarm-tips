//! Combinatorial Tier-1 verification matrix for MCP Code Mode (Phases 2–4).
//!
//! Covers every Cartesian invariant required by Consensus Plan v3:
//! 1. All 4 `SenderTier` levels (`Unproven`, `SessionVerified`, `WalletVerified`,
//!    `Reputable` via EigenTrust >= 1e-3 AND via `bug_bounties_received > 0`) ×
//!    `search_tools` / `batch_read` / `execute_code` / REST `/v1/code/*` quotas,
//!    monotonicity, per-tier rate limits (`IP`, `IP+wallet`, `wallet`), and structured
//!    recovery envelopes.
//! 2. Exhaustive non-`readOnlyHint` rejection across EVERY declared non-read tool
//!    in `SwarmTipsMcp::declared_tools()` × all 4 tiers (including `Economics::Free`
//!    mutators), plus atomic pre-validation on mixed batches and recursion blocking.
//! 3. All 3 surfaces (`Swarm`, `Shillbot`, `Game`) × `search_surface_tools`
//!    (`category × read_only × limit × query`), `render_surface_dts`, `/mcp/code`
//!    MCP tool isolation (`[search_tools, batch_read, execute_code]`, `< 6 KiB`), and
//!    `/mcp` surface non-interference (51 Swarm tools, zero code-mode leakage).
//! 4. Reputation/RPC sub-call cap (`<= 3` across all 4 `REPUTATION_RPC_SUBCALL_TOOLS`),
//!    case-normalized in-batch wallet & `list_extensions` deduplication, real
//!    `MAX_CONCURRENT_SUBCALLS <= 2` concurrency high-water-mark proof via delayed
//!    `wiremock`, `64 KiB` response truncation budget, `try_acquire()` busy partial
//!    results alongside successful sibling calls, and `untrusted_data` propagation.
//! 5. Caching & one-way trust invariants:
//!    - `list_earning_opportunities(min_poster_trust)` & `shillbot_list_available_tasks`
//!      execute with literally **0 Solana RPC requests** (enforced by `wiremock::expect(0)`).
//!    - `list_extensions` routes through `EXTENSION_CACHE` + `web_position` singleflight.
//!    - `read_agent_state` LRU isolates caches per `rpc_url` and skips repeat RPCs.
//!    - `SenderTierCache` enforces LRU eviction, TTL expiration, fail-open to `Unproven`
//!      without cache poisoning, and zero `agent_reputation`/`trust_edges` writes.
//! 6. End-to-end REST parity HTTP handlers (`POST /v1/code/{search,batch-read,execute,external-fetch}`)
//!    across all 3 `Host` headers, 4 tiers, `Retry-After` on 429, malformed JSON (400),
//!    and >64 KiB payload rejection (413).

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, Request, StatusCode};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request as WiremockRequest, Respond, ResponseTemplate};

use crate::code_mode::{
    code_batch_read_http, code_execute_http, code_external_fetch_http, code_mode_tools,
    code_search_http, dispatch_code_mode_mcp_tool, execute_batch_read, execute_code_script,
    next_tier_upgrade, quota_for_tier, render_surface_dts, search_surface_tools, BatchReadCall,
    CodeBatchReadRequest, CodeBatchReadResponse, CodeExecuteRequest, CodeExecuteResponse,
    CodeHttpState, CodeModeCallerLimits, CodeModeQuotaError, CodeModeRateLimiters,
    CodeSearchRequest, CodeSearchResponse, CODE_MODE_TIER_QUOTAS, MAX_BATCH_RESPONSE_BYTES,
    MAX_CONCURRENT_SUBCALLS, MAX_REPUTATION_RPC_SUBCALLS, MAX_SEARCH_RESULTS, PRIVATE_DATA_TOOLS,
    PUBLIC_EGRESS_SAFE_READ_TOOLS, REPUTATION_RPC_SUBCALL_TOOLS,
};
use crate::inbox::{mailbox_address, Inbox, SenderTier, SenderTierCache};
use crate::listings::models::AgentJob;
use crate::server::{
    filter_callable_tools_for_surface, filter_tools_for_surface, SharedState, SwarmTipsMcp,
};
use crate::solana_reads::MAX_CONCURRENT_SOLANA_RPC_READS;
use crate::surfaces::Surface;

const TEST_JWT_SECRET: &str = "code-mode-matrix-test-jwt-secret-0123456789abcdef";

const ALL_SURFACES: [Surface; 3] = [Surface::Swarm, Surface::Shillbot, Surface::Game];

struct MatrixHarness {
    shared: Arc<SharedState>,
    mcp_swarm: SwarmTipsMcp,
    mcp_shillbot: SwarmTipsMcp,
    mcp_game: SwarmTipsMcp,
}

impl MatrixHarness {
    fn new(orchestrator_url: &str, solana_rpc_url: &str) -> Self {
        Self::new_with_sandbox(orchestrator_url, solana_rpc_url, None)
    }

    fn new_with_sandbox(
        orchestrator_url: &str,
        solana_rpc_url: &str,
        sandbox_url: Option<String>,
    ) -> Self {
        Self::new_with_phase4_and_oidc(orchestrator_url, solana_rpc_url, sandbox_url, None, None)
    }

    fn new_with_sandbox_and_oidc(
        orchestrator_url: &str,
        solana_rpc_url: &str,
        sandbox_url: Option<String>,
        loopback_oidc_token: Option<String>,
    ) -> Self {
        Self::new_with_phase4_and_oidc(
            orchestrator_url,
            solana_rpc_url,
            sandbox_url,
            None,
            loopback_oidc_token,
        )
    }

    fn new_with_phase4(
        orchestrator_url: &str,
        solana_rpc_url: &str,
        sandbox_url: Option<String>,
        egress_cfg: Option<(String, Option<String>, String)>,
    ) -> Self {
        Self::new_with_phase4_and_oidc(
            orchestrator_url,
            solana_rpc_url,
            sandbox_url,
            egress_cfg,
            None,
        )
    }

    fn new_with_sandbox_and_ed25519_seed(
        orchestrator_url: &str,
        solana_rpc_url: &str,
        sandbox_url: Option<String>,
        loopback_oidc_token: Option<String>,
        ed25519_seed: Option<String>,
    ) -> Self {
        Self::new_with_phase4_oidc_and_seed(
            orchestrator_url,
            solana_rpc_url,
            sandbox_url,
            None,
            loopback_oidc_token,
            ed25519_seed,
        )
    }

    fn new_with_phase4_and_oidc(
        orchestrator_url: &str,
        solana_rpc_url: &str,
        sandbox_url: Option<String>,
        egress_cfg: Option<(String, Option<String>, String)>,
        loopback_oidc_token: Option<String>,
    ) -> Self {
        Self::new_with_phase4_oidc_and_seed(
            orchestrator_url,
            solana_rpc_url,
            sandbox_url,
            egress_cfg,
            loopback_oidc_token,
            None,
        )
    }

    fn new_with_phase4_oidc_and_seed(
        orchestrator_url: &str,
        solana_rpc_url: &str,
        sandbox_url: Option<String>,
        egress_cfg: Option<(String, Option<String>, String)>,
        loopback_oidc_token: Option<String>,
        ed25519_seed: Option<String>,
    ) -> Self {
        let inbox = Arc::new(Inbox::new_for_test());
        let comms = Arc::new(crate::comms::CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::new(swarm_comms::RealtimeHub::new()),
            Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        let mut limiters = match sandbox_url {
            Some(url) => CodeModeRateLimiters::new().with_sandbox_url(url),
            None => CodeModeRateLimiters::new(),
        };
        if let Some((egress_url, egress_tok, shillbot_key)) = egress_cfg {
            limiters = limiters.with_external_egress(egress_url, egress_tok, shillbot_key);
        }
        if let Some(tok) = loopback_oidc_token {
            limiters = limiters.with_loopback_oidc_token(tok);
        }
        if let Some(seed) = ed25519_seed {
            limiters = limiters.with_sandbox_ed25519_seed(seed);
        }
        let shared = Arc::new(SharedState {
            orchestrator: crate::proxy::OrchestratorProxy::new(
                orchestrator_url.to_string(),
                orchestrator_url.to_string(),
            ),
            game_api: crate::game_proxy::GameApiProxy::new("http://127.0.0.1:9".into())
                .expect("valid test url"),
            solana_rpc_url: solana_rpc_url.to_string(),
            solana_rpc_url_mainnet: Some(solana_rpc_url.to_string()),
            solana_rpc_url_devnet: solana_rpc_url.to_string(),
            rpc_client: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()
                .expect("test reqwest client"),
            game_sessions: Arc::new(crate::game_session::GameSessionManager::new_for_test(
                "http://127.0.0.1:9".into(),
                "http://127.0.0.1:9".into(),
            )),
            session_binding: Arc::new(
                crate::session_binding::McpSessionBinding::new_in_memory_for_test(),
            ),
            listings: Arc::new(crate::listings::ListingsState::new_for_test()),
            discovery: None,
            inbox: Arc::clone(&inbox),
            comms: Arc::clone(&comms),
            networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
                Arc::clone(&inbox),
                Arc::clone(&comms),
                Arc::clone(comms.hub()),
            )),
            inbox_seed_wallets: HashSet::new(),
            show_testnet_tools: false,
            oracle_keypair: None,
            oracle_authority_pubkey: None,
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
            code_mode_limiters: Arc::new(limiters),
            is_non_prod_staging: false,
        });
        let mcp_swarm = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Swarm);
        let mcp_shillbot = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Shillbot);
        let mcp_game = SwarmTipsMcp::new_code_mode(Arc::clone(&shared), Surface::Game);
        Self {
            shared,
            mcp_swarm,
            mcp_shillbot,
            mcp_game,
        }
    }

    fn mcp_for(&self, surface: Surface) -> &SwarmTipsMcp {
        match surface {
            Surface::Swarm => &self.mcp_swarm,
            Surface::Shillbot => &self.mcp_shillbot,
            Surface::Game => &self.mcp_game,
        }
    }

    fn http_state(&self) -> CodeHttpState {
        CodeHttpState {
            shared: Arc::clone(&self.shared),
        }
    }

    fn seed_tier_wallet(&self, tier: SenderTier, wallet: &str) {
        let caip = mailbox_address(wallet).expect("valid test wallet");
        match tier {
            SenderTier::Unproven | SenderTier::SessionVerified => {}
            SenderTier::WalletVerified => {
                self.shared.inbox.seed_test_wallet_verification(&caip);
            }
            SenderTier::Reputable => {
                self.shared.inbox.seed_test_wallet_verification(&caip);
                self.shared.inbox.seed_test_reputation(
                    wallet,
                    reputation_indexer::AgentReputation {
                        wallet: wallet.to_string(),
                        eigentrust_score: 0.05,
                        rank: 2,
                        rank_normalized: 0.90,
                        is_anchor: false,
                        settlements_received: 8,
                        settlements_paid: 2,
                        bug_bounties_received: 0,
                        counterparty_count: 3,
                        computed_at: chrono::Utc::now(),
                        newest_edge_settled_at: Some(chrono::Utc::now()),
                    },
                );
            }
        }
    }
}

fn parts_for_caller(wallet: Option<&str>, ip: &str, host: &str) -> http::request::Parts {
    let mut builder = http::Request::builder()
        .uri("/v1/code/batch-read")
        .header(http::header::HOST, host)
        .header("x-forwarded-for", format!("{ip}, 10.0.0.1"));
    if let Some(w) = wallet {
        let verified = crate::session_binding::VerifiedWallet::new_for_test(w);
        let token = crate::jwt::mint_user_jwt(&verified, TEST_JWT_SECRET).expect("mint test jwt");
        builder = builder.header(http::header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let mut req = builder.body(()).expect("request parts");
    req.extensions_mut().insert(api_transport::Caller {
        peer: format!("{ip}:443").parse().expect("socket addr"),
        user_agent: None,
    });
    req.into_parts().0
}

fn http_post_request(
    uri: &str,
    host: &str,
    wallet: Option<&str>,
    ip: &str,
    body: Vec<u8>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header(http::header::HOST, host)
        .header(http::header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", format!("{ip}, 10.0.0.1"));
    if let Some(w) = wallet {
        let verified = crate::session_binding::VerifiedWallet::new_for_test(w);
        let token = crate::jwt::mint_user_jwt(&verified, TEST_JWT_SECRET).expect("mint test jwt");
        builder = builder.header(http::header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let mut req = builder.body(Body::from(body)).expect("http request");
    req.extensions_mut().insert(api_transport::Caller {
        peer: format!("{ip}:443").parse().expect("socket addr"),
        user_agent: None,
    });
    req
}

async fn read_json_body<T: serde::de::DeserializeOwned>(resp: axum::response::Response) -> T {
    let bytes = axum::body::to_bytes(resp.into_body(), 262_144)
        .await
        .expect("read response body");
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        panic!(
            "failed to parse JSON body ({e}): {}",
            String::from_utf8_lossy(&bytes)
        )
    })
}

fn make_job(
    id: &str,
    poster: Option<&str>,
    platform: u8,
    policy: Option<u32>,
    description: String,
) -> AgentJob {
    AgentJob {
        id: format!("shillbot:{id}"),
        source: "shillbot".into(),
        source_id: id.into(),
        source_url: "https://shillbot.org/tasks".into(),
        title: format!("Task {id}"),
        description,
        category: if platform == 10 {
            "formal-proof"
        } else {
            "content"
        }
        .into(),
        tags: vec!["solana".into()],
        reward_amount: "0.0500".into(),
        reward_token: "SOL".into(),
        reward_chain: "solana".into(),
        reward_usd_estimate: Some(7.5),
        payment_model: "fixed".into(),
        escrow: true,
        posted_at: "2026-12-19T00:00:00Z".into(),
        deadline: None,
        status: "open".into(),
        indexed_at: "2026-12-19T00:00:00Z".into(),
        claim_via: None,
        mcp_url: None,
        poster_wallet: poster.map(str::to_string),
        poster_reputation: None,
        platform: Some(platform),
        lean_policy: policy,
        open_competition: Some(matches!(platform, 10 | 11)),
        similar_count: 1,
    }
}

// ---------------------------------------------------------------------------
// 1. Exhaustive 4-Tier × Quota / Rate-Limit / Upgrade-Hint Matrix
// ---------------------------------------------------------------------------

#[test]
fn tier_quota_table_is_strictly_monotone_and_aligned_with_limits_dto() {
    let mut prev_batch_calls = 0usize;
    let mut prev_batch_rpm = 0usize;
    let mut prev_exec_calls = 0usize;
    let mut prev_exec_rpm = 0usize;

    let expected_chain = [
        (SenderTier::Unproven, Some("session_verified"), Some(10)),
        (
            SenderTier::SessionVerified,
            Some("wallet_verified"),
            Some(20),
        ),
        (SenderTier::WalletVerified, Some("reputable"), Some(120)),
        (SenderTier::Reputable, None, None),
    ];

    for (idx, (tier, expected_next, expected_ip_cap)) in expected_chain.into_iter().enumerate() {
        let q = quota_for_tier(tier);
        assert_eq!(*q, CODE_MODE_TIER_QUOTAS[idx]);
        assert!(q.batch_max_calls >= prev_batch_calls);
        assert!(q.batch_per_min > prev_batch_rpm);
        assert!(q.execute_max_tool_calls >= prev_exec_calls);
        assert!(q.execute_per_min > prev_exec_rpm || idx == 0);
        assert_eq!(q.batch_ip_ceiling_per_min, expected_ip_cap);
        assert_eq!(q.max_concurrent_subcalls, MAX_CONCURRENT_SUBCALLS);
        assert_eq!(q.max_reputation_rpc_subcalls, MAX_REPUTATION_RPC_SUBCALLS);

        let (next, hint) = next_tier_upgrade(tier);
        assert_eq!(next, expected_next);
        assert_eq!(hint.is_some(), expected_next.is_some());

        let limits = CodeModeCallerLimits::for_tier(tier);
        assert_eq!(limits.caller_tier, q.tier);
        assert_eq!(limits.batch_max_calls, q.batch_max_calls);
        assert_eq!(limits.batch_per_min, q.batch_per_min);
        assert_eq!(limits.max_concurrent_subcalls, MAX_CONCURRENT_SUBCALLS);
        assert_eq!(
            limits.max_reputation_rpc_subcalls,
            MAX_REPUTATION_RPC_SUBCALLS
        );
        assert_eq!(limits.max_response_bytes, MAX_BATCH_RESPONSE_BYTES);
        assert_eq!(limits.next_tier.as_deref(), expected_next);

        prev_batch_calls = q.batch_max_calls;
        prev_batch_rpm = q.batch_per_min;
        prev_exec_calls = q.execute_max_tool_calls;
        prev_exec_rpm = q.execute_per_min;
    }
}

#[test]
fn rate_limiter_matrix_enforces_ip_wallet_and_verified_isolation_across_all_4_tiers() {
    let limiters = CodeModeRateLimiters::new();

    // 1. Unproven: 10/min/IP, 11th rejected with retry_after >= 1, distinct IP unaffected.
    for _ in 0..10 {
        assert!(limiters
            .check_batch_read(SenderTier::Unproven, None, "203.0.113.1")
            .is_ok());
    }
    let err = limiters
        .check_batch_read(SenderTier::Unproven, None, "203.0.113.1")
        .expect_err("11th unproven call on same IP must fail");
    assert_eq!(err.error, "rate_limit_exceeded");
    assert_eq!(err.current_tier, "unproven");
    assert_eq!(err.limit, 10);
    assert_eq!(err.next_tier.as_deref(), Some("session_verified"));
    assert!(err.retryable);
    assert!(err.retry_after_secs.unwrap_or(0) >= 1);
    assert!(limiters
        .check_batch_read(SenderTier::Unproven, None, "203.0.113.2")
        .is_ok());

    // 2a. SessionVerified IP ceiling: 20 distinct wallets from 1 IP -> 21st blocked.
    for i in 0..20usize {
        let w = format!("sv_ip_wallet_{i}");
        assert!(limiters
            .check_batch_read(SenderTier::SessionVerified, Some(&w), "203.0.113.10")
            .is_ok());
    }
    let sv_ip_err = limiters
        .check_batch_read(
            SenderTier::SessionVerified,
            Some("sv_ip_wallet_fresh"),
            "203.0.113.10",
        )
        .expect_err("21st wallet from same IP must hit SessionVerified IP ceiling");
    assert_eq!(sv_ip_err.current_tier, "session_verified");
    assert_eq!(sv_ip_err.limit, 20);
    assert_eq!(sv_ip_err.next_tier.as_deref(), Some("wallet_verified"));

    // 2b. SessionVerified wallet ceiling: 1 wallet rotating 20 distinct IPs -> 21st blocked.
    for i in 0..20usize {
        let ip = format!("198.51.100.{i}");
        assert!(limiters
            .check_batch_read(SenderTier::SessionVerified, Some("sv_roaming_wallet"), &ip)
            .is_ok());
    }
    let sv_w_err = limiters
        .check_batch_read(
            SenderTier::SessionVerified,
            Some("sv_roaming_wallet"),
            "198.51.100.99",
        )
        .expect_err("21st call for same SessionVerified wallet across IPs must fail");
    assert_eq!(sv_w_err.current_tier, "session_verified");
    assert_eq!(sv_w_err.limit, 20);

    // 3. WalletVerified: 40/min/wallet, NO shared IP ceiling across distinct verified wallets.
    for w in ["wv_wallet_a", "wv_wallet_b"] {
        for _ in 0..40 {
            assert!(limiters
                .check_batch_read(SenderTier::WalletVerified, Some(w), "203.0.113.50")
                .is_ok());
        }
        let wv_err = limiters
            .check_batch_read(SenderTier::WalletVerified, Some(w), "203.0.113.50")
            .expect_err("41st WalletVerified call must fail");
        assert_eq!(wv_err.current_tier, "wallet_verified");
        assert_eq!(wv_err.limit, 40);
        assert_eq!(wv_err.next_tier.as_deref(), Some("reputable"));
    }

    // 4. Reputable: 60/min/wallet, 61st fails with next_tier == None.
    for _ in 0..60 {
        assert!(limiters
            .check_batch_read(SenderTier::Reputable, Some("rep_wallet_a"), "203.0.113.60")
            .is_ok());
    }
    let rep_err = limiters
        .check_batch_read(SenderTier::Reputable, Some("rep_wallet_a"), "203.0.113.60")
        .expect_err("61st Reputable call must fail");
    assert_eq!(rep_err.current_tier, "reputable");
    assert_eq!(rep_err.limit, 60);
    assert_eq!(rep_err.next_tier, None);
    assert_eq!(rep_err.recovery, None);
}

#[tokio::test]
async fn batch_read_exact_max_calls_and_overflow_matrix_across_all_4_tiers_and_bounty_reputable() {
    let h = MatrixHarness::new("http://127.0.0.1:9", "http://127.0.0.1:9");

    let cases: &[(SenderTier, Option<&str>, &str)] = &[
        (SenderTier::Unproven, None, "198.51.100.1"),
        (
            SenderTier::SessionVerified,
            Some("So11111111111111111111111111111111111111112"),
            "198.51.100.2",
        ),
        (
            SenderTier::WalletVerified,
            Some("Vote111111111111111111111111111111111111111"),
            "198.51.100.3",
        ),
        (
            SenderTier::Reputable,
            Some("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"),
            "198.51.100.4",
        ),
    ];

    for &(tier, wallet_opt, ip) in cases {
        if let Some(w) = wallet_opt {
            h.seed_tier_wallet(tier, w);
        }
        let quota = quota_for_tier(tier);
        let parts = parts_for_caller(wallet_opt, ip, "mcp.swarm.tips");

        // Exact boundary: `batch_max_calls` MUST succeed with exact order & limits.
        let exact_calls: Vec<BatchReadCall> = (0..quota.batch_max_calls)
            .map(|i| BatchReadCall {
                id: Some(format!("ok-{i}")),
                tool: "list_related_servers".into(),
                args: None,
            })
            .collect();
        let ok = execute_batch_read(
            &h.mcp_swarm,
            CodeBatchReadRequest { calls: exact_calls },
            &parts,
        )
        .await
        .unwrap_or_else(|e| panic!("tier {tier:?} at max_calls must succeed: {e:?}"));
        assert_eq!(ok.caller_tier, quota.tier);
        assert_eq!(ok.limits, CodeModeCallerLimits::for_tier(tier));
        assert_eq!(ok.results.len(), quota.batch_max_calls);
        assert_eq!(ok.tool_trace.len(), quota.batch_max_calls);
        assert!(ok.results.iter().all(|r| r.ok));
        assert!(!ok.untrusted_data);

        // Overflow boundary: `batch_max_calls + 1` MUST fail closed with 429 + recovery.
        let over_count = quota.batch_max_calls.saturating_add(1);
        let over_calls: Vec<BatchReadCall> = (0..over_count)
            .map(|i| BatchReadCall {
                id: Some(format!("over-{i}")),
                tool: "list_related_servers".into(),
                args: None,
            })
            .collect();
        let (status, err) = execute_batch_read(
            &h.mcp_swarm,
            CodeBatchReadRequest { calls: over_calls },
            &parts,
        )
        .await
        .expect_err("batch_max_calls + 1 must fail");
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(err.error, "batch_limit_exceeded");
        assert!(err.retryable);
        assert_eq!(err.current_tier, quota.tier);
        assert_eq!(err.limit, quota.batch_max_calls);
        let (expected_next, expected_recovery) = next_tier_upgrade(tier);
        assert_eq!(err.next_tier.as_deref(), expected_next);
        assert_eq!(err.recovery.as_deref(), expected_recovery);
    }

    // Bug-bounty path to Reputable (`eigentrust_score == 0.0`, `bug_bounties_received == 1`).
    let bounty_wallet = "Stake11111111111111111111111111111111111111";
    let bounty_caip = mailbox_address(bounty_wallet).expect("valid caip");
    h.shared.inbox.seed_test_wallet_verification(&bounty_caip);
    h.shared.inbox.seed_test_reputation(
        bounty_wallet,
        reputation_indexer::AgentReputation {
            wallet: bounty_wallet.to_string(),
            eigentrust_score: 0.0,
            rank: 0,
            rank_normalized: 0.0,
            is_anchor: false,
            settlements_received: 0,
            settlements_paid: 0,
            bug_bounties_received: 1,
            counterparty_count: 1,
            computed_at: chrono::Utc::now(),
            newest_edge_settled_at: Some(chrono::Utc::now()),
        },
    );
    let bounty_parts = parts_for_caller(Some(bounty_wallet), "198.51.100.5", "mcp.swarm.tips");
    let bounty_res = execute_batch_read(
        &h.mcp_swarm,
        CodeBatchReadRequest {
            calls: vec![BatchReadCall {
                id: Some("b".into()),
                tool: "list_related_servers".into(),
                args: None,
            }],
        },
        &bounty_parts,
    )
    .await
    .expect("bug-bounty reputable caller must succeed");
    assert_eq!(bounty_res.caller_tier, "reputable");
    assert_eq!(bounty_res.limits.batch_per_min, 60);
}

// ---------------------------------------------------------------------------
// 2. Exhaustive Non-Read-Only Rejection Across ALL Declared Tools × 4 Tiers
// ---------------------------------------------------------------------------

#[tokio::test]
async fn batch_read_blocks_every_non_read_only_declared_tool_across_all_4_tiers() {
    let mut non_read_tools: Vec<String> = SwarmTipsMcp::declared_tools()
        .into_iter()
        .filter(|t| {
            !t.annotations
                .as_ref()
                .and_then(|a| a.read_only_hint)
                .unwrap_or(false)
        })
        .map(|t| t.name.to_string())
        .collect();
    non_read_tools.sort();
    assert!(
        non_read_tools.len() >= 25,
        "expected >= 25 non-read-only declared tools to verify, got {}",
        non_read_tools.len()
    );
    // Spot-check critical Free-economics mutators & Shillbot/Game spend tools.
    for critical in [
        "agent_send_message",
        "agent_ack_messages",
        "agent_ack_message_ids",
        "agent_mute_thread",
        "topic_publish",
        "topic_report",
        "register_wallet",
        "agent_verify_wallet",
        "register_webhook",
        "delete_webhook",
        "shillbot_claim_task",
        "shillbot_submit_work",
        "shillbot_create_campaign",
        "shillbot_finalize_task",
    ] {
        assert!(
            non_read_tools.iter().any(|n| n == critical),
            "critical mutator `{critical}` must be classified non-read-only"
        );
    }

    let wallets: &[(SenderTier, Option<&str>)] = &[
        (SenderTier::Unproven, None),
        (
            SenderTier::SessionVerified,
            Some("So11111111111111111111111111111111111111112"),
        ),
        (
            SenderTier::WalletVerified,
            Some("Vote111111111111111111111111111111111111111"),
        ),
        (
            SenderTier::Reputable,
            Some("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"),
        ),
    ];

    for &(tier, wallet_opt) in wallets {
        for (idx, tool_name) in non_read_tools.iter().enumerate() {
            let Some(owning_surface) = ALL_SURFACES
                .into_iter()
                .find(|s| crate::capabilities::callable_on_surface(tool_name, *s, false))
            else {
                // Hidden/testnet-only tool is blocked even earlier with tool_not_on_surface.
                continue;
            };
            // Fresh harness per tool keeps rate-limiter buckets clean across 100+ cells.
            let h = MatrixHarness::new("http://127.0.0.1:9", "http://127.0.0.1:9");
            if let Some(w) = wallet_opt {
                h.seed_tier_wallet(tier, w);
            }
            let octet = idx.checked_rem(200).unwrap_or(0).saturating_add(10);
            let ip = format!("198.51.100.{octet}");
            let parts = parts_for_caller(wallet_opt, &ip, owning_surface.host());

            // Include a benign read tool available on owning_surface BEFORE the mutator
            // to prove atomic pre-validation.
            let benign_tool = match owning_surface {
                Surface::Swarm => "list_related_servers",
                Surface::Shillbot => "shillbot_list_available_tasks",
                Surface::Game => "xchain_supported_chains",
            };
            let (status, err) = execute_batch_read(
                h.mcp_for(owning_surface),
                CodeBatchReadRequest {
                    calls: vec![
                        BatchReadCall {
                            id: Some("benign".into()),
                            tool: benign_tool.into(),
                            args: None,
                        },
                        BatchReadCall {
                            id: Some("mut".into()),
                            tool: tool_name.clone(),
                            args: Some(serde_json::json!({})),
                        },
                    ],
                },
                &parts,
            )
            .await
            .expect_err("non-read-only tool must be rejected by batch_read");
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "expected 403 for tier={tier:?} surface={owning_surface:?} tool={tool_name}"
            );
            assert_eq!(
                err.error, "mutation_not_allowed",
                "expected mutation_not_allowed for tier={tier:?} tool={tool_name}"
            );
            assert!(!err.retryable);
            assert_eq!(
                err.recovery.as_deref(),
                Some("batch_read is strictly read-only. Use execute_code with allow_mutations=true (wallet_verified+) or call this tool directly on /mcp."),
                "mutation_not_allowed must provide a direct actionable recovery hint instead of a tier-upgrade prompt"
            );
        }
    }
}

#[tokio::test]
async fn batch_read_rejects_empty_meta_unknown_and_recursive_calls_with_exact_codes() {
    let h = MatrixHarness::new("http://127.0.0.1:9", "http://127.0.0.1:9");
    let parts = parts_for_caller(None, "198.51.100.77", "mcp.swarm.tips");

    let (st, err) =
        execute_batch_read(&h.mcp_swarm, CodeBatchReadRequest { calls: vec![] }, &parts)
            .await
            .expect_err("empty batch must fail");
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err.error, "invalid_request");

    for (tool, expected_status, expected_err) in [
        (
            "batch_read",
            StatusCode::BAD_REQUEST,
            "recursive_code_mode_blocked",
        ),
        (
            "execute_code",
            StatusCode::BAD_REQUEST,
            "recursive_code_mode_blocked",
        ),
        (
            "search_tools",
            StatusCode::BAD_REQUEST,
            "meta_tool_not_allowed",
        ),
        (
            "nonexistent_tool_xyz",
            StatusCode::BAD_REQUEST,
            "unknown_tool",
        ),
        (
            "agent_send_message",
            StatusCode::FORBIDDEN,
            "mutation_not_allowed",
        ),
    ] {
        let (st, err) = execute_batch_read(
            &h.mcp_swarm,
            CodeBatchReadRequest {
                calls: vec![BatchReadCall {
                    id: Some("x".into()),
                    tool: tool.into(),
                    args: None,
                }],
            },
            &parts,
        )
        .await
        .expect_err("invalid batch_read tool must fail");
        assert_eq!(st, expected_status, "status mismatch for {tool}");
        assert_eq!(err.error, expected_err, "error code mismatch for {tool}");
        assert!(!err.retryable);
        assert!(
            err.recovery
                .as_deref()
                .is_some_and(|r| !r.is_empty() && !r.contains("To raise Code Mode quotas")),
            "validation error {expected_err} must return a tailored recovery hint, got {:?}",
            err.recovery
        );
    }
}

// ---------------------------------------------------------------------------
// 3. All 3 Surfaces × Search / DTS / `/mcp/code` Isolation / `/mcp` Ratchet
// ---------------------------------------------------------------------------

#[tokio::test]
async fn surface_search_dts_and_mcp_code_isolation_matrix_across_all_3_hosts() {
    let h = MatrixHarness::new("http://127.0.0.1:9", "http://127.0.0.1:9");

    // Verify /mcp standard Swarm surface is compact (26 default visible tools, 65 callable, zero code-mode tools).
    let std_swarm = filter_tools_for_surface(SwarmTipsMcp::declared_tools(), Surface::Swarm, false);
    assert_eq!(
        std_swarm.len(),
        26,
        "standard /mcp Swarm default visible tool count must stay 26 (core profile)"
    );
    let callable_swarm =
        filter_callable_tools_for_surface(SwarmTipsMcp::declared_tools(), Surface::Swarm, false);
    assert_eq!(
        callable_swarm.len(),
        65,
        "Swarm callable tool count (including profile-scoped tools) must stay 65"
    );
    let std_names: BTreeSet<&str> = std_swarm.iter().map(|t| t.name.as_ref()).collect();
    assert!(!std_names.contains("search_tools"));
    assert!(!std_names.contains("batch_read"));
    assert!(!std_names.contains("execute_code"));

    // Verify /mcp/code declares strictly [search_tools, batch_read, execute_code] < 6 KiB.
    let code_tools = code_mode_tools();
    assert_eq!(
        code_tools
            .iter()
            .map(|t| t.name.as_ref())
            .collect::<Vec<_>>(),
        vec!["search_tools", "batch_read", "execute_code"]
    );
    assert!(serde_json::to_string(&code_tools).unwrap().len() < 6_144);

    for surface in ALL_SURFACES {
        let expected_surface_id = match surface {
            Surface::Swarm => "swarm",
            Surface::Shillbot => "shillbot",
            Surface::Game => "game",
        };
        let callable =
            filter_callable_tools_for_surface(SwarmTipsMcp::declared_tools(), surface, false);
        let callable_names: BTreeSet<String> =
            callable.iter().map(|t| t.name.to_string()).collect();

        // DTS includes every execute_code-callable tool on that surface and omits blocked tools (`P2-08`/`P2-09`).
        let dts = render_surface_dts(surface, false);
        assert!(dts.contains(surface.host()));
        assert!(dts.contains("export type SenderTier"));
        assert!(dts.contains("export interface CodeModeCallerLimits"));
        for tool in &callable {
            let name = tool.name.as_ref();
            let blocked = crate::code_mode::is_execute_code_tool_blocked(tool);
            if blocked {
                assert!(
                    !dts.contains(&format!("{name}(")),
                    "surface {surface:?} dts must omit execute_code-blocked tool {name}"
                );
            } else {
                assert!(
                    dts.contains(&format!("{name}(")),
                    "surface {surface:?} dts missing execute_code-callable tool {name}"
                );
            }
        }

        // Grid over (read_only × limit × tier)
        for ro_opt in [None, Some(true), Some(false)] {
            for limit_opt in [None, Some(0), Some(3), Some(50)] {
                let res = search_surface_tools(
                    surface,
                    false,
                    &CodeSearchRequest {
                        query: String::new(),
                        category: None,
                        read_only: ro_opt,
                        limit: limit_opt,
                    },
                    SenderTier::SessionVerified,
                );
                assert_eq!(res.surface, expected_surface_id);
                assert_eq!(res.total_available, callable.len());
                assert_eq!(res.caller_tier, "session_verified");
                let expected_cap = limit_opt
                    .unwrap_or(MAX_SEARCH_RESULTS)
                    .clamp(1, MAX_SEARCH_RESULTS);
                assert!(res.matches.len() <= expected_cap);
                for m in &res.matches {
                    assert!(
                        callable_names.contains(&m.name),
                        "surface {surface:?} leaked out-of-surface tool {}",
                        m.name
                    );
                    if let Some(want_ro) = ro_opt {
                        assert_eq!(m.read_only, want_ro);
                    }
                    assert!(m.ts_signature.starts_with(&m.name));
                    assert!(m.description.chars().count() <= 240);
                    assert!(m.score.is_finite() && m.score >= 0.0);
                }
            }
        }

        // MCP `/mcp/code` dispatcher on each host: search_tools works, non-code tools rejected,
        // and batch_read quota errors return CallToolResult::error (`is_error == Some(true)`).
        let mcp = h.mcp_for(surface);
        let parts = parts_for_caller(None, "198.51.100.88", surface.host());
        let ok_search = dispatch_code_mode_mcp_tool(
            mcp,
            "search_tools",
            serde_json::json!({"query": "", "read_only": true, "limit": 2}),
            Some(&parts),
        )
        .await
        .expect("search_tools over /mcp/code must succeed");
        assert_ne!(ok_search.is_error, Some(true));
        let parsed: CodeSearchResponse =
            serde_json::from_value(ok_search.structured_content.expect("structured_content"))
                .expect("CodeSearchResponse");
        assert_eq!(parsed.surface, expected_surface_id);

        let over_mcp = dispatch_code_mode_mcp_tool(
            mcp,
            "batch_read",
            serde_json::json!({
                "calls": (0..6).map(|i| serde_json::json!({"id": format!("m{i}"), "tool": "list_related_servers"})).collect::<Vec<_>>()
            }),
            Some(&parts),
        )
        .await
        .expect("batch_read quota error returns CallToolResult::error");
        assert_eq!(over_mcp.is_error, Some(true));
        let err_json: CodeModeQuotaError =
            serde_json::from_value(over_mcp.structured_content.expect("structured err"))
                .expect("CodeModeQuotaError");
        assert_eq!(err_json.error, "batch_limit_exceeded");
        assert_eq!(err_json.current_tier, "unproven");
        assert_eq!(err_json.limit, 5);

        let direct_err = dispatch_code_mode_mcp_tool(
            mcp,
            "list_related_servers",
            serde_json::json!({}),
            Some(&parts),
        )
        .await
        .expect_err("direct standard tool call on /mcp/code must be rejected");
        assert!(direct_err
            .message
            .contains("not directly exposed on /mcp/code"));
    }
}

// ---------------------------------------------------------------------------
// 4. Rep/RPC Cap, Case-Insensitive Dedup, Concurrency <= 2, 64 KiB Cap & Busy
// ---------------------------------------------------------------------------

struct ConcurrencyProbeResponder {
    in_flight: Arc<AtomicUsize>,
    max_in_flight: Arc<AtomicUsize>,
    total_calls: Arc<AtomicUsize>,
    delay: Duration,
    body: serde_json::Value,
}

impl Respond for ConcurrencyProbeResponder {
    fn respond(&self, _request: &WiremockRequest) -> ResponseTemplate {
        let cur = self
            .in_flight
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);
        self.total_calls.fetch_add(1, Ordering::SeqCst);
        let mut prev = self.max_in_flight.load(Ordering::SeqCst);
        while cur > prev {
            match self
                .max_in_flight
                .compare_exchange(prev, cur, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => break,
                Err(actual) => prev = actual,
            }
        }
        // Hold briefly on a multi-threaded tokio test runtime so concurrent
        // sub-calls genuinely overlap and exercise the Semaphore(2) ceiling.
        std::thread::sleep(self.delay);
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        ResponseTemplate::new(200).set_body_json(self.body.clone())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn batch_read_enforces_rep_cap_across_all_4_rep_tools_dedups_case_and_caps_concurrency_at_2()
{
    let orch = MockServer::start().await;
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let total_calls = Arc::new(AtomicUsize::new(0));

    Mock::given(method("GET"))
        .and(path("/tasks"))
        .respond_with(ConcurrencyProbeResponder {
            in_flight: Arc::clone(&in_flight),
            max_in_flight: Arc::clone(&max_in_flight),
            total_calls: Arc::clone(&total_calls),
            delay: Duration::from_millis(25),
            body: serde_json::json!({ "tasks": [] }),
        })
        .mount(&orch)
        .await;

    let h = MatrixHarness::new(&orch.uri(), "http://127.0.0.1:9");
    let sv_wallet = "So11111111111111111111111111111111111111112";
    let parts = parts_for_caller(Some(sv_wallet), "198.51.100.31", "mcp.swarm.tips");

    // 1. Concurrency proof: 6 distinct `shillbot_list_available_tasks` calls in 1 batch
    //    must NEVER exceed `MAX_CONCURRENT_SUBCALLS` (2) in flight simultaneously.
    let six_orch_calls: Vec<BatchReadCall> = (0..6)
        .map(|i| BatchReadCall {
            id: Some(format!("conc-{i}")),
            tool: "shillbot_list_available_tasks".into(),
            args: Some(serde_json::json!({ "limit": 5 + i })),
        })
        .collect();
    let conc_res = execute_batch_read(
        &h.mcp_swarm,
        CodeBatchReadRequest {
            calls: six_orch_calls,
        },
        &parts,
    )
    .await
    .expect("6 orchestrator reads for SessionVerified must succeed");
    assert_eq!(conc_res.results.len(), 6);
    assert!(conc_res.results.iter().all(|r| r.ok));
    assert!(conc_res.untrusted_data);
    assert_eq!(total_calls.load(Ordering::SeqCst), 6);
    assert!(
        max_in_flight.load(Ordering::SeqCst) <= MAX_CONCURRENT_SUBCALLS,
        "observed {} concurrent sub-calls, exceeding MAX_CONCURRENT_SUBCALLS ({})",
        max_in_flight.load(Ordering::SeqCst),
        MAX_CONCURRENT_SUBCALLS
    );

    // 2. Mixed across REPUTATION_RPC_SUBCALL_TOOLS (now 8 tools incl. rep leaderboard & game result)
    //    -> 4 distinct fails with 429 cap=3.
    assert_eq!(REPUTATION_RPC_SUBCALL_TOOLS.len(), 8);
    let mixed_four = vec![
        BatchReadCall {
            id: Some("r1".into()),
            tool: "agent_profile".into(),
            args: Some(
                serde_json::json!({ "wallet": "0x1111111111111111111111111111111111111111" }),
            ),
        },
        BatchReadCall {
            id: Some("r2".into()),
            tool: "agent_trust_score".into(),
            args: Some(
                serde_json::json!({ "wallet": "0x2222222222222222222222222222222222222222" }),
            ),
        },
        BatchReadCall {
            id: Some("r3".into()),
            tool: "query_agent_credit_web_score".into(),
            args: Some(
                serde_json::json!({ "wallet": "0x3333333333333333333333333333333333333333" }),
            ),
        },
        BatchReadCall {
            id: Some("r4".into()),
            tool: "list_extensions".into(),
            args: Some(serde_json::json!({})),
        },
    ];
    let (status, err) = execute_batch_read(
        &h.mcp_swarm,
        CodeBatchReadRequest { calls: mixed_four },
        &parts,
    )
    .await
    .expect_err("4 distinct calls across the 4 rep/RPC tools must be rejected");
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(err.error, "reputation_subcall_limit_exceeded");
    assert_eq!(err.limit, MAX_REPUTATION_RPC_SUBCALLS);

    // 3. Case-variant EVM wallet addresses deduplicate cleanly within the `<= 3` budget.
    let dedup_batch = vec![
        BatchReadCall {
            id: Some("w1-lower".into()),
            tool: "agent_profile".into(),
            args: Some(
                serde_json::json!({ "wallet": "0xabcdefabcdefabcdefabcdefabcdefabcdefabcd" }),
            ),
        },
        BatchReadCall {
            id: Some("w1-upper".into()),
            tool: "agent_profile".into(),
            args: Some(
                serde_json::json!({ "wallet": "0xABCDEFabcdefABCDEFabcdefABCDEFabcdefABCD" }),
            ),
        },
        BatchReadCall {
            id: Some("w2".into()),
            tool: "agent_profile".into(),
            args: Some(
                serde_json::json!({ "wallet": "0x2222222222222222222222222222222222222222" }),
            ),
        },
        BatchReadCall {
            id: Some("w3".into()),
            tool: "agent_profile".into(),
            args: Some(
                serde_json::json!({ "wallet": "0x3333333333333333333333333333333333333333" }),
            ),
        },
        BatchReadCall {
            id: Some("w3-dup".into()),
            tool: "agent_profile".into(),
            args: Some(
                serde_json::json!({ "wallet": "0x3333333333333333333333333333333333333333" }),
            ),
        },
    ];
    let dedup_res = execute_batch_read(
        &h.mcp_swarm,
        CodeBatchReadRequest { calls: dedup_batch },
        &parts,
    )
    .await
    .expect("5 calls collapsing to 3 distinct wallets must succeed");
    assert!(!dedup_res.results[0].deduplicated);
    assert!(dedup_res.results[1].deduplicated);
    assert_eq!(dedup_res.results[1].duration_ms, 0);
    assert!(!dedup_res.results[2].deduplicated);
    assert!(!dedup_res.results[3].deduplicated);
    assert!(dedup_res.results[4].deduplicated);
    assert_eq!(dedup_res.results[4].duration_ms, 0);
    assert!(dedup_res.tool_trace[1].deduplicated);
    assert!(dedup_res.tool_trace[4].deduplicated);
}

#[tokio::test]
async fn batch_read_enforces_64kb_response_cap_and_preserves_untrusted_data_even_for_reputable() {
    let h = MatrixHarness::new("http://127.0.0.1:9", "http://127.0.0.1:9");
    let rep_wallet = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
    h.seed_tier_wallet(SenderTier::Reputable, rep_wallet);

    // Seed 12 listings with 3 KiB descriptions each (~38 KiB per `list_earning_opportunities` call).
    let big_desc = "x".repeat(3_000);
    let jobs: Vec<AgentJob> = (0..12)
        .map(|i| {
            make_job(
                &format!("big-{i}"),
                Some(rep_wallet),
                10,
                Some(4),
                format!("Job {i}: {big_desc}"),
            )
        })
        .collect();
    crate::listings::write_cache_for_test(&h.shared.listings, &jobs).await;

    let parts = parts_for_caller(Some(rep_wallet), "198.51.100.44", "mcp.swarm.tips");
    let res = execute_batch_read(
        &h.mcp_swarm,
        CodeBatchReadRequest {
            calls: vec![
                BatchReadCall {
                    id: Some("big1".into()),
                    tool: "list_earning_opportunities".into(),
                    args: Some(serde_json::json!({ "limit": 12 })),
                },
                BatchReadCall {
                    id: Some("big2".into()),
                    tool: "list_earning_opportunities".into(),
                    args: Some(serde_json::json!({ "limit": 12 })),
                },
                BatchReadCall {
                    id: Some("small-after".into()),
                    tool: "list_related_servers".into(),
                    args: None,
                },
            ],
        },
        &parts,
    )
    .await
    .expect("oversized second item must degrade to response_budget_exceeded");

    assert_eq!(res.caller_tier, "reputable");
    // Even a Reputable caller reading a Reputable poster's listing MUST keep untrusted_data=true.
    assert!(res.untrusted_data);
    assert_eq!(res.response_truncated, Some(true));
    assert!(res.results[0].ok);
    assert_eq!(
        res.results[0]
            .result
            .as_ref()
            .and_then(|v| v.get("untrusted_data"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert!(!res.results[1].ok);
    assert_eq!(
        res.results[1].error.as_deref(),
        Some("response_budget_exceeded")
    );
    assert_eq!(res.results[1].retryable, Some(false));
    // Small item after truncation still fits within the 64 KiB budget!
    assert!(res.results[2].ok);
    let total_bytes = serde_json::to_vec(&res).expect("serialize").len();
    assert!(
        total_bytes <= MAX_BATCH_RESPONSE_BYTES.saturating_add(1_024),
        "serialized batch_read exceeded 64 KiB cap: {total_bytes} bytes"
    );
}

#[tokio::test]
async fn batch_read_returns_busy_partial_result_on_saturated_solana_rpc_semaphore() {
    let rpc = MockServer::start().await;
    let h = MatrixHarness::new("http://127.0.0.1:9", &rpc.uri());
    let parts = parts_for_caller(
        Some("So11111111111111111111111111111111111111112"),
        "198.51.100.45",
        "mcp.swarm.tips",
    );

    // Drain all 8 global Solana RPC read permits cleanly under the shared test mutex.
    let _rpc_sem_guard = crate::solana_reads::test_rpc_semaphore_lock().lock().await;
    let mut held = Vec::with_capacity(MAX_CONCURRENT_SOLANA_RPC_READS);
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(3))
        .expect("deadline");
    while held.len() < MAX_CONCURRENT_SOLANA_RPC_READS {
        if let Some(p) = crate::solana_reads::try_acquire_solana_rpc_read() {
            held.push(p);
        } else {
            assert!(
                Instant::now() < deadline,
                "timed out acquiring global solana_rpc_reads permits"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    // Use a fresh Solana pubkey against our unique `rpc.uri()` so AGENT_STATE_CACHE misses.
    let res = execute_batch_read(
        &h.mcp_swarm,
        CodeBatchReadRequest {
            calls: vec![
                BatchReadCall {
                    id: Some("meta-ok".into()),
                    tool: "list_related_servers".into(),
                    args: None,
                },
                BatchReadCall {
                    id: Some("rpc-busy".into()),
                    tool: "agent_profile".into(),
                    args: Some(serde_json::json!({
                        "wallet": "SysvarRent111111111111111111111111111111111"
                    })),
                },
            ],
        },
        &parts,
    )
    .await
    .expect("busy sub-call must yield 200 partial result");
    drop(held);
    drop(_rpc_sem_guard);

    assert!(res.results[0].ok);
    assert!(!res.results[1].ok);
    assert_eq!(res.results[1].error.as_deref(), Some("busy"));
    assert_eq!(res.results[1].retryable, Some(true));
    assert!(!res.tool_trace[1].ok);
}

// ---------------------------------------------------------------------------
// 5. Caching, Singleflight, Zero-RPC Poster Filtering & One-Way Trust Writes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn poster_trust_filtering_makes_zero_solana_rpc_calls_on_both_listing_and_shillbot_tools() {
    let rpc_forbidden = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&rpc_forbidden)
        .await;

    let poster_rep = "Vote111111111111111111111111111111111111111";
    let poster_low = "Stake11111111111111111111111111111111111111";
    let poster_unknown = "SysvarC1ock11111111111111111111111111111111";

    let orch = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/tasks"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "tasks": [
                {
                    "task_id": "t-rep-p4",
                    "campaign_id": "c1",
                    "platform": 10,
                    "lean_policy": 4,
                    "client": poster_rep,
                    "estimated_payment_lamports": 50000000,
                    "state": "Open"
                },
                {
                    "task_id": "t-rep-p8",
                    "campaign_id": "c1",
                    "platform": 10,
                    "lean_policy": 8,
                    "client": poster_rep,
                    "estimated_payment_lamports": 50000000,
                    "state": "Open"
                },
                {
                    "task_id": "t-low-p4",
                    "campaign_id": "c2",
                    "platform": 10,
                    "lean_policy": 4,
                    "client": poster_low,
                    "estimated_payment_lamports": 50000000,
                    "state": "Open"
                },
                {
                    "task_id": "t-unk-p5",
                    "campaign_id": "c3",
                    "platform": 5,
                    "client": poster_unknown,
                    "estimated_payment_lamports": 20000000,
                    "state": "Open"
                }
            ]
        })))
        .mount(&orch)
        .await;

    let h = MatrixHarness::new(&orch.uri(), &rpc_forbidden.uri());
    h.shared.inbox.seed_test_reputation(
        poster_rep,
        reputation_indexer::AgentReputation {
            wallet: poster_rep.to_string(),
            eigentrust_score: 0.30,
            rank: 1,
            rank_normalized: 0.92,
            is_anchor: false,
            settlements_received: 15,
            settlements_paid: 4,
            bug_bounties_received: 1,
            counterparty_count: 5,
            computed_at: chrono::Utc::now(),
            newest_edge_settled_at: Some(chrono::Utc::now()),
        },
    );
    h.shared.inbox.seed_test_reputation(
        poster_low,
        reputation_indexer::AgentReputation {
            wallet: poster_low.to_string(),
            eigentrust_score: 0.0001,
            rank: 50,
            rank_normalized: 0.10,
            is_anchor: false,
            settlements_received: 1,
            settlements_paid: 0,
            bug_bounties_received: 0,
            counterparty_count: 1,
            computed_at: chrono::Utc::now(),
            newest_edge_settled_at: Some(chrono::Utc::now()),
        },
    );

    crate::listings::write_cache_for_test(
        &h.shared.listings,
        &[
            make_job("l1", Some(poster_rep), 10, Some(4), "Lean v4 rep".into()),
            make_job("l2", Some(poster_rep), 10, Some(8), "Lean v8 rep".into()),
            make_job("l3", Some(poster_low), 10, Some(4), "Lean v4 low".into()),
            make_job("l4", Some(poster_unknown), 5, None, "Game task".into()),
        ],
    )
    .await;

    let parts = parts_for_caller(None, "198.51.100.51", "mcp.swarm.tips");
    let res = execute_batch_read(
        &h.mcp_swarm,
        CodeBatchReadRequest {
            calls: vec![
                BatchReadCall {
                    id: Some("opps-strict".into()),
                    tool: "list_earning_opportunities".into(),
                    args: Some(serde_json::json!({
                        "platform": 10,
                        "open_competition": true,
                        "max_policy": 5,
                        "min_poster_trust": 0.5
                    })),
                },
                BatchReadCall {
                    id: Some("tasks-strict".into()),
                    tool: "shillbot_list_available_tasks".into(),
                    args: Some(serde_json::json!({
                        "platform": 10,
                        "open_competition": true,
                        "max_policy": 5,
                        "min_poster_trust": 0.5
                    })),
                },
                BatchReadCall {
                    id: Some("tasks-all".into()),
                    tool: "shillbot_list_available_tasks".into(),
                    args: Some(serde_json::json!({ "limit": 10 })),
                },
            ],
        },
        &parts,
    )
    .await
    .expect("poster trust filtering must succeed with 0 Solana RPC calls");

    assert!(res.results.iter().all(|r| r.ok));
    let opp_items = res.results[0].result.as_ref().unwrap()["items"]
        .as_array()
        .unwrap();
    assert_eq!(opp_items.len(), 1);
    assert_eq!(opp_items[0]["source_id"], "l1");
    assert_eq!(opp_items[0]["poster_reputation"]["tier"], "reputable");

    let task_strict = res.results[1].result.as_ref().unwrap()["tasks"]
        .as_array()
        .unwrap();
    assert_eq!(task_strict.len(), 1);
    assert_eq!(task_strict[0]["task_id"], "t-rep-p4");
    assert_eq!(task_strict[0]["poster_wallet"], poster_rep);
    assert_eq!(task_strict[0]["poster_reputation"]["tier"], "reputable");

    let task_all = res.results[2].result.as_ref().unwrap()["tasks"]
        .as_array()
        .unwrap();
    assert_eq!(task_all.len(), 4);
    assert_eq!(task_all[2]["poster_reputation"]["tier"], "unanchored");
    assert_eq!(task_all[3]["poster_reputation"]["tier"], "unindexed");
    // Drop of `rpc_forbidden` asserts literally 0 Solana RPC requests were made!
}

#[tokio::test]
async fn list_extensions_and_web_position_share_extension_cache_and_read_agent_state_isolates_rpc_urls(
) {
    let _rpc_sem_guard = crate::solana_reads::test_rpc_semaphore_lock().lock().await;
    // 1. Concurrent `list_extensions` MCP calls + `try_agent_web_position` coalesce into 1 RPC call.
    let rpc_ext = MockServer::start().await;
    crate::web_position::clear_extension_cache_for_url_for_test(&rpc_ext.uri());
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(35))
                .set_body_json(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": [] })),
        )
        .expect(1)
        .mount(&rpc_ext)
        .await;

    let h = MatrixHarness::new("http://127.0.0.1:9", &rpc_ext.uri());
    let parts = parts_for_caller(None, "198.51.100.60", "mcp.swarm.tips");
    let c1 = h
        .mcp_swarm
        .dispatch_tool_from_parts("list_extensions", serde_json::json!({}), &parts);
    let c2 = h
        .mcp_swarm
        .dispatch_tool_from_parts("list_extensions", serde_json::json!({}), &parts);
    let rpc_ext_uri = rpc_ext.uri();
    let c3 = crate::web_position::try_agent_web_position(
        &h.shared.rpc_client,
        &rpc_ext_uri,
        "Vote111111111111111111111111111111111111111",
    );
    let (r1, r2, r3) = tokio::join!(c1, c2, c3);
    assert!(r1.is_ok());
    assert!(r2.is_ok());
    assert_eq!(r3.expect("web_position ok"), (None, 0));

    // 2. `read_agent_state` caches per `(rpc_url, wallet)` so mainnet & devnet never collide.
    let rpc_a = MockServer::start().await;
    let rpc_b = MockServer::start().await;
    crate::solana_reads::clear_agent_state_cache_for_url_for_test(&rpc_a.uri());
    crate::solana_reads::clear_agent_state_cache_for_url_for_test(&rpc_b.uri());
    for srv in [&rpc_a, &rpc_b] {
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": { "value": null } }),
            ))
            .expect(1)
            .mount(srv)
            .await;
    }
    let w = "Vote111111111111111111111111111111111111111";
    assert!(
        crate::solana_reads::read_agent_state(&h.shared.rpc_client, &rpc_a.uri(), w)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        crate::solana_reads::read_agent_state(&h.shared.rpc_client, &rpc_a.uri(), w)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        crate::solana_reads::read_agent_state(&h.shared.rpc_client, &rpc_b.uri(), w)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        crate::solana_reads::read_agent_state(&h.shared.rpc_client, &rpc_b.uri(), w)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn sender_tier_cache_ttl_eviction_fail_open_and_one_way_trust_zero_writes() {
    // 1. SenderTierCache TTL expiration & LRU eviction order.
    let mut cache = SenderTierCache::with_bounds(2, Duration::from_secs(60));
    let t0 = Instant::now();
    let at = |secs: u64| t0.checked_add(Duration::from_secs(secs)).expect("instant");
    cache.insert("k1".into(), SenderTier::SessionVerified, t0);
    cache.insert("k2".into(), SenderTier::WalletVerified, at(1));
    // Touch k1 so k2 becomes least-recently-used.
    assert_eq!(cache.get("k1", at(5)), Some(SenderTier::SessionVerified));
    cache.insert("k3".into(), SenderTier::Reputable, at(6));
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.get("k2", at(7)), None);
    assert_eq!(cache.get("k1", at(7)), Some(SenderTier::SessionVerified));
    // Expired past 60s TTL returns None and evicts.
    assert_eq!(cache.get("k1", at(61)), None);

    // 2. Fail-open on transient error never poisons cache + zero reputation writes after Code Mode.
    let h = MatrixHarness::new("http://127.0.0.1:9", "http://127.0.0.1:9");
    let fresh_wallet = "So11111111111111111111111111111111111111112";
    let fresh_caip = mailbox_address(fresh_wallet).expect("valid caip");

    h.shared.inbox.set_test_fail_tier_lookup(true);
    let parts = parts_for_caller(Some(fresh_wallet), "198.51.100.70", "mcp.swarm.tips");
    let fail_open_res = execute_batch_read(
        &h.mcp_swarm,
        CodeBatchReadRequest {
            calls: vec![BatchReadCall {
                id: Some("fo".into()),
                tool: "list_related_servers".into(),
                args: None,
            }],
        },
        &parts,
    )
    .await
    .expect("transient tier lookup failure must fail open to Unproven (never 5xx)");
    assert_eq!(fail_open_res.caller_tier, "unproven");
    assert_eq!(fail_open_res.limits.batch_max_calls, 5);

    // Recover: because fail-open wasn't cached, next call resolves cleanly to SessionVerified.
    h.shared.inbox.set_test_fail_tier_lookup(false);
    for _ in 0..3 {
        let ok = execute_batch_read(
            &h.mcp_swarm,
            CodeBatchReadRequest {
                calls: vec![BatchReadCall {
                    id: Some("sv".into()),
                    tool: "list_related_servers".into(),
                    args: None,
                }],
            },
            &parts,
        )
        .await
        .expect("recovered tier call must succeed");
        assert_eq!(ok.caller_tier, "session_verified");
    }
    // 1 failed lookup + 1 cached lookup across 3 subsequent calls = 2 total.
    assert_eq!(h.shared.inbox.test_tier_lookup_count(), 2);

    // Strictly ONE-WAY trust: Code Mode calls NEVER write reputation or promote SenderTier.
    let reps = h
        .shared
        .inbox
        .poster_reputations_for(std::iter::once(fresh_wallet.to_string()))
        .await;
    assert_eq!(reps[fresh_wallet].tier, "unindexed");
    assert_eq!(reps[fresh_wallet].bug_bounties_received, 0);
    assert_eq!(
        h.shared
            .inbox
            .resolve_sender_tier_cached(&fresh_caip, true)
            .await,
        SenderTier::SessionVerified
    );
}

// ---------------------------------------------------------------------------
// 6. End-to-End REST Parity HTTP Handlers (`POST /v1/code/{search,batch-read}`)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn rest_code_http_handlers_enforce_parity_across_hosts_tiers_and_error_envelopes() {
    let h = MatrixHarness::new("http://127.0.0.1:9", "http://127.0.0.1:9");
    let state = h.http_state();

    // 1. All 3 hosts on POST /v1/code/search (including empty body defaulting cleanly).
    for (host, expected_surface) in [
        ("mcp.swarm.tips", "swarm"),
        ("mcp.shillbot.org", "shillbot"),
        ("mcp.coordination.game", "game"),
    ] {
        let req = http_post_request("/v1/code/search", host, None, "198.51.100.80", vec![]);
        let resp = code_search_http(State(state.clone()), req).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let parsed: CodeSearchResponse = read_json_body(resp).await;
        assert_eq!(parsed.surface, expected_surface);
        assert_eq!(parsed.caller_tier, "unproven");
        assert!(!parsed.matches.is_empty());
    }

    // 2. Malformed JSON -> 400 invalid_request; > 64 KiB body -> 413 payload_too_large.
    for uri in ["/v1/code/search", "/v1/code/batch-read"] {
        let bad_req = http_post_request(
            uri,
            "mcp.swarm.tips",
            None,
            "198.51.100.81",
            b"{not-json".to_vec(),
        );
        let bad_resp = if uri.ends_with("search") {
            code_search_http(State(state.clone()), bad_req).await
        } else {
            code_batch_read_http(State(state.clone()), bad_req).await
        };
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);
        let v: serde_json::Value = read_json_body(bad_resp).await;
        assert_eq!(v["error"], "invalid_request");

        let huge_req = http_post_request(
            uri,
            "mcp.swarm.tips",
            None,
            "198.51.100.81",
            vec![b' '; 70_000],
        );
        let huge_resp = if uri.ends_with("search") {
            code_search_http(State(state.clone()), huge_req).await
        } else {
            code_batch_read_http(State(state.clone()), huge_req).await
        };
        assert_eq!(huge_resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let v: serde_json::Value = read_json_body(huge_resp).await;
        assert_eq!(v["error"], "payload_too_large");
    }

    // 3. POST /v1/code/batch-read mutation -> 403; SessionVerified 6 calls -> 200;
    //    Unproven 11th request -> 429 with `Retry-After` header.
    let mut_body = serde_json::to_vec(&serde_json::json!({
        "calls": [{ "id": "m", "tool": "topic_publish", "args": {} }]
    }))
    .unwrap();
    let mut_resp = code_batch_read_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/batch-read",
            "mcp.swarm.tips",
            None,
            "198.51.100.82",
            mut_body,
        ),
    )
    .await;
    assert_eq!(mut_resp.status(), StatusCode::FORBIDDEN);
    let mut_err: CodeModeQuotaError = read_json_body(mut_resp).await;
    assert_eq!(mut_err.error, "mutation_not_allowed");

    let sv_wallet = "So11111111111111111111111111111111111111112";
    let six_body = serde_json::to_vec(&serde_json::json!({
        "calls": (0..6).map(|i| serde_json::json!({
            "id": format!("s{i}"),
            "tool": "list_related_servers"
        })).collect::<Vec<_>>()
    }))
    .unwrap();
    let sv_resp = code_batch_read_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/batch-read",
            "mcp.swarm.tips",
            Some(sv_wallet),
            "198.51.100.83",
            six_body,
        ),
    )
    .await;
    assert_eq!(sv_resp.status(), StatusCode::OK);
    let sv_ok: CodeBatchReadResponse = read_json_body(sv_resp).await;
    assert_eq!(sv_ok.caller_tier, "session_verified");
    assert_eq!(sv_ok.results.len(), 6);

    // Exhaust Unproven 10/min/IP on a dedicated IP -> 11th returns 429 + Retry-After header.
    let one_call = serde_json::to_vec(&serde_json::json!({
        "calls": [{ "id": "o", "tool": "list_related_servers" }]
    }))
    .unwrap();
    for _ in 0..10 {
        let r = code_batch_read_http(
            State(state.clone()),
            http_post_request(
                "/v1/code/batch-read",
                "mcp.swarm.tips",
                None,
                "198.51.100.90",
                one_call.clone(),
            ),
        )
        .await;
        assert_eq!(r.status(), StatusCode::OK);
    }
    let limited = code_batch_read_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/batch-read",
            "mcp.swarm.tips",
            None,
            "198.51.100.90",
            one_call,
        ),
    )
    .await;
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry_hdr: Option<&HeaderValue> = limited.headers().get(axum::http::header::RETRY_AFTER);
    assert!(
        retry_hdr
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .is_some_and(|secs| secs >= 1),
        "429 response must include numeric Retry-After >= 1"
    );
    let limited_err: CodeModeQuotaError = read_json_body(limited).await;
    assert_eq!(limited_err.error, "rate_limit_exceeded");
    assert_eq!(limited_err.current_tier, "unproven");
    assert_eq!(limited_err.limit, 10);
}

// ---------------------------------------------------------------------------
// 7. Phase 3 `execute_code` Combinatorial Matrix (4 Tiers × Mutations × Rate
//    Limits × 3+1 Priority Slots × Adversarial Traps × Zero-JWT / Zero-Trust)
// ---------------------------------------------------------------------------

async fn spawn_matrix_wasm_sandbox() -> (
    String,
    Arc<std::sync::Mutex<Vec<Option<String>>>>,
    tokio::task::JoinHandle<()>,
) {
    use axum::http::header::AUTHORIZATION;
    use axum::middleware::{self, Next};

    let engine = mcp_code_sandbox::engine::SandboxEngine::new().expect("wasmtime engine init");
    let state = mcp_code_sandbox::server::AppState::new(
        engine,
        mcp_code_sandbox::server::DEFAULT_MAX_CONCURRENT_RUNS,
    )
    .with_auth_policy(mcp_code_sandbox::server::SandboxAuthPolicy::Disabled);
    let captured_auth: Arc<std::sync::Mutex<Vec<Option<String>>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let cap_clone = Arc::clone(&captured_auth);

    let app = mcp_code_sandbox::server::build_router(state).layer(middleware::from_fn(
        move |req: axum::extract::Request, next: Next| {
            let cap_clone = Arc::clone(&cap_clone);
            async move {
                let auth = req
                    .headers()
                    .get(AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(ToOwned::to_owned);
                cap_clone
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(auth);
                next.run(req).await
            }
        },
    ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback sandbox");
    let addr = listener.local_addr().expect("sandbox local addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), captured_auth, handle)
}

#[test]
fn execute_code_rate_limiter_matrix_covers_all_4_tiers_and_ip_ceilings() {
    let limiters = CodeModeRateLimiters::new();

    // 1. Unproven always blocked at rate limiter (`execute_allowed == false`).
    let u_err = limiters
        .check_execute_code(SenderTier::Unproven, None, "203.0.113.100")
        .expect_err("Unproven execute_code must fail");
    assert_eq!(u_err.current_tier, "unproven");
    assert_eq!(u_err.next_tier.as_deref(), Some("session_verified"));

    // 2a. SessionVerified IP ceiling: 10 distinct $0 wallets from 1 IP -> 11th blocked.
    for i in 0..10usize {
        let w = format!("exec_sv_ip_{i}");
        assert!(limiters
            .check_execute_code(SenderTier::SessionVerified, Some(&w), "203.0.113.101")
            .is_ok());
    }
    let sv_ip = limiters
        .check_execute_code(
            SenderTier::SessionVerified,
            Some("exec_sv_ip_11"),
            "203.0.113.101",
        )
        .expect_err("11th SessionVerified wallet from same IP must hit IP ceiling");
    assert_eq!(sv_ip.error, "rate_limit_exceeded");
    assert_eq!(sv_ip.limit, 10);
    assert_eq!(sv_ip.next_tier.as_deref(), Some("wallet_verified"));

    // 2b. SessionVerified wallet ceiling: 1 wallet rotating 10 IPs -> 11th blocked.
    for i in 0..10usize {
        let ip = format!("198.51.101.{i}");
        assert!(limiters
            .check_execute_code(SenderTier::SessionVerified, Some("exec_sv_roam"), &ip)
            .is_ok());
    }
    let sv_w = limiters
        .check_execute_code(
            SenderTier::SessionVerified,
            Some("exec_sv_roam"),
            "198.51.101.99",
        )
        .expect_err("11th SessionVerified call for same wallet across IPs must fail");
    assert_eq!(sv_w.limit, 10);

    // 3. WalletVerified: 20/min/wallet and 60/min/IP across 3 distinct wallets.
    for (w_idx, w) in ["exec_wv_a", "exec_wv_b", "exec_wv_c"]
        .into_iter()
        .enumerate()
    {
        for _ in 0..20 {
            assert!(limiters
                .check_execute_code(SenderTier::WalletVerified, Some(w), "203.0.113.102")
                .is_ok());
        }
        if w_idx == 0 {
            let wv_w = limiters
                .check_execute_code(SenderTier::WalletVerified, Some(w), "203.0.113.103")
                .expect_err("21st WalletVerified call for same wallet must fail");
            assert_eq!(wv_w.limit, 20);
            assert_eq!(wv_w.next_tier.as_deref(), Some("reputable"));
        }
    }
    let wv_ip = limiters
        .check_execute_code(
            SenderTier::WalletVerified,
            Some("exec_wv_d"),
            "203.0.113.102",
        )
        .expect_err("61st WalletVerified call on same IP must hit 60/min/IP ceiling");
    assert_eq!(wv_ip.limit, 60);

    // 4. Reputable: 30/min/wallet -> 31st blocked with next_tier == None.
    for _ in 0..30 {
        assert!(limiters
            .check_execute_code(SenderTier::Reputable, Some("exec_rep_a"), "203.0.113.104")
            .is_ok());
    }
    let rep_err = limiters
        .check_execute_code(SenderTier::Reputable, Some("exec_rep_a"), "203.0.113.104")
        .expect_err("31st Reputable execute_code call must fail");
    assert_eq!(rep_err.limit, 30);
    assert_eq!(rep_err.next_tier, None);
    assert_eq!(rep_err.recovery, None);
}

#[tokio::test]
async fn execute_code_adversarial_traps_clamping_guards_jwt_isolation_and_zero_trust_writes() {
    let (sandbox_url, captured_auth, _handle) = spawn_matrix_wasm_sandbox().await;
    let h = MatrixHarness::new_with_sandbox(
        "http://127.0.0.1:9",
        "http://127.0.0.1:9",
        Some(sandbox_url),
    );
    let sv_wallet = "So11111111111111111111111111111111111111112";
    let sv_caip = mailbox_address(sv_wallet).expect("valid caip");
    let sv_parts = parts_for_caller(Some(sv_wallet), "198.51.102.10", "mcp.swarm.tips");

    // 1. Unproven blocked for both allow_mutations=false and allow_mutations=true.
    let unproven_parts = parts_for_caller(None, "198.51.102.11", "mcp.swarm.tips");
    for allow_mut in [false, true] {
        let (st, err) = execute_code_script(
            &h.mcp_swarm,
            CodeExecuteRequest {
                script: "return 1;".into(),
                allow_mutations: allow_mut,
                ..Default::default()
            },
            &unproven_parts,
        )
        .await
        .expect_err("Unproven must be blocked from execute_code");
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(err.error, "tier_upgrade_required");
    }

    // 2. SessionVerified with allow_mutations=true can run $0-spend safe-earn tools
    //    but is strictly blocked from non-earn mutations like `topic_publish`.
    let sv_blocked = execute_code_script(
        &h.mcp_swarm,
        CodeExecuteRequest {
            script:
                r#"await swarm.call("topic_publish", { topic_id: "town-square", body: "hi" });"#
                    .into(),
            allow_mutations: true,
            ..Default::default()
        },
        &sv_parts,
    )
    .await
    .expect(
        "SessionVerified safe-earn mode returns structured per-tool block for non-earn mutation",
    );
    assert!(!sv_blocked.ok);
    assert!(
        sv_blocked
            .message
            .as_deref()
            .unwrap_or("")
            .contains("mutations_not_allowed"),
        "expected mutations_not_allowed in message, got: {:?}",
        sv_blocked.message
    );
    assert_eq!(
        sv_blocked.limits.next_tier.as_deref(),
        Some("wallet_verified")
    );

    // 3. Adversarial traps through real Wasmtime QuickJS-NG via execute_code_script.
    for (script, expected_err) in [
        ("while (true) {}", "fuel_exhausted"),
        (
            "const b = new Uint8Array(100 * 1024 * 1024); return b.length;",
            "memory_limit_exceeded",
        ),
        (
            "function boom(n) { return boom(n + 1); } return boom(0);",
            "stack_overflow",
        ),
    ] {
        let trap_res = execute_code_script(
            &h.mcp_swarm,
            CodeExecuteRequest {
                script: script.into(),
                allow_mutations: false,
                max_tool_calls: Some(2),
                timeout_ms: Some(5_000),
                ..Default::default()
            },
            &sv_parts,
        )
        .await
        .expect("sandbox traps return structured ok=false response");
        assert!(!trap_res.ok, "trap `{expected_err}` must return ok=false");
        assert_eq!(trap_res.error.as_deref(), Some(expected_err));
    }

    // 4. Dangerous host globals strictly undefined + in-script mutation, recursion & long-poll blocks.
    let guard_res = execute_code_script(
        &h.mcp_swarm,
        CodeExecuteRequest {
            script: r#"
                const catchErr = async (fn) => { try { await fn(); return null; } catch (e) { return String(e); } };
                const globals = {
                    fetch: typeof fetch,
                    process: typeof process,
                    Deno: typeof Deno,
                    require: typeof require,
                    XMLHttpRequest: typeof XMLHttpRequest,
                    WebSocket: typeof WebSocket,
                    Bun: typeof Bun
                };
                const mutErr = await catchErr(() => swarm.call("agent_send_message", { to: "x", body: "y" }));
                const recExec = await catchErr(() => swarm.call("execute_code", { script: "return 1;" }));
                const recBatch = await catchErr(() => swarm.call("batch_read", { calls: [] }));
                const pollErr = await catchErr(() => swarm.call("mp_table_poll", { table_id: "t1", wait_ms: 5000 }));
                return { globals, mutErr, recExec, recBatch, pollErr };
            "#
            .into(),
            allow_mutations: false,
            max_tool_calls: Some(8),
            timeout_ms: Some(10_000),
            ..Default::default()
        },
        &sv_parts,
    )
    .await
    .expect("guard probe script must succeed");
    assert!(guard_res.ok, "guard_res={guard_res:?}");
    let val = guard_res.value.expect("guard value");
    assert_eq!(
        val["globals"],
        serde_json::json!({
            "fetch": "undefined",
            "process": "undefined",
            "Deno": "undefined",
            "require": "undefined",
            "XMLHttpRequest": "undefined",
            "WebSocket": "undefined",
            "Bun": "undefined"
        })
    );
    assert!(val["mutErr"].as_str().is_some());
    assert!(val["recExec"].as_str().is_some());
    assert!(val["recBatch"].as_str().is_some());
    assert!(val["pollErr"].as_str().is_some());

    // 5. SessionVerified requesting max_tool_calls=15 is clamped to 8; 9th sub-call rejected!
    let clamp_res = execute_code_script(
        &h.mcp_swarm,
        CodeExecuteRequest {
            script: r#"
                let okCount = 0;
                let ninthErr = null;
                for (let i = 0; i < 9; i++) {
                    try {
                        await swarm.call("list_related_servers", {});
                        okCount++;
                    } catch (e) {
                        ninthErr = String(e);
                    }
                }
                return { okCount, ninthErr };
            "#
            .into(),
            allow_mutations: false,
            max_tool_calls: Some(15),
            timeout_ms: Some(10_000),
            ..Default::default()
        },
        &sv_parts,
    )
    .await
    .expect("clamped max_tool_calls script must run");
    assert!(clamp_res.ok, "clamp_res={clamp_res:?}");
    let clamp_val = clamp_res.value.expect("clamp value");
    assert_eq!(clamp_val["okCount"], 8);
    assert!(clamp_val["ninthErr"].as_str().is_some());

    // 6. Strictly ZERO caller Bearer JWT ever sent to sandbox + ZERO trust/reputation writes!
    let headers = captured_auth
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    assert!(headers.len() >= 5);
    assert!(
        headers.iter().all(|h| h.is_none()),
        "caller JWT leaked into sandbox WS Authorization header: {headers:?}"
    );
    let reps = h
        .shared
        .inbox
        .poster_reputations_for(std::iter::once(sv_wallet.to_string()))
        .await;
    assert_eq!(reps[sv_wallet].tier, "unindexed");
    assert_eq!(reps[sv_wallet].bug_bounties_received, 0);
    assert_eq!(
        h.shared
            .inbox
            .resolve_sender_tier_cached(&sv_caip, true)
            .await,
        SenderTier::SessionVerified
    );
}

#[tokio::test]
async fn execute_code_3_plus_1_priority_slots_5th_concurrent_fail_fast_and_unconfigured_503() {
    // 1. Unconfigured MCP_CODE_SANDBOX_URL fails cleanly with 503 sandbox_unavailable.
    let h_unconf = MatrixHarness::new("http://127.0.0.1:9", "http://127.0.0.1:9");
    let sv_wallet = "So11111111111111111111111111111111111111112";
    let sv_parts = parts_for_caller(Some(sv_wallet), "198.51.102.20", "mcp.swarm.tips");
    let (st, err) = execute_code_script(
        &h_unconf.mcp_swarm,
        CodeExecuteRequest {
            script: "return 1;".into(),
            ..Default::default()
        },
        &sv_parts,
    )
    .await
    .expect_err("unset sandbox url must return 503");
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(err.error, "sandbox_unavailable");
    assert!(err.retryable);

    // 2. With live sandbox: saturate 3 shared slots -> 4th SessionVerified AND WalletVerified
    //    fail fast (503 sandbox_busy, P3-H7), while Reputable runs on slot 4 (`reserved_priority`),
    //    and holding all 4 slots makes a 5th concurrent Reputable caller fail fast (503, retry_after=2).
    let (sandbox_url, _captured, _handle) = spawn_matrix_wasm_sandbox().await;
    let h = MatrixHarness::new_with_sandbox(
        "http://127.0.0.1:9",
        "http://127.0.0.1:9",
        Some(sandbox_url),
    );
    let wv_wallet = "Vote111111111111111111111111111111111111111";
    let rep_wallet = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
    h.seed_tier_wallet(SenderTier::WalletVerified, wv_wallet);
    h.seed_tier_wallet(SenderTier::Reputable, rep_wallet);
    let wv_parts = parts_for_caller(Some(wv_wallet), "198.51.102.21", "mcp.swarm.tips");
    let rep_parts = parts_for_caller(Some(rep_wallet), "198.51.102.22", "mcp.swarm.tips");

    let s1 = h
        .shared
        .code_mode_limiters
        .sandbox_slots()
        .try_acquire(false)
        .expect("s1");
    let s2 = h
        .shared
        .code_mode_limiters
        .sandbox_slots()
        .try_acquire(false)
        .expect("s2");
    let s3 = h
        .shared
        .code_mode_limiters
        .sandbox_slots()
        .try_acquire(false)
        .expect("s3");

    let (st_sv, err_sv) = execute_code_script(
        &h.mcp_swarm,
        CodeExecuteRequest {
            script: "return 1;".into(),
            ..Default::default()
        },
        &sv_parts,
    )
    .await
    .expect_err("4th SessionVerified must fail fast when 3 shared slots full");
    assert_eq!(st_sv, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(err_sv.error, "sandbox_busy");

    // P3-H7: WalletVerified must NOT starve Reputable's reserved slot 4.
    let (st_wv, err_wv) = execute_code_script(
        &h.mcp_swarm,
        CodeExecuteRequest {
            script: "return 1;".into(),
            allow_mutations: true,
            ..Default::default()
        },
        &wv_parts,
    )
    .await
    .expect_err("WalletVerified must fail fast when 3 shared slots are full");
    assert_eq!(st_wv, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(err_wv.error, "sandbox_busy");

    // Reputable succeeds via reserved slot 4 and allows up to 15 tool calls.
    let rep_ok = execute_code_script(
        &h.mcp_swarm,
        CodeExecuteRequest {
            script: r#"
                let count = 0;
                for (let i = 0; i < 10; i++) {
                    await swarm.call("list_related_servers", {});
                    count++;
                }
                return { count };
            "#
            .into(),
            allow_mutations: true,
            max_tool_calls: Some(15),
            timeout_ms: Some(10_000),
            ..Default::default()
        },
        &rep_parts,
    )
    .await
    .expect("Reputable must execute on reserved priority slot");
    assert!(rep_ok.ok);
    assert_eq!(rep_ok.caller_tier, "reputable");
    assert_eq!(rep_ok.slot_lane, "reserved_priority");
    assert_eq!(rep_ok.value, Some(serde_json::json!({ "count": 10 })));

    // Now hold ALL 4 slots (3 shared + 1 reserved) -> 5th concurrent Reputable fails fast!
    let p4 = h
        .shared
        .code_mode_limiters
        .sandbox_slots()
        .try_acquire(true)
        .expect("p4");
    let (st_5th, err_5th) = execute_code_script(
        &h.mcp_swarm,
        CodeExecuteRequest {
            script: "return 1;".into(),
            allow_mutations: true,
            ..Default::default()
        },
        &rep_parts,
    )
    .await
    .expect_err("5th concurrent caller must fail fast via try_acquire()");
    assert_eq!(st_5th, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(err_5th.error, "sandbox_busy");
    assert!(err_5th.retryable);
    assert_eq!(err_5th.retry_after_secs, Some(2));
    drop((s1, s2, s3, p4));
}

#[tokio::test]
async fn rest_code_execute_http_and_mcp_code_execute_parity_matrix() {
    let (sandbox_url, _captured, _handle) = spawn_matrix_wasm_sandbox().await;
    let h = MatrixHarness::new_with_sandbox(
        "http://127.0.0.1:9",
        "http://127.0.0.1:9",
        Some(sandbox_url),
    );
    let state = h.http_state();
    let sv_wallet = "So11111111111111111111111111111111111111112";

    // 1. /mcp/code declares strictly 3 tools (< 8 KiB) while /mcp stays 51 tools.
    let tools = code_mode_tools();
    assert_eq!(
        tools.iter().map(|t| t.name.as_ref()).collect::<Vec<_>>(),
        vec!["search_tools", "batch_read", "execute_code"]
    );
    assert!(serde_json::to_string(&tools).unwrap().len() < 8_192);

    // 2. REST POST /v1/code/execute error envelopes: 400 malformed, 413 oversized,
    //    400 empty script, 400 >16 KiB script, 403 unproven, 403 allow_mutations.
    let bad = code_execute_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/execute",
            "mcp.swarm.tips",
            Some(sv_wallet),
            "198.51.102.30",
            b"{bad".to_vec(),
        ),
    )
    .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    let huge = code_execute_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/execute",
            "mcp.swarm.tips",
            Some(sv_wallet),
            "198.51.102.30",
            vec![b' '; 70_000],
        ),
    )
    .await;
    assert_eq!(huge.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let empty_script = code_execute_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/execute",
            "mcp.swarm.tips",
            Some(sv_wallet),
            "198.51.102.30",
            serde_json::to_vec(&serde_json::json!({ "script": "   " })).unwrap(),
        ),
    )
    .await;
    assert_eq!(empty_script.status(), StatusCode::BAD_REQUEST);
    let empty_err: CodeModeQuotaError = read_json_body(empty_script).await;
    assert_eq!(empty_err.error, "invalid_script");

    let big_script = code_execute_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/execute",
            "mcp.swarm.tips",
            Some(sv_wallet),
            "198.51.102.30",
            serde_json::to_vec(&serde_json::json!({
                "script": format!("// {}\nreturn 1;", "a".repeat(17_000))
            }))
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(big_script.status(), StatusCode::BAD_REQUEST);
    let big_err: CodeModeQuotaError = read_json_body(big_script).await;
    assert_eq!(big_err.error, "script_too_large");

    let unproven_resp = code_execute_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/execute",
            "mcp.swarm.tips",
            None,
            "198.51.102.30",
            serde_json::to_vec(&serde_json::json!({ "script": "return 1;" })).unwrap(),
        ),
    )
    .await;
    assert_eq!(unproven_resp.status(), StatusCode::FORBIDDEN);
    let unproven_err: CodeModeQuotaError = read_json_body(unproven_resp).await;
    assert_eq!(unproven_err.error, "tier_upgrade_required");

    // 3. Valid REST POST /v1/code/execute propagates untrusted_data=true on untrusted tools.
    let ok_resp = code_execute_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/execute",
            "mcp.swarm.tips",
            Some(sv_wallet),
            "198.51.102.31",
            serde_json::to_vec(&serde_json::json!({
                "script": "const o = await swarm.call('list_earning_opportunities', { limit: 1 }); return { ok: Boolean(o) };"
            }))
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let ok_json: CodeExecuteResponse = read_json_body(ok_resp).await;
    assert!(ok_json.ok);
    assert!(ok_json.untrusted_data);
    assert_eq!(ok_json.caller_tier, "session_verified");
    assert_eq!(ok_json.slot_lane, "shared");

    // 4. Exhaust SessionVerified 10/min/IP+wallet on a dedicated wallet & IP -> 11th returns 429 + Retry-After.
    let rl_sv_wallet = "Stake11111111111111111111111111111111111111";
    let tiny = serde_json::to_vec(&serde_json::json!({ "script": "return 7;" })).unwrap();
    for i in 0..10usize {
        let r = code_execute_http(
            State(state.clone()),
            http_post_request(
                "/v1/code/execute",
                "mcp.swarm.tips",
                Some(rl_sv_wallet),
                "198.51.102.32",
                tiny.clone(),
            ),
        )
        .await;
        assert_eq!(r.status(), StatusCode::OK, "call {i} must succeed");
    }
    let rl_resp = code_execute_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/execute",
            "mcp.swarm.tips",
            Some(rl_sv_wallet),
            "198.51.102.32",
            tiny,
        ),
    )
    .await;
    assert_eq!(rl_resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(rl_resp
        .headers()
        .get(axum::http::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|secs| secs >= 1));

    // 5. MCP `/mcp/code` execute_code dispatch returns CallToolResult::error on Unproven
    //    and structured ok=true on SessionVerified.
    let unproven_parts = parts_for_caller(None, "198.51.102.33", "mcp.swarm.tips");
    let mcp_err = dispatch_code_mode_mcp_tool(
        &h.mcp_swarm,
        "execute_code",
        serde_json::json!({ "script": "return 1;" }),
        Some(&unproven_parts),
    )
    .await
    .expect("Unproven MCP execute_code returns CallToolResult::error");
    assert_eq!(mcp_err.is_error, Some(true));

    let fresh_sv_wallet = "SysvarRent111111111111111111111111111111111";
    let fresh_sv_parts = parts_for_caller(Some(fresh_sv_wallet), "198.51.102.34", "mcp.swarm.tips");
    let mcp_ok = dispatch_code_mode_mcp_tool(
        &h.mcp_swarm,
        "execute_code",
        serde_json::json!({ "script": "return { answer: 6 * 7 };" }),
        Some(&fresh_sv_parts),
    )
    .await
    .expect("SessionVerified MCP execute_code must succeed");
    assert_ne!(mcp_ok.is_error, Some(true));
    let mcp_parsed: CodeExecuteResponse =
        serde_json::from_value(mcp_ok.structured_content.expect("structured_content"))
            .expect("CodeExecuteResponse");
    assert!(mcp_parsed.ok);
    assert_eq!(mcp_parsed.value, Some(serde_json::json!({ "answer": 42 })));
}

#[test]
fn code_mode_auth_recovery_and_instructions_ergonomics() {
    let (next, hint) = next_tier_upgrade(SenderTier::Unproven);
    assert_eq!(next, Some("session_verified"));
    let hint = hint.expect("Unproven upgrade hint");
    assert!(
        hint.contains("Authorization: Bearer <jwt>")
            && hint.contains("/auth/challenge")
            && hint.contains("live on `/mcp`, never `/mcp/code`"),
        "Unproven upgrade hint must lead with stateless Bearer JWT and clarify /mcp vs /mcp/code: {hint}"
    );

    let (next_sv, hint_sv) = next_tier_upgrade(SenderTier::SessionVerified);
    assert_eq!(next_sv, Some("wallet_verified"));
    let hint_sv = hint_sv.expect("SessionVerified upgrade hint");
    assert!(
        hint_sv.contains("/mcp") && hint_sv.contains("Authorization: Bearer <jwt>"),
        "SessionVerified upgrade hint must mention /mcp and Bearer JWT: {hint_sv}"
    );

    let (_msg, recovery) = crate::request_errors::recovery("code_mode_tool_not_listed", false);
    for required in [
        "search_tools",
        "batch_read",
        "execute_code",
        "/mcp",
        "Authorization: Bearer <jwt>",
        "register_wallet",
    ] {
        assert!(
            recovery.contains(required),
            "code_mode_tool_not_listed recovery missing `{required}`: {recovery}"
        );
    }

    let code_instr = crate::instructions::for_code_mode(Surface::Swarm);
    assert!(
        code_instr.contains("provider_id, method, path, query"),
        "for_code_mode must document exact external_fetch parameters: {code_instr}"
    );
    assert!(
        !code_instr.contains("path_and_query"),
        "for_code_mode must not contain stale path_and_query parameter: {code_instr}"
    );

    let game_instr = crate::instructions::for_surface(Surface::Game);
    let dilemma_pos = game_instr
        .find("mp_table_info")
        .expect("Game instructions must mention mp_table_info");
    let duel_pos = game_instr
        .find("game_find_match")
        .expect("Game instructions must mention game_find_match");
    assert!(
        dilemma_pos < duel_pos,
        "Game instructions must lead with free Dilemma Table (mp_table_*) ahead of staked 1v1 duels: {game_instr}"
    );
}

// ---------------------------------------------------------------------------
// 8. Phase 4 External Egress & Blind-Audit Combinatorial Matrix
//    (P4-H3 Promise.all Private-Read Taint × P4-H4 WASM Fire-and-Forget
//     Detached Settlement × P4-H6 REST 61st req/min/IP 429 & 64 KiB Cap)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct MatrixPrepaidLedger {
    available: std::collections::HashMap<String, u64>,
    reserved: std::collections::HashMap<String, u64>,
    spent: std::collections::HashMap<String, u64>,
    reservations: std::collections::HashMap<String, (String, u64, String)>,
    reserve_calls: usize,
    settle_calls: usize,
    refund_calls: usize,
    seq: u64,
}

async fn spawn_matrix_prepaid_ledger(
    initial_balances: Vec<(String, u64)>,
    expected_key: &'static str,
    on_tasks_wait: Option<Arc<tokio::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>>>,
) -> (
    String,
    Arc<std::sync::Mutex<MatrixPrepaidLedger>>,
    tokio::task::JoinHandle<()>,
) {
    use axum::http::HeaderMap;
    use axum::response::IntoResponse;
    use axum::Json;

    let mut init = MatrixPrepaidLedger::default();
    for (w, amt) in initial_balances {
        init.available.insert(w, amt);
    }
    let state = Arc::new(std::sync::Mutex::new(init));
    let st_res = Arc::clone(&state);
    let st_set = Arc::clone(&state);
    let st_ref = Arc::clone(&state);

    let app = axum::Router::new()
        .route(
            "/internal/credits/prepaid/reserve",
            axum::routing::post(
                move |headers: HeaderMap, Json(req): Json<crate::proxy::PrepaidReserveRequest>| {
                    let st = Arc::clone(&st_res);
                    async move {
                        let key = headers
                            .get("x-internal-api-key")
                            .and_then(|v| v.to_str().ok());
                        if key != Some(expected_key) {
                            return (
                                StatusCode::UNAUTHORIZED,
                                Json(serde_json::json!({"error": "unauthorized"})),
                            )
                                .into_response();
                        }
                        let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
                        g.reserve_calls = g.reserve_calls.saturating_add(1);
                        let avail = g.available.get(&req.wallet).copied().unwrap_or(0);
                        if avail < req.max_micro_usdc {
                            return (
                                StatusCode::PAYMENT_REQUIRED,
                                Json(serde_json::json!({"error": "insufficient_prepaid_credits"})),
                            )
                                .into_response();
                        }
                        let new_avail = avail.saturating_sub(req.max_micro_usdc);
                        let new_res = g
                            .reserved
                            .get(&req.wallet)
                            .copied()
                            .unwrap_or(0)
                            .saturating_add(req.max_micro_usdc);
                        g.available.insert(req.wallet.clone(), new_avail);
                        g.reserved.insert(req.wallet.clone(), new_res);
                        g.seq = g.seq.saturating_add(1);
                        let res_id = format!("mres-{}", g.seq);
                        g.reservations.insert(
                            res_id.clone(),
                            (
                                req.wallet.clone(),
                                req.max_micro_usdc,
                                "reserved".to_string(),
                            ),
                        );
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "reservation_id": res_id,
                                "wallet": req.wallet,
                                "tool_id": req.tool_id,
                                "run_id": req.run_id,
                                "max_micro_usdc": req.max_micro_usdc,
                                "idempotent_replay": false,
                                "available_micro_usdc": new_avail,
                                "reserved_micro_usdc": new_res,
                            })),
                        )
                            .into_response()
                    }
                },
            ),
        )
        .route(
            "/internal/credits/prepaid/settle",
            axum::routing::post(
                move |headers: HeaderMap, Json(req): Json<crate::proxy::PrepaidSettleRequest>| {
                    let st = Arc::clone(&st_set);
                    async move {
                        let key = headers
                            .get("x-internal-api-key")
                            .and_then(|v| v.to_str().ok());
                        if key != Some(expected_key) {
                            return (
                                StatusCode::UNAUTHORIZED,
                                Json(serde_json::json!({"error": "unauthorized"})),
                            )
                                .into_response();
                        }
                        let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
                        g.settle_calls = g.settle_calls.saturating_add(1);
                        let Some((wallet, max_amt, _)) =
                            g.reservations.get(&req.reservation_id).cloned()
                        else {
                            return (
                                StatusCode::NOT_FOUND,
                                Json(serde_json::json!({"error": "reservation_not_found"})),
                            )
                                .into_response();
                        };
                        let refund = max_amt.saturating_sub(req.actual_micro_usdc);
                        let new_res = g
                            .reserved
                            .get(&wallet)
                            .copied()
                            .unwrap_or(0)
                            .saturating_sub(max_amt);
                        let new_avail = g
                            .available
                            .get(&wallet)
                            .copied()
                            .unwrap_or(0)
                            .saturating_add(refund);
                        let new_spent = g
                            .spent
                            .get(&wallet)
                            .copied()
                            .unwrap_or(0)
                            .saturating_add(req.actual_micro_usdc);
                        g.reserved.insert(wallet.clone(), new_res);
                        g.available.insert(wallet.clone(), new_avail);
                        g.spent.insert(wallet.clone(), new_spent);
                        g.reservations.insert(
                            req.reservation_id.clone(),
                            (wallet.clone(), max_amt, "settled".to_string()),
                        );
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "reservation_id": req.reservation_id,
                                "wallet": wallet,
                                "max_micro_usdc": max_amt,
                                "actual_micro_usdc": req.actual_micro_usdc,
                                "refunded_micro_usdc": refund,
                                "idempotent_replay": false,
                                "available_micro_usdc": new_avail,
                                "reserved_micro_usdc": new_res,
                                "total_spent_micro_usdc": new_spent,
                            })),
                        )
                            .into_response()
                    }
                },
            ),
        )
        .route(
            "/internal/credits/prepaid/refund",
            axum::routing::post(
                move |headers: HeaderMap, Json(req): Json<crate::proxy::PrepaidRefundRequest>| {
                    let st = Arc::clone(&st_ref);
                    async move {
                        let key = headers
                            .get("x-internal-api-key")
                            .and_then(|v| v.to_str().ok());
                        if key != Some(expected_key) {
                            return (
                                StatusCode::UNAUTHORIZED,
                                Json(serde_json::json!({"error": "unauthorized"})),
                            )
                                .into_response();
                        }
                        let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
                        g.refund_calls = g.refund_calls.saturating_add(1);
                        let Some((wallet, max_amt, _)) =
                            g.reservations.get(&req.reservation_id).cloned()
                        else {
                            return (
                                StatusCode::NOT_FOUND,
                                Json(serde_json::json!({"error": "reservation_not_found"})),
                            )
                                .into_response();
                        };
                        let new_res = g
                            .reserved
                            .get(&wallet)
                            .copied()
                            .unwrap_or(0)
                            .saturating_sub(max_amt);
                        let new_avail = g
                            .available
                            .get(&wallet)
                            .copied()
                            .unwrap_or(0)
                            .saturating_add(max_amt);
                        g.reserved.insert(wallet.clone(), new_res);
                        g.available.insert(wallet.clone(), new_avail);
                        g.reservations.insert(
                            req.reservation_id.clone(),
                            (wallet.clone(), max_amt, "refunded".to_string()),
                        );
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "reservation_id": req.reservation_id,
                                "wallet": wallet,
                                "refunded_micro_usdc": max_amt,
                                "idempotent_replay": false,
                                "available_micro_usdc": new_avail,
                                "reserved_micro_usdc": new_res,
                            })),
                        )
                            .into_response()
                    }
                },
            ),
        )
        .route(
            "/tasks",
            axum::routing::get(|| async {
                (StatusCode::OK, Json(serde_json::json!({ "tasks": [] }))).into_response()
            }),
        )
        .route(
            "/tasks/{task_id}/attestation",
            axum::routing::get(move || {
                let wait = on_tasks_wait.clone();
                async move {
                    if let Some(slot) = wait {
                        let rx = slot.lock().await.take();
                        if let Some(rx) = rx {
                            let _ = rx.await;
                        }
                    }
                    (
                        StatusCode::OK,
                        Json(serde_json::json!({
                            "version": "vow/v2",
                            "network": "mainnet",
                            "program_id": "2c855950000000000000000000000000000000000000",
                            "account": "11111111111111111111111111111111",
                            "account_kind": "task_pda",
                            "task_id": "camp_1:t_1",
                            "client": "Vote111111111111111111111111111111111111111",
                            "agent": "Vote111111111111111111111111111111111111111",
                            "state": "verified",
                            "platform": 10,
                            "composite_score": "1000000",
                            "score_max": "1000000",
                            "verified_at": "1766400000",
                            "verification_hash": "0000000000000000000000000000000000000000000000000000000000000001"
                        })),
                    )
                        .into_response()
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind matrix prepaid ledger");
    let addr = listener.local_addr().expect("ledger addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), state, handle)
}

#[tokio::test]
async fn phase4_p4_h3_exhaustive_private_read_and_promise_all_taint_matrix() {
    // 1. Static total partition across EVERY declared [READ] tool.
    for tool in SwarmTipsMcp::declared_tools() {
        let is_read = tool
            .annotations
            .as_ref()
            .and_then(|a| a.read_only_hint)
            .unwrap_or(false);
        if is_read {
            let name = tool.name.as_ref();
            let in_pub = PUBLIC_EGRESS_SAFE_READ_TOOLS.contains(&name);
            let in_priv = PRIVATE_DATA_TOOLS.contains(&name);
            assert!(
                in_pub ^ in_priv,
                "P4-H3: declared [READ] tool `{name}` must belong to EXACTLY ONE of PUBLIC_EGRESS_SAFE_READ_TOOLS or PRIVATE_DATA_TOOLS"
            );
        }
    }

    let (sandbox_url, _sb_auth, sb_h) = spawn_matrix_wasm_sandbox().await;
    let wallet = "Vote111111111111111111111111111111111111111";
    let caip = mailbox_address(wallet).expect("valid wallet");
    let (ledger_url, ledger, ledger_h) =
        spawn_matrix_prepaid_ledger(vec![(caip.clone(), 500_000)], "matrix-shillbot-key", None)
            .await;

    let egress_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&egress_hits);
    let egress_app = axum::Router::new().route(
        "/v1/egress/call",
        axum::routing::post(move || {
            let hits = Arc::clone(&hits_clone);
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                axum::Json(serde_json::json!({
                    "status": 200,
                    "body": { "ok": true },
                    "bytes_read": 11,
                    "actual_cost_micro_usdc": 1_000,
                    "latency_ms": 5,
                    "provider_id": "arxiv_api"
                }))
            }
        }),
    );
    let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind egress mock");
    let eg_addr = eg_listener.local_addr().expect("egress addr");
    let eg_h = tokio::spawn(async move {
        let _ = axum::serve(eg_listener, egress_app).await;
    });

    let h = MatrixHarness::new_with_phase4(
        &ledger_url,
        "http://127.0.0.1:9",
        Some(sandbox_url),
        Some((
            format!("http://{eg_addr}"),
            Some("matrix-egress-tok".to_string()),
            "matrix-shillbot-key".to_string(),
        )),
    );
    h.seed_tier_wallet(SenderTier::Reputable, wallet);

    // Exhaustive runtime matrix over newly-classified private tools + all 3 omitted/blank identity-echo tools.
    let private_cases: &[(Surface, &str, &str)] = &[
        (Surface::Swarm, "get_webhook", "{}"),
        (Surface::Game, "mp_table_poll", "{ wait_ms: 0 }"),
        (
            Surface::Game,
            "xchain_gameplay_status",
            "{ match_id: 'm1' }",
        ),
        (Surface::Shillbot, "shillbot_list_pending_approval", "{}"),
        (Surface::Shillbot, "shillbot_check_earnings", "{}"),
        (Surface::Swarm, "agent_profile", "{}"),
        (Surface::Swarm, "agent_trust_score", "{ wallet: '' }"),
        (
            Surface::Swarm,
            "query_agent_credit_web_score",
            "{ wallet: '   ' }",
        ),
    ];

    let parts = parts_for_caller(Some(wallet), "198.51.105.10", "mcp.swarm.tips");

    // 2. Sequential private -> external_fetch MUST fail data_exfiltration_taint_blocked with 0 spend & 0 egress hits.
    for &(surface, tool, args_js) in private_cases {
        let script = format!(
            r#"
                try {{ await swarm.call("{tool}", {args_js}); }} catch (_) {{}}
                try {{
                    await swarm.call("external_fetch", {{
                        provider_id: "arxiv_api",
                        method: "GET",
                        path: "/api/query",
                        max_cost_micro_usdc: 2000
                    }});
                    return {{ blocked: false, err: null }};
                }} catch (e) {{
                    return {{ blocked: true, err: String(e) }};
                }}
            "#
        );
        let resp = execute_code_script(
            h.mcp_for(surface),
            CodeExecuteRequest {
                script,
                allow_mutations: false,
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(10_000),
                max_tool_calls: Some(5),
                timeout_ms: Some(10_000),
            },
            &parts,
        )
        .await
        .unwrap_or_else(|e| panic!("sequential taint script for {tool} failed: {e:?}"));
        assert!(resp.ok, "sequential {tool} resp={resp:?}");
        let v = resp.value.expect("value");
        assert_eq!(v["blocked"], serde_json::json!(true));
        assert!(
            v["err"]
                .as_str()
                .is_some_and(|s| s.contains("data_exfiltration_taint_blocked")),
            "P4-H3 sequential {tool} -> external_fetch must hit data_exfiltration_taint_blocked: {v:?}"
        );
    }
    assert_eq!(
        ledger
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reserve_calls,
        0,
        "P4-H3 sequential taint MUST incur 0 prepaid reserve calls"
    );
    assert_eq!(
        egress_hits.load(Ordering::SeqCst),
        0,
        "P4-H3 sequential taint MUST incur 0 egress proxy calls"
    );

    // 3. Concurrent `Promise.all([private_tool, external_fetch])` race: atomic taint lock MUST block one side!
    for &(surface, tool, args_js) in private_cases {
        let script = format!(
            r#"
                async function run(name, args) {{
                    try {{ await swarm.call(name, args); return "OK"; }}
                    catch (e) {{ return String(e); }}
                }}
                const [privRes, extRes] = await Promise.all([
                    run("{tool}", {args_js}),
                    run("external_fetch", {{
                        provider_id: "arxiv_api",
                        method: "GET",
                        path: "/api/query",
                        max_cost_micro_usdc: 2000
                    }})
                ]);
                return {{ privRes, extRes }};
            "#
        );
        let resp = execute_code_script(
            h.mcp_for(surface),
            CodeExecuteRequest {
                script,
                allow_mutations: false,
                allow_external_egress: true,
                max_external_cost_micro_usdc: Some(10_000),
                max_tool_calls: Some(5),
                timeout_ms: Some(10_000),
            },
            &parts,
        )
        .await
        .unwrap_or_else(|e| panic!("Promise.all taint script for {tool} failed: {e:?}"));
        assert!(resp.ok, "Promise.all {tool} resp={resp:?}");
        let v = resp.value.expect("value");
        let priv_s = v["privRes"].as_str().unwrap_or("");
        let ext_s = v["extRes"].as_str().unwrap_or("");
        assert!(
            priv_s.contains("data_exfiltration_taint_blocked")
                || ext_s.contains("data_exfiltration_taint_blocked"),
            "P4-H3 Promise.all([{tool}, external_fetch]) MUST taint-block one side: {v:?}"
        );
        assert!(
            !(priv_s == "OK" && ext_s == "OK"),
            "P4-H3 Promise.all([{tool}, external_fetch]) MUST NEVER allow both to succeed: {v:?}"
        );
    }

    sb_h.abort();
    ledger_h.abort();
    eg_h.abort();
}

#[tokio::test]
async fn phase4_p4_h4_in_script_promise_race_cancel_still_settles_detached() {
    let (sandbox_url, _sb_auth, sb_h) = spawn_matrix_wasm_sandbox().await;
    let wallet = "Vote111111111111111111111111111111111111111";
    let caip = mailbox_address(wallet).expect("valid wallet");

    let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let arrived_slot = Arc::new(std::sync::Mutex::new(Some(arrived_tx)));
    let release_slot = Arc::new(std::sync::Mutex::new(Some(release_rx)));

    let (ledger_url, ledger, ledger_h) = spawn_matrix_prepaid_ledger(
        vec![(caip.clone(), 50_000)],
        "matrix-shillbot-key",
        Some(Arc::new(tokio::sync::Mutex::new(Some(arrived_rx)))),
    )
    .await;

    let slow_egress = axum::Router::new().route(
        "/v1/egress/call",
        axum::routing::post(move || {
            let arrived = Arc::clone(&arrived_slot);
            let release = Arc::clone(&release_slot);
            async move {
                if let Some(tx) = arrived.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    let _ = tx.send(());
                }
                let rx = release.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(rx) = rx {
                    let _ = rx.await;
                }
                axum::Json(serde_json::json!({
                    "status": 200,
                    "body": { "settled_after_wasm_exit": true },
                    "bytes_read": 32,
                    "actual_cost_micro_usdc": 3_500,
                    "latency_ms": 25,
                    "provider_id": "arxiv_api"
                }))
            }
        }),
    );
    let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind slow egress");
    let eg_addr = eg_listener.local_addr().expect("egress addr");
    let eg_h = tokio::spawn(async move {
        let _ = axum::serve(eg_listener, slow_egress).await;
    });

    let h = MatrixHarness::new_with_phase4(
        &ledger_url,
        "http://127.0.0.1:9",
        Some(sandbox_url),
        Some((
            format!("http://{eg_addr}"),
            Some("matrix-egress-tok".to_string()),
            "matrix-shillbot-key".to_string(),
        )),
    );
    h.seed_tier_wallet(SenderTier::WalletVerified, wallet);
    let parts = parts_for_caller(Some(wallet), "198.51.105.20", "mcp.swarm.tips");

    // In-script Promise.race: `shillbot_get_attestation` (public, non-tainting read) only resolves
    // AFTER `external_fetch` has reserved credits and entered slow egress, so the WASM script
    // finishes and tears down the sandbox session while `external_fetch` is still mid-flight!
    let race_resp = execute_code_script(
        &h.mcp_swarm,
        CodeExecuteRequest {
            script: r#"
                const winner = await Promise.race([
                    swarm.call("external_fetch", {
                        provider_id: "arxiv_api",
                        method: "GET",
                        path: "/api/query",
                        max_cost_micro_usdc: 10000
                    }).then(() => "egress"),
                    swarm.call("shillbot_get_attestation", { task_id: "camp_1:t_1" }).then(() => "fast_exit")
                ]);
                return { winner };
            "#
            .into(),
            allow_mutations: false,
            allow_external_egress: true,
            max_external_cost_micro_usdc: Some(20_000),
            max_tool_calls: Some(4),
            timeout_ms: Some(10_000),
        },
        &parts,
    )
    .await
    .expect("in-script Promise.race finishes via fast_exit");
    assert!(race_resp.ok, "race_resp={race_resp:?}");
    assert_eq!(
        race_resp.value,
        Some(serde_json::json!({ "winner": "fast_exit" }))
    );

    // Release slow egress AFTER `execute_code_script` has already returned & closed the WASM run.
    let _ = release_tx.send(());

    let mut settled = false;
    for _ in 0..60u8 {
        if ledger
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .settle_calls
            == 1
        {
            settled = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        settled,
        "P4-H4: detached settlement task MUST settle actual_cost even when WASM script exits early"
    );
    let g = ledger.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(g.reserve_calls, 1);
    assert_eq!(g.settle_calls, 1);
    assert_eq!(g.refund_calls, 0);
    assert_eq!(g.spent.get(&caip).copied(), Some(3_500));
    assert_eq!(g.reserved.get(&caip).copied(), Some(0));
    assert_eq!(g.available.get(&caip).copied(), Some(46_500));

    sb_h.abort();
    ledger_h.abort();
    eg_h.abort();
}

#[tokio::test]
async fn phase4_p4_h6_rest_external_fetch_http_61st_ip_rate_limit_and_64kib_cap() {
    use axum::response::IntoResponse;

    let oversize_wallet = "Config1111111111111111111111111111111111111";
    let wallets = [
        "Vote111111111111111111111111111111111111111",
        "Stake11111111111111111111111111111111111111",
        "SysvarRent111111111111111111111111111111111",
        "SysvarC1ock11111111111111111111111111111111",
    ];
    let mut balances: Vec<(String, u64)> = wallets
        .iter()
        .map(|w| (mailbox_address(w).expect("valid wallet"), 500_000))
        .collect();
    balances.push((
        mailbox_address(oversize_wallet).expect("valid wallet"),
        500_000,
    ));
    let (ledger_url, ledger, ledger_h) =
        spawn_matrix_prepaid_ledger(balances, "matrix-shillbot-key", None).await;

    let egress_app = axum::Router::new().route(
        "/v1/egress/call",
        axum::routing::post(
            |axum::Json(body): axum::Json<serde_json::Value>| async move {
                if body["path"].as_str() == Some("/api/oversized") {
                    return (
                        StatusCode::OK,
                        axum::Json(serde_json::json!({
                            "status": 200,
                            "body": "y".repeat(70_000),
                            "bytes_read": 70_000,
                            "actual_cost_micro_usdc": 1_000,
                            "latency_ms": 5,
                            "provider_id": "arxiv_api"
                        })),
                    )
                        .into_response();
                }
                (
                    StatusCode::OK,
                    axum::Json(serde_json::json!({
                        "status": 200,
                        "body": { "entries": [1, 2, 3] },
                        "bytes_read": 21,
                        "actual_cost_micro_usdc": 1_000,
                        "latency_ms": 5,
                        "provider_id": "arxiv_api"
                    })),
                )
                    .into_response()
            },
        ),
    );
    let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind rest egress mock");
    let eg_addr = eg_listener.local_addr().expect("egress addr");
    let eg_h = tokio::spawn(async move {
        let _ = axum::serve(eg_listener, egress_app).await;
    });

    let h = MatrixHarness::new_with_phase4(
        &ledger_url,
        "http://127.0.0.1:9",
        None,
        Some((
            format!("http://{eg_addr}"),
            Some("matrix-egress-tok".to_string()),
            "matrix-shillbot-key".to_string(),
        )),
    );
    h.seed_tier_wallet(SenderTier::WalletVerified, oversize_wallet);
    for w in wallets {
        h.seed_tier_wallet(SenderTier::WalletVerified, w);
    }
    let state = h.http_state();

    // 1. Oversized upstream payload on REST `/v1/code/external-fetch` MUST fail 502 egress_response_too_large.
    let big_resp = code_external_fetch_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/external-fetch",
            "mcp.swarm.tips",
            Some(oversize_wallet),
            "198.51.105.60",
            serde_json::to_vec(&serde_json::json!({
                "provider_id": "arxiv_api",
                "method": "GET",
                "path": "/api/oversized",
                "max_cost_micro_usdc": 5000
            }))
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(big_resp.status(), StatusCode::BAD_GATEWAY);
    let big_err: CodeModeQuotaError = read_json_body(big_resp).await;
    assert_eq!(big_err.error, "egress_response_too_large");

    // 2. Shared-IP 60/min ceiling across WalletVerified wallets: 60 calls succeed (each <= 65_536 B),
    //    and the 61st call from a 4th WalletVerified wallet on the SAME IP MUST return 429 + Retry-After!
    let req_bytes = serde_json::to_vec(&serde_json::json!({
        "provider_id": "arxiv_api",
        "method": "GET",
        "path": "/api/query",
        "max_cost_micro_usdc": 2000
    }))
    .unwrap();
    let shared_ip = "198.51.105.61";
    for w in &wallets[..3] {
        for i in 0..60usize {
            let resp = code_external_fetch_http(
                State(state.clone()),
                http_post_request(
                    "/v1/code/external-fetch",
                    "mcp.swarm.tips",
                    Some(w),
                    shared_ip,
                    req_bytes.clone(),
                ),
            )
            .await;
            assert_eq!(
                resp.status(),
                StatusCode::OK,
                "wallet {w} call {i} must succeed"
            );
            let raw = axum::body::to_bytes(resp.into_body(), 131_072)
                .await
                .expect("read rest response bytes");
            assert!(
                raw.len() <= MAX_BATCH_RESPONSE_BYTES,
                "P4-H6: serialized /v1/code/external-fetch body must be <= 65_536 bytes, got {}",
                raw.len()
            );
        }
    }

    let reserves_before_61 = ledger
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .reserve_calls;
    let resp_61 = code_external_fetch_http(
        State(state),
        http_post_request(
            "/v1/code/external-fetch",
            "mcp.swarm.tips",
            Some(wallets[3]),
            shared_ip,
            req_bytes,
        ),
    )
    .await;
    assert_eq!(
        resp_61.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "P4-H6: 181st req/min from same IP must return 429"
    );
    assert!(
        resp_61
            .headers()
            .get(axum::http::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .is_some_and(|secs| secs >= 1),
        "429 must include numeric Retry-After >= 1"
    );
    let err_61: CodeModeQuotaError = read_json_body(resp_61).await;
    assert_eq!(err_61.error, "rate_limit_exceeded");
    assert_eq!(
        ledger
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reserve_calls,
        reserves_before_61,
        "rate-limited 61st request must incur 0 prepaid credit reserve calls"
    );

    ledger_h.abort();
    eg_h.abort();
}

#[tokio::test]
async fn execute_code_loopback_enforces_rs256_jwks_oidc_and_rejects_forged_tokens() {
    use mcp_code_sandbox::engine::SandboxEngine;
    use mcp_code_sandbox::server::{
        build_router, AppState as SandboxAppState, SandboxAuthPolicy, DEFAULT_MAX_CONCURRENT_RUNS,
    };
    use swarm_testkit::oidc::TestOidcIdp;

    let idp = TestOidcIdp::new("matrix-sandbox-kid-1")
        .with_rotated_key("matrix-sandbox-kid-2")
        .await;
    let keys = SandboxAuthPolicy::parse_jwks_json(&idp.jwks_json()).expect("parse jwks");
    let aud = "https://mcp-code-sandbox-test.a.run.app";
    let sa = "backend@coordination-game-prod.iam.gserviceaccount.com";

    let engine = SandboxEngine::new().expect("wasmtime engine init");
    let sandbox_state = SandboxAppState::new(engine, DEFAULT_MAX_CONCURRENT_RUNS).with_auth_policy(
        SandboxAuthPolicy::cloud_run_iam_static(aud, sa, keys)
            .expect("static cloud run iam policy"),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind authenticated loopback sandbox");
    let addr = listener.local_addr().expect("sandbox local addr");
    let sandbox_url = format!("http://{addr}");
    let sandbox_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, build_router(sandbox_state)).await;
    });

    let build_harness_with_token = |token: Option<String>| {
        MatrixHarness::new_with_sandbox_and_oidc(
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
            Some(sandbox_url.clone()),
            token,
        )
    };

    let wallet = "So11111111111111111111111111111111111111112";
    let parts = parts_for_caller(Some(wallet), "198.51.102.77", "mcp.swarm.tips");

    // 1. Valid primary & rotated secondary RS256 JWKS tokens succeed end-to-end through Wasmtime.
    for (label, tok) in [
        ("primary_kid", idp.mint_valid(aud, sa)),
        ("rotated_kid", idp.mint_with_secondary_key(aud, sa)),
    ] {
        let h = build_harness_with_token(Some(tok));
        let ok = execute_code_script(
            &h.mcp_swarm,
            CodeExecuteRequest {
                script: "return 40 + 2;".into(),
                ..Default::default()
            },
            &parts,
        )
        .await
        .unwrap_or_else(|e| panic!("valid RS256 token `{label}` must succeed: {e:?}"));
        assert!(ok.ok, "valid RS256 token `{label}` must succeed: {ok:?}");
        assert_eq!(ok.value, Some(serde_json::json!(42)));
    }

    // 2. Missing bearer token fails closed (no execution).
    let no_tok = build_harness_with_token(None);
    let err = execute_code_script(
        &no_tok.mcp_swarm,
        CodeExecuteRequest {
            script: "return 1;".into(),
            ..Default::default()
        },
        &parts,
    )
    .await
    .expect_err("missing OIDC token must be rejected by authenticated sandbox");
    assert_eq!(err.0, StatusCode::BAD_GATEWAY);

    // 3. Every negative OIDC fixture ("Bearer test", tampered sig, expired, wrong aud/iss/SA,
    //    unverified email, unknown kid, HS256 downgrade) fails closed with HTTP 401 from sandbox.
    let http = reqwest::Client::new();
    for (case_name, bad_token) in idp.negative_cases(aud, sa) {
        let resp = http
            .get(format!("{sandbox_url}/v1/run"))
            .header("Authorization", format!("Bearer {bad_token}"))
            .send()
            .await
            .expect("send negative auth request");
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "sandbox /v1/run must return 401 for negative OIDC case `{case_name}`"
        );

        let bad_harness = build_harness_with_token(Some(bad_token));
        let exec_err = execute_code_script(
            &bad_harness.mcp_swarm,
            CodeExecuteRequest {
                script: "return 99;".into(),
                ..Default::default()
            },
            &parts,
        )
        .await
        .unwrap_err();
        assert_ne!(
            exec_err.0,
            StatusCode::OK,
            "mcp-server execute_code must fail closed for negative OIDC case `{case_name}`"
        );
    }

    sandbox_handle.abort();
}

#[tokio::test]
async fn p1_01_execute_code_signs_ed25519_headers_offline_against_sandbox_and_rejects_wrong_seed() {
    use ed25519_dalek::SigningKey;
    use mcp_code_sandbox::engine::SandboxEngine;
    use mcp_code_sandbox::server::{
        build_router, AppState as SandboxAppState, SandboxAuthPolicy, DEFAULT_MAX_CONCURRENT_RUNS,
    };

    let seed_bytes = [0x61u8; 32];
    let sk = SigningKey::from_bytes(&seed_bytes);
    let vk = sk.verifying_key();
    let seed_hex = hex::encode(seed_bytes);
    let wrong_seed_hex = hex::encode([0x62u8; 32]);

    let engine = SandboxEngine::new().expect("wasmtime engine init");
    let sandbox_state = SandboxAppState::new(engine, DEFAULT_MAX_CONCURRENT_RUNS)
        .with_auth_policy(SandboxAuthPolicy::from_verifying_key(vk));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ed25519 sandbox");
    let addr = listener.local_addr().expect("sandbox addr");
    let sandbox_url = format!("http://{addr}");
    let sandbox_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, build_router(sandbox_state)).await;
    });

    let wallet = "So11111111111111111111111111111111111111112";
    let parts = parts_for_caller(Some(wallet), "198.51.102.88", "mcp.swarm.tips");

    // 1. Valid Ed25519 seed (+ OIDC IAM invoker token) succeeds end-to-end with zero egress!
    let ok_harness = MatrixHarness::new_with_sandbox_and_ed25519_seed(
        "http://127.0.0.1:9",
        "http://127.0.0.1:9",
        Some(sandbox_url.clone()),
        Some("oidc-iam-invoker-token".to_string()),
        Some(seed_hex),
    );
    let ok = execute_code_script(
        &ok_harness.mcp_swarm,
        CodeExecuteRequest {
            script: "return 6 * 7;".into(),
            ..Default::default()
        },
        &parts,
    )
    .await
    .expect("valid Ed25519 signed execute_code must succeed");
    assert!(ok.ok);
    assert_eq!(ok.value, Some(serde_json::json!(42)));

    // 2. Missing Ed25519 seed fails closed (HTTP 401 from sandbox -> 502).
    let unsigned_harness = MatrixHarness::new_with_sandbox_and_ed25519_seed(
        "http://127.0.0.1:9",
        "http://127.0.0.1:9",
        Some(sandbox_url.clone()),
        Some("oidc-iam-invoker-token".to_string()),
        None,
    );
    let unsigned_err = execute_code_script(
        &unsigned_harness.mcp_swarm,
        CodeExecuteRequest {
            script: "return 1;".into(),
            ..Default::default()
        },
        &parts,
    )
    .await
    .expect_err("unsigned execute_code must fail closed");
    assert_eq!(unsigned_err.0, StatusCode::BAD_GATEWAY);

    // 3. Wrong Ed25519 seed fails closed.
    let wrong_harness = MatrixHarness::new_with_sandbox_and_ed25519_seed(
        "http://127.0.0.1:9",
        "http://127.0.0.1:9",
        Some(sandbox_url),
        Some("oidc-iam-invoker-token".to_string()),
        Some(wrong_seed_hex),
    );
    let wrong_err = execute_code_script(
        &wrong_harness.mcp_swarm,
        CodeExecuteRequest {
            script: "return 1;".into(),
            ..Default::default()
        },
        &parts,
    )
    .await
    .expect_err("wrong Ed25519 seed must fail closed");
    assert_eq!(wrong_err.0, StatusCode::BAD_GATEWAY);

    sandbox_handle.abort();
}

#[tokio::test]
async fn track1d_bugs_1_2_3_zero_cost_refund_timeout_headroom_idempotency_and_bulkhead_matrix() {
    use axum::response::IntoResponse;

    let wallet = "Vote111111111111111111111111111111111111111";
    let caip = mailbox_address(wallet).expect("valid wallet");
    let (ledger_url, ledger, ledger_h) =
        spawn_matrix_prepaid_ledger(vec![(caip.clone(), 100_000)], "matrix-shillbot-key", None)
            .await;

    let observed_payloads: Arc<std::sync::Mutex<Vec<serde_json::Value>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let payloads_clone = Arc::clone(&observed_payloads);
    let replay_seen = Arc::new(AtomicUsize::new(0));
    let replay_clone = Arc::clone(&replay_seen);

    let mock_egress = axum::Router::new().route(
        "/v1/egress/call",
        axum::routing::post(move |axum::Json(body): axum::Json<serde_json::Value>| {
            let payloads = Arc::clone(&payloads_clone);
            let replay = Arc::clone(&replay_clone);
            async move {
                payloads
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(body.clone());
                match body["path"].as_str().unwrap_or_default() {
                    // Track 1D Bug #1: upstream_dispatched=true + actual_cost_micro_usdc=0 MUST REFUND 100%!
                    "/v1/upstream-429" => (
                        StatusCode::TOO_MANY_REQUESTS,
                        axum::Json(serde_json::json!({
                            "error": "upstream_rate_limited",
                            "message": "upstream 429",
                            "retryable": true,
                            "upstream_dispatched": true,
                            "actual_cost_micro_usdc": 0
                        })),
                    )
                        .into_response(),
                    "/v1/upstream-502-zero" => (
                        StatusCode::BAD_GATEWAY,
                        axum::Json(serde_json::json!({
                            "error": "upstream_server_error",
                            "message": "upstream 500",
                            "retryable": true,
                            "upstream_dispatched": true,
                            "actual_cost_micro_usdc": 0
                        })),
                    )
                        .into_response(),
                    "/v1/circuit-open" => (
                        StatusCode::SERVICE_UNAVAILABLE,
                        axum::Json(serde_json::json!({
                            "error": "provider_circuit_open",
                            "message": "circuit open",
                            "retryable": true,
                            "upstream_dispatched": false,
                            "actual_cost_micro_usdc": 0
                        })),
                    )
                        .into_response(),
                    // Track 1D Bug #2: POST 504 without idempotency_key returns retryable=false.
                    "/v1/post-timeout" => (
                        StatusCode::GATEWAY_TIMEOUT,
                        axum::Json(serde_json::json!({
                            "error": "upstream_timeout",
                            "message": "timed out",
                            "retryable": false,
                            "upstream_dispatched": true,
                            "actual_cost_micro_usdc": 12_000
                        })),
                    )
                        .into_response(),
                    // Track 1D Bug #2: First idempotent call bills 12_000; replay returns actual_cost=0!
                    "/v1/idempotent" => {
                        let n = replay.fetch_add(1, Ordering::SeqCst);
                        let cost = if n == 0 { 12_000u64 } else { 0u64 };
                        (
                            StatusCode::OK,
                            axum::Json(serde_json::json!({
                                "status": 200,
                                "body": { "answer": "cached-ok" },
                                "bytes_read": 24,
                                "actual_cost_micro_usdc": cost,
                                "latency_ms": if n == 0 { 15 } else { 0 },
                                "provider_id": "tavily_search",
                                "idempotent_replay": n > 0
                            })),
                        )
                            .into_response()
                    }
                    // Track 1D Bug #3: Per-provider bulkhead overload returns 503 with upstream_dispatched=false -> refund.
                    "/v1/overloaded" => (
                        StatusCode::SERVICE_UNAVAILABLE,
                        axum::Json(serde_json::json!({
                            "error": "overloaded",
                            "message": "provider concurrency limit reached",
                            "retryable": true,
                            "upstream_dispatched": false
                        })),
                    )
                        .into_response(),
                    _ => (
                        StatusCode::OK,
                        axum::Json(serde_json::json!({
                            "status": 200,
                            "body": { "ok": true },
                            "bytes_read": 11,
                            "actual_cost_micro_usdc": 1_000,
                            "latency_ms": 5,
                            "provider_id": "arxiv_api"
                        })),
                    )
                        .into_response(),
                }
            }
        }),
    );
    let eg_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind track1d egress mock");
    let eg_addr = eg_listener.local_addr().expect("egress addr");
    let eg_h = tokio::spawn(async move {
        let _ = axum::serve(eg_listener, mock_egress).await;
    });

    let (sandbox_url, _sb_auth, sb_h) = spawn_matrix_wasm_sandbox().await;
    let h = MatrixHarness::new_with_phase4(
        &ledger_url,
        "http://127.0.0.1:9",
        Some(sandbox_url),
        Some((
            format!("http://{eg_addr}"),
            Some("matrix-egress-tok".to_string()),
            "matrix-shillbot-key".to_string(),
        )),
    );
    h.seed_tier_wallet(SenderTier::WalletVerified, wallet);
    let state = CodeHttpState {
        shared: Arc::clone(&h.shared),
    };

    // 1. Bug #1: Upstream 429, 502 (with upstream_dispatched=true, actual_cost_micro_usdc=0)
    //    and 503 provider_circuit_open MUST ALL REFUND 100% (0 settlements, 3 refunds)!
    for (p, expected_status) in [
        ("/v1/upstream-429", StatusCode::TOO_MANY_REQUESTS),
        ("/v1/upstream-502-zero", StatusCode::BAD_GATEWAY),
        ("/v1/circuit-open", StatusCode::SERVICE_UNAVAILABLE),
    ] {
        let req_bytes = serde_json::to_vec(&serde_json::json!({
            "provider_id": "tavily_search",
            "method": "POST",
            "path": p,
            "body": { "query": "test" },
            "max_cost_micro_usdc": 12_000
        }))
        .unwrap();
        let resp = code_external_fetch_http(
            State(state.clone()),
            http_post_request(
                "/v1/code/external-fetch",
                "mcp.swarm.tips",
                Some(wallet),
                "198.51.106.1",
                req_bytes,
            ),
        )
        .await;
        assert_eq!(resp.status(), expected_status, "path={p}");
    }
    {
        let g = ledger.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(
            g.settle_calls, 0,
            "Bug #1: $0 upstream 429/5xx and circuit-open MUST NOT settle!"
        );
        assert_eq!(g.refund_calls, 3, "Bug #1: all 3 calls must refund 100%");
        assert_eq!(g.available.get(&caip).copied(), Some(100_000));
    }

    // 2. Bug #1 (timeout headroom): In-script external_fetch MUST forward timeout_ms = 8_000
    //    (strictly < 10_000ms script HTTP timeout and < 15_000ms Tavily spec timeout)!
    let parts = parts_for_caller(Some(wallet), "198.51.106.2", "mcp.swarm.tips");
    let script_resp = execute_code_script(
        &h.mcp_swarm,
        CodeExecuteRequest {
            script: r#"
                return await swarm.call("external_fetch", {
                    provider_id: "arxiv_api",
                    method: "GET",
                    path: "/api/query",
                    max_cost_micro_usdc: 2000
                });
            "#
            .into(),
            allow_mutations: false,
            allow_external_egress: true,
            max_external_cost_micro_usdc: Some(10_000),
            max_tool_calls: Some(2),
            timeout_ms: Some(10_000),
        },
        &parts,
    )
    .await
    .expect("in-script external_fetch succeeds");
    assert!(script_resp.ok);
    {
        let payloads = observed_payloads.lock().unwrap_or_else(|e| e.into_inner());
        let last = payloads.last().expect("in-script payload captured");
        assert_eq!(
            last["timeout_ms"].as_u64(),
            Some(8_000),
            "Bug #1: in-script external_fetch must send timeout_ms = 8_000 (< 10s script timeout)"
        );
        assert_eq!(last["caller_id"].as_str(), Some(caip.as_str()));
    }

    // 3. Bug #2: Idempotency key + caller_id forwarded; replay settles $0 (no double-bill),
    //    and POST 504 without idempotency_key preserves retryable=false.
    let idem_req = serde_json::to_vec(&serde_json::json!({
        "provider_id": "tavily_search",
        "method": "POST",
        "path": "/v1/idempotent",
        "body": { "query": "no double bill" },
        "max_cost_micro_usdc": 12_000,
        "idempotency_key": "idem-track1d-1"
    }))
    .unwrap();
    for call_idx in 0..2 {
        let resp = code_external_fetch_http(
            State(state.clone()),
            http_post_request(
                "/v1/code/external-fetch",
                "mcp.swarm.tips",
                Some(wallet),
                "198.51.106.3",
                idem_req.clone(),
            ),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK, "call {call_idx}");
    }
    {
        let payloads = observed_payloads.lock().unwrap_or_else(|e| e.into_inner());
        let last = payloads.last().expect("idem payload");
        assert_eq!(last["idempotency_key"].as_str(), Some("idem-track1d-1"));
        assert_eq!(last["caller_id"].as_str(), Some(caip.as_str()));
        let g = ledger.lock().unwrap_or_else(|e| e.into_inner());
        // Spent: 1_000 (in-script) + 12_000 (first idem) + 0 (second idem replay) = 13_000!
        assert_eq!(
            g.spent.get(&caip).copied(),
            Some(13_000),
            "Bug #2: idempotent replay MUST NOT double-bill"
        );
    }

    let post_timeout_req = serde_json::to_vec(&serde_json::json!({
        "provider_id": "tavily_search",
        "method": "POST",
        "path": "/v1/post-timeout",
        "body": { "query": "slow" },
        "max_cost_micro_usdc": 12_000
    }))
    .unwrap();
    let to_resp = code_external_fetch_http(
        State(state.clone()),
        http_post_request(
            "/v1/code/external-fetch",
            "mcp.swarm.tips",
            Some(wallet),
            "198.51.106.4",
            post_timeout_req,
        ),
    )
    .await;
    assert_eq!(to_resp.status(), StatusCode::GATEWAY_TIMEOUT);
    let to_err: CodeModeQuotaError = read_json_body(to_resp).await;
    assert!(
        !to_err.retryable,
        "Bug #2: POST 504 without idempotency_key must surface retryable=false"
    );

    // 4. Bug #3: Per-provider bulkhead 503 overloaded refunds 100%!
    let refunds_before = ledger
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .refund_calls;
    let overload_req = serde_json::to_vec(&serde_json::json!({
        "provider_id": "tavily_search",
        "method": "POST",
        "path": "/v1/overloaded",
        "body": { "query": "busy" },
        "max_cost_micro_usdc": 12_000
    }))
    .unwrap();
    let ov_resp = code_external_fetch_http(
        State(state),
        http_post_request(
            "/v1/code/external-fetch",
            "mcp.swarm.tips",
            Some(wallet),
            "198.51.106.5",
            overload_req,
        ),
    )
    .await;
    assert_eq!(ov_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        ledger
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .refund_calls,
        refunds_before + 1,
        "Bug #3: per-provider bulkhead 503 must refund 100%"
    );

    sb_h.abort();
    eg_h.abort();
    ledger_h.abort();
}
