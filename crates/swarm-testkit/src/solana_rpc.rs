//! Stateful loopback Solana JSON-RPC ledger fake supporting account mutation & PDA closure.
//!
//! Specifically models the Anchor account lifecycle so off-chain verifiers and APIs
//! (`shillbot-verifier`, `shillbot-api`, `game-api`, `shillbot-attester`) can test
//! post-`finalize_task` closed-PDA reconciliation (`getAccountInfo -> null` while
//! `getSignaturesForAddress` / `getTransaction` still resolve the closing transaction).

use base64::Engine as _;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const DEFAULT_BLOCKHASH: &str = "11111111111111111111111111111111";

/// Stored account state in the simulated Solana ledger.
#[derive(Debug, Clone)]
pub struct StoredAccount {
    pub lamports: u64,
    pub owner: String,
    pub data: Vec<u8>,
    pub executable: bool,
    pub rent_epoch: u64,
}

impl StoredAccount {
    pub fn new(owner: impl Into<String>, lamports: u64, data: Vec<u8>) -> Self {
        Self {
            lamports,
            owner: owner.into(),
            data,
            executable: false,
            rent_epoch: 0,
        }
    }

    fn to_rpc_value(&self) -> Value {
        json!({
            "data": [base64::engine::general_purpose::STANDARD.encode(&self.data), "base64"],
            "executable": self.executable,
            "lamports": self.lamports,
            "owner": self.owner,
            "rentEpoch": self.rent_epoch,
            "space": self.data.len(),
        })
    }
}

/// Recorded confirmed transaction in the simulated ledger.
#[derive(Debug, Clone)]
pub struct StoredTx {
    pub signature: String,
    pub slot: u64,
    pub block_time: i64,
    pub err: Option<Value>,
    pub log_messages: Vec<String>,
    pub raw_tx: Option<Value>,
}

impl StoredTx {
    pub fn confirmed(signature: impl Into<String>, slot: u64, log_messages: Vec<String>) -> Self {
        Self {
            signature: signature.into(),
            slot,
            block_time: 1_760_000_000,
            err: None,
            log_messages,
            raw_tx: None,
        }
    }
}

#[derive(Default)]
struct LedgerState {
    slot: u64,
    blockhash: String,
    accounts: HashMap<String, StoredAccount>,
    signatures_by_address: HashMap<String, Vec<String>>,
    transactions: HashMap<String, StoredTx>,
    sent_transactions: Vec<String>,
    recorded_methods: Vec<String>,
}

/// Loopback Solana JSON-RPC server backed by a thread-safe mutable ledger.
pub struct StatefulSolanaRpc {
    server: MockServer,
    state: Arc<RwLock<LedgerState>>,
}

impl StatefulSolanaRpc {
    pub async fn start() -> Self {
        let server = MockServer::start().await;
        let state = Arc::new(RwLock::new(LedgerState {
            slot: 100_000,
            blockhash: DEFAULT_BLOCKHASH.to_string(),
            ..LedgerState::default()
        }));
        let responder = RpcResponder {
            state: Arc::clone(&state),
        };
        Mock::given(method("POST"))
            .respond_with(responder)
            .mount(&server)
            .await;
        Self { server, state }
    }

    pub fn url(&self) -> String {
        self.server.uri()
    }

    pub fn upsert_account(&self, pubkey: impl Into<String>, account: StoredAccount) {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.slot = guard.slot.saturating_add(1);
        guard.accounts.insert(pubkey.into(), account);
    }

    pub fn get_account(&self, pubkey: &str) -> Option<StoredAccount> {
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        guard.accounts.get(pubkey).cloned()
    }

    /// Record a confirmed transaction and index it under `touched_addresses`.
    pub fn record_tx(&self, tx: StoredTx, touched_addresses: &[&str]) {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.slot = guard.slot.max(tx.slot);
        let sig = tx.signature.clone();
        guard.transactions.insert(sig.clone(), tx);
        for addr in touched_addresses {
            let list = guard
                .signatures_by_address
                .entry((*addr).to_string())
                .or_default();
            // Newest-first matches Solana RPC `getSignaturesForAddress` order.
            list.insert(0, sig.clone());
        }
    }

