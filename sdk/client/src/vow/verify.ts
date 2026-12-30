import bs58 from "bs58";
import { Buffer } from "buffer";
import { sha256 } from "js-sha256";
import { SwarmClientError } from "../errors.js";
import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import {
  type FetchLike,
  readBoundedText,
  safeFetch,
  validateSafeExternalHttpsUrl,
} from "../http.js";
import {
  asSolanaPublicKey,
  createSolanaJsonRpcClient,
  decodeWireSolanaTransaction,
  type ParsedWireSolanaTx,
  type SolanaLoadedAddresses,
  type SolanaSignatureInfo,
  type SolanaTransactionMeta,
} from "../solana/primitives.js";
import { computeAttestationCertDigest } from "./attestation-cert.js";
import {
  SHILLBOT_VOW_PROGRAM_ID,
  type ShillbotGlobalState,
  decodeShillbotGlobalState,
  deriveShillbotGlobalStatePda,
  deriveShillbotTaskPda,
  shillbotProtocol,
} from "./decoders/shillbot.js";
import { anchorDiscriminator, bytesEqual } from "./discriminator.js";
import {
  SHILLBOT_INSTRUCTION_DISCRIMINATORS,
  classifyLifecycleBreakingInstruction,
  decodeChallengeDefaultResolvedEvent,
  decodeChallengeResolvedEvent,
  decodeCreateTaskInstruction,
  decodeEmergencyReturnEvent,
  decodeResolveChallengeInstruction,
  decodeSubmitWorkInstruction,
  decodeTaskCreatedEvent,
  decodeTaskExpiredEvent,
  decodeTaskFinalizedEvent,
  decodeTaskReopenedEvent,
  decodeTaskVerifiedEvent,
  decodeVerifyTaskInstruction,
  decodeWorkSubmittedEvent,
  parseProgramLogEvents,
  type LifecycleBreakingInstructionKind,
  type ParsedProgramDataEvent,
  type TaskVerifiedEvent,
  type WorkSubmittedEvent,
} from "./events.js";
import {
  SOLANA_CAIP2_BY_NETWORK,
  asV1,
  asV2,
  checkSchemaV1,
  checkSchemaV2,
} from "./schema.js";
import type {
  AasV1Attestation,
  DecodedAccount,
  FailureReason,
  ProtocolHandler,
  Verdict,
  VowAttestation,
  VowV2Attestation,
  VowVerificationChecks,
  VowVerificationMode,
} from "./types.js";

/**
 * Minimal signature info shape accepted by VOW v2 continuity verification.
 * Satisfied both by `LightweightSolanaRpcClient` and `@solana/web3.js` `Connection`.
 */
export interface VowSignatureInfo {
  readonly signature: string;
  readonly slot: number;
  readonly err: unknown;
  readonly memo?: string | null;
  readonly blockTime?: number | null;
  readonly confirmationStatus?: "processed" | "confirmed" | "finalized" | null;
}

/**
 * Minimal RPC connection interface accepted by VOW verifiers.
 * Satisfied both by `@solana/web3.js` `Connection` and the built-in zero-Web3 JSON-RPC client.
 */
export interface VowRpcConnection {
  rpcEndpoint: string;
  getAccountInfo(
    publicKey: { toBase58(): string },
  ): Promise<{ data: Uint8Array; owner: { toBase58(): string } | string } | null>;
  getGenesisHash?: () => Promise<string>;
  getTransaction?(
    signature: string,
    opts?: {
      commitment?: "finalized" | "confirmed";
      maxSupportedTransactionVersion?: number;
    },
  ): Promise<unknown | null>;
  getSignaturesForAddress?(
    address: { toBase58(): string },
    opts?: {
      before?: string;
      until?: string;
      limit?: number;
      commitment?: "finalized" | "confirmed";
    },
    commitment?: "finalized" | "confirmed",
  ): Promise<Array<VowSignatureInfo | SolanaSignatureInfo>>;
  getFirstAvailableBlock?(): Promise<number>;
}

export const DEFAULT_SCORE_MAX = BigInt(PLATFORM_CONSTANTS.protocol.max_score);

/** Default maximum VOW attestation HTTP response size (`2 MiB`). */
export const DEFAULT_MAX_VOW_BYTES = 2 * 1024 * 1024;

const DEFAULT_VOW_SOLANA_RPC: Readonly<Record<"mainnet" | "devnet", string>> = {
  mainnet: "https://api.mainnet-beta.solana.com",
  devnet: "https://api.devnet.solana.com",
};

const CONTINUITY_PAGE_SIZE = 100;
const DEFAULT_CONTINUITY_MAX_PAGES = 20;
const CONTINUITY_TX_CONCURRENCY = 8;
const SHILLBOT_PLATFORM_MAX = 11;
const SHILLBOT_PLATFORM_LEAN_PROOF = 10;
const SHILLBOT_PLATFORM_ONCHAIN_ACTION = 11;

export interface FetchVowOptions {
  fetch?: FetchLike;
  /** Maximum response body size in bytes; default `2 * 1024 * 1024` (2 MiB). */
  maxBytes?: number;
  /** Explicitly opt in to `http://127.0.0.1`, `http://localhost`, or `http://[::1]` for local testing. */
  allowLocalhostHttp?: boolean;
  operation?: string;
}

export interface VerifyV2Options {
  expectedScoreMax?: bigint | number | string;
  expectedNetwork?: "mainnet" | "devnet";
  /** Optional raw statement bytes (`--statement <file>`) verified via SHA-256 against `statement_commitment`. */
  statementBytes?: Uint8Array;
  /** Optional raw artifact bytes (`--artifact <file>`) verified via SHA-256 against `artifact_hash`. */
  artifactBytes?: Uint8Array;
  /**
   * Maximum number of `getSignaturesForAddress` pages (100 signatures/page) scanned
   * during finalized VOW v2 continuity walks. Defaults to `20` (2,000 signatures).
   */
  maxContinuityPages?: number;
}

export interface VerifyVowOptions extends FetchVowOptions {
  rpcUrl?: string;
  connection?: VowRpcConnection;
  network?: "mainnet" | "devnet";
  protocol?: ProtocolHandler;
  expectedScoreMax?: bigint | number | string;
  /** Optional raw statement bytes (`--statement <file>`) verified via SHA-256. */
  statementBytes?: Uint8Array;
  /** Optional raw artifact bytes (`--artifact <file>`) verified via SHA-256. */
  artifactBytes?: Uint8Array;
  /**
   * Maximum number of `getSignaturesForAddress` pages (100 signatures/page) scanned
   * during finalized VOW v2 continuity walks. Defaults to `20` (2,000 signatures).
   */
  maxContinuityPages?: number;
}

/**
 * Validate a VOW attestation URL against SSRF, scheme downgrade, trailing-dot FQDN
 * bypasses, internal/metadata suffixes, and private/loopback/link-local IP literals.
 */
export function validateVowUrl(
  rawUrl: string,
  opts?: { allowLocalhostHttp?: boolean; operation?: string },
): URL {
  return validateSafeExternalHttpsUrl(rawUrl, {
    allowLocalhostHttp: opts?.allowLocalhostHttp,
    operation: opts?.operation ?? "tasks.verifyVow",
    label: "VOW URL",
  });
}

/**
 * Safely fetch and JSON-decode a VOW attestation document with `redirect: "error"`
 * and a strict streaming byte cap (`DEFAULT_MAX_VOW_BYTES` = 2 MiB).
 */
export async function fetchVowAttestationJson(
  rawUrl: string,
  opts?: FetchVowOptions,
): Promise<unknown> {
  const operation = opts?.operation ?? "tasks.verifyVow";
  const maxBytes = opts?.maxBytes ?? DEFAULT_MAX_VOW_BYTES;
  if (!Number.isInteger(maxBytes) || maxBytes <= 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `maxBytes must be a positive integer, got ${String(maxBytes)}`,
    });
  }

  const validatedUrl = validateVowUrl(rawUrl, {
    allowLocalhostHttp: opts?.allowLocalhostHttp,
    operation,
  });

  const resp = await safeFetch(
    validatedUrl.toString(),
    {
      method: "GET",
      headers: { Accept: "application/json" },
    },
    { fetch: opts?.fetch, operation },
  );

  if (!resp.ok) {
    await resp.body?.cancel?.().catch(() => undefined);
    throw new SwarmClientError({
      code: "HTTP_ERROR",
      operation,
      status: resp.status,
      message: `Failed to fetch VOW attestation: HTTP ${resp.status}`,
    });
  }

  const utf8Text = await readBoundedText(resp, maxBytes, operation, { fatalUtf8: true });

  try {
    return JSON.parse(utf8Text);
  } catch (cause) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "VOW attestation response is not valid JSON",
      cause,
    });
  }
}

/**
 * High-level VOW verifier (auto-dispatches `"vow/v1"` and `"vow/v2"`) accepting
 * an HTTPS URL, JSON string, or parsed object.
 * Enforces SSRF host/IP validation, `redirect: "error"`, and a 2 MiB streaming body cap.
 */
export async function verifyVow(
  urlOrJson: string | Record<string, unknown>,
  opts?: VerifyVowOptions,
): Promise<Verdict> {
  const operation = opts?.operation ?? "tasks.verifyVow";
  let attestation: unknown = urlOrJson;
  if (typeof urlOrJson === "string") {
    const trimmed = urlOrJson.trim();
    if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
      try {
        attestation = JSON.parse(trimmed);
      } catch (cause) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation,
          message: "Expected valid VOW URL, JSON string, or object",
          cause,
        });
      }
    } else if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(trimmed)) {
      attestation = await fetchVowAttestationJson(trimmed, opts);
    } else {
      try {
        attestation = JSON.parse(trimmed);
      } catch (cause) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation,
          message: "Expected VOW URL, JSON string, or object",
          cause,
        });
      }
    }
  }

  const expectedNetwork: "mainnet" | "devnet" = opts?.network ?? "mainnet";
  const conn: VowRpcConnection =
    opts?.connection ??
    createSolanaJsonRpcClient(
      opts?.rpcUrl ?? DEFAULT_VOW_SOLANA_RPC[expectedNetwork],
      { fetch: opts?.fetch },
    );
  const protocol = opts?.protocol ?? shillbotProtocol;

  if (
    typeof attestation === "object" &&
    attestation !== null &&
    !Array.isArray(attestation) &&
    (attestation as Record<string, unknown>).version === "vow/v2"
  ) {
    return verifyV2(attestation, protocol, conn, {
      expectedScoreMax: opts?.expectedScoreMax,
      expectedNetwork,
      statementBytes: opts?.statementBytes,
      artifactBytes: opts?.artifactBytes,
      maxContinuityPages: opts?.maxContinuityPages,
    });
  }

  const verdict = await verifyV1(
    attestation,
    protocol,
    conn,
    opts?.expectedScoreMax,
    expectedNetwork,
  );
  if (!verdict.valid) {
    return verdict;
  }
  const v1 = verdict.attestation as AasV1Attestation;
  if (opts?.statementBytes !== undefined) {
    const actualStmtHash = sha256(opts.statementBytes);
    if (actualStmtHash !== v1.content_hash) {
      return {
        valid: false,
        attestation: v1,
        checked_at: verdict.checked_at,
        rpc_endpoint: verdict.rpc_endpoint,
        mode: "live_pda",
        failure_reason: "statement_hash_mismatch",
      };
    }
  }
  if (opts?.artifactBytes !== undefined) {
    return {
      valid: false,
      attestation: v1,
      checked_at: verdict.checked_at,
      rpc_endpoint: verdict.rpc_endpoint,
      mode: "live_pda",
      failure_reason: "artifact_hash_mismatch",
      hint: "VOW v1 attestations do not carry artifact_hash; request a vow/v2 receipt to verify local artifact bytes.",
    };
  }
  return verdict;
}

/** Canonical Solana cluster genesis hashes (full 44-char base58 + 32-char CAIP-2 prefix, P2-26). */
export const SOLANA_GENESIS_HASHES: Readonly<
  Record<"mainnet" | "devnet", readonly string[]>
> = {
  mainnet: [
    "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d",
    "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
  ],
  devnet: [
    "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG",
    "EtWTRABZaYq6iMfeYKouRu166VU2xqa1",
  ],
};

// ---------------------------------------------------------------------------
// VOW v1 Verifier (Backward Compatible Live-PDA Pipeline)
// ---------------------------------------------------------------------------

/**
 * Step-by-step verifier per `docs/specs/vow-v1.md` §4.
 *
 * Steps split:
 *   - `verifyV1Schema` — pure (steps 1, 6).
 *   - `verifyV1OnChain` — touches RPC (steps 2-5, 7).
 *   - `verifyV1` (this) — full 7-step pipeline.
 *
 * Splitting lets unit tests cover the pure parts without an RPC.
 */
export async function verifyV1(
  attestation: unknown,
  protocol: ProtocolHandler,
  rpc: VowRpcConnection,
  expectedScoreMax?: bigint | number | string,
  expectedNetwork: "mainnet" | "devnet" = "mainnet"
): Promise<Verdict> {
  const checkedAt = nowRfc3339();
  const rpcEndpoint = rpc.rpcEndpoint;

  const schemaFail = verifyV1Schema(attestation);
  if (schemaFail) {
    return {
      valid: false,
      attestation: attestation as AasV1Attestation,
      checked_at: checkedAt,
      rpc_endpoint: rpcEndpoint,
      mode: "live_pda",
      failure_reason: schemaFail,
    };
  }

  const a = asV1(attestation);
  const onChainFail = await verifyV1OnChain(
    a,
    protocol,
    rpc,
    expectedScoreMax,
    expectedNetwork
  );
  if (onChainFail) {
    return {
      valid: false,
      attestation: a,
      checked_at: checkedAt,
      rpc_endpoint: rpcEndpoint,
      mode: "live_pda",
      failure_reason: onChainFail,
    };
  }

  return {
    valid: true,
    attestation: a,
    checked_at: checkedAt,
    rpc_endpoint: rpcEndpoint,
    mode: "live_pda",
  };
}

/**
 * Pure step 1 + step 6 of the v1 protocol. Returns null on success or
 * the first failure reason.
 */
export function verifyV1Schema(attestation: unknown): FailureReason | null {
  const schemaFail = checkSchemaV1(attestation);
  if (schemaFail) return schemaFail;

  const a = asV1(attestation);
  // Step 6 — domain bound. Both are decimal-string u64 (passed step 1).
  if (BigInt(a.composite_score) > BigInt(a.score_max)) {
    return "score_above_max";
  }
  return null;
}

/**
 * Steps 2-5 + 7 — touches RPC. Returns null on success or the first
 * failure reason.
 */
