//! Unified `/v1/comms/*` HTTP & WebSocket transport layer for `mcp-server`.
//!
//! Thin transport adapter over [`crate::comms::CommsService`] — every quota,
//! consent, codec, `safetensors`, and access-control invariant lives in
//! `comms.rs`. Supports:
//! - `POST /v1/comms/latent/capabilities` & `GET /v1/comms/latent/capabilities`
//! - `GET  /v1/comms/latent/peers?wallet=&codec_id=&anchor_family=`
//! - `POST /v1/comms/latent/init-upload`
//! - `GET  /v1/comms/latent/{packet_id}/blob` (authenticated `<= 4 MiB` streaming download, 30s timeout)
//! - `GET  /v1/comms/latent/playground/status` & `POST /v1/comms/latent/playground`
//! - `GET  /v1/comms/latent/playground/{job_id}?wait_ms=` (0..=15000ms long-poll)
//! - `POST /v1/comms/latent/playground/heartbeat`, `POST /v1/comms/latent/playground/claim`, `POST /v1/comms/latent/playground/{job_id}/complete`
//! - `POST /v1/comms/rooms`, `GET /v1/comms/rooms`, & `GET /v1/comms/rooms/{room_id}`
//! - `POST /v1/comms/rooms/{room_id}/members` & `POST /v1/comms/rooms/{room_id}/close`
//! - `POST /v1/comms/rooms/{room_id}/messages` (Text or LatentPacket)
//! - `GET  /v1/comms/rooms/{room_id}/messages?after=&limit=&wait_ms=` (0..=20000ms long-poll + echoed cursor)
//! - `POST /v1/comms/ws-ticket` (30s single-use WS ticket — eliminates JWT-in-URL proxy log leaks)
//! - `GET  /v1/comms/ws?ticket=` (60-slot lifetime semaphore returning `429`, `Subscribed` ack, close `4008` on overflow)

use crate::comms::{
    CommsError, CommsService, CreateRoomRequest, InitLatentUploadRequest, SendLatentMessageRequest,
    SendRoomTextRequest, SetLatentCapabilitiesRequest,
};
use crate::comms_playground::{
    PlaygroundCompleteRequest, PlaygroundError, PlaygroundHeartbeatRequest,
    PlaygroundSubmitRequest, PLAYGROUND_MAX_INPUT_BYTES, PLAYGROUND_MAX_RAW_COMPLETE_BYTES,
    PLAYGROUND_MAX_RAW_HEARTBEAT_BYTES, PLAYGROUND_MAX_RAW_SUBMIT_BYTES, PLAYGROUND_MAX_WAIT_MS,
};
use crate::inbox;
use crate::inbox_http::INBOX_SESSION_HEADER;
use crate::session_binding::McpSessionBinding;
use axum::body::Body;
use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message as WsMsg, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use futures_util::{Future, SinkExt, Stream, StreamExt};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use swarm_comms::{BlobError, BlobStream, HubFrame, RoomMember, MAX_TEXT_BYTES};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

type HmacSha256 = Hmac<Sha256>;

/// Hard cap on simultaneous `/v1/comms/ws` WebSocket connections held across
/// the lifetime of each socket so `/v1/comms/ws` can never starve HTTP APIs on
/// a single Cloud Run pod (P0 #7). Excess callers get `429 Too Many Requests`.
pub const MAX_COMMS_WS_CONNECTIONS: usize = 60;
/// Shared lane capacity on `/v1/comms/ws` (`P1-09`: 40 shared + 20 reserved Reputable = 60).
pub const MAX_COMMS_WS_SHARED_CONNECTIONS: usize = 40;
/// Reserved Reputable-only lane capacity on `/v1/comms/ws` (`P1-09`).
pub const MAX_COMMS_WS_REPUTABLE_RESERVED_CONNECTIONS: usize = 20;
/// Max simultaneous active `/v1/comms/ws` connections per wallet (`P1-09`).
pub const MAX_COMMS_WS_PER_WALLET: usize = 2;
/// Max simultaneous active `/v1/comms/ws` connections per `/24` IPv4 (or `/48` IPv6) cluster (`P1-09`).
pub const MAX_COMMS_WS_PER_IP_CLUSTER: usize = 6;
/// Periodic server-initiated WebSocket `Ping` interval (`S09b-P1-02`): keeps GCP
/// GFE / NAT connections alive and probes client liveness.
pub const WS_SERVER_PING_INTERVAL_SECS: u64 = 25;
/// Hard idle/Pong disconnect timeout on `/v1/comms/ws` (`S09b-P1-02`): reclaims
/// `ws_sem` slots from silent zombie sockets so 60 idle sockets cannot DoS the pool.
pub const WS_IDLE_TIMEOUT_SECS: u64 = 60;

/// Single-use WebSocket ticket validity window (`POST /v1/comms/ws-ticket`).
pub const WS_TICKET_TTL_SECS: u64 = chain_registry::platform_constants::WS_TICKET_TTL_SECS;
/// Sliding-window per-wallet issuance cap on `POST /v1/comms/ws-ticket` (MED-14).
pub const WS_TICKET_ISSUANCE_WINDOW_SECS: u64 = 60;
pub const MAX_WS_TICKETS_PER_WALLET_PER_MIN: usize = 20;
const WS_TICKET_PREFIX: &str = "wst1";
const WS_TICKET_REPLAYS_COLLECTION: &str = "ws_ticket_replays";
const MAX_WS_TICKET_BUCKETS: usize = 2_048;
const MAX_LOCAL_WS_TICKET_REPLAYS: usize = 4_096;

/// Hard wall-clock timeout for streaming a `<= 4 MiB` latent blob download so
/// slow-loris readers cannot hold `MAX_CONCURRENT_BLOB_DOWNLOADS = 8` permits (P0 #10).
pub const BLOB_DOWNLOAD_TIMEOUT_SECS: u64 = 30;

/// Maximum server-side HTTP long-poll wait for `GET /v1/comms/rooms/{id}/messages?wait_ms=` (P0 #14).
pub const MAX_LONG_POLL_WAIT_MS: u64 = 20_000;

/// Hard concurrency cap on simultaneous `GET /v1/comms/rooms/{id}/messages?wait_ms>0`
/// HTTP long-poll requests (`COMMS-1`). Strictly bounded below `combined-api`'s 64-permit
/// `mcp_requests` semaphore so concurrent 20s long-polls can never starve other HTTP/MCP traffic.
pub const MAX_COMMS_LONG_POLL_CONCURRENT: usize = 16;
/// Max simultaneous active `GET /v1/comms/rooms/{id}/messages?wait_ms>0` long-poll
/// requests per wallet (`COMMS-1`).
pub const MAX_COMMS_LONG_POLL_PER_WALLET: usize = 2;
/// Sliding-window per-wallet and per-`/24` IP-cluster rate limits on
/// `GET /v1/comms/rooms/{id}/messages` (`COMMS-1`).
pub const COMMS_ROOM_MESSAGES_RATE_WINDOW_SECS: u64 = 60;
pub const MAX_COMMS_ROOM_MESSAGES_PER_WALLET_PER_MIN: usize = 120;
pub const MAX_COMMS_ROOM_MESSAGES_PER_IP_CLUSTER_PER_MIN: usize = 240;

/// Hard cap on distinct rooms a single `/v1/comms/ws` connection may subscribe to simultaneously (`COMMS-2`).
pub const MAX_WS_SUBSCRIBED_ROOMS: usize = 32;
/// Per-connection burst and sliding-window caps on WebSocket `subscribe` / `unsubscribe` commands (`COMMS-2`).
pub const WS_CMD_BURST: usize = 10;
pub const WS_CMD_MAX_PER_MIN: usize = 20;
pub const WS_CMD_WINDOW_SECS: u64 = 60;

/// WebSocket close code sent when a slow consumer overflows `PEER_CHANNEL_CAPACITY = 64` (P0 #7).
pub const WS_CLOSE_SLOW_CONSUMER: u16 = 4008;

/// Strict sliding-window IP-cluster limit on public `POST /v1/comms/latent/playground`.
pub const PLAYGROUND_IP_CLUSTER_WINDOW_SECS: u64 = 600;
pub const MAX_PLAYGROUND_SUBMITS_PER_IP_CLUSTER: usize = 12;
const MAX_PLAYGROUND_IP_BUCKETS: usize = 4_096;

/// Hard concurrency cap and sliding-window IP-cluster limit on public
/// `GET /v1/comms/latent/playground/{job_id}` long-poll requests (HIGH-20 / E5-1).
/// Strictly bounded below `combined-api`'s 64-permit `mcp_requests` semaphore
/// so concurrent playground long-polls can never starve `POST /complete` or authenticated MCP traffic.
pub const MAX_PLAYGROUND_CONCURRENT_POLLS: usize = 16;
pub const PLAYGROUND_POLL_IP_WINDOW_SECS: u64 = 60;
pub const MAX_PLAYGROUND_POLLS_PER_IP_CLUSTER: usize = 30;

const PLAYGROUND_CORS_HEADERS: [(&str, &str); 5] = [
    ("Access-Control-Allow-Origin", "*"),
    ("Access-Control-Allow-Methods", "GET, POST, OPTIONS"),
    (
        "Access-Control-Allow-Headers",
        "content-type, authorization, x-inbox-session",
    ),
    ("Access-Control-Max-Age", "3600"),
    ("Access-Control-Expose-Headers", "retry-after, x-request-id"),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WsTicketPayload {
    w: String,
    exp: i64,
    jti: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WsTicketReplayDoc {
    jti: String,
    wallet: String,
    used_at: firestore::FirestoreTimestamp,
    expires_at: firestore::FirestoreTimestamp,
}

fn derive_ws_ticket_key(jwt_secret: Option<&str>) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"swarm-comms-ws-ticket-v1:");
    match jwt_secret.map(str::trim).filter(|s| !s.is_empty()) {
        Some(secret) => hasher.update(secret.as_bytes()),
        None => {
            // Ephemeral process-local random secret when JWT_SECRET is unset (local dev/tests).
            hasher.update(uuid::Uuid::new_v4().as_bytes());
            hasher.update(uuid::Uuid::new_v4().as_bytes());
        }
    }
    let digest = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    key
}

fn ip_cluster_key(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            format!("v4:{a}.{b}.{c}.0/24")
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                let [a, b, c, _] = v4.octets();
                format!("v4:{a}.{b}.{c}.0/24")
            } else {
                let s = v6.segments();
                format!("v6:{:x}:{:x}:{:x}::/48", s[0], s[1], s[2])
            }
        }
    }
}

fn extract_client_ip(headers: &HeaderMap) -> Option<IpAddr> {
    api_transport::current_caller()
        .map(|c| c.peer.ip())
        .or_else(|| crate::rate_limit::extract_gcp_lb_client_ip(headers))
}

fn extract_ip_cluster(headers: &HeaderMap) -> Option<String> {
    extract_client_ip(headers).map(ip_cluster_key)
}

/// Lifetime-held guard tracking per-wallet, per-/24 IP-cluster, and shared/reserved
/// lane occupancy for an active `/v1/comms/ws` socket (`P1-09`).
struct WsConnectionGuard {
    _lane_permit: OwnedSemaphorePermit,
    active_by_wallet: Arc<Mutex<HashMap<String, usize>>>,
    wallet_key: String,
    active_by_cluster: Arc<Mutex<HashMap<String, usize>>>,
    cluster_key: Option<String>,
}

impl Drop for WsConnectionGuard {
    fn drop(&mut self) {
        {
            let mut g = self
                .active_by_wallet
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(count) = g.get_mut(&self.wallet_key) {
                if *count <= 1 {
                    g.remove(&self.wallet_key);
                } else {
                    *count = count.saturating_sub(1);
                }
            }
        }
        if let Some(ref cluster) = self.cluster_key {
            let mut g = self
                .active_by_cluster
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(count) = g.get_mut(cluster) {
                if *count <= 1 {
                    g.remove(cluster);
                } else {
                    *count = count.saturating_sub(1);
                }
            }
        }
    }
}

/// RAII guard tracking global (`<= 16`) and per-wallet (`<= 2`) active HTTP long-poll
/// occupancy on `GET /v1/comms/rooms/{id}/messages?wait_ms>0` (`COMMS-1`).
/// Dropping on normal completion, timeout, client disconnect, or panic always releases both slots.
struct CommsLongPollGuard {
    _global_permit: OwnedSemaphorePermit,
    active_by_wallet: Arc<Mutex<HashMap<String, usize>>>,
    wallet_key: String,
}

impl Drop for CommsLongPollGuard {
    fn drop(&mut self) {
        let mut g = self
            .active_by_wallet
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(count) = g.get_mut(&self.wallet_key) {
            if *count <= 1 {
                g.remove(&self.wallet_key);
            } else {
                *count = count.saturating_sub(1);
            }
        }
    }
}

/// Structured WebSocket error frame matching the canonical JSON error envelope while
/// remaining wire-compatible with `HubFrame::Error` consumers (`type: "error"` + `message`).
#[derive(Debug, Serialize)]
struct WsStructuredErrorFrame<'a> {
    #[serde(rename = "type")]
    frame_type: &'static str,
    error: &'a str,
    message: String,
    retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_secs: Option<u64>,
}

/// Per-connection WebSocket `subscribe` / `unsubscribe` command rate limiter (`COMMS-2`):
/// enforces BOTH an instantaneous token-bucket burst cap (default `10`) and a hard sliding
/// window cap (default `20` commands / `60s`) with exact integer nanosecond refill math.
struct WsCommandRateLimiter {
    burst: usize,
    max_per_window: usize,
    window: Duration,
    refill_interval: Duration,
    tokens: usize,
    last_refill: Instant,
    recent: VecDeque<Instant>,
}

impl WsCommandRateLimiter {
    fn new(burst: usize, max_per_window: usize, window: Duration) -> Self {
        Self::new_at(burst, max_per_window, window, Instant::now())
    }

    fn new_at(burst: usize, max_per_window: usize, window: Duration, now: Instant) -> Self {
        let max_per_window = max_per_window.max(1);
        let burst = burst.clamp(1, max_per_window);
        let refill_interval = window
            .checked_div(u32::try_from(max_per_window).unwrap_or(u32::MAX))
            .filter(|d| !d.is_zero())
            .unwrap_or(Duration::from_millis(1));
        Self {
            burst,
            max_per_window,
            window,
            refill_interval,
            tokens: burst,
            last_refill: now,
            recent: VecDeque::with_capacity(max_per_window),
        }
    }

    fn check(&mut self) -> Result<(), u64> {
        self.check_at(Instant::now())
    }

    fn check_at(&mut self, now: Instant) -> Result<(), u64> {
        while let Some(&oldest) = self.recent.front() {
            if now.saturating_duration_since(oldest) >= self.window {
                self.recent.pop_front();
            } else {
                break;
            }
        }
        if self.recent.len() >= self.max_per_window {
            let retry_after = self
                .recent
                .front()
                .map(|&oldest| {
                    let elapsed = now.saturating_duration_since(oldest);
                    let remaining = self.window.saturating_sub(elapsed);
                    let secs = remaining
                        .as_secs()
                        .saturating_add(u64::from(remaining.subsec_nanos() > 0));
                    secs.max(1)
                })
                .unwrap_or(1);
            return Err(retry_after);
        }

        if self.tokens < self.burst {
            let elapsed = now.saturating_duration_since(self.last_refill);
            let interval_ns = self.refill_interval.as_nanos();
            if let Some(steps_u128) = elapsed.as_nanos().checked_div(interval_ns) {
                let added = usize::try_from(steps_u128).unwrap_or(usize::MAX);
                if added > 0 {
                    self.tokens = self.tokens.saturating_add(added).min(self.burst);
                    if self.tokens >= self.burst {
                        self.last_refill = now;
                    } else if let Ok(steps) = u32::try_from(added) {
                        self.last_refill = self
                            .refill_interval
                            .checked_mul(steps)
                            .and_then(|advance| self.last_refill.checked_add(advance))
                            .unwrap_or(now);
                    } else {
                        self.last_refill = now;
                    }
                }
            }
        } else {
            self.last_refill = now;
        }

        if self.tokens == 0 {
            let elapsed = now.saturating_duration_since(self.last_refill);
            let remaining = self.refill_interval.saturating_sub(elapsed);
            let secs = remaining
                .as_secs()
                .saturating_add(u64::from(remaining.subsec_nanos() > 0));
            return Err(secs.max(1));
        }

        if self.tokens == self.burst {
            self.last_refill = now;
        }
        self.tokens = self.tokens.saturating_sub(1);
        self.recent.push_back(now);
        Ok(())
    }
}

pub struct CommsHttpState {
    pub comms: Arc<CommsService>,
    pub networks: Option<Arc<crate::networks::PrivateNetworkService>>,
    pub inbox_session_binding: Arc<McpSessionBinding>,
    pub mcp_session_binding: Arc<McpSessionBinding>,
    pub jwt_secret: Option<String>,
    /// Shared WS connection semaphore (`40` of `60` by default).
    pub ws_sem: Arc<Semaphore>,
    /// Reputable-only reserved WS connection semaphore (`20` of `60` by default, `P1-09`).
    pub ws_reputable_sem: Arc<Semaphore>,
    ws_active_by_wallet: Arc<Mutex<HashMap<String, usize>>>,
    ws_active_by_cluster: Arc<Mutex<HashMap<String, usize>>>,
    ws_ticket_key: [u8; 32],
    ws_ticket_issuance: Mutex<HashMap<String, VecDeque<Instant>>>,
    max_ws_tickets_per_wallet_per_min: usize,
    /// In-memory single-use JTI replay guard used when Firestore is unavailable (tests/local dev).
    ws_ticket_replays: Mutex<HashMap<String, i64>>,
    /// Dedicated HTTP long-poll concurrency semaphore (`MAX_COMMS_LONG_POLL_CONCURRENT = 16`, `COMMS-1`).
    long_poll_sem: Arc<Semaphore>,
    /// Active HTTP long-poll count per canonical wallet (`MAX_COMMS_LONG_POLL_PER_WALLET = 2`, `COMMS-1`).
    long_poll_active_by_wallet: Arc<Mutex<HashMap<String, usize>>>,
    max_long_poll_per_wallet: usize,
    /// Sliding-window per-wallet and per-`/24` IP-cluster rate limiters on `GET /v1/comms/rooms/{id}/messages` (`COMMS-1`).
    room_messages_wallet_limiter: crate::rate_limit::RateLimiter,
    room_messages_ip_limiter: crate::rate_limit::RateLimiter,
    max_room_messages_per_wallet_per_min: usize,
    max_room_messages_per_ip_cluster_per_min: usize,
    /// Per-socket WebSocket subscription and command-rate limits (`COMMS-2`).
    max_ws_subscribed_rooms: usize,
    ws_cmd_burst: usize,
    ws_cmd_max_per_min: usize,
    playground_ip_submits: Mutex<HashMap<String, VecDeque<Instant>>>,
    max_playground_submits_per_ip_cluster: usize,
    playground_poll_sem: Arc<Semaphore>,
    playground_ip_polls: Mutex<HashMap<String, VecDeque<Instant>>>,
    max_playground_polls_per_ip_cluster: usize,
    ws_ping_interval: Duration,
    ws_idle_timeout: Duration,
}

impl CommsHttpState {
    pub fn new(
        comms: Arc<CommsService>,
        inbox_session_binding: Arc<McpSessionBinding>,
        mcp_session_binding: Arc<McpSessionBinding>,
        jwt_secret: Option<String>,
    ) -> Self {
        Self::with_ws_limit(
            comms,
            inbox_session_binding,
            mcp_session_binding,
            jwt_secret,
            MAX_COMMS_WS_CONNECTIONS,
        )
    }

    pub fn with_ws_limit(
        comms: Arc<CommsService>,
        inbox_session_binding: Arc<McpSessionBinding>,
        mcp_session_binding: Arc<McpSessionBinding>,
        jwt_secret: Option<String>,
        max_ws_connections: usize,
    ) -> Self {
        let total = max_ws_connections.max(1);
        let (shared, reserved) = if total == MAX_COMMS_WS_CONNECTIONS {
            (
                MAX_COMMS_WS_SHARED_CONNECTIONS,
                MAX_COMMS_WS_REPUTABLE_RESERVED_CONNECTIONS,
            )
        } else if total <= 2 {
            (total, 0)
        } else {
            let reserved = total / 3;
            (total.saturating_sub(reserved).max(1), reserved)
        };
        Self::with_ws_lane_limits(
            comms,
            inbox_session_binding,
            mcp_session_binding,
            jwt_secret,
            shared,
            reserved,
        )
    }

    pub fn with_ws_lane_limits(
        comms: Arc<CommsService>,
        inbox_session_binding: Arc<McpSessionBinding>,
        mcp_session_binding: Arc<McpSessionBinding>,
        jwt_secret: Option<String>,
        shared_ws_connections: usize,
        reputable_reserved_ws_connections: usize,
    ) -> Self {
        let ws_ticket_key = derive_ws_ticket_key(jwt_secret.as_deref());
        let room_msg_window = Duration::from_secs(COMMS_ROOM_MESSAGES_RATE_WINDOW_SECS);
        Self {
            comms,
            networks: None,
            inbox_session_binding,
            mcp_session_binding,
            jwt_secret,
            ws_sem: Arc::new(Semaphore::new(shared_ws_connections.max(1))),
            ws_reputable_sem: Arc::new(Semaphore::new(reputable_reserved_ws_connections)),
            ws_active_by_wallet: Arc::new(Mutex::new(HashMap::new())),
            ws_active_by_cluster: Arc::new(Mutex::new(HashMap::new())),
            ws_ticket_key,
            ws_ticket_issuance: Mutex::new(HashMap::new()),
            max_ws_tickets_per_wallet_per_min: MAX_WS_TICKETS_PER_WALLET_PER_MIN,
            ws_ticket_replays: Mutex::new(HashMap::new()),
            long_poll_sem: Arc::new(Semaphore::new(MAX_COMMS_LONG_POLL_CONCURRENT)),
            long_poll_active_by_wallet: Arc::new(Mutex::new(HashMap::new())),
            max_long_poll_per_wallet: MAX_COMMS_LONG_POLL_PER_WALLET,
            room_messages_wallet_limiter: crate::rate_limit::RateLimiter::new(
                MAX_COMMS_ROOM_MESSAGES_PER_WALLET_PER_MIN,
                room_msg_window,
            ),
            room_messages_ip_limiter: crate::rate_limit::RateLimiter::new(
                MAX_COMMS_ROOM_MESSAGES_PER_IP_CLUSTER_PER_MIN,
                room_msg_window,
            ),
            max_room_messages_per_wallet_per_min: MAX_COMMS_ROOM_MESSAGES_PER_WALLET_PER_MIN,
            max_room_messages_per_ip_cluster_per_min:
                MAX_COMMS_ROOM_MESSAGES_PER_IP_CLUSTER_PER_MIN,
            max_ws_subscribed_rooms: MAX_WS_SUBSCRIBED_ROOMS,
            ws_cmd_burst: WS_CMD_BURST,
            ws_cmd_max_per_min: WS_CMD_MAX_PER_MIN,
            playground_ip_submits: Mutex::new(HashMap::new()),
            max_playground_submits_per_ip_cluster: MAX_PLAYGROUND_SUBMITS_PER_IP_CLUSTER,
            playground_poll_sem: Arc::new(Semaphore::new(MAX_PLAYGROUND_CONCURRENT_POLLS)),
            playground_ip_polls: Mutex::new(HashMap::new()),
            max_playground_polls_per_ip_cluster: MAX_PLAYGROUND_POLLS_PER_IP_CLUSTER,
            ws_ping_interval: Duration::from_secs(WS_SERVER_PING_INTERVAL_SECS),
            ws_idle_timeout: Duration::from_secs(WS_IDLE_TIMEOUT_SECS),
        }
    }

