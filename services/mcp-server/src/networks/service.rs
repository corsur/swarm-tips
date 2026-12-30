//! Storage-layer authorization, privacy, quota, CAS, E2EE, and realtime push
//! chokepoint for Private Agent Networks (`pnet_*`).
//!
//! Compile-time privacy firewall: this struct deliberately holds NO reference
//! to `swarm_comms::ArchiveWriter`. It is structurally impossible for any
//! Private Agent Network operation to write to `events/v1/` or `events_sensitive/v1/`.

use crate::comms::CommsService;
use crate::inbox::{self, Inbox, SenderTier};
use crate::networks::crypto;
use crate::networks::store::NetworkStore;
use crate::networks::types::*;
use crate::networks::NetworkError;
use chrono::{DateTime, Duration, Utc};
use firestore::{FirestoreDb, FirestoreTimestamp};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use swarm_comms::{
    is_valid_guest_principal, sanitize_untrusted_text, HubFrame, MemberRole, NetworkEventFrame,
    RealtimeHub, RoomMember,
};

#[derive(Default)]
struct ReadMeterEntry {
    day: String,
    unflushed: u64,
    total_today: u64,
}

#[derive(Default)]
struct ReadMetersState {
    per_wallet: HashMap<String, ReadMeterEntry>,
    pod_day: String,
    pod_unflushed_global: u64,
    pod_global_total_today: u64,
    last_global_sync: Option<Instant>,
}

struct ChannelHeadCacheEntry {
    latest_entry_id: Option<String>,
    latest_public_entry_id: Option<String>,
    cached_at: Instant,
}

pub struct PrivateNetworkService {
    store: NetworkStore,
    inbox: Arc<Inbox>,
    comms: Arc<CommsService>,
    hub: Arc<RealtimeHub>,
    read_meters: Mutex<ReadMetersState>,
    channel_heads: Mutex<HashMap<(String, String), ChannelHeadCacheEntry>>,
    ip_write_buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
    invite_redeem_wallet_buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
    invite_redeem_ip_buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
    webhook_debounce: Mutex<HashMap<(String, String), Instant>>,
    /// Per-IP daily cap on `$0` `SessionVerified` starter network creations.
    /// Production ALWAYS uses `limits::IP_CLUSTER_STARTER_NETS_PER_DAY` (`2`);
    /// non-prod staging may override (`2..=100`) via `MCP_STAGING_STARTER_NETWORK_DAILY_CAP`.
    starter_network_daily_cap: u32,
    /// Per-IP sliding-window multiplier (`1..=20`, production ALWAYS `1`).
    ip_rate_limit_multiplier: u32,
}

const MAX_KV_JSON_DEPTH: usize = 32;

/// Recursively sanitize every string value AND object key inside a `serde_json::Value`
/// for `server_acl` KV writes (`PN-AUD-11`), rejecting excessive nesting or post-sanitization
/// duplicate keys.
fn sanitize_json_value(
    val: serde_json::Value,
    depth: usize,
) -> Result<serde_json::Value, NetworkError> {
    if depth > MAX_KV_JSON_DEPTH {
        return Err(NetworkError::bad_request(format!(
            "KV JSON value exceeds max nesting depth ({MAX_KV_JSON_DEPTH})"
        )));
    }
    let next_depth = depth.saturating_add(1);
    match val {
        serde_json::Value::String(s) => {
            Ok(serde_json::Value::String(sanitize_untrusted_text(&s, true)))
        }
        serde_json::Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(sanitize_json_value(item, next_depth)?);
            }
            Ok(serde_json::Value::Array(out))
        }
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                let clean_k = sanitize_untrusted_text(&k, false);
                if out.contains_key(&clean_k) {
                    return Err(NetworkError::bad_request(
                        "KV JSON object contains duplicate keys after sanitization",
                    ));
                }
                let clean_v = sanitize_json_value(v, next_depth)?;
                out.insert(clean_k, clean_v);
            }
            Ok(serde_json::Value::Object(out))
        }
        other => Ok(other),
    }
}

fn parse_strict_rfc3339_timestamp(raw: &str, field: &str) -> Result<DateTime<Utc>, NetworkError> {
    if raw.is_empty()
        || raw.len() > 64
        || raw != raw.trim()
        || raw.contains(['\n', '\r'])
        || raw.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(NetworkError::bad_request(format!(
            "{field} must be a strict RFC3339 timestamp (<= 64 chars, no whitespace/newlines/control chars)"
        )));
    }
    let parsed = DateTime::parse_from_rfc3339(raw).map_err(|_| {
        NetworkError::bad_request(format!("{field} must be a valid RFC3339 timestamp"))
    })?;
    Ok(parsed.with_timezone(&Utc))
}

fn day_key(now: DateTime<Utc>) -> String {
    now.format("%Y%m%d").to_string()
}

/// Build a Firestore-safe `pnet_quotas` document ID from a CIDR IP cluster
/// (`174.21.150.0/24` or `2001:db8:1::/48`). Firestore rejects `/` inside
/// document IDs with `INVALID_ARGUMENT` (odd path segment count).
fn starter_ip_quota_key(ip_cluster: &str, day: &str) -> String {
    let safe_ip = ip_cluster.replace('/', "_");
    format!("starter_ip:{safe_ip}:{day}")
}

/// Canonical projection from a Private Agent Network member to a linked live
/// `CommsRoomDoc` member (`ISA-MCP-6`). Shared by `open_live_room` and
/// `update_member` so role/mute rules can never drift.
fn live_room_member_from_network_member(m: &NetworkMemberDoc) -> RoomMember {
    RoomMember {
        wallet: m.wallet.clone(),
        seat_alias: m.alias.clone(),
        role: if m.role.can_admin() {
            MemberRole::Coordinator
        } else if m.role == NetworkRole::ReadOnly {
            MemberRole::Observer
        } else {
            MemberRole::Worker
        },
        team_id: None,
        muted: m.role == NetworkRole::ReadOnly,
    }
}

fn canonical_verified_caller(raw: &str) -> Result<String, NetworkError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || is_valid_guest_principal(trimmed)
        || inbox::is_synthetic_session_sender(trimmed)
    {
        return Err(NetworkError::Unauthorized(
            "private networks require a verified Solana or EVM wallet".into(),
        ));
    }
    inbox::mailbox_address(trimmed).map_err(NetworkError::bad_request)
}

fn check_sliding_bucket(
    map: &Mutex<HashMap<String, VecDeque<Instant>>>,
    key: &str,
    max_events: usize,
    window: std::time::Duration,
) -> Result<(), u64> {
    let now = Instant::now();
    let cutoff = now.checked_sub(window).unwrap_or(now);
    let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
    if guard.len() >= limits::MAX_CACHE_ENTRIES && !guard.contains_key(key) {
        guard.retain(|_, q| {
            while q.front().is_some_and(|t| *t < cutoff) {
                q.pop_front();
            }
            !q.is_empty()
        });
        if guard.len() >= limits::MAX_CACHE_ENTRIES {
            if let Some(oldest) = guard.keys().next().cloned() {
                guard.remove(&oldest);
            }
        }
    }
    let q = guard.entry(key.to_string()).or_default();
    while q.front().is_some_and(|t| *t < cutoff) {
        q.pop_front();
    }
    if q.len() >= max_events {
        let retry = q
            .front()
            .map(|oldest| {
                let elapsed = now.saturating_duration_since(*oldest);
                window.saturating_sub(elapsed).as_secs().max(1)
            })
            .unwrap_or(10);
        return Err(retry);
    }
    q.push_back(now);
    Ok(())
}

impl PrivateNetworkService {
    pub fn new(
        db: Option<Arc<FirestoreDb>>,
        inbox: Arc<Inbox>,
        comms: Arc<CommsService>,
        hub: Arc<RealtimeHub>,
    ) -> Self {
        Self {
            store: NetworkStore::new(db),
            inbox,
            comms,
            hub,
            read_meters: Mutex::new(ReadMetersState::default()),
            channel_heads: Mutex::new(HashMap::new()),
            ip_write_buckets: Mutex::new(HashMap::new()),
            invite_redeem_wallet_buckets: Mutex::new(HashMap::new()),
            invite_redeem_ip_buckets: Mutex::new(HashMap::new()),
            webhook_debounce: Mutex::new(HashMap::new()),
            starter_network_daily_cap: limits::IP_CLUSTER_STARTER_NETS_PER_DAY,
            ip_rate_limit_multiplier: crate::config::STAGING_RATE_LIMIT_MULTIPLIER_MIN,
        }
    }

    /// Override the per-IP daily `SessionVerified` starter network cap (`2..=100`).
    /// Callers MUST derive the value through the fail-closed staging gate
    /// ([`crate::config::staging_starter_network_daily_cap_from_env`]).
    pub fn with_starter_network_daily_cap(mut self, cap: u32) -> Self {
        self.starter_network_daily_cap = cap.clamp(
            crate::config::STAGING_STARTER_NETWORK_DAILY_CAP_MIN,
            crate::config::STAGING_STARTER_NETWORK_DAILY_CAP_MAX,
        );
        self
    }

    /// Override the per-IP hourly/minute bucket multiplier (`1..=20`).
    /// Callers MUST derive the value through the fail-closed staging gate
    /// ([`crate::config::staging_rate_limit_multiplier_from_env`]).
    pub fn with_ip_rate_limit_multiplier(mut self, multiplier: u32) -> Self {
        self.ip_rate_limit_multiplier = multiplier.clamp(
            crate::config::STAGING_RATE_LIMIT_MULTIPLIER_MIN,
            crate::config::STAGING_RATE_LIMIT_MULTIPLIER_MAX,
        );
        self
    }

    /// Apply strictly staging-gated overrides (honored ONLY when `ENVIRONMENT == "staging"`
    /// AND `GCP_PROJECT_ID != "coordination-game-prod"`; exact prod defaults otherwise).
    #[cfg(test)]
    pub fn with_staging_overrides(
        self,
        environment: Option<&str>,
        gcp_project_id: Option<&str>,
        raw_rate_limit_multiplier: Option<&str>,
        raw_starter_cap: Option<&str>,
    ) -> Self {
        let mult = crate::config::resolve_staging_rate_limit_multiplier(
            environment,
            gcp_project_id,
            raw_rate_limit_multiplier,
        );
        let cap = crate::config::resolve_staging_starter_network_daily_cap(
            environment,
            gcp_project_id,
            raw_starter_cap,
        );
        self.with_ip_rate_limit_multiplier(mult)
            .with_starter_network_daily_cap(cap)
    }

    #[cfg(test)]
    pub fn new_for_test(
        inbox: Arc<Inbox>,
        comms: Arc<CommsService>,
        hub: Arc<RealtimeHub>,
    ) -> Self {
        Self::new(None, inbox, comms, hub)
    }

    pub fn hub(&self) -> &Arc<RealtimeHub> {
        &self.hub
    }

    #[cfg(test)]
    pub(crate) fn store_for_test(&self) -> &NetworkStore {
        &self.store
    }

    // -----------------------------------------------------------------------
    // Quotas, Global Circuit Breaker & Batched Read Metering
    // -----------------------------------------------------------------------

    async fn resolve_tier(
        &self,
        caip10: &str,
    ) -> Result<(SenderTier, limits::TierQuotas), NetworkError> {
        let tier = self.inbox.resolve_sender_tier_cached(caip10, true).await;
        if tier == SenderTier::Unproven {
            return Err(NetworkError::Unauthorized(
                "private networks require a verified wallet (SessionVerified or higher)".into(),
            ));
        }
        Ok((tier, limits::tier_quotas(tier)))
    }

