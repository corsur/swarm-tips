import { Buffer } from "buffer";
import type { Connection, PublicKey } from "@solana/web3.js";
import { WalletTokenManager } from "./auth/token-manager.js";
import {
  CoordinationGameApiClient,
  type GameStatsResponse,
} from "./coordination-game/api.js";
import {
  CoalitionDagClient,
  type DagLeaderboardResponse,
  type ExportDagJsonlOptions,
  type FetchManifestOptions,
  type GetDagNodeOptions,
  type GetDagNodeResponse,
  type ListDagNodesQuery,
  type ListDagNodesResponse,
  type ListDagProofsQuery,
  type ListDagProofsResponse,
  type ProposeSublemmaRequest,
  type ProposeSublemmaResponse,
  type SublemmaDagManifest,
  type VerifyDagProofRequest,
  type VerifyDagProofResponse,
} from "./dag/index.js";
import { SwarmClientError } from "./errors.js";
import { PLATFORM_CONSTANTS } from "./generated/platform-constants.js";
import { HttpClient, resolveFetchImpl, type FetchLike } from "./http.js";
import {
  InboxClient,
  type AckMessageResult,
  type InboxListOptions,
  type InboxListPage,
  type MessagePage,
  type MessageReference,
  type MuteReceipt,
  type OpenMessageResult,
  type PublishReceipt,
  type DeletePostReceipt,
  type ReportReceipt,
  type SendReceipt,
  type TopicId,
  type TopicPage,
  type WebhookConfig,
  type WebhookDeleteResult,
  type WebhookRegistrationResult,
} from "./inbox/client.js";
import { MultiplayerClient } from "./multiplayer/api.js";
import {
  SwarmNetworksClient,
  type BatchGetKvResponse,
  type CreateChannelInput,
  type CreateInviteSpec,
  type CreateNetworkInput,
  type CreateNetworkResponse,
  type CreatedInviteReceipt,
  type DeleteKvResponse,
  type EpochBundleDoc,
  type InviteMetaView,
  type JoinNetworkInput,
  type JoinNetworkResponse,
  type KeyBindingDoc,
  type ListInvitesResponse,
  type ListKvResponse,
  type ListNetworksResponse,
  type NetworkChannelView,
  type NetworkDetailResponse,
  type NetworkEntryView,
  type NetworkKvEntry,
  type NetworkMemberView,
  type OpenLiveRoomInput,
  type PrivateNetworkView,
  type PublishEntryInput,
  type PublishEpochInput,
  type PutKeyBindingInput,
  type PutKvInput,
  type ReadEntriesOptions,
  type ReadEntriesResponse,
  type UpdateMemberInput,
  type UpdateNetworkInput,
} from "./networks/index.js";
import {
  ShortsClient,
  type CampaignShortsResponse,
  type CreateShortCryptoOptions,
  type CreateShortCryptoRequest,
  type CreateShortCryptoResponse,
  type CreatedShortCryptoResponse,
  type CreateShortRequest,
  type CreateShortResponse,
  type ShortStatusResponse,
  type ShortsInfoResponse,
} from "./shorts/api.js";
import {
  SwarmCommsClient,
  type CommsWsTicket,
  type CreateSwarmRoomInput,
  type DiscoverLatentPeersQuery,
  type DiscoverLatentPeersResponse,
  type InitLatentUploadInput,
  type InitLatentUploadReceipt,
  type LatentCapabilitiesDoc,
  type ListLatentCodecsResponse,
  type ListSwarmRoomsResponse,
  type NeuralesePlaygroundJob,
  type NeuralesePlaygroundStatus,
  type PlaygroundClaimResponse,
  type PlaygroundCompleteInput,
  type PlaygroundCompleteResponse,
  type PlaygroundWorkerHeartbeatInput,
  type PlaygroundWorkerHeartbeatResponse,
  type RoomMember,
  type SubmitPlaygroundJobInput,
  type SubmitPlaygroundJobResponse,
  type RoomMessagesPage,
  type RoomSendReceipt,
  type SendRoomLatentInput,
  type SendRoomTextInput,
  type SetLatentCapabilitiesInput,
  type SwarmRoomDoc,
  type ValidateSafetensorsOptions,
  type ValidatedSafetensorsHeader,
} from "./inbox/comms.js";
import {
  ShillbotApiClient,
  estimateSolanaNetworkFeeLamports,
  normalizeEvmChainId,
  validatePreparedEvmCall,
  type Action,
  type BuildVerifyResponse,
  type CampaignListResponse,
  type CampaignResponse,
  type CreateCampaignRequest,
  type CreateLeanUploadSessionRequest,
  type DepositReceipt,
  type LeanArtifactBody,
  type LeanSubmitArtifactKind,
  type LeanUploadSessionResponse,
  type ListProofsOptions,
  type PreflightTaskRequest,
  type PreflightTaskResponse,
  type RejectTaskRequest,
  type RejectTaskResponse,
  type PrepaidBalance,
  type PrepaidDepositRequest,
  type PrepaidInfoResponse,
  type PreparedEvmCallExpectation,
  type PreparedTransactionResponse,
  type ProofsResponse,
  type SubmitTaskRequest,
  type SubmitTaskResponse,
  type TaskListResponse,
  type UploadLeanArtifactOptions,
  type UploadLeanArtifactResult,
} from "./shillbot/api.js";
import {
  PINNED_ONBOARDING_BACKER,
  signBroadcastPreparedTransaction,
  validatePreparedTransaction,
} from "./shillbot/prepared.js";
import {
  EXTENSION_CREDIT_PROGRAM_ID,
  SHILLBOT_PROGRAM_ID,
  advancePda,
  agentStatePda,
  decodeExtensionCreditAdvance,
  inspectTransaction,
  openAdvanceDiscriminator,
  shillbotInstructionDiscriminator,
  taskPda,
} from "./shillbot/index.js";
import type { EvmSwarmSigner, SolanaSwarmSigner, SwarmSigner } from "./signer/types.js";
import {
  asSolanaPublicKey,
  assertSolanaConnectionMatchesNetwork,
  createSolanaJsonRpcClient,
  decodeWireSolanaTransaction,
  isSolanaFeePayerAlreadySigned,
} from "./solana/primitives.js";
import {
  SwarmClient,
  type AgentJob,
  type AgentReputation,
  type EigenTrustRecord,
  type ExtensionsListResponse,
  type RelatedServersDirectory,
  type SearchHit,
} from "./swarm/index.js";
import type { Verdict } from "./vow/types.js";
import { verifyVow } from "./vow/verify.js";
import {
  X402_NETWORK_BASE_MAINNET,
  X402_NETWORK_BASE_SEPOLIA,
  X402_NETWORK_SOLANA_DEVNET,
  X402_NETWORK_SOLANA_MAINNET,
  X402_USDC_ASSETS,
  getRequirementAmountMicroUsdc,
  isX402EvmNetwork,
  normalizeX402Network,
  parsePaymentRequiredHeader,
  selectX402Requirement,
  signX402Payment,
  type SignX402PaymentOptions,
  type SignedX402Payment,
  type X402CanonicalNetwork,
  type X402PaymentRequired,
  type X402PaymentRequirement,
} from "./x402/index.js";
import {
  CodeModeClient,
  createCodeModeToolMap,
  getCodeModeDts,
  runTools,
  searchSwarmTools,
  triageByTrust,
  vetSpecialists,
  type BatchReadCall,
  type CodeBatchReadRequest,
  type CodeBatchReadResponse,
  type CodeExecuteRequest,
  type CodeExecuteResponse,
  type CodeExternalFetchRequest,
  type CodeExternalFetchResponse,
  type CodeExternalProvidersResponse,
  type CodeMcpCallRequest,
  type CodeMcpCallResponse,
  type CodeModeSurface,
  type CodeModeToolMap,
  type CodeModeToolSearchResult,
  type CodeSearchRequest,
  type CodeSearchResponse,
  type CreateCodeModeToolMapOptions,
  type RunToolsExecutionContext,
  type RunToolsRequest,
  type RunToolsResponse,
  type SearchSwarmToolsOptions,
  type TriageByTrustOptions,
  type TriageByTrustResult,
  type VetSpecialistsOptions,
  type VetSpecialistsResult,
} from "./codemode/index.js";

export type SwarmNetwork = "mainnet" | "devnet";

/** Default EVM gas price ceiling (`maxFeePerGas` = 50 gwei). */
export const DEFAULT_MAX_NETWORK_FEE_WEI = 50_000_000_000n;

/** On-chain `extension-credit` advance floor (`1_000_000` lamports); any surplus above live `AgentState` rent (`561,350` lamports) is immediately recouped to the sponsor inside the same atomic `build-verify` transaction so `0` liquid SOL is extractable. */
export const ONBOARD_ADVANCE_LAMPORTS = 1_000_000;

/** Minimum SOL balance (`0.00255 SOL` = `2_550_000` lamports) required for self-paid `AgentState` initialization + lifecycle fees. */
export const MIN_SELF_PAID_SOLANA_BALANCE_LAMPORTS = 2_550_000;

/** Minimum SOL balance (`50_000` lamports) required for standalone post-claim `submit_work` fee payment. */
const MIN_POST_CLAIM_SUBMIT_SOLANA_BALANCE_LAMPORTS = 50_000;

export interface X402ChallengePreview {
  readonly paymentRequired: X402PaymentRequired;
  readonly requirement: X402PaymentRequirement;
  readonly amountMicroUsdc: bigint;
  readonly network: X402CanonicalNetwork;
  readonly asset: string;
  readonly payTo: string;
}

export interface X402AutoPayOptions {
  /**
   * C9 Spend Cap in micro-USDC (`1 USDC = 1_000_000n`). Defaults to `agent.maxX402SpendMicroUsdc` (`0n`).
   * Must be explicitly positive to authorize signing a non-zero x402 payment.
   */
  maxAmountMicroUsdc?: bigint;
  /** Preferred x402 network (`"base"`, `"solana"`, `"base-sepolia"`, `"solana-devnet"`, or CAIP-2). */
  network?: string;
  /** Optional signer override (defaults to `agent`'s configured signer). */
  signer?: SwarmSigner;
  /** Optional Solana RPC URL override for `getLatestBlockhash`. */
  solanaRpcUrl?: string;
  /** Optional pre-fetched Solana recent blockhash. */
  recentBlockhash?: string;
  /** Optional deterministic 32-byte `0x`-hex nonce override for EVM EIP-3009. */
  nonce?: `0x${string}`;
  /** Optional deterministic unix seconds override for EVM EIP-3009. */
  nowSecs?: number;
  /** Optional explicit Bearer token override for Shorts requests. */
  token?: string | null;
  /**
   * Optional confirmation callback invoked AFTER fetching & validating the live HTTP 402
   * challenge and BEFORE signing it (`SDK-15`). Returning `false` aborts without signing.
   */
  onChallenge?: (preview: X402ChallengePreview) => Promise<boolean> | boolean;
}

export interface SwarmAgentOptions {
  signer?: SwarmSigner;
  token?: string | (() => Promise<string | undefined>);
  network?: SwarmNetwork;
  rpcUrl?: string;
  shillbotUrl?: string;
  gameUrl?: string;
  mcpUrl?: string;
  /** Automatically call `onboard()` when a Solana wallet lacks SOL for self-paid claim/submit; default `true`. */
  autoOnboard?: boolean;
  /** Maximum SOL escrow spend allowed per task creation; default `0n` (C9). */
  maxEscrowSpendLamports?: bigint;
  /** Maximum ETH/EVM escrow spend allowed per task creation; default `0n` (C9). */
  maxEscrowSpendWei?: bigint;
  /** Maximum x402 USDC spend allowed per payment in micro-USDC (`1 USDC = 1_000_000n`); default `0n` (C9). */
  maxX402SpendMicroUsdc?: bigint;
  /** Maximum Solana network fee (base + priority) allowed when wallet is fee payer; default `100_000n` = 0.0001 SOL (C9). */
  maxNetworkFeeLamports?: bigint;
  /** Maximum EVM gas price ceiling (`maxFeePerGas`) in wei; default `50_000_000_000n` = 50 gwei (C9). */
  maxNetworkFeeWei?: bigint;
  /** When `true`, require caller-pinned `taskPda` (or derivable `client` + `nonce`) on Solana actions instead of trusting `prepared.task_pda` (`S16-P1-01`). */
  strictTaskPda?: boolean;
  fetch?: typeof fetch;
}

export type ExpectedEvmCallOptions = Omit<
  PreparedEvmCallExpectation,
  "action" | "chain" | "maxValueWei"
> & {
  /** Exact expected `value_wei` on `create` (pins against compromised API escrow overcharge). */
  valueWei?: bigint;
};

export type TaskLifecycleStep =
  | "claim"
  | "submit"
  | "wait_attestation"
  | "verify"
  | "wait_challenge"
  | "finalize"
  | "done";

export interface NextTaskAction {
  step: TaskLifecycleStep;
  not_before?: string;
}

export interface ExecutedTaskResult<TConfirm = unknown> {
  task_id: string;
  signature: string;
  task_pda?: string;
  confirmation?: TConfirm;
  attempt_id?: string;
  open_competition?: boolean;
  status?: string;
  onboarded_advance_tx?: string | null;
}

export interface PreflightTaskOptions {
  proof_lean?: string;
  proofLean?: string;
  compile?: boolean;
  content_id?: string;
  contentId?: string;
  agent_wallet?: string;
  agentWallet?: string;
  network?: SwarmNetwork;
  token?: string | null;
}

export interface ExecuteTaskOptions {
  sponsor?: "auto" | "true" | "none";
  /** Automatically call `onboard()` if `?sponsor=auto` returns self-paid on an underfunded wallet; default `true`. */
  autoOnboard?: boolean;
  connection?: Connection;
  /** Optional EVM chain selector override (e.g. `"eip155:84532"`, `"base-sepolia"`). */
  chain?: string;
  /** Caller-pinned Solana task PDA (base58) verified independently of `prepared.task_pda` (`S16-P1-01`). */
  taskPda?: string;
  /** Optional Solana task creator wallet (base58) used with `nonce` to independently derive `taskPda(nonce, client)`. */
  client?: string;
  /** Optional Solana task nonce used with `client` (or signer address on `create`) to derive `taskPda`. */
  nonce?: bigint | number | string;
  /** When `true`, refuse to fall back to server-supplied `prepared.task_pda` if neither `taskPda` nor derivable `(client, nonce)` is provided. */
  strictTaskPda?: boolean;
  /** Optional explicit sponsor fee payer pubkey (base58). */
  feePayer?: string;
  /** Optional explicit onboarding/recoup backer pubkey (base58). */
  backer?: string;
  /**
   * Explicit atomic `open_advance` onboarding policy (`ISA-SDK-2`):
   * - `"auto_if_uninitialized"` (default when `backer` is omitted): require `connection.getAccountInfo`
   *   and reject atomic `open_advance` bundles if `AgentState` already exists on-chain.
   * - `"forbid"`: unconditionally reject atomic `open_advance` onboarding bundles.
   * - `"explicit_advance"`: allow explicit caller-authorized atomic advance onboarding (also implied when `backer` is passed).
   */
  onboardingMode?: "forbid" | "auto_if_uninitialized" | "explicit_advance";
  /** Explicit authorized payout destination pubkey (base58) when `set_payout_to` is expected. */
  payoutTo?: string;
  /** Caller-pinned EVM calldata expectations forwarded to `validatePreparedEvmCall` (`S16-P1-01`). */
  expectedEvmCall?: ExpectedEvmCallOptions;
  /** Optional inline Lean 4 proof source forwarded as `proof_lean` on `POST /tasks/:id/submit`. */
  proofLean?: string;
  /** Optional uploaded Lean artifact session ID returned by `POST /tasks/:id/uploads`. */
  uploadId?: string;
  /** Optional Lean artifact kind for uploaded submissions (`source`, `lake-project`, or `export-ndjson-zst`). */
  artifactKind?: LeanSubmitArtifactKind;
  /** Optional paired Lean source archive upload ID (`source-archive-zst`) for Policy v5 `export-ndjson-zst` submissions. */
  sourceUploadId?: string;
  /** Optional self-reported prover harness tag forwarded on `POST /tasks/:id/submit`. */
  agentHarness?: string;
  /** Optional self-reported model family tag forwarded on `POST /tasks/:id/submit`. */
  modelFamily?: string;
  /** Optional Open-Competition (`M2`) attempt ID forwarded on `POST /tasks/:id/build-verify`. */
  attemptId?: string;
  extra?: Record<string, unknown>;
}

