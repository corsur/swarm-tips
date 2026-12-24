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
  const signers = [payer.toBase58()];
  if (payer.toBase58() !== request.wallet) signers.push(request.wallet);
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

export function verifyIntent(
  encoded: string,
  intent: TransactionIntent
): TransactionInspection {
  const { digest: _digest, ...rest } = intent;
  const expectedDigest = intentDigest(rest);
  if (expectedDigest !== intent.digest)
    throw new Error("intent digest mismatch");
  const inspected = inspectTransaction(encoded);
  if (inspected.fee_payer !== intent.fee_payer)
    throw new Error("fee payer differs from intent");
  if (!inspected.signers.includes(intent.wallet))
    throw new Error("wallet is not a required signer");
  const shillbotProgramId = SHILLBOT_PROGRAM_ID.toBase58();
  const extensionCreditId = EXTENSION_CREDIT_PROGRAM_ID.toBase58();
  const allowedPrograms = new Set<string>([
    shillbotProgramId,
    COMPUTE_BUDGET_PROGRAM_ID,
    ...(intent.action === "verify" && intent.network === "devnet"
      ? [SWITCHBOARD_PROGRAM_IDS.devnet, SECP256K1_PROGRAM_ID]
      : []),
    ...(intent.action === "finalize" ? [extensionCreditId] : []),
  ]);
  for (const ix of inspected.instructions) {
    if (!allowedPrograms.has(ix.program_id)) {
      throw new Error(`unexpected companion program ${ix.program_id}`);
    }
  }
  validateComputeBudgetInstructions(inspected.instructions);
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
  if (lifecycle.length !== 1)
    throw new Error("expected exactly one Shillbot lifecycle instruction");
  const shillbotInstructions = inspected.instructions.filter(
    (ix) => ix.program_id === shillbotProgramId
  );
  const payoutDiscriminator = shillbotInstructionDiscriminator("set_payout_to");
  const companions = shillbotInstructions.filter((ix) => ix !== lifecycle[0]);
  const lifecycleIndex = inspected.instructions.indexOf(lifecycle[0]);
  const switchboardPullFeedDiscriminator = Buffer.from(
    sha256.arrayBuffer("global:pull_feed_submit_response_consensus")
  ).subarray(0, 8);
  const secpEntries = inspected.instructions
    .map((ix, txIndex) => ({ ix, txIndex }))
    .filter((entry) => entry.ix.program_id === SECP256K1_PROGRAM_ID);
  const switchboardEntries = inspected.instructions
    .map((ix, txIndex) => ({ ix, txIndex }))
    .filter(
      (entry) =>
        entry.ix.program_id === SWITCHBOARD_PROGRAM_IDS.mainnet ||
        entry.ix.program_id === SWITCHBOARD_PROGRAM_IDS.devnet
    );
  if (secpEntries.length > 0 || switchboardEntries.length > 0) {
    if (intent.network !== "devnet" || intent.action !== "verify") {
      throw new Error(
        "Switchboard/Secp256k1 crank instructions are only permitted on devnet verify_task"
      );
    }
    if (secpEntries.length !== 1 || switchboardEntries.length !== 1) {
      throw new Error(
        "devnet verify_task Switchboard crank requires exactly 1 Secp256k1 and 1 Switchboard instruction"
      );
    }
    const secpEntry = secpEntries[0];
    const sbEntry = switchboardEntries[0];
    if (sbEntry.ix.program_id !== SWITCHBOARD_PROGRAM_IDS.devnet) {
      throw new Error(`unexpected Switchboard program ${sbEntry.ix.program_id}`);
    }
    const secpData = Buffer.from(secpEntry.ix.data_base64, "base64");
    if (secpData.length === 0 || secpData[0] === 0) {
      throw new Error(
        "Secp256k1 companion instruction must carry at least 1 signature"
      );
    }
    if (
      secpEntry.txIndex + 1 !== sbEntry.txIndex ||
      sbEntry.txIndex >= lifecycleIndex
    ) {
      throw new Error(
        "Switchboard crank must follow exact order Secp256k1 -> Switchboard -> verify_task"
      );
    }
    const sbData = Buffer.from(sbEntry.ix.data_base64, "base64");
    if (
      sbData.length < 8 ||
      !sbData.subarray(0, 8).equals(switchboardPullFeedDiscriminator)
    ) {
      throw new Error(
        "Switchboard companion instruction must be pull_feed_submit_response_consensus"
      );
    }
    const expectedFeed = lifecycle[0].accounts[2];
    if (!expectedFeed || !sbEntry.ix.accounts.includes(expectedFeed)) {
      throw new Error(
        "Switchboard companion instruction does not reference expected feed"
      );
    }
  }
  if (
    intent.action === "claim" &&
    companions.some(
      (ix) =>
        Buffer.from(ix.data_base64, "base64")
          .subarray(0, 8)
          .equals(payoutDiscriminator) &&
        inspected.instructions.indexOf(ix) < lifecycleIndex
    )
  ) {
    throw new Error("payout route must follow claim");
  }
  if (
    companions.length >
      (intent.action === "claim" && intent.arguments.payoutTo ? 1 : 0) ||
    companions.some(
      (ix) =>
        intent.action !== "claim" ||
        !Buffer.from(ix.data_base64, "base64")
          .subarray(0, 8)
          .equals(payoutDiscriminator) ||
        ix.accounts.join(",") !== [intent.task_pda, intent.wallet].join(",") ||
        Buffer.from(ix.data_base64, "base64").subarray(8).toString("hex") !==
          asSolanaPublicKey(String(intent.arguments.payoutTo))
            .toBuffer()
            .toString("hex")
    )
  ) {
    throw new Error("unexpected Shillbot companion instruction");
  }
  const creditInstructions = inspected.instructions.filter(
    (ix) => ix.program_id === extensionCreditId
  );
  if (creditInstructions.length > 0) {
    if (intent.action !== "finalize" || creditInstructions.length !== 1) {
      throw new Error("unexpected extension-credit companion instruction");
    }
    const creditIx = creditInstructions[0];
    if (inspected.instructions.indexOf(creditIx) <= lifecycleIndex) {
      throw new Error("route_and_recoup must follow finalize_task");
    }
    const creditData = Buffer.from(creditIx.data_base64, "base64");
    if (
      creditData.length !== 8 ||
      !creditData.equals(routeAndRecoupDiscriminator()) ||
      creditIx.accounts.length !== 3 ||
      creditIx.accounts[0] !== intent.accounts[2]
    ) {
      throw new Error("malformed route_and_recoup companion instruction");
    }
  }
  if (lifecycle[0].accounts.join(",") !== intent.accounts.join(",")) {
    throw new Error("lifecycle accounts differ from intent");
  }
  if (
    intent.action === "create" &&
    intent.arguments.escrowLamports !== undefined
  ) {
    const data = Buffer.from(lifecycle[0].data_base64, "base64");
    if (data.length < 24) throw new Error("create instruction data is truncated");
    const view = new DataView(data.buffer, data.byteOffset + 16, 8);
    if (view.getBigUint64(0, true) !== BigInt(String(intent.arguments.escrowLamports))) {
      throw new Error("escrow amount differs from intent");
    }
  }
  if (
    intent.action === "submit" &&
    typeof intent.arguments.contentId === "string"
  ) {
    const data = Buffer.from(lifecycle[0].data_base64, "base64");
    if (data.length < 12) throw new Error("submit instruction data is truncated");
    const len = data.readUInt32LE(8);
    if (
      data.length !== 12 + len ||
      data.subarray(12, 12 + len).toString("utf8") !== intent.arguments.contentId
    ) {
      throw new Error("content id differs from intent");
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
import { validateComputeBudgetInstructions } from "./verify-tx.js";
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
