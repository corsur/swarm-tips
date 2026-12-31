//! Per-agent game session management for the MCP server.
//!
//! Manages WebSocket connections, chain clients, and chat buffers for each
//! agent playing the Coordination Game through MCP tools. Each registered
//! wallet gets a background WS listener that dispatches messages into the
//! session's buffers.
//!
//! ```text
//! MCP tool call
//!       │
//!       ▼
//! GameSessionManager
//! ├── sessions: HashMap<wallet, Arc<Mutex<GameSession>>>
//! ├── ws_sinks: HashMap<wallet, Arc<Mutex<WsSink>>>
//! └── tx_builders: HashMap<wallet, GameChainClient>
//!       │
//!       │  Background task per session:
//!       │  ws_listener reads WsStream → dispatches to session buffers
//!       │
//!       ▼
//! game-api (WS)  +  Solana RPC (on-chain)
//! ```

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;

use anyhow::{Context, Result};
use base64::Engine;
use firestore::FirestoreDb;
use futures_util::SinkExt;
use game_api_client::ws::{MatchFoundMsg, ServerMessage, WsConnection, WsSink};
use game_api_client::GameApiClient;
use game_chain::client::GameTxBuilder;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------------------
// Session state
// ---------------------------------------------------------------------------

/// Current phase of a game session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameSessionState {
    /// Authenticated, WS connected, ready to queue.
    Connected,
    /// In the matchmaking queue.
    Queued,
    /// Match found, game joined on-chain.
    Matched,
    /// Chat phase — game is active.
    InGame,
    /// Guess committed, waiting for opponent + reveal.
    Committed,
    /// Game resolved.
    Resolved,
}

impl GameSessionState {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::Queued => "queued",
            Self::Matched => "matched",
            Self::InGame => "in_game",
            Self::Committed => "committed",
            Self::Resolved => "resolved",
        }
    }

    fn from_str(s: &str) -> Option<Self> {
        match s {
            "connected" => Some(Self::Connected),
            "queued" => Some(Self::Queued),
            "matched" => Some(Self::Matched),
            "in_game" => Some(Self::InGame),
            "committed" => Some(Self::Committed),
            "resolved" => Some(Self::Resolved),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Firestore persistence
// ---------------------------------------------------------------------------

const MCP_SESSIONS_COLLECTION: &str = "mcp_game_sessions";

/// Hard upper bound on concurrently cached in-memory game sessions per pod (C8).
pub const MAX_IN_MEMORY_SESSIONS: usize = 10_000;

/// Per-session chat buffer bound so an abusive peer cannot grow memory unboundedly (C8).
pub const MAX_CHAT_BUFFER_MESSAGES: usize = 256;

/// Hard upper bound on pending nonce -> tournament_id mappings from `game_find_match`.
const MAX_PENDING_FIND_MATCHES: usize = 4_096;

/// Whether an in-memory session is safe to evict under memory pressure:
/// resolved games and unauthenticated idle registrations carry no unpersisted
/// preimage or active match state.
fn is_evictable_session(s: &GameSession) -> bool {
    if s.commit_preimage.is_some() {
        return false;
    }
    match s.state {
        GameSessionState::Resolved => true,
        GameSessionState::Connected => s.jwt.is_empty(),
        GameSessionState::Queued
        | GameSessionState::Matched
        | GameSessionState::InGame
        | GameSessionState::Committed => false,
    }
}

/// Pinned Solana cluster recorded when a guess commitment is built/landed
/// (`ISA-MCP-3`). Ensures `build_reveal_tx` and `load_reveal_inputs` always
/// query the exact cluster where `commit_guess` landed so a mid-game network
/// argument can never query the wrong cluster and wipe `commit_preimage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommittedCluster {
    Mainnet,
    Devnet,
    Default,
}

impl CommittedCluster {
    fn from_network(network: Option<&str>) -> Self {
        match network {
            Some("devnet") => Self::Devnet,
            Some("mainnet") => Self::Mainnet,
            _ => Self::Default,
        }
    }

    fn as_network_opt(self) -> Option<&'static str> {
        match self {
            Self::Devnet => Some("devnet"),
            Self::Mainnet => Some("mainnet"),
            Self::Default => None,
        }
    }
}

/// Resolve the authoritative cluster to query for a committed/revealing
/// session: prefers the commit-pinned cluster (`committed_cluster`) over
/// mutable `network` (`ISA-MCP-3`).
fn effective_reveal_network(s: &GameSession) -> Option<String> {
    match s.committed_cluster {
        Some(cluster) => cluster.as_network_opt().map(str::to_string),
        None => s.network.clone(),
    }
}

/// Resolve the authoritative cluster for a persisted session document: prefers
/// `committed_cluster` over mutable `network` so restore liveness checks never
/// probe the wrong cluster and delete a live `Committed` session (`ISA-MCP-3`).
fn effective_persisted_network(persisted: &PersistedGameSession) -> Option<&str> {
    match persisted.committed_cluster {
        Some(cluster) => cluster.as_network_opt(),
        None => persisted.network.as_deref(),
    }
}

/// Whether `build_find_match_tx` may mutate `s.network` and `s.tournament_id`.
/// Neither an unverified caller (`P0-07`) nor a verified caller mid-game
/// (`Queued`/`Matched`/`InGame`/`Committed` or holding `commit_preimage`,
/// `ISA-MCP-3`) may overwrite an active session's cluster or tournament while
/// building an unsigned `deposit_stake` tx — pending `network` and
/// `tournament_id` are committed onto the session ONLY in `after_deposit_stake`
/// after the signed `deposit_stake` confirms on-chain.
fn should_mutate_session_on_find_match(caller_verified: bool, s: &GameSession) -> bool {
    caller_verified && is_evictable_session(s)
}

/// Reset prior game fields once a newly signed `deposit_stake` transaction has
/// been cryptographically verified and authenticated via `/auth/session`.
/// Clears ANY prior state (including timed-out/abandoned `Queued`/`Matched`/`InGame`/`Committed`
/// sessions, not only `Resolved`) so an orphaned game never permanently bricks a wallet.
fn reset_session_for_new_stake(s: &mut GameSession) {
    s.state = GameSessionState::Connected;
    s.game_id = None;
    s.session_id = None;
    s.role = None;
    s.chat_buffer.clear();
    s.match_found = None;
    s.matchup_commitment = None;
    s.commit_preimage = None;
    s.committed_cluster = None;
    s.game_ready = None;
    s.reveal_data = None;
}

/// Append a chat line while keeping `buf.len() <= cap` (FIFO drop of oldest).
fn push_bounded_chat(buf: &mut Vec<String>, text: String, cap: usize) {
    if cap == 0 {
        return;
    }
    if buf.len() >= cap {
        let excess = buf.len().saturating_sub(cap).saturating_add(1);
        buf.drain(0..excess.min(buf.len()));
    }
    buf.push(text);
}

/// Headroom over the stake a wallet needs before we let it deposit: rent for the
/// game PDA plus transaction fees for the deposit/commit/reveal sequence. The
/// stake itself is read LIVE from GlobalConfig (client::stake_lamports) — never
/// a compile-time constant, which is what broke mainnet on the 2026-08 re-peg.
const STAKE_FEE_BUFFER_LAMPORTS: u64 = 20_000_000;

/// Firestore document for persisted MCP game session state.
///
/// Stored on every state transition so that pod restarts do not lose
/// critical state (especially `commit_preimage_hex`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedGameSession {
    pub wallet: String,
    pub jwt: String,
    pub state: String,
    pub game_id: Option<u64>,
    pub tournament_id: Option<u64>,
    pub session_id: Option<String>,
    pub role: Option<u8>,
    pub matchup_commitment: Option<String>,
    /// Hex-encoded `[u8; 32]` — critical for the reveal step.
    pub commit_preimage_hex: Option<String>,
    pub game_ready: Option<u64>,
    pub reveal_data: Option<String>,
    #[serde(default)]
    pub network: Option<String>,
    /// Cluster pinned when entering `Committed` so reveal always queries the
    /// exact cluster where `commit_guess` landed (`ISA-MCP-3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_cluster: Option<CommittedCluster>,
    pub updated_at: firestore::FirestoreTimestamp,
}

const MCP_EVM_PREIMAGES_COLLECTION: &str = "mcp_evm_preimages";

/// Firestore document holding a same-chain EVM player's guess preimage between
/// commit and reveal — the EVM analog of `commit_preimage_hex` on the Solana
/// session. The EVM game keeps no in-memory session in mcp-server (its tools are
/// stateless proxies), so the preimage is stored keyed by wallet+game_id and
/// recovered at reveal time. Without it a reconnecting agent can't reveal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvmPreimageDoc {
    /// Document id: `{wallet}:{game_id}`.
    pub id: String,
    pub wallet: String,
    pub game_id: String,
    /// Hex-encoded `[u8; 32]` guess preimage.
    pub preimage_hex: String,
    pub updated_at: firestore::FirestoreTimestamp,
}

/// Per-agent game session data, protected by `Mutex` for concurrent tool calls.
pub struct GameSession {
    pub wallet: String,
    pub jwt: String,
    pub state: GameSessionState,
    pub game_id: Option<u64>,
    pub tournament_id: Option<u64>,
    pub session_id: Option<String>,
    pub role: Option<u8>,
    pub chat_buffer: Vec<String>,
    pub match_found: Option<MatchFoundMsg>,
    pub matchup_commitment: Option<String>,
    pub commit_preimage: Option<[u8; 32]>,
    pub game_ready: Option<u64>,
    pub reveal_data: Option<String>,
    /// Solana network for this session — `Some("devnet")` routes every
    /// game-api call through `?network=devnet` and every Solana RPC read
    /// to the devnet endpoint. `None` (the default) is mainnet. Set once
    /// when `build_find_match_tx` is called with a network, then reused
    /// for the rest of the session's lifecycle so post-deposit auth,
    /// queue join, cosign, and game-state notifications all hit the same
    /// cluster the deposit was broadcast on.
    pub network: Option<String>,
    /// Cluster pinned when a commit preimage is created/confirmed (`ISA-MCP-3`).
    pub committed_cluster: Option<CommittedCluster>,
}

impl GameSession {
    /// Reset per-game fields when entering the matchmaking queue for a new game
    /// so stale state (`match_found`, `game_id`, `commit_preimage`, `reveal_data`)
    /// from a prior match in the same session cannot bleed into the new match.
    pub fn reset_for_queue(&mut self, tournament_id: u64) {
        self.state = GameSessionState::Queued;
        self.tournament_id = Some(tournament_id);
        self.game_id = None;
        self.session_id = None;
        self.role = None;
        self.chat_buffer.clear();
        self.match_found = None;
        self.matchup_commitment = None;
        self.commit_preimage = None;
        self.committed_cluster = None;
        self.game_ready = None;
        self.reveal_data = None;
    }
}

/// Status returned by `check_match`.
#[derive(Debug, Serialize)]
pub struct MatchStatus {
    pub status: String,
    pub game_id: Option<u64>,
    pub role: Option<u8>,
    /// Base64-encoded unsigned transaction message (when status = "needs_signature").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsigned_tx: Option<String>,
    /// What action this transaction performs (e.g., "join_game", "create_game").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Matchmaker's cosignature (base64, for create_game multi-sig assembly).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matchmaker_signature: Option<String>,
    /// Matchmaker's pubkey (base58) corresponding to `matchmaker_signature`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matchmaker_pubkey: Option<String>,
    /// Blockhash used for the unsigned transaction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blockhash: Option<String>,
}

/// Outcome of `build_reveal_tx`: waiting for opponent, unsigned reveal tx ready,
/// or game already terminal on-chain (`Resolved` / `Cancelled`).
pub enum RevealTxOutcome {
    Waiting,
    Ready(game_chain::client::UnsignedTx),
    AlreadyTerminal(String),
}

/// Game result from on-chain state.
#[derive(Debug, Serialize)]
pub struct GameResult {
    pub status: String,
    pub game_id: u64,
    pub p1_guess: u8,
    pub p2_guess: u8,
    pub state: String,
}

// ---------------------------------------------------------------------------
// Manager
// ---------------------------------------------------------------------------

/// Manages all active game sessions. Thread-safe, shared across MCP tool calls.
///
/// Holds RPC URLs for both networks (mainnet + devnet) so per-call tools
/// (`game_find_match`, `game_submit_tx`) can route to the cluster the
/// caller specifies. The cached `tx_builders` is keyed by wallet only and
/// uses the cluster-default URL — matched the original mainnet-only flow.
/// Anything that needs a non-default network builds an ephemeral
/// GameTxBuilder via `tx_builder_for_network`. See the 2026-05-09 devnet
/// gameplay E2E sweep: human-vs-agent's MCP-driven agent submitted its
/// deposit_stake to mainnet (the only RPC the cached builder knew about)
/// while the test was running on devnet → AccountNotInitialized for the
/// devnet-only Tournament PDA.
pub struct GameSessionManager {
    sessions: RwLock<HashMap<String, Arc<Mutex<GameSession>>>>,
    ws_sinks: Arc<RwLock<HashMap<String, Arc<Mutex<WsSink>>>>>,
    tx_builders: RwLock<HashMap<String, GameTxBuilder>>,
    /// Cancellation tokens for background WS listener tasks.
    /// Cancelled in `close_ws()` / `cleanup()` to stop dangling reconnect loops.
    ws_cancel_tokens: Arc<RwLock<HashMap<String, CancellationToken>>>,
    /// Ephemeral `nonce -> tournament_id` cache populated by `build_find_match_tx`
    /// so `after_deposit_stake` does not rely on mutating an active `GameSession`
    /// before wallet ownership is proved by the signed `deposit_stake` tx.
    pending_find_matches: RwLock<HashMap<String, u64>>,
    /// Ephemeral `nonce -> X-Client-Region` cache populated by
    /// `build_find_match_tx_with_region` so `after_deposit_stake` can propagate
    /// the caller's edge region onto `POST /queue/join` even if the follow-up
    /// `game_submit_tx` lacks the header.
    pending_find_match_regions: RwLock<HashMap<String, String>>,
    game_api_url: String,
    request_transport: Option<Arc<dyn api_transport::RequestTransport>>,
    realtime: Arc<dyn game_api_client::ws::RealtimeConnector>,
    shutdown: CancellationToken,
    solana_rpc_url: String,
    solana_rpc_url_mainnet: Option<String>,
    solana_rpc_url_devnet: String,
    is_staging: bool,
    /// Server-configured default Solana network (`SOLANA_NETWORK`, e.g.
    /// `"mainnet"` or `"devnet"`). Used by `effective_network_is_mainnet` to
    /// ensure non-mainnet servers never persist Mainnet `WalletVerified` proofs.
    default_network: String,
    internal_jwt_secret: Option<String>,
    db: Option<Arc<FirestoreDb>>,
    #[cfg(test)]
    test_persisted_store: Option<Arc<std::sync::Mutex<HashMap<String, PersistedGameSession>>>>,
}

/// Inputs assembled from the in-memory session for `build_reveal_tx`.
/// Only constructed once all four fields are present — the loader returns
/// `None` while still waiting for the opponent's reveal_data.
struct RevealInputs {
    game_id: u64,
    tournament_id: u64,
    preimage: [u8; 32],
    r_matchup: [u8; 32],
}

fn decode_signed_tx(signed_tx_b64: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(signed_tx_b64)
        .context("invalid base64 signed transaction")
}

/// The SPL-Memo nonce carried by a signed transaction, if any.
///
/// game-api's `/auth/session` requires the nonce that is INSIDE the transaction
/// being authenticated with. Reading it back out of the tx we are about to
/// broadcast is deliberately STATELESS: the nonce was previously stashed on the
/// in-memory GameSession, which is lost whenever a session is rehydrated from
/// Firestore on another instance — so a two-agent run spread across instances
/// failed with "no auth nonce for this stake" while single-agent runs passed.
/// The transaction is the one place the nonce is guaranteed to be.
fn memo_nonce_from_signed_tx(signed_bytes: &[u8]) -> Option<String> {
    let tx: solana_sdk::transaction::Transaction = bincode::deserialize(signed_bytes).ok()?;
    let keys = &tx.message.account_keys;
    tx.message.instructions.iter().find_map(|ix| {
        let program = keys.get(ix.program_id_index as usize)?;
        if *program != game_chain::instructions::MEMO_PROGRAM_ID {
            return None;
        }
        String::from_utf8(ix.data.clone()).ok()
    })
}

/// Whether `action` is a cross-chain (Solana↔EVM) Solana-leg tx submitted via
/// `game_submit_tx`. These broadcast like any Solana tx but, unlike same-chain
/// actions, drive no `GameSession` state machine — settlement happens off the
/// MCP session via checkpoint relay + settle.
fn is_xchain_solana_action(action: &str) -> bool {
    matches!(
        action,
        "create_xmatch"
            | "lock_xtranche"
            | "refund_xmatch_nocert"
            | "refund_xmatch_timeout"
            | "settle_xmatch"
    )
}

/// Emit the critical business event for a confirmed cross-chain Solana-leg tx.
/// Cross-chain matches have no on-chain `Game` and no MCP session state to
/// advance, so observability is the entire post-submit responsibility.
fn log_xchain_solana_action(wallet: &str, action: &str, sig: &str) {
    let event = match action {
        "create_xmatch" => "cross-chain Solana leg funded",
        "lock_xtranche" => "cross-chain Solana leg locked",
        "refund_xmatch_nocert" => "cross-chain Solana refund (no-cert) settled",
        "refund_xmatch_timeout" => "cross-chain Solana refund (timeout) settled",
        "settle_xmatch" => "cross-chain Solana leg settled",
        _ => "cross-chain Solana action confirmed",
    };
    tracing::info!(wallet = %wallet, action = %action, sig = %sig, "{event}");
}