export async function verifyV1OnChain(
  a: AasV1Attestation,
  protocol: ProtocolHandler,
  rpc: VowRpcConnection,
  expectedScoreMax?: bigint | number | string,
  expectedNetwork: "mainnet" | "devnet" = "mainnet"
): Promise<FailureReason | null> {
  // P2-26 — network pin check BEFORE any RPC calls so a devnet attestation
  // can never downgrade a mainnet verifier (fail closed with `network_mismatch`).
  const allowedGenesisHashes = SOLANA_GENESIS_HASHES[expectedNetwork];
  if (!allowedGenesisHashes || a.network !== expectedNetwork) {
    return "network_mismatch";
  }

  // Verify the RPC cluster's genesis hash when the connection exposes `getGenesisHash`.
  const genesisFail = await verifyClusterGenesisHash(rpc, expectedNetwork);
  if (genesisFail) return genesisFail;

  const expectedMax = BigInt(
    expectedScoreMax ?? protocol.scoreMax ?? DEFAULT_SCORE_MAX
  );
  if (BigInt(a.score_max) !== expectedMax) {
    return "field_mismatch:score_max";
  }

  // Step 2 — fetch the on-chain account.
  const accountInfo = await rpc.getAccountInfo(asSolanaPublicKey(a.account));
  if (accountInfo === null) {
    return "account_closed";
  }
  const data = new Uint8Array(accountInfo.data);

  // Step 3 — owner check.
  const ownerB58 =
    typeof accountInfo.owner === "string"
      ? accountInfo.owner
      : accountInfo.owner.toBase58();
  if (ownerB58 !== a.program_id) {
    return "owner_mismatch";
  }
  if (protocol.programId !== undefined && ownerB58 !== protocol.programId) {
    return "owner_mismatch";
  }

  // Step 4 — Anchor discriminator check.
  if (data.length < 8) {
    return "discriminator_mismatch";
  }
  const expectedDisc = anchorDiscriminator(a.account_kind);
  if (!bytesEqual(expectedDisc, data.slice(0, 8))) {
    return "discriminator_mismatch";
  }

  // Step 5 — field equality. Decoder strips the 8-byte discriminator.
  let decoded: ReturnType<ProtocolHandler["decode"]>;
  try {
    decoded = protocol.decode(data.slice(8), a.account_kind);
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    return `schema_invalid:${msg}`;
  }

  if (decoded.task_id.toString() !== a.task_id) {
    return "field_mismatch:task_id";
  }
  if (decoded.client !== a.client) {
    return "field_mismatch:client";
  }
  if (decoded.agent !== a.agent) {
    return "field_mismatch:agent";
  }
  if (decoded.platform !== undefined && decoded.platform !== a.platform) {
    return "field_mismatch:platform";
  }
  if (decoded.composite_score.toString() !== a.composite_score) {
    return "field_mismatch:composite_score";
  }
  if (decoded.verification_hash !== a.verification_hash) {
    return "field_mismatch:verification_hash";
  }
  if (decoded.content_hash !== a.content_hash) {
    return "field_mismatch:content_hash";
  }
  if (decoded.content_id_hash !== a.content_id_hash) {
    return "field_mismatch:content_id_hash";
  }

  // verified_at: chain stores i64 unix seconds; wire is RFC 3339 with
  // no fractional seconds. Convert and compare with ±1 second
  // tolerance (per spec §4 step 5).
  const wireSeconds = Math.floor(Date.parse(a.verified_at) / 1000);
  const chainSeconds = Number(decoded.verified_at);
  if (Math.abs(wireSeconds - chainSeconds) > 1) {
    return "field_mismatch:verified_at";
  }

  const oracleFail = await verifyLiveOracleFeed(a, rpc, decoded);
  if (oracleFail) {
    return oracleFail;
  }

  // Step 5 (state) — map decoded u8 to the protocol's published name.
  const resolved = protocol.resolveState(decoded.state, a.account_kind);
  if (resolved === null || resolved !== a.state) {
    return "field_mismatch:state";
  }

  // Step 7 — state validity.
  const valid = protocol.validStates(a.account_kind);
  if (!valid.includes(a.state)) {
    return "state_invalid";
  }

  return null;
}

// ---------------------------------------------------------------------------
// VOW v2 Verifier (Hybrid Two-Tier: Live PDA + Finalized Tx-Anchored)
// ---------------------------------------------------------------------------

/**
 * Pure Step 1 offline checks for VOW v2 (`docs/specs/vow-v2.md` §4 Step 1):
 * schema check, score bounds, network/chain/program pin, offline PDA derivation,
 * offline `AttestationCert` `keccak256` verification (`vk=1`), and optional
 * `--statement` / `--artifact` SHA-256 verification.
 */
export function verifyV2Offline(
  attestation: unknown,
  protocol: ProtocolHandler = shillbotProtocol,
  opts?: VerifyV2Options,
):
  | { ok: true; attestation: VowV2Attestation; checks: VowVerificationChecks }
  | { ok: false; reason: FailureReason; mode?: VowVerificationMode } {
  const schemaFail = checkSchemaV2(attestation);
  if (schemaFail) {
    return { ok: false, reason: schemaFail };
  }
  const a = asV2(attestation);
  const mode: VowVerificationMode =
    a.settlement.state === "verified" ? "live_pda" : "tx_finalized";

  const score = BigInt(a.composite_score);
  const scoreMax = BigInt(a.score_max);
  if (score > scoreMax) {
    return { ok: false, reason: "score_above_max", mode };
  }

  const expectedMax = BigInt(
    opts?.expectedScoreMax ?? protocol.scoreMax ?? DEFAULT_SCORE_MAX,
  );
  if (scoreMax !== expectedMax) {
    return { ok: false, reason: "field_mismatch:score_max", mode };
  }
  if (a.verification_kind === 1 && score !== 0n && score !== scoreMax) {
    return { ok: false, reason: "field_mismatch:composite_score", mode };
  }

  // P1-02 defense-in-depth: vk=0 does not bind AttestationCert preimage fields on-chain.
  if (a.verification_kind === 0) {
    if (a.policy_id !== null && a.policy_id !== undefined) {
      return { ok: false, reason: "schema_invalid:policy_id", mode };
    }
    if (a.statement_commitment !== null && a.statement_commitment !== undefined) {
      return { ok: false, reason: "schema_invalid:statement_commitment", mode };
    }
    if (a.artifact_hash !== null && a.artifact_hash !== undefined) {
      return { ok: false, reason: "schema_invalid:artifact_hash", mode };
    }
    if (a.attester !== null && a.attester !== undefined) {
      return { ok: false, reason: "schema_invalid:attester", mode };
    }
  } else if (a.oracle_feed !== null) {
    // Per docs/specs/vow-v2.md §2.1, deterministic attested tasks (vk=1) MUST emit oracle_feed: null.
    return { ok: false, reason: "field_mismatch:oracle_feed", mode };
  }

  const expectedNetwork = opts?.expectedNetwork ?? "mainnet";
  const expectedCaip2 = SOLANA_CAIP2_BY_NETWORK[expectedNetwork];
  if (!expectedCaip2 || a.network !== expectedNetwork || a.chain !== expectedCaip2) {
    return { ok: false, reason: "network_mismatch", mode };
  }

  if (protocol.programId !== undefined && a.program_id !== protocol.programId) {
    return { ok: false, reason: "owner_mismatch", mode };
  }

  // Enforce Shillbot's on-chain account_kind + platform <-> verification_kind invariants offline
  // (mirrors crates/shillbot-core::validate_platform_and_kind; closes GHSA-vh8h parity gap on Tier 2).
  if (
    protocol.programId === SHILLBOT_VOW_PROGRAM_ID ||
    a.program_id === SHILLBOT_VOW_PROGRAM_ID
  ) {
    if (a.account_kind !== "Task") {
      return { ok: false, reason: "field_mismatch:account_kind", mode };
    }
    if (a.platform > SHILLBOT_PLATFORM_MAX) {
      return { ok: false, reason: "field_mismatch:platform", mode };
    }
    if (a.platform === SHILLBOT_PLATFORM_LEAN_PROOF && a.verification_kind !== 1) {
      return { ok: false, reason: "field_mismatch:platform", mode };
    }
    if (a.platform < SHILLBOT_PLATFORM_LEAN_PROOF && a.verification_kind !== 0) {
      return { ok: false, reason: "field_mismatch:platform", mode };
    }
    if (
      a.platform === SHILLBOT_PLATFORM_ONCHAIN_ACTION &&
      a.network === "mainnet" &&
      a.verification_kind !== 1
    ) {
      return { ok: false, reason: "field_mismatch:platform", mode };
    }
  }

  // Offline PDA derivation: PDA(["task", u64_le(task_id), client], program_id) === account
  const derivedPda = deriveShillbotTaskPda(a.task_id, a.client, a.program_id);
  if (derivedPda !== a.account) {
    return { ok: false, reason: "pda_mismatch", mode };
  }

  const checks: VowVerificationChecks = {
    pda_derived: true,
  };

  // Offline AttestationCert keccak256 verification for verification_kind === 1
  if (a.verification_kind === 1) {
    const computedDigest = computeAttestationCertDigest({
      chain: a.chain,
      programId: a.program_id,
      subjectId: a.task_id,
      verificationKind: a.verification_kind,
      statementCommitment: a.statement_commitment!,
      policyId: a.policy_id!,
      artifactHash: a.artifact_hash!,
      score: a.composite_score,
    });
    if (computedDigest !== a.verification_hash) {
      return { ok: false, reason: "cert_digest_mismatch", mode };
    }
    checks.cert_digest_verified = true;
  }

  // Optional local file SHA-256 verification (--statement / --artifact)
  if (opts?.statementBytes !== undefined) {
    const stmtHash = sha256(opts.statementBytes);
    if (a.statement_commitment === null || stmtHash !== a.statement_commitment) {
      return { ok: false, reason: "statement_hash_mismatch", mode };
    }
    checks.statement_hash_verified = true;
  }

  if (opts?.artifactBytes !== undefined) {
    const artifactHash = sha256(opts.artifactBytes);
    if (a.artifact_hash === null || artifactHash !== a.artifact_hash) {
      return { ok: false, reason: "artifact_hash_mismatch", mode };
    }
    checks.artifact_hash_verified = true;
  }

  return { ok: true, attestation: a, checks };
}

/**
 * Full VOW v2 Hybrid Two-Tier verifier (`docs/specs/vow-v2.md` §4).
 *
 * - Step 1 (Offline): schema, score bounds, network/chain/program pin, PDA
 *   derivation, `AttestationCert` `keccak256` digest (`vk=1`), and optional
 *   local `--statement` / `--artifact` SHA-256 checks.
 * - Step 2 (Cluster Pin): `getGenesisHash()`.
 * - Step 3a (`settlement.state === "verified"`): Live PDA (`getAccountInfo`) +
 *   optional `verify_tx_signature` verification (`mode: "live_pda"`).
 * - Step 3b (`settlement.state === "finalized" | "resolved_agent_won"`):
 *   Finalized `verify_tx` + `finalize_tx` + SVM invoke-stack Anchor events +
 *   anti-PDA-reuse continuity check (`mode: "tx_finalized"`).
 */
export async function verifyV2(
  attestation: unknown,
  protocol: ProtocolHandler,
  rpc: VowRpcConnection,
  opts?: VerifyV2Options,
): Promise<Verdict> {
  const checkedAt = nowRfc3339();
  const rpcEndpoint = rpc.rpcEndpoint;

  const offline = verifyV2Offline(attestation, protocol, opts);
  if (!offline.ok) {
    return {
      valid: false,
      attestation: attestation as VowAttestation,
      checked_at: checkedAt,
      rpc_endpoint: rpcEndpoint,
      ...(offline.mode ? { mode: offline.mode } : {}),
      failure_reason: offline.reason,
    };
  }

  const a = offline.attestation;
  const checks: VowVerificationChecks = { ...offline.checks };
  const mode: VowVerificationMode =
    a.settlement.state === "verified" ? "live_pda" : "tx_finalized";
  const expectedNetwork = opts?.expectedNetwork ?? "mainnet";

  // Step 2 — Cluster genesis pin.
  const genesisFail = await verifyClusterGenesisHash(rpc, expectedNetwork);
  if (genesisFail) {
    return {
      valid: false,
      attestation: a,
      checked_at: checkedAt,
      rpc_endpoint: rpcEndpoint,
      mode,
      failure_reason: genesisFail,
    };
  }

  const globalStatePda = deriveShillbotGlobalStatePda(a.program_id);

  // Step 3a — Tier 1: Live PDA (`verified`).
  if (a.settlement.state === "verified") {
    const liveFail = await verifyV2LivePda(a, protocol, rpc, globalStatePda, checks);
    if (liveFail) {
      return {
        valid: false,
        attestation: a,
        checked_at: checkedAt,
        rpc_endpoint: rpcEndpoint,
        mode,
        failure_reason: liveFail.reason,
        ...(liveFail.hint ? { hint: liveFail.hint } : {}),
      };
    }
    return {
      valid: true,
      attestation: a,
      checked_at: checkedAt,
      rpc_endpoint: rpcEndpoint,
      mode,
      checks,
    };
  }

  // Step 3b — Tier 2: Finalized Tx-Anchored (`finalized` | `resolved_agent_won`).
  const txFail = await verifyV2FinalizedTxAnchored(
    a,
    rpc,
    globalStatePda,
    checks,
    opts?.maxContinuityPages,
  );
  if (txFail) {
    return {
      valid: false,
      attestation: a,
      checked_at: checkedAt,
      rpc_endpoint: rpcEndpoint,
      mode,
      failure_reason: txFail.reason,
      ...(txFail.hint ? { hint: txFail.hint } : {}),
    };
  }

  return {
    valid: true,
    attestation: a,
    checked_at: checkedAt,
    rpc_endpoint: rpcEndpoint,
    mode,
    checks,
  };
}

async function verifyClusterGenesisHash(
  rpc: VowRpcConnection,
  expectedNetwork: "mainnet" | "devnet",
): Promise<FailureReason | null> {
  const allowedGenesisHashes = SOLANA_GENESIS_HASHES[expectedNetwork];
  if (!allowedGenesisHashes) {
    return "network_mismatch";
  }
  const maybeGetGenesisHash = (
    rpc as unknown as { getGenesisHash?: () => Promise<string> }
  ).getGenesisHash;
  if (typeof maybeGetGenesisHash !== "function") {
    return "network_mismatch";
  }
  const genesisHash = await maybeGetGenesisHash.call(rpc);
  if (
    typeof genesisHash !== "string" ||
    !allowedGenesisHashes.includes(genesisHash)
  ) {
    return "network_mismatch";
  }
  return null;
}

async function fetchVerifiedShillbotGlobalState(
  rpc: VowRpcConnection,
  programId: string,
): Promise<ShillbotGlobalState | null> {
  const gsPda = deriveShillbotGlobalStatePda(programId);
  const gsAccount = await rpc.getAccountInfo(asSolanaPublicKey(gsPda));
  if (gsAccount === null) {
    return null;
  }
  const gsOwner =
    typeof gsAccount.owner === "string"
      ? gsAccount.owner
      : gsAccount.owner.toBase58();
  const gsData = new Uint8Array(gsAccount.data);
  if (gsOwner !== programId || gsData.length < 194) {
    return null;
  }
  if (!bytesEqual(gsData.slice(0, 8), anchorDiscriminator("GlobalState"))) {
    return null;
  }
  try {
    return decodeShillbotGlobalState(gsData.slice(8));
  } catch {
    return null;
  }
}

