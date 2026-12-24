import bs58 from "bs58";
import { Buffer } from "buffer";
import { sha256 } from "js-sha256";
import { SwarmClientError } from "../errors.js";
import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import type { FetchLike } from "../http.js";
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
  decodeTaskVerifiedEvent,
  decodeVerifyTaskInstruction,
  decodeWorkSubmittedEvent,
  parseProgramLogEvents,
  type LifecycleBreakingInstructionKind,
  type TaskVerifiedEvent,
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
const CONTINUITY_MAX_PAGES = 5;
const SHILLBOT_PLATFORM_MAX = 11;
const SHILLBOT_PLATFORM_LEAN_PROOF = 10;
const SHILLBOT_PLATFORM_ONCHAIN_ACTION = 11;

const MAX_VOW_URL_LENGTH = 2048;
const FORBIDDEN_EXACT_HOSTS = new Set([
  "localhost",
  "metadata.google.internal",
  "metadata",
  "instance-data",
]);
const FORBIDDEN_HOST_SUFFIXES = [
  ".internal",
  ".local",
  ".localhost",
  ".run.app",
  ".nip.io",
  ".sslip.io",
  ".xip.io",
] as const;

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
}

function isNonGlobalIpv4(o0: number, o1: number, o2: number, _o3: number): boolean {
  if (o0 === 0) return true; // 0.0.0.0/8
  if (o0 === 10) return true; // 10.0.0.0/8 RFC 1918
  if (o0 === 100 && (o1 & 0xc0) === 64) return true; // 100.64.0.0/10 CGNAT
  if (o0 === 127) return true; // 127.0.0.0/8 loopback
  if (o0 === 169 && o1 === 254) return true; // 169.254.0.0/16 link-local / cloud metadata
  if (o0 === 172 && o1 >= 16 && o1 <= 31) return true; // 172.16.0.0/12 RFC 1918
  if (o0 === 192 && o1 === 0 && (o2 === 0 || o2 === 2)) return true; // 192.0.0.0/24 & 192.0.2.0/24
  if (o0 === 192 && o1 === 88 && o2 === 99) return true; // 192.88.99.0/24 6to4 relay
  if (o0 === 192 && o1 === 168) return true; // 192.168.0.0/16 RFC 1918
  if (o0 === 198 && (o1 === 18 || o1 === 19)) return true; // 198.18.0.0/15 benchmarking
  if (o0 === 198 && o1 === 51 && o2 === 100) return true; // 198.51.100.0/24 TEST-NET-2
  if (o0 === 203 && o1 === 0 && o2 === 113) return true; // 203.0.113.0/24 TEST-NET-3
  if (o0 >= 224) return true; // 224.0.0.0/4 multicast + 240.0.0.0/4 reserved/broadcast
  return false;
}

function parseIpv4Octets(host: string): [number, number, number, number] | null {
  const parts = host.split(".");
  if (parts.length !== 4) return null;
  const octets: number[] = [];
  for (const part of parts) {
    if (!/^\d{1,3}$/.test(part)) return null;
    if (part.length > 1 && part.startsWith("0")) return null;
    const n = Number(part);
    if (!Number.isInteger(n) || n < 0 || n > 255) return null;
    octets.push(n);
  }
  return [octets[0], octets[1], octets[2], octets[3]];
}

function parseIpv6Segments(bracketedHost: string): Uint16Array | null {
  if (!bracketedHost.startsWith("[") || !bracketedHost.endsWith("]")) return null;
  const inner = bracketedHost.slice(1, -1);
  if (!inner || inner.includes("%")) return null;

  const doubleColonParts = inner.split("::");
  if (doubleColonParts.length > 2) return null;

  const expandTokens = (chunk: string): number[] | null => {
    if (!chunk) return [];
    const rawTokens = chunk.split(":");
    const out: number[] = [];
    for (let i = 0; i < rawTokens.length; i++) {
      const tok = rawTokens[i];
      if (tok.includes(".")) {
        if (i !== rawTokens.length - 1) return null;
        const v4 = parseIpv4Octets(tok);
        if (!v4) return null;
        out.push((v4[0] << 8) | v4[1], (v4[2] << 8) | v4[3]);
      } else {
        if (!/^[0-9a-fA-F]{1,4}$/.test(tok)) return null;
        out.push(parseInt(tok, 16));
      }
    }
    return out;
  };

  if (doubleColonParts.length === 1) {
    const segs = expandTokens(doubleColonParts[0]);
    if (!segs || segs.length !== 8) return null;
    return Uint16Array.from(segs);
  }

  const left = expandTokens(doubleColonParts[0]);
  const right = expandTokens(doubleColonParts[1]);
  if (!left || !right || left.length + right.length >= 8) return null;
  const zeroFill = new Array<number>(8 - left.length - right.length).fill(0);
  return Uint16Array.from([...left, ...zeroFill, ...right]);
}

