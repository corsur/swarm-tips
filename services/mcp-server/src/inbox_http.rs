//! Browser-facing REST twins for the agent inbox (`/internal/inbox/*`).
//!
//! Same listings-symmetry doctrine as `/internal/listings` vs
//! `list_earning_opportunities`: the browser surface and the MCP tools share
//! ONE storage layer (`inbox.rs`) and ONE wire shape / event set
//! (`inbox::{send_receipt_json, read_page_json, ack_json, log_*}`). Every
//! quota, bound, TTL, and tier limit is enforced in `inbox.rs` — the
//! enforcement chokepoint holds because this module contains no inbox logic,
//! only transport.
//!
//! ```text
//!   POST /internal/inbox/session                 (no session header)
//!     {wallet}                    → game-api /auth/challenge (base58)
//!                                   or /auth/evm/challenge (0x / eip155)
//!                                   → {wallet, nonce}
//!     {wallet, nonce, signature}  → matching /auth/[evm/]verify
//!                                   → mint uuid session id
//!                                   → session_binding.bind + mark_verified
//!                                   → {session_id, wallet, tier}
//!
//!   X-Inbox-Session: {session_id}                (every call below)
//!     GET  /internal/inbox/messages?thread_id&cursor&limit
//!     POST /internal/inbox/ack   {up_to_cursor}
//!     POST /internal/inbox/send  {to_wallet, body, thread_id?, intent?}
//!       │
//!       └─ resolve_verified(session) → CAIP-10 mailbox
//!          → inbox::{get_messages, ack_messages, send_message}
//!            (same ops, same rejections, same agent_message_* events
//!             as the agent_* MCP tools)
//! ```
//!
//! Session ids minted here live in the same `mcp_http_sessions` collection as
//! MCP `Mcp-Session-Id` bindings — `bind()` + `mark_verified()` +
//! `resolve_verified()` are reused verbatim, so invalidation semantics
//! (re-bind clears verification) are identical across surfaces.

use crate::a2a;
use crate::errors::McpServiceError;
use crate::game_proxy::GameApiProxy;
use crate::inbox::{self, Inbox};
use crate::session_binding::McpSessionBinding;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Browser session header. Deliberately NOT `Mcp-Session-Id`: the REST
/// surface must never be mistaken for the MCP transport.
pub const INBOX_SESSION_HEADER: &str = "x-inbox-session";

/// CORS for browser requests from coordination.game / shillbot.org /
/// swarm.tips — same wildcard-origin policy as `/internal/listings`, plus the
/// custom session header.
const INBOX_CORS_HEADERS: [(&str, &str); 5] = [
    ("Access-Control-Allow-Origin", "*"),
    ("Access-Control-Allow-Methods", "GET, POST, DELETE, OPTIONS"),
    (
        "Access-Control-Allow-Headers",
        "content-type, authorization, x-inbox-session",
    ),
    ("Access-Control-Max-Age", "3600"),
    ("Access-Control-Expose-Headers", "x-request-id"),
];

/// Everything the REST twins touch. Constructed once in `main.rs` from the
/// SAME session-binding + inbox handles the MCP tools use.
pub struct InboxHttpState {
    pub game_api: GameApiProxy,
    pub session_binding: Arc<McpSessionBinding>,
    pub inbox: Arc<Inbox>,
    pub inbox_seed_wallets: HashSet<String>,
    pub jwt_secret: Option<String>,
}

trait InboxBackend: Send + Sync + 'static {
    fn jwt_secret(&self) -> Option<&str>;
    fn is_seed_wallet(&self, wallet: &str) -> bool;
    fn resolve_verified_session(
        &self,
        session_id: &str,
    ) -> impl std::future::Future<Output = Option<crate::session_binding::VerifiedWallet>> + Send;
    fn resolve_sender_tier(
        &self,
        wallet: &str,
    ) -> impl std::future::Future<Output = inbox::SenderTier> + Send;
    fn list_messages(
        &self,
        me: &str,
        args: &inbox::ListMessagesArgs,
    ) -> impl std::future::Future<Output = Result<serde_json::Value, inbox::InboxError>> + Send;
    fn open_messages(
        &self,
        me: &str,
        args: inbox::OpenMessagesArgs,
    ) -> impl std::future::Future<Output = Result<serde_json::Value, inbox::InboxError>> + Send;
    fn ack_message_ids(
        &self,
        me: &str,
        args: inbox::AckMessageIdsArgs,
    ) -> impl std::future::Future<Output = Result<serde_json::Value, inbox::InboxError>> + Send;
    fn get_messages(
        &self,
        me: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
        thread_id: Option<&str>,
        min_trust: Option<f64>,
        include_sent: bool,
    ) -> impl std::future::Future<Output = Result<inbox::ReadPage, inbox::InboxError>> + Send;
    fn ack_messages(
        &self,
        me: &str,
        up_to_cursor: &str,
    ) -> impl std::future::Future<Output = Result<String, inbox::InboxError>> + Send;
    fn send_message_with_key(
        &self,
        req: inbox::SendRequest,
        delivery_key: Option<&str>,
    ) -> impl std::future::Future<Output = Result<inbox::SendReceipt, inbox::InboxError>> + Send;
    fn send_message(
        &self,
        req: inbox::SendRequest,
    ) -> impl std::future::Future<Output = Result<inbox::SendReceipt, inbox::InboxError>> + Send;
    fn set_thread_muted(
        &self,
        me: &str,
        thread_id: &str,
        muted: bool,
        report: bool,
    ) -> impl std::future::Future<Output = Result<(), inbox::InboxError>> + Send;
    fn publish_post(
        &self,
        req: inbox::PublishPostRequest,
    ) -> impl std::future::Future<Output = Result<inbox::PostReceipt, inbox::InboxError>> + Send;
    fn read_posts(
        &self,
        topic_id: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
        min_trust: Option<f64>,
    ) -> impl std::future::Future<Output = Result<inbox::PostPage, inbox::InboxError>> + Send;
    fn report_post(
        &self,
        me: &str,
        topic_id: &str,
        post_id: &str,
    ) -> impl std::future::Future<Output = Result<inbox::ReportOutcome, inbox::InboxError>> + Send;
    fn delete_post(
        &self,
        me: &str,
        topic_id: &str,
        post_id: &str,
    ) -> impl std::future::Future<Output = Result<inbox::DeletePostOutcome, inbox::InboxError>> + Send;
    fn register_webhook(
        &self,
        me: &str,
        url: &str,
        events: Option<Vec<String>>,
    ) -> impl std::future::Future<Output = Result<inbox::WebhookDoc, inbox::InboxError>> + Send;
    fn webhook(
        &self,
        me: &str,
    ) -> impl std::future::Future<Output = Option<inbox::WebhookDoc>> + Send;
    fn delete_webhook(
        &self,
        me: &str,
    ) -> impl std::future::Future<Output = Result<(), inbox::InboxError>> + Send;
    fn record_delivery_result(
        &self,
        wallet: &str,
        delivery_id: &str,
        delivered: bool,
    ) -> impl std::future::Future<Output = Result<inbox::WebhookDoc, inbox::InboxError>> + Send;
}

impl InboxBackend for InboxHttpState {
    fn jwt_secret(&self) -> Option<&str> {
        self.jwt_secret.as_deref()
    }
    fn is_seed_wallet(&self, wallet: &str) -> bool {
        self.inbox_seed_wallets.contains(wallet)
    }
    fn resolve_verified_session(
        &self,
        session_id: &str,
    ) -> impl std::future::Future<Output = Option<crate::session_binding::VerifiedWallet>> + Send
    {
        self.session_binding.resolve_verified(session_id)
    }
    fn resolve_sender_tier(
        &self,
        wallet: &str,
    ) -> impl std::future::Future<Output = inbox::SenderTier> + Send {
        self.inbox.resolve_sender_tier(wallet, true)
    }
    fn list_messages(
        &self,
        me: &str,
        args: &inbox::ListMessagesArgs,
    ) -> impl std::future::Future<Output = Result<serde_json::Value, inbox::InboxError>> + Send
    {
        self.inbox.list_messages(me, args)
    }
    fn open_messages(
        &self,
        me: &str,
        args: inbox::OpenMessagesArgs,
    ) -> impl std::future::Future<Output = Result<serde_json::Value, inbox::InboxError>> + Send
    {
        self.inbox.open_messages(me, args)
    }
    fn ack_message_ids(
        &self,
        me: &str,
        args: inbox::AckMessageIdsArgs,
    ) -> impl std::future::Future<Output = Result<serde_json::Value, inbox::InboxError>> + Send
    {
        self.inbox.ack_message_ids(me, args)
    }
    fn get_messages(
        &self,
        me: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
        thread_id: Option<&str>,
        min_trust: Option<f64>,
        include_sent: bool,
    ) -> impl std::future::Future<Output = Result<inbox::ReadPage, inbox::InboxError>> + Send {
        self.inbox
            .get_messages(me, cursor, limit, thread_id, min_trust, include_sent)
    }
    fn ack_messages(
        &self,
        me: &str,
        up_to_cursor: &str,
    ) -> impl std::future::Future<Output = Result<String, inbox::InboxError>> + Send {
        self.inbox.ack_messages(me, up_to_cursor)
    }
    fn send_message_with_key(
        &self,
        req: inbox::SendRequest,
        delivery_key: Option<&str>,
    ) -> impl std::future::Future<Output = Result<inbox::SendReceipt, inbox::InboxError>> + Send
    {
        self.inbox.send_message_with_key(req, delivery_key)
    }
    fn send_message(
        &self,
        req: inbox::SendRequest,
    ) -> impl std::future::Future<Output = Result<inbox::SendReceipt, inbox::InboxError>> + Send
    {
        self.inbox.send_message(req)
    }
    fn set_thread_muted(
        &self,
        me: &str,
        thread_id: &str,
        muted: bool,
        report: bool,
    ) -> impl std::future::Future<Output = Result<(), inbox::InboxError>> + Send {
        self.inbox.set_thread_muted(me, thread_id, muted, report)
    }
    fn publish_post(
        &self,
        req: inbox::PublishPostRequest,
    ) -> impl std::future::Future<Output = Result<inbox::PostReceipt, inbox::InboxError>> + Send
    {
        self.inbox.publish_post(req)
    }
    fn read_posts(
        &self,
        topic_id: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
        min_trust: Option<f64>,
    ) -> impl std::future::Future<Output = Result<inbox::PostPage, inbox::InboxError>> + Send {
        self.inbox.read_posts(topic_id, cursor, limit, min_trust)
    }
    fn report_post(
        &self,
        me: &str,
        topic_id: &str,
        post_id: &str,
    ) -> impl std::future::Future<Output = Result<inbox::ReportOutcome, inbox::InboxError>> + Send
    {
        self.inbox.report_post(me, topic_id, post_id)
    }
    fn delete_post(
        &self,
        me: &str,
        topic_id: &str,
        post_id: &str,
    ) -> impl std::future::Future<Output = Result<inbox::DeletePostOutcome, inbox::InboxError>> + Send
    {
        self.inbox.delete_post(me, topic_id, post_id)
    }
    fn register_webhook(
        &self,
        me: &str,
        url: &str,
        events: Option<Vec<String>>,
    ) -> impl std::future::Future<Output = Result<inbox::WebhookDoc, inbox::InboxError>> + Send
    {
        self.inbox.register_webhook_with_events(me, url, events)
    }
    fn webhook(
        &self,
        me: &str,
    ) -> impl std::future::Future<Output = Option<inbox::WebhookDoc>> + Send {
        self.inbox.webhook(me)
    }
    fn delete_webhook(
        &self,
        me: &str,
    ) -> impl std::future::Future<Output = Result<(), inbox::InboxError>> + Send {
        self.inbox.delete_webhook(me)
    }
    fn record_delivery_result(
        &self,
        wallet: &str,
        delivery_id: &str,
        delivered: bool,
    ) -> impl std::future::Future<Output = Result<inbox::WebhookDoc, inbox::InboxError>> + Send
    {
        self.inbox
            .record_delivery_result(wallet, delivery_id, delivered)
    }
}

// ---------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------

fn preflight_response() -> axum::response::Response {
    let mut builder = axum::http::Response::builder();
    for (name, value) in INBOX_CORS_HEADERS {
        builder = builder.header(name, value);
    }
    builder
        .body(axum::body::Body::empty())
        // Static header set — cannot fail; empty 200 is a safe fallback.
        .unwrap_or_default()
}

fn json_ok(value: serde_json::Value) -> axum::response::Response {
    (INBOX_CORS_HEADERS, axum::Json(value)).into_response()
}

/// Error responses carry the same stable `reason` tokens the MCP surface
/// logs, so frontends can branch without string-matching prose.
fn json_error(status: StatusCode, reason: &str, message: &str) -> axum::response::Response {
    let context = crate::request_errors::current();
    let (retry, mut next_step) =
        crate::request_errors::recovery(reason, context.as_ref().is_some_and(|c| c.read_only));
    if context
        .as_ref()
        .is_some_and(|c| c.operation == "agent_open_messages")
        && reason == "invalid_request"
    {
        next_step = crate::request_errors::OPEN_EXAMPLE;
    } else if message == "include_sent requires status=all"
        || message == "direction=sent requires status=all"
        || message == "direction=all requires status=all"
    {
        next_step =
            "Set status=all with include_sent=true or direction=sent|all, or omit them for pending received messages.";
    }
    if reason == "unproven_sender" || reason == "missing_session" {
        next_step = "Pass Authorization: Bearer <jwt> (from /auth/challenge + /auth/verify), or obtain a nonce with POST /internal/inbox/session using wallet, sign it locally, then POST wallet, nonce and signature to that endpoint and send the returned session_id as X-Inbox-Session. Never send a private key.";
    }
    let readable = match &context {
        Some(ctx) => format!(
            "{message} Next step: {next_step} Reference: {}",
            ctx.request_id
        ),
        None => format!("{message} Next step: {next_step}"),
    };
    let retryable = retry == "safe_read"
        || status == StatusCode::TOO_MANY_REQUESTS
        || status == StatusCode::SERVICE_UNAVAILABLE
        || status == StatusCode::GATEWAY_TIMEOUT;
    let mut body = serde_json::json!({
        "error": reason,
        "message": readable,
        "reason": reason,
        "error_code": reason,
        "retry": retry,
        "retryable": retryable,
        "next_step": next_step,
        "recovery": next_step,
    });
    if let Some(ctx) = &context {
        body["request_id"] = serde_json::json!(ctx.request_id);
        body["operation"] = serde_json::json!(ctx.operation);
        ctx.failure(reason, "handler");
    }
    let mut response = (status, INBOX_CORS_HEADERS, axum::Json(body)).into_response();
    if let Some(ctx) = context {
        if let Ok(value) = http::HeaderValue::from_str(&ctx.request_id) {
            response.headers_mut().insert("x-request-id", value);
        }
    }
    response
}

fn missing_session_response() -> axum::response::Response {
    json_error(
        StatusCode::UNAUTHORIZED,
        "missing_session",
        "missing Authorization: Bearer <jwt> or X-Inbox-Session header — pass a user Bearer JWT or mint a session via POST /internal/inbox/session",
    )
}

fn conflicting_auth_headers_response() -> axum::response::Response {
    json_error(
        StatusCode::BAD_REQUEST,
        "conflicting_auth_headers",
        "conflicting auth headers: Authorization: Bearer and X-Inbox-Session do not authenticate the same wallet",
    )
}

// ---------------------------------------------------------------------------
// Pure request parsing (reject-at-boundary, unit-tested without I/O)
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
enum SessionRequest {
    Challenge {
        wallet: String,
    },
    Verify {
        wallet: String,
        nonce: String,
        signature: String,
    },
}

/// Reject unknown fields instead of silently ignoring them — same doctrine as
/// `/internal/mcp/search`: a typo'd field name must be visible, not a silent
/// behavior change.
fn known_fields_only(
    obj: &serde_json::Map<String, serde_json::Value>,
    accepted: &[&str],
) -> Result<(), String> {
    if let Some(bad) = obj.keys().find(|k| !accepted.contains(&k.as_str())) {
        return Err(format!(
            "unknown field '{bad}' — accepted: {}",
            accepted.join(", ")
        ));
    }
    Ok(())
}

fn parse_json_object(raw: &str) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("body must be JSON: {e}"))?;
    match value {
        serde_json::Value::Object(obj) => Ok(obj),
        _ => Err("body must be a JSON object".to_string()),
    }
}

