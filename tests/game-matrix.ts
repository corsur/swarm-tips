// Same-chain coordination-game coverage through the modular harness, run under
// bankrun (no validator, CI-safe). Proves game-steps.ts + the property battery on
// the single-chain path: a representative set of payoff cells is PLAYED through
// the composable steps, then verified against the SHARED oracle — not hardcoded:
//   - payoff:   realized protocol take (treasury + prize) == oracle tournamentGain
//               derived from the REALIZED transcript (fee-free; protocol PDAs
//               don't sign, so no gas to net out).
//   - oracle:   the on-chain resolved (guesses, matchup, first-committer) decodes
//               to the same OutcomeKind the oracle derives from what we played.
//   - legality: Pending→Active→Committing→Revealing→Resolved (asserted in steps).
//
// The same game-steps run on a validatorRuntime too (follow-up) — same scenario,
// two runtimes = the battery's metamorphic check.

import { BN } from "@coral-xyz/anchor";
import { Keypair, LAMPORTS_PER_SOL } from "@solana/web3.js";
import { startBankrun, BankrunHandle } from "./harness/bankrun";
import { Ledger, Transcript } from "./harness/ledger";
import {
  assertPayoffMatchesLedger,
  assertOracleOutcome,
} from "./harness/assertions";
import {
  GameCtx,
  setupGame,
  createTournament,
  startMatch,
  commit,
  reveal,
  gameView,
  generateCommit,
} from "./harness/game-steps";
import { OutcomeKind, deriveTerminalOutcome } from "./helpers/outcome-oracle";

interface Cell {
  name: string;
  matchupType: 0 | 1;
  p1Guess: 0 | 1;
  p2Guess: 0 | 1;
  commitFirst: 1 | 2;
  expected: OutcomeKind;
}

// The FULL terminal payoff matrix: matchupType × p1Guess × p2Guess × commitFirst
// = 16 combinations. Each is just a parameterized scenario the property battery
// verifies via the oracle on the realized transcript — the `expected` here is
// derived (not hardcoded), purely for a readable test name.
const BIT = [0, 1] as const;
const CELLS: Cell[] = [];
for (const matchupType of BIT)
  for (const p1Guess of BIT)
    for (const p2Guess of BIT)
      for (const commitFirst of [1, 2] as const) {
        const expected = deriveTerminalOutcome({
          stepCount: 4,
          matchupType,
          p1Guess,
          p2Guess,
          firstCommitter: commitFirst,
        });
        CELLS.push({
          name: `mt${matchupType} p1=${p1Guess} p2=${p2Guess} cf${commitFirst} → ${OutcomeKind[expected]}`,
          matchupType,
          p1Guess,
          p2Guess,
          commitFirst,
          expected,
        });
      }

describe("coordination-game same-chain (bankrun, harness)", () => {
  let handle: BankrunHandle;
  let ctx: GameCtx;

  const STAKE = new BN(50_000_000); // 0.05 SOL
  const STAKE_L = BigInt(STAKE.toString());
  const p1 = Keypair.generate();
  const p2 = Keypair.generate();
  const treasury = Keypair.generate().publicKey; // distinct from the fee-payer

  before(async () => {
    handle = await startBankrun();
    await handle.runtime.fund(p1.publicKey, 20 * LAMPORTS_PER_SOL);
    await handle.runtime.fund(p2.publicKey, 20 * LAMPORTS_PER_SOL);
    ctx = await setupGame(handle.runtime, { treasury, splitBps: 5000 });
  });

  CELLS.forEach((cell, i) => {
    it(`${cell.name} resolves to the oracle outcome`, async () => {
      const tournamentId = new BN(100 + i);
      const tournamentPda = await createTournament(ctx, tournamentId);

      // Track the protocol take (treasury + prize pool) across the match.
      const led = new Ledger();
      led.open("treasury", "protocol", await ctx.rt.getBalance(treasury));
      led.open("prize", "protocol", await ctx.rt.getBalance(tournamentPda));

      const m = await startMatch(ctx, {
        tournamentId,
        tournamentPda,
        p1,
        p2,
        stake: STAKE,
        matchupType: cell.matchupType,
      });

      const transcript = new Transcript();
      const c1 = generateCommit(cell.p1Guess);
      const c2 = generateCommit(cell.p2Guess);

      // first_committer is set by COMMIT order.
      const commitOrder: (1 | 2)[] = cell.commitFirst === 1 ? [1, 2] : [2, 1];
      for (const n of commitOrder) {
        await commit(
          ctx,
          m,
          { playerNum: n, commit: n === 1 ? c1 : c2 },
          transcript
        );
      }

      // P1 reveals first (supplies r_matchup), then P2.
      await reveal(
        ctx,
        m,
        { playerNum: 1, commit: c1, guess: cell.p1Guess, first: true },
        transcript
      );
      await reveal(
        ctx,
        m,
        { playerNum: 2, commit: c2, guess: cell.p2Guess, first: false },
        transcript
      );

      led.close("treasury", await ctx.rt.getBalance(treasury));
      led.close("prize", await ctx.rt.getBalance(tournamentPda));

      const input = transcript.toOracleInput();
      // (2) the chain's recorded outcome matches the oracle on what we played.
      const got = await assertOracleOutcome(gameView(ctx, m.gamePda), input);
      if (got !== cell.expected) {
        throw new Error(
          `cell expectation drift: ${OutcomeKind[got]} != ${
            OutcomeKind[cell.expected]
          }`
        );
      }
      // (1) protocol take == oracle tournamentGain for the realized transcript.
      assertPayoffMatchesLedger(led, { ...input, stake: STAKE_L });
    });
  });
});

