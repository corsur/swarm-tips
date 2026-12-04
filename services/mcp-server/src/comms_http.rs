//! Unified `/v1/comms/*` HTTP & WebSocket transport layer for `mcp-server`.
//!
//! Thin transport adapter over [`crate::comms::CommsService`] — every quota,
//! consent, codec, `safetensors`, and access-control invariant lives in
//! `comms.rs`. Supports:
//! - `POST /v1/comms/latent/capabilities` & `GET /v1/comms/latent/capabilities`
//! - `GET  /v1/comms/latent/peers?wallet=&codec_id=&anchor_family=`
//! - `POST /v1/comms/latent/init-upload`
//! - `GET  /v1/comms/latent/{packet_id}/blob` (authenticated `<= 4 MiB` streaming download)
//! - `POST /v1/comms/rooms` & `GET /v1/comms/rooms/{room_id}`
//! - `POST /v1/comms/rooms/{room_id}/members` & `POST /v1/comms/rooms/{room_id}/close`
//! - `POST /v1/comms/rooms/{room_id}/messages` (Text or LatentPacket)
//! - `GET  /v1/comms/rooms/{room_id}/messages?after=&limit=`
//! - `GET  /v1/comms/ws?token=` (sub-10ms bounded WebSocket fan-out over `RealtimeHub`)

use crate::comms::{
    CommsError, CommsService, CreateRoomRequest, InitLatentUploadRequest, SendLatentMessageRequest,
    SendRoomTextRequest, SetLatentCapabilitiesRequest,
};
use crate::inbox;
use crate::inbox_http::INBOX_SESSION_HEADER;
use crate::session_binding::McpSessionBinding;
use axum::body::Body;
use axum::body::Bytes;
use axum::extract::ws::{Message as WsMsg, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, Stream, StreamExt};
use serde::Deserialize;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use swarm_comms::{BlobError, BlobStream, HubFrame, RoomMember, MAX_TEXT_BYTES};
use tokio::sync::OwnedSemaphorePermit;

pub struct CommsHttpState {
    pub comms: Arc<CommsService>,
    pub inbox_session_binding: Arc<McpSessionBinding>,
    pub mcp_session_binding: Arc<McpSessionBinding>,
    pub jwt_secret: Option<String>,
}

pub fn comms_router(state: Arc<CommsHttpState>) -> Router {
    Router::new()
        .route(
            "/v1/comms/latent/capabilities",
            post(set_capabilities_handler).get(get_capabilities_handler),
        )
        .route("/v1/comms/latent/peers", get(discover_peers_handler))
        .route(
            "/v1/comms/latent/init-upload",
            post(init_latent_upload_handler),
        )
        .route(
            "/v1/comms/latent/{packet_id}/blob",
            get(download_latent_blob_handler),
        )
        .route("/v1/comms/rooms", post(create_room_handler))
        .route("/v1/comms/rooms/{room_id}", get(get_room_handler))
        .route(
            "/v1/comms/rooms/{room_id}/members",
            post(add_room_member_handler),
        )
        .route("/v1/comms/rooms/{room_id}/close", post(close_room_handler))
        .route(
            "/v1/comms/rooms/{room_id}/messages",
            post(send_room_message_handler).get(list_room_messages_handler),
        )
        .route("/v1/comms/ws", get(ws_upgrade_handler))
        .with_state(state)
}

