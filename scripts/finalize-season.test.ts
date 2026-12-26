import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import {
  Keypair,
  PublicKey,
  type AccountInfo,
  type GetProgramAccountsConfig,
} from "@solana/web3.js";
import {
  COORDINATION_GAME_PROGRAM_ID,
  FINALIZE_TOURNAMENT_DISCRIMINATOR,
  PLAYER_PROFILE_DISCRIMINATOR,
  PLAYER_PROFILE_SPACE,
  PLAYER_PROFILE_TOURNAMENT_ID_OFFSET,
  TOURNAMENT_DISCRIMINATOR,
  TOURNAMENT_SPACE,
  buildFinalizeTournamentInstruction,
  decodeSolanaPlayerProfile,
  decodeSolanaTournament,
  deriveSolanaTournamentPdas,
  encodeBase58,
  parseArgs,
  readSolanaRecords,
  runFinalizeSeason,
  submitSolanaFinalize,
  type SolanaReadConnection,
} from "./finalize-season";
import { buildSeason, encodeU64Le, hashNode, leafFor } from "./season-core";

function encodeTournamentAccount(fields: {
  tournamentId: bigint;
  authority: PublicKey;
  startTime: bigint;
  endTime: bigint;
  prizeLamports: bigint;
  gameCount: bigint;
  finalized: boolean;
  prizeSnapshot: bigint;
  merkleRoot: Uint8Array;
  bump: number;
}): Buffer {
  const buf = Buffer.alloc(TOURNAMENT_SPACE);
  TOURNAMENT_DISCRIMINATOR.copy(buf, 0);
  buf.writeBigUInt64LE(fields.tournamentId, 8);
  fields.authority.toBuffer().copy(buf, 16);
  buf.writeBigInt64LE(fields.startTime, 48);
  buf.writeBigInt64LE(fields.endTime, 56);
  buf.writeBigUInt64LE(fields.prizeLamports, 64);
  buf.writeBigUInt64LE(fields.gameCount, 72);
  buf[80] = fields.finalized ? 1 : 0;
  buf.writeBigUInt64LE(fields.prizeSnapshot, 81);
  Buffer.from(fields.merkleRoot).copy(buf, 89);
  buf[121] = fields.bump;
  return buf;
}

function encodePlayerProfileAccount(fields: {
  wallet: PublicKey;
  tournamentId: bigint;
  wins: bigint;
  totalGames: bigint;
  score: bigint;
  claimed: boolean;
  bump: number;
}): Buffer {
  const buf = Buffer.alloc(PLAYER_PROFILE_SPACE);
  PLAYER_PROFILE_DISCRIMINATOR.copy(buf, 0);
  fields.wallet.toBuffer().copy(buf, 8);
  buf.writeBigUInt64LE(fields.tournamentId, 40);
  buf.writeBigUInt64LE(fields.wins, 48);
  buf.writeBigUInt64LE(fields.totalGames, 56);
  buf.writeBigUInt64LE(fields.score, 64);
  buf[72] = fields.claimed ? 1 : 0;
  buf[73] = fields.bump;
  return buf;
}

function fakeAccountInfo(data: Buffer): AccountInfo<Buffer> {
  return {
    data,
    executable: false,
    lamports: 1_000_000,
    owner: new PublicKey(COORDINATION_GAME_PROGRAM_ID),
    rentEpoch: 0,
  };
}

function verifySolanaProof(
  wallet: string,
  amount: bigint,
  proof: string[],
  expectedRoot: string
): boolean {
  let current = leafFor(
    wallet,
    amount,
    (acct) => Buffer.from(new PublicKey(acct).toBytes()),
    encodeU64Le
  );
  for (const siblingHex of proof) {
    const sibling = Buffer.from(siblingHex.replace(/^0x/i, ""), "hex");
    current = hashNode(current, sibling);
  }
  const got = "0x" + Buffer.from(current).toString("hex");
  return got.toLowerCase() === expectedRoot.toLowerCase();
}

