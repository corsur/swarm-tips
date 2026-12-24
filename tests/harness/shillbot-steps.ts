// Composable Shillbot task-lifecycle steps for the harness — the shillbot twin
// of game-steps.ts. Each step performs ONE action through a SolanaRuntime<Shillbot>
// and asserts its state-machine transition against TASK_GRAPH; scenarios compose
// them and run the property battery over the realized Ledger. The same step code
// drives bankrun (shillbot-bankrun.ts) and, in P3, a validator/devnet runtime —
// which is what makes a task scenario portable and metamorphically checkable.
//
// State machine (mirrors programs/shillbot/CLAUDE.md):
//
//   Open ─claim→ Claimed ─submit→ Submitted ─approve→ Approved
//        │                    │                  │
//        │                    ├── verify (attested, requires_approval=false) ──┐
//        │                    └── (approved) ── verify ───────────────────────►Verified
//        └─────────── expire (any pre-terminal) ──────────► [Expired, closed]
//   Verified ─finalize→ [Finalized, closed]
//   Verified ─challenge→ Disputed ─resolve / resolve_default→ [Resolved, closed]

import { BN, Program } from "@coral-xyz/anchor";
import {
  ComputeBudgetProgram,
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  SystemProgram,
  SYSVAR_INSTRUCTIONS_PUBKEY,
  SYSVAR_SLOT_HASHES_PUBKEY,
  Transaction,
} from "@solana/web3.js";
import { createHash, randomBytes } from "crypto";
import { Shillbot } from "../../target/types/shillbot";
import { SolanaRuntime } from "./target";
import {
  StateView,
  TransitionGraph,
  assertLegalTransition,
} from "./assertions";
import { readWhenAdvanced, readWhenVisible } from "./retry-read";
import type { TaskPayout } from "@swarm-tips/client/shillbot";

// Legacy Switchboard placeholder pubkey passed to `initialize` (Switchboard
// pull-feed parsing is retired; kind-0 `verify_task` is co-signed by
// `GlobalState.oracle_authority` / `GlobalState.authority`).
export const SWITCHBOARD_PROGRAM_ID = new PublicKey(
  "Aio4gaXjXzJNVLtzwtNVmSqGKpANtXhybbkhtAC94ji2"
);
export const DUMMY_SWITCHBOARD_FEED = new PublicKey(
  "11111111111111111111111111111112"
);

export const LEAN_PROOF_PLATFORM = 10;
export const ONCHAIN_ACTION_PLATFORM = 11;

/** Allowed task status transitions. Terminals (Finalized/Resolved/Expired) are absorbing. */
export const TASK_GRAPH: TransitionGraph = {
  // M1 atomic claim+submit goes Open -> Submitted; M2 atomic claim+submit+verify goes Open -> Verified.
  Open: ["Claimed", "Submitted", "Verified", "Expired"],
  Claimed: ["Submitted", "Expired"],
  // OnChainAction/LeanProof score=0 before deadline reopens Submitted -> Open in-place.
  Submitted: ["Open", "Approved", "Verified", "Expired"],
  Approved: ["Verified", "Expired"],
  Verified: ["Finalized", "Disputed"],
  Disputed: ["Resolved"],
  Finalized: [],
  Resolved: [],
  Expired: [],
};

// --- PDA derivers (single copy — replaces the triplication across the 3 suites) -

export function contentHash(data: string): number[] {
  return Array.from(createHash("sha256").update(data).digest());
}

export function globalStatePda(programId: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync(
    [Buffer.from("shillbot_global")],
    programId
  )[0];
}

function u64le(n: BN): Buffer {
  return n.toArrayLike(Buffer, "le", 8);
}

export function taskPda(
  taskId: BN,
  client: PublicKey,
  programId: PublicKey
): PublicKey {
  // taskId is the client-provided nonce (formerly the global task_counter).
  return PublicKey.findProgramAddressSync(
    [Buffer.from("task"), u64le(taskId), client.toBuffer()],
    programId
  )[0];
}

/** A random u64 nonce for a Task PDA (replaces the global counter). */
export function randomTaskNonce(): BN {
  return new BN(randomBytes(8));
}

