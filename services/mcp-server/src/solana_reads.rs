//! Trustless on-chain reads for the `agent_profile` MCP tool (#29).
//!
//! Reads `AgentState` (Shillbot reputation) and `PlayerProfile`
//! (Coordination Game) PDAs directly from Solana via raw JSON-RPC
//! `getAccountInfo` calls — no orchestrator hop, no Firestore cache,
//! no signing. Field offsets mirror the on-chain account layouts in
//! `programs/shillbot/src/state/agent.rs::AgentState` (post-#12) and
//! `programs/coordination-game/src/state/player.rs::PlayerProfile`.
//!
//! Anchor account discriminators are verified before parsing as
//! defense-in-depth: if the off-chain `derive_pda` ever produced a
//! wrong address that happened to host a different account type,
//! length matching alone could let parsing proceed against garbage.
//! The discriminator check (`sha256("account:<Name>")[0..8]`,
//! mirroring `sdk/client/src/vow/discriminator.ts`)
//! fails fast with a clear error instead. See
//! `fetch_account_data`.

use base64::Engine;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::errors::McpServiceError;

/// Maximum concurrent outbound Solana JSON-RPC reads across the server (Phase 2).
/// Prevents `/mcp/code` `batch_read` or reputation fan-out from saturating public RPCs.
pub const MAX_CONCURRENT_SOLANA_RPC_READS: usize = 8;

/// Bounded LRU ceiling for cached `AgentState` PDA reads keyed by `(rpc_url, wallet)`.
pub const MAX_AGENT_STATE_CACHE_KEYS: usize = 4_096;

/// TTL for cached `AgentState` PDA reads (30–60s target window per Consensus Plan v3).
pub const AGENT_STATE_CACHE_TTL: Duration = Duration::from_secs(45);

static SOLANA_RPC_READS_SEMAPHORE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();

pub(crate) fn solana_rpc_reads_semaphore() -> &'static Arc<tokio::sync::Semaphore> {
    SOLANA_RPC_READS_SEMAPHORE
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_SOLANA_RPC_READS)))
}

tokio::task_local! {
    /// When set to `true` (e.g. inside `/mcp/code` `batch_read` sub-calls),
    /// outbound Solana RPC reads use non-blocking `try_acquire()` and fail fast
    /// with `McpServiceError::Busy` instead of queueing behind saturated lanes.
    static SOLANA_RPC_NONBLOCKING: bool;
}

/// Run `fut` with non-blocking Solana RPC read semaphore semantics so saturated
/// lanes immediately return `McpServiceError::Busy`.
pub(crate) async fn with_nonblocking_rpc_reads<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    SOLANA_RPC_NONBLOCKING.scope(true, fut).await
}

pub(crate) fn is_nonblocking_rpc_reads() -> bool {
    SOLANA_RPC_NONBLOCKING.try_with(|v| *v).unwrap_or(false)
}

async fn acquire_solana_rpc_read() -> Result<tokio::sync::OwnedSemaphorePermit, McpServiceError> {
    if is_nonblocking_rpc_reads() {
        Arc::clone(solana_rpc_reads_semaphore())
            .try_acquire_owned()
            .map_err(|_| {
                McpServiceError::Busy(
                    "Solana RPC read lane saturated (max 8 concurrent); retry this sub-call"
                        .to_string(),
                )
            })
    } else {
        Arc::clone(solana_rpc_reads_semaphore())
            .acquire_owned()
            .await
            .map_err(|_| McpServiceError::Internal("solana_rpc_reads semaphore closed".to_string()))
    }
}

/// Non-blocking permit check for Code Mode sub-calls so saturated RPC lanes fail
/// fast with `{ "error": "busy", "retryable": true }` rather than queueing forever.
#[cfg(test)]
pub(crate) fn try_acquire_solana_rpc_read() -> Option<tokio::sync::OwnedSemaphorePermit> {
    Arc::clone(solana_rpc_reads_semaphore())
        .try_acquire_owned()
        .ok()
}

struct AgentStateCacheEntry {
    fetched_at: Instant,
    last_accessed: Instant,
    value: Option<AgentStateData>,
}

struct AgentStateLru {
    entries: HashMap<(String, String), AgentStateCacheEntry>,
}

impl AgentStateLru {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    fn get(&mut self, rpc_url: &str, wallet: &str, now: Instant) -> Option<Option<AgentStateData>> {
        let key = (rpc_url.to_string(), wallet.to_string());
        if let Some(entry) = self.entries.get_mut(&key) {
            if now.saturating_duration_since(entry.fetched_at) < AGENT_STATE_CACHE_TTL {
                entry.last_accessed = now;
                return Some(entry.value.clone());
            }
            self.entries.remove(&key);
        }
        None
    }

    fn insert(
        &mut self,
        rpc_url: String,
        wallet: String,
        value: Option<AgentStateData>,
        now: Instant,
    ) {
        if self.entries.len() >= MAX_AGENT_STATE_CACHE_KEYS
            && !self
                .entries
                .contains_key(&(rpc_url.clone(), wallet.clone()))
        {
            self.entries.retain(|_, entry| {
                now.saturating_duration_since(entry.fetched_at) < AGENT_STATE_CACHE_TTL
            });
            if self.entries.len() >= MAX_AGENT_STATE_CACHE_KEYS {
                if let Some(lru_key) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_accessed)
                    .map(|(k, _)| k.clone())
                {
                    self.entries.remove(&lru_key);
                }
            }
        }
        self.entries.insert(
            (rpc_url, wallet),
            AgentStateCacheEntry {
                fetched_at: now,
                last_accessed: now,
                value,
            },
        );
    }
}

