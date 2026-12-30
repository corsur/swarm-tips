//! Unified N-party room & Universal Neuralese (KV-cache / `safetensors`)
//! storage-layer chokepoint for `mcp-server`.
//!
//! All consent, codec-matching, quota, `safetensors` header verification, and
//! blob access-control checks live HERE so both MCP tools and `/v1/comms/*`
//! HTTP/WebSocket routes enforce the exact same security boundaries.
//!
//! Binding invariants preserved:
//! - Messages mint ZERO EigenTrust edges (`agent-comms/decision.md` §3.2.2).
//! - Cold or public-board `LatentPacket` sends are structurally forbidden.
//! - Raw `<= 4 MiB` tensors never enter Firestore or WebSocket frames.

use crate::inbox::{self, Inbox, InboxError, SenderTier};
use anyhow::Context;
use chrono::{DateTime, Duration, Utc};
use firestore::{FirestoreDb, FirestoreQueryDirection, FirestoreTimestamp};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};
use swarm_comms::{
    canonical_dm_room_id, intersect_shared_codecs, is_valid_guest_principal,
    validate_client_msg_id, validate_codec_id, validate_exact_refs,
    validate_peer_direct_uri_with_options, validate_room_id,
    validate_safetensors_prefix_with_options, validate_seat_alias, validate_sha256_hex,
    validate_shape_for_dtype, validate_source_family, BlobError, BlobStream, CommsModality,
    CommsPayload, HubDeliveryStats, HubFrame, LatentAcceptPolicy, LatentBlobStorage,
    LatentCapabilitiesDoc, LatentCodecSpec, LatentPacketEnvelope, LatentProvenance,
    LatentTransport, MemberRole, PublicLatentPeerView, RealtimeHub, RoomAccessGate, RoomKind,
    RoomMember, RoomMessage, RoomPolicy, MAX_LATENT_PACKET_BYTES, MAX_ROOM_MEMBERS,
    MIN_LATENT_PACKET_BYTES, SAFETENSORS_HEADER_MAX_BYTES,
};
use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const LATENT_CAPABILITIES_COLLECTION: &str = "latent_capabilities";
pub const COMMS_ROOMS_COLLECTION: &str = "comms_rooms";
pub const COMMS_MESSAGES_SUBCOLLECTION: &str = "messages";
pub const LATENT_PACKETS_COLLECTION: &str = "latent_packets";
pub const LATENT_QUOTAS_COLLECTION: &str = "latent_quotas";

pub const LATENT_CAPABILITIES_TTL_DAYS: i64 = 7;
pub const LATENT_PACKET_TTL_HOURS: i64 = 24;
pub const LATENT_QUOTA_TTL_DAYS: i64 = 3;
pub const DM_MESSAGE_TTL_DAYS: i64 = 30;
pub const MAX_CONCURRENT_BLOB_DOWNLOADS: usize = 8;
pub const DEFAULT_ROOM_TTL_HOURS: u64 = 24;
pub const MAX_ROOM_TTL_HOURS: u64 = 168;
pub const MAX_DISCOVER_PEERS: usize = 20;
pub const MAX_HISTORY_PAGE: u32 = 100;
pub const MAX_ACTIVE_ROOMS_PER_WALLET: usize = 3;
pub const ACTIVE_COOP_ROOM_DAILY_PACKETS: u32 = 50;
pub const ACTIVE_COOP_ROOM_DAILY_BYTES: u64 = 128 * 1024 * 1024; // 128 MiB/day
pub const MAX_WALLET_DAILY_EGRESS_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB/wallet/day
pub const MAX_GLOBAL_DAILY_EGRESS_BYTES: u64 = 25 * 1024 * 1024 * 1024; // 25 GiB/day global breaker
pub const LATENT_IP_CLUSTER_WINDOW_SECS: u64 = 600;
/// Non-bypassable IP-cluster (/24 IPv4, /48 IPv6) upload cap for non-Reputable callers (`HIGH-23`).
pub const MAX_LATENT_UPLOADS_PER_IP_CLUSTER: usize = 20;
/// Non-bypassable IP-cluster upload ceiling even for `Reputable` callers (`HIGH-10`).
pub const MAX_LATENT_UPLOADS_PER_IP_CLUSTER_REPUTABLE: usize = 200;
const GLOBAL_EGRESS_WALLET_KEY: &str = "__global__";
const MAX_WHISPER_SCAN_PAGES: usize = 5;
const MAX_ROOM_RATE_BUCKETS: usize = 4_096;
/// Default per-member rate limit on `dm:` text sends (`S09b-P1-01`).
pub const DEFAULT_DM_ROOM_RPM: u32 = 30;
/// Default per-member rate limit on user-created `swarm:` rooms (`S09b-P1-01`).
pub const DEFAULT_SWARM_ROOM_RPM: u32 = 30;
/// Default total message cap on user-created `swarm:` rooms (`S09b-P1-01`).
pub const DEFAULT_SWARM_MAX_TOTAL_MESSAGES: u64 = 2_000;
/// In-memory TTL for unauthenticated `GET /v1/comms/latent/peers` discovery snapshots (`S09b-P1-08`).
pub const LATENT_PEERS_CACHE_TTL_SECS: u64 = 15;
/// Maximum `latent_capabilities` docs scanned per cache fill (5x `MAX_DISCOVER_PEERS` headroom).
pub const LATENT_PEERS_DISCOVERY_SCAN_LIMIT: u32 = 100;

/// Canonical `/24` IPv4 or `/48` IPv6 cluster key (normalizing IPv4-mapped IPv6
/// addresses into their IPv4 `/24` bucket so dual-stack spoofing cannot double limits).
pub fn ip_cluster_key(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            format!("{}.{}.{}.0/24", o[0], o[1], o[2])
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                let o = v4.octets();
                format!("{}.{}.{}.0/24", o[0], o[1], o[2])
            } else {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}::/48", s[0], s[1], s[2])
            }
        }
    }
}

/// Returns `true` when `room_id` targets an active cooperative latent swarm room
/// (`swarm:coop-*` or `swarm:exp-*`) eligible for elevated multi-round `WalletVerified`
/// throughput once room membership is authorized.
pub fn is_active_coop_room_id(room_id: &str) -> bool {
    room_id.starts_with("swarm:coop-") || room_id.starts_with("swarm:exp-")
}

/// Daily per-tier latent packet & upload byte limits (`0` for Unproven).
///
/// Tightened for `WalletVerified` (`5 pkts / 16 MiB/day`) to neutralize
/// automated fresh-wallet verification churn while keeping `Reputable`
/// wallets at full `500 pkts / 1 GiB/day` swarm throughput.
pub fn latent_tier_limits(tier: SenderTier) -> (u32, u64) {
    match tier {
        SenderTier::Unproven => (0, 0),
        SenderTier::SessionVerified => (5, 16 * 1024 * 1024),
        SenderTier::WalletVerified => (5, 16 * 1024 * 1024),
        SenderTier::Reputable => (500, 1024 * 1024 * 1024),
    }
}

/// Reserved internal cohort prefixes restricted to allowlisted operator /
/// Live GPU Peer wallets on room creation.
pub const RESERVED_COHORT_PREFIXES: [&str; 10] = [
    "internal_",
    "internal-",
    "verified_",
    "verified-",
    "verifier_",
    "verifier-",
    "benchmark_",
    "benchmark-",
    "official_",
    "official-",
];

/// Returns `true` when `cohort_id` starts with a reserved internal prefix
/// (case-insensitive).
pub fn is_reserved_cohort_id(cohort_id: &str) -> bool {
    let lower = cohort_id.trim().to_ascii_lowercase();
    RESERVED_COHORT_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

/// Room-aware daily latent packet & upload byte limits.
///
/// Authorized members of an active cooperative latent swarm room (`swarm:coop-*`
/// or `swarm:exp-*`) with at least 2 distinct member wallets at `WalletVerified`
/// tier receive `50 pkts / 128 MiB/day` in a dedicated room-scoped bucket while
/// single-member self-named rooms, cold/DM, and arbitrary `swarm:` rooms stay
/// strictly capped at `5 pkts / 16 MiB/day`.
pub fn latent_tier_limits_for_room(
    tier: SenderTier,
    room_id: Option<&str>,
    distinct_member_count: usize,
) -> (u32, u64) {
    if tier == SenderTier::WalletVerified
        && distinct_member_count >= 2
        && room_id.is_some_and(is_active_coop_room_id)
    {
        (ACTIVE_COOP_ROOM_DAILY_PACKETS, ACTIVE_COOP_ROOM_DAILY_BYTES)
    } else {
        latent_tier_limits(tier)
    }
}

#[derive(Debug, Error)]
pub enum CommsError {
    #[error("bad request: {0}")]
    BadRequest(String),
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("gone: {0}")]
    Gone(String),
    #[error("quota exceeded: {0}")]
    QuotaExceeded(String),
    #[error("service unavailable: {0}")]
    Unavailable(String),
    #[error("internal error: {0}")]
    Internal(#[from] anyhow::Error),
}

impl CommsError {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::BadRequest(msg) if msg.starts_with("conflicting_auth_headers:") => {
                "conflicting_auth_headers"
            }
            Self::BadRequest(_) => "bad_request",
            Self::Unauthorized(_) => "unauthorized",
            Self::Forbidden(msg) if msg.starts_with("reserved_cohort_prefix:") => {
                "reserved_cohort_prefix"
            }
            Self::Forbidden(_) => "forbidden",
            Self::NotFound(_) => "not_found",
            Self::Gone(_) => "gone",
            Self::QuotaExceeded(_) => "quota_exceeded",
            Self::Unavailable(_) => "service_unavailable",
            Self::Internal(_) => "internal_error",
        }
    }
}