export function challengePda(
  taskId: BN,
  challenger: PublicKey,
  programId: PublicKey
): PublicKey {
  return PublicKey.findProgramAddressSync(
    [Buffer.from("challenge"), u64le(taskId), challenger.toBuffer()],
    programId
  )[0];
}

export function agentStatePda(
  agent: PublicKey,
  programId: PublicKey
): PublicKey {
  return PublicKey.findProgramAddressSync(
    [Buffer.from("agent_state"), agent.toBuffer()],
    programId
  )[0];
}

export function clientStatePda(
  client: PublicKey,
  programId: PublicKey
): PublicKey {
  return PublicKey.findProgramAddressSync(
    [Buffer.from("client_state"), client.toBuffer()],
    programId
  )[0];
}

/** Anchor enum object ({ verified: {} }) → canonical label ("Verified"). */
export function taskStatusLabel(state: Record<string, unknown>): string {
  const key = Object.keys(state)[0];
  return key.charAt(0).toUpperCase() + key.slice(1);
}

// --- Context ---------------------------------------------------------------

export interface ShillbotCtx {
  rt: SolanaRuntime<Shillbot>;
  globalPda: PublicKey;
  /** Recorded in GlobalState; distinct from the runtime payer so payout
   *  conservation ledgers don't conflate a fee with gas. */
  treasury: PublicKey;
  /** Both GlobalState.authority AND the initial oracle_authority (attester). */
  authority: Keypair;
  /** Prime the oracle so the next kind-0 `verify_task` reads a chosen score.
   *  bankrun injects a mock feed; a devnet runtime relies on the real crank. */
  primeFeed?: (score: number) => Promise<void>;
}

export interface ShillbotSetup {
  authority: Keypair;
  treasury: PublicKey;
  protocolFeeBps?: number;
  qualityThreshold?: BN;
  startingCounter?: BN;
  devnetEnabled?: boolean;
  primeFeed?: (score: number) => Promise<void>;
}

export async function setDevnetEnabled(
  ctx: ShillbotCtx,
  enabled: boolean
): Promise<void> {
  await ctx.rt.program.methods
    .setDevnetEnabled(enabled)
    .accountsPartial({
      globalState: ctx.globalPda,
      authority: ctx.authority.publicKey,
    })
    .signers([ctx.authority])
    .rpc();
}

/** Idempotent singleton init: create GlobalState with the given params. */
export async function setupShillbot(
  rt: SolanaRuntime<Shillbot>,
  s: ShillbotSetup
): Promise<ShillbotCtx> {
  const globalPda = globalStatePda(rt.program.programId);
  await rt.program.methods
    .initialize(
      s.protocolFeeBps ?? 1000,
      s.qualityThreshold ?? new BN(200_000),
      s.startingCounter ?? new BN(0),
      DUMMY_SWITCHBOARD_FEED
    )
    .accountsPartial({
      globalState: globalPda,
      authority: s.authority.publicKey,
      treasury: s.treasury,
      systemProgram: SystemProgram.programId,
    })
    .signers([s.authority])
    .rpc();
  const ctx: ShillbotCtx = {
    rt,
    globalPda,
    treasury: s.treasury,
    authority: s.authority,
    primeFeed: s.primeFeed,
  };
  if (s.devnetEnabled !== false) {
    await setDevnetEnabled(ctx, true);
  }
  return ctx;
}

// --- Step helpers ----------------------------------------------------------

async function fetchTask(ctx: ShillbotCtx, task: PublicKey) {
  // readWhenVisible: on devnet a fetch right after a confirmed create can hit
  // an RPC node that has not applied the tx yet ("Account does not exist" for
  // a PDA that provably exists). Bankrun resolves on the first attempt.
  return readWhenVisible(() => ctx.rt.program.account.task.fetch(task));
}

async function statusOf(ctx: ShillbotCtx, task: PublicKey): Promise<string> {
  const t = await fetchTask(ctx, task);
  return taskStatusLabel(t.state as Record<string, unknown>);
}

