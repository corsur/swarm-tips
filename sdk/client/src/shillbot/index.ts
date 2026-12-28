import { Buffer } from "buffer";
import { sha256 } from "js-sha256";
import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import {
  SHILLBOT_PROGRAM_ID,
  agentStatePda,
  buildShillbotInstruction,
  clientStatePda,
  globalStatePda,
  shillbotInstructionDiscriminator,
  taskPda,
} from "../contracts/shillbot.js";
import type {
  BlockhashWithExpiryBlockHeight,
  Connection,
  PublicKey,
  Transaction,
  TransactionInstruction,
  VersionedTransaction,
} from "@solana/web3.js";
import {
  WireSolanaTransaction,
  asSolanaPublicKey,
  createTransactionInstruction,
  findProgramAddressSync,
  inspectSolanaTransaction,
  serializeUnsignedSolanaTransaction,
  type SolanaInstructionInput,
} from "../solana/primitives.js";

export {
  COORDINATION_GAME_IDL,
  COORDINATION_GAME_PROGRAM_ID,
  type CoordinationGame,
} from "../contracts/coordination-game.js";
export {
  SHILLBOT_IDL,
  SHILLBOT_PROGRAM_ID,
  agentStatePda,
  buildShillbotInstruction,
  clientStatePda,
  globalStatePda,
  shillbotInstructionDiscriminator,
  taskPda,
  type BuildShillbotInstructionRequest,
  type Shillbot,
} from "../contracts/shillbot.js";

export const SCHEMA_VERSION = "swarm.shillbot.transaction-intent/v1" as const;
export const EXTENSION_CREDIT_PROGRAM_ID: PublicKey = asSolanaPublicKey(
  PLATFORM_CONSTANTS.programs.extension_credit_sol
) as unknown as PublicKey;
export const EXTENSION_REGISTRY_PROGRAM_ID: PublicKey = asSolanaPublicKey(
  PLATFORM_CONSTANTS.programs.extension_registry_sol
) as unknown as PublicKey;
/** Serialized byte size of `shillbot::state::AgentState`. */
export const AGENT_STATE_SPACE = 90;
/** Live Solana rent-exempt balance for `AgentState` (90 bytes): 561,350 lamports under SIMD-0194. */
export const AGENT_STATE_RENT_LAMPORTS = 561_350n;
/** On-chain `extension-credit` minimum advance floor (`0.001 SOL`). */
export const MIN_ONBOARD_ADVANCE_LAMPORTS = 1_000_000n;
/** Strict upper bound on `open_advance.advance_lamports` inside an atomic onboarding M2 bundle. */
export const MAX_ATOMIC_ONBOARD_ADVANCE_LAMPORTS = 1_600_000n;
/** Minimum `extension-registry` vouch bond (`0.001 SOL`). */
export const ONBOARD_BOND_LAMPORTS = 1_000_000n;

export function extensionPda(
  extender: PublicKey | string,
  recipient: PublicKey | string
): PublicKey {
  return findProgramAddressSync(
    [
      Buffer.from("extension"),
      asSolanaPublicKey(extender).toBuffer(),
      asSolanaPublicKey(recipient).toBuffer(),
    ],
    EXTENSION_REGISTRY_PROGRAM_ID
  )[0] as unknown as PublicKey;
}

export function advancePda(
  backer: PublicKey | string,
  agent: PublicKey | string
): PublicKey {
  return findProgramAddressSync(
    [
      Buffer.from("advance"),
      asSolanaPublicKey(backer).toBuffer(),
      asSolanaPublicKey(agent).toBuffer(),
    ],
    EXTENSION_CREDIT_PROGRAM_ID
  )[0] as unknown as PublicKey;
}

export function submitExtensionDiscriminator(): Buffer {
  return Buffer.from(sha256.arrayBuffer("global:submit_extension")).subarray(
    0,
    8
  );
}

export function openAdvanceDiscriminator(): Buffer {
  return Buffer.from(sha256.arrayBuffer("global:open_advance")).subarray(0, 8);
}

export function routeAndRecoupDiscriminator(): Buffer {
  return Buffer.from(sha256.arrayBuffer("global:route_and_recoup")).subarray(
    0,
    8
  );
}

/** Exact Anchor account byte length of `extension-credit` `Advance` (`8 + 32 + 32 + 8 + 8 + 8 + 1 + 16 = 113`). */
export const ADVANCE_ACCOUNT_SPACE = 113;

export function advanceAccountDiscriminator(): Buffer {
  return Buffer.from(sha256.arrayBuffer("account:Advance")).subarray(0, 8);
}

export interface DecodedAdvanceAccount {
  backer: PublicKey;
  recipient: PublicKey;
  advanceLamports: bigint;
  recoupedLamports: bigint;
}

/**
 * Decode an on-chain `extension-credit` `Advance` account (`programs/extension-credit/src/state/advance.rs`).
 * Returns `null` if the length (`113` bytes) or 8-byte Anchor discriminator (`account:Advance`) does not match.
 */
export function decodeExtensionCreditAdvance(
  data: Uint8Array
): DecodedAdvanceAccount | null {
  const buf = Buffer.from(data.buffer, data.byteOffset, data.byteLength);
  if (buf.length !== ADVANCE_ACCOUNT_SPACE) {
    return null;
  }
  if (!buf.subarray(0, 8).equals(advanceAccountDiscriminator())) {
    return null;
  }
  const backer = asSolanaPublicKey(buf.subarray(8, 40)) as unknown as PublicKey;
  const recipient = asSolanaPublicKey(buf.subarray(40, 72)) as unknown as PublicKey;
  const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  const advanceLamports = view.getBigUint64(72, true);
  const recoupedLamports = view.getBigUint64(80, true);
  return {
    backer,
    recipient,
    advanceLamports,
    recoupedLamports,
  };
}