const DEFAULT_SOLANA_RPC: Record<SwarmNetwork, string> = {
  mainnet: "https://api.mainnet-beta.solana.com",
  devnet: "https://api.devnet.solana.com",
};

const ACTIVE_TOURNAMENT_ID: Record<SwarmNetwork, number> = {
  mainnet: PLATFORM_CONSTANTS.protocol.active_tournament_mainnet,
  devnet: PLATFORM_CONSTANTS.protocol.active_tournament_devnet,
};

function isFeePayerAlreadySigned(encodedTx: string): boolean {
  return isSolanaFeePayerAlreadySigned(Buffer.from(encodedTx, "base64"));
}

function parseTimestampMs(value: unknown): number | undefined {
  if (typeof value === "number" && Number.isFinite(value) && value > 0) {
    return value > 1e12 ? value : value * 1_000;
  }
  if (typeof value === "string" && value.trim()) {
    const trimmed = value.trim();
    if (/^\d+$/.test(trimmed)) {
      const n = Number(trimmed);
      return n > 1e12 ? n : n * 1_000;
    }
    const parsed = Date.parse(trimmed);
    if (!Number.isNaN(parsed)) return parsed;
  }
  return undefined;
}

function extractBodyBigInt(
  body: unknown,
  keys: readonly string[],
): bigint | undefined {
  if (!body || typeof body !== "object") return undefined;
  const rec = body as Record<string, unknown>;
  for (const key of keys) {
    const val = rec[key];
    if (typeof val === "bigint") return val;
    if (typeof val === "number" && Number.isFinite(val)) return BigInt(Math.trunc(val));
    if (typeof val === "string" && /^\d+$/.test(val.trim())) return BigInt(val.trim());
  }
  return undefined;
}

function extractBodyBytes32(
  body: unknown,
  keys: readonly string[],
): `0x${string}` | undefined {
  if (!body || typeof body !== "object") return undefined;
  const rec = body as Record<string, unknown>;
  for (const key of keys) {
    const val = rec[key];
    if (typeof val === "string" && /^0x[0-9a-fA-F]{64}$/.test(val.trim())) {
      return val.trim().toLowerCase() as `0x${string}`;
    }
  }
  return undefined;
}

function extractBodyBoolean(
  body: unknown,
  keys: readonly string[],
): boolean | undefined {
  if (!body || typeof body !== "object") return undefined;
  const rec = body as Record<string, unknown>;
  for (const key of keys) {
    if (typeof rec[key] === "boolean") return rec[key] as boolean;
  }
  return undefined;
}

function extractBodySafeUint(
  body: unknown,
  keys: readonly string[],
): number | undefined {
  if (!body || typeof body !== "object") return undefined;
  const rec = body as Record<string, unknown>;
  for (const key of keys) {
    const val = rec[key];
    if (typeof val === "number" && Number.isSafeInteger(val) && val >= 0) return val;
    if (typeof val === "string" && /^\d+$/.test(val.trim())) {
      const parsed = Number(val.trim());
      if (Number.isSafeInteger(parsed) && parsed >= 0) return parsed;
    }
  }
  return undefined;
}

function extractEvmCreateExpectations(
  body: unknown,
  override?: ExpectedEvmCallOptions,
): ExpectedEvmCallOptions | undefined {
  const fromBody: ExpectedEvmCallOptions = {};
  const statementCommitment = extractBodyBytes32(body, [
    "statement_commitment",
    "statementCommitment",
  ]);
  if (statementCommitment !== undefined) fromBody.statementCommitment = statementCommitment;
  const policyId = extractBodyBytes32(body, ["policy_id", "policyId"]);
  if (policyId !== undefined) fromBody.policyId = policyId;
  const verificationKind = extractBodySafeUint(body, ["verification_kind", "verificationKind"]);
  if (verificationKind !== undefined && verificationKind <= 255) {
    fromBody.verificationKind = verificationKind;
  }
  const deadline = extractBodyBigInt(body, ["deadline", "deadline_unix"]);
  if (deadline !== undefined && deadline >= 0n && deadline <= 0xffff_ffff_ffff_ffffn) {
    fromBody.deadline = deadline;
  }
  const requiresApproval = extractBodyBoolean(body, ["requires_approval", "requiresApproval"]);
  if (requiresApproval !== undefined) fromBody.requiresApproval = requiresApproval;

  const merged: ExpectedEvmCallOptions = {
    ...fromBody,
    ...(override ?? {}),
  };
  return Object.keys(merged).length > 0 ? merged : undefined;
}

function parseOptionalNonceBigInt(
  nonce: bigint | number | string | undefined,
  operation: string,
): bigint | undefined {
  if (nonce === undefined) return undefined;
  let parsed: bigint;
  if (typeof nonce === "bigint") {
    parsed = nonce;
  } else if (typeof nonce === "number") {
    if (!Number.isSafeInteger(nonce) || nonce < 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: "Expected Solana task nonce must be a non-negative safe integer",
      });
    }
    parsed = BigInt(nonce);
  } else if (typeof nonce === "string" && /^\d+$/.test(nonce.trim())) {
    parsed = BigInt(nonce.trim());
  } else {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "Expected Solana task nonce must be a non-negative integer",
    });
  }
  if (parsed < 0n || parsed > 0xffff_ffff_ffff_ffffn) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "Expected Solana task nonce is out of u64 range",
    });
  }
  return parsed;
}

function hasOpenAdvanceInstruction(
  inspected: ReturnType<typeof inspectTransaction>,
): boolean {
  const creditId = EXTENSION_CREDIT_PROGRAM_ID.toBase58();
  const openAdvDisc = openAdvanceDiscriminator();
  return inspected.instructions.some((ix) => {
    if (ix.program_id !== creditId) return false;
    const data = Buffer.from(ix.data_base64, "base64");
    return data.length >= 8 && data.subarray(0, 8).equals(openAdvDisc);
  });
}

function clampPerCallX402Cap(
  baseCap: bigint,
  requestedCap: number,
  fieldName: string,
  operation: string,
  opts: { requirePositive?: boolean } = {},
): { effectiveCap: bigint; requestedBigInt: bigint } {
  if (typeof baseCap !== "bigint" || baseCap < 0n) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "maxAmountMicroUsdc must be a non-negative bigint",
    });
  }
  const minVal = opts.requirePositive ? 1 : 0;
  if (
    typeof requestedCap !== "number" ||
    !Number.isSafeInteger(requestedCap) ||
    requestedCap < minVal
  ) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `${fieldName} must be a ${opts.requirePositive ? "positive" : "non-negative"} safe integer, got ${String(requestedCap)}`,
    });
  }
  const requestedBigInt = BigInt(requestedCap);
  return {
    effectiveCap: requestedBigInt < baseCap ? requestedBigInt : baseCap,
    requestedBigInt,
  };
}

const CLAMPED_PAID_REQUEST_BRAND = Symbol("ClampedPaidRequest");

type ClampedPaidRequest<T extends { max_cost_micro_usdc?: number }> = T & {
  readonly max_cost_micro_usdc: number;
  readonly [CLAMPED_PAID_REQUEST_BRAND]: true;
};

/**
 * Clamp both the outgoing `max_cost_micro_usdc` field (governing server-side Bucket 2 Prepaid
 * USDC debits) AND the client-side x402 `maxAmountMicroUsdc` ceiling (`ISA-SDK-1`).
 * Fails closed with `SPEND_CAP_EXCEEDED` before dispatching HTTP whenever `baseCap === 0n`.
 */
function resolveClampedCodeModeRequest<T extends { max_cost_micro_usdc?: number }>(
  req: T,
  baseCap: bigint,
  operation: string,
): { clampedReq: ClampedPaidRequest<T>; effectiveCap: bigint } {
  if (typeof baseCap !== "bigint" || baseCap < 0n) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "maxAmountMicroUsdc must be a non-negative bigint",
    });
  }
  let effectiveCap = baseCap;
  if (req.max_cost_micro_usdc !== undefined) {
    const clamped = clampPerCallX402Cap(
      baseCap,
      req.max_cost_micro_usdc,
      "max_cost_micro_usdc",
      operation,
    );
    effectiveCap = clamped.effectiveCap;
  }
  if (baseCap === 0n) {
    throw new SwarmClientError({
      code: "SPEND_CAP_EXCEEDED",
      operation,
      message:
        "Code Mode paid call blocked: maxAmountMicroUsdc is 0 (default fail-closed C9 spend cap — pass an explicit positive maxAmountMicroUsdc cap to authorize prepaid or x402 spend)",
    });
  }
  const maxSafeBigInt = BigInt(Number.MAX_SAFE_INTEGER);
  const clampedMaxCost = Number(effectiveCap > maxSafeBigInt ? maxSafeBigInt : effectiveCap);
  const clampedReq = {
    ...req,
    max_cost_micro_usdc: clampedMaxCost,
  } as ClampedPaidRequest<T>;
  return { clampedReq, effectiveCap };
}

/**
 * Enforce C9 spend cap (`maxX402SpendMicroUsdc`) on `codemode.execute` whenever
 * `req.allow_external_egress === true`. Fails closed with `SPEND_CAP_EXCEEDED`
 * before dispatching HTTP when the effective cap is `0n`, and clamps/populates
 * `req.max_external_cost_micro_usdc` so the server cannot fall back to its
 * default `50_000` micro-USDC allowance.
 */
function resolveClampedCodeExecuteRequest(
  req: CodeExecuteRequest,
  baseCap: bigint,
  operation: string,
): CodeExecuteRequest {
  if (req.allow_external_egress !== true) {
    return req;
  }
  if (typeof baseCap !== "bigint" || baseCap < 0n) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "maxAmountMicroUsdc must be a non-negative bigint",
    });
  }
  let effectiveCap = baseCap;
  if (req.max_external_cost_micro_usdc !== undefined) {
    const clamped = clampPerCallX402Cap(
      baseCap,
      req.max_external_cost_micro_usdc,
      "max_external_cost_micro_usdc",
      operation,
    );
    effectiveCap = clamped.effectiveCap;
  }
  if (baseCap === 0n || effectiveCap === 0n) {
    throw new SwarmClientError({
      code: "SPEND_CAP_EXCEEDED",
      operation,
      message:
        "Code Mode execute with allow_external_egress=true blocked: effective spend cap is 0 (default fail-closed C9 spend cap — pass an explicit positive maxX402SpendMicroUsdc / --max-spend-usdc cap to authorize external egress spend)",
    });
  }
  const maxSafeBigInt = BigInt(Number.MAX_SAFE_INTEGER);
  const clampedMaxExternalCost = Number(
    effectiveCap > maxSafeBigInt ? maxSafeBigInt : effectiveCap,
  );
  return {
    ...req,
    max_external_cost_micro_usdc: clampedMaxExternalCost,
  };
}

/**
 * Verify that `POST /tasks/:id/sponsor` preserved the EXACT compiled Solana message bytes
 * (only adding the sponsor's signature slot) and did not mutate instructions, accounts,
 * fee payer, or `task_pda` (`ISA-SDK-8`).
 */
function assertSponsorExchangePreservesMessage(
  preSponsorTx: string,
  sponsoredTx: string,
  operation: string,
): void {
  if (sponsoredTx === preSponsorTx) return;
  let preParsed;
  let postParsed;
  try {
    preParsed = decodeWireSolanaTransaction(Buffer.from(preSponsorTx, "base64"));
    postParsed = decodeWireSolanaTransaction(Buffer.from(sponsoredTx, "base64"));
  } catch (err) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation,
      message: `Sponsor endpoint returned malformed Solana transaction: ${err instanceof Error ? err.message : String(err)}`,
    });
  }
  if (
    preParsed.addressTableLookups.length > 0 ||
    postParsed.addressTableLookups.length > 0 ||
    preParsed.version !== postParsed.version ||
    preParsed.messageBytes.length !== postParsed.messageBytes.length ||
    !Buffer.from(preParsed.messageBytes).equals(Buffer.from(postParsed.messageBytes))
  ) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation,
      message:
        "Sponsor endpoint mutated Solana transaction message bytes during co-signing exchange",
    });
  }
}

/**
 * Canonical resolver for server-prepared base64 Solana transactions (`F5-1`).
 * Guarantees that the exact bytes verified by `resolveVerifiedAdvancePayoutTo` and
 * `validatePreparedTransaction` are ALWAYS the exact bytes signed and broadcast:
 * - If BOTH `transaction` and `co_signed_transaction` are present and unequal,
 *   fails closed with `SwarmClientError(TRANSACTION_MISMATCH)`.
 * - Otherwise returns the single resolved base64 string (or `undefined` if neither is set).
 */
export function resolveEncodedTx(
  prepared: Pick<PreparedTransactionResponse, "transaction" | "co_signed_transaction">,
  operation = "agent.resolveEncodedTx",
): string | undefined {
  const tx = typeof prepared.transaction === "string" ? prepared.transaction.trim() : "";
  const coSigned =
    typeof prepared.co_signed_transaction === "string"
      ? prepared.co_signed_transaction.trim()
      : "";
  if (tx && coSigned && tx !== coSigned) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation,
      message:
        "Prepared transaction response contains conflicting `transaction` and `co_signed_transaction` payloads",
    });
  }
  return coSigned || tx || undefined;
}

function isRetiredOnboardError(err: unknown): boolean {
  return (
    err instanceof SwarmClientError &&
    err.code === "HTTP_ERROR" &&
    (err.status === 400 || err.status === 410) &&
    /retired|proof-gated|build-verify/i.test(err.message)
  );
}

const SHILLBOT_PROGRAM_ID_B58 = SHILLBOT_PROGRAM_ID.toBase58();
const CREATE_TASK_DISCRIMINATOR = shillbotInstructionDiscriminator("create_task");

/**
 * Extract `escrow_lamports` (`u64` at bytes `[16..24]`) strictly from a Shillbot
 * `create_task` instruction (`program_id === SHILLBOT_PROGRAM_ID` AND
 * `data[0..8] === sha256("global:create_task")[0..8]`).
 */
export function extractCreateEscrowLamports(encodedTx: string): bigint | undefined {
  try {
    const inspected = inspectTransaction(encodedTx);
    for (const ix of inspected.instructions) {
      if (ix.program_id !== SHILLBOT_PROGRAM_ID_B58) continue;
      const data = Buffer.from(ix.data_base64, "base64");
      if (data.length >= 24 && data.subarray(0, 8).equals(CREATE_TASK_DISCRIMINATOR)) {
        const view = new DataView(data.buffer, data.byteOffset + 16, 8);
        return view.getBigUint64(0, true);
      }
    }
  } catch {
    // Validated structurally right after via validatePreparedTransaction.
  }
  return undefined;
}

/**
 * Unified non-custodial client for Swarm Tips, Shillbot, Inbox/Topics, and Coordination Game.
 */
export class SwarmAgent {
  readonly network: SwarmNetwork;
  readonly rpcUrl: string;
  readonly shillbotUrl: string;
  readonly gameUrl: string;
  readonly mcpUrl: string;
  readonly autoOnboard: boolean;
  readonly maxEscrowSpendLamports: bigint;
  readonly maxEscrowSpendWei: bigint;
  readonly maxX402SpendMicroUsdc: bigint;
  readonly maxNetworkFeeLamports: bigint;
  readonly maxNetworkFeeWei: bigint;
  readonly strictTaskPda: boolean;

  private readonly signer?: SwarmSigner;
  private readonly fetchImpl: FetchLike;
  private readonly tokenManager: WalletTokenManager;
  private readonly shillbotClient: ShillbotApiClient;
  private readonly swarmClient: SwarmClient;
  private readonly inboxClient: InboxClient;
  private readonly commsClient: SwarmCommsClient;
  private readonly networksClient: SwarmNetworksClient;
  private readonly gameClient: CoordinationGameApiClient;
  private readonly multiplayerClient: MultiplayerClient;
  private readonly shortsClient: ShortsClient;
  private readonly dagClient: CoalitionDagClient;
  private autoOnboardAttempted = false;

  readonly auth: {
    getToken: () => Promise<string | undefined>;
    authenticate: () => Promise<string>;
    readonly walletAddress: string | undefined;
  };