/**
 * Verify `oracle_feed` against decoded account or Shillbot on-chain `GlobalState`
 * (mirrors Python `vow_verifier/verify.py::_verify_live_oracle_feed`).
 */
async function verifyLiveOracleFeed(
  a: { oracle_feed: string | null; program_id: string; account_kind: string },
  rpc: VowRpcConnection,
  decoded: DecodedAccount,
): Promise<FailureReason | null> {
  const wireFeed = a.oracle_feed;
  if (
    decoded.oracle_feed !== undefined &&
    decoded.oracle_feed !== null &&
    decoded.oracle_feed !== wireFeed
  ) {
    return "field_mismatch:oracle_feed";
  }
  if (wireFeed === null) {
    return null;
  }
  if (a.program_id === SHILLBOT_VOW_PROGRAM_ID && a.account_kind === "Task") {
    const gs = await fetchVerifiedShillbotGlobalState(rpc, a.program_id);
    if (gs === null) {
      return "field_mismatch:oracle_feed";
    }
    if (
      wireFeed !== gs.switchboard_feed &&
      wireFeed !== gs.oracle_authority &&
      wireFeed !== gs.authority
    ) {
      return "field_mismatch:oracle_feed";
    }
  }
  return null;
}

async function verifyV2LivePda(
  a: VowV2Attestation,
  protocol: ProtocolHandler,
  rpc: VowRpcConnection,
  globalStatePda: string,
  checks: VowVerificationChecks,
): Promise<{ reason: FailureReason; hint?: string } | null> {
  const accountInfo = await rpc.getAccountInfo(asSolanaPublicKey(a.account));
  if (accountInfo === null) {
    return { reason: "account_closed" };
  }
  const data = new Uint8Array(accountInfo.data);

  const ownerB58 =
    typeof accountInfo.owner === "string"
      ? accountInfo.owner
      : accountInfo.owner.toBase58();
  if (ownerB58 !== a.program_id) {
    return { reason: "owner_mismatch" };
  }
  if (protocol.programId !== undefined && ownerB58 !== protocol.programId) {
    return { reason: "owner_mismatch" };
  }

  if (data.length < 8) {
    return { reason: "discriminator_mismatch" };
  }
  const expectedDisc = anchorDiscriminator(a.account_kind);
  if (!bytesEqual(expectedDisc, data.slice(0, 8))) {
    return { reason: "discriminator_mismatch" };
  }

  let decoded: ReturnType<ProtocolHandler["decode"]>;
  try {
    decoded = protocol.decode(data.slice(8), a.account_kind);
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    return { reason: `schema_invalid:${msg}` };
  }

  if (decoded.task_id.toString() !== a.task_id) {
    return { reason: "field_mismatch:task_id" };
  }
  if (decoded.client !== a.client) {
    return { reason: "field_mismatch:client" };
  }
  if (decoded.agent !== a.agent) {
    return { reason: "field_mismatch:agent" };
  }
  if (decoded.platform !== undefined && decoded.platform !== a.platform) {
    return { reason: "field_mismatch:platform" };
  }
  if (
    decoded.verification_kind !== undefined &&
    decoded.verification_kind !== a.verification_kind
  ) {
    return { reason: "field_mismatch:verification_kind" };
  }
  if (decoded.composite_score.toString() !== a.composite_score) {
    return { reason: "field_mismatch:composite_score" };
  }
  if (decoded.verification_hash !== a.verification_hash) {
    return { reason: "field_mismatch:verification_hash" };
  }
  if (decoded.content_hash !== a.content_hash) {
    return { reason: "field_mismatch:content_hash" };
  }
  if (decoded.content_id_hash !== a.content_id_hash) {
    return { reason: "field_mismatch:content_id_hash" };
  }
  if (
    a.settlement.payment_amount !== undefined &&
    a.settlement.payment_amount !== null &&
    decoded.payment_amount !== undefined &&
    decoded.payment_amount.toString() !== a.settlement.payment_amount
  ) {
    return { reason: "field_mismatch:payment_amount" };
  }
  if (
    a.settlement.fee_amount !== undefined &&
    a.settlement.fee_amount !== null &&
    decoded.fee_amount !== undefined &&
    decoded.fee_amount.toString() !== a.settlement.fee_amount
  ) {
    return { reason: "field_mismatch:fee_amount" };
  }

  const wireSeconds = Math.floor(Date.parse(a.verified_at) / 1000);
  const chainSeconds = Number(decoded.verified_at);
  if (Math.abs(wireSeconds - chainSeconds) > 1) {
    return { reason: "field_mismatch:verified_at" };
  }

  const oracleFail = await verifyLiveOracleFeed(a, rpc, decoded);
  if (oracleFail) {
    return { reason: oracleFail };
  }

  const resolved = protocol.resolveState(decoded.state, a.account_kind);
  if (resolved === null || resolved !== a.state) {
    return { reason: "field_mismatch:state" };
  }

  const valid = protocol.validStates(a.account_kind);
  if (!valid.includes(a.state)) {
    return { reason: "state_invalid" };
  }

  // ISA-SDK-5: Never silently skip asserted settlement tx signatures on Tier-1 live_pda.
  // If any of verify_tx_signature, create_tx_signature, or submit_tx_signature is asserted,
  // fail closed with rpc_method_unsupported when RPC lacks getTransaction, and verify every
  // asserted signature cryptographically against the chain.
  const verifySig = a.settlement.verify_tx_signature ?? null;
  const createSig = a.settlement.create_tx_signature ?? null;
  const submitSig = a.settlement.submit_tx_signature ?? null;
  if ((verifySig || createSig || submitSig) && typeof rpc.getTransaction !== "function") {
    return {
      reason: "rpc_method_unsupported",
      hint: "Live-PDA attestation asserts settlement transaction signature(s), which require an RPC connection exposing getTransaction.",
    };
  }

  const expectedTaskId = BigInt(a.task_id);
  let checkedVerifyTx = false;
  let verifySlot: number | null = null;
  let fetchedVerifyTx: NormalizedSolanaTx | null = null;
  let verifyResOk:
    | Extract<ReturnType<typeof validateVerifyTransaction>, { ok: true }>
    | null = null;
  let createVerified = false;
  let createSlot: number | null = null;
  let resolvedCreateSig: string | null = null;
  let resolvedCreateIxIndex = -1;
  let fetchedCreateTx: NormalizedSolanaTx | null = null;

  if (verifySig) {
    const fetched = await fetchTxOrPruned(rpc, verifySig, "confirmed");
    if (!fetched.ok) {
      return { reason: fetched.reason, hint: fetched.hint };
    }
    const verifyRes = validateVerifyTransaction(a, fetched.tx, globalStatePda);
    if (!verifyRes.ok) {
      return { reason: verifyRes.reason };
    }
    verifySlot = fetched.tx.slot;
    fetchedVerifyTx = fetched.tx;
    verifyResOk = verifyRes;

    if (txHasCreateTaskForAccount(fetched.tx, a.program_id, a.account)) {
      if (submitSig !== null && submitSig !== verifySig) {
        return { reason: "tx_order_invalid" };
      }
      if (createSig !== null && createSig !== verifySig) {
        return { reason: "pda_lifecycle_discontinuous" };
      }
      const cr = validateCreateTransaction(a, fetched.tx, verifySlot, globalStatePda);
      if (!cr.ok) {
        return { reason: cr.reason };
      }
      if (!(cr.createIxIndex < verifyRes.verifyIxIndex)) {
        return { reason: "tx_order_invalid" };
      }
      const preVerifySameTxBreak = scanTxRangeForLifecycleBreak(
        fetched.tx,
        a,
        expectedTaskId,
        globalStatePda,
        {
          minTopLevel: cr.createIxIndex,
          maxTopLevelExclusive: verifyRes.verifyIxIndex,
          skipTopLevelIndex: cr.createIxIndex,
          checkTaskReopened: false,
        },
      );
      if (preVerifySameTxBreak !== null) {
        return { reason: preVerifySameTxBreak };
      }
      const postVerifySameTxBreak = scanTxRangeForLifecycleBreak(
        fetched.tx,
        a,
        expectedTaskId,
        globalStatePda,
        {
          minTopLevel: verifyRes.verifyIxIndex,
          maxTopLevelExclusive: fetched.tx.parsed.instructions.length,
          skipTopLevelIndex: verifyRes.verifyIxIndex,
          checkTaskReopened: true,
        },
      );
      if (postVerifySameTxBreak !== null) {
        return { reason: postVerifySameTxBreak };
      }
      createVerified = true;
      createSlot = verifySlot;
      resolvedCreateSig = verifySig;
      resolvedCreateIxIndex = cr.createIxIndex;
      fetchedCreateTx = fetched.tx;
      checks.create_slot = verifySlot;
    } else {
      const preVerifyBreak = scanTxRangeForLifecycleBreak(
        fetched.tx,
        a,
        expectedTaskId,
        globalStatePda,
        {
          minTopLevel: 0,
          maxTopLevelExclusive: verifyRes.verifyIxIndex,
          checkTaskReopened: false,
        },
      );
      if (preVerifyBreak !== null) {
        return { reason: preVerifyBreak };
      }
      const postVerifyBreak = scanTxRangeForLifecycleBreak(
        fetched.tx,
        a,
        expectedTaskId,
        globalStatePda,
        {
          minTopLevel: verifyRes.verifyIxIndex,
          maxTopLevelExclusive: fetched.tx.parsed.instructions.length,
          skipTopLevelIndex: verifyRes.verifyIxIndex,
          checkTaskReopened: true,
        },
      );
      if (postVerifyBreak !== null) {
        return { reason: postVerifyBreak };
      }
    }

    checks.verify_slot = verifySlot;
    checks.verify_tx_verified = true;
    checkedVerifyTx = true;
  }

  if (createSig && !createVerified) {
    if (verifySig && createSig === verifySig && fetchedVerifyTx && verifyResOk) {
      const cr = validateCreateTransaction(a, fetchedVerifyTx, verifySlot!, globalStatePda);
      if (!cr.ok) {
        return { reason: cr.reason };
      }
      if (!(cr.createIxIndex < verifyResOk.verifyIxIndex)) {
        return { reason: "tx_order_invalid" };
      }
      createVerified = true;
      createSlot = verifySlot;
      resolvedCreateSig = verifySig;
      resolvedCreateIxIndex = cr.createIxIndex;
      fetchedCreateTx = fetchedVerifyTx;
      checks.create_slot = verifySlot!;
    } else {
      const fetchedCreate = await fetchTxOrPruned(rpc, createSig, "confirmed");
      if (!fetchedCreate.ok) {
        return { reason: fetchedCreate.reason, hint: fetchedCreate.hint };
      }
      const cr = validateCreateTransaction(
        a,
        fetchedCreate.tx,
        verifySlot ?? fetchedCreate.tx.slot,
        globalStatePda,
      );
      if (!cr.ok) {
        return { reason: cr.reason };
      }
      const createTxBreak = scanTxRangeForLifecycleBreak(
        fetchedCreate.tx,
        a,
        expectedTaskId,
        globalStatePda,
        {
          minTopLevel: cr.createIxIndex,
          maxTopLevelExclusive: fetchedCreate.tx.parsed.instructions.length,
          skipTopLevelIndex: cr.createIxIndex,
          checkTaskReopened: false,
        },
      );
      if (createTxBreak !== null) {
        return { reason: createTxBreak };
      }
      createVerified = true;
      createSlot = fetchedCreate.tx.slot;
      resolvedCreateSig = createSig;
      resolvedCreateIxIndex = cr.createIxIndex;
      fetchedCreateTx = fetchedCreate.tx;
      checks.create_slot = createSlot;
    }
  }

  if (submitSig) {
    if (verifySig && submitSig === verifySig && verifyResOk) {
      if (!verifyResOk.workSubmittedVerifiedAgent) {
        return { reason: "instruction_not_found" };
      }
    } else {
      if (verifySig && resolvedCreateSig === verifySig) {
        return { reason: "tx_order_invalid" };
      }
      if (verifyResOk && verifyResOk.workSubmittedVerifiedAgent) {
        return { reason: "pda_lifecycle_discontinuous" };
      }
      let submitTx: NormalizedSolanaTx;
      if (resolvedCreateSig !== null && submitSig === resolvedCreateSig && fetchedCreateTx) {
        submitTx = fetchedCreateTx;
      } else {
        const fetchedSubmit = await fetchTxOrPruned(rpc, submitSig, "confirmed");
        if (!fetchedSubmit.ok) {
          return { reason: fetchedSubmit.reason, hint: fetchedSubmit.hint };
        }
        submitTx = fetchedSubmit.tx;
      }
      const subRes = validateSubmitTransaction(
        a,
        submitTx,
        createSlot,
        verifySlot ?? submitTx.slot,
        globalStatePda,
      );
      if (!subRes.ok) {
        return { reason: subRes.reason };
      }
      if (resolvedCreateSig !== null && submitSig === resolvedCreateSig) {
        if (!(resolvedCreateIxIndex < subRes.submitIxIndex)) {
          return { reason: "tx_order_invalid" };
        }
      } else {
        const submitTxBreak = scanTxRangeForLifecycleBreak(
          submitTx,
          a,
          expectedTaskId,
          globalStatePda,
          { checkTaskReopened: false },
        );
        if (submitTxBreak !== null) {
          return { reason: submitTxBreak };
        }
      }
    }
  }

  // When a non-null attester claim is present on a live-PDA receipt and verify_tx was not
  // verified, bind a.attester against on-chain Shillbot GlobalState (or fail closed).
  if (a.attester !== undefined && a.attester !== null && !checkedVerifyTx) {
    if (a.program_id === SHILLBOT_VOW_PROGRAM_ID && a.account_kind === "Task") {
      const gs = await fetchVerifiedShillbotGlobalState(rpc, a.program_id);
      if (
        gs === null ||
        (a.attester !== gs.oracle_authority && a.attester !== gs.authority)
      ) {
        return { reason: "field_mismatch:attester" };
      }
    } else {
      return {
        reason: "field_mismatch:attester",
        hint: "Non-null attester on live-PDA attestation requires verify_tx_signature verification or on-chain Shillbot GlobalState match.",
      };
    }
  }

  return null;
}

type ParsedWireInstruction = ParsedWireSolanaTx["instructions"][number];