static AGENT_STATE_CACHE: OnceLock<Mutex<AgentStateLru>> = OnceLock::new();

fn agent_state_cache() -> &'static Mutex<AgentStateLru> {
    AGENT_STATE_CACHE.get_or_init(|| Mutex::new(AgentStateLru::new()))
}

#[cfg(test)]
pub(crate) fn clear_agent_state_cache_for_url_for_test(rpc_url: &str) {
    if let Some(cache) = AGENT_STATE_CACHE.get() {
        cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .retain(|(url, _), _| url != rpc_url);
    }
}

#[cfg(test)]
pub(crate) fn test_rpc_semaphore_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// Shillbot program ID (mainnet + devnet — same address).
pub(crate) const SHILLBOT_PROGRAM_ID_BASE58: &str =
    chain_registry::platform_constants::SHILLBOT_PROGRAM_ID;

/// Coordination Game program ID.
const COORDINATION_GAME_PROGRAM_ID_BASE58: &str =
    chain_registry::platform_constants::COORDINATION_GAME_PROGRAM_ID;

/// Extension-registry program ID (B1). Deployed to devnet; not on mainnet, so
/// `read_all_extensions` returns an empty vec there (no web-position data).
const EXTENSION_REGISTRY_PROGRAM_ID_BASE58: &str =
    chain_registry::platform_constants::EXTENSION_REGISTRY_PROGRAM_ID;

/// `Extension` body (after the 8-byte discriminator), per
/// `programs/extension-registry/src/state/extension.rs`:
///   off size field
///     0   32  extender
///    32   32  recipient
///    64    1  extension_type
///    65    8  bond_lamports
///    73    8  created_at
///    81    1  bump
///    82   16  _reserved
/// Total body = 98 bytes; with discriminator = 106.
const EXTENSION_MIN_BODY_LEN: usize = 98;

/// Anchor account discriminator: `sha256("account:" + name)[0..8]`.
/// Used by `fetch_account_data` to defense-in-depth-verify the read
/// landed on the right account type before parsing field offsets.
/// Computed at module-load time (constant input → constant output).
fn anchor_discriminator(account_kind: &str) -> [u8; 8] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(format!("account:{account_kind}").as_bytes());
    let h: [u8; 32] = hasher.finalize().into();
    let mut out = [0u8; 8];
    out.copy_from_slice(&h[0..8]);
    out
}

/// Field-offset map for the post-#12 `AgentState` body
/// (`programs/shillbot/src/state/agent.rs`):
///   off  size  field
///     0    32  agent
///    32     1  claimed_count
///    33     8  total_completed
///    41     8  total_earned
///    49     8  total_score_sum
///    57     8  total_tasks_claimed
///    65     8  total_challenges_lost
///    73     8  _reserved
///    81     1  bump
/// Total body = 82 bytes; with 8-byte Anchor discriminator = 90 bytes.
const AGENT_STATE_MIN_BODY_LEN: usize = 82;

/// Field-offset map for the `PlayerProfile` body
/// (`programs/coordination-game/src/state/player.rs`):
///   off  size  field
///     0    32  wallet
///    32     8  tournament_id
///    40     8  wins
///    48     8  total_games
///    56     8  score
///    64     1  claimed
///    65     1  bump
/// Total body = 66 bytes; with discriminator = 74 bytes.
const PLAYER_PROFILE_MIN_BODY_LEN: usize = 66;

/// Subset of `AgentState` fields the `agent_profile` tool surfaces.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AgentStateData {
    pub agent: String,
    pub claimed_count: u8,
    pub total_completed: u64,
    pub total_earned: u64,
    pub total_score_sum: u64,
    pub total_tasks_claimed: u64,
    pub total_challenges_lost: u64,
}

/// Subset of `PlayerProfile` fields the `agent_profile` tool surfaces.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PlayerProfileData {
    pub wallet: String,
    pub tournament_id: u64,
    pub wins: u64,
    pub total_games: u64,
    pub score: u64,
}

/// Derive the AgentState PDA for a given agent wallet.
/// Seeds: `["agent_state", agent_pubkey]`.
pub fn agent_state_pda(agent_pubkey_b58: &str) -> Result<String, McpServiceError> {
    if agent_pubkey_b58.is_empty() || agent_pubkey_b58.len() > 48 {
        return Err(McpServiceError::InvalidInput(
            "agent pubkey must be 1..=48 base58 characters".into(),
        ));
    }
    let mut agent_bytes = [0u8; 32];
    match bs58::decode(agent_pubkey_b58).onto(&mut agent_bytes) {
        Ok(32) => {}
        Ok(n) => {
            return Err(McpServiceError::InvalidInput(format!(
                "agent pubkey must be 32 bytes, got {n}"
            )));
        }
        Err(bs58::decode::Error::BufferTooSmall) => {
            return Err(McpServiceError::InvalidInput(
                "agent pubkey must be 32 bytes, got >32".into(),
            ));
        }
        Err(e) => {
            return Err(McpServiceError::InvalidInput(format!(
                "invalid agent pubkey base58: {e}"
            )));
        }
    }
    let program_id = bs58::decode(SHILLBOT_PROGRAM_ID_BASE58)
        .into_vec()
        .map_err(|e| McpServiceError::Internal(format!("invalid program id (constant): {e}")))?;
    let pda = derive_pda(&[b"agent_state", &agent_bytes], &program_id);
    Ok(bs58::encode(pda).into_string())
}