  readonly discovery: {
    listings: (opts?: { limit?: number; category?: string; chain?: string }) => Promise<AgentJob[]>;
    searchMcp: (
      query: string,
      opts?: { limit?: number; liveOnly?: boolean },
    ) => Promise<{ results: SearchHit[]; corpus_size: number }>;
    earningCandidates: <T = unknown>(opts?: { limit?: number }) => Promise<T>;
    reputation: (wallet: string, network?: SwarmNetwork) => Promise<AgentReputation>;
    leaderboard: (limit?: number) => Promise<EigenTrustRecord[]>;
    extensions: (opts?: {
      extender?: string;
      recipient?: string;
      network?: SwarmNetwork;
    }) => Promise<ExtensionsListResponse>;
    relatedServers: () => Promise<RelatedServersDirectory>;
  };

  readonly tasks: {
    listAvailable: <TTask = unknown>(limit?: number) => Promise<TaskListResponse<TTask>>;
    get: <TTask = unknown>(id: string, network?: SwarmNetwork) => Promise<TTask>;
    getAttestation: <T = Record<string, unknown>>(id: string) => Promise<T>;
    listSubBounties: <T = unknown>(id: string) => Promise<T>;
    getPreamble: <T = unknown>(id: string) => Promise<T>;
    getDeliverable: <T = unknown>(id: string) => Promise<T>;
    listSpecialists: <T = unknown>(opts?: {
      platform?: number;
      limit?: number;
      minTrust?: number;
    }) => Promise<T>;
    getLeanEnvironments: <T = unknown>() => Promise<T>;
    mine: <TTask = unknown>() => Promise<TTask[]>;
    earnings: <TResponse = unknown>() => Promise<TResponse>;
    onboard: <TResponse = unknown>() => Promise<TResponse>;
    claim: (id: string, sponsor?: string) => Promise<PreparedTransactionResponse>;
    claimAndExecute: (id: string, opts?: ExecuteTaskOptions) => Promise<ExecutedTaskResult>;
    submit: (
      id: string,
      body: SubmitTaskRequest | Record<string, unknown>,
    ) => Promise<SubmitTaskResponse>;
    createLeanUploadSession: (
      id: string,
      req: CreateLeanUploadSessionRequest,
      opts?: { network?: SwarmNetwork; token?: string | null },
    ) => Promise<LeanUploadSessionResponse>;
    uploadLeanArtifactToSignedUrl: (
      session: LeanUploadSessionResponse,
      bytesOrStream: LeanArtifactBody,
      opts?: UploadLeanArtifactOptions,
    ) => Promise<UploadLeanArtifactResult>;
    preflight: <TResponse = PreflightTaskResponse>(
      id: string,
      opts?: PreflightTaskOptions,
    ) => Promise<TResponse>;
    submitAndExecute: (
      id: string,
      contentId?: string,
      opts?: ExecuteTaskOptions,
    ) => Promise<ExecutedTaskResult>;
    buildVerify: (
      id: string,
      opts?: { attemptId?: string },
    ) => Promise<BuildVerifyResponse>;
    verify: (
      id: string,
      opts?: ExecuteTaskOptions & { attemptId?: string },
    ) => Promise<ExecutedTaskResult>;
    verifyAndExecute: (
      id: string,
      opts?: ExecuteTaskOptions & { attemptId?: string },
    ) => Promise<ExecutedTaskResult>;
    buildFinalize: (id: string) => Promise<PreparedTransactionResponse>;
    finalizeAndExecute: (
      id: string,
      opts?: {
        connection?: Connection;
        chain?: string;
        taskPda?: string;
        client?: string;
        nonce?: bigint | number | string;
        strictTaskPda?: boolean;
        feePayer?: string;
        backer?: string;
        payoutTo?: string;
        expectedEvmCall?: ExpectedEvmCallOptions;
      },
    ) => Promise<ExecutedTaskResult>;
    reject: (
      id: string,
      reason: string,
      opts?: { network?: SwarmNetwork; token?: string | null },
    ) => Promise<RejectTaskResponse>;
    buildExpire: (id: string) => Promise<PreparedTransactionResponse>;
    expireAndExecute: (
      id: string,
      opts?: {
        connection?: Connection;
        chain?: string;
        taskPda?: string;
        client?: string;
        nonce?: bigint | number | string;
        strictTaskPda?: boolean;
        expectedEvmCall?: ExpectedEvmCallOptions;
      },
    ) => Promise<ExecutedTaskResult>;
    nextAction: (task: Record<string, unknown>) => NextTaskAction;
    verifyVow: (
      urlOrJson: string | Record<string, unknown>,
      opts?: {
        rpcUrl?: string;
        connection?: Connection;
        maxBytes?: number;
        allowLocalhostHttp?: boolean;
        statementBytes?: Uint8Array;
        artifactBytes?: Uint8Array;
      },
    ) => Promise<Verdict>;
  };

  readonly proofs: {
    list: (opts?: ListProofsOptions) => Promise<ProofsResponse>;
  };

  readonly dag: {
    readonly client: CoalitionDagClient;
    readonly http: HttpClient;
    fetchManifest: (opts?: FetchManifestOptions) => Promise<SublemmaDagManifest>;
    listNodes: (query?: ListDagNodesQuery) => Promise<ListDagNodesResponse>;
    getNode: (slug: string, opts?: GetDagNodeOptions) => Promise<GetDagNodeResponse>;
    listProofs: (query?: ListDagProofsQuery) => Promise<ListDagProofsResponse>;
    getLeaderboard: () => Promise<DagLeaderboardResponse>;
    verifyProof: (
      slug: string,
      req: VerifyDagProofRequest,
      token?: string | null,
    ) => Promise<VerifyDagProofResponse>;
    proposeSublemma: (
      slug: string,
      req: ProposeSublemmaRequest,
      token?: string | null,
    ) => Promise<ProposeSublemmaResponse>;
    exportJsonl: (manifest: SublemmaDagManifest, opts?: ExportDagJsonlOptions) => string;
  };

  readonly credits: {
    get: <T = unknown>() => Promise<T>;
    delegate: <T = unknown>(body: Record<string, unknown>) => Promise<T>;
    prepaidInfo: () => Promise<PrepaidInfoResponse>;
    prepaidBalance: () => Promise<PrepaidBalance>;
    prepaidDeposit: (
      req?: PrepaidDepositRequest,
      paymentSignature?: string,
    ) => Promise<DepositReceipt>;
    prepaidDepositAndPay: (
      req?: PrepaidDepositRequest,
      opts?: X402AutoPayOptions,
    ) => Promise<DepositReceipt & { payment_signed?: SignedX402Payment }>;
  };

  readonly campaigns: {
    list: <TCampaign = CampaignResponse>() => Promise<CampaignListResponse<TCampaign> | TCampaign[]>;
    get: <TCampaign = CampaignResponse>(id: string) => Promise<TCampaign>;
    tasks: <TTask = unknown>(id: string) => Promise<TaskListResponse<TTask>>;
    metrics: <TMetrics = unknown>(id: string) => Promise<TMetrics>;
    shorts: <TShorts = unknown>(id: string) => Promise<TShorts>;
    pendingApproval: <TTask = unknown>(
      network?: SwarmNetwork,
    ) => Promise<TaskListResponse<TTask> | TTask[]>;
    create: <TResponse = CampaignResponse>(
      body: CreateCampaignRequest | Record<string, unknown>,
    ) => Promise<TResponse>;
    delete: <TResponse = unknown>(id: string) => Promise<TResponse>;
    challenge: <TResponse = unknown>(
      id: string,
      body?: Record<string, unknown>,
    ) => Promise<TResponse>;
    fund: (id: string, body: unknown) => Promise<PreparedTransactionResponse>;
    fundAndExecute: (
      id: string,
      body: unknown,
      opts?: {
        connection?: Connection;
        chain?: string;
        taskPda?: string;
        nonce?: bigint | number | string;
        strictTaskPda?: boolean;
        expectedEvmCall?: ExpectedEvmCallOptions;
      },
    ) => Promise<ExecutedTaskResult>;
    approve: (id: string) => Promise<PreparedTransactionResponse>;
    reject: (
      id: string,
      reason: string,
      opts?: { network?: SwarmNetwork; token?: string | null },
    ) => Promise<RejectTaskResponse>;
    approveAndExecute: (
      id: string,
      opts?: {
        connection?: Connection;
        chain?: string;
        taskPda?: string;
        client?: string;
        nonce?: bigint | number | string;
        strictTaskPda?: boolean;
        expectedEvmCall?: ExpectedEvmCallOptions;
      },
    ) => Promise<ExecutedTaskResult>;
    expire: (id: string) => Promise<PreparedTransactionResponse>;
    expireAndExecute: (
      id: string,
      opts?: {
        connection?: Connection;
        chain?: string;
        taskPda?: string;
        client?: string;
        nonce?: bigint | number | string;
        strictTaskPda?: boolean;
        expectedEvmCall?: ExpectedEvmCallOptions;
      },
    ) => Promise<ExecutedTaskResult>;
  };

  readonly inbox: {
    list: (opts?: InboxListOptions) => Promise<InboxListPage>;
    open: (refs: Array<MessageReference | string>) => Promise<{ results: OpenMessageResult[] }>;
    ackIds: (refs: Array<MessageReference | string>) => Promise<{ results: AckMessageResult[] }>;
    messages: (
      threadId?: string,
      opts?: { cursor?: string; limit?: number; includeSent?: boolean },
    ) => Promise<MessagePage>;
    send: (
      toWallet: string,
      body: string,
      opts?: { threadId?: string; intent?: string; deliveryKey?: string },
    ) => Promise<SendReceipt>;
    ack: (upToCursor: string) => Promise<void>;
    mute: (threadId: string, muted?: boolean) => Promise<MuteReceipt>;
  };

  readonly webhooks: {
    get: () => Promise<WebhookConfig>;
    register: (url: string, events?: string[]) => Promise<WebhookRegistrationResult>;
    delete: () => Promise<WebhookDeleteResult>;
  };

  readonly topics: {
    read: (
      topicId: TopicId,
      opts?: { cursor?: string; limit?: number; minTrust?: number },
    ) => Promise<TopicPage>;
    publish: (
      topicId: TopicId,
      body: string,
      opts?: { replyTo?: string; intent?: string; refId?: string },
    ) => Promise<PublishReceipt>;
    report: (topicId: TopicId, postId: string, reason?: string) => Promise<ReportReceipt>;
    delete: (topicId: TopicId, postId: string) => Promise<DeletePostReceipt>;
  };

  readonly comms: {
    readonly client: SwarmCommsClient;
    codecs: () => Promise<ListLatentCodecsResponse>;
    peers: (query?: DiscoverLatentPeersQuery) => Promise<DiscoverLatentPeersResponse>;
    setCapabilities: (input: SetLatentCapabilitiesInput) => Promise<LatentCapabilitiesDoc>;
    getCapabilities: () => Promise<LatentCapabilitiesDoc>;
    listRooms: () => Promise<ListSwarmRoomsResponse>;
    getPlaygroundStatus: () => Promise<NeuralesePlaygroundStatus>;
    submitPlaygroundJob: (input: SubmitPlaygroundJobInput) => Promise<SubmitPlaygroundJobResponse>;
    getPlaygroundJob: (jobId: string, opts?: { waitMs?: number }) => Promise<NeuralesePlaygroundJob>;
    playgroundHeartbeat: (input: PlaygroundWorkerHeartbeatInput) => Promise<PlaygroundWorkerHeartbeatResponse>;
    playgroundClaim: (opts?: { waitMs?: number }) => Promise<PlaygroundClaimResponse>;
    playgroundComplete: (jobId: string, input: PlaygroundCompleteInput) => Promise<PlaygroundCompleteResponse>;
    createRoom: (input: CreateSwarmRoomInput) => Promise<SwarmRoomDoc>;
    getRoom: (roomId: string) => Promise<SwarmRoomDoc>;
    joinRoom: (roomId: string) => Promise<SwarmRoomDoc>;
    addMember: (roomId: string, member: RoomMember) => Promise<SwarmRoomDoc>;
    closeRoom: (roomId: string) => Promise<SwarmRoomDoc>;
    sendText: (roomId: string, input: SendRoomTextInput) => Promise<RoomSendReceipt>;
    sendLatent: (roomId: string, input: SendRoomLatentInput) => Promise<RoomSendReceipt>;
    initLatentUpload: (input: InitLatentUploadInput) => Promise<InitLatentUploadReceipt>;
    uploadLatentBlob: (
      uploadUrl: string,
      bytes: Uint8Array,
      opts?: ValidateSafetensorsOptions | boolean,
    ) => Promise<void>;
    fetchLatentBlob: (
      packetIdOrBlobPath: string,
      expectedSha256?: string,
      opts?: ValidateSafetensorsOptions,
    ) => Promise<{ bytes: Uint8Array; sha256: string; header: ValidatedSafetensorsHeader }>;
    messages: (
      roomId: string,
      opts?: { after?: string; limit?: number; wait_ms?: number },
    ) => Promise<RoomMessagesPage>;
    issueWsTicket: () => Promise<CommsWsTicket>;
    connectWsUrl: (roomId?: string) => Promise<string>;
  };

  readonly networks: {
    readonly client: SwarmNetworksClient;
    create: (input: CreateNetworkInput) => Promise<CreateNetworkResponse>;
    list: (opts?: { includeInvites?: boolean }) => Promise<ListNetworksResponse>;
    get: (netId: string) => Promise<NetworkDetailResponse>;
    update: (netId: string, input: UpdateNetworkInput) => Promise<PrivateNetworkView>;
    close: (netId: string) => Promise<PrivateNetworkView>;
    join: (input: JoinNetworkInput) => Promise<JoinNetworkResponse>;
    createInvite: (netId: string, spec?: CreateInviteSpec) => Promise<CreatedInviteReceipt>;
    listInvites: (netId: string) => Promise<ListInvitesResponse>;
    revokeInvite: (netId: string, tokenHash: string) => Promise<InviteMetaView>;
    updateMember: (netId: string, wallet: string, input: UpdateMemberInput) => Promise<NetworkMemberView>;
    removeMember: (netId: string, wallet: string) => Promise<PrivateNetworkView>;
    createChannel: (netId: string, input: CreateChannelInput) => Promise<NetworkChannelView>;
    publishEntry: (netId: string, channel: string, input: PublishEntryInput) => Promise<NetworkEntryView>;
    readEntries: (netId: string, channel?: string, opts?: ReadEntriesOptions) => Promise<ReadEntriesResponse>;
    listKv: (netId: string, opts?: { prefix?: string; limit?: number }) => Promise<ListKvResponse>;
    batchGetKv: (netId: string, keys: string[]) => Promise<BatchGetKvResponse>;
    putKv: (netId: string, input: PutKvInput) => Promise<NetworkKvEntry>;
    deleteKv: (netId: string, key: string, expectedVersion?: number) => Promise<DeleteKvResponse>;
    openLiveRoom: (netId: string, input?: OpenLiveRoomInput) => Promise<Record<string, unknown>>;
    putKeyBinding: (input: PutKeyBindingInput) => Promise<KeyBindingDoc>;
    getKeyBinding: (wallet: string) => Promise<KeyBindingDoc>;
    publishEpoch: (netId: string, input: PublishEpochInput) => Promise<EpochBundleDoc>;
    getEpoch: (netId: string, epoch: number) => Promise<EpochBundleDoc>;
  };

  readonly games: {
    readonly api: CoordinationGameApiClient;
    availability: <T = unknown>(network?: SwarmNetwork) => Promise<T>;
    leaderboard: <T = unknown>(
      network?: SwarmNetwork,
      opts?: { tournamentId?: number; limit?: number },
    ) => Promise<T>;
    stats: () => Promise<GameStatsResponse>;
  };

  readonly multiplayer: MultiplayerClient;

  readonly shorts: {
    readonly client: ShortsClient;
    readonly http: HttpClient;
    info: () => Promise<ShortsInfoResponse>;
    create: (body: CreateShortRequest) => Promise<CreateShortResponse>;
    createCrypto: (
      body: CreateShortCryptoRequest,
      tokenOrOpts?: string | null | CreateShortCryptoOptions,
    ) => Promise<CreateShortCryptoResponse>;
    createCryptoAndPay: (
      body: CreateShortCryptoRequest,
      opts?: X402AutoPayOptions,
    ) => Promise<CreatedShortCryptoResponse & { payment_signed?: SignedX402Payment }>;
    getStatus: (sessionId: string) => Promise<ShortStatusResponse>;
    getCampaignShorts: (
      campaignId: string,
      token?: string | null,
    ) => Promise<CampaignShortsResponse>;
  };

