//! Bounded per-caller sliding-window HTTP rate limiter (C8).
//!
//! Protects public HTTP endpoints on `mcp-server` from abusive polling,
//! credential-stuffing, and unbounded map-growth OOMs:
//! - `GET` / `HEAD` and `/mcp` JSON-RPC endpoints: 600 requests / 60s per caller key
//! - `POST` / `DELETE` / REST write endpoints: 60 requests / 60s per caller key
//! - Hard cap of [`MAX_BUCKETS`] (10,000) distinct keys in memory: on collision
//!   at capacity, expired buckets are swept first; if [`MAX_BUCKETS`] active
//!   callers remain, new callers **fail closed** with `429 Too Many Requests`
//!   rather than growing the map unboundedly.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Hard ceiling on in-memory rate-limit buckets (C8 OOM guard).
pub const MAX_BUCKETS: usize = 10_000;

/// Public HTTP read & `/mcp` JSON-RPC limit: 600 requests per minute (10 req/s per IP),
/// allowing `game_check_match` polling and multi-agent cohorts behind one NAT IP without 429s.
pub const PUBLIC_READ_PER_MINUTE: usize = 600;

/// Alias retained for callers referencing the `GET` read bucket constant.
pub const PUBLIC_GET_PER_MINUTE: usize = PUBLIC_READ_PER_MINUTE;

/// Public HTTP write limit (`POST`, `DELETE`, etc. on REST write routes): 60 requests per minute.
pub const PUBLIC_WRITE_PER_MINUTE: usize = 60;

/// Per-IP ceiling on authenticated `POST /v1/comms/rooms/*/messages` writes so
/// rotating free `$0` wallets from one IP cannot bypass HTTP write rate limiting (`S09b-P1-01`).
pub const COMMS_WRITE_IP_PER_MINUTE: usize = 240;

/// Strict per-wallet invite redemption ceiling on `POST /v1/networks/invites/redeem` (brute-force guard).
pub const NETWORKS_INVITE_REDEEM_WALLET_PER_MINUTE: usize = 10;

/// Strict per-IP invite redemption ceiling on `POST /v1/networks/invites/redeem` (brute-force guard).
pub const NETWORKS_INVITE_REDEEM_IP_PER_MINUTE: usize = 30;

const WINDOW_SECS: u64 = 60;
const X_FORWARDED_FOR_HEADER: &str = "x-forwarded-for";

const RATE_LIMIT_CORS: [(&str, &str); 4] = [
    ("Access-Control-Allow-Origin", "*"),
    (
        "Access-Control-Allow-Methods",
        "GET, POST, PUT, PATCH, DELETE, OPTIONS",
    ),
    (
        "Access-Control-Allow-Headers",
        "content-type, authorization, x-inbox-session, x-api-key",
    ),
    ("Access-Control-Expose-Headers", "retry-after, x-request-id"),
];

/// Bounded sliding-window rate limiter.
pub struct RateLimiter {
    buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
    max_requests: usize,
    window: Duration,
    max_buckets: usize,
}

impl RateLimiter {
    pub fn new(max_requests: usize, window: Duration) -> Self {
        Self::with_max_buckets(max_requests, window, MAX_BUCKETS)
    }

    pub fn with_max_buckets(max_requests: usize, window: Duration, max_buckets: usize) -> Self {
        assert!(max_requests > 0, "max_requests must be > 0");
        assert!(!window.is_zero(), "window must be non-zero");
        assert!(max_buckets > 0, "max_buckets must be > 0");
        Self {
            buckets: Mutex::new(HashMap::new()),
            max_requests,
            window,
            max_buckets,
        }
    }

    /// Check and record one request for `key` at `now`.
    ///
    /// Returns `Ok(())` when allowed, or `Err(retry_after_secs)` when the
    /// caller exceeded `max_requests` in `window`. When `max_buckets` is
    /// reached, expired buckets are swept first; if still full, the
    /// least-recently-seen bucket is evicted so memory stays strictly bounded
    /// without allowing spoofed keys to trigger a global 429 lockout (`HIGH-11`).
    pub fn check_at(&self, key: &str, now: Instant) -> Result<(), u64> {
        let mut map = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(deque) = map.get_mut(key) {
            prune_deque(deque, now, self.window);
            if deque.len() >= self.max_requests {
                let retry_after = deque
                    .front()
                    .map(|&oldest| retry_after_secs(oldest, now, self.window))
                    .unwrap_or(1);
                return Err(retry_after);
            }
            deque.push_back(now);
            return Ok(());
        }

        if map.len() >= self.max_buckets {
            sweep_expired(&mut map, now, self.window);
            if map.len() >= self.max_buckets {
                if let Some(lru_key) = map
                    .iter()
                    .min_by_key(|(_, deque)| deque.back().copied())
                    .map(|(k, _)| k.clone())
                {
                    map.remove(&lru_key);
                }
            }
        }

        let mut deque = VecDeque::with_capacity(4);
        deque.push_back(now);
        map.insert(key.to_string(), deque);
        Ok(())
    }

    pub fn check(&self, key: &str) -> Result<(), u64> {
        self.check_at(key, Instant::now())
    }

    /// Check and record one request for `key`, returning the exact recorded `Instant`
    /// so callers can undo the token via [`Self::release_entry`] if a downstream
    /// transport/connect error aborts before execution begins.
    pub fn check_stamped(&self, key: &str) -> Result<Instant, u64> {
        let now = Instant::now();
        self.check_at(key, now).map(|()| now)
    }

    /// Undo one previously recorded entry for `key` (exact timestamp match when
    /// present, otherwise popping the newest entry). Safe no-op if evicted.
    pub fn release_entry(&self, key: &str, stamp: Instant) {
        let mut map = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(deque) = map.get_mut(key) {
            if let Some(pos) = deque.iter().rposition(|&ts| ts == stamp) {
                deque.remove(pos);
            } else {
                deque.pop_back();
            }
            if deque.is_empty() {
                map.remove(key);
            }
        }
    }

    #[cfg(test)]
    pub fn max_requests(&self) -> usize {
        self.max_requests
    }