interface NormalizedSolanaTx {
  readonly slot: number;
  readonly blockTime: number | null;
  readonly meta: SolanaTransactionMeta | null;
  readonly parsed: ParsedWireSolanaTx;
  /**
   * Parsed `meta.innerInstructions` keyed by `topLevelIndex` (`0..N-1`), resolved
   * against `parsed.resolvedAccountKeys` with base58 instruction data decoded.
   * - Non-null `Map` (possibly empty) when `meta.innerInstructions` was an array (incl. `[]`).
   * - `null` when `meta.innerInstructions` was omitted (`undefined`/`null`, e.g. legacy fixtures).
   */
  readonly innerInstructionsByTopLevel: ReadonlyMap<number, readonly ParsedWireInstruction[]> | null;
}

function parseInnerInstructions(
  rawInner: unknown,
  resolvedAccountKeys: readonly string[],
): Map<number, ParsedWireInstruction[]> | null {
  if (!Array.isArray(rawInner)) {
    return null;
  }
  const byTopLevel = new Map<number, ParsedWireInstruction[]>();
  for (const group of rawInner) {
    if (typeof group !== "object" || group === null) {
      return null;
    }
    const g = group as Record<string, unknown>;
    const topLevelIdx = g.index;
    if (
      typeof topLevelIdx !== "number" ||
      !Number.isInteger(topLevelIdx) ||
      topLevelIdx < 0
    ) {
      return null;
    }
    const rawIxs = g.instructions;
    if (!Array.isArray(rawIxs)) {
      return null;
    }
    const list = byTopLevel.get(topLevelIdx) ?? [];
    for (const rawIx of rawIxs) {
      if (typeof rawIx !== "object" || rawIx === null) {
        return null;
      }
      const ixObj = rawIx as Record<string, unknown>;
      const programIdIndex = ixObj.programIdIndex;
      if (
        typeof programIdIndex !== "number" ||
        !Number.isInteger(programIdIndex) ||
        programIdIndex < 0 ||
        programIdIndex >= resolvedAccountKeys.length
      ) {
        return null;
      }
      const rawAccts = ixObj.accounts;
      if (!Array.isArray(rawAccts)) {
        return null;
      }
      const accountKeyIndexes: number[] = [];
      const accounts: string[] = [];
      for (const acctIdx of rawAccts) {
        if (
          typeof acctIdx !== "number" ||
          !Number.isInteger(acctIdx) ||
          acctIdx < 0 ||
          acctIdx >= resolvedAccountKeys.length
        ) {
          return null;
        }
        accountKeyIndexes.push(acctIdx);
        accounts.push(resolvedAccountKeys[acctIdx]);
      }
      let dataBytes: Uint8Array;
      if (typeof ixObj.data === "string") {
        try {
          dataBytes = bs58.decode(ixObj.data);
        } catch {
          return null;
        }
      } else if (ixObj.data instanceof Uint8Array) {
        dataBytes = new Uint8Array(ixObj.data);
      } else {
        return null;
      }
      list.push({
        programIdIndex,
        program_id: resolvedAccountKeys[programIdIndex],
        accountKeyIndexes,
        accounts,
        data: dataBytes,
        data_base64: Buffer.from(dataBytes).toString("base64"),
      });
    }
    byTopLevel.set(topLevelIdx, list);
  }
  return byTopLevel;
}

function encodeShortVecLenLocal(len: number): number[] {
  const out: number[] = [];
  let rem = len;
  for (;;) {
    let elem = rem & 0x7f;
    rem >>= 7;
    if (rem === 0) {
      out.push(elem);
      break;
    }
    elem |= 0x80;
    out.push(elem);
  }
  return out;
}

function normalizeFetchedTransaction(raw: unknown): NormalizedSolanaTx | null {
  if (typeof raw !== "object" || raw === null) return null;
  const obj = raw as Record<string, unknown>;
  const slot = obj.slot;
  if (typeof slot !== "number" || !Number.isInteger(slot) || slot < 0) {
    return null;
  }
  const blockTime =
    typeof obj.blockTime === "number" && Number.isFinite(obj.blockTime)
      ? obj.blockTime
      : null;

  const rawMeta = obj.meta as Record<string, unknown> | null | undefined;
  let meta: SolanaTransactionMeta | null = null;
  if (rawMeta && typeof rawMeta === "object") {
    const rawLoaded = rawMeta.loadedAddresses as
      | { writable?: unknown; readonly?: unknown }
      | undefined;
    const loadedAddresses: SolanaLoadedAddresses = {
      writable: Array.isArray(rawLoaded?.writable)
        ? rawLoaded.writable.map((k) =>
            typeof k === "string" ? k : (k as { toBase58(): string }).toBase58(),
          )
        : [],
      readonly: Array.isArray(rawLoaded?.readonly)
        ? rawLoaded.readonly.map((k) =>
            typeof k === "string" ? k : (k as { toBase58(): string }).toBase58(),
          )
        : [],
    };
    meta = {
      err: rawMeta.err ?? null,
      logMessages: Array.isArray(rawMeta.logMessages)
        ? (rawMeta.logMessages as string[])
        : null,
      loadedAddresses,
    };
  }

  const loadedAddresses: SolanaLoadedAddresses = meta?.loadedAddresses ?? {
    writable: [],
    readonly: [],
  };

  let rawWireBytes: Uint8Array;
  const txField = obj.transaction;
  if (Array.isArray(txField) && typeof txField[0] === "string") {
    rawWireBytes = new Uint8Array(Buffer.from(txField[0], "base64"));
  } else if (typeof txField === "string") {
    rawWireBytes = new Uint8Array(Buffer.from(txField, "base64"));
  } else if (txField instanceof Uint8Array) {
    rawWireBytes = txField;
  } else if (typeof txField === "object" && txField !== null) {
    // @solana/web3.js VersionedTransactionResponse / TransactionResponse shape
    const txObj = txField as {
      signatures?: string[];
      message?: { serialize?: () => Uint8Array };
    };
    if (
      !Array.isArray(txObj.signatures) ||
      typeof txObj.message?.serialize !== "function"
    ) {
      return null;
    }
    const msgBytes = new Uint8Array(txObj.message.serialize());
    const sigCountPrefix = encodeShortVecLenLocal(txObj.signatures.length);
    const sigBytesList = txObj.signatures.map((s) => bs58.decode(s));
    if (sigBytesList.some((b) => b.length !== 64)) {
      return null;
    }
    const combined = new Uint8Array(
      sigCountPrefix.length + sigBytesList.length * 64 + msgBytes.length,
    );
    let offset = 0;
    combined.set(sigCountPrefix, offset);
    offset += sigCountPrefix.length;
    for (const sb of sigBytesList) {
      combined.set(sb, offset);
      offset += 64;
    }
    combined.set(msgBytes, offset);
    rawWireBytes = combined;
  } else {
    return null;
  }

  let parsed: ParsedWireSolanaTx;
  try {
    parsed = decodeWireSolanaTransaction(rawWireBytes, { loadedAddresses });
  } catch {
    return null;
  }

  let innerInstructionsByTopLevel: Map<number, ParsedWireInstruction[]> | null = null;
  const rawInner = rawMeta?.innerInstructions;
  if (rawInner !== undefined && rawInner !== null) {
    const parsedInner = parseInnerInstructions(rawInner, parsed.resolvedAccountKeys);
    if (parsedInner === null) {
      return null;
    }
    innerInstructionsByTopLevel = parsedInner;
  }

  return { slot, blockTime, meta, parsed, innerInstructionsByTopLevel };
}

async function fetchTxOrPruned(
  rpc: VowRpcConnection,
  signature: string,
  commitment: "finalized" | "confirmed",
): Promise<
  | { ok: true; tx: NormalizedSolanaTx }
  | { ok: false; reason: FailureReason; hint?: string }
> {
  const raw = await rpc.getTransaction!(signature, {
    commitment,
    maxSupportedTransactionVersion: 0,
  });
  if (raw === null || raw === undefined) {
    if (typeof rpc.getFirstAvailableBlock === "function") {
      try {
        const firstAvailableBlock = await rpc.getFirstAvailableBlock();
        if (
          typeof firstAvailableBlock === "number" &&
          Number.isFinite(firstAvailableBlock) &&
          firstAvailableBlock > 0
        ) {
          return {
            ok: false,
            reason: "rpc_history_pruned",
            hint: `RPC endpoint ${rpc.rpcEndpoint} only retains blocks starting at slot ${firstAvailableBlock} (history pruned). Re-run against an archival Solana RPC via --rpc <url> or SOLANA_RPC_URL=<url>.`,
          };
        }
      } catch {
        // Fall through to tx_not_found if endpoint does not expose getFirstAvailableBlock
      }
    }
    return { ok: false, reason: "tx_not_found" };
  }

  const tx = normalizeFetchedTransaction(raw);
  if (!tx || tx.meta === null || tx.meta.err !== null) {
    return { ok: false, reason: "tx_failed" };
  }
  return { ok: true, tx };
}

function validateVerifyTransaction(
  a: VowV2Attestation,
  tx: NormalizedSolanaTx,
  globalStatePda: string,
):
  | {
      ok: true;
      taskVerified: TaskVerifiedEvent;
      workSubmittedVerifiedAgent: boolean;
      verifyIxIndex: number;
    }
  | { ok: false; reason: FailureReason } {
  const expectedIxKind =
    a.verification_kind === 1 ? "verify_task_attested" : "verify_task";

  let matchedIx: ParsedWireSolanaTx["instructions"][number] | null = null;
  let matchedIxIndex = -1;
  let decodedIx: ReturnType<typeof decodeVerifyTaskInstruction> = null;

  // Scan in reverse execution order so a multi-instruction tx containing an earlier
  // score-0 TaskReopened + re-submit + later winning verify_task* binds to the latest
  // verify_task* targeting a.account (VOW-1).
  for (let ixIdx = tx.parsed.instructions.length - 1; ixIdx >= 0; ixIdx--) {
    const ix = tx.parsed.instructions[ixIdx];
    if (ix.program_id !== a.program_id) continue;
    const dec = decodeVerifyTaskInstruction(ix.data);
    if (!dec || dec.kind !== expectedIxKind) continue;
    if (ix.accounts.length >= 3 && ix.accounts[0] === a.account) {
      matchedIx = ix;
      matchedIxIndex = ixIdx;
      decodedIx = dec;
      break;
    }
  }

  if (!matchedIx || !decodedIx || matchedIxIndex < 0) {
    return { ok: false, reason: "instruction_not_found" };
  }

  // accounts[1] MUST be canonical GlobalState PDA.
  if (matchedIx.accounts[1] !== globalStatePda) {
    return { ok: false, reason: "instruction_not_found" };
  }

  // accounts[2] (attester / oracle_authority) MUST be a required transaction signer.
  const attesterKeyIdx = matchedIx.accountKeyIndexes[2];
  if (
    attesterKeyIdx === undefined ||
    attesterKeyIdx >= tx.parsed.header.numRequiredSignatures
  ) {
    return { ok: false, reason: "instruction_not_found" };
  }
  if (
    a.attester !== undefined &&
    a.attester !== null &&
    matchedIx.accounts[2] !== a.attester
  ) {
    return { ok: false, reason: "field_mismatch:attester" };
  }
  if (
    a.verification_kind === 0 &&
    a.oracle_feed !== null &&
    matchedIx.accounts[2] !== a.oracle_feed
  ) {
    return { ok: false, reason: "field_mismatch:oracle_feed" };
  }

  // Verify instruction args match wire claims.
  if (decodedIx.score.toString() !== a.composite_score) {
    return { ok: false, reason: "field_mismatch:composite_score" };
  }
  if (decodedIx.verification_hash !== a.verification_hash) {
    return { ok: false, reason: "field_mismatch:verification_hash" };
  }

  // Parse SVM invoke-stack-scoped logs and require depth-1 TaskVerified from matchedIxIndex.
  const logRes = parseProgramLogEvents(
    tx.meta?.logMessages,
    a.program_id,
    tx.parsed.instructions.map((ix) => ix.program_id),
  );
  if (!logRes.ok) {
    return { ok: false, reason: "logs_truncated" };
  }

  const verifyDepth1Events = logRes.events.filter(
    (ev) =>
      ev.depth === 1 &&
      ev.programId === a.program_id &&
      ev.topLevelIndex === matchedIxIndex,
  );
  const taskVerifiedEvents = verifyDepth1Events
    .map((ev) => decodeTaskVerifiedEvent(ev.data))
    .filter((ev): ev is TaskVerifiedEvent => ev !== null);

  if (taskVerifiedEvents.length === 0) {
    return { ok: false, reason: "event_not_found" };
  }

  const expectedTaskId = BigInt(a.task_id);
  const taskVerified =
    taskVerifiedEvents.find((ev) => ev.task_id === expectedTaskId) ??
    taskVerifiedEvents[0];

  if (taskVerified.task_id !== expectedTaskId) {
    return { ok: false, reason: "field_mismatch:task_id" };
  }
  if (taskVerified.composite_score.toString() !== a.composite_score) {
    return { ok: false, reason: "field_mismatch:composite_score" };
  }
  if (taskVerified.verification_hash !== a.verification_hash) {
    return { ok: false, reason: "field_mismatch:verification_hash" };
  }
  if (
    a.settlement.payment_amount !== undefined &&
    a.settlement.payment_amount !== null &&
    taskVerified.payment_amount.toString() !== a.settlement.payment_amount
  ) {
    return { ok: false, reason: "field_mismatch:payment_amount" };
  }
  if (
    a.settlement.fee_amount !== undefined &&
    a.settlement.fee_amount !== null &&
    taskVerified.fee_amount.toString() !== a.settlement.fee_amount
  ) {
    return { ok: false, reason: "field_mismatch:fee_amount" };
  }

  // BlockTime check: |blockTime - verified_at| <= 1
  const wireSeconds = Math.floor(Date.parse(a.verified_at) / 1000);
  if (tx.blockTime === null || Math.abs(wireSeconds - tx.blockTime) > 1) {
    return { ok: false, reason: "field_mismatch:verified_at" };
  }

  // M2 / bundled submission check before matchedIxIndex (top-level AND CPI, reverse-aware
  // with TaskReopened boundary enforcement, VOW-1 & VOW-3). If a create_task for a.account
  // precedes matchedIxIndex in the same tx, restrict submission search to strictly after it.
  let minBundledSubmitIdx = 0;
  for (let i = matchedIxIndex - 1; i >= 0; i--) {
    const ix = tx.parsed.instructions[i];
    if (
      ix.program_id === a.program_id &&
      ix.accounts.length >= 4 &&
      ix.accounts[1] === a.account &&
      decodeCreateTaskInstruction(ix.data) !== null
    ) {
      minBundledSubmitIdx = i + 1;
      break;
    }
  }

  let workSubmittedVerifiedAgent = false;
  const bundledActions = extractSubmissionEpochActionsInRange(
    tx,
    a,
    expectedTaskId,
    globalStatePda,
    logRes.events,
    {
      minTopLevel: minBundledSubmitIdx,
      maxTopLevelExclusive: matchedIxIndex,
    },
  );
  if (bundledActions.length > 0) {
    const lastAction = bundledActions[bundledActions.length - 1];
    if (lastAction.kind === "reopen") {
      return { ok: false, reason: "pda_lifecycle_discontinuous" };
    }
    const subCheck = validateSubmitAction(
      a,
      tx,
      expectedTaskId,
      lastAction,
      logRes.events,
      null,
      tx.slot,
    );
    if (!subCheck.ok) {
      return { ok: false, reason: subCheck.reason };
    }
    workSubmittedVerifiedAgent = true;
  }

  return {
    ok: true,
    taskVerified,
    workSubmittedVerifiedAgent,
    verifyIxIndex: matchedIxIndex,
  };
}