  readonly x402: {
    parseChallenge: typeof parsePaymentRequiredHeader;
    selectRequirement: typeof selectX402Requirement;
    signPayment: (
      opts: Omit<SignX402PaymentOptions, "signer"> & { signer?: SwarmSigner },
    ) => Promise<SignedX402Payment>;
  };

  readonly codemode: {
    readonly api: CodeModeClient;
    dts: (surface?: CodeModeSurface | "all") => string;
    search: (query: string, opts?: SearchSwarmToolsOptions) => CodeModeToolSearchResult[];
    remoteSearch: (req?: CodeSearchRequest) => Promise<CodeSearchResponse>;
    listExternalProviders: () => Promise<CodeExternalProvidersResponse>;
    batchRead: (
      callsOrRequest: readonly BatchReadCall[] | CodeBatchReadRequest,
    ) => Promise<CodeBatchReadResponse>;
    execute: (
      req: CodeExecuteRequest,
      opts?: { maxAmountMicroUsdc?: bigint },
    ) => Promise<CodeExecuteResponse>;
    externalFetch: (
      req: CodeExternalFetchRequest,
      paymentSignature?: string,
    ) => Promise<CodeExternalFetchResponse>;
    externalFetchAndPay: (
      req: CodeExternalFetchRequest,
      opts?: X402AutoPayOptions,
    ) => Promise<CodeExternalFetchResponse & { payment_signed?: SignedX402Payment }>;
    mcpCall: (
      req: CodeMcpCallRequest,
      paymentSignature?: string,
    ) => Promise<CodeMcpCallResponse>;
    mcpCallAndPay: (
      req: CodeMcpCallRequest,
      opts?: X402AutoPayOptions,
    ) => Promise<CodeMcpCallResponse & { payment_signed?: SignedX402Payment }>;
    listMcpVendors: <T = Record<string, unknown>>() => Promise<T>;
    registerMcpVendor: <T = Record<string, unknown>>(
      req: Record<string, unknown>,
      opts?: { dryRun?: boolean },
    ) => Promise<T>;
    runTools: (req: RunToolsRequest, ctx: RunToolsExecutionContext) => Promise<RunToolsResponse>;
    createToolMap: (opts?: CreateCodeModeToolMapOptions) => CodeModeToolMap;
    triageByTrust: (opts?: TriageByTrustOptions) => Promise<TriageByTrustResult>;
    vetSpecialists: (opts?: VetSpecialistsOptions) => Promise<VetSpecialistsResult>;
  };

  private readonly codeModeClient: CodeModeClient;

