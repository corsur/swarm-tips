//! Tier-1 ($0 deterministic) combinatorial matrix over MCP inbox & session auth:
//!
//!   AuthState (8 states: missing-session, guest-session, registered-unverified,
//!              verified-session-sig, bearer-only, bearer-matches-session,
//!              bearer-conflicts-session, malformed-bearer)
//!     × InboxAction (8 actions: list_messages, open_messages, ack_message_ids,
//!                    get_messages, ack_bulk_messages, send_support, send_peer,
//!                    send_bug_report)
//!
//! Exercises the exact production MCP auth chokepoints (`selective_mailbox`,
//! `require_verified_wallet`, `resolve_verified_mailbox_with_raw`,
//! `annotate_mailbox_session_metadata`) AND real MCP tool handlers on every
//! rejected cell with zero external RPCs, zero Firestore I/O, and zero crypto spend.

use super::args::*;
use super::auth::MCP_SESSION_ID_HEADER;
use super::{SharedState, SwarmTipsMcp};
use crate::game_proxy::GameApiProxy;
use crate::game_session::GameSessionManager;
use crate::listings::ListingsState;
use crate::proxy::OrchestratorProxy;
use crate::session_binding::McpSessionBinding;
use rmcp::handler::server::common::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::ErrorData as McpError;
use std::sync::Arc;

const TEST_JWT_SECRET: &str = "auth-matrix-test-jwt-secret-32-bytes";
const WALLET_A: &str = "HWsnNpe6aG2VMPg9A8CJfcWNy1rdTcS4Z2HLbfrZuhuH";
const WALLET_B: &str = "EtWEhrELaj5SVAKp6foyHwxHaQf3dWZjFgWBNburRviZ";
const PEER_WALLET: &str = "So11111111111111111111111111111111111111112";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthState {
    MissingSession,
    GuestSession,
    RegisteredUnverified,
    VerifiedSessionSig,
    BearerOnly,
    BearerMatchesSession,
    BearerConflictsSession,
    MalformedBearer,
}

const ALL_AUTH_STATES: &[AuthState] = &[
    AuthState::MissingSession,
    AuthState::GuestSession,
    AuthState::RegisteredUnverified,
    AuthState::VerifiedSessionSig,
    AuthState::BearerOnly,
    AuthState::BearerMatchesSession,
    AuthState::BearerConflictsSession,
    AuthState::MalformedBearer,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InboxAction {
    ListMessages,
    OpenMessages,
    AckMessageIds,
    GetMessages,
    AckBulkMessages,
    SendSupport,
    SendPeer,
    SendBugReport,
}

const ALL_ACTIONS: &[InboxAction] = &[
    InboxAction::ListMessages,
    InboxAction::OpenMessages,
    InboxAction::AckMessageIds,
    InboxAction::GetMessages,
    InboxAction::AckBulkMessages,
    InboxAction::SendSupport,
    InboxAction::SendPeer,
    InboxAction::SendBugReport,
];

fn mint_test_user_jwt(wallet: &str, secret: &str) -> String {
    let verified = crate::session_binding::VerifiedWallet::new_for_test(wallet);
    crate::jwt::mint_user_jwt(&verified, secret).expect("mint canonical user jwt")
}

fn build_matrix_mcp() -> SwarmTipsMcp {
    let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
    let comms = Arc::new(crate::comms::CommsService::new_for_test(
        Arc::clone(&inbox),
        Arc::new(swarm_comms::RealtimeHub::new()),
        Arc::new(swarm_comms::DisabledLatentBlobStorage),
    ));
    let shared = Arc::new(SharedState {
        orchestrator: OrchestratorProxy::new(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        ),
        game_api: GameApiProxy::new("http://127.0.0.1:9".into()).expect("valid test url"),
        solana_rpc_url: "http://127.0.0.1:9".into(),
        solana_rpc_url_mainnet: Some("http://127.0.0.1:9".into()),
        solana_rpc_url_devnet: "http://127.0.0.1:9".into(),
        rpc_client: reqwest::Client::new(),
        game_sessions: Arc::new(GameSessionManager::new_for_test(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
        )),
        session_binding: Arc::new(McpSessionBinding::new_in_memory_for_test()),
        listings: Arc::new(ListingsState::new_for_test()),
        discovery: None,
        inbox: Arc::clone(&inbox),
        comms: Arc::clone(&comms),
        networks: Arc::new(crate::networks::PrivateNetworkService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&comms),
            Arc::clone(comms.hub()),
        )),
        inbox_seed_wallets: std::collections::HashSet::new(),
        show_testnet_tools: false,
        oracle_keypair: None,
        oracle_authority_pubkey: None,
        jwt_secret: Some(TEST_JWT_SECRET.into()),
        code_mode_limiters: Arc::new(crate::code_mode::CodeModeRateLimiters::new()),
        is_non_prod_staging: false,
    });
    SwarmTipsMcp::new(shared, crate::surfaces::Surface::Swarm)
}

