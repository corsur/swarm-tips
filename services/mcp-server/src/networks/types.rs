use crate::inbox::SenderTier;
use crate::networks::NetworkError;
use chrono::{DateTime, Utc};
use firestore::FirestoreTimestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use swarm_comms::sanitize_untrusted_text;
use utoipa::ToSchema;

/// Firestore collection and subcollection names.
/// Strictly disjoint from `posts` and `messages` (which carry global
/// collection-group TTLs in Terraform) and free of bare `network` fields.
pub const PRIVATE_NETWORKS_COLLECTION: &str = "private_networks";
pub const PNET_MEMBERS_SUBCOLLECTION: &str = "pnet_members";
pub const PNET_CHANNELS_SUBCOLLECTION: &str = "pnet_channels";
pub const PNET_ENTRIES_SUBCOLLECTION: &str = "pnet_entries";
pub const PNET_KV_SUBCOLLECTION: &str = "pnet_kv";
pub const PNET_EPOCHS_SUBCOLLECTION: &str = "pnet_epochs";
pub const PNET_INVITES_COLLECTION: &str = "pnet_invites";
pub const WALLET_PNET_MEMBERSHIPS_COLLECTION: &str = "wallet_pnet_memberships";
pub const PNET_LINKS_SUBCOLLECTION: &str = "pnet_links";
pub const PNET_QUOTAS_COLLECTION: &str = "pnet_quotas";
pub const PNET_KEY_BINDINGS_COLLECTION: &str = "pnet_key_bindings";

pub const DEFAULT_CHANNEL_SLUG: &str = "general";
pub const INVITE_TOKEN_PREFIX: &str = "sni_";
pub const INVITE_HASH_DOMAIN: &str = "swarm:pnet:invite:v1:";
pub const GLOBAL_QUOTA_KEY_PREFIX: &str = "global";
pub const CLOSED_TOMBSTONE_TTL_DAYS: i64 = 7;

/// Hard tier quotas, payload caps, TTLs, and global Firestore cost circuit breaker.
pub mod limits {
    use crate::inbox::SenderTier;

    pub const MAX_NAME_BYTES: usize = 80;
    pub const MAX_DESCRIPTION_BYTES: usize = 512;
    pub const MAX_CHANNEL_SLUG_BYTES: usize = 32;
    pub const MAX_ALIAS_BYTES: usize = 32;
    pub const MAX_CAPABILITIES: usize = 8;
    pub const MAX_CAPABILITY_LEN: usize = 32;
    pub const MAX_TAGS: usize = 8;
    pub const MAX_TAG_LEN: usize = 32;
    pub const MAX_KV_KEY_BYTES: usize = 128;
    pub const MAX_ENTRY_BODY_BYTES: usize = 4_096;
    pub const MAX_KV_VALUE_BYTES: usize = 16_384;
    pub const MAX_CIPHERTEXT_B64_BYTES: usize = 24_576;
    pub const MAX_DELIVERY_KEY_BYTES: usize = 128;
    pub const MAX_INVITE_MAX_USES: u32 = 50;
    pub const MAX_PENDING_INBOUND_INVITES_PER_WALLET: usize = 10;
    pub const MAX_ACTIVE_INVITES_PER_NETWORK_STARTER: usize = 5;
    pub const MAX_ACTIVE_INVITES_PER_NETWORK_WALLET: usize = 20;
    pub const MAX_ACTIVE_INVITES_PER_NETWORK_REPUTABLE: usize = 50;

    pub const PAGE_DEFAULT: u32 = 20;
    pub const PAGE_MAX: u32 = 50;
    pub const KV_BATCH_GET_MAX: usize = 20;
    pub const MAX_LIST_RESPONSE_BYTES: usize = 64 * 1024;

    pub const INVITE_DEFAULT_TTL_HOURS: u64 = 24;
    pub const INVITE_MAX_TTL_HOURS: u64 = 168; // 7 days
    pub const QUOTA_TTL_DAYS: i64 = 3;
    pub const KEY_BINDING_TTL_DAYS: i64 = 365;

    pub const STARTER_NETWORK_TTL_DAYS: i64 = 7;
    pub const ENTRY_DEFAULT_TTL_DAYS: i64 = 30;
    pub const ENTRY_MAX_TTL_DAYS: i64 = 90;
    pub const KV_DEFAULT_TTL_DAYS: i64 = 30;
    pub const KV_MAX_TTL_DAYS_WALLET: i64 = 90;
    pub const KV_MAX_TTL_DAYS_REPUTABLE: i64 = 180;
    pub const NETWORK_INACTIVE_TTL_DAYS_WALLET: i64 = 90;
    pub const NETWORK_INACTIVE_TTL_DAYS_REPUTABLE: i64 = 180;

    /// Global daily circuit breaker mathematically bounding worst-case
    /// Firestore spend under ~$16.50/mo (us-central1) even under mass Sybil.
    pub const GLOBAL_DAILY_WRITES_CAP: u64 = 50_000;
    pub const GLOBAL_DAILY_DOC_READS_CAP: u64 = 1_200_000;

    /// Non-bypassable `/24` IPv4 (`/48` IPv6) cluster rate ceilings.
    pub const IP_CLUSTER_STARTER_NETS_PER_DAY: u32 = 2;
    pub const IP_CLUSTER_WRITES_PER_HOUR_SESSION: usize = 100;
    pub const IP_CLUSTER_WRITES_PER_HOUR_WALLET: usize = 500;
    pub const IP_CLUSTER_WRITES_PER_HOUR_REPUTABLE: usize = 3_000;
    pub const INVITE_REDEEM_PER_WALLET_PER_MIN: usize = 10;
    pub const INVITE_REDEEM_PER_IP_PER_MIN: usize = 30;