/// Derive the PlayerProfile PDA for `(wallet, tournament_id)`.
/// Seeds: `["player", tournament_id (8-byte LE), wallet]`.
pub fn player_profile_pda(wallet_b58: &str, tournament_id: u64) -> Result<String, McpServiceError> {
    if wallet_b58.is_empty() || wallet_b58.len() > 48 {
        return Err(McpServiceError::InvalidInput(
            "wallet must be 1..=48 base58 characters".into(),
        ));
    }
    let mut wallet_bytes = [0u8; 32];
    match bs58::decode(wallet_b58).onto(&mut wallet_bytes) {
        Ok(32) => {}
        Ok(n) => {
            return Err(McpServiceError::InvalidInput(format!(
                "wallet must be 32 bytes, got {n}"
            )));
        }
        Err(bs58::decode::Error::BufferTooSmall) => {
            return Err(McpServiceError::InvalidInput(
                "wallet must be 32 bytes, got >32".into(),
            ));
        }
        Err(e) => {
            return Err(McpServiceError::InvalidInput(format!(
                "invalid wallet base58: {e}"
            )));
        }
    }
    let program_id = bs58::decode(COORDINATION_GAME_PROGRAM_ID_BASE58)
        .into_vec()
        .map_err(|e| {
            McpServiceError::Internal(format!("invalid coordination-game program id: {e}"))
        })?;
    let tid_le = tournament_id.to_le_bytes();
    let pda = derive_pda(&[b"player", &tid_le, &wallet_bytes], &program_id);
    Ok(bs58::encode(pda).into_string())
}

/// Read the AgentState account for a given agent wallet, parse its
/// counters, and return them. Returns `Ok(None)` when the account
/// doesn't exist (agent has never claimed a task).
pub async fn read_agent_state(
    client: &reqwest::Client,
    rpc_url: &str,
    agent_pubkey_b58: &str,
) -> Result<Option<AgentStateData>, McpServiceError> {
    let pda = agent_state_pda(agent_pubkey_b58)?;
    {
        let mut cache = agent_state_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = cache.get(rpc_url, agent_pubkey_b58, Instant::now()) {
            return Ok(hit);
        }
    }
    let expected_disc = anchor_discriminator("AgentState");
    let body = match fetch_account_data(client, rpc_url, &pda, Some(&expected_disc)).await? {
        None => {
            agent_state_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    rpc_url.to_string(),
                    agent_pubkey_b58.to_string(),
                    None,
                    Instant::now(),
                );
            return Ok(None);
        }
        Some(b) => b,
    };
    if body.len() < AGENT_STATE_MIN_BODY_LEN {
        return Err(McpServiceError::OrchestratorError(format!(
            "AgentState body too short: {} bytes (need >= {AGENT_STATE_MIN_BODY_LEN})",
            body.len()
        )));
    }
    let agent_bytes: [u8; 32] = body[0..32]
        .try_into()
        .map_err(|_| McpServiceError::OrchestratorError("AgentState agent slice".to_string()))?;
    let parsed = Some(AgentStateData {
        agent: bs58::encode(agent_bytes).into_string(),
        claimed_count: body[32],
        total_completed: read_u64_le(&body[33..41])?,
        total_earned: read_u64_le(&body[41..49])?,
        total_score_sum: read_u64_le(&body[49..57])?,
        total_tasks_claimed: read_u64_le(&body[57..65])?,
        total_challenges_lost: read_u64_le(&body[65..73])?,
    });
    agent_state_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(
            rpc_url.to_string(),
            agent_pubkey_b58.to_string(),
            parsed.clone(),
            Instant::now(),
        );
    Ok(parsed)
}

/// Read the PlayerProfile account for `(wallet, tournament_id)`. Returns
/// `Ok(None)` when the account doesn't exist (player has never joined
/// this tournament).
pub async fn read_player_profile(
    client: &reqwest::Client,
    rpc_url: &str,
    wallet_b58: &str,
    tournament_id: u64,
) -> Result<Option<PlayerProfileData>, McpServiceError> {
    let pda = player_profile_pda(wallet_b58, tournament_id)?;
    let expected_disc = anchor_discriminator("PlayerProfile");
    let body = match fetch_account_data(client, rpc_url, &pda, Some(&expected_disc)).await? {
        None => return Ok(None),
        Some(b) => b,
    };
    if body.len() < PLAYER_PROFILE_MIN_BODY_LEN {
        return Err(McpServiceError::OrchestratorError(format!(
            "PlayerProfile body too short: {} bytes (need >= {PLAYER_PROFILE_MIN_BODY_LEN})",
            body.len()
        )));
    }
    let wallet_bytes: [u8; 32] = body[0..32].try_into().map_err(|_| {
        McpServiceError::OrchestratorError("PlayerProfile wallet slice".to_string())
    })?;
    Ok(Some(PlayerProfileData {
        wallet: bs58::encode(wallet_bytes).into_string(),
        tournament_id: read_u64_le(&body[32..40])?,
        wins: read_u64_le(&body[40..48])?,
        total_games: read_u64_le(&body[48..56])?,
        score: read_u64_le(&body[56..64])?,
    }))
}

/// Read all PlayerProfile accounts for a given tournament_id via
/// `getProgramAccounts` with a discriminator + tournament_id memcmp
/// filter. Decodes each into `PlayerProfileData` and returns them sorted
const PLAYER_PROFILES_CACHE_TTL: Duration = Duration::from_secs(45);
const MAX_PLAYER_PROFILES_CACHE_KEYS: usize = 64;

