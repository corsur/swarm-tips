//! Web-position scoring (B2) — the extension-credit reputation graph.
//!
//! Turns the active extension edges (extender → recipient vouches) into
//! per-agent web-position scores via the EigenTrust crate, anchored to the
//! single trusted root (the deploy/treasury wallet). Scores are normalized to
//! 0..1 for use as the `credit_web` signal in `composite_trust`.
//!
//! On-demand by design for the MVP: the dogfood graph is tiny, so the MCP
//! server computes positions synchronously when asked (like its other on-chain
//! reads — no background loop, no persistent state, KEDA-safe). A
//! Firestore-cached, Workflow-recomputed indexer is the scale-time evolution
//! (deferred, mirroring EigenTrust task #35 for the output-reputation graph).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use eigentrust::{compute_eigentrust, EigenTrustConfig, TrustEdge};

/// One active extension: `extender` vouches for `recipient`. The bond is the
/// edge-weight signal (a larger bond is a stronger vouch); a 1.0 floor keeps
/// every active extension contributing regardless of bond size.
#[derive(Debug, Clone)]
pub struct ExtensionEdge {
    pub extender: String,
    pub recipient: String,
    pub bond_lamports: u64,
}

/// Default root-vouched organization sponsor wallets that distribute extensions
/// on behalf of `WEB_POSITION_ROOT` (overridable via `EXTENSION_WEB_DELEGATES`).
/// A wallet listed here is ONLY activated as a delegate if there is a verified
/// live on-chain extension `root -> delegate` in the current graph.
pub const DEFAULT_WEB_POSITION_DELEGATES: &[&str] =
    chain_registry::platform_constants::WEB_POSITION_DELEGATES_SOL;

/// Maximum hop distance from `root` (or verified non-onboarding delegates)
/// eligible to hold full anchored credit-web standing (`P1-09`).
pub const MAX_WEB_POSITION_HOPS: usize = 4;

/// Minimum normalized `web_position` floor required before lifting `BH-04b`'s
/// `0.20` unanchored settlement-only trust cap (`P1-09`).
pub const MIN_ANCHORED_WEB_POSITION_FLOOR: f64 = 0.50;

/// Cap applied to edges reachable ONLY via onboarding sponsors so gasless
/// onboarding sponsorship stays strictly separated from full delegate root trust
/// (strictly below `MIN_ANCHORED_WEB_POSITION_FLOOR = 0.50`).
pub const ONBOARDING_SPONSOR_POSITION_CAP: f64 = 0.25;

/// Default onboarding-sponsor wallets strictly excluded from full delegate root
/// trust even if present in `EXTENSION_WEB_DELEGATES` (`P1-09`).
pub const DEFAULT_ONBOARDING_SPONSOR_WALLETS: &[&str] = &[
    chain_registry::platform_constants::WORKER_FUNDER_WALLET_SOL,
    chain_registry::platform_constants::SHILLBOT_ORACLE_PUBKEY,
];

/// Resolve onboarding sponsor wallets (`EXTENSION_WEB_ONBOARDING_SPONSORS`
/// merged with `DEFAULT_ONBOARDING_SPONSOR_WALLETS`).
pub fn resolve_onboarding_sponsor_wallets() -> HashSet<String> {
    let mut set: HashSet<String> = DEFAULT_ONBOARDING_SPONSOR_WALLETS
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    if let Ok(raw) = std::env::var("EXTENSION_WEB_ONBOARDING_SPONSORS") {
        for s in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            set.insert(s.to_string());
        }
    }
    set
}

/// Resolve configured delegate sponsor wallets from `EXTENSION_WEB_DELEGATES`
/// (comma-separated base58 wallets), defaulting to `DEFAULT_WEB_POSITION_DELEGATES`
/// when the env var is unset, and ALWAYS excluding onboarding sponsor wallets
/// (`P1-09`).
pub fn resolve_web_position_delegates() -> HashSet<String> {
    let onboarding = resolve_onboarding_sponsor_wallets();
    let base: HashSet<String> = match std::env::var("EXTENSION_WEB_DELEGATES") {
        Ok(raw) => raw
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
        Err(_) => DEFAULT_WEB_POSITION_DELEGATES
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
    };
    base.into_iter()
        .filter(|w| !onboarding.contains(w))
        .collect()
}

/// Compute per-agent web-position scores (0..1) from the active extension
/// edges, anchored to `root`, with no org delegates. The root itself is
/// excluded from the result.
#[cfg(test)]
pub fn compute_web_positions(extensions: &[ExtensionEdge], root: &str) -> HashMap<String, f64> {
    compute_web_positions_with_delegates(extensions, root, &HashSet::new())
}

/// Compute per-agent web-position scores (0..1) from the active extension
/// edges, anchored to `root`, with delegate-aware normalization for verified
/// direct root-vouched org delegates (`root -> d` for `d ∈ delegates`).
///
/// Raw EigenTrust scores sum to 1.0 across all peers, so any single agent's
/// raw score is small; we rescale by `direct_root_max` — the maximum direct
/// single-hop inflow from `root` or any verified active delegate to any agent
/// outside `{root} ∪ active_delegates` — and clamp to `[0.0, 1.0]`.
///
/// Why delegate-aware: on Solana mainnet, the treasury root vouches for the
/// org sponsor wallet (`root -> org_sponsor -> N agents`). Without excluding
/// the verified org delegate from the denominator, `direct_root_max` equals
/// `root -> org_sponsor` while every vouched agent receives `(1 - α) / N` of
/// that inflow (~`1.4%` at `N = 63`). Delegate-aware normalization maps direct
/// delegate-vouched agents to `1.0` while preserving exact `(1 - α)` per-hop
/// decay, SCC Sybil-ring caps, and zero-trust rejection of any unvouched wallet
/// listed in `delegates`.
pub fn compute_web_positions_with_delegates(
    extensions: &[ExtensionEdge],
    root: &str,
    delegates: &HashSet<String>,
) -> HashMap<String, f64> {
    let onboarding = resolve_onboarding_sponsor_wallets();
    compute_web_positions_with_policy(extensions, root, delegates, &onboarding)
}