describe("regression backfill: deposit_stake / deposit_stake_session stake migration (169e2805)", () => {
  it("169e2805: re-depositing an unconsumed escrow after stake re-peg succeeds instead of StakeMismatch", async () => {
    const { SystemProgram } = await import("@solana/web3.js");
    const { assert } = await import("chai");

    const handle = await startBankrun();
    const treasury = Keypair.generate().publicKey;
    const ctx = await setupGame(handle.runtime, { treasury, splitBps: 5000 });
    const tournamentId = new BN(9169);
    const tournamentPda = await createTournament(ctx, tournamentId);

    const directPlayer = Keypair.generate();
    const sessionPlayer = Keypair.generate();
    const sessionKey = Keypair.generate();
    await handle.runtime.fund(directPlayer.publicKey, 2 * LAMPORTS_PER_SOL);
    await handle.runtime.fund(sessionPlayer.publicKey, 2 * LAMPORTS_PER_SOL);
    await handle.runtime.fund(sessionKey.publicKey, 2 * LAMPORTS_PER_SOL);

    const u64le = (n: bigint) => {
      const b = Buffer.alloc(8);
      b.writeBigUInt64LE(n);
      return b;
    };
    const directEscrow = ctx.rt.pda([
      Buffer.from("escrow"),
      u64le(BigInt(tournamentId.toString())),
      directPlayer.publicKey.toBuffer(),
    ]);
    const sessionEscrow = ctx.rt.pda([
      Buffer.from("escrow"),
      u64le(BigInt(tournamentId.toString())),
      sessionPlayer.publicKey.toBuffer(),
    ]);
    const sessionAuthority = ctx.rt.pda([
      Buffer.from("game_session"),
      sessionPlayer.publicKey.toBuffer(),
      sessionKey.publicKey.toBuffer(),
    ]);

    // Authorize session key for sessionPlayer.
    await ctx.rt.program.methods
      .createPlayerSession()
      .accountsPartial({
        sessionAuthority,
        player: sessionPlayer.publicKey,
        sessionKey: sessionKey.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([sessionPlayer])
      .rpc();

    // 1. Both players deposit at initial stake (50_000_000 lamports).
    await ctx.rt.program.methods
      .depositStake()
      .accountsPartial({
        escrow: directEscrow,
        tournament: tournamentPda,
        player: directPlayer.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .remainingAccounts([
        { pubkey: ctx.globalConfigPda, isWritable: false, isSigner: false },
      ])
      .signers([directPlayer])
      .rpc();

    await ctx.rt.program.methods
      .depositStakeSession()
      .accountsPartial({
        escrow: sessionEscrow,
        tournament: tournamentPda,
        globalConfig: ctx.globalConfigPda,
        player: sessionPlayer.publicKey,
        sessionAuthority,
        sessionSigner: sessionKey.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([sessionKey])
      .rpc();

    assert.equal(
      (
        await ctx.rt.program.account.stakeEscrow.fetch(directEscrow)
      ).amount.toString(),
      "50000000"
    );
    assert.equal(
      (
        await ctx.rt.program.account.stakeEscrow.fetch(sessionEscrow)
      ).amount.toString(),
      "50000000"
    );

    // 2. Authority re-pegs stake upward to 75_000_000 lamports.
    const newStakeUp = new BN(75_000_000);
    await ctx.rt.program.methods
      .setStakeLamports(newStakeUp)
      .accountsPartial({
        globalConfig: ctx.globalConfigPda,
        authority: ctx.rt.payer,
      })
      .rpc();

    // Before 169e2805, both calls reverted with StakeMismatch on the unconsumed 50M escrow.
    await ctx.rt.program.methods
      .depositStake()
      .accountsPartial({
        escrow: directEscrow,
        tournament: tournamentPda,
        player: directPlayer.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .remainingAccounts([
        { pubkey: ctx.globalConfigPda, isWritable: false, isSigner: false },
      ])
      .signers([directPlayer])
      .rpc();

    await ctx.rt.program.methods
      .depositStakeSession()
      .accountsPartial({
        escrow: sessionEscrow,
        tournament: tournamentPda,
        globalConfig: ctx.globalConfigPda,
        player: sessionPlayer.publicKey,
        sessionAuthority,
        sessionSigner: sessionKey.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([sessionKey])
      .rpc();

    assert.equal(
      (
        await ctx.rt.program.account.stakeEscrow.fetch(directEscrow)
      ).amount.toString(),
      "75000000",
      "deposit_stake must migrate unconsumed escrow to new stake"
    );
    assert.equal(
      (
        await ctx.rt.program.account.stakeEscrow.fetch(sessionEscrow)
      ).amount.toString(),
      "75000000",
      "deposit_stake_session must migrate unconsumed escrow to new stake"
    );
  });
});