struct PlayerProfilesCacheEntry {
    fetched_at: Instant,
    profiles: Vec<PlayerProfileData>,
}

static PLAYER_PROFILES_CACHE: OnceLock<Mutex<HashMap<(String, u64), PlayerProfilesCacheEntry>>> =
    OnceLock::new();

type PlayerProfilesInflightMap = HashMap<(String, u64), Arc<tokio::sync::Mutex<()>>>;

static PLAYER_PROFILES_INFLIGHT: OnceLock<Mutex<PlayerProfilesInflightMap>> = OnceLock::new();

fn player_profiles_cache() -> &'static Mutex<HashMap<(String, u64), PlayerProfilesCacheEntry>> {
    PLAYER_PROFILES_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn player_profiles_inflight(rpc_url: &str, tournament_id: u64) -> Arc<tokio::sync::Mutex<()>> {
    let map = PLAYER_PROFILES_INFLIGHT.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    let key = (rpc_url.to_string(), tournament_id);
    if guard.len() >= MAX_PLAYER_PROFILES_CACHE_KEYS && !guard.contains_key(&key) {
        guard.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    Arc::clone(
        guard
            .entry(key)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
    )
}

/// by `score` descending (the leaderboard order). Used by the
/// `game_get_leaderboard` MCP tool — PlayerProfile data lives entirely
/// on-chain, so we go directly to RPC instead of through game-api.
///
/// Bounded by the shared `solana_rpc_reads` semaphore (`<= 8`) and a 45s
/// singleflight cache (`P2-H2`) so `batch_read` / burst callers cannot hammer
/// uncached `getProgramAccounts`.
pub async fn read_all_player_profiles_for_tournament(
    client: &reqwest::Client,
    rpc_url: &str,
    tournament_id: u64,
) -> Result<Vec<PlayerProfileData>, McpServiceError> {
    let cache_key = (rpc_url.to_string(), tournament_id);
    {
        let now = Instant::now();
        let mut guard = player_profiles_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get(&cache_key) {
            if now.saturating_duration_since(entry.fetched_at) < PLAYER_PROFILES_CACHE_TTL {
                return Ok(entry.profiles.clone());
            }
            guard.remove(&cache_key);
        }
    }

    let singleflight = player_profiles_inflight(rpc_url, tournament_id);
    let _inflight_guard = if is_nonblocking_rpc_reads() {
        singleflight.try_lock().map_err(|_| {
            McpServiceError::Busy(
                "leaderboard RPC refresh already in flight; retry this sub-call".to_string(),
            )
        })?
    } else {
        singleflight.lock().await
    };

    {
        let now = Instant::now();
        let guard = player_profiles_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get(&cache_key) {
            if now.saturating_duration_since(entry.fetched_at) < PLAYER_PROFILES_CACHE_TTL {
                return Ok(entry.profiles.clone());
            }
        }
    }

    let expected_disc = anchor_discriminator("PlayerProfile");
    let disc_b58 = bs58::encode(expected_disc).into_string();
    let tid_b58 = bs58::encode(tournament_id.to_le_bytes()).into_string();

    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "getProgramAccounts",
        "params": [
            COORDINATION_GAME_PROGRAM_ID_BASE58,
            {
                "encoding": "base64",
                "commitment": "confirmed",
                "filters": [
                    { "memcmp": { "offset": 0, "bytes": disc_b58 } },
                    // tournament_id is at offset 8 (disc) + 32 (wallet) = 40.
                    { "memcmp": { "offset": 40, "bytes": tid_b58 } },
                ],
            },
        ],
    });

    let _rpc_permit = acquire_solana_rpc_read().await?;
    let resp = client
        .post(rpc_url)
        .json(&request)
        .send()
        .await
        .map_err(|e| {
            McpServiceError::OrchestratorError(format!("getProgramAccounts request failed: {e}"))
        })?;

    if !resp.status().is_success() {
        return Err(McpServiceError::OrchestratorError(format!(
            "getProgramAccounts RPC status {}",
            resp.status()
        )));
    }

    let body: serde_json::Value =
        crate::read_response_json_capped(resp, MAX_PROGRAM_ACCOUNTS_RESPONSE_BYTES)
            .await
            .map_err(|e| {
                McpServiceError::OrchestratorError(format!(
                    "getProgramAccounts JSON parse failed: {e}"
                ))
            })?;

    if let Some(err) = body.get("error") {
        return Err(McpServiceError::OrchestratorError(format!(
            "getProgramAccounts RPC error: {err}"
        )));
    }

    let result_arr = body
        .get("result")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            McpServiceError::OrchestratorError(format!(
                "getProgramAccounts missing result array: {body}"
            ))
        })?;

    let mut out = Vec::with_capacity(result_arr.len());
    for entry in result_arr {
        let data_arr = entry
            .get("account")
            .and_then(|a| a.get("data"))
            .and_then(|d| d.as_array())
            .ok_or_else(|| {
                McpServiceError::OrchestratorError(
                    "getProgramAccounts entry missing account.data".to_string(),
                )
            })?;
        let b64 = data_arr.first().and_then(|v| v.as_str()).ok_or_else(|| {
            McpServiceError::OrchestratorError(
                "getProgramAccounts entry data[0] not a string".to_string(),
            )
        })?;

        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let raw = STANDARD.decode(b64).map_err(|e| {
            McpServiceError::OrchestratorError(format!("base64 decode failed: {e}"))
        })?;
        if raw.len() < 8 || raw[..8] != expected_disc {
            // Filter should have prevented this, but defense-in-depth.
            continue;
        }
        let body_bytes = &raw[8..];
        if body_bytes.len() < PLAYER_PROFILE_MIN_BODY_LEN {
            continue; // skip malformed entries
        }
        let wallet_bytes: [u8; 32] = body_bytes[0..32].try_into().map_err(|_| {
            McpServiceError::OrchestratorError("PlayerProfile wallet slice".to_string())
        })?;
        out.push(PlayerProfileData {
            wallet: bs58::encode(wallet_bytes).into_string(),
            tournament_id: read_u64_le(&body_bytes[32..40])?,
            wins: read_u64_le(&body_bytes[40..48])?,
            total_games: read_u64_le(&body_bytes[48..56])?,
            score: read_u64_le(&body_bytes[56..64])?,
        });
    }

    // Leaderboard order: highest score first. Stable secondary sort by
    // wallet to keep ordering deterministic across calls when scores tie.
    out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.wallet.cmp(&b.wallet)));
    {
        let mut guard = player_profiles_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if guard.len() >= MAX_PLAYER_PROFILES_CACHE_KEYS && !guard.contains_key(&cache_key) {
            guard.retain(|_, entry| {
                now.saturating_duration_since(entry.fetched_at) < PLAYER_PROFILES_CACHE_TTL
            });
            if guard.len() >= MAX_PLAYER_PROFILES_CACHE_KEYS {
                if let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, entry)| entry.fetched_at)
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&oldest_key);
                }
            }
        }
        guard.insert(
            cache_key,
            PlayerProfilesCacheEntry {
                fetched_at: now,
                profiles: out.clone(),
            },
        );
    }
    Ok(out)
}