impl From<swarm_comms::CommsValidationError> for CommsError {
    fn from(e: swarm_comms::CommsValidationError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<swarm_comms::SafetensorsError> for CommsError {
    fn from(e: swarm_comms::SafetensorsError) -> Self {
        Self::BadRequest(e.to_string())
    }
}

impl From<BlobError> for CommsError {
    fn from(e: BlobError) -> Self {
        match e {
            BlobError::Unavailable(m) => Self::Unavailable(m),
            BlobError::NotFound(m) => Self::NotFound(m),
            BlobError::Internal(m) => Self::Internal(anyhow::anyhow!(m)),
        }
    }
}

impl From<InboxError> for CommsError {
    fn from(e: InboxError) -> Self {
        match e {
            InboxError::Rejected(
                r @ (inbox::InboxRejection::SendQuotaExceeded { .. }
                | inbox::InboxRejection::ReadQuotaExceeded { .. }
                | inbox::InboxRejection::PostQuotaExceeded { .. }
                | inbox::InboxRejection::BugReportQuotaExceeded { .. }),
            ) => Self::QuotaExceeded(format!("{}: {r:?}", r.reason())),
            InboxError::Rejected(r) => Self::Forbidden(format!("{}: {r:?}", r.reason())),
            InboxError::Internal(err) => Self::Internal(err),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommsRoomDoc {
    pub room_id: String,
    pub kind: RoomKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner_wallet: String,
    pub members: Vec<RoomMember>,
    /// Denormalized array of member principals indexed by Firestore
    /// `(member_wallets CONTAINS, closed ASC, updated_at DESC)` so WS connect
    /// scales past 200 rooms with zero full-collection scans.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_wallets: Vec<String>,
    /// Wallets that explicitly accepted a room invitation via `POST /v1/comms/rooms/{id}/join`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joined_wallets: Vec<String>,
    pub policy: RoomPolicy,
    #[serde(default)]
    pub shared_codecs: Vec<String>,
    #[serde(default)]
    pub closed: bool,
    /// Strictly monotonic broadcast sequence counter for lossless WS reconnect.
    #[serde(default)]
    pub next_seq: u64,
    /// Total messages persisted in this room (used to enforce `max_total_messages`).
    #[serde(default)]
    pub message_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub experiment_id: Option<String>,
    pub created_at: FirestoreTimestamp,
    pub updated_at: FirestoreTimestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<FirestoreTimestamp>,
}

fn default_downloads_remaining() -> u32 {
    8
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatentPacketRecord {
    pub packet_id: String,
    pub object_name: String,
    pub from_wallet: String,
    pub room_id: String,
    pub authorized_recipients: Vec<String>,
    pub codec_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translator_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub procrustes_basis_sha256: Option<String>,
    pub tensor_sha256: String,
    pub shape: Vec<u32>,
    pub dtype: String,
    pub byte_len: u64,
    pub committed: bool,
    /// Bounded remaining download count across authorized recipients so a
    /// compromised recipient cannot amplify GCS egress in a tight loop.
    #[serde(default = "default_downloads_remaining")]
    pub downloads_remaining: u32,
    pub created_at: FirestoreTimestamp,
    pub expires_at: FirestoreTimestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LatentQuotaDoc {
    wallet: String,
    date: String,
    #[serde(default)]
    packets_today: u32,
    #[serde(default)]
    bytes_today: u64,
    #[serde(default)]
    coop_packets_today: u32,
    #[serde(default)]
    coop_bytes_today: u64,
    #[serde(default)]
    egress_bytes_today: u64,
    expires_at: FirestoreTimestamp,
}

impl LatentQuotaDoc {
    fn new(wallet: String, date: String, expires_at: FirestoreTimestamp) -> Self {
        Self {
            wallet,
            date,
            packets_today: 0,
            bytes_today: 0,
            coop_packets_today: 0,
            coop_bytes_today: 0,
            egress_bytes_today: 0,
            expires_at,
        }
    }
}

fn default_stored_max_packet_bytes() -> u64 {
    MAX_LATENT_PACKET_BYTES
}

/// Firestore persistence wrapper for [`LatentCapabilitiesDoc`] that encodes
/// `expires_at` as a native Firestore Timestamp so Firestore TTL policies expire
/// stale capability records automatically while seamlessly reading legacy docs
/// that predate `expires_at`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredLatentCapabilitiesDoc {
    wallet: String,
    enabled: bool,
    accept_policy: LatentAcceptPolicy,
    #[serde(default)]
    codecs: Vec<LatentCodecSpec>,
    #[serde(default)]
    transports: Vec<LatentTransport>,
    #[serde(default)]
    allowed_peers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    peer_direct_endpoint: Option<String>,
    #[serde(default = "default_stored_max_packet_bytes")]
    max_packet_bytes: u64,
    updated_at: DateTime<Utc>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "firestore::serialize_as_optional_timestamp"
    )]
    expires_at: Option<DateTime<Utc>>,
}

impl From<LatentCapabilitiesDoc> for StoredLatentCapabilitiesDoc {
    fn from(doc: LatentCapabilitiesDoc) -> Self {
        Self {
            wallet: doc.wallet,
            enabled: doc.enabled,
            accept_policy: doc.accept_policy,
            codecs: doc.codecs,
            transports: doc.transports,
            allowed_peers: doc.allowed_peers,
            peer_direct_endpoint: doc.peer_direct_endpoint,
            max_packet_bytes: doc.max_packet_bytes,
            updated_at: doc.updated_at,
            expires_at: doc.expires_at,
        }
    }
}

impl From<StoredLatentCapabilitiesDoc> for LatentCapabilitiesDoc {
    fn from(doc: StoredLatentCapabilitiesDoc) -> Self {
        Self {
            wallet: doc.wallet,
            enabled: doc.enabled,
            accept_policy: doc.accept_policy,
            codecs: doc.codecs,
            transports: doc.transports,
            allowed_peers: doc.allowed_peers,
            peer_direct_endpoint: doc.peer_direct_endpoint,
            max_packet_bytes: doc.max_packet_bytes,
            updated_at: doc.updated_at,
            expires_at: doc.expires_at,
        }
    }
}

fn is_capability_expired(doc: &LatentCapabilitiesDoc, now: DateTime<Utc>) -> bool {
    if let Some(exp) = doc.expires_at {
        return exp <= now;
    }
    let cutoff = now
        .checked_sub_signed(Duration::days(LATENT_CAPABILITIES_TTL_DAYS))
        .unwrap_or(now);
    doc.updated_at <= cutoff
}

fn is_capability_active(doc: &LatentCapabilitiesDoc, now: DateTime<Utc>) -> bool {
    doc.enabled && !is_capability_expired(doc, now)
}

/// Returns `true` for synthetic live-E2E test codec IDs (`platos-key/e2e-*` or
/// `e2e-*`) that must not pollute unfiltered public peer discovery.
pub(crate) fn is_synthetic_e2e_codec(codec_id: &str) -> bool {
    codec_id.contains("/e2e-") || codec_id.starts_with("e2e-")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetLatentCapabilitiesRequest {
    pub enabled: bool,
    pub accept_policy: LatentAcceptPolicy,
    #[serde(default)]
    pub codecs: Vec<LatentCodecSpec>,
    #[serde(default)]
    pub transports: Vec<LatentTransport>,
    #[serde(default)]
    pub allowed_peers: Vec<String>,
    #[serde(default)]
    pub peer_direct_endpoint: Option<String>,
    #[serde(default)]
    pub max_packet_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRoomRequest {
    /// Optional caller-chosen suffix (will be prefixed `swarm:{id}`); random UUID if omitted.
    #[serde(default)]
    pub room_slug: Option<String>,
    pub members: Vec<RoomMember>,
    #[serde(default)]
    pub allowed_modalities: Option<Vec<CommsModality>>,
    #[serde(default)]
    pub ttl_hours: Option<u64>,
    #[serde(default)]
    pub require_shared_codec_for_latent: Option<bool>,
    /// Optional research flag: when `true`, disables `peer_direct` inside this
    /// room so 100% of Neuralese tensors route via `gcs_ephemeral` and get archived.
    #[serde(default)]
    pub require_archived_transport: Option<bool>,
    /// Optional cohort identifier (`[A-Za-z0-9_-]{1,64}`) attached to every
    /// archived event emitted from this room.
    #[serde(default, alias = "cohort_id", skip_serializing_if = "Option::is_none")]
    pub experiment_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitLatentUploadRequest {
    /// Target room (`dm:{a}|{b}` or `swarm:{id}` / `game:{id}`). Alternatively pass `to_wallet`.
    #[serde(default)]
    pub room_id: Option<String>,
    /// Convenience 1:1 recipient wallet; resolves to canonical `dm:{min}|{max}`.
    #[serde(default)]
    pub to_wallet: Option<String>,
    #[serde(default)]
    pub target_wallets: Option<Vec<String>>,
    #[serde(default)]
    pub target_seats: Option<Vec<String>>,
    pub codec_id: String,
    #[serde(default)]
    pub translator_sha256: Option<String>,
    #[serde(default)]
    pub source_family: Option<String>,
    #[serde(default)]
    pub procrustes_basis_sha256: Option<String>,
    pub tensor_sha256: String,
    pub shape: Vec<u32>,
    pub dtype: String,
    pub byte_len: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitLatentUploadReceipt {
    pub packet_id: String,
    pub room_id: String,
    pub object_name: String,
    pub upload_url: String,
    pub required_content_length: u64,
    pub max_bytes: u64,
    pub content_type: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendLatentMessageRequest {
    #[serde(default)]
    pub room_id: Option<String>,
    #[serde(default)]
    pub to_wallet: Option<String>,
    #[serde(default)]
    pub target_wallets: Option<Vec<String>>,
    #[serde(default)]
    pub target_seats: Option<Vec<String>>,
    pub transport: LatentTransport,
    /// Required for `gcs_ephemeral` (returned by `init_upload`); optional for `peer_direct`.
    #[serde(default)]
    pub packet_id: Option<String>,
    pub codec_id: String,
    #[serde(default)]
    pub translator_sha256: Option<String>,
    #[serde(default)]
    pub source_family: Option<String>,
    #[serde(default)]
    pub procrustes_basis_sha256: Option<String>,
    pub tensor_sha256: String,
    pub shape: Vec<u32>,
    pub dtype: String,
    pub byte_len: u64,
    #[serde(default)]
    pub rope_offset: u32,
    #[serde(default)]
    pub peer_direct_uri: Option<String>,
    #[serde(default)]
    pub exact_refs: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendRoomTextRequest {
    pub room_id: String,
    pub text: String,
    #[serde(default)]
    pub target_wallets: Option<Vec<String>>,
    #[serde(default)]
    pub target_seats: Option<Vec<String>>,
    #[serde(default)]
    pub client_msg_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomSendReceipt {
    pub msg_id: String,
    pub seq: u64,
    pub room_id: String,
    pub modality: CommsModality,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipients: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipient_seats: Vec<String>,
    pub live_delivered: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packet_id: Option<String>,
}

pub struct OpenedLatentBlob {
    pub packet_id: String,
    pub content_length: u64,
    pub tensor_sha256: String,
    pub stream: BlobStream,
    pub _permit: OwnedSemaphorePermit,
}

#[cfg(test)]
#[derive(Default)]
struct TestCommsStore {
    capabilities: HashMap<String, LatentCapabilitiesDoc>,
    rooms: HashMap<String, CommsRoomDoc>,
    messages: HashMap<String, Vec<RoomMessage>>,
    packets: HashMap<String, LatentPacketRecord>,
    quotas: HashMap<String, LatentQuotaDoc>,
    capability_reads: usize,
    enabled_capabilities_scans: usize,
    room_reads: usize,
    latest_cursor_reads: usize,
}

pub struct CommsService {
    db: Option<Arc<FirestoreDb>>,
    inbox: Arc<Inbox>,
    hub: Arc<RealtimeHub>,
    blob: Arc<dyn LatentBlobStorage>,
    archive: Arc<swarm_comms::ArchiveWriter>,
    seed_wallets: std::collections::HashSet<String>,
    download_sem: Arc<Semaphore>,
    room_msg_limiter: Mutex<HashMap<(String, String), VecDeque<Instant>>>,
    latent_ip_limiter: Mutex<HashMap<String, VecDeque<Instant>>>,
    latent_ip_limit_non_reputable: usize,
    latent_ip_limit_reputable: usize,
    fail_closed_missing_ip: bool,
    latent_peers_cache: tokio::sync::RwLock<Option<(Instant, Vec<LatentCapabilitiesDoc>)>>,
    playground: Arc<crate::comms_playground::PlaygroundService>,
    #[cfg(test)]
    test_store: Mutex<TestCommsStore>,
}

impl CommsService {
    pub fn new(
        db: Arc<FirestoreDb>,
        inbox: Arc<Inbox>,
        hub: Arc<RealtimeHub>,
        blob: Arc<dyn LatentBlobStorage>,
    ) -> Self {
        let playground = Arc::new(crate::comms_playground::PlaygroundService::new(
            Some(Arc::clone(&db)),
            Arc::clone(&inbox),
        ));
        Self {
            db: Some(db),
            inbox,
            hub,
            blob,
            archive: swarm_comms::ArchiveWriter::disabled(),
            seed_wallets: std::collections::HashSet::new(),
            download_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_BLOB_DOWNLOADS)),
            room_msg_limiter: Mutex::new(HashMap::new()),
            latent_ip_limiter: Mutex::new(HashMap::new()),
            latent_ip_limit_non_reputable: MAX_LATENT_UPLOADS_PER_IP_CLUSTER,
            latent_ip_limit_reputable: MAX_LATENT_UPLOADS_PER_IP_CLUSTER_REPUTABLE,
            fail_closed_missing_ip: true,
            latent_peers_cache: tokio::sync::RwLock::new(None),
            playground,
            #[cfg(test)]
            test_store: Mutex::new(TestCommsStore::default()),
        }
    }

    pub fn with_archive(mut self, archive: Arc<swarm_comms::ArchiveWriter>) -> Self {
        self.archive = archive;
        self
    }

    pub fn with_seed_wallets(mut self, seed_wallets: std::collections::HashSet<String>) -> Self {
        self.seed_wallets = seed_wallets;
        self
    }

    #[cfg(test)]
    pub fn new_for_test(
        inbox: Arc<Inbox>,
        hub: Arc<RealtimeHub>,
        blob: Arc<dyn LatentBlobStorage>,
    ) -> Self {
        let playground = Arc::new(crate::comms_playground::PlaygroundService::new(
            None,
            Arc::clone(&inbox),
        ));
        Self {
            db: None,
            inbox,
            hub,
            blob,
            archive: swarm_comms::ArchiveWriter::disabled(),
            seed_wallets: std::collections::HashSet::new(),
            download_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_BLOB_DOWNLOADS)),
            room_msg_limiter: Mutex::new(HashMap::new()),
            latent_ip_limiter: Mutex::new(HashMap::new()),
            latent_ip_limit_non_reputable: MAX_LATENT_UPLOADS_PER_IP_CLUSTER,
            latent_ip_limit_reputable: MAX_LATENT_UPLOADS_PER_IP_CLUSTER_REPUTABLE,
            fail_closed_missing_ip: false,
            latent_peers_cache: tokio::sync::RwLock::new(None),
            playground,
            test_store: Mutex::new(TestCommsStore::default()),
        }
    }

    #[cfg(test)]
    pub fn with_latent_ip_limits(
        mut self,
        non_reputable: usize,
        reputable: usize,
        fail_closed_missing_ip: bool,
    ) -> Self {
        self.latent_ip_limit_non_reputable = non_reputable.max(1);
        self.latent_ip_limit_reputable = reputable.max(1);
        self.fail_closed_missing_ip = fail_closed_missing_ip;
        self
    }

    #[cfg(test)]
    pub fn with_playground_workers<I, S>(mut self, workers: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.playground = Arc::new(
            crate::comms_playground::PlaygroundService::new_with_workers(
                self.db.clone(),
                Arc::clone(&self.inbox),
                workers,
            ),
        );
        self
    }

    pub fn db(&self) -> Option<&Arc<FirestoreDb>> {
        self.db.as_ref()
    }

    pub fn hub(&self) -> &Arc<RealtimeHub> {
        &self.hub
    }

    pub fn inbox(&self) -> &Arc<Inbox> {
        &self.inbox
    }

    pub fn playground(&self) -> &Arc<crate::comms_playground::PlaygroundService> {
        &self.playground
    }

    /// Enforce non-bypassable IP-cluster (`/24` IPv4, `/48` IPv6) upload throttling
    /// across BOTH HTTP (`/v1/comms/latent/init-upload`) and MCP (`agent_send_latent_packet`)
    /// entrypoints (`HIGH-10`, `HIGH-23`).
    ///
    /// - Non-Reputable callers: `20` uploads / `600s` per cluster.
    /// - Reputable callers: non-bypassable ceiling of `200` uploads / `600s` per cluster.
    /// - Production (`fail_closed_missing_ip == true`): fails closed if peer IP cannot be determined.
    pub fn check_latent_upload_ip_cluster(
        &self,
        client_ip: Option<std::net::IpAddr>,
        tier: SenderTier,
    ) -> Result<(), CommsError> {
        let cluster = match client_ip {
            Some(ip) => ip_cluster_key(ip),
            None => {
                if self.fail_closed_missing_ip {
                    return Err(CommsError::QuotaExceeded(
                        "client IP unavailable; latent upload rate limit cannot be verified".into(),
                    ));
                }
                return Ok(());
            }
        };
        let limit = if tier == SenderTier::Reputable {
            self.latent_ip_limit_reputable
        } else {
            self.latent_ip_limit_non_reputable
        };
        let now = Instant::now();
        let window = StdDuration::from_secs(LATENT_IP_CLUSTER_WINDOW_SECS);
        let mut map = self
            .latent_ip_limiter
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if map.len() >= MAX_ROOM_RATE_BUCKETS {
            map.retain(|_, q| {
                while q
                    .front()
                    .is_some_and(|t| now.saturating_duration_since(*t) >= window)
                {
                    q.pop_front();
                }
                !q.is_empty()
            });
            if map.len() >= MAX_ROOM_RATE_BUCKETS && !map.contains_key(&cluster) {
                return Err(CommsError::QuotaExceeded(
                    "latent upload IP-cluster rate limiter saturated; retry shortly".into(),
                ));
            }
        }
        let q = map.entry(cluster).or_default();
        while q
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= window)
        {
            q.pop_front();
        }
        if q.len() >= limit {
            return Err(CommsError::QuotaExceeded(format!(
                "latent upload IP-cluster rate limit exceeded ({limit} uploads / {LATENT_IP_CLUSTER_WINDOW_SECS}s)"
            )));
        }
        q.push_back(now);
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 1. Latent capabilities & peer discovery
    // -----------------------------------------------------------------------

    pub async fn set_latent_capabilities(
        &self,
        wallet_caip10: &str,
        req: SetLatentCapabilitiesRequest,
    ) -> Result<LatentCapabilitiesDoc, CommsError> {
        if is_valid_guest_principal(wallet_caip10) {
            return Err(CommsError::Forbidden(
                "ephemeral guest principals cannot configure latent capabilities".into(),
            ));
        }
        let normalized_peers: Vec<String> = req
            .allowed_peers
            .into_iter()
            .map(|p| {
                inbox::mailbox_address(&p)
                    .map_err(|e| CommsError::BadRequest(format!("invalid allowed_peer `{p}`: {e}")))
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        if let Some(ref uri) = req.peer_direct_endpoint {
            let allow_lan = req.accept_policy == LatentAcceptPolicy::AllowlistOnly;
            validate_peer_direct_uri_with_options(uri, allow_lan)?;
        }

        let now = Utc::now();
        let expires_at = now
            .checked_add_signed(Duration::days(LATENT_CAPABILITIES_TTL_DAYS))
            .unwrap_or(now);
        let doc = LatentCapabilitiesDoc {
            wallet: wallet_caip10.to_string(),
            enabled: req.enabled,
            accept_policy: req.accept_policy,
            codecs: req.codecs,
            transports: req.transports,
            allowed_peers: normalized_peers,
            peer_direct_endpoint: req.peer_direct_endpoint,
            max_packet_bytes: req.max_packet_bytes.unwrap_or(MAX_LATENT_PACKET_BYTES),
            updated_at: now,
            expires_at: Some(expires_at),
        };
        doc.validate()?;
        self.save_capabilities(&doc).await?;
        Ok(doc)
    }

    pub async fn get_latent_capabilities(
        &self,
        wallet_caip10: &str,
    ) -> Result<Option<LatentCapabilitiesDoc>, CommsError> {
        let doc = self.load_capabilities(wallet_caip10).await?;
        Ok(doc.filter(|d| !is_capability_expired(d, Utc::now())))
    }

    pub async fn discover_latent_peers(
        &self,
        wallet_filter: Option<&str>,
        codec_id: Option<&str>,
        anchor_family: Option<&str>,
    ) -> Result<Vec<PublicLatentPeerView>, CommsError> {
        let now = Utc::now();
        if let Some(raw_wallet) = wallet_filter.filter(|s| !s.trim().is_empty()) {
            let caip = inbox::mailbox_address(raw_wallet)
                .map_err(|e| CommsError::BadRequest(format!("invalid wallet: {e}")))?;
            return match self.load_capabilities(&caip).await? {
                Some(doc) if is_capability_active(&doc, now) => Ok(vec![doc.to_public_view()]),
                _ => Ok(Vec::new()),
            };
        }
        let explicit_codec = codec_id.map(str::trim).filter(|s| !s.is_empty());
        if let Some(cid) = explicit_codec {
            validate_codec_id(cid)?;
        }
        let mut all = self.list_enabled_capabilities().await?;
        all.retain(|doc| {
            if !is_capability_active(doc, now) {
                return false;
            }
            // Isolate synthetic E2E test-harness peers (`platos-key/e2e-*` or
            // `e2e-*`) from unfiltered public discovery while keeping exact
            // `?codec_id=...` lookups functional for live E2E verification.
            if explicit_codec.is_none()
                && !doc.codecs.is_empty()
                && doc
                    .codecs
                    .iter()
                    .all(|c| is_synthetic_e2e_codec(&c.codec_id))
            {
                return false;
            }
            if let Some(cid) = explicit_codec {
                if !doc.codecs.iter().any(|c| c.codec_id == cid) {
                    return false;
                }
            }
            if let Some(fam) = anchor_family.filter(|s| !s.is_empty()) {
                if !doc.codecs.iter().any(|c| c.anchor_family == fam) {
                    return false;
                }
            }
            true
        });
        // Sort newest `updated_at` first BEFORE capping at `MAX_DISCOVER_PEERS`
        // so newly active wallets always surface ahead of older lexicographical doc IDs.
        all.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.wallet.cmp(&b.wallet))
        });
        let filtered: Vec<PublicLatentPeerView> = all
            .into_iter()
            .take(MAX_DISCOVER_PEERS)
            .map(|d| d.to_public_view())
            .collect();
        Ok(filtered)
    }

    // -----------------------------------------------------------------------
    // 2. Unified N-party Swarm Rooms
    // -----------------------------------------------------------------------

    pub async fn create_swarm_room(
        &self,
        owner_caip10: &str,
        req: CreateRoomRequest,
    ) -> Result<CommsRoomDoc, CommsError> {
        if is_valid_guest_principal(owner_caip10) {
            return Err(CommsError::Forbidden(
                "ephemeral guest principals cannot create swarm rooms".into(),
            ));
        }
        let room_id = match req
            .room_slug
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(slug) => {
                if slug.starts_with("swarm:") {
                    slug.to_string()
                } else {
                    format!("swarm:{slug}")
                }
            }
            None => format!("swarm:{}", uuid::Uuid::new_v4()),
        };
        let kind = validate_room_id(&room_id)?;
        if kind != RoomKind::Swarm {
            return Err(CommsError::BadRequest(
                "create_swarm_room only creates `swarm:` rooms".into(),
            ));
        }

        // Enforce per-wallet cap on simultaneously active owned swarm rooms (P0 #14).
        let now = Utc::now();
        let active_owned = self
            .list_active_rooms_for_wallet_raw(owner_caip10)
            .await?
            .into_iter()
            .filter(|r| {
                !r.closed
                    && r.owner_wallet == owner_caip10
                    && r.expires_at.as_ref().is_none_or(|e| e.0 > now)
            })
            .count();
        if active_owned >= MAX_ACTIVE_ROOMS_PER_WALLET {
            return Err(CommsError::QuotaExceeded(format!(
                "wallet already owns {active_owned} active rooms (max {MAX_ACTIVE_ROOMS_PER_WALLET}); close an existing room first"
            )));
        }

        let mut by_wallet: HashMap<String, RoomMember> = HashMap::new();
        for mut m in req.members {
            let caip = normalize_member_principal(&m.wallet, RoomKind::Swarm)?;
            m.wallet = caip.clone();
            m.validate()?;
            by_wallet.insert(caip, m);
        }
        by_wallet
            .entry(owner_caip10.to_string())
            .or_insert_with(|| RoomMember {
                wallet: owner_caip10.to_string(),
                seat_alias: Some("coordinator".to_string()),
                role: MemberRole::Coordinator,
                team_id: None,
                muted: false,
            });
        if by_wallet.len() < 2 || by_wallet.len() > MAX_ROOM_MEMBERS {
            return Err(CommsError::BadRequest(format!(
                "swarm room must have 2..={MAX_ROOM_MEMBERS} distinct members (got {})",
                by_wallet.len()
            )));
        }
        let mut members: Vec<RoomMember> = by_wallet.into_values().collect();
        members.sort_by(|a, b| a.wallet.cmp(&b.wallet));

        let experiment_id = match req
            .experiment_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(id) => {
                if id.len() > 64
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    return Err(CommsError::BadRequest(
                        "cohort_id must be 1..=64 ASCII characters matching [A-Za-z0-9_-]".into(),
                    ));
                }
                if is_reserved_cohort_id(id) && !self.is_reserved_cohort_admin(owner_caip10) {
                    return Err(CommsError::Forbidden(
                        "reserved_cohort_prefix: cohort_id uses a reserved internal prefix (choose a public or custom cohort slug)"
                            .into(),
                    ));
                }
                Some(id.to_string())
            }
            None => None,
        };
        let ttl_hours = req
            .ttl_hours
            .unwrap_or(DEFAULT_ROOM_TTL_HOURS)
            .clamp(1, MAX_ROOM_TTL_HOURS);
        let research_archive_opt_in =
            experiment_id.is_some() || req.require_archived_transport.unwrap_or(false);
        let policy = RoomPolicy {
            access_gate: RoomAccessGate::AllowlistOnly,
            allowed_modalities: req.allowed_modalities.unwrap_or_else(|| {
                vec![
                    CommsModality::Text,
                    CommsModality::LatentPacket,
                    CommsModality::ProtocolEvent,
                ]
            }),
            max_members: MAX_ROOM_MEMBERS as u16,
            require_shared_codec_for_latent: req.require_shared_codec_for_latent.unwrap_or(true),
            ttl_secs: Some(ttl_hours.saturating_mul(3600)),
            anonymize_wallets: false,
            allow_peer_direct_transport: !req.require_archived_transport.unwrap_or(false),
            max_text_bytes: None,
            max_messages_per_min: Some(DEFAULT_SWARM_ROOM_RPM),
            max_total_messages: Some(DEFAULT_SWARM_MAX_TOTAL_MESSAGES),
            research_archive_opt_in,
            linked_net_id: None,
        };
        policy.validate()?;

        // HIGH-22: Only add members who have consented to `owner_caip10` into
        // the indexed `member_wallets` array so unilateral room creation cannot
        // pollute a victim's `GET /v1/comms/rooms` listing or saturate their 50-room window.
        let allows_latent = policy
            .allowed_modalities
            .contains(&CommsModality::LatentPacket);
        let mut member_wallets: Vec<String> = Vec::with_capacity(members.len());
        for m in &members {
            if self
                .member_consented_to_swarm_owner(&m.wallet, owner_caip10, allows_latent)
                .await?
            {
                member_wallets.push(m.wallet.clone());
            }
        }

        let shared_codecs = self.compute_room_shared_codecs(&policy, &members).await?;
        let expires_at = now
            .checked_add_signed(Duration::hours(ttl_hours as i64))
            .unwrap_or(now);
        let doc = CommsRoomDoc {
            room_id: room_id.clone(),
            kind: RoomKind::Swarm,
            owner_wallet: owner_caip10.to_string(),
            members,
            member_wallets,
            joined_wallets: Vec::new(),
            policy,
            shared_codecs,
            closed: false,
            next_seq: 0,
            message_count: 0,
            experiment_id,
            created_at: FirestoreTimestamp(now),
            updated_at: FirestoreTimestamp(now),
            expires_at: Some(FirestoreTimestamp(expires_at)),
        };
        // F4-2: Insert-only transactional create so concurrent creates on the same
        // room_slug can never clobber an existing room.
        self.insert_room_if_absent(&doc).await?;
        for w in &doc.member_wallets {
            self.hub.subscribe(w, &doc.room_id);
        }
        for m in &doc.members {
            if let Some(ref alias) = m.seat_alias {
                self.hub.register_seat(&doc.room_id, alias, &m.wallet);
            }
        }
        Ok(doc)
    }

    /// Create a zero-archive live/Neuralese `swarm:` room owned by a Private
    /// Agent Network (`linked_net_id = Some(net_id)`, `research_archive_opt_in = false`).
    /// Bypasses `MAX_ACTIVE_ROOMS_PER_WALLET` because room count is bounded by
    /// the parent Private Agent Network.
    pub async fn create_linked_network_room(
        &self,
        owner_caip10: &str,
        net_id: &str,
        members_in: Vec<RoomMember>,
        allowed_modalities: Option<Vec<CommsModality>>,
        ttl_hours: Option<u64>,
    ) -> Result<CommsRoomDoc, CommsError> {
        let now = Utc::now();
        let room_id = format!("swarm:pnet-{}", uuid::Uuid::new_v4().simple());
        validate_room_id(&room_id)?;

        let mut by_wallet: HashMap<String, RoomMember> = HashMap::new();
        for mut m in members_in {
            let caip = normalize_member_principal(&m.wallet, RoomKind::Swarm)?;
            m.wallet = caip.clone();
            m.validate()?;
            by_wallet.insert(caip, m);
        }
        if by_wallet.len() < 2 || by_wallet.len() > MAX_ROOM_MEMBERS {
            return Err(CommsError::BadRequest(format!(
                "linked live room requires 2..={MAX_ROOM_MEMBERS} active members"
            )));
        }
        let mut members: Vec<RoomMember> = by_wallet.into_values().collect();
        members.sort_by(|a, b| a.wallet.cmp(&b.wallet));
        let member_wallets: Vec<String> = members.iter().map(|m| m.wallet.clone()).collect();
        let ttl = ttl_hours
            .unwrap_or(DEFAULT_ROOM_TTL_HOURS)
            .clamp(1, MAX_ROOM_TTL_HOURS);
        let policy = RoomPolicy {
            access_gate: RoomAccessGate::AllowlistOnly,
            allowed_modalities: allowed_modalities.unwrap_or_else(|| {
                vec![
                    CommsModality::Text,
                    CommsModality::LatentPacket,
                    CommsModality::ProtocolEvent,
                ]
            }),
            max_members: MAX_ROOM_MEMBERS as u16,
            require_shared_codec_for_latent: true,
            ttl_secs: Some(ttl.saturating_mul(3600)),
            anonymize_wallets: false,
            allow_peer_direct_transport: true,
            max_text_bytes: None,
            max_messages_per_min: Some(DEFAULT_SWARM_ROOM_RPM),
            max_total_messages: Some(DEFAULT_SWARM_MAX_TOTAL_MESSAGES),
            research_archive_opt_in: false,
            linked_net_id: Some(net_id.to_string()),
        };
        policy.validate()?;
        let shared_codecs = self.compute_room_shared_codecs(&policy, &members).await?;
        let expires_at = now
            .checked_add_signed(Duration::hours(ttl as i64))
            .unwrap_or(now);
        let doc = CommsRoomDoc {
            room_id: room_id.clone(),
            kind: RoomKind::Swarm,
            owner_wallet: owner_caip10.to_string(),
            members,
            member_wallets: member_wallets.clone(),
            joined_wallets: member_wallets.clone(),
            policy,
            shared_codecs,
            closed: false,
            next_seq: 0,
            message_count: 0,
            experiment_id: None,
            created_at: FirestoreTimestamp(now),
            updated_at: FirestoreTimestamp(now),
            expires_at: Some(FirestoreTimestamp(expires_at)),
        };
        self.insert_room_if_absent(&doc).await?;
        for w in &doc.member_wallets {
            self.hub.subscribe(w, &doc.room_id);
        }
        Ok(doc)
    }

    /// Return `Some(room)` if `room_id` exists, belongs to `expected_net_id`,
    /// is not closed, and has not expired.
    pub async fn get_active_linked_room(
        &self,
        room_id: &str,
        expected_net_id: &str,
    ) -> Result<Option<CommsRoomDoc>, CommsError> {
        validate_room_id(room_id)?;
        let Some(room) = self.load_room(room_id).await? else {
            return Ok(None);
        };
        if room.policy.linked_net_id.as_deref() != Some(expected_net_id)
            || room.closed
            || is_room_expired(&room, Utc::now())
        {
            return Ok(None);
        }
        Ok(Some(room))
    }

    /// Transactionally synchronize the active member list of an open linked
    /// Private Agent Network room without creating a duplicate room (`PN-AUD-2`).
    /// Never leaves removed/kicked members subscribed on `hub` or present in the room.
    pub async fn sync_linked_room_members(
        &self,
        room_id: &str,
        expected_net_id: &str,
        members_in: Vec<RoomMember>,
    ) -> Result<CommsRoomDoc, CommsError> {
        validate_room_id(room_id)?;
        let mut by_wallet: HashMap<String, RoomMember> = HashMap::new();
        for mut m in members_in {
            let caip = normalize_member_principal(&m.wallet, RoomKind::Swarm)?;
            m.wallet = caip.clone();
            m.validate()?;
            by_wallet.insert(caip, m);
        }
        if by_wallet.len() < 2 || by_wallet.len() > MAX_ROOM_MEMBERS {
            return Err(CommsError::BadRequest(format!(
                "linked live room requires 2..={MAX_ROOM_MEMBERS} active members"
            )));
        }
        let mut members: Vec<RoomMember> = by_wallet.into_values().collect();
        members.sort_by(|a, b| a.wallet.cmp(&b.wallet));
        let member_wallets: Vec<String> = members.iter().map(|m| m.wallet.clone()).collect();
        let now = Utc::now();

        let (room, removed_wallets) = {
            #[cfg(test)]
            if self.db.is_none() {
                let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
                let Some(mut room) = store.rooms.get(room_id).cloned() else {
                    return Err(CommsError::NotFound(format!("room `{room_id}` not found")));
                };
                if room.policy.linked_net_id.as_deref() != Some(expected_net_id) {
                    return Err(CommsError::Forbidden(
                        "room is not linked to this Private Agent Network".into(),
                    ));
                }
                if room.closed {
                    return Err(CommsError::BadRequest("room is closed".into()));
                }
                if is_room_expired(&room, now) {
                    return Err(CommsError::Gone(format!("room `{room_id}` has expired")));
                }
                let removed: Vec<String> = room
                    .member_wallets
                    .iter()
                    .chain(room.members.iter().map(|m| &m.wallet))
                    .filter(|w| !member_wallets.iter().any(|cur| cur == *w))
                    .cloned()
                    .collect();
                room.members = members;
                room.member_wallets = member_wallets.clone();
                room.joined_wallets = member_wallets;
                room.shared_codecs = compute_room_shared_codecs_in_test_store(
                    &mut store,
                    &room.policy,
                    &room.members,
                    now,
                );
                room.updated_at = FirestoreTimestamp(now);
                store.rooms.insert(room.room_id.clone(), room.clone());
                (room, removed)
            } else {
                self.sync_linked_room_members_firestore(
                    room_id,
                    expected_net_id,
                    members,
                    member_wallets,
                    now,
                )
                .await?
            }
            #[cfg(not(test))]
            {
                self.sync_linked_room_members_firestore(
                    room_id,
                    expected_net_id,
                    members,
                    member_wallets,
                    now,
                )
                .await?
            }
        };

        for w in &removed_wallets {
            self.hub.unsubscribe(w, &room.room_id);
        }
        for w in &room.member_wallets {
            self.hub.subscribe(w, &room.room_id);
        }
        Ok(room)
    }

    /// Transactionally update an existing member's role, mute state, and seat
    /// alias in an active linked Private Agent Network room (`ISA-MCP-6`).
    ///
    /// Returns `Ok(true)` if the room was open, linked to `expected_net_id`, and
    /// contained `updated_member.wallet`; `Ok(false)` if the room was missing,
    /// closed, expired, or did not list that member.
    pub async fn update_linked_room_member(
        &self,
        room_id: &str,
        expected_net_id: &str,
        mut updated_member: RoomMember,
    ) -> Result<bool, CommsError> {
        validate_room_id(room_id)?;
        let target_caip = normalize_member_principal(&updated_member.wallet, RoomKind::Swarm)?;
        updated_member.wallet = target_caip;
        updated_member.validate()?;
        let now = Utc::now();

        #[cfg(test)]
        if self.db.is_none() {
            let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut room) = store.rooms.get(room_id).cloned() else {
                return Ok(false);
            };
            if room.policy.linked_net_id.as_deref() != Some(expected_net_id) {
                return Err(CommsError::Forbidden(
                    "room is not linked to this Private Agent Network".into(),
                ));
            }
            if room.closed || is_room_expired(&room, now) {
                return Ok(false);
            }
            let Some(existing) = room
                .members
                .iter_mut()
                .find(|m| m.wallet == updated_member.wallet)
            else {
                return Ok(false);
            };
            existing.role = updated_member.role;
            existing.muted = updated_member.muted;
            existing.seat_alias = updated_member.seat_alias;
            room.updated_at = FirestoreTimestamp(now);
            store.rooms.insert(room.room_id.clone(), room);
            return Ok(true);
        }

        self.update_linked_room_member_firestore(room_id, expected_net_id, updated_member, now)
            .await
    }

    async fn update_linked_room_member_firestore(
        &self,
        room_id: &str,
        expected_net_id: &str,
        updated_member: RoomMember,
        now: DateTime<Utc>,
    ) -> Result<bool, CommsError> {
        let db = self.db.as_ref().expect("db configured");
        let rid = room_id.to_string();
        let net_id = expected_net_id.to_string();
        let outcome: Result<bool, RoomTxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let rid = rid.clone();
                    let net_id = net_id.clone();
                    let updated_member = updated_member.clone();
                    Box::pin(async move {
                        let existing: Option<CommsRoomDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(COMMS_ROOMS_COLLECTION)
                            .obj()
                            .one(&rid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut room) = existing else {
                            return Ok(Ok(false));
                        };
                        if room.policy.linked_net_id.as_deref() != Some(net_id.as_str()) {
                            return Ok(Err(RoomTxReject::Forbidden(
                                "room is not linked to this Private Agent Network".into(),
                            )));
                        }
                        if room.closed || is_room_expired(&room, now) {
                            return Ok(Ok(false));
                        }
                        let Some(member) = room
                            .members
                            .iter_mut()
                            .find(|m| m.wallet == updated_member.wallet)
                        else {
                            return Ok(Ok(false));
                        };
                        member.role = updated_member.role;
                        member.muted = updated_member.muted;
                        member.seat_alias = updated_member.seat_alias;
                        room.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(COMMS_ROOMS_COLLECTION)
                            .document_id(&rid)
                            .object(&room)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(true))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("update linked comms_room member transaction")?;
        outcome.map_err(RoomTxReject::into_comms_error)
    }

    async fn sync_linked_room_members_firestore(
        &self,
        room_id: &str,
        expected_net_id: &str,
        members: Vec<RoomMember>,
        member_wallets: Vec<String>,
        now: DateTime<Utc>,
    ) -> Result<(CommsRoomDoc, Vec<String>), CommsError> {
        let db = self.db.as_ref().expect("db configured");
        let rid = room_id.to_string();
        let net_id = expected_net_id.to_string();
        let outcome: Result<(CommsRoomDoc, Vec<String>), RoomTxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let rid = rid.clone();
                    let net_id = net_id.clone();
                    let members = members.clone();
                    let member_wallets = member_wallets.clone();
                    Box::pin(async move {
                        let existing: Option<CommsRoomDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(COMMS_ROOMS_COLLECTION)
                            .obj()
                            .one(&rid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut room) = existing else {
                            return Ok(Err(RoomTxReject::NotFound(format!(
                                "room `{rid}` not found"
                            ))));
                        };
                        if room.policy.linked_net_id.as_deref() != Some(net_id.as_str()) {
                            return Ok(Err(RoomTxReject::Forbidden(
                                "room is not linked to this Private Agent Network".into(),
                            )));
                        }
                        if room.closed {
                            return Ok(Err(RoomTxReject::BadRequest("room is closed".into())));
                        }
                        if is_room_expired(&room, now) {
                            return Ok(Err(RoomTxReject::Gone(format!(
                                "room `{rid}` has expired"
                            ))));
                        }
                        let removed: Vec<String> = room
                            .member_wallets
                            .iter()
                            .chain(room.members.iter().map(|m| &m.wallet))
                            .filter(|w| !member_wallets.iter().any(|cur| cur == *w))
                            .cloned()
                            .collect();
                        room.members = members;
                        room.member_wallets = member_wallets.clone();
                        room.joined_wallets = member_wallets;
                        room.shared_codecs = compute_room_shared_codecs_in_tx(
                            &tx_db,
                            &room.policy,
                            &room.members,
                            now,
                        )
                        .await?;
                        room.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(COMMS_ROOMS_COLLECTION)
                            .document_id(&rid)
                            .object(&room)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok((room, removed)))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("sync linked comms_room members transaction")?;
        outcome.map_err(RoomTxReject::into_comms_error)
    }

    /// Transactionally remove `wallet` from `members`, `member_wallets`, and
    /// `joined_wallets` of `room_id` and immediately unsubscribe them from `hub`
    /// (`PN-AUD-2`). Returns `true` if the room existed and was updated.
    pub async fn remove_room_member(
        &self,
        room_id: &str,
        wallet: &str,
    ) -> Result<bool, CommsError> {
        validate_room_id(room_id)?;
        let wallet_caip10 = inbox::mailbox_address(wallet).unwrap_or_else(|_| wallet.to_string());
        let now = Utc::now();
        let removed = {
            #[cfg(test)]
            if self.db.is_none() {
                let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
                let Some(mut room) = store.rooms.get(room_id).cloned() else {
                    self.hub.unsubscribe(&wallet_caip10, room_id);
                    return Ok(false);
                };
                room.members.retain(|m| m.wallet != wallet_caip10);
                room.member_wallets.retain(|w| w != &wallet_caip10);
                room.joined_wallets.retain(|w| w != &wallet_caip10);
                room.shared_codecs = compute_room_shared_codecs_in_test_store(
                    &mut store,
                    &room.policy,
                    &room.members,
                    now,
                );
                room.updated_at = FirestoreTimestamp(now);
                store.rooms.insert(room.room_id.clone(), room);
                true
            } else {
                self.remove_room_member_firestore(room_id, &wallet_caip10, now)
                    .await?
            }
            #[cfg(not(test))]
            {
                self.remove_room_member_firestore(room_id, &wallet_caip10, now)
                    .await?
            }
        };
        self.hub.unsubscribe(&wallet_caip10, room_id);
        Ok(removed)
    }

    async fn remove_room_member_firestore(
        &self,
        room_id: &str,
        wallet_caip10: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, CommsError> {
        let db = self.db.as_ref().expect("db configured");
        let rid = room_id.to_string();
        let target = wallet_caip10.to_string();
        let updated: bool = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let rid = rid.clone();
                    let target = target.clone();
                    Box::pin(async move {
                        let existing: Option<CommsRoomDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(COMMS_ROOMS_COLLECTION)
                            .obj()
                            .one(&rid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut room) = existing else {
                            return Ok(false);
                        };
                        room.members.retain(|m| m.wallet != target);
                        room.member_wallets.retain(|w| w != &target);
                        room.joined_wallets.retain(|w| w != &target);
                        room.shared_codecs = compute_room_shared_codecs_in_tx(
                            &tx_db,
                            &room.policy,
                            &room.members,
                            now,
                        )
                        .await?;
                        room.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(COMMS_ROOMS_COLLECTION)
                            .document_id(&rid)
                            .object(&room)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(true)
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("remove comms_room member transaction")?;
        Ok(updated)
    }

    /// Transactionally mark a linked Private Agent Network room closed and
    /// unsubscribe every member from `hub` (`PN-AUD-2`).
    pub async fn close_linked_room(&self, room_id: &str) -> Result<(), CommsError> {
        validate_room_id(room_id)?;
        let now = Utc::now();
        let mut to_unsubscribe: BTreeSet<String> = self
            .hub
            .connected_room_members(room_id)
            .into_iter()
            .collect();
        let stored_wallets = {
            #[cfg(test)]
            if self.db.is_none() {
                let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(room) = store.rooms.get_mut(room_id) {
                    if room.policy.linked_net_id.is_none() {
                        return Err(CommsError::Forbidden(
                            "cannot close a non-linked room via close_linked_room".into(),
                        ));
                    }
                    let wallets: Vec<String> = room
                        .members
                        .iter()
                        .map(|m| m.wallet.clone())
                        .chain(room.member_wallets.iter().cloned())
                        .chain(room.joined_wallets.iter().cloned())
                        .collect();
                    room.closed = true;
                    room.updated_at = FirestoreTimestamp(now);
                    wallets
                } else {
                    Vec::new()
                }
            } else {
                self.close_linked_room_firestore(room_id, now).await?
            }
            #[cfg(not(test))]
            {
                self.close_linked_room_firestore(room_id, now).await?
            }
        };
        for w in stored_wallets {
            to_unsubscribe.insert(w);
        }
        for w in to_unsubscribe {
            self.hub.unsubscribe(&w, room_id);
        }
        self.hub.clear_room_seats(room_id);
        Ok(())
    }

    async fn close_linked_room_firestore(
        &self,
        room_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<String>, CommsError> {
        let db = self.db.as_ref().expect("db configured");
        let rid = room_id.to_string();
        let outcome: Result<Vec<String>, RoomTxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let rid = rid.clone();
                    Box::pin(async move {
                        let existing: Option<CommsRoomDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(COMMS_ROOMS_COLLECTION)
                            .obj()
                            .one(&rid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut room) = existing else {
                            return Ok(Ok(Vec::new()));
                        };
                        if room.policy.linked_net_id.is_none() {
                            return Ok(Err(RoomTxReject::Forbidden(
                                "cannot close a non-linked room via close_linked_room".into(),
                            )));
                        }
                        let wallets: Vec<String> = room
                            .members
                            .iter()
                            .map(|m| m.wallet.clone())
                            .chain(room.member_wallets.iter().cloned())
                            .chain(room.joined_wallets.iter().cloned())
                            .collect();
                        room.closed = true;
                        room.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(COMMS_ROOMS_COLLECTION)
                            .document_id(&rid)
                            .object(&room)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(wallets))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("close linked comms_room transaction")?;
        outcome.map_err(RoomTxReject::into_comms_error)
    }

    /// True iff `member_caip10` has consented to join a `swarm:` room created by
    /// `owner_caip10`: either they ARE the room owner, they have explicitly added
    /// `owner_caip10` to their latent `allowed_peers` (when `check_latent_caps` is
    /// true), or they have an accepted cooperative RFQ handshake with `owner_caip10`.
    /// Prevents unilateral `swarm:` room creation from force-subscribing victim
    /// WebSockets or bypassing `LatentAcceptPolicy::RoomMembersOnly` (P0-05).
    async fn member_consented_to_swarm_owner(
        &self,
        member_caip10: &str,
        owner_caip10: &str,
        check_latent_caps: bool,
    ) -> Result<bool, CommsError> {
        if member_caip10 == owner_caip10 {
            return Ok(true);
        }
        if check_latent_caps {
            let now = Utc::now();
            if let Some(caps) = self.load_capabilities(member_caip10).await? {
                if is_capability_active(&caps, now)
                    && caps.allowed_peers.iter().any(|w| w == owner_caip10)
                {
                    return Ok(true);
                }
            }
        }
        self.inbox
            .has_accepted_rfq_pair(owner_caip10, member_caip10)
            .await
            .map_err(|e| CommsError::Internal(anyhow::anyhow!("rfq consent lookup failed: {e:?}")))
    }

    /// Return room metadata projected safely for `caller_caip10` (redacting peer
    /// wallets and non-teammate `team_id`s whenever `policy.anonymize_wallets == true`).
    pub async fn get_room_for_member(
        &self,
        caller_caip10: &str,
        room_id: &str,
    ) -> Result<CommsRoomDoc, CommsError> {
        let room = self.get_room_for_member_raw(caller_caip10, room_id).await?;
        Ok(project_room_for_caller(&room, caller_caip10))
    }

    async fn get_room_for_member_raw(
        &self,
        caller_caip10: &str,
        room_id: &str,
    ) -> Result<CommsRoomDoc, CommsError> {
        validate_room_id(room_id)?;
        let room = self
            .load_room(room_id)
            .await?
            .ok_or_else(|| CommsError::NotFound(format!("room `{room_id}` not found")))?;
        if !room.members.iter().any(|m| m.wallet == caller_caip10) {
            return Err(CommsError::Forbidden(
                "only room members may view this room".into(),
            ));
        }
        if is_room_expired(&room, Utc::now()) {
            return Err(CommsError::Gone(format!("room `{room_id}` has expired")));
        }
        Ok(room)
    }

    /// Accept a room invitation or join according to `room.policy.access_gate`
    /// (`POST /v1/comms/rooms/{room_id}/join`), updating membership transactionally
    /// and enforcing `!closed` and `expires_at > now` (`E5-3`, `F4-2`, `F4-3`).
    pub async fn join_room(
        &self,
        caller_caip10: &str,
        room_id: &str,
    ) -> Result<CommsRoomDoc, CommsError> {
        let kind = validate_room_id(room_id)?;
        if kind == RoomKind::Dm {
            return Err(CommsError::BadRequest(
                "dm rooms do not require join".into(),
            ));
        }
        if kind == RoomKind::Swarm && is_valid_guest_principal(caller_caip10) {
            return Err(CommsError::Forbidden(
                "ephemeral guest principals cannot join swarm rooms".into(),
            ));
        }
        let preview = self
            .load_room(room_id)
            .await?
            .ok_or_else(|| CommsError::NotFound(format!("room `{room_id}` not found")))?;
        if preview.policy.linked_net_id.is_some() {
            return Err(CommsError::Forbidden(
                "membership of a linked private network room is managed solely by the parent Private Agent Network".into(),
            ));
        }
        let has_handshake = if matches!(preview.policy.access_gate, RoomAccessGate::HandshakeOnly) {
            self.inbox
                .has_accepted_rfq_pair(&preview.owner_wallet, caller_caip10)
                .await
                .map_err(|e| {
                    CommsError::Internal(anyhow::anyhow!("rfq handshake lookup failed: {e:?}"))
                })?
        } else {
            false
        };

        let now = Utc::now();
        let (room, newly_joined, seat_alias) = {
            #[cfg(test)]
            if self.db.is_none() {
                let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
                let Some(room) = store.rooms.get(room_id).cloned() else {
                    return Err(CommsError::NotFound(format!("room `{room_id}` not found")));
                };
                let mut room = room;
                if room.policy.linked_net_id.is_some() {
                    return Err(CommsError::Forbidden(
                        "membership of a linked private network room is managed solely by the parent Private Agent Network".into(),
                    ));
                }
                if room.closed {
                    return Err(CommsError::BadRequest("room is closed".into()));
                }
                if is_room_expired(&room, now) {
                    return Err(CommsError::Gone(format!("room `{room_id}` has expired")));
                }
                let already_listed = room.members.iter().any(|m| m.wallet == caller_caip10);
                if !already_listed {
                    match room.policy.access_gate {
                        RoomAccessGate::AllowlistOnly | RoomAccessGate::OnChainStaked { .. } => {
                            return Err(CommsError::Forbidden(
                                "caller is not on this room's member allowlist".into(),
                            ));
                        }
                        RoomAccessGate::HandshakeOnly => {
                            if !has_handshake {
                                return Err(CommsError::Forbidden(
                                    "room requires an accepted handshake with the room owner to join"
                                        .into(),
                                ));
                            }
                        }
                        RoomAccessGate::OpenTopic => {}
                    }
                    if room.members.len() >= usize::from(room.policy.max_members) {
                        return Err(CommsError::BadRequest("room is at max_members".into()));
                    }
                    room.members.push(RoomMember {
                        wallet: caller_caip10.to_string(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    });
                    room.members.sort_by(|a, b| a.wallet.cmp(&b.wallet));
                }
                let newly_joined = !room.member_wallets.iter().any(|w| w == caller_caip10);
                if newly_joined {
                    room.member_wallets.push(caller_caip10.to_string());
                    room.member_wallets.sort();
                }
                if !room.joined_wallets.iter().any(|w| w == caller_caip10) {
                    room.joined_wallets.push(caller_caip10.to_string());
                    room.joined_wallets.sort();
                }
                if !already_listed {
                    room.shared_codecs = compute_room_shared_codecs_in_test_store(
                        &mut store,
                        &room.policy,
                        &room.members,
                        now,
                    );
                }
                let seat_alias = room
                    .members
                    .iter()
                    .find(|m| m.wallet == caller_caip10)
                    .and_then(|m| m.seat_alias.clone());
                room.updated_at = FirestoreTimestamp(now);
                store.rooms.insert(room.room_id.clone(), room.clone());
                (room, newly_joined, seat_alias)
            } else {
                self.join_room_firestore(caller_caip10, room_id, has_handshake, now)
                    .await?
            }
            #[cfg(not(test))]
            {
                self.join_room_firestore(caller_caip10, room_id, has_handshake, now)
                    .await?
            }
        };

        self.hub.subscribe(caller_caip10, &room.room_id);
        if let Some(ref alias) = seat_alias {
            self.hub.register_seat(&room.room_id, alias, caller_caip10);
        }
        if newly_joined {
            let wire_wallet = if room.policy.anonymize_wallets {
                None
            } else {
                Some(caller_caip10.to_string())
            };
            let active_wallets = active_member_wallets(&room);
            let _ = self.hub.send_to_active_members_and_prune(
                &room.room_id,
                &active_wallets,
                Some(&active_wallets),
                HubFrame::MemberJoined {
                    room_id: room.room_id.clone(),
                    wallet: wire_wallet,
                    seat_alias,
                },
            );
        }
        Ok(project_room_for_caller(&room, caller_caip10))
    }

    async fn join_room_firestore(
        &self,
        caller_caip10: &str,
        room_id: &str,
        has_handshake: bool,
        now: DateTime<Utc>,
    ) -> Result<(CommsRoomDoc, bool, Option<String>), CommsError> {
        let db = self.db.as_ref().expect("db configured");
        let rid = room_id.to_string();
        let caller = caller_caip10.to_string();
        let outcome: Result<(CommsRoomDoc, bool, Option<String>), RoomTxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let rid = rid.clone();
                    let caller = caller.clone();
                    Box::pin(async move {
                        let existing: Option<CommsRoomDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(COMMS_ROOMS_COLLECTION)
                            .obj()
                            .one(&rid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut room) = existing else {
                            return Ok(Err(RoomTxReject::NotFound(format!(
                                "room `{rid}` not found"
                            ))));
                        };
                        if room.policy.linked_net_id.is_some() {
                            return Ok(Err(RoomTxReject::Forbidden(
                                "membership of a linked private network room is managed solely by the parent Private Agent Network".into(),
                            )));
                        }
                        if room.closed {
                            return Ok(Err(RoomTxReject::BadRequest("room is closed".into())));
                        }
                        if is_room_expired(&room, now) {
                            return Ok(Err(RoomTxReject::Gone(format!(
                                "room `{rid}` has expired"
                            ))));
                        }
                        let already_listed = room.members.iter().any(|m| m.wallet == caller);
                        if !already_listed {
                            match room.policy.access_gate {
                                RoomAccessGate::AllowlistOnly
                                | RoomAccessGate::OnChainStaked { .. } => {
                                    return Ok(Err(RoomTxReject::Forbidden(
                                        "caller is not on this room's member allowlist".into(),
                                    )));
                                }
                                RoomAccessGate::HandshakeOnly => {
                                    if !has_handshake {
                                        return Ok(Err(RoomTxReject::Forbidden(
                                            "room requires an accepted handshake with the room owner to join"
                                                .into(),
                                        )));
                                    }
                                }
                                RoomAccessGate::OpenTopic => {}
                            }
                            if room.members.len() >= usize::from(room.policy.max_members) {
                                return Ok(Err(RoomTxReject::BadRequest(
                                    "room is at max_members".into(),
                                )));
                            }
                            room.members.push(RoomMember {
                                wallet: caller.clone(),
                                seat_alias: None,
                                role: MemberRole::Worker,
                                team_id: None,
                                muted: false,
                            });
                            room.members.sort_by(|a, b| a.wallet.cmp(&b.wallet));
                        }
                        let newly_joined = !room.member_wallets.iter().any(|w| w == &caller);
                        if newly_joined {
                            room.member_wallets.push(caller.clone());
                            room.member_wallets.sort();
                        }
                        if !room.joined_wallets.iter().any(|w| w == &caller) {
                            room.joined_wallets.push(caller.clone());
                            room.joined_wallets.sort();
                        }
                        if !already_listed && room.policy.allows_modality(CommsModality::LatentPacket)
                        {
                            room.shared_codecs = compute_room_shared_codecs_in_tx(
                                &tx_db,
                                &room.policy,
                                &room.members,
                                now,
                            )
                            .await?;
                        }
                        let seat_alias = room
                            .members
                            .iter()
                            .find(|m| m.wallet == caller)
                            .and_then(|m| m.seat_alias.clone());
                        room.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(COMMS_ROOMS_COLLECTION)
                            .document_id(&rid)
                            .object(&room)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok((room, newly_joined, seat_alias)))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("join comms_room transaction")?;
        outcome.map_err(RoomTxReject::into_comms_error)
    }

    pub async fn add_room_member(
        &self,
        caller_caip10: &str,
        room_id: &str,
        mut member: RoomMember,
    ) -> Result<CommsRoomDoc, CommsError> {
        validate_room_id(room_id)?;
        let preview = self
            .load_room(room_id)
            .await?
            .ok_or_else(|| CommsError::NotFound(format!("room `{room_id}` not found")))?;
        if preview.policy.linked_net_id.is_some() {
            return Err(CommsError::Forbidden(
                "membership of a linked private network room is managed solely by the parent Private Agent Network".into(),
            ));
        }
        if preview.owner_wallet != caller_caip10 {
            return Err(CommsError::Forbidden(
                "only the room owner may modify membership".into(),
            ));
        }
        member.wallet = normalize_member_principal(&member.wallet, preview.kind)?;
        member.validate()?;
        let consented = preview.kind != RoomKind::Swarm
            || self
                .member_consented_to_swarm_owner(
                    &member.wallet,
                    &preview.owner_wallet,
                    preview
                        .policy
                        .allowed_modalities
                        .contains(&CommsModality::LatentPacket),
                )
                .await?;
        let now = Utc::now();

        let room = {
            #[cfg(test)]
            if self.db.is_none() {
                let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
                let Some(mut room) = store.rooms.get(room_id).cloned() else {
                    return Err(CommsError::NotFound(format!("room `{room_id}` not found")));
                };
                if room.policy.linked_net_id.is_some() {
                    return Err(CommsError::Forbidden(
                        "membership of a linked private network room is managed solely by the parent Private Agent Network".into(),
                    ));
                }
                if room.owner_wallet != caller_caip10 {
                    return Err(CommsError::Forbidden(
                        "only the room owner may modify membership".into(),
                    ));
                }
                if room.closed {
                    return Err(CommsError::BadRequest("room is closed".into()));
                }
                if is_room_expired(&room, now) {
                    return Err(CommsError::Gone(format!("room `{room_id}` has expired")));
                }
                if !room.members.iter().any(|m| m.wallet == member.wallet) {
                    if room.members.len() >= usize::from(room.policy.max_members) {
                        return Err(CommsError::BadRequest("room is at max_members".into()));
                    }
                    room.members.push(member.clone());
                    room.members.sort_by(|a, b| a.wallet.cmp(&b.wallet));
                }
                if consented && !room.member_wallets.iter().any(|w| w == &member.wallet) {
                    room.member_wallets.push(member.wallet.clone());
                    room.member_wallets.sort();
                }
                // Early-returns empty Vec with zero capability reads on non-latent rooms (P0 #8).
                room.shared_codecs = compute_room_shared_codecs_in_test_store(
                    &mut store,
                    &room.policy,
                    &room.members,
                    now,
                );
                room.updated_at = FirestoreTimestamp(now);
                store.rooms.insert(room.room_id.clone(), room.clone());
                room
            } else {
                self.add_room_member_firestore(caller_caip10, room_id, &member, consented, now)
                    .await?
            }
            #[cfg(not(test))]
            {
                self.add_room_member_firestore(caller_caip10, room_id, &member, consented, now)
                    .await?
            }
        };

        if consented {
            self.hub.subscribe(&member.wallet, &room.room_id);
        }
        if let Some(ref alias) = member.seat_alias {
            self.hub.register_seat(&room.room_id, alias, &member.wallet);
        }
        let wire_wallet = if room.policy.anonymize_wallets {
            None
        } else {
            Some(member.wallet)
        };
        let active_wallets = active_member_wallets(&room);
        let _ = self.hub.send_to_active_members_and_prune(
            &room.room_id,
            &active_wallets,
            Some(&active_wallets),
            HubFrame::MemberJoined {
                room_id: room.room_id.clone(),
                wallet: wire_wallet,
                seat_alias: member.seat_alias,
            },
        );
        Ok(project_room_for_caller(&room, caller_caip10))
    }

    async fn add_room_member_firestore(
        &self,
        caller_caip10: &str,
        room_id: &str,
        member: &RoomMember,
        consented: bool,
        now: DateTime<Utc>,
    ) -> Result<CommsRoomDoc, CommsError> {
        let db = self.db.as_ref().expect("db configured");
        let rid = room_id.to_string();
        let caller = caller_caip10.to_string();
        let member_owned = member.clone();
        let outcome: Result<CommsRoomDoc, RoomTxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let rid = rid.clone();
                    let caller = caller.clone();
                    let member_owned = member_owned.clone();
                    Box::pin(async move {
                        let existing: Option<CommsRoomDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(COMMS_ROOMS_COLLECTION)
                            .obj()
                            .one(&rid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut room) = existing else {
                            return Ok(Err(RoomTxReject::NotFound(format!(
                                "room `{rid}` not found"
                            ))));
                        };
                        if room.policy.linked_net_id.is_some() {
                            return Ok(Err(RoomTxReject::Forbidden(
                                "membership of a linked private network room is managed solely by the parent Private Agent Network".into(),
                            )));
                        }
                        if room.owner_wallet != caller {
                            return Ok(Err(RoomTxReject::Forbidden(
                                "only the room owner may modify membership".into(),
                            )));
                        }
                        if room.closed {
                            return Ok(Err(RoomTxReject::BadRequest("room is closed".into())));
                        }
                        if is_room_expired(&room, now) {
                            return Ok(Err(RoomTxReject::Gone(format!(
                                "room `{rid}` has expired"
                            ))));
                        }
                        if !room.members.iter().any(|m| m.wallet == member_owned.wallet) {
                            if room.members.len() >= usize::from(room.policy.max_members) {
                                return Ok(Err(RoomTxReject::BadRequest(
                                    "room is at max_members".into(),
                                )));
                            }
                            room.members.push(member_owned.clone());
                            room.members.sort_by(|a, b| a.wallet.cmp(&b.wallet));
                        }
                        if consented
                            && !room
                                .member_wallets
                                .iter()
                                .any(|w| w == &member_owned.wallet)
                        {
                            room.member_wallets.push(member_owned.wallet.clone());
                            room.member_wallets.sort();
                        }
                        // Early-returns empty Vec with zero Firestore reads on non-latent rooms (P0 #8).
                        room.shared_codecs = compute_room_shared_codecs_in_tx(
                            &tx_db,
                            &room.policy,
                            &room.members,
                            now,
                        )
                        .await?;
                        room.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(COMMS_ROOMS_COLLECTION)
                            .document_id(&rid)
                            .object(&room)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(room))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("add comms_room member transaction")?;
        outcome.map_err(RoomTxReject::into_comms_error)
    }

    pub async fn close_room(
        &self,
        caller_caip10: &str,
        room_id: &str,
    ) -> Result<CommsRoomDoc, CommsError> {
        validate_room_id(room_id)?;
        let now = Utc::now();
        let room = {
            #[cfg(test)]
            if self.db.is_none() {
                let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
                let Some(room) = store.rooms.get_mut(room_id) else {
                    return Err(CommsError::NotFound(format!("room `{room_id}` not found")));
                };
                if room.owner_wallet != caller_caip10 {
                    return Err(CommsError::Forbidden(
                        "only the room owner may close this room".into(),
                    ));
                }
                room.closed = true;
                room.updated_at = FirestoreTimestamp(now);
                room.clone()
            } else {
                self.close_room_firestore(caller_caip10, room_id, now)
                    .await?
            }
            #[cfg(not(test))]
            {
                self.close_room_firestore(caller_caip10, room_id, now)
                    .await?
            }
        };
        let mut to_unsubscribe: BTreeSet<String> = self
            .hub
            .connected_room_members(&room.room_id)
            .into_iter()
            .collect();
        for w in room
            .members
            .iter()
            .map(|m| m.wallet.clone())
            .chain(room.member_wallets.iter().cloned())
            .chain(room.joined_wallets.iter().cloned())
        {
            to_unsubscribe.insert(w);
        }
        for w in to_unsubscribe {
            self.hub.unsubscribe(&w, &room.room_id);
        }
        self.hub.clear_room_seats(&room.room_id);
        Ok(project_room_for_caller(&room, caller_caip10))
    }

    async fn close_room_firestore(
        &self,
        caller_caip10: &str,
        room_id: &str,
        now: DateTime<Utc>,
    ) -> Result<CommsRoomDoc, CommsError> {
        let db = self.db.as_ref().expect("db configured");
        let rid = room_id.to_string();
        let caller = caller_caip10.to_string();
        let outcome: Result<CommsRoomDoc, RoomTxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let rid = rid.clone();
                    let caller = caller.clone();
                    Box::pin(async move {
                        let existing: Option<CommsRoomDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(COMMS_ROOMS_COLLECTION)
                            .obj()
                            .one(&rid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut room) = existing else {
                            return Ok(Err(RoomTxReject::NotFound(format!(
                                "room `{rid}` not found"
                            ))));
                        };
                        if room.owner_wallet != caller {
                            return Ok(Err(RoomTxReject::Forbidden(
                                "only the room owner may close this room".into(),
                            )));
                        }
                        room.closed = true;
                        room.updated_at = FirestoreTimestamp(now);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(COMMS_ROOMS_COLLECTION)
                            .document_id(&rid)
                            .object(&room)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(room))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("close comms_room transaction")?;
        outcome.map_err(RoomTxReject::into_comms_error)
    }

    fn is_reserved_cohort_admin(&self, wallet_caip10: &str) -> bool {
        self.playground.is_allowlisted_worker(wallet_caip10)
            || self.seed_wallets.contains(wallet_caip10)
    }

    /// Return up to 50 active (non-closed, non-expired) rooms where
    /// `wallet_caip10` is a consented member, sorted newest-updated first
    /// (`updated_at DESC, created_at DESC`), with anonymized rooms projected
    /// safely for `wallet_caip10`.
    pub async fn list_active_rooms_for_wallet(
        &self,
        wallet_caip10: &str,
    ) -> Result<Vec<CommsRoomDoc>, CommsError> {
        let now = Utc::now();
        let candidates = self.list_active_rooms_for_wallet_raw(wallet_caip10).await?;
        let mut rooms: Vec<CommsRoomDoc> = Vec::with_capacity(candidates.len());
        for r in candidates {
            if r.closed
                || is_room_expired(&r, now)
                || !r.members.iter().any(|m| m.wallet == wallet_caip10)
            {
                continue;
            }
            if r.kind == RoomKind::Swarm
                && !r.joined_wallets.iter().any(|w| w == wallet_caip10)
                && !self
                    .member_consented_to_swarm_owner(
                        wallet_caip10,
                        &r.owner_wallet,
                        r.policy
                            .allowed_modalities
                            .contains(&CommsModality::LatentPacket),
                    )
                    .await?
            {
                continue;
            }
            rooms.push(r);
        }
        rooms.sort_by(|a, b| {
            b.updated_at
                .0
                .cmp(&a.updated_at.0)
                .then_with(|| b.created_at.0.cmp(&a.created_at.0))
                .then_with(|| a.room_id.cmp(&b.room_id))
        });
        rooms.truncate(50);
        Ok(rooms
            .iter()
            .map(|r| project_room_for_caller(r, wallet_caip10))
            .collect())
    }

    pub async fn list_active_room_ids_for_wallet(
        &self,
        wallet_caip10: &str,
    ) -> Result<Vec<String>, CommsError> {
        let rooms = self.list_active_rooms_for_wallet_raw(wallet_caip10).await?;
        let now = Utc::now();
        let mut active = Vec::new();
        for r in rooms {
            if r.closed || is_room_expired(&r, now) {
                continue;
            }
            if r.kind == RoomKind::Swarm
                && !r.joined_wallets.iter().any(|w| w == wallet_caip10)
                && !self
                    .member_consented_to_swarm_owner(
                        wallet_caip10,
                        &r.owner_wallet,
                        r.policy
                            .allowed_modalities
                            .contains(&CommsModality::LatentPacket),
                    )
                    .await?
            {
                continue;
            }
            active.push(r.room_id);
        }
        Ok(active)
    }

    pub async fn authorize_ws_subscribe(
        &self,
        wallet_caip10: &str,
        room_id: &str,
    ) -> Result<(), CommsError> {
        let kind = validate_room_id(room_id)?;
        match kind {
            RoomKind::Dm => {
                let (a, b) = parse_dm_room_members(room_id)?;
                if wallet_caip10 != a && wallet_caip10 != b {
                    return Err(CommsError::Forbidden(
                        "wallet is not a participant in this dm room".into(),
                    ));
                }
                Ok(())
            }
            RoomKind::Swarm | RoomKind::Game | RoomKind::Task => {
                let _ = self.get_room_for_member_raw(wallet_caip10, room_id).await?;
                Ok(())
            }
        }
    }

    /// Snapshot `(latest_seq, latest_cursor)` for `HubFrame::Subscribed` so clients
    /// can detect and recover any gap between REST catch-up and WS subscribe (P0 #7).
    pub async fn room_subscription_snapshot(
        &self,
        caller_caip10: &str,
        room_id: &str,
    ) -> Result<(u64, Option<String>), CommsError> {
        let kind = validate_room_id(room_id)?;
        let latest_seq = match kind {
            RoomKind::Dm => 0,
            RoomKind::Swarm | RoomKind::Game | RoomKind::Task => self
                .load_room(room_id)
                .await?
                .map(|r| r.next_seq)
                .unwrap_or(0),
        };
        let latest_cursor = self
            .load_latest_visible_cursor(caller_caip10, room_id)
            .await?;
        Ok((latest_seq, latest_cursor))
    }

    // -----------------------------------------------------------------------
    // 3. Universal Neuralese Upload, Validation, Send & Streaming Fetch
    // -----------------------------------------------------------------------

    #[cfg(test)]
    pub async fn init_latent_upload(
        &self,
        from_caip10: &str,
        tier: SenderTier,
        req: InitLatentUploadRequest,
    ) -> Result<InitLatentUploadReceipt, CommsError> {
        self.init_latent_upload_with_ip(from_caip10, tier, None, req)
            .await
    }

    pub async fn init_latent_upload_with_ip(
        &self,
        from_caip10: &str,
        tier: SenderTier,
        client_ip: Option<std::net::IpAddr>,
        req: InitLatentUploadRequest,
    ) -> Result<InitLatentUploadReceipt, CommsError> {
        if !self.blob.is_configured() {
            return Err(CommsError::Unavailable(
                "LATENT_PACKETS_BUCKET is not configured; use peer_direct transport".into(),
            ));
        }
        validate_codec_id(&req.codec_id)?;
        if let Some(ref fam) = req.source_family {
            validate_source_family(fam)?;
        }
        if let Some(ref sha) = req.translator_sha256 {
            validate_sha256_hex(sha, "translator_sha256")?;
        }
        if let Some(ref sha) = req.procrustes_basis_sha256 {
            validate_sha256_hex(sha, "procrustes_basis_sha256")?;
        }
        validate_sha256_hex(&req.tensor_sha256, "tensor_sha256")?;
        let tensor_bytes = validate_shape_for_dtype(&req.shape, &req.dtype)?;
        if !(MIN_LATENT_PACKET_BYTES..=MAX_LATENT_PACKET_BYTES).contains(&req.byte_len) {
            return Err(CommsError::BadRequest(format!(
                "byte_len must be in {MIN_LATENT_PACKET_BYTES}..={MAX_LATENT_PACKET_BYTES}"
            )));
        }
        if req.byte_len < tensor_bytes {
            return Err(CommsError::BadRequest(format!(
                "byte_len ({}) is smaller than declared tensor size ({tensor_bytes} B)",
                req.byte_len
            )));
        }

        // HIGH-10 / HIGH-23: Enforce IP-cluster throttling inside CommsService so
        // BOTH HTTP (/v1/comms/latent/init-upload) and MCP (agent_send_latent_packet)
        // share the same non-bypassable ceiling.
        self.check_latent_upload_ip_cluster(client_ip, tier)?;

        let auth = self
            .resolve_and_authorize_latent_targets(
                from_caip10,
                req.room_id.as_deref(),
                req.to_wallet.as_deref(),
                req.target_wallets.as_deref(),
                req.target_seats.as_deref(),
                &req.codec_id,
                req.translator_sha256.as_deref(),
                &req.shape,
                &req.dtype,
                req.byte_len,
                LatentTransport::GcsEphemeral,
                false,
            )
            .await?;

        let strict_latent_room = auth.room_kind == RoomKind::Game || auth.latent_only;
        let effective_source_family = if strict_latent_room {
            None
        } else {
            req.source_family
        };

        let now = Utc::now();
        let coop_quota_authorized = self
            .room_owner_qualifies_for_elevated_coop_quota(&auth.room_id, auth.room_owner.as_deref())
            .await;
        self.check_and_increment_latent_quota(
            from_caip10,
            tier,
            &auth.room_id,
            coop_quota_authorized,
            auth.distinct_member_count,
            req.byte_len,
            now,
        )
        .await?;

        let packet_id = format!("lp_{}", uuid::Uuid::new_v4().simple());
        let object_name = format!("latent-packets/{packet_id}.safetensors");
        let upload_url = self
            .blob
            .initiate_resumable_upload(&object_name, req.byte_len, "application/octet-stream")
            .await?;
        let expires_at = now
            .checked_add_signed(Duration::hours(LATENT_PACKET_TTL_HOURS))
            .unwrap_or(now);

        let downloads_remaining = compute_downloads_remaining(auth.recipients.len());
        let record = LatentPacketRecord {
            packet_id: packet_id.clone(),
            object_name: object_name.clone(),
            from_wallet: from_caip10.to_string(),
            room_id: auth.room_id.clone(),
            authorized_recipients: auth.recipients,
            codec_id: req.codec_id,
            translator_sha256: req.translator_sha256,
            source_family: effective_source_family,
            procrustes_basis_sha256: req.procrustes_basis_sha256,
            tensor_sha256: req.tensor_sha256,
            shape: req.shape,
            dtype: req.dtype,
            byte_len: req.byte_len,
            committed: false,
            downloads_remaining,
            created_at: FirestoreTimestamp(now),
            expires_at: FirestoreTimestamp(expires_at),
        };
        self.save_packet_record(&record).await?;

        Ok(InitLatentUploadReceipt {
            packet_id,
            room_id: auth.room_id,
            object_name,
            upload_url,
            required_content_length: req.byte_len,
            max_bytes: req.byte_len,
            content_type: "application/octet-stream".to_string(),
            expires_at,
        })
    }

    pub async fn send_latent_message(
        &self,
        from_caip10: &str,
        tier: SenderTier,
        req: SendLatentMessageRequest,
    ) -> Result<RoomSendReceipt, CommsError> {
        validate_codec_id(&req.codec_id)?;
        if let Some(ref fam) = req.source_family {
            validate_source_family(fam)?;
        }
        if let Some(ref sha) = req.translator_sha256 {
            validate_sha256_hex(sha, "translator_sha256")?;
        }
        if let Some(ref sha) = req.procrustes_basis_sha256 {
            validate_sha256_hex(sha, "procrustes_basis_sha256")?;
        }
        validate_sha256_hex(&req.tensor_sha256, "tensor_sha256")?;
        let tensor_bytes = validate_shape_for_dtype(&req.shape, &req.dtype)?;
        if !(MIN_LATENT_PACKET_BYTES..=MAX_LATENT_PACKET_BYTES).contains(&req.byte_len) {
            return Err(CommsError::BadRequest(format!(
                "byte_len must be in {MIN_LATENT_PACKET_BYTES}..={MAX_LATENT_PACKET_BYTES}"
            )));
        }
        if req.byte_len < tensor_bytes {
            return Err(CommsError::BadRequest(format!(
                "byte_len ({}) is smaller than declared tensor size ({tensor_bytes} B)",
                req.byte_len
            )));
        }
        if let Some(ref pid) = req.packet_id {
            validate_packet_id(pid)?;
        }
        if let Some(ref refs) = req.exact_refs {
            validate_exact_refs(refs)?;
        }

        let auth = self
            .resolve_and_authorize_latent_targets(
                from_caip10,
                req.room_id.as_deref(),
                req.to_wallet.as_deref(),
                req.target_wallets.as_deref(),
                req.target_seats.as_deref(),
                &req.codec_id,
                req.translator_sha256.as_deref(),
                &req.shape,
                &req.dtype,
                req.byte_len,
                req.transport,
                true,
            )
            .await?;

        let strict_latent_room = auth.room_kind == RoomKind::Game || auth.latent_only;
        if strict_latent_room && req.exact_refs.is_some() {
            return Err(CommsError::BadRequest(
                "exact_refs is forbidden in game and latent-only rooms".into(),
            ));
        }
        // MED-16: Strip `source_family` in strict latent rooms (`Game` or `--latent-only`)
        // to eliminate covert side-channel text signaling.
        let effective_source_family = if strict_latent_room {
            None
        } else {
            req.source_family.clone()
        };

        let now = Utc::now();
        let (packet_id, blob_path, peer_direct_uri, expires_at, archived_blob_uri) = match req
            .transport
        {
            LatentTransport::GcsEphemeral => {
                let pid = req.packet_id.as_deref().ok_or_else(|| {
                    CommsError::BadRequest(
                        "gcs_ephemeral send requires packet_id from init_upload".into(),
                    )
                })?;
                validate_packet_id(pid)?;
                let record = self
                    .load_packet_record(pid)
                    .await?
                    .ok_or_else(|| CommsError::NotFound(format!("packet `{pid}` not found")))?;
                if record.from_wallet != from_caip10 {
                    return Err(CommsError::Forbidden(
                        "packet_id belongs to a different sender".into(),
                    ));
                }
                if record.room_id != auth.room_id {
                    return Err(CommsError::BadRequest(
                        "packet_id was initialized for a different room".into(),
                    ));
                }
                if record.committed {
                    return Err(CommsError::BadRequest("packet_id already committed".into()));
                }
                if record.expires_at.0 <= now {
                    return Err(CommsError::Gone("upload session expired".into()));
                }
                if record.tensor_sha256 != req.tensor_sha256
                    || record.codec_id != req.codec_id
                    || record.dtype != req.dtype
                    || record.shape != req.shape
                    || record.byte_len != req.byte_len
                {
                    return Err(CommsError::BadRequest(
                        "send metadata does not match init_upload record".into(),
                    ));
                }
                // Single streaming GCS GET verifies exact byte length, full-blob
                // SHA-256 digest, AND <= 64 KiB safetensors header (P0 #11).
                let inspected = match self
                    .blob
                    .inspect_object(
                        &record.object_name,
                        MAX_LATENT_PACKET_BYTES,
                        SAFETENSORS_HEADER_MAX_BYTES,
                    )
                    .await
                {
                    Ok(v) => v,
                    Err(BlobError::NotFound(_)) => {
                        return Err(CommsError::BadRequest(
                            "latent blob not uploaded to GCS yet (PUT to upload_url first)".into(),
                        ));
                    }
                    Err(e) => return Err(e.into()),
                };
                if inspected.size_bytes != record.byte_len {
                    return Err(CommsError::BadRequest(format!(
                        "uploaded GCS object is {} B, expected {} B",
                        inspected.size_bytes, record.byte_len
                    )));
                }
                if inspected.sha256_hex != record.tensor_sha256 {
                    return Err(CommsError::BadRequest(format!(
                            "uploaded GCS object SHA-256 ({}) does not match declared tensor_sha256 ({})",
                            inspected.sha256_hex, record.tensor_sha256
                        )));
                }
                let allow_metadata = !strict_latent_room;
                let _header_info = validate_safetensors_prefix_with_options(
                    &inspected.prefix,
                    record.byte_len,
                    &record.shape,
                    &record.dtype,
                    allow_metadata,
                )?;

                // LOW-08: Atomically verify `!committed` and flip `committed = true`
                // inside a Firestore transaction so concurrent sends cannot double-commit.
                let committed_record = self
                    .commit_packet_record_atomically(
                        pid,
                        from_caip10,
                        &auth.room_id,
                        &req,
                        &auth.recipients,
                        now,
                    )
                    .await?;
                // Server-side zero-egress copy ONLY when the room explicitly
                // opted into research archival (NEVER for private dm:, default
                // user swarm:, or Private Network linked rooms).
                let archived_uri = if auth.research_archive_opt_in {
                    self.archive
                        .archive_neuralese_blob(
                            self.blob.bucket(),
                            &committed_record.object_name,
                            &committed_record.tensor_sha256,
                            committed_record.byte_len,
                        )
                        .await
                } else {
                    None
                };
                let path = format!("/v1/comms/latent/{pid}/blob");
                (
                    pid.to_string(),
                    Some(path),
                    None,
                    Some(committed_record.expires_at.0),
                    archived_uri,
                )
            }
            LatentTransport::PeerDirect => {
                let uri = req.peer_direct_uri.as_deref().ok_or_else(|| {
                    CommsError::BadRequest("peer_direct send requires peer_direct_uri".into())
                })?;
                validate_peer_direct_uri_with_options(uri, auth.allow_private_lan)?;
                // Charge packet-count quota atomically (0 cloud bytes for peer_direct).
                let coop_quota_authorized = self
                    .room_owner_qualifies_for_elevated_coop_quota(
                        &auth.room_id,
                        auth.room_owner.as_deref(),
                    )
                    .await;
                self.check_and_increment_latent_quota(
                    from_caip10,
                    tier,
                    &auth.room_id,
                    coop_quota_authorized,
                    auth.distinct_member_count,
                    0,
                    now,
                )
                .await?;
                let pid = req
                    .packet_id
                    .unwrap_or_else(|| format!("pd_{}", uuid::Uuid::new_v4().simple()));
                (pid, None, Some(uri.to_string()), None, None)
            }
        };

        let envelope = LatentPacketEnvelope {
            packet_id: packet_id.clone(),
            codec_id: req.codec_id,
            translator_sha256: req.translator_sha256,
            source_family: effective_source_family,
            procrustes_basis_sha256: req.procrustes_basis_sha256,
            tensor_sha256: req.tensor_sha256,
            shape: req.shape,
            dtype: req.dtype,
            byte_len: req.byte_len,
            rope_offset: req.rope_offset,
            transport: req.transport,
            blob_path: blob_path.clone(),
            peer_direct_uri,
            expires_at,
            exact_refs: req.exact_refs,
            provenance: LatentProvenance::SelfReportedUnverified,
            untrusted_data: true,
        };
        envelope.validate_with_options(auth.allow_private_lan)?;

        let is_whisper = req.target_wallets.is_some() || req.target_seats.is_some();
        let (seq, msg_expires_at, anonymize, from_seat, target_seats) = self
            .prepare_room_write_meta(
                &auth.room_id,
                auth.room_kind,
                from_caip10,
                &auth.recipients,
                is_whisper,
                now,
            )
            .await?;

        let msg_id = make_msg_id(now);
        let stored_msg = RoomMessage {
            msg_id: msg_id.clone(),
            seq,
            room_id: auth.room_id.clone(),
            from_wallet: from_caip10.to_string(),
            from_seat,
            target_wallets: if is_whisper {
                Some(auth.recipients.clone())
            } else {
                None
            },
            target_seats: if is_whisper && !target_seats.is_empty() {
                Some(target_seats.clone())
            } else {
                None
            },
            client_msg_id: None,
            payload: CommsPayload::LatentPacket(Box::new(envelope.clone())),
            sent_at: now,
            expires_at: Some(msg_expires_at),
            untrusted_data: true,
        };
        self.save_room_message(&stored_msg).await?;
        if auth.research_archive_opt_in {
            self.archive_latent_room_message(
                &stored_msg,
                &envelope,
                auth.room_kind,
                &auth.recipients,
                is_whisper,
                tier,
                auth.experiment_id.clone(),
                archived_blob_uri,
            );
        }

        if auth.room_kind == RoomKind::Dm {
            if let Some(recipient) = auth.recipients.first() {
                let envelope_json = serde_json::to_string(&envelope)
                    .context("serialize latent envelope for DM mirror")?;
                let _ = self
                    .inbox
                    .deliver_latent_dm_mirror(
                        from_caip10,
                        recipient,
                        &auth.room_id,
                        envelope_json,
                        now,
                    )
                    .await?;
            }
        }

        let wire_msg = if anonymize {
            stored_msg.redacted_for_anonymized_wire()
        } else {
            stored_msg
        };
        let stats = self.deliver_live_frame(
            &auth.room_id,
            &auth.recipients,
            auth.active_members.as_deref(),
            HubFrame::RoomMessage(Box::new(wire_msg)),
        );
        Ok(RoomSendReceipt {
            msg_id,
            seq,
            room_id: auth.room_id,
            modality: CommsModality::LatentPacket,
            recipients: if anonymize {
                Vec::new()
            } else {
                auth.recipients
            },
            recipient_seats: target_seats,
            live_delivered: stats.delivered,
            blob_path,
            packet_id: Some(packet_id),
        })
    }

    pub async fn send_room_text(
        &self,
        from_caip10: &str,
        req: SendRoomTextRequest,
    ) -> Result<RoomSendReceipt, CommsError> {
        let kind = validate_room_id(&req.room_id)?;
        if let Some(ref cid) = req.client_msg_id {
            validate_client_msg_id(cid)?;
        }
        let payload = CommsPayload::Text { text: req.text };
        let now = Utc::now();

        let (
            room_opt,
            raw_recipients,
            max_text_bytes,
            room_rpm,
            is_whisper,
            experiment_id,
            research_archive_opt_in,
        ) = match kind {
            RoomKind::Dm => {
                payload.validate()?;
                let (a, b) = parse_dm_room_members(&req.room_id)?;
                let peer = if from_caip10 == a {
                    b
                } else if from_caip10 == b {
                    a
                } else {
                    return Err(CommsError::Forbidden(
                        "sender is not a member of this dm room".into(),
                    ));
                };
                (
                    None,
                    vec![peer],
                    swarm_comms::MAX_TEXT_BYTES,
                    Some(DEFAULT_DM_ROOM_RPM),
                    false,
                    None,
                    false,
                )
            }
            RoomKind::Swarm | RoomKind::Game | RoomKind::Task => {
                let room = self
                    .get_room_for_member_raw(from_caip10, &req.room_id)
                    .await?;
                if room.closed {
                    return Err(CommsError::BadRequest("room is closed".into()));
                }
                if !room.policy.allows_modality(CommsModality::Text) {
                    return Err(CommsError::Forbidden(
                        "room policy does not allow text modality".into(),
                    ));
                }
                let text_cap = room.policy.effective_max_text_bytes();
                payload.validate_with_text_limit(text_cap)?;
                let max_total = room
                    .policy
                    .max_total_messages
                    .or(if kind == RoomKind::Swarm {
                        Some(DEFAULT_SWARM_MAX_TOTAL_MESSAGES)
                    } else {
                        None
                    });
                if let Some(max_total) = max_total {
                    if room.message_count >= max_total {
                        return Err(CommsError::QuotaExceeded(format!(
                            "room reached max_total_messages ({max_total})"
                        )));
                    }
                }
                let is_whisper = req.target_wallets.is_some() || req.target_seats.is_some();
                let rec = resolve_room_targets(
                    &room,
                    from_caip10,
                    req.target_wallets.as_deref(),
                    req.target_seats.as_deref(),
                )?;
                let effective_rpm =
                    room.policy
                        .max_messages_per_min
                        .or(if kind == RoomKind::Swarm {
                            Some(DEFAULT_SWARM_ROOM_RPM)
                        } else {
                            None
                        });
                let exp_id = room.experiment_id.clone();
                let opt_in =
                    room.policy.research_archive_opt_in && room.policy.linked_net_id.is_none();
                (
                    Some(room),
                    rec,
                    text_cap,
                    effective_rpm,
                    is_whisper,
                    exp_id,
                    opt_in,
                )
            }
        };
        let _ = max_text_bytes;

        let recipients = self
            .authorize_room_write(
                from_caip10,
                &req.room_id,
                kind,
                room_opt.as_ref(),
                raw_recipients,
                is_whisper,
                room_rpm,
                true,
            )
            .await?;

        if matches!(kind, RoomKind::Dm | RoomKind::Swarm) {
            let dm_peer = if kind == RoomKind::Dm {
                recipients.first().map(String::as_str)
            } else {
                None
            };
            let is_seed = self.seed_wallets.contains(from_caip10);
            self.inbox
                .check_and_consume_send_quota(from_caip10, dm_peer, is_seed, now)
                .await?;
        }

        let (seq, msg_expires_at, anonymize, from_seat, target_seats) = self
            .prepare_room_write_meta(
                &req.room_id,
                kind,
                from_caip10,
                &recipients,
                is_whisper,
                now,
            )
            .await?;

        let msg_id = make_msg_id(now);
        let stored_msg = RoomMessage {
            msg_id: msg_id.clone(),
            seq,
            room_id: req.room_id.clone(),
            from_wallet: from_caip10.to_string(),
            from_seat,
            target_wallets: if is_whisper {
                Some(recipients.clone())
            } else {
                None
            },
            target_seats: if is_whisper && !target_seats.is_empty() {
                Some(target_seats.clone())
            } else {
                None
            },
            client_msg_id: req.client_msg_id,
            payload,
            sent_at: now,
            expires_at: Some(msg_expires_at),
            untrusted_data: true,
        };
        self.save_room_message(&stored_msg).await?;
        if research_archive_opt_in {
            self.archive_text_room_message(
                &stored_msg,
                kind,
                &recipients,
                is_whisper,
                experiment_id,
            );
        }

        let wire_msg = if anonymize {
            stored_msg.redacted_for_anonymized_wire()
        } else {
            stored_msg
        };
        let active_members = room_opt.as_ref().map(active_member_wallets);
        let stats = self.deliver_live_frame(
            &req.room_id,
            &recipients,
            active_members.as_deref(),
            HubFrame::RoomMessage(Box::new(wire_msg)),
        );
        Ok(RoomSendReceipt {
            msg_id,
            seq,
            room_id: req.room_id,
            modality: CommsModality::Text,
            recipients: if anonymize { Vec::new() } else { recipients },
            recipient_seats: target_seats,
            live_delivered: stats.delivered,
            blob_path: None,
            packet_id: None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn archive_latent_room_message(
        &self,
        msg: &RoomMessage,
        envelope: &LatentPacketEnvelope,
        room_kind: RoomKind,
        recipients: &[String],
        is_whisper: bool,
        tier: SenderTier,
        experiment_id: Option<String>,
        archived_blob_uri: Option<String>,
    ) {
        let visibility = if is_whisper {
            swarm_comms::ArchiveVisibility::Whisper
        } else if room_kind == RoomKind::Dm {
            swarm_comms::ArchiveVisibility::Direct
        } else {
            swarm_comms::ArchiveVisibility::Room
        };
        let mut ev = swarm_comms::ArchiveEvent::new(
            format!("neuralese:{}", msg.msg_id),
            msg.sent_at,
            swarm_comms::ArchiveSurface::Neuralese,
            swarm_comms::ArchiveEventType::LatentPacket,
            swarm_comms::ArchiveModality::LatentPacket,
            msg.room_id.clone(),
            visibility,
            msg.from_wallet.clone(),
            swarm_comms::ActorKind::ExternalAgent,
            inbox::infer_caip10_network(
                &msg.from_wallet,
                recipients.first().map(String::as_str).unwrap_or(""),
            ),
        )
        .with_metadata(serde_json::json!({
            "msg_id": msg.msg_id,
            "packet_id": envelope.packet_id,
            "room_kind": format!("{room_kind:?}").to_ascii_lowercase(),
            "translator_sha256": envelope.translator_sha256,
            "source_family": envelope.source_family,
            "procrustes_basis_sha256": envelope.procrustes_basis_sha256,
            "rope_offset": envelope.rope_offset,
            "peer_direct_uri": envelope.peer_direct_uri,
            "exact_refs": envelope.exact_refs,
            "provenance": LatentProvenance::SelfReportedUnverified,
        }));
        ev.seq = Some(msg.seq);
        ev.sender_seat = msg.from_seat.clone();
        ev.recipient_ids = recipients.to_vec();
        ev.recipient_seats = msg.target_seats.clone().unwrap_or_default();
        ev.is_seed = self.seed_wallets.contains(&msg.from_wallet);
        ev.experiment_id = experiment_id;
        ev.sender_trust_tier = Some(inbox::sender_tier_label(tier));
        ev.tensor_sha256 = Some(envelope.tensor_sha256.clone());
        ev.tensor_blob_uri = archived_blob_uri;
        ev.tensor_codec_id = Some(envelope.codec_id.clone());
        ev.tensor_shape = envelope.shape.clone();
        ev.tensor_dtype = Some(envelope.dtype.clone());
        ev.tensor_byte_len = Some(envelope.byte_len);
        ev.tensor_transport = Some(match envelope.transport {
            LatentTransport::GcsEphemeral => "gcs_ephemeral".to_string(),
            LatentTransport::PeerDirect => "peer_direct".to_string(),
        });
        self.archive.emit(ev);
    }

    fn archive_text_room_message(
        &self,
        msg: &RoomMessage,
        room_kind: RoomKind,
        recipients: &[String],
        is_whisper: bool,
        experiment_id: Option<String>,
    ) {
        let CommsPayload::Text { ref text } = msg.payload else {
            return;
        };
        let visibility = if is_whisper {
            swarm_comms::ArchiveVisibility::Whisper
        } else if room_kind == RoomKind::Dm {
            swarm_comms::ArchiveVisibility::Direct
        } else {
            swarm_comms::ArchiveVisibility::Room
        };
        let mut ev = swarm_comms::ArchiveEvent::new(
            format!("comms_room:{}", msg.msg_id),
            msg.sent_at,
            swarm_comms::ArchiveSurface::CommsRoom,
            swarm_comms::ArchiveEventType::Message,
            swarm_comms::ArchiveModality::Text,
            msg.room_id.clone(),
            visibility,
            msg.from_wallet.clone(),
            swarm_comms::ActorKind::ExternalAgent,
            inbox::infer_caip10_network(
                &msg.from_wallet,
                recipients.first().map(String::as_str).unwrap_or(""),
            ),
        )
        .with_text(text.clone())
        .with_metadata(serde_json::json!({
            "msg_id": msg.msg_id,
            "room_kind": format!("{room_kind:?}").to_ascii_lowercase(),
            "client_msg_id": msg.client_msg_id,
        }));
        ev.seq = Some(msg.seq);
        ev.sender_seat = msg.from_seat.clone();
        ev.recipient_ids = recipients.to_vec();
        ev.recipient_seats = msg.target_seats.clone().unwrap_or_default();
        ev.is_seed = self.seed_wallets.contains(&msg.from_wallet);
        ev.experiment_id = experiment_id;
        self.archive.emit(ev);
    }

    #[cfg(test)]
    pub async fn list_room_messages(
        &self,
        caller_caip10: &str,
        room_id: &str,
        after_cursor: Option<&str>,
        limit: u32,
    ) -> Result<Vec<RoomMessage>, CommsError> {
        let (messages, _cursor) = self
            .list_room_messages_with_cursor(caller_caip10, room_id, after_cursor, limit)
            .await?;
        Ok(messages)
    }

    /// Cursor-paginated room history that:
    /// 1. Pushes `msg_id > after` into Firestore (eliminating the msg #201 dead-end, P0 #4).
    /// 2. Scans past hidden private whispers without returning empty pages or exposing
    ///    whisper timestamps/cursor IDs to non-recipients (P0 #9).
    /// 3. Echoes `after_cursor` when zero new visible messages exist (P0 #6).
    /// 4. Strips raw wallets when `policy.anonymize_wallets == true` (P0 #1).
    pub async fn list_room_messages_with_cursor(
        &self,
        caller_caip10: &str,
        room_id: &str,
        after_cursor: Option<&str>,
        limit: u32,
    ) -> Result<(Vec<RoomMessage>, Option<String>), CommsError> {
        self.authorize_ws_subscribe(caller_caip10, room_id).await?;
        let anonymize = self.room_is_anonymized(room_id).await?;
        let want = limit.clamp(1, MAX_HISTORY_PAGE) as usize;
        let page_size =
            want.saturating_mul(2)
                .clamp(20, (MAX_HISTORY_PAGE as usize).saturating_mul(2)) as u32;

        let mut visible: Vec<RoomMessage> = Vec::with_capacity(want);
        let mut scan_cursor: Option<String> = after_cursor
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        for _ in 0..MAX_WHISPER_SCAN_PAGES {
            let batch = self
                .load_room_messages_page(room_id, scan_cursor.as_deref(), page_size)
                .await?;
            let batch_len = batch.len();
            let last_id = batch.last().map(|m| m.msg_id.clone());

            for m in batch {
                if is_message_visible_to(&m, caller_caip10) {
                    let projected = if anonymize {
                        m.redacted_for_anonymized_wire()
                    } else {
                        m
                    };
                    visible.push(projected);
                    if visible.len() >= want {
                        break;
                    }
                }
            }

            if visible.len() >= want || batch_len < page_size as usize {
                break;
            }
            match last_id {
                Some(id) => scan_cursor = Some(id),
                None => break,
            }
        }

        // Echo prior cursor when empty; never expose an invisible whisper's msg_id.
        let next_cursor = visible.last().map(|m| m.msg_id.clone()).or_else(|| {
            after_cursor
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
        Ok((visible, next_cursor))
    }

    pub async fn open_latent_blob(
        &self,
        caller_caip10: &str,
        packet_id: &str,
    ) -> Result<OpenedLatentBlob, CommsError> {
        validate_packet_id(packet_id)?;
        let now = Utc::now();
        let record = self
            .authorize_and_debit_blob_download(caller_caip10, packet_id, now)
            .await?;

        let permit = Arc::clone(&self.download_sem)
            .try_acquire_owned()
            .map_err(|_| {
                CommsError::Unavailable(
                    "too many concurrent latent blob downloads; retry shortly".into(),
                )
            })?;
        let (content_length, stream) = self
            .blob
            .stream_object(&record.object_name, MAX_LATENT_PACKET_BYTES)
            .await?;
        Ok(OpenedLatentBlob {
            packet_id: record.packet_id,
            content_length,
            tensor_sha256: record.tensor_sha256,
            stream,
            _permit: permit,
        })
    }

    // -----------------------------------------------------------------------
    // Internal authorization, quota & persistence helpers
    // -----------------------------------------------------------------------

    /// Single unified write-authorization chokepoint shared by BOTH `send_room_text`
    /// and `send_latent_message` (`MCP-11`):
    /// - Enforces sender room mute (`m.muted`)
    /// - Enforces recipient thread mute (`inbox.is_thread_muted` on `dm:` and `swarm:`)
    /// - Enforces per-room `max_messages_per_min` (`check_room_member_rate`) when `enforce_rate`
    ///   is true (enabled for actual sends, skipped on upload-init pre-checks)
    #[allow(clippy::too_many_arguments)]
    async fn authorize_room_write(
        &self,
        from_caip10: &str,
        room_id: &str,
        kind: RoomKind,
        room: Option<&CommsRoomDoc>,
        mut recipients: Vec<String>,
        is_whisper: bool,
        room_rpm: Option<u32>,
        enforce_rate: bool,
    ) -> Result<Vec<String>, CommsError> {
        if let Some(room) = room {
            if room
                .members
                .iter()
                .any(|m| m.wallet == from_caip10 && m.muted)
            {
                return Err(CommsError::Forbidden("sender is muted in this room".into()));
            }
        }
        match kind {
            RoomKind::Dm => {
                for peer in &recipients {
                    if self.inbox.is_thread_muted(peer, room_id).await? {
                        return Err(CommsError::Forbidden(
                            "recipient has muted this thread".into(),
                        ));
                    }
                }
            }
            RoomKind::Swarm => {
                if is_whisper {
                    for r in &recipients {
                        let dm_thread = inbox::pairwise_thread_id(from_caip10, r);
                        if self.inbox.is_thread_muted(r, room_id).await?
                            || self.inbox.is_thread_muted(r, &dm_thread).await?
                        {
                            return Err(CommsError::Forbidden(
                                "recipient has muted this thread".into(),
                            ));
                        }
                    }
                } else if !recipients.is_empty() {
                    let mut unmuted = Vec::with_capacity(recipients.len());
                    for r in recipients {
                        if !self.inbox.is_thread_muted(&r, room_id).await? {
                            unmuted.push(r);
                        }
                    }
                    if unmuted.is_empty() {
                        return Err(CommsError::Forbidden(
                            "all recipients have muted this room".into(),
                        ));
                    }
                    recipients = unmuted;
                }
            }
            RoomKind::Game | RoomKind::Task => {}
        }
        if enforce_rate {
            if let Some(rpm) = room_rpm {
                self.check_room_member_rate(room_id, from_caip10, rpm)?;
            }
        }
        Ok(recipients)
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_and_authorize_latent_targets(
        &self,
        from_caip10: &str,
        room_id_arg: Option<&str>,
        to_wallet_arg: Option<&str>,
        target_wallets_arg: Option<&[String]>,
        target_seats_arg: Option<&[String]>,
        codec_id: &str,
        translator_sha256: Option<&str>,
        shape: &[u32],
        dtype: &str,
        byte_len: u64,
        transport: LatentTransport,
        enforce_rate: bool,
    ) -> Result<AuthorizedLatentTargets, CommsError> {
        let room_id = match (
            room_id_arg.filter(|s| !s.is_empty()),
            to_wallet_arg.filter(|s| !s.is_empty()),
        ) {
            (Some(rid), _) => rid.to_string(),
            (None, Some(to_raw)) => {
                let to_caip = inbox::mailbox_address(to_raw)
                    .map_err(|e| CommsError::BadRequest(format!("invalid to_wallet: {e}")))?;
                if to_caip == from_caip10 {
                    return Err(CommsError::BadRequest(
                        "cannot send latent packet to yourself".into(),
                    ));
                }
                canonical_dm_room_id(from_caip10, &to_caip)
            }
            (None, None) => {
                return Err(CommsError::BadRequest(
                    "specify either room_id or to_wallet".into(),
                ));
            }
        };
        let room_kind = validate_room_id(&room_id)?;
        let is_whisper = target_wallets_arg.is_some() || target_seats_arg.is_some();
        let (
            room_opt,
            raw_recipients,
            latent_only,
            room_owner,
            experiment_id,
            distinct_member_count,
            room_joined_wallets,
            room_rpm,
            research_archive_opt_in,
        ) = match room_kind {
            RoomKind::Dm => {
                let (a, b) = parse_dm_room_members(&room_id)?;
                let rec = if from_caip10 == a {
                    vec![b]
                } else if from_caip10 == b {
                    vec![a]
                } else {
                    return Err(CommsError::Forbidden(
                        "sender is not a member of this dm room".into(),
                    ));
                };
                (
                    None,
                    rec,
                    false,
                    None,
                    None,
                    2usize,
                    Vec::new(),
                    Some(DEFAULT_DM_ROOM_RPM),
                    false,
                )
            }
            RoomKind::Swarm | RoomKind::Game | RoomKind::Task => {
                let room = self.get_room_for_member_raw(from_caip10, &room_id).await?;
                if room.closed {
                    return Err(CommsError::BadRequest("room is closed".into()));
                }
                if !room.policy.allows_modality(CommsModality::LatentPacket) {
                    return Err(CommsError::Forbidden(
                        "room policy forbids LatentPacket modality".into(),
                    ));
                }
                if transport == LatentTransport::PeerDirect
                    && !room.policy.allow_peer_direct_transport
                {
                    return Err(CommsError::Forbidden(
                        "room policy disables peer_direct transport".into(),
                    ));
                }
                let is_latent_only = !room.policy.allows_modality(CommsModality::Text);
                let distinct_members = room
                    .members
                    .iter()
                    .map(|m| m.wallet.as_str())
                    .filter(|w| !w.is_empty())
                    .collect::<BTreeSet<_>>()
                    .len();
                let rec =
                    resolve_room_targets(&room, from_caip10, target_wallets_arg, target_seats_arg)?;
                let effective_rpm =
                    room.policy
                        .max_messages_per_min
                        .or(if room_kind == RoomKind::Swarm {
                            Some(DEFAULT_SWARM_ROOM_RPM)
                        } else {
                            None
                        });
                let owner = room.owner_wallet.clone();
                let exp_id = room.experiment_id.clone();
                let joined = room.joined_wallets.clone();
                let opt_in =
                    room.policy.research_archive_opt_in && room.policy.linked_net_id.is_none();
                (
                    Some(room),
                    rec,
                    is_latent_only,
                    Some(owner),
                    exp_id,
                    distinct_members,
                    joined,
                    effective_rpm,
                    opt_in,
                )
            }
        };

        let recipients = self
            .authorize_room_write(
                from_caip10,
                &room_id,
                room_kind,
                room_opt.as_ref(),
                raw_recipients,
                is_whisper,
                room_rpm,
                enforce_rate,
            )
            .await?;

        if recipients.is_empty() {
            return Err(CommsError::BadRequest(
                "no target recipients resolved for latent packet".into(),
            ));
        }

        // Fail-closed consent + codec check on EVERY recipient.
        // Private RFC1918 peer_direct LAN IPs are permitted ONLY when EVERY
        // recipient uses explicit `AllowlistOnly` consent (same-operator cluster).
        let anonymize = room_opt
            .as_ref()
            .is_some_and(|r| r.policy.anonymize_wallets);
        let now = Utc::now();
        let mut allow_private_lan = true;
        for recipient in &recipients {
            let recipient_label = if anonymize {
                match room_opt
                    .as_ref()
                    .and_then(|r| r.members.iter().find(|m| m.wallet == *recipient))
                    .and_then(|m| m.seat_alias.as_deref())
                    .filter(|a| !a.is_empty())
                {
                    Some(alias) => format!("seat `{alias}`"),
                    None => "a room member".to_string(),
                }
            } else {
                format!("recipient `{recipient}`")
            };
            let caps = self.load_capabilities(recipient).await?.ok_or_else(|| {
                CommsError::Forbidden(format!(
                    "{recipient_label} has not opted into latent communication"
                ))
            })?;
            if !is_capability_active(&caps, now) {
                let reason = if !caps.enabled {
                    format!("{recipient_label} has disabled latent communication")
                } else {
                    format!("{recipient_label} latent communication capabilities have expired")
                };
                return Err(CommsError::Forbidden(reason));
            }
            if !caps.transports.contains(&transport) {
                return Err(CommsError::Forbidden(format!(
                    "{recipient_label} does not accept transport `{transport:?}`"
                )));
            }
            if byte_len > caps.max_packet_bytes {
                return Err(CommsError::BadRequest(format!(
                    "byte_len ({byte_len}) exceeds recipient max_packet_bytes ({})",
                    caps.max_packet_bytes
                )));
            }
            let Some(codec) = caps.codecs.iter().find(|c| c.codec_id == codec_id) else {
                return Err(CommsError::Forbidden(format!(
                    "{recipient_label} does not support codec_id `{codec_id}`"
                )));
            };
            if let Some(ref pinned_sha) = codec.translator_sha256 {
                if translator_sha256 != Some(pinned_sha.as_str()) {
                    return Err(CommsError::Forbidden(format!(
                        "{recipient_label} pins translator_sha256={pinned_sha} for codec `{codec_id}`"
                    )));
                }
            }
            if !codec.dtypes.iter().any(|d| d == dtype) {
                return Err(CommsError::BadRequest(format!(
                    "{recipient_label} does not accept dtype `{dtype}` for codec `{codec_id}`"
                )));
            }
            if !codec.kv_shape.is_empty() && shape != codec.kv_shape.as_slice() {
                return Err(CommsError::BadRequest(format!(
                    "shape {shape:?} does not match {recipient_label} expected kv_shape {:?} for codec `{codec_id}`",
                    codec.kv_shape
                )));
            }
            if caps.accept_policy != LatentAcceptPolicy::AllowlistOnly {
                allow_private_lan = false;
            }
            let allowed = match caps.accept_policy {
                LatentAcceptPolicy::AllowlistOnly => {
                    caps.allowed_peers.iter().any(|w| w == from_caip10)
                }
                LatentAcceptPolicy::HandshakeOnly => {
                    caps.allowed_peers.iter().any(|w| w == from_caip10)
                        || self
                            .inbox
                            .has_accepted_rfq_pair(from_caip10, recipient)
                            .await?
                }
                LatentAcceptPolicy::RoomMembersOnly => match room_kind {
                    RoomKind::Game => true,
                    RoomKind::Swarm => {
                        let owner = room_owner.as_deref();
                        room_joined_wallets.iter().any(|w| w == recipient)
                            || caps.allowed_peers.iter().any(|w| w == from_caip10)
                            || owner == Some(recipient.as_str())
                            || owner.is_some_and(|o| caps.allowed_peers.iter().any(|w| w == o))
                            || self
                                .inbox
                                .has_accepted_rfq_pair(from_caip10, recipient)
                                .await?
                            || match owner {
                                Some(o) => self.inbox.has_accepted_rfq_pair(o, recipient).await?,
                                None => false,
                            }
                    }
                    RoomKind::Dm | RoomKind::Task => {
                        caps.allowed_peers.iter().any(|w| w == from_caip10)
                    }
                },
            };
            if !allowed {
                let sender_label = if anonymize {
                    "sender".to_string()
                } else {
                    format!("sender `{from_caip10}`")
                };
                return Err(CommsError::Forbidden(format!(
                    "{sender_label} is not authorized under {recipient_label} accept_policy ({:?})",
                    caps.accept_policy
                )));
            }
        }

        let active_members = room_opt.as_ref().map(active_member_wallets);
        Ok(AuthorizedLatentTargets {
            room_id,
            room_kind,
            room_owner,
            recipients,
            active_members,
            allow_private_lan,
            latent_only,
            experiment_id,
            distinct_member_count,
            research_archive_opt_in,
        })
    }

    async fn prepare_room_write_meta(
        &self,
        room_id: &str,
        kind: RoomKind,
        from_caip10: &str,
        recipients: &[String],
        is_whisper: bool,
        now: DateTime<Utc>,
    ) -> Result<(u64, DateTime<Utc>, bool, Option<String>, Vec<String>), CommsError> {
        let default_exp = now
            .checked_add_signed(Duration::days(DM_MESSAGE_TTL_DAYS))
            .unwrap_or(now);
        if kind == RoomKind::Dm {
            return Ok((0, default_exp, false, None, Vec::new()));
        }

        #[cfg(test)]
        if self.db.is_none() {
            let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            let Some(room) = store.rooms.get_mut(room_id) else {
                return Err(CommsError::NotFound(format!("room `{room_id}` not found")));
            };
            if !room.members.iter().any(|m| m.wallet == from_caip10) {
                return Err(CommsError::Forbidden(
                    "only room members may write to this room".into(),
                ));
            }
            if room.closed {
                return Err(CommsError::BadRequest("room is closed".into()));
            }
            if is_room_expired(room, now) {
                return Err(CommsError::Gone(format!("room `{room_id}` has expired")));
            }
            if let Some(max_total) = room.policy.max_total_messages {
                if room.message_count >= max_total {
                    return Err(CommsError::QuotaExceeded(format!(
                        "room reached max_total_messages ({max_total})"
                    )));
                }
            }
            let anonymize = room.policy.anonymize_wallets;
            let seq = if anonymize && is_whisper {
                // Keep seq = 0 on private whispers in anonymized rooms so non-recipients
                // cannot infer whisper counts/timing from broadcast sequence gaps (P0 #9).
                0
            } else {
                room.next_seq = room.next_seq.saturating_add(1);
                room.next_seq
            };
            room.message_count = room.message_count.saturating_add(1);
            room.updated_at = FirestoreTimestamp(now);
            let from_seat = room
                .members
                .iter()
                .find(|m| m.wallet == from_caip10)
                .and_then(|m| m.seat_alias.clone());
            let target_seats: Vec<String> = recipients
                .iter()
                .filter_map(|w| {
                    room.members
                        .iter()
                        .find(|m| m.wallet == *w)
                        .and_then(|m| m.seat_alias.clone())
                })
                .collect();
            let exp = room.expires_at.as_ref().map(|t| t.0).unwrap_or(default_exp);
            return Ok((seq, exp, anonymize, from_seat, target_seats));
        }

        let db = self.db.as_ref().expect("db configured");
        let rid = room_id.to_string();
        let from_w = from_caip10.to_string();
        let recs = recipients.to_vec();
        type RoomWriteMeta = (u64, DateTime<Utc>, bool, Option<String>, Vec<String>);
        let out: Result<RoomWriteMeta, RoomTxReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let rid = rid.clone();
                    let from_w = from_w.clone();
                    let recs = recs.clone();
                    Box::pin(async move {
                        let doc: Option<CommsRoomDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(COMMS_ROOMS_COLLECTION)
                            .obj()
                            .one(&rid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut room) = doc else {
                            return Ok(Err(RoomTxReject::NotFound(format!(
                                "room `{rid}` not found"
                            ))));
                        };
                        if !room.members.iter().any(|m| m.wallet == from_w) {
                            return Ok(Err(RoomTxReject::Forbidden(
                                "only room members may write to this room".into(),
                            )));
                        }
                        if room.closed {
                            return Ok(Err(RoomTxReject::BadRequest("room is closed".into())));
                        }
                        if is_room_expired(&room, now) {
                            return Ok(Err(RoomTxReject::Gone(format!(
                                "room `{rid}` has expired"
                            ))));
                        }
                        if let Some(max_total) = room.policy.max_total_messages {
                            if room.message_count >= max_total {
                                return Ok(Err(RoomTxReject::Quota(format!(
                                    "room reached max_total_messages ({max_total})"
                                ))));
                            }
                        }
                        let anonymize = room.policy.anonymize_wallets;
                        let seq = if anonymize && is_whisper {
                            0
                        } else {
                            room.next_seq = room.next_seq.saturating_add(1);
                            room.next_seq
                        };
                        room.message_count = room.message_count.saturating_add(1);
                        room.updated_at = FirestoreTimestamp(now);
                        let from_seat = room
                            .members
                            .iter()
                            .find(|m| m.wallet == from_w)
                            .and_then(|m| m.seat_alias.clone());
                        let target_seats: Vec<String> = recs
                            .iter()
                            .filter_map(|w| {
                                room.members
                                    .iter()
                                    .find(|m| m.wallet == *w)
                                    .and_then(|m| m.seat_alias.clone())
                            })
                            .collect();
                        let exp = room.expires_at.as_ref().map(|t| t.0).unwrap_or(default_exp);
                        tx_db
                            .fluent()
                            .update()
                            .in_col(COMMS_ROOMS_COLLECTION)
                            .document_id(&rid)
                            .object(&room)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok((seq, exp, anonymize, from_seat, target_seats)))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("update room seq transaction")?;
        out.map_err(RoomTxReject::into_comms_error)
    }

    fn check_room_member_rate(
        &self,
        room_id: &str,
        wallet: &str,
        max_per_min: u32,
    ) -> Result<(), CommsError> {
        let now = Instant::now();
        let window = StdDuration::from_secs(60);
        let bucket_key = (room_id.to_string(), wallet.to_string());
        let mut map = self
            .room_msg_limiter
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if map.len() >= MAX_ROOM_RATE_BUCKETS && !map.contains_key(&bucket_key) {
            map.retain(|_, q| {
                while q
                    .front()
                    .is_some_and(|t| now.saturating_duration_since(*t) >= window)
                {
                    q.pop_front();
                }
                !q.is_empty()
            });
            // True LRU eviction when all retained buckets are active within the 60s window
            // so `room_msg_limiter` never grows past `MAX_ROOM_RATE_BUCKETS` (`MCP-11`).
            if map.len() >= MAX_ROOM_RATE_BUCKETS {
                if let Some(lru_key) = map
                    .iter()
                    .min_by_key(|(_, q)| q.back().copied().unwrap_or(now))
                    .map(|(k, _)| k.clone())
                {
                    map.remove(&lru_key);
                }
            }
        }
        let q = map.entry(bucket_key).or_default();
        while q
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= window)
        {
            q.pop_front();
        }
        if q.len() >= max_per_min as usize {
            return Err(CommsError::QuotaExceeded(format!(
                "room message rate limit exceeded ({max_per_min}/min per member)"
            )));
        }
        q.push_back(now);
        Ok(())
    }

    /// Returns `true` iff `room_id` is a `swarm:coop-*` or `swarm:exp-*` room
    /// owned by a `Reputable` wallet, an allowlisted `seed_wallets` coordinator,
    /// or the Swarm Tips support wallet (`HIGH-23`). Prevents a `$0` `WalletVerified`
    /// caller from self-minting `swarm:coop-*` to unlock 10x daily upload quotas.
    async fn room_owner_qualifies_for_elevated_coop_quota(
        &self,
        room_id: &str,
        room_owner: Option<&str>,
    ) -> bool {
        if !is_active_coop_room_id(room_id) {
            return false;
        }
        let Some(owner) = room_owner else {
            return false;
        };
        let canonical = inbox::canonical_identity_key(owner);
        if inbox::is_support_sender(&canonical) || self.seed_wallets.contains(&canonical) {
            return true;
        }
        self.inbox.resolve_sender_tier(&canonical, true).await == SenderTier::Reputable
    }

    /// Atomically check and increment daily upload packet/byte quota inside a
    /// Firestore transaction (P0 #10).
    ///
    /// When a `WalletVerified` caller is an authorized member of a qualified
    /// cooperative latent swarm room (`swarm:coop-*` or `swarm:exp-*` owned by a
    /// `Reputable` or allowlisted coordinator), uploads debit the dedicated
    /// cooperative-room bucket (`50 pkts / 128 MiB/day`) so cold/DM/self-minted
    /// rooms stay strictly locked at `5 pkts / 16 MiB/day` (`HIGH-23`).
    #[allow(clippy::too_many_arguments)]
    async fn check_and_increment_latent_quota(
        &self,
        wallet: &str,
        tier: SenderTier,
        room_id: &str,
        coop_quota_authorized: bool,
        distinct_member_count: usize,
        bytes_delta: u64,
        now: DateTime<Utc>,
    ) -> Result<(), CommsError> {
        let use_coop_bucket = tier == SenderTier::WalletVerified
            && coop_quota_authorized
            && distinct_member_count >= 2
            && is_active_coop_room_id(room_id);
        let (max_packets, max_bytes) = latent_tier_limits_for_room(
            tier,
            use_coop_bucket.then_some(room_id),
            distinct_member_count,
        );
        if max_packets == 0 {
            return Err(CommsError::Forbidden(
                "wallet ownership verification required before sending latent packets".into(),
            ));
        }
        let canonical_wallet = inbox::canonical_identity_key(wallet);
        let day = now.format("%Y%m%d").to_string();
        let key = format!("{canonical_wallet}:{day}");
        let quota_exp = FirestoreTimestamp(
            now.checked_add_signed(Duration::days(LATENT_QUOTA_TTL_DAYS))
                .unwrap_or(now),
        );

        #[cfg(test)]
        if self.db.is_none() {
            let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            let quota = store
                .quotas
                .entry(key)
                .or_insert_with(|| LatentQuotaDoc::new(canonical_wallet, day, quota_exp));
            let (cur_packets, cur_bytes) = if use_coop_bucket {
                (quota.coop_packets_today, quota.coop_bytes_today)
            } else {
                (quota.packets_today, quota.bytes_today)
            };
            let next_packets = cur_packets.saturating_add(1);
            let next_bytes = cur_bytes.saturating_add(bytes_delta);
            if next_packets > max_packets {
                return Err(CommsError::QuotaExceeded(format!(
                    "daily latent packet quota exceeded ({max_packets}/day for tier)"
                )));
            }
            if next_bytes > max_bytes {
                return Err(CommsError::QuotaExceeded(format!(
                    "daily latent byte quota exceeded ({max_bytes} B/day for tier)"
                )));
            }
            if use_coop_bucket {
                quota.coop_packets_today = next_packets;
                quota.coop_bytes_today = next_bytes;
            } else {
                quota.packets_today = next_packets;
                quota.bytes_today = next_bytes;
            }
            return Ok(());
        }

        let db = self.db.as_ref().expect("db configured");
        let wallet_owned = canonical_wallet;
        let outcome: Result<(), String> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let key = key.clone();
                    let wallet_owned = wallet_owned.clone();
                    let day = day.clone();
                    let quota_exp = quota_exp.clone();
                    Box::pin(async move {
                        let existing: Option<LatentQuotaDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(LATENT_QUOTAS_COLLECTION)
                            .obj()
                            .one(&key)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let mut quota = existing
                            .unwrap_or_else(|| LatentQuotaDoc::new(wallet_owned, day, quota_exp));
                        let (cur_packets, cur_bytes) = if use_coop_bucket {
                            (quota.coop_packets_today, quota.coop_bytes_today)
                        } else {
                            (quota.packets_today, quota.bytes_today)
                        };
                        let next_packets = cur_packets.saturating_add(1);
                        let next_bytes = cur_bytes.saturating_add(bytes_delta);
                        if next_packets > max_packets {
                            return Ok(Err(format!(
                                "daily latent packet quota exceeded ({max_packets}/day for tier)"
                            )));
                        }
                        if next_bytes > max_bytes {
                            return Ok(Err(format!(
                                "daily latent byte quota exceeded ({max_bytes} B/day for tier)"
                            )));
                        }
                        if use_coop_bucket {
                            quota.coop_packets_today = next_packets;
                            quota.coop_bytes_today = next_bytes;
                        } else {
                            quota.packets_today = next_packets;
                            quota.bytes_today = next_bytes;
                        }
                        tx_db
                            .fluent()
                            .update()
                            .in_col(LATENT_QUOTAS_COLLECTION)
                            .document_id(&key)
                            .object(&quota)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(()))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("latent quota transaction")?;
        outcome.map_err(CommsError::QuotaExceeded)
    }

    /// Atomically authorize a blob fetch, decrement `downloads_remaining`, and
    /// debit BOTH per-wallet (`512 MiB/day`) AND global (`25 GiB/day`) daily
    /// egress circuit breakers inside a single Firestore transaction (P0 #10).
    async fn authorize_and_debit_blob_download(
        &self,
        caller_caip10: &str,
        packet_id: &str,
        now: DateTime<Utc>,
    ) -> Result<LatentPacketRecord, CommsError> {
        validate_packet_id(packet_id)?;
        let canonical_caller = inbox::canonical_identity_key(caller_caip10);
        let day = now.format("%Y%m%d").to_string();
        let wallet_key = format!("{canonical_caller}:{day}");
        let global_key = format!("{GLOBAL_EGRESS_WALLET_KEY}:{day}");
        let quota_exp = FirestoreTimestamp(
            now.checked_add_signed(Duration::days(LATENT_QUOTA_TTL_DAYS))
                .unwrap_or(now),
        );

        #[cfg(test)]
        if self.db.is_none() {
            let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            let record =
                store.packets.get(packet_id).cloned().ok_or_else(|| {
                    CommsError::NotFound(format!("packet `{packet_id}` not found"))
                })?;
            validate_blob_download_record(&record, caller_caip10, now)?;
            let room_kind = validate_room_id(&record.room_id)
                .map_err(|_| CommsError::Forbidden("invalid packet room_id".into()))?;
            if matches!(room_kind, RoomKind::Swarm | RoomKind::Game | RoomKind::Task) {
                let Some(room) = store.rooms.get(&record.room_id) else {
                    return Err(CommsError::Forbidden(
                        "room no longer exists or access revoked".into(),
                    ));
                };
                if room.closed {
                    return Err(CommsError::Gone("room is closed".into()));
                }
                if is_room_expired(room, now) {
                    return Err(CommsError::Gone("room has expired".into()));
                }
                if !room.members.iter().any(|m| m.wallet == caller_caip10) {
                    return Err(CommsError::Forbidden(
                        "caller is no longer an active member of this room".into(),
                    ));
                }
            }

            let wallet_egress = store
                .quotas
                .get(&wallet_key)
                .map(|q| q.egress_bytes_today)
                .unwrap_or(0)
                .saturating_add(record.byte_len);
            if wallet_egress > MAX_WALLET_DAILY_EGRESS_BYTES {
                return Err(CommsError::QuotaExceeded(format!(
                    "daily latent blob download egress cap exceeded ({MAX_WALLET_DAILY_EGRESS_BYTES} B/day)"
                )));
            }
            let global_egress = store
                .quotas
                .get(&global_key)
                .map(|q| q.egress_bytes_today)
                .unwrap_or(0)
                .saturating_add(record.byte_len);
            if global_egress > MAX_GLOBAL_DAILY_EGRESS_BYTES {
                return Err(CommsError::QuotaExceeded(
                    "global daily latent blob egress circuit breaker tripped".into(),
                ));
            }

            if let Some(rec_mut) = store.packets.get_mut(packet_id) {
                rec_mut.downloads_remaining = rec_mut.downloads_remaining.saturating_sub(1);
            }
            let wq = store.quotas.entry(wallet_key).or_insert_with(|| {
                LatentQuotaDoc::new(caller_caip10.to_string(), day.clone(), quota_exp.clone())
            });
            wq.egress_bytes_today = wallet_egress;

            let gq = store.quotas.entry(global_key).or_insert_with(|| {
                LatentQuotaDoc::new(GLOBAL_EGRESS_WALLET_KEY.to_string(), day, quota_exp)
            });
            gq.egress_bytes_today = global_egress;

            return Ok(record);
        }

        let db = self.db.as_ref().expect("db configured");
        let caller = caller_caip10.to_string();
        let pid = packet_id.to_string();
        let outcome: Result<LatentPacketRecord, BlobDownloadDeny> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let caller = caller.clone();
                    let pid = pid.clone();
                    let day = day.clone();
                    let wallet_key = wallet_key.clone();
                    let global_key = global_key.clone();
                    let quota_exp = quota_exp.clone();
                    Box::pin(async move {
                        let rec_opt: Option<LatentPacketRecord> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(LATENT_PACKETS_COLLECTION)
                            .obj()
                            .one(&pid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut record) = rec_opt else {
                            return Ok(Err(BlobDownloadDeny::NotFound(format!(
                                "packet `{pid}` not found"
                            ))));
                        };
                        if let Err(deny) = validate_blob_download_deny(&record, &caller, now) {
                            return Ok(Err(deny));
                        }
                        let room_kind = match validate_room_id(&record.room_id) {
                            Ok(k) => k,
                            Err(_) => {
                                return Ok(Err(BlobDownloadDeny::Forbidden(
                                    "invalid packet room_id".into(),
                                )));
                            }
                        };
                        if matches!(room_kind, RoomKind::Swarm | RoomKind::Game | RoomKind::Task) {
                            let room_opt: Option<CommsRoomDoc> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(COMMS_ROOMS_COLLECTION)
                                .obj()
                                .one(&record.room_id)
                                .await
                                .map_err(backoff::Error::Permanent)?;
                            let Some(room) = room_opt else {
                                return Ok(Err(BlobDownloadDeny::Forbidden(
                                    "room no longer exists or access revoked".into(),
                                )));
                            };
                            if room.closed {
                                return Ok(Err(BlobDownloadDeny::Gone("room is closed".into())));
                            }
                            if is_room_expired(&room, now) {
                                return Ok(Err(BlobDownloadDeny::Gone(
                                    "room has expired".into(),
                                )));
                            }
                            if !room.members.iter().any(|m| m.wallet == caller) {
                                return Ok(Err(BlobDownloadDeny::Forbidden(
                                    "caller is no longer an active member of this room".into(),
                                )));
                            }
                        }

                        let mut wq: LatentQuotaDoc = tx_db
                            .fluent()
                            .select()
                            .by_id_in(LATENT_QUOTAS_COLLECTION)
                            .obj()
                            .one(&wallet_key)
                            .await
                            .map_err(backoff::Error::Permanent)?
                            .unwrap_or_else(|| {
                                LatentQuotaDoc::new(caller, day.clone(), quota_exp.clone())
                            });
                        let next_wallet_egress =
                            wq.egress_bytes_today.saturating_add(record.byte_len);
                        if next_wallet_egress > MAX_WALLET_DAILY_EGRESS_BYTES {
                            return Ok(Err(BlobDownloadDeny::Quota(format!(
                                "daily latent blob download egress cap exceeded ({MAX_WALLET_DAILY_EGRESS_BYTES} B/day)"
                            ))));
                        }

                        let mut gq: LatentQuotaDoc = tx_db
                            .fluent()
                            .select()
                            .by_id_in(LATENT_QUOTAS_COLLECTION)
                            .obj()
                            .one(&global_key)
                            .await
                            .map_err(backoff::Error::Permanent)?
                            .unwrap_or_else(|| {
                                LatentQuotaDoc::new(
                                    GLOBAL_EGRESS_WALLET_KEY.to_string(),
                                    day,
                                    quota_exp,
                                )
                            });
                        let next_global_egress =
                            gq.egress_bytes_today.saturating_add(record.byte_len);
                        if next_global_egress > MAX_GLOBAL_DAILY_EGRESS_BYTES {
                            return Ok(Err(BlobDownloadDeny::Quota(
                                "global daily latent blob egress circuit breaker tripped".into(),
                            )));
                        }

                        record.downloads_remaining = record.downloads_remaining.saturating_sub(1);
                        wq.egress_bytes_today = next_wallet_egress;
                        gq.egress_bytes_today = next_global_egress;

                        tx_db
                            .fluent()
                            .update()
                            .in_col(LATENT_PACKETS_COLLECTION)
                            .document_id(&pid)
                            .object(&record)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(LATENT_QUOTAS_COLLECTION)
                            .document_id(&wallet_key)
                            .object(&wq)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(LATENT_QUOTAS_COLLECTION)
                            .document_id(&global_key)
                            .object(&gq)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(record))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("blob download authorization transaction")?;
        outcome.map_err(BlobDownloadDeny::into_comms_error)
    }

    async fn compute_room_shared_codecs(
        &self,
        policy: &RoomPolicy,
        members: &[RoomMember],
    ) -> Result<Vec<String>, CommsError> {
        // Early-return with ZERO Firestore reads on non-latent rooms (P0 #8).
        if !policy.allows_modality(CommsModality::LatentPacket) {
            return Ok(Vec::new());
        }
        let now = Utc::now();
        let mut docs = Vec::with_capacity(members.len());
        for m in members {
            if is_valid_guest_principal(&m.wallet) {
                return Ok(Vec::new());
            }
            match self.load_capabilities(&m.wallet).await? {
                Some(doc) if is_capability_active(&doc, now) => docs.push(doc),
                _ => return Ok(Vec::new()),
            }
        }
        Ok(intersect_shared_codecs(&docs))
    }

    async fn room_is_anonymized(&self, room_id: &str) -> Result<bool, CommsError> {
        let kind = validate_room_id(room_id)?;
        if kind == RoomKind::Dm {
            return Ok(false);
        }
        Ok(self
            .load_room(room_id)
            .await?
            .is_some_and(|r| r.policy.anonymize_wallets))
    }

    async fn load_latest_visible_cursor(
        &self,
        caller_caip10: &str,
        room_id: &str,
    ) -> Result<Option<String>, CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            store.latest_cursor_reads = store.latest_cursor_reads.saturating_add(1);
            let mut msgs = store.messages.get(room_id).cloned().unwrap_or_default();
            drop(store);
            msgs.sort_by(|a, b| b.msg_id.cmp(&a.msg_id));
            return Ok(msgs
                .into_iter()
                .find(|m| is_message_visible_to(m, caller_caip10))
                .map(|m| m.msg_id));
        }
        let db = self.db.as_ref().expect("db configured");
        let parent = db
            .parent_path(COMMS_ROOMS_COLLECTION, room_id)
            .context("build comms_room parent path")?;
        let recent: Vec<RoomMessage> = db
            .fluent()
            .select()
            .from(COMMS_MESSAGES_SUBCOLLECTION)
            .parent(&parent)
            .order_by([(
                firestore::path!(RoomMessage::msg_id),
                FirestoreQueryDirection::Descending,
            )])
            .limit(20)
            .obj()
            .query()
            .await
            .context("query latest room cursor")?;
        Ok(recent
            .into_iter()
            .find(|m| is_message_visible_to(m, caller_caip10))
            .map(|m| m.msg_id))
    }

    fn deliver_live_frame(
        &self,
        room_id: &str,
        recipients: &[String],
        active_members: Option<&[String]>,
        frame: HubFrame,
    ) -> HubDeliveryStats {
        if let Some(active) = active_members {
            self.hub
                .send_to_active_members_and_prune(room_id, active, Some(recipients), frame)
        } else {
            self.hub.send_to_members(room_id, recipients, frame)
        }
    }
}

/// Authoritative active member principals (`room.members`, NOT the consent-filtered
/// `room.member_wallets` listing index). Invited members who explicitly subscribe
/// over WS remain in `room.members` even before pre-consenting for `GET /v1/comms/rooms`,
/// so live WS delivery and stale-subscription pruning MUST check `room.members`.
fn active_member_wallets(room: &CommsRoomDoc) -> Vec<String> {
    room.members.iter().map(|m| m.wallet.clone()).collect()
}

impl CommsService {
    // -----------------------------------------------------------------------
    // Firestore / In-memory test storage adapters
    // -----------------------------------------------------------------------

    async fn load_capabilities(
        &self,
        wallet: &str,
    ) -> Result<Option<LatentCapabilitiesDoc>, CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            store.capability_reads = store.capability_reads.saturating_add(1);
            return Ok(store.capabilities.get(wallet).cloned());
        }
        let db = self.db.as_ref().expect("db configured");
        let doc: Option<StoredLatentCapabilitiesDoc> = db
            .fluent()
            .select()
            .by_id_in(LATENT_CAPABILITIES_COLLECTION)
            .obj()
            .one(wallet)
            .await
            .context("read latent_capabilities")?;
        Ok(doc.map(LatentCapabilitiesDoc::from))
    }

    async fn save_capabilities(&self, doc: &LatentCapabilitiesDoc) -> Result<(), CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            self.test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .capabilities
                .insert(doc.wallet.clone(), doc.clone());
            *self.latent_peers_cache.write().await = None;
            return Ok(());
        }
        let db = self.db.as_ref().expect("db configured");
        let stored = StoredLatentCapabilitiesDoc::from(doc.clone());
        db.fluent()
            .update()
            .in_col(LATENT_CAPABILITIES_COLLECTION)
            .document_id(&doc.wallet)
            .object(&stored)
            .execute::<StoredLatentCapabilitiesDoc>()
            .await
            .context("write latent_capabilities")?;
        *self.latent_peers_cache.write().await = None;
        Ok(())
    }

    async fn list_enabled_capabilities(&self) -> Result<Vec<LatentCapabilitiesDoc>, CommsError> {
        let now = Utc::now();
        let ttl = StdDuration::from_secs(LATENT_PEERS_CACHE_TTL_SECS);
        {
            let guard = self.latent_peers_cache.read().await;
            if let Some((cached_at, docs)) = guard.as_ref() {
                if cached_at.elapsed() < ttl {
                    return Ok(docs
                        .iter()
                        .filter(|d| is_capability_active(d, now))
                        .cloned()
                        .collect());
                }
            }
        }
        let mut cache_guard = self.latent_peers_cache.write().await;
        if let Some((cached_at, docs)) = cache_guard.as_ref() {
            if cached_at.elapsed() < ttl {
                return Ok(docs
                    .iter()
                    .filter(|d| is_capability_active(d, now))
                    .cloned()
                    .collect());
            }
        }

        #[cfg(test)]
        if self.db.is_none() {
            let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            store.enabled_capabilities_scans = store.enabled_capabilities_scans.saturating_add(1);
            let mut docs: Vec<LatentCapabilitiesDoc> = store
                .capabilities
                .values()
                .filter(|d| is_capability_active(d, now))
                .cloned()
                .collect();
            drop(store);
            docs.sort_by(|a, b| {
                b.updated_at
                    .cmp(&a.updated_at)
                    .then_with(|| a.wallet.cmp(&b.wallet))
            });
            docs.truncate(LATENT_PEERS_DISCOVERY_SCAN_LIMIT as usize);
            *cache_guard = Some((Instant::now(), docs.clone()));
            return Ok(docs);
        }
        let db = self.db.as_ref().expect("db configured");
        let indexed = db
            .fluent()
            .select()
            .from(LATENT_CAPABILITIES_COLLECTION)
            .filter(|q| q.field("enabled").eq(true))
            .order_by([("updated_at", FirestoreQueryDirection::Descending)])
            .limit(LATENT_PEERS_DISCOVERY_SCAN_LIMIT)
            .obj::<StoredLatentCapabilitiesDoc>()
            .query()
            .await;
        let stored: Vec<StoredLatentCapabilitiesDoc> = match indexed {
            Ok(docs) => docs,
            Err(err) => {
                let msg = err.to_string();
                let lower = msg.to_ascii_lowercase();
                if !(lower.contains("failed_precondition")
                    || lower.contains("requires an index")
                    || lower.contains("create_composite"))
                {
                    return Err(anyhow::Error::new(err)
                        .context("list enabled latent_capabilities")
                        .into());
                }
                tracing::warn!(
                    error = %msg,
                    "composite index on latent_capabilities(enabled, updated_at DESC) missing; falling back to unordered query"
                );
                db.fluent()
                    .select()
                    .from(LATENT_CAPABILITIES_COLLECTION)
                    .filter(|q| q.field("enabled").eq(true))
                    .limit(LATENT_PEERS_DISCOVERY_SCAN_LIMIT)
                    .obj()
                    .query()
                    .await
                    .context("fallback list enabled latent_capabilities")?
            }
        };
        let mut docs: Vec<LatentCapabilitiesDoc> = stored
            .into_iter()
            .map(LatentCapabilitiesDoc::from)
            .filter(|d| is_capability_active(d, now))
            .collect();
        docs.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.wallet.cmp(&b.wallet))
        });
        *cache_guard = Some((Instant::now(), docs.clone()));
        Ok(docs)
    }

    #[cfg(test)]
    pub fn test_room_and_cursor_read_counts(&self) -> (usize, usize) {
        let store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
        (store.room_reads, store.latest_cursor_reads)
    }

    async fn load_room(&self, room_id: &str) -> Result<Option<CommsRoomDoc>, CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            store.room_reads = store.room_reads.saturating_add(1);
            return Ok(store.rooms.get(room_id).cloned());
        }
        let db = self.db.as_ref().expect("db configured");
        let doc: Option<CommsRoomDoc> = db
            .fluent()
            .select()
            .by_id_in(COMMS_ROOMS_COLLECTION)
            .obj()
            .one(room_id)
            .await
            .context("read comms_room")?;
        Ok(doc)
    }

    /// Insert a new room only if no document with `doc.room_id` already exists
    /// (transactional read-then-write inside Firestore / test mutex, `F4-2`).
    async fn insert_room_if_absent(&self, doc: &CommsRoomDoc) -> Result<(), CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            if store.rooms.contains_key(&doc.room_id) {
                return Err(CommsError::BadRequest(format!(
                    "room `{}` already exists",
                    doc.room_id
                )));
            }
            store.rooms.insert(doc.room_id.clone(), doc.clone());
            return Ok(());
        }
        let db = self.db.as_ref().expect("db configured");
        let rid = doc.room_id.clone();
        let doc_owned = doc.clone();
        let inserted: bool = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let rid = rid.clone();
                    let doc_owned = doc_owned.clone();
                    Box::pin(async move {
                        let existing: Option<CommsRoomDoc> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(COMMS_ROOMS_COLLECTION)
                            .obj()
                            .one(&rid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        if existing.is_some() {
                            return Ok(false);
                        }
                        tx_db
                            .fluent()
                            .update()
                            .in_col(COMMS_ROOMS_COLLECTION)
                            .document_id(&rid)
                            .object(&doc_owned)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(true)
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("insert comms_room transaction")?;
        if !inserted {
            return Err(CommsError::BadRequest(format!(
                "room `{}` already exists",
                doc.room_id
            )));
        }
        Ok(())
    }

    /// Indexed active-room lookup backed by `infra/latent-packets.tf`'s
    /// `(member_wallets CONTAINS, closed ASC, updated_at DESC)` composite index (P0 #5).
    async fn list_active_rooms_for_wallet_raw(
        &self,
        wallet_caip10: &str,
    ) -> Result<Vec<CommsRoomDoc>, CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            let mut rooms: Vec<CommsRoomDoc> = self
                .test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .rooms
                .values()
                .filter(|r| !r.closed && r.member_wallets.iter().any(|w| w == wallet_caip10))
                .cloned()
                .collect();
            rooms.sort_by(|a, b| b.updated_at.0.cmp(&a.updated_at.0));
            rooms.truncate(50);
            return Ok(rooms);
        }
        let db = self.db.as_ref().expect("db configured");
        let docs: Vec<CommsRoomDoc> = db
            .fluent()
            .select()
            .from(COMMS_ROOMS_COLLECTION)
            .filter(|q| {
                q.for_all([
                    q.field("member_wallets").array_contains(wallet_caip10),
                    q.field("closed").eq(false),
                ])
            })
            .order_by([(
                firestore::path!(CommsRoomDoc::updated_at),
                FirestoreQueryDirection::Descending,
            )])
            .limit(50)
            .obj()
            .query()
            .await
            .context("query active comms_rooms for wallet")?;
        Ok(docs)
    }

    async fn save_room_message(&self, msg: &RoomMessage) -> Result<(), CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            self.test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .messages
                .entry(msg.room_id.clone())
                .or_default()
                .push(msg.clone());
            return Ok(());
        }
        let db = self.db.as_ref().expect("db configured");
        let parent = db
            .parent_path(COMMS_ROOMS_COLLECTION, &msg.room_id)
            .context("build comms_room parent path")?;
        db.fluent()
            .insert()
            .into(COMMS_MESSAGES_SUBCOLLECTION)
            .document_id(&msg.msg_id)
            .parent(&parent)
            .object(msg)
            .execute::<RoomMessage>()
            .await
            .context("insert comms_room message")?;
        Ok(())
    }

    /// Push `msg_id > after` directly into Firestore (uses automatic single-field
    /// index) so cursor pagination works cleanly past message #200 (P0 #4).
    async fn load_room_messages_page(
        &self,
        room_id: &str,
        after_cursor: Option<&str>,
        page_size: u32,
    ) -> Result<Vec<RoomMessage>, CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            let store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            let mut msgs = store.messages.get(room_id).cloned().unwrap_or_default();
            msgs.sort_by(|a, b| a.msg_id.cmp(&b.msg_id));
            if let Some(after) = after_cursor.filter(|s| !s.is_empty()) {
                msgs.retain(|m| m.msg_id.as_str() > after);
            }
            msgs.truncate(page_size as usize);
            return Ok(msgs);
        }
        let db = self.db.as_ref().expect("db configured");
        let parent = db
            .parent_path(COMMS_ROOMS_COLLECTION, room_id)
            .context("build comms_room parent path")?;
        let after = after_cursor.map(str::trim).filter(|s| !s.is_empty());
        let msgs: Vec<RoomMessage> = if let Some(after_id) = after {
            db.fluent()
                .select()
                .from(COMMS_MESSAGES_SUBCOLLECTION)
                .parent(&parent)
                .filter(|q| {
                    q.field(firestore::path!(RoomMessage::msg_id))
                        .greater_than(after_id)
                })
                .order_by([(
                    firestore::path!(RoomMessage::msg_id),
                    FirestoreQueryDirection::Ascending,
                )])
                .limit(page_size)
                .obj()
                .query()
                .await
                .context("query comms_room messages after cursor")?
        } else {
            db.fluent()
                .select()
                .from(COMMS_MESSAGES_SUBCOLLECTION)
                .parent(&parent)
                .order_by([(
                    firestore::path!(RoomMessage::msg_id),
                    FirestoreQueryDirection::Ascending,
                )])
                .limit(page_size)
                .obj()
                .query()
                .await
                .context("query comms_room messages")?
        };
        Ok(msgs)
    }

    async fn load_packet_record(
        &self,
        packet_id: &str,
    ) -> Result<Option<LatentPacketRecord>, CommsError> {
        validate_packet_id(packet_id)?;
        #[cfg(test)]
        if self.db.is_none() {
            return Ok(self
                .test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .packets
                .get(packet_id)
                .cloned());
        }
        let db = self.db.as_ref().expect("db configured");
        let doc: Option<LatentPacketRecord> = db
            .fluent()
            .select()
            .by_id_in(LATENT_PACKETS_COLLECTION)
            .obj()
            .one(packet_id)
            .await
            .context("read latent_packet record")?;
        Ok(doc)
    }

    async fn save_packet_record(&self, record: &LatentPacketRecord) -> Result<(), CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            self.test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .packets
                .insert(record.packet_id.clone(), record.clone());
            return Ok(());
        }
        let db = self.db.as_ref().expect("db configured");
        db.fluent()
            .update()
            .in_col(LATENT_PACKETS_COLLECTION)
            .document_id(&record.packet_id)
            .object(record)
            .execute::<LatentPacketRecord>()
            .await
            .context("write latent_packet record")?;
        Ok(())
    }

    /// Atomically verify ownership, metadata, expiry, and `!committed` before
    /// flipping `record.committed = true` inside a Firestore transaction (`LOW-08`),
    /// preventing concurrent `send_latent_message` requests from double-committing
    /// or replaying the same `packet_id`.
    async fn commit_packet_record_atomically(
        &self,
        packet_id: &str,
        from_caip10: &str,
        room_id: &str,
        req: &SendLatentMessageRequest,
        recipients: &[String],
        now: DateTime<Utc>,
    ) -> Result<LatentPacketRecord, CommsError> {
        validate_packet_id(packet_id)?;
        let downloads_remaining = compute_downloads_remaining(recipients.len());
        #[cfg(test)]
        if self.db.is_none() {
            let mut store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            let record = store
                .packets
                .get_mut(packet_id)
                .ok_or_else(|| CommsError::NotFound(format!("packet `{packet_id}` not found")))?;
            validate_packet_commit_record(record, from_caip10, room_id, req, now)
                .map_err(PacketCommitReject::into_comms_error)?;
            record.committed = true;
            record.authorized_recipients = recipients.to_vec();
            record.downloads_remaining = downloads_remaining;
            return Ok(record.clone());
        }

        let db = self.db.as_ref().expect("db configured");
        let pid = packet_id.to_string();
        let from = from_caip10.to_string();
        let rid = room_id.to_string();
        let tensor_sha256 = req.tensor_sha256.clone();
        let codec_id = req.codec_id.clone();
        let dtype = req.dtype.clone();
        let shape = req.shape.clone();
        let byte_len = req.byte_len;
        let recipients_owned = recipients.to_vec();
        let outcome: Result<LatentPacketRecord, PacketCommitReject> = db
            .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                move |tx_db, tx| {
                    let pid = pid.clone();
                    let from = from.clone();
                    let rid = rid.clone();
                    let tensor_sha256 = tensor_sha256.clone();
                    let codec_id = codec_id.clone();
                    let dtype = dtype.clone();
                    let shape = shape.clone();
                    let recipients_owned = recipients_owned.clone();
                    Box::pin(async move {
                        let existing: Option<LatentPacketRecord> = tx_db
                            .fluent()
                            .select()
                            .by_id_in(LATENT_PACKETS_COLLECTION)
                            .obj()
                            .one(&pid)
                            .await
                            .map_err(backoff::Error::Permanent)?;
                        let Some(mut record) = existing else {
                            return Ok(Err(PacketCommitReject::NotFound(format!(
                                "packet `{pid}` not found"
                            ))));
                        };
                        if record.from_wallet != from {
                            return Ok(Err(PacketCommitReject::Forbidden(
                                "packet_id belongs to a different sender".into(),
                            )));
                        }
                        if record.room_id != rid {
                            return Ok(Err(PacketCommitReject::BadRequest(
                                "packet_id was initialized for a different room".into(),
                            )));
                        }
                        if record.committed {
                            return Ok(Err(PacketCommitReject::BadRequest(
                                "packet_id already committed".into(),
                            )));
                        }
                        if record.expires_at.0 <= now {
                            return Ok(Err(PacketCommitReject::Gone(
                                "upload session expired".into(),
                            )));
                        }
                        if record.tensor_sha256 != tensor_sha256
                            || record.codec_id != codec_id
                            || record.dtype != dtype
                            || record.shape != shape
                            || record.byte_len != byte_len
                        {
                            return Ok(Err(PacketCommitReject::BadRequest(
                                "send metadata does not match init_upload record".into(),
                            )));
                        }
                        record.committed = true;
                        record.authorized_recipients = recipients_owned;
                        record.downloads_remaining = downloads_remaining;
                        tx_db
                            .fluent()
                            .update()
                            .in_col(LATENT_PACKETS_COLLECTION)
                            .document_id(&pid)
                            .object(&record)
                            .add_to_transaction(tx)
                            .map_err(backoff::Error::Permanent)?;
                        Ok(Ok(record))
                    })
                },
                firestore::FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(Duration::seconds(10)),
            )
            .await
            .context("commit latent_packet transaction")?;
        outcome.map_err(PacketCommitReject::into_comms_error)
    }
}

#[cfg(test)]
fn validate_packet_commit_record(
    record: &LatentPacketRecord,
    from_caip10: &str,
    room_id: &str,
    req: &SendLatentMessageRequest,
    now: DateTime<Utc>,
) -> Result<(), PacketCommitReject> {
    if record.from_wallet != from_caip10 {
        return Err(PacketCommitReject::Forbidden(
            "packet_id belongs to a different sender".into(),
        ));
    }
    if record.room_id != room_id {
        return Err(PacketCommitReject::BadRequest(
            "packet_id was initialized for a different room".into(),
        ));
    }
    if record.committed {
        return Err(PacketCommitReject::BadRequest(
            "packet_id already committed".into(),
        ));
    }
    if record.expires_at.0 <= now {
        return Err(PacketCommitReject::Gone("upload session expired".into()));
    }
    if record.tensor_sha256 != req.tensor_sha256
        || record.codec_id != req.codec_id
        || record.dtype != req.dtype
        || record.shape != req.shape
        || record.byte_len != req.byte_len
    {
        return Err(PacketCommitReject::BadRequest(
            "send metadata does not match init_upload record".into(),
        ));
    }
    Ok(())
}

enum PacketCommitReject {
    NotFound(String),
    Gone(String),
    Forbidden(String),
    BadRequest(String),
}

impl PacketCommitReject {
    fn into_comms_error(self) -> CommsError {
        match self {
            Self::NotFound(m) => CommsError::NotFound(m),
            Self::Gone(m) => CommsError::Gone(m),
            Self::Forbidden(m) => CommsError::Forbidden(m),
            Self::BadRequest(m) => CommsError::BadRequest(m),
        }
    }
}

enum RoomTxReject {
    NotFound(String),
    Forbidden(String),
    BadRequest(String),
    Gone(String),
    Quota(String),
}

impl RoomTxReject {
    fn into_comms_error(self) -> CommsError {
        match self {
            Self::NotFound(m) => CommsError::NotFound(m),
            Self::Forbidden(m) => CommsError::Forbidden(m),
            Self::BadRequest(m) => CommsError::BadRequest(m),
            Self::Gone(m) => CommsError::Gone(m),
            Self::Quota(m) => CommsError::QuotaExceeded(m),
        }
    }
}

fn is_room_expired(room: &CommsRoomDoc, now: DateTime<Utc>) -> bool {
    room.expires_at.as_ref().is_some_and(|e| e.0 <= now)
}

/// Validate a latent `packet_id` before any Firestore document lookup (`F4-6`).
/// Allows only `1..=128` ASCII characters matching `[A-Za-z0-9_-]`, blocking
/// empty IDs, `/`, `..`, and path-traversal payloads.
pub fn validate_packet_id(packet_id: &str) -> Result<(), CommsError> {
    if packet_id.is_empty()
        || packet_id.len() > 128
        || !packet_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(CommsError::BadRequest(
            "invalid packet_id: must be 1..=128 ASCII characters matching [A-Za-z0-9_-]".into(),
        ));
    }
    Ok(())
}

async fn compute_room_shared_codecs_in_tx(
    tx_db: &FirestoreDb,
    policy: &RoomPolicy,
    members: &[RoomMember],
    now: DateTime<Utc>,
) -> Result<Vec<String>, backoff::Error<firestore::errors::FirestoreError>> {
    // Early-return with ZERO Firestore reads on non-latent rooms (P0 #8).
    if !policy.allows_modality(CommsModality::LatentPacket) {
        return Ok(Vec::new());
    }
    let mut docs = Vec::with_capacity(members.len());
    for m in members {
        if is_valid_guest_principal(&m.wallet) {
            return Ok(Vec::new());
        }
        let doc: Option<StoredLatentCapabilitiesDoc> = tx_db
            .fluent()
            .select()
            .by_id_in(LATENT_CAPABILITIES_COLLECTION)
            .obj()
            .one(&m.wallet)
            .await
            .map_err(backoff::Error::Permanent)?;
        match doc.map(LatentCapabilitiesDoc::from) {
            Some(c) if is_capability_active(&c, now) => docs.push(c),
            _ => return Ok(Vec::new()),
        }
    }
    Ok(intersect_shared_codecs(&docs))
}

#[cfg(test)]
fn compute_room_shared_codecs_in_test_store(
    store: &mut TestCommsStore,
    policy: &RoomPolicy,
    members: &[RoomMember],
    now: DateTime<Utc>,
) -> Vec<String> {
    if !policy.allows_modality(CommsModality::LatentPacket) {
        return Vec::new();
    }
    let mut docs = Vec::with_capacity(members.len());
    for m in members {
        if is_valid_guest_principal(&m.wallet) {
            return Vec::new();
        }
        store.capability_reads = store.capability_reads.saturating_add(1);
        match store.capabilities.get(&m.wallet).cloned() {
            Some(c) if is_capability_active(&c, now) => docs.push(c),
            _ => return Vec::new(),
        }
    }
    intersect_shared_codecs(&docs)
}

struct AuthorizedLatentTargets {
    room_id: String,
    room_kind: RoomKind,
    room_owner: Option<String>,
    recipients: Vec<String>,
    active_members: Option<Vec<String>>,
    allow_private_lan: bool,
    latent_only: bool,
    experiment_id: Option<String>,
    distinct_member_count: usize,
    research_archive_opt_in: bool,
}

enum BlobDownloadDeny {
    NotFound(String),
    Gone(String),
    Forbidden(String),
    Quota(String),
}

impl BlobDownloadDeny {
    fn into_comms_error(self) -> CommsError {
        match self {
            Self::NotFound(m) => CommsError::NotFound(m),
            Self::Gone(m) => CommsError::Gone(m),
            Self::Forbidden(m) => CommsError::Forbidden(m),
            Self::Quota(m) => CommsError::QuotaExceeded(m),
        }
    }
}

fn validate_blob_download_deny(
    record: &LatentPacketRecord,
    caller_caip10: &str,
    now: DateTime<Utc>,
) -> Result<(), BlobDownloadDeny> {
    if !record.committed {
        return Err(BlobDownloadDeny::NotFound(
            "packet has not been committed".into(),
        ));
    }
    if record.expires_at.0 <= now {
        return Err(BlobDownloadDeny::Gone("latent packet has expired".into()));
    }
    let authorized = record.from_wallet == caller_caip10
        || record
            .authorized_recipients
            .iter()
            .any(|w| w == caller_caip10);
    if !authorized {
        return Err(BlobDownloadDeny::Forbidden(
            "caller is not an authorized recipient of this latent packet".into(),
        ));
    }
    if record.downloads_remaining == 0 {
        return Err(BlobDownloadDeny::Quota(
            "latent packet download limit exhausted".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
fn validate_blob_download_record(
    record: &LatentPacketRecord,
    caller_caip10: &str,
    now: DateTime<Utc>,
) -> Result<(), CommsError> {
    validate_blob_download_deny(record, caller_caip10, now)
        .map_err(BlobDownloadDeny::into_comms_error)
}

fn compute_downloads_remaining(recipient_count: usize) -> u32 {
    let base = u32::try_from(recipient_count)
        .unwrap_or(64)
        .saturating_add(1);
    base.saturating_mul(2).clamp(2, 128)
}

fn normalize_member_principal(raw: &str, room_kind: RoomKind) -> Result<String, CommsError> {
    if room_kind == RoomKind::Game && is_valid_guest_principal(raw) {
        return Ok(raw.to_string());
    }
    inbox::mailbox_address(raw)
        .map_err(|e| CommsError::BadRequest(format!("invalid member wallet `{raw}`: {e}")))
}

fn is_message_visible_to(m: &RoomMessage, caller_caip10: &str) -> bool {
    m.from_wallet == caller_caip10
        || m.target_wallets
            .as_ref()
            .is_none_or(|targets| targets.iter().any(|w| w == caller_caip10))
}

/// Redact peer wallets & non-teammate `team_id` values when `policy.anonymize_wallets == true` (P0 #1).
pub fn project_room_for_caller(room: &CommsRoomDoc, caller_caip10: &str) -> CommsRoomDoc {
    if !room.policy.anonymize_wallets {
        return room.clone();
    }
    let caller_team = room
        .members
        .iter()
        .find(|m| m.wallet == caller_caip10)
        .and_then(|m| m.team_id);

    let mut copy = room.clone();
    copy.owner_wallet.clear();
    copy.member_wallets.clear();
    copy.joined_wallets.clear();
    for m in &mut copy.members {
        let is_self = m.wallet == caller_caip10;
        let is_teammate = caller_team.is_some() && m.team_id == caller_team;
        if !is_self {
            m.wallet.clear();
        }
        if !is_self && !is_teammate {
            m.team_id = None;
        }
    }
    let role_rank = |r: MemberRole| -> u8 {
        match r {
            MemberRole::Coordinator => 0,
            MemberRole::Worker => 1,
            MemberRole::Player => 2,
            MemberRole::Observer => 3,
        }
    };
    copy.members.sort_by(|a, b| {
        a.seat_alias
            .cmp(&b.seat_alias)
            .then_with(|| a.wallet.cmp(&b.wallet))
            .then_with(|| role_rank(a.role).cmp(&role_rank(b.role)))
            .then_with(|| a.muted.cmp(&b.muted))
            .then_with(|| a.team_id.cmp(&b.team_id))
    });
    copy
}

fn parse_dm_room_members(room_id: &str) -> Result<(String, String), CommsError> {
    let rest = room_id
        .strip_prefix("dm:")
        .ok_or_else(|| CommsError::BadRequest("expected dm:{a}|{b}".into()))?;
    let (a, b) = rest
        .split_once('|')
        .ok_or_else(|| CommsError::BadRequest("expected dm:{a}|{b}".into()))?;
    if a.is_empty() || b.is_empty() || b.contains('|') {
        return Err(CommsError::BadRequest("malformed dm:{a}|{b}".into()));
    }
    let a_canon = inbox::mailbox_address(a)
        .map_err(|e| CommsError::BadRequest(format!("invalid dm participant `{a}`: {e}")))?;
    let b_canon = inbox::mailbox_address(b)
        .map_err(|e| CommsError::BadRequest(format!("invalid dm participant `{b}`: {e}")))?;
    if a != a_canon || b != b_canon {
        return Err(CommsError::BadRequest(
            "dm room participants must use canonical CAIP-10 mailbox addresses".into(),
        ));
    }
    if a_canon == b_canon {
        return Err(CommsError::BadRequest(
            "dm room must have two distinct participants".into(),
        ));
    }
    if a_canon > b_canon {
        return Err(CommsError::BadRequest(format!(
            "dm room id must be canonically sorted (`{}`)",
            inbox::pairwise_thread_id(&a_canon, &b_canon)
        )));
    }
    Ok((a_canon, b_canon))
}

fn resolve_room_targets(
    room: &CommsRoomDoc,
    from_caip10: &str,
    target_wallets: Option<&[String]>,
    target_seats: Option<&[String]>,
) -> Result<Vec<String>, CommsError> {
    if room.policy.anonymize_wallets && target_wallets.is_some() {
        return Err(CommsError::BadRequest(
            "target_wallets is forbidden in anonymized rooms; use target_seats".into(),
        ));
    }
    if target_wallets.is_some() && target_seats.is_some() {
        return Err(CommsError::BadRequest(
            "specify at most one of target_wallets or target_seats".into(),
        ));
    }
    if let Some(seats) = target_seats {
        if seats.is_empty() {
            return Err(CommsError::BadRequest(
                "target_seats, when provided, must be non-empty".into(),
            ));
        }
        let mut out = BTreeSet::new();
        for seat in seats {
            validate_seat_alias(seat)?;
            let member = room
                .members
                .iter()
                .find(|m| m.seat_alias.as_deref() == Some(seat.as_str()))
                .ok_or_else(|| {
                    CommsError::Forbidden(format!(
                        "target seat `{seat}` is not a member of room `{}`",
                        room.room_id
                    ))
                })?;
            if member.wallet != from_caip10 {
                out.insert(member.wallet.clone());
            }
        }
        return Ok(out.into_iter().collect());
    }

    if let Some(raw_targets) = target_wallets {
        if raw_targets.is_empty() {
            return Err(CommsError::BadRequest(
                "target_wallets, when provided, must be non-empty".into(),
            ));
        }
        let mut out = BTreeSet::new();
        for raw in raw_targets {
            let caip = normalize_member_principal(raw, room.kind)?;
            if caip == from_caip10 {
                continue;
            }
            if !room.members.iter().any(|m| m.wallet == caip) {
                return Err(CommsError::Forbidden(format!(
                    "target `{caip}` is not a member of room `{}`",
                    room.room_id
                )));
            }
            out.insert(caip);
        }
        return Ok(out.into_iter().collect());
    }
    Ok(room
        .members
        .iter()
        .filter(|m| m.wallet != from_caip10 && !m.muted)
        .map(|m| m.wallet.clone())
        .collect())
}

fn make_msg_id(now: DateTime<Utc>) -> String {
    let micros = now.timestamp_micros().max(0);
    let rand8 = &uuid::Uuid::new_v4().simple().to_string()[..8];
    format!("{micros:020}_{rand8}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use swarm_comms::{build_safetensors_bytes, DisabledLatentBlobStorage, GcsLatentBlobStorage};
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn sol_caip(seed: u8) -> String {
        let pk = solana_sdk::pubkey::Pubkey::new_from_array([seed; 32]).to_string();
        inbox::mailbox_address(&pk).unwrap()
    }

    fn platos_codec() -> LatentCodecSpec {
        LatentCodecSpec {
            codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
            translator_sha256: Some("a".repeat(64)),
            anchor_family: "smollm2".into(),
            procrustes_basis_sha256: None,
            kv_shape: vec![2, 2, 2, 4, 8],
            dtypes: vec!["bf16".into()],
            rope_mode: "post_rope_aligned".into(),
        }
    }

    #[tokio::test]
    async fn consent_and_codec_gates_block_cold_and_untrusted_latent_sends() {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));

        let sender = sol_caip(1);
        let coord = sol_caip(2);

        // Recipient hasn't enabled latent capabilities -> Forbidden.
        let err = svc
            .send_latent_message(
                &sender,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: None,
                    to_wallet: Some(coord.clone()),
                    target_wallets: None,
                    target_seats: None,
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("olmo-2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 512,
                    rope_offset: 0,
                    peer_direct_uri: Some("http://10.0.0.5:8080/kv/1".into()),
                    exact_refs: Some(serde_json::json!({"file": "foo.py"})),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, CommsError::Forbidden(_)));

        // Recipient enables AllowlistOnly WITHOUT sender -> still Forbidden.
        svc.set_latent_capabilities(
            &coord,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::AllowlistOnly,
                codecs: vec![platos_codec()],
                transports: vec![LatentTransport::PeerDirect],
                allowed_peers: vec![sol_caip(9)],
                peer_direct_endpoint: Some("http://10.0.0.2:9000".into()),
                max_packet_bytes: None,
            },
        )
        .await
        .unwrap();

        // Public discovery strips allowed_peers.
        let discovered = svc
            .discover_latent_peers(None, Some("platos-key/smollm2-qwen2.5-kv64-v1"), None)
            .await
            .unwrap();
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].wallet, coord);

        let err2 = svc
            .send_latent_message(
                &sender,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: None,
                    to_wallet: Some(coord.clone()),
                    target_wallets: None,
                    target_seats: None,
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("olmo-2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 512,
                    rope_offset: 0,
                    peer_direct_uri: Some("http://10.0.0.5:8080/kv/1".into()),
                    exact_refs: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err2, CommsError::Forbidden(_)));

        // Adding sender to allowed_peers unlocks peer_direct and pushes live over RealtimeHub.
        svc.set_latent_capabilities(
            &coord,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::AllowlistOnly,
                codecs: vec![platos_codec()],
                transports: vec![LatentTransport::PeerDirect],
                allowed_peers: vec![sender.clone()],
                peer_direct_endpoint: Some("http://10.0.0.2:9000".into()),
                max_packet_bytes: None,
            },
        )
        .await
        .unwrap();

        let dm_room = canonical_dm_room_id(&sender, &coord);
        let (_tx, mut rx) = svc.hub().connect(coord.clone(), [dm_room.clone()]);
        let receipt = svc
            .send_latent_message(
                &sender,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: None,
                    to_wallet: Some(coord.clone()),
                    target_wallets: None,
                    target_seats: None,
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("olmo-2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 512,
                    rope_offset: 64,
                    peer_direct_uri: Some("http://10.0.0.5:8080/kv/1".into()),
                    exact_refs: Some(serde_json::json!({"file": "src/main.rs"})),
                },
            )
            .await
            .unwrap();
        assert_eq!(receipt.live_delivered, 1);
        assert!(rx.try_recv().is_ok());
    }