async fn make_parts(mcp: &SwarmTipsMcp, state: AuthState, cell_idx: usize) -> http::request::Parts {
    let sid = format!("matrix-sess-{cell_idx}");
    let mut builder = http::Request::builder();
    match state {
        AuthState::MissingSession => {}
        AuthState::GuestSession => {
            builder = builder.header(MCP_SESSION_ID_HEADER, &sid);
        }
        AuthState::RegisteredUnverified => {
            mcp.state
                .session_binding
                .bind(&sid, WALLET_A)
                .await
                .expect("bind wallet A");
            builder = builder.header(MCP_SESSION_ID_HEADER, &sid);
        }
        AuthState::VerifiedSessionSig => {
            mcp.state
                .session_binding
                .bind(&sid, WALLET_A)
                .await
                .expect("bind wallet A");
            mcp.state
                .session_binding
                .mark_verified(&sid, WALLET_A)
                .await
                .expect("mark wallet A verified");
            builder = builder.header(MCP_SESSION_ID_HEADER, &sid);
        }
        AuthState::BearerOnly => {
            let jwt = mint_test_user_jwt(WALLET_A, TEST_JWT_SECRET);
            builder = builder.header(http::header::AUTHORIZATION, format!("Bearer {jwt}"));
        }
        AuthState::BearerMatchesSession => {
            mcp.state
                .session_binding
                .bind(&sid, WALLET_A)
                .await
                .expect("bind wallet A");
            let jwt = mint_test_user_jwt(WALLET_A, TEST_JWT_SECRET);
            builder = builder
                .header(MCP_SESSION_ID_HEADER, &sid)
                .header(http::header::AUTHORIZATION, format!("Bearer {jwt}"));
        }
        AuthState::BearerConflictsSession => {
            mcp.state
                .session_binding
                .bind(&sid, WALLET_B)
                .await
                .expect("bind wallet B");
            let jwt = mint_test_user_jwt(WALLET_A, TEST_JWT_SECRET);
            builder = builder
                .header(MCP_SESSION_ID_HEADER, &sid)
                .header(http::header::AUTHORIZATION, format!("Bearer {jwt}"));
        }
        AuthState::MalformedBearer => {
            builder = builder
                .header(MCP_SESSION_ID_HEADER, &sid)
                .header(http::header::AUTHORIZATION, "Basic dXNlcjpwYXNz");
        }
    }
    builder.body(()).expect("request builds").into_parts().0
}

async fn invoke_real_handler(
    mcp: &SwarmTipsMcp,
    action: InboxAction,
    parts: http::request::Parts,
) -> Result<CallToolResult, McpError> {
    match action {
        InboxAction::ListMessages => {
            mcp.agent_list_messages(
                Parameters(crate::inbox::ListMessagesArgs {
                    limit: Some(10),
                    ..Default::default()
                }),
                Extension(parts),
            )
            .await
        }
        InboxAction::OpenMessages => {
            let args: crate::inbox::OpenMessagesArgs = serde_json::from_value(serde_json::json!({
                "messages": [{ "msg_id": "00001797000000000000_aaaaaaaa" }]
            }))
            .expect("valid OpenMessagesArgs");
            mcp.agent_open_messages(Parameters(args), Extension(parts))
                .await
        }
        InboxAction::AckMessageIds => {
            mcp.agent_ack_message_ids(
                Parameters(crate::inbox::AckMessageIdsArgs {
                    message_ids: vec!["00001797000000000000_aaaaaaaa".into()],
                }),
                Extension(parts),
            )
            .await
        }
        InboxAction::GetMessages => {
            mcp.agent_get_messages(
                Parameters(AgentGetMessagesArgs {
                    cursor: None,
                    limit: Some(10),
                    thread_id: None,
                    min_trust: None,
                    include_sent: None,
                }),
                Extension(parts),
            )
            .await
        }
        InboxAction::AckBulkMessages => {
            mcp.agent_ack_messages(
                Parameters(AgentAckMessagesArgs {
                    up_to_cursor: "00001797000000000000_aaaaaaaa".into(),
                }),
                Extension(parts),
            )
            .await
        }
        InboxAction::SendSupport => {
            mcp.agent_send_message(
                Parameters(AgentSendMessageArgs {
                    to_wallet: String::new(),
                    body: "hello support".into(),
                    thread_id: Some("general:matrix".into()),
                    intent: None,
                    delivery_key: None,
                }),
                Extension(parts),
            )
            .await
        }
        InboxAction::SendPeer => {
            mcp.agent_send_message(
                Parameters(AgentSendMessageArgs {
                    to_wallet: PEER_WALLET.into(),
                    body: "hello peer".into(),
                    thread_id: Some("dm:matrix".into()),
                    intent: None,
                    delivery_key: None,
                }),
                Extension(parts),
            )
            .await
        }
        InboxAction::SendBugReport => {
            mcp.agent_send_message(
                Parameters(AgentSendMessageArgs {
                    to_wallet: String::new(),
                    body: "repro steps for vulnerability".into(),
                    thread_id: Some("bug:matrix".into()),
                    intent: Some("bug_report".into()),
                    delivery_key: None,
                }),
                Extension(parts),
            )
            .await
        }
    }
}