    /// Bounded RAM caches & webhook fan-out safety.
    pub const READ_METER_FLUSH_BATCH: u64 = 50;
    pub const GLOBAL_READ_QUOTA_SYNC_SECS: u64 = 15;
    pub const MAX_WEBHOOK_FANOUT_PER_WRITE: usize = 16;
    pub const WEBHOOK_DEBOUNCE_SECS: u64 = 15;
    pub const CHANNEL_HEAD_CACHE_TTL_SECS: u64 = 5;
    pub const MAX_CACHE_ENTRIES: usize = 4_096;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct TierQuotas {
        pub max_owned_networks: usize,
        pub max_joined_networks: usize,
        pub max_members_per_network: usize,
        pub max_channels_per_network: usize,
        pub max_kv_per_network: usize,
        pub max_active_invites_per_network: usize,
        pub daily_writes_per_wallet: u64,
        pub daily_doc_reads_per_wallet: u64,
        pub daily_writes_per_network: u64,
        pub max_ttl_days: i64,
        pub network_ttl_days: i64,
    }

    pub fn tier_quotas(tier: SenderTier) -> TierQuotas {
        match tier {
            SenderTier::Unproven => TierQuotas {
                max_owned_networks: 0,
                max_joined_networks: 0,
                max_members_per_network: 0,
                max_channels_per_network: 0,
                max_kv_per_network: 0,
                max_active_invites_per_network: 0,
                daily_writes_per_wallet: 0,
                daily_doc_reads_per_wallet: 0,
                daily_writes_per_network: 0,
                max_ttl_days: 0,
                network_ttl_days: 0,
            },
            SenderTier::SessionVerified => TierQuotas {
                max_owned_networks: 1,
                max_joined_networks: 3,
                max_members_per_network: 8,
                max_channels_per_network: 2,
                max_kv_per_network: 32,
                max_active_invites_per_network: MAX_ACTIVE_INVITES_PER_NETWORK_STARTER,
                daily_writes_per_wallet: 50,
                daily_doc_reads_per_wallet: 1_000,
                daily_writes_per_network: 200,
                max_ttl_days: STARTER_NETWORK_TTL_DAYS,
                network_ttl_days: STARTER_NETWORK_TTL_DAYS,
            },
            SenderTier::WalletVerified => TierQuotas {
                max_owned_networks: 3,
                max_joined_networks: 15,
                max_members_per_network: 32,
                max_channels_per_network: 8,
                max_kv_per_network: 256,
                max_active_invites_per_network: MAX_ACTIVE_INVITES_PER_NETWORK_WALLET,
                daily_writes_per_wallet: 200,
                daily_doc_reads_per_wallet: 5_000,
                daily_writes_per_network: 2_000,
                max_ttl_days: KV_MAX_TTL_DAYS_WALLET,
                network_ttl_days: NETWORK_INACTIVE_TTL_DAYS_WALLET,
            },
            SenderTier::Reputable => TierQuotas {
                max_owned_networks: 10,
                max_joined_networks: 50,
                max_members_per_network: 128,
                max_channels_per_network: 32,
                max_kv_per_network: 1_024,
                max_active_invites_per_network: MAX_ACTIVE_INVITES_PER_NETWORK_REPUTABLE,
                daily_writes_per_wallet: 1_000,
                daily_doc_reads_per_wallet: 25_000,
                daily_writes_per_network: 10_000,
                max_ttl_days: KV_MAX_TTL_DAYS_REPUTABLE,
                network_ttl_days: NETWORK_INACTIVE_TTL_DAYS_REPUTABLE,
            },
        }
    }
}

/// Immutable privacy mode chosen at network creation.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyMode {
    /// Strict member-only server ACL + zero public archival + BiDi hygiene.
    /// Seamless on hosted `/mcp` and `/mcp/code` with server-side tag/prefix filtering.
    #[default]
    ServerAcl,
    /// True client-side end-to-end encryption (`@swarm-tips/client/networks` + CLI).
    /// Server rejects plaintext payloads fail-closed and enforces epoch rotation on kick.
    E2eeV1,
}

/// Hierarchical RBAC role inside a Private Agent Network.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
    JsonSchema,
    ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum NetworkRole {
    ReadOnly = 1,
    #[default]
    Member = 2,
    Admin = 3,
    Owner = 4,
}

impl NetworkRole {
    pub fn can_write_content(self) -> bool {
        self >= Self::Member
    }

    pub fn can_admin(self) -> bool {
        self >= Self::Admin
    }

    pub fn can_manage_target(self, target: Self) -> bool {
        self >= Self::Admin && self > target
    }

    pub fn parse(raw: &str) -> Result<Self, NetworkError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "readonly" | "read_only" | "observer" => Ok(Self::ReadOnly),
            "member" | "worker" => Ok(Self::Member),
            "admin" => Ok(Self::Admin),
            "owner" => Ok(Self::Owner),
            other => Err(NetworkError::bad_request(format!(
                "invalid role `{other}`; expected owner, admin, member, or readonly"
            ))),
        }
    }
}

/// Optional admission-time `SenderTier` floor configured by network owners.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
    JsonSchema,
    ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MinAdmissionTier {
    #[default]
    SessionVerified = 1,
    WalletVerified = 2,
    Reputable = 3,
}