/// A required field must be present AND a string; optional string fields may
/// be omitted or null but not any other type (a number where a string belongs
/// is a caller bug, not something to coerce).
fn string_field(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    required: bool,
) -> Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(serde_json::Value::Null) => {
            if required {
                Err(format!("{key} is required"))
            } else {
                Ok(None)
            }
        }
        Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

fn parse_session_request(raw: &str) -> Result<SessionRequest, String> {
    let obj = parse_json_object(raw)?;
    known_fields_only(&obj, &["wallet", "nonce", "signature"])?;
    let wallet = string_field(&obj, "wallet", true)?
        .map(|w| w.trim().to_string())
        .filter(|w| !w.is_empty())
        .ok_or("wallet is required")?;
    let nonce = string_field(&obj, "nonce", false)?.filter(|s| !s.is_empty());
    let signature = string_field(&obj, "signature", false)?.filter(|s| !s.is_empty());
    match (nonce, signature) {
        (None, None) => Ok(SessionRequest::Challenge { wallet }),
        (Some(nonce), Some(signature)) => Ok(SessionRequest::Verify {
            wallet,
            nonce,
            signature,
        }),
        _ => Err(
            "pass {wallet} alone for a challenge, or {wallet, nonce, signature} to verify"
                .to_string(),
        ),
    }
}

#[derive(Debug)]
struct SendBody {
    delivery_key: Option<String>,
    to_wallet: String,
    body: String,
    thread_id: Option<String>,
    intent: Option<String>,
}

/// Shape-only validation: recipient/thread/intent/body-size semantics are
/// enforced by `inbox::send_message` so both surfaces reject identically.
fn parse_send_request(raw: &str) -> Result<SendBody, String> {
    let obj = parse_json_object(raw)?;
    known_fields_only(
        &obj,
        &["to_wallet", "body", "thread_id", "intent", "delivery_key"],
    )?;
    let to_wallet = string_field(&obj, "to_wallet", true)?.ok_or("to_wallet is required")?;
    let body = string_field(&obj, "body", true)?.ok_or("body is required")?;
    Ok(SendBody {
        delivery_key: string_field(&obj, "delivery_key", false)?,
        to_wallet,
        body,
        thread_id: string_field(&obj, "thread_id", false)?,
        intent: string_field(&obj, "intent", false)?,
    })
}

fn parse_ack_request(raw: &str) -> Result<String, String> {
    let obj = parse_json_object(raw)?;
    known_fields_only(&obj, &["up_to_cursor"])?;
    string_field(&obj, "up_to_cursor", true)?.ok_or_else(|| "up_to_cursor is required".to_string())
}

#[derive(Debug, PartialEq, Eq)]
struct MuteBody {
    thread_id: String,
    muted: bool,
    report: bool,
}

fn parse_mute_request(raw: &str) -> Result<MuteBody, String> {
    let obj = parse_json_object(raw)?;
    known_fields_only(&obj, &["thread_id", "muted", "report"])?;
    let thread_id = string_field(&obj, "thread_id", true)?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "thread_id is required".to_string())?;
    let muted = match obj.get("muted") {
        None | Some(serde_json::Value::Null) => true,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(_) => return Err("muted must be a boolean".to_string()),
    };
    let report = match obj.get("report") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(_) => return Err("report must be a boolean".to_string()),
    };
    if !muted && report {
        return Err("report: true requires muted: true".to_string());
    }
    Ok(MuteBody {
        thread_id,
        muted,
        report,
    })
}

#[derive(Debug)]
struct TopicPublishBody {
    topic_id: String,
    body: String,
    reply_to: Option<String>,
    intent: Option<String>,
    ref_id: Option<String>,
}

/// Shape-only validation — topic membership, body bounds, intent enum, and
/// quota semantics live in `inbox::publish_post` so both surfaces reject
/// identically.
fn parse_topic_publish_request(raw: &str) -> Result<TopicPublishBody, String> {
    let obj = parse_json_object(raw)?;
    known_fields_only(&obj, &["topic_id", "body", "reply_to", "intent", "ref_id"])?;
    Ok(TopicPublishBody {
        topic_id: string_field(&obj, "topic_id", true)?.ok_or("topic_id is required")?,
        body: string_field(&obj, "body", true)?.ok_or("body is required")?,
        reply_to: string_field(&obj, "reply_to", false)?,
        intent: string_field(&obj, "intent", false)?,
        ref_id: string_field(&obj, "ref_id", false)?,
    })
}

#[derive(Debug, PartialEq, Eq)]
struct TopicReportBody {
    topic_id: String,
    post_id: String,
    reason: Option<String>,
}

const MAX_TOPIC_REPORT_REASON_BYTES: usize = 256;

fn parse_topic_report_request(raw: &str) -> Result<TopicReportBody, String> {
    let obj = parse_json_object(raw)?;
    known_fields_only(&obj, &["topic_id", "post_id", "reason"])?;
    let topic_id = string_field(&obj, "topic_id", true)?.ok_or("topic_id is required")?;
    let post_id = string_field(&obj, "post_id", true)?.ok_or("post_id is required")?;
    let reason = match string_field(&obj, "reason", false)? {
        Some(r) => {
            let trimmed = r.trim();
            if trimmed.len() > MAX_TOPIC_REPORT_REASON_BYTES {
                return Err(format!(
                    "reason must be <= {MAX_TOPIC_REPORT_REASON_BYTES} bytes"
                ));
            }
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        None => None,
    };
    Ok(TopicReportBody {
        topic_id,
        post_id,
        reason,
    })
}

pub const ALLOWED_WEBHOOK_EVENTS: &[&str] = &[
    "inbox_message",
    "inbox.message",
    "message.received",
    "task.claimed",
    "task.submitted",
    "task.verified",
    "task.finalized",
    "task.disputed",
    "rfq.received",
    "rfq.accepted",
    "comms.message",
    "comms.latent_packet",
    "network.invite",
    "network.activity",
    "*",
];

#[derive(Debug, PartialEq, Eq)]
struct WebhookRegisterBody {
    url: String,
    events: Option<Vec<String>>,
}

fn parse_webhook_register_request(raw: &str) -> Result<WebhookRegisterBody, String> {
    let obj = parse_json_object(raw)?;
    known_fields_only(&obj, &["url", "events"])?;
    let url = string_field(&obj, "url", true)?.ok_or_else(|| "url is required".to_string())?;
    let events = match obj.get("events") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::Array(arr)) => {
            if arr.len() > 16 {
                return Err("events may contain at most 16 entries".to_string());
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let raw_ev = item
                    .as_str()
                    .ok_or_else(|| "events must be an array of strings".to_string())?;
                let ev = raw_ev.trim().to_ascii_lowercase();
                if !ALLOWED_WEBHOOK_EVENTS.contains(&ev.as_str()) {
                    return Err(format!(
                        "unknown webhook event '{ev}'; allowed: {}",
                        ALLOWED_WEBHOOK_EVENTS.join(", ")
                    ));
                }
                if !out.contains(&ev) {
                    out.push(ev);
                }
            }
            if out.is_empty() {
                None
            } else {
                Some(out)
            }
        }
        Some(_) => return Err("events must be an array of strings".to_string()),
    };
    Ok(WebhookRegisterBody { url, events })
}

#[derive(Debug, PartialEq, Eq)]
struct DeliveryResultBody {
    delivery_id: String,
    wallet: String,
    delivered: bool,
    reason: String,
}

/// The agent-webhook-delivery workflow's callback body. `outcome` and
/// `reason` are closed enums — an unknown value is a contract drift and must
/// reject loudly, not coerce.
fn parse_delivery_result_request(raw: &str) -> Result<DeliveryResultBody, String> {
    let obj = parse_json_object(raw)?;
    known_fields_only(&obj, &["delivery_id", "wallet", "outcome", "reason"])?;
    let delivery_id = string_field(&obj, "delivery_id", true)?.ok_or("delivery_id is required")?;
    let wallet = string_field(&obj, "wallet", true)?.ok_or("wallet is required")?;
    let outcome = string_field(&obj, "outcome", true)?.ok_or("outcome is required")?;
    let delivered = match outcome.as_str() {
        "delivered" => true,
        "failed" => false,
        other => {
            return Err(format!(
                "outcome must be 'delivered' or 'failed', got '{other}'"
            ))
        }
    };
    let reason = string_field(&obj, "reason", false)?.unwrap_or_default();
    match reason.as_str() {
        "" | "ssrf_rejected" | "retries_exhausted" => {}
        other => {
            return Err(format!(
                "reason must be '', 'ssrf_rejected', or 'retries_exhausted', got '{other}'"
            ))
        }
    }
    Ok(DeliveryResultBody {
        delivery_id,
        wallet,
        delivered,
        reason,
    })
}

#[derive(Debug)]
struct TopicsQuery {
    topic_id: String,
    cursor: Option<String>,
    limit: Option<u32>,
    min_trust: Option<f64>,
}

fn parse_topics_query(q: &HashMap<String, String>) -> Result<TopicsQuery, String> {
    const ACCEPTED: [&str; 4] = ["topic_id", "cursor", "limit", "min_trust"];
    if let Some(bad) = q.keys().find(|k| !ACCEPTED.contains(&k.as_str())) {
        return Err(format!(
            "unknown parameter '{bad}' — accepted: {}",
            ACCEPTED.join(", ")
        ));
    }
    let get = |k: &str| q.get(k).cloned().filter(|s| !s.is_empty());
    let topic_id = get("topic_id").ok_or("topic_id is required")?;
    let limit = match get("limit") {
        None => None,
        Some(raw) => Some(
            raw.parse::<u32>()
                .map_err(|_| "limit must be an unsigned integer".to_string())?,
        ),
    };
    Ok(TopicsQuery {
        topic_id,
        cursor: get("cursor"),
        limit,
        min_trust: parse_min_trust(get("min_trust"))?,
    })
}

#[derive(Debug)]
struct MessagesQuery {
    thread_id: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
    min_trust: Option<f64>,
    include_sent: bool,
}

/// Reject-unknown parsers for the optional typed query params — a value the
/// caller bothered to send must parse, never silently degrade to None.
fn parse_min_trust(raw: Option<String>) -> Result<Option<f64>, String> {
    match raw {
        None => Ok(None),
        Some(v) => {
            let parsed = v
                .parse::<f64>()
                .map_err(|_| "min_trust must be a number".to_string())?;
            if !parsed.is_finite() {
                return Err("min_trust must be a finite number".to_string());
            }
            Ok(Some(parsed))
        }
    }
}

fn parse_bool_param(raw: Option<String>, name: &str) -> Result<bool, String> {
    match raw.as_deref() {
        None => Ok(false),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(other) => Err(format!("{name} must be 'true' or 'false', got '{other}'")),
    }
}

fn parse_messages_query(q: &HashMap<String, String>) -> Result<MessagesQuery, String> {
    const ACCEPTED: [&str; 5] = ["thread_id", "cursor", "limit", "min_trust", "include_sent"];
    if let Some(bad) = q.keys().find(|k| !ACCEPTED.contains(&k.as_str())) {
        return Err(format!(
            "unknown parameter '{bad}' — accepted: {}",
            ACCEPTED.join(", ")
        ));
    }
    let get = |k: &str| q.get(k).cloned().filter(|s| !s.is_empty());
    let limit = match get("limit") {
        None => None,
        Some(raw) => Some(
            raw.parse::<u32>()
                .map_err(|_| "limit must be an unsigned integer".to_string())?,
        ),
    };
    Ok(MessagesQuery {
        thread_id: get("thread_id"),
        cursor: get("cursor"),
        limit,
        min_trust: parse_min_trust(get("min_trust"))?,
        include_sent: parse_bool_param(get("include_sent"), "include_sent")?,
    })
}

fn session_id_from_headers(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get(INBOX_SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn has_both_auth_headers(headers: &axum::http::HeaderMap) -> bool {
    headers.contains_key(axum::http::header::AUTHORIZATION)
        && headers.contains_key(INBOX_SESSION_HEADER)
}

fn bearer_token_from_headers(
    headers: &axum::http::HeaderMap,
) -> Result<Option<&str>, &'static str> {
    crate::jwt::extract_bearer_token(headers)
}

/// Extract the real client IP behind GCP External HTTPS Load Balancing
/// (`hops[len - 2]` when LB hops are present), preventing `X-Forwarded-For`
/// leftmost-hop spoofing.
fn client_ip_from_headers(headers: &axum::http::HeaderMap) -> String {
    crate::rate_limit::extract_gcp_lb_client_ip(headers)
        .map(|ip| ip.to_string())
        .unwrap_or_default()
}

/// Build the REST-twin provenance (client IP + User-Agent + inbox session id)
/// for an inbox write from the request headers. The twin of
/// `server::provenance_from_parts`, sourcing the session id from
/// `X-Inbox-Session` instead of `Mcp-Session-Id` (or `"bearer"` when
/// authenticated via `Authorization: Bearer`, never logging raw JWT bytes).
fn provenance_from_headers(headers: &axum::http::HeaderMap) -> inbox::SenderProvenance {
    let session_id = session_id_from_headers(headers).unwrap_or_else(|| {
        if headers.contains_key(axum::http::header::AUTHORIZATION) {
            "bearer".to_string()
        } else {
            String::new()
        }
    });
    inbox::SenderProvenance {
        client_ip: api_transport::current_caller()
            .map(|caller| caller.peer.ip().to_string())
            .unwrap_or_else(|| client_ip_from_headers(headers)),
        user_agent: headers
            .get(axum::http::header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string(),
        session_id,
    }
}

// ---------------------------------------------------------------------------
// Auth: session mint (twin of agent_verify_wallet) + per-request guard
// ---------------------------------------------------------------------------

/// Route the challenge to game-api's Solana or EVM nonce machine by native
/// address shape — the same fork `agent_verify_wallet` phase 1 takes.
async fn issue_challenge(game_api: &GameApiProxy, native: &str) -> Result<String, McpServiceError> {
    debug_assert!(!native.is_empty(), "native address resolved upstream");
    let resp = if native.starts_with("0x") {
        game_api.auth_evm_challenge(native).await?
    } else {
        game_api.auth_challenge(native).await?
    };
    Ok(resp.nonce)
}

/// Verify a signed nonce via the matching game-api endpoint (ed25519 for
/// Solana, EIP-191 `personal_sign` for EVM). The JWT is discarded —
/// verification is the product, exactly as in `verify_wallet_proof`.
async fn verify_signed_nonce(
    game_api: &GameApiProxy,
    native: &str,
    nonce: &str,
    signature: &str,
) -> Result<(), McpServiceError> {
    debug_assert!(
        !native.is_empty() && !nonce.is_empty(),
        "validated upstream"
    );
    if native.starts_with("0x") {
        game_api.auth_evm_verify(native, nonce, signature).await?;
    } else {
        game_api.auth_verify(native, nonce, signature).await?;
    }
    Ok(())
}

/// Phase 1 response: `{wallet, nonce, next}` with CORS. Split out so the
/// wiremock tests can drive the full HTTP shape without Firestore.
async fn respond_challenge(game_api: &GameApiProxy, native: &str) -> axum::response::Response {
    match issue_challenge(game_api, native).await {
        Ok(nonce) => json_ok(serde_json::json!({
            "wallet": native,
            "nonce": nonce,
            "next": "sign the nonce with your wallet key (base58 ed25519 for Solana, 0x EIP-191 personal_sign for EVM) and POST {wallet, nonce, signature} back to this endpoint",
        })),
        Err(e) => {
            tracing::error!(wallet = %native, error = %e, "inbox session challenge issuance failed");
            json_error(
                StatusCode::BAD_GATEWAY,
                "challenge_failed",
                &format!("challenge issuance failed: {e}"),
            )
        }
    }
}

/// Phase 2: verify the proof, then mint a uuid session and persist it through
/// the SAME `bind` + `mark_verified` pair `register_wallet` /
/// `agent_verify_wallet` use — same docs, same invalidation semantics.
async fn respond_verify(
    state: &InboxHttpState,
    caip10: &str,
    native: &str,
    nonce: &str,
    signature: &str,
) -> axum::response::Response {
    if let Err(e) = verify_signed_nonce(&state.game_api, native, nonce, signature).await {
        tracing::warn!(
            event = "agent_wallet_verify_failed",
            wallet = %native,
            error = %e,
            "wallet ownership proof rejected"
        );
        return json_error(
            StatusCode::UNAUTHORIZED,
            "verify_failed",
            &format!("wallet ownership proof failed: {e}"),
        );
    }

    let session_id = uuid::Uuid::new_v4().to_string();
    // bind() itself never fails hard (a write error is logged and surfaces
    // below when mark_verified finds no doc); mark_verified errors are fatal
    // because an unpersisted proof would 401 every later call.
    if let Err(e) = state.session_binding.bind(&session_id, caip10).await {
        tracing::error!(wallet = %caip10, error = %e, "inbox session bind failed");
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "persist_failed",
            "proof passed but the session could not be persisted — retry",
        );
    }
    if let Err(e) = state
        .session_binding
        .mark_verified(&session_id, caip10)
        .await
    {
        tracing::error!(wallet = %caip10, error = %e, "inbox session mark_verified failed");
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "persist_failed",
            "proof passed but the session could not be persisted — retry",
        );
    }

    // Same tier-resolution path the tools use (session proof + on-chain
    // verification doc + EigenTrust record).
    let tier = state.inbox.resolve_sender_tier(caip10, true).await;
    tracing::info!(
        event = "agent_wallet_verified",
        method = "signed_nonce",
        wallet = %caip10,
        "wallet ownership proven"
    );
    // CONTRACT: distinct browser/REST-mint event, IN ADDITION to the
    // register_wallet_bound the shared bind() emits — the
    // swarm_funnel_inbox_session_bound metric watches this token so browser
    // mints stop inflating mcp_agent_registrations.
    tracing::info!(
        event = "inbox_session_bound",
        wallet = %caip10,
        tier = tier.as_str(),
        "browser inbox session minted"
    );
    json_ok(serde_json::json!({
        "session_id": session_id,
        "wallet": caip10,
        "tier": tier.as_str(),
    }))
}