/// Compute per-agent web-position scores enforcing:
/// 1. Strict separation of `onboarding_sponsors` from `active_delegates` (`P1-09`):
///    onboarding sponsors never receive delegate root normalization, and nodes
///    reachable ONLY through onboarding sponsors are capped at
///    `ONBOARDING_SPONSOR_POSITION_CAP` (`0.25 < 0.50`).
/// 2. Strict `MAX_WEB_POSITION_HOPS = 4` decay barrier (`P1-09`): any node whose
///    shortest non-onboarding path from `{root} ∪ active_delegates` exceeds 4 hops
///    is exponentially discounted (`* 0.5^(hops - 4)`) strictly below
///    `MIN_ANCHORED_WEB_POSITION_FLOOR` (`0.50`) so distant Sybil chains cannot
///    lift `BH-04b`'s unanchored trust cap.
pub fn compute_web_positions_with_policy(
    extensions: &[ExtensionEdge],
    root: &str,
    delegates: &HashSet<String>,
    onboarding_sponsors: &HashSet<String>,
) -> HashMap<String, f64> {
    if extensions.is_empty() {
        return HashMap::new();
    }

    // Only activate delegates that have a real, live on-chain edge `root -> d`
    // AND are NOT onboarding sponsor wallets (`P1-09`).
    let active_delegates: HashSet<String> = extensions
        .iter()
        .filter(|e| {
            e.extender == root
                && e.recipient != root
                && delegates.contains(&e.recipient)
                && !onboarding_sponsors.contains(&e.recipient)
        })
        .map(|e| e.recipient.clone())
        .collect();

    // Drop self-edges, return edges into `root`, and non-root return edges into
    // verified `active_delegates` so attackers cannot pump a delegate's score
    // or form a mutual-vouch SCC with an org sponsor wallet.
    let edges: Vec<TrustEdge> = extensions
        .iter()
        .filter(|e| {
            e.extender != e.recipient
                && e.recipient != root
                && (e.extender == root || !active_delegates.contains(&e.recipient))
        })
        .map(|e| TrustEdge {
            from: e.extender.clone(),
            to: e.recipient.clone(),
            weight: 1.0 + (e.bond_lamports as f64) / 1_000_000_000.0,
        })
        .collect();
    if edges.is_empty() {
        return HashMap::new();
    }

    let mut pre_trusted: HashSet<String> = HashSet::new();
    pre_trusted.insert(root.to_string());

    // Use 1e-12 L1 tolerance (converges in <=270 iterations at alpha=0.1, well
    // within max_iterations=500) so direct-root scores match `direct_root_max`
    // to <1e-10 rather than drifting by ~1e-6 power-iteration residual.
    let config = EigenTrustConfig {
        tolerance: chain_registry::platform_constants::EIGENTRUST_SCORE_FLOOR,
        ..EigenTrustConfig::default()
    };
    let result = match compute_eigentrust(&edges, &pre_trusted, &config) {
        Ok(r) => r,
        Err(e) => {
            // An empty map is also the legitimate "no edges" answer, so a
            // silent return here made a computation failure indistinguishable
            // from a genuinely empty credit web.
            tracing::warn!(root = %root, error = ?e, "EigenTrust computation failed — returning empty web positions");
            return HashMap::new();
        }
    };

    // Keep `root` and verified delegates present during SCC condensation
    // capping and denominator computation so inflow is computed with exact
    // `(1 - alpha)` row-normalized decay, preventing root-vouched `A <-> Sybil`
    // rings from inflating (P2-28) and preventing non-root attackers from
    // raising the normalization denominator to slash honest rivals.
    let mut scores: HashMap<String, f64> = result.scores;
    reputation_indexer::cap_at_entry_points(&mut scores, &edges, &pre_trusted, config.alpha);
    let direct_root_max = reputation_indexer::direct_delegate_aware_max_inflow(
        &scores,
        &edges,
        &pre_trusted,
        &active_delegates,
        config.alpha,
    );
    scores.remove(root);
    for d in &active_delegates {
        scores.remove(d.as_str());
    }

    if !direct_root_max.is_finite() || direct_root_max <= 0.0 {
        return HashMap::new();
    }

    // Compute shortest-path hop distance from `{root} ∪ active_delegates`
    // EXCLUDING edges originating from `onboarding_sponsors` (`P1-09`).
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in &edges {
        if onboarding_sponsors.contains(edge.from.as_str()) {
            continue;
        }
        adj.entry(edge.from.as_str())
            .or_default()
            .push(edge.to.as_str());
    }
    let mut hop_dist: HashMap<&str, usize> = HashMap::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    hop_dist.insert(root, 0);
    queue.push_back(root);
    for d in &active_delegates {
        hop_dist.insert(d.as_str(), 0);
        queue.push_back(d.as_str());
    }
    while let Some(node) = queue.pop_front() {
        let next_hop = hop_dist.get(node).copied().unwrap_or(0).saturating_add(1);
        if let Some(neighbors) = adj.get(node) {
            for &nbr in neighbors {
                if !hop_dist.contains_key(nbr) {
                    hop_dist.insert(nbr, next_hop);
                    queue.push_back(nbr);
                }
            }
        }
    }

    scores
        .into_iter()
        .map(|(id, s)| {
            let mut norm = if s.is_finite() && s > 0.0 {
                (s / direct_root_max).clamp(0.0, 1.0)
            } else {
                0.0
            };
            match hop_dist.get(id.as_str()).copied() {
                Some(hops) if hops <= MAX_WEB_POSITION_HOPS => {}
                Some(hops) => {
                    let excess = i32::try_from(hops.saturating_sub(MAX_WEB_POSITION_HOPS))
                        .unwrap_or(30)
                        .min(30);
                    let damped = norm * 0.5_f64.powi(excess);
                    norm = damped.min(MIN_ANCHORED_WEB_POSITION_FLOOR - 0.01);
                }
                None => {
                    // Reachable ONLY via onboarding-sponsored edges (or unanchored):
                    // strictly capped below MIN_ANCHORED_WEB_POSITION_FLOOR (`0.50`).
                    norm = norm.min(ONBOARDING_SPONSOR_POSITION_CAP);
                }
            }
            (id, norm)
        })
        .collect()
}

/// Root of trust for web-position (B6 — the deploy / treasury wallet). All
/// positions are computed relative to it.
pub const WEB_POSITION_ROOT: &str = chain_registry::platform_constants::TREASURY_WALLET_SOL;

/// Fresh TTL for the in-memory extension graph cache (5 minutes).
const EXTENSION_CACHE_TTL: Duration = Duration::from_secs(300);
/// Stale-while-revalidate window (30 minutes): callers receive stale cached
/// positions immediately while a single background task refreshes Solana RPC.
const EXTENSION_CACHE_STALE_TTL: Duration = Duration::from_secs(1_800);
/// Negative-miss cache TTL for single-PDA miss fallback lookups (`#86-H1`).
const EXTENSION_MISS_NEG_TTL: Duration = Duration::from_secs(30);
/// Hard cap on negative-miss cache entries (`#86-H1` OOM guard).
const MAX_MISS_NEG_ENTRIES: usize = 4_096;
/// Hard cap on per-`(rpc_url, agent)` miss singleflight locks (`#86-H1` OOM guard).
const MAX_MISS_INFLIGHT: usize = 1_024;
/// Dedicated concurrency ceiling for unauthenticated miss-fallback PDA probes so random-pubkey
/// floods can never starve all 8 global `SOLANA_RPC_READS_SEMAPHORE` permits (`#86-H1`).
const EXTENSION_MISS_FALLBACK_MAX_CONCURRENT: usize = 2;

struct ExtensionCacheEntry {
    fetched_at: Instant,
    extensions: Arc<Vec<crate::solana_reads::ExtensionData>>,
    delegates_snapshot: HashSet<String>,
    positions: Arc<HashMap<String, f64>>,
}

type MissInflightMap = std::sync::Mutex<HashMap<(String, String), Arc<tokio::sync::Mutex<()>>>>;

static EXTENSION_CACHE: OnceLock<RwLock<HashMap<String, ExtensionCacheEntry>>> = OnceLock::new();
static EXTENSION_INFLIGHT: OnceLock<
    std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
> = OnceLock::new();
static EXTENSION_MISS_NEG_CACHE: OnceLock<RwLock<HashMap<(String, String), Instant>>> =
    OnceLock::new();
static EXTENSION_MISS_INFLIGHT: OnceLock<MissInflightMap> = OnceLock::new();
static EXTENSION_MISS_FALLBACK_SEMAPHORE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();

fn miss_fallback_semaphore() -> &'static Arc<tokio::sync::Semaphore> {
    EXTENSION_MISS_FALLBACK_SEMAPHORE.get_or_init(|| {
        Arc::new(tokio::sync::Semaphore::new(
            EXTENSION_MISS_FALLBACK_MAX_CONCURRENT,
        ))
    })
}

fn inflight_lock_for(rpc_url: &str) -> Arc<tokio::sync::Mutex<()>> {
    let locks = EXTENSION_INFLIGHT.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let mut guard = locks.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        guard
            .entry(rpc_url.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
    )
}

fn miss_neg_cache() -> &'static RwLock<HashMap<(String, String), Instant>> {
    EXTENSION_MISS_NEG_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn is_miss_neg_cached(rpc_url: &str, agent: &str, now: Instant) -> bool {
    let guard = miss_neg_cache().read().unwrap_or_else(|e| e.into_inner());
    guard
        .get(&(rpc_url.to_string(), agent.to_string()))
        .is_some_and(|&ts| now.saturating_duration_since(ts) < EXTENSION_MISS_NEG_TTL)
}

fn record_miss_neg(rpc_url: &str, agent: &str, now: Instant) {
    let key = (rpc_url.to_string(), agent.to_string());
    let mut guard = miss_neg_cache().write().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= MAX_MISS_NEG_ENTRIES && !guard.contains_key(&key) {
        guard.retain(|_, &mut ts| now.saturating_duration_since(ts) < EXTENSION_MISS_NEG_TTL);
        if guard.len() >= MAX_MISS_NEG_ENTRIES {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, &ts)| ts)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
        }
    }
    guard.insert(key, now);
}

