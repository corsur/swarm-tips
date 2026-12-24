//! Durable cross-replica idempotency store for 3P Streamable HTTP MCP calls
//! (`POST /v1/code/mcp-call` and in-script `swarm.call("mcp_call", ...)`).
//!
//! Fixes `#90-H1` (cross-replica concurrent TOCTOU + non-deterministic `run_id`),
//! `#90-H2` (egress RAM cache hit on an unsettled attempt delivering free paid output),
//! and `#90-H3` (pre-checking durable `Settled` replays BEFORE reserving Prepaid USDC
//! or settling inline x402 `PAYMENT-SIGNATURE`).

use super::code_mode_gateway::CodeMcpCallResponse;
use backoff::Error::Permanent;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use firestore::{FirestoreDb, FirestoreTimestamp, FirestoreTransactionOptions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Firestore collection storing cross-replica 3P MCP call idempotency state.
pub const MCP_CALL_IDEMPOTENCY_COLLECTION: &str = "mcp_call_idempotency";
/// Lease TTL for an active `in_flight` claim (60s).
pub const MCP_IDEM_LEASE_SECS: i64 = 60;
/// Replay TTL for a durably `settled` response (5 minutes, matching egress cache).
pub const MCP_IDEM_TTL_SECS: i64 = 300;
/// Hard bound on entries retained in the in-memory test/offline fallback store.
const MCP_IDEM_MEM_MAX_ENTRIES: usize = 4_096;

pub const STATUS_IN_FLIGHT: &str = "in_flight";
pub const STATUS_SETTLED: &str = "settled";
pub const STATUS_ABORTED: &str = "aborted";

/// Durable Firestore document tracking a single `(wallet, vendor_id, tool_name, idempotency_key)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpCallIdempotencyDoc {
    pub status: String,
    pub request_hash: String,
    pub claim_nonce: String,
    pub attempt: u64,
    pub ledger_settled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_response_json: Option<String>,
    pub lease_expires_at: FirestoreTimestamp,
    pub expires_at: FirestoreTimestamp,
}