function validateFinalizeTransaction(
  a: VowV2Attestation,
  tx: NormalizedSolanaTx,
  verifySlot: number,
  taskVerified: TaskVerifiedEvent,
  workSubmittedVerifiedAgent: boolean,
  globalStatePda: string,
): { ok: true; finalizeIxIndex: number } | { ok: false; reason: FailureReason } {
  if (!(verifySlot < tx.slot)) {
    return { ok: false, reason: "tx_order_invalid" };
  }

  const logRes = parseProgramLogEvents(
    tx.meta?.logMessages,
    a.program_id,
    tx.parsed.instructions.map((ix) => ix.program_id),
  );
  if (!logRes.ok) {
    return { ok: false, reason: "logs_truncated" };
  }
  const expectedTaskId = BigInt(a.task_id);
  let matchedFinIxIndex = -1;

  if (a.settlement.state === "finalized") {
    const finIxIndex = tx.parsed.instructions.findIndex(
      (ix) =>
        ix.program_id === a.program_id &&
        ix.data.length === 8 &&
        bytesEqual(ix.data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.finalize_task) &&
        ix.accounts.length >= 5 &&
        ix.accounts[0] === a.account,
    );
    if (finIxIndex < 0) {
      return { ok: false, reason: "instruction_not_found" };
    }
    matchedFinIxIndex = finIxIndex;
    const finIx = tx.parsed.instructions[finIxIndex];
    if (finIx.accounts[1] !== globalStatePda) {
      return { ok: false, reason: "instruction_not_found" };
    }
    if (finIx.accounts[3] !== a.client) {
      return { ok: false, reason: "field_mismatch:client" };
    }

    const finEvents = logRes.events
      .filter(
        (ev) =>
          ev.depth === 1 &&
          ev.programId === a.program_id &&
          ev.topLevelIndex === finIxIndex,
      )
      .map((ev) => decodeTaskFinalizedEvent(ev.data))
      .filter(
        (ev): ev is NonNullable<ReturnType<typeof decodeTaskFinalizedEvent>> =>
          ev !== null,
      );
    if (finEvents.length === 0) {
      return { ok: false, reason: "event_not_found" };
    }
    const finEv =
      finEvents.find((ev) => ev.task_id === expectedTaskId) ?? finEvents[0];
    if (finEv.task_id !== expectedTaskId) {
      return { ok: false, reason: "field_mismatch:task_id" };
    }
    if (finEv.agent !== a.agent) {
      return { ok: false, reason: "field_mismatch:agent" };
    }
    if (finEv.payment_amount !== taskVerified.payment_amount) {
      return { ok: false, reason: "field_mismatch:payment_amount" };
    }
    if (finEv.fee_amount !== taskVerified.fee_amount) {
      return { ok: false, reason: "field_mismatch:fee_amount" };
    }
    if (
      a.settlement.payment_amount !== undefined &&
      a.settlement.payment_amount !== null &&
      finEv.payment_amount.toString() !== a.settlement.payment_amount
    ) {
      return { ok: false, reason: "field_mismatch:payment_amount" };
    }
    if (
      a.settlement.fee_amount !== undefined &&
      a.settlement.fee_amount !== null &&
      finEv.fee_amount.toString() !== a.settlement.fee_amount
    ) {
      return { ok: false, reason: "field_mismatch:fee_amount" };
    }
    // ISA-SDK-4 / VOW-PY-3 parity: TaskFinalized does not carry content_id_hash; fail closed
    // if the receipt asserts a non-null content_id_hash without a verified WorkSubmitted binding.
    if (
      a.content_id_hash !== undefined &&
      a.content_id_hash !== null &&
      !workSubmittedVerifiedAgent
    ) {
      return { ok: false, reason: "event_not_found" };
    }
  } else if (a.settlement.state === "resolved_agent_won") {
    const rcIxIndex = tx.parsed.instructions.findIndex(
      (ix) =>
        ix.program_id === a.program_id &&
        ix.accounts.length >= 8 &&
        ix.accounts[0] === a.account &&
        decodeResolveChallengeInstruction(ix.data) !== null,
    );
    const rcdIxIndex =
      rcIxIndex < 0
        ? tx.parsed.instructions.findIndex(
            (ix) =>
              ix.program_id === a.program_id &&
              ix.data.length === 8 &&
              bytesEqual(
                ix.data,
                SHILLBOT_INSTRUCTION_DISCRIMINATORS.resolve_challenge_default,
              ) &&
              ix.accounts.length >= 7 &&
              ix.accounts[0] === a.account,
          )
        : -1;

    if (rcIxIndex >= 0) {
      matchedFinIxIndex = rcIxIndex;
      const rcIx = tx.parsed.instructions[rcIxIndex];
      const dec = decodeResolveChallengeInstruction(rcIx.data)!;
      if (dec.challenger_won) {
        return { ok: false, reason: "state_invalid" };
      }
      if (rcIx.accounts[2] !== globalStatePda) {
        return { ok: false, reason: "instruction_not_found" };
      }
      const authorityKeyIdx = rcIx.accountKeyIndexes[3];
      if (
        authorityKeyIdx === undefined ||
        authorityKeyIdx >= tx.parsed.header.numRequiredSignatures
      ) {
        return { ok: false, reason: "instruction_not_found" };
      }
      if (rcIx.accounts[5] !== a.client) {
        return { ok: false, reason: "field_mismatch:client" };
      }
      // P1-02: rcIx.accounts[4] is task.payout_to (which may be an extension-credit Advance PDA,
      // not task.agent). Require agent attribution strictly from WorkSubmitted (verify_tx or submit_tx).
      if (!workSubmittedVerifiedAgent) {
        return { ok: false, reason: "event_not_found" };
      }

      const rcEvents = logRes.events
        .filter(
          (ev) =>
            ev.depth === 1 &&
            ev.programId === a.program_id &&
            ev.topLevelIndex === rcIxIndex,
        )
        .map((ev) => decodeChallengeResolvedEvent(ev.data))
        .filter(
          (ev): ev is NonNullable<ReturnType<typeof decodeChallengeResolvedEvent>> =>
            ev !== null,
        );
      if (rcEvents.length === 0) {
        return { ok: false, reason: "event_not_found" };
      }
      const rcEv =
        rcEvents.find((ev) => ev.task_id === expectedTaskId) ?? rcEvents[0];
      if (rcEv.task_id !== expectedTaskId) {
        return { ok: false, reason: "field_mismatch:task_id" };
      }
      if (rcEv.challenger_won) {
        return { ok: false, reason: "state_invalid" };
      }
    } else if (rcdIxIndex >= 0) {
      matchedFinIxIndex = rcdIxIndex;
      const rcdIx = tx.parsed.instructions[rcdIxIndex];
      if (rcdIx.accounts[2] !== globalStatePda) {
        return { ok: false, reason: "instruction_not_found" };
      }
      if (rcdIx.accounts[4] !== a.client) {
        return { ok: false, reason: "field_mismatch:client" };
      }
      // P1-02: rcdIx.accounts[3] may be task.payout_to (extension-credit Advance PDA).
      // Require agent attribution strictly from WorkSubmitted (verify_tx or submit_tx).
      if (!workSubmittedVerifiedAgent) {
        return { ok: false, reason: "event_not_found" };
      }

      const rcdEvents = logRes.events
        .filter(
          (ev) =>
            ev.depth === 1 &&
            ev.programId === a.program_id &&
            ev.topLevelIndex === rcdIxIndex,
        )
        .map((ev) => decodeChallengeDefaultResolvedEvent(ev.data))
        .filter(
          (
            ev,
          ): ev is NonNullable<ReturnType<typeof decodeChallengeDefaultResolvedEvent>> =>
            ev !== null,
        );
      if (rcdEvents.length === 0) {
        return { ok: false, reason: "event_not_found" };
      }
      const rcdEv =
        rcdEvents.find((ev) => ev.task_id === expectedTaskId) ?? rcdEvents[0];
      if (rcdEv.task_id !== expectedTaskId) {
        return { ok: false, reason: "field_mismatch:task_id" };
      }
      if (rcdEv.payment_amount !== taskVerified.payment_amount) {
        return { ok: false, reason: "field_mismatch:payment_amount" };
      }
      if (rcdEv.fee_amount !== taskVerified.fee_amount) {
        return { ok: false, reason: "field_mismatch:fee_amount" };
      }
      if (
        a.settlement.payment_amount !== undefined &&
        a.settlement.payment_amount !== null &&
        rcdEv.payment_amount.toString() !== a.settlement.payment_amount
      ) {
        return { ok: false, reason: "field_mismatch:payment_amount" };
      }
      if (
        a.settlement.fee_amount !== undefined &&
        a.settlement.fee_amount !== null &&
        rcdEv.fee_amount.toString() !== a.settlement.fee_amount
      ) {
        return { ok: false, reason: "field_mismatch:fee_amount" };
      }
    } else {
      return { ok: false, reason: "instruction_not_found" };
    }
  } else {
    return { ok: false, reason: "state_invalid" };
  }

  if (
    a.settlement.finalized_at !== undefined &&
    a.settlement.finalized_at !== null
  ) {
    const wireFinSeconds = Math.floor(Date.parse(a.settlement.finalized_at) / 1000);
    if (tx.blockTime === null || Math.abs(wireFinSeconds - tx.blockTime) > 1) {
      return { ok: false, reason: "field_mismatch:finalized_at" };
    }
  }

  return { ok: true, finalizeIxIndex: matchedFinIxIndex };
}
function txInvokesProgram(tx: NormalizedSolanaTx, programId: string): boolean {
  return (
    tx.parsed.instructions.some((ix) => ix.program_id === programId) ||
    tx.parsed.resolvedAccountKeys.includes(programId)
  );
}

/**
 * Solana Sealevel runtime invariant: NO instruction (top-level or CPI at any depth)
 * can mutate, create, reopen, or close `account` unless `account` is write-locked in
 * the top-level transaction message (static writable header slice or ALT writable).
 */
function isAccountWritableInTx(tx: NormalizedSolanaTx, account: string): boolean {
  const staticKeys = tx.parsed.accountKeysBase58;
  const {
    numRequiredSignatures,
    numReadonlySignedAccounts,
    numReadonlyUnsignedAccounts,
  } = tx.parsed.header;
  const writableSignedEnd = numRequiredSignatures - numReadonlySignedAccounts;
  const writableUnsignedEnd = staticKeys.length - numReadonlyUnsignedAccounts;

  for (let i = 0; i < staticKeys.length; i++) {
    if (staticKeys[i] === account) {
      if (i < writableSignedEnd) return true;
      if (i >= numRequiredSignatures && i < writableUnsignedEnd) return true;
    }
  }
  const loadedWritable = tx.meta?.loadedAddresses?.writable ?? [];
  return loadedWritable.includes(account);
}

function txHasCreateTaskForAccount(
  tx: NormalizedSolanaTx,
  programId: string,
  account: string,
): boolean {
  return tx.parsed.instructions.some(
    (ix) =>
      ix.program_id === programId &&
      ix.accounts.length >= 4 &&
      ix.accounts[1] === account &&
      decodeCreateTaskInstruction(ix.data) !== null,
  );
}

type TxSubmissionEpochAction =
  | {
      readonly kind: "submit";
      readonly topLevelIndex: number;
      readonly isCpi: boolean;
      readonly cpiOrdinal?: number;
      readonly eventFromLogsOnly?: WorkSubmittedEvent;
    }
  | {
      readonly kind: "reopen";
      readonly topLevelIndex: number;
      readonly isCpi: boolean;
    };

/**
 * Extract all submission-epoch actions (`submit_work`/`submit_work_session` and
 * `TaskReopened`/score-0 `verify_task*`) targeting `a.account` within `[minTopLevel, maxTopLevelExclusive)`
 * in exact Solana execution order across BOTH top-level instructions and CPI inner instructions
 * (VOW-1 & VOW-3).
 */