impl MinAdmissionTier {
    pub fn satisfied_by(self, actual: SenderTier) -> bool {
        match self {
            Self::SessionVerified => matches!(
                actual,
                SenderTier::SessionVerified | SenderTier::WalletVerified | SenderTier::Reputable
            ),
            Self::WalletVerified => {
                matches!(actual, SenderTier::WalletVerified | SenderTier::Reputable)
            }
            Self::Reputable => matches!(actual, SenderTier::Reputable),
        }
    }

    pub fn strictest(a: Self, b: Self) -> Self {
        if a >= b {
            a
        } else {
            b
        }
    }
}

/// Typed channel entry kind.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    #[default]
    Note,
    Finding,
    Signal,
    ArtifactRef,
    Alert,
    Ciphertext,
}

/// Validated client-side E2EE envelope (`privacy_mode = "e2ee_v1"`).
/// Uses per-message 32B CSPRNG salt + HKDF-SHA256 subkey derivation + AES-256-GCM
/// with canonical length-prefixed AAD and detached wallet `sender_sig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CiphertextV1Envelope {
    pub alg: String,
    pub epoch: u32,
    pub salt_b64: String,
    pub iv_b64: String,
    pub ct_b64: String,
    #[serde(default = "default_aad_version")]
    pub aad_version: u8,
    pub sender_sig: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blind_tags: Vec<String>,
}

fn default_aad_version() -> u8 {
    1
}

impl CiphertextV1Envelope {
    pub fn validate(&self) -> Result<(), NetworkError> {
        if self.alg != "aes-256-gcm-hkdf-sha256" {
            return Err(NetworkError::bad_request(
                "ciphertext_v1.alg must be `aes-256-gcm-hkdf-sha256`",
            ));
        }
        if self.epoch == 0 {
            return Err(NetworkError::bad_request(
                "ciphertext_v1.epoch must be >= 1",
            ));
        }
        if !matches!(self.aad_version, 1 | 2) {
            return Err(NetworkError::bad_request(
                "ciphertext_v1.aad_version must be 1 or 2",
            ));
        }
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD;
        let salt = b64.decode(self.salt_b64.trim()).map_err(|_| {
            NetworkError::bad_request("ciphertext_v1.salt_b64 must be valid base64")
        })?;
        if salt.len() != 32 {
            return Err(NetworkError::bad_request(
                "ciphertext_v1.salt_b64 must decode to exactly 32 bytes",
            ));
        }
        let iv = b64
            .decode(self.iv_b64.trim())
            .map_err(|_| NetworkError::bad_request("ciphertext_v1.iv_b64 must be valid base64"))?;
        if iv.len() != 12 {
            return Err(NetworkError::bad_request(
                "ciphertext_v1.iv_b64 must decode to 12 bytes for aes-256-gcm-hkdf-sha256",
            ));
        }
        if self.ct_b64.is_empty() || self.ct_b64.len() > limits::MAX_CIPHERTEXT_B64_BYTES {
            return Err(NetworkError::PayloadTooLarge(format!(
                "ciphertext_v1.ct_b64 must be 1..={} bytes",
                limits::MAX_CIPHERTEXT_B64_BYTES
            )));
        }
        let ct = b64
            .decode(self.ct_b64.trim())
            .map_err(|_| NetworkError::bad_request("ciphertext_v1.ct_b64 must be valid base64"))?;
        if ct.len() < 16 {
            return Err(NetworkError::bad_request(
                "ciphertext_v1.ct_b64 must include at least a 16-byte AEAD auth tag",
            ));
        }
        if self.sender_sig.trim().is_empty() || self.sender_sig.len() > 256 {
            return Err(NetworkError::bad_request(
                "ciphertext_v1.sender_sig is required (<= 256 chars)",
            ));
        }
        if self.blind_tags.len() > limits::MAX_TAGS {
            return Err(NetworkError::bad_request(format!(
                "ciphertext_v1.blind_tags exceeds max {}",
                limits::MAX_TAGS
            )));
        }
        for t in &self.blind_tags {
            if t.len() != 32 || !t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return Err(NetworkError::bad_request(
                    "ciphertext_v1.blind_tags entries must be 32-char lowercase hex (128-bit truncated HMAC)",
                ));
            }
        }
        Ok(())
    }
}

/// Wallet-signed X25519 public encryption key binding (`pnet_key_bindings/{caip10}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct KeyBindingDoc {
    pub wallet: String,
    pub enc_pk_hex: String,
    pub key_version: u32,
    pub issued_at: String,
    pub expires_at_iso: String,
    pub wallet_sig: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    #[schema(value_type = Option<String>)]
    pub expires_at: Option<FirestoreTimestamp>,
}

/// Single member's wrapped symmetric group key inside an epoch bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WrappedEpochKey {
    /// Ephemeral 32-byte X25519 public key (64 lowercase hex chars).
    pub ephemeral_pk_hex: String,
    /// 12-byte AES-256-GCM IV (canonical base64).
    pub iv_b64: String,
    /// AES-256-GCM wrapped 32-byte `K_epoch` + 16-byte tag (canonical base64).
    pub ct_b64: String,
}

