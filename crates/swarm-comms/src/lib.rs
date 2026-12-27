//! Unified N-party room, realtime fan-out, and Universal Neuralese (KV-cache)
//! communication primitives shared across `corsur/swarm-tips` (`mcp-server`,
//! `game-api-client`) and `corsur/coordination-app` (`game-api`, `combined-api`).
//!
//! Architectural invariants:
//! - Control-plane envelopes stay compact (`<= 4,096 B`) so they fit cleanly on
//!   WebSocket text frames and Firestore documents without ever hitting the `1 MiB`
//!   document limit or causing OOM on slow WebSocket consumers.
//! - Binary latent tensors (e.g. `~1.8 MB` Plato's Key 64-KV-vector packets, up to
//!   `4 MiB`) NEVER traverse WebSockets or Firestore; they move strictly via
//!   `peer_direct` (GPU cluster LAN/RDMA) or `gcs_ephemeral` (direct resumable PUT
//!   + server-side `safetensors` header & full SHA-256 verification + authenticated
//!     streaming GET).
//! - Messages mint ZERO EigenTrust edges (`agent-comms/decision.md` §3.2.2).
//! - Cold or public-board `LatentPacket` sends are structurally forbidden to
//!   prevent untrusted continuous latent prompt injection.

pub mod archive;
pub mod blob;
pub mod hub;
pub mod registry;
pub mod safetensors;
pub mod types;

#[cfg(test)]
mod matrix_tests;

pub use archive::{
    canonical_event_batch_object, canonical_neuralese_blob_object, encode_ndjson_gzip, ActorKind,
    ArchiveConfig, ArchiveError, ArchiveEvent, ArchiveEventType, ArchiveModality, ArchivePrefix,
    ArchiveSink, ArchiveSurface, ArchiveVisibility, ArchiveWriter, BlobCopyOutcome,
    DisabledArchiveSink, GcsArchiveSink, InMemoryArchiveSink, ARCHIVE_SCHEMA_VERSION,
    DEFAULT_MAX_TENSOR_ARCHIVE_BYTES_PER_DAY,
};
pub use blob::{
    encode_gcs_object_segment, BlobError, BlobHeadMeta, BlobInspection, BlobStream,
    DisabledLatentBlobStorage, GcsLatentBlobStorage, LatentBlobStorage,
};
pub use hub::{
    HubBackplane, HubDeliveryStats, HubFrame, HubReceiver, HubSender, LocalBackplane,
    NetworkEventFrame, RealtimeHub, MAX_CONNECTIONS_PER_PRINCIPAL, MAX_PRINCIPAL_NOTIFIES,
    MAX_ROOMS_PER_CONNECTION, MAX_ROOM_NOTIFIES, MAX_SEATS_PER_ROOM, MAX_TRACKED_SEAT_ROOMS,
    PEER_CHANNEL_CAPACITY,
};
pub use registry::{
    builtin_codec_registry, AlignedModelEntry, CodecRegistryEntry, PLATOS_KEY_V1_TRANSLATOR_SHA256,
    PLATOS_KEY_V2_TRANSLATOR_SHA256, WEIGHTS_RELEASE_BASE_URL, WEIGHTS_RELEASE_V2_BASE_URL,
};
pub use safetensors::{
    build_safetensors_bytes, validate_safetensors_prefix, validate_safetensors_prefix_with_options,
    SafetensorsError, SafetensorsHeaderInfo, MAX_SAFETENSORS_METADATA_BYTES,
    MAX_SAFETENSORS_METADATA_KEYS, SAFETENSORS_HEADER_MAX_BYTES,
};
pub use types::{
    canonical_dm_room_id, dtype_byte_width, intersect_shared_codecs,
    is_public_routable_peer_direct_uri, is_valid_guest_principal, sanitize_untrusted_text,
    validate_client_msg_id, validate_codec_id, validate_dtype, validate_exact_refs,
    validate_peer_direct_uri, validate_peer_direct_uri_with_options, validate_room_id,
    validate_seat_alias, validate_sha256_hex, validate_shape, validate_shape_for_dtype,
    validate_source_family, CommsModality, CommsPayload, CommsValidationError, LatentAcceptPolicy,
    LatentCapabilitiesDoc, LatentCodecSpec, LatentPacketEnvelope, LatentProvenance,
    LatentTransport, MemberRole, PublicLatentPeerView, RoomAccessGate, RoomKind, RoomMember,
    RoomMessage, RoomPolicy, DEFAULT_GAME_MAX_TEXT_BYTES, MAX_ALLOWED_PEERS,
    MAX_CLIENT_MSG_ID_BYTES, MAX_CODECS_PER_AGENT, MAX_CONTROL_ENVELOPE_BYTES,
    MAX_EXACT_REFS_BYTES, MAX_KV_SLOTS, MAX_LATENT_PACKET_BYTES, MAX_ROOM_MEMBERS,
    MAX_SEAT_ALIAS_BYTES, MAX_TEXT_BYTES, MIN_DTYPE_BYTE_WIDTH, MIN_LATENT_PACKET_BYTES,
};