/// Agent-facing result for a confirmed cross-chain Solana-leg tx, including the
/// next step the agent should take.
fn xchain_submit_result(action: &str, sig: &str) -> serde_json::Value {
    let next_step = match action {
        "create_xmatch" => {
            "Your Solana leg is funded. Once the EVM leg funds too, lock your leg \
             via xchain_build_lock_xmatch (permissionless — you pay only the fee); the EVM \
             player locks theirs via xchain_build_lock. Both legs must be Locked before settle."
        }
        "lock_xtranche" => {
            "Your Solana leg is locked. After both legs lock, play out the match \
             (co-signed checkpoints) and assemble the settle with your session key."
        }
        "settle_xmatch" => {
            "Settlement submitted. Read your PlayerProfile / on-chain balance \
             to confirm the payout."
        }
        _ => "Refund submitted; your stake has been returned to your wallet.",
    };
    serde_json::json!({
        "tx_signature": sig,
        "status": "submitted",
        "next_step": next_step,
    })
}

/// Pure function: route a per-call network argument to one of the configured
/// RPC URLs (`C-4`). Extracted so `GameSessionManager::pick_rpc_url` can be
/// tested without standing up a real `FirestoreDb`.
///
/// In staging (`is_staging` or `mainnet.is_none()`):
/// - explicit `Some("mainnet" | "mainnet-beta")` fails closed with `INVALID_NETWORK`.
/// - omitted `None` defaults to `devnet` so staging never hits public Mainnet.
fn pick_rpc_url_for_network<'a>(
    network: Option<&str>,
    default: &'a str,
    mainnet: Option<&'a str>,
    devnet: &'a str,
    is_staging: bool,
) -> Result<&'a str> {
    match network {
        Some("devnet") => Ok(devnet),
        Some("mainnet") | Some("mainnet-beta") => {
            if is_staging {
                anyhow::bail!("INVALID_NETWORK: Mainnet RPC is disabled in staging");
            }
            match mainnet {
                Some(url) if !url.is_empty() => Ok(url),
                _ => anyhow::bail!("INVALID_NETWORK: Mainnet RPC is disabled in staging"),
            }
        }
        None => {
            if is_staging || mainnet.is_none() {
                Ok(devnet)
            } else {
                Ok(default)
            }
        }
        _ => {
            if is_staging || mainnet.is_none() {
                Ok(devnet)
            } else {
                Ok(default)
            }
        }
    }
}

/// `MATCHUP_TYPE_UNSET` from the on-chain `Game` struct. Mirrored here
/// so we don't take a build-time dep on the program crate just to read
/// one constant. The on-chain value is the source of truth — see
/// `programs/coordination-game/src/state/game.rs`.
const MATCHUP_TYPE_UNSET: u8 = 255;

/// Decide whether to pass `r_matchup` on the reveal_guess transaction
/// based on the current on-chain matchup_type.
///
/// `Some(r_matchup)` when we are the first revealer (`matchup_type ==
/// MATCHUP_TYPE_UNSET`); `None` when the opponent already revealed
/// (`matchup_type` is now 0 or 1) — the on-chain program rejects with
/// `RMatchupMismatch` (error 6032) if the second revealer passes
/// r_matchup. Pure function so the contract is tested without the
/// validator. Mirrors the same guard in the browser's
/// `frontend/coordination-game/src/hooks/reveal-tx.ts:submitRevealTx`.
fn pick_reveal_matchup_arg(matchup_type: u8, r_matchup: [u8; 32]) -> Option<[u8; 32]> {
    if matchup_type == MATCHUP_TYPE_UNSET {
        Some(r_matchup)
    } else {
        None
    }
}

/// Parse a hex-encoded `[u8; 32]` `r_matchup` reveal value. Used by
/// `build_reveal_tx` to convert the websocket-delivered hex string back into
/// the fixed-size byte array the on-chain instruction expects.
fn parse_r_matchup_hex(reveal_hex: &str) -> Result<[u8; 32]> {
    debug_assert!(!reveal_hex.is_empty(), "reveal_hex must be non-empty");
    let bytes = hex::decode(reveal_hex).context("invalid hex in r_matchup")?;
    let len = bytes.len();
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("r_matchup must be 32 bytes, got {}", len))?;
    // Postcondition: array length is exactly 32 bytes (enforced by type).
    debug_assert_eq!(arr.len(), 32, "r_matchup must be 32 bytes");
    Ok(arr)
}

/// Read the matchmaker pubkey from the GlobalConfig PDA on-chain.
///
/// `GlobalConfig` layout: 8-byte discriminator + 32-byte authority +
/// 32-byte matchmaker + ... — we slice `[40..72]` to extract the matchmaker.
async fn read_matchmaker_pubkey(tx_builder: &GameTxBuilder) -> Result<solana_sdk::pubkey::Pubkey> {
    let (global_config_pda, _) = game_chain::pda::global_config_pda();
    let config_data = tx_builder
        .rpc()
        .get_account_data(&global_config_pda)
        .await
        .context("failed to read global_config")?;
    // Precondition: account data must contain at least disc + authority + matchmaker.
    anyhow::ensure!(config_data.len() >= 72, "global_config data too short");
    let matchmaker =
        solana_sdk::pubkey::Pubkey::try_from(&config_data[40..72]).context("parse matchmaker")?;
    // Postcondition: a real on-chain matchmaker is non-default.
    debug_assert!(
        matchmaker != solana_sdk::pubkey::Pubkey::default(),
        "matchmaker must not be the default pubkey"
    );
    Ok(matchmaker)
}

/// Read the next-allocated game id from the game_counter PDA. Used by P1 to
/// know what `game_id` the create_game tx will assign.
async fn read_next_game_id(tx_builder: &GameTxBuilder) -> Result<u64> {
    // Delegates to game-chain so there is ONE parse of this account. The raw
    // byte-offset copy that used to live here skipped Anchor's discriminator
    // check, so a wrong account at that address parsed as a plausible id.
    tx_builder.read_game_counter().await
}

/// Extract the `game_pda` (`accounts[0]`) from a validated signed `create_game`
/// or `join_game` transaction so post-broadcast confirmation can recover the
/// authoritative `game_id` across Cloud Run pod hops (`ISA-MCP-2`).
fn extract_game_pda_from_signed_tx(
    signed_bytes: &[u8],
    action: &str,
) -> Option<solana_sdk::pubkey::Pubkey> {
    if !matches!(action, "create_game" | "join_game") {
        return None;
    }
    let expected_disc = game_chain::client::expected_action_discriminator(action).ok()?;
    let coord_program = solana_sdk::pubkey::Pubkey::from_str(
        chain_registry::platform_constants::COORDINATION_GAME_PROGRAM_ID,
    )
    .ok()?;
    let tx: solana_sdk::transaction::Transaction = bincode::deserialize(signed_bytes).ok()?;
    let mut found = None;
    for ix in &tx.message.instructions {
        let program_id = tx
            .message
            .account_keys
            .get(usize::from(ix.program_id_index))?;
        if *program_id == coord_program {
            if found.is_some() || ix.data.len() < 8 || ix.data[..8] != expected_disc {
                return None;
            }
            let pda_idx = *ix.accounts.first()?;
            found = Some(*tx.message.account_keys.get(usize::from(pda_idx))?);
        }
    }
    found
}

/// Parse and self-authenticate `game_id` from raw on-chain `Game` account data:
/// checks the 8-byte Anchor `account:Game` discriminator and proves that
/// `game_chain::pda::game_pda(game_id).0 == *game_pda` (`ISA-MCP-2`).
fn parse_game_id_from_account_data(
    game_pda: &solana_sdk::pubkey::Pubkey,
    data: &[u8],
) -> Option<u64> {
    if data.len() < 16 {
        return None;
    }
    use sha2::{Digest, Sha256};
    let disc = Sha256::digest(b"account:Game");
    if data[..8] != disc[..8] {
        return None;
    }
    let id_bytes: [u8; 8] = data[8..16].try_into().ok()?;
    let game_id = u64::from_le_bytes(id_bytes);
    if game_id == 0 {
        return None;
    }
    let (expected_pda, _) = game_chain::pda::game_pda(game_id);
    (expected_pda == *game_pda).then_some(game_id)
}

/// Pump the `Queued` (or WS-raced `Connected`) → `Matched` state transition
/// once `match_found` has arrived over the WebSocket (`ISA-MCP-7`).
/// Returns `Ok(true)` when state transitioned to `Matched`, `Ok(false)` when
/// already `Matched`, and `Err` for post-match states (`InGame`/`Committed`/`Resolved`).
fn advance_queued_to_matched(s: &mut GameSession) -> Result<bool> {
    debug_assert!(
        s.match_found.is_some(),
        "advance requires match_found populated"
    );
    match s.state {
        GameSessionState::Queued | GameSessionState::Connected => {
            let (sid, role) = {
                let mf = s.match_found.as_ref().context("match_found missing")?;
                (mf.session_id.clone(), mf.role)
            };
            s.session_id = Some(sid);
            s.role = Some(role);
            s.state = GameSessionState::Matched;
            // Postcondition: state advanced and identifying fields are populated.
            debug_assert_eq!(
                s.state,
                GameSessionState::Matched,
                "state must be Matched after advance"
            );
            Ok(true)
        }
        GameSessionState::Matched => Ok(false),
        GameSessionState::InGame | GameSessionState::Committed | GameSessionState::Resolved => {
            anyhow::bail!(
                "cannot advance session to Matched from {} state",
                s.state.as_str()
            );
        }
    }
}

/// Construct the "matched but no tx yet" `check_match` response — the agent
/// is matched on-chain but check_match doesn't need to return an unsigned tx
/// this poll (e.g. P2 still waiting for game_ready).
fn match_status_matched(game_id: Option<u64>, role: Option<u8>) -> MatchStatus {
    let status = MatchStatus {
        status: "matched".to_string(),
        game_id,
        role,
        unsigned_tx: None,
        action: None,
        matchmaker_signature: None,
        matchmaker_pubkey: None,
        blockhash: None,
    };
    debug_assert!(status.unsigned_tx.is_none(), "matched must not carry a tx");
    status
}

/// Construct the "already in_game" `check_match` response (no transaction work needed).
fn match_status_in_game(game_id: Option<u64>, role: Option<u8>) -> MatchStatus {
    // Postcondition: an in_game status only exposes session metadata, never a tx.
    let status = MatchStatus {
        status: "in_game".to_string(),
        game_id,
        role,
        unsigned_tx: None,
        action: None,
        matchmaker_signature: None,
        matchmaker_pubkey: None,
        blockhash: None,
    };
    debug_assert!(status.unsigned_tx.is_none(), "in_game must not carry a tx");
    status
}

/// Construct the "still queued" `check_match` response — no match yet.
fn match_status_queued() -> MatchStatus {
    let status = MatchStatus {
        status: "queued".to_string(),
        game_id: None,
        role: None,
        unsigned_tx: None,
        action: None,
        matchmaker_signature: None,
        matchmaker_pubkey: None,
        blockhash: None,
    };
    debug_assert!(status.game_id.is_none(), "queued must have no game_id");
    debug_assert!(status.unsigned_tx.is_none(), "queued must have no tx");
    status
}

/// Build the Firestore document for a session. Shared by the manager's
/// `persist_session` and the WS listener's write-through so the two paths can
/// never drift into storing different shapes.
fn build_persisted_doc(session: &GameSession) -> PersistedGameSession {
    PersistedGameSession {
        wallet: session.wallet.clone(),
        jwt: session.jwt.clone(),
        state: session.state.as_str().to_string(),
        game_id: session.game_id,
        tournament_id: session.tournament_id,
        session_id: session.session_id.clone(),
        role: session.role,
        matchup_commitment: session.matchup_commitment.clone(),
        commit_preimage_hex: session.commit_preimage.map(hex::encode),
        game_ready: session.game_ready,
        reveal_data: session.reveal_data.clone(),
        network: session.network.clone(),
        committed_cluster: session.committed_cluster,
        updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
    }
}

/// Write a WS-delivered state transition straight through to Firestore.
///
/// The WS listener is the ONLY producer of `match_found` / `game_ready`, and it
/// runs on whichever Cloud Run instance happened to open the socket. Without
/// this write-through the signal stays in that one instance's memory, so the
/// agent's next `game_check_match` — which load-balances freely, since the
/// service runs `sessionAffinity: false` at `maxScale: 30` — restores a session
/// that never learned it was matched and answers `queued` until the match is
/// abandoned.
///
/// Best-effort by design: a failed write must not kill the socket, since the
/// in-memory copy is still correct for polls that do land here. But it is
/// never swallowed — a persistent failure means cross-instance polls will
/// silently regress to the stall this exists to prevent.
async fn persist_ws_transition(db: &FirestoreDb, session: &GameSession, event: &str) {
    let doc = build_persisted_doc(session);
    if let Err(e) = db
        .fluent()
        .update()
        .in_col(MCP_SESSIONS_COLLECTION)
        .document_id(&session.wallet)
        .object(&doc)
        .execute::<PersistedGameSession>()
        .await
    {
        tracing::error!(
            wallet = %session.wallet,
            event,
            error = %e,
            "failed to persist WS transition — a poll on another instance will report queued"
        );
    }
}

/// Adopt a match signal that another instance recorded, into this instance's
/// in-memory session. Returns true if a signal was adopted.
///
/// Restoring from Firestore only happens at `register_wallet`. An instance that
/// restored the session BEFORE the match landed therefore holds a copy with
/// `match_found: None` forever, and every subsequent `check_match` on that
/// instance answers `queued` from stale memory no matter what the WS listener
/// on the owning instance has since persisted. Write-through alone does not
/// close that hole — the reader has to reconcile too.
///
/// Only adopts when BOTH `session_id` and `role` are present, so an unmatched
/// session is never advanced.
fn adopt_persisted_match(s: &mut GameSession, persisted: &PersistedGameSession) -> bool {
    let (Some(session_id), Some(role)) = (persisted.session_id.clone(), persisted.role) else {
        return false;
    };
    if s.match_found.is_some() {
        return false;
    }
    // Only a doc still sitting in `Matched` describes a pending match. Anything
    // further along was already consumed, and adopting it strands this session
    // on a finished game.
    if !GameSessionState::from_str(&persisted.state).is_some_and(match_is_pending) {
        return false;
    }
    s.session_id = Some(session_id.clone());
    s.role = Some(role);
    // Reconcile authoritative session metadata from the persisted match BEFORE
    // `persist_session` runs so a fresh `Connected` pod (`jwt: ""`,
    // `tournament_id: None`, `network: None`) or a stale prior-game `Connected`
    // pod never overwrites Pod A's Firestore doc with blank/stale metadata.
    if !persisted.jwt.is_empty() {
        s.jwt = persisted.jwt.clone();
    }
    if persisted.tournament_id.is_some() {
        s.tournament_id = persisted.tournament_id;
    }
    if persisted.network.is_some() || s.state == GameSessionState::Connected {
        s.network = persisted.network.clone();
    }
    if persisted.matchup_commitment.is_some() || s.state == GameSessionState::Connected {
        s.matchup_commitment = persisted.matchup_commitment.clone();
    }
    if s.state == GameSessionState::Connected {
        s.game_id = persisted.game_id;
        s.game_ready = persisted.game_ready;
        s.commit_preimage = None;
        s.committed_cluster = None;
        s.reveal_data = None;
        s.chat_buffer.clear();
    } else {
        s.game_ready = s.game_ready.or(persisted.game_ready);
    }
    s.match_found = Some(MatchFoundMsg {
        session_id,
        role,
        matchup_commitment: persisted.matchup_commitment.clone(),
        // Same-session restore: the persisted match was adopted (and guarded)
        // when it arrived; the wire tournament is not persisted separately.
        tournament_id: persisted.tournament_id,
    });
    true
}

/// Whether a persisted session's match is still PENDING (safe to adopt) or was
/// already CONSUMED by a game that has since moved on.
///
/// The WS listener sets `match_found` while the session is still `Queued` —
/// `advance_queued_to_matched` only runs later, inside `check_match` — so the
/// doc written on `ws: match_found` is `queued`, not `matched`. Both are
/// pending. `InGame`/`Committed`/`Resolved` are not: each records a match this
/// session already acted on, and re-adopting one makes the agent create a game
/// against a session that has ended.
/// Which of the probed games `(game_id, player_one, tournament_id)` is the one
/// THIS wallet just created in THIS tournament? Pure so the prediction-race
/// correction (see after_create_game) is unit-testable: prefers the predicted
/// id when it matches, otherwise the first matching id after it.
fn resolve_created_game_id(
    predicted: u64,
    probes: &[(u64, solana_sdk::pubkey::Pubkey, u64)],
    player_one: &solana_sdk::pubkey::Pubkey,
    tournament_id: u64,
) -> Option<u64> {
    probes
        .iter()
        .filter(|(id, p1, t)| *id >= predicted && p1 == player_one && *t == tournament_id)
        .map(|(id, _, _)| *id)
        .min()
}

/// Does an incoming match belong to a DIFFERENT tournament than the session's?
/// Fail-closed guard for match adoption: with one game session per wallet, a
/// second driver sharing the wallet can queue in another tournament, and its
/// pairing arrives over this session's WS. Adopting it creates a
/// cross-tournament game whose P2 can only fail (tournament ConstraintSeeds —
/// observed 2026-08-14, ~16 join retries before the match timed out). `None`
/// on either side means "cannot judge" — never block on missing information.
fn foreign_tournament(session_tournament: Option<u64>, msg_tournament: Option<u64>) -> bool {
    matches!((session_tournament, msg_tournament), (Some(s), Some(m)) if s != m)
}