    pub fn with_networks(mut self, networks: Arc<crate::networks::PrivateNetworkService>) -> Self {
        self.networks = Some(networks);
        self
    }

    /// Acquire both per-wallet (`<= 2`) and global (`<= 16`) non-blocking HTTP long-poll
    /// slots for `GET /v1/comms/rooms/{id}/messages?wait_ms>0` (`COMMS-1`).
    fn try_acquire_long_poll_guard(
        &self,
        wallet: &str,
    ) -> Result<CommsLongPollGuard, (&'static str, String)> {
        let wallet_key = inbox::canonical_identity_key(wallet);
        let mut wallet_guard = self
            .long_poll_active_by_wallet
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let active = wallet_guard.get(&wallet_key).copied().unwrap_or(0);
        if active >= self.max_long_poll_per_wallet {
            return Err((
                "comms_long_poll_saturated",
                format!(
                    "wallet already has {active} active room message long-poll request(s) (max {} per wallet)",
                    self.max_long_poll_per_wallet
                ),
            ));
        }
        let Ok(global_permit) = Arc::clone(&self.long_poll_sem).try_acquire_owned() else {
            return Err((
                "comms_long_poll_saturated",
                format!(
                    "comms room long-poll capacity ({MAX_COMMS_LONG_POLL_CONCURRENT}) reached; retry shortly or subscribe via WebSocket (/v1/comms/ws)"
                ),
            ));
        };
        wallet_guard.insert(wallet_key.clone(), active.saturating_add(1));
        drop(wallet_guard);
        Ok(CommsLongPollGuard {
            _global_permit: global_permit,
            active_by_wallet: Arc::clone(&self.long_poll_active_by_wallet),
            wallet_key,
        })
    }

    /// Enforce sliding-window per-wallet and per-`/24` IP-cluster rate limits on
    /// `GET /v1/comms/rooms/{id}/messages` (`COMMS-1`).
    fn check_room_messages_rate_limit(
        &self,
        wallet: &str,
        headers: &HeaderMap,
    ) -> Result<(), (u64, String)> {
        let wallet_key = format!("comms_msgs_w:{}", inbox::canonical_identity_key(wallet));
        let cluster = extract_ip_cluster(headers).unwrap_or_else(|| "ip:unknown".to_string());
        let ip_key = format!("comms_msgs_ip:{cluster}");

        let wallet_stamp = self
            .room_messages_wallet_limiter
            .check_stamped(&wallet_key)
            .map_err(|retry_after| {
                (
                    retry_after,
                    format!(
                        "room messages wallet rate limit exceeded ({} requests / {}s)",
                        self.max_room_messages_per_wallet_per_min,
                        COMMS_ROOM_MESSAGES_RATE_WINDOW_SECS
                    ),
                )
            })?;
        if let Err(retry_after) = self.room_messages_ip_limiter.check(&ip_key) {
            self.room_messages_wallet_limiter
                .release_entry(&wallet_key, wallet_stamp);
            return Err((
                retry_after,
                format!(
                    "room messages IP cluster `{cluster}` rate limit exceeded ({} requests / {}s)",
                    self.max_room_messages_per_ip_cluster_per_min,
                    COMMS_ROOM_MESSAGES_RATE_WINDOW_SECS
                ),
            ));
        }
        Ok(())
    }

    fn try_acquire_ws_guard(
        &self,
        wallet: &str,
        cluster: Option<String>,
        is_reputable: bool,
    ) -> Result<WsConnectionGuard, (&'static str, String)> {
        // 1. Check per-wallet cap (<= 2) and per-/24 IP-cluster cap (<= 6) BEFORE taking a lane permit.
        let mut wallet_guard = self
            .ws_active_by_wallet
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let wallet_active = wallet_guard.get(wallet).copied().unwrap_or(0);
        if wallet_active >= MAX_COMMS_WS_PER_WALLET {
            return Err((
                "ws_wallet_limit_reached",
                format!(
                    "wallet already has {wallet_active} active comms WebSocket connection(s) (max {MAX_COMMS_WS_PER_WALLET} per wallet)"
                ),
            ));
        }

        let mut cluster_guard = self
            .ws_active_by_cluster
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(ref c) = cluster {
            let cluster_active = cluster_guard.get(c).copied().unwrap_or(0);
            if cluster_active >= MAX_COMMS_WS_PER_IP_CLUSTER {
                return Err((
                    "ws_ip_cluster_limit_reached",
                    format!(
                        "IP cluster already has {cluster_active} active comms WebSocket connections (max {MAX_COMMS_WS_PER_IP_CLUSTER} per /24 cluster)"
                    ),
                ));
            }
        }

        // 2. Acquire shared lane first; Reputable callers fall back to their reserved lane (`P1-09`).
        let lane_permit = match Arc::clone(&self.ws_sem).try_acquire_owned() {
            Ok(p) => p,
            Err(_) if is_reputable => {
                match Arc::clone(&self.ws_reputable_sem).try_acquire_owned() {
                    Ok(p) => p,
                    Err(_) => {
                        return Err((
                        "ws_pool_saturated",
                        format!(
                            "comms WebSocket capacity ({MAX_COMMS_WS_CONNECTIONS}) reached; retry shortly or use GET /v1/comms/rooms/{{id}}/messages?wait_ms=15000"
                        ),
                    ));
                    }
                }
            }
            Err(_) => {
                return Err((
                    "ws_pool_saturated",
                    "comms WebSocket shared pool capacity reached (reserved lane held for Reputable wallets); retry shortly or use GET /v1/comms/rooms/{id}/messages?wait_ms=15000".to_string(),
                ));
            }
        };

        wallet_guard.insert(wallet.to_string(), wallet_active.saturating_add(1));
        if let Some(ref c) = cluster {
            let cur = cluster_guard.get(c).copied().unwrap_or(0);
            cluster_guard.insert(c.clone(), cur.saturating_add(1));
        }
        drop(cluster_guard);
        drop(wallet_guard);

        Ok(WsConnectionGuard {
            _lane_permit: lane_permit,
            active_by_wallet: Arc::clone(&self.ws_active_by_wallet),
            wallet_key: wallet.to_string(),
            active_by_cluster: Arc::clone(&self.ws_active_by_cluster),
            cluster_key: cluster,
        })
    }

    #[cfg(test)]
    pub fn with_ws_timeouts(mut self, ping_interval: Duration, idle_timeout: Duration) -> Self {
        self.ws_ping_interval = ping_interval;
        self.ws_idle_timeout = idle_timeout;
        self
    }

    #[cfg(test)]
    pub fn with_playground_poll_limits(
        mut self,
        max_concurrent_polls: usize,
        max_polls_per_ip_cluster: usize,
    ) -> Self {
        self.playground_poll_sem = Arc::new(Semaphore::new(max_concurrent_polls.max(1)));
        self.max_playground_polls_per_ip_cluster = max_polls_per_ip_cluster.max(1);
        self
    }

    #[cfg(test)]
    pub fn with_room_messages_rate_limits(
        mut self,
        max_per_wallet_per_min: usize,
        max_per_ip_cluster_per_min: usize,
    ) -> Self {
        let window = Duration::from_secs(COMMS_ROOM_MESSAGES_RATE_WINDOW_SECS);
        let w = max_per_wallet_per_min.max(1);
        let ip = max_per_ip_cluster_per_min.max(1);
        self.room_messages_wallet_limiter = crate::rate_limit::RateLimiter::new(w, window);
        self.room_messages_ip_limiter = crate::rate_limit::RateLimiter::new(ip, window);
        self.max_room_messages_per_wallet_per_min = w;
        self.max_room_messages_per_ip_cluster_per_min = ip;
        self
    }

    #[cfg(test)]
    fn check_latent_upload_ip_cluster(
        &self,
        headers: &HeaderMap,
        tier: inbox::SenderTier,
    ) -> Result<(), CommsError> {
        self.comms
            .check_latent_upload_ip_cluster(extract_client_ip(headers), tier)
    }

    fn check_playground_submit_ip_cluster(
        &self,
        headers: &HeaderMap,
    ) -> Result<(), PlaygroundError> {
        let cluster = extract_ip_cluster(headers).unwrap_or_else(|| "ip:unknown".to_string());
        let now = Instant::now();
        let window = Duration::from_secs(PLAYGROUND_IP_CLUSTER_WINDOW_SECS);
        let cutoff = now.checked_sub(window).unwrap_or(now);
        let mut buckets = self
            .playground_ip_submits
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if buckets.len() >= MAX_PLAYGROUND_IP_BUCKETS && !buckets.contains_key(&cluster) {
            buckets.retain(|_, q| {
                while q.front().is_some_and(|t| *t < cutoff) {
                    q.pop_front();
                }
                !q.is_empty()
            });
            if buckets.len() >= MAX_PLAYGROUND_IP_BUCKETS {
                if let Some(oldest_key) = buckets
                    .iter()
                    .min_by_key(|(_, q)| q.back().copied().unwrap_or(cutoff))
                    .map(|(k, _)| k.clone())
                {
                    buckets.remove(&oldest_key);
                }
            }
        }
        let q = buckets.entry(cluster.clone()).or_default();
        while q.front().is_some_and(|t| *t < cutoff) {
            q.pop_front();
        }
        if q.len() >= self.max_playground_submits_per_ip_cluster {
            let retry_after_secs = q
                .front()
                .map(|oldest| {
                    let elapsed = now.saturating_duration_since(*oldest);
                    let remaining = window.saturating_sub(elapsed);
                    let secs = remaining.as_secs();
                    if remaining.subsec_nanos() > 0 {
                        secs.saturating_add(1).max(1)
                    } else {
                        secs.max(1)
                    }
                })
                .unwrap_or(60);
            return Err(PlaygroundError::RateLimited {
                retry_after_secs,
                message: format!(
                    "IP cluster `{cluster}` exceeded {} Live Neuralese Playground requests per {}s",
                    self.max_playground_submits_per_ip_cluster, PLAYGROUND_IP_CLUSTER_WINDOW_SECS
                ),
            });
        }
        q.push_back(now);
        Ok(())
    }

    fn check_playground_poll_ip_cluster(&self, headers: &HeaderMap) -> Result<(), PlaygroundError> {
        let cluster = extract_ip_cluster(headers).unwrap_or_else(|| "ip:unknown".to_string());
        let now = Instant::now();
        let window = Duration::from_secs(PLAYGROUND_POLL_IP_WINDOW_SECS);
        let cutoff = now.checked_sub(window).unwrap_or(now);
        let mut buckets = self
            .playground_ip_polls
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if buckets.len() >= MAX_PLAYGROUND_IP_BUCKETS && !buckets.contains_key(&cluster) {
            buckets.retain(|_, q| {
                while q.front().is_some_and(|t| *t < cutoff) {
                    q.pop_front();
                }
                !q.is_empty()
            });
            if buckets.len() >= MAX_PLAYGROUND_IP_BUCKETS {
                if let Some(oldest_key) = buckets
                    .iter()
                    .min_by_key(|(_, q)| q.back().copied().unwrap_or(cutoff))
                    .map(|(k, _)| k.clone())
                {
                    buckets.remove(&oldest_key);
                }
            }
        }
        let q = buckets.entry(cluster.clone()).or_default();
        while q.front().is_some_and(|t| *t < cutoff) {
            q.pop_front();
        }
        if q.len() >= self.max_playground_polls_per_ip_cluster {
            let retry_after_secs = q
                .front()
                .map(|oldest| {
                    let elapsed = now.saturating_duration_since(*oldest);
                    let remaining = window.saturating_sub(elapsed);
                    let secs = remaining.as_secs();
                    if remaining.subsec_nanos() > 0 {
                        secs.saturating_add(1).max(1)
                    } else {
                        secs.max(1)
                    }
                })
                .unwrap_or(10);
            return Err(PlaygroundError::RateLimited {
                retry_after_secs,
                message: format!(
                    "IP cluster `{cluster}` exceeded {} Live Neuralese Playground poll requests per {}s",
                    self.max_playground_polls_per_ip_cluster, PLAYGROUND_POLL_IP_WINDOW_SECS
                ),
            });
        }
        q.push_back(now);
        Ok(())
    }

    /// Mint a stateless HMAC-SHA256 WebSocket ticket (`wst1.<b64url>.<hmac_hex>`)
    /// verifiable across all Cloud Run replicas sharing `jwt-secret`, bounded by
    /// a per-wallet sliding-window issuance cap (MED-14).
    fn issue_ws_ticket(&self, wallet: &str) -> Result<String, CommsError> {
        let bucket_key = inbox::canonical_identity_key(wallet);
        let now = Instant::now();
        let window = Duration::from_secs(WS_TICKET_ISSUANCE_WINDOW_SECS);
        let cutoff = now.checked_sub(window).unwrap_or(now);
        {
            let mut buckets = self
                .ws_ticket_issuance
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if buckets.len() >= MAX_WS_TICKET_BUCKETS && !buckets.contains_key(&bucket_key) {
                buckets.retain(|_, q| {
                    while q.front().is_some_and(|t| *t < cutoff) {
                        q.pop_front();
                    }
                    !q.is_empty()
                });
                if buckets.len() >= MAX_WS_TICKET_BUCKETS {
                    if let Some(oldest_key) = buckets
                        .iter()
                        .min_by_key(|(_, q)| q.back().copied().unwrap_or(cutoff))
                        .map(|(k, _)| k.clone())
                    {
                        buckets.remove(&oldest_key);
                    }
                }
            }
            let q = buckets.entry(bucket_key).or_default();
            while q.front().is_some_and(|t| *t < cutoff) {
                q.pop_front();
            }
            if q.len() >= self.max_ws_tickets_per_wallet_per_min {
                return Err(CommsError::QuotaExceeded(format!(
                    "ws-ticket issuance rate limit exceeded ({} tickets / {}s)",
                    self.max_ws_tickets_per_wallet_per_min, WS_TICKET_ISSUANCE_WINDOW_SECS
                )));
            }
            q.push_back(now);
        }

        let now_secs = chrono::Utc::now().timestamp();
        let exp = now_secs.saturating_add(WS_TICKET_TTL_SECS as i64);
        let jti = uuid::Uuid::new_v4().simple().to_string();
        let payload = WsTicketPayload {
            w: wallet.to_string(),
            exp,
            jti,
        };
        let payload_json = serde_json::to_vec(&payload)
            .map_err(|e| CommsError::Internal(anyhow::anyhow!("serialize ws ticket: {e}")))?;
        let payload_b64 = URL_SAFE_NO_PAD.encode(payload_json);
        let signing_input = format!("{WS_TICKET_PREFIX}.{payload_b64}");
        let mut mac = HmacSha256::new_from_slice(&self.ws_ticket_key)
            .expect("HMAC-SHA256 accepts 32-byte key");
        mac.update(signing_input.as_bytes());
        let sig_hex = hex::encode(mac.finalize().into_bytes());
        Ok(format!("{signing_input}.{sig_hex}"))
    }

    /// Verify a stateless HMAC-SHA256 WebSocket ticket and check (read-only) that
    /// its `jti` has not already been spent, WITHOUT burning it yet so a transient
    /// `429 ws_pool_saturated` or room-auth failure never destroys a valid ticket.
    async fn verify_ws_ticket_unconsumed(
        &self,
        ticket: &str,
    ) -> Result<WsTicketPayload, CommsError> {
        let mut parts = ticket.split('.');
        let prefix = parts.next().unwrap_or("");
        let payload_b64 = parts.next().unwrap_or("");
        let sig_hex = parts.next().unwrap_or("");
        if prefix != WS_TICKET_PREFIX
            || payload_b64.is_empty()
            || sig_hex.len() != 64
            || parts.next().is_some()
        {
            return Err(CommsError::Unauthorized(
                "invalid, expired, or already-used ws ticket (mint a fresh one via POST /v1/comms/ws-ticket)".into(),
            ));
        }
        let Ok(sig_bytes) = hex::decode(sig_hex) else {
            return Err(CommsError::Unauthorized(
                "invalid ws ticket signature (mint a fresh one via POST /v1/comms/ws-ticket)"
                    .into(),
            ));
        };
        let signing_input = format!("{WS_TICKET_PREFIX}.{payload_b64}");
        let mut mac = HmacSha256::new_from_slice(&self.ws_ticket_key)
            .expect("HMAC-SHA256 accepts 32-byte key");
        mac.update(signing_input.as_bytes());
        if mac.verify_slice(&sig_bytes).is_err() {
            return Err(CommsError::Unauthorized(
                "invalid ws ticket signature (mint a fresh one via POST /v1/comms/ws-ticket)"
                    .into(),
            ));
        }
        let Ok(payload_bytes) = URL_SAFE_NO_PAD.decode(payload_b64) else {
            return Err(CommsError::Unauthorized(
                "invalid ws ticket payload (mint a fresh one via POST /v1/comms/ws-ticket)".into(),
            ));
        };
        let Ok(payload) = serde_json::from_slice::<WsTicketPayload>(&payload_bytes) else {
            return Err(CommsError::Unauthorized(
                "malformed ws ticket payload (mint a fresh one via POST /v1/comms/ws-ticket)"
                    .into(),
            ));
        };
        let now_secs = chrono::Utc::now().timestamp();
        if payload.exp <= now_secs {
            return Err(CommsError::Unauthorized(
                "ws ticket expired (30s single-use TTL)".into(),
            ));
        }
        let max_allowed_exp = now_secs
            .saturating_add(WS_TICKET_TTL_SECS as i64)
            .saturating_add(5);
        if payload.exp > max_allowed_exp
            || payload.w.trim().is_empty()
            || payload.jti.is_empty()
            || payload.jti.len() > 64
            || !payload.jti.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(CommsError::Unauthorized("invalid ws ticket claims".into()));
        }

        if let Some(db) = self.comms.db() {
            let existing: Option<WsTicketReplayDoc> = db
                .fluent()
                .select()
                .by_id_in(WS_TICKET_REPLAYS_COLLECTION)
                .obj()
                .one(&payload.jti)
                .await
                .map_err(|e| {
                    CommsError::Internal(anyhow::anyhow!("ws ticket replay check failed: {e}"))
                })?;
            if existing.is_some() {
                return Err(CommsError::Unauthorized(
                    "ws ticket already used (mint a fresh one via POST /v1/comms/ws-ticket)".into(),
                ));
            }
            return Ok(payload);
        }

        let replays = self
            .ws_ticket_replays
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if replays.get(&payload.jti).is_some_and(|exp| *exp > now_secs) {
            return Err(CommsError::Unauthorized(
                "ws ticket already used (mint a fresh one via POST /v1/comms/ws-ticket)".into(),
            ));
        }
        Ok(payload)
    }

    /// Atomically burn a previously verified WebSocket ticket's `jti` (Firestore
    /// transaction across all replicas in production; bounded local map in tests/dev)
    /// so every ticket is strictly single-use (`MED-14`, `S09b-P1-02`).
    async fn burn_ws_ticket_jti(&self, payload: &WsTicketPayload) -> Result<(), CommsError> {
        let now_secs = chrono::Utc::now().timestamp();
        if let Some(db) = self.comms.db() {
            let jti = payload.jti.clone();
            let wallet_owned = payload.w.clone();
            let used_at = chrono::Utc::now();
            let expires_at = chrono::DateTime::from_timestamp(payload.exp.saturating_add(60), 0)
                .unwrap_or(used_at);
            let claimed = db
                .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                    move |tx_db, tx| {
                        let jti = jti.clone();
                        let wallet_owned = wallet_owned.clone();
                        Box::pin(async move {
                            let existing: Option<WsTicketReplayDoc> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(WS_TICKET_REPLAYS_COLLECTION)
                                .obj()
                                .one(&jti)
                                .await
                                .map_err(backoff::Error::Permanent)?;
                            if existing.is_some() {
                                return Ok(false);
                            }
                            let doc = WsTicketReplayDoc {
                                jti: jti.clone(),
                                wallet: wallet_owned,
                                used_at: firestore::FirestoreTimestamp(used_at),
                                expires_at: firestore::FirestoreTimestamp(expires_at),
                            };
                            tx_db
                                .fluent()
                                .update()
                                .in_col(WS_TICKET_REPLAYS_COLLECTION)
                                .document_id(&jti)
                                .object(&doc)
                                .add_to_transaction(tx)
                                .map_err(backoff::Error::Permanent)?;
                            Ok(true)
                        })
                    },
                    firestore::FirestoreTransactionOptions::new()
                        .with_max_elapsed_time(chrono::Duration::seconds(5)),
                )
                .await
                .map_err(|e| {
                    CommsError::Internal(anyhow::anyhow!("ws ticket replay check failed: {e}"))
                })?;
            if !claimed {
                return Err(CommsError::Unauthorized(
                    "ws ticket already used (mint a fresh one via POST /v1/comms/ws-ticket)".into(),
                ));
            }
            return Ok(());
        }

        let mut replays = self
            .ws_ticket_replays
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        replays.retain(|_, exp| *exp > now_secs);
        if replays.contains_key(&payload.jti) {
            return Err(CommsError::Unauthorized(
                "ws ticket already used (mint a fresh one via POST /v1/comms/ws-ticket)".into(),
            ));
        }
        if replays.len() >= MAX_LOCAL_WS_TICKET_REPLAYS {
            if let Some(oldest_key) = replays
                .iter()
                .min_by_key(|(_, exp)| **exp)
                .map(|(k, _)| k.clone())
            {
                replays.remove(&oldest_key);
            }
        }
        replays.insert(payload.jti.clone(), payload.exp);
        Ok(())
    }

    #[cfg(test)]
    async fn consume_ws_ticket(&self, ticket: &str) -> Result<String, CommsError> {
        let payload = self.verify_ws_ticket_unconsumed(ticket).await?;
        self.burn_ws_ticket_jti(&payload).await?;
        Ok(payload.w)
    }
}

pub fn comms_router(state: Arc<CommsHttpState>) -> Router {
    Router::new()
        .route(
            "/v1/comms/latent/capabilities",
            post(set_capabilities_handler).get(get_capabilities_handler),
        )
        .route("/v1/comms/latent/codecs", get(list_codecs_handler))
        .route("/v1/comms/latent/peers", get(discover_peers_handler))
        .route(
            "/v1/comms/latent/init-upload",
            post(init_latent_upload_handler),
        )
        .route(
            "/v1/comms/latent/{packet_id}/blob",
            get(download_latent_blob_handler),
        )
        .route(
            "/v1/comms/latent/playground/status",
            get(playground_status_handler).options(playground_preflight),
        )
        .route(
            "/v1/comms/latent/playground",
            post(submit_playground_job_handler).options(playground_preflight),
        )
        .route(
            "/v1/comms/latent/playground/heartbeat",
            post(playground_heartbeat_handler).options(playground_preflight),
        )
        .route(
            "/v1/comms/latent/playground/claim",
            post(playground_claim_handler).options(playground_preflight),
        )
        .route(
            "/v1/comms/latent/playground/{job_id}",
            get(get_playground_job_handler).options(playground_preflight),
        )
        .route(
            "/v1/comms/latent/playground/{job_id}/complete",
            post(complete_playground_job_handler).options(playground_preflight),
        )
        .route(
            "/v1/comms/rooms",
            post(create_room_handler).get(list_rooms_handler),
        )
        .route("/v1/comms/rooms/{room_id}", get(get_room_handler))
        .route("/v1/comms/rooms/{room_id}/join", post(join_room_handler))
        .route(
            "/v1/comms/rooms/{room_id}/members",
            post(add_room_member_handler),
        )
        .route("/v1/comms/rooms/{room_id}/close", post(close_room_handler))
        .route(
            "/v1/comms/rooms/{room_id}/messages",
            post(send_room_message_handler).get(list_room_messages_handler),
        )
        .route("/v1/comms/ws-ticket", post(issue_ws_ticket_handler))
        .route("/v1/comms/ws", get(ws_upgrade_handler))
        .with_state(state)
}

