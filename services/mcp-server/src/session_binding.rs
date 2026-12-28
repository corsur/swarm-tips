//! Firestore-backed `Mcp-Session-Id → wallet` binding table.
//!
//! ## Why
//!
//! The streamable HTTP MCP protocol gives every client a session ID via the
//! `Mcp-Session-Id` response header on initialize, echoed back on every
//! tool call. Persisting `session_id → wallet` to Firestore (instead of an
//! in-memory HashMap) lets a new pod recover the binding after a
//! Kubernetes rolling restart, and removes any need for an "any wallet"
//! fallback that would leak wallets across sessions sharing a pod.
//!
//! On `register_wallet` the server writes `{ session_id → wallet }`. On
//! every later tool call, `resolve_wallet` checks Firestore first (cheap
//! O(1) doc fetch); on a hit it re-hydrates `GameSessionManager` from the
//! existing per-wallet game session doc.
//!
//! ## What this does NOT do
//!
//! - Does not move rmcp's `WorkerTransport` (the per-session SSE stream
//!   state) across pods. An in-flight SSE stream still dies on pod restart.
//!   That's fine — agents retry with the same session ID, and every tool
//!   call is request-response, not stream-based, so retries are clean.
//! - Does not handle the very-first restart where the binding hasn't been
//!   written yet. Agents must call `game_register_wallet` once after a
//!   restart to seed the binding. One extra tool call, then everything
//!   downstream survives subsequent restarts.

use anyhow::Result;
use firestore::FirestoreDb;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const MCP_HTTP_SESSIONS_COLLECTION: &str = "mcp_http_sessions";
const INBOX_HTTP_SESSIONS_COLLECTION: &str = "inbox_http_sessions";

/// Hard absolute session lifetime: 30 days (`30 * 86_400` s) from `verified_at`
/// (falling back to `created_at` for legacy docs). JWT refreshes NEVER reset this.
pub const SESSION_ABSOLUTE_TTL_SECS: i64 = 2_592_000;
/// Idle session timeout: 7 days (`7 * 86_400` s) from `last_seen_at` (falling back
/// to `verified_at` / `created_at` if unset).
pub const SESSION_IDLE_TTL_SECS: i64 = 604_800;
/// Minimum elapsed seconds before `resolve_verified` writes a throttled `last_seen_at`
/// heartbeat back to Firestore so active users stay within the 7-day idle window
/// without extra writes on every request.
const SESSION_TOUCH_INTERVAL_SECS: i64 = 3_600;