function extractSubmissionEpochActionsInRange(
  tx: NormalizedSolanaTx,
  a: VowV2Attestation,
  expectedTaskId: bigint,
  globalStatePda: string,
  logEvents: readonly ParsedProgramDataEvent[],
  opts?: {
    minTopLevel?: number;
    maxTopLevelExclusive?: number;
    skipTopLevelIndex?: number;
  },
): TxSubmissionEpochAction[] {
  if (!isAccountWritableInTx(tx, a.account) || !txInvokesProgram(tx, a.program_id)) {
    return [];
  }
  const minIdx = opts?.minTopLevel ?? 0;
  const maxIdxExcl = opts?.maxTopLevelExclusive ?? tx.parsed.instructions.length;
  const skipIdx = opts?.skipTopLevelIndex;
  const actions: TxSubmissionEpochAction[] = [];

  for (
    let topLevelIdx = minIdx;
    topLevelIdx < maxIdxExcl && topLevelIdx < tx.parsed.instructions.length;
    topLevelIdx++
  ) {
    if (topLevelIdx !== skipIdx) {
      const ix = tx.parsed.instructions[topLevelIdx];
      if (ix.program_id === a.program_id) {
        const subDec = decodeSubmitWorkInstruction(ix.data);
        if (subDec) {
          const minAccounts = subDec.kind === "submit_work_session" ? 5 : 4;
          if (
            ix.accounts.length >= minAccounts &&
            ix.accounts[0] === a.account &&
            ix.accounts[1] === globalStatePda
          ) {
            const signerPos = subDec.kind === "submit_work_session" ? 4 : 3;
            const signerKeyIdx = ix.accountKeyIndexes[signerPos];
            if (
              signerKeyIdx !== undefined &&
              signerKeyIdx < tx.parsed.header.numRequiredSignatures
            ) {
              actions.push({
                kind: "submit",
                topLevelIndex: topLevelIdx,
                isCpi: false,
              });
            }
          }
        } else {
          const verDec = decodeVerifyTaskInstruction(ix.data);
          if (
            verDec &&
            ix.accounts.length >= 3 &&
            ix.accounts[0] === a.account &&
            ix.accounts[1] === globalStatePda
          ) {
            const hasDepth1ReopenEvent = logEvents.some(
              (ev) =>
                ev.depth === 1 &&
                ev.programId === a.program_id &&
                ev.topLevelIndex === topLevelIdx &&
                decodeTaskReopenedEvent(ev.data)?.task_id === expectedTaskId,
            );
            if (verDec.score === 0n || hasDepth1ReopenEvent) {
              actions.push({
                kind: "reopen",
                topLevelIndex: topLevelIdx,
                isCpi: false,
              });
            }
          }
        }
      }
    }

    if (tx.innerInstructionsByTopLevel !== null) {
      const innerIxs = tx.innerInstructionsByTopLevel.get(topLevelIdx) ?? [];
      let shillbotCpiOrd = 0;
      for (const innerIx of innerIxs) {
        if (innerIx.program_id !== a.program_id) continue;
        const cpiOrd = shillbotCpiOrd++;
        const subDec = decodeSubmitWorkInstruction(innerIx.data);
        if (subDec) {
          const minAccounts = subDec.kind === "submit_work_session" ? 5 : 4;
          if (
            innerIx.accounts.length >= minAccounts &&
            innerIx.accounts[0] === a.account &&
            innerIx.accounts[1] === globalStatePda
          ) {
            actions.push({
              kind: "submit",
              topLevelIndex: topLevelIdx,
              isCpi: true,
              cpiOrdinal: cpiOrd,
            });
          }
          continue;
        }
        const verDec = decodeVerifyTaskInstruction(innerIx.data);
        if (
          verDec &&
          innerIx.accounts.length >= 3 &&
          innerIx.accounts[0] === a.account &&
          innerIx.accounts[1] === globalStatePda
        ) {
          const hasCpiReopenEvent = logEvents.some(
            (ev) =>
              ev.depth >= 2 &&
              ev.programId === a.program_id &&
              ev.topLevelIndex === topLevelIdx &&
              ev.cpiOrdinal === cpiOrd &&
              decodeTaskReopenedEvent(ev.data)?.task_id === expectedTaskId,
          );
          if (verDec.score === 0n || hasCpiReopenEvent) {
            actions.push({
              kind: "reopen",
              topLevelIndex: topLevelIdx,
              isCpi: true,
            });
          }
        }
      }
    } else {
      // Stripped / legacy RPC without meta.innerInstructions: a.account is ALREADY verified
      // writable in this tx, so fail closed on depth >= 2 WorkSubmitted / TaskReopened events
      // matching expectedTaskId in exact log execution order.
      for (const ev of logEvents) {
        if (
          ev.programId !== a.program_id ||
          ev.depth < 2 ||
          ev.topLevelIndex !== topLevelIdx
        ) {
          continue;
        }
        const tr = decodeTaskReopenedEvent(ev.data);
        if (tr !== null && tr.task_id === expectedTaskId) {
          actions.push({
            kind: "reopen",
            topLevelIndex: topLevelIdx,
            isCpi: true,
          });
          continue;
        }
        const ws = decodeWorkSubmittedEvent(ev.data);
        if (ws !== null && ws.task_id === expectedTaskId) {
          actions.push({
            kind: "submit",
            topLevelIndex: topLevelIdx,
            isCpi: true,
            eventFromLogsOnly: ws,
          });
        }
      }
    }
  }

  return actions;
}

function validateSubmitAction(
  a: VowV2Attestation,
  tx: NormalizedSolanaTx,
  expectedTaskId: bigint,
  action: Extract<TxSubmissionEpochAction, { kind: "submit" }>,
  logEvents: readonly ParsedProgramDataEvent[],
  minSlot: number | null,
  maxSlot: number,
): { ok: true; submitIxIndex: number } | { ok: false; reason: FailureReason } {
  if (tx.slot > maxSlot || (minSlot !== null && tx.slot < minSlot)) {
    return { ok: false, reason: "tx_order_invalid" };
  }
  let ws: WorkSubmittedEvent;
  if (action.eventFromLogsOnly) {
    ws = action.eventFromLogsOnly;
  } else {
    const matchedEvents = logEvents.filter((ev) => {
      if (ev.programId !== a.program_id || ev.topLevelIndex !== action.topLevelIndex) {
        return false;
      }
      if (!action.isCpi) {
        return ev.depth === 1;
      }
      return ev.depth >= 2 && ev.cpiOrdinal === action.cpiOrdinal;
    });
    const wsEvents = matchedEvents
      .map((ev) => decodeWorkSubmittedEvent(ev.data))
      .filter((ev): ev is WorkSubmittedEvent => ev !== null);
    if (wsEvents.length === 0) {
      return { ok: false, reason: "event_not_found" };
    }
    ws = wsEvents.find((ev) => ev.task_id === expectedTaskId) ?? wsEvents[0];
  }
  if (ws.task_id !== expectedTaskId) {
    return { ok: false, reason: "field_mismatch:task_id" };
  }
  if (ws.agent !== a.agent) {
    return { ok: false, reason: "field_mismatch:agent" };
  }
  if (
    a.content_id_hash !== null &&
    a.content_id_hash !== undefined &&
    ws.content_id_hash !== a.content_id_hash
  ) {
    return { ok: false, reason: "field_mismatch:content_id_hash" };
  }
  return { ok: true, submitIxIndex: action.topLevelIndex };
}

function validateCreateTransaction(
  a: VowV2Attestation,
  tx: NormalizedSolanaTx,
  verifySlot: number,
  globalStatePda: string,
): { ok: true; createIxIndex: number } | { ok: false; reason: FailureReason } {
  if (tx.slot > verifySlot) {
    return { ok: false, reason: "tx_order_invalid" };
  }

  let matchedIx: ParsedWireSolanaTx["instructions"][number] | null = null;
  let matchedIxIndex = -1;
  let decodedIx: ReturnType<typeof decodeCreateTaskInstruction> = null;
  for (let ixIdx = 0; ixIdx < tx.parsed.instructions.length; ixIdx++) {
    const ix = tx.parsed.instructions[ixIdx];
    if (ix.program_id !== a.program_id) continue;
    const dec = decodeCreateTaskInstruction(ix.data);
    if (!dec) continue;
    if (ix.accounts.length >= 4 && ix.accounts[1] === a.account) {
      matchedIx = ix;
      matchedIxIndex = ixIdx;
      decodedIx = dec;
      break;
    }
  }
  if (!matchedIx || !decodedIx || matchedIxIndex < 0) {
    return { ok: false, reason: "instruction_not_found" };
  }

  if (matchedIx.accounts[0] !== globalStatePda) {
    return { ok: false, reason: "instruction_not_found" };
  }
  if (matchedIx.accounts[3] !== a.client) {
    return { ok: false, reason: "field_mismatch:client" };
  }
  const clientKeyIdx = matchedIx.accountKeyIndexes[3];
  if (
    clientKeyIdx === undefined ||
    clientKeyIdx >= tx.parsed.header.numRequiredSignatures
  ) {
    return { ok: false, reason: "instruction_not_found" };
  }

  const expectedTaskId = BigInt(a.task_id);
  if (decodedIx.nonce !== expectedTaskId) {
    return { ok: false, reason: "field_mismatch:task_id" };
  }
  if (decodedIx.platform !== a.platform) {
    return { ok: false, reason: "field_mismatch:platform" };
  }
  if (
    a.content_hash !== null &&
    a.content_hash !== undefined &&
    decodedIx.content_hash !== a.content_hash
  ) {
    return { ok: false, reason: "field_mismatch:content_hash" };
  }
  if (
    decodedIx.verification_kind !== undefined &&
    decodedIx.verification_kind !== a.verification_kind
  ) {
    return { ok: false, reason: "field_mismatch:verification_kind" };
  }

  const logRes = parseProgramLogEvents(
    tx.meta?.logMessages,
    a.program_id,
    tx.parsed.instructions.map((ix) => ix.program_id),
  );
  if (!logRes.ok) {
    return { ok: false, reason: "logs_truncated" };
  }
  const depth1Events = logRes.events.filter(
    (ev) =>
      ev.depth === 1 &&
      ev.programId === a.program_id &&
      ev.topLevelIndex === matchedIxIndex,
  );
  const createdEvents = depth1Events
    .map((ev) => decodeTaskCreatedEvent(ev.data))
    .filter(
      (ev): ev is NonNullable<ReturnType<typeof decodeTaskCreatedEvent>> =>
        ev !== null,
    );
  if (createdEvents.length === 0) {
    return { ok: false, reason: "event_not_found" };
  }
  const createdEv =
    createdEvents.find((ev) => ev.task_id === expectedTaskId) ?? createdEvents[0];
  if (createdEv.task_id !== expectedTaskId) {
    return { ok: false, reason: "field_mismatch:task_id" };
  }
  if (createdEv.client !== a.client) {
    return { ok: false, reason: "field_mismatch:client" };
  }
  if (createdEv.platform !== a.platform) {
    return { ok: false, reason: "field_mismatch:platform" };
  }

  return { ok: true, createIxIndex: matchedIxIndex };
}

function validateSubmitTransaction(
  a: VowV2Attestation,
  tx: NormalizedSolanaTx,
  minSlot: number | null,
  maxSlot: number,
  globalStatePda: string,
  rangeOpts?: { minTopLevel?: number; maxTopLevelExclusive?: number },
): { ok: true; submitIxIndex: number } | { ok: false; reason: FailureReason } {
  if (tx.slot > maxSlot || (minSlot !== null && tx.slot < minSlot)) {
    return { ok: false, reason: "tx_order_invalid" };
  }

  const logRes = parseProgramLogEvents(
    tx.meta?.logMessages,
    a.program_id,
    tx.parsed.instructions.map((ix) => ix.program_id),
  );
  if (!logRes.ok) {
    return { ok: false, reason: "logs_truncated" };
  }
  const expectedTaskId = BigInt(a.task_id);
  const actions = extractSubmissionEpochActionsInRange(
    tx,
    a,
    expectedTaskId,
    globalStatePda,
    logRes.events,
    rangeOpts,
  );
  if (actions.length === 0) {
    return { ok: false, reason: "instruction_not_found" };
  }
  // Bind strictly to the latest submission-epoch action in execution order (VOW-1):
  // if a TaskReopened / score-0 verify_task* follows submit_work with no later submit_work,
  // reject fail-closed as pda_lifecycle_discontinuous.
  const lastAction = actions[actions.length - 1];
  if (lastAction.kind === "reopen") {
    return { ok: false, reason: "pda_lifecycle_discontinuous" };
  }
  return validateSubmitAction(
    a,
    tx,
    expectedTaskId,
    lastAction,
    logRes.events,
    minSlot,
    maxSlot,
  );
}

function handlePreVerifySubmitOrReopen(
  sig: string,
  midTx: NormalizedSolanaTx,
  a: VowV2Attestation,
  expectedTaskId: bigint,
  globalStatePda: string,
  minSlot: number | null,
  verifySlot: number,
  submitSig: string | null,
  state: {
    seenExplicitSubmit: boolean;
    checkedLatestSubmit: boolean;
    workSubmittedVerifiedAgent: boolean;
  },
  rangeOpts?: { minTopLevel?: number; maxTopLevelExclusive?: number },
): { ok: true } | { ok: false; reason: FailureReason } {
  const logRes = parseProgramLogEvents(
    midTx.meta?.logMessages,
    a.program_id,
    midTx.parsed.instructions.map((ix) => ix.program_id),
  );
  if (!logRes.ok) {
    return { ok: false, reason: "logs_truncated" };
  }
  const actions = extractSubmissionEpochActionsInRange(
    midTx,
    a,
    expectedTaskId,
    globalStatePda,
    logRes.events,
    rangeOpts,
  );
  if (actions.length === 0) {
    if (submitSig !== null && sig === submitSig) {
      return { ok: false, reason: "tx_order_invalid" };
    }
    return { ok: true };
  }

  if (state.checkedLatestSubmit) {
    // Winning submission already bound in a later tx (or verify_tx). Earlier TaskReopened
    // and earlier submit_work from a prior submission epoch are allowed, UNLESS the caller
    // explicitly pointed submit_tx_signature to this stale pre-reopen tx!
    if (submitSig !== null && sig === submitSig) {
      return { ok: false, reason: "pda_lifecycle_discontinuous" };
    }
    return { ok: true };
  }

  const lastAction = actions[actions.length - 1];
  if (lastAction.kind === "reopen") {
    // Crossed a TaskReopened / score-0 verify boundary backwards before finding any winning submission.
    return { ok: false, reason: "pda_lifecycle_discontinuous" };
  }

  if (submitSig !== null && sig !== submitSig) {
    // Caller's explicit submit_tx_signature is NOT the latest submission before verify_tx.
    return { ok: false, reason: "pda_lifecycle_discontinuous" };
  }

  const validated = validateSubmitAction(
    a,
    midTx,
    expectedTaskId,
    lastAction,
    logRes.events,
    minSlot,
    verifySlot,
  );
  if (!validated.ok) {
    return { ok: false, reason: validated.reason };
  }
  state.workSubmittedVerifiedAgent = true;
  state.checkedLatestSubmit = true;
  if (submitSig !== null && sig === submitSig) {
    state.seenExplicitSubmit = true;
  }
  return { ok: true };
}

function instructionTargetsTaskPda(
  breakingKind: LifecycleBreakingInstructionKind,
  ix: ParsedWireInstruction,
  taskAccount: string,
  globalStatePda: string,
): boolean {
  switch (breakingKind) {
    case "create_task":
      return ix.accounts.length >= 4 && ix.accounts[1] === taskAccount;
    case "finalize_task":
      return ix.accounts.length >= 5 && ix.accounts[0] === taskAccount;
    case "expire_task":
      return ix.accounts.length >= 3 && ix.accounts[0] === taskAccount;
    case "resolve_challenge":
      return ix.accounts.length >= 8 && ix.accounts[0] === taskAccount;
    case "resolve_challenge_default":
      return ix.accounts.length >= 7 && ix.accounts[0] === taskAccount;
    case "emergency_return":
      return (
        ix.accounts.length >= 4 &&
        ix.accounts[0] === globalStatePda &&
        ix.accounts.slice(2).includes(taskAccount)
      );
  }
}

