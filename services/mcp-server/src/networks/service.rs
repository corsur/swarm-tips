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

struct ChannelHeadCacheEntry {
    latest_entry_id: Option<String>,
    cached_at: Instant,
}

pub struct PrivateNetworkService {
    store: NetworkStore,
    inbox: Arc<Inbox>,
    comms: Arc<CommsService>,
    hub: Arc<RealtimeHub>,
    read_meters: Mutex<HashMap<String, ReadMeterEntry>>,
    channel_heads: Mutex<HashMap<(String, String), ChannelHeadCacheEntry>>,
    ip_write_buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
    invite_redeem_wallet_buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
    invite_redeem_ip_buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
    webhook_debounce: Mutex<HashMap<(String, String), Instant>>,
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
            read_meters: Mutex::new(HashMap::new()),
            channel_heads: Mutex::new(HashMap::new()),
            ip_write_buckets: Mutex::new(HashMap::new()),
            invite_redeem_wallet_buckets: Mutex::new(HashMap::new()),
            invite_redeem_ip_buckets: Mutex::new(HashMap::new()),
            webhook_debounce: Mutex::new(HashMap::new()),
        }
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
            let ip_cap = match tier {
                SenderTier::Unproven => 0,
                SenderTier::SessionVerified => limits::IP_CLUSTER_WRITES_PER_HOUR_SESSION,
                SenderTier::WalletVerified => limits::IP_CLUSTER_WRITES_PER_HOUR_WALLET,
                SenderTier::Reputable => limits::IP_CLUSTER_WRITES_PER_HOUR_REPUTABLE,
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
        let global_key = format!("{GLOBAL_QUOTA_KEY_PREFIX}:{day}");
        if let Some(global) = self.store.get_quota(&global_key).await? {
            if global.writes >= limits::GLOBAL_DAILY_WRITES_CAP {
                tracing::warn!(
                    event = "pnet_global_breaker_tripped",
                    kind = "writes",
                    "private networks global daily write circuit breaker tripped"
                );
                return Err(NetworkError::QuotaExceeded {
                    code: "global_daily_breaker_open",
                    message:
                        "private networks global daily write limit reached; resets at 00:00 UTC"
                            .into(),
                    retry_after_secs: Some(300),
                });
            }
        }

        let wallet_key = format!("w:{caip10}:{day}");
        if let Some(wq) = self.store.get_quota(&wallet_key).await? {
            if wq.writes >= quotas.daily_writes_per_wallet {
                return Err(NetworkError::QuotaExceeded {
                    code: "daily_write_quota_exceeded",
                    message: format!(
                        "daily private-network write quota ({}) exceeded",
                        quotas.daily_writes_per_wallet
                    ),
                    retry_after_secs: Some(300),
                });
            }
        }

        if let (Some(nid), Some(ncap)) = (net_id, net_daily_cap) {
            let net_key = format!("n:{nid}:{day}");
            if let Some(nq) = self.store.get_quota(&net_key).await? {
                if nq.writes >= ncap {
                    return Err(NetworkError::QuotaExceeded {
                        code: "network_daily_write_quota_exceeded",
                        message: format!("network daily write cap ({ncap}) exceeded"),
                        retry_after_secs: Some(300),
                    });
                }
            }
            let _ = self.store.bump_quota(&net_key, 1, 0, 0, now).await?;
        }

        let _ = self.store.bump_quota(&wallet_key, 1, 0, 0, now).await?;
        let _ = self.store.bump_quota(&global_key, 1, 0, 0, now).await?;
        tracing::info!(
            event = "pnet_write",
            "private network logical write recorded"
        );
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
        let (flush_delta, exceeded) = {
            let mut guard = self.read_meters.lock().unwrap_or_else(|p| p.into_inner());
            if guard.len() >= limits::MAX_CACHE_ENTRIES && !guard.contains_key(caip10) {
                guard.retain(|_, v| v.day == day);
                if guard.len() >= limits::MAX_CACHE_ENTRIES {
                    if let Some(k) = guard.keys().next().cloned() {
                        guard.remove(&k);
                    }
                }
            }
            let entry = guard.entry(caip10.to_string()).or_default();
            if entry.day != day {
                entry.day = day.clone();
                entry.unflushed = 0;
                entry.total_today = 0;
            }
            if entry.total_today.saturating_add(doc_reads) > quotas.daily_doc_reads_per_wallet {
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
        if exceeded {
            return Err(NetworkError::QuotaExceeded {
                code: "daily_read_quota_exceeded",
                message: format!(
                    "daily private-network doc-read quota ({}) exceeded",
                    quotas.daily_doc_reads_per_wallet
                ),
                retry_after_secs: Some(300),
            });
        }
        if flush_delta > 0 {
            let wallet_key = format!("w:{caip10}:{day}");
            let global_key = format!("{GLOBAL_QUOTA_KEY_PREFIX}:{day}");
            let updated_wallet = self
                .store
                .bump_quota(&wallet_key, 0, flush_delta, 0, now)
                .await?;
            let updated_global = self
                .store
                .bump_quota(&global_key, 0, flush_delta, 0, now)
                .await?;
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

    async fn emit_network_ws_event(
        &self,
        net_id: &str,
        target_wallets: Option<&[String]>,
        frame: NetworkEventFrame,
    ) {
        let Ok(members) = self.store.list_members(net_id, 200).await else {
            return;
        };
        let active: Vec<String> = members.into_iter().map(|m| m.wallet).collect();
        let hub_key = format!("pnet:{net_id}");
        let _ = self.hub.send_to_active_members_and_prune(
            &hub_key,
            &active,
            target_wallets,
            HubFrame::NetworkEvent(Box::new(frame)),
        );
    }

    /// Trigger metadata-only verified webhooks for members explicitly opted into
    /// BOTH `inbox_webhooks.events` containing `"network.activity"` AND
    /// `pnet_members.notify_webhook == true`, bounded at `<= 16` fan-outs/write
    /// and debounced per `(net_id, recipient)`.
    #[allow(clippy::too_many_arguments)]
    async fn trigger_activity_webhooks(
        &self,
        net_id: &str,
        actor_caip10: &str,
        channel: Option<&str>,
        entry_id: Option<&str>,
        key: Option<&str>,
        epoch: u32,
        target_wallets: Option<&[String]>,
        now: DateTime<Utc>,
    ) {
        let Ok(members) = self.store.list_members(net_id, 200).await else {
            return;
        };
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
                let ip_day_key = starter_ip_quota_key(ip, &day_key(now));
                if let Some(q) = self.store.get_quota(&ip_day_key).await? {
                    if q.starter_nets_created >= u64::from(limits::IP_CLUSTER_STARTER_NETS_PER_DAY)
                    {
                        return Err(NetworkError::QuotaExceeded {
                            code: "starter_network_ip_limit",
                            message: format!(
                                "IP cluster reached daily SessionVerified starter network cap ({}); verify wallet on-chain for durable networks",
                                limits::IP_CLUSTER_STARTER_NETS_PER_DAY
                            ),
                            retry_after_secs: Some(3600),
                        });
                    }
                }
            }
        }

        // Enforce active owned & joined caps.
        let links = self.store.list_wallet_links(&me, 100).await?;
        let mut active_owned = 0usize;
        let mut active_joined = 0usize;
        for link in &links {
            if let Some(net) = self.store.get_network(&link.net_id).await? {
                if !net.closed && net.expires_at.as_ref().is_none_or(|e| e.0 > now) {
                    active_joined = active_joined.saturating_add(1);
                    if net.owner_wallet == me {
                        active_owned = active_owned.saturating_add(1);
                    }
                }
            }
        }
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

        self.consume_write_quota(&me, tier, quotas, None, None, ip_cluster, now)
            .await?;
        if tier == SenderTier::SessionVerified {
            if let Some(ip) = ip_cluster {
                let ip_day_key = starter_ip_quota_key(ip, &day_key(now));
                let _ = self.store.bump_quota(&ip_day_key, 0, 0, 1, now).await?;
            }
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
                entry_count: 0,
                created_at: FirestoreTimestamp(now),
                updated_at: FirestoreTimestamp(now),
                expires_at: Some(expires_at.clone()),
            })
            .collect();

        // Optional inline invite + bounded targeted pending invites (two-phase consent!).
        let mut all_invite_docs = Vec::new();
        let mut inline_receipt = None;
        if let Some(spec) = req.create_invite {
            let (doc, receipt) = self.build_invite_doc(&network, &me, spec, now).await?;
            all_invite_docs.push(doc);
            inline_receipt = Some(receipt);
        }

        let mut pending_receipts = Vec::new();
        if req.initial_invites.len() > quotas.max_active_invites_per_network {
            return Err(NetworkError::bad_request(format!(
                "initial_invites exceeds max active invites ({})",
                quotas.max_active_invites_per_network
            )));
        }
        for raw_target in &req.initial_invites {
            let target = canonical_verified_caller(raw_target)?;
            if target == me {
                continue;
            }
            let (doc, receipt) = self
                .build_invite_doc(
                    &network,
                    &me,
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

        self.store
            .create_network_bundle(
                &network,
                &owner_member,
                &owner_link,
                &channels,
                &all_invite_docs,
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

        let links = self.store.list_wallet_links(&me, 50).await?;
        let mut summaries = Vec::with_capacity(links.len());
        let mut doc_reads = 1u64.saturating_add(links.len() as u64);

        for link in links {
            if link.expires_at.as_ref().is_some_and(|e| e.0 <= now) {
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
                    let _ = self.store.delete_wallet_link(&me, &link.net_id).await;
                }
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
        let (mut net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_admin() {
            return Err(NetworkError::ForbiddenRole(
                "only network owner or admin may update settings".into(),
            ));
        }

        if let Some(ref name) = req.name {
            net.name = validate_network_name(name)?;
        }
        if let Some(ref desc) = req.description {
            net.description = validate_description(Some(desc))?;
        }
        if let Some(mt) = req.min_tier {
            net.min_tier = mt;
        }
        if let Some(me_score) = req.min_eigentrust {
            net.min_eigentrust = validate_min_eigentrust(me_score)?;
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
        net.updated_at = FirestoreTimestamp(now);
        self.store.save_network(&net).await?;
        Ok(net.to_view(member.role))
    }

    pub async fn close_network(
        &self,
        caller_raw: &str,
        net_id: &str,
    ) -> Result<PrivateNetworkView, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, _quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let (mut net, member) = self.load_active_membership(net_id, &me, now).await?;
        if member.role != NetworkRole::Owner {
            return Err(NetworkError::ForbiddenRole(
                "only the network owner may close the network".into(),
            ));
        }
        net.closed = true;
        net.updated_at = FirestoreTimestamp(now);
        net.expires_at = Some(FirestoreTimestamp(
            now.checked_add_signed(Duration::days(CLOSED_TOMBSTONE_TTL_DAYS))
                .unwrap_or(now),
        ));
        self.store.save_network(&net).await?;
        let _ = self.store.delete_wallet_link(&me, net_id).await;
        self.hub.send_to_active_members_and_prune(
            &format!("pnet:{net_id}"),
            &[],
            None,
            HubFrame::Pong,
        );
        Ok(net.to_view(member.role))
    }

    // -----------------------------------------------------------------------
    // Invites & Two-Phase Membership Governance
    // -----------------------------------------------------------------------

    async fn build_invite_doc(
        &self,
        net: &PrivateNetworkDoc,
        creator_caip10: &str,
        spec: CreateInviteSpec,
        now: DateTime<Utc>,
    ) -> Result<(InviteDoc, CreatedInviteReceipt), NetworkError> {
        let role = spec.role.unwrap_or(NetworkRole::Member);
        if role == NetworkRole::Owner {
            return Err(NetworkError::bad_request(
                "invites cannot grant the owner role",
            ));
        }
        let target_wallet = match spec.target_wallet.as_deref() {
            Some(tw) if !tw.trim().is_empty() => {
                let target = canonical_verified_caller(tw)?;
                // Bound inbound targeted pending invites (anti-spam HIGH-22).
                let existing = self
                    .store
                    .list_invites_for_target_wallet(&target, 25)
                    .await?;
                let active_pending = existing
                    .iter()
                    .filter(|i| !i.revoked && i.expires_at.0 > now && i.uses < i.max_uses)
                    .count();
                if active_pending >= limits::MAX_PENDING_INBOUND_INVITES_PER_WALLET {
                    return Err(NetworkError::QuotaExceeded {
                        code: "target_pending_invites_full",
                        message: "target wallet has reached its maximum pending inbound invites"
                            .into(),
                        retry_after_secs: None,
                    });
                }
                if existing.iter().any(|i| {
                    i.net_id == net.net_id
                        && !i.revoked
                        && i.expires_at.0 > now
                        && i.uses < i.max_uses
                }) {
                    return Err(NetworkError::Conflict {
                        code: "invite_already_pending",
                        message:
                            "target wallet already has an active pending invite to this network"
                                .into(),
                        details: None,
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
        let existing = self.store.list_invites_for_network(net_id, 60).await?;
        let active_count = existing
            .iter()
            .filter(|i| !i.revoked && i.expires_at.0 > now && i.uses < i.max_uses)
            .count();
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

        let (doc, receipt) = self.build_invite_doc(&net, &me, spec, now).await?;
        self.store.insert_invite(&doc).await?;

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
        let (_net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_admin() {
            return Err(NetworkError::ForbiddenRole(
                "only owner or admin may list network invites".into(),
            ));
        }
        let invs = self.store.list_invites_for_network(net_id, 50).await?;
        self.meter_doc_reads(&me, quotas, 2u64.saturating_add(invs.len() as u64), now)
            .await?;
        Ok(invs
            .iter()
            .filter(|i| !i.revoked && i.expires_at.0 > now)
            .map(InviteMetaView::from)
            .collect())
    }

    pub async fn revoke_invite(
        &self,
        caller_raw: &str,
        net_id: &str,
        token_hash: &str,
    ) -> Result<InviteMetaView, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, _quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let (_net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_admin() {
            return Err(NetworkError::ForbiddenRole(
                "only owner or admin may revoke invites".into(),
            ));
        }
        let Some(mut inv) = self.store.get_invite(token_hash.trim()).await? else {
            return Err(NetworkError::NotFound);
        };
        if inv.net_id != net_id {
            return Err(NetworkError::NotFound);
        }
        inv.revoked = true;
        self.store.save_invite(&inv).await?;
        Ok(InviteMetaView::from(&inv))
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
            if let Err(retry_after) = check_sliding_bucket(
                &self.invite_redeem_ip_buckets,
                ip,
                limits::INVITE_REDEEM_PER_IP_PER_MIN,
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
        if let Some(min_score) = req_score {
            let actual_score = self.inbox.lookup_eigentrust_score(&me).await;
            if actual_score < min_score {
                return Err(NetworkError::ForbiddenRole(format!(
                    "network admission requires EigenTrust score >= {min_score:.6}"
                )));
            }
        }

        let links = self.store.list_wallet_links(&me, 60).await?;
        let active_joined = links
            .iter()
            .filter(|l| l.expires_at.as_ref().is_none_or(|e| e.0 > now))
            .count();

        let (net, member) = self
            .store
            .redeem_invite_atomic(
                &token_hash,
                &me,
                alias,
                capabilities,
                quotas.max_joined_networks,
                active_joined,
                now,
            )
            .await?;

        let channels = self
            .store
            .list_channels(&net.net_id, net.max_channels.max(1))
            .await?;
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
    ) -> Result<NetworkMemberView, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let target_caip10 = canonical_verified_caller(target_raw)?;
        let now = Utc::now();
        let (net, actor) = self.load_active_membership(net_id, &me, now).await?;
        let Some(mut target) = self.store.get_member(net_id, &target_caip10).await? else {
            return Err(NetworkError::NotFound);
        };

        let is_self = me == target_caip10;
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
            target.role = new_role;
            let _ = self
                .store
                .save_wallet_link(
                    &target_caip10,
                    &WalletNetworkLinkDoc {
                        net_id: net.net_id.clone(),
                        name: net.name.clone(),
                        role: new_role,
                        privacy_mode: net.privacy_mode,
                        joined_at: target.joined_at.clone(),
                        expires_at: net.expires_at.clone(),
                    },
                )
                .await;
        }
        if let Some(alias_opt) = req.alias {
            if !is_self && !actor.role.can_manage_target(target.role) {
                return Err(NetworkError::ForbiddenRole(
                    "cannot update another member's alias".into(),
                ));
            }
            target.alias = validate_alias(alias_opt.as_deref())?;
        }
        if let Some(caps) = req.capabilities {
            if !is_self {
                return Err(NetworkError::ForbiddenRole(
                    "only the member may update their own capabilities".into(),
                ));
            }
            target.capabilities = validate_string_tags(
                &caps,
                "capabilities",
                limits::MAX_CAPABILITIES,
                limits::MAX_CAPABILITY_LEN,
            )?;
        }
        if let Some(notify) = req.notify_webhook {
            if !is_self {
                return Err(NetworkError::ForbiddenRole(
                    "only the member may change their own notify_webhook setting".into(),
                ));
            }
            target.notify_webhook = notify;
        }
        target.last_active_at = FirestoreTimestamp(now);
        self.store.save_member(net_id, &target).await?;
        Ok(NetworkMemberView::from(&target))
    }

    pub async fn remove_member(
        &self,
        caller_raw: &str,
        net_id: &str,
        target_raw: &str,
    ) -> Result<PrivateNetworkView, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let target_caip10 = canonical_verified_caller(target_raw)?;
        let now = Utc::now();
        validate_net_id(net_id)?;

        // Capture actor role before self-leave deletes the actor's member doc.
        let (_, actor_before) = self.load_active_membership(net_id, &me, now).await?;
        let net = self
            .store
            .remove_member_atomic(net_id, &me, &target_caip10, now)
            .await?;

        // Immediate local eviction + cross-pod prune on next event.
        let hub_key = format!("pnet:{net_id}");
        self.hub.unsubscribe(&target_caip10, &hub_key);
        if let Some(ref linked_room) = net.linked_live_room_id {
            self.hub.unsubscribe(&target_caip10, linked_room);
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
            entry_count: 0,
            created_at: FirestoreTimestamp(now),
            updated_at: FirestoreTimestamp(now),
            expires_at: net.expires_at.clone(),
        };
        let created = self.store.create_channel_atomic(net_id, &doc, now).await?;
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
        let Some(mut channel) = self.store.get_channel(net_id, &channel_slug).await? else {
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
                    return Ok(NetworkEntryView::from(&existing));
                }
                Some(h)
            }
            None => None,
        };

        let tags = validate_string_tags(&req.tags, "tags", limits::MAX_TAGS, limits::MAX_TAG_LEN)?;
        let reply_to = req
            .reply_to
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.len() > 64 {
                    Err(NetworkError::bad_request("reply_to exceeds 64 chars"))
                } else {
                    Ok(s.to_string())
                }
            })
            .transpose()?;

        let target_wallets = match req.target_wallets {
            Some(ref list) if !list.is_empty() => {
                let mut resolved = Vec::with_capacity(list.len());
                for w in list {
                    let c = canonical_verified_caller(w)?;
                    if self.store.get_member(net_id, &c).await?.is_none() {
                        return Err(NetworkError::bad_request(
                            "all target_wallets must be active members of the network",
                        ));
                    }
                    if !resolved.contains(&c) {
                        resolved.push(c);
                    }
                }
                if !resolved.contains(&me) {
                    resolved.push(me.clone());
                }
                Some(resolved)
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
                // Clients sign with `item_id = ""` for server-minted entry_id (or delivery_key if provided).
                let aad_item_id = req.delivery_key.as_deref().unwrap_or("");
                let aad = crypto::canonical_ciphertext_aad(
                    net_id,
                    &format!("channel:{channel_slug}"),
                    env.epoch,
                    &me,
                    "entry",
                    aad_item_id,
                );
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
        let entry_expires = FirestoreTimestamp(
            now.checked_add_signed(Duration::seconds(ttl_secs as i64))
                .unwrap_or(now),
        );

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

        channel.latest_entry_id = Some(entry_id.clone());
        channel.entry_count = channel.entry_count.saturating_add(1);
        channel.updated_at = FirestoreTimestamp(now);
        self.store
            .insert_entry_and_bump_channel(&doc, &channel)
            .await?;

        // Refresh channel head cache immediately.
        {
            let mut heads = self.channel_heads.lock().unwrap_or_else(|p| p.into_inner());
            if heads.len() >= limits::MAX_CACHE_ENTRIES {
                heads.clear();
            }
            heads.insert(
                (net_id.to_string(), channel_slug.clone()),
                ChannelHeadCacheEntry {
                    latest_entry_id: Some(entry_id.clone()),
                    cached_at: Instant::now(),
                },
            );
        }

        self.emit_network_ws_event(
            net_id,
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
        )
        .await;

        self.trigger_activity_webhooks(
            net_id,
            &me,
            Some(&channel_slug),
            Some(&entry_id),
            None,
            net.key_epoch,
            target_wallets.as_deref(),
            now,
        )
        .await;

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
        let (_net, _member) = self.load_active_membership(net_id, &me, now).await?;

        let page_limit = limit
            .unwrap_or(limits::PAGE_DEFAULT)
            .clamp(1, limits::PAGE_MAX);

        // O(1) empty-poll fast path using 5s bounded RAM channel head cache + channel meta doc.
        let cached_head = {
            let heads = self.channel_heads.lock().unwrap_or_else(|p| p.into_inner());
            heads
                .get(&(net_id.to_string(), channel_slug.clone()))
                .filter(|c| c.cached_at.elapsed().as_secs() < limits::CHANNEL_HEAD_CACHE_TTL_SECS)
                .map(|c| c.latest_entry_id.clone())
        };
        let (latest_entry_id, mut doc_reads) = match cached_head {
            Some(head) => (head, 2u64),
            None => {
                let Some(ch) = self.store.get_channel(net_id, &channel_slug).await? else {
                    return Err(NetworkError::NotFound);
                };
                let mut heads = self.channel_heads.lock().unwrap_or_else(|p| p.into_inner());
                if heads.len() >= limits::MAX_CACHE_ENTRIES {
                    heads.clear();
                }
                heads.insert(
                    (net_id.to_string(), channel_slug.clone()),
                    ChannelHeadCacheEntry {
                        latest_entry_id: ch.latest_entry_id.clone(),
                        cached_at: Instant::now(),
                    },
                );
                (ch.latest_entry_id, 3u64)
            }
        };

        if let Some(after_cursor) = after.filter(|s| !s.is_empty()) {
            let empty = latest_entry_id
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
                    latest_entry_id,
                    fast_path: true,
                    untrusted_data: true,
                });
            }
        }

        let raw = self
            .store
            .list_entries(
                net_id,
                &channel_slug,
                after.filter(|s| !s.is_empty()),
                page_limit,
            )
            .await?;
        doc_reads = doc_reads.saturating_add(raw.len() as u64);
        self.meter_doc_reads(&me, quotas, doc_reads, now).await?;

        let tag_filter = tag.map(|t| t.trim().to_ascii_lowercase());
        let reply_filter = reply_to.map(str::trim);

        let mut entries = Vec::with_capacity(raw.len());
        let mut next_cursor = None;
        for doc in raw {
            next_cursor = Some(doc.entry_id.clone());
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
            if let Some(rf) = reply_filter {
                if doc.reply_to.as_deref() != Some(rf) {
                    continue;
                }
            }
            entries.push(NetworkEntryView::from(&doc));
        }

        Ok(ReadEntriesResponse {
            net_id: net_id.to_string(),
            channel: channel_slug,
            count: entries.len(),
            entries,
            next_cursor,
            latest_entry_id,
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
                let serialized = serde_json::to_string(&val)
                    .map_err(|e| NetworkError::bad_request(format!("invalid JSON value: {e}")))?;
                if serialized.len() > limits::MAX_KV_VALUE_BYTES {
                    return Err(NetworkError::PayloadTooLarge(format!(
                        "KV value exceeds {} bytes",
                        limits::MAX_KV_VALUE_BYTES
                    )));
                }
                let sanitized: serde_json::Value = match val {
                    serde_json::Value::String(s) => {
                        serde_json::Value::String(sanitize_untrusted_text(&s, true))
                    }
                    other => other,
                };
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
                let aad = crypto::canonical_ciphertext_aad(
                    net_id,
                    &format!("kv:{key}"),
                    env.epoch,
                    &me,
                    "kv",
                    &key,
                );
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

        // Reconcile kv_count via 1-read Firestore COUNT() if near/at ceiling (Cost Bomb #3 fix).
        let reconciled = if net.kv_count >= u64::from(net.max_kv_entries) {
            Some(self.store.count_live_kv(net_id, now).await?)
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
        let expires_at = now
            .checked_add_signed(Duration::seconds(ttl_secs as i64))
            .unwrap_or(now);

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
                reconciled,
                now,
            )
            .await?;

        self.emit_network_ws_event(
            net_id,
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
        )
        .await;

        self.trigger_activity_webhooks(
            net_id,
            &me,
            None,
            None,
            Some(&key),
            net.key_epoch,
            None,
            now,
        )
        .await;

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
        self.store
            .delete_kv_atomic(net_id, &key, expected_version, now)
            .await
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
    ) -> Result<crate::comms::CommsRoomDoc, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let now = Utc::now();
        let (mut net, member) = self.load_active_membership(net_id, &me, now).await?;
        if !member.role.can_admin() {
            return Err(NetworkError::ForbiddenRole(
                "only owner or admin may open a linked live room".into(),
            ));
        }
        let members = self
            .store
            .list_members(net_id, swarm_comms::MAX_ROOM_MEMBERS as u32)
            .await?;
        if members.len() < 2 {
            return Err(NetworkError::bad_request(
                "at least 2 active network members are required to open a linked live room",
            ));
        }
        let room_members: Vec<RoomMember> = members
            .into_iter()
            .take(swarm_comms::MAX_ROOM_MEMBERS)
            .map(|m| RoomMember {
                wallet: m.wallet,
                seat_alias: m.alias,
                role: if m.role.can_admin() {
                    MemberRole::Coordinator
                } else if m.role == NetworkRole::ReadOnly {
                    MemberRole::Observer
                } else {
                    MemberRole::Worker
                },
                team_id: None,
                muted: m.role == NetworkRole::ReadOnly,
            })
            .collect();

        let room = self
            .comms
            .create_linked_network_room(
                &me,
                net_id,
                room_members,
                req.allowed_modalities,
                req.ttl_hours,
            )
            .await
            .map_err(|e| NetworkError::bad_request(e.to_string()))?;

        net.linked_live_room_id = Some(room.room_id.clone());
        net.updated_at = FirestoreTimestamp(now);
        self.store.save_network(&net).await?;
        Ok(room)
    }

    // -----------------------------------------------------------------------
    // E2EE Key Bindings & Admin-Signed Epoch Key Bundles
    // -----------------------------------------------------------------------

    pub async fn put_key_binding(
        &self,
        caller_raw: &str,
        req: PutKeyBindingRequest,
    ) -> Result<KeyBindingDoc, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let (_tier, _quotas) = self.resolve_tier(&me).await?;
        let now = Utc::now();
        let enc_pk_hex = validate_hex_32(&req.enc_pk_hex, "enc_pk_hex")?;
        if req.key_version == 0 {
            return Err(NetworkError::bad_request("key_version must be >= 1"));
        }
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
        }
        let msg = crypto::key_binding_message(
            &me,
            &enc_pk_hex,
            req.key_version,
            &req.issued_at,
            &req.expires_at_iso,
        );
        crypto::verify_caip10_signature(&me, &msg, &req.wallet_sig)?;

        let doc = KeyBindingDoc {
            wallet: me,
            enc_pk_hex,
            key_version: req.key_version,
            issued_at: req.issued_at,
            expires_at_iso: req.expires_at_iso,
            wallet_sig: req.wallet_sig,
            expires_at: Some(FirestoreTimestamp(
                now.checked_add_signed(Duration::days(limits::KEY_BINDING_TTL_DAYS))
                    .unwrap_or(now),
            )),
        };
        self.store.save_key_binding(&doc).await?;
        Ok(doc)
    }

    pub async fn get_key_binding(
        &self,
        caller_raw: &str,
        target_raw: &str,
    ) -> Result<KeyBindingDoc, NetworkError> {
        let _me = canonical_verified_caller(caller_raw)?;
        let target = canonical_verified_caller(target_raw)?;
        self.store
            .get_key_binding(&target)
            .await?
            .ok_or(NetworkError::NotFound)
    }

    pub async fn publish_epoch(
        &self,
        caller_raw: &str,
        net_id: &str,
        req: PublishEpochRequest,
    ) -> Result<EpochBundleDoc, NetworkError> {
        let me = canonical_verified_caller(caller_raw)?;
        let now = Utc::now();
        let (net, member) = self.load_active_membership(net_id, &me, now).await?;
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

        // Validate canonical CAIP-10 keys and active membership for every wrapped entry.
        let active_members = self
            .store
            .list_members(net_id, net.max_members.max(1))
            .await?;
        let active_set: std::collections::HashSet<&str> =
            active_members.iter().map(|m| m.wallet.as_str()).collect();
        let mut normalized_wraps = std::collections::BTreeMap::new();
        for (raw_w, wk) in req.wrapped_keys {
            let w = canonical_verified_caller(&raw_w)?;
            if !active_set.contains(w.as_str()) {
                return Err(NetworkError::bad_request(format!(
                    "wrapped_keys contains non-member `{w}`"
                )));
            }
            let eph = validate_hex_32(&wk.ephemeral_pk_hex, "ephemeral_pk_hex")?;
            normalized_wraps.insert(
                w,
                WrappedEpochKey {
                    ephemeral_pk_hex: eph,
                    iv_b64: wk.iv_b64.trim().to_string(),
                    ct_b64: wk.ct_b64.trim().to_string(),
                },
            );
        }

        let manifest_msg =
            crypto::epoch_manifest_message(net_id, req.epoch, &me, &normalized_wraps);
        crypto::verify_caip10_signature(&me, &manifest_msg, &req.manifest_sig)?;

        let bundle = EpochBundleDoc {
            net_id: net_id.to_string(),
            epoch: req.epoch,
            admin_wallet: me.clone(),
            wrapped_keys: normalized_wraps,
            manifest_sig: req.manifest_sig,
            created_at: now,
            expires_at: net.expires_at.clone(),
        };
        let _updated = self.store.publish_epoch_atomic(&bundle, now).await?;

        self.emit_network_ws_event(
            net_id,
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
        )
        .await;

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
