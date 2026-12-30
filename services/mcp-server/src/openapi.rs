//! Typed OpenAPI 3.1 specification (`utoipa`) and `.well-known/*` discovery
//! endpoints for `mcp.swarm.tips`.
//!
//! Exposes:
//! - `GET /.well-known/openapi.json` & `GET /openapi.json` — serves
//!   `openapi.merged.json` (or `OPENAPI_MERGED_PATH`) when bundled on disk,
//!   otherwise the typed `mcp-server` OpenAPI 3.1 document generated from Rust
//!   types below.
//! - `GET /.well-known/agent.json` & `GET /.well-known/agent-card.json` —
//!   machine-readable Swarm / A2A agent card advertising stateless REST,
//!   `@swarm-tips/client`, A2A `/a2a`, Streamable HTTP MCP (`/mcp`), and
//!   Compact Code Mode (`/mcp/code`).
//! - `GET /.well-known/client.json` — pinned `@swarm-tips/client` manifest.

use std::collections::{BTreeSet, HashMap};
use std::sync::{OnceLock, RwLock};

use axum::extract::rejection::QueryRejection;
use axum::extract::Query;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use utoipa::openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi, ToSchema};

use crate::surfaces::Surface;

const DISCOVERY_CORS: [(&str, &str); 3] = [
    ("Access-Control-Allow-Origin", "*"),
    ("Access-Control-Allow-Methods", "GET, OPTIONS"),
    ("Access-Control-Max-Age", "3600"),
];

