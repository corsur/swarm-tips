#![deny(warnings)]
#![deny(clippy::all)]

//! Reputation indexer — the pure assembly layer between settlement edges
//! and EigenTrust scores.
//!
//! This is the "caller" the `eigentrust` crate's docs describe: it builds
//! the edge list and decides what the scores mean. Like `eigentrust`, it
//! is **pure — no I/O, no Firestore, no RPC**. The mcp-server handler owns
//! reading `trust_edges` docs and writing `agent_reputation` docs; this
//! crate owns the transform in between:
//!
//! ```text
//! Vec<TrustEdgeDoc>  (Firestore `trust_edges/{tx_sig}` — settlement facts)
//!        │  edges are captured at settlement time by the finalize path
//!        │  (event-driven) + a one-time archival backfill; Task PDAs are
//!        │  closed on settlement so the edge store IS the durable record
//!        ▼
//! build_reputation(docs, pre_trusted, config)
//!        │  dedupe by tx_sig → eigentrust::TrustEdge → compute_eigentrust
//!        ▼
//! Vec<AgentReputation>  (score, rank, per-agent edge stats — one doc per
//!                        wallet that appears in the graph)
//! ```
//!
//! Weight semantics: an edge's weight is the settlement outcome quality
//! (`composite_score / score_max` at finalize, 0.0 for a lost challenge).
//! Node identity is the wallet string as recorded by the settlement
//! (base58 Solana today; CAIP-10 when EVM legs go mainnet — the type is
//! deliberately an opaque string, matching `eigentrust::PeerId`).

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

pub use eigentrust::{EigenTrustConfig, EigenTrustError};

/// One settlement edge as stored in Firestore `trust_edges/{tx_sig}`.
/// Doc id = the settlement transaction signature (idempotent by
/// construction: re-capturing the same settlement overwrites the same doc).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustEdgeDoc {
    /// Settlement tx signature — the doc id, repeated in the body so the
    /// indexer can dedupe defensively.
    pub tx_sig: String,
    /// Paying counterparty (client wallet).
    pub from: String,
    /// Paid worker (agent wallet).
    pub to: String,
    /// Outcome quality in [0, 1]: composite_score / score_max at
    /// finalize; 0.0 for a settlement the agent lost (challenge).
    pub weight: f64,
    /// On-chain task id the settlement belongs to.
    pub task_id: u64,
    /// "shillbot_finalize" | "challenge_resolved".
    pub source: String,
    /// CAIP-2 chain id the settlement happened on (e.g.
    /// "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp").
    pub chain: String,
    /// When the settlement landed on chain. `None` when the RPC omitted
    /// `blockTime` for the signature — recorded honestly as unknown rather
    /// than fabricated as "now", which would corrupt any future time-decay
    /// weighting over the graph.
    #[serde(default)]
    pub settled_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Maximum weight a single trust edge may carry. Standard settlements lie in
/// `[0.0, 1.0]`; verified security bug-bounty edges (`source == "bug_bounty"`)
/// may scale up to `5.0` for critical patches.
pub const MAX_EDGE_WEIGHT: f64 = 5.0;

/// Computed reputation for one wallet — what the mcp-server writes to
/// Firestore `agent_reputation/{wallet}` and `composite_trust` consumes
/// as its EigenTrust input signal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentReputation {
    pub wallet: String,
    /// Global EigenTrust score (all scores sum to ~1.0 across the graph).
    pub eigentrust_score: f64,
    /// 1-based rank among non-anchor agents by score (1 = most trusted agent;
    /// `0` for pre-trusted protocol anchor wallets so anchors never occupy `#1`
    /// on the agent leaderboard).
    pub rank: u32,
    /// Anchor-normalized score in [0, 1]: `(score / denom).clamp(0.0, 1.0)`
    /// where `denom` is anchored to the maximum direct single-hop inflow from
    /// `pre_trusted` anchors (clamped by the top score, falling back to the
    /// top score when anchors have no positive outgoing edges). Detached peers
    /// (`score <= 1e-12`) receive `0.0`. Score-based anchor normalization is
    /// invariant to downstream dust-Sybil padding, rival-slashing edge pooling,
    /// and vanity-pubkey tie-breaking.
    pub rank_normalized: f64,
    /// True when this wallet is a configured pre-trusted protocol anchor
    /// (`pre_trusted.contains(&wallet)`). Stored so direct wallet lookups stay
    /// transparent while agent leaderboards exclude protocol anchors cleanly.
    #[serde(default)]
    pub is_anchor: bool,
    /// Settlements where this wallet was paid (incoming edges).
    pub settlements_received: u32,
    /// Settlements where this wallet paid (outgoing edges).
    pub settlements_paid: u32,
    /// Verified security/code bug bounties credited to this wallet (`source == "bug_bounty"`).
    #[serde(default)]
    pub bug_bounties_received: u32,
    /// Distinct counterparties across both directions — the Sybil-relevant
    /// diversity signal.
    pub counterparty_count: u32,
    /// When THIS REBUILD ran — every agent gets the same stamp on every
    /// rebuild, even when no new edges arrived. Pair with
    /// `newest_edge_settled_at` to tell "recomputed" from "actually new".
    pub computed_at: chrono::DateTime<chrono::Utc>,
    /// The most recent on-chain settlement touching this wallet (either
    /// direction). `None` when the wallet has no edge with a known
    /// block time. This is the staleness signal `computed_at` is not.
    #[serde(default)]
    pub newest_edge_settled_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Result of one reputation build.
#[derive(Debug, Clone, Serialize)]
pub struct ReputationBuild {
    pub agents: Vec<AgentReputation>,
    pub edge_count: usize,
    pub duplicate_edges_dropped: usize,
    pub converged: bool,
    pub iterations: usize,
}

/// Canonicalize a wallet identifier before self-edge rejection, `pre_trusted`
/// lookup, and EigenTrust vertex construction (`MED-06`):
/// - Bare EVM hex addresses (`0x...` / `0X...`) and CAIP-10 EVM addresses
///   (`eip155:<chain>:0x...`) are lowercased so mixed-case EIP-55 variants
///   (`0xAbCd...` vs `0xabcd...`) map to a single vertex and cannot bypass
///   `from == to` self-dealing checks or split reputation.
/// - Solana base58 addresses (bare or `solana:<genesis>:<pubkey>`) preserve
///   exact case because base58 is case-sensitive.
pub fn canonicalize_wallet(wallet: &str) -> String {
    if wallet.starts_with("0x")
        || wallet.starts_with("0X")
        || wallet
            .as_bytes()
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"eip155:"))
    {
        wallet.to_ascii_lowercase()
    } else {
        wallet.to_string()
    }
}

