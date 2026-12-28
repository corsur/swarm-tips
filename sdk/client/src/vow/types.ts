/**
 * VOW v1 wire format. Mirrors the type table in
 * `docs/specs/vow-v1.md` §3. All u64-typed on-chain values are
 * decimal strings on the wire (per v1 §3 to avoid JS
 * Number.MAX_SAFE_INTEGER truncation).
 */
export interface VowV1Attestation {
  version: "vow/v1";
  network: "mainnet" | "devnet";
  program_id: string;
  account: string;
  account_kind: string;
  task_id: string;
  client: string;
  agent: string;
  state: string;
  platform: number;
  composite_score: string;
  score_max: string;
  verified_at: string;
  verification_hash: string;
  content_hash: string;
  content_id_hash: string;
  oracle_feed: string | null;
  verifier_instructions?: string;
  extensions?: Record<string, unknown>;
}

/**
 * Valid settlement states for VOW v2 attestations (`docs/specs/vow-v2.md` §2.2).
 */
export type VowV2SettlementState =
  | "verified"
  | "finalized"
  | "resolved_agent_won";

/**
 * Settlement proof anchor for Tier-1 live-PDA (`state === "verified"`) attestations (`ISA-SDK-5`).
 * Finalized-only fields (`finalize_tx_signature`, `finalized_at`) MUST be absent or `null`.
 */
export interface VowV2LiveSettlement {
  state: "verified";
  /** Optional base58 64-byte Solana signature of `verify_task_attested` / `verify_task`.
   *  When non-null, the verifier requires `getTransaction` and cryptographically validates it. */
  verify_tx_signature?: string | null;
  finalize_tx_signature?: null;
  /** Optional base58 signature of `create_task` (cryptographically verified when non-null). */
  create_tx_signature?: string | null;
  /** Optional base58 signature of `submit_work` / `submit_work_session` (cryptographically verified when non-null). */
  submit_tx_signature?: string | null;
  /** Optional decimal u64 string of lamports paid to the agent. */
  payment_amount?: string | null;
  /** Optional decimal u64 string of protocol fee lamports. */
  fee_amount?: string | null;
  finalized_at?: null;
}

/**
 * Settlement proof anchor for Tier-2 finalized (`state === "finalized" | "resolved_agent_won"`) attestations.
 */
export interface VowV2FinalizedSettlement {
  state: "finalized" | "resolved_agent_won";
  /** Required base58 64-byte Solana signature of `verify_task_attested` / `verify_task`. */
  verify_tx_signature: string;
  /** Required base58 64-byte Solana signature of `finalize_task`, `resolve_challenge(challenger_won=false)`,
   *  or `resolve_challenge_default`. */
  finalize_tx_signature: string;
  /** Optional base58 signature of `create_task`. */
  create_tx_signature?: string | null;
  /** Optional base58 signature of `submit_work` / `submit_work_session`. */
  submit_tx_signature?: string | null;
  /** Optional decimal u64 string of lamports paid to the agent. */
  payment_amount?: string | null;
  /** Optional decimal u64 string of protocol fee lamports. */
  fee_amount?: string | null;
  /** Optional RFC 3339 UTC timestamp (no fractional seconds) of finalization. */
  finalized_at?: string | null;
}

/**
 * Settlement proof anchor embedded in every VOW v2 attestation.
 */
export type VowV2Settlement = VowV2LiveSettlement | VowV2FinalizedSettlement;

/**
 * VOW v2 Hybrid Two-Tier wire format (`docs/specs/vow-v2.md` §2).
 * Supports both live-PDA (`verified`) and permanently closed post-finalize
 * (`finalized` / `resolved_agent_won`) verification with offline `AttestationCert`
 * `keccak256` preimage binding.
 */
export interface VowV2Attestation {
  version: "vow/v2";
  /** CAIP-2 chain ID: `"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp"` (mainnet)
   *  or `"solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1"` (devnet). */
  chain: string;
  network: "mainnet" | "devnet";
  program_id: string;
  account: string;
  account_kind: string;
  task_id: string;
  client: string;
  agent: string;
  state: VowV2SettlementState;
  platform: number;
  /** `0` = OracleMetrics (`verify_task`), `1` = DeterministicAttested (`verify_task_attested`). */
  verification_kind: 0 | 1;
  /** Lowercase 64-char hex keccak256 policy manifest ID (required when `verification_kind === 1`). */
  policy_id: string | null;
  /** Lowercase 64-char hex SHA-256 of canonical statement/spec (required when `verification_kind === 1`). */
  statement_commitment: string | null;
  /** Lowercase 64-char hex SHA-256 of submitted artifact bytes (required when `verification_kind === 1`). */
  artifact_hash: string | null;
  composite_score: string;
  score_max: string;
  verified_at: string;
  verification_hash: string;
  content_hash: string | null;
  content_id_hash: string | null;
  oracle_feed: string | null;
  /** Optional base58 pubkey of the `oracle_authority` signer on `verify_tx`. */
  attester?: string | null;
  settlement: VowV2Settlement;
  verifier_instructions?: string;
  extensions?: Record<string, unknown>;
}