function scanTxRangeForLifecycleBreak(
  tx: NormalizedSolanaTx,
  a: VowV2Attestation,
  expectedTaskId: bigint,
  globalStatePda: string,
  opts?: {
    minTopLevel?: number;
    maxTopLevelExclusive?: number;
    skipTopLevelIndex?: number;
    ignoreCreateTask?: boolean;
    checkTaskReopened?: boolean;
  },
): FailureReason | null {
  // Sealevel runtime invariant (VOW-2): if a.account is not write-locked in this tx
  // (or a.program_id is never referenced), no instruction or CPI can mutate/close/reopen a.account.
  if (!isAccountWritableInTx(tx, a.account) || !txInvokesProgram(tx, a.program_id)) {
    return null;
  }

  const minIdx = opts?.minTopLevel ?? 0;
  const maxIdxExcl = opts?.maxTopLevelExclusive ?? tx.parsed.instructions.length;
  const skipIdx = opts?.skipTopLevelIndex;
  const ignoreCreateTask = opts?.ignoreCreateTask ?? false;
  const checkTaskReopened = opts?.checkTaskReopened ?? false;
  const breakingTopLevelIndexes = new Set<number>();
  const verifyTopLevelIndexes = new Set<number>();
  const verifyCpiTargets = new Set<string>();
  const otherTaskTargetingTopLevelIndexes = new Set<number>();
  const otherTaskTargetingCpiTargets = new Set<string>();

  for (let ixIdx = minIdx; ixIdx < maxIdxExcl && ixIdx < tx.parsed.instructions.length; ixIdx++) {
    if (ixIdx === skipIdx) continue;
    const ix = tx.parsed.instructions[ixIdx];
    if (ix.program_id !== a.program_id) continue;
    const breaking = classifyLifecycleBreakingInstruction(ix.data);
    if (breaking !== null) {
      if (ignoreCreateTask && breaking === "create_task") continue;
      if (instructionTargetsTaskPda(breaking, ix, a.account, globalStatePda)) {
        breakingTopLevelIndexes.add(ixIdx);
      }
      continue;
    }
    const verDec = decodeVerifyTaskInstruction(ix.data);
    if (verDec !== null) {
      if (
        checkTaskReopened &&
        ix.accounts.length >= 3 &&
        ix.accounts[0] === a.account &&
        ix.accounts[1] === globalStatePda
      ) {
        if (verDec.score === 0n) {
          breakingTopLevelIndexes.add(ixIdx);
        } else {
          verifyTopLevelIndexes.add(ixIdx);
        }
      }
      continue;
    }
    if (ix.accounts.includes(a.account)) {
      otherTaskTargetingTopLevelIndexes.add(ixIdx);
    }
  }

  if (tx.innerInstructionsByTopLevel !== null) {
    for (const [topLevelIdx, innerIxs] of tx.innerInstructionsByTopLevel.entries()) {
      if (topLevelIdx < minIdx || topLevelIdx >= maxIdxExcl) continue;
      let shillbotCpiOrd = 0;
      for (const innerIx of innerIxs) {
        if (innerIx.program_id !== a.program_id) continue;
        const cpiOrd = shillbotCpiOrd;
        shillbotCpiOrd += 1;
        const breaking = classifyLifecycleBreakingInstruction(innerIx.data);
        if (breaking !== null) {
          if (ignoreCreateTask && breaking === "create_task") continue;
          if (instructionTargetsTaskPda(breaking, innerIx, a.account, globalStatePda)) {
            breakingTopLevelIndexes.add(topLevelIdx);
          }
          continue;
        }
        const verDec = decodeVerifyTaskInstruction(innerIx.data);
        if (verDec !== null) {
          if (
            checkTaskReopened &&
            innerIx.accounts.length >= 3 &&
            innerIx.accounts[0] === a.account &&
            innerIx.accounts[1] === globalStatePda
          ) {
            if (verDec.score === 0n) {
              breakingTopLevelIndexes.add(topLevelIdx);
            } else {
              verifyCpiTargets.add(`${topLevelIdx}:${cpiOrd}`);
            }
          }
          continue;
        }
        if (innerIx.accounts.includes(a.account)) {
          otherTaskTargetingCpiTargets.add(`${topLevelIdx}:${cpiOrd}`);
        }
      }
    }
  }

  if (breakingTopLevelIndexes.size > 0) {
    return "pda_lifecycle_discontinuous";
  }

  const midLogs = parseProgramLogEvents(
    tx.meta?.logMessages,
    a.program_id,
    tx.parsed.instructions.map((ix) => ix.program_id),
  );
  if (!midLogs.ok) {
    return "logs_truncated";
  }

  const hasInnerInstructions = tx.innerInstructionsByTopLevel !== null;
  for (const ev of midLogs.events) {
    if (ev.programId !== a.program_id) continue;
    if (ev.topLevelIndex < minIdx || ev.topLevelIndex >= maxIdxExcl) continue;
    if (ev.depth === 1 && ev.topLevelIndex === skipIdx) continue;

    const tc = decodeTaskCreatedEvent(ev.data);
    const tf = tc ? null : decodeTaskFinalizedEvent(ev.data);
    const rc = tc || tf ? null : decodeChallengeResolvedEvent(ev.data);
    const rcd = tc || tf || rc ? null : decodeChallengeDefaultResolvedEvent(ev.data);
    const te = tc || tf || rc || rcd ? null : decodeTaskExpiredEvent(ev.data);
    const er = tc || tf || rc || rcd || te ? null : decodeEmergencyReturnEvent(ev.data);
    const tr =
      !checkTaskReopened || tc || tf || rc || rcd || te || er
        ? null
        : decodeTaskReopenedEvent(ev.data);

    const isBreakingTaskCreated =
      !ignoreCreateTask &&
      tc !== null &&
      tc.task_id === expectedTaskId &&
      tc.client === a.client;

    const isBreakingTaskReopened =
      checkTaskReopened &&
      tr !== null &&
      tr.task_id === expectedTaskId;

    const isOtherBreakingEvent =
      (tf !== null && tf.task_id === expectedTaskId) ||
      (rc !== null && rc.task_id === expectedTaskId) ||
      (rcd !== null && rcd.task_id === expectedTaskId) ||
      (te !== null && te.task_id === expectedTaskId) ||
      (er !== null && er.task_ids.includes(expectedTaskId));

    if (!isBreakingTaskCreated && !isBreakingTaskReopened && !isOtherBreakingEvent) {
      continue;
    }

    if (ev.depth === 1) {
      if (
        isBreakingTaskCreated ||
        (isBreakingTaskReopened &&
          (verifyTopLevelIndexes.has(ev.topLevelIndex) ||
            otherTaskTargetingTopLevelIndexes.has(ev.topLevelIndex))) ||
        (isOtherBreakingEvent && otherTaskTargetingTopLevelIndexes.has(ev.topLevelIndex))
      ) {
        return "pda_lifecycle_discontinuous";
      }
    } else if (hasInnerInstructions) {
      const cpiKey =
        ev.cpiOrdinal !== undefined ? `${ev.topLevelIndex}:${ev.cpiOrdinal}` : null;
      if (
        isBreakingTaskCreated ||
        (isBreakingTaskReopened &&
          cpiKey !== null &&
          (verifyCpiTargets.has(cpiKey) || otherTaskTargetingCpiTargets.has(cpiKey))) ||
        (isOtherBreakingEvent &&
          cpiKey !== null &&
          otherTaskTargetingCpiTargets.has(cpiKey))
      ) {
        return "pda_lifecycle_discontinuous";
      }
    } else {
      // Legacy fixture / stripped RPC without meta.innerInstructions (a.account is ALREADY
      // verified writable above): fail closed on breaking CPI events matching expectedTaskId.
      return "pda_lifecycle_discontinuous";
    }
  }
  return null;
}

function checkProgramTxForLifecycleBreak(
  tx: NormalizedSolanaTx,
  a: VowV2Attestation,
  expectedTaskId: bigint,
  globalStatePda: string,
  ignoreCreateTask = false,
  checkTaskReopened = false,
): FailureReason | null {
  return scanTxRangeForLifecycleBreak(tx, a, expectedTaskId, globalStatePda, {
    ignoreCreateTask,
    checkTaskReopened,
  });
}

/**
 * Paginated, `program_id`- and write-lock-filtered history walker (P1-02, VOW-2):
 * walks up to `maxContinuityPages` (default 20 × 100 = 2,000 raw signatures) from
 * `beforeSig` down to `untilSig` (or until `onProgramTx` signals `"stop"`), skipping
 * failed txs without RPC `getTransaction` calls, fetching candidate txs in bounded
 * concurrent batches, and ignoring non-program / read-only spam transactions.
 */
async function walkPaginatedProgramHistory(
  rpc: VowRpcConnection,
  a: VowV2Attestation,
  beforeSig: string,
  untilSig: string | undefined,
  onProgramTx: (
    sig: string,
    tx: NormalizedSolanaTx,
  ) =>
    | { action: "continue" }
    | { action: "stop" }
    | { action: "fail"; reason: FailureReason; hint?: string },
  maxContinuityPages?: number,
): Promise<{ ok: true; stoppedEarly: boolean } | { ok: false; reason: FailureReason; hint?: string }> {
  const maxPages =
    maxContinuityPages !== undefined &&
    Number.isInteger(maxContinuityPages) &&
    maxContinuityPages >= 1
      ? maxContinuityPages
      : DEFAULT_CONTINUITY_MAX_PAGES;
  let cursorBefore: string | undefined = beforeSig;
  const seenSigs = new Set<string>([beforeSig]);
  let exhausted = false;

  for (let page = 0; page < maxPages; page++) {
    const batch = await rpc.getSignaturesForAddress!(
      asSolanaPublicKey(a.account),
      {
        before: cursorBefore,
        ...(untilSig ? { until: untilSig } : {}),
        limit: CONTINUITY_PAGE_SIZE,
        commitment: "finalized",
      },
      "finalized",
    );

    if (batch.length === 0) {
      exhausted = true;
      break;
    }

    let madeProgress = false;
    const candidateSigs: string[] = [];
    for (const sigInfo of batch) {
      if (untilSig && sigInfo.signature === untilSig) {
        exhausted = true;
        break;
      }
      if (seenSigs.has(sigInfo.signature)) {
        continue;
      }
      seenSigs.add(sigInfo.signature);
      madeProgress = true;

      // Failed intermediate transactions rolled back on-chain and cannot mutate/close the PDA.
      if (sigInfo.err !== null && sigInfo.err !== undefined) {
        continue;
      }
      candidateSigs.push(sigInfo.signature);
    }

    for (let i = 0; i < candidateSigs.length; i += CONTINUITY_TX_CONCURRENCY) {
      const chunk = candidateSigs.slice(i, i + CONTINUITY_TX_CONCURRENCY);
      const fetchedChunk = await Promise.all(
        chunk.map((sig) => fetchTxOrPruned(rpc, sig, "finalized")),
      );
      for (let j = 0; j < chunk.length; j++) {
        const sig = chunk[j];
        const midTxRes = fetchedChunk[j];
        if (!midTxRes.ok) {
          if (midTxRes.reason === "rpc_history_pruned") {
            return { ok: false, reason: midTxRes.reason, hint: midTxRes.hint };
          }
          return { ok: false, reason: "pda_lifecycle_discontinuous" };
        }

        // Filter strictly for transactions that BOTH invoke a.program_id AND write-lock
        // a.account (immune to Memo/SOL spam and read-only remaining_account spoofs).
        if (
          !txInvokesProgram(midTxRes.tx, a.program_id) ||
          !isAccountWritableInTx(midTxRes.tx, a.account)
        ) {
          continue;
        }

        const decision = onProgramTx(sig, midTxRes.tx);
        if (decision.action === "fail") {
          return { ok: false, reason: decision.reason, hint: decision.hint };
        }
        if (decision.action === "stop") {
          return { ok: true, stoppedEarly: true };
        }
      }
    }

    if (exhausted) {
      break;
    }
    if (batch.length < CONTINUITY_PAGE_SIZE) {
      exhausted = true;
      break;
    }
    if (!madeProgress) {
      return { ok: false, reason: "pda_lifecycle_discontinuous" };
    }
    cursorBefore = batch[batch.length - 1].signature;
  }

  if (!exhausted) {
    return { ok: false, reason: "pda_lifecycle_discontinuous" };
  }
  return { ok: true, stoppedEarly: false };
}

