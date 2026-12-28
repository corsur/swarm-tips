import bs58 from "bs58";
import type {
  AasV1Attestation,
  FailureReason,
  VowV2Attestation,
  VowV2SettlementState,
} from "./types.js";

/** Canonical Solana CAIP-2 identifiers pinned to `"mainnet"` and `"devnet"`. */
export const SOLANA_CAIP2_BY_NETWORK: Readonly<Record<"mainnet" | "devnet", string>> = {
  mainnet: "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
  devnet: "solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1",
};

const VALID_V2_STATES = new Set<VowV2SettlementState>([
  "verified",
  "finalized",
  "resolved_agent_won",
]);

/**
 * Step 1 — schema check (auto-dispatches `vow/v1` and `vow/v2`).
 * Returns the first failure reason encountered, or `null` if valid.
 *
 * Pure — no RPC, no I/O.
 */
export function checkSchema(input: unknown): FailureReason | null {
  if (!isPlainObject(input)) {
    return "schema_invalid:<root>";
  }
  const version = input.version;
  if (version === "vow/v1") {
    return checkSchemaV1(input);
  }
  if (version === "vow/v2") {
    return checkSchemaV2(input);
  }
  return "schema_invalid:version";
}

/**
 * Strict schema check for VOW v1 (`docs/specs/vow-v1.md` §4).
 */
export function checkSchemaV1(input: unknown): FailureReason | null {
  if (!isPlainObject(input)) {
    return "schema_invalid:<root>";
  }
  const a = input;

  if (a.version !== "vow/v1") return "schema_invalid:version";
  if (!isPubkey(a.program_id)) return "schema_invalid:program_id";
  if (!isPubkey(a.account)) return "schema_invalid:account";
  if (!isPubkey(a.client)) return "schema_invalid:client";
  if (!isPubkey(a.agent)) return "schema_invalid:agent";
  if (a.oracle_feed !== null && !isPubkey(a.oracle_feed)) {
    return "schema_invalid:oracle_feed";
  }

  if (a.network !== "mainnet" && a.network !== "devnet") {
    return "schema_invalid:network";
  }

  if (!isU8Number(a.platform)) return "schema_invalid:platform";

  if (!isDecimalU64(a.task_id)) return "schema_invalid:task_id";
  if (!isDecimalU64(a.composite_score)) return "schema_invalid:composite_score";
  if (!isDecimalU64(a.score_max)) return "schema_invalid:score_max";

  if (!isHex32(a.verification_hash)) return "schema_invalid:verification_hash";
  if (!isHex32(a.content_hash)) return "schema_invalid:content_hash";
  if (!isHex32(a.content_id_hash)) return "schema_invalid:content_id_hash";

  if (!isEnumString(a.state)) return "schema_invalid:state";
  if (!isEnumString(a.account_kind)) return "schema_invalid:account_kind";

  if (!isRfc3339NoFraction(a.verified_at)) {
    return "schema_invalid:verified_at";
  }

  if (a.extensions !== undefined && !isPlainObject(a.extensions)) {
    return "schema_invalid:extensions";
  }

  if (
    a.verifier_instructions !== undefined &&
    typeof a.verifier_instructions !== "string"
  ) {
    return "schema_invalid:verifier_instructions";
  }

  return null;
}

/**
 * Strict schema check for VOW v2 (`docs/specs/vow-v2.md` §2).
 */