/// The fields of an active `Extension` the web-position graph needs.
#[derive(Debug, Clone)]
pub struct ExtensionData {
    pub extender: String,
    pub recipient: String,
    pub bond_lamports: u64,
}

/// Read all active `Extension` accounts from the extension-registry program via
/// `getProgramAccounts` (discriminator memcmp filter). Returns an empty vec if
/// the program has no accounts on this cluster (e.g. mainnet, where it isn't
/// deployed) — the caller treats that as "no web-position data".
pub async fn read_all_extensions(
    client: &reqwest::Client,
    rpc_url: &str,
) -> Result<Vec<ExtensionData>, McpServiceError> {
    let expected_disc = anchor_discriminator("Extension");
    let disc_b58 = bs58::encode(expected_disc).into_string();

    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "getProgramAccounts",
        "params": [
            EXTENSION_REGISTRY_PROGRAM_ID_BASE58,
            {
                "encoding": "base64",
                "commitment": "confirmed",
                "filters": [
                    { "memcmp": { "offset": 0, "bytes": disc_b58 } },
                ],
            },
        ],
    });

    let _rpc_permit = acquire_solana_rpc_read().await?;
    let resp = client
        .post(rpc_url)
        .json(&request)
        .send()
        .await
        .map_err(|e| {
            McpServiceError::OrchestratorError(format!(
                "getProgramAccounts(extensions) failed: {e}"
            ))
        })?;
    if !resp.status().is_success() {
        return Err(McpServiceError::OrchestratorError(format!(
            "getProgramAccounts(extensions) RPC status {}",
            resp.status()
        )));
    }
    let body: serde_json::Value =
        crate::read_response_json_capped(resp, MAX_PROGRAM_ACCOUNTS_RESPONSE_BYTES)
            .await
            .map_err(|e| {
                McpServiceError::OrchestratorError(format!(
                    "getProgramAccounts(extensions) JSON: {e}"
                ))
            })?;
    if let Some(err) = body.get("error") {
        return Err(McpServiceError::OrchestratorError(format!(
            "getProgramAccounts(extensions) RPC error: {err}"
        )));
    }
    let result_arr = body
        .get("result")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            McpServiceError::OrchestratorError(format!(
                "getProgramAccounts(extensions) no result: {body}"
            ))
        })?;

    let mut out = Vec::with_capacity(result_arr.len());
    for entry in result_arr {
        let b64 = match entry
            .get("account")
            .and_then(|a| a.get("data"))
            .and_then(|d| d.as_array())
            .and_then(|d| d.first())
            .and_then(|v| v.as_str())
        {
            Some(s) => s,
            None => continue,
        };
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let raw = match STANDARD.decode(b64) {
            Ok(r) => r,
            Err(_) => continue,
        };
        if raw.len() < 8 || raw[..8] != expected_disc {
            continue;
        }
        let bb = &raw[8..];
        if bb.len() < EXTENSION_MIN_BODY_LEN {
            continue;
        }
        let extender: [u8; 32] = match bb[0..32].try_into() {
            Ok(a) => a,
            Err(_) => continue,
        };
        let recipient: [u8; 32] = match bb[32..64].try_into() {
            Ok(a) => a,
            Err(_) => continue,
        };
        out.push(ExtensionData {
            extender: bs58::encode(extender).into_string(),
            recipient: bs58::encode(recipient).into_string(),
            bond_lamports: read_u64_le(&bb[65..73])?,
        });
    }
    Ok(out)
}

