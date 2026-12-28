import { startAnchor } from "anchor-bankrun";
import { BankrunProvider } from "anchor-bankrun";
import { BN, Program } from "@coral-xyz/anchor";
import {
  ComputeBudgetProgram,
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  SystemProgram,
  SYSVAR_SLOT_HASHES_PUBKEY,
  Transaction,
} from "@solana/web3.js";
import { Clock } from "solana-bankrun";
import { assert } from "chai";
import { createHash, randomBytes } from "crypto";

// Import the IDL type — anchor-bankrun requires the JSON IDL
import { Shillbot } from "../target/types/shillbot";
const IDL = require("../target/idl/shillbot.json");

// ---------------------------------------------------------------------------
// Constants matching the on-chain program
// ---------------------------------------------------------------------------

const MAX_SCORE = 1_000_000;
const SEVEN_DAYS_SECONDS = 604_800; // 7 days
const PROTOCOL_FEE_BPS = 1000; // 10%
const QUALITY_THRESHOLD = new BN(200_000);
const ESCROW_LAMPORTS = new BN(1 * LAMPORTS_PER_SOL); // 1 SOL
const MIN_CHALLENGE_BOND_MULTIPLIER = 2;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

function contentHash(data: string): number[] {
  return Array.from(createHash("sha256").update(data).digest());
}

function globalStatePda(programId: PublicKey): [PublicKey, number] {
  return PublicKey.findProgramAddressSync(
    [Buffer.from("shillbot_global")],
    programId
  );
}

function taskPda(
  taskCounter: BN,
  client: PublicKey,
  programId: PublicKey
): [PublicKey, number] {
  return PublicKey.findProgramAddressSync(
    [
      Buffer.from("task"),
      taskCounter.toArrayLike(Buffer, "le", 8),
      client.toBuffer(),
    ],
    programId
  );
}

function challengePda(
  taskId: BN,
  challenger: PublicKey,
  programId: PublicKey
): [PublicKey, number] {
  return PublicKey.findProgramAddressSync(
    [
      Buffer.from("challenge"),
      taskId.toArrayLike(Buffer, "le", 8),
      challenger.toBuffer(),
    ],
    programId
  );
}

function agentStatePda(
  agent: PublicKey,
  programId: PublicKey
): [PublicKey, number] {
  return PublicKey.findProgramAddressSync(
    [Buffer.from("agent_state"), agent.toBuffer()],
    programId
  );
}

function clientStatePda(
  client: PublicKey,
  programId: PublicKey
): [PublicKey, number] {
  return PublicKey.findProgramAddressSync(
    [Buffer.from("client_state"), client.toBuffer()],
    programId
  );
}

/** Warp the bankrun clock to a target unix timestamp. */
async function warpToTimestamp(
  context: Awaited<ReturnType<typeof startAnchor>>,
  targetTimestamp: number
): Promise<void> {
  const currentClock = await context.banksClient.getClock();
  const newClock = new Clock(
    currentClock.slot,
    currentClock.epochStartTimestamp,
    currentClock.epoch,
    currentClock.leaderScheduleEpoch,
    BigInt(targetTimestamp)
  );
  context.setClock(newClock);
}

/** Get account lamport balance via bankrun's getAccount. Returns 0 if not found. */
async function getBalance(
  context: Awaited<ReturnType<typeof startAnchor>>,
  pubkey: PublicKey
): Promise<bigint> {
  const account = await context.banksClient.getAccount(pubkey);
  if (account === null) {
    return BigInt(0);
  }
  return BigInt(account.lamports);
}

/**
 * Compute expected payment and fee using the same formula as the on-chain program.
 * Returns [payment, fee, remainder].
 */
function computeExpectedPayment(
  compositeScore: number,
  qualityThreshold: number,
  escrowLamports: number,
  protocolFeeBps: number
): [number, number, number] {
  if (compositeScore < qualityThreshold) {
    return [0, 0, escrowLamports];
  }
  const scoreRange = MAX_SCORE - qualityThreshold;
  if (scoreRange === 0) {
    return [0, 0, escrowLamports];
  }
  const scoreAbove = compositeScore - qualityThreshold;
  const grossPayment = Math.floor((escrowLamports * scoreAbove) / scoreRange);
  const fee = Math.floor((grossPayment * protocolFeeBps) / 10_000);
  const payment = grossPayment - fee;
  const remainder = escrowLamports - payment - fee;
  return [payment, fee, remainder];
}

/** Fund a keypair via transfer from the context payer. */
async function fundAccount(
  provider: BankrunProvider,
  recipient: PublicKey,
  lamports: number
): Promise<void> {
  const tx = new Transaction().add(
    SystemProgram.transfer({
      fromPubkey: provider.wallet.publicKey,
      toPubkey: recipient,
      lamports,
    })
  );
  await provider.sendAndConfirm!(tx);
}

// ---------------------------------------------------------------------------
// Lifecycle helpers — drive a task through states
// ---------------------------------------------------------------------------

interface TaskSetup {
  taskPda: PublicKey;
  taskId: BN;
  globalPda: PublicKey;
}

// Dummy Switchboard feed pubkey used in lifecycle tests. The local validator
// has no real Switchboard program, but verify_task checks that globalState's
// switchboard_feed is set (non-default) and that the feed account matches.
// Must match `programs/shillbot/src/constants.rs::SWITCHBOARD_FEED`.
// `setSwitchboardFeed` was removed in Phase 3 blocker #1 Path A;
// `initialize` now sets `global.switchboard_feed` from this const.
const DUMMY_SWITCHBOARD_FEED = new PublicKey(
  "11111111111111111111111111111112"
);

async function initializeGlobal(
  program: Program<Shillbot>,
  authority: Keypair,
  treasury: PublicKey,
  globalPda: PublicKey
): Promise<void> {
  await program.methods
    .initialize(
      PROTOCOL_FEE_BPS,
      QUALITY_THRESHOLD,
      new BN(0),
      DUMMY_SWITCHBOARD_FEED
    )
    .accountsPartial({
      globalState: globalPda,
      authority: authority.publicKey,
      treasury: treasury,
      systemProgram: SystemProgram.programId,
    })
    .signers([authority])
    .rpc();

  await program.methods
    .setDevnetEnabled(true)
    .accountsPartial({
      globalState: globalPda,
      authority: authority.publicKey,
    })
    .signers([authority])
    .rpc();

  // `initialize` sets `global.switchboard_feed` to the per-network feed
  // pubkey (here, `DUMMY_SWITCHBOARD_FEED` — a bankrun-mocked account
  // set up below). The 2026-05-01 const lockdown was reverted 2026-05-08.
}

async function createTask(
  program: Program<Shillbot>,
  client: Keypair,
  globalPda: PublicKey,
  deadline: BN
): Promise<TaskSetup> {
  const nonce = new BN(randomBytes(8));
  const [tPda] = taskPda(nonce, client.publicKey, program.programId);
  const content = contentHash("lifecycle test task " + nonce.toString());

  const [csPda] = clientStatePda(client.publicKey, program.programId);
  await program.methods
    .createTask(
      nonce,
      ESCROW_LAMPORTS,
      content as any,
      deadline,
      new BN(3600), // submit_margin = 1 hour
      new BN(14_400), // claim_buffer = 4 hours
      0, // platform = YouTube
      0,
      0,
      0, // timing overrides: use global defaults
      true, // D1: requires_approval — keep v4 #3a flow for the lifecycle tests
      0 // verification_kind: OracleMetrics (kind 0)
    )
    .accountsPartial({
      globalState: globalPda,
      task: tPda,
      clientState: csPda,
      client: client.publicKey,
      slotHashes: SYSVAR_SLOT_HASHES_PUBKEY,
      systemProgram: SystemProgram.programId,
    })
    .signers([client])
    .rpc();

  return { taskPda: tPda, taskId: nonce, globalPda };
}

async function claimTask(
  program: Program<Shillbot>,
  agent: Keypair,
  taskPdaAddr: PublicKey
): Promise<void> {
  const [agentPda] = agentStatePda(agent.publicKey, program.programId);
  await program.methods
    .claimTask()
    .accountsPartial({
      task: taskPdaAddr,
      agentState: agentPda,
      agent: agent.publicKey,
      systemProgram: SystemProgram.programId,
    })
    .signers([agent])
    .rpc();
}

async function submitWork(
  program: Program<Shillbot>,
  agent: Keypair,
  taskPdaAddr: PublicKey,
  videoId: string
): Promise<void> {
  const [agentPda] = agentStatePda(agent.publicKey, program.programId);
  await program.methods
    .submitWork(Buffer.from(videoId))
    .accountsPartial({
      task: taskPdaAddr,
      agentState: agentPda,
      agent: agent.publicKey,
    })
    .signers([agent])
    .rpc();
}

// Phase 3 blocker #3a: client approval gate between Submitted and Verified.
// verify_task now requires Approved (was Submitted), so every test that
// reaches Verified must call this helper after submitWork.
async function approveTask(
  program: Program<Shillbot>,
  client: Keypair,
  taskPdaAddr: PublicKey
): Promise<void> {
  await program.methods
    .approveTask()
    .accountsPartial({
      task: taskPdaAddr,
      client: client.publicKey,
    })
    .signers([client])
    .rpc();
}

async function verifyTask(
  program: Program<Shillbot>,
  authority: Keypair,
  taskPdaAddr: PublicKey,
  globalPda: PublicKey,
  compositeScore: BN,
  _bankrunContext: Awaited<ReturnType<typeof startAnchor>>
): Promise<void> {
  const verificationHash = Array.from({ length: 32 }, (_, i) => i + 1);
  await program.methods
    .verifyTask(compositeScore, verificationHash)
    .accountsPartial({
      task: taskPdaAddr,
      globalState: globalPda,
      switchboardFeed: authority.publicKey,
    })
    .signers([authority])
    .rpc();
}

// ---------------------------------------------------------------------------
// Test suite: lifecycle flows using bankrun clock manipulation
// ---------------------------------------------------------------------------