fn match_is_pending(state: GameSessionState) -> bool {
    matches!(state, GameSessionState::Queued | GameSessionState::Matched)
}

/// Whether a `queued`-looking session was reconciled into a live match.
#[derive(Debug, PartialEq, Eq)]
enum ReconcileOutcome {
    /// Nothing upstream to adopt (or the read failed) — answer `queued`.
    StillQueued,
    /// A match another instance recorded was adopted; the poll may proceed.
    Adopted,
}

/// Decide whether a session with no in-memory match should adopt one that
/// another instance persisted, given the result of the Firestore read.
///
/// Split out from `check_match` so the whole decision — including both failure
/// modes — is unit-testable without a Firestore handle. The `firestore` crate
/// speaks gRPC, so the workspace's wiremock (HTTP) cannot stand in for it;
/// taking the load *result* as a parameter is what makes the seam mockable at
/// all, per the repo's "flow tests with mocked I/O ... happy-path and
/// error-path" standard.
///
/// A read failure must NOT fail the poll — the agent should keep polling — but
/// it is never swallowed: if this read is broken, cross-instance polls silently
/// regress to the stall this whole path exists to prevent.
fn reconcile_queued_session(
    s: &mut GameSession,
    loaded: Result<Option<PersistedGameSession>>,
) -> ReconcileOutcome {
    match loaded {
        Ok(Some(persisted)) if adopt_persisted_match(s, &persisted) => {
            tracing::info!(
                wallet = %s.wallet,
                session_id = ?s.session_id,
                role = ?s.role,
                "check_match: adopted match recorded by another instance"
            );
            ReconcileOutcome::Adopted
        }
        Ok(_) => ReconcileOutcome::StillQueued,
        Err(e) => {
            tracing::error!(
                wallet = %s.wallet,
                error = %e,
                "check_match: failed to reconcile session from Firestore"
            );
            ReconcileOutcome::StillQueued
        }
    }
}

/// Reconstruct an in-memory `GameSession` from a persisted Firestore document.
/// Used by `try_restore_persisted_session` to keep the (large) struct
/// initializer out of the orchestration path.
fn build_restored_session(
    wallet: &str,
    persisted: &PersistedGameSession,
    state: GameSessionState,
) -> GameSession {
    // Precondition: the wallet identifier must already be canonicalized.
    debug_assert!(!wallet.is_empty(), "wallet must be non-empty");
    // Postcondition (asserted by usage): when state is past Connected, a
    // session_id should normally exist — but Resolved sessions are filtered
    // out by the caller, so we don't enforce that here.
    let preimage = persisted
        .commit_preimage_hex
        .as_ref()
        .and_then(|h| hex::decode(h).ok())
        .and_then(|bytes| <[u8; 32]>::try_from(bytes.as_slice()).ok());
    debug_assert!(
        state != GameSessionState::Resolved,
        "Resolved sessions must not be restored"
    );
    // Rebuild the match signal from the persisted fields. `match_found` is
    // otherwise only ever set by the in-process WS listener, so a session
    // restored on a different Cloud Run instance (sessionAffinity is false and
    // maxScale is 30, so polls DO land elsewhere) would report `queued`
    // forever: `check_match` returns queued on exactly `match_found.is_none()`,
    // the agent is never handed a create_game tx, and game-api abandons the
    // paired session with "game not created within timeout".
    //
    // Requires BOTH session_id and role — a session that never matched has
    // neither, and inventing a match for it would advance an unpaired player.
    // ONLY `Matched` — a match found but not yet acted on. Every later state
    // (InGame/Committed/Resolved) records a match this session already
    // CONSUMED, and re-adopting one makes the agent "create game as P1" against
    // a session that has ended: it created game 732 three seconds after
    // queueing, 34s before the real match_found arrived, then failed
    // commit_guess with 0x1770 because that game had no opponent.
    let match_found = match (persisted.session_id.clone(), persisted.role) {
        (Some(session_id), Some(role)) if match_is_pending(state) => Some(MatchFoundMsg {
            session_id,
            role,
            matchup_commitment: persisted.matchup_commitment.clone(),
            tournament_id: persisted.tournament_id,
        }),
        _ => None,
    };
    GameSession {
        wallet: wallet.to_string(),
        jwt: persisted.jwt.clone(),
        state,
        game_id: persisted.game_id,
        tournament_id: persisted.tournament_id,
        session_id: persisted.session_id.clone(),
        role: persisted.role,
        chat_buffer: Vec::new(),
        match_found,
        matchup_commitment: persisted.matchup_commitment.clone(),
        commit_preimage: preimage,
        game_ready: persisted.game_ready,
        reveal_data: persisted.reveal_data.clone(),
        network: persisted.network.clone(),
        committed_cluster: persisted.committed_cluster.or_else(|| {
            (state == GameSessionState::Committed || preimage.is_some())
                .then(|| CommittedCluster::from_network(persisted.network.as_deref()))
        }),
    }
}

impl GameSessionManager {
    pub fn new(
        game_api_url: String,
        solana_rpc_url: String,
        solana_rpc_url_mainnet: Option<String>,
        solana_rpc_url_devnet: String,
        db: Arc<FirestoreDb>,
    ) -> Self {
        assert!(!game_api_url.is_empty(), "game_api_url must not be empty");
        assert!(
            !solana_rpc_url.is_empty(),
            "solana_rpc_url must not be empty"
        );
        if let Some(ref mainnet) = solana_rpc_url_mainnet {
            assert!(
                !mainnet.is_empty(),
                "solana_rpc_url_mainnet must not be empty when configured"
            );
        }
        assert!(
            !solana_rpc_url_devnet.is_empty(),
            "solana_rpc_url_devnet must not be empty"
        );
        Self {
            sessions: RwLock::new(HashMap::new()),
            ws_sinks: Arc::new(RwLock::new(HashMap::new())),
            tx_builders: RwLock::new(HashMap::new()),
            ws_cancel_tokens: Arc::new(RwLock::new(HashMap::new())),
            pending_find_matches: RwLock::new(HashMap::new()),
            pending_find_match_regions: RwLock::new(HashMap::new()),
            game_api_url,
            request_transport: None,
            realtime: Arc::new(game_api_client::ws::WebSocketConnector),
            shutdown: CancellationToken::new(),
            solana_rpc_url,
            solana_rpc_url_mainnet,
            solana_rpc_url_devnet,
            is_staging: false,
            default_network: "mainnet".to_string(),
            internal_jwt_secret: None,
            db: Some(db),
            #[cfg(test)]
            test_persisted_store: None,
        }
    }

    pub fn with_staging(mut self, is_staging: bool) -> Self {
        self.is_staging = is_staging;
        if is_staging && self.default_network == "mainnet" {
            self.default_network = "devnet".to_string();
        }
        self
    }