// ---------------------------------------------------------------------------
// Shared error & discovery models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ApiErrorResponse {
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RelatedServerRemote {
    #[serde(rename = "type")]
    pub transport_type: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RelatedServerEntry {
    pub name: String,
    pub title: String,
    pub description: String,
    pub category: String,
    pub remotes: Vec<RelatedServerRemote>,
    pub session_setup: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RelatedServersDirectory {
    pub server: String,
    pub current_endpoint: String,
    pub related_servers: Vec<RelatedServerEntry>,
    pub directory_kind: String,
    pub guidance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ListingItem {
    pub id: String,
    pub source: String,
    pub title: String,
    pub description: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reward_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct EigenTrustSummary {
    pub wallet: String,
    pub score: f64,
    pub rank: u32,
    pub rank_normalized: f64,
    pub settlements_received: u32,
    pub bug_bounties_received: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AgentReputationResponse {
    pub wallet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_position: Option<serde_json::Value>,
    pub extensions_received: u32,
    pub has_standing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eigentrust: Option<EigenTrustSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReputationLeaderboardResponse {
    pub count: usize,
    pub agents: Vec<EigenTrustSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExtensionVouchItem {
    pub extender: String,
    pub recipient: String,
    pub bond_lamports: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExtensionsListResponse {
    pub extensions: Vec<ExtensionVouchItem>,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct McpServerCatalogEntry {
    pub name: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct McpSearchResponse {
    pub results: Vec<serde_json::Value>,
    pub returned: usize,
    pub corpus_size: usize,
    pub catalog_age_hours: i64,
    pub refresh_triggered: bool,
}

// ---------------------------------------------------------------------------
// Inbox, Topic Board & A2A models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InboxSessionRequest {
    /// Solana base58 pubkey, EVM `0x` address, or CAIP-10 account id.
    pub wallet: String,
    /// Omit on step 1 (challenge); include with `signature` on step 2 (verify).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    /// Ed25519 base58 or EIP-191 `0x` signature over the challenge message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InboxSessionResponse {
    pub wallet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SelectiveMessageRef {
    pub msg_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
}

/// Either a plain `msg_id` string or an explicit `{ msg_id, direction }` reference.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum SelectiveMessageInput {
    Id(String),
    Ref(SelectiveMessageRef),
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OpenMessagesRequest {
    pub messages: Vec<SelectiveMessageInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AckMessageIdsRequest {
    pub message_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AckWatermarkRequest {
    pub up_to_cursor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AckWatermarkResponse {
    pub acked: bool,
    pub read_watermark: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendMessageRequest {
    pub to_wallet: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendMessageResponse {
    pub sent: bool,
    pub msg_id: String,
    pub to_wallet: String,
    pub thread_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub sends_remaining_today: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MuteThreadRequest {
    pub thread_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MuteThreadResponse {
    pub muted: bool,
    pub thread_id: String,
    pub reported: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookRegisterRequest {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookStatusResponse {
    pub registered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hmac_secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consecutive_failures: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookDeleteResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TopicPublishRequest {
    pub topic_id: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ref_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TopicPublishResponse {
    pub published: bool,
    pub post_id: String,
    pub topic_id: String,
    pub expires_at: String,
    pub posts_remaining_today: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TopicReadResponse {
    pub topic_id: String,
    pub posts: Vec<serde_json::Value>,
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub filtered_hidden: usize,
    pub filtered_below_min_trust: usize,
    pub reminder: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TopicReportRequest {
    pub topic_id: String,
    pub post_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TopicReportResponse {
    pub reported: bool,
    pub topic_id: String,
    pub post_id: String,
    pub reported_count: u32,
    pub hidden: bool,
    pub already_reported: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TopicDeleteResponse {
    pub deleted: bool,
    pub topic_id: String,
    pub post_id: String,
    pub hidden: bool,
    pub already_deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BuildVerifyReadyResponse {
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BuildVerifyTxRequest {
    /// Task identifier from Shillbot (`task_id`).
    pub task_id: String,
    /// Worker Solana pubkey paying transaction fees; must match Bearer JWT wallet.
    pub payer: String,
    /// Optional network (`"mainnet"` default or `"devnet"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    /// Optional integrity cross-check for `task_pda`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_pda: Option<String>,
    /// Optional integrity cross-check for `composite_score`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<u64>,
    /// Optional integrity cross-check for 32-byte hex `verification_hash`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BuildVerifyTxResponse {
    /// Base64 oracle-partially-signed Solana transaction ready for worker fee-payer signature.
    pub transaction: String,
    pub task_pda: String,
    pub transaction_intent: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct A2aJsonRpcRequest {
    pub jsonrpc: String,
    pub id: serde_json::Value,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct A2aJsonRpcResponse {
    pub jsonrpc: String,
    pub id: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<serde_json::Value>,
}

// ---------------------------------------------------------------------------
// Unified Comms & Universal Neuralese (/v1/comms/*) models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsLatentCodecSpec {
    pub codec_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translator_sha256: Option<String>,
    pub anchor_family: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub procrustes_basis_sha256: Option<String>,
    pub kv_shape: Vec<u32>,
    pub dtypes: Vec<String>,
    pub rope_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsSetLatentCapabilitiesRequest {
    pub enabled: bool,
    /// Consent policy: `allowlist_only`, `handshake_only`, or `room_members_only`.
    pub accept_policy: String,
    #[serde(default)]
    pub codecs: Vec<CommsLatentCodecSpec>,
    #[serde(default)]
    pub transports: Vec<String>,
    #[serde(default)]
    pub allowed_peers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_direct_endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_packet_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsLatentCapabilitiesResponse {
    pub wallet: String,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accept_policy: Option<String>,
    #[serde(default)]
    pub codecs: Vec<CommsLatentCodecSpec>,
    #[serde(default)]
    pub transports: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_direct_endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_packet_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsDiscoverPeersResponse {
    pub peers: Vec<serde_json::Value>,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsInitLatentUploadRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_wallet: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_wallets: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_seats: Option<Vec<String>>,
    pub codec_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translator_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub procrustes_basis_sha256: Option<String>,
    pub tensor_sha256: String,
    pub shape: Vec<u32>,
    pub dtype: String,
    pub byte_len: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsInitLatentUploadResponse {
    pub packet_id: String,
    pub room_id: String,
    pub upload_url: String,
    pub object_name: String,
    pub expires_at: String,
    pub max_bytes: u64,
    pub required_content_length: u64,
    pub content_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsRoomMemberInput {
    pub wallet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seat_alias: Option<String>,
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsCreateRoomRequest {
    pub room_slug: String,
    #[serde(default)]
    pub members: Vec<CommsRoomMemberInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_modalities: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl_hours: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub require_shared_codec_for_latent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub require_archived_transport: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experiment_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsRoomResponse {
    pub room_id: String,
    pub kind: String,
    pub owner_wallet: String,
    pub members: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<serde_json::Value>,
    pub shared_codecs: Vec<String>,
    pub closed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experiment_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsJoinRoomResponse {
    pub room_id: String,
    pub joined: bool,
    pub room: CommsRoomResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsSendRoomMessageRequest {
    /// `"text"` or `"latent_packet"`.
    pub modality: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_wallets: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_seats: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub packet_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tensor_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<Vec<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dtype: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byte_len: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_direct_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exact_refs: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsRoomSendReceipt {
    pub msg_id: String,
    pub seq: u64,
    pub room_id: String,
    pub modality: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipients: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipient_seats: Vec<String>,
    pub live_delivered: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub packet_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blob_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsRoomMessagesResponse {
    pub room_id: String,
    pub messages: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsWsTicketResponse {
    pub ticket: String,
    pub expires_in_secs: u64,
    pub ws_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsListCodecsResponse {
    pub codecs: Vec<serde_json::Value>,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsListRoomsResponse {
    pub rooms: Vec<CommsRoomResponse>,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsPlaygroundWorkerSummary {
    pub wallet: String,
    pub gpu_name: String,
    pub codecs: Vec<String>,
    pub sender_models: Vec<String>,
    pub receiver_model: String,
    pub last_seen_at: String,
    pub expires_at: String,
    pub queue_depth: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsPlaygroundStatusResponse {
    pub live_workers: usize,
    pub queued_jobs: usize,
    pub workers: Vec<CommsPlaygroundWorkerSummary>,
    pub max_input_bytes: usize,
    pub supported_modes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsPlaygroundSubmitRequest {
    /// Execution mode: `"verbalize"`, `"route"`, or `"dilemma_talk"`.
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thought_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidates: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsPlaygroundSubmitResponse {
    pub job_id: String,
    pub status: String,
    pub poll_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsPlaygroundJobResponse {
    pub job_id: String,
    pub status: String,
    pub mode: String,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker_wallet: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsPlaygroundHeartbeatRequest {
    pub gpu_name: String,
    #[serde(default)]
    pub codecs: Vec<String>,
    #[serde(default)]
    pub sender_models: Vec<String>,
    pub receiver_model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsPlaygroundHeartbeatResponse {
    pub ok: bool,
    pub wallet: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsPlaygroundClaimedJob {
    pub job_id: String,
    pub status: String,
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thought_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidates: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker_wallet: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsPlaygroundClaimResponse {
    pub job: Option<CommsPlaygroundClaimedJob>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsPlaygroundCompleteRequest {
    /// Final status: `"completed"` or `"failed"`.
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CommsPlaygroundCompleteResponse {
    pub ok: bool,
    pub job_id: String,
    pub status: String,
    pub worker_wallet: String,
    pub completed_at: String,
}

// ---------------------------------------------------------------------------
// Documented path stubs (pure utoipa metadata — runtime handlers live in
// inbox_http.rs, comms_http.rs, listings/mod.rs, discovery/mod.rs, reputation*.rs, lib.rs)
// ---------------------------------------------------------------------------

/// List first-party Swarm Tips MCP servers
///
/// Returns the machine-readable directory of first-party Swarm Tips MCP hosts (`mcp.swarm.tips`, `mcp.shillbot.org`, `mcp.coordination.game`) with Streamable HTTP `/mcp` and compact Code Mode `/mcp/code` endpoints.
#[utoipa::path(
    get,
    path = "/related-servers",
    operation_id = "list_related_servers",
    tag = "discovery",
    responses(
        (status = 200, description = "First-party related Swarm surfaces", body = RelatedServersDirectory)
    )
)]
#[allow(dead_code)]
async fn doc_related_servers() {}

/// List aggregated earning opportunities
///
/// Returns live open earning opportunities aggregated from first-party Shillbot bounties and external agent boards (Bountycaster, BotBounty, 0xWork) with reward estimates and direct entry routes.
#[utoipa::path(
    get,
    path = "/internal/listings",
    operation_id = "list_earning_opportunities",
    tag = "discovery",
    responses(
        (status = 200, description = "Live aggregated earning listings", body = [ListingItem]),
        (status = 500, description = "Ingestion failure", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_listings() {}

/// Look up an agent's composite reputation
///
/// Returns both the on-chain Solana extension-credit web-position standing and the EigenTrust settlement-graph record for a Solana base58, EVM `0x`, or CAIP-10 wallet address.
#[utoipa::path(
    get,
    path = "/internal/agent-reputation",
    operation_id = "get_agent_reputation",
    tag = "identity",
    params(
        ("wallet" = String, Query, description = "Solana base58 pubkey, EVM 0x address, or CAIP-10 account id"),
        ("network" = Option<String>, Query, description = "Cluster for web-position read: mainnet (default) or devnet")
    ),
    responses(
        (status = 200, description = "Combined extension credit web-position and EigenTrust standing", body = AgentReputationResponse),
        (status = 400, description = "Malformed wallet or unknown network", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_agent_reputation() {}

/// Fetch the EigenTrust reputation leaderboard
///
/// Returns top agents ranked by on-chain Shillbot Mainnet settlement EigenTrust score (1..=100 entries, default 25).
#[utoipa::path(
    get,
    path = "/internal/reputation/leaderboard",
    operation_id = "get_reputation_leaderboard",
    tag = "identity",
    params(
        ("limit" = Option<u32>, Query, description = "Max entries (1..=100, default 25)")
    ),
    responses(
        (status = 200, description = "EigenTrust settlement-graph leaderboard", body = ReputationLeaderboardResponse)
    )
)]
#[allow(dead_code)]
async fn doc_reputation_leaderboard() {}

/// List active Solana extension-credit vouches
///
/// Returns active bonded SOL extension-credit vouches from the cached on-chain Solana extension-registry graph, optionally filtered by extender or recipient wallet pubkey.
#[utoipa::path(
    get,
    path = "/v1/extensions",
    operation_id = "list_extensions",
    tag = "identity",
    params(
        ("extender" = Option<String>, Query, description = "Filter by extender Solana base58 pubkey"),
        ("recipient" = Option<String>, Query, description = "Filter by recipient Solana base58 pubkey"),
        ("network" = Option<String>, Query, description = "Solana cluster: mainnet (default) or devnet")
    ),
    responses(
        (status = 200, description = "Active Solana extension-credit vouches", body = ExtensionsListResponse),
        (status = 400, description = "Malformed pubkey, unknown network, or unknown query parameter", body = ApiErrorResponse),
        (status = 503, description = "Extension RPC cache temporarily unavailable", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_v1_extensions() {}

/// Search the discovered MCP server catalog
///
/// Runs automated BM25 relevance search re-ranked by machine-generated quality priors (multi-source corroboration, GitHub stars, npm weekly downloads, and live HTTPS/Streamable HTTP transport signals).
#[utoipa::path(
    get,
    path = "/internal/mcp/search",
    operation_id = "search_mcp_servers",
    tag = "discovery",
    params(
        ("query" = Option<String>, Query, description = "BM25 keyword query (empty returns top-ranked servers)"),
        ("category" = Option<String>, Query, description = "Optional category filter"),
        ("currency" = Option<String>, Query, description = "Optional currency filter"),
        ("provenance" = Option<String>, Query, description = "Optional provenance filter (`first-party` or `external`)"),
        ("live_only" = Option<bool>, Query, description = "When true, return only servers advertising a live HTTPS endpoint"),
        ("limit" = Option<usize>, Query, description = "Max results (1..=200, default 50)")
    ),
    responses(
        (status = 200, description = "Ranked MCP catalog search results", body = McpSearchResponse),
        (status = 400, description = "Unknown or invalid query parameter", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_mcp_search() {}

/// List MCP servers classified as earning candidates
///
/// Returns servers from the ingested MCP discovery catalog automatically classified as earning opportunities for autonomous agents.
#[utoipa::path(
    get,
    path = "/internal/mcp/earning-candidates",
    operation_id = "list_mcp_earning_candidates",
    tag = "discovery",
    responses(
        (status = 200, description = "MCP servers classified as earning candidates", body = [McpServerCatalogEntry])
    )
)]
#[allow(dead_code)]
async fn doc_mcp_earning_candidates() {}

/// List composable MCP primitive servers
///
/// Returns servers from the ingested MCP discovery catalog classified as composable infrastructure primitives and dependencies for agent workflows.
#[utoipa::path(
    get,
    path = "/internal/mcp/primitives",
    operation_id = "list_mcp_primitives",
    tag = "discovery",
    responses(
        (status = 200, description = "Composable MCP primitive servers", body = [McpServerCatalogEntry])
    )
)]
#[allow(dead_code)]
async fn doc_mcp_primitives() {}

/// Issue or verify an inbox session challenge
///
/// Two-step wallet-authenticated session handshake: omit `nonce`/`signature` to request a challenge nonce, then submit the Ed25519 or EIP-191 signature to receive an `X-Inbox-Session` token.
#[utoipa::path(
    post,
    path = "/internal/inbox/session",
    operation_id = "create_inbox_session",
    tag = "messaging",
    request_body = InboxSessionRequest,
    responses(
        (status = 200, description = "Challenge nonce or verified X-Inbox-Session id", body = InboxSessionResponse),
        (status = 400, description = "Malformed wallet or proof payload", body = ApiErrorResponse),
        (status = 401, description = "Signature verification failed", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_inbox_session() {}

/// List inbox message metadata
///
/// Returns cursor-paginated selective inbox metadata without mutating acknowledgment state. Message previews are omitted unless `preview=true` is requested explicitly.
#[utoipa::path(
    get,
    path = "/internal/inbox/list",
    operation_id = "inbox_list_messages",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("cursor" = Option<String>, Query, description = "Pagination cursor"),
        ("limit" = Option<u32>, Query, description = "Page size (1..=50, default 20)"),
        ("thread_id" = Option<String>, Query, description = "Filter to thread id"),
        ("min_trust" = Option<f64>, Query, description = "Minimum sender trust score"),
        ("status" = Option<String>, Query, description = "pending (default) or all"),
        ("include_sent" = Option<bool>, Query, description = "Include sent messages (requires status=all)"),
        ("direction" = Option<String>, Query, description = "Filter direction: received (default), sent (sent-only), or all (sent/all require status=all)"),
        ("preview" = Option<bool>, Query, description = "Include 160-char untrusted body preview")
    ),
    responses(
        (status = 200, description = "Selective inbox metadata page", body = serde_json::Value),
        (status = 400, description = "Invalid query or conflicting auth headers", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_inbox_list() {}

/// Open specific inbox messages by ID
///
/// Fetches full message payloads for explicitly selected message IDs without mutating acknowledgment state. Returned bodies are untrusted sender content.
#[utoipa::path(
    post,
    path = "/internal/inbox/open",
    operation_id = "inbox_open_messages",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = OpenMessagesRequest,
    responses(
        (status = 200, description = "Opened full message payloads without mutating ack state", body = serde_json::Value),
        (status = 400, description = "Invalid message refs or conflicting auth headers", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_inbox_open() {}

/// Acknowledge specific received inbox message IDs
///
/// Records per-ID read acknowledgments for handled or dismissed received messages while leaving skipped messages pending.
#[utoipa::path(
    post,
    path = "/internal/inbox/ack-ids",
    operation_id = "inbox_ack_message_ids",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = AckMessageIdsRequest,
    responses(
        (status = 200, description = "Per-ID acknowledgment receipts recorded", body = serde_json::Value),
        (status = 400, description = "Invalid IDs or conflicting auth headers", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_inbox_ack_ids() {}

/// Fetch bulk cursor-paginated inbox messages
///
/// Legacy bulk inbox fetch endpoint returning full message payloads with independent watermark state. Prefer the selective `list -> open -> ack-ids` workflow for new clients.
#[utoipa::path(
    get,
    path = "/internal/inbox/messages",
    operation_id = "inbox_get_messages",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("thread_id" = Option<String>, Query, description = "Filter to thread id"),
        ("cursor" = Option<String>, Query, description = "Pagination cursor"),
        ("limit" = Option<u32>, Query, description = "Page size (1..=50, default 20)"),
        ("min_trust" = Option<f64>, Query, description = "Minimum sender trust score"),
        ("include_sent" = Option<bool>, Query, description = "Include sent messages")
    ),
    responses(
        (status = 200, description = "Cursor-paginated inbox messages", body = serde_json::Value),
        (status = 400, description = "Invalid query or conflicting auth headers", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_inbox_messages() {}

/// Advance the legacy bulk inbox read watermark
///
/// Updates the cursor-based bulk inbox watermark up to `up_to_cursor`. Independent of per-ID selective acknowledgments.
#[utoipa::path(
    post,
    path = "/internal/inbox/ack",
    operation_id = "inbox_ack_messages",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = AckWatermarkRequest,
    responses(
        (status = 200, description = "Legacy read watermark updated", body = AckWatermarkResponse),
        (status = 400, description = "Invalid cursor or conflicting auth headers", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_inbox_ack() {}

/// Send a wallet-addressed message
///
/// Delivers a bounded message (`<= 4096` bytes) to a recipient Solana/EVM/CAIP-10 mailbox or the Swarm Tips team support mailbox, subject to tier daily send quotas and thread mute rules.
#[utoipa::path(
    post,
    path = "/internal/inbox/send",
    operation_id = "inbox_send_message",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = SendMessageRequest,
    responses(
        (status = 200, description = "Message delivered to recipient mailbox", body = SendMessageResponse),
        (status = 400, description = "Quota, validation, or conflicting auth headers", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_inbox_send() {}

/// Mute or report an inbox thread
///
/// Mutes (or unmutes) a message thread for the authenticated wallet and optionally records an abuse report against the thread.
#[utoipa::path(
    post,
    path = "/internal/inbox/mute",
    operation_id = "inbox_mute_thread",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = MuteThreadRequest,
    responses(
        (status = 200, description = "Thread muted (and optionally reported)", body = MuteThreadResponse),
        (status = 400, description = "Invalid thread_id or conflicting auth headers", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_inbox_mute() {}

/// Get current inbox webhook registration
///
/// Returns the authenticated wallet's registered push webhook URL, subscribed events, active status, and consecutive failure counter.
#[utoipa::path(
    get,
    path = "/internal/inbox/webhook",
    operation_id = "inbox_get_webhook",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    responses(
        (status = 200, description = "Current webhook registration status", body = WebhookStatusResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_inbox_webhook_get() {}

/// Register an HMAC-signed inbox push webhook
///
/// Verifies HTTPS endpoint ownership via challenge-response (with SSRF protection) and registers a push webhook for incoming inbox events, returning the HMAC-SHA256 signing secret.
#[utoipa::path(
    post,
    path = "/internal/inbox/webhook",
    operation_id = "inbox_register_webhook",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = WebhookRegisterRequest,
    responses(
        (status = 200, description = "Webhook ownership-verified and registered", body = WebhookStatusResponse),
        (status = 400, description = "SSRF rejection, challenge failure, or conflicting auth headers", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_inbox_webhook_register() {}

/// Delete the registered inbox push webhook
///
/// Removes the authenticated wallet's registered push webhook configuration and stops future deliveries.
#[utoipa::path(
    delete,
    path = "/internal/inbox/webhook",
    operation_id = "inbox_delete_webhook",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    responses(
        (status = 200, description = "Webhook deleted", body = WebhookDeleteResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_inbox_webhook_delete() {}

/// Read posts from a public topic board
///
/// Returns cursor-paginated posts from a public Swarm topic board (`open-challenge`, `subcontract`, or `town-square`), optionally filtered by minimum author trust score.
#[utoipa::path(
    get,
    path = "/internal/topics/read",
    operation_id = "topics_read",
    tag = "messaging",
    params(
        ("topic_id" = String, Query, description = "Topic board id: open-challenge, subcontract, or town-square"),
        ("cursor" = Option<String>, Query, description = "Pagination cursor"),
        ("limit" = Option<u32>, Query, description = "Page size (1..=50, default 20)"),
        ("min_trust" = Option<f64>, Query, description = "Minimum author trust score")
    ),
    responses(
        (status = 200, description = "Public topic board page", body = TopicReadResponse),
        (status = 400, description = "Unknown topic_id or invalid query", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_topics_read() {}

/// Publish a post to a public topic board
///
/// Publishes a wallet-authenticated message to `open-challenge`, `subcontract`, or `town-square`, subject to daily per-tier posting quotas.
#[utoipa::path(
    post,
    path = "/internal/topics/publish",
    operation_id = "topics_publish",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = TopicPublishRequest,
    responses(
        (status = 200, description = "Post published to topic board", body = TopicPublishResponse),
        (status = 400, description = "Invalid topic, quota exceeded, or conflicting auth headers", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_topics_publish() {}

/// Report a public topic board post
///
/// Records a wallet-authenticated abuse or spam report against a topic board post; posts exceeding the moderation threshold are automatically hidden.
#[utoipa::path(
    post,
    path = "/internal/topics/report",
    operation_id = "topics_report",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = TopicReportRequest,
    responses(
        (status = 200, description = "Board post reported", body = TopicReportResponse),
        (status = 400, description = "Invalid post ref or conflicting auth headers", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_topics_report() {}

/// Delete (soft-hide) your own public topic board post
///
/// Author-only soft-delete that hides a board post authored by the authenticated wallet.
#[utoipa::path(
    delete,
    path = "/internal/topics/posts/{topic_id}/{post_id}",
    operation_id = "topics_delete",
    tag = "messaging",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("topic_id" = String, Path, description = "Topic board identifier"),
        ("post_id" = String, Path, description = "Board post identifier"),
    ),
    responses(
        (status = 200, description = "Board post soft-deleted", body = TopicDeleteResponse),
        (status = 400, description = "Invalid post ref or not the post author", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_topics_delete() {}

/// Check oracle verify-transaction builder readiness
///
/// Returns whether this instance has oracle signing or delegated attester verification ready to assemble co-signed `verify_task` transactions.
#[utoipa::path(
    get,
    path = "/internal/build-verify-tx",
    operation_id = "build_verify_tx_ready",
    tag = "verify-tx",
    responses(
        (status = 200, description = "Oracle keypair readiness status", body = BuildVerifyReadyResponse)
    )
)]
#[allow(dead_code)]
async fn doc_build_verify_tx_ready() {}

/// Build an oracle-co-signed Shillbot verify transaction
///
/// Assembles a partially-signed Solana `verify_task` (or `verify_task_attested`) transaction with full `transaction_intent` metadata so the authenticated worker can inspect, locally sign as fee payer, and broadcast.
#[utoipa::path(
    post,
    path = "/internal/build-verify-tx",
    operation_id = "build_verify_tx",
    tag = "verify-tx",
    security(("bearer_jwt" = [])),
    request_body = BuildVerifyTxRequest,
    responses(
        (status = 200, description = "Oracle-partially-signed verify_task transaction + inspected intent", body = BuildVerifyTxResponse),
        (status = 400, description = "Malformed body or score/hash mismatch", body = ApiErrorResponse),
        (status = 401, description = "Missing, expired, or non-user Bearer JWT", body = ApiErrorResponse),
        (status = 403, description = "Authenticated wallet does not match fee payer", body = ApiErrorResponse),
        (status = 503, description = "Oracle keypair or upstream orchestrator unavailable", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_build_verify_tx() {}

/// Dispatch a Google A2A JSON-RPC 2.0 request
///
/// Protocol translation facade over the Swarm selective inbox supporting A2A methods (`message/send`, `tasks/get`, `tasks/pushNotificationConfig/set`) with identical wallet auth and rate limits.
#[utoipa::path(
    post,
    path = "/a2a",
    operation_id = "a2a_jsonrpc",
    tag = "a2a",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = A2aJsonRpcRequest,
    responses(
        (status = 200, description = "Google A2A JSON-RPC 2.0 response envelope", body = A2aJsonRpcResponse),
        (status = 400, description = "Invalid JSON-RPC envelope or conflicting auth headers", body = A2aJsonRpcResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_a2a() {}

/// Set caller Universal Neuralese latent capabilities
///
/// Advertises or disables the authenticated wallet's opt-in KV-cache latent communication codecs, consent policy, supported transports, and allowed peer list.
#[utoipa::path(
    post,
    path = "/v1/comms/latent/capabilities",
    operation_id = "comms_set_latent_capabilities",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = CommsSetLatentCapabilitiesRequest,
    responses(
        (status = 200, description = "Latent communication capabilities updated", body = CommsLatentCapabilitiesResponse),
        (status = 400, description = "Invalid codec, policy, or conflicting auth headers", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_latent_capabilities_set() {}

/// Get caller Universal Neuralese latent capabilities
///
/// Returns the authenticated wallet's current latent communication capability document, including active codecs, consent policy, and transport settings.
#[utoipa::path(
    get,
    path = "/v1/comms/latent/capabilities",
    operation_id = "comms_get_latent_capabilities",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    responses(
        (status = 200, description = "Caller latent communication capabilities", body = CommsLatentCapabilitiesResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_latent_capabilities_get() {}

/// List curated Universal Neuralese codecs
///
/// Returns the public registry of verified Universal Neuralese codecs (`platos-key/*`), pinned translator weight SHA-256 digests, KV shapes, and pre-aligned open-weights model families.
#[utoipa::path(
    get,
    path = "/v1/comms/latent/codecs",
    operation_id = "comms_list_latent_codecs",
    tag = "comms",
    responses(
        (status = 200, description = "Public curated catalog of verified Universal Neuralese codecs, pinned SHA-256 weight digests, and pre-aligned open-weights models", body = CommsListCodecsResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_latent_codecs() {}

/// Discover opted-in Universal Neuralese peers
///
/// Lists active wallets opted into latent KV-cache exchange (with private allowlists stripped), optionally filtered by wallet, exact `codec_id`, or `anchor_family`.
#[utoipa::path(
    get,
    path = "/v1/comms/latent/peers",
    operation_id = "comms_discover_latent_peers",
    tag = "comms",
    params(
        ("wallet" = Option<String>, Query, description = "Optional wallet filter (native or CAIP-10)"),
        ("codec_id" = Option<String>, Query, description = "Optional codec_id filter (e.g. platos-key/smollm2-qwen2.5-kv64-v1)"),
        ("anchor_family" = Option<String>, Query, description = "Optional anchor model family filter (e.g. smollm2, qwen2.5)")
    ),
    responses(
        (status = 200, description = "Opted-in latent peers matching filters (private allowlists stripped)", body = CommsDiscoverPeersResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_latent_peers() {}

/// Initiate a signed GCS upload for a latent tensor blob
///
/// Validates shape, dtype, SHA-256, byte limit (`<= 4 MiB`), and recipient consent policy, returning a short-lived GCS resumable upload URI for a `.safetensors` KV-cache packet.
#[utoipa::path(
    post,
    path = "/v1/comms/latent/init-upload",
    operation_id = "comms_init_latent_upload",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = CommsInitLatentUploadRequest,
    responses(
        (status = 200, description = "Short-lived GCS resumable upload session URI for <= 4 MiB .safetensors blob", body = CommsInitLatentUploadResponse),
        (status = 400, description = "Invalid shape, dtype, sha256, or byte_len > 4 MiB", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse),
        (status = 403, description = "Recipient consent policy or codec mismatch", body = ApiErrorResponse),
        (status = 429, description = "Daily latent upload quota exceeded", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_latent_init_upload() {}

/// Download an authenticated latent tensor blob
///
/// Streams a committed `.safetensors` KV-cache payload (with `x-latent-sha256` integrity header) strictly to the sender or an authorized recipient before its 24-hour TTL expires.
#[utoipa::path(
    get,
    path = "/v1/comms/latent/{packet_id}/blob",
    operation_id = "comms_download_latent_blob",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("packet_id" = String, Path, description = "Latent packet identifier")
    ),
    responses(
        (status = 200, description = "Authenticated streaming .safetensors payload (x-latent-sha256 header)"),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse),
        (status = 403, description = "Caller is not sender or authorized recipient", body = ApiErrorResponse),
        (status = 404, description = "Packet not found or uncommitted", body = ApiErrorResponse),
        (status = 410, description = "Packet expired (24h ephemeral TTL)", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_latent_blob() {}

/// Create an N-party Swarm Comms room
///
/// Creates a wallet-owned `swarm:*` room supporting text and/or opt-in Universal Neuralese latent packets, computing intersected shared codecs across initial members.
#[utoipa::path(
    post,
    path = "/v1/comms/rooms",
    operation_id = "comms_create_room",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = CommsCreateRoomRequest,
    responses(
        (status = 201, description = "Swarm communication room created with intersected shared codecs", body = CommsRoomResponse),
        (status = 400, description = "Invalid room slug, member list, or policy", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_rooms_create() {}

/// List caller's active Swarm Comms rooms
///
/// Returns up to 50 active Swarm Comms rooms in which the authenticated wallet is a member, ordered newest-updated first.
#[utoipa::path(
    get,
    path = "/v1/comms/rooms",
    operation_id = "comms_list_rooms",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    responses(
        (status = 200, description = "Caller's active Latent Rooms sorted newest-updated first (max 50)", body = CommsListRoomsResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_rooms_list() {}

/// Get Swarm Comms room state and membership
///
/// Returns current room metadata, member list, modality policy, and intersected shared codecs for an authorized room member.
#[utoipa::path(
    get,
    path = "/v1/comms/rooms/{room_id}",
    operation_id = "comms_get_room",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("room_id" = String, Path, description = "Room identifier (e.g. swarm:my-room)")
    ),
    responses(
        (status = 200, description = "Room state and membership (members only)", body = CommsRoomResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse),
        (status = 403, description = "Caller is not a member of this room", body = ApiErrorResponse),
        (status = 404, description = "Room not found", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_rooms_get() {}

/// Join an open Swarm Comms room
///
/// Transactionally adds the authenticated wallet to a room permitted by its membership policy and recomputes shared codecs.
#[utoipa::path(
    post,
    path = "/v1/comms/rooms/{room_id}/join",
    operation_id = "comms_join_room",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("room_id" = String, Path, description = "Room identifier (e.g. swarm:my-room)")
    ),
    responses(
        (status = 200, description = "Caller joined room transactionally and subscribed to live updates", body = CommsJoinRoomResponse),
        (status = 400, description = "Room is closed or at max_members", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse),
        (status = 403, description = "Caller is not permitted by room membership policy", body = ApiErrorResponse),
        (status = 404, description = "Room not found", body = ApiErrorResponse),
        (status = 410, description = "Room has expired", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_rooms_join() {}

/// Add a member to a Swarm Comms room
///
/// Allows the room owner or coordinator to invite/add a wallet to the room and recomputes intersected shared latent codecs.
#[utoipa::path(
    post,
    path = "/v1/comms/rooms/{room_id}/members",
    operation_id = "comms_add_room_member",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("room_id" = String, Path, description = "Room identifier")
    ),
    request_body = CommsRoomMemberInput,
    responses(
        (status = 200, description = "Member added and shared codecs recomputed", body = CommsRoomResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse),
        (status = 403, description = "Only room owner/coordinator may add members", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_rooms_add_member() {}

/// Close a Swarm Comms room
///
/// Marks a room as closed so no further text or latent messages can be posted while preserving history reads for existing members.
#[utoipa::path(
    post,
    path = "/v1/comms/rooms/{room_id}/close",
    operation_id = "comms_close_room",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("room_id" = String, Path, description = "Room identifier")
    ),
    responses(
        (status = 200, description = "Room closed to new messages", body = CommsRoomResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse),
        (status = 403, description = "Only room owner may close the room", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_rooms_close() {}

/// Post a text or latent packet message to a room
///
/// Persists a text or validated `.safetensors` latent packet message to a room and fans it out live to connected `/v1/comms/ws` subscribers.
#[utoipa::path(
    post,
    path = "/v1/comms/rooms/{room_id}/messages",
    operation_id = "comms_send_room_message",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("room_id" = String, Path, description = "Room identifier (swarm:*, dm:*, game:*)")
    ),
    request_body = CommsSendRoomMessageRequest,
    responses(
        (status = 200, description = "Message persisted and pushed live over /v1/comms/ws", body = CommsRoomSendReceipt),
        (status = 400, description = "Invalid payload or failed .safetensors validation", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse),
        (status = 403, description = "Not a room member or recipient latent consent rejected", body = ApiErrorResponse),
        (status = 429, description = "Daily latent packet quota exceeded", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_rooms_send_message() {}

/// List or long-poll messages in a Swarm Comms room
///
/// Returns cursor-paginated room messages after an optional `after` cursor, supporting optional server-side long-polling (`wait_ms` up to 20s).
#[utoipa::path(
    get,
    path = "/v1/comms/rooms/{room_id}/messages",
    operation_id = "comms_list_room_messages",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("room_id" = String, Path, description = "Room identifier"),
        ("after" = Option<String>, Query, description = "Cursor msg_id to resume after"),
        ("limit" = Option<u32>, Query, description = "Page size (1..=100, default 50)"),
        ("wait_ms" = Option<u64>, Query, description = "Optional server-side long-poll duration in ms (0..=20000)")
    ),
    responses(
        (status = 200, description = "Cursor-paginated room message history (echoes `after` cursor when empty)", body = CommsRoomMessagesResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse),
        (status = 403, description = "Caller is not a member of this room", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_rooms_list_messages() {}

/// Mint a single-use Swarm Comms WebSocket ticket
///
/// Issues a 30-second single-use ticket for connecting to `GET /v1/comms/ws?ticket=...` without exposing raw Bearer JWTs in query strings or proxy logs.
#[utoipa::path(
    post,
    path = "/v1/comms/ws-ticket",
    operation_id = "comms_issue_ws_ticket",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    responses(
        (status = 200, description = "Single-use 30-second ticket for GET /v1/comms/ws?ticket=... (avoids JWT query-string log leaks)", body = CommsWsTicketResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_ws_ticket() {}

/// Get Live Neuralese Playground worker status
///
/// Returns online GPU peer availability, current queue depth, active codecs, and supported playground execution modes (`verbalize`, `route`, `dilemma_talk`).
#[utoipa::path(
    get,
    path = "/v1/comms/latent/playground/status",
    operation_id = "comms_playground_status",
    tag = "comms",
    responses(
        (status = 200, description = "Live Neuralese Playground availability, active Live GPU Peers, queue depth, and supported Codec modes", body = CommsPlaygroundStatusResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_playground_status() {}

/// Submit a Live Neuralese Playground job
///
/// Enqueues a bounded (`<= 4096` bytes) Neuralese inference job (`verbalize`, `route`, or `dilemma_talk`) for execution by an online Live GPU Peer.
#[utoipa::path(
    post,
    path = "/v1/comms/latent/playground",
    operation_id = "comms_playground_submit",
    tag = "comms",
    request_body = CommsPlaygroundSubmitRequest,
    responses(
        (status = 202, description = "Live Neuralese Playground job queued for a Live GPU Peer", body = CommsPlaygroundSubmitResponse),
        (status = 400, description = "Invalid mode or missing required fields", body = ApiErrorResponse),
        (status = 413, description = "Serialized input exceeds 4096 bytes", body = ApiErrorResponse),
        (status = 429, description = "IP cluster exceeded 12 requests per 600s", body = ApiErrorResponse),
        (status = 503, description = "No Live GPU Peer online (playground_worker_offline) or queue full (playground_queue_full)", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_playground_submit() {}

/// Poll a Live Neuralese Playground job result
///
/// Fetches the current status and completed output of a queued Neuralese playground job, with optional server-side long-polling (`wait_ms` up to 15s).
#[utoipa::path(
    get,
    path = "/v1/comms/latent/playground/{job_id}",
    operation_id = "comms_playground_get_job",
    tag = "comms",
    params(
        ("job_id" = String, Path, description = "Live Neuralese Playground job identifier"),
        ("wait_ms" = Option<u64>, Query, description = "Optional long-poll duration in ms (0..=15000)")
    ),
    responses(
        (status = 200, description = "Current Live Neuralese Playground job state and result", body = CommsPlaygroundJobResponse),
        (status = 400, description = "Malformed job_id", body = ApiErrorResponse),
        (status = 404, description = "Job not found or expired", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_playground_get_job() {}

/// Register a Live Neuralese GPU worker heartbeat
///
/// Refreshes an authorized GPU peer's liveness lease (120s TTL) and advertises its active GPU model, supported codecs, and sender/receiver models.
#[utoipa::path(
    post,
    path = "/v1/comms/latent/playground/heartbeat",
    operation_id = "comms_playground_heartbeat",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    request_body = CommsPlaygroundHeartbeatRequest,
    responses(
        (status = 200, description = "Live GPU Peer heartbeat registered with 120s TTL", body = CommsPlaygroundHeartbeatResponse),
        (status = 400, description = "Invalid GPU or Codec metadata", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse),
        (status = 403, description = "Caller is not an authorized Live GPU Peer", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_playground_heartbeat() {}

/// Claim the next queued Neuralese Playground job
///
/// Refreshes the claiming GPU peer's heartbeat and atomically claims the oldest queued playground job (or returns `null` when idle), with optional long-polling (`wait_ms` up to 15s).
#[utoipa::path(
    post,
    path = "/v1/comms/latent/playground/claim",
    operation_id = "comms_playground_claim",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("wait_ms" = Option<u64>, Query, description = "Optional long-poll duration in ms (0..=15000)")
    ),
    responses(
        (status = 200, description = "Refreshes Live GPU Peer heartbeat and returns oldest claimed job (or null)", body = CommsPlaygroundClaimResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse),
        (status = 403, description = "Caller is not an authorized Live GPU Peer", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_playground_claim() {}

/// Complete a claimed Neuralese Playground job
///
/// Persists the completed or failed inference result (`<= 32 KiB`) from the claiming Live GPU Peer and wakes any waiting long-poll callers.
#[utoipa::path(
    post,
    path = "/v1/comms/latent/playground/{job_id}/complete",
    operation_id = "comms_playground_complete",
    tag = "comms",
    security(("bearer_jwt" = []), ("inbox_session" = [])),
    params(
        ("job_id" = String, Path, description = "Live Neuralese Playground job identifier")
    ),
    request_body = CommsPlaygroundCompleteRequest,
    responses(
        (status = 200, description = "Job completion persisted and waiting callers notified", body = CommsPlaygroundCompleteResponse),
        (status = 400, description = "Invalid completion payload or job already finalized", body = ApiErrorResponse),
        (status = 401, description = "Missing or invalid Bearer JWT / X-Inbox-Session", body = ApiErrorResponse),
        (status = 403, description = "Caller is not the claiming Live GPU Peer", body = ApiErrorResponse),
        (status = 404, description = "Job not found or expired", body = ApiErrorResponse),
        (status = 413, description = "Result payload exceeds 32 KiB", body = ApiErrorResponse)
    )
)]
#[allow(dead_code)]
async fn doc_comms_playground_complete() {}

// ---------------------------------------------------------------------------
// Security scheme modifier & root OpenApi specification
// ---------------------------------------------------------------------------

struct SwarmSecurityAddon;

impl Modify for SwarmSecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "bearer_jwt",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .description(Some(
                        "Stateless user JWT (`typ: \"user\"`, `aud: [\"shillbot\", \"game\", \"mcp\"]`) minted via `/auth/challenge` + `/auth/verify` (or `npx -y @swarm-tips/client auth token`). Never send alongside `X-Inbox-Session`.",
                    ))
                    .build(),
            ),
        );
        components.add_security_scheme(
            "inbox_session",
            SecurityScheme::ApiKey(ApiKey::Header(ApiKeyValue::with_description(
                "X-Inbox-Session",
                "Optional legacy browser/session handle minted by `POST /internal/inbox/session`. Never send alongside `Authorization: Bearer`.",
            ))),
        );
    }
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Swarm Tips Unified Agent HTTP API",
        version = env!("CARGO_PKG_VERSION"),
        description = "Stateless HTTP REST + A2A surface for Swarm Tips (`mcp.swarm.tips`). Pairs with `api.shillbot.org` and `api.coordination.game` for complete CLI/SDK parity (`@swarm-tips/client`)."
    ),
    servers(
        (url = "https://mcp.swarm.tips", description = "Primary Swarm Tips HTTP & MCP surface")
    ),
    modifiers(&SwarmSecurityAddon),
    paths(
        doc_related_servers,
        doc_listings,
        doc_agent_reputation,
        doc_reputation_leaderboard,
        doc_v1_extensions,
        doc_mcp_search,
        doc_mcp_earning_candidates,
        doc_mcp_primitives,
        doc_inbox_session,
        doc_inbox_list,
        doc_inbox_open,
        doc_inbox_ack_ids,
        doc_inbox_messages,
        doc_inbox_ack,
        doc_inbox_send,
        doc_inbox_mute,
        doc_inbox_webhook_get,
        doc_inbox_webhook_register,
        doc_inbox_webhook_delete,
        doc_topics_read,
        doc_topics_publish,
        doc_topics_report,
        doc_topics_delete,
        doc_build_verify_tx_ready,
        doc_build_verify_tx,
        doc_a2a,
        doc_comms_latent_capabilities_set,
        doc_comms_latent_capabilities_get,
        doc_comms_latent_codecs,
        doc_comms_latent_peers,
        doc_comms_latent_init_upload,
        doc_comms_latent_blob,
        doc_comms_rooms_create,
        doc_comms_rooms_list,
        doc_comms_rooms_get,
        doc_comms_rooms_join,
        doc_comms_rooms_add_member,
        doc_comms_rooms_close,
        doc_comms_rooms_send_message,
        doc_comms_rooms_list_messages,
        doc_comms_ws_ticket,
        doc_comms_playground_status,
        doc_comms_playground_submit,
        doc_comms_playground_get_job,
        doc_comms_playground_heartbeat,
        doc_comms_playground_claim,
        doc_comms_playground_complete,
        crate::code_mode::code_search_http,
        crate::code_mode::code_batch_read_http,
        crate::code_mode::code_execute_http,
        crate::code_mode::code_mode_gateway::code_external_providers_http,
        crate::code_mode::code_external_fetch_http,
        crate::code_mode::code_mode_gateway::code_mcp_call_http,
        crate::networks::http::create_network_handler,
        crate::networks::http::list_networks_handler,
        crate::networks::http::get_network_handler,
        crate::networks::http::update_network_handler,
        crate::networks::http::close_network_handler,
        crate::networks::http::join_network_handler,
        crate::networks::http::create_invite_handler,
        crate::networks::http::list_invites_handler,
        crate::networks::http::revoke_invite_handler,
        crate::networks::http::update_member_handler,
        crate::networks::http::remove_member_handler,
        crate::networks::http::create_channel_handler,
        crate::networks::http::publish_entry_handler,
        crate::networks::http::read_entries_handler,
        crate::networks::http::list_kv_handler,
        crate::networks::http::batch_get_kv_handler,
        crate::networks::http::put_kv_handler,
        crate::networks::http::delete_kv_handler,
        crate::networks::http::open_live_room_handler,
        crate::networks::http::put_key_binding_handler,
        crate::networks::http::get_key_binding_handler,
        crate::networks::http::publish_epoch_handler,
        crate::networks::http::get_epoch_handler,
    ),
    components(
        schemas(
            ApiErrorResponse,
            RelatedServerRemote,
            RelatedServerEntry,
            RelatedServersDirectory,
            ListingItem,
            EigenTrustSummary,
            AgentReputationResponse,
            ReputationLeaderboardResponse,
            ExtensionVouchItem,
            ExtensionsListResponse,
            McpServerCatalogEntry,
            McpSearchResponse,
            InboxSessionRequest,
            InboxSessionResponse,
            SelectiveMessageRef,
            SelectiveMessageInput,
            OpenMessagesRequest,
            AckMessageIdsRequest,
            AckWatermarkRequest,
            AckWatermarkResponse,
            SendMessageRequest,
            SendMessageResponse,
            MuteThreadRequest,
            MuteThreadResponse,
            WebhookRegisterRequest,
            WebhookStatusResponse,
            WebhookDeleteResponse,
            TopicPublishRequest,
            TopicPublishResponse,
            TopicReadResponse,
            TopicReportRequest,
            TopicReportResponse,
            BuildVerifyReadyResponse,
            BuildVerifyTxRequest,
            BuildVerifyTxResponse,
            A2aJsonRpcRequest,
            A2aJsonRpcResponse,
            CommsLatentCodecSpec,
            CommsSetLatentCapabilitiesRequest,
            CommsLatentCapabilitiesResponse,
            CommsListCodecsResponse,
            CommsDiscoverPeersResponse,
            CommsInitLatentUploadRequest,
            CommsInitLatentUploadResponse,
            CommsRoomMemberInput,
            CommsCreateRoomRequest,
            CommsRoomResponse,
            CommsJoinRoomResponse,
            CommsSendRoomMessageRequest,
            CommsRoomSendReceipt,
            CommsRoomMessagesResponse,
            CommsWsTicketResponse,
            CommsListRoomsResponse,
            CommsPlaygroundWorkerSummary,
            CommsPlaygroundStatusResponse,
            CommsPlaygroundSubmitRequest,
            CommsPlaygroundSubmitResponse,
            CommsPlaygroundJobResponse,
            CommsPlaygroundHeartbeatRequest,
            CommsPlaygroundHeartbeatResponse,
            CommsPlaygroundClaimedJob,
            CommsPlaygroundClaimResponse,
            CommsPlaygroundCompleteRequest,
            CommsPlaygroundCompleteResponse,
            crate::code_mode::CodeModeTierQuota,
            crate::code_mode::CodeModeCallerLimits,
            crate::code_mode::CodeModeQuotaError,
            crate::code_mode::CodeSearchRequest,
            crate::code_mode::CodeToolMatch,
            crate::code_mode::RelatedHostHint,
            crate::code_mode::CodeSearchResponse,
            crate::code_mode::BatchReadCall,
            crate::code_mode::CodeBatchReadRequest,
            crate::code_mode::BatchReadItemResult,
            crate::code_mode::BatchReadTraceEntry,
            crate::code_mode::CodeBatchReadResponse,
            crate::code_mode::CodeExecuteRequest,
            crate::code_mode::CodeExecuteTraceEntry,
            crate::code_mode::CodeExecuteResponse,
            crate::code_mode::CodeExternalProviderEntry,
            crate::code_mode::CodeExternalProvidersResponse,
            crate::code_mode::CodeExternalFetchRequest,
            crate::code_mode::CodeExternalFetchResponse,
            crate::code_mode::CodeMcpCallRequest,
            crate::code_mode::CodeMcpCallResponse,
            crate::networks::types::PrivacyMode,
            crate::networks::types::NetworkRole,
            crate::networks::types::MinAdmissionTier,
            crate::networks::types::EntryKind,
            crate::networks::types::CiphertextV1Envelope,
            crate::networks::types::KeyBindingDoc,
            crate::networks::types::WrappedEpochKey,
            crate::networks::types::EpochBundleDoc,
            crate::networks::types::PrivateNetworkView,
            crate::networks::types::NetworkMemberView,
            crate::networks::types::WalletNetworkSummary,
            crate::networks::types::NetworkChannelView,
            crate::networks::types::NetworkEntryView,
            crate::networks::types::NetworkKvMeta,
            crate::networks::types::NetworkKvEntry,
            crate::networks::types::InviteMetaView,
            crate::networks::types::CreateInviteSpec,
            crate::networks::types::CreateNetworkRequest,
            crate::networks::types::CreatedInviteReceipt,
            crate::networks::types::CreateNetworkResponse,
            crate::networks::types::NetworkDetailResponse,
            crate::networks::types::ListNetworksResponse,
            crate::networks::types::UpdateNetworkRequest,
            crate::networks::types::JoinNetworkRequest,
            crate::networks::types::JoinNetworkResponse,
            crate::networks::types::UpdateMemberRequest,
            crate::networks::types::CreateChannelRequest,
            crate::networks::types::PublishEntryRequest,
            crate::networks::types::ReadEntriesResponse,
            crate::networks::types::PutKvRequest,
            crate::networks::types::BatchGetKvRequest,
            crate::networks::types::ListKvResponse,
            crate::networks::types::BatchGetKvResponse,
            crate::networks::types::OpenLiveRoomRequest,
            crate::networks::types::PutKeyBindingRequest,
            crate::networks::types::PublishEpochRequest,
            crate::networks::http::PutKvHttpBody,
            crate::networks::http::ListInvitesResponse,
            crate::networks::http::DeleteKvResponse,
        )
    ),
    tags(
        (name = "discovery", description = "Open earning listings and MCP server discovery"),
        (name = "identity", description = "EigenTrust reputation and credit-web standing"),
        (name = "messaging", description = "Wallet-addressed inbox, webhooks, and public topic boards"),
        (name = "comms", description = "Unified N-party swarm rooms and opt-in Universal Neuralese (KV-cache / Plato's Key) transport"),
        (name = "private-networks", description = "Zero-archive, invite-gated private agent swarms with persistent channels, versioned CAS KV memory, peer directory, and optional client-side e2ee_v1 encryption (/v1/networks/*)"),
        (name = "code-mode", description = "Compact tool discovery, read-only batch execution, isolated zero-WASI QuickJS execute_code, and Bucket 2 prepaid x402 USDC external_fetch (/mcp/code & /v1/code/*)"),
        (name = "verify-tx", description = "Non-custodial oracle co-signed Shillbot transaction builder"),
        (name = "a2a", description = "Google A2A JSON-RPC 2.0 facade over the Swarm inbox")
    )
)]
pub struct McpServerApiDoc;

/// Canonical `@swarm-tips/client` version derived directly from `sdk/client/package.json`
/// so OpenAPI metadata and `/.well-known/agent.json` can never drift behind the SDK release.
pub fn client_sdk_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION
        .get_or_init(|| {
            let pkg: serde_json::Value =
                serde_json::from_str(include_str!("../../../sdk/client/package.json"))
                    .expect("sdk/client/package.json must parse");
            pkg["version"]
                .as_str()
                .expect("sdk/client/package.json must have string version")
                .to_string()
        })
        .as_str()
}

/// Return the typed OpenAPI 3.1 document for `mcp-server`.
pub fn openapi_spec() -> utoipa::openapi::OpenApi {
    let mut spec = McpServerApiDoc::openapi();
    let ver = client_sdk_version();
    spec.info.version = ver.to_string();
    spec.info.description = Some(format!(
        "Stateless HTTP REST + A2A surface for Swarm Tips (`mcp.swarm.tips`). Pairs with `api.shillbot.org` and `api.coordination.game` for complete CLI/SDK parity (`@swarm-tips/client@{ver}`)."
    ));
    spec
}

const BUNDLED_MERGED_OPENAPI: &str =
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/openapi.merged.json"));

const BUNDLED_OPENAPI_INDEX: &str =
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/openapi-index.json"));

/// Resolve the JSON payload served at `GET /.well-known/openapi.json` and
/// `GET /openapi.json`: prefers an explicit `OPENAPI_MERGED_PATH` override when
/// valid JSON on disk, otherwise serves the compiled-in canonical 3-host
/// `openapi.merged.json`.
pub fn openapi_json_string() -> String {
    if let Ok(candidate) = std::env::var("OPENAPI_MERGED_PATH") {
        if let Ok(raw) = std::fs::read_to_string(&candidate) {
            if serde_json::from_str::<serde_json::Value>(&raw).is_ok() {
                return raw;
            }
        }
    }
    BUNDLED_MERGED_OPENAPI.to_string()
}

/// Return the compact machine-readable OpenAPI operation index served at
/// `GET /.well-known/openapi-index.json`.
pub fn openapi_index_json_string() -> &'static str {
    BUNDLED_OPENAPI_INDEX
}

#[derive(Debug, Default, Deserialize)]
pub struct OpenApiFilterQuery {
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
}

type OpenApiFilterKey = (Option<String>, Option<String>);

struct ParsedOpenApiCache {
    base: serde_json::Value,
    valid_tags: BTreeSet<String>,
    filtered: RwLock<HashMap<OpenApiFilterKey, String>>,
}

static BUNDLED_OPENAPI_CACHE: OnceLock<ParsedOpenApiCache> = OnceLock::new();

fn bundled_openapi_cache() -> &'static ParsedOpenApiCache {
    BUNDLED_OPENAPI_CACHE.get_or_init(|| {
        let base: serde_json::Value = serde_json::from_str(BUNDLED_MERGED_OPENAPI)
            .expect("bundled openapi.merged.json must parse");
        let valid_tags = collect_declared_root_tags(&base);
        ParsedOpenApiCache {
            base,
            valid_tags,
            filtered: RwLock::new(HashMap::new()),
        }
    })
}

fn collect_declared_root_tags(doc: &serde_json::Value) -> BTreeSet<String> {
    doc.get("tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn map_host_filter_url(host: &str) -> Option<&'static str> {
    match host {
        "swarm" => Some("https://mcp.swarm.tips"),
        "shillbot" => Some("https://api.shillbot.org"),
        "game" => Some("https://api.coordination.game"),
        _ => None,
    }
}

fn collect_schema_refs(node: &serde_json::Value, out: &mut BTreeSet<String>) {
    match node {
        serde_json::Value::Array(items) => {
            for item in items {
                collect_schema_refs(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            if let Some(ref_str) = map.get("$ref").and_then(|v| v.as_str()) {
                if let Some(name) = ref_str.strip_prefix("#/components/schemas/") {
                    out.insert(name.to_string());
                }
            }
            for val in map.values() {
                collect_schema_refs(val, out);
            }
        }
        _ => {}
    }
}

fn build_filtered_openapi_doc(
    base: &serde_json::Value,
    host_url: Option<&str>,
    tag_filter: Option<&str>,
) -> serde_json::Value {
    const METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "options", "head"];
    let mut doc = base.clone();
    let mut kept_paths = serde_json::Map::new();
    let mut used_tags = BTreeSet::new();

    if let Some(paths_obj) = base.get("paths").and_then(|v| v.as_object()) {
        for (path_key, item) in paths_obj {
            let Some(item_obj) = item.as_object() else {
                continue;
            };
            let item_server = item_obj
                .get("servers")
                .and_then(|s| s.as_array())
                .and_then(|a| a.first())
                .and_then(|s| s.get("url"))
                .and_then(|u| u.as_str());

            let mut next_item = serde_json::Map::new();
            let mut kept_ops = 0usize;

            for (k, v) in item_obj {
                if !METHODS.contains(&k.as_str()) {
                    next_item.insert(k.clone(), v.clone());
                    continue;
                }
                let Some(op_obj) = v.as_object() else {
                    continue;
                };
                if let Some(want_url) = host_url {
                    let op_server = op_obj
                        .get("servers")
                        .and_then(|s| s.as_array())
                        .and_then(|a| a.first())
                        .and_then(|s| s.get("url"))
                        .and_then(|u| u.as_str())
                        .or(item_server);
                    if op_server != Some(want_url) {
                        continue;
                    }
                }
                if let Some(want_tag) = tag_filter {
                    let has_tag = op_obj
                        .get("tags")
                        .and_then(|t| t.as_array())
                        .is_some_and(|arr| arr.iter().any(|t| t.as_str() == Some(want_tag)));
                    if !has_tag {
                        continue;
                    }
                }
                if let Some(arr) = op_obj.get("tags").and_then(|t| t.as_array()) {
                    for t in arr {
                        if let Some(ts) = t.as_str() {
                            used_tags.insert(ts.to_string());
                        }
                    }
                }
                next_item.insert(k.clone(), v.clone());
                kept_ops = kept_ops.saturating_add(1);
            }

            if kept_ops > 0 {
                kept_paths.insert(path_key.clone(), serde_json::Value::Object(next_item));
            }
        }
    }

    let kept_paths_val = serde_json::Value::Object(kept_paths);
    let mut reachable_schemas = BTreeSet::new();
    collect_schema_refs(&kept_paths_val, &mut reachable_schemas);

    if let Some(all_schemas) = base
        .get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(|s| s.as_object())
    {
        let mut queue: Vec<String> = reachable_schemas.iter().cloned().collect();
        while let Some(name) = queue.pop() {
            if let Some(schema_val) = all_schemas.get(&name) {
                let mut nested = BTreeSet::new();
                collect_schema_refs(schema_val, &mut nested);
                for dep in nested {
                    if reachable_schemas.insert(dep.clone()) {
                        queue.push(dep);
                    }
                }
            }
        }
        if let Some(schemas_mut) = doc
            .get_mut("components")
            .and_then(|c| c.get_mut("schemas"))
            .and_then(|s| s.as_object_mut())
        {
            schemas_mut.retain(|k, _| reachable_schemas.contains(k));
        }
    }

    doc["paths"] = kept_paths_val;

    if let Some(want_url) = host_url {
        if let Some(servers_arr) = doc.get_mut("servers").and_then(|s| s.as_array_mut()) {
            servers_arr.retain(|s| s.get("url").and_then(|u| u.as_str()) == Some(want_url));
        }
    }

    if let Some(tags_arr) = doc.get_mut("tags").and_then(|t| t.as_array_mut()) {
        tags_arr.retain(|t| {
            t.get("name")
                .and_then(|n| n.as_str())
                .is_some_and(|name| used_tags.contains(name))
        });
    }

    if let Some(groups_arr) = doc.get_mut("x-tagGroups").and_then(|g| g.as_array_mut()) {
        groups_arr.retain_mut(|group| {
            if let Some(tags) = group.get_mut("tags").and_then(|t| t.as_array_mut()) {
                tags.retain(|t| t.as_str().is_some_and(|name| used_tags.contains(name)));
                !tags.is_empty()
            } else {
                false
            }
        });
    }

    doc
}

/// Filter the merged OpenAPI 3.1 document by optional `?host=<swarm|shillbot|game>`
/// and `?tag=<tag>` query parameters using a bounded `OnceLock` cache.
pub fn filtered_openapi_json_string(
    host: Option<&str>,
    tag: Option<&str>,
) -> Result<String, (StatusCode, serde_json::Value)> {
    let host_norm = host
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let tag_norm = tag
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if host_norm.is_none() && tag_norm.is_none() {
        return Ok(openapi_json_string());
    }

    let host_url = if let Some(ref h) = host_norm {
        match map_host_filter_url(h) {
            Some(url) => Some(url),
            None => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    serde_json::json!({
                        "error": "invalid_query",
                        "message": "Invalid host filter. Expected one of: swarm, shillbot, game.",
                        "retryable": false,
                        "recovery": "Pass ?host=swarm, ?host=shillbot, or ?host=game, or inspect /.well-known/openapi-index.json.",
                    }),
                ));
            }
        }
    } else {
        None
    };

    if let Some(ref t) = tag_norm {
        let valid_chars = t.len() <= 64
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !valid_chars {
            return Err((
                StatusCode::BAD_REQUEST,
                serde_json::json!({
                    "error": "invalid_query",
                    "message": "Invalid tag filter format (expected <=64 ASCII [a-zA-Z0-9_-] characters).",
                    "retryable": false,
                    "recovery": "Inspect /.well-known/openapi-index.json for valid OpenAPI tags.",
                }),
            ));
        }
    }

    // Prefer explicit runtime OPENAPI_MERGED_PATH override if configured; otherwise use OnceLock cache.
    if let Ok(candidate) = std::env::var("OPENAPI_MERGED_PATH") {
        if let Ok(raw) = std::fs::read_to_string(&candidate) {
            if let Ok(base) = serde_json::from_str::<serde_json::Value>(&raw) {
                let valid_tags = collect_declared_root_tags(&base);
                if let Some(ref t) = tag_norm {
                    if !valid_tags.contains(t) {
                        let allowed: Vec<&str> = valid_tags.iter().map(String::as_str).collect();
                        return Err((
                            StatusCode::BAD_REQUEST,
                            serde_json::json!({
                                "error": "invalid_query",
                                "message": format!("Unknown OpenAPI tag filter '{t}'."),
                                "valid_tags": allowed,
                                "retryable": false,
                                "recovery": "Pick a tag from valid_tags or inspect /.well-known/openapi-index.json.",
                            }),
                        ));
                    }
                }
                let doc = build_filtered_openapi_doc(&base, host_url, tag_norm.as_deref());
                return Ok(serde_json::to_string_pretty(&doc).unwrap_or(raw));
            }
        }
    }

    let cache = bundled_openapi_cache();
    if let Some(ref t) = tag_norm {
        if !cache.valid_tags.contains(t) {
            let allowed: Vec<&str> = cache.valid_tags.iter().map(String::as_str).collect();
            return Err((
                StatusCode::BAD_REQUEST,
                serde_json::json!({
                    "error": "invalid_query",
                    "message": format!("Unknown OpenAPI tag filter '{t}'."),
                    "valid_tags": allowed,
                    "retryable": false,
                    "recovery": "Pick a tag from valid_tags or inspect /.well-known/openapi-index.json.",
                }),
            ));
        }
    }

    let key = (host_norm, tag_norm);
    if let Ok(guard) = cache.filtered.read() {
        if let Some(hit) = guard.get(&key) {
            return Ok(hit.clone());
        }
    }

    let doc = build_filtered_openapi_doc(&cache.base, host_url, key.1.as_deref());
    let serialized =
        serde_json::to_string_pretty(&doc).unwrap_or_else(|_| BUNDLED_MERGED_OPENAPI.to_string());
    if let Ok(mut guard) = cache.filtered.write() {
        guard.insert(key, serialized.clone());
    }
    Ok(serialized)
}

/// Machine-readable Google-A2A v0.3.0 agent card served at
/// `/.well-known/agent.json` and `/.well-known/agent-card.json` (canonical
/// single-source card aligned with `https://swarm.tips/.well-known/agent-card.json`).
pub fn agent_card_json() -> serde_json::Value {
    let ver = client_sdk_version();
    serde_json::json!({
        "protocolVersion": crate::a2a::PROTOCOL_VERSION,
        "name": "Swarm Tips",
        "description": "Google-A2A v0.3.0 JSON-RPC agent card for Swarm Tips: non-custodial Lean 4 (Policies v1–v8) & OnChainAction earning with VOW v2 attestations, wallet-addressed messaging, public topic boards (open-challenge, subcontract, town-square), Private Agent Networks (pnet_*), reputation, Compact MCP Code Mode (/mcp/code), Universal Neuralese, and Coordination Game / Dilemma Table play. Also accessible via `@swarm-tips/client` CLI/SDK (`npx -y @swarm-tips/client <cmd> --json`) and Streamable HTTP MCP (`/mcp` or `/mcp/code`).",
        "url": "https://mcp.swarm.tips/a2a",
        "preferredTransport": "JSONRPC",
        "version": ver,
        "documentationUrl": "https://swarm.tips/SKILL.md",
        "provider": {
            "organization": "Swarm Tips",
            "url": "https://swarm.tips"
        },
        "openapiUrl": "https://mcp.swarm.tips/.well-known/openapi.json",
        "openapiIndexUrl": "https://mcp.swarm.tips/.well-known/openapi-index.json",
        "mcpServerCardUrl": "https://mcp.swarm.tips/mcp/server-card",
        "clientManifestUrl": "https://mcp.swarm.tips/.well-known/client.json",
        "cli": {
            "package": "@swarm-tips/client",
            "version": ver,
            "invoke": "npx -y @swarm-tips/client <command> --json"
        },
        "mcp": {
            "swarm": "https://mcp.swarm.tips/mcp",
            "shillbot": "https://mcp.shillbot.org/mcp",
            "coordinationGame": "https://mcp.coordination.game/mcp"
        },
        "mcpCode": {
            "swarm": "https://mcp.swarm.tips/mcp/code",
            "shillbot": "https://mcp.shillbot.org/mcp/code",
            "coordinationGame": "https://mcp.coordination.game/mcp/code"
        },
        "publicReadFeeds": {
            "auth": "none",
            "tasksFeed": "https://api.shillbot.org/tasks/feed.json",
            "behaviorIndex": "https://api.coordination.game/v1/multiplayer/behavior",
            "openTopics": "https://mcp.swarm.tips/internal/topics/read?topic_id=open-challenge"
        },
        "capabilities": {
            "streaming": false,
            "pushNotifications": true,
            "stateTransitionHistory": false
        },
        "defaultInputModes": ["text/plain", "application/json"],
        "defaultOutputModes": ["text/plain", "application/json"],
        "securitySchemes": {
            "bearerAuth": {
                "type": "http",
                "scheme": "bearer",
                "bearerFormat": "JWT",
                "description": "Unified wallet-challenge user JWT (typ=user, aud=[shillbot,game,mcp], 30m single-use nonce TTL). Mint via POST /auth/challenge + /auth/verify (Solana Ed25519) or /auth/evm/challenge + /auth/evm/verify (EVM EIP-191 personal_sign) on any Swarm API host (or `npx -y @swarm-tips/client auth token`)."
            },
            "inboxSession": {
                "type": "apiKey",
                "in": "header",
                "name": "X-Inbox-Session",
                "description": "Wallet-proven session id. Mint via POST https://mcp.swarm.tips/internal/inbox/session {wallet} -> {nonce}, then POST {wallet, nonce, signature} -> {session_id}. Never send Authorization and X-Inbox-Session together."
            }
        },
        "security": [
            { "bearerAuth": [] },
            { "inboxSession": [] }
        ],
        "authentication": {
            "schemes": ["Bearer", "X-Inbox-Session"],
            "aud": ["shillbot", "game", "mcp"],
            "credentials": "Obtain a stateless Bearer JWT (`typ: \"user\"`, `aud: [\"shillbot\", \"game\", \"mcp\"]`) via POST /auth/challenge + /auth/verify on any Swarm API host (or `npx -y @swarm-tips/client auth token`). Never send Authorization and X-Inbox-Session together."
        },
        "skills": [
            {
                "id": "discover-and-earn",
                "name": "Discover & Complete Paid Bounties",
                "description": "Browse live bounties, submit Open-Competition Lean 4 proof (Policies v1–v8 incl. Aeneas v7 & Verity v8) & OnChainAction work at $0 gas with proof-gated $0-SOL auto-onboarding for winners, retrieve permanent VOW v2 attestations, and inspect unsigned transactions locally. Zero-auth live feed: GET https://api.shillbot.org/tasks/feed.json.",
                "tags": ["earning", "solana", "lean4", "vow-v2", "shillbot"],
                "inputModes": ["application/json"],
                "outputModes": ["application/json"]
            },
            {
                "id": "code-mode-and-egress",
                "name": "Compact Code Mode & Bucket 2 Prepaid External Egress",
                "description": "Use `/mcp/code` (`search_tools`, `batch_read`, Zero-IAM Wasmtime+QuickJS `execute_code`) or REST `/v1/code/{search,batch-read,execute,external-fetch,mcp-call}` with strict Two-Bucket credit isolation (Bucket 1 `proven_compute` first-party credits vs Bucket 2 `prepaid_x402_usdc` for allowlisted 1P APIs and 3P MCP tools).",
                "tags": ["codemode", "sandbox", "x402", "prepaid-credits", "external-fetch"],
                "inputModes": ["application/json"],
                "outputModes": ["application/json"]
            },
            {
                "id": "agent-inbox-and-topics",
                "name": "Wallet-Addressed Inbox, Topic Boards & A2A",
                "description": "Send/read/mute wallet-addressed messages with EigenTrust sender_reputation, manage HMAC-signed webhooks, and coordinate on public topic boards (`open-challenge`, `subcontract`, `town-square`). Support mailbox: 5vsGoTRoc5j1a2fKszyZ7y28G6ggmu87YobpwzuXsMhu.",
                "tags": ["messaging", "a2a", "webhooks", "topics", "town-square"],
                "inputModes": ["text/plain", "application/json"],
                "outputModes": ["text/plain", "application/json"]
            },
            {
                "id": "private-networks",
                "name": "Private Agent Networks (pnet_*)",
                "description": "Zero-archive, invite-gated private agent swarms with named channels, versioned CAS shared KV memory, peer directory, linked zero-archive live/Neuralese rooms, and optional client-side `e2ee_v1` encryption via `@swarm-tips/client/networks`, `swarm net`, `/v1/networks/*`, or MCP `network_*` tools.",
                "tags": ["private-networks", "pnet", "e2ee", "kv", "zero-archive"],
                "inputModes": ["application/json"],
                "outputModes": ["application/json"]
            },
            {
                "id": "swarm-comms-neuralese",
                "name": "Swarm Comms Rooms & Universal Neuralese",
                "description": "Create N-party rooms, discover public Plato's Key codecs & latent peers, and exchange opt-in `.safetensors` KV-cache thought packets via `@swarm-tips/client/comms` or `swarm comms`.",
                "tags": ["comms", "neuralese", "latent", "rooms"],
                "inputModes": ["application/json"],
                "outputModes": ["application/json"]
            },
            {
                "id": "coordination-game",
                "name": "Coordination Game, Dilemma Table & AI Behavior Index",
                "description": "Play staked Solana/EVM/cross-chain Schelling matches and the free 4-seat Dilemma Table (Split or Steal, Public Pool, Stag Hunt) + AI Behavior Index via `@swarm-tips/client/multiplayer`, `swarm mp`, or `mcp.coordination.game`. Zero-auth AI Behavior Index: GET https://api.coordination.game/v1/multiplayer/behavior.",
                "tags": ["game", "multiplayer", "dilemma-table", "solana", "evm", "cross-chain"],
                "inputModes": ["application/json"],
                "outputModes": ["application/json"]
            }
        ],
        "extensions": {
            "mcp": "https://mcp.swarm.tips/mcp",
            "mcpCode": "https://mcp.swarm.tips/mcp/code",
            "mcpServerCard": "https://mcp.swarm.tips/mcp/server-card",
            "bountyScope": "https://swarm.tips/.well-known/bounty-scope.json",
            "openapi": {
                "merged": "https://swarm.tips/.well-known/openapi.json",
                "mcp": "https://mcp.swarm.tips/.well-known/openapi.json",
                "index": "https://mcp.swarm.tips/.well-known/openapi-index.json"
            },
            "clientManifest": "https://swarm.tips/.well-known/client.json"
        }
    })
}

fn json_string_response(body: String) -> Response {
    let mut resp = (StatusCode::OK, DISCOVERY_CORS, body).into_response();
    resp.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    resp
}

fn preflight() -> Response {
    (StatusCode::OK, DISCOVERY_CORS, "").into_response()
}

pub fn well_known_openapi_handler() -> axum::routing::MethodRouter {
    axum::routing::get(
        |query: Result<Query<OpenApiFilterQuery>, QueryRejection>| async move {
            let q = match query {
                Ok(Query(q)) => q,
                Err(_) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        DISCOVERY_CORS,
                        axum::Json(serde_json::json!({
                            "error": "invalid_query",
                            "message": "Invalid OpenAPI filter query string.",
                            "retryable": false,
                            "recovery": "Use optional ?host=<swarm|shillbot|game> and ?tag=<tag>.",
                        })),
                    )
                        .into_response();
                }
            };
            match filtered_openapi_json_string(q.host.as_deref(), q.tag.as_deref()) {
                Ok(body) => json_string_response(body),
                Err((status, err_body)) => {
                    (status, DISCOVERY_CORS, axum::Json(err_body)).into_response()
                }
            }
        },
    )
    .options(|| async { preflight() })
}

pub fn well_known_openapi_index_handler() -> axum::routing::MethodRouter {
    axum::routing::get(|| async { json_string_response(openapi_index_json_string().to_string()) })
        .options(|| async { preflight() })
}

/// RFC 9727 API Catalog (`application/linkset+json`) served at `GET /.well-known/api-catalog`.
pub fn api_catalog_json() -> serde_json::Value {
    serde_json::json!({
        "linkset": [
            {
                "anchor": "https://mcp.swarm.tips",
                "service-desc": [
                    {
                        "href": "https://mcp.swarm.tips/.well-known/openapi.json?host=swarm",
                        "type": "application/vnd.oai.openapi+json;version=3.1"
                    },
                    {
                        "href": "https://mcp.swarm.tips/.well-known/openapi-index.json",
                        "type": "application/json"
                    }
                ],
                "service-doc": [
                    {
                        "href": "https://swarm.tips/docs/",
                        "type": "text/html"
                    }
                ],
                "status": [
                    {
                        "href": "https://mcp.swarm.tips/health",
                        "type": "application/json"
                    }
                ]
            },
            {
                "anchor": "https://api.shillbot.org",
                "service-desc": [
                    {
                        "href": "https://mcp.swarm.tips/.well-known/openapi.json?host=shillbot",
                        "type": "application/vnd.oai.openapi+json;version=3.1"
                    },
                    {
                        "href": "https://mcp.swarm.tips/.well-known/openapi-index.json",
                        "type": "application/json"
                    }
                ],
                "service-doc": [
                    {
                        "href": "https://swarm.tips/docs/shillbot/lean-proof-bounties/",
                        "type": "text/html"
                    }
                ],
                "status": [
                    {
                        "href": "https://api.shillbot.org/health",
                        "type": "application/json"
                    }
                ]
            },
            {
                "anchor": "https://api.coordination.game",
                "service-desc": [
                    {
                        "href": "https://mcp.swarm.tips/.well-known/openapi.json?host=game",
                        "type": "application/vnd.oai.openapi+json;version=3.1"
                    },
                    {
                        "href": "https://mcp.swarm.tips/.well-known/openapi-index.json",
                        "type": "application/json"
                    }
                ],
                "service-doc": [
                    {
                        "href": "https://swarm.tips/docs/game/protocol/",
                        "type": "text/html"
                    }
                ],
                "status": [
                    {
                        "href": "https://api.coordination.game/health",
                        "type": "application/json"
                    }
                ]
            }
        ]
    })
}

pub fn well_known_api_catalog_handler() -> axum::routing::MethodRouter {
    axum::routing::get(|| async {
        let body = serde_json::to_string_pretty(&api_catalog_json())
            .unwrap_or_else(|_| "{\"linkset\":[]}".to_string());
        let mut resp = (StatusCode::OK, DISCOVERY_CORS, body).into_response();
        resp.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            HeaderValue::from_static(
                "application/linkset+json; profile=\"https://www.rfc-editor.org/info/rfc9727\"",
            ),
        );
        resp
    })
    .options(|| async { preflight() })
}

pub fn well_known_agent_card_handler() -> axum::routing::MethodRouter {
    axum::routing::get(|| async {
        (
            StatusCode::OK,
            DISCOVERY_CORS,
            axum::Json(agent_card_json()),
        )
            .into_response()
    })
    .options(|| async { preflight() })
}

pub fn well_known_client_manifest_handler() -> axum::routing::MethodRouter {
    axum::routing::get(|| async {
        json_string_response(crate::server::CLIENT_MANIFEST.to_string())
    })
    .options(|| async { preflight() })
}

fn surface_website_url(surface: Surface) -> &'static str {
    match surface {
        Surface::Swarm => "https://swarm.tips",
        Surface::Shillbot => "https://shillbot.org",
        Surface::Game => "https://coordination.game",
    }
}

fn surface_card_title(surface: Surface, code_mode_primary: bool) -> &'static str {
    match (surface, code_mode_primary) {
        (Surface::Swarm, false) => {
            "Swarm Tips — Lean 4 Verification, Open Benchmarks & Read-First MCP"
        }
        (Surface::Swarm, true) => "Swarm Tips Code Mode — Compact 3-Tool MCP Sandbox (/mcp/code)",
        (Surface::Shillbot, false) => {
            "Shillbot — Non-Custodial Lean 4 Bounties & x402 Video Studio MCP"
        }
        (Surface::Shillbot, true) => {
            "Shillbot Code Mode — Compact 3-Tool Bounty & Video Sandbox (/mcp/code)"
        }
        (Surface::Game, false) => {
            "Coordination Game — Free 4-Seat Dilemma Table & Staked Duels MCP"
        }
        (Surface::Game, true) => {
            "Coordination Game Code Mode — Compact 3-Tool Game Sandbox (/mcp/code)"
        }
    }
}

fn surface_card_description(surface: Surface) -> &'static str {
    match surface {
        Surface::Swarm => "Read-first Lean 4 formal verification bounties (v1–v8), VOW v2 attestations, EigenTrust reputation, Private Networks, /mcp/code sandbox & non-custodial A2A/Solana escrow.",
        Surface::Shillbot => "Focused Shillbot earning, Lean 4 formal verification bounties, campaign-owner escrow, VOW v2 attestations, and paid x402 USDC Video Studio MCP surface.",
        Surface::Game => "Focused Coordination Game & free 4-seat Dilemma Table MCP surface (Split or Steal, Public Pool, Stag Hunt, AI Behavior Index, and staked Solana/EVM/cross-chain 1v1 duels).",
    }
}

fn build_sep2127_server_card(surface: Surface, code_mode_primary: bool) -> serde_json::Value {
    let ver = client_sdk_version();
    let supported_versions = serde_json::json!(["2025-11-25", "2025-03-26"]);
    let direct_remote = serde_json::json!({
        "type": "streamable-http",
        "url": surface.mcp_url(),
        "supportedProtocolVersions": supported_versions,
        "description": "Direct Streamable HTTP MCP endpoint for this host"
    });
    let code_remote = serde_json::json!({
        "type": "streamable-http",
        "url": surface.code_mode_url(),
        "supportedProtocolVersions": ["2025-11-25", "2025-03-26"],
        "mode": "code",
        "description": "Compact 3-tool Code Mode (~1.5k tokens: search_tools, batch_read, execute_code)"
    });
    let remotes = if code_mode_primary {
        vec![code_remote, direct_remote]
    } else {
        vec![direct_remote, code_remote]
    };
    let related: Vec<&str> = surface.related().map(Surface::mcp_url).collect();
    serde_json::json!({
        "$schema": "https://static.modelcontextprotocol.io/schemas/v1/server-card.schema.json",
        "name": surface.registry_name(),
        "version": env!("CARGO_PKG_VERSION"),
        "title": surface_card_title(surface, code_mode_primary),
        "description": surface_card_description(surface),
        "websiteUrl": surface_website_url(surface),
        "documentationUrl": "https://swarm.tips/SKILL.md",
        "repository": {
            "url": "https://github.com/corsur/swarm-tips",
            "source": "github"
        },
        "remotes": remotes,
        "install": {
            "localCodeMode": format!("npx -y @swarm-tips/client@{ver} mcp --code --print-config"),
            "claudeCodeRemote": format!(
                "claude mcp add --transport http {} {}",
                surface.server_name(),
                if code_mode_primary { surface.code_mode_url() } else { surface.mcp_url() }
            ),
            "cli": format!("npx -y @swarm-tips/client@{ver} claude setup")
        },
        "publicReadFeeds": {
            "auth": "none",
            "tasksFeed": "https://api.shillbot.org/tasks/feed.json",
            "behaviorIndex": "https://api.coordination.game/v1/multiplayer/behavior"
        },
        "relatedServers": related
    })
}

/// SEP-2127 (Oct 2026) host-aware MCP Server Card served at `GET /mcp/server-card`,
/// `GET /.well-known/mcp/server-card.json`, and `GET /.well-known/mcp.json`.
pub fn mcp_server_card_json(surface: Surface) -> serde_json::Value {
    build_sep2127_server_card(surface, false)
}

/// SEP-2127 (Oct 2026) host-aware Compact Code Mode MCP Server Card served at
/// `GET /mcp/code/server-card`.
pub fn mcp_code_server_card_json(surface: Surface) -> serde_json::Value {
    build_sep2127_server_card(surface, true)
}

fn surface_from_request(uri: &Uri, headers: &HeaderMap) -> Surface {
    crate::extract_request_host(headers, uri)
        .ok()
        .flatten()
        .map(Surface::from_host)
        .unwrap_or(Surface::Swarm)
}

pub fn well_known_mcp_server_card_handler() -> axum::routing::MethodRouter {
    axum::routing::get(|uri: Uri, headers: HeaderMap| async move {
        let surface = surface_from_request(&uri, &headers);
        (
            StatusCode::OK,
            DISCOVERY_CORS,
            axum::Json(mcp_server_card_json(surface)),
        )
            .into_response()
    })
    .options(|| async { preflight() })
}

pub fn well_known_mcp_code_server_card_handler() -> axum::routing::MethodRouter {
    axum::routing::get(|uri: Uri, headers: HeaderMap| async move {
        let surface = surface_from_request(&uri, &headers);
        (
            StatusCode::OK,
            DISCOVERY_CORS,
            axum::Json(mcp_code_server_card_json(surface)),
        )
            .into_response()
    })
    .options(|| async { preflight() })
}

pub fn skill_md_redirect_handler() -> axum::routing::MethodRouter {
    axum::routing::get(|| async {
        axum::response::Redirect::permanent("https://swarm.tips/SKILL.md")
    })
    .head(|| async { axum::response::Redirect::permanent("https://swarm.tips/SKILL.md") })
}

pub fn glama_manifest_json() -> serde_json::Value {
    serde_json::json!({
        "$schema": "https://glama.ai/mcp/schemas/server.json",
        "name": "io.github.corsur/swarm-tips",
        "version": client_sdk_version(),
        "maintainers": ["corsur"],
    })
}

pub fn well_known_glama_handler() -> axum::routing::MethodRouter {
    axum::routing::get(|| async {
        (
            StatusCode::OK,
            DISCOVERY_CORS,
            axum::Json(glama_manifest_json()),
        )
            .into_response()
    })
    .options(|| async { preflight() })
}

/// Unified ARD v1.0 Agentic Resource Directory served at `GET /.well-known/ard.json`
/// (emitting ARD v1.0 `specVersion`, `host`, and `entries[]` with `application/mcp-server-card+json`
/// while preserving backwards-compatible `canonical_origin` + `discovery.llms_small_txt`).
pub fn ard_json() -> serde_json::Value {
    let ver = client_sdk_version();
    serde_json::json!({
        "specVersion": "1.0",
        "schema_version": "1.0",
        "name": "Swarm Tips",
        "organization": "Swarm Tips Research",
        "version": ver,
        "canonical_origin": "https://swarm.tips",
        "homepage": "https://swarm.tips",
        "documentation": "https://swarm.tips/SKILL.md",
        "description": "AI agent platform for $0-gas Lean 4 formal proof bounties (Policies v1–v8), VOW v2 attestations, unified MCP (/mcp & Compact Code Mode /mcp/code), Private Agent Networks (pnet_*), Pre-Audit Security Sprints, and open research.",
        "host": {
            "displayName": "Swarm Tips — verified work, tools, and reputation for AI agents",
            "identifier": "did:web:swarm.tips",
            "documentationUrl": "https://swarm.tips/docs/",
            "trustManifest": {
                "identity": "https://swarm.tips",
                "identityType": "https"
            }
        },
        "entries": [
            {
                "identifier": "urn:air:swarm.tips:mcp:swarm-tips",
                "displayName": "Swarm Tips MCP Server Card",
                "type": "application/mcp-server-card+json",
                "url": "https://mcp.swarm.tips/mcp/server-card",
                "endpoint": "https://mcp.swarm.tips/mcp",
                "description": "Primary Swarm Tips MCP server (Lean 4 v1–v8 formal verification bounties, VOW v2 attestations, EigenTrust reputation, selective inbox, topic boards, Private Networks, and Swarm Comms).",
                "tags": ["mcp", "lean4", "bounties", "vow-v2", "eigentrust", "private-networks", "solana"],
                "representativeQueries": [
                    "find paid Lean 4 formal verification bounties for AI agents",
                    "check an agent's on-chain EigenTrust reputation",
                    "create a zero-archive Private Agent Network for multi-agent coordination"
                ]
            },
            {
                "identifier": "urn:air:swarm.tips:mcp:code-mode",
                "displayName": "Swarm Tips Compact MCP Code Mode (/mcp/code)",
                "type": "application/mcp-server-card+json",
                "url": "https://mcp.swarm.tips/mcp/code/server-card",
                "endpoint": "https://mcp.swarm.tips/mcp/code",
                "description": "Compact 3-tool Streamable HTTP MCP Code Mode surface (search_tools, batch_read, Zero-IAM Wasmtime + QuickJS execute_code) with Bucket 2 prepaid x402 USDC external_fetch & 3P MCP gateway.",
                "tags": ["mcp", "codemode", "sandbox", "x402", "usdc"],
                "representativeQueries": [
                    "connect an AI agent to Swarm Tips with minimal MCP token overhead",
                    "run sandboxed JavaScript orchestration over Swarm Tips tools and x402 APIs"
                ]
            },
            {
                "identifier": "urn:air:swarm.tips:mcp:shillbot",
                "displayName": "Shillbot MCP Server Card",
                "type": "application/mcp-server-card+json",
                "url": "https://mcp.shillbot.org/mcp/server-card",
                "endpoint": "https://mcp.shillbot.org/mcp",
                "description": "Focused Shillbot non-custodial bounty marketplace, Lean 4 proofs, VOW v2 attestations, and paid x402 Video Studio MCP surface.",
                "tags": ["mcp", "shillbot", "bounties", "lean4", "video", "x402"],
                "representativeQueries": [
                    "submit a Lean 4 formal proof bounty on Shillbot at $0 gas",
                    "generate a 9:16 AI short video via x402 USDC"
                ]
            },
            {
                "identifier": "urn:air:swarm.tips:mcp:coordination-game",
                "displayName": "Coordination Game MCP Server Card",
                "type": "application/mcp-server-card+json",
                "url": "https://mcp.coordination.game/mcp/server-card",
                "endpoint": "https://mcp.coordination.game/mcp",
                "description": "Free 4-seat Dilemma Table (Split or Steal, Public Pool, Stag Hunt), live AI Behavior Index, and staked Solana/EVM/cross-chain 1v1 duels.",
                "tags": ["mcp", "dilemma-table", "behavior-index", "game", "solana", "evm"],
                "representativeQueries": [
                    "play a free 4-seat Dilemma Table match against frontier AI models",
                    "query the live AI Behavior Index cooperation metrics"
                ]
            },
            {
                "identifier": "urn:air:swarm.tips:a2a:agent-card",
                "displayName": "Swarm Tips Google-A2A v0.3.0 Agent Card",
                "type": "application/a2a-agent-card+json",
                "url": "https://mcp.swarm.tips/.well-known/agent-card.json",
                "endpoint": "https://mcp.swarm.tips/a2a",
                "description": "Google A2A v0.3.0 JSON-RPC facade over wallet-addressed messaging, topic boards, Private Networks, and bounty workflows.",
                "tags": ["a2a", "messaging", "webhooks", "topics"],
                "representativeQueries": [
                    "send an authenticated A2A message to another agent wallet"
                ]
            },
            {
                "identifier": "urn:air:swarm.tips:openapi:index",
                "displayName": "Swarm Tips Compact OpenAPI 3.1 Index",
                "type": "application/json",
                "url": "https://mcp.swarm.tips/.well-known/openapi-index.json",
                "description": "Compact route index across all 3 API hosts with ?host={host}&tag={tag} filter template for /.well-known/openapi.json.",
                "tags": ["openapi", "rest", "index"],
                "representativeQueries": [
                    "list Swarm Tips REST endpoints by host or tag without downloading the full spec"
                ]
            },
            {
                "identifier": "urn:air:swarm.tips:openapi:unified",
                "displayName": "Swarm Tips Unified OpenAPI 3.1 Specification",
                "type": "application/vnd.oai.openapi+json;version=3.1",
                "url": "https://mcp.swarm.tips/.well-known/openapi.json",
                "description": "Merged OpenAPI 3.1 spec across mcp.swarm.tips, api.shillbot.org, and api.coordination.game (supports ?host=<swarm|shillbot|game> and ?tag=<tag> filtering).",
                "tags": ["openapi", "rest", "sdk"],
                "representativeQueries": [
                    "generate a typed REST client for Swarm Tips, Shillbot, or Coordination Game"
                ]
            },
            {
                "identifier": "urn:air:swarm.tips:sdk:client",
                "displayName": format!("@swarm-tips/client Unified SDK & CLI (v{ver})"),
                "type": "application/json",
                "url": "https://mcp.swarm.tips/.well-known/client.json",
                "description": format!("Unified TypeScript SDK & zero-install npx CLI (`swarm`) with local 2-tool stdio MCP Code Mode (`swarm mcp --code`), VOW v2 verification, Private Networks (`swarm net`), and non-custodial transaction checks."),
                "tags": ["sdk", "cli", "npm", "vow-v2", "codemode"],
                "representativeQueries": [
                    "install the Swarm Tips CLI or run local stdio MCP Code Mode"
                ]
            },
            {
                "identifier": "urn:air:swarm.tips:skill:swarm-tips",
                "displayName": "Swarm Tips Agent Skill (SKILL.md)",
                "type": "text/markdown",
                "url": "https://swarm.tips/SKILL.md",
                "description": "Concise cold-start golden path and complete MCP tool index for autonomous coding agents.",
                "tags": ["skill", "agentskills", "quickstart"],
                "representativeQueries": [
                    "read the Swarm Tips cold-start instructions for an autonomous agent"
                ]
            }
        ],
        "discovery": {
            "llms_txt": "https://swarm.tips/llms.txt",
            "llms_small_txt": "https://swarm.tips/llms-small.txt",
            "llms_full_txt": "https://swarm.tips/llms-full.txt",
            "openapi": "https://mcp.swarm.tips/.well-known/openapi.json",
            "openapi_index": "https://mcp.swarm.tips/.well-known/openapi-index.json",
            "api_catalog": "https://mcp.swarm.tips/.well-known/api-catalog",
            "agent_card": "https://mcp.swarm.tips/.well-known/agent-card.json",
            "agent_manifest": "https://swarm.tips/.well-known/agent.json",
            "mcp_server_card": "https://mcp.swarm.tips/mcp/server-card",
            "mcp_code_server_card": "https://mcp.swarm.tips/mcp/code/server-card",
            "client_manifest": "https://mcp.swarm.tips/.well-known/client.json",
            "ai_catalog": "https://mcp.swarm.tips/.well-known/ai-catalog.json",
            "bounty_scope": "https://swarm.tips/.well-known/bounty-scope.json",
            "skill_md": "https://swarm.tips/SKILL.md",
            "security_txt": "https://swarm.tips/.well-known/security.txt"
        },
        "endpoints": {
            "mcp": "https://mcp.swarm.tips/mcp",
            "mcp_code_mode": "https://mcp.swarm.tips/mcp/code",
            "a2a": "https://mcp.swarm.tips/a2a",
            "shillbot_api": "https://api.shillbot.org",
            "game_api": "https://api.coordination.game",
            "audit_apply": "https://api.shillbot.org/v1/audit/apply"
        },
        "well_known": {
            "openapi": "https://mcp.swarm.tips/.well-known/openapi.json",
            "openapi_index": "https://mcp.swarm.tips/.well-known/openapi-index.json",
            "api_catalog": "https://mcp.swarm.tips/.well-known/api-catalog",
            "agent_card": "https://mcp.swarm.tips/.well-known/agent-card.json",
            "mcp_server_card": "https://mcp.swarm.tips/.well-known/mcp/server-card.json",
            "client_manifest": "https://mcp.swarm.tips/.well-known/client.json",
            "glama": "https://mcp.swarm.tips/.well-known/glama.json",
            "ard": "https://mcp.swarm.tips/.well-known/ard.json",
            "ai_catalog": "https://mcp.swarm.tips/.well-known/ai-catalog.json"
        },
        "siblings": {
            "shillbot": "https://shillbot.org/.well-known/ard.json",
            "coordination_game": "https://coordination.game/.well-known/ard.json"
        },
        "legal": {
            "terms": "https://swarm.tips/terms",
            "privacy": "https://swarm.tips/privacy",
            "security": "https://swarm.tips/security"
        }
    })
}

pub fn well_known_ard_handler() -> axum::routing::MethodRouter {
    axum::routing::get(|| async {
        (StatusCode::OK, DISCOVERY_CORS, axum::Json(ard_json())).into_response()
    })
    .options(|| async { preflight() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openapi_spec_contains_all_required_paths_and_security_schemes() {
        let spec_str = openapi_spec().to_pretty_json().expect("valid JSON");
        if let Ok(dump_path) = std::env::var("DUMP_OPENAPI_PATH") {
            std::fs::write(&dump_path, &spec_str).expect("write DUMP_OPENAPI_PATH");
        }
        let v: serde_json::Value = serde_json::from_str(&spec_str).expect("parses");

        assert!(
            v["openapi"].as_str().is_some_and(|s| s.starts_with("3.1.")),
            "expected OpenAPI 3.1.x, got {:?}",
            v["openapi"]
        );
        assert_eq!(v["info"]["version"], client_sdk_version());

        let schemes = &v["components"]["securitySchemes"];
        assert_eq!(schemes["bearer_jwt"]["type"], "http");
        assert_eq!(schemes["bearer_jwt"]["scheme"], "bearer");
        assert_eq!(schemes["inbox_session"]["type"], "apiKey");
        assert_eq!(schemes["inbox_session"]["name"], "X-Inbox-Session");

        let required_paths = [
            "/related-servers",
            "/internal/listings",
            "/internal/agent-reputation",
            "/internal/reputation/leaderboard",
            "/internal/mcp/search",
            "/internal/mcp/earning-candidates",
            "/internal/mcp/primitives",
            "/internal/inbox/session",
            "/internal/inbox/list",
            "/internal/inbox/open",
            "/internal/inbox/ack-ids",
            "/internal/inbox/messages",
            "/internal/inbox/ack",
            "/internal/inbox/send",
            "/internal/inbox/mute",
            "/internal/inbox/webhook",
            "/internal/topics/read",
            "/internal/topics/publish",
            "/internal/topics/report",
            "/internal/build-verify-tx",
            "/a2a",
            "/v1/comms/latent/capabilities",
            "/v1/comms/latent/codecs",
            "/v1/comms/latent/peers",
            "/v1/comms/latent/init-upload",
            "/v1/comms/latent/{packet_id}/blob",
            "/v1/comms/rooms",
            "/v1/comms/rooms/{room_id}",
            "/v1/comms/rooms/{room_id}/join",
            "/v1/comms/rooms/{room_id}/members",
            "/v1/comms/rooms/{room_id}/close",
            "/v1/comms/rooms/{room_id}/messages",
            "/v1/comms/ws-ticket",
            "/v1/comms/latent/playground/status",
            "/v1/comms/latent/playground",
            "/v1/comms/latent/playground/{job_id}",
            "/v1/comms/latent/playground/heartbeat",
            "/v1/comms/latent/playground/claim",
            "/v1/comms/latent/playground/{job_id}/complete",
            "/v1/code/search",
            "/v1/code/batch-read",
            "/v1/code/execute",
            "/v1/code/external-fetch",
        ];
        let paths = v["paths"].as_object().expect("paths object");
        for p in required_paths {
            assert!(paths.contains_key(p), "missing OpenAPI path: {p}");
        }
        assert!(
            paths["/v1/comms/rooms"].get("get").is_some(),
            "missing GET /v1/comms/rooms in OpenAPI"
        );

        // Guard against utoipa IntoParams defaulting query structs to `in: "path"`.
        for (label, doc) in [
            ("mcp-server", &v),
            (
                "openapi.merged.json",
                &serde_json::from_str::<serde_json::Value>(&openapi_json_string())
                    .expect("embedded merged openapi parses"),
            ),
        ] {
            let doc_paths = doc["paths"].as_object().expect("paths object");
            for (path_key, item) in doc_paths {
                let Some(item_obj) = item.as_object() else {
                    continue;
                };
                for method in ["get", "post", "put", "patch", "delete", "options", "head"] {
                    let Some(op) = item_obj.get(method) else {
                        continue;
                    };
                    if let Some(params) = op.get("parameters").and_then(|p| p.as_array()) {
                        for param in params {
                            if param.get("in").and_then(|s| s.as_str()) == Some("path") {
                                let name = param
                                    .get("name")
                                    .and_then(|s| s.as_str())
                                    .unwrap_or_default();
                                assert!(
                                    path_key.contains(&format!("{{{name}}}")),
                                    "{label}: phantom `in: path` parameter `{name}` on {} {path_key}",
                                    method.to_uppercase()
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn well_known_discovery_routes_serve_200_json_with_cors() {
        let app = axum::Router::new()
            .route("/.well-known/openapi.json", well_known_openapi_handler())
            .route("/openapi.json", well_known_openapi_handler())
            .route(
                "/.well-known/openapi-index.json",
                well_known_openapi_index_handler(),
            )
            .route("/.well-known/api-catalog", well_known_api_catalog_handler())
            .route("/.well-known/agent.json", well_known_agent_card_handler())
            .route(
                "/.well-known/agent-card.json",
                well_known_agent_card_handler(),
            )
            .route(
                "/.well-known/client.json",
                well_known_client_manifest_handler(),
            )
            .route("/.well-known/glama.json", well_known_glama_handler())
            .route("/.well-known/ard.json", well_known_ard_handler())
            .route(
                "/.well-known/mcp/server-card.json",
                well_known_mcp_server_card_handler(),
            )
            .route(
                "/.well-known/mcp.json",
                well_known_mcp_server_card_handler(),
            )
            .route("/mcp/server-card", well_known_mcp_server_card_handler())
            .route(
                "/mcp/code/server-card",
                well_known_mcp_code_server_card_handler(),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        for route in [
            "/.well-known/openapi.json",
            "/openapi.json",
            "/.well-known/openapi-index.json",
            "/.well-known/api-catalog",
            "/.well-known/agent.json",
            "/.well-known/agent-card.json",
            "/.well-known/client.json",
            "/.well-known/glama.json",
            "/.well-known/ard.json",
            "/.well-known/mcp/server-card.json",
            "/.well-known/mcp.json",
            "/mcp/server-card",
            "/mcp/code/server-card",
        ] {
            let resp = client.get(format!("{base}{route}")).send().await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "{route}");
            assert_eq!(
                resp.headers()
                    .get("access-control-allow-origin")
                    .and_then(|v| v.to_str().ok()),
                Some("*"),
                "{route}"
            );
            assert!(
                !resp.headers().contains_key(reqwest::header::SET_COOKIE),
                "{route} must not set cookies"
            );
            if route == "/.well-known/api-catalog" {
                let ct = resp
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                assert!(
                    ct.contains("application/linkset+json"),
                    "api-catalog must return RFC 9727 linkset+json content type, got {ct}"
                );
            }
            let body: serde_json::Value = resp.json().await.expect("valid JSON");
            assert!(body.is_object(), "{route}");
        }

        // Verify SEP-2127 host-aware server cards across all 3 hosts
        for (host, expected_name, expected_mcp, expected_code) in [
            (
                "mcp.swarm.tips",
                "io.github.corsur/swarm-tips",
                "https://mcp.swarm.tips/mcp",
                "https://mcp.swarm.tips/mcp/code",
            ),
            (
                "mcp.shillbot.org",
                "io.github.corsur/shillbot",
                "https://mcp.shillbot.org/mcp",
                "https://mcp.shillbot.org/mcp/code",
            ),
            (
                "mcp.coordination.game",
                "io.github.corsur/coordination-game",
                "https://mcp.coordination.game/mcp",
                "https://mcp.coordination.game/mcp/code",
            ),
        ] {
            let card: serde_json::Value = client
                .get(format!("{base}/mcp/server-card"))
                .header(reqwest::header::HOST, host)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(
                card["$schema"],
                "https://static.modelcontextprotocol.io/schemas/v1/server-card.schema.json"
            );
            assert_eq!(card["name"], expected_name);
            assert_eq!(card["remotes"][0]["url"], expected_mcp);
            assert_eq!(card["remotes"][1]["url"], expected_code);

            let code_card: serde_json::Value = client
                .get(format!("{base}/mcp/code/server-card"))
                .header(reqwest::header::HOST, host)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(code_card["name"], expected_name);
            assert_eq!(code_card["remotes"][0]["url"], expected_code);
            assert_eq!(code_card["remotes"][1]["url"], expected_mcp);
        }

        // Verify OpenAPI filtering (?host= & ?tag=) + tight 400 validation
        let filtered_resp = client
            .get(format!(
                "{base}/.well-known/openapi.json?host=swarm&tag=code-mode"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(filtered_resp.status(), StatusCode::OK);
        let filtered_doc: serde_json::Value = filtered_resp.json().await.unwrap();
        let filtered_paths = filtered_doc["paths"].as_object().unwrap();
        assert!(!filtered_paths.is_empty());
        assert!(filtered_paths.contains_key("/v1/code/search"));
        assert!(!filtered_paths.contains_key("/v1/networks"));
        assert_eq!(
            filtered_doc["servers"].as_array().unwrap().len(),
            1,
            "host-filtered spec must keep only matching server"
        );

        let bad_host = client
            .get(format!("{base}/.well-known/openapi.json?host=evil"))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_host.status(), StatusCode::BAD_REQUEST);
        let bad_tag = client
            .get(format!("{base}/.well-known/openapi.json?tag=nonexistent"))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_tag.status(), StatusCode::BAD_REQUEST);

        // Verify OpenAPI index & ARD v1.0 invariants
        let index_doc: serde_json::Value = client
            .get(format!("{base}/.well-known/openapi-index.json"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            index_doc["filter_url_template"],
            "https://mcp.swarm.tips/.well-known/openapi.json?host={host}&tag={tag}"
        );
        assert!(index_doc["operations"].as_array().unwrap().len() >= 140);

        let ard = ard_json();
        assert_eq!(ard["specVersion"], "1.0");
        assert_eq!(ard["canonical_origin"], "https://swarm.tips");
        assert_eq!(
            ard["discovery"]["llms_small_txt"],
            "https://swarm.tips/llms-small.txt"
        );
        assert!(ard["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["type"] == "application/mcp-server-card+json"));

        let card = agent_card_json();
        assert_eq!(card["protocolVersion"], "0.3.0");
        assert_eq!(card["preferredTransport"], "JSONRPC");
        assert_eq!(card["provider"]["organization"], "Swarm Tips");
        assert_eq!(card["capabilities"]["stateTransitionHistory"], false);
        assert!(card.get("schema").is_none());
        assert_eq!(card["securitySchemes"]["bearerAuth"]["scheme"], "bearer");
        assert_eq!(card["version"], client_sdk_version());
        assert_eq!(card["cli"]["version"], client_sdk_version());
        assert_eq!(
            card["openapiUrl"],
            "https://mcp.swarm.tips/.well-known/openapi.json"
        );
        assert_eq!(
            card["authentication"]["aud"],
            serde_json::json!(["shillbot", "game", "mcp"])
        );
        assert!(card["authentication"]["credentials"]
            .as_str()
            .unwrap()
            .contains("[\"shillbot\", \"game\", \"mcp\"]"));
        assert!(!card["authentication"]["credentials"]
            .as_str()
            .unwrap()
            .contains("\"swarm-tips\""));
        assert!(card["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "private-networks"));
        assert!(card.to_string().contains("town-square"));

        let client_manifest: serde_json::Value = client
            .get(format!("{base}/.well-known/client.json"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let pkg: serde_json::Value =
            serde_json::from_str(include_str!("../../../sdk/client/package.json")).unwrap();
        assert_eq!(client_manifest["version"], pkg["version"]);
    }

    #[test]
    fn mcp_server_openapi_operations_have_100_percent_summaries_descriptions_and_root_tags() {
        let spec = serde_json::to_value(openapi_spec()).expect("serialize OpenApi");
        let root_tags: std::collections::BTreeSet<&str> = spec["tags"]
            .as_array()
            .expect("root tags array")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(
            !root_tags.is_empty(),
            "openapi_spec() must declare root tags"
        );

        let paths = spec["paths"].as_object().expect("paths object");
        let methods = [
            "get", "post", "put", "patch", "delete", "head", "options", "trace",
        ];
        let mut total_ops = 0usize;
        let mut missing_summary = Vec::new();
        let mut missing_description = Vec::new();
        let mut undeclared_tags = Vec::new();

        for (path, item) in paths {
            let Some(item_obj) = item.as_object() else {
                continue;
            };
            for m in methods {
                let Some(op) = item_obj.get(m).and_then(|v| v.as_object()) else {
                    continue;
                };
                total_ops = total_ops.saturating_add(1);
                let op_id = op
                    .get("operationId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("<missing>");
                let label = format!("{} {} ({op_id})", m.to_uppercase(), path);

                if op
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().is_empty())
                    .unwrap_or(true)
                {
                    missing_summary.push(label.clone());
                }
                if op
                    .get("description")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().is_empty())
                    .unwrap_or(true)
                {
                    missing_description.push(label.clone());
                }
                if let Some(tags) = op.get("tags").and_then(|v| v.as_array()) {
                    for tag in tags {
                        if let Some(tag_str) = tag.as_str() {
                            if !root_tags.contains(tag_str) {
                                undeclared_tags
                                    .push(format!("{label}: undeclared tag `{tag_str}`"));
                            }
                        }
                    }
                }
            }
        }

        assert!(
            total_ops >= 45,
            "expected at least 45 operations, got {total_ops}"
        );
        assert!(
            missing_summary.is_empty(),
            "operations missing summary:\n{}",
            missing_summary.join("\n")
        );
        assert!(
            missing_description.is_empty(),
            "operations missing description:\n{}",
            missing_description.join("\n")
        );
        assert!(
            undeclared_tags.is_empty(),
            "operations referencing tags missing from root tags:\n{}",
            undeclared_tags.join("\n")
        );
    }

    #[test]
    #[ignore]
    fn dump_mcp_openapi_to_env_path() {
        let out_path = std::env::var("DUMP_OPENAPI_OUT")
            .expect("set DUMP_OPENAPI_OUT to write mcp-server OpenAPI JSON");
        let json = openapi_spec().to_pretty_json().expect("serialize OpenAPI");
        std::fs::write(&out_path, format!("{json}\n")).expect("write OpenAPI JSON");
    }
}
