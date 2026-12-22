# VOW v2 — Verifiable On-chain Work (Hybrid Two-Tier Specification)

**Status:** Draft 1 · 2026-12-22
**Editor:** swarm.tips DAO (`corsur/swarm-tips`)
**Reference verifiers:** `@swarm-tips/client/vow` (`sdk/client/src/vow`, `npx -y @swarm-tips/client vow-verify`) and Python `vow-verifier` (`sdk/vow-verifier-py`)
**Predecessor:** `docs/specs/vow-v1.md` (`"vow/v1"` remains supported for backward compatibility)

---

## 1. Motivation & Design Summary

VOW v1 (`docs/specs/vow-v1.md`) verified attestations strictly by re-reading the live on-chain `Task` PDA (`getAccountInfo`). Because Shillbot's `finalize_task`, `resolve_challenge`, and `resolve_challenge_default` close the `Task` PDA to reclaim 0.003306 SOL rent on settlement, every finalized task returned `account_closed` under v1.

**VOW v2 solves post-finalize verification with ZERO Solana program upgrades and 0 SOL extra rent** by introducing a **hybrid two-tier model**:

1. **Offline cryptographic preimage verification (`AttestationCert`):** For deterministic attested tasks (`verification_kind = 1` — Lean 4 Policies v1–v8 and OnChainAction), all 8 canonical claim fields `(chain, program_id, task_id, verification_kind, statement_commitment, policy_id, artifact_hash, composite_score)` are the exact 320-byte big-endian preimage of the on-chain `verification_hash = keccak256(AttestationCert::encode())` (`crates/chain-core/src/verify_schema.rs`). Any verifier can verify this binding **offline with zero RPC calls** and optionally check local `--statement` / `--artifact` file bytes via SHA-256.
2. **Tier 1 — Live PDA (`mode: "live_pda"`):** While the task is in `"verified"` state (during the challenge window), the verifier reads the live `Task` PDA via `getAccountInfo` (plus optional `verify_tx_signature` cross-check).
3. **Tier 2 — Finalized Tx-Anchored (`mode: "tx_finalized"`):** Once settled (`"finalized"` or `"resolved_agent_won"`), the verifier anchors directly to finalized Solana consensus transactions (`verify_tx_signature` + `finalize_tx_signature`), verifies SVM invoke-stack-scoped Anchor events (`TaskVerified`, `TaskFinalized` / `ChallengeResolved` / `ChallengeDefaultResolved`, and M2 `WorkSubmitted` when present), and executes an **anti-PDA-reuse continuity check** via `getSignaturesForAddress` so a client cannot splice an overturned `verify_tx` with a reused-nonce `finalize_tx`.

---

## 2. Wire Format (`"vow/v2"`)

**Content-Type:** `application/json`. All u64-typed on-chain values are canonical decimal strings (`^[0-9]+$`, no leading zeros except `"0"`, `<= 18446744073709551615`). All 32-byte hashes are lowercase 64-character hex with no `0x` prefix. All RFC 3339 timestamps MUST have no fractional seconds and UTC offset `Z` or `+00:00`.

### 2.1 Top-Level Fields