/** Post-write status read: retry past nodes still serving the pre-tx state
 *  (the "illegal transition Claimed -> Claimed" class from the 2026-08-13
 *  devnet matrix run). Returns the last read either way — a genuine stall
 *  still fails loudly in the caller's assertLegalTransition. */
async function statusAfter(
  ctx: ShillbotCtx,
  task: PublicKey,
  before: string
): Promise<string> {
  return readWhenAdvanced(
    () =>
      ctx.rt.program.account.task
        .fetch(task)
        .then((t) => taskStatusLabel(t.state as Record<string, unknown>)),
    before
  );
}

async function assertClosedTransition(
  ctx: ShillbotCtx,
  task: PublicKey,
  before: string,
  terminal: "Finalized" | "Resolved" | "Expired"
): Promise<void> {
  assertLegalTransition(TASK_GRAPH, before, terminal);
  // Same staleness class as statusAfter: the close is confirmed but a lagging
  // node can still report the pre-close lamports. Poll to zero, bounded.
  const ATTEMPTS = 12;
  let acct = await ctx.rt.getBalance(task);
  for (let i = 1; i < ATTEMPTS && acct !== 0n; i++) {
    await new Promise((r) => setTimeout(r, 500));
    acct = await ctx.rt.getBalance(task);
  }
  if (acct !== 0n) {
    throw new Error(`${terminal}: task account expected closed, still funded`);
  }
}

export interface CreateTaskOpts {
  escrowLamports: BN;
  platform?: number;
  verificationKind?: number;
  requiresApproval?: boolean;
  challengeWindowOverride?: number;
  deadlineSeconds?: number;
  submitMargin?: number;
  claimBuffer?: number;
  attestationDelayOverride?: number;
  verificationTimeoutOverride?: number;
  contentTag?: string;
  contentHashOverride?: number[];
  /** Task PDA nonce; a fresh random u64 when omitted. Pin it to drive a
   *  duplicate-nonce test (Anchor `init` must reject reuse of (nonce, client)). */
  nonce?: BN;
}

export interface CreatedTask {
  task: PublicKey;
  taskId: BN;
  contentTag: string;
}

/** create_task (client signs): funds escrow, task enters Open. */
export async function createTask(
  ctx: ShillbotCtx,
  client: Keypair,
  opts: CreateTaskOpts
): Promise<CreatedTask> {
  const taskId = opts.nonce ?? randomTaskNonce();
  const task = taskPda(taskId, client.publicKey, ctx.rt.program.programId);
  const contentTag = opts.contentTag ?? `task-${taskId.toString()}`;
  const hash = opts.contentHashOverride ?? contentHash(contentTag);
  const now = await ctx.rt.now();
  const deadline = new BN(now + (opts.deadlineSeconds ?? 86_400 * 60));

  await ctx.rt.program.methods
    .createTask(
      taskId,
      opts.escrowLamports,
      hash as never,
      deadline,
      new BN(opts.submitMargin ?? 3600),
      new BN(opts.claimBuffer ?? 14_400),
      opts.platform ?? 0,
      opts.attestationDelayOverride ?? 0,
      opts.challengeWindowOverride ?? 0,
      opts.verificationTimeoutOverride ?? 0,
      opts.requiresApproval ?? true,
      opts.verificationKind ?? 0
    )
    .accountsPartial({
      globalState: ctx.globalPda,
      task,
      clientState: clientStatePda(client.publicKey, ctx.rt.program.programId),
      client: client.publicKey,
      slotHashes: SYSVAR_SLOT_HASHES_PUBKEY,
      systemProgram: SystemProgram.programId,
    })
    .signers([client])
    .rpc();
  return { task, taskId, contentTag };
}

/** claim_task (agent signs): Open → Claimed. */
export async function claimTask(
  ctx: ShillbotCtx,
  agent: Keypair,
  task: PublicKey
): Promise<void> {
  const before = await statusOf(ctx, task);
  await ctx.rt.program.methods
    .claimTask()
    .accountsPartial({
      task,
      agentState: agentStatePda(agent.publicKey, ctx.rt.program.programId),
      agent: agent.publicKey,
      systemProgram: SystemProgram.programId,
    })
    .signers([agent])
    .rpc();
  assertLegalTransition(
    TASK_GRAPH,
    before,
    await statusAfter(ctx, task, before)
  );
}