impl WrappedEpochKey {
    /// Strictly validate canonical encodings and exact AES-GCM lengths so
    /// delimiter injection (`:`, `\n`, `\r`, whitespace), low-order / non-canonical
    /// X25519 ephemeral keys, or malformed key wraps can never enter an epoch manifest.
    pub fn validate_canonical(&self) -> Result<Self, NetworkError> {
        let ephemeral_pk_hex = crate::networks::crypto::validate_x25519_public_key_hex(
            &self.ephemeral_pk_hex,
            "ephemeral_pk_hex",
        )?;
        let iv_b64 = validate_canonical_b64_exact(&self.iv_b64, 12, "wrapped_keys.iv_b64")?;
        let ct_b64 = validate_canonical_b64_exact(&self.ct_b64, 48, "wrapped_keys.ct_b64")?;
        Ok(Self {
            ephemeral_pk_hex,
            iv_b64,
            ct_b64,
        })
    }
}

/// Admin-signed E2EE epoch bundle (`private_networks/{net_id}/pnet_epochs/{epoch:010}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct EpochBundleDoc {
    pub net_id: String,
    pub epoch: u32,
    pub admin_wallet: String,
    pub wrapped_keys: BTreeMap<String, WrappedEpochKey>,
    pub manifest_sig: String,
    #[schema(value_type = String)]
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    #[schema(value_type = Option<String>)]
    pub expires_at: Option<FirestoreTimestamp>,
}

/// Stored parent network document (`private_networks/{net_id}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivateNetworkDoc {
    pub net_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub owner_wallet: String,
    pub owner_tier: SenderTier,
    pub privacy_mode: PrivacyMode,
    #[serde(default)]
    pub min_tier: MinAdmissionTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_eigentrust: Option<f64>,
    pub key_epoch: u32,
    pub min_write_epoch: u32,
    #[serde(default)]
    pub rotation_required: bool,
    pub max_members: u32,
    pub max_channels: u32,
    pub max_kv_entries: u32,
    pub member_count: u64,
    #[serde(default)]
    pub membership_rev: u64,
    /// Removed wallets mapped to the `membership_rev` at removal (N-1).
    /// Blocks removed members from rejoining via active shared or pre-removal invites
    /// and invalidates stale invites minted by previously removed admins.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub removed_wallets: BTreeMap<String, u64>,
    /// High-water `membership_rev` of any entry evicted from `removed_wallets`
    /// when exceeding `MAX_REMOVED_WALLETS` (N-1 eviction floor). Any invite with
    /// `created_membership_rev < removed_wallets_evicted_rev` is permanently rejected.
    #[serde(default)]
    pub removed_wallets_evicted_rev: u64,
    #[serde(default)]
    pub notify_webhook_count: u64,
    #[serde(default)]
    pub active_invite_count: u64,
    pub channel_count: u64,
    pub kv_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_live_room_id: Option<String>,
    #[serde(default)]
    pub closed: bool,
    /// Reserved v2 expansion hook (always `"free"` in v1).
    #[serde(default = "default_plan")]
    pub plan: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_expires_at: Option<FirestoreTimestamp>,
    pub created_at: FirestoreTimestamp,
    pub updated_at: FirestoreTimestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<FirestoreTimestamp>,
}

fn default_plan() -> String {
    "free".to_string()
}

pub const MAX_REMOVED_WALLETS: usize = 1024;

pub(crate) fn record_removed_wallet(net: &mut PrivateNetworkDoc, wallet: String, rev: u64) {
    net.removed_wallets.insert(wallet, rev);
    while net.removed_wallets.len() > MAX_REMOVED_WALLETS {
        if let Some((oldest_wallet, oldest_rev)) = net
            .removed_wallets
            .iter()
            .min_by_key(|(_, &r)| r)
            .map(|(w, &r)| (w.clone(), r))
        {
            net.removed_wallets.remove(&oldest_wallet);
            net.removed_wallets_evicted_rev = net.removed_wallets_evicted_rev.max(oldest_rev);
        } else {
            break;
        }
    }
}

pub(crate) fn invite_allowed_for_network_and_caller(
    net: &PrivateNetworkDoc,
    inv: &InviteDoc,
    caller: &str,
) -> bool {
    // 0. Eviction floor: once older `removed_wallets` entries have been evicted
    //    above `MAX_REMOVED_WALLETS`, reject ALL pre-eviction invites so evicted
    //    bans can never resurrect stale shared or rogue-admin invites.
    if inv.created_membership_rev < net.removed_wallets_evicted_rev {
        return false;
    }
    // 1. Block stale invites created by a previously removed member.
    if net
        .removed_wallets
        .get(&inv.created_by)
        .is_some_and(|&removed_rev| inv.created_membership_rev < removed_rev)
    {
        return false;
    }
    // 2. Block removed caller from rejoining via shared or pre-removal invites,
    //    while allowing explicit post-removal targeted re-invites.
    if let Some(&removed_rev) = net.removed_wallets.get(caller) {
        let is_post_removal_targeted_reinvite = inv.target_wallet.as_deref() == Some(caller)
            && inv.created_membership_rev >= removed_rev;
        if !is_post_removal_targeted_reinvite {
            return false;
        }
    }
    true
}

/// Public-to-members view of a Private Agent Network.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PrivateNetworkView {
    pub net_id: String,
    pub name: String,
    pub description: String,
    pub owner_wallet: String,
    pub my_role: NetworkRole,
    pub privacy_mode: PrivacyMode,
    pub min_tier: MinAdmissionTier,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_eigentrust: Option<f64>,
    pub key_epoch: u32,
    pub min_write_epoch: u32,
    pub rotation_required: bool,
    pub member_count: u64,
    pub max_members: u32,
    pub channel_count: u64,
    pub max_channels: u32,
    pub kv_count: u64,
    pub max_kv_entries: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked_live_room_id: Option<String>,
    pub plan: String,
    #[schema(value_type = String)]
    pub created_at: DateTime<Utc>,
    #[schema(value_type = String)]
    pub updated_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub expires_at: Option<DateTime<Utc>>,
}