function isNonGlobalIpv6(seg: Uint16Array): boolean {
  const allZeroPrefix6 =
    seg[0] === 0 && seg[1] === 0 && seg[2] === 0 && seg[3] === 0 && seg[4] === 0 && seg[5] === 0;
  // :: (unspecified), ::1 (loopback), and ::a.b.c.d (IPv4-compatible)
  if (allZeroPrefix6) return true;
  // ::ffff:0:0/96 (IPv4-mapped IPv6 literals — rejected outright)
  if (seg[0] === 0 && seg[1] === 0 && seg[2] === 0 && seg[3] === 0 && seg[4] === 0 && seg[5] === 0xffff) {
    return true;
  }
  // ::ffff:0:0:0/96 (IPv4-translated)
  if (seg[0] === 0 && seg[1] === 0 && seg[2] === 0 && seg[3] === 0 && seg[4] === 0xffff && seg[5] === 0) {
    return true;
  }
  // 64:ff9b::/96 & 64:ff9b:1::/48 (NAT64)
  if (seg[0] === 0x0064 && seg[1] === 0xff9b) return true;
  // 2002::/16 (6to4)
  if (seg[0] === 0x2002) return true;
  // 2001:0000::/23 (Teredo / IETF protocol) & 2001:db8::/32 (documentation)
  if (seg[0] === 0x2001 && (seg[1] < 0x0200 || seg[1] === 0x0db8)) return true;
  // fc00::/7 (Unique Local)
  if ((seg[0] & 0xfe00) === 0xfc00) return true;
  // fe80::/10 (Link-Local) & fec0::/10 (Site-Local)
  if ((seg[0] & 0xffc0) === 0xfe80 || (seg[0] & 0xffc0) === 0xfec0) return true;
  // ff00::/8 (Multicast)
  if ((seg[0] & 0xff00) === 0xff00) return true;
  return false;
}

/**
 * Validate a VOW attestation URL against SSRF, scheme downgrade, trailing-dot FQDN
 * bypasses, internal/metadata suffixes, and private/loopback/link-local IP literals.
 */