export type VowAttestation = VowV1Attestation | VowV2Attestation;

/** Verification tier executed by the verifier. */
export type VowVerificationMode = "live_pda" | "tx_finalized";

/**
 * Closed taxonomy of failure reasons across VOW v1 (`docs/specs/vow-v1.md` §4)
 * and VOW v2 (`docs/specs/vow-v2.md` §6).
 */
export type FailureReason =
  | `schema_invalid:${string}`
  | "network_mismatch"
  | "account_closed"
  | "owner_mismatch"
  | "discriminator_mismatch"
  | `field_mismatch:${string}`
  | "score_above_max"
  | "state_invalid"
  | "pda_mismatch"
  | "cert_digest_mismatch"
  | "statement_hash_mismatch"
  | "artifact_hash_mismatch"
  | "rpc_history_pruned"
  | "tx_not_found"
  | "tx_failed"
  | "tx_order_invalid"
  | "logs_truncated"
  | "instruction_not_found"
  | "event_not_found"
  | "pda_lifecycle_discontinuous"
  | "rpc_method_unsupported";

/**
 * @deprecated Renamed to {@link VowV1Attestation} when the standard became VOW
 * (Verifiable On-chain Work) on 2026-07-10. The wire format is `vow/v1`; this
 * alias only keeps existing importers compiling and will be removed.
 */
export type AasV1Attestation = VowV1Attestation;

export interface VowVerificationChecks {
  pda_derived?: boolean;
  cert_digest_verified?: boolean;
  statement_hash_verified?: boolean;
  artifact_hash_verified?: boolean;
  continuity_verified?: boolean;
  verify_tx_verified?: boolean;
  create_slot?: number;
  verify_slot?: number;
  finalize_slot?: number;
}

export type Verdict =
  | {
      valid: true;
      attestation: VowAttestation;
      checked_at: string;
      rpc_endpoint: string;
      mode?: VowVerificationMode;
      checks?: VowVerificationChecks;
    }
  | {
      valid: false;
      attestation: VowAttestation;
      checked_at: string;
      rpc_endpoint: string;
      failure_reason: FailureReason;
      mode?: VowVerificationMode;
      hint?: string;
    };

/**
 * Decoded representation of the on-chain account body (sans the 8-byte
 * Anchor discriminator). The reference shillbot decoder lives in
 * `decoders/shillbot.ts`; protocols emit their own decoder for VOW
 * conformance. The verifier compares each field below to the
 * attestation's wire-format claim.
 */
export interface DecodedAccount {
  task_id: bigint;
  client: string;
  agent: string;
  state: number;
  composite_score: bigint;
  verified_at: bigint;
  verification_hash: string;
  content_hash: string;
  content_id_hash: string;
  platform?: number;
  payment_amount?: bigint;
  fee_amount?: bigint;
  verification_kind?: number;
  oracle_feed?: string | null;
}

/**
 * Per-protocol pluggable decoder. The verifier calls this with the
 * raw account bytes (after stripping the 8-byte Anchor discriminator)
 * and the attestation's `account_kind` for routing.
 */
export type AccountDecoder = (
  data: Uint8Array,
  accountKind: string
) => DecodedAccount;

/**
 * Per-protocol state-name resolver. The verifier calls this to map the
 * decoded `state` u8 (e.g. 3) to the published lower-case enum name
 * (e.g. "verified"). Protocols that publish their state enum under a
 * different naming convention can pass a custom resolver.
 *
 * Returns `null` for unknown discriminants — the verifier treats that
 * as `state_invalid`.
 */
export type StateResolver = (
  state: number,
  accountKind: string
) => string | null;

/**
 * Per-protocol "states valid for attestation" lookup. Per spec §4 step
 * 7, protocols publish which on-chain states are attestable. The
 * verifier rejects an attestation whose `state` isn't in this list.
 *
 * Shillbot exports `["verified"]` for live-PDA mode. Other protocols
 * MAY allow multiple states.
 */
export type ValidStates = (accountKind: string) => readonly string[];

/**
 * The three pluggable hooks a non-Shillbot protocol passes when calling
 * the verifier. For Shillbot, `sdk/client/src/vow/decoders/shillbot.ts`
 * exports all three with the canonical Task layout, TaskState enum,
 * and the `["verified"]`-only live-PDA attestation policy.
 */
export interface ProtocolHandler {
  decode: AccountDecoder;
  resolveState: StateResolver;
  validStates: ValidStates;
  programId?: string;
  scoreMax?: bigint | number | string;
}