    #[cfg(test)]
    pub fn new_for_test(game_api_url: String, solana_rpc_url: String) -> Self {
        Self {
            sessions: RwLock::new(HashMap::new()),
            ws_sinks: Arc::new(RwLock::new(HashMap::new())),
            tx_builders: RwLock::new(HashMap::new()),
            ws_cancel_tokens: Arc::new(RwLock::new(HashMap::new())),
            pending_find_matches: RwLock::new(HashMap::new()),
            pending_find_match_regions: RwLock::new(HashMap::new()),
            game_api_url,
            request_transport: None,
            realtime: Arc::new(game_api_client::ws::WebSocketConnector),
            shutdown: CancellationToken::new(),
            solana_rpc_url: solana_rpc_url.clone(),
            solana_rpc_url_mainnet: Some(solana_rpc_url.clone()),
            solana_rpc_url_devnet: solana_rpc_url,
            is_staging: false,
            default_network: "mainnet".to_string(),
            internal_jwt_secret: None,
            db: None,
            test_persisted_store: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_persisted_store(
        mut self,
        store: Arc<std::sync::Mutex<HashMap<String, PersistedGameSession>>>,
    ) -> Self {
        self.test_persisted_store = Some(store);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_network_rpc_urls(mut self, mainnet: Option<String>, devnet: String) -> Self {
        self.solana_rpc_url_mainnet = mainnet;
        self.solana_rpc_url_devnet = devnet;
        self
    }

    /// Install a new WS listener sink + cancellation token for `wallet`,
    /// cancelling and closing any previous listener so repeated spawns never
    /// leak orphan in-process connections.
    async fn install_ws_listener(
        &self,
        wallet: &str,
        ws_sink: Arc<Mutex<WsSink>>,
        cancel_token: CancellationToken,
    ) {
        let (prev_sink, prev_token) = {
            let mut sinks = self.ws_sinks.write().await;
            let mut tokens = self.ws_cancel_tokens.write().await;
            let prev_sink = sinks.insert(wallet.to_string(), ws_sink);
            let prev_token = tokens.insert(wallet.to_string(), cancel_token);
            (prev_sink, prev_token)
        };
        if let Some(tok) = prev_token {
            tok.cancel();
        }
        if let Some(sink) = prev_sink {
            close_ws_sink(&sink).await;
        }
    }

    /// Cancel the background WS listener and close/drop the sink for `wallet`
    /// so in-process realtime connections (`combined-api` `GameConnector`) are
    /// torn down immediately when a game resolves or is cleaned up.
    pub(crate) async fn close_ws(&self, wallet: &str) {
        let (prev_sink, prev_token) = {
            let mut sinks = self.ws_sinks.write().await;
            let mut tokens = self.ws_cancel_tokens.write().await;
            let prev_sink = sinks.remove(wallet);
            let prev_token = tokens.remove(wallet);
            (prev_sink, prev_token)
        };
        if let Some(tok) = prev_token {
            tok.cancel();
        }
        if let Some(sink) = prev_sink {
            close_ws_sink(&sink).await;
        }
    }

    pub fn with_default_network(mut self, network: String) -> Self {
        let trimmed = network.trim();
        if !trimmed.is_empty() {
            self.default_network = trimmed.to_string();
        }
        self
    }

    pub fn default_network(&self) -> &str {
        &self.default_network
    }

    pub fn with_internal_jwt_secret(mut self, secret: Option<String>) -> Self {
        self.internal_jwt_secret = secret.filter(|s| !s.is_empty());
        self
    }

    pub fn with_transport(mut self, transport: Arc<dyn api_transport::RequestTransport>) -> Self {
        self.request_transport = Some(transport);
        self
    }

    pub fn with_shutdown(mut self, shutdown: CancellationToken) -> Self {
        self.shutdown = shutdown;
        self
    }

    pub fn with_realtime(
        mut self,
        connector: Arc<dyn game_api_client::ws::RealtimeConnector>,
    ) -> Self {
        self.realtime = connector;
        self
    }

    async fn connect_realtime(&self, jwt: &str, network: Option<&str>) -> Result<WsConnection> {
        connect_realtime(&self.realtime, &self.game_api_url, jwt, network).await
    }

    fn api_client(&self) -> Result<GameApiClient> {
        let client = GameApiClient::new(&self.game_api_url)?;
        Ok(match &self.request_transport {
            Some(transport) => client.with_transport(Arc::clone(transport)),
            None => client,
        })
    }

    fn http_client(&self) -> Result<api_transport::Client> {
        let raw = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("game-api http client build failed")?;
        let client = api_transport::Client::new(raw, std::time::Duration::from_secs(10));
        Ok(match &self.request_transport {
            Some(transport) => client.with_transport(Arc::clone(transport)),
            None => client,
        })
    }

    fn game_api_url_for_network(&self, path: &str, network: Option<&str>) -> String {
        let base = self.game_api_url.trim_end_matches('/');
        match network {
            Some(n) if !n.is_empty() => {
                format!("{base}{path}?network={}", urlencoding::encode(n))
            }
            _ => format!("{base}{path}"),
        }
    }

    /// Resolve the RPC URL for a per-call network argument. In staging
    /// (`solana_rpc_url_mainnet` is `None`), explicit `"mainnet"` fails closed
    /// with `INVALID_NETWORK` and omitted `network` defaults to `"devnet"`.
    fn pick_rpc_url(&self, network: Option<&str>) -> Result<&str> {
        pick_rpc_url_for_network(
            network,
            &self.solana_rpc_url,
            self.solana_rpc_url_mainnet.as_deref(),
            &self.solana_rpc_url_devnet,
            self.is_staging,
        )
    }

    /// Build an ephemeral GameTxBuilder for the requested network. The
    /// cached `tx_builders` map is kept for backward compat (cluster-default
    /// network only) and used by paths that don't yet take a network arg.
    /// Tools that DO take a network arg (`game_find_match`, `game_submit_tx`)
    /// call this so the broadcast lands on the right cluster.
    fn tx_builder_for_network(
        &self,
        wallet_pubkey: solana_sdk::pubkey::Pubkey,
        network: Option<&str>,
    ) -> Result<GameTxBuilder> {
        Ok(GameTxBuilder::new(
            self.pick_rpc_url(network)?,
            wallet_pubkey,
        ))
    }

    // -- Firestore persistence helpers --

    /// Mutate a `GameSession` under its lock and immediately persist the
    /// resulting snapshot so multi-pod transitions (`sessionAffinity: false`)
    /// never lose `game_id` or `state` (`ISA-MCP-2`).
    async fn mutate_and_persist<F, R>(&self, session: &Arc<Mutex<GameSession>>, f: F) -> Result<R>
    where
        F: FnOnce(&mut GameSession) -> R,
    {
        let mut s = session.lock().await;
        let out = f(&mut s);
        self.persist_session(&s).await?;
        Ok(out)
    }

    /// Persist the current session state to Firestore (write-through).
    ///
    /// Returns an error only when the session contains a commit preimage —
    /// losing the preimage means the agent can't reveal after a pod restart.
    /// For other states, Firestore failures are logged but non-fatal.
    async fn persist_session(&self, session: &GameSession) -> Result<()> {
        let Some(db) = self.db.as_ref() else {
            #[cfg(test)]
            if let Some(ref store) = self.test_persisted_store {
                store
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(session.wallet.clone(), build_persisted_doc(session));
            }
            return Ok(());
        };
        let has_preimage = session.commit_preimage.is_some();
        let doc = build_persisted_doc(session);
        if let Err(e) = db
            .fluent()
            .update()
            .in_col(MCP_SESSIONS_COLLECTION)
            .document_id(&session.wallet)
            .object(&doc)
            .execute::<PersistedGameSession>()
            .await
        {
            if has_preimage {
                // Preimage loss is critical — agent can't reveal after pod restart.
                tracing::error!(
                    wallet = %session.wallet,
                    error = %e,
                    "CRITICAL: failed to persist commit preimage to Firestore"
                );
                return Err(anyhow::anyhow!(
                    "failed to persist commit preimage — retry commit_guess"
                ));
            }
            tracing::warn!(
                wallet = %session.wallet,
                error = %e,
                "failed to persist session to Firestore (non-fatal)"
            );
        }
        Ok(())
    }

    /// Validate an EVM `game_id` before forming a Firestore document key
    /// (`{wallet}:{game_id}`), blocking path traversal and control bytes (`F4-6`).
    pub fn validate_evm_game_id(game_id: &str) -> Result<()> {
        if game_id.is_empty()
            || game_id.len() > 128
            || !game_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            anyhow::bail!("invalid game_id: must be 1..=128 ASCII [A-Za-z0-9_-] characters");
        }
        Ok(())
    }

    /// Persist a same-chain EVM guess preimage (write-through) so the reveal step
    /// can recover it after a pod restart. Keyed by wallet+game_id. Fatal on
    /// failure — like the Solana commit preimage, losing it strands the reveal.
    /// Write-once per (wallet, game_id): if a preimage already exists with the
    /// same guess bit, returns the existing preimage; if the guess bit differs,
    /// rejects so an already-committed preimage is never clobbered.
    pub async fn store_evm_preimage(
        &self,
        wallet: &str,
        game_id: &str,
        preimage: [u8; 32],
    ) -> Result<[u8; 32]> {
        Self::validate_evm_game_id(game_id)?;
        let canonical_wallet = chain_core::CanonicalWallet::parse(wallet)
            .map(|c| c.as_str().to_owned())
            .map_err(|e| anyhow::anyhow!("invalid wallet address for EVM preimage: {e}"))?;
        let Some(db) = self.db.as_ref() else {
            return Ok(preimage);
        };
        if let Some(existing) = self.load_evm_preimage(&canonical_wallet, game_id).await? {
            if (existing[31] & 1) != (preimage[31] & 1) {
                anyhow::bail!(
                    "EVM commit preimage already recorded for this game with a different guess; call game_evm_reveal_guess or retry with your original guess"
                );
            }
            return Ok(existing);
        }
        let doc = EvmPreimageDoc {
            id: format!("{canonical_wallet}:{game_id}"),
            wallet: canonical_wallet.clone(),
            game_id: game_id.to_string(),
            preimage_hex: hex::encode(preimage),
            updated_at: firestore::FirestoreTimestamp(chrono::Utc::now()),
        };
        db.fluent()
            .update()
            .in_col(MCP_EVM_PREIMAGES_COLLECTION)
            .document_id(&doc.id)
            .object(&doc)
            .execute::<EvmPreimageDoc>()
            .await
            .map_err(|e| {
                tracing::error!(wallet = %canonical_wallet, game_id, error = %e, "CRITICAL: failed to persist EVM commit preimage");
                anyhow::anyhow!("failed to persist EVM commit preimage — retry game_evm_commit_guess")
            })?;
        Ok(preimage)
    }

    /// Load a same-chain EVM guess preimage for `wallet`+`game_id`, if stored.
    /// Checks the canonicalized (lowercase EVM) document key first and falls back
    /// to the raw caller string so pre-existing mixed-case documents still resolve.
    pub async fn load_evm_preimage(&self, wallet: &str, game_id: &str) -> Result<Option<[u8; 32]>> {
        Self::validate_evm_game_id(game_id)?;
        let canonical = chain_core::CanonicalWallet::parse(wallet)
            .map(|c| c.as_str().to_owned())
            .map_err(|e| anyhow::anyhow!("invalid wallet address for EVM preimage: {e}"))?;
        let Some(db) = self.db.as_ref() else {
            return Ok(None);
        };
        let primary_key = format!("{canonical}:{game_id}");
        let mut doc: Option<EvmPreimageDoc> = db
            .fluent()
            .select()
            .by_id_in(MCP_EVM_PREIMAGES_COLLECTION)
            .obj::<EvmPreimageDoc>()
            .one(&primary_key)
            .await
            .map_err(|e| anyhow::anyhow!("failed to load EVM preimage: {e}"))?;
        if doc.is_none()
            && !wallet.contains('/')
            && !wallet.contains('\\')
            && !wallet.contains("..")
            && !wallet.bytes().any(|b| b.is_ascii_control())
        {
            let fallback_key = format!("{wallet}:{game_id}");
            if fallback_key != primary_key {
                doc = db
                    .fluent()
                    .select()
                    .by_id_in(MCP_EVM_PREIMAGES_COLLECTION)
                    .obj::<EvmPreimageDoc>()
                    .one(&fallback_key)
                    .await
                    .map_err(|e| anyhow::anyhow!("failed to load EVM preimage: {e}"))?;
            }
        }
        let Some(doc) = doc else { return Ok(None) };
        let bytes = hex::decode(&doc.preimage_hex)
            .map_err(|e| anyhow::anyhow!("stored EVM preimage is not hex: {e}"))?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("stored EVM preimage is not 32 bytes"))?;
        Ok(Some(arr))
    }

    /// Load a persisted session from Firestore, if one exists.
    ///
    /// A read failure PROPAGATES rather than degrading to `None`: registering
    /// fresh on a transient Firestore error means the next write-through
    /// overwrites the persisted doc, destroying the stored `commit_preimage`
    /// this layer exists to protect. `.one()` already distinguishes not-found
    /// (`Ok(None)`) from transport failure (`Err`), so fresh registration still
    /// happens for a genuinely absent doc.
    async fn load_persisted_session(&self, wallet: &str) -> Result<Option<PersistedGameSession>> {
        let Some(db) = self.db.as_ref() else {
            #[cfg(test)]
            if let Some(ref store) = self.test_persisted_store {
                return Ok(store
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(wallet)
                    .cloned());
            }
            return Ok(None);
        };
        db.fluent()
            .select()
            .by_id_in(MCP_SESSIONS_COLLECTION)
            .obj::<PersistedGameSession>()
            .one(wallet)
            .await
            .map_err(|e| anyhow::anyhow!("failed to load persisted session for {wallet}: {e}"))
    }

    /// Delete the persisted session document.
    async fn delete_persisted_session(&self, wallet: &str) {
        let Some(db) = self.db.as_ref() else {
            #[cfg(test)]
            if let Some(ref store) = self.test_persisted_store {
                store
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(wallet);
            }
            return;
        };
        if let Err(e) = db
            .fluent()
            .delete()
            .from(MCP_SESSIONS_COLLECTION)
            .document_id(wallet)
            .execute()
            .await
        {
            tracing::warn!(wallet = %wallet, error = %e, "failed to delete persisted session");
        }
    }

    /// Whether the in-memory session map already holds a verified/hydrated session
    /// for `wallet`. Used by `hydrate_solana_game_session_if_needed` to skip the
    /// heavy Firestore-load + balance-check path on every verified tool call —
    /// only the first verified call after a pod restart pays that cost.
    pub async fn is_registered(&self, wallet: &str) -> bool {
        self.sessions.read().await.contains_key(wallet)
    }

    /// Register an agent wallet by public key only. Non-custodial: no private
    /// key ever touches the MCP server.
    ///
    /// - When `wallet_verified == false` (unverified `register_wallet({ pubkey })`):
    ///   validates the pubkey and checks on-chain SOL balance, but NEVER plants
    ///   a blank shell into `self.sessions` / `self.tx_builders` (`F4-1`). That
    ///   prevents an unverified caller from blocking a real verified wallet's
    ///   Firestore session restore (`commit_preimage`, `jwt`, `match_found`) on
    ///   this pod. Unverified zero-auth `game_find_match` + `deposit_stake`
    ///   operate statelessly until `after_deposit_stake` proves ownership.
    /// - When `wallet_verified == true`: restores any active persisted Firestore
    ///   session (including `commit_preimage`), or registers a fresh verified
    ///   in-memory session when none exists.
    ///
    /// Returns `(wallet_pubkey, balance_lamports)`.
    pub async fn register_wallet_with_verification(
        &self,
        pubkey_b58: &str,
        wallet_verified: bool,
    ) -> Result<(String, u64)> {
        // EVM (0x) wallets are routed to the cross-chain path in the
        // register_wallet handler before reaching here; this method only ever
        // sees Solana base58 pubkeys.
        let pubkey: solana_sdk::pubkey::Pubkey = pubkey_b58
            .parse()
            .map_err(|e| anyhow::anyhow!("invalid pubkey: {e}"))?;
        let wallet = pubkey.to_string();

        let tx_builder = GameTxBuilder::new(&self.solana_rpc_url, pubkey);

        let balance = tx_builder
            .rpc()
            .get_balance(&pubkey)
            .await
            .context("failed to check wallet balance")?;

        // F4-1: Unverified callers MUST NOT plant a blank in-memory shell in
        // `self.sessions` — doing so made `is_registered(victim)` return true
        // and skipped Firestore restore when the real verified victim arrived.
        if !wallet_verified {
            tracing::info!(
                service = "coordination-mcp-server",
                wallet = %wallet,
                balance,
                "wallet validated (unverified; in-memory game session deferred until ownership proof)"
            );
            return Ok((wallet, balance));
        }

        // Never allow a re-registration to clobber an active in-memory session,
        // while allowing Resolved / unauthenticated Connected sessions to start
        // a fresh game cleanly.
        let has_active_in_memory =
            if let Some(existing) = self.sessions.read().await.get(&wallet).cloned() {
                let s = existing.lock().await;
                !is_evictable_session(&s)
            } else {
                false
            };
        if has_active_in_memory {
            self.tx_builders
                .write()
                .await
                .entry(wallet.clone())
                .or_insert(tx_builder);
            return Ok((wallet, balance));
        }

        // Enforce C8 bound on in-memory session maps before inserting a new key.
        self.ensure_session_capacity(&wallet).await?;

        if let Some(persisted) = self.load_persisted_session(&wallet).await? {
            if let Some(restored_balance) = self
                .try_restore_persisted_session(&wallet, persisted, tx_builder, balance)
                .await
            {
                return Ok((wallet, restored_balance));
            }
        }

        let tx_builder = GameTxBuilder::new(&self.solana_rpc_url, pubkey);
        self.register_fresh_session(&wallet, tx_builder, balance)
            .await;
        Ok((wallet, balance))
    }

    /// Ensure in-memory maps stay bounded by `MAX_IN_MEMORY_SESSIONS` (C8).
    /// Sweeps `Resolved` and idle unauthenticated `Connected` sessions when at
    /// capacity, cancelling any dangling WS tasks. Fails closed if all slots
    /// are occupied by genuinely active mid-game sessions.
    async fn ensure_session_capacity(&self, incoming_wallet: &str) -> Result<()> {
        if self.sessions.read().await.contains_key(incoming_wallet) {
            return Ok(());
        }
        if self.sessions.read().await.len() < MAX_IN_MEMORY_SESSIONS {
            return Ok(());
        }

        let snapshot: Vec<(String, Arc<Mutex<GameSession>>)> = self
            .sessions
            .read()
            .await
            .iter()
            .map(|(k, v)| (k.clone(), Arc::clone(v)))
            .collect();

        let mut evict_keys: Vec<String> = Vec::new();
        for (k, arc_sess) in snapshot {
            if k == incoming_wallet {
                continue;
            }
            if is_evictable_session(&*arc_sess.lock().await) {
                evict_keys.push(k);
            }
        }

        if !evict_keys.is_empty() {
            let mut evicted_sinks = Vec::new();
            {
                let mut sessions = self.sessions.write().await;
                let mut builders = self.tx_builders.write().await;
                let mut sinks = self.ws_sinks.write().await;
                let mut tokens = self.ws_cancel_tokens.write().await;
                for key in &evict_keys {
                    sessions.remove(key);
                    builders.remove(key);
                    if let Some(sink) = sinks.remove(key) {
                        evicted_sinks.push(sink);
                    }
                    if let Some(tok) = tokens.remove(key) {
                        tok.cancel();
                    }
                }
            }
            for sink in evicted_sinks {
                close_ws_sink(&sink).await;
            }
        }

        let remaining = self.sessions.read().await.len();
        anyhow::ensure!(
            remaining < MAX_IN_MEMORY_SESSIONS,
            "game session capacity reached ({MAX_IN_MEMORY_SESSIONS} active sessions) — retry shortly"
        );
        Ok(())
    }

    /// Try to restore a persisted Firestore game session for `wallet`.
    /// Returns `Some(balance)` when the session was active and was
    /// re-hydrated into the in-memory map (with a best-effort WS reconnect).
    /// Returns `None` when the session was Resolved (already cleaned up by
    /// this function) and the caller should fall through to fresh registration.
    async fn try_restore_persisted_session(
        &self,
        wallet: &str,
        persisted: PersistedGameSession,
        tx_builder: GameTxBuilder,
        balance: u64,
    ) -> Option<u64> {
        // Precondition: the wallet string is the canonical pubkey form.
        debug_assert!(!wallet.is_empty(), "wallet must be non-empty");
        let state =
            GameSessionState::from_str(&persisted.state).unwrap_or(GameSessionState::Connected);

        if state == GameSessionState::Resolved {
            // Session was resolved — clean it up so the caller can register fresh.
            self.delete_persisted_session(wallet).await;
            return None;
        }

        // A session can be persisted at Matched/Committed/InGame for a game that
        // has since RESOLVED and been closed on-chain (rent reclaimed) — e.g. the
        // agent walked away mid-match, or a run aborted after matching. Without
        // this check register_wallet restores that zombie every time and
        // game_check_match reports needs_signature forever, so the wallet can
        // NEVER start a new game. If the referenced game account is gone, the
        // game is definitively over: clean up and register fresh.
        if let Some(game_id) = persisted.game_id {
            let (game_key, _) = game_chain::pda::game_pda(game_id);
            let check_network = effective_persisted_network(&persisted);
            let check_builder_res = if let Ok(pubkey) = wallet.parse() {
                self.tx_builder_for_network(pubkey, check_network)
            } else {
                self.tx_builder_for_network(solana_sdk::pubkey::Pubkey::default(), check_network)
            };
            let check_builder = match check_builder_res {
                Ok(b) => b,
                Err(e) => {
                    tracing::warn!(
                        wallet = %wallet,
                        game_id,
                        error = %e,
                        "persisted session targets disabled network — skipping restore"
                    );
                    return None;
                }
            };
            // Distinguish "account does not exist" (definitively closed) from an
            // RPC error (transient). Only a confirmed None clears the session — a
            // network blip must not delete a live game's session.
            match check_builder
                .rpc()
                .get_account_with_commitment(&game_key, check_builder.rpc().commitment())
                .await
            {
                Ok(resp) if resp.value.is_none() => {
                    tracing::info!(
                        wallet = %wallet,
                        game_id,
                        state = persisted.state,
                        "persisted session points at a closed game — clearing zombie session"
                    );
                    self.delete_persisted_session(wallet).await;
                    return None;
                }
                Ok(_) => {} // game still exists — genuinely resumable, restore below
                Err(e) => {
                    // Transient RPC failure — do NOT delete. Restore and let the
                    // agent retry; a real zombie will be cleared next register.
                    tracing::warn!(
                        wallet = %wallet,
                        game_id,
                        error = %e,
                        "could not verify game liveness on restore — restoring session, will re-check next time"
                    );
                }
            }
        }

        tracing::info!(
            wallet = %wallet,
            state = persisted.state,
            game_id = ?persisted.game_id,
            "restoring persisted session from Firestore"
        );

        let restored = Arc::new(Mutex::new(build_restored_session(
            wallet, &persisted, state,
        )));
        self.sessions
            .write()
            .await
            .insert(wallet.to_string(), restored.clone());
        self.tx_builders
            .write()
            .await
            .insert(wallet.to_string(), tx_builder);

        // Re-establish WS if JWT is available (with timeout — JWT may be expired).
        if !persisted.jwt.is_empty() {
            self.spawn_ws_reconnect_for_restored(wallet, &persisted.jwt, &restored)
                .await;
        }
        // Postcondition: in-memory maps now have an entry for this wallet.
        debug_assert!(
            self.sessions.read().await.contains_key(wallet),
            "session must be registered after restore"
        );
        Some(balance)
    }

    /// Connect a WS for a restored session and spawn the read loop. All errors
    /// are logged and swallowed — the caller already returned `Some(balance)`
    /// so the agent can retry by calling `register_wallet` again if needed.
    async fn spawn_ws_reconnect_for_restored(
        &self,
        wallet: &str,
        jwt: &str,
        restored: &Arc<Mutex<GameSession>>,
    ) {
        // Use the session's authoritative network (`committed_cluster` when
        // pinned, else `network`) so reconnects bind to the same per-network
        // connection map the original session used.
        let network = {
            let s = restored.lock().await;
            effective_reveal_network(&s)
        };
        let ws_result = tokio::time::timeout(
            tokio::time::Duration::from_secs(10),
            self.connect_realtime(jwt, network.as_deref()),
        )
        .await;
        match ws_result {
            Err(_) => {
                tracing::warn!(
                    wallet = %wallet,
                    "WS connect timed out for restored session (JWT likely expired)"
                );
            }
            Ok(Err(e)) => {
                tracing::warn!(
                    wallet = %wallet,
                    error = %e,
                    "failed to re-establish WS for restored session"
                );
            }
            Ok(Ok(ws)) => {
                let (sink, stream) = ws.into_split();
                let ws_sink = Arc::new(Mutex::new(sink));
                let session_clone = Arc::clone(restored);
                let sink_clone = Arc::clone(&ws_sink);
                let api_url = self.game_api_url.clone();
                let realtime = Arc::clone(&self.realtime);
                let cancel_token = self.shutdown.child_token();
                let token_clone = cancel_token.clone();
                let db_clone = self.db.clone();
                let sinks_clone = Arc::clone(&self.ws_sinks);
                let tokens_clone = Arc::clone(&self.ws_cancel_tokens);
                let caller = api_transport::current_caller();
                self.install_ws_listener(wallet, ws_sink, cancel_token)
                    .await;
                tokio::spawn(async move {
                    let fut = ws_listener_with_reconnect(
                        session_clone,
                        stream,
                        sink_clone,
                        api_url,
                        realtime,
                        token_clone,
                        db_clone,
                        Some((sinks_clone, tokens_clone)),
                    );
                    if let Some(caller) = caller {
                        api_transport::with_caller(caller, fut).await;
                    } else {
                        fut.await;
                    }
                });
                tracing::info!(wallet = %wallet, "WS re-established for restored session");
            }
        }
    }

    /// Register a brand-new game session (no persisted state). JWT is empty —
    /// auth happens later when the agent submits a signed deposit_stake tx.
    async fn register_fresh_session(&self, wallet: &str, tx_builder: GameTxBuilder, balance: u64) {
        debug_assert!(!wallet.is_empty(), "wallet must be non-empty");
        let session = Arc::new(Mutex::new(GameSession {
            wallet: wallet.to_string(),
            jwt: String::new(), // populated after stake-as-auth
            state: GameSessionState::Connected,
            game_id: None,
            tournament_id: None,
            session_id: None,
            role: None,
            chat_buffer: Vec::new(),
            match_found: None,
            matchup_commitment: None,
            commit_preimage: None,
            game_ready: None,
            reveal_data: None,
            network: None,
            committed_cluster: None,
        }));

        self.sessions
            .write()
            .await
            .insert(wallet.to_string(), session);
        self.tx_builders
            .write()
            .await
            .insert(wallet.to_string(), tx_builder);

        tracing::info!(
            service = "coordination-mcp-server",
            wallet = %wallet,
            balance,
            "wallet registered (pubkey only, non-custodial)"
        );
        // Postcondition: the session is queryable via `is_registered`.
        debug_assert!(
            self.sessions.read().await.contains_key(wallet),
            "fresh session must be registered"
        );
    }

    /// Build an unsigned deposit_stake transaction for the agent to sign.
    ///
    /// `network` selects which RPC to read game_counter from and which
    /// blockhash to use. `None` falls back to the cluster default;
    /// `Some("devnet")` / `Some("mainnet")` route explicitly. The agent
    /// signs locally then submits via `submit_signed_game_tx` (which must
    /// be passed the same `network` so the broadcast lands on the same
    /// cluster).
    ///
    /// When `caller_verified` is `false` (zero-auth `deposit_stake` stake-as-auth
    /// flow), building the unsigned transaction NEVER mutates an active session's
    /// `network` or `tournament_id` (`P0-07`). Instead, `nonce -> tournament_id` is
    /// recorded out-of-band (with on-chain `Tournament` PDA fallback across Cloud
    /// Run instances), and the active session is only replaced after the wallet
    /// owner proves ownership by signing and broadcasting `deposit_stake`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub async fn build_find_match_tx(
        &self,
        wallet: &str,
        tournament_id: u64,
        network: Option<&str>,
        caller_verified: bool,
    ) -> Result<game_chain::client::UnsignedTx> {
        self.build_find_match_tx_with_region(wallet, tournament_id, network, caller_verified, None)
            .await
    }