/** Atomic [claim_task (+ SYSVAR_INSTRUCTIONS), (set_payout_to?), submit_work]: Open → Submitted. */
export async function claimAndSubmitAtomic(
  ctx: ShillbotCtx,
  agent: Keypair,
  task: PublicKey,
  contentId: string,
  payoutTo?: PublicKey
): Promise<void> {
  const before = await statusOf(ctx, task);
  const agentState = agentStatePda(agent.publicKey, ctx.rt.program.programId);
  const postIxs = [];
  if (payoutTo) {
    postIxs.push(
      await ctx.rt.program.methods
        .setPayoutTo(payoutTo)
        .accountsPartial({
          task,
          agent: agent.publicKey,
        })
        .instruction()
    );
  }
  postIxs.push(
    await ctx.rt.program.methods
      .submitWork(Buffer.from(contentId))
      .accountsPartial({
        task,
        agentState,
        agent: agent.publicKey,
      })
      .instruction()
  );
  await ctx.rt.program.methods
    .claimTask()
    .accountsPartial({
      task,
      agentState,
      agent: agent.publicKey,
      systemProgram: SystemProgram.programId,
    })
    .remainingAccounts([
      {
        pubkey: SYSVAR_INSTRUCTIONS_PUBKEY,
        isSigner: false,
        isWritable: false,
      },
    ])
    .postInstructions(postIxs)
    .signers([agent])
    .rpc();
  assertLegalTransition(
    TASK_GRAPH,
    before,
    await statusAfter(ctx, task, before)
  );
}

/** Atomic M2 [claim_task (+ SYSVAR_INSTRUCTIONS), (set_payout_to?), submit_work, verify_task_attested(MAX_SCORE)]: Open → Verified. */
export async function claimAndVerifyAtomic(
  ctx: ShillbotCtx,
  agent: Keypair,
  task: PublicKey,
  taskId: BN,
  contentId: string,
  score: number = 1_000_000,
  attester: Keypair = ctx.authority,
  payoutTo?: PublicKey
): Promise<void> {
  const before = await statusOf(ctx, task);
  const agentState = agentStatePda(agent.publicKey, ctx.rt.program.programId);
  const hash = contentHash(`attestation ${taskId.toString()} ${score}`);
  const postIxs = [];
  if (payoutTo) {
    postIxs.push(
      await ctx.rt.program.methods
        .setPayoutTo(payoutTo)
        .accountsPartial({
          task,
          agent: agent.publicKey,
        })
        .instruction()
    );
  }
  postIxs.push(
    await ctx.rt.program.methods
      .submitWork(Buffer.from(contentId))
      .accountsPartial({
        task,
        agentState,
        agent: agent.publicKey,
      })
      .instruction()
  );
  postIxs.push(
    await ctx.rt.program.methods
      .verifyTaskAttested(new BN(score), hash as never)
      .accountsPartial({
        task,
        globalState: ctx.globalPda,
        attester: attester.publicKey,
      })
      .instruction()
  );
  const signers = attester.publicKey.equals(agent.publicKey)
    ? [agent]
    : [agent, attester];
  await ctx.rt.program.methods
    .claimTask()
    .accountsPartial({
      task,
      agentState,
      agent: agent.publicKey,
      systemProgram: SystemProgram.programId,
    })
    .remainingAccounts([
      {
        pubkey: SYSVAR_INSTRUCTIONS_PUBKEY,
        isSigner: false,
        isWritable: false,
      },
    ])
    .postInstructions(postIxs)
    .signers(signers)
    .rpc();
  assertLegalTransition(
    TASK_GRAPH,
    before,
    await statusAfter(ctx, task, before)
  );
}

/** submit_work (agent signs): Claimed → Submitted. */
export async function submitWork(
  ctx: ShillbotCtx,
  agent: Keypair,
  task: PublicKey,
  contentId: string
): Promise<void> {
  const before = await statusOf(ctx, task);
  await ctx.rt.program.methods
    .submitWork(Buffer.from(contentId))
    .accountsPartial({
      task,
      agentState: agentStatePda(agent.publicKey, ctx.rt.program.programId),
      agent: agent.publicKey,
    })
    .signers([agent])
    .rpc();
  assertLegalTransition(
    TASK_GRAPH,
    before,
    await statusAfter(ctx, task, before)
  );
}

