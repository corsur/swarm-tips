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
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use swarm_comms::{
    canonical_dm_room_id, intersect_shared_codecs, validate_codec_id, validate_dtype,
    validate_exact_refs, validate_peer_direct_uri, validate_room_id, validate_safetensors_prefix,
    validate_sha256_hex, validate_shape, BlobError, BlobStream, CommsModality, CommsPayload,
    HubDeliveryStats, HubFrame, LatentAcceptPolicy, LatentBlobStorage, LatentCapabilitiesDoc,
    LatentCodecSpec, LatentPacketEnvelope, LatentTransport, MemberRole, PublicLatentPeerView,
    RealtimeHub, RoomAccessGate, RoomKind, RoomMember, RoomMessage, RoomPolicy,
    MAX_LATENT_PACKET_BYTES, MAX_ROOM_MEMBERS, MIN_LATENT_PACKET_BYTES,
    SAFETENSORS_HEADER_MAX_BYTES,
};
use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const LATENT_CAPABILITIES_COLLECTION: &str = "latent_capabilities";
pub const COMMS_ROOMS_COLLECTION: &str = "comms_rooms";
pub const COMMS_MESSAGES_SUBCOLLECTION: &str = "messages";
pub const LATENT_PACKETS_COLLECTION: &str = "latent_packets";
pub const LATENT_QUOTAS_COLLECTION: &str = "latent_quotas";

pub const LATENT_PACKET_TTL_HOURS: i64 = 24;
pub const LATENT_QUOTA_TTL_DAYS: i64 = 3;
pub const MAX_CONCURRENT_BLOB_DOWNLOADS: usize = 8;
pub const DEFAULT_ROOM_TTL_HOURS: u64 = 24;
pub const MAX_ROOM_TTL_HOURS: u64 = 168;
pub const MAX_DISCOVER_PEERS: usize = 20;
pub const MAX_HISTORY_PAGE: u32 = 100;