| Field | Type | Required | Description |
|---|---|---|---|
| `version` | string | Yes | Exactly `"vow/v2"`. |
| `chain` | string | Yes | CAIP-2 chain ID: `"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp"` (mainnet) or `"solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1"` (devnet). MUST match `network`. |
| `network` | string | Yes | `"mainnet"` or `"devnet"`. MUST match `chain` and caller's pinned `expectedNetwork`. |
| `program_id` | string | Yes | Base58 32-byte pubkey of the escrow/verification program. |
| `account` | string | Yes | Base58 32-byte `Task` PDA. MUST equal `PDA(["task", u64_le(task_id), client], program_id)`. |
| `account_kind` | string | Yes | Anchor account type name (`"Task"`). |
| `task_id` | string | Yes | Decimal u64 string (`Task.task_id`). |
| `client` | string | Yes | Base58 32-byte pubkey of the client wallet. |
| `agent` | string | Yes | Base58 32-byte pubkey of the agent wallet (always `Task.agent`, even if C2 `payout_to` routed payment elsewhere). |
| `state` | string | Yes | `"verified"`, `"finalized"`, or `"resolved_agent_won"`. MUST equal `settlement.state`. |
| `platform` | u8 | Yes | Protocol platform discriminant (`0..=255`). |
| `verification_kind` | `0 \| 1` | Yes | `0` = `OracleMetrics` (`verify_task`), `1` = `DeterministicAttested` (`verify_task_attested`). |
| `policy_id` | hex32 \| null | Yes | Lowercase 64-char hex `keccak256` of policy manifest JSON. **MUST be non-null hex32 when `verification_kind === 1`**; **MUST be `null` when `0`**. |
| `statement_commitment` | hex32 \| null | Yes | Lowercase 64-char hex SHA-256 of canonical statement/spec. **MUST be non-null hex32 when `verification_kind === 1`**; **MUST be `null` when `0`**. |
| `artifact_hash` | hex32 \| null | Yes | Lowercase 64-char hex SHA-256 of submitted artifact bytes. **MUST be non-null hex32 when `verification_kind === 1`**; **MUST be `null` when `0`**. |
| `composite_score` | string | Yes | Decimal u64 string (`<= score_max`). For `verification_kind === 1`, binary (`"0"` or `score_max`). |
| `score_max` | string | Yes | Decimal u64 string (`"1000000"` for Shillbot). |
| `verified_at` | string | Yes | RFC 3339 UTC timestamp (no fractional seconds) matching on-chain `Task.verified_at` / `verify_tx.blockTime` (±1s tolerance). |
| `verification_hash` | hex32 | Yes | Lowercase 64-char hex on-chain `verification_hash`. For `verification_kind === 1`, MUST equal `keccak256(AttestationCert::encode())`. |
| `content_hash` | hex32 \| null | Yes | Lowercase 64-char hex SHA-256 of task brief/statement (`Task.content_hash`). MUST be non-null when `state === "verified"`. |
| `content_id_hash` | hex32 \| null | Yes | Lowercase 64-char hex SHA-256 of submitted `content_id` (`Task.content_id_hash`). MUST be non-null when `state === "verified"`. |
| `oracle_feed` | string \| null | Yes | Base58 32-byte Switchboard/oracle feed pubkey, or `null`. Shillbot emitters MUST emit `null` for `verification_kind === 1` (fixing the v1 bug that placed `oracle_authority` in `oracle_feed`). |
| `attester` | string \| null | No | Optional base58 32-byte `oracle_authority` signer pubkey that signed `verify_task_attested` / `verify_task`. When present, verified against `verify_tx` signer `accounts[2]`. |
| `settlement` | object | Yes | Settlement proof anchor object (§2.2). |
| `verifier_instructions` | string | No | Human-readable verification hint (ignored by verifiers). |
| `extensions` | object | No | Protocol-specific extension metadata (preserved, opaque to verifiers). |

### 2.2 `settlement` Object

| Field | Type | Required | Description |
|---|---|---|---|
| `state` | `"verified" \| "finalized" \| "resolved_agent_won"` | Yes | Settlement lifecycle tier. MUST equal top-level `state`. |
| `verify_tx_signature` | sig64 \| null | Conditional | Base58 64-byte Solana transaction signature of `verify_task_attested` / `verify_task`. **Required non-null** for `"finalized"` and `"resolved_agent_won"`; optional (`string \| null`) for `"verified"`. |
| `finalize_tx_signature` | sig64 \| null | Conditional | Base58 64-byte Solana transaction signature of `finalize_task` (when `"finalized"`) or `resolve_challenge(challenger_won=false)` / `resolve_challenge_default` (when `"resolved_agent_won"`). **Required non-null** for `"finalized"` and `"resolved_agent_won"`. |
| `create_tx_signature` | sig64 \| null | No | Optional base58 signature of `create_task`. |
| `submit_tx_signature` | sig64 \| null | No | Optional base58 signature of `submit_work` / `submit_work_session` (may equal `verify_tx_signature` in M2 single-tx bundles). |
| `payment_amount` | string \| null | No | Optional decimal u64 string of agent payout lamports. Checked against `Task.payment_amount` / `TaskVerified` / `TaskFinalized` / `ChallengeDefaultResolved` when present. |
| `fee_amount` | string \| null | No | Optional decimal u64 string of protocol fee lamports. Checked against `Task.fee_amount` / `TaskVerified` / `TaskFinalized` / `ChallengeDefaultResolved` when present. |
| `finalized_at` | string \| null | No | Optional RFC 3339 UTC timestamp (no fractional seconds) matching `finalize_tx.blockTime` (±1s tolerance). |