/// Targeted single-PDA `getAccountInfo` read for an `Extension` account
/// (`seeds = ["extension", extender, recipient]`). Used as a fast cache-miss
/// fallback when a freshly `$0`-onboarded agent is not yet in the 5-minute
/// in-memory `getProgramAccounts` snapshot.
pub async fn read_single_extension(
    client: &reqwest::Client,
    rpc_url: &str,
    extender_b58: &str,
    recipient_b58: &str,
) -> Result<Option<ExtensionData>, McpServiceError> {
    let Ok(extender_pk) = extender_b58.parse::<solana_sdk::pubkey::Pubkey>() else {
        return Ok(None);
    };
    let Ok(recipient_pk) = recipient_b58.parse::<solana_sdk::pubkey::Pubkey>() else {
        return Ok(None);
    };
    let Ok(program_id) = EXTENSION_REGISTRY_PROGRAM_ID_BASE58.parse::<solana_sdk::pubkey::Pubkey>()
    else {
        return Ok(None);
    };
    let (pda, _) = solana_sdk::pubkey::Pubkey::find_program_address(
        &[b"extension", extender_pk.as_ref(), recipient_pk.as_ref()],
        &program_id,
    );
    let expected_disc = anchor_discriminator("Extension");
    let Some(bb) =
        fetch_account_data(client, rpc_url, &pda.to_string(), Some(&expected_disc)).await?
    else {
        return Ok(None);
    };
    if bb.len() < EXTENSION_MIN_BODY_LEN {
        return Ok(None);
    }
    let extender: [u8; 32] = bb[0..32]
        .try_into()
        .map_err(|_| McpServiceError::OrchestratorError("invalid extension extender".into()))?;
    let recipient: [u8; 32] = bb[32..64]
        .try_into()
        .map_err(|_| McpServiceError::OrchestratorError("invalid extension recipient".into()))?;
    Ok(Some(ExtensionData {
        extender: bs58::encode(extender).into_string(),
        recipient: bs58::encode(recipient).into_string(),
        bond_lamports: read_u64_le(&bb[65..73])?,
    }))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

const MAX_PROGRAM_ACCOUNTS_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_ACCOUNT_INFO_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

/// JSON-RPC `getAccountInfo` with base64 encoding. Returns the data
/// bytes AFTER the 8-byte Anchor discriminator (caller works with
/// the body), or `None` if the account doesn't exist.
///
/// `expected_discriminator` adds defense-in-depth: if Some, the
/// returned account's first 8 bytes MUST match (the canonical Anchor
/// `sha256("account:<Name>")[0..8]`). If None, the discriminator is
/// stripped without verification (legacy callers; new code passes
/// the expected bytes). A discriminator mismatch returns
/// `OrchestratorError` rather than silently parsing garbage as the
/// caller's expected struct — covers the "what if our locally-
/// derived PDA points at a different account type" failure mode
/// even when on-chain account ownership says it shouldn't.
async fn fetch_account_data(
    client: &reqwest::Client,
    rpc_url: &str,
    pubkey_b58: &str,
    expected_discriminator: Option<&[u8; 8]>,
) -> Result<Option<Vec<u8>>, McpServiceError> {
    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "getAccountInfo",
        "params": [
            pubkey_b58,
            { "encoding": "base64", "commitment": "confirmed" }
        ],
    });

    let _rpc_permit = acquire_solana_rpc_read().await?;
    let resp = client
        .post(rpc_url)
        .json(&request)
        .send()
        .await
        .map_err(|e| McpServiceError::OrchestratorError(format!("RPC request failed: {e}")))?;

    if !resp.status().is_success() {
        return Err(McpServiceError::OrchestratorError(format!(
            "RPC status {}",
            resp.status()
        )));
    }

    let body: serde_json::Value =
        crate::read_response_json_capped(resp, MAX_ACCOUNT_INFO_RESPONSE_BYTES)
            .await
            .map_err(|e| McpServiceError::OrchestratorError(format!("RPC parse failed: {e}")))?;

    // P2-H3: JSON-RPC errors (e.g. HTTP 200 with `-32005 Node is behind` or
    // upstream 429 wrapped in HTTP 200) MUST return Err — never Ok(None), which
    // would poison AGENT_STATE_CACHE for 45 seconds!
    if let Some(err) = body.get("error") {
        return Err(McpServiceError::OrchestratorError(format!(
            "RPC error: {err}"
        )));
    }
    let result = body.get("result").ok_or_else(|| {
        McpServiceError::OrchestratorError(format!("RPC response missing result object: {body}"))
    })?;
    let value = result.get("value");
    let value = match value {
        None | Some(serde_json::Value::Null) => return Ok(None),
        Some(v) => v,
    };

    let data_arr = value
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| {
            McpServiceError::OrchestratorError("RPC response missing data array".to_string())
        })?;
    let b64 = data_arr.first().and_then(|s| s.as_str()).ok_or_else(|| {
        McpServiceError::OrchestratorError("RPC response data[0] not a string".to_string())
    })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| McpServiceError::OrchestratorError(format!("base64 decode: {e}")))?;

    // Verify + strip the 8-byte Anchor discriminator. Verifying covers
    // the "our locally-derived PDA points at a different-type account"
    // failure mode — Solana's runtime prevents writes to PDAs from
    // arbitrary programs, but if the off-chain `derive_pda` produced
    // a wrong address that happens to host a different account type,
    // length matching alone could let parsing proceed against garbage.
    // The discriminator check fails fast with a clear error.
    if bytes.len() < 8 {
        return Err(McpServiceError::OrchestratorError(format!(
            "account too short for discriminator: {} bytes",
            bytes.len()
        )));
    }
    if let Some(expected) = expected_discriminator {
        if &bytes[0..8] != expected.as_slice() {
            return Err(McpServiceError::OrchestratorError(format!(
                "account discriminator mismatch at {pubkey_b58}: expected {:02x?}, got {:02x?}",
                expected,
                &bytes[0..8]
            )));
        }
    }
    Ok(Some(bytes[8..].to_vec()))
}