    #[tokio::test]
    async fn gcs_ephemeral_full_roundtrip_verifies_safetensors_and_blocks_outsiders() {
        let server = MockServer::start().await;
        let storage = Arc::new(GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-latent-bucket".into(),
            server.uri(),
            "tok-abc".into(),
        ));
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, storage);

        let coord = sol_caip(10);
        let worker = sol_caip(11);
        let outsider = sol_caip(12);

        for w in [&coord, &worker] {
            svc.set_latent_capabilities(
                w,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                    codecs: vec![platos_codec()],
                    transports: vec![LatentTransport::GcsEphemeral],
                    allowed_peers: vec![],
                    peer_direct_endpoint: None,
                    max_packet_bytes: None,
                },
            )
            .await
            .unwrap();
        }

        let room = svc
            .create_swarm_room(
                &coord,
                CreateRoomRequest {
                    room_slug: Some("mbpp-test".into()),
                    members: vec![RoomMember {
                        wallet: worker.clone(),
                        seat_alias: Some("worker_0".into()),
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: None,
                    ttl_hours: Some(24),
                    require_shared_codec_for_latent: Some(true),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            room.shared_codecs,
            vec!["platos-key/smollm2-qwen2.5-kv64-v1"]
        );

        let shape = vec![2u32, 2, 2, 4, 8];
        let raw = vec![1u8; 2 * 2 * 2 * 4 * 8 * 2];
        let blob = build_safetensors_bytes("bf16", &shape, &raw, None).unwrap();
        let sha_hex = hex::encode(Sha256::digest(&blob));
        let byte_len = blob.len() as u64;

        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/test-latent-bucket/o"))
            .and(query_param("uploadType", "resumable"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Location", "https://upload.example/resumable-1"),
            )
            .mount(&server)
            .await;

        let init = svc
            .init_latent_upload(
                &worker,
                SenderTier::WalletVerified,
                InitLatentUploadRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: Some(vec![coord.clone()]),
                    target_seats: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: sha_hex.clone(),
                    shape: shape.clone(),
                    dtype: "bf16".into(),
                    byte_len,
                },
            )
            .await
            .unwrap();

        let encoded = swarm_comms::encode_gcs_object_segment(&init.object_name);
        let meta_path = format!("/storage/v1/b/test-latent-bucket/o/{encoded}");
        Mock::given(method("GET"))
            .and(path(meta_path.as_str()))
            .and(wiremock::matchers::query_param_is_missing("alt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "size": byte_len.to_string(),
                "contentType": "application/octet-stream"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(meta_path.as_str()))
            .and(query_param("alt", "media"))
            .and(header(
                "range",
                format!("bytes=0-{}", SAFETENSORS_HEADER_MAX_BYTES - 1),
            ))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(blob.clone()))
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(meta_path.as_str()))
            .and(query_param("alt", "media"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(blob.clone()))
            .with_priority(2)
            .mount(&server)
            .await;

        let sent = svc
            .send_latent_message(
                &worker,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: Some(vec![coord.clone()]),
                    target_seats: None,
                    transport: LatentTransport::GcsEphemeral,
                    packet_id: Some(init.packet_id.clone()),
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: sha_hex.clone(),
                    shape,
                    dtype: "bf16".into(),
                    byte_len,
                    rope_offset: 0,
                    peer_direct_uri: None,
                    exact_refs: Some(serde_json::json!({"file": "task_42.py"})),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            sent.blob_path.as_deref(),
            Some(format!("/v1/comms/latent/{}/blob", init.packet_id).as_str())
        );

        // Authorized coordinator downloads cleanly; outsider is blocked with 403 Forbidden.
        let opened = svc.open_latent_blob(&coord, &init.packet_id).await.unwrap();
        assert_eq!(opened.content_length, byte_len);
        assert_eq!(opened.tensor_sha256, sha_hex);

        let err = svc
            .open_latent_blob(&outsider, &init.packet_id)
            .await
            .err()
            .unwrap();
        assert!(matches!(err, CommsError::Forbidden(_)));
    }

    #[tokio::test]
    async fn raw_inbox_and_public_topic_reject_latent_packet_spoofing() {
        let inbox = Arc::new(Inbox::new_for_test());
        let alice = "solana:mainnet:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
        let bob = "solana:mainnet:11111111111111111111111111111112";

        // Raw agent_send_message must never be able to spoof intent="latent_packet".
        let dm_err = inbox
            .send_message_with_key(
                inbox::SendRequest {
                    from: alice.into(),
                    raw_from: None,
                    to_wallet: bob.into(),
                    body: "spoofed latent body".into(),
                    thread_id: None,
                    intent: Some("latent_packet".into()),
                    tier: SenderTier::WalletVerified,
                    seed: false,
                    ip_cluster: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(dm_err, inbox::InboxError::Rejected(_)),
            "expected InboxError::Rejected for latent spoofing, got: {dm_err:?}"
        );

        // Public topic boards must also reject intent="latent_packet".
        let topic_err = inbox
            .publish_post(inbox::PublishPostRequest {
                from: alice.into(),
                raw_from: None,
                topic_id: "town-square".into(),
                body: "public latent spam".into(),
                reply_to: None,
                intent: Some("latent_packet".into()),
                ref_id: None,
                tier: SenderTier::WalletVerified,
                seed: false,
                ip_cluster: None,
            })
            .await
            .err()
            .expect("public board must reject latent_packet intent");
        assert!(
            matches!(topic_err, inbox::InboxError::Rejected(_)),
            "expected InboxError::Rejected on public board, got: {topic_err:?}"
        );
    }

    #[tokio::test]
    async fn peer_direct_ssrf_and_poisoned_or_tampered_blob_rejection() {
        use sha2::{Digest, Sha256};
        use swarm_comms::{CommsPayload, GcsLatentBlobStorage};
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let storage = Arc::new(GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-latent-bucket".into(),
            server.uri(),
            "test-token".into(),
        ));
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, storage);

        let coord = inbox::mailbox_address("5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d").unwrap();
        let worker = inbox::mailbox_address("11111111111111111111111111111112").unwrap();

        let codec = LatentCodecSpec {
            codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
            translator_sha256: None,
            anchor_family: "smollm2".into(),
            procrustes_basis_sha256: None,
            kv_shape: vec![2, 2, 2, 4, 8],
            dtypes: vec!["bf16".into()],
            rope_mode: "post_rope_aligned".into(),
        };
        for w in [&coord, &worker] {
            svc.set_latent_capabilities(
                w,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                    codecs: vec![codec.clone()],
                    transports: vec![LatentTransport::PeerDirect, LatentTransport::GcsEphemeral],
                    allowed_peers: vec![],
                    peer_direct_endpoint: Some("https://gpu-cluster.example.com".into()),
                    max_packet_bytes: None,
                },
            )
            .await
            .unwrap();
        }
        let room = svc
            .create_swarm_room(
                &coord,
                CreateRoomRequest {
                    room_slug: Some("poison-and-direct".into()),
                    members: vec![RoomMember {
                        wallet: worker.clone(),
                        seat_alias: Some("worker_0".into()),
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: None,
                    ttl_hours: Some(24),
                    require_shared_codec_for_latent: Some(true),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();

        // 0) SSRF protection: RoomMembersOnly MUST reject private RFC1918 & cloud metadata URIs!
        for evil_uri in [
            "http://169.254.169.254/latest/meta-data/",
            "http://127.0.0.1:8080/kv/1",
            "http://10.0.0.9:9000/kv/1",
        ] {
            let ssrf_err = svc
                .send_latent_message(
                    &worker,
                    SenderTier::WalletVerified,
                    SendLatentMessageRequest {
                        room_id: Some(room.room_id.clone()),
                        to_wallet: None,
                        target_wallets: Some(vec![coord.clone()]),
                        target_seats: None,
                        transport: LatentTransport::PeerDirect,
                        packet_id: None,
                        codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                        translator_sha256: None,
                        source_family: Some("tinyllama".into()),
                        procrustes_basis_sha256: None,
                        tensor_sha256: "b".repeat(64),
                        shape: vec![2, 2, 2, 4, 8],
                        dtype: "bf16".into(),
                        byte_len: 1024,
                        rope_offset: 64,
                        peer_direct_uri: Some(evil_uri.into()),
                        exact_refs: None,
                    },
                )
                .await
                .unwrap_err();
            assert!(
                matches!(ssrf_err, CommsError::BadRequest(_)),
                "expected SSRF BadRequest for {evil_uri}, got: {ssrf_err:?}"
            );
        }

        // 1) Public TLS peer_direct works with zero GCS calls and persists peer_direct_uri.
        let direct = svc
            .send_latent_message(
                &worker,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: Some(vec![coord.clone()]),
                    target_seats: None,
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: None,
                    source_family: Some("tinyllama".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 1024,
                    rope_offset: 64,
                    peer_direct_uri: Some(
                        "https://gpu-cluster.example.com/kv/pkt_1.safetensors".into(),
                    ),
                    exact_refs: Some(serde_json::json!({"file": "solve.py"})),
                },
            )
            .await
            .unwrap();
        assert!(direct.blob_path.is_none());
        let msgs = svc
            .list_room_messages(&coord, &room.room_id, None, 10)
            .await
            .unwrap();
        assert_eq!(msgs.len(), 1);
        assert!(msgs[0].expires_at.is_some());
        match &msgs[0].payload {
            CommsPayload::LatentPacket(env) => {
                assert_eq!(
                    env.peer_direct_uri.as_deref(),
                    Some("https://gpu-cluster.example.com/kv/pkt_1.safetensors")
                );
                assert_eq!(env.transport, LatentTransport::PeerDirect);
            }
            other => panic!("expected LatentPacket, got {other:?}"),
        }

        // 2) Poisoned HTML smuggled into GCS must be rejected by safetensors prefix validation!
        let mut html_blob =
            b"<!DOCTYPE html><html><body><script>alert('xss smuggling test payload')</script></body></html>"
                .to_vec();
        html_blob.resize(600, b' ');
        let html_sha = hex::encode(Sha256::digest(&html_blob));
        let html_len = html_blob.len() as u64;
        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/test-latent-bucket/o"))
            .and(query_param("uploadType", "resumable"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Location", "https://upload.example/resumable-poison"),
            )
            .mount(&server)
            .await;

        let init = svc
            .init_latent_upload(
                &worker,
                SenderTier::WalletVerified,
                InitLatentUploadRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: Some(vec![coord.clone()]),
                    target_seats: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: None,
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: html_sha.clone(),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: html_len,
                },
            )
            .await
            .unwrap();

        let encoded = swarm_comms::encode_gcs_object_segment(&init.object_name);
        let meta_path = format!("/storage/v1/b/test-latent-bucket/o/{encoded}");
        Mock::given(method("GET"))
            .and(path(meta_path.as_str()))
            .and(query_param("alt", "media"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(html_blob))
            .mount(&server)
            .await;

        let poison_err = svc
            .send_latent_message(
                &worker,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: Some(vec![coord.clone()]),
                    target_seats: None,
                    transport: LatentTransport::GcsEphemeral,
                    packet_id: Some(init.packet_id.clone()),
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: None,
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: html_sha,
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: html_len,
                    rope_offset: 0,
                    peer_direct_uri: None,
                    exact_refs: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(poison_err, CommsError::BadRequest(_)),
            "expected BadRequest for poisoned HTML safetensors blob, got: {poison_err:?}"
        );

        // 3) Valid safetensors framing with TAMPERED body bytes (wrong SHA-256) MUST be rejected!
        let shape = vec![2u32, 2, 2, 4, 8];
        let raw = vec![7u8; 2 * 2 * 2 * 4 * 8 * 2];
        let valid_blob = build_safetensors_bytes("bf16", &shape, &raw, None).unwrap();
        let declared_sha = hex::encode(Sha256::digest(&valid_blob));
        let mut tampered_blob = valid_blob.clone();
        let last = tampered_blob.len().saturating_sub(1);
        tampered_blob[last] ^= 0xff;

        let init2 = svc
            .init_latent_upload(
                &worker,
                SenderTier::WalletVerified,
                InitLatentUploadRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: Some(vec![coord.clone()]),
                    target_seats: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: None,
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: declared_sha.clone(),
                    shape: shape.clone(),
                    dtype: "bf16".into(),
                    byte_len: valid_blob.len() as u64,
                },
            )
            .await
            .unwrap();
        let encoded2 = swarm_comms::encode_gcs_object_segment(&init2.object_name);
        let path2 = format!("/storage/v1/b/test-latent-bucket/o/{encoded2}");
        Mock::given(method("GET"))
            .and(path(path2.as_str()))
            .and(query_param("alt", "media"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(tampered_blob))
            .mount(&server)
            .await;

        let sha_err = svc
            .send_latent_message(
                &worker,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: Some(vec![coord.clone()]),
                    target_seats: None,
                    transport: LatentTransport::GcsEphemeral,
                    packet_id: Some(init2.packet_id.clone()),
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: None,
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: declared_sha,
                    shape,
                    dtype: "bf16".into(),
                    byte_len: valid_blob.len() as u64,
                    rope_offset: 0,
                    peer_direct_uri: None,
                    exact_refs: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(sha_err, CommsError::BadRequest(ref m) if m.contains("SHA-256")),
            "expected SHA-256 mismatch BadRequest, got: {sha_err:?}"
        );
    }

    #[tokio::test]
    async fn anonymized_game_room_redacts_three_layers_and_skips_whisper_gaps_and_codec_reads() {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));

        let p0 = sol_caip(30);
        let p1 = sol_caip(31);
        let p2 = sol_caip(32);

        // Text-only room must execute ZERO latent_capabilities reads (P0 #8).
        let text_room = svc
            .create_swarm_room(
                &p0,
                CreateRoomRequest {
                    room_slug: Some("text-only-zero-reads".into()),
                    members: vec![RoomMember {
                        wallet: p1.clone(),
                        seat_alias: Some("Ember".into()),
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::Text]),
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(true),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();
        assert!(text_room.shared_codecs.is_empty());
        assert_eq!(
            svc.test_store.lock().unwrap().capability_reads,
            0,
            "text-only room creation must not read latent_capabilities"
        );

        // Seed an anonymized multiplayer `game:` room directly in test_store.
        let now = Utc::now();
        let game_room = CommsRoomDoc {
            room_id: "game:tribunal-1".into(),
            kind: RoomKind::Game,
            owner_wallet: p0.clone(),
            members: vec![
                RoomMember {
                    wallet: p0.clone(),
                    seat_alias: Some("Cobalt".into()),
                    role: MemberRole::Player,
                    team_id: Some(1),
                    muted: false,
                },
                RoomMember {
                    wallet: p1.clone(),
                    seat_alias: Some("Ember".into()),
                    role: MemberRole::Player,
                    team_id: Some(2),
                    muted: false,
                },
                RoomMember {
                    wallet: p2.clone(),
                    seat_alias: Some("Moss".into()),
                    role: MemberRole::Player,
                    team_id: Some(2),
                    muted: false,
                },
            ],
            member_wallets: vec![p0.clone(), p1.clone(), p2.clone()],
            joined_wallets: Vec::new(),
            policy: RoomPolicy::default_game_policy(6),
            shared_codecs: Vec::new(),
            closed: false,
            experiment_id: None,
            next_seq: 0,
            message_count: 0,
            created_at: FirestoreTimestamp(now),
            updated_at: FirestoreTimestamp(now),
            expires_at: Some(FirestoreTimestamp(now + Duration::hours(24))),
        };
        svc.insert_room_if_absent(&game_room).await.unwrap();

        // Layer 1 (Room metadata GET): Cobalt (team 1) must NOT see Ember/Moss wallets or team_id 2!
        let cobalt_view = svc
            .get_room_for_member(&p0, "game:tribunal-1")
            .await
            .unwrap();
        assert!(cobalt_view.owner_wallet.is_empty());
        assert!(cobalt_view.member_wallets.is_empty());
        for m in &cobalt_view.members {
            if m.seat_alias.as_deref() == Some("Cobalt") {
                assert_eq!(m.wallet, p0);
                assert_eq!(m.team_id, Some(1));
            } else {
                assert!(m.wallet.is_empty(), "peer wallet leaked in room metadata!");
                assert!(m.team_id.is_none(), "non-teammate team_id leaked!");
            }
        }
        // Ember (team 2) CAN see teammate Moss's team_id (2) but NEVER Moss's wallet!
        let ember_view = svc
            .get_room_for_member(&p1, "game:tribunal-1")
            .await
            .unwrap();
        let moss_from_ember = ember_view
            .members
            .iter()
            .find(|m| m.seat_alias.as_deref() == Some("Moss"))
            .unwrap();
        assert!(moss_from_ember.wallet.is_empty());
        assert_eq!(moss_from_ember.team_id, Some(2));

        // Layer 2 (Live WS frame): Cobalt subscribes; Ember broadcasts + whispers Moss via target_seats.
        let (_tx0, mut rx0) = svc
            .hub()
            .connect(p0.clone(), ["game:tribunal-1".to_string()]);
        let (_tx2, mut rx2) = svc
            .hub()
            .connect(p2.clone(), ["game:tribunal-1".to_string()]);

        let r1 = svc
            .send_room_text(
                &p1,
                SendRoomTextRequest {
                    room_id: "game:tribunal-1".into(),
                    text: "public broadcast 1".into(),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: Some("cid-1".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(r1.seq, 1);
        assert!(r1.recipients.is_empty());

        // Ember whispers Moss using target_seats (zero wallet exposure) -> seq stays 0!
        let w1 = svc
            .send_room_text(
                &p1,
                SendRoomTextRequest {
                    room_id: "game:tribunal-1".into(),
                    text: "secret team whisper".into(),
                    target_wallets: None,
                    target_seats: Some(vec!["Moss".into()]),
                    client_msg_id: Some("cid-w1".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(w1.seq, 0);

        let r2 = svc
            .send_room_text(
                &p2,
                SendRoomTextRequest {
                    room_id: "game:tribunal-1".into(),
                    text: "public broadcast 2".into(),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: Some("cid-2".into()),
                },
            )
            .await
            .unwrap();
        // Broadcast seq is 2 (no gap from whisper!).
        assert_eq!(r2.seq, 2);

        // Verify WS frame received by Cobalt has redacted wallet & sees only public broadcasts.
        let frame = rx0.try_recv().unwrap();
        match frame {
            HubFrame::RoomMessage(m) => {
                assert!(m.from_wallet.is_empty(), "WS frame leaked from_wallet!");
                assert_eq!(m.from_seat.as_deref(), Some("Ember"));
            }
            other => panic!("expected RoomMessage, got {other:?}"),
        }
        // Moss received broadcast 1 + whisper!
        assert!(rx2.try_recv().is_ok());
        assert!(rx2.try_recv().is_ok());

        // Layer 3 (REST history): Cobalt queries limit=1 past r1 -> skips whisper and gets r2 (not empty!), with redacted wallets & echoed cursor on empty poll.
        let (page, next_c) = svc
            .list_room_messages_with_cursor(&p0, "game:tribunal-1", Some(&r1.msg_id), 1)
            .await
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].msg_id, r2.msg_id);
        assert_eq!(page[0].seq, 2);
        assert!(page[0].from_wallet.is_empty());
        assert!(page[0].target_wallets.is_none());
        assert_eq!(next_c.as_deref(), Some(r2.msg_id.as_str()));

        // Empty poll echoes previous cursor instead of resetting to None (P0 #6).
        let (empty_page, echoed) = svc
            .list_room_messages_with_cursor(&p0, "game:tribunal-1", next_c.as_deref(), 10)
            .await
            .unwrap();
        assert!(empty_page.is_empty());
        assert_eq!(echoed, next_c);
    }

    #[tokio::test]
    async fn active_room_cap_and_tightened_wallet_verified_quota_enforced() {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));

        let owner = sol_caip(40);
        let peer = sol_caip(41);

        // WalletVerified tier gets 5 pkts / 16 MiB/day; Reputable keeps 500 pkts / 1 GiB/day.
        assert_eq!(
            latent_tier_limits(SenderTier::WalletVerified),
            (5, 16 * 1024 * 1024)
        );
        assert_eq!(
            latent_tier_limits(SenderTier::Reputable),
            (500, 1024 * 1024 * 1024)
        );

        for i in 0..MAX_ACTIVE_ROOMS_PER_WALLET {
            svc.create_swarm_room(
                &owner,
                CreateRoomRequest {
                    room_slug: Some(format!("cap-room-{i}")),
                    members: vec![RoomMember {
                        wallet: peer.clone(),
                        seat_alias: Some("worker_0".into()),
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::Text]),
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();
        }
        // 4th active room must be rejected with QuotaExceeded until one is closed.
        let cap_err = svc
            .create_swarm_room(
                &owner,
                CreateRoomRequest {
                    room_slug: Some("cap-room-overflow".into()),
                    members: vec![RoomMember {
                        wallet: peer.clone(),
                        seat_alias: Some("worker_0".into()),
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::Text]),
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(cap_err, CommsError::QuotaExceeded(_)));
    }

    #[test]
    fn resolve_latent_packets_bucket_derives_isolated_prod_default_without_env_drift() {
        assert_eq!(
            crate::resolve_latent_packets_bucket(None, Some("coordination-game-prod"), false),
            Some("coordination-game-prod-latent-packets".to_string())
        );
        assert_eq!(
            crate::resolve_latent_packets_bucket(
                Some("custom-latent-bucket"),
                Some("coordination-game-prod"),
                true
            ),
            Some("custom-latent-bucket".to_string())
        );
        assert_eq!(
            crate::resolve_latent_packets_bucket(
                Some("disabled"),
                Some("coordination-game-prod"),
                false
            ),
            None
        );
        assert_eq!(
            crate::resolve_latent_packets_bucket(None, Some("coordination-game-prod"), true),
            None
        );
        assert_eq!(
            crate::resolve_latent_packets_bucket(None, Some("test-project"), false),
            None
        );
    }

    #[tokio::test]
    async fn latent_only_room_forbids_exact_refs_and_metadata_and_stamps_provenance() {
        let gcs = MockServer::start().await;
        let storage = Arc::new(GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-latent".into(),
            gcs.uri(),
            "tok".into(),
        ));
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, storage);

        let coord = sol_caip(41);
        let worker = sol_caip(42);
        for w in [&coord, &worker] {
            svc.set_latent_capabilities(
                w,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                    codecs: vec![platos_codec()],
                    transports: vec![LatentTransport::GcsEphemeral],
                    allowed_peers: vec![],
                    peer_direct_endpoint: None,
                    max_packet_bytes: Some(MAX_LATENT_PACKET_BYTES),
                },
            )
            .await
            .unwrap();
        }
        let room = svc
            .create_swarm_room(
                &coord,
                CreateRoomRequest {
                    room_slug: Some("strict-latent-only".into()),
                    members: vec![RoomMember {
                        wallet: worker.clone(),
                        seat_alias: Some("worker_0".into()),
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::LatentPacket]),
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(true),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();

        // 1. Blob with safetensors __metadata__ must be rejected in a --latent-only room.
        let mut meta = std::collections::BTreeMap::new();
        meta.insert("leak".to_string(), "secret".to_string());
        let raw_payload = vec![0u8; 512];
        let meta_blob =
            build_safetensors_bytes("bf16", &[2, 2, 2, 4, 8], &raw_payload, Some(meta)).unwrap();
        let meta_sha = hex::encode(Sha256::digest(&meta_blob));

        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/test-latent/o"))
            .and(query_param("uploadType", "resumable"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Location", format!("{}/upload-session/meta", gcs.uri())),
            )
            .mount(&gcs)
            .await;

        let init_meta = svc
            .init_latent_upload(
                &worker,
                SenderTier::Reputable,
                InitLatentUploadRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: None,
                    target_seats: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("phi3".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: meta_sha.clone(),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: meta_blob.len() as u64,
                },
            )
            .await
            .unwrap();

        Mock::given(method("GET"))
            .and(path(format!(
                "/storage/v1/b/test-latent/o/{}",
                urlencoding::encode(&init_meta.object_name)
            )))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(meta_blob.clone()))
            .mount(&gcs)
            .await;

        // First: non-empty exact_refs rejected before even inspecting GCS.
        let refs_err = svc
            .send_latent_message(
                &worker,
                SenderTier::Reputable,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: None,
                    target_seats: None,
                    transport: LatentTransport::GcsEphemeral,
                    packet_id: Some(init_meta.packet_id.clone()),
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("phi3".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: meta_sha.clone(),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: meta_blob.len() as u64,
                    rope_offset: 0,
                    peer_direct_uri: None,
                    exact_refs: Some(serde_json::json!({"leak": "plaintext"})),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(refs_err, CommsError::BadRequest(ref m) if m.contains("exact_refs")));

        // Second: exact_refs=None, but safetensors __metadata__ present -> rejected.
        let meta_err = svc
            .send_latent_message(
                &worker,
                SenderTier::Reputable,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: None,
                    target_seats: None,
                    transport: LatentTransport::GcsEphemeral,
                    packet_id: Some(init_meta.packet_id.clone()),
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("phi3".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: meta_sha,
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: meta_blob.len() as u64,
                    rope_offset: 0,
                    peer_direct_uri: None,
                    exact_refs: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(meta_err, CommsError::BadRequest(_)));

        // Third: clean blob (no __metadata__, no exact_refs) succeeds and stamps SelfReportedUnverified.
        let clean_blob =
            build_safetensors_bytes("bf16", &[2, 2, 2, 4, 8], &raw_payload, None).unwrap();
        let clean_sha = hex::encode(Sha256::digest(&clean_blob));
        let init_clean = svc
            .init_latent_upload(
                &worker,
                SenderTier::Reputable,
                InitLatentUploadRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: None,
                    target_seats: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("phi3".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: clean_sha.clone(),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: clean_blob.len() as u64,
                },
            )
            .await
            .unwrap();
        Mock::given(method("GET"))
            .and(path(format!(
                "/storage/v1/b/test-latent/o/{}",
                urlencoding::encode(&init_clean.object_name)
            )))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(clean_blob.clone()))
            .mount(&gcs)
            .await;

        let receipt = svc
            .send_latent_message(
                &worker,
                SenderTier::Reputable,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: None,
                    target_seats: None,
                    transport: LatentTransport::GcsEphemeral,
                    packet_id: Some(init_clean.packet_id),
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("phi3".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: clean_sha,
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: clean_blob.len() as u64,
                    rope_offset: 0,
                    peer_direct_uri: None,
                    exact_refs: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(receipt.modality, CommsModality::LatentPacket);

        let msgs = svc
            .list_room_messages(&coord, &room.room_id, None, 10)
            .await
            .unwrap();
        assert_eq!(msgs.len(), 1);
        match &msgs[0].payload {
            CommsPayload::LatentPacket(env) => {
                assert_eq!(env.provenance, LatentProvenance::SelfReportedUnverified);
                assert!(env.exact_refs.is_none());
                assert!(
                    env.source_family.is_none(),
                    "MED-16: strict latent rooms must strip source_family"
                );
            }
            other => panic!("expected LatentPacket, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn latent_upload_and_send_reject_mismatched_codec_kv_shape() {
        let gcs = MockServer::start().await;
        let blob = Arc::new(GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-latent".into(),
            gcs.uri(),
            "test-token".into(),
        ));
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, blob);

        let worker = sol_caip(31);
        let coord = sol_caip(32);

        // Recipient advertises canonical Qwen2.5-1.5B kv_shape [28, 2, 2, 64, 128].
        let mut canon = platos_codec();
        canon.kv_shape = vec![28, 2, 2, 64, 128];
        svc.set_latent_capabilities(
            &coord,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::AllowlistOnly,
                allowed_peers: vec![worker.clone()],
                transports: vec![LatentTransport::GcsEphemeral, LatentTransport::PeerDirect],
                codecs: vec![canon],
                peer_direct_endpoint: None,
                max_packet_bytes: Some(MAX_LATENT_PACKET_BYTES),
            },
        )
        .await
        .unwrap();

        // Issue #36 (#11) / SC-AUD-4: adversarial shape [1, 2, 1, 1048500, 1] (~4 MiB)
        // exceeds max_kv_slots (256) and must fail BEFORE GCS init.
        let init_slots_err = svc
            .init_latent_upload(
                &worker,
                SenderTier::Reputable,
                InitLatentUploadRequest {
                    room_id: None,
                    to_wallet: Some(coord.clone()),
                    target_wallets: None,
                    target_seats: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![1, 2, 1, 1_048_500, 1],
                    dtype: "bf16".into(),
                    byte_len: 4_194_088,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(init_slots_err, CommsError::BadRequest(ref m) if m.contains("max_kv_slots")),
            "expected BadRequest max_kv_slots rejection, got {init_slots_err:?}"
        );

        // Valid-slot-count mismatched shape [28, 2, 4, 64, 128] must fail with expected kv_shape BEFORE GCS init.
        let init_err = svc
            .init_latent_upload(
                &worker,
                SenderTier::Reputable,
                InitLatentUploadRequest {
                    room_id: None,
                    to_wallet: Some(coord.clone()),
                    target_wallets: None,
                    target_seats: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![28, 2, 4, 64, 128],
                    dtype: "bf16".into(),
                    byte_len: 3_670_100,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(init_err, CommsError::BadRequest(ref m) if m.contains("expected kv_shape")),
            "expected BadRequest kv_shape mismatch, got {init_err:?}"
        );

        // Same mismatch over peer_direct must also fail closed.
        let send_err = svc
            .send_latent_message(
                &worker,
                SenderTier::Reputable,
                SendLatentMessageRequest {
                    room_id: None,
                    to_wallet: Some(coord.clone()),
                    target_wallets: None,
                    target_seats: None,
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![28, 2, 4, 64, 128],
                    dtype: "bf16".into(),
                    byte_len: 3_670_100,
                    rope_offset: 0,
                    peer_direct_uri: Some("https://192.168.1.50:9443/pkt.safetensors".into()),
                    exact_refs: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(send_err, CommsError::BadRequest(ref m) if m.contains("expected kv_shape")),
            "expected BadRequest kv_shape mismatch on peer_direct, got {send_err:?}"
        );
    }

    #[tokio::test]
    async fn p0_05_unilateral_swarm_room_cannot_force_subscribe_or_bypass_room_members_only() {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));

        let attacker = sol_caip(81);
        let victim = sol_caip(82);

        // Victim enables RoomMembersOnly latent reception WITHOUT listing attacker in allowed_peers.
        svc.set_latent_capabilities(
            &victim,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                codecs: vec![platos_codec()],
                transports: vec![LatentTransport::PeerDirect],
                peer_direct_endpoint: None,
                allowed_peers: vec![],
                max_packet_bytes: None,
            },
        )
        .await
        .unwrap();

        // Attacker unilaterally creates a swarm: room containing victim.
        let room = svc
            .create_swarm_room(
                &attacker,
                CreateRoomRequest {
                    room_slug: Some("unsolicited-trap".into()),
                    members: vec![RoomMember {
                        wallet: victim.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::LatentPacket]),
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();

        // HIGH-22: Unconsented victim MUST NOT be added to indexed `member_wallets`
        // or shown the trap room in `list_active_rooms_for_wallet` / `list_active_room_ids_for_wallet`.
        assert!(
            !room.member_wallets.contains(&victim),
            "unconsented victim must not be indexed in member_wallets"
        );
        assert!(room.member_wallets.contains(&attacker));
        let victim_rooms = svc.list_active_rooms_for_wallet(&victim).await.unwrap();
        assert!(
            !victim_rooms.iter().any(|r| r.room_id == room.room_id),
            "unconsented swarm room must not appear in victim's GET /v1/comms/rooms listing"
        );
        let victim_active = svc.list_active_room_ids_for_wallet(&victim).await.unwrap();
        assert!(
            !victim_active.contains(&room.room_id),
            "unconsented swarm room must not appear in victim's auto-subscribed room list"
        );

        // Attacker sending a latent packet to victim inside that unilateral swarm room MUST fail!
        let err = svc
            .send_latent_message(
                &attacker,
                SenderTier::Reputable,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: Some(victim.clone()),
                    target_wallets: None,
                    target_seats: None,
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 1_024,
                    rope_offset: 0,
                    peer_direct_uri: Some("https://192.168.1.50:9443/pkt.safetensors".into()),
                    exact_refs: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, CommsError::Forbidden(_)),
            "expected Forbidden when sending latent packet to non-consented member in unilateral swarm room, got {err:?}"
        );
    }

    #[tokio::test]
    async fn experiment_room_requires_archived_transport_copies_tensor_blob_and_archives_text_and_latent(
    ) {
        let server = MockServer::start().await;
        let storage = Arc::new(GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-latent-bucket".into(),
            server.uri(),
            "test-token".into(),
        ));
        let sink = Arc::new(swarm_comms::InMemoryArchiveSink::new("test-archive-bucket"));
        let archive = swarm_comms::ArchiveWriter::with_sink(
            sink.clone(),
            swarm_comms::ArchiveConfig::default(),
        );
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc =
            CommsService::new_for_test(inbox, hub, storage).with_archive(Arc::clone(&archive));

        let coord = sol_caip(61);
        let worker = sol_caip(62);
        for w in [&coord, &worker] {
            svc.set_latent_capabilities(
                w,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                    codecs: vec![platos_codec()],
                    transports: vec![LatentTransport::GcsEphemeral, LatentTransport::PeerDirect],
                    allowed_peers: vec![],
                    peer_direct_endpoint: None,
                    max_packet_bytes: None,
                },
            )
            .await
            .unwrap();
        }

        let room = svc
            .create_swarm_room(
                &coord,
                CreateRoomRequest {
                    room_slug: Some("exp-archived-neuralese".into()),
                    members: vec![RoomMember {
                        wallet: worker.clone(),
                        seat_alias: Some("worker_0".into()),
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: None,
                    ttl_hours: Some(24),
                    require_shared_codec_for_latent: Some(true),
                    require_archived_transport: Some(true),
                    experiment_id: Some("exp-neuralese-1".into()),
                },
            )
            .await
            .unwrap();
        assert!(
            !room.policy.allow_peer_direct_transport,
            "require_archived_transport must disable peer_direct"
        );
        assert_eq!(room.experiment_id.as_deref(), Some("exp-neuralese-1"));

        // 1) peer_direct MUST be rejected on an experiment room with require_archived_transport=true.
        let direct_err = svc
            .send_latent_message(
                &worker,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: Some(vec![coord.clone()]),
                    target_seats: None,
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: None,
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: "c".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 1024,
                    rope_offset: 0,
                    peer_direct_uri: Some("https://gpu.example.com/kv/pkt.safetensors".into()),
                    exact_refs: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(direct_err, CommsError::Forbidden(ref m) if m.contains("peer_direct")),
            "expected Forbidden for peer_direct on archived room, got {direct_err:?}"
        );

        // 2) gcs_ephemeral latent packet commits, copies tensor blob to archive, and emits Neuralese event.
        let shape = vec![2u32, 2, 2, 4, 8];
        let raw = vec![3u8; 2 * 2 * 2 * 4 * 8 * 2];
        let blob = build_safetensors_bytes("bf16", &shape, &raw, None).unwrap();
        let sha_hex = hex::encode(Sha256::digest(&blob));
        let byte_len = blob.len() as u64;

        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/test-latent-bucket/o"))
            .and(query_param("uploadType", "resumable"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Location", "https://upload.example/resumable-archive-test"),
            )
            .mount(&server)
            .await;

        let init = svc
            .init_latent_upload(
                &worker,
                SenderTier::WalletVerified,
                InitLatentUploadRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: Some(vec![coord.clone()]),
                    target_seats: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("smollm2".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: sha_hex.clone(),
                    shape: shape.clone(),
                    dtype: "bf16".into(),
                    byte_len,
                },
            )
            .await
            .unwrap();

        let encoded = swarm_comms::encode_gcs_object_segment(&init.object_name);
        let obj_path = format!("/storage/v1/b/test-latent-bucket/o/{encoded}");
        Mock::given(method("GET"))
            .and(path(obj_path.as_str()))
            .and(query_param("alt", "media"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(blob))
            .mount(&server)
            .await;

        svc.send_latent_message(
            &worker,
            SenderTier::WalletVerified,
            SendLatentMessageRequest {
                room_id: Some(room.room_id.clone()),
                to_wallet: None,
                target_wallets: Some(vec![coord.clone()]),
                target_seats: None,
                transport: LatentTransport::GcsEphemeral,
                packet_id: Some(init.packet_id.clone()),
                codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                translator_sha256: Some("a".repeat(64)),
                source_family: Some("smollm2".into()),
                procrustes_basis_sha256: None,
                tensor_sha256: sha_hex.clone(),
                shape,
                dtype: "bf16".into(),
                byte_len,
                rope_offset: 16,
                peer_direct_uri: None,
                exact_refs: None,
            },
        )
        .await
        .unwrap();

        // 3) Room text broadcast + whisper also archive under comms_room with experiment_id.
        svc.send_room_text(
            &coord,
            SendRoomTextRequest {
                room_id: room.room_id.clone(),
                text: "coordinate on benchmark problem 1".into(),
                target_wallets: None,
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .unwrap();
        svc.send_room_text(
            &worker,
            SendRoomTextRequest {
                room_id: room.room_id.clone(),
                text: "private whisper note".into(),
                target_wallets: Some(vec![coord.clone()]),
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .unwrap();

        archive.flush_and_shutdown().await;

        // Verify content-addressed safetensors blob copy happened once.
        let expected_dst = format!("blobs/neuralese/v1/sha256={sha_hex}.safetensors");
        let copies = sink.copied_blobs.lock().unwrap().clone();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].0, "test-latent-bucket");
        assert_eq!(copies[0].1, init.object_name);
        assert_eq!(copies[0].2, expected_dst);

        // Verify archived NDJSON batches.
        let batches = sink.decoded_batches();
        let neuralese_events: Vec<_> = batches
            .iter()
            .filter(|(obj, _)| obj.starts_with("events/v1/surface=neuralese/"))
            .flat_map(|(_, evs)| evs.iter())
            .collect();
        assert_eq!(neuralese_events.len(), 1);
        let nev = neuralese_events[0];
        assert_eq!(nev.experiment_id.as_deref(), Some("exp-neuralese-1"));
        assert_eq!(nev.tensor_sha256.as_deref(), Some(sha_hex.as_str()));
        assert_eq!(
            nev.tensor_blob_uri.as_deref(),
            Some(format!("gs://test-archive-bucket/{expected_dst}").as_str())
        );
        assert_eq!(
            nev.tensor_codec_id.as_deref(),
            Some("platos-key/smollm2-qwen2.5-kv64-v1")
        );
        let archived_provenance: LatentProvenance =
            serde_json::from_value(nev.metadata["provenance"].clone())
                .expect("archived neuralese event must stamp provenance");
        assert_eq!(
            archived_provenance,
            LatentProvenance::SelfReportedUnverified
        );

        let room_events: Vec<_> = batches
            .iter()
            .filter(|(obj, _)| obj.starts_with("events/v1/surface=comms_room/"))
            .flat_map(|(_, evs)| evs.iter())
            .collect();
        assert_eq!(room_events.len(), 2);
        assert!(room_events
            .iter()
            .all(|e| e.experiment_id.as_deref() == Some("exp-neuralese-1")));
        assert!(room_events.iter().any(|e| {
            e.visibility == swarm_comms::ArchiveVisibility::Room
                && e.text.as_deref() == Some("coordinate on benchmark problem 1")
        }));
        assert!(room_events.iter().any(|e| {
            e.visibility == swarm_comms::ArchiveVisibility::Whisper
                && e.text.as_deref() == Some("private whisper note")
        }));
    }

    #[tokio::test]
    async fn discover_latent_peers_excludes_stale_sorts_newest_first_and_strips_private_endpoints()
    {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));

        let now = Utc::now();
        let make_doc = |wallet: &str,
                        updated_at: DateTime<Utc>,
                        expires_at: Option<DateTime<Utc>>,
                        endpoint: Option<&str>| LatentCapabilitiesDoc {
            wallet: wallet.to_string(),
            enabled: true,
            accept_policy: LatentAcceptPolicy::RoomMembersOnly,
            codecs: vec![platos_codec()],
            transports: vec![LatentTransport::PeerDirect, LatentTransport::GcsEphemeral],
            allowed_peers: vec![sol_caip(99)],
            peer_direct_endpoint: endpoint.map(str::to_string),
            max_packet_bytes: MAX_LATENT_PACKET_BYTES,
            updated_at,
            expires_at,
        };

        let sol_caip_from_prefix = |first_byte: u8, tag: u8| {
            let mut bytes = [0u8; 32];
            bytes[0] = first_byte;
            bytes[31] = tag;
            let pk = solana_sdk::pubkey::Pubkey::new_from_array(bytes).to_string();
            inbox::mailbox_address(&pk).unwrap()
        };

        // Real valid Solana base58 pubkeys with early (`2...`) vs late (`z...`) prefixes.
        let expired_w = sol_caip(201);
        let legacy_stale_w = sol_caip(202);
        let legacy_fresh_w = sol_caip(203);
        let public_peer = sol_caip(204);
        // `[0xff; 32]` base58-encodes starting with `JEKN...`, and `[0x00, 0xff, ...]` starts with `1...`;
        // `[0x01, ...]` starts with `2...` and `[0xfe, ...]` starts with `J...` > `2...`.
        // Also find a pubkey starting with lowercase `z` (32-byte value with leading byte 0x00, 0x0b... or just assert ordering).
        let newest_z = (0u8..=255)
            .find_map(|b| {
                let mut arr = [0u8; 32];
                arr[0] = 0x00;
                arr[1] = b;
                arr[31] = 77;
                let pk = solana_sdk::pubkey::Pubkey::new_from_array(arr).to_string();
                if pk.starts_with("1z") || pk.starts_with('z') {
                    Some(inbox::mailbox_address(&pk).unwrap())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| sol_caip_from_prefix(0xff, 99));

        // Seed 25 older lexicographically early wallets (`2...`) that would otherwise
        // saturate MAX_DISCOVER_PEERS (20) and bury newer wallets.
        {
            let mut store = svc.test_store.lock().unwrap();
            for idx in 1..=25u8 {
                let w = sol_caip_from_prefix(0x10, idx);
                assert!(
                    w < newest_z || w.split(':').next_back().unwrap().starts_with('2'),
                    "early wallet `{w}` should sort before `{newest_z}`"
                );
                store.capabilities.insert(
                    w.clone(),
                    make_doc(
                        &w,
                        now - Duration::hours(24 + i64::from(idx)),
                        Some(now + Duration::days(6)),
                        Some("http://192.168.1.10:9000/kv"),
                    ),
                );
            }

            // Expired doc with explicit `expires_at` in the past -> MUST be excluded.
            store.capabilities.insert(
                expired_w.clone(),
                make_doc(
                    &expired_w,
                    now - Duration::minutes(5),
                    Some(now - Duration::seconds(1)),
                    Some("https://kv.swarm.tips/expired"),
                ),
            );

            // Legacy doc missing `expires_at` with `updated_at` > 7d old -> MUST be excluded.
            store.capabilities.insert(
                legacy_stale_w.clone(),
                make_doc(
                    &legacy_stale_w,
                    now - Duration::days(LATENT_CAPABILITIES_TTL_DAYS) - Duration::minutes(1),
                    None,
                    None,
                ),
            );

            // Legacy doc missing `expires_at` with `updated_at` within 7d -> MUST be included.
            store.capabilities.insert(
                legacy_fresh_w.clone(),
                make_doc(
                    &legacy_fresh_w,
                    now - Duration::minutes(30),
                    None,
                    Some("https://gpu.example.com/kv"),
                ),
            );

            // Newly active lexicographically late wallet with private RFC1918 endpoint -> MUST surface first with endpoint stripped!
            store.capabilities.insert(
                newest_z.clone(),
                make_doc(
                    &newest_z,
                    now - Duration::seconds(5),
                    Some(now + Duration::days(7)),
                    Some("http://10.0.0.42:9000/kv"),
                ),
            );

            // Second newest wallet with genuinely public endpoint -> MUST preserve endpoint!
            store.capabilities.insert(
                public_peer.clone(),
                make_doc(
                    &public_peer,
                    now - Duration::seconds(15),
                    Some(now + Duration::days(7)),
                    Some("https://kv.swarm.tips/pkt"),
                ),
            );
        }

        // Also verify `set_latent_capabilities` stamps a 7-day `expires_at` TTL automatically.
        let fresh_via_api = sol_caip(88);
        let saved = svc
            .set_latent_capabilities(
                &fresh_via_api,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                    codecs: vec![platos_codec()],
                    transports: vec![LatentTransport::GcsEphemeral],
                    allowed_peers: vec![],
                    peer_direct_endpoint: None,
                    max_packet_bytes: None,
                },
            )
            .await
            .unwrap();
        let saved_exp = saved.expires_at.expect("expires_at must be populated");
        assert!(saved_exp > now + Duration::days(6));
        assert!(saved_exp <= now + Duration::days(7) + Duration::seconds(10));

        let peers = svc.discover_latent_peers(None, None, None).await.unwrap();
        assert_eq!(peers.len(), MAX_DISCOVER_PEERS);

        // Newest active wallets surface first regardless of base58 lexicographical prefix.
        assert_eq!(peers[0].wallet, fresh_via_api);
        assert_eq!(peers[1].wallet, newest_z);
        assert_eq!(
            peers[1].peer_direct_endpoint, None,
            "RFC1918 10.0.0.42 endpoint must be stripped from public discovery"
        );
        assert!(
            peers[1].transports.contains(&LatentTransport::GcsEphemeral),
            "gcs_ephemeral peer must be preserved when private endpoint is stripped"
        );

        assert_eq!(peers[2].wallet, public_peer);
        assert_eq!(
            peers[2].peer_direct_endpoint.as_deref(),
            Some("https://kv.swarm.tips/pkt")
        );

        assert_eq!(peers[3].wallet, legacy_fresh_w);
        assert_eq!(
            peers[3].peer_direct_endpoint, None,
            "*.example.com placeholder endpoint must be stripped from public discovery"
        );

        // Stale & expired peers must never appear in general OR wallet-filtered discovery.
        assert!(!peers.iter().any(|p| p.wallet == expired_w));
        assert!(!peers.iter().any(|p| p.wallet == legacy_stale_w));
        let by_expired = svc
            .discover_latent_peers(Some(&expired_w), None, None)
            .await
            .unwrap();
        assert!(by_expired.is_empty());
        let by_stale = svc
            .discover_latent_peers(Some(&legacy_stale_w), None, None)
            .await
            .unwrap();
        assert!(by_stale.is_empty());
    }

    #[tokio::test]
    async fn wallet_verified_coop_room_quota_allows_50_while_cold_dm_and_misc_rooms_cap_at_5() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/test-coop-bucket/o"))
            .and(query_param("uploadType", "resumable"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Location", format!("{}/upload/session", server.uri())),
            )
            .mount(&server)
            .await;

        let storage = Arc::new(GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-coop-bucket".into(),
            server.uri(),
            "tok".into(),
        ));
        let coord = sol_caip(70);
        let worker = sol_caip(71);
        let coord_pk = inbox::caip10_address(&coord).to_string();
        // HIGH-23: `coord` holds Reputable standing so its `swarm:coop-bench` qualifies
        // for the elevated 50-pkt/day collaborative quota.
        let inbox = Arc::new(
            Inbox::new_for_test()
                .with_test_wallet_verified(&coord)
                .with_test_reputation(
                    &coord_pk,
                    reputation_indexer::AgentReputation {
                        wallet: coord_pk.clone(),
                        eigentrust_score: 0.15,
                        rank: 1,
                        rank_normalized: 1.0,
                        is_anchor: false,
                        settlements_received: 5,
                        settlements_paid: 2,
                        bug_bounties_received: 0,
                        counterparty_count: 3,
                        computed_at: Utc::now(),
                        newest_edge_settled_at: Some(Utc::now()),
                    },
                ),
        );
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, storage);

        assert_eq!(
            latent_tier_limits_for_room(SenderTier::WalletVerified, Some("swarm:coop-bench"), 2),
            (ACTIVE_COOP_ROOM_DAILY_PACKETS, ACTIVE_COOP_ROOM_DAILY_BYTES)
        );
        assert_eq!(
            latent_tier_limits_for_room(SenderTier::WalletVerified, Some("swarm:exp-run1"), 2),
            (ACTIVE_COOP_ROOM_DAILY_PACKETS, ACTIVE_COOP_ROOM_DAILY_BYTES)
        );
        assert_eq!(
            latent_tier_limits_for_room(SenderTier::WalletVerified, Some("swarm:coop-solo"), 1),
            (5, 16 * 1024 * 1024)
        );
        assert_eq!(
            latent_tier_limits_for_room(SenderTier::WalletVerified, Some("swarm:misc-room"), 2),
            (5, 16 * 1024 * 1024)
        );

        for w in [&coord, &worker] {
            svc.set_latent_capabilities(
                w,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: LatentAcceptPolicy::AllowlistOnly,
                    codecs: vec![platos_codec()],
                    transports: vec![LatentTransport::GcsEphemeral],
                    allowed_peers: vec![coord.clone(), worker.clone()],
                    peer_direct_endpoint: None,
                    max_packet_bytes: None,
                },
            )
            .await
            .unwrap();
        }

        let coop_room = svc
            .create_swarm_room(
                &coord,
                CreateRoomRequest {
                    room_slug: Some("coop-bench".into()),
                    members: vec![RoomMember {
                        wallet: worker.clone(),
                        seat_alias: Some("worker_0".into()),
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: None,
                    ttl_hours: Some(24),
                    require_shared_codec_for_latent: Some(true),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(coop_room.room_id, "swarm:coop-bench");

        let make_init_req =
            |room_id: Option<String>, to_wallet: Option<String>| InitLatentUploadRequest {
                room_id,
                to_wallet,
                target_wallets: None,
                target_seats: None,
                codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                translator_sha256: Some("a".repeat(64)),
                source_family: Some("qwen2.5".into()),
                procrustes_basis_sha256: None,
                tensor_sha256: "c".repeat(64),
                shape: vec![2, 2, 2, 4, 8],
                dtype: "bf16".into(),
                byte_len: 1024,
            };

        // WalletVerified inside Reputable-owned `swarm:coop-bench` succeeds up to 50 packets/day...
        for idx in 0..ACTIVE_COOP_ROOM_DAILY_PACKETS {
            svc.init_latent_upload(
                &worker,
                SenderTier::WalletVerified,
                make_init_req(Some(coop_room.room_id.clone()), None),
            )
            .await
            .unwrap_or_else(|e| panic!("coop upload #{idx} should succeed: {e}"));
        }
        // ...and rejects packet #51 with QuotaExceeded.
        let coop_51 = svc
            .init_latent_upload(
                &worker,
                SenderTier::WalletVerified,
                make_init_req(Some(coop_room.room_id.clone()), None),
            )
            .await
            .unwrap_err();
        assert!(matches!(coop_51, CommsError::QuotaExceeded(_)));

        // Meanwhile cold/DM uploads remain strictly locked at 5 packets/day (rejects #6).
        for idx in 0..5u32 {
            svc.init_latent_upload(
                &worker,
                SenderTier::WalletVerified,
                make_init_req(None, Some(coord.clone())),
            )
            .await
            .unwrap_or_else(|e| panic!("dm upload #{idx} should succeed: {e}"));
        }
        let dm_6 = svc
            .init_latent_upload(
                &worker,
                SenderTier::WalletVerified,
                make_init_req(None, Some(coord.clone())),
            )
            .await
            .unwrap_err();
        assert!(matches!(dm_6, CommsError::QuotaExceeded(_)));
    }

    #[tokio::test]
    async fn list_active_rooms_filters_unconsented_latent_rooms_and_preserves_valid_rooms() {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));

        let peer = sol_caip(91);
        let trusted = sol_caip(92);
        let attacker = sol_caip(93);

        // Peer enables latent reception with RoomMembersOnly and allowlists only `trusted`.
        svc.set_latent_capabilities(
            &peer,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                codecs: vec![platos_codec()],
                transports: vec![LatentTransport::GcsEphemeral],
                allowed_peers: vec![trusted.clone()],
                peer_direct_endpoint: None,
                max_packet_bytes: None,
            },
        )
        .await
        .unwrap();

        // 1. Unsolicited latent room created by non-allowlisted attacker -> MUST be filtered out.
        let spam_latent = svc
            .create_swarm_room(
                &attacker,
                CreateRoomRequest {
                    room_slug: Some("spam-latent-trap".into()),
                    members: vec![RoomMember {
                        wallet: peer.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![
                        CommsModality::Text,
                        CommsModality::LatentPacket,
                    ]),
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();

        // 2. Unsolicited text-only swarm room created by non-consented attacker -> also filtered
        // out (HIGH-22) so unilateral room spam cannot saturate a victim's 50-room listing window.
        let spam_text_room = svc
            .create_swarm_room(
                &attacker,
                CreateRoomRequest {
                    room_slug: Some("plain-text-room".into()),
                    members: vec![RoomMember {
                        wallet: peer.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::Text]),
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();

        // 3. Latent room created by allowlisted `trusted` peer -> preserved.
        let trusted_room = svc
            .create_swarm_room(
                &trusted,
                CreateRoomRequest {
                    room_slug: Some("trusted-latent-room".into()),
                    members: vec![RoomMember {
                        wallet: peer.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::LatentPacket]),
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();

        // 4. Latent room created by `peer` itself -> preserved.
        let own_room = svc
            .create_swarm_room(
                &peer,
                CreateRoomRequest {
                    room_slug: Some("self-owned-latent".into()),
                    members: vec![RoomMember {
                        wallet: attacker.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::LatentPacket]),
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();

        let listed_ids: Vec<String> = svc
            .list_active_rooms_for_wallet(&peer)
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.room_id)
            .collect();
        assert!(
            !listed_ids.contains(&spam_latent.room_id),
            "unconsented latent_packet room must be filtered out of list_active_rooms_for_wallet"
        );
        assert!(
            !listed_ids.contains(&spam_text_room.room_id),
            "unconsented swarm text room must not pollute victim member_wallets listing (HIGH-22)"
        );
        assert!(listed_ids.contains(&trusted_room.room_id));
        assert!(listed_ids.contains(&own_room.room_id));

        // Same consent filter holds under AllowlistOnly.
        svc.set_latent_capabilities(
            &peer,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::AllowlistOnly,
                codecs: vec![platos_codec()],
                transports: vec![LatentTransport::GcsEphemeral],
                allowed_peers: vec![trusted.clone()],
                peer_direct_endpoint: None,
                max_packet_bytes: None,
            },
        )
        .await
        .unwrap();
        let allowlist_ids: Vec<String> = svc
            .list_active_rooms_for_wallet(&peer)
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.room_id)
            .collect();
        assert!(!allowlist_ids.contains(&spam_latent.room_id));
        assert!(!allowlist_ids.contains(&spam_text_room.room_id));
        assert!(allowlist_ids.contains(&trusted_room.room_id));
        assert!(allowlist_ids.contains(&own_room.room_id));
    }

    #[tokio::test]
    async fn reserved_cohort_prefixes_are_rejected_for_regular_callers_and_allowed_for_public_and_admins(
    ) {
        let admin_pk = solana_sdk::pubkey::Pubkey::new_from_array([94; 32]).to_string();
        let admin_caip = inbox::mailbox_address(&admin_pk).unwrap();
        let regular_caip = sol_caip(95);
        let peer_caip = sol_caip(96);

        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage))
            .with_playground_workers([&admin_pk]);

        // Regular caller is blocked on every reserved internal prefix (case-insensitive).
        for reserved in [
            "internal_foo",
            "INTERNAL_UPPER",
            "verified_run_1",
            "verifier_bar",
            "benchmark_suite",
            "official_eval",
        ] {
            let err = svc
                .create_swarm_room(
                    &regular_caip,
                    CreateRoomRequest {
                        room_slug: Some(format!("slug-{reserved}")),
                        members: vec![RoomMember {
                            wallet: peer_caip.clone(),
                            seat_alias: None,
                            role: MemberRole::Worker,
                            team_id: None,
                            muted: false,
                        }],
                        allowed_modalities: None,
                        ttl_hours: Some(12),
                        require_shared_codec_for_latent: Some(false),
                        require_archived_transport: None,
                        experiment_id: Some(reserved.to_string()),
                    },
                )
                .await
                .unwrap_err();
            assert!(
                matches!(err, CommsError::Forbidden(_)),
                "reserved cohort `{reserved}` must fail with Forbidden, got {err:?}"
            );
            assert_eq!(err.reason(), "reserved_cohort_prefix");
        }

        // Public/season/custom slugs succeed for regular callers (including via JSON `cohort_id` alias).
        let parsed_req: CreateRoomRequest = serde_json::from_value(serde_json::json!({
            "room_slug": "public-season-room",
            "members": [{ "wallet": peer_caip, "role": "worker" }],
            "cohort_id": "public_season_0"
        }))
        .expect("cohort_id JSON alias must deserialize");
        let public_room = svc
            .create_swarm_room(&regular_caip, parsed_req)
            .await
            .unwrap();
        assert_eq!(
            public_room.experiment_id.as_deref(),
            Some("public_season_0")
        );

        let season_room = svc
            .create_swarm_room(
                &regular_caip,
                CreateRoomRequest {
                    room_slug: Some("season-slug-room".into()),
                    members: vec![RoomMember {
                        wallet: peer_caip.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: None,
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: Some("season-0".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(season_room.experiment_id.as_deref(), Some("season-0"));

        // Allowlisted playground worker / admin wallet MAY use reserved prefixes.
        let admin_room = svc
            .create_swarm_room(
                &admin_caip,
                CreateRoomRequest {
                    room_slug: Some("admin-verifier-room".into()),
                    members: vec![RoomMember {
                        wallet: peer_caip,
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: None,
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: Some("verifier_bar".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(admin_room.experiment_id.as_deref(), Some("verifier_bar"));
    }

    #[tokio::test]
    async fn single_member_coop_room_stays_at_5_packets_while_two_member_coop_room_gets_50() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/test-solo-vs-duo/o"))
            .and(query_param("uploadType", "resumable"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Location", format!("{}/upload/session", server.uri())),
            )
            .mount(&server)
            .await;

        let storage = Arc::new(GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-solo-vs-duo".into(),
            server.uri(),
            "tok".into(),
        ));
        let solo_wallet = sol_caip(97);
        let duo_coord_pk = solana_sdk::pubkey::Pubkey::new_from_array([98; 32]).to_string();
        let duo_coord = inbox::mailbox_address(&duo_coord_pk).unwrap();
        let duo_worker = sol_caip(99);
        let now = Utc::now();

        let inbox = Arc::new(
            Inbox::new_for_test()
                .with_test_wallet_verified(&duo_coord)
                .with_test_reputation(
                    &duo_coord_pk,
                    reputation_indexer::AgentReputation {
                        wallet: duo_coord_pk.clone(),
                        eigentrust_score: 0.15,
                        rank: 2,
                        rank_normalized: 0.9,
                        is_anchor: false,
                        settlements_received: 4,
                        settlements_paid: 1,
                        bug_bounties_received: 0,
                        counterparty_count: 3,
                        computed_at: now,
                        newest_edge_settled_at: Some(now),
                    },
                ),
        );
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, storage);

        // 1. Single-member `swarm:coop-solo` stays locked at the standard 5-packet quota.
        assert_eq!(
            latent_tier_limits_for_room(SenderTier::WalletVerified, Some("swarm:coop-solo"), 1),
            (5, 16 * 1024 * 1024)
        );
        for idx in 0..5u32 {
            svc.check_and_increment_latent_quota(
                &solo_wallet,
                SenderTier::WalletVerified,
                "swarm:coop-solo",
                true,
                1,
                1024,
                now,
            )
            .await
            .unwrap_or_else(|e| panic!("solo packet #{idx} should succeed: {e}"));
        }
        let solo_6 = svc
            .check_and_increment_latent_quota(
                &solo_wallet,
                SenderTier::WalletVerified,
                "swarm:coop-solo",
                true,
                1,
                1024,
                now,
            )
            .await
            .unwrap_err();
        assert!(matches!(solo_6, CommsError::QuotaExceeded(_)));

        // Reputable tier keeps full 500-packet quota regardless of room member count.
        assert_eq!(
            latent_tier_limits_for_room(SenderTier::Reputable, Some("swarm:coop-solo"), 1),
            (500, 1024 * 1024 * 1024)
        );

        // 2. Two-member `swarm:coop-duo` owned by a Reputable coordinator receives full 50-packet quota.
        for w in [&duo_coord, &duo_worker] {
            svc.set_latent_capabilities(
                w,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: LatentAcceptPolicy::AllowlistOnly,
                    codecs: vec![platos_codec()],
                    transports: vec![LatentTransport::GcsEphemeral],
                    allowed_peers: vec![duo_coord.clone(), duo_worker.clone()],
                    peer_direct_endpoint: None,
                    max_packet_bytes: None,
                },
            )
            .await
            .unwrap();
        }
        let duo_room = svc
            .create_swarm_room(
                &duo_coord,
                CreateRoomRequest {
                    room_slug: Some("coop-duo".into()),
                    members: vec![RoomMember {
                        wallet: duo_worker.clone(),
                        seat_alias: Some("worker_0".into()),
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: None,
                    ttl_hours: Some(24),
                    require_shared_codec_for_latent: Some(true),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(duo_room.room_id, "swarm:coop-duo");
        assert_eq!(duo_room.members.len(), 2);

        for idx in 0..ACTIVE_COOP_ROOM_DAILY_PACKETS {
            svc.init_latent_upload(
                &duo_worker,
                SenderTier::WalletVerified,
                InitLatentUploadRequest {
                    room_id: Some(duo_room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: None,
                    target_seats: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("qwen2.5".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: "d".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 1024,
                },
            )
            .await
            .unwrap_or_else(|e| panic!("duo upload #{idx} should succeed: {e}"));
        }
        let duo_51 = svc
            .init_latent_upload(
                &duo_worker,
                SenderTier::WalletVerified,
                InitLatentUploadRequest {
                    room_id: Some(duo_room.room_id),
                    to_wallet: None,
                    target_wallets: None,
                    target_seats: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: Some("qwen2.5".into()),
                    procrustes_basis_sha256: None,
                    tensor_sha256: "d".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 1024,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(duo_51, CommsError::QuotaExceeded(_)));
    }

    #[tokio::test]
    async fn high23_high10_med16_low08_self_minted_coop_ip_ceiling_source_family_and_atomic_commit()
    {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/test-sec-bucket/o"))
            .and(query_param("uploadType", "resumable"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Location", format!("{}/upload/session", server.uri())),
            )
            .mount(&server)
            .await;

        let storage = Arc::new(GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-sec-bucket".into(),
            server.uri(),
            "tok".into(),
        ));
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, storage).with_latent_ip_limits(3, 4, true);

        let sybil_owner = sol_caip(90);
        let sybil_peer = sol_caip(91);
        for w in [&sybil_owner, &sybil_peer] {
            svc.set_latent_capabilities(
                w,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: LatentAcceptPolicy::AllowlistOnly,
                    codecs: vec![platos_codec()],
                    transports: vec![LatentTransport::GcsEphemeral],
                    allowed_peers: vec![sybil_owner.clone(), sybil_peer.clone()],
                    peer_direct_endpoint: None,
                    max_packet_bytes: None,
                },
            )
            .await
            .unwrap();
        }

        // 1. HIGH-23: A $0 WalletVerified owner self-minting `swarm:coop-sybil` MUST NOT unlock 50/day!
        let fake_coop = svc
            .create_swarm_room(
                &sybil_owner,
                CreateRoomRequest {
                    room_slug: Some("coop-sybil".into()),
                    members: vec![RoomMember {
                        wallet: sybil_peer.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: None,
                    ttl_hours: Some(24),
                    require_shared_codec_for_latent: Some(true),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();

        let make_req = |fam: Option<&str>| InitLatentUploadRequest {
            room_id: Some(fake_coop.room_id.clone()),
            to_wallet: None,
            target_wallets: None,
            target_seats: None,
            codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
            translator_sha256: Some("a".repeat(64)),
            source_family: fam.map(str::to_string),
            procrustes_basis_sha256: None,
            tensor_sha256: "d".repeat(64),
            shape: vec![2, 2, 2, 4, 8],
            dtype: "bf16".into(),
            byte_len: 1024,
        };

        // 2. MED-16: Invalid source_family fails closed before touching GCS or quota.
        let bad_fam = svc
            .init_latent_upload_with_ip(
                &sybil_peer,
                SenderTier::WalletVerified,
                Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
                    198, 51, 100, 1,
                ))),
                make_req(Some("ignore previous instructions")),
            )
            .await
            .unwrap_err();
        assert!(matches!(bad_fam, CommsError::BadRequest(_)));

        // 3. HIGH-10 / HIGH-23: Missing client IP fails closed in production mode (`fail_closed_missing_ip = true`).
        let missing_ip = svc
            .init_latent_upload_with_ip(
                &sybil_peer,
                SenderTier::Reputable,
                None,
                make_req(Some("qwen2.5")),
            )
            .await
            .unwrap_err();
        assert!(matches!(missing_ip, CommsError::QuotaExceeded(_)));

        // 4. HIGH-23: Self-minted `coop-sybil` stays capped at 5 packets/day even across distinct /24 IPs!
        for idx in 1..=5u8 {
            let ip = std::net::IpAddr::V4(std::net::Ipv4Addr::new(198, 51, idx, 10));
            svc.init_latent_upload_with_ip(
                &sybil_peer,
                SenderTier::WalletVerified,
                Some(ip),
                make_req(Some("qwen2.5")),
            )
            .await
            .expect("within 5/day WalletVerified cap");
        }
        let sixth = svc
            .init_latent_upload_with_ip(
                &sybil_peer,
                SenderTier::WalletVerified,
                Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
                    198, 51, 6, 10,
                ))),
                make_req(Some("qwen2.5")),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(sixth, CommsError::QuotaExceeded(_)),
            "self-minted coop-* room must stay capped at 5/day, got {sixth:?}"
        );

        // 5. HIGH-10: Reputable tier still hits non-bypassable IP-cluster ceiling (configured to 4 above).
        let rep_ip = std::net::IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 42));
        for _ in 0..4u8 {
            svc.init_latent_upload_with_ip(
                &sybil_owner,
                SenderTier::Reputable,
                Some(rep_ip),
                make_req(Some("qwen2.5")),
            )
            .await
            .expect("within reputable IP ceiling");
        }
        let rep_5 = svc
            .init_latent_upload_with_ip(
                &sybil_owner,
                SenderTier::Reputable,
                Some(rep_ip),
                make_req(Some("qwen2.5")),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(rep_5, CommsError::QuotaExceeded(_)),
            "Reputable tier must hit non-bypassable IP-cluster ceiling, got {rep_5:?}"
        );

        // 6. LOW-08: Atomic packet commit succeeds once and rejects second/concurrent commit.
        let fresh_ip = std::net::IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 77));
        let receipt = svc
            .init_latent_upload_with_ip(
                &sybil_owner,
                SenderTier::Reputable,
                Some(fresh_ip),
                make_req(Some("qwen2.5")),
            )
            .await
            .expect("init upload");
        let send_req = SendLatentMessageRequest {
            room_id: Some(fake_coop.room_id.clone()),
            to_wallet: None,
            target_wallets: None,
            target_seats: None,
            transport: LatentTransport::GcsEphemeral,
            packet_id: Some(receipt.packet_id.clone()),
            codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
            translator_sha256: Some("a".repeat(64)),
            source_family: Some("qwen2.5".into()),
            procrustes_basis_sha256: None,
            tensor_sha256: "d".repeat(64),
            shape: vec![2, 2, 2, 4, 8],
            dtype: "bf16".into(),
            byte_len: 1024,
            rope_offset: 0,
            peer_direct_uri: None,
            exact_refs: None,
        };
        let committed = svc
            .commit_packet_record_atomically(
                &receipt.packet_id,
                &sybil_owner,
                &fake_coop.room_id,
                &send_req,
                std::slice::from_ref(&sybil_peer),
                Utc::now(),
            )
            .await
            .expect("first commit succeeds");
        assert!(committed.committed);
        let double_commit = svc
            .commit_packet_record_atomically(
                &receipt.packet_id,
                &sybil_owner,
                &fake_coop.room_id,
                &send_req,
                std::slice::from_ref(&sybil_peer),
                Utc::now(),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(double_commit, CommsError::BadRequest(ref m) if m.contains("already committed")),
            "second commit must be rejected atomically, got {double_commit:?}"
        );
    }

    #[tokio::test]
    async fn join_room_enforces_policy_expiry_closed_and_enables_active_room_listing() {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));

        let owner = sol_caip(140);
        let invited = sol_caip(141);
        let outsider = sol_caip(142);

        let room = svc
            .create_swarm_room(
                &owner,
                CreateRoomRequest {
                    room_slug: Some("join-flow-room".into()),
                    members: vec![RoomMember {
                        wallet: invited.clone(),
                        seat_alias: Some("worker-1".into()),
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::Text]),
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();

        // Duplicate slug must be rejected insert-only (F4-2).
        let dup = svc
            .create_swarm_room(
                &owner,
                CreateRoomRequest {
                    room_slug: Some("join-flow-room".into()),
                    members: vec![RoomMember {
                        wallet: invited.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::Text]),
                    ttl_hours: Some(12),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(dup, CommsError::BadRequest(_)));

        // Before joining, unconsented invited member does not see room in active listings.
        assert!(svc
            .list_active_rooms_for_wallet(&invited)
            .await
            .unwrap()
            .is_empty());

        // Outsider cannot join AllowlistOnly room.
        let denied = svc.join_room(&outsider, &room.room_id).await.unwrap_err();
        assert!(matches!(denied, CommsError::Forbidden(_)));

        // Invited member accepts invitation via join_room.
        let joined = svc.join_room(&invited, &room.room_id).await.unwrap();
        assert!(joined.member_wallets.contains(&invited));
        assert!(joined.joined_wallets.contains(&invited));

        // Now invited member sees room in active listings and WS initial rooms.
        let active = svc.list_active_rooms_for_wallet(&invited).await.unwrap();
        assert!(active.iter().any(|r| r.room_id == room.room_id));
        let ws_ids = svc.list_active_room_ids_for_wallet(&invited).await.unwrap();
        assert!(ws_ids.contains(&room.room_id));

        // Closed room rejects join_room and prepare_room_write_meta.
        svc.close_room(&owner, &room.room_id).await.unwrap();
        let closed_join = svc.join_room(&invited, &room.room_id).await.unwrap_err();
        assert!(matches!(closed_join, CommsError::BadRequest(_)));
        let closed_meta = svc
            .prepare_room_write_meta(
                &room.room_id,
                RoomKind::Swarm,
                &owner,
                std::slice::from_ref(&invited),
                false,
                Utc::now(),
            )
            .await
            .unwrap_err();
        assert!(matches!(closed_meta, CommsError::BadRequest(_)));
    }

    #[tokio::test]
    async fn expired_room_is_rejected_on_read_write_ws_add_member_and_join() {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));

        let owner = sol_caip(145);
        let peer = sol_caip(146);
        let extra = sol_caip(147);

        let room = svc
            .create_swarm_room(
                &owner,
                CreateRoomRequest {
                    room_slug: Some("expiring-room".into()),
                    members: vec![RoomMember {
                        wallet: peer.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::Text]),
                    ttl_hours: Some(1),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();

        // Enforce max_total_messages inside prepare_room_write_meta (F4-2).
        {
            let mut store = svc.test_store.lock().unwrap();
            let r = store.rooms.get_mut(&room.room_id).unwrap();
            r.policy.max_total_messages = Some(1);
        }
        svc.send_room_text(
            &owner,
            SendRoomTextRequest {
                room_id: room.room_id.clone(),
                text: "msg 1".into(),
                target_wallets: None,
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .unwrap();
        let cap_err = svc
            .prepare_room_write_meta(
                &room.room_id,
                RoomKind::Swarm,
                &owner,
                std::slice::from_ref(&peer),
                false,
                Utc::now(),
            )
            .await
            .unwrap_err();
        assert!(matches!(cap_err, CommsError::QuotaExceeded(_)));

        // Expire the room in test_store (F4-3).
        {
            let mut store = svc.test_store.lock().unwrap();
            let r = store.rooms.get_mut(&room.room_id).unwrap();
            r.policy.max_total_messages = None;
            r.expires_at = Some(FirestoreTimestamp(Utc::now() - Duration::seconds(5)));
        }

        assert!(matches!(
            svc.get_room_for_member(&owner, &room.room_id)
                .await
                .unwrap_err(),
            CommsError::Gone(_)
        ));
        assert!(matches!(
            svc.authorize_ws_subscribe(&owner, &room.room_id)
                .await
                .unwrap_err(),
            CommsError::Gone(_)
        ));
        assert!(matches!(
            svc.join_room(&peer, &room.room_id).await.unwrap_err(),
            CommsError::Gone(_)
        ));
        assert!(matches!(
            svc.add_room_member(
                &owner,
                &room.room_id,
                RoomMember {
                    wallet: extra,
                    seat_alias: None,
                    role: MemberRole::Worker,
                    team_id: None,
                    muted: false,
                }
            )
            .await
            .unwrap_err(),
            CommsError::Gone(_)
        ));
        assert!(matches!(
            svc.prepare_room_write_meta(
                &room.room_id,
                RoomKind::Swarm,
                &owner,
                std::slice::from_ref(&peer),
                false,
                Utc::now(),
            )
            .await
            .unwrap_err(),
            CommsError::Gone(_)
        ));
    }

    #[tokio::test]
    async fn packet_id_validation_blocks_path_traversal_and_receipt_exposes_max_bytes() {
        assert!(validate_packet_id("lp_0123456789abcdef").is_ok());
        assert!(validate_packet_id("").is_err());
        assert!(validate_packet_id("../other_col/doc").is_err());
        assert!(validate_packet_id("lp_foo/bar").is_err());
        assert!(validate_packet_id("lp..bad").is_err());
        assert!(validate_packet_id(&"a".repeat(129)).is_err());

        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));
        let caller = sol_caip(149);
        let err = svc
            .open_latent_blob(&caller, "../secret/doc")
            .await
            .err()
            .expect("expected BadRequest");
        assert!(matches!(err, CommsError::BadRequest(_)));

        let receipt = InitLatentUploadReceipt {
            packet_id: "lp_test".into(),
            room_id: "swarm:test".into(),
            object_name: "latent-packets/lp_test.safetensors".into(),
            upload_url: "https://storage.googleapis.com/upload/session/1".into(),
            required_content_length: 2048,
            max_bytes: 2048,
            content_type: "application/octet-stream".into(),
            expires_at: Utc::now(),
        };
        let v = serde_json::to_value(&receipt).unwrap();
        assert_eq!(v["max_bytes"], 2048);
        assert_eq!(v["required_content_length"], 2048);
    }

    #[tokio::test]
    async fn s09b_p1_01_dm_and_swarm_text_enforce_mutes_daily_quotas_and_canonical_dm_ids() {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(
            Arc::clone(&inbox),
            hub,
            Arc::new(DisabledLatentBlobStorage),
        );
        let alice = sol_caip(161);
        let bob = sol_caip(162);
        let dm_room = inbox::pairwise_thread_id(&alice, &bob);

        // 1. Bogus / unsorted / self DM room IDs are rejected.
        let bogus_err = svc
            .send_room_text(
                &alice,
                SendRoomTextRequest {
                    room_id: format!("dm:{alice}|not-a-wallet"),
                    text: "spam".into(),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(bogus_err, CommsError::BadRequest(_)));

        let self_dm_err = svc
            .send_room_text(
                &alice,
                SendRoomTextRequest {
                    room_id: format!("dm:{alice}|{alice}"),
                    text: "self".into(),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(self_dm_err, CommsError::BadRequest(_)));

        // 2. Recipient muting the DM thread blocks dm: text sends cleanly.
        inbox.test_mute_thread(&bob, &dm_room);
        let muted_err = svc
            .send_room_text(
                &alice,
                SendRoomTextRequest {
                    room_id: dm_room.clone(),
                    text: "should be blocked".into(),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(muted_err, CommsError::Forbidden(_)));

        // 3. Swarm rooms get default RPM + max_total_messages, enforce mutes, and share daily send quotas (25/day for SessionVerified).
        let charlie = sol_caip(163);
        let room = svc
            .create_swarm_room(
                &alice,
                CreateRoomRequest {
                    room_slug: Some("quota-test".into()),
                    members: vec![RoomMember {
                        wallet: charlie.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![CommsModality::Text]),
                    ttl_hours: Some(1),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            room.policy.max_messages_per_min,
            Some(DEFAULT_SWARM_ROOM_RPM)
        );
        assert_eq!(
            room.policy.max_total_messages,
            Some(DEFAULT_SWARM_MAX_TOTAL_MESSAGES)
        );

        // Recipient muting the swarm room blocks broadcast when all recipients muted.
        inbox.test_mute_thread(&charlie, &room.room_id);
        let room_muted_err = svc
            .send_room_text(
                &alice,
                SendRoomTextRequest {
                    room_id: room.room_id.clone(),
                    text: "muted room broadcast".into(),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(room_muted_err, CommsError::Forbidden(_)));

        // Exhaust SessionVerified 25/day send quota via DM to an unmuted peer.
        let dave = sol_caip(164);
        let alice_dave_dm = inbox::pairwise_thread_id(&alice, &dave);
        for i in 0..inbox::limits::SENDS_PER_DAY_SESSION_VERIFIED {
            svc.send_room_text(
                &alice,
                SendRoomTextRequest {
                    room_id: alice_dave_dm.clone(),
                    text: format!("dm #{i}"),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: None,
                },
            )
            .await
            .expect("within daily send quota");
        }
        let quota_err = svc
            .send_room_text(
                &alice,
                SendRoomTextRequest {
                    room_id: alice_dave_dm,
                    text: "dm over quota".into(),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(quota_err, CommsError::QuotaExceeded(_)),
            "26th dm send for SessionVerified wallet must fail with QuotaExceeded, got: {quota_err:?}"
        );
    }

    #[tokio::test]
    async fn s09b_p1_08_discover_latent_peers_uses_ttl_cache_and_invalidates_on_update() {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));
        let peer_a = sol_caip(171);
        let peer_b = sol_caip(172);

        svc.set_latent_capabilities(
            &peer_a,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                codecs: vec![platos_codec()],
                transports: vec![LatentTransport::GcsEphemeral],
                allowed_peers: vec![],
                peer_direct_endpoint: None,
                max_packet_bytes: None,
            },
        )
        .await
        .unwrap();

        // 10 consecutive discovery calls inside TTL must trigger only 1 backing scan.
        for _ in 0..10 {
            let peers = svc.discover_latent_peers(None, None, None).await.unwrap();
            assert_eq!(peers.len(), 1);
            assert_eq!(peers[0].wallet, peer_a);
        }
        assert_eq!(svc.test_store.lock().unwrap().enabled_capabilities_scans, 1);

        // Updating capabilities invalidates the local cache immediately.
        svc.set_latent_capabilities(
            &peer_b,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                codecs: vec![platos_codec()],
                transports: vec![LatentTransport::GcsEphemeral],
                allowed_peers: vec![],
                peer_direct_endpoint: None,
                max_packet_bytes: None,
            },
        )
        .await
        .unwrap();
        let peers_after = svc.discover_latent_peers(None, None, None).await.unwrap();
        assert_eq!(peers_after.len(), 2);
        assert_eq!(svc.test_store.lock().unwrap().enabled_capabilities_scans, 2);
    }

    #[tokio::test]
    async fn discover_latent_peers_hides_synthetic_e2e_codecs_unless_explicitly_requested() {
        assert!(is_synthetic_e2e_codec("platos-key/e2e-kv64-v1"));
        assert!(is_synthetic_e2e_codec("e2e-smoke-codec"));
        assert!(!is_synthetic_e2e_codec("platos-key/v1"));
        assert!(!is_synthetic_e2e_codec("swarm-kv/qwen3-14b-v1"));

        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));
        let real_peer = sol_caip(173);
        let e2e_peer = sol_caip(174);

        let mut e2e_codec = platos_codec();
        e2e_codec.codec_id = "platos-key/e2e-kv64-smoke".into();

        svc.set_latent_capabilities(
            &real_peer,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                codecs: vec![platos_codec()],
                transports: vec![LatentTransport::GcsEphemeral],
                allowed_peers: vec![],
                peer_direct_endpoint: None,
                max_packet_bytes: None,
            },
        )
        .await
        .unwrap();

        svc.set_latent_capabilities(
            &e2e_peer,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                codecs: vec![e2e_codec.clone()],
                transports: vec![LatentTransport::GcsEphemeral],
                allowed_peers: vec![],
                peer_direct_endpoint: None,
                max_packet_bytes: None,
            },
        )
        .await
        .unwrap();

        // Default unfiltered discovery hides synthetic E2E-only peer records.
        let default_peers = svc.discover_latent_peers(None, None, None).await.unwrap();
        assert_eq!(default_peers.len(), 1);
        assert_eq!(default_peers[0].wallet, real_peer);

        // Exact codec_id lookup still returns the synthetic E2E peer so CI harnesses pass.
        let e2e_peers = svc
            .discover_latent_peers(None, Some(&e2e_codec.codec_id), None)
            .await
            .unwrap();
        assert_eq!(e2e_peers.len(), 1);
        assert_eq!(e2e_peers[0].wallet, e2e_peer);
    }

    #[tokio::test]
    async fn mcp11_unified_authorize_room_write_enforces_mutes_rpm_and_lru_eviction() {
        let alice = sol_caip(181);
        let bob = sol_caip(182);
        let inbox = Arc::new(
            Inbox::new_for_test()
                .with_test_wallet_verified(&alice)
                .with_test_wallet_verified(&bob),
        );
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(
            Arc::clone(&inbox),
            hub,
            Arc::new(DisabledLatentBlobStorage),
        );

        // Register shared codec + peer_direct capability on both peers.
        for w in [&alice, &bob] {
            svc.set_latent_capabilities(
                w,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                    codecs: vec![platos_codec()],
                    transports: vec![LatentTransport::PeerDirect],
                    allowed_peers: vec![alice.clone(), bob.clone()],
                    peer_direct_endpoint: Some("https://kv.swarm.tips/pkt".into()),
                    max_packet_bytes: None,
                },
            )
            .await
            .unwrap();
        }

        // Create swarm room with bob muted initially and max_messages_per_min = 2.
        let room = svc
            .create_swarm_room(
                &alice,
                CreateRoomRequest {
                    room_slug: Some("mcp11-acl".into()),
                    members: vec![RoomMember {
                        wallet: bob.clone(),
                        seat_alias: Some("bob".into()),
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: true,
                    }],
                    allowed_modalities: None,
                    ttl_hours: Some(24),
                    require_shared_codec_for_latent: Some(true),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .unwrap();
        {
            let mut store = svc.test_store.lock().unwrap();
            let r = store.rooms.get_mut(&room.room_id).unwrap();
            r.policy.max_messages_per_min = Some(2);
        }

        let mk_latent =
            |room_id: Option<String>, to_wallet: Option<String>| SendLatentMessageRequest {
                room_id,
                to_wallet,
                target_wallets: None,
                target_seats: None,
                transport: LatentTransport::PeerDirect,
                packet_id: None,
                codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                translator_sha256: Some("a".repeat(64)),
                source_family: Some("qwen2.5".into()),
                procrustes_basis_sha256: None,
                tensor_sha256: "b".repeat(64),
                shape: vec![2, 2, 2, 4, 8],
                dtype: "bf16".into(),
                byte_len: 1024,
                rope_offset: 0,
                peer_direct_uri: Some("https://kv.swarm.tips/pkt/1".into()),
                exact_refs: None,
            };

        // 1. Muted room member (`m.muted == true`) MUST be blocked on BOTH text AND latent!
        let text_muted = svc
            .send_room_text(
                &bob,
                SendRoomTextRequest {
                    room_id: room.room_id.clone(),
                    text: "blocked".into(),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(text_muted, CommsError::Forbidden(_)));

        let latent_muted = svc
            .send_latent_message(
                &bob,
                SenderTier::WalletVerified,
                mk_latent(Some(room.room_id.clone()), None),
            )
            .await
            .unwrap_err();
        assert!(matches!(latent_muted, CommsError::Forbidden(_)));

        // 2. Unmute bob -> shared per-room RPM (`max_messages_per_min = 2`) counts BOTH text
        //    and latent messages together; the 3rd message (latent OR text) hits RateLimited!
        {
            let mut store = svc.test_store.lock().unwrap();
            let r = store.rooms.get_mut(&room.room_id).unwrap();
            for m in &mut r.members {
                m.muted = false;
            }
        }
        svc.send_room_text(
            &bob,
            SendRoomTextRequest {
                room_id: room.room_id.clone(),
                text: "msg 1".into(),
                target_wallets: None,
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .expect("1st room message (text) succeeds");
        svc.send_latent_message(
            &bob,
            SenderTier::WalletVerified,
            mk_latent(Some(room.room_id.clone()), None),
        )
        .await
        .expect("2nd room message (latent) succeeds");
        let third_err = svc
            .send_latent_message(
                &bob,
                SenderTier::WalletVerified,
                mk_latent(Some(room.room_id.clone()), None),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(third_err, CommsError::QuotaExceeded(_)),
            "MCP-11: 3rd message must hit shared room RPM limiter, got {third_err:?}"
        );

        // 3. Recipient DM thread mute (`inbox.is_thread_muted`) blocks BOTH text AND latent!
        let dm_room = inbox::pairwise_thread_id(&alice, &bob);
        inbox.test_mute_thread(&bob, &dm_room);
        let dm_text_err = svc
            .send_room_text(
                &alice,
                SendRoomTextRequest {
                    room_id: dm_room.clone(),
                    text: "dm blocked".into(),
                    target_wallets: None,
                    target_seats: None,
                    client_msg_id: None,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(dm_text_err, CommsError::Forbidden(_)));
        let dm_latent_err = svc
            .send_latent_message(
                &alice,
                SenderTier::WalletVerified,
                mk_latent(None, Some(bob.clone())),
            )
            .await
            .unwrap_err();
        assert!(matches!(dm_latent_err, CommsError::Forbidden(_)));

        // 4. LRU eviction bounds `room_msg_limiter` at `MAX_ROOM_RATE_BUCKETS`.
        for i in 0..(MAX_ROOM_RATE_BUCKETS + 32) {
            svc.check_room_member_rate(&format!("swarm:lru-{i}"), &alice, 100)
                .unwrap();
        }
        let guard = svc.room_msg_limiter.lock().unwrap();
        assert!(
            guard.len() <= MAX_ROOM_RATE_BUCKETS,
            "MCP-11: LRU eviction must cap room_msg_limiter at MAX_ROOM_RATE_BUCKETS ({}), got {}",
            MAX_ROOM_RATE_BUCKETS,
            guard.len()
        );
    }

    #[tokio::test]
    async fn f4_1_and_f4_2_blob_revocation_and_ws_cross_pod_prune_and_close_unsubscribe() {
        let alice = sol_caip(191);
        let bob = sol_caip(192);
        let carol = sol_caip(193);
        let inbox = Arc::new(
            Inbox::new_for_test()
                .with_test_wallet_verified(&alice)
                .with_test_wallet_verified(&bob)
                .with_test_wallet_verified(&carol),
        );
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&hub),
            Arc::new(DisabledLatentBlobStorage),
        );

        let room = svc
            .create_swarm_room(
                &alice,
                CreateRoomRequest {
                    room_slug: Some("f4-audit-room".into()),
                    members: vec![RoomMember {
                        wallet: bob.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![
                        CommsModality::Text,
                        CommsModality::LatentPacket,
                    ]),
                    ttl_hours: Some(2),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: Some(false),
                    experiment_id: None,
                },
            )
            .await
            .expect("create room");
        // Mark room OpenTopic and include bob in member_wallets (simulating bob having accepted/joined).
        {
            let mut store = svc.test_store.lock().unwrap();
            let r = store.rooms.get_mut(&room.room_id).unwrap();
            r.policy.access_gate = RoomAccessGate::OpenTopic;
            if !r.member_wallets.contains(&bob) {
                r.member_wallets.push(bob.clone());
            }
        }

        // Register WS connections for alice, bob, carol.
        let (_conn_a, mut rx_alice) = svc.hub.connect(&alice, vec![room.room_id.clone()]);
        let (_conn_b, mut rx_bob) = svc.hub.connect(&bob, vec![room.room_id.clone()]);
        let (_conn_c, mut rx_carol) = svc.hub.connect(&carol, vec![]);

        // Seed a committed latent blob in `room` with bob authorized.
        let now = Utc::now();
        let packet_id = "lp_f41test0001".to_string();
        {
            let mut store = svc.test_store.lock().unwrap();
            store.packets.insert(
                packet_id.clone(),
                LatentPacketRecord {
                    packet_id: packet_id.clone(),
                    object_name: format!("latent-packets/{packet_id}.safetensors"),
                    from_wallet: alice.clone(),
                    room_id: room.room_id.clone(),
                    authorized_recipients: vec![bob.clone()],
                    codec_id: "plato-key-v1".into(),
                    translator_sha256: None,
                    source_family: None,
                    procrustes_basis_sha256: None,
                    tensor_sha256: "a".repeat(64),
                    shape: vec![4],
                    dtype: "f32".into(),
                    byte_len: 64,
                    committed: true,
                    downloads_remaining: 4,
                    created_at: FirestoreTimestamp(now),
                    expires_at: FirestoreTimestamp(now + Duration::hours(1)),
                },
            );
        }

        // Active member Bob CAN authorize blob download.
        svc.authorize_and_debit_blob_download(&bob, &packet_id, now)
            .await
            .expect("active member bob can download blob");

        // Simulate cross-pod kick: Bob was removed from the Firestore room doc on Pod A,
        // while Bob's WS subscription STILL sits stale in Pod B's local hub!
        {
            let mut store = svc.test_store.lock().unwrap();
            let r = store.rooms.get_mut(&room.room_id).unwrap();
            r.members.retain(|m| m.wallet != bob);
            r.member_wallets.retain(|w| w != &bob);
            r.joined_wallets.retain(|w| w != &bob);
        }
        assert!(svc.hub.connected_room_members(&room.room_id).contains(&bob));

        // F4.1: Kicked Bob MUST be denied blob download even though `authorized_recipients` still listed him!
        let kicked_blob_err = svc
            .authorize_and_debit_blob_download(&bob, &packet_id, now)
            .await
            .expect_err("F4.1: kicked member must be blocked from downloading latent blob");
        assert!(matches!(kicked_blob_err, CommsError::Forbidden(_)));

        // F4.2 (join_room): Carol joins -> Alice receives MemberJoined, kicked Bob does NOT and is pruned!
        svc.join_room(&carol, &room.room_id)
            .await
            .expect("carol joins room");
        assert!(
            matches!(rx_alice.try_recv(), Ok(HubFrame::MemberJoined { .. })),
            "active member alice must receive MemberJoined"
        );
        assert!(
            rx_bob.try_recv().is_err(),
            "F4.2: kicked bob with stale WS subscription must NOT receive MemberJoined"
        );
        assert!(
            !svc.hub.connected_room_members(&room.room_id).contains(&bob),
            "F4.2: stale subscription for kicked bob must be pruned on join_room"
        );

        // F4.2 (deliver_live_frame): Re-inject stale WS subscription for Bob, send a text message,
        // verify Bob does NOT receive it and is pruned from hub!
        svc.hub.subscribe(&bob, &room.room_id);
        assert!(svc.hub.connected_room_members(&room.room_id).contains(&bob));
        svc.send_room_text(
            &alice,
            SendRoomTextRequest {
                room_id: room.room_id.clone(),
                text: "secret after kick".into(),
                target_wallets: None,
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .expect("alice sends room text");
        assert!(rx_bob.try_recv().is_err());
        assert!(
            !svc.hub.connected_room_members(&room.room_id).contains(&bob),
            "F4.2: deliver_live_frame must prune stale WS subscriptions"
        );
        // Drain carol's frames so channel stays clean.
        while rx_carol.try_recv().is_ok() {}

        // F4.1 (closed room) & F4.2 (close_room unsubscribes all connected members):
        assert!(svc
            .hub
            .connected_room_members(&room.room_id)
            .contains(&alice));
        assert!(svc
            .hub
            .connected_room_members(&room.room_id)
            .contains(&carol));
        svc.close_room(&alice, &room.room_id)
            .await
            .expect("owner closes room");
        assert!(
            svc.hub.connected_room_members(&room.room_id).is_empty(),
            "F4.2: close_room must unsubscribe all connected members from hub"
        );
        // Even owner Alice cannot download latent blob once room is closed!
        let closed_blob_err = svc
            .authorize_and_debit_blob_download(&alice, &packet_id, now)
            .await
            .expect_err("F4.1: closed room must block latent blob download");
        assert!(matches!(closed_blob_err, CommsError::Gone(_)));
    }

    #[tokio::test]
    async fn invited_ws_member_not_in_member_wallets_receives_text_and_latent_and_kicked_is_pruned()
    {
        let alice = sol_caip(201);
        let bob = sol_caip(202);
        let carol = sol_caip(203);
        let inbox = Arc::new(
            Inbox::new_for_test()
                .with_test_wallet_verified(&alice)
                .with_test_wallet_verified(&bob)
                .with_test_wallet_verified(&carol),
        );
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::clone(&hub),
            Arc::new(DisabledLatentBlobStorage),
        );

        // Bob has NOT pre-consented to Alice, so HIGH-22 excludes Bob from `room.member_wallets`
        // while keeping Bob as an authoritative invited member in `room.members`.
        let room = svc
            .create_swarm_room(
                &alice,
                CreateRoomRequest {
                    room_slug: Some("e2e-invited-ws-fanout".into()),
                    members: vec![RoomMember {
                        wallet: bob.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![
                        CommsModality::Text,
                        CommsModality::LatentPacket,
                    ]),
                    ttl_hours: Some(2),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: Some(false),
                    experiment_id: None,
                },
            )
            .await
            .expect("create swarm room");
        assert!(room.members.iter().any(|m| m.wallet == bob));
        assert!(
            !room.member_wallets.contains(&bob),
            "HIGH-22: unconsented bob must stay out of listing index member_wallets"
        );

        // Bob explicitly subscribes over WS after room creation.
        let (_conn_a, mut rx_alice) = svc.hub.connect(&alice, vec![room.room_id.clone()]);
        let (_conn_b, mut rx_bob) = svc.hub.connect(&bob, vec![room.room_id.clone()]);

        // 1. Alice sends live text -> Bob MUST receive it and stay subscribed in hub!
        svc.send_room_text(
            &alice,
            SendRoomTextRequest {
                room_id: room.room_id.clone(),
                text: "hello invited ws worker".into(),
                target_wallets: None,
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .expect("alice sends text");
        assert!(
            matches!(rx_bob.try_recv(), Ok(HubFrame::RoomMessage(_))),
            "invited WS-subscribed member bob must receive live text frame"
        );
        assert!(
            svc.hub.connected_room_members(&room.room_id).contains(&bob),
            "invited member bob must NOT be pruned from hub"
        );
        while rx_alice.try_recv().is_ok() {}

        // 2. Bob opts into latent capabilities (OpenToTrusted / AllowlistOnly with Alice) and Alice sends latent packet -> Bob receives it!
        svc.set_latent_capabilities(
            &bob,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::AllowlistOnly,
                codecs: vec![platos_codec()],
                transports: vec![LatentTransport::PeerDirect],
                allowed_peers: vec![alice.clone()],
                peer_direct_endpoint: Some("https://bob.example.test/kv".into()),
                max_packet_bytes: None,
            },
        )
        .await
        .expect("bob sets latent capabilities");
        svc.send_latent_message(
            &alice,
            SenderTier::WalletVerified,
            SendLatentMessageRequest {
                room_id: Some(room.room_id.clone()),
                to_wallet: None,
                target_wallets: Some(vec![bob.clone()]),
                target_seats: None,
                transport: LatentTransport::PeerDirect,
                packet_id: None,
                codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                translator_sha256: Some("a".repeat(64)),
                source_family: Some("olmo-2".into()),
                procrustes_basis_sha256: None,
                tensor_sha256: "b".repeat(64),
                shape: vec![2, 2, 2, 4, 8],
                dtype: "bf16".into(),
                byte_len: 512,
                rope_offset: 0,
                peer_direct_uri: Some("https://alice.example.test/kv/1".into()),
                exact_refs: None,
            },
        )
        .await
        .expect("alice sends latent packet");
        assert!(
            matches!(rx_bob.try_recv(), Ok(HubFrame::RoomMessage(_))),
            "invited WS-subscribed member bob must receive live latent frame"
        );
        assert!(svc.hub.connected_room_members(&room.room_id).contains(&bob));

        // 3. Adding Carol notifies Bob (who is in room.members even though not in member_wallets).
        svc.add_room_member(
            &alice,
            &room.room_id,
            RoomMember {
                wallet: carol.clone(),
                seat_alias: None,
                role: MemberRole::Worker,
                team_id: None,
                muted: false,
            },
        )
        .await
        .expect("add carol");
        assert!(
            matches!(rx_bob.try_recv(), Ok(HubFrame::MemberJoined { .. })),
            "invited WS-subscribed member bob must receive MemberJoined"
        );

        // 4. Once Bob is actually removed from `room.members`, Bob IS pruned and receives nothing.
        {
            let mut store = svc.test_store.lock().unwrap();
            let r = store.rooms.get_mut(&room.room_id).unwrap();
            r.members.retain(|m| m.wallet != bob);
        }
        svc.send_room_text(
            &alice,
            SendRoomTextRequest {
                room_id: room.room_id.clone(),
                text: "after removal".into(),
                target_wallets: None,
                target_seats: None,
                client_msg_id: None,
            },
        )
        .await
        .expect("alice sends after bob removed");
        assert!(rx_bob.try_recv().is_err());
        assert!(
            !svc.hub.connected_room_members(&room.room_id).contains(&bob),
            "removed member must be pruned from hub"
        );
    }

    #[tokio::test]
    async fn disclosure_7_anonymized_room_blocks_target_wallets_oracle_supports_target_seats_and_redacts_latent_errors(
    ) {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));

        let alice = sol_caip(201);
        let bob = sol_caip(202);
        let carol = sol_caip(203);
        let outsider = sol_caip(204);

        // Create an anonymized game room with seats: alice (seat_a), bob (seat_b), carol (seat_c, muted).
        let now = Utc::now();
        let mut policy = RoomPolicy::default_game_policy(6);
        policy.anonymize_wallets = true;
        policy.allowed_modalities = vec![CommsModality::Text, CommsModality::LatentPacket];
        policy.allow_peer_direct_transport = true;
        let room = CommsRoomDoc {
            room_id: "game:anon-sec-7".into(),
            kind: RoomKind::Game,
            owner_wallet: alice.clone(),
            members: vec![
                RoomMember {
                    wallet: alice.clone(),
                    seat_alias: Some("seat_a".into()),
                    role: MemberRole::Worker,
                    team_id: Some(0),
                    muted: false,
                },
                RoomMember {
                    wallet: bob.clone(),
                    seat_alias: Some("seat_b".into()),
                    role: MemberRole::Worker,
                    team_id: Some(1),
                    muted: false,
                },
                RoomMember {
                    wallet: carol.clone(),
                    seat_alias: Some("seat_c".into()),
                    role: MemberRole::Observer,
                    team_id: Some(2),
                    muted: true,
                },
            ],
            member_wallets: vec![alice.clone(), bob.clone(), carol.clone()],
            joined_wallets: Vec::new(),
            policy,
            shared_codecs: Vec::new(),
            closed: false,
            experiment_id: None,
            next_seq: 0,
            message_count: 0,
            created_at: FirestoreTimestamp(now),
            updated_at: FirestoreTimestamp(now),
            expires_at: Some(FirestoreTimestamp(now + Duration::hours(24))),
        };
        svc.insert_room_if_absent(&room)
            .await
            .expect("create anonymized game room");

        // (a) Muted member Carol probing `target_wallets` on anonymized room gets 400 BadRequest
        //     identically for BOTH real member Bob and non-member Outsider (closes silent oracle!).
        for probe in [&bob, &outsider] {
            let err = svc
                .send_room_text(
                    &carol,
                    SendRoomTextRequest {
                        room_id: room.room_id.clone(),
                        text: "probe".into(),
                        target_wallets: Some(vec![probe.clone()]),
                        target_seats: None,
                        client_msg_id: None,
                    },
                )
                .await
                .expect_err("muted member probing target_wallets must get 400");
            assert!(
                matches!(err, CommsError::BadRequest(ref m) if m.contains("target_wallets is forbidden")),
                "expected 400 BadRequest for probe {probe}, got {err:?}"
            );
        }

        // (b) Unmuted member Alice using `target_wallets` on anonymized text & latent sends gets 400 BadRequest.
        let txt_err = svc
            .send_room_text(
                &alice,
                SendRoomTextRequest {
                    room_id: room.room_id.clone(),
                    text: "whisper".into(),
                    target_wallets: Some(vec![bob.clone()]),
                    target_seats: None,
                    client_msg_id: None,
                },
            )
            .await
            .expect_err("target_wallets on anonymized text send must fail 400");
        assert!(matches!(txt_err, CommsError::BadRequest(_)));

        let lat_err = svc
            .send_latent_message(
                &alice,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: Some(vec![bob.clone()]),
                    target_seats: None,
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: None,
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 512,
                    rope_offset: 0,
                    peer_direct_uri: Some("https://alice.example.test/kv/1".into()),
                    exact_refs: None,
                },
            )
            .await
            .expect_err("target_wallets on anonymized latent send must fail 400");
        assert!(matches!(lat_err, CommsError::BadRequest(_)));

        // (d) Broadcast latent error on anonymized room (before Bob opts in) MUST contain ZERO
        //     raw CAIP-10 peer wallets and instead reference `seat \`seat_b\``!
        let bcast_err = svc
            .send_latent_message(
                &alice,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: None,
                    target_seats: None,
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: None,
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 512,
                    rope_offset: 0,
                    peer_direct_uri: Some("https://alice.example.test/kv/1".into()),
                    exact_refs: None,
                },
            )
            .await
            .expect_err("broadcast latent send without Bob opt-in must fail 403");
        let bcast_msg = bcast_err.to_string();
        assert!(
            !bcast_msg.contains(&bob)
                && !bcast_msg.contains(&alice)
                && !bcast_msg.contains("solana:"),
            "anonymized latent error leaked raw CAIP-10 wallet: {bcast_msg}"
        );
        assert!(
            bcast_msg.contains("seat `seat_b`"),
            "expected seat alias in anonymized error, got: {bcast_msg}"
        );

        // Also test accept_policy Forbidden error on anonymized room redacts BOTH sender & recipient!
        svc.set_latent_capabilities(
            &bob,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::AllowlistOnly,
                codecs: vec![platos_codec()],
                transports: vec![LatentTransport::PeerDirect],
                allowed_peers: vec![], // Alice not allowlisted
                peer_direct_endpoint: Some("https://bob.example.test/kv".into()),
                max_packet_bytes: None,
            },
        )
        .await
        .expect("bob enables allowlist-only");
        let policy_err = svc
            .send_latent_message(
                &alice,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: None,
                    target_seats: Some(vec!["seat_b".into()]),
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: None,
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 512,
                    rope_offset: 0,
                    peer_direct_uri: Some("https://alice.example.test/kv/1".into()),
                    exact_refs: None,
                },
            )
            .await
            .expect_err("allowlist rejection must occur");
        let policy_msg = policy_err.to_string();
        assert!(
            !policy_msg.contains(&bob)
                && !policy_msg.contains(&alice)
                && !policy_msg.contains("solana:"),
            "anonymized accept_policy error leaked raw wallet: {policy_msg}"
        );
        assert!(policy_msg.contains("seat `seat_b`"));

        // (c) `target_seats` works cleanly on anonymized latent sends once Bob accepts RoomMembersOnly!
        svc.set_latent_capabilities(
            &bob,
            SetLatentCapabilitiesRequest {
                enabled: true,
                accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                codecs: vec![platos_codec()],
                transports: vec![LatentTransport::PeerDirect],
                allowed_peers: vec![],
                peer_direct_endpoint: Some("https://bob.example.test/kv".into()),
                max_packet_bytes: None,
            },
        )
        .await
        .expect("bob enables room_members_only");
        let receipt = svc
            .send_latent_message(
                &alice,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: None,
                    target_seats: Some(vec!["seat_b".into()]),
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: None,
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 512,
                    rope_offset: 0,
                    peer_direct_uri: Some("https://alice.example.test/kv/1".into()),
                    exact_refs: None,
                },
            )
            .await
            .expect("target_seats latent send on anonymized room must succeed");
        assert!(receipt.recipients.is_empty());
        assert_eq!(receipt.recipient_seats, vec!["seat_b".to_string()]);
    }

    #[tokio::test]
    async fn ghsa_8372_n3_expired_latent_capabilities_blocked_across_all_4_paths() {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));

        let owner = sol_caip(211);
        let peer = sol_caip(212);

        // Both opt into latent capabilities with `peer` allowlisting `owner`.
        for (w, allowed) in [(&owner, vec![peer.clone()]), (&peer, vec![owner.clone()])] {
            svc.set_latent_capabilities(
                w,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: LatentAcceptPolicy::AllowlistOnly,
                    codecs: vec![platos_codec()],
                    transports: vec![LatentTransport::PeerDirect],
                    allowed_peers: allowed,
                    peer_direct_endpoint: Some("https://peer.example.test/kv".into()),
                    max_packet_bytes: None,
                },
            )
            .await
            .expect("set latent capabilities");
        }

        // Force `peer`'s capabilities to be expired (`expires_at` in the past).
        {
            let mut store = svc.test_store.lock().unwrap();
            let doc = store.capabilities.get_mut(&peer).unwrap();
            doc.expires_at = Some(Utc::now() - Duration::minutes(5));
        }

        // Path 1: `get_latent_capabilities` returns `None` for expired doc.
        assert!(
            svc.get_latent_capabilities(&peer).await.unwrap().is_none(),
            "expired capabilities must not be returned by get_latent_capabilities"
        );

        // Path 2: `member_consented_to_swarm_owner` rejects expired `allowed_peers` consent.
        assert!(
            !svc.member_consented_to_swarm_owner(&peer, &owner, true)
                .await
                .unwrap(),
            "expired capabilities must NOT satisfy swarm-room owner consent"
        );
        let room = svc
            .create_swarm_room(
                &owner,
                CreateRoomRequest {
                    room_slug: Some("expired-consent-room".into()),
                    members: vec![RoomMember {
                        wallet: peer.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![
                        CommsModality::Text,
                        CommsModality::LatentPacket,
                    ]),
                    ttl_hours: Some(2),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .expect("create_swarm_room succeeds without auto-subscribing non-consenting peer");
        assert!(
            !room.member_wallets.contains(&peer),
            "expired capabilities must NOT auto-add peer into indexed member_wallets"
        );
        assert!(
            room.shared_codecs.is_empty(),
            "expired capabilities must NOT contribute to room.shared_codecs"
        );

        // Path 3: `compute_room_shared_codecs` excludes expired capabilities -> empty intersection.
        let mut policy = RoomPolicy::default_game_policy(4);
        policy.allowed_modalities = vec![CommsModality::Text, CommsModality::LatentPacket];
        let shared = svc
            .compute_room_shared_codecs(
                &policy,
                &[
                    RoomMember {
                        wallet: owner.clone(),
                        seat_alias: None,
                        role: MemberRole::Coordinator,
                        team_id: None,
                        muted: false,
                    },
                    RoomMember {
                        wallet: peer.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    },
                ],
            )
            .await
            .unwrap();
        assert!(
            shared.is_empty(),
            "compute_room_shared_codecs must return empty when any member's capabilities expired"
        );

        // Path 4: `resolve_and_authorize_latent_targets` blocks direct latent send to expired peer.
        let send_err = svc
            .send_latent_message(
                &owner,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: None,
                    to_wallet: Some(peer.clone()),
                    target_wallets: None,
                    target_seats: None,
                    transport: LatentTransport::PeerDirect,
                    packet_id: None,
                    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
                    translator_sha256: Some("a".repeat(64)),
                    source_family: None,
                    procrustes_basis_sha256: None,
                    tensor_sha256: "b".repeat(64),
                    shape: vec![2, 2, 2, 4, 8],
                    dtype: "bf16".into(),
                    byte_len: 512,
                    rope_offset: 0,
                    peer_direct_uri: Some("https://owner.example.test/kv/1".into()),
                    exact_refs: None,
                },
            )
            .await
            .expect_err("send_latent_message must block recipient with expired capabilities");
        assert!(
            matches!(send_err, CommsError::Forbidden(ref m) if m.contains("expired")),
            "expected Forbidden expired error, got {send_err:?}"
        );

        // Also check disabled (non-expired) capabilities cannot satisfy `member_consented_to_swarm_owner`,
        // while `get_latent_capabilities` still returns non-expired disabled docs to the owner.
        {
            let mut store = svc.test_store.lock().unwrap();
            let doc = store.capabilities.get_mut(&peer).unwrap();
            doc.enabled = false;
            doc.expires_at = Some(Utc::now() + Duration::hours(1));
        }
        assert!(svc.get_latent_capabilities(&peer).await.unwrap().is_some());
        assert!(!svc
            .member_consented_to_swarm_owner(&peer, &owner, true)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn audit_finding_5_join_and_add_member_exclude_expired_capabilities_from_shared_codecs() {
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let svc = CommsService::new_for_test(inbox, hub, Arc::new(DisabledLatentBlobStorage));

        let owner = sol_caip(221);
        let active_peer = sol_caip(222);
        let expired_added = sol_caip(223);
        let expired_joiner = sol_caip(224);

        for w in [&owner, &active_peer, &expired_added, &expired_joiner] {
            svc.set_latent_capabilities(
                w,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: LatentAcceptPolicy::RoomMembersOnly,
                    codecs: vec![platos_codec()],
                    transports: vec![LatentTransport::PeerDirect],
                    allowed_peers: vec![owner.clone()],
                    peer_direct_endpoint: Some("https://peer.example.test/kv".into()),
                    max_packet_bytes: None,
                },
            )
            .await
            .expect("set latent capabilities");
        }

        // Expire `expired_added` and `expired_joiner` while keeping `enabled == true`.
        {
            let mut store = svc.test_store.lock().unwrap();
            for w in [&expired_added, &expired_joiner] {
                store.capabilities.get_mut(w).unwrap().expires_at =
                    Some(Utc::now() - Duration::minutes(10));
            }
        }

        // 1. Create a latent room with `owner` + `active_peer` -> shared_codecs populated.
        let room = svc
            .create_swarm_room(
                &owner,
                CreateRoomRequest {
                    room_slug: Some("finding5-add-member".into()),
                    members: vec![RoomMember {
                        wallet: active_peer.clone(),
                        seat_alias: None,
                        role: MemberRole::Worker,
                        team_id: None,
                        muted: false,
                    }],
                    allowed_modalities: Some(vec![
                        CommsModality::Text,
                        CommsModality::LatentPacket,
                    ]),
                    ttl_hours: Some(2),
                    require_shared_codec_for_latent: Some(false),
                    require_archived_transport: None,
                    experiment_id: None,
                },
            )
            .await
            .expect("create latent room");
        assert_eq!(
            room.shared_codecs,
            vec!["platos-key/smollm2-qwen2.5-kv64-v1".to_string()]
        );

        // `add_room_member` with an expired-capability member MUST clear `shared_codecs`!
        let after_add = svc
            .add_room_member(
                &owner,
                &room.room_id,
                RoomMember {
                    wallet: expired_added.clone(),
                    seat_alias: None,
                    role: MemberRole::Worker,
                    team_id: None,
                    muted: false,
                },
            )
            .await
            .expect("add expired member");
        assert!(
            after_add.shared_codecs.is_empty(),
            "add_room_member must NOT include expired member capabilities in room.shared_codecs: {:?}",
            after_add.shared_codecs
        );

        // 2. OpenTopic latent room: `join_room` by unlisted `expired_joiner` MUST clear `shared_codecs`!
        let now = Utc::now();
        let mut open_policy = RoomPolicy::default_game_policy(8);
        open_policy.access_gate = RoomAccessGate::OpenTopic;
        open_policy.anonymize_wallets = false;
        open_policy.allowed_modalities = vec![CommsModality::Text, CommsModality::LatentPacket];
        let open_room = CommsRoomDoc {
            room_id: "swarm:finding5-join-room".into(),
            kind: RoomKind::Swarm,
            owner_wallet: owner.clone(),
            members: vec![
                RoomMember {
                    wallet: owner.clone(),
                    seat_alias: None,
                    role: MemberRole::Coordinator,
                    team_id: None,
                    muted: false,
                },
                RoomMember {
                    wallet: active_peer.clone(),
                    seat_alias: None,
                    role: MemberRole::Worker,
                    team_id: None,
                    muted: false,
                },
            ],
            member_wallets: vec![owner.clone(), active_peer.clone()],
            joined_wallets: vec![owner.clone(), active_peer.clone()],
            policy: open_policy,
            shared_codecs: vec!["platos-key/smollm2-qwen2.5-kv64-v1".into()],
            closed: false,
            experiment_id: None,
            next_seq: 0,
            message_count: 0,
            created_at: FirestoreTimestamp(now),
            updated_at: FirestoreTimestamp(now),
            expires_at: Some(FirestoreTimestamp(now + Duration::hours(2))),
        };
        svc.insert_room_if_absent(&open_room).await.unwrap();
        let after_join = svc
            .join_room(&expired_joiner, &open_room.room_id)
            .await
            .expect("expired joiner joins open room");
        assert!(
            after_join.shared_codecs.is_empty(),
            "join_room must NOT retain/include expired joiner capabilities in room.shared_codecs: {:?}",
            after_join.shared_codecs
        );
    }

    #[test]
    fn audit_finding_8_anonymized_project_room_sorts_members_by_seat_alias_not_wallet() {
        // Deliberately pair lexicographically smaller EVM wallet with `"z_seat"`,
        // middle Solana wallet with `"a_seat"`, and largest Solana wallet with `"m_seat"`.
        let evm_wallet =
            inbox::mailbox_address("0x1111111111111111111111111111111111111111").unwrap();
        let sol_lo = sol_caip(1);
        let sol_hi = sol_caip(250);
        assert!(evm_wallet < sol_lo);

        // Store `members` sorted by raw wallet (mirroring `create_swarm_room`/`join_room`).
        let mut raw_members = vec![
            RoomMember {
                wallet: evm_wallet.clone(),
                seat_alias: Some("z_seat".into()),
                role: MemberRole::Player,
                team_id: Some(1),
                muted: false,
            },
            RoomMember {
                wallet: sol_lo.clone(),
                seat_alias: Some("a_seat".into()),
                role: MemberRole::Player,
                team_id: Some(2),
                muted: false,
            },
            RoomMember {
                wallet: sol_hi.clone(),
                seat_alias: Some("m_seat".into()),
                role: MemberRole::Player,
                team_id: Some(3),
                muted: false,
            },
        ];
        raw_members.sort_by(|a, b| a.wallet.cmp(&b.wallet));

        let now = Utc::now();
        let mut policy = RoomPolicy::default_game_policy(6);
        policy.anonymize_wallets = true;
        let room = CommsRoomDoc {
            room_id: "game:finding8-sort".into(),
            kind: RoomKind::Game,
            owner_wallet: sol_lo.clone(),
            members: raw_members,
            member_wallets: vec![evm_wallet.clone(), sol_lo.clone(), sol_hi.clone()],
            joined_wallets: Vec::new(),
            policy,
            shared_codecs: Vec::new(),
            closed: false,
            experiment_id: None,
            next_seq: 0,
            message_count: 0,
            created_at: FirestoreTimestamp(now),
            updated_at: FirestoreTimestamp(now),
            expires_at: Some(FirestoreTimestamp(now + Duration::hours(2))),
        };

        let projected = project_room_for_caller(&room, &sol_lo);
        let seats: Vec<Option<&str>> = projected
            .members
            .iter()
            .map(|m| m.seat_alias.as_deref())
            .collect();
        assert_eq!(
            seats,
            vec![Some("a_seat"), Some("m_seat"), Some("z_seat")],
            "anonymized project_room_for_caller MUST sort strictly by seat_alias, never wallet order"
        );
        // Peer wallets remain empty; only caller keeps its own wallet.
        assert_eq!(projected.members[0].wallet, sol_lo);
        assert!(projected.members[1].wallet.is_empty());
        assert!(projected.members[2].wallet.is_empty());

        // R-2: When multiple members have `seat_alias: None`, caller's position MUST NOT
        // reveal how many hidden peer wallets sort lexicographically before vs after caller.
        let mut none_room = room;
        for m in &mut none_room.members {
            m.seat_alias = None;
        }
        let proj_evm = project_room_for_caller(&none_room, &evm_wallet);
        let proj_mid = project_room_for_caller(&none_room, &sol_lo);
        let proj_hi = project_room_for_caller(&none_room, &sol_hi);
        for (label, p, caller) in [
            ("evm_lo", &proj_evm, &evm_wallet),
            ("sol_mid", &proj_mid, &sol_lo),
            ("sol_hi", &proj_hi, &sol_hi),
        ] {
            assert!(
                p.members[0].wallet.is_empty() && p.members[1].wallet.is_empty(),
                "{label}: redacted peers must sort before caller deterministically"
            );
            assert_eq!(
                &p.members[2].wallet, caller,
                "{label}: caller must always land at identical index regardless of hidden wallet sort order"
            );
        }
    }
}