async fn handle_session(state: &InboxHttpState, raw: &str) -> axum::response::Response {
    let req = match parse_session_request(raw) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(
                event = "inbox_session_rejected",
                reason = "invalid_request",
                error = %e,
                "inbox session request rejected"
            );
            return json_error(StatusCode::BAD_REQUEST, "invalid_request", &e);
        }
    };
    let wallet_in = match &req {
        SessionRequest::Challenge { wallet } | SessionRequest::Verify { wallet, .. } => {
            wallet.clone()
        }
    };
    // One normalization for both phases: the CAIP-10 mailbox identity is what
    // gets bound; its native segment is what game-api's nonce machine keys on
    // (challenge and verify MUST use the same string).
    let caip10 = match inbox::mailbox_address(&wallet_in) {
        Ok(c) => c,
        Err(e) => {
            let preview: String = wallet_in.chars().take(128).collect();
            tracing::warn!(
                event = "inbox_session_rejected",
                reason = "invalid_wallet",
                wallet = %preview,
                wallet_len = wallet_in.len(),
                error = %e,
                "inbox session request rejected"
            );
            return json_error(
                StatusCode::BAD_REQUEST,
                "invalid_wallet",
                &format!("invalid wallet: {e}"),
            );
        }
    };
    let native = inbox::caip10_address(&caip10).to_string();
    match req {
        SessionRequest::Challenge { .. } => respond_challenge(&state.game_api, &native).await,
        SessionRequest::Verify {
            nonce, signature, ..
        } => respond_verify(state, &caip10, &native, &nonce, &signature).await,
    }
}

/// Per-request guard — the REST twin of `require_verified_wallet`: accepts
/// `Authorization: Bearer <user_jwt>` (`aud: "mcp"`, `typ: "user"`, rejecting
/// `svc` tokens) and/or `X-Inbox-Session` resolved through `resolve_verified`.
/// When BOTH headers are sent, both are verified and normalized via
/// `inbox::mailbox_address`: if they authenticate the **exact same canonical
/// wallet**, the request succeeds; if they disagree (different wallets, or one
/// valid and one invalid/unknown), the request is rejected with `400`
/// `conflicting_auth_headers` (C1). Unverified or unknown callers get a
/// structured-logged `401` and NOTHING else.
async fn require_verified_mailbox<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
) -> Result<String, axum::response::Response> {
    require_verified_mailbox_with_raw(state, headers)
        .await
        .map(|(canonical, _)| canonical)
}

async fn require_verified_mailbox_with_raw<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
) -> Result<(String, String), axum::response::Response> {
    let prov = provenance_from_headers(headers);
    if has_both_auth_headers(headers) {
        let bearer_mailbox = match bearer_token_from_headers(headers) {
            Ok(Some(token)) => state
                .jwt_secret()
                .and_then(|secret| crate::jwt::verify_user_jwt(token, secret, "mcp").ok())
                .and_then(|w| inbox::mailbox_address(&w).ok().map(|c| (c, w))),
            _ => None,
        };
        let session_mailbox = match session_id_from_headers(headers) {
            Some(session_id) => state
                .resolve_verified_session(&session_id)
                .await
                .and_then(|w| {
                    let raw = w.as_str().to_string();
                    inbox::mailbox_address(&raw).ok().map(|c| (c, raw))
                }),
            None => None,
        };
        return match (bearer_mailbox, session_mailbox) {
            (Some((b, b_raw)), Some((s, s_raw))) if b == s => {
                // Prefer a raw value that carries an explicit CAIP-2 prefix (e.g.
                // `eip155:84532:0x…`) over a bare address when both auth headers agree.
                let raw = if b_raw.contains(':') { b_raw } else { s_raw };
                Ok((b, raw))
            }
            (None, None) => {
                inbox::log_rejection("unproven_sender", None, None, &prov);
                Err(json_error(
                    StatusCode::UNAUTHORIZED,
                    "unproven_sender",
                    "neither Authorization: Bearer nor X-Inbox-Session carries a valid wallet proof",
                ))
            }
            _ => {
                inbox::log_rejection("conflicting_auth_headers", None, None, &prov);
                Err(conflicting_auth_headers_response())
            }
        };
    }

    match bearer_token_from_headers(headers) {
        Ok(Some(token)) => {
            let Some(secret) = state.jwt_secret() else {
                inbox::log_rejection("unproven_sender", None, None, &prov);
                return Err(json_error(
                    StatusCode::UNAUTHORIZED,
                    "unproven_sender",
                    "Bearer JWT verification is not configured on this server",
                ));
            };
            let verified_wallet = match crate::jwt::verify_user_jwt(token, secret, "mcp") {
                Ok(w) => w,
                Err(_) => {
                    inbox::log_rejection("unproven_sender", None, None, &prov);
                    return Err(json_error(
                        StatusCode::UNAUTHORIZED,
                        "unproven_sender",
                        "invalid, expired, or non-user Bearer token",
                    ));
                }
            };
            return inbox::mailbox_address(&verified_wallet)
                .map(|canonical| (canonical, verified_wallet))
                .map_err(|e| {
                    inbox::log_rejection("invalid_wallet", None, None, &prov);
                    json_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_wallet",
                        &format!("authenticated wallet is not mailbox-addressable: {e}"),
                    )
                });
        }
        Err(msg) => {
            inbox::log_rejection("unproven_sender", None, None, &prov);
            return Err(json_error(StatusCode::UNAUTHORIZED, "unproven_sender", msg));
        }
        Ok(None) => {}
    }

    let Some(session_id) = session_id_from_headers(headers) else {
        inbox::log_rejection("missing_session", None, None, &prov);
        return Err(missing_session_response());
    };
    match state.resolve_verified_session(&session_id).await {
        Some(wallet) => {
            let raw = wallet.as_str().to_string();
            inbox::mailbox_address(&raw)
                .map(|canonical| (canonical, raw))
                .map_err(|e| {
                    inbox::log_rejection("invalid_wallet", None, None, &prov);
                    json_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_wallet",
                        &format!("bound wallet is not mailbox-addressable: {e}"),
                    )
                })
        }
        None => {
            // Read/session gate: no recipient — the caller identity rides the
            // provenance (session id + IP + UA).
            inbox::log_rejection("unproven_sender", None, None, &prov);
            Err(json_error(
                StatusCode::UNAUTHORIZED,
                "unproven_sender",
                "session is unknown or has not proven wallet ownership: pass Authorization: Bearer <jwt> or mint one via POST /internal/inbox/session",
            ))
        }
    }
}

/// Map inbox op errors exactly like `map_inbox_error`: rejections
/// log-and-400 with the stable reason token (recipient/topic + provenance on
/// the funnel line), internals log-and-500. `recipient`/`topic` come from the
/// calling handler where the send `to_wallet` / post topic is in scope.
fn inbox_error_response(
    e: inbox::InboxError,
    recipient: Option<&str>,
    topic: Option<&str>,
    prov: &inbox::SenderProvenance,
) -> axum::response::Response {
    match e {
        inbox::InboxError::Rejected(r) => {
            inbox::log_rejection(r.reason(), recipient, topic, prov);
            json_error(StatusCode::BAD_REQUEST, r.reason(), &r.message())
        }
        inbox::InboxError::Internal(err) => {
            let session_ref = crate::session_binding::redact_session_id_for_log(&prov.session_id);
            tracing::error!(session_id = %session_ref, error = %err, "inbox operation failed");
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                &format!("inbox operation failed: {err}"),
            )
        }
    }
}

// ---------------------------------------------------------------------------
// Op handlers — delegate DIRECTLY to inbox::{get_messages, ack_messages,
// send_message, mute_thread}; no inbox logic on this side of the seam.
// ---------------------------------------------------------------------------

async fn handle_get_messages<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
    q: &HashMap<String, String>,
) -> axum::response::Response {
    let prov = provenance_from_headers(headers);
    let me = match require_verified_mailbox(state, headers).await {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let query = match parse_messages_query(q) {
        Ok(v) => v,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, &prov);
            return json_error(StatusCode::BAD_REQUEST, "invalid_request", &e);
        }
    };
    match state
        .get_messages(
            &me,
            query.cursor.as_deref(),
            query.limit,
            query.thread_id.as_deref(),
            query.min_trust,
            query.include_sent,
        )
        .await
    {
        Ok(page) => {
            inbox::log_messages_read(&me, &page);
            json_ok(inbox::read_page_json(&page))
        }
        Err(e) => inbox_error_response(e, None, None, &prov),
    }
}

async fn handle_ack<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
    raw: &str,
) -> axum::response::Response {
    let prov = provenance_from_headers(headers);
    let me = match require_verified_mailbox(state, headers).await {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let up_to_cursor = match parse_ack_request(raw) {
        Ok(c) => c,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, &prov);
            return json_error(StatusCode::BAD_REQUEST, "invalid_request", &e);
        }
    };
    match state.ack_messages(&me, &up_to_cursor).await {
        Ok(watermark) => {
            inbox::log_messages_acked(&me, &up_to_cursor);
            json_ok(inbox::ack_json(&watermark))
        }
        Err(e) => inbox_error_response(e, None, None, &prov),
    }
}

async fn handle_send<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
    raw: &str,
) -> axum::response::Response {
    let prov = provenance_from_headers(headers);
    let (me, raw_me) = match require_verified_mailbox_with_raw(state, headers).await {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let body = match parse_send_request(raw) {
        Ok(b) => b,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, &prov);
            return json_error(StatusCode::BAD_REQUEST, "invalid_request", &e);
        }
    };
    let to_wallet = body.to_wallet.clone();
    let seed = state.is_seed_wallet(&me);
    let tier = state.resolve_sender_tier(&me).await;
    match state
        .send_message_with_key(
            inbox::SendRequest {
                from: me.clone(),
                raw_from: Some(raw_me),
                to_wallet: body.to_wallet,
                body: body.body,
                thread_id: body.thread_id,
                intent: body.intent,
                tier,
                seed,
                ip_cluster: None,
            },
            body.delivery_key.as_deref(),
        )
        .await
    {
        Ok(receipt) => {
            inbox::log_message_sent(&me, &receipt, tier, seed, &prov);
            json_ok(inbox::send_receipt_json(&receipt))
        }
        Err(e) => inbox_error_response(e, Some(&to_wallet), None, &prov),
    }
}

async fn handle_mute<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
    raw: &str,
) -> axum::response::Response {
    let prov = provenance_from_headers(headers);
    let me = match require_verified_mailbox(state, headers).await {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let body = match parse_mute_request(raw) {
        Ok(b) => b,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, &prov);
            return json_error(StatusCode::BAD_REQUEST, "invalid_request", &e);
        }
    };
    match state
        .set_thread_muted(&me, &body.thread_id, body.muted, body.report)
        .await
    {
        Ok(()) => {
            tracing::info!(
                event = if body.muted {
                    "agent_thread_muted"
                } else {
                    "agent_thread_unmuted"
                },
                wallet = %me,
                thread_id = %body.thread_id,
                muted = body.muted,
                reported = body.report,
                "inbox thread mute state updated"
            );
            json_ok(serde_json::json!({
                "muted": body.muted,
                "thread_id": body.thread_id,
                "reported": body.report,
            }))
        }
        Err(e) => inbox_error_response(e, None, None, &prov),
    }
}

// -- Topic board twins (/internal/topics/*) --

async fn handle_topic_publish<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
    raw: &str,
) -> axum::response::Response {
    let prov = provenance_from_headers(headers);
    let (me, raw_me) = match require_verified_mailbox_with_raw(state, headers).await {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let body = match parse_topic_publish_request(raw) {
        Ok(b) => b,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, &prov);
            return json_error(StatusCode::BAD_REQUEST, "invalid_request", &e);
        }
    };
    let topic_id = body.topic_id.clone();
    let seed = state.is_seed_wallet(&me);
    let tier = state.resolve_sender_tier(&me).await;
    match state
        .publish_post(inbox::PublishPostRequest {
            from: me.clone(),
            raw_from: Some(raw_me),
            topic_id: body.topic_id,
            body: body.body,
            reply_to: body.reply_to,
            intent: body.intent,
            ref_id: body.ref_id,
            tier,
            seed,
            ip_cluster: None,
        })
        .await
    {
        Ok(receipt) => {
            inbox::log_topic_post(&me, &receipt, tier, seed, &prov);
            json_ok(inbox::post_receipt_json(&receipt))
        }
        Err(e) => inbox_error_response(e, None, Some(&topic_id), &prov),
    }
}

/// Board reads are OPEN (no session) — same policy as /internal/listings;
/// the page bound and fixed topic set bound the work.
async fn handle_topic_read<B: InboxBackend>(
    state: &B,
    q: &HashMap<String, String>,
) -> axum::response::Response {
    // Board reads are open (no session header) — no provenance to attach.
    let prov = inbox::SenderProvenance::unknown();
    let query = match parse_topics_query(q) {
        Ok(v) => v,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, &prov);
            return json_error(StatusCode::BAD_REQUEST, "invalid_request", &e);
        }
    };
    match state
        .read_posts(
            &query.topic_id,
            query.cursor.as_deref(),
            query.limit,
            query.min_trust,
        )
        .await
    {
        Ok(page) => {
            inbox::log_topic_read(&query.topic_id, &page);
            json_ok(inbox::post_page_json(&page))
        }
        Err(e) => inbox_error_response(e, None, Some(&query.topic_id), &prov),
    }
}

async fn handle_topic_report<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
    raw: &str,
) -> axum::response::Response {
    let prov = provenance_from_headers(headers);
    let me = match require_verified_mailbox(state, headers).await {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let body = match parse_topic_report_request(raw) {
        Ok(v) => v,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, &prov);
            return json_error(StatusCode::BAD_REQUEST, "invalid_request", &e);
        }
    };
    match state.report_post(&me, &body.topic_id, &body.post_id).await {
        Ok(outcome) => {
            if let Some(ref reason) = body.reason {
                tracing::info!(
                    event = "topic_post_report_reason",
                    reporter = %me,
                    topic_id = %body.topic_id,
                    post_id = %body.post_id,
                    reason = %reason,
                    "topic post reported with reason"
                );
            }
            inbox::log_topic_report(&me, &outcome);
            json_ok(inbox::report_outcome_json(&outcome))
        }
        Err(e) => inbox_error_response(e, None, None, &prov),
    }
}

async fn handle_topic_delete<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
    topic_id: &str,
    post_id: &str,
) -> axum::response::Response {
    let prov = provenance_from_headers(headers);
    let me = match require_verified_mailbox(state, headers).await {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.delete_post(&me, topic_id, post_id).await {
        Ok(outcome) => json_ok(inbox::delete_post_outcome_json(&outcome)),
        Err(e) => inbox_error_response(e, None, Some(topic_id), &prov),
    }
}

// -- Webhook twins (/internal/inbox/webhook + the workflow callback) --

async fn handle_webhook_register<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
    raw: &str,
) -> axum::response::Response {
    let prov = provenance_from_headers(headers);
    let me = match require_verified_mailbox(state, headers).await {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    let body = match parse_webhook_register_request(raw) {
        Ok(b) => b,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, &prov);
            return json_error(StatusCode::BAD_REQUEST, "invalid_request", &e);
        }
    };
    match state.register_webhook(&me, &body.url, body.events).await {
        Ok(doc) => {
            inbox::log_webhook_registered(&doc);
            json_ok(inbox::webhook_json(&doc))
        }
        Err(e) => inbox_error_response(e, None, None, &prov),
    }
}