/// Outcome of an atomic [`McpCallIdempotencyStore::claim_or_replay`] operation.
#[derive(Debug, Clone)]
pub enum McpIdempotencyClaimOutcome {
    /// Caller acquired an exclusive in-flight lease for `attempt` (`>= 1`).
    Claimed { attempt: u64 },
    /// A prior attempt already settled in the prepaid ledger; replay cached response at `$0`.
    Settled(Box<CodeMcpCallResponse>),
    /// Another replica/request holds a live in-flight lease for the same payload.
    InFlight,
    /// Same idempotency key was already used with a different request payload.
    Conflict,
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

/// Compute the deterministic SHA-256 hex request hash over `(vendor_id, tool_name, arguments)`.
pub fn compute_request_hash(
    vendor_id: &str,
    tool_name: &str,
    arguments: &serde_json::Value,
) -> String {
    let canonical = serde_json::json!({
        "arguments": canonicalize_json(arguments),
        "tool_name": tool_name,
        "vendor_id": vendor_id,
    });
    let encoded = serde_json::to_string(&canonical).unwrap_or_default();
    let mut hash = Sha256::new();
    hash.update(encoded.as_bytes());
    hex::encode(hash.finalize())
}

/// Normalize a settled response for durable `$0` replay caching.
pub fn normalize_replay_response(response: &CodeMcpCallResponse) -> CodeMcpCallResponse {
    let mut cached = response.clone();
    cached.actual_cost_micro_usdc = 0;
    cached.protocol_fee_micro_usdc = 0;
    cached.vendor_net_micro_usdc = 0;
    cached.refunded_micro_usdc = 0;
    cached.latency_ms = 0;
    cached.idempotent_replay = true;
    cached
}

/// Pure state transition for `claim_or_replay`, shared verbatim between Firestore
/// transactions and the in-memory test backend so both have identical semantics.
fn evaluate_claim(
    existing: Option<&McpCallIdempotencyDoc>,
    request_hash: &str,
    claim_nonce: &str,
    now: DateTime<Utc>,
) -> Result<(McpIdempotencyClaimOutcome, Option<McpCallIdempotencyDoc>), String> {
    if let Some(doc) = existing {
        if doc.status == STATUS_SETTLED && doc.ledger_settled && doc.expires_at.0 > now {
            if doc.request_hash != request_hash {
                return Ok((McpIdempotencyClaimOutcome::Conflict, None));
            }
            let Some(ref raw_json) = doc.settled_response_json else {
                return Err("settled idempotency record missing cached response".to_string());
            };
            let mut resp: CodeMcpCallResponse = serde_json::from_str(raw_json)
                .map_err(|e| format!("corrupt settled idempotency response JSON: {e}"))?;
            resp.actual_cost_micro_usdc = 0;
            resp.protocol_fee_micro_usdc = 0;
            resp.vendor_net_micro_usdc = 0;
            resp.refunded_micro_usdc = 0;
            resp.idempotent_replay = true;
            return Ok((McpIdempotencyClaimOutcome::Settled(Box::new(resp)), None));
        }

        if doc.status == STATUS_IN_FLIGHT && doc.lease_expires_at.0 > now {
            if doc.request_hash != request_hash {
                return Ok((McpIdempotencyClaimOutcome::Conflict, None));
            }
            return Ok((McpIdempotencyClaimOutcome::InFlight, None));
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
        claim_nonce: claim_nonce.to_string(),
        attempt,
        ledger_settled: false,
        settled_response_json: None,
        lease_expires_at,
        expires_at,
    };
    Ok((
        McpIdempotencyClaimOutcome::Claimed { attempt },
        Some(new_doc),
    ))
}

/// Durable cross-replica idempotency store backed by Firestore transactions in production
/// and a bounded mutex map in unit tests / offline mode.
pub struct McpCallIdempotencyStore {
    db: Option<Arc<FirestoreDb>>,
    mem: tokio::sync::Mutex<HashMap<String, McpCallIdempotencyDoc>>,
}

impl McpCallIdempotencyStore {
    pub fn new_in_memory() -> Self {
        Self {
            db: None,
            mem: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    pub fn with_firestore(db: Arc<FirestoreDb>) -> Self {
        Self {
            db: Some(db),
            mem: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Atomically claim an exclusive in-flight lease OR return an existing durable
    /// `Settled` replay / `InFlight` / `Conflict` outcome.
    pub async fn claim_or_replay(
        &self,
        doc_id: &str,
        request_hash: &str,
        claim_nonce: &str,
        now: DateTime<Utc>,
    ) -> Result<McpIdempotencyClaimOutcome, String> {
        if let Some(ref db) = self.db {
            let doc_id_owned = doc_id.to_string();
            let req_hash_owned = request_hash.to_string();
            let nonce_owned = claim_nonce.to_string();
            let outcome = db
                .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                    |tx_db, tx| {
                        let doc_id = doc_id_owned.clone();
                        let request_hash = req_hash_owned.clone();
                        let claim_nonce = nonce_owned.clone();
                        Box::pin(async move {
                            let existing: Option<McpCallIdempotencyDoc> = tx_db
                                .fluent()
                                .select()
                                .by_id_in(MCP_CALL_IDEMPOTENCY_COLLECTION)
                                .obj()
                                .one(&doc_id)
                                .await
                                .map_err(Permanent)?;
                            let (outcome, to_write) = match evaluate_claim(
                                existing.as_ref(),
                                &request_hash,
                                &claim_nonce,
                                now,
                            ) {
                                Ok(pair) => pair,
                                Err(msg) => {
                                    return Err(Permanent(
                                        firestore::errors::FirestoreError::DataConflictError(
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
                                    .map_err(Permanent)?;
                            }
                            Ok(outcome)
                        })
                    },
                    FirestoreTransactionOptions::new()
                        .with_max_elapsed_time(ChronoDuration::seconds(10)),
                )
                .await
                .map_err(|e| format!("firestore idempotency claim failed: {e}"))?;
            return Ok(outcome);
        }

        let mut guard = self.mem.lock().await;
        if guard.len() >= MCP_IDEM_MEM_MAX_ENTRIES && !guard.contains_key(doc_id) {
            guard.retain(|_, v| {
                (v.status == STATUS_IN_FLIGHT && v.lease_expires_at.0 > now)
                    || (v.status == STATUS_SETTLED && v.expires_at.0 > now)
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
        let (outcome, to_write) = evaluate_claim(existing, request_hash, claim_nonce, now)?;
        if let Some(new_doc) = to_write {
            guard.insert(doc_id.to_string(), new_doc);
        }
        Ok(outcome)
    }

    /// Atomically mark a claimed idempotency key as durably `settled` ONLY AFTER
    /// `settle_prepaid_with_retry` has succeeded. Never overwrites an already-settled record.
    pub async fn mark_settled(
        &self,
        doc_id: &str,
        claim_nonce: &str,
        response: &CodeMcpCallResponse,
        now: DateTime<Utc>,
    ) -> Result<(), String> {
        let cached = normalize_replay_response(response);
        let cached_json = serde_json::to_string(&cached)
            .map_err(|e| format!("failed to serialize settled replay response: {e}"))?;
        let new_expiry = FirestoreTimestamp(
            now.checked_add_signed(ChronoDuration::seconds(MCP_IDEM_TTL_SECS))
                .unwrap_or(now),
        );

        if let Some(ref db) = self.db {
            let doc_id_owned = doc_id.to_string();
            let nonce_owned = claim_nonce.to_string();
            let json_owned = cached_json.clone();
            db.run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
                |tx_db, tx| {
                    let doc_id = doc_id_owned.clone();
                    let claim_nonce = nonce_owned.clone();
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
                            .map_err(Permanent)?;
                        if let Some(mut doc) = existing {
                            if doc.status == STATUS_SETTLED && doc.ledger_settled {
                                return Ok(());
                            }
                            doc.status = STATUS_SETTLED.to_string();
                            doc.claim_nonce = claim_nonce;
                            doc.ledger_settled = true;
                            doc.settled_response_json = Some(json);
                            doc.expires_at = expiry;
                            tx_db
                                .fluent()
                                .update()
                                .in_col(MCP_CALL_IDEMPOTENCY_COLLECTION)
                                .document_id(&doc_id)
                                .object(&doc)
                                .add_to_transaction(tx)
                                .map_err(Permanent)?;
                        }
                        Ok(())
                    })
                },
                FirestoreTransactionOptions::new()
                    .with_max_elapsed_time(ChronoDuration::seconds(10)),
            )
            .await
            .map_err(|e| format!("firestore idempotency mark_settled failed: {e}"))?;
            return Ok(());
        }

        let mut guard = self.mem.lock().await;
        if let Some(doc) = guard.get_mut(doc_id) {
            if doc.status == STATUS_SETTLED && doc.ledger_settled {
                return Ok(());
            }
            doc.status = STATUS_SETTLED.to_string();
            doc.claim_nonce = claim_nonce.to_string();
            doc.ledger_settled = true;
            doc.settled_response_json = Some(cached_json);
            doc.expires_at = new_expiry;
        }
        Ok(())
    }

    /// Fenced abort: marks an `in_flight` claim `aborted` ONLY IF the stored document is
    /// still `in_flight` AND matches `claim_nonce`. Never overwrites `settled` or a newer claim.
    pub async fn mark_aborted(&self, doc_id: &str, claim_nonce: &str) {
        if let Some(ref db) = self.db {
            let doc_id_owned = doc_id.to_string();
            let nonce_owned = claim_nonce.to_string();
            let res = db
                .run_transaction_with_options::<_, _, firestore::errors::FirestoreError>(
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
                                .map_err(Permanent)?;
                            if let Some(mut doc) = existing {
                                if doc.status == STATUS_IN_FLIGHT && doc.claim_nonce == claim_nonce
                                {
                                    doc.status = STATUS_ABORTED.to_string();
                                    tx_db
                                        .fluent()
                                        .update()
                                        .in_col(MCP_CALL_IDEMPOTENCY_COLLECTION)
                                        .document_id(&doc_id)
                                        .object(&doc)
                                        .add_to_transaction(tx)
                                        .map_err(Permanent)?;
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
                    error = %err,
                    "failed to mark 3P MCP idempotency claim aborted; 60s lease will recover"
                );
            }
            return;
        }

        let mut guard = self.mem.lock().await;
        if let Some(doc) = guard.get_mut(doc_id) {
            if doc.status == STATUS_IN_FLIGHT && doc.claim_nonce == claim_nonce {
                doc.status = STATUS_ABORTED.to_string();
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
            result: serde_json::json!({ "structuredContent": { "tactic": "omega" } }),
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
    fn canonical_request_hash_is_key_order_independent_and_doc_id_is_collision_free() {
        let h1 = compute_request_hash(
            "lean-oracle",
            "suggest_tactic",
            &serde_json::json!({ "b": 1, "a": { "y": 2, "x": 3 } }),
        );
        let h2 = compute_request_hash(
            "lean-oracle",
            "suggest_tactic",
            &serde_json::json!({ "a": { "x": 3, "y": 2 }, "b": 1 }),
        );
        let h3 = compute_request_hash(
            "lean-oracle",
            "suggest_tactic",
            &serde_json::json!({ "a": { "x": 4, "y": 2 }, "b": 1 }),
        );
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);

        assert_ne!(
            compute_doc_id("ab", "c", "t", "k"),
            compute_doc_id("a", "bc", "t", "k")
        );
    }

    #[tokio::test]
    async fn state_machine_fences_aborts_reclaims_expired_leases_and_never_overwrites_settled() {
        let store = McpCallIdempotencyStore::new_in_memory();
        let doc_id = compute_doc_id("w1", "v1", "t1", "k1");
        let h1 = compute_request_hash("v1", "t1", &serde_json::json!({ "q": "1" }));
        let h2 = compute_request_hash("v1", "t1", &serde_json::json!({ "q": "2" }));
        let t0 = Utc::now();

        // 1. First claim succeeds (attempt 1).
        match store.claim_or_replay(&doc_id, &h1, "n1", t0).await.unwrap() {
            McpIdempotencyClaimOutcome::Claimed { attempt } => assert_eq!(attempt, 1),
            other => panic!("expected Claimed(1), got {other:?}"),
        }

        // 2. Concurrent same-payload -> InFlight; different payload -> Conflict.
        assert!(matches!(
            store.claim_or_replay(&doc_id, &h1, "n2", t0).await.unwrap(),
            McpIdempotencyClaimOutcome::InFlight
        ));
        assert!(matches!(
            store.claim_or_replay(&doc_id, &h2, "n3", t0).await.unwrap(),
            McpIdempotencyClaimOutcome::Conflict
        ));

        // 3. Stale nonce cannot abort n1's claim.
        store.mark_aborted(&doc_id, "wrong-nonce").await;
        assert!(matches!(
            store.claim_or_replay(&doc_id, &h1, "n2", t0).await.unwrap(),
            McpIdempotencyClaimOutcome::InFlight
        ));

        // 4. Matching nonce aborts n1 -> next claim increments to attempt 2.
        store.mark_aborted(&doc_id, "n1").await;
        match store.claim_or_replay(&doc_id, &h1, "n2", t0).await.unwrap() {
            McpIdempotencyClaimOutcome::Claimed { attempt } => assert_eq!(attempt, 2),
            other => panic!("expected Claimed(2), got {other:?}"),
        }

        // 5. Expired 60s in-flight lease allows reclaim -> attempt 3.
        let t_expired_lease = t0
            .checked_add_signed(ChronoDuration::seconds(
                MCP_IDEM_LEASE_SECS.saturating_add(1),
            ))
            .expect("expired lease timestamp");
        match store
            .claim_or_replay(&doc_id, &h1, "n3", t_expired_lease)
            .await
            .unwrap()
        {
            McpIdempotencyClaimOutcome::Claimed { attempt } => assert_eq!(attempt, 3),
            other => panic!("expected Claimed(3), got {other:?}"),
        }

        // 6. Settling n3 stores $0 replay; stale n2 abort cannot undo settled; matching replay serves $0.
        store
            .mark_settled(&doc_id, "n3", &sample_response(), t_expired_lease)
            .await
            .unwrap();
        store.mark_aborted(&doc_id, "n3").await;
        match store
            .claim_or_replay(&doc_id, &h1, "n4", t_expired_lease)
            .await
            .unwrap()
        {
            McpIdempotencyClaimOutcome::Settled(resp) => {
                assert!(resp.idempotent_replay);
                assert_eq!(resp.actual_cost_micro_usdc, 0);
                assert_eq!(resp.protocol_fee_micro_usdc, 0);
                assert_eq!(resp.vendor_net_micro_usdc, 0);
                assert_eq!(resp.refunded_micro_usdc, 0);
            }
            other => panic!("expected Settled, got {other:?}"),
        }
        assert!(matches!(
            store
                .claim_or_replay(&doc_id, &h2, "n5", t_expired_lease)
                .await
                .unwrap(),
            McpIdempotencyClaimOutcome::Conflict
        ));
    }
}
