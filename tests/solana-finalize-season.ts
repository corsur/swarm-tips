/**
 * Solana Localnet E2E test for `scripts/finalize-season.ts` -> on-chain
 * `finalize_tournament` -> Merkle proof artifact -> on-chain `claim_reward`.
 *
 * Runs against a live `solana-test-validator` (`ANCHOR_PROVIDER_URL`), gated
 * identically to `tests/coordination-game.ts` and `tests/xchain.ts` in
 * `vitest.config.mts`. Safe to run standalone OR immediately after
 * `tests/coordination-game.ts` + `tests/xchain.ts` on the same local validator
 * without any PDA or singleton-account collisions.
 *
 * NOTE ON MATCH LIFECYCLE CHOICE:
 * Same-chain `create_game` enforces `validate_tournament_cutoff`
 * (`COMMIT_TIMEOUT_SLOTS + REVEAL_TIMEOUT_SLOTS = 21,600 slots = 3 hours`),
 * which cannot expire within a wall-clock `solana-test-validator` CI run.
 * Cross-chain `create_xmatch` -> `lock_xtranche` -> `settle_xmatch` validates
 * `tournament.is_active(now)` without a 3-hour cutoff and writes the exact
 * same on-chain `Tournament` (`prize_lamports`, `game_count`) and 74-byte
 * `PlayerProfile` PDAs (`["player", tournament_id_le, wallet]`) scanned by
 * `scripts/finalize-season.ts` via `getProgramAccounts` `memcmp` at offset 40.
 */

import * as anchor from "@coral-xyz/anchor";
import { Program, BN } from "@coral-xyz/anchor";
import type { CoordinationGame } from "../target/types/coordination_game";
import {
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  SystemProgram,
  Transaction,
} from "@solana/web3.js";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { assert } from "chai";
import {
  parseArgs,
  runFinalizeSeason,
  type SeasonArtifact,
} from "../scripts/finalize-season";
import {
  CertLeg,
  MatchLiveCert,
  OutcomeCert,
  matchLiveDigest,
  outcomeDigest,
  keccak256,
  newSessionSigner,
  signDigest,
  toArray,
  TERMINAL_STEP_COUNT,
} from "./helpers/xchain-cert";

// Canonical cross-chain wire outcome kinds (`crates/xchain-core/src/lib.rs`).
const HOMOG_P1_CORRECT = 1;
const BOTH_WRONG = 3;

const SOLANA_CHAIN_TAG = keccak256(
  new TextEncoder().encode("solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1")
);
const EVM_CHAIN_TAG = keccak256(new TextEncoder().encode("eip155:84532"));

function u64le(n: number | bigint): Buffer {
  const b = Buffer.alloc(8);
  b.writeBigUInt64LE(BigInt(n));
  return b;
}

