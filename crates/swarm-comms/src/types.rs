use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

/// Maximum UTF-8 byte size for any text payload or serialized control envelope.
/// Matches `mcp-server/src/inbox.rs::limits::MAX_BODY_BYTES` and `game-api/src/relay/ws.rs::MAX_TEXT_BYTES`.
pub const MAX_TEXT_BYTES: usize = 4096;
/// Default tightened text cap for anonymous multiplayer `game:` rooms.
pub const DEFAULT_GAME_MAX_TEXT_BYTES: usize = 512;
pub const MAX_CONTROL_ENVELOPE_BYTES: usize = 4096;

/// Maximum length for validated room seat aliases (ASCII `[A-Za-z0-9 _-]`, zero bidi/control chars).
pub const MAX_SEAT_ALIAS_BYTES: usize = 32;
/// Maximum length for client-supplied idempotency / optimistic rollback keys.
pub const MAX_CLIENT_MSG_ID_BYTES: usize = 128;

/// Maximum binary size for an ephemeral `safetensors` KV-cache packet (4 MiB).
/// Comfortably fits ~1.8 MB bf16 64-vector Plato's Key packets and larger 7B KV heads.
pub const MAX_LATENT_PACKET_BYTES: u64 = 4 * 1024 * 1024;
pub const MIN_LATENT_PACKET_BYTES: u64 = 64;

/// Maximum serialized UTF-8 bytes for `exact_refs` inside a `LatentPacketEnvelope`.
pub const MAX_EXACT_REFS_BYTES: usize = 1024;

/// Maximum advertised latent codecs per wallet.
pub const MAX_CODECS_PER_AGENT: usize = 8;

/// Maximum explicit peer allowlist entries per wallet.
pub const MAX_ALLOWED_PEERS: usize = 200;

/// Maximum members in a single `swarm:` or multiplayer `game:` room.
pub const MAX_ROOM_MEMBERS: usize = 64;

/// Maximum length of a `room_id` (accommodates `dm:{caip10_a}|{caip10_b}`).
pub const MAX_ROOM_ID_BYTES: usize = 400;

/// Supported tensor dtypes aligned with `policies/swarm-comms-contract.json`.
pub const ALLOWED_DTYPES: [&str; 4] = ["bf16", "fp16", "f16", "f32"];

/// Minimum per-element byte width across all supported wire dtypes (`bf16`/`fp16`/`f16` = 2 B).
pub const MIN_DTYPE_BYTE_WIDTH: u64 = 2;

/// Maximum KV token slots in a 5D `[layers, 2, kv_heads, tokens, head_dim]` tensor,
/// aligned with `policies/swarm-comms-contract.json` (`"max_kv_slots": 256`).
pub const MAX_KV_SLOTS: u32 = 256;

