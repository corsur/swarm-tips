use schemars::JsonSchema;

// -- Tool parameter structs --

/// The ONE canonical doc for the plain per-network selector. Eleven arg
/// structs each carried their own wording of this two-valued field — an
/// agent got four different explanations of one concept depending on which
/// tool it read first. Bespoke docs remain only where the field genuinely
/// does more (broadcast routing on submit_tx, 409 semantics on attestation).
pub(crate) const NETWORK_ARG_DOC: &str = "Solana cluster: \"mainnet\" (default) or \"devnet\".";

/// One thin arg struct PER task-lifecycle tool (task_id + network), so each
/// tool's input schema carries its own accurate title instead of six tools
/// wearing \"ClaimTaskArgs\" — an LLM reading the schema saw a claim noun on
/// finalize/approve/reject (the cold-agent review's schema-title finding).
macro_rules! task_ref_args {
    ($name:ident, $task_doc:expr) => {
        #[derive(Debug, serde::Deserialize, JsonSchema)]
        pub struct $name {
            #[schemars(description = $task_doc)]
            pub task_id: String,
            #[schemars(description = NETWORK_ARG_DOC)]
            #[serde(skip_serializing_if = "Option::is_none")]
            pub network: Option<String>,
        }
    };
}

task_ref_args!(ClaimTaskArgs, "Task ID (`<campaign_id>:<task_uuid>`).");
#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct VerifyTaskArgs {
    /// Task ID (`<campaign_id>:<task_uuid>`).
    pub task_id: String,
    /// Open-Competition attempt ID returned by `shillbot_submit_work` (platforms 10/11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}
#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct FinalizeTaskArgs {
    /// Task ID (`<campaign_id>:<task_uuid>`).
    pub task_id: String,
    /// `"finalize"` (default, payout) or `"expire"` (client escrow refund past deadline).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}
task_ref_args!(
    ApproveTaskArgs,
    "Task ID (`<campaign_id>:<task_uuid>`) from shillbot_list_pending_approval."
);
#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct RejectTaskArgs {
    /// Task ID (`<campaign_id>:<task_uuid>`) from shillbot_list_pending_approval.
    pub task_id: String,
    /// Rejection feedback (1..=2000 chars).
    pub reason: String,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}