/// Redact a bearer session identifier (`Mcp-Session-Id` or `X-Inbox-Session`)
/// for structured Cloud Logging so Logs Viewer access can never hijack live sessions.
///
/// Preserves empty strings and the synthetic `"bearer"` label, passes already-redacted
/// `"sid_<12hex>"` fingerprints through idempotently, and hashes everything else to
/// `"sid_<12hex>"` (`SHA-256` prefix).
pub fn redact_session_id_for_log(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed == "bearer" {
        return "bearer".to_string();
    }
    if let Some(hex_part) = trimmed.strip_prefix("sid_") {
        if hex_part.len() == 12 && hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return trimmed.to_string();
        }
    }
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(trimmed.as_bytes());
    let mut out = String::with_capacity(16);
    out.push_str("sid_");
    for b in digest.iter().take(6) {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Strict Firestore document-ID validation for `Mcp-Session-Id` / `X-Inbox-Session`
/// (`F4-6`). Accepts `1..=160` ASCII chars in `[A-Za-z0-9._-]` while rejecting
/// empty values, `/`, `..`, and leading/trailing `.` so untrusted headers can
/// never traverse Firestore document paths.
pub fn is_valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= 160
        && !session_id.contains("..")
        && !session_id.starts_with('.')
        && !session_id.ends_with('.')
        && session_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn session_expires_at(anchor: &firestore::FirestoreTimestamp) -> firestore::FirestoreTimestamp {
    let exp = anchor
        .0
        .checked_add_signed(chrono::Duration::seconds(SESSION_ABSOLUTE_TTL_SECS))
        .unwrap_or(anchor.0);
    firestore::FirestoreTimestamp(exp)
}

/// Returns `true` if `doc` has exceeded either its 30-day absolute TTL (anchored at
/// `verified_at`, falling back to `created_at` for legacy Firestore docs) or its
/// 7-day idle TTL (anchored at `last_seen_at`, falling back to `verified_at`/`created_at`).
pub fn is_session_expired_at(doc: &McpHttpSessionDoc, now_secs: i64) -> bool {
    if let Some(ref exp) = doc.expires_at {
        if now_secs >= exp.0.timestamp() {
            return true;
        }
    }
    let abs_anchor = doc
        .verified_at
        .as_ref()
        .map_or(doc.created_at.0.timestamp(), |t| t.0.timestamp());
    if now_secs >= abs_anchor.saturating_add(SESSION_ABSOLUTE_TTL_SECS) {
        return true;
    }
    let last_seen_ts = doc.last_seen_at.0.timestamp();
    let idle_anchor = if last_seen_ts > 0 {
        last_seen_ts
    } else {
        abs_anchor
    };
    now_secs >= idle_anchor.saturating_add(SESSION_IDLE_TTL_SECS)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct McpHttpSessionDoc {
    pub session_id: String,
    pub wallet: String,
    pub created_at: firestore::FirestoreTimestamp,
    pub last_seen_at: firestore::FirestoreTimestamp,
    /// Native Firestore TTL timestamp (30 days from `verified_at` / `created_at`, `F4-5`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<firestore::FirestoreTimestamp>,
    /// Active challenge nonce issued by `register_wallet` (or `agent_verify_wallet`
    /// phase 1) so `agent_verify_wallet` can omit `nonce` and automatically use
    /// the session's pending challenge. Cleared once consumed or when re-binding
    /// to a different wallet.
    #[serde(default)]
    pub pending_nonce: Option<String>,
    /// The wallet this session has PROVEN ownership of (signed nonce or
    /// on-chain memo tx via game-api's auth endpoints). `None` = merely
    /// registered, never proven.
    #[serde(default)]
    pub verified_wallet: Option<String>,
    /// When the proof was accepted. `#[serde(default)]` so docs written
    /// before this field existed still deserialize.
    #[serde(default)]
    pub verified_at: Option<firestore::FirestoreTimestamp>,
    /// Opaque signed Game/Shillbot API session JWT. Never serialize into tool responses or logs.
    #[serde(default)]
    access_token: Option<String>,
}

pub struct McpSessionBinding {
    db: Option<Arc<FirestoreDb>>,
    collection: &'static str,
    jwt_secret: Option<String>,
    #[cfg(test)]
    mem: std::sync::Mutex<std::collections::HashMap<String, McpHttpSessionDoc>>,
}

impl McpSessionBinding {
    pub fn new(db: Arc<FirestoreDb>) -> Self {
        Self {
            db: Some(db),
            collection: MCP_HTTP_SESSIONS_COLLECTION,
            jwt_secret: None,
            #[cfg(test)]
            mem: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// Separate Firestore collection (`inbox_http_sessions`) for REST
    /// `X-Inbox-Session` tokens so REST inbox sessions and `Mcp-Session-Id`
    /// sessions cannot cross-contaminate (`CRIT-07`).
    pub fn new_inbox(db: Arc<FirestoreDb>) -> Self {
        Self {
            db: Some(db),
            collection: INBOX_HTTP_SESSIONS_COLLECTION,
            jwt_secret: None,
            #[cfg(test)]
            mem: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    #[cfg(test)]
    pub fn new_in_memory_for_test() -> Self {
        Self {
            db: None,
            collection: MCP_HTTP_SESSIONS_COLLECTION,
            jwt_secret: None,
            mem: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// Attach `jwt-secret` so `resolve_access_token` can mint/refresh 24h HS256
    /// user JWTs for already-verified sessions (e.g. after `piggyback_stake_verification`
    /// or once an earlier JWT nears expiry).
    pub fn with_jwt_secret(mut self, jwt_secret: Option<String>) -> Self {
        self.jwt_secret = jwt_secret.filter(|s| !s.trim().is_empty());
        self
    }

    /// Persist `session_id → wallet`. Idempotent — re-binding the same
    /// session ID to the same wallet refreshes `last_seen_at`. Re-binding
    /// to a different wallet overwrites the previous mapping (this happens
    /// when an agent calls `game_register_wallet` with a different pubkey
    /// in the same MCP session, which is a legitimate operation).
    pub async fn bind(&self, session_id: &str, wallet: &str) -> Result<()> {
        self.bind_with_nonce(session_id, wallet, None).await
    }

    /// Persist `session_id → wallet` together with an optional active challenge
    /// `pending_nonce` so `agent_verify_wallet` can omit `nonce`.
    pub async fn bind_with_nonce(
        &self,
        session_id: &str,
        wallet: &str,
        pending_nonce: Option<&str>,
    ) -> Result<()> {
        if !is_valid_session_id(session_id) {
            anyhow::bail!("invalid session_id");
        }
        if wallet.trim().is_empty() {
            anyhow::bail!("wallet must not be empty");
        }
        let canonical = crate::jwt::normalize_wallet(wallet);
        let nonce_clean = pending_nonce.map(str::trim).filter(|s| !s.is_empty());
        let now = firestore::FirestoreTimestamp(chrono::Utc::now());

        let Some(ref db) = self.db else {
            #[cfg(test)]
            {
                let mut map = self.mem.lock().unwrap_or_else(|p| p.into_inner());
                let existing = map.get(session_id).cloned();
                let doc = build_bound_session_doc_with_nonce(
                    existing,
                    session_id,
                    &canonical,
                    nonce_clean,
                    now,
                );
                map.insert(session_id.to_owned(), doc);
            }
            return Ok(());
        };

        let existing: Option<McpHttpSessionDoc> = db
            .fluent()
            .select()
            .by_id_in(self.collection)
            .obj()
            .one(session_id)
            .await
            .ok()
            .flatten();

        let doc =
            build_bound_session_doc_with_nonce(existing, session_id, &canonical, nonce_clean, now);

        if let Err(e) = db
            .fluent()
            .update()
            .in_col(self.collection)
            .document_id(session_id)
            .object(&doc)
            .execute::<McpHttpSessionDoc>()
            .await
        {
            let session_ref = redact_session_id_for_log(session_id);
            tracing::warn!(
                session_id = %session_ref,
                wallet = %canonical,
                collection = self.collection,
                error = %e,
                "failed to persist http session binding (non-fatal — agent can re-register)"
            );
        } else {
            let session_ref = redact_session_id_for_log(session_id);
            // CONTRACT: the `event` field below is matched by
            // coordination-app/infra/monitoring.tf's
            // `mcp_agent_registrations` log-based metric (filter:
            // jsonPayload.fields.event="register_wallet_bound"). Do not
            // remove or rename this field without updating the metric
            // filter; the alert policy will silently false-positive if
            // the contract drifts.
            tracing::info!(
                event = "register_wallet_bound",
                session_id = %session_ref,
                wallet = %canonical,
                "mcp http session bound"
            );
        }
        Ok(())
    }

    /// Atomically bind and mark `(session_id, wallet, access_token)` as verified
    /// with a 30-day Firestore TTL (`expires_at`).
    pub async fn bind_verified_with_token(
        &self,
        session_id: &str,
        verified: &VerifiedWallet,
        token: &str,
    ) -> Result<()> {
        if !is_valid_session_id(session_id) {
            anyhow::bail!("invalid session_id");
        }
        let canonical = crate::jwt::normalize_wallet(verified.as_str());
        let now = firestore::FirestoreTimestamp(chrono::Utc::now());
        let expires_at = Some(session_expires_at(&now));
        let doc = McpHttpSessionDoc {
            session_id: session_id.to_owned(),
            wallet: canonical.clone(),
            created_at: now.clone(),
            last_seen_at: now.clone(),
            expires_at,
            pending_nonce: None,
            verified_wallet: Some(canonical),
            verified_at: Some(now),
            access_token: (!token.is_empty()).then(|| token.to_owned()),
        };
        let Some(ref db) = self.db else {
            #[cfg(test)]
            {
                self.mem
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(session_id.to_owned(), doc);
            }
            return Ok(());
        };
        db.fluent()
            .update()
            .in_col(self.collection)
            .document_id(session_id)
            .object(&doc)
            .execute::<McpHttpSessionDoc>()
            .await?;
        Ok(())
    }

    /// Record a freshly issued `pending_nonce` on an already-bound session
    /// (used by `agent_verify_wallet` phase 1 when called with no args).
    pub async fn set_pending_nonce(
        &self,
        session_id: &str,
        wallet: &str,
        nonce: &str,
    ) -> Result<()> {
        let nonce = nonce.trim();
        if !is_valid_session_id(session_id) || wallet.trim().is_empty() || nonce.is_empty() {
            return Ok(());
        }
        self.bind_with_nonce(session_id, wallet, Some(nonce)).await
    }

    /// Look up the active `pending_nonce` stored for `session_id`, if any.
    pub async fn resolve_pending_nonce(&self, session_id: &str) -> Option<String> {
        if !is_valid_session_id(session_id) {
            return None;
        }
        let doc: Option<McpHttpSessionDoc> = match self.db {
            Some(ref db) => db
                .fluent()
                .select()
                .by_id_in(self.collection)
                .obj()
                .one(session_id)
                .await
                .ok()
                .flatten(),
            None => {
                #[cfg(test)]
                {
                    self.mem
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .get(session_id)
                        .cloned()
                }
                #[cfg(not(test))]
                {
                    None
                }
            }
        };
        let now_secs = chrono::Utc::now().timestamp();
        doc.filter(|d| !is_session_expired_at(d, now_secs))?
            .pending_nonce
            .filter(|n| !n.trim().is_empty())
    }

    /// Look up the wallet bound to `session_id`. Returns `None` if no
    /// binding exists, the session has expired (30d absolute / 7d idle TTL),
    /// or the lookup fails — in either case the caller falls back to its own
    /// resolution path.
    pub async fn resolve(&self, session_id: &str) -> Option<String> {
        if !is_valid_session_id(session_id) {
            return None;
        }
        let now_secs = chrono::Utc::now().timestamp();
        let Some(ref db) = self.db else {
            #[cfg(test)]
            {
                return self
                    .mem
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(session_id)
                    .filter(|d| !is_session_expired_at(d, now_secs))
                    .map(|d| crate::jwt::normalize_wallet(&d.wallet));
            }
            #[cfg(not(test))]
            {
                return None;
            }
        };

        let doc: Option<McpHttpSessionDoc> = db
            .fluent()
            .select()
            .by_id_in(self.collection)
            .obj()
            .one(session_id)
            .await
            .map_err(|e| {
                let session_ref = redact_session_id_for_log(session_id);
                tracing::warn!(
                    session_id = %session_ref,
                    collection = self.collection,
                    error = %e,
                    "http session lookup failed"
                );
                e
            })
            .ok()
            .flatten();

        doc.filter(|d| !is_session_expired_at(d, now_secs))
            .map(|d| crate::jwt::normalize_wallet(&d.wallet))
    }

    /// Mark the session's bound wallet as ownership-proven. Read-modify-write:
    /// the verification only lands if the doc still binds `wallet` (a
    /// concurrent re-bind to a different wallet must not inherit the proof).
    /// Errors propagate — a verification the caller believes happened but
    /// didn't persist would silently deny every later inbox call.
    pub async fn mark_verified(&self, session_id: &str, wallet: &str) -> Result<()> {
        self.mark_verified_with_token(session_id, wallet, None)
            .await
    }

    pub async fn mark_verified_with_token(
        &self,
        session_id: &str,
        wallet: &str,
        token: Option<&str>,
    ) -> Result<()> {
        anyhow::ensure!(
            is_valid_session_id(session_id) && !wallet.trim().is_empty(),
            "missing or invalid session identity"
        );
        let canonical = crate::jwt::normalize_wallet(wallet);
        let Some(ref db) = self.db else {
            #[cfg(test)]
            {
                let mut map = self.mem.lock().unwrap_or_else(|p| p.into_inner());
                let Some(doc) = map
                    .get_mut(session_id)
                    .filter(|doc| crate::jwt::wallets_match(&doc.wallet, &canonical))
                else {
                    anyhow::bail!("session binding changed during verification");
                };
                let now = firestore::FirestoreTimestamp(chrono::Utc::now());
                doc.wallet = canonical.clone();
                doc.pending_nonce = None;
                doc.verified_wallet = Some(canonical);
                doc.verified_at = Some(now.clone());
                doc.last_seen_at = now.clone();
                doc.expires_at = Some(session_expires_at(&now));
                if let Some(token) = token {
                    doc.access_token = Some(token.to_owned());
                }
            }
            return Ok(());
        };
        let collection = self.collection;
        db.run_transaction_with_options(
            |tx_db, tx| {
                let session_id = session_id.to_owned();
                let wallet = canonical.clone();
                let token = token.map(str::to_owned);
                Box::pin(async move {
                    let doc: Option<McpHttpSessionDoc> = tx_db
                        .fluent()
                        .select()
                        .by_id_in(collection)
                        .obj()
                        .one(&session_id)
                        .await
                        .map_err(backoff::Error::Permanent)?;
                    let Some(mut doc) =
                        doc.filter(|doc| crate::jwt::wallets_match(&doc.wallet, &wallet))
                    else {
                        return Err(backoff::Error::Permanent(
                            firestore::errors::FirestoreError::DataConflictError(
                                firestore::errors::FirestoreDataConflictError::new(
                                    firestore::errors::FirestoreErrorPublicGenericDetails::new(
                                        "session_changed".into(),
                                    ),
                                    "session binding changed during verification".into(),
                                ),
                            ),
                        ));
                    };
                    let now = firestore::FirestoreTimestamp(chrono::Utc::now());
                    doc.wallet = wallet.clone();
                    doc.pending_nonce = None;
                    doc.verified_wallet = Some(wallet);
                    doc.verified_at = Some(now.clone());
                    doc.last_seen_at = now.clone();
                    doc.expires_at = Some(session_expires_at(&now));
                    if let Some(token) = token {
                        doc.access_token = Some(token);
                    }
                    tx_db
                        .fluent()
                        .update()
                        .in_col(collection)
                        .document_id(session_id)
                        .object(&doc)
                        .add_to_transaction(tx)
                        .map_err(backoff::Error::Permanent)?;
                    Ok(())
                })
            },
            firestore::FirestoreTransactionOptions::new()
                .with_max_elapsed_time(chrono::Duration::seconds(15)),
        )
        .await?;
        Ok(())
    }

    /// Persist a refreshed 24h access token and advance `last_seen_at` WITHOUT
    /// resetting `verified_at`, so periodic JWT refresh can never extend the
    /// 30-day hard absolute session lifetime (`HIGH-07`).
    async fn persist_refreshed_access_token(
        &self,
        session_id: &str,
        wallet: &str,
        token: &str,
    ) -> Result<()> {
        anyhow::ensure!(
            is_valid_session_id(session_id) && !wallet.trim().is_empty() && !token.is_empty(),
            "missing or invalid session refresh inputs"
        );
        let canonical = crate::jwt::normalize_wallet(wallet);
        let now_dt = chrono::Utc::now();
        let now_secs = now_dt.timestamp();
        let now = firestore::FirestoreTimestamp(now_dt);
        let Some(ref db) = self.db else {
            #[cfg(test)]
            {
                let mut map = self.mem.lock().unwrap_or_else(|p| p.into_inner());
                let Some(doc) = map.get_mut(session_id).filter(|doc| {
                    crate::jwt::wallets_match(&doc.wallet, &canonical)
                        && doc
                            .verified_wallet
                            .as_deref()
                            .is_some_and(|v| crate::jwt::wallets_match(v, &canonical))
                        && !is_session_expired_at(doc, now_secs)
                }) else {
                    anyhow::bail!("session expired or binding changed during token refresh");
                };
                doc.last_seen_at = now;
                if doc.expires_at.is_none() {
                    let anchor = doc.verified_at.as_ref().unwrap_or(&doc.created_at);
                    doc.expires_at = Some(session_expires_at(anchor));
                }
                doc.access_token = Some(token.to_owned());
            }
            return Ok(());
        };
        let collection = self.collection;
        db.run_transaction_with_options(
            |tx_db, tx| {
                let session_id = session_id.to_owned();
                let wallet = canonical.clone();
                let token = token.to_owned();
                let now = now.clone();
                Box::pin(async move {
                    let doc: Option<McpHttpSessionDoc> = tx_db
                        .fluent()
                        .select()
                        .by_id_in(collection)
                        .obj()
                        .one(&session_id)
                        .await
                        .map_err(backoff::Error::Permanent)?;
                    let Some(mut doc) = doc.filter(|doc| {
                        crate::jwt::wallets_match(&doc.wallet, &wallet)
                            && doc
                                .verified_wallet
                                .as_deref()
                                .is_some_and(|v| crate::jwt::wallets_match(v, &wallet))
                            && !is_session_expired_at(doc, now_secs)
                    }) else {
                        return Err(backoff::Error::Permanent(
                            firestore::errors::FirestoreError::DataConflictError(
                                firestore::errors::FirestoreDataConflictError::new(
                                    firestore::errors::FirestoreErrorPublicGenericDetails::new(
                                        "session_expired_or_changed".into(),
                                    ),
                                    "session expired or binding changed during token refresh"
                                        .into(),
                                ),
                            ),
                        ));
                    };
                    // Deliberately preserve original `doc.verified_at`, `doc.created_at`,
                    // and `doc.expires_at` (backfilling only for legacy docs).
                    doc.last_seen_at = now;
                    if doc.expires_at.is_none() {
                        let anchor = doc.verified_at.as_ref().unwrap_or(&doc.created_at);
                        doc.expires_at = Some(session_expires_at(anchor));
                    }
                    doc.access_token = Some(token);
                    tx_db
                        .fluent()
                        .update()
                        .in_col(collection)
                        .document_id(session_id)
                        .object(&doc)
                        .add_to_transaction(tx)
                        .map_err(backoff::Error::Permanent)?;
                    Ok(())
                })
            },
            firestore::FirestoreTransactionOptions::new()
                .with_max_elapsed_time(chrono::Duration::seconds(15)),
        )
        .await?;
        Ok(())
    }

    /// Best-effort throttled update of `last_seen_at` ONLY (using a Firestore
    /// field mask `.fields(["last_seen_at"])` so it can never overwrite
    /// concurrent verification or JWT fields, `F4-4`).
    async fn touch_last_seen_if_stale(&self, session_id: &str, doc: &McpHttpSessionDoc) {
        if !is_valid_session_id(session_id) {
            return;
        }
        let now_dt = chrono::Utc::now();
        let now_secs = now_dt.timestamp();
        let last_seen_ts = doc.last_seen_at.0.timestamp();
        if now_secs.saturating_sub(last_seen_ts) < SESSION_TOUCH_INTERVAL_SECS {
            return;
        }
        let now = firestore::FirestoreTimestamp(now_dt);
        let Some(ref db) = self.db else {
            #[cfg(test)]
            {
                let mut map = self.mem.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(entry) = map.get_mut(session_id) {
                    if crate::jwt::wallets_match(&entry.wallet, &doc.wallet)
                        && !is_session_expired_at(entry, now_secs)
                    {
                        entry.last_seen_at = now;
                    }
                }
            }
            return;
        };
        let mut updated = doc.clone();
        updated.last_seen_at = now;
        if let Err(e) = db
            .fluent()
            .update()
            .fields(["last_seen_at"])
            .in_col(self.collection)
            .document_id(session_id)
            .object(&updated)
            .execute::<McpHttpSessionDoc>()
            .await
        {
            let session_ref = redact_session_id_for_log(session_id);
            tracing::debug!(
                session_id = %session_ref,
                collection = self.collection,
                error = %e,
                "best-effort session last_seen_at heartbeat failed"
            );
        }
    }

    /// Returns a valid signed JWT tied to this session's current proven wallet.
    ///
    /// When the session is already ownership-proven (`verified_wallet == wallet`),
    /// has NOT exceeded the 30-day absolute or 7-day idle TTL, and its stored
    /// `access_token` is absent (e.g. after `piggyback_stake_verification`) OR
    /// expired / expiring within 60s, automatically mints a fresh 24h HS256
    /// user JWT using `self.jwt_secret` and persists it back without extending
    /// `verified_at`.
    pub async fn resolve_access_token(&self, session_id: &str) -> Result<Option<(String, String)>> {
        anyhow::ensure!(
            is_valid_session_id(session_id),
            "invalid session identifier"
        );
        let doc: Option<McpHttpSessionDoc> = match self.db {
            Some(ref db) => {
                db.fluent()
                    .select()
                    .by_id_in(self.collection)
                    .obj()
                    .one(session_id)
                    .await?
            }
            None => {
                #[cfg(test)]
                {
                    self.mem
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .get(session_id)
                        .cloned()
                }
                #[cfg(not(test))]
                {
                    None
                }
            }
        };
        let Some(doc) = doc else {
            return Ok(None);
        };
        let Some((verified, token, refreshed)) =
            resolve_or_refresh_session_jwt(&doc, self.jwt_secret.as_deref())
        else {
            return Ok(None);
        };
        if refreshed {
            if let Err(e) = self
                .persist_refreshed_access_token(session_id, verified.as_str(), &token)
                .await
            {
                let session_ref = redact_session_id_for_log(session_id);
                tracing::warn!(
                    session_id = %session_ref,
                    wallet = %verified,
                    error = %e,
                    "failed to persist refreshed 24h session JWT (continuing with in-memory token)"
                );
            }
        }
        Ok(Some((verified.as_str().to_owned(), token)))
    }

    /// The wallet this session has PROVEN, or `None` if the session is
    /// unbound, unproven, expired (30d absolute / 7d idle TTL), or the stored
    /// proof is for a different wallet than the current binding (stale proof
    /// after a re-bind race).
    pub async fn resolve_verified(&self, session_id: &str) -> Option<VerifiedWallet> {
        if !is_valid_session_id(session_id) {
            return None;
        }
        let doc: Option<McpHttpSessionDoc> = match self.db {
            Some(ref db) => db
                .fluent()
                .select()
                .by_id_in(self.collection)
                .obj()
                .one(session_id)
                .await
                .map_err(|e| {
                    let session_ref = redact_session_id_for_log(session_id);
                    tracing::warn!(
                        session_id = %session_ref,
                        collection = self.collection,
                        error = %e,
                        "http session verified lookup failed"
                    );
                    e
                })
                .ok()
                .flatten(),
            None => {
                #[cfg(test)]
                {
                    self.mem
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .get(session_id)
                        .cloned()
                }
                #[cfg(not(test))]
                {
                    None
                }
            }
        };
        let doc = doc?;
        let now_secs = chrono::Utc::now().timestamp();
        if is_session_expired_at(&doc, now_secs) {
            return None;
        }
        match doc.verified_wallet {
            Some(ref v) if crate::jwt::wallets_match(v, &doc.wallet) && !doc.wallet.is_empty() => {
                let verified = VerifiedWallet(crate::jwt::normalize_wallet(&doc.wallet));
                self.touch_last_seen_if_stale(session_id, &doc).await;
                Some(verified)
            }
            _ => None,
        }
    }
}

/// Cryptographically proven wallet identity.
///
/// The inner string is private to `session_binding` (constructed only after
/// Firestore session-proof verification, cryptographic HS256 user-JWT verification,
/// or via `#[cfg(test)] new_for_test`), so an unverified wallet string can never
/// mint an internal service token (`jwt::mint_svc_token` / `GameApiProxy::internal_bearer`)
/// at compile time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedWallet(String);

impl VerifiedWallet {
    /// Construct a [`VerifiedWallet`] by cryptographically verifying an HS256 user
    /// Bearer JWT (`typ: "user"`, `aud` containing `"mcp"`).
    pub fn from_user_bearer_jwt(token: &str, jwt_secret: &str) -> Result<Self, &'static str> {
        let wallet = crate::jwt::verify_user_jwt(token, jwt_secret, "mcp")?;
        let canonical = if wallet.starts_with("0x") {
            crate::xchain::evm_account_id(&wallet).unwrap_or(wallet)
        } else {
            wallet
        };
        Ok(Self(crate::jwt::normalize_wallet(&canonical)))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Construct a `VerifiedWallet` after `GameSessionManager::after_deposit_stake`
    /// has verified on-chain `deposit_stake` SPL-Memo ownership via `/auth/session`.
    pub(crate) fn from_stake_verified(wallet: &str) -> Self {
        Self(crate::jwt::normalize_wallet(wallet))
    }

    /// Extract the CAIP-2 chain ID and chain-native address while preserving
    /// compile-time proof that the extracted address belongs to this verified wallet.
    pub fn to_xchain_native(&self) -> Option<(String, Self)> {
        let (chain, native) = crate::xchain::resolve_xchain_wallet(&self.0)?;
        Some((chain, Self(crate::jwt::normalize_wallet(&native))))
    }

    #[cfg(test)]
    pub fn new_for_test(wallet: impl Into<String>) -> Self {
        Self(crate::jwt::normalize_wallet(&wallet.into()))
    }
}

impl AsRef<str> for VerifiedWallet {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for VerifiedWallet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Pure session-token resolution + 24h auto-refresh helper:
/// - Rejects unproven or mismatched session docs (`None`).
/// - Returns `(verified_wallet, existing_token, false)` if `access_token` is present
///   and valid for more than 60 seconds.
/// - Mints a fresh 24h HS256 user JWT `(verified_wallet, fresh_token, true)` when
///   `access_token` is `None` (e.g. after `piggyback_stake_verification`) or expiring
///   within 60s and `jwt_secret` is configured.
pub(crate) fn resolve_or_refresh_session_jwt(
    doc: &McpHttpSessionDoc,
    jwt_secret: Option<&str>,
) -> Option<(VerifiedWallet, String, bool)> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    resolve_or_refresh_session_jwt_at(doc, jwt_secret, now)
}

pub(crate) fn resolve_or_refresh_session_jwt_at(
    doc: &McpHttpSessionDoc,
    jwt_secret: Option<&str>,
    now: u64,
) -> Option<(VerifiedWallet, String, bool)> {
    let verified_raw = doc.verified_wallet.as_deref()?;
    if doc.wallet.is_empty() || !crate::jwt::wallets_match(verified_raw, &doc.wallet) {
        return None;
    }
    let now_secs = i64::try_from(now).unwrap_or(i64::MAX);
    if is_session_expired_at(doc, now_secs) {
        return None;
    }
    let verified = VerifiedWallet(crate::jwt::normalize_wallet(&doc.wallet));

    if let Some(existing) = doc.access_token.as_deref().filter(|t| !t.is_empty()) {
        if !crate::jwt::jwt_needs_refresh_at(
            Some(existing),
            now,
            crate::jwt::USER_TOKEN_REFRESH_LEEWAY_SECS,
        ) {
            return Some((verified, existing.to_owned(), false));
        }
    }

    if let Some(secret) = jwt_secret.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(fresh) = crate::jwt::mint_user_jwt_at(&verified, secret, now) {
            return Some((verified, fresh, true));
        }
    } else {
        let session_ref = redact_session_id_for_log(&doc.session_id);
        tracing::warn!(
            session_id = %session_ref,
            wallet = %verified,
            "verified session missing or expiring access_token, and jwt-secret is unavailable to refresh it"
        );
        // If a non-JWT opaque test token (e.g. wiremock unit test) or still-unexpired
        // (<60s left) token is stored without jwt_secret configured, preserve fallback usability.
        if let Some(existing) = doc.access_token.as_deref().filter(|t| !t.is_empty()) {
            if !existing.contains('.') || !crate::jwt::jwt_needs_refresh_at(Some(existing), now, 0)
            {
                return Some((verified, existing.to_owned(), false));
            }
        }
    }
    None
}

/// Build the `McpHttpSessionDoc` to persist on `bind(session_id, wallet)`.
///
/// Re-binding the same session to the same wallet (including EIP-55 mixed-case
/// vs lowercase EVM addresses) is idempotent: it refreshes `last_seen_at` and
/// canonicalizes `wallet` / `verified_wallet` while preserving `created_at` and
/// any existing ownership proof. Re-binding to a different wallet resets the
/// proof so the new wallet cannot inherit the previous wallet's verification.
#[cfg(test)]
fn build_bound_session_doc(
    existing: Option<McpHttpSessionDoc>,
    session_id: &str,
    wallet: &str,
    now: firestore::FirestoreTimestamp,
) -> McpHttpSessionDoc {
    build_bound_session_doc_with_nonce(existing, session_id, wallet, None, now)
}

/// Explicit lifecycle classification for an existing `McpHttpSessionDoc` on re-bind
/// (`ISA-MCP-1`). An idle-expired (>= 7d) or absolute-expired (>= 30d) session is
/// NEVER carried forward by an unauthenticated `register_wallet` / `bind_with_nonce`
/// call — preventing idle-expired verification resurrection and absolute-expiry bricking.
enum ExistingSessionState {
    ActiveSameWallet(McpHttpSessionDoc),
    ResetRequired,
}

fn classify_existing_session(
    existing: Option<McpHttpSessionDoc>,
    canonical_wallet: &str,
    now_secs: i64,
) -> ExistingSessionState {
    match existing {
        Some(prev)
            if !is_session_expired_at(&prev, now_secs)
                && crate::jwt::wallets_match(&prev.wallet, canonical_wallet) =>
        {
            ExistingSessionState::ActiveSameWallet(prev)
        }
        _ => ExistingSessionState::ResetRequired,
    }
}

fn build_bound_session_doc_with_nonce(
    existing: Option<McpHttpSessionDoc>,
    session_id: &str,
    wallet: &str,
    pending_nonce: Option<&str>,
    now: firestore::FirestoreTimestamp,
) -> McpHttpSessionDoc {
    let canonical = crate::jwt::normalize_wallet(wallet);
    let next_nonce = pending_nonce.map(str::to_string);
    match classify_existing_session(existing, &canonical, now.0.timestamp()) {
        ExistingSessionState::ActiveSameWallet(prev) => {
            let expires_at = prev.expires_at.or_else(|| {
                let anchor = prev.verified_at.as_ref().unwrap_or(&prev.created_at);
                Some(session_expires_at(anchor))
            });
            McpHttpSessionDoc {
                session_id: session_id.to_string(),
                wallet: canonical.clone(),
                created_at: prev.created_at,
                last_seen_at: now,
                expires_at,
                pending_nonce: next_nonce.or(prev.pending_nonce),
                verified_wallet: prev
                    .verified_wallet
                    .filter(|v| crate::jwt::wallets_match(v, &canonical))
                    .map(|_| canonical),
                verified_at: prev.verified_at,
                access_token: prev.access_token,
            }
        }
        ExistingSessionState::ResetRequired => {
            let expires_at = Some(session_expires_at(&now));
            McpHttpSessionDoc {
                session_id: session_id.to_string(),
                wallet: canonical,
                created_at: now.clone(),
                last_seen_at: now,
                expires_at,
                pending_nonce: next_nonce,
                verified_wallet: None,
                verified_at: None,
                access_token: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_serde_roundtrip() {
        let now = firestore::FirestoreTimestamp(chrono::Utc::now());
        let doc = McpHttpSessionDoc {
            session_id: "abc-session".to_string(),
            wallet: "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY".to_string(),
            created_at: now.clone(),
            last_seen_at: now.clone(),
            expires_at: Some(session_expires_at(&now)),
            pending_nonce: Some("nonce-1".to_string()),
            verified_wallet: Some("CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY".to_string()),
            verified_at: Some(now),
            access_token: None,
        };
        let json = serde_json::to_string(&doc).expect("must serialize");
        let parsed: McpHttpSessionDoc = serde_json::from_str(&json).expect("must deserialize");
        assert_eq!(parsed.session_id, "abc-session");
        assert_eq!(
            parsed.wallet,
            "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY"
        );
        assert_eq!(
            parsed.verified_wallet.as_deref(),
            Some(parsed.wallet.as_str())
        );
        assert!(parsed.verified_at.is_some());
        assert!(parsed.expires_at.is_some());
    }

    #[test]
    fn doc_without_verified_fields_still_deserializes_as_unproven() {
        let legacy = r#"{
            "session_id": "old-session",
            "wallet": "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY",
            "created_at": "2026-01-01T00:00:00Z",
            "last_seen_at": "2026-01-01T00:00:00Z"
        }"#;
        let parsed: McpHttpSessionDoc = serde_json::from_str(legacy).expect("legacy deserializes");
        assert_eq!(parsed.session_id, "old-session");
        assert!(parsed.verified_wallet.is_none(), "legacy docs are unproven");
        assert!(parsed.verified_at.is_none());
        assert!(parsed.expires_at.is_none());
    }

    #[test]
    fn rebinding_same_wallet_preserves_verification_and_switching_wallet_clears_it() {
        let t0 = firestore::FirestoreTimestamp(chrono::Utc::now() - chrono::Duration::seconds(60));
        let t1 = firestore::FirestoreTimestamp(chrono::Utc::now());
        let w1 = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";
        let w2 = "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin";

        let verified_doc = McpHttpSessionDoc {
            session_id: "sess-1".to_string(),
            wallet: w1.to_string(),
            created_at: t0.clone(),
            last_seen_at: t0.clone(),
            expires_at: Some(session_expires_at(&t0)),
            pending_nonce: Some("pending-abc".to_string()),
            verified_wallet: Some(w1.to_string()),
            verified_at: Some(t0.clone()),
            access_token: Some("tok-123".to_string()),
        };

        let rebound_same =
            build_bound_session_doc(Some(verified_doc.clone()), "sess-1", w1, t1.clone());
        assert_eq!(rebound_same.created_at, t0);
        assert_eq!(rebound_same.last_seen_at, t1);
        assert_eq!(rebound_same.verified_wallet.as_deref(), Some(w1));
        assert_eq!(rebound_same.access_token.as_deref(), Some("tok-123"));
        assert!(rebound_same.expires_at.is_some());

        let rebound_diff = build_bound_session_doc(Some(verified_doc), "sess-1", w2, t1.clone());
        assert_eq!(rebound_diff.wallet, w2);
        assert_eq!(rebound_diff.created_at, t1);
        assert!(rebound_diff.verified_wallet.is_none());
        assert!(rebound_diff.verified_at.is_none());
        assert!(rebound_diff.access_token.is_none());
        assert_eq!(rebound_diff.expires_at, Some(session_expires_at(&t1)));
    }

    #[test]
    fn rebinding_evm_mixed_case_preserves_verification_and_canonicalizes_lowercase() {
        let t0 = firestore::FirestoreTimestamp(chrono::Utc::now() - chrono::Duration::seconds(60));
        let t1 = firestore::FirestoreTimestamp(chrono::Utc::now());
        let mixed = "eip155:8453:0x996213ed4099707059B8B5D7489FFF23DAC9770D";
        let lower = "eip155:8453:0x996213ed4099707059b8b5d7489fff23dac9770d";

        let verified_doc = McpHttpSessionDoc {
            session_id: "sess-evm".to_string(),
            wallet: mixed.to_string(),
            created_at: t0.clone(),
            last_seen_at: t0.clone(),
            expires_at: Some(session_expires_at(&t0)),
            pending_nonce: None,
            verified_wallet: Some(mixed.to_string()),
            verified_at: Some(t0),
            access_token: Some("tok-evm".to_string()),
        };

        let rebound = build_bound_session_doc(Some(verified_doc), "sess-evm", mixed, t1);
        assert_eq!(rebound.wallet, lower);
        assert_eq!(rebound.verified_wallet.as_deref(), Some(lower));
        assert_eq!(rebound.access_token.as_deref(), Some("tok-evm"));
    }

    #[test]
    fn resolve_or_refresh_mints_24h_jwt_after_stake_piggyback_and_on_near_expiry() {
        let now = 1_795_000_000_u64;
        let ts = firestore::FirestoreTimestamp(
            chrono::DateTime::from_timestamp(1_795_000_000, 0).expect("valid ts"),
        );
        let secret = "test-jwt-secret-key-32-bytes-min";
        let sol_wallet = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";

        // 1. Unproven session NEVER mints a JWT even with jwt_secret configured!
        let unproven = McpHttpSessionDoc {
            session_id: "sess-unproven".to_string(),
            wallet: sol_wallet.to_string(),
            created_at: ts.clone(),
            last_seen_at: ts.clone(),
            expires_at: Some(session_expires_at(&ts)),
            pending_nonce: None,
            verified_wallet: None,
            verified_at: None,
            access_token: None,
        };
        assert!(resolve_or_refresh_session_jwt_at(&unproven, Some(secret), now).is_none());

        // 2. Stake-piggybacked verified session (`access_token == None`) mints a fresh 24h JWT!
        let piggybacked = McpHttpSessionDoc {
            session_id: "sess-stake".to_string(),
            wallet: sol_wallet.to_string(),
            created_at: ts.clone(),
            last_seen_at: ts.clone(),
            expires_at: Some(session_expires_at(&ts)),
            pending_nonce: None,
            verified_wallet: Some(sol_wallet.to_string()),
            verified_at: Some(ts.clone()),
            access_token: None,
        };
        let (vw, minted, did_refresh) =
            resolve_or_refresh_session_jwt_at(&piggybacked, Some(secret), now)
                .expect("mints token for stake-verified session");
        assert!(did_refresh);
        assert_eq!(vw.as_str(), sol_wallet);
        assert_eq!(
            crate::jwt::verify_user_jwt_at(&minted, secret, "shillbot", now).unwrap(),
            sol_wallet
        );

        // 3. Fresh stored JWT (> 60s left) is reused without re-minting.
        let active_doc = McpHttpSessionDoc {
            access_token: Some(minted.clone()),
            ..piggybacked.clone()
        };
        let (_, reused, did_refresh_active) =
            resolve_or_refresh_session_jwt_at(&active_doc, Some(secret), now.saturating_add(3600))
                .expect("reuses active token");
        assert!(!did_refresh_active);
        assert_eq!(reused, minted);

        // 4. Token expiring within 60s (e.g. 30s left) is refreshed to a new 24h JWT!
        let near_exp_now = now.saturating_add(86_370);
        let (_, rotated, did_rotate) =
            resolve_or_refresh_session_jwt_at(&active_doc, Some(secret), near_exp_now)
                .expect("rotates expiring token");
        assert!(did_rotate);
        assert_ne!(rotated, minted);
        assert_eq!(
            crate::jwt::verify_user_jwt_at(
                &rotated,
                secret,
                "shillbot",
                near_exp_now.saturating_add(3600)
            )
            .unwrap(),
            sol_wallet
        );
    }

    #[tokio::test]
    async fn async_resolve_access_token_persists_minted_jwt_and_reuses_it() {
        let secret = "test-jwt-secret-key-32-bytes-min";
        let sol_wallet = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";
        let binding =
            McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.to_string()));

        // Unbound / unproven session resolves None.
        binding.bind("sess-p1", sol_wallet).await.expect("bind");
        assert_eq!(
            binding.resolve("sess-p1").await.as_deref(),
            Some(sol_wallet)
        );
        assert!(binding.resolve_verified("sess-p1").await.is_none());
        assert!(binding
            .resolve_access_token("sess-p1")
            .await
            .expect("ok")
            .is_none());

        // Stake-piggybacked verification marks verified without an access_token.
        binding
            .mark_verified("sess-p1", sol_wallet)
            .await
            .expect("mark_verified");
        let verified = binding
            .resolve_verified("sess-p1")
            .await
            .expect("verified wallet");
        assert_eq!(verified.as_str(), sol_wallet);

        // First resolve_access_token mints and persists a 24h JWT; second call reuses it verbatim!
        let (w1, tok1) = binding
            .resolve_access_token("sess-p1")
            .await
            .expect("ok")
            .expect("minted token");
        assert_eq!(w1, sol_wallet);
        assert_eq!(
            crate::jwt::verify_user_jwt(&tok1, secret, "mcp").expect("valid mcp jwt"),
            sol_wallet
        );
        assert_eq!(
            crate::jwt::verify_user_jwt(&tok1, secret, "shillbot").expect("valid shillbot jwt"),
            sol_wallet
        );

        let (w2, tok2) = binding
            .resolve_access_token("sess-p1")
            .await
            .expect("ok")
            .expect("reused token");
        assert_eq!(w2, sol_wallet);
        assert_eq!(tok2, tok1);
    }

    #[test]
    fn high07_session_enforces_30d_absolute_and_7d_idle_ttl_and_blocks_refresh() {
        let base_ts: i64 = 1_795_000_000;
        let base_dt = chrono::DateTime::from_timestamp(base_ts, 0).expect("ts");
        let secret = "test-jwt-secret-key-32-bytes-min";
        let wallet = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";

        let active_doc = McpHttpSessionDoc {
            session_id: "sess-ttl".to_string(),
            wallet: wallet.to_string(),
            created_at: firestore::FirestoreTimestamp(base_dt),
            last_seen_at: firestore::FirestoreTimestamp(base_dt),
            expires_at: Some(session_expires_at(&firestore::FirestoreTimestamp(base_dt))),
            pending_nonce: None,
            verified_wallet: Some(wallet.to_string()),
            verified_at: Some(firestore::FirestoreTimestamp(base_dt)),
            access_token: None,
        };

        // Valid just before 7d idle boundary.
        let before_idle = base_ts.saturating_add(SESSION_IDLE_TTL_SECS.saturating_sub(1));
        assert!(!is_session_expired_at(&active_doc, before_idle));
        assert!(resolve_or_refresh_session_jwt_at(
            &active_doc,
            Some(secret),
            u64::try_from(before_idle).expect("u64"),
        )
        .is_some());

        // Expired at exact 7d idle boundary -> blocks JWT refresh!
        let at_idle = base_ts.saturating_add(SESSION_IDLE_TTL_SECS);
        assert!(is_session_expired_at(&active_doc, at_idle));
        assert!(resolve_or_refresh_session_jwt_at(
            &active_doc,
            Some(secret),
            u64::try_from(at_idle).expect("u64"),
        )
        .is_none());

        // Even with fresh `last_seen_at` at day 29, hitting day 30 from `verified_at` expires!
        let day_29 = base_ts.saturating_add(2_505_600);
        let refreshed_doc = McpHttpSessionDoc {
            last_seen_at: firestore::FirestoreTimestamp(
                chrono::DateTime::from_timestamp(day_29, 0).expect("day29"),
            ),
            ..active_doc.clone()
        };
        assert!(!is_session_expired_at(&refreshed_doc, day_29));
        let at_abs = base_ts.saturating_add(SESSION_ABSOLUTE_TTL_SECS);
        assert!(is_session_expired_at(&refreshed_doc, at_abs));
        assert!(resolve_or_refresh_session_jwt_at(
            &refreshed_doc,
            Some(secret),
            u64::try_from(at_abs).expect("u64"),
        )
        .is_none());

        // Legacy doc without `verified_at` falls back to `created_at` for 30d absolute TTL.
        let legacy_doc = McpHttpSessionDoc {
            verified_at: None,
            last_seen_at: firestore::FirestoreTimestamp(
                chrono::DateTime::from_timestamp(day_29, 0).expect("day29"),
            ),
            ..active_doc
        };
        assert!(!is_session_expired_at(&legacy_doc, day_29));
        assert!(is_session_expired_at(&legacy_doc, at_abs));
    }

    #[tokio::test]
    async fn high07_refresh_preserves_verified_at_and_expired_sessions_fail_resolve_verified() {
        let secret = "test-jwt-secret-key-32-bytes-min";
        let wallet = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";
        let binding =
            McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.to_string()));

        // Insert a verified session verified 10 days ago, last seen 1 hour ago (active, not expired).
        let now = chrono::Utc::now();
        let ten_days_ago = now
            .checked_sub_signed(chrono::Duration::days(10))
            .expect("ten days ago");
        let one_hour_ago = now
            .checked_sub_signed(chrono::Duration::hours(1))
            .expect("one hour ago");
        {
            let mut map = binding.mem.lock().unwrap_or_else(|p| p.into_inner());
            map.insert(
                "sess-keep-v".to_string(),
                McpHttpSessionDoc {
                    session_id: "sess-keep-v".to_string(),
                    wallet: wallet.to_string(),
                    created_at: firestore::FirestoreTimestamp(ten_days_ago),
                    last_seen_at: firestore::FirestoreTimestamp(one_hour_ago),
                    expires_at: None,
                    pending_nonce: None,
                    verified_wallet: Some(wallet.to_string()),
                    verified_at: Some(firestore::FirestoreTimestamp(ten_days_ago)),
                    access_token: None,
                },
            );
            // Insert an expired session (> 7d idle).
            let eight_days_ago = now
                .checked_sub_signed(chrono::Duration::days(8))
                .expect("eight days ago");
            map.insert(
                "sess-idle-expired".to_string(),
                McpHttpSessionDoc {
                    session_id: "sess-idle-expired".to_string(),
                    wallet: wallet.to_string(),
                    created_at: firestore::FirestoreTimestamp(eight_days_ago),
                    last_seen_at: firestore::FirestoreTimestamp(eight_days_ago),
                    expires_at: Some(session_expires_at(&firestore::FirestoreTimestamp(
                        eight_days_ago,
                    ))),
                    pending_nonce: None,
                    verified_wallet: Some(wallet.to_string()),
                    verified_at: Some(firestore::FirestoreTimestamp(eight_days_ago)),
                    access_token: None,
                },
            );
        }

        // Triggering JWT refresh MUST preserve original `verified_at` (10 days ago)
        // and backfill `expires_at` to `verified_at + 30d` (F4-5)!
        let _ = binding
            .resolve_access_token("sess-keep-v")
            .await
            .expect("ok")
            .expect("fresh token");
        let kept_doc = binding
            .mem
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get("sess-keep-v")
            .cloned()
            .expect("doc present");
        let after_verified_at = kept_doc.verified_at.expect("verified_at preserved");
        assert_eq!(after_verified_at.0.timestamp(), ten_days_ago.timestamp());
        let backfilled_exp = kept_doc.expires_at.expect("expires_at backfilled");
        assert_eq!(
            backfilled_exp.0.timestamp(),
            ten_days_ago.timestamp() + SESSION_ABSOLUTE_TTL_SECS
        );

        // Idle-expired session fails both `resolve_verified` and `resolve_access_token`.
        assert!(binding
            .resolve_verified("sess-idle-expired")
            .await
            .is_none());
        assert!(binding
            .resolve_access_token("sess-idle-expired")
            .await
            .expect("ok")
            .is_none());
    }

    #[test]
    fn high08_redact_session_id_for_log_hashes_secrets_and_is_idempotent() {
        assert_eq!(redact_session_id_for_log(""), "");
        assert_eq!(redact_session_id_for_log("   "), "");
        assert_eq!(redact_session_id_for_log("bearer"), "bearer");
        let secret_sid = "mcp1.550e8400-e29b-41d4-a716-446655440000.deadbeefcafebabe";
        let redacted = redact_session_id_for_log(secret_sid);
        assert!(redacted.starts_with("sid_"));
        assert_eq!(redacted.len(), 16);
        assert_ne!(redacted, secret_sid);
        assert!(!redacted.contains("550e8400"));
        assert!(!redacted.contains("deadbeef"));
        // Deterministic & idempotent:
        assert_eq!(redact_session_id_for_log(secret_sid), redacted);
        assert_eq!(redact_session_id_for_log(&redacted), redacted);
    }

    #[tokio::test]
    async fn f4_5_and_f4_6_session_id_validation_and_30d_ttl_enforcement() {
        assert!(is_valid_session_id(
            "mcp1.550e8400-e29b-41d4-a716-446655440000.deadbeef"
        ));
        for bad in ["", "../other", "a/b", ".hidden", "trail.", "a..b", "a b"] {
            assert!(!is_valid_session_id(bad), "must reject {bad:?}");
        }
        assert!(!is_valid_session_id(&"x".repeat(161)));

        let wallet = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";
        let binding = McpSessionBinding::new_in_memory_for_test();
        assert!(binding.bind("../escape", wallet).await.is_err());
        assert!(binding.resolve("../escape").await.is_none());
        assert!(binding.resolve_verified("a/b").await.is_none());
        assert!(binding.resolve_access_token("a..b").await.is_err());

        // Stateful bind & bind_verified_with_token ALWAYS stamp 30-day `expires_at`.
        binding.bind("sess-ttl-bind", wallet).await.unwrap();
        let bound_doc = binding
            .mem
            .lock()
            .unwrap()
            .get("sess-ttl-bind")
            .cloned()
            .unwrap();
        let exp = bound_doc.expires_at.expect("bind must set expires_at");
        assert_eq!(
            exp.0.timestamp() - bound_doc.created_at.0.timestamp(),
            SESSION_ABSOLUTE_TTL_SECS
        );

        let vw = VerifiedWallet::new_for_test(wallet);
        binding
            .bind_verified_with_token("sess-ttl-jwt", &vw, "tok-1")
            .await
            .unwrap();
        let jwt_doc = binding
            .mem
            .lock()
            .unwrap()
            .get("sess-ttl-jwt")
            .cloned()
            .unwrap();
        let jwt_exp = jwt_doc
            .expires_at
            .expect("bind_verified_with_token must set expires_at");
        assert_eq!(
            jwt_exp.0.timestamp() - jwt_doc.created_at.0.timestamp(),
            SESSION_ABSOLUTE_TTL_SECS
        );
    }

    #[test]
    fn isa_mcp_1_bind_does_not_resurrect_idle_expired_or_brick_absolute_expired_session() {
        let t0 = chrono::DateTime::from_timestamp(1_795_000_000, 0).expect("valid ts");
        let wallet = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";
        let verified = McpHttpSessionDoc {
            session_id: "sid-isa-mcp-1".into(),
            wallet: wallet.into(),
            created_at: firestore::FirestoreTimestamp(t0),
            last_seen_at: firestore::FirestoreTimestamp(t0),
            expires_at: Some(session_expires_at(&firestore::FirestoreTimestamp(t0))),
            pending_nonce: Some("stale-nonce".into()),
            verified_wallet: Some(wallet.into()),
            verified_at: Some(firestore::FirestoreTimestamp(t0)),
            access_token: Some("stale-jwt".into()),
        };

        // (a) 7d+ idle-expired verified session (< 30d absolute) MUST NOT resurrect.
        let t_idle = t0 + chrono::Duration::days(8);
        assert!(is_session_expired_at(&verified, t_idle.timestamp()));
        let rebound_idle = build_bound_session_doc_with_nonce(
            Some(verified.clone()),
            "sid-isa-mcp-1",
            wallet,
            None,
            firestore::FirestoreTimestamp(t_idle),
        );
        assert!(
            rebound_idle.verified_wallet.is_none(),
            "idle-expired verification must NOT be resurrected by register_wallet"
        );
        assert!(rebound_idle.verified_at.is_none());
        assert!(rebound_idle.access_token.is_none());
        assert!(rebound_idle.pending_nonce.is_none());
        assert_eq!(
            rebound_idle.created_at,
            firestore::FirestoreTimestamp(t_idle)
        );
        assert_eq!(
            rebound_idle.last_seen_at,
            firestore::FirestoreTimestamp(t_idle)
        );
        assert_eq!(
            rebound_idle.expires_at,
            Some(session_expires_at(&firestore::FirestoreTimestamp(t_idle)))
        );
        assert!(!is_session_expired_at(&rebound_idle, t_idle.timestamp()));

        // (b) 30d+ absolute-expired session (even with fresh last_seen_at at day 29)
        // MUST reset cleanly to an unverified fresh session instead of staying bricked.
        let mut abs_expired = verified.clone();
        abs_expired.last_seen_at = firestore::FirestoreTimestamp(t0 + chrono::Duration::days(29));
        let t_abs = t0 + chrono::Duration::days(31);
        assert!(is_session_expired_at(&abs_expired, t_abs.timestamp()));
        let rebound_abs = build_bound_session_doc_with_nonce(
            Some(abs_expired),
            "sid-isa-mcp-1",
            wallet,
            Some("fresh-nonce"),
            firestore::FirestoreTimestamp(t_abs),
        );
        assert!(rebound_abs.verified_wallet.is_none());
        assert!(rebound_abs.verified_at.is_none());
        assert!(rebound_abs.access_token.is_none());
        assert_eq!(rebound_abs.pending_nonce.as_deref(), Some("fresh-nonce"));
        assert_eq!(rebound_abs.created_at, firestore::FirestoreTimestamp(t_abs));
        assert!(!is_session_expired_at(&rebound_abs, t_abs.timestamp()));

        // (c) Active non-expired same-wallet session (< 7d idle, < 30d absolute)
        // preserves existing verification as expected.
        let t_active = t0 + chrono::Duration::days(6);
        assert!(!is_session_expired_at(&verified, t_active.timestamp()));
        let rebound_active = build_bound_session_doc_with_nonce(
            Some(verified),
            "sid-isa-mcp-1",
            wallet,
            None,
            firestore::FirestoreTimestamp(t_active),
        );
        assert_eq!(rebound_active.verified_wallet.as_deref(), Some(wallet));
        assert_eq!(
            rebound_active.verified_at,
            Some(firestore::FirestoreTimestamp(t0))
        );
        assert_eq!(rebound_active.access_token.as_deref(), Some("stale-jwt"));
        assert_eq!(rebound_active.created_at, firestore::FirestoreTimestamp(t0));
        assert_eq!(
            rebound_active.last_seen_at,
            firestore::FirestoreTimestamp(t_active)
        );
    }

    #[tokio::test]
    async fn isa_mcp_1_async_rebind_blocks_idle_resurrection_jwt_mint_and_unbricks_abs_expiry() {
        let secret = "test-jwt-secret-key-32-bytes-min";
        let wallet = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY";
        let binding =
            McpSessionBinding::new_in_memory_for_test().with_jwt_secret(Some(secret.to_string()));
        let now = chrono::Utc::now();

        let eight_days_ago = now - chrono::Duration::days(8);
        let thirty_one_days_ago = now - chrono::Duration::days(31);
        {
            let mut map = binding.mem.lock().unwrap_or_else(|p| p.into_inner());
            map.insert(
                "sid-idle".into(),
                McpHttpSessionDoc {
                    session_id: "sid-idle".into(),
                    wallet: wallet.into(),
                    created_at: firestore::FirestoreTimestamp(eight_days_ago),
                    last_seen_at: firestore::FirestoreTimestamp(eight_days_ago),
                    expires_at: Some(session_expires_at(&firestore::FirestoreTimestamp(
                        eight_days_ago,
                    ))),
                    pending_nonce: Some("old-idle-nonce".into()),
                    verified_wallet: Some(wallet.into()),
                    verified_at: Some(firestore::FirestoreTimestamp(eight_days_ago)),
                    access_token: None,
                },
            );
            map.insert(
                "sid-abs".into(),
                McpHttpSessionDoc {
                    session_id: "sid-abs".into(),
                    wallet: wallet.into(),
                    created_at: firestore::FirestoreTimestamp(thirty_one_days_ago),
                    last_seen_at: firestore::FirestoreTimestamp(now - chrono::Duration::days(1)),
                    expires_at: Some(session_expires_at(&firestore::FirestoreTimestamp(
                        thirty_one_days_ago,
                    ))),
                    pending_nonce: Some("old-abs-nonce".into()),
                    verified_wallet: Some(wallet.into()),
                    verified_at: Some(firestore::FirestoreTimestamp(thirty_one_days_ago)),
                    access_token: None,
                },
            );
        }

        // Before rebind, expired sessions cannot resolve pending nonces or verification.
        assert!(binding.resolve_pending_nonce("sid-idle").await.is_none());
        assert!(binding.resolve_verified("sid-idle").await.is_none());

        // Calling bind (register_wallet) on the 8d idle-expired session MUST NOT resurrect
        // verification or allow resolve_access_token to mint a fresh JWT.
        binding.bind("sid-idle", wallet).await.unwrap();
        assert_eq!(binding.resolve("sid-idle").await.as_deref(), Some(wallet));
        assert!(binding.resolve_verified("sid-idle").await.is_none());
        assert!(binding
            .resolve_access_token("sid-idle")
            .await
            .unwrap()
            .is_none());

        // Calling set_pending_nonce (agent_verify_wallet challenge step) on the 31d
        // absolute-expired session MUST cleanly unbrick it for fresh verification.
        binding
            .set_pending_nonce("sid-abs", wallet, "fresh-challenge-nonce")
            .await
            .unwrap();
        assert_eq!(binding.resolve("sid-abs").await.as_deref(), Some(wallet));
        assert_eq!(
            binding.resolve_pending_nonce("sid-abs").await.as_deref(),
            Some("fresh-challenge-nonce")
        );
        assert!(binding.resolve_verified("sid-abs").await.is_none());
    }
}