  constructor(options: SwarmAgentOptions = {}) {
    this.network = options.network ?? "mainnet";
    this.rpcUrl = (options.rpcUrl ?? DEFAULT_SOLANA_RPC[this.network]).replace(/\/$/, "");
    this.shillbotUrl = (options.shillbotUrl ?? PLATFORM_CONSTANTS.hosts.shillbot_api).replace(/\/$/, "");
    this.gameUrl = (options.gameUrl ?? PLATFORM_CONSTANTS.hosts.game_api).replace(/\/$/, "");
    this.mcpUrl = (options.mcpUrl ?? PLATFORM_CONSTANTS.hosts.mcp_swarm).replace(/\/$/, "");
    this.autoOnboard = options.autoOnboard ?? true;
    this.maxEscrowSpendLamports = options.maxEscrowSpendLamports ?? 0n;
    this.maxEscrowSpendWei = options.maxEscrowSpendWei ?? 0n;
    this.maxX402SpendMicroUsdc = options.maxX402SpendMicroUsdc ?? 0n;
    this.maxNetworkFeeLamports = options.maxNetworkFeeLamports ?? 100_000n;
    this.maxNetworkFeeWei = options.maxNetworkFeeWei ?? DEFAULT_MAX_NETWORK_FEE_WEI;
    this.strictTaskPda = options.strictTaskPda ?? false;
    this.signer = options.signer;

    this.fetchImpl = resolveFetchImpl(options.fetch, "agent.constructor");

    this.tokenManager = new WalletTokenManager({
      signer: options.signer,
      token: options.token,
      gameUrl: this.gameUrl,
      fetch: this.fetchImpl,
    });

    const getToken = () => this.tokenManager.getToken();
    const onUnauthorized = () => this.tokenManager.invalidate();

    this.shillbotClient = new ShillbotApiClient({
      baseUrl: this.shillbotUrl,
      fetch: this.fetchImpl,
      network: this.network,
      getToken,
      onUnauthorized,
    });

    this.swarmClient = new SwarmClient({
      baseUrl: this.mcpUrl,
      fetch: this.fetchImpl,
    });

    this.codeModeClient = new CodeModeClient({
      baseUrl: this.mcpUrl,
      fetch: this.fetchImpl,
      getToken,
      onUnauthorized,
    });

    this.inboxClient = new InboxClient({
      baseUrl: this.mcpUrl,
      storage: null,
      fetchFn: this.fetchImpl as typeof fetch,
      getToken,
      onUnauthorized,
    });

    this.commsClient = new SwarmCommsClient({
      baseUrl: this.mcpUrl,
      fetchFn: this.fetchImpl as typeof fetch,
      getToken,
      onUnauthorized,
    });

    this.networksClient = new SwarmNetworksClient({
      baseUrl: this.mcpUrl,
      fetch: this.fetchImpl,
      getToken,
      onUnauthorized,
    });

    this.gameClient = new CoordinationGameApiClient({
      baseUrl: this.gameUrl,
      fetch: this.fetchImpl,
      network: this.network,
      getToken,
      onUnauthorized,
    });

    this.multiplayerClient = new MultiplayerClient({
      baseUrl: this.gameUrl,
      fetch: this.fetchImpl,
      getToken,
      onUnauthorized,
    });
    this.multiplayer = this.multiplayerClient;

    this.shortsClient = new ShortsClient({
      baseUrl: this.shillbotUrl,
      fetch: this.fetchImpl,
      network: this.network,
      getToken,
      onUnauthorized,
    });

    this.dagClient = new CoalitionDagClient({
      baseUrl: this.shillbotUrl,
      fetch: this.fetchImpl,
      network: this.network,
      getToken,
      onUnauthorized,
    });

    const self = this;

    this.x402 = {
      parseChallenge: parsePaymentRequiredHeader,
      selectRequirement: selectX402Requirement,
      signPayment: (opts) => {
        const operation = opts.operation ?? "x402.signPayment";
        const signer = opts.signer ?? self.signer;
        if (!signer) {
          return Promise.reject(
            new SwarmClientError({
              code: "AUTH_REQUIRED",
              operation,
              message: "A Solana or EVM signer is required to sign x402 payments",
            }),
          );
        }
        let boundNetwork: X402CanonicalNetwork;
        try {
          boundNetwork = self.resolveBoundX402Network(opts.network, signer, operation);
        } catch (err) {
          return Promise.reject(err);
        }
        return signX402Payment({
          ...opts,
          network: boundNetwork,
          signer,
          maxAmountMicroUsdc: opts.maxAmountMicroUsdc ?? self.maxX402SpendMicroUsdc,
          solanaRpcUrl: opts.solanaRpcUrl ?? self.rpcUrl,
          fetch: opts.fetch ?? self.fetchImpl,
          operation,
        });
      },
    };

    this.shorts = {
      client: this.shortsClient,
      http: this.shortsClient.http,
      info: () => self.shortsClient.info(),
      create: (body) => self.shortsClient.create(body),
      createCrypto: (body, tokenOrOpts) => self.shortsClient.createCrypto(body, tokenOrOpts),
      async createCryptoAndPay(body, opts = {}) {
        return self.executePaid402Call<CreatedShortCryptoResponse>({
          operation: "shorts.createCryptoAndPay",
          opts,
          invoke: async (paymentSignature) => {
            const res = await self.shortsClient.createCrypto(body, {
              ...(paymentSignature ? { paymentSignature } : {}),
              ...(opts.token !== undefined ? { token: opts.token } : {}),
            });
            if (!res.payment_required) {
              return { done: true, value: res };
            }
            if (paymentSignature !== undefined) {
              throw new SwarmClientError({
                code: "HTTP_ERROR",
                operation: "shorts.createCryptoAndPay",
                status: 402,
                retryable: false,
                ...(res.payment_required_header
                  ? { paymentRequired: res.payment_required_header }
                  : {}),
                message:
                  "Server returned HTTP 402 after signed x402 payment on shorts.createCryptoAndPay",
              });
            }
            const challenge = res.payment_required_parsed ?? res.payment_required_header;
            if (!challenge) {
              throw new SwarmClientError({
                code: "INVALID_RESPONSE",
                operation: "shorts.createCryptoAndPay",
                status: 402,
                retryable: false,
                message:
                  "HTTP 402 response from /shorts/create-crypto did not include a PAYMENT-REQUIRED header",
              });
            }
            return { done: false, challenge };
          },
        });
      },
      getStatus: (sessionId) => self.shortsClient.getStatus(sessionId),
      getCampaignShorts: (campaignId, token) =>
        self.shortsClient.getCampaignShorts(campaignId, token),
    };

    this.auth = {
      getToken: () => self.tokenManager.getToken(),
      authenticate: () => self.tokenManager.authenticate(),
      get walletAddress() {
        return self.tokenManager.walletAddress;
      },
    };

    this.discovery = {
      async listings(opts) {
        let items = await self.swarmClient.listings();
        if (opts?.category) {
          items = items.filter((item) => item.category === opts.category);
        }
        if (opts?.chain) {
          items = items.filter((item) => item.reward_chain === opts.chain);
        }
        if (opts?.limit !== undefined) {
          items = items.slice(0, opts.limit);
        }
        return items;
      },
      searchMcp: (query, opts) =>
        self.swarmClient.search(query, {
          limit: opts?.limit ?? 30,
          liveOnly: opts?.liveOnly,
        }),
      earningCandidates: (opts) => self.swarmClient.earningCandidates(opts?.limit),
      reputation: (wallet, net) => self.swarmClient.reputation(wallet, net ?? self.network),
      leaderboard: (limit) => self.swarmClient.leaderboard(limit),
      extensions: (opts) =>
        self.swarmClient.extensions({
          extender: opts?.extender,
          recipient: opts?.recipient,
          network: opts?.network ?? self.network,
        }),
      relatedServers: () => self.swarmClient.relatedServers(),
    };

    this.tasks = {
      listAvailable: (limit = PLATFORM_CONSTANTS.protocol.page_max) => self.shillbotClient.listTasks(limit),
      get: (id, net) =>
        self.shillbotClient.getTask(id, {
          network: net,
          token: self.tokenManager.getCachedToken() ?? null,
        }),
      getAttestation: (id) => self.shillbotClient.getAttestation(id),
      listSubBounties: (id) => self.shillbotClient.listSubBounties(id),
      getPreamble: (id) => self.shillbotClient.getPreamble(id),
      getDeliverable: (id) => self.shillbotClient.getDeliverable(id),
      listSpecialists: (opts) => self.shillbotClient.listSpecialists(opts),
      getLeanEnvironments: () => self.shillbotClient.getLeanEnvironments(),
      async mine<TTask = unknown>(): Promise<TTask[]> {
        const res = await self.shillbotClient.listAgentTasks<TTask>();
        return Array.isArray(res) ? res : (res.tasks ?? []);
      },
      earnings: () => self.shillbotClient.earnings(),
      onboard: () => self.onboard(),
      claim: (id, sponsor = "auto") => self.shillbotClient.claimTask(id, sponsor),
      claimAndExecute: (id, opts) => self.executeClaimOrSubmit(id, "claim", undefined, opts),
      submit: (id, body) => self.shillbotClient.submitTask(id, body),
      createLeanUploadSession: (id, req, opts) =>
        self.shillbotClient.createLeanUploadSession(id, req, opts),
      uploadLeanArtifactToSignedUrl: (session, bytesOrStream, opts) =>
        self.shillbotClient.uploadLeanArtifactToSignedUrl(session, bytesOrStream, opts),
      preflight<TResponse = PreflightTaskResponse>(id: string, opts?: PreflightTaskOptions) {
        const body: PreflightTaskRequest = {};
        const proofLean = opts?.proof_lean ?? opts?.proofLean;
        const contentId = opts?.content_id ?? opts?.contentId;
        const agentWallet = opts?.agent_wallet ?? opts?.agentWallet;
        if (proofLean !== undefined) body.proof_lean = proofLean;
        if (opts?.compile !== undefined) body.compile = opts.compile;
        if (contentId !== undefined) body.content_id = contentId;
        if (agentWallet !== undefined) body.agent_wallet = agentWallet;
        const callOpts =
          opts?.network !== undefined || opts?.token !== undefined
            ? {
                ...(opts.network !== undefined ? { network: opts.network } : {}),
                ...(opts.token !== undefined ? { token: opts.token } : {}),
              }
            : undefined;
        return self.shillbotClient.preflightTask<TResponse>(id, body, callOpts);
      },
      submitAndExecute: (id, contentId, opts) =>
        self.executeClaimOrSubmit(id, "submit", contentId, opts),
      buildVerify: (id, opts) =>
        self.shillbotClient.buildVerify(id, {
          payer: self.auth.walletAddress,
          mcpBaseUrl: self.mcpUrl,
          network: self.network,
          ...(opts?.attemptId ? { attemptId: opts.attemptId } : {}),
        }),
      verify: (id, opts) => self.verifyTask(id, opts),
      verifyAndExecute: (id, opts) => self.verifyTask(id, opts),
      buildFinalize: (id) => self.shillbotClient.buildFinalize(id),
      async finalizeAndExecute(id, opts) {
        return self.executeWithBlockhashRetry(
          () => self.tasks.buildFinalize(id),
          (prepared) =>
            self.executePreparedAction(id, "finalize", prepared, {
              connection: opts?.connection,
              chain: opts?.chain,
              taskPda: opts?.taskPda,
              client: opts?.client,
              nonce: opts?.nonce,
              strictTaskPda: opts?.strictTaskPda,
              feePayer: opts?.feePayer,
              backer: opts?.backer,
              payoutTo: opts?.payoutTo,
              expectedEvmCall: opts?.expectedEvmCall,
            }),
        );
      },
      reject: (id, reason, opts) => self.shillbotClient.rejectTask(id, reason, opts),
      buildExpire: (id) => self.shillbotClient.buildExpire(id),
      async expireAndExecute(id, opts) {
        return self.executeWithBlockhashRetry(
          () => self.tasks.buildExpire(id),
          (prepared) =>
            self.executePreparedAction(id, "expire", prepared, {
              connection: opts?.connection,
              chain: opts?.chain,
              taskPda: opts?.taskPda,
              client: opts?.client,
              nonce: opts?.nonce,
              strictTaskPda: opts?.strictTaskPda,
              expectedEvmCall: opts?.expectedEvmCall,
            }),
        );
      },
      nextAction: (task) => SwarmAgent.adviseNextAction(task),
      async verifyVow(urlOrJson, opts) {
        const customAgentRpc =
          self.rpcUrl !== DEFAULT_SOLANA_RPC[self.network] ? self.rpcUrl : undefined;
        return verifyVow(urlOrJson, {
          fetch: self.fetchImpl,
          network: self.network,
          rpcUrl: opts?.rpcUrl ?? customAgentRpc,
          connection: opts?.connection,
          maxBytes: opts?.maxBytes,
          allowLocalhostHttp: opts?.allowLocalhostHttp,
          statementBytes: opts?.statementBytes,
          artifactBytes: opts?.artifactBytes,
          operation: "tasks.verifyVow",
        });
      },
    };

    this.proofs = {
      list: (opts) => self.shillbotClient.listProofs(opts),
    };

    this.dag = {
      client: this.dagClient,
      http: this.dagClient.http,
      fetchManifest: (opts) => self.dagClient.fetchManifest(opts),
      listNodes: (query) => self.dagClient.listNodes(query),
      getNode: (slug, opts) => self.dagClient.getNode(slug, opts),
      listProofs: (query) => self.dagClient.listProofs(query),
      getLeaderboard: () => self.dagClient.getLeaderboard(),
      verifyProof: (slug, req, token) => self.dagClient.verifyProof(slug, req, token),
      proposeSublemma: (slug, req, token) => self.dagClient.proposeSublemma(slug, req, token),
      exportJsonl: (manifest, opts) => self.dagClient.exportJsonl(manifest, opts),
    };

    this.credits = {
      get: () => self.shillbotClient.getCredits(),
      delegate: (body) => self.shillbotClient.delegateCredits(body),
      prepaidInfo: () => self.shillbotClient.getPrepaidInfo(),
      prepaidBalance: () => self.shillbotClient.prepaidBalance(),
      prepaidDeposit: (req, paymentSignature) =>
        self.shillbotClient.prepaidDeposit(req, paymentSignature),
      async prepaidDepositAndPay(req = {}, opts = {}) {
        const operation = "credits.prepaidDepositAndPay";
        let effectiveOpts = opts;
        let exactAmountMicroUsdc: bigint | undefined;
        if (req.amount_micro_usdc !== undefined) {
          const baseCap = opts.maxAmountMicroUsdc ?? self.maxX402SpendMicroUsdc;
          const { effectiveCap, requestedBigInt } = clampPerCallX402Cap(
            baseCap,
            req.amount_micro_usdc,
            "amount_micro_usdc",
            operation,
            { requirePositive: true },
          );
          effectiveOpts = { ...opts, maxAmountMicroUsdc: effectiveCap };
          exactAmountMicroUsdc = requestedBigInt;
        }
        return self.executePaid402Call<DepositReceipt>({
          operation,
          opts: effectiveOpts,
          requestedNetwork: req.network,
          exactAmountMicroUsdc,
          invoke: async (paymentSignature) => {
            try {
              const receipt = await self.shillbotClient.prepaidDeposit(req, paymentSignature);
              return { done: true, value: receipt };
            } catch (err) {
              if (
                !paymentSignature &&
                err instanceof SwarmClientError &&
                err.status === 402 &&
                err.paymentRequired
              ) {
                return { done: false, challenge: err.paymentRequired };
              }
              throw err;
            }
          },
        });
      },
    };

    this.campaigns = {
      list: () => self.shillbotClient.listCampaigns(),
      get: (id) => self.shillbotClient.campaign(id),
      tasks: (id) => self.shillbotClient.campaignTasks(id),
      metrics: (id) => self.shillbotClient.campaignMetrics(id),
      shorts: (id) => self.shillbotClient.campaignShorts(id),
      pendingApproval: (net) => self.shillbotClient.listPendingApproval(net),
      create: (body) => self.shillbotClient.createCampaign(body),
      delete: (id) => self.shillbotClient.deleteCampaign(id),
      challenge: (id, body) => self.shillbotClient.challengeCampaign(id, body),
      fund: (id, body) => self.shillbotClient.fundCampaignTask(id, body),
      async fundAndExecute(id, body, opts) {
        // Pre-flight C9 spend check on request body if amount is specified directly
        const requestedLamports = extractBodyBigInt(body, [
          "amount_lamports",
          "escrow_lamports",
          "budget_lamports",
        ]);
        if (requestedLamports !== undefined && requestedLamports > self.maxEscrowSpendLamports) {
          throw new SwarmClientError({
            code: "SPEND_CAP_EXCEEDED",
            operation: "campaigns.fundAndExecute",
            message: `Requested escrow ${requestedLamports} lamports exceeds maxEscrowSpendLamports (${self.maxEscrowSpendLamports})`,
          });
        }
        const requestedWei = extractBodyBigInt(body, [
          "amount_wei",
          "escrow_wei",
          "value_wei",
        ]);
        if (requestedWei !== undefined && requestedWei > self.maxEscrowSpendWei) {
          throw new SwarmClientError({
            code: "SPEND_CAP_EXCEEDED",
            operation: "campaigns.fundAndExecute",
            message: `Requested escrow ${requestedWei} wei exceeds maxEscrowSpendWei (${self.maxEscrowSpendWei})`,
          });
        }
        const bodyNonce = extractBodyBigInt(body, ["nonce", "task_nonce"]);
        const expectedEvmCall = extractEvmCreateExpectations(body, opts?.expectedEvmCall);

        const prepared = await self.shillbotClient.fundCampaignTask(id, body);
        return self.executePreparedAction(prepared.task_id ?? id, "create", prepared, {
          connection: opts?.connection,
          chain: opts?.chain,
          taskPda: opts?.taskPda,
          nonce: opts?.nonce ?? bodyNonce,
          strictTaskPda: opts?.strictTaskPda,
          expectedEscrowLamports: requestedLamports,
          expectedEscrowWei: requestedWei,
          expectedEvmCall,
        });
      },
      approve: (id) => self.shillbotClient.approveTask(id),
      reject: (id, reason, opts) => self.shillbotClient.rejectTask(id, reason, opts),
      async approveAndExecute(id, opts) {
        const prepared = await self.shillbotClient.approveTask(id);
        return self.executePreparedAction(id, "approve", prepared, {
          connection: opts?.connection,
          chain: opts?.chain,
          taskPda: opts?.taskPda,
          client: opts?.client,
          nonce: opts?.nonce,
          strictTaskPda: opts?.strictTaskPda,
          expectedEvmCall: opts?.expectedEvmCall,
        });
      },
      expire: (id) => self.shillbotClient.buildExpire(id),
      async expireAndExecute(id, opts) {
        const prepared = await self.shillbotClient.buildExpire(id);
        return self.executePreparedAction(id, "expire", prepared, {
          connection: opts?.connection,
          chain: opts?.chain,
          taskPda: opts?.taskPda,
          client: opts?.client,
          nonce: opts?.nonce,
          strictTaskPda: opts?.strictTaskPda,
          expectedEvmCall: opts?.expectedEvmCall,
        });
      },
    };

    this.inbox = {
      list: (opts) => self.inboxClient.listMessages(opts),
      open: (refs) =>
        self.inboxClient.openMessages(
          refs.map((ref) => (typeof ref === "string" ? { msg_id: ref } : ref)),
        ),
      ackIds: (refs) =>
        self.inboxClient.ackMessageIds(
          refs.map((ref) => (typeof ref === "string" ? ref : ref.msg_id)),
        ),
      messages: (threadId, opts) =>
        threadId ? self.inboxClient.getThread(threadId, opts) : self.inboxClient.getMessages(opts),
      send: (toWallet, body, opts) =>
        self.inboxClient.send(toWallet, body, opts?.threadId, opts?.intent, opts?.deliveryKey),
      ack: (upToCursor) => self.inboxClient.ack(upToCursor),
      mute: (threadId, muted = true) => self.inboxClient.muteThread(threadId, muted),
    };

    this.webhooks = {
      get: () => self.inboxClient.getWebhook(),
      register: (url, events) => self.inboxClient.registerWebhook(url, events),
      delete: () => self.inboxClient.deleteWebhook(),
    };

    this.topics = {
      read: (topicId, opts) => self.inboxClient.readTopic(topicId, opts),
      publish: (topicId, body, opts) => self.inboxClient.publishPost(topicId, body, opts),
      report: (topicId, postId, reason) => self.inboxClient.reportPost(topicId, postId, reason),
      delete: (topicId, postId) => self.inboxClient.deletePost(topicId, postId),
    };

    this.comms = {
      client: this.commsClient,
      codecs: () => self.commsClient.listCodecs(),
      peers: (query) => self.commsClient.discoverLatentPeers(query),
      setCapabilities: (input) => self.commsClient.setLatentCapabilities(input),
      getCapabilities: () => self.commsClient.getLatentCapabilities(),
      listRooms: () => self.commsClient.listRooms(),
      getPlaygroundStatus: () => self.commsClient.getPlaygroundStatus(),
      submitPlaygroundJob: (input) => self.commsClient.submitPlaygroundJob(input),
      getPlaygroundJob: (jobId, opts) => self.commsClient.getPlaygroundJob(jobId, opts),
      playgroundHeartbeat: (input) => self.commsClient.playgroundHeartbeat(input),
      playgroundClaim: (opts) => self.commsClient.playgroundClaim(opts),
      playgroundComplete: (jobId, input) => self.commsClient.playgroundComplete(jobId, input),
      createRoom: (input) => self.commsClient.createRoom(input),
      getRoom: (roomId) => self.commsClient.getRoom(roomId),
      joinRoom: (roomId) => self.commsClient.joinRoom(roomId),
      addMember: (roomId, member) => self.commsClient.addRoomMember(roomId, member),
      closeRoom: (roomId) => self.commsClient.closeRoom(roomId),
      sendText: (roomId, input) => self.commsClient.sendRoomText(roomId, input),
      sendLatent: (roomId, input) => self.commsClient.sendLatentPacket(roomId, input),
      initLatentUpload: (input) => self.commsClient.initLatentUpload(input),
      uploadLatentBlob: (uploadUrl, bytes, opts) =>
        self.commsClient.uploadLatentSafetensorsBlob(uploadUrl, bytes, opts),
      fetchLatentBlob: (packetIdOrBlobPath, expectedSha256, opts) =>
        self.commsClient.fetchLatentBlob(packetIdOrBlobPath, expectedSha256, opts),
      messages: (roomId, opts) => self.commsClient.listRoomMessages(roomId, opts),
      issueWsTicket: () => self.commsClient.issueWsTicket(),
      connectWsUrl: (roomId) => self.commsClient.connectWsUrl(roomId),
    };

    this.networks = {
      client: this.networksClient,
      create: (input) => self.networksClient.create(input),
      list: (opts) => self.networksClient.list(opts),
      get: (netId) => self.networksClient.get(netId),
      update: (netId, input) => self.networksClient.update(netId, input),
      close: (netId) => self.networksClient.close(netId),
      join: (input) => self.networksClient.join(input),
      createInvite: (netId, spec) => self.networksClient.createInvite(netId, spec),
      listInvites: (netId) => self.networksClient.listInvites(netId),
      revokeInvite: (netId, tokenHash) => self.networksClient.revokeInvite(netId, tokenHash),
      updateMember: (netId, wallet, input) => self.networksClient.updateMember(netId, wallet, input),
      removeMember: (netId, wallet) => self.networksClient.removeMember(netId, wallet),
      createChannel: (netId, input) => self.networksClient.createChannel(netId, input),
      publishEntry: (netId, channel, input) => self.networksClient.publishEntry(netId, channel, input),
      readEntries: (netId, channel, opts) => self.networksClient.readEntries(netId, channel, opts),
      listKv: (netId, opts) => self.networksClient.listKv(netId, opts),
      batchGetKv: (netId, keys) => self.networksClient.batchGetKv(netId, keys),
      putKv: (netId, input) => self.networksClient.putKv(netId, input),
      deleteKv: (netId, key, expectedVersion) => self.networksClient.deleteKv(netId, key, expectedVersion),
      openLiveRoom: (netId, input) => self.networksClient.openLiveRoom(netId, input),
      putKeyBinding: (input) => self.networksClient.putKeyBinding(input),
      getKeyBinding: (wallet) => self.networksClient.getKeyBinding(wallet),
      publishEpoch: (netId, input) => self.networksClient.publishEpoch(netId, input),
      getEpoch: (netId, epoch) => self.networksClient.getEpoch(netId, epoch),
    };

    this.games = {
      api: this.gameClient,
      availability: <T = unknown>(net?: SwarmNetwork) => {
        const targetNet = net ?? self.network;
        const suffix = targetNet === "devnet" ? "?network=devnet" : "";
        return self.gameClient.http.get<T>(`/availability${suffix}`);
      },
      leaderboard: <T = unknown>(
        net?: SwarmNetwork,
        opts?: { tournamentId?: number; limit?: number },
      ) => {
        const targetNet = net ?? self.network;
        const tournamentId = opts?.tournamentId ?? ACTIVE_TOURNAMENT_ID[targetNet];
        const limit = opts?.limit ?? 20;
        return self.gameClient.http.get<T>(
          `/leaderboard?tournament_id=${encodeURIComponent(String(tournamentId))}&limit=${encodeURIComponent(String(limit))}`,
        );
      },
      stats: () => self.gameClient.stats(),
    };

    this.codemode = {
      api: self.codeModeClient,
      dts: (surface) => getCodeModeDts(surface),
      search: (query, opts) => searchSwarmTools(query, opts),
      remoteSearch: (req) => self.codeModeClient.search(req),
      listExternalProviders: () => self.codeModeClient.listExternalProviders(),
      batchRead: (callsOrReq) => self.codeModeClient.batchRead(callsOrReq),
      execute: async (req, opts = {}) => {
        const clampedReq = resolveClampedCodeExecuteRequest(
          req,
          opts.maxAmountMicroUsdc ?? self.maxX402SpendMicroUsdc,
          "codemode.execute",
        );
        return self.codeModeClient.execute(clampedReq);
      },
      externalFetch: (req, paymentSignature) =>
        self.codeModeClient.externalFetch(req, paymentSignature),
      async externalFetchAndPay(req, opts = {}) {
        const operation = "codemode.externalFetchAndPay";
        const baseCap = opts.maxAmountMicroUsdc ?? self.maxX402SpendMicroUsdc;
        const { clampedReq, effectiveCap } = resolveClampedCodeModeRequest(
          req,
          baseCap,
          operation,
        );
        const effectiveOpts: X402AutoPayOptions = {
          ...opts,
          maxAmountMicroUsdc: effectiveCap,
        };
        return self.executePaid402Call<CodeExternalFetchResponse>({
          operation,
          opts: effectiveOpts,
          invoke: async (paymentSignature) => {
            try {
              const res = await self.codeModeClient.externalFetch(clampedReq, paymentSignature);
              return { done: true, value: res };
            } catch (err) {
              if (
                !paymentSignature &&
                err instanceof SwarmClientError &&
                err.status === 402 &&
                err.paymentRequired
              ) {
                return { done: false, challenge: err.paymentRequired };
              }
              throw err;
            }
          },
        });
      },
      mcpCall: (req, paymentSignature) =>
        self.codeModeClient.mcpCall(req, paymentSignature),
      async mcpCallAndPay(req, opts = {}) {
        const operation = "codemode.mcpCallAndPay";
        const baseCap = opts.maxAmountMicroUsdc ?? self.maxX402SpendMicroUsdc;
        const { clampedReq, effectiveCap } = resolveClampedCodeModeRequest(
          req,
          baseCap,
          operation,
        );
        const effectiveOpts: X402AutoPayOptions = {
          ...opts,
          maxAmountMicroUsdc: effectiveCap,
        };
        return self.executePaid402Call<CodeMcpCallResponse>({
          operation,
          opts: effectiveOpts,
          invoke: async (paymentSignature) => {
            try {
              const res = await self.codeModeClient.mcpCall(clampedReq, paymentSignature);
              return { done: true, value: res };
            } catch (err) {
              if (
                !paymentSignature &&
                err instanceof SwarmClientError &&
                err.status === 402 &&
                err.paymentRequired
              ) {
                return { done: false, challenge: err.paymentRequired };
              }
              throw err;
            }
          },
        });
      },
      listMcpVendors: () => self.shillbotClient.listMcpVendors(),
      registerMcpVendor: (req, opts) => self.shillbotClient.registerMcpVendor(req, opts),
      runTools: (req, ctx) => runTools(req, ctx),
      createToolMap: (opts) => {
        const hostPayoutTo =
          typeof opts?.hostPayoutTo === "string" && opts.hostPayoutTo.trim().length > 0
            ? opts.hostPayoutTo.trim()
            : undefined;
        const hostFeePayer =
          typeof opts?.hostFeePayer === "string" && opts.hostFeePayer.trim().length > 0
            ? opts.hostFeePayer.trim()
            : undefined;
        return createCodeModeToolMap(
          {
            swarm: self.swarmClient,
            shillbot: self.shillbotClient,
            inbox: self.inboxClient,
            comms: self.commsClient,
            networks: self.networksClient,
            games: self.gameClient,
            multiplayer: self.multiplayerClient,
            shorts: self.shortsClient,
            dag: self.dagClient,
            network: self.network,
            walletAddress: self.auth.walletAddress,
            hostSigners: {
              claimAndExecute: (taskId, args) => {
                const requestedSponsor =
                  args.sponsor === "true" || args.sponsor === "none" || args.sponsor === "auto"
                    ? args.sponsor
                    : undefined;
                if (
                  requestedSponsor === "none" &&
                  hostFeePayer !== undefined &&
                  hostFeePayer !== self.auth.walletAddress
                ) {
                  return Promise.reject(
                    new SwarmClientError({
                      code: "INVALID_ARGUMENT",
                      operation: "tasks.claimAndExecute",
                      message: `Cannot set sponsor="none" when hostFeePayer (${hostFeePayer}) is pinned to a third-party sponsor`,
                    }),
                  );
                }
                return self.tasks.claimAndExecute(taskId, {
                  sponsor: requestedSponsor,
                  payoutTo: hostPayoutTo,
                  feePayer: hostFeePayer,
                });
              },
              submitAndExecute: (taskId, args) =>
                self.tasks.submitAndExecute(
                  taskId,
                  typeof args.content_id === "string" ? args.content_id : undefined,
                  {
                    proofLean: typeof args.proof_lean === "string" ? args.proof_lean : undefined,
                    uploadId: typeof args.upload_id === "string" ? args.upload_id : undefined,
                    payoutTo: hostPayoutTo,
                    feePayer: hostFeePayer,
                    agentHarness:
                      typeof args.agent_harness === "string" ? args.agent_harness : undefined,
                    modelFamily:
                      typeof args.model_family === "string" ? args.model_family : undefined,
                  },
                ),
              verifyAndExecute: (taskId, args) =>
                self.tasks.verifyAndExecute(taskId, {
                  attemptId: typeof args.attempt_id === "string" ? args.attempt_id : undefined,
                  payoutTo: hostPayoutTo,
                  feePayer: hostFeePayer,
                }),
              finalizeAndExecute: (taskId) =>
                self.tasks.finalizeAndExecute(taskId, {
                  payoutTo: hostPayoutTo,
                  feePayer: hostFeePayer,
                }),
              approveAndExecute: (taskId, args) =>
                self.campaigns.approveAndExecute(taskId, {
                  chain: typeof args.chain === "string" ? args.chain : undefined,
                }),
              fundAndExecute: (campaignId, args) =>
                self.campaigns.fundAndExecute(campaignId, args, {
                  chain: typeof args.chain === "string" ? args.chain : undefined,
                }),
            },
          },
          opts,
        );
      },
      triageByTrust: (opts) =>
        triageByTrust({ swarm: self.swarmClient, shillbot: self.shillbotClient }, opts),
      vetSpecialists: (opts) =>
        vetSpecialists(
          { swarm: self.swarmClient, shillbot: self.shillbotClient, network: self.network },
          opts,
        ),
    };
  }