/// Pure oracle mapping every `(AuthState, InboxAction)` cell to its required
/// security & DX contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExpectedOutcome {
    /// Allowed against a verified wallet mailbox (`mailbox_kind == "verified_wallet"`).
    AllowVerified,
    /// Allowed against an ephemeral guest mailbox (`mailbox_kind == "guest_session"`
    /// with non-empty `session_warning` on list/get).
    AllowGuest,
    /// Rejected before Firestore with an auth / session / tier error containing `needle`.
    Reject(&'static str),
}

fn expected_outcome(state: AuthState, action: InboxAction) -> ExpectedOutcome {
    match state {
        AuthState::MalformedBearer => match action {
            // Send path ignores malformed Bearer and degrades to guest support-only.
            InboxAction::SendSupport => ExpectedOutcome::AllowGuest,
            InboxAction::SendPeer => ExpectedOutcome::Reject("verif"),
            InboxAction::SendBugReport => ExpectedOutcome::Reject("bug_report"),
            _ => ExpectedOutcome::Reject("bearer"),
        },
        AuthState::MissingSession => match action {
            InboxAction::SendPeer => ExpectedOutcome::Reject("verif"),
            InboxAction::AckBulkMessages => ExpectedOutcome::Reject("mcp-session-id"),
            _ => ExpectedOutcome::Reject("missing mcp-session-id"),
        },
        AuthState::GuestSession | AuthState::RegisteredUnverified => match action {
            InboxAction::ListMessages
            | InboxAction::OpenMessages
            | InboxAction::AckMessageIds
            | InboxAction::GetMessages
            | InboxAction::SendSupport => ExpectedOutcome::AllowGuest,
            InboxAction::AckBulkMessages | InboxAction::SendPeer => {
                ExpectedOutcome::Reject("verif")
            }
            InboxAction::SendBugReport => ExpectedOutcome::Reject("bug_report"),
        },
        AuthState::VerifiedSessionSig | AuthState::BearerOnly | AuthState::BearerMatchesSession => {
            match action {
                // SessionVerified-only wallets (without on-chain Memo / WalletVerified) are
                // rejected on `intent: "bug_report"` to block free-keypair Sybil spam.
                InboxAction::SendBugReport => ExpectedOutcome::Reject("bug_report"),
                _ => ExpectedOutcome::AllowVerified,
            }
        }
        AuthState::BearerConflictsSession => match action {
            // `selective_mailbox` & `require_verified_wallet` enforce `conflicting_auth_headers`
            // whenever Authorization Bearer wallet != bound Mcp-Session-Id wallet.
            InboxAction::ListMessages
            | InboxAction::OpenMessages
            | InboxAction::AckMessageIds
            | InboxAction::GetMessages
            | InboxAction::AckBulkMessages => ExpectedOutcome::Reject("conflicts"),
            // `resolve_verified_mailbox_with_raw` treats conflict as unverified,
            // downgrading to guest-only support send and blocking peer / bug_report sends.
            InboxAction::SendSupport => ExpectedOutcome::AllowGuest,
            InboxAction::SendPeer => ExpectedOutcome::Reject("verif"),
            InboxAction::SendBugReport => ExpectedOutcome::Reject("bug_report"),
        },
    }
}