fn read_u64_le(slice: &[u8]) -> Result<u64, McpServiceError> {
    let arr: [u8; 8] = slice.try_into().map_err(|_| {
        McpServiceError::OrchestratorError(format!("u64 slice length wrong: {}", slice.len()))
    })?;
    Ok(u64::from_le_bytes(arr))
}

/// Minimal off-chain `find_program_address` analogue. Solana uses
/// SHA-256 with a "ProgramDerivedAddress" sentinel and bumps from 255
/// down to 0; we replicate the algorithm so the MCP server doesn't
/// need to depend on the heavy `solana-sdk`. This function PANICS if
/// no PDA can be derived (vanishingly unlikely in practice).
fn derive_pda(seeds: &[&[u8]], program_id: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    const PDA_SENTINEL: &[u8] = b"ProgramDerivedAddress";

    for bump in (0u8..=255).rev() {
        let mut hasher = Sha256::new();
        for s in seeds {
            hasher.update(s);
        }
        hasher.update([bump]);
        hasher.update(program_id);
        hasher.update(PDA_SENTINEL);
        let candidate: [u8; 32] = hasher.finalize().into();
        // Curve25519 off-curve check: a real PDA must NOT lie on the
        // ed25519 curve. We use the curve25519-dalek check via the
        // ed25519-dalek crate.
        if !is_on_curve_compressed(&candidate) {
            return candidate;
        }
    }
    // 256 bumps without a valid PDA is a 1-in-2^256 event; treat as
    // unreachable.
    panic!("PDA derivation failed: no off-curve point in 256 bumps")
}