/** approve_task (client signs): Submitted → Approved. */
export async function approveTask(
  ctx: ShillbotCtx,
  client: Keypair,
  task: PublicKey
): Promise<void> {
  const before = await statusOf(ctx, task);
  await ctx.rt.program.methods
    .approveTask()
    .accountsPartial({ task, client: client.publicKey })
    .signers([client])
    .rpc();
  assertLegalTransition(
    TASK_GRAPH,
    before,
    await statusAfter(ctx, task, before)
  );
}

/** verify_task (kind 0, co-signed by oracle_authority / authority):
 *  Approved/Submitted → Verified (or Submitted → Open when OnChainAction score=0 before deadline). */
export async function verifyTaskOracle(
  ctx: ShillbotCtx,
  task: PublicKey,
  score: number,
  oracle: Keypair = ctx.authority
): Promise<void> {
  const before = await statusOf(ctx, task);
  const verificationHash = Array.from({ length: 32 }, (_, i) => i + 1);
  await ctx.rt.program.methods
    .verifyTask(new BN(score), verificationHash as never)
    .accountsPartial({
      task,
      globalState: ctx.globalPda,
      switchboardFeed: oracle.publicKey,
    })
    .signers([oracle])
    .rpc();
  assertLegalTransition(
    TASK_GRAPH,
    before,
    await statusAfter(ctx, task, before)
  );
}

/** verify_task_attested (kind 1, attester signs): Submitted/Approved → Verified.
 *  `score` must be 0 or MAX_SCORE; verification_hash is the AttestationCert digest
 *  (any non-zero 32 bytes here — the program stores it opaquely). */
export async function verifyTaskAttested(
  ctx: ShillbotCtx,
  task: PublicKey,
  taskId: BN,
  score: number,
  attester: Keypair = ctx.authority
): Promise<void> {
  const before = await statusOf(ctx, task);
  const hash = contentHash(`attestation ${taskId.toString()} ${score}`);
  await ctx.rt.program.methods
    .verifyTaskAttested(new BN(score), hash as never)
    .accountsPartial({
      task,
      globalState: ctx.globalPda,
      attester: attester.publicKey,
    })
    .signers([attester])
    .rpc();
  assertLegalTransition(
    TASK_GRAPH,
    before,
    await statusAfter(ctx, task, before)
  );
}

/** challenge_task (challenger signs): Verified → Disputed. Returns the challenge PDA. */
export async function challengeTask(
  ctx: ShillbotCtx,
  challenger: Keypair,
  task: PublicKey,
  taskId: BN
): Promise<PublicKey> {
  const before = await statusOf(ctx, task);
  const challenge = challengePda(
    taskId,
    challenger.publicKey,
    ctx.rt.program.programId
  );
  await ctx.rt.program.methods
    .challengeTask()
    .accountsPartial({
      task,
      challenge,
      challenger: challenger.publicKey,
      systemProgram: SystemProgram.programId,
    })
    .signers([challenger])
    .rpc();
  assertLegalTransition(
    TASK_GRAPH,
    before,
    await statusAfter(ctx, task, before)
  );
  return challenge;
}

/** finalize_task (permissionless): Verified → Finalized (closed). */
export async function finalizeTask(
  ctx: ShillbotCtx,
  task: PublicKey,
  agent: PublicKey,
  client: PublicKey
): Promise<void> {
  const before = await statusOf(ctx, task);
  await ctx.rt.program.methods
    .finalizeTask()
    .accountsPartial({
      task,
      globalState: ctx.globalPda,
      agent,
      client,
      treasury: ctx.treasury,
    })
    .remainingAccounts([
      {
        pubkey: agentStatePda(agent, ctx.rt.program.programId),
        isWritable: true,
        isSigner: false,
      },
    ])
    .rpc();
  await assertClosedTransition(ctx, task, before, "Finalized");
}