fn clear_miss_neg(rpc_url: &str, agent: &str) {
    miss_neg_cache()
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&(rpc_url.to_string(), agent.to_string()));
}

fn miss_inflight_lock_for(rpc_url: &str, agent: &str) -> Arc<tokio::sync::Mutex<()>> {
    let locks = EXTENSION_MISS_INFLIGHT.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let key = (rpc_url.to_string(), agent.to_string());
    let mut guard = locks.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.get(&key) {
        return Arc::clone(existing);
    }
    if guard.len() >= MAX_MISS_INFLIGHT {
        guard.retain(|_, lock| Arc::strong_count(lock) > 1 || lock.try_lock().is_err());
        if guard.len() >= MAX_MISS_INFLIGHT {
            if let Some(evict_key) = guard.keys().next().cloned() {
                guard.remove(&evict_key);
            }
        }
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    guard.insert(key, Arc::clone(&lock));
    lock
}

fn compute_positions_for_extensions(
    extensions: &[crate::solana_reads::ExtensionData],
    delegates: &HashSet<String>,
) -> Arc<HashMap<String, f64>> {
    if extensions.is_empty() {
        return Arc::new(HashMap::new());
    }
    let edges: Vec<ExtensionEdge> = extensions
        .iter()
        .map(|e| ExtensionEdge {
            extender: e.extender.clone(),
            recipient: e.recipient.clone(),
            bond_lamports: e.bond_lamports,
        })
        .collect();
    Arc::new(compute_web_positions_with_delegates(
        &edges,
        WEB_POSITION_ROOT,
        delegates,
    ))
}

const EXTENSION_ERROR_COOLDOWN: Duration = Duration::from_secs(3);

static EXTENSION_LAST_ERRORS: OnceLock<RwLock<HashMap<String, (Instant, String)>>> =
    OnceLock::new();

fn extension_last_errors() -> &'static RwLock<HashMap<String, (Instant, String)>> {
    EXTENSION_LAST_ERRORS.get_or_init(|| RwLock::new(HashMap::new()))
}

#[cfg(test)]
pub(crate) fn clear_extension_cache_for_url_for_test(rpc_url: &str) {
    if let Some(cache) = EXTENSION_CACHE.get() {
        cache
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(rpc_url);
    }
    if let Some(errs) = EXTENSION_LAST_ERRORS.get() {
        errs.write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(rpc_url);
    }
    if let Some(neg) = EXTENSION_MISS_NEG_CACHE.get() {
        neg.write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(url, _), _| url != rpc_url);
    }
    if let Some(inflight) = EXTENSION_MISS_INFLIGHT.get() {
        inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(url, _), _| url != rpc_url);
    }
}

fn positions_for_entry(
    entry: &ExtensionCacheEntry,
    delegates: &HashSet<String>,
) -> Arc<HashMap<String, f64>> {
    if entry.delegates_snapshot == *delegates {
        Arc::clone(&entry.positions)
    } else {
        compute_positions_for_extensions(&entry.extensions, delegates)
    }
}

async fn fetch_and_store_extensions(
    client: &reqwest::Client,
    rpc_url: &str,
    delegates: HashSet<String>,
) -> Result<
    (
        Arc<Vec<crate::solana_reads::ExtensionData>>,
        Arc<HashMap<String, f64>>,
    ),
    crate::errors::McpServiceError,
> {
    let cache = EXTENSION_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    let fresh = match crate::solana_reads::read_all_extensions(client, rpc_url).await {
        Ok(list) => {
            extension_last_errors()
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .remove(rpc_url);
            Arc::new(list)
        }
        Err(err) => {
            if !matches!(err, crate::errors::McpServiceError::Busy(_)) {
                let mut errs = extension_last_errors()
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                if errs.len() >= 32 && !errs.contains_key(rpc_url) {
                    errs.clear();
                }
                errs.insert(rpc_url.to_string(), (Instant::now(), err.to_string()));
            }
            return Err(err);
        }
    };
    let positions = compute_positions_for_extensions(&fresh, &delegates);
    {
        let mut guard = cache.write().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            rpc_url.to_string(),
            ExtensionCacheEntry {
                fetched_at: Instant::now(),
                extensions: Arc::clone(&fresh),
                delegates_snapshot: delegates,
                positions: Arc::clone(&positions),
            },
        );
    }
    Ok((fresh, positions))
}

fn spawn_background_extension_refresh(
    client: reqwest::Client,
    rpc_url: String,
    delegates: HashSet<String>,
) {
    let singleflight = inflight_lock_for(&rpc_url);
    let Ok(permit) = singleflight.try_lock_owned() else {
        return;
    };
    tokio::spawn(async move {
        let _permit = permit;
        let cache = EXTENSION_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
        let still_stale = {
            let guard = cache.read().unwrap_or_else(|e| e.into_inner());
            guard
                .get(&rpc_url)
                .is_none_or(|e| Instant::now().duration_since(e.fetched_at) >= EXTENSION_CACHE_TTL)
        };
        if !still_stale {
            return;
        }
        if let Err(err) = fetch_and_store_extensions(&client, &rpc_url, delegates).await {
            tracing::warn!(%err, "background extension graph SWR refresh failed");
        }
    });
}

async fn read_cached_extensions_and_positions(
    client: &reqwest::Client,
    rpc_url: &str,
) -> Result<
    (
        Arc<Vec<crate::solana_reads::ExtensionData>>,
        Arc<HashMap<String, f64>>,
        Duration,
    ),
    crate::errors::McpServiceError,
> {
    let cache = EXTENSION_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    let delegates = resolve_web_position_delegates();
    let now = Instant::now();
    {
        let guard = cache.read().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get(rpc_url) {
            let age = now.saturating_duration_since(entry.fetched_at);
            if age < EXTENSION_CACHE_TTL {
                return Ok((
                    Arc::clone(&entry.extensions),
                    positions_for_entry(entry, &delegates),
                    age,
                ));
            }
            if age < EXTENSION_CACHE_STALE_TTL {
                let stale = (
                    Arc::clone(&entry.extensions),
                    positions_for_entry(entry, &delegates),
                    age,
                );
                drop(guard);
                spawn_background_extension_refresh(client.clone(), rpc_url.to_string(), delegates);
                return Ok(stale);
            }
        }
    }

    // Singleflight coalescing per `rpc_url` so concurrent cold-cache callers
    // share one `getProgramAccounts` RPC call and one EigenTrust solve.
    // Under Code Mode non-blocking RPC reads (`P2-M3`), never block waiting on
    // another caller's cold RPC fetch — fail fast with `Busy` instead.
    let singleflight = inflight_lock_for(rpc_url);
    let _inflight_guard = if crate::solana_reads::is_nonblocking_rpc_reads() {
        singleflight.try_lock().map_err(|_| {
            crate::errors::McpServiceError::Busy(
                "extension graph refresh already in flight; retry this sub-call".to_string(),
            )
        })?
    } else {
        singleflight.lock().await
    };

    let now = Instant::now();
    {
        let guard = cache.read().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get(rpc_url) {
            let age = now.saturating_duration_since(entry.fetched_at);
            if age < EXTENSION_CACHE_TTL {
                return Ok((
                    Arc::clone(&entry.extensions),
                    positions_for_entry(entry, &delegates),
                    age,
                ));
            }
        }
    }
    // P2-M3: Short failure cooldown prevents N serialized waiters from firing
    // N consecutive 30s RPC timeouts back-to-back during an upstream outage.
    {
        let errs = extension_last_errors()
            .read()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((failed_at, msg)) = errs.get(rpc_url) {
            if now.saturating_duration_since(*failed_at) < EXTENSION_ERROR_COOLDOWN {
                return Err(crate::errors::McpServiceError::Busy(format!(
                    "extension RPC recently failed; backoff active: {msg}"
                )));
            }
        }
    }

    let (fresh, positions) = fetch_and_store_extensions(client, rpc_url, delegates).await?;
    Ok((fresh, positions, Duration::ZERO))
}