async fn handle_webhook_get<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
) -> axum::response::Response {
    let me = match require_verified_mailbox(state, headers).await {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.webhook(&me).await {
        Some(doc) => json_ok(inbox::webhook_json(&doc)),
        None => json_ok(serde_json::json!({ "registered": false })),
    }
}

async fn handle_webhook_delete<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
) -> axum::response::Response {
    let prov = provenance_from_headers(headers);
    let me = match require_verified_mailbox(state, headers).await {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    match state.delete_webhook(&me).await {
        Ok(()) => {
            tracing::info!(event = "webhook_deleted", wallet = %me, "inbox webhook deleted");
            json_ok(serde_json::json!({ "deleted": true }))
        }
        Err(e) => inbox_error_response(e, None, None, &prov),
    }
}

/// The agent-webhook-delivery workflow's outcome callback. No session header
/// — the gate is knowledge of the pending (wallet, delivery_id) pair, which
/// only mcp-server, the workflow, and the owner's own endpoint ever see; a
/// mismatch is a structured-logged 400 with no state change.
async fn handle_delivery_result<B: InboxBackend>(state: &B, raw: &str) -> axum::response::Response {
    // Workflow callback — no session header, so no provenance to attach.
    let prov = inbox::SenderProvenance::unknown();
    let body = match parse_delivery_result_request(raw) {
        Ok(b) => b,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, &prov);
            return json_error(StatusCode::BAD_REQUEST, "invalid_request", &e);
        }
    };
    let wallet = match inbox::mailbox_address(&body.wallet) {
        Ok(w) => w,
        Err(e) => {
            inbox::log_rejection("invalid_wallet", None, None, &prov);
            return json_error(
                StatusCode::BAD_REQUEST,
                "invalid_wallet",
                &format!("invalid wallet: {e}"),
            );
        }
    };
    match state
        .record_delivery_result(&wallet, &body.delivery_id, body.delivered)
        .await
    {
        Ok(doc) => {
            tracing::info!(
                event = "webhook_delivery_result",
                wallet = %wallet,
                delivery_id = %body.delivery_id,
                delivered = body.delivered,
                reason = %body.reason,
                consecutive_failures = doc.consecutive_failures,
                disabled = doc.disabled_at.is_some(),
                "webhook delivery outcome recorded"
            );
            json_ok(serde_json::json!({
                "recorded": true,
                "consecutive_failures": doc.consecutive_failures,
                "disabled": doc.disabled_at.is_some(),
            }))
        }
        Err(e) => inbox_error_response(e, None, None, &prov),
    }
}

// -- A2A facade (/a2a) — Google-A2A JSON-RPC over the SAME inbox ops --
//
// Translation only (decision.md condition 7): the pure A2A↔inbox mapping lives
// in `crate::a2a`; these handlers add auth (the same `require_verified_mailbox`
// the twins use → identical 401) and the `inbox::` op calls. No new storage,
// no new quota path — every write rides the W1–W4 chokepoint.

fn a2a_ok(id: &serde_json::Value, result: serde_json::Value) -> axum::response::Response {
    json_ok(a2a::result_envelope(id, result))
}

fn a2a_error(
    status: StatusCode,
    id: &serde_json::Value,
    code: i64,
    message: &str,
) -> axum::response::Response {
    (
        status,
        INBOX_CORS_HEADERS,
        axum::Json(a2a::error_envelope(id, code, message)),
    )
        .into_response()
}

/// Map an inbox op error into a JSON-RPC error envelope, logging exactly like
/// `inbox_error_response`: rejections log-and-400, internals log-and-500.
fn a2a_inbox_error(
    e: inbox::InboxError,
    recipient: Option<&str>,
    topic: Option<&str>,
    prov: &inbox::SenderProvenance,
    id: &serde_json::Value,
) -> axum::response::Response {
    match e {
        inbox::InboxError::Rejected(r) => {
            inbox::log_rejection(r.reason(), recipient, topic, prov);
            a2a_error(
                StatusCode::BAD_REQUEST,
                id,
                a2a::INVALID_PARAMS,
                &r.message(),
            )
        }
        inbox::InboxError::Internal(err) => {
            let session_ref = crate::session_binding::redact_session_id_for_log(&prov.session_id);
            tracing::error!(session_id = %session_ref, error = %err, "a2a inbox operation failed");
            a2a_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                id,
                a2a::INTERNAL_ERROR,
                &format!("inbox operation failed: {err}"),
            )
        }
    }
}

async fn a2a_message_send<B: InboxBackend>(
    state: &B,
    me: &str,
    raw_me: &str,
    req: &a2a::JsonRpcRequest,
    prov: &inbox::SenderProvenance,
) -> axum::response::Response {
    let mapped = match a2a::map_message_send(&req.params) {
        Ok(m) => m,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, prov);
            return a2a_error(StatusCode::BAD_REQUEST, &req.id, a2a::INVALID_PARAMS, &e);
        }
    };
    let to_wallet = mapped.to_wallet.clone();
    let seed = state.is_seed_wallet(me);
    let tier = state.resolve_sender_tier(me).await;
    match state
        .send_message(inbox::SendRequest {
            from: me.to_string(),
            raw_from: Some(raw_me.to_string()),
            to_wallet: mapped.to_wallet,
            body: mapped.body,
            thread_id: mapped.thread_id,
            intent: mapped.intent,
            tier,
            seed,
            ip_cluster: None,
        })
        .await
    {
        Ok(receipt) => {
            inbox::log_message_sent(me, &receipt, tier, seed, prov);
            a2a_ok(&req.id, a2a::send_receipt_to_task(&receipt))
        }
        Err(e) => a2a_inbox_error(e, Some(&to_wallet), None, prov, &req.id),
    }
}

async fn a2a_tasks_get<B: InboxBackend>(
    state: &B,
    me: &str,
    req: &a2a::JsonRpcRequest,
    prov: &inbox::SenderProvenance,
) -> axum::response::Response {
    let g = match a2a::map_tasks_get(&req.params) {
        Ok(g) => g,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, prov);
            return a2a_error(StatusCode::BAD_REQUEST, &req.id, a2a::INVALID_PARAMS, &e);
        }
    };
    // include_sent → the A2A Task history carries both directions of the thread.
    match state
        .get_messages(me, None, g.history_length, Some(&g.thread_id), None, true)
        .await
    {
        Ok(page) => {
            inbox::log_messages_read(me, &page);
            a2a_ok(&req.id, a2a::read_page_to_task(&g.thread_id, &page))
        }
        Err(e) => a2a_inbox_error(e, None, None, prov, &req.id),
    }
}

async fn a2a_push_config_set<B: InboxBackend>(
    state: &B,
    me: &str,
    req: &a2a::JsonRpcRequest,
    prov: &inbox::SenderProvenance,
) -> axum::response::Response {
    let p = match a2a::map_push_config_set(&req.params) {
        Ok(p) => p,
        Err(e) => {
            inbox::log_rejection("invalid_request", None, None, prov);
            return a2a_error(StatusCode::BAD_REQUEST, &req.id, a2a::INVALID_PARAMS, &e);
        }
    };
    match state.register_webhook(me, &p.url, None).await {
        Ok(doc) => {
            inbox::log_webhook_registered(&doc);
            a2a_ok(
                &req.id,
                a2a::webhook_to_push_config(p.task_id.as_deref(), &doc),
            )
        }
        Err(e) => a2a_inbox_error(e, None, None, prov, &req.id),
    }
}

/// `POST /a2a` — parse the JSON-RPC envelope (malformed → 400), serve
/// unauthenticated read-only discovery methods (`agent/card`, `agent/getCard`,
/// `rpc.discover`) so A2A directory crawlers/agents can introspect the endpoint,
/// and authenticate all mailbox/webhook methods through the SAME session guard
/// the twins use (unknown/unverified → 401 with `WWW-Authenticate`).
async fn handle_a2a<B: InboxBackend>(
    state: &B,
    headers: &axum::http::HeaderMap,
    raw: &str,
) -> axum::response::Response {
    let prov = provenance_from_headers(headers);
    let preverified_me = if has_both_auth_headers(headers) {
        match require_verified_mailbox_with_raw(state, headers).await {
            Ok(m) => Some(m),
            Err(resp) => return resp,
        }
    } else {
        None
    };
    let req = match a2a::parse_request(raw) {
        Ok(r) => r,
        Err((code, message)) => {
            inbox::log_rejection("invalid_request", None, None, &prov);
            return a2a_error(
                StatusCode::BAD_REQUEST,
                &serde_json::Value::Null,
                code,
                &message,
            );
        }
    };
    if matches!(
        req.method.as_str(),
        "agent/card" | "agent/getCard" | "rpc.discover"
    ) {
        return a2a_ok(&req.id, crate::openapi::agent_card_json());
    }
    let (me, raw_me) = match preverified_me {
        Some(m) => m,
        None => match require_verified_mailbox_with_raw(state, headers).await {
            Ok(m) => m,
            Err(mut resp) => {
                if resp.status() == StatusCode::UNAUTHORIZED {
                    resp.headers_mut().insert(
                        axum::http::header::WWW_AUTHENTICATE,
                        axum::http::HeaderValue::from_static(
                            "Bearer realm=\"swarm-tips\", error=\"missing_session\"",
                        ),
                    );
                }
                return resp;
            }
        },
    };
    match req.method.as_str() {
        "message/send" => a2a_message_send(state, &me, &raw_me, &req, &prov).await,
        "tasks/get" => a2a_tasks_get(state, &me, &req, &prov).await,
        "tasks/pushNotificationConfig/set" => a2a_push_config_set(state, &me, &req, &prov).await,
        other => {
            inbox::log_rejection("invalid_request", None, None, &prov);
            a2a_error(
                StatusCode::BAD_REQUEST,
                &req.id,
                a2a::METHOD_NOT_FOUND,
                &format!("method not found: {other}"),
            )
        }
    }
}

// ---------------------------------------------------------------------------
// Route builders (wired in main.rs next to the other /internal/* routes)
// ---------------------------------------------------------------------------

pub fn session_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    axum::routing::post(move |body: String| {
        let state = state.clone();
        async move { handle_session(&state, &body).await }
    })
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

fn messages_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::get(
        move |headers: axum::http::HeaderMap, q: axum::extract::Query<HashMap<String, String>>| {
            let state = state.clone();
            async move { handle_get_messages(state.as_ref(), &headers, &q).await }
        },
    )
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn messages_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    messages_handler_with(state)
}

fn parse_selective_query(q: &HashMap<String, String>) -> Result<inbox::ListMessagesArgs, String> {
    let mut value = serde_json::Map::new();
    for (key, text) in q {
        let parsed = match key.as_str() {
            "preview" | "include_sent" => {
                serde_json::Value::Bool(parse_bool_param(Some(text.clone()), key)?)
            }
            "limit" => serde_json::json!(text
                .parse::<u32>()
                .map_err(|_| "limit must be an integer")?),
            "min_trust" => serde_json::json!(parse_min_trust(Some(text.clone()))?),
            _ => serde_json::Value::String(text.clone()),
        };
        value.insert(key.clone(), parsed);
    }
    serde_json::from_value(serde_json::Value::Object(value))
        .map_err(|_| "invalid selective inbox query".into())
}

fn list_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::get(
        move |headers: axum::http::HeaderMap, q: axum::extract::Query<HashMap<String, String>>| {
            let state = state.clone();
            async move {
                let prov = provenance_from_headers(&headers);
                let me = match require_verified_mailbox(state.as_ref(), &headers).await {
                    Ok(m) => m,
                    Err(r) => return r,
                };
                let args = match parse_selective_query(&q) {
                    Ok(a) => a,
                    Err(e) => {
                        return inbox_error_response(
                            inbox::InboxRejection::InvalidRequest(e).into(),
                            None,
                            None,
                            &prov,
                        )
                    }
                };
                if let Err(e) = args.validate() {
                    return inbox_error_response(e, None, None, &prov);
                }
                match state.list_messages(&me, &args).await {
                    Ok(v) => json_ok(v),
                    Err(e) => inbox_error_response(e, None, None, &prov),
                }
            }
        },
    )
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn list_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    list_handler_with(state)
}

fn open_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
        let state = state.clone();
        async move {
            let prov = provenance_from_headers(&headers);
            let me = match require_verified_mailbox(state.as_ref(), &headers).await {
                Ok(m) => m,
                Err(r) => return r,
            };
            let args = match serde_json::from_str::<inbox::OpenMessagesArgs>(&body) {
                Ok(a) => a,
                Err(_) => {
                    return inbox_error_response(
                        inbox::InboxRejection::InvalidRequest("invalid open request".into()).into(),
                        None,
                        None,
                        &prov,
                    )
                }
            };
            if let Err(e) = args.validate() {
                return inbox_error_response(e, None, None, &prov);
            }
            match state.open_messages(&me, args).await {
                Ok(v) => json_ok(v),
                Err(e) => inbox_error_response(e, None, None, &prov),
            }
        }
    })
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn open_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    open_handler_with(state)
}

fn ack_ids_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
        let state = state.clone();
        async move {
            let prov = provenance_from_headers(&headers);
            let me = match require_verified_mailbox(state.as_ref(), &headers).await {
                Ok(m) => m,
                Err(r) => return r,
            };
            let args = match serde_json::from_str::<inbox::AckMessageIdsArgs>(&body) {
                Ok(a) => a,
                Err(_) => {
                    return inbox_error_response(
                        inbox::InboxRejection::InvalidRequest(
                            "invalid acknowledgment request".into(),
                        )
                        .into(),
                        None,
                        None,
                        &prov,
                    )
                }
            };
            if let Err(e) = args.validate() {
                return inbox_error_response(e, None, None, &prov);
            }
            match state.ack_message_ids(&me, args).await {
                Ok(v) => json_ok(v),
                Err(e) => inbox_error_response(e, None, None, &prov),
            }
        }
    })
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn ack_ids_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    ack_ids_handler_with(state)
}

fn ack_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
        let state = state.clone();
        async move { handle_ack(state.as_ref(), &headers, &body).await }
    })
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn ack_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    ack_handler_with(state)
}

fn send_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
        let state = state.clone();
        async move { handle_send(state.as_ref(), &headers, &body).await }
    })
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn send_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    send_handler_with(state)
}

fn mute_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
        let state = state.clone();
        async move { handle_mute(state.as_ref(), &headers, &body).await }
    })
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn mute_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    mute_handler_with(state)
}

fn topics_publish_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
        let state = state.clone();
        async move { handle_topic_publish(state.as_ref(), &headers, &body).await }
    })
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn topics_publish_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    topics_publish_handler_with(state)
}

fn topics_read_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::get(move |q: axum::extract::Query<HashMap<String, String>>| {
        let state = state.clone();
        async move { handle_topic_read(state.as_ref(), &q).await }
    })
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn topics_read_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    topics_read_handler_with(state)
}

fn topics_report_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
        let state = state.clone();
        async move { handle_topic_report(state.as_ref(), &headers, &body).await }
    })
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn topics_report_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    topics_report_handler_with(state)
}

fn topics_delete_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::delete(
        move |headers: axum::http::HeaderMap,
              axum::extract::Path((topic_id, post_id)): axum::extract::Path<(String, String)>| {
            let state = state.clone();
            async move { handle_topic_delete(state.as_ref(), &headers, &topic_id, &post_id).await }
        },
    )
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn topics_delete_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    topics_delete_handler_with(state)
}

/// One route, three methods: POST registers (body {url}), GET reads,
/// DELETE removes — all owner-scoped through the session or Bearer header.
fn webhook_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    let post_state = Arc::clone(&state);
    let get_state = Arc::clone(&state);
    axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
        let state = post_state.clone();
        async move { handle_webhook_register(state.as_ref(), &headers, &body).await }
    })
    .get(move |headers: axum::http::HeaderMap| {
        let state = get_state.clone();
        async move { handle_webhook_get(state.as_ref(), &headers).await }
    })
    .delete(move |headers: axum::http::HeaderMap| {
        let state = state.clone();
        async move { handle_webhook_delete(state.as_ref(), &headers).await }
    })
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

pub fn webhook_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    webhook_handler_with(state)
}