describe("scripts/finalize-season Solana restoration", () => {
  it("decodes Solana PlayerProfile and Tournament accounts and rejects malformed data", () => {
    const authority = Keypair.generate().publicKey;
    const wallet = Keypair.generate().publicKey;
    const root = Uint8Array.from({ length: 32 }, (_, i) => i + 1);

    const tournamentBuf = encodeTournamentAccount({
      tournamentId: 7n,
      authority,
      startTime: 1_700_000_000n,
      endTime: 1_700_600_000n,
      prizeLamports: 1_500_000_000n,
      gameCount: 42n,
      finalized: true,
      prizeSnapshot: 2_000_000_000n,
      merkleRoot: root,
      bump: 254,
    });
    const decodedTournament = decodeSolanaTournament(tournamentBuf);
    expect(decodedTournament).toEqual({
      tournamentId: 7n,
      authority: authority.toBase58(),
      startTime: 1_700_000_000n,
      endTime: 1_700_600_000n,
      prizeLamports: 1_500_000_000n,
      gameCount: 42n,
      finalized: true,
      prizeSnapshot: 2_000_000_000n,
      merkleRoot: "0x" + Buffer.from(root).toString("hex"),
      bump: 254,
    });

    const profileBuf = encodePlayerProfileAccount({
      wallet,
      tournamentId: 7n,
      wins: 9n,
      totalGames: 10n,
      score: 8n,
      claimed: false,
      bump: 251,
    });
    const decodedProfile = decodeSolanaPlayerProfile(profileBuf);
    expect(decodedProfile).toEqual({
      wallet: wallet.toBase58(),
      tournamentId: 7n,
      wins: 9n,
      totalGames: 10n,
      score: 8n,
      claimed: false,
      bump: 251,
    });

    // encodeBase58 agrees identically with PublicKey.toBase58()
    expect(encodeBase58(wallet.toBytes())).toBe(wallet.toBase58());

    // Rejects wrong discriminator, short buffers, and invalid boolean flags
    const badDisc = Buffer.from(profileBuf);
    badDisc[0] ^= 0xff;
    expect(() => decodeSolanaPlayerProfile(badDisc)).toThrow(/discriminator/i);
    expect(() => decodeSolanaPlayerProfile(profileBuf.subarray(0, 73))).toThrow(
      /too short/i
    );
    const badBool = Buffer.from(profileBuf);
    badBool[72] = 2;
    expect(() => decodeSolanaPlayerProfile(badBool)).toThrow(/bool/i);
  });

  it("readSolanaRecords enforces endTime < now, applies memcmp at offset 8+32, and sorts deterministically", async () => {
    const authority = Keypair.generate().publicKey;
    const w1 = new PublicKey("8MWWBuEBDyMgecKjCHmPZrdj1kuEPdJEsPm2CExeYGNK");
    const w2 = new PublicKey("2FBaHkvxL5gJ8rFxKpa87PeSvrHF5FG4489H3ofDVG2f");
    const tournamentId = 3n;
    const { tournamentPda } = await deriveSolanaTournamentPdas(tournamentId);

    const tournamentData = encodeTournamentAccount({
      tournamentId,
      authority,
      startTime: 1_700_000_000n,
      endTime: 1_700_500_000n,
      prizeLamports: 1_000_000_000n,
      gameCount: 25n,
      finalized: false,
      prizeSnapshot: 0n,
      merkleRoot: new Uint8Array(32),
      bump: 253,
    });

    let capturedConfig: GetProgramAccountsConfig | undefined;
    const mockConn: SolanaReadConnection = {
      async getAccountInfo(pk) {
        return pk.equals(tournamentPda)
          ? fakeAccountInfo(tournamentData)
          : null;
      },
      async getProgramAccounts(_prog, cfg) {
        capturedConfig =
          typeof cfg === "object"
            ? (cfg as GetProgramAccountsConfig)
            : undefined;
        // Return in reverse wallet order to verify deterministic sorting.
        return [
          {
            pubkey: Keypair.generate().publicKey,
            account: fakeAccountInfo(
              encodePlayerProfileAccount({
                wallet: w1,
                tournamentId,
                wins: 10n,
                totalGames: 10n,
                score: 10n,
                claimed: false,
                bump: 250,
              })
            ),
          },
          {
            pubkey: Keypair.generate().publicKey,
            account: fakeAccountInfo(
              encodePlayerProfileAccount({
                wallet: w2,
                tournamentId,
                wins: 6n,
                totalGames: 8n,
                score: 4n,
                claimed: false,
                bump: 249,
              })
            ),
          },
        ];
      },
    };

    // Active tournament (now <= endTime) throws unless allowActive is set.
    await expect(
      readSolanaRecords(tournamentId, {
        connection: mockConn,
        nowUnixSecs: 1_700_500_000,
      })
    ).rejects.toThrow(/has not ended/i);

    // allowActive bypasses cleanly for inspection / dry-run.
    const activeRead = await readSolanaRecords(tournamentId, {
      connection: mockConn,
      nowUnixSecs: 1_700_400_000,
      allowActive: true,
    });
    expect(activeRead.records).toHaveLength(2);

    // After endTime succeeds without allowActive and verifies memcmp filter at offset 8 + 32.
    const endedRead = await readSolanaRecords(tournamentId, {
      connection: mockConn,
      nowUnixSecs: 1_700_500_001,
    });
    expect(endedRead.pot).toBe(1_000_000_000n);
    expect(endedRead.tournamentPda).toBe(tournamentPda.toBase58());
    expect(endedRead.records.map((r) => r.account)).toEqual([
      w2.toBase58(),
      w1.toBase58(),
    ]);

    const expectedIdBuf = Buffer.alloc(8);
    expectedIdBuf.writeBigUInt64LE(tournamentId);
    expect(capturedConfig?.filters).toEqual([
      { dataSize: PLAYER_PROFILE_SPACE },
      {
        memcmp: {
          offset: 0,
          bytes: encodeBase58(PLAYER_PROFILE_DISCRIMINATOR),
        },
      },
      {
        memcmp: {
          offset: PLAYER_PROFILE_TOURNAMENT_ID_OFFSET,
          bytes: encodeBase58(expectedIdBuf),
        },
      },
    ]);
  });

  it("matches season-core.ts buildSeason and verifies live mainnet T1 Solana leaf/proof parity", () => {
    const t1Proofs = JSON.parse(
      readFileSync(join(__dirname, "tournament-1-proofs.json"), "utf8")
    ) as {
      merkle_root: string;
      claims: Array<{ wallet: string; amount: number; proof: string[] }>;
    };
    const expectedMainnetRoot = "0x" + t1Proofs.merkle_root;
    for (const claim of t1Proofs.claims) {
      expect(
        verifySolanaProof(
          claim.wallet,
          BigInt(claim.amount),
          claim.proof,
          expectedMainnetRoot
        )
      ).toBe(true);
    }

    const wA = "2FBaHkvxL5gJ8rFxKpa87PeSvrHF5FG4489H3ofDVG2f";
    const wB = "8MWWBuEBDyMgecKjCHmPZrdj1kuEPdJEsPm2CExeYGNK";
    const wIneligible = "76Y1MZraCjPwyHGjPW8eqgHsG3gP8XRcBkaYpm1Q9f1i";
    const records = [
      { account: wA, wins: 10n, games: 10n }, // score = 10
      { account: wB, wins: 8n, games: 10n }, // score = 6
      { account: wIneligible, wins: 4n, games: 4n }, // < 5 games, dropped
    ];
    const pot = 1_600_000_000n;
    const accountBytes = (acct: string) =>
      Buffer.from(new PublicKey(acct).toBytes());

    const result = buildSeason(records, pot, accountBytes, encodeU64Le);
    expect(result.entitlements).toHaveLength(2);
    expect(result.entitlements[0]!.amount).toBe(1_000_000_000n);
    expect(result.entitlements[1]!.amount).toBe(600_000_000n);
    expect(result.totalDistributed).toBe(1_600_000_000n);

    for (const ent of result.entitlements) {
      expect(
        verifySolanaProof(ent.account, ent.amount, ent.proof, result.root)
      ).toBe(true);
    }
  });

  it("submitSolanaFinalize skips idempotently when already finalized and confirms on-chain readback when finalizing", async () => {
    const authority = Keypair.generate();
    const tournamentId = 4n;
    const {
      programId,
      tournamentPda,
      tournamentFinalizationPda,
      globalConfigPda,
    } = await deriveSolanaTournamentPdas(tournamentId);
    const rootHex = "0x" + "ab".repeat(32);
    const rootBytes = Buffer.from("ab".repeat(32), "hex");

    // Verify instruction layout matches programs/coordination-game/src/instructions/finalize_tournament.rs
    const ix = await buildFinalizeTournamentInstruction({
      tournamentPda,
      tournamentFinalizationPda,
      globalConfigPda,
      authority: authority.publicKey,
      merkleRoot: rootHex,
      programId,
    });
    expect(ix.programId.equals(programId)).toBe(true);
    expect(ix.data.length).toBe(40);
    expect(
      ix.data.subarray(0, 8).equals(FINALIZE_TOURNAMENT_DISCRIMINATOR)
    ).toBe(true);
    expect(ix.data.subarray(8).equals(rootBytes)).toBe(true);
    const { SystemProgram } = await import("@solana/web3.js");
    expect(ix.keys).toEqual([
      { pubkey: tournamentPda, isSigner: false, isWritable: true },
      { pubkey: globalConfigPda, isSigner: false, isWritable: false },
      { pubkey: authority.publicKey, isSigner: true, isWritable: true },
      { pubkey: tournamentFinalizationPda, isSigner: false, isWritable: true },
      { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
    ]);

    // 1. Already finalized -> idempotent skip, sendAndConfirm is NOT called.
    const alreadyFinalizedData = encodeTournamentAccount({
      tournamentId,
      authority: authority.publicKey,
      startTime: 1_700_000_000n,
      endTime: 1_700_500_000n,
      prizeLamports: 500_000_000n,
      gameCount: 12n,
      finalized: true,
      prizeSnapshot: 900_000_000n,
      merkleRoot: rootBytes,
      bump: 252,
    });
    const sendSpy = vi.fn(async () => "5fakeSig");
    const skipRes = await submitSolanaFinalize(tournamentId, rootHex, {
      authorityKeypair: authority,
      connection: {
        getAccountInfo: async () => fakeAccountInfo(alreadyFinalizedData),
        getProgramAccounts: async () => [],
      },
      sendAndConfirm: sendSpy,
    });
    expect(skipRes).toEqual({
      skipped: true,
      merkleRoot: rootHex,
      prizeSnapshot: 900_000_000n,
    });
    expect(sendSpy).not.toHaveBeenCalled();

    // 2. Unfinalized -> sends tx, retries through 1 stale readback, confirms finalized state.
    const unfinalizedData = encodeTournamentAccount({
      tournamentId,
      authority: authority.publicKey,
      startTime: 1_700_000_000n,
      endTime: 1_700_500_000n,
      prizeLamports: 900_000_000n,
      gameCount: 12n,
      finalized: false,
      prizeSnapshot: 0n,
      merkleRoot: new Uint8Array(32),
      bump: 252,
    });
    let accountReads = 0;
    const submitRes = await submitSolanaFinalize(tournamentId, rootHex, {
      authorityKeypair: authority,
      retryDelayMs: 0,
      maxReadbackAttempts: 5,
      connection: {
        getAccountInfo: async () => {
          accountReads++;
          // Read 1: pre-check (unfinalized); Read 2: stale node; Read 3: finalized.
          return fakeAccountInfo(
            accountReads < 3 ? unfinalizedData : alreadyFinalizedData
          );
        },
        getProgramAccounts: async () => [],
      },
      sendAndConfirm: sendSpy,
    });
    expect(sendSpy).toHaveBeenCalledTimes(1);
    expect(submitRes).toEqual({
      skipped: false,
      signature: "5fakeSig",
      merkleRoot: rootHex,
      prizeSnapshot: 900_000_000n,
    });
  });

  it("writes the --dry-run proofs artifact for Solana without submitting on-chain", async () => {
    const tmpDir = mkdtempSync(join(tmpdir(), "finalize-season-test-"));
    try {
      const outPath = join(tmpDir, "season-solana-5-proofs.json");
      const authority = Keypair.generate().publicKey;
      const wA = new PublicKey("2FBaHkvxL5gJ8rFxKpa87PeSvrHF5FG4489H3ofDVG2f");
      const wB = new PublicKey("8MWWBuEBDyMgecKjCHmPZrdj1kuEPdJEsPm2CExeYGNK");
      const tournamentId = 5n;
      const { tournamentPda } = await deriveSolanaTournamentPdas(tournamentId);

      const mockConn: SolanaReadConnection = {
        async getAccountInfo(pk) {
          if (!pk.equals(tournamentPda)) return null;
          return fakeAccountInfo(
            encodeTournamentAccount({
              tournamentId,
              authority,
              startTime: 1_700_000_000n,
              endTime: 1_700_500_000n,
              prizeLamports: 1_000_000_000n,
              gameCount: 20n,
              finalized: false,
              prizeSnapshot: 0n,
              merkleRoot: new Uint8Array(32),
              bump: 255,
            })
          );
        },
        async getProgramAccounts() {
          return [
            {
              pubkey: Keypair.generate().publicKey,
              account: fakeAccountInfo(
                encodePlayerProfileAccount({
                  wallet: wA,
                  tournamentId,
                  wins: 9n,
                  totalGames: 10n,
                  score: 8n,
                  claimed: false,
                  bump: 254,
                })
              ),
            },
            {
              pubkey: Keypair.generate().publicKey,
              account: fakeAccountInfo(
                encodePlayerProfileAccount({
                  wallet: wB,
                  tournamentId,
                  wins: 5n,
                  totalGames: 5n,
                  score: 5n,
                  claimed: false,
                  bump: 253,
                })
              ),
            },
          ];
        },
      };

      const sendSpy = vi.fn(async () => "should-not-run");
      const args = parseArgs([
        "--chain",
        "solana",
        "--tournament",
        "5",
        "--dry-run",
        "--out",
        outPath,
      ]);
      const outcome = await runFinalizeSeason(args, {
        solanaRead: { connection: mockConn, nowUnixSecs: 1_700_500_100 },
        solanaSubmit: { connection: mockConn, sendAndConfirm: sendSpy },
      });

      expect(outcome.submitted).toBe(false);
      expect(sendSpy).not.toHaveBeenCalled();

      const written = JSON.parse(readFileSync(outPath, "utf8"));
      expect(written.chain).toBe("solana");
      expect(written.season).toBe("5");
      expect(written.potTotal).toBe("1000000000");
      expect(written.minGamesForPayout).toBe("5");
      expect(written.claims).toHaveLength(2);
      expect(written.root).toMatch(/^0x[0-9a-f]{64}$/);

      for (const claim of written.claims as Array<{
        account: string;
        amount: string;
        proof: string[];
      }>) {
        expect(
          verifySolanaProof(
            claim.account,
            BigInt(claim.amount),
            claim.proof,
            written.root
          )
        ).toBe(true);
      }
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });
});