export function buildRouteAndRecoupInstruction(accounts: {
  advance: PublicKey | string;
  backer: PublicKey | string;
  recipient: PublicKey | string;
}): TransactionInstruction {
  return createTransactionInstruction({
    programId: asSolanaPublicKey(EXTENSION_CREDIT_PROGRAM_ID),
    keys: [
      { pubkey: asSolanaPublicKey(accounts.advance), isSigner: false, isWritable: true },
      { pubkey: asSolanaPublicKey(accounts.backer), isSigner: false, isWritable: true },
      { pubkey: asSolanaPublicKey(accounts.recipient), isSigner: false, isWritable: true },
    ],
    data: routeAndRecoupDiscriminator(),
  }) as unknown as TransactionInstruction;
}

export function requestUnbondDiscriminator(): Buffer {
  return Buffer.from(sha256.arrayBuffer("global:request_unbond")).subarray(0, 8);
}

export function withdrawExtensionDiscriminator(): Buffer {
  return Buffer.from(sha256.arrayBuffer("global:withdraw_extension")).subarray(0, 8);
}

export function closeAdvanceDiscriminator(): Buffer {
  return Buffer.from(sha256.arrayBuffer("global:close_advance")).subarray(0, 8);
}

export function markDefaultDiscriminator(): Buffer {
  return Buffer.from(sha256.arrayBuffer("global:mark_default")).subarray(0, 8);
}

export function buildSubmitExtensionInstruction(input: {
  extender: PublicKey | string;
  recipient: PublicKey | string;
  extensionType?: number;
  bondLamports: bigint;
}): TransactionInstruction {
  const extPda = extensionPda(input.extender, input.recipient);
  const data = Buffer.alloc(8 + 1 + 8);
  submitExtensionDiscriminator().copy(data, 0);
  data.writeUInt8(input.extensionType ?? 0, 8);
  data.writeBigUInt64LE(input.bondLamports, 9);
  return createTransactionInstruction({
    programId: asSolanaPublicKey(EXTENSION_REGISTRY_PROGRAM_ID),
    keys: [
      { pubkey: asSolanaPublicKey(extPda), isSigner: false, isWritable: true },
      { pubkey: asSolanaPublicKey(input.extender), isSigner: true, isWritable: true },
      { pubkey: asSolanaPublicKey(input.recipient), isSigner: false, isWritable: false },
      { pubkey: asSolanaPublicKey("11111111111111111111111111111111"), isSigner: false, isWritable: false },
    ],
    data,
  }) as unknown as TransactionInstruction;
}

export function buildRequestUnbondInstruction(accounts: {
  extender: PublicKey | string;
  recipient: PublicKey | string;
}): TransactionInstruction {
  const extPda = extensionPda(accounts.extender, accounts.recipient);
  return createTransactionInstruction({
    programId: asSolanaPublicKey(EXTENSION_REGISTRY_PROGRAM_ID),
    keys: [
      { pubkey: asSolanaPublicKey(extPda), isSigner: false, isWritable: true },
      { pubkey: asSolanaPublicKey(accounts.extender), isSigner: true, isWritable: false },
      { pubkey: asSolanaPublicKey(accounts.recipient), isSigner: false, isWritable: false },
    ],
    data: requestUnbondDiscriminator(),
  }) as unknown as TransactionInstruction;
}

export function buildWithdrawExtensionInstruction(accounts: {
  extender: PublicKey | string;
  recipient: PublicKey | string;
}): TransactionInstruction {
  const extPda = extensionPda(accounts.extender, accounts.recipient);
  return createTransactionInstruction({
    programId: asSolanaPublicKey(EXTENSION_REGISTRY_PROGRAM_ID),
    keys: [
      { pubkey: asSolanaPublicKey(extPda), isSigner: false, isWritable: true },
      { pubkey: asSolanaPublicKey(accounts.extender), isSigner: true, isWritable: true },
      { pubkey: asSolanaPublicKey(accounts.recipient), isSigner: false, isWritable: false },
    ],
    data: withdrawExtensionDiscriminator(),
  }) as unknown as TransactionInstruction;
}

export function buildOpenAdvanceInstruction(input: {
  backer: PublicKey | string;
  recipient: PublicKey | string;
  advanceLamports: bigint;
}): TransactionInstruction {
  const advPda = advancePda(input.backer, input.recipient);
  const extPda = extensionPda(input.backer, input.recipient);
  const data = Buffer.alloc(8 + 8);
  openAdvanceDiscriminator().copy(data, 0);
  data.writeBigUInt64LE(input.advanceLamports, 8);
  return createTransactionInstruction({
    programId: asSolanaPublicKey(EXTENSION_CREDIT_PROGRAM_ID),
    keys: [
      { pubkey: asSolanaPublicKey(advPda), isSigner: false, isWritable: true },
      { pubkey: asSolanaPublicKey(extPda), isSigner: false, isWritable: false },
      { pubkey: asSolanaPublicKey(input.backer), isSigner: true, isWritable: true },
      { pubkey: asSolanaPublicKey(input.recipient), isSigner: false, isWritable: true },
      { pubkey: asSolanaPublicKey("11111111111111111111111111111111"), isSigner: false, isWritable: false },
    ],
    data,
  }) as unknown as TransactionInstruction;
}

export function buildCloseAdvanceInstruction(accounts: {
  backer: PublicKey | string;
  recipient: PublicKey | string;
}): TransactionInstruction {
  const advPda = advancePda(accounts.backer, accounts.recipient);
  return createTransactionInstruction({
    programId: asSolanaPublicKey(EXTENSION_CREDIT_PROGRAM_ID),
    keys: [
      { pubkey: asSolanaPublicKey(advPda), isSigner: false, isWritable: true },
      { pubkey: asSolanaPublicKey(accounts.backer), isSigner: true, isWritable: true },
      { pubkey: asSolanaPublicKey(accounts.recipient), isSigner: false, isWritable: false },
    ],
    data: closeAdvanceDiscriminator(),
  }) as unknown as TransactionInstruction;
}