---

## 3. Offline `AttestationCert` Digest (`verification_kind = 1`)

Mirrors `crates/chain-core/src/verify_schema.rs::AttestationCert::encode` byte-for-byte. Every field is encoded as a **32-byte big-endian word** (Solidity `abi.encode` value layout), totaling **10 words = 320 bytes**:

| Word | Byte Offset | Field | Encoding |
|---:|---|---|---|
| 0 | `0..32` | `ATTEST_MAGIC` | `keccak256("SWARM_ATTEST_V1")` = `bf58eddef16c0f8d19b1098873eb58cabb7aa98ca40b6e0aa03d9cd1d99634ec` |
| 1 | `32..64` | `VERIFY_SCHEMA_VERSION` | `u16 = 1`, left-padded with 30 zero bytes (`00..00 00 01`) |
| 2 | `64..96` | `chain_tag` | `keccak256(utf8(chain))` (32 bytes) |
| 3 | `96..128` | `contract` | `base58_decode(program_id)` (32 bytes for Solana) |
| 4 | `128..160` | `subject_id` | `u64(task_id)` big-endian, left-padded with 24 zero bytes |
| 5 | `160..192` | `verification_kind` | `u8(verification_kind)`, left-padded with 31 zero bytes |
| 6 | `192..224` | `statement_commitment` | raw 32 bytes |
| 7 | `224..256` | `policy_id` | raw 32 bytes |
| 8 | `256..288` | `artifact_hash` | raw 32 bytes |
| 9 | `288..320` | `score` | `u64(composite_score)` big-endian, left-padded with 24 zero bytes |

The verifier computes `digest = keccak256(encoded_320_bytes)` and MUST reject with `cert_digest_mismatch` if lowercase hex `digest !== verification_hash`.

---

## 4. Verification Protocol

A conforming VOW v2 verifier accepts attestation `A` iff ALL applicable steps below pass:

### Step 1 — Offline Checks (Zero RPC)
1. **Schema check:** Validate every field against §2. Reject with `schema_invalid:<field>`.
2. **Domain bound:** Confirm `BigInt(A.composite_score) <= BigInt(A.score_max)` (else `score_above_max`), `BigInt(A.score_max) === expectedScoreMax` (else `field_mismatch:score_max`), and for `verification_kind === 1`, `A.composite_score === "0" || A.composite_score === A.score_max` (else `field_mismatch:composite_score`).
3. **Network & program pin:** Confirm `A.network === expectedNetwork` and `A.chain === CAIP2[expectedNetwork]` (else `network_mismatch`). If protocol pins `programId`, confirm `A.program_id === protocol.programId` (else `owner_mismatch`).
4. **Offline PDA derivation:** Compute `derived = PDA(["task", u64_le(A.task_id), base58_decode(A.client)], A.program_id)`. Reject with `pda_mismatch` if `derived !== A.account`.
5. **Offline `AttestationCert` digest (`vk=1`):** When `A.verification_kind === 1`, compute `keccak256(AttestationCert::encode())` per §3 and reject with `cert_digest_mismatch` if it differs from `A.verification_hash`.
6. **Optional local file hashes:**
   - If caller supplies `--statement <file>`: compute `sha256(statementBytes)` and reject with `statement_hash_mismatch` if `A.statement_commitment === null || hash !== A.statement_commitment`.
   - If caller supplies `--artifact <file>`: compute `sha256(artifactBytes)` and reject with `artifact_hash_mismatch` if `A.artifact_hash === null || hash !== A.artifact_hash`.