/** resolve_challenge (authority signs): Disputed → Resolved (closed). */
export async function resolveChallenge(
  ctx: ShillbotCtx,
  task: PublicKey,
  challenge: PublicKey,
  agent: PublicKey,
  client: PublicKey,
  challenger: PublicKey,
  challengerWon: boolean
): Promise<void> {
  const before = await statusOf(ctx, task);
  await ctx.rt.program.methods
    .resolveChallenge(challengerWon)
    .accountsPartial({
      task,
      challenge,
      globalState: ctx.globalPda,
      authority: ctx.authority.publicKey,
      agent,
      client,
      challenger,
      treasury: ctx.treasury,
    })
    .remainingAccounts([
      {
        pubkey: agentStatePda(agent, ctx.rt.program.programId),
        isWritable: true,
        isSigner: false,
      },
    ])
    .signers([ctx.authority])
    .rpc();
  await assertClosedTransition(ctx, task, before, "Resolved");
}

// A per-call compute-budget nonce keeps repeated permissionless cranks from
// colliding on bankrun's static blockhash (which surfaces as "already processed").
let defaultResolveNonce = 400_000;

/** resolve_challenge_default (permissionless liveness crank): Disputed → Resolved. */
export async function resolveChallengeDefault(
  ctx: ShillbotCtx,
  task: PublicKey,
  challenge: PublicKey,
  agent: PublicKey,
  client: PublicKey,
  challenger: PublicKey
): Promise<void> {
  const before = await statusOf(ctx, task);
  await ctx.rt.program.methods
    .resolveChallengeDefault()
    .preInstructions([
      ComputeBudgetProgram.setComputeUnitLimit({
        units: defaultResolveNonce++,
      }),
    ])
    .accountsPartial({
      task,
      challenge,
      globalState: ctx.globalPda,
      agent,
      client,
      challenger,
      treasury: ctx.treasury,
    })
    .rpc();
  await assertClosedTransition(ctx, task, before, "Resolved");
}

/** expire_task (permissionless): any pre-terminal → Expired (closed), escrow refunded. */
export async function expireTask(
  ctx: ShillbotCtx,
  task: PublicKey,
  agent: PublicKey,
  client: PublicKey
): Promise<void> {
  const before = await statusOf(ctx, task);
  await ctx.rt.program.methods
    .expireTask()
    .accountsPartial({ task, client })
    .remainingAccounts([
      {
        pubkey: agentStatePda(agent, ctx.rt.program.programId),
        isWritable: true,
        isSigner: false,
      },
    ])
    .rpc();
  await assertClosedTransition(ctx, task, before, "Expired");
}

/** Read a verified task's challenge deadline (for the boundary battery). */
export async function challengeDeadline(
  ctx: ShillbotCtx,
  task: PublicKey
): Promise<number> {
  return (await fetchTask(ctx, task)).challengeDeadline.toNumber();
}

/** A StateView over a task for the property battery. Once the task account is
 *  closed (a terminal crank ran) readStatus returns "Closed" — the realized
 *  outcome is verified through the Ledger + deriveTaskOutcome, not a dead
 *  account (shillbot closes on terminal, unlike the game). */
export function taskView(ctx: ShillbotCtx, task: PublicKey): StateView {
  return {
    async readStatus() {
      const bal = await ctx.rt.getBalance(task);
      if (bal === 0n) return "Closed";
      return statusOf(ctx, task);
    },
    async readOutcomeKind() {
      return -1;
    },
  };
}

export const _fundLamports = 100 * LAMPORTS_PER_SOL;

// ---------------------------------------------------------------------------
// Payout assertion — the shared "was the agent actually PAID?" check.
//
// WHY THIS IS SHARED AND WHY IT EXISTS. A task whose work was REJECTED scores
// 0, refunds the client, and STILL reaches Finalized. So `assertClosedTransition
// (ctx, task, before, "Finalized")` — what finalizeTask asserts on its own — is
// satisfied identically by a paid task and an unpaid one. Every cell that wanted
// more than that inlined its own balance-delta check, and the ones that didn't
// silently accepted rejections as success.
//
// The reader is INJECTED rather than taken from ShillbotCtx because the balance
// source differs per runtime: bankrun reads through its BanksClient, devnet
// through a web3 Connection. That seam is the only reason this could not simply
// live behind `ctx`.
// ---------------------------------------------------------------------------