export function buildMarkDefaultInstruction(accounts: {
  backer: PublicKey | string;
  recipient: PublicKey | string;
}): TransactionInstruction {
  const advPda = advancePda(accounts.backer, accounts.recipient);
  return createTransactionInstruction({
    programId: asSolanaPublicKey(EXTENSION_CREDIT_PROGRAM_ID),
    keys: [
      { pubkey: asSolanaPublicKey(advPda), isSigner: false, isWritable: true },
      { pubkey: asSolanaPublicKey(accounts.backer), isSigner: true, isWritable: true },
      { pubkey: asSolanaPublicKey(accounts.recipient), isSigner: false, isWritable: false },
    ],
    data: markDefaultDiscriminator(),
  }) as unknown as TransactionInstruction;
}

export type Action =
  | "create"
  | "claim"
  | "submit"
  | "approve"
  | "verify"
  | "finalize"
  | "expire";
export type Risk = "earn" | "spend" | "escrow_control";
export type Network = "mainnet" | "devnet";
export type TransactionVersion = "legacy" | "v0";

export interface TransactionIntent {
  version: typeof SCHEMA_VERSION;
  action: Action;
  network: Network;
  wallet: string;
  task_pda: string;
  program_id: string;
  fee_payer: string;
  accounts: string[];
  signers: string[];
  movements: Array<{
    asset: string;
    from: string;
    to: string;
    amount?: string;
    condition: string;
  }>;
  risk: Risk;
  arguments: Record<string, string | number | boolean>;
  digest: string;
}

export interface BuiltTransaction {
  unsigned_tx: string;
  transaction_intent: TransactionIntent;
}

export interface CommonBuild {
  action: Action;
  wallet: string;
  network: Network;
  recentBlockhash: string;
  version?: TransactionVersion;
}

export interface CreateBuild extends CommonBuild {
  action: "create";
  nonce: string;
  escrowLamports: string;
  contentHash: string;
  deadline: string;
  submitMargin: string;
  claimBuffer: string;
  platform: number;
  attestationDelayOverride: number;
  challengeWindowOverride: number;
  verificationTimeoutOverride: number;
  requiresApproval: boolean;
  verificationKind: number;
}

export interface ClaimBuild extends CommonBuild {
  action: "claim";
  taskPda: string;
  sponsor?: string;
  /** Authorized repayment destination when sponsorship has an open advance. */
  payoutTo?: string;
}

export interface ApproveBuild extends CommonBuild {
  action: "approve";
  taskPda: string;
}

export interface SubmitBuild extends CommonBuild {
  action: "submit";
  taskPda: string;
  contentId: string;
  sponsor?: string;
}

export interface VerifyBuild extends CommonBuild {
  action: "verify";
  taskPda: string;
  switchboardFeed: string;
  compositeScore: string;
  verificationHash: string;
  /** The exact Switchboard crank instructions obtained from its gateway SDK. */
  crankInstructions: TransactionInstruction[];
}

export interface FinalizeBuild extends CommonBuild {
  action: "finalize";
  taskPda: string;
  agent: string;
  client: string;
  treasury: string;
  /** Optional true agent pubkey whose `AgentState` PDA is appended as remaining account `[5]`. */
  agentStateOwner?: string;
  /** Optional `extension-credit` backer pubkey to bundle atomic `route_and_recoup` after `finalize_task`. */
  recoupBacker?: string;
  /** Optional `extension-credit` recipient pubkey (defaults to `agentStateOwner ?? wallet`) for `route_and_recoup`. */
  recoupRecipient?: string;
}

export interface ExpireBuild extends CommonBuild {
  action: "expire";
  taskPda: string;
  /** Campaign client receiving the escrow refund (defaults to `wallet`). */
  client?: string;
  /** Optional claimed agent pubkey whose `AgentState` PDA is appended as remaining account `[3]`. */
  claimedAgent?: string;
}

export type BuildRequest =
  | CreateBuild
  | ClaimBuild
  | ApproveBuild
  | SubmitBuild
  | VerifyBuild
  | FinalizeBuild
  | ExpireBuild;

export function buildInstruction(
  request: BuildRequest
): TransactionInstruction {
  const wallet = asSolanaPublicKey(request.wallet);
  if (request.action === "create") {
    const nonce = BigInt(request.nonce);
    return buildShillbotInstruction({
      name: "create_task",
      accounts: {
        global_state: globalStatePda(),
        task: taskPda(nonce, wallet),
        client_state: clientStatePda(wallet),
        client: wallet,
      },
      args: {
        nonce: request.nonce,
        escrow_lamports: request.escrowLamports,
        content_hash: Array.from(Buffer.from(request.contentHash, "hex")),
        deadline: request.deadline,
        submit_margin: request.submitMargin,
        claim_buffer: request.claimBuffer,
        platform: request.platform,
        attestation_delay_override: request.attestationDelayOverride,
        challenge_window_override: request.challengeWindowOverride,
        verification_timeout_override: request.verificationTimeoutOverride,
        requires_approval: request.requiresApproval,
        verification_kind: request.verificationKind,
      },
    });
  }

  const task = asSolanaPublicKey(request.taskPda);
  if (request.action === "claim") {
    return buildShillbotInstruction({
      name: "claim_task",
      accounts: {
        task,
        global_state: globalStatePda(),
        agent_state: agentStatePda(wallet),
        agent: wallet,
      },
    });
  }
  if (request.action === "submit") {
    return buildShillbotInstruction({
      name: "submit_work",
      accounts: {
        task,
        global_state: globalStatePda(),
        agent_state: agentStatePda(wallet),
        agent: wallet,
      },
      args: { content_id: Buffer.from(request.contentId, "utf8") },
    });
  }
  if (request.action === "approve") {
    return buildShillbotInstruction({
      name: "approve_task",
      accounts: { task, client: wallet },
    });
  }
  if (request.action === "verify") {
    return buildShillbotInstruction({
      name: "verify_task",
      accounts: {
        task,
        global_state: globalStatePda(),
        switchboard_feed: request.switchboardFeed,
      },
      args: {
        composite_score: request.compositeScore,
        verification_hash: Array.from(
          Buffer.from(request.verificationHash, "hex")
        ),
      },
    });
  }
  if (request.action === "expire") {
    const ix = buildShillbotInstruction({
      name: "expire_task",
      accounts: {
        task,
        global_state: globalStatePda(),
        client: request.client ?? wallet,
      },
    });
    if (request.claimedAgent) {
      ix.keys.push({
        pubkey: agentStatePda(asSolanaPublicKey(request.claimedAgent)),
        isSigner: false,
        isWritable: true,
      });
    }
    return ix;
  }
  const finalize = request;
  const ix = buildShillbotInstruction({
    name: "finalize_task",
    accounts: {
      task,
      global_state: globalStatePda(),
      agent: finalize.agent,
      client: finalize.client,
      treasury: finalize.treasury,
    },
  });
  if (finalize.agentStateOwner) {
    ix.keys.push({
      pubkey: agentStatePda(asSolanaPublicKey(finalize.agentStateOwner)),
      isSigner: false,
      isWritable: true,
    });
  }
  return ix;
}

