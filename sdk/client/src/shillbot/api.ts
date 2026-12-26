import { Buffer } from "buffer";
import {
  DEFAULT_MAX_ERROR_RESPONSE_BYTES,
  HttpClient,
  readBoundedText,
  resolveFetchImpl,
  safeFetch,
  type FetchLike,
  type HttpClientOptions,
} from "../http.js";
import { SwarmClientError, errorMessage } from "../errors.js";
import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import {
  COMPUTE_BUDGET_PROGRAM_ID_STR,
  EXTENSION_CREDIT_PROGRAM_ID_STR,
  SECP256K1_PROGRAM_ID_STR,
  type Action,
  type ExpireTaskState,
  type PreparedTransactionExpectation,
  type TransactionInspection,
  type TransactionIntent,
} from "./types.js";

export {
  SwarmClientError,
  type SwarmClientErrorCode,
  type SwarmClientErrorOptions,
} from "../errors.js";

export type {
  Action,
  ExpireTaskState,
  PreparedTransactionExpectation,
  TransactionInspection,
  TransactionIntent,
} from "./types.js";

export {
  X402_EIP3009_DOMAIN_DEFAULTS,
  X402_NETWORK_BASE_MAINNET,
  X402_NETWORK_BASE_SEPOLIA,
  X402_NETWORK_SOLANA_DEVNET,
  X402_NETWORK_SOLANA_MAINNET,
  X402_USDC_ASSETS,
  decodeX402PaymentSignature,
  encodeX402PaymentSignature,
  getRequirementAmountMicroUsdc,
  isX402EvmNetwork,
  isX402SolanaNetwork,
  normalizeX402Network,
  parsePaymentRequiredHeader,
  parseUsdcToMicroUsdc,
  selectX402Requirement,
  type SelectX402RequirementOptions,
  type X402CanonicalNetwork,
  type X402EvmAuthorization,
  type X402PaymentPayload,
  type X402PaymentRequired,
  type X402PaymentRequirement,
  type X402PaymentRequirementExtra,
  type X402Resource,
} from "../x402/parse.js";

export interface PreparedTransactionResponse {
  message?: string;
  task_id?: string;
  transaction?: string;
  task_pda?: string;
  transaction_intent?: TransactionIntent;
  evm_call?: unknown;
  payout_to?: string;
  advance_backer?: string;
  attempt_id?: string;
  open_competition?: boolean;
  status?: string;
  onboarded_advance_tx?: string | null;
  required_payout_to?: string | null;
  co_signed_transaction?: string | null;
}

export type SubmitTaskResponse = PreparedTransactionResponse;

export type BuildVerifyResponse = PreparedTransactionResponse;

export interface VerificationDataResponse {
  task_id?: string;
  task_pda: string;
  composite_score: number;
  verification_hash: string;
  global_state?: string;
  switchboard_feed: string;
  required_payout_to?: string | null;
  advance_backer?: string | null;
  verification_kind?: number;
  co_signed_transaction?: string | null;
  evm_verify_call?: unknown;
  attempt_id?: string;
  onboarded_advance_tx?: string | null;
}

export interface BuildVerifyOptions {
  payer?: string;
  mcpBaseUrl?: string;
  network?: "mainnet" | "devnet";
  attemptId?: string;
}

export interface ConfirmTransactionRequest {
  tx_signature: string;
  action: Action;
  task_pda?: string;
}

export interface RejectTaskRequest {
  reason: string;
}

export interface RejectTaskResponse {
  task_id: string;
  recorded: boolean;
  reason: string;
  rejected_at: string;
}

export interface LeanEnvironmentInfo {
  lean_policy: number;
  lean_toolchain: string;
  mode: string;
  mathlib_rev?: string | null;
  zeta23_rev?: string | null;
  swarm_proofs_rev?: string | null;
  aeneas_rev?: string | null;
  charon_rev?: string | null;
  verity_rev?: string | null;
  solc_version?: string | null;
  kernel_checkers?: string[] | null;
  environment_id?: string | null;
  import_allowlist: string[];
  allows_disproof: boolean;
  disproof_embargo_hours?: number | null;
  max_proof_lines?: number | null;
  max_proof_bytes?: number | null;
  max_line_width?: number | null;
}

export interface TaskAttemptSummary {
  attempt_id: string;
  task_id?: string;
  agent?: string;
  status: string;
  score?: number | null;
  check_detail?: string | null;
  content_id?: string | null;
  artifact_hash?: string | null;
  lean_verdict?: string | null;
  is_disproof?: boolean | null;
  submitted_at_unix?: number | null;
  verified_at?: string | null;
  updated_at?: string | null;
  verification_job_id?: string | null;
  verification_job_backend?: string | null;
}

export interface TaskResponse {
  task_id: string;
  campaign_id?: string;
  campaign_topic?: string;
  state: string;
  platform?: number;
  estimated_payment_lamports?: number;
  quality_threshold?: number;
  created_at?: string;
  submitted_at?: string | null;
  claimed_at?: string | null;
  approved_at?: string | null;
  agent?: string | null;
  client?: string | null;
  task_pda?: string | null;
  content_id?: string | null;
  composite_score?: number | null;
  payment_amount?: number | null;
  requires_approval?: boolean;
  chain?: string;
  statement_lean?: string | null;
  lean_policy?: number | null;
  lean_environment?: LeanEnvironmentInfo | null;
  embargo_hours?: number | null;
  disproof_embargo_hours?: number | null;
  embargo_until?: string | null;
  is_embargoed?: boolean;
  lean_verdict?: string | null;
  is_disproof?: boolean | null;
  create_tx_signature?: string | null;
  verify_tx_signature?: string | null;
  finalize_tx_signature?: string | null;
  check_detail?: string | null;
  competing_attempts_count?: number | null;
  my_latest_attempt?: TaskAttemptSummary | null;
  brief?: unknown;
  [key: string]: unknown;
}

export interface LeanDiagnostic {
  file: string;
  line: number;
  column: number;
  severity: "error" | "warning" | "info" | string;
  message: string;
}

export interface ProofMetrics {
  code_lines: number;
  total_lines: number;
  code_bytes: number;
  raw_bytes: number;
  max_line_width: number;
}

export interface ProofLimits {
  max_proof_lines?: number | null;
  max_proof_bytes?: number | null;
  max_line_width?: number | null;
}

export interface PreflightTaskRequest {
  proof_lean?: string;
  compile?: boolean;
  content_id?: string;
  agent_wallet?: string;
}

export interface PreflightTaskResponse {
  ok: boolean;
  task_id: string;
  lean_policy?: number;
  detail: string;
  status?: string | null;
  compiled?: boolean;
  verdict?: string | null;
  lean_verdict?: string | null;
  is_disproof?: boolean | null;
  axioms?: string[] | null;
  diagnostics?: LeanDiagnostic[] | null;
  metrics?: ProofMetrics | null;
  limits?: ProofLimits | null;
  lean_environment?: LeanEnvironmentInfo | null;
}

/** Byte threshold (256 KiB) above which CLI `--proof-file` automatically uses GCS signed upload. */
export const LEAN_INLINE_PROOF_MAX_BYTES = 256 * 1024;

export type LeanUploadArtifactKind =
  | "source"
  | "lake-project"
  | "export-ndjson-zst"
  | "source-archive-zst";

export type LeanSubmitArtifactKind =
  | "source"
  | "lake-project"
  | "export-ndjson-zst";

const VALID_LEAN_UPLOAD_ARTIFACT_KINDS = new Set<LeanUploadArtifactKind>([
  "source",
  "lake-project",
  "export-ndjson-zst",
  "source-archive-zst",
]);

export interface CreateLeanUploadSessionRequest {
  artifact_kind: LeanUploadArtifactKind;
  content_length: number;
  sha256: string;
  content_type?: string;
}

export interface LeanUploadSessionResponse {
  upload_id: string;
  upload_url: string;
  gcs_uri: string;
  method: string;
  headers: Record<string, string>;
  expires_at: string;
  max_bytes: number;
  /** True when server deduplicated an identical finalized upload (no PUT needed). */
  already_uploaded?: boolean;
}

export type LeanArtifactBody =
  | Uint8Array
  | ArrayBuffer
  | Blob
  | ReadableStream<Uint8Array>
  | string;

/** Default GCS resumable upload chunk size (64 MiB — exact multiple of GCS's 256 KiB granularity). */
export const DEFAULT_RESUMABLE_UPLOAD_CHUNK_BYTES = 64 * 1024 * 1024;
/** Default maximum retry attempts for transient chunked upload failures. */
export const DEFAULT_RESUMABLE_UPLOAD_MAX_RETRIES = 5;
/** Default base backoff delay in milliseconds (`1s, 2s, 4s, 8s, 16s`). */
export const DEFAULT_RESUMABLE_UPLOAD_BASE_DELAY_MS = 1_000;

export type ReadArtifactChunk = (offset: number, length: number) => Promise<Uint8Array>;

export interface UploadLeanArtifactOptions {
  fetch?: FetchLike;
  signal?: AbortSignal;
}

export interface UploadLeanArtifactChunkedOptions extends UploadLeanArtifactOptions {
  /** Chunk size in bytes (default: 64 MiB). */
  chunkBytes?: number;
  /** Maximum consecutive retry attempts on transient network / 408 / 429 / 5xx errors (default: 5). */
  maxRetries?: number;
  /** Base exponential backoff delay in ms (default: 1000ms -> 1s, 2s, 4s, 8s, 16s). */
  baseDelayMs?: number;
  /** Optional custom sleep function for testing retry backoff without wall-clock delays. */
  sleep?: (ms: number, signal?: AbortSignal) => Promise<void>;
  /** Optional progress callback invoked after each committed chunk and on finalization. */
  onProgress?: (uploadedBytes: number, totalBytes: number) => void;
}