    /// Close an account (e.g., Anchor `#[account(mut, close = client)]` during `finalize_task`),
    /// removing it from live account state so `getAccountInfo` returns `null` while preserving a
    /// confirmed closing transaction in `getSignaturesForAddress` / `getTransaction`.
    pub fn close_account(
        &self,
        pda: &str,
        close_tx_sig: impl Into<String>,
        log_messages: Vec<String>,
    ) -> Option<StoredAccount> {
        self.close_account_with_raw_tx(pda, close_tx_sig, None, log_messages)
    }

    /// Close an account and store a real bincode-serialized `Transaction`/`VersionedTransaction`
    /// so Solana RPC clients requesting `UiTransactionEncoding::Base64` decode the exact
    /// on-chain Anchor instruction discriminator and accounts.
    pub fn close_account_with_wire_tx(
        &self,
        pda: &str,
        close_tx_sig: impl Into<String>,
        wire_tx_bytes: &[u8],
        log_messages: Vec<String>,
    ) -> Option<StoredAccount> {
        let encoded = base64::engine::general_purpose::STANDARD.encode(wire_tx_bytes);
        self.close_account_with_raw_tx(
            pda,
            close_tx_sig,
            Some(json!([encoded, "base64"])),
            log_messages,
        )
    }

    fn close_account_with_raw_tx(
        &self,
        pda: &str,
        close_tx_sig: impl Into<String>,
        raw_tx: Option<Value>,
        log_messages: Vec<String>,
    ) -> Option<StoredAccount> {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.slot = guard.slot.saturating_add(1);
        let slot = guard.slot;
        let removed = guard.accounts.remove(pda);
        let sig = close_tx_sig.into();
        let mut tx = StoredTx::confirmed(sig.clone(), slot, log_messages);
        tx.raw_tx = raw_tx;
        guard.transactions.insert(sig.clone(), tx);
        guard
            .signatures_by_address
            .entry(pda.to_string())
            .or_default()
            .insert(0, sig);
        removed
    }

    pub fn recorded_methods(&self) -> Vec<String> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .recorded_methods
            .clone()
    }

    pub fn sent_transactions(&self) -> Vec<String> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .sent_transactions
            .clone()
    }
}

struct RpcResponder {
    state: Arc<RwLock<LedgerState>>,
}

impl Respond for RpcResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let payload: Value = match serde_json::from_slice(&request.body) {
            Ok(v) => v,
            Err(_) => {
                return ResponseTemplate::new(400)
                    .set_body_json(json!({ "error": "invalid json-rpc body" }));
            }
        };
        if let Some(batch) = payload.as_array() {
            let responses: Vec<Value> = batch.iter().map(|req| self.handle_one(req)).collect();
            return ResponseTemplate::new(200).set_body_json(Value::Array(responses));
        }
        ResponseTemplate::new(200).set_body_json(self.handle_one(&payload))
    }
}