export function checkSchemaV2(input: unknown): FailureReason | null {
  if (!isPlainObject(input)) {
    return "schema_invalid:<root>";
  }
  const a = input;

  if (a.version !== "vow/v2") return "schema_invalid:version";
  if (!isSolanaCaip2(a.chain)) return "schema_invalid:chain";
  if (a.network !== "mainnet" && a.network !== "devnet") {
    return "schema_invalid:network";
  }
  if (!isPubkey(a.program_id)) return "schema_invalid:program_id";
  if (!isPubkey(a.account)) return "schema_invalid:account";
  if (!isEnumString(a.account_kind)) return "schema_invalid:account_kind";
  if (!isDecimalU64(a.task_id)) return "schema_invalid:task_id";
  if (!isPubkey(a.client)) return "schema_invalid:client";
  if (!isPubkey(a.agent)) return "schema_invalid:agent";

  if (
    typeof a.state !== "string" ||
    !VALID_V2_STATES.has(a.state as VowV2SettlementState)
  ) {
    return "schema_invalid:state";
  }
  const state = a.state as VowV2SettlementState;

  if (!isU8Number(a.platform)) return "schema_invalid:platform";
  if (a.verification_kind !== 0 && a.verification_kind !== 1) {
    return "schema_invalid:verification_kind";
  }
  const vk = a.verification_kind;

  if (vk === 1) {
    if (!isHex32(a.policy_id)) return "schema_invalid:policy_id";
    if (!isHex32(a.statement_commitment)) {
      return "schema_invalid:statement_commitment";
    }
    if (!isHex32(a.artifact_hash)) return "schema_invalid:artifact_hash";
  } else {
    // P1-02: vk=0 (OracleMetrics) does NOT commit to AttestationCert preimage fields on-chain;
    // forbid non-null vk=1-only fields so verifiers cannot be spoofed with unanchored hashes.
    if (a.policy_id !== null && a.policy_id !== undefined) {
      return "schema_invalid:policy_id";
    }
    if (a.statement_commitment !== null && a.statement_commitment !== undefined) {
      return "schema_invalid:statement_commitment";
    }
    if (a.artifact_hash !== null && a.artifact_hash !== undefined) {
      return "schema_invalid:artifact_hash";
    }
    if (a.attester !== null && a.attester !== undefined) {
      return "schema_invalid:attester";
    }
  }

  if (!isDecimalU64(a.composite_score)) return "schema_invalid:composite_score";
  if (!isDecimalU64(a.score_max)) return "schema_invalid:score_max";
  if (!isRfc3339NoFraction(a.verified_at)) return "schema_invalid:verified_at";
  if (!isHex32(a.verification_hash)) return "schema_invalid:verification_hash";

  if (state === "verified") {
    if (!isHex32(a.content_hash)) return "schema_invalid:content_hash";
    if (!isHex32(a.content_id_hash)) return "schema_invalid:content_id_hash";
  } else {
    if (
      a.content_hash !== null &&
      a.content_hash !== undefined &&
      !isHex32(a.content_hash)
    ) {
      return "schema_invalid:content_hash";
    }
    if (
      a.content_id_hash !== null &&
      a.content_id_hash !== undefined &&
      !isHex32(a.content_id_hash)
    ) {
      return "schema_invalid:content_id_hash";
    }
  }

  if (a.oracle_feed !== null && !isPubkey(a.oracle_feed)) {
    return "schema_invalid:oracle_feed";
  }
  if (
    a.attester !== undefined &&
    a.attester !== null &&
    !isPubkey(a.attester)
  ) {
    return "schema_invalid:attester";
  }

  if (!isPlainObject(a.settlement)) {
    return "schema_invalid:settlement";
  }
  const s = a.settlement;
  if (s.state !== state) {
    return "schema_invalid:settlement.state";
  }

  const isFinalizedTier =
    state === "finalized" || state === "resolved_agent_won";

  if (isFinalizedTier) {
    if (!isSolanaSignature(s.verify_tx_signature)) {
      return "schema_invalid:settlement.verify_tx_signature";
    }
    if (!isSolanaSignature(s.finalize_tx_signature)) {
      return "schema_invalid:settlement.finalize_tx_signature";
    }
    if (
      s.finalized_at !== undefined &&
      s.finalized_at !== null &&
      !isRfc3339NoFraction(s.finalized_at)
    ) {
      return "schema_invalid:settlement.finalized_at";
    }
  } else {
    if (
      s.verify_tx_signature !== undefined &&
      s.verify_tx_signature !== null &&
      !isSolanaSignature(s.verify_tx_signature)
    ) {
      return "schema_invalid:settlement.verify_tx_signature";
    }
    // ISA-SDK-5: Live-PDA (`state === "verified"`) receipts MUST NOT carry finalized-only
    // settlement fields (`finalize_tx_signature`, `finalized_at`).
    if (s.finalize_tx_signature !== undefined && s.finalize_tx_signature !== null) {
      return "schema_invalid:settlement.finalize_tx_signature";
    }
    if (s.finalized_at !== undefined && s.finalized_at !== null) {
      return "schema_invalid:settlement.finalized_at";
    }
  }

  if (
    s.create_tx_signature !== undefined &&
    s.create_tx_signature !== null &&
    !isSolanaSignature(s.create_tx_signature)
  ) {
    return "schema_invalid:settlement.create_tx_signature";
  }
  if (
    s.submit_tx_signature !== undefined &&
    s.submit_tx_signature !== null &&
    !isSolanaSignature(s.submit_tx_signature)
  ) {
    return "schema_invalid:settlement.submit_tx_signature";
  }
  if (
    s.payment_amount !== undefined &&
    s.payment_amount !== null &&
    !isDecimalU64(s.payment_amount)
  ) {
    return "schema_invalid:settlement.payment_amount";
  }
  if (
    s.fee_amount !== undefined &&
    s.fee_amount !== null &&
    !isDecimalU64(s.fee_amount)
  ) {
    return "schema_invalid:settlement.fee_amount";
  }

  if (a.extensions !== undefined && !isPlainObject(a.extensions)) {
    return "schema_invalid:extensions";
  }
  if (
    a.verifier_instructions !== undefined &&
    typeof a.verifier_instructions !== "string"
  ) {
    return "schema_invalid:verifier_instructions";
  }

  return null;
}