/** Reads a lamport balance for the runtime under test. */
export type BalanceReader = (pk: PublicKey) => Promise<bigint>;

/** Who the terminal action is expected to move lamports to. */
export interface PayoutParties {
  agent: PublicKey;
  /** Only for challenge-resolution cells; omit for the plain finalize path. */
  challenger?: PublicKey;
  /** Optional challenge PDA so rent return on bond slash is asserted exactly. */
  challengePda?: PublicKey;
  /** Optional client pubkey to assert escrow refund + task rent. */
  client?: PublicKey;
  /** Optional task PDA so task rent return on close is accounted for. */
  taskPda?: PublicKey;
  /** Optional treasury pubkey (isolated networks / bankrun) to assert exact fee+slash delta. */
  treasury?: PublicKey;
}

/**
 * Run `action` and assert the lamports it moved match the oracle.
 *
 * The agent delta is EXACT: the agent neither signs the terminal transaction
 * nor receives the closed account's rent, so nothing else perturbs its balance.
 * When `challenger` is supplied, both the bond-return path (> 0n) and the
 * bond-slash path (=== 0n, receiving only closed Challenge PDA rent) are
 * asserted — never silently skipped when expected.challengerLamports === 0n.
 */
export async function assertTerminalPayout(
  readBalance: BalanceReader,
  parties: PayoutParties,
  expected: Pick<
    TaskPayout,
    "agentLamports" | "challengerLamports"
  > &
    Partial<Pick<TaskPayout, "clientLamports" | "treasuryLamports">>,
  label: string,
  check: (ok: boolean, msg: string) => void,
  action: () => Promise<void>
): Promise<void> {
  const agentBefore = await readBalance(parties.agent);
  const challengerBefore = parties.challenger
    ? await readBalance(parties.challenger)
    : 0n;
  const challengePdaBefore = parties.challengePda
    ? await readBalance(parties.challengePda)
    : 0n;
  const clientBefore = parties.client ? await readBalance(parties.client) : 0n;
  const treasuryBefore = parties.treasury
    ? await readBalance(parties.treasury)
    : 0n;

  await action();

  const agentDelta = (await readBalance(parties.agent)) - agentBefore;
  check(
    agentDelta === expected.agentLamports,
    `${label}: agent delta ${agentDelta} == oracle ${expected.agentLamports}`
  );

  if (parties.challenger) {
    const challengerDelta =
      (await readBalance(parties.challenger)) - challengerBefore;
    if (expected.challengerLamports > 0n) {
      check(
        challengerDelta >= expected.challengerLamports,
        `${label}: challenger delta ${challengerDelta} >= bond ${expected.challengerLamports}`
      );
    } else if (parties.challengePda && challengePdaBefore > 0n) {
      // Bond slashed: challenger gets back ONLY the Challenge PDA rent (strictly < challengePdaBefore which held bond + rent).
      check(
        challengerDelta >= 0n && challengerDelta < challengePdaBefore,
        `${label}: challenger bond slashed (delta ${challengerDelta} < pre-close PDA ${challengePdaBefore})`
      );
    } else {
      // No challenge PDA was closed (plain finalize/expire) — challenger delta must be exactly 0.
      check(
        challengerDelta === 0n,
        `${label}: challenger delta ${challengerDelta} === 0n`
      );
    }
  }

  if (parties.treasury && expected.treasuryLamports !== undefined) {
    const treasuryDelta = (await readBalance(parties.treasury)) - treasuryBefore;
    check(
      treasuryDelta === expected.treasuryLamports,
      `${label}: treasury delta ${treasuryDelta} == oracle ${expected.treasuryLamports}`
    );
  }

  if (parties.client && expected.clientLamports !== undefined) {
    const clientDelta = (await readBalance(parties.client)) - clientBefore;
    check(
      clientDelta >= expected.clientLamports,
      `${label}: client delta ${clientDelta} >= oracle ${expected.clientLamports}`
    );
  }
}