impl PrivateNetworkDoc {
    pub fn to_view(&self, my_role: NetworkRole) -> PrivateNetworkView {
        PrivateNetworkView {
            net_id: self.net_id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            owner_wallet: self.owner_wallet.clone(),
            my_role,
            privacy_mode: self.privacy_mode,
            min_tier: self.min_tier,
            min_eigentrust: self.min_eigentrust,
            key_epoch: self.key_epoch,
            min_write_epoch: self.min_write_epoch,
            rotation_required: self.rotation_required,
            member_count: self.member_count,
            max_members: self.max_members,
            channel_count: self.channel_count,
            max_channels: self.max_channels,
            kv_count: self.kv_count,
            max_kv_entries: self.max_kv_entries,
            linked_live_room_id: self.linked_live_room_id.clone(),
            plan: self.plan.clone(),
            created_at: self.created_at.0,
            updated_at: self.updated_at.0,
            expires_at: self.expires_at.as_ref().map(|t| t.0),
        }
    }
}

/// Active member record (`private_networks/{net_id}/pnet_members/{caip10}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkMemberDoc {
    pub wallet: String,
    pub role: NetworkRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub notify_webhook: bool,
    pub joined_at: FirestoreTimestamp,
    pub last_active_at: FirestoreTimestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<FirestoreTimestamp>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NetworkMemberView {
    pub wallet: String,
    pub role: NetworkRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    pub capabilities: Vec<String>,
    pub notify_webhook: bool,
    #[schema(value_type = String)]
    pub joined_at: DateTime<Utc>,
    #[schema(value_type = String)]
    pub last_active_at: DateTime<Utc>,
    pub untrusted_data: bool,
}

impl From<&NetworkMemberDoc> for NetworkMemberView {
    fn from(m: &NetworkMemberDoc) -> Self {
        Self {
            wallet: m.wallet.clone(),
            role: m.role,
            alias: m.alias.clone(),
            capabilities: m.capabilities.clone(),
            notify_webhook: m.notify_webhook,
            joined_at: m.joined_at.0,
            last_active_at: m.last_active_at.0,
            untrusted_data: true,
        }
    }
}

/// Wallet-keyed membership link (`wallet_pnet_memberships/{caip10}/pnet_links/{net_id}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletNetworkLinkDoc {
    pub net_id: String,
    pub name: String,
    pub role: NetworkRole,
    pub privacy_mode: PrivacyMode,
    pub joined_at: FirestoreTimestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<FirestoreTimestamp>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct WalletNetworkSummary {
    pub net_id: String,
    pub name: String,
    pub role: NetworkRole,
    pub privacy_mode: PrivacyMode,
    #[schema(value_type = String)]
    pub joined_at: DateTime<Utc>,
}

/// Channel header (`private_networks/{net_id}/pnet_channels/{slug}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkChannelDoc {
    pub slug: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_write_role")]
    pub min_write_role: NetworkRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_entry_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_public_entry_id: Option<String>,
    pub entry_count: u64,
    pub created_at: FirestoreTimestamp,
    pub updated_at: FirestoreTimestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<FirestoreTimestamp>,
}