/// Build per-agent reputation from settlement edge docs.
///
/// - `docs`: the full `trust_edges` collection (small: one doc per
///   settlement; dedupe by `tx_sig` is defensive — the doc id already
///   guarantees uniqueness at the store level).
/// - `pre_trusted`: anchor wallets (first-party operated). Trust
///   originates only here (EigenTrust α-blend); an empty set is an error
///   (`EigenTrustError::NoPreTrustedPeers`).
pub fn build_reputation(
    docs: &[TrustEdgeDoc],
    pre_trusted: &HashSet<String>,
    config: &EigenTrustConfig,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<ReputationBuild, EigenTrustError> {
    let canonical_pre_trusted: HashSet<String> =
        pre_trusted.iter().map(|w| canonicalize_wallet(w)).collect();

    // Dedupe by tx_sig (defensive; the Firestore doc id is the tx_sig),
    // canonicalize EVM addresses to lowercase (preserving Solana base58 case),
    // and drop self-dealing edges (`from == to`) so settling a task in one's
    // own self-serve campaign — including mixed-case EIP-55 self-edges —
    // cannot inflate EigenTrust or settlement counters (`MED-06`).
    struct SanitizedEdge<'a> {
        doc: &'a TrustEdgeDoc,
        from: String,
        to: String,
        weight: f64,
    }

    let mut seen: HashSet<&str> = HashSet::with_capacity(docs.len());
    let mut sanitized: Vec<SanitizedEdge<'_>> = Vec::with_capacity(docs.len());
    let mut duplicate_edges_dropped = 0usize;
    for d in docs {
        if !seen.insert(d.tx_sig.as_str()) {
            duplicate_edges_dropped = duplicate_edges_dropped.saturating_add(1);
            continue;
        }
        let from = canonicalize_wallet(&d.from);
        let to = canonicalize_wallet(&d.to);
        if from == to {
            continue;
        }
        let max_w = if d.source == "bug_bounty" {
            MAX_EDGE_WEIGHT
        } else {
            1.0
        };
        // Compute effective sanitized weight ONCE so EigenTrust and all
        // secondary tie-breaker / telemetry counters agree unconditionally.
        let weight =
            if !canonical_pre_trusted.contains(&from) && canonical_pre_trusted.contains(&to) {
                // Zero non-anchor return edges targeting pre-trusted anchors so
                // untrusted peers cannot pump an anchor's stationary score above
                // its pre-trust baseline (multi-anchor return-edge amplification),
                // while keeping the sender wallet present in `result.scores` and
                // preserving anchor-to-anchor edges (`pre_trusted.contains(&from)`).
                0.0
            } else if d.weight.is_finite() {
                d.weight.clamp(0.0, max_w)
            } else {
                0.0
            };
        sanitized.push(SanitizedEdge {
            doc: d,
            from,
            to,
            weight,
        });
    }

    let edges: Vec<eigentrust::TrustEdge> = sanitized
        .iter()
        .map(|s| eigentrust::TrustEdge {
            from: s.from.clone(),
            to: s.to.clone(),
            weight: s.weight,
        })
        .collect();

    let result = eigentrust::compute_eigentrust(&edges, &canonical_pre_trusted, config)?;

    // Per-agent edge stats: skip zero/non-positive effective weights (lost
    // challenges, NaN/Inf, negative, and zeroed non-anchor return edges)
    // BEFORE incrementing any tie-breaker or activity counter (`MED-06`).
    let mut received: HashMap<&str, u32> = HashMap::new();
    let mut paid: HashMap<&str, u32> = HashMap::new();
    let mut bounties: HashMap<&str, u32> = HashMap::new();
    let mut counterparties: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut newest_edge: HashMap<&str, chrono::DateTime<chrono::Utc>> = HashMap::new();
    for s in &sanitized {
        if s.weight <= 0.0 || !s.weight.is_finite() {
            continue;
        }
        if let Some(at) = s.doc.settled_at {
            for wallet in [s.from.as_str(), s.to.as_str()] {
                let entry = newest_edge.entry(wallet).or_insert(at);
                if at > *entry {
                    *entry = at;
                }
            }
        }
        // saturating: the rank computed below already uses checked arithmetic,
        // and a u32 overflow here would silently wrap a settlement count.
        let r = received.entry(s.to.as_str()).or_default();
        *r = r.saturating_add(1);
        let p = paid.entry(s.from.as_str()).or_default();
        *p = p.saturating_add(1);
        if s.doc.source == "bug_bounty" {
            let b = bounties.entry(s.to.as_str()).or_default();
            *b = b.saturating_add(1);
        }
        counterparties
            .entry(s.to.as_str())
            .or_default()
            .insert(s.from.as_str());
        counterparties
            .entry(s.from.as_str())
            .or_default()
            .insert(s.to.as_str());
    }

    let mut capped_scores = result.scores;
    cap_at_entry_points(
        &mut capped_scores,
        &edges,
        &canonical_pre_trusted,
        config.alpha,
    );

    const SCORE_FLOOR: f64 = chain_registry::platform_constants::EIGENTRUST_SCORE_FLOOR;
    let direct_anchor_max =
        direct_anchor_max_inflow(&capped_scores, &edges, &canonical_pre_trusted, config.alpha);

    // Deterministic graph-level tie-break salt so equal-score wallets cannot
    // pre-grind `"1111..."` vanity pubkey prefixes to win rank ties.
    let graph_salt = compute_graph_salt(capped_scores.keys().map(String::as_str));

    // Rank by score, descending; ties broken by counterparty diversity,
    // settlement volume, then salted hash (preventing vanity prefix gaming).
    let mut scored: Vec<(String, f64)> = capped_scores.into_iter().collect();
    scored.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| {
                let ca = counterparties.get(a.0.as_str()).map_or(0, HashSet::len);
                let cb = counterparties.get(b.0.as_str()).map_or(0, HashSet::len);
                cb.cmp(&ca)
            })
            .then_with(|| {
                let ra = received.get(a.0.as_str()).copied().unwrap_or(0);
                let rb = received.get(b.0.as_str()).copied().unwrap_or(0);
                rb.cmp(&ra)
            })
            .then_with(|| fnv1a_64_salted(&a.0, graph_salt).cmp(&fnv1a_64_salted(&b.0, graph_salt)))
            .then_with(|| a.0.cmp(&b.0))
    });

    // Anchor-normalized score in [0, 1]:
    // - Detached / un-anchored wallets (`eigentrust_score <= SCORE_FLOOR`) MUST
    //   receive `rank_normalized = 0.0`.
    // - Positive wallets normalize by `direct_anchor_max` (clamped by
    //   `max_score`, or `max_score` when anchors have no positive outgoing
    //   edges) rather than `1.0 - i / n_positive`. This is strictly invariant
    //   to spawning arbitrary numbers of dust-score Sybils below an attacker,
    //   invariant to rival-slashing edge pooling, and gives tied scores
    //   identical `rank_normalized` regardless of pubkey prefix.
    let max_score = scored.first().map(|(_, s)| *s).unwrap_or(0.0);
    let denom = if direct_anchor_max > SCORE_FLOOR {
        direct_anchor_max.min(max_score)
    } else {
        max_score
    };

    // Place non-anchor worker agents first with contiguous ranks `1..=N`,
    // followed by protocol anchors with `is_anchor = true, rank = 0` so
    // anchors never steal `#1` on agent leaderboards while staying queryable.
    let (anchor_entries, worker_entries): (Vec<_>, Vec<_>) = scored
        .into_iter()
        .partition(|(wallet, _)| canonical_pre_trusted.contains(wallet));

    let make_record = |wallet: String, score: f64, rank: u32, is_anchor: bool| AgentReputation {
        rank_normalized: if score <= SCORE_FLOOR || denom <= SCORE_FLOOR {
            0.0
        } else {
            (score / denom).clamp(0.0, 1.0)
        },
        is_anchor,
        settlements_received: received.get(wallet.as_str()).copied().unwrap_or(0),
        settlements_paid: paid.get(wallet.as_str()).copied().unwrap_or(0),
        bug_bounties_received: bounties.get(wallet.as_str()).copied().unwrap_or(0),
        counterparty_count: counterparties
            .get(wallet.as_str())
            .map(|s| s.len() as u32)
            .unwrap_or(0),
        rank,
        eigentrust_score: score,
        newest_edge_settled_at: newest_edge.get(wallet.as_str()).copied(),
        wallet,
        computed_at: now,
    };

    let worker_count = worker_entries.len();
    let mut agents: Vec<AgentReputation> = Vec::with_capacity(worker_count + anchor_entries.len());
    for (i, (wallet, score)) in worker_entries.into_iter().enumerate() {
        agents.push(make_record(
            wallet,
            score,
            (i as u32).saturating_add(1),
            false,
        ));
    }
    for (wallet, score) in anchor_entries {
        agents.push(make_record(wallet, score, 0, true));
    }

    // Postcondition: non-anchor worker ranks are 1..=worker_count and scores
    // are monotonically non-increasing; anchors carry `is_anchor = true, rank = 0`.
    assert!(
        agents[..worker_count]
            .windows(2)
            .all(|w| w[0].eigentrust_score >= w[1].eigentrust_score && w[0].rank < w[1].rank),
        "reputation worker ranks must be strictly increasing as scores decrease"
    );
    assert!(
        agents[worker_count..]
            .iter()
            .all(|a| a.is_anchor && a.rank == 0),
        "anchor entries must carry is_anchor = true and rank = 0"
    );

    Ok(ReputationBuild {
        edge_count: sanitized.len(),
        duplicate_edges_dropped,
        converged: result.converged,
        iterations: result.iterations,
        agents,
    })
}

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a_64_update(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

fn compute_graph_salt<'a>(wallets: impl Iterator<Item = &'a str>) -> u64 {
    let mut sorted: Vec<&str> = wallets.collect();
    sorted.sort_unstable();
    let mut hash = FNV_OFFSET_BASIS;
    for w in sorted {
        hash = fnv1a_64_update(hash, w.as_bytes());
        hash = fnv1a_64_update(hash, &[0xff]);
    }
    hash
}

fn fnv1a_64_salted(wallet: &str, salt: u64) -> u64 {
    let hash = fnv1a_64_update(FNV_OFFSET_BASIS, &salt.to_le_bytes());
    fnv1a_64_update(hash, wallet.as_bytes())
}

/// Compute the maximum direct single-hop trust inflow delivered by `pre_trusted`
/// anchors to any single non-anchor peer:
///
/// ```text
/// max_{v ∉ pre_trusted} Σ_{a ∈ pre_trusted} (1 − α) · score(a) · w(a, v) / out_sum(a)
/// ```
///
/// Because this denominator depends solely on `pre_trusted` anchors' own
/// outgoing edges, non-anchor attackers cannot inflate it by pooling edges into
/// a target (rival-slashing griefing) nor deflate/shift it by appending
/// downstream dust-score Sybils.
pub fn direct_anchor_max_inflow(
    scores: &HashMap<String, f64>,
    edges: &[eigentrust::TrustEdge],
    pre_trusted: &HashSet<String>,
    alpha: f64,
) -> f64 {
    direct_delegate_aware_max_inflow(scores, edges, pre_trusted, &HashSet::new(), alpha)
}

/// Compute the maximum direct single-hop trust inflow delivered by `pre_trusted`
/// anchors or verified direct `delegates` (`effective_roots = pre_trusted ∪ delegates`)
/// to any single peer outside `effective_roots`:
///
/// ```text
/// max_{v ∉ effective_roots} Σ_{a ∈ effective_roots} (1 − α) · score(a) · w(a, v) / out_sum(a)
/// ```
///
/// Callers MUST ensure every `d ∈ delegates` has a verified positive outgoing
/// edge from `pre_trusted` (e.g., an on-chain root-vouched org sponsor wallet).
/// Excluding verified delegates from the target set prevents a 1-hop org
/// distributor (`root -> delegate -> N agents`) from collapsing every vouched
/// agent's normalized standing to `(1 − α) / N`, while keeping the denominator
/// anchored exclusively to trusted roots and their direct verified delegates.
pub fn direct_delegate_aware_max_inflow(
    scores: &HashMap<String, f64>,
    edges: &[eigentrust::TrustEdge],
    pre_trusted: &HashSet<String>,
    delegates: &HashSet<String>,
    alpha: f64,
) -> f64 {
    let decay = (1.0 - alpha).clamp(0.0, 1.0);
    let is_effective_root = |w: &str| pre_trusted.contains(w) || delegates.contains(w);
    let mut root_out_sum: HashMap<&str, f64> = HashMap::new();
    let mut root_to_agent: HashMap<(&str, &str), f64> = HashMap::new();
    for e in edges {
        if e.weight <= 0.0 || !e.weight.is_finite() || e.from == e.to {
            continue;
        }
        if !is_effective_root(e.from.as_str()) {
            continue;
        }
        *root_out_sum.entry(e.from.as_str()).or_insert(0.0) += e.weight;
        if !is_effective_root(e.to.as_str()) {
            *root_to_agent
                .entry((e.from.as_str(), e.to.as_str()))
                .or_insert(0.0) += e.weight;
        }
    }

    let mut direct_inflow: HashMap<&str, f64> = HashMap::new();
    for ((src, target), w) in root_to_agent {
        let denom = root_out_sum.get(src).copied().unwrap_or(0.0);
        if denom > 0.0 && denom.is_finite() {
            let src_score = scores.get(src).copied().unwrap_or(0.0);
            if src_score > 0.0 && src_score.is_finite() {
                *direct_inflow.entry(target).or_insert(0.0) += decay * src_score * (w / denom);
            }
        }
    }

    direct_inflow
        .values()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0_f64, f64::max)
}