export interface UploadLeanArtifactResult {
  upload_id: string;
  gcs_uri: string;
  status: number;
  etag?: string;
}

export interface SubmitTaskRequest {
  content_id?: string;
  proof_lean?: string;
  upload_id?: string;
  artifact_kind?: LeanSubmitArtifactKind;
  source_upload_id?: string;
  agent_harness?: string;
  model_family?: string;
  [key: string]: unknown;
}

export type SubmitOpenCompetitionAttemptRequest = SubmitTaskRequest;

function getKnownBodyByteLength(body: LeanArtifactBody): number | undefined {
  if (typeof body === "string") {
    return new TextEncoder().encode(body).byteLength;
  }
  if (body instanceof Uint8Array) {
    return body.byteLength;
  }
  if (body instanceof ArrayBuffer) {
    return body.byteLength;
  }
  if (typeof Blob !== "undefined" && body instanceof Blob) {
    return body.size;
  }
  return undefined;
}

function isReadableStreamBody(body: LeanArtifactBody): body is ReadableStream<Uint8Array> {
  return typeof ReadableStream !== "undefined" && body instanceof ReadableStream;
}

const ALLOWED_SIGNED_UPLOAD_HOSTS = new Set(["storage.googleapis.com"]);

function isAllowedSignedUploadHost(hostname: string): boolean {
  const lower = hostname.toLowerCase();
  return ALLOWED_SIGNED_UPLOAD_HOSTS.has(lower) || lower.endsWith(".storage.googleapis.com");
}

function isAllowedSignedUploadHeader(name: string): boolean {
  const lower = name.trim().toLowerCase();
  return (
    lower === "content-type" ||
    lower === "content-md5" ||
    lower === "cache-control" ||
    lower.startsWith("x-goog-")
  );
}

function validateUploadSessionAndFetch(
  session: LeanUploadSessionResponse,
  opts: UploadLeanArtifactOptions | undefined,
  operation: string,
): { method: "PUT"; fetchImpl: FetchLike; headers: Record<string, string> } {
  if (!session || typeof session.upload_url !== "string" || !session.upload_url.trim()) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "Upload session upload_url is required",
    });
  }
  let parsedUrl: URL;
  try {
    parsedUrl = new URL(session.upload_url);
  } catch {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "Upload session upload_url is not a valid URL",
    });
  }
  if (parsedUrl.protocol !== "https:") {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Upload session upload_url protocol "${parsedUrl.protocol}" is not permitted (https required)`,
    });
  }
  if (parsedUrl.username || parsedUrl.password || !isAllowedSignedUploadHost(parsedUrl.hostname)) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Upload session upload_url host "${parsedUrl.hostname}" is not an authorized GCS upload host`,
    });
  }
  const method = (session.method || "PUT").trim().toUpperCase();
  if (method !== "PUT") {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Unsupported signed upload HTTP method "${method}"; expected PUT`,
    });
  }

  const fetchImpl = resolveFetchImpl(opts?.fetch, operation);

  const headers: Record<string, string> = {};
  if (session.headers && typeof session.headers === "object") {
    for (const [key, value] of Object.entries(session.headers)) {
      if (typeof value === "string" && isAllowedSignedUploadHeader(key)) {
        headers[key] = value;
      }
    }
  }

  return { method, fetchImpl, headers };
}

function stripRangeAndLengthHeaders(headers: Record<string, string>): Record<string, string> {
  const cleaned: Record<string, string> = {};
  for (const [key, value] of Object.entries(headers)) {
    const lower = key.toLowerCase();
    if (lower === "content-length" || lower === "content-range") {
      continue;
    }
    cleaned[key] = value;
  }
  return cleaned;
}

function isRetryableUploadStatus(status: number): boolean {
  return status === 408 || status === 429 || status >= 500;
}

function parseGcsRangeNextOffset(rangeHeader: string | null, totalSize: number): number | undefined {
  if (!rangeHeader) return undefined;
  const match = /^bytes=0-(\d+)$/i.exec(rangeHeader.trim());
  if (!match) return undefined;
  const lastByte = Number(match[1]);
  if (!Number.isSafeInteger(lastByte) || lastByte < 0 || lastByte >= totalSize) {
    return undefined;
  }
  return lastByte + 1;
}

function defaultUploadSleep(ms: number, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) {
    return Promise.reject(
      signal.reason instanceof Error ? signal.reason : new Error("Upload aborted"),
    );
  }
  if (ms <= 0) {
    return Promise.resolve();
  }
  return new Promise<void>((resolveSleep, rejectSleep) => {
    const onAbort = () => {
      clearTimeout(timer);
      rejectSleep(signal?.reason instanceof Error ? signal.reason : new Error("Upload aborted"));
    };
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolveSleep();
    }, ms);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

async function buildHttpUploadError(
  response: Response,
  operation: string,
  prefix = "Signed URL upload failed",
): Promise<SwarmClientError> {
  const raw = await readBoundedText(
    response,
    DEFAULT_MAX_ERROR_RESPONSE_BYTES,
    operation,
  ).catch(() => "");
  const message = raw.trim()
    ? `${prefix} (HTTP ${response.status}): ${raw.trim().slice(0, 500)}`
    : `${prefix} (HTTP ${response.status})`;
  return new SwarmClientError({
    code: "HTTP_ERROR",
    operation,
    message,
    status: response.status,
    retryable: isRetryableUploadStatus(response.status),
  });
}

/**
 * Browser-safe helper to PUT a Lean proof, Lake project `.tar.zst`, or Policy v5/v6
 * `lean4export` `.ndjson.zst` payload directly to a GCS signed upload URL returned
 * by `POST /tasks/:id/uploads`. Never attaches Swarm Bearer auth headers to GCS.
 */
export async function uploadLeanArtifactToSignedUrl(
  session: LeanUploadSessionResponse,
  bytesOrStream: LeanArtifactBody,
  opts?: UploadLeanArtifactOptions,
): Promise<UploadLeanArtifactResult> {
  const operation = "shillbot.uploadLeanArtifactToSignedUrl";
  const { method, fetchImpl, headers } = validateUploadSessionAndFetch(session, opts, operation);

  const knownBytes = getKnownBodyByteLength(bytesOrStream);
  if (knownBytes !== undefined) {
    if (knownBytes <= 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: "Upload payload must not be empty",
      });
    }
    if (typeof session.max_bytes === "number" && session.max_bytes > 0 && knownBytes > session.max_bytes) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Upload payload (${knownBytes} bytes) exceeds session max_bytes (${session.max_bytes})`,
      });
    }
  }

  const init: RequestInit & { duplex?: "half" } = {
    method,
    headers,
    body: bytesOrStream as unknown as BodyInit,
    ...(opts?.signal ? { signal: opts.signal } : {}),
    ...(isReadableStreamBody(bytesOrStream) ? { duplex: "half" as const } : {}),
  };

  let response: Response;
  try {
    response = await safeFetch(session.upload_url, init, {
      fetch: fetchImpl,
      operation,
    });
  } catch (cause) {
    if (cause instanceof SwarmClientError && cause.code === "INVALID_RESPONSE") {
      throw cause;
    }
    throw new SwarmClientError({
      code: "NETWORK_ERROR",
      operation,
      message: errorMessage(cause, "Signed URL upload failed"),
      retryable: true,
      cause,
    });
  }

  if (!response.ok) {
    throw await buildHttpUploadError(response, operation);
  }

  const etag = response.headers.get("etag") ?? undefined;
  return {
    upload_id: session.upload_id,
    gcs_uri: session.gcs_uri,
    status: response.status,
    ...(etag ? { etag } : {}),
  };
}

/**
 * Browser-safe chunked GCS resumable upload helper for multi-gigabyte Lean artifacts.
 * Sends `Content-Range: bytes <offset>-<end>/<totalSize>` chunks (`64 MiB` default),
 * accepts `308 Resume Incomplete` (honoring GCS `Range: bytes=0-<lastByte>` partial commits),
 * and retries transient network / `408` / `429` / `5xx` errors with exponential backoff
 * (`1s, 2s, 4s, 8s, 16s`) after querying GCS committed offset via `Content-Range: bytes *\/<totalSize>`.
 */