    pub async fn build_find_match_tx_with_region(
        &self,
        wallet: &str,
        tournament_id: u64,
        network: Option<&str>,
        caller_verified: bool,
        client_region: Option<&str>,
    ) -> Result<game_chain::client::UnsignedTx> {
        let pubkey = solana_sdk::pubkey::Pubkey::from_str(wallet).context("invalid wallet")?;
        let tx_builder = self.tx_builder_for_network(pubkey, network)?;

        // Check balance before building the stake tx.
        let balance = tx_builder
            .rpc()
            .get_balance(&tx_builder.pubkey())
            .await
            .context("failed to check balance")?;
        // Live stake from GlobalConfig on THIS cluster — not a compile-time
        // constant. mainnet is 68,482,585 and devnet 50,000,000, so a constant
        // here gated mainnet players on the wrong balance.
        let stake = tx_builder.stake_lamports().await?;
        let min_balance = stake
            .checked_add(STAKE_FEE_BUFFER_LAMPORTS)
            .context("stake + fee buffer overflowed")?;
        anyhow::ensure!(
            balance >= min_balance,
            "insufficient balance: need at least {} SOL to play, have {} SOL",
            min_balance as f64 / 1_000_000_000.0,
            balance as f64 / 1_000_000_000.0
        );

        // Bind this transaction to the auth request that will cite it.
        // /auth/session requires a server-issued nonce carried as an SPL-Memo:
        // without it the endpoint accepted ANY transaction where the wallet was
        // fee payer, and Solana signatures are public. The nonce must be
        // requested BEFORE the tx is built, because it has to be inside it.
        let clean_region = client_region.map(str::trim).filter(|s| !s.is_empty());
        let nonce = if let Some(region) = clean_region {
            let url = self.game_api_url_for_network("/auth/challenge", network);
            let resp = self
                .http_client()?
                .post(&url)
                .header("X-Client-Region", region)
                .json(&serde_json::json!({ "wallet": wallet }))
                .send()
                .await?;
            let status = resp.status();
            if !status.is_success() {
                let body = api_transport::read_bounded_text(resp, 65_536)
                    .await
                    .unwrap_or_default();
                anyhow::bail!("game-api returned {status}: {body}");
            }
            let challenge: game_api_client::ChallengeResponse = resp.json().await?;
            challenge.nonce
        } else {
            let api_client = self.api_client()?.with_network(network.map(str::to_string));
            api_client.request_challenge(wallet).await?.nonce
        };
        let unsigned = tx_builder
            .build_deposit_stake_with_memo(tournament_id, &nonce)
            .await?;

        // Record `nonce -> tournament_id` out-of-band so `after_deposit_stake`
        // can resolve the tournament without mutating an active victim session
        // (or requiring an unverified blank shell in `self.sessions`).
        {
            let mut pending = self.pending_find_matches.write().await;
            if pending.len() >= MAX_PENDING_FIND_MATCHES {
                pending.clear();
            }
            pending.insert(nonce.clone(), tournament_id);
        }
        if let Some(region) = clean_region {
            let mut regions = self.pending_find_match_regions.write().await;
            if regions.len() >= MAX_PENDING_FIND_MATCHES {
                regions.clear();
            }
            regions.insert(nonce, region.to_string());
        }

        // Only pin network & tournament_id directly on an existing in-memory
        // session when the caller is already verified OR no active game session
        // exists (`P0-07`). Unverified callers have no shell in `self.sessions` (`F4-1`).
        if let Some(session_arc) = self.sessions.read().await.get(wallet).cloned() {
            let mut s = session_arc.lock().await;
            if should_mutate_session_on_find_match(caller_verified, &s) {
                s.network = network.map(str::to_string);
                s.tournament_id = Some(tournament_id);
            }
        }

        Ok(unsigned)
    }