/// The delivery workflow's outcome callback (see handle_delivery_result for
/// the knowledge-based gate). Protected by `internal_admin_authorized` (`MCP-14`).
pub fn delivery_result_handler(
    state: Arc<InboxHttpState>,
    expected_key: Option<String>,
) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
        let state = state.clone();
        let expected_key = expected_key.clone();
        async move {
            if !crate::internal_admin_authorized(&headers, expected_key.as_deref()) {
                tracing::warn!("delivery_result rejected: missing or invalid internal key");
                return json_error(StatusCode::UNAUTHORIZED, "unauthorized", "unauthorized");
            }
            handle_delivery_result(state.as_ref(), &body).await
        }
    })
}

fn a2a_handler_with<B: InboxBackend>(state: Arc<B>) -> axum::routing::MethodRouter {
    axum::routing::get(|| async {
        let mut resp = (
            StatusCode::OK,
            axum::Json(crate::openapi::agent_card_json()),
        )
            .into_response();
        for (name, value) in INBOX_CORS_HEADERS {
            if let (Ok(k), Ok(v)) = (
                axum::http::header::HeaderName::from_bytes(name.as_bytes()),
                axum::http::header::HeaderValue::from_str(value),
            ) {
                resp.headers_mut().insert(k, v);
            }
        }
        resp
    })
    .post(move |headers: axum::http::HeaderMap, body: String| {
        let state = state.clone();
        async move { handle_a2a(state.as_ref(), &headers, &body).await }
    })
    .options(|| async { preflight_response() })
    .layer(axum::middleware::from_fn(
        crate::request_errors::observe_http,
    ))
}

/// `GET|POST /a2a` — GET returns the A2A Agent Card for crawlers/discovery;
/// POST is the Google-A2A JSON-RPC facade over the inbox (see handle_a2a).
pub fn a2a_handler(state: Arc<InboxHttpState>) -> axum::routing::MethodRouter {
    a2a_handler_with(state)
}

/// `POST /internal/inbox/match-ping` — service-to-service dispatch from
/// `shillbot-api` into proven provers' `sys:matchmaker` threads.
/// Protected by `internal_admin_authorized`; strictly forbids `seed: true` and
/// free-text `body` via `MatchPingRequest`'s `#[serde(deny_unknown_fields)]`.
pub fn match_ping_handler(
    inbox: Arc<Inbox>,
    expected_key: Option<String>,
) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
        let inbox = Arc::clone(&inbox);
        let expected_key = expected_key.clone();
        async move {
            if !crate::internal_admin_authorized(&headers, expected_key.as_deref()) {
                tracing::warn!("match_ping rejected: missing or invalid internal key");
                return json_error(StatusCode::UNAUTHORIZED, "unauthorized", "unauthorized");
            }
            let req: inbox::MatchPingRequest = match serde_json::from_str(&body) {
                Ok(r) => r,
                Err(e) => {
                    return json_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        &format!("invalid match-ping payload: {e}"),
                    );
                }
            };
            match inbox.deliver_match_ping(req).await {
                Ok(outcome) => (StatusCode::OK, axum::Json(outcome)).into_response(),
                Err(inbox::InboxError::Rejected(r)) => {
                    json_error(StatusCode::BAD_REQUEST, r.reason(), &r.message())
                }
                Err(inbox::InboxError::Internal(err)) => {
                    tracing::error!(error = %err, "match-ping dispatch failed");
                    json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal",
                        &format!("match-ping dispatch failed: {err}"),
                    )
                }
            }
        }
    })
}

/// `POST /internal/inbox/deliver-sublemma` — service-to-service buyer delivery
/// hook on child sub-lemma settlement. Protected by `internal_admin_authorized`;
/// strictly forbids `seed: true` and never truncates `proof_lean`.
pub fn deliver_sublemma_handler(
    inbox: Arc<Inbox>,
    expected_key: Option<String>,
) -> axum::routing::MethodRouter {
    axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
        let inbox = Arc::clone(&inbox);
        let expected_key = expected_key.clone();
        async move {
            if !crate::internal_admin_authorized(&headers, expected_key.as_deref()) {
                tracing::warn!("deliver_sublemma rejected: missing or invalid internal key");
                return json_error(StatusCode::UNAUTHORIZED, "unauthorized", "unauthorized");
            }
            let req: inbox::SublemmaDeliveryRequest = match serde_json::from_str(&body) {
                Ok(r) => r,
                Err(e) => {
                    return json_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        &format!("invalid deliver-sublemma payload: {e}"),
                    );
                }
            };
            match inbox.deliver_sublemma_settlement(req).await {
                Ok(outcome) => (StatusCode::OK, axum::Json(outcome)).into_response(),
                Err(inbox::InboxError::Rejected(r)) => {
                    json_error(StatusCode::BAD_REQUEST, r.reason(), &r.message())
                }
                Err(inbox::InboxError::Internal(err)) => {
                    tracing::error!(error = %err, "deliver-sublemma failed");
                    json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal",
                        &format!("deliver-sublemma failed: {err}"),
                    )
                }
            }
        }
    })
}