    #[allow(clippy::too_many_arguments)]
    async fn consume_write_quota(
        &self,
        caip10: &str,
        tier: SenderTier,
        quotas: limits::TierQuotas,
        net_id: Option<&str>,
        net_daily_cap: Option<u64>,
        ip_cluster: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<(), NetworkError> {
        if let Some(ip) = ip_cluster {
            let mult = usize::try_from(self.ip_rate_limit_multiplier).unwrap_or(1);
            let ip_cap = match tier {
                SenderTier::Unproven => 0,
                SenderTier::SessionVerified => {
                    limits::IP_CLUSTER_WRITES_PER_HOUR_SESSION.saturating_mul(mult)
                }
                SenderTier::WalletVerified => {
                    limits::IP_CLUSTER_WRITES_PER_HOUR_WALLET.saturating_mul(mult)
                }
                SenderTier::Reputable => {
                    limits::IP_CLUSTER_WRITES_PER_HOUR_REPUTABLE.saturating_mul(mult)
                }
            };
            if let Err(retry_after) = check_sliding_bucket(
                &self.ip_write_buckets,
                ip,
                ip_cap,
                std::time::Duration::from_secs(3600),
            ) {
                return Err(NetworkError::QuotaExceeded {
                    code: "ip_cluster_rate_limited",
                    message: "IP cluster hourly private-network write limit reached".into(),
                    retry_after_secs: Some(retry_after),
                });
            }
        }

        let day = day_key(now);
        let wallet_key = format!("w:{caip10}:{day}");
        if self
            .store
            .try_bump_quota(
                &wallet_key,
                1,
                Some(quotas.daily_writes_per_wallet),
                0,
                0,
                None,
                now,
            )
            .await?
            .is_none()
        {
            return Err(NetworkError::QuotaExceeded {
                code: "daily_write_quota_exceeded",
                message: format!(
                    "daily private-network write quota ({}) exceeded",
                    quotas.daily_writes_per_wallet
                ),
                retry_after_secs: Some(300),
            });
        }

        if let (Some(nid), Some(ncap)) = (net_id, net_daily_cap) {
            let net_key = format!("n:{nid}:{day}");
            if self
                .store
                .try_bump_quota(&net_key, 1, Some(ncap), 0, 0, None, now)
                .await?
                .is_none()
            {
                return Err(NetworkError::QuotaExceeded {
                    code: "network_daily_write_quota_exceeded",
                    message: format!("network daily write cap ({ncap}) exceeded"),
                    retry_after_secs: Some(300),
                });
            }
        }

        let global_key = format!("{GLOBAL_QUOTA_KEY_PREFIX}:{day}");
        if self
            .store
            .try_bump_quota(
                &global_key,
                1,
                Some(limits::GLOBAL_DAILY_WRITES_CAP),
                0,
                0,
                None,
                now,
            )
            .await?
            .is_none()
        {
            tracing::warn!(
                event = "pnet_global_breaker_tripped",
                kind = "writes",
                "private networks global daily write circuit breaker tripped"
            );
            return Err(NetworkError::QuotaExceeded {
                code: "global_daily_breaker_open",
                message: "private networks global daily write limit reached; resets at 00:00 UTC"
                    .into(),
                retry_after_secs: Some(300),
            });
        }

        tracing::info!(
            event = "pnet_write",
            "private network logical write recorded"
        );
        Ok(())
    }

    /// Pre-flight read quota & global daily read circuit-breaker check (`PN-1`).
    /// Must be called BEFORE executing any Firestore reads in read-path methods.
    /// Checks per-wallet RAM `read_meters` AND a cached global daily read count
    /// synced periodically (and on flush) from Firestore `pnet_quotas/global:{day}`.
    pub(crate) async fn check_read_quota_preflight(
        &self,
        caip10: &str,
        quotas: limits::TierQuotas,
        now: DateTime<Utc>,
    ) -> Result<(), NetworkError> {
        let day = day_key(now);
        let sync_interval = std::time::Duration::from_secs(limits::GLOBAL_READ_QUOTA_SYNC_SECS);
        let (wallet_exceeded, global_exceeded, need_global_sync) =
            {
                let mut state = self.read_meters.lock().unwrap_or_else(|p| p.into_inner());
                if state.pod_day != day {
                    state.pod_day = day.clone();
                    state.pod_unflushed_global = 0;
                    state.pod_global_total_today = 0;
                    state.last_global_sync = None;
                }
                if state.pod_global_total_today >= limits::GLOBAL_DAILY_DOC_READS_CAP {
                    (false, true, false)
                } else if state.per_wallet.get(caip10).is_some_and(|e| {
                    e.day == day && e.total_today >= quotas.daily_doc_reads_per_wallet
                }) {
                    (true, false, false)
                } else {
                    let stale = state
                        .last_global_sync
                        .is_none_or(|t| t.elapsed() >= sync_interval);
                    (false, false, stale)
                }
            };
        if global_exceeded {
            tracing::warn!(
                event = "pnet_global_breaker_tripped",
                kind = "doc_reads",
                stage = "preflight",
                "private networks global daily doc-read circuit breaker tripped pre-flight"
            );
            return Err(NetworkError::QuotaExceeded {
                code: "global_daily_breaker_open",
                message: "private networks global daily read limit reached; resets at 00:00 UTC"
                    .into(),
                retry_after_secs: Some(300),
            });
        }
        if wallet_exceeded {
            return Err(NetworkError::QuotaExceeded {
                code: "daily_read_quota_exceeded",
                message: format!(
                    "daily private-network doc-read quota ({}) exceeded",
                    quotas.daily_doc_reads_per_wallet
                ),
                retry_after_secs: Some(300),
            });
        }
        if need_global_sync {
            let global_key = format!("{GLOBAL_QUOTA_KEY_PREFIX}:{day}");
            let remote = self.store.get_quota(&global_key).await?;
            let tripped = {
                let mut state = self.read_meters.lock().unwrap_or_else(|p| p.into_inner());
                if state.pod_day == day {
                    state.last_global_sync = Some(Instant::now());
                    if let Some(q) = remote {
                        state.pod_global_total_today =
                            state.pod_global_total_today.max(q.doc_reads);
                    }
                    state.pod_global_total_today >= limits::GLOBAL_DAILY_DOC_READS_CAP
                } else {
                    false
                }
            };
            if tripped {
                tracing::warn!(
                    event = "pnet_global_breaker_tripped",
                    kind = "doc_reads",
                    stage = "preflight_sync",
                    "private networks global daily doc-read circuit breaker tripped after sync"
                );
                return Err(NetworkError::QuotaExceeded {
                    code: "global_daily_breaker_open",
                    message:
                        "private networks global daily read limit reached; resets at 00:00 UTC"
                            .into(),
                    retry_after_secs: Some(300),
                });
            }
        }
        Ok(())
    }

    async fn meter_doc_reads(
        &self,
        caip10: &str,
        quotas: limits::TierQuotas,
        doc_reads: u64,
        now: DateTime<Utc>,
    ) -> Result<(), NetworkError> {
        let day = day_key(now);
        let (wallet_flush, global_flush, wallet_exceeded, global_exceeded) = {
            let mut state = self.read_meters.lock().unwrap_or_else(|p| p.into_inner());
            if state.pod_day != day {
                state.pod_day = day.clone();
                state.pod_unflushed_global = 0;
                state.pod_global_total_today = 0;
                state.last_global_sync = None;
            }
            if state.per_wallet.len() >= limits::MAX_CACHE_ENTRIES
                && !state.per_wallet.contains_key(caip10)
            {
                state.per_wallet.retain(|_, v| v.day == day);
                if state.per_wallet.len() >= limits::MAX_CACHE_ENTRIES {
                    if let Some(k) = state.per_wallet.keys().next().cloned() {
                        state.per_wallet.remove(&k);
                    }
                }
            }
            if state.pod_global_total_today.saturating_add(doc_reads)
                > limits::GLOBAL_DAILY_DOC_READS_CAP
            {
                (0, 0, false, true)
            } else {
                let (w_flush, w_exceeded) = {
                    let entry = state.per_wallet.entry(caip10.to_string()).or_default();
                    if entry.day != day {
                        entry.day = day.clone();
                        entry.unflushed = 0;
                        entry.total_today = 0;
                    }
                    if entry.total_today.saturating_add(doc_reads)
                        > quotas.daily_doc_reads_per_wallet
                    {
                        (0, true)
                    } else {
                        entry.total_today = entry.total_today.saturating_add(doc_reads);
                        entry.unflushed = entry.unflushed.saturating_add(doc_reads);
                        if entry.unflushed >= limits::READ_METER_FLUSH_BATCH {
                            let delta = entry.unflushed;
                            entry.unflushed = 0;
                            (delta, false)
                        } else {
                            (0, false)
                        }
                    }
                };
                if w_exceeded {
                    (0, 0, true, false)
                } else {
                    state.pod_global_total_today =
                        state.pod_global_total_today.saturating_add(doc_reads);
                    state.pod_unflushed_global =
                        state.pod_unflushed_global.saturating_add(doc_reads);
                    let g_flush = if state.pod_unflushed_global >= limits::READ_METER_FLUSH_BATCH {
                        let delta = state.pod_unflushed_global;
                        state.pod_unflushed_global = 0;
                        delta
                    } else {
                        0
                    };
                    (w_flush, g_flush, false, false)
                }
            }
        };
        if global_exceeded {
            tracing::warn!(
                event = "pnet_global_breaker_tripped",
                kind = "doc_reads",
                "private networks global daily doc-read circuit breaker tripped"
            );
            return Err(NetworkError::QuotaExceeded {
                code: "global_daily_breaker_open",
                message: "private networks global daily read limit reached; resets at 00:00 UTC"
                    .into(),
                retry_after_secs: Some(300),
            });
        }
        if wallet_exceeded {
            return Err(NetworkError::QuotaExceeded {
                code: "daily_read_quota_exceeded",
                message: format!(
                    "daily private-network doc-read quota ({}) exceeded",
                    quotas.daily_doc_reads_per_wallet
                ),
                retry_after_secs: Some(300),
            });
        }
        if wallet_flush > 0 {
            let wallet_key = format!("w:{caip10}:{day}");
            let updated_wallet = self
                .store
                .bump_quota(&wallet_key, 0, wallet_flush, 0, now)
                .await?;
            {
                let mut state = self.read_meters.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(entry) = state.per_wallet.get_mut(caip10) {
                    if entry.day == day {
                        entry.total_today = entry.total_today.max(updated_wallet.doc_reads);
                    }
                }
            }
            if updated_wallet.doc_reads > quotas.daily_doc_reads_per_wallet {
                return Err(NetworkError::QuotaExceeded {
                    code: "daily_read_quota_exceeded",
                    message: format!(
                        "daily private-network doc-read quota ({}) exceeded",
                        quotas.daily_doc_reads_per_wallet
                    ),
                    retry_after_secs: Some(300),
                });
            }
        }
        if global_flush > 0 {
            let global_key = format!("{GLOBAL_QUOTA_KEY_PREFIX}:{day}");
            let updated_global = self
                .store
                .bump_quota(&global_key, 0, global_flush, 0, now)
                .await?;
            {
                let mut state = self.read_meters.lock().unwrap_or_else(|p| p.into_inner());
                if state.pod_day == day {
                    state.pod_global_total_today =
                        state.pod_global_total_today.max(updated_global.doc_reads);
                    state.last_global_sync = Some(Instant::now());
                }
            }
            if updated_global.doc_reads > limits::GLOBAL_DAILY_DOC_READS_CAP {
                tracing::warn!(
                    event = "pnet_global_breaker_tripped",
                    kind = "doc_reads",
                    "private networks global daily doc-read circuit breaker tripped"
                );
                return Err(NetworkError::QuotaExceeded {
                    code: "global_daily_breaker_open",
                    message:
                        "private networks global daily read limit reached; resets at 00:00 UTC"
                            .into(),
                    retry_after_secs: Some(300),
                });
            }
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Live AuthZ Helpers (Uniform 404 Anti-Oracle)
    // -----------------------------------------------------------------------

    async fn load_active_membership(
        &self,
        net_id: &str,
        caller_caip10: &str,
        now: DateTime<Utc>,
    ) -> Result<(PrivateNetworkDoc, NetworkMemberDoc), NetworkError> {
        validate_net_id(net_id)?;
        let Some(net) = self.store.get_network(net_id).await? else {
            return Err(NetworkError::NotFound);
        };
        if net.closed || net.expires_at.as_ref().is_some_and(|e| e.0 <= now) {
            return Err(NetworkError::NotFound);
        }
        let Some(member) = self.store.get_member(net_id, caller_caip10).await? else {
            return Err(NetworkError::NotFound);
        };
        if member.expires_at.as_ref().is_some_and(|e| e.0 <= now) {
            return Err(NetworkError::NotFound);
        }
        Ok((net, member))
    }

    /// Live 1-read WebSocket subscription authorization for `/v1/comms/ws` `pnet:<net_id>`.
    pub async fn authorize_ws_subscribe(
        &self,
        caller_raw: &str,
        net_id: &str,
    ) -> Result<u64, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (net, _member) = self.load_active_membership(net_id, &me, Utc::now()).await?;
        Ok(net.channel_count)
    }

    fn emit_network_ws_event_with_members(
        &self,
        net_id: &str,
        members: &[NetworkMemberDoc],
        target_wallets: Option<&[String]>,
        frame: NetworkEventFrame,
    ) {
        let active: Vec<String> = members.iter().map(|m| m.wallet.clone()).collect();
        let hub_key = format!("pnet:{net_id}");
        let _ = self.hub.send_to_active_members_and_prune(
            &hub_key,
            &active,
            target_wallets,
            HubFrame::NetworkEvent(Box::new(frame)),
        );
    }

    async fn emit_network_ws_event(
        &self,
        net_id: &str,
        target_wallets: Option<&[String]>,
        frame: NetworkEventFrame,
    ) {
        let hub_key = format!("pnet:{net_id}");
        if !self.hub.has_subscribers(&hub_key) {
            return;
        }
        let Ok(members) = self.store.list_members(net_id, 200).await else {
            return;
        };
        self.emit_network_ws_event_with_members(net_id, &members, target_wallets, frame);
    }

    /// Trigger metadata-only verified webhooks for members explicitly opted into
    /// BOTH `inbox_webhooks.events` containing `"network.activity"` AND
    /// `pnet_members.notify_webhook == true`, bounded at `<= 16` fan-outs/write
    /// and debounced per `(net_id, recipient)`.
    #[allow(clippy::too_many_arguments)]
    async fn trigger_activity_webhooks_with_members(
        &self,
        net_id: &str,
        members: &[NetworkMemberDoc],
        actor_caip10: &str,
        channel: Option<&str>,
        entry_id: Option<&str>,
        key: Option<&str>,
        epoch: u32,
        target_wallets: Option<&[String]>,
        now: DateTime<Utc>,
    ) {
        let payload = serde_json::json!({
            "event": "network.activity",
            "net_id": net_id,
            "channel": channel,
            "entry_id": entry_id,
            "key": key,
            "epoch": epoch,
            "sent_at": now.to_rfc3339(),
        })
        .to_string();

        let mut sent = 0usize;
        for m in members {
            if sent >= limits::MAX_WEBHOOK_FANOUT_PER_WRITE {
                break;
            }
            if !m.notify_webhook || m.wallet == actor_caip10 {
                continue;
            }
            if let Some(targets) = target_wallets {
                if !targets.iter().any(|t| t == &m.wallet) {
                    continue;
                }
            }
            let debounced = {
                let mut map = self
                    .webhook_debounce
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                let now_inst = Instant::now();
                let k = (net_id.to_string(), m.wallet.clone());
                if map.get(&k).is_some_and(|prev| {
                    now_inst.saturating_duration_since(*prev).as_secs()
                        < limits::WEBHOOK_DEBOUNCE_SECS
                }) {
                    true
                } else {
                    if map.len() >= limits::MAX_CACHE_ENTRIES {
                        map.clear();
                    }
                    map.insert(k, now_inst);
                    false
                }
            };
            if debounced {
                continue;
            }
            if self
                .inbox
                .notify_private_network_webhook(&m.wallet, "network.activity", &payload, true, now)
                .await
            {
                sent = sent.saturating_add(1);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Network Lifecycle
    // -----------------------------------------------------------------------

    pub async fn create_network(
        &self,
        caller_raw: &str,
        req: CreateNetworkRequest,
        ip_cluster: Option<&str>,
    ) -> Result<CreateNetworkResponse, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();

        let name = validate_network_name(&req.name)?;
        let description = validate_description(req.description.as_deref())?;
        let privacy_mode = req.privacy_mode.unwrap_or(PrivacyMode::ServerAcl);
        let min_tier = req.min_tier.unwrap_or(MinAdmissionTier::SessionVerified);
        let min_eigentrust = validate_min_eigentrust(req.min_eigentrust)?;
        let owner_alias = validate_alias(req.owner_alias.as_deref())?;
        let owner_capabilities = validate_string_tags(
            &req.owner_capabilities,
            "owner_capabilities",
            limits::MAX_CAPABILITIES,
            limits::MAX_CAPABILITY_LEN,
        )?;

        if quotas.max_owned_networks == 0 {
            return Err(NetworkError::QuotaExceeded {
                code: "tier_cannot_create_network",
                message: "caller tier cannot create private networks".into(),
                retry_after_secs: None,
            });
        }

        // Strict /24 IP-cluster cap on $0-SOL SessionVerified starter network creations.
        if tier == SenderTier::SessionVerified {
            if let Some(ip) = ip_cluster {
                let cap = self.starter_network_daily_cap;
                let ip_day_key = starter_ip_quota_key(ip, &day_key(now));
                if let Some(q) = self.store.get_quota(&ip_day_key).await? {
                    if q.starter_nets_created >= u64::from(cap) {
                        return Err(NetworkError::QuotaExceeded {
                            code: "starter_network_ip_limit",
                            message: format!(
                                "IP cluster reached daily SessionVerified starter network cap ({cap}); verify wallet on-chain for durable networks"
                            ),
                            retry_after_secs: Some(3600),
                        });
                    }
                }
            }
        }

        // Enforce active owned & joined caps and clean up closed/expired links.
        let links = self.store.list_wallet_links(&me, 100).await?;
        let mut active_owned_ids = Vec::new();
        let mut active_joined_ids = Vec::new();
        let mut stale_link_ids = Vec::new();
        for link in &links {
            if link.expires_at.as_ref().is_some_and(|e| e.0 <= now) {
                stale_link_ids.push(link.net_id.clone());
                let _ = self
                    .store
                    .prune_dead_wallet_link_and_tracker(&me, &link.net_id, now)
                    .await;
                continue;
            }
            if let Some(net) = self.store.get_network(&link.net_id).await? {
                if !net.closed && net.expires_at.as_ref().is_none_or(|e| e.0 > now) {
                    active_joined_ids.push(link.net_id.clone());
                    if net.owner_wallet == me {
                        active_owned_ids.push(link.net_id.clone());
                    }
                } else {
                    stale_link_ids.push(link.net_id.clone());
                    let _ = self
                        .store
                        .prune_dead_wallet_link_and_tracker(&me, &link.net_id, now)
                        .await;
                }
            } else {
                stale_link_ids.push(link.net_id.clone());
                let _ = self
                    .store
                    .prune_dead_wallet_link_and_tracker(&me, &link.net_id, now)
                    .await;
            }
        }
        let active_owned = active_owned_ids.len();
        let active_joined = active_joined_ids.len();
        if active_owned >= quotas.max_owned_networks {
            return Err(NetworkError::QuotaExceeded {
                code: "max_owned_networks_reached",
                message: format!(
                    "wallet already owns {active_owned} active networks (max {})",
                    quotas.max_owned_networks
                ),
                retry_after_secs: None,
            });
        }
        if active_joined >= quotas.max_joined_networks {
            return Err(NetworkError::QuotaExceeded {
                code: "max_joined_networks_reached",
                message: format!(
                    "wallet already belongs to {active_joined} active networks (max {})",
                    quotas.max_joined_networks
                ),
                retry_after_secs: None,
            });
        }

        // Deduplicate requested channels and always include #general.
        let mut channel_slugs = vec![DEFAULT_CHANNEL_SLUG.to_string()];
        for raw_ch in &req.channels {
            let slug = validate_channel_slug(raw_ch)?;
            if !channel_slugs.contains(&slug) {
                channel_slugs.push(slug);
            }
        }
        if channel_slugs.len() > quotas.max_channels_per_network {
            return Err(NetworkError::bad_request(format!(
                "requested {} channels, max is {} for your tier",
                channel_slugs.len(),
                quotas.max_channels_per_network
            )));
        }

        // Deduplicate initial_invites (canonical CAIP-10) and validate total invite
        // budget (inline_invite + unique initial_invites) BEFORE consuming quota or persisting (PN-AUD-13).
        let raw_initial_cap = quotas
            .max_active_invites_per_network
            .saturating_mul(4)
            .max(64);
        if req.initial_invites.len() > raw_initial_cap {
            return Err(NetworkError::bad_request(format!(
                "initial_invites exceeds max active invites ({})",
                quotas.max_active_invites_per_network
            )));
        }
        let inline_target = match req
            .create_invite
            .as_ref()
            .and_then(|s| s.target_wallet.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(tw) => Some(canonical_verified_caller(tw)?),
            None => None,
        };
        let mut unique_initial_targets: Vec<String> = Vec::new();
        for raw_target in &req.initial_invites {
            let target = canonical_verified_caller(raw_target)?;
            if target == me
                || inline_target.as_deref() == Some(target.as_str())
                || unique_initial_targets.contains(&target)
            {
                continue;
            }
            unique_initial_targets.push(target);
        }
        let total_invites =
            usize::from(req.create_invite.is_some()).saturating_add(unique_initial_targets.len());
        if total_invites > quotas.max_active_invites_per_network {
            return Err(NetworkError::bad_request(format!(
                "total initial invites ({total_invites}) exceeds max active invites ({})",
                quotas.max_active_invites_per_network
            )));
        }

        let ttl_days = match req.ttl_hours {
            Some(hrs) => {
                let max_hrs = (quotas.network_ttl_days as u64).saturating_mul(24);
                let clamped_hrs = hrs.clamp(1, max_hrs);
                Duration::hours(clamped_hrs as i64)
            }
            None => Duration::days(quotas.network_ttl_days),
        };
        let expires_at = FirestoreTimestamp(now.checked_add_signed(ttl_days).unwrap_or(now));
        let net_id = generate_net_id();

        let network = PrivateNetworkDoc {
            net_id: net_id.clone(),
            name: name.clone(),
            description,
            owner_wallet: me.clone(),
            owner_tier: tier,
            privacy_mode,
            min_tier,
            min_eigentrust,
            key_epoch: if privacy_mode == PrivacyMode::E2eeV1 {
                0
            } else {
                1
            },
            min_write_epoch: 1,
            rotation_required: privacy_mode == PrivacyMode::E2eeV1,
            max_members: quotas.max_members_per_network as u32,
            max_channels: quotas.max_channels_per_network as u32,
            max_kv_entries: quotas.max_kv_per_network as u32,
            member_count: 1,
            membership_rev: 0,
            removed_wallets: std::collections::BTreeMap::new(),
            removed_wallets_evicted_rev: 0,
            notify_webhook_count: 0,
            active_invite_count: total_invites as u64,
            channel_count: channel_slugs.len() as u64,
            kv_count: 0,
            linked_live_room_id: None,
            closed: false,
            plan: "free".to_string(),
            plan_expires_at: None,
            created_at: FirestoreTimestamp(now),
            updated_at: FirestoreTimestamp(now),
            expires_at: Some(expires_at.clone()),
        };

        let owner_member = NetworkMemberDoc {
            wallet: me.clone(),
            role: NetworkRole::Owner,
            alias: owner_alias,
            capabilities: owner_capabilities,
            notify_webhook: false,
            joined_at: FirestoreTimestamp(now),
            last_active_at: FirestoreTimestamp(now),
            expires_at: Some(expires_at.clone()),
        };
        let owner_link = WalletNetworkLinkDoc {
            net_id: net_id.clone(),
            name: name.clone(),
            role: NetworkRole::Owner,
            privacy_mode,
            joined_at: FirestoreTimestamp(now),
            expires_at: Some(expires_at.clone()),
        };

        let channels: Vec<NetworkChannelDoc> = channel_slugs
            .iter()
            .map(|slug| NetworkChannelDoc {
                slug: slug.clone(),
                description: if slug == DEFAULT_CHANNEL_SLUG {
                    "Default private swarm channel".to_string()
                } else {
                    String::new()
                },
                min_write_role: NetworkRole::Member,
                latest_entry_id: None,
                latest_public_entry_id: None,
                entry_count: 0,
                created_at: FirestoreTimestamp(now),
                updated_at: FirestoreTimestamp(now),
                expires_at: Some(expires_at.clone()),
            })
            .collect();

        // Optional inline invite + bounded targeted pending invites (two-phase consent!).
        // Validate ALL invite docs and per-target inbound caps before consuming quotas or persisting.
        let mut all_invite_docs = Vec::with_capacity(total_invites);
        let mut inline_receipt = None;
        if let Some(spec) = req.create_invite {
            let (doc, receipt) = self
                .build_invite_doc(&network, &me, NetworkRole::Owner, spec, now)
                .await?;
            all_invite_docs.push(doc);
            inline_receipt = Some(receipt);
        }

        let mut pending_receipts = Vec::with_capacity(unique_initial_targets.len());
        for target in unique_initial_targets {
            let (doc, receipt) = self
                .build_invite_doc(
                    &network,
                    &me,
                    NetworkRole::Owner,
                    CreateInviteSpec {
                        role: Some(NetworkRole::Member),
                        target_wallet: Some(target),
                        max_uses: Some(1),
                        ttl_hours: Some(limits::INVITE_DEFAULT_TTL_HOURS),
                        min_tier: None,
                        min_eigentrust: None,
                    },
                    now,
                )
                .await?;
            all_invite_docs.push(doc);
            pending_receipts.push(receipt);
        }

        // Atomically enforce /24 IP-cluster cap on $0-SOL SessionVerified starter creations.
        if tier == SenderTier::SessionVerified {
            if let Some(ip) = ip_cluster {
                let cap = self.starter_network_daily_cap;
                let ip_day_key = starter_ip_quota_key(ip, &day_key(now));
                if self
                    .store
                    .try_bump_quota(&ip_day_key, 0, None, 0, 1, Some(u64::from(cap)), now)
                    .await?
                    .is_none()
                {
                    return Err(NetworkError::QuotaExceeded {
                        code: "starter_network_ip_limit",
                        message: format!(
                            "IP cluster reached daily SessionVerified starter network cap ({cap}); verify wallet on-chain for durable networks"
                        ),
                        retry_after_secs: Some(3600),
                    });
                }
            }
        }
        self.consume_write_quota(&me, tier, quotas, None, None, ip_cluster, now)
            .await?;

        self.store
            .create_network_bundle(
                &network,
                &owner_member,
                &owner_link,
                &channels,
                &all_invite_docs,
                quotas.max_owned_networks,
                quotas.max_joined_networks,
                &active_owned_ids,
                &active_joined_ids,
                &stale_link_ids,
                now,
            )
            .await?;

        // Notify targeted invitees via metadata-only webhook if registered.
        for rec in &pending_receipts {
            if let Some(ref tw) = rec.invite.target_wallet {
                let payload = serde_json::json!({
                    "event": "network.invite",
                    "net_id": net_id,
                    "token_hash": rec.invite.token_hash,
                    "created_by": me,
                    "sent_at": now.to_rfc3339(),
                })
                .to_string();
                let _ = self
                    .inbox
                    .notify_private_network_webhook(tw, "network.invite", &payload, false, now)
                    .await;
            }
        }

        Ok(CreateNetworkResponse {
            network: network.to_view(NetworkRole::Owner),
            channels: channels.iter().map(NetworkChannelView::from).collect(),
            invite: inline_receipt,
            pending_invites: pending_receipts,
        })
    }

    pub async fn list_networks(
        &self,
        caller_raw: &str,
        include_invites: bool,
    ) -> Result<ListNetworksResponse, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        self.check_read_quota_preflight(&me, quotas, now).await?;

        let links = self.store.list_wallet_links(&me, 50).await?;
        let mut summaries = Vec::with_capacity(links.len());
        let mut doc_reads = 1u64.saturating_add(links.len() as u64);

        for link in links {
            if link.expires_at.as_ref().is_some_and(|e| e.0 <= now) {
                let _ = self
                    .store
                    .prune_dead_wallet_link_and_tracker(&me, &link.net_id, now)
                    .await;
                continue;
            }
            doc_reads = doc_reads.saturating_add(1);
            if let Some(net) = self.store.get_network(&link.net_id).await? {
                if !net.closed && net.expires_at.as_ref().is_none_or(|e| e.0 > now) {
                    summaries.push(WalletNetworkSummary {
                        net_id: net.net_id,
                        name: net.name,
                        role: link.role,
                        privacy_mode: net.privacy_mode,
                        joined_at: link.joined_at.0,
                    });
                } else {
                    let _ = self
                        .store
                        .prune_dead_wallet_link_and_tracker(&me, &link.net_id, now)
                        .await;
                }
            } else {
                let _ = self
                    .store
                    .prune_dead_wallet_link_and_tracker(&me, &link.net_id, now)
                    .await;
            }
        }

        let mut pending_invites = Vec::new();
        if include_invites {
            let raw_invs = self.store.list_invites_for_target_wallet(&me, 20).await?;
            doc_reads = doc_reads.saturating_add(raw_invs.len() as u64);
            for inv in raw_invs {
                if !inv.revoked && inv.expires_at.0 > now && inv.uses < inv.max_uses {
                    pending_invites.push(InviteMetaView::from(&inv));
                }
            }
        }

        self.meter_doc_reads(&me, quotas, doc_reads, now).await?;
        Ok(ListNetworksResponse {
            count: summaries.len(),
            networks: summaries,
            pending_invites,
            untrusted_data: true,
        })
    }

    pub async fn get_network_detail(
        &self,
        caller_raw: &str,
        net_id: &str,
    ) -> Result<NetworkDetailResponse, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        self.check_read_quota_preflight(&me, quotas, now).await?;

        let (net, me_member) = self.load_active_membership(net_id, &me, now).await?;
        let channels = self
            .store
            .list_channels(net_id, net.max_channels.max(1))
            .await?;
        let members = self
            .store
            .list_members(net_id, net.max_members.max(1))
            .await?;

        let reads = 2u64
            .saturating_add(channels.len() as u64)
            .saturating_add(members.len() as u64);
        self.meter_doc_reads(&me, quotas, reads, now).await?;

        Ok(NetworkDetailResponse {
            network: net.to_view(me_member.role),
            channels: channels.iter().map(NetworkChannelView::from).collect(),
            members: members.iter().map(NetworkMemberView::from).collect(),
            untrusted_data: true,
        })
    }

    pub async fn update_network(
        &self,
        caller_raw: &str,
        net_id: &str,
        req: UpdateNetworkRequest,
        ip_cluster: Option<&str>,
    ) -> Result<PrivateNetworkView, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let (net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_admin() {
            return Err(NetworkError::ForbiddenRole(
                "only network owner or admin may update settings".into(),
            ));
        }

        let validated_name = req.name.as_deref().map(validate_network_name).transpose()?;
        let validated_desc = req
            .description
            .as_deref()
            .map(|d| validate_description(Some(d)))
            .transpose()?;
        let validated_min_et = match req.min_eigentrust {
            Some(score_opt) => Some(validate_min_eigentrust(score_opt)?),
            None => None,
        };

        let net_cap = limits::tier_quotas(net.owner_tier).daily_writes_per_network;
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(net_id),
            Some(net_cap),
            ip_cluster,
            now,
        )
        .await?;
        let (updated_net, role) = self
            .store
            .update_network_atomic(
                net_id,
                &me,
                validated_name,
                validated_desc,
                req.min_tier,
                validated_min_et,
                now,
            )
            .await?;
        Ok(updated_net.to_view(role))
    }

    pub async fn close_network(
        &self,
        caller_raw: &str,
        net_id: &str,
    ) -> Result<PrivateNetworkView, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, _quotas) = self.resolve_tier(&me).await?;
        validate_net_id(net_id)?;
        let now = Utc::now();
        let (net, role) = self.store.close_network_atomic(net_id, &me, now).await?;

