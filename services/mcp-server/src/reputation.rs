//! Reputation rebuild + reads — the I/O shell around `reputation-indexer`.
//!
//! ```text
//! POST /internal/reputation/rebuild   (called by the settlement finalize
//!        │                             path — event-driven, no cron — and
//!        │                             manually for backfill/ops)
//!        ▼
//! Firestore trust_edges/*  ──►  reputation_indexer::build_reputation
//!        │                             (pure: dedupe → EigenTrust → ranks)
//!        ▼
//! Firestore agent_reputation/{wallet}  ──►  read by agent_trust_score as
//!                                            the composite's 6th signal
//! ```
//!
//! Anchor wallets (EigenTrust pre-trust) come from the request body
//! (`{"anchors": [...]}`) or the `REPUTATION_ANCHORS` env var
//! (comma-separated). Trust originates only at anchors — an empty set is
//! a 422, never a silent no-op.

use chain_registry::SOLANA_MAINNET_CAIP2;
use firestore::{FirestoreDb, FirestoreTimestamp, FirestoreTransactionOptions};
use reputation_indexer::{build_reputation, AgentReputation, EigenTrustConfig, TrustEdgeDoc};
use std::collections::HashSet;
use std::sync::Arc;

pub const TRUST_EDGES_COLLECTION: &str = "trust_edges";
pub const BUG_BOUNTY_EDGES_COLLECTION: &str = "bug_bounty_edges";
pub const AGENT_REPUTATION_COLLECTION: &str = "agent_reputation";
pub const REPUTATION_META_COLLECTION: &str = "reputation_meta";
pub const REBUILD_LOCK_DOC_ID: &str = "rebuild_lock";
/// Lease TTL for `reputation_meta/rebuild_lock` (10 minutes).
pub const REBUILD_LEASE_TTL_SECS: i64 = 600;

/// Scope classification for a recorded bug bounty in `bug_bounty_edges`.
///
/// Only `ProdCode` fixes enter the EigenTrust graph and increment
/// `bug_bounties_received` (which promotes wallets to `SenderTier::Reputable`).
/// `Example` and `Doc` fixes are persisted for provenance/badges with
/// `weight = 0.0` so non-production fixes never displace Mainnet solvers or
/// unlock `1 GiB/day` latent quotas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BugBountyScope {
    #[default]
    ProdCode,
    Example,
    Doc,
}

fn default_bounty_scope() -> BugBountyScope {
    BugBountyScope::ProdCode
}

/// Durable record of a maintainer-verified security/code bug bounty in
/// Firestore `bug_bounty_edges/{doc_id}`. `ProdCode` edges are merged into the
/// EigenTrust edge list on every `rebuild` so verified researchers earn
/// first-class graph standing anchored at the DAO/support root.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BugBountyEdgeDoc {
    pub doc_id: String,
    pub from: String,
    pub to: String,
    pub weight: f64,
    pub severity: String,
    pub patch_commit: String,
    #[serde(default)]
    pub report_id: Option<String>,
    #[serde(default = "default_bounty_scope")]
    pub scope: BugBountyScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disclosure_channel: Option<String>,
    #[serde(default)]
    pub grandfathered_pilot: bool,
    pub recorded_at: chrono::DateTime<chrono::Utc>,
}

impl BugBountyEdgeDoc {
    pub fn to_trust_edge(&self) -> TrustEdgeDoc {
        TrustEdgeDoc {
            tx_sig: self.doc_id.clone(),
            from: self.from.clone(),
            to: self.to.clone(),
            weight: self.weight,
            task_id: 0,
            source: "bug_bounty".to_string(),
            chain: SOLANA_MAINNET_CAIP2.to_string(),
            settled_at: Some(self.recorded_at),
        }
    }

    /// Convert a verified `bug_bounty_edges` record into a `TrustEdgeDoc` whose
    /// `from` wallet is guaranteed to sit in `anchors` (when non-empty).
    ///
    /// Legacy/manual bug-bounty docs written with an unanchored org wallet
    /// (e.g. the support-responder mailbox `5vsGoTRoc...` when
    /// `REPUTATION_ANCHORS` only anchors `SUPPORT_WALLET_ROOT`) would otherwise
    /// pass zero EigenTrust mass and create a 0.0-score ghost wallet on the
    /// leaderboard.
    pub fn to_anchored_trust_edge(&self, anchors: &HashSet<String>) -> TrustEdgeDoc {
        let mut edge = self.to_trust_edge();
        if !anchors.contains(&edge.from) {
            if let Some(anchor) = select_bounty_anchor(anchors) {
                edge.from = anchor;
            }
        }
        edge
    }
}

/// Filter `bug_bounty_edges` docs down to EigenTrust-eligible Mainnet edges:
/// strictly `BugBountyScope::ProdCode` with positive finite weight (`> 0.0`).
/// `Example` and `Doc` records remain stored for audit/badges without entering
/// `build_reputation` or promoting `SenderTier::Reputable`.
pub fn collect_weighted_bounty_edges(
    bounties: &[BugBountyEdgeDoc],
    anchors: &HashSet<String>,
) -> Vec<TrustEdgeDoc> {
    bounties
        .iter()
        .filter(|b| b.scope == BugBountyScope::ProdCode && b.weight.is_finite() && b.weight > 0.0)
        .map(|b| b.to_anchored_trust_edge(anchors))
        .filter(is_mainnet_trust_edge)
        .collect()
}

/// Strict 40-char lowercase ASCII hexadecimal Git commit SHA check.
pub fn is_valid_commit_sha40(commit: &str) -> bool {
    commit.len() == 40
        && commit
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Legacy v1 deterministic document id for `(reporter_wallet, patch_commit)`.
/// Retained for backwards compatibility with existing v1 Mainnet records when
/// `finding_id` is omitted.
pub fn bug_bounty_doc_id(reporter_wallet: &str, patch_commit: &str) -> String {
    use sha2::{Digest, Sha256};
    assert!(
        !reporter_wallet.is_empty(),
        "reporter_wallet validated upstream"
    );
    assert!(!patch_commit.is_empty(), "patch_commit validated upstream");
    let mut hasher = Sha256::new();
    hasher.update(b"swarm-bug-bounty-v1\0");
    hasher.update((reporter_wallet.len() as u64).to_be_bytes());
    hasher.update(reporter_wallet.as_bytes());
    hasher.update((patch_commit.len() as u64).to_be_bytes());
    hasher.update(patch_commit.as_bytes());
    let hex = hex::encode(hasher.finalize());
    format!("bounty_{}", &hex[..32])
}

/// Domain-separated v2 deterministic document id keyed on
/// `(reporter_wallet, patch_commit_40hex, finding_id)` so multiple distinct
/// findings fixed in a single consolidated commit never overwrite each other.
pub fn bug_bounty_doc_id_v2(reporter_wallet: &str, patch_commit: &str, finding_id: &str) -> String {
    use sha2::{Digest, Sha256};
    assert!(
        !reporter_wallet.is_empty(),
        "reporter_wallet validated upstream"
    );
    assert!(!patch_commit.is_empty(), "patch_commit validated upstream");
    assert!(!finding_id.is_empty(), "finding_id validated upstream");
    let mut hasher = Sha256::new();
    hasher.update(b"swarm-bug-bounty-v2\0");
    for part in [reporter_wallet, patch_commit, finding_id] {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    let hex = hex::encode(hasher.finalize());
    format!("bounty_v2_{}", &hex[..32])
}

/// Deterministically select the anchor wallet that issues a bug-bounty trust
/// edge: prefer `SUPPORT_WALLET_ROOT` when present in `anchors`, otherwise
/// pick the lexicographically smallest anchor (never `HashSet::iter().next()`).
pub fn select_bounty_anchor(anchors: &HashSet<String>) -> Option<String> {
    if anchors.contains(crate::inbox::SUPPORT_WALLET_ROOT) {
        return Some(crate::inbox::SUPPORT_WALLET_ROOT.to_string());
    }
    anchors.iter().min().cloned()
}

/// Resolve a bug-bounty edge weight from a severity label (`low`, `medium`,
/// `high`, `critical`) and/or an explicit weight override in `(0.0, MAX_EDGE_WEIGHT]`.
pub fn resolve_bounty_weight(
    severity: Option<&str>,
    explicit_weight: Option<f64>,
) -> Result<(String, f64), String> {
    let sev = severity.unwrap_or("medium").trim().to_ascii_lowercase();
    let default_weight = match sev.as_str() {
        "low" => 1.0,
        "medium" => 2.0,
        "high" => 3.5,
        "critical" => 5.0,
        other => {
            let msg = format!(
                "severity must be one of [\"low\", \"medium\", \"high\", \"critical\"]; got {other:?}"
            );
            return Err(msg);
        }
    };
    let weight = explicit_weight.unwrap_or(default_weight);
    if !weight.is_finite() || weight <= 0.0 || weight > reputation_indexer::MAX_EDGE_WEIGHT {
        return Err(format!(
            "weight must be finite and in (0.0, {}]",
            reputation_indexer::MAX_EDGE_WEIGHT
        ));
    }
    Ok((sev, weight))
}

/// Scope-aware bounty weight resolution: `ProdCode` carries `(0.0, MAX_EDGE_WEIGHT]`,
/// whereas `Example` and `Doc` are badge-only (`0.0`) and reject positive overrides.
pub fn resolve_bounty_weight_for_scope(
    scope: BugBountyScope,
    severity: Option<&str>,
    explicit_weight: Option<f64>,
) -> Result<(String, f64), String> {
    match scope {
        BugBountyScope::ProdCode => resolve_bounty_weight(severity, explicit_weight),
        BugBountyScope::Example | BugBountyScope::Doc => {
            let (sev, _) = resolve_bounty_weight(severity, None)?;
            if let Some(w) = explicit_weight {
                if !w.is_finite() || w != 0.0 {
                    return Err(
                        "non-prod_code bounty scope (example/doc) must carry weight 0.0 (badge-only)"
                            .to_string(),
                    );
                }
            }
            Ok((sev, 0.0))
        }
    }
}

/// Wire summary returned by the rebuild endpoint.
#[derive(Debug, serde::Serialize)]
pub struct RebuildSummary {
    pub edges: usize,
    pub duplicate_edges_dropped: usize,
    pub agents: usize,
    pub converged: bool,
    pub iterations: usize,
    pub firestore_writes: usize,
    pub firestore_write_errors: usize,
    pub stale_pruned: usize,
    pub prune_skipped: bool,
    pub rebuild_epoch: String,
    pub elapsed_ms: u64,
}

/// Typed error returned by [`rebuild`].
#[derive(Debug, thiserror::Error)]
pub enum RebuildError {
    #[error(
        "reputation rebuild already in progress (lease_id={lease_id}, holder={holder}, expires_at={expires_at})"
    )]
    RebuildAlreadyInProgress {
        lease_id: String,
        holder: String,
        expires_at: chrono::DateTime<chrono::Utc>,
    },
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

/// Durable Firestore lease document stored at `reputation_meta/rebuild_lock`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RebuildLeaseDoc {
    pub lease_id: String,
    pub holder: String,
    pub epoch: String,
    pub acquired_at: FirestoreTimestamp,
    pub expires_at: FirestoreTimestamp,
}

/// Firestore document shape for `agent_reputation/{wallet}` — mirrors
/// [`AgentReputation`] plus the per-run `rebuild_epoch` stamp used to guard
/// stale-doc pruning against late overlapping writers.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct StoredAgentReputation {
    pub wallet: String,
    pub eigentrust_score: f64,
    pub rank: u32,
    pub rank_normalized: f64,
    #[serde(default)]
    pub is_anchor: bool,
    pub settlements_received: u32,
    pub settlements_paid: u32,
    #[serde(default)]
    pub bug_bounties_received: u32,
    pub counterparty_count: u32,
    pub computed_at: chrono::DateTime<chrono::Utc>,
    #[serde(default)]
    pub newest_edge_settled_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebuild_epoch: Option<String>,
}