/// Read all active extensions for `rpc_url`, caching successful RPC responses
/// in-memory for 5 minutes fresh + 30 minutes stale-while-revalidate per
/// `rpc_url` with singleflight coalescing so repeated reputation &
/// `list_extensions` lookups never block on Solana RPC `getProgramAccounts`.
/// Errors are never cached.
pub async fn read_cached_extensions(
    client: &reqwest::Client,
    rpc_url: &str,
) -> Result<Arc<Vec<crate::solana_reads::ExtensionData>>, crate::errors::McpServiceError> {
    let (extensions, _, _) = read_cached_extensions_and_positions(client, rpc_url).await?;
    Ok(extensions)
}

/// Read the live extension graph from `rpc_url` and return
/// `(web_position, received_extension_count)` for `agent`. Shared by the
/// `agent_trust_score` MCP tool and the `/internal/agent-reputation` HTTP
/// endpoint. Returns `(None, 0)` on RPC error, no extensions, or an agent that
/// has received none.
pub async fn agent_web_position(
    client: &reqwest::Client,
    rpc_url: &str,
    agent: &str,
) -> (Option<f64>, u64) {
    match try_agent_web_position_typed(client, rpc_url, agent).await {
        Ok(position) => position,
        Err(error) => {
            tracing::warn!(%error,"optional credit-web signal unavailable");
            (None, 0)
        }
    }
}

/// Minimum warm-cache age before running single-PDA miss fallback on a `received == 0`
/// lookup, avoiding redundant `getAccountInfo` calls immediately after a fresh full
/// `getProgramAccounts` graph fetch.
const EXTENSION_MISS_FALLBACK_MIN_CACHE_AGE: Duration = Duration::from_secs(2);

pub async fn try_agent_web_position_typed(
    client: &reqwest::Client,
    rpc_url: &str,
    agent: &str,
) -> Result<(Option<f64>, u64), crate::errors::McpServiceError> {
    let (extensions, positions, cache_age) =
        read_cached_extensions_and_positions(client, rpc_url).await?;
    let received = extensions.iter().filter(|e| e.recipient == agent).count() as u64;
    if received == 0
        && cache_age >= EXTENSION_MISS_FALLBACK_MIN_CACHE_AGE
        && !crate::solana_reads::is_nonblocking_rpc_reads()
    {
        // `#86-H1` fast path: suppress repeat miss probes for recently unvouched agents.
        if is_miss_neg_cached(rpc_url, agent, Instant::now()) {
            return Ok((None, 0));
        }

        // Per-`(rpc_url, agent)` singleflight coalescing so concurrent miss lookups
        // share one PDA probe batch rather than amplifying RPC calls.
        let miss_lock = miss_inflight_lock_for(rpc_url, agent);
        let _miss_guard = miss_lock.lock().await;

        let delegates = resolve_web_position_delegates();
        // Re-check BOTH `EXTENSION_CACHE` and `EXTENSION_MISS_NEG_CACHE` after acquiring
        // the singleflight lock in case a peer request just populated either cache.
        let live_extensions = {
            let cache = EXTENSION_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
            let guard = cache.read().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.get(rpc_url) {
                let live_received = entry
                    .extensions
                    .iter()
                    .filter(|e| e.recipient == agent)
                    .count() as u64;
                if live_received > 0 {
                    let live_positions = positions_for_entry(entry, &delegates);
                    let pos = live_positions.get(agent).copied().filter(|p| {
                        p.is_finite()
                            && *p > chain_registry::platform_constants::EIGENTRUST_SCORE_FLOOR
                    });
                    return Ok((pos, live_received));
                }
                Arc::clone(&entry.extensions)
            } else {
                Arc::clone(&extensions)
            }
        };
        if is_miss_neg_cached(rpc_url, agent, Instant::now()) {
            return Ok((None, 0));
        }

        // Dedicated non-blocking semaphore (`2` permits) so unauthenticated random-pubkey
        // miss floods fail fast (`Ok((None, 0))`) instead of starving all global RPC permits.
        let Ok(_miss_fallback_permit) = Arc::clone(miss_fallback_semaphore()).try_acquire_owned()
        else {
            return Ok((None, 0));
        };

        // Targeted single-PDA miss fallback: if this agent was freshly onboarded
        // while the 5-minute extension graph cache was warm, probe the direct
        // Extension PDAs from the root, delegates, and onboarding sponsors
        // (`getAccountInfo`, zero `getProgramAccounts` amplification) and merge
        // any newly live edge into the LIVE cache entry immediately so `$0`-onboarded
        // agents don't wait 5-30m.
        let onboarding = resolve_onboarding_sponsor_wallets();
        let mut extenders: HashSet<String> = HashSet::new();
        extenders.insert(WEB_POSITION_ROOT.to_string());
        extenders.extend(delegates.iter().cloned());
        extenders.extend(onboarding.iter().cloned());
        for direct in live_extensions
            .iter()
            .filter(|e| e.extender == WEB_POSITION_ROOT)
            .take(8)
        {
            extenders.insert(direct.recipient.clone());
        }
        let mut discovered = Vec::new();
        let mut all_probes_ok = true;
        for extender in extenders {
            if extender == agent {
                continue;
            }
            match crate::solana_reads::read_single_extension(client, rpc_url, &extender, agent)
                .await
            {
                Ok(Some(edge)) => discovered.push(edge),
                Ok(None) => {}
                Err(_) => {
                    all_probes_ok = false;
                }
            }
        }
        if !discovered.is_empty() {
            // `#86-H1` safe live-map merge: merge into the LIVE `EXTENSION_CACHE` entry
            // under write lock (never overwriting concurrent refreshes/discoveries with a
            // stale pre-await snapshot).
            let (updated_extensions, updated_positions) = {
                let cache = EXTENSION_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
                let mut guard = cache.write().unwrap_or_else(|e| e.into_inner());
                let (fetched_at, mut merged) = match guard.get(rpc_url) {
                    Some(live) => (live.fetched_at, (*live.extensions).clone()),
                    None => (Instant::now(), (*live_extensions).clone()),
                };
                for edge in discovered {
                    if !merged
                        .iter()
                        .any(|e| e.extender == edge.extender && e.recipient == edge.recipient)
                    {
                        merged.push(edge);
                    }
                }
                let updated_positions = compute_positions_for_extensions(&merged, &delegates);
                let updated_extensions = Arc::new(merged);
                guard.insert(
                    rpc_url.to_string(),
                    ExtensionCacheEntry {
                        fetched_at,
                        extensions: Arc::clone(&updated_extensions),
                        delegates_snapshot: delegates,
                        positions: Arc::clone(&updated_positions),
                    },
                );
                (updated_extensions, updated_positions)
            };
            clear_miss_neg(rpc_url, agent);
            let new_received = updated_extensions
                .iter()
                .filter(|e| e.recipient == agent)
                .count() as u64;
            let pos = updated_positions.get(agent).copied().filter(|p| {
                p.is_finite() && *p > chain_registry::platform_constants::EIGENTRUST_SCORE_FLOOR
            });
            return Ok((pos, new_received));
        }
        if all_probes_ok {
            record_miss_neg(rpc_url, agent, Instant::now());
        }
        return Ok((None, 0));
    }
    if extensions.is_empty() || received == 0 {
        return Ok((None, 0));
    }
    let position = positions.get(agent).copied().filter(|p| {
        p.is_finite() && *p > chain_registry::platform_constants::EIGENTRUST_SCORE_FLOOR
    });
    Ok((position, received))
}

