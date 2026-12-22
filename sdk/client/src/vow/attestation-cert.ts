import { keccak_256 } from "@noble/hashes/sha3.js";
import bs58 from "bs58";

/**
 * Exact `keccak256("SWARM_ATTEST_V1")` domain separator, matching
 * `crates/chain-core/src/verify_schema.rs::ATTEST_MAGIC`.
 */
export const ATTEST_MAGIC: Uint8Array = Uint8Array.from([
  0xbf, 0x58, 0xed, 0xde, 0xf1, 0x6c, 0x0f, 0x8d, 0x19, 0xb1, 0x09, 0x88, 0x73, 0xeb, 0x58, 0xca,
  0xbb, 0x7a, 0xa9, 0x8c, 0xa4, 0x0b, 0x6e, 0x0a, 0xa0, 0x3d, 0x9c, 0xd1, 0xd9, 0x96, 0x34, 0xec,
]);

/** Schema version word (`u16 = 1`), matching `VERIFY_SCHEMA_VERSION`. */
export const VERIFY_SCHEMA_VERSION = 1;

/** Canonical encoded `AttestationCert` length: 10 × 32-byte big-endian words = 320 bytes. */
export const ATTESTATION_CERT_BYTES = 320;

const U64_MAX = (1n << 64n) - 1n;

export interface AttestationCertInput {
  /** CAIP-2 chain string (e.g. `"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp"`). Ignored when `chainTag` is provided. */
  chain?: string;
  /** Precomputed 32-byte `chain_tag` (`Uint8Array` or 64-char hex, optional `0x` prefix). */
  chainTag?: Uint8Array | string;
  /** Base58 32-byte Solana program ID. Ignored when `contract` is provided. */
  programId?: string;
  /** Precomputed 32-byte contract word (`Uint8Array` or 64-char hex, optional `0x` prefix). */
  contract?: Uint8Array | string;
  /** On-chain task/subject u64 identifier. */
  subjectId: bigint | number | string;
  /** `VerificationKind` u8 (`0` = OracleMetrics, `1` = DeterministicAttested). */
  verificationKind: number;
  /** 32-byte SHA-256 of canonical statement/spec (`Uint8Array` or 64-char hex). */
  statementCommitment: Uint8Array | string;
  /** 32-byte keccak256 of policy manifest bytes (`Uint8Array` or 64-char hex). */
  policyId: Uint8Array | string;
  /** 32-byte SHA-256 of submitted artifact bytes (`Uint8Array` or 64-char hex). */
  artifactHash: Uint8Array | string;
  /** On-chain u64 verification score. */
  score: bigint | number | string;
}

/**
 * Compute `chain_tag = keccak256(utf8(caip2Chain))`, matching `chain-core` / `chain-registry`.
 */
export function chainTagFromCaip2(chain: string): Uint8Array {
  if (typeof chain !== "string" || chain.length === 0) {
    throw new Error("CAIP-2 chain string must be non-empty");
  }
  return keccak_256(new TextEncoder().encode(chain));
}