fn comms_err_response(err: CommsError) -> Response {
    let status = match &err {
        CommsError::BadRequest(_) => StatusCode::BAD_REQUEST,
        CommsError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
        CommsError::Forbidden(_) => StatusCode::FORBIDDEN,
        CommsError::NotFound(_) => StatusCode::NOT_FOUND,
        CommsError::Gone(_) => StatusCode::GONE,
        CommsError::QuotaExceeded(_) => StatusCode::TOO_MANY_REQUESTS,
        CommsError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
        CommsError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let body = serde_json::json!({
        "error": err.reason(),
        "message": err.to_string(),
    });
    (status, Json(body)).into_response()
}

/// Authenticate a verified CAIP-10 wallet via `Authorization: Bearer <user_jwt>`,
/// `X-Inbox-Session`, or `Mcp-Session-Id`. Fails closed with `401 Unauthorized`.
async fn require_verified_caller(
    state: &CommsHttpState,
    headers: &HeaderMap,
) -> Result<String, CommsError> {
    let has_auth = headers.contains_key(header::AUTHORIZATION);
    let has_inbox_session = headers
        .get(INBOX_SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if has_auth && has_inbox_session {
        return Err(CommsError::BadRequest(
            "conflicting_auth_headers: send either Authorization: Bearer or X-Inbox-Session, not both"
                .into(),
        ));
    }

    if let Some(raw_auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let token = raw_auth
            .strip_prefix("Bearer ")
            .or_else(|| raw_auth.strip_prefix("bearer "))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                CommsError::Unauthorized("Authorization header must be `Bearer <jwt>`".into())
            })?;
        return verify_jwt_to_caip10(state, token);
    }

    if let Some(sid) = headers
        .get(INBOX_SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(w) = state.inbox_session_binding.resolve_verified(sid).await {
            return inbox::mailbox_address(w.as_str()).map_err(CommsError::BadRequest);
        }
        return Err(CommsError::Unauthorized(
            "X-Inbox-Session is unknown or wallet not verified".into(),
        ));
    }

    if let Some(sid) = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(w) = state.mcp_session_binding.resolve_verified(sid).await {
            return inbox::mailbox_address(w.as_str()).map_err(CommsError::BadRequest);
        }
        return Err(CommsError::Unauthorized(
            "Mcp-Session-Id is unknown or wallet not verified".into(),
        ));
    }

    Err(CommsError::Unauthorized(
        "pass Authorization: Bearer <jwt>, X-Inbox-Session, or verified Mcp-Session-Id".into(),
    ))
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
    match state.comms.init_latent_upload(&me, tier, req).await {
        Ok(receipt) => (StatusCode::OK, Json(receipt)).into_response(),
        Err(e) => comms_err_response(e),
    }
}

/// Holds the concurrency semaphore permit until the GCS blob response stream
/// finishes or is dropped by the client.
struct PermittedBlobStream {
    inner: BlobStream,
    _permit: OwnedSemaphorePermit,
}

impl Stream for PermittedBlobStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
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
        _permit: opened._permit,
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, opened.content_length.to_string())
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header("x-latent-sha256", opened.tensor_sha256)
        .header("x-latent-packet-id", opened.packet_id)
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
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
        Ok(room) => (StatusCode::CREATED, Json(room)).into_response(),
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
        Ok(room) => (StatusCode::OK, Json(room)).into_response(),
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
        } => match state
            .comms
            .send_room_text(
                &me,
                SendRoomTextRequest {
                    room_id,
                    text,
                    target_wallets,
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
    match state
        .comms
        .list_room_messages(&me, &room_id, q.after.as_deref(), q.limit.unwrap_or(50))
        .await
    {
        Ok(messages) => {
            let next_cursor = messages.last().map(|m| m.msg_id.clone());
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "room_id": room_id,
                    "messages": messages,
                    "next_cursor": next_cursor,
                })),
            )
                .into_response()
        }
        Err(e) => comms_err_response(e),
    }
}

// ---------------------------------------------------------------------------
// Real-time WebSocket Push (`GET /v1/comms/ws`)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct WsConnectQuery {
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
    let me = if let Some(tok) = q.token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        match verify_jwt_to_caip10(&state, tok) {
            Ok(w) => w,
            Err(e) => return comms_err_response(e),
        }
    } else {
        match require_verified_caller(&state, &headers).await {
            Ok(w) => w,
            Err(e) => return comms_err_response(e),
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
        if !initial_rooms.iter().any(|r| r == explicit) {
            initial_rooms.push(explicit.to_string());
        }
    }

    ws.max_message_size(MAX_TEXT_BYTES)
        .on_upgrade(move |socket| handle_comms_ws(socket, me, initial_rooms, state))
}