### Step 2 — Cluster Genesis Pin (1 RPC Call)
Call `getGenesisHash()` and confirm it matches the pinned genesis hash for `expectedNetwork`:
- `mainnet`: `5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d`
- `devnet`: `EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG`

Reject with `network_mismatch` otherwise.

### Step 3a — Tier 1: Live PDA (`settlement.state === "verified"`, `mode: "live_pda"`)
1. Call `getAccountInfo(A.account)`. If `null`, reject with `account_closed`.
2. Verify `owner === A.program_id` (`owner_mismatch`), Anchor discriminator `sha256("account:" + A.account_kind)[0..8]` (`discriminator_mismatch`), and decode `Task` fields.
3. Verify equality for `task_id`, `client`, `agent`, `platform`, `composite_score`, `verification_hash`, `content_hash`, `content_id_hash`, `verified_at` (±1s), `verification_kind` (when account body >= 288 bytes), optional `settlement.payment_amount` & `settlement.fee_amount`, and `state === "verified"`.
4. If `settlement.verify_tx_signature` is present and the RPC supports `getTransaction`, optionally fetch and verify `verify_tx` per Step 3b.1 (at `"confirmed"` commitment) so a forged `verify_tx_signature` is never accepted.

### Step 3b — Tier 2: Finalized Tx-Anchored (`settlement.state === "finalized" | "resolved_agent_won"`, `mode: "tx_finalized"`)

All transaction fetches use `commitment: "finalized"`, `encoding: "base64"`, `maxSupportedTransactionVersion: 0`, resolving v0 Address Lookup Table indices via `meta.loadedAddresses`.

1. **Fetch & verify `verify_tx` (`A.settlement.verify_tx_signature`):**
   - If `getTransaction` returns `null`, call `getFirstAvailableBlock()`:
     - If `firstAvailableBlock > 0`, reject with **`rpc_history_pruned`** (never false-negative as `tx_not_found`).
     - Otherwise reject with **`tx_not_found`**.
   - Require `meta !== null && meta.err === null` (else `tx_failed`).
   - Parse wire transaction (legacy or v0 + `meta.loadedAddresses`) and locate a **top-level** instruction targeting `A.program_id` with discriminator:
     - `sha256("global:verify_task_attested")[0..8]` when `A.verification_kind === 1`, or
     - `sha256("global:verify_task")[0..8]` when `A.verification_kind === 0`.
     Reject with `instruction_not_found` if absent or malformed.
   - Verify instruction accounts:
     - `accounts[0] === A.account`
     - `accounts[1] === PDA(["shillbot_global"], A.program_id)`
     - `accounts[2]` is a required transaction signer (`accountKeyIndex < header.numRequiredSignatures`), and if `A.attester` is non-null, `accounts[2] === A.attester`.
   - Verify Borsh instruction arguments `(score: u64 LE, verification_hash: [u8; 32])` match `A.composite_score` and `A.verification_hash`.
   - Parse `meta.logMessages` with the **SVM invoke-stack parser** (§5), rejecting `"Log truncated"` with `logs_truncated`. Locate a depth-1 `TaskVerified` event emitted by `A.program_id` and assert `task_id`, `composite_score`, `verification_hash` (and `payment_amount`/`fee_amount` if present in `settlement`) match.
   - Require `verify_tx.blockTime !== null` and `|verify_tx.blockTime - unix(A.verified_at)| <= 1` (else `field_mismatch:verified_at`).
   - If a depth-1 `WorkSubmitted` event from `A.program_id` for `A.task_id` is also present in `verify_tx` (M2 single-tx bundle), assert `WorkSubmitted.agent === A.agent` and (when `A.content_id_hash !== null`) `WorkSubmitted.content_id_hash === A.content_id_hash`.