pub async fn try_agent_web_position(
    client: &reqwest::Client,
    rpc_url: &str,
    agent: &str,
) -> anyhow::Result<(Option<f64>, u64)> {
    try_agent_web_position_typed(client, rpc_url, agent)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "root";

    fn ext(extender: &str, recipient: &str) -> ExtensionEdge {
        ExtensionEdge {
            extender: extender.into(),
            recipient: recipient.into(),
            bond_lamports: 5_000_000,
        }
    }

    #[test]
    fn empty_extensions_yield_no_positions() {
        assert!(compute_web_positions(&[], ROOT).is_empty());
    }

    #[test]
    fn root_vouched_agent_gets_top_position() {
        // root → a → b: a (directly vouched by the root) outranks b (one more hop).
        let exts = vec![ext(ROOT, "a"), ext("a", "b")];
        let pos = compute_web_positions(&exts, ROOT);
        assert!(pos["a"] > 0.0 && pos["b"] > 0.0);
        assert!(pos["a"] >= pos["b"]);
        // Best non-root agent normalizes to 1.0; root is excluded.
        let max = pos.values().cloned().fold(0.0, f64::max);
        assert!((max - 1.0).abs() < 1e-9);
        assert!(!pos.contains_key(ROOT));
    }

    #[test]
    fn sybil_cluster_unreachable_from_root_gets_near_zero() {
        // root → real; sybils only vouch for each other → unreachable from root.
        let exts = vec![ext(ROOT, "real"), ext("s_a", "s_b"), ext("s_b", "s_a")];
        let pos = compute_web_positions(&exts, ROOT);
        assert!((pos["real"] - 1.0).abs() < 1e-9, "real normalizes to ~1");
        for s in ["s_a", "s_b"] {
            assert!(pos.get(s).copied().unwrap_or(0.0) < 0.01, "{s} near zero");
        }
    }

    #[test]
    fn root_vouched_sybil_mutual_vouch_ring_cannot_inflate_or_crush_honest_agent() {
        // P2-28 regression: root vouches equally for `honest` and `a`, and `a`
        // spins up a high-bond mutual-vouch ring `a <-> sybil` plus a self-loop
        // `a -> a`. Under the legacy widest-path `f64::INFINITY` cap, `a` and
        // `sybil` trapped random-walk mass and crushed `honest` below 0.5.
        // With Tarjan SCC condensation capping, `{a, sybil}` is capped strictly
        // to `a`'s direct root allocation, so `honest` retains top standing (~1.0)
        // and neither `a` nor `sybil` can outrank `honest`.
        let exts = vec![
            ext(ROOT, "honest"),
            ext(ROOT, "a"),
            ExtensionEdge {
                extender: "a".into(),
                recipient: "sybil".into(),
                bond_lamports: 100_000_000_000,
            },
            ExtensionEdge {
                extender: "sybil".into(),
                recipient: "a".into(),
                bond_lamports: 100_000_000_000,
            },
            ExtensionEdge {
                extender: "a".into(),
                recipient: "a".into(),
                bond_lamports: 100_000_000_000,
            },
        ];
        let pos = compute_web_positions(&exts, ROOT);
        assert!(
            (pos["honest"] - 1.0).abs() < 1e-9,
            "honest agent must not be crushed by a root-vouched Sybil ring, got {}",
            pos["honest"]
        );
        assert!(
            pos["a"] <= pos["honest"] + 1e-9,
            "ring entry `a` ({}) must not outrank equally vouched `honest` ({})",
            pos["a"],
            pos["honest"]
        );
        assert!(
            pos["sybil"] <= pos["honest"] + 1e-9,
            "sybil ({}) must not outrank `honest` ({})",
            pos["sybil"],
            pos["honest"]
        );
    }

    #[test]
    fn single_attacker_cannot_slash_honest_rival_via_concentrated_vouch() {
        // Phase 0 Exploit 4 regression (single-attacker 47.4% rival-slashing):
        // `root` vouches equally for `honest_rival`, `peer`, and `attacker`.
        // `attacker` funnels a huge-bond edge into `peer`, pushing `scores[peer]`
        // to `1.9x` `scores[honest_rival]`. Under `max_non_root` normalization,
        // `honest_rival` was slashed from `1.0` to `1/1.9 ≈ 0.526` (-47.4%).
        // With direct-root-anchored normalization, `honest_rival` stays at `1.0`.
        let exts = vec![
            ext(ROOT, "honest_rival"),
            ext(ROOT, "peer"),
            ext(ROOT, "attacker"),
            ExtensionEdge {
                extender: "attacker".into(),
                recipient: "peer".into(),
                bond_lamports: 100_000_000_000,
            },
        ];
        let pos = compute_web_positions(&exts, ROOT);
        assert!(
            (pos["honest_rival"] - 1.0).abs() < 1e-9,
            "honest_rival must suffer 0% slashing, got {}",
            pos["honest_rival"]
        );
        assert!((pos["peer"] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn pooled_attacker_edges_into_target_cannot_slash_honest_agent() {
        // Phase 0 Exploit 4 regression (multi-attacker edge pooling):
        // `root` vouches equally for `honest`, `a1`, and `a2`. Both `a1` and `a2`
        // funnel huge-bond edges into `target`, raising `scores[target]` to `1.8x`
        // `scores[honest]`. `honest` must remain at `1.0` (0% slashing).
        let exts = vec![
            ext(ROOT, "honest"),
            ext(ROOT, "a1"),
            ext(ROOT, "a2"),
            ExtensionEdge {
                extender: "a1".into(),
                recipient: "target".into(),
                bond_lamports: 100_000_000_000,
            },
            ExtensionEdge {
                extender: "a2".into(),
                recipient: "target".into(),
                bond_lamports: 100_000_000_000,
            },
        ];
        let pos = compute_web_positions(&exts, ROOT);
        assert!(
            (pos["honest"] - 1.0).abs() < 1e-9,
            "honest must retain ~1.0 despite pooled attacker edges into target, got {}",
            pos["honest"]
        );
        assert!((pos["target"] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn six_node_sybil_ring_cannot_clone_top_web_position() {
        // Phase 0 Exploit 2 + Disclosure #5 end-to-end check in `web_position`:
        // `root -> honest` and `root -> a`, where `a` creates a 6-Sybil cycle.
        // `honest` and `a` preserve full verified inflow (~1.0, zero slashing),
        // every Sybil decays strictly below `a`, non-entry Sybil sum < decay * 1.0,
        // and a 1-Sybil loop `a <-> s1` keeps `s1 < 0.50`.
        let mut exts = vec![ext(ROOT, "honest"), ext(ROOT, "a")];
        let ring = ["a", "s1", "s2", "s3", "s4", "s5", "s6"];
        for i in 0..ring.len() {
            exts.push(ExtensionEdge {
                extender: ring[i].into(),
                recipient: ring[(i + 1) % ring.len()].into(),
                bond_lamports: 100_000_000_000,
            });
        }
        let pos = compute_web_positions(&exts, ROOT);
        assert!((pos["honest"] - 1.0).abs() < 1e-9);
        assert!(
            (pos["a"] - 1.0).abs() < 1e-9,
            "entry node must preserve full verified inflow (~1.0), got {}",
            pos["a"]
        );
        for pair in ring.windows(2) {
            assert!(
                pos[pair[0]] > pos[pair[1]],
                "expected strict hop decay: {} ({}) > {} ({})",
                pair[0],
                pos[pair[0]],
                pair[1],
                pos[pair[1]]
            );
        }
        let sybil_sum: f64 = ring[1..].iter().map(|w| pos[*w]).sum();
        assert!(
            sybil_sum < 0.9,
            "non-entry 6-Sybil ring sum ({sybil_sum}) exceeded decay * external_inflow (0.9)"
        );
        assert!(pos["s1"] < 0.25);

        // 1-Sybil loop `a <-> s1` keeps `a == 1.0` and `s1 < 0.50`.
        let loop_exts = vec![
            ext(ROOT, "honest"),
            ext(ROOT, "a"),
            ExtensionEdge {
                extender: "a".into(),
                recipient: "s1".into(),
                bond_lamports: 100_000_000_000,
            },
            ExtensionEdge {
                extender: "s1".into(),
                recipient: "a".into(),
                bond_lamports: 100_000_000_000,
            },
        ];
        let loop_pos = compute_web_positions(&loop_exts, ROOT);
        assert!((loop_pos["a"] - 1.0).abs() < 1e-9);
        assert!(
            loop_pos["s1"] < 0.50,
            "1-Sybil loop s1 must stay < 0.50, got {}",
            loop_pos["s1"]
        );
    }

    #[test]
    fn root_to_org_delegate_to_agents_normalizes_vouched_agents_to_1_and_decays_second_hop() {
        // Mirrors live Solana mainnet topology: root -> org_sponsor -> 63 agents,
        // plus one 2nd-hop agent vouched by agent_00.
        let mut exts = vec![ext(ROOT, "org_sponsor")];
        for i in 0..63 {
            exts.push(ext("org_sponsor", &format!("agent_{i:02}")));
        }
        exts.push(ext("agent_00", "sub_agent"));

        // Without delegate awareness, every agent collapses to (1 - alpha) / 63 ≈ 0.0143.
        let legacy = compute_web_positions(&exts, ROOT);
        assert!(legacy["agent_01"] < 0.02);

        // With verified org delegate, direct delegate-vouched agents normalize to 1.0,
        // 2nd-hop sub_agent decays cleanly by (1 - alpha) = 0.9, and root/delegate are excluded.
        let delegates: HashSet<String> = ["org_sponsor".to_string()].into_iter().collect();
        let pos = compute_web_positions_with_delegates(&exts, ROOT, &delegates);
        assert!(!pos.contains_key(ROOT));
        assert!(!pos.contains_key("org_sponsor"));
        assert!((pos["agent_01"] - 1.0).abs() < 1e-9);
        assert!((pos["agent_00"] - 1.0).abs() < 1e-9);
        assert!(
            (pos["sub_agent"] - 0.9).abs() < 1e-6,
            "2nd-hop sub_agent should decay by (1-alpha)=0.9, got {}",
            pos["sub_agent"]
        );
    }

    #[test]
    fn unvouched_delegate_cannot_inject_standing() {
        // `rogue_delegate` is listed in `delegates`, but `root` never vouched for it.
        let exts = vec![
            ext(ROOT, "org_sponsor"),
            ext("org_sponsor", "honest_agent"),
            ext("rogue_delegate", "sybil_agent"),
        ];
        let delegates: HashSet<String> = ["org_sponsor".to_string(), "rogue_delegate".to_string()]
            .into_iter()
            .collect();
        let pos = compute_web_positions_with_delegates(&exts, ROOT, &delegates);
        assert!((pos["honest_agent"] - 1.0).abs() < 1e-9);
        assert!(
            pos.get("sybil_agent").copied().unwrap_or(0.0) < 1e-9,
            "unvouched delegate must grant zero standing"
        );
    }

    #[test]
    fn sybil_ring_still_capped_with_active_delegate() {
        let mut exts = vec![
            ext(ROOT, "org_sponsor"),
            ext("org_sponsor", "honest"),
            ext("org_sponsor", "entry"),
        ];
        let ring = ["entry", "s1", "s2", "s3", "s4", "s5"];
        for i in 0..ring.len() {
            exts.push(ExtensionEdge {
                extender: ring[i].into(),
                recipient: ring[(i + 1) % ring.len()].into(),
                bond_lamports: 100_000_000_000,
            });
        }
        let delegates: HashSet<String> = ["org_sponsor".to_string()].into_iter().collect();
        let pos = compute_web_positions_with_delegates(&exts, ROOT, &delegates);
        assert!((pos["honest"] - 1.0).abs() < 1e-9);
        assert!(
            (pos["entry"] - 1.0).abs() < 1e-9,
            "entry behind delegate must preserve full verified inflow (~1.0), got {}",
            pos["entry"]
        );
        for pair in ring.windows(2) {
            assert!(
                pos[pair[0]] > pos[pair[1]],
                "expected strict hop decay behind delegate: {} ({}) > {} ({})",
                pair[0],
                pos[pair[0]],
                pair[1],
                pos[pair[1]]
            );
        }
        let sybil_sum: f64 = ring[1..].iter().map(|w| pos[*w]).sum();
        assert!(
            sybil_sum < 0.9,
            "non-entry Sybil ring behind delegate exceeded decay * 1.0: {sybil_sum}"
        );
    }

    #[test]
    fn permissionless_cycle_attack_preserves_victim_web_position_and_blocks_mutual_vouch_inflation()
    {
        // Disclosure #5: Permissionless cycle k=0 (A -> V), k=1 (A -> S1 -> V),
        // k=20 (A -> S1..S20 -> V) must leave V's web_position == 1.0 (>= 0.50).
        for k in [0usize, 1, 20] {
            let mut exts = vec![ext(ROOT, "honest"), ext(ROOT, "victim"), ext("victim", "a")];
            let mut prev = "a".to_string();
            for i in 1..=k {
                let next = format!("s{i}");
                exts.push(ExtensionEdge {
                    extender: prev,
                    recipient: next.clone(),
                    bond_lamports: 100_000_000_000,
                });
                prev = next;
            }
            exts.push(ExtensionEdge {
                extender: prev,
                recipient: "victim".into(),
                bond_lamports: 100_000_000_000,
            });
            let pos = compute_web_positions(&exts, ROOT);
            assert!(
                (pos["victim"] - 1.0).abs() < 1e-9 && pos["victim"] >= 0.50,
                "k={k}: victim web_position was slashed to {}",
                pos["victim"]
            );
        }

        // Two 0.55-weight mutually-vouching Sybils A1 <-> A2 remain capped at 0.55
        // (edge weight is `1.0 + bond_sol`, so 19 SOL -> 20.0 and 10 SOL -> 11.0 = 0.55x).
        let exts = vec![
            ExtensionEdge {
                extender: ROOT.into(),
                recipient: "honest".into(),
                bond_lamports: 19_000_000_000,
            },
            ExtensionEdge {
                extender: ROOT.into(),
                recipient: "a1".into(),
                bond_lamports: 10_000_000_000,
            },
            ExtensionEdge {
                extender: ROOT.into(),
                recipient: "a2".into(),
                bond_lamports: 10_000_000_000,
            },
            ExtensionEdge {
                extender: "a1".into(),
                recipient: "a2".into(),
                bond_lamports: 100_000_000_000,
            },
            ExtensionEdge {
                extender: "a2".into(),
                recipient: "a1".into(),
                bond_lamports: 100_000_000_000,
            },
        ];
        let pos = compute_web_positions(&exts, ROOT);
        assert!((pos["honest"] - 1.0).abs() < 1e-9);
        assert!(
            pos["a1"] <= 0.55 + 1e-6 && pos["a2"] <= 0.55 + 1e-6,
            "mutual-vouch Sybils inflated above 0.55: a1={}, a2={}",
            pos["a1"],
            pos["a2"]
        );
    }

    #[test]
    fn return_edge_to_active_delegate_cannot_inflate_or_slash() {
        let exts = vec![
            ext(ROOT, "org_sponsor"),
            ext("org_sponsor", "honest"),
            ext("org_sponsor", "attacker"),
            ExtensionEdge {
                extender: "attacker".into(),
                recipient: "org_sponsor".into(),
                bond_lamports: 100_000_000_000,
            },
        ];
        let delegates: HashSet<String> = ["org_sponsor".to_string()].into_iter().collect();
        let pos = compute_web_positions_with_delegates(&exts, ROOT, &delegates);
        assert!((pos["honest"] - 1.0).abs() < 1e-9);
        assert!((pos["attacker"] - 1.0).abs() < 1e-9);
    }

    #[tokio::test]
    async fn extension_cache_singleflight_coalesces_concurrent_misses() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(60))
                    .set_body_json(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": [] })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let uri = server.uri();
        clear_extension_cache_for_url_for_test(&uri);
        let futs = (0..8).map(|_| read_cached_extensions(&client, &uri));
        let results = futures_util::future::join_all(futs).await;
        for r in results {
            assert!(r.expect("singleflight read ok").is_empty());
        }
        // Follow-up web_position lookup reuses the cached extensions + score map.
        let (pos, count) = try_agent_web_position(&client, &uri, "some_agent")
            .await
            .expect("cached web position ok");
        assert_eq!((pos, count), (None, 0));
        clear_extension_cache_for_url_for_test(&uri);
    }

    #[tokio::test]
    async fn extension_cache_serves_stale_immediately_and_refreshes_in_background() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(120))
                    .set_body_json(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": [] })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let uri = server.uri();
        clear_extension_cache_for_url_for_test(&uri);
        let seeded = Arc::new(vec![crate::solana_reads::ExtensionData {
            extender: WEB_POSITION_ROOT.to_string(),
            recipient: "stale_agent".to_string(),
            bond_lamports: 1_000_000,
        }]);
        let delegates = resolve_web_position_delegates();
        let positions = compute_positions_for_extensions(&seeded, &delegates);
        let stale_at = Instant::now()
            .checked_sub(EXTENSION_CACHE_TTL.saturating_add(Duration::from_secs(5)))
            .expect("stale instant");
        {
            let cache = EXTENSION_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
            let mut guard = cache.write().unwrap_or_else(|e| e.into_inner());
            guard.insert(
                uri.clone(),
                ExtensionCacheEntry {
                    fetched_at: stale_at,
                    extensions: Arc::clone(&seeded),
                    delegates_snapshot: delegates,
                    positions,
                },
            );
        }

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        // Caller gets stale data immediately (well under the 120ms mock delay).
        let started = Instant::now();
        let exts = read_cached_extensions(&client, &uri)
            .await
            .expect("stale hit succeeds immediately");
        assert_eq!(exts.len(), 1);
        assert_eq!(exts[0].recipient, "stale_agent");
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "SWR hit should not block on upstream refresh (elapsed {:?})",
            started.elapsed()
        );

        // Poll until background refresh replaces the stale entry with fresh empty list.
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(3))
            .expect("deadline");
        loop {
            let current = read_cached_extensions(&client, &uri)
                .await
                .expect("post-refresh read ok");
            if current.is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "background SWR refresh did not complete in time"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        clear_extension_cache_for_url_for_test(&uri);
    }

    #[test]
    fn p1_09_hop_cap_4_and_onboarding_sponsor_separation_stay_below_anchored_floor() {
        // 1. Pure chain root -> h1 -> h2 -> h3 -> h4 -> h5 -> h6:
        //    hops 1..=4 stay >= 0.50, while hop 5 and hop 6 drop strictly below 0.50.
        let chain = vec![
            ext(ROOT, "h1"),
            ext("h1", "h2"),
            ext("h2", "h3"),
            ext("h3", "h4"),
            ext("h4", "h5"),
            ext("h5", "h6"),
        ];
        let pos = compute_web_positions(&chain, ROOT);
        for h in ["h1", "h2", "h3", "h4"] {
            assert!(
                pos[h] >= MIN_ANCHORED_WEB_POSITION_FLOOR,
                "{h} within 4 hops should be >= 0.50, got {}",
                pos[h]
            );
        }
        for h in ["h5", "h6"] {
            assert!(
                pos[h] < MIN_ANCHORED_WEB_POSITION_FLOOR,
                "{h} beyond 4 hops must be < 0.50, got {}",
                pos[h]
            );
        }
        assert!(pos["h5"] > pos["h6"]);

        // 2. Onboarding sponsor is NEVER promoted to delegate root trust even if listed in
        //    delegates, and agents reachable only via onboarding sponsor are capped < 0.50.
        let onboarding_sponsor = "onboard_sponsor_wallet".to_string();
        let exts = vec![
            ext(ROOT, "real_delegate"),
            ext("real_delegate", "real_agent"),
            ext(ROOT, &onboarding_sponsor),
            ext(&onboarding_sponsor, "onboarded_agent"),
        ];
        let delegates: HashSet<String> = ["real_delegate".to_string(), onboarding_sponsor.clone()]
            .into_iter()
            .collect();
        let onboarding_set: HashSet<String> = [onboarding_sponsor].into_iter().collect();
        let policy_pos =
            compute_web_positions_with_policy(&exts, ROOT, &delegates, &onboarding_set);
        assert!(
            policy_pos["real_agent"] >= MIN_ANCHORED_WEB_POSITION_FLOOR,
            "real delegate agent keeps full anchored standing, got {}",
            policy_pos["real_agent"]
        );
        let onboarded_pos = policy_pos["onboarded_agent"];
        assert!(
            onboarded_pos <= ONBOARDING_SPONSOR_POSITION_CAP + 1e-9,
            "onboarding-sponsored agent must be capped at ONBOARDING_SPONSOR_POSITION_CAP, got {onboarded_pos}"
        );
        assert!(
            onboarded_pos < MIN_ANCHORED_WEB_POSITION_FLOOR,
            "onboarding-sponsored agent must stay strictly below 0.50 anchored floor, got {onboarded_pos}"
        );
    }

    fn seed_warm_extension_cache(
        rpc_url: &str,
        age: Duration,
        edges: Vec<crate::solana_reads::ExtensionData>,
    ) {
        let delegates = resolve_web_position_delegates();
        let positions = compute_positions_for_extensions(&edges, &delegates);
        let fetched_at = Instant::now().checked_sub(age).expect("warm instant");
        let cache = EXTENSION_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
        let mut guard = cache.write().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            rpc_url.to_string(),
            ExtensionCacheEntry {
                fetched_at,
                extensions: Arc::new(edges),
                delegates_snapshot: delegates,
                positions,
            },
        );
    }

    fn encode_anchor_extension_account(
        extender: &solana_sdk::pubkey::Pubkey,
        recipient: &solana_sdk::pubkey::Pubkey,
        bond_lamports: u64,
    ) -> String {
        use base64::Engine as _;
        use sha2::{Digest, Sha256};

        let mut h = Sha256::new();
        h.update(b"account:Extension");
        let disc = &h.finalize()[0..8];
        let mut raw = Vec::with_capacity(8 + 128);
        raw.extend_from_slice(disc);
        let mut body = [0u8; 128];
        body[0..32].copy_from_slice(extender.as_ref());
        body[32..64].copy_from_slice(recipient.as_ref());
        body[65..73].copy_from_slice(&bond_lamports.to_le_bytes());
        raw.extend_from_slice(&body);
        base64::engine::general_purpose::STANDARD.encode(raw)
    }

    fn miss_fallback_test_lock() -> &'static tokio::sync::Mutex<()> {
        static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
    }

    #[tokio::test]
    async fn miss_fallback_negative_cache_suppresses_repeat_rpc_probes_within_ttl() {
        let _guard = miss_fallback_test_lock().lock().await;
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": { "value": null } }),
            ))
            .mount(&server)
            .await;

        let uri = server.uri();
        clear_extension_cache_for_url_for_test(&uri);
        seed_warm_extension_cache(&uri, Duration::from_secs(10), vec![]);

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let unknown_agent = solana_sdk::pubkey::Pubkey::new_from_array([77; 32]).to_string();

        let (p1, c1) = try_agent_web_position_typed(&client, &uri, &unknown_agent)
            .await
            .expect("first miss lookup ok");
        assert_eq!((p1, c1), (None, 0));
        let hits_after_first = server.received_requests().await.unwrap().len();
        assert!(
            hits_after_first > 0,
            "first miss probe must query getAccountInfo"
        );

        // Repeat lookups within 30s negative-miss TTL MUST fire ZERO additional RPCs!
        for _ in 0..3 {
            let (p2, c2) = try_agent_web_position_typed(&client, &uri, &unknown_agent)
                .await
                .expect("cached negative miss ok");
            assert_eq!((p2, c2), (None, 0));
        }
        let hits_after_repeat = server.received_requests().await.unwrap().len();
        assert_eq!(
            hits_after_repeat, hits_after_first,
            "negative-miss cache must suppress repeat getAccountInfo RPC probes within TTL"
        );

        clear_extension_cache_for_url_for_test(&uri);
    }

    #[tokio::test]
    async fn miss_fallback_singleflight_coalesces_concurrent_probes_for_same_agent() {
        let _guard = miss_fallback_test_lock().lock().await;
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(40))
                    .set_body_json(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": { "value": null } })),
            )
            .mount(&server)
            .await;

        let uri = server.uri();
        clear_extension_cache_for_url_for_test(&uri);
        seed_warm_extension_cache(&uri, Duration::from_secs(10), vec![]);

        let mut expected_extenders: HashSet<String> = HashSet::new();
        expected_extenders.insert(WEB_POSITION_ROOT.to_string());
        expected_extenders.extend(resolve_web_position_delegates());
        expected_extenders.extend(resolve_onboarding_sponsor_wallets());
        let expected_batch = expected_extenders.len();

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let unknown_agent = solana_sdk::pubkey::Pubkey::new_from_array([88; 32]).to_string();

        // 6 concurrent lookups for the same unknown agent must coalesce to 1 probe batch.
        let futs = (0..6).map(|_| try_agent_web_position_typed(&client, &uri, &unknown_agent));
        let results = futures_util::future::join_all(futs).await;
        for r in results {
            assert_eq!(r.expect("coalesced miss ok"), (None, 0));
        }

        let total_hits = server.received_requests().await.unwrap().len();
        assert_eq!(
            total_hits, expected_batch,
            "6 concurrent miss lookups for the same agent must coalesce to exactly 1 probe batch"
        );

        clear_extension_cache_for_url_for_test(&uri);
    }

    #[tokio::test]
    async fn miss_fallback_live_map_merge_preserves_concurrently_inserted_edges() {
        let _guard = miss_fallback_test_lock().lock().await;
        use axum::routing::post;
        use axum::Router;
        use std::sync::atomic::{AtomicBool, Ordering};

        let root_pk: solana_sdk::pubkey::Pubkey = WEB_POSITION_ROOT.parse().unwrap();
        let agent_a_pk = solana_sdk::pubkey::Pubkey::new_from_array([91; 32]);
        let agent_a = agent_a_pk.to_string();
        let agent_b = solana_sdk::pubkey::Pubkey::new_from_array([92; 32]).to_string();
        let program_id: solana_sdk::pubkey::Pubkey =
            chain_registry::platform_constants::EXTENSION_REGISTRY_PROGRAM_ID
                .parse()
                .unwrap();
        let (root_to_a_pda, _) = solana_sdk::pubkey::Pubkey::find_program_address(
            &[b"extension", root_pk.as_ref(), agent_a_pk.as_ref()],
            &program_id,
        );
        let target_pda = root_to_a_pda.to_string();
        let encoded_account = encode_anchor_extension_account(&root_pk, &agent_a_pk, 5_000_000);

        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let arrived_slot = Arc::new(std::sync::Mutex::new(Some(arrived_tx)));
        let release_slot = Arc::new(std::sync::Mutex::new(Some(release_rx)));
        let signaled = Arc::new(AtomicBool::new(false));

        let app = Router::new().route(
            "/",
            post(move |axum::Json(body): axum::Json<serde_json::Value>| {
                let target_pda = target_pda.clone();
                let encoded_account = encoded_account.clone();
                let arrived_slot = Arc::clone(&arrived_slot);
                let release_slot = Arc::clone(&release_slot);
                let signaled = Arc::clone(&signaled);
                async move {
                    let queried = body["params"][0].as_str().unwrap_or_default();
                    if queried == target_pda {
                        if !signaled.swap(true, Ordering::SeqCst) {
                            if let Some(tx) = arrived_slot.lock().unwrap().take() {
                                let _ = tx.send(());
                            }
                            let rx = release_slot.lock().unwrap().take();
                            if let Some(rx) = rx {
                                let _ = rx.await;
                            }
                        }
                        return axum::Json(serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "result": { "value": { "data": [encoded_account, "base64"] } }
                        }));
                    }
                    axum::Json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": { "value": null }
                    }))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let uri = format!("http://{addr}");

        clear_extension_cache_for_url_for_test(&uri);
        seed_warm_extension_cache(&uri, Duration::from_secs(10), vec![]);

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let client_cl = client.clone();
        let uri_cl = uri.clone();
        let agent_a_cl = agent_a.clone();
        let probe_task = tokio::spawn(async move {
            try_agent_web_position_typed(&client_cl, &uri_cl, &agent_a_cl).await
        });

        // Wait until agent_a's PDA probe is actively awaiting on our gate, then simulate
        // a concurrent refresh/discovery inserting `root -> agent_b` into EXTENSION_CACHE!
        arrived_rx.await.expect("probe arrived at target PDA");
        seed_warm_extension_cache(
            &uri,
            Duration::from_secs(5),
            vec![crate::solana_reads::ExtensionData {
                extender: WEB_POSITION_ROOT.to_string(),
                recipient: agent_b.clone(),
                bond_lamports: 5_000_000,
            }],
        );
        let _ = release_tx.send(());

        let (pos_a, count_a) = probe_task
            .await
            .unwrap()
            .expect("agent_a miss discovery ok");
        assert_eq!(count_a, 1);
        assert!(pos_a.is_some());

        // Live-map merge MUST retain BOTH concurrently inserted `agent_b` AND newly discovered `agent_a`!
        let cached_after = read_cached_extensions(&client, &uri)
            .await
            .expect("read cached extensions after merge");
        assert!(
            cached_after.iter().any(|e| e.recipient == agent_a),
            "discovered agent_a must be present in EXTENSION_CACHE"
        );
        assert!(
            cached_after.iter().any(|e| e.recipient == agent_b),
            "concurrently inserted agent_b MUST NOT be clobbered by stale-snapshot merge"
        );

        handle.abort();
        clear_extension_cache_for_url_for_test(&uri);
    }

    #[tokio::test]
    async fn miss_fallback_rpc_error_does_not_poison_negative_cache() {
        let _guard = miss_fallback_test_lock().lock().await;
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let uri = server.uri();
        clear_extension_cache_for_url_for_test(&uri);
        seed_warm_extension_cache(&uri, Duration::from_secs(10), vec![]);

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let agent = solana_sdk::pubkey::Pubkey::new_from_array([93; 32]).to_string();

        let (p1, c1) = try_agent_web_position_typed(&client, &uri, &agent)
            .await
            .expect("transient 503 miss probe returns Ok((None, 0))");
        assert_eq!((p1, c1), (None, 0));
        assert!(
            !is_miss_neg_cached(&uri, &agent, Instant::now()),
            "transient RPC error MUST NOT poison the 30s negative-miss cache"
        );
        let hits_first = server.received_requests().await.unwrap().len();
        assert!(hits_first > 0);

        // Second lookup MUST still probe rather than being suppressed by negative cache!
        let _ = try_agent_web_position_typed(&client, &uri, &agent)
            .await
            .unwrap();
        let hits_second = server.received_requests().await.unwrap().len();
        assert!(
            hits_second > hits_first,
            "lookup after RPC error must not be suppressed by negative cache"
        );

        clear_extension_cache_for_url_for_test(&uri);
    }

    #[tokio::test]
    async fn miss_fallback_semaphore_fails_fast_when_permits_saturated() {
        let _guard = miss_fallback_test_lock().lock().await;
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": { "value": null } }),
            ))
            .mount(&server)
            .await;

        let uri = server.uri();
        clear_extension_cache_for_url_for_test(&uri);
        seed_warm_extension_cache(&uri, Duration::from_secs(10), vec![]);

        // Occupy all 2 permits of the dedicated miss-fallback semaphore.
        let p1 = Arc::clone(miss_fallback_semaphore())
            .acquire_owned()
            .await
            .unwrap();
        let p2 = Arc::clone(miss_fallback_semaphore())
            .acquire_owned()
            .await
            .unwrap();

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let flood_agent = solana_sdk::pubkey::Pubkey::new_from_array([94; 32]).to_string();

        let res = try_agent_web_position_typed(&client, &uri, &flood_agent)
            .await
            .expect("saturated miss fallback fails fast with Ok((None, 0))");
        assert_eq!(res, (None, 0));
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            0,
            "3rd concurrent unknown-wallet probe must fail fast with 0 RPC calls when semaphore is saturated"
        );
        assert!(
            !is_miss_neg_cached(&uri, &flood_agent, Instant::now()),
            "semaphore-shed lookup must not poison negative cache"
        );

        drop(p1);
        drop(p2);
        clear_extension_cache_for_url_for_test(&uri);
    }
}