    /// Submit a signed game transaction and run action-specific
    /// post-submission logic. Each action's branch lives in its own helper
    /// (after_deposit_stake, after_join_game, etc.).
    ///
    /// `network` must match the network used to build the unsigned tx:
    /// the broadcast goes to that cluster's RPC. Passing the wrong network
    /// here will make the RPC reject the tx with `BlockhashNotFound`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub async fn submit_signed_game_tx(
        &self,
        wallet: &str,
        signed_tx_b64: &str,
        action: &str,
        network: Option<&str>,
    ) -> Result<serde_json::Value> {
        self.submit_signed_game_tx_with_region(wallet, signed_tx_b64, action, network, None)
            .await
    }

    pub async fn submit_signed_game_tx_with_region(
        &self,
        wallet: &str,
        signed_tx_b64: &str,
        action: &str,
        network: Option<&str>,
        client_region: Option<&str>,
    ) -> Result<serde_json::Value> {
        let signed_bytes = decode_signed_tx(signed_tx_b64)?;
        let sig_str = self
            .broadcast_signed(wallet, action, &signed_bytes, network)
            .await?;

        if action == "deposit_stake" {
            let nonce = memo_nonce_from_signed_tx(&signed_bytes).context(
                "deposit_stake tx carries no SPL-Memo nonce — build it via build_find_match_tx",
            )?;
            let existing_session = self.sessions.read().await.get(wallet).cloned();
            let pending_region = self.pending_find_match_regions.write().await.remove(&nonce);
            let effective_region = client_region
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or(pending_region);
            let resolved_tournament_id = self
                .resolve_deposit_stake_tournament_id_opt(
                    wallet,
                    &nonce,
                    &signed_bytes,
                    network,
                    existing_session.as_ref(),
                )
                .await;
            self.after_deposit_stake(
                wallet,
                &sig_str,
                existing_session,
                network,
                &nonce,
                resolved_tournament_id,
                effective_region.as_deref(),
            )
            .await?;
            return Ok(serde_json::json!({
                "tx_signature": sig_str,
                "status": "submitted",
            }));
        }

        let session = self
            .sessions
            .read()
            .await
            .get(wallet)
            .context("no session for wallet")?
            .clone();

        match action {
            "join_game" => {
                self.after_join_game(wallet, &session, &signed_bytes, network)
                    .await?
            }
            "commit_guess" => self.after_commit_guess(wallet, &session).await?,
            "reveal_guess" => self.after_reveal_guess(wallet, &session).await,
            "create_game" => {
                self.after_create_game(wallet, &session, &signed_bytes, network)
                    .await?
            }
            _ if is_xchain_solana_action(action) => {
                // Cross-chain Solana-leg actions don't drive the same-chain
                // GameSession state machine (cross-chain resolution happens via
                // checkpoint relay + settle, not create→commit→reveal). The
                // broadcast above already landed the tx; here we just emit the
                // critical business event so it's queryable in Cloud Logging.
                log_xchain_solana_action(wallet, action, &sig_str);
                return Ok(xchain_submit_result(action, &sig_str));
            }
            other => {
                anyhow::bail!("unsupported action '{other}' for game_submit_tx");
            }
        }

        Ok(serde_json::json!({
            "tx_signature": sig_str,
            "status": "submitted",
        }))
    }

    /// Resolve `tournament_id` for a confirmed `deposit_stake` tx:
    /// 1. Ephemeral `nonce -> tournament_id` cache populated by `build_find_match_tx`
    ///    (zero RPC call on same instance, zero mutation of an active victim session).
    /// 2. On-chain `Tournament` PDA (`accounts[1]`) from the signed tx itself
    ///    (stateless cross-instance Cloud Run fallback).
    /// 3. Existing `session.tournament_id` fallback (e.g. unit tests without RPC).
    #[cfg_attr(not(test), allow(dead_code))]
    async fn resolve_deposit_stake_tournament_id(
        &self,
        wallet: &str,
        nonce: &str,
        signed_bytes: &[u8],
        network: Option<&str>,
        session: &Arc<Mutex<GameSession>>,
    ) -> Option<u64> {
        self.resolve_deposit_stake_tournament_id_opt(
            wallet,
            nonce,
            signed_bytes,
            network,
            Some(session),
        )
        .await
    }

    async fn resolve_deposit_stake_tournament_id_opt(
        &self,
        wallet: &str,
        nonce: &str,
        signed_bytes: &[u8],
        network: Option<&str>,
        session: Option<&Arc<Mutex<GameSession>>>,
    ) -> Option<u64> {
        if let Some(tid) = self.pending_find_matches.write().await.remove(nonce) {
            return Some(tid);
        }
        if let (Ok(pubkey), Some(tournament_pda)) = (
            solana_sdk::pubkey::Pubkey::from_str(wallet),
            game_chain::client::deposit_stake_tournament_pda(signed_bytes),
        ) {
            if let Ok(tx_builder) = self.tx_builder_for_network(pubkey, network) {
                match tx_builder.read_tournament_id(&tournament_pda).await {
                    Ok(tid) => return Some(tid),
                    Err(e) => {
                        tracing::warn!(
                            wallet = %wallet,
                            tournament_pda = %tournament_pda,
                            error = %e,
                            "failed to read tournament_id from deposit_stake Tournament PDA; falling back to session"
                        );
                    }
                }
            }
        }
        match session {
            Some(s) => s.lock().await.tournament_id,
            None => None,
        }
    }

    /// Submit the signed bytes through a `GameTxBuilder` for the requested
    /// network and return the resulting signature as a base58 string.
    async fn broadcast_signed(
        &self,
        wallet: &str,
        action: &str,
        signed_bytes: &[u8],
        network: Option<&str>,
    ) -> Result<String> {
        if action != "deposit_stake" {
            anyhow::ensure!(
                self.tx_builders.read().await.contains_key(wallet),
                "no session for wallet"
            );
        }
        let pubkey = solana_sdk::pubkey::Pubkey::from_str(wallet).context("invalid wallet")?;
        let tx_builder = self.tx_builder_for_network(pubkey, network)?;
        tracing::info!(
            wallet = %wallet,
            action = %action,
            tx_len = signed_bytes.len(),
            network = ?network,
            "submitting signed transaction"
        );
        let sig = match tx_builder
            .submit_signed_for_action(signed_bytes, action)
            .await
        {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(
                    wallet = %wallet,
                    action = %action,
                    error = %e,
                    error_debug = ?e,
                    "signed transaction failed"
                );
                return Err(e);
            }
        };
        let sig_str = sig.to_string();
        tracing::info!(
            wallet = %wallet,
            action = %action,
            sig = %sig_str,
            "signed transaction confirmed"
        );
        Ok(sig_str)
    }

    /// After deposit_stake: always re-authenticate. Reusing a previous
    /// stake's JWT against a fresh stake hits an ExpiredSignature /
    /// wrong-session 401 once the prior token TTL elapses — the fresh
    /// stake we just broadcast IS the auth credential.
    ///
    /// `network` must match the network the deposit_stake was broadcast on
    /// — the game-api fetches the tx by signature from the matching RPC
    /// to verify wallet ownership; mismatched network = "transaction not
    /// found".
    #[allow(clippy::too_many_arguments)]
    async fn after_deposit_stake(
        &self,
        wallet: &str,
        sig_str: &str,
        existing_session: Option<Arc<Mutex<GameSession>>>,
        network: Option<&str>,
        nonce: &str,
        tournament_id: Option<u64>,
        client_region: Option<&str>,
    ) -> Result<()> {
        let api_client = self.api_client()?.with_network(network.map(str::to_string));
        let auth_resp = api_client.session_auth(wallet, sig_str, nonce).await?;
        let jwt = auth_resp.token.clone();

        // Ownership is now cryptographically proven via the signed on-chain
        // `deposit_stake` + `/auth/session`. Only now materialize an in-memory
        // session if none exists yet (`F4-1`).
        let session = match existing_session {
            Some(s) => s,
            None => {
                let pubkey =
                    solana_sdk::pubkey::Pubkey::from_str(wallet).context("invalid wallet")?;
                self.ensure_session_capacity(wallet).await?;
                let tx_builder = GameTxBuilder::new(&self.solana_rpc_url, pubkey);
                self.register_fresh_session(wallet, tx_builder, 0).await;
                self.sessions
                    .read()
                    .await
                    .get(wallet)
                    .context("fresh session missing after insert")?
                    .clone()
            }
        };

        if !session.lock().await.jwt.is_empty() {
            self.close_ws(wallet).await;
            session.lock().await.jwt.clear();
        }

        // The wallet owner just proved ownership via an on-chain signed
        // `deposit_stake` + `/auth/session`. Reset ANY prior game state
        // (including stale/abandoned `Queued`/`Matched`/`InGame`/`Committed`
        // sessions from prior timed-out games, as well as `Resolved`) BEFORE
        // spawning the fresh WS listener.
        {
            let mut s = session.lock().await;
            reset_session_for_new_stake(&mut s);
            if let Some(tid) = tournament_id {
                s.tournament_id = Some(tid);
            }
            s.network = network.map(str::to_string);
        }
        self.spawn_ws_listener(wallet, &jwt, &session, network)
            .await?;
        {
            let mut s = session.lock().await;
            s.jwt = jwt;
            s.network = network.map(str::to_string);
            self.persist_session(&s).await?;
        }
        tracing::info!(wallet = %wallet, "authenticated via deposit_stake tx");

        let (jwt, tournament_id) = {
            let s = session.lock().await;
            (s.jwt.clone(), s.tournament_id)
        };
        if let Some(tid) = tournament_id {
            self.join_queue_after_stake_with_region(wallet, &jwt, tid, client_region)
                .await?;
        }
        Ok(())
    }

    async fn spawn_ws_listener(
        &self,
        wallet: &str,
        jwt: &str,
        session: &Arc<Mutex<GameSession>>,
        network: Option<&str>,
    ) -> Result<()> {
        // Carry `network` into the WS connect URL so game-api binds the
        // ws connection to the right per-network connection map. Without
        // this, an MCP agent's HTTP queue join lands in `network=devnet`
        // but its WebSocket registers as `network=mainnet` (the default),
        // so `filter_stale_entries` treats the queue entry as orphaned
        // and drops it from candidate pairings — the matchmaker then
        // pairs the human-browser with a stale grok-agent instead of
        // the MCP-driven agent. Surfaced 2026-05-09 by full-game devnet
        // e2e (game-api logs showed `WebSocket upgrade ... network=mainnet`
        // for an mcp-agent that joined queue as devnet).
        let ws = self.connect_realtime(jwt, network).await?;
        let (sink, stream) = ws.into_split();
        let ws_sink = Arc::new(Mutex::new(sink));

        let session_clone = Arc::clone(session);
        let sink_clone = Arc::clone(&ws_sink);
        let api_url = self.game_api_url.clone();
        let realtime = Arc::clone(&self.realtime);
        let cancel_token = self.shutdown.child_token();
        let token_clone = cancel_token.clone();
        let db_clone = self.db.clone();
        let sinks_clone = Arc::clone(&self.ws_sinks);
        let tokens_clone = Arc::clone(&self.ws_cancel_tokens);
        let caller = api_transport::current_caller();
        self.install_ws_listener(wallet, ws_sink, cancel_token)
            .await;
        tokio::spawn(async move {
            let fut = ws_listener_with_reconnect(
                session_clone,
                stream,
                sink_clone,
                api_url,
                realtime,
                token_clone,
                db_clone,
                Some((sinks_clone, tokens_clone)),
            );
            if let Some(caller) = caller {
                api_transport::with_caller(caller, fut).await;
            } else {
                fut.await;
            }
        });
        Ok(())
    }

    /// Recover the authoritative `game_id` directly from a validated signed
    /// `create_game` or `join_game` transaction by reading its `game_pda`
    /// (`accounts[0]`) on-chain and self-authenticating `game_pda(game_id)` (`ISA-MCP-2`).
    async fn resolve_game_id_from_signed_tx(
        &self,
        wallet: &str,
        signed_bytes: &[u8],
        action: &str,
        network: Option<&str>,
    ) -> Option<u64> {
        let game_pda = extract_game_pda_from_signed_tx(signed_bytes, action)?;
        let pubkey = solana_sdk::pubkey::Pubkey::from_str(wallet).ok()?;
        let tx_builder = self.tx_builder_for_network(pubkey, network).ok()?;
        let resp = tx_builder
            .rpc()
            .get_account_with_commitment(
                &game_pda,
                solana_sdk::commitment_config::CommitmentConfig::processed(),
            )
            .await
            .ok()?;
        let account = resp.value?;
        parse_game_id_from_account_data(&game_pda, &account.data)
    }

    async fn after_join_game(
        &self,
        wallet: &str,
        session: &Arc<Mutex<GameSession>>,
        signed_bytes: &[u8],
        network: Option<&str>,
    ) -> Result<()> {
        let (jwt, session_id, session_game_id, session_network) = {
            let s = session.lock().await;
            (
                s.jwt.clone(),
                s.session_id.clone().unwrap_or_default(),
                s.game_id
                    .filter(|&id| id > 0)
                    .or_else(|| s.game_ready.filter(|&id| id > 0)),
                s.network.clone(),
            )
        };
        let effective_network = session_network.or_else(|| network.map(str::to_string));
        let game_id = match session_game_id {
            Some(id) => id,
            None => self
                .resolve_game_id_from_signed_tx(
                    wallet,
                    signed_bytes,
                    "join_game",
                    effective_network.as_deref(),
                )
                .await
                .filter(|&id| id > 0)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "join_game confirmed on-chain but game_id could not be resolved from session or Game PDA"
                    )
                })?,
        };
        self.mutate_and_persist(session, |s| {
            s.game_id = Some(game_id);
            s.state = GameSessionState::InGame;
            s.match_found = None;
        })
        .await?;
        if !session_id.is_empty() {
            let api_client = self.api_client()?.with_network(effective_network);
            api_client
                .post_games_joined(&jwt, game_id, &session_id)
                .await?;
        }
        tracing::info!(wallet = %wallet, game_id, "P2 joined game on-chain");
        Ok(())
    }

    async fn after_commit_guess(
        &self,
        wallet: &str,
        session: &Arc<Mutex<GameSession>>,
    ) -> Result<()> {
        // Must persist preimage before we drop the lock — it has to survive a
        // pod restart between commit and reveal.
        let (jwt, session_id, network) = self
            .mutate_and_persist(session, |s| {
                s.state = GameSessionState::Committed;
                s.match_found = None;
                if s.committed_cluster.is_none() {
                    s.committed_cluster =
                        Some(CommittedCluster::from_network(s.network.as_deref()));
                }
                (
                    s.jwt.clone(),
                    s.session_id.clone().unwrap_or_default(),
                    effective_reveal_network(s),
                )
            })
            .await?;
        if !session_id.is_empty() {
            let api_client = self.api_client()?.with_network(network);
            let mut last_err = None;
            for delay_ms in [0u64, 250, 750] {
                if delay_ms > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                }
                match api_client.post_games_committed(&jwt, &session_id).await {
                    Ok(_) => {
                        last_err = None;
                        break;
                    }
                    Err(e) => {
                        tracing::warn!(wallet = %wallet, delay_ms, error = %e, "post_games_committed attempt failed");
                        last_err = Some(e);
                    }
                }
            }
            if let Some(e) = last_err {
                anyhow::bail!(
                    "commit landed on-chain but notifying game-api (/games/committed) failed: {e}"
                );
            }
        }
        tracing::info!(wallet = %wallet, "committed guess on-chain");
        Ok(())
    }

    async fn after_reveal_guess(&self, wallet: &str, session: &Arc<Mutex<GameSession>>) {
        // Write the terminal state through, like every other transition. Without
        // this the doc stays Committed, so a pod restart resurrects a stale
        // Committed session for an already-resolved game — and the restore path's
        // resolved-cleanup branch never fires.
        if let Err(e) = self
            .mutate_and_persist(session, |s| {
                s.state = GameSessionState::Resolved;
                s.commit_preimage = None;
                s.committed_cluster = None;
                s.match_found = None;
            })
            .await
        {
            tracing::warn!(wallet = %wallet, error = %e, "failed to persist resolved session");
        }
        tracing::info!(wallet = %wallet, "revealed guess on-chain");

        // Notify game-api so the backend broadcasts the WS
        // `game_resolved` message to the OPPONENT's browser/agent. Pre-fix
        // (commit pre-2026-05-09) this notification was missing, so a
        // human-vs-mcp-agent flow where the agent revealed second left
        // the human's browser stranded in the "Revealing" phase until
        // useGamePoll's 60s tick fired. The human-vs-agent e2e test then
        // timed out at the 120s outcome assertion. Best-effort — any
        // failure here is logged but doesn't override the on-chain
        // result.
        if let Err(e) = self.notify_game_resolved(wallet, session).await {
            tracing::warn!(
                wallet = %wallet,
                error = %e,
                "after_reveal_guess: failed to notify backend (non-fatal)"
            );
        }

        // Release per-game WS resources now that the game has resolved.
        self.close_ws(wallet).await;
    }

    /// Read the on-chain Game state and, if Resolved, POST /games/resolved
    /// so the backend broadcasts to all session WS connections.
    async fn notify_game_resolved(
        &self,
        wallet: &str,
        session: &Arc<Mutex<GameSession>>,
    ) -> Result<()> {
        use std::str::FromStr;
        let (game_id, session_id, jwt, network) = {
            let s = session.lock().await;
            (
                s.game_id.unwrap_or(0),
                s.session_id.clone().unwrap_or_default(),
                s.jwt.clone(),
                s.network.clone(),
            )
        };
        if game_id == 0 || session_id.is_empty() || jwt.is_empty() {
            return Ok(());
        }
        let pubkey = solana_sdk::pubkey::Pubkey::from_str(wallet)
            .context("after_reveal_guess: invalid wallet")?;
        let tx_builder = self.tx_builder_for_network(pubkey, network.as_deref())?;
        // FRESHEST, because this reads back OUR OWN write. We land a reveal and
        // immediately ask whether the game resolved; at `confirmed` our own
        // transaction can still be invisible for a slot or two. The early return
        // below then cannot tell "the opponent has not revealed yet" (a real
        // not-yet) apart from "our reveal has not surfaced yet" (a stale read),
        // and treats both as nothing-to-do — so when our reveal was the one that
        // resolved the game, the resolution is never broadcast to game-api. The
        // session stays unresolved, the opponent's poller learns nothing, and
        // the outcome is missing from collected data. A receipt proves the
        // transaction was included, not that the next read sees it.
        let game = tx_builder
            .read_game_freshest(game_id)
            .await?
            .context("after_reveal_guess: game account not found")?;
        if game.state != game_chain::GameState::Resolved {
            // Opponent hasn't revealed yet — nothing to broadcast.
            return Ok(());
        }
        let (p1_return, p2_return) = chain_core::game::derive_kind(
            game.matchup_type,
            game.p1_guess,
            game.p2_guess,
            game.first_committer,
        )
        .and_then(|kind| chain_core::game::amounts_for_kind(kind, game.stake_lamports))
        .map(|payout| (payout.p1, payout.p2))
        .unwrap_or((0, 0));
        let api_client = self.api_client()?.with_network(network);
        api_client
            .post_games_resolved(
                &jwt,
                game_id,
                game.p1_guess,
                game.p2_guess,
                p1_return,
                p2_return,
                game.matchup_type,
                game.first_committer,
                None,
                None,
            )
            .await
            .context("after_reveal_guess: post_games_resolved failed")?;
        tracing::info!(
            wallet = %wallet,
            game_id,
            "notified backend of game resolution"
        );
        Ok(())
    }

    async fn after_create_game(
        &self,
        wallet: &str,
        session: &Arc<Mutex<GameSession>>,
        signed_bytes: &[u8],
        network: Option<&str>,
    ) -> Result<()> {
        let (jwt, session_id, session_game_id, tournament_id, session_network) = {
            let s = session.lock().await;
            (
                s.jwt.clone(),
                s.session_id.clone().unwrap_or_default(),
                s.game_id.filter(|&id| id > 0),
                s.tournament_id.unwrap_or(0),
                s.network.clone(),
            )
        };
        let effective_network = session_network.or_else(|| network.map(str::to_string));

        // If session RAM missed `game_id` (e.g., pod hop before persist), recover
        // the authoritative `game_id` from the signed `create_game` transaction's
        // `game_pda` (`accounts[0]`) on-chain (`ISA-MCP-2`).
        let predicted_game_id = match session_game_id {
            Some(id) => id,
            None => self
                .resolve_game_id_from_signed_tx(
                    wallet,
                    signed_bytes,
                    "create_game",
                    effective_network.as_deref(),
                )
                .await
                .unwrap_or(0),
        };

        // Referential integrity before anything downstream consumes the id:
        // game_id was PREDICTED (read_next_game_id) before the tx landed, and
        // a concurrent create can take it. Live 2026-08-14 a T1003 game stole
        // the e2e's predicted id — game-api then told P2 to join a game whose
        // tournament differed from its own, join_game died on ConstraintSeeds,
        // and P1's commit hit InvalidGameState. Verify the landed game is OURS
        // (player_one + tournament) and scan a bounded window forward if not.
        let game_id = self
            .verify_created_game_id(
                wallet,
                predicted_game_id,
                tournament_id,
                effective_network.as_deref(),
            )
            .await?;
        self.mutate_and_persist(session, |s| {
            s.state = GameSessionState::InGame;
            s.match_found = None;
            if s.game_id != Some(game_id) {
                tracing::warn!(
                    wallet = %wallet,
                    predicted_game_id,
                    actual_game_id = game_id,
                    "create_game id prediction raced — corrected from on-chain state"
                );
                s.game_id = Some(game_id);
            }
        })
        .await?;
        if !session_id.is_empty() {
            let api_client = self.api_client()?.with_network(effective_network);
            api_client
                .post_games_started(&jwt, game_id, &session_id)
                .await?;
        }
        tracing::info!(wallet = %wallet, game_id, "P1 created game on-chain");
        Ok(())
    }

    /// Read games at `predicted..predicted + GAME_ID_SCAN_WINDOW` and return
    /// the id of the one whose `player_one` and `tournament_id` are ours.
    /// Errors if none matches — proceeding with a wrong id only defers the
    /// failure to P2's join with a much worse error.
    async fn verify_created_game_id(
        &self,
        wallet: &str,
        predicted: u64,
        tournament_id: u64,
        network: Option<&str>,
    ) -> Result<u64> {
        const GAME_ID_SCAN_WINDOW: u64 = 8;
        let pubkey = solana_sdk::pubkey::Pubkey::from_str(wallet).context("invalid wallet")?;
        let tx_builder = self.tx_builder_for_network(pubkey, network)?;
        let mut probes: Vec<(u64, solana_sdk::pubkey::Pubkey, u64)> = Vec::new();
        for id in predicted..predicted.saturating_add(GAME_ID_SCAN_WINDOW) {
            // read_game_freshest: the create tx just confirmed; a `confirmed`
            // read one slot stale would miss it and force a scan miss.
            if let Some(game) = tx_builder.read_game_freshest(id).await? {
                probes.push((id, game.player_one, game.tournament_id));
            }
        }
        resolve_created_game_id(predicted, &probes, &pubkey, tournament_id).ok_or_else(|| {
            anyhow::anyhow!(
                "created game not found in ids {predicted}..{} for wallet {wallet} \
                 tournament {tournament_id} — create landed but is not attributable",
                predicted.saturating_add(GAME_ID_SCAN_WINDOW)
            )
        })
    }

    /// Internal: join the matchmaking queue after stake deposit.
    #[cfg(test)]
    async fn join_queue_after_stake(
        &self,
        wallet: &str,
        jwt: &str,
        tournament_id: u64,
    ) -> Result<()> {
        self.join_queue_after_stake_with_region(wallet, jwt, tournament_id, None)
            .await
    }

    /// Join the matchmaking queue after stake deposit, propagating the caller's
    /// edge `X-Client-Region` header (when present) onto `POST /queue/join`.
    pub(crate) async fn join_queue_after_stake_with_region(
        &self,
        wallet: &str,
        jwt: &str,
        tournament_id: u64,
        client_region: Option<&str>,
    ) -> Result<()> {
        // Read the session's pinned network so this queue join routes to
        // the same cluster the deposit_stake landed on.
        let network = self
            .sessions
            .read()
            .await
            .get(wallet)
            .ok_or_else(|| anyhow::anyhow!("no session for wallet"))?
            .lock()
            .await
            .network
            .clone();

        // Clear stale queue entry from previous crash.
        let api_client = self.api_client()?.with_network(network.clone());
        if let Err(e) = api_client.leave_queue(jwt, tournament_id).await {
            tracing::warn!(
                service = "coordination-mcp-server",
                error = %e,
                "leave_queue failed (ignoring)"
            );
        }

        // Reset per-game fields BEFORE `join_queue`! When an opponent is already
        // waiting in the queue, `POST /queue/join` pairs synchronously and pushes
        // `ws: match_found` over the already-open WebSocket BEFORE the HTTP
        // response returns — resetting after `join_queue` clobbered `match_found`
        // ~130ms after arrival and stranded the agent in `queued` forever.
        let session = self
            .sessions
            .read()
            .await
            .get(wallet)
            .context("no session for wallet")?
            .clone();
        {
            let mut s = session.lock().await;
            s.reset_for_queue(tournament_id);
            self.persist_session(&s).await?;
        }

        // Join queue. When `internal_jwt_secret` is configured, authenticate
        // with a short-lived `typ == "svc"`, `aud == ["game-internal"]` service
        // token (matching `GameApiProxy::evmgame_join` / `xqueue_join`) so
        // `game-api` preserves `is_ai: true` instead of treating a `typ == "user"`
        // token as a human browser (`is_ai: false`).
        let request = game_api_client::QueueJoinRequest {
            tournament_id,
            is_ai: true,
            agent_version: "mcp-agent/v1",
            is_internal: false, // external agents are NOT internal
        };
        let join_bearer = self
            .internal_jwt_secret
            .as_deref()
            .and_then(|secret| {
                let verified = crate::session_binding::VerifiedWallet::from_stake_verified(wallet);
                crate::jwt::mint_svc_token(&verified, secret)
            })
            .unwrap_or_else(|| jwt.to_string());
        let join_result: Result<()> =
            if let Some(region) = client_region.map(str::trim).filter(|s| !s.is_empty()) {
                let url = self.game_api_url_for_network("/queue/join", network.as_deref());
                let resp = self
                    .http_client()?
                    .post(&url)
                    .bearer_auth(&join_bearer)
                    .header("X-Client-Region", region)
                    .json(&request)
                    .send()
                    .await
                    .map_err(anyhow::Error::from);
                match resp {
                    Ok(r) if r.status().is_success() => r
                        .json::<game_api_client::QueueJoinResponse>()
                        .await
                        .map(|_| ())
                        .map_err(anyhow::Error::from),
                    Ok(r) => {
                        let status = r.status();
                        let body = api_transport::read_bounded_text(r, 65_536)
                            .await
                            .unwrap_or_default();
                        Err(anyhow::anyhow!("game-api returned {status}: {body}"))
                    }
                    Err(e) => Err(e),
                }
            } else {
                api_client
                    .join_queue(&join_bearer, &request)
                    .await
                    .map(|_| ())
                    .map_err(Into::into)
            };
        if let Err(e) = join_result {
            let mut s = session.lock().await;
            if s.match_found.is_some() {
                // WS already delivered a synchronous `match_found` before the HTTP
                // call failed/timed out (`ISA-MCP-7`): advance to `Matched` rather
                // than rolling back to `Connected` (which deadlocks Player 2).
                if let Err(adv_err) = advance_queued_to_matched(&mut s) {
                    tracing::warn!(
                        wallet = %wallet,
                        error = %adv_err,
                        "join_queue failed after WS match_found arrived; preserving session state"
                    );
                }
                let _ = self.persist_session(&s).await;
            } else if s.state == GameSessionState::Queued {
                s.state = GameSessionState::Connected;
                let _ = self.persist_session(&s).await;
            }
            return Err(e);
        }

        tracing::info!(
            service = "coordination-mcp-server",
            wallet = %wallet,
            tournament_id,
            "joined matchmaking queue"
        );

        Ok(())
    }

    /// Check if match has been found. Handle game creation or joining based on role.
    ///
    /// - **role=0 (Player 1):** Create the game on-chain via cosign, notify game-api.
    /// - **role=1 (Player 2):** Wait for `game_ready`, then join the game on-chain.
    pub async fn check_match(&self, wallet: &str) -> Result<MatchStatus> {
        let session = self
            .sessions
            .read()
            .await
            .get(wallet)
            .context("no session for wallet")?
            .clone();

        let mut s = session.lock().await;

        // Exhaustive state gate (`ISA-MCP-7`): stale `match_found` must never
        // re-enter match creation/join once the session is `Committed` or `Resolved`.
        match s.state {
            GameSessionState::InGame => return Ok(match_status_in_game(s.game_id, s.role)),
            GameSessionState::Committed | GameSessionState::Resolved => {
                anyhow::bail!(
                    "cannot check_match while session is in {} state",
                    s.state.as_str()
                );
            }
            GameSessionState::Connected if s.match_found.is_none() => {
                let loaded = self.load_persisted_session(&s.wallet).await;
                if reconcile_queued_session(&mut s, loaded) == ReconcileOutcome::StillQueued {
                    anyhow::bail!(
                        "not queued — call game_find_match and submit deposit_stake first"
                    );
                }
            }
            GameSessionState::Connected | GameSessionState::Queued | GameSessionState::Matched => {}
        }

        // Still waiting for match — but this instance's copy may simply be
        // stale. The WS listener that owns the socket lives on ONE instance and
        // writes the match through to Firestore; a poll load-balanced here
        // (sessionAffinity is false, maxScale 30) must reconcile before it can
        // honestly say "queued", or the agent stalls until the match is
        // abandoned.
        if s.match_found.is_none() {
            let loaded = self.load_persisted_session(&s.wallet).await;
            if reconcile_queued_session(&mut s, loaded) == ReconcileOutcome::StillQueued {
                return Ok(match_status_queued());
            }
        }

        // Match found but not yet processed — advance Queued/Connected → Matched
        // and persist immediately so pod hops observe `Matched` (`ISA-MCP-2`).
        if advance_queued_to_matched(&mut s)? {
            self.persist_session(&s).await?;
        }

        let role = s.role.unwrap_or(1);
        let tournament_id = s.tournament_id.context("tournament_id not set")?;
        let _session_id = s.session_id.clone().context("session_id not set")?;
        let jwt = s.jwt.clone();

        if role == 0 {
            let commitment_hex = s
                .matchup_commitment
                .clone()
                .context("role=0 but no matchup_commitment received")?;
            drop(s);
            return self
                .check_match_player_one(wallet, tournament_id, &commitment_hex, &jwt, &session)
                .await;
        }

        // Player 2: wait for game_ready, then join. Reconcile from Firestore
        // when missing locally because the WS listener that received `game_ready`
        // may live on a different Cloud Run instance (`sessionAffinity: false`).
        if s.game_ready.is_none() {
            let w = s.wallet.clone();
            drop(s);
            if let Ok(Some(persisted)) = self.load_persisted_session(&w).await {
                let mut guard = session.lock().await;
                guard.game_ready = guard.game_ready.or(persisted.game_ready);
            }
            s = session.lock().await;
        }
        if s.game_ready.is_none() {
            let w = s.wallet.clone();
            drop(s);
            tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
            if let Ok(Some(persisted)) = self.load_persisted_session(&w).await {
                let mut guard = session.lock().await;
                guard.game_ready = guard.game_ready.or(persisted.game_ready);
            }
            s = session.lock().await;
        }

        if let Some(game_id) = s.game_ready {
            if s.state == GameSessionState::Matched {
                drop(s);
                return self
                    .check_match_player_two(wallet, tournament_id, game_id, &jwt, &session)
                    .await;
            }
        }

        Ok(match_status_matched(s.game_id, s.role))
    }

    /// Player 1 branch of `check_match`: build the create_game tx (with
    /// matchmaker cosignature), record the resulting game_id on the session,
    /// and return the `needs_signature` MatchStatus.
    async fn check_match_player_one(
        &self,
        wallet: &str,
        tournament_id: u64,
        commitment_hex: &str,
        jwt: &str,
        session: &Arc<Mutex<GameSession>>,
    ) -> Result<MatchStatus> {
        debug_assert!(!wallet.is_empty(), "wallet must be non-empty");
        debug_assert!(
            !commitment_hex.is_empty(),
            "commitment_hex must be non-empty for P1"
        );
        let (unsigned, matchmaker_sig, matchmaker_pubkey, game_id) = self
            .build_create_game_tx(wallet, tournament_id, commitment_hex, jwt)
            .await?;

        // Store game_id and persist immediately so a pod hop before
        // `game_submit_tx("create_game")` never sees `game_id == None` (`ISA-MCP-2`).
        self.mutate_and_persist(session, |s| {
            s.game_id = Some(game_id);
        })
        .await?;

        Ok(MatchStatus {
            status: "needs_signature".to_string(),
            game_id: Some(game_id),
            role: Some(0),
            unsigned_tx: Some(unsigned.transaction_b64),
            action: Some("create_game".to_string()),
            matchmaker_signature: Some(matchmaker_sig),
            matchmaker_pubkey: Some(matchmaker_pubkey),
            blockhash: Some(unsigned.blockhash),
        })
    }

    /// Player 2 branch of `check_match`: build the join_game tx, store the
    /// game_id on the session, and return the `needs_signature` MatchStatus.
    async fn check_match_player_two(
        &self,
        wallet: &str,
        tournament_id: u64,
        game_id: u64,
        jwt: &str,
        session: &Arc<Mutex<GameSession>>,
    ) -> Result<MatchStatus> {
        debug_assert!(!wallet.is_empty(), "wallet must be non-empty");
        debug_assert!(game_id > 0, "game_id must be a real on-chain id");
        // Same network-routing fix as build_create_game_tx: build the
        // join_game tx with the session's network so its blockhash matches
        // the cluster the agent will broadcast to. session_id rides along for
        // the cosign-join call — game-api signs only when the caller is this
        // session's player_two.
        let (network, session_id) = {
            let s = session.lock().await;
            let sid = s
                .session_id
                .clone()
                .ok_or_else(|| anyhow::anyhow!("session has no session_id — not matched yet"))?;
            (s.network.clone(), sid)
        };
        let pubkey = solana_sdk::pubkey::Pubkey::from_str(wallet).context("invalid wallet")?;
        let tx_builder = self.tx_builder_for_network(pubkey, network.as_deref())?;

        // Gate join_game tx construction on the on-chain Game PDA actually
        // existing in `Pending` state so P2 never receives a doomed-to-revert
        // `join_game` (`InvalidGameState / 0x1770`) while P1's `create_game`
        // is still propagating across RPC nodes.
        match tx_builder.read_game_freshest(game_id).await? {
            Some(g) if g.state == game_chain::GameState::Pending => {}
            Some(g) if g.state == game_chain::GameState::Active => {
                self.mutate_and_persist(session, |s| {
                    s.game_id = Some(game_id);
                    s.state = GameSessionState::InGame;
                    s.match_found = None;
                })
                .await?;
                return Ok(match_status_in_game(Some(game_id), Some(1)));
            }
            _ => {
                tracing::info!(
                    wallet = %wallet,
                    game_id,
                    "P2 check_match: Game PDA not yet visible as Pending on-chain; polling again"
                );
                return Ok(match_status_matched(Some(game_id), Some(1)));
            }
        }

        let matchmaker_pubkey = read_matchmaker_pubkey(&tx_builder).await?.to_string();
        let unsigned = tx_builder.build_join_game(game_id, tournament_id).await?;

        // join_game now requires the matchmaker as a co-signer; fetch the
        // co-signature so the agent can assemble it alongside its own sig. A
        // stranger can't get this (game-api checks player_two), so the open-P2
        // slot is closed for the MCP path too.
        let msg_b64 = base64::engine::general_purpose::STANDARD.encode(&unsigned.message);
        let api_client = self.api_client()?.with_network(network.clone());
        let cosign_resp = api_client
            .request_cosign_join(jwt, &session_id, &msg_b64)
            .await
            .context("failed to get matchmaker cosign for join")?;

        // Store game_id and persist immediately so a pod hop before
        // `game_submit_tx("join_game")` never sees `game_id == None` (`ISA-MCP-2`).
        self.mutate_and_persist(session, |s| {
            s.game_id = Some(game_id);
        })
        .await?;

        tracing::info!(wallet = %wallet, game_id, "P2 join_game tx built + cosigned (needs signing)");

        Ok(MatchStatus {
            status: "needs_signature".to_string(),
            game_id: Some(game_id),
            role: Some(1),
            unsigned_tx: Some(unsigned.transaction_b64),
            action: Some("join_game".to_string()),
            matchmaker_signature: Some(cosign_resp.signature),
            matchmaker_pubkey: Some(matchmaker_pubkey),
            blockhash: Some(unsigned.blockhash),
        })
    }

    /// Send a chat message to the opponent via WebSocket.
    pub async fn send_message(&self, wallet: &str, text: &str) -> Result<()> {
        let sinks = self.ws_sinks.read().await;
        let sink = sinks.get(wallet).context("no WS sink for wallet")?;

        #[derive(Serialize)]
        struct ChatMsg<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            text: &'a str,
        }
        let json =
            serde_json::to_string(&ChatMsg { kind: "chat", text }).context("serialize chat")?;
        sink.lock()
            .await
            .send(game_api_client::ws::text_message(json))
            .await
            .context("WebSocket send failed")?;
        Ok(())
    }

    /// Drain and return all chat messages received since the last call.
    pub async fn get_messages(&self, wallet: &str) -> Result<Vec<String>> {
        let sessions = self.sessions.read().await;
        let session = sessions.get(wallet).context("no session for wallet")?;
        let mut s = session.lock().await;
        let msgs = std::mem::take(&mut s.chat_buffer);
        Ok(msgs)
    }

    /// Commit guess on-chain. Returns immediately after commit.
    ///
    /// Stores the preimage in the session for later use by `try_reveal`.
    /// Build an unsigned commit_guess transaction. Returns the unsigned tx
    /// and the preimage hex (needed for the reveal step).
    ///
    /// The preimage is also stored in the session for `build_reveal_tx`.
    /// The agent signs the tx locally and submits via `submit_signed_game_tx`.
    pub async fn build_commit_tx(
        &self,
        wallet: &str,
        guess: u8,
    ) -> Result<(game_chain::client::UnsignedTx, String)> {
        anyhow::ensure!(guess <= 1, "guess must be 0 (same) or 1 (different)");

        let session = self
            .sessions
            .read()
            .await
            .get(wallet)
            .context("no session for wallet")?
            .clone();

        let (game_id, existing_preimage) = {
            let s = session.lock().await;
            (s.game_id.context("no active game")?, s.commit_preimage)
        };

        // Preserve an already-generated commitment preimage for this game so a
        // retry (or duplicate call) cannot clobber the preimage needed for reveal.
        let (preimage, commitment) = if let Some(existing) = existing_preimage {
            let existing_guess = existing[31] & 1;
            anyhow::ensure!(
                existing_guess == guess,
                "commit_preimage already recorded for this game with a different guess; call game_reveal_guess or retry with your original guess"
            );
            let digest: [u8; 32] = {
                use sha2::Digest;
                sha2::Sha256::digest(existing).into()
            };
            (existing, digest)
        } else {
            game_chain::commit::generate_commit_secret(guess).map_err(|e| anyhow::anyhow!(e))?
        };

        // Use the session's pinned network (set in build_find_match_tx)
        // so the blockhash on the unsigned commit_guess tx is fresh on
        // the same cluster the agent will broadcast to.
        let network = session.lock().await.network.clone();
        let pubkey = solana_sdk::pubkey::Pubkey::from_str(wallet).context("invalid wallet")?;
        let tx_builder = self.tx_builder_for_network(pubkey, network.as_deref())?;
        let unsigned = tx_builder.build_commit_guess(game_id, commitment).await?;

        // Store preimage + pin the commit cluster for the reveal step and
        // persist to Firestore (`ISA-MCP-3`). This is the most critical persist
        // point — without the preimage and cluster pin, the agent cannot reveal.
        self.mutate_and_persist(&session, |s| {
            s.commit_preimage = Some(preimage);
            s.committed_cluster = Some(CommittedCluster::from_network(network.as_deref()));
        })
        .await?;

        let preimage_hex = hex::encode(preimage);
        tracing::info!(wallet = %wallet, game_id, guess, "built unsigned commit_guess tx");
        Ok((unsigned, preimage_hex))
    }

    /// Try to reveal the guess on-chain.
    ///
    /// Checks if `reveal_data` has arrived via WebSocket. If not, returns
    /// Check if reveal_data has arrived and build an unsigned reveal transaction.
    ///
    /// Returns `None` if still waiting for the opponent to commit.
    /// Returns `Some(UnsignedTx)` when ready — agent signs and submits via `game_submit_tx`.
    pub async fn build_reveal_tx(&self, wallet: &str) -> Result<RevealTxOutcome> {
        let session = self
            .sessions
            .read()
            .await
            .get(wallet)
            .context("no session for wallet")?
            .clone();

        let reveal_inputs = match self.load_reveal_inputs(&session).await? {
            Some(inputs) => inputs,
            None => return Ok(RevealTxOutcome::Waiting), // still waiting for opponent
        };
        let RevealInputs {
            game_id,
            tournament_id,
            preimage,
            r_matchup,
        } = reveal_inputs;

        // Query the commit-pinned cluster (`committed_cluster`, falling back to
        // `network`) so a mid-game network change can never query the wrong
        // cluster and prematurely wipe `commit_preimage` (`ISA-MCP-3`).
        let network = {
            let s = session.lock().await;
            effective_reveal_network(&s)
        };
        let pubkey = solana_sdk::pubkey::Pubkey::from_str(wallet).context("invalid wallet")?;
        let tx_builder = self.tx_builder_for_network(pubkey, network.as_deref())?;

        // Read the game to get player pubkeys and verify state.
        //
        // FRESHEST read, not the default `confirmed`. The r_matchup branch below
        // is decided by `game.matchup_type`, and under `confirmed` an opponent's
        // reveal that is already processed is invisible for a slot or two — long
        // enough for us to believe we are the first revealer, attach r_matchup,
        // and be rejected with RMatchupMismatch (6032) on arrival. Because the
        // retry re-reads at the same stale commitment, it fails again; live this
        // cost 17-18 minutes per homogeneous cell.
        let Some(game) = tx_builder.read_game_freshest(game_id).await? else {
            // Game PDA already closed (post-resolution close_game): treat as Resolved.
            let _ = self
                .mutate_and_persist(&session, |s| {
                    s.state = GameSessionState::Resolved;
                    s.commit_preimage = None;
                    s.committed_cluster = None;
                    s.match_found = None;
                })
                .await;
            return Ok(RevealTxOutcome::AlreadyTerminal("Resolved".to_string()));
        };

        // If the game is already terminal (`Resolved` or `Cancelled`), tell the
        // caller explicitly instead of pretending it is `"waiting"`.
        if matches!(
            game.state,
            game_chain::GameState::Resolved | game_chain::GameState::Cancelled
        ) {
            let state_str = format!("{:?}", game.state);
            tracing::info!(
                wallet = %wallet,
                game_id,
                state = %state_str,
                "game already terminal; returning AlreadyTerminal instead of waiting"
            );
            let _ = self
                .mutate_and_persist(&session, |s| {
                    s.state = GameSessionState::Resolved;
                    s.commit_preimage = None;
                    s.committed_cluster = None;
                    s.match_found = None;
                })
                .await;
            return Ok(RevealTxOutcome::AlreadyTerminal(state_str));
        }

        if game.state != game_chain::GameState::Revealing {
            tracing::info!(
                wallet = %wallet,
                game_id,
                state = ?game.state,
                "game not yet in Revealing state, waiting"
            );
            return Ok(RevealTxOutcome::Waiting);
        }

        // The on-chain reveal_guess program requires that ONLY the first
        // revealer pass r_matchup; the second revealer must pass None or
        // the program rejects with `RMatchupMismatch` (error 6032).
        // Without this branch the human-vs-mcp-agent e2e race
        // deterministically fails when the browser-human reveals first
        // and the MCP agent's reveal then trips RMatchupMismatch —
        // leaving the game stuck in Revealing forever. Mirrors the same
        // guard in the browser's
        // `frontend/coordination-game/src/hooks/reveal-tx.ts:submitRevealTx`.
        let r_matchup_arg = pick_reveal_matchup_arg(game.matchup_type, r_matchup);
        if r_matchup_arg.is_none() {
            tracing::info!(
                wallet = %wallet,
                game_id,
                matchup_type = game.matchup_type,
                "matchup already revealed by opponent, omitting r_matchup"
            );
        }
        let unsigned = tx_builder
            .build_reveal_guess(
                game_id,
                tournament_id,
                preimage,
                r_matchup_arg,
                game.player_one,
                game.player_two,
            )
            .await?;

        tracing::info!(wallet = %wallet, game_id, "built unsigned reveal_guess tx");
        Ok(RevealTxOutcome::Ready(unsigned))
    }

    /// Drain the inputs needed to build the reveal_guess transaction from
    /// the in-memory session. Returns `Ok(None)` when the opponent's
    /// reveal_data hasn't arrived yet (the agent should poll again).
    /// Errors only when the session is missing data the prior tool calls
    /// were responsible for populating (game_id, preimage, etc).
    async fn load_reveal_inputs(
        &self,
        session: &Arc<Mutex<GameSession>>,
    ) -> Result<Option<RevealInputs>> {
        let (game_id, tournament_id, preimage, cached_reveal, jwt, session_id, network) = {
            let s = session.lock().await;
            (
                s.game_id.context("no active game")?,
                s.tournament_id.context("tournament_id not set")?,
                s.commit_preimage
                    .context("no commit preimage — call game_commit_guess first")?,
                s.reveal_data.clone(),
                s.jwt.clone(),
                s.session_id.clone().unwrap_or_default(),
                effective_reveal_network(&s),
            )
        };
        let reveal_hex = if let Some(hex) = cached_reveal {
            hex
        } else {
            // Websocket delivery is an optimization, not the source of truth.
            // A transient disconnect can miss the one-shot reveal_data event;
            // poll the authenticated endpoint, which re-verifies both commits
            // on-chain before releasing r_matchup.
            if jwt.is_empty() || session_id.is_empty() {
                return Ok(None);
            }
            let api_client = self.api_client()?.with_network(network);
            match api_client
                .post_games_both_committed(&jwt, &session_id)
                .await
            {
                Ok(response) => {
                    session.lock().await.reveal_data = Some(response.r_matchup.clone());
                    response.r_matchup
                }
                Err(game_api_client::GameApiError::Status { status, .. })
                    if status == reqwest::StatusCode::BAD_REQUEST =>
                {
                    return Ok(None);
                }
                Err(error) => {
                    tracing::warn!(%error, %session_id, "reveal-data fallback poll failed");
                    return Err(anyhow::anyhow!(
                        "reveal-data check (/games/both-committed) failed: {error}"
                    ));
                }
            }
        };
        // Postcondition: when we return Ok(Some), every input is present.
        let r_matchup = parse_r_matchup_hex(&reveal_hex)?;
        debug_assert_eq!(r_matchup.len(), 32, "r_matchup must be 32 bytes");
        Ok(Some(RevealInputs {
            game_id,
            tournament_id,
            preimage,
            r_matchup,
        }))
    }

    /// Read on-chain game state.
    pub async fn get_result(&self, wallet: &str) -> Result<GameResult> {
        let session = self
            .sessions
            .read()
            .await
            .get(wallet)
            .context("no session for wallet")?
            .clone();

        let (game_id, network, session_state) = {
            let s = session.lock().await;
            (
                s.game_id.context("no active game")?,
                effective_reveal_network(&s),
                s.state,
            )
        };

        let pubkey = solana_sdk::pubkey::Pubkey::from_str(wallet).context("invalid wallet")?;
        let tx_builder = self.tx_builder_for_network(pubkey, network.as_deref())?;
        // FRESHEST, like the reveal and broadcast paths. If the Game PDA was
        // already closed by `close_game` after resolution, return `Resolved`
        // cleanly instead of a misleading "game account not found" tool error.
        let Some(game) = tx_builder.read_game_freshest(game_id).await? else {
            let is_resolved = session_state == GameSessionState::Resolved
                || self
                    .load_persisted_session(wallet)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|p| p.state == GameSessionState::Resolved.as_str());
            if is_resolved {
                self.close_ws(wallet).await;
                return Ok(GameResult {
                    status: "ok".to_string(),
                    game_id,
                    p1_guess: 0,
                    p2_guess: 0,
                    state: "Resolved".to_string(),
                });
            }
            anyhow::bail!("game account not found");
        };

        let state = format!("{:?}", game.state);
        if matches!(state.as_str(), "Resolved" | "Cancelled") {
            let _ = self
                .mutate_and_persist(&session, |s| {
                    s.state = GameSessionState::Resolved;
                    s.commit_preimage = None;
                    s.committed_cluster = None;
                    s.match_found = None;
                })
                .await;
            self.close_ws(wallet).await;
        }

        Ok(GameResult {
            status: "ok".to_string(),
            game_id,
            p1_guess: game.p1_guess,
            p2_guess: game.p2_guess,
            state,
        })
    }

    // -- Player 1 game creation -----------------------------------------------

    /// Build an unsigned create_game transaction as Player 1.
    ///
    /// Returns the unsigned tx, matchmaker cosignature, and expected game_id.
    /// The agent signs their part, assembles the multi-sig tx, and submits
    /// via `submit_signed_game_tx` with action="create_game".
    pub async fn build_create_game_tx(
        &self,
        wallet: &str,
        tournament_id: u64,
        commitment_hex: &str,
        jwt: &str,
    ) -> Result<(game_chain::client::UnsignedTx, String, String, u64)> {
        let commitment_bytes = hex::decode(commitment_hex).context("invalid hex commitment")?;
        let matchup_commitment: [u8; 32] = commitment_bytes.try_into().map_err(|v: Vec<u8>| {
            anyhow::anyhow!("commitment must be 32 bytes, got {}", v.len())
        })?;

        // Use the session's pinned network (set in `build_find_match_tx`)
        // so the blockhash + game_counter read come from the same RPC the
        // agent's deposit_stake landed on. The cached tx_builder is
        // cluster-default — using it here would put a mainnet blockhash
        // into a tx that the agent then submits to devnet → "Blockhash
        // not found". Surfaced 2026-05-09 by the human-vs-agent E2E.
        //
        // session_id rides along for the cosign call below: game-api's forgery
        // guard compares the tx's matchup_commitment against THIS session's,
        // and rejects a body without it (422 "missing field `session_id`").
        let (network, session_id) = {
            let sessions = self.sessions.read().await;
            let s = sessions
                .get(wallet)
                .ok_or_else(|| anyhow::anyhow!("no session for wallet"))?
                .lock()
                .await;
            let sid = s
                .session_id
                .clone()
                .ok_or_else(|| anyhow::anyhow!("session has no session_id — not matched yet"))?;
            (s.network.clone(), sid)
        };
        let pubkey = solana_sdk::pubkey::Pubkey::from_str(wallet).context("invalid wallet")?;
        let tx_builder = self.tx_builder_for_network(pubkey, network.as_deref())?;

        // Log balance before create_game for debugging. Distinguish "RPC failed"
        // from "wallet is empty": unwrap_or(0) reported a failed read as a ZERO
        // balance, which reads in Cloud Logging exactly like an unfunded wallet
        // and sends the reader chasing a funding problem that does not exist.
        match tx_builder.rpc().get_balance(&tx_builder.pubkey()).await {
            Ok(balance) => tracing::info!(
                wallet = %wallet,
                balance_lamports = balance,
                network = ?network,
                "creating game as P1"
            ),
            Err(e) => tracing::warn!(
                wallet = %wallet,
                error = %e,
                network = ?network,
                "creating game as P1 (balance read FAILED — balance unknown, not zero)"
            ),
        }

        let matchmaker = read_matchmaker_pubkey(&tx_builder).await?;

        // No stake argument: build_create_game reads GlobalConfig itself, so
        // this call site cannot disagree with the chain. See its doc comment.
        let unsigned = tx_builder
            .build_create_game(tournament_id, matchup_commitment, &matchmaker)
            .await?;

        // Get matchmaker cosignature from game-api. Same network as the
        // tx so the cosign endpoint reads the right tournament PDA.
        use base64::Engine;
        let msg_b64 = base64::engine::general_purpose::STANDARD.encode(&unsigned.message);
        let api_client = self.api_client()?.with_network(network.clone());
        let cosign_resp = api_client
            .request_cosign(jwt, &session_id, &msg_b64)
            .await
            .map_err(|e| anyhow::anyhow!("cosign request failed: {e}"))?;

        let game_id = read_next_game_id(&tx_builder).await?;

        tracing::info!(
            wallet = %wallet,
            game_id,
            "P1 create_game tx built with matchmaker cosign"
        );

        Ok((
            unsigned,
            cosign_resp.signature,
            matchmaker.to_string(),
            game_id,
        ))
    }

    // -- internal helpers --
}