2. **Fetch & verify `finalize_tx` (`A.settlement.finalize_tx_signature`):**
   - Fetch with `commitment: "finalized"` and apply the same `getFirstAvailableBlock()` check (`rpc_history_pruned` vs `tx_not_found`).
   - Require `meta !== null && meta.err === null` (else `tx_failed`) and `verify_tx.slot < finalize_tx.slot` (else `tx_order_invalid`).
   - Locate the **top-level** settlement instruction targeting `A.program_id`:
     - When `settlement.state === "finalized"`: discriminator `sha256("global:finalize_task")[0..8]` (8-byte data), `accounts[0] === A.account`, `accounts[1] === global_state_pda`, `accounts[3] === A.client`. Require depth-1 `TaskFinalized` event from `A.program_id` matching `task_id === A.task_id`, `agent === A.agent`, `payment_amount === taskVerified.payment_amount` (and `settlement.payment_amount` if present), `fee_amount === taskVerified.fee_amount` (and `settlement.fee_amount` if present).
     - When `settlement.state === "resolved_agent_won"`: accept EITHER:
       - `resolve_challenge` (`sha256("global:resolve_challenge")[0..8]`, 9-byte data with `challenger_won === 0 (false)`), `accounts[0] === A.account`, `accounts[2] === global_state_pda`, `accounts[3]` is a transaction signer, `accounts[5] === A.client`, plus depth-1 `ChallengeResolved` event with `task_id === A.task_id` and `challenger_won === false`; OR
       - `resolve_challenge_default` (`sha256("global:resolve_challenge_default")[0..8]`, 8-byte data), `accounts[0] === A.account`, `accounts[2] === global_state_pda`, `accounts[4] === A.client`, plus depth-1 `ChallengeDefaultResolved` event with `task_id === A.task_id`, `payment_amount === taskVerified.payment_amount`, `fee_amount === taskVerified.fee_amount`.
       - For `resolved_agent_won`, `A.agent` MUST be bound strictly via a depth-1 `WorkSubmitted` event (bundled inside `verify_tx`, supplied via `settlement.submit_tx_signature`, or auto-discovered from `submit_work`/`submit_work_session` in the same `[create_tx, verify_tx]` lifecycle). Verifiers MUST NOT rely on `resolve_challenge` `accounts[4]` or `resolve_challenge_default` `accounts[3]` alone, because C2 `extension-credit` routing places `task.payout_to` (the `Advance` PDA) in that account slot.
   - **Anchor `platform` & `content_hash` via `create_tx`:** Validate `settlement.create_tx_signature` (or walk backwards from `verify_tx` through the same PDA lifecycle to locate `create_task`), confirming `create_task` instruction args (`nonce === task_id`, `platform === A.platform`, `content_hash === A.content_hash` when non-null, `verification_kind`) and depth-1 `TaskCreated` event (`task_id`, `client`, `platform`), with zero lifecycle-breaking `A.program_id` transactions between `create_tx` and `verify_tx`.
   - If `A.settlement.finalized_at` is non-null, require `finalize_tx.blockTime !== null` and `|finalize_tx.blockTime - unix(A.settlement.finalized_at)| <= 1`.

3. **Anti-PDA-Reuse Continuity Check:**
   Because `Task` PDAs are seeded on `["task", nonce, client]` and closed on settlement/expiry, a client could reuse the same `nonce` after an overturned task closes to splice `verify_tx_1` with `finalize_tx_2`.
   - Paginate `getSignaturesForAddress(A.account, { before, until: verify_tx_signature, limit: 100, commitment: "finalized" })` up to a bounded cap of **5 pages (500 raw signatures)**.
   - If the 5-page / 500-signature cap is exhausted without reaching `verify_tx_signature`, fail closed with **`pda_lifecycle_discontinuous`**.
   - For every intermediate signature with `err === null`:
     - Fetch the transaction (`finalized`); if `null`, return `rpc_history_pruned` (if `firstAvailableBlock > 0`) else `pda_lifecycle_discontinuous`.
     - **Filter for `A.program_id`:** If `A.program_id` does not appear in the transaction's top-level instructions or `resolvedAccountKeys`, skip the transaction (immune to third-party Memo/SOL-transfer spam griefing).
     - For transactions invoking `A.program_id`: reject with `logs_truncated` if `"Log truncated"` appears, and reject with **`pda_lifecycle_discontinuous`** if ANY instruction targeting `A.program_id` referencing `A.account` executes `create_task`, `finalize_task`, `resolve_challenge`, `resolve_challenge_default`, `expire_task`, or `emergency_return`, OR if any SVM-scoped event from `A.program_id` emits `TaskCreated`, `TaskFinalized`, `ChallengeResolved`, `ChallengeDefaultResolved`, `TaskExpired`, or `EmergencyReturn` for `A.task_id`.