fn comms_err_response(err: CommsError) -> Response {
    let (status, retryable, recovery, retry_after_secs): (
        StatusCode,
        bool,
        Option<&'static str>,
        Option<u64>,
    ) = match &err {
        CommsError::BadRequest(_) => (
            StatusCode::BAD_REQUEST,
            false,
            Some("Check request parameters, envelope bounds, and room modality policy before retrying."),
            None,
        ),
        CommsError::Unauthorized(_) => (
            StatusCode::UNAUTHORIZED,
            false,
            Some("Re-authenticate via /auth/challenge + /auth/verify and pass Authorization: Bearer <token>."),
            None,
        ),
        CommsError::Forbidden(_) => (
            StatusCode::FORBIDDEN,
            false,
            Some("Verify room membership, allowed_modalities, recipient consent policy, and pinned translator_sha256."),
            None,
        ),
        CommsError::NotFound(_) => (StatusCode::NOT_FOUND, false, None, None),
        CommsError::Gone(_) => (
            StatusCode::GONE,
            false,
            Some("The upload session or room expired; initialize a fresh upload or room."),
            None,
        ),
        CommsError::QuotaExceeded(_) => (
            StatusCode::TOO_MANY_REQUESTS,
            true,
            Some("Respect Retry-After and wait for the quota window reset, or upgrade wallet reputation tier before retrying."),
            Some(60),
        ),
        CommsError::Unavailable(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            true,
            Some("Transient comms backend capacity limit; retry with exponential backoff."),
            Some(15),
        ),
        CommsError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, true, None, None),
    };
    let mut body = serde_json::json!({
        "error": err.reason(),
        "message": err.to_string(),
        "retryable": retryable,
    });
    if let Some(hint) = recovery {
        body["recovery"] = serde_json::Value::String(hint.to_string());
    }
    let mut resp = (status, Json(body)).into_response();
    if status == StatusCode::UNAUTHORIZED {
        resp.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            axum::http::HeaderValue::from_static("Bearer"),
        );
    }
    if let Some(secs) = retry_after_secs {
        if let Ok(val) = axum::http::HeaderValue::from_str(&secs.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, val);
        }
    }
    resp
}

/// Authenticate a verified CAIP-10 wallet via `Authorization: Bearer <user_jwt>`,
/// `X-Inbox-Session`, or `Mcp-Session-Id`.
/// Enforces full 3-way conflict checking across all present auth headers:
/// - `Bearer` scheme is matched case-insensitively per RFC 7235.
/// - If multiple auth headers are present, EVERY present header MUST verify to
///   the exact same canonical CAIP-10 wallet; any wallet disagreement OR a
///   malformed/invalid header alongside a valid auth header fails closed with
///   `400 conflicting_auth_headers` (never silently ignoring `Mcp-Session-Id`).
/// - If all present headers fail verification (or none are sent), fails closed
///   with `401 Unauthorized`.
async fn require_verified_caller(
    state: &CommsHttpState,
    headers: &HeaderMap,
) -> Result<String, CommsError> {
    enum HeaderAuth {
        Valid(String),
        Invalid(CommsError),
    }

    let mut present: Vec<HeaderAuth> = Vec::with_capacity(3);

    if headers.contains_key(header::AUTHORIZATION) {
        let auth_outcome = match crate::jwt::extract_bearer_token(headers) {
            Ok(Some(token)) => match verify_jwt_to_caip10(state, token) {
                Ok(caip) => HeaderAuth::Valid(caip),
                Err(e) => HeaderAuth::Invalid(e),
            },
            Ok(None) => HeaderAuth::Invalid(CommsError::Unauthorized(
                "Authorization header must be `Bearer <jwt>`".into(),
            )),
            Err(msg) => HeaderAuth::Invalid(CommsError::Unauthorized(msg.into())),
        };
        present.push(auth_outcome);
    }

    if headers.contains_key(INBOX_SESSION_HEADER) {
        let mut all_inbox = headers.get_all(INBOX_SESSION_HEADER).iter();
        let first_inbox = all_inbox.next();
        if all_inbox.next().is_some() {
            return Err(CommsError::BadRequest(
                "conflicting_auth_headers: multiple X-Inbox-Session headers are not allowed".into(),
            ));
        }
        let inbox_outcome = match first_inbox
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(sid) => match state.inbox_session_binding.resolve_verified(sid).await {
                Some(w) => match inbox::mailbox_address(w.as_str()) {
                    Ok(caip) => HeaderAuth::Valid(caip),
                    Err(e) => HeaderAuth::Invalid(CommsError::BadRequest(e)),
                },
                None => HeaderAuth::Invalid(CommsError::Unauthorized(
                    "X-Inbox-Session is unknown or wallet not verified".into(),
                )),
            },
            None => HeaderAuth::Invalid(CommsError::Unauthorized(
                "X-Inbox-Session header is empty or invalid".into(),
            )),
        };
        present.push(inbox_outcome);
    }

    if headers.contains_key("mcp-session-id") {
        let mut all_mcp = headers.get_all("mcp-session-id").iter();
        let first_mcp = all_mcp.next();
        if all_mcp.next().is_some() {
            return Err(CommsError::BadRequest(
                "conflicting_auth_headers: multiple Mcp-Session-Id headers are not allowed".into(),
            ));
        }
        let mcp_outcome = match first_mcp
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(sid) => match state.mcp_session_binding.resolve_verified(sid).await {
                Some(w) => match inbox::mailbox_address(w.as_str()) {
                    Ok(caip) => HeaderAuth::Valid(caip),
                    Err(e) => HeaderAuth::Invalid(CommsError::BadRequest(e)),
                },
                None => HeaderAuth::Invalid(CommsError::Unauthorized(
                    "Mcp-Session-Id is unknown or wallet not verified".into(),
                )),
            },
            None => HeaderAuth::Invalid(CommsError::Unauthorized(
                "Mcp-Session-Id header is empty or invalid".into(),
            )),
        };
        present.push(mcp_outcome);
    }

    if present.is_empty() {
        return Err(CommsError::Unauthorized(
            "pass Authorization: Bearer <jwt>, X-Inbox-Session, or verified Mcp-Session-Id".into(),
        ));
    }

    if present.len() == 1 {
        return match present.into_iter().next().expect("single auth header") {
            HeaderAuth::Valid(w) => Ok(w),
            HeaderAuth::Invalid(err) => Err(err),
        };
    }

    let mut valid_wallet: Option<String> = None;
    let mut any_invalid = false;
    let mut first_invalid: Option<CommsError> = None;
    for outcome in present {
        match outcome {
            HeaderAuth::Valid(w) => {
                if let Some(ref existing) = valid_wallet {
                    if existing != &w {
                        return Err(CommsError::BadRequest(
                            "conflicting_auth_headers: multiple auth headers resolve to different wallets"
                                .into(),
                        ));
                    }
                } else {
                    valid_wallet = Some(w);
                }
            }
            HeaderAuth::Invalid(err) => {
                any_invalid = true;
                if first_invalid.is_none() {
                    first_invalid = Some(err);
                }
            }
        }
    }
    if any_invalid {
        if valid_wallet.is_some() {
            return Err(CommsError::BadRequest(
                "conflicting_auth_headers: one auth header is malformed or invalid alongside another auth header"
                    .into(),
            ));
        }
        return Err(first_invalid.unwrap_or_else(|| {
            CommsError::Unauthorized("all provided auth headers are invalid".into())
        }));
    }
    valid_wallet.ok_or_else(|| {
        CommsError::Unauthorized(
            "pass Authorization: Bearer <jwt>, X-Inbox-Session, or verified Mcp-Session-Id".into(),
        )
    })
}

fn verify_jwt_to_caip10(state: &CommsHttpState, token: &str) -> Result<String, CommsError> {
    let Some(ref secret) = state.jwt_secret else {
        return Err(CommsError::Unauthorized(
            "JWT verification is not configured on this server".into(),
        ));
    };
    let wallet = crate::jwt::verify_user_jwt(token, secret, "mcp").map_err(|_| {
        CommsError::Unauthorized("invalid, expired, or non-user Bearer token".into())
    })?;
    inbox::mailbox_address(&wallet).map_err(CommsError::BadRequest)
}

async fn set_capabilities_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Json(req): Json<SetLatentCapabilitiesRequest>,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    match state.comms.set_latent_capabilities(&me, req).await {
        Ok(doc) => (StatusCode::OK, Json(doc)).into_response(),
        Err(e) => comms_err_response(e),
    }
}

async fn get_capabilities_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    match state.comms.get_latent_capabilities(&me).await {
        Ok(Some(doc)) => (StatusCode::OK, Json(doc)).into_response(),
        Ok(None) => (
            StatusCode::OK,
            Json(serde_json::json!({ "wallet": me, "enabled": false, "codecs": [] })),
        )
            .into_response(),
        Err(e) => comms_err_response(e),
    }
}

async fn list_codecs_handler() -> Response {
    let codecs = swarm_comms::builtin_codec_registry();
    let count = codecs.len();
    let body = serde_json::json!({
        "codecs": codecs,
        "count": count,
    });
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "public, max-age=300")],
        Json(body),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct DiscoverPeersQuery {
    #[serde(default)]
    wallet: Option<String>,
    #[serde(default)]
    codec_id: Option<String>,
    #[serde(default)]
    anchor_family: Option<String>,
}

async fn discover_peers_handler(
    State(state): State<Arc<CommsHttpState>>,
    Query(q): Query<DiscoverPeersQuery>,
) -> Response {
    match state
        .comms
        .discover_latent_peers(
            q.wallet.as_deref(),
            q.codec_id.as_deref(),
            q.anchor_family.as_deref(),
        )
        .await
    {
        Ok(peers) => (
            StatusCode::OK,
            Json(serde_json::json!({ "peers": peers, "count": peers.len() })),
        )
            .into_response(),
        Err(e) => comms_err_response(e),
    }
}

async fn init_latent_upload_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Json(req): Json<InitLatentUploadRequest>,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    let tier = state.comms.inbox().resolve_sender_tier(&me, true).await;
    let client_ip = extract_client_ip(&headers);
    match state
        .comms
        .init_latent_upload_with_ip(&me, tier, client_ip, req)
        .await
    {
        Ok(receipt) => (StatusCode::OK, Json(receipt)).into_response(),
        Err(e) => comms_err_response(e),
    }
}

/// Holds the concurrency semaphore permit until the GCS blob response stream
/// finishes, hits the hard 30s wall-clock download deadline (P0 #10), or is
/// dropped by the client.
struct PermittedBlobStream {
    inner: BlobStream,
    deadline: Pin<Box<tokio::time::Sleep>>,
    _permit: OwnedSemaphorePermit,
}

impl Stream for PermittedBlobStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Some(Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "latent blob download exceeded 30s timeout",
            ))));
        }
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(bytes))) => Poll::Ready(Some(Ok(bytes))),
            Poll::Ready(Some(Err(BlobError::NotFound(m)))) => Poll::Ready(Some(Err(
                std::io::Error::new(std::io::ErrorKind::NotFound, m),
            ))),
            Poll::Ready(Some(Err(e))) => {
                Poll::Ready(Some(Err(std::io::Error::other(e.to_string()))))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

async fn download_latent_blob_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Path(packet_id): Path<String>,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    let opened = match state.comms.open_latent_blob(&me, &packet_id).await {
        Ok(b) => b,
        Err(e) => return comms_err_response(e),
    };
    let stream = PermittedBlobStream {
        inner: opened.stream,
        deadline: Box::pin(tokio::time::sleep(Duration::from_secs(
            BLOB_DOWNLOAD_TIMEOUT_SECS,
        ))),
        _permit: opened._permit,
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, opened.content_length.to_string())
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store, private")
        .header(header::PRAGMA, "no-cache")
        .header("x-latent-sha256", opened.tensor_sha256)
        .header("x-latent-packet-id", opened.packet_id)
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn with_private_no_store(mut resp: Response) -> Response {
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store, private"),
    );
    resp.headers_mut().insert(
        header::PRAGMA,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    resp
}

async fn create_room_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Json(req): Json<CreateRoomRequest>,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    match state.comms.create_swarm_room(&me, req).await {
        Ok(room) => with_private_no_store((StatusCode::CREATED, Json(room)).into_response()),
        Err(e) => comms_err_response(e),
    }
}

async fn list_rooms_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    match state.comms.list_active_rooms_for_wallet(&me).await {
        Ok(rooms) => with_private_no_store(
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "rooms": rooms,
                    "count": rooms.len(),
                })),
            )
                .into_response(),
        ),
        Err(e) => comms_err_response(e),
    }
}

async fn get_room_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    match state.comms.get_room_for_member(&me, &room_id).await {
        Ok(room) => with_private_no_store((StatusCode::OK, Json(room)).into_response()),
        Err(e) => comms_err_response(e),
    }
}

async fn join_room_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    match state.comms.join_room(&me, &room_id).await {
        Ok(room) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "room_id": room.room_id,
                "joined": true,
                "room": room,
            })),
        )
            .into_response(),
        Err(e) => comms_err_response(e),
    }
}

async fn add_room_member_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Json(member): Json<RoomMember>,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    match state.comms.add_room_member(&me, &room_id, member).await {
        Ok(room) => (StatusCode::OK, Json(room)).into_response(),
        Err(e) => comms_err_response(e),
    }
}

async fn close_room_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    match state.comms.close_room(&me, &room_id).await {
        Ok(room) => (StatusCode::OK, Json(room)).into_response(),
        Err(e) => comms_err_response(e),
    }
}

#[derive(Debug, Deserialize)]
struct SendRoomLatentBody {
    transport: swarm_comms::LatentTransport,
    #[serde(default)]
    target_wallets: Option<Vec<String>>,
    #[serde(default)]
    target_seats: Option<Vec<String>>,
    #[serde(default)]
    packet_id: Option<String>,
    codec_id: String,
    #[serde(default)]
    translator_sha256: Option<String>,
    #[serde(default)]
    source_family: Option<String>,
    #[serde(default)]
    procrustes_basis_sha256: Option<String>,
    tensor_sha256: String,
    shape: Vec<u32>,
    dtype: String,
    byte_len: u64,
    #[serde(default)]
    rope_offset: u32,
    #[serde(default)]
    peer_direct_uri: Option<String>,
    #[serde(default)]
    exact_refs: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "modality", rename_all = "snake_case")]
enum SendRoomMessageBody {
    Text {
        text: String,
        #[serde(default)]
        target_wallets: Option<Vec<String>>,
        #[serde(default)]
        target_seats: Option<Vec<String>>,
        #[serde(default)]
        client_msg_id: Option<String>,
    },
    LatentPacket(Box<SendRoomLatentBody>),
}

async fn send_room_message_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Json(body): Json<SendRoomMessageBody>,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    match body {
        SendRoomMessageBody::Text {
            text,
            target_wallets,
            target_seats,
            client_msg_id,
        } => match state
            .comms
            .send_room_text(
                &me,
                SendRoomTextRequest {
                    room_id,
                    text,
                    target_wallets,
                    target_seats,
                    client_msg_id,
                },
            )
            .await
        {
            Ok(receipt) => (StatusCode::OK, Json(receipt)).into_response(),
            Err(e) => comms_err_response(e),
        },
        SendRoomMessageBody::LatentPacket(pkt) => {
            let SendRoomLatentBody {
                transport,
                target_wallets,
                target_seats,
                packet_id,
                codec_id,
                translator_sha256,
                source_family,
                procrustes_basis_sha256,
                tensor_sha256,
                shape,
                dtype,
                byte_len,
                rope_offset,
                peer_direct_uri,
                exact_refs,
            } = *pkt;
            let tier = state.comms.inbox().resolve_sender_tier(&me, true).await;
            match state
                .comms
                .send_latent_message(
                    &me,
                    tier,
                    SendLatentMessageRequest {
                        room_id: Some(room_id),
                        to_wallet: None,
                        target_wallets,
                        target_seats,
                        transport,
                        packet_id,
                        codec_id,
                        translator_sha256,
                        source_family,
                        procrustes_basis_sha256,
                        tensor_sha256,
                        shape,
                        dtype,
                        byte_len,
                        rope_offset,
                        peer_direct_uri,
                        exact_refs,
                    },
                )
                .await
            {
                Ok(receipt) => (StatusCode::OK, Json(receipt)).into_response(),
                Err(e) => comms_err_response(e),
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct ListRoomMessagesQuery {
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    wait_ms: Option<u64>,
}

fn comms_rate_limited_response(
    code: &'static str,
    message: String,
    retry_after_secs: u64,
    recovery: &'static str,
) -> Response {
    let mut resp = (
        StatusCode::TOO_MANY_REQUESTS,
        Json(serde_json::json!({
            "error": code,
            "message": message,
            "retryable": true,
            "recovery": recovery,
        })),
    )
        .into_response();
    if let Ok(val) = axum::http::HeaderValue::from_str(&retry_after_secs.max(1).to_string()) {
        resp.headers_mut().insert(header::RETRY_AFTER, val);
    }
    resp
}

async fn list_room_messages_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Query(q): Query<ListRoomMessagesQuery>,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    if let Err((retry_after_secs, message)) = state.check_room_messages_rate_limit(&me, &headers) {
        return comms_rate_limited_response(
            "rate_limited",
            message,
            retry_after_secs,
            "Respect Retry-After and reduce GET /v1/comms/rooms/{id}/messages polling frequency, or connect via WebSocket (/v1/comms/ws).",
        );
    }
    let limit = q.limit.unwrap_or(50);
    let wait_ms = q.wait_ms.unwrap_or(0).min(MAX_LONG_POLL_WAIT_MS);

    // COMMS-1: When wait_ms > 0, acquire bounded per-wallet (<= 2) + global (<= 16)
    // long-poll permits BEFORE reading Firestore or sleeping up to 20s so concurrent
    // long-polls can never starve combined-api's 64-permit mcp_requests semaphore.
    let _long_poll_guard = if wait_ms > 0 {
        match state.try_acquire_long_poll_guard(&me) {
            Ok(guard) => Some(guard),
            Err((code, message)) => {
                return comms_rate_limited_response(
                    code,
                    message,
                    5,
                    "Close concurrent room long-polls, pass wait_ms=0 for an immediate poll, or subscribe via WebSocket (/v1/comms/ws).",
                );
            }
        }
    } else {
        None
    };

    // Validate room_id before allocating any Notify waiter slots.
    if let Err(e) = swarm_comms::validate_room_id(&room_id) {
        return comms_err_response(e.into());
    }

    // Register BOTH room-wide broadcast and per-(room, caller) targeted notify
    // waiters BEFORE the initial read (`enable()` actually inserts the waiter
    // into Tokio's Notify queue; constructing `notified()` alone does not!) so
    // zero messages arriving concurrently during the first Firestore query are
    // missed (P0 #14 / COM-08) while private whispers addressed to other members
    // never wake this caller (SC-AUD-2).
    let (room_notify, principal_notify) = if wait_ms > 0 {
        (
            Some(state.comms.hub().room_notify(&room_id)),
            Some(state.comms.hub().room_principal_notify(&room_id, &me)),
        )
    } else {
        (None, None)
    };
    let mut room_notified = room_notify.as_ref().map(|n| Box::pin(n.notified()));
    if let Some(waiter) = room_notified.as_mut() {
        waiter.as_mut().enable();
    }
    let mut principal_notified = principal_notify.as_ref().map(|n| Box::pin(n.notified()));
    if let Some(waiter) = principal_notified.as_mut() {
        waiter.as_mut().enable();
    }

    let (mut messages, mut next_cursor) = match state
        .comms
        .list_room_messages_with_cursor(&me, &room_id, q.after.as_deref(), limit)
        .await
    {
        Ok(res) => res,
        Err(e) => return comms_err_response(e),
    };

    if messages.is_empty() && wait_ms > 0 {
        if let (Some(room_waiter), Some(principal_waiter)) = (room_notified, principal_notified) {
            let _ = tokio::time::timeout(Duration::from_millis(wait_ms), async {
                tokio::select! {
                    _ = room_waiter => {}
                    _ = principal_waiter => {}
                }
            })
            .await;
            match state
                .comms
                .list_room_messages_with_cursor(&me, &room_id, q.after.as_deref(), limit)
                .await
            {
                Ok(res) => {
                    messages = res.0;
                    next_cursor = res.1;
                }
                Err(e) => return comms_err_response(e),
            }
        }
    }

    with_private_no_store(
        (
            StatusCode::OK,
            Json(serde_json::json!({
                "room_id": room_id,
                "messages": messages,
                "next_cursor": next_cursor,
            })),
        )
            .into_response(),
    )
}

// ---------------------------------------------------------------------------
// Multi-Instance Live Neuralese Playground Relay (`/v1/comms/latent/playground/*`)
// ---------------------------------------------------------------------------

async fn playground_preflight() -> Response {
    (StatusCode::NO_CONTENT, PLAYGROUND_CORS_HEADERS).into_response()
}

fn playground_err_response(err: PlaygroundError) -> Response {
    let (status, retryable, recovery, retry_after_secs): (
        StatusCode,
        bool,
        Option<&'static str>,
        Option<u64>,
    ) = match &err {
        PlaygroundError::BadRequest(_) => (
            StatusCode::BAD_REQUEST,
            false,
            Some("Check mode, required input fields, and character limits before retrying."),
            None,
        ),
        PlaygroundError::Unauthorized(_) => (
            StatusCode::UNAUTHORIZED,
            false,
            Some("Authenticate via /auth/challenge + /auth/verify and pass Authorization: Bearer <token>."),
            None,
        ),
        PlaygroundError::Forbidden(_) => (
            StatusCode::FORBIDDEN,
            false,
            Some("Live GPU Peer endpoints require an explicitly allowlisted worker wallet, and only the claiming peer may complete a job."),
            None,
        ),
        PlaygroundError::NotFound(_) => (StatusCode::NOT_FOUND, false, None, None),
        PlaygroundError::PayloadTooLarge(_) => (
            StatusCode::PAYLOAD_TOO_LARGE,
            false,
            Some("Keep Live Neuralese Playground inputs <= 4096 bytes and completion results <= 32 KiB."),
            None,
        ),
        PlaygroundError::RateLimited {
            retry_after_secs, ..
        } => (
            StatusCode::TOO_MANY_REQUESTS,
            true,
            Some("Respect Retry-After and retry once the rate-limit window resets."),
            Some(*retry_after_secs),
        ),
        PlaygroundError::WorkerOffline(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            true,
            Some("Check GET /v1/comms/latent/playground/status and retry once at least one Live GPU Peer is online."),
            Some(15),
        ),
        PlaygroundError::QueueFull(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            true,
            Some("Live Neuralese Playground queue is full; retry in a few seconds as Live GPU Peers drain jobs."),
            Some(10),
        ),
        PlaygroundError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, true, None, None),
    };
    let mut body = serde_json::json!({
        "error": err.reason(),
        "message": err.to_string(),
        "retryable": retryable,
    });
    if let Some(hint) = recovery {
        body["recovery"] = serde_json::Value::String(hint.to_string());
    }
    let mut resp = (status, PLAYGROUND_CORS_HEADERS, Json(body)).into_response();
    if let Some(secs) = retry_after_secs {
        if let Ok(val) = axum::http::HeaderValue::from_str(&secs.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, val);
        }
    }
    resp
}