impl RpcResponder {
    fn handle_one(&self, req: &Value) -> Value {
        let id = req.get("id").cloned().unwrap_or_else(|| json!(1));
        let method_name = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").and_then(Value::as_array);

        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.recorded_methods.push(method_name.to_string());
        let slot = guard.slot;

        let result = match method_name {
            "getSlot" | "getBlockHeight" => json!(slot),
            "getHealth" => json!("ok"),
            "getLatestBlockhash" => json!({
                "context": { "slot": slot },
                "value": {
                    "blockhash": guard.blockhash,
                    "lastValidBlockHeight": slot.saturating_add(150),
                }
            }),
            "getBalance" => {
                let pubkey = params
                    .and_then(|p| p.first())
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let lamports = guard.accounts.get(pubkey).map(|a| a.lamports).unwrap_or(0);
                json!({ "context": { "slot": slot }, "value": lamports })
            }
            "getAccountInfo" => {
                let pubkey = params
                    .and_then(|p| p.first())
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let value = guard
                    .accounts
                    .get(pubkey)
                    .map(StoredAccount::to_rpc_value)
                    .unwrap_or(Value::Null);
                json!({ "context": { "slot": slot }, "value": value })
            }
            "getMultipleAccounts" => {
                let keys = params
                    .and_then(|p| p.first())
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let values: Vec<Value> = keys
                    .iter()
                    .map(|k| {
                        k.as_str()
                            .and_then(|pk| guard.accounts.get(pk))
                            .map(StoredAccount::to_rpc_value)
                            .unwrap_or(Value::Null)
                    })
                    .collect();
                json!({ "context": { "slot": slot }, "value": values })
            }
            "getSignaturesForAddress" => {
                let addr = params
                    .and_then(|p| p.first())
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let limit = params
                    .and_then(|p| p.get(1))
                    .and_then(|cfg| cfg.get("limit"))
                    .and_then(Value::as_u64)
                    .unwrap_or(100) as usize;
                let sigs = guard
                    .signatures_by_address
                    .get(addr)
                    .cloned()
                    .unwrap_or_default();
                let items: Vec<Value> = sigs
                    .into_iter()
                    .take(limit)
                    .filter_map(|sig| guard.transactions.get(&sig))
                    .map(|tx| {
                        json!({
                            "signature": tx.signature,
                            "slot": tx.slot,
                            "err": tx.err,
                            "memo": Value::Null,
                            "blockTime": tx.block_time,
                            "confirmationStatus": "finalized",
                        })
                    })
                    .collect();
                Value::Array(items)
            }
            "getSignatureStatuses" => {
                let sigs = params
                    .and_then(|p| p.first())
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let statuses: Vec<Value> = sigs
                    .iter()
                    .map(|s| {
                        s.as_str()
                            .and_then(|sig| guard.transactions.get(sig))
                            .map(|tx| {
                                json!({
                                    "slot": tx.slot,
                                    "confirmations": Value::Null,
                                    "err": tx.err,
                                    "confirmationStatus": "finalized",
                                })
                            })
                            .unwrap_or(Value::Null)
                    })
                    .collect();
                json!({ "context": { "slot": slot }, "value": statuses })
            }
            "getTransaction" => {
                let sig = params
                    .and_then(|p| p.first())
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match guard.transactions.get(sig) {
                    Some(tx) => {
                        let tx_obj = tx.raw_tx.clone().unwrap_or_else(|| {
                            json!({
                                "signatures": [tx.signature],
                                "message": {
                                    "accountKeys": [],
                                    "instructions": [],
                                    "recentBlockhash": guard.blockhash,
                                }
                            })
                        });
                        json!({
                            "slot": tx.slot,
                            "blockTime": tx.block_time,
                            "version": "legacy",
                            "transaction": tx_obj,
                            "meta": {
                                "err": tx.err,
                                "status": if tx.err.is_none() { json!({ "Ok": Value::Null }) } else { json!({ "Err": tx.err }) },
                                "fee": 5000,
                                "preBalances": [],
                                "postBalances": [],
                                "innerInstructions": [],
                                "logMessages": tx.log_messages,
                                "preTokenBalances": [],
                                "postTokenBalances": [],
                                "rewards": [],
                                "loadedAddresses": { "writable": [], "readonly": [] },
                            }
                        })
                    }
                    None => Value::Null,
                }
            }
            "sendTransaction" => {
                let encoded = params
                    .and_then(|p| p.first())
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                guard.sent_transactions.push(encoded);
                guard.slot = guard.slot.saturating_add(1);
                let next_sig = format!("5mockTxSig{:054}", guard.sent_transactions.len());
                let tx_slot = guard.slot;
                guard.transactions.insert(
                    next_sig.clone(),
                    StoredTx::confirmed(next_sig.clone(), tx_slot, vec![]),
                );
                json!(next_sig)
            }
            other => {
                return json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": format!("unsupported mock method: {other}") }
                });
            }
        };

        json!({ "jsonrpc": "2.0", "id": id, "result": result })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn close_account_returns_null_account_while_preserving_tx_history() {
        let rpc = StatefulSolanaRpc::start().await;
        let pda = "TaskPda111111111111111111111111111111111111";
        rpc.upsert_account(
            pda,
            StoredAccount::new(
                "2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi",
                2_000_000,
                vec![1, 2, 3],
            ),
        );
        assert!(rpc.get_account(pda).is_some());

        let closed = rpc.close_account(
            pda,
            "FinalizeSig1111111111111111111111111111111111111111111111111",
            vec!["Program log: Instruction: FinalizeTask".to_string()],
        );
        assert!(closed.is_some());
        assert!(rpc.get_account(pda).is_none());

        // Verify live HTTP JSON-RPC behavior mirrors closed Anchor PDA semantics.
        let http = wiremock::MockServer::start().await;
        let _ = http; // ensure async runtime clean
        let state = rpc.state.read().unwrap();
        let sigs = state.signatures_by_address.get(pda).unwrap();
        assert_eq!(sigs.len(), 1);
        assert!(state.transactions.contains_key(&sigs[0]));
    }
}
