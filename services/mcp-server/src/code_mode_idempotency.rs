//! Durable cross-replica idempotency store for 1P `external_fetch` and 3P Streamable HTTP
//! MCP calls (`POST /v1/code/external-fetch`, `POST /v1/code/mcp-call`, and in-script calls).
//!
//! Fixes `#90-H1` (cross-replica concurrent TOCTOU + non-deterministic `run_id`),
//! `#90-H2` (egress RAM cache hit on an unsettled attempt delivering free paid output),
//! and `#90-H3` (pre-checking durable `Settled` replays BEFORE catalog/price checks,
//! reserving Prepaid USDC, or settling inline x402 `PAYMENT-SIGNATURE`).
//!
//! Fail-closed in production: non-test builds default to `Backend::Unavailable` (`503
//! idempotency_store_unavailable`) until explicitly wired with Firestore in `lib.rs`.

use super::code_mode_gateway::CodeMcpCallResponse;
use super::CodeExternalFetchResponse;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use firestore::errors::FirestoreError;
use firestore::{FirestoreDb, FirestoreTimestamp, FirestoreTransactionOptions};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Firestore collection storing cross-replica 1P/3P paid call idempotency state.
pub const MCP_CALL_IDEMPOTENCY_COLLECTION: &str = "mcp_call_idempotency";
/// Lease TTL for an active `in_flight` claim (`180s`, matching `EXTERNAL_RESERVATION_TTL_SECS`)
/// so legitimate 60s+ inline-402/egress/settle calls never overlap a reclaimed Attempt 2.
pub const MCP_IDEM_LEASE_SECS: i64 = 180;
/// Replay TTL for a durably `settled` response (5 minutes, matching egress cache).
pub const MCP_IDEM_TTL_SECS: i64 = 300;
/// Retry backoff schedule for `mark_settled_with_retry` (4 attempts).
const MARK_SETTLED_RETRY_BACKOFFS_MS: [u64; 4] = [0, 100, 300, 1_000];
/// Hard bound on entries retained in the test-only in-memory backend.
#[cfg(test)]
const MCP_IDEM_MEM_MAX_ENTRIES: usize = 4_096;

pub const STATUS_IN_FLIGHT: &str = "in_flight";
pub const STATUS_SETTLED: &str = "settled";
pub const STATUS_ABORTED: &str = "aborted";
pub const STATUS_SETTLEMENT_UNKNOWN: &str = "settlement_unknown";

/// Durable Firestore document tracking a single paid idempotency key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpCallIdempotencyDoc {
    pub status: String,
    pub request_hash: String,
    /// Secondary payload hash independent of mutable catalog fields (e.g., `(vendor_id,
    /// tool_name, arguments)` for 3P MCP so pre-catalog settled-replay lookups match
    /// before vendor price/catalog checks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_hash: Option<String>,
    pub claim_nonce: String,
    pub attempt: u64,
    pub ledger_settled: bool,
    /// Persisted reservation ID once Step 6 reserves Prepaid or settles inline 402;
    /// prevents blind Attempt-2 reclaim if a pod crashes between settle and `mark_settled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_reservation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_response_json: Option<String>,
    pub lease_expires_at: FirestoreTimestamp,
    pub expires_at: FirestoreTimestamp,
}

/// Outcome of a read-only pre-catalog settled replay lookup.
#[derive(Debug, Clone)]
pub enum SettledLookupOutcome<T> {
    NotSettled,
    Settled(Box<T>),
    Conflict,
}

/// Outcome of an atomic [`McpCallIdempotencyStore::claim_or_replay`] operation.
#[derive(Debug, Clone)]
pub enum IdempotencyClaimOutcome<T> {
    /// Caller acquired an exclusive in-flight lease for `attempt` (`>= 1`).
    Claimed { attempt: u64 },
    /// A prior attempt already settled in the prepaid ledger; replay cached response at `$0`.
    Settled(Box<T>),
    /// Another replica/request holds a live in-flight lease for the same payload.
    InFlight,
    /// A prior attempt had an ambiguous settlement/refund outcome (or crashed with an active
    /// reservation); fail closed rather than blindly double-charging on a new attempt.
    SettlementUnknown,
    /// Same idempotency key was already used with a different request payload.
    Conflict,
}

/// Result of a fenced [`McpCallIdempotencyStore::mark_settled_with_retry`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkSettledOutcome {
    Settled,
    FencedOut,
}

/// Active claim token held across a single claimed execution.
#[derive(Debug, Clone)]
pub struct IdemClaim {
    pub doc_id: String,
    pub claim_nonce: String,
    pub request_hash: String,
}

/// Classify Firestore transaction errors so retryable contention/transport codes use
/// `backoff::Error::transient` instead of aborting permanently on attempt 1.
pub fn classify_firestore_tx_error(err: FirestoreError) -> backoff::Error<FirestoreError> {
    let is_transient = match &err {
        FirestoreError::NetworkError(_) => true,
        FirestoreError::DatabaseError(db_err) => {
            db_err.retry_possible
                || matches!(
                    db_err.public.code.as_str(),
                    "Aborted"
                        | "Unavailable"
                        | "DeadlineExceeded"
                        | "ResourceExhausted"
                        | "Internal"
                        | "Cancelled"
                        | "CONNECTION_CLOSED"
                        | "CONNECTION_TIMEOUT"
                        | "CONNECTION_ERROR"
                )
        }
        _ => false,
    };
    if is_transient {
        backoff::Error::transient(err)
    } else {
        backoff::Error::Permanent(err)
    }
}

/// Length-prefixed SHA-256 hex digest preventing tuple concatenation collisions
/// (mirroring `inbox/delivery.rs::digest`).
fn length_prefixed_sha256_hex(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hex::encode(hash.finalize())
}