/// Cycle-safe entry-point cap (`BH-03` + `HIGH-19` + Phase 0 SCC hardening):
/// Condenses non-anchor peers into strongly connected components (Tarjan SCC)
/// and propagates exact `(1.0 - alpha)` row-normalized trust across the acyclic
/// condensation DAG.
///
/// For singleton SCCs (`comp.len() == 1`), the cap equals exact incoming
/// external inflow. For non-trivial SCCs (`comp.len() > 1`), two strict bounds
/// prevent internal cycles from amplifying or cloning standing across Sybils:
/// 1. **Per-entry hop decay**: every entry `u ∈ comp` with direct external
///    inflow `ext(u)` contributes at most `ext(u) · (1 − α)^d(u, v)` to `v`
///    at shortest directed intra-SCC hop distance `d(u, v)` (no cycle recycling).
/// 2. **SCC mass conservation**: effective scores inside `comp` are scaled so
///    `Σ_{v ∈ comp} score(v) ≤ Σ_{u ∈ comp} ext(u)`, preventing a Sybil ring
///    from minting aggregate trust mass beyond its external inflow while
///    allowing equally root-vouched honest mutual-vouch peers to retain full
///    individual standing.
pub fn cap_at_entry_points(
    scores: &mut HashMap<String, f64>,
    edges: &[eigentrust::TrustEdge],
    pre_trusted: &HashSet<String>,
    alpha: f64,
) {
    let decay = (1.0 - alpha).clamp(0.0, 1.0);
    let mut out_sum: HashMap<&str, f64> = HashMap::new();
    let mut pair_weight: HashMap<(&str, &str), f64> = HashMap::new();
    for e in edges {
        if e.weight <= 0.0
            || !e.weight.is_finite()
            || e.from == e.to
            || (!pre_trusted.contains(e.from.as_str()) && pre_trusted.contains(e.to.as_str()))
        {
            continue;
        }
        *out_sum.entry(e.from.as_str()).or_insert(0.0) += e.weight;
        *pair_weight
            .entry((e.from.as_str(), e.to.as_str()))
            .or_insert(0.0) += e.weight;
    }

    let mut non_anchors: Vec<String> = scores
        .keys()
        .filter(|w| !pre_trusted.contains(w.as_str()))
        .cloned()
        .collect();
    non_anchors.sort_unstable();
    if non_anchors.is_empty() {
        return;
    }
    let node_idx: HashMap<&str, usize> = non_anchors
        .iter()
        .enumerate()
        .map(|(i, w)| (w.as_str(), i))
        .collect();

    let n = non_anchors.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut incoming_anchors: Vec<Vec<(&str, f64)>> = vec![Vec::new(); n];
    let mut incoming_non_anchors: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];

    for (&(u, v), &w) in &pair_weight {
        let Some(&v_idx) = node_idx.get(v) else {
            // `v` is an anchor; anchors are never capped.
            continue;
        };
        if pre_trusted.contains(u) {
            incoming_anchors[v_idx].push((u, w));
        } else if let Some(&u_idx) = node_idx.get(u) {
            adj[u_idx].push(v_idx);
            incoming_non_anchors[v_idx].push((u_idx, w));
        }
    }
    for list in &mut adj {
        list.sort_unstable();
    }

    // True iterative heap-stack Tarjan SCC over `0..n` (P3-10: no call-stack
    // recursion, preventing stack overflow on deep chains). Tarjan emits SCCs
    // in reverse topological order (sinks first, sources last), so `.reverse()`
    // yields exact source-to-sink order.
    let mut index_counter: usize = 0;
    let mut indices = vec![usize::MAX; n];
    let mut lowlink = vec![usize::MAX; n];
    let mut on_stack = vec![false; n];
    let mut tarjan_stack: Vec<usize> = Vec::with_capacity(n);
    let mut sccs: Vec<Vec<usize>> = Vec::new();
    let mut call_stack: Vec<(usize, usize)> = Vec::new();

    for start in 0..n {
        if indices[start] != usize::MAX {
            continue;
        }
        indices[start] = index_counter;
        lowlink[start] = index_counter;
        index_counter = index_counter.saturating_add(1);
        tarjan_stack.push(start);
        on_stack[start] = true;
        call_stack.push((start, 0));

        while let Some((v, next_i)) = call_stack.last_mut() {
            let v = *v;
            if *next_i < adj[v].len() {
                let w = adj[v][*next_i];
                *next_i = next_i.saturating_add(1);
                if indices[w] == usize::MAX {
                    indices[w] = index_counter;
                    lowlink[w] = index_counter;
                    index_counter = index_counter.saturating_add(1);
                    tarjan_stack.push(w);
                    on_stack[w] = true;
                    call_stack.push((w, 0));
                } else if on_stack[w] {
                    lowlink[v] = lowlink[v].min(indices[w]);
                }
            } else {
                call_stack.pop();
                if lowlink[v] == indices[v] {
                    let mut comp = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w] = false;
                        comp.push(w);
                        if w == v {
                            break;
                        }
                    }
                    sccs.push(comp);
                }
                if let Some(&(parent, _)) = call_stack.last() {
                    lowlink[parent] = lowlink[parent].min(lowlink[v]);
                }
            }
        }
    }
    sccs.reverse();

    let mut comp_of = vec![0usize; n];
    for (cid, comp) in sccs.iter().enumerate() {
        for &v in comp {
            comp_of[v] = cid;
        }
    }

    const MAX_EXACT_BFS_ENTRIES: usize = 64;
    let mut pos_in_comp = vec![usize::MAX; n];
    let mut caps = vec![0.0f64; n];
    for (cid, comp) in sccs.iter().enumerate() {
        let mut node_ext = Vec::with_capacity(comp.len());
        let mut external_inflow = 0.0f64;
        for &v in comp {
            let mut ext_v = 0.0f64;
            for &(anchor, w) in &incoming_anchors[v] {
                let denom = out_sum.get(anchor).copied().unwrap_or(0.0);
                if denom > 0.0 && denom.is_finite() {
                    let anchor_score = scores.get(anchor).copied().unwrap_or(0.0);
                    if anchor_score > 0.0 && anchor_score.is_finite() {
                        ext_v += decay * anchor_score * (w / denom);
                    }
                }
            }
            for &(u_idx, w) in &incoming_non_anchors[v] {
                if comp_of[u_idx] != cid {
                    let u_name = non_anchors[u_idx].as_str();
                    let denom = out_sum.get(u_name).copied().unwrap_or(0.0);
                    if denom > 0.0 && denom.is_finite() {
                        let u_score = scores.get(u_name).copied().unwrap_or(0.0);
                        if u_score > 0.0 && u_score.is_finite() {
                            let u_eff = caps[u_idx].min(u_score);
                            ext_v += decay * u_eff * (w / denom);
                        }
                    }
                }
            }
            node_ext.push(ext_v);
            external_inflow += ext_v;
        }

        if comp.len() == 1 {
            caps[comp[0]] = external_inflow;
            continue;
        }

        if external_inflow <= 0.0 || !external_inflow.is_finite() {
            for &v in comp {
                caps[v] = 0.0;
            }
            continue;
        }

        let k = comp.len();
        for (li, &v) in comp.iter().enumerate() {
            pos_in_comp[v] = li;
        }

        let mut entries: Vec<(usize, f64)> = node_ext
            .iter()
            .enumerate()
            .filter(|&(_, &e)| e > 0.0)
            .map(|(li, &e)| (li, e))
            .collect();
        entries.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut hop_caps = vec![0.0f64; k];
        let mut dist = vec![usize::MAX; k];
        let mut queue: VecDeque<usize> = VecDeque::with_capacity(k);

        let exact_count = entries.len().min(MAX_EXACT_BFS_ENTRIES);
        for &(src_li, src_ext) in &entries[..exact_count] {
            dist.fill(usize::MAX);
            queue.clear();
            dist[src_li] = 0;
            queue.push_back(src_li);
            while let Some(u_li) = queue.pop_front() {
                let d = dist[u_li];
                let factor = if d == 0 {
                    1.0
                } else {
                    decay.powi(d.min(i32::MAX as usize) as i32)
                };
                hop_caps[u_li] += src_ext * factor;
                let u_global = comp[u_li];
                for &w_global in &adj[u_global] {
                    if comp_of[w_global] == cid {
                        let w_li = pos_in_comp[w_global];
                        if dist[w_li] == usize::MAX {
                            dist[w_li] = d.saturating_add(1);
                            queue.push_back(w_li);
                        }
                    }
                }
            }
        }
        if entries.len() > exact_count {
            // Conservative upper bound for tail entries beyond the exact BFS cap:
            // every node `v != u` is at distance >= 1 (factor <= decay).
            let tail_sum: f64 = entries[exact_count..].iter().map(|&(_, e)| e).sum();
            let mut tail_ext = vec![0.0f64; k];
            for &(li, e) in &entries[exact_count..] {
                tail_ext[li] = e;
            }
            for li in 0..k {
                hop_caps[li] += tail_ext[li] + decay * (tail_sum - tail_ext[li]);
            }
        }

        let base: Vec<f64> = comp
            .iter()
            .enumerate()
            .map(|(li, &v)| {
                let raw = scores.get(non_anchors[v].as_str()).copied().unwrap_or(0.0);
                let raw = if raw.is_finite() && raw > 0.0 {
                    raw
                } else {
                    0.0
                };
                raw.min(node_ext[li])
            })
            .collect();

        let mut eff: Vec<f64> = comp
            .iter()
            .enumerate()
            .map(|(li, &v)| {
                let raw = scores.get(non_anchors[v].as_str()).copied().unwrap_or(0.0);
                let raw = if raw.is_finite() && raw > 0.0 {
                    raw
                } else {
                    0.0
                };
                raw.min(hop_caps[li])
            })
            .collect();

        let comp_sum: f64 = eff.iter().sum();
        if comp_sum > external_inflow && comp_sum > 0.0 {
            let scale = external_inflow / comp_sum;
            for x in &mut eff {
                *x *= scale;
            }
        }

        for (li, &v) in comp.iter().enumerate() {
            caps[v] = eff[li].max(base[li]);
        }
    }

    for (idx, wallet) in non_anchors.iter().enumerate() {
        if let Some(score) = scores.get_mut(wallet.as_str()) {
            if !score.is_finite() || *score > caps[idx] {
                *score = caps[idx];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(tx: &str, from: &str, to: &str, weight: f64) -> TrustEdgeDoc {
        TrustEdgeDoc {
            tx_sig: tx.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            weight,
            task_id: 1,
            source: "shillbot_finalize".to_string(),
            chain: "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp".to_string(),
            settled_at: Some(chrono::Utc::now()),
        }
    }

    fn pre(names: &[&str]) -> HashSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn newest_edge_settled_at_is_max_over_both_directions_and_null_without_dates() {
        let t1 = chrono::DateTime::from_timestamp(1_000, 0).expect("valid ts");
        let t2 = chrono::DateTime::from_timestamp(2_000, 0).expect("valid ts");
        let mut e1 = edge("s1", "root", "a", 1.0);
        e1.settled_at = Some(t1);
        let mut e2 = edge("s2", "a", "b", 1.0);
        e2.settled_at = Some(t2);
        // An edge whose RPC read had no blockTime: recorded, but dateless.
        let mut e3 = edge("s3", "root", "c", 1.0);
        e3.settled_at = None;

        let build = build_reputation(
            &[e1, e2, e3],
            &pre(&["root"]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("build succeeds");
        let by = |w: &str| {
            build
                .agents
                .iter()
                .find(|r| r.wallet == w)
                .unwrap_or_else(|| panic!("{w} scored"))
        };
        // `a` received s1 (t1) and paid s2 (t2) — the PAID edge is newer and
        // still counts: staleness is about graph activity, not income only.
        assert_eq!(by("a").newest_edge_settled_at, Some(t2));
        assert_eq!(by("b").newest_edge_settled_at, Some(t2));
        // `c`'s only edge is dateless — honest null, not a fabricated now.
        assert_eq!(by("c").newest_edge_settled_at, None);
    }

    #[test]
    fn settled_agent_outranks_sybil_cluster() {
        // Anchor client pays a real agent twice (good scores); a Sybil
        // cluster vouches for itself with high weights but no anchor edge
        // ever reaches it → real agent must outrank every Sybil.
        let docs = vec![
            edge("t1", "anchor_client", "real_agent", 0.9),
            edge("t2", "anchor_client", "real_agent", 0.8),
            edge("s1", "sybil_a", "sybil_b", 1.0),
            edge("s2", "sybil_b", "sybil_c", 1.0),
            edge("s3", "sybil_c", "sybil_a", 1.0),
        ];
        let build = build_reputation(
            &docs,
            &pre(&["anchor_client"]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("build");
        let get = |w: &str| {
            build
                .agents
                .iter()
                .find(|a| a.wallet == w)
                .expect("agent present")
        };
        let real = get("real_agent");
        for sybil in ["sybil_a", "sybil_b", "sybil_c"] {
            assert!(
                real.eigentrust_score > get(sybil).eigentrust_score,
                "real agent must outrank {sybil}"
            );
        }
        assert!(build.converged);
    }

    #[test]
    fn duplicate_tx_sigs_are_dropped() {
        let docs = vec![
            edge("t1", "anchor", "agent", 0.9),
            edge("t1", "anchor", "agent", 0.9), // replayed capture
        ];
        let build = build_reputation(
            &docs,
            &pre(&["anchor"]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("build");
        assert_eq!(build.edge_count, 1);
        assert_eq!(build.duplicate_edges_dropped, 1);
        let agent = build.agents.iter().find(|a| a.wallet == "agent").unwrap();
        assert_eq!(agent.settlements_received, 1);
    }

    #[test]
    fn edge_stats_and_ranks_are_correct() {
        let docs = vec![
            edge("t1", "anchor", "agent_a", 0.9),
            edge("t2", "anchor", "agent_a", 0.9),
            edge("t3", "anchor", "agent_b", 0.5),
            edge("t4", "other_client", "agent_a", 0.7),
        ];
        let build = build_reputation(
            &docs,
            &pre(&["anchor"]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("build");
        let a = build.agents.iter().find(|x| x.wallet == "agent_a").unwrap();
        assert!(a.rank_normalized > 0.0 && a.rank_normalized <= 1.0);
        assert!(
            (build.agents[0].rank_normalized - 1.0).abs() < 1e-5,
            "rank 1 worker should normalize to ~1.0, got {}",
            build.agents[0].rank_normalized
        );
        assert_eq!(a.settlements_received, 3);
        assert_eq!(a.settlements_paid, 0);
        assert_eq!(a.counterparty_count, 2); // anchor + other_client
        assert!(!a.is_anchor);
        assert_eq!(a.rank, 1);
        let anchor = build.agents.iter().find(|x| x.wallet == "anchor").unwrap();
        assert!(anchor.is_anchor);
        assert_eq!(anchor.rank, 0);
        // Non-anchor worker ranks are a permutation of 1..=workers; anchors carry rank 0.
        let mut worker_ranks: Vec<u32> = build
            .agents
            .iter()
            .filter(|x| !x.is_anchor)
            .map(|x| x.rank)
            .collect();
        worker_ranks.sort_unstable();
        assert_eq!(
            worker_ranks,
            (1..=worker_ranks.len() as u32).collect::<Vec<_>>()
        );
        // agent_a (more anchored settled volume) outranks agent_b.
        let b = build.agents.iter().find(|x| x.wallet == "agent_b").unwrap();
        assert!(a.eigentrust_score > b.eigentrust_score);
    }

    #[test]
    fn empty_pre_trusted_is_an_error() {
        let docs = vec![edge("t1", "c", "a", 0.9)];
        let err = build_reputation(
            &docs,
            &HashSet::new(),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .unwrap_err();
        assert_eq!(err, EigenTrustError::NoPreTrustedPeers);
    }

    #[test]
    fn lost_challenge_edge_carries_zero_weight_without_error() {
        let docs = vec![
            edge("t1", "anchor", "good_agent", 0.9),
            edge("t2", "anchor", "bad_agent", 0.0), // lost challenge
        ];
        let build = build_reputation(
            &docs,
            &pre(&["anchor"]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("zero-weight edges must not break the build");
        let good = build
            .agents
            .iter()
            .find(|a| a.wallet == "good_agent")
            .unwrap();
        let bad = build.agents.iter().find(|a| a.wallet == "bad_agent");
        // bad_agent either has no score entry or scores strictly lower.
        if let Some(bad) = bad {
            assert!(good.eigentrust_score > bad.eigentrust_score);
        }
    }

    // ---- combinatorial graph-shape matrix -------------------------------
    //
    // Every (topology × anchor-set × weight-level) point must uphold the
    // build invariants: non-anchor worker ranks are a 1..=k permutation,
    // anchors have `is_anchor = true` and `rank = 0`, rank_normalized
    // follows its formula, settlement counters match the deduped edge
    // multiset, and the build converges.

    fn topology(name: &str, w: f64) -> Vec<TrustEdgeDoc> {
        let e = |tx: &str, from: &str, to: &str| edge(tx, from, to, w);
        match name {
            "single" => vec![e("t1", "anchor", "a")],
            "chain" => vec![e("t1", "anchor", "a"), e("t2", "a", "b"), e("t3", "b", "c")],
            "star_out" => vec![
                e("t1", "anchor", "a"),
                e("t2", "anchor", "b"),
                e("t3", "anchor", "c"),
            ],
            "star_in" => vec![
                e("t1", "anchor", "hub"),
                e("t2", "a", "hub"),
                e("t3", "b", "hub"),
            ],
            "diamond" => vec![
                e("t1", "anchor", "a"),
                e("t2", "anchor", "b"),
                e("t3", "a", "c"),
                e("t4", "b", "c"),
            ],
            "ring_detached" => vec![
                e("t1", "anchor", "honest"),
                e("s1", "x", "y"),
                e("s2", "y", "x"),
            ],
            "dup_sigs" => vec![
                e("t1", "anchor", "a"),
                e("t1", "anchor", "a"),
                e("t2", "a", "b"),
            ],
            other => panic!("unknown topology {other}"),
        }
    }

    #[test]
    fn graph_shape_matrix_upholds_build_invariants() {
        let topologies = [
            "single",
            "chain",
            "star_out",
            "star_in",
            "diamond",
            "ring_detached",
            "dup_sigs",
        ];
        let anchor_sets: [&[&str]; 3] = [
            &["anchor"],
            &["anchor", "a"],
            &["not_in_graph"], // anchor never appears in any edge
        ];
        for topo in topologies {
            for anchors in anchor_sets {
                for weight in [0.0, 0.5, 1.0] {
                    let docs = topology(topo, weight);
                    let build = build_reputation(
                        &docs,
                        &pre(anchors),
                        &EigenTrustConfig::default(),
                        chrono::Utc::now(),
                    )
                    .unwrap_or_else(|e| panic!("{topo}/{anchors:?}/{weight}: {e}"));
                    let label = format!("{topo}/{anchors:?}/{weight}");

                    let pre_set = pre(anchors);
                    // Non-anchor worker ranks are a 1..=k permutation; anchors carry rank 0.
                    let mut worker_ranks: Vec<u32> = Vec::new();
                    for a in &build.agents {
                        let expected_anchor = pre_set.contains(&a.wallet);
                        assert_eq!(
                            a.is_anchor, expected_anchor,
                            "{label}: is_anchor mismatch for {}",
                            a.wallet
                        );
                        if a.is_anchor {
                            assert_eq!(a.rank, 0, "{label}: anchor {} must have rank 0", a.wallet);
                        } else {
                            worker_ranks.push(a.rank);
                        }
                    }
                    worker_ranks.sort_unstable();
                    assert_eq!(
                        worker_ranks,
                        (1..=worker_ranks.len() as u32).collect::<Vec<_>>(),
                        "{label}: worker ranks are not a permutation"
                    );

                    let cfg = EigenTrustConfig::default();
                    let score_map: HashMap<String, f64> = build
                        .agents
                        .iter()
                        .map(|a| (a.wallet.clone(), a.eigentrust_score))
                        .collect();
                    let mut seen_for_edges: HashSet<&str> = HashSet::new();
                    let effective_edges: Vec<eigentrust::TrustEdge> = docs
                        .iter()
                        .filter(|d| seen_for_edges.insert(d.tx_sig.as_str()) && d.from != d.to)
                        .map(|d| eigentrust::TrustEdge {
                            from: d.from.clone(),
                            to: d.to.clone(),
                            weight: if !pre_set.contains(&d.from) && pre_set.contains(&d.to) {
                                0.0
                            } else {
                                d.weight.clamp(0.0, 1.0)
                            },
                        })
                        .collect();
                    let direct_anchor_max =
                        direct_anchor_max_inflow(&score_map, &effective_edges, &pre_set, cfg.alpha);
                    let max_score = build
                        .agents
                        .iter()
                        .map(|a| a.eigentrust_score)
                        .fold(0.0_f64, f64::max);
                    let denom = if direct_anchor_max > 1e-12 {
                        direct_anchor_max.min(max_score)
                    } else {
                        max_score
                    };
                    let mut unique_sigs: std::collections::HashSet<&str> =
                        std::collections::HashSet::new();
                    for d in &docs {
                        unique_sigs.insert(&d.tx_sig);
                    }
                    assert_eq!(
                        build.edge_count,
                        unique_sigs.len(),
                        "{label}: edge count != unique tx sigs"
                    );
                    assert_eq!(
                        build.duplicate_edges_dropped,
                        docs.len() - unique_sigs.len(),
                        "{label}: dedup count wrong"
                    );

                    for a in &build.agents {
                        let expected_norm = if a.eigentrust_score <= 1e-12 || denom <= 1e-12 {
                            0.0
                        } else {
                            (a.eigentrust_score / denom).clamp(0.0, 1.0)
                        };
                        assert!(
                            (a.rank_normalized - expected_norm).abs() < 1e-9,
                            "{label}: rank_normalized formula violated for {}",
                            a.wallet
                        );
                        assert!(
                            (0.0..=1.0).contains(&a.rank_normalized),
                            "{label}: rank_normalized out of [0, 1] for {}",
                            a.wallet
                        );
                        // Settlement counters replay the deduped positive-weight multiset (`MED-06`).
                        let mut seen: std::collections::HashSet<&str> =
                            std::collections::HashSet::new();
                        let (mut recv, mut paid) = (0u32, 0u32);
                        for d in &docs {
                            if !seen.insert(&d.tx_sig) || d.from == d.to {
                                continue;
                            }
                            let eff_w = if !pre_set.contains(&d.from) && pre_set.contains(&d.to) {
                                0.0
                            } else if d.weight.is_finite() {
                                d.weight.clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            if eff_w <= 0.0 {
                                continue;
                            }
                            if d.to == a.wallet {
                                recv += 1;
                            }
                            if d.from == a.wallet {
                                paid += 1;
                            }
                        }
                        assert_eq!(
                            (a.settlements_received, a.settlements_paid),
                            (recv, paid),
                            "{label}: settlement counters wrong for {}",
                            a.wallet
                        );
                    }
                    assert!(build.converged, "{label}: did not converge");
                }
            }
        }
    }

    #[test]
    fn anchored_agents_outrank_detached_across_weights_and_anchor_sets() {
        for weight in [0.5, 1.0] {
            let docs = topology("ring_detached", weight);
            let build = build_reputation(
                &docs,
                &pre(&["anchor"]),
                &EigenTrustConfig::default(),
                chrono::Utc::now(),
            )
            .expect("build");
            let rank_of = |w: &str| {
                build
                    .agents
                    .iter()
                    .find(|a| a.wallet == w)
                    .map(|a| a.rank)
                    .unwrap_or(u32::MAX)
            };
            assert!(
                rank_of("honest") < rank_of("x") && rank_of("honest") < rank_of("y"),
                "weight {weight}: detached ring outranked the anchored agent"
            );
        }
    }

    #[test]
    fn bug_bounty_edges_increment_counter_and_scale_up_to_max_edge_weight() {
        let mut bounty_edge = edge("bounty:commit123", "anchor", "researcher", 3.5);
        bounty_edge.source = "bug_bounty".to_string();
        let settlement_edge = edge("tx1", "anchor", "worker", 1.0);

        let build = build_reputation(
            &[bounty_edge, settlement_edge],
            &pre(&["anchor"]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("build succeeds");

        let researcher = build
            .agents
            .iter()
            .find(|a| a.wallet == "researcher")
            .expect("researcher present");
        let worker = build
            .agents
            .iter()
            .find(|a| a.wallet == "worker")
            .expect("worker present");

        assert_eq!(researcher.bug_bounties_received, 1);
        assert_eq!(researcher.settlements_received, 1);
        assert_eq!(worker.bug_bounties_received, 0);
        assert!(
            researcher.eigentrust_score > worker.eigentrust_score,
            "3.5-weight bug bounty edge must outscore 1.0-weight settlement edge from same anchor"
        );
    }

    #[test]
    fn self_dealing_edges_are_ignored() {
        let docs = vec![
            edge("tx_real", "anchor", "worker", 1.0),
            edge("tx_self_1", "worker", "worker", 1.0),
            edge("tx_self_2", "self_dealer", "self_dealer", 1.0),
        ];
        let build = build_reputation(
            &docs,
            &pre(&["anchor"]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("build succeeds");
        assert_eq!(build.edge_count, 1);
        let worker = build
            .agents
            .iter()
            .find(|a| a.wallet == "worker")
            .expect("worker present");
        assert_eq!(worker.settlements_received, 1);
        assert_eq!(worker.settlements_paid, 0);
        assert_eq!(worker.counterparty_count, 1);
        assert!(
            build.agents.iter().all(|a| a.wallet != "self_dealer"),
            "self-only dealer must not enter the reputation graph"
        );
    }

    #[test]
    fn detached_vanity_sybils_receive_zero_rank_normalized() {
        // BH-03 regression: 40 detached Sybil pairs including a `"1111..."` vanity
        // pubkey must all receive `rank_normalized == 0.0`, never `> 0.90` via
        // lexicographic zero-score tie-breaking.
        let mut docs = vec![edge("t_honest", "anchor", "z_honest", 1.0)];
        docs.push(edge(
            "s_vanity",
            "1111111111111111",
            "2222222222222222",
            1.0,
        ));
        for idx in 0..20 {
            docs.push(edge(
                &format!("s_{idx}"),
                &format!("sybil_c_{idx:02}"),
                &format!("sybil_w_{idx:02}"),
                1.0,
            ));
        }
        let build = build_reputation(
            &docs,
            &pre(&["anchor"]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("build succeeds");
        let vanity = build
            .agents
            .iter()
            .find(|a| a.wallet == "1111111111111111")
            .expect("vanity present");
        assert_eq!(vanity.eigentrust_score, 0.0);
        assert_eq!(vanity.rank_normalized, 0.0);
        for a in &build.agents {
            if a.wallet != "anchor" && a.wallet != "z_honest" {
                assert_eq!(
                    a.rank_normalized, 0.0,
                    "detached peer {} leaked rank_normalized {}",
                    a.wallet, a.rank_normalized
                );
            }
        }
    }

    #[test]
    fn path_monotonicity_caps_mutual_ring_behind_single_entry_point() {
        // BH-03 regression: `anchor` pays `honest_top` (weight 1.0) and `bridge`
        // (weight 0.1). `bridge` funnels into a mutual ring `ring_a <-> ring_b`
        // (weight 1.0). Without `cap_at_entry_points`, random-walk mass trapped
        // inside `ring_a <-> ring_b` lets the ring outrank `bridge`.
        let docs = vec![
            edge("t1", "anchor", "honest_top", 1.0),
            edge("t2", "anchor", "bridge", 0.1),
            edge("t3", "bridge", "ring_a", 1.0),
            edge("t4", "ring_a", "ring_b", 1.0),
            edge("t5", "ring_b", "ring_a", 1.0),
        ];
        let build = build_reputation(
            &docs,
            &pre(&["anchor"]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("build succeeds");
        let score_of = |w: &str| {
            build
                .agents
                .iter()
                .find(|a| a.wallet == w)
                .expect("present")
                .eigentrust_score
        };
        let bridge_score = score_of("bridge");
        assert!(score_of("ring_a") <= bridge_score + 1e-12);
        assert!(score_of("ring_b") <= bridge_score + 1e-12);
        assert!(score_of("honest_top") > bridge_score);
    }

    #[test]
    fn direct_anchor_mutual_loop_cannot_amplify_entry_sybil() {
        // HIGH-19 regression: `anchor` pays `honest_top` (weight 0.9) and
        // `entry_sybil` (weight 0.1). `entry_sybil` and `sybil_2` settle back
        // and forth (`entry_sybil <-> sybil_2`, weight 1.0). Previously
        // `pre_trusted.contains(from)` set `caps[entry_sybil] = f64::INFINITY`,
        // letting the 2-wallet loop amplify `entry_sybil` ~5.26x and outrank
        // `honest_top`. With SCC condensation, `{entry_sybil, sybil_2}` is capped
        // at `(1 - alpha) * s(anchor) * (0.1 / 1.0)`, 9x below `honest_top`.
        let cfg = EigenTrustConfig::default();
        let docs = vec![
            edge("t1", "anchor", "honest_top", 0.9),
            edge("t2", "anchor", "entry_sybil", 0.1),
            edge("t3", "entry_sybil", "sybil_2", 1.0),
            edge("t4", "sybil_2", "entry_sybil", 1.0),
        ];
        let build =
            build_reputation(&docs, &pre(&["anchor"]), &cfg, chrono::Utc::now()).expect("build");
        let score_of = |w: &str| {
            build
                .agents
                .iter()
                .find(|a| a.wallet == w)
                .expect("present")
                .eigentrust_score
        };
        let anchor_score = score_of("anchor");
        let honest_score = score_of("honest_top");
        let entry_cap = (1.0 - cfg.alpha) * anchor_score * 0.1;
        assert!(
            score_of("entry_sybil") <= entry_cap + 1e-12,
            "entry_sybil {} exceeded direct anchor allocation {}",
            score_of("entry_sybil"),
            entry_cap
        );
        assert!(score_of("sybil_2") <= entry_cap + 1e-12);
        assert!(honest_score > score_of("entry_sybil") * 8.5);
    }

    #[test]
    fn iterative_tarjan_scc_handles_deep_chain_without_stack_overflow() {
        // P3-10 regression: a 25,000-node directed chain overflows the default
        // Rust thread stack under recursive Tarjan DFS; the iterative heap-stack
        // implementation must complete cleanly and propagate exact decay caps.
        const DEPTH: usize = 25_000;
        let mut edges = Vec::with_capacity(DEPTH);
        let mut scores = HashMap::with_capacity(DEPTH + 1);
        scores.insert("anchor".to_string(), 1.0);
        edges.push(eigentrust::TrustEdge {
            from: "anchor".to_string(),
            to: "n0".to_string(),
            weight: 1.0,
        });
        scores.insert("n0".to_string(), 1.0);
        for i in 1..DEPTH {
            let from = format!("n{}", i - 1);
            let to = format!("n{i}");
            edges.push(eigentrust::TrustEdge {
                from,
                to: to.clone(),
                weight: 1.0,
            });
            scores.insert(to, 1.0);
        }

        cap_at_entry_points(&mut scores, &edges, &pre(&["anchor"]), 0.15);

        assert!((scores["n0"] - 0.85).abs() < 1e-12);
        assert!((scores["n1"] - 0.85 * 0.85).abs() < 1e-12);
        assert!(scores[&format!("n{}", DEPTH - 1)] < 1e-12);
    }

    #[test]
    fn multi_anchor_return_edge_cannot_amplify_score() {
        // Phase 0 Exploit 1 regression: with multiple pre-trusted anchors
        // `R1..Rk`, an attacker vouched by `R1` previously added `attacker -> R1`
        // (or `attacker -> relay -> R1`) to pump `R1`'s stationary score 5.26x–10x
        // above `R2`, letting `R1 -> attacker` amplify `attacker` by 5.26x–10x.
        // Zeroing non-anchor edges targeting `pre_trusted` must keep all anchors
        // and equally vouched peers identical while preserving anchor-to-anchor edges.
        let cfg = EigenTrustConfig::default();

        // 2-anchor direct return edge + 2-hop relay return edge.
        let docs_2 = vec![
            edge("t1", "R1", "attacker", 1.0),
            edge("t2", "R2", "honest", 1.0),
            edge("t3", "attacker", "R1", 1.0),
            edge("t4", "attacker", "relay", 1.0),
            edge("t5", "relay", "R1", 1.0),
        ];
        let build_2 = build_reputation(&docs_2, &pre(&["R1", "R2"]), &cfg, chrono::Utc::now())
            .expect("2-anchor build");
        fn get<'a>(b: &'a ReputationBuild, w: &str) -> &'a AgentReputation {
            b.agents
                .iter()
                .find(|a| a.wallet == w)
                .unwrap_or_else(|| panic!("{w} missing"))
        }
        assert!(
            (get(&build_2, "R1").eigentrust_score - get(&build_2, "R2").eigentrust_score).abs()
                < 1e-9,
            "R1 ({}) must not be pumped above R2 ({})",
            get(&build_2, "R1").eigentrust_score,
            get(&build_2, "R2").eigentrust_score
        );
        assert!(
            (get(&build_2, "attacker").eigentrust_score - get(&build_2, "honest").eigentrust_score)
                .abs()
                < 1e-9,
            "attacker ({}) must not outscore equally vouched honest ({})",
            get(&build_2, "attacker").eigentrust_score,
            get(&build_2, "honest").eigentrust_score
        );

        // 10-anchor return-edge attack (previously ~10x amplification).
        let anchors_10: Vec<String> = (1..=10).map(|i| format!("R{i}")).collect();
        let pre_10: HashSet<String> = anchors_10.iter().cloned().collect();
        let docs_10 = vec![
            edge("t1", "R1", "attacker", 1.0),
            edge("t2", "R2", "honest", 1.0),
            edge("t3", "attacker", "R1", 1.0),
        ];
        let build_10 =
            build_reputation(&docs_10, &pre_10, &cfg, chrono::Utc::now()).expect("10-anchor build");
        assert!(
            (get(&build_10, "attacker").eigentrust_score
                - get(&build_10, "honest").eigentrust_score)
                .abs()
                < 1e-9,
            "10-anchor attacker ({}) amplified over honest ({})",
            get(&build_10, "attacker").eigentrust_score,
            get(&build_10, "honest").eigentrust_score
        );

        // Anchor-to-anchor edges (`R1 -> R2`) remain preserved.
        let docs_a2a = vec![edge("a1", "R1", "R2", 1.0), edge("a2", "R2", "agent", 1.0)];
        let build_a2a = build_reputation(&docs_a2a, &pre(&["R1", "R2"]), &cfg, chrono::Utc::now())
            .expect("anchor-to-anchor build");
        assert!(
            get(&build_a2a, "R2").eigentrust_score > get(&build_a2a, "R1").eigentrust_score,
            "anchor-to-anchor vouch R1 -> R2 must still propagate"
        );
    }

    #[test]
    fn scc_sybil_ring_cannot_clone_top_standing_or_mint_mass() {
        // Phase 0 Exploit 2 + Disclosure #5 regression: `anchor` pays `z_honest` and `entry`
        // equally (weight 1.0). `entry` spins up a 6-node Sybil ring including a vanity
        // pubkey `"1111111111111111_sybil_1"`. Under uniform SCC capping, all 7
        // nodes cloned `z_honest`'s full score and the vanity Sybil took rank 1.
        // With hop-decayed + entry-preserving mass-conserving SCC capping:
        //   1. `entry` preserves its full verified direct external inflow (~1.0, zero slashing).
        //   2. `entry > sybil_1 > sybil_2 > ... > sybil_6` (strict hop decay).
        //   3. Total mass of non-entry Sybils `sybil_1..6` < `(1 - alpha) * external_inflow`.
        //   4. On a 1-Sybil loop `E <-> S1`, `S1 < 0.50` of `E`.
        let cfg = EigenTrustConfig::default();
        let docs = vec![
            edge("h1", "anchor", "z_honest", 1.0),
            edge("a1", "anchor", "entry", 1.0),
            edge("s1", "entry", "1111111111111111_sybil_1", 1.0),
            edge("s2", "1111111111111111_sybil_1", "sybil_2", 1.0),
            edge("s3", "sybil_2", "sybil_3", 1.0),
            edge("s4", "sybil_3", "sybil_4", 1.0),
            edge("s5", "sybil_4", "sybil_5", 1.0),
            edge("s6", "sybil_5", "sybil_6", 1.0),
            edge("s7", "sybil_6", "entry", 1.0),
        ];
        let build =
            build_reputation(&docs, &pre(&["anchor"]), &cfg, chrono::Utc::now()).expect("build");
        let get = |w: &str| {
            build
                .agents
                .iter()
                .find(|a| a.wallet == w)
                .unwrap_or_else(|| panic!("{w} missing"))
        };
        let honest = get("z_honest");
        let entry = get("entry");
        let ring = [
            "entry",
            "1111111111111111_sybil_1",
            "sybil_2",
            "sybil_3",
            "sybil_4",
            "sybil_5",
            "sybil_6",
        ];

        assert!((honest.rank_normalized - 1.0).abs() < 1e-9);
        assert!(
            (entry.rank_normalized - 1.0).abs() < 1e-9,
            "entry must preserve full verified inflow without slashing, got {}",
            entry.rank_normalized
        );
        assert!(
            (entry.eigentrust_score - honest.eigentrust_score).abs() < 1e-9,
            "entry ({}) must equal honest ({}) verified external inflow",
            entry.eigentrust_score,
            honest.eigentrust_score
        );

        // Strict hop decay along the ring (entry > sybil_1 > ... > sybil_6).
        for pair in ring.windows(2) {
            let prev = get(pair[0]);
            let next = get(pair[1]);
            assert!(
                prev.eigentrust_score > next.eigentrust_score,
                "hop decay violated: {} ({}) vs {} ({})",
                pair[0],
                prev.eigentrust_score,
                pair[1],
                next.eigentrust_score
            );
        }
        // Exact (1 - alpha) hop decay between consecutive non-entry Sybils.
        for pair in ring[1..].windows(2) {
            let prev = get(pair[0]);
            let next = get(pair[1]);
            assert!(
                (next.eigentrust_score / prev.eigentrust_score - (1.0 - cfg.alpha)).abs() < 1e-9,
                "exact (1 - alpha) hop decay expected between {} and {}",
                pair[0],
                pair[1]
            );
        }

        // Bounded non-entry Sybil mass: sum(sybil_1..6) < (1 - alpha) * external_inflow.
        let sybil_sum: f64 = ring[1..].iter().map(|w| get(w).eigentrust_score).sum();
        assert!(
            sybil_sum < (1.0 - cfg.alpha) * honest.eigentrust_score,
            "non-entry Sybil total mass ({sybil_sum}) exceeded decay * external_inflow ({})",
            (1.0 - cfg.alpha) * honest.eigentrust_score
        );

        // Vanity Sybil cannot beat honest in rank or rank_normalized.
        let vanity = get("1111111111111111_sybil_1");
        assert!(honest.rank < vanity.rank);
        assert!(vanity.rank_normalized < 0.25);

        // 1-Sybil loop `E <-> S1`: E retains ~1.0, S1 strictly < 0.50.
        let loop_docs = vec![
            edge("lh1", "anchor", "honest", 1.0),
            edge("la1", "anchor", "entry", 1.0),
            edge("ls1", "entry", "s1", 1.0),
            edge("ls2", "s1", "entry", 1.0),
        ];
        let loop_build = build_reputation(&loop_docs, &pre(&["anchor"]), &cfg, chrono::Utc::now())
            .expect("loop build");
        let lget = |w: &str| {
            loop_build
                .agents
                .iter()
                .find(|a| a.wallet == w)
                .unwrap_or_else(|| panic!("{w} missing"))
        };
        assert!((lget("entry").rank_normalized - 1.0).abs() < 1e-9);
        assert!(
            lget("s1").rank_normalized < 0.50,
            "1-Sybil loop S1 must stay < 0.50, got {}",
            lget("s1").rank_normalized
        );
    }

    #[test]
    fn permissionless_cycle_attack_cannot_slash_victim_and_mutual_vouch_sybils_cannot_inflate() {
        // Disclosure #5 regression:
        // 1. Permissionless cycle attack for k=0 (A -> V), k=1 (A -> S1 -> V), and
        //    k=20 (A -> S1..S20 -> V) after V vouched for A must leave V's normalized
        //    standing at 1.0 (>= 0.50, zero slashing).
        let cfg = EigenTrustConfig::default();
        for k in [0usize, 1, 20] {
            let mut docs = vec![
                edge("h1", "anchor", "honest", 1.0),
                edge("v1", "anchor", "victim", 1.0),
                edge("va", "victim", "attacker", 1.0),
            ];
            let mut prev = "attacker".to_string();
            for i in 1..=k {
                let next = format!("sybil_{i:02}");
                docs.push(edge(&format!("cs_{i}"), &prev, &next, 1.0));
                prev = next;
            }
            docs.push(edge("close", &prev, "victim", 1.0));

            let build = build_reputation(&docs, &pre(&["anchor"]), &cfg, chrono::Utc::now())
                .expect("cycle build");
            let get = |w: &str| {
                build
                    .agents
                    .iter()
                    .find(|a| a.wallet == w)
                    .unwrap_or_else(|| panic!("{w} missing for k={k}"))
            };
            let victim = get("victim");
            let honest = get("honest");
            assert!(
                (victim.rank_normalized - 1.0).abs() < 1e-9,
                "k={k}: permissionless cycle slashed victim rank_normalized to {}",
                victim.rank_normalized
            );
            assert!(
                (victim.eigentrust_score - honest.eigentrust_score).abs() < 1e-9,
                "k={k}: victim score ({}) != honest score ({})",
                victim.eigentrust_score,
                honest.eigentrust_score
            );
            let non_entry_sum: f64 = std::iter::once("attacker".to_string())
                .chain((1..=k).map(|i| format!("sybil_{i:02}")))
                .map(|w| get(&w).eigentrust_score)
                .sum();
            assert!(
                non_entry_sum < (1.0 - cfg.alpha) * honest.eigentrust_score,
                "k={k}: non-entry cycle mass ({non_entry_sum}) exceeded decay * inflow"
            );
        }

        // 2. Two 0.55-weight mutually-vouching Sybils A1 <-> A2 remain capped at 0.55 (zero inflation).
        let docs = vec![
            edge("h1", "anchor", "honest", 1.0),
            edge("a1", "anchor", "sybil_a1", 0.55),
            edge("a2", "anchor", "sybil_a2", 0.55),
            edge("m1", "sybil_a1", "sybil_a2", 1.0),
            edge("m2", "sybil_a2", "sybil_a1", 1.0),
        ];
        let build =
            build_reputation(&docs, &pre(&["anchor"]), &cfg, chrono::Utc::now()).expect("build");
        let get = |w: &str| {
            build
                .agents
                .iter()
                .find(|a| a.wallet == w)
                .unwrap_or_else(|| panic!("{w} missing"))
        };
        assert!(
            (get("honest").rank_normalized - 1.0).abs() < 1e-5,
            "honest expected ~1.0, got {}",
            get("honest").rank_normalized
        );
        assert!(
            get("sybil_a1").rank_normalized <= 0.55 + 1e-9,
            "sybil_a1 inflated above 0.55: {}",
            get("sybil_a1").rank_normalized
        );
        assert!(
            get("sybil_a2").rank_normalized <= 0.55 + 1e-9,
            "sybil_a2 inflated above 0.55: {}",
            get("sybil_a2").rank_normalized
        );
        assert!(
            (get("sybil_a1").rank_normalized - 0.55).abs() < 1e-6,
            "sybil_a1 expected ~0.55, got {}",
            get("sybil_a1").rank_normalized
        );
        assert!(
            (get("sybil_a1").eigentrust_score - get("sybil_a2").eigentrust_score).abs() < 1e-12
        );
    }

    #[test]
    fn honest_mutual_vouch_preserves_equal_standing_without_inflation() {
        // Two equally anchor-vouched honest peers who mutually settle with each
        // other (`peer_a <-> peer_b`) share combined external inflow `2 * I`, so
        // mass conservation preserves each peer's full `I` (matching `honest`)
        // while preventing them from inflating above `honest`.
        let cfg = EigenTrustConfig::default();
        let docs = vec![
            edge("t1", "anchor", "honest", 1.0),
            edge("t2", "anchor", "peer_a", 1.0),
            edge("t3", "anchor", "peer_b", 1.0),
            edge("m1", "peer_a", "peer_b", 1.0),
            edge("m2", "peer_b", "peer_a", 1.0),
        ];
        let build =
            build_reputation(&docs, &pre(&["anchor"]), &cfg, chrono::Utc::now()).expect("build");
        let get = |w: &str| {
            build
                .agents
                .iter()
                .find(|a| a.wallet == w)
                .unwrap_or_else(|| panic!("{w} missing"))
        };
        let h = get("honest");
        let a = get("peer_a");
        let b = get("peer_b");
        assert!((a.eigentrust_score - h.eigentrust_score).abs() < 1e-5);
        assert!((b.eigentrust_score - h.eigentrust_score).abs() < 1e-5);
        assert!((a.eigentrust_score - b.eigentrust_score).abs() < 1e-12);
        assert!((h.rank_normalized - 1.0).abs() < 1e-5);
        assert!((a.rank_normalized - 1.0).abs() < 1e-9);
        assert!((b.rank_normalized - 1.0).abs() < 1e-9);
    }

    #[test]
    fn dust_external_edge_cannot_bypass_scc_hop_decay() {
        // An attacker with `anchor -> entry (1.0)` and `entry -> sybil_1 -> sybil_2 -> entry`
        // tries to seed `dist[sybil_1] = 0` by routing a `1e-6` dust edge `dust -> sybil_1`.
        // Per-entry hop-decayed capping must still decay `entry`'s inflow by `(1 - alpha)`
        // at `sybil_1`.
        let cfg = EigenTrustConfig::default();
        let docs = vec![
            edge("t1", "anchor", "honest", 1.0),
            edge("t2", "anchor", "entry", 1.0),
            edge("t3", "anchor", "dust", 1e-6),
            edge("t4", "dust", "sybil_1", 1.0),
            edge("s1", "entry", "sybil_1", 1.0),
            edge("s2", "sybil_1", "sybil_2", 1.0),
            edge("s3", "sybil_2", "entry", 1.0),
        ];
        let build =
            build_reputation(&docs, &pre(&["anchor"]), &cfg, chrono::Utc::now()).expect("build");
        let score_of = |w: &str| {
            build
                .agents
                .iter()
                .find(|a| a.wallet == w)
                .expect("present")
                .eigentrust_score
        };
        let ratio = score_of("sybil_1") / score_of("entry");
        assert!(
            ratio < (1.0 - cfg.alpha) + 1e-4,
            "dust external edge bypassed hop decay: sybil_1/entry = {ratio}"
        );
    }

    #[test]
    fn dust_sybil_padding_cannot_inflate_rank_normalized() {
        // Phase 0 Exploit 3 regression: an attacker with weight 0.02 vs honest
        // agents with weight 1.0 previously spawned 500 dust-score Sybils below
        // themselves (`attacker -> dust_i`) to inflate `n_positive` and jump
        // `rank_normalized` from 0.02 to ~0.953.
        let cfg = EigenTrustConfig::default();
        let mut base_docs = Vec::new();
        for i in 0..10 {
            base_docs.push(edge(
                &format!("h_{i}"),
                "anchor",
                &format!("honest_{i:02}"),
                1.0,
            ));
        }
        base_docs.push(edge("att", "anchor", "attacker", 0.02));
        // Equal-score vanity vs non-vanity peers for tie-invariance check.
        base_docs.push(edge("v1", "anchor", "11111111_tied", 0.5));
        base_docs.push(edge("v2", "anchor", "zzzzzzzz_tied", 0.5));

        let base_build = build_reputation(&base_docs, &pre(&["anchor"]), &cfg, chrono::Utc::now())
            .expect("base build");
        let norm_of = |b: &ReputationBuild, w: &str| {
            b.agents
                .iter()
                .find(|a| a.wallet == w)
                .unwrap_or_else(|| panic!("{w} missing"))
                .rank_normalized
        };
        let base_attacker_norm = norm_of(&base_build, "attacker");
        assert!(
            (base_attacker_norm - 0.02).abs() < 1e-6,
            "expected baseline attacker rank_normalized ~0.02, got {base_attacker_norm}"
        );
        // Tied wallets receive identical `rank_normalized` regardless of vanity prefix.
        assert_eq!(
            norm_of(&base_build, "11111111_tied"),
            norm_of(&base_build, "zzzzzzzz_tied")
        );

        // Attack 1: 500-way dust-Sybil fan-out below `attacker`.
        let mut padded_docs = base_docs.clone();
        for i in 0..500 {
            padded_docs.push(edge(
                &format!("pad_{i}"),
                "attacker",
                &format!("dust_{i:03}"),
                1.0,
            ));
        }
        let padded_build =
            build_reputation(&padded_docs, &pre(&["anchor"]), &cfg, chrono::Utc::now())
                .expect("padded build");
        let padded_attacker_norm = norm_of(&padded_build, "attacker");
        assert!(
            (padded_attacker_norm - base_attacker_norm).abs() < 1e-9,
            "500 dust Sybils shifted attacker rank_normalized from {base_attacker_norm} to {padded_attacker_norm}"
        );
        assert!(
            norm_of(&padded_build, "dust_000") < 1e-3,
            "dust Sybil must remain near zero"
        );

        // Attack 2: 50-hop downstream Sybil chain below `attacker`.
        let mut chain_docs = base_docs;
        let mut prev = "attacker".to_string();
        for i in 0..50 {
            let next = format!("chain_{i:02}");
            chain_docs.push(edge(&format!("ch_{i}"), &prev, &next, 1.0));
            prev = next;
        }
        let chain_build =
            build_reputation(&chain_docs, &pre(&["anchor"]), &cfg, chrono::Utc::now())
                .expect("chain build");
        let chain_attacker_norm = norm_of(&chain_build, "attacker");
        assert!(
            (chain_attacker_norm - base_attacker_norm).abs() < 1e-9,
            "50-hop Sybil chain shifted attacker rank_normalized from {base_attacker_norm} to {chain_attacker_norm}"
        );
    }

    #[test]
    fn anchors_are_flagged_and_excluded_from_worker_ranks() {
        let docs = vec![
            edge("t1", "anchor", "top_worker", 1.0),
            edge("t2", "anchor", "top_worker", 1.0),
            edge("t3", "anchor", "second_worker", 0.5),
            edge("t4", "detached_client", "detached_worker", 1.0),
        ];
        let build = build_reputation(
            &docs,
            &pre(&["anchor"]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("build");

        let get = |w: &str| {
            build
                .agents
                .iter()
                .find(|a| a.wallet == w)
                .unwrap_or_else(|| panic!("{w} missing"))
        };
        assert_eq!(build.agents[0].wallet, "top_worker");
        assert_eq!(get("top_worker").rank, 1);
        assert!(!get("top_worker").is_anchor);
        assert!(
            (get("top_worker").rank_normalized - 1.0).abs() < 1e-5,
            "top_worker should normalize to ~1.0, got {}",
            get("top_worker").rank_normalized
        );

        assert_eq!(get("second_worker").rank, 2);
        assert!(!get("second_worker").is_anchor);

        let anchor = get("anchor");
        assert!(anchor.is_anchor);
        assert_eq!(anchor.rank, 0);
        assert_eq!(anchor.settlements_paid, 3);
        assert_eq!(anchor.settlements_received, 0);
    }

    #[test]
    fn direct_delegate_aware_max_inflow_excludes_delegates_from_denominator() {
        let mut scores = HashMap::new();
        scores.insert("root".to_string(), 1.0);
        scores.insert("delegate".to_string(), 0.9);
        for i in 0..10 {
            scores.insert(format!("agent_{i}"), 0.081);
        }
        let mut edges = vec![eigentrust::TrustEdge {
            from: "root".to_string(),
            to: "delegate".to_string(),
            weight: 1.0,
        }];
        for i in 0..10 {
            edges.push(eigentrust::TrustEdge {
                from: "delegate".to_string(),
                to: format!("agent_{i}"),
                weight: 1.0,
            });
        }
        let pre_trusted = pre(&["root"]);
        let delegates = pre(&["delegate"]);

        // Without delegate awareness, denominator is `0.9` (root -> delegate),
        // collapsing each agent to 0.081 / 0.9 = 0.09 (9%).
        let naive = direct_anchor_max_inflow(&scores, &edges, &pre_trusted, 0.1);
        assert!((naive - 0.9).abs() < 1e-12);

        // With delegate awareness, denominator is `0.9 * 0.9 / 10 = 0.081`,
        // mapping direct delegate-vouched agents cleanly to 1.0.
        let aware =
            direct_delegate_aware_max_inflow(&scores, &edges, &pre_trusted, &delegates, 0.1);
        assert!((aware - 0.081).abs() < 1e-12);
    }

    #[test]
    fn med06_mixed_case_evm_self_edge_rejected_and_addresses_canonicalized() {
        let evm_anchor_mixed = "0xAbCdEf0123456789AbCdEf0123456789AbCdEf01";
        let evm_anchor_lower = evm_anchor_mixed.to_ascii_lowercase();
        let evm_worker_upper = "0xDEADbeef00000000000000000000000000000001";
        let evm_worker_lower = evm_worker_upper.to_ascii_lowercase();
        // Solana base58 addresses are case-sensitive and must remain untouched.
        let sol_worker_a = "So11111111111111111111111111111111111111112";
        let sol_worker_b = "so11111111111111111111111111111111111111112";

        let docs = vec![
            // Anchor pays EVM worker using uppercase/mixed-case address.
            edge("e1", evm_anchor_mixed, evm_worker_upper, 0.8),
            // Mixed-case EIP-55 self-dealing edge MUST be rejected!
            edge("e_self_bare", evm_worker_upper, &evm_worker_lower, 1.0),
            // CAIP-10 mixed-case EVM self-edge MUST also be rejected!
            edge(
                "e_self_caip",
                &format!("eip155:8453:{evm_worker_upper}"),
                &format!("eip155:8453:{evm_worker_lower}"),
                1.0,
            ),
            // Second legitimate edge using lowercase addresses must merge into the same vertex.
            edge("e2", &evm_anchor_lower, &evm_worker_lower, 0.6),
            // Solana case-distinct addresses must NOT be merged.
            edge("s1", &evm_anchor_lower, sol_worker_a, 0.5),
            edge("s2", &evm_anchor_lower, sol_worker_b, 0.5),
        ];

        let build = build_reputation(
            &docs,
            &pre(&[evm_anchor_mixed]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("build succeeds");

        // Self-edges dropped: only e1, e2, s1, s2 remain.
        assert_eq!(build.edge_count, 4);

        let anchor = build
            .agents
            .iter()
            .find(|a| a.wallet == evm_anchor_lower)
            .expect("canonical lowercase EVM anchor present");
        assert!(anchor.is_anchor);
        assert_eq!(anchor.rank, 0);

        let evm_worker = build
            .agents
            .iter()
            .find(|a| a.wallet == evm_worker_lower)
            .expect("canonical lowercase EVM worker present");
        assert_eq!(evm_worker.settlements_received, 2);
        assert_eq!(evm_worker.settlements_paid, 0);
        assert_eq!(evm_worker.counterparty_count, 1);

        // No duplicate mixed-case EVM vertex exists.
        assert!(build.agents.iter().all(|a| a.wallet != evm_worker_upper));
        assert!(build.agents.iter().all(|a| a.wallet != evm_anchor_mixed));
        // Both Solana case-distinct vertices remain intact.
        assert!(build.agents.iter().any(|a| a.wallet == sol_worker_a));
        assert!(build.agents.iter().any(|a| a.wallet == sol_worker_b));
    }

    #[test]
    fn med06_zero_nonfinite_and_return_edges_do_not_inflate_tie_breakers_or_counters() {
        let t_real = chrono::DateTime::from_timestamp(1_000, 0).expect("valid ts");
        let t_spam = chrono::DateTime::from_timestamp(9_000, 0).expect("valid ts");

        let mut e_honest = edge("h1", "anchor", "honest", 0.5);
        e_honest.settled_at = Some(t_real);
        let mut e_spammer = edge("s0", "anchor", "spammer", 0.5);
        e_spammer.settled_at = Some(t_real);

        let mut docs = vec![e_honest, e_spammer];
        // Spammer tries to pad counterparty_count, settlements_received,
        // bug_bounties_received, and newest_edge_settled_at using 0.0, -1.0,
        // NaN, +Inf, and non-anchor return edges to `anchor`.
        for (i, w) in [0.0, -0.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY]
            .into_iter()
            .enumerate()
        {
            let mut spam = edge(&format!("z_{i}"), &format!("sybil_{i}"), "spammer", w);
            spam.source = "bug_bounty".to_string();
            spam.settled_at = Some(t_spam);
            docs.push(spam);
        }
        let mut ret_edge = edge("ret_1", "spammer", "anchor", 1.0);
        ret_edge.settled_at = Some(t_spam);
        docs.push(ret_edge);

        let build = build_reputation(
            &docs,
            &pre(&["anchor"]),
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("build succeeds");

        let spammer = build
            .agents
            .iter()
            .find(|a| a.wallet == "spammer")
            .expect("spammer present");
        let honest = build
            .agents
            .iter()
            .find(|a| a.wallet == "honest")
            .expect("honest present");

        assert_eq!(spammer.settlements_received, 1);
        assert_eq!(spammer.settlements_paid, 0);
        assert_eq!(spammer.bug_bounties_received, 0);
        assert_eq!(spammer.counterparty_count, 1);
        assert_eq!(spammer.newest_edge_settled_at, Some(t_real));
        assert_eq!(honest.settlements_received, 1);
        assert_eq!(honest.counterparty_count, 1);
    }

    #[test]
    fn canonicalize_wallet_handles_multibyte_utf8_without_panicking() {
        assert_eq!(canonicalize_wallet("🦀🦀🦀"), "🦀🦀🦀");
        assert_eq!(canonicalize_wallet("ééééééé"), "ééééééé");
        assert_eq!(canonicalize_wallet("a🦀bcdefgh"), "a🦀bcdefgh");
        assert_eq!(
            canonicalize_wallet("EIP155:8453:0xAbCd"),
            "eip155:8453:0xabcd"
        );
        assert_eq!(canonicalize_wallet("0XAbCdEf"), "0xabcdef");
        assert_eq!(
            canonicalize_wallet("SolanaCaseSensitivePubkey"),
            "SolanaCaseSensitivePubkey"
        );
    }
}