---

## 5. SVM Invoke-Stack Event Parsing

Solana runtime log lines follow a strict invoke-stack grammar:
- `Program <program_id> invoke [<depth>]` — pushes `<program_id>` onto the stack (`depth` MUST equal `stack.length + 1`).
- `Program <program_id> success` / `Program <program_id> failed: ...` — pops `<program_id>` from the top of the stack (MUST match top of stack).
- `Program data: <base64>` — emitted by `sol_log_data` exclusively for the program currently at the top of the stack.
- `Log truncated` — runtime exceeded the 10 KB log buffer; verifiers MUST fail closed with `logs_truncated`.

Verifiers MUST NOT scan `Program data:` lines without tracking the invoke stack, and MUST only accept Shillbot events emitted when `stack.length === 1 && stack[0] === A.program_id`.

---

## 6. Closed Failure-Reason Taxonomy

| Failure Reason | Meaning |
|---|---|
| `schema_invalid:<field>` | Missing or malformed field per §2. |
| `score_above_max` | `composite_score > score_max`. |
| `network_mismatch` | `network`, `chain`, caller pin, or `getGenesisHash()` disagrees. |
| `owner_mismatch` | Account owner or `program_id` disagrees with pinned protocol program. |
| `pda_mismatch` | `PDA(["task", u64_le(task_id), client], program_id) !== account`. |
| `cert_digest_mismatch` | Offline `keccak256(AttestationCert::encode()) !== verification_hash`. |
| `statement_hash_mismatch` | Local `--statement` SHA-256 disagrees with `statement_commitment`. |
| `artifact_hash_mismatch` | Local `--artifact` SHA-256 disagrees with `artifact_hash`. |
| `account_closed` | Live-PDA (`state === "verified"`) `getAccountInfo` returned `null`. |
| `discriminator_mismatch` | Live-PDA 8-byte Anchor account discriminator mismatch. |
| `field_mismatch:<field>` | Claimed wire field disagrees with on-chain state, tx instruction, or event. |
| `state_invalid` | On-chain or claimed state is not attestable under protocol policy. |
| `rpc_history_pruned` | `getTransaction` returned `null` and `getFirstAvailableBlock() > 0` (non-archival RPC). Point `--rpc` or `SOLANA_RPC_URL` at an archival Solana RPC endpoint. |
| `tx_not_found` | `getTransaction` returned `null` on an archival RPC (`firstAvailableBlock === 0`). |
| `tx_failed` | `meta === null` or `meta.err !== null` on `verify_tx` or `finalize_tx`. |
| `tx_order_invalid` | `verify_tx.slot >= finalize_tx.slot`. |
| `logs_truncated` | `meta.logMessages` is missing or contains `"Log truncated"`. |
| `instruction_not_found` | Expected top-level Shillbot instruction missing or malformed in tx. |
| `event_not_found` | Expected SVM-scoped depth-1 Anchor event missing from tx logs. |
| `pda_lifecycle_discontinuous` | Anti-PDA-reuse check exceeded bounded 5-page / 500-signature cap or detected an intervening lifecycle break (`create_task`, `finalize_task`, `resolve_challenge`, `resolve_challenge_default`, `expire_task`, `emergency_return`). |
| `rpc_method_unsupported` | Supplied RPC connection lacks `getTransaction` / `getSignaturesForAddress` required for finalized `vow/v2` verification. |

---

## 7. Future Evolution (Phase 2 — Deferred)

Whenever `programs/shillbot` next undergoes a planned upgrade and full audit for a higher-priority protocol change, adding `pub verification_hash: [u8; 32]` to `TaskFinalized` (0 rent, 0 account layout change) will make `finalize_tx` self-contained and allow verifiers to skip the 1-call `getSignaturesForAddress` continuity query for post-upgrade tasks. Until then, Step 3b.3 provides full splice-attack soundness with zero program changes.