/// Compute the deterministic Firestore document ID for a 3P MCP idempotency key.
pub fn compute_doc_id(
    wallet: &str,
    vendor_id: &str,
    tool_name: &str,
    idempotency_key: &str,
) -> String {
    length_prefixed_sha256_hex(&[
        "mcp-call-idem-v1",
        wallet,
        vendor_id,
        tool_name,
        idempotency_key,
    ])
}

/// Compute the deterministic Firestore document ID for a 1P `external_fetch` idempotency key.
/// Scoped to the 3-tuple `(wallet, provider_id, idempotency_key)` (matching
/// `mcp-external-egress/src/router.rs`) while `method` and `path` live inside `request_hash`,
/// so reusing the same key across different paths or methods returns `409 idempotency_conflict`
/// in Step 2.5 BEFORE touching Prepaid reserves or inline-402 settlement.
pub fn compute_external_fetch_doc_id(
    wallet: &str,
    provider_id: &str,
    idempotency_key: &str,
) -> String {
    length_prefixed_sha256_hex(&["ext-fetch-idem-v1", wallet, provider_id, idempotency_key])
}

/// Recursively canonicalize JSON values by sorting object keys deterministically
/// so semantically identical JSON objects always hash to the same digest.
fn canonicalize_json(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut sorted: BTreeMap<&String, serde_json::Value> = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k, canonicalize_json(v));
            }
            let mut out = serde_json::Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k.clone(), v);
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(canonicalize_json).collect())
        }
        other => other.clone(),
    }
}

fn sha256_canonical_json(value: &serde_json::Value) -> String {
    let encoded = serde_json::to_string(value).unwrap_or_default();
    let mut hash = Sha256::new();
    hash.update(encoded.as_bytes());
    hex::encode(hash.finalize())
}

/// Compute the pre-catalog payload hash over `(vendor_id, tool_name, arguments)` for 3P MCP.
pub fn compute_mcp_payload_hash(
    vendor_id: &str,
    tool_name: &str,
    arguments: &serde_json::Value,
) -> String {
    let canonical = serde_json::json!({
        "arguments": canonicalize_json(arguments),
        "tool_name": tool_name,
        "vendor_id": vendor_id,
    });
    sha256_canonical_json(&canonical)
}

/// Compute the full 3P MCP request hash over `(endpoint_url, vendor_id, tool_name, arguments)`
/// (matching `mcp-external-egress/src/mcp_bridge.rs`).
pub fn compute_mcp_request_hash(
    endpoint_url: &str,
    vendor_id: &str,
    tool_name: &str,
    arguments: &serde_json::Value,
) -> String {
    let canonical = serde_json::json!({
        "arguments": canonicalize_json(arguments),
        "endpoint_url": endpoint_url.trim(),
        "tool_name": tool_name,
        "vendor_id": vendor_id,
    });
    sha256_canonical_json(&canonical)
}

/// Compute the canonical SHA-256 request hash for a 1P `external_fetch` call over
/// `(provider_id, method, path, query, body, normalized_headers)` where header names are
/// trimmed/lowercased and header values trimmed so `Accept` vs `accept` hash identically.
pub fn compute_external_fetch_request_hash(
    provider_id: &str,
    method: &str,
    path: &str,
    query: &BTreeMap<String, String>,
    body: Option<&serde_json::Value>,
    headers: &BTreeMap<String, String>,
) -> String {
    let normalized_headers: BTreeMap<String, String> = headers
        .iter()
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let canonical = serde_json::json!({
        "body": body.map(canonicalize_json),
        "headers": normalized_headers,
        "method": method,
        "path": path,
        "provider_id": provider_id,
        "query": query,
    });
    sha256_canonical_json(&canonical)
}

/// Normalize a settled 3P MCP response for durable `$0` replay caching.
pub fn normalize_mcp_replay_response(response: &CodeMcpCallResponse) -> CodeMcpCallResponse {
    let mut cached = response.clone();
    cached.actual_cost_micro_usdc = 0;
    cached.protocol_fee_micro_usdc = 0;
    cached.vendor_net_micro_usdc = 0;
    cached.refunded_micro_usdc = 0;
    cached.latency_ms = 0;
    cached.idempotent_replay = true;
    cached
}

/// Normalize a settled 1P `external_fetch` response for durable `$0` replay caching.
pub fn normalize_external_fetch_replay_response(
    response: &CodeExternalFetchResponse,
) -> CodeExternalFetchResponse {
    let mut cached = response.clone();
    cached.actual_cost_micro_usdc = 0;
    cached.refunded_micro_usdc = 0;
    cached.latency_ms = 0;
    cached
}