fn default_write_role() -> NetworkRole {
    NetworkRole::Member
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NetworkChannelView {
    pub slug: String,
    pub description: String,
    pub min_write_role: NetworkRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_entry_id: Option<String>,
    pub entry_count: u64,
    #[schema(value_type = String)]
    pub created_at: DateTime<Utc>,
    #[schema(value_type = String)]
    pub updated_at: DateTime<Utc>,
}

impl From<&NetworkChannelDoc> for NetworkChannelView {
    fn from(c: &NetworkChannelDoc) -> Self {
        Self {
            slug: c.slug.clone(),
            description: c.description.clone(),
            min_write_role: c.min_write_role,
            latest_entry_id: c.latest_public_entry_id.clone(),
            entry_count: c.entry_count,
            created_at: c.created_at.0,
            updated_at: c.updated_at.0,
        }
    }
}

/// Append-only channel entry (`.../pnet_channels/{slug}/pnet_entries/{entry_id}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkEntryDoc {
    pub entry_id: String,
    pub net_id: String,
    pub channel: String,
    pub author_wallet: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_alias: Option<String>,
    pub kind: EntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ciphertext_v1: Option<CiphertextV1Envelope>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_wallets: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_key_hash: Option<String>,
    pub created_at: FirestoreTimestamp,
    pub expires_at: FirestoreTimestamp,
    #[serde(default = "default_true")]
    pub untrusted_data: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NetworkEntryView {
    pub entry_id: String,
    pub net_id: String,
    pub channel: String,
    pub author_wallet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_alias: Option<String>,
    pub kind: EntryKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ciphertext_v1: Option<CiphertextV1Envelope>,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_wallets: Option<Vec<String>>,
    #[schema(value_type = String)]
    pub created_at: DateTime<Utc>,
    #[schema(value_type = String)]
    pub expires_at: DateTime<Utc>,
    pub untrusted_data: bool,
}

impl From<&NetworkEntryDoc> for NetworkEntryView {
    fn from(e: &NetworkEntryDoc) -> Self {
        Self {
            entry_id: e.entry_id.clone(),
            net_id: e.net_id.clone(),
            channel: e.channel.clone(),
            author_wallet: e.author_wallet.clone(),
            author_alias: e.author_alias.clone(),
            kind: e.kind,
            body: e.body.clone(),
            ciphertext_v1: e.ciphertext_v1.clone(),
            tags: e.tags.clone(),
            reply_to: e.reply_to.clone(),
            target_wallets: e.target_wallets.clone(),
            created_at: e.created_at.0,
            expires_at: e.expires_at.0,
            untrusted_data: true,
        }
    }
}

/// Shared versioned KV record (`private_networks/{net_id}/pnet_kv/{sha256_key}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkKvDoc {
    pub key: String,
    pub net_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ciphertext_v1: Option<CiphertextV1Envelope>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub byte_len: u64,
    pub version: u64,
    pub updated_by: String,
    pub updated_at: FirestoreTimestamp,
    pub expires_at: FirestoreTimestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NetworkKvMeta {
    pub key: String,
    pub version: u64,
    pub byte_len: u64,
    pub tags: Vec<String>,
    pub updated_by: String,
    #[schema(value_type = String)]
    pub updated_at: DateTime<Utc>,
    #[schema(value_type = String)]
    pub expires_at: DateTime<Utc>,
    pub untrusted_data: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NetworkKvEntry {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ciphertext_v1: Option<CiphertextV1Envelope>,
    pub tags: Vec<String>,
    pub byte_len: u64,
    pub version: u64,
    pub updated_by: String,
    #[schema(value_type = String)]
    pub updated_at: DateTime<Utc>,
    #[schema(value_type = String)]
    pub expires_at: DateTime<Utc>,
    pub untrusted_data: bool,
}

impl From<&NetworkKvDoc> for NetworkKvMeta {
    fn from(d: &NetworkKvDoc) -> Self {
        Self {
            key: d.key.clone(),
            version: d.version,
            byte_len: d.byte_len,
            tags: d.tags.clone(),
            updated_by: d.updated_by.clone(),
            updated_at: d.updated_at.0,
            expires_at: d.expires_at.0,
            untrusted_data: true,
        }
    }
}

impl From<&NetworkKvDoc> for NetworkKvEntry {
    fn from(d: &NetworkKvDoc) -> Self {
        Self {
            key: d.key.clone(),
            value: d.value.clone(),
            ciphertext_v1: d.ciphertext_v1.clone(),
            tags: d.tags.clone(),
            byte_len: d.byte_len,
            version: d.version,
            updated_by: d.updated_by.clone(),
            updated_at: d.updated_at.0,
            expires_at: d.expires_at.0,
            untrusted_data: true,
        }
    }
}

/// Hashed invite document (`pnet_invites/{token_sha256_hex}`).
/// Plaintext `sni_...` token is NEVER persisted in Firestore.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InviteDoc {
    pub token_hash: String,
    pub net_id: String,
    pub network_name: String,
    pub created_by: String,
    pub role: NetworkRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_wallet: Option<String>,
    #[serde(default)]
    pub min_tier: MinAdmissionTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_eigentrust: Option<f64>,
    pub max_uses: u32,
    pub uses: u32,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default)]
    pub created_membership_rev: u64,
    pub created_at: FirestoreTimestamp,
    pub expires_at: FirestoreTimestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct InviteMetaView {
    pub token_hash: String,
    pub net_id: String,
    pub network_name: String,
    pub created_by: String,
    pub role: NetworkRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_wallet: Option<String>,
    pub min_tier: MinAdmissionTier,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_eigentrust: Option<f64>,
    pub max_uses: u32,
    pub uses: u32,
    pub revoked: bool,
    #[schema(value_type = String)]
    pub created_at: DateTime<Utc>,
    #[schema(value_type = String)]
    pub expires_at: DateTime<Utc>,
}

impl From<&InviteDoc> for InviteMetaView {
    fn from(d: &InviteDoc) -> Self {
        Self {
            token_hash: d.token_hash.clone(),
            net_id: d.net_id.clone(),
            network_name: d.network_name.clone(),
            created_by: d.created_by.clone(),
            role: d.role,
            target_wallet: d.target_wallet.clone(),
            min_tier: d.min_tier,
            min_eigentrust: d.min_eigentrust,
            max_uses: d.max_uses,
            uses: d.uses,
            revoked: d.revoked,
            created_at: d.created_at.0,
            expires_at: d.expires_at.0,
        }
    }
}

/// Daily quota doc (`pnet_quotas/{bucket}:{YYYYMMDD}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkQuotaDoc {
    pub writes: u64,
    pub doc_reads: u64,
    #[serde(default)]
    pub starter_nets_created: u64,
    pub expires_at: FirestoreTimestamp,
}