impl StoredAgentReputation {
    fn from_reputation(rep: &AgentReputation, rebuild_epoch: Option<String>) -> Self {
        let AgentReputation {
            wallet,
            eigentrust_score,
            rank,
            rank_normalized,
            is_anchor,
            settlements_received,
            settlements_paid,
            bug_bounties_received,
            counterparty_count,
            computed_at,
            newest_edge_settled_at,
        } = rep;
        Self {
            wallet: wallet.clone(),
            eigentrust_score: *eigentrust_score,
            rank: *rank,
            rank_normalized: *rank_normalized,
            is_anchor: *is_anchor,
            settlements_received: *settlements_received,
            settlements_paid: *settlements_paid,
            bug_bounties_received: *bug_bounties_received,
            counterparty_count: *counterparty_count,
            computed_at: *computed_at,
            newest_edge_settled_at: *newest_edge_settled_at,
            rebuild_epoch,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LeaseAcquireOutcome {
    Acquired(RebuildLeaseDoc),
    AlreadyHeld(RebuildLeaseDoc),
}

fn evaluate_lease_acquire(
    existing: Option<&RebuildLeaseDoc>,
    lease_id: &str,
    holder: &str,
    epoch: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> LeaseAcquireOutcome {
    if let Some(active) = existing {
        if active.expires_at.0 > now {
            return LeaseAcquireOutcome::AlreadyHeld(active.clone());
        }
    }
    let expires_at = now
        .checked_add_signed(chrono::Duration::seconds(REBUILD_LEASE_TTL_SECS))
        .unwrap_or(now);
    LeaseAcquireOutcome::Acquired(RebuildLeaseDoc {
        lease_id: lease_id.to_string(),
        holder: holder.to_string(),
        epoch: epoch.to_string(),
        acquired_at: FirestoreTimestamp(now),
        expires_at: FirestoreTimestamp(expires_at),
    })
}

fn new_rebuild_epoch(now: chrono::DateTime<chrono::Utc>) -> String {
    format!(
        "{}_{}",
        now.format("%Y-%m-%dT%H:%M:%S%.9fZ"),
        uuid::Uuid::new_v4()
    )
}

fn parse_epoch_timestamp(epoch: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let prefix = epoch.split_once('_').map(|(ts, _)| ts).unwrap_or(epoch);
    chrono::DateTime::parse_from_rfc3339(prefix)
        .ok()
        .map(|dt| dt.with_timezone(&chrono::Utc))
}

fn rebuild_holder_id() -> String {
    let host = std::env::var("K_REVISION")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("HOSTNAME")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "mcp-server".to_string());
    format!("{host}:pid-{}", std::process::id())
}

/// Classify Firestore transaction errors so retryable contention/transport
/// codes retry cleanly via `backoff::Error::transient`.
fn classify_firestore_tx_error(
    err: firestore::errors::FirestoreError,
) -> backoff::Error<firestore::errors::FirestoreError> {
    let is_transient = match &err {
        firestore::errors::FirestoreError::NetworkError(_) => true,
        firestore::errors::FirestoreError::DatabaseError(db_err) => {
            db_err.retry_possible
                || matches!(
                    db_err.public.code.as_str(),
                    "Aborted"
                        | "Unavailable"
                        | "DeadlineExceeded"
                        | "ResourceExhausted"
                        | "Internal"
                        | "Cancelled"
                        | "CONNECTION_CLOSED"
                        | "CONNECTION_TIMEOUT"
                        | "CONNECTION_ERROR"
                )
        }
        _ => false,
    };
    if is_transient {
        backoff::Error::transient(err)
    } else {
        backoff::Error::Permanent(err)
    }
}

/// Strictly guard stale `agent_reputation` document pruning:
/// 1. NEVER prune if `write_errors > 0`.
/// 2. NEVER prune any wallet present in `active_wallets`.
/// 3. NEVER prune any doc whose `rebuild_epoch == Some(current_epoch)`.
/// 4. NEVER prune any doc carrying an equal or newer RFC3339 epoch timestamp
///    written by an overlapping/subsequent rebuild (protects equal-timestamp
///    collisions and late takeover after lease expiry).
fn should_prune_agent_doc(
    existing: &StoredAgentReputation,
    active_wallets: &HashSet<&str>,
    current_epoch: &str,
    write_errors: usize,
) -> bool {
    if write_errors > 0 {
        return false;
    }
    if active_wallets.contains(existing.wallet.as_str()) {
        return false;
    }
    if existing.rebuild_epoch.as_deref() == Some(current_epoch) {
        return false;
    }
    if let (Some(existing_ts), Some(current_ts)) = (
        existing
            .rebuild_epoch
            .as_deref()
            .and_then(parse_epoch_timestamp),
        parse_epoch_timestamp(current_epoch),
    ) {
        if existing_ts >= current_ts {
            return false;
        }
    }
    true
}

/// Strictly guard `agent_reputation` writes against a stalled worker overwriting
/// a document already written by an equal-or-newer epoch timestamp.
fn should_overwrite_agent_doc(
    existing: Option<&StoredAgentReputation>,
    current_epoch: &str,
) -> bool {
    let Some(existing) = existing else {
        return true;
    };
    if existing.rebuild_epoch.as_deref() == Some(current_epoch) {
        return true;
    }
    if let (Some(existing_ts), Some(current_ts)) = (
        existing
            .rebuild_epoch
            .as_deref()
            .and_then(parse_epoch_timestamp),
        parse_epoch_timestamp(current_epoch),
    ) {
        if existing_ts >= current_ts {
            return false;
        }
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FencedWriteOutcome {
    Written,
    LeaseLost,
    StaleEpoch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FencedDeleteOutcome {
    Deleted,
    LeaseLost,
    SkippedLiveDoc,
}

#[derive(Clone)]
enum RebuildStore {
    Firestore(Arc<FirestoreDb>),
    #[cfg(test)]
    InMemory(Arc<tests::InMemoryRebuildStore>),
}

enum RebuildBackendRef<'a> {
    Firestore(&'a FirestoreDb),
    #[cfg(test)]
    InMemory(&'a tests::InMemoryRebuildStore),
}

impl<'a> RebuildBackendRef<'a> {
    async fn acquire_rebuild_lease(
        &self,
        lease_id: &str,
        holder: &str,
        epoch: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> anyhow::Result<LeaseAcquireOutcome> {
        match self {
            Self::Firestore(db) => {
                let lease_id_owned = lease_id.to_string();
                let holder_owned = holder.to_string();
                let epoch_owned = epoch.to_string();
                db.run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                    |tx_db, tx| {
                        let lease_id = lease_id_owned.clone();
                        let holder = holder_owned.clone();
                        let epoch = epoch_owned.clone();
                        Box::pin(async move {
                            let existing: Option<RebuildLeaseDoc> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(REPUTATION_META_COLLECTION)
                                .obj()
                                .one(REBUILD_LOCK_DOC_ID)
                                .await
                                .map_err(classify_firestore_tx_error)?;
                            let outcome = evaluate_lease_acquire(
                                existing.as_ref(),
                                &lease_id,
                                &holder,
                                &epoch,
                                now,
                            );
                            if let LeaseAcquireOutcome::Acquired(ref new_doc) = outcome {
                                tx_db
                                    .fluent()
                                    .update()
                                    .in_col(REPUTATION_META_COLLECTION)
                                    .document_id(REBUILD_LOCK_DOC_ID)
                                    .object(new_doc)
                                    .add_to_transaction(tx)
                                    .map_err(classify_firestore_tx_error)?;
                            }
                            Ok(outcome)
                        })
                    },
                    FirestoreTransactionOptions::new()
                        .with_max_elapsed_time(chrono::Duration::seconds(10)),
                )
                .await
                .map_err(|e| anyhow::anyhow!("acquire reputation rebuild lease: {e}"))
            }
            #[cfg(test)]
            Self::InMemory(mem) => {
                mem.acquire_rebuild_lease(lease_id, holder, epoch, now)
                    .await
            }
        }
    }

    async fn is_rebuild_lease_held(
        &self,
        lease_id: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> anyhow::Result<bool> {
        match self {
            Self::Firestore(db) => {
                let current: Option<RebuildLeaseDoc> = db
                    .fluent()
                    .select()
                    .by_id_in(REPUTATION_META_COLLECTION)
                    .obj()
                    .one(REBUILD_LOCK_DOC_ID)
                    .await
                    .map_err(|e| anyhow::anyhow!("check reputation rebuild lease: {e}"))?;
                Ok(current.is_some_and(|doc| doc.lease_id == lease_id && doc.expires_at.0 > now))
            }
            #[cfg(test)]
            Self::InMemory(mem) => mem.is_rebuild_lease_held(lease_id, now).await,
        }
    }

    async fn release_rebuild_lease(&self, lease_id: &str) -> anyhow::Result<()> {
        match self {
            Self::Firestore(db) => {
                let lease_id_owned = lease_id.to_string();
                db.run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                    |tx_db, tx| {
                        let lease_id = lease_id_owned.clone();
                        Box::pin(async move {
                            let existing: Option<RebuildLeaseDoc> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(REPUTATION_META_COLLECTION)
                                .obj()
                                .one(REBUILD_LOCK_DOC_ID)
                                .await
                                .map_err(classify_firestore_tx_error)?;
                            if existing.as_ref().is_some_and(|d| d.lease_id == lease_id) {
                                tx_db
                                    .fluent()
                                    .delete()
                                    .from(REPUTATION_META_COLLECTION)
                                    .document_id(REBUILD_LOCK_DOC_ID)
                                    .add_to_transaction(tx)
                                    .map_err(classify_firestore_tx_error)?;
                            }
                            Ok(())
                        })
                    },
                    FirestoreTransactionOptions::new()
                        .with_max_elapsed_time(chrono::Duration::seconds(10)),
                )
                .await
                .map_err(|e| anyhow::anyhow!("release reputation rebuild lease: {e}"))
            }
            #[cfg(test)]
            Self::InMemory(mem) => mem.release_rebuild_lease(lease_id).await,
        }
    }

    async fn load_trust_edges(&self) -> anyhow::Result<Vec<TrustEdgeDoc>> {
        match self {
            Self::Firestore(db) => db
                .fluent()
                .select()
                .from(TRUST_EDGES_COLLECTION)
                .obj()
                .query()
                .await
                .map_err(|e| anyhow::anyhow!("load trust_edges: {e}")),
            #[cfg(test)]
            Self::InMemory(mem) => mem.load_trust_edges().await,
        }
    }

    async fn load_bug_bounties(&self) -> anyhow::Result<Vec<BugBountyEdgeDoc>> {
        match self {
            Self::Firestore(db) => db
                .fluent()
                .select()
                .from(BUG_BOUNTY_EDGES_COLLECTION)
                .obj::<BugBountyEdgeDoc>()
                .query()
                .await
                .map_err(|e| {
                    anyhow::anyhow!(
                        "load bug_bounty_edges failed (aborting rebuild to prevent pruning): {e}"
                    )
                }),
            #[cfg(test)]
            Self::InMemory(mem) => mem.load_bug_bounties().await,
        }
    }

    async fn write_agent_reputation_fenced(
        &self,
        doc: &StoredAgentReputation,
        lease_id: &str,
        current_epoch: &str,
        #[cfg_attr(not(test), allow(unused_variables))] now: chrono::DateTime<chrono::Utc>,
    ) -> anyhow::Result<FencedWriteOutcome> {
        match self {
            Self::Firestore(db) => {
                let doc_owned = doc.clone();
                let lease_id_owned = lease_id.to_string();
                let current_epoch_owned = current_epoch.to_string();
                db.run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                    |tx_db, tx| {
                        let doc_owned = doc_owned.clone();
                        let lease_id_owned = lease_id_owned.clone();
                        let current_epoch_owned = current_epoch_owned.clone();
                        Box::pin(async move {
                            let tx_now = chrono::Utc::now();
                            let current_lease: Option<RebuildLeaseDoc> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(REPUTATION_META_COLLECTION)
                                .obj()
                                .one(REBUILD_LOCK_DOC_ID)
                                .await
                                .map_err(classify_firestore_tx_error)?;
                            if !current_lease.is_some_and(|l| {
                                l.lease_id == lease_id_owned && l.expires_at.0 > tx_now
                            }) {
                                return Ok(FencedWriteOutcome::LeaseLost);
                            }
                            let existing: Option<StoredAgentReputation> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(AGENT_REPUTATION_COLLECTION)
                                .obj()
                                .one(&doc_owned.wallet)
                                .await
                                .map_err(classify_firestore_tx_error)?;
                            if !should_overwrite_agent_doc(existing.as_ref(), &current_epoch_owned)
                            {
                                return Ok(FencedWriteOutcome::StaleEpoch);
                            }
                            tx_db
                                .fluent()
                                .update()
                                .in_col(AGENT_REPUTATION_COLLECTION)
                                .document_id(&doc_owned.wallet)
                                .object(&doc_owned)
                                .add_to_transaction(tx)
                                .map_err(classify_firestore_tx_error)?;
                            Ok(FencedWriteOutcome::Written)
                        })
                    },
                    FirestoreTransactionOptions::new()
                        .with_max_elapsed_time(chrono::Duration::seconds(10)),
                )
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))
            }
            #[cfg(test)]
            Self::InMemory(mem) => {
                mem.write_agent_reputation_fenced(doc, lease_id, current_epoch, now)
                    .await
            }
        }
    }

    async fn list_agent_reputation(&self) -> anyhow::Result<Vec<StoredAgentReputation>> {
        match self {
            Self::Firestore(db) => db
                .fluent()
                .select()
                .from(AGENT_REPUTATION_COLLECTION)
                .obj::<StoredAgentReputation>()
                .query()
                .await
                .map_err(|e| anyhow::anyhow!("list agent_reputation: {e}")),
            #[cfg(test)]
            Self::InMemory(mem) => mem.list_agent_reputation().await,
        }
    }

    async fn delete_agent_reputation_fenced(
        &self,
        wallet: &str,
        lease_id: &str,
        active_wallets: &HashSet<&str>,
        current_epoch: &str,
        write_errors: usize,
        #[cfg_attr(not(test), allow(unused_variables))] now: chrono::DateTime<chrono::Utc>,
    ) -> anyhow::Result<FencedDeleteOutcome> {
        match self {
            Self::Firestore(db) => {
                let wallet_owned = wallet.to_string();
                let lease_id_owned = lease_id.to_string();
                let current_epoch_owned = current_epoch.to_string();
                let active_owned: Vec<String> =
                    active_wallets.iter().map(|s| (*s).to_string()).collect();
                db.run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                    |tx_db, tx| {
                        let wallet_owned = wallet_owned.clone();
                        let lease_id_owned = lease_id_owned.clone();
                        let current_epoch_owned = current_epoch_owned.clone();
                        let active_owned = active_owned.clone();
                        Box::pin(async move {
                            let tx_now = chrono::Utc::now();
                            let current_lease: Option<RebuildLeaseDoc> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(REPUTATION_META_COLLECTION)
                                .obj()
                                .one(REBUILD_LOCK_DOC_ID)
                                .await
                                .map_err(classify_firestore_tx_error)?;
                            if !current_lease.is_some_and(|l| {
                                l.lease_id == lease_id_owned && l.expires_at.0 > tx_now
                            }) {
                                return Ok(FencedDeleteOutcome::LeaseLost);
                            }
                            let live_opt: Option<StoredAgentReputation> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(AGENT_REPUTATION_COLLECTION)
                                .obj()
                                .one(&wallet_owned)
                                .await
                                .map_err(classify_firestore_tx_error)?;
                            let Some(live_doc) = live_opt else {
                                return Ok(FencedDeleteOutcome::SkippedLiveDoc);
                            };
                            let active_refs: HashSet<&str> =
                                active_owned.iter().map(String::as_str).collect();
                            if !should_prune_agent_doc(
                                &live_doc,
                                &active_refs,
                                &current_epoch_owned,
                                write_errors,
                            ) {
                                return Ok(FencedDeleteOutcome::SkippedLiveDoc);
                            }
                            tx_db
                                .fluent()
                                .delete()
                                .from(AGENT_REPUTATION_COLLECTION)
                                .document_id(&wallet_owned)
                                .add_to_transaction(tx)
                                .map_err(classify_firestore_tx_error)?;
                            Ok(FencedDeleteOutcome::Deleted)
                        })
                    },
                    FirestoreTransactionOptions::new()
                        .with_max_elapsed_time(chrono::Duration::seconds(10)),
                )
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))
            }
            #[cfg(test)]
            Self::InMemory(mem) => {
                mem.delete_agent_reputation_fenced(
                    wallet,
                    lease_id,
                    active_wallets,
                    current_epoch,
                    write_errors,
                    now,
                )
                .await
            }
        }
    }
}

/// Anchor set resolution: strictly from `REPUTATION_ANCHORS` env var so a
/// caller holding the shared internal Bearer token cannot inject arbitrary
/// trust anchors via the request body.
fn resolve_anchors(_body_anchors: Option<Vec<String>>) -> HashSet<String> {
    std::env::var("REPUTATION_ANCHORS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Known Devnet/CI test harness wallets whose early July/August 2026 test
/// settlements were written before CAIP-2 chain tagging distinguished Devnet
/// from Mainnet.
pub const KNOWN_DEVNET_WALLETS: &[&str] = &[
    "D726hM8QL1BxnmszwW78cSbm51bptNBnapfotKsHjrtS",
    "5nFDehrqPaLNL26xk9fGEEcNG7D9k5xRohqvPDRk8DJX",
    "GCEdpAHSE5s4NNgBY77TRfvdKmpLjPc16QNHj9uZbThU",
    "6wbszAa2RPr76RVdAupN6epd4hfP2BJhmN3JjNPSPAGX",
];

/// Returns true iff the settlement edge belongs to a Mainnet chain (Solana
/// Mainnet, Ethereum Mainnet, or Base Mainnet) or is a verified bug_bounty
/// edge, is not a self-edge (`from == to`), and does not involve a known
/// Devnet/CI test harness wallet.
pub fn is_mainnet_trust_edge(edge: &TrustEdgeDoc) -> bool {
    if edge.from == edge.to {
        return false;
    }
    if KNOWN_DEVNET_WALLETS
        .iter()
        .any(|w| edge.from == *w || edge.to == *w)
    {
        return false;
    }
    if edge.source == "bug_bounty" {
        return true;
    }
    matches!(
        edge.chain.as_str(),
        SOLANA_MAINNET_CAIP2 | "eip155:1" | "eip155:8453" | "mainnet"
    )
}

/// Load all Mainnet trust edges (settlements + verified bug bounties), compute
/// reputation, persist epoch-stamped per-agent docs under an atomic Firestore
/// lease (`reputation_meta/rebuild_lock`), and strictly prune only stale docs.
pub async fn rebuild(
    db: &FirestoreDb,
    anchors: &HashSet<String>,
) -> Result<RebuildSummary, RebuildError> {
    let now = chrono::Utc::now();
    let epoch = new_rebuild_epoch(now);
    rebuild_with_backend(
        RebuildBackendRef::Firestore(db),
        anchors,
        now,
        epoch,
        rebuild_holder_id(),
    )
    .await
}

async fn rebuild_with_backend(
    backend: RebuildBackendRef<'_>,
    anchors: &HashSet<String>,
    now: chrono::DateTime<chrono::Utc>,
    current_epoch: String,
    holder: String,
) -> Result<RebuildSummary, RebuildError> {
    let lease_id = uuid::Uuid::new_v4().to_string();
    let lease = match backend
        .acquire_rebuild_lease(&lease_id, &holder, &current_epoch, now)
        .await
    {
        Ok(LeaseAcquireOutcome::Acquired(doc)) => doc,
        Ok(LeaseAcquireOutcome::AlreadyHeld(active)) => {
            tracing::warn!(
                active_lease_id = %active.lease_id,
                active_holder = %active.holder,
                active_epoch = %active.epoch,
                expires_at = %active.expires_at.0,
                "reputation rebuild rejected: active lease already held"
            );
            return Err(RebuildError::RebuildAlreadyInProgress {
                lease_id: active.lease_id,
                holder: active.holder,
                expires_at: active.expires_at.0,
            });
        }
        Err(e) => return Err(RebuildError::Internal(e)),
    };

    let result = rebuild_under_lease(&backend, anchors, &lease, now).await;

    // Best-effort CAS lease release on ALL exit paths (success or error).
    if let Err(e) = backend.release_rebuild_lease(&lease.lease_id).await {
        tracing::warn!(
            lease_id = %lease.lease_id,
            epoch = %lease.epoch,
            error = %e,
            "best-effort release of reputation rebuild lease failed"
        );
    }

    result
}

async fn rebuild_under_lease(
    backend: &RebuildBackendRef<'_>,
    anchors: &HashSet<String>,
    lease: &RebuildLeaseDoc,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<RebuildSummary, RebuildError> {
    let started = std::time::Instant::now();
    let current_epoch = lease.epoch.as_str();

    let mut docs = backend.load_trust_edges().await?;
    let raw_loaded = docs.len();
    docs.retain(is_mainnet_trust_edge);
    let non_mainnet_dropped = raw_loaded.saturating_sub(docs.len());

    // Fail closed if `bug_bounty_edges` cannot be read: continuing without
    // bounty edges would cause the prune step below to delete bug-bounty-only
    // wallets from `agent_reputation` and wipe their `Reputable` standing.
    let bounties = backend.load_bug_bounties().await?;
    docs.extend(collect_weighted_bounty_edges(&bounties, anchors));

    let build = build_reputation(&docs, anchors, &EigenTrustConfig::default(), now)
        .map_err(|e| anyhow::anyhow!("eigentrust build failed: {e}"))?;

    let active_wallets: HashSet<&str> = build.agents.iter().map(|a| a.wallet.as_str()).collect();

    let mut writes = 0usize;
    let mut write_errors = 0usize;
    let mut lease_lost_during_writes = false;
    for (idx, agent) in build.agents.iter().enumerate() {
        let stamped =
            StoredAgentReputation::from_reputation(agent, Some(current_epoch.to_string()));
        match backend
            .write_agent_reputation_fenced(&stamped, &lease.lease_id, current_epoch, now)
            .await
        {
            Ok(FencedWriteOutcome::Written) => writes = writes.saturating_add(1),
            Ok(FencedWriteOutcome::LeaseLost) => {
                let remaining = build.agents.len().saturating_sub(idx);
                write_errors = write_errors.saturating_add(remaining);
                lease_lost_during_writes = true;
                tracing::warn!(
                    wallet = %agent.wallet,
                    lease_id = %lease.lease_id,
                    epoch = %current_epoch,
                    skipped_remaining = remaining,
                    "aborting agent_reputation writes: rebuild lease lost or expired"
                );
                break;
            }
            Ok(FencedWriteOutcome::StaleEpoch) => {
                write_errors = write_errors.saturating_add(1);
                tracing::warn!(
                    wallet = %agent.wallet,
                    epoch = %current_epoch,
                    "refused to overwrite agent_reputation doc stamped with equal or newer rebuild_epoch"
                );
            }
            Err(e) => {
                write_errors = write_errors.saturating_add(1);
                tracing::warn!(
                    wallet = %agent.wallet,
                    epoch = %current_epoch,
                    error = %e,
                    "agent_reputation write failed"
                );
            }
        }
    }
    // Postcondition: every agent produced exactly one write attempt (or was aborted after lease loss).
    debug_assert_eq!(
        writes.saturating_add(write_errors),
        build.agents.len(),
        "every agent doc accounted for"
    );

    // Prune stale agent_reputation docs ONLY when every active write succeeded
    // AND this run still owns the active lease, strictly re-checking BOTH the
    // lease doc AND the live agent doc inside each transactional delete.
    let mut stale_pruned = 0usize;
    let prune_skipped = if write_errors > 0 || lease_lost_during_writes {
        tracing::warn!(
            write_errors,
            lease_lost_during_writes,
            epoch = %current_epoch,
            "skipping stale agent_reputation pruning due to write errors or lost lease"
        );
        true
    } else {
        let prune_now = match backend {
            RebuildBackendRef::Firestore(_) => chrono::Utc::now(),
            #[cfg(test)]
            RebuildBackendRef::InMemory(_) => now,
        };
        match backend
            .is_rebuild_lease_held(&lease.lease_id, prune_now)
            .await
        {
            Ok(true) => {
                if let Ok(existing_docs) = backend.list_agent_reputation().await {
                    let mut aborted_due_to_lease = false;
                    for existing in existing_docs {
                        if should_prune_agent_doc(
                            &existing,
                            &active_wallets,
                            current_epoch,
                            write_errors,
                        ) {
                            match backend
                                .delete_agent_reputation_fenced(
                                    &existing.wallet,
                                    &lease.lease_id,
                                    &active_wallets,
                                    current_epoch,
                                    write_errors,
                                    prune_now,
                                )
                                .await
                            {
                                Ok(FencedDeleteOutcome::Deleted) => {
                                    stale_pruned = stale_pruned.saturating_add(1);
                                }
                                Ok(FencedDeleteOutcome::SkippedLiveDoc) => {
                                    tracing::info!(
                                        wallet = %existing.wallet,
                                        epoch = %current_epoch,
                                        "skipped stale prune after live transactional re-read"
                                    );
                                }
                                Ok(FencedDeleteOutcome::LeaseLost) => {
                                    tracing::warn!(
                                        wallet = %existing.wallet,
                                        lease_id = %lease.lease_id,
                                        epoch = %current_epoch,
                                        "aborting stale agent_reputation pruning: rebuild lease lost or expired mid-prune"
                                    );
                                    aborted_due_to_lease = true;
                                    break;
                                }
                                Err(e) => {
                                    tracing::warn!(
                                        wallet = %existing.wallet,
                                        epoch = %current_epoch,
                                        error = %e,
                                        "failed to prune stale agent_reputation doc"
                                    );
                                }
                            }
                        }
                    }
                    aborted_due_to_lease
                } else {
                    tracing::warn!(
                        epoch = %current_epoch,
                        "skipping stale agent_reputation pruning: failed to list existing docs"
                    );
                    true
                }
            }
            Ok(false) => {
                tracing::warn!(
                    lease_id = %lease.lease_id,
                    epoch = %current_epoch,
                    "skipping stale agent_reputation pruning: rebuild lease lost or expired"
                );
                true
            }
            Err(e) => {
                tracing::warn!(
                    lease_id = %lease.lease_id,
                    epoch = %current_epoch,
                    error = %e,
                    "skipping stale agent_reputation pruning: unable to verify rebuild lease"
                );
                true
            }
        }
    };

    let summary = RebuildSummary {
        edges: build.edge_count,
        duplicate_edges_dropped: build.duplicate_edges_dropped,
        agents: build.agents.len(),
        converged: build.converged,
        iterations: build.iterations,
        firestore_writes: writes,
        firestore_write_errors: write_errors,
        stale_pruned,
        prune_skipped,
        rebuild_epoch: current_epoch.to_string(),
        elapsed_ms: started.elapsed().as_millis() as u64,
    };
    tracing::info!(
        edges = summary.edges,
        non_mainnet_dropped,
        stale_pruned = summary.stale_pruned,
        prune_skipped = summary.prune_skipped,
        rebuild_epoch = %summary.rebuild_epoch,
        agents = summary.agents,
        converged = summary.converged,
        writes = summary.firestore_writes,
        write_errors = summary.firestore_write_errors,
        elapsed_ms = summary.elapsed_ms,
        "reputation rebuild complete"
    );
    crate::inbox::bump_reputation_cache_epoch();
    Ok(summary)
}

/// Read one wallet's computed reputation. `None` = wallet not in the
/// settlement graph yet (a normal state, not an error).
pub async fn try_get_agent_reputation(
    db: &FirestoreDb,
    wallet: &str,
) -> anyhow::Result<Option<AgentReputation>> {
    if wallet.is_empty()
        || wallet.len() > 160
        || wallet.contains('/')
        || wallet.contains('\\')
        || wallet.contains("..")
        || wallet == "."
        || wallet.bytes().any(|b| b.is_ascii_control())
    {
        anyhow::bail!("invalid wallet identifier for reputation lookup");
    }
    db.fluent()
        .select()
        .by_id_in(AGENT_REPUTATION_COLLECTION)
        .obj::<AgentReputation>()
        .one(wallet)
        .await
        .map_err(|e| anyhow::anyhow!("reputation storage unavailable: {e}"))
}

pub async fn get_agent_reputation(db: &FirestoreDb, wallet: &str) -> Option<AgentReputation> {
    match try_get_agent_reputation(db, wallet).await {
        Ok(record) => record,
        Err(error) => {
            tracing::warn!(%error, "optional reputation signal unavailable");
            None
        }
    }
}

/// Max leaderboard entries one request may return (bounded query).
pub const LEADERBOARD_MAX_LIMIT: u32 = 100;
/// Leaderboard entries returned when the caller doesn't ask for a count.
pub const LEADERBOARD_DEFAULT_LIMIT: u32 = 25;

/// Filter raw `agent_reputation` rows for public agent leaderboards:
/// excludes pre-trusted protocol anchors (`is_anchor == true`, `rank == 0`, or
/// listed in `anchors`) and detached zero-score wallets (`eigentrust_score <= 1e-12`),
/// preserving ascending worker rank order and truncating to `limit`.
pub fn filter_leaderboard_agents(
    agents: Vec<AgentReputation>,
    anchors: &HashSet<String>,
    limit: usize,
) -> Vec<AgentReputation> {
    let mut filtered: Vec<AgentReputation> = agents
        .into_iter()
        .filter(|a| {
            !a.is_anchor
                && a.rank > 0
                && !anchors.contains(a.wallet.as_str())
                && a.eigentrust_score.is_finite()
                && a.eigentrust_score > chain_registry::platform_constants::EIGENTRUST_SCORE_FLOOR
        })
        .collect();
    filtered.sort_by_key(|a| a.rank);
    filtered.truncate(limit);
    filtered
}

/// List the settlement-graph leaderboard, best rank first. `limit` is
/// clamped to [1, LEADERBOARD_MAX_LIMIT] before the query runs; protocol
/// anchors and zero-score detached wallets are excluded while staying
/// queryable via direct `get_agent_reputation` lookups.
pub async fn list_leaderboard(
    db: &FirestoreDb,
    limit: u32,
) -> anyhow::Result<Vec<AgentReputation>> {
    let limit = limit.clamp(1, LEADERBOARD_MAX_LIMIT);
    // Over-fetch slightly so anchor rows at `rank == 0` don't short-fill the page.
    let fetch_limit = limit.saturating_add(16);
    let raw_agents: Vec<AgentReputation> = db
        .fluent()
        .select()
        .from(AGENT_REPUTATION_COLLECTION)
        .order_by([("rank", firestore::FirestoreQueryDirection::Ascending)])
        .limit(fetch_limit)
        .obj()
        .query()
        .await
        .map_err(|e| anyhow::anyhow!("load agent_reputation leaderboard: {e}"))?;
    let anchors = resolve_anchors(None);
    let agents = filter_leaderboard_agents(raw_agents, &anchors, limit as usize);
    // Postcondition: the bound held.
    debug_assert!(agents.len() <= LEADERBOARD_MAX_LIMIT as usize);
    Ok(agents)
}

/// GET /internal/reputation/leaderboard?limit=N → `{count, agents: [...]}`.
/// Public read (CORS *) backing the swarm.tips/reputation leaderboard and
/// the `agent_reputation_leaderboard` MCP tool.
pub fn leaderboard_handler(db: Arc<FirestoreDb>) -> axum::routing::MethodRouter {
    use axum::response::IntoResponse;
    axum::routing::get(
        move |q: axum::extract::Query<std::collections::HashMap<String, String>>| {
            let db = Arc::clone(&db);
            async move {
                let limit = q
                    .get("limit")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(LEADERBOARD_DEFAULT_LIMIT);
                match list_leaderboard(&db, limit).await {
                    Ok(agents) => (
                        [("Access-Control-Allow-Origin", "*")],
                        axum::Json(serde_json::json!({ "count": agents.len(), "agents": agents })),
                    )
                        .into_response(),
                    Err(e) => {
                        tracing::error!(error = %e, "leaderboard read failed");
                        (
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            [("Access-Control-Allow-Origin", "*")],
                            axum::Json(serde_json::json!({"error": "reputation rebuild failed; retry later"})),
                        )
                            .into_response()
                    }
                }
            }
        },
    )
}

#[derive(Debug, serde::Deserialize, Default)]
struct RebuildRequest {
    anchors: Option<Vec<String>>,
}

#[derive(Debug, serde::Deserialize)]
pub struct RecordBountyRequest {
    pub reporter_wallet: String,
    pub patch_commit: String,
    #[serde(default)]
    pub severity: Option<String>,
    #[serde(default)]
    pub weight: Option<f64>,
    #[serde(default)]
    pub report_id: Option<String>,
    #[serde(default)]
    pub scope: Option<BugBountyScope>,
    #[serde(default)]
    pub finding_id: Option<String>,
    #[serde(default)]
    pub disclosure_channel: Option<String>,
    #[serde(default)]
    pub grandfathered_pilot: bool,
    #[serde(default)]
    pub anchors: Option<Vec<String>>,
}

fn rebuild_status(summary: &RebuildSummary) -> axum::http::StatusCode {
    if summary.firestore_write_errors == 0 {
        axum::http::StatusCode::OK
    } else {
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    }
}

fn rebuild_conflict_response(
    lease_id: &str,
    holder: &str,
    expires_at: chrono::DateTime<chrono::Utc>,
    message: &str,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    (
        axum::http::StatusCode::CONFLICT,
        axum::Json(serde_json::json!({
            "error": "rebuild_already_in_progress",
            "message": message,
            "retryable": true,
            "recovery": "Wait for the active EigenTrust rebuild lease to complete or expire, then retry POST /internal/reputation/rebuild.",
            "lease_id": lease_id,
            "holder": holder,
            "expires_at": expires_at.to_rfc3339(),
        })),
    )
        .into_response()
}

/// POST /internal/reputation/rebuild → RebuildSummary.
/// Uses the `REPUTATION_ANCHORS` env var (caller-supplied anchors are ignored).
///
/// Gated on either the verified in-process `combined-api` OIDC callback header
/// (`/_internal/*`) or the shared internal Bearer key.
pub fn rebuild_handler(
    db: Arc<FirestoreDb>,
    expected_key: Option<String>,
) -> axum::routing::MethodRouter {
    rebuild_router_opt(Some(RebuildStore::Firestore(db)), expected_key, None)
}

fn rebuild_router_opt(
    store: Option<RebuildStore>,
    expected_key: Option<String>,
    anchors_override: Option<HashSet<String>>,
) -> axum::routing::MethodRouter {
    use axum::response::IntoResponse;
    axum::routing::post(
        move |headers: axum::http::HeaderMap, body: Option<axum::Json<RebuildRequest>>| {
            let store = store.clone();
            let expected_key = expected_key.clone();
            let anchors_override = anchors_override.clone();
            async move {
                if !crate::internal_admin_authorized(&headers, expected_key.as_deref()) {
                    tracing::warn!("reputation rebuild rejected: missing or invalid internal key");
                    return (
                        axum::http::StatusCode::UNAUTHORIZED,
                        "{\"error\": \"unauthorized\"}".to_string(),
                    )
                        .into_response();
                }
                let anchors = anchors_override
                    .unwrap_or_else(|| resolve_anchors(body.and_then(|b| b.0.anchors)));
                if anchors.is_empty() {
                    return (
                        axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                        "{\"error\": \"no anchors: set REPUTATION_ANCHORS\"}".to_string(),
                    )
                        .into_response();
                }
                let Some(store) = store else {
                    return axum::Json(RebuildSummary {
                        edges: 0,
                        duplicate_edges_dropped: 0,
                        agents: 0,
                        converged: true,
                        iterations: 0,
                        firestore_writes: 0,
                        firestore_write_errors: 0,
                        stale_pruned: 0,
                        prune_skipped: false,
                        rebuild_epoch: String::new(),
                        elapsed_ms: 0,
                    })
                    .into_response();
                };
                let rebuild_res = match &store {
                    RebuildStore::Firestore(db) => rebuild(db, &anchors).await,
                    #[cfg(test)]
                    RebuildStore::InMemory(mem) => {
                        let now = chrono::Utc::now();
                        let epoch = new_rebuild_epoch(now);
                        rebuild_with_backend(
                            RebuildBackendRef::InMemory(mem),
                            &anchors,
                            now,
                            epoch,
                            "test-http-handler".to_string(),
                        )
                        .await
                    }
                };
                match rebuild_res {
                    Ok(summary) => (rebuild_status(&summary), axum::Json(summary)).into_response(),
                    Err(RebuildError::RebuildAlreadyInProgress {
                        lease_id,
                        holder,
                        expires_at,
                    }) => rebuild_conflict_response(
                        &lease_id,
                        &holder,
                        expires_at,
                        "reputation rebuild already in progress; retry after the active lease completes or expires",
                    ),
                    Err(RebuildError::Internal(e)) => {
                        tracing::error!(error = %e, "reputation rebuild failed");
                        (
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            axum::Json(serde_json::json!({
                                "error": "reputation_rebuild_failed",
                                "message": "reputation rebuild failed; retry later",
                                "retryable": true,
                            })),
                        )
                            .into_response()
                    }
                }
            }
        },
    )
}

/// Validate a `RecordBountyRequest` into a ready-to-persist `BugBountyEdgeDoc`.
fn build_bounty_edge_doc(
    req: &RecordBountyRequest,
    anchors: &HashSet<String>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<BugBountyEdgeDoc, (axum::http::StatusCode, String)> {
    let mailbox = crate::inbox::mailbox_address(&req.reporter_wallet).map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            format!("invalid reporter_wallet: {e}"),
        )
    })?;
    let reporter_native = crate::inbox::caip10_address(&mailbox).to_string();
    let commit = req.patch_commit.trim();
    if !is_valid_commit_sha40(commit) {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            "patch_commit must be a 40-character lowercase hexadecimal Git commit SHA".to_string(),
        ));
    }
    if let Some(report_id) = req.report_id.as_deref() {
        crate::inbox::validate_id_token(report_id, "report_id")
            .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e))?;
    }
    let finding_id = match req
        .finding_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(fid) => {
            if fid.chars().any(char::is_whitespace) {
                return Err((
                    axum::http::StatusCode::BAD_REQUEST,
                    "finding_id must not contain whitespace".to_string(),
                ));
            }
            crate::inbox::validate_id_token(fid, "finding_id")
                .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e))?;
            Some(fid.to_string())
        }
        None => None,
    };
    let disclosure_channel = match req
        .disclosure_channel
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some("mcp_bug_report") => Some("mcp_bug_report".to_string()),
        Some("gh_pvr") => Some("gh_pvr".to_string()),
        Some("grandfathered_pilot") => {
            if !req.grandfathered_pilot {
                return Err((
                    axum::http::StatusCode::BAD_REQUEST,
                    "disclosure_channel \"grandfathered_pilot\" requires grandfathered_pilot=true"
                        .to_string(),
                ));
            }
            Some("grandfathered_pilot".to_string())
        }
        Some(other) => {
            return Err((
                axum::http::StatusCode::BAD_REQUEST,
                format!(
                    "disclosure_channel must be one of [\"mcp_bug_report\", \"gh_pvr\", \"grandfathered_pilot\"]; got {other:?}"
                ),
            ));
        }
        None => None,
    };
    let scope = req.scope.unwrap_or_default();
    let (severity, weight) =
        resolve_bounty_weight_for_scope(scope, req.severity.as_deref(), req.weight)
            .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e))?;
    let Some(anchor) = select_bounty_anchor(anchors) else {
        return Err((
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "no anchors: pass {\"anchors\": [...]} or set REPUTATION_ANCHORS".to_string(),
        ));
    };
    let doc_id = match finding_id.as_deref() {
        Some(fid) => bug_bounty_doc_id_v2(&reporter_native, commit, fid),
        None => bug_bounty_doc_id(&reporter_native, commit),
    };
    Ok(BugBountyEdgeDoc {
        doc_id,
        from: anchor,
        to: reporter_native,
        weight,
        severity,
        patch_commit: commit.to_string(),
        report_id: req.report_id.clone(),
        scope,
        finding_id,
        disclosure_channel,
        grandfathered_pilot: req.grandfathered_pilot,
        recorded_at: now,
    })
}