function payoutInstruction(
  request: ClaimBuild
): TransactionInstruction | undefined {
  if (!request.payoutTo) return undefined;
  return buildShillbotInstruction({
    name: "set_payout_to",
    accounts: { task: request.taskPda, agent: request.wallet },
    args: { payout_to: asSolanaPublicKey(request.payoutTo) },
  });
}

function stable(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(stable);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .filter(([, child]) => child !== undefined)
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([key, child]) => [key, stable(child)])
    );
  }
  return value;
}

export function intentDigest(
  intent: Omit<TransactionIntent, "digest">
): string {
  return sha256(JSON.stringify(stable(intent)));
}

function actionRisk(action: Action): Risk {
  if (action === "create") return "spend";
  if (action === "approve" || action === "expire") return "escrow_control";
  return "earn";
}

function serializeUnsigned(
  payer: PublicKey | ReturnType<typeof asSolanaPublicKey>,
  blockhash: string,
  instructions: TransactionInstruction[],
  version: TransactionVersion
): string {
  return serializeUnsignedSolanaTransaction({
    feePayer: payer,
    recentBlockhash: blockhash,
    instructions: instructions as unknown as SolanaInstructionInput[],
    version,
  });
}

export function buildTransaction(request: BuildRequest): BuiltTransaction {
  const lifecycle = buildInstruction(request);
  const sponsor =
    request.action === "claim" || request.action === "submit"
      ? request.sponsor
      : undefined;
  const payer = asSolanaPublicKey(sponsor ?? request.wallet);
  const companions =
    request.action === "verify"
      ? request.crankInstructions
      : request.action === "claim"
      ? [payoutInstruction(request)].filter(
          (ix): ix is TransactionInstruction => ix !== undefined
        )
      : request.action === "finalize" && request.recoupBacker
      ? [
          buildRouteAndRecoupInstruction({
            advance: request.agent,
            backer: request.recoupBacker,
            recipient:
              request.recoupRecipient ??
              request.agentStateOwner ??
              request.wallet,
          }),
        ]
      : [];
  // set_payout_to authorizes against task.agent (after claim_task), and
  // route_and_recoup sweeps after finalize_task lands escrow in the Advance PDA.
  const instructions =
    request.action === "claim" || request.action === "finalize"
      ? [lifecycle, ...companions]
      : [...companions, lifecycle];
  const unsignedTx = serializeUnsigned(
    payer,
    request.recentBlockhash,
    instructions,
    request.version ?? (request.action === "verify" ? "v0" : "legacy")
  );
  const task =
    lifecycle.keys[request.action === "create" ? 1 : 0].pubkey.toBase58();
  const accounts = lifecycle.keys.map((key) => key.pubkey.toBase58());
  const signers = inspectTransaction(unsignedTx).signers;
  const movements =
    request.action === "create"
      ? [
          {
            asset: "SOL",
            from: request.wallet,
            to: task,
            amount: request.escrowLamports,
            condition: "escrow deposit",
          },
        ]
      : request.action === "approve"
      ? [
          {
            asset: "escrow control",
            from: task,
            to: task,
            condition: "authorizes verification; no immediate transfer",
          },
        ]
      : [];
  const actionArguments = Object.fromEntries(
    Object.entries(request).filter(
      ([key, value]) =>
        ![
          "action",
          "wallet",
          "network",
          "recentBlockhash",
          "version",
          "sponsor",
          "crankInstructions",
        ].includes(key) &&
        ["string", "number", "boolean"].includes(typeof value)
    )
  ) as Record<string, string | number | boolean>;
  const withoutDigest: Omit<TransactionIntent, "digest"> = {
    version: SCHEMA_VERSION,
    action: request.action,
    network: request.network,
    wallet: request.wallet,
    task_pda: task,
    program_id: SHILLBOT_PROGRAM_ID.toBase58(),
    fee_payer: payer.toBase58(),
    accounts,
    signers,
    movements,
    risk: actionRisk(request.action),
    arguments: actionArguments,
  };
  return {
    unsigned_tx: unsignedTx,
    transaction_intent: {
      ...withoutDigest,
      digest: intentDigest(withoutDigest),
    },
  };
}

export interface TransactionInspection {
  version: TransactionVersion;
  fee_payer: string;
  signers: string[];
  instructions: Array<{
    program_id: string;
    accounts: string[];
    data_base64: string;
  }>;
}