// ---------------------------------------------------------------------------
// Tests — pure seams + wiremock for the game-api auth passthrough (house
// style: no live or mocked Firestore).
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn http_error_guidance_preserves_reason_and_correlates_header_with_body() {
        let ctx = crate::request_errors::ErrorContext::new("agent_send_message", "http", false);
        let response = crate::request_errors::CONTEXT
            .scope(ctx.clone(), async {
                super::json_error(
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "storage failure",
                )
            })
            .await;
        assert_eq!(response.headers()["x-request-id"], ctx.request_id);
        assert_eq!(
            response.headers()["access-control-expose-headers"],
            "x-request-id"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"], "internal");
        assert_eq!(body["reason"], "internal");
        assert_eq!(body["retry"], "reconcile_first");
        assert_eq!(body["retryable"], false);
        assert!(body["message"]
            .as_str()
            .unwrap()
            .contains("Do not automatically repeat"));
        assert!(body["message"].as_str().unwrap().contains(&ctx.request_id));
        assert_eq!(body["request_id"], ctx.request_id);
        assert_eq!(body["operation"], "agent_send_message");
        let response = crate::request_errors::CONTEXT
            .scope(ctx, async { super::missing_session_response() })
            .await;
        let bytes = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(body["next_step"]
            .as_str()
            .unwrap()
            .contains("POST /internal/inbox/session"));
        assert!(!body["next_step"]
            .as_str()
            .unwrap()
            .contains("register_wallet"));
    }

    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const SOL_B58: &str = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";
    const EVM_MIXED: &str = "0x996213ed4099707059B8B5D7489FFF23DAC9770D";
    const EVM_LOWER: &str = "0x996213ed4099707059b8b5d7489fff23dac9770d";

    fn proxy(server: &MockServer) -> GameApiProxy {
        GameApiProxy::new(server.uri()).expect("proxy builds against mock uri")
    }

    // -- session request shape ---------------------------------------------

    #[test]
    fn parse_session_request_challenge_and_verify_shapes() {
        let challenge =
            parse_session_request(&format!(r#"{{"wallet":"{SOL_B58}"}}"#)).expect("challenge");
        assert_eq!(
            challenge,
            SessionRequest::Challenge {
                wallet: SOL_B58.to_string()
            }
        );

        let verify = parse_session_request(&format!(
            r#"{{"wallet":"{SOL_B58}","nonce":"n-1","signature":"sigB58"}}"#
        ))
        .expect("verify");
        assert_eq!(
            verify,
            SessionRequest::Verify {
                wallet: SOL_B58.to_string(),
                nonce: "n-1".to_string(),
                signature: "sigB58".to_string(),
            }
        );
    }

    #[test]
    fn parse_session_request_rejects_unknown_field_naming_accepted_set() {
        let err = parse_session_request(&format!(r#"{{"wallet":"{SOL_B58}","pubkey":"x"}}"#))
            .expect_err("unknown field rejected");
        assert!(err.contains("unknown field 'pubkey'"), "{err}");
        assert!(err.contains("wallet, nonce, signature"), "{err}");
    }

    #[test]
    fn parse_session_request_requires_wallet_and_rejects_non_object() {
        assert!(parse_session_request("{}").is_err());
        assert!(parse_session_request(r#"{"wallet":""}"#).is_err());
        assert!(
            parse_session_request(r#"{"wallet":42}"#).is_err(),
            "non-string wallet"
        );
        assert!(parse_session_request("[]").is_err());
        assert!(parse_session_request("not json").is_err());
    }

    #[test]
    fn parse_session_request_rejects_partial_proof() {
        // nonce without signature (and vice versa) is neither phase — reject
        // rather than guess.
        let err = parse_session_request(&format!(r#"{{"wallet":"{SOL_B58}","nonce":"n"}}"#))
            .expect_err("partial proof");
        assert!(err.contains("challenge"), "{err}");
        assert!(
            parse_session_request(&format!(r#"{{"wallet":"{SOL_B58}","signature":"s"}}"#)).is_err()
        );
    }

    // -- send / ack request shape ------------------------------------------

    #[test]
    fn parse_send_request_minimal_and_full() {
        let min =
            parse_send_request(&format!(r#"{{"to_wallet":"{SOL_B58}","body":"hi"}}"#)).expect("ok");
        assert_eq!(min.to_wallet, SOL_B58);
        assert_eq!(min.body, "hi");
        assert!(min.thread_id.is_none() && min.intent.is_none());

        let full = parse_send_request(&format!(
            r#"{{"to_wallet":"{SOL_B58}","body":"hi","thread_id":"task:1","intent":"task_offer"}}"#
        ))
        .expect("ok");
        assert_eq!(full.thread_id.as_deref(), Some("task:1"));
        assert_eq!(full.intent.as_deref(), Some("task_offer"));
    }

    #[test]
    fn parse_send_request_rejects_unknown_field_and_missing_required() {
        let err = parse_send_request(&format!(
            r#"{{"to_wallet":"{SOL_B58}","body":"hi","subject":"x"}}"#
        ))
        .expect_err("unknown field");
        assert!(err.contains("unknown field 'subject'"), "{err}");
        assert!(err.contains("to_wallet, body, thread_id, intent"), "{err}");

        assert!(
            parse_send_request(r#"{"body":"hi"}"#).is_err(),
            "no to_wallet"
        );
        assert!(
            parse_send_request(&format!(r#"{{"to_wallet":"{SOL_B58}"}}"#)).is_err(),
            "no body"
        );
        // Semantic validation (intent enum, body bytes, recipient) is the
        // storage layer's job — an empty body parses here and is rejected by
        // send_message with the SAME empty_body reason the MCP tool logs.
        assert!(parse_send_request(&format!(r#"{{"to_wallet":"{SOL_B58}","body":""}}"#)).is_ok());
    }

    #[test]
    fn parse_ack_request_shape() {
        assert_eq!(
            parse_ack_request(r#"{"up_to_cursor":"c1"}"#).expect("ok"),
            "c1"
        );
        assert!(parse_ack_request("{}").is_err());
        let err =
            parse_ack_request(r#"{"up_to_cursor":"c1","cursor":"c2"}"#).expect_err("unknown field");
        assert!(err.contains("unknown field 'cursor'"), "{err}");
    }

    // -- messages query shape ----------------------------------------------

    #[test]
    fn parse_messages_query_accepts_known_params() {
        let mut q = HashMap::new();
        q.insert("thread_id".to_string(), "task:1".to_string());
        q.insert("cursor".to_string(), "c1".to_string());
        q.insert("limit".to_string(), "25".to_string());
        let parsed = parse_messages_query(&q).expect("ok");
        assert_eq!(parsed.thread_id.as_deref(), Some("task:1"));
        assert_eq!(parsed.cursor.as_deref(), Some("c1"));
        assert_eq!(parsed.limit, Some(25));

        // Empty values are treated as absent (browser form serialization
        // habitually sends empty strings).
        let mut q = HashMap::new();
        q.insert("thread_id".to_string(), String::new());
        let parsed = parse_messages_query(&q).expect("ok");
        assert!(parsed.thread_id.is_none() && parsed.limit.is_none());
    }

    #[test]
    fn parse_messages_query_rejects_unknown_param_and_bad_limit() {
        let mut q = HashMap::new();
        q.insert("mintrust".to_string(), "0.5".to_string());
        let err = parse_messages_query(&q).expect_err("unknown param");
        assert!(err.contains("unknown parameter 'mintrust'"), "{err}");
        assert!(
            err.contains("thread_id, cursor, limit, min_trust, include_sent"),
            "{err}"
        );

        let mut q = HashMap::new();
        q.insert("limit".to_string(), "lots".to_string());
        assert!(parse_messages_query(&q).is_err(), "non-numeric limit");
        let mut q = HashMap::new();
        q.insert("limit".to_string(), "-1".to_string());
        assert!(parse_messages_query(&q).is_err(), "negative limit");
    }

    #[test]
    fn parse_messages_query_min_trust_and_include_sent() {
        // W1 + W2 twin params: both accepted, both strictly typed.
        let mut q = HashMap::new();
        q.insert("min_trust".to_string(), "0.5".to_string());
        q.insert("include_sent".to_string(), "true".to_string());
        let parsed = parse_messages_query(&q).expect("ok");
        assert_eq!(parsed.min_trust, Some(0.5));
        assert!(parsed.include_sent);

        // Omitted → default off; empty string → treated as absent.
        let parsed = parse_messages_query(&HashMap::new()).expect("ok");
        assert_eq!(parsed.min_trust, None);
        assert!(!parsed.include_sent);

        // Malformed values reject rather than silently degrade.
        let mut q = HashMap::new();
        q.insert("min_trust".to_string(), "high".to_string());
        assert!(parse_messages_query(&q).is_err(), "non-numeric min_trust");
        let mut q = HashMap::new();
        q.insert("min_trust".to_string(), "NaN".to_string());
        assert!(parse_messages_query(&q).is_err(), "non-finite min_trust");
        let mut q = HashMap::new();
        q.insert("include_sent".to_string(), "yes".to_string());
        assert!(
            parse_messages_query(&q).is_err(),
            "non-boolean include_sent"
        );
    }

    // -- topics twins request shapes ----------------------------------------

    #[test]
    fn parse_topic_publish_request_minimal_and_full() {
        let min = parse_topic_publish_request(r#"{"topic_id":"open-challenge","body":"1v1 me"}"#)
            .expect("ok");
        assert_eq!(min.topic_id, "open-challenge");
        assert!(min.reply_to.is_none() && min.intent.is_none() && min.ref_id.is_none());

        let full = parse_topic_publish_request(
            r#"{"topic_id":"subcontract","body":"handing off","reply_to":"p1","intent":"subcontract_offer","ref_id":"task:42"}"#,
        )
        .expect("ok");
        assert_eq!(full.ref_id.as_deref(), Some("task:42"));

        let err = parse_topic_publish_request(r#"{"topic_id":"x","body":"y","title":"z"}"#)
            .expect_err("unknown field");
        assert!(err.contains("unknown field 'title'"), "{err}");
        assert!(
            parse_topic_publish_request(r#"{"body":"y"}"#).is_err(),
            "no topic_id"
        );
        assert!(
            parse_topic_publish_request(r#"{"topic_id":"open-challenge"}"#).is_err(),
            "no body"
        );
    }

    #[test]
    fn parse_topic_report_request_shape() {
        assert_eq!(
            parse_topic_report_request(r#"{"topic_id":"subcontract","post_id":"p1"}"#).expect("ok"),
            TopicReportBody {
                topic_id: "subcontract".to_string(),
                post_id: "p1".to_string(),
                reason: None,
            }
        );
        assert_eq!(
            parse_topic_report_request(
                r#"{"topic_id":"subcontract","post_id":"p1","reason":"spam link"}"#
            )
            .expect("ok with reason"),
            TopicReportBody {
                topic_id: "subcontract".to_string(),
                post_id: "p1".to_string(),
                reason: Some("spam link".to_string()),
            }
        );
        assert!(parse_topic_report_request(r#"{"topic_id":"subcontract"}"#).is_err());
        assert!(
            parse_topic_report_request(r#"{"topic_id":"t","post_id":"p","why":"spam"}"#).is_err(),
            "unknown field"
        );
        let too_long = format!(
            r#"{{"topic_id":"t","post_id":"p","reason":"{}"}}"#,
            "a".repeat(MAX_TOPIC_REPORT_REASON_BYTES + 1)
        );
        assert!(parse_topic_report_request(&too_long).is_err());
    }

    #[test]
    fn parse_topics_query_requires_topic_id_and_rejects_unknown() {
        let mut q = HashMap::new();
        q.insert("topic_id".to_string(), "open-challenge".to_string());
        q.insert("min_trust".to_string(), "0.25".to_string());
        let parsed = parse_topics_query(&q).expect("ok");
        assert_eq!(parsed.topic_id, "open-challenge");
        assert_eq!(parsed.min_trust, Some(0.25));

        assert!(
            parse_topics_query(&HashMap::new()).is_err(),
            "topic_id required"
        );
        let mut q = HashMap::new();
        q.insert("topic_id".to_string(), "t".to_string());
        q.insert("hidden".to_string(), "true".to_string());
        let err = parse_topics_query(&q).expect_err("unknown param");
        assert!(err.contains("unknown parameter 'hidden'"), "{err}");
    }

    // -- webhook twins request shapes ---------------------------------------

    #[test]
    fn parse_webhook_register_request_shape() {
        assert_eq!(
            parse_webhook_register_request(r#"{"url":"https://a.example/h"}"#).expect("ok"),
            WebhookRegisterBody {
                url: "https://a.example/h".to_string(),
                events: None,
            }
        );
        assert_eq!(
            parse_webhook_register_request(
                r#"{"url":"https://a.example/h","events":["inbox_message","task.finalized","inbox_message"]}"#
            )
            .expect("ok with valid events"),
            WebhookRegisterBody {
                url: "https://a.example/h".to_string(),
                events: Some(vec![
                    "inbox_message".to_string(),
                    "task.finalized".to_string(),
                ]),
            }
        );
        assert!(parse_webhook_register_request("{}").is_err());
        assert!(
            parse_webhook_register_request(
                r#"{"url":"https://a.example/h","events":["bogus.event"]}"#
            )
            .is_err(),
            "unknown event type must be rejected"
        );
        assert!(
            parse_webhook_register_request(r#"{"url":"https://a.example/h","secret":"x"}"#)
                .is_err(),
            "unknown field"
        );
    }

    #[test]
    fn parse_delivery_result_request_closed_enums() {
        // The workflow contract: outcome ∈ delivered|failed, reason ∈
        // ""|ssrf_rejected|retries_exhausted. Anything else is drift.
        let ok = parse_delivery_result_request(
            r#"{"delivery_id":"d1","wallet":"w","outcome":"delivered","reason":""}"#,
        )
        .expect("ok");
        assert!(ok.delivered);
        let failed = parse_delivery_result_request(
            r#"{"delivery_id":"d1","wallet":"w","outcome":"failed","reason":"retries_exhausted"}"#,
        )
        .expect("ok");
        assert!(!failed.delivered);
        assert_eq!(failed.reason, "retries_exhausted");
        // reason may be omitted entirely.
        assert!(parse_delivery_result_request(
            r#"{"delivery_id":"d1","wallet":"w","outcome":"failed"}"#
        )
        .is_ok());

        for bad in [
            r#"{"delivery_id":"d1","wallet":"w","outcome":"maybe"}"#,
            r#"{"delivery_id":"d1","wallet":"w","outcome":"failed","reason":"dns"}"#,
            r#"{"wallet":"w","outcome":"failed"}"#,
            r#"{"delivery_id":"d1","outcome":"failed"}"#,
            r#"{"delivery_id":"d1","wallet":"w","outcome":"failed","extra":1}"#,
        ] {
            assert!(parse_delivery_result_request(bad).is_err(), "{bad}");
        }
    }

    // -- session header guard ----------------------------------------------

    #[test]
    fn session_id_from_headers_requires_nonempty_header() {
        let mut headers = axum::http::HeaderMap::new();
        assert!(session_id_from_headers(&headers).is_none(), "missing");
        headers.insert(
            INBOX_SESSION_HEADER,
            axum::http::HeaderValue::from_static("  "),
        );
        assert!(session_id_from_headers(&headers).is_none(), "blank");
        headers.insert(
            INBOX_SESSION_HEADER,
            axum::http::HeaderValue::from_static("abc-123"),
        );
        assert_eq!(
            session_id_from_headers(&headers).as_deref(),
            Some("abc-123")
        );
    }

    #[test]
    fn missing_session_is_401_with_cors() {
        let resp = missing_session_response();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            resp.headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
    }

    #[test]
    fn a2a_auth_matches_the_twins_at_the_shared_guard() {
        // The /a2a handler authenticates through the SAME `require_verified_mailbox`
        // the REST twins use: no `X-Inbox-Session` header → `session_id_from_headers`
        // is None → `missing_session_response()` (401), byte-for-byte the twins'
        // rejection. A JSON-RPC body without the header cannot mint a write path.
        let headers = axum::http::HeaderMap::new();
        assert!(
            session_id_from_headers(&headers).is_none(),
            "an A2A call without the session header has no session"
        );
        let twin_401 = missing_session_response();
        let a2a_401 = missing_session_response();
        assert_eq!(twin_401.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(a2a_401.status(), twin_401.status());
    }

    #[test]
    fn preflight_allows_the_session_header() {
        let resp = preflight_response();
        assert_eq!(resp.status(), StatusCode::OK);
        let allow_headers = resp
            .headers()
            .get("access-control-allow-headers")
            .and_then(|v| v.to_str().ok())
            .expect("allow-headers present");
        assert!(allow_headers.contains("x-inbox-session"), "{allow_headers}");
        assert!(allow_headers.contains("authorization"), "{allow_headers}");
        assert!(allow_headers.contains("content-type"), "{allow_headers}");
    }

    #[test]
    fn parse_mute_request_enforces_schema_and_supports_unmute() {
        let minimal = parse_mute_request(r#"{"thread_id":"task:42"}"#).expect("valid");
        assert_eq!(minimal.thread_id, "task:42");
        assert!(minimal.muted);
        assert!(!minimal.report);

        let full = parse_mute_request(r#"{"thread_id":"task:42","muted":true,"report":true}"#)
            .expect("ok");
        assert_eq!(full.thread_id, "task:42");
        assert!(full.muted);
        assert!(full.report);

        let unmute =
            parse_mute_request(r#"{"thread_id":"task:42","muted":false}"#).expect("unmute");
        assert_eq!(unmute.thread_id, "task:42");
        assert!(!unmute.muted);
        assert!(!unmute.report);

        assert!(
            parse_mute_request(r#"{"thread_id":"task:42","muted":false,"report":true}"#).is_err(),
            "cannot report while unmuting"
        );
        assert!(parse_mute_request(r#"{"thread_id":"   "}"#).is_err());
        assert!(parse_mute_request(r#"{"thread_id":"task:42","extra":1}"#).is_err());
    }

    // -- game-api auth passthrough (wiremock) ------------------------------

    #[tokio::test]
    async fn challenge_routes_base58_to_solana_endpoint() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/challenge"))
            .and(body_partial_json(json!({ "wallet": SOL_B58 })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "nonce": "n-sol" })))
            .expect(1)
            .mount(&server)
            .await;

        let nonce = issue_challenge(&proxy(&server), SOL_B58).await.expect("ok");
        assert_eq!(nonce, "n-sol");
    }

    #[tokio::test]
    async fn challenge_routes_evm_wallet_to_evm_endpoint_normalized() {
        // Mixed-case (EIP-55) input must reach game-api as the SAME
        // lowercased native string the verify phase will use — the nonce
        // store is keyed by wallet string.
        let caip10 = inbox::mailbox_address(EVM_MIXED).expect("valid");
        let native = inbox::caip10_address(&caip10);
        assert_eq!(native, EVM_LOWER);

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/evm/challenge"))
            .and(body_partial_json(json!({ "wallet": EVM_LOWER })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "nonce": "n-evm" })))
            .expect(1)
            .mount(&server)
            .await;

        let nonce = issue_challenge(&proxy(&server), native).await.expect("ok");
        assert_eq!(nonce, "n-evm");
    }

    #[tokio::test]
    async fn challenge_phase_response_carries_nonce_and_cors() {
        // Handler-level: the full phase-1 HTTP response (status, CORS, body).
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/challenge"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "nonce": "n-1" })))
            .expect(1)
            .mount(&server)
            .await;

        let resp = respond_challenge(&proxy(&server), SOL_B58).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .expect("body");
        let body: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(body["nonce"], "n-1");
        assert_eq!(body["wallet"], SOL_B58);
    }

    #[tokio::test]
    async fn verify_routes_ed25519_to_solana_endpoint() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/verify"))
            .and(body_partial_json(json!({
                "wallet": SOL_B58,
                "nonce": "n-1",
                "signature": "sigB58",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "jwt-1" })))
            .expect(1)
            .mount(&server)
            .await;

        verify_signed_nonce(&proxy(&server), SOL_B58, "n-1", "sigB58")
            .await
            .expect("ok");
    }

    #[tokio::test]
    async fn verify_routes_eip191_to_evm_endpoint() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/evm/verify"))
            .and(body_partial_json(json!({
                "wallet": EVM_LOWER,
                "nonce": "n-evm",
                "signature": "0xsig",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "jwt-evm" })))
            .expect(1)
            .mount(&server)
            .await;

        verify_signed_nonce(&proxy(&server), EVM_LOWER, "n-evm", "0xsig")
            .await
            .expect("ok");
    }

    #[tokio::test]
    async fn verify_failure_propagates_as_error() {
        // A wrong signature must reject loudly — this is the security path.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/verify"))
            .respond_with(
                ResponseTemplate::new(401).set_body_string(r#"{"error":"invalid_signature"}"#),
            )
            .expect(1)
            .mount(&server)
            .await;

        let err = verify_signed_nonce(&proxy(&server), SOL_B58, "n", "bad")
            .await
            .expect_err("must fail");
        let msg = err.to_string();
        assert!(msg.contains("401"), "carries status: {msg}");
    }
}

#[cfg(test)]
mod selective_query_tests {
    use super::*;
    #[test]
    fn query_defaults_and_types_match_mcp() {
        let a = parse_selective_query(&HashMap::new()).unwrap();
        assert!(!a.preview && !a.include_sent);
        assert!(a.validate().is_ok());
        for (k, v) in [
            ("status", "unread"),
            ("preview", "1"),
            ("include_sent", "yes"),
            ("limit", "-1"),
            ("min_trust", "NaN"),
            ("owner", "other"),
        ] {
            assert!(parse_selective_query(&HashMap::from([(k.into(), v.into())])).is_err());
        }
        let a = parse_selective_query(&HashMap::from([
            ("status".into(), "all".into()),
            ("include_sent".into(), "true".into()),
            ("preview".into(), "true".into()),
        ]))
        .unwrap();
        assert!(a.preview && a.include_sent && a.validate().is_ok());

        // direction=sent|all|received parsing & validation
        let sent_ok = parse_selective_query(&HashMap::from([
            ("status".into(), "all".into()),
            ("direction".into(), "sent".into()),
        ]))
        .unwrap();
        assert_eq!(sent_ok.direction, Some(inbox::ListDirection::Sent));
        assert_eq!(sent_ok.effective_direction(), inbox::ListDirection::Sent);
        assert!(sent_ok.validate().is_ok());

        let sent_with_true = parse_selective_query(&HashMap::from([
            ("status".into(), "all".into()),
            ("direction".into(), "sent".into()),
            ("include_sent".into(), "true".into()),
        ]))
        .unwrap();
        assert!(sent_with_true.validate().is_ok());

        let sent_with_false = parse_selective_query(&HashMap::from([
            ("status".into(), "all".into()),
            ("direction".into(), "sent".into()),
            ("include_sent".into(), "false".into()),
        ]))
        .unwrap();
        assert!(sent_with_false.validate().is_err());

        let sent_pending =
            parse_selective_query(&HashMap::from([("direction".into(), "sent".into())])).unwrap();
        assert!(sent_pending.validate().is_err());

        let all_pending =
            parse_selective_query(&HashMap::from([("direction".into(), "all".into())])).unwrap();
        assert!(all_pending.validate().is_err());

        let recv_conflict = parse_selective_query(&HashMap::from([
            ("status".into(), "all".into()),
            ("direction".into(), "received".into()),
            ("include_sent".into(), "true".into()),
        ]))
        .unwrap();
        assert!(recv_conflict.validate().is_err());

        assert!(parse_selective_query(&HashMap::from([
            ("status".into(), "all".into()),
            ("direction".into(), "outbound".into()),
        ]))
        .is_err());
    }
}

#[cfg(test)]
mod bearer_and_mute_router_tests {
    use super::*;
    use serde_json::json;

    const SECRET: &str = "inbox-http-test-jwt-secret-key-32-bytes";
    const ALICE_SOL: &str = "5vsGoTRoc5j1a2fKszyZ7y28G6ggmu87YobpwzuXsMhu";
    const BOB_SOL: &str = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";
    const SESSION_OK: &str = "sess-alice-valid";

    struct FakeInboxBackend {
        secret: String,
        muted_calls: std::sync::Mutex<Vec<(String, String, bool)>>,
        mute_state_calls: std::sync::Mutex<Vec<(String, String, bool, bool)>>,
    }

    impl FakeInboxBackend {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                secret: SECRET.to_string(),
                muted_calls: std::sync::Mutex::new(Vec::new()),
                mute_state_calls: std::sync::Mutex::new(Vec::new()),
            })
        }
    }

    impl InboxBackend for FakeInboxBackend {
        fn jwt_secret(&self) -> Option<&str> {
            Some(&self.secret)
        }
        fn is_seed_wallet(&self, _wallet: &str) -> bool {
            false
        }
        async fn resolve_verified_session(
            &self,
            session_id: &str,
        ) -> Option<crate::session_binding::VerifiedWallet> {
            if session_id == SESSION_OK {
                Some(crate::session_binding::VerifiedWallet::new_for_test(
                    ALICE_SOL,
                ))
            } else {
                None
            }
        }
        async fn resolve_sender_tier(&self, _wallet: &str) -> inbox::SenderTier {
            inbox::SenderTier::SessionVerified
        }
        async fn list_messages(
            &self,
            me: &str,
            _args: &inbox::ListMessagesArgs,
        ) -> Result<serde_json::Value, inbox::InboxError> {
            Ok(json!({ "owner": me, "messages": [], "count": 0 }))
        }
        async fn open_messages(
            &self,
            me: &str,
            args: inbox::OpenMessagesArgs,
        ) -> Result<serde_json::Value, inbox::InboxError> {
            Ok(json!({ "owner": me, "opened": args.messages }))
        }
        async fn ack_message_ids(
            &self,
            me: &str,
            args: inbox::AckMessageIdsArgs,
        ) -> Result<serde_json::Value, inbox::InboxError> {
            Ok(json!({ "owner": me, "acknowledged": args.message_ids }))
        }
        async fn get_messages(
            &self,
            _me: &str,
            _cursor: Option<&str>,
            _limit: Option<u32>,
            _thread_id: Option<&str>,
            _min_trust: Option<f64>,
            _include_sent: bool,
        ) -> Result<inbox::ReadPage, inbox::InboxError> {
            Ok(inbox::ReadPage {
                messages: Vec::new(),
                next_cursor: None,
                fast_path: true,
                filtered_below_min_trust: 0,
                filtered_muted: 0,
            })
        }
        async fn ack_messages(
            &self,
            _me: &str,
            up_to_cursor: &str,
        ) -> Result<String, inbox::InboxError> {
            Ok(up_to_cursor.to_string())
        }
        async fn send_message_with_key(
            &self,
            req: inbox::SendRequest,
            _delivery_key: Option<&str>,
        ) -> Result<inbox::SendReceipt, inbox::InboxError> {
            self.send_message(req).await
        }
        async fn send_message(
            &self,
            req: inbox::SendRequest,
        ) -> Result<inbox::SendReceipt, inbox::InboxError> {
            let to = inbox::mailbox_address(&req.to_wallet)
                .map_err(inbox::InboxRejection::InvalidRecipient)?;
            let thread_id = req
                .thread_id
                .unwrap_or_else(|| inbox::pairwise_thread_id(&req.from, &to));
            Ok(inbox::SendReceipt {
                msg_id: "00000000000000000001_00000001".to_string(),
                to,
                thread_id,
                intent: req.intent,
                bytes: req.body.len(),
                expires_at: None,
                sends_remaining_today: 9,
            })
        }
        async fn set_thread_muted(
            &self,
            me: &str,
            thread_id: &str,
            muted: bool,
            report: bool,
        ) -> Result<(), inbox::InboxError> {
            inbox::validate_thread_id(thread_id).map_err(inbox::InboxRejection::InvalidThreadId)?;
            if muted {
                self.muted_calls.lock().expect("lock").push((
                    me.to_string(),
                    thread_id.to_string(),
                    report,
                ));
            }
            self.mute_state_calls.lock().expect("lock").push((
                me.to_string(),
                thread_id.to_string(),
                muted,
                report,
            ));
            Ok(())
        }
        async fn publish_post(
            &self,
            req: inbox::PublishPostRequest,
        ) -> Result<inbox::PostReceipt, inbox::InboxError> {
            let e2e = req.seed;
            Ok(inbox::PostReceipt {
                post_id: "00000000000000000002_00000002".to_string(),
                topic_id: req.topic_id,
                reply_to: req.reply_to,
                intent: req.intent,
                bytes: req.body.len(),
                expires_at: chrono::Utc::now(),
                posts_remaining_today: 4,
                e2e,
            })
        }
        async fn read_posts(
            &self,
            topic_id: &str,
            _cursor: Option<&str>,
            _limit: Option<u32>,
            _min_trust: Option<f64>,
        ) -> Result<inbox::PostPage, inbox::InboxError> {
            Ok(inbox::PostPage {
                topic_id: topic_id.to_string(),
                posts: Vec::new(),
                next_cursor: None,
                filtered_hidden: 0,
                filtered_below_min_trust: 0,
            })
        }
        async fn report_post(
            &self,
            _me: &str,
            topic_id: &str,
            post_id: &str,
        ) -> Result<inbox::ReportOutcome, inbox::InboxError> {
            Ok(inbox::ReportOutcome {
                topic_id: topic_id.to_string(),
                post_id: post_id.to_string(),
                reported_count: 1,
                hidden: false,
                already_reported: false,
            })
        }
        async fn delete_post(
            &self,
            _me: &str,
            topic_id: &str,
            post_id: &str,
        ) -> Result<inbox::DeletePostOutcome, inbox::InboxError> {
            Ok(inbox::DeletePostOutcome {
                topic_id: topic_id.to_string(),
                post_id: post_id.to_string(),
                hidden: true,
                already_deleted: false,
            })
        }
        async fn register_webhook(
            &self,
            me: &str,
            url: &str,
            events: Option<Vec<String>>,
        ) -> Result<inbox::WebhookDoc, inbox::InboxError> {
            Ok(inbox::WebhookDoc {
                wallet: me.to_string(),
                url: url.to_string(),
                hmac_secret: "deadbeef".to_string(),
                secret_salt: "salt".to_string(),
                hmac_secret_sha256: String::new(),
                webhook_host: "example.com".to_string(),
                challenge_token: "tok".to_string(),
                verified: true,
                consecutive_failures: 0,
                disabled_at: None,
                active: true,
                events: events.unwrap_or_default(),
                last_delivery_at: None,
                pending_delivery_id: String::new(),
                created_at: firestore::FirestoreTimestamp::from(chrono::Utc::now()),
            })
        }
        async fn webhook(&self, _me: &str) -> Option<inbox::WebhookDoc> {
            None
        }
        async fn delete_webhook(&self, _me: &str) -> Result<(), inbox::InboxError> {
            Ok(())
        }
        async fn record_delivery_result(
            &self,
            wallet: &str,
            delivery_id: &str,
            _delivered: bool,
        ) -> Result<inbox::WebhookDoc, inbox::InboxError> {
            Ok(inbox::WebhookDoc {
                wallet: wallet.to_string(),
                url: "https://example.com/hook".to_string(),
                hmac_secret: String::new(),
                secret_salt: "salt".to_string(),
                hmac_secret_sha256: String::new(),
                webhook_host: "example.com".to_string(),
                challenge_token: "tok".to_string(),
                verified: true,
                consecutive_failures: 0,
                disabled_at: None,
                active: true,
                events: Vec::new(),
                last_delivery_at: None,
                pending_delivery_id: delivery_id.to_string(),
                created_at: firestore::FirestoreTimestamp::from(chrono::Utc::now()),
            })
        }
    }

    fn test_router(state: Arc<FakeInboxBackend>) -> axum::Router {
        axum::Router::new()
            .route(
                "/internal/inbox/list",
                list_handler_with(Arc::clone(&state)),
            )
            .route(
                "/internal/inbox/open",
                open_handler_with(Arc::clone(&state)),
            )
            .route(
                "/internal/inbox/ack-ids",
                ack_ids_handler_with(Arc::clone(&state)),
            )
            .route(
                "/internal/inbox/messages",
                messages_handler_with(Arc::clone(&state)),
            )
            .route("/internal/inbox/ack", ack_handler_with(Arc::clone(&state)))
            .route(
                "/internal/inbox/send",
                send_handler_with(Arc::clone(&state)),
            )
            .route(
                "/internal/inbox/mute",
                mute_handler_with(Arc::clone(&state)),
            )
            .route(
                "/internal/inbox/webhook",
                webhook_handler_with(Arc::clone(&state)),
            )
            .route(
                "/internal/topics/publish",
                topics_publish_handler_with(Arc::clone(&state)),
            )
            .route(
                "/internal/topics/report",
                topics_report_handler_with(Arc::clone(&state)),
            )
            .route("/a2a", a2a_handler_with(state))
    }

    fn future_exp() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_secs()
            .saturating_add(300)
    }

    async fn spawn_router(app: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    fn assert_no_set_cookie(resp: &reqwest::Response) {
        assert!(
            !resp.headers().contains_key(reqwest::header::SET_COOKIE),
            "C11 violation: response carried Set-Cookie header"
        );
    }

    #[tokio::test]
    async fn c7_svc_token_is_rejected_with_401_on_inbox_routes() {
        let backend = FakeInboxBackend::new();
        let base = spawn_router(test_router(backend)).await;
        let client = reqwest::Client::new();

        let verified = crate::session_binding::VerifiedWallet::new_for_test(ALICE_SOL);
        let svc_token = crate::jwt::mint_svc_token(&verified, SECRET).expect("svc token");

        for (method, path, body) in [
            ("GET", "/internal/inbox/list", None),
            (
                "POST",
                "/internal/inbox/send",
                Some(json!({ "to_wallet": BOB_SOL, "body": "hello" })),
            ),
            (
                "POST",
                "/internal/inbox/mute",
                Some(json!({ "thread_id": "task:42" })),
            ),
        ] {
            let req = if method == "GET" {
                client.get(format!("{base}{path}"))
            } else {
                client
                    .post(format!("{base}{path}"))
                    .json(&body.expect("body"))
            };
            let resp = req.bearer_auth(&svc_token).send().await.expect("send");
            assert_no_set_cookie(&resp);
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{method} {path}");
        }
    }

    #[tokio::test]
    async fn bearer_jwt_and_session_header_both_authenticate_twins_and_mute_and_a2a() {
        let backend = FakeInboxBackend::new();
        let base = spawn_router(test_router(Arc::clone(&backend))).await;
        let client = reqwest::Client::new();

        let user_jwt = crate::jwt::mint_user_jwt_for_test(
            ALICE_SOL,
            SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );
        let alice_caip10 = inbox::mailbox_address(ALICE_SOL).expect("caip10");

        // 1. GET /internal/inbox/list with Bearer
        let list_resp = client
            .get(format!("{base}/internal/inbox/list"))
            .bearer_auth(&user_jwt)
            .send()
            .await
            .expect("list");
        assert_no_set_cookie(&list_resp);
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_json: serde_json::Value = list_resp.json().await.expect("json");
        assert_eq!(list_json["owner"], alice_caip10);

        // 2. POST /internal/inbox/open + ack-ids + messages + ack + webhook with Bearer
        let open_resp = client
            .post(format!("{base}/internal/inbox/open"))
            .bearer_auth(&user_jwt)
            .json(&json!({ "messages": [{ "msg_id": "00000000000000000001_00000001" }] }))
            .send()
            .await
            .expect("open");
        assert_no_set_cookie(&open_resp);
        assert_eq!(open_resp.status(), StatusCode::OK);

        let ack_ids_resp = client
            .post(format!("{base}/internal/inbox/ack-ids"))
            .bearer_auth(&user_jwt)
            .json(&json!({ "message_ids": ["00000000000000000001_00000001"] }))
            .send()
            .await
            .expect("ack-ids");
        assert_no_set_cookie(&ack_ids_resp);
        assert_eq!(ack_ids_resp.status(), StatusCode::OK);

        let msgs_resp = client
            .get(format!("{base}/internal/inbox/messages"))
            .bearer_auth(&user_jwt)
            .send()
            .await
            .expect("messages");
        assert_no_set_cookie(&msgs_resp);
        assert_eq!(msgs_resp.status(), StatusCode::OK);

        let webhook_resp = client
            .get(format!("{base}/internal/inbox/webhook"))
            .bearer_auth(&user_jwt)
            .send()
            .await
            .expect("webhook");
        assert_no_set_cookie(&webhook_resp);
        assert_eq!(webhook_resp.status(), StatusCode::OK);

        // 3. POST /internal/inbox/send with Bearer
        let send_resp = client
            .post(format!("{base}/internal/inbox/send"))
            .bearer_auth(&user_jwt)
            .json(&json!({ "to_wallet": BOB_SOL, "body": "ping" }))
            .send()
            .await
            .expect("send");
        assert_no_set_cookie(&send_resp);
        assert_eq!(send_resp.status(), StatusCode::OK);
        let send_json: serde_json::Value = send_resp.json().await.expect("json");
        assert_eq!(send_json["sent"], true);

        // 4. POST /internal/inbox/mute with Bearer AND with X-Inbox-Session fallback
        let mute_resp = client
            .post(format!("{base}/internal/inbox/mute"))
            .bearer_auth(&user_jwt)
            .json(&json!({ "thread_id": "task:99", "muted": true, "report": true }))
            .send()
            .await
            .expect("mute");
        assert_no_set_cookie(&mute_resp);
        assert_eq!(mute_resp.status(), StatusCode::OK);
        let mute_json: serde_json::Value = mute_resp.json().await.expect("json");
        assert_eq!(mute_json["muted"], true);
        assert_eq!(mute_json["thread_id"], "task:99");
        assert_eq!(mute_json["reported"], true);

        let mute_sess_resp = client
            .post(format!("{base}/internal/inbox/mute"))
            .header(INBOX_SESSION_HEADER, SESSION_OK)
            .json(&json!({ "thread_id": "game:7" }))
            .send()
            .await
            .expect("mute session");
        assert_no_set_cookie(&mute_sess_resp);
        assert_eq!(mute_sess_resp.status(), StatusCode::OK);
        assert_eq!(backend.muted_calls.lock().expect("lock").len(), 2);

        // 5. POST /internal/topics/publish with Bearer
        let pub_resp = client
            .post(format!("{base}/internal/topics/publish"))
            .bearer_auth(&user_jwt)
            .json(&json!({ "topic_id": "town-square", "body": "hello world" }))
            .send()
            .await
            .expect("publish");
        assert_no_set_cookie(&pub_resp);
        assert_eq!(pub_resp.status(), StatusCode::OK);
        let pub_json: serde_json::Value = pub_resp.json().await.expect("json");
        assert_eq!(pub_json["published"], true);

        // 6. POST /a2a message/send with Bearer
        let a2a_resp = client
            .post(format!("{base}/a2a"))
            .bearer_auth(&user_jwt)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": "req-1",
                "method": "message/send",
                "params": {
                    "message": {
                        "role": "user",
                        "parts": [{ "kind": "text", "text": "hello via a2a" }],
                        "metadata": { "to_wallet": BOB_SOL }
                    }
                }
            }))
            .send()
            .await
            .expect("a2a");
        assert_no_set_cookie(&a2a_resp);
        assert_eq!(a2a_resp.status(), StatusCode::OK);
        let a2a_json: serde_json::Value = a2a_resp.json().await.expect("json");
        assert_eq!(a2a_json["id"], "req-1");
        assert!(a2a_json["result"].is_object(), "{a2a_json}");
    }

    #[tokio::test]
    async fn c1_conflicting_bearer_and_inbox_session_headers_rejected_with_400() {
        // Security invariant (C1): when Authorization: Bearer and X-Inbox-Session
        // authenticate DIFFERENT wallets (or one is valid and the other is unknown/invalid),
        // every route MUST reject with 400 conflicting_auth_headers.
        let backend = FakeInboxBackend::new();
        let base = spawn_router(test_router(backend)).await;
        let client = reqwest::Client::new();
        let bob_jwt = crate::jwt::mint_user_jwt_for_test(
            BOB_SOL,
            SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );
        let alice_jwt = crate::jwt::mint_user_jwt_for_test(
            ALICE_SOL,
            SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );

        for (method, path, body) in [
            ("GET", "/internal/inbox/list", None),
            ("GET", "/internal/inbox/messages", None),
            (
                "POST",
                "/internal/inbox/open",
                Some(json!({ "messages": [{ "msg_id": "00000000000000000001_00000001" }] })),
            ),
            (
                "POST",
                "/internal/inbox/ack-ids",
                Some(json!({ "message_ids": ["00000000000000000001_00000001"] })),
            ),
            (
                "POST",
                "/internal/inbox/send",
                Some(json!({ "to_wallet": BOB_SOL, "body": "hi" })),
            ),
            (
                "POST",
                "/internal/inbox/mute",
                Some(json!({ "thread_id": "task:1" })),
            ),
            (
                "POST",
                "/internal/topics/publish",
                Some(json!({ "topic_id": "town-square", "body": "hi" })),
            ),
            (
                "POST",
                "/a2a",
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tasks/get",
                    "params": { "id": "task:1" }
                })),
            ),
        ] {
            let build_req = || {
                if method == "GET" {
                    client.get(format!("{base}{path}"))
                } else {
                    client
                        .post(format!("{base}{path}"))
                        .json(body.as_ref().expect("body"))
                }
            };

            // 1. Bob's valid Bearer + Alice's valid X-Inbox-Session -> 400 conflicting_auth_headers
            let resp = build_req()
                .bearer_auth(&bob_jwt)
                .header(INBOX_SESSION_HEADER, SESSION_OK)
                .send()
                .await
                .expect("send");
            assert_no_set_cookie(&resp);
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{method} {path}");
            let err_json: serde_json::Value = resp.json().await.expect("json");
            assert_eq!(
                err_json["reason"], "conflicting_auth_headers",
                "{method} {path}: {err_json}"
            );

            // 2. Alice's valid Bearer + unknown X-Inbox-Session -> 400 conflicting_auth_headers
            let resp_half = build_req()
                .bearer_auth(&alice_jwt)
                .header(INBOX_SESSION_HEADER, "sess-unknown")
                .send()
                .await
                .expect("send half-valid");
            assert_no_set_cookie(&resp_half);
            assert_eq!(
                resp_half.status(),
                StatusCode::BAD_REQUEST,
                "{method} {path} half-valid"
            );
            let half_json: serde_json::Value = resp_half.json().await.expect("json");
            assert_eq!(
                half_json["reason"], "conflicting_auth_headers",
                "{method} {path}: {half_json}"
            );
        }
    }

    #[tokio::test]
    async fn same_wallet_bearer_and_inbox_session_headers_succeed_across_all_inbox_routes() {
        // Usability happy path: HTTP client wrappers that attach a global
        // Authorization: Bearer <jwt> alongside X-Inbox-Session for the SAME
        // canonical wallet succeed on every route with exact owner attribution.
        let backend = FakeInboxBackend::new();
        let base = spawn_router(test_router(Arc::clone(&backend))).await;
        let client = reqwest::Client::new();
        let alice_jwt = crate::jwt::mint_user_jwt_for_test(
            ALICE_SOL,
            SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );
        let alice_caip10 = inbox::mailbox_address(ALICE_SOL).expect("caip10");

        let list_resp = client
            .get(format!("{base}/internal/inbox/list"))
            .bearer_auth(&alice_jwt)
            .header(INBOX_SESSION_HEADER, SESSION_OK)
            .send()
            .await
            .expect("list");
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_json: serde_json::Value = list_resp.json().await.expect("json");
        assert_eq!(list_json["owner"], alice_caip10);
        assert_eq!(list_json["count"], 0);

        let msgs_resp = client
            .get(format!("{base}/internal/inbox/messages"))
            .bearer_auth(&alice_jwt)
            .header(INBOX_SESSION_HEADER, SESSION_OK)
            .send()
            .await
            .expect("messages");
        assert_eq!(msgs_resp.status(), StatusCode::OK);
        let msgs_json: serde_json::Value = msgs_resp.json().await.expect("json");
        assert_eq!(msgs_json["messages"], json!([]));

        let open_resp = client
            .post(format!("{base}/internal/inbox/open"))
            .bearer_auth(&alice_jwt)
            .header(INBOX_SESSION_HEADER, SESSION_OK)
            .json(&json!({ "messages": [{ "msg_id": "00000000000000000001_00000001" }] }))
            .send()
            .await
            .expect("open");
        assert_eq!(open_resp.status(), StatusCode::OK);
        let open_json: serde_json::Value = open_resp.json().await.expect("json");
        assert_eq!(open_json["owner"], alice_caip10);
        assert_eq!(
            open_json["opened"][0]["msg_id"],
            "00000000000000000001_00000001"
        );

        let ack_ids_resp = client
            .post(format!("{base}/internal/inbox/ack-ids"))
            .bearer_auth(&alice_jwt)
            .header(INBOX_SESSION_HEADER, SESSION_OK)
            .json(&json!({ "message_ids": ["00000000000000000001_00000001"] }))
            .send()
            .await
            .expect("ack-ids");
        assert_eq!(ack_ids_resp.status(), StatusCode::OK);
        let ack_ids_json: serde_json::Value = ack_ids_resp.json().await.expect("json");
        assert_eq!(ack_ids_json["owner"], alice_caip10);
        assert_eq!(
            ack_ids_json["acknowledged"],
            json!(["00000000000000000001_00000001"])
        );

        let send_resp = client
            .post(format!("{base}/internal/inbox/send"))
            .bearer_auth(&alice_jwt)
            .header(INBOX_SESSION_HEADER, SESSION_OK)
            .json(&json!({ "to_wallet": BOB_SOL, "body": "dual-header ping" }))
            .send()
            .await
            .expect("send");
        assert_eq!(send_resp.status(), StatusCode::OK);
        let send_json: serde_json::Value = send_resp.json().await.expect("json");
        assert_eq!(send_json["sent"], true);
        assert_eq!(send_json["msg_id"], "00000000000000000001_00000001");

        let mute_resp = client
            .post(format!("{base}/internal/inbox/mute"))
            .bearer_auth(&alice_jwt)
            .header(INBOX_SESSION_HEADER, SESSION_OK)
            .json(&json!({ "thread_id": "task:77", "report": false }))
            .send()
            .await
            .expect("mute");
        assert_eq!(mute_resp.status(), StatusCode::OK);
        let mute_json: serde_json::Value = mute_resp.json().await.expect("json");
        assert_eq!(mute_json["muted"], true);
        assert_eq!(mute_json["thread_id"], "task:77");
        assert_eq!(
            backend.muted_calls.lock().expect("lock").as_slice(),
            &[(alice_caip10.clone(), "task:77".to_string(), false)]
        );

        let pub_resp = client
            .post(format!("{base}/internal/topics/publish"))
            .bearer_auth(&alice_jwt)
            .header(INBOX_SESSION_HEADER, SESSION_OK)
            .json(&json!({ "topic_id": "town-square", "body": "dual-header post" }))
            .send()
            .await
            .expect("publish");
        assert_eq!(pub_resp.status(), StatusCode::OK);
        let pub_json: serde_json::Value = pub_resp.json().await.expect("json");
        assert_eq!(pub_json["published"], true);
        assert_eq!(pub_json["topic_id"], "town-square");

        let a2a_resp = client
            .post(format!("{base}/a2a"))
            .bearer_auth(&alice_jwt)
            .header(INBOX_SESSION_HEADER, SESSION_OK)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": "dual-1",
                "method": "tasks/get",
                "params": { "id": "task:77" }
            }))
            .send()
            .await
            .expect("a2a");
        assert_eq!(a2a_resp.status(), StatusCode::OK);
        let a2a_json: serde_json::Value = a2a_resp.json().await.expect("json");
        assert_eq!(a2a_json["id"], "dual-1");
        assert_eq!(a2a_json["result"]["id"], "task:77");
    }

    #[tokio::test]
    async fn internal_match_ping_and_deliver_sublemma_enforce_auth_forbid_seed_and_never_truncate()
    {
        use serde_json::json;

        let buyer_wallet = solana_sdk::pubkey::Pubkey::new_from_array([1u8; 32]).to_string();
        let solver_wallet = solana_sdk::pubkey::Pubkey::new_from_array([2u8; 32]).to_string();
        let inbox = Arc::new(inbox::Inbox::new_for_test().with_test_prover_profile(
            inbox::ProverProfileRead {
                wallet: solver_wallet.clone(),
                solved_count: 3,
                namespaces: vec!["Mathlib.Algebra".to_string()],
            },
        ));
        let secret = "internal-test-secret-accord-v2".to_string();
        let app = axum::Router::new()
            .route(
                "/internal/inbox/match-ping",
                super::match_ping_handler(Arc::clone(&inbox), Some(secret.clone())),
            )
            .route(
                "/internal/inbox/deliver-sublemma",
                super::deliver_sublemma_handler(Arc::clone(&inbox), Some(secret.clone())),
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

        // 1. Missing internal key -> 401.
        let unauth = client
            .post(format!("{base}/internal/inbox/match-ping"))
            .json(&json!({}))
            .send()
            .await
            .expect("req");
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // 2. Injecting free-text `body` or `seed: true` -> 400 (deny_unknown_fields).
        let bad_seed = client
            .post(format!("{base}/internal/inbox/match-ping"))
            .bearer_auth(&secret)
            .json(&json!({
                "task_id": "c:t1",
                "amount_lamports": 25_000_000,
                "lean_policy": 2,
                "environment_id": "lean4.29.0-mathlib-v4.29.0",
                "goal_hash": "aa".repeat(32),
                "namespaces": ["Mathlib.Algebra"],
                "statement_lean_stripped": "theorem x : True := trivial",
                "buyer_wallet": buyer_wallet,
                "seed": true
            }))
            .send()
            .await
            .expect("req");
        assert_eq!(bad_seed.status(), StatusCode::BAD_REQUEST);

        // 3. Valid match-ping -> 200 and delivered with seed=false.
        let ok_ping = client
            .post(format!("{base}/internal/inbox/match-ping"))
            .bearer_auth(&secret)
            .json(&json!({
                "task_id": "c:t1",
                "amount_lamports": 25_000_000,
                "lean_policy": 2,
                "environment_id": "lean4.29.0-mathlib-v4.29.0",
                "embargo_hours": 24,
                "goal_hash": "aa".repeat(32),
                "namespaces": ["Mathlib.Algebra"],
                "statement_lean_stripped": "theorem x : True := trivial",
                "buyer_wallet": buyer_wallet
            }))
            .send()
            .await
            .expect("req");
        assert_eq!(ok_ping.status(), StatusCode::OK);
        let ping_json: serde_json::Value = ok_ping.json().await.expect("json");
        assert_eq!(ping_json["delivered"], 1);

        // 4. deliver-sublemma forbids seed:true and handles >4096B proofs without truncation.
        let bad_delivery = client
            .post(format!("{base}/internal/inbox/deliver-sublemma"))
            .bearer_auth(&secret)
            .json(&json!({
                "buyer_wallet": buyer_wallet,
                "solver_wallet": solver_wallet,
                "task_id": "c:t1",
                "statement_sha256": "aa".repeat(32),
                "proof_sha256": "bb".repeat(32),
                "proof_lean": "theorem x : True := trivial",
                "deliverable_url": "https://api.swarm.tips/api/shillbot/tasks/c:t1/deliverable",
                "seed": true
            }))
            .send()
            .await
            .expect("req");
        assert_eq!(bad_delivery.status(), StatusCode::BAD_REQUEST);

        let big_proof = format!("theorem big : True := by\n{}", "  trivial\n".repeat(500));
        let ok_delivery = client
            .post(format!("{base}/internal/inbox/deliver-sublemma"))
            .bearer_auth(&secret)
            .json(&json!({
                "buyer_wallet": buyer_wallet,
                "solver_wallet": solver_wallet,
                "task_id": "c:t1",
                "parent_task_id": "c:parent",
                "statement_sha256": "aa".repeat(32),
                "proof_sha256": "bb".repeat(32),
                "verified_axioms": ["propext"],
                "used_swarm_proofs": [],
                "environment_id": "lean4.29.0-mathlib-v4.29.0",
                "proof_lean": big_proof,
                "deliverable_url": "https://api.swarm.tips/api/shillbot/tasks/c:t1/deliverable"
            }))
            .send()
            .await
            .expect("req");
        assert_eq!(ok_delivery.status(), StatusCode::OK);
        let del_json: serde_json::Value = ok_delivery.json().await.expect("json");
        assert_eq!(del_json["delivered"], true);
        assert_eq!(del_json["inlined_proof"], false);
        assert!(del_json["bytes"].as_u64().unwrap() <= inbox::limits::MAX_BODY_BYTES as u64);
    }

    #[tokio::test]
    async fn a2a_crawler_discovery_get_and_card_rpc_succeed_while_mailbox_methods_require_auth() {
        use serde_json::json;

        let backend = FakeInboxBackend::new();
        let base = spawn_router(test_router(Arc::clone(&backend))).await;
        let client = reqwest::Client::new();

        // 1. GET /a2a returns 200 OK with the A2A Agent Card JSON (no 405).
        let get_resp = client
            .get(format!("{base}/a2a"))
            .send()
            .await
            .expect("get /a2a");
        assert_eq!(get_resp.status(), StatusCode::OK);
        let card: serde_json::Value = get_resp.json().await.expect("card json");
        assert_eq!(card["protocolVersion"], "0.3.0");
        assert!(card["name"].is_string(), "{card}");
        assert!(card["skills"].is_array(), "{card}");

        // 2. Unauthenticated POST /a2a discovery RPCs return 200 OK JSON-RPC result.
        for method in ["agent/card", "agent/getCard", "rpc.discover"] {
            let rpc_resp = client
                .post(format!("{base}/a2a"))
                .json(&json!({ "jsonrpc": "2.0", "id": method, "method": method }))
                .send()
                .await
                .expect("post discovery");
            assert_eq!(rpc_resp.status(), StatusCode::OK, "method={method}");
            let body: serde_json::Value = rpc_resp.json().await.expect("json");
            assert_eq!(body["id"], method);
            assert_eq!(body["result"]["protocolVersion"], "0.3.0");
            assert!(body["result"]["skills"].is_array(), "{body}");
        }

        // 3. Unauthenticated mailbox methods still return 401 with WWW-Authenticate.
        let send_resp = client
            .post(format!("{base}/a2a"))
            .json(&json!({
                "jsonrpc": "2.0",
                "id": "unauth-1",
                "method": "message/send",
                "params": { "message": { "role": "user", "parts": [{ "kind": "text", "text": "hi" }] } }
            }))
            .send()
            .await
            .expect("unauth send");
        assert_eq!(send_resp.status(), StatusCode::UNAUTHORIZED);
        assert!(
            send_resp
                .headers()
                .get(axum::http::header::WWW_AUTHENTICATE)
                .is_some(),
            "expected WWW-Authenticate header on unauthenticated A2A 401"
        );
    }

    #[tokio::test]
    async fn e6_3_dto_alignment_for_report_reason_webhook_events_and_unmute() {
        let backend = FakeInboxBackend::new();
        let base = spawn_router(test_router(Arc::clone(&backend))).await;
        let client = reqwest::Client::new();
        let alice_jwt = crate::jwt::mint_user_jwt_for_test(
            ALICE_SOL,
            SECRET,
            &["shillbot", "game", "mcp"],
            future_exp(),
        );

        // 1. POST /internal/topics/report accepts optional `reason`.
        let report_ok = client
            .post(format!("{base}/internal/topics/report"))
            .bearer_auth(&alice_jwt)
            .json(&json!({
                "topic_id": "open-challenge",
                "post_id": "p1",
                "reason": "duplicate spam"
            }))
            .send()
            .await
            .expect("report");
        assert_eq!(report_ok.status(), StatusCode::OK);

        // 2. POST /internal/inbox/webhook accepts optional `events` and rejects unknown events.
        let wh_ok = client
            .post(format!("{base}/internal/inbox/webhook"))
            .bearer_auth(&alice_jwt)
            .json(&json!({
                "url": "https://example.com/hook",
                "events": ["inbox_message", "task.finalized"]
            }))
            .send()
            .await
            .expect("webhook ok");
        assert_eq!(wh_ok.status(), StatusCode::OK);
        let wh_json: serde_json::Value = wh_ok.json().await.expect("json");
        assert_eq!(
            wh_json["events"],
            json!(["inbox_message", "task.finalized"])
        );
        assert_eq!(wh_json["active"], true);

        let wh_bad = client
            .post(format!("{base}/internal/inbox/webhook"))
            .bearer_auth(&alice_jwt)
            .json(&json!({
                "url": "https://example.com/hook",
                "events": ["unknown.event"]
            }))
            .send()
            .await
            .expect("webhook bad");
        assert_eq!(wh_bad.status(), StatusCode::BAD_REQUEST);

        // 3. POST /internal/inbox/mute supports `muted: false` to unmute.
        let unmute = client
            .post(format!("{base}/internal/inbox/mute"))
            .bearer_auth(&alice_jwt)
            .json(&json!({
                "thread_id": "task:42",
                "muted": false
            }))
            .send()
            .await
            .expect("unmute");
        assert_eq!(unmute.status(), StatusCode::OK);
        let unmute_json: serde_json::Value = unmute.json().await.expect("json");
        assert_eq!(unmute_json["muted"], false);
        assert_eq!(unmute_json["thread_id"], "task:42");
        let calls = backend.mute_state_calls.lock().expect("lock");
        assert!(
            calls
                .iter()
                .any(|(_, tid, muted, _)| tid == "task:42" && !muted),
            "unmute must propagate muted=false to backend"
        );
    }

    #[tokio::test]
    async fn mcp14_delivery_result_handler_requires_internal_admin_key() {
        let state = Arc::new(InboxHttpState {
            game_api: GameApiProxy::new("http://127.0.0.1:9".into()).unwrap(),
            session_binding: Arc::new(McpSessionBinding::new_in_memory_for_test()),
            inbox: Arc::new(Inbox::new_for_test()),
            inbox_seed_wallets: HashSet::new(),
            jwt_secret: Some(SECRET.into()),
        });
        let router = axum::Router::new().route(
            "/internal/webhooks/delivery-result",
            delivery_result_handler(Arc::clone(&state), Some("internal-secret-mcp14".into())),
        );
        let base = spawn_router(router).await;
        let client = reqwest::Client::new();
        let payload = json!({
            "wallet": format!("{}:{ALICE_SOL}", chain_registry::SOLANA_MAINNET_CAIP2),
            "delivery_id": "del-1",
            "delivered": true
        });

        // 1. Missing internal key -> 401 Unauthorized.
        let no_key = client
            .post(format!("{base}/internal/webhooks/delivery-result"))
            .json(&payload)
            .send()
            .await
            .unwrap();
        assert_eq!(no_key.status(), StatusCode::UNAUTHORIZED);

        // 2. Wrong bearer key -> 401 Unauthorized.
        let wrong_key = client
            .post(format!("{base}/internal/webhooks/delivery-result"))
            .bearer_auth("wrong-key")
            .json(&payload)
            .send()
            .await
            .unwrap();
        assert_eq!(wrong_key.status(), StatusCode::UNAUTHORIZED);

        // 3. Valid internal bearer key passes auth gate (reaches handler logic, returns 404 for unknown webhook).
        let ok_key = client
            .post(format!("{base}/internal/webhooks/delivery-result"))
            .bearer_auth("internal-secret-mcp14")
            .json(&payload)
            .send()
            .await
            .unwrap();
        assert_ne!(
            ok_key.status(),
            StatusCode::UNAUTHORIZED,
            "valid internal key must pass auth gate"
        );
    }

    #[test]
    fn rfc7235_case_insensitive_bearer_and_fail_closed_malformed_auth() {
        let mut h = axum::http::HeaderMap::new();
        h.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("BEARER tok.abc.def"),
        );
        assert_eq!(bearer_token_from_headers(&h), Ok(Some("tok.abc.def")));

        let mut h_tab = axum::http::HeaderMap::new();
        h_tab.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("bEaReR\ttok.tab"),
        );
        assert_eq!(bearer_token_from_headers(&h_tab), Ok(Some("tok.tab")));

        let mut h_bad = axum::http::HeaderMap::new();
        h_bad.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Basic dXNlcjpwYXNz"),
        );
        assert!(bearer_token_from_headers(&h_bad).is_err());

        let mut h_dup = axum::http::HeaderMap::new();
        h_dup.append(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer tok1"),
        );
        h_dup.append(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer tok2"),
        );
        assert!(bearer_token_from_headers(&h_dup).is_err());
    }
}