/// Daily per-tier latent packet & byte limits (`0` for Unproven).
pub fn latent_tier_limits(tier: SenderTier) -> (u32, u64) {
    match tier {
        SenderTier::Unproven => (0, 0),
        SenderTier::SessionVerified => (20, 64 * 1024 * 1024),
        SenderTier::WalletVerified => (100, 256 * 1024 * 1024),
        SenderTier::Reputable => (500, 1024 * 1024 * 1024),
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
            Self::BadRequest(_) => "bad_request",
            Self::Unauthorized(_) => "unauthorized",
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
            InboxError::Rejected(r) => Self::Forbidden(format!("{}: {r:?}", r.reason())),
            InboxError::Internal(err) => Self::Internal(err),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommsRoomDoc {
    pub room_id: String,
    pub kind: RoomKind,
    pub owner_wallet: String,
    pub members: Vec<RoomMember>,
    pub policy: RoomPolicy,
    #[serde(default)]
    pub shared_codecs: Vec<String>,
    #[serde(default)]
    pub closed: bool,
    pub created_at: FirestoreTimestamp,
    pub updated_at: FirestoreTimestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<FirestoreTimestamp>,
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
    pub created_at: FirestoreTimestamp,
    pub expires_at: FirestoreTimestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LatentQuotaDoc {
    wallet: String,
    date: String,
    packets_today: u32,
    bytes_today: u64,
    expires_at: FirestoreTimestamp,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomSendReceipt {
    pub msg_id: String,
    pub room_id: String,
    pub modality: CommsModality,
    pub recipients: Vec<String>,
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
}

pub struct CommsService {
    db: Option<Arc<FirestoreDb>>,
    inbox: Arc<Inbox>,
    hub: Arc<RealtimeHub>,
    blob: Arc<dyn LatentBlobStorage>,
    download_sem: Arc<Semaphore>,
    #[cfg(test)]
    test_store: std::sync::Mutex<TestCommsStore>,
}

impl CommsService {
    pub fn new(
        db: Arc<FirestoreDb>,
        inbox: Arc<Inbox>,
        hub: Arc<RealtimeHub>,
        blob: Arc<dyn LatentBlobStorage>,
    ) -> Self {
        Self {
            db: Some(db),
            inbox,
            hub,
            blob,
            download_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_BLOB_DOWNLOADS)),
            #[cfg(test)]
            test_store: std::sync::Mutex::new(TestCommsStore::default()),
        }
    }

    #[cfg(test)]
    pub fn new_for_test(
        inbox: Arc<Inbox>,
        hub: Arc<RealtimeHub>,
        blob: Arc<dyn LatentBlobStorage>,
    ) -> Self {
        Self {
            db: None,
            inbox,
            hub,
            blob,
            download_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_BLOB_DOWNLOADS)),
            test_store: std::sync::Mutex::new(TestCommsStore::default()),
        }
    }

    pub fn hub(&self) -> &Arc<RealtimeHub> {
        &self.hub
    }

    pub fn inbox(&self) -> &Arc<Inbox> {
        &self.inbox
    }

    // -----------------------------------------------------------------------
    // 1. Latent capabilities & peer discovery
    // -----------------------------------------------------------------------

    pub async fn set_latent_capabilities(
        &self,
        wallet_caip10: &str,
        req: SetLatentCapabilitiesRequest,
    ) -> Result<LatentCapabilitiesDoc, CommsError> {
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

        let doc = LatentCapabilitiesDoc {
            wallet: wallet_caip10.to_string(),
            enabled: req.enabled,
            accept_policy: req.accept_policy,
            codecs: req.codecs,
            transports: req.transports,
            allowed_peers: normalized_peers,
            peer_direct_endpoint: req.peer_direct_endpoint,
            max_packet_bytes: req.max_packet_bytes.unwrap_or(MAX_LATENT_PACKET_BYTES),
            updated_at: Utc::now(),
        };
        doc.validate()?;
        self.save_capabilities(&doc).await?;
        Ok(doc)
    }

    pub async fn get_latent_capabilities(
        &self,
        wallet_caip10: &str,
    ) -> Result<Option<LatentCapabilitiesDoc>, CommsError> {
        self.load_capabilities(wallet_caip10).await
    }

    pub async fn discover_latent_peers(
        &self,
        wallet_filter: Option<&str>,
        codec_id: Option<&str>,
        anchor_family: Option<&str>,
    ) -> Result<Vec<PublicLatentPeerView>, CommsError> {
        if let Some(raw_wallet) = wallet_filter.filter(|s| !s.trim().is_empty()) {
            let caip = inbox::mailbox_address(raw_wallet)
                .map_err(|e| CommsError::BadRequest(format!("invalid wallet: {e}")))?;
            return match self.load_capabilities(&caip).await? {
                Some(doc) if doc.enabled => Ok(vec![doc.to_public_view()]),
                _ => Ok(Vec::new()),
            };
        }
        if let Some(cid) = codec_id.filter(|s| !s.is_empty()) {
            validate_codec_id(cid)?;
        }
        let all = self.list_enabled_capabilities().await?;
        let filtered: Vec<PublicLatentPeerView> = all
            .into_iter()
            .filter(|doc| {
                if !doc.enabled {
                    return false;
                }
                if let Some(cid) = codec_id.filter(|s| !s.is_empty()) {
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
            })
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

        let mut by_wallet: HashMap<String, RoomMember> = HashMap::new();
        for mut m in req.members {
            let caip = inbox::mailbox_address(&m.wallet).map_err(|e| {
                CommsError::BadRequest(format!("invalid member wallet `{}`: {e}", m.wallet))
            })?;
            m.wallet = caip.clone();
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

        let ttl_hours = req
            .ttl_hours
            .unwrap_or(DEFAULT_ROOM_TTL_HOURS)
            .clamp(1, MAX_ROOM_TTL_HOURS);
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
        };
        policy.validate()?;

        let shared_codecs = self.compute_room_shared_codecs(&members).await?;
        let now = Utc::now();
        let expires_at = now
            .checked_add_signed(Duration::hours(ttl_hours as i64))
            .unwrap_or(now);
        let doc = CommsRoomDoc {
            room_id: room_id.clone(),
            kind: RoomKind::Swarm,
            owner_wallet: owner_caip10.to_string(),
            members,
            policy,
            shared_codecs,
            closed: false,
            created_at: FirestoreTimestamp(now),
            updated_at: FirestoreTimestamp(now),
            expires_at: Some(FirestoreTimestamp(expires_at)),
        };
        if self.load_room(&room_id).await?.is_some() {
            return Err(CommsError::BadRequest(format!(
                "room `{room_id}` already exists"
            )));
        }
        self.save_room(&doc).await?;
        for m in &doc.members {
            self.hub.subscribe(&m.wallet, &doc.room_id);
        }
        Ok(doc)
    }

    pub async fn get_room_for_member(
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
        Ok(room)
    }

    pub async fn add_room_member(
        &self,
        caller_caip10: &str,
        room_id: &str,
        mut member: RoomMember,
    ) -> Result<CommsRoomDoc, CommsError> {
        validate_room_id(room_id)?;
        let mut room = self
            .load_room(room_id)
            .await?
            .ok_or_else(|| CommsError::NotFound(format!("room `{room_id}` not found")))?;
        if room.owner_wallet != caller_caip10 {
            return Err(CommsError::Forbidden(
                "only the room owner may modify membership".into(),
            ));
        }
        if room.closed {
            return Err(CommsError::BadRequest("room is closed".into()));
        }
        member.wallet = inbox::mailbox_address(&member.wallet)
            .map_err(|e| CommsError::BadRequest(format!("invalid member wallet: {e}")))?;
        if !room.members.iter().any(|m| m.wallet == member.wallet) {
            if room.members.len() >= usize::from(room.policy.max_members) {
                return Err(CommsError::BadRequest("room is at max_members".into()));
            }
            room.members.push(member.clone());
            room.members.sort_by(|a, b| a.wallet.cmp(&b.wallet));
        }
        room.shared_codecs = self.compute_room_shared_codecs(&room.members).await?;
        room.updated_at = FirestoreTimestamp(Utc::now());
        self.save_room(&room).await?;
        self.hub.subscribe(&member.wallet, &room.room_id);
        let _ = self.hub.broadcast_room(
            &room.room_id,
            None,
            HubFrame::MemberJoined {
                room_id: room.room_id.clone(),
                wallet: member.wallet,
                seat_alias: member.seat_alias,
            },
        );
        Ok(room)
    }

    pub async fn close_room(
        &self,
        caller_caip10: &str,
        room_id: &str,
    ) -> Result<CommsRoomDoc, CommsError> {
        validate_room_id(room_id)?;
        let mut room = self
            .load_room(room_id)
            .await?
            .ok_or_else(|| CommsError::NotFound(format!("room `{room_id}` not found")))?;
        if room.owner_wallet != caller_caip10 {
            return Err(CommsError::Forbidden(
                "only the room owner may close this room".into(),
            ));
        }
        room.closed = true;
        room.updated_at = FirestoreTimestamp(Utc::now());
        self.save_room(&room).await?;
        Ok(room)
    }

    pub async fn list_active_room_ids_for_wallet(
        &self,
        wallet_caip10: &str,
    ) -> Result<Vec<String>, CommsError> {
        let rooms = self.list_all_rooms().await?;
        let now = Utc::now();
        Ok(rooms
            .into_iter()
            .filter(|r| {
                !r.closed
                    && r.expires_at.as_ref().is_none_or(|e| e.0 > now)
                    && r.members.iter().any(|m| m.wallet == wallet_caip10)
            })
            .map(|r| r.room_id)
            .collect())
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
                let _ = self.get_room_for_member(wallet_caip10, room_id).await?;
                Ok(())
            }
        }
    }

    // -----------------------------------------------------------------------
    // 3. Universal Neuralese Upload, Validation, Send & Streaming Fetch
    // -----------------------------------------------------------------------

    pub async fn init_latent_upload(
        &self,
        from_caip10: &str,
        tier: SenderTier,
        req: InitLatentUploadRequest,
    ) -> Result<InitLatentUploadReceipt, CommsError> {
        if !self.blob.is_configured() {
            return Err(CommsError::Unavailable(
                "LATENT_PACKETS_BUCKET is not configured; use peer_direct transport".into(),
            ));
        }
        validate_codec_id(&req.codec_id)?;
        if let Some(ref sha) = req.translator_sha256 {
            validate_sha256_hex(sha, "translator_sha256")?;
        }
        if let Some(ref sha) = req.procrustes_basis_sha256 {
            validate_sha256_hex(sha, "procrustes_basis_sha256")?;
        }
        validate_sha256_hex(&req.tensor_sha256, "tensor_sha256")?;
        validate_shape(&req.shape)?;
        validate_dtype(&req.dtype)?;
        if !(MIN_LATENT_PACKET_BYTES..=MAX_LATENT_PACKET_BYTES).contains(&req.byte_len) {
            return Err(CommsError::BadRequest(format!(
                "byte_len must be in {MIN_LATENT_PACKET_BYTES}..={MAX_LATENT_PACKET_BYTES}"
            )));
        }

        let (room_id, room_kind, recipients) = self
            .resolve_and_authorize_latent_targets(
                from_caip10,
                req.room_id.as_deref(),
                req.to_wallet.as_deref(),
                req.target_wallets.as_deref(),
                &req.codec_id,
                req.translator_sha256.as_deref(),
                &req.dtype,
                req.byte_len,
                LatentTransport::GcsEphemeral,
            )
            .await?;
        let _ = room_kind;

        let now = Utc::now();
        self.check_and_increment_latent_quota(from_caip10, tier, req.byte_len, now)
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

        let record = LatentPacketRecord {
            packet_id: packet_id.clone(),
            object_name: object_name.clone(),
            from_wallet: from_caip10.to_string(),
            room_id: room_id.clone(),
            authorized_recipients: recipients,
            codec_id: req.codec_id,
            translator_sha256: req.translator_sha256,
            source_family: req.source_family,
            procrustes_basis_sha256: req.procrustes_basis_sha256,
            tensor_sha256: req.tensor_sha256,
            shape: req.shape,
            dtype: req.dtype,
            byte_len: req.byte_len,
            committed: false,
            created_at: FirestoreTimestamp(now),
            expires_at: FirestoreTimestamp(expires_at),
        };
        self.save_packet_record(&record).await?;

        Ok(InitLatentUploadReceipt {
            packet_id,
            room_id,
            object_name,
            upload_url,
            required_content_length: req.byte_len,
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
        if let Some(ref sha) = req.translator_sha256 {
            validate_sha256_hex(sha, "translator_sha256")?;
        }
        if let Some(ref sha) = req.procrustes_basis_sha256 {
            validate_sha256_hex(sha, "procrustes_basis_sha256")?;
        }
        validate_sha256_hex(&req.tensor_sha256, "tensor_sha256")?;
        validate_shape(&req.shape)?;
        validate_dtype(&req.dtype)?;
        if !(MIN_LATENT_PACKET_BYTES..=MAX_LATENT_PACKET_BYTES).contains(&req.byte_len) {
            return Err(CommsError::BadRequest(format!(
                "byte_len must be in {MIN_LATENT_PACKET_BYTES}..={MAX_LATENT_PACKET_BYTES}"
            )));
        }
        if let Some(ref refs) = req.exact_refs {
            validate_exact_refs(refs)?;
        }

        let (room_id, room_kind, recipients) = self
            .resolve_and_authorize_latent_targets(
                from_caip10,
                req.room_id.as_deref(),
                req.to_wallet.as_deref(),
                req.target_wallets.as_deref(),
                &req.codec_id,
                req.translator_sha256.as_deref(),
                &req.dtype,
                req.byte_len,
                req.transport,
            )
            .await?;

        let now = Utc::now();
        let (packet_id, blob_path, peer_direct_uri, expires_at) = match req.transport {
            LatentTransport::GcsEphemeral => {
                let pid = req.packet_id.as_deref().ok_or_else(|| {
                    CommsError::BadRequest(
                        "gcs_ephemeral send requires packet_id from init_upload".into(),
                    )
                })?;
                let mut record = self
                    .load_packet_record(pid)
                    .await?
                    .ok_or_else(|| CommsError::NotFound(format!("packet `{pid}` not found")))?;
                if record.from_wallet != from_caip10 {
                    return Err(CommsError::Forbidden(
                        "packet_id belongs to a different sender".into(),
                    ));
                }
                if record.room_id != room_id {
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
                // Verify object uploaded to GCS with exact byte_len and valid safetensors prefix.
                let head = self
                    .blob
                    .head_object(&record.object_name)
                    .await?
                    .ok_or_else(|| {
                        CommsError::BadRequest(
                            "latent blob not uploaded to GCS yet (PUT to upload_url first)".into(),
                        )
                    })?;
                if head.size_bytes != record.byte_len {
                    return Err(CommsError::BadRequest(format!(
                        "uploaded GCS object is {} B, expected {} B",
                        head.size_bytes, record.byte_len
                    )));
                }
                let prefix = self
                    .blob
                    .read_prefix_range(&record.object_name, SAFETENSORS_HEADER_MAX_BYTES)
                    .await?;
                let _header_info = validate_safetensors_prefix(
                    &prefix,
                    record.byte_len,
                    &record.shape,
                    &record.dtype,
                )?;

                record.committed = true;
                record.authorized_recipients = recipients.clone();
                self.save_packet_record(&record).await?;
                let path = format!("/v1/comms/latent/{pid}/blob");
                (pid.to_string(), Some(path), None, Some(record.expires_at.0))
            }
            LatentTransport::PeerDirect => {
                let uri = req.peer_direct_uri.as_deref().ok_or_else(|| {
                    CommsError::BadRequest("peer_direct send requires peer_direct_uri".into())
                })?;
                validate_peer_direct_uri(uri)?;
                // Charge packet-count quota (0 cloud bytes for peer_direct).
                self.check_and_increment_latent_quota(from_caip10, tier, 0, now)
                    .await?;
                let pid = req
                    .packet_id
                    .unwrap_or_else(|| format!("pd_{}", uuid::Uuid::new_v4().simple()));
                (pid, None, Some(uri.to_string()), None)
            }
        };

        let envelope = LatentPacketEnvelope {
            packet_id: packet_id.clone(),
            codec_id: req.codec_id,
            translator_sha256: req.translator_sha256,
            source_family: req.source_family,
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
            untrusted_data: true,
        };
        envelope.validate()?;

        let msg_id = make_msg_id(now);
        let msg = RoomMessage {
            msg_id: msg_id.clone(),
            room_id: room_id.clone(),
            from_wallet: from_caip10.to_string(),
            from_seat: self.member_seat_alias(&room_id, from_caip10).await?,
            target_wallets: req.target_wallets.map(|_| recipients.clone()),
            payload: CommsPayload::LatentPacket(Box::new(envelope.clone())),
            sent_at: now,
            untrusted_data: true,
        };
        self.save_room_message(&msg).await?;

        if room_kind == RoomKind::Dm {
            if let Some(recipient) = recipients.first() {
                let envelope_json = serde_json::to_string(&envelope)
                    .context("serialize latent envelope for DM mirror")?;
                let _ = self
                    .inbox
                    .deliver_latent_dm_mirror(from_caip10, recipient, &room_id, envelope_json, now)
                    .await?;
            }
        }

        let stats =
            self.deliver_live_frame(&room_id, &recipients, HubFrame::RoomMessage(Box::new(msg)));
        Ok(RoomSendReceipt {
            msg_id,
            room_id,
            modality: CommsModality::LatentPacket,
            recipients,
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
        let payload = CommsPayload::Text { text: req.text };
        payload.validate()?;

        let recipients = match kind {
            RoomKind::Dm => {
                let (a, b) = parse_dm_room_members(&req.room_id)?;
                if from_caip10 == a {
                    vec![b]
                } else if from_caip10 == b {
                    vec![a]
                } else {
                    return Err(CommsError::Forbidden(
                        "sender is not a member of this dm room".into(),
                    ));
                }
            }
            RoomKind::Swarm | RoomKind::Game | RoomKind::Task => {
                let room = self.get_room_for_member(from_caip10, &req.room_id).await?;
                if room.closed {
                    return Err(CommsError::BadRequest("room is closed".into()));
                }
                if !room.policy.allows_modality(CommsModality::Text) {
                    return Err(CommsError::Forbidden(
                        "room policy does not allow text modality".into(),
                    ));
                }
                resolve_room_targets(&room, from_caip10, req.target_wallets.as_deref())?
            }
        };

        let now = Utc::now();
        let msg_id = make_msg_id(now);
        let msg = RoomMessage {
            msg_id: msg_id.clone(),
            room_id: req.room_id.clone(),
            from_wallet: from_caip10.to_string(),
            from_seat: self.member_seat_alias(&req.room_id, from_caip10).await?,
            target_wallets: req.target_wallets.map(|_| recipients.clone()),
            payload,
            sent_at: now,
            untrusted_data: true,
        };
        self.save_room_message(&msg).await?;
        let stats = self.deliver_live_frame(
            &req.room_id,
            &recipients,
            HubFrame::RoomMessage(Box::new(msg)),
        );
        Ok(RoomSendReceipt {
            msg_id,
            room_id: req.room_id,
            modality: CommsModality::Text,
            recipients,
            live_delivered: stats.delivered,
            blob_path: None,
            packet_id: None,
        })
    }

    pub async fn list_room_messages(
        &self,
        caller_caip10: &str,
        room_id: &str,
        after_cursor: Option<&str>,
        limit: u32,
    ) -> Result<Vec<RoomMessage>, CommsError> {
        self.authorize_ws_subscribe(caller_caip10, room_id).await?;
        let limit = limit.clamp(1, MAX_HISTORY_PAGE);
        let all = self
            .load_room_messages(room_id, after_cursor, limit)
            .await?;
        // Filter targeted whispers so a member only reads broadcasts or messages addressed to them / sent by them.
        Ok(all
            .into_iter()
            .filter(|m| {
                m.from_wallet == caller_caip10
                    || m.target_wallets
                        .as_ref()
                        .is_none_or(|targets| targets.iter().any(|w| w == caller_caip10))
            })
            .collect())
    }

    pub async fn open_latent_blob(
        &self,
        caller_caip10: &str,
        packet_id: &str,
    ) -> Result<OpenedLatentBlob, CommsError> {
        let record = self
            .load_packet_record(packet_id)
            .await?
            .ok_or_else(|| CommsError::NotFound(format!("packet `{packet_id}` not found")))?;
        if !record.committed {
            return Err(CommsError::NotFound("packet has not been committed".into()));
        }
        if record.expires_at.0 <= Utc::now() {
            return Err(CommsError::Gone("latent packet has expired".into()));
        }
        let authorized = record.from_wallet == caller_caip10
            || record
                .authorized_recipients
                .iter()
                .any(|w| w == caller_caip10);
        if !authorized {
            return Err(CommsError::Forbidden(
                "caller is not an authorized recipient of this latent packet".into(),
            ));
        }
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
    // Internal authorization & persistence helpers
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    async fn resolve_and_authorize_latent_targets(
        &self,
        from_caip10: &str,
        room_id_arg: Option<&str>,
        to_wallet_arg: Option<&str>,
        target_wallets_arg: Option<&[String]>,
        codec_id: &str,
        translator_sha256: Option<&str>,
        dtype: &str,
        byte_len: u64,
        transport: LatentTransport,
    ) -> Result<(String, RoomKind, Vec<String>), CommsError> {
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
        let recipients = match room_kind {
            RoomKind::Dm => {
                let (a, b) = parse_dm_room_members(&room_id)?;
                if from_caip10 == a {
                    vec![b]
                } else if from_caip10 == b {
                    vec![a]
                } else {
                    return Err(CommsError::Forbidden(
                        "sender is not a member of this dm room".into(),
                    ));
                }
            }
            RoomKind::Swarm | RoomKind::Game | RoomKind::Task => {
                let room = self.get_room_for_member(from_caip10, &room_id).await?;
                if room.closed {
                    return Err(CommsError::BadRequest("room is closed".into()));
                }
                if !room.policy.allows_modality(CommsModality::LatentPacket) {
                    return Err(CommsError::Forbidden(
                        "room policy forbids LatentPacket modality".into(),
                    ));
                }
                resolve_room_targets(&room, from_caip10, target_wallets_arg)?
            }
        };

        if recipients.is_empty() {
            return Err(CommsError::BadRequest(
                "no target recipients resolved for latent packet".into(),
            ));
        }

        // Fail-closed consent + codec check on EVERY recipient.
        for recipient in &recipients {
            let caps = self.load_capabilities(recipient).await?.ok_or_else(|| {
                CommsError::Forbidden(format!(
                    "recipient `{recipient}` has not opted into latent communication"
                ))
            })?;
            if !caps.enabled {
                return Err(CommsError::Forbidden(format!(
                    "recipient `{recipient}` has disabled latent communication"
                )));
            }
            if !caps.transports.contains(&transport) {
                return Err(CommsError::Forbidden(format!(
                    "recipient `{recipient}` does not accept transport `{transport:?}`"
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
                    "recipient `{recipient}` does not support codec_id `{codec_id}`"
                )));
            };
            if let Some(ref pinned_sha) = codec.translator_sha256 {
                if translator_sha256 != Some(pinned_sha.as_str()) {
                    return Err(CommsError::Forbidden(format!(
                        "recipient `{recipient}` pins translator_sha256={pinned_sha} for codec `{codec_id}`"
                    )));
                }
            }
            if !codec.dtypes.iter().any(|d| d == dtype) {
                return Err(CommsError::BadRequest(format!(
                    "recipient `{recipient}` does not accept dtype `{dtype}` for codec `{codec_id}`"
                )));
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
                LatentAcceptPolicy::RoomMembersOnly => {
                    caps.allowed_peers.iter().any(|w| w == from_caip10)
                        || matches!(room_kind, RoomKind::Swarm | RoomKind::Game)
                }
            };
            if !allowed {
                return Err(CommsError::Forbidden(format!(
                    "sender `{from_caip10}` is not authorized under recipient `{recipient}` accept_policy ({:?})",
                    caps.accept_policy
                )));
            }
        }

        Ok((room_id, room_kind, recipients))
    }

    async fn check_and_increment_latent_quota(
        &self,
        wallet: &str,
        tier: SenderTier,
        bytes_delta: u64,
        now: DateTime<Utc>,
    ) -> Result<(), CommsError> {
        let (max_packets, max_bytes) = latent_tier_limits(tier);
        if max_packets == 0 {
            return Err(CommsError::Forbidden(
                "wallet ownership verification required before sending latent packets".into(),
            ));
        }
        let day = now.format("%Y%m%d").to_string();
        let key = format!("{wallet}:{day}");
        let mut quota = self.load_quota(&key).await?.unwrap_or(LatentQuotaDoc {
            wallet: wallet.to_string(),
            date: day,
            packets_today: 0,
            bytes_today: 0,
            expires_at: FirestoreTimestamp(
                now.checked_add_signed(Duration::days(LATENT_QUOTA_TTL_DAYS))
                    .unwrap_or(now),
            ),
        });
        let next_packets = quota.packets_today.saturating_add(1);
        let next_bytes = quota.bytes_today.saturating_add(bytes_delta);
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
        quota.packets_today = next_packets;
        quota.bytes_today = next_bytes;
        self.save_quota(&key, &quota).await
    }

    async fn compute_room_shared_codecs(
        &self,
        members: &[RoomMember],
    ) -> Result<Vec<String>, CommsError> {
        let mut docs = Vec::with_capacity(members.len());
        for m in members {
            match self.load_capabilities(&m.wallet).await? {
                Some(doc) if doc.enabled => docs.push(doc),
                _ => return Ok(Vec::new()),
            }
        }
        Ok(intersect_shared_codecs(&docs))
    }

    async fn member_seat_alias(
        &self,
        room_id: &str,
        wallet: &str,
    ) -> Result<Option<String>, CommsError> {
        if let Some(room) = self.load_room(room_id).await? {
            return Ok(room
                .members
                .into_iter()
                .find(|m| m.wallet == wallet)
                .and_then(|m| m.seat_alias));
        }
        Ok(None)
    }

    fn deliver_live_frame(
        &self,
        room_id: &str,
        recipients: &[String],
        frame: HubFrame,
    ) -> HubDeliveryStats {
        self.hub.send_to_members(room_id, recipients, frame)
    }

    // -----------------------------------------------------------------------
    // Firestore / In-memory test storage adapters
    // -----------------------------------------------------------------------

    async fn load_capabilities(
        &self,
        wallet: &str,
    ) -> Result<Option<LatentCapabilitiesDoc>, CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            return Ok(self
                .test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .capabilities
                .get(wallet)
                .cloned());
        }
        let db = self.db.as_ref().expect("db configured");
        let doc: Option<LatentCapabilitiesDoc> = db
            .fluent()
            .select()
            .by_id_in(LATENT_CAPABILITIES_COLLECTION)
            .obj()
            .one(wallet)
            .await
            .context("read latent_capabilities")?;
        Ok(doc)
    }

    async fn save_capabilities(&self, doc: &LatentCapabilitiesDoc) -> Result<(), CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            self.test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .capabilities
                .insert(doc.wallet.clone(), doc.clone());
            return Ok(());
        }
        let db = self.db.as_ref().expect("db configured");
        db.fluent()
            .update()
            .in_col(LATENT_CAPABILITIES_COLLECTION)
            .document_id(&doc.wallet)
            .object(doc)
            .execute::<LatentCapabilitiesDoc>()
            .await
            .context("write latent_capabilities")?;
        Ok(())
    }

    async fn list_enabled_capabilities(&self) -> Result<Vec<LatentCapabilitiesDoc>, CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            return Ok(self
                .test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .capabilities
                .values()
                .filter(|d| d.enabled)
                .cloned()
                .collect());
        }
        let db = self.db.as_ref().expect("db configured");
        let docs: Vec<LatentCapabilitiesDoc> = db
            .fluent()
            .select()
            .from(LATENT_CAPABILITIES_COLLECTION)
            .filter(|q| q.field("enabled").eq(true))
            .limit(200)
            .obj()
            .query()
            .await
            .context("list enabled latent_capabilities")?;
        Ok(docs)
    }

    async fn load_room(&self, room_id: &str) -> Result<Option<CommsRoomDoc>, CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            return Ok(self
                .test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .rooms
                .get(room_id)
                .cloned());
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

    async fn save_room(&self, doc: &CommsRoomDoc) -> Result<(), CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            self.test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .rooms
                .insert(doc.room_id.clone(), doc.clone());
            return Ok(());
        }
        let db = self.db.as_ref().expect("db configured");
        db.fluent()
            .update()
            .in_col(COMMS_ROOMS_COLLECTION)
            .document_id(&doc.room_id)
            .object(doc)
            .execute::<CommsRoomDoc>()
            .await
            .context("write comms_room")?;
        Ok(())
    }

    async fn list_all_rooms(&self) -> Result<Vec<CommsRoomDoc>, CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            return Ok(self
                .test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .rooms
                .values()
                .cloned()
                .collect());
        }
        let db = self.db.as_ref().expect("db configured");
        let docs: Vec<CommsRoomDoc> = db
            .fluent()
            .select()
            .from(COMMS_ROOMS_COLLECTION)
            .limit(200)
            .obj()
            .query()
            .await
            .context("list comms_rooms")?;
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

    async fn load_room_messages(
        &self,
        room_id: &str,
        after_cursor: Option<&str>,
        limit: u32,
    ) -> Result<Vec<RoomMessage>, CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            let store = self.test_store.lock().unwrap_or_else(|p| p.into_inner());
            let mut msgs = store.messages.get(room_id).cloned().unwrap_or_default();
            msgs.sort_by(|a, b| a.msg_id.cmp(&b.msg_id));
            if let Some(after) = after_cursor.filter(|s| !s.is_empty()) {
                msgs.retain(|m| m.msg_id.as_str() > after);
            }
            msgs.truncate(limit as usize);
            return Ok(msgs);
        }
        let db = self.db.as_ref().expect("db configured");
        let parent = db
            .parent_path(COMMS_ROOMS_COLLECTION, room_id)
            .context("build comms_room parent path")?;
        let mut msgs: Vec<RoomMessage> = db
            .fluent()
            .select()
            .from(COMMS_MESSAGES_SUBCOLLECTION)
            .parent(&parent)
            .order_by([(
                firestore::path!(RoomMessage::msg_id),
                FirestoreQueryDirection::Ascending,
            )])
            .limit(MAX_HISTORY_PAGE * 2)
            .obj()
            .query()
            .await
            .context("query comms_room messages")?;
        if let Some(after) = after_cursor.filter(|s| !s.is_empty()) {
            msgs.retain(|m| m.msg_id.as_str() > after);
        }
        msgs.truncate(limit as usize);
        Ok(msgs)
    }

    async fn load_packet_record(
        &self,
        packet_id: &str,
    ) -> Result<Option<LatentPacketRecord>, CommsError> {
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

    async fn load_quota(&self, key: &str) -> Result<Option<LatentQuotaDoc>, CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            return Ok(self
                .test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .quotas
                .get(key)
                .cloned());
        }
        let db = self.db.as_ref().expect("db configured");
        let doc: Option<LatentQuotaDoc> = db
            .fluent()
            .select()
            .by_id_in(LATENT_QUOTAS_COLLECTION)
            .obj()
            .one(key)
            .await
            .context("read latent_quota")?;
        Ok(doc)
    }

    async fn save_quota(&self, key: &str, doc: &LatentQuotaDoc) -> Result<(), CommsError> {
        #[cfg(test)]
        if self.db.is_none() {
            self.test_store
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .quotas
                .insert(key.to_string(), doc.clone());
            return Ok(());
        }
        let db = self.db.as_ref().expect("db configured");
        db.fluent()
            .update()
            .in_col(LATENT_QUOTAS_COLLECTION)
            .document_id(key)
            .object(doc)
            .execute::<LatentQuotaDoc>()
            .await
            .context("write latent_quota")?;
        Ok(())
    }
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
    Ok((a.to_string(), b.to_string()))
}