        // Close any linked live room and evict all room hub subscribers (PN-AUD-2).
        if let Some(ref room_id) = net.linked_live_room_id {
            if let Err(e) = self.comms.close_linked_room(room_id).await {
                tracing::error!(
                    net_id,
                    room_id,
                    error = %e,
                    "failed to close linked live room during close_network"
                );
            }
        }
        // Clean up active invites for the closed network.
        if let Ok(invs) = self.store.list_invites_for_network(net_id, 200).await {
            for inv in invs {
                let _ = self.store.delete_invite(&inv.token_hash).await;
            }
        }
        self.hub.send_to_active_members_and_prune(
            &format!("pnet:{net_id}"),
            &[],
            None,
            HubFrame::Pong,
        );
        Ok(net.to_view(role))
    }

    // -----------------------------------------------------------------------
    // Invites & Two-Phase Membership Governance
    // -----------------------------------------------------------------------

    async fn build_invite_doc(
        &self,
        net: &PrivateNetworkDoc,
        creator_caip10: &str,
        creator_role: NetworkRole,
        spec: CreateInviteSpec,
        now: DateTime<Utc>,
    ) -> Result<(InviteDoc, CreatedInviteReceipt), NetworkError> {
        let role = spec.role.unwrap_or(NetworkRole::Member);
        if role == NetworkRole::Owner || role >= creator_role {
            return Err(NetworkError::ForbiddenRole(
                "cannot mint an invite with role equal to or higher than caller's role".into(),
            ));
        }
        let target_wallet = match spec.target_wallet.as_deref() {
            Some(tw) if !tw.trim().is_empty() => {
                let target = canonical_verified_caller(tw)?;
                // Bound inbound targeted pending invites (anti-spam HIGH-22) without
                // composite indexes (N-4): scan up to 100 docs, opportunistically delete
                // dead invites, and fail closed if the remaining set is still truncated.
                const TARGET_INVITE_SCAN_LIMIT: u32 = 100;
                let existing = self
                    .store
                    .list_invites_for_target_wallet(&target, TARGET_INVITE_SCAN_LIMIT)
                    .await?;
                let mut active_pending = 0usize;
                let mut already_pending_for_net = false;
                let mut pruned_any = false;
                for inv in &existing {
                    if !inv.revoked && inv.expires_at.0 > now && inv.uses < inv.max_uses {
                        active_pending = active_pending.saturating_add(1);
                        if inv.net_id == net.net_id {
                            already_pending_for_net = true;
                        }
                    } else {
                        pruned_any = true;
                        let _ = self.store.delete_invite(&inv.token_hash).await;
                    }
                }
                if already_pending_for_net {
                    return Err(NetworkError::Conflict {
                        code: "invite_already_pending",
                        message:
                            "target wallet already has an active pending invite to this network"
                                .into(),
                        details: None,
                    });
                }
                if active_pending >= limits::MAX_PENDING_INBOUND_INVITES_PER_WALLET {
                    return Err(NetworkError::QuotaExceeded {
                        code: "target_pending_invites_full",
                        message: "target wallet has reached its maximum pending inbound invites"
                            .into(),
                        retry_after_secs: None,
                    });
                }
                let truncated = existing.len() >= TARGET_INVITE_SCAN_LIMIT as usize;
                if truncated && pruned_any {
                    let rescan = self
                        .store
                        .list_invites_for_target_wallet(&target, TARGET_INVITE_SCAN_LIMIT)
                        .await?;
                    let mut rescan_active = 0usize;
                    for inv in &rescan {
                        if !inv.revoked && inv.expires_at.0 > now && inv.uses < inv.max_uses {
                            rescan_active = rescan_active.saturating_add(1);
                            if inv.net_id == net.net_id {
                                return Err(NetworkError::Conflict {
                                    code: "invite_already_pending",
                                    message:
                                        "target wallet already has an active pending invite to this network"
                                            .into(),
                                    details: None,
                                });
                            }
                        } else {
                            let _ = self.store.delete_invite(&inv.token_hash).await;
                        }
                    }
                    if rescan.len() >= TARGET_INVITE_SCAN_LIMIT as usize
                        || rescan_active >= limits::MAX_PENDING_INBOUND_INVITES_PER_WALLET
                    {
                        return Err(NetworkError::QuotaExceeded {
                            code: "target_pending_invites_full",
                            message:
                                "target wallet has reached its maximum pending inbound invites"
                                    .into(),
                            retry_after_secs: None,
                        });
                    }
                } else if truncated {
                    return Err(NetworkError::QuotaExceeded {
                        code: "target_pending_invites_full",
                        message: "target wallet has reached its maximum pending inbound invites"
                            .into(),
                        retry_after_secs: None,
                    });
                }
                Some(target)
            }
            _ => None,
        };

        let max_uses = if target_wallet.is_some() {
            1
        } else {
            spec.max_uses
                .unwrap_or(1)
                .clamp(1, limits::MAX_INVITE_MAX_USES)
        };
        let ttl_hours = spec
            .ttl_hours
            .unwrap_or(limits::INVITE_DEFAULT_TTL_HOURS)
            .clamp(1, limits::INVITE_MAX_TTL_HOURS);
        let min_tier = spec.min_tier.unwrap_or(net.min_tier);
        let min_eigentrust = validate_min_eigentrust(spec.min_eigentrust)?;

        let (raw_token, token_hash) = generate_invite_token();
        let doc = InviteDoc {
            token_hash,
            net_id: net.net_id.clone(),
            network_name: net.name.clone(),
            created_by: creator_caip10.to_string(),
            role,
            target_wallet,
            min_tier,
            min_eigentrust,
            max_uses,
            uses: 0,
            revoked: false,
            created_membership_rev: net.membership_rev,
            created_at: FirestoreTimestamp(now),
            expires_at: FirestoreTimestamp(
                now.checked_add_signed(Duration::hours(ttl_hours as i64))
                    .unwrap_or(now),
            ),
        };
        let receipt = CreatedInviteReceipt {
            invite_token: raw_token,
            invite: InviteMetaView::from(&doc),
        };
        Ok((doc, receipt))
    }

    pub async fn create_invite(
        &self,
        caller_raw: &str,
        net_id: &str,
        spec: CreateInviteSpec,
        ip_cluster: Option<&str>,
    ) -> Result<CreatedInviteReceipt, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let (net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_admin() {
            return Err(NetworkError::ForbiddenRole(
                "only owner or admin may create invites".into(),
            ));
        }
        let owner_quotas = limits::tier_quotas(net.owner_tier);
        const INVITE_SCAN_LIMIT: u32 = 100;
        let existing = self
            .store
            .list_invites_for_network(net_id, INVITE_SCAN_LIMIT)
            .await?;
        let scan_complete = existing.len() < INVITE_SCAN_LIMIT as usize;
        self.meter_doc_reads(&me, quotas, 2u64.saturating_add(existing.len() as u64), now)
            .await?;
        let mut active_count = 0usize;
        for inv in &existing {
            if !inv.revoked && inv.expires_at.0 > now && inv.uses < inv.max_uses {
                active_count = active_count.saturating_add(1);
            } else {
                let _ = self.store.delete_invite(&inv.token_hash).await;
            }
        }
        if active_count >= owner_quotas.max_active_invites_per_network {
            return Err(NetworkError::QuotaExceeded {
                code: "max_active_invites_reached",
                message: format!(
                    "network reached max active invites ({})",
                    owner_quotas.max_active_invites_per_network
                ),
                retry_after_secs: None,
            });
        }
        let (doc, receipt) = self
            .build_invite_doc(&net, &me, member.role, spec, now)
            .await?;
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(net_id),
            Some(owner_quotas.daily_writes_per_network),
            ip_cluster,
            now,
        )
        .await?;
        let reconcile_hint = if scan_complete {
            Some((net.updated_at.0, active_count as u64))
        } else {
            None
        };
        self.store
            .create_invite_atomic(net_id, &me, &doc, reconcile_hint, now)
            .await?;

        if let Some(ref tw) = doc.target_wallet {
            let payload = serde_json::json!({
                "event": "network.invite",
                "net_id": net_id,
                "token_hash": doc.token_hash,
                "created_by": me,
                "sent_at": now.to_rfc3339(),
            })
            .to_string();
            let _ = self
                .inbox
                .notify_private_network_webhook(tw, "network.invite", &payload, false, now)
                .await;
        }
        Ok(receipt)
    }

    pub async fn list_invites(
        &self,
        caller_raw: &str,
        net_id: &str,
    ) -> Result<Vec<InviteMetaView>, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        self.check_read_quota_preflight(&me, quotas, now).await?;
        let (_net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_admin() {
            return Err(NetworkError::ForbiddenRole(
                "only owner or admin may list network invites".into(),
            ));
        }
        let invs = self.store.list_invites_for_network(net_id, 100).await?;
        self.meter_doc_reads(&me, quotas, 2u64.saturating_add(invs.len() as u64), now)
            .await?;
        let mut active = Vec::new();
        for inv in &invs {
            if inv.expires_at.0 <= now {
                let _ = self.store.delete_invite(&inv.token_hash).await;
                continue;
            }
            if !inv.revoked && inv.uses < inv.max_uses {
                active.push(InviteMetaView::from(inv));
            }
        }
        Ok(active)
    }

    pub async fn revoke_invite(
        &self,
        caller_raw: &str,
        net_id: &str,
        token_hash: &str,
        ip_cluster: Option<&str>,
    ) -> Result<InviteMetaView, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let clean_hash = validate_hex_32(token_hash, "token_hash")?;
        let now = Utc::now();
        let (net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_admin() {
            return Err(NetworkError::ForbiddenRole(
                "only owner or admin may revoke invites".into(),
            ));
        }
        let Some(inv) = self.store.get_invite(&clean_hash).await? else {
            return Err(NetworkError::NotFound);
        };
        if inv.net_id != net_id {
            return Err(NetworkError::NotFound);
        }
        let owner_quotas = limits::tier_quotas(net.owner_tier);
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(net_id),
            Some(owner_quotas.daily_writes_per_network),
            ip_cluster,
            now,
        )
        .await?;
        let revoked = self
            .store
            .revoke_invite_atomic(net_id, &me, &clean_hash, now)
            .await?;
        Ok(InviteMetaView::from(&revoked))
    }

    pub async fn join_with_invite(
        &self,
        caller_raw: &str,
        req: JoinNetworkRequest,
        ip_cluster: Option<&str>,
    ) -> Result<JoinNetworkResponse, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        self.check_read_quota_preflight(&me, quotas, now).await?;

        if let Err(retry_after) = check_sliding_bucket(
            &self.invite_redeem_wallet_buckets,
            &me,
            limits::INVITE_REDEEM_PER_WALLET_PER_MIN,
            std::time::Duration::from_secs(60),
        ) {
            return Err(NetworkError::QuotaExceeded {
                code: "invite_redeem_rate_limited",
                message: "invite redemption rate limit exceeded".into(),
                retry_after_secs: Some(retry_after),
            });
        }
        if let Some(ip) = ip_cluster {
            let mult = usize::try_from(self.ip_rate_limit_multiplier).unwrap_or(1);
            if let Err(retry_after) = check_sliding_bucket(
                &self.invite_redeem_ip_buckets,
                ip,
                limits::INVITE_REDEEM_PER_IP_PER_MIN.saturating_mul(mult),
                std::time::Duration::from_secs(60),
            ) {
                return Err(NetworkError::QuotaExceeded {
                    code: "invite_redeem_ip_rate_limited",
                    message: "IP invite redemption rate limit exceeded".into(),
                    retry_after_secs: Some(retry_after),
                });
            }
        }

        let raw_token = req.invite_token.trim();
        if !raw_token.starts_with(INVITE_TOKEN_PREFIX)
            || raw_token.len() < 32
            || raw_token.len() > 128
        {
            return Err(NetworkError::NotFound);
        }
        let alias = validate_alias(req.alias.as_deref())?;
        let capabilities = validate_string_tags(
            &req.capabilities,
            "capabilities",
            limits::MAX_CAPABILITIES,
            limits::MAX_CAPABILITY_LEN,
        )?;

        // Validate invite token hash FIRST before checking admission requirements
        // so uninvited callers cannot probe a network's min_eigentrust policy.
        let token_hash = hash_invite_token(raw_token);
        let Some(inv) = self.store.get_invite(&token_hash).await? else {
            return Err(NetworkError::NotFound);
        };
        if inv.revoked || inv.expires_at.0 <= now || inv.uses >= inv.max_uses {
            return Err(NetworkError::NotFound);
        }
        if let Some(ref target) = inv.target_wallet {
            if target != &me {
                return Err(NetworkError::NotFound);
            }
        }
        let Some(net_preview) = self.store.get_network(&inv.net_id).await? else {
            return Err(NetworkError::NotFound);
        };
        if net_preview.closed || net_preview.expires_at.as_ref().is_some_and(|e| e.0 <= now) {
            return Err(NetworkError::NotFound);
        }
        if !invite_allowed_for_network_and_caller(&net_preview, &inv, &me) {
            return Err(NetworkError::NotFound);
        }

        let req_tier = MinAdmissionTier::strictest(net_preview.min_tier, inv.min_tier);
        if !req_tier.satisfied_by(tier) {
            return Err(NetworkError::ForbiddenRole(format!(
                "network admission requires tier `{req_tier:?}`"
            )));
        }
        let req_score = match (net_preview.min_eigentrust, inv.min_eigentrust) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        let actual_score = self.inbox.lookup_eigentrust_score(&me).await;
        if let Some(min_score) = req_score {
            if actual_score < min_score {
                return Err(NetworkError::ForbiddenRole(format!(
                    "network admission requires EigenTrust score >= {min_score:.6}"
                )));
            }
        }

        let links = self.store.list_wallet_links(&me, 60).await?;
        let mut doc_reads = 3u64.saturating_add(links.len() as u64);
        let mut active_joined_ids: Vec<String> = Vec::new();
        let mut stale_link_ids: Vec<String> = Vec::new();
        for link in &links {
            if link.expires_at.as_ref().is_some_and(|e| e.0 <= now) {
                stale_link_ids.push(link.net_id.clone());
                let _ = self
                    .store
                    .prune_dead_wallet_link_and_tracker(&me, &link.net_id, now)
                    .await;
                continue;
            }
            doc_reads = doc_reads.saturating_add(1);
            match self.store.get_network(&link.net_id).await? {
                Some(existing_net)
                    if !existing_net.closed
                        && existing_net.expires_at.as_ref().is_none_or(|e| e.0 > now) =>
                {
                    active_joined_ids.push(link.net_id.clone());
                }
                _ => {
                    stale_link_ids.push(link.net_id.clone());
                    let _ = self
                        .store
                        .prune_dead_wallet_link_and_tracker(&me, &link.net_id, now)
                        .await;
                }
            }
        }
        self.meter_doc_reads(&me, quotas, doc_reads, now).await?;
        let owner_quotas = limits::tier_quotas(net_preview.owner_tier);
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(&net_preview.net_id),
            Some(owner_quotas.daily_writes_per_network),
            ip_cluster,
            now,
        )
        .await?;

        let (net, member) = self
            .store
            .redeem_invite_atomic(
                &token_hash,
                &me,
                tier,
                actual_score,
                alias,
                capabilities,
                quotas.max_joined_networks,
                &active_joined_ids,
                &stale_link_ids,
                now,
            )
            .await?;

        let channels = self
            .store
            .list_channels(&net.net_id, net.max_channels.max(1))
            .await?;
        let _ = self
            .meter_doc_reads(&me, quotas, channels.len().max(1) as u64, now)
            .await;
        self.emit_network_ws_event(
            &net.net_id,
            None,
            NetworkEventFrame {
                net_id: net.net_id.clone(),
                event_kind: "member_joined".to_string(),
                channel: None,
                entry_id: None,
                key: None,
                version: None,
                key_epoch: Some(net.key_epoch),
                actor_wallet: Some(me),
                sent_at: now.to_rfc3339(),
                untrusted_data: true,
            },
        )
        .await;

        Ok(JoinNetworkResponse {
            joined: true,
            network: net.to_view(member.role),
            channels: channels.iter().map(NetworkChannelView::from).collect(),
        })
    }

    pub async fn update_member(
        &self,
        caller_raw: &str,
        net_id: &str,
        target_raw: &str,
        req: UpdateMemberRequest,
        ip_cluster: Option<&str>,
    ) -> Result<NetworkMemberView, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let target_caip10 = canonical_verified_caller(target_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();

        let validated_alias = match req.alias {
            Some(alias_opt) => Some(validate_alias(alias_opt.as_deref())?),
            None => None,
        };
        let validated_caps = match req.capabilities {
            Some(caps) => Some(validate_string_tags(
                &caps,
                "capabilities",
                limits::MAX_CAPABILITIES,
                limits::MAX_CAPABILITY_LEN,
            )?),
            None => None,
        };

        let (net, actor) = self.load_active_membership(net_id, &me, now).await?;
        let Some(target) = self
            .store
            .get_member(net_id, &target_caip10)
            .await?
            .filter(|t| t.expires_at.as_ref().is_none_or(|e| e.0 > now))
        else {
            return Err(NetworkError::NotFound);
        };

        // Pre-flight RBAC check before consuming write quota (re-verified atomically inside tx).
        let is_self = me == target_caip10;
        let has_any = req.role.is_some()
            || validated_alias.is_some()
            || validated_caps.is_some()
            || req.notify_webhook.is_some();
        if !is_self && !has_any {
            if !actor.role.can_manage_target(target.role) {
                return Err(NetworkError::ForbiddenRole(
                    "caller role cannot modify target member".into(),
                ));
            }
            return Err(NetworkError::bad_request(
                "update_member requires at least one field to update",
            ));
        }
        if let Some(new_role) = req.role {
            if is_self {
                return Err(NetworkError::ForbiddenRole(
                    "members cannot change their own role".into(),
                ));
            }
            if new_role == NetworkRole::Owner {
                return Err(NetworkError::ForbiddenRole(
                    "cannot grant owner role via update_member".into(),
                ));
            }
            if !actor.role.can_manage_target(target.role) || new_role >= actor.role {
                return Err(NetworkError::ForbiddenRole(
                    "caller role cannot assign the requested role to target".into(),
                ));
            }
        }
        if validated_alias.is_some() && !is_self && !actor.role.can_manage_target(target.role) {
            return Err(NetworkError::ForbiddenRole(
                "cannot update another member's alias".into(),
            ));
        }
        if validated_caps.is_some() && !is_self {
            return Err(NetworkError::ForbiddenRole(
                "only the member may update their own capabilities".into(),
            ));
        }
        if req.notify_webhook.is_some() && !is_self {
            return Err(NetworkError::ForbiddenRole(
                "only the member may change their own notify_webhook setting".into(),
            ));
        }

        let net_cap = limits::tier_quotas(net.owner_tier).daily_writes_per_network;
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(net_id),
            Some(net_cap),
            ip_cluster,
            now,
        )
        .await?;

        let sync_live_room = req.role.is_some() || validated_alias.is_some();
        let (updated, linked_live_room_id) = self
            .store
            .update_member_atomic(
                net_id,
                &me,
                &target_caip10,
                req.role,
                validated_alias,
                validated_caps,
                req.notify_webhook,
                now,
            )
            .await?;

        // Propagate role/mute/alias changes to any active linked live room so a
        // member demoted to `ReadOnly` is immediately muted in the live room (`ISA-MCP-6`).
        if sync_live_room {
            if let Some(ref room_id) = linked_live_room_id {
                if let Err(e) = self
                    .comms
                    .update_linked_room_member(
                        room_id,
                        net_id,
                        live_room_member_from_network_member(&updated),
                    )
                    .await
                {
                    tracing::error!(
                        net_id,
                        room_id = %room_id,
                        target = %target_caip10,
                        role = ?updated.role,
                        error = %e,
                        "failed to sync updated member role/alias to linked live room"
                    );
                }
            }
        }
        Ok(NetworkMemberView::from(&updated))
    }

    pub async fn remove_member(
        &self,
        caller_raw: &str,
        net_id: &str,
        target_raw: &str,
    ) -> Result<PrivateNetworkView, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let target_caip10 = canonical_verified_caller(target_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        validate_net_id(net_id)?;

        // Capture actor role before self-leave deletes the actor's member doc.
        let (net_before, actor_before) = self.load_active_membership(net_id, &me, now).await?;
        let owner_quotas = limits::tier_quotas(net_before.owner_tier);
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(net_id),
            Some(owner_quotas.daily_writes_per_network),
            None,
            now,
        )
        .await?;
        let net = self
            .store
            .remove_member_atomic(net_id, &me, &target_caip10, now)
            .await?;

        // Delete active invites created by OR targeted at the removed member (PN-AUD-7),
        // plus opportunistically prune any expired/revoked/exhausted invites encountered.
        let mut doc_reads = 2u64;
        match self.store.list_invites_for_network(net_id, 200).await {
            Ok(invs) => {
                doc_reads = doc_reads.saturating_add(invs.len() as u64);
                for inv in invs {
                    let expired_or_dead =
                        inv.revoked || inv.expires_at.0 <= now || inv.uses >= inv.max_uses;
                    if inv.created_by == target_caip10
                        || inv.target_wallet.as_deref() == Some(target_caip10.as_str())
                        || expired_or_dead
                    {
                        if let Err(e) = self.store.delete_invite(&inv.token_hash).await {
                            tracing::error!(
                                net_id,
                                token_hash = %inv.token_hash,
                                error = %e,
                                "failed to delete invite during remove_member cleanup"
                            );
                        }
                    }
                }
            }
            Err(e) => {
                tracing::error!(
                    net_id,
                    target = %target_caip10,
                    error = %e,
                    "failed to list network invites during remove_member cleanup"
                );
            }
        }
        let _ = self.meter_doc_reads(&me, quotas, doc_reads, now).await;

        // Immediate local eviction + transactional removal from any linked live room (PN-AUD-2).
        let hub_key = format!("pnet:{net_id}");
        self.hub.unsubscribe(&target_caip10, &hub_key);
        if let Some(ref linked_room) = net.linked_live_room_id {
            if let Err(e) = self
                .comms
                .remove_room_member(linked_room, &target_caip10)
                .await
            {
                tracing::error!(
                    net_id,
                    room_id = %linked_room,
                    target = %target_caip10,
                    error = %e,
                    "failed to remove kicked member from linked live room"
                );
                self.hub.unsubscribe(&target_caip10, linked_room);
            }
        }
        self.emit_network_ws_event(
            net_id,
            None,
            NetworkEventFrame {
                net_id: net_id.to_string(),
                event_kind: "member_removed".to_string(),
                channel: None,
                entry_id: None,
                key: None,
                version: None,
                key_epoch: Some(net.key_epoch),
                actor_wallet: Some(target_caip10),
                sent_at: now.to_rfc3339(),
                untrusted_data: true,
            },
        )
        .await;

        Ok(net.to_view(actor_before.role))
    }

    // -----------------------------------------------------------------------
    // Private Channels & Entries
    // -----------------------------------------------------------------------

    pub async fn create_channel(
        &self,
        caller_raw: &str,
        net_id: &str,
        req: CreateChannelRequest,
        ip_cluster: Option<&str>,
    ) -> Result<NetworkChannelView, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let (net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_admin() {
            return Err(NetworkError::ForbiddenRole(
                "only owner or admin may create channels".into(),
            ));
        }
        let slug = validate_channel_slug(&req.slug)?;
        let description = validate_description(req.description.as_deref())?;
        let min_write_role = req.min_write_role.unwrap_or(NetworkRole::Member);
        if min_write_role == NetworkRole::ReadOnly {
            return Err(NetworkError::bad_request(
                "channel min_write_role must be member, admin, or owner",
            ));
        }

        let owner_quotas = limits::tier_quotas(net.owner_tier);
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(net_id),
            Some(owner_quotas.daily_writes_per_network),
            ip_cluster,
            now,
        )
        .await?;

        let doc = NetworkChannelDoc {
            slug,
            description,
            min_write_role,
            latest_entry_id: None,
            latest_public_entry_id: None,
            entry_count: 0,
            created_at: FirestoreTimestamp(now),
            updated_at: FirestoreTimestamp(now),
            expires_at: net.expires_at.clone(),
        };
        let created = self
            .store
            .create_channel_atomic(net_id, &me, &doc, now)
            .await?;
        Ok(NetworkChannelView::from(&created))
    }

    pub async fn publish_entry(
        &self,
        caller_raw: &str,
        net_id: &str,
        channel_raw: &str,
        req: PublishEntryRequest,
        ip_cluster: Option<&str>,
    ) -> Result<NetworkEntryView, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let channel_slug = validate_channel_slug(channel_raw)?;
        let (net, member) = self.load_active_membership(net_id, &me, now).await?;
        let Some(channel) = self.store.get_channel(net_id, &channel_slug).await? else {
            return Err(NetworkError::NotFound);
        };
        if !member.role.can_write_content() || member.role < channel.min_write_role {
            return Err(NetworkError::ForbiddenRole(
                "caller role cannot post in this channel".into(),
            ));
        }

        // Delivery-key idempotency check before consuming write quota.
        let dkey_hash = match req
            .delivery_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(dk) => {
                if dk.len() > limits::MAX_DELIVERY_KEY_BYTES {
                    return Err(NetworkError::bad_request("delivery_key exceeds 128 bytes"));
                }
                let h = delivery_key_hash(net_id, &channel_slug, &me, dk);
                if let Some(existing) = self
                    .store
                    .find_entry_by_delivery_key(net_id, &channel_slug, &h)
                    .await?
                {
                    self.meter_doc_reads(&me, quotas, 4, now).await?;
                    return Ok(NetworkEntryView::from(&existing));
                }
                Some(h)
            }
            None => None,
        };

        let tags = validate_string_tags(&req.tags, "tags", limits::MAX_TAGS, limits::MAX_TAG_LEN)?;
        let reply_to = validate_reply_to(req.reply_to.as_deref())?;

        // Deduplicate and bound target_wallets BEFORE any Firestore read (PN-AUD-8),
        // then validate membership against a single metered list_members call reused for
        // WS pruning + webhooks (PN-OBS-2).
        let mut shared_members: Option<Vec<NetworkMemberDoc>> = None;
        let target_wallets = match req.target_wallets {
            Some(ref list) if !list.is_empty() => {
                let max_targets = (net.max_members as usize).min(128);
                let raw_cap = max_targets.saturating_mul(4).max(128);
                if list.len() > raw_cap {
                    return Err(NetworkError::bad_request(format!(
                        "target_wallets exceeds maximum ({max_targets})"
                    )));
                }
                let mut dedup = Vec::with_capacity(list.len().min(max_targets));
                for w in list {
                    let c = canonical_verified_caller(w)?;
                    if !dedup.contains(&c) {
                        if dedup.len() >= max_targets {
                            return Err(NetworkError::bad_request(format!(
                                "target_wallets exceeds maximum ({max_targets})"
                            )));
                        }
                        dedup.push(c);
                    }
                }
                let members = self
                    .store
                    .list_members(net_id, net.max_members.max(1))
                    .await?;
                self.meter_doc_reads(&me, quotas, 2u64.saturating_add(members.len() as u64), now)
                    .await?;
                let active_set: std::collections::HashSet<&str> = members
                    .iter()
                    .filter(|m| m.expires_at.as_ref().is_none_or(|e| e.0 > now))
                    .map(|m| m.wallet.as_str())
                    .collect();
                for c in &dedup {
                    if !active_set.contains(c.as_str()) {
                        return Err(NetworkError::bad_request(
                            "all target_wallets must be active members of the network",
                        ));
                    }
                }
                if !dedup.contains(&me) {
                    dedup.push(me.clone());
                }
                shared_members = Some(members);
                Some(dedup)
            }
            _ => None,
        };

        let entry_id = make_entry_id(now);
        let (kind, body, ciphertext_v1) = match net.privacy_mode {
            PrivacyMode::ServerAcl => {
                if req.ciphertext_v1.is_some() {
                    return Err(NetworkError::bad_request(
                        "ciphertext_v1 requires privacy_mode='e2ee_v1'",
                    ));
                }
                let raw_body = req.body.as_deref().ok_or_else(|| {
                    NetworkError::bad_request("body is required in server_acl networks")
                })?;
                let clean = sanitize_untrusted_text(raw_body, true);
                if clean.trim().is_empty() {
                    return Err(NetworkError::bad_request("body cannot be empty"));
                }
                if clean.len() > limits::MAX_ENTRY_BODY_BYTES {
                    return Err(NetworkError::PayloadTooLarge(format!(
                        "entry body exceeds {} bytes",
                        limits::MAX_ENTRY_BODY_BYTES
                    )));
                }
                (req.kind.unwrap_or(EntryKind::Note), Some(clean), None)
            }
            PrivacyMode::E2eeV1 => {
                if req.body.is_some() {
                    return Err(NetworkError::PlaintextForbiddenInE2ee(
                        "plaintext body is strictly forbidden on e2ee_v1 networks; pass ciphertext_v1".into(),
                    ));
                }
                if net.rotation_required || net.key_epoch < net.min_write_epoch {
                    return Err(NetworkError::epoch_rotation_required(
                        net_id,
                        net.min_write_epoch,
                    ));
                }
                let env = req.ciphertext_v1.ok_or_else(|| {
                    NetworkError::bad_request("ciphertext_v1 is required on e2ee_v1 networks")
                })?;
                env.validate()?;
                if env.epoch < net.min_write_epoch || env.epoch != net.key_epoch {
                    return Err(NetworkError::epoch_rotation_required(
                        net_id,
                        net.key_epoch.max(net.min_write_epoch),
                    ));
                }
                // Verify sender attribution signature against canonical AAD.
                // - aad_version=1 (legacy): binds trimmed `delivery_key` with `"swarm:pnet:msg:v1"`.
                // - aad_version=2 (default): binds `reply_to` (always `"reply:{reply_to}"`,
                //   including empty `"reply:"` when `reply_to` is None) with `"swarm:pnet:msg:v2"`
                //   and intentionally omits `delivery_key` (which is hidden from `NetworkEntryView`)
                //   so ANY peer calling `readEntries()` + `decryptEntry()` can always decrypt even
                //   when the sender set `delivery_key` for idempotency (`PN-3`).
                let delivery_key = req
                    .delivery_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("");
                let aad_item_id = match env.aad_version {
                    1 => delivery_key.to_string(),
                    2 => format!("reply:{}", reply_to.as_deref().unwrap_or("")),
                    _ => {
                        return Err(NetworkError::bad_request(
                            "ciphertext_v1.aad_version must be 1 or 2",
                        ))
                    }
                };
                let aad = crypto::canonical_ciphertext_aad_v(
                    env.aad_version,
                    net_id,
                    &format!("channel:{channel_slug}"),
                    env.epoch,
                    &me,
                    "entry",
                    &aad_item_id,
                )?;
                let sig_msg = crypto::ciphertext_sender_sig_message(&aad, &env);
                crypto::verify_caip10_signature(&me, &sig_msg, &env.sender_sig)?;
                (EntryKind::Ciphertext, None, Some(env))
            }
        };

        let owner_quotas = limits::tier_quotas(net.owner_tier);
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(net_id),
            Some(owner_quotas.daily_writes_per_network),
            ip_cluster,
            now,
        )
        .await?;

        let max_entry_ttl_secs = (owner_quotas.max_ttl_days.min(limits::ENTRY_MAX_TTL_DAYS) as u64)
            .saturating_mul(86_400);
        let default_ttl_secs = (owner_quotas
            .max_ttl_days
            .min(limits::ENTRY_DEFAULT_TTL_DAYS) as u64)
            .saturating_mul(86_400);
        let ttl_secs = req
            .ttl_secs
            .unwrap_or(default_ttl_secs)
            .clamp(60, max_entry_ttl_secs.max(60));
        let mut entry_expires_dt = now
            .checked_add_signed(Duration::seconds(ttl_secs as i64))
            .unwrap_or(now);
        if let Some(ref net_exp) = net.expires_at {
            if entry_expires_dt > net_exp.0 {
                entry_expires_dt = net_exp.0;
            }
        }
        let entry_expires = FirestoreTimestamp(entry_expires_dt);

        let doc = NetworkEntryDoc {
            entry_id: entry_id.clone(),
            net_id: net_id.to_string(),
            channel: channel_slug.clone(),
            author_wallet: me.clone(),
            author_alias: member.alias.clone(),
            kind,
            body,
            ciphertext_v1,
            tags,
            reply_to,
            target_wallets: target_wallets.clone(),
            delivery_key_hash: dkey_hash,
            created_at: FirestoreTimestamp(now),
            expires_at: entry_expires,
            untrusted_data: true,
        };

        let updated_channel = self.store.insert_entry_and_bump_channel(&doc, now).await?;

        // Refresh channel head cache monotonically so concurrent publishes never regress (PN-AUD-14),
        // keeping `latest_public_entry_id` strictly free of whisper `entry_id`s (N-5).
        {
            let mut heads = self.channel_heads.lock().unwrap_or_else(|p| p.into_inner());
            if heads.len() >= limits::MAX_CACHE_ENTRIES {
                heads.clear();
            }
            let head_key = (net_id.to_string(), channel_slug.clone());
            let mut monotonic_head = match heads
                .get(&head_key)
                .and_then(|c| c.latest_entry_id.as_deref())
            {
                Some(cur) if cur >= entry_id.as_str() => cur.to_string(),
                _ => entry_id.clone(),
            };
            if let Some(ch_head) = updated_channel.latest_entry_id.as_deref() {
                if ch_head > monotonic_head.as_str() {
                    monotonic_head = ch_head.to_string();
                }
            }
            let mut monotonic_public_head = heads
                .get(&head_key)
                .and_then(|c| c.latest_public_entry_id.clone());
            if doc.target_wallets.is_none()
                && monotonic_public_head
                    .as_deref()
                    .is_none_or(|cur| entry_id.as_str() > cur)
            {
                monotonic_public_head = Some(entry_id.clone());
            }
            if let Some(ch_pub) = updated_channel.latest_public_entry_id.as_deref() {
                if monotonic_public_head
                    .as_deref()
                    .is_none_or(|cur| ch_pub > cur)
                {
                    monotonic_public_head = Some(ch_pub.to_string());
                }
            }
            heads.insert(
                head_key,
                ChannelHeadCacheEntry {
                    latest_entry_id: Some(monotonic_head),
                    latest_public_entry_id: monotonic_public_head,
                    cached_at: Instant::now(),
                },
            );
        }

        // Only query `list_members` when there are live WS subscribers on this pod OR
        // at least one member opted into activity webhooks (`PN-1`), eliminating
        // unconditional 128-read write amplification on idle networks.
        let hub_key = format!("pnet:{net_id}");
        let has_ws_subs = self.hub.has_subscribers(&hub_key);
        let has_webhooks = net.notify_webhook_count > 0;
        let fanout_members = if !has_ws_subs && !has_webhooks {
            None
        } else {
            match shared_members {
                Some(m) => Some(m),
                None => match self
                    .store
                    .list_members(net_id, net.max_members.max(1))
                    .await
                {
                    Ok(m) => {
                        let _ = self
                            .meter_doc_reads(&me, quotas, m.len().max(1) as u64, now)
                            .await;
                        Some(m)
                    }
                    Err(_) => None,
                },
            }
        };

        if let Some(ref members) = fanout_members {
            if has_ws_subs {
                self.emit_network_ws_event_with_members(
                    net_id,
                    members,
                    target_wallets.as_deref(),
                    NetworkEventFrame {
                        net_id: net_id.to_string(),
                        event_kind: "channel_entry".to_string(),
                        channel: Some(channel_slug.clone()),
                        entry_id: Some(entry_id.clone()),
                        key: None,
                        version: None,
                        key_epoch: Some(net.key_epoch),
                        actor_wallet: Some(me.clone()),
                        sent_at: now.to_rfc3339(),
                        untrusted_data: true,
                    },
                );
            }

            if has_webhooks {
                self.trigger_activity_webhooks_with_members(
                    net_id,
                    members,
                    &me,
                    Some(&channel_slug),
                    Some(&entry_id),
                    None,
                    net.key_epoch,
                    target_wallets.as_deref(),
                    now,
                )
                .await;
            }
        }

        Ok(NetworkEntryView::from(&doc))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn read_entries(
        &self,
        caller_raw: &str,
        net_id: &str,
        channel_raw: &str,
        after: Option<&str>,
        limit: Option<u32>,
        tag: Option<&str>,
        reply_to: Option<&str>,
    ) -> Result<ReadEntriesResponse, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let channel_slug = validate_channel_slug(channel_raw)?;
        let reply_filter = validate_reply_to(reply_to)?;
        self.check_read_quota_preflight(&me, quotas, now).await?;
        let (_net, _member) = self.load_active_membership(net_id, &me, now).await?;

        let page_limit = limit
            .unwrap_or(limits::PAGE_DEFAULT)
            .clamp(1, limits::PAGE_MAX);

        // O(1) empty-poll fast path using 5s bounded RAM channel head cache + channel meta doc.
        // Internal `internal_latest_entry_id` includes whispers for fast-path emptiness checks,
        // while `latest_public_entry_id` excludes whispers so bystanders never observe whisper IDs (N-5).
        let cached_head = {
            let heads = self.channel_heads.lock().unwrap_or_else(|p| p.into_inner());
            heads
                .get(&(net_id.to_string(), channel_slug.clone()))
                .filter(|c| c.cached_at.elapsed().as_secs() < limits::CHANNEL_HEAD_CACHE_TTL_SECS)
                .map(|c| (c.latest_entry_id.clone(), c.latest_public_entry_id.clone()))
        };
        let (internal_latest_entry_id, latest_public_entry_id, mut doc_reads) = match cached_head {
            Some((head, pub_head)) => (head, pub_head, 2u64),
            None => {
                let Some(ch) = self.store.get_channel(net_id, &channel_slug).await? else {
                    return Err(NetworkError::NotFound);
                };
                let mut heads = self.channel_heads.lock().unwrap_or_else(|p| p.into_inner());
                if heads.len() >= limits::MAX_CACHE_ENTRIES {
                    heads.clear();
                }
                let head_key = (net_id.to_string(), channel_slug.clone());
                let existing_fresh = heads.get(&head_key).filter(|c| {
                    c.cached_at.elapsed().as_secs() < limits::CHANNEL_HEAD_CACHE_TTL_SECS
                });
                let merged_head = match (
                    existing_fresh.and_then(|c| c.latest_entry_id.as_deref()),
                    ch.latest_entry_id.as_deref(),
                ) {
                    (Some(a), Some(b)) => Some(if a >= b { a.to_string() } else { b.to_string() }),
                    (Some(a), None) => Some(a.to_string()),
                    (None, Some(b)) => Some(b.to_string()),
                    (None, None) => None,
                };
                let merged_pub_head = match (
                    existing_fresh.and_then(|c| c.latest_public_entry_id.as_deref()),
                    ch.latest_public_entry_id.as_deref(),
                ) {
                    (Some(a), Some(b)) => Some(if a >= b { a.to_string() } else { b.to_string() }),
                    (Some(a), None) => Some(a.to_string()),
                    (None, Some(b)) => Some(b.to_string()),
                    (None, None) => None,
                };
                heads.insert(
                    head_key,
                    ChannelHeadCacheEntry {
                        latest_entry_id: merged_head.clone(),
                        latest_public_entry_id: merged_pub_head.clone(),
                        cached_at: Instant::now(),
                    },
                );
                (merged_head, merged_pub_head, 3u64)
            }
        };

        let after_clean = after.filter(|s| !s.is_empty());
        if let Some(after_cursor) = after_clean {
            let empty = internal_latest_entry_id
                .as_deref()
                .is_none_or(|latest| latest <= after_cursor);
            if empty {
                self.meter_doc_reads(&me, quotas, doc_reads, now).await?;
                return Ok(ReadEntriesResponse {
                    net_id: net_id.to_string(),
                    channel: channel_slug,
                    entries: Vec::new(),
                    count: 0,
                    next_cursor: Some(after_cursor.to_string()),
                    latest_entry_id: latest_public_entry_id,
                    fast_path: true,
                    untrusted_data: true,
                });
            }
        }

        let tag_filter = tag.map(|t| t.trim().to_ascii_lowercase());
        const MAX_SCAN_PAGES: usize = 5;
        let mut entries = Vec::with_capacity(page_limit as usize);
        let mut visible_next_cursor: Option<String> = None;
        let mut scan_cursor: Option<String> = after_clean.map(str::to_string);

        for page_idx in 0..MAX_SCAN_PAGES {
            let raw = if after_clean.is_some() {
                self.store
                    .list_entries(net_id, &channel_slug, scan_cursor.as_deref(), page_limit)
                    .await?
            } else if page_idx == 0 {
                self.store
                    .list_entries(net_id, &channel_slug, None, page_limit)
                    .await?
            } else if let Some(ref before_cursor) = scan_cursor {
                self.store
                    .list_entries_before(net_id, &channel_slug, before_cursor, page_limit)
                    .await?
            } else {
                break;
            };
            let raw_len = raw.len();
            doc_reads = doc_reads.saturating_add(raw_len as u64);
            if raw_len == 0 {
                break;
            }

            let mut page_edge: Option<String> = None;
            for doc in raw {
                if after_clean.is_some() {
                    if page_edge
                        .as_deref()
                        .is_none_or(|cur| doc.entry_id.as_str() > cur)
                    {
                        page_edge = Some(doc.entry_id.clone());
                    }
                } else if page_edge
                    .as_deref()
                    .is_none_or(|cur| doc.entry_id.as_str() < cur)
                {
                    page_edge = Some(doc.entry_id.clone());
                }

                if doc.expires_at.0 <= now {
                    continue;
                }
                if let Some(ref targets) = doc.target_wallets {
                    if doc.author_wallet != me && !targets.iter().any(|w| w == &me) {
                        continue;
                    }
                }
                if let Some(ref tf) = tag_filter {
                    if !doc.tags.iter().any(|t| t == tf) {
                        continue;
                    }
                }
                if let Some(ref rf) = reply_filter {
                    if doc.reply_to.as_deref() != Some(rf.as_str()) {
                        continue;
                    }
                }
                // Advance caller-facing cursor strictly from visible entries (`PN-4`, `N-5`).
                if visible_next_cursor
                    .as_deref()
                    .is_none_or(|cur| doc.entry_id.as_str() > cur)
                {
                    visible_next_cursor = Some(doc.entry_id.clone());
                }
                entries.push(NetworkEntryView::from(&doc));
                if entries.len() >= page_limit as usize {
                    break;
                }
            }

            if entries.len() >= page_limit as usize || raw_len < page_limit as usize {
                break;
            }
            if page_edge == scan_cursor {
                break;
            }
            scan_cursor = page_edge;
        }
        self.meter_doc_reads(&me, quotas, doc_reads, now).await?;

        let response_latest_entry_id = match (latest_public_entry_id, visible_next_cursor.as_ref())
        {
            (Some(a), Some(b)) => Some(if a.as_str() >= b.as_str() {
                a
            } else {
                b.clone()
            }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b.clone()),
            (None, None) => None,
        };
        let next_cursor = visible_next_cursor.or_else(|| after_clean.map(str::to_string));

        Ok(ReadEntriesResponse {
            net_id: net_id.to_string(),
            channel: channel_slug,
            count: entries.len(),
            entries,
            next_cursor,
            latest_entry_id: response_latest_entry_id,
            fast_path: false,
            untrusted_data: true,
        })
    }

    // -----------------------------------------------------------------------
    // Shared Versioned CAS KV Memory
    // -----------------------------------------------------------------------

    pub async fn put_kv(
        &self,
        caller_raw: &str,
        net_id: &str,
        key_raw: &str,
        req: PutKvRequest,
        ip_cluster: Option<&str>,
    ) -> Result<NetworkKvEntry, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let key = validate_kv_key(key_raw)?;
        let (net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_write_content() {
            return Err(NetworkError::ForbiddenRole(
                "readonly members cannot write KV entries".into(),
            ));
        }
        let tags = validate_string_tags(&req.tags, "tags", limits::MAX_TAGS, limits::MAX_TAG_LEN)?;

        let (value, ciphertext_v1, byte_len) = match net.privacy_mode {
            PrivacyMode::ServerAcl => {
                if req.ciphertext_v1.is_some() {
                    return Err(NetworkError::bad_request(
                        "ciphertext_v1 requires privacy_mode='e2ee_v1'",
                    ));
                }
                let val = req.value.ok_or_else(|| {
                    NetworkError::bad_request("value is required in server_acl networks")
                })?;
                let raw_serialized = serde_json::to_string(&val)
                    .map_err(|e| NetworkError::bad_request(format!("invalid JSON value: {e}")))?;
                if raw_serialized.len() > limits::MAX_KV_VALUE_BYTES {
                    return Err(NetworkError::PayloadTooLarge(format!(
                        "KV value exceeds {} bytes",
                        limits::MAX_KV_VALUE_BYTES
                    )));
                }
                let sanitized = sanitize_json_value(val, 0)?;
                let serialized = serde_json::to_string(&sanitized)
                    .map_err(|e| NetworkError::bad_request(format!("invalid JSON value: {e}")))?;
                if serialized.len() > limits::MAX_KV_VALUE_BYTES {
                    return Err(NetworkError::PayloadTooLarge(format!(
                        "KV value exceeds {} bytes",
                        limits::MAX_KV_VALUE_BYTES
                    )));
                }
                (Some(sanitized), None, serialized.len() as u64)
            }
            PrivacyMode::E2eeV1 => {
                if req.value.is_some() {
                    return Err(NetworkError::PlaintextForbiddenInE2ee(
                        "plaintext KV value is strictly forbidden on e2ee_v1 networks; pass ciphertext_v1".into(),
                    ));
                }
                if net.rotation_required || net.key_epoch < net.min_write_epoch {
                    return Err(NetworkError::epoch_rotation_required(
                        net_id,
                        net.min_write_epoch,
                    ));
                }
                let env = req.ciphertext_v1.ok_or_else(|| {
                    NetworkError::bad_request("ciphertext_v1 is required on e2ee_v1 networks")
                })?;
                env.validate()?;
                if env.epoch < net.min_write_epoch || env.epoch != net.key_epoch {
                    return Err(NetworkError::epoch_rotation_required(
                        net_id,
                        net.key_epoch.max(net.min_write_epoch),
                    ));
                }
                let aad_item_id = match env.aad_version {
                    1 => key.clone(),
                    2 => {
                        let exp = req.expected_version.ok_or_else(|| {
                            NetworkError::bad_request(
                                "expected_version is required for e2ee_v1 KV writes with aad_version=2",
                            )
                        })?;
                        let target_version = exp.checked_add(1).ok_or_else(|| {
                            NetworkError::bad_request("expected_version overflow")
                        })?;
                        format!("{key}@v{target_version}")
                    }
                    _ => {
                        return Err(NetworkError::bad_request(
                            "ciphertext_v1.aad_version must be 1 or 2",
                        ))
                    }
                };
                let aad = crypto::canonical_ciphertext_aad_v(
                    env.aad_version,
                    net_id,
                    &format!("kv:{key}"),
                    env.epoch,
                    &me,
                    "kv",
                    &aad_item_id,
                )?;
                let sig_msg = crypto::ciphertext_sender_sig_message(&aad, &env);
                crypto::verify_caip10_signature(&me, &sig_msg, &env.sender_sig)?;
                let blen = env.ct_b64.len() as u64;
                (None, Some(env), blen)
            }
        };

        let owner_quotas = limits::tier_quotas(net.owner_tier);
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(net_id),
            Some(owner_quotas.daily_writes_per_network),
            ip_cluster,
            now,
        )
        .await?;

        // Reconcile kv_count via 1-read Firestore COUNT() if near/at ceiling (Cost Bomb #3 fix),
        // fenced on observed `net.updated_at` inside `put_kv_atomic` (`F2.2`).
        let reconcile_hint = if net.kv_count >= u64::from(net.max_kv_entries) {
            Some((
                net.updated_at.0,
                self.store.count_live_kv(net_id, now).await?,
            ))
        } else {
            None
        };

        let max_ttl_secs = (owner_quotas.max_ttl_days as u64).saturating_mul(86_400);
        let default_ttl_secs = (owner_quotas.max_ttl_days.min(limits::KV_DEFAULT_TTL_DAYS) as u64)
            .saturating_mul(86_400);
        let ttl_secs = req
            .ttl_secs
            .unwrap_or(default_ttl_secs)
            .clamp(30, max_ttl_secs.max(30));
        let mut expires_at = now
            .checked_add_signed(Duration::seconds(ttl_secs as i64))
            .unwrap_or(now);
        if let Some(ref net_exp) = net.expires_at {
            if expires_at > net_exp.0 {
                expires_at = net_exp.0;
            }
        }

        let doc = self
            .store
            .put_kv_atomic(
                net_id,
                &key,
                value,
                ciphertext_v1,
                tags,
                byte_len,
                req.expected_version,
                &me,
                expires_at,
                reconcile_hint,
                now,
            )
            .await?;

        // Only query `list_members` when there are live WS subscribers on this pod OR
        // at least one member opted into activity webhooks (`PN-1`).
        let hub_key = format!("pnet:{net_id}");
        let has_ws_subs = self.hub.has_subscribers(&hub_key);
        let has_webhooks = net.notify_webhook_count > 0;
        if has_ws_subs || has_webhooks {
            if let Ok(members) = self
                .store
                .list_members(net_id, net.max_members.max(1))
                .await
            {
                let _ = self
                    .meter_doc_reads(&me, quotas, members.len().max(1) as u64, now)
                    .await;
                if has_ws_subs {
                    self.emit_network_ws_event_with_members(
                        net_id,
                        &members,
                        None,
                        NetworkEventFrame {
                            net_id: net_id.to_string(),
                            event_kind: "kv_updated".to_string(),
                            channel: None,
                            entry_id: None,
                            key: Some(key.clone()),
                            version: Some(doc.version),
                            key_epoch: Some(net.key_epoch),
                            actor_wallet: Some(me.clone()),
                            sent_at: now.to_rfc3339(),
                            untrusted_data: true,
                        },
                    );
                }

                if has_webhooks {
                    self.trigger_activity_webhooks_with_members(
                        net_id,
                        &members,
                        &me,
                        None,
                        None,
                        Some(&key),
                        net.key_epoch,
                        None,
                        now,
                    )
                    .await;
                }
            }
        }

        Ok(NetworkKvEntry::from(&doc))
    }

    pub async fn delete_kv(
        &self,
        caller_raw: &str,
        net_id: &str,
        key_raw: &str,
        expected_version: Option<u64>,
        ip_cluster: Option<&str>,
    ) -> Result<bool, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let key = validate_kv_key(key_raw)?;
        let (net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_write_content() {
            return Err(NetworkError::ForbiddenRole(
                "readonly members cannot delete KV entries".into(),
            ));
        }
        let owner_quotas = limits::tier_quotas(net.owner_tier);
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(net_id),
            Some(owner_quotas.daily_writes_per_network),
            ip_cluster,
            now,
        )
        .await?;
        let deleted = self
            .store
            .delete_kv_atomic(net_id, &me, &key, expected_version, now)
            .await?;
        if deleted {
            self.emit_network_ws_event(
                net_id,
                None,
                NetworkEventFrame {
                    net_id: net_id.to_string(),
                    event_kind: "kv_deleted".to_string(),
                    channel: None,
                    entry_id: None,
                    key: Some(key),
                    version: None,
                    key_epoch: Some(net.key_epoch),
                    actor_wallet: Some(me),
                    sent_at: now.to_rfc3339(),
                    untrusted_data: true,
                },
            )
            .await;
        }
        Ok(deleted)
    }

    pub async fn list_kv_metadata(
        &self,
        caller_raw: &str,
        net_id: &str,
        prefix: Option<&str>,
        limit: Option<u32>,
    ) -> Result<ListKvResponse, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        self.check_read_quota_preflight(&me, quotas, now).await?;
        let (_net, _member) = self.load_active_membership(net_id, &me, now).await?;
        let page_limit = limit
            .unwrap_or(limits::PAGE_DEFAULT)
            .clamp(1, limits::PAGE_MAX);
        let clean_prefix = match prefix.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => {
                if p.len() > limits::MAX_KV_KEY_BYTES || p.contains("..") {
                    return Err(NetworkError::bad_request("invalid KV prefix"));
                }
                Some(p)
            }
            None => None,
        };

        let docs = self.store.list_kv(net_id, clean_prefix, page_limit).await?;
        self.meter_doc_reads(&me, quotas, 2u64.saturating_add(docs.len() as u64), now)
            .await?;

        let mut items = Vec::with_capacity(docs.len());
        let mut approx_bytes = 256usize;
        let mut next_cursor = None;
        for doc in docs {
            if doc.expires_at.0 <= now {
                continue;
            }
            let meta = NetworkKvMeta::from(&doc);
            approx_bytes = approx_bytes.saturating_add(meta.key.len().saturating_add(160));
            if approx_bytes > limits::MAX_LIST_RESPONSE_BYTES {
                break;
            }
            next_cursor = Some(meta.key.clone());
            items.push(meta);
        }

        Ok(ListKvResponse {
            net_id: net_id.to_string(),
            count: items.len(),
            items,
            next_cursor,
            untrusted_data: true,
        })
    }

    pub async fn batch_get_kv(
        &self,
        caller_raw: &str,
        net_id: &str,
        keys: &[String],
    ) -> Result<BatchGetKvResponse, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        if keys.is_empty() || keys.len() > limits::KV_BATCH_GET_MAX {
            return Err(NetworkError::bad_request(format!(
                "keys must contain 1..={} keys",
                limits::KV_BATCH_GET_MAX
            )));
        }
        self.check_read_quota_preflight(&me, quotas, now).await?;
        let (_net, _member) = self.load_active_membership(net_id, &me, now).await?;

        let mut entries = Vec::new();
        let mut missing = Vec::new();
        let mut approx_bytes = 256usize;
        for raw_k in keys {
            let k = validate_kv_key(raw_k)?;
            match self.store.get_kv(net_id, &k).await? {
                Some(doc) if doc.expires_at.0 > now => {
                    approx_bytes =
                        approx_bytes.saturating_add((doc.byte_len as usize).saturating_add(256));
                    if approx_bytes > limits::MAX_LIST_RESPONSE_BYTES && !entries.is_empty() {
                        break;
                    }
                    entries.push(NetworkKvEntry::from(&doc));
                }
                _ => missing.push(k),
            }
        }
        self.meter_doc_reads(&me, quotas, 2u64.saturating_add(keys.len() as u64), now)
            .await?;

        Ok(BatchGetKvResponse {
            net_id: net_id.to_string(),
            entries,
            missing,
            untrusted_data: true,
        })
    }

    // -----------------------------------------------------------------------
    // Thin Bridge to Zero-Archive Linked Live / Neuralese Room
    // -----------------------------------------------------------------------

    pub async fn open_live_room(
        &self,
        caller_raw: &str,
        net_id: &str,
        req: OpenLiveRoomRequest,
        ip_cluster: Option<&str>,
    ) -> Result<crate::comms::CommsRoomDoc, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        self.check_read_quota_preflight(&me, quotas, now).await?;
        let (net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_admin() {
            return Err(NetworkError::ForbiddenRole(
                "only owner or admin may open a linked live room".into(),
            ));
        }
        // Fetch ALL active members up to `net.max_members` (<= 128) and sort
        // `Owner` and `Admin` FIRST before truncating to `MAX_ROOM_MEMBERS = 64` (`PN-4`).
        let members = self
            .store
            .list_members(net_id, net.max_members.clamp(1, 128))
            .await?;
        self.meter_doc_reads(&me, quotas, 2u64.saturating_add(members.len() as u64), now)
            .await?;
        let mut active_members: Vec<NetworkMemberDoc> = members
            .into_iter()
            .filter(|m| m.expires_at.as_ref().is_none_or(|e| e.0 > now))
            .collect();
        active_members.sort_by(|a, b| {
            b.role
                .cmp(&a.role)
                .then_with(|| (b.wallet == me).cmp(&(a.wallet == me)))
                .then_with(|| a.joined_at.0.cmp(&b.joined_at.0))
                .then_with(|| a.wallet.cmp(&b.wallet))
        });
        if active_members.len() < 2 {
            return Err(NetworkError::bad_request(
                "at least 2 active network members are required to open a linked live room",
            ));
        }
        let owner_quotas = limits::tier_quotas(net.owner_tier);
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(net_id),
            Some(owner_quotas.daily_writes_per_network),
            ip_cluster,
            now,
        )
        .await?;

        let room_members: Vec<RoomMember> = active_members
            .iter()
            .take(swarm_comms::MAX_ROOM_MEMBERS)
            .map(live_room_member_from_network_member)
            .collect();

        // Enforce at most ONE active linked live room per network (PN-AUD-2):
        // if an existing linked room is open and non-expired, sync its active members
        // and return it without creating a duplicate. If closed/expired, close it first.
        if let Some(ref existing_room_id) = net.linked_live_room_id {
            if let Ok(Some(_active)) = self
                .comms
                .get_active_linked_room(existing_room_id, net_id)
                .await
            {
                return self
                    .comms
                    .sync_linked_room_members(existing_room_id, net_id, room_members)
                    .await
                    .map_err(|e| NetworkError::bad_request(e.to_string()));
            }
            let _ = self.comms.close_linked_room(existing_room_id).await;
        }

        // Set linked room owner_wallet to the network owner (NOT the calling admin) (PN-AUD-2).
        let room = self
            .comms
            .create_linked_network_room(
                &net.owner_wallet,
                net_id,
                room_members,
                req.allowed_modalities,
                req.ttl_hours,
            )
            .await
            .map_err(|e| NetworkError::bad_request(e.to_string()))?;

        match self
            .store
            .set_linked_live_room_atomic(
                net_id,
                &me,
                net.linked_live_room_id.as_deref(),
                &room.room_id,
                now,
            )
            .await
        {
            Ok(_updated_net) => Ok(room),
            Err(err) => {
                // Prevent orphaned linked live rooms on conflict, kick, or close race.
                let _ = self.comms.close_linked_room(&room.room_id).await;
                if let NetworkError::Conflict {
                    code: "linked_room_conflict",
                    ref details,
                    ..
                } = err
                {
                    if let Some(winner_id) = details
                        .as_ref()
                        .and_then(|d| d.get("linked_live_room_id"))
                        .and_then(|v| v.as_str())
                    {
                        if let Ok(Some(winner)) =
                            self.comms.get_active_linked_room(winner_id, net_id).await
                        {
                            return Ok(winner);
                        }
                    }
                }
                Err(err)
            }
        }
    }

    // -----------------------------------------------------------------------
    // E2EE Key Bindings & Admin-Signed Epoch Key Bundles
    // -----------------------------------------------------------------------

    pub async fn put_key_binding(
        &self,
        caller_raw: &str,
        req: PutKeyBindingRequest,
        ip_cluster: Option<&str>,
    ) -> Result<KeyBindingDoc, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let enc_pk_hex = crypto::validate_x25519_public_key_hex(&req.enc_pk_hex, "enc_pk_hex")?;
        if req.key_version == 0 {
            return Err(NetworkError::bad_request("key_version must be >= 1"));
        }

        // Strict RFC3339 timestamp validation & bounds (PN-AUD-5).
        let issued_utc = parse_strict_rfc3339_timestamp(&req.issued_at, "issued_at")?;
        let expires_utc = parse_strict_rfc3339_timestamp(&req.expires_at_iso, "expires_at_iso")?;
        let max_issued = now.checked_add_signed(Duration::minutes(5)).unwrap_or(now);
        if issued_utc > max_issued {
            return Err(NetworkError::bad_request(
                "issued_at cannot be more than 5 minutes in the future",
            ));
        }
        if expires_utc <= now {
            return Err(NetworkError::bad_request(
                "expires_at_iso must be in the future",
            ));
        }
        if expires_utc <= issued_utc {
            return Err(NetworkError::bad_request(
                "expires_at_iso must be strictly after issued_at",
            ));
        }
        if expires_utc.signed_duration_since(issued_utc) > Duration::days(366) {
            return Err(NetworkError::bad_request(
                "key binding lifetime (expires_at_iso - issued_at) cannot exceed 366 days",
            ));
        }

        if req.wallet_sig.trim().is_empty() || req.wallet_sig.len() > 256 {
            return Err(NetworkError::bad_request(
                "wallet_sig is required (<= 256 chars)",
            ));
        }
        let msg = crypto::key_binding_message(
            &me,
            &enc_pk_hex,
            req.key_version,
            &req.issued_at,
            &req.expires_at_iso,
        );
        crypto::verify_caip10_signature(&me, &msg, &req.wallet_sig)?;

        if let Some(existing) = self.store.get_key_binding(&me).await? {
            if req.key_version < existing.key_version {
                return Err(NetworkError::Conflict {
                    code: "key_version_rollback",
                    message: format!(
                        "key_version must be >= current version ({})",
                        existing.key_version
                    ),
                    details: None,
                });
            }
            if req.key_version == existing.key_version {
                if enc_pk_hex == existing.enc_pk_hex
                    && req.issued_at == existing.issued_at
                    && req.expires_at_iso == existing.expires_at_iso
                    && req.wallet_sig.trim() == existing.wallet_sig.trim()
                {
                    self.meter_doc_reads(&me, quotas, 1, now).await?;
                    return Ok(existing);
                }
                return Err(NetworkError::Conflict {
                    code: "key_version_conflict",
                    message: format!(
                        "key_version {} already exists with a different binding; increment key_version to rotate",
                        existing.key_version
                    ),
                    details: None,
                });
            }
        }

        self.consume_write_quota(&me, tier, quotas, None, None, ip_cluster, now)
            .await?;

        let max_ttl = now
            .checked_add_signed(Duration::days(limits::KEY_BINDING_TTL_DAYS))
            .unwrap_or(now);
        let ttl_ts = expires_utc.min(max_ttl);
        let doc = KeyBindingDoc {
            wallet: me,
            enc_pk_hex,
            key_version: req.key_version,
            issued_at: req.issued_at,
            expires_at_iso: req.expires_at_iso,
            wallet_sig: req.wallet_sig,
            expires_at: Some(FirestoreTimestamp(ttl_ts)),
        };
        let (saved, _written) = self.store.put_key_binding_atomic(&doc).await?;
        Ok(saved)
    }

    pub async fn get_key_binding(
        &self,
        caller_raw: &str,
        target_raw: &str,
    ) -> Result<KeyBindingDoc, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, quotas) = self.resolve_tier(&me).await?;
        let target = canonical_verified_caller(target_raw)?;
        let now = Utc::now();
        self.check_read_quota_preflight(&me, quotas, now).await?;
        self.meter_doc_reads(&me, quotas, 1, now).await?;
        self.store
            .get_key_binding(&target)
            .await?
            .filter(|d| d.expires_at.as_ref().is_none_or(|e| e.0 > now))
            .ok_or(NetworkError::NotFound)
    }

    pub async fn publish_epoch(
        &self,
        caller_raw: &str,
        net_id: &str,
        req: PublishEpochRequest,
        ip_cluster: Option<&str>,
    ) -> Result<EpochBundleDoc, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let (net, member) = self.load_active_membership(net_id, &me, now).await?;
        let expected_membership_rev = net.membership_rev;
        if net.privacy_mode != PrivacyMode::E2eeV1 {
            return Err(NetworkError::bad_request(
                "epoch key bundles are only valid on privacy_mode='e2ee_v1' networks",
            ));
        }
        if !member.role.can_admin() {
            return Err(NetworkError::ForbiddenRole(
                "only owner or admin may publish key epochs".into(),
            ));
        }
        if req.epoch == 0 || req.wrapped_keys.is_empty() {
            return Err(NetworkError::bad_request(
                "epoch must be >= 1 and wrapped_keys must not be empty",
            ));
        }
        if req.manifest_sig.trim().is_empty() || req.manifest_sig.len() > 256 {
            return Err(NetworkError::bad_request(
                "manifest_sig is required (<= 256 chars)",
            ));
        }

        // Validate canonical CAIP-10 keys, active membership, and strict WrappedEpochKey
        // encodings (PN-AUD-9) for every wrapped entry.
        let active_members = self
            .store
            .list_members(net_id, net.max_members.max(1))
            .await?;
        self.meter_doc_reads(
            &me,
            quotas,
            2u64.saturating_add(active_members.len() as u64),
            now,
        )
        .await?;
        let active_set: std::collections::HashSet<&str> = active_members
            .iter()
            .filter(|m| m.expires_at.as_ref().is_none_or(|e| e.0 > now))
            .map(|m| m.wallet.as_str())
            .collect();
        let mut normalized_wraps = std::collections::BTreeMap::new();
        for (raw_w, wk) in req.wrapped_keys {
            let w = canonical_verified_caller(&raw_w)?;
            if !active_set.contains(w.as_str()) {
                return Err(NetworkError::bad_request(format!(
                    "wrapped_keys contains non-member `{w}`"
                )));
            }
            let valid_wk = wk.validate_canonical()?;
            normalized_wraps.insert(w, valid_wk);
        }

        let manifest_msg =
            crypto::epoch_manifest_message(net_id, req.epoch, &me, &normalized_wraps);
        crypto::verify_caip10_signature(&me, &manifest_msg, &req.manifest_sig)?;

        let owner_quotas = limits::tier_quotas(net.owner_tier);
        self.consume_write_quota(
            &me,
            tier,
            quotas,
            Some(net_id),
            Some(owner_quotas.daily_writes_per_network),
            ip_cluster,
            now,
        )
        .await?;

        let bundle = EpochBundleDoc {
            net_id: net_id.to_string(),
            epoch: req.epoch,
            admin_wallet: me.clone(),
            wrapped_keys: normalized_wraps,
            manifest_sig: req.manifest_sig,
            created_at: now,
            expires_at: net.expires_at.clone(),
        };
        let _updated = self
            .store
            .publish_epoch_atomic(&bundle, expected_membership_rev, now)
            .await?;

        self.emit_network_ws_event_with_members(
            net_id,
            &active_members,
            None,
            NetworkEventFrame {
                net_id: net_id.to_string(),
                event_kind: "epoch_rotated".to_string(),
                channel: None,
                entry_id: None,
                key: None,
                version: None,
                key_epoch: Some(bundle.epoch),
                actor_wallet: Some(me),
                sent_at: now.to_rfc3339(),
                untrusted_data: false,
            },
        );

        Ok(bundle)
    }

    pub async fn get_epoch(
        &self,
        caller_raw: &str,
        net_id: &str,
        epoch: u32,
    ) -> Result<EpochBundleDoc, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        self.check_read_quota_preflight(&me, quotas, now).await?;
        let (_net, _member) = self.load_active_membership(net_id, &me, now).await?;
        let bundle = self
            .store
            .get_epoch(net_id, epoch)
            .await?
            .ok_or(NetworkError::NotFound)?;
        self.meter_doc_reads(&me, quotas, 3, now).await?;
        Ok(bundle)
    }
}