const COMPUTE_BUDGET_PROGRAM_ID = "ComputeBudget111111111111111111111111111111";
const SECP256K1_PROGRAM_ID = "KeccakSecp256k11111111111111111111111111111";
const SWITCHBOARD_PROGRAM_IDS: Record<Network, string> = {
  mainnet: "SBondMDrcV3K4kxZR1HNVT7osZxAHVHgYXL5Ze1oMUv",
  devnet: "Aio4gaXjXzJNVLtzwtNVmSqGKpANtXhybbkhtAC94ji2",
};

export function inspectTransaction(encoded: string): TransactionInspection {
  try {
    return inspectSolanaTransaction(encoded, { forbidAddressTableLookups: true });
  } catch (err) {
    if (
      err instanceof Error &&
      err.message.toLowerCase().includes("address lookup table")
    ) {
      throw new Error(
        "address lookup tables are not allowed in Shillbot lifecycle transactions"
      );
    }
    throw err;
  }
}

const VALID_SHILLBOT_ACTIONS = new Set<Action>([
  "create",
  "claim",
  "submit",
  "approve",
  "verify",
  "finalize",
  "expire",
]);

function parseStrictDecimalU64(value: unknown, fieldName: string): bigint {
  if (typeof value === "number" && !Number.isSafeInteger(value)) {
    throw new Error(`intent argument ${fieldName} must be a safe non-negative integer`);
  }
  if (typeof value !== "string" && typeof value !== "number") {
    throw new Error(`intent argument ${fieldName} must be a non-negative integer`);
  }
  const str = String(value).trim();
  if (!/^\d+$/.test(str)) {
    throw new Error(`intent argument ${fieldName} must be a non-negative decimal integer`);
  }
  const parsed = BigInt(str);
  if (parsed < 0n || parsed > 0xffff_ffff_ffff_ffffn) {
    throw new Error(`intent argument ${fieldName} out of u64 range`);
  }
  return parsed;
}

function parseStrictDecimalI64(value: unknown, fieldName: string): bigint {
  if (typeof value === "number" && !Number.isSafeInteger(value)) {
    throw new Error(`intent argument ${fieldName} must be a safe integer`);
  }
  if (typeof value !== "string" && typeof value !== "number") {
    throw new Error(`intent argument ${fieldName} must be an integer`);
  }
  const str = String(value).trim();
  if (!/^-?\d+$/.test(str)) {
    throw new Error(`intent argument ${fieldName} must be a decimal integer`);
  }
  const parsed = BigInt(str);
  if (parsed < -(1n << 63n) || parsed > (1n << 63n) - 1n) {
    throw new Error(`intent argument ${fieldName} out of i64 range`);
  }
  return parsed;
}

function parseStrictUnsignedInt(value: unknown, fieldName: string, max: number): number {
  if (typeof value === "number") {
    if (!Number.isSafeInteger(value) || value < 0 || value > max) {
      throw new Error(`intent argument ${fieldName} must be an integer in 0..${max}`);
    }
    return value;
  }
  if (typeof value === "string") {
    const str = value.trim();
    if (!/^\d+$/.test(str)) {
      throw new Error(`intent argument ${fieldName} must be a non-negative decimal integer`);
    }
    const parsed = Number(str);
    if (!Number.isSafeInteger(parsed) || parsed < 0 || parsed > max) {
      throw new Error(`intent argument ${fieldName} out of range 0..${max}`);
    }
    return parsed;
  }
  throw new Error(`intent argument ${fieldName} must be a non-negative integer`);
}