/// Pure state transition for `claim_or_replay`, shared verbatim between Firestore
/// transactions and the test-only in-memory backend so both have identical semantics.
fn evaluate_claim<T: DeserializeOwned>(
    existing: Option<&McpCallIdempotencyDoc>,
    request_hash: &str,
    payload_hash: Option<&str>,
    claim_nonce: &str,
    now: DateTime<Utc>,
) -> Result<(IdempotencyClaimOutcome<T>, Option<McpCallIdempotencyDoc>), String> {
    if let Some(doc) = existing {
        if doc.status == STATUS_SETTLED && doc.ledger_settled && doc.expires_at.0 > now {
            let matches_payload = doc.request_hash == request_hash
                || payload_hash.is_some_and(|ph| doc.payload_hash.as_deref() == Some(ph));
            if !matches_payload {
                return Ok((IdempotencyClaimOutcome::Conflict, None));
            }
            let Some(ref raw_json) = doc.settled_response_json else {
                return Err("settled idempotency record missing cached response".to_string());
            };
            let resp: T = serde_json::from_str(raw_json)
                .map_err(|e| format!("corrupt settled idempotency response JSON: {e}"))?;
            return Ok((IdempotencyClaimOutcome::Settled(Box::new(resp)), None));
        }

        if doc.status == STATUS_SETTLEMENT_UNKNOWN && doc.expires_at.0 > now {
            if doc.request_hash != request_hash {
                return Ok((IdempotencyClaimOutcome::Conflict, None));
            }
            return Ok((IdempotencyClaimOutcome::SettlementUnknown, None));
        }

        if doc.status == STATUS_IN_FLIGHT {
            if doc.lease_expires_at.0 > now {
                if doc.request_hash != request_hash {
                    return Ok((IdempotencyClaimOutcome::Conflict, None));
                }
                return Ok((IdempotencyClaimOutcome::InFlight, None));
            }
            // Lease expired, but a reservation was already recorded and the TTL window
            // has not yet elapsed -> fail closed instead of blindly double-charging!
            if doc.active_reservation_id.is_some() && doc.expires_at.0 > now {
                if doc.request_hash != request_hash {
                    return Ok((IdempotencyClaimOutcome::Conflict, None));
                }
                return Ok((IdempotencyClaimOutcome::SettlementUnknown, None));
            }
        }
    }

    let attempt = existing.map(|d| d.attempt).unwrap_or(0).saturating_add(1);
    let lease_expires_at = FirestoreTimestamp(
        now.checked_add_signed(ChronoDuration::seconds(MCP_IDEM_LEASE_SECS))
            .unwrap_or(now),
    );
    let expires_at = FirestoreTimestamp(
        now.checked_add_signed(ChronoDuration::seconds(MCP_IDEM_TTL_SECS))
            .unwrap_or(now),
    );
    let new_doc = McpCallIdempotencyDoc {
        status: STATUS_IN_FLIGHT.to_string(),
        request_hash: request_hash.to_string(),
        payload_hash: payload_hash.map(str::to_string),
        claim_nonce: claim_nonce.to_string(),
        attempt,
        ledger_settled: false,
        active_reservation_id: None,
        settled_response_json: None,
        lease_expires_at,
        expires_at,
    };
    Ok((IdempotencyClaimOutcome::Claimed { attempt }, Some(new_doc)))
}

enum Backend {
    Firestore(Arc<FirestoreDb>),
    Unavailable,
    #[cfg(test)]
    InMemory {
        docs: tokio::sync::Mutex<HashMap<String, McpCallIdempotencyDoc>>,
        fail_record_reservation: AtomicBool,
        settled_lookup_calls: AtomicUsize,
    },
}

/// Durable cross-replica idempotency store backed by Firestore transactions in production.
/// Production builds fail closed (`Unavailable` -> `503 idempotency_store_unavailable`) unless
/// wired with Firestore; unit tests (`#[cfg(test)]`) may use the bounded in-memory backend.
pub struct McpCallIdempotencyStore {
    backend: Backend,
}

impl McpCallIdempotencyStore {
    pub fn unavailable() -> Self {
        Self {
            backend: Backend::Unavailable,
        }
    }

    pub fn with_firestore(db: Arc<FirestoreDb>) -> Self {
        Self {
            backend: Backend::Firestore(db),
        }
    }

    #[cfg(test)]
    pub fn new_in_memory() -> Self {
        Self {
            backend: Backend::InMemory {
                docs: tokio::sync::Mutex::new(HashMap::new()),
                fail_record_reservation: AtomicBool::new(false),
                settled_lookup_calls: AtomicUsize::new(0),
            },
        }
    }

    #[cfg(test)]
    pub fn settled_lookup_count_for_test(&self) -> usize {
        if let Backend::InMemory {
            settled_lookup_calls,
            ..
        } = &self.backend
        {
            settled_lookup_calls.load(Ordering::SeqCst)
        } else {
            0
        }
    }

    #[cfg(test)]
    pub fn set_fail_record_reservation_for_test(&self, fail: bool) {
        if let Backend::InMemory {
            fail_record_reservation,
            ..
        } = &self.backend
        {
            fail_record_reservation.store(fail, Ordering::SeqCst);
        }
    }

    pub fn default_for_runtime() -> Self {
        #[cfg(test)]
        {
            Self::new_in_memory()
        }
        #[cfg(not(test))]
        {
            Self::unavailable()
        }
    }

    /// Pre-catalog / pre-reserve read-only check for an existing durably `Settled` replay.
    /// Allows `$0` replays to succeed even if a vendor raised its price above
    /// `max_cost_micro_usdc` or a wallet's Prepaid balance dropped to `0`.
    pub async fn lookup_settled_replay<T: DeserializeOwned>(
        &self,
        doc_id: &str,
        payload_hash: &str,
        now: DateTime<Utc>,
    ) -> Result<SettledLookupOutcome<T>, String> {
        let existing: Option<McpCallIdempotencyDoc> = match &self.backend {
            Backend::Unavailable => {
                return Err("durable idempotency store is not configured".to_string());
            }
            Backend::Firestore(db) => db
                .fluent()
                .select()
                .by_id_in(MCP_CALL_IDEMPOTENCY_COLLECTION)
                .obj()
                .one(doc_id)
                .await
                .map_err(|e| format!("firestore idempotency settled lookup failed: {e}"))?,
            #[cfg(test)]
            Backend::InMemory {
                docs,
                settled_lookup_calls,
                ..
            } => {
                settled_lookup_calls.fetch_add(1, Ordering::SeqCst);
                docs.lock().await.get(doc_id).cloned()
            }
        };

        let Some(doc) = existing else {
            return Ok(SettledLookupOutcome::NotSettled);
        };
        if doc.status == STATUS_SETTLED && doc.ledger_settled && doc.expires_at.0 > now {
            let stored_payload = doc.payload_hash.as_deref().unwrap_or(&doc.request_hash);
            if stored_payload != payload_hash {
                return Ok(SettledLookupOutcome::Conflict);
            }
            let Some(ref raw_json) = doc.settled_response_json else {
                return Err("settled idempotency record missing cached response".to_string());
            };
            let resp: T = serde_json::from_str(raw_json)
                .map_err(|e| format!("corrupt settled idempotency response JSON: {e}"))?;
            return Ok(SettledLookupOutcome::Settled(Box::new(resp)));
        }
        Ok(SettledLookupOutcome::NotSettled)
    }