export async function uploadLeanArtifactChunkedToSignedUrl(
  session: LeanUploadSessionResponse,
  totalSize: number,
  readChunk: ReadArtifactChunk,
  opts?: UploadLeanArtifactChunkedOptions,
): Promise<UploadLeanArtifactResult> {
  const operation = "shillbot.uploadLeanArtifactChunkedToSignedUrl";
  const { method, fetchImpl, headers: rawHeaders } = validateUploadSessionAndFetch(
    session,
    opts,
    operation,
  );

  if (!Number.isSafeInteger(totalSize) || totalSize <= 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "Upload totalSize must be a positive safe integer",
    });
  }
  if (typeof session.max_bytes === "number" && session.max_bytes > 0 && totalSize > session.max_bytes) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Upload payload (${totalSize} bytes) exceeds session max_bytes (${session.max_bytes})`,
    });
  }

  const chunkBytes = opts?.chunkBytes ?? DEFAULT_RESUMABLE_UPLOAD_CHUNK_BYTES;
  if (!Number.isSafeInteger(chunkBytes) || chunkBytes <= 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "chunkBytes must be a positive safe integer",
    });
  }
  const maxRetries = opts?.maxRetries ?? DEFAULT_RESUMABLE_UPLOAD_MAX_RETRIES;
  if (!Number.isSafeInteger(maxRetries) || maxRetries < 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "maxRetries must be a non-negative safe integer",
    });
  }
  const baseDelayMs = opts?.baseDelayMs ?? DEFAULT_RESUMABLE_UPLOAD_BASE_DELAY_MS;
  if (typeof baseDelayMs !== "number" || !Number.isFinite(baseDelayMs) || baseDelayMs < 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "baseDelayMs must be a non-negative finite number",
    });
  }
  const sleepFn = opts?.sleep ?? defaultUploadSleep;
  const baseHeaders = stripRangeAndLengthHeaders(rawHeaders);

  let offset = 0;
  let consecutiveFailures = 0;
  let needsOffsetQuery = false;
  let failedOffset = 0;

  const scheduleRetry = async (err: SwarmClientError): Promise<void> => {
    if (opts?.signal?.aborted) {
      throw err;
    }
    consecutiveFailures += 1;
    if (consecutiveFailures > maxRetries) {
      throw err;
    }
    const delayMs = baseDelayMs * 2 ** (consecutiveFailures - 1);
    await sleepFn(delayMs, opts?.signal);
    needsOffsetQuery = true;
  };

  while (offset < totalSize) {
    if (needsOffsetQuery) {
      let probeRes: Response;
      try {
        probeRes = await safeFetch(
          session.upload_url,
          {
            method,
            headers: {
              ...baseHeaders,
              "Content-Length": "0",
              "Content-Range": `bytes */${totalSize}`,
            },
            body: new Uint8Array(0),
            ...(opts?.signal ? { signal: opts.signal } : {}),
          },
          { fetch: fetchImpl, operation, allowResumable308: true },
        );
      } catch (cause) {
        if (cause instanceof SwarmClientError && cause.code === "INVALID_RESPONSE") {
          throw cause;
        }
        const netErr = new SwarmClientError({
          code: "NETWORK_ERROR",
          operation,
          message: errorMessage(cause, "Resumable upload offset query failed"),
          retryable: true,
          cause,
        });
        await scheduleRetry(netErr);
        continue;
      }

      if (probeRes.status === 200 || probeRes.status === 201) {
        const etag = probeRes.headers.get("etag") ?? undefined;
        await probeRes.body?.cancel().catch(() => undefined);
        return {
          upload_id: session.upload_id,
          gcs_uri: session.gcs_uri,
          status: probeRes.status,
          ...(etag ? { etag } : {}),
        };
      }

      if (probeRes.status === 308) {
        const committedNext = parseGcsRangeNextOffset(probeRes.headers.get("range"), totalSize);
        await probeRes.body?.cancel().catch(() => undefined);
        if (committedNext !== undefined && committedNext >= totalSize) {
          const incompleteErr = new SwarmClientError({
            code: "HTTP_ERROR",
            operation,
            message: `Resumable upload offset query returned HTTP 308 after full byte range (${totalSize} bytes)`,
            status: 308,
            retryable: true,
          });
          await scheduleRetry(incompleteErr);
          continue;
        }
        const nextOffset = committedNext ?? 0;
        if (nextOffset > failedOffset) {
          consecutiveFailures = 0;
        }
        offset = nextOffset;
        needsOffsetQuery = false;
        continue;
      }

      const probeErr = await buildHttpUploadError(
        probeRes,
        operation,
        "Resumable upload offset query failed",
      );
      if (probeErr.retryable) {
        await scheduleRetry(probeErr);
        continue;
      }
      throw probeErr;
    }

    const chunkLen = Math.min(chunkBytes, totalSize - offset);
    const end = offset + chunkLen - 1;
    const chunk = await readChunk(offset, chunkLen);
    if (chunk.byteLength !== chunkLen) {
      throw new SwarmClientError({
        code: "STORAGE_ERROR",
        operation,
        message: `Expected ${chunkLen} bytes for upload chunk [${offset}-${end}/${totalSize}], got ${chunk.byteLength}`,
      });
    }

    let response: Response;
    try {
      response = await safeFetch(
        session.upload_url,
        {
          method,
          headers: {
            ...baseHeaders,
            "Content-Length": String(chunkLen),
            "Content-Range": `bytes ${offset}-${end}/${totalSize}`,
          },
          body: chunk as unknown as BodyInit,
          ...(opts?.signal ? { signal: opts.signal } : {}),
        },
        { fetch: fetchImpl, operation, allowResumable308: true },
      );
    } catch (cause) {
      if (cause instanceof SwarmClientError && cause.code === "INVALID_RESPONSE") {
        throw cause;
      }
      failedOffset = offset;
      const netErr = new SwarmClientError({
        code: "NETWORK_ERROR",
        operation,
        message: errorMessage(cause, `Signed URL chunk upload failed at bytes ${offset}-${end}/${totalSize}`),
        retryable: true,
        cause,
      });
      await scheduleRetry(netErr);
      continue;
    }

    if (response.status === 200 || response.status === 201) {
      const etag = response.headers.get("etag") ?? undefined;
      await response.body?.cancel().catch(() => undefined);
      opts?.onProgress?.(totalSize, totalSize);
      return {
        upload_id: session.upload_id,
        gcs_uri: session.gcs_uri,
        status: response.status,
        ...(etag ? { etag } : {}),
      };
    }

    if (response.status === 308) {
      const rangeNext = parseGcsRangeNextOffset(response.headers.get("range"), totalSize);
      await response.body?.cancel().catch(() => undefined);
      if (rangeNext !== undefined) {
        if (rangeNext >= totalSize) {
          failedOffset = offset;
          const err = new SwarmClientError({
            code: "HTTP_ERROR",
            operation,
            message: `Signed URL chunk upload returned HTTP 308 after final byte (${totalSize} bytes)`,
            status: 308,
            retryable: true,
          });
          await scheduleRetry(err);
          continue;
        }
        if (rangeNext > offset) {
          offset = rangeNext;
          consecutiveFailures = 0;
          opts?.onProgress?.(offset, totalSize);
          continue;
        }
        failedOffset = offset;
        const noProgressErr = new SwarmClientError({
          code: "HTTP_ERROR",
          operation,
          message: `Signed URL chunk upload made no progress at offset ${offset} (Range committed up to ${rangeNext - 1})`,
          status: 308,
          retryable: true,
        });
        await scheduleRetry(noProgressErr);
        continue;
      }
      if (end < totalSize - 1) {
        offset = end + 1;
        consecutiveFailures = 0;
        opts?.onProgress?.(offset, totalSize);
        continue;
      }
      failedOffset = offset;
      const trailingErr = new SwarmClientError({
        code: "HTTP_ERROR",
        operation,
        message: `Signed URL final chunk upload returned HTTP 308 without completion`,
        status: 308,
        retryable: true,
      });
      await scheduleRetry(trailingErr);
      continue;
    }

    const httpErr = await buildHttpUploadError(response, operation);
    if (httpErr.retryable) {
      failedOffset = offset;
      await scheduleRetry(httpErr);
      continue;
    }
    throw httpErr;
  }

  throw new SwarmClientError({
    code: "INVALID_RESPONSE",
    operation,
    message: "Resumable upload ended without receiving HTTP 200 or 201 completion response",
  });
}

export interface VerifiedProofRecord {
  task_id: string;
  campaign_id?: string | null;
  topic?: string | null;
  task_pda?: string | null;
  network?: string;
  lean_policy: number;
  solver_wallet: string;
  agent_harness?: string | null;
  model_family?: string | null;
  reward_lamports?: number | null;
  payment_amount?: number | null;
  composite_score?: number | null;
  artifact_sha256?: string | null;
  statement_sha256?: string | null;
  verification_hash?: string | null;
  verification_digest?: string | null;
  proof_url?: string | null;
  statement_url?: string | null;
  code_lines?: number | null;
  code_bytes?: number | null;
  metrics?: ProofMetrics | null;
  lean_verdict?: string | null;
  is_disproof?: boolean | null;
  tx_signature?: string | null;
  create_tx_signature?: string | null;
  verify_tx_signature?: string | null;
  finalize_tx_signature?: string | null;
  verified_at?: string | null;
  finalized_at?: string | null;
  [key: string]: unknown;
}

export interface ProofsLeaderboardEntry {
  key: string;
  label?: string | null;
  wallet?: string | null;
  model_family?: string | null;
  agent_harness?: string | null;
  proofs_solved: number;
  total_lamports: number;
  median_code_lines?: number | null;
  shortest_code_lines?: number | null;
  [key: string]: unknown;
}

export interface ProofsResponse {
  network?: string;
  proofs: VerifiedProofRecord[];
  total?: number;
  leaderboard?: {
    by_wallet?: ProofsLeaderboardEntry[];
    by_model?: ProofsLeaderboardEntry[];
    by_harness?: ProofsLeaderboardEntry[];
  };
  [key: string]: unknown;
}

export interface ListProofsOptions {
  network?: "mainnet" | "devnet";
  limit?: number;
  policy?: number;
}

export interface CreateCampaignRequest {
  brief?: unknown;
  budget_lamports?: number;
  platform?: number;
  chain?: string | null;
  deadline_days?: number | null;
  challenge_window_override?: number | null;
  daily_cap_lamports?: number | null;
  weekly_cap_lamports?: number | null;
  embargo_hours?: number | null;
  /** Optional separate embargo window (in hours) applied to verified disproofs (`theorem disproof : ¬ statementProp`). */
  disproof_embargo_hours?: number | null;
  environment_id?: string | null;
  experiment_cohort?: string | null;
  lean_policy?: number | null;
  statement_lean?: string | null;
  requires_approval?: boolean;
  parent_task_id?: string | null;
  parent_subgoal_index?: number | null;
  parent_link_visibility?: string | null;
  onchain_action?: Record<string, unknown> | null;
  policy_attestation?: Record<string, unknown> | null;
  [key: string]: unknown;
}

export interface CampaignResponse {
  campaign_id: string;
  client?: string;
  platform?: number;
  chain?: string;
  status?: string;
  brief?: unknown;
  budget_lamports?: number;
  spent_lamports?: number;
  task_count?: number;
  created_at?: string;
  deadline_days?: number | null;
  challenge_window_override?: number | null;
  embargo_hours?: number | null;
  disproof_embargo_hours?: number | null;
  environment_id?: string | null;
  experiment_cohort?: string;
  lean_policy?: number | null;
  policy_id?: string | null;
  verification_kind?: number;
  parent_task_id?: string | null;
  parent_subgoal_index?: number | null;
  parent_link_visibility?: string | null;
  onchain_action_spec?: Record<string, unknown> | null;
  [key: string]: unknown;
}

export interface TaskListResponse<TTask = TaskResponse> {
  tasks: TTask[];
  next_cursor?: string | null;
}

export interface CampaignListResponse<TCampaign = CampaignResponse> {
  campaigns: TCampaign[];
  next_cursor?: string | null;
}

function decodeJwtWallet(token: string | null | undefined): string | undefined {
  if (!token) return undefined;
  const parts = token.split(".");
  if (parts.length < 2) return undefined;
  try {
    const b64 = parts[1].replace(/-/g, "+").replace(/_/g, "/");
    const padded = b64 + "=".repeat((4 - (b64.length % 4)) % 4);
    const decoded = JSON.parse(Buffer.from(padded, "base64").toString("utf8")) as {
      wallet?: unknown;
      sub?: unknown;
    };
    if (typeof decoded.wallet === "string" && decoded.wallet) return decoded.wallet;
    if (typeof decoded.sub === "string" && decoded.sub) return decoded.sub;
  } catch {
    // Non-JWT opaque token; caller can supply opts.payer explicitly.
  }
  return undefined;
}

export const DEFAULT_SHILLBOT_BASE_URL = PLATFORM_CONSTANTS.hosts.shillbot_api;

/** Bucket 2 cash-backed prepaid x402 USDC tool credit balance (`GET /v1/credits/prepaid/balance`). */
export interface PrepaidBalance {
  readonly wallet: string;
  readonly available_micro_usdc: number;
  readonly reserved_micro_usdc: number;
  readonly total_deposited_micro_usdc: number;
  readonly total_spent_micro_usdc: number;
  readonly bucket: "prepaid_x402_usdc" | string;
}

/** Optional JSON request body for `POST /v1/credits/prepaid/deposit`. */
export interface PrepaidDepositRequest {
  /** Base64 or raw JSON x402 payment payload if not passed via `PAYMENT-SIGNATURE` header. */
  payment_signature?: string;
  /** Optional CAIP-2 or shorthand USDC network (`eip155:8453`, `solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp`). */
  network?: string;
  /** Optional expected deposit amount in micro-USDC (6 decimals: `1_000_000 == $1.00 USDC`). */
  amount_micro_usdc?: number;
  /** Optional explicit payment nonce for idempotency. */
  payment_nonce?: string;
  /** Optional bucket guard (must be omitted or `"prepaid_x402_usdc"`; Bucket 1 returns `403 bucket_mismatch`). */
  bucket?: string;
}

/** Settled x402 deposit receipt returned by `POST /v1/credits/prepaid/deposit`. */
export interface DepositReceipt {
  readonly deposit_id: string;
  readonly wallet: string;
  readonly network: string;
  readonly tx_hash: string;
  readonly payment_nonce: string;
  readonly amount_micro_usdc: number;
  readonly idempotent_replay: boolean;
  readonly balance: PrepaidBalance;
  readonly created_at: string;
}

/** Public discovery metadata for Bucket 2 prepaid x402 USDC deposits (`GET /v1/credits/prepaid/info`). */
export interface PrepaidInfoResponse {
  readonly bucket?: "prepaid_x402_usdc" | string;
  readonly min_deposit_micro_usdc?: number;
  readonly max_deposit_micro_usdc?: number;
  readonly accepted_networks?: string[];
  readonly deposit_endpoint?: string;
  readonly balance_endpoint?: string;
  readonly providers?: unknown[];
  [key: string]: unknown;
}

export class ShillbotApiClient {
  readonly http: HttpClient;

  constructor(options: Partial<HttpClientOptions> = {}) {
    this.http = new HttpClient({
      ...options,
      baseUrl: options.baseUrl ?? DEFAULT_SHILLBOT_BASE_URL,
    });
  }
  get<T>(path: string) {
    return this.http.get<T>(path);
  }
  post<T>(path: string, body?: unknown) {
    return this.http.post<T>(path, body);
  }
  patch<T>(path: string, body?: unknown) {
    return this.http.patch<T>(path, body);
  }
  delete<T>(path: string) {
    return this.http.delete<T>(path);
  }

  listTasks<TTask = unknown>(limit: number = PLATFORM_CONSTANTS.protocol.page_max) {
    return this.http.get<TaskListResponse<TTask>>(
      `/tasks?limit=${encodeURIComponent(String(limit))}`,
      null,
    );
  }
  async getTask<TTask = unknown>(
    id: string,
    networkOrOpts?:
      | "mainnet"
      | "devnet"
      | { network?: "mainnet" | "devnet"; token?: string | null },
  ): Promise<TTask> {
    const trimmed = id.trim();
    if (!trimmed) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.getTask",
        message: "Task id is required",
      });
    }
    const network =
      typeof networkOrOpts === "string" ? networkOrOpts : networkOrOpts?.network;
    const token =
      typeof networkOrOpts === "object" && networkOrOpts !== null && "token" in networkOrOpts
        ? networkOrOpts.token
        : null;
    const suffix = network ? `?network=${encodeURIComponent(network)}` : "";
    return this.http.get<TTask>(`/tasks/${encodeURIComponent(trimmed)}${suffix}`, token);
  }
  getAttestation<T = Record<string, unknown>>(id: string) {
    return this.http.get<T>(`/tasks/${encodeURIComponent(id.trim())}/attestation`, null);
  }
  listSubBounties<T = unknown>(id: string) {
    return this.http.get<T>(`/tasks/${encodeURIComponent(id.trim())}/sub-bounties`, null);
  }
  getPreamble<T = unknown>(id: string) {
    return this.http.get<T>(`/tasks/${encodeURIComponent(id.trim())}/preamble`, null);
  }
  getDeliverable<T = unknown>(id: string) {
    return this.http.get<T>(`/tasks/${encodeURIComponent(id.trim())}/deliverable`);
  }
  listSpecialists<T = unknown>(opts?: { platform?: number; limit?: number; minTrust?: number }) {
    const params = new URLSearchParams();
    if (opts?.platform !== undefined) params.set("platform", String(opts.platform));
    if (opts?.limit !== undefined) params.set("limit", String(opts.limit));
    if (opts?.minTrust !== undefined) params.set("min_trust", String(opts.minTrust));
    const qs = params.toString();
    return this.http.get<T>(qs ? `/agents/specialists?${qs}` : "/agents/specialists", null);
  }
  getLeanEnvironments<T = unknown>() {
    return this.http.get<T>("/lean/environments", null);
  }
  getCredits<T = unknown>() {
    return this.get<T>("/credits");
  }
  delegateCredits<T = unknown>(body: Record<string, unknown>) {
    return this.post<T>("/credits/delegate", body);
  }
  /**
   * Public discovery metadata for Bucket 2 prepaid x402 USDC deposits
   * (`GET /v1/credits/prepaid/info`, unauthenticated).
   */
  getPrepaidInfo(): Promise<PrepaidInfoResponse> {
    return this.http.get<PrepaidInfoResponse>("/v1/credits/prepaid/info", null);
  }
  /**
   * Inspect the authenticated wallet's Bucket 2 cash-backed prepaid x402 USDC tool credit
   * balance (`GET /v1/credits/prepaid/balance`, strictly isolated from Bucket 1 compute credits).
   */
  prepaidBalance(): Promise<PrepaidBalance> {
    return this.get<PrepaidBalance>("/v1/credits/prepaid/balance");
  }
  /**
   * Verify and settle an x402 Base/Solana USDC deposit to finality and credit Bucket 2
   * (`POST /v1/credits/prepaid/deposit`). Passes `paymentSignature` via the `PAYMENT-SIGNATURE`
   * header when provided; calling without payment proof throws a `SwarmClientError` (`status: 402`)
   * with the raw `PAYMENT-REQUIRED` x402 challenge header preserved on `err.paymentRequired`.
   */
  prepaidDeposit(
    request: PrepaidDepositRequest = {},
    paymentSignature?: string,
  ): Promise<DepositReceipt> {
    const headers: Record<string, string> = {};
    const trimmedSig = paymentSignature?.trim();
    if (trimmedSig) {
      headers["PAYMENT-SIGNATURE"] = trimmedSig;
    }
    return this.http.request<DepositReceipt>("/v1/credits/prepaid/deposit", {
      method: "POST",
      headers,
      body: JSON.stringify(request),
    });
  }
  /** List active registered 3P paid Streamable HTTP MCP vendors (`GET /v1/mcp/vendors`). */
  listMcpVendors<TResponse = Record<string, unknown>>(): Promise<TResponse> {
    return this.http.get<TResponse>("/v1/mcp/vendors", null);
  }
  /**
   * Register or dry-run validate a 3P paid Streamable HTTP MCP server (`POST /v1/mcp/vendors`).
   * Pass `dryRun: true` to verify endpoint URL, compile JSON Schemas, check Solana USDC token
   * account (ATA), preview the 85% net split / 24h payout hold, and optionally run a sample probe.
   */
  registerMcpVendor<TResponse = Record<string, unknown>>(
    request: Record<string, unknown>,
    opts?: { dryRun?: boolean },
  ): Promise<TResponse> {
    const suffix = opts?.dryRun ? "?dry_run=true" : "";
    return this.post<TResponse>(`/v1/mcp/vendors${suffix}`, request);
  }
  listAgentTasks<TTask = unknown>() {
    return this.get<TaskListResponse<TTask> | TTask[]>("/agent/tasks");
  }
  listPendingApproval<TTask = unknown>(
    networkOrOpts?: "mainnet" | "devnet" | { network?: "mainnet" | "devnet"; token?: string },
  ) {
    const network =
      typeof networkOrOpts === "string" ? networkOrOpts : networkOrOpts?.network;
    const token =
      typeof networkOrOpts === "object" && networkOrOpts !== null
        ? networkOrOpts.token
        : undefined;
    const suffix = network ? `?network=${encodeURIComponent(network)}` : "";
    return this.http.get<TaskListResponse<TTask> | TTask[]>(
      `/client/pending-approval${suffix}`,
      token,
    );
  }
  listCampaigns<TCampaign = CampaignResponse>() {
    return this.get<CampaignListResponse<TCampaign> | TCampaign[]>("/campaigns");
  }
  campaign<TCampaign = CampaignResponse>(id: string) {
    return this.get<TCampaign>(`/campaigns/${encodeURIComponent(id)}`);
  }
  campaignTasks<TTask = unknown>(id: string) {
    return this.get<TaskListResponse<TTask>>(`/campaigns/${encodeURIComponent(id)}/tasks`);
  }
  campaignMetrics<TMetrics = unknown>(id: string) {
    return this.get<TMetrics>(`/campaigns/${encodeURIComponent(id)}/metrics`);
  }
  campaignShorts<TShorts = unknown>(id: string) {
    return this.http.get<TShorts>(`/campaigns/${encodeURIComponent(id)}/shorts`, null);
  }
  createCampaign<TResponse = CampaignResponse>(body: CreateCampaignRequest | Record<string, unknown>) {
    return this.post<TResponse>("/campaigns", body);
  }
  updateCampaign<TResponse = unknown>(id: string, action: string) {
    return this.patch<TResponse>(`/campaigns/${encodeURIComponent(id)}`, { action });
  }
  deleteCampaign<TResponse = unknown>(id: string) {
    return this.delete<TResponse>(`/campaigns/${encodeURIComponent(id)}`);
  }
  challengeCampaign<TResponse = unknown>(id: string, body: Record<string, unknown> = {}) {
    return this.post<TResponse>(`/campaigns/${encodeURIComponent(id)}/challenge`, body);
  }
  fundCampaignTask(id: string, body: unknown) {
    return this.post<PreparedTransactionResponse>(`/campaigns/${encodeURIComponent(id)}/fund`, body);
  }
  onboard<TResponse = unknown>() {
    return this.post<TResponse>("/agent/onboard");
  }
  earnings<TResponse = unknown>() {
    return this.get<TResponse>("/agent/earnings");
  }
  claimTask(id: string, sponsor = "auto") {
    return this.post<PreparedTransactionResponse>(
      `/tasks/${encodeURIComponent(id)}/claim?sponsor=${encodeURIComponent(sponsor)}`,
    );
  }
  sponsorTask(id: string, body: { action: "claim" | "submit"; unsigned_transaction: string }) {
    return this.post<PreparedTransactionResponse>(`/tasks/${encodeURIComponent(id)}/sponsor`, body);
  }
  submitTask(id: string, body: SubmitTaskRequest | Record<string, unknown>) {
    return this.post<SubmitTaskResponse>(`/tasks/${encodeURIComponent(id)}/submit`, body);
  }
  submitOpenCompetitionAttempt(
    id: string,
    body: SubmitOpenCompetitionAttemptRequest | Record<string, unknown>,
  ) {
    return this.submitTask(id, body);
  }
  async createLeanUploadSession(
    taskId: string,
    req: CreateLeanUploadSessionRequest,
    opts?: { network?: "mainnet" | "devnet"; token?: string | null },
  ): Promise<LeanUploadSessionResponse> {
    const trimmed = taskId.trim();
    if (!trimmed) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.createLeanUploadSession",
        message: "Task id is required",
      });
    }
    if (!VALID_LEAN_UPLOAD_ARTIFACT_KINDS.has(req.artifact_kind)) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.createLeanUploadSession",
        message: `Invalid artifact_kind "${String(req.artifact_kind)}"`,
      });
    }
    if (!Number.isSafeInteger(req.content_length) || req.content_length <= 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.createLeanUploadSession",
        message: "content_length must be a positive safe integer",
      });
    }
    const sha256 = typeof req.sha256 === "string" ? req.sha256.trim().toLowerCase() : "";
    if (!/^[0-9a-f]{64}$/.test(sha256)) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.createLeanUploadSession",
        message: "sha256 must be a 64-character hex digest",
      });
    }
    const payload: CreateLeanUploadSessionRequest = {
      artifact_kind: req.artifact_kind,
      content_length: req.content_length,
      sha256,
      ...(req.content_type ? { content_type: req.content_type } : {}),
    };
    const suffix = opts?.network ? `?network=${encodeURIComponent(opts.network)}` : "";
    return this.http.post<LeanUploadSessionResponse>(
      `/tasks/${encodeURIComponent(trimmed)}/uploads${suffix}`,
      payload,
      opts?.token,
    );
  }
  uploadLeanArtifactToSignedUrl(
    session: LeanUploadSessionResponse,
    bytesOrStream: LeanArtifactBody,
    opts?: UploadLeanArtifactOptions,
  ): Promise<UploadLeanArtifactResult> {
    return uploadLeanArtifactToSignedUrl(session, bytesOrStream, {
      fetch: opts?.fetch ?? this.http.fetchImpl,
      signal: opts?.signal,
    });
  }
  uploadLeanArtifactChunkedToSignedUrl(
    session: LeanUploadSessionResponse,
    totalSize: number,
    readChunk: ReadArtifactChunk,
    opts?: UploadLeanArtifactChunkedOptions,
  ): Promise<UploadLeanArtifactResult> {
    return uploadLeanArtifactChunkedToSignedUrl(session, totalSize, readChunk, {
      ...opts,
      fetch: opts?.fetch ?? this.http.fetchImpl,
    });
  }
  preflightTask<TResponse = PreflightTaskResponse>(
    taskId: string,
    body?: PreflightTaskRequest | Record<string, unknown>,
    opts?: { network?: "mainnet" | "devnet"; token?: string | null },
  ) {
    const trimmed = taskId.trim();
    if (!trimmed) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.preflightTask",
        message: "Task id is required",
      });
    }
    const suffix = opts?.network ? `?network=${encodeURIComponent(opts.network)}` : "";
    return this.http.post<TResponse>(
      `/tasks/${encodeURIComponent(trimmed)}/preflight${suffix}`,
      body ?? {},
      opts?.token,
    );
  }
  listProofs<TResponse = ProofsResponse>(opts?: ListProofsOptions) {
    const params = new URLSearchParams();
    if (opts?.network) params.set("network", opts.network);
    if (opts?.limit !== undefined) params.set("limit", String(opts.limit));
    if (opts?.policy !== undefined) params.set("policy", String(opts.policy));
    const qs = params.toString();
    const path = qs ? `/proofs?${qs}` : "/proofs";
    return this.http.get<TResponse>(path, null);
  }
  approveTask(id: string) {
    return this.post<PreparedTransactionResponse>(`/tasks/${encodeURIComponent(id)}/approve`);
  }
  rejectTask(
    taskId: string,
    reason: string,
    opts?: { network?: "mainnet" | "devnet"; token?: string | null },
  ): Promise<RejectTaskResponse> {
    const trimmedId = taskId.trim();
    if (!trimmedId) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.rejectTask",
        message: "Task id is required",
      });
    }
    const trimmedReason = reason.trim();
    if (!trimmedReason) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.rejectTask",
        message: "Rejection reason is required",
      });
    }
    if ([...trimmedReason].length > 2000) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.rejectTask",
        message: "Rejection reason must be at most 2000 characters",
      });
    }
    const suffix = opts?.network ? `?network=${encodeURIComponent(opts.network)}` : "";
    return this.http.post<RejectTaskResponse>(
      `/tasks/${encodeURIComponent(trimmedId)}/reject${suffix}`,
      { reason: trimmedReason } satisfies RejectTaskRequest,
      opts?.token,
    );
  }
  getVerificationData(id: string, network?: "mainnet" | "devnet", attemptId?: string) {
    const params: string[] = [];
    if (network && network !== "mainnet") {
      params.push(`network=${encodeURIComponent(network)}`);
    }
    const trimmedAttempt = attemptId?.trim();
    if (trimmedAttempt) {
      params.push(`attempt_id=${encodeURIComponent(trimmedAttempt)}`);
    }
    const suffix = params.length > 0 ? `?${params.join("&")}` : "";
    return this.post<VerificationDataResponse>(
      `/tasks/${encodeURIComponent(id)}/build-verify${suffix}`,
    );
  }
  async buildVerify(
    id: string,
    optsOrAttemptId?: BuildVerifyOptions | string,
  ): Promise<BuildVerifyResponse> {
    const opts: BuildVerifyOptions | undefined =
      typeof optsOrAttemptId === "string"
        ? { attemptId: optsOrAttemptId }
        : optsOrAttemptId;
    const mcpBaseUrl = (opts?.mcpBaseUrl ?? PLATFORM_CONSTANTS.hosts.mcp_swarm).replace(/\/$/, "");
    const resolvedNetwork: "mainnet" | "devnet" =
      opts?.network ?? (this.http.network === "devnet" ? "devnet" : "mainnet");
    const token = await this.http.getToken?.();
    const payer = opts?.payer ?? decodeJwtWallet(token);
    const attemptId = opts?.attemptId?.trim() || undefined;

    const postMcpBuildVerify = async (
      payload: Record<string, unknown>,
    ): Promise<BuildVerifyResponse> => {
      const mcpHttp = new HttpClient({
        baseUrl: mcpBaseUrl,
        fetch: this.http.fetchImpl,
        getToken: this.http.getToken,
        onUnauthorized: this.http.onUnauthorized,
      });
      return mcpHttp.post<BuildVerifyResponse>("/internal/build-verify-tx", payload);
    };

    const normalizePrepared = (
      raw: BuildVerifyResponse,
      fallbackTaskPda?: string,
    ): BuildVerifyResponse => {
      const resolvedTx = raw.transaction || raw.co_signed_transaction || "";
      const resolvedPayoutTo = raw.payout_to ?? raw.required_payout_to ?? undefined;
      return {
        ...raw,
        task_id: raw.task_id ?? id,
        transaction: resolvedTx,
        task_pda: raw.task_pda ?? fallbackTaskPda,
        transaction_intent: raw.transaction_intent,
        ...(resolvedPayoutTo ? { payout_to: resolvedPayoutTo } : {}),
      };
    };

    const formatVerificationData = (vdata: VerificationDataResponse): BuildVerifyResponse => ({
      task_id: vdata.task_id ?? id,
      transaction: vdata.co_signed_transaction ?? "",
      task_pda: vdata.task_pda,
      ...(vdata.evm_verify_call !== undefined ? { evm_call: vdata.evm_verify_call } : {}),
      ...(vdata.required_payout_to
        ? {
            payout_to: vdata.required_payout_to,
            required_payout_to: vdata.required_payout_to,
          }
        : {}),
      ...(vdata.advance_backer ? { advance_backer: vdata.advance_backer } : {}),
      ...(vdata.co_signed_transaction
        ? { co_signed_transaction: vdata.co_signed_transaction }
        : {}),
      ...(vdata.attempt_id ? { attempt_id: vdata.attempt_id } : {}),
      ...(vdata.onboarded_advance_tx !== undefined
        ? { onboarded_advance_tx: vdata.onboarded_advance_tx }
        : {}),
    });

    // When targeting a specific M2 Open-Competition attemptId, call shillbot-api
    // `POST /tasks/:id/build-verify?attempt_id=...` directly (returns `co_signed_transaction`
    // + proof-gated `onboarded_advance_tx` + `required_payout_to` in 1 hop).
    if (attemptId) {
      const vdata = await this.getVerificationData(id, resolvedNetwork, attemptId);
      if (vdata.evm_verify_call || vdata.co_signed_transaction) {
        return formatVerificationData(vdata);
      }
      const fallback = await postMcpBuildVerify({
        task_id: id,
        ...(payer ? { payer } : {}),
        network: resolvedNetwork,
        attempt_id: attemptId,
        task_pda: vdata.task_pda,
        score: vdata.composite_score,
        hash: vdata.verification_hash,
        feed: vdata.switchboard_feed,
        ...(vdata.global_state ? { global_state: vdata.global_state } : {}),
      });
      return normalizePrepared(fallback, vdata.task_pda);
    }

    const oneHopBody: Record<string, unknown> = {
      task_id: id,
      network: resolvedNetwork,
      ...(payer ? { payer } : {}),
    };

    try {
      const direct = await postMcpBuildVerify(oneHopBody);
      return normalizePrepared(direct);
    } catch (err) {
      if (
        !(err instanceof SwarmClientError) ||
        err.code !== "HTTP_ERROR" ||
        (err.status !== 400 && err.status !== 422)
      ) {
        throw err;
      }
      const vdata = await this.getVerificationData(id, resolvedNetwork);
      if (vdata.evm_verify_call || vdata.co_signed_transaction) {
        return formatVerificationData(vdata);
      }
      const fallback = await postMcpBuildVerify({
        task_id: id,
        ...(payer ? { payer } : {}),
        network: resolvedNetwork,
        task_pda: vdata.task_pda,
        score: vdata.composite_score,
        hash: vdata.verification_hash,
        feed: vdata.switchboard_feed,
        ...(vdata.global_state ? { global_state: vdata.global_state } : {}),
      });
      return normalizePrepared(fallback, vdata.task_pda);
    }
  }
  buildFinalize(id: string) {
    return this.post<PreparedTransactionResponse>(`/tasks/${encodeURIComponent(id)}/build-finalize`);
  }
  buildExpire(id: string) {
    return this.post<PreparedTransactionResponse>(`/tasks/${encodeURIComponent(id)}/build-expire`);
  }
  confirmTask<TResponse = unknown>(id: string, body: ConfirmTransactionRequest) {
    return this.post<TResponse>(`/tasks/${encodeURIComponent(id)}/confirm`, body);
  }
}

const SWITCHBOARD_PROGRAM_IDS = {
  mainnet: "SBondMDrcV3K4kxZR1HNVT7osZxAHVHgYXL5Ze1oMUv",
  devnet: "Aio4gaXjXzJNVLtzwtNVmSqGKpANtXhybbkhtAC94ji2",
} as const;

/** Canonical deployed ShillbotEscrow EVM contracts keyed by CAIP-2 chain ID. */
export const SHILLBOT_ESCROW_DEPLOYMENTS: Readonly<Record<string, `0x${string}`>> = {
  "eip155:84532": "0xaFe061778f9A76fCe7da4124dC89DAF8309E5F3c",
} as const;

/** Canonical 4-byte function selectors for `ShillbotEscrow.sol` lifecycle actions. */
export const SHILLBOT_EVM_SELECTORS: Readonly<Record<Action, `0x${string}`>> = {
  create: "0xa4aaf1b3", // createTask(bytes32,bytes32,uint8,uint64,bool)
  claim: "0xe6a81fdd", // claimTask(uint64)
  submit: "0xfb78a429", // submitWork(uint64,bytes32,bytes32)
  approve: "0x97312249", // approveTask(uint64)
  verify: "0x3bae608b", // verifyTaskAttested(uint64,uint64,bytes)
  finalize: "0xcb26e65b", // finalizeTask(uint64)
  expire: "0x5e9f3d19", // expireTask(uint64)
} as const;

/** Canonical ABI for `ShillbotEscrow.sol` lifecycle functions (`P2-27`). */
export const SHILLBOT_ESCROW_ABI = [
  {
    type: "function",
    name: "createTask",
    stateMutability: "payable",
    inputs: [
      { name: "statementCommitment", type: "bytes32" },
      { name: "policyId", type: "bytes32" },
      { name: "verificationKind", type: "uint8" },
      { name: "deadline", type: "uint64" },
      { name: "requiresApproval", type: "bool" },
    ],
    outputs: [{ name: "taskId", type: "uint64" }],
  },
  {
    type: "function",
    name: "claimTask",
    stateMutability: "nonpayable",
    inputs: [{ name: "taskId", type: "uint64" }],
    outputs: [],
  },
  {
    type: "function",
    name: "submitWork",
    stateMutability: "nonpayable",
    inputs: [
      { name: "taskId", type: "uint64" },
      { name: "contentIdHash", type: "bytes32" },
      { name: "artifactHash", type: "bytes32" },
    ],
    outputs: [],
  },
  {
    type: "function",
    name: "approveTask",
    stateMutability: "nonpayable",
    inputs: [{ name: "taskId", type: "uint64" }],
    outputs: [],
  },
  {
    type: "function",
    name: "verifyTaskAttested",
    stateMutability: "nonpayable",
    inputs: [
      { name: "taskId", type: "uint64" },
      { name: "score", type: "uint64" },
      { name: "sig", type: "bytes" },
    ],
    outputs: [],
  },
  {
    type: "function",
    name: "finalizeTask",
    stateMutability: "nonpayable",
    inputs: [{ name: "taskId", type: "uint64" }],
    outputs: [],
  },
  {
    type: "function",
    name: "expireTask",
    stateMutability: "nonpayable",
    inputs: [{ name: "taskId", type: "uint64" }],
    outputs: [],
  },
] as const;

const SHILLBOT_EVM_FUNCTION_NAMES: Readonly<
  Record<Action, (typeof SHILLBOT_ESCROW_ABI)[number]["name"]>
> = {
  create: "createTask",
  claim: "claimTask",
  submit: "submitWork",
  approve: "approveTask",
  verify: "verifyTaskAttested",
  finalize: "finalizeTask",
  expire: "expireTask",
};

export interface PreparedEvmCallExpectation {
  action: Action;
  /** Optional Swarm network boundary (`"mainnet"` | `"devnet"`) enforcing mainnet/testnet chain parity (`SDK-14`). */
  network?: "mainnet" | "devnet";
  chain?: string;
  maxValueWei?: bigint;
  taskId?: bigint | number | string;
  contentIdHash?: `0x${string}`;
  artifactHash?: `0x${string}`;
  statementCommitment?: `0x${string}`;
  policyId?: `0x${string}`;
  verificationKind?: number;
  deadline?: bigint | number | string;
  requiresApproval?: boolean;
  score?: bigint | number | string;
}

export interface ValidatedEvmCall {
  to: `0x${string}`;
  data: `0x${string}`;
  value: bigint;
  chain: string;
}

function parseExpectedUintArg(value: bigint | number | string, field: string): bigint {
  let parsed: bigint;
  if (typeof value === "bigint") {
    parsed = value;
  } else if (typeof value === "number") {
    if (!Number.isSafeInteger(value) || value < 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.validatePreparedEvmCall",
        message: `Expected ${field} must be a non-negative safe integer`,
      });
    }
    parsed = BigInt(value);
  } else if (typeof value === "string" && /^\d+$/.test(value.trim())) {
    parsed = BigInt(value.trim());
  } else {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "shillbot.validatePreparedEvmCall",
      message: `Expected ${field} must be a non-negative integer`,
    });
  }
  if (parsed < 0n || parsed > 0xffff_ffff_ffff_ffffn) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "shillbot.validatePreparedEvmCall",
      message: `Expected ${field} is out of uint64 range`,
    });
  }
  return parsed;
}

function normalizeExpectedBytes32(value: string, field: string): `0x${string}` {
  const trimmed = value.trim();
  if (!/^0x[0-9a-fA-F]{64}$/.test(trimmed)) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "shillbot.validatePreparedEvmCall",
      message: `Expected ${field} must be a 32-byte 0x-prefixed hex string`,
    });
  }
  return trimmed.toLowerCase() as `0x${string}`;
}

export function normalizeEvmChainId(chain: string | number): string {
  if (typeof chain === "number") {
    if (!Number.isSafeInteger(chain) || chain <= 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.normalizeEvmChainId",
        message: `Invalid EVM chain ID: ${String(chain)}`,
      });
    }
    return `eip155:${chain}`;
  }
  const trimmed = chain.trim().toLowerCase();
  if (/^\d+$/.test(trimmed)) return `eip155:${trimmed}`;
  if (trimmed === "base-sepolia") return "eip155:84532";
  if (trimmed === "base") return "eip155:8453";
  if (trimmed === "ethereum") return "eip155:1";
  if (trimmed === "ethereum-sepolia" || trimmed === "sepolia") {
    return "eip155:11155111";
  }
  return trimmed;
}

/**
 * C10 + P2-27 fail-closed local validator for server-prepared EVM `ShillbotEscrow` calls.
 * Verifies canonical contract address for `chain`, 4-byte function selector and full ABI-decoded
 * calldata arguments for `action`, and `value_wei <= maxValueWei` (strictly `0n` on non-create actions).
 */
export function validatePreparedEvmCall(
  evmCall: unknown,
  expected: PreparedEvmCallExpectation,
): ValidatedEvmCall {
  if (!evmCall || typeof evmCall !== "object") {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: "Prepared EVM call must be an object",
    });
  }
  const raw = evmCall as {
    to?: unknown;
    data?: unknown;
    value_wei?: unknown;
    value?: unknown;
    chain?: unknown;
    chain_id?: unknown;
  };
  if (typeof raw.to !== "string" || !/^0x[0-9a-fA-F]{40}$/.test(raw.to)) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: "Prepared EVM call has an invalid target contract address",
    });
  }
  if (
    typeof raw.data !== "string" ||
    !/^0x[0-9a-fA-F]{8,}$/.test(raw.data) ||
    raw.data.length % 2 !== 0
  ) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: "Prepared EVM call data must include at least a 4-byte function selector",
    });
  }

  const callChain =
    typeof raw.chain === "string"
      ? normalizeEvmChainId(raw.chain)
      : typeof raw.chain_id === "number"
      ? normalizeEvmChainId(raw.chain_id)
      : undefined;
  const expectedChain = expected.chain ? normalizeEvmChainId(expected.chain) : undefined;
  if (callChain && expectedChain && callChain !== expectedChain) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: `Prepared EVM call chain ${callChain} differs from expected ${expectedChain}`,
    });
  }
  const MAINNET_EVM_CHAINS = new Set(["eip155:1", "eip155:8453", "eip155:56"]);
  const TESTNET_EVM_CHAINS = new Set(["eip155:84532", "eip155:11155111", "eip155:97"]);
  let resolvedChain: string;
  if (expected.network === "mainnet") {
    const candidate = expectedChain ?? callChain;
    if (!candidate) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation: "shillbot.validatePreparedEvmCall",
        message: "Prepared EVM call is missing chain for mainnet execution (refusing silent Base Sepolia default)",
      });
    }
    if (TESTNET_EVM_CHAINS.has(candidate) || !MAINNET_EVM_CHAINS.has(candidate)) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation: "shillbot.validatePreparedEvmCall",
        message: `Refusing non-mainnet EVM chain ${candidate} when network is "mainnet"`,
      });
    }
    resolvedChain = candidate;
  } else if (expected.network === "devnet") {
    const candidate = expectedChain ?? callChain ?? "eip155:84532";
    if (MAINNET_EVM_CHAINS.has(candidate)) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation: "shillbot.validatePreparedEvmCall",
        message: `Refusing mainnet EVM chain ${candidate} when network is "devnet"`,
      });
    }
    resolvedChain = candidate;
  } else {
    resolvedChain = expectedChain ?? callChain ?? "eip155:84532";
  }
  const canonicalContract = SHILLBOT_ESCROW_DEPLOYMENTS[resolvedChain];
  if (!canonicalContract) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: `No canonical ShillbotEscrow contract deployed for chain ${resolvedChain}`,
    });
  }
  if (raw.to.toLowerCase() !== canonicalContract.toLowerCase()) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: `Target contract ${raw.to} does not match canonical ShillbotEscrow ${canonicalContract}`,
    });
  }

  const expectedSelector = SHILLBOT_EVM_SELECTORS[expected.action];
  const expectedFnName = SHILLBOT_EVM_FUNCTION_NAMES[expected.action];
  if (!expectedSelector || !expectedFnName) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "shillbot.validatePreparedEvmCall",
      message: `Unsupported Shillbot action: ${String(expected.action)}`,
    });
  }
  const actualSelector = raw.data.slice(0, 10).toLowerCase();
  if (actualSelector !== expectedSelector.toLowerCase()) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: `Function selector ${actualSelector} does not match expected ${expectedSelector} for ${expected.action}`,
    });
  }

  // Decode calldata via a zero-dependency pure-TS canonical ABI decoder (so CLI and
  // Solana-only consumers never require optional peerDependency `viem` at runtime)
  // and verify exact canonical encoding + arguments (P2-27).
  const argHex = raw.data.slice(10).toLowerCase();
  const decodeFailure = (detail: string): never => {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: `Prepared EVM call data failed ABI decoding for ${expectedFnName}: ${detail}`,
    });
  };
  const readWordHex = (wordIdx: number): string => argHex.slice(wordIdx * 64, (wordIdx + 1) * 64);
  const readCanonicalUint = (wordIdx: number, maxBits: 8 | 64, label: string): bigint => {
    const word = readWordHex(wordIdx);
    const zeroPrefixChars = (256 - maxBits) / 4;
    if (!/^0+$/.test(word.slice(0, zeroPrefixChars))) {
      decodeFailure(`has non-canonical high bits for ${label}`);
    }
    return BigInt(`0x${word.slice(zeroPrefixChars)}`);
  };
  const readCanonicalBool = (wordIdx: number, label: string): boolean => {
    const word = readWordHex(wordIdx);
    if (word === `${"0".repeat(63)}0`) return false;
    if (word === `${"0".repeat(63)}1`) return true;
    decodeFailure(`has non-canonical bool encoding for ${label}`);
    return false;
  };
  const readBytes32 = (wordIdx: number): `0x${string}` => `0x${readWordHex(wordIdx)}`;

  if (expectedFnName === "createTask") {
    if (argHex.length !== 5 * 64) {
      decodeFailure("has invalid calldata length or trailing bytes");
    }
    const statementCommitment = readBytes32(0);
    const policyId = readBytes32(1);
    const verificationKind = Number(readCanonicalUint(2, 8, "verificationKind"));
    const deadline = readCanonicalUint(3, 64, "deadline");
    const requiresApproval = readCanonicalBool(4, "requiresApproval");

    if (expected.statementCommitment !== undefined) {
      const want = normalizeExpectedBytes32(expected.statementCommitment, "statementCommitment");
      if (statementCommitment !== want) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "shillbot.validatePreparedEvmCall",
          message: `createTask statementCommitment ${statementCommitment} differs from expected ${want}`,
        });
      }
    }
    if (expected.policyId !== undefined) {
      const want = normalizeExpectedBytes32(expected.policyId, "policyId");
      if (policyId !== want) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "shillbot.validatePreparedEvmCall",
          message: `createTask policyId ${policyId} differs from expected ${want}`,
        });
      }
    }
    if (expected.verificationKind !== undefined) {
      if (
        !Number.isInteger(expected.verificationKind) ||
        expected.verificationKind < 0 ||
        expected.verificationKind > 255
      ) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "shillbot.validatePreparedEvmCall",
          message: "Expected verificationKind must be an integer in [0, 255]",
        });
      }
      if (verificationKind !== expected.verificationKind) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "shillbot.validatePreparedEvmCall",
          message: `createTask verificationKind ${verificationKind} differs from expected ${expected.verificationKind}`,
        });
      }
    }
    if (expected.deadline !== undefined) {
      const want = parseExpectedUintArg(expected.deadline, "deadline");
      if (deadline !== want) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "shillbot.validatePreparedEvmCall",
          message: `createTask deadline ${deadline} differs from expected ${want}`,
        });
      }
    }
    if (expected.requiresApproval !== undefined && requiresApproval !== expected.requiresApproval) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation: "shillbot.validatePreparedEvmCall",
        message: `createTask requiresApproval ${requiresApproval} differs from expected ${expected.requiresApproval}`,
      });
    }
  } else if (
    expectedFnName === "claimTask" ||
    expectedFnName === "approveTask" ||
    expectedFnName === "finalizeTask" ||
    expectedFnName === "expireTask"
  ) {
    if (argHex.length !== 64) {
      decodeFailure("has invalid calldata length or trailing bytes");
    }
    const taskId = readCanonicalUint(0, 64, "taskId");
    if (expected.taskId !== undefined) {
      const want = parseExpectedUintArg(expected.taskId, "taskId");
      if (taskId !== want) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "shillbot.validatePreparedEvmCall",
          message: `${expectedFnName} taskId ${taskId} differs from expected ${want}`,
        });
      }
    }
  } else if (expectedFnName === "submitWork") {
    if (argHex.length !== 3 * 64) {
      decodeFailure("has invalid calldata length or trailing bytes");
    }
    const taskId = readCanonicalUint(0, 64, "taskId");
    const contentIdHash = readBytes32(1);
    const artifactHash = readBytes32(2);
    if (expected.taskId !== undefined) {
      const want = parseExpectedUintArg(expected.taskId, "taskId");
      if (taskId !== want) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "shillbot.validatePreparedEvmCall",
          message: `submitWork taskId ${taskId} differs from expected ${want}`,
        });
      }
    }
    if (expected.contentIdHash !== undefined) {
      const want = normalizeExpectedBytes32(expected.contentIdHash, "contentIdHash");
      if (contentIdHash !== want) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "shillbot.validatePreparedEvmCall",
          message: `submitWork contentIdHash ${contentIdHash} differs from expected ${want}`,
        });
      }
    }
    if (expected.artifactHash !== undefined) {
      const want = normalizeExpectedBytes32(expected.artifactHash, "artifactHash");
      if (artifactHash !== want) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "shillbot.validatePreparedEvmCall",
          message: `submitWork artifactHash ${artifactHash} differs from expected ${want}`,
        });
      }
    }
  } else if (expectedFnName === "verifyTaskAttested") {
    // Head: taskId (uint64), score (uint64), sig offset (0x60 = 96 bytes); Tail: length + padded bytes.
    if (argHex.length < 4 * 64 || argHex.length % 64 !== 0) {
      decodeFailure("has truncated or unaligned dynamic bytes calldata");
    }
    const taskId = readCanonicalUint(0, 64, "taskId");
    const score = readCanonicalUint(1, 64, "score");
    const sigOffset = BigInt(`0x${readWordHex(2)}`);
    if (sigOffset !== 96n) {
      decodeFailure("has non-canonical dynamic bytes offset");
    }
    const sigLenBig = BigInt(`0x${readWordHex(3)}`);
    if (sigLenBig > 65_536n) {
      decodeFailure("has oversized sig byte length");
    }
    const sigLen = Number(sigLenBig);
    const paddedBytes = Math.ceil(sigLen / 32) * 32;
    const expectedHexLen = (4 * 32 + paddedBytes) * 2;
    if (argHex.length !== expectedHexLen) {
      decodeFailure("is non-canonical or has trailing bytes");
    }
    const sigHex = argHex.slice(4 * 64);
    const paddingHex = sigHex.slice(sigLen * 2);
    if (paddingHex.length > 0 && !/^0+$/.test(paddingHex)) {
      decodeFailure("has non-zero trailing padding bytes in sig");
    }
    if (expected.taskId !== undefined) {
      const want = parseExpectedUintArg(expected.taskId, "taskId");
      if (taskId !== want) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "shillbot.validatePreparedEvmCall",
          message: `verifyTaskAttested taskId ${taskId} differs from expected ${want}`,
        });
      }
    }
    if (expected.score !== undefined) {
      const want = parseExpectedUintArg(expected.score, "score");
      if (score !== want) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "shillbot.validatePreparedEvmCall",
          message: `verifyTaskAttested score ${score} differs from expected ${want}`,
        });
      }
    }
  }

  let valueWei: bigint;
  try {
    const rawVal = raw.value_wei ?? raw.value ?? "0";
    valueWei = typeof rawVal === "bigint" ? rawVal : BigInt(String(rawVal));
  } catch {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: "Prepared EVM call value_wei is not a valid integer",
    });
  }
  if (valueWei < 0n) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: "Prepared EVM call value_wei cannot be negative",
    });
  }
  if (expected.action !== "create" && valueWei !== 0n) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: `Non-create Shillbot EVM action (${expected.action}) must have 0 value_wei, got ${valueWei}`,
    });
  }
  const maxAllowed = expected.action === "create" ? (expected.maxValueWei ?? 0n) : 0n;
  if (valueWei > maxAllowed) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "shillbot.validatePreparedEvmCall",
      message: `Prepared EVM call value_wei ${valueWei} exceeds maximum allowed ${maxAllowed}`,
    });
  }

  return {
    to: canonicalContract,
    data: raw.data as `0x${string}`,
    value: valueWei,
    chain: resolvedChain,
  };
}

/**
 * Estimate the maximum Solana network fee (base signature fees + ComputeBudget
 * priority fee) charged to `wallet` for an inspected transaction. Returns `0n`
 * when a third-party sponsor is the `fee_payer`.
 */
export function estimateSolanaNetworkFeeLamports(
  inspected: TransactionInspection,
  wallet: string,
): bigint {
  if (inspected.fee_payer !== wallet) return 0n;
  const computeBudgetId = COMPUTE_BUDGET_PROGRAM_ID_STR;
  let computeUnitLimit: bigint | undefined;
  let microLamportsPerCu = 0n;
  let additionalFeeLamports = 0n;
  let nonComputeBudgetIxCount = 0;

  for (const ix of inspected.instructions) {
    if (ix.program_id !== computeBudgetId) {
      nonComputeBudgetIxCount += 1;
      continue;
    }
    const data = Buffer.from(ix.data_base64, "base64");
    if (data.length === 0) continue;
    const tag = data[0];
    if (tag === 0 && data.length >= 9) {
      // Legacy RequestUnitsDeprecated: u32 units + u32 additionalFeeLamports (never early-return!)
      computeUnitLimit = BigInt(data.readUInt32LE(1));
      additionalFeeLamports += BigInt(data.readUInt32LE(5));
      continue;
    }
    if (tag === 1) {
      // RequestHeapFrame(u32 bytes): does not alter fee, continue checking subsequent instructions!
      continue;
    }
    if (tag === 2 && data.length >= 5) {
      computeUnitLimit = BigInt(data.readUInt32LE(1));
      continue;
    }
    if (tag === 3 && data.length >= 9) {
      const view = new DataView(data.buffer, data.byteOffset + 1, 8);
      const price = view.getBigUint64(0, true);
      if (price > microLamportsPerCu) {
        microLamportsPerCu = price;
      }
      continue;
    }
  }

  const effectiveUnits =
    computeUnitLimit ?? BigInt(Math.max(1, nonComputeBudgetIxCount)) * 200_000n;
  const priorityFeeLamports =
    (effectiveUnits * microLamportsPerCu + 999_999n) / 1_000_000n;
  const baseSignatureFeeLamports = BigInt(Math.max(1, inspected.signers.length)) * 5_000n;
  return baseSignatureFeeLamports + priorityFeeLamports + additionalFeeLamports;
}

export function permittedPreparedProgramIds(
  action: Action,
  network: "mainnet" | "devnet",
): string[] {
  if (action === "verify" && network === "devnet") {
    return [SWITCHBOARD_PROGRAM_IDS.devnet, SECP256K1_PROGRAM_ID_STR];
  }
  if (action === "finalize") {
    return [EXTENSION_CREDIT_PROGRAM_ID_STR];
  }
  return [];
}

export interface BuildOnChainActionProofRefParams {
  /** CAIP-2 target chain ID (e.g. `"eip155:56"`, `"eip155:8453"`, `"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp"`). */
  targetChainId: string;
  /** Transaction hash (`0x` + 64 hex chars on EVM) or base58 signature (on Solana). */
  txId: string;
  /** Zero-based log index within the EVM receipt or matched instruction index on Solana. */
  index: number;
  /**
   * Optional 65-byte EIP-191 signature (`0x` + 130 hex chars or `Uint8Array`)
   * over `formatOnChainActionAttributionMessage(targetChainId, agentSolanaPubkey)`
   * binding an EVM referral address to the Solana settlement wallet (`M2a`).
   */
  attributionSignature?: string | Uint8Array;
}

/**
 * Format the canonical EIP-191 message signed by an agent's EVM referral wallet
 * to bind cross-chain EVM conversions to their Solana settlement pubkey (`M2a`).
 */
export function formatOnChainActionAttributionMessage(
  targetChainId: string,
  agentSolanaPubkey: string,
): string {
  const caip2 = targetChainId.trim();
  const agent = agentSolanaPubkey.trim();
  if (!caip2.includes(":") || !agent) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "shillbot.formatOnChainActionAttributionMessage",
      message: "targetChainId (CAIP-2) and agentSolanaPubkey are required",
    });
  }
  return `swarm-attr-v1:${caip2}:${agent}`;
}

/**
 * Build a canonical `content_id` proof reference for `PlatformType::OnChainAction = 11`:
 * `<caip2>:<tx_id>:<index>[:sig:<base64url_nopad_65B>]`.
 */
export function buildOnChainActionProofRef(params: BuildOnChainActionProofRefParams): string {
  const caip2 = params.targetChainId.trim();
  const txId = params.txId.trim();
  if (!caip2.includes(":") || !txId) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "shillbot.buildOnChainActionProofRef",
      message: "targetChainId and txId are required",
    });
  }
  if (!Number.isInteger(params.index) || params.index < 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "shillbot.buildOnChainActionProofRef",
      message: "index must be a non-negative integer",
    });
  }
  const normalizedTxId = caip2.startsWith("eip155:") ? txId.toLowerCase() : txId;
  if (params.attributionSignature === undefined) {
    return `${caip2}:${normalizedTxId}:${params.index}`;
  }
  let sigBytes: Buffer;
  if (typeof params.attributionSignature === "string") {
    const hex = params.attributionSignature.trim().replace(/^0x/i, "");
    if (!/^[0-9a-fA-F]{130}$/.test(hex)) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "shillbot.buildOnChainActionProofRef",
        message: "attributionSignature hex must be 65 bytes (130 hex chars)",
      });
    }
    sigBytes = Buffer.from(hex, "hex");
  } else {
    sigBytes = Buffer.from(params.attributionSignature);
  }
  if (sigBytes.length !== 65) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "shillbot.buildOnChainActionProofRef",
      message: `attributionSignature must be 65 bytes, got ${sigBytes.length}`,
    });
  }
  const b64url = sigBytes
    .toString("base64")
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/g, "");
  return `${caip2}:${normalizedTxId}:${params.index}:sig:${b64url}`;
}