    #[cfg(test)]
    pub fn bucket_count(&self) -> usize {
        self.buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

fn prune_deque(deque: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while let Some(&oldest) = deque.front() {
        if now.saturating_duration_since(oldest) >= window {
            deque.pop_front();
        } else {
            break;
        }
    }
}

fn sweep_expired(map: &mut HashMap<String, VecDeque<Instant>>, now: Instant, window: Duration) {
    for deque in map.values_mut() {
        prune_deque(deque, now, window);
    }
    map.retain(|_, deque| !deque.is_empty());
}

fn retry_after_secs(oldest: Instant, now: Instant, window: Duration) -> u64 {
    let elapsed = now.saturating_duration_since(oldest);
    let remaining = window.saturating_sub(elapsed);
    let secs = remaining.as_secs();
    if remaining.subsec_nanos() > 0 {
        secs.saturating_add(1).max(1)
    } else {
        secs.max(1)
    }
}

/// Extract the verified client IP behind GCP External Application Load Balancer
/// (`<untrusted_prefix...>, <real_client_ip>, <gcp_lb_ip>`) or single-hop proxy.
///
/// Never trusts leftmost `X-Forwarded-For` prefixes when 3+ hops are present (`CRIT-05`).
pub fn extract_gcp_lb_client_ip(headers: &HeaderMap) -> Option<std::net::IpAddr> {
    // RFC 9110 §5.3: multiple X-Forwarded-For header lines are semantically
    // equivalent to a single comma-separated list in header order (`P2-H7`).
    let mut hops: Vec<&str> = Vec::new();
    for val in headers.get_all(X_FORWARDED_FOR_HEADER) {
        if let Ok(raw) = val.to_str() {
            for hop in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                hops.push(hop);
            }
        }
    }
    extract_gcp_lb_client_ip_hops(&hops)
}

fn extract_gcp_lb_client_ip_hops(hops: &[&str]) -> Option<std::net::IpAddr> {
    match hops {
        [] => None,
        [single] => single.parse::<std::net::IpAddr>().ok(),
        many => {
            let candidate = many[many.len().saturating_sub(2)];
            if let Ok(ip) = candidate.parse::<std::net::IpAddr>() {
                Some(ip)
            } else {
                many.last()
                    .and_then(|last| last.parse::<std::net::IpAddr>().ok())
            }
        }
    }
}

/// Derive a bounded, spoof-resistant network rate-limit key (`CRIT-05`).
///
/// Pre-authentication HTTP rate limiting MUST key on network peer / LB-verified
/// client IP rather than unverified `Authorization` or `X-Inbox-Session` headers
/// (which an attacker can randomize on every request to bypass rate limits).
pub fn caller_rate_key(headers: &HeaderMap) -> String {
    if let Some(caller) = api_transport::current_caller() {
        return format!("ip:{}", caller.peer.ip());
    }

    if let Some(ip) = extract_gcp_lb_client_ip(headers) {
        return format!("ip:{ip}");
    }

    "ip:unknown".to_string()
}

/// Pair of read (`GET`) and write (`POST`/`DELETE`/`other`) rate limiters for HTTP routes.
#[derive(Clone)]
pub struct HttpRateLimiters {
    pub read: Arc<RateLimiter>,
    pub write: Arc<RateLimiter>,
    /// Per-IP ceiling enforced alongside per-wallet limits on wallet-scoped
    /// writes (`POST /v1/comms/rooms/*/messages`, Private Network channel/KV
    /// writes, and own-mailbox `POST /internal/inbox/{ack-ids,ack,mute}`) (`S09b-P1-01`).
    pub comms_write_ip: Arc<RateLimiter>,
    /// Strict invite-redeem brute-force limit per wallet (`10/min`).
    pub networks_invite_redeem_wallet: Arc<RateLimiter>,
    /// Strict invite-redeem brute-force limit per IP (`30/min`).
    pub networks_invite_redeem_ip: Arc<RateLimiter>,
    /// Optional HS256 JWT secret used strictly to key authenticated
    /// wallet-scoped write limits (`POST /v1/comms/rooms/*/messages` and
    /// own-mailbox `POST /internal/inbox/{ack-ids,ack,mute}`) by verified
    /// wallet (preventing multi-agent NAT fleets from sharing one IP write
    /// bucket while preserving `CRIT-05` spoof resistance on unauthenticated
    /// calls and `#86-M2` IP caps on spam/auth/egress/creation writes).
    pub jwt_secret: Option<String>,
}

impl Default for HttpRateLimiters {
    fn default() -> Self {
        Self::with_jwt_secret(None)
    }
}

impl HttpRateLimiters {
    pub fn with_jwt_secret(jwt_secret: Option<String>) -> Self {
        Self::with_jwt_secret_and_multiplier(jwt_secret, 1)
    }

    /// Construct rate limiters with a bounded per-IP capacity multiplier (`1..=20`).
    /// Production callers MUST pass `1` (or derive via [`Self::with_jwt_secret_for_env`] /
    /// [`crate::config::staging_rate_limit_multiplier_from_env`], which fails closed to `1`
    /// unless `ENVIRONMENT == "staging"` and `GCP_PROJECT_ID != "coordination-game-prod"`).
    /// Per-wallet caps (such as `networks_invite_redeem_wallet`) are never multiplied.
    pub fn with_jwt_secret_and_multiplier(jwt_secret: Option<String>, ip_multiplier: u32) -> Self {
        let mult = usize::try_from(ip_multiplier.clamp(
            crate::config::STAGING_RATE_LIMIT_MULTIPLIER_MIN,
            crate::config::STAGING_RATE_LIMIT_MULTIPLIER_MAX,
        ))
        .unwrap_or(1);
        let window = Duration::from_secs(WINDOW_SECS);
        Self {
            read: Arc::new(RateLimiter::new(
                PUBLIC_GET_PER_MINUTE.saturating_mul(mult),
                window,
            )),
            write: Arc::new(RateLimiter::new(
                PUBLIC_WRITE_PER_MINUTE.saturating_mul(mult),
                window,
            )),
            comms_write_ip: Arc::new(RateLimiter::new(
                COMMS_WRITE_IP_PER_MINUTE.saturating_mul(mult),
                window,
            )),
            networks_invite_redeem_wallet: Arc::new(RateLimiter::new(
                NETWORKS_INVITE_REDEEM_WALLET_PER_MINUTE,
                window,
            )),
            networks_invite_redeem_ip: Arc::new(RateLimiter::new(
                NETWORKS_INVITE_REDEEM_IP_PER_MINUTE.saturating_mul(mult),
                window,
            )),
            jwt_secret,
        }
    }

    /// Pure staging-gated constructor honoring `MCP_STAGING_RATE_LIMIT_MULTIPLIER`
    /// ONLY when `ENVIRONMENT == "staging"` and `GCP_PROJECT_ID != "coordination-game-prod"`.
    #[cfg(test)]
    pub fn with_jwt_secret_for_env(
        jwt_secret: Option<String>,
        environment: Option<&str>,
        gcp_project_id: Option<&str>,
        raw_multiplier: Option<&str>,
    ) -> Self {
        let mult = crate::config::resolve_staging_rate_limit_multiplier(
            environment,
            gcp_project_id,
            raw_multiplier,
        );
        Self::with_jwt_secret_and_multiplier(jwt_secret, mult)
    }
}

fn is_exempt_probe_or_preflight(method: &Method, path: &str) -> bool {
    if *method == Method::OPTIONS {
        return true;
    }
    matches!(path, "/health" | "/ready" | "/internal/scaling-metric")
}

/// OIDC-verified `/_internal/mcp/*` callbacks dispatched in-process by `combined-api`
/// carry both `api_transport::current_caller().is_some()` (impossible over external HTTP)
/// and `x-combined-callback-verified: 1` (stripped on entry by `combined-api`), and are
/// rewritten to `/internal/*` paths.
/// Exempting them from the 60/min public write bucket prevents Google Cloud Workflows
/// callbacks from colliding on one shared Cloud Run peer IP (`MEDIUM-6`).
fn is_verified_combined_internal_callback(path: &str, headers: &HeaderMap) -> bool {
    path.starts_with("/internal/")
        && api_transport::current_caller().is_some()
        && headers
            .get(crate::COMBINED_CALLBACK_VERIFIED_HEADER)
            .and_then(|v| v.to_str().ok())
            == Some("1")
}

fn verified_wallet_rate_key(headers: &HeaderMap, jwt_secret: Option<&str>) -> Option<String> {
    let secret = jwt_secret?;
    let token = crate::jwt::extract_bearer_token(headers).ok()??;
    let wallet = crate::jwt::verify_user_jwt(token, secret, "mcp").ok()?;
    Some(format!("wallet:{wallet}"))
}

pub fn too_many_requests_response(retry_after_secs: u64) -> Response {
    let mut resp = (
        StatusCode::TOO_MANY_REQUESTS,
        RATE_LIMIT_CORS,
        axum::Json(serde_json::json!({
            "error": "rate_limited",
            "reason": "rate_limited",
            "message": "Rate limit exceeded for this bucket.",
            "retryable": true,
            "retry_after_secs": retry_after_secs,
            "recovery": "Wait retry_after_secs (see Retry-After header). For unauthenticated discovery, read cached GET https://api.shillbot.org/tasks/feed.json or GET https://api.coordination.game/v1/multiplayer/behavior; for higher wallet-scoped quotas, authenticate with Authorization: Bearer <jwt>.",
        })),
    )
        .into_response();
    if let Ok(val) = HeaderValue::from_str(&retry_after_secs.to_string()) {
        resp.headers_mut()
            .insert(axum::http::header::RETRY_AFTER, val);
    }
    resp
}

fn uses_read_or_rpc_bucket(method: &Method, path: &str) -> bool {
    *method == Method::GET
        || *method == Method::HEAD
        || path == "/mcp"
        || path.starts_with("/mcp/")
        || (*method == Method::POST && path == "/internal/inbox/open")
        || (*method == Method::POST
            && path.starts_with("/v1/networks/")
            && path.ends_with("/kv/batch-get"))
        || (path.starts_with("/v1/code/")
            && !path.starts_with("/v1/code/external-fetch")
            && !path.starts_with("/v1/code/mcp-call"))
}

fn is_comms_room_message_write(method: &Method, path: &str) -> bool {
    *method == Method::POST
        && path
            .strip_prefix("/v1/comms/rooms/")
            .and_then(|rest| rest.strip_suffix("/messages"))
            .is_some_and(|id| !id.is_empty() && !id.contains('/') && id != "." && id != "..")
}

fn is_own_mailbox_inbox_ack_or_mute(method: &Method, path: &str) -> bool {
    *method == Method::POST
        && matches!(
            path,
            "/internal/inbox/ack-ids" | "/internal/inbox/ack" | "/internal/inbox/mute"
        )
}

fn is_network_member_data_write(method: &Method, path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/v1/networks/") else {
        return false;
    };
    if *method == Method::POST && rest.ends_with("/entries") {
        let parts: Vec<&str> = rest.split('/').collect();
        return parts.len() == 4
            && parts[0].starts_with("pnet_")
            && parts[1] == "channels"
            && !parts[2].is_empty()
            && parts[3] == "entries";
    }
    if (*method == Method::PUT || *method == Method::DELETE) && rest.ends_with("/kv") {
        let parts: Vec<&str> = rest.split('/').collect();
        return parts.len() == 2 && parts[0].starts_with("pnet_") && parts[1] == "kv";
    }
    false
}