export function verifyIntent(
  encoded: string,
  intent: TransactionIntent
): TransactionInspection {
  if (!intent || typeof intent !== "object" || Array.isArray(intent)) {
    throw new Error("intent must be a plain object");
  }
  const { digest: _digest, ...rest } = intent;
  const expectedDigest = intentDigest(rest);
  if (expectedDigest !== intent.digest)
    throw new Error("intent digest mismatch");
  // ISA-SDK-7: Strictly verify intent version, risk, signers, movements, and required
  // action-critical arguments directly against the decoded wire transaction.
  if (intent.version !== SCHEMA_VERSION) {
    throw new Error(`unsupported intent version: ${String(intent.version)}`);
  }
  if (intent.network !== "mainnet" && intent.network !== "devnet") {
    throw new Error(`unsupported intent network: ${String(intent.network)}`);
  }
  if (!VALID_SHILLBOT_ACTIONS.has(intent.action)) {
    throw new Error(`unsupported intent action: ${String(intent.action)}`);
  }
  const expectedRisk = actionRisk(intent.action);
  if (intent.risk !== expectedRisk) {
    throw new Error(
      `intent risk "${String(intent.risk)}" differs from expected "${expectedRisk}" for action "${intent.action}"`
    );
  }
  const shillbotProgramId = SHILLBOT_PROGRAM_ID.toBase58();
  if (intent.program_id !== shillbotProgramId) {
    throw new Error(`unexpected intent program_id: ${String(intent.program_id)}`);
  }
  if (
    !intent.arguments ||
    typeof intent.arguments !== "object" ||
    Array.isArray(intent.arguments)
  ) {
    throw new Error("intent arguments must be an object");
  }
  if (!Array.isArray(intent.signers) || intent.signers.length === 0) {
    throw new Error("intent signers must be a non-empty array");
  }
  if (!Array.isArray(intent.movements)) {
    throw new Error("intent movements must be an array");
  }

  const rawPayoutTo =
    typeof intent.arguments.payoutTo === "string" && intent.arguments.payoutTo.trim()
      ? intent.arguments.payoutTo.trim()
      : undefined;
  const rawRecoupBacker =
    typeof intent.arguments.recoupBacker === "string" && intent.arguments.recoupBacker.trim()
      ? intent.arguments.recoupBacker.trim()
      : undefined;

  let rawSwitchboardFeed: string | undefined;
  let rawEscrowLamports: bigint | undefined;
  let rawContentId: string | undefined;

  if (intent.action === "create") {
    if (intent.arguments.escrowLamports === undefined) {
      throw new Error("create intent missing required arguments.escrowLamports");
    }
    rawEscrowLamports = parseStrictDecimalU64(
      intent.arguments.escrowLamports,
      "escrowLamports"
    );
  } else if (intent.action === "submit") {
    if (typeof intent.arguments.contentId !== "string") {
      throw new Error("submit intent missing required arguments.contentId");
    }
    rawContentId = intent.arguments.contentId;
  } else if (intent.action === "verify") {
    if (
      typeof intent.arguments.switchboardFeed !== "string" ||
      !intent.arguments.switchboardFeed.trim()
    ) {
      throw new Error("verify intent missing required arguments.switchboardFeed");
    }
    rawSwitchboardFeed = intent.arguments.switchboardFeed.trim();
  }

  const inspected = verifyBuiltTransaction(
    encoded,
    {
      action: intent.action,
      network: intent.network,
      wallet: intent.wallet,
      taskPda: intent.task_pda,
      feePayer: intent.fee_payer,
      ...(rawPayoutTo ? { payoutTo: rawPayoutTo } : {}),
      ...(rawRecoupBacker ? { backer: rawRecoupBacker } : {}),
      ...(rawSwitchboardFeed ? { oracleAuthority: rawSwitchboardFeed } : {}),
      ...(rawEscrowLamports !== undefined ? { escrowLamports: rawEscrowLamports } : {}),
      ...(rawContentId !== undefined ? { contentId: rawContentId } : {}),
    },
    "shillbot.verifyIntent",
  );

  if (inspected.fee_payer !== intent.fee_payer) {
    throw new Error("fee payer differs from intent");
  }

  // Verify intent.signers strictly matches wire-transaction required signers.
  if (
    intent.signers.length !== inspected.signers.length ||
    new Set(intent.signers).size !== intent.signers.length ||
    intent.signers[0] !== inspected.fee_payer ||
    !inspected.signers.every((s) => intent.signers.includes(s))
  ) {
    throw new Error("intent signers differ from wire transaction required signers");
  }

  const expectedDiscriminator = shillbotInstructionDiscriminator(
    intent.action === "submit" ? "submit_work" : `${intent.action}_task`
  );
  const lifecycle = inspected.instructions.filter(
    (ix) =>
      ix.program_id === shillbotProgramId &&
      Buffer.from(ix.data_base64, "base64")
        .subarray(0, 8)
        .equals(expectedDiscriminator)
  );
  if (lifecycle.length !== 1) {
    throw new Error("expected exactly one Shillbot lifecycle instruction");
  }
  if (lifecycle[0].accounts.join(",") !== intent.accounts.join(",")) {
    throw new Error("lifecycle accounts differ from intent");
  }

  const ixData = Buffer.from(lifecycle[0].data_base64, "base64");
  const ixView = new DataView(ixData.buffer, ixData.byteOffset, ixData.byteLength);

  // Wire-derived cross-checks for action-specific arguments and companion instructions.
  let wireEscrowLamports: bigint | undefined;
  if (intent.action === "create") {
    if (ixData.length !== 95) {
      throw new Error("create_task instruction data length invalid");
    }
    const wireNonce = ixView.getBigUint64(8, true);
    wireEscrowLamports = ixView.getBigUint64(16, true);
    if (wireEscrowLamports !== rawEscrowLamports) {
      throw new Error(
        `create intent escrowLamports (${rawEscrowLamports}) differs from wire escrow (${wireEscrowLamports})`
      );
    }
    if (intent.arguments.nonce !== undefined) {
      const argNonce = parseStrictDecimalU64(intent.arguments.nonce, "nonce");
      if (argNonce !== wireNonce) {
        throw new Error(`create intent nonce (${argNonce}) differs from wire nonce (${wireNonce})`);
      }
      if (taskPda(wireNonce, asSolanaPublicKey(intent.wallet)).toBase58() !== intent.task_pda) {
        throw new Error("create intent task_pda does not match derived PDA for (nonce, wallet)");
      }
    }
    if (intent.arguments.contentHash !== undefined) {
      if (typeof intent.arguments.contentHash !== "string") {
        throw new Error("create intent contentHash must be a hex string");
      }
      const wireContentHash = ixData.subarray(24, 56).toString("hex");
      if (intent.arguments.contentHash.toLowerCase() !== wireContentHash) {
        throw new Error("create intent contentHash differs from wire instruction");
      }
    }
    if (intent.arguments.deadline !== undefined) {
      const argDeadline = parseStrictDecimalI64(intent.arguments.deadline, "deadline");
      const wireDeadline = ixView.getBigInt64(56, true);
      if (argDeadline !== wireDeadline) {
        throw new Error("create intent deadline differs from wire instruction");
      }
    }
    if (intent.arguments.submitMargin !== undefined) {
      const argMargin = parseStrictDecimalI64(intent.arguments.submitMargin, "submitMargin");
      const wireMargin = ixView.getBigInt64(64, true);
      if (argMargin !== wireMargin) {
        throw new Error("create intent submitMargin differs from wire instruction");
      }
    }
    if (intent.arguments.claimBuffer !== undefined) {
      const argBuf = parseStrictDecimalI64(intent.arguments.claimBuffer, "claimBuffer");
      const wireBuf = ixView.getBigInt64(72, true);
      if (argBuf !== wireBuf) {
        throw new Error("create intent claimBuffer differs from wire instruction");
      }
    }
    if (intent.arguments.platform !== undefined) {
      const argPlatform = parseStrictUnsignedInt(intent.arguments.platform, "platform", 0xff);
      const wirePlatform = ixData[80];
      if (argPlatform !== wirePlatform) {
        throw new Error("create intent platform differs from wire instruction");
      }
    }
    const wireAttestationDelayOverride = ixView.getUint32(81, true);
    const wireChallengeWindowOverride = ixView.getUint32(85, true);
    const wireVerificationTimeoutOverride = ixView.getUint32(89, true);
    const wireRequiresApprovalByte = ixData[93];
    if (wireRequiresApprovalByte !== 0 && wireRequiresApprovalByte !== 1) {
      throw new Error("create_task instruction requires_approval byte is not a valid boolean");
    }
    const wireRequiresApproval = wireRequiresApprovalByte === 1;
    const wireVerificationKind = ixData[94];
    if (intent.arguments.attestationDelayOverride !== undefined) {
      const argDelay = parseStrictUnsignedInt(
        intent.arguments.attestationDelayOverride,
        "attestationDelayOverride",
        0xffff_ffff
      );
      if (argDelay !== wireAttestationDelayOverride) {
        throw new Error("create intent attestationDelayOverride differs from wire instruction");
      }
    }
    if (intent.arguments.challengeWindowOverride !== undefined) {
      const argChallenge = parseStrictUnsignedInt(
        intent.arguments.challengeWindowOverride,
        "challengeWindowOverride",
        0xffff_ffff
      );
      if (argChallenge !== wireChallengeWindowOverride) {
        throw new Error("create intent challengeWindowOverride differs from wire instruction");
      }
    }
    if (intent.arguments.verificationTimeoutOverride !== undefined) {
      const argTimeout = parseStrictUnsignedInt(
        intent.arguments.verificationTimeoutOverride,
        "verificationTimeoutOverride",
        0xffff_ffff
      );
      if (argTimeout !== wireVerificationTimeoutOverride) {
        throw new Error("create intent verificationTimeoutOverride differs from wire instruction");
      }
    }
    if (intent.arguments.requiresApproval !== undefined) {
      if (
        typeof intent.arguments.requiresApproval !== "boolean" ||
        intent.arguments.requiresApproval !== wireRequiresApproval
      ) {
        throw new Error("create intent requiresApproval differs from wire instruction");
      }
    }
    if (intent.arguments.verificationKind !== undefined) {
      const argKind = parseStrictUnsignedInt(
        intent.arguments.verificationKind,
        "verificationKind",
        0xff
      );
      if (argKind !== wireVerificationKind) {
        throw new Error("create intent verificationKind differs from wire instruction");
      }
    }
  } else if (intent.action === "verify") {
    if (ixData.length !== 48) {
      throw new Error("verify_task instruction data length invalid");
    }
    const wireScore = ixView.getBigUint64(8, true);
    const wireHash = ixData.subarray(16, 48).toString("hex");
    if (intent.arguments.compositeScore !== undefined) {
      const argScore = parseStrictDecimalU64(intent.arguments.compositeScore, "compositeScore");
      if (argScore !== wireScore) {
        throw new Error("verify intent compositeScore differs from wire instruction");
      }
    }
    if (intent.arguments.verificationHash !== undefined) {
      if (
        typeof intent.arguments.verificationHash !== "string" ||
        intent.arguments.verificationHash.toLowerCase() !== wireHash
      ) {
        throw new Error("verify intent verificationHash differs from wire instruction");
      }
    }
  } else if (intent.action === "finalize") {
    const routeAndRecoupIx = inspected.instructions.find((ix) => {
      if (ix.program_id !== EXTENSION_CREDIT_PROGRAM_ID.toBase58()) return false;
      const d = Buffer.from(ix.data_base64, "base64");
      return d.length >= 8 && d.subarray(0, 8).equals(routeAndRecoupDiscriminator());
    });
    const hasRouteAndRecoup = routeAndRecoupIx !== undefined;
    if (hasRouteAndRecoup) {
      if (!rawRecoupBacker) {
        throw new Error(
          "finalize intent omits arguments.recoupBacker for wire route_and_recoup instruction"
        );
      }
      if (
        typeof intent.arguments.recoupBacker !== "string" ||
        routeAndRecoupIx.accounts[1] !== intent.arguments.recoupBacker
      ) {
        throw new Error(
          "finalize intent arguments.recoupBacker differs from wire route_and_recoup instruction"
        );
      }
      if (intent.arguments.recoupRecipient !== undefined) {
        if (
          typeof intent.arguments.recoupRecipient !== "string" ||
          routeAndRecoupIx.accounts[2] !== intent.arguments.recoupRecipient
        ) {
          throw new Error(
            "finalize intent arguments.recoupRecipient differs from wire route_and_recoup instruction"
          );
        }
      }
    } else {
      if (intent.arguments.recoupBacker !== undefined) {
        throw new Error(
          "finalize intent includes spurious arguments.recoupBacker without wire route_and_recoup instruction"
        );
      }
      if (intent.arguments.recoupRecipient !== undefined) {
        throw new Error(
          "finalize intent includes spurious arguments.recoupRecipient without wire route_and_recoup instruction"
        );
      }
    }
    if (intent.arguments.agent !== undefined) {
      if (
        typeof intent.arguments.agent !== "string" ||
        lifecycle[0].accounts[2] !== intent.arguments.agent
      ) {
        throw new Error("finalize intent arguments.agent differs from wire instruction");
      }
    }
    if (intent.arguments.client !== undefined) {
      if (
        typeof intent.arguments.client !== "string" ||
        lifecycle[0].accounts[3] !== intent.arguments.client
      ) {
        throw new Error("finalize intent arguments.client differs from wire instruction");
      }
    }
    if (intent.arguments.treasury !== undefined) {
      if (
        typeof intent.arguments.treasury !== "string" ||
        lifecycle[0].accounts[4] !== intent.arguments.treasury
      ) {
        throw new Error("finalize intent arguments.treasury differs from wire instruction");
      }
    }
  } else if (intent.action === "expire") {
    if (intent.arguments.client !== undefined) {
      if (
        typeof intent.arguments.client !== "string" ||
        lifecycle[0].accounts[2] !== intent.arguments.client
      ) {
        throw new Error("expire intent arguments.client differs from wire instruction");
      }
    }
  }

  // Verify intent.movements strictly matches wire-derived expected asset movements.
  const expectedMovements: TransactionIntent["movements"] =
    intent.action === "create"
      ? [
          {
            asset: "SOL",
            from: intent.wallet,
            to: intent.task_pda,
            amount: wireEscrowLamports!.toString(),
            condition: "escrow deposit",
          },
        ]
      : intent.action === "approve"
      ? [
          {
            asset: "escrow control",
            from: intent.task_pda,
            to: intent.task_pda,
            condition: "authorizes verification; no immediate transfer",
          },
        ]
      : [];

  if (intent.movements.length !== expectedMovements.length) {
    throw new Error(
      `intent movements count (${intent.movements.length}) differs from expected (${expectedMovements.length}) for action "${intent.action}"`
    );
  }
  for (let i = 0; i < expectedMovements.length; i++) {
    const actual = intent.movements[i];
    const exp = expectedMovements[i];
    if (
      !actual ||
      typeof actual !== "object" ||
      actual.asset !== exp.asset ||
      actual.from !== exp.from ||
      actual.to !== exp.to ||
      actual.condition !== exp.condition ||
      (exp.amount !== undefined ? actual.amount !== exp.amount : actual.amount !== undefined)
    ) {
      throw new Error(
        `intent movement[${i}] differs from wire-derived expected movement for action "${intent.action}"`
      );
    }
  }

  return inspected;
}