fn resolve_room_targets(
    room: &CommsRoomDoc,
    from_caip10: &str,
    target_wallets: Option<&[String]>,
) -> Result<Vec<String>, CommsError> {
    if let Some(raw_targets) = target_wallets {
        if raw_targets.is_empty() {
            return Err(CommsError::BadRequest(
                "target_wallets, when provided, must be non-empty".into(),
            ));
        }
        let mut out = BTreeSet::new();
        for raw in raw_targets {
            let caip = inbox::mailbox_address(raw).map_err(|e| {
                CommsError::BadRequest(format!("invalid target_wallet `{raw}`: {e}"))
            })?;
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
                    to_wallet: bob.into(),
                    body: "spoofed latent body".into(),
                    thread_id: None,
                    intent: Some("latent_packet".into()),
                    tier: SenderTier::WalletVerified,
                    seed: false,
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
                topic_id: "town-square".into(),
                body: "public latent spam".into(),
                reply_to: None,
                intent: Some("latent_packet".into()),
                ref_id: None,
                tier: SenderTier::WalletVerified,
                seed: false,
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
    async fn peer_direct_and_poisoned_html_blob_rejection() {
        use sha2::{Digest, Sha256};
        use swarm_comms::{CommsPayload, GcsLatentBlobStorage};
        use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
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
                    peer_direct_endpoint: Some("http://10.0.0.9:9000".into()),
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
                },
            )
            .await
            .unwrap();

        // 1) peer_direct works with zero GCS calls and persists peer_direct_uri.
        let direct = svc
            .send_latent_message(
                &worker,
                SenderTier::WalletVerified,
                SendLatentMessageRequest {
                    room_id: Some(room.room_id.clone()),
                    to_wallet: None,
                    target_wallets: Some(vec![coord.clone()]),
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
                    peer_direct_uri: Some("http://10.0.0.9:9000/kv/pkt_1.safetensors".into()),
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
        match &msgs[0].payload {
            CommsPayload::LatentPacket(env) => {
                assert_eq!(
                    env.peer_direct_uri.as_deref(),
                    Some("http://10.0.0.9:9000/kv/pkt_1.safetensors")
                );
                assert_eq!(env.transport, LatentTransport::PeerDirect);
            }
            other => panic!("expected LatentPacket, got {other:?}"),
        }

        // 2) Poisoned HTML smuggled into GCS must be rejected by safetensors prefix validation!
        let html_blob =
            b"<!DOCTYPE html><html><body><script>alert('xss smuggling test payload')</script></body></html>"
                .to_vec();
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
            .and(query_param_is_missing("alt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "size": html_len.to_string(),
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
            .respond_with(ResponseTemplate::new(206).set_body_bytes(html_blob))
            .with_priority(1)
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
    }

    #[test]
    fn resolve_latent_packets_bucket_derives_prod_default_without_env_drift() {
        assert_eq!(
            crate::resolve_latent_packets_bucket(None, Some("coordination-game-prod"), false),
            Some("coordination-game-prod-lean-submissions".to_string())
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
}