fn is_network_invite_redeem(method: &Method, path: &str) -> bool {
    *method == Method::POST && path == "/v1/networks/invites/redeem"
}

fn is_wallet_scoped_write(method: &Method, path: &str) -> bool {
    is_comms_room_message_write(method, path)
        || is_own_mailbox_inbox_ack_or_mute(method, path)
        || is_network_member_data_write(method, path)
}

/// Axum middleware enforcing C8 bounded rate limits across public HTTP routes.
pub async fn enforce_http_rate_limit(
    State(limiters): State<HttpRateLimiters>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method();
    let path = req.uri().path();
    if is_exempt_probe_or_preflight(method, path)
        || is_verified_combined_internal_callback(path, req.headers())
    {
        return next.run(req).await;
    }

    let ip_key = caller_rate_key(req.headers());
    // Strict anti-brute-force rate limit on Private Network invite redemption:
    // 30/min per IP AND 10/min per verified wallet.
    if is_network_invite_redeem(method, path) {
        if let Err(retry_after_secs) = limiters.networks_invite_redeem_ip.check(&ip_key) {
            tracing::warn!(
                event = "http_rate_limited",
                method = %method,
                path = %path,
                retry_after_secs,
                "Private network invite redeem rejected by IP brute-force limit"
            );
            return too_many_requests_response(retry_after_secs);
        }
        if let Some(wkey) = verified_wallet_rate_key(req.headers(), limiters.jwt_secret.as_deref())
        {
            if let Err(retry_after_secs) = limiters.networks_invite_redeem_wallet.check(&wkey) {
                tracing::warn!(
                    event = "http_rate_limited",
                    method = %method,
                    path = %path,
                    retry_after_secs,
                    "Private network invite redeem rejected by wallet brute-force limit"
                );
                return too_many_requests_response(retry_after_secs);
            }
        }
    }

    let is_read = uses_read_or_rpc_bucket(method, path);
    // Scope per-wallet + `comms_write_ip` (240/min) write bucketing STRICTLY to
    // authenticated `POST /v1/comms/rooms/*/messages` and own-mailbox state
    // acknowledgements/mutes (`POST /internal/inbox/{ack-ids,ack,mute}`)
    // (`#86-M2`), so multi-agent NAT cohorts do not starve room messaging or
    // Selective Inbox acks while all third-party/auth/egress/creation writes
    // (`/internal/inbox/{send,session,webhook}`, `/auth/*`,
    // `/internal/build-verify-tx`, `/v1/code/{external-fetch,mcp-call}`,
    // `/v1/comms/{rooms,latent/*,ws-ticket}`, `/a2a`) stay strictly
    // IP-bucketed at `PUBLIC_WRITE_PER_MINUTE` (60/min).
    let wallet_key = if is_wallet_scoped_write(method, path) {
        verified_wallet_rate_key(req.headers(), limiters.jwt_secret.as_deref())
    } else {
        None
    };
    let limiter = if is_read {
        &limiters.read
    } else {
        &limiters.write
    };

    if let Some(ref wkey) = wallet_key {
        if let Err(retry_after_secs) = limiters.comms_write_ip.check(&ip_key) {
            tracing::warn!(
                event = "http_rate_limited",
                method = %method,
                path = %path,
                retry_after_secs,
                "HTTP authenticated write rejected by per-IP ceiling"
            );
            return too_many_requests_response(retry_after_secs);
        }
        if let Err(retry_after_secs) = limiter.check(wkey) {
            tracing::warn!(
                event = "http_rate_limited",
                method = %method,
                path = %path,
                retry_after_secs,
                "HTTP request rejected by bounded wallet rate limiter"
            );
            return too_many_requests_response(retry_after_secs);
        }
    } else if let Err(retry_after_secs) = limiter.check(&ip_key) {
        tracing::warn!(
            event = "http_rate_limited",
            method = %method,
            path = %path,
            retry_after_secs,
            "HTTP request rejected by bounded rate limiter"
        );
        return too_many_requests_response(retry_after_secs);
    }

    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_sliding_window_and_recovers_after_expiry() {
        let limiter = RateLimiter::with_max_buckets(3, Duration::from_secs(60), 16);
        let t0 = Instant::now();

        assert!(limiter.check_at("ip:1.2.3.4", t0).is_ok());
        assert!(limiter
            .check_at(
                "ip:1.2.3.4",
                t0.checked_add(Duration::from_secs(10)).expect("t1")
            )
            .is_ok());
        assert!(limiter
            .check_at(
                "ip:1.2.3.4",
                t0.checked_add(Duration::from_secs(20)).expect("t2")
            )
            .is_ok());

        // 4th call within 60s window rejects with Retry-After > 0.
        let retry_after = limiter
            .check_at(
                "ip:1.2.3.4",
                t0.checked_add(Duration::from_secs(25)).expect("t3"),
            )
            .expect_err("must reject 4th request");
        assert_eq!(retry_after, 35);

        // Once t0 expires at t0 + 60s, one slot frees up.
        assert!(limiter
            .check_at(
                "ip:1.2.3.4",
                t0.checked_add(Duration::from_secs(60)).expect("t4")
            )
            .is_ok());
    }

    #[test]
    fn c8_max_buckets_sweeps_expired_and_lru_evicts_without_global_lockout() {
        let limiter = RateLimiter::with_max_buckets(2, Duration::from_secs(60), 3);
        let t0 = Instant::now();
        let t1 = t0.checked_add(Duration::from_secs(1)).expect("t1");
        let t2 = t0.checked_add(Duration::from_secs(2)).expect("t2");
        let t3 = t0.checked_add(Duration::from_secs(3)).expect("t3");

        assert!(limiter.check_at("k1", t0).is_ok());
        assert!(limiter.check_at("k2", t1).is_ok());
        assert!(limiter.check_at("k3", t2).is_ok());
        assert_eq!(limiter.bucket_count(), 3);

        // Refresh k1 at t3 so k2 becomes the least-recently-used key (last seen t1).
        assert!(limiter.check_at("k1", t3).is_ok());
        // k1 has now used 2/2 requests -> a 3rd call on k1 must be rate-limited.
        assert!(limiter.check_at("k1", t3).is_err());

        // New caller k4 at t3 MUST succeed by evicting LRU k2 (never global 429 lockout)
        // while keeping bucket_count strictly <= 3 and preserving k1's exhausted state!
        assert!(limiter.check_at("k4", t3).is_ok());
        assert_eq!(limiter.bucket_count(), 3);
        assert!(
            limiter.check_at("k1", t3).is_err(),
            "recent active abuser k1 must remain rate-limited after LRU eviction"
        );

        // At t0 + 62s, k3 (t2) expired, while k1 (t3) and k4 (t3) remain active.
        let t_swept = t0.checked_add(Duration::from_secs(62)).expect("t_swept");
        assert!(limiter.check_at("k5", t_swept).is_ok());
        assert_eq!(limiter.bucket_count(), 3); // k1 + k4 + k5
    }

    #[test]
    fn caller_rate_key_uses_right_hand_gcp_lb_xff_and_ignores_spoofed_headers() {
        let mut h = HeaderMap::new();
        assert_eq!(caller_rate_key(&h), "ip:unknown");

        // 2-hop GCP LB XFF (`<real_client>, <gfe_lb>`): picks `hops[len - 2]`.
        h.insert(
            X_FORWARDED_FOR_HEADER,
            HeaderValue::from_static("203.0.113.7, 34.102.136.180"),
        );
        assert_eq!(caller_rate_key(&h), "ip:203.0.113.7");

        // Attacker prepends spoofed leftmost XFF hops (`1.1.1.1, 8.8.8.8`):
        // GCP LB appends `203.0.113.7, 34.102.136.180` -> still keys on `203.0.113.7`!
        h.insert(
            X_FORWARDED_FOR_HEADER,
            HeaderValue::from_static("1.1.1.1, 8.8.8.8, 203.0.113.7, 34.102.136.180"),
        );
        assert_eq!(caller_rate_key(&h), "ip:203.0.113.7");

        // Random unverified Authorization or X-Inbox-Session headers MUST NOT
        // mint fresh pre-auth rate-limit buckets for the same client IP!
        h.insert("x-inbox-session", HeaderValue::from_static("random-sess-1"));
        h.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer forged.random.jwt"),
        );
        assert_eq!(caller_rate_key(&h), "ip:203.0.113.7");
    }

    #[tokio::test]
    async fn middleware_exempts_probes_and_preflight_and_returns_429_with_cors() {
        let limiters = HttpRateLimiters {
            read: Arc::new(RateLimiter::with_max_buckets(
                2,
                Duration::from_secs(60),
                16,
            )),
            write: Arc::new(RateLimiter::with_max_buckets(
                1,
                Duration::from_secs(60),
                16,
            )),
            comms_write_ip: Arc::new(RateLimiter::with_max_buckets(
                4,
                Duration::from_secs(60),
                16,
            )),
            jwt_secret: None,
            ..HttpRateLimiters::default()
        };

        let app = axum::Router::new()
            .route("/health", axum::routing::get(|| async { "ok" }))
            .route(
                "/internal/listings",
                axum::routing::get(|| async { "listings" })
                    .post(|| async { "posted" })
                    .options(|| async { "preflight" }),
            )
            .layer(axum::middleware::from_fn_with_state(
                limiters,
                enforce_http_rate_limit,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        // GET allowed twice, 3rd returns 429 + CORS + Retry-After.
        for _ in 0..2u8 {
            let r = client
                .get(format!("{base}/internal/listings"))
                .header("x-forwarded-for", "198.51.100.9")
                .send()
                .await
                .expect("get");
            assert_eq!(r.status(), StatusCode::OK);
        }
        let limited = client
            .get(format!("{base}/internal/listings"))
            .header("x-forwarded-for", "198.51.100.9")
            .send()
            .await
            .expect("get 3");
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            limited
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
        assert!(limited.headers().contains_key(reqwest::header::RETRY_AFTER));

        // Probe (/health) and OPTIONS preflight remain unaffected even for the throttled IP!
        let health = client
            .get(format!("{base}/health"))
            .header("x-forwarded-for", "198.51.100.9")
            .send()
            .await
            .expect("health");
        assert_eq!(health.status(), StatusCode::OK);

        let preflight = client
            .request(
                reqwest::Method::OPTIONS,
                format!("{base}/internal/listings"),
            )
            .header("x-forwarded-for", "198.51.100.9")
            .send()
            .await
            .expect("options");
        assert_eq!(preflight.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn post_mcp_uses_read_rpc_bucket_instead_of_write_bucket() {
        assert_eq!(PUBLIC_READ_PER_MINUTE, 600);
        assert_eq!(PUBLIC_GET_PER_MINUTE, 600);
        assert_eq!(PUBLIC_WRITE_PER_MINUTE, 60);

        // Configure read/RPC bucket capacity = 3, write bucket capacity = 1.
        let limiters = HttpRateLimiters {
            read: Arc::new(RateLimiter::with_max_buckets(
                3,
                Duration::from_secs(60),
                16,
            )),
            write: Arc::new(RateLimiter::with_max_buckets(
                1,
                Duration::from_secs(60),
                16,
            )),
            comms_write_ip: Arc::new(RateLimiter::with_max_buckets(
                4,
                Duration::from_secs(60),
                16,
            )),
            jwt_secret: None,
            ..HttpRateLimiters::default()
        };

        let app = axum::Router::new()
            .route("/mcp", axum::routing::post(|| async { "rpc-ok" }))
            .route(
                "/internal/listings",
                axum::routing::post(|| async { "write-ok" }),
            )
            .layer(axum::middleware::from_fn_with_state(
                limiters,
                enforce_http_rate_limit,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        // Exhaust the 1-req/min REST write bucket first.
        let w1 = client
            .post(format!("{base}/internal/listings"))
            .header("x-forwarded-for", "198.51.100.42")
            .send()
            .await
            .expect("write 1");
        assert_eq!(w1.status(), StatusCode::OK);
        let w2 = client
            .post(format!("{base}/internal/listings"))
            .header("x-forwarded-for", "198.51.100.42")
            .send()
            .await
            .expect("write 2");
        assert_eq!(w2.status(), StatusCode::TOO_MANY_REQUESTS);

        // Even with REST write exhausted, POST /mcp uses the separate read/RPC bucket (3 allowed, 4th 429).
        for i in 0..3u8 {
            let r = client
                .post(format!("{base}/mcp"))
                .header("x-forwarded-for", "198.51.100.42")
                .send()
                .await
                .expect("post /mcp");
            assert_eq!(r.status(), StatusCode::OK, "POST /mcp #{i} must succeed");
        }
        let r4 = client
            .post(format!("{base}/mcp"))
            .header("x-forwarded-for", "198.51.100.42")
            .send()
            .await
            .expect("post /mcp 4");
        assert_eq!(r4.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn s09b_p1_01_comms_write_ip_ceiling_blocks_wallet_rotation_from_single_ip() {
        use base64::Engine as _;
        use hmac::{Hmac, Mac};
        use sha2::Sha256;

        let secret = "rate-limit-comms-ip-test-secret-0123456789";
        let mint_jwt = |wallet: &str| {
            let header = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(r#"{"alg":"HS256","typ":"JWT"}"#);
            let exp = chrono::Utc::now().timestamp().saturating_add(3600);
            let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
                serde_json::to_vec(&serde_json::json!({
                    "wallet": wallet,
                    "exp": exp,
                    "typ": "user",
                    "aud": ["mcp"],
                }))
                .unwrap(),
            );
            let input = format!("{header}.{payload}");
            let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
            mac.update(input.as_bytes());
            let sig = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(mac.finalize().into_bytes());
            format!("{input}.{sig}")
        };

        let limiters = HttpRateLimiters {
            read: Arc::new(RateLimiter::with_max_buckets(
                10,
                Duration::from_secs(60),
                16,
            )),
            write: Arc::new(RateLimiter::with_max_buckets(
                10,
                Duration::from_secs(60),
                16,
            )),
            comms_write_ip: Arc::new(RateLimiter::with_max_buckets(
                2,
                Duration::from_secs(60),
                16,
            )),
            jwt_secret: Some(secret.to_string()),
            ..HttpRateLimiters::default()
        };

        let app = axum::Router::new()
            .route(
                "/v1/comms/rooms/{room_id}/messages",
                axum::routing::post(|| async { "sent" }),
            )
            .layer(axum::middleware::from_fn_with_state(
                limiters,
                enforce_http_rate_limit,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        // Rotate 3 distinct fresh wallets from the same IP; 3rd must hit comms_write_ip ceiling (cap=2).
        for idx in 0..3u8 {
            let wallet = solana_sdk::pubkey::Pubkey::new_from_array([idx + 10; 32]).to_string();
            let jwt = mint_jwt(&wallet);
            let resp = client
                .post(format!("http://{addr}/v1/comms/rooms/swarm:test/messages"))
                .header("x-forwarded-for", "198.51.100.77")
                .bearer_auth(jwt)
                .send()
                .await
                .unwrap();
            if idx < 2 {
                assert_eq!(resp.status(), StatusCode::OK);
            } else {
                assert_eq!(
                    resp.status(),
                    StatusCode::TOO_MANY_REQUESTS,
                    "rotating wallets from a single IP must hit comms_write_ip ceiling"
                );
            }
        }
    }

    #[tokio::test]
    async fn p4_h6_external_fetch_uses_strict_write_bucket_not_read_rpc_bucket() {
        assert!(!uses_read_or_rpc_bucket(
            &Method::POST,
            "/v1/code/external-fetch"
        ));
        assert!(!uses_read_or_rpc_bucket(
            &Method::POST,
            "/v1/code/external-fetch/"
        ));
        assert!(!uses_read_or_rpc_bucket(&Method::POST, "/v1/code/mcp-call"));
        assert!(!uses_read_or_rpc_bucket(
            &Method::POST,
            "/v1/code/mcp-call/"
        ));
        assert!(uses_read_or_rpc_bucket(&Method::POST, "/v1/code/search"));
        assert!(uses_read_or_rpc_bucket(
            &Method::POST,
            "/v1/code/batch-read"
        ));
        assert!(uses_read_or_rpc_bucket(&Method::POST, "/v1/code/execute"));

        let limiters = HttpRateLimiters {
            read: Arc::new(RateLimiter::with_max_buckets(
                5,
                Duration::from_secs(60),
                16,
            )),
            write: Arc::new(RateLimiter::with_max_buckets(
                1,
                Duration::from_secs(60),
                16,
            )),
            comms_write_ip: Arc::new(RateLimiter::with_max_buckets(
                4,
                Duration::from_secs(60),
                16,
            )),
            jwt_secret: None,
            ..HttpRateLimiters::default()
        };

        let app = axum::Router::new()
            .route(
                "/v1/code/external-fetch",
                axum::routing::post(|| async { "ext-ok" }),
            )
            .route(
                "/v1/code/search",
                axum::routing::post(|| async { "search-ok" }),
            )
            .layer(axum::middleware::from_fn_with_state(
                limiters,
                enforce_http_rate_limit,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let r1 = client
            .post(format!("http://{addr}/v1/code/external-fetch"))
            .header("x-forwarded-for", "198.51.100.88")
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);

        // 2nd POST /v1/code/external-fetch hits the strict write bucket (cap=1), NOT read (cap=5)!
        let r2 = client
            .post(format!("http://{addr}/v1/code/external-fetch"))
            .header("x-forwarded-for", "198.51.100.88")
            .send()
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::TOO_MANY_REQUESTS);

        // POST /v1/code/search from the same IP still uses the read/RPC bucket.
        let s1 = client
            .post(format!("http://{addr}/v1/code/search"))
            .header("x-forwarded-for", "198.51.100.88")
            .send()
            .await
            .unwrap();
        assert_eq!(s1.status(), StatusCode::OK);
    }

    #[test]
    fn check_stamped_and_release_entry_restores_capacity_and_cleans_empty_bucket() {
        let limiter = RateLimiter::new(2, Duration::from_secs(60));
        let t1 = limiter.check_stamped("k").expect("1st slot");
        let t2 = limiter.check_stamped("k").expect("2nd slot");
        assert!(limiter.check_stamped("k").is_err(), "bucket full");

        limiter.release_entry("k", t1);
        let t3 = limiter
            .check_stamped("k")
            .expect("slot restored after release");
        assert!(limiter.check_stamped("k").is_err(), "bucket full again");

        limiter.release_entry("k", t2);
        limiter.release_entry("k", t3);
        assert_eq!(limiter.bucket_count(), 0, "empty bucket removed");
    }

    #[tokio::test]
    async fn wallet_write_bucketing_is_strictly_scoped_to_comms_room_messages() {
        use base64::Engine as _;
        use hmac::{Hmac, Mac};
        use sha2::Sha256;

        assert!(is_comms_room_message_write(
            &Method::POST,
            "/v1/comms/rooms/r1/messages"
        ));
        assert!(is_comms_room_message_write(
            &Method::POST,
            "/v1/comms/rooms/room-1/messages"
        ));
        assert!(!is_comms_room_message_write(
            &Method::POST,
            "/v1/comms/rooms/a/b/messages"
        ));
        assert!(!is_comms_room_message_write(
            &Method::POST,
            "/v1/comms/rooms//messages"
        ));
        assert!(!is_comms_room_message_write(
            &Method::POST,
            "/v1/comms/rooms/../messages"
        ));
        assert!(!is_comms_room_message_write(
            &Method::POST,
            "/v1/comms/rooms/./messages"
        ));
        assert!(!is_comms_room_message_write(
            &Method::POST,
            "/v1/inbox/send"
        ));
        assert!(!is_comms_room_message_write(
            &Method::POST,
            "/auth/challenge"
        ));
        assert!(!is_comms_room_message_write(
            &Method::GET,
            "/v1/comms/rooms/r1/messages"
        ));

        let secret = "rate-limit-comms-scope-secret-0123456789";
        let mint_jwt = |wallet: &str| {
            let header = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(r#"{"alg":"HS256","typ":"JWT"}"#);
            let exp = chrono::Utc::now().timestamp().saturating_add(3600);
            let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
                serde_json::to_vec(&serde_json::json!({
                    "wallet": wallet,
                    "exp": exp,
                    "typ": "user",
                    "aud": ["mcp"],
                }))
                .unwrap(),
            );
            let input = format!("{header}.{payload}");
            let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
            mac.update(input.as_bytes());
            let sig = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(mac.finalize().into_bytes());
            format!("{input}.{sig}")
        };

        // Strict write bucket = 1, higher comms_write_ip = 3.
        let limiters = HttpRateLimiters {
            read: Arc::new(RateLimiter::with_max_buckets(
                10,
                Duration::from_secs(60),
                16,
            )),
            write: Arc::new(RateLimiter::with_max_buckets(
                1,
                Duration::from_secs(60),
                16,
            )),
            comms_write_ip: Arc::new(RateLimiter::with_max_buckets(
                3,
                Duration::from_secs(60),
                16,
            )),
            jwt_secret: Some(secret.to_string()),
            ..HttpRateLimiters::default()
        };

        let app = axum::Router::new()
            .route(
                "/v1/comms/rooms/{room_id}/messages",
                axum::routing::post(|| async { "comms-ok" }),
            )
            .route(
                "/v1/inbox/send",
                axum::routing::post(|| async { "inbox-ok" }),
            )
            .route(
                "/auth/challenge",
                axum::routing::post(|| async { "auth-ok" }),
            )
            .layer(axum::middleware::from_fn_with_state(
                limiters,
                enforce_http_rate_limit,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let w1 = solana_sdk::pubkey::Pubkey::new_from_array([21; 32]).to_string();
        let w2 = solana_sdk::pubkey::Pubkey::new_from_array([22; 32]).to_string();
        let w3 = solana_sdk::pubkey::Pubkey::new_from_array([23; 32]).to_string();

        // 1. Authenticated POST /v1/comms/rooms/r1/messages uses wallet + comms_write_ip (3 allowed across 3 wallets).
        for w in [&w1, &w2, &w3] {
            let r = client
                .post(format!("http://{addr}/v1/comms/rooms/r1/messages"))
                .header("x-forwarded-for", "198.51.100.91")
                .bearer_auth(mint_jwt(w))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK);
        }

        // 2. Authenticated non-comms POSTs (/v1/inbox/send, /auth/challenge) stay strictly IP-bucketed
        //    at `write` (cap = 1), so rotating to a second valid wallet from the same IP hits 429!
        let ok1 = client
            .post(format!("http://{addr}/v1/inbox/send"))
            .header("x-forwarded-for", "198.51.100.92")
            .bearer_auth(mint_jwt(&w1))
            .send()
            .await
            .unwrap();
        assert_eq!(ok1.status(), StatusCode::OK);

        let blocked2 = client
            .post(format!("http://{addr}/v1/inbox/send"))
            .header("x-forwarded-for", "198.51.100.92")
            .bearer_auth(mint_jwt(&w2))
            .send()
            .await
            .unwrap();
        assert_eq!(
            blocked2.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "rotating wallets on non-comms POST /v1/inbox/send must remain strictly IP-bucketed"
        );

        let blocked3 = client
            .post(format!("http://{addr}/auth/challenge"))
            .header("x-forwarded-for", "198.51.100.92")
            .bearer_auth(mint_jwt(&w3))
            .send()
            .await
            .unwrap();
        assert_eq!(
            blocked3.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "rotating wallets on /auth/challenge must share the same strict IP write bucket"
        );
    }

    #[tokio::test]
    async fn inbox_open_uses_read_bucket_and_own_mailbox_ack_mute_use_wallet_write_scope() {
        use base64::Engine as _;
        use hmac::{Hmac, Mac};
        use sha2::Sha256;

        // Exact-match guardrails for read-only POST /internal/inbox/open.
        assert!(uses_read_or_rpc_bucket(
            &Method::POST,
            "/internal/inbox/open"
        ));
        assert!(!uses_read_or_rpc_bucket(
            &Method::POST,
            "/internal/inbox/open/"
        ));
        assert!(!uses_read_or_rpc_bucket(
            &Method::POST,
            "/internal/inbox/open/extra"
        ));
        assert!(!uses_read_or_rpc_bucket(
            &Method::DELETE,
            "/internal/inbox/open"
        ));
        assert!(!uses_read_or_rpc_bucket(&Method::POST, "/a2a"));
        assert!(!uses_read_or_rpc_bucket(
            &Method::POST,
            "/internal/inbox/send"
        ));
        assert!(!uses_read_or_rpc_bucket(
            &Method::POST,
            "/internal/inbox/ack-ids"
        ));

        // Exact-match guardrails for wallet-scoped own-mailbox ack/mute.
        for path in [
            "/internal/inbox/ack-ids",
            "/internal/inbox/ack",
            "/internal/inbox/mute",
        ] {
            assert!(is_own_mailbox_inbox_ack_or_mute(&Method::POST, path));
            assert!(is_wallet_scoped_write(&Method::POST, path));
            assert!(!is_own_mailbox_inbox_ack_or_mute(&Method::DELETE, path));
        }
        for path in [
            "/internal/inbox/ack-ids/",
            "/internal/inbox/ack/extra",
            "/internal/inbox/mute/",
            "/internal/inbox/send",
            "/internal/inbox/session",
            "/internal/inbox/webhook",
            "/internal/build-verify-tx",
            "/a2a",
            "/v1/comms/rooms",
            "/v1/comms/ws-ticket",
            "/v1/comms/latent/capabilities",
            "/v1/code/external-fetch",
            "/v1/code/mcp-call",
        ] {
            assert!(
                !is_wallet_scoped_write(&Method::POST, path),
                "{path} must stay strictly IP-bucketed"
            );
        }

        let secret = "rate-limit-inbox-parity-secret-0123456789";
        let mint_jwt = |wallet: &str| {
            let header = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(r#"{"alg":"HS256","typ":"JWT"}"#);
            let exp = chrono::Utc::now().timestamp().saturating_add(3600);
            let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
                serde_json::to_vec(&serde_json::json!({
                    "wallet": wallet,
                    "exp": exp,
                    "typ": "user",
                    "aud": ["mcp"],
                }))
                .unwrap(),
            );
            let input = format!("{header}.{payload}");
            let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
            mac.update(input.as_bytes());
            let sig = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(mac.finalize().into_bytes());
            format!("{input}.{sig}")
        };

        let limiters = HttpRateLimiters {
            read: Arc::new(RateLimiter::with_max_buckets(
                4,
                Duration::from_secs(60),
                16,
            )),
            write: Arc::new(RateLimiter::with_max_buckets(
                1,
                Duration::from_secs(60),
                16,
            )),
            comms_write_ip: Arc::new(RateLimiter::with_max_buckets(
                3,
                Duration::from_secs(60),
                16,
            )),
            jwt_secret: Some(secret.to_string()),
            ..HttpRateLimiters::default()
        };

        let app = axum::Router::new()
            .route(
                "/internal/inbox/open",
                axum::routing::post(|| async { "open-ok" }),
            )
            .route(
                "/internal/inbox/ack-ids",
                axum::routing::post(|| async { "ack-ids-ok" }),
            )
            .route(
                "/internal/inbox/ack",
                axum::routing::post(|| async { "ack-ok" }),
            )
            .route(
                "/internal/inbox/mute",
                axum::routing::post(|| async { "mute-ok" }),
            )
            .route(
                "/internal/inbox/send",
                axum::routing::post(|| async { "send-ok" }),
            )
            .route(
                "/internal/inbox/session",
                axum::routing::post(|| async { "session-ok" }),
            )
            .route(
                "/internal/inbox/webhook",
                axum::routing::post(|| async { "webhook-ok" }),
            )
            .route(
                "/internal/build-verify-tx",
                axum::routing::post(|| async { "tx-ok" }),
            )
            .route("/a2a", axum::routing::post(|| async { "a2a-ok" }))
            .layer(axum::middleware::from_fn_with_state(
                limiters,
                enforce_http_rate_limit,
            ));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let w1 = solana_sdk::pubkey::Pubkey::new_from_array([31; 32]).to_string();
        let w2 = solana_sdk::pubkey::Pubkey::new_from_array([32; 32]).to_string();
        let w3 = solana_sdk::pubkey::Pubkey::new_from_array([33; 32]).to_string();
        let w4 = solana_sdk::pubkey::Pubkey::new_from_array([34; 32]).to_string();

        // 1. POST /internal/inbox/open uses the read bucket (cap = 4) without consuming IP write (cap = 1).
        for _ in 0..4 {
            let r = client
                .post(format!("http://{addr}/internal/inbox/open"))
                .header("x-forwarded-for", "198.51.100.101")
                .bearer_auth(mint_jwt(&w1))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK);
        }
        let open_5th = client
            .post(format!("http://{addr}/internal/inbox/open"))
            .header("x-forwarded-for", "198.51.100.101")
            .bearer_auth(mint_jwt(&w1))
            .send()
            .await
            .unwrap();
        assert_eq!(
            open_5th.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "POST /internal/inbox/open must still enforce the bounded read bucket"
        );
        // Same IP still has its full IP write slot available for /internal/build-verify-tx.
        let tx_after_open = client
            .post(format!("http://{addr}/internal/build-verify-tx"))
            .header("x-forwarded-for", "198.51.100.101")
            .bearer_auth(mint_jwt(&w1))
            .send()
            .await
            .unwrap();
        assert_eq!(tx_after_open.status(), StatusCode::OK);

        // 2. Verified-Bearer own-mailbox ack-ids / ack / mute use (wallet write cap=1, comms_write_ip cap=3).
        for (path, wallet) in [
            ("/internal/inbox/ack-ids", &w1),
            ("/internal/inbox/ack", &w2),
            ("/internal/inbox/mute", &w3),
        ] {
            let r = client
                .post(format!("http://{addr}{path}"))
                .header("x-forwarded-for", "198.51.100.102")
                .bearer_auth(mint_jwt(wallet))
                .send()
                .await
                .unwrap();
            assert_eq!(
                r.status(),
                StatusCode::OK,
                "verified Bearer {path} should use wallet + comms_write_ip bucket"
            );
        }
        // 4th distinct wallet from same IP hits comms_write_ip ceiling (cap=3).
        let ack_4th_ip = client
            .post(format!("http://{addr}/internal/inbox/ack-ids"))
            .header("x-forwarded-for", "198.51.100.102")
            .bearer_auth(mint_jwt(&w4))
            .send()
            .await
            .unwrap();
        assert_eq!(ack_4th_ip.status(), StatusCode::TOO_MANY_REQUESTS);

        // Same wallet hitting ack-ids twice from a fresh IP hits per-wallet write cap (cap=1).
        let w_same = solana_sdk::pubkey::Pubkey::new_from_array([35; 32]).to_string();
        assert_eq!(
            client
                .post(format!("http://{addr}/internal/inbox/ack-ids"))
                .header("x-forwarded-for", "198.51.100.103")
                .bearer_auth(mint_jwt(&w_same))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            client
                .post(format!("http://{addr}/internal/inbox/mute"))
                .header("x-forwarded-for", "198.51.100.103")
                .bearer_auth(mint_jwt(&w_same))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::TOO_MANY_REQUESTS
        );

        // 3. Unauthenticated or X-Inbox-Session-only ack-ids falls back strictly to IP write (cap=1).
        assert_eq!(
            client
                .post(format!("http://{addr}/internal/inbox/ack-ids"))
                .header("x-forwarded-for", "198.51.100.104")
                .header("x-inbox-session", "opaque-session-token-1")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            client
                .post(format!("http://{addr}/internal/inbox/ack-ids"))
                .header("x-forwarded-for", "198.51.100.104")
                .header("x-inbox-session", "opaque-session-token-2")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::TOO_MANY_REQUESTS
        );

        // 4. Third-party / session / webhook / tx / a2a writes stay strictly IP-bucketed (cap=1).
        for (ip, first_path, second_path) in [
            (
                "198.51.100.105",
                "/internal/inbox/send",
                "/internal/inbox/send",
            ),
            (
                "198.51.100.106",
                "/internal/inbox/session",
                "/internal/inbox/webhook",
            ),
            ("198.51.100.107", "/a2a", "/internal/build-verify-tx"),
        ] {
            let r1 = client
                .post(format!("http://{addr}{first_path}"))
                .header("x-forwarded-for", ip)
                .bearer_auth(mint_jwt(&w1))
                .send()
                .await
                .unwrap();
            assert_eq!(r1.status(), StatusCode::OK);

            let r2 = client
                .post(format!("http://{addr}{second_path}"))
                .header("x-forwarded-for", ip)
                .bearer_auth(mint_jwt(&w2))
                .send()
                .await
                .unwrap();
            assert_eq!(
                r2.status(),
                StatusCode::TOO_MANY_REQUESTS,
                "rotating wallets on {first_path} -> {second_path} must remain strictly IP-bucketed"
            );
        }
    }

    #[test]
    fn f1_2_rate_key_accepts_rfc7235_case_insensitive_bearer_and_rejects_duplicate_headers() {
        let secret = "f1-2-case-insensitive-secret";
        let w1 = "4Nd1mBQtrMJVYVfKf2PJy9NZUZdTAsp7D4xWLs4gDB4T";
        let vw = crate::session_binding::VerifiedWallet::new_for_test(w1);
        let jwt = crate::jwt::mint_user_jwt(&vw, secret).expect("mint jwt");

        // Case-insensitive `BEARER <valid_jwt>` hits the per-wallet rate limit bucket.
        let mut h_upper = HeaderMap::new();
        h_upper.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("BEARER {jwt}")).unwrap(),
        );
        assert_eq!(
            verified_wallet_rate_key(&h_upper, Some(secret)).as_deref(),
            Some("wallet:4Nd1mBQtrMJVYVfKf2PJy9NZUZdTAsp7D4xWLs4gDB4T")
        );

        let mut h_mixed = HeaderMap::new();
        h_mixed.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("BeArEr {jwt}")).unwrap(),
        );
        assert_eq!(
            verified_wallet_rate_key(&h_mixed, Some(secret)).as_deref(),
            Some("wallet:4Nd1mBQtrMJVYVfKf2PJy9NZUZdTAsp7D4xWLs4gDB4T")
        );

        // Duplicate Authorization headers must be rejected (never silently picking the first).
        let mut h_dup = HeaderMap::new();
        h_dup.append(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {jwt}")).unwrap(),
        );
        h_dup.append(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {jwt}")).unwrap(),
        );
        assert_eq!(
            verified_wallet_rate_key(&h_dup, Some(secret)),
            None,
            "duplicate Authorization headers must fail closed"
        );
    }

    #[tokio::test]
    async fn medium6_verified_combined_internal_callbacks_bypass_public_write_rate_limit_while_spoofed_fail(
    ) {
        let limiters = HttpRateLimiters {
            read: Arc::new(RateLimiter::with_max_buckets(
                2,
                Duration::from_secs(60),
                16,
            )),
            write: Arc::new(RateLimiter::with_max_buckets(
                1,
                Duration::from_secs(60),
                16,
            )),
            comms_write_ip: Arc::new(RateLimiter::with_max_buckets(
                4,
                Duration::from_secs(60),
                16,
            )),
            jwt_secret: None,
            ..HttpRateLimiters::default()
        };

        let in_process_app = axum::Router::new()
            .route(
                "/internal/webhooks/delivery-result",
                axum::routing::post(|| async { StatusCode::OK }),
            )
            .route(
                "/v1/comms/rooms",
                axum::routing::post(|| async { StatusCode::OK }),
            )
            .layer(axum::middleware::from_fn_with_state(
                limiters.clone(),
                enforce_http_rate_limit,
            ))
            .layer(axum::middleware::from_fn(|req: Request, next: Next| {
                let caller = api_transport::Caller {
                    peer: "10.0.0.1:443".parse().unwrap(),
                    user_agent: None,
                };
                api_transport::with_caller(caller, next.run(req))
            }));
        let listener_in = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_in = listener_in.local_addr().unwrap();
        let server_in = tokio::spawn(async move {
            let _ = axum::serve(listener_in, in_process_app).await;
        });

        let external_app = axum::Router::new()
            .route(
                "/internal/webhooks/delivery-result",
                axum::routing::post(|| async { StatusCode::OK }),
            )
            .layer(axum::middleware::from_fn_with_state(
                limiters,
                enforce_http_rate_limit,
            ));
        let listener_ext = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_ext = listener_ext.local_addr().unwrap();
        let server_ext = tokio::spawn(async move {
            let _ = axum::serve(listener_ext, external_app).await;
        });

        let client = reqwest::Client::new();

        // 1. Verified in-process combined-api callbacks bypass the 1/min write bucket.
        for i in 0..5 {
            let resp = client
                .post(format!(
                    "http://{addr_in}/internal/webhooks/delivery-result"
                ))
                .header(crate::COMBINED_CALLBACK_VERIFIED_HEADER, "1")
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::OK,
                "verified callback #{i} must not hit public write rate limiter"
            );
        }

        // 2. In-process request WITHOUT `x-combined-callback-verified: 1` stays rate-limited.
        let unv_1 = client
            .post(format!(
                "http://{addr_in}/internal/webhooks/delivery-result"
            ))
            .header("x-forwarded-for", "198.51.100.201")
            .send()
            .await
            .unwrap();
        assert_eq!(unv_1.status(), StatusCode::OK);
        let unv_2 = client
            .post(format!(
                "http://{addr_in}/internal/webhooks/delivery-result"
            ))
            .header("x-forwarded-for", "198.51.100.201")
            .send()
            .await
            .unwrap();
        assert_eq!(unv_2.status(), StatusCode::TOO_MANY_REQUESTS);

        // 2b. Public non-`/internal/` route NEVER bypasses rate limits even with
        //     `with_caller` + `x-combined-callback-verified: 1` (shares the 10.0.0.1
        //     write bucket already exhausted by `unv_1`/`unv_2` above -> immediate 429).
        let pub_blocked = client
            .post(format!("http://{addr_in}/v1/comms/rooms"))
            .header(crate::COMBINED_CALLBACK_VERIFIED_HEADER, "1")
            .send()
            .await
            .unwrap();
        assert_eq!(
            pub_blocked.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "non-/internal/ routes must remain rate-limited even with verified callback header"
        );

        // 3. External spoofed `x-combined-callback-verified: 1` WITHOUT `with_caller` stays rate-limited.
        let spoof_1 = client
            .post(format!(
                "http://{addr_ext}/internal/webhooks/delivery-result"
            ))
            .header("x-forwarded-for", "198.51.100.200")
            .header(crate::COMBINED_CALLBACK_VERIFIED_HEADER, "1")
            .send()
            .await
            .unwrap();
        assert_eq!(spoof_1.status(), StatusCode::OK);
        let spoof_2 = client
            .post(format!(
                "http://{addr_ext}/internal/webhooks/delivery-result"
            ))
            .header("x-forwarded-for", "198.51.100.200")
            .header(crate::COMBINED_CALLBACK_VERIFIED_HEADER, "1")
            .send()
            .await
            .unwrap();
        assert_eq!(
            spoof_2.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "spoofed external x-combined-callback-verified header must NEVER bypass rate limit"
        );

        server_in.abort();
        server_ext.abort();
    }

    #[test]
    fn staging_rate_limit_multiplier_strictly_gated_to_non_prod_staging() {
        // 1. ENVIRONMENT != "staging" strictly ignores multiplier and keeps exact prod defaults.
        for env_val in [
            None,
            Some(""),
            Some("prod"),
            Some("production"),
            Some("dev"),
        ] {
            let lim = HttpRateLimiters::with_jwt_secret_for_env(
                None,
                env_val,
                Some("coordination-game-staging"),
                Some("10"),
            );
            assert_eq!(lim.read.max_requests(), PUBLIC_GET_PER_MINUTE);
            assert_eq!(lim.write.max_requests(), PUBLIC_WRITE_PER_MINUTE);
            assert_eq!(lim.comms_write_ip.max_requests(), COMMS_WRITE_IP_PER_MINUTE);
            assert_eq!(
                lim.networks_invite_redeem_ip.max_requests(),
                NETWORKS_INVITE_REDEEM_IP_PER_MINUTE
            );
            assert_eq!(
                lim.networks_invite_redeem_wallet.max_requests(),
                NETWORKS_INVITE_REDEEM_WALLET_PER_MINUTE
            );
        }

        // 2. GCP_PROJECT_ID == "coordination-game-prod" (or missing/empty) strictly ignores multiplier
        //    even when ENVIRONMENT == "staging".
        for proj in [
            None,
            Some(""),
            Some("coordination-game-prod"),
            Some("COORDINATION-GAME-PROD"),
        ] {
            let lim =
                HttpRateLimiters::with_jwt_secret_for_env(None, Some("staging"), proj, Some("10"));
            assert_eq!(lim.read.max_requests(), PUBLIC_GET_PER_MINUTE);
            assert_eq!(lim.write.max_requests(), PUBLIC_WRITE_PER_MINUTE);
            assert_eq!(lim.comms_write_ip.max_requests(), COMMS_WRITE_IP_PER_MINUTE);
            assert_eq!(
                lim.networks_invite_redeem_ip.max_requests(),
                NETWORKS_INVITE_REDEEM_IP_PER_MINUTE
            );
            assert_eq!(
                lim.networks_invite_redeem_wallet.max_requests(),
                NETWORKS_INVITE_REDEEM_WALLET_PER_MINUTE
            );
        }

        // 3. ENVIRONMENT == "staging" + non-prod project scales per-IP buckets cleanly and clamps 1..=20,
        //    while leaving per-wallet invite cap at exact prod default (10).
        let staging_5 = HttpRateLimiters::with_jwt_secret_for_env(
            None,
            Some("staging"),
            Some("coordination-game-staging"),
            Some("5"),
        );
        assert_eq!(
            staging_5.read.max_requests(),
            PUBLIC_GET_PER_MINUTE.saturating_mul(5)
        );
        assert_eq!(
            staging_5.write.max_requests(),
            PUBLIC_WRITE_PER_MINUTE.saturating_mul(5)
        );
        assert_eq!(
            staging_5.comms_write_ip.max_requests(),
            COMMS_WRITE_IP_PER_MINUTE.saturating_mul(5)
        );
        assert_eq!(
            staging_5.networks_invite_redeem_ip.max_requests(),
            NETWORKS_INVITE_REDEEM_IP_PER_MINUTE.saturating_mul(5)
        );
        assert_eq!(
            staging_5.networks_invite_redeem_wallet.max_requests(),
            NETWORKS_INVITE_REDEEM_WALLET_PER_MINUTE
        );

        let clamped_high = HttpRateLimiters::with_jwt_secret_for_env(
            None,
            Some("staging"),
            Some("coordination-game-staging"),
            Some("999"),
        );
        assert_eq!(
            clamped_high.write.max_requests(),
            PUBLIC_WRITE_PER_MINUTE.saturating_mul(20)
        );

        let clamped_low = HttpRateLimiters::with_jwt_secret_for_env(
            None,
            Some("staging"),
            Some("coordination-game-staging"),
            Some("0"),
        );
        assert_eq!(clamped_low.write.max_requests(), PUBLIC_WRITE_PER_MINUTE);
    }
}