export type WalletSignCallback = (
  transaction: Transaction | VersionedTransaction
) => Promise<Transaction | VersionedTransaction>;

export type SignAndBroadcastConnection =
  | Connection
  | {
      sendRawTransaction(rawTx: Uint8Array | Buffer): Promise<string>;
      confirmTransaction(
        strategy: string | ({ signature: string } & BlockhashWithExpiryBlockHeight),
        commitment?: "processed" | "confirmed" | "finalized"
      ): Promise<{ value?: { err?: unknown } }>;
    };

export async function signAndBroadcast(
  connection: SignAndBroadcastConnection,
  encodedUnsigned: string,
  sign: WalletSignCallback,
  confirmation?: BlockhashWithExpiryBlockHeight
): Promise<string> {
  const raw = Buffer.from(encodedUnsigned, "base64");
  const web3 = await import("@solana/web3.js").catch(() => null);
  let transaction: Transaction | VersionedTransaction;
  if (web3) {
    try {
      transaction = web3.VersionedTransaction.deserialize(raw);
    } catch {
      transaction = web3.Transaction.from(raw);
    }
  } else {
    transaction = WireSolanaTransaction.fromBytes(
      raw
    ) as unknown as VersionedTransaction;
  }
  const signed = await sign(transaction);
  const wire =
    web3 && signed instanceof web3.VersionedTransaction
      ? signed.serialize()
      : signed instanceof WireSolanaTransaction
      ? signed.serialize()
      : "version" in signed && !("compileMessage" in signed)
      ? (signed as VersionedTransaction).serialize()
      : (signed as Transaction).serialize({
          requireAllSignatures: true,
          verifySignatures: true,
        });
  const signature = await connection.sendRawTransaction(wire);
  const confirmed = confirmation
    ? await connection.confirmTransaction(
        { signature, ...confirmation },
        "confirmed"
      )
    : await connection.confirmTransaction(signature, "confirmed");
  if (confirmed?.value?.err) {
    throw new Error(
      `transaction ${signature} failed on-chain: ${JSON.stringify(confirmed.value.err)}`
    );
  }
  return signature;
}