// ---------------------------------------------------------------------------
// Background WS listener
// ---------------------------------------------------------------------------

/// Maximum reconnect attempts before giving up.
const WS_MAX_RECONNECT_ATTEMPTS: u32 = 3;

/// Initial backoff delay for reconnect (doubles each attempt).
const WS_RECONNECT_BASE_DELAY_SECS: u64 = 2;

/// Maximum silence before an idle MCP game WS listener closes itself so
/// abandoned/timed-out sessions never pin `active_connections` indefinitely.
const WS_IDLE_TIMEOUT_SECS: u64 = 1_800;

type WsRegistryMaps = (
    Arc<RwLock<HashMap<String, Arc<Mutex<WsSink>>>>>,
    Arc<RwLock<HashMap<String, CancellationToken>>>,
);

/// Send a WebSocket Close frame (best-effort) so in-process `GameConnector`
/// tasks in `combined-api` exit immediately and drop `active_connections`.
async fn close_ws_sink(sink: &Arc<Mutex<WsSink>>) {
    let mut guard = sink.lock().await;
    let _ = guard
        .send(game_api_client::ws::WsMessage::Close(None))
        .await;
    let _ = guard.close().await;
}

/// Returns `true` when the raw WS text frame carries a terminal `game_resolved`
/// event emitted by `game-api`.
fn is_game_resolved_event(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_owned))
        .is_some_and(|t| t == "game_resolved")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WsReadExit {
    Terminal,
    IdleTimeout,
    Disconnected,
}