describe("shillbot-lifecycle (bankrun)", () => {
  // Shared state across all tests — each test gets its own task
  let context: Awaited<ReturnType<typeof startAnchor>>;
  let provider: BankrunProvider;
  let program: Program<Shillbot>;

  const authority = Keypair.generate();
  const client = Keypair.generate();
  const agent = Keypair.generate();
  const challenger = Keypair.generate();
  const treasury = Keypair.generate();

  let globalPda: PublicKey;

  before(async () => {
    context = await startAnchor(".", [], []);
    provider = new BankrunProvider(context);
    program = new Program<Shillbot>(IDL, provider);

    [globalPda] = globalStatePda(program.programId);

    // Fund all test wallets from the bankrun payer
    for (const kp of [authority, client, agent, challenger, treasury]) {
      await fundAccount(provider, kp.publicKey, 100 * LAMPORTS_PER_SOL);
    }

    // Initialize global state
    await initializeGlobal(program, authority, treasury.publicKey, globalPda);
  });

  // -------------------------------------------------------------------------
  // Test 1: Full happy path — create → claim → submit → verify → finalize
  // -------------------------------------------------------------------------

  describe("full happy path: create → claim → submit → verify → finalize", () => {
    let setup: TaskSetup;
    let submittedAt: number;

    it("creates, claims, and submits work", async () => {
      const currentClock = await context.banksClient.getClock();
      const now = Number(currentClock.unixTimestamp);
      const deadline = new BN(now + 86_400 * 60); // 60 days in the future

      setup = await createTask(program, client, globalPda, deadline);
      await claimTask(program, agent, setup.taskPda);
      await submitWork(program, agent, setup.taskPda, "happy-path-video-id");

      const task = await program.account.task.fetch(setup.taskPda);
      assert.deepEqual(task.state, { submitted: {} });
      submittedAt = task.submittedAt.toNumber();
      assert.isTrue(submittedAt > 0, "submitted_at should be set");
    });

    it("warps clock to T+7d and verifies with max score", async () => {
      // Warp to submitted_at + 7 days (within staleness window)
      const verifyTime = submittedAt + SEVEN_DAYS_SECONDS;
      await warpToTimestamp(context, verifyTime);

      // Client approves before oracle verification (Phase 3 blocker #3a gate)
      await approveTask(program, client, setup.taskPda);

      await verifyTask(
        program,
        authority,
        setup.taskPda,
        globalPda,
        new BN(MAX_SCORE),
        context
      );

      const task = await program.account.task.fetch(setup.taskPda);
      assert.deepEqual(task.state, { verified: {} });
      assert.equal(task.compositeScore.toString(), MAX_SCORE.toString());

      // Payment should be: gross = 1 SOL * (1M - 200k) / (1M - 200k) = 1 SOL
      // fee = 1 SOL * 1000 / 10000 = 0.1 SOL, payment = 0.9 SOL
      const [expectedPayment] = computeExpectedPayment(
        MAX_SCORE,
        QUALITY_THRESHOLD.toNumber(),
        ESCROW_LAMPORTS.toNumber(),
        PROTOCOL_FEE_BPS
      );
      assert.equal(task.paymentAmount.toString(), expectedPayment.toString());
      assert.isTrue(
        task.challengeDeadline.toNumber() > 0,
        "challenge_deadline should be set"
      );
    });

    it("warps past challenge deadline and finalizes", async () => {
      const task = await program.account.task.fetch(setup.taskPda);
      const pastChallenge = task.challengeDeadline.toNumber() + 1;
      await warpToTimestamp(context, pastChallenge);

      // Record balances before finalize
      const agentBalBefore = await getBalance(context, agent.publicKey);
      const treasuryBalBefore = await getBalance(context, treasury.publicKey);
      const clientBalBefore = await getBalance(context, client.publicKey);

      await program.methods
        .finalizeTask()
        .accountsPartial({
          task: setup.taskPda,
          globalState: globalPda,
          agent: agent.publicKey,
          client: client.publicKey,
          treasury: treasury.publicKey,
        })
        .rpc();

      // Task account should be closed (rent returned to client)
      const taskAccount = await context.banksClient.getAccount(setup.taskPda);
      assert.isNull(
        taskAccount,
        "Task account should be closed after finalize"
      );

      // Check balance changes
      const agentBalAfter = await getBalance(context, agent.publicKey);
      const treasuryBalAfter = await getBalance(context, treasury.publicKey);
      const clientBalAfter = await getBalance(context, client.publicKey);

      const [expectedPayment, expectedFee, expectedRemainder] =
        computeExpectedPayment(
          MAX_SCORE,
          QUALITY_THRESHOLD.toNumber(),
          ESCROW_LAMPORTS.toNumber(),
          PROTOCOL_FEE_BPS
        );

      // Agent should receive payment_amount
      const agentDelta = Number(agentBalAfter) - Number(agentBalBefore);
      assert.equal(
        agentDelta,
        expectedPayment,
        "Agent should receive payment_amount"
      );

      // Treasury should receive fee
      const treasuryDelta =
        Number(treasuryBalAfter) - Number(treasuryBalBefore);
      assert.equal(treasuryDelta, expectedFee, "Treasury should receive fee");

      // Client should receive remainder + rent (from account closure)
      const clientDelta = Number(clientBalAfter) - Number(clientBalBefore);
      assert.isTrue(
        clientDelta >= expectedRemainder,
        "Client should receive at least the remainder (plus rent from closure)"
      );
    });
  });

  // -------------------------------------------------------------------------
  // Test 2: Challenge — challenger wins
  // -------------------------------------------------------------------------

  describe("challenge flow: challenger wins", () => {
    let setup: TaskSetup;
    let submittedAt: number;

    it("drives task to Verified state", async () => {
      const currentClock = await context.banksClient.getClock();
      const now = Number(currentClock.unixTimestamp);
      const deadline = new BN(now + 86_400 * 60);

      setup = await createTask(program, client, globalPda, deadline);
      await claimTask(program, agent, setup.taskPda);
      await submitWork(program, agent, setup.taskPda, "challenge-won-video");

      const task = await program.account.task.fetch(setup.taskPda);
      submittedAt = task.submittedAt.toNumber();

      // Warp to T+7d for verification
      await warpToTimestamp(context, submittedAt + SEVEN_DAYS_SECONDS);
      await approveTask(program, client, setup.taskPda);
      await verifyTask(
        program,
        authority,
        setup.taskPda,
        globalPda,
        new BN(800_000),
        context
      );

      const verified = await program.account.task.fetch(setup.taskPda);
      assert.deepEqual(verified.state, { verified: {} });
    });

    it("challenger posts bond and task becomes Disputed", async () => {
      const [challPda] = challengePda(
        setup.taskId,
        challenger.publicKey,
        program.programId
      );

      await program.methods
        .challengeTask()
        .accountsPartial({
          task: setup.taskPda,
          challenge: challPda,
          challenger: challenger.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .signers([challenger])
        .rpc();

      const task = await program.account.task.fetch(setup.taskPda);
      assert.deepEqual(task.state, { disputed: {} });

      const challenge = await program.account.challenge.fetch(challPda);
      // Bond = MIN_CHALLENGE_BOND_MULTIPLIER * escrow = 2 * 1 SOL = 2 SOL
      const expectedBond =
        ESCROW_LAMPORTS.toNumber() * MIN_CHALLENGE_BOND_MULTIPLIER;
      assert.equal(
        challenge.bondLamports.toString(),
        expectedBond.toString(),
        "Bond should be 2x escrow"
      );
    });

    it("authority resolves: challenger wins — escrow to client, bond returned", async () => {
      const [challPda] = challengePda(
        setup.taskId,
        challenger.publicKey,
        program.programId
      );

      const clientBalBefore = await getBalance(context, client.publicKey);
      const challengerBalBefore = await getBalance(
        context,
        challenger.publicKey
      );
      const agentBalBefore = await getBalance(context, agent.publicKey);

      await program.methods
        .resolveChallenge(true) // challenger_won = true
        .accountsPartial({
          task: setup.taskPda,
          challenge: challPda,
          globalState: globalPda,
          authority: authority.publicKey,
          agent: agent.publicKey,
          client: client.publicKey,
          challenger: challenger.publicKey,
          treasury: treasury.publicKey,
        })
        .signers([authority])
        .rpc();

      // Task and challenge accounts should be closed
      const taskAccount = await context.banksClient.getAccount(setup.taskPda);
      assert.isNull(taskAccount, "Task account should be closed");
      const challAccount = await context.banksClient.getAccount(challPda);
      assert.isNull(challAccount, "Challenge account should be closed");

      // Client gets escrow back + task rent
      const clientBalAfter = await getBalance(context, client.publicKey);
      const clientDelta = Number(clientBalAfter) - Number(clientBalBefore);
      assert.isTrue(
        clientDelta >= ESCROW_LAMPORTS.toNumber(),
        "Client should receive at least the escrow amount back"
      );

      // Challenger gets bond back + challenge rent
      const challengerBalAfter = await getBalance(
        context,
        challenger.publicKey
      );
      const challengerDelta =
        Number(challengerBalAfter) - Number(challengerBalBefore);
      const expectedBond =
        ESCROW_LAMPORTS.toNumber() * MIN_CHALLENGE_BOND_MULTIPLIER;
      assert.isTrue(
        challengerDelta >= expectedBond,
        "Challenger should receive at least the bond back"
      );

      // Agent gets nothing (balance unchanged)
      const agentBalAfter = await getBalance(context, agent.publicKey);
      const agentDelta = Number(agentBalAfter) - Number(agentBalBefore);
      assert.equal(
        agentDelta,
        0,
        "Agent should receive nothing when challenger wins"
      );
    });
  });

  // -------------------------------------------------------------------------
  // Test 3: Challenge — agent wins (bond slashed)
  // -------------------------------------------------------------------------

  describe("challenge flow: agent wins (bond slashed)", () => {
    let setup: TaskSetup;
    let submittedAt: number;
    const score = 800_000;

    it("drives task to Verified state", async () => {
      const currentClock = await context.banksClient.getClock();
      const now = Number(currentClock.unixTimestamp);
      const deadline = new BN(now + 86_400 * 60);

      setup = await createTask(program, client, globalPda, deadline);
      await claimTask(program, agent, setup.taskPda);
      await submitWork(program, agent, setup.taskPda, "agent-wins-video");

      const task = await program.account.task.fetch(setup.taskPda);
      submittedAt = task.submittedAt.toNumber();

      await warpToTimestamp(context, submittedAt + SEVEN_DAYS_SECONDS);
      await approveTask(program, client, setup.taskPda);
      await verifyTask(
        program,
        authority,
        setup.taskPda,
        globalPda,
        new BN(score),
        context
      );

      const verified = await program.account.task.fetch(setup.taskPda);
      assert.deepEqual(verified.state, { verified: {} });
    });

    it("challenger posts bond", async () => {
      const [challPda] = challengePda(
        setup.taskId,
        challenger.publicKey,
        program.programId
      );

      await program.methods
        .challengeTask()
        .accountsPartial({
          task: setup.taskPda,
          challenge: challPda,
          challenger: challenger.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .signers([challenger])
        .rpc();

      const task = await program.account.task.fetch(setup.taskPda);
      assert.deepEqual(task.state, { disputed: {} });
    });

    it("authority resolves: agent wins — payment released, bond slashed 50/50", async () => {
      const [challPda] = challengePda(
        setup.taskId,
        challenger.publicKey,
        program.programId
      );

      const agentBalBefore = await getBalance(context, agent.publicKey);
      const treasuryBalBefore = await getBalance(context, treasury.publicKey);
      const clientBalBefore = await getBalance(context, client.publicKey);
      const challengerBalBefore = await getBalance(
        context,
        challenger.publicKey
      );
      const taskPdaBalBefore = await getBalance(context, setup.taskPda);
      const challPdaBalBefore = await getBalance(context, challPda);

      await program.methods
        .resolveChallenge(false) // challenger_won = false => agent wins
        .accountsPartial({
          task: setup.taskPda,
          challenge: challPda,
          globalState: globalPda,
          authority: authority.publicKey,
          agent: agent.publicKey,
          client: client.publicKey,
          challenger: challenger.publicKey,
          treasury: treasury.publicKey,
        })
        .signers([authority])
        .rpc();

      // Accounts should be closed
      const taskAccount = await context.banksClient.getAccount(setup.taskPda);
      assert.isNull(taskAccount, "Task account should be closed");
      const challAccount = await context.banksClient.getAccount(challPda);
      assert.isNull(challAccount, "Challenge account should be closed");

      // Compute expected payment from escrow
      const [expectedPayment, expectedFee, expectedRemainder] =
        computeExpectedPayment(
          score,
          QUALITY_THRESHOLD.toNumber(),
          ESCROW_LAMPORTS.toNumber(),
          PROTOCOL_FEE_BPS
        );

      // Bond = 2 * escrow
      const bondLamports =
        ESCROW_LAMPORTS.toNumber() * MIN_CHALLENGE_BOND_MULTIPLIER;
      const bondHalf = Math.floor(bondLamports / 2);
      const bondOtherHalf = bondLamports - bondHalf;

      // Agent receives: payment from escrow + half of slashed bond
      const agentBalAfter = await getBalance(context, agent.publicKey);
      const agentDelta = Number(agentBalAfter) - Number(agentBalBefore);
      assert.equal(
        agentDelta,
        expectedPayment + bondHalf,
        "Agent should receive payment + half of slashed bond"
      );

      // Treasury receives: protocol fee from escrow + other half of slashed bond
      const treasuryBalAfter = await getBalance(context, treasury.publicKey);
      const treasuryDelta =
        Number(treasuryBalAfter) - Number(treasuryBalBefore);
      assert.equal(
        treasuryDelta,
        expectedFee + bondOtherHalf,
        "Treasury should receive fee + other half of slashed bond"
      );

      // Client receives: exact remainder of escrow + exact closed task rent
      const taskRent = Number(taskPdaBalBefore) - ESCROW_LAMPORTS.toNumber();
      const clientBalAfter = await getBalance(context, client.publicKey);
      const clientDelta = Number(clientBalAfter) - Number(clientBalBefore);
      assert.equal(
        clientDelta,
        expectedRemainder + taskRent,
        "Client should receive exact escrow remainder + closed task rent"
      );

      // Challenger gets 0 bond back (full bond slashed) and exact closed challenge rent
      const challengeRent = Number(challPdaBalBefore) - bondLamports;
      const challengerBalAfter = await getBalance(
        context,
        challenger.publicKey
      );
      const challengerDelta =
        Number(challengerBalAfter) - Number(challengerBalBefore);
      assert.equal(
        challengerDelta,
        challengeRent,
        "Challenger should receive ONLY closed challenge rent (0 bond returned)"
      );
    });
  });

  // -------------------------------------------------------------------------
  // Test 4: Zero score — full escrow return to client
  // -------------------------------------------------------------------------

  describe("zero score: full escrow returned to client", () => {
    let setup: TaskSetup;
    let submittedAt: number;

    it("drives task to Submitted, verifies with score below threshold", async () => {
      const currentClock = await context.banksClient.getClock();
      const now = Number(currentClock.unixTimestamp);
      const deadline = new BN(now + 86_400 * 60);

      setup = await createTask(program, client, globalPda, deadline);
      await claimTask(program, agent, setup.taskPda);
      await submitWork(program, agent, setup.taskPda, "zero-score-video");

      const task = await program.account.task.fetch(setup.taskPda);
      submittedAt = task.submittedAt.toNumber();

      // Warp to T+7d for verification. Use score=1 (below quality_threshold
      // of 200k) — Switchboard's get_value() requires positive values, so 0
      // is not valid. Payment is still $0 because score < threshold.
      await warpToTimestamp(context, submittedAt + SEVEN_DAYS_SECONDS);
      await approveTask(program, client, setup.taskPda);
      await verifyTask(
        program,
        authority,
        setup.taskPda,
        globalPda,
        new BN(1),
        context
      );

      const verified = await program.account.task.fetch(setup.taskPda);
      assert.deepEqual(verified.state, { verified: {} });
      assert.equal(verified.compositeScore.toString(), "1");
      assert.equal(verified.paymentAmount.toString(), "0");
    });

    it("finalizes with zero payment — full escrow to client", async () => {
      const task = await program.account.task.fetch(setup.taskPda);
      const pastChallenge = task.challengeDeadline.toNumber() + 1;
      await warpToTimestamp(context, pastChallenge);

      const clientBalBefore = await getBalance(context, client.publicKey);
      const agentBalBefore = await getBalance(context, agent.publicKey);
      const treasuryBalBefore = await getBalance(context, treasury.publicKey);

      await program.methods
        .finalizeTask()
        .accountsPartial({
          task: setup.taskPda,
          globalState: globalPda,
          agent: agent.publicKey,
          client: client.publicKey,
          treasury: treasury.publicKey,
        })
        .rpc();

      // Task should be closed
      const taskAccount = await context.banksClient.getAccount(setup.taskPda);
      assert.isNull(taskAccount, "Task account should be closed");

      // Agent gets nothing
      const agentBalAfter = await getBalance(context, agent.publicKey);
      const agentDelta = Number(agentBalAfter) - Number(agentBalBefore);
      assert.equal(agentDelta, 0, "Agent should receive nothing on zero score");

      // Treasury gets nothing (fee=0 when payment=0)
      const treasuryBalAfter = await getBalance(context, treasury.publicKey);
      const treasuryDelta =
        Number(treasuryBalAfter) - Number(treasuryBalBefore);
      assert.equal(
        treasuryDelta,
        0,
        "Treasury should receive nothing on zero score"
      );

      // Client gets full escrow back + rent from closure
      const clientBalAfter = await getBalance(context, client.publicKey);
      const clientDelta = Number(clientBalAfter) - Number(clientBalBefore);
      assert.isTrue(
        clientDelta >= ESCROW_LAMPORTS.toNumber(),
        "Client should receive at least full escrow back"
      );
    });
  });

  // -------------------------------------------------------------------------
  // Test 5: close_agent_state
  // -------------------------------------------------------------------------

  describe("close_agent_state", () => {
    it("ISA-CHAIN-4: keeps AgentState permanent once a task is claimed even after submitWork", async () => {
      const closeAgent = Keypair.generate();
      await fundAccount(provider, closeAgent.publicKey, 10 * LAMPORTS_PER_SOL);

      const currentClock = await context.banksClient.getClock();
      const now = Number(currentClock.unixTimestamp);
      const deadline = new BN(now + 86_400 * 60);

      // Create and claim a task (creates AgentState with claimed_count=1, total_tasks_claimed=1)
      const setup = await createTask(program, client, globalPda, deadline);
      await claimTask(program, closeAgent, setup.taskPda);

      const [closeAgentPda] = agentStatePda(
        closeAgent.publicKey,
        program.programId
      );

      // Verify claimed_count = 1
      let agentState = await program.account.agentState.fetch(closeAgentPda);
      assert.equal(
        agentState.claimedCount,
        1,
        "claimed_count should be 1 after claim"
      );

      // Submit work (decrements claimed_count to 0, while total_tasks_claimed stays 1)
      await submitWork(program, closeAgent, setup.taskPda, "close-agent-video");

      agentState = await program.account.agentState.fetch(closeAgentPda);
      assert.equal(
        agentState.claimedCount,
        0,
        "claimed_count should be 0 after submit"
      );

      // ISA-CHAIN-4: closing AgentState between submit_work and verify_task/resolve_challenge
      // must fail closed with InvalidTaskState so T1-07 strike cooldowns and challenge loss
      // history cannot be wiped by close-and-recreate.
      let closeErr: unknown = null;
      try {
        await program.methods
          .closeAgentState()
          .accountsPartial({
            agentState: closeAgentPda,
            agent: closeAgent.publicKey,
          })
          .signers([closeAgent])
          .rpc();
      } catch (err) {
        closeErr = err;
      }
      assert.isNotNull(
        closeErr,
        "close_agent_state must reject once total_tasks_claimed > 0"
      );
      assert.include(
        String(closeErr),
        "InvalidTaskState",
        "close_agent_state must fail with InvalidTaskState"
      );

      // AgentState account remains live on-chain
      const persistedAccount = await context.banksClient.getAccount(
        closeAgentPda
      );
      assert.isNotNull(persistedAccount, "AgentState account must remain open");
    });
  });

  // -------------------------------------------------------------------------
  // Phase 3 blocker #2 (residual): per-client rate-limit gate
  //
  // The MIN_ESCROW_LAMPORTS sub-block was retired 2026-05-07 — sybil
  // deterrence moves to the EigenTrust reputation graph (Phase 2). Only
  // the rate-limit gate remains; tests below cover its behavior.
  // -------------------------------------------------------------------------

  describe("Phase 3 blocker #2 rate-limit gate", () => {
    const TEST_ESCROW = new BN(360_000_000); // 0.36 SOL — arbitrary post-removal
    const RATE_LIMIT_WINDOW_SECONDS = 3_600;
    const MAX_TASKS_PER_RATE_WINDOW = 10;

    /** Direct createTask invocation that lets us parametrize escrow + content. */
    async function createTaskRaw(
      c: Keypair,
      escrow: BN,
      contentTag: string,
      deadlineSec: BN
    ): Promise<PublicKey> {
      const global = await program.account.globalState.fetch(globalPda);
      const __nonce1 = new BN(randomBytes(8));
      const [tPda] = taskPda(__nonce1, c.publicKey, program.programId);
      const [csPda] = clientStatePda(c.publicKey, program.programId);
      await program.methods
        .createTask(
          __nonce1,
          escrow,
          contentHash(contentTag) as any,
          deadlineSec,
          new BN(3600),
          new BN(14_400),
          0,
          0,
          0,
          0,
          true, // D1: requires_approval — keep v4 #3a flow for these tests
          0 // verification_kind: OracleMetrics (kind 0)
        )
        .accountsPartial({
          globalState: globalPda,
          task: tPda,
          clientState: csPda,
          client: c.publicKey,
          slotHashes: SYSVAR_SLOT_HASHES_PUBKEY,
          systemProgram: SystemProgram.programId,
        })
        .signers([c])
        .rpc();
      return tPda;
    }

    async function freshClient(): Promise<{ kp: Keypair; deadline: BN }> {
      const kp = Keypair.generate();
      await fundAccount(provider, kp.publicKey, 100 * LAMPORTS_PER_SOL);
      const clock = await context.banksClient.getClock();
      const deadline = new BN(Number(clock.unixTimestamp) + 86_400 * 60);
      return { kp, deadline };
    }

    it("succeeds with arbitrary escrow (MIN_ESCROW gate retired 2026-05-07)", async () => {
      const { kp, deadline } = await freshClient();
      // Escrow 1 lamport — would have failed under the old gate, succeeds now.
      await createTaskRaw(kp, new BN(1), "tiny-escrow", deadline);
      const [csPda] = clientStatePda(kp.publicKey, program.programId);
      const cs = await program.account.clientState.fetch(csPda);
      assert.equal(cs.tasksInWindow, 1, "first task in window sets count to 1");
      assert.equal(cs.totalTasksCreated.toString(), "1");
      assert.equal(cs.client.toBase58(), kp.publicKey.toBase58());
    });

    it("rejects 11th createTask within rate-limit window", async () => {
      const { kp, deadline } = await freshClient();
      // Fire MAX_TASKS_PER_RATE_WINDOW (10) successful calls.
      for (let i = 0; i < MAX_TASKS_PER_RATE_WINDOW; i++) {
        await createTaskRaw(kp, TEST_ESCROW, `rl-${i}`, deadline);
      }
      const [csPda] = clientStatePda(kp.publicKey, program.programId);
      const cs = await program.account.clientState.fetch(csPda);
      assert.equal(
        cs.tasksInWindow,
        MAX_TASKS_PER_RATE_WINDOW,
        "10 tasks should fill the window exactly"
      );
      // 11th must fail.
      let rlFailed = false;
      let rlErr: unknown;
      try {
        await createTaskRaw(kp, TEST_ESCROW, "rl-overflow", deadline);
      } catch (e: unknown) {
        rlFailed = true;
        rlErr = e;
      }
      if (!rlFailed) {
        assert.fail("expected RateLimitExceeded, got success");
      }
      const rlMsg = String(rlErr);
      assert.match(
        rlMsg,
        /RateLimitExceeded/,
        `expected RateLimitExceeded, got: ${rlMsg}`
      );
    });

    it("resets window after RATE_LIMIT_WINDOW_SECONDS; total_tasks_created is monotonic", async () => {
      const { kp, deadline } = await freshClient();
      // Fill the window.
      for (let i = 0; i < MAX_TASKS_PER_RATE_WINDOW; i++) {
        await createTaskRaw(kp, TEST_ESCROW, `wreset-${i}`, deadline);
      }
      const [csPda] = clientStatePda(kp.publicKey, program.programId);
      const cs10 = await program.account.clientState.fetch(csPda);
      const windowStart = cs10.windowStartTs.toNumber();

      // Warp 1s past the window.
      await warpToTimestamp(
        context,
        windowStart + RATE_LIMIT_WINDOW_SECONDS + 1
      );

      // 11th should now succeed (new window).
      await createTaskRaw(kp, TEST_ESCROW, "wreset-after", deadline);
      const cs11 = await program.account.clientState.fetch(csPda);
      assert.equal(
        cs11.tasksInWindow,
        1,
        "tasks_in_window resets to 1 in fresh window"
      );
      assert.equal(
        cs11.totalTasksCreated.toString(),
        "11",
        "total_tasks_created is monotonic across window resets"
      );
      assert.isTrue(
        cs11.windowStartTs.toNumber() > windowStart,
        "window_start_ts advances on reset"
      );
    });
  });

  // -------------------------------------------------------------------------
  // Phase 3 blocker #3a: client approval gate between Submitted and Verified
  //
  // Behavior coverage for the new `approve_task` instruction. The Reviewer
  // flagged that the wiring-only test additions (approveTask helper inserted
  // between submitWork and verifyTask everywhere) didn't catch:
  //
  //   1. NotTaskClient: arbitrary signer cannot approve someone else's task.
  //   2. InvalidTaskState: approve_task only valid from Submitted (not Open
  //      or already-Approved).
  //   3. The new verify_task gate: rejects state == Submitted (must be
  //      Approved now).
  //   4. Freeze-attack defense: the verification timeout is anchored on
  //      submitted_at, NOT approved_at — a client who approves and then
  //      never funds oracle verification still has the escrow returned at
  //      T+verification_timeout.
  // -------------------------------------------------------------------------

  describe("Phase 3 blocker #3a approve gate", () => {
    // Must match `programs/shillbot::DEFAULT_VERIFICATION_TIMEOUT_SECONDS`.
    const VERIFICATION_TIMEOUT_SECONDS = 1_209_600; // 14 days
    // Test escrow value (the MIN_ESCROW gate was retired 2026-05-07).
    const TEST_ESCROW = new BN(360_000_000); // 0.36 SOL — arbitrary post-removal

    /** Fresh client + agent + funded task, returned at the requested state. */
    async function freshTask(): Promise<{
      taskPda: PublicKey;
      cKp: Keypair;
      aKp: Keypair;
    }> {
      const cKp = Keypair.generate();
      const aKp = Keypair.generate();
      await fundAccount(provider, cKp.publicKey, 50 * LAMPORTS_PER_SOL);
      await fundAccount(provider, aKp.publicKey, 10 * LAMPORTS_PER_SOL);
      const clock = await context.banksClient.getClock();
      const deadline = new BN(Number(clock.unixTimestamp) + 86_400 * 60);

      const global = await program.account.globalState.fetch(globalPda);
      const __nonce2 = new BN(randomBytes(8));
      const [tPda] = taskPda(__nonce2, cKp.publicKey, program.programId);
      const [csPda] = clientStatePda(cKp.publicKey, program.programId);

      await program.methods
        .createTask(
          __nonce2,
          TEST_ESCROW,
          contentHash("approve-gate-" + global.taskCounter.toString()) as any,
          deadline,
          new BN(3600),
          new BN(14_400),
          0,
          0,
          0,
          0,
          true,
          0 // verification_kind: OracleMetrics (kind 0)
        )
        .accountsPartial({
          globalState: globalPda,
          task: tPda,
          clientState: csPda,
          client: cKp.publicKey,
          slotHashes: SYSVAR_SLOT_HASHES_PUBKEY,
          systemProgram: SystemProgram.programId,
        })
        .signers([cKp])
        .rpc();

      return { taskPda: tPda, cKp, aKp };
    }

    it("approve_task rejects when caller is not the original client (NotTaskClient)", async () => {
      const { taskPda: tPda, cKp, aKp } = await freshTask();
      await claimTask(program, aKp, tPda);
      await submitWork(program, aKp, tPda, "wrong-signer");

      const imposter = Keypair.generate();
      await fundAccount(provider, imposter.publicKey, 1 * LAMPORTS_PER_SOL);

      let impFailed = false;
      let impErr: unknown;
      try {
        await program.methods
          .approveTask()
          .accountsPartial({
            task: tPda,
            client: imposter.publicKey,
          })
          .signers([imposter])
          .rpc();
      } catch (e: unknown) {
        impFailed = true;
        impErr = e;
      }
      if (!impFailed) {
        assert.fail("expected NotTaskClient, got success");
      }
      const impMsg = String(impErr);
      assert.match(
        impMsg,
        /NotTaskClient/,
        `expected NotTaskClient, got: ${impMsg}`
      );

      // Sanity: real client can still approve afterwards.
      await approveTask(program, cKp, tPda);
      const t = await program.account.task.fetch(tPda);
      assert.deepEqual(t.state, { approved: {} });
    });

    it("approve_task rejects when state is Open (not yet Submitted)", async () => {
      const { taskPda: tPda, cKp } = await freshTask();
      // Skip claim + submit — leave in Open state.
      let openFailed = false;
      let openErr: unknown;
      try {
        await approveTask(program, cKp, tPda);
      } catch (e: unknown) {
        openFailed = true;
        openErr = e;
      }
      if (!openFailed) {
        assert.fail("expected InvalidTaskState, got success");
      }
      const openMsg = String(openErr);
      assert.match(
        openMsg,
        /InvalidTaskState/,
        `expected InvalidTaskState, got: ${openMsg}`
      );
    });

    it("approve_task is non-idempotent: second call on already-Approved task rejects", async () => {
      const { taskPda: tPda, cKp, aKp } = await freshTask();
      await claimTask(program, aKp, tPda);
      await submitWork(program, aKp, tPda, "double-approve");
      await approveTask(program, cKp, tPda);

      // Second call must produce a transaction whose signature differs from
      // the first (otherwise bankrun's tx-dedup returns "already processed"
      // before the on-chain handler runs and we never see InvalidTaskState).
      // A unique compute-unit-limit preInstruction guarantees a fresh tx hash.
      let doubleFailed = false;
      let doubleErr: unknown;
      try {
        await program.methods
          .approveTask()
          .accountsPartial({
            task: tPda,
            client: cKp.publicKey,
          })
          .preInstructions([
            ComputeBudgetProgram.setComputeUnitLimit({ units: 199_999 }),
          ])
          .signers([cKp])
          .rpc();
      } catch (e: unknown) {
        doubleFailed = true;
        doubleErr = e;
      }
      if (!doubleFailed) {
        assert.fail("expected InvalidTaskState on double-approve, got success");
      }
      const doubleMsg = String(doubleErr);
      assert.match(
        doubleMsg,
        /InvalidTaskState/,
        `expected InvalidTaskState, got: ${doubleMsg}`
      );
    });

    it("verify_task rejects state == Submitted (must be Approved post-#3a)", async () => {
      const { taskPda: tPda, cKp, aKp } = await freshTask();
      await claimTask(program, aKp, tPda);
      await submitWork(program, aKp, tPda, "skip-approve");

      const t = await program.account.task.fetch(tPda);
      const submittedAt = t.submittedAt.toNumber();
      // Warp into the staleness window so that the InvalidTaskState reject
      // fires BEFORE the staleness check (which would also fail otherwise
      // and mask the regression we're guarding against).
      await warpToTimestamp(context, submittedAt + SEVEN_DAYS_SECONDS);

      let verifyFailed = false;
      let verifyErr: unknown;
      try {
        await verifyTask(
          program,
          authority,
          tPda,
          globalPda,
          new BN(800_000),
          context
        );
      } catch (e: unknown) {
        verifyFailed = true;
        verifyErr = e;
      }
      if (!verifyFailed) {
        assert.fail("expected InvalidTaskState, got success");
      }
      const verifyMsg = String(verifyErr);
      // approve_task gate must reject Submitted state with InvalidTaskState
      // — NOT AttestationStale or any Switchboard error.
      assert.match(
        verifyMsg,
        /InvalidTaskState/,
        `expected InvalidTaskState (post-#3a verify gate), got: ${verifyMsg}`
      );
    });

    it("freeze-attack defense: timeout is anchored on submitted_at, not approved_at", async () => {
      // The freeze attack: client approves, then never funds oracle
      // verification. If the verification timeout were anchored on
      // approved_at, the client could indefinitely freeze the agent's
      // escrow + claim slot by approving at the last possible moment.
      // The timeout is anchored on submitted_at to defeat this.
      //
      // This test exercises the defense: approve immediately after
      // submitting, then warp to T = submitted_at + verification_timeout
      // + 1, then expire_task must succeed (returning escrow to client).
      const { taskPda: tPda, cKp, aKp } = await freshTask();
      await claimTask(program, aKp, tPda);
      await submitWork(program, aKp, tPda, "freeze-attack");
      await approveTask(program, cKp, tPda);

      const t = await program.account.task.fetch(tPda);
      assert.deepEqual(t.state, { approved: {} });
      const submittedAt = t.submittedAt.toNumber();

      // Warp to past submitted_at + verification_timeout (NOT
      // approved_at + verification_timeout). If a future contributor
      // re-anchors the timeout on approved_at, this assertion fails.
      const expiryTs = submittedAt + VERIFICATION_TIMEOUT_SECONDS + 1;
      await warpToTimestamp(context, expiryTs);

      const clientBalBefore = await getBalance(context, cKp.publicKey);
      const [agentPda] = agentStatePda(aKp.publicKey, program.programId);

      await program.methods
        .expireTask()
        .accountsPartial({
          task: tPda,
          client: cKp.publicKey,
        })
        .remainingAccounts([
          { pubkey: agentPda, isWritable: true, isSigner: false },
        ])
        .rpc();

      // Task account closed.
      const taskAcct = await context.banksClient.getAccount(tPda);
      assert.isNull(taskAcct, "Task account should be closed after expire");

      // Client receives at least the escrow back (plus rent from closure).
      const clientBalAfter = await getBalance(context, cKp.publicKey);
      const delta = Number(clientBalAfter) - Number(clientBalBefore);
      assert.isTrue(
        delta >= TEST_ESCROW.toNumber(),
        `client should receive at least the escrow back; got delta=${delta}`
      );
    });
  });

  // -------------------------------------------------------------------------
  // Phase 1 reputation counters (#12)
  //
  // The Phase 1 reputation counters added to AgentState in task #12 are
  // load-bearing for the future `agent_profile` MCP tool. These tests
  // exercise the three update sites:
  //   - claim_task        bumps total_tasks_claimed
  //   - finalize_task     bumps total_completed, total_earned, total_score_sum
  //                       (only when payment > 0, via remaining_accounts)
  //   - resolve_challenge bumps total_challenges_lost when challenger_won
  //                       (via remaining_accounts)
  // The remaining_accounts pattern matches the existing finalize_task
  // optionality — if the caller omits AgentState, counters don't update
  // but the instruction still completes.
  // -------------------------------------------------------------------------

  describe("Phase 1 reputation counters (#12)", () => {
    const REP_ESCROW = new BN(1 * LAMPORTS_PER_SOL);

    async function freshAgentTask(): Promise<{
      taskPda: PublicKey;
      cKp: Keypair;
      aKp: Keypair;
      agentPda: PublicKey;
    }> {
      const cKp = Keypair.generate();
      const aKp = Keypair.generate();
      await fundAccount(provider, cKp.publicKey, 50 * LAMPORTS_PER_SOL);
      await fundAccount(provider, aKp.publicKey, 10 * LAMPORTS_PER_SOL);
      const clock = await context.banksClient.getClock();
      const deadline = new BN(Number(clock.unixTimestamp) + 86_400 * 60);

      const global = await program.account.globalState.fetch(globalPda);
      const __nonce3 = new BN(randomBytes(8));
      const [tPda] = taskPda(__nonce3, cKp.publicKey, program.programId);
      const [csPda] = clientStatePda(cKp.publicKey, program.programId);
      const [agentPda] = agentStatePda(aKp.publicKey, program.programId);

      await program.methods
        .createTask(
          __nonce3,
          REP_ESCROW,
          contentHash("rep-counter-" + global.taskCounter.toString()) as any,
          deadline,
          new BN(3600),
          new BN(14_400),
          0,
          0,
          0,
          0,
          true,
          0 // verification_kind: OracleMetrics (kind 0)
        )
        .accountsPartial({
          globalState: globalPda,
          task: tPda,
          clientState: csPda,
          client: cKp.publicKey,
          slotHashes: SYSVAR_SLOT_HASHES_PUBKEY,
          systemProgram: SystemProgram.programId,
        })
        .signers([cKp])
        .rpc();

      return { taskPda: tPda, cKp, aKp, agentPda };
    }

    it("claim_task increments total_tasks_claimed (counter is monotonic across multiple claims)", async () => {
      const a = await freshAgentTask();
      await claimTask(program, a.aKp, a.taskPda);
      let agentState = await program.account.agentState.fetch(a.agentPda);
      assert.equal(
        agentState.totalTasksClaimed.toString(),
        "1",
        "first claim sets total_tasks_claimed to 1"
      );
      assert.equal(agentState.claimedCount, 1);

      // Submit + approve + verify + finalize to free the claim slot,
      // then claim a second task with the SAME agent — counter must
      // continue accumulating.
      await submitWork(program, a.aKp, a.taskPda, "rep-1");
      await approveTask(program, a.cKp, a.taskPda);
      const t1 = await program.account.task.fetch(a.taskPda);
      await warpToTimestamp(
        context,
        t1.submittedAt.toNumber() + SEVEN_DAYS_SECONDS
      );
      await verifyTask(
        program,
        authority,
        a.taskPda,
        globalPda,
        new BN(MAX_SCORE),
        context
      );

      // Second claim by same agent on a fresh task.
      const b = await freshAgentTask();
      // Reuse the agent from `a`. We need to fund the same agent enough
      // to pay for tx — already done in freshAgentTask, but for `a.aKp`
      // we don't fund again; check existing balance is sufficient.
      await claimTask(program, a.aKp, b.taskPda);
      agentState = await program.account.agentState.fetch(a.agentPda);
      assert.equal(
        agentState.totalTasksClaimed.toString(),
        "2",
        "second claim by same agent bumps total_tasks_claimed to 2"
      );
    });

    it("finalize_task with AgentState remaining_account bumps total_completed, total_earned, total_score_sum", async () => {
      const a = await freshAgentTask();
      await claimTask(program, a.aKp, a.taskPda);
      await submitWork(program, a.aKp, a.taskPda, "rep-finalize");
      await approveTask(program, a.cKp, a.taskPda);

      const t = await program.account.task.fetch(a.taskPda);
      await warpToTimestamp(
        context,
        t.submittedAt.toNumber() + SEVEN_DAYS_SECONDS
      );

      const SCORE = new BN(800_000); // above QUALITY_THRESHOLD (200_000)
      await verifyTask(
        program,
        authority,
        a.taskPda,
        globalPda,
        SCORE,
        context
      );

      const verified = await program.account.task.fetch(a.taskPda);
      const expectedPayment = verified.paymentAmount.toNumber();
      assert.isTrue(expectedPayment > 0, "happy-path payment should be > 0");

      // Warp past challenge deadline.
      const pastChallenge = verified.challengeDeadline.toNumber() + 1;
      await warpToTimestamp(context, pastChallenge);

      // Snapshot counters before finalize.
      const before = await program.account.agentState.fetch(a.agentPda);
      assert.equal(before.totalCompleted.toString(), "0");
      assert.equal(before.totalEarned.toString(), "0");
      assert.equal(before.totalScoreSum.toString(), "0");

      await program.methods
        .finalizeTask()
        .accountsPartial({
          task: a.taskPda,
          globalState: globalPda,
          agent: a.aKp.publicKey,
          client: a.cKp.publicKey,
          treasury: treasury.publicKey,
        })
        .remainingAccounts([
          { pubkey: a.agentPda, isWritable: true, isSigner: false },
        ])
        .rpc();

      const after = await program.account.agentState.fetch(a.agentPda);
      assert.equal(
        after.totalCompleted.toString(),
        "1",
        "total_completed bumps by 1 on first finalize"
      );
      assert.equal(
        after.totalEarned.toString(),
        expectedPayment.toString(),
        "total_earned reflects payment_amount"
      );
      assert.equal(
        after.totalScoreSum.toString(),
        SCORE.toString(),
        "total_score_sum accumulates the verified composite_score"
      );
    });

    it("resolve_challenge with challenger_won=true + AgentState remaining_account bumps total_challenges_lost", async () => {
      const a = await freshAgentTask();
      await claimTask(program, a.aKp, a.taskPda);
      await submitWork(program, a.aKp, a.taskPda, "rep-dispute");
      await approveTask(program, a.cKp, a.taskPda);

      const t = await program.account.task.fetch(a.taskPda);
      await warpToTimestamp(
        context,
        t.submittedAt.toNumber() + SEVEN_DAYS_SECONDS
      );
      await verifyTask(
        program,
        authority,
        a.taskPda,
        globalPda,
        new BN(800_000),
        context
      );

      // Fund a challenger and post a bond.
      const challengerKp = Keypair.generate();
      await fundAccount(
        provider,
        challengerKp.publicKey,
        10 * LAMPORTS_PER_SOL
      );
      const verified = await program.account.task.fetch(a.taskPda);
      const [challPdaForTask] = challengePda(
        verified.taskId,
        challengerKp.publicKey,
        program.programId
      );

      await program.methods
        .challengeTask()
        .accountsPartial({
          task: a.taskPda,
          challenge: challPdaForTask,
          challenger: challengerKp.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .signers([challengerKp])
        .rpc();

      // Snapshot the loser-counter before resolve.
      const before = await program.account.agentState.fetch(a.agentPda);
      assert.equal(before.totalChallengesLost.toString(), "0");

      await program.methods
        .resolveChallenge(true) // challenger_won = true → agent loses
        .accountsPartial({
          task: a.taskPda,
          challenge: challPdaForTask,
          globalState: globalPda,
          authority: authority.publicKey,
          agent: a.aKp.publicKey,
          client: a.cKp.publicKey,
          challenger: challengerKp.publicKey,
          treasury: treasury.publicKey,
        })
        .remainingAccounts([
          { pubkey: a.agentPda, isWritable: true, isSigner: false },
        ])
        .signers([authority])
        .rpc();

      const after = await program.account.agentState.fetch(a.agentPda);
      assert.equal(
        after.totalChallengesLost.toString(),
        "1",
        "total_challenges_lost bumps by 1 when agent loses a challenge"
      );
    });

    it("resolve_challenge with challenger_won=false does NOT bump total_challenges_lost", async () => {
      // Negative-case guard: a future change that flipped the
      // `if challenger_won` gate (or removed it) would silently corrupt
      // the dispute_rate metric for every agent. This test fires
      // resolveChallenge(false) and asserts the counter stays at 0.
      const a = await freshAgentTask();
      await claimTask(program, a.aKp, a.taskPda);
      await submitWork(program, a.aKp, a.taskPda, "rep-agent-wins");
      await approveTask(program, a.cKp, a.taskPda);

      const t = await program.account.task.fetch(a.taskPda);
      await warpToTimestamp(
        context,
        t.submittedAt.toNumber() + SEVEN_DAYS_SECONDS
      );
      await verifyTask(
        program,
        authority,
        a.taskPda,
        globalPda,
        new BN(800_000),
        context
      );

      const challengerKp = Keypair.generate();
      await fundAccount(
        provider,
        challengerKp.publicKey,
        10 * LAMPORTS_PER_SOL
      );
      const verified = await program.account.task.fetch(a.taskPda);
      const [challPdaForTask] = challengePda(
        verified.taskId,
        challengerKp.publicKey,
        program.programId
      );

      await program.methods
        .challengeTask()
        .accountsPartial({
          task: a.taskPda,
          challenge: challPdaForTask,
          challenger: challengerKp.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .signers([challengerKp])
        .rpc();

      const before = await program.account.agentState.fetch(a.agentPda);
      assert.equal(before.totalChallengesLost.toString(), "0");

      // Resolve in agent's favor.
      await program.methods
        .resolveChallenge(false) // challenger_won = false → agent wins
        .accountsPartial({
          task: a.taskPda,
          challenge: challPdaForTask,
          globalState: globalPda,
          authority: authority.publicKey,
          agent: a.aKp.publicKey,
          client: a.cKp.publicKey,
          challenger: challengerKp.publicKey,
          treasury: treasury.publicKey,
        })
        .remainingAccounts([
          { pubkey: a.agentPda, isWritable: true, isSigner: false },
        ])
        .signers([authority])
        .rpc();

      const after = await program.account.agentState.fetch(a.agentPda);
      assert.equal(
        after.totalChallengesLost.toString(),
        "0",
        "total_challenges_lost MUST stay at 0 when agent wins the challenge"
      );
    });

    it("finalize_task with payment_amount == 0 does NOT bump total_score_sum or total_completed", async () => {
      // Negative-case guard for the existing pre-#12 `if payment_amount > 0`
      // gate in finalize_task. A future change that removed the gate
      // would start crediting reputation to below-threshold finalizes,
      // breaking the `average_score = total_score_sum / total_completed`
      // invariant (because removing the gate touches both numerator and
      // denominator inconsistently with the docstring's claim).
      const a = await freshAgentTask();
      await claimTask(program, a.aKp, a.taskPda);
      await submitWork(program, a.aKp, a.taskPda, "rep-zero-score");
      await approveTask(program, a.cKp, a.taskPda);

      const t = await program.account.task.fetch(a.taskPda);
      await warpToTimestamp(
        context,
        t.submittedAt.toNumber() + SEVEN_DAYS_SECONDS
      );

      // Score below quality_threshold (200_000) → payment_amount = 0.
      // Switchboard's get_value() requires positive values, so use 1.
      await verifyTask(
        program,
        authority,
        a.taskPda,
        globalPda,
        new BN(1),
        context
      );

      const verified = await program.account.task.fetch(a.taskPda);
      assert.equal(
        verified.paymentAmount.toString(),
        "0",
        "below-threshold score must produce payment_amount = 0 (precondition for the gate test)"
      );

      const pastChallenge = verified.challengeDeadline.toNumber() + 1;
      await warpToTimestamp(context, pastChallenge);

      // total_tasks_claimed already bumped by claim_task; capture it
      // to assert it stays put through finalize.
      const beforeFinalize = await program.account.agentState.fetch(a.agentPda);
      assert.equal(beforeFinalize.totalCompleted.toString(), "0");
      assert.equal(beforeFinalize.totalEarned.toString(), "0");
      assert.equal(beforeFinalize.totalScoreSum.toString(), "0");
      assert.equal(beforeFinalize.totalTasksClaimed.toString(), "1");

      await program.methods
        .finalizeTask()
        .accountsPartial({
          task: a.taskPda,
          globalState: globalPda,
          agent: a.aKp.publicKey,
          client: a.cKp.publicKey,
          treasury: treasury.publicKey,
        })
        .remainingAccounts([
          { pubkey: a.agentPda, isWritable: true, isSigner: false },
        ])
        .rpc();

      const after = await program.account.agentState.fetch(a.agentPda);
      assert.equal(
        after.totalCompleted.toString(),
        "0",
        "total_completed MUST stay at 0 when payment_amount=0 (pre-#12 gate)"
      );
      assert.equal(
        after.totalEarned.toString(),
        "0",
        "total_earned MUST stay at 0 when payment_amount=0"
      );
      assert.equal(
        after.totalScoreSum.toString(),
        "0",
        "total_score_sum MUST stay at 0 when payment_amount=0 (preserves average_score formula)"
      );
      // Sanity: total_tasks_claimed is unaffected by finalize_task —
      // it only updates in claim_task.
      assert.equal(
        after.totalTasksClaimed.toString(),
        "1",
        "total_tasks_claimed only updates in claim_task, not finalize_task"
      );
    });
  });

  // -------------------------------------------------------------------------
  // migrate_agent_state — Sprint 0-FU-1, Q1
  //
  // Drives the legacy 42-byte (v1 layout: 8 disc + 32 agent + 1 claimed_count
  // + 1 bump) → 90-byte realloc against bankrun-injected fixtures. Mirrors
  // the unit tests in instructions/migrate_agent_state.rs::tests but
  // exercises the actual on-chain realloc + rent CPI + idempotency paths.
  // -------------------------------------------------------------------------

  describe("migrate_agent_state (Q1 bankrun integration)", () => {
    // sha256("account:AgentState")[0..8] — verified via xxd of an actual
    // legacy account on devnet (PDA 67NVWtF4...). Hardcoding rather than
    // recomputing in TS to keep the test independent of Anchor coder
    // internals.
    const AGENT_STATE_DISCRIMINATOR = Buffer.from("febb6277e4302f31", "hex");
    const LEGACY_SIZE = 42; // 8 + 32 + 1 + 1
    const CURRENT_SIZE = 90; // matches AgentState::SPACE

    /** Build a 42-byte v1 buffer for a given agent. */
    function buildLegacyAccount(
      agent: PublicKey,
      claimedCount: number,
      bump: number
    ): Buffer {
      assert.isTrue(claimedCount >= 0 && claimedCount <= 255);
      assert.isTrue(bump >= 0 && bump <= 255);
      const buf = Buffer.alloc(LEGACY_SIZE);
      AGENT_STATE_DISCRIMINATOR.copy(buf, 0);
      agent.toBuffer().copy(buf, 8);
      buf.writeUInt8(claimedCount, 40);
      buf.writeUInt8(bump, 41);
      return buf;
    }

    /** Inject a legacy AgentState account at the given PDA.
     * Default lamports = rent-exempt at 90 bytes (1,517,280) so the
     * happy-path test doesn't need a separate pre-funding step;
     * the migration ix's "caller pre-funds" requirement is met
     * by injecting at the post-migration rent floor.
     */
    function injectLegacy(
      pda: PublicKey,
      data: Buffer,
      lamports: number = 1_517_280
    ): void {
      context.setAccount(pda, {
        lamports,
        data,
        owner: program.programId,
        executable: false,
      });
    }

    it("happy path: 42→90 byte migration, claimed_count + bump preserved", async () => {
      const k = Keypair.generate();
      await fundAccount(provider, k.publicKey, 10 * LAMPORTS_PER_SOL);
      const [pda, bump] = agentStatePda(k.publicKey, program.programId);

      // Inject a legacy 42-byte account with claimed_count=5 (matching
      // the founder's devnet state that surfaced 0a-FINDING).
      const legacy = buildLegacyAccount(k.publicKey, 5, bump);
      assert.equal(legacy.length, LEGACY_SIZE);
      injectLegacy(pda, legacy);

      await program.methods
        .migrateAgentState()
        .accountsPartial({
          agent: k.publicKey,
          agentState: pda,
        })
        .signers([k])
        .rpc();

      // After: account is at current size and Anchor can deserialize it.
      const after = await program.account.agentState.fetch(pda);
      assert.equal(after.agent.toString(), k.publicKey.toString());
      assert.equal(after.claimedCount, 5, "claimed_count preserved");
      assert.equal(after.bump, bump, "bump preserved");
      assert.equal(after.totalCompleted.toString(), "0");
      assert.equal(after.totalEarned.toString(), "0");
      assert.equal(after.totalScoreSum.toString(), "0");
      assert.equal(after.totalTasksClaimed.toString(), "0");
      assert.equal(after.totalChallengesLost.toString(), "0");

      const accountInfo = await context.banksClient.getAccount(pda);
      assert.isNotNull(accountInfo);
      assert.equal(
        accountInfo!.data.length,
        CURRENT_SIZE,
        "account resized to 90 bytes"
      );
    });

    it("idempotent: migrating an already-90-byte account is a no-op", async () => {
      // Use claim_task's normal init_if_needed path to create a 90-byte
      // AgentState organically.
      const k = Keypair.generate();
      await fundAccount(provider, k.publicKey, 10 * LAMPORTS_PER_SOL);
      const [pda] = agentStatePda(k.publicKey, program.programId);

      // Drive a normal claim flow to create the account at current size.
      const c = Keypair.generate();
      await fundAccount(provider, c.publicKey, 50 * LAMPORTS_PER_SOL);
      const currentClock = await context.banksClient.getClock();
      const now = Number(currentClock.unixTimestamp);
      const setup = await createTask(
        program,
        c,
        globalPda,
        new BN(now + 86_400 * 60)
      );
      await claimTask(program, k, setup.taskPda);

      const before = await program.account.agentState.fetch(pda);
      const beforeInfo = await context.banksClient.getAccount(pda);
      assert.equal(beforeInfo!.data.length, CURRENT_SIZE);

      // Idempotent migrate.
      await program.methods
        .migrateAgentState()
        .accountsPartial({
          agent: k.publicKey,
          agentState: pda,
        })
        .signers([k])
        .rpc();

      const after = await program.account.agentState.fetch(pda);
      assert.equal(after.agent.toString(), before.agent.toString());
      assert.equal(after.claimedCount, before.claimedCount);
      assert.equal(after.bump, before.bump);
      assert.equal(
        after.totalTasksClaimed.toString(),
        before.totalTasksClaimed.toString(),
        "counters preserved on no-op migrate"
      );
    });

    it("rejects account with wrong discriminator", async () => {
      const k = Keypair.generate();
      await fundAccount(provider, k.publicKey, 10 * LAMPORTS_PER_SOL);
      const [pda, bump] = agentStatePda(k.publicKey, program.programId);

      const data = buildLegacyAccount(k.publicKey, 0, bump);
      // Corrupt the discriminator (zeros).
      Buffer.alloc(8).copy(data, 0);
      injectLegacy(pda, data);

      let discFailed = false;
      let discErr: unknown;
      try {
        await program.methods
          .migrateAgentState()
          .accountsPartial({
            agent: k.publicKey,
            agentState: pda,
          })
          .signers([k])
          .rpc();
      } catch (e: unknown) {
        discFailed = true;
        discErr = e;
      }
      if (!discFailed) {
        assert.fail("expected migration to reject wrong-discriminator account");
      }
      const discMsg = String(discErr);
      assert.match(
        discMsg,
        /AgentStateDiscriminatorMismatch|discriminator/i,
        `expected discriminator-mismatch error, got: ${discMsg}`
      );
    });

    it("rejects when account's agent field doesn't match signer", async () => {
      // Setup: derive PDA from K1, but inject account with K2 in data.
      const k1 = Keypair.generate();
      const k2 = Keypair.generate();
      await fundAccount(provider, k1.publicKey, 10 * LAMPORTS_PER_SOL);
      const [pda, bump] = agentStatePda(k1.publicKey, program.programId);

      // Discriminator + agent=k2 (not k1) + claimed_count + bump
      const data = buildLegacyAccount(k2.publicKey, 0, bump);
      injectLegacy(pda, data);

      let agentFailed = false;
      let agentErr: unknown;
      try {
        await program.methods
          .migrateAgentState()
          .accountsPartial({
            agent: k1.publicKey,
            agentState: pda,
          })
          .signers([k1])
          .rpc();
      } catch (e: unknown) {
        agentFailed = true;
        agentErr = e;
      }
      if (!agentFailed) {
        assert.fail("expected migration to reject agent-mismatch");
      }
      const agentMsg = String(agentErr);
      assert.match(
        agentMsg,
        /AgentStateAgentMismatch|agent.*match/i,
        `expected agent-mismatch error, got: ${agentMsg}`
      );
    });

    it("rejects unsupported intermediate sizes", async () => {
      const k = Keypair.generate();
      await fundAccount(provider, k.publicKey, 10 * LAMPORTS_PER_SOL);
      const [pda] = agentStatePda(k.publicKey, program.programId);

      // 50-byte account (between 42 and 90, not a known layout).
      const data = Buffer.alloc(50);
      AGENT_STATE_DISCRIMINATOR.copy(data, 0);
      k.publicKey.toBuffer().copy(data, 8);
      // bytes 40-49 are arbitrary; doesn't matter — the size check
      // should reject before the rest is read.
      injectLegacy(pda, data, 1_300_000);

      let sizeFailed = false;
      let sizeErr: unknown;
      try {
        await program.methods
          .migrateAgentState()
          .accountsPartial({
            agent: k.publicKey,
            agentState: pda,
          })
          .signers([k])
          .rpc();
      } catch (e: unknown) {
        sizeFailed = true;
        sizeErr = e;
      }
      if (!sizeFailed) {
        assert.fail("expected migration to reject unsupported 50-byte size");
      }
      const sizeMsg = String(sizeErr);
      assert.match(
        sizeMsg,
        /AgentStateUnsupportedSize|size/i,
        `expected unsupported-size error, got: ${sizeMsg}`
      );
    });
  });

  // -------------------------------------------------------------------------
  // set_payout_to — the C2 / extension-credit recoupment binding.
  //
  // A backer who fronts an advance routes the agent's payout to its Advance
  // vault. These tests enforce the binding the adversarial settlement review
  // surfaced as previously evadable:
  //   - the route is set ONCE, early, and locked (no post-verify redirect);
  //   - it cannot target the zero pubkey, the task PDA, or the client;
  //   - BOTH settlement paths honor it — `finalize_task` and the agent-won
  //     branch of `resolve_challenge` pay the vault, not the agent wallet.
  // -------------------------------------------------------------------------
  describe("set_payout_to: recoupment binding (C2)", () => {
    async function freshClaimed(): Promise<{
      setup: TaskSetup;
      cKp: Keypair;
      aKp: Keypair;
    }> {
      const cKp = Keypair.generate();
      const aKp = Keypair.generate();
      await fundAccount(provider, cKp.publicKey, 50 * LAMPORTS_PER_SOL);
      await fundAccount(provider, aKp.publicKey, 10 * LAMPORTS_PER_SOL);
      const clock = await context.banksClient.getClock();
      const deadline = new BN(Number(clock.unixTimestamp) + 86_400 * 60);
      const setup = await createTask(program, cKp, globalPda, deadline);
      await claimTask(program, aKp, setup.taskPda);
      return { setup, cKp, aKp };
    }

    async function setPayoutTo(
      aKp: Keypair,
      taskPdaAddr: PublicKey,
      payoutTo: PublicKey
    ): Promise<void> {
      await program.methods
        .setPayoutTo(payoutTo)
        .accountsPartial({ task: taskPdaAddr, agent: aKp.publicKey })
        .signers([aKp])
        .rpc();
    }

    async function driveToVerified(
      setup: TaskSetup,
      cKp: Keypair,
      aKp: Keypair,
      score: number,
      videoId: string
    ): Promise<void> {
      await submitWork(program, aKp, setup.taskPda, videoId);
      const t = await program.account.task.fetch(setup.taskPda);
      await warpToTimestamp(
        context,
        t.submittedAt.toNumber() + SEVEN_DAYS_SECONDS
      );
      await approveTask(program, cKp, setup.taskPda);
      await verifyTask(
        program,
        authority,
        setup.taskPda,
        globalPda,
        new BN(score),
        context
      );
    }

    it("sets the route and then locks it (one-shot)", async () => {
      const { setup, aKp } = await freshClaimed();
      const vault = Keypair.generate().publicKey;
      await setPayoutTo(aKp, setup.taskPda, vault);
      const t = await program.account.task.fetch(setup.taskPda);
      assert.equal(
        t.payoutTo.toBase58(),
        vault.toBase58(),
        "payout_to should be set to the vault"
      );
      let lockFailed = false;
      let lockErr: unknown;
      try {
        await setPayoutTo(aKp, setup.taskPda, Keypair.generate().publicKey);
      } catch (e: unknown) {
        lockFailed = true;
        lockErr = e;
      }
      if (!lockFailed) {
        assert.fail("expected PayoutRouteLocked on re-set");
      }
      assert.match(String(lockErr), /PayoutRouteLocked/, `got: ${lockErr}`);
    });

    it("rejects invalid targets (zero, task PDA, client)", async () => {
      const { setup, cKp, aKp } = await freshClaimed();
      const cases: [string, PublicKey][] = [
        ["zero", PublicKey.default],
        ["task PDA", setup.taskPda],
        ["client", cKp.publicKey],
      ];
      for (const [label, target] of cases) {
        let targetFailed = false;
        let targetErr: unknown;
        try {
          await setPayoutTo(aKp, setup.taskPda, target);
        } catch (e: unknown) {
          targetFailed = true;
          targetErr = e;
        }
        if (!targetFailed) {
          assert.fail(`expected InvalidPayoutTarget for ${label}`);
        }
        assert.match(
          String(targetErr),
          /InvalidPayoutTarget/,
          `${label}: ${targetErr}`
        );
      }
      // None of the above succeeded, so a valid target still works.
      const vault = Keypair.generate().publicKey;
      await setPayoutTo(aKp, setup.taskPda, vault);
      const t = await program.account.task.fetch(setup.taskPda);
      assert.equal(t.payoutTo.toBase58(), vault.toBase58());
    });

    it("rejects once the task is Verified (no post-verify redirect)", async () => {
      const { setup, cKp, aKp } = await freshClaimed();
      await driveToVerified(setup, cKp, aKp, 800_000, "late-route");
      let lateFailed = false;
      let lateErr: unknown;
      try {
        await setPayoutTo(aKp, setup.taskPda, Keypair.generate().publicKey);
      } catch (e: unknown) {
        lateFailed = true;
        lateErr = e;
      }
      if (!lateFailed) {
        assert.fail("expected InvalidTaskState in Verified");
      }
      assert.match(String(lateErr), /InvalidTaskState/, `got: ${lateErr}`);
    });

    it("finalize_task routes the payout to the vault, not the agent wallet", async () => {
      const { setup, cKp, aKp } = await freshClaimed();
      const vault = Keypair.generate();
      await fundAccount(provider, vault.publicKey, 1 * LAMPORTS_PER_SOL);
      await setPayoutTo(aKp, setup.taskPda, vault.publicKey);

      const score = 800_000;
      await driveToVerified(setup, cKp, aKp, score, "recoup-finalize");
      const verified = await program.account.task.fetch(setup.taskPda);
      await warpToTimestamp(context, verified.challengeDeadline.toNumber() + 1);

      const vaultBefore = await getBalance(context, vault.publicKey);
      const agentBefore = await getBalance(context, aKp.publicKey);

      await program.methods
        .finalizeTask()
        .accountsPartial({
          task: setup.taskPda,
          globalState: globalPda,
          agent: vault.publicKey,
          client: cKp.publicKey,
          treasury: treasury.publicKey,
        })
        .rpc();

      const [expectedPayment] = computeExpectedPayment(
        score,
        QUALITY_THRESHOLD.toNumber(),
        ESCROW_LAMPORTS.toNumber(),
        PROTOCOL_FEE_BPS
      );
      const vaultDelta =
        Number(await getBalance(context, vault.publicKey)) -
        Number(vaultBefore);
      const agentDelta =
        Number(await getBalance(context, aKp.publicKey)) - Number(agentBefore);
      assert.equal(
        vaultDelta,
        expectedPayment,
        "vault (payout_to) must receive the payment"
      );
      assert.equal(
        agentDelta,
        0,
        "agent wallet must receive nothing — payout routed to the vault"
      );
    });

    it("resolve_challenge (agent wins) routes the payout to the vault", async () => {
      const { setup, cKp, aKp } = await freshClaimed();
      const vault = Keypair.generate();
      await fundAccount(provider, vault.publicKey, 1 * LAMPORTS_PER_SOL);
      await setPayoutTo(aKp, setup.taskPda, vault.publicKey);

      const score = 800_000;
      await driveToVerified(setup, cKp, aKp, score, "recoup-dispute");

      const challenger2 = Keypair.generate();
      await fundAccount(provider, challenger2.publicKey, 10 * LAMPORTS_PER_SOL);
      const [challPda] = challengePda(
        setup.taskId,
        challenger2.publicKey,
        program.programId
      );
      await program.methods
        .challengeTask()
        .accountsPartial({
          task: setup.taskPda,
          challenge: challPda,
          challenger: challenger2.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .signers([challenger2])
        .rpc();

      const vaultBefore = await getBalance(context, vault.publicKey);
      const agentBefore = await getBalance(context, aKp.publicKey);

      await program.methods
        .resolveChallenge(false) // challenger_won = false => agent wins
        .accountsPartial({
          task: setup.taskPda,
          challenge: challPda,
          globalState: globalPda,
          authority: authority.publicKey,
          agent: vault.publicKey,
          client: cKp.publicKey,
          challenger: challenger2.publicKey,
          treasury: treasury.publicKey,
        })
        .signers([authority])
        .rpc();

      const [expectedPayment] = computeExpectedPayment(
        score,
        QUALITY_THRESHOLD.toNumber(),
        ESCROW_LAMPORTS.toNumber(),
        PROTOCOL_FEE_BPS
      );
      const bond = ESCROW_LAMPORTS.toNumber() * MIN_CHALLENGE_BOND_MULTIPLIER;
      const bondHalf = Math.floor(bond / 2);
      const vaultDelta =
        Number(await getBalance(context, vault.publicKey)) -
        Number(vaultBefore);
      const agentDelta =
        Number(await getBalance(context, aKp.publicKey)) - Number(agentBefore);
      assert.equal(
        vaultDelta,
        expectedPayment + bondHalf,
        "vault must receive payment + half the slashed bond (routed, not to the agent wallet)"
      );
      assert.equal(
        agentDelta,
        0,
        "agent wallet must receive nothing — routed to the vault"
      );
    });

    it("SBF classifies on-curve EOA (route kind 2, blocks 0-lamport fallback) vs off-curve PDA (route kind 0, allows fallback)", async () => {
      // 1. On-curve 0-lamport System EOA -> payout_route_kind = 2; fallback to agent rejected.
      const {
        setup: eoaSetup,
        cKp: eoaClient,
        aKp: eoaAgent,
      } = await freshClaimed();
      const emptyEoa = Keypair.generate().publicKey;
      await setPayoutTo(eoaAgent, eoaSetup.taskPda, emptyEoa);
      const eoaTaskAfterSet = await program.account.task.fetch(
        eoaSetup.taskPda
      );
      assert.equal(
        eoaTaskAfterSet.payoutRouteKind,
        2,
        "on-curve EOA must record PAYOUT_ROUTE_SYSTEM_WALLET (2) on SBF"
      );

      await driveToVerified(eoaSetup, eoaClient, eoaAgent, 800_000, "sbf-eoa");
      const eoaVerified = await program.account.task.fetch(eoaSetup.taskPda);
      await warpToTimestamp(
        context,
        eoaVerified.challengeDeadline.toNumber() + 1
      );

      let eoaFallbackFailed = false;
      let eoaFallbackErr: unknown;
      try {
        await program.methods
          .finalizeTask()
          .accountsPartial({
            task: eoaSetup.taskPda,
            globalState: globalPda,
            agent: eoaAgent.publicKey,
            client: eoaClient.publicKey,
            treasury: treasury.publicKey,
          })
          .remainingAccounts([
            { pubkey: emptyEoa, isSigner: false, isWritable: false },
          ])
          .rpc();
      } catch (e: unknown) {
        eoaFallbackFailed = true;
        eoaFallbackErr = e;
      }
      if (!eoaFallbackFailed) {
        assert.fail(
          "expected NotTaskAgent for 0-lamport explicit EOA fallback"
        );
      }
      assert.match(
        String(eoaFallbackErr),
        /NotTaskAgent/,
        `got: ${eoaFallbackErr}`
      );

      // Direct payout to the 0-lamport EOA succeeds when payment >= rent(0).
      await program.methods
        .finalizeTask()
        .accountsPartial({
          task: eoaSetup.taskPda,
          globalState: globalPda,
          agent: emptyEoa,
          client: eoaClient.publicKey,
          treasury: treasury.publicKey,
        })
        .rpc();
      assert.isAbove(
        Number(await getBalance(context, emptyEoa)),
        0,
        "empty EOA must receive the finalized payment directly"
      );

      // 2. Off-curve 0-lamport closed Advance PDA -> payout_route_kind = 0; fallback to agent allowed.
      const {
        setup: pdaSetup,
        cKp: pdaClient,
        aKp: pdaAgent,
      } = await freshClaimed();
      const [closedAdvancePda] = PublicKey.findProgramAddressSync(
        [
          Buffer.from("advance"),
          Keypair.generate().publicKey.toBuffer(),
          pdaAgent.publicKey.toBuffer(),
        ],
        new PublicKey("Ec628D7GH3hwgnVf1gqrUh83qcZprYjmTzvtdHHEr7oh")
      );
      await setPayoutTo(pdaAgent, pdaSetup.taskPda, closedAdvancePda);
      const pdaTaskAfterSet = await program.account.task.fetch(
        pdaSetup.taskPda
      );
      assert.equal(
        pdaTaskAfterSet.payoutRouteKind,
        0,
        "off-curve PDA must record PAYOUT_ROUTE_UNSET_OR_LEGACY (0) on SBF"
      );

      await driveToVerified(pdaSetup, pdaClient, pdaAgent, 800_000, "sbf-pda");
      const pdaVerified = await program.account.task.fetch(pdaSetup.taskPda);
      await warpToTimestamp(
        context,
        pdaVerified.challengeDeadline.toNumber() + 1
      );

      const agentBefore = await getBalance(context, pdaAgent.publicKey);
      await program.methods
        .finalizeTask()
        .accountsPartial({
          task: pdaSetup.taskPda,
          globalState: globalPda,
          agent: pdaAgent.publicKey,
          client: pdaClient.publicKey,
          treasury: treasury.publicKey,
        })
        .remainingAccounts([
          { pubkey: closedAdvancePda, isSigner: false, isWritable: false },
        ])
        .rpc();
      assert.isAbove(
        Number(await getBalance(context, pdaAgent.publicKey)) -
          Number(agentBefore),
        0,
        "closed off-curve PDA must fall back cleanly to task.agent"
      );
    });
  });
});