/** Base58, decodes to exactly 32 bytes. */
function isPubkey(v: unknown): boolean {
  if (typeof v !== "string" || v.length === 0) return false;
  try {
    const bytes = bs58.decode(v);
    return bytes.length === 32;
  } catch {
    return false;
  }
}

/** Base58 Solana Ed25519 signature, decodes to exactly 64 bytes. */
export function isSolanaSignature(v: unknown): boolean {
  if (typeof v !== "string" || v.length < 64 || v.length > 96) return false;
  try {
    const bytes = bs58.decode(v);
    return bytes.length === 64;
  } catch {
    return false;
  }
}

/** CAIP-2 Solana chain string: `solana:<1..=32 base58 chars>`. */
function isSolanaCaip2(v: unknown): boolean {
  return typeof v === "string" && /^solana:[1-9A-HJ-NP-Za-km-z]{1,32}$/.test(v);
}

/** JSON number in [0, 255]. */
function isU8Number(v: unknown): boolean {
  return typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= 255;
}

/**
 * Decimal string matching ^[0-9]+$, no leading zeros except the literal
 * "0", fits in u64 (max 18446744073709551615 = 2^64 - 1).
 */
function isDecimalU64(v: unknown): boolean {
  if (typeof v !== "string") return false;
  if (!/^[0-9]+$/.test(v)) return false;
  if (v.length > 1 && v.startsWith("0")) return false;
  // Compare as BigInt to avoid Number precision loss.
  try {
    const n = BigInt(v);
    return n >= 0n && n <= U64_MAX;
  } catch {
    return false;
  }
}

const U64_MAX = (1n << 64n) - 1n;

/** Lowercase hex of length 64 (= 32 bytes). */
function isHex32(v: unknown): boolean {
  return typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
}

/** Non-empty, no whitespace. Lowercase optional (verifiers tolerate). */
function isEnumString(v: unknown): boolean {
  return typeof v === "string" && v.length > 0 && !/\s/.test(v);
}

/**
 * RFC 3339 timestamp with NO fractional seconds. Either `Z` or `+00:00`
 * UTC offset (per spec §3 row for `verified_at`). Verifiers MUST accept
 * both forms.
 */
function isRfc3339NoFraction(v: unknown): boolean {
  if (typeof v !== "string") return false;
  // Anchor pattern: YYYY-MM-DDTHH:MM:SS{Z|+00:00}
  // No fractional seconds (".123" is rejected).
  const pattern =
    /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(Z|\+00:00)$/;
  if (!pattern.test(v)) return false;
  // Round-trip via Date to confirm the components describe a real
  // moment (rejects e.g. "2026-13-32T25:61:99Z" and rollover dates like "2026-02-31T00:00:00Z").
  const ms = Date.parse(v);
  if (Number.isNaN(ms)) return false;
  const canonicalZ = v.replace(/\+00:00$/, "Z");
  return new Date(ms).toISOString().replace(/\.\d+Z$/, "Z") === canonicalZ;
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/**
 * Once `checkSchema` / `checkSchemaV1` passes, narrow the input to `AasV1Attestation`.
 * Pure runtime cast — no defensive checks (those already ran).
 */
export function asV1(a: unknown): AasV1Attestation {
  return a as AasV1Attestation;
}

/**
 * Once `checkSchema` / `checkSchemaV2` passes, narrow the input to `VowV2Attestation`.
 * Pure runtime cast — no defensive checks (those already ran).
 */
export function asV2(a: unknown): VowV2Attestation {
  return a as VowV2Attestation;
}