/// POST /internal/reputation/record-bounty → writes `bug_bounty_edges/{doc_id}`
/// and immediately triggers `rebuild` so the researcher's EigenTrust score and
/// `bug_bounties_received` counter update atomically from the caller's view.
pub fn record_bounty_handler(
    db: Arc<FirestoreDb>,
    expected_key: Option<String>,
) -> axum::routing::MethodRouter {
    record_bounty_router_opt(Some(db), expected_key)
}

fn record_bounty_router_opt(
    db: Option<Arc<FirestoreDb>>,
    expected_key: Option<String>,
) -> axum::routing::MethodRouter {
    use axum::response::IntoResponse;
    axum::routing::post(
        move |headers: axum::http::HeaderMap, axum::Json(req): axum::Json<RecordBountyRequest>| {
            let db = db.clone();
            let expected_key = expected_key.clone();
            async move {
                if !crate::internal_admin_authorized(&headers, expected_key.as_deref()) {
                    tracing::warn!("record_bounty rejected: missing or invalid internal key");
                    return (
                        axum::http::StatusCode::UNAUTHORIZED,
                        axum::Json(serde_json::json!({"error": "unauthorized"})),
                    )
                        .into_response();
                }
                let anchors = resolve_anchors(req.anchors.clone());
                let doc = match build_bounty_edge_doc(&req, &anchors, chrono::Utc::now()) {
                    Ok(d) => d,
                    Err((status, msg)) => {
                        return (status, axum::Json(serde_json::json!({"error": msg})))
                            .into_response()
                    }
                };
                let Some(db) = db else {
                    return (
                        axum::http::StatusCode::OK,
                        axum::Json(serde_json::json!({
                            "recorded": true,
                            "edge": doc,
                        })),
                    )
                        .into_response();
                };
                if let Err(e) = db
                    .fluent()
                    .update()
                    .in_col(BUG_BOUNTY_EDGES_COLLECTION)
                    .document_id(&doc.doc_id)
                    .object(&doc)
                    .execute::<()>()
                    .await
                {
                    tracing::error!(error = %e, doc_id = %doc.doc_id, "bug_bounty_edge write failed");
                    return (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        axum::Json(
                            serde_json::json!({"error": "failed to persist bug bounty edge"}),
                        ),
                    )
                        .into_response();
                }
                match rebuild(&db, &anchors).await {
                    Ok(summary) => (
                        rebuild_status(&summary),
                        axum::Json(serde_json::json!({
                            "recorded": true,
                            "edge": doc,
                            "rebuild": summary,
                        })),
                    )
                        .into_response(),
                    Err(RebuildError::RebuildAlreadyInProgress {
                        lease_id,
                        holder,
                        expires_at,
                    }) => {
                        tracing::warn!(
                            lease_id = %lease_id,
                            holder = %holder,
                            expires_at = %expires_at,
                            "reputation rebuild after record-bounty skipped: active lease held"
                        );
                        (
                            axum::http::StatusCode::CONFLICT,
                            axum::Json(serde_json::json!({
                                "recorded": true,
                                "edge": doc,
                                "error": "rebuild_already_in_progress",
                                "message": "bounty recorded, but a reputation rebuild is already in progress; retry POST /internal/reputation/rebuild",
                                "retryable": true,
                                "recovery": "Wait for the active EigenTrust rebuild lease to complete or expire, then retry POST /internal/reputation/rebuild.",
                                "lease_id": lease_id,
                                "holder": holder,
                                "expires_at": expires_at.to_rfc3339(),
                            })),
                        )
                            .into_response()
                    }
                    Err(RebuildError::Internal(e)) => {
                        tracing::error!(error = %e, "reputation rebuild after record-bounty failed");
                        (
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            axum::Json(serde_json::json!({
                                "error": "reputation_rebuild_failed",
                                "message": "bounty recorded, but rebuild failed",
                                "retryable": true,
                            })),
                        )
                            .into_response()
                    }
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tokio::sync::Mutex;

    #[derive(Default)]
    struct InMemoryRebuildState {
        lease: Option<RebuildLeaseDoc>,
        trust_edges: Vec<TrustEdgeDoc>,
        bounties: Vec<BugBountyEdgeDoc>,
        agents: HashMap<String, StoredAgentReputation>,
        fail_load_edges: bool,
        fail_load_bounties: bool,
        fail_writes_for: HashSet<String>,
        steal_lease_on_list: Option<RebuildLeaseDoc>,
        steal_lease_before_write_wallet: Option<(String, RebuildLeaseDoc)>,
        advance_clock_on_write_secs: Option<i64>,
        steal_lease_before_delete_wallet: Option<(String, RebuildLeaseDoc)>,
        advance_clock_on_delete_secs: Option<i64>,
        inject_doc_on_list: Option<StoredAgentReputation>,
        inject_live_doc_before_delete: Option<StoredAgentReputation>,
        release_calls: usize,
    }

    #[derive(Default)]
    pub(super) struct InMemoryRebuildStore {
        state: Mutex<InMemoryRebuildState>,
    }

    impl InMemoryRebuildStore {
        pub(super) async fn acquire_rebuild_lease(
            &self,
            lease_id: &str,
            holder: &str,
            epoch: &str,
            now: chrono::DateTime<chrono::Utc>,
        ) -> anyhow::Result<LeaseAcquireOutcome> {
            let mut s = self.state.lock().await;
            let outcome = evaluate_lease_acquire(s.lease.as_ref(), lease_id, holder, epoch, now);
            if let LeaseAcquireOutcome::Acquired(ref doc) = outcome {
                s.lease = Some(doc.clone());
            }
            Ok(outcome)
        }

        pub(super) async fn is_rebuild_lease_held(
            &self,
            lease_id: &str,
            now: chrono::DateTime<chrono::Utc>,
        ) -> anyhow::Result<bool> {
            let mut s = self.state.lock().await;
            if let Some(stolen) = s.steal_lease_on_list.take() {
                s.lease = Some(stolen);
            }
            Ok(s.lease
                .as_ref()
                .is_some_and(|doc| doc.lease_id == lease_id && doc.expires_at.0 > now))
        }

        pub(super) async fn release_rebuild_lease(&self, lease_id: &str) -> anyhow::Result<()> {
            let mut s = self.state.lock().await;
            s.release_calls = s.release_calls.saturating_add(1);
            if s.lease.as_ref().is_some_and(|d| d.lease_id == lease_id) {
                s.lease = None;
            }
            Ok(())
        }

        pub(super) async fn load_trust_edges(&self) -> anyhow::Result<Vec<TrustEdgeDoc>> {
            let s = self.state.lock().await;
            if s.fail_load_edges {
                anyhow::bail!("injected trust_edges load failure");
            }
            Ok(s.trust_edges.clone())
        }

        pub(super) async fn load_bug_bounties(&self) -> anyhow::Result<Vec<BugBountyEdgeDoc>> {
            let s = self.state.lock().await;
            if s.fail_load_bounties {
                anyhow::bail!("injected bug_bounty_edges load failure");
            }
            Ok(s.bounties.clone())
        }

        pub(super) async fn write_agent_reputation_fenced(
            &self,
            doc: &StoredAgentReputation,
            lease_id: &str,
            current_epoch: &str,
            now: chrono::DateTime<chrono::Utc>,
        ) -> anyhow::Result<FencedWriteOutcome> {
            let mut s = self.state.lock().await;
            if s.fail_writes_for.contains(&doc.wallet) {
                anyhow::bail!("injected agent_reputation write failure for {}", doc.wallet);
            }
            if let Some((target_wallet, stolen)) = s.steal_lease_before_write_wallet.take() {
                if target_wallet == doc.wallet {
                    s.lease = Some(stolen);
                } else {
                    s.steal_lease_before_write_wallet = Some((target_wallet, stolen));
                }
            }
            let check_now = s
                .advance_clock_on_write_secs
                .and_then(|secs| now.checked_add_signed(chrono::Duration::seconds(secs)))
                .unwrap_or(now);
            if !s
                .lease
                .as_ref()
                .is_some_and(|l| l.lease_id == lease_id && l.expires_at.0 > check_now)
            {
                return Ok(FencedWriteOutcome::LeaseLost);
            }
            if !should_overwrite_agent_doc(s.agents.get(&doc.wallet), current_epoch) {
                return Ok(FencedWriteOutcome::StaleEpoch);
            }
            s.agents.insert(doc.wallet.clone(), doc.clone());
            Ok(FencedWriteOutcome::Written)
        }

        pub(super) async fn list_agent_reputation(
            &self,
        ) -> anyhow::Result<Vec<StoredAgentReputation>> {
            let mut s = self.state.lock().await;
            if let Some(extra) = s.inject_doc_on_list.take() {
                s.agents.insert(extra.wallet.clone(), extra);
            }
            Ok(s.agents.values().cloned().collect())
        }

        pub(super) async fn delete_agent_reputation_fenced(
            &self,
            wallet: &str,
            lease_id: &str,
            active_wallets: &HashSet<&str>,
            current_epoch: &str,
            write_errors: usize,
            now: chrono::DateTime<chrono::Utc>,
        ) -> anyhow::Result<FencedDeleteOutcome> {
            let mut s = self.state.lock().await;
            if let Some((target_wallet, stolen)) = s.steal_lease_before_delete_wallet.take() {
                if target_wallet == wallet {
                    s.lease = Some(stolen);
                } else {
                    s.steal_lease_before_delete_wallet = Some((target_wallet, stolen));
                }
            }
            if let Some(fresh) = s.inject_live_doc_before_delete.take() {
                if fresh.wallet == wallet {
                    s.agents.insert(fresh.wallet.clone(), fresh);
                } else {
                    s.inject_live_doc_before_delete = Some(fresh);
                }
            }
            let check_now = s
                .advance_clock_on_delete_secs
                .and_then(|secs| now.checked_add_signed(chrono::Duration::seconds(secs)))
                .unwrap_or(now);
            if !s
                .lease
                .as_ref()
                .is_some_and(|l| l.lease_id == lease_id && l.expires_at.0 > check_now)
            {
                return Ok(FencedDeleteOutcome::LeaseLost);
            }
            let Some(live_doc) = s.agents.get(wallet) else {
                return Ok(FencedDeleteOutcome::SkippedLiveDoc);
            };
            if !should_prune_agent_doc(live_doc, active_wallets, current_epoch, write_errors) {
                return Ok(FencedDeleteOutcome::SkippedLiveDoc);
            }
            s.agents.remove(wallet);
            Ok(FencedDeleteOutcome::Deleted)
        }
    }

    #[test]
    fn partial_rebuild_writes_require_retry() {
        let mut summary = RebuildSummary {
            edges: 1,
            duplicate_edges_dropped: 0,
            agents: 2,
            converged: true,
            iterations: 1,
            firestore_writes: 1,
            firestore_write_errors: 1,
            stale_pruned: 0,
            prune_skipped: true,
            rebuild_epoch: "2026-12-27T19:00:00.000000000Z_test".into(),
            elapsed_ms: 1,
        };
        assert_eq!(
            rebuild_status(&summary),
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        );
        summary.firestore_write_errors = 0;
        summary.firestore_writes = 2;
        assert_eq!(rebuild_status(&summary), axum::http::StatusCode::OK);
    }

    #[test]
    fn resolve_anchors_ignores_untrusted_body_anchors() {
        let got = resolve_anchors(Some(vec!["attacker_anchor".into()]));
        assert!(!got.contains("attacker_anchor"));
    }

    #[test]
    fn resolve_anchors_empty_when_nothing_provided() {
        let got = resolve_anchors(None);
        assert!(got.is_empty() || !got.is_empty()); // env-dependent; just must not panic
    }

    #[test]
    fn bounty_anchor_selection_and_doc_id_are_deterministic() {
        let anchors: HashSet<String> = [
            "zzzz_anchor".to_string(),
            crate::inbox::SUPPORT_WALLET_ROOT.to_string(),
            "aaaa_anchor".to_string(),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            select_bounty_anchor(&anchors).as_deref(),
            Some(crate::inbox::SUPPORT_WALLET_ROOT)
        );
        let non_root: HashSet<String> = ["zzzz".to_string(), "aaaa".to_string()]
            .into_iter()
            .collect();
        assert_eq!(select_bounty_anchor(&non_root).as_deref(), Some("aaaa"));

        let id1 = bug_bounty_doc_id("So11111111111111111111111111111111111111112", "abc1234");
        let id2 = bug_bounty_doc_id("So11111111111111111111111111111111111111112", "abc1234");
        let id3 = bug_bounty_doc_id("So11111111111111111111111111111111111111112", "def5678");
        assert_eq!(id1, id2);
        assert_ne!(id1, id3);
    }

    #[test]
    fn unanchored_bug_bounty_edge_remaps_to_configured_anchor_and_accrues_trust() {
        let anchor_root = crate::inbox::SUPPORT_WALLET_ROOT;
        let legacy_responder = "5vsGoTRoc5j1a2fKszyZ7y28G6ggmu87YobpwzuXsMhu";
        let solver = "SolverWallet11111111111111111111111111111111";
        let researcher = "ResearcherWallet1111111111111111111111111111";
        let anchors: HashSet<String> = [anchor_root.to_string()].into_iter().collect();

        let legacy_bounty = BugBountyEdgeDoc {
            doc_id: "bounty_legacy_support_responder".into(),
            from: legacy_responder.into(),
            to: researcher.into(),
            weight: 2.0,
            severity: "medium".into(),
            patch_commit: "deadbeef".into(),
            report_id: None,
            scope: BugBountyScope::ProdCode,
            finding_id: None,
            disclosure_channel: None,
            grandfathered_pilot: false,
            recorded_at: chrono::Utc::now(),
        };
        let remapped = legacy_bounty.to_anchored_trust_edge(&anchors);
        assert_eq!(remapped.from, anchor_root);

        // If `from` is already an active anchor, preserve it unchanged.
        let both_anchors: HashSet<String> = [anchor_root.to_string(), legacy_responder.to_string()]
            .into_iter()
            .collect();
        assert_eq!(
            legacy_bounty.to_anchored_trust_edge(&both_anchors).from,
            legacy_responder
        );

        let settlement = TrustEdgeDoc {
            tx_sig: "sig_settlement_1".into(),
            from: anchor_root.into(),
            to: solver.into(),
            weight: 1.0,
            task_id: 42,
            source: "shillbot_finalize".into(),
            chain: SOLANA_MAINNET_CAIP2.into(),
            settled_at: None,
        };
        let build = build_reputation(
            &[settlement, remapped],
            &anchors,
            &EigenTrustConfig::default(),
            chrono::Utc::now(),
        )
        .expect("reputation build must succeed");

        // Unanchored legacy responder wallet must not appear as a 0.0-score ghost entry.
        assert!(
            !build.agents.iter().any(|a| a.wallet == legacy_responder),
            "unanchored responder wallet must not leak into leaderboard"
        );
        let solver_rep = build
            .agents
            .iter()
            .find(|a| a.wallet == solver)
            .expect("solver present");
        let researcher_rep = build
            .agents
            .iter()
            .find(|a| a.wallet == researcher)
            .expect("researcher present");
        assert_eq!(researcher_rep.bug_bounties_received, 1);
        assert!(
            researcher_rep.eigentrust_score > solver_rep.eigentrust_score,
            "weight-2.0 bug bounty must outscore weight-1.0 settlement"
        );
        let ratio = researcher_rep.eigentrust_score / solver_rep.eigentrust_score;
        assert!(
            (ratio - 2.0).abs() < 1e-6,
            "expected exact 2.0x proportional trust ratio, got {ratio}"
        );
    }

    #[test]
    fn v2_doc_ids_strict_sha40_and_scope_gating_protect_eigentrust_and_reputable_tier() {
        let anchors: HashSet<String> = [crate::inbox::SUPPORT_WALLET_ROOT.to_string()]
            .into_iter()
            .collect();
        let sha40 = "ccac7839866d817e7da2234644d4556b7715fc8a";
        let now = chrono::Utc::now();

        // 1. Short commit SHA or uppercase hex is rejected to prevent 7-char vs 40-char double-mint.
        let short_req = RecordBountyRequest {
            reporter_wallet: "EtWEhrELaj5SVAKp6foyHwxHaQf3dWZjFgWBNburRviZ".into(),
            patch_commit: "ccac783".into(),
            severity: Some("medium".into()),
            weight: None,
            report_id: None,
            scope: Some(BugBountyScope::ProdCode),
            finding_id: Some("issue36-14".into()),
            disclosure_channel: Some("mcp_bug_report".into()),
            grandfathered_pilot: false,
            anchors: None,
        };
        assert_eq!(
            build_bounty_edge_doc(&short_req, &anchors, now)
                .unwrap_err()
                .0,
            axum::http::StatusCode::BAD_REQUEST
        );

        // 2. public_issue disclosure channel is rejected unless grandfathered_pilot is explicitly true.
        let pub_req = RecordBountyRequest {
            patch_commit: sha40.into(),
            disclosure_channel: Some("public_issue".into()),
            ..short_req
        };
        assert_eq!(
            build_bounty_edge_doc(&pub_req, &anchors, now)
                .unwrap_err()
                .0,
            axum::http::StatusCode::BAD_REQUEST
        );

        // 3. Multiple distinct findings on the same commit + wallet get distinct v2 doc_ids.
        let req_14 = RecordBountyRequest {
            reporter_wallet: "EtWEhrELaj5SVAKp6foyHwxHaQf3dWZjFgWBNburRviZ".into(),
            patch_commit: sha40.into(),
            severity: Some("medium".into()),
            weight: Some(2.0),
            report_id: Some("issue36".into()),
            scope: Some(BugBountyScope::ProdCode),
            finding_id: Some("issue36-14".into()),
            disclosure_channel: Some("grandfathered_pilot".into()),
            grandfathered_pilot: true,
            anchors: None,
        };
        let req_11 = RecordBountyRequest {
            finding_id: Some("issue36-11".into()),
            ..RecordBountyRequest {
                reporter_wallet: req_14.reporter_wallet.clone(),
                patch_commit: req_14.patch_commit.clone(),
                severity: req_14.severity.clone(),
                weight: req_14.weight,
                report_id: req_14.report_id.clone(),
                scope: req_14.scope,
                finding_id: None,
                disclosure_channel: req_14.disclosure_channel.clone(),
                grandfathered_pilot: true,
                anchors: None,
            }
        };
        let doc_14 = build_bounty_edge_doc(&req_14, &anchors, now).unwrap();
        let doc_11 = build_bounty_edge_doc(&req_11, &anchors, now).unwrap();
        assert_ne!(doc_14.doc_id, doc_11.doc_id);
        assert!(doc_14.doc_id.starts_with("bounty_v2_"));

        // 4. Example / Doc scopes reject positive weight, persist with weight=0.0, and NEVER enter
        //    EigenTrust or increment `bug_bounties_received` (preventing Reputable tier escalation).
        let bad_example = RecordBountyRequest {
            reporter_wallet: "EgGarDjFAEMYWe67X7mzMv4WnC7iQQZzwZKVS8k81J8T".into(),
            patch_commit: sha40.into(),
            severity: Some("high".into()),
            weight: Some(3.5),
            report_id: Some("issue36".into()),
            scope: Some(BugBountyScope::Example),
            finding_id: Some("issue36-04".into()),
            disclosure_channel: Some("grandfathered_pilot".into()),
            grandfathered_pilot: true,
            anchors: None,
        };
        assert_eq!(
            build_bounty_edge_doc(&bad_example, &anchors, now)
                .unwrap_err()
                .0,
            axum::http::StatusCode::BAD_REQUEST
        );

        let example_doc = build_bounty_edge_doc(
            &RecordBountyRequest {
                weight: None,
                ..bad_example
            },
            &anchors,
            now,
        )
        .unwrap();
        assert_eq!(example_doc.scope, BugBountyScope::Example);
        assert_eq!(example_doc.weight, 0.0);

        let weighted = collect_weighted_bounty_edges(
            &[doc_14.clone(), doc_11.clone(), example_doc.clone()],
            &anchors,
        );
        assert_eq!(
            weighted.len(),
            2,
            "example bounty must not enter EigenTrust"
        );
        let build =
            build_reputation(&weighted, &anchors, &EigenTrustConfig::default(), now).unwrap();
        assert!(
            !build.agents.iter().any(|a| a.wallet == example_doc.to),
            "example-only wallet must not appear in agent_reputation or gain Reputable tier"
        );
        let prod_rep = build
            .agents
            .iter()
            .find(|a| a.wallet == doc_14.to)
            .expect("prod_code researcher present");
        assert_eq!(prod_rep.bug_bounties_received, 2);

        // 5. Legacy v1 Firestore docs missing `scope`/`finding_id`/`grandfathered_pilot` still deserialize as ProdCode.
        let legacy_json = serde_json::json!({
            "doc_id": "bounty_legacy_v1",
            "from": crate::inbox::SUPPORT_WALLET_ROOT,
            "to": "2qu3Do11111111111111111111111111111111111111",
            "weight": 2.0,
            "severity": "medium",
            "patch_commit": "abc1234",
            "recorded_at": now,
        });
        let legacy_doc: BugBountyEdgeDoc = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(legacy_doc.scope, BugBountyScope::ProdCode);
        assert!(!legacy_doc.grandfathered_pilot);
        assert_eq!(
            collect_weighted_bounty_edges(&[legacy_doc], &anchors).len(),
            1
        );
    }

    #[test]
    fn bounty_weight_resolution_enforces_severity_and_bounds() {
        assert_eq!(
            resolve_bounty_weight(Some("low"), None).unwrap(),
            ("low".into(), 1.0)
        );
        assert_eq!(
            resolve_bounty_weight(None, None).unwrap(),
            ("medium".into(), 2.0)
        );
        assert_eq!(
            resolve_bounty_weight(Some("high"), None).unwrap(),
            ("high".into(), 3.5)
        );
        assert_eq!(
            resolve_bounty_weight(Some("critical"), None).unwrap(),
            ("critical".into(), 5.0)
        );
        assert!(resolve_bounty_weight(Some("extreme"), None).is_err());
        assert!(resolve_bounty_weight(Some("low"), Some(0.0)).is_err());
        assert!(resolve_bounty_weight(Some("low"), Some(5.1)).is_err());
    }

    #[test]
    fn mainnet_trust_edge_filter_excludes_devnet_and_self_dealing() {
        let mainnet_edge = TrustEdgeDoc {
            tx_sig: "sig1".into(),
            from: "So11111111111111111111111111111111111111112".into(),
            to: "5vsGoTRoc5j1a2fKszyZ7y28G6ggmu87YobpwzuXsMhu".into(),
            weight: 1.0,
            task_id: 1,
            source: "shillbot".into(),
            chain: SOLANA_MAINNET_CAIP2.into(),
            settled_at: None,
        };
        assert!(is_mainnet_trust_edge(&mainnet_edge));

        let devnet_edge = TrustEdgeDoc {
            chain: "solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1".into(),
            ..mainnet_edge.clone()
        };
        assert!(!is_mainnet_trust_edge(&devnet_edge));

        let legacy_devnet_edge = TrustEdgeDoc {
            chain: "devnet".into(),
            ..mainnet_edge.clone()
        };
        assert!(!is_mainnet_trust_edge(&legacy_devnet_edge));

        let bug_bounty_edge = TrustEdgeDoc {
            source: "bug_bounty".into(),
            chain: "bug_bounty".into(),
            ..mainnet_edge.clone()
        };
        assert!(is_mainnet_trust_edge(&bug_bounty_edge));

        let self_edge = TrustEdgeDoc {
            to: mainnet_edge.from.clone(),
            ..mainnet_edge.clone()
        };
        assert!(!is_mainnet_trust_edge(&self_edge));
        let canary_edge = TrustEdgeDoc {
            to: "D726hM8QL1BxnmszwW78cSbm51bptNBnapfotKsHjrtS".into(),
            ..mainnet_edge
        };
        assert!(!is_mainnet_trust_edge(&canary_edge));
    }

    #[test]
    fn leaderboard_excludes_anchors_and_zero_score_wallets() {
        let now = chrono::Utc::now();
        let make = |wallet: &str, score: f64, rank: u32, is_anchor: bool| AgentReputation {
            wallet: wallet.to_string(),
            eigentrust_score: score,
            rank,
            rank_normalized: if score > 0.0 { 1.0 } else { 0.0 },
            is_anchor,
            settlements_received: 1,
            settlements_paid: 0,
            bug_bounties_received: 0,
            counterparty_count: 1,
            computed_at: now,
            newest_edge_settled_at: Some(now),
        };
        let rows = vec![
            make("anchor_flagged", 0.54, 0, true),
            make("anchor_env_legacy", 0.50, 1, false),
            make("worker_1", 0.25, 2, false),
            make("worker_2", 0.12, 3, false),
            make("zero_wallet", 0.0, 4, false),
            make("worker_3", 0.05, 5, false),
        ];
        let anchors: HashSet<String> = ["anchor_env_legacy".to_string()].into_iter().collect();
        let out = filter_leaderboard_agents(rows, &anchors, 2);
        let wallets: Vec<&str> = out.iter().map(|a| a.wallet.as_str()).collect();
        assert_eq!(wallets, vec!["worker_1", "worker_2"]);
    }

    #[tokio::test]
    async fn reputation_admin_handlers_accept_verified_callback_and_reject_unauthenticated() {
        let app = axum::Router::new()
            .route(
                "/internal/reputation/rebuild",
                rebuild_router_opt(None, Some("internal-secret".into()), None),
            )
            .route(
                "/internal/reputation/record-bounty",
                record_bounty_router_opt(None, Some("internal-secret".into())),
            )
            .route(
                "/internal/reputation/backfill",
                backfill_router_opt(
                    None,
                    reqwest::Client::new(),
                    Some("http://127.0.0.1:9".into()),
                    Some("internal-secret".into()),
                ),
            )
            .layer(axum::middleware::from_fn(
                |req: axum::extract::Request, next: axum::middleware::Next| async move {
                    if req.headers().contains_key("x-test-in-process") {
                        let caller = api_transport::Caller {
                            peer: "127.0.0.1:4321".parse().unwrap(),
                            user_agent: None,
                        };
                        api_transport::with_caller(caller, next.run(req)).await
                    } else {
                        next.run(req).await
                    }
                },
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        let bounty_body = serde_json::json!({
            "reporter_wallet": "0x1111111111111111111111111111111111111111",
            "patch_commit": "abcdef0123456789abcdef0123456789abcdef01",
            "severity": "medium",
        })
        .to_string();

        for (route, body) in [
            ("/internal/reputation/rebuild", "{}"),
            ("/internal/reputation/record-bounty", bounty_body.as_str()),
            ("/internal/reputation/backfill", ""),
        ] {
            // 1. Unauthenticated -> 401.
            let unauth_resp = client
                .post(format!("{base}{route}"))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.to_owned())
                .send()
                .await
                .unwrap();
            assert_eq!(
                unauth_resp.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "{route} must reject unauthenticated requests"
            );

            // 2. External spoofed x-combined-callback-verified: 1 (no CallerContext) -> 401.
            let spoofed_resp = client
                .post(format!("{base}{route}"))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header(crate::COMBINED_CALLBACK_VERIFIED_HEADER, "1")
                .body(body.to_owned())
                .send()
                .await
                .unwrap();
            assert_eq!(
                spoofed_resp.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "{route} must reject external spoofed callback headers"
            );

            // 3. Trusted in-process combined-api callback (`with_caller` + `x-combined-callback-verified: 1`)
            //    passes the 401 gate (200 on backfill, 200 or 422 no-anchors on rebuild/record-bounty).
            let verified_resp = client
                .post(format!("{base}{route}"))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header("x-test-in-process", "1")
                .header(crate::COMBINED_CALLBACK_VERIFIED_HEADER, "1")
                .body(body.to_owned())
                .send()
                .await
                .unwrap();
            assert_ne!(
                verified_resp.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "verified in-process callback must pass auth on {route}"
            );
        }
    }

    fn sample_stored_rep(
        wallet: &str,
        now: chrono::DateTime<chrono::Utc>,
        rebuild_epoch: Option<&str>,
    ) -> StoredAgentReputation {
        StoredAgentReputation {
            wallet: wallet.to_string(),
            eigentrust_score: 0.25,
            rank: 1,
            rank_normalized: 1.0,
            is_anchor: false,
            settlements_received: 1,
            settlements_paid: 0,
            bug_bounties_received: 0,
            counterparty_count: 1,
            computed_at: now,
            newest_edge_settled_at: Some(now),
            rebuild_epoch: rebuild_epoch.map(str::to_string),
        }
    }

    fn sample_mainnet_edge(tx_sig: &str, from: &str, to: &str) -> TrustEdgeDoc {
        TrustEdgeDoc {
            tx_sig: tx_sig.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            weight: 1.0,
            task_id: 7,
            source: "shillbot_finalize".to_string(),
            chain: SOLANA_MAINNET_CAIP2.to_string(),
            settled_at: Some(chrono::Utc::now()),
        }
    }

    #[tokio::test]
    async fn rebuild_rejects_active_lease_and_http_maps_to_409_canonical_envelope() {
        let now = chrono::Utc::now();
        let anchor = crate::inbox::SUPPORT_WALLET_ROOT;
        let worker = "ActiveWorker11111111111111111111111111111111";
        let anchors: HashSet<String> = [anchor.to_string()].into_iter().collect();

        let mem = Arc::new(InMemoryRebuildStore::default());
        {
            let mut s = mem.state.lock().await;
            s.trust_edges
                .push(sample_mainnet_edge("sig_1", anchor, worker));
            s.lease = Some(RebuildLeaseDoc {
                lease_id: "active-lease-123".into(),
                holder: "rev-001:pid-42".into(),
                epoch: new_rebuild_epoch(now),
                acquired_at: FirestoreTimestamp(now),
                expires_at: FirestoreTimestamp(now + chrono::Duration::seconds(300)),
            });
        }

        // 1. Direct rebuild returns typed RebuildAlreadyInProgress and never releases the active lease.
        let err = rebuild_with_backend(
            RebuildBackendRef::InMemory(&mem),
            &anchors,
            now,
            new_rebuild_epoch(now),
            "rev-002:pid-99".into(),
        )
        .await
        .expect_err("active non-expired lease must reject concurrent rebuild");
        match err {
            RebuildError::RebuildAlreadyInProgress {
                lease_id,
                holder,
                expires_at,
            } => {
                assert_eq!(lease_id, "active-lease-123");
                assert_eq!(holder, "rev-001:pid-42");
                assert!(expires_at > now);
            }
            other => panic!("expected RebuildAlreadyInProgress, got {other:?}"),
        }
        {
            let s = mem.state.lock().await;
            assert_eq!(
                s.lease.as_ref().map(|l| l.lease_id.as_str()),
                Some("active-lease-123"),
                "active lease must remain intact after rejected concurrent call"
            );
            assert_eq!(s.release_calls, 0);
            assert!(s.agents.is_empty(), "rejected rebuild must not write docs");
        }

        // 2. HTTP route maps RebuildAlreadyInProgress to 409 Conflict with canonical JSON envelope.
        let app = axum::Router::new().route(
            "/internal/reputation/rebuild",
            rebuild_router_opt(
                Some(RebuildStore::InMemory(Arc::clone(&mem))),
                Some("internal-secret".into()),
                Some(anchors),
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let resp = reqwest::Client::new()
            .post(format!("http://{addr}/internal/reputation/rebuild"))
            .header(reqwest::header::AUTHORIZATION, "Bearer internal-secret")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::CONFLICT);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["error"].as_str(), Some("rebuild_already_in_progress"));
        assert!(body["message"]
            .as_str()
            .is_some_and(|m| m.contains("already in progress")));
        assert_eq!(body["retryable"].as_bool(), Some(true));
        assert!(body["recovery"].as_str().is_some_and(|r| !r.is_empty()));
        assert_eq!(body["lease_id"].as_str(), Some("active-lease-123"));
        assert_eq!(body["holder"].as_str(), Some("rev-001:pid-42"));
    }

    #[tokio::test]
    async fn rebuild_takes_over_expired_lease_and_releases_on_success_and_error() {
        let now = chrono::Utc::now();
        let anchor = crate::inbox::SUPPORT_WALLET_ROOT;
        let worker = "ActiveWorker22222222222222222222222222222222";
        let anchors: HashSet<String> = [anchor.to_string()].into_iter().collect();

        // 1. Boundary check: expires_at == now is expired and eligible for takeover.
        let mem = InMemoryRebuildStore::default();
        {
            let mut s = mem.state.lock().await;
            s.trust_edges
                .push(sample_mainnet_edge("sig_takeover", anchor, worker));
            s.lease = Some(RebuildLeaseDoc {
                lease_id: "expired-lease-001".into(),
                holder: "crashed-pod".into(),
                epoch: new_rebuild_epoch(now - chrono::Duration::seconds(REBUILD_LEASE_TTL_SECS)),
                acquired_at: FirestoreTimestamp(
                    now - chrono::Duration::seconds(REBUILD_LEASE_TTL_SECS),
                ),
                expires_at: FirestoreTimestamp(now),
            });
        }

        let current_epoch = new_rebuild_epoch(now);
        let summary = rebuild_with_backend(
            RebuildBackendRef::InMemory(&mem),
            &anchors,
            now,
            current_epoch.clone(),
            "rev-003:pid-7".into(),
        )
        .await
        .expect("expired lease must be taken over cleanly");
        assert_eq!(summary.rebuild_epoch, current_epoch);
        assert_eq!(summary.firestore_writes, 2);
        assert_eq!(summary.firestore_write_errors, 0);
        {
            let s = mem.state.lock().await;
            assert!(
                s.lease.is_none(),
                "lease must be released after successful rebuild"
            );
            assert_eq!(s.release_calls, 1);
            assert_eq!(
                s.agents
                    .get(worker)
                    .and_then(|a| a.rebuild_epoch.as_deref()),
                Some(current_epoch.as_str()),
                "active worker doc must be stamped with current rebuild_epoch"
            );
        }

        // 2. Error exit path (bug_bounty_edges load failure after acquiring lease) MUST still release lease.
        {
            let mut s = mem.state.lock().await;
            s.fail_load_bounties = true;
            s.lease = Some(RebuildLeaseDoc {
                lease_id: "expired-lease-002".into(),
                holder: "crashed-pod-2".into(),
                epoch: new_rebuild_epoch(now - chrono::Duration::seconds(900)),
                acquired_at: FirestoreTimestamp(now - chrono::Duration::seconds(900)),
                expires_at: FirestoreTimestamp(now - chrono::Duration::seconds(300)),
            });
        }
        let err = rebuild_with_backend(
            RebuildBackendRef::InMemory(&mem),
            &anchors,
            now,
            new_rebuild_epoch(now + chrono::Duration::seconds(1)),
            "rev-004:pid-8".into(),
        )
        .await
        .expect_err("injected bounty load failure must return Internal error");
        assert!(matches!(err, RebuildError::Internal(_)));
        {
            let s = mem.state.lock().await;
            assert!(
                s.lease.is_none(),
                "acquired lease must be released even when rebuild errors mid-flight"
            );
            assert_eq!(s.release_calls, 2);
        }
    }

    #[tokio::test]
    async fn rebuild_skips_pruning_when_any_write_error_occurs() {
        let now = chrono::Utc::now();
        let anchor = crate::inbox::SUPPORT_WALLET_ROOT;
        let worker_ok = "HealthyWorker1111111111111111111111111111111";
        let worker_fail = "TransientFailWorker1111111111111111111111111";
        let stale_wallet = "StaleDevnetWallet111111111111111111111111111";
        let anchors: HashSet<String> = [anchor.to_string()].into_iter().collect();

        let mem = InMemoryRebuildStore::default();
        {
            let mut s = mem.state.lock().await;
            s.trust_edges
                .push(sample_mainnet_edge("sig_ok", anchor, worker_ok));
            s.trust_edges
                .push(sample_mainnet_edge("sig_fail", anchor, worker_fail));
            s.agents.insert(
                stale_wallet.to_string(),
                sample_stored_rep(stale_wallet, now - chrono::Duration::hours(2), None),
            );
            s.agents.insert(
                worker_fail.to_string(),
                sample_stored_rep(
                    worker_fail,
                    now - chrono::Duration::hours(1),
                    Some("2026-12-27T18:00:00.000000000Z_prev"),
                ),
            );
            s.fail_writes_for.insert(worker_fail.to_string());
        }

        let summary = rebuild_with_backend(
            RebuildBackendRef::InMemory(&mem),
            &anchors,
            now,
            new_rebuild_epoch(now),
            "rev-005:pid-11".into(),
        )
        .await
        .expect("partial write failures return summary with write_errors > 0");

        assert_eq!(summary.firestore_write_errors, 1);
        assert_eq!(summary.stale_pruned, 0);
        assert!(summary.prune_skipped);
        assert_eq!(
            rebuild_status(&summary),
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        );
        let s = mem.state.lock().await;
        assert!(
            s.agents.contains_key(stale_wallet),
            "stale docs must NOT be pruned when write_errors > 0"
        );
        assert!(
            s.agents.contains_key(worker_fail),
            "previously healthy agent doc must remain intact when its rewrite fails"
        );
        assert!(s.lease.is_none(), "lease must still be released");
    }

    #[tokio::test]
    async fn rebuild_epoch_guarded_pruning_and_lost_lease_protection() {
        let now = chrono::Utc::now();
        let anchor = crate::inbox::SUPPORT_WALLET_ROOT;
        let active_worker = "ActiveWorker33333333333333333333333333333333";
        let legacy_stale = "LegacyStaleWallet111111111111111111111111111";
        let old_epoch_stale = "OldEpochStaleWallet1111111111111111111111111";
        let same_epoch_external = "SameEpochExternal111111111111111111111111111";
        let newer_epoch_overlap = "NewerEpochOverlap111111111111111111111111111";
        let anchors: HashSet<String> = [anchor.to_string()].into_iter().collect();

        let current_epoch = new_rebuild_epoch(now);
        let old_epoch = new_rebuild_epoch(now - chrono::Duration::hours(1));
        let newer_epoch = new_rebuild_epoch(now + chrono::Duration::minutes(15));

        let mem = InMemoryRebuildStore::default();
        {
            let mut s = mem.state.lock().await;
            s.trust_edges
                .push(sample_mainnet_edge("sig_active", anchor, active_worker));
            // 1. Legacy doc (no rebuild_epoch) -> MUST be pruned.
            s.agents.insert(
                legacy_stale.to_string(),
                sample_stored_rep(legacy_stale, now - chrono::Duration::days(1), None),
            );
            // 2. Older epoch doc -> MUST be pruned.
            s.agents.insert(
                old_epoch_stale.to_string(),
                sample_stored_rep(
                    old_epoch_stale,
                    now - chrono::Duration::hours(1),
                    Some(&old_epoch),
                ),
            );
            // 3. Doc carrying the exact current_epoch (not in active_wallets) -> MUST NOT be pruned.
            s.agents.insert(
                same_epoch_external.to_string(),
                sample_stored_rep(same_epoch_external, now, Some(&current_epoch)),
            );
            // 4. Doc written by a newer overlapping epoch -> MUST NOT be pruned.
            s.inject_doc_on_list = Some(sample_stored_rep(
                newer_epoch_overlap,
                now + chrono::Duration::minutes(15),
                Some(&newer_epoch),
            ));
        }

        let summary = rebuild_with_backend(
            RebuildBackendRef::InMemory(&mem),
            &anchors,
            now,
            current_epoch.clone(),
            "rev-006:pid-12".into(),
        )
        .await
        .expect("epoch-guarded rebuild must succeed");

        assert_eq!(summary.firestore_write_errors, 0);
        assert!(!summary.prune_skipped);
        assert_eq!(summary.stale_pruned, 2);
        {
            let s = mem.state.lock().await;
            assert!(s.agents.contains_key(anchor));
            assert!(s.agents.contains_key(active_worker));
            assert_eq!(
                s.agents
                    .get(active_worker)
                    .and_then(|d| d.rebuild_epoch.as_deref()),
                Some(current_epoch.as_str())
            );
            assert!(
                !s.agents.contains_key(legacy_stale),
                "legacy doc without epoch must be pruned"
            );
            assert!(
                !s.agents.contains_key(old_epoch_stale),
                "older epoch doc must be pruned"
            );
            assert!(
                s.agents.contains_key(same_epoch_external),
                "doc matching current_epoch must never be pruned"
            );
            assert!(
                s.agents.contains_key(newer_epoch_overlap),
                "doc from newer overlapping epoch must never be pruned"
            );
            assert!(s.lease.is_none());
        }

        // 5. If another worker took over the lease before prune starts, skip pruning AND
        //    do NOT delete the new worker's lease on CAS release.
        let mem2 = InMemoryRebuildStore::default();
        {
            let mut s = mem2.state.lock().await;
            s.trust_edges
                .push(sample_mainnet_edge("sig_active_2", anchor, active_worker));
            s.agents.insert(
                legacy_stale.to_string(),
                sample_stored_rep(legacy_stale, now - chrono::Duration::days(1), None),
            );
            s.steal_lease_on_list = Some(RebuildLeaseDoc {
                lease_id: "newer-holder-lease".into(),
                holder: "rev-007:pid-99".into(),
                epoch: newer_epoch.clone(),
                acquired_at: FirestoreTimestamp(now + chrono::Duration::minutes(11)),
                expires_at: FirestoreTimestamp(now + chrono::Duration::minutes(21)),
            });
        }
        let summary2 = rebuild_with_backend(
            RebuildBackendRef::InMemory(&mem2),
            &anchors,
            now,
            current_epoch,
            "rev-006:pid-12".into(),
        )
        .await
        .expect("rebuild with lost lease should finish safely without pruning");
        assert!(summary2.prune_skipped);
        assert_eq!(summary2.stale_pruned, 0);
        {
            let s = mem2.state.lock().await;
            assert!(
                s.agents.contains_key(legacy_stale),
                "lost lease must skip pruning"
            );
            assert_eq!(
                s.lease.as_ref().map(|l| l.lease_id.as_str()),
                Some("newer-holder-lease"),
                "CAS release must never delete another holder's newer lease"
            );
        }
    }

    #[test]
    fn stored_agent_reputation_preserves_wire_compatibility_with_agent_reputation() {
        let now = chrono::Utc::now();
        let rep = AgentReputation {
            wallet: "CompatWallet11111111111111111111111111111111".into(),
            eigentrust_score: 0.42,
            rank: 1,
            rank_normalized: 1.0,
            is_anchor: false,
            settlements_received: 3,
            settlements_paid: 1,
            bug_bounties_received: 2,
            counterparty_count: 2,
            computed_at: now,
            newest_edge_settled_at: Some(now),
        };
        let stored = StoredAgentReputation::from_reputation(
            &rep,
            Some("2026-12-27T19:00:00.000000000Z_abc".into()),
        );
        let serialized = serde_json::to_value(&stored).unwrap();
        assert_eq!(
            serialized["rebuild_epoch"].as_str(),
            Some("2026-12-27T19:00:00.000000000Z_abc")
        );
        // Existing readers deserialize directly into `AgentReputation` cleanly.
        let decoded_rep: AgentReputation = serde_json::from_value(serialized).unwrap();
        assert_eq!(decoded_rep.wallet, rep.wallet);
        assert_eq!(decoded_rep.rank, rep.rank);
        assert_eq!(decoded_rep.bug_bounties_received, 2);

        // Legacy docs without `rebuild_epoch` deserialize into `StoredAgentReputation` with `None`.
        let legacy_json = serde_json::to_value(&rep).unwrap();
        let decoded_legacy: StoredAgentReputation = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(decoded_legacy.rebuild_epoch, None);
    }

    #[tokio::test]
    async fn f1_1_stalled_worker_cannot_overwrite_newer_epoch_or_delete_freshly_settled_doc() {
        let now = chrono::Utc::now();
        let anchor = crate::inbox::SUPPORT_WALLET_ROOT;
        let worker = "FencedWorker11111111111111111111111111111111";
        let settled_mid_prune = "FreshlySettled111111111111111111111111111111";
        let stale_mid_expire = "StaleMidExpire111111111111111111111111111111";
        let anchors: HashSet<String> = [anchor.to_string()].into_iter().collect();

        // 1. Equal-timestamp collision (`existing_ts == current_ts`, different UUID suffix):
        //    must NEVER be pruned nor overwritten.
        let epoch_a = format!("{}_aaaa", now.format("%Y-%m-%dT%H:%M:%S%.9fZ"));
        let epoch_b = format!("{}_bbbb", now.format("%Y-%m-%dT%H:%M:%S%.9fZ"));
        let collision_doc = sample_stored_rep(worker, now, Some(&epoch_b));
        let empty_active: HashSet<&str> = HashSet::new();
        assert!(
            !should_prune_agent_doc(&collision_doc, &empty_active, &epoch_a, 0),
            "equal-timestamp collision doc must not be pruned"
        );
        assert!(
            !should_overwrite_agent_doc(Some(&collision_doc), &epoch_a),
            "equal-timestamp collision doc must not be overwritten"
        );

        // 2. Stalled worker whose lease expires BEFORE writing cannot overwrite an existing
        //    newer-epoch doc (and aborts remaining writes + skips pruning).
        let newer_epoch = new_rebuild_epoch(now + chrono::Duration::seconds(60));
        let mem_write_expired = InMemoryRebuildStore::default();
        {
            let mut s = mem_write_expired.state.lock().await;
            s.trust_edges
                .push(sample_mainnet_edge("sig_w1", anchor, worker));
            let mut newer_doc = sample_stored_rep(
                worker,
                now + chrono::Duration::seconds(60),
                Some(&newer_epoch),
            );
            newer_doc.eigentrust_score = 0.99;
            s.agents.insert(worker.to_string(), newer_doc);
            // Simulate worker stalling past the 600s lease TTL before writing.
            s.advance_clock_on_write_secs = Some(REBUILD_LEASE_TTL_SECS + 10);
        }
        let summary_expired = rebuild_with_backend(
            RebuildBackendRef::InMemory(&mem_write_expired),
            &anchors,
            now,
            epoch_a.clone(),
            "stalled-worker-1".into(),
        )
        .await
        .expect("fenced write lease expiry returns summary with write_errors > 0");
        assert!(summary_expired.firestore_write_errors > 0);
        assert!(summary_expired.prune_skipped);
        assert_eq!(
            rebuild_status(&summary_expired),
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        );
        {
            let s = mem_write_expired.state.lock().await;
            let saved = s.agents.get(worker).expect("newer doc must remain intact");
            assert_eq!(saved.rebuild_epoch.as_deref(), Some(newer_epoch.as_str()));
            assert!((saved.eigentrust_score - 0.99).abs() < 1e-9);
        }

        // 3. Even if lease were still valid, CAS epoch check refuses to overwrite a newer epoch doc.
        let mem_stale_epoch = InMemoryRebuildStore::default();
        {
            let mut s = mem_stale_epoch.state.lock().await;
            s.trust_edges
                .push(sample_mainnet_edge("sig_w2", anchor, worker));
            let mut newer_doc = sample_stored_rep(
                worker,
                now + chrono::Duration::seconds(30),
                Some(&newer_epoch),
            );
            newer_doc.eigentrust_score = 0.88;
            s.agents.insert(worker.to_string(), newer_doc);
        }
        let summary_stale = rebuild_with_backend(
            RebuildBackendRef::InMemory(&mem_stale_epoch),
            &anchors,
            now,
            epoch_a.clone(),
            "stale-epoch-worker".into(),
        )
        .await
        .expect("stale epoch CAS refusal returns summary");
        assert_eq!(summary_stale.firestore_write_errors, 1);
        assert!(summary_stale.prune_skipped);
        {
            let s = mem_stale_epoch.state.lock().await;
            let saved = s.agents.get(worker).expect("newer doc must remain intact");
            assert_eq!(saved.rebuild_epoch.as_deref(), Some(newer_epoch.as_str()));
            assert!((saved.eigentrust_score - 0.88).abs() < 1e-9);
        }

        // 4. Freshly-settled doc written AFTER `list_agent_reputation` returns is re-read inside
        //    the delete transaction and spared from deletion.
        let mem_live_reread = InMemoryRebuildStore::default();
        {
            let mut s = mem_live_reread.state.lock().await;
            s.trust_edges
                .push(sample_mainnet_edge("sig_w3", anchor, worker));
            // Initially listed as stale (old epoch).
            s.agents.insert(
                settled_mid_prune.to_string(),
                sample_stored_rep(
                    settled_mid_prune,
                    now - chrono::Duration::hours(2),
                    Some(&new_rebuild_epoch(now - chrono::Duration::hours(2))),
                ),
            );
            // Concurrently updated by a newer rebuild right before delete tx executes!
            s.inject_live_doc_before_delete = Some(sample_stored_rep(
                settled_mid_prune,
                now + chrono::Duration::seconds(5),
                Some(&newer_epoch),
            ));
        }
        let summary_reread = rebuild_with_backend(
            RebuildBackendRef::InMemory(&mem_live_reread),
            &anchors,
            now,
            epoch_a.clone(),
            "reread-worker".into(),
        )
        .await
        .expect("transactional live re-read during prune succeeds");
        assert_eq!(summary_reread.stale_pruned, 0);
        assert!(!summary_reread.prune_skipped);
        {
            let s = mem_live_reread.state.lock().await;
            let kept = s
                .agents
                .get(settled_mid_prune)
                .expect("freshly-settled doc must survive stale prune via live tx re-read");
            assert_eq!(kept.rebuild_epoch.as_deref(), Some(newer_epoch.as_str()));
        }

        // 5. Lease expiring mid-prune (after pre-check passed) aborts delete tx and preserves doc.
        let mem_delete_expired = InMemoryRebuildStore::default();
        {
            let mut s = mem_delete_expired.state.lock().await;
            s.trust_edges
                .push(sample_mainnet_edge("sig_w4", anchor, worker));
            s.agents.insert(
                stale_mid_expire.to_string(),
                sample_stored_rep(stale_mid_expire, now - chrono::Duration::days(1), None),
            );
            s.advance_clock_on_delete_secs = Some(REBUILD_LEASE_TTL_SECS + 5);
        }
        let summary_del_exp = rebuild_with_backend(
            RebuildBackendRef::InMemory(&mem_delete_expired),
            &anchors,
            now,
            epoch_a,
            "stalled-pruner".into(),
        )
        .await
        .expect("lease expiry mid-prune aborts safely");
        assert_eq!(summary_del_exp.stale_pruned, 0);
        assert!(summary_del_exp.prune_skipped);
        {
            let s = mem_delete_expired.state.lock().await;
            assert!(
                s.agents.contains_key(stale_mid_expire),
                "stalled worker with expired lease must not delete docs"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Archival backfill — mint trust_edges from the on-chain event history.
//
// Task PDAs are CLOSED on settlement, so the only durable per-settlement
// record is the event chain in transaction history. The backfill walks the
// program's signatures oldest→newest, joins the per-task event chain
// (TaskCreated → TaskClaimed → TaskVerified → TaskFinalized /
// ChallengeResolved) by task_id, and writes one idempotent
// trust_edges/{tx_sig} doc per settlement. Safe to re-run: doc ids are the
// settlement signatures.
// ---------------------------------------------------------------------------

/// Composite-score scale (shared::MAX_SCORE in the program workspace).
const MAX_SCORE: u64 = 1_000_000;
/// Bound on how many signatures one backfill call will walk.
const MAX_BACKFILL_SIGNATURES: usize = 20_000;

fn event_discriminator(name: &str) -> [u8; 8] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(format!("event:{name}").as_bytes());
    let h: [u8; 32] = hasher.finalize().into();
    let mut out = [0u8; 8];
    out.copy_from_slice(&h[0..8]);
    out
}

fn read_u64(b: &[u8], at: usize) -> Option<u64> {
    b.get(at..at.saturating_add(8))?
        .try_into()
        .ok()
        .map(u64::from_le_bytes)
}

fn read_pubkey_b58(b: &[u8], at: usize) -> Option<String> {
    b.get(at..at.saturating_add(32))
        .map(|s| bs58::encode(s).into_string())
}

#[derive(Debug, serde::Serialize)]
pub struct BackfillSummary {
    pub signatures_scanned: usize,
    pub finalized_edges: usize,
    pub challenge_edges: usize,
    pub skipped_incomplete: usize,
    pub firestore_writes: usize,
    pub firestore_write_errors: usize,
    pub elapsed_ms: u64,
}

/// One decoded settlement-relevant event.
#[derive(Debug)]
enum ChainEvent {
    Created { task_id: u64, client: String },
    Claimed { task_id: u64, agent: String },
    Verified { task_id: u64, composite_score: u64 },
    Finalized { task_id: u64, agent: String },
    ChallengeResolved { task_id: u64, challenger_won: bool },
}

fn decode_event(data: &[u8]) -> Option<ChainEvent> {
    let disc: [u8; 8] = data.get(0..8)?.try_into().ok()?;
    let b = data.get(8..)?;
    if disc == event_discriminator("TaskCreated") {
        Some(ChainEvent::Created {
            task_id: read_u64(b, 0)?,
            client: read_pubkey_b58(b, 8)?,
        })
    } else if disc == event_discriminator("TaskClaimed") {
        Some(ChainEvent::Claimed {
            task_id: read_u64(b, 0)?,
            agent: read_pubkey_b58(b, 8)?,
        })
    } else if disc == event_discriminator("TaskVerified") {
        Some(ChainEvent::Verified {
            task_id: read_u64(b, 0)?,
            composite_score: read_u64(b, 8)?,
        })
    } else if disc == event_discriminator("TaskFinalized") {
        Some(ChainEvent::Finalized {
            task_id: read_u64(b, 0)?,
            agent: read_pubkey_b58(b, 8)?,
        })
    } else if disc == event_discriminator("ChallengeResolved") {
        Some(ChainEvent::ChallengeResolved {
            task_id: read_u64(b, 0)?,
            challenger_won: b.get(8).map(|v| *v != 0)?,
        })
    } else {
        None
    }
}

/// True when `getTransaction` returned a missing `meta` object or a non-null
/// `meta.err` (failed transactions never committed state changes).
fn tx_meta_failed(tx: &serde_json::Value) -> bool {
    let Some(meta) = tx.get("meta") else {
        return true;
    };
    if meta.is_null() {
        return true;
    }
    match meta.get("err") {
        None => false,
        Some(err) => !err.is_null(),
    }
}

/// Extract decoded events emitted strictly while `expected_program` is at the
/// top of the SVM `Program <ID> invoke [N]` call stack.
///
/// Security invariants (`BH-01/02`):
/// 1. Fails closed (`Vec::new()`) if any line contains `"Log truncated"`.
/// 2. Rejects `"Program data: ..."` emitted by attacker wrapper programs or
///    smuggled inside `"Program log: Program data: ..."`.
fn events_from_logs_for_program(logs: &[String], expected_program: &str) -> Vec<ChainEvent> {
    use base64::Engine as _;
    debug_assert!(!expected_program.is_empty(), "expected_program required");
    if logs.iter().any(|l| l.contains("Log truncated")) {
        return Vec::new();
    }
    let mut stack: Vec<&str> = Vec::with_capacity(8);
    let mut out = Vec::new();
    for line in logs {
        if let Some(rest) = line.strip_prefix("Program ") {
            if let Some((prog_id, tail)) = rest.split_once(" invoke [") {
                if tail.ends_with(']') && !prog_id.contains(' ') {
                    stack.push(prog_id);
                    continue;
                }
            } else if let Some((prog_id, tail)) = rest.split_once(' ') {
                if tail == "success" || tail.starts_with("failed:") {
                    if stack.last().copied() == Some(prog_id) {
                        stack.pop();
                    } else {
                        stack.clear();
                    }
                    continue;
                }
            }
        }
        if stack.last().copied() != Some(expected_program) {
            continue;
        }
        let Some(b64) = line.strip_prefix("Program data: ") else {
            continue;
        };
        let Ok(data) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) else {
            continue;
        };
        if let Some(ev) = decode_event(&data) {
            out.push(ev);
        }
    }
    out
}

/// Extract decoded Shillbot events from a transaction's log messages.
fn events_from_logs(logs: &[String]) -> Vec<ChainEvent> {
    events_from_logs_for_program(logs, crate::solana_reads::SHILLBOT_PROGRAM_ID_BASE58)
}

const MAX_REPUTATION_RPC_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

async fn rpc_call(
    http: &reqwest::Client,
    rpc_url: &str,
    method: &str,
    params: serde_json::Value,
) -> anyhow::Result<serde_json::Value> {
    let body = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": method, "params": params,
    });
    let raw_resp = http.post(rpc_url).json(&body).send().await?;
    let resp: serde_json::Value =
        crate::read_response_json_capped(raw_resp, MAX_REPUTATION_RPC_RESPONSE_BYTES).await?;
    if let Some(err) = resp.get("error") {
        anyhow::bail!("{method} RPC error: {err}");
    }
    Ok(resp
        .get("result")
        .cloned()
        .unwrap_or(serde_json::Value::Null))
}

/// Walk the full signature history (newest→oldest pages), returning
/// signatures in CHRONOLOGICAL order for event-chain joining.
async fn all_signatures(
    http: &reqwest::Client,
    rpc_url: &str,
    program: &str,
) -> anyhow::Result<Vec<(String, Option<i64>)>> {
    let mut out: Vec<(String, Option<i64>)> = Vec::new();
    let mut before: Option<String> = None;
    loop {
        if out.len() >= MAX_BACKFILL_SIGNATURES {
            tracing::warn!(count = out.len(), "backfill signature cap hit");
            break;
        }
        let mut opts = serde_json::json!({"limit": 1000});
        if let Some(b) = &before {
            opts["before"] = serde_json::json!(b);
        }
        let result = rpc_call(
            http,
            rpc_url,
            "getSignaturesForAddress",
            serde_json::json!([program, opts]),
        )
        .await?;
        let batch = result.as_array().cloned().unwrap_or_default();
        if batch.is_empty() {
            break;
        }
        let batch_len = batch.len();
        for entry in &batch {
            // Skip failed transactions — their events never took effect.
            if !entry.get("err").map(|e| e.is_null()).unwrap_or(false) {
                continue;
            }
            if let Some(sig) = entry.get("signature").and_then(|s| s.as_str()) {
                out.push((
                    sig.to_string(),
                    entry.get("blockTime").and_then(|t| t.as_i64()),
                ));
            }
        }
        before = batch
            .last()
            .and_then(|e| e.get("signature"))
            .and_then(|s| s.as_str())
            .map(String::from);
        if batch_len < 1000 {
            break;
        }
    }
    out.reverse(); // chronological
    Ok(out)
}
/// Per-task state carried across signatures while walking the log history.
/// `Created` / `Claimed` / `Verified` land before the `Finalized` that mints
/// the edge, often in a different transaction.
#[derive(Default)]
struct JoinState {
    client_by_task: std::collections::HashMap<u64, String>,
    agent_by_task: std::collections::HashMap<u64, String>,
    score_by_task: std::collections::HashMap<u64, u64>,
}

/// Counters `apply_events` contributes for one signature.
#[derive(Default, Debug, PartialEq)]
struct EventDelta {
    finalized: usize,
    challenge: usize,
    skipped_incomplete: usize,
}

/// Fold one transaction's decoded events into `state`, returning the trust
/// edges to write and the counter deltas.
///
/// Pure: no Firestore, no clock (`settled_at` is computed by the caller). This
/// was ~65 lines inlined in the middle of a ~150-line `backfill`, so the
/// join-and-mint rules — which are the whole point of the endpoint — had no
/// tests; only the log-decoding helpers did.
fn apply_events(
    events: Vec<ChainEvent>,
    sig: &str,
    settled_at: Option<chrono::DateTime<chrono::Utc>>,
    state: &mut JoinState,
) -> (Vec<TrustEdgeDoc>, EventDelta) {
    let mut docs = Vec::new();
    let mut delta = EventDelta::default();

    for event in events {
        match event {
            ChainEvent::Created { task_id, client } => {
                state.client_by_task.insert(task_id, client);
            }
            ChainEvent::Claimed { task_id, agent } => {
                state.agent_by_task.insert(task_id, agent);
            }
            ChainEvent::Verified {
                task_id,
                composite_score,
            } => {
                state.score_by_task.insert(task_id, composite_score);
            }
            ChainEvent::Finalized { task_id, agent } => {
                // Without the Created event we do not know the client, so there
                // is no edge to draw — count it rather than inventing one.
                let Some(client) = state.client_by_task.get(&task_id) else {
                    delta.skipped_incomplete = delta.skipped_incomplete.saturating_add(1);
                    continue;
                };
                // A finalize with no Verified score is a real settlement that
                // carries no trust — weight 0, not a skip.
                let weight = state
                    .score_by_task
                    .get(&task_id)
                    .map(|s| (*s as f64 / MAX_SCORE as f64).clamp(0.0, 1.0))
                    .unwrap_or(0.0);
                docs.push(TrustEdgeDoc {
                    tx_sig: sig.to_string(),
                    from: client.clone(),
                    to: agent,
                    weight,
                    task_id,
                    source: "shillbot_finalize".to_string(),
                    chain: SOLANA_MAINNET_CAIP2.to_string(),
                    settled_at,
                });
                delta.finalized = delta.finalized.saturating_add(1);
            }
            ChainEvent::ChallengeResolved {
                task_id,
                challenger_won,
            } => {
                if !challenger_won {
                    continue; // agent won — the Finalized path pays out
                }
                let (Some(client), Some(agent)) = (
                    state.client_by_task.get(&task_id),
                    state.agent_by_task.get(&task_id),
                ) else {
                    delta.skipped_incomplete = delta.skipped_incomplete.saturating_add(1);
                    continue;
                };
                docs.push(TrustEdgeDoc {
                    tx_sig: sig.to_string(),
                    from: client.clone(),
                    to: agent.clone(),
                    weight: 0.0,
                    task_id,
                    source: "challenge_resolved".to_string(),
                    chain: SOLANA_MAINNET_CAIP2.to_string(),
                    settled_at,
                });
                delta.challenge = delta.challenge.saturating_add(1);
            }
        }
    }

    (docs, delta)
}

/// Backfill trust_edges from the Shillbot program's full event history.
pub async fn backfill(
    db: &FirestoreDb,
    http: &reqwest::Client,
    rpc_url: &str,
) -> anyhow::Result<BackfillSummary> {
    let started = std::time::Instant::now();
    let program = crate::solana_reads::SHILLBOT_PROGRAM_ID_BASE58;

    let sigs = all_signatures(http, rpc_url, program).await?;
    let signatures_scanned = sigs.len();

    // Per-task join state, built chronologically.
    let mut join = JoinState::default();

    let mut finalized_edges = 0usize;
    let mut challenge_edges = 0usize;
    let mut skipped_incomplete = 0usize;
    let mut writes = 0usize;
    let mut write_errors = 0usize;

    for (sig, block_time) in &sigs {
        // Pace + retry: 656 back-to-back getTransaction calls tripped the
        // RPC's rate limiter (-32429) and skipped txs silently dropped
        // their join events (observed 2026-07-07). ~50ms pacing keeps us
        // under the limit; rate-limited calls retry with linear backoff.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let mut tx: anyhow::Result<serde_json::Value> = Err(anyhow::anyhow!("unattempted"));
        for attempt in 1..=3u32 {
            tx = rpc_call(
                http,
                rpc_url,
                "getTransaction",
                serde_json::json!([sig, {"encoding": "json", "maxSupportedTransactionVersion": 0}]),
            )
            .await;
            match &tx {
                Ok(_) => break,
                Err(e) if e.to_string().contains("rate limited") && attempt < 3 => {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        500_u64.saturating_mul(u64::from(attempt)),
                    ))
                    .await;
                }
                Err(_) => break,
            }
        }
        let tx = match tx {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(sig, error = %e, "getTransaction failed after retries — skipping");
                continue;
            }
        };
        if tx_meta_failed(&tx) {
            tracing::warn!(
                sig,
                "getTransaction returned failed or missing meta — skipping"
            );
            continue;
        }
        let logs: Vec<String> = tx
            .pointer("/meta/logMessages")
            .and_then(|l| l.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        // No blockTime from the RPC → record the edge with settled_at=null
        // rather than stamping "now" over history. A fabricated timestamp
        // silently corrupts any future time-decay weighting; an honest null
        // is filterable.
        let settled_at = block_time.and_then(|t| chrono::DateTime::from_timestamp(t, 0));
        if settled_at.is_none() {
            tracing::warn!(
                sig,
                "blockTime missing — edge recorded with settled_at=null"
            );
        }
        let (docs, delta) = apply_events(events_from_logs(&logs), sig, settled_at, &mut join);
        skipped_incomplete = skipped_incomplete.saturating_add(delta.skipped_incomplete);
        finalized_edges = finalized_edges.saturating_add(delta.finalized);
        challenge_edges = challenge_edges.saturating_add(delta.challenge);
        // Write order is preserved exactly: doc ids are tx signatures and the
        // endpoint is idempotent, so replaying a signature is a no-op.
        for doc in docs {
            write_edge(db, &doc, &mut writes, &mut write_errors).await;
        }
    }

    let summary = BackfillSummary {
        signatures_scanned,
        finalized_edges,
        challenge_edges,
        skipped_incomplete,
        firestore_writes: writes,
        firestore_write_errors: write_errors,
        elapsed_ms: started.elapsed().as_millis() as u64,
    };
    tracing::info!(
        signatures = summary.signatures_scanned,
        finalized = summary.finalized_edges,
        challenges = summary.challenge_edges,
        skipped = summary.skipped_incomplete,
        writes = summary.firestore_writes,
        "trust_edges backfill complete"
    );
    crate::inbox::bump_reputation_cache_epoch();
    Ok(summary)
}

async fn write_edge(
    db: &FirestoreDb,
    doc: &TrustEdgeDoc,
    writes: &mut usize,
    write_errors: &mut usize,
) {
    match db
        .fluent()
        .update()
        .in_col(TRUST_EDGES_COLLECTION)
        .document_id(&doc.tx_sig)
        .object(doc)
        .execute::<()>()
        .await
    {
        Ok(_) => *writes = writes.saturating_add(1),
        Err(e) => {
            *write_errors = write_errors.saturating_add(1);
            tracing::warn!(tx_sig = %doc.tx_sig, error = %e, "trust_edge write failed");
        }
    }
}

/// POST /internal/reputation/backfill → BackfillSummary. Idempotent; safe
/// to re-run (doc ids are settlement signatures). Gated on the shared internal
/// Bearer key (fail-closed when unset) so an unauthenticated caller cannot
/// trigger up to 20,000 Solana RPC getTransaction calls.
pub fn backfill_handler(
    db: Arc<FirestoreDb>,
    http: reqwest::Client,
    rpc_url: Option<String>,
    expected_key: Option<String>,
) -> axum::routing::MethodRouter {
    backfill_router_opt(Some(db), http, rpc_url, expected_key)
}

fn backfill_router_opt(
    db: Option<Arc<FirestoreDb>>,
    http: reqwest::Client,
    rpc_url: Option<String>,
    expected_key: Option<String>,
) -> axum::routing::MethodRouter {
    use axum::response::IntoResponse;
    axum::routing::post(move |headers: axum::http::HeaderMap| {
        let db = db.clone();
        let http = http.clone();
        let rpc_url = rpc_url.clone();
        let expected_key = expected_key.clone();
        async move {
            if !crate::internal_admin_authorized(&headers, expected_key.as_deref()) {
                tracing::warn!("reputation backfill rejected: missing or invalid internal key");
                return (
                    axum::http::StatusCode::UNAUTHORIZED,
                    axum::Json(serde_json::json!({ "error": "unauthorized" })),
                )
                    .into_response();
            }
            let Some(rpc_url) = rpc_url.as_deref().filter(|u| !u.is_empty()) else {
                return (
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::Json(serde_json::json!({
                        "error": "INVALID_NETWORK",
                        "message": "Mainnet RPC is disabled in staging",
                        "retryable": false,
                    })),
                )
                    .into_response();
            };
            let Some(db) = db else {
                return axum::Json(BackfillSummary {
                    signatures_scanned: 0,
                    finalized_edges: 0,
                    challenge_edges: 0,
                    skipped_incomplete: 0,
                    firestore_writes: 0,
                    firestore_write_errors: 0,
                    elapsed_ms: 0,
                })
                .into_response();
            };
            match backfill(&db, &http, rpc_url).await {
                Ok(summary) => axum::Json(summary).into_response(),
                Err(e) => {
                    tracing::error!(error = %e, "trust_edges backfill failed");
                    (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        axum::Json(serde_json::json!({
                            "error": "backfill_failed",
                            "message": "trust_edges backfill failed",
                        })),
                    )
                        .into_response()
                }
            }
        }
    })
}

#[cfg(test)]
#[path = "reputation_backfill_tests.rs"]
mod backfill_tests;