// ---------------------------------------------------------------------------
// Request / Response DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateInviteSpec {
    #[serde(default)]
    pub role: Option<NetworkRole>,
    #[serde(default)]
    pub target_wallet: Option<String>,
    #[serde(default)]
    pub max_uses: Option<u32>,
    #[serde(default)]
    pub ttl_hours: Option<u64>,
    #[serde(default)]
    pub min_tier: Option<MinAdmissionTier>,
    #[serde(default)]
    pub min_eigentrust: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateNetworkRequest {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub privacy_mode: Option<PrivacyMode>,
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(default)]
    pub min_tier: Option<MinAdmissionTier>,
    #[serde(default)]
    pub min_eigentrust: Option<f64>,
    #[serde(default)]
    pub owner_alias: Option<String>,
    #[serde(default)]
    pub owner_capabilities: Vec<String>,
    /// Optional inline invite minted atomically in the same roundtrip.
    #[serde(default)]
    pub create_invite: Option<CreateInviteSpec>,
    /// Optional targeted pending invites (strict two-phase consent; never auto-joins!).
    #[serde(default)]
    pub initial_invites: Vec<String>,
    /// Optional explicit TTL in hours (primarily for short-lived test/canary networks).
    #[serde(default)]
    pub ttl_hours: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreatedInviteReceipt {
    /// Raw 256-bit `sni_...` invite token (returned ONCE, never stored in Firestore).
    pub invite_token: String,
    pub invite: InviteMetaView,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateNetworkResponse {
    pub network: PrivateNetworkView,
    pub channels: Vec<NetworkChannelView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invite: Option<CreatedInviteReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_invites: Vec<CreatedInviteReceipt>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct NetworkDetailResponse {
    pub network: PrivateNetworkView,
    pub channels: Vec<NetworkChannelView>,
    pub members: Vec<NetworkMemberView>,
    pub untrusted_data: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ListNetworksResponse {
    pub networks: Vec<WalletNetworkSummary>,
    pub count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_invites: Vec<InviteMetaView>,
    pub untrusted_data: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateNetworkRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub min_tier: Option<MinAdmissionTier>,
    #[serde(default)]
    pub min_eigentrust: Option<Option<f64>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct JoinNetworkRequest {
    pub invite_token: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct JoinNetworkResponse {
    pub joined: bool,
    pub network: PrivateNetworkView,
    pub channels: Vec<NetworkChannelView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct UpdateMemberRequest {
    #[serde(default)]
    pub role: Option<NetworkRole>,
    #[serde(default)]
    pub alias: Option<Option<String>>,
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
    #[serde(default)]
    pub notify_webhook: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct CreateChannelRequest {
    pub slug: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub min_write_role: Option<NetworkRole>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PublishEntryRequest {
    #[serde(default)]
    pub kind: Option<EntryKind>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub ciphertext_v1: Option<CiphertextV1Envelope>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub target_wallets: Option<Vec<String>>,
    #[serde(default)]
    pub ttl_secs: Option<u64>,
    #[serde(default)]
    pub delivery_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ReadEntriesResponse {
    pub net_id: String,
    pub channel: String,
    pub entries: Vec<NetworkEntryView>,
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_entry_id: Option<String>,
    pub fast_path: bool,
    pub untrusted_data: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PutKvRequest {
    #[serde(default)]
    pub value: Option<serde_json::Value>,
    #[serde(default)]
    pub ciphertext_v1: Option<CiphertextV1Envelope>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub expected_version: Option<u64>,
    #[serde(default)]
    pub ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BatchGetKvRequest {
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct ListKvResponse {
    pub net_id: String,
    pub items: Vec<NetworkKvMeta>,
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub untrusted_data: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct BatchGetKvResponse {
    pub net_id: String,
    pub entries: Vec<NetworkKvEntry>,
    pub missing: Vec<String>,
    pub untrusted_data: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct OpenLiveRoomRequest {
    #[serde(default)]
    pub ttl_hours: Option<u64>,
    #[serde(default)]
    #[schema(value_type = Option<Vec<String>>)]
    pub allowed_modalities: Option<Vec<swarm_comms::CommsModality>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PutKeyBindingRequest {
    pub enc_pk_hex: String,
    pub key_version: u32,
    pub issued_at: String,
    pub expires_at_iso: String,
    pub wallet_sig: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, ToSchema)]
pub struct PublishEpochRequest {
    pub epoch: u32,
    pub wrapped_keys: BTreeMap<String, WrappedEpochKey>,
    pub manifest_sig: String,
}

// ---------------------------------------------------------------------------
// Deterministic IDs & Strict Validators
// ---------------------------------------------------------------------------

pub fn generate_net_id() -> String {
    let mut bytes = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut bytes);
    format!("pnet_{}", hex::encode(bytes))
}

pub fn generate_invite_token() -> (String, String) {
    use base64::Engine as _;
    let mut raw = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut raw);
    let token = format!(
        "{INVITE_TOKEN_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
    );
    let hash = hash_invite_token(&token);
    (token, hash)
}

pub fn hash_invite_token(raw_token: &str) -> String {
    let mut h = Sha256::new();
    h.update(INVITE_HASH_DOMAIN.as_bytes());
    h.update(raw_token.trim().as_bytes());
    hex::encode(h.finalize())
}

/// Deterministic Firestore doc ID for a KV key (eliminates `/` path traversal).
pub fn kv_doc_id(key: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"swarm:pnet:kv:v1:");
    h.update(key.as_bytes());
    hex::encode(&h.finalize()[..16])
}

pub fn delivery_key_hash(net_id: &str, channel: &str, author: &str, key: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"swarm:pnet:delivery:v1:");
    h.update(net_id.as_bytes());
    h.update(b"|");
    h.update(channel.as_bytes());
    h.update(b"|");
    h.update(author.as_bytes());
    h.update(b"|");
    h.update(key.as_bytes());
    hex::encode(h.finalize())
}

pub fn make_entry_id(now: DateTime<Utc>) -> String {
    let micros = now.timestamp_micros().max(0) as u64;
    let mut rand_bytes = [0u8; 4];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut rand_bytes);
    format!("{micros:020}_{}", hex::encode(rand_bytes))
}

pub fn validate_net_id(raw: &str) -> Result<(), NetworkError> {
    let trimmed = raw.trim();
    if trimmed.len() != 37
        || !trimmed.starts_with("pnet_")
        || !trimmed[5..]
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(NetworkError::NotFound);
    }
    Ok(())
}

pub fn validate_network_name(raw: &str) -> Result<String, NetworkError> {
    let clean = sanitize_untrusted_text(raw, false).trim().to_string();
    if clean.is_empty() || clean.len() > limits::MAX_NAME_BYTES {
        return Err(NetworkError::bad_request(format!(
            "name must be 1..={} UTF-8 bytes",
            limits::MAX_NAME_BYTES
        )));
    }
    Ok(clean)
}

pub fn validate_description(raw: Option<&str>) -> Result<String, NetworkError> {
    let Some(s) = raw else {
        return Ok(String::new());
    };
    let clean = sanitize_untrusted_text(s, true).trim().to_string();
    if clean.len() > limits::MAX_DESCRIPTION_BYTES {
        return Err(NetworkError::bad_request(format!(
            "description must be <= {} UTF-8 bytes",
            limits::MAX_DESCRIPTION_BYTES
        )));
    }
    Ok(clean)
}

pub fn validate_channel_slug(raw: &str) -> Result<String, NetworkError> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty()
        || s.len() > limits::MAX_CHANNEL_SLUG_BYTES
        || !s
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err(NetworkError::bad_request(format!(
            "channel slug must be 1..={} chars matching [a-z0-9_-]",
            limits::MAX_CHANNEL_SLUG_BYTES
        )));
    }
    Ok(s)
}

pub fn validate_kv_key(raw: &str) -> Result<String, NetworkError> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > limits::MAX_KV_KEY_BYTES
        || s.starts_with('/')
        || s.ends_with('/')
        || s.contains("//")
        || s.contains("..")
        || !s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
    {
        return Err(NetworkError::bad_request(format!(
            "kv key must be 1..={} ASCII chars matching [a-zA-Z0-9._:/-] without leading/trailing/double slashes or `..`",
            limits::MAX_KV_KEY_BYTES
        )));
    }
    Ok(s.to_string())
}

pub fn validate_alias(raw: Option<&str>) -> Result<Option<String>, NetworkError> {
    let Some(s) = raw else {
        return Ok(None);
    };
    let clean = sanitize_untrusted_text(s, false).trim().to_string();
    if clean.is_empty() {
        return Ok(None);
    }
    if clean.len() > limits::MAX_ALIAS_BYTES
        || !clean
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b' '))
    {
        return Err(NetworkError::bad_request(format!(
            "alias must be 1..={} ASCII chars matching [A-Za-z0-9 _-]",
            limits::MAX_ALIAS_BYTES
        )));
    }
    Ok(Some(clean))
}

pub fn validate_string_tags(
    items: &[String],
    field: &str,
    max_items: usize,
    max_len: usize,
) -> Result<Vec<String>, NetworkError> {
    if items.len() > max_items {
        return Err(NetworkError::bad_request(format!(
            "{field} supports at most {max_items} items"
        )));
    }
    let mut out = Vec::with_capacity(items.len());
    for raw in items {
        let s = sanitize_untrusted_text(raw, false)
            .trim()
            .to_ascii_lowercase();
        if s.is_empty()
            || s.len() > max_len
            || !s.bytes().all(|b| {
                b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b'_' | b'-' | b'.' | b':')
            })
        {
            return Err(NetworkError::bad_request(format!(
                "{field} items must be 1..={max_len} chars matching [a-z0-9_.:-]"
            )));
        }
        if !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(out)
}

pub fn validate_min_eigentrust(val: Option<f64>) -> Result<Option<f64>, NetworkError> {
    let Some(v) = val else {
        return Ok(None);
    };
    if !v.is_finite() || !(0.0..=1.0).contains(&v) {
        return Err(NetworkError::bad_request(
            "min_eigentrust must be a finite number in 0.0..=1.0",
        ));
    }
    Ok(Some(v))
}

pub fn validate_hex_32(raw: &str, field: &str) -> Result<String, NetworkError> {
    if raw.len() != 64 || !raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(NetworkError::bad_request(format!(
            "{field} must be 64 lowercase hex characters (32 bytes)"
        )));
    }
    Ok(raw.to_string())
}

pub fn validate_canonical_b64_exact(
    raw: &str,
    expected_bytes: usize,
    field: &str,
) -> Result<String, NetworkError> {
    if raw.is_empty()
        || raw
            .bytes()
            .any(|b| b == b':' || b == b'\n' || b == b'\r' || b.is_ascii_whitespace())
    {
        return Err(NetworkError::bad_request(format!(
            "{field} must be canonical base64 without whitespace, newlines, or `:`"
        )));
    }
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let decoded = b64
        .decode(raw)
        .map_err(|_| NetworkError::bad_request(format!("{field} must be valid standard base64")))?;
    if decoded.len() != expected_bytes {
        return Err(NetworkError::bad_request(format!(
            "{field} must decode to exactly {expected_bytes} bytes"
        )));
    }
    if b64.encode(&decoded) != raw {
        return Err(NetworkError::bad_request(format!(
            "{field} must be canonically encoded standard base64"
        )));
    }
    Ok(raw.to_string())
}

pub fn validate_reply_to(raw: Option<&str>) -> Result<Option<String>, NetworkError> {
    let Some(s) = raw else {
        return Ok(None);
    };
    if s.is_empty() {
        return Ok(None);
    }
    if s.len() > 64
        || !s
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'_'))
    {
        return Err(NetworkError::bad_request(
            "reply_to must match [0-9a-f_]{1,64}",
        ));
    }
    Ok(Some(s.to_string()))
}