export function validateVowUrl(
  rawUrl: string,
  opts?: { allowLocalhostHttp?: boolean; operation?: string },
): URL {
  const operation = opts?.operation ?? "tasks.verifyVow";
  const trimmed = rawUrl.trim();
  if (!trimmed || trimmed.length > MAX_VOW_URL_LENGTH) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "VOW URL is empty or exceeds maximum length (2048 chars)",
    });
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch (cause) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Invalid VOW URL: ${trimmed}`,
      cause,
    });
  }

  if (parsed.username || parsed.password) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "VOW URL must not include embedded credentials",
    });
  }

  const host = parsed.hostname.toLowerCase();
  if (!host || host.endsWith(".")) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `VOW URL hostname "${parsed.hostname}" is forbidden (trailing-dot FQDNs are rejected)`,
    });
  }

  const isLoopbackHost = host === "127.0.0.1" || host === "localhost" || host === "[::1]";
  if (parsed.protocol === "http:") {
    if (opts?.allowLocalhostHttp === true && isLoopbackHost) {
      return parsed;
    }
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "VOW URL must use https: (http: is only allowed on loopback with allowLocalhostHttp: true)",
    });
  }

  if (parsed.protocol !== "https:") {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Unsupported VOW URL scheme "${parsed.protocol}" (expected https:)`,
    });
  }

  if (parsed.port !== "" && parsed.port !== "443") {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Non-standard HTTPS port "${parsed.port}" is forbidden for VOW URLs`,
    });
  }

  if (
    FORBIDDEN_EXACT_HOSTS.has(host) ||
    FORBIDDEN_HOST_SUFFIXES.some((suffix) => host.endsWith(suffix))
  ) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Forbidden internal or metadata hostname "${host}" in VOW URL`,
    });
  }

  if (host.startsWith("[")) {
    const ipv6 = parseIpv6Segments(host);
    if (!ipv6 || isNonGlobalIpv6(ipv6)) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Forbidden non-global or malformed IPv6 literal "${host}" in VOW URL`,
      });
    }
    return parsed;
  }

  const ipv4 = parseIpv4Octets(host);
  if (ipv4) {
    if (isNonGlobalIpv4(ipv4[0], ipv4[1], ipv4[2], ipv4[3])) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Forbidden private, loopback, or link-local IPv4 literal "${host}" in VOW URL`,
      });
    }
    return parsed;
  }

  if (/^[\d.]+$/.test(host) || !host.includes(".")) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Invalid or single-label hostname "${host}" in VOW URL`,
    });
  }

  return parsed;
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

  const rawFetch = opts?.fetch ?? globalThis.fetch;
  if (!rawFetch) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "A fetch implementation is required to retrieve VOW URLs",
    });
  }
  const fetchImpl: FetchLike = opts?.fetch
    ? (input, init) => opts.fetch!(input, init)
    : rawFetch.bind(globalThis);

  let resp: Response;
  try {
    resp = await fetchImpl(validatedUrl.toString(), {
      method: "GET",
      redirect: "error",
      headers: { Accept: "application/json" },
    });
  } catch (cause) {
    if (cause instanceof SwarmClientError) throw cause;
    throw new SwarmClientError({
      code: "NETWORK_ERROR",
      operation,
      message: `Failed to fetch VOW attestation (redirects are forbidden): ${
        cause instanceof Error ? cause.message : String(cause)
      }`,
      cause,
    });
  }

  if (
    (resp.status >= 300 && resp.status < 400) ||
    resp.type === "opaqueredirect" ||
    resp.redirected === true
  ) {
    await resp.body?.cancel?.().catch(() => undefined);
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      status: resp.status,
      message: "HTTP redirects are forbidden when fetching VOW attestations",
    });
  }

  if (!resp.ok) {
    await resp.body?.cancel?.().catch(() => undefined);
    throw new SwarmClientError({
      code: "HTTP_ERROR",
      operation,
      status: resp.status,
      message: `Failed to fetch VOW attestation: HTTP ${resp.status}`,
    });
  }

  const contentLengthHeader = resp.headers?.get?.("content-length") ?? null;
  if (contentLengthHeader !== null && contentLengthHeader.trim() !== "") {
    const declaredLength = Number(contentLengthHeader.trim());
    if (!Number.isFinite(declaredLength) || declaredLength < 0) {
      await resp.body?.cancel?.().catch(() => undefined);
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `Malformed Content-Length header on VOW response: ${contentLengthHeader}`,
      });
    }
    if (declaredLength > maxBytes) {
      await resp.body?.cancel?.().catch(() => undefined);
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `VOW attestation Content-Length (${declaredLength} bytes) exceeds maxBytes (${maxBytes})`,
      });
    }
  }

  let utf8Text: string;
  if (resp.body && typeof resp.body.getReader === "function") {
    const reader = resp.body.getReader();
    const chunks: Uint8Array[] = [];
    let totalBytes = 0;
    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        if (value) {
          totalBytes += value.byteLength;
          if (totalBytes > maxBytes) {
            await reader.cancel().catch(() => undefined);
            throw new SwarmClientError({
              code: "INVALID_RESPONSE",
              operation,
              message: `VOW attestation response body exceeded maxBytes (${maxBytes} bytes)`,
            });
          }
          chunks.push(value);
        }
      }
    } finally {
      reader.releaseLock?.();
    }
    const combined = new Uint8Array(totalBytes);
    let offset = 0;
    for (const chunk of chunks) {
      combined.set(chunk, offset);
      offset += chunk.byteLength;
    }
    try {
      utf8Text = new TextDecoder("utf-8", { fatal: true }).decode(combined);
    } catch (cause) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: "VOW attestation response is not valid UTF-8",
        cause,
      });
    }
  } else {
    utf8Text = await resp.text();
    const encodedLen = new TextEncoder().encode(utf8Text).byteLength;
    if (encodedLen > maxBytes) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `VOW attestation response body exceeded maxBytes (${maxBytes} bytes)`,
      });
    }
  }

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

  // Enforce Shillbot's on-chain platform <-> verification_kind invariant offline
  // (mirrors crates/shillbot-core::validate_platform_and_kind).
  if (
    protocol.programId === SHILLBOT_VOW_PROGRAM_ID ||
    a.program_id === SHILLBOT_VOW_PROGRAM_ID
  ) {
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
  const txFail = await verifyV2FinalizedTxAnchored(a, rpc, globalStatePda, checks);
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
  if (typeof maybeGetGenesisHash === "function") {
    const genesisHash = await maybeGetGenesisHash.call(rpc);
    if (
      typeof genesisHash !== "string" ||
      !allowedGenesisHashes.includes(genesisHash)
    ) {
      return "network_mismatch";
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

  const resolved = protocol.resolveState(decoded.state, a.account_kind);
  if (resolved === null || resolved !== a.state) {
    return { reason: "field_mismatch:state" };
  }

  const valid = protocol.validStates(a.account_kind);
  if (!valid.includes(a.state)) {
    return { reason: "state_invalid" };
  }

  // Optional verify_tx_signature cross-check when present and RPC exposes getTransaction.
  if (
    a.settlement.verify_tx_signature &&
    typeof rpc.getTransaction === "function"
  ) {
    const fetched = await fetchTxOrPruned(
      rpc,
      a.settlement.verify_tx_signature,
      "confirmed",
    );
    if (!fetched.ok) {
      return { reason: fetched.reason, hint: fetched.hint };
    }
    const verifyRes = validateVerifyTransaction(a, fetched.tx, globalStatePda);
    if (!verifyRes.ok) {
      return { reason: verifyRes.reason };
    }
    checks.verify_slot = fetched.tx.slot;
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
    }
  | { ok: false; reason: FailureReason } {
  const expectedIxKind =
    a.verification_kind === 1 ? "verify_task_attested" : "verify_task";

  let matchedIx: ParsedWireSolanaTx["instructions"][number] | null = null;
  let matchedIxIndex = -1;
  let decodedIx: ReturnType<typeof decodeVerifyTaskInstruction> = null;

  for (let ixIdx = 0; ixIdx < tx.parsed.instructions.length; ixIdx++) {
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
  const logRes = parseProgramLogEvents(tx.meta?.logMessages, a.program_id);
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

  // M2 single-tx bundle check: require a top-level submit_work / submit_work_session
  // instruction targeting a.account & globalStatePda with valid signer at subIxIdx < matchedIxIndex,
  // and bind WorkSubmitted strictly to ev.topLevelIndex === subIxIdx.
  let workSubmittedVerifiedAgent = false;
  let subIxIdx = -1;
  for (let i = matchedIxIndex - 1; i >= 0; i--) {
    const ix = tx.parsed.instructions[i];
    if (ix.program_id !== a.program_id) continue;
    const subDec = decodeSubmitWorkInstruction(ix.data);
    if (!subDec) continue;
    const minAccounts = subDec.kind === "submit_work_session" ? 5 : 4;
    if (ix.accounts.length < minAccounts) continue;
    if (ix.accounts[0] !== a.account || ix.accounts[1] !== globalStatePda) continue;
    const signerPos = subDec.kind === "submit_work_session" ? 4 : 3;
    const signerKeyIdx = ix.accountKeyIndexes[signerPos];
    if (
      signerKeyIdx === undefined ||
      signerKeyIdx >= tx.parsed.header.numRequiredSignatures
    ) {
      continue;
    }
    subIxIdx = i;
    break;
  }

  if (subIxIdx >= 0) {
    const submitDepth1Events = logRes.events.filter(
      (ev) =>
        ev.depth === 1 &&
        ev.programId === a.program_id &&
        ev.topLevelIndex === subIxIdx,
    );
    const workSubmittedEvents = submitDepth1Events
      .map((ev) => decodeWorkSubmittedEvent(ev.data))
      .filter(
        (ev): ev is NonNullable<ReturnType<typeof decodeWorkSubmittedEvent>> =>
          ev !== null,
      );
    if (workSubmittedEvents.length === 0) {
      return { ok: false, reason: "event_not_found" };
    }
    const ws =
      workSubmittedEvents.find((ev) => ev.task_id === expectedTaskId) ??
      workSubmittedEvents[0];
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
    workSubmittedVerifiedAgent = true;
  }

  return { ok: true, taskVerified, workSubmittedVerifiedAgent };
}

function validateFinalizeTransaction(
  a: VowV2Attestation,
  tx: NormalizedSolanaTx,
  verifySlot: number,
  taskVerified: TaskVerifiedEvent,
  workSubmittedVerifiedAgent: boolean,
  globalStatePda: string,
): { ok: true } | { ok: false; reason: FailureReason } {
  if (!(verifySlot < tx.slot)) {
    return { ok: false, reason: "tx_order_invalid" };
  }

  const logRes = parseProgramLogEvents(tx.meta?.logMessages, a.program_id);
  if (!logRes.ok) {
    return { ok: false, reason: "logs_truncated" };
  }
  const expectedTaskId = BigInt(a.task_id);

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

  return { ok: true };
}

function txInvokesProgram(tx: NormalizedSolanaTx, programId: string): boolean {
  return (
    tx.parsed.instructions.some((ix) => ix.program_id === programId) ||
    tx.parsed.resolvedAccountKeys.includes(programId)
  );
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

function txHasSubmitWorkForAccount(
  tx: NormalizedSolanaTx,
  programId: string,
  account: string,
): boolean {
  return tx.parsed.instructions.some(
    (ix) =>
      ix.program_id === programId &&
      ix.accounts.length >= 4 &&
      ix.accounts[0] === account &&
      decodeSubmitWorkInstruction(ix.data) !== null,
  );
}

function validateCreateTransaction(
  a: VowV2Attestation,
  tx: NormalizedSolanaTx,
  verifySlot: number,
  globalStatePda: string,
): { ok: true } | { ok: false; reason: FailureReason } {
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

  const logRes = parseProgramLogEvents(tx.meta?.logMessages, a.program_id);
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

  return { ok: true };
}

function validateSubmitTransaction(
  a: VowV2Attestation,
  tx: NormalizedSolanaTx,
  minSlot: number | null,
  maxSlot: number,
  globalStatePda: string,
): { ok: true } | { ok: false; reason: FailureReason } {
  if (tx.slot > maxSlot || (minSlot !== null && tx.slot < minSlot)) {
    return { ok: false, reason: "tx_order_invalid" };
  }

  let matchedIx: ParsedWireSolanaTx["instructions"][number] | null = null;
  let matchedIxIndex = -1;
  let decodedIx: ReturnType<typeof decodeSubmitWorkInstruction> = null;
  for (let ixIdx = 0; ixIdx < tx.parsed.instructions.length; ixIdx++) {
    const ix = tx.parsed.instructions[ixIdx];
    if (ix.program_id !== a.program_id) continue;
    const dec = decodeSubmitWorkInstruction(ix.data);
    if (!dec) continue;
    const minAccounts = dec.kind === "submit_work_session" ? 5 : 4;
    if (ix.accounts.length >= minAccounts && ix.accounts[0] === a.account) {
      matchedIx = ix;
      matchedIxIndex = ixIdx;
      decodedIx = dec;
      break;
    }
  }
  if (!matchedIx || !decodedIx || matchedIxIndex < 0) {
    return { ok: false, reason: "instruction_not_found" };
  }
  if (matchedIx.accounts[1] !== globalStatePda) {
    return { ok: false, reason: "instruction_not_found" };
  }
  const signerPos = decodedIx.kind === "submit_work_session" ? 4 : 3;
  const signerKeyIdx = matchedIx.accountKeyIndexes[signerPos];
  if (
    signerKeyIdx === undefined ||
    signerKeyIdx >= tx.parsed.header.numRequiredSignatures
  ) {
    return { ok: false, reason: "instruction_not_found" };
  }

  const logRes = parseProgramLogEvents(tx.meta?.logMessages, a.program_id);
  if (!logRes.ok) {
    return { ok: false, reason: "logs_truncated" };
  }
  const expectedTaskId = BigInt(a.task_id);
  const depth1Events = logRes.events.filter(
    (ev) =>
      ev.depth === 1 &&
      ev.programId === a.program_id &&
      ev.topLevelIndex === matchedIxIndex,
  );
  const wsEvents = depth1Events
    .map((ev) => decodeWorkSubmittedEvent(ev.data))
    .filter(
      (ev): ev is NonNullable<ReturnType<typeof decodeWorkSubmittedEvent>> =>
        ev !== null,
    );
  if (wsEvents.length === 0) {
    return { ok: false, reason: "event_not_found" };
  }
  const ws = wsEvents.find((ev) => ev.task_id === expectedTaskId) ?? wsEvents[0];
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

function checkProgramTxForLifecycleBreak(
  tx: NormalizedSolanaTx,
  a: VowV2Attestation,
  expectedTaskId: bigint,
  globalStatePda: string,
  ignoreCreateTask = false,
): FailureReason | null {
  const breakingTopLevelIndexes = new Set<number>();

  for (let ixIdx = 0; ixIdx < tx.parsed.instructions.length; ixIdx++) {
    const ix = tx.parsed.instructions[ixIdx];
    if (ix.program_id !== a.program_id) continue;
    const breaking = classifyLifecycleBreakingInstruction(ix.data);
    if (breaking === null) continue;
    if (ignoreCreateTask && breaking === "create_task") continue;
    if (instructionTargetsTaskPda(breaking, ix, a.account, globalStatePda)) {
      breakingTopLevelIndexes.add(ixIdx);
    }
  }

  if (tx.innerInstructionsByTopLevel !== null) {
    for (const [topLevelIdx, innerIxs] of tx.innerInstructionsByTopLevel.entries()) {
      for (const innerIx of innerIxs) {
        if (innerIx.program_id !== a.program_id) continue;
        const breaking = classifyLifecycleBreakingInstruction(innerIx.data);
        if (breaking === null) continue;
        if (ignoreCreateTask && breaking === "create_task") continue;
        if (instructionTargetsTaskPda(breaking, innerIx, a.account, globalStatePda)) {
          breakingTopLevelIndexes.add(topLevelIdx);
        }
      }
    }
  }

  if (breakingTopLevelIndexes.size > 0) {
    return "pda_lifecycle_discontinuous";
  }

  const midLogs = parseProgramLogEvents(tx.meta?.logMessages, a.program_id);
  if (!midLogs.ok) {
    return "logs_truncated";
  }

  const hasInnerInstructions = tx.innerInstructionsByTopLevel !== null;
  for (const ev of midLogs.events) {
    if (ev.programId !== a.program_id) continue;

    const tc = decodeTaskCreatedEvent(ev.data);
    const tf = tc ? null : decodeTaskFinalizedEvent(ev.data);
    const rc = tc || tf ? null : decodeChallengeResolvedEvent(ev.data);
    const rcd = tc || tf || rc ? null : decodeChallengeDefaultResolvedEvent(ev.data);
    const te = tc || tf || rc || rcd ? null : decodeTaskExpiredEvent(ev.data);
    const er = tc || tf || rc || rcd || te ? null : decodeEmergencyReturnEvent(ev.data);

    const isBreakingTaskCreated =
      !ignoreCreateTask &&
      tc !== null &&
      tc.task_id === expectedTaskId &&
      tc.client === a.client;

    const isOtherBreakingEvent =
      (tf !== null && tf.task_id === expectedTaskId) ||
      (rc !== null && rc.task_id === expectedTaskId) ||
      (rcd !== null && rcd.task_id === expectedTaskId) ||
      (te !== null && te.task_id === expectedTaskId) ||
      (er !== null && er.task_ids.includes(expectedTaskId));

    if (!isBreakingTaskCreated && !isOtherBreakingEvent) {
      continue;
    }

    if (ev.depth === 1) {
      if (breakingTopLevelIndexes.has(ev.topLevelIndex) || isBreakingTaskCreated) {
        return "pda_lifecycle_discontinuous";
      }
    } else if (hasInnerInstructions) {
      if (breakingTopLevelIndexes.has(ev.topLevelIndex) || isBreakingTaskCreated) {
        return "pda_lifecycle_discontinuous";
      }
    } else {
      // Legacy fixture / stripped RPC without meta.innerInstructions: fail closed
      // on non-TaskCreated breaking CPI events matching expectedTaskId, and on
      // TaskCreated matching expectedTaskId && client === a.client.
      return "pda_lifecycle_discontinuous";
    }
  }
  return null;
}

/**
 * Paginated, `program_id`-filtered history walker (P1-02): walks up to
 * `CONTINUITY_MAX_PAGES` pages × `CONTINUITY_PAGE_SIZE` signatures (500 raw
 * signatures) from `beforeSig` down to `untilSig` (or until `onProgramTx`
 * signals `"stop"`), skipping failed txs and pure third-party transactions
 * (e.g. Memo spam) that do not invoke `a.program_id`.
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
): Promise<{ ok: true; stoppedEarly: boolean } | { ok: false; reason: FailureReason; hint?: string }> {
  let cursorBefore: string | undefined = beforeSig;
  const seenSigs = new Set<string>([beforeSig]);
  let exhausted = false;

  for (let page = 0; page < CONTINUITY_MAX_PAGES; page++) {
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

      const midTxRes = await fetchTxOrPruned(rpc, sigInfo.signature, "finalized");
      if (!midTxRes.ok) {
        if (midTxRes.reason === "rpc_history_pruned") {
          return { ok: false, reason: midTxRes.reason, hint: midTxRes.hint };
        }
        return { ok: false, reason: "pda_lifecycle_discontinuous" };
      }

      // Filter strictly for transactions that invoke a.program_id (immune to Memo/SOL transfer spam).
      if (!txInvokesProgram(midTxRes.tx, a.program_id)) {
        continue;
      }

      const decision = onProgramTx(sigInfo.signature, midTxRes.tx);
      if (decision.action === "fail") {
        return { ok: false, reason: decision.reason, hint: decision.hint };
      }
      if (decision.action === "stop") {
        return { ok: true, stoppedEarly: true };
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

  let workSubmittedVerifiedAgent = verifyRes.workSubmittedVerifiedAgent;
  let createVerified = false;
  let createSlot: number | null = null;

  // Support single-tx create+verify edge case if present.
  if (txHasCreateTaskForAccount(fetchedVerify.tx, a.program_id, a.account)) {
    const cr = validateCreateTransaction(a, fetchedVerify.tx, verifySlot, globalStatePda);
    if (!cr.ok) {
      return { reason: cr.reason };
    }
    createVerified = true;
    createSlot = verifySlot;
    checks.create_slot = verifySlot;
  }

  // 2. Anchor `a.platform` and `a.content_hash` via `create_tx` (`TaskCreated`) and,
  //    when `submit_work` was not bundled inside `verify_tx`, bind `a.agent` via
  //    `submit_tx` (`WorkSubmitted`) — closing P1-02 gaps (a) & (b).
  let explicitSubmitTx: NormalizedSolanaTx | null = null;
  if (submitSig !== null && submitSig !== verifySig) {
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
    workSubmittedVerifiedAgent = true;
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
      createSlot = fetchedCreate.tx.slot;
      checks.create_slot = createSlot;
      if (explicitSubmitTx !== null && explicitSubmitTx.slot < createSlot) {
        return { reason: "tx_order_invalid" };
      }

      // Check lifecycle continuity in (create_tx, verify_tx) and also bind the most recent
      // WorkSubmitted when submit_work was not bundled in verify_tx.
      let seenExplicitSubmit = submitSig === null || submitSig === verifySig || submitSig === createSig;
      let checkedLatestSubmit = verifyRes.workSubmittedVerifiedAgent;
      const preWalk = await walkPaginatedProgramHistory(
        rpc,
        a,
        verifySig,
        createSig,
        (sig, midTx) => {
          const breakReason = checkProgramTxForLifecycleBreak(midTx, a, expectedTaskId, globalStatePda, false);
          if (breakReason !== null) {
            return { action: "fail", reason: breakReason };
          }
          if (submitSig !== null && sig === submitSig) {
            seenExplicitSubmit = true;
            checkedLatestSubmit = true;
          } else if (
            !checkedLatestSubmit &&
            txHasSubmitWorkForAccount(midTx, a.program_id, a.account)
          ) {
            const subRes = validateSubmitTransaction(
              a,
              midTx,
              createSlot,
              verifySlot,
              globalStatePda,
            );
            if (!subRes.ok) {
              return { action: "fail", reason: subRes.reason };
            }
            workSubmittedVerifiedAgent = true;
            checkedLatestSubmit = true;
          }
          return { action: "continue" };
        },
      );
      if (!preWalk.ok) {
        return { reason: preWalk.reason, hint: preWalk.hint };
      }
      if (
        explicitSubmitTx !== null &&
        !seenExplicitSubmit &&
        (explicitSubmitTx.slot === createSlot || explicitSubmitTx.slot === verifySlot)
      ) {
        return { reason: "pda_lifecycle_discontinuous" };
      }
      createVerified = true;
    } else {
      // No explicit create_tx_signature: discover the current lifecycle's create_task backwards
      // from verify_tx so an attacker cannot bypass platform/content_hash checks by omitting it.
      let seenExplicitSubmit = submitSig === null || submitSig === verifySig;
      let checkedLatestSubmit = verifyRes.workSubmittedVerifiedAgent;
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
            createSlot = midTx.slot;
            checks.create_slot = createSlot;
            createVerified = true;
            return { action: "stop" };
          }

          const breakReason = checkProgramTxForLifecycleBreak(midTx, a, expectedTaskId, globalStatePda, false);
          if (breakReason !== null) {
            return { action: "fail", reason: breakReason };
          }

          if (submitSig !== null && sig === submitSig) {
            seenExplicitSubmit = true;
            checkedLatestSubmit = true;
          } else if (
            !checkedLatestSubmit &&
            txHasSubmitWorkForAccount(midTx, a.program_id, a.account)
          ) {
            const subRes = validateSubmitTransaction(
              a,
              midTx,
              null,
              verifySlot,
              globalStatePda,
            );
            if (!subRes.ok) {
              return { action: "fail", reason: subRes.reason };
            }
            workSubmittedVerifiedAgent = true;
            checkedLatestSubmit = true;
          }
          return { action: "continue" };
        },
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
        if (
          !seenExplicitSubmit &&
          (explicitSubmitTx.slot === createSlot || explicitSubmitTx.slot === verifySlot)
        ) {
          return { reason: "pda_lifecycle_discontinuous" };
        }
      }
    }
  }

  // 3. Validate `finalize_tx` (finalized).
  const finalizeRes = validateFinalizeTransaction(
    a,
    fetchedFinalize.tx,
    verifySlot,
    verifyRes.taskVerified,
    workSubmittedVerifiedAgent,
    globalStatePda,
  );
  if (!finalizeRes.ok) {
    return { reason: finalizeRes.reason };
  }
  checks.finalize_slot = fetchedFinalize.tx.slot;

  // 4. Paginated, program_id-filtered anti-PDA-reuse continuity check between `verify_tx` and `finalize_tx`.
  const postWalk = await walkPaginatedProgramHistory(
    rpc,
    a,
    finalizeSig,
    verifySig,
    (_sig, midTx) => {
      const breakReason = checkProgramTxForLifecycleBreak(midTx, a, expectedTaskId, globalStatePda, false);
      if (breakReason !== null) {
        return { action: "fail", reason: breakReason };
      }
      return { action: "continue" };
    },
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