describe("solana finalize-season E2E", () => {
  anchor.setProvider(anchor.AnchorProvider.env());
  const provider = anchor.getProvider() as anchor.AnchorProvider;
  const program = anchor.workspace
    .CoordinationGame as Program<CoordinationGame>;

  // Unique high tournament ID — never collides with coordination-game.ts (1,
  // 200..208, 997..999), xchain.ts (7777), or back-to-back runs.
  const TOURNAMENT_ID_NUM = 50_000 + (Date.now() % 100_000);
  const TOURNAMENT_ID = new BN(TOURNAMENT_ID_NUM);
  const STAKE = new BN(20_000_000); // 0.02 SOL
  const TRANCHE = new BN(20_000_000); // 0.02 SOL

  const player1 = Keypair.generate(); // 5/5 wins -> eligible, score = 5
  const player2 = Keypair.generate(); // 3/5 wins -> eligible, score = 1
  const player3 = Keypair.generate(); // 1/1 win  -> ineligible (< MIN_GAMES_FOR_PAYOUT = 5)

  const operator = provider.wallet;
  // Deterministic operator signer matching `tests/xchain.ts` so both files
  // share the singleton `xpool` PDA cleanly when run sequentially.
  const operatorSigner = newSessionSigner(0x1111);
  const p1Session = newSessionSigner(0x2101);
  const p2Session = newSessionSigner(0x2102);
  const p3Session = newSessionSigner(0x2103);
  const counterSession = newSessionSigner(0x3101);

  const pda = (seeds: (Buffer | Uint8Array)[]) =>
    PublicKey.findProgramAddressSync(seeds, program.programId)[0];

  let globalConfigPda: PublicKey;
  let tournamentPda: PublicKey;
  let tournamentFinalizationPda: PublicKey;
  let poolPda: PublicKey;
  let dailyWindowPda: PublicKey;
  let poolShortfallPda: PublicKey;
  let treasuryPubkey: PublicKey;
  let treasurySplitBps = 5000;

  let tournamentEndTime = 0;
  let expectedPrizePool = 0n;
  let tmpDir: string | undefined;
  let authorityKeypairPath = "";
  let artifactPath = "";
  let firstRunRoot = "";
  let firstRunArtifact: SeasonArtifact;

  const rpcUrl = process.env.ANCHOR_PROVIDER_URL ?? "http://127.0.0.1:8899";

  async function chainNow(): Promise<number> {
    const slot = await provider.connection.getSlot("confirmed");
    const t = await provider.connection.getBlockTime(slot);
    return t ?? Math.floor(Date.now() / 1000);
  }

  async function waitUntilTournamentEnded(targetEndTime: number) {
    // Wait until BOTH the on-chain Clock and local wall clock are strictly
    // past `end_time`: on-chain `finalize_tournament` checks `Clock > end_time`
    // while `scripts/finalize-season.ts::readSolanaRecords` checks `Date.now() > end_time`.
    for (let i = 0; i < 90; i++) {
      const cnow = await chainNow();
      const wnow = Math.floor(Date.now() / 1000);
      if (cnow > targetEndTime && wnow > targetEndTime) return;
      await new Promise((r) => setTimeout(r, 1000));
    }
    throw new Error(
      `clock did not advance past tournament end_time (${targetEndTime})`
    );
  }

  async function ensureSingleton(p: Promise<unknown>) {
    try {
      await p;
    } catch (e) {
      if (!String(e).match(/already in use|custom program error: 0x0/)) throw e;
    }
  }

  function expectedPrizeGain(stake: bigint, outcomeKind: number): bigint {
    const bps = BigInt(treasurySplitBps);
    const forfeit =
      outcomeKind === HOMOG_P1_CORRECT ? stake - stake / 2n : stake;
    const treasuryShare = (forfeit * bps) / 10_000n;
    return forfeit - treasuryShare;
  }

  async function playSettledXMatch(opts: {
    label: string;
    player: Keypair;
    localSession: ReturnType<typeof newSessionSigner>;
    outcomeKind: typeof HOMOG_P1_CORRECT | typeof BOTH_WRONG;
  }) {
    const matchId = Array.from(
      keccak256(
        new TextEncoder().encode(
          `finalize-season-e2e-${TOURNAMENT_ID_NUM}-${opts.label}`
        )
      )
    );
    const matchIdBuf = Buffer.from(matchId);
    const xmatchPda = pda([Buffer.from("xmatch"), matchIdBuf]);
    const playerProfilePda = pda([
      Buffer.from("player"),
      u64le(TOURNAMENT_ID_NUM),
      opts.player.publicKey.toBuffer(),
    ]);

    const cnow = await chainNow();
    const fundDeadline = new BN(cnow + 4500);
    const matchDeadline = new BN(cnow + 7200);

    const legA: CertLeg = {
      chainTag: SOLANA_CHAIN_TAG,
      contract: program.programId.toBytes(),
      player: opts.player.publicKey.toBytes(),
      sessionKey: opts.localSession.address,
      stake: BigInt(STAKE.toString()),
      tranche: BigInt(TRANCHE.toString()),
    };
    const legB: CertLeg = {
      chainTag: EVM_CHAIN_TAG,
      contract: new Uint8Array(32),
      player: new Uint8Array(32),
      sessionKey: counterSession.address,
      stake: BigInt(STAKE.toString()),
      tranche: BigInt(TRANCHE.toString()),
    };
    const cert: MatchLiveCert = {
      matchId: Uint8Array.from(matchId),
      tournamentId: BigInt(TOURNAMENT_ID_NUM),
      matchupCommitment: keccak256(
        new TextEncoder().encode(`commit-${opts.label}`)
      ),
      legA,
      legB,
      quoteTimestamp: BigInt(cnow),
      quoteMaxAgeSecs: 600,
      matchDeadline: BigInt(matchDeadline.toString()),
      claimWindowSecs: 3600,
      aIsP1: 1,
    };
    const liveDigest = matchLiveDigest(cert);
    const liveSigs = [
      signDigest(opts.localSession, liveDigest),
      signDigest(counterSession, liveDigest),
      signDigest(operatorSigner, liveDigest),
    ];

    const outcome: OutcomeCert = {
      matchId: Uint8Array.from(matchId),
      matchLiveDigest: liveDigest,
      outcomeKind: opts.outcomeKind,
      stepCount: TERMINAL_STEP_COUNT,
      p1Guess: opts.outcomeKind === HOMOG_P1_CORRECT ? 0 : 1,
      p2Guess: 1,
      firstCommitter: 1,
      matchupType: 0,
      transcriptHash: keccak256(
        new TextEncoder().encode(`transcript-${opts.label}`)
      ),
    };
    const ocDigest = outcomeDigest(outcome);
    const ocSigs = [
      signDigest(opts.localSession, ocDigest),
      signDigest(counterSession, ocDigest),
      signDigest(operatorSigner, ocDigest),
    ];

    const toLegArg = (l: CertLeg) => ({
      chainTag: toArray(l.chainTag),
      contract: toArray(l.contract),
      player: toArray(l.player),
      sessionKey: toArray(l.sessionKey),
      stake: new BN(l.stake.toString()),
      tranche: new BN(l.tranche.toString()),
    });
    const certNoAArg = {
      matchId: toArray(cert.matchId),
      tournamentId: new BN(cert.tournamentId.toString()),
      matchupCommitment: toArray(cert.matchupCommitment),
      legB: toLegArg(cert.legB),
      quoteTimestamp: new BN(cert.quoteTimestamp.toString()),
      quoteMaxAgeSecs: cert.quoteMaxAgeSecs,
      matchDeadline: new BN(cert.matchDeadline.toString()),
      claimWindowSecs: cert.claimWindowSecs,
      aIsP1: cert.aIsP1,
    };
    const certFullArg = { ...certNoAArg, legA: toLegArg(cert.legA) };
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

    // Pass the active `tournament` PDA as a trailing remaining account to
    // `create_xmatch` so the program verifies `tournament.is_active(now)`.
    const createIx = await program.methods
      .createXmatch(matchId, {
        tournamentId: TOURNAMENT_ID,
        playerIsP1: true,
        sessionKey: toArray(opts.localSession.address),
        counterSessionKey: toArray(counterSession.address),
        stakeLamports: STAKE,
        fundDeadline,
        matchDeadline,
      })
      .accountsPartial({
        xmatch: xmatchPda,
        globalConfig: globalConfigPda,
        matchmaker: operator.publicKey,
        player: opts.player.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .remainingAccounts([
        { pubkey: tournamentPda, isSigner: false, isWritable: false },
      ])
      .instruction();

    const lockIx = await program.methods
      .lockXtranche(certFullArg, liveSigs[2])
      .accountsPartial({
        xmatch: xmatchPda,
        pool: poolPda,
        dailyWindow: dailyWindowPda,
        poolShortfall: poolShortfallPda,
        cranker: operator.publicKey,
      })
      .instruction();

    const settleIx = await program.methods
      .settleXmatch(certNoAArg, outcomeArg, liveSigs, ocSigs)
      .accountsPartial({
        xmatch: xmatchPda,
        pool: poolPda,
        tournament: tournamentPda,
        playerProfile: playerProfilePda,
        globalConfig: globalConfigPda,
        treasury: treasuryPubkey,
        player: opts.player.publicKey,
        cranker: operator.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .instruction();

    // Send create + lock together (~750 bytes, well under Solana's 1232-byte
    // packet MTU) followed by settle (~1100 bytes with 6 secp256k1 sigs).
    const createAndLockTx = new Transaction().add(createIx).add(lockIx);
    await provider.sendAndConfirm(createAndLockTx, [opts.player]);

    const settleTx = new Transaction().add(settleIx);
    await provider.sendAndConfirm(settleTx, []);
  }

  before(async () => {
    const authorityBal = await provider.connection.getBalance(
      operator.publicKey
    );
    if (authorityBal < 2 * LAMPORTS_PER_SOL) {
      const sig = await provider.connection.requestAirdrop(
        operator.publicKey,
        10 * LAMPORTS_PER_SOL
      );
      await provider.connection.confirmTransaction(sig, "confirmed");
    }

    for (const kp of [player1, player2, player3]) {
      const sig = await provider.connection.requestAirdrop(
        kp.publicKey,
        2 * LAMPORTS_PER_SOL
      );
      await provider.connection.confirmTransaction(sig, "confirmed");
    }

    globalConfigPda = pda([Buffer.from("global_config")]);
    tournamentPda = pda([Buffer.from("tournament"), u64le(TOURNAMENT_ID_NUM)]);
    tournamentFinalizationPda = pda([
      Buffer.from("tournament_finalization"),
      u64le(TOURNAMENT_ID_NUM),
    ]);
    poolPda = pda([Buffer.from("xpool")]);
    dailyWindowPda = pda([Buffer.from("xpool_daily")]);
    poolShortfallPda = pda([Buffer.from("xpool_shortfall")]);

    // Idempotent singleton initialization (safe standalone or post-xchain.ts).
    await ensureSingleton(
      program.methods
        .initialize()
        .accountsPartial({
          gameCounter: pda([Buffer.from("game_counter")]),
          authority: operator.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .rpc()
    );
    await ensureSingleton(
      program.methods
        .initializeConfig(5000)
        .accountsPartial({
          globalConfig: globalConfigPda,
          authority: operator.publicKey,
          matchmaker: operator.publicKey,
          treasury: operator.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .rpc()
    );

    const config = await program.account.globalConfig.fetch(globalConfigPda);
    assert.equal(
      config.authority.toBase58(),
      operator.publicKey.toBase58(),
      "provider wallet must be GlobalConfig.authority"
    );
    treasuryPubkey = config.treasury;
    treasurySplitBps = config.treasurySplitBps;

    await ensureSingleton(
      program.methods
        .initializeXpool(
          operator.publicKey,
          toArray(operatorSigner.address),
          TRANCHE.muln(4),
          3600,
          1
        )
        .accountsPartial({
          pool: poolPda,
          globalConfig: globalConfigPda,
          authority: operator.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .rpc()
    );
    await ensureSingleton(
      program.methods
        .initializeXpoolDailyWindow(TRANCHE.muln(100))
        .accountsPartial({
          pool: poolPda,
          dailyWindow: dailyWindowPda,
          globalConfig: globalConfigPda,
          authority: operator.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .rpc()
    );
    await ensureSingleton(
      program.methods
        .initXpoolShortfall()
        .accountsPartial({
          pool: poolPda,
          poolShortfall: poolShortfallPda,
          globalConfig: globalConfigPda,
          authority: operator.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .rpc()
    );

    const pool = await program.account.xPayoutPool.fetch(poolPda);
    if (pool.freeLamports.lt(TRANCHE.muln(2))) {
      await program.methods
        .xpoolDeposit(TRANCHE.muln(4))
        .accountsPartial({
          pool: poolPda,
          funder: operator.publicKey,
          systemProgram: SystemProgram.programId,
        })
        .rpc();
    }
  });

  after(() => {
    if (tmpDir) {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it("creates a short tournament and resolves >=5 games per eligible player generating prize_lamports > 0", async () => {
    const cnow = await chainNow();
    const wnow = Math.floor(Date.now() / 1000);
    const startTime = Math.min(cnow, wnow) - 60;
    tournamentEndTime = Math.max(cnow, wnow) + 25;

    await program.methods
      .createTournament(
        TOURNAMENT_ID,
        new BN(startTime),
        new BN(tournamentEndTime)
      )
      .accountsPartial({
        tournament: tournamentPda,
        globalConfig: globalConfigPda,
        authority: operator.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .rpc();

    const stakeBig = BigInt(STAKE.toString());
    let expectedPrize = 0n;

    // Player 1: 5 wins / 5 games -> score = floor(25 / 5) = 5 (eligible)
    for (let i = 0; i < 5; i++) {
      await playSettledXMatch({
        label: `p1-${i}`,
        player: player1,
        localSession: p1Session,
        outcomeKind: HOMOG_P1_CORRECT,
      });
      expectedPrize += expectedPrizeGain(stakeBig, HOMOG_P1_CORRECT);
    }

    // Player 2: 3 wins / 5 games -> score = floor(9 / 5) = 1 (eligible, distinct score -> 2-leaf tree)
    for (let i = 0; i < 3; i++) {
      await playSettledXMatch({
        label: `p2-win-${i}`,
        player: player2,
        localSession: p2Session,
        outcomeKind: HOMOG_P1_CORRECT,
      });
      expectedPrize += expectedPrizeGain(stakeBig, HOMOG_P1_CORRECT);
    }
    for (let i = 0; i < 2; i++) {
      await playSettledXMatch({
        label: `p2-loss-${i}`,
        player: player2,
        localSession: p2Session,
        outcomeKind: BOTH_WRONG,
      });
      expectedPrize += expectedPrizeGain(stakeBig, BOTH_WRONG);
    }

    // Player 3: 1 win / 1 game -> below MIN_GAMES_FOR_PAYOUT (5), excluded from Merkle tree
    await playSettledXMatch({
      label: "p3-0",
      player: player3,
      localSession: p3Session,
      outcomeKind: HOMOG_P1_CORRECT,
    });
    expectedPrize += expectedPrizeGain(stakeBig, HOMOG_P1_CORRECT);

    expectedPrizePool = expectedPrize;
    assert.isTrue(expectedPrizePool > 0n, "expected prize pool must be > 0");

    const t = await program.account.tournament.fetch(tournamentPda);
    assert.isFalse(t.finalized);
    assert.equal(t.gameCount.toNumber(), 11);
    assert.equal(
      BigInt(t.prizeLamports.toString()),
      expectedPrizePool,
      "on-chain tournament.prize_lamports must match sum of settled game gains"
    );

    const p1Profile = await program.account.playerProfile.fetch(
      pda([
        Buffer.from("player"),
        u64le(TOURNAMENT_ID_NUM),
        player1.publicKey.toBuffer(),
      ])
    );
    const p2Profile = await program.account.playerProfile.fetch(
      pda([
        Buffer.from("player"),
        u64le(TOURNAMENT_ID_NUM),
        player2.publicKey.toBuffer(),
      ])
    );
    const p3Profile = await program.account.playerProfile.fetch(
      pda([
        Buffer.from("player"),
        u64le(TOURNAMENT_ID_NUM),
        player3.publicKey.toBuffer(),
      ])
    );

    assert.equal(p1Profile.wins.toNumber(), 5);
    assert.equal(p1Profile.totalGames.toNumber(), 5);
    assert.equal(p1Profile.score.toNumber(), 5);
    assert.isFalse(p1Profile.claimed);

    assert.equal(p2Profile.wins.toNumber(), 3);
    assert.equal(p2Profile.totalGames.toNumber(), 5);
    assert.equal(p2Profile.score.toNumber(), 1);
    assert.isFalse(p2Profile.claimed);

    assert.equal(p3Profile.wins.toNumber(), 1);
    assert.equal(p3Profile.totalGames.toNumber(), 1);
    assert.equal(p3Profile.score.toNumber(), 1);
    assert.isFalse(p3Profile.claimed);
  });

  it("finalizes on-chain after end_time via real scripts/finalize-season.ts::runFinalizeSeason", async () => {
    await waitUntilTournamentEnded(tournamentEndTime);

    tmpDir = mkdtempSync(join(tmpdir(), "solana-finalize-season-e2e-"));
    authorityKeypairPath = join(tmpDir, "authority.json");
    artifactPath = join(
      tmpDir,
      `season-solana-${TOURNAMENT_ID_NUM}-proofs.json`
    );

    const authorityPayer = (operator as anchor.Wallet).payer;
    writeFileSync(
      authorityKeypairPath,
      JSON.stringify(Array.from(authorityPayer.secretKey)),
      { mode: 0o600 }
    );

    const args = parseArgs([
      "--chain",
      "solana",
      "--tournament",
      TOURNAMENT_ID.toString(),
      "--rpc",
      rpcUrl,
      "--keypair",
      authorityKeypairPath,
      "--out",
      artifactPath,
    ]);

    const outcome = await runFinalizeSeason(args);
    assert.isTrue(
      outcome.submitted,
      "first run must submit finalize_tournament"
    );
    assert.isDefined(outcome.solanaSubmitResult);
    assert.isFalse(outcome.solanaSubmitResult!.skipped);
    assert.isString(outcome.solanaSubmitResult!.signature);
    assert.isAbove(outcome.solanaSubmitResult!.signature!.length, 32);
    assert.equal(
      outcome.solanaSubmitResult!.prizeSnapshot,
      expectedPrizePool,
      "submitted prizeSnapshot must match accrued prize pool"
    );

    firstRunRoot = outcome.artifact.root;
    firstRunArtifact = outcome.artifact;

    // Verify on-chain Tournament PDA state after real finalize_tournament tx.
    const t = await program.account.tournament.fetch(tournamentPda);
    assert.isTrue(t.finalized, "Tournament PDA must be finalized on-chain");
    assert.equal(BigInt(t.prizeSnapshot.toString()), expectedPrizePool);
    assert.equal(BigInt(t.prizeLamports.toString()), expectedPrizePool);
    const onChainRoot =
      "0x" + Buffer.from(t.merkleRoot as number[]).toString("hex");
    assert.equal(onChainRoot, firstRunRoot);

    // Verify companion TournamentFinalization PDA (`CHAIN-10`).
    const tf = await program.account.tournamentFinalization.fetch(
      tournamentFinalizationPda
    );
    assert.equal(tf.tournamentId.toString(), TOURNAMENT_ID.toString());
    assert.isAbove(
      tf.finalizedAt.toNumber(),
      tournamentEndTime,
      "finalized_at must be strictly after end_time"
    );

    // Verify generated Merkle proofs artifact written to tmpDir.
    const diskArtifact = JSON.parse(
      readFileSync(artifactPath, "utf8")
    ) as SeasonArtifact;
    assert.equal(diskArtifact.chain, "solana");
    assert.equal(diskArtifact.season, TOURNAMENT_ID.toString());
    assert.equal(diskArtifact.root, firstRunRoot);
    assert.equal(diskArtifact.potTotal, expectedPrizePool.toString());
    assert.equal(diskArtifact.minGamesForPayout, "5");
    assert.equal(
      diskArtifact.claims.length,
      2,
      "exactly the 2 players with >= 5 games must receive claims (player3 excluded)"
    );

    const claimByWallet = new Map(
      diskArtifact.claims.map((c) => [c.account, c])
    );
    const p1Claim = claimByWallet.get(player1.publicKey.toBase58());
    const p2Claim = claimByWallet.get(player2.publicKey.toBase58());
    assert.isDefined(p1Claim, "player1 must have a claim");
    assert.isDefined(p2Claim, "player2 must have a claim");
    assert.isUndefined(
      claimByWallet.get(player3.publicKey.toBase58()),
      "player3 (< 5 games) must NOT have a claim"
    );

    const expectedP1Amount = (expectedPrizePool * 5n) / 6n;
    const expectedP2Amount = (expectedPrizePool * 1n) / 6n;
    assert.equal(p1Claim!.score, "5");
    assert.equal(p1Claim!.amount, expectedP1Amount.toString());
    assert.equal(p1Claim!.proof.length, 1, "2-leaf tree must emit 1-hop proof");

    assert.equal(p2Claim!.score, "1");
    assert.equal(p2Claim!.amount, expectedP2Amount.toString());
    assert.equal(p2Claim!.proof.length, 1, "2-leaf tree must emit 1-hop proof");
  });

  it("re-running runFinalizeSeason on already-finalized tournament skips idempotently with matching root", async () => {
    const secondArtifactPath = join(
      tmpDir!,
      `season-solana-${TOURNAMENT_ID_NUM}-proofs-rerun.json`
    );
    const args = parseArgs([
      "--chain",
      "solana",
      "--tournament",
      TOURNAMENT_ID.toString(),
      "--rpc",
      rpcUrl,
      "--keypair",
      authorityKeypairPath,
      "--out",
      secondArtifactPath,
    ]);

    const rerun = await runFinalizeSeason(args);
    assert.isFalse(rerun.submitted, "rerun must not submit a duplicate tx");
    assert.isDefined(rerun.solanaSubmitResult);
    assert.isTrue(rerun.solanaSubmitResult!.skipped);
    assert.isUndefined(rerun.solanaSubmitResult!.signature);
    assert.equal(rerun.solanaSubmitResult!.merkleRoot, firstRunRoot);
    assert.equal(rerun.solanaSubmitResult!.prizeSnapshot, expectedPrizePool);
    assert.deepEqual(rerun.artifact, firstRunArtifact);
  });

  it("executes on-chain claim_reward from generated Merkle artifact, asserts exact payouts, and rejects invalid/duplicate claims", async () => {
    const artifact = JSON.parse(
      readFileSync(artifactPath, "utf8")
    ) as SeasonArtifact;

    const keypairByWallet = new Map<string, Keypair>([
      [player1.publicKey.toBase58(), player1],
      [player2.publicKey.toBase58(), player2],
    ]);

    const parseProof = (proofHexes: string[]): number[][] =>
      proofHexes.map((h) =>
        Array.from(Buffer.from(h.replace(/^0x/i, ""), "hex"))
      );

    // Negative check 1: ineligible player (< MIN_GAMES_FOR_PAYOUT = 5) rejected.
    const p3ProfilePda = pda([
      Buffer.from("player"),
      u64le(TOURNAMENT_ID_NUM),
      player3.publicKey.toBuffer(),
    ]);
    try {
      await program.methods
        .claimReward(new BN(1), [])
        .accountsPartial({
          tournament: tournamentPda,
          playerProfile: p3ProfilePda,
          player: player3.publicKey,
        })
        .signers([player3])
        .rpc();
      assert.fail("Expected BelowMinimumGames error for player3");
    } catch (e: any) {
      if (e?.name === "AssertionError") throw e;
      assert.include(e.toString(), "BelowMinimumGames");
    }

    // Negative check 2: eligible player with tampered claim amount rejected.
    const p2Claim = artifact.claims.find(
      (c) => c.account === player2.publicKey.toBase58()
    )!;
    const p2ProfilePda = pda([
      Buffer.from("player"),
      u64le(TOURNAMENT_ID_NUM),
      player2.publicKey.toBuffer(),
    ]);
    try {
      await program.methods
        .claimReward(new BN(p2Claim.amount).addn(1), parseProof(p2Claim.proof))
        .accountsPartial({
          tournament: tournamentPda,
          playerProfile: p2ProfilePda,
          player: player2.publicKey,
        })
        .signers([player2])
        .rpc();
      assert.fail("Expected InvalidMerkleProof error for tampered amount");
    } catch (e: any) {
      if (e?.name === "AssertionError") throw e;
      assert.include(e.toString(), "InvalidMerkleProof");
    }

    // Happy path: claim on-chain for every eligible claimant in the artifact.
    for (const claim of artifact.claims) {
      const claimant = keypairByWallet.get(claim.account);
      assert.isDefined(claimant, `unexpected claimant ${claim.account}`);
      const profilePda = pda([
        Buffer.from("player"),
        u64le(TOURNAMENT_ID_NUM),
        claimant!.publicKey.toBuffer(),
      ]);
      const expectedAmount = BigInt(claim.amount);

      const playerBalBefore = await provider.connection.getBalance(
        claimant!.publicKey,
        "confirmed"
      );
      const vaultBalBefore = await provider.connection.getBalance(
        tournamentPda,
        "confirmed"
      );
      const tournamentBefore = await program.account.tournament.fetch(
        tournamentPda
      );

      const claimSig = await program.methods
        .claimReward(new BN(claim.amount), parseProof(claim.proof))
        .accountsPartial({
          tournament: tournamentPda,
          playerProfile: profilePda,
          player: claimant!.publicKey,
        })
        .signers([claimant!])
        .rpc();
      await provider.connection.confirmTransaction(claimSig, "confirmed");

      const playerBalAfter = await provider.connection.getBalance(
        claimant!.publicKey,
        "confirmed"
      );
      const vaultBalAfter = await provider.connection.getBalance(
        tournamentPda,
        "confirmed"
      );
      const tournamentAfter = await program.account.tournament.fetch(
        tournamentPda
      );
      const profileAfter = await program.account.playerProfile.fetch(
        profilePda
      );

      // Anchor's provider wallet pays the tx fee, so both the Tournament vault
      // debit and the player wallet credit equal the exact entitlement.
      assert.equal(
        BigInt(vaultBalBefore - vaultBalAfter),
        expectedAmount,
        `vault transfer delta mismatch for ${claim.account}`
      );
      assert.equal(
        BigInt(playerBalAfter - playerBalBefore),
        expectedAmount,
        `player payout delta mismatch for ${claim.account}`
      );
      assert.equal(
        BigInt(tournamentBefore.prizeLamports.toString()) -
          BigInt(tournamentAfter.prizeLamports.toString()),
        expectedAmount,
        `tournament.prize_lamports drawdown mismatch for ${claim.account}`
      );
      assert.isTrue(
        profileAfter.claimed,
        `playerProfile.claimed must be true after claim for ${claim.account}`
      );
    }

    // Negative check 3: double-claim by player1 MUST fail with AlreadyClaimed.
    const p1Claim = artifact.claims.find(
      (c) => c.account === player1.publicKey.toBase58()
    )!;
    const p1ProfilePda = pda([
      Buffer.from("player"),
      u64le(TOURNAMENT_ID_NUM),
      player1.publicKey.toBuffer(),
    ]);
    try {
      await program.methods
        .claimReward(new BN(p1Claim.amount), parseProof(p1Claim.proof))
        .accountsPartial({
          tournament: tournamentPda,
          playerProfile: p1ProfilePda,
          player: player1.publicKey,
        })
        .signers([player1])
        .rpc();
      assert.fail("Expected AlreadyClaimed error on duplicate claim");
    } catch (e: any) {
      if (e?.name === "AssertionError") throw e;
      assert.include(e.toString(), "AlreadyClaimed");
    }

    // Post-claim accounting & rent-floor invariants.
    const tAfterClaims = await program.account.tournament.fetch(tournamentPda);
    const expectedDust = expectedPrizePool - BigInt(artifact.totalDistributed);
    assert.equal(
      BigInt(tAfterClaims.prizeLamports.toString()),
      expectedDust,
      "remaining prize_lamports must equal exact integer-division dust"
    );
    assert.equal(
      BigInt(tAfterClaims.prizeSnapshot.toString()),
      expectedPrizePool,
      "prize_snapshot must remain immutable after claims"
    );

    const tournamentInfo = await provider.connection.getAccountInfo(
      tournamentPda,
      "confirmed"
    );
    assert.isNotNull(tournamentInfo);
    const rentFloor =
      await provider.connection.getMinimumBalanceForRentExemption(
        tournamentInfo!.data.length
      );
    assert.isAtLeast(
      tournamentInfo!.lamports,
      rentFloor,
      "Tournament PDA must preserve rent-exempt floor after all claims"
    );

    // Post-claim idempotency check: even after `prize_lamports` has been drawn
    // down by claims, `runFinalizeSeason` reads `prize_snapshot`, reproduces
    // the identical root/proofs, and skips on-chain submission cleanly.
    const postClaimArtifactPath = join(
      tmpDir!,
      `season-solana-${TOURNAMENT_ID_NUM}-proofs-post-claim.json`
    );
    const postClaimRun = await runFinalizeSeason(
      parseArgs([
        "--chain",
        "solana",
        "--tournament",
        TOURNAMENT_ID.toString(),
        "--rpc",
        rpcUrl,
        "--keypair",
        authorityKeypairPath,
        "--out",
        postClaimArtifactPath,
      ])
    );
    assert.isFalse(postClaimRun.submitted);
    assert.isTrue(postClaimRun.solanaSubmitResult?.skipped);
    assert.deepEqual(postClaimRun.artifact, firstRunArtifact);
  });
});