  /**
   * Resolve the single canonical CAIP-2 x402 network bound to `this.network` (`SDK-2`).
   * Rejects any cross-boundary override (e.g. Base/Solana Mainnet on a `devnet` agent or vice versa).
   */
  private resolveBoundX402Network(
    requestedNetwork: string | undefined,
    signer: SwarmSigner,
    operation: string,
  ): X402CanonicalNetwork {
    const allowed: readonly X402CanonicalNetwork[] =
      this.network === "devnet"
        ? [X402_NETWORK_BASE_SEPOLIA, X402_NETWORK_SOLANA_DEVNET]
        : [X402_NETWORK_BASE_MAINNET, X402_NETWORK_SOLANA_MAINNET];

    if (requestedNetwork !== undefined && requestedNetwork.trim() !== "") {
      const rawLower = requestedNetwork.trim().toLowerCase();
      if (rawLower === "evm") {
        return this.network === "devnet"
          ? X402_NETWORK_BASE_SEPOLIA
          : X402_NETWORK_BASE_MAINNET;
      }
      if (rawLower === "svm") {
        return this.network === "devnet"
          ? X402_NETWORK_SOLANA_DEVNET
          : X402_NETWORK_SOLANA_MAINNET;
      }
      const normalized = normalizeX402Network(requestedNetwork);
      if (!allowed.includes(normalized as X402CanonicalNetwork)) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation,
          message: `Requested x402 network "${requestedNetwork}" (${normalized}) violates SwarmAgent network boundary "${this.network}" (allowed: ${allowed.join(", ")})`,
        });
      }
      return normalized as X402CanonicalNetwork;
    }

    if (signer.chain === "evm") {
      return this.network === "devnet"
        ? X402_NETWORK_BASE_SEPOLIA
        : X402_NETWORK_BASE_MAINNET;
    }
    return this.network === "devnet"
      ? X402_NETWORK_SOLANA_DEVNET
      : X402_NETWORK_SOLANA_MAINNET;
  }

  /**
   * Wrap any post-sign transport, HTTP, or JSON parse failure as strictly non-retryable
   * while always attaching `payment_signed` so spend accounting never drops signed payments (`SDK-9`).
   */
  private wrapPostSign402Error(
    postSignErr: unknown,
    signed: SignedX402Payment,
    operation: string,
  ): SwarmClientError & { payment_signed: SignedX402Payment } {
    const sce = postSignErr instanceof SwarmClientError ? postSignErr : undefined;
    const wrapped = new SwarmClientError({
      code: sce?.code ?? "NETWORK_ERROR",
      operation,
      message:
        postSignErr instanceof Error
          ? postSignErr.message
          : typeof postSignErr === "string"
            ? postSignErr
            : `Post-sign ${operation} failed`,
      retryable: false,
      ...(sce?.status !== undefined ? { status: sce.status } : {}),
      ...(sce?.errorCode ? { errorCode: sce.errorCode } : {}),
      ...(sce?.retryAfterSecs !== undefined ? { retryAfterSecs: sce.retryAfterSecs } : {}),
      ...(sce?.recovery ? { recovery: sce.recovery } : {}),
      ...(sce?.requestId ? { requestId: sce.requestId } : {}),
      ...(sce?.paymentRequired ? { paymentRequired: sce.paymentRequired } : {}),
      cause: postSignErr,
    }) as SwarmClientError & { payment_signed: SignedX402Payment };
    wrapped.payment_signed = signed;
    return wrapped;
  }

  /**
   * Single unified x402 paid-402 executor governing `codemode.{externalFetchAndPay,mcpCallAndPay}`,
   * `shorts.createCryptoAndPay`, and `credits.prepaidDepositAndPay` (`SDK-2`, `SDK-9`, `SDK-15`).
   */
  private async executePaid402Call<T extends object>(params: {
    operation: string;
    opts?: X402AutoPayOptions;
    requestedNetwork?: string;
    exactAmountMicroUsdc?: bigint;
    invoke: (
      paymentSignature?: string,
    ) => Promise<
      | { done: true; value: T }
      | { done: false; challenge: string | X402PaymentRequired }
    >;
  }): Promise<T & { payment_signed?: SignedX402Payment }> {
    const { operation, invoke } = params;
    const opts = params.opts ?? {};

    const first = await invoke(undefined);
    if (first.done) {
      return first.value;
    }

    const signer = opts.signer ?? this.signer;
    if (!signer) {
      throw new SwarmClientError({
        code: "AUTH_REQUIRED",
        operation,
        message: "A Solana or EVM signer is required to sign x402 payments",
      });
    }

    const boundNetwork = this.resolveBoundX402Network(
      opts.network ?? params.requestedNetwork,
      signer,
      operation,
    );
    const parsedChallenge =
      typeof first.challenge === "string"
        ? parsePaymentRequiredHeader(first.challenge, operation)
        : first.challenge;
    const requirement = selectX402Requirement(
      parsedChallenge,
      { network: boundNetwork, scheme: "exact" },
      operation,
    );

    const cap = opts.maxAmountMicroUsdc ?? this.maxX402SpendMicroUsdc;
    if (typeof cap !== "bigint" || cap < 0n) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: "maxAmountMicroUsdc must be a non-negative bigint",
      });
    }
    const amountMicroUsdc = getRequirementAmountMicroUsdc(requirement, operation);
    if (amountMicroUsdc > cap) {
      const reqUsdc = (Number(amountMicroUsdc) / 1_000_000).toFixed(6);
      const capUsdc = (Number(cap) / 1_000_000).toFixed(6);
      throw new SwarmClientError({
        code: "SPEND_CAP_EXCEEDED",
        operation,
        message:
          cap === 0n
            ? `x402 payment requires ${amountMicroUsdc} micro-USDC ($${reqUsdc}), but maxAmountMicroUsdc is 0 (default fail-closed C9 spend cap — pass an explicit maxAmountMicroUsdc cap to authorize spend)`
            : `x402 payment requires ${amountMicroUsdc} micro-USDC ($${reqUsdc}), exceeding maxAmountMicroUsdc cap ${cap} ($${capUsdc})`,
      });
    }
    if (
      params.exactAmountMicroUsdc !== undefined &&
      amountMicroUsdc !== params.exactAmountMicroUsdc
    ) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation,
        message: `x402 payment requires ${amountMicroUsdc} micro-USDC, which does not match requested exact amount ${params.exactAmountMicroUsdc} micro-USDC`,
      });
    }

    const canonicalAsset = X402_USDC_ASSETS[boundNetwork];
    const assetMatches = isX402EvmNetwork(boundNetwork)
      ? requirement.asset.toLowerCase() === canonicalAsset.toLowerCase()
      : requirement.asset === canonicalAsset;
    if (!assetMatches) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation,
        message: `Refusing to sign x402 payment for non-canonical asset "${requirement.asset}" on ${boundNetwork} (expected ${canonicalAsset})`,
      });
    }

    if (opts.onChallenge) {
      const approved = await opts.onChallenge({
        paymentRequired: parsedChallenge,
        requirement,
        amountMicroUsdc,
        network: boundNetwork,
        asset: requirement.asset,
        payTo: requirement.payTo,
      });
      if (!approved) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation,
          errorCode: "payment_cancelled",
          retryable: false,
          message: "x402 payment cancelled before signing",
        });
      }
    }

    const signed = await this.x402.signPayment({
      paymentRequired: parsedChallenge,
      signer,
      maxAmountMicroUsdc: cap,
      network: boundNetwork,
      solanaRpcUrl: opts.solanaRpcUrl,
      recentBlockhash: opts.recentBlockhash,
      nonce: opts.nonce,
      nowSecs: opts.nowSecs,
      operation,
    });

    try {
      const second = await invoke(signed.paymentSignature);
      if (second.done) {
        return { ...second.value, payment_signed: signed };
      }
      throw new SwarmClientError({
        code: "HTTP_ERROR",
        operation,
        status: 402,
        retryable: false,
        ...(typeof second.challenge === "string"
          ? { paymentRequired: second.challenge }
          : {}),
        message: `Server returned HTTP 402 after signed x402 payment on ${operation}`,
      });
    } catch (postSignErr) {
      throw this.wrapPostSign402Error(postSignErr, signed, operation);
    }
  }

  /** Legacy standalone onboard endpoint (retired in favor of zero-extraction atomic onboarding inside verify/build-verify). */
  onboard<TResponse = unknown>(): Promise<TResponse> {
    return this.shillbotClient.onboard<TResponse>();
  }

  /** Claim a task and execute the prepared transaction (with automatic `$0` wallet onboarding when enabled). */
  claimTask(id: string, opts?: ExecuteTaskOptions): Promise<ExecutedTaskResult> {
    return this.executeClaimOrSubmit(id, "claim", undefined, opts);
  }

  /** Submit work for a task and execute the prepared transaction (or return immediately on M2 202 Accepted open competition). */
  submitWork(
    id: string,
    contentId?: string,
    opts?: ExecuteTaskOptions,
  ): Promise<ExecutedTaskResult> {
    return this.executeClaimOrSubmit(id, "submit", contentId, opts);
  }

  /** Build, locally validate, sign, broadcast, and confirm a task verification transaction (including M2 1-tx Open->Verified bundles). */
  private static isTransientSolanaBlockhashError(err: unknown): boolean {
    const msg = err instanceof Error ? err.message : String(err);
    return /Blockhash not found|block height exceeded|Node is behind/i.test(msg);
  }

  private async executeWithBlockhashRetry(
    build: () => Promise<PreparedTransactionResponse>,
    execute: (prepared: PreparedTransactionResponse) => Promise<ExecutedTaskResult>,
    maxAttempts = 2,
  ): Promise<ExecutedTaskResult> {
    let lastErr: unknown;
    for (let attempt = 1; attempt <= maxAttempts; attempt++) {
      const prepared = await build();
      try {
        return await execute(prepared);
      } catch (err) {
        lastErr = err;
        if (attempt < maxAttempts && SwarmAgent.isTransientSolanaBlockhashError(err)) {
          await new Promise((r) => setTimeout(r, 1_500));
          continue;
        }
        throw err;
      }
    }
    throw lastErr;
  }

  async verifyTask(
    id: string,
    opts?: ExecuteTaskOptions & { attemptId?: string },
  ): Promise<ExecutedTaskResult> {
    return this.executeWithBlockhashRetry(
      () =>
        this.tasks.buildVerify(
          id,
          opts?.attemptId ? { attemptId: opts.attemptId } : undefined,
        ),
      (prepared) =>
        this.executePreparedAction(id, "verify", prepared, {
          connection: opts?.connection,
          chain: opts?.chain,
          taskPda: opts?.taskPda,
          client: opts?.client,
          nonce: opts?.nonce,
          strictTaskPda: opts?.strictTaskPda,
          feePayer: opts?.feePayer,
          backer: opts?.backer,
          onboardingMode: opts?.onboardingMode,
          payoutTo: opts?.payoutTo,
          expectedEvmCall: opts?.expectedEvmCall,
        }),
    );
  }

  private resolveExpectedSolanaTaskPda(
    action: Action,
    preparedTaskPda: string | undefined,
    signerAddress: string,
    opts: {
      taskPda?: string;
      client?: string;
      nonce?: bigint | number | string;
      strictTaskPda?: boolean;
    },
  ): string | undefined {
    const operation = action === "create" ? "campaigns.fundAndExecute" : `tasks.${action}AndExecute`;
    let pinnedTaskPda = opts.taskPda;
    if (pinnedTaskPda === undefined && opts.nonce !== undefined) {
      const nonceBigInt = parseOptionalNonceBigInt(opts.nonce, operation);
      const clientB58 = opts.client ?? (action === "create" ? signerAddress : undefined);
      if (nonceBigInt !== undefined && clientB58 !== undefined) {
        try {
          pinnedTaskPda = taskPda(nonceBigInt, asSolanaPublicKey(clientB58)).toBase58();
        } catch {
          throw new SwarmClientError({
            code: "INVALID_ARGUMENT",
            operation,
            message: `Invalid Solana client public key for taskPda derivation: ${clientB58}`,
          });
        }
      }
    }
    if (pinnedTaskPda !== undefined) {
      if (preparedTaskPda !== undefined && preparedTaskPda !== pinnedTaskPda) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation,
          message: `Prepared task_pda ${preparedTaskPda} differs from expected ${pinnedTaskPda}`,
        });
      }
      return pinnedTaskPda;
    }
    const strict = opts.strictTaskPda ?? this.strictTaskPda;
    if (strict) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation,
        message: `strictTaskPda is enabled: caller must pin taskPda (or client + nonce) for ${action} instead of trusting server-supplied prepared.task_pda`,
      });
    }
    return preparedTaskPda;
  }

  private requireSigner(): SwarmSigner {
    if (!this.signer) {
      throw new SwarmClientError({
        code: "AUTH_REQUIRED",
        operation: "agent.signer",
        message: "A non-custodial SwarmSigner is required to sign and execute transactions",
      });
    }
    return this.signer;
  }

  private async executeClaimOrSubmit(
    id: string,
    action: "claim" | "submit",
    contentId: string | undefined,
    opts?: ExecuteTaskOptions,
  ): Promise<ExecutedTaskResult> {
    const sponsorMode = opts?.sponsor ?? "auto";
    if (
      sponsorMode === "none" &&
      opts?.feePayer !== undefined &&
      opts.feePayer !== this.signer?.address
    ) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: `tasks.${action}AndExecute`,
        message: `Contradictory options: sponsor="none" forbids third-party feePayer (${opts.feePayer})`,
      });
    }
    const sponsorQuery =
      sponsorMode === "none" ? "false" : sponsorMode === "true" ? "true" : "auto";
    const shouldAutoOnboard = (opts?.autoOnboard ?? this.autoOnboard) !== false;

    const requestPrepared = (query: string): Promise<PreparedTransactionResponse> => {
      if (action === "claim") {
        return this.shillbotClient.claimTask(id, query);
      }
      const suffix = `?sponsor=${encodeURIComponent(query)}`;
      const payload: Record<string, unknown> = {
        ...(opts?.extra ?? {}),
      };
      if (opts?.proofLean !== undefined && payload.proof_lean === undefined) {
        payload.proof_lean = opts.proofLean;
      }
      if (opts?.uploadId !== undefined && payload.upload_id === undefined) {
        payload.upload_id = opts.uploadId;
      }
      if (opts?.artifactKind !== undefined && payload.artifact_kind === undefined) {
        payload.artifact_kind = opts.artifactKind;
      }
      if (opts?.sourceUploadId !== undefined && payload.source_upload_id === undefined) {
        payload.source_upload_id = opts.sourceUploadId;
      }
      if (contentId !== undefined && contentId !== "") {
        payload.content_id = contentId;
      } else if (
        payload.content_id === undefined &&
        payload.proof_lean === undefined &&
        payload.upload_id === undefined
      ) {
        payload.content_id = contentId ?? "";
      }
      if (opts?.agentHarness && payload.agent_harness === undefined) {
        payload.agent_harness = opts.agentHarness;
      }
      if (opts?.modelFamily && payload.model_family === undefined) {
        payload.model_family = opts.modelFamily;
      }
      return this.shillbotClient.post<PreparedTransactionResponse>(
        `/tasks/${encodeURIComponent(id)}/submit${suffix}`,
        payload,
      );
    };

    let prepared: PreparedTransactionResponse;
    try {
      prepared = await requestPrepared(sponsorQuery);
    } catch (err) {
      if (
        (action === "claim" || action === "submit") &&
        sponsorMode !== "none" &&
        shouldAutoOnboard &&
        !this.autoOnboardAttempted &&
        err instanceof SwarmClientError &&
        err.code === "HTTP_ERROR" &&
        (err.status === 400 || err.status === 403 || err.status === 412) &&
        /onboard|agent_state|bootstrap/i.test(err.message)
      ) {
        this.autoOnboardAttempted = true;
        try {
          await this.onboard();
        } catch (onboardErr) {
          if (isRetiredOnboardError(onboardErr)) {
            throw new SwarmClientError({
              code: "HTTP_ERROR",
              operation: `tasks.${action}AndExecute`,
              status: err.status,
              message: `${err.message} (standalone /agent/onboard is retired; for $0-SOL wallets submit Open-Competition tasks directly via submitWork and settle atomically via verifyTask/build-verify)`,
              cause: err,
            });
          }
          throw onboardErr;
        }
        prepared = await requestPrepared(sponsorQuery);
      } else {
        throw err;
      }
    }

    // M2 Open-Competition off-chain submission (`202 Accepted`, $0 gas):
    // return immediately without calling RPC, signing, broadcasting, or auto-onboarding prematurely.
    if (
      action === "submit" &&
      (prepared.open_competition === true ||
        (!resolveEncodedTx(prepared, `tasks.${action}AndExecute`) && Boolean(prepared.attempt_id)))
    ) {
      return {
        task_id: prepared.task_id ?? id,
        signature: "",
        ...(prepared.task_pda ? { task_pda: prepared.task_pda } : {}),
        attempt_id: prepared.attempt_id,
        open_competition: true,
        status: prepared.status ?? "verifying",
      };
    }

    const connection =
      this.signer?.chain === "solana"
        ? (opts?.connection ??
          (createSolanaJsonRpcClient(this.rpcUrl, {
            fetch: this.fetchImpl,
          }) as unknown as Connection))
        : opts?.connection;

    // When a Solana wallet holds less than MIN_SELF_PAID_SOLANA_BALANCE_LAMPORTS (2_550_000 lamports
    // for claim / atomic claim+submit) or MIN_POST_CLAIM_SUBMIT_SOLANA_BALANCE_LAMPORTS (50_000 lamports
    // for standalone submit) and receives a self-paid HTTP 200 transaction, onboard once and re-request.
    const preOnboardTx = resolveEncodedTx(prepared, `tasks.${action}AndExecute`);
    if (
      preOnboardTx &&
      sponsorMode !== "none" &&
      shouldAutoOnboard &&
      !this.autoOnboardAttempted &&
      connection &&
      this.signer?.chain === "solana" &&
      typeof connection.getBalance === "function"
    ) {
      let initialFeePayer: string | undefined;
      let bundlesClaim = action === "claim";
      try {
        const initialInspected = inspectTransaction(preOnboardTx);
        initialFeePayer = initialInspected.fee_payer;
        if (!bundlesClaim) {
          const claimDisc = shillbotInstructionDiscriminator("claim_task");
          const claimSessionDisc = shillbotInstructionDiscriminator("claim_task_session");
          bundlesClaim = initialInspected.instructions.some((ix) => {
            if (ix.program_id !== SHILLBOT_PROGRAM_ID_B58) return false;
            const d = Buffer.from(ix.data_base64, "base64");
            return (
              d.length >= 8 &&
              (d.subarray(0, 8).equals(claimDisc) || d.subarray(0, 8).equals(claimSessionDisc))
            );
          });
        }
      } catch {
        // Malformed transaction will fail closed during validation below.
      }
      if (initialFeePayer === this.signer.address) {
        const balanceLamports = await connection.getBalance(
          asSolanaPublicKey(this.signer.address) as unknown as PublicKey,
        );
        const minRequiredLamports = bundlesClaim
          ? MIN_SELF_PAID_SOLANA_BALANCE_LAMPORTS
          : MIN_POST_CLAIM_SUBMIT_SOLANA_BALANCE_LAMPORTS;
        if (balanceLamports < minRequiredLamports) {
          this.autoOnboardAttempted = true;
          let onboarded = false;
          try {
            await this.onboard();
            onboarded = true;
          } catch (onboardErr) {
            // E3-3: Standalone POST /agent/onboard is retired (HTTP 400) in favor of
            // zero-extraction atomic onboarding inside M2 build-verify. Degrade cleanly
            // instead of crashing default SwarmAgent flow.
            if (!isRetiredOnboardError(onboardErr)) {
              throw onboardErr;
            }
          }
          if (onboarded) {
            prepared = await requestPrepared("auto");
          }
        }
      }
    }

    const effectiveFeePayer =
      opts?.feePayer ??
      (sponsorMode === "none" && this.signer?.chain === "solana"
        ? this.signer.address
        : undefined);

    const hasConflictingBacker =
      effectiveFeePayer !== undefined &&
      opts?.backer !== undefined &&
      effectiveFeePayer !== opts.backer;
    let resolvedPayoutTo =
      sponsorMode === "none" || hasConflictingBacker
        ? opts?.payoutTo
        : connection && this.signer?.chain === "solana"
          ? await SwarmAgent.resolveVerifiedAdvancePayoutTo(
              prepared,
              this.signer.address,
              connection,
              opts?.payoutTo,
              effectiveFeePayer ?? opts?.backer,
            )
          : opts?.payoutTo;
    let payoutToResolved =
      sponsorMode === "none" ||
      hasConflictingBacker ||
      Boolean(connection && this.signer?.chain === "solana");

    // If Solana transaction is a gasless sponsor template (fee_payer !== wallet & unsigned by sponsor),
    // exchange it via POST /tasks/{id}/sponsor before signing locally.
    const preSponsorTx = resolveEncodedTx(prepared, `tasks.${action}AndExecute`);
    if (
      preSponsorTx &&
      sponsorMode !== "none" &&
      this.signer?.chain === "solana"
    ) {
      const expectedPreSponsorTaskPda = this.resolveExpectedSolanaTaskPda(
        action,
        prepared.task_pda,
        this.signer.address,
        {
          taskPda: opts?.taskPda,
          client: opts?.client,
          nonce: opts?.nonce,
          strictTaskPda: opts?.strictTaskPda,
        },
      );
      const inspected = validatePreparedTransaction(preSponsorTx, {
        action,
        network: this.network,
        wallet: this.signer.address,
        taskPda: expectedPreSponsorTaskPda,
        ...(effectiveFeePayer !== undefined ? { feePayer: effectiveFeePayer } : {}),
        ...(opts?.backer !== undefined ? { backer: opts.backer } : {}),
        ...(resolvedPayoutTo !== undefined ? { payoutTo: resolvedPayoutTo } : {}),
      });
      if (
        inspected.fee_payer !== this.signer.address &&
        !isFeePayerAlreadySigned(preSponsorTx)
      ) {
        const prevPayoutTo = prepared.payout_to ?? prepared.required_payout_to;
        const prevBacker = prepared.advance_backer;
        const sponsored = await this.shillbotClient.sponsorTask(id, {
          action,
          unsigned_transaction: preSponsorTx,
        });
        // F5-1 + ISA-SDK-8: Resolve sponsored tx canonically, verify message-byte & task_pda
        // invariance across the sponsor co-signing exchange, and overwrite `prepared.transaction`.
        const operation = `tasks.${action}AndExecute`;
        const sponsoredTx = resolveEncodedTx(sponsored, operation);
        const canonicalTx = sponsoredTx ?? preSponsorTx;
        if (sponsoredTx !== undefined) {
          assertSponsorExchangePreservesMessage(preSponsorTx, sponsoredTx, operation);
        }
        if (
          sponsored.task_pda !== undefined &&
          prepared.task_pda !== undefined &&
          sponsored.task_pda !== prepared.task_pda
        ) {
          throw new SwarmClientError({
            code: "TRANSACTION_MISMATCH",
            operation,
            message: `Sponsor endpoint mutated task_pda from ${prepared.task_pda} to ${sponsored.task_pda}`,
          });
        }
        const { co_signed_transaction: _prevCoSigned, ...basePrepared } = prepared;
        prepared = {
          ...basePrepared,
          ...sponsored,
          transaction: canonicalTx,
          ...(sponsored.co_signed_transaction ? { co_signed_transaction: canonicalTx } : {}),
          task_pda: sponsored.task_pda ?? prepared.task_pda,
        };
        const nextPayoutTo = prepared.payout_to ?? prepared.required_payout_to;
        if (
          opts?.payoutTo === undefined &&
          (canonicalTx !== preSponsorTx ||
            nextPayoutTo !== prevPayoutTo ||
            prepared.advance_backer !== prevBacker)
        ) {
          resolvedPayoutTo = undefined;
          payoutToResolved = false;
        }
      }
    }

    const expectedContentId =
      action === "submit" && contentId !== undefined && contentId !== ""
        ? contentId
        : undefined;

    return this.executePreparedAction(id, action, prepared, {
      connection,
      chain: opts?.chain,
      taskPda: opts?.taskPda,
      client: opts?.client,
      nonce: opts?.nonce,
      strictTaskPda: opts?.strictTaskPda,
      feePayer: effectiveFeePayer,
      backer: opts?.backer,
      payoutTo: resolvedPayoutTo,
      payoutToResolved,
      contentId: expectedContentId,
      expectedEvmCall: opts?.expectedEvmCall,
    });
  }

  /**
   * Resolve an authorized `payoutTo` pubkey (`P1-2` / `HIGH-02` / `P0-02` / `S16-P1-05` / `GHSA-p726-m6qx-p4rm`):
   * - If caller explicitly passed `explicitPayoutTo`, return it verbatim.
   * - If caller pinned self-paid mode (`explicitBackerOrFeePayer === walletAddress`), return `undefined`
   *   immediately so NO `Advance` redirect is ever auto-authorized in self-paid mode.
   * - Pin `allowedBacker = explicitBackerOrFeePayer ?? PINNED_ONBOARDING_BACKER` across BOTH the
   *   atomic onboarding branch and the on-chain `getAccountInfo` fallback branch.
   * - If the transaction itself is a zero-extraction atomic onboarding M2 bundle containing
   *   `extension_credit::open_advance(advance=candidatePayoutTo, backer=fee_payer, recipient=walletAddress)`,
   *   accept `advancePda(fee_payer, walletAddress)` ONLY when `fee_payer === allowedBacker`.
   * - Otherwise, NEVER trust `advance_backer` or `required_payout_to` from the API response alone:
   *   1. Require `candidatePayoutTo === advancePda(allowedBacker, walletAddress)` (and if
   *      `advance_backer` is provided, require `advance_backer === allowedBacker`).
   *   2. Fetch the PDA on-chain via `connection.getAccountInfo(candidatePk, "confirmed")` and require:
   *      - account exists (`acct !== null && acct.lamports > 0`),
   *      - `acct.owner.equals(EXTENSION_CREDIT_PROGRAM_ID)`,
   *      - valid 113-byte `Advance` account (`sha256("account:Advance")[0..8]`) with
   *        `decoded.backer === allowedBacker`, `recipient === walletAddress`,
   *        canonical `advancePda(decoded.backer, walletAddress) === candidatePk`,
   *        `backer === advance_backer` (when provided), and `recouped_lamports < advance_lamports`.
   *   3. On any mismatch or RPC error, return `undefined` so `validatePreparedTransaction`
   *      rejects any `set_payout_to` fail-closed.
   */
  private static async resolveVerifiedAdvancePayoutTo(
    prepared: PreparedTransactionResponse,
    walletAddress: string | undefined,
    connection: Connection,
    explicitPayoutTo?: string,
    explicitBackerOrFeePayer?: string,
  ): Promise<string | undefined> {
    if (explicitPayoutTo !== undefined) {
      return explicitPayoutTo;
    }
    const candidatePayoutTo = prepared.payout_to ?? prepared.required_payout_to ?? undefined;
    if (!walletAddress || !candidatePayoutTo) {
      return undefined;
    }
    if (explicitBackerOrFeePayer === walletAddress) {
      return undefined;
    }
    const allowedBacker = explicitBackerOrFeePayer ?? PINNED_ONBOARDING_BACKER;
    // Fail closed immediately if `transaction` and `co_signed_transaction` conflict (F5-1).
    const encodedTx = resolveEncodedTx(prepared, "agent.resolveVerifiedAdvancePayoutTo");
    try {
      const expectedRecipient = asSolanaPublicKey(walletAddress) as unknown as PublicKey;
      const allowedBackerPk = asSolanaPublicKey(allowedBacker) as unknown as PublicKey;
      let expectedBacker: PublicKey | undefined;
      let candidatePk: PublicKey;
      if (prepared.advance_backer) {
        expectedBacker = asSolanaPublicKey(prepared.advance_backer) as unknown as PublicKey;
        if (expectedBacker.toBase58() !== allowedBacker) {
          return undefined;
        }
        const derived = advancePda(expectedBacker, expectedRecipient);
        if (derived.toBase58() !== candidatePayoutTo) {
          return undefined;
        }
        candidatePk = derived;
      } else {
        candidatePk = asSolanaPublicKey(candidatePayoutTo) as unknown as PublicKey;
        if (!advancePda(allowedBackerPk, expectedRecipient).equals(candidatePk)) {
          return undefined;
        }
      }

      // Check whether this tx itself atomically opens the Advance PDA (`P0-02` / `S16-P1-05`).
      if (encodedTx) {
        try {
          const inspected = inspectTransaction(encodedTx);
          const openAdvDisc = openAdvanceDiscriminator();
          const creditId = EXTENSION_CREDIT_PROGRAM_ID.toBase58();
          const hasMatchingOpenAdvance = inspected.instructions.some((ix) => {
            if (ix.program_id !== creditId || ix.accounts.length !== 5) return false;
            const data = Buffer.from(ix.data_base64, "base64");
            if (data.length !== 16 || !data.subarray(0, 8).equals(openAdvDisc)) return false;
            const [advAcct, , backerAcct, recipientAcct] = ix.accounts;
            if (
              backerAcct !== inspected.fee_payer ||
              backerAcct !== allowedBacker ||
              recipientAcct !== walletAddress ||
              advAcct !== candidatePk.toBase58()
            ) {
              return false;
            }
            if (expectedBacker && backerAcct !== expectedBacker.toBase58()) {
              return false;
            }
            return advancePda(backerAcct, walletAddress).equals(candidatePk);
          });
          if (hasMatchingOpenAdvance) {
            return candidatePk.toBase58();
          }
        } catch {
          // Fall through to on-chain lookup; malformed txs fail closed in validatePreparedTransaction.
        }
      }

      const acct = await connection.getAccountInfo(candidatePk, "confirmed");
      if (!acct || acct.lamports <= 0) {
        return undefined;
      }
      if (!acct.owner.equals(EXTENSION_CREDIT_PROGRAM_ID)) {
        return undefined;
      }
      const decoded = decodeExtensionCreditAdvance(acct.data);
      if (!decoded) {
        return undefined;
      }
      if (decoded.backer.toBase58() !== allowedBacker) {
        return undefined;
      }
      if (expectedBacker && !decoded.backer.equals(expectedBacker)) {
        return undefined;
      }
      if (
        !decoded.recipient.equals(expectedRecipient) ||
        !advancePda(decoded.backer, expectedRecipient).equals(candidatePk) ||
        decoded.advanceLamports === 0n ||
        decoded.recoupedLamports >= decoded.advanceLamports
      ) {
        return undefined;
      }
      return candidatePk.toBase58();
    } catch {
      return undefined;
    }
  }

  private async executePreparedAction(
    id: string,
    action: Action,
    prepared: PreparedTransactionResponse,
    opts: {
      connection?: Connection;
      chain?: string;
      taskPda?: string;
      client?: string;
      nonce?: bigint | number | string;
      strictTaskPda?: boolean;
      expectedEscrowLamports?: bigint;
      expectedEscrowWei?: bigint;
      expectedEvmCall?: ExpectedEvmCallOptions;
      feePayer?: string;
      backer?: string;
      onboardingMode?: "forbid" | "auto_if_uninitialized" | "explicit_advance";
      payoutTo?: string;
      payoutToResolved?: boolean;
      contentId?: string;
    },
  ): Promise<ExecutedTaskResult> {
    const signer = this.requireSigner();

    if (prepared.evm_call && signer.chain === "evm") {
      return this.executeEvmAction(id, action, prepared, signer, {
        chain: opts.chain,
        expectedEscrowWei: opts.expectedEscrowWei,
        expectedEvmCall: opts.expectedEvmCall,
      });
    }
    if (signer.chain !== "solana") {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: `tasks.${action}AndExecute`,
        message: "Prepared transaction targets Solana, but configured signer is EVM",
      });
    }
    return this.executeSolanaAction(id, action, prepared, signer, opts);
  }

  private async executeEvmAction(
    id: string,
    action: Action,
    prepared: PreparedTransactionResponse,
    signer: EvmSwarmSigner,
    opts: {
      chain?: string;
      expectedEscrowWei?: bigint;
      expectedEvmCall?: ExpectedEvmCallOptions;
    } = {},
  ): Promise<ExecutedTaskResult> {
    if (!signer.sendTransaction) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: `tasks.${action}AndExecute`,
        message: "Configured EVM signer does not implement sendTransaction",
      });
    }
    // Check C9 spend cap first so spend cap errors use SPEND_CAP_EXCEEDED
    const rawVal = (prepared.evm_call as { value_wei?: unknown; value?: unknown })?.value_wei ??
      (prepared.evm_call as { value?: unknown })?.value ??
      "0";
    let callValueWei: bigint;
    try {
      if (typeof rawVal === "bigint") {
        callValueWei = rawVal;
      } else if (typeof rawVal === "string") {
        const trimmed = rawVal.trim();
        if (!trimmed) {
          throw new Error("empty value_wei");
        }
        callValueWei = BigInt(trimmed);
      } else if (typeof rawVal === "number" && Number.isSafeInteger(rawVal)) {
        callValueWei = BigInt(rawVal);
      } else {
        throw new Error(`unsupported value_wei type: ${typeof rawVal}`);
      }
    } catch {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation: `tasks.${action}AndExecute`,
        message: "Prepared EVM call value_wei is not a valid integer",
      });
    }
    if (callValueWei < 0n) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation: `tasks.${action}AndExecute`,
        message: "Prepared EVM call value_wei cannot be negative",
      });
    }
    if (action === "create" && callValueWei > this.maxEscrowSpendWei) {
      throw new SwarmClientError({
        code: "SPEND_CAP_EXCEEDED",
        operation: "campaigns.fundAndExecute",
        message: `EVM escrow value ${callValueWei} wei exceeds maxEscrowSpendWei (${this.maxEscrowSpendWei})`,
      });
    }
    const evmExp = opts.expectedEvmCall;
    const inferredTaskId =
      action !== "create" && evmExp?.taskId === undefined && /^\d+$/.test(id.trim())
        ? BigInt(id.trim())
        : evmExp?.taskId;
    const validated = validatePreparedEvmCall(prepared.evm_call, {
      action,
      network: this.network,
      chain: opts.chain,
      maxValueWei: action === "create" ? this.maxEscrowSpendWei : 0n,
      ...(inferredTaskId !== undefined ? { taskId: inferredTaskId } : {}),
      ...(evmExp?.contentIdHash !== undefined ? { contentIdHash: evmExp.contentIdHash } : {}),
      ...(evmExp?.artifactHash !== undefined ? { artifactHash: evmExp.artifactHash } : {}),
      ...(evmExp?.statementCommitment !== undefined
        ? { statementCommitment: evmExp.statementCommitment }
        : {}),
      ...(evmExp?.policyId !== undefined ? { policyId: evmExp.policyId } : {}),
      ...(evmExp?.verificationKind !== undefined
        ? { verificationKind: evmExp.verificationKind }
        : {}),
      ...(evmExp?.deadline !== undefined ? { deadline: evmExp.deadline } : {}),
      ...(evmExp?.requiresApproval !== undefined
        ? { requiresApproval: evmExp.requiresApproval }
        : {}),
      ...(evmExp?.score !== undefined ? { score: evmExp.score } : {}),
    });
    const expectedValueWei = evmExp?.valueWei ?? opts.expectedEscrowWei;
    if (expectedValueWei !== undefined && validated.value !== expectedValueWei) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation: action === "create" ? "campaigns.fundAndExecute" : `tasks.${action}AndExecute`,
        message: `Prepared EVM call value ${validated.value} wei differs from requested ${expectedValueWei} wei`,
      });
    }
    if (signer.chainId !== undefined) {
      const normalizedSignerChain = normalizeEvmChainId(signer.chainId);
      if (normalizedSignerChain !== validated.chain) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: `tasks.${action}AndExecute`,
          message: `EVM signer chain ${normalizedSignerChain} differs from validated call chain ${validated.chain}`,
        });
      }
    }
    const caipMatch = /^eip155:(\d+)$/.exec(validated.chain);
    const numericChainId = caipMatch ? Number(caipMatch[1]) : undefined;
    const txHash = await signer.sendTransaction({
      to: validated.to,
      data: validated.data,
      value: validated.value,
      chain: validated.chain,
      ...(numericChainId !== undefined && Number.isSafeInteger(numericChainId)
        ? { chainId: numericChainId }
        : {}),
      maxFeePerGas: this.maxNetworkFeeWei,
    });
    const confirmation = await this.shillbotClient.confirmTask(id, {
      tx_signature: txHash,
      action,
      task_pda: prepared.task_pda,
    });
    return {
      task_id: id,
      signature: txHash,
      task_pda: prepared.task_pda,
      confirmation,
    };
  }

  private async executeSolanaAction(
    id: string,
    action: Action,
    prepared: PreparedTransactionResponse,
    signer: SolanaSwarmSigner,
    opts: {
      connection?: Connection;
      taskPda?: string;
      client?: string;
      nonce?: bigint | number | string;
      strictTaskPda?: boolean;
      expectedEscrowLamports?: bigint;
      feePayer?: string;
      backer?: string;
      onboardingMode?: "forbid" | "auto_if_uninitialized" | "explicit_advance";
      payoutTo?: string;
      payoutToResolved?: boolean;
      contentId?: string;
    },
  ): Promise<ExecutedTaskResult> {
    const encodedTx = resolveEncodedTx(prepared, `tasks.${action}AndExecute`) ?? "";
    if (!encodedTx) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation: `tasks.${action}AndExecute`,
        message: `Server response for ${action} omitted base64 transaction`,
      });
    }

    if (action === "create") {
      const txEscrow = extractCreateEscrowLamports(encodedTx);
      if (txEscrow !== undefined && txEscrow > this.maxEscrowSpendLamports) {
        throw new SwarmClientError({
          code: "SPEND_CAP_EXCEEDED",
          operation: "campaigns.fundAndExecute",
          message: `Prepared create_task escrow ${txEscrow} lamports exceeds maxEscrowSpendLamports (${this.maxEscrowSpendLamports})`,
        });
      }
    }

    // C9 Network Fee Cap check first so fee cap breaches report SPEND_CAP_EXCEEDED
    let preInspected;
    try {
      preInspected = inspectTransaction(encodedTx);
    } catch (err) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation: `tasks.${action}AndExecute`,
        message: err instanceof Error ? err.message : `Malformed transaction: ${String(err)}`,
      });
    }
    const estimatedFeeLamports = estimateSolanaNetworkFeeLamports(preInspected, signer.address);
    if (estimatedFeeLamports > this.maxNetworkFeeLamports) {
      throw new SwarmClientError({
        code: "SPEND_CAP_EXCEEDED",
        operation: `tasks.${action}AndExecute`,
        message: `Estimated Solana network fee ${estimatedFeeLamports} lamports exceeds maxNetworkFeeLamports (${this.maxNetworkFeeLamports})`,
      });
    }

    const connection =
      opts.connection ??
      (createSolanaJsonRpcClient(this.rpcUrl, {
        fetch: this.fetchImpl,
      }) as unknown as Connection);
    // S16-P1-05 + ISA-SDK-2: Reject unsolicited atomic onboarding bundles on wallets that already
    // have an initialized on-chain AgentState (prevents unsolicited open_advance / AdvanceDefaulted
    // griefing). Decoupled from `feePayer` and `payoutTo`: ONLY explicit `opts.backer` (or
    // `onboardingMode === "explicit_advance"`) skips the AgentState check, and missing
    // `connection.getAccountInfo` fails closed rather than silently skipping.
    if (action === "verify" && hasOpenAdvanceInstruction(preInspected)) {
      const onboardingMode =
        opts.onboardingMode ??
        (opts.backer !== undefined ? "explicit_advance" : "auto_if_uninitialized");
      if (onboardingMode === "forbid") {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "tasks.verifyAndExecute",
          message:
            'Refusing atomic open_advance onboarding bundle: onboardingMode is "forbid"',
        });
      }
      if (onboardingMode === "auto_if_uninitialized") {
        if (typeof connection.getAccountInfo !== "function") {
          throw new SwarmClientError({
            code: "TRANSACTION_MISMATCH",
            operation: "tasks.verifyAndExecute",
            message:
              "Refusing atomic open_advance onboarding bundle: RPC connection lacks getAccountInfo to verify AgentState does not exist",
          });
        }
        const existingAgentState = await connection.getAccountInfo(
          agentStatePda(asSolanaPublicKey(signer.address)),
          "confirmed",
        );
        if (existingAgentState !== null && existingAgentState.lamports > 0) {
          throw new SwarmClientError({
            code: "TRANSACTION_MISMATCH",
            operation: "tasks.verifyAndExecute",
            message:
              "Refusing unsolicited atomic onboarding bundle: wallet AgentState already exists on-chain",
          });
        }
      }
    }

    const expectedTaskPda = this.resolveExpectedSolanaTaskPda(
      action,
      prepared.task_pda,
      signer.address,
      {
        taskPda: opts.taskPda,
        client: opts.client,
        nonce: opts.nonce,
        strictTaskPda: opts.strictTaskPda,
      },
    );
    const hasConflictingBacker =
      opts.feePayer !== undefined &&
      opts.backer !== undefined &&
      opts.feePayer !== opts.backer &&
      !(action === "finalize" && opts.feePayer === signer.address);
    const explicitBackerOrFeePayer =
      action === "finalize" ? (opts.backer ?? opts.feePayer) : (opts.feePayer ?? opts.backer);
    const resolvedPayoutTo =
      opts.payoutToResolved || hasConflictingBacker
        ? opts.payoutTo
        : await SwarmAgent.resolveVerifiedAdvancePayoutTo(
            prepared,
            signer.address,
            connection,
            opts.payoutTo,
            explicitBackerOrFeePayer,
          );
    const expected = {
      action,
      network: this.network,
      wallet: signer.address,
      taskPda: expectedTaskPda,
      ...(opts.feePayer !== undefined ? { feePayer: opts.feePayer } : {}),
      ...(opts.backer !== undefined ? { backer: opts.backer } : {}),
      ...(resolvedPayoutTo !== undefined ? { payoutTo: resolvedPayoutTo } : {}),
      ...(opts.contentId !== undefined ? { contentId: opts.contentId } : {}),
      ...(action === "create" && opts.expectedEscrowLamports !== undefined
        ? { escrowLamports: opts.expectedEscrowLamports }
        : {}),
    };
    validatePreparedTransaction(encodedTx, expected);

    await assertSolanaConnectionMatchesNetwork(
      connection as unknown as {
        getGenesisHash?: () => Promise<string>;
        rpcEndpoint?: string;
      },
      this.network,
      {
        ...(opts.connection ? {} : { rpcUrl: this.rpcUrl }),
        fetchImpl: this.fetchImpl,
      },
    );

    const signature = await signBroadcastPreparedTransaction({
      connection,
      transaction: encodedTx,
      expected,
      sign: (tx) => signer.signTransaction(tx),
      fetchImpl: this.fetchImpl,
      ...(opts.connection ? {} : { rpcUrl: this.rpcUrl }),
    });

    const confirmation = await this.shillbotClient.confirmTask(id, {
      tx_signature: signature,
      action,
      task_pda: expectedTaskPda ?? prepared.task_pda,
    });

    return {
      task_id: id,
      signature,
      task_pda: prepared.task_pda,
      confirmation,
      ...(prepared.attempt_id !== undefined ? { attempt_id: prepared.attempt_id } : {}),
      ...(prepared.onboarded_advance_tx !== undefined
        ? { onboarded_advance_tx: prepared.onboarded_advance_tx }
        : {}),
    };
  }

  static adviseNextAction(task: Record<string, unknown>, nowMs = Date.now()): NextTaskAction {
    const rawState = String(task.state ?? task.status ?? "").trim().toLowerCase();
    const rawPlatform = task.platform;
    const normalizedPlatform =
      typeof rawPlatform === "string" ? rawPlatform.trim().toLowerCase() : undefined;
    const isOpenCompetition =
      rawPlatform === 10 ||
      rawPlatform === 11 ||
      normalizedPlatform === "10" ||
      normalizedPlatform === "11" ||
      normalizedPlatform === "lean_proof" ||
      normalizedPlatform === "onchain_action";
    if (rawState === "open") {
      if (isOpenCompetition) {
        const latestAttempt =
          task.my_latest_attempt && typeof task.my_latest_attempt === "object"
            ? (task.my_latest_attempt as Record<string, unknown>)
            : undefined;
        const attemptStatus =
          typeof latestAttempt?.status === "string"
            ? latestAttempt.status.trim().toLowerCase()
            : "";
        if (attemptStatus === "passed") {
          return { step: "verify" };
        }
        if (attemptStatus === "verifying") {
          return { step: "wait_attestation" };
        }
        return { step: "submit" };
      }
      return { step: "claim" };
    }
    if (rawState === "claimed") {
      return { step: "submit" };
    }
    if (rawState === "submitted" || rawState === "pending_approval" || rawState === "approved") {
      if (
        rawState === "pending_approval" ||
        (rawState === "submitted" && task.requires_approval === true && !task.approved_at)
      ) {
        return { step: "wait_attestation" };
      }
      const attestationReadyMs =
        parseTimestampMs(task.attestation_ready_at) ??
        parseTimestampMs(task.verify_not_before) ??
        parseTimestampMs(task.not_before);
      if (attestationReadyMs !== undefined && attestationReadyMs > nowMs) {
        return {
          step: "wait_attestation",
          not_before: new Date(attestationReadyMs).toISOString(),
        };
      }
      if (
        task.composite_score === null &&
        task.verification_hash === undefined &&
        attestationReadyMs === undefined &&
        task.awaiting_attestation === true
      ) {
        return { step: "wait_attestation" };
      }
      return { step: "verify" };
    }
    if (rawState === "verified") {
      const challengeDeadlineMs =
        parseTimestampMs(task.challenge_deadline) ??
        parseTimestampMs(task.challengeDeadline) ??
        parseTimestampMs(task.finalize_not_before);
      if (challengeDeadlineMs !== undefined && challengeDeadlineMs > nowMs) {
        return {
          step: "wait_challenge",
          not_before: new Date(challengeDeadlineMs).toISOString(),
        };
      }
      return { step: "finalize" };
    }
    return { step: "done" };
  }
}

export function createSwarmAgent(options: SwarmAgentOptions = {}): SwarmAgent {
  return new SwarmAgent(options);
}
