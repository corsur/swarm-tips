// Cross-chain CONTESTED-path coverage for the coordination game's Solana leg,
// run in-process under bankrun (no validator, no network, CI-safe — free).
//
// Migrated onto the modular harness (tests/harness/*). The on-chain coverage is
// unchanged — open_xclaim, supersede_xclaim, settle_xclaim, the equal-step reject
// — but the assertions now go through the shared PROPERTY BATTERY rather than
// hardcoded expectations:
//   - conservation:   whole-system lamports balance across the cross-chain settle
//                     (the pool FRONTS the tranche; value still nets to zero).
//   - oracle:         the chain's derived outcome == the TS oracle on the REALIZED
//                     checkpoint (cross-impl agreement: Rust derive vs outcome-oracle).
//   - legality:       Funded→Locked→Claiming→ClaimSettled transitions are legal;
//                     pre-window settle + equal-step supersede revert.
//   - monotonic:      supersede strictly increases best_step_count (inside the step).
//
//   lock_xtranche ─► open_xclaim(step-1 cp) ─► [warp past window] ─► settle_xclaim
//                                        └─► supersede_xclaim(step-4 cp) ─► settle
//
import { BN } from "@coral-xyz/anchor";
import { Keypair, LAMPORTS_PER_SOL, SystemProgram } from "@solana/web3.js";
import { assert } from "chai";
import { createHash } from "crypto";
import {
  Checkpoint,
  OutcomeCert,
  checkpointDigest,
  outcomeDigest,
  newSessionSigner,
  keccak256,
  matchLiveDigest,
  signDigest,
  toArray,
  TERMINAL_STEP_COUNT,
} from "./helpers/xchain-cert";
import { startBankrun, BankrunHandle } from "./harness/bankrun";
import { Ledger } from "./harness/ledger";
import { assertConservation, assertOracleOutcome } from "./harness/assertions";
import {
  SessionBundle,
  XchainCtx,
  LockedMatch,
  setupXchain,
  lockMatch,
  openXclaim,
  supersedeXclaim,
  settleXclaim,
  refundXmatchTimeout,
  refundTimeoutOpensAt,
  toCheckpointArg,
  xmatchView,
  readXmatch,
  checkpointOracleInput,
} from "./harness/xchain-steps";

const enc = (s: string): Uint8Array => new TextEncoder().encode(s);
function sha256(bytes: Uint8Array): Uint8Array {
  return Uint8Array.from(
    createHash("sha256").update(Buffer.from(bytes)).digest()
  );
}