async fn require_authorized_playground_worker(
    state: &CommsHttpState,
    headers: &HeaderMap,
) -> Result<String, PlaygroundError> {
    let me = require_verified_caller(state, headers)
        .await
        .map_err(|e| match e {
            CommsError::BadRequest(msg) => PlaygroundError::BadRequest(msg),
            CommsError::Unauthorized(msg) => PlaygroundError::Unauthorized(msg),
            CommsError::Forbidden(msg) => PlaygroundError::Forbidden(msg),
            other => PlaygroundError::Internal(anyhow::anyhow!(other.to_string())),
        })?;
    if !state
        .comms
        .playground()
        .is_authorized_playground_worker(&me)
        .await
    {
        return Err(PlaygroundError::Forbidden(
            "wallet is not authorized as a Live GPU Peer (configure NEURALESE_PLAYGROUND_WORKERS or PLAYGROUND_ORG_WORKERS)"
                .into(),
        ));
    }
    Ok(me)
}

#[derive(Debug, Deserialize)]
struct PlaygroundWaitQuery {
    #[serde(default)]
    wait_ms: Option<u64>,
}

async fn playground_status_handler(State(state): State<Arc<CommsHttpState>>) -> Response {
    match state.comms.playground().status().await {
        Ok(status) => {
            let mut resp = (StatusCode::OK, PLAYGROUND_CORS_HEADERS, Json(status)).into_response();
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("public, max-age=5"),
            );
            resp
        }
        Err(err) => playground_err_response(err),
    }
}

async fn submit_playground_job_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(err) = state.check_playground_submit_ip_cluster(&headers) {
        return playground_err_response(err);
    }
    if body.len() > PLAYGROUND_MAX_RAW_SUBMIT_BYTES {
        return playground_err_response(PlaygroundError::PayloadTooLarge(format!(
            "playground input exceeds {PLAYGROUND_MAX_INPUT_BYTES} bytes"
        )));
    }
    let raw_val: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(err) => {
            return playground_err_response(PlaygroundError::BadRequest(format!(
                "invalid JSON body: {err}"
            )));
        }
    };
    let compact_len = match serde_json::to_vec(&raw_val) {
        Ok(bytes) => bytes.len(),
        Err(err) => {
            return playground_err_response(PlaygroundError::BadRequest(format!(
                "invalid JSON payload: {err}"
            )));
        }
    };
    if compact_len > PLAYGROUND_MAX_INPUT_BYTES {
        return playground_err_response(PlaygroundError::PayloadTooLarge(format!(
            "playground input exceeds {PLAYGROUND_MAX_INPUT_BYTES} bytes (got {compact_len} bytes)"
        )));
    }
    let req: PlaygroundSubmitRequest = match serde_json::from_value(raw_val) {
        Ok(r) => r,
        Err(err) => {
            return playground_err_response(PlaygroundError::BadRequest(format!(
                "invalid Live Neuralese Playground request: {err}"
            )));
        }
    };
    match state.comms.playground().submit_job(req).await {
        Ok(receipt) => {
            (StatusCode::ACCEPTED, PLAYGROUND_CORS_HEADERS, Json(receipt)).into_response()
        }
        Err(err) => playground_err_response(err),
    }
}

async fn get_playground_job_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Path(job_id): Path<String>,
    Query(q): Query<PlaygroundWaitQuery>,
) -> Response {
    if let Err(err) = state.check_playground_poll_ip_cluster(&headers) {
        return playground_err_response(err);
    }
    let _poll_permit = match Arc::clone(&state.playground_poll_sem).try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            return playground_err_response(PlaygroundError::RateLimited {
                retry_after_secs: 5,
                message: format!(
                    "Live Neuralese Playground poll capacity ({MAX_PLAYGROUND_CONCURRENT_POLLS}) reached; retry shortly"
                ),
            });
        }
    };
    let wait_ms = q.wait_ms.unwrap_or(0).min(PLAYGROUND_MAX_WAIT_MS);
    match state.comms.playground().get_job(&job_id, wait_ms).await {
        Ok(view) => {
            let mut resp = (StatusCode::OK, PLAYGROUND_CORS_HEADERS, Json(view)).into_response();
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            resp
        }
        Err(err) => playground_err_response(err),
    }
}

async fn playground_heartbeat_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let me = match require_authorized_playground_worker(&state, &headers).await {
        Ok(w) => w,
        Err(err) => return playground_err_response(err),
    };
    if body.len() > PLAYGROUND_MAX_RAW_HEARTBEAT_BYTES {
        return playground_err_response(PlaygroundError::PayloadTooLarge(
            "heartbeat body exceeds 16 KiB limit".into(),
        ));
    }
    let req: PlaygroundHeartbeatRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(err) => {
            return playground_err_response(PlaygroundError::BadRequest(format!(
                "invalid Live GPU Peer heartbeat JSON: {err}"
            )));
        }
    };
    match state.comms.playground().heartbeat(&me, req).await {
        Ok(receipt) => (StatusCode::OK, PLAYGROUND_CORS_HEADERS, Json(receipt)).into_response(),
        Err(err) => playground_err_response(err),
    }
}

async fn playground_claim_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Query(q): Query<PlaygroundWaitQuery>,
) -> Response {
    let me = match require_authorized_playground_worker(&state, &headers).await {
        Ok(w) => w,
        Err(err) => return playground_err_response(err),
    };
    let wait_ms = q.wait_ms.unwrap_or(0).min(PLAYGROUND_MAX_WAIT_MS);
    match state.comms.playground().claim_job(&me, wait_ms).await {
        Ok(resp) => {
            let mut http_resp =
                (StatusCode::OK, PLAYGROUND_CORS_HEADERS, Json(resp)).into_response();
            http_resp.headers_mut().insert(
                header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            http_resp
        }
        Err(err) => playground_err_response(err),
    }
}

async fn complete_playground_job_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Path(job_id): Path<String>,
    body: Bytes,
) -> Response {
    let me = match require_authorized_playground_worker(&state, &headers).await {
        Ok(w) => w,
        Err(err) => return playground_err_response(err),
    };
    if body.len() > PLAYGROUND_MAX_RAW_COMPLETE_BYTES {
        return playground_err_response(PlaygroundError::PayloadTooLarge(
            "completion body exceeds 64 KiB limit".into(),
        ));
    }
    let req: PlaygroundCompleteRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(err) => {
            return playground_err_response(PlaygroundError::BadRequest(format!(
                "invalid completion payload: {err}"
            )));
        }
    };
    match state
        .comms
        .playground()
        .complete_job(&me, &job_id, req)
        .await
    {
        Ok(receipt) => (StatusCode::OK, PLAYGROUND_CORS_HEADERS, Json(receipt)).into_response(),
        Err(err) => playground_err_response(err),
    }
}

// ---------------------------------------------------------------------------
// Single-Use WS Ticket (`POST /v1/comms/ws-ticket`) & Real-time Push (`GET /v1/comms/ws`)
// ---------------------------------------------------------------------------

async fn issue_ws_ticket_handler(
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
) -> Response {
    let me = match require_verified_caller(&state, &headers).await {
        Ok(w) => w,
        Err(e) => return comms_err_response(e),
    };
    let ticket = match state.issue_ws_ticket(&me) {
        Ok(t) => t,
        Err(e) => return comms_err_response(e),
    };
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ticket": ticket,
            "expires_in_secs": WS_TICKET_TTL_SECS,
            "ws_path": format!("/v1/comms/ws?ticket={ticket}"),
        })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct WsConnectQuery {
    #[serde(default)]
    ticket: Option<String>,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    room_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WsClientCmd {
    Ping,
    Subscribe { room_id: String },
    Unsubscribe { room_id: String },
}

async fn ws_upgrade_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<CommsHttpState>>,
    headers: HeaderMap,
    Query(q): Query<WsConnectQuery>,
) -> Response {
    // Reject JWTs in query strings to prevent proxy/CDN access log leaks (P0 #7).
    if q.token
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
    {
        return comms_err_response(CommsError::BadRequest(
            "ws_token_query_forbidden: never put Bearer JWTs in query strings; pass `Authorization: Bearer` header or mint a 30s single-use ticket via `POST /v1/comms/ws-ticket` and connect with `?ticket=...`"
                .into(),
        ));
    }

    let (me, verified_ticket) =
        if let Some(ticket) = q.ticket.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            match state.verify_ws_ticket_unconsumed(ticket).await {
                Ok(payload) => (payload.w.clone(), Some(payload)),
                Err(e) => return comms_err_response(e),
            }
        } else {
            match require_verified_caller(&state, &headers).await {
                Ok(w) => (w, None),
                Err(e) => return comms_err_response(e),
            }
        };

    // Acquire lifetime-held per-wallet (<=2), per-/24 IP-cluster (<=6), and
    // shared/Reputable-reserved lane permit BEFORE burning the single-use WS
    // ticket so transient `429` responses leave the ticket reusable (`S09b-P1-02`, `P1-09`).
    let caller_tier = state.comms.inbox().resolve_sender_tier(&me, true).await;
    let is_reputable = caller_tier == crate::inbox::SenderTier::Reputable;
    let ip_cluster = extract_ip_cluster(&headers);
    let ws_guard = match state.try_acquire_ws_guard(&me, ip_cluster, is_reputable) {
        Ok(g) => g,
        Err((code, message)) => {
            let mut resp = (
                StatusCode::TOO_MANY_REQUESTS,
                Json(serde_json::json!({
                    "error": code,
                    "message": message,
                    "retryable": true,
                    "recovery": "Close idle WebSocket sockets, respect Retry-After, or fall back to HTTP long-poll (`GET /v1/comms/rooms/{id}/messages?wait_ms=15000`).",
                })),
            )
                .into_response();
            resp.headers_mut().insert(
                header::RETRY_AFTER,
                axum::http::HeaderValue::from_static("15"),
            );
            return resp;
        }
    };

    let mut initial_rooms = match state.comms.list_active_room_ids_for_wallet(&me).await {
        Ok(rooms) => rooms,
        Err(e) => return comms_err_response(e),
    };
    if let Some(explicit) = q
        .room_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Err(e) = state.comms.authorize_ws_subscribe(&me, explicit).await {
            return comms_err_response(e);
        }
        if let Some(pos) = initial_rooms.iter().position(|r| r == explicit) {
            initial_rooms.remove(pos);
        }
        initial_rooms.insert(0, explicit.to_string());
    }
    let mut seen_initial = HashSet::with_capacity(initial_rooms.len());
    initial_rooms.retain(|r| seen_initial.insert(r.clone()));
    initial_rooms.truncate(state.max_ws_subscribed_rooms);

    if let Some(ref ticket_payload) = verified_ticket {
        if let Err(e) = state.burn_ws_ticket_jti(ticket_payload).await {
            return comms_err_response(e);
        }
    }

    ws.max_message_size(MAX_TEXT_BYTES)
        .on_upgrade(move |socket| handle_comms_ws(socket, me, initial_rooms, state, ws_guard))
}

fn send_ws_json<T: Serialize>(ctrl_tx: &tokio::sync::mpsc::Sender<String>, frame: &T) {
    if let Ok(text) = serde_json::to_string(frame) {
        let _ = ctrl_tx.try_send(text);
    }
}