/// Supported RoPE alignment descriptors for KV-cache injection.
pub const ALLOWED_ROPE_MODES: [&str; 3] = ["pre_rope", "post_rope_aligned", "unrotated"];

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CommsValidationError {
    #[error("invalid room_id: {0}")]
    InvalidRoomId(String),
    #[error("invalid codec_id: {0}")]
    InvalidCodecId(String),
    #[error("invalid sha256 hex: {0}")]
    InvalidSha256(String),
    #[error("invalid dtype: {0}")]
    InvalidDtype(String),
    #[error("invalid tensor shape: {0}")]
    InvalidShape(String),
    #[error("invalid rope_mode: {0}")]
    InvalidRopeMode(String),
    #[error("invalid byte_len: {0}")]
    InvalidByteLen(String),
    #[error("invalid exact_refs: {0}")]
    InvalidExactRefs(String),
    #[error("invalid peer_direct_uri: {0}")]
    InvalidPeerUri(String),
    #[error("invalid capabilities: {0}")]
    InvalidCapabilities(String),
    #[error("invalid payload: {0}")]
    InvalidPayload(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoomKind {
    Dm,
    Task,
    Game,
    Swarm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemberRole {
    Coordinator,
    Worker,
    Player,
    Observer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CommsModality {
    Text,
    LatentPacket,
    ProtocolEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RoomAccessGate {
    AllowlistOnly,
    HandshakeOnly,
    OnChainStaked { min_staked_members: u16 },
    OpenTopic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RoomMember {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub wallet: String,
    /// Optional anonymous seat label (e.g. `"Cobalt"`, `"worker_3"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat_alias: Option<String>,
    pub role: MemberRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<u8>,
    #[serde(default)]
    pub muted: bool,
}

impl RoomMember {
    pub fn validate(&self) -> Result<(), CommsValidationError> {
        if self.wallet.trim().is_empty() || self.wallet.len() > 160 {
            return Err(CommsValidationError::InvalidPayload(
                "member wallet is required and <= 160 bytes".into(),
            ));
        }
        if let Some(ref alias) = self.seat_alias {
            validate_seat_alias(alias)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RoomPolicy {
    pub access_gate: RoomAccessGate,
    pub allowed_modalities: Vec<CommsModality>,
    pub max_members: u16,
    #[serde(default = "default_true")]
    pub require_shared_codec_for_latent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_secs: Option<u64>,
    /// When `true` (default for multiplayer `game:` rooms), wire frames,
    /// cursor history, and room metadata omit raw wallet addresses and non-teammate
    /// `team_id` values, exposing only validated `seat_alias` labels until an explicit
    /// post-match `ProtocolEvent("match_reveal")`.
    #[serde(default)]
    pub anonymize_wallets: bool,
    /// Whether `LatentTransport::PeerDirect` URIs are permitted inside this room.
    /// Always `false` for public/multiplayer `game:` rooms to prevent peer-IP/SSRF leaks.
    #[serde(default = "default_true")]
    pub allow_peer_direct_transport: bool,
    /// Optional tightened per-message UTF-8 byte cap for `CommsPayload::Text`
    /// (clamped to `1..=MAX_TEXT_BYTES`; defaults to `512` for `game:` rooms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_text_bytes: Option<usize>,
    /// Optional per-member message rate limit within this room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_messages_per_min: Option<u32>,
    /// Optional total room message cap before rejecting new writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_total_messages: Option<u64>,
    /// Explicit opt-in for research archival into `events/v1/` and
    /// `blobs/neuralese/v1/`. Defaults to `false` for private `dm:` and user
    /// `swarm:` rooms; MUST always be `false` when `linked_net_id` is set.
    #[serde(default)]
    pub research_archive_opt_in: bool,
    /// Optional parent Private Agent Network (`pnet_*`) owning this live room.
    /// Forces `research_archive_opt_in = false` and ties membership checks to
    /// the parent network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_net_id: Option<String>,
}

fn default_true() -> bool {
    true
}

impl RoomPolicy {
    /// Default hardened policy for multiplayer `game:` rooms (matches Seam Contract §7.1):
    /// anonymous seats, `Text + ProtocolEvent` only, `peer_direct` disabled, `<= 512 B` text.
    pub fn default_game_policy(max_members: u16) -> Self {
        Self {
            access_gate: RoomAccessGate::AllowlistOnly,
            allowed_modalities: vec![CommsModality::Text, CommsModality::ProtocolEvent],
            max_members: max_members.clamp(2, MAX_ROOM_MEMBERS as u16),
            require_shared_codec_for_latent: true,
            ttl_secs: Some(86_400),
            anonymize_wallets: true,
            allow_peer_direct_transport: false,
            max_text_bytes: Some(DEFAULT_GAME_MAX_TEXT_BYTES),
            max_messages_per_min: Some(30),
            max_total_messages: Some(2_000),
            research_archive_opt_in: true,
            linked_net_id: None,
        }
    }

    pub fn effective_max_text_bytes(&self) -> usize {
        self.max_text_bytes
            .unwrap_or(MAX_TEXT_BYTES)
            .clamp(1, MAX_TEXT_BYTES)
    }

    pub fn allows_modality(&self, modality: CommsModality) -> bool {
        // Defense-in-depth: OpenTopic boards NEVER allow LatentPacket even if misconfigured.
        if matches!(self.access_gate, RoomAccessGate::OpenTopic)
            && modality == CommsModality::LatentPacket
        {
            return false;
        }
        self.allowed_modalities.contains(&modality)
    }

    pub fn validate(&self) -> Result<(), CommsValidationError> {
        if self.max_members < 2 || usize::from(self.max_members) > MAX_ROOM_MEMBERS {
            return Err(CommsValidationError::InvalidPayload(format!(
                "max_members must be in 2..={MAX_ROOM_MEMBERS}"
            )));
        }
        if matches!(self.access_gate, RoomAccessGate::OpenTopic)
            && self
                .allowed_modalities
                .contains(&CommsModality::LatentPacket)
        {
            return Err(CommsValidationError::InvalidPayload(
                "LatentPacket modality is strictly forbidden on OpenTopic rooms".into(),
            ));
        }
        if self.allowed_modalities.is_empty() {
            return Err(CommsValidationError::InvalidPayload(
                "allowed_modalities must not be empty".into(),
            ));
        }
        if let Some(cap) = self.max_text_bytes {
            if cap == 0 || cap > MAX_TEXT_BYTES {
                return Err(CommsValidationError::InvalidPayload(format!(
                    "max_text_bytes must be in 1..={MAX_TEXT_BYTES}"
                )));
            }
        }
        if let Some(rpm) = self.max_messages_per_min {
            if rpm == 0 {
                return Err(CommsValidationError::InvalidPayload(
                    "max_messages_per_min must be >= 1".into(),
                ));
            }
        }
        if let Some(total) = self.max_total_messages {
            if total == 0 {
                return Err(CommsValidationError::InvalidPayload(
                    "max_total_messages must be >= 1".into(),
                ));
            }
        }
        if self.linked_net_id.is_some() && self.research_archive_opt_in {
            return Err(CommsValidationError::InvalidPayload(
                "research_archive_opt_in must be false when linked_net_id is set".into(),
            ));
        }
        Ok(())
    }
}

/// Latent packet consent gate (`anyone` is forbidden).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LatentAcceptPolicy {
    /// Only `allowed_peers`.
    AllowlistOnly,
    /// `allowed_peers` or accepted RFQ handshakes.
    HandshakeOnly,
    /// Shared room members + `allowed_peers`.
    RoomMembersOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LatentTransport {
    /// Direct peer URI (never server-fetched).
    PeerDirect,
    /// Private ephemeral GCS relay (<=4 MiB `.safetensors`).
    GcsEphemeral,
}

/// Supported latent KV-cache codec spec.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LatentCodecSpec {
    /// Codec ID (e.g. `"platos-key/smollm2-qwen2.5-kv64-v1"`).
    pub codec_id: String,
    /// Optional 64-hex translator SHA-256.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translator_sha256: Option<String>,
    /// Anchor model family (e.g. `"smollm2"`, `"qwen2.5"`).
    pub anchor_family: String,
    /// Optional 64-hex Procrustes basis SHA-256.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub procrustes_basis_sha256: Option<String>,
    /// Tensor dims `[layers, 2, kv_heads, tokens, head_dim]`.
    pub kv_shape: Vec<u32>,
    /// Supported dtypes (`bf16`, `fp16`, `f32`).
    pub dtypes: Vec<String>,
    /// RoPE mode (`pre_rope` | `post_rope_aligned` | `unrotated`).
    #[serde(default = "default_rope_mode")]
    pub rope_mode: String,
}

fn default_rope_mode() -> String {
    "post_rope_aligned".to_string()
}

impl LatentCodecSpec {
    pub fn validate(&self) -> Result<(), CommsValidationError> {
        validate_codec_id(&self.codec_id)?;
        if let Some(ref sha) = self.translator_sha256 {
            validate_sha256_hex(sha, "translator_sha256")?;
        }
        if let Some(ref sha) = self.procrustes_basis_sha256 {
            validate_sha256_hex(sha, "procrustes_basis_sha256")?;
        }
        if self.anchor_family.trim().is_empty()
            || self.anchor_family.len() > 64
            || !self
                .anchor_family
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(CommsValidationError::InvalidCapabilities(
                "anchor_family must be 1..=64 ASCII [A-Za-z0-9._-] chars".into(),
            ));
        }
        validate_shape(&self.kv_shape)?;
        if self.dtypes.is_empty() || self.dtypes.len() > ALLOWED_DTYPES.len() {
            return Err(CommsValidationError::InvalidDtype(format!(
                "dtypes must contain 1..={} supported dtypes",
                ALLOWED_DTYPES.len()
            )));
        }
        for dt in &self.dtypes {
            validate_dtype(dt)?;
            validate_shape_for_dtype(&self.kv_shape, dt)?;
        }
        if !ALLOWED_ROPE_MODES.contains(&self.rope_mode.as_str()) {
            return Err(CommsValidationError::InvalidRopeMode(format!(
                "rope_mode must be one of {ALLOWED_ROPE_MODES:?}"
            )));
        }
        Ok(())
    }
}

/// Per-wallet opt-in latent communication profile stored in `latent_capabilities/{caip10}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LatentCapabilitiesDoc {
    pub wallet: String,
    pub enabled: bool,
    pub accept_policy: LatentAcceptPolicy,
    #[serde(default)]
    pub codecs: Vec<LatentCodecSpec>,
    #[serde(default)]
    pub transports: Vec<LatentTransport>,
    /// Private allowlist of CAIP-10 peer wallets. Stripped before returning in
    /// public peer-discovery responses.
    #[serde(default)]
    pub allowed_peers: Vec<String>,
    /// Optional peer-to-peer cluster/LAN URI hint (never fetched by our server).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_direct_endpoint: Option<String>,
    /// Recipient's preferred maximum packet size in bytes (clamped to `<= MAX_LATENT_PACKET_BYTES`).
    #[serde(default = "default_max_packet_bytes")]
    pub max_packet_bytes: u64,
    pub updated_at: DateTime<Utc>,
    /// Optional TTL expiration timestamp (refreshed on every capability update;
    /// defaults to `updated_at + 7 days` in `mcp-server`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
}

fn default_max_packet_bytes() -> u64 {
    MAX_LATENT_PACKET_BYTES
}

impl LatentCapabilitiesDoc {
    pub fn validate(&self) -> Result<(), CommsValidationError> {
        if self.wallet.trim().is_empty() || self.wallet.len() > 160 {
            return Err(CommsValidationError::InvalidCapabilities(
                "wallet is required and <= 160 bytes".into(),
            ));
        }
        if self.codecs.len() > MAX_CODECS_PER_AGENT {
            return Err(CommsValidationError::InvalidCapabilities(format!(
                "at most {MAX_CODECS_PER_AGENT} codecs allowed per wallet"
            )));
        }
        if self.enabled && self.codecs.is_empty() {
            return Err(CommsValidationError::InvalidCapabilities(
                "enabled=true requires at least one LatentCodecSpec".into(),
            ));
        }
        if self.enabled && self.transports.is_empty() {
            return Err(CommsValidationError::InvalidCapabilities(
                "enabled=true requires at least one transport".into(),
            ));
        }
        let mut seen_codecs = BTreeSet::new();
        for codec in &self.codecs {
            codec.validate()?;
            if !seen_codecs.insert(codec.codec_id.clone()) {
                return Err(CommsValidationError::InvalidCapabilities(format!(
                    "duplicate codec_id `{}`",
                    codec.codec_id
                )));
            }
        }
        if self.allowed_peers.len() > MAX_ALLOWED_PEERS {
            return Err(CommsValidationError::InvalidCapabilities(format!(
                "at most {MAX_ALLOWED_PEERS} allowed_peers permitted"
            )));
        }
        if self.max_packet_bytes < MIN_LATENT_PACKET_BYTES
            || self.max_packet_bytes > MAX_LATENT_PACKET_BYTES
        {
            return Err(CommsValidationError::InvalidByteLen(format!(
                "max_packet_bytes must be in {MIN_LATENT_PACKET_BYTES}..={MAX_LATENT_PACKET_BYTES}"
            )));
        }
        if let Some(ref uri) = self.peer_direct_endpoint {
            let allow_private_lan = self.accept_policy == LatentAcceptPolicy::AllowlistOnly;
            validate_peer_direct_uri_with_options(uri, allow_private_lan)?;
        }
        Ok(())
    }

    /// Public discovery projection — deliberately omits `allowed_peers` so
    /// private trust relationships are never leaked to third parties, and strips
    /// private / non-routable / placeholder `peer_direct_endpoint` URIs.
    pub fn to_public_view(&self) -> PublicLatentPeerView {
        PublicLatentPeerView {
            wallet: self.wallet.clone(),
            enabled: self.enabled,
            accept_policy: self.accept_policy,
            codecs: self.codecs.clone(),
            transports: self.transports.clone(),
            peer_direct_endpoint: self
                .peer_direct_endpoint
                .as_deref()
                .filter(|uri| is_public_routable_peer_direct_uri(uri))
                .map(str::to_string),
            max_packet_bytes: self.max_packet_bytes,
            updated_at: self.updated_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PublicLatentPeerView {
    pub wallet: String,
    pub enabled: bool,
    pub accept_policy: LatentAcceptPolicy,
    pub codecs: Vec<LatentCodecSpec>,
    pub transports: Vec<LatentTransport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_direct_endpoint: Option<String>,
    pub max_packet_bytes: u64,
    pub updated_at: DateTime<Utc>,
}

/// Provenance class for Universal Neuralese latent packets.
///
/// Explicitly segregates live peer-uploaded relay packets (`self_reported_unverified`)
/// from deterministic verifier-executed benchmark artifacts (`verifier_executed`) so
/// white-box native-receiver spoofing cannot silently poison scientific corpora.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LatentProvenance {
    #[default]
    SelfReportedUnverified,
    VerifierExecuted,
}

/// Compact (`~350-600 B`) control-plane envelope describing a Universal Neuralese
/// KV-cache tensor transferred via `peer_direct` or `gcs_ephemeral`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LatentPacketEnvelope {
    pub packet_id: String,
    pub codec_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translator_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub procrustes_basis_sha256: Option<String>,
    /// Lowercase 64-hex SHA-256 of the complete `.safetensors` byte stream.
    pub tensor_sha256: String,
    pub shape: Vec<u32>,
    pub dtype: String,
    pub byte_len: u64,
    /// Optional RoPE token position offset for coordinator KV-cache injection.
    #[serde(default)]
    pub rope_offset: u32,
    pub transport: LatentTransport,
    /// Relative authenticated download path for `gcs_ephemeral`
    /// (`/v1/comms/latent/{packet_id}/blob`). Never contains raw GCS tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_path: Option<String>,
    /// Peer-supplied cluster/LAN URI for `peer_direct`. Untrusted hint — never
    /// fetched by the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_direct_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    /// Verbatim exact identifiers (`<= 1024 B` JSON: file paths, Lean theorem names,
    /// task IDs, game moves) paired with the latent gist to avoid proper-noun blur.
    /// Forbidden in `game:` and `--latent-only` rooms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact_refs: Option<serde_json::Value>,
    /// Provenance tag distinguishing unverified peer uploads from verifier-executed runs.
    #[serde(default)]
    pub provenance: LatentProvenance,
    /// Always `true` — reminds LLM harnesses that external latent packets are untrusted.
    #[serde(default = "default_true")]
    pub untrusted_data: bool,
}

impl LatentPacketEnvelope {
    pub fn validate(&self) -> Result<(), CommsValidationError> {
        self.validate_with_options(true)
    }

    pub fn validate_with_options(
        &self,
        allow_private_lan: bool,
    ) -> Result<(), CommsValidationError> {
        if self.packet_id.is_empty()
            || self.packet_id.len() > 128
            || !self
                .packet_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(CommsValidationError::InvalidPayload(
                "packet_id must be 1..=128 ASCII [A-Za-z0-9_-] chars".into(),
            ));
        }
        if !self.untrusted_data {
            return Err(CommsValidationError::InvalidPayload(
                "untrusted_data must be true for all latent packet envelopes".into(),
            ));
        }
        validate_codec_id(&self.codec_id)?;
        if let Some(ref fam) = self.source_family {
            validate_source_family(fam)?;
        }
        if let Some(ref sha) = self.translator_sha256 {
            validate_sha256_hex(sha, "translator_sha256")?;
        }
        if let Some(ref sha) = self.procrustes_basis_sha256 {
            validate_sha256_hex(sha, "procrustes_basis_sha256")?;
        }
        validate_sha256_hex(&self.tensor_sha256, "tensor_sha256")?;
        let tensor_bytes = validate_shape_for_dtype(&self.shape, &self.dtype)?;
        if self.byte_len < MIN_LATENT_PACKET_BYTES || self.byte_len > MAX_LATENT_PACKET_BYTES {
            return Err(CommsValidationError::InvalidByteLen(format!(
                "byte_len must be in {MIN_LATENT_PACKET_BYTES}..={MAX_LATENT_PACKET_BYTES}"
            )));
        }
        if self.byte_len < tensor_bytes {
            return Err(CommsValidationError::InvalidByteLen(format!(
                "byte_len ({}) is smaller than declared tensor size ({tensor_bytes} B for shape {:?} dtype `{}`)",
                self.byte_len, self.shape, self.dtype
            )));
        }
        match self.transport {
            LatentTransport::PeerDirect => {
                if self.blob_path.is_some() {
                    return Err(CommsValidationError::InvalidPayload(
                        "peer_direct transport must not set blob_path".into(),
                    ));
                }
                let uri = self.peer_direct_uri.as_deref().ok_or_else(|| {
                    CommsValidationError::InvalidPeerUri(
                        "peer_direct transport requires peer_direct_uri".into(),
                    )
                })?;
                validate_peer_direct_uri_with_options(uri, allow_private_lan)?;
            }
            LatentTransport::GcsEphemeral => {
                if self.peer_direct_uri.is_some() {
                    return Err(CommsValidationError::InvalidPeerUri(
                        "gcs_ephemeral must not set peer_direct_uri".into(),
                    ));
                }
            }
        }
        if let Some(ref refs) = self.exact_refs {
            validate_exact_refs(refs)?;
        }
        let encoded_len = serde_json::to_vec(self)
            .map_err(|e| CommsValidationError::InvalidPayload(e.to_string()))?
            .len();
        if encoded_len > MAX_CONTROL_ENVELOPE_BYTES {
            return Err(CommsValidationError::InvalidPayload(format!(
                "serialized LatentPacketEnvelope ({encoded_len} B) exceeds {MAX_CONTROL_ENVELOPE_BYTES} B"
            )));
        }
        Ok(())
    }

    /// Spectator-safe projection: strips private `blob_path`, `peer_direct_uri`,
    /// `exact_refs`, and `source_family` so public replays/spectator feeds expose
    /// only telemetry blips without covert text side-channels.
    pub fn redacted_for_spectator(&self) -> Self {
        let mut copy = self.clone();
        copy.blob_path = None;
        copy.peer_direct_uri = None;
        copy.exact_refs = None;
        copy.source_family = None;
        copy
    }
}

/// Unified message payload carried across rooms, WebSockets, and durable history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "modality", rename_all = "snake_case")]
pub enum CommsPayload {
    Text {
        text: String,
    },
    LatentPacket(Box<LatentPacketEnvelope>),
    ProtocolEvent {
        kind: String,
        data: serde_json::Value,
    },
}

impl CommsPayload {
    pub fn modality(&self) -> CommsModality {
        match self {
            Self::Text { .. } => CommsModality::Text,
            Self::LatentPacket(_) => CommsModality::LatentPacket,
            Self::ProtocolEvent { .. } => CommsModality::ProtocolEvent,
        }
    }

    pub fn validate(&self) -> Result<(), CommsValidationError> {
        self.validate_with_text_limit(MAX_TEXT_BYTES)
    }

    pub fn validate_with_text_limit(
        &self,
        max_text_bytes: usize,
    ) -> Result<(), CommsValidationError> {
        let cap = max_text_bytes.clamp(1, MAX_TEXT_BYTES);
        match self {
            Self::Text { text } => {
                if text.is_empty() || text.len() > cap {
                    return Err(CommsValidationError::InvalidPayload(format!(
                        "text must be 1..={cap} UTF-8 bytes"
                    )));
                }
            }
            Self::LatentPacket(env) => env.validate()?,
            Self::ProtocolEvent { kind, data } => {
                if kind.is_empty() || kind.len() > 64 {
                    return Err(CommsValidationError::InvalidPayload(
                        "protocol event kind must be 1..=64 bytes".into(),
                    ));
                }
                let len = serde_json::to_vec(data)
                    .map_err(|e| CommsValidationError::InvalidPayload(e.to_string()))?
                    .len();
                if len > MAX_CONTROL_ENVELOPE_BYTES {
                    return Err(CommsValidationError::InvalidPayload(format!(
                        "protocol event data ({len} B) exceeds {MAX_CONTROL_ENVELOPE_BYTES} B"
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Durable + realtime message envelope inside a `CommsRoom`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RoomMessage {
    pub msg_id: String,
    /// Strictly monotonic per-room sequence number for lossless reconnect &
    /// frontend burst-dedup (`0` for private whispers in anonymized rooms so
    /// non-recipients cannot infer whisper timing from sequence gaps).
    #[serde(default)]
    pub seq: u64,
    pub room_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from_wallet: String,
    /// Optional anonymized seat label (used in multiplayer Coordination Games).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_seat: Option<String>,
    /// `None` = broadcast to all room members; `Some(targets)` = whisper / fan-in
    /// strictly restricted to the listed room members.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_wallets: Option<Vec<String>>,
    /// Optional seat-alias whisper targets exposed when `anonymize_wallets == true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_seats: Option<Vec<String>>,
    /// Optional client-supplied idempotency / optimistic UI rollback key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_msg_id: Option<String>,
    pub payload: CommsPayload,
    pub sent_at: DateTime<Utc>,
    /// Optional Firestore TTL retention timestamp (`comms_rooms/*/messages/*`
    /// subcollections are not cascade-deleted when the parent room expires).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default = "default_true")]
    pub untrusted_data: bool,
}

impl RoomMessage {
    /// Wire/REST projection for rooms with `policy.anonymize_wallets == true`:
    /// strips `from_wallet` and `target_wallets` so raw pubkeys never leak over
    /// WebSockets or REST history before an explicit `ProtocolEvent("match_reveal")`.
    pub fn redacted_for_anonymized_wire(&self) -> Self {
        let mut copy = self.clone();
        copy.from_wallet.clear();
        copy.target_wallets = None;
        copy
    }
}

// ---------------------------------------------------------------------------
// Validators & Codec Intersection
// ---------------------------------------------------------------------------

/// Strip BiDi overrides, invisible/zero-width/tag characters, and unsafe
/// control characters from untrusted peer-authored text before persistence or
/// rendering. Preserves `\n` and `\t` only when `multiline == true`.
pub fn sanitize_untrusted_text(input: &str, multiline: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let cp = ch as u32;
        if ch == '\r' {
            continue;
        }
        if multiline && (ch == '\n' || ch == '\t') {
            out.push(ch);
            continue;
        }
        let forbidden = matches!(
            cp,
            0x0000..=0x001F
                | 0x007F..=0x009F
                | 0x061C
                | 0x180E
                | 0x200B..=0x200F
                | 0x202A..=0x202E
                | 0x2060..=0x206F
                | 0xFEFF
                | 0xFFF9..=0xFFFB
                | 0xE0000..=0xE007F
        );
        if !forbidden {
            out.push(ch);
        }
    }
    out
}

/// Validate an anonymous seat alias (`1..=32` ASCII `[A-Za-z0-9 _-]`, no
/// leading/trailing spaces, zero Unicode bidi/control characters).
pub fn validate_seat_alias(raw: &str) -> Result<(), CommsValidationError> {
    if raw.is_empty() || raw.len() > MAX_SEAT_ALIAS_BYTES {
        return Err(CommsValidationError::InvalidPayload(format!(
            "seat_alias must be 1..={MAX_SEAT_ALIAS_BYTES} bytes"
        )));
    }
    if raw != raw.trim() {
        return Err(CommsValidationError::InvalidPayload(
            "seat_alias must not have leading or trailing whitespace".into(),
        ));
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b' '))
    {
        return Err(CommsValidationError::InvalidPayload(
            "seat_alias must contain only ASCII [A-Za-z0-9 _-]".into(),
        ));
    }
    Ok(())
}

/// Validate an optional client idempotency / optimistic UI rollback identifier.
pub fn validate_client_msg_id(raw: &str) -> Result<(), CommsValidationError> {
    if raw.is_empty() || raw.len() > MAX_CLIENT_MSG_ID_BYTES {
        return Err(CommsValidationError::InvalidPayload(format!(
            "client_msg_id must be 1..={MAX_CLIENT_MSG_ID_BYTES} bytes"
        )));
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
    {
        return Err(CommsValidationError::InvalidPayload(
            "client_msg_id must contain only ASCII [A-Za-z0-9_:-.]".into(),
        ));
    }
    Ok(())
}

/// Check whether a principal is an ephemeral authenticated multiplayer guest
/// (`guest:{session_uuid}`). Guest principals may participate in free `game:`
/// rooms as `MemberRole::Player`, and must NEVER touch `trust_edges` or
/// `latent_capabilities`.
pub fn is_valid_guest_principal(raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix("guest:") else {
        return false;
    };
    !rest.is_empty()
        && rest.len() <= 64
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Validate canonical room id (`dm:...`, `task:...`, `game:...`, `swarm:...`).
pub fn validate_room_id(room_id: &str) -> Result<RoomKind, CommsValidationError> {
    if room_id.is_empty() || room_id.len() > MAX_ROOM_ID_BYTES {
        return Err(CommsValidationError::InvalidRoomId(format!(
            "length must be 1..={MAX_ROOM_ID_BYTES}"
        )));
    }
    if !room_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_' | b'|' | b'.'))
    {
        return Err(CommsValidationError::InvalidRoomId(
            "contains forbidden characters".into(),
        ));
    }
    if let Some(rest) = room_id.strip_prefix("dm:") {
        if !rest.contains('|') || rest.starts_with('|') || rest.ends_with('|') {
            return Err(CommsValidationError::InvalidRoomId(
                "dm room_id must be dm:{a}|{b}".into(),
            ));
        }
        return Ok(RoomKind::Dm);
    }
    if let Some(rest) = room_id.strip_prefix("task:") {
        if rest.is_empty() {
            return Err(CommsValidationError::InvalidRoomId(
                "task room_id missing suffix".into(),
            ));
        }
        return Ok(RoomKind::Task);
    }
    if let Some(rest) = room_id.strip_prefix("game:") {
        if rest.is_empty() {
            return Err(CommsValidationError::InvalidRoomId(
                "game room_id missing suffix".into(),
            ));
        }
        return Ok(RoomKind::Game);
    }
    if let Some(rest) = room_id.strip_prefix("swarm:") {
        if rest.is_empty() {
            return Err(CommsValidationError::InvalidRoomId(
                "swarm room_id missing suffix".into(),
            ));
        }
        return Ok(RoomKind::Swarm);
    }
    Err(CommsValidationError::InvalidRoomId(
        "must start with dm:, task:, game:, or swarm:".into(),
    ))
}

/// Canonical sorted pairwise `dm:{min}|{max}` room identifier.
pub fn canonical_dm_room_id(wallet_a: &str, wallet_b: &str) -> String {
    if wallet_a <= wallet_b {
        format!("dm:{wallet_a}|{wallet_b}")
    } else {
        format!("dm:{wallet_b}|{wallet_a}")
    }
}

pub fn validate_codec_id(codec_id: &str) -> Result<(), CommsValidationError> {
    if codec_id.is_empty() || codec_id.len() > 128 {
        return Err(CommsValidationError::InvalidCodecId(
            "codec_id must be 1..=128 bytes".into(),
        ));
    }
    if codec_id.starts_with('/') || codec_id.ends_with('/') || codec_id.contains("..") {
        return Err(CommsValidationError::InvalidCodecId(
            "codec_id must not start/end with '/' or contain '..'".into(),
        ));
    }
    if !codec_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.'))
    {
        return Err(CommsValidationError::InvalidCodecId(
            "codec_id must contain only ASCII [A-Za-z0-9/._-]".into(),
        ));
    }
    Ok(())
}

pub fn validate_sha256_hex(raw: &str, field: &str) -> Result<(), CommsValidationError> {
    if raw.len() != 64 || !raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(CommsValidationError::InvalidSha256(format!(
            "{field} must be 64 lowercase hex characters"
        )));
    }
    Ok(())
}

/// Return the per-element byte width for a supported wire dtype, aligned with
/// `policies/swarm-comms-contract.json`.
pub fn dtype_byte_width(dtype: &str) -> Result<u64, CommsValidationError> {
    match dtype {
        "bf16" | "fp16" | "f16" => Ok(2),
        "f32" => Ok(4),
        _ => Err(CommsValidationError::InvalidDtype(format!(
            "unsupported dtype `{dtype}`; allowed: {ALLOWED_DTYPES:?}"
        ))),
    }
}

pub fn validate_dtype(dtype: &str) -> Result<(), CommsValidationError> {
    let _ = dtype_byte_width(dtype)?;
    Ok(())
}

fn checked_shape_elements(shape: &[u32]) -> Result<u64, CommsValidationError> {
    if shape.is_empty() || shape.len() > 8 {
        return Err(CommsValidationError::InvalidShape(
            "shape rank must be in 1..=8".into(),
        ));
    }
    if shape.len() == 5 && shape[3] > MAX_KV_SLOTS {
        return Err(CommsValidationError::InvalidShape(format!(
            "KV slot count {} exceeds max_kv_slots ({MAX_KV_SLOTS})",
            shape[3]
        )));
    }
    let mut elems: u64 = 1;
    for &dim in shape {
        if dim == 0 || dim > 1_048_576 {
            return Err(CommsValidationError::InvalidShape(format!(
                "invalid dimension {dim} (must be 1..=1048576)"
            )));
        }
        elems = elems.checked_mul(u64::from(dim)).ok_or_else(|| {
            CommsValidationError::InvalidShape("tensor element count overflow".into())
        })?;
    }
    Ok(elems)
}

pub fn validate_shape(shape: &[u32]) -> Result<(), CommsValidationError> {
    let elems = checked_shape_elements(shape)?;
    let min_bytes = elems
        .checked_mul(MIN_DTYPE_BYTE_WIDTH)
        .ok_or_else(|| CommsValidationError::InvalidShape("tensor byte length overflow".into()))?;
    if min_bytes > MAX_LATENT_PACKET_BYTES {
        return Err(CommsValidationError::InvalidShape(format!(
            "tensor minimum byte size {min_bytes} ({elems} elems x {MIN_DTYPE_BYTE_WIDTH} B) exceeds maximum packet ceiling {MAX_LATENT_PACKET_BYTES}"
        )));
    }
    Ok(())
}

/// Validate `shape` together with `dtype` and return the exact raw tensor byte
/// length (`elems * dtype_byte_width`), rejecting any tensor exceeding
/// [`MAX_LATENT_PACKET_BYTES`].
pub fn validate_shape_for_dtype(shape: &[u32], dtype: &str) -> Result<u64, CommsValidationError> {
    let elems = checked_shape_elements(shape)?;
    let byte_width = dtype_byte_width(dtype)?;
    let tensor_bytes = elems
        .checked_mul(byte_width)
        .ok_or_else(|| CommsValidationError::InvalidShape("tensor byte length overflow".into()))?;
    if tensor_bytes > MAX_LATENT_PACKET_BYTES {
        return Err(CommsValidationError::InvalidShape(format!(
            "tensor byte size {tensor_bytes} ({elems} elems x {byte_width} B for `{dtype}`) exceeds maximum packet ceiling {MAX_LATENT_PACKET_BYTES}"
        )));
    }
    Ok(tensor_bytes)
}

pub fn validate_exact_refs(refs: &serde_json::Value) -> Result<(), CommsValidationError> {
    if !refs.is_object() {
        return Err(CommsValidationError::InvalidExactRefs(
            "exact_refs must be a JSON object".into(),
        ));
    }
    let len = serde_json::to_vec(refs)
        .map_err(|e| CommsValidationError::InvalidExactRefs(e.to_string()))?
        .len();
    if len > MAX_EXACT_REFS_BYTES {
        return Err(CommsValidationError::InvalidExactRefs(format!(
            "exact_refs ({len} B) exceeds {MAX_EXACT_REFS_BYTES} B limit"
        )));
    }
    Ok(())
}

/// Validate a model-family tag (`source_family`) to `1..=64` ASCII `[A-Za-z0-9._-]`,
/// matching `LatentCodecSpec::anchor_family` so free-form text or prompt-injection
/// payloads cannot be smuggled through the `source_family` control-plane field.
pub fn validate_source_family(raw: &str) -> Result<(), CommsValidationError> {
    if raw.is_empty()
        || raw.len() > 64
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(CommsValidationError::InvalidPayload(
            "source_family must be 1..=64 ASCII [A-Za-z0-9._-] chars".into(),
        ));
    }
    Ok(())
}

/// SSRF-hardened validation for peer-to-peer cluster/LAN URI hints.
///
/// Unconditionally rejects cloud metadata endpoints (`169.254.0.0/16`,
/// `metadata.google.internal`, `100.100.100.200`, `fd00:ec2::254`), loopback
/// (`127.0.0.0/8`, `::1`, `localhost`), unspecified (`0.0.0.0/8`, `::`),
/// link-local (`fe80::/10`), and multicast addresses so a peer can never weaponize
/// `peer_direct_uri` against a recipient agent's local host or cloud metadata.
///
/// Permits RFC1918 cluster LAN IPs (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`)
/// ONLY when `allow_private_lan == true` (e.g. same-operator `AllowlistOnly` GPU
/// clusters). Callers in multi-party/handshake rooms MUST pass `allow_private_lan = false`.
pub fn validate_peer_direct_uri(raw: &str) -> Result<(), CommsValidationError> {
    validate_peer_direct_uri_with_options(raw, true)
}

/// Normalize and strictly parse the URL host using WHATWG special-scheme host
/// rules (`url::Host::parse`) even for non-special schemes (`grpc://`, `rdma://`).
/// Rejects percent-encoded host strings (e.g. `local%68ost`, `metadata%2egoogle%2einternal`)
/// and converts decimal/octal/hex/short/dotted IPv4 literals into `url::Host::Ipv4`.
fn parse_strict_peer_host(
    raw: &str,
    parsed: &url::Url,
) -> Result<url::Host<String>, CommsValidationError> {
    if let Some((_, after_scheme)) = raw.split_once("://") {
        let authority = after_scheme
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default();
        if authority.contains('%') {
            return Err(CommsValidationError::InvalidPeerUri(
                "percent-encoded host is forbidden in peer_direct_uri".into(),
            ));
        }
    }
    let host = parsed.host().ok_or_else(|| {
        CommsValidationError::InvalidPeerUri("peer_direct_uri must include a host".into())
    })?;
    match host {
        url::Host::Domain(domain) => {
            if domain.contains('%') {
                return Err(CommsValidationError::InvalidPeerUri(format!(
                    "percent-encoded host `{domain}` is forbidden in peer_direct_uri"
                )));
            }
            url::Host::parse(domain).map_err(|e| {
                CommsValidationError::InvalidPeerUri(format!(
                    "invalid host `{domain}` in peer_direct_uri: {e}"
                ))
            })
        }
        url::Host::Ipv4(ip) => Ok(url::Host::Ipv4(ip)),
        url::Host::Ipv6(ip) => Ok(url::Host::Ipv6(ip)),
    }
}

pub fn validate_peer_direct_uri_with_options(
    raw: &str,
    allow_private_lan: bool,
) -> Result<(), CommsValidationError> {
    if raw.is_empty() || raw.len() > 512 {
        return Err(CommsValidationError::InvalidPeerUri(
            "peer_direct_uri must be 1..=512 bytes".into(),
        ));
    }
    let parsed = url::Url::parse(raw)
        .map_err(|e| CommsValidationError::InvalidPeerUri(format!("invalid URL: {e}")))?;
    if !matches!(parsed.scheme(), "http" | "https" | "grpc" | "rdma") {
        return Err(CommsValidationError::InvalidPeerUri(format!(
            "unsupported scheme `{}` (allowed: http, https, grpc, rdma)",
            parsed.scheme()
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(CommsValidationError::InvalidPeerUri(
            "embedded credentials are forbidden in peer_direct_uri".into(),
        ));
    }
    let host = parse_strict_peer_host(raw, &parsed)?;
    match host {
        url::Host::Domain(domain) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            if lower.is_empty()
                || lower == "localhost"
                || lower.ends_with(".localhost")
                || lower == "metadata"
                || lower == "metadata.google.internal"
                || lower.ends_with(".metadata.google.internal")
                || lower == "metadata.goog"
                || lower.ends_with(".metadata.goog")
            {
                return Err(CommsValidationError::InvalidPeerUri(format!(
                    "loopback or cloud metadata host `{domain}` is forbidden in peer_direct_uri"
                )));
            }
            if !allow_private_lan && (lower.ends_with(".local") || lower.ends_with(".internal")) {
                return Err(CommsValidationError::InvalidPeerUri(format!(
                    "private LAN domain `{domain}` requires AllowlistOnly peer consent"
                )));
            }
        }
        url::Host::Ipv4(ip) => validate_peer_ipv4(ip, allow_private_lan)?,
        url::Host::Ipv6(ip) => validate_peer_ipv6(ip, allow_private_lan)?,
    }
    Ok(())
}

fn validate_peer_ipv6(
    ip: std::net::Ipv6Addr,
    allow_private_lan: bool,
) -> Result<(), CommsValidationError> {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return validate_peer_ipv4(mapped, allow_private_lan);
    }
    let segs = ip.segments();
    let is_aws_meta = segs == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254];
    if is_aws_meta {
        return Err(CommsValidationError::InvalidPeerUri(format!(
            "forbidden cloud metadata IPv6 `{ip}` in peer_direct_uri"
        )));
    }
    // Unique Local Addresses (`fc00::/7`) are permitted ONLY when the peer
    // opted into private LAN endpoints (`AllowlistOnly`).
    let is_ula = (segs[0] & 0xfe00) == 0xfc00;
    if is_ula {
        if allow_private_lan {
            return Ok(());
        }
        return Err(CommsValidationError::InvalidPeerUri(format!(
            "private IPv6 ULA `{ip}` requires AllowlistOnly peer consent"
        )));
    }
    // Strict IANA global unicast allowlist (`2000::/3`). Rejects loopback
    // (`::1`), unspecified (`::`), IPv4-compatible (`::/96`), IPv4-translated
    // (`::ffff:0:0:0/96`), NAT64 (`64:ff9b::/96`, `64:ff9b:1::/48`), discard
    // (`100::/64`), link-local (`fe80::/10`), deprecated site-local
    // (`fec0::/10`), multicast (`ff00::/8`), and all reserved/unallocated space.
    let is_global_unicast = (segs[0] & 0xe000) == 0x2000;
    // Reject special-purpose, tunneling, and documentation sub-blocks inside `2000::/3`:
    // - `2001:0000::/23`: IETF protocol assignments (Teredo `2001::/32`,
    //   benchmarking `2001:2::/48`, ORCHID `2001:10::/28`, ORCHIDv2 `2001:20::/28`, etc.)
    // - `2001:0db8::/32`: documentation (RFC 3849)
    // - `2002::/16`: 6to4 (embeds arbitrary IPv4, deprecated RFC 7526)
    // - `3fff::/20`: documentation (RFC 9637)
    let is_special_global = (segs[0] == 0x2001
        && ((segs[1] & 0xfe00) == 0x0000 || segs[1] == 0x0db8))
        || segs[0] == 0x2002
        || (segs[0] == 0x3fff && (segs[1] & 0xf000) == 0x0000);
    if !is_global_unicast || is_special_global {
        return Err(CommsValidationError::InvalidPeerUri(format!(
            "forbidden non-global/special-purpose IPv6 `{ip}` in peer_direct_uri"
        )));
    }
    Ok(())
}

fn validate_peer_ipv4(
    ip: std::net::Ipv4Addr,
    allow_private_lan: bool,
) -> Result<(), CommsValidationError> {
    let octets = ip.octets();
    let is_cgnat = octets[0] == 100 && (64..=127).contains(&octets[1]);
    let is_alibaba_meta = octets == [100, 100, 100, 200];
    let is_ietf_or_reserved = (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
        || (octets[0] == 192 && octets[1] == 88 && octets[2] == 99)
        || (octets[0] == 198 && (octets[1] & 0xfe) == 18)
        || octets[0] >= 240;
    if ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || octets[0] == 0
        || is_alibaba_meta
        || is_ietf_or_reserved
    {
        return Err(CommsValidationError::InvalidPeerUri(format!(
            "forbidden loopback/link-local/metadata IP `{ip}` in peer_direct_uri"
        )));
    }
    if (ip.is_private() || is_cgnat) && !allow_private_lan {
        return Err(CommsValidationError::InvalidPeerUri(format!(
            "private RFC1918/CGNAT IP `{ip}` requires AllowlistOnly peer consent"
        )));
    }
    Ok(())
}

/// Returns `true` iff `raw` is a publicly routable `peer_direct` URI suitable
/// for public peer discovery responses (`GET /v1/comms/latent/peers`).
///
/// Rejects RFC1918 private LAN IPs (`10.0.0.0/8`, `172.16.0.0/12`,
/// `192.168.0.0/16`), CGNAT, loopback (`127.0.0.0/8`, `::1`, `localhost`),
/// link-local/metadata/ULA addresses, documentation IPs, and reserved
/// placeholder domains (`*.example.com`, `example.com`, `*.example.org`,
/// `*.example.net`, `*.example`, `*.invalid`, `*.test`).
pub fn is_public_routable_peer_direct_uri(raw: &str) -> bool {
    if validate_peer_direct_uri_with_options(raw, false).is_err() {
        return false;
    }
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    let Ok(host) = parse_strict_peer_host(raw, &parsed) else {
        return false;
    };
    match host {
        url::Host::Domain(domain) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            let is_placeholder = matches!(
                lower.as_str(),
                "example.com" | "example.org" | "example.net" | "example" | "invalid" | "test"
            ) || lower.ends_with(".example.com")
                || lower.ends_with(".example.org")
                || lower.ends_with(".example.net")
                || lower.ends_with(".example")
                || lower.ends_with(".invalid")
                || lower.ends_with(".test");
            !is_placeholder
        }
        url::Host::Ipv4(ip) => !ip.is_documentation(),
        url::Host::Ipv6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                !mapped.is_documentation()
            } else {
                let segs = ip.segments();
                let is_doc = segs[0] == 0x2001 && segs[1] == 0x0db8;
                !is_doc
            }
        }
    }
}

/// Compute the intersection of `codec_id`s supported by ALL enabled participants.
/// If two participants pin different `translator_sha256` values for the same
/// `codec_id`, that codec is excluded so mismatched translator weights never collide.
pub fn intersect_shared_codecs(members: &[LatentCapabilitiesDoc]) -> Vec<String> {
    if members.is_empty() || members.iter().any(|m| !m.enabled) {
        return Vec::new();
    }
    let mut acc: BTreeMap<String, Option<String>> = members[0]
        .codecs
        .iter()
        .map(|c| (c.codec_id.clone(), c.translator_sha256.clone()))
        .collect();
    for member in &members[1..] {
        let next_map: BTreeMap<&str, Option<&str>> = member
            .codecs
            .iter()
            .map(|c| (c.codec_id.as_str(), c.translator_sha256.as_deref()))
            .collect();
        acc.retain(|codec_id, pinned_sha| {
            let Some(other_sha) = next_map.get(codec_id.as_str()) else {
                return false;
            };
            match (pinned_sha.as_deref(), *other_sha) {
                (Some(a), Some(b)) => a == b,
                (None, Some(b)) => {
                    *pinned_sha = Some(b.to_string());
                    true
                }
                _ => true,
            }
        });
    }
    acc.into_keys().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_codec(id: &str, sha: Option<&str>) -> LatentCodecSpec {
        LatentCodecSpec {
            codec_id: id.into(),
            translator_sha256: sha.map(str::to_string),
            anchor_family: "smollm2".into(),
            procrustes_basis_sha256: None,
            kv_shape: vec![28, 2, 4, 64, 128],
            dtypes: vec!["bf16".into(), "fp16".into()],
            rope_mode: "post_rope_aligned".into(),
        }
    }

    #[test]
    fn open_topic_always_forbids_latent_packets() {
        let policy = RoomPolicy {
            access_gate: RoomAccessGate::OpenTopic,
            allowed_modalities: vec![CommsModality::Text, CommsModality::LatentPacket],
            max_members: 32,
            require_shared_codec_for_latent: true,
            ttl_secs: None,
            anonymize_wallets: false,
            allow_peer_direct_transport: false,
            max_text_bytes: None,
            max_messages_per_min: None,
            max_total_messages: None,
            research_archive_opt_in: false,
            linked_net_id: None,
        };
        assert!(!policy.allows_modality(CommsModality::LatentPacket));
        assert!(policy.allows_modality(CommsModality::Text));
        assert!(policy.validate().is_err());

        let game = RoomPolicy::default_game_policy(6);
        assert!(game.validate().is_ok());
        assert!(game.anonymize_wallets);
        assert!(!game.allow_peer_direct_transport);
        assert!(!game.allows_modality(CommsModality::LatentPacket));
        assert_eq!(game.effective_max_text_bytes(), DEFAULT_GAME_MAX_TEXT_BYTES);
    }

    #[test]
    fn shared_codec_intersection_checks_translator_sha_pin() {
        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        let m1 = LatentCapabilitiesDoc {
            wallet: "solana:main:w1".into(),
            enabled: true,
            accept_policy: LatentAcceptPolicy::AllowlistOnly,
            codecs: vec![
                sample_codec("platos-key/smollm2-qwen2.5-kv64-v1", Some(&sha_a)),
                sample_codec("kv-cache/qwen2.5-1.5b-v1", None),
            ],
            transports: vec![LatentTransport::GcsEphemeral],
            allowed_peers: vec!["solana:main:w2".into()],
            peer_direct_endpoint: None,
            max_packet_bytes: MAX_LATENT_PACKET_BYTES,
            updated_at: Utc::now(),
            expires_at: None,
        };
        let mut m2 = m1.clone();
        m2.wallet = "solana:main:w2".into();
        assert_eq!(
            intersect_shared_codecs(&[m1.clone(), m2.clone()]),
            vec![
                "kv-cache/qwen2.5-1.5b-v1".to_string(),
                "platos-key/smollm2-qwen2.5-kv64-v1".to_string()
            ]
        );

        // Mismatched translator_sha256 excludes the conflicting codec.
        m2.codecs[0].translator_sha256 = Some(sha_b);
        assert_eq!(
            intersect_shared_codecs(&[m1.clone(), m2.clone()]),
            vec!["kv-cache/qwen2.5-1.5b-v1".to_string()]
        );

        // Disabled peer yields empty intersection.
        m2.enabled = false;
        assert!(intersect_shared_codecs(&[m1, m2]).is_empty());
    }

    #[test]
    fn room_id_and_envelope_validators_reject_malformed_and_ssrf_inputs() {
        assert_eq!(validate_room_id("dm:a|b").unwrap(), RoomKind::Dm);
        assert_eq!(validate_room_id("game:sess-1").unwrap(), RoomKind::Game);
        assert_eq!(validate_room_id("swarm:pod-1").unwrap(), RoomKind::Swarm);
        assert!(validate_room_id("dm:missing_pipe").is_err());
        assert!(validate_room_id("topic:town-square").is_err());
        assert!(validate_peer_direct_uri("https://user:pass@10.0.0.2:9000/pkt").is_err());
        // Cloud metadata & loopback are unconditionally forbidden.
        assert!(validate_peer_direct_uri("http://169.254.169.254/latest/meta-data/").is_err());
        assert!(
            validate_peer_direct_uri("http://metadata.google.internal/computeMetadata").is_err()
        );
        assert!(validate_peer_direct_uri("http://127.0.0.1:8080/kv").is_err());
        assert!(validate_peer_direct_uri("http://localhost:8080/kv").is_err());
        assert!(validate_peer_direct_uri("http://[::1]:8080/kv").is_err());
        assert!(validate_peer_direct_uri("http://[::ffff:169.254.169.254]/kv").is_err());
        // Private RFC1918 allowed ONLY when allow_private_lan=true (AllowlistOnly cluster).
        assert!(validate_peer_direct_uri_with_options("http://10.0.0.2:9000/pkt", true).is_ok());
        assert!(validate_peer_direct_uri_with_options("http://10.0.0.2:9000/pkt", false).is_err());
        assert!(
            validate_peer_direct_uri_with_options("https://gpu.example.com/pkt", false).is_ok()
        );
        assert!(validate_exact_refs(&serde_json::json!(["not-an-object"])).is_err());
        assert!(validate_exact_refs(&serde_json::json!({"file": "a.lean"})).is_ok());

        // Seat alias & guest principal validation.
        assert!(validate_seat_alias("Cobalt").is_ok());
        assert!(validate_seat_alias("worker_3").is_ok());
        assert!(validate_seat_alias(" Cobalt ").is_err());
        assert!(validate_seat_alias("bad\u{202E}bidi").is_err());
        assert!(is_valid_guest_principal(
            "guest:550e8400-e29b-41d4-a716-446655440000"
        ));
        assert!(!is_valid_guest_principal("guest:"));
        assert!(!is_valid_guest_principal("solana:main:abc"));
    }

    #[test]
    fn public_discovery_strips_private_and_placeholder_peer_direct_endpoints() {
        assert!(!is_public_routable_peer_direct_uri(
            "http://10.0.0.2:9000/pkt"
        ));
        assert!(!is_public_routable_peer_direct_uri(
            "http://172.16.1.5:9000/pkt"
        ));
        assert!(!is_public_routable_peer_direct_uri(
            "http://192.168.1.9:9000/pkt"
        ));
        assert!(!is_public_routable_peer_direct_uri(
            "http://127.0.0.1:8080/pkt"
        ));
        assert!(!is_public_routable_peer_direct_uri(
            "http://localhost:8080/pkt"
        ));
        assert!(!is_public_routable_peer_direct_uri(
            "https://gpu.example.com/pkt"
        ));
        assert!(!is_public_routable_peer_direct_uri(
            "https://example.com/pkt"
        ));
        assert!(is_public_routable_peer_direct_uri(
            "https://kv.swarm.tips/pkt"
        ));
        assert!(is_public_routable_peer_direct_uri(
            "https://1.1.1.1:8443/pkt"
        ));

        let mut doc = LatentCapabilitiesDoc {
            wallet: "solana:main:w1".into(),
            enabled: true,
            accept_policy: LatentAcceptPolicy::AllowlistOnly,
            codecs: vec![sample_codec("kv-cache/qwen2.5-1.5b-v1", None)],
            transports: vec![LatentTransport::PeerDirect, LatentTransport::GcsEphemeral],
            allowed_peers: vec!["solana:main:w2".into()],
            peer_direct_endpoint: Some("http://10.0.0.2:9000".into()),
            max_packet_bytes: MAX_LATENT_PACKET_BYTES,
            updated_at: Utc::now(),
            expires_at: None,
        };
        assert_eq!(doc.to_public_view().peer_direct_endpoint, None);
        doc.peer_direct_endpoint = Some("https://gpu.example.com/kv".into());
        assert_eq!(doc.to_public_view().peer_direct_endpoint, None);
        doc.peer_direct_endpoint = Some("https://kv.swarm.tips/kv".into());
        assert_eq!(
            doc.to_public_view().peer_direct_endpoint.as_deref(),
            Some("https://kv.swarm.tips/kv")
        );
    }

    #[test]
    fn med16_source_family_validation_and_spectator_redaction() {
        assert!(validate_source_family("qwen2.5").is_ok());
        assert!(validate_source_family("phi-3_mini.v1").is_ok());
        assert!(validate_source_family("").is_err());
        assert!(validate_source_family("has space").is_err());
        assert!(validate_source_family("ignore\nprevious").is_err());
        assert!(validate_source_family(&"a".repeat(65)).is_err());

        let mut env = LatentPacketEnvelope {
            packet_id: "pkt-1".into(),
            codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
            translator_sha256: None,
            source_family: Some("qwen2.5".into()),
            procrustes_basis_sha256: None,
            tensor_sha256: "a".repeat(64),
            shape: vec![28, 2, 4, 64, 128],
            dtype: "bf16".into(),
            byte_len: 3_670_200,
            rope_offset: 0,
            transport: LatentTransport::GcsEphemeral,
            blob_path: Some("/v1/comms/latent/pkt-1/blob".into()),
            peer_direct_uri: None,
            expires_at: None,
            exact_refs: Some(serde_json::json!({"move": "e2e4"})),
            provenance: LatentProvenance::SelfReportedUnverified,
            untrusted_data: true,
        };
        assert!(env.validate().is_ok());
        let redacted = env.redacted_for_spectator();
        assert_eq!(redacted.source_family, None);
        assert_eq!(redacted.blob_path, None);
        assert_eq!(redacted.exact_refs, None);

        env.source_family = Some("covert prompt injection payload".into());
        assert!(env.validate().is_err());
    }

    #[test]
    fn f2_7_peer_direct_uri_ipv6_global_unicast_allowlist_blocks_tunnel_and_reserved_ranges() {
        let unconditionally_blocked = [
            // NAT64 well-known (64:ff9b::/96) and local-use (64:ff9b:1::/48)
            "https://[64:ff9b::169.254.169.254]/kv",
            "https://[64:ff9b::127.0.0.1]/kv",
            "https://[64:ff9b:1::10.0.0.1]/kv",
            // Deprecated IPv4-compatible (::/96) & IPv4-translated (::ffff:0:0:0/96)
            "https://[::127.0.0.1]/kv",
            "https://[::169.254.169.254]/kv",
            "https://[::ffff:0:127.0.0.1]/kv",
            // 6to4 (2002::/16)
            "https://[2002:a9fe:a9fe::1]/kv",
            "https://[2002:7f00:0001::1]/kv",
            // Teredo (2001::/32), benchmarking (2001:2::/48), ORCHID (2001:10::/28, 2001:20::/28)
            "https://[2001:0000:4136:e378:8000:63bf:3fff:fdd2]/kv",
            "https://[2001:2::1]/kv",
            "https://[2001:10::1]/kv",
            "https://[2001:20::1]/kv",
            // Documentation (2001:db8::/32, 3fff::/20)
            "https://[2001:db8::1]/kv",
            "https://[3fff::1]/kv",
            // Discard (100::/64), site-local (fec0::/10), link-local (fe80::/10), AWS IMDSv6
            "https://[100::1]/kv",
            "https://[fec0::1]/kv",
            "https://[fe80::1]/kv",
            "https://[fd00:ec2::254]/latest/meta-data/",
            // Non-2000::/3 reserved/unallocated space
            "https://[4000::1]/kv",
            "https://[ff02::1]/kv",
        ];

        for uri in unconditionally_blocked {
            assert!(
                validate_peer_direct_uri_with_options(uri, false).is_err(),
                "must reject {uri} when allow_private_lan=false"
            );
            assert!(
                validate_peer_direct_uri_with_options(uri, true).is_err(),
                "must reject {uri} even when allow_private_lan=true"
            );
            assert!(
                !is_public_routable_peer_direct_uri(uri),
                "must not consider {uri} publicly routable"
            );
        }

        // ULA (fc00::/7 minus AWS IMDS) is allowed ONLY with AllowlistOnly private LAN consent.
        assert!(
            validate_peer_direct_uri_with_options("https://[fd12:3456:789a::1]/kv", true).is_ok()
        );
        assert!(
            validate_peer_direct_uri_with_options("https://[fd12:3456:789a::1]/kv", false).is_err()
        );
        assert!(!is_public_routable_peer_direct_uri(
            "https://[fd12:3456:789a::1]/kv"
        ));

        // Legitimate IANA global unicast IPv6 endpoints continue to pass.
        for valid in [
            "https://[2606:4700:4700::1111]:8443/kv",
            "https://[2001:4860:4860::8888]/kv",
            "https://[2a00:1450:4001:800::200e]/kv",
        ] {
            assert!(
                validate_peer_direct_uri_with_options(valid, false).is_ok(),
                "valid global unicast {valid} must be accepted"
            );
            assert!(
                is_public_routable_peer_direct_uri(valid),
                "valid global unicast {valid} must be publicly routable"
            );
        }
    }

    #[test]
    fn sc_aud_1_non_special_schemes_percent_encoding_and_metadata_subdomains_blocked() {
        let unconditionally_blocked = [
            "grpc://127.0.0.1:50051/kv",
            "rdma://127.0.0.1:4791/kv",
            "grpc://169.254.169.254/latest/meta-data/",
            "rdma://169.254.169.254/kv",
            "grpc://0x7f000001:50051/kv",
            "rdma://0x7f000001/kv",
            "grpc://2130706433/kv",
            "rdma://0177.0.0.1/kv",
            "grpc://127.1/kv",
            "grpc://local%68ost:50051/kv",
            "rdma://local%68ost/kv",
            "http://local%68ost:8080/kv",
            "grpc://metadata%2egoogle%2einternal/computeMetadata",
            "rdma://metadata%2egoogle%2einternal/kv",
            "grpc://foo.metadata.goog/kv",
            "rdma://foo.metadata.goog./kv",
            "https://foo.metadata.goog/kv",
            "https://metadata.goog./kv",
            "grpc://[::1]:50051/kv",
            "rdma://[::ffff:169.254.169.254]/kv",
        ];
        for uri in unconditionally_blocked {
            assert!(
                validate_peer_direct_uri_with_options(uri, false).is_err(),
                "must reject {uri} when allow_private_lan=false"
            );
            assert!(
                validate_peer_direct_uri_with_options(uri, true).is_err(),
                "must reject {uri} even when allow_private_lan=true"
            );
            assert!(
                !is_public_routable_peer_direct_uri(uri),
                "is_public_routable_peer_direct_uri must return false for {uri}"
            );
        }

        // Private RFC1918 on grpc:// and rdma:// must be rejected unless allow_private_lan=true,
        // and must NEVER pass public discovery checks.
        for lan_uri in ["grpc://10.0.0.1:50051/kv", "rdma://10.0.0.1:4791/kv"] {
            assert!(
                validate_peer_direct_uri_with_options(lan_uri, false).is_err(),
                "must reject LAN {lan_uri} when allow_private_lan=false"
            );
            assert!(
                validate_peer_direct_uri_with_options(lan_uri, true).is_ok(),
                "must allow LAN {lan_uri} when allow_private_lan=true"
            );
            assert!(
                !is_public_routable_peer_direct_uri(lan_uri),
                "is_public_routable_peer_direct_uri must return false for LAN {lan_uri}"
            );
        }

        // Documentation IPv4 on non-special scheme must also be stripped by public discovery.
        assert!(!is_public_routable_peer_direct_uri(
            "grpc://192.0.2.1:50051/kv"
        ));
        assert!(!is_public_routable_peer_direct_uri(
            "rdma://gpu.example.com/kv"
        ));

        // Legitimate publicly routable grpc:// and rdma:// endpoints remain valid.
        for public_uri in [
            "grpc://kv.swarm.tips:50051/pkt%201",
            "rdma://1.1.1.1:4791/kv",
        ] {
            assert!(
                validate_peer_direct_uri_with_options(public_uri, false).is_ok(),
                "public {public_uri} must pass validation"
            );
            assert!(
                is_public_routable_peer_direct_uri(public_uri),
                "public {public_uri} must pass public discovery"
            );
        }
    }

    #[test]
    fn sc_aud_4_shape_byte_ceiling_envelope_invariants_and_accept_policy_lan_gating() {
        // 1. f32 [1048576, 4] = 16 MiB and [1048576, 2] = 8 MiB must be rejected.
        assert!(validate_shape(&[1_048_576, 4]).is_err());
        assert!(validate_shape_for_dtype(&[1_048_576, 4], "f32").is_err());
        assert!(validate_shape_for_dtype(&[1_048_576, 2], "f32").is_err());
        // [1048576, 1] in f32 is exactly 4 MiB -> accepted; in bf16 is 2 MiB -> accepted.
        assert_eq!(
            validate_shape_for_dtype(&[1_048_576, 1], "f32").unwrap(),
            MAX_LATENT_PACKET_BYTES
        );
        assert_eq!(
            validate_shape_for_dtype(&[1_048_576, 1], "bf16").unwrap(),
            2 * 1024 * 1024
        );

        // Codec spec rejects f32 shape exceeding 4 MiB.
        let mut oversized_codec = sample_codec("kv-cache/oversized-v1", None);
        oversized_codec.kv_shape = vec![1_048_576, 2];
        oversized_codec.dtypes = vec!["f32".into()];
        assert!(oversized_codec.validate().is_err());

        // 2. max_kv_slots = 256 enforced on 5D KV shapes.
        assert!(validate_shape(&[2, 2, 2, 256, 8]).is_ok());
        assert!(validate_shape(&[2, 2, 2, 257, 8]).is_err());
        assert!(validate_shape_for_dtype(&[2, 2, 2, 257, 8], "bf16").is_err());

        let base_env = || LatentPacketEnvelope {
            packet_id: "pkt-sc-aud-4".into(),
            codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
            translator_sha256: None,
            source_family: Some("smollm2".into()),
            procrustes_basis_sha256: None,
            tensor_sha256: "a".repeat(64),
            shape: vec![2, 2, 2, 4, 8],
            dtype: "bf16".into(),
            byte_len: 512,
            rope_offset: 0,
            transport: LatentTransport::GcsEphemeral,
            blob_path: Some("/v1/comms/latent/pkt-sc-aud-4/blob".into()),
            peer_direct_uri: None,
            expires_at: None,
            exact_refs: None,
            provenance: LatentProvenance::SelfReportedUnverified,
            untrusted_data: true,
        };
        assert!(base_env().validate().is_ok());

        // 3. Undersized byte_len (tensor_bytes > byte_len) must be rejected.
        let mut undersized = base_env();
        undersized.byte_len = 64; // [2,2,2,4,8] bf16 requires 512 B
        assert!(matches!(
            undersized.validate(),
            Err(CommsValidationError::InvalidByteLen(_))
        ));

        // 4. f32 16 MiB envelope with small byte_len must be rejected.
        let mut huge_f32 = base_env();
        huge_f32.shape = vec![1_048_576, 4];
        huge_f32.dtype = "f32".into();
        huge_f32.byte_len = 64;
        assert!(matches!(
            huge_f32.validate(),
            Err(CommsValidationError::InvalidShape(_))
        ));

        // 5. untrusted_data: false must be rejected.
        let mut spoofed_trust = base_env();
        spoofed_trust.untrusted_data = false;
        assert!(matches!(
            spoofed_trust.validate(),
            Err(CommsValidationError::InvalidPayload(_))
        ));

        // 6. PeerDirect with blob_path must be rejected.
        let mut hybrid_transport = base_env();
        hybrid_transport.transport = LatentTransport::PeerDirect;
        hybrid_transport.peer_direct_uri = Some("https://kv.swarm.tips/pkt".into());
        hybrid_transport.blob_path = Some("/v1/comms/latent/pkt-sc-aud-4/blob".into());
        assert!(matches!(
            hybrid_transport.validate(),
            Err(CommsValidationError::InvalidPayload(_))
        ));
        hybrid_transport.blob_path = None;
        assert!(hybrid_transport.validate().is_ok());

        // 7. 5D KV shape with > 256 slots rejected on LatentPacketEnvelope.
        let mut too_many_slots = base_env();
        too_many_slots.shape = vec![1, 2, 1, 257, 2];
        too_many_slots.byte_len = 4096;
        assert!(matches!(
            too_many_slots.validate(),
            Err(CommsValidationError::InvalidShape(_))
        ));

        // 8. LatentCapabilitiesDoc::validate gates private LAN peer_direct_endpoint on AllowlistOnly.
        let mut caps = LatentCapabilitiesDoc {
            wallet: "solana:main:w1".into(),
            enabled: true,
            accept_policy: LatentAcceptPolicy::AllowlistOnly,
            codecs: vec![sample_codec("kv-cache/qwen2.5-1.5b-v1", None)],
            transports: vec![LatentTransport::PeerDirect],
            allowed_peers: vec!["solana:main:w2".into()],
            peer_direct_endpoint: Some("grpc://10.0.0.2:50051/kv".into()),
            max_packet_bytes: MAX_LATENT_PACKET_BYTES,
            updated_at: Utc::now(),
            expires_at: None,
        };
        assert!(caps.validate().is_ok());
        caps.accept_policy = LatentAcceptPolicy::HandshakeOnly;
        assert!(caps.validate().is_err());
        caps.accept_policy = LatentAcceptPolicy::RoomMembersOnly;
        assert!(caps.validate().is_err());
        caps.peer_direct_endpoint = Some("https://kv.swarm.tips/kv".into());
        assert!(caps.validate().is_ok());
    }
}
