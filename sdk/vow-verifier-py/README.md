# `vow-verifier` (Python)

Reference Python verifier for **VOW v1** (`docs/specs/vow-v1.md`) and **Hybrid Two-Tier VOW v2** (`docs/specs/vow-v2.md`), maintaining full cross-language parity with `@swarm-tips/client/vow`.

## Features

- **Zero C extensions / zero `requests` dependency:** Pure-Python Keccak-256 (`AttestationCert` digest matching Rust `chain-core` byte-for-byte), pure-Python RFC 8032 Ed25519 PDA derivation (`Task`, `GlobalState`, `Extension`), legacy + v0 ALT Solana wire transaction decoding, and strict SVM invoke-stack log event parsing.
- **Unconditional cluster genesis pinning:** Refuses RPC fetchers lacking `get_genesis_hash()` (fail-closed `network_mismatch`).
- **Tier 1 (Live PDA, `mode: "live_pda"`):** Verifies live `Task` accounts (including `oracle_feed` against on-chain `GlobalState`), `extension-registry` `Extension` PDAs, and optional `verify_tx_signature` cross-checks.
- **Tier 2 (Finalized Tx-Anchored, `mode: "tx_finalized"`):** Permanently verifies closed post-finalize receipts (`finalized` and `resolved_agent_won`), anchoring `platform` & `content_hash` via `create_tx`, binding `agent` via `WorkSubmitted` (supporting C2 `extension-credit` `Advance` PDA payout routing), and paginating `program_id`-filtered PDA history (up to 20 pages / 2,000 signatures) to resist Memo-spam DoS while catching PDA-reuse splice attacks.

## Usage

```bash
# Install locally (uv or pip)
uv run --extra dev pytest -v

# Verify a vow/v2 (or vow/v1) attestation against Solana mainnet
vow-verify receipt.json --rpc "$SOLANA_RPC_URL" --statement TargetStatement.lean --artifact proof.ndjson.zst
```