describe("coordination-game cross-chain contested (bankrun, harness)", () => {
  let handle: BankrunHandle;
  let ctx: XchainCtx;

  const TOURNAMENT_ID = new BN(7777);
  const STAKE = new BN(0.02 * LAMPORTS_PER_SOL);
  const TRANCHE = new BN(0.02 * LAMPORTS_PER_SOL);
  const CLAIM_WINDOW = 3600;
  const WIN_PAYOUT = BigInt(STAKE.add(TRANCHE).toString()); // local P1 win

  const player = Keypair.generate();
  const cranker = Keypair.generate(); // distinct, untracked gas-payer for settle
  const treasury = Keypair.generate().publicKey; // distinct from the fee-payer
  const bundle: SessionBundle = {
    operator: newSessionSigner(0x1111),
    local: newSessionSigner(0x2222),
    counter: newSessionSigner(0x3333),
  };

  before(async () => {
    handle = await startBankrun();
    await handle.runtime.fund(player.publicKey, 2 * LAMPORTS_PER_SOL);
    await handle.runtime.fund(cranker.publicKey, 1 * LAMPORTS_PER_SOL);
    ctx = await setupXchain(handle.runtime, {
      bundle,
      tournamentId: TOURNAMENT_ID,
      stake: STAKE,
      tranche: TRANCHE,
      claimWindow: CLAIM_WINDOW,
      treasury,
    });
  });

  // Snapshot every value-bearing account around settle so the battery can assert
  // whole-system conservation. Gas is paid by the untracked `cranker`.
  async function ledgerAround(m: LockedMatch): Promise<{
    open: () => Promise<Ledger>;
    close: (l: Ledger) => Promise<void>;
  }> {
    const rt = ctx.rt;
    const config = await rt.program.account.globalConfig.fetch(
      ctx.globalConfigPda
    );
    const accts: [string, "player" | "protocol", () => Promise<bigint>][] = [
      ["player", "player", () => rt.getBalance(player.publicKey)],
      ["xmatch", "protocol", () => rt.getBalance(m.xmatchPda)],
      ["pool", "protocol", () => rt.getBalance(ctx.poolPda)],
      ["treasury", "protocol", () => rt.getBalance(config.treasury)],
      ["tournament", "protocol", () => rt.getBalance(ctx.tournamentPda)],
    ];
    return {
      open: async () => {
        const l = new Ledger();
        for (const [name, kind, read] of accts)
          l.open(name, kind, await read());
        return l;
      },
      close: async (l: Ledger) => {
        for (const [name, , read] of accts) l.close(name, await read());
      },
    };
  }

  function step1Checkpoint(m: LockedMatch): Checkpoint {
    return {
      matchLiveDigest: m.liveDigest,
      stepCount: 1,
      p1Commit: keccak256(enc("p1c")),
      p2Commit: new Uint8Array(32),
      p1Guess: 255,
      p2Guess: 255,
      firstCommitter: 1, // only P1 committed → TimeoutP1Wins
      matchupType: 255,
      transcriptHash: keccak256(enc("t1")),
      rMatchup: new Uint8Array(32),
    };
  }

  it("open_xclaim (step-1) → settle: committer wins after the claim window", async () => {
    const m = await lockMatch(ctx, {
      seed: "contested-open-settle",
      matchupCommitment: keccak256(enc("commit-1")),
      player,
    });
    const cp = step1Checkpoint(m);
    await openXclaim(ctx, m, cp);

    const view = xmatchView(ctx, m.xmatchPda);
    assert.equal((await readXmatch(ctx, m.xmatchPda)).statusLabel, "Claiming");
    // battery (2): on-chain derived outcome == TS oracle on the realized checkpoint.
    await assertOracleOutcome(view, checkpointOracleInput(cp));

    // settle before the window must revert (state-machine guard).
    let settleEarlyErr: unknown;
    try {
      await settleXclaim(ctx, m);
    } catch (e) {
      settleEarlyErr = e;
    }
    assert.isDefined(settleEarlyErr, "settle before window-end must revert");
    assert.match(String(settleEarlyErr), /XDeadlineNotReached/);

    await ctx.rt.warpTo(m.windowEnd + 1);
    const led = await ledgerAround(m);
    const l = await led.open();
    await settleXclaim(ctx, m, { cranker });
    await led.close(l);

    assertConservation(l); // battery (1)
    assert.equal(
      l.delta("player").toString(),
      WIN_PAYOUT.toString(),
      "win payout"
    );
    assert.equal(
      (await readXmatch(ctx, m.xmatchPda)).statusLabel,
      "ClaimSettled"
    );
    const profile = await ctx.rt.program.account.playerProfile.fetch(
      m.playerProfilePda
    );
    assert.equal(profile.wins.toString(), "1");
  });

  it("supersede_xclaim: a higher-step terminal checkpoint overrides the claim", async () => {
    // Terminal hetero transcript: P1 correct / P2 wrong → HeteroP1Wins. r_matchup
    // must hash to the cert's matchup_commitment and its low bit == matchup_type.
    const rMatchup = new Uint8Array(32);
    rMatchup[31] = 1; // matchup_type = 1 (different teams)
    const m = await lockMatch(ctx, {
      seed: "contested-supersede",
      matchupCommitment: sha256(rMatchup),
      player,
    });

    const openCp = step1Checkpoint(m);
    await openXclaim(ctx, m, openCp);

    // Equal-step supersede must revert — only strictly-higher steps override.
    let equalErr: unknown;
    try {
      await supersedeXclaim(ctx, m, openCp);
    } catch (e) {
      equalErr = e;
    }
    assert.isDefined(equalErr, "equal-step supersede must revert");
    assert.match(String(equalErr), /XBadOutcome|XInvalidStatus/);

    const termCp: Checkpoint = {
      matchLiveDigest: m.liveDigest,
      stepCount: 4,
      p1Commit: keccak256(enc("p1c")),
      p2Commit: keccak256(enc("p2c")),
      p1Guess: 1, // correct (== matchup_type)
      p2Guess: 0, // wrong
      firstCommitter: 1,
      matchupType: 1,
      transcriptHash: keccak256(enc("t4")),
      rMatchup,
    };
    await supersedeXclaim(ctx, m, termCp); // asserts strict step increase 1→4

    const view = xmatchView(ctx, m.xmatchPda);
    assert.equal((await readXmatch(ctx, m.xmatchPda)).bestStepCount, 4);
    await assertOracleOutcome(view, checkpointOracleInput(termCp)); // HeteroP1Wins

    await ctx.rt.warpTo(m.windowEnd + 1);
    const led = await ledgerAround(m);
    const l = await led.open();
    await settleXclaim(ctx, m, { cranker });
    await led.close(l);

    assertConservation(l); // battery (1)
    assert.equal(
      l.delta("player").toString(),
      WIN_PAYOUT.toString(),
      "win payout"
    );
    assert.equal(
      (await readXmatch(ctx, m.xmatchPda)).statusLabel,
      "ClaimSettled"
    );
  });

  // ── Audit fix (live on mainnet since 2026-10-12, slot 455917471) ──────────

  it("refund_xmatch_timeout: rejected once a claim is open (Claiming must settle via settle_xclaim)", async () => {
    const m = await lockMatch(ctx, {
      seed: "audit-claiming-no-timeout-refund",
      matchupCommitment: keccak256(enc("commit-audit-1")),
      player,
    });
    const cp = step1Checkpoint(m);
    await openXclaim(ctx, m, cp);
    assert.equal((await readXmatch(ctx, m.xmatchPda)).statusLabel, "Claiming");

    // Even after the timeout-refund window opens, Claiming is not refundable.
    await ctx.rt.warpTo((await refundTimeoutOpensAt(ctx, m)) + 1);
    let err: unknown;
    try {
      await refundXmatchTimeout(ctx, m);
    } catch (e) {
      err = e;
    }
    assert.isDefined(err, "timeout refund of a Claiming match must revert");
    assert.match(String(err), /XInvalidStatus/);
    assert.equal((await readXmatch(ctx, m.xmatchPda)).statusLabel, "Claiming");

    // The funds are still recoverable: settle_xclaim is permissionless.
    const led = await ledgerAround(m);
    const l = await led.open();
    await settleXclaim(ctx, m, { cranker });
    await led.close(l);
    assertConservation(l);
    assert.equal(
      l.delta("player").toString(),
      WIN_PAYOUT.toString(),
      "settle pays the proven outcome"
    );
    assert.equal(
      (await readXmatch(ctx, m.xmatchPda)).statusLabel,
      "ClaimSettled"
    );
  });

  it("refund_xmatch_timeout: a Locked (never-claimed) match refunds the stake after the window", async () => {
    const m = await lockMatch(ctx, {
      seed: "audit-locked-timeout-refund",
      matchupCommitment: keccak256(enc("commit-audit-2")),
      player,
    });
    const opensAt = await refundTimeoutOpensAt(ctx, m);

    // Before the window: rejected.
    let earlyErr: unknown;
    try {
      await refundXmatchTimeout(ctx, m);
    } catch (e) {
      earlyErr = e;
    }
    assert.isDefined(earlyErr, "timeout refund before the window must revert");
    assert.match(String(earlyErr), /XDeadlineNotReached/);

    await ctx.rt.warpTo(opensAt + 1);
    const led = await ledgerAround(m);
    const l = await led.open();
    await refundXmatchTimeout(ctx, m, { attempt: 1 });
    await led.close(l);
    assertConservation(l);
    assert.equal(
      l.delta("player").toString(),
      STAKE.toString(),
      "flat stake refund"
    );
    assert.equal(
      (await readXmatch(ctx, m.xmatchPda)).statusLabel,
      "RefundedTimeout"
    );
  });

  it("homogeneous both-correct: KeepStake still counts as a win on the player profile", async () => {
    const rMatchup = new Uint8Array(32); // low bit 0 → matchup_type 0 (same team)
    const m = await lockMatch(ctx, {
      seed: "audit-homog-both-correct",
      matchupCommitment: sha256(rMatchup),
      player,
    });
    const winsBefore = BigInt(
      (
        await ctx.rt.program.account.playerProfile.fetch(m.playerProfilePda)
      ).wins.toString()
    );
    const cp: Checkpoint = {
      matchLiveDigest: m.liveDigest,
      stepCount: 4,
      p1Commit: keccak256(enc("p1c-h")),
      p2Commit: keccak256(enc("p2c-h")),
      p1Guess: 0, // correct
      p2Guess: 0, // correct
      firstCommitter: 1,
      matchupType: 0,
      transcriptHash: keccak256(enc("t4-h")),
      rMatchup,
    };
    await openXclaim(ctx, m, cp);
    await assertOracleOutcome(
      xmatchView(ctx, m.xmatchPda),
      checkpointOracleInput(cp)
    );

    await ctx.rt.warpTo(m.windowEnd + 1);
    const led = await ledgerAround(m);
    const l = await led.open();
    await settleXclaim(ctx, m, { cranker });
    await led.close(l);
    assertConservation(l);
    assert.equal(
      l.delta("player").toString(),
      STAKE.toString(),
      "KeepStake returns exactly the stake"
    );
    const winsAfter = BigInt(
      (
        await ctx.rt.program.account.playerProfile.fetch(m.playerProfilePda)
      ).wins.toString()
    );
    assert.equal(
      (winsAfter - winsBefore).toString(),
      "1",
      "both-correct counts as a win"
    );
  });

  it("NEW-CRIT-01: open_xclaim rejects a forged MatchLiveCert with modified claimWindowSecs", async () => {
    const m = await lockMatch(ctx, {
      seed: "audit-forged-cert-claim-window",
      matchupCommitment: keccak256(enc("commit-audit-forged")),
      player,
    });
    const forgedCert = { ...m.cert, claimWindowSecs: 1 };
    const forgedDigest = matchLiveDigest(forgedCert);
    const forgedSigs = [
      signDigest(ctx.bundle.local, forgedDigest),
      signDigest(ctx.bundle.counter, forgedDigest),
      signDigest(ctx.bundle.operator, forgedDigest),
    ];
    const forgedM: LockedMatch = {
      ...m,
      cert: forgedCert,
      liveDigest: forgedDigest,
      liveSigs: forgedSigs,
    };
    const cp: Checkpoint = {
      ...step1Checkpoint(m),
      matchLiveDigest: forgedDigest,
    };
    let err: unknown;
    try {
      await openXclaim(ctx, forgedM, cp);
    } catch (e) {
      err = e;
    }
    assert.isDefined(
      err,
      "forged MatchLiveCert must be rejected by open_xclaim"
    );
    assert.match(String(err), /XCertMismatch/);
    assert.equal((await readXmatch(ctx, m.xmatchPda)).statusLabel, "Locked");
  });

  it("CRIT-10: rejects legacy v=0/1 signatures and slashes local equivocator immediately via prove_local_equivocation", async () => {
    const m = await lockMatch(ctx, {
      seed: "audit-local-equivocation",
      matchupCommitment: keccak256(enc("commit-local-equivocation")),
      player,
    });
    const cpA = step1Checkpoint(m);
    const cpB: Checkpoint = {
      ...cpA,
      p1Commit: sha256(enc("conflicting-p1-commit")),
    };
    const sigA = signDigest(ctx.bundle.local, checkpointDigest(cpA));
    const sigB = signDigest(ctx.bundle.local, checkpointDigest(cpB));

    // Legacy v = 0 / 1 recovery IDs must be rejected (canonical v = 27 / 28 only).
    const rawRecidSigA = [...sigA];
    rawRecidSigA[64] -= 27;
    let rawErr: unknown;
    try {
      await ctx.rt.program.methods
        .proveLocalEquivocation(
          toArray(m.cert.matchId),
          toCheckpointArg(cpA),
          toCheckpointArg(cpB),
          rawRecidSigA,
          sigB
        )
        .accountsPartial({ xmatch: m.xmatchPda })
        .rpc();
    } catch (e) {
      rawErr = e;
    }
    assert.isDefined(rawErr, "raw v=0/1 signature must be rejected");
    assert.match(String(rawErr), /InvalidGameState/);

    // Canonical v=27/28 equivocation proof succeeds and unlocks immediate settle_xclaim BEFORE windowEnd!
    await ctx.rt.program.methods
      .proveLocalEquivocation(
        toArray(m.cert.matchId),
        toCheckpointArg(cpA),
        toCheckpointArg(cpB),
        sigA,
        sigB
      )
      .accountsPartial({ xmatch: m.xmatchPda })
      .rpc();

    const stateAfterProof = await ctx.rt.program.account.xChainMatch.fetch(
      m.xmatchPda
    );
    assert.isTrue(stateAfterProof.localEquivocated);
    assert.equal(stateAfterProof.bestStepCount, 255);

    // Settle immediately (without warping past m.windowEnd) and verify conservation + player stake forfeiture!
    const led = await ledgerAround(m);
    const l = await led.open();
    await settleXclaim(ctx, m, { cranker });
    await led.close(l);
    assertConservation(l);
    assert.equal(
      l.delta("player").toString(),
      "0",
      "equivocating local player forfeits entire stake"
    );
  });

  it("clock-skew late mirror: rejects WinAll past step-1 deadline, accepts LoseAll mirror, and caps WinAll supersede to KeepStake", async () => {
    // 1) LoseAll late mirror past step-1 deadline (`D + 2*W`) succeeds and reimburses 100% stake to pool.
    const mLose = await lockMatch(ctx, {
      seed: "clock-skew-late-mirror-lose",
      matchupCommitment: keccak256(enc("commit-late-mirror-1")),
      player,
    });
    const step1EndLose = Number(mLose.cert.matchDeadline) + 2 * CLAIM_WINDOW;
    await ctx.rt.warpTo(step1EndLose + 5);

    // Local is P1: step1Checkpoint has firstCommitter=1 => TimeoutP1Wins (WinAll) => MUST revert!
    let winErr: unknown;
    try {
      await openXclaim(ctx, mLose, step1Checkpoint(mLose));
    } catch (e) {
      winErr = e;
    }
    assert.isDefined(
      winErr,
      "WinAll open_xclaim past step-1 deadline must revert"
    );
    assert.match(String(winErr), /XDeadlinePassed/);

    // Local LoseAll (firstCommitter=2 => TimeoutP2Wins) succeeds in the late mirror window!
    const cpLose: Checkpoint = {
      ...step1Checkpoint(mLose),
      p1Commit: new Uint8Array(32),
      p2Commit: keccak256(enc("p2c")),
      firstCommitter: 2,
    };
    await openXclaim(ctx, mLose, cpLose);
    const afterOpen = await ctx.rt.program.account.xChainMatch.fetch(
      mLose.xmatchPda
    );
    assert.equal(
      (afterOpen.playerIsP1 & 0x04) !== 0,
      true,
      "late-mirror bit set"
    );
    assert.equal(
      (await readXmatch(ctx, mLose.xmatchPda)).statusLabel,
      "Claiming"
    );

    await ctx.rt.warpTo(Number(afterOpen.claimWindowEnd) + 1);
    const ledLose = await ledgerAround(mLose);
    const lLose = await ledLose.open();
    await settleXclaim(ctx, mLose, { cranker });
    await ledLose.close(lLose);
    assertConservation(lLose);
    assert.equal(
      lLose.delta("player").toString(),
      "0",
      "late-mirrored loser forfeits stake to pool"
    );

    // 2) ISA-CHAIN-1: Superseding a late-mirrored LoseAll with a higher-step WinAll
    //    (a) INSIDE step-3's normal fixed global deadline (`<= D + 4*W`) clears lateMirrorClaim
    //        and preserves the honest winner's full WinAll payout (stake + tranche);
    //    (b) PAST step-3's normal deadline (`D + 4*W + 1`, Branch C rebuttal) caps WinAll
    //        to KeepStake (HomogBothCorrect, 0 float drawn).
    const mInWindow = await lockMatch(ctx, {
      seed: "clock-skew-late-mirror-in-window",
      matchupCommitment: keccak256(enc("commit-late-mirror-in-window")),
      player,
    });
    const step1EndInWin = Number(mInWindow.cert.matchDeadline) + 2 * CLAIM_WINDOW;
    await ctx.rt.warpTo(step1EndInWin + 10);
    const cpLoseInWin: Checkpoint = {
      ...step1Checkpoint(mInWindow),
      p1Commit: new Uint8Array(32),
      p2Commit: keccak256(enc("p2c-inwin")),
      firstCommitter: 2,
    };
    await openXclaim(ctx, mInWindow, cpLoseInWin);

    const cpWinInWin: Checkpoint = {
      ...step1Checkpoint(mInWindow),
      stepCount: 3,
      p1Commit: keccak256(enc("p1c-inwin")),
      p2Commit: keccak256(enc("p2c-inwin")),
      p1Guess: 1,
      p2Guess: 255,
      firstCommitter: 1, // TimeoutP1Wins (6) — inside stepEnd(3) -> uncapped WinAll
    };
    await supersedeXclaim(ctx, mInWindow, cpWinInWin);
    const afterInWin = await ctx.rt.program.account.xChainMatch.fetch(
      mInWindow.xmatchPda
    );
    assert.equal(
      afterInWin.bestOutcomeKind,
      6,
      "ISA-CHAIN-1: in-window WinAll supersede must not be stripped by earlier late-mirror LoseAll"
    );
    assert.equal(
      afterInWin.playerIsP1 & 0x04,
      0,
      "ISA-CHAIN-1: in-window supersede must clear LATE_MIRROR_CLAIM_FLAG"
    );

    const mCap = await lockMatch(ctx, {
      seed: "clock-skew-late-mirror-cap",
      matchupCommitment: keccak256(enc("commit-late-mirror-2")),
      player,
    });
    const step1EndCap = Number(mCap.cert.matchDeadline) + 2 * CLAIM_WINDOW;
    const step3EndCap = Number(mCap.cert.matchDeadline) + 4 * CLAIM_WINDOW;
    await ctx.rt.warpTo(step1EndCap + 10);
    const cpCapLose: Checkpoint = {
      ...step1Checkpoint(mCap),
      p1Commit: new Uint8Array(32),
      p2Commit: keccak256(enc("p2c-cap")),
      firstCommitter: 2,
    };
    await openXclaim(ctx, mCap, cpCapLose);

    // Warp strictly PAST step-3's normal deadline (`D + 4*W + 1`, Branch C rebuttal).
    await ctx.rt.warpTo(step3EndCap + 1);
    const cpHigherWin: Checkpoint = {
      ...step1Checkpoint(mCap),
      stepCount: 3,
      p1Commit: keccak256(enc("p1c-cap")),
      p2Commit: keccak256(enc("p2c-cap")),
      p1Guess: 1,
      p2Guess: 255,
      firstCommitter: 1, // TimeoutP1Wins (WinAll for P1) -> Branch C caps to HomogBothCorrect (0)
    };
    await supersedeXclaim(ctx, mCap, cpHigherWin);
    const afterCap = await ctx.rt.program.account.xChainMatch.fetch(
      mCap.xmatchPda
    );
    assert.equal(
      afterCap.bestOutcomeKind,
      0,
      "Branch C late WinAll rebuttal on late mirror must cap to HomogBothCorrect (KeepStake)"
    );

    await ctx.rt.warpTo(Number(afterCap.claimWindowEnd) + 1);
    const ledCap = await ledgerAround(mCap);
    const lCap = await ledCap.open();
    await settleXclaim(ctx, mCap, { cranker });
    await ledCap.close(lCap);
    assertConservation(lCap);
    assert.equal(
      lCap.delta("player").toString(),
      STAKE.toString(),
      "honest player recovers exact stake with 0 operator float consumed"
    );
  });

  it("fd2c2719: settle_xclaim and settle_xmatch reject a valid Tournament PDA with mismatched tournament_id", async () => {
    const u64le = (n: bigint) => {
      const b = Buffer.alloc(8);
      b.writeBigUInt64LE(n);
      return b;
    };
    const wrongTid = new BN(8888);
    const wrongTournamentPda = ctx.rt.pda([
      Buffer.from("tournament"),
      u64le(BigInt(wrongTid.toString())),
    ]);
    const now = await ctx.rt.now();
    await ctx.rt.program.methods
      .createTournament(wrongTid, new BN(now - 60), new BN(now + 86400))
      .accountsPartial({
        tournament: wrongTournamentPda,
        authority: ctx.rt.payer,
        systemProgram: SystemProgram.programId,
      })
      .rpc();

    const config = await ctx.rt.program.account.globalConfig.fetch(
      ctx.globalConfigPda
    );

    // 1. SettleXClaim: open claim on TOURNAMENT_ID (7777), warp past window, pass wrongTournamentPda (8888).
    const mClaim = await lockMatch(ctx, {
      seed: "fd2c2719-wrong-tournament-claim",
      matchupCommitment: keccak256(enc("commit-fd2c2719-claim")),
      player,
    });
    await openXclaim(ctx, mClaim, step1Checkpoint(mClaim));
    const claimState = await ctx.rt.program.account.xChainMatch.fetch(
      mClaim.xmatchPda
    );
    await ctx.rt.warpTo(Number(claimState.claimWindowEnd) + 1);

    let claimErr: unknown;
    try {
      await ctx.rt.program.methods
        .settleXclaim()
        .accountsPartial({
          xmatch: mClaim.xmatchPda,
          pool: ctx.poolPda,
          tournament: wrongTournamentPda,
          playerProfile: mClaim.playerProfilePda,
          globalConfig: ctx.globalConfigPda,
          treasury: config.treasury,
          player: player.publicKey,
          cranker: cranker.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .signers([cranker])
        .rpc();
    } catch (e) {
      claimErr = e;
    }
    assert.isDefined(
      claimErr,
      "settle_xclaim must reject Tournament PDA whose tournament_id != xmatch.tournament_id"
    );
    assert.match(String(claimErr), /ConstraintSeeds|2006|0x7d6/);

    // 2. SettleXMatch: lock match under TOURNAMENT_ID (7777), pass wrongTournamentPda (8888).
    const mSettle = await lockMatch(ctx, {
      seed: "fd2c2719-wrong-tournament-match",
      matchupCommitment: keccak256(enc("commit-fd2c2719-match")),
      player,
    });
    const outcome: OutcomeCert = {
      matchId: mSettle.cert.matchId,
      matchLiveDigest: mSettle.liveDigest,
      outcomeKind: 4, // HETERO_P1_WINS
      stepCount: TERMINAL_STEP_COUNT,
      p1Guess: 1,
      p2Guess: 0,
      firstCommitter: 1,
      matchupType: 1,
      transcriptHash: keccak256(enc("transcript-fd2c2719")),
    };
    const ocDigest = outcomeDigest(outcome);
    const ocSigs = [
      signDigest(bundle.local, ocDigest),
      signDigest(bundle.counter, ocDigest),
      signDigest(bundle.operator, ocDigest),
    ];
    const certNoAArg = {
      matchId: toArray(mSettle.cert.matchId),
      tournamentId: new BN(mSettle.cert.tournamentId.toString()),
      matchupCommitment: toArray(mSettle.cert.matchupCommitment),
      legB: {
        chainTag: toArray(mSettle.cert.legB.chainTag),
        contract: toArray(mSettle.cert.legB.contract),
        player: toArray(mSettle.cert.legB.player),
        sessionKey: toArray(mSettle.cert.legB.sessionKey),
        stake: new BN(mSettle.cert.legB.stake.toString()),
        tranche: new BN(mSettle.cert.legB.tranche.toString()),
      },
      quoteTimestamp: new BN(mSettle.cert.quoteTimestamp.toString()),
      quoteMaxAgeSecs: mSettle.cert.quoteMaxAgeSecs,
      matchDeadline: new BN(mSettle.cert.matchDeadline.toString()),
      claimWindowSecs: mSettle.cert.claimWindowSecs,
      aIsP1: mSettle.cert.aIsP1,
    };
    const outcomeArg = {
      matchId: toArray(outcome.matchId),
      matchLiveDigest: toArray(outcome.matchLiveDigest),
      outcomeKind: outcome.outcomeKind,
      stepCount: outcome.stepCount,
      p1Guess: outcome.p1Guess,
      p2Guess: outcome.p2Guess,
      firstCommitter: outcome.firstCommitter,
      matchupType: outcome.matchupType,
      transcriptHash: toArray(outcome.transcriptHash),
    };

    let matchErr: unknown;
    try {
      await ctx.rt.program.methods
        .settleXmatch(certNoAArg, outcomeArg, mSettle.liveSigs, ocSigs)
        .accountsPartial({
          xmatch: mSettle.xmatchPda,
          pool: ctx.poolPda,
          tournament: wrongTournamentPda,
          playerProfile: mSettle.playerProfilePda,
          globalConfig: ctx.globalConfigPda,
          treasury: config.treasury,
          player: player.publicKey,
          cranker: ctx.rt.payer,
          systemProgram: SystemProgram.programId,
        })
        .rpc();
    } catch (e) {
      matchErr = e;
    }
    assert.isDefined(
      matchErr,
      "settle_xmatch must reject Tournament PDA whose tournament_id != xmatch.tournament_id"
    );
    assert.match(String(matchErr), /ConstraintSeeds|2006|0x7d6/);
  });
});
