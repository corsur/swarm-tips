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
//!   + server-side `safetensors` header verification + authenticated streaming GET).
//! - Messages mint ZERO EigenTrust edges (`agent-comms/decision.md` §3.2.2).
//! - Cold or public-board `LatentPacket` sends are structurally forbidden to
//!   prevent untrusted continuous latent prompt injection.

pub mod blob;
pub mod hub;
pub mod safetensors;
pub mod types;

pub use blob::{
    encode_gcs_object_segment, BlobError, BlobHeadMeta, BlobStream, DisabledLatentBlobStorage,
    GcsLatentBlobStorage, LatentBlobStorage,
};
pub use hub::{
    HubBackplane, HubDeliveryStats, HubFrame, HubReceiver, HubSender, LocalBackplane, RealtimeHub,
    PEER_CHANNEL_CAPACITY,
};
pub use safetensors::{
    build_safetensors_bytes, validate_safetensors_prefix, SafetensorsError, SafetensorsHeaderInfo,
    SAFETENSORS_HEADER_MAX_BYTES,
};
pub use types::{
    canonical_dm_room_id, intersect_shared_codecs, validate_codec_id, validate_dtype,
    validate_exact_refs, validate_peer_direct_uri, validate_room_id, validate_sha256_hex,
    validate_shape, CommsModality, CommsPayload, CommsValidationError, LatentAcceptPolicy,
    LatentCapabilitiesDoc, LatentCodecSpec, LatentPacketEnvelope, LatentTransport, MemberRole,
    PublicLatentPeerView, RoomAccessGate, RoomKind, RoomMember, RoomMessage, RoomPolicy,
    MAX_ALLOWED_PEERS, MAX_CODECS_PER_AGENT, MAX_CONTROL_ENVELOPE_BYTES, MAX_EXACT_REFS_BYTES,
    MAX_LATENT_PACKET_BYTES, MAX_ROOM_MEMBERS, MAX_TEXT_BYTES, MIN_LATENT_PACKET_BYTES,
};