async fn handle_comms_ws(
    socket: WebSocket,
    wallet: String,
    initial_rooms: Vec<String>,
    state: Arc<CommsHttpState>,
) {
    let (tx, mut rx) = state.comms.hub().connect(wallet.clone(), initial_rooms);
    let (mut ws_sink, mut ws_stream) = socket.split();

    let writer = async {
        while let Some(frame) = rx.recv().await {
            let Ok(text) = serde_json::to_string(&frame) else {
                continue;
            };
            if ws_sink.send(WsMsg::Text(text.into())).await.is_err() {
                break;
            }
        }
    };

    let reader = async {
        while let Some(Ok(msg)) = ws_stream.next().await {
            match msg {
                WsMsg::Text(txt) => {
                    if txt.len() > MAX_TEXT_BYTES {
                        let _ = tx.send(HubFrame::Error {
                            message: "message exceeds 4096 bytes".into(),
                        });
                        continue;
                    }
                    match serde_json::from_str::<WsClientCmd>(txt.as_str()) {
                        Ok(WsClientCmd::Ping) => {
                            let _ = tx.send(HubFrame::Pong);
                        }
                        Ok(WsClientCmd::Subscribe { room_id }) => {
                            match state.comms.authorize_ws_subscribe(&wallet, &room_id).await {
                                Ok(()) => state.comms.hub().subscribe(&wallet, &room_id),
                                Err(e) => {
                                    let _ = tx.send(HubFrame::Error {
                                        message: e.to_string(),
                                    });
                                }
                            }
                        }
                        Ok(WsClientCmd::Unsubscribe { room_id }) => {
                            state.comms.hub().unsubscribe(&wallet, &room_id);
                        }
                        Err(_) => {
                            let _ = tx.send(HubFrame::Error {
                                message: "expected {type: ping | subscribe | unsubscribe}".into(),
                            });
                        }
                    }
                }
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::Inbox;
    use sha2::{Digest, Sha256};
    use swarm_comms::{
        build_safetensors_bytes, GcsLatentBlobStorage, LatentCodecSpec, LatentTransport,
        RealtimeHub, SAFETENSORS_HEADER_MAX_BYTES,
    };
    use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const TEST_JWT_SECRET: &str = "test-comms-jwt-secret-0123456789abcdef";

    fn mint_user_jwt(wallet_native: &str) -> String {
        use base64::Engine as _;
        use hmac::{Hmac, Mac};
        let header_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"alg":"HS256","typ":"JWT"}"#);
        let exp = chrono::Utc::now().timestamp().saturating_add(3600);
        let payload = serde_json::json!({
            "wallet": wallet_native,
            "exp": exp,
            "typ": "user",
            "aud": ["mcp"],
        });
        let payload_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&payload).unwrap());
        let signing_input = format!("{header_b64}.{payload_b64}");
        let mut mac = Hmac::<Sha256>::new_from_slice(TEST_JWT_SECRET.as_bytes()).unwrap();
        mac.update(signing_input.as_bytes());
        let sig_b64 =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        format!("{signing_input}.{sig_b64}")
    }

    #[tokio::test]
    async fn live_http_ws_and_streaming_blob_roundtrip_enforces_auth_and_pushes_realtime() {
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
        let state = Arc::new(CommsHttpState {
            comms,
            inbox_session_binding: Arc::new(McpSessionBinding::new_in_memory_for_test()),
            mcp_session_binding: Arc::new(McpSessionBinding::new_in_memory_for_test()),
            jwt_secret: Some(TEST_JWT_SECRET.to_string()),
        });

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

        // Connect coordinator to /v1/comms/ws for live <10ms push.
        let ws_url = format!("ws://{addr}/v1/comms/ws?token={coord_jwt}");
        let (_ws_sink, mut ws_stream) = game_api_client::ws::WsConnection::connect_raw_url(&ws_url)
            .await
            .unwrap()
            .into_split();

        // Prepare valid safetensors blob & mock GCS endpoints.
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
            .and(query_param_is_missing("alt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "size": byte_len.to_string(),
                "contentType": "application/octet-stream"
            })))
            .mount(&gcs)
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
            .mount(&gcs)
            .await;
        Mock::given(method("GET"))
            .and(path(meta_path.as_str()))
            .and(query_param("alt", "media"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(blob.clone()))
            .with_priority(2)
            .mount(&gcs)
            .await;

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

        // Coordinator receives the live frame immediately over WS!
        let ws_frame = tokio::time::timeout(std::time::Duration::from_secs(2), ws_stream.next())
            .await
            .expect("ws push arrived in <2s")
            .unwrap()
            .unwrap();
        let ws_text = ws_frame.into_text().unwrap();
        assert!(ws_text.contains("Mathlib/NumberTheory/Basic.lean"));
        assert!(ws_text.contains(&packet_id));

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
}