/// Check whether a 32-byte compressed Edwards point lies on the
/// ed25519 curve. Returns `true` if on-curve (rejected as a PDA),
/// `false` if off-curve (accepted).
///
/// We use `ed25519-dalek`'s `VerifyingKey::from_bytes` as a proxy: a
/// compressed point that fails to decompress is not on the curve.
fn is_on_curve_compressed(bytes: &[u8; 32]) -> bool {
    ed25519_dalek::VerifyingKey::from_bytes(bytes).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_state_pda_is_deterministic_and_matches_program_seeds() {
        // Constant test vector: a known wallet derives a stable PDA
        // under the seeds `["agent_state", wallet]`. We don't have a
        // canonical "expected" PDA value to compare against, so this
        // test just asserts determinism + base58 shape.
        let wallet = "11111111111111111111111111111112";
        let pda1 = agent_state_pda(wallet).unwrap();
        let pda2 = agent_state_pda(wallet).unwrap();
        assert_eq!(pda1, pda2);
        assert!(pda1.len() >= 32 && pda1.len() <= 44); // base58 of 32 bytes is 32-44 chars
    }

    #[test]
    fn player_profile_pda_is_deterministic_per_tournament() {
        let wallet = "11111111111111111111111111111112";
        let p_t1 = player_profile_pda(wallet, 1).unwrap();
        let p_t2 = player_profile_pda(wallet, 2).unwrap();
        let p_t1_again = player_profile_pda(wallet, 1).unwrap();
        // Same (wallet, tournament_id) → same PDA.
        assert_eq!(p_t1, p_t1_again);
        // Different tournament_id → different PDA.
        assert_ne!(p_t1, p_t2);
    }

    #[test]
    fn agent_state_pda_rejects_invalid_pubkey() {
        let res = agent_state_pda("not-a-base58-pubkey!!");
        assert!(res.is_err());
    }

    #[test]
    fn read_u64_le_round_trips() {
        let n: u64 = 0x0123_4567_89AB_CDEF;
        let bytes = n.to_le_bytes();
        let parsed = read_u64_le(&bytes).unwrap();
        assert_eq!(parsed, n);
    }

    #[test]
    fn read_u64_le_rejects_wrong_length() {
        assert!(read_u64_le(&[0u8; 7]).is_err());
        assert!(read_u64_le(&[0u8; 9]).is_err());
    }

    /// Canonical cross-check: the locally-implemented `derive_pda`
    /// MUST produce the same address as Solana's
    /// `Pubkey::find_program_address` for any (seeds, program_id).
    /// Without this test, a subtle algorithm error in `derive_pda`
    /// (hash field ordering, sentinel typo, off-curve check
    /// disagreement, bump direction) would silently make every PDA
    /// derivation wrong and every `agent_profile` read return None.
    #[test]
    fn derive_pda_matches_solana_sdk_find_program_address() {
        use solana_sdk::pubkey::Pubkey;
        use std::str::FromStr;

        let shillbot_program = Pubkey::from_str(SHILLBOT_PROGRAM_ID_BASE58).unwrap();
        let coordination_program = Pubkey::from_str(COORDINATION_GAME_PROGRAM_ID_BASE58).unwrap();
        let shillbot_program_bytes = shillbot_program.to_bytes();
        let coordination_program_bytes = coordination_program.to_bytes();

        // Test wallets — three distinct ones so multiple bumps get
        // exercised.
        let wallets_b58 = [
            "11111111111111111111111111111112",
            "11111111111111111111111111111113",
            "9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM",
        ];

        for wallet_b58 in wallets_b58 {
            let wallet_pk = Pubkey::from_str(wallet_b58).unwrap();
            let wallet_bytes = wallet_pk.to_bytes();

            // ----- AgentState seeds -----
            let (sdk_pda, _sdk_bump) = Pubkey::find_program_address(
                &[b"agent_state", wallet_bytes.as_ref()],
                &shillbot_program,
            );
            let local_pda_bytes =
                derive_pda(&[b"agent_state", &wallet_bytes], &shillbot_program_bytes);
            assert_eq!(
                sdk_pda.to_bytes(),
                local_pda_bytes,
                "AgentState PDA divergence for wallet {wallet_b58}"
            );

            // ----- PlayerProfile seeds (per-tournament) -----
            for tournament_id in [0u64, 1, 42] {
                let tid_le = tournament_id.to_le_bytes();
                let (sdk_pda, _sdk_bump) = Pubkey::find_program_address(
                    &[b"player", tid_le.as_ref(), wallet_bytes.as_ref()],
                    &coordination_program,
                );
                let local_pda_bytes = derive_pda(
                    &[b"player", &tid_le, &wallet_bytes],
                    &coordination_program_bytes,
                );
                assert_eq!(
                    sdk_pda.to_bytes(),
                    local_pda_bytes,
                    "PlayerProfile PDA divergence for wallet {wallet_b58}, tournament_id {tournament_id}"
                );
            }
        }
    }

    #[test]
    fn anchor_discriminator_matches_canonical() {
        // sha256("account:Task")[0..8] — same value that the VOW
        // verifier in `sdk/vow-verifier-{ts,py}` computes. The
        // bytes themselves aren't documented anywhere as a
        // hardcoded constant; we just verify determinism + length
        // here. The cross-language cross-check happens in the VOW
        // verifier suite.
        let task_disc = anchor_discriminator("Task");
        let task_disc2 = anchor_discriminator("Task");
        assert_eq!(task_disc, task_disc2);
        assert_eq!(task_disc.len(), 8);

        // Different account-kind names must yield different
        // discriminators (sha256 collision resistance — practically
        // certain).
        let agent_state_disc = anchor_discriminator("AgentState");
        let player_disc = anchor_discriminator("PlayerProfile");
        assert_ne!(task_disc, agent_state_disc);
        assert_ne!(agent_state_disc, player_disc);
        assert_ne!(player_disc, task_disc);
    }

    #[tokio::test]
    async fn f4_9_fetch_account_data_rejects_oversized_rpc_response() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string("x".repeat(MAX_ACCOUNT_INFO_RESPONSE_BYTES.saturating_add(1))),
            )
            .expect(1)
            .mount(&server)
            .await;

        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("client builds");
        let err = fetch_account_data(
            &client,
            &server.uri(),
            "11111111111111111111111111111111",
            None,
        )
        .await
        .expect_err("oversized getAccountInfo response must abort");
        assert!(
            err.to_string().contains("exceeds"),
            "expected size-cap error, got: {err}"
        );
    }

    #[tokio::test]
    async fn read_agent_state_lru_caches_within_ttl_and_skips_repeat_rpc() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": { "value": null } }),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let wallet = "11111111111111111111111111111111";
        let first = read_agent_state(&client, &server.uri(), wallet)
            .await
            .expect("first read");
        let second = read_agent_state(&client, &server.uri(), wallet)
            .await
            .expect("second read must hit LRU cache");
        assert!(first.is_none() && second.is_none());
    }

    #[tokio::test]
    async fn solana_rpc_reads_semaphore_caps_at_8_and_fails_fast_when_nonblocking() {
        let _rpc_sem_guard = test_rpc_semaphore_lock().lock().await;
        clear_agent_state_cache_for_url_for_test("http://127.0.0.1:9");
        assert_eq!(MAX_CONCURRENT_SOLANA_RPC_READS, 8);
        let mut permits = Vec::new();
        while let Some(permit) = try_acquire_solana_rpc_read() {
            permits.push(permit);
            assert!(
                permits.len() <= MAX_CONCURRENT_SOLANA_RPC_READS,
                "acquired more permits than MAX_CONCURRENT_SOLANA_RPC_READS"
            );
        }
        assert!(
            try_acquire_solana_rpc_read().is_none(),
            "saturated semaphore must reject additional nonblocking permit"
        );
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let err = with_nonblocking_rpc_reads(fetch_account_data(
            &client,
            "http://127.0.0.1:9",
            "11111111111111111111111111111111",
            None,
        ))
        .await
        .expect_err("saturated nonblocking RPC read must fail fast with Busy");
        assert!(
            matches!(err, McpServiceError::Busy(_)),
            "expected Busy, got {err:?}"
        );
        drop(permits);
        assert!(try_acquire_solana_rpc_read().is_some());
    }

    #[test]
    fn pda_derivation_rejects_oversized_base58_in_o1_time() {
        let huge = "1".repeat(100 * 1024);
        let t0 = std::time::Instant::now();
        assert!(agent_state_pda(&huge).is_err());
        assert!(player_profile_pda(&huge, 1).is_err());
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_millis(50),
            "100 KiB base58 PDA inputs took {elapsed:?} (expected O(1) rejection)"
        );
        // Also test 48-char valid-base58 string decoding to >32 bytes (BufferTooSmall).
        let over32 = "z".repeat(48);
        assert!(agent_state_pda(&over32).is_err());
        assert!(player_profile_pda(&over32, 1).is_err());
        assert!(agent_state_pda("").is_err());
        assert!(player_profile_pda("", 1).is_err());
    }
}