// Convenience aliases keep exact action names easy to discover and call.
export const buildCreate = (request: Omit<CreateBuild, "action">) =>
  buildTransaction({ ...request, action: "create" });
export const buildClaim = (request: Omit<ClaimBuild, "action">) =>
  buildTransaction({ ...request, action: "claim" });
export const buildSubmit = (request: Omit<SubmitBuild, "action">) =>
  buildTransaction({ ...request, action: "submit" });
export const buildApprove = (request: Omit<ApproveBuild, "action">) =>
  buildTransaction({ ...request, action: "approve" });
export const buildVerify = (request: Omit<VerifyBuild, "action">) =>
  buildTransaction({ ...request, action: "verify" });
export const buildFinalize = (request: Omit<FinalizeBuild, "action">) =>
  buildTransaction({ ...request, action: "finalize" });
export const buildExpire = (request: Omit<ExpireBuild, "action">) =>
  buildTransaction({ ...request, action: "expire" });

export { buildSwitchboardCrankAndVerify } from "./switchboard.js";
export type { SwitchboardVerifyRequest } from "./switchboard.js";
export * from "./payout-oracle.js";
import { verifyBuiltTransaction } from "./verify-tx.js";
export {
  MAX_COMPUTE_UNIT_LIMIT,
  MAX_COMPUTE_UNIT_PRICE_MICROLAMPORTS,
  PINNED_ONBOARDING_BACKER,
  SHILLBOT_INSTRUCTION_SPECS,
  deriveAdvancePda,
  signBroadcastPreparedTransaction,
  validateComputeBudgetInstruction,
  validateComputeBudgetInstructions,
  validatePreparedTransaction,
  verifyBuiltTransaction,
  type AuthoritySlotRule,
  type ExpireTaskState,
  type PreparedTransactionExpectation,
  type ShillbotInstructionName,
  type ShillbotInstructionSpec,
  type VerifyBuiltTransactionExpectation,
} from "./prepared.js";