async function verifyV2FinalizedTxAnchored(
  a: VowV2Attestation,
  rpc: VowRpcConnection,
  globalStatePda: string,
  checks: VowVerificationChecks,
  maxContinuityPages?: number,
): Promise<{ reason: FailureReason; hint?: string } | null> {
  if (
    typeof rpc.getTransaction !== "function" ||
    typeof rpc.getSignaturesForAddress !== "function"
  ) {
    return {
      reason: "rpc_method_unsupported",
      hint: "Finalized VOW v2 verification requires an RPC connection exposing getTransaction and getSignaturesForAddress.",
    };
  }

  const verifySig = a.settlement.verify_tx_signature!;
  const finalizeSig = a.settlement.finalize_tx_signature!;
  const createSig = a.settlement.create_tx_signature ?? null;
  const submitSig = a.settlement.submit_tx_signature ?? null;
  const expectedTaskId = BigInt(a.task_id);

  // 1. Fetch and verify `verify_tx` (finalized).
  const fetchedVerify = await fetchTxOrPruned(rpc, verifySig, "finalized");
  if (!fetchedVerify.ok) {
    return { reason: fetchedVerify.reason, hint: fetchedVerify.hint };
  }
  const verifyRes = validateVerifyTransaction(a, fetchedVerify.tx, globalStatePda);
  if (!verifyRes.ok) {
    return { reason: verifyRes.reason };
  }
  const verifySlot = fetchedVerify.tx.slot;
  checks.verify_slot = verifySlot;

  // 1b. Fetch `finalize_tx` early and fail fast on pruned/missing/failed/out-of-order txs.
  const fetchedFinalize = await fetchTxOrPruned(rpc, finalizeSig, "finalized");
  if (!fetchedFinalize.ok) {
    return { reason: fetchedFinalize.reason, hint: fetchedFinalize.hint };
  }
  if (!(verifySlot < fetchedFinalize.tx.slot)) {
    return { reason: "tx_order_invalid" };
  }

  const submitState = {
    seenExplicitSubmit: submitSig === null || submitSig === verifySig,
    checkedLatestSubmit: verifyRes.workSubmittedVerifiedAgent,
    workSubmittedVerifiedAgent: verifyRes.workSubmittedVerifiedAgent,
  };

  let createVerified = false;
  let createSlot: number | null = null;
  let resolvedCreateSig: string | null = null;
  let resolvedCreateIxIndex = -1;

  // Support single-tx create+verify edge case if present.
  if (txHasCreateTaskForAccount(fetchedVerify.tx, a.program_id, a.account)) {
    // ISA-SDK-4 / VOW-PY-2 parity: When create_task for a.account is bundled inside verify_tx,
    // any separate submit_tx_signature or create_tx_signature (!= verifySig) cannot belong to this lifecycle.
    if (submitSig !== null && submitSig !== verifySig) {
      return { reason: "tx_order_invalid" };
    }
    if (createSig !== null && createSig !== verifySig) {
      return { reason: "pda_lifecycle_discontinuous" };
    }
    const cr = validateCreateTransaction(a, fetchedVerify.tx, verifySlot, globalStatePda);
    if (!cr.ok) {
      return { reason: cr.reason };
    }
    if (!(cr.createIxIndex < verifyRes.verifyIxIndex)) {
      return { reason: "tx_order_invalid" };
    }
    // Scan between createIxIndex and verifyIxIndex for PDA lifecycle breaks,
    // and at/after verifyIxIndex for BOTH PDA lifecycle breaks and TaskReopened.
    const preVerifySameTxBreak = scanTxRangeForLifecycleBreak(
      fetchedVerify.tx,
      a,
      expectedTaskId,
      globalStatePda,
      {
        minTopLevel: cr.createIxIndex,
        maxTopLevelExclusive: verifyRes.verifyIxIndex,
        skipTopLevelIndex: cr.createIxIndex,
        checkTaskReopened: false,
      },
    );
    if (preVerifySameTxBreak !== null) {
      return { reason: preVerifySameTxBreak };
    }
    const postVerifySameTxBreak = scanTxRangeForLifecycleBreak(
      fetchedVerify.tx,
      a,
      expectedTaskId,
      globalStatePda,
      {
        minTopLevel: verifyRes.verifyIxIndex,
        maxTopLevelExclusive: fetchedVerify.tx.parsed.instructions.length,
        skipTopLevelIndex: verifyRes.verifyIxIndex,
        checkTaskReopened: true,
      },
    );
    if (postVerifySameTxBreak !== null) {
      return { reason: postVerifySameTxBreak };
    }
    createVerified = true;
    createSlot = verifySlot;
    resolvedCreateSig = verifySig;
    resolvedCreateIxIndex = cr.createIxIndex;
    checks.create_slot = verifySlot;
  } else {
    // Separate create_tx & verify_tx: verify_tx MUST NOT bundle any PDA lifecycle-breaking
    // instruction before verifyIxIndex, nor any lifecycle-breaking OR TaskReopened after verifyIxIndex.
    const preVerifyBreak = scanTxRangeForLifecycleBreak(
      fetchedVerify.tx,
      a,
      expectedTaskId,
      globalStatePda,
      {
        minTopLevel: 0,
        maxTopLevelExclusive: verifyRes.verifyIxIndex,
        checkTaskReopened: false,
      },
    );
    if (preVerifyBreak !== null) {
      return { reason: preVerifyBreak };
    }
    const postVerifyBreak = scanTxRangeForLifecycleBreak(
      fetchedVerify.tx,
      a,
      expectedTaskId,
      globalStatePda,
      {
        minTopLevel: verifyRes.verifyIxIndex,
        maxTopLevelExclusive: fetchedVerify.tx.parsed.instructions.length,
        skipTopLevelIndex: verifyRes.verifyIxIndex,
        checkTaskReopened: true,
      },
    );
    if (postVerifyBreak !== null) {
      return { reason: postVerifyBreak };
    }
  }

  if (submitSig === verifySig && !verifyRes.workSubmittedVerifiedAgent) {
    return { reason: "instruction_not_found" };
  }
  if (submitSig !== null && submitSig !== verifySig && verifyRes.workSubmittedVerifiedAgent) {
    // verify_tx itself bundled a newer submit_work before verifyIxIndex, so any separate
    // explicit submit_tx_signature is stale / from an earlier epoch (VOW-1).
    return { reason: "pda_lifecycle_discontinuous" };
  }

  // 2. Anchor `a.platform` and `a.content_hash` via `create_tx` (`TaskCreated`) and,
  //    when `submit_work` was not bundled inside `verify_tx`, bind `a.agent` & `a.content_id_hash`
  //    strictly to the latest post-TaskReopened `submit_work*` (top-level OR CPI, VOW-1 & VOW-3).
  let explicitSubmitTx: NormalizedSolanaTx | null = null;
  let explicitSubmitIxIndex = -1;
  if (submitSig !== null && submitSig !== verifySig) {
    if (createVerified && resolvedCreateSig === verifySig) {
      return { reason: "pda_lifecycle_discontinuous" };
    }
    const fetchedSubmit = await fetchTxOrPruned(rpc, submitSig, "finalized");
    if (!fetchedSubmit.ok) {
      return { reason: fetchedSubmit.reason, hint: fetchedSubmit.hint };
    }
    const subRes = validateSubmitTransaction(
      a,
      fetchedSubmit.tx,
      null,
      verifySlot,
      globalStatePda,
    );
    if (!subRes.ok) {
      return { reason: subRes.reason };
    }
    explicitSubmitTx = fetchedSubmit.tx;
    explicitSubmitIxIndex = subRes.submitIxIndex;
  }

  if (!createVerified) {
    if (createSig !== null) {
      const fetchedCreate = await fetchTxOrPruned(rpc, createSig, "finalized");
      if (!fetchedCreate.ok) {
        return { reason: fetchedCreate.reason, hint: fetchedCreate.hint };
      }
      const createRes = validateCreateTransaction(
        a,
        fetchedCreate.tx,
        verifySlot,
        globalStatePda,
      );
      if (!createRes.ok) {
        return { reason: createRes.reason };
      }
      // Scan create_tx after createIxIndex (plus inner CPIs at >= createIxIndex) to catch
      // bundled `[create_task, expire_task, create_task]` or `[create_task, finalize_task]`.
      const createTxBreak = scanTxRangeForLifecycleBreak(
        fetchedCreate.tx,
        a,
        expectedTaskId,
        globalStatePda,
        {
          minTopLevel: createRes.createIxIndex,
          maxTopLevelExclusive: fetchedCreate.tx.parsed.instructions.length,
          skipTopLevelIndex: createRes.createIxIndex,
          checkTaskReopened: false,
        },
      );
      if (createTxBreak !== null) {
        return { reason: createTxBreak };
      }
      createSlot = fetchedCreate.tx.slot;
      resolvedCreateSig = createSig;
      resolvedCreateIxIndex = createRes.createIxIndex;
      checks.create_slot = createSlot;
      if (explicitSubmitTx !== null && explicitSubmitTx.slot < createSlot) {
        return { reason: "tx_order_invalid" };
      }

      // Walk (create_tx, verify_tx) backwards: check PDA lifecycle breaks AND bind the
      // unique latest post-TaskReopened submit_work (top-level or CPI).
      const preWalk = await walkPaginatedProgramHistory(
        rpc,
        a,
        verifySig,
        createSig,
        (sig, midTx) => {
          const breakReason = checkProgramTxForLifecycleBreak(
            midTx,
            a,
            expectedTaskId,
            globalStatePda,
            false,
            false,
          );
          if (breakReason !== null) {
            return { action: "fail", reason: breakReason };
          }
          const subDecision = handlePreVerifySubmitOrReopen(
            sig,
            midTx,
            a,
            expectedTaskId,
            globalStatePda,
            createSlot,
            verifySlot,
            submitSig,
            submitState,
          );
          if (!subDecision.ok) {
            return { action: "fail", reason: subDecision.reason };
          }
          return { action: "continue" };
        },
        maxContinuityPages,
      );
      if (!preWalk.ok) {
        return { reason: preWalk.reason, hint: preWalk.hint };
      }

      // Check post-create instructions in create_tx for bundled submit_work / TaskReopened.
      const createSubDecision = handlePreVerifySubmitOrReopen(
        createSig,
        fetchedCreate.tx,
        a,
        expectedTaskId,
        globalStatePda,
        createSlot,
        verifySlot,
        submitSig,
        submitState,
        { minTopLevel: createRes.createIxIndex + 1 },
      );
      if (!createSubDecision.ok) {
        return { reason: createSubDecision.reason };
      }

      if (explicitSubmitTx !== null && !submitState.seenExplicitSubmit) {
        return { reason: "pda_lifecycle_discontinuous" };
      }
      createVerified = true;
    } else {
      // No explicit create_tx_signature: discover the current lifecycle's create_task backwards
      // from verify_tx so an attacker cannot bypass platform/content_hash checks by omitting it.
      const discoverWalk = await walkPaginatedProgramHistory(
        rpc,
        a,
        verifySig,
        undefined,
        (sig, midTx) => {
          if (txHasCreateTaskForAccount(midTx, a.program_id, a.account)) {
            const createRes = validateCreateTransaction(
              a,
              midTx,
              verifySlot,
              globalStatePda,
            );
            if (!createRes.ok) {
              return { action: "fail", reason: createRes.reason };
            }
            const createTxBreak = scanTxRangeForLifecycleBreak(
              midTx,
              a,
              expectedTaskId,
              globalStatePda,
              {
                minTopLevel: createRes.createIxIndex,
                maxTopLevelExclusive: midTx.parsed.instructions.length,
                skipTopLevelIndex: createRes.createIxIndex,
                checkTaskReopened: false,
              },
            );
            if (createTxBreak !== null) {
              return { action: "fail", reason: createTxBreak };
            }
            const createSubDecision = handlePreVerifySubmitOrReopen(
              sig,
              midTx,
              a,
              expectedTaskId,
              globalStatePda,
              midTx.slot,
              verifySlot,
              submitSig,
              submitState,
              { minTopLevel: createRes.createIxIndex + 1 },
            );
            if (!createSubDecision.ok) {
              return { action: "fail", reason: createSubDecision.reason };
            }
            createSlot = midTx.slot;
            resolvedCreateSig = sig;
            resolvedCreateIxIndex = createRes.createIxIndex;
            checks.create_slot = createSlot;
            createVerified = true;
            return { action: "stop" };
          }

          const breakReason = checkProgramTxForLifecycleBreak(
            midTx,
            a,
            expectedTaskId,
            globalStatePda,
            false,
            false,
          );
          if (breakReason !== null) {
            return { action: "fail", reason: breakReason };
          }

          const subDecision = handlePreVerifySubmitOrReopen(
            sig,
            midTx,
            a,
            expectedTaskId,
            globalStatePda,
            null,
            verifySlot,
            submitSig,
            submitState,
          );
          if (!subDecision.ok) {
            return { action: "fail", reason: subDecision.reason };
          }
          return { action: "continue" };
        },
        maxContinuityPages,
      );
      if (!discoverWalk.ok) {
        return { reason: discoverWalk.reason, hint: discoverWalk.hint };
      }
      if (!createVerified || createSlot === null) {
        return { reason: "instruction_not_found" };
      }
      if (explicitSubmitTx !== null) {
        if (explicitSubmitTx.slot < createSlot) {
          return { reason: "tx_order_invalid" };
        }
        if (!submitState.seenExplicitSubmit) {
          return { reason: "pda_lifecycle_discontinuous" };
        }
      }
    }
  }

  if (explicitSubmitTx !== null) {
    if (submitSig === resolvedCreateSig) {
      if (!(resolvedCreateIxIndex < explicitSubmitIxIndex)) {
        return { reason: "tx_order_invalid" };
      }
    } else {
      const submitTxBreak = scanTxRangeForLifecycleBreak(
        explicitSubmitTx,
        a,
        expectedTaskId,
        globalStatePda,
        { checkTaskReopened: false },
      );
      if (submitTxBreak !== null) {
        return { reason: submitTxBreak };
      }
    }
  }

  // 3. Validate `finalize_tx` (finalized) and scan instructions/CPIs before `finalizeIxIndex`.
  const finalizeRes = validateFinalizeTransaction(
    a,
    fetchedFinalize.tx,
    verifySlot,
    verifyRes.taskVerified,
    submitState.workSubmittedVerifiedAgent,
    globalStatePda,
  );
  if (!finalizeRes.ok) {
    return { reason: finalizeRes.reason };
  }
  const finalizeTxBreak = scanTxRangeForLifecycleBreak(
    fetchedFinalize.tx,
    a,
    expectedTaskId,
    globalStatePda,
    {
      minTopLevel: 0,
      maxTopLevelExclusive: finalizeRes.finalizeIxIndex + 1,
      skipTopLevelIndex: finalizeRes.finalizeIxIndex,
      checkTaskReopened: true,
    },
  );
  if (finalizeTxBreak !== null) {
    return { reason: finalizeTxBreak };
  }
  checks.finalize_slot = fetchedFinalize.tx.slot;

  // 4. Paginated, program_id- & write-lock-filtered anti-PDA-reuse continuity check between `verify_tx` and `finalize_tx`.
  const postWalk = await walkPaginatedProgramHistory(
    rpc,
    a,
    finalizeSig,
    verifySig,
    (_sig, midTx) => {
      const breakReason = checkProgramTxForLifecycleBreak(
        midTx,
        a,
        expectedTaskId,
        globalStatePda,
        false,
        true,
      );
      if (breakReason !== null) {
        return { action: "fail", reason: breakReason };
      }
      return { action: "continue" };
    },
    maxContinuityPages,
  );
  if (!postWalk.ok) {
    return { reason: postWalk.reason, hint: postWalk.hint };
  }

  checks.continuity_verified = true;
  return null;
}

/**
 * Format a VOW verdict into a concise, human-readable terminal summary.
 */
export function formatVowVerdictHuman(verdict: Verdict): string {
  const att =
    typeof verdict.attestation === "object" && verdict.attestation !== null
      ? (verdict.attestation as Partial<VowV2Attestation> & { version?: string; state?: string })
      : undefined;
  const lines: string[] = [];
  const status = verdict.valid ? "VALID" : "INVALID";
  const version = att?.version ?? "unknown";
  const mode = verdict.mode ?? "unknown";
  lines.push(`VOW Verdict: ${status} (${version}, mode=${mode})`);
  if (!verdict.valid) {
    lines.push(`  Failure:  ${verdict.failure_reason}`);
    if (verdict.hint) {
      lines.push(`  Hint:     ${verdict.hint}`);
    }
  }
  if (att?.network) lines.push(`  Network:  ${att.network}${att.chain ? ` (${att.chain})` : ""}`);
  if (att?.account) lines.push(`  Account:  ${att.account}`);
  if (att?.task_id) lines.push(`  Task ID:  ${att.task_id}`);
  if (att?.state) lines.push(`  State:    ${att.state}`);
  if (att?.composite_score !== undefined && att?.score_max !== undefined) {
    lines.push(`  Score:    ${att.composite_score} / ${att.score_max}`);
  }
  if (att?.verification_hash) {
    lines.push(`  Digest:   ${att.verification_hash}`);
  }
  if (att?.settlement?.verify_tx_signature) {
    lines.push(`  Verify:   ${att.settlement.verify_tx_signature}`);
  }
  if (att?.settlement?.finalize_tx_signature) {
    lines.push(`  Finalize: ${att.settlement.finalize_tx_signature}`);
  }
  if (verdict.valid && verdict.checks) {
    const badges: string[] = [];
    if (verdict.checks.pda_derived) badges.push("pda");
    if (verdict.checks.cert_digest_verified) badges.push("attestation_cert");
    if (verdict.checks.statement_hash_verified) badges.push("statement_sha256");
    if (verdict.checks.artifact_hash_verified) badges.push("artifact_sha256");
    if (verdict.checks.continuity_verified) badges.push("pda_continuity");
    if (badges.length > 0) {
      lines.push(`  Checks:   ${badges.join(", ")}`);
    }
  }
  lines.push(`  RPC:      ${verdict.rpc_endpoint}`);
  lines.push(`  Checked:  ${verdict.checked_at}`);
  return `${lines.join("\n")}\n`;
}

function nowRfc3339(): string {
  return new Date().toISOString().replace(/\.\d+Z$/, "Z");
}