#[tokio::test]
async fn exhaustive_auth_state_by_inbox_action_matrix() {
    let mcp = build_matrix_mcp();
    let mut cells_checked: usize = 0;

    for &state in ALL_AUTH_STATES {
        for &action in ALL_ACTIONS {
            let parts = make_parts(&mcp, state, cells_checked).await;
            let expected = expected_outcome(state, action);

            match expected {
                ExpectedOutcome::Reject(needle) => {
                    let err = invoke_real_handler(&mcp, action, parts)
                        .await
                        .expect_err(&format!(
                            "cell ({state:?}, {action:?}) expected reject containing `{needle}`, got Ok"
                        ));
                    assert!(
                        err.message
                            .to_ascii_lowercase()
                            .contains(&needle.to_ascii_lowercase()),
                        "cell ({state:?}, {action:?}) error `{}` did not contain `{needle}`",
                        err.message
                    );
                }
                ExpectedOutcome::AllowGuest => match action {
                    InboxAction::ListMessages
                    | InboxAction::OpenMessages
                    | InboxAction::AckMessageIds
                    | InboxAction::GetMessages => {
                        let mailbox = mcp.selective_mailbox(&parts).await.unwrap_or_else(|e| {
                            panic!("cell ({state:?}, {action:?}) selective_mailbox err: {e:?}")
                        });
                        assert!(
                            crate::inbox::is_synthetic_session_sender(&mailbox),
                            "cell ({state:?}, {action:?}) must resolve to synthetic guest mailbox, got {mailbox}"
                        );
                        let mut payload = serde_json::json!({ "messages": [] });
                        crate::inbox::annotate_mailbox_session_metadata(&mailbox, &mut payload);
                        assert_eq!(payload["mailbox_kind"], "guest_session");
                        assert_eq!(payload["session_tier"], "unproven_guest");
                        assert!(payload["mailbox"].is_null());
                        assert!(
                            payload["session_warning"]
                                .as_str()
                                .is_some_and(|w| w.contains("ephemeral guest-session inbox")),
                            "guest mailbox must carry actionable session_warning: {payload}"
                        );
                    }
                    InboxAction::SendSupport => {
                        assert!(
                            mcp.resolve_verified_mailbox_with_raw(Some(&parts))
                                .await
                                .is_none(),
                            "cell ({state:?}, {action:?}) must NOT resolve as verified sender"
                        );
                        assert!(
                            super::auth::session_id_from_parts(Some(&parts)).is_some(),
                            "cell ({state:?}, {action:?}) must carry a session id for guest support send"
                        );
                    }
                    _ => unreachable!("unexpected AllowGuest action {action:?}"),
                },
                ExpectedOutcome::AllowVerified => match action {
                    InboxAction::ListMessages
                    | InboxAction::OpenMessages
                    | InboxAction::AckMessageIds
                    | InboxAction::GetMessages => {
                        let mailbox = mcp.selective_mailbox(&parts).await.unwrap_or_else(|e| {
                            panic!("cell ({state:?}, {action:?}) selective_mailbox err: {e:?}")
                        });
                        assert!(
                            !crate::inbox::is_synthetic_session_sender(&mailbox)
                                && mailbox.contains(WALLET_A),
                            "cell ({state:?}, {action:?}) must resolve to verified WALLET_A mailbox, got {mailbox}"
                        );
                        let mut payload = serde_json::json!({ "messages": [] });
                        crate::inbox::annotate_mailbox_session_metadata(&mailbox, &mut payload);
                        assert_eq!(payload["mailbox_kind"], "verified_wallet");
                        assert!(payload.get("session_warning").is_none());
                        assert_eq!(payload["mailbox"], mailbox);
                    }
                    InboxAction::AckBulkMessages => {
                        let mailbox = mcp
                            .require_verified_wallet(Some(&parts))
                            .await
                            .unwrap_or_else(|e| {
                                panic!(
                                    "cell ({state:?}, {action:?}) require_verified_wallet err: {e:?}"
                                )
                            });
                        assert!(
                            mailbox.contains(WALLET_A),
                            "cell ({state:?}, {action:?}) expected WALLET_A, got {mailbox}"
                        );
                    }
                    InboxAction::SendSupport | InboxAction::SendPeer => {
                        let (mailbox, _raw) = mcp
                            .resolve_verified_mailbox_with_raw(Some(&parts))
                            .await
                            .unwrap_or_else(|| {
                                panic!(
                                    "cell ({state:?}, {action:?}) expected verified sender mailbox"
                                )
                            });
                        assert!(
                            mailbox.contains(WALLET_A),
                            "cell ({state:?}, {action:?}) expected WALLET_A, got {mailbox}"
                        );
                    }
                    InboxAction::SendBugReport => {
                        unreachable!("SessionVerified-only states reject SendBugReport")
                    }
                },
            }
            cells_checked = cells_checked.saturating_add(1);
        }
    }
    assert_eq!(
        cells_checked,
        ALL_AUTH_STATES.len().saturating_mul(ALL_ACTIONS.len())
    );
}