function parseBytes32(input: Uint8Array | string, label: string): Uint8Array {
  if (input instanceof Uint8Array) {
    if (input.length !== 32) {
      throw new Error(`${label} must be exactly 32 bytes, got ${input.length}`);
    }
    return input;
  }
  if (typeof input !== "string") {
    throw new Error(`${label} must be a 32-byte Uint8Array or 64-char hex string`);
  }
  const clean = input.startsWith("0x") || input.startsWith("0X") ? input.slice(2) : input;
  if (!/^[0-9a-fA-F]{64}$/.test(clean)) {
    throw new Error(`${label} must be 64 hex characters`);
  }
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i++) {
    out[i] = parseInt(clean.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function parseU64BigInt(input: bigint | number | string, label: string): bigint {
  let n: bigint;
  if (typeof input === "bigint") {
    n = input;
  } else if (typeof input === "number") {
    if (!Number.isSafeInteger(input) || input < 0) {
      throw new Error(`${label} must be a non-negative safe integer`);
    }
    n = BigInt(input);
  } else if (typeof input === "string") {
    if (!/^[0-9]+$/.test(input)) {
      throw new Error(`${label} must be a canonical non-negative decimal string`);
    }
    n = BigInt(input);
  } else {
    throw new Error(`Invalid ${label}`);
  }
  if (n < 0n || n > U64_MAX) {
    throw new Error(`${label} out of u64 range: ${n.toString()}`);
  }
  return n;
}

function writeU64WordBe(buf: Uint8Array, wordOffset: number, value: bigint): void {
  // First 24 bytes are already zero-initialized; write 8-byte big-endian u64 into bytes [24..32].
  const view = new DataView(buf.buffer, buf.byteOffset + wordOffset + 24, 8);
  view.setBigUint64(0, value, false);
}

function bytesToHexLower(bytes: Uint8Array): string {
  let hex = "";
  for (let i = 0; i < bytes.length; i++) {
    hex += bytes[i].toString(16).padStart(2, "0");
  }
  return hex;
}

/**
 * Encode `AttestationCert` to the canonical 320-byte (10 × 32-byte BE word) payload,
 * byte-for-byte identical to `crates/chain-core/src/verify_schema.rs::AttestationCert::encode`.
 */
export function encodeAttestationCert(input: AttestationCertInput): Uint8Array {
  const chainTag =
    input.chainTag !== undefined
      ? parseBytes32(input.chainTag, "chainTag")
      : input.chain !== undefined
        ? chainTagFromCaip2(input.chain)
        : (() => {
            throw new Error("Either chain or chainTag is required");
          })();

  const contract =
    input.contract !== undefined
      ? parseBytes32(input.contract, "contract")
      : input.programId !== undefined
        ? (() => {
            const raw = bs58.decode(input.programId);
            if (raw.length !== 32) {
              throw new Error(`programId must decode to 32 bytes, got ${raw.length}`);
            }
            return raw;
          })()
        : (() => {
            throw new Error("Either programId or contract is required");
          })();

  const subjectId = parseU64BigInt(input.subjectId, "subjectId");
  const score = parseU64BigInt(input.score, "score");

  if (
    !Number.isInteger(input.verificationKind) ||
    input.verificationKind < 0 ||
    input.verificationKind > 255
  ) {
    throw new Error(`verificationKind must be a u8, got ${String(input.verificationKind)}`);
  }

  const statementCommitment = parseBytes32(input.statementCommitment, "statementCommitment");
  const policyId = parseBytes32(input.policyId, "policyId");
  const artifactHash = parseBytes32(input.artifactHash, "artifactHash");

  const out = new Uint8Array(ATTESTATION_CERT_BYTES);
  // Word 0 [0..32]: ATTEST_MAGIC = keccak256("SWARM_ATTEST_V1")
  out.set(ATTEST_MAGIC, 0);
  // Word 1 [32..64]: VERIFY_SCHEMA_VERSION = 1 (u16 left-padded BE)
  out[62] = (VERIFY_SCHEMA_VERSION >> 8) & 0xff;
  out[63] = VERIFY_SCHEMA_VERSION & 0xff;
  // Word 2 [64..96]: chain_tag
  out.set(chainTag, 64);
  // Word 3 [96..128]: contract
  out.set(contract, 96);
  // Word 4 [128..160]: subject_id (u64 left-padded BE)
  writeU64WordBe(out, 128, subjectId);
  // Word 5 [160..192]: verification_kind (u8 left-padded BE)
  out[191] = input.verificationKind;
  // Word 6 [192..224]: statement_commitment
  out.set(statementCommitment, 192);
  // Word 7 [224..256]: policy_id
  out.set(policyId, 224);
  // Word 8 [256..288]: artifact_hash
  out.set(artifactHash, 256);
  // Word 9 [288..320]: score (u64 left-padded BE)
  writeU64WordBe(out, 288, score);

  return out;
}

/**
 * Compute raw 32-byte `keccak256(AttestationCert::encode())`, matching
 * `crates/chain-core/src/verify_schema.rs::AttestationCert::digest`.
 */
export function computeAttestationCertDigestBytes(input: AttestationCertInput): Uint8Array {
  return keccak_256(encodeAttestationCert(input));
}

/**
 * Compute lowercase 64-char hex `keccak256(AttestationCert::encode())` (no `0x` prefix),
 * matching the on-chain Solana `Task.verification_hash` for `verification_kind = 1`.
 */
export function computeAttestationCertDigest(input: AttestationCertInput): string {
  return bytesToHexLower(computeAttestationCertDigestBytes(input));
}