    /// Atomically claim an exclusive in-flight lease OR return an existing durable
    /// `Settled` replay / `InFlight` / `SettlementUnknown` / `Conflict` outcome.
    pub async fn claim_or_replay<T: DeserializeOwned + Send + 'static>(
        &self,
        doc_id: &str,
        request_hash: &str,
        payload_hash: Option<&str>,
        claim_nonce: &str,
        now: DateTime<Utc>,
    ) -> Result<IdempotencyClaimOutcome<T>, String> {
        match &self.backend {
            Backend::Unavailable => Err("durable idempotency store is not configured".to_string()),
            Backend::Firestore(db) => {
                let doc_id_owned = doc_id.to_string();
                let req_hash_owned = request_hash.to_string();
                let payload_hash_owned = payload_hash.map(str::to_string);
                let nonce_owned = claim_nonce.to_string();
                let outcome = db
                    .run_transaction_with_options::<_, _, FirestoreError>(
                        |tx_db, tx| {
                            let doc_id = doc_id_owned.clone();
                            let request_hash = req_hash_owned.clone();
                            let payload_hash = payload_hash_owned.clone();
                            let claim_nonce = nonce_owned.clone();
                            Box::pin(async move {
                                let existing: Option<McpCallIdempotencyDoc> = tx_db
                                    .fluent()
                                    .select()
                                    .by_id_in(MCP_CALL_IDEMPOTENCY_COLLECTION)
                                    .obj()
                                    .one(&doc_id)
                                    .await
                                    .map_err(classify_firestore_tx_error)?;
                                let (outcome, to_write) = match evaluate_claim::<T>(
                                    existing.as_ref(),
                                    &request_hash,
                                    payload_hash.as_deref(),
                                    &claim_nonce,
                                    now,
                                ) {
                                    Ok(pair) => pair,
                                    Err(msg) => {
                                        return Err(backoff::Error::Permanent(
                                            FirestoreError::DataConflictError(
                                                firestore::errors::FirestoreDataConflictError::new(
                                                    firestore::errors::FirestoreErrorPublicGenericDetails::new(
                                                        "corrupt_idempotency_record".into(),
                                                    ),
                                                    msg,
                                                ),
                                            ),
                                        ));
                                    }
                                };
                                if let Some(new_doc) = to_write {
                                    tx_db
                                        .fluent()
                                        .update()
                                        .in_col(MCP_CALL_IDEMPOTENCY_COLLECTION)
                                        .document_id(&doc_id)
                                        .object(&new_doc)
                                        .add_to_transaction(tx)
                                        .map_err(classify_firestore_tx_error)?;
                                }
                                Ok(outcome)
                            })
                        },
                        FirestoreTransactionOptions::new()
                            .with_max_elapsed_time(ChronoDuration::seconds(10)),
                    )
                    .await
                    .map_err(|e| format!("firestore idempotency claim failed: {e}"))?;
                Ok(outcome)
            }
            #[cfg(test)]
            Backend::InMemory { docs, .. } => {
                let mut guard = docs.lock().await;
                if guard.len() >= MCP_IDEM_MEM_MAX_ENTRIES && !guard.contains_key(doc_id) {
                    guard.retain(|_, v| {
                        (v.status == STATUS_IN_FLIGHT && v.lease_expires_at.0 > now)
                            || (matches!(
                                v.status.as_str(),
                                STATUS_SETTLED | STATUS_SETTLEMENT_UNKNOWN
                            ) && v.expires_at.0 > now)
                    });
                }
                if guard.len() >= MCP_IDEM_MEM_MAX_ENTRIES && !guard.contains_key(doc_id) {
                    if let Some(oldest_key) = guard
                        .iter()
                        .filter(|(_, v)| v.status != STATUS_IN_FLIGHT)
                        .min_by_key(|(_, v)| v.expires_at.0)
                        .map(|(k, _)| k.clone())
                    {
                        guard.remove(&oldest_key);
                    }
                }
                let existing = guard.get(doc_id);
                let (outcome, to_write) =
                    evaluate_claim::<T>(existing, request_hash, payload_hash, claim_nonce, now)?;
                if let Some(new_doc) = to_write {
                    guard.insert(doc_id.to_string(), new_doc);
                }
                Ok(outcome)
            }
        }
    }

    /// Fenced write recording `active_reservation_id` immediately after Prepaid reservation
    /// or inline-402 settlement succeeds so a crash before `mark_settled` never permits blind
    /// Attempt-2 double-billing.
    pub async fn record_reservation(
        &self,
        doc_id: &str,
        claim_nonce: &str,
        request_hash: &str,
        reservation_id: &str,
    ) -> Result<(), String> {
        match &self.backend {
            Backend::Unavailable => Err("durable idempotency store is not configured".to_string()),
            Backend::Firestore(db) => {
                let doc_id_owned = doc_id.to_string();
                let nonce_owned = claim_nonce.to_string();
                let req_hash_owned = request_hash.to_string();
                let res_id_owned = reservation_id.to_string();
                db.run_transaction_with_options::<_, _, FirestoreError>(
                    |tx_db, tx| {
                        let doc_id = doc_id_owned.clone();
                        let claim_nonce = nonce_owned.clone();
                        let request_hash = req_hash_owned.clone();
                        let res_id = res_id_owned.clone();
                        Box::pin(async move {
                            let existing: Option<McpCallIdempotencyDoc> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(MCP_CALL_IDEMPOTENCY_COLLECTION)
                                .obj()
                                .one(&doc_id)
                                .await
                                .map_err(classify_firestore_tx_error)?;
                            if let Some(mut doc) = existing {
                                if doc.status == STATUS_IN_FLIGHT
                                    && doc.claim_nonce == claim_nonce
                                    && doc.request_hash == request_hash
                                {
                                    doc.active_reservation_id = Some(res_id);
                                    tx_db
                                        .fluent()
                                        .update()
                                        .in_col(MCP_CALL_IDEMPOTENCY_COLLECTION)
                                        .document_id(&doc_id)
                                        .object(&doc)
                                        .add_to_transaction(tx)
                                        .map_err(classify_firestore_tx_error)?;
                                }
                            }
                            Ok(())
                        })
                    },
                    FirestoreTransactionOptions::new()
                        .with_max_elapsed_time(ChronoDuration::seconds(10)),
                )
                .await
                .map_err(|e| format!("firestore idempotency record_reservation failed: {e}"))?;
                Ok(())
            }
            #[cfg(test)]
            Backend::InMemory {
                docs,
                fail_record_reservation,
                ..
            } => {
                if fail_record_reservation.load(Ordering::SeqCst) {
                    return Err("injected record_reservation store failure".to_string());
                }
                let mut guard = docs.lock().await;
                if let Some(doc) = guard.get_mut(doc_id) {
                    if doc.status == STATUS_IN_FLIGHT
                        && doc.claim_nonce == claim_nonce
                        && doc.request_hash == request_hash
                    {
                        doc.active_reservation_id = Some(reservation_id.to_string());
                    }
                }
                Ok(())
            }
        }
    }

    async fn mark_settled_once(
        &self,
        doc_id: &str,
        claim_nonce: &str,
        request_hash: &str,
        cached_json: &str,
        now: DateTime<Utc>,
    ) -> Result<MarkSettledOutcome, String> {
        let new_expiry = FirestoreTimestamp(
            now.checked_add_signed(ChronoDuration::seconds(MCP_IDEM_TTL_SECS))
                .unwrap_or(now),
        );

        match &self.backend {
            Backend::Unavailable => Err("durable idempotency store is not configured".to_string()),
            Backend::Firestore(db) => {
                let doc_id_owned = doc_id.to_string();
                let nonce_owned = claim_nonce.to_string();
                let req_hash_owned = request_hash.to_string();
                let json_owned = cached_json.to_string();
                let outcome = db
                    .run_transaction_with_options::<_, _, FirestoreError>(
                        |tx_db, tx| {
                            let doc_id = doc_id_owned.clone();
                            let claim_nonce = nonce_owned.clone();
                            let request_hash = req_hash_owned.clone();
                            let json = json_owned.clone();
                            let expiry = new_expiry.clone();
                            Box::pin(async move {
                                let existing: Option<McpCallIdempotencyDoc> = tx_db
                                    .fluent()
                                    .select()
                                    .by_id_in(MCP_CALL_IDEMPOTENCY_COLLECTION)
                                    .obj()
                                    .one(&doc_id)
                                    .await
                                    .map_err(classify_firestore_tx_error)?;
                                let Some(mut doc) = existing else {
                                    return Ok(MarkSettledOutcome::FencedOut);
                                };
                                if doc.status == STATUS_SETTLED
                                    && doc.ledger_settled
                                    && doc.claim_nonce == claim_nonce
                                    && doc.request_hash == request_hash
                                {
                                    return Ok(MarkSettledOutcome::Settled);
                                }
                                if doc.status != STATUS_IN_FLIGHT
                                    || doc.claim_nonce != claim_nonce
                                    || doc.request_hash != request_hash
                                {
                                    return Ok(MarkSettledOutcome::FencedOut);
                                }
                                doc.status = STATUS_SETTLED.to_string();
                                doc.ledger_settled = true;
                                doc.active_reservation_id = None;
                                doc.settled_response_json = Some(json);
                                doc.expires_at = expiry;
                                tx_db
                                    .fluent()
                                    .update()
                                    .in_col(MCP_CALL_IDEMPOTENCY_COLLECTION)
                                    .document_id(&doc_id)
                                    .object(&doc)
                                    .add_to_transaction(tx)
                                    .map_err(classify_firestore_tx_error)?;
                                Ok(MarkSettledOutcome::Settled)
                            })
                        },
                        FirestoreTransactionOptions::new()
                            .with_max_elapsed_time(ChronoDuration::seconds(10)),
                    )
                    .await
                    .map_err(|e| format!("firestore idempotency mark_settled failed: {e}"))?;
                Ok(outcome)
            }
            #[cfg(test)]
            Backend::InMemory { docs, .. } => {
                let mut guard = docs.lock().await;
                let Some(doc) = guard.get_mut(doc_id) else {
                    return Ok(MarkSettledOutcome::FencedOut);
                };
                if doc.status == STATUS_SETTLED
                    && doc.ledger_settled
                    && doc.claim_nonce == claim_nonce
                    && doc.request_hash == request_hash
                {
                    return Ok(MarkSettledOutcome::Settled);
                }
                if doc.status != STATUS_IN_FLIGHT
                    || doc.claim_nonce != claim_nonce
                    || doc.request_hash != request_hash
                {
                    return Ok(MarkSettledOutcome::FencedOut);
                }
                doc.status = STATUS_SETTLED.to_string();
                doc.ledger_settled = true;
                doc.active_reservation_id = None;
                doc.settled_response_json = Some(cached_json.to_string());
                doc.expires_at = new_expiry;
                Ok(MarkSettledOutcome::Settled)
            }
        }
    }

    /// Atomically mark a claimed idempotency key durably `settled` ONLY AFTER ledger
    /// settlement succeeds, fenced strictly on `(STATUS_IN_FLIGHT, claim_nonce, request_hash)`,
    /// with bounded exponential backoff retries (4 attempts).
    pub async fn mark_settled_with_retry<T: Serialize>(
        &self,
        doc_id: &str,
        claim_nonce: &str,
        request_hash: &str,
        normalized_replay: &T,
        now: DateTime<Utc>,
    ) -> Result<MarkSettledOutcome, String> {
        let cached_json = serde_json::to_string(normalized_replay)
            .map_err(|e| format!("failed to serialize settled replay response: {e}"))?;
        let mut last_err = String::new();
        for (idx, delay_ms) in MARK_SETTLED_RETRY_BACKOFFS_MS.iter().copied().enumerate() {
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            match self
                .mark_settled_once(doc_id, claim_nonce, request_hash, &cached_json, now)
                .await
            {
                Ok(outcome) => {
                    if outcome == MarkSettledOutcome::FencedOut {
                        tracing::warn!(
                            service = "mcp-server",
                            doc_id = %doc_id,
                            "fenced out of mark_settled (claim_nonce/request_hash/status changed)"
                        );
                    }
                    return Ok(outcome);
                }
                Err(err) => {
                    last_err = err;
                    if idx.saturating_add(1) == MARK_SETTLED_RETRY_BACKOFFS_MS.len() {
                        tracing::error!(
                            service = "mcp-server",
                            doc_id = %doc_id,
                            attempts = MARK_SETTLED_RETRY_BACKOFFS_MS.len(),
                            error = %last_err,
                            "CRITICAL: mark_settled failed after all retries; ledger is already settled"
                        );
                    }
                }
            }
        }
        Err(last_err)
    }

    /// Fenced abort: marks an `in_flight` claim `aborted` ONLY when Step 6 never reserved
    /// OR `refund_prepaid_with_retry` affirmatively confirmed `Refunded`. Never overwrites
    /// `settled`, `settlement_unknown`, or a newer `claim_nonce`.
    pub async fn mark_aborted(&self, doc_id: &str, claim_nonce: &str) {
        self.transition_inflight_status(doc_id, claim_nonce, STATUS_ABORTED, true, None)
            .await;
    }

    /// Fenced fail-closed marker: records `settlement_unknown` when settlement failed/was
    /// ambiguous or refund was NOT affirmatively confirmed, extending `expires_at` to a full
    /// `MCP_IDEM_TTL_SECS` (`300s`) from the ambiguous settlement event so retries cannot
    /// blindly double-charge.
    pub async fn mark_settlement_unknown(&self, doc_id: &str, claim_nonce: &str) {
        self.mark_settlement_unknown_at(doc_id, claim_nonce, Utc::now())
            .await;
    }

    pub async fn mark_settlement_unknown_at(
        &self,
        doc_id: &str,
        claim_nonce: &str,
        now: DateTime<Utc>,
    ) {
        let min_expiry = now
            .checked_add_signed(ChronoDuration::seconds(MCP_IDEM_TTL_SECS))
            .unwrap_or(now);
        self.transition_inflight_status(
            doc_id,
            claim_nonce,
            STATUS_SETTLEMENT_UNKNOWN,
            false,
            Some(min_expiry),
        )
        .await;
    }

    async fn transition_inflight_status(
        &self,
        doc_id: &str,
        claim_nonce: &str,
        target_status: &'static str,
        clear_reservation: bool,
        extend_expires_at: Option<DateTime<Utc>>,
    ) {
        match &self.backend {
            Backend::Unavailable => {}
            Backend::Firestore(db) => {
                let doc_id_owned = doc_id.to_string();
                let nonce_owned = claim_nonce.to_string();
                let res = db
                    .run_transaction_with_options::<_, _, FirestoreError>(
                        |tx_db, tx| {
                            let doc_id = doc_id_owned.clone();
                            let claim_nonce = nonce_owned.clone();
                            Box::pin(async move {
                                let existing: Option<McpCallIdempotencyDoc> = tx_db
                                    .fluent()
                                    .select()
                                    .by_id_in(MCP_CALL_IDEMPOTENCY_COLLECTION)
                                    .obj()
                                    .one(&doc_id)
                                    .await
                                    .map_err(classify_firestore_tx_error)?;
                                if let Some(mut doc) = existing {
                                    if doc.status == STATUS_IN_FLIGHT
                                        && doc.claim_nonce == claim_nonce
                                    {
                                        doc.status = target_status.to_string();
                                        if clear_reservation {
                                            doc.active_reservation_id = None;
                                        }
                                        if let Some(min_exp) = extend_expires_at {
                                            if min_exp > doc.expires_at.0 {
                                                doc.expires_at = FirestoreTimestamp(min_exp);
                                            }
                                        }
                                        tx_db
                                            .fluent()
                                            .update()
                                            .in_col(MCP_CALL_IDEMPOTENCY_COLLECTION)
                                            .document_id(&doc_id)
                                            .object(&doc)
                                            .add_to_transaction(tx)
                                            .map_err(classify_firestore_tx_error)?;
                                    }
                                }
                                Ok(())
                            })
                        },
                        FirestoreTransactionOptions::new()
                            .with_max_elapsed_time(ChronoDuration::seconds(10)),
                    )
                    .await;
                if let Err(err) = res {
                    tracing::warn!(
                        service = "mcp-server",
                        doc_id = %doc_id,
                        target_status,
                        error = %err,
                        "failed to transition idempotency claim status"
                    );
                }
            }
            #[cfg(test)]
            Backend::InMemory { docs, .. } => {
                let mut guard = docs.lock().await;
                if let Some(doc) = guard.get_mut(doc_id) {
                    if doc.status == STATUS_IN_FLIGHT && doc.claim_nonce == claim_nonce {
                        doc.status = target_status.to_string();
                        if clear_reservation {
                            doc.active_reservation_id = None;
                        }
                        if let Some(min_exp) = extend_expires_at {
                            if min_exp > doc.expires_at.0 {
                                doc.expires_at = FirestoreTimestamp(min_exp);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_response() -> CodeMcpCallResponse {
        CodeMcpCallResponse {
            ok: true,
            vendor_id: "lean-oracle".into(),
            tool_name: "suggest_tactic".into(),
            result: serde_json::value::RawValue::from_string(
                r#"{"structuredContent":{"tactic":"omega"}}"#.to_string(),
            )
            .expect("valid raw json"),
            bytes_read: 42,
            latency_ms: 15,
            reservation_id: "res-1".into(),
            reserved_micro_usdc: 10_000,
            actual_cost_micro_usdc: 10_000,
            protocol_fee_micro_usdc: 1_500,
            vendor_net_micro_usdc: 8_500,
            refunded_micro_usdc: 0,
            available_micro_usdc: 240_000,
            bucket: "prepaid_x402_usdc".into(),
            caller_tier: "wallet_verified".into(),
            vendor_payout_wallet: "0x1111111111111111111111111111111111111111".into(),
            explorer_url: None,
            idempotent_replay: false,
            untrusted_data: true,
        }
    }

    #[test]
    fn canonical_request_hash_includes_endpoint_and_is_key_order_independent() {
        let h1 = compute_mcp_request_hash(
            "https://oracle.example.com/mcp",
            "lean-oracle",
            "suggest_tactic",
            &serde_json::json!({ "b": 1, "a": { "y": 2, "x": 3 } }),
        );
        let h2 = compute_mcp_request_hash(
            "https://oracle.example.com/mcp",
            "lean-oracle",
            "suggest_tactic",
            &serde_json::json!({ "a": { "x": 3, "y": 2 }, "b": 1 }),
        );
        let h3 = compute_mcp_request_hash(
            "https://other.example.com/mcp",
            "lean-oracle",
            "suggest_tactic",
            &serde_json::json!({ "a": { "x": 3, "y": 2 }, "b": 1 }),
        );
        assert_eq!(h1, h2);
        assert_ne!(h1, h3, "endpoint_url change must change request_hash");

        assert_ne!(
            compute_doc_id("ab", "c", "t", "k"),
            compute_doc_id("a", "bc", "t", "k")
        );
        assert_ne!(
            compute_external_fetch_doc_id("ab", "c", "k"),
            compute_external_fetch_doc_id("a", "bc", "k")
        );
    }

    #[test]
    fn firestore_tx_error_classifier_maps_retryable_to_transient_and_fatal_to_permanent() {
        for status in [
            gcloud_sdk::tonic::Status::aborted("contention"),
            gcloud_sdk::tonic::Status::unavailable("backend blip"),
            gcloud_sdk::tonic::Status::deadline_exceeded("timeout"),
            gcloud_sdk::tonic::Status::resource_exhausted("quota"),
            gcloud_sdk::tonic::Status::internal("internal"),
        ] {
            let classified = classify_firestore_tx_error(FirestoreError::from(status));
            assert!(
                matches!(classified, backoff::Error::Transient { .. }),
                "expected Transient for retryable Firestore error, got {classified:?}"
            );
        }

        for status in [
            gcloud_sdk::tonic::Status::invalid_argument("bad doc"),
            gcloud_sdk::tonic::Status::permission_denied("iam"),
            gcloud_sdk::tonic::Status::failed_precondition("precond"),
        ] {
            let classified = classify_firestore_tx_error(FirestoreError::from(status));
            assert!(
                matches!(classified, backoff::Error::Permanent(_)),
                "expected Permanent for non-retryable Firestore error, got {classified:?}"
            );
        }
    }

    #[tokio::test]
    async fn unavailable_backend_fails_closed_for_production_safety() {
        let store = McpCallIdempotencyStore::unavailable();
        let now = Utc::now();
        assert!(store
            .lookup_settled_replay::<CodeMcpCallResponse>("doc", "h", now)
            .await
            .is_err());
        assert!(store
            .claim_or_replay::<CodeMcpCallResponse>("doc", "h", None, "n1", now)
            .await
            .is_err());
        assert!(store
            .record_reservation("doc", "n1", "h", "res-1")
            .await
            .is_err());
    }

    #[tokio::test]
    async fn mark_settled_fencing_rejects_stale_attempt_after_lease_expiry_with_different_payload()
    {
        let store = McpCallIdempotencyStore::new_in_memory();
        let doc_id = compute_doc_id("w1", "v1", "t1", "k-fence");
        let h1 = compute_mcp_request_hash(
            "https://v1/mcp",
            "v1",
            "t1",
            &serde_json::json!({ "q": "1" }),
        );
        let h2 = compute_mcp_request_hash(
            "https://v1/mcp",
            "v1",
            "t1",
            &serde_json::json!({ "q": "2" }),
        );
        let t0 = Utc::now();

        // Attempt 1 claims with h1 / nonce n1 (never records reservation, stalls past 180s lease).
        match store
            .claim_or_replay::<CodeMcpCallResponse>(&doc_id, &h1, None, "n1", t0)
            .await
            .unwrap()
        {
            IdempotencyClaimOutcome::Claimed { attempt } => assert_eq!(attempt, 1),
            other => panic!("expected Claimed(1), got {other:?}"),
        }

        // After 180s lease expiry (with no recorded reservation), Attempt 2 claims with h2 / nonce n2.
        let t_after_lease = t0
            .checked_add_signed(ChronoDuration::seconds(
                MCP_IDEM_LEASE_SECS.saturating_add(1),
            ))
            .unwrap();
        match store
            .claim_or_replay::<CodeMcpCallResponse>(&doc_id, &h2, None, "n2", t_after_lease)
            .await
            .unwrap()
        {
            IdempotencyClaimOutcome::Claimed { attempt } => assert_eq!(attempt, 2),
            other => panic!("expected Claimed(2), got {other:?}"),
        }

        // Stale Attempt 1 wakes up and tries mark_settled with (n1, h1) -> MUST BE FENCED OUT!
        let stale_outcome = store
            .mark_settled_with_retry(
                &doc_id,
                "n1",
                &h1,
                &normalize_mcp_replay_response(&sample_response()),
                t_after_lease,
            )
            .await
            .unwrap();
        assert_eq!(
            stale_outcome,
            MarkSettledOutcome::FencedOut,
            "stale attempt must be fenced out and never poison Attempt 2's cache slot"
        );

        // Attempt 2 is still cleanly in_flight for h2 (and h1 conflicts!).
        assert!(matches!(
            store
                .claim_or_replay::<CodeMcpCallResponse>(&doc_id, &h2, None, "n3", t_after_lease)
                .await
                .unwrap(),
            IdempotencyClaimOutcome::InFlight
        ));
        assert!(matches!(
            store
                .claim_or_replay::<CodeMcpCallResponse>(&doc_id, &h1, None, "n4", t_after_lease)
                .await
                .unwrap(),
            IdempotencyClaimOutcome::Conflict
        ));
    }

    #[tokio::test]
    async fn recorded_reservation_and_settlement_unknown_block_blind_attempt2_double_charge() {
        let store = McpCallIdempotencyStore::new_in_memory();
        let t0 = Utc::now();

        // Case A: Simulated pod crash between settle and mark_settled (`active_reservation_id` set).
        let doc_crash = compute_doc_id("w1", "v1", "t1", "k-crash");
        let h = compute_mcp_request_hash(
            "https://v1/mcp",
            "v1",
            "t1",
            &serde_json::json!({ "q": "crash" }),
        );
        assert!(matches!(
            store
                .claim_or_replay::<CodeMcpCallResponse>(&doc_crash, &h, None, "n1", t0)
                .await
                .unwrap(),
            IdempotencyClaimOutcome::Claimed { attempt: 1 }
        ));
        store
            .record_reservation(&doc_crash, "n1", &h, "res-active-1")
            .await
            .unwrap();

        // Even after 180s lease expires (but before 300s expires_at), claim MUST return SettlementUnknown!
        let t_after_lease = t0
            .checked_add_signed(ChronoDuration::seconds(
                MCP_IDEM_LEASE_SECS.saturating_add(5),
            ))
            .unwrap();
        assert!(
            matches!(
                store
                    .claim_or_replay::<CodeMcpCallResponse>(
                        &doc_crash,
                        &h,
                        None,
                        "n2",
                        t_after_lease
                    )
                    .await
                    .unwrap(),
                IdempotencyClaimOutcome::SettlementUnknown
            ),
            "crash with active_reservation_id must block blind Attempt-2 double-charge"
        );

        // Once 300s expires_at elapses (stale reservations swept), reclaim is allowed.
        let t_after_ttl = t0
            .checked_add_signed(ChronoDuration::seconds(MCP_IDEM_TTL_SECS.saturating_add(5)))
            .unwrap();
        assert!(matches!(
            store
                .claim_or_replay::<CodeMcpCallResponse>(&doc_crash, &h, None, "n3", t_after_ttl)
                .await
                .unwrap(),
            IdempotencyClaimOutcome::Claimed { attempt: 2 }
        ));

        // Case B: Explicit mark_settlement_unknown extends expires_at to a full 300s from the
        // ambiguous settlement event and CANNOT be overwritten by a late mark_aborted.
        let doc_unk = compute_doc_id("w1", "v1", "t1", "k-unk");
        assert!(matches!(
            store
                .claim_or_replay::<CodeMcpCallResponse>(&doc_unk, &h, None, "u1", t0)
                .await
                .unwrap(),
            IdempotencyClaimOutcome::Claimed { attempt: 1 }
        ));
        let t_ambiguous = t0.checked_add_signed(ChronoDuration::seconds(120)).unwrap();
        store
            .mark_settlement_unknown_at(&doc_unk, "u1", t_ambiguous)
            .await;
        store.mark_aborted(&doc_unk, "u1").await;
        // At t0 + 350s (past original t0 + 300s expiry, but within t_ambiguous + 300s = t0 + 420s),
        // the extended fence MUST STILL return SettlementUnknown!
        let t_past_orig_ttl = t0
            .checked_add_signed(ChronoDuration::seconds(
                MCP_IDEM_TTL_SECS.saturating_add(50),
            ))
            .unwrap();
        assert!(
            matches!(
                store
                    .claim_or_replay::<CodeMcpCallResponse>(
                        &doc_unk,
                        &h,
                        None,
                        "u2",
                        t_past_orig_ttl
                    )
                    .await
                    .unwrap(),
                IdempotencyClaimOutcome::SettlementUnknown
            ),
            "mark_settlement_unknown must extend expires_at to a full 300s from the ambiguous event"
        );
    }

    #[test]
    fn external_fetch_doc_id_is_3_tuple_and_request_hash_normalizes_headers() {
        let doc1 = compute_external_fetch_doc_id("w1", "tavily_search", "idem-1");
        let doc2 = compute_external_fetch_doc_id("w1", "tavily_search", "idem-1");
        assert_eq!(doc1, doc2);

        let mut h_upper = BTreeMap::new();
        h_upper.insert("Accept".to_string(), " application/json ".to_string());
        h_upper.insert("X-Custom-Mode".to_string(), "fast".to_string());
        let mut h_lower = BTreeMap::new();
        h_lower.insert("accept".to_string(), "application/json".to_string());
        h_lower.insert("x-custom-mode".to_string(), " fast ".to_string());

        let q = BTreeMap::new();
        let hash1 = compute_external_fetch_request_hash(
            "tavily_search",
            "POST",
            "/search",
            &q,
            Some(&serde_json::json!({"b": 2, "a": 1})),
            &h_upper,
        );
        let hash2 = compute_external_fetch_request_hash(
            "tavily_search",
            "POST",
            "/search",
            &q,
            Some(&serde_json::json!({"a": 1, "b": 2})),
            &h_lower,
        );
        assert_eq!(
            hash1, hash2,
            "case-differing and whitespace-padded headers must produce identical 1P request hashes"
        );

        let hash_diff_path = compute_external_fetch_request_hash(
            "tavily_search",
            "POST",
            "/extract",
            &q,
            Some(&serde_json::json!({"a": 1, "b": 2})),
            &h_lower,
        );
        assert_ne!(
            hash1, hash_diff_path,
            "different paths under the same 3-tuple doc_id must diverge in request_hash"
        );
    }
}