async fn handle_comms_ws(
    socket: WebSocket,
    wallet: String,
    initial_rooms: Vec<String>,
    state: Arc<CommsHttpState>,
    _ws_guard: WsConnectionGuard,
) {
    let (tx, mut rx) = state
        .comms
        .hub()
        .connect(wallet.clone(), initial_rooms.clone());

    // Local bounded control channel keeps initial `Subscribed` acks and per-command
    // replies (`Subscribed`, `Pong`, structured `WsStructuredErrorFrame`) strictly FIFO
    // without eating `PEER_CHANNEL_CAPACITY` broadcast slots.
    let (ctrl_tx, mut ctrl_rx) = tokio::sync::mpsc::channel::<String>(64);

    // Emit initial Subscribed ack frames so clients know exact server-side
    // sequence/cursor anchors for lossless gap recovery (P0 #7), and cache them in
    // `subscribed_rooms` so idempotent re-subscribes skip Firestore (COMMS-2).
    let mut subscribed_rooms: HashMap<String, (u64, Option<String>)> =
        HashMap::with_capacity(initial_rooms.len());
    for room_id in &initial_rooms {
        let (latest_seq, latest_cursor) = state
            .comms
            .room_subscription_snapshot(&wallet, room_id)
            .await
            .unwrap_or((0, None));
        subscribed_rooms.insert(room_id.clone(), (latest_seq, latest_cursor.clone()));
        send_ws_json(
            &ctrl_tx,
            &HubFrame::Subscribed {
                room_id: room_id.clone(),
                latest_seq,
                latest_cursor,
            },
        );
    }

    let (mut ws_sink, mut ws_stream) = socket.split();
    let ping_interval = state.ws_ping_interval;
    let idle_timeout = state.ws_idle_timeout;
    let max_subscribed_rooms = state.max_ws_subscribed_rooms;
    let mut cmd_limiter = WsCommandRateLimiter::new(
        state.ws_cmd_burst,
        state.ws_cmd_max_per_min,
        Duration::from_secs(WS_CMD_WINDOW_SECS),
    );

    let writer = async {
        let mut ping_ticker = tokio::time::interval(ping_interval);
        ping_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ping_ticker.tick().await; // consume immediate initial tick
        loop {
            tokio::select! {
                maybe_ctrl = ctrl_rx.recv() => {
                    let Some(text) = maybe_ctrl else {
                        break;
                    };
                    if ws_sink.send(WsMsg::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                maybe_frame = rx.recv() => {
                    let Some(frame) = maybe_frame else {
                        break;
                    };
                    let Ok(text) = serde_json::to_string(&frame) else {
                        continue;
                    };
                    if ws_sink.send(WsMsg::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                _ = ping_ticker.tick() => {
                    if ws_sink.send(WsMsg::Ping(Bytes::new())).await.is_err() {
                        break;
                    }
                }
            }
        }
        if rx.was_overflowed() {
            let _ = ws_sink
                .send(WsMsg::Close(Some(CloseFrame {
                    code: WS_CLOSE_SLOW_CONSUMER,
                    reason: "slow_consumer_overflow".into(),
                })))
                .await;
        }
    };

    let reader = async {
        loop {
            let next_msg = match tokio::time::timeout(idle_timeout, ws_stream.next()).await {
                Ok(Some(Ok(msg))) => msg,
                Ok(Some(Err(_))) | Ok(None) | Err(_) => break,
            };
            match next_msg {
                WsMsg::Text(txt) => {
                    if txt.len() > MAX_TEXT_BYTES {
                        send_ws_json(
                            &ctrl_tx,
                            &WsStructuredErrorFrame {
                                frame_type: "error",
                                error: "payload_too_large",
                                message: "message exceeds 4096 bytes".into(),
                                retryable: false,
                                retry_after_secs: None,
                            },
                        );
                        continue;
                    }
                    match serde_json::from_str::<WsClientCmd>(txt.as_str()) {
                        Ok(WsClientCmd::Ping) => {
                            send_ws_json(&ctrl_tx, &HubFrame::Pong);
                        }
                        Ok(WsClientCmd::Subscribe { room_id }) => {
                            // COMMS-2: Throttle subscribe/unsubscribe commands BEFORE touching Firestore.
                            if let Err(retry_after_secs) = cmd_limiter.check() {
                                send_ws_json(
                                    &ctrl_tx,
                                    &WsStructuredErrorFrame {
                                        frame_type: "error",
                                        error: "rate_limited",
                                        message: format!(
                                            "WebSocket subscribe/unsubscribe rate limit exceeded (burst {}, max {}/{}s)",
                                            state.ws_cmd_burst,
                                            state.ws_cmd_max_per_min,
                                            WS_CMD_WINDOW_SECS
                                        ),
                                        retryable: true,
                                        retry_after_secs: Some(retry_after_secs),
                                    },
                                );
                                continue;
                            }
                            // Private Agent Networks (`pnet:<net_id>`): NEVER short-circuit via
                            // cached `subscribed_rooms` — always authorize live against Firestore
                            // so kicked members fail closed immediately across pods.
                            if let Some(net_id) = room_id.strip_prefix("pnet:") {
                                if !subscribed_rooms.contains_key(&room_id)
                                    && subscribed_rooms.len() >= max_subscribed_rooms
                                {
                                    send_ws_json(
                                        &ctrl_tx,
                                        &WsStructuredErrorFrame {
                                            frame_type: "error",
                                            error: "ws_room_limit_exceeded",
                                            message: format!(
                                                "WebSocket connection already subscribed to {max_subscribed_rooms} rooms (max {max_subscribed_rooms}); unsubscribe from a room first"
                                            ),
                                            retryable: false,
                                            retry_after_secs: None,
                                        },
                                    );
                                    continue;
                                }
                                let auth_res = match state.networks.as_ref() {
                                    Some(nets) => {
                                        nets.authorize_ws_subscribe(&wallet, net_id).await
                                    }
                                    None => Err(crate::networks::NetworkError::NotFound),
                                };
                                match auth_res {
                                    Ok(latest_seq) => {
                                        state.comms.hub().subscribe_conn(&wallet, &tx, &room_id);
                                        subscribed_rooms
                                            .insert(room_id.clone(), (latest_seq, None));
                                        send_ws_json(
                                            &ctrl_tx,
                                            &HubFrame::Subscribed {
                                                room_id,
                                                latest_seq,
                                                latest_cursor: None,
                                            },
                                        );
                                    }
                                    Err(e) => {
                                        subscribed_rooms.remove(&room_id);
                                        state.comms.hub().unsubscribe_conn(&wallet, &tx, &room_id);
                                        send_ws_json(
                                            &ctrl_tx,
                                            &WsStructuredErrorFrame {
                                                frame_type: "error",
                                                error: e.code(),
                                                message: e.to_string(),
                                                retryable: false,
                                                retry_after_secs: None,
                                            },
                                        );
                                    }
                                }
                                continue;
                            }
                            // COMMS-2: Short-circuit idempotent re-subscribe with zero Firestore reads.
                            if let Some((latest_seq, latest_cursor)) =
                                subscribed_rooms.get(&room_id).cloned()
                            {
                                send_ws_json(
                                    &ctrl_tx,
                                    &HubFrame::Subscribed {
                                        room_id,
                                        latest_seq,
                                        latest_cursor,
                                    },
                                );
                                continue;
                            }
                            // COMMS-2: Enforce per-connection subscribed-room cap BEFORE touching Firestore.
                            if subscribed_rooms.len() >= max_subscribed_rooms {
                                send_ws_json(
                                    &ctrl_tx,
                                    &WsStructuredErrorFrame {
                                        frame_type: "error",
                                        error: "ws_room_limit_exceeded",
                                        message: format!(
                                            "WebSocket connection already subscribed to {max_subscribed_rooms} rooms (max {max_subscribed_rooms}); unsubscribe from a room first"
                                        ),
                                        retryable: false,
                                        retry_after_secs: None,
                                    },
                                );
                                continue;
                            }
                            match state.comms.authorize_ws_subscribe(&wallet, &room_id).await {
                                Ok(()) => {
                                    if !state.comms.hub().try_subscribe_conn(&wallet, &tx, &room_id)
                                    {
                                        send_ws_json(
                                            &ctrl_tx,
                                            &WsStructuredErrorFrame {
                                                frame_type: "error",
                                                error: "ws_room_limit_exceeded",
                                                message: format!(
                                                    "WebSocket connection reached hub subscribed-room limit ({}); unsubscribe from a room first",
                                                    swarm_comms::MAX_ROOMS_PER_CONNECTION
                                                ),
                                                retryable: false,
                                                retry_after_secs: None,
                                            },
                                        );
                                        continue;
                                    }
                                    let (latest_seq, latest_cursor) = state
                                        .comms
                                        .room_subscription_snapshot(&wallet, &room_id)
                                        .await
                                        .unwrap_or((0, None));
                                    subscribed_rooms.insert(
                                        room_id.clone(),
                                        (latest_seq, latest_cursor.clone()),
                                    );
                                    send_ws_json(
                                        &ctrl_tx,
                                        &HubFrame::Subscribed {
                                            room_id,
                                            latest_seq,
                                            latest_cursor,
                                        },
                                    );
                                }
                                Err(e) => {
                                    send_ws_json(
                                        &ctrl_tx,
                                        &WsStructuredErrorFrame {
                                            frame_type: "error",
                                            error: e.reason(),
                                            message: e.to_string(),
                                            retryable: false,
                                            retry_after_secs: None,
                                        },
                                    );
                                }
                            }
                        }
                        Ok(WsClientCmd::Unsubscribe { room_id }) => {
                            if let Err(retry_after_secs) = cmd_limiter.check() {
                                send_ws_json(
                                    &ctrl_tx,
                                    &WsStructuredErrorFrame {
                                        frame_type: "error",
                                        error: "rate_limited",
                                        message: format!(
                                            "WebSocket subscribe/unsubscribe rate limit exceeded (burst {}, max {}/{}s)",
                                            state.ws_cmd_burst,
                                            state.ws_cmd_max_per_min,
                                            WS_CMD_WINDOW_SECS
                                        ),
                                        retryable: true,
                                        retry_after_secs: Some(retry_after_secs),
                                    },
                                );
                                continue;
                            }
                            subscribed_rooms.remove(&room_id);
                            state.comms.hub().unsubscribe_conn(&wallet, &tx, &room_id);
                        }
                        Err(_) => {
                            send_ws_json(
                                &ctrl_tx,
                                &WsStructuredErrorFrame {
                                    frame_type: "error",
                                    error: "invalid_request",
                                    message: "expected {type: ping | subscribe | unsubscribe}"
                                        .into(),
                                    retryable: false,
                                    retry_after_secs: None,
                                },
                            );
                        }
                    }
                }
                WsMsg::Pong(_) | WsMsg::Ping(_) => {}
                WsMsg::Close(_) => break,
                _ => {}
            }
        }
    };

    tokio::select! {
        _ = writer => {},
        _ = reader => {},
    }
    state.comms.hub().disconnect_if_same(&wallet, &tx);
    // `_ws_guard` drops here ONLY after socket teardown.
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::Inbox;
    use swarm_comms::{
        build_safetensors_bytes, GcsLatentBlobStorage, LatentCodecSpec, LatentTransport,
        RealtimeHub,
    };
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const TEST_JWT_SECRET: &str = "test-comms-jwt-secret-0123456789abcdef";

    fn mint_user_jwt(wallet_native: &str) -> String {
        let header_b64 = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
        let exp = chrono::Utc::now().timestamp().saturating_add(3600);
        let payload = serde_json::json!({
            "wallet": wallet_native,
            "exp": exp,
            "typ": "user",
            "aud": ["mcp"],
        });
        let payload_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap());
        let signing_input = format!("{header_b64}.{payload_b64}");
        let mut mac = HmacSha256::new_from_slice(TEST_JWT_SECRET.as_bytes()).unwrap();
        mac.update(signing_input.as_bytes());
        let sig_b64 = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        format!("{signing_input}.{sig_b64}")
    }

    #[tokio::test]
    async fn live_http_ws_ticket_long_poll_and_streaming_blob_roundtrip() {
        let gcs = MockServer::start().await;
        let storage = Arc::new(GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-latent".into(),
            gcs.uri(),
            "tok".into(),
        ));
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(CommsService::new_for_test(inbox, hub, storage));
        // Cap WS pool at 1 permit to verify lifetime-held 429 saturation too!
        let state = Arc::new(CommsHttpState::with_ws_limit(
            comms,
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Some(TEST_JWT_SECRET.to_string()),
            1,
        ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        let coord_pk = solana_sdk::pubkey::Pubkey::new_from_array([21; 32]).to_string();
        let worker_pk = solana_sdk::pubkey::Pubkey::new_from_array([22; 32]).to_string();
        let outsider_pk = solana_sdk::pubkey::Pubkey::new_from_array([23; 32]).to_string();
        let coord_jwt = mint_user_jwt(&coord_pk);
        let worker_jwt = mint_user_jwt(&worker_pk);
        let outsider_jwt = mint_user_jwt(&outsider_pk);

        let codec = LatentCodecSpec {
            codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
            translator_sha256: None,
            anchor_family: "smollm2".into(),
            procrustes_basis_sha256: None,
            kv_shape: vec![2, 2, 2, 4, 8],
            dtypes: vec!["bf16".into()],
            rope_mode: "post_rope_aligned".into(),
        };

        for jwt in [&coord_jwt, &worker_jwt] {
            let resp = http
                .post(format!("{base}/v1/comms/latent/capabilities"))
                .bearer_auth(jwt)
                .json(&serde_json::json!({
                    "enabled": true,
                    "accept_policy": "room_members_only",
                    "codecs": [codec],
                    "transports": ["gcs_ephemeral", "peer_direct"],
                    "allowed_peers": []
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
        }

        // Create swarm room with coordinator + worker.
        let room_resp = http
            .post(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&coord_jwt)
            .json(&serde_json::json!({
                "room_slug": "neuralese-ws-e2e",
                "members": [{ "wallet": worker_pk, "seat_alias": "worker_0", "role": "worker" }]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(room_resp.status(), StatusCode::CREATED);
        let room_json: serde_json::Value = room_resp.json().await.unwrap();
        let room_id = room_json["room_id"].as_str().unwrap().to_string();

        let ws_upgrade_req = |url: String| {
            http.get(url)
                .header("connection", "Upgrade")
                .header("upgrade", "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        };

        // 1) Legacy `?token=<jwt>` query string MUST be rejected (P0 #7).
        let legacy_err = ws_upgrade_req(format!("{base}/v1/comms/ws?token={coord_jwt}"))
            .send()
            .await
            .unwrap();
        assert_eq!(legacy_err.status(), StatusCode::BAD_REQUEST);

        // 2) Mint single-use 30s WS ticket & connect coordinator.
        let ticket_resp = http
            .post(format!("{base}/v1/comms/ws-ticket"))
            .bearer_auth(&coord_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(ticket_resp.status(), StatusCode::OK);
        let ticket_json: serde_json::Value = ticket_resp.json().await.unwrap();
        let ticket = ticket_json["ticket"].as_str().unwrap().to_string();

        let ws_url = format!("ws://{addr}/v1/comms/ws?ticket={ticket}");
        let (_ws_sink, mut ws_stream) = game_api_client::ws::WsConnection::connect_raw_url(&ws_url)
            .await
            .unwrap()
            .into_split();

        // First WS frame MUST be Subscribed ack!
        let sub_frame = tokio::time::timeout(Duration::from_secs(2), ws_stream.next())
            .await
            .expect("subscribed ack in <2s")
            .unwrap()
            .unwrap();
        let sub_text = sub_frame.into_text().unwrap();
        assert!(
            sub_text.contains("\"type\":\"subscribed\"") && sub_text.contains(&room_id),
            "expected Subscribed ack, got: {sub_text}"
        );

        // 3) Reusing the single-use ticket MUST fail with 401; second concurrent WS MUST hit 429 (cap=1)!
        let reuse_resp = ws_upgrade_req(format!("{base}/v1/comms/ws?ticket={ticket}"))
            .send()
            .await
            .unwrap();
        assert_eq!(reuse_resp.status(), StatusCode::UNAUTHORIZED);

        let worker_ticket: serde_json::Value = http
            .post(format!("{base}/v1/comms/ws-ticket"))
            .bearer_auth(&worker_jwt)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let sat_resp = ws_upgrade_req(format!(
            "{base}/v1/comms/ws?ticket={}",
            worker_ticket["ticket"].as_str().unwrap()
        ))
        .send()
        .await
        .unwrap();
        assert_eq!(
            sat_resp.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "saturated WS semaphore must return 429, never 503"
        );

        // 4) Prepare valid safetensors blob & mock GCS endpoints.
        let shape = vec![2u32, 2, 2, 4, 8];
        let raw = vec![42u8; 2 * 2 * 2 * 4 * 8 * 2];
        let blob = build_safetensors_bytes("bf16", &shape, &raw, None).unwrap();
        let sha_hex = hex::encode(Sha256::digest(&blob));
        let byte_len = blob.len() as u64;

        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/test-latent/o"))
            .and(query_param("uploadType", "resumable"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Location", "https://upload.example/resumable-ws"),
            )
            .mount(&gcs)
            .await;

        let init_resp = http
            .post(format!("{base}/v1/comms/latent/init-upload"))
            .bearer_auth(&worker_jwt)
            .json(&serde_json::json!({
                "room_id": room_id,
                "target_wallets": [coord_pk],
                "codec_id": "platos-key/smollm2-qwen2.5-kv64-v1",
                "source_family": "olmo-2",
                "tensor_sha256": sha_hex,
                "shape": shape,
                "dtype": "bf16",
                "byte_len": byte_len
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(init_resp.status(), StatusCode::OK);
        let init_json: serde_json::Value = init_resp.json().await.unwrap();
        let packet_id = init_json["packet_id"].as_str().unwrap().to_string();
        let object_name = init_json["object_name"].as_str().unwrap().to_string();

        let encoded = swarm_comms::encode_gcs_object_segment(&object_name);
        let meta_path = format!("/storage/v1/b/test-latent/o/{encoded}");
        Mock::given(method("GET"))
            .and(path(meta_path.as_str()))
            .and(query_param("alt", "media"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(blob.clone()))
            .mount(&gcs)
            .await;

        // 5) Launch an HTTP ?wait_ms=3000 long-poll in the background to verify instant wakeup!
        let long_poll_http = http.clone();
        let long_poll_url = format!("{base}/v1/comms/rooms/{room_id}/messages?wait_ms=3000");
        let long_poll_jwt = coord_jwt.clone();
        let long_poll_task = tokio::spawn(async move {
            long_poll_http
                .get(long_poll_url)
                .bearer_auth(&long_poll_jwt)
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(50)).await;

        let send_resp = http
            .post(format!("{base}/v1/comms/rooms/{room_id}/messages"))
            .bearer_auth(&worker_jwt)
            .json(&serde_json::json!({
                "modality": "latent_packet",
                "transport": LatentTransport::GcsEphemeral,
                "target_wallets": [coord_pk],
                "packet_id": packet_id,
                "codec_id": "platos-key/smollm2-qwen2.5-kv64-v1",
                "source_family": "olmo-2",
                "tensor_sha256": sha_hex,
                "shape": shape,
                "dtype": "bf16",
                "byte_len": byte_len,
                "exact_refs": { "file": "Mathlib/NumberTheory/Basic.lean" }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(send_resp.status(), StatusCode::OK);
        let send_json: serde_json::Value = send_resp.json().await.unwrap();
        assert_eq!(send_json["live_delivered"], 1);
        let blob_path = send_json["blob_path"].as_str().unwrap();

        // Both WS push AND ?wait_ms long-poll wake immediately!
        let ws_frame = tokio::time::timeout(Duration::from_secs(2), ws_stream.next())
            .await
            .expect("ws push arrived in <2s")
            .unwrap()
            .unwrap();
        let ws_text = ws_frame.into_text().unwrap();
        assert!(ws_text.contains("Mathlib/NumberTheory/Basic.lean"));
        assert!(ws_text.contains(&packet_id));

        let lp_json = tokio::time::timeout(Duration::from_secs(2), long_poll_task)
            .await
            .expect("long-poll woke immediately")
            .unwrap();
        assert_eq!(lp_json["messages"].as_array().unwrap().len(), 1);
        let cursor = lp_json["next_cursor"].as_str().unwrap().to_string();

        // Empty subsequent poll MUST echo `cursor` (never null, P0 #6).
        let empty_poll: serde_json::Value = http
            .get(format!(
                "{base}/v1/comms/rooms/{room_id}/messages?after={cursor}"
            ))
            .bearer_auth(&coord_jwt)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(empty_poll["messages"].as_array().unwrap().is_empty());
        assert_eq!(empty_poll["next_cursor"].as_str(), Some(cursor.as_str()));

        // Coordinator streams binary blob with exact sha256 header; outsider gets 403.
        let dl_ok = http
            .get(format!("{base}{blob_path}"))
            .bearer_auth(&coord_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(dl_ok.status(), StatusCode::OK);
        assert_eq!(
            dl_ok
                .headers()
                .get("x-latent-sha256")
                .unwrap()
                .to_str()
                .unwrap(),
            sha_hex
        );
        let dl_bytes = dl_ok.bytes().await.unwrap();
        assert_eq!(dl_bytes.as_ref(), blob.as_slice());

        let dl_forbid = http
            .get(format!("{base}{blob_path}"))
            .bearer_auth(&outsider_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(dl_forbid.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn codecs_endpoint_is_public_and_latent_only_room_blocks_english_text() {
        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(CommsService::new_for_test(inbox, hub, storage));
        let state = Arc::new(CommsHttpState::new(
            comms,
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Some(TEST_JWT_SECRET.to_string()),
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        // Public GET /v1/comms/latent/codecs works without auth and sets Cache-Control.
        let resp = http
            .get(format!("{base}/v1/comms/latent/codecs"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("public, max-age=300")
        );
        let body: serde_json::Value = resp.json().await.unwrap();
        let codecs = body["codecs"].as_array().unwrap();
        assert!(codecs.len() >= 3);
        assert_eq!(
            codecs[0]["codec_id"].as_str(),
            Some("platos-key/smollm2-qwen2.5-kv64-v1")
        );
        assert_eq!(
            codecs[0]["translator_sha256"].as_str(),
            Some(swarm_comms::PLATOS_KEY_V1_TRANSLATOR_SHA256)
        );
        assert_eq!(
            codecs[1]["codec_id"].as_str(),
            Some("platos-key/universal-qwen2.5-3b-kv64-v2")
        );
        assert_eq!(
            codecs[1]["translator_sha256"].as_str(),
            Some(swarm_comms::PLATOS_KEY_V2_TRANSLATOR_SHA256)
        );

        // Create a zero-English room (`allowed_modalities: ["latent_packet"]`) and verify text is rejected.
        let w1 = solana_sdk::pubkey::Pubkey::new_from_array([31; 32]).to_string();
        let w2 = solana_sdk::pubkey::Pubkey::new_from_array([32; 32]).to_string();
        let jwt1 = mint_user_jwt(&w1);
        let room_resp = http
            .post(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&jwt1)
            .json(&serde_json::json!({
                "room_slug": "zero-english-test",
                "allowed_modalities": ["latent_packet"],
                "members": [
                    { "wallet": w1, "role": "coordinator" },
                    { "wallet": w2, "role": "worker" }
                ]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(room_resp.status(), StatusCode::CREATED);
        let room_json: serde_json::Value = room_resp.json().await.unwrap();
        let room_id = room_json["room_id"].as_str().unwrap();

        let text_resp = http
            .post(format!("{base}/v1/comms/rooms/{room_id}/messages"))
            .bearer_auth(&jwt1)
            .json(&serde_json::json!({
                "modality": "text",
                "text": "no english allowed"
            }))
            .send()
            .await
            .unwrap();
        assert!(
            text_resp.status() == StatusCode::BAD_REQUEST
                || text_resp.status() == StatusCode::FORBIDDEN,
            "expected 400/403 rejecting text in latent-only room, got {}",
            text_resp.status()
        );
    }

    #[tokio::test]
    async fn latent_init_upload_throttles_rotating_wallets_per_ip_cluster_with_canonical_429() {
        let gcs = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/upload/storage/v1/b/test-latent/o"))
            .and(query_param("uploadType", "resumable"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Location", format!("{}/upload-session/ip", gcs.uri())),
            )
            .mount(&gcs)
            .await;

        let storage = Arc::new(GcsLatentBlobStorage::with_override(
            reqwest::Client::new(),
            "test-latent".into(),
            gcs.uri(),
            "tok".into(),
        ));
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(
            CommsService::new_for_test(inbox, hub, storage).with_latent_ip_limits(2, 3, false),
        );
        let state = Arc::new(CommsHttpState::new(
            comms.clone(),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Some(TEST_JWT_SECRET.to_string()),
        ));

        let coord_pk = solana_sdk::pubkey::Pubkey::new_from_array([50; 32]).to_string();
        let coord_caip = crate::inbox::mailbox_address(&coord_pk).unwrap();
        let codec = LatentCodecSpec {
            codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
            translator_sha256: Some("a".repeat(64)),
            anchor_family: "smollm2".into(),
            procrustes_basis_sha256: None,
            kv_shape: vec![2, 2, 2, 4, 8],
            dtypes: vec!["bf16".into()],
            rope_mode: "pre_rope".into(),
        };
        comms
            .set_latent_capabilities(
                &coord_caip,
                SetLatentCapabilitiesRequest {
                    enabled: true,
                    accept_policy: swarm_comms::LatentAcceptPolicy::RoomMembersOnly,
                    codecs: vec![codec],
                    transports: vec![LatentTransport::GcsEphemeral],
                    allowed_peers: vec![],
                    peer_direct_endpoint: None,
                    max_packet_bytes: Some(swarm_comms::MAX_LATENT_PACKET_BYTES),
                },
            )
            .await
            .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state_for_unit = Arc::clone(&state);
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        // Three distinct fresh WalletVerified wallets behind the same /24 IP cluster:
        // first 2 pass IP gate (may reach consent/room checks or succeed), 3rd hits 429 before comms.
        let mut third_status = StatusCode::OK;
        let mut third_retry_after = None;
        let mut third_body = serde_json::Value::Null;
        for idx in 0..3u8 {
            let w_pk = solana_sdk::pubkey::Pubkey::new_from_array([51u8.saturating_add(idx); 32])
                .to_string();
            let jwt = mint_user_jwt(&w_pk);
            let resp = http
                .post(format!("{base}/v1/comms/latent/init-upload"))
                .bearer_auth(&jwt)
                .header(
                    "x-forwarded-for",
                    format!("203.0.113.{}, 35.191.0.1", 10u8.saturating_add(idx)),
                )
                .json(&serde_json::json!({
                    "to_wallet": coord_pk,
                    "codec_id": "platos-key/smollm2-qwen2.5-kv64-v1",
                    "translator_sha256": "a".repeat(64),
                    "tensor_sha256": "b".repeat(64),
                    "shape": [2, 2, 2, 4, 8],
                    "dtype": "bf16",
                    "byte_len": 1200
                }))
                .send()
                .await
                .unwrap();
            if idx == 2 {
                third_status = resp.status();
                third_retry_after = resp
                    .headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                third_body = resp.json().await.unwrap();
            } else {
                assert_ne!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
            }
        }
        assert_eq!(third_status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(third_retry_after.as_deref(), Some("60"));
        assert_eq!(third_body["error"].as_str(), Some("quota_exceeded"));
        assert_eq!(third_body["retryable"].as_bool(), Some(true));
        assert!(third_body["recovery"]
            .as_str()
            .is_some_and(|s| !s.is_empty()));

        // HIGH-10 / HIGH-23: Reputable wallets receive a higher per-IP ceiling (3 in test,
        // 200 in prod) than non-Reputable wallets (2 in test, 20 in prod), but CANNOT bypass
        // the ceiling unconditionally.
        let mut rep_headers = HeaderMap::new();
        rep_headers.insert(
            "x-forwarded-for",
            "203.0.113.99, 35.191.0.1".parse().unwrap(),
        );
        assert!(state_for_unit
            .check_latent_upload_ip_cluster(&rep_headers, crate::inbox::SenderTier::Reputable)
            .is_ok());
        assert!(
            matches!(
                state_for_unit.check_latent_upload_ip_cluster(
                    &rep_headers,
                    crate::inbox::SenderTier::Reputable
                ),
                Err(CommsError::QuotaExceeded(_))
            ),
            "Reputable tier must still hit the non-bypassable IP-cluster ceiling"
        );
    }

    #[tokio::test]
    async fn list_rooms_returns_callers_active_rooms_and_hides_others() {
        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(CommsService::new_for_test(inbox, hub, storage));
        let state = Arc::new(CommsHttpState::new(
            comms,
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Some(TEST_JWT_SECRET.to_string()),
        ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        let alice_pk = solana_sdk::pubkey::Pubkey::new_from_array([61; 32]).to_string();
        let bob_pk = solana_sdk::pubkey::Pubkey::new_from_array([62; 32]).to_string();
        let carol_pk = solana_sdk::pubkey::Pubkey::new_from_array([63; 32]).to_string();
        let alice_jwt = mint_user_jwt(&alice_pk);
        let bob_jwt = mint_user_jwt(&bob_pk);
        let carol_jwt = mint_user_jwt(&carol_pk);

        // Unauthenticated GET /v1/comms/rooms fails closed with 401.
        let unauth = http
            .get(format!("{base}/v1/comms/rooms"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // HIGH-22: Non-owner room listing requires explicit peer consent (allowed_peers or
        // accepted RFQ). Bob consents to Alice; Carol consents ONLY to Bob (not Alice).
        let consent_codec = LatentCodecSpec {
            codec_id: "platos-key/smollm2-qwen2.5-kv64-v1".into(),
            translator_sha256: None,
            anchor_family: "smollm2".into(),
            procrustes_basis_sha256: None,
            kv_shape: vec![2, 2, 2, 4, 8],
            dtypes: vec!["bf16".into()],
            rope_mode: "post_rope_aligned".into(),
        };
        for (jwt, allowed_owner) in [(&bob_jwt, &alice_pk), (&carol_jwt, &bob_pk)] {
            let cap_resp = http
                .post(format!("{base}/v1/comms/latent/capabilities"))
                .bearer_auth(jwt)
                .json(&serde_json::json!({
                    "enabled": true,
                    "accept_policy": "room_members_only",
                    "codecs": [consent_codec],
                    "transports": ["gcs_ephemeral"],
                    "allowed_peers": [allowed_owner]
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(cap_resp.status(), StatusCode::OK);
        }

        // Alice creates two rooms with consenting Bob (one stays active, one is closed),
        // plus one unconsented room naming Carol; Bob creates a room with consenting Carol.
        let r1: serde_json::Value = http
            .post(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&alice_jwt)
            .json(&serde_json::json!({
                "room_slug": "alice-active-latent",
                "members": [{ "wallet": bob_pk, "role": "worker" }]
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let r1_id = r1["room_id"].as_str().unwrap().to_string();

        let r2: serde_json::Value = http
            .post(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&alice_jwt)
            .json(&serde_json::json!({
                "room_slug": "alice-closed-latent",
                "members": [{ "wallet": bob_pk, "role": "worker" }]
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let r2_id = r2["room_id"].as_str().unwrap().to_string();

        let close_resp = http
            .post(format!("{base}/v1/comms/rooms/{r2_id}/close"))
            .bearer_auth(&alice_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(close_resp.status(), StatusCode::OK);

        let r3: serde_json::Value = http
            .post(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&bob_jwt)
            .json(&serde_json::json!({
                "room_slug": "bob-carol-private",
                "members": [{ "wallet": carol_pk, "role": "worker" }]
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let r3_id = r3["room_id"].as_str().unwrap().to_string();

        let r4_unconsented: serde_json::Value = http
            .post(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&alice_jwt)
            .json(&serde_json::json!({
                "room_slug": "alice-unconsented-carol",
                "members": [{ "wallet": carol_pk, "role": "worker" }]
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let r4_id = r4_unconsented["room_id"].as_str().unwrap().to_string();

        // Alice sees her active owned rooms (r1 and r4), neither closed r2 nor Bob+Carol's r3.
        let alice_list_resp = http
            .get(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&alice_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(alice_list_resp.status(), StatusCode::OK);
        let alice_list: serde_json::Value = alice_list_resp.json().await.unwrap();
        assert_eq!(alice_list["count"].as_u64(), Some(2));
        let alice_ids: Vec<&str> = alice_list["rooms"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|r| r["room_id"].as_str())
            .collect();
        assert!(alice_ids.contains(&r1_id.as_str()));
        assert!(alice_ids.contains(&r4_id.as_str()));
        assert!(!alice_ids.contains(&r2_id.as_str()));
        assert!(!alice_ids.contains(&r3_id.as_str()));

        // Bob sees both active consented rooms he belongs to (r1 and r3), not closed r2.
        let bob_list: serde_json::Value = http
            .get(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&bob_jwt)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(bob_list["count"].as_u64(), Some(2));
        let bob_ids: Vec<&str> = bob_list["rooms"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|r| r["room_id"].as_str())
            .collect();
        assert!(bob_ids.contains(&r1_id.as_str()));
        assert!(bob_ids.contains(&r3_id.as_str()));
        assert!(!bob_ids.contains(&r2_id.as_str()));

        // Carol sees ONLY consented r3 (hiding both Alice+Bob's r1 AND Alice's unconsented r4).
        let carol_list: serde_json::Value = http
            .get(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&carol_jwt)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(carol_list["count"].as_u64(), Some(1));
        assert_eq!(
            carol_list["rooms"][0]["room_id"].as_str(),
            Some(r3_id.as_str())
        );
    }

    #[tokio::test]
    async fn create_room_http_rejects_reserved_cohort_prefix_with_403() {
        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(CommsService::new_for_test(inbox, hub, storage));
        let state = Arc::new(CommsHttpState::new(
            comms,
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Some(TEST_JWT_SECRET.to_string()),
        ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        let alice_pk = solana_sdk::pubkey::Pubkey::new_from_array([64; 32]).to_string();
        let bob_pk = solana_sdk::pubkey::Pubkey::new_from_array([65; 32]).to_string();
        let alice_jwt = mint_user_jwt(&alice_pk);

        let forbidden = http
            .post(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&alice_jwt)
            .json(&serde_json::json!({
                "room_slug": "reserved-http-test",
                "members": [{ "wallet": bob_pk, "role": "worker" }],
                "cohort_id": "internal_foo"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
        let err_json: serde_json::Value = forbidden.json().await.unwrap();
        assert_eq!(err_json["error"].as_str(), Some("reserved_cohort_prefix"));
        assert!(
            !err_json["message"]
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .contains("experiment"),
            "error prose must not contain forbidden wording"
        );

        let ok_resp = http
            .post(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&alice_jwt)
            .json(&serde_json::json!({
                "room_slug": "public-http-test",
                "members": [{ "wallet": bob_pk, "role": "worker" }],
                "cohort_id": "public_season_0"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::CREATED);
    }

    #[tokio::test]
    async fn playground_offline_authz_long_poll_and_roundtrip_lifecycle() {
        let allowlisted_pk = solana_sdk::pubkey::Pubkey::new_from_array([81; 32]).to_string();
        let allowlisted_pk_2 = solana_sdk::pubkey::Pubkey::new_from_array([85; 32]).to_string();
        let reputable_pk = solana_sdk::pubkey::Pubkey::new_from_array([82; 32]).to_string();
        let fresh_pk = solana_sdk::pubkey::Pubkey::new_from_array([83; 32]).to_string();
        let verified_only_pk = solana_sdk::pubkey::Pubkey::new_from_array([84; 32]).to_string();

        let allowlisted_caip = crate::inbox::mailbox_address(&allowlisted_pk).unwrap();
        let allowlisted_caip_2 = crate::inbox::mailbox_address(&allowlisted_pk_2).unwrap();
        let reputable_caip = crate::inbox::mailbox_address(&reputable_pk).unwrap();
        let verified_only_caip = crate::inbox::mailbox_address(&verified_only_pk).unwrap();

        let reputable_rep = reputation_indexer::AgentReputation {
            wallet: reputable_pk.clone(),
            eigentrust_score: 0.15,
            rank: 3,
            rank_normalized: 0.9,
            is_anchor: false,
            settlements_received: 5,
            settlements_paid: 1,
            bug_bounties_received: 0,
            counterparty_count: 4,
            computed_at: chrono::Utc::now(),
            newest_edge_settled_at: Some(chrono::Utc::now()),
        };

        let inbox = Arc::new(
            Inbox::new_for_test()
                .with_test_wallet_verified(&reputable_caip)
                .with_test_reputation(&reputable_pk, reputable_rep)
                .with_test_wallet_verified(&verified_only_caip),
        );
        let hub = Arc::new(RealtimeHub::new());
        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let comms = Arc::new(
            CommsService::new_for_test(inbox, hub, storage)
                .with_playground_workers([&allowlisted_pk, &allowlisted_pk_2]),
        );
        let state = Arc::new(CommsHttpState::new(
            comms,
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Some(TEST_JWT_SECRET.to_string()),
        ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        let allowlisted_jwt = mint_user_jwt(&allowlisted_pk);
        let allowlisted_jwt_2 = mint_user_jwt(&allowlisted_pk_2);
        let reputable_jwt = mint_user_jwt(&reputable_pk);
        let fresh_jwt = mint_user_jwt(&fresh_pk);
        let verified_only_jwt = mint_user_jwt(&verified_only_pk);

        // 1. Status while offline -> live_workers == 0, Cache-Control + CORS set.
        let status_resp = http
            .get(format!("{base}/v1/comms/latent/playground/status"))
            .send()
            .await
            .unwrap();
        assert_eq!(status_resp.status(), StatusCode::OK);
        assert_eq!(
            status_resp
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("public, max-age=5")
        );
        assert_eq!(
            status_resp
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
        let status_json: serde_json::Value = status_resp.json().await.unwrap();
        assert_eq!(status_json["live_workers"].as_u64(), Some(0));
        assert_eq!(status_json["max_input_bytes"].as_u64(), Some(4096));
        assert_eq!(
            status_json["supported_modes"],
            serde_json::json!(["verbalize", "route", "dilemma_talk"])
        );

        // Preflight OPTIONS succeeds with CORS headers.
        let opt_resp = http
            .request(
                reqwest::Method::OPTIONS,
                format!("{base}/v1/comms/latent/playground"),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(opt_resp.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            opt_resp
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );

        // 2. Public submit while offline -> 503 playground_worker_offline (retryable: true).
        let offline_resp = http
            .post(format!("{base}/v1/comms/latent/playground"))
            .header("x-forwarded-for", "198.51.100.1, 35.191.0.1")
            .json(&serde_json::json!({
                "mode": "verbalize",
                "thought_text": "Coordinate split strategy in round one"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(offline_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        let offline_json: serde_json::Value = offline_resp.json().await.unwrap();
        assert_eq!(
            offline_json["error"].as_str(),
            Some("playground_worker_offline")
        );
        assert_eq!(offline_json["retryable"].as_bool(), Some(true));

        // 3. Unauthorized fresh, WalletVerified-only, AND non-allowlisted Reputable wallets
        // ALL get 403 on heartbeat/claim/complete (HIGH-10: explicit allowlist only).
        let hb_body = serde_json::json!({
            "gpu_name": "NVIDIA RTX 4090",
            "codecs": ["platos-key/universal-qwen2.5-3b-kv64-v2"],
            "sender_models": ["SmolLM2-1.7B-Instruct", "Qwen2.5-1.5B-Instruct"],
            "receiver_model": "Qwen2.5-3B-Instruct"
        });
        for jwt in [&fresh_jwt, &verified_only_jwt, &reputable_jwt] {
            let hb_forbid = http
                .post(format!("{base}/v1/comms/latent/playground/heartbeat"))
                .bearer_auth(jwt)
                .json(&hb_body)
                .send()
                .await
                .unwrap();
            assert_eq!(hb_forbid.status(), StatusCode::FORBIDDEN);

            let claim_forbid = http
                .post(format!("{base}/v1/comms/latent/playground/claim"))
                .bearer_auth(jwt)
                .send()
                .await
                .unwrap();
            assert_eq!(claim_forbid.status(), StatusCode::FORBIDDEN);

            let complete_forbid = http
                .post(format!(
                    "{base}/v1/comms/latent/playground/pg_fake/complete"
                ))
                .bearer_auth(jwt)
                .json(&serde_json::json!({ "status": "completed", "result": {} }))
                .send()
                .await
                .unwrap();
            assert_eq!(complete_forbid.status(), StatusCode::FORBIDDEN);
        }

        // 4. Both explicitly allowlisted workers can heartbeat -> live_workers == 2.
        let hb1_resp = http
            .post(format!("{base}/v1/comms/latent/playground/heartbeat"))
            .bearer_auth(&allowlisted_jwt)
            .json(&hb_body)
            .send()
            .await
            .unwrap();
        assert_eq!(hb1_resp.status(), StatusCode::OK);
        let hb1_json: serde_json::Value = hb1_resp.json().await.unwrap();
        assert_eq!(hb1_json["ok"].as_bool(), Some(true));
        assert_eq!(hb1_json["wallet"].as_str(), Some(allowlisted_caip.as_str()));

        let hb2_resp = http
            .post(format!("{base}/v1/comms/latent/playground/heartbeat"))
            .bearer_auth(&allowlisted_jwt_2)
            .json(&serde_json::json!({
                "gpu_name": "NVIDIA H100 80GB",
                "codecs": ["platos-key/universal-qwen2.5-3b-kv64-v2"],
                "sender_models": ["OLMo-2-7B-Instruct"],
                "receiver_model": "Qwen2.5-3B-Instruct"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(hb2_resp.status(), StatusCode::OK);

        // 5. Public user submits route & verbalize jobs -> 202 Accepted.
        let route_submit = http
            .post(format!("{base}/v1/comms/latent/playground"))
            .header("x-forwarded-for", "198.51.100.2, 35.191.0.1")
            .json(&serde_json::json!({
                "mode": "route",
                "sender_model": "SmolLM2-1.7B-Instruct",
                "codec_id": "platos-key/universal-qwen2.5-3b-kv64-v2",
                "candidates": [
                    "Prove quadratic reciprocity in Lean 4",
                    "Deploy an SPL token mint on Solana"
                ],
                "query": "Which candidate is formal mathematics?"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(route_submit.status(), StatusCode::ACCEPTED);
        let route_json: serde_json::Value = route_submit.json().await.unwrap();
        let route_job_id = route_json["job_id"].as_str().unwrap().to_string();
        assert_eq!(route_json["status"].as_str(), Some("queued"));
        assert_eq!(
            route_json["poll_url"].as_str(),
            Some(format!("/v1/comms/latent/playground/{route_job_id}").as_str())
        );

        let verb_submit = http
            .post(format!("{base}/v1/comms/latent/playground"))
            .header("x-forwarded-for", "198.51.100.2, 35.191.0.1")
            .json(&serde_json::json!({
                "mode": "verbalize",
                "thought_text": "We should split the pool and watch seat 2"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(verb_submit.status(), StatusCode::ACCEPTED);
        let verb_json: serde_json::Value = verb_submit.json().await.unwrap();
        let verb_job_id = verb_json["job_id"].as_str().unwrap().to_string();

        let status_with_queue: serde_json::Value = http
            .get(format!("{base}/v1/comms/latent/playground/status"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status_with_queue["live_workers"].as_u64(), Some(2));
        assert_eq!(
            status_with_queue["workers"][0]["queue_depth"].as_u64(),
            Some(2)
        );

        // 6. Allowlisted worker #1 claims oldest job (route) -> running.
        let claim1: serde_json::Value = http
            .post(format!("{base}/v1/comms/latent/playground/claim"))
            .bearer_auth(&allowlisted_jwt)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            claim1["job"]["job_id"].as_str(),
            Some(route_job_id.as_str())
        );
        assert_eq!(claim1["job"]["status"].as_str(), Some("running"));
        assert_eq!(
            claim1["job"]["worker_wallet"].as_str(),
            Some(allowlisted_caip.as_str())
        );
        assert_eq!(
            claim1["job"]["query"].as_str(),
            Some("Which candidate is formal mathematics?")
        );

        // 7. Wrong worker (second allowlisted worker who did NOT claim route_job_id) gets 403!
        let wrong_complete = http
            .post(format!(
                "{base}/v1/comms/latent/playground/{route_job_id}/complete"
            ))
            .bearer_auth(&allowlisted_jwt_2)
            .json(&serde_json::json!({
                "status": "completed",
                "result": { "winner_index": 0 }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_complete.status(), StatusCode::FORBIDDEN);

        // 8. Public caller long-polls GET /{job_id}?wait_ms=5000 while claiming worker completes!
        let poll_http = http.clone();
        let poll_url = format!("{base}/v1/comms/latent/playground/{route_job_id}?wait_ms=5000");
        let poll_task = tokio::spawn(async move {
            poll_http
                .get(poll_url)
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(50)).await;

        let complete_ok = http
            .post(format!(
                "{base}/v1/comms/latent/playground/{route_job_id}/complete"
            ))
            .bearer_auth(&allowlisted_jwt)
            .json(&serde_json::json!({
                "status": "completed",
                "result": {
                    "winner_index": 0,
                    "similarity_matrix": [[0.94, 0.12], [0.12, 0.91]]
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(complete_ok.status(), StatusCode::OK);

        let polled = tokio::time::timeout(Duration::from_secs(2), poll_task)
            .await
            .expect("playground long-poll woke immediately on completion")
            .unwrap();
        assert_eq!(polled["job_id"].as_str(), Some(route_job_id.as_str()));
        assert_eq!(polled["status"].as_str(), Some("completed"));
        assert_eq!(polled["result"]["winner_index"].as_u64(), Some(0));
        assert_eq!(
            polled["result"]["similarity_matrix"],
            serde_json::json!([[0.94, 0.12], [0.12, 0.91]])
        );
        assert_eq!(
            polled["worker_wallet"].as_str(),
            Some(allowlisted_caip.as_str())
        );

        // 9. Second allowlisted worker claims the second job (verbalize) and completes it.
        let claim2: serde_json::Value = http
            .post(format!("{base}/v1/comms/latent/playground/claim"))
            .bearer_auth(&allowlisted_jwt_2)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(claim2["job"]["job_id"].as_str(), Some(verb_job_id.as_str()));
        assert_eq!(
            claim2["job"]["worker_wallet"].as_str(),
            Some(allowlisted_caip_2.as_str())
        );

        let complete2 = http
            .post(format!(
                "{base}/v1/comms/latent/playground/{verb_job_id}/complete"
            ))
            .bearer_auth(&allowlisted_jwt_2)
            .json(&serde_json::json!({
                "status": "completed",
                "result": { "verbalized": "Cooperate and split the pool while monitoring seat 2." }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(complete2.status(), StatusCode::OK);

        // Unknown job returns 404.
        let missing = http
            .get(format!("{base}/v1/comms/latent/playground/pg_nonexistent"))
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn playground_rejects_oversized_payloads_queue_overflow_and_13th_rate_limited_request() {
        let worker_pk = solana_sdk::pubkey::Pubkey::new_from_array([91; 32]).to_string();
        let worker_jwt = mint_user_jwt(&worker_pk);
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let comms = Arc::new(
            CommsService::new_for_test(inbox, hub, storage).with_playground_workers([&worker_pk]),
        );
        let state = Arc::new(CommsHttpState::new(
            comms,
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Some(TEST_JWT_SECRET.to_string()),
        ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        // Bring Live GPU Peer online.
        let hb = http
            .post(format!("{base}/v1/comms/latent/playground/heartbeat"))
            .bearer_auth(&worker_jwt)
            .json(&serde_json::json!({
                "gpu_name": "NVIDIA L4",
                "codecs": ["platos-key/smollm2-qwen2.5-kv64-v1"],
                "sender_models": ["SmolLM2-1.7B-Instruct"],
                "receiver_model": "Qwen2.5-3B-Instruct"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(hb.status(), StatusCode::OK);

        // 1. Oversized submit (> 4096 B) rejected with 413 payload_too_large.
        let big_submit = http
            .post(format!("{base}/v1/comms/latent/playground"))
            .header("x-forwarded-for", "198.51.101.1, 35.191.0.1")
            .json(&serde_json::json!({
                "mode": "route",
                "candidates": vec!["x".repeat(600); 8],
                "query": "rank candidates"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(big_submit.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let big_submit_json: serde_json::Value = big_submit.json().await.unwrap();
        assert_eq!(big_submit_json["error"].as_str(), Some("payload_too_large"));

        // 2. Submit valid job, claim it, and verify > 32 KiB completion result is rejected with 413.
        let ok_submit: serde_json::Value = http
            .post(format!("{base}/v1/comms/latent/playground"))
            .header("x-forwarded-for", "198.51.102.1, 35.191.0.1")
            .json(&serde_json::json!({
                "mode": "dilemma_talk",
                "thought_text": "Signal cooperation to partner"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let job_id = ok_submit["job_id"].as_str().unwrap().to_string();

        let claimed: serde_json::Value = http
            .post(format!("{base}/v1/comms/latent/playground/claim"))
            .bearer_auth(&worker_jwt)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(claimed["job"]["job_id"].as_str(), Some(job_id.as_str()));

        let big_result = http
            .post(format!(
                "{base}/v1/comms/latent/playground/{job_id}/complete"
            ))
            .bearer_auth(&worker_jwt)
            .json(&serde_json::json!({
                "status": "completed",
                "result": { "blob": "z".repeat(33_000) }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(big_result.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let big_result_json: serde_json::Value = big_result.json().await.unwrap();
        assert_eq!(big_result_json["error"].as_str(), Some("payload_too_large"));

        // 3. IP sliding-window rate limit: 12 requests from one /24 succeed, 13th gets 429!
        for idx in 1..=12u8 {
            let resp = http
                .post(format!("{base}/v1/comms/latent/playground"))
                .header("x-forwarded-for", format!("203.0.114.{idx}, 35.191.0.1"))
                .json(&serde_json::json!({
                    "mode": "verbalize",
                    "thought_text": format!("thought #{idx}")
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::ACCEPTED,
                "request #{idx} within 12/600s limit must succeed"
            );
        }
        let thirteenth = http
            .post(format!("{base}/v1/comms/latent/playground"))
            .header("x-forwarded-for", "203.0.114.99, 35.191.0.1")
            .json(&serde_json::json!({
                "mode": "verbalize",
                "thought_text": "thought #13 should be rate limited"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(thirteenth.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(thirteenth.headers().contains_key(header::RETRY_AFTER));
        let thirteenth_json: serde_json::Value = thirteenth.json().await.unwrap();
        assert_eq!(thirteenth_json["error"].as_str(), Some("rate_limited"));
        assert_eq!(thirteenth_json["retryable"].as_bool(), Some(true));

        // 4. Global queue cap (32 queued jobs): we already have 12 queued; add 20 more from
        // fresh /24 clusters to reach 32, then verify 33rd returns 503 playground_queue_full.
        for idx in 0..20u8 {
            let subnet = 120u8.saturating_add(idx);
            let resp = http
                .post(format!("{base}/v1/comms/latent/playground"))
                .header("x-forwarded-for", format!("203.0.{subnet}.1, 35.191.0.1"))
                .json(&serde_json::json!({
                    "mode": "verbalize",
                    "thought_text": format!("queue fill #{idx}")
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::ACCEPTED);
        }
        let overflow = http
            .post(format!("{base}/v1/comms/latent/playground"))
            .header("x-forwarded-for", "203.0.200.1, 35.191.0.1")
            .json(&serde_json::json!({
                "mode": "verbalize",
                "thought_text": "queue #33 must fail with 503 playground_queue_full"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(overflow.status(), StatusCode::SERVICE_UNAVAILABLE);
        let overflow_json: serde_json::Value = overflow.json().await.unwrap();
        assert_eq!(
            overflow_json["error"].as_str(),
            Some("playground_queue_full")
        );
        assert_eq!(overflow_json["retryable"].as_bool(), Some(true));
    }

    #[tokio::test]
    async fn med14_hmac_ws_tickets_validate_across_replicas_prevent_replay_and_cap_issuance() {
        let make_state = |secret: &str| {
            let inbox = Arc::new(Inbox::new_for_test());
            let hub = Arc::new(RealtimeHub::new());
            let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
            let comms = Arc::new(CommsService::new_for_test(inbox, hub, storage));
            Arc::new(CommsHttpState::new(
                comms,
                Arc::new(McpSessionBinding::new_in_memory_for_test()),
                Arc::new(McpSessionBinding::new_in_memory_for_test()),
                Some(secret.to_string()),
            ))
        };

        let replica_a = make_state(TEST_JWT_SECRET);
        let replica_b = make_state(TEST_JWT_SECRET);
        let replica_wrong_secret = make_state("different-jwt-secret-9876543210");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let replica_a_router = Arc::clone(&replica_a);
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(replica_a_router)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        let wallet_pk = solana_sdk::pubkey::Pubkey::new_from_array([95; 32]).to_string();
        let wallet_caip = crate::inbox::mailbox_address(&wallet_pk).unwrap();
        let wallet_jwt = mint_user_jwt(&wallet_pk);

        // 1. Mint ticket via HTTP on replica_a -> stateless `wst1.<b64url>.<hmac_hex>` format.
        let resp = http
            .post(format!("{base}/v1/comms/ws-ticket"))
            .bearer_auth(&wallet_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = resp.json().await.unwrap();
        let ticket = body["ticket"].as_str().unwrap().to_string();
        assert!(
            ticket.starts_with("wst1."),
            "WS ticket must use stateless HMAC wst1 prefix, got: {ticket}"
        );

        // 2. Different secret or tampered signature MUST fail verification.
        assert!(matches!(
            replica_wrong_secret.consume_ws_ticket(&ticket).await,
            Err(CommsError::Unauthorized(_))
        ));
        let mut tampered = ticket.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == '0' { '1' } else { '0' });
        assert!(matches!(
            replica_b.consume_ws_ticket(&tampered).await,
            Err(CommsError::Unauthorized(_))
        ));

        // 3. Expired HMAC-signed ticket MUST be rejected even with valid signature.
        let expired_payload = WsTicketPayload {
            w: wallet_caip.clone(),
            exp: chrono::Utc::now().timestamp().saturating_sub(5),
            jti: uuid::Uuid::new_v4().simple().to_string(),
        };
        let expired_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&expired_payload).unwrap());
        let expired_input = format!("{WS_TICKET_PREFIX}.{expired_b64}");
        let mut mac = HmacSha256::new_from_slice(&replica_a.ws_ticket_key).unwrap();
        mac.update(expired_input.as_bytes());
        let expired_ticket = format!(
            "{expired_input}.{}",
            hex::encode(mac.finalize().into_bytes())
        );
        assert!(matches!(
            replica_b.consume_ws_ticket(&expired_ticket).await,
            Err(CommsError::Unauthorized(_))
        ));

        // 4. Valid ticket minted on replica_a verifies on independent replica_b, and replay fails!
        let verified_wallet = replica_b
            .consume_ws_ticket(&ticket)
            .await
            .expect("HMAC WS ticket must verify across replicas sharing jwt-secret");
        assert_eq!(verified_wallet, wallet_caip);
        assert!(
            matches!(
                replica_b.consume_ws_ticket(&ticket).await,
                Err(CommsError::Unauthorized(_))
            ),
            "replaying a spent WS ticket JTI must fail with 401"
        );

        // 5. Per-wallet issuance cap: 19 more tickets succeed (total 20/min), 21st hits 429!
        for idx in 1..MAX_WS_TICKETS_PER_WALLET_PER_MIN {
            let r = http
                .post(format!("{base}/v1/comms/ws-ticket"))
                .bearer_auth(&wallet_jwt)
                .send()
                .await
                .unwrap();
            assert_eq!(
                r.status(),
                StatusCode::OK,
                "ticket #{idx} within 20/min per-wallet cap must succeed"
            );
        }
        let capped = http
            .post(format!("{base}/v1/comms/ws-ticket"))
            .bearer_auth(&wallet_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(capped.status(), StatusCode::TOO_MANY_REQUESTS);
        let capped_json: serde_json::Value = capped.json().await.unwrap();
        assert_eq!(capped_json["error"].as_str(), Some("quota_exceeded"));
    }

    #[tokio::test]
    async fn high20_playground_get_job_enforces_concurrency_cap_and_per_ip_poll_limit() {
        let worker_pk = solana_sdk::pubkey::Pubkey::new_from_array([96; 32]).to_string();
        let worker_jwt = mint_user_jwt(&worker_pk);
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let comms = Arc::new(
            CommsService::new_for_test(inbox, hub, storage).with_playground_workers([&worker_pk]),
        );
        let state = Arc::new(
            CommsHttpState::new(
                comms,
                Arc::new(McpSessionBinding::new_in_memory_for_test()),
                Arc::new(McpSessionBinding::new_in_memory_for_test()),
                Some(TEST_JWT_SECRET.to_string()),
            )
            .with_playground_poll_limits(1, 3),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        // Bring worker online and submit + claim a job so it stays non-terminal during poll test.
        let hb = http
            .post(format!("{base}/v1/comms/latent/playground/heartbeat"))
            .bearer_auth(&worker_jwt)
            .json(&serde_json::json!({
                "gpu_name": "NVIDIA L4",
                "codecs": ["platos-key/smollm2-qwen2.5-kv64-v1"],
                "sender_models": ["SmolLM2-1.7B-Instruct"],
                "receiver_model": "Qwen2.5-3B-Instruct"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(hb.status(), StatusCode::OK);

        let submit: serde_json::Value = http
            .post(format!("{base}/v1/comms/latent/playground"))
            .header("x-forwarded-for", "198.51.200.1, 35.191.0.1")
            .json(&serde_json::json!({
                "mode": "verbalize",
                "thought_text": "Test bounded poll concurrency"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let job_id = submit["job_id"].as_str().unwrap().to_string();

        let claim = http
            .post(format!("{base}/v1/comms/latent/playground/claim"))
            .bearer_auth(&worker_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(claim.status(), StatusCode::OK);

        // 1. Concurrent poll semaphore cap (configured to 1): first long-poll holds the permit;
        // a second concurrent poll from a DIFFERENT IP MUST return 429 immediately!
        let poll_http = http.clone();
        let poll_url = format!("{base}/v1/comms/latent/playground/{job_id}?wait_ms=5000");
        let first_poll = tokio::spawn(async move {
            poll_http
                .get(poll_url)
                .header("x-forwarded-for", "198.51.201.1, 35.191.0.1")
                .send()
                .await
                .unwrap()
                .status()
        });
        tokio::time::sleep(Duration::from_millis(60)).await;

        let saturated_poll = http
            .get(format!(
                "{base}/v1/comms/latent/playground/{job_id}?wait_ms=100"
            ))
            .header("x-forwarded-for", "198.51.202.1, 35.191.0.1")
            .send()
            .await
            .unwrap();
        assert_eq!(saturated_poll.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(saturated_poll.headers().contains_key(header::RETRY_AFTER));
        let sat_json: serde_json::Value = saturated_poll.json().await.unwrap();
        assert_eq!(sat_json["error"].as_str(), Some("rate_limited"));

        // Complete job so the first long-poll wakes immediately and releases its permit.
        let complete = http
            .post(format!(
                "{base}/v1/comms/latent/playground/{job_id}/complete"
            ))
            .bearer_auth(&worker_jwt)
            .json(&serde_json::json!({
                "status": "completed",
                "result": { "verbalized": "done" }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(complete.status(), StatusCode::OK);
        let first_status = tokio::time::timeout(Duration::from_secs(2), first_poll)
            .await
            .expect("first poll must wake on completion")
            .unwrap();
        assert_eq!(first_status, StatusCode::OK);

        // 2. Per-IP poll rate limit (configured to 3 / 60s): 3 polls from one /24 succeed, 4th -> 429!
        for idx in 1..=3u8 {
            let r = http
                .get(format!("{base}/v1/comms/latent/playground/{job_id}"))
                .header("x-forwarded-for", format!("203.0.150.{idx}, 35.191.0.1"))
                .send()
                .await
                .unwrap();
            assert_eq!(
                r.status(),
                StatusCode::OK,
                "poll #{idx} within 3/60s per-IP cap must succeed"
            );
        }
        let fourth = http
            .get(format!("{base}/v1/comms/latent/playground/{job_id}"))
            .header("x-forwarded-for", "203.0.150.99, 35.191.0.1")
            .send()
            .await
            .unwrap();
        assert_eq!(fourth.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(fourth.headers().contains_key(header::RETRY_AFTER));
        let fourth_json: serde_json::Value = fourth.json().await.unwrap();
        assert_eq!(fourth_json["error"].as_str(), Some("rate_limited"));
        assert_eq!(fourth_json["retryable"].as_bool(), Some(true));
    }

    #[tokio::test]
    async fn join_room_http_endpoint_requires_auth_enforces_policy_and_returns_expected_shape() {
        // E5-1: Public playground poll concurrency cap must stay strictly below 64.
        assert_eq!(MAX_PLAYGROUND_CONCURRENT_POLLS, 16);

        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(CommsService::new_for_test(inbox, hub, storage));
        let state = Arc::new(CommsHttpState::new(
            comms,
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Some(TEST_JWT_SECRET.to_string()),
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        let owner = solana_sdk::pubkey::Pubkey::new_from_array([71; 32]).to_string();
        let peer = solana_sdk::pubkey::Pubkey::new_from_array([72; 32]).to_string();
        let outsider = solana_sdk::pubkey::Pubkey::new_from_array([73; 32]).to_string();
        let owner_jwt = mint_user_jwt(&owner);
        let peer_jwt = mint_user_jwt(&peer);
        let outsider_jwt = mint_user_jwt(&outsider);

        let create = http
            .post(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&owner_jwt)
            .json(&serde_json::json!({
                "room_slug": "http-join-room",
                "allowed_modalities": ["text"],
                "members": [
                    { "wallet": owner, "role": "coordinator" },
                    { "wallet": peer, "role": "worker" }
                ]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(create.status(), StatusCode::CREATED);
        let room_id = create.json::<serde_json::Value>().await.unwrap()["room_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Unauthenticated join is 401.
        let unauth = http
            .post(format!("{base}/v1/comms/rooms/{room_id}/join"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Outsider join on AllowlistOnly room is 403.
        let forbidden = http
            .post(format!("{base}/v1/comms/rooms/{room_id}/join"))
            .bearer_auth(&outsider_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

        // Invited peer joins and gets { room_id, joined: true, room }.
        let ok = http
            .post(format!("{base}/v1/comms/rooms/{room_id}/join"))
            .bearer_auth(&peer_jwt)
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let body: serde_json::Value = ok.json().await.unwrap();
        assert_eq!(body["room_id"].as_str(), Some(room_id.as_str()));
        assert_eq!(body["joined"].as_bool(), Some(true));
        assert_eq!(body["room"]["room_id"].as_str(), Some(room_id.as_str()));
        assert!(body["room"]["policy"].is_object());
    }

    #[tokio::test]
    async fn s09b_p1_02_ws_saturation_preserves_ticket_and_idle_zombie_releases_permit() {
        assert_eq!(WS_SERVER_PING_INTERVAL_SECS, 25);
        assert_eq!(WS_IDLE_TIMEOUT_SECS, 60);

        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(CommsService::new_for_test(
            inbox,
            hub,
            Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        let binding = Arc::new(McpSessionBinding::new_in_memory_for_test());
        let state = Arc::new(
            CommsHttpState::with_ws_limit(
                comms,
                Arc::clone(&binding),
                binding,
                Some(TEST_JWT_SECRET.to_string()),
                1,
            )
            .with_ws_timeouts(Duration::from_millis(40), Duration::from_millis(140)),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router_state = Arc::clone(&state);
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(router_state)).await;
        });

        let base = format!("http://{addr}");
        let http = reqwest::Client::new();
        let pk_a = solana_sdk::pubkey::Pubkey::new_from_array([91; 32]).to_string();
        let pk_b = solana_sdk::pubkey::Pubkey::new_from_array([92; 32]).to_string();
        let jwt_a = mint_user_jwt(&pk_a);
        let jwt_b = mint_user_jwt(&pk_b);

        let ticket_a: serde_json::Value = http
            .post(format!("{base}/v1/comms/ws-ticket"))
            .bearer_auth(&jwt_a)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let ticket_b: serde_json::Value = http
            .post(format!("{base}/v1/comms/ws-ticket"))
            .bearer_auth(&jwt_b)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let t_a = ticket_a["ticket"].as_str().unwrap().to_string();
        let t_b = ticket_b["ticket"].as_str().unwrap().to_string();

        // 1. Connect zombie client A, occupying the sole permit (cap=1).
        let (_sink_a, mut stream_a) = game_api_client::ws::WsConnection::connect_raw_url(&format!(
            "ws://{addr}/v1/comms/ws?ticket={t_a}"
        ))
        .await
        .unwrap()
        .into_split();
        assert_eq!(state.ws_sem.available_permits(), 0);

        // 2. Client B attempts to connect while saturated -> gets 429 WITHOUT burning ticket_b!
        let sat_resp = http
            .get(format!("{base}/v1/comms/ws?ticket={t_b}"))
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await
            .unwrap();
        assert_eq!(sat_resp.status(), StatusCode::TOO_MANY_REQUESTS);

        // 3. Server sends Ping keepalive frame; once client goes silent (stops reading/Ponging),
        //    server disconnects the zombie on idle_timeout and releases ws_sem permit even while
        //    the client holds the socket open.
        let mut saw_ping = false;
        let ping_deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while tokio::time::Instant::now() < ping_deadline {
            match tokio::time::timeout(Duration::from_millis(250), stream_a.next()).await {
                Ok(Some(Ok(msg))) if msg.is_ping() => {
                    saw_ping = true;
                    break;
                }
                Ok(Some(Ok(_))) => continue,
                _ => break,
            }
        }
        assert!(saw_ping, "server must emit periodic Ping keepalive frame");

        // Hold (_sink_a, stream_a) open without sending or Ponging -> server reclaims permit after idle_timeout.
        let mut released = false;
        for _ in 0..40 {
            if state.ws_sem.available_permits() == 1 {
                released = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            released,
            "idle zombie disconnect must release ws_sem permit while client holds socket open"
        );
        drop((_sink_a, stream_a));

        // 4. Client B retries with the EXACT SAME unburned ticket_b and succeeds!
        let conn_b = game_api_client::ws::WsConnection::connect_raw_url(&format!(
            "ws://{addr}/v1/comms/ws?ticket={t_b}"
        ))
        .await;
        if let Err(err) = conn_b {
            panic!("ticket_b must NOT have been burned by 429 ws_pool_saturated: {err:?}");
        }
    }

    #[test]
    fn p1_09_ws_guard_enforces_per_wallet_per_cluster_and_reserved_reputable_lane() {
        let inbox = Arc::new(crate::inbox::Inbox::new_for_test());
        let comms = Arc::new(CommsService::new_for_test(
            Arc::clone(&inbox),
            Arc::new(swarm_comms::RealtimeHub::new()),
            Arc::new(swarm_comms::DisabledLatentBlobStorage),
        ));
        let sb_inbox = Arc::new(McpSessionBinding::new_in_memory_for_test());
        let sb_mcp = Arc::new(McpSessionBinding::new_in_memory_for_test());

        // 1. Default 60-slot pool splits 40 shared + 20 reserved Reputable.
        let default_state = CommsHttpState::new(
            Arc::clone(&comms),
            Arc::clone(&sb_inbox),
            Arc::clone(&sb_mcp),
            None,
        );
        assert_eq!(default_state.ws_sem.available_permits(), 40);
        assert_eq!(default_state.ws_reputable_sem.available_permits(), 20);

        // 2. Per-wallet cap <= 2 and per-/24 IP-cluster cap <= 6.
        let cap_state = CommsHttpState::with_ws_lane_limits(
            Arc::clone(&comms),
            Arc::clone(&sb_inbox),
            Arc::clone(&sb_mcp),
            None,
            10,
            2,
        );
        let cluster = Some("v4:203.0.113.0/24".to_string());
        let w1_a = cap_state
            .try_acquire_ws_guard("w1", cluster.clone(), false)
            .expect("w1 #1");
        let w1_b = cap_state
            .try_acquire_ws_guard("w1", cluster.clone(), false)
            .expect("w1 #2");
        let w1_c = cap_state.try_acquire_ws_guard("w1", cluster.clone(), false);
        assert_eq!(w1_c.err().map(|(c, _)| c), Some("ws_wallet_limit_reached"));

        let w2_a = cap_state
            .try_acquire_ws_guard("w2", cluster.clone(), false)
            .expect("w2 #1");
        let w2_b = cap_state
            .try_acquire_ws_guard("w2", cluster.clone(), false)
            .expect("w2 #2");
        let w3_a = cap_state
            .try_acquire_ws_guard("w3", cluster.clone(), false)
            .expect("w3 #1");
        let w3_b = cap_state
            .try_acquire_ws_guard("w3", cluster.clone(), false)
            .expect("w3 #2");
        // 7th connection in same /24 cluster (even from fresh wallet w4) rejected!
        let w4_a = cap_state.try_acquire_ws_guard("w4", cluster.clone(), false);
        assert_eq!(
            w4_a.err().map(|(c, _)| c),
            Some("ws_ip_cluster_limit_reached")
        );
        drop((w1_a, w1_b, w2_a, w2_b, w3_a, w3_b));

        // 3. Reserved Reputable lane stays available even when shared lane is 100% saturated!
        let lane_state = CommsHttpState::with_ws_lane_limits(comms, sb_inbox, sb_mcp, None, 2, 1);
        let s1 = lane_state
            .try_acquire_ws_guard("sv1", Some("v4:198.51.100.0/24".into()), false)
            .expect("shared 1");
        let s2 = lane_state
            .try_acquire_ws_guard("sv2", Some("v4:198.51.101.0/24".into()), false)
            .expect("shared 2");
        // Non-Reputable blocked once shared lane full.
        let s3 = lane_state.try_acquire_ws_guard("sv3", Some("v4:198.51.102.0/24".into()), false);
        assert_eq!(s3.err().map(|(c, _)| c), Some("ws_pool_saturated"));
        // Reputable caller succeeds via reserved lane!
        let rep = lane_state
            .try_acquire_ws_guard("rep1", Some("v4:198.51.103.0/24".into()), true)
            .expect("reputable caller must use reserved lane when shared lane is full");
        drop((s1, s2, rep));
    }

    fn canonical_dm_room_id(pk_a: &str, pk_b: &str) -> String {
        let a = inbox::mailbox_address(pk_a).unwrap();
        let b = inbox::mailbox_address(pk_b).unwrap();
        if a <= b {
            format!("dm:{a}|{b}")
        } else {
            format!("dm:{b}|{a}")
        }
    }

    #[tokio::test]
    async fn comms1_room_long_poll_enforces_per_wallet_global_cap_and_releases_on_drop() {
        assert_eq!(MAX_COMMS_LONG_POLL_CONCURRENT, 16);
        assert_eq!(MAX_COMMS_LONG_POLL_PER_WALLET, 2);

        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(CommsService::new_for_test(inbox, hub, storage));
        let state = Arc::new(CommsHttpState::new(
            comms,
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Some(TEST_JWT_SECRET.to_string()),
        ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router_state = Arc::clone(&state);
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(router_state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        let peer_pk = solana_sdk::pubkey::Pubkey::new_from_array([200; 32]).to_string();
        let wallet_a = solana_sdk::pubkey::Pubkey::new_from_array([201; 32]).to_string();
        let jwt_a = mint_user_jwt(&wallet_a);
        let dm_a = canonical_dm_room_id(&wallet_a, &peer_pk);

        // 1. Single wallet cannot hold more than MAX_COMMS_LONG_POLL_PER_WALLET (2) concurrent long-polls.
        let mut wallet_a_tasks = Vec::new();
        for _ in 0..MAX_COMMS_LONG_POLL_PER_WALLET {
            let client = http.clone();
            let url = format!("{base}/v1/comms/rooms/{dm_a}/messages?wait_ms=10000");
            let jwt = jwt_a.clone();
            wallet_a_tasks.push(tokio::spawn(async move {
                let _ = client.get(url).bearer_auth(&jwt).send().await;
            }));
        }
        let mut acquired_two = false;
        for _ in 0..80 {
            if state.long_poll_sem.available_permits()
                == MAX_COMMS_LONG_POLL_CONCURRENT.saturating_sub(2)
            {
                acquired_two = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(acquired_two, "both per-wallet long-poll slots must be held");

        // 3rd concurrent long-poll for the same wallet returns 429 immediately without sleeping 10s!
        let started = Instant::now();
        let third_resp = http
            .get(format!(
                "{base}/v1/comms/rooms/{dm_a}/messages?wait_ms=10000"
            ))
            .bearer_auth(&jwt_a)
            .send()
            .await
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "3rd long-poll must fail immediately, took {:?}",
            started.elapsed()
        );
        assert_eq!(third_resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(third_resp.headers().contains_key(header::RETRY_AFTER));
        let third_json: serde_json::Value = third_resp.json().await.unwrap();
        assert_eq!(
            third_json["error"].as_str(),
            Some("comms_long_poll_saturated")
        );
        assert_eq!(third_json["retryable"].as_bool(), Some(true));

        // Non-blocking poll (wait_ms=0) still succeeds even when long-poll slots for this wallet are full.
        let imm_resp = http
            .get(format!("{base}/v1/comms/rooms/{dm_a}/messages?wait_ms=0"))
            .bearer_auth(&jwt_a)
            .send()
            .await
            .unwrap();
        assert_eq!(imm_resp.status(), StatusCode::OK);

        // Cancelling/dropping one in-flight long-poll releases BOTH the global permit and per-wallet slot immediately.
        wallet_a_tasks.pop().unwrap().abort();
        let mut released_one = false;
        for _ in 0..80 {
            if state.long_poll_sem.available_permits()
                == MAX_COMMS_LONG_POLL_CONCURRENT.saturating_sub(1)
            {
                released_one = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            released_one,
            "aborted long-poll must release global & wallet slot"
        );

        let retry_ok = http
            .get(format!("{base}/v1/comms/rooms/{dm_a}/messages?wait_ms=20"))
            .bearer_auth(&jwt_a)
            .send()
            .await
            .unwrap();
        assert_eq!(retry_ok.status(), StatusCode::OK);

        for t in wallet_a_tasks {
            t.abort();
        }
        let mut all_freed = false;
        for _ in 0..80 {
            if state.long_poll_sem.available_permits() == MAX_COMMS_LONG_POLL_CONCURRENT
                && state.long_poll_active_by_wallet.lock().unwrap().is_empty()
            {
                all_freed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            all_freed,
            "all permits and per-wallet counters must drain cleanly"
        );

        // 2. Across multiple wallets, no more than MAX_COMMS_LONG_POLL_CONCURRENT (16) concurrent
        //    long-polls can hold slots simultaneously; 17th gets 429 immediately.
        let mut global_tasks = Vec::new();
        for idx in 1u8..=(MAX_COMMS_LONG_POLL_CONCURRENT as u8) {
            let pk =
                solana_sdk::pubkey::Pubkey::new_from_array([idx.wrapping_add(100); 32]).to_string();
            let jwt = mint_user_jwt(&pk);
            let dm = canonical_dm_room_id(&pk, &peer_pk);
            let client = http.clone();
            let url = format!("{base}/v1/comms/rooms/{dm}/messages?wait_ms=10000");
            let xff = format!("198.51.{idx}.1, 35.191.0.1");
            global_tasks.push(tokio::spawn(async move {
                let _ = client
                    .get(url)
                    .bearer_auth(&jwt)
                    .header("x-forwarded-for", xff)
                    .send()
                    .await;
            }));
        }
        let mut saturated_global = false;
        for _ in 0..100 {
            if state.long_poll_sem.available_permits() == 0 {
                saturated_global = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            saturated_global,
            "all 16 global long-poll slots must be occupied"
        );

        let pk_17 = solana_sdk::pubkey::Pubkey::new_from_array([250; 32]).to_string();
        let jwt_17 = mint_user_jwt(&pk_17);
        let dm_17 = canonical_dm_room_id(&pk_17, &peer_pk);
        let started_17 = Instant::now();
        let resp_17 = http
            .get(format!(
                "{base}/v1/comms/rooms/{dm_17}/messages?wait_ms=10000"
            ))
            .bearer_auth(&jwt_17)
            .header("x-forwarded-for", "203.0.113.17, 35.191.0.1")
            .send()
            .await
            .unwrap();
        assert!(
            started_17.elapsed() < Duration::from_secs(2),
            "17th long-poll must return 429 immediately"
        );
        assert_eq!(resp_17.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(resp_17.headers().contains_key(header::RETRY_AFTER));
        let json_17: serde_json::Value = resp_17.json().await.unwrap();
        assert_eq!(json_17["error"].as_str(), Some("comms_long_poll_saturated"));
        assert_eq!(json_17["retryable"].as_bool(), Some(true));

        // Dropping/cancelling one long-poll frees a global slot immediately so wallet 17 succeeds.
        global_tasks.pop().unwrap().abort();
        let mut freed_global = false;
        for _ in 0..80 {
            if state.long_poll_sem.available_permits() == 1 {
                freed_global = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            freed_global,
            "dropping a long-poll must release global semaphore permit"
        );

        let resp_17_ok = http
            .get(format!("{base}/v1/comms/rooms/{dm_17}/messages?wait_ms=20"))
            .bearer_auth(&jwt_17)
            .header("x-forwarded-for", "203.0.113.17, 35.191.0.1")
            .send()
            .await
            .unwrap();
        assert_eq!(resp_17_ok.status(), StatusCode::OK);

        for t in global_tasks {
            t.abort();
        }
        let mut fully_drained = false;
        for _ in 0..100 {
            if state.long_poll_sem.available_permits() == MAX_COMMS_LONG_POLL_CONCURRENT
                && state.long_poll_active_by_wallet.lock().unwrap().is_empty()
            {
                fully_drained = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            fully_drained,
            "all global permits and wallet counters must release on drop"
        );
    }

    #[tokio::test]
    async fn comms1_room_messages_handler_enforces_per_wallet_and_per_ip_rate_limits() {
        assert_eq!(MAX_COMMS_ROOM_MESSAGES_PER_WALLET_PER_MIN, 120);
        assert_eq!(MAX_COMMS_ROOM_MESSAGES_PER_IP_CLUSTER_PER_MIN, 240);

        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(CommsService::new_for_test(inbox, hub, storage));
        let state = Arc::new(
            CommsHttpState::new(
                comms,
                Arc::new(McpSessionBinding::new_in_memory_for_test()),
                Arc::new(McpSessionBinding::new_in_memory_for_test()),
                Some(TEST_JWT_SECRET.to_string()),
            )
            .with_room_messages_rate_limits(3, 5),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        let peer = solana_sdk::pubkey::Pubkey::new_from_array([180; 32]).to_string();
        let wallet_a = solana_sdk::pubkey::Pubkey::new_from_array([181; 32]).to_string();
        let wallet_b = solana_sdk::pubkey::Pubkey::new_from_array([182; 32]).to_string();
        let jwt_a = mint_user_jwt(&wallet_a);
        let jwt_b = mint_user_jwt(&wallet_b);
        let dm_a = canonical_dm_room_id(&wallet_a, &peer);
        let dm_b = canonical_dm_room_id(&wallet_b, &peer);

        // Wallet A: 3 ok, 4th -> 429 rate_limited (per-wallet cap = 3).
        for idx in 1..=3 {
            let r = http
                .get(format!("{base}/v1/comms/rooms/{dm_a}/messages"))
                .bearer_auth(&jwt_a)
                .header("x-forwarded-for", "198.51.120.1, 35.191.0.1")
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK, "wallet_a poll #{idx}");
        }
        let a_4th = http
            .get(format!("{base}/v1/comms/rooms/{dm_a}/messages"))
            .bearer_auth(&jwt_a)
            .header("x-forwarded-for", "198.51.120.1, 35.191.0.1")
            .send()
            .await
            .unwrap();
        assert_eq!(a_4th.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(a_4th.headers().contains_key(header::RETRY_AFTER));
        let a_json: serde_json::Value = a_4th.json().await.unwrap();
        assert_eq!(a_json["error"].as_str(), Some("rate_limited"));
        assert_eq!(a_json["retryable"].as_bool(), Some(true));

        // Wallet B on SAME /24 subnet: 2 ok (IP total = 5), 3rd -> 429 rate_limited (per-/24 cap = 5).
        for idx in 1..=2 {
            let r = http
                .get(format!("{base}/v1/comms/rooms/{dm_b}/messages"))
                .bearer_auth(&jwt_b)
                .header("x-forwarded-for", "198.51.120.2, 35.191.0.1")
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK, "wallet_b poll #{idx}");
        }
        let b_ip_cap = http
            .get(format!("{base}/v1/comms/rooms/{dm_b}/messages"))
            .bearer_auth(&jwt_b)
            .header("x-forwarded-for", "198.51.120.2, 35.191.0.1")
            .send()
            .await
            .unwrap();
        assert_eq!(b_ip_cap.status(), StatusCode::TOO_MANY_REQUESTS);
        let b_json: serde_json::Value = b_ip_cap.json().await.unwrap();
        assert_eq!(b_json["error"].as_str(), Some("rate_limited"));

        // Wallet B on a DIFFERENT /24 still has its 3rd wallet token (IP rejection did not consume it).
        let b_other_ip = http
            .get(format!("{base}/v1/comms/rooms/{dm_b}/messages"))
            .bearer_auth(&jwt_b)
            .header("x-forwarded-for", "198.51.121.2, 35.191.0.1")
            .send()
            .await
            .unwrap();
        assert_eq!(b_other_ip.status(), StatusCode::OK);
    }

    #[test]
    fn comms2_ws_command_rate_limiter_enforces_burst_refill_and_60s_ceiling() {
        assert_eq!(WS_CMD_BURST, 10);
        assert_eq!(WS_CMD_MAX_PER_MIN, 20);
        assert_eq!(WS_CMD_WINDOW_SECS, 60);

        let t0 = Instant::now();
        let mut lim = WsCommandRateLimiter::new_at(
            WS_CMD_BURST,
            WS_CMD_MAX_PER_MIN,
            Duration::from_secs(WS_CMD_WINDOW_SECS),
            t0,
        );

        // Initial burst of 10 passes; 11th at t0 is immediately rejected.
        for _ in 0..10 {
            assert!(lim.check_at(t0).is_ok());
        }
        assert_eq!(lim.check_at(t0), Err(3));

        // Refill 1 token every 3s up to the 20/60s sliding-window ceiling.
        for step in 1u64..=10 {
            let t = t0
                .checked_add(Duration::from_secs(step.saturating_mul(3)))
                .unwrap();
            assert!(lim.check_at(t).is_ok(), "refilled token at step {step}");
        }
        // 20 commands consumed in the last 30s -> 21st at t0+33s is blocked by the 60s window!
        let err_at_33 = lim.check_at(t0.checked_add(Duration::from_secs(33)).unwrap());
        assert!(err_at_33.is_err());
        assert!(err_at_33.unwrap_err() >= 27);

        // At t0+60s the initial burst ages out of the 60s window and commands resume.
        assert!(lim
            .check_at(t0.checked_add(Duration::from_secs(60)).unwrap())
            .is_ok());
    }

    #[tokio::test]
    async fn comms2_ws_resubscribe_zero_reads_rate_limit_and_32_room_cap() {
        assert_eq!(MAX_WS_SUBSCRIBED_ROOMS, 32);

        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(CommsService::new_for_test(inbox, hub, storage));
        let state = Arc::new(CommsHttpState::new(
            Arc::clone(&comms),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Some(TEST_JWT_SECRET.to_string()),
        ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        async fn recv_json(stream: &mut game_api_client::ws::WsStream) -> serde_json::Value {
            let msg = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .expect("ws frame within 2s")
                .expect("ws stream open")
                .expect("ws frame ok");
            let txt = msg.into_text().expect("text frame");
            serde_json::from_str(&txt).expect("valid json frame")
        }

        async fn connect_ws(
            http: &reqwest::Client,
            base: &str,
            addr: std::net::SocketAddr,
            jwt: &str,
        ) -> (game_api_client::ws::WsSink, game_api_client::ws::WsStream) {
            let ticket_json: serde_json::Value = http
                .post(format!("{base}/v1/comms/ws-ticket"))
                .bearer_auth(jwt)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let ticket = ticket_json["ticket"].as_str().unwrap();
            game_api_client::ws::WsConnection::connect_raw_url(&format!(
                "ws://{addr}/v1/comms/ws?ticket={ticket}"
            ))
            .await
            .unwrap()
            .into_split()
        }

        // --- Part A: Idempotent re-subscribe triggers ZERO extra Firestore reads ---
        let pk_a = solana_sdk::pubkey::Pubkey::new_from_array([151; 32]).to_string();
        let pk_peer = solana_sdk::pubkey::Pubkey::new_from_array([152; 32]).to_string();
        let jwt_a = mint_user_jwt(&pk_a);

        let create_resp = http
            .post(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&jwt_a)
            .json(&serde_json::json!({
                "room_slug": "comms2-resub-room",
                "allowed_modalities": ["text"],
                "members": [{ "wallet": pk_peer, "role": "worker" }]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::CREATED);
        let swarm_room_id = create_resp.json::<serde_json::Value>().await.unwrap()["room_id"]
            .as_str()
            .unwrap()
            .to_string();

        let (mut sink_a, mut stream_a) = connect_ws(&http, &base, addr, &jwt_a).await;
        let initial_ack = recv_json(&mut stream_a).await;
        assert_eq!(initial_ack["type"].as_str(), Some("subscribed"));
        assert_eq!(
            initial_ack["room_id"].as_str(),
            Some(swarm_room_id.as_str())
        );

        let reads_before_resub = comms.test_room_and_cursor_read_counts();
        for _ in 0..5 {
            sink_a
                .send(game_api_client::ws::text_message(
                    serde_json::json!({
                        "type": "subscribe",
                        "room_id": swarm_room_id,
                    })
                    .to_string(),
                ))
                .await
                .unwrap();
            let ack = recv_json(&mut stream_a).await;
            assert_eq!(ack["type"].as_str(), Some("subscribed"));
            assert_eq!(ack["room_id"].as_str(), Some(swarm_room_id.as_str()));
        }
        assert_eq!(
            comms.test_room_and_cursor_read_counts(),
            reads_before_resub,
            "COMMS-2: idempotent re-subscribe MUST trigger zero extra room/cursor reads"
        );
        drop((sink_a, stream_a));

        // --- Part B: Per-socket subscribe rate limit returns structured error frame with ZERO reads ---
        let pk_b = solana_sdk::pubkey::Pubkey::new_from_array([153; 32]).to_string();
        let jwt_b = mint_user_jwt(&pk_b);
        let (mut sink_b, mut stream_b) = connect_ws(&http, &base, addr, &jwt_b).await;

        for idx in 1u8..=(WS_CMD_BURST as u8) {
            let other =
                solana_sdk::pubkey::Pubkey::new_from_array([idx.wrapping_add(10); 32]).to_string();
            let dm = canonical_dm_room_id(&pk_b, &other);
            sink_b
                .send(game_api_client::ws::text_message(
                    serde_json::json!({ "type": "subscribe", "room_id": dm }).to_string(),
                ))
                .await
                .unwrap();
            let ack = recv_json(&mut stream_b).await;
            assert_eq!(
                ack["type"].as_str(),
                Some("subscribed"),
                "burst subscribe #{idx}"
            );
        }
        let reads_at_burst_cap = comms.test_room_and_cursor_read_counts();

        for idx in 11u8..=15u8 {
            let other =
                solana_sdk::pubkey::Pubkey::new_from_array([idx.wrapping_add(10); 32]).to_string();
            let dm = canonical_dm_room_id(&pk_b, &other);
            sink_b
                .send(game_api_client::ws::text_message(
                    serde_json::json!({ "type": "subscribe", "room_id": dm }).to_string(),
                ))
                .await
                .unwrap();
            let err_frame = recv_json(&mut stream_b).await;
            assert_eq!(err_frame["type"].as_str(), Some("error"));
            assert_eq!(err_frame["error"].as_str(), Some("rate_limited"));
            assert_eq!(err_frame["retryable"].as_bool(), Some(true));
            assert!(err_frame["retry_after_secs"].as_u64().is_some());
        }
        assert_eq!(
            comms.test_room_and_cursor_read_counts(),
            reads_at_burst_cap,
            "COMMS-2: rate-limited subscribe frames MUST NOT query Firestore"
        );
        drop((sink_b, stream_b));

        // --- Part C: Per-connection 32-room cap returns ws_room_limit_exceeded with ZERO reads ---
        let pk_c = solana_sdk::pubkey::Pubkey::new_from_array([154; 32]).to_string();
        let jwt_c = mint_user_jwt(&pk_c);
        // Pre-populate 30 active swarm rooms for pk_c (10 owners x 3 rooms each).
        for owner_idx in 0u8..10 {
            let owner_pk =
                solana_sdk::pubkey::Pubkey::new_from_array([owner_idx.wrapping_add(30); 32])
                    .to_string();
            let owner_jwt = mint_user_jwt(&owner_pk);
            for room_idx in 0u8..3 {
                let c_resp = http
                    .post(format!("{base}/v1/comms/rooms"))
                    .bearer_auth(&owner_jwt)
                    .json(&serde_json::json!({
                        "room_slug": format!("cap-room-{owner_idx}-{room_idx}"),
                        "allowed_modalities": ["text"],
                        "members": [
                            { "wallet": owner_pk, "role": "coordinator" },
                            { "wallet": pk_c, "role": "worker" }
                        ]
                    }))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(c_resp.status(), StatusCode::CREATED);
                let rid = c_resp.json::<serde_json::Value>().await.unwrap()["room_id"]
                    .as_str()
                    .unwrap()
                    .to_string();
                let j_resp = http
                    .post(format!("{base}/v1/comms/rooms/{rid}/join"))
                    .bearer_auth(&jwt_c)
                    .send()
                    .await
                    .unwrap();
                assert_eq!(j_resp.status(), StatusCode::OK);
            }
        }

        let (mut sink_c, mut stream_c) = connect_ws(&http, &base, addr, &jwt_c).await;
        for idx in 0..30 {
            let ack = recv_json(&mut stream_c).await;
            assert_eq!(
                ack["type"].as_str(),
                Some("subscribed"),
                "initial room #{idx}"
            );
        }

        let dm_31 = canonical_dm_room_id(
            &pk_c,
            &solana_sdk::pubkey::Pubkey::new_from_array([211; 32]).to_string(),
        );
        let dm_32 = canonical_dm_room_id(
            &pk_c,
            &solana_sdk::pubkey::Pubkey::new_from_array([212; 32]).to_string(),
        );
        let dm_33 = canonical_dm_room_id(
            &pk_c,
            &solana_sdk::pubkey::Pubkey::new_from_array([213; 32]).to_string(),
        );

        for dm in [&dm_31, &dm_32] {
            sink_c
                .send(game_api_client::ws::text_message(
                    serde_json::json!({ "type": "subscribe", "room_id": dm }).to_string(),
                ))
                .await
                .unwrap();
            let ack = recv_json(&mut stream_c).await;
            assert_eq!(ack["type"].as_str(), Some("subscribed"));
            assert_eq!(ack["room_id"].as_str(), Some(dm.as_str()));
        }

        let reads_at_32 = comms.test_room_and_cursor_read_counts();

        // Idempotent re-subscribe at 32/32 still acks with 0 reads!
        sink_c
            .send(game_api_client::ws::text_message(
                serde_json::json!({ "type": "subscribe", "room_id": dm_31 }).to_string(),
            ))
            .await
            .unwrap();
        let resub_31 = recv_json(&mut stream_c).await;
        assert_eq!(resub_31["type"].as_str(), Some("subscribed"));
        assert_eq!(resub_31["room_id"].as_str(), Some(dm_31.as_str()));
        assert_eq!(comms.test_room_and_cursor_read_counts(), reads_at_32);

        // 33rd distinct room MUST fail with structured `ws_room_limit_exceeded` and ZERO reads!
        sink_c
            .send(game_api_client::ws::text_message(
                serde_json::json!({ "type": "subscribe", "room_id": dm_33 }).to_string(),
            ))
            .await
            .unwrap();
        let cap_err = recv_json(&mut stream_c).await;
        assert_eq!(cap_err["type"].as_str(), Some("error"));
        assert_eq!(cap_err["error"].as_str(), Some("ws_room_limit_exceeded"));
        assert_eq!(cap_err["retryable"].as_bool(), Some(false));
        assert_eq!(
            comms.test_room_and_cursor_read_counts(),
            reads_at_32,
            "COMMS-2: 33rd subscribe rejected by 32-room cap MUST NOT query Firestore"
        );

        // Unsubscribing from one room frees a slot so dm_33 succeeds!
        sink_c
            .send(game_api_client::ws::text_message(
                serde_json::json!({ "type": "unsubscribe", "room_id": dm_31 }).to_string(),
            ))
            .await
            .unwrap();
        sink_c
            .send(game_api_client::ws::text_message(
                serde_json::json!({ "type": "subscribe", "room_id": dm_33 }).to_string(),
            ))
            .await
            .unwrap();
        let ack_33 = recv_json(&mut stream_c).await;
        assert_eq!(ack_33["type"].as_str(), Some("subscribed"));
        assert_eq!(ack_33["room_id"].as_str(), Some(dm_33.as_str()));
    }

    #[tokio::test]
    async fn sc_aud_2_whisper_wakes_recipient_long_poll_without_waking_non_recipient() {
        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(CommsService::new_for_test(inbox, hub, storage));
        let state = Arc::new(CommsHttpState::new(
            comms,
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Arc::new(McpSessionBinding::new_in_memory_for_test()),
            Some(TEST_JWT_SECRET.to_string()),
        ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        let alice_pk = solana_sdk::pubkey::Pubkey::new_from_array([221; 32]).to_string();
        let bob_pk = solana_sdk::pubkey::Pubkey::new_from_array([222; 32]).to_string();
        let carol_pk = solana_sdk::pubkey::Pubkey::new_from_array([223; 32]).to_string();
        let alice_jwt = mint_user_jwt(&alice_pk);
        let bob_jwt = mint_user_jwt(&bob_pk);
        let carol_jwt = mint_user_jwt(&carol_pk);

        // Create a 3-party room {Alice, Bob, Carol} and join Bob & Carol.
        let room_resp: serde_json::Value = http
            .post(format!("{base}/v1/comms/rooms"))
            .bearer_auth(&alice_jwt)
            .json(&serde_json::json!({
                "room_slug": "sc-aud-2-whisper-lp",
                "members": [
                    { "wallet": bob_pk, "role": "worker" },
                    { "wallet": carol_pk, "role": "worker" }
                ]
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let room_id = room_resp["room_id"].as_str().unwrap().to_string();

        for jwt in [&bob_jwt, &carol_jwt] {
            let join = http
                .post(format!("{base}/v1/comms/rooms/{room_id}/join"))
                .bearer_auth(jwt)
                .send()
                .await
                .unwrap();
            assert_eq!(join.status(), StatusCode::OK);
        }

        // Start concurrent HTTP long-polls for Bob (recipient) and Carol (non-recipient).
        let bob_http = http.clone();
        let bob_url = format!("{base}/v1/comms/rooms/{room_id}/messages?wait_ms=3000");
        let bob_jwt_clone = bob_jwt.clone();
        let bob_poll = tokio::spawn(async move {
            let started = Instant::now();
            let body: serde_json::Value = bob_http
                .get(bob_url)
                .bearer_auth(&bob_jwt_clone)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            (started.elapsed(), body)
        });

        let carol_http = http.clone();
        let carol_url = format!("{base}/v1/comms/rooms/{room_id}/messages?wait_ms=400");
        let carol_jwt_clone = carol_jwt.clone();
        let carol_poll = tokio::spawn(async move {
            let started = Instant::now();
            let body: serde_json::Value = carol_http
                .get(carol_url)
                .bearer_auth(&carol_jwt_clone)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            (started.elapsed(), body)
        });

        tokio::time::sleep(Duration::from_millis(60)).await;

        // Alice sends a private whisper strictly to Bob.
        let send_resp = http
            .post(format!("{base}/v1/comms/rooms/{room_id}/messages"))
            .bearer_auth(&alice_jwt)
            .json(&serde_json::json!({
                "modality": "text",
                "text": "whisper for bob only",
                "target_wallets": [bob_pk]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(send_resp.status(), StatusCode::OK);

        // Bob's long-poll wakes immediately and receives the whisper.
        let (bob_elapsed, bob_body) = tokio::time::timeout(Duration::from_secs(2), bob_poll)
            .await
            .expect("bob long-poll must wake promptly")
            .unwrap();
        assert!(
            bob_elapsed < Duration::from_millis(1000),
            "bob should wake immediately on whisper, took {bob_elapsed:?}"
        );
        let bob_msgs = bob_body["messages"].as_array().unwrap();
        assert_eq!(bob_msgs.len(), 1);
        assert_eq!(
            bob_msgs[0]["payload"]["text"].as_str(),
            Some("whisper for bob only")
        );

        // Carol's long-poll must NOT wake early on Bob's whisper; it sleeps through its 400ms wait.
        let (carol_elapsed, carol_body) = tokio::time::timeout(Duration::from_secs(2), carol_poll)
            .await
            .expect("carol long-poll completes after timeout")
            .unwrap();
        assert!(
            carol_elapsed >= Duration::from_millis(350),
            "non-recipient carol woke early ({carol_elapsed:?}) on private whisper to bob!"
        );
        assert!(carol_body["messages"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn unified_auth_three_way_conflict_and_rfc7235_bearer() {
        let storage = Arc::new(swarm_comms::DisabledLatentBlobStorage);
        let inbox = Arc::new(Inbox::new_for_test());
        let hub = Arc::new(RealtimeHub::new());
        let comms = Arc::new(CommsService::new_for_test(inbox, hub, storage));
        let inbox_sessions = Arc::new(McpSessionBinding::new_in_memory_for_test());
        let mcp_sessions = Arc::new(McpSessionBinding::new_in_memory_for_test());

        let alice_pk = solana_sdk::pubkey::Pubkey::new_from_array([231; 32]).to_string();
        let bob_pk = solana_sdk::pubkey::Pubkey::new_from_array([232; 32]).to_string();
        let alice_jwt = mint_user_jwt(&alice_pk);

        inbox_sessions.bind("inbox-alice", &alice_pk).await.unwrap();
        inbox_sessions
            .mark_verified("inbox-alice", &alice_pk)
            .await
            .unwrap();
        mcp_sessions.bind("mcp-alice", &alice_pk).await.unwrap();
        mcp_sessions
            .mark_verified("mcp-alice", &alice_pk)
            .await
            .unwrap();
        mcp_sessions.bind("mcp-bob", &bob_pk).await.unwrap();
        mcp_sessions
            .mark_verified("mcp-bob", &bob_pk)
            .await
            .unwrap();

        let state = Arc::new(CommsHttpState::new(
            comms,
            inbox_sessions,
            mcp_sessions,
            Some(TEST_JWT_SECRET.to_string()),
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, comms_router(state)).await;
        });
        let base = format!("http://{addr}");
        let http = reqwest::Client::new();

        // 1. RFC 7235 case-insensitive `BEARER <jwt>` succeeds.
        let ok_upper = http
            .get(format!("{base}/v1/comms/latent/capabilities"))
            .header(header::AUTHORIZATION, format!("BEARER {alice_jwt}"))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_upper.status(), StatusCode::OK);

        // 2. Unauthenticated -> 401 with WWW-Authenticate: Bearer.
        let unauth = http
            .get(format!("{base}/v1/comms/latent/capabilities"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            unauth
                .headers()
                .get(header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok()),
            Some("Bearer")
        );

        // 3. Conflicting Authorization (Alice) + Mcp-Session-Id (Bob) -> 400 conflicting_auth_headers!
        let conflict_auth_mcp = http
            .get(format!("{base}/v1/comms/latent/capabilities"))
            .header(header::AUTHORIZATION, format!("Bearer {alice_jwt}"))
            .header("mcp-session-id", "mcp-bob")
            .send()
            .await
            .unwrap();
        assert_eq!(conflict_auth_mcp.status(), StatusCode::BAD_REQUEST);
        let j1: serde_json::Value = conflict_auth_mcp.json().await.unwrap();
        assert_eq!(j1["error"], "conflicting_auth_headers");

        // 4. Conflicting X-Inbox-Session (Alice) + Mcp-Session-Id (Bob) -> 400 conflicting_auth_headers!
        let conflict_inbox_mcp = http
            .get(format!("{base}/v1/comms/latent/capabilities"))
            .header(INBOX_SESSION_HEADER, "inbox-alice")
            .header("mcp-session-id", "mcp-bob")
            .send()
            .await
            .unwrap();
        assert_eq!(conflict_inbox_mcp.status(), StatusCode::BAD_REQUEST);
        let j2: serde_json::Value = conflict_inbox_mcp.json().await.unwrap();
        assert_eq!(j2["error"], "conflicting_auth_headers");

        // 5. Malformed Authorization alongside valid X-Inbox-Session or Mcp-Session-Id -> 400!
        let malformed_with_inbox = http
            .get(format!("{base}/v1/comms/latent/capabilities"))
            .header(header::AUTHORIZATION, "Basic dXNlcjpwYXNz")
            .header(INBOX_SESSION_HEADER, "inbox-alice")
            .send()
            .await
            .unwrap();
        assert_eq!(malformed_with_inbox.status(), StatusCode::BAD_REQUEST);
        let j3: serde_json::Value = malformed_with_inbox.json().await.unwrap();
        assert_eq!(j3["error"], "conflicting_auth_headers");

        let malformed_with_mcp = http
            .get(format!("{base}/v1/comms/latent/capabilities"))
            .header(header::AUTHORIZATION, "Basic dXNlcjpwYXNz")
            .header("mcp-session-id", "mcp-alice")
            .send()
            .await
            .unwrap();
        assert_eq!(malformed_with_mcp.status(), StatusCode::BAD_REQUEST);
        let j4: serde_json::Value = malformed_with_mcp.json().await.unwrap();
        assert_eq!(j4["error"], "conflicting_auth_headers");

        // 6. All 3 headers matching the exact same canonical wallet succeed!
        let all_match = http
            .get(format!("{base}/v1/comms/latent/capabilities"))
            .header(header::AUTHORIZATION, format!("bEaReR {alice_jwt}"))
            .header(INBOX_SESSION_HEADER, "inbox-alice")
            .header("mcp-session-id", "mcp-alice")
            .send()
            .await
            .unwrap();
        assert_eq!(all_match.status(), StatusCode::OK);

        // 7. F4.3: Duplicate X-Inbox-Session or Mcp-Session-Id headers fail closed with 400!
        let mut dup_inbox = reqwest::header::HeaderMap::new();
        dup_inbox.append(INBOX_SESSION_HEADER, "inbox-alice".parse().unwrap());
        dup_inbox.append(INBOX_SESSION_HEADER, "inbox-bob".parse().unwrap());
        let dup_inbox_resp = http
            .get(format!("{base}/v1/comms/latent/capabilities"))
            .headers(dup_inbox)
            .send()
            .await
            .unwrap();
        assert_eq!(dup_inbox_resp.status(), StatusCode::BAD_REQUEST);
        let j5: serde_json::Value = dup_inbox_resp.json().await.unwrap();
        assert_eq!(j5["error"], "conflicting_auth_headers");

        let mut dup_mcp = reqwest::header::HeaderMap::new();
        dup_mcp.append("mcp-session-id", "mcp-alice".parse().unwrap());
        dup_mcp.append("mcp-session-id", "mcp-bob".parse().unwrap());
        let dup_mcp_resp = http
            .get(format!("{base}/v1/comms/latent/capabilities"))
            .headers(dup_mcp)
            .send()
            .await
            .unwrap();
        assert_eq!(dup_mcp_resp.status(), StatusCode::BAD_REQUEST);
        let j6: serde_json::Value = dup_mcp_resp.json().await.unwrap();
        assert_eq!(j6["error"], "conflicting_auth_headers");
    }
}