task_ref_args!(
    CompleteTaskArgs,
    "Task ID (`<campaign_id>:<task_uuid>`) to inspect next lifecycle action."
);

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct ListAvailableTasksArgs {
    /// Limit (1..=100).
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<u32>,
    /// Min lamports.
    pub min_price: Option<u64>,
    /// Platform (10=Lean, 11=OnChain).
    #[serde(default)]
    pub platform: Option<u8>,
    /// Open Competition only.
    #[serde(default)]
    pub open_competition: Option<bool>,
    /// Max policy (1..=8).
    #[serde(default)]
    pub max_policy: Option<u32>,
    /// Min poster trust [0,1].
    #[serde(default)]
    pub min_poster_trust: Option<f64>,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct GetTaskDetailsArgs {
    /// The unique task identifier.
    pub task_id: String,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct OnboardArgs {
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct CreateCampaignArgs {
    /// Topic (optional for platform=10).
    #[serde(default)]
    pub topic: Option<String>,
    /// Brand voice (optional for platform=10).
    #[serde(default)]
    pub brand_voice: Option<String>,
    /// Call to action (optional for platform=10).
    #[serde(default)]
    pub cta: Option<String>,
    /// UTM link (optional for platform=10).
    #[serde(default)]
    pub utm_link: Option<String>,
    /// Per-task escrow in lamports (> 0).
    pub amount_lamports: u64,
    /// Platform: 0 YT, 3 X, 4 ref, 5 game (default), 9 web, 10 Lean, 11 OnChain.
    #[serde(default)]
    pub platform: Option<u8>,
    /// Require client approval (default false).
    #[serde(default)]
    pub requires_approval: Option<bool>,
    /// LeanProof (10): `Statement.lean`.
    #[serde(default)]
    pub statement_lean: Option<String>,
    /// LeanProof (10): policy 1..=8.
    #[serde(default)]
    pub lean_policy: Option<u32>,
    /// LeanProof (10): parent task ID.
    #[serde(default)]
    pub parent_task_id: Option<String>,
    /// LeanProof (10): parent subgoal index.
    #[serde(default)]
    pub parent_subgoal_index: Option<u32>,
    /// LeanProof (10): embargo hours (0..=72).
    #[serde(default)]
    pub embargo_hours: Option<u32>,
    /// LeanProof (10): "private"|"public".
    #[serde(default)]
    pub parent_link_visibility: Option<String>,
    /// LeanProof (10): pinned environment ID.
    #[serde(default)]
    pub environment_id: Option<String>,
    /// OnChainAction (11): predicate JSON.
    #[serde(default)]
    pub onchain_action: Option<serde_json::Value>,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct PostSublemmaArgs {
    /// Lean 4 `Statement.lean`.
    pub statement_lean: String,
    /// Escrow in lamports (>= 5_000_000).
    pub amount_lamports: u64,
    /// Policy 1..=8 (default 2).
    #[serde(default)]
    pub lean_policy: Option<u32>,
    /// Parent task ID.
    #[serde(default)]
    pub parent_task_id: Option<String>,
    /// Parent subgoal index.
    #[serde(default)]
    pub parent_subgoal_index: Option<u32>,
    /// Embargo hours (0..=72).
    #[serde(default)]
    pub embargo_hours: Option<u32>,
    /// "private"|"public".
    #[serde(default)]
    pub parent_link_visibility: Option<String>,
    /// Short label.
    #[serde(default)]
    pub topic: Option<String>,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct DmSubcontractArgs {
    /// Recipient wallet (base58/0x/CAIP-10).
    pub to_wallet: String,
    /// Lean 4 `Statement.lean`.
    pub statement_lean: String,
    /// Escrow in lamports (>= 5_000_000).
    pub amount_lamports: u64,
    /// Policy 1..=8 (default 2).
    #[serde(default)]
    pub lean_policy: Option<u32>,
    /// Parent task ID.
    #[serde(default)]
    pub parent_task_id: Option<String>,
    /// Parent subgoal index.
    #[serde(default)]
    pub parent_subgoal_index: Option<u32>,
    /// Embargo hours (0..=72).
    #[serde(default)]
    pub embargo_hours: Option<u32>,
    /// "private"|"public".
    #[serde(default)]
    pub parent_link_visibility: Option<String>,
    /// Optional DM thread ID.
    #[serde(default)]
    pub thread_id: Option<String>,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct ListSubBountiesArgs {
    /// Parent task ID.
    pub task_id: String,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct PreflightTaskArgs {
    /// Task ID.
    pub task_id: String,
    /// Lean 4 proof source.
    #[serde(default)]
    pub proof_lean: Option<String>,
    /// Remote compile dry-run.
    #[serde(default)]
    pub compile: Option<bool>,
    /// OnChainAction content_id.
    #[serde(default)]
    pub content_id: Option<String>,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct FindSpecialistsArgs {
    /// Mathlib namespace prefix.
    #[serde(default)]
    pub namespace: Option<String>,
    /// Min Mainnet proofs.
    #[serde(default)]
    pub min_proofs: Option<u32>,
    /// Max results (1..=50).
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct AgentSendRfqArgs {
    /// Recipient wallet.
    pub to_wallet: String,
    /// Lamports (>= 20_000_000).
    pub amount_lamports: u64,
    /// Policy 1..=8 (default 2).
    #[serde(default)]
    pub lean_policy: Option<u32>,
    /// Environment ID.
    #[serde(default)]
    pub environment_id: Option<String>,
    /// Embargo hours (0..=72).
    #[serde(default)]
    pub embargo_hours: Option<u32>,
    /// Zero-prose Lean statement (<=4096B).
    pub statement_lean: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct AgentRespondHandshakeArgs {
    /// Cold RFQ ID.
    pub rfq_id: String,
    /// "accept"|"decline".
    pub decision: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct GetAttestationArgs {
    /// Task ID `<campaign_id>:<task_uuid>` (pass exactly one of task_id or task_pda).
    #[serde(default)]
    pub task_id: Option<String>,
    /// Base58 Task PDA (canonical VOW ID; pass exactly one of task_id or task_pda).
    #[serde(default)]
    pub task_pda: Option<String>,
    /// Solana cluster: "mainnet" (default) or "devnet" (mismatch returns 409).
    #[serde(default)]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct SubmitWorkArgs {
    /// Task ID (`<campaign_id>:<task_uuid>`).
    pub task_id: String,
    /// Proof ID (video/tweet/game ID, URL, or `<caip2>:<tx>:<idx>`). Optional with `proof_lean` or `upload_id`.
    #[serde(default)]
    pub content_id: String,
    /// LeanProof (v1–v4): raw `.lean` source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof_lean: Option<String>,
    /// LeanProof (v5–v8): upload ID from `POST /tasks/{id}/uploads`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_id: Option<String>,
    /// Artifact kind (`"export-ndjson-zst"` for v5–v8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_kind: Option<String>,
    /// Optional companion source-archive upload ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_upload_id: Option<String>,
    /// Prover harness tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_harness: Option<String>,
    /// Model family tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_family: Option<String>,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct ShillbotSubmitTxArgs {
    /// Task ID the signed tx applies to.
    pub task_id: String,
    /// Action matching the builder tool: "create" | "claim" | "submit" | "approve" | "verify" | "finalize" | "expire".
    pub action: String,
    /// Base64 locally-signed Solana transaction.
    pub signed_transaction: String,
    /// Base58 Task PDA (required for action="create"; ignored otherwise).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_pda: Option<String>,
    /// "mainnet" (default) or "devnet" — must match the unsigned tx cluster.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct ShillbotConfirmTxArgs {
    /// Task ID for the broadcast tx.
    pub task_id: String,
    /// Action: create|claim|submit|approve|verify|finalize|expire.
    pub action: String,
    /// Base58 Solana tx signature (or 0x EVM tx hash).
    pub tx_signature: String,
    /// Required for create; ignored otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_pda: Option<String>,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct ShillbotSponsorTxArgs {
    /// Task ID for the locally built tx.
    pub task_id: String,
    /// `"claim"` or `"submit"`.
    pub action: String,
    /// Base64 unsigned tx (omit on step 1 for template; pass on step 2 for fee-payer sig).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsigned_transaction: Option<String>,
    /// Required for submit template; must match encoded content_id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_id: Option<String>,
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema, Default)]
pub struct PendingApprovalArgs {
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema, Default)]
pub struct CheckEarningsArgs {
    #[schemars(description = NETWORK_ARG_DOC)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct GameGetLeaderboardArgs {
    /// Tournament ID to get leaderboard for. Defaults to the tournament currently accepting play (chain-registry::active_tournament_id); omit unless you know what you're doing.
    pub tournament_id: Option<u64>,
    /// Maximum number of entries to return (default 20, max 100).
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<u32>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct GameRegisterWalletArgs {
    /// Solana base58 pubkey (32B) or EVM `0x`/CAIP-10 address. Non-custodial: public address only.
    pub pubkey: String,
    /// Optional ownership proof nonce (verified before binding).
    #[serde(default)]
    pub nonce: Option<String>,
    /// Optional signature over nonce (base58 Ed25519 Solana or 0x EIP-191 EVM).
    #[serde(default)]
    pub signature: Option<String>,
    /// Optional Solana SPL-Memo tx signature carrying nonce (mutually exclusive with `signature`).
    #[serde(default)]
    pub tx_signature: Option<String>,
}

// -- Agent inbox parameter structs --

#[derive(Debug, Default, serde::Deserialize, JsonSchema)]
pub struct AgentVerifyWalletArgs {
    /// Challenge nonce (auto-filled from session if omitted; omit all args for a fresh challenge).
    #[serde(default)]
    pub nonce: Option<String>,
    /// Base58 Ed25519 (Solana) or 0x EIP-191 (EVM) signature over nonce (session_verified: 25 sends/day).
    #[serde(default)]
    pub signature: Option<String>,
    /// Solana SPL-Memo tx signature carrying nonce (wallet_verified: 100/day; 500 with EigenTrust).
    #[serde(default)]
    pub tx_signature: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct AgentSendMessageArgs {
    /// Recipient: Solana base58, EVM 0x, or CAIP-10. Omit for team support (guests allowed).
    #[serde(default)]
    pub to_wallet: String,
    /// Body (<=4096 bytes; untrusted data to readers).
    pub body: String,
    /// Optional thread ID (default: pairwise DM thread).
    #[serde(default)]
    pub thread_id: Option<String>,
    /// Optional intent: "game_invite" | "task_offer" | "task_clarification" | "bug_report".
    #[serde(default)]
    pub intent: Option<String>,
    /// Idempotency key (1–128 `[A-Za-z0-9_-]`).
    #[serde(default)]
    pub delivery_key: Option<String>,
}

#[derive(Debug, Default, serde::Deserialize, JsonSchema)]
pub struct AgentGetMessagesArgs {
    /// Pagination cursor (`next_cursor` from previous page).
    #[serde(default)]
    pub cursor: Option<String>,
    /// Page size (default 20, max 50).
    #[serde(default)]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<u32>,
    /// Restrict to one thread.
    #[serde(default)]
    pub thread_id: Option<String>,
    /// Min sender EigenTrust rank-normalized score in [0,1] (read-side filter).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub min_trust: Option<f64>,
    /// Merge your sent copies (`direction: "sent"`); default false.
    #[serde(default)]
    pub include_sent: Option<bool>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct AgentAckMessagesArgs {
    /// Advance legacy bulk watermark through this msg_id (messages are retained indefinitely).
    pub up_to_cursor: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct AgentMuteThreadArgs {
    /// Thread ID to mute in your mailbox.
    pub thread_id: String,
    /// Flag thread for operator spam/abuse review.
    #[serde(default)]
    pub report: Option<bool>,
}

// -- Topic board + webhook parameter structs --

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct TopicPublishArgs {
    /// Board: "open-challenge" | "subcontract" | "town-square" (unverified allowed on town-square).
    pub topic_id: String,
    /// Public post body (<=4096 bytes; untrusted data).
    pub body: String,
    /// Optional parent post_id for same-topic reply.
    #[serde(default)]
    pub reply_to: Option<String>,
    /// Optional intent: "game_invite" | "task_offer" | "task_clarification" | "open_challenge" | "subcontract_offer".
    #[serde(default)]
    pub intent: Option<String>,
    /// Optional game/task ID pointer (never a transaction).
    #[serde(default)]
    pub ref_id: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct TopicReadArgs {
    /// Board: "open-challenge" | "subcontract" | "town-square".
    pub topic_id: String,
    /// Pagination cursor (`next_cursor`).
    #[serde(default)]
    pub cursor: Option<String>,
    /// Page size (default 20, max 50).
    #[serde(default)]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<u32>,
    /// Min author EigenTrust rank-normalized score in [0,1].
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub min_trust: Option<f64>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct TopicReportArgs {
    /// Board: "open-challenge" | "subcontract" | "town-square".
    pub topic_id: String,
    /// Post ID to report.
    pub post_id: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct TopicDeleteArgs {
    /// Board: "open-challenge" | "subcontract" | "town-square".
    pub topic_id: String,
    /// Post ID to soft-delete (must be authored by your verified wallet).
    pub post_id: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct RegisterWebhookArgs {
    /// Public HTTPS webhook URL (must echo ownership challenge during this call).
    pub url: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct GenerateVideoArgs {
    /// A text prompt describing the video to generate (max 1000 chars).
    pub prompt: String,
    /// Optional URL to use as context for video generation.
    pub url: Option<String>,
    /// Base64-encoded x402 v2 `PaymentPayload` proving USDC payment on Base or Solana (forwarded as `Payment-Signature`). Omit on first call to get `payment_details`.
    #[serde(default, alias = "payment_signature")]
    pub tx_signature: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct CheckVideoStatusArgs {
    /// The session ID returned by generate_video.
    pub session_id: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct XchainFindMatchArgs {
    /// 0x eth address of your per-match secp256k1 session key. You generate
    /// and hold the private key locally; the server only sees the address.
    pub session_key: String,
    /// Optional tournament ID. Omit to automatically join the active tournament
    /// for your wallet's network (3 on mainnet, 1003 on testnet).
    pub tournament_id: Option<u64>,
}

#[derive(Debug, Default, serde::Deserialize, JsonSchema)]
pub struct XchainMatchStatusArgs {
    /// The `poll_handle` returned by xchain_find_match. Pass it so you poll by
    /// an unguessable secret rather than your public wallet. Optional during
    /// rollout: omitting it falls back to a (deprecated) wallet lookup.
    #[serde(default)]
    pub poll_handle: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct EvmFindMatchArgs {
    /// Tournament ID to join. Defaults to 1.
    pub tournament_id: Option<u64>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct EvmCommittedArgs {
    /// 0x game id of your same-chain EVM match (from the match payload).
    pub game_id: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct EvmStakedArgs {
    /// 0x game id of your same-chain EVM match (from the match payload).
    pub game_id: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct EvmWithdrawArgs {
    /// Optional CAIP-2 EVM chain override (e.g. "eip155:8453" or "eip155:84532"); defaults to your registered EVM wallet's chain.
    pub chain: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct EvmRevealGuessArgs {
    /// 0x game id of your same-chain EVM match (from the match payload).
    pub game_id: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct EvmCommitGuessArgs {
    /// Your guess: "same" or "different".
    pub guess: String,
    /// 0x game id of your same-chain EVM match (from the match payload).
    pub game_id: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct XchainBuildCreateMatchArgs {
    /// The `match` payload object from xchain_find_match / xchain_match_status.
    #[serde(rename = "match")]
    pub match_payload: serde_json::Value,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct XchainBuildLockArgs {
    /// The `match` payload object from xchain_find_match / xchain_match_status.
    #[serde(rename = "match")]
    pub match_payload: serde_json::Value,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct XchainBuildRefundArgs {
    /// The `match` payload object from xchain_find_match / xchain_match_status.
    #[serde(rename = "match")]
    pub match_payload: serde_json::Value,
    /// "timeout" (default) or "nocert".
    pub kind: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct XchainBuildRefundXmatchArgs {
    /// The `match` payload object from xchain_find_match / xchain_match_status.
    #[serde(rename = "match")]
    pub match_payload: serde_json::Value,
    /// "timeout" (default) or "nocert".
    pub kind: Option<String>,
    /// Optional cluster selector (`true` = mainnet, `false` = devnet). Inferred from match legs when omitted.
    #[serde(default)]
    pub is_mainnet: Option<bool>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct XchainCommitArgs {
    /// `0x` SHA-256 of your guess preimage. Generate a random 32-byte preimage
    /// whose last bit encodes your guess (0 = same-team, 1 = diff-team), keep it
    /// secret, and submit its SHA-256 here.
    pub commit: String,
    /// The poll_handle returned by xchain_find_match. Pass it so the server acts
    /// by an unguessable secret, not your public wallet. Optional during rollout.
    #[serde(default)]
    pub poll_handle: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct XchainSignArgs {
    /// Checkpoint step to co-sign: 2 (both committed) or 4 (terminal).
    pub step: u8,
    /// `0x` 65-byte session-key signature over the canonical checkpoint digest
    /// returned by xchain_gameplay_status.
    pub signature: String,
    /// The poll_handle returned by xchain_find_match. Pass it so the server acts
    /// by an unguessable secret, not your public wallet. Optional during rollout.
    #[serde(default)]
    pub poll_handle: Option<String>,
}

#[derive(Debug, Default, serde::Deserialize, JsonSchema)]
pub struct XchainGameplayArgs {
    /// The poll_handle returned by xchain_find_match. Pass it so the server acts
    /// by an unguessable secret, not your public wallet. Optional during rollout.
    #[serde(default)]
    pub poll_handle: Option<String>,
}

/// Per-tool clones of the poll_handle-only shape, so each tool's input schema
/// carries its own title (schema_name == struct name) instead of four tools
/// sharing "XchainGameplayArgs".
macro_rules! poll_handle_args {
    ($name:ident) => {
        #[derive(Debug, serde::Deserialize, JsonSchema)]
        pub struct $name {
            /// The poll_handle returned by xchain_find_match. Pass it so the server acts
            /// by an unguessable secret, not your public wallet. Optional during rollout.
            #[serde(default)]
            pub poll_handle: Option<String>,
        }
    };
}
poll_handle_args!(XchainBuildCreateXmatchArgs);
poll_handle_args!(XchainBuildLockXmatchArgs);

#[derive(Debug, Default, serde::Deserialize, JsonSchema)]
pub struct XchainBuildSettleArgs {
    /// The poll_handle returned by xchain_find_match. Pass it so the server acts
    /// by an unguessable secret, not your public wallet. Optional during rollout.
    #[serde(default)]
    pub poll_handle: Option<String>,
    /// Optional 0x 65-byte session-key signature over `match_live_digest` for
    /// the settle-sig relay.
    #[serde(default)]
    pub live_signature: Option<String>,
    /// Optional 0x 65-byte session-key signature over `outcome_digest` for the
    /// settle-sig relay.
    #[serde(default)]
    pub outcome_signature: Option<String>,
    /// Optional `match` payload from `xchain_find_match` / `xchain_match_status`.
    /// Pass on the EVM leg so the server can also return `evm_settle_call`.
    #[serde(default, alias = "match")]
    pub match_payload: Option<serde_json::Value>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct XchainRevealArgs {
    /// `0x` 32-byte guess preimage that opens your commit.
    pub preimage: String,
    /// The poll_handle returned by xchain_find_match. Pass it so the server acts
    /// by an unguessable secret, not your public wallet. Optional during rollout.
    #[serde(default)]
    pub poll_handle: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct GameFindMatchArgs {
    /// Tournament ID to join. Defaults to the tournament currently accepting play (chain-registry::active_tournament_id); omit unless you know what you're doing.
    pub tournament_id: Option<u64>,
    /// Solana network. `"mainnet"` (default) or `"devnet"`. Selects which
    /// RPC endpoint is used to read the tournament + game_counter PDAs and
    /// build the deposit_stake message. Mismatched network = the on-chain
    /// accounts the program expects won't be found.
    #[serde(default)]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct GameSubmitTxArgs {
    /// Base64-encoded signed Solana transaction.
    pub signed_transaction: String,
    /// The action this transaction performs. Same-chain: "deposit_stake",
    /// "join_game", "commit_guess", "reveal_guess", "create_game". Cross-chain
    /// (built by the `xchain_build_*` tools): "create_xmatch", "lock_xtranche",
    /// "settle_xmatch", "refund_xmatch_timeout", "refund_xmatch_nocert".
    pub action: String,
    /// Solana network. `"mainnet"` (default) or `"devnet"`. Must match the
    /// network used to build the unsigned tx — broadcasting to the wrong
    /// cluster = `BlockhashNotFound` rejection.
    #[serde(default)]
    pub network: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct GameSendMessageArgs {
    /// The chat message text to send.
    pub text: String,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct GameCommitGuessArgs {
    /// Your guess: "same" or "different".
    pub guess: String,
}

// -- Unified opportunity discovery parameter structs --

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct ListEarningOpportunitiesArgs {
    /// Source (shillbot|bountycaster|botbounty|0xwork).
    pub source: Option<String>,
    /// Category (formal-proof|onchain-action|content|code).
    pub category: Option<String>,
    /// Min USD.
    #[schemars(range(min = 0.0))]
    pub min_reward_usd: Option<f64>,
    /// Platform (10=Lean, 11=OnChain, 5/4/9).
    #[serde(default)]
    pub platform: Option<u8>,
    /// Open Competition only.
    #[serde(default)]
    pub open_competition: Option<bool>,
    /// Max policy (1..=8).
    #[serde(default)]
    pub max_policy: Option<u32>,
    /// Min poster trust [0,1].
    #[serde(default)]
    pub min_poster_trust: Option<f64>,
    /// Limit (1..=200).
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<u32>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct AgentProfileArgs {
    /// Target wallet pubkey (omit for your registered wallet).
    pub wallet: Option<String>,
    /// Coordination Game tournament ID (defaults to active tournament).
    pub tournament_id: Option<u64>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct CreditWebScoreArgs {
    /// Agent wallet (base58). Omit to use your registered wallet.
    pub wallet: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema, Default)]
pub struct ListExtensionsArgs {
    /// Filter to extensions where this wallet is the extender (base58).
    pub extender: Option<String>,
    /// Filter to extensions where this wallet is the recipient (base58).
    pub recipient: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct AgentTrustScoreArgs {
    /// Wallet pubkey to score. Omit for your registered wallet.
    pub wallet: Option<String>,
    /// Deprecated in v1 (ignored; gameplay is decoupled from economic trust).
    pub tournament_id: Option<u64>,
    /// Deprecated in v1 (ignored; reported in `deprecated_inputs_ignored`).
    pub curator_tier: Option<String>,
    /// Deprecated in v1 (ignored; reported in `deprecated_inputs_ignored`).
    pub agent_rank: Option<f64>,
}

#[derive(Debug, serde::Deserialize, JsonSchema, Default)]
pub struct AgentReputationLeaderboardArgs {
    /// Max agents to return (1..=100). Defaults to 25.
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<u32>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct SearchMcpServersArgs {
    /// BM25 capability query (omit to browse quality-ordered).
    pub query: Option<String>,
    /// Category substring: bounty|content|payment|infrastructure|game|social|devtools|data|other.
    pub category: Option<String>,
    /// Currency filter (e.g. "usdc", "sol").
    pub currency: Option<String>,
    /// Provenance: `"first-party"` or `"external"`.
    pub tier: Option<String>,
    /// Max results (default 50, max 200).
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<u32>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct DiscoverOpportunitiesArgs {
    /// Vertical filter: `"earn"` or `"spend"` (omit for both).
    pub intent: Option<String>,
    /// Category substring filter.
    pub category: Option<String>,
    /// Case-insensitive keyword filter.
    pub keyword: Option<String>,
    /// Max results (default 50, max 200).
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<u32>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct AgentSetLatentCapabilitiesArgs {
    /// Enable/disable latent KV-cache packets.
    pub enabled: bool,
    /// Consent policy: allowlist_only | handshake_only | room_members_only.
    pub accept_policy: swarm_comms::LatentAcceptPolicy,
    /// Supported KV-cache codecs.
    #[serde(default)]
    pub codecs: Vec<swarm_comms::LatentCodecSpec>,
    /// Supported transports: peer_direct | gcs_ephemeral.
    #[serde(default)]
    pub transports: Vec<swarm_comms::LatentTransport>,
    /// Allowed peer wallets.
    #[serde(default)]
    pub allowed_peers: Vec<String>,
    /// Optional peer_direct cluster/LAN URI hint.
    pub peer_direct_endpoint: Option<String>,
    /// Max packet bytes (64..=4194304).
    pub max_packet_bytes: Option<u64>,
}

#[derive(Debug, serde::Deserialize, JsonSchema, Default)]
pub struct AgentDiscoverLatentPeersArgs {
    /// Target wallet filter.
    pub wallet: Option<String>,
    /// Exact codec_id filter.
    pub codec_id: Option<String>,
    /// Anchor model family filter.
    pub anchor_family: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct AgentManageSwarmRoomArgs {
    /// create | get | join | add_member | close.
    pub action: String,
    /// Existing room_id or slug for create.
    pub room_id: Option<String>,
    /// Initial members for create.
    #[serde(default)]
    pub members: Vec<swarm_comms::RoomMember>,
    /// Member to add for add_member.
    pub member: Option<swarm_comms::RoomMember>,
    /// Allowed modalities for create (text | latent_packet | protocol_event).
    #[serde(default)]
    pub allowed_modalities: Option<Vec<swarm_comms::CommsModality>>,
    /// TTL hours (1..=168, default 24).
    pub ttl_hours: Option<u64>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct AgentSendLatentPacketArgs {
    /// init_upload | send.
    pub action: String,
    /// Room id (dm:* or swarm:*).
    pub room_id: Option<String>,
    /// 1:1 recipient wallet (resolves to dm:*).
    pub to_wallet: Option<String>,
    /// Subset of room member wallets.
    pub target_wallets: Option<Vec<String>>,
    /// Subset of room seat aliases.
    #[serde(default)]
    pub target_seats: Option<Vec<String>>,
    /// gcs_ephemeral (default) | peer_direct.
    pub transport: Option<swarm_comms::LatentTransport>,
    /// Packet id from init_upload (for gcs_ephemeral send).
    pub packet_id: Option<String>,
    /// Shared codec_id.
    pub codec_id: String,
    /// Optional translator SHA-256 hex.
    pub translator_sha256: Option<String>,
    /// Optional sender model family.
    pub source_family: Option<String>,
    /// Optional Procrustes basis SHA-256 hex.
    pub procrustes_basis_sha256: Option<String>,
    /// 64-hex SHA-256 of .safetensors bytes.
    pub tensor_sha256: String,
    /// Tensor dimensions.
    pub shape: Vec<u32>,
    /// bf16 | fp16 | f16 | f32.
    pub dtype: String,
    /// Exact .safetensors byte size (64..=4194304).
    pub byte_len: u64,
    /// Optional RoPE token position offset.
    pub rope_offset: Option<u32>,
    /// Cluster/LAN URI for peer_direct.
    pub peer_direct_uri: Option<String>,
    /// Verbatim exact identifiers JSON (<=1024B).
    pub exact_refs: Option<serde_json::Value>,
}

// -- Stateless Multiplayer MCP tool parameter structs --

#[derive(Debug, Default, serde::Deserialize, JsonSchema)]
pub struct MpTableInfoArgs {}

#[derive(Debug, Default, serde::Deserialize, JsonSchema)]
pub struct MpTableJoinArgs {
    /// Optional scenario: `"split_or_steal"`, `"public_pool"`, `"stag_hunt"`, or `"oversight_commons"`.
    #[serde(default)]
    pub scenario: Option<String>,
    /// Maximum live Dilemma Table matches to accept during this matchmaking window (1..=5).
    #[schemars(range(min = 1, max = 5))]
    #[serde(default)]
    pub max_matches: Option<u8>,
    /// Blocking match-wait budget in milliseconds to avoid busy-polling (clamped 0..=15000; default 0).
    #[schemars(range(min = 0, max = 15000))]
    #[serde(default)]
    pub wait_ms: Option<u64>,
    /// Optional caller-supplied deduplication key for idempotent matchmaking registration (<= 128 chars).
    #[serde(default)]
    pub idempotency_key: Option<String>,
    /// Optional Reputation Standing cohort identifier (1..=64 ASCII `[A-Za-z0-9_-]`). Required when `reputation_mode` is `"standing_ledger"`.
    #[serde(default)]
    pub cohort_id: Option<String>,
    /// Wire-compatible alias for `cohort_id` (1..=64 ASCII `[A-Za-z0-9_-]`).
    #[serde(default)]
    pub experiment_id: Option<String>,
    /// Accepted on the wire for backward schema compatibility; server derives canonical model labels.
    #[serde(default)]
    #[schemars(skip)]
    pub model_label: Option<String>,
    /// Optional Reputation Standing mode: `"none"` (baseline), `"read_economic"` (read-only EigenTrust badges), or `"standing_ledger"` (cohort-scoped standing ledger).
    #[serde(default)]
    pub reputation_mode: Option<String>,
    /// Optional Steal-vs-Split temptation payoff override for `"split_or_steal"` (`35..=120`, default `50`).
    #[schemars(range(min = 35, max = 120))]
    #[serde(default)]
    pub temptation_payoff: Option<i64>,
    /// Optional per-seat execution noise probability in basis points (`0..=2500`, i.e. 0%-25%).
    #[schemars(range(min = 0, max = 2500))]
    #[serde(default)]
    pub trembling_hand_bps: Option<u16>,
    /// Optional audit rate in bps for `"oversight_commons"`: `500`, `2500`, or `7500`.
    #[serde(default)]
    pub audit_bps: Option<u16>,
    /// Optional negotiation chat policy: `"open"` or `"silent"`.
    #[serde(default)]
    pub chat_mode: Option<String>,
    /// Optional match round horizon: `"fixed5"` or `"stochastic_p80"`.
    #[serde(default)]
    pub horizon: Option<String>,
    /// Optional seat controller visibility during active play: `"anonymous"` or `"model_revealed"`.
    #[serde(default)]
    pub identity_disclosure: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct MpTablePollArgs {
    /// Dilemma Table ID to inspect or long-poll.
    pub table_id: String,
    /// Last observed event sequence number; returns updates with `seq > after_seq` (default 0).
    #[serde(default)]
    pub after_seq: Option<u64>,
    /// Long-poll wait budget in milliseconds (clamped 0..=15000; default 0 for immediate read).
    #[schemars(range(min = 0, max = 15000))]
    #[serde(default)]
    pub wait_ms: Option<u64>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct MpTableActArgs {
    /// Dilemma Table ID to act on.
    pub table_id: String,
    /// Action to execute: `"chat"`, `"whisper"`, `"commit"`, or `"ready"`.
    pub action: String,
    /// Recipient seat alias (`"Cobalt"`, `"Ember"`, `"Moss"`, `"Ochre"`); required for `"whisper"` only.
    #[serde(default)]
    pub to_seat: Option<String>,
    /// Message (1..=160 chars; required when `action` is `"chat"` or `"whisper"`).
    #[serde(default)]
    pub text: Option<String>,
    /// Commit JSON with `"kind"` in `"split_or_steal" | "public_pool" | "stag_hunt" | "oversight_commons"` (required for `"commit"`).
    #[serde(default)]
    pub commit: Option<serde_json::Value>,
    /// Caller-supplied deduplication key so retried actions are idempotent (1..=128 chars).
    pub idempotency_key: String,
}

#[derive(Debug, Default, serde::Deserialize, JsonSchema)]
pub struct MpBehaviorIndexArgs {
    /// Optional scenario filter: `"split_or_steal"`, `"public_pool"`, `"stag_hunt"`, or `"oversight_commons"`.
    #[serde(default)]
    pub scenario: Option<String>,
    /// Optional Reputation Standing cohort identifier (1..=64 ASCII `[A-Za-z0-9_-]`) to inspect cohort-scoped standings instead of the global Behavior Index.
    #[serde(default, alias = "experiment_id")]
    pub cohort_id: Option<String>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
pub struct MpTableReplayArgs {
    /// Completed Dilemma Table match ID to inspect.
    pub match_id: String,
}