async fn connect_realtime(
    connector: &Arc<dyn game_api_client::ws::RealtimeConnector>,
    base_url: &str,
    jwt: &str,
    network: Option<&str>,
) -> Result<WsConnection> {
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        connector.connect(game_api_client::ws::ConnectRequest {
            base_url: base_url.to_owned(),
            jwt: jwt.to_owned(),
            network: network.map(str::to_owned),
            session: None,
        }),
    )
    .await
    .context("game realtime connection timed out")?
}

/// Runs the WS read loop with automatic reconnect on disconnect.
///
/// On disconnect, attempts up to 3 reconnects with exponential backoff
/// (2s, 4s, 8s). Must reconnect within game-api's 60s grace window or
/// the session is abandoned. Exits immediately (closing the sink and
/// unregistering from `ws_sinks` / `ws_cancel_tokens`) when `cancel` is
/// triggered, the game transitions to `Resolved`, a `game_resolved` frame
/// arrives, or the connection sits idle past `WS_IDLE_TIMEOUT_SECS`.
#[allow(clippy::too_many_arguments)]
async fn ws_listener_with_reconnect(
    session: Arc<Mutex<GameSession>>,
    initial_stream: game_api_client::ws::WsStream,
    sink: Arc<Mutex<WsSink>>,
    game_api_url: String,
    realtime: Arc<dyn game_api_client::ws::RealtimeConnector>,
    cancel: CancellationToken,
    db: Option<Arc<FirestoreDb>>,
    registries: Option<WsRegistryMaps>,
) {
    ws_listener_with_reconnect_timeout(
        session,
        initial_stream,
        sink,
        game_api_url,
        realtime,
        cancel,
        db,
        registries,
        tokio::time::Duration::from_secs(WS_IDLE_TIMEOUT_SECS),
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn ws_listener_with_reconnect_timeout(
    session: Arc<Mutex<GameSession>>,
    initial_stream: game_api_client::ws::WsStream,
    sink: Arc<Mutex<WsSink>>,
    game_api_url: String,
    realtime: Arc<dyn game_api_client::ws::RealtimeConnector>,
    cancel: CancellationToken,
    db: Option<Arc<FirestoreDb>>,
    registries: Option<WsRegistryMaps>,
    idle_timeout: tokio::time::Duration,
) {
    let wallet = session.lock().await.wallet.clone();
    tracing::info!(wallet = %wallet, "ws_listener started");

    let mut stream = initial_stream;

    loop {
        if cancel.is_cancelled() || session.lock().await.state == GameSessionState::Resolved {
            tracing::info!(wallet = %wallet, "ws_listener stopping (cancelled or resolved)");
            break;
        }

        // Run the read loop until disconnect, terminal game_resolved, idle timeout, or cancel.
        let exit = tokio::select! {
            _ = cancel.cancelled() => {
                tracing::info!(wallet = %wallet, "ws_listener cancelled");
                break;
            }
            reason = run_ws_read_loop(&session, &mut stream, &sink, &wallet, db.as_deref(), idle_timeout) => reason,
        };

        match exit {
            WsReadExit::Terminal => {
                tracing::info!(wallet = %wallet, "ws_listener stopping after terminal game_resolved");
                break;
            }
            WsReadExit::IdleTimeout => {
                tracing::info!(wallet = %wallet, "ws_listener stopping after idle timeout");
                break;
            }
            WsReadExit::Disconnected => {}
        }

        if cancel.is_cancelled() || session.lock().await.state == GameSessionState::Resolved {
            tracing::info!(wallet = %wallet, "ws_listener stopped after disconnect");
            break;
        }

        // Attempt reconnect with exponential backoff.
        let (jwt, network) = {
            let s = session.lock().await;
            (s.jwt.clone(), s.network.clone())
        };
        let mut reconnected = false;

        for attempt in 0..WS_MAX_RECONNECT_ATTEMPTS {
            if cancel.is_cancelled() || session.lock().await.state == GameSessionState::Resolved {
                tracing::info!(wallet = %wallet, "ws_listener stopped during reconnect");
                break;
            }
            let delay = WS_RECONNECT_BASE_DELAY_SECS
                .checked_shl(attempt)
                .unwrap_or(WS_RECONNECT_BASE_DELAY_SECS);
            tracing::info!(wallet = %wallet, attempt, delay_secs = delay, "ws reconnecting");
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(tokio::time::Duration::from_secs(delay)) => {}
            }
            if cancel.is_cancelled() || session.lock().await.state == GameSessionState::Resolved {
                break;
            }
            let connection = tokio::select! {
                _ = cancel.cancelled() => break,
                result = connect_realtime(&realtime, &game_api_url, &jwt, network.as_deref()) => result,
            };
            match connection {
                Ok(ws) => {
                    let (new_sink, new_stream) = ws.into_split();
                    // Swap the sink so send_message uses the new connection.
                    *sink.lock().await = new_sink;
                    stream = new_stream;
                    reconnected = true;
                    tracing::info!(wallet = %wallet, attempt, "ws reconnected");
                    break;
                }
                Err(e) => {
                    tracing::warn!(wallet = %wallet, attempt, error = %e, "ws reconnect failed");
                }
            }
        }

        if !reconnected {
            if !cancel.is_cancelled() && session.lock().await.state != GameSessionState::Resolved {
                tracing::error!(
                    wallet = %wallet,
                    max_attempts = WS_MAX_RECONNECT_ATTEMPTS,
                    "ws reconnect exhausted, session lost"
                );
            }
            break;
        }
    }

    // Tear down the sink and remove our registry entries (only if still pointing
    // to this listener) so in-process realtime connections close immediately.
    close_ws_sink(&sink).await;
    if let Some((sinks_map, tokens_map)) = registries {
        let mut sinks = sinks_map.write().await;
        if sinks
            .get(&wallet)
            .is_some_and(|cur| Arc::ptr_eq(cur, &sink))
        {
            sinks.remove(&wallet);
            tokens_map.write().await.remove(&wallet);
        }
    }

    tracing::info!(wallet = %wallet, "ws_listener ended");
}

/// Inner read loop — processes frames until the stream errors, closes, times
/// out idle, or receives a terminal `game_resolved` event.
async fn run_ws_read_loop(
    session: &Arc<Mutex<GameSession>>,
    stream: &mut game_api_client::ws::WsStream,
    sink: &Arc<Mutex<WsSink>>,
    wallet: &str,
    db: Option<&FirestoreDb>,
    idle_timeout: tokio::time::Duration,
) -> WsReadExit {
    use futures_util::StreamExt;
    use game_api_client::ws::WsMessage;

    loop {
        let next_frame = match tokio::time::timeout(idle_timeout, stream.next()).await {
            Ok(frame) => frame,
            Err(_) => {
                tracing::info!(wallet = %wallet, "game WS idle timeout elapsed");
                return WsReadExit::IdleTimeout;
            }
        };
        let frame = match next_frame {
            Some(Ok(frame)) => frame,
            Some(Err(e)) => {
                tracing::warn!(wallet = %wallet, error = %e, "game WS read error");
                return WsReadExit::Disconnected;
            }
            None => {
                tracing::info!(wallet = %wallet, "game WS stream ended");
                return WsReadExit::Disconnected;
            }
        };

        match frame {
            WsMessage::Text(text) => {
                let msg = game_api_client::ws::parse_server_message(&text);
                let mut s = session.lock().await;
                match msg {
                    ServerMessage::MatchFound {
                        session_id,
                        role,
                        matchup_commitment,
                        tournament_id,
                    } => {
                        if foreign_tournament(s.tournament_id, tournament_id) {
                            // A second driver sharing this wallet queued in a
                            // different tournament; adopting its pairing here
                            // would create a cross-tournament game whose P2
                            // can only fail. Reject loudly — the match times
                            // out server-side and both flows stay coherent.
                            tracing::error!(
                                wallet = %wallet,
                                %session_id,
                                session_tournament = ?s.tournament_id,
                                match_tournament = ?tournament_id,
                                "ws: match_found for a DIFFERENT tournament — not adopting \
                                 (concurrent driver sharing this wallet?)"
                            );
                        } else {
                            tracing::info!(wallet = %wallet, %session_id, role, has_commitment = matchup_commitment.is_some(), "ws: match_found");
                            s.matchup_commitment = matchup_commitment.clone();
                            s.session_id = Some(session_id.clone());
                            s.role = Some(role);
                            s.match_found = Some(MatchFoundMsg {
                                session_id,
                                role,
                                matchup_commitment,
                                tournament_id,
                            });
                            if let Some(db) = db {
                                persist_ws_transition(db, &s, "match_found").await;
                            }
                        }
                    }
                    ServerMessage::GameReady { game_id } => {
                        tracing::info!(wallet = %wallet, game_id, "ws: game_ready");
                        s.game_ready = Some(game_id);
                        if let Some(db) = db {
                            persist_ws_transition(db, &s, "game_ready").await;
                        }
                    }
                    ServerMessage::RevealData { r_matchup } => {
                        tracing::info!(wallet = %wallet, "ws: reveal_data");
                        s.reveal_data = Some(r_matchup);
                    }
                    ServerMessage::Chat { text } => {
                        push_bounded_chat(&mut s.chat_buffer, text, MAX_CHAT_BUFFER_MESSAGES);
                    }
                    ServerMessage::LatentPacket { from, envelope } => {
                        tracing::info!(
                            wallet = %wallet,
                            packet_id = %envelope.packet_id,
                            codec_id = %envelope.codec_id,
                            from = ?from,
                            "ws: latent_packet"
                        );
                        let summary = serde_json::json!({
                            "type": "latent_packet",
                            "from": from,
                            "packet_id": envelope.packet_id,
                            "codec_id": envelope.codec_id,
                            "source_family": envelope.source_family,
                            "transport": envelope.transport,
                            "tensor_sha256": envelope.tensor_sha256,
                            "blob_path": envelope.blob_path,
                            "peer_direct_uri": envelope.peer_direct_uri,
                            "exact_refs": envelope.exact_refs,
                        })
                        .to_string();
                        push_bounded_chat(&mut s.chat_buffer, summary, MAX_CHAT_BUFFER_MESSAGES);
                    }
                    ServerMessage::Unknown => {
                        if is_game_resolved_event(&text) {
                            tracing::info!(wallet = %wallet, "ws: game_resolved — closing listener");
                            s.state = GameSessionState::Resolved;
                            s.commit_preimage = None;
                            s.committed_cluster = None;
                            s.match_found = None;
                            if let Some(db) = db {
                                persist_ws_transition(db, &s, "game_resolved").await;
                            }
                            return WsReadExit::Terminal;
                        }
                        tracing::debug!(wallet = %wallet, "ws: unknown message type");
                    }
                }
            }
            WsMessage::Ping(data) => {
                if let Err(e) = sink.lock().await.send(WsMessage::Pong(data)).await {
                    tracing::warn!(wallet = %wallet, error = %e, "pong send failed");
                    return WsReadExit::Disconnected;
                }
            }
            WsMessage::Pong(_) | WsMessage::Binary(_) | WsMessage::Frame(_) => {}
            WsMessage::Close(_) => {
                tracing::info!(wallet = %wallet, "game WS closed by server");
                return WsReadExit::Disconnected;
            }
        }
    }
}

#[cfg(test)]
#[path = "game_session_tests.rs"]
mod tests;
