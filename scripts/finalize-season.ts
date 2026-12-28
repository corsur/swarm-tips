/**
 * Finalize a season on any chain.
 *
 *   npx tsx scripts/finalize-season.ts --chain base_sepolia --season 1
 *   npx tsx scripts/finalize-season.ts --chain solana --tournament 3 --dry-run
 *
 * Replaces the Solana-only `finalize-tournament.ts`. The rules (eligibility,
 * score, pot split, tree format) come from `season-core.ts` and are identical
 * everywhere; this file is ONLY the per-chain read and write:
 *
 *   read   Solana: PlayerProfile PDAs   EVM: the `records` mapping via eth_call
 *   write  Solana: finalize_tournament  EVM: finalizeSeason
 *
 * `--dry-run` computes and writes the proofs artifact without sending anything,
 * which is how you inspect a root before committing to it on-chain. A root is
 * immutable once published: `finalizeSeason` reverts if already finalized, and
 * so does Solana's `finalize_tournament`.
 */

import { keccak_256 } from "@noble/hashes/sha3.js";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import type {
  AccountInfo,
  Commitment,
  GetProgramAccountsConfig,
  Keypair,
  PublicKey,
  Transaction,
  TransactionInstruction,
} from "@solana/web3.js";
import {
  buildSeason,
  assertVectorParity,
  encodeU64Le,
  type PlayerRecord,
  type SeasonResult,
} from "./season-core";

export const COORDINATION_GAME_PROGRAM_ID =
  "2qqVk7kUqffnahiJpcQJCsSd8ErbEUgKTgCn1zYsw64P";
export const TOURNAMENT_SPACE = 122;
export const PLAYER_PROFILE_SPACE = 74;
export const PLAYER_PROFILE_TOURNAMENT_ID_OFFSET = 8 + 32;

const BASE58_ALPHABET =
  "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

export function encodeBase58(bytes: Uint8Array): string {
  let leadingZeros = 0;
  while (leadingZeros < bytes.length && bytes[leadingZeros] === 0) {
    leadingZeros++;
  }
  let num = 0n;
  for (const byte of bytes) {
    num = (num << 8n) | BigInt(byte);
  }
  const chars: string[] = [];
  while (num > 0n) {
    const rem = Number(num % 58n);
    chars.push(BASE58_ALPHABET[rem]!);
    num /= 58n;
  }
  return "1".repeat(leadingZeros) + chars.reverse().join("");
}

export function anchorDiscriminator(
  namespace: "account" | "global",
  name: string
): Buffer {
  return createHash("sha256")
    .update(`${namespace}:${name}`)
    .digest()
    .subarray(0, 8);
}

export const TOURNAMENT_DISCRIMINATOR = anchorDiscriminator(
  "account",
  "Tournament"
);
export const PLAYER_PROFILE_DISCRIMINATOR = anchorDiscriminator(
  "account",
  "PlayerProfile"
);
export const FINALIZE_TOURNAMENT_DISCRIMINATOR = anchorDiscriminator(
  "global",
  "finalize_tournament"
);

export interface DecodedSolanaTournament {
  tournamentId: bigint;
  authority: string;
  startTime: bigint;
  endTime: bigint;
  prizeLamports: bigint;
  gameCount: bigint;
  finalized: boolean;
  prizeSnapshot: bigint;
  merkleRoot: string;
  bump: number;
}

export interface DecodedSolanaPlayerProfile {
  wallet: string;
  tournamentId: bigint;
  wins: bigint;
  totalGames: bigint;
  score: bigint;
  claimed: boolean;
  bump: number;
}

export interface SolanaReadConnection {
  getAccountInfo(
    publicKey: PublicKey,
    commitmentOrConfig?: Commitment
  ): Promise<AccountInfo<Buffer> | null>;
  getProgramAccounts(
    programId: PublicKey,
    configOrCommitment?: GetProgramAccountsConfig | Commitment
  ): Promise<
    ReadonlyArray<{ pubkey: PublicKey; account: AccountInfo<Buffer> }>
  >;
}

export interface SolanaReadOptions {
  rpcUrl?: string;
  programId?: string;
  allowActive?: boolean;
  nowUnixSecs?: number;
  connection?: SolanaReadConnection;
}

export interface SolanaRecordsResult {
  records: PlayerRecord[];
  pot: bigint;
  tournament: DecodedSolanaTournament;
  tournamentPda: string;
}

export interface SolanaSubmitOptions {
  rpcUrl?: string;
  programId?: string;
  keypairPath?: string;
  authorityKeypair?: Keypair;
  connection?: SolanaReadConnection;
  sendAndConfirm?: (tx: Transaction, signers: Keypair[]) => Promise<string>;
  retryDelayMs?: number;
  maxReadbackAttempts?: number;
}

export interface SolanaSubmitResult {
  skipped: boolean;
  signature?: string;
  merkleRoot: string;
  prizeSnapshot: bigint;
}

export interface EvmSubmitResult {
  skipped: boolean;
  hash?: `0x${string}`;
  merkleRoot: string;
  prizeWei: bigint;
}

export interface SeasonArtifact {
  chain: string;
  season: string;
  root: string;
  potTotal: string;
  totalDistributed: string;
  minGamesForPayout: string;
  zeroScored: string[];
  zeroAmount: string[];
  claims: Array<{
    account: string;
    score: string;
    amount: string;
    proof: string[];
  }>;
}

interface Args {
  chain: string;
  season: bigint;
  dryRun: boolean;
  allowActive: boolean;
  outPath?: string;
  rpc?: string;
  programId?: string;
  keypairPath?: string;
  contract?: string;
  players?: string[];
}

export function parseArgs(argv: string[] = process.argv.slice(2)): Args {
  const get = (k: string) => {
    const i = argv.indexOf(`--${k}`);
    return i === -1 ? undefined : argv[i + 1];
  };
  const chain = get("chain");
  if (!chain)
    throw new Error(
      "--chain is required (solana | devnet | base_sepolia | base | ethereum | anvil | foundry)"
    );
  const season = get("season") ?? get("tournament");
  if (!season)
    throw new Error("--season (or --tournament for Solana) is required");
  const rawPlayers = get("players");
  return {
    chain,
    season: BigInt(season),
    dryRun: argv.includes("--dry-run"),
    allowActive: argv.includes("--allow-active"),
    outPath: get("out"),
    rpc: get("rpc"),
    programId: get("program-id"),
    keypairPath: get("keypair"),
    contract: get("contract"),
    players: rawPlayers
      ? rawPlayers
          .split(",")
          .map((x) => x.trim())
          .filter(Boolean)
      : undefined,
  };
}

const EVM_ADDRESS_RE = /^0x[0-9a-fA-F]{40}$/;
const EVM_ZERO_ADDRESS = "0x0000000000000000000000000000000000000000";

export function validateEvmAddress(raw: string, label: string): string {
  const trimmed = raw.trim();
  if (!EVM_ADDRESS_RE.test(trimmed)) {
    throw new Error(
      `Invalid ${label} EVM address "${raw}" (expected 0x-prefixed 40 hex chars)`
    );
  }
  const normalized = trimmed.toLowerCase();
  if (normalized === EVM_ZERO_ADDRESS) {
    throw new Error(`Invalid ${label} EVM address: zero address is forbidden`);
  }
  return normalized;
}

export function normalizeAndValidateEvmPlayers(rawPlayers: string[]): string[] {
  const seen = new Set<string>();
  const unique: string[] = [];
  for (const raw of rawPlayers) {
    const trimmed = raw.trim();
    if (!trimmed) continue;
    const normalized = validateEvmAddress(trimmed, "--players");
    if (!seen.has(normalized)) {
      seen.add(normalized);
      unique.push(normalized);
    }
  }
  if (unique.length === 0) {
    throw new Error(
      "--players is required for an EVM season: pass the comma-separated addresses to " +
        "score. A partial set produces a tree that silently omits claimants, so this " +
        "script will not guess it."
    );
  }
  return unique;
}

function u64LeBuffer(value: bigint): Buffer {
  if (value < 0n || value > 0xffffffffffffffffn) {
    throw new Error(`u64 value out of range: ${value}`);
  }
  const buf = Buffer.alloc(8);
  buf.writeBigUInt64LE(value);
  return buf;
}

function parseRootHexBytes(root: string): Buffer {
  const clean = root.trim().replace(/^0x/i, "");
  if (!/^[0-9a-fA-F]{64}$/.test(clean)) {
    throw new Error(
      `Invalid 32-byte merkle root "${root}" (expected 64 hex chars)`
    );
  }
  return Buffer.from(clean, "hex");
}

/**
 * Decode a Solana `coordination-game` `Tournament` account buffer.
 * Mirrors `programs/coordination-game/src/state/tournament.rs`.
 */
export function decodeSolanaTournament(
  raw: Uint8Array
): DecodedSolanaTournament {
  const data = Buffer.from(raw);
  if (data.length < TOURNAMENT_SPACE) {
    throw new Error(
      `Tournament account data too short: got ${data.length} bytes, expected >= ${TOURNAMENT_SPACE}`
    );
  }
  if (!data.subarray(0, 8).equals(TOURNAMENT_DISCRIMINATOR)) {
    throw new Error(
      `Invalid Tournament account discriminator: got 0x${data
        .subarray(0, 8)
        .toString("hex")}`
    );
  }
  const tournamentId = data.readBigUInt64LE(8);
  const authority = encodeBase58(data.subarray(16, 48));
  const startTime = data.readBigInt64LE(48);
  const endTime = data.readBigInt64LE(56);
  const prizeLamports = data.readBigUInt64LE(64);
  const gameCount = data.readBigUInt64LE(72);
  const finalizedByte = data[80]!;
  if (finalizedByte !== 0 && finalizedByte !== 1) {
    throw new Error(`Invalid Tournament finalized bool byte: ${finalizedByte}`);
  }
  const finalized = finalizedByte === 1;
  const prizeSnapshot = data.readBigUInt64LE(81);
  const merkleRoot = "0x" + data.subarray(89, 121).toString("hex");
  const bump = data[121]!;
  return {
    tournamentId,
    authority,
    startTime,
    endTime,
    prizeLamports,
    gameCount,
    finalized,
    prizeSnapshot,
    merkleRoot,
    bump,
  };
}

/**
 * Decode a Solana `coordination-game` `PlayerProfile` account buffer.
 * Mirrors `programs/coordination-game/src/state/player.rs`.
 */
export function decodeSolanaPlayerProfile(
  raw: Uint8Array
): DecodedSolanaPlayerProfile {
  const data = Buffer.from(raw);
  if (data.length < PLAYER_PROFILE_SPACE) {
    throw new Error(
      `PlayerProfile account data too short: got ${data.length} bytes, expected >= ${PLAYER_PROFILE_SPACE}`
    );
  }
  if (!data.subarray(0, 8).equals(PLAYER_PROFILE_DISCRIMINATOR)) {
    throw new Error(
      `Invalid PlayerProfile account discriminator: got 0x${data
        .subarray(0, 8)
        .toString("hex")}`
    );
  }
  const wallet = encodeBase58(data.subarray(8, 40));
  const tournamentId = data.readBigUInt64LE(40);
  const wins = data.readBigUInt64LE(48);
  const totalGames = data.readBigUInt64LE(56);
  const score = data.readBigUInt64LE(64);
  const claimedByte = data[72]!;
  if (claimedByte !== 0 && claimedByte !== 1) {
    throw new Error(`Invalid PlayerProfile claimed bool byte: ${claimedByte}`);
  }
  const claimed = claimedByte === 1;
  const bump = data[73]!;
  return {
    wallet,
    tournamentId,
    wins,
    totalGames,
    score,
    claimed,
    bump,
  };
}

export async function deriveSolanaTournamentPdas(
  tournamentId: bigint,
  programIdStr: string = process.env.COORDINATION_GAME_PROGRAM_ID ??
    COORDINATION_GAME_PROGRAM_ID
): Promise<{
  programId: PublicKey;
  tournamentPda: PublicKey;
  tournamentFinalizationPda: PublicKey;
  globalConfigPda: PublicKey;
}> {
  const { PublicKey } = await import("@solana/web3.js");
  const programId = new PublicKey(programIdStr);
  const idBuf = u64LeBuffer(tournamentId);
  const [tournamentPda] = PublicKey.findProgramAddressSync(
    [Buffer.from("tournament"), idBuf],
    programId
  );
  const [tournamentFinalizationPda] = PublicKey.findProgramAddressSync(
    [Buffer.from("tournament_finalization"), idBuf],
    programId
  );
  const [globalConfigPda] = PublicKey.findProgramAddressSync(
    [Buffer.from("global_config")],
    programId
  );
  return {
    programId,
    tournamentPda,
    tournamentFinalizationPda,
    globalConfigPda,
  };
}

/**
 * Build the `coordination-game::finalize_tournament([u8; 32])` Anchor
 * instruction using pure `@solana/web3.js` (no IDL build artifact required).
 * Matches `FinalizeTournament<'info>` including trailing companion PDA
 * `tournament_finalization` + `system_program` (`CHAIN-10`).
 */
export async function buildFinalizeTournamentInstruction(params: {
  tournamentPda: PublicKey;
  tournamentFinalizationPda: PublicKey;
  globalConfigPda: PublicKey;
  authority: PublicKey;
  merkleRoot: string;
  programId?: PublicKey;
}): Promise<TransactionInstruction> {
  const { PublicKey, SystemProgram, TransactionInstruction } = await import(
    "@solana/web3.js"
  );
  const programId =
    params.programId ?? new PublicKey(COORDINATION_GAME_PROGRAM_ID);
  const rootBytes = parseRootHexBytes(params.merkleRoot);
  const data = Buffer.concat([FINALIZE_TOURNAMENT_DISCRIMINATOR, rootBytes]);
  return new TransactionInstruction({
    programId,
    keys: [
      { pubkey: params.tournamentPda, isSigner: false, isWritable: true },
      { pubkey: params.globalConfigPda, isSigner: false, isWritable: false },
      { pubkey: params.authority, isSigner: true, isWritable: true },
      {
        pubkey: params.tournamentFinalizationPda,
        isSigner: false,
        isWritable: true,
      },
      {
        pubkey: SystemProgram.programId,
        isSigner: false,
        isWritable: false,
      },
    ],
    data,
  });
}

function defaultSolanaRpcUrl(chain: string): string {
  const envRpc = (
    process.env.SOLANA_RPC_URL ??
    process.env.ANCHOR_PROVIDER_URL ??
    ""
  ).trim();
  if (envRpc) return envRpc;
  return chain === "devnet"
    ? "https://api.devnet.solana.com"
    : "https://api.mainnet-beta.solana.com";
}

function loadSolanaKeypair(explicitPath?: string): Promise<Keypair> {
  return import("@solana/web3.js").then(({ Keypair }) => {
    const keypairPath =
      explicitPath ??
      process.env.ANCHOR_WALLET ??
      process.env.SWARM_SOLANA_KEYPAIR_PATH ??
      join(homedir(), ".config", "solana", "id.json");
    const raw = JSON.parse(readFileSync(keypairPath, "utf8")) as number[];
    if (!Array.isArray(raw) || raw.length !== 64) {
      throw new Error(
        `Invalid Solana keypair file at "${keypairPath}" (expected 64-byte JSON array)`
      );
    }
    return Keypair.fromSecretKey(Uint8Array.from(raw));
  });
}

/**
 * EVM: read each player's season record straight from the on-chain `records`
 * mapping.
 *
 * DELIBERATELY NOT an eth_getLogs scan. Both public RPCs cap the range (Base at
 * 10k blocks; some Ethereum nodes demand archive access), so a naive scan
 * returns a PARTIAL player set, and the resulting tree silently omits people —
 * they cannot claim and nothing looks wrong. Reading the mapping for an
 * explicit player set is exact: a wrong address yields games=0 and is dropped
 * by the eligibility filter, which is a visible no-op rather than a silent
 * omission.
 */
async function readEvmRecords(
  rpc: string,
  contract: string,
  season: bigint,
  players: string[]
): Promise<{ records: PlayerRecord[]; pot: bigint }> {
  const validContract = validateEvmAddress(contract, "--contract");
  const uniquePlayers = normalizeAndValidateEvmPlayers(players);
  const call = async (data: string) => {
    const r = await fetch(rpc, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "eth_call",
        params: [{ to: validContract, data }, "latest"],
      }),
    });
    const j: any = await r.json();
    if (j.error)
      throw new Error(
        `eth_call failed: ${JSON.stringify(j.error).slice(0, 140)}`
      );
    return j.result as string;
  };
  const pad = (h: string) => h.replace(/^0x/, "").padStart(64, "0");

  // records(uint256,address) -> (uint64 wins, uint64 games, bool claimed)
  const RECORDS_SEL = keccakSelector("records(uint256,address)");
  const records: PlayerRecord[] = [];
  for (const p of uniquePlayers) {
    const out = await call(RECORDS_SEL + pad(season.toString(16)) + pad(p));
    const body = out.replace(/^0x/, "");
    records.push({
      account: p,
      wins: BigInt("0x" + body.slice(0, 64)),
      games: BigInt("0x" + body.slice(64, 128)),
    });
  }

  // The pot is what THIS season accrued, not the contract balance - a season
  // must never promise another season's money.
  // seasons(uint256) -> (start,end,finalized,root,accrued,prize,remaining)
  const seasonOut = await call(
    keccakSelector("seasons(uint256)") + pad(season.toString(16))
  );
  const sb = seasonOut.replace(/^0x/, "");
  const pot = BigInt("0x" + sb.slice(4 * 64, 5 * 64));

  return { records, pot };
}

/** 4-byte selector for a Solidity signature. */
function keccakSelector(sig: string): string {
  return (
    "0x" +
    Buffer.from(keccak_256(Buffer.from(sig, "utf8")))
      .toString("hex")
      .slice(0, 8)
  );
}

/**
 * Solana: fetch the `Tournament` PDA `["tournament", u64_le]`, check that
 * `endTime < now` (unless `allowActive` is set), and scan all `PlayerProfile`
 * PDAs for `tournamentId` via `getProgramAccounts` `memcmp` at offset `8 + 32`.
 */
export async function readSolanaRecords(
  tournamentId: bigint,
  opts: SolanaReadOptions = {}
): Promise<SolanaRecordsResult> {
  const { Connection } = await import("@solana/web3.js");
  const { programId, tournamentPda } = await deriveSolanaTournamentPdas(
    tournamentId,
    opts.programId
  );
  const connection: SolanaReadConnection =
    opts.connection ??
    new Connection(opts.rpcUrl ?? defaultSolanaRpcUrl("solana"), "confirmed");

  const tournamentInfo = await connection.getAccountInfo(
    tournamentPda,
    "confirmed"
  );
  if (!tournamentInfo) {
    throw new Error(
      `Solana Tournament PDA ${tournamentPda.toBase58()} not found for tournament ${tournamentId}`
    );
  }
  const tournament = decodeSolanaTournament(tournamentInfo.data);
  if (tournament.tournamentId !== tournamentId) {
    throw new Error(
      `Tournament PDA ${tournamentPda.toBase58()} has tournament_id=${
        tournament.tournamentId
      }, expected ${tournamentId}`
    );
  }

  const now = BigInt(opts.nowUnixSecs ?? Math.floor(Date.now() / 1000));
  if (tournament.endTime >= now && !opts.allowActive) {
    throw new Error(
      `Tournament ${tournamentId} has not ended (end_time=${tournament.endTime}, now=${now}). ` +
        `Pass --dry-run or --allow-active to inspect before end_time.`
    );
  }

  const idBytesBase58 = encodeBase58(u64LeBuffer(tournamentId));
  const discBase58 = encodeBase58(PLAYER_PROFILE_DISCRIMINATOR);
  const rawAccounts = await connection.getProgramAccounts(programId, {
    commitment: "confirmed",
    filters: [
      { dataSize: PLAYER_PROFILE_SPACE },
      { memcmp: { offset: 0, bytes: discBase58 } },
      {
        memcmp: {
          offset: PLAYER_PROFILE_TOURNAMENT_ID_OFFSET,
          bytes: idBytesBase58,
        },
      },
    ],
  });

  const decodedProfiles = rawAccounts.map((entry) => {
    const profile = decodeSolanaPlayerProfile(entry.account.data);
    if (profile.tournamentId !== tournamentId) {
      throw new Error(
        `PlayerProfile ${entry.pubkey.toBase58()} has tournament_id=${
          profile.tournamentId
        }, expected ${tournamentId}`
      );
    }
    return profile;
  });

  // Canonical deterministic wallet order so proofs are reproducible regardless
  // of RPC `getProgramAccounts` ordering.
  decodedProfiles.sort((a, b) =>
    a.wallet < b.wallet ? -1 : a.wallet > b.wallet ? 1 : 0
  );

  const records: PlayerRecord[] = decodedProfiles.map((p) => ({
    account: p.wallet,
    wins: p.wins,
    games: p.totalGames,
  }));

  // Once finalized, `claim_reward` draws down `prize_lamports`, while
  // `prize_snapshot` preserves the original pool locked at finalization.
  const pot =
    tournament.finalized && tournament.prizeSnapshot > 0n
      ? tournament.prizeSnapshot
      : tournament.prizeLamports;

  return {
    records,
    pot,
    tournament,
    tournamentPda: tournamentPda.toBase58(),
  };
}

/**
 * Publish the computed Merkle root to Solana via `finalize_tournament([u8; 32])`.
 *
 * Idempotent: if `tournament.finalized === true`, skips the on-chain call and
 * returns the already-committed `merkleRoot` and `prizeSnapshot`. Otherwise
 * sends `finalize_tournament`, waits for confirmation, and reads back the
 * `Tournament` PDA to verify `merkleRoot` and `prizeSnapshot`.
 */
export async function submitSolanaFinalize(
  tournamentId: bigint,
  root: string,
  opts: SolanaSubmitOptions = {}
): Promise<SolanaSubmitResult> {
  const { Connection, Transaction, sendAndConfirmTransaction } = await import(
    "@solana/web3.js"
  );
  const rootBytes = parseRootHexBytes(root);
  const normalizedRoot = "0x" + rootBytes.toString("hex");
  const {
    programId,
    tournamentPda,
    tournamentFinalizationPda,
    globalConfigPda,
  } = await deriveSolanaTournamentPdas(tournamentId, opts.programId);

  const connection: SolanaReadConnection =
    opts.connection ??
    new Connection(opts.rpcUrl ?? defaultSolanaRpcUrl("solana"), "confirmed");

  const existingInfo = await connection.getAccountInfo(
    tournamentPda,
    "confirmed"
  );
  if (!existingInfo) {
    throw new Error(
      `Solana Tournament PDA ${tournamentPda.toBase58()} not found for tournament ${tournamentId}`
    );
  }
  const existing = decodeSolanaTournament(existingInfo.data);
  if (existing.finalized) {
    if (existing.merkleRoot.toLowerCase() !== normalizedRoot) {
      console.warn(
        `warning: tournament ${tournamentId} is already finalized on-chain with root ${existing.merkleRoot} (computed ${normalizedRoot})`
      );
    }
    console.log(
      `tournament ${tournamentId} already finalized on-chain (merkle_root=${existing.merkleRoot}, prize_snapshot=${existing.prizeSnapshot}) — skipping submit.`
    );
    return {
      skipped: true,
      merkleRoot: existing.merkleRoot,
      prizeSnapshot: existing.prizeSnapshot,
    };
  }

  const authority =
    opts.authorityKeypair ?? (await loadSolanaKeypair(opts.keypairPath));
  const ix = await buildFinalizeTournamentInstruction({
    tournamentPda,
    tournamentFinalizationPda,
    globalConfigPda,
    authority: authority.publicKey,
    merkleRoot: normalizedRoot,
    programId,
  });
  const tx = new Transaction().add(ix);

  console.log(
    `submitting finalize_tournament(${tournamentId}, ${normalizedRoot}) as ${authority.publicKey.toBase58()}`
  );
  const signature = opts.sendAndConfirm
    ? await opts.sendAndConfirm(tx, [authority])
    : await sendAndConfirmTransaction(
        connection as InstanceType<typeof Connection>,
        tx,
        [authority],
        { commitment: "confirmed" }
      );
  console.log(`  tx confirmed: ${signature}`);

  const maxAttempts = opts.maxReadbackAttempts ?? 20;
  const retryDelayMs = opts.retryDelayMs ?? 2000;
  for (let attempt = 0; attempt < maxAttempts; attempt++) {
    const afterInfo = await connection.getAccountInfo(
      tournamentPda,
      "confirmed"
    );
    if (afterInfo) {
      const after = decodeSolanaTournament(afterInfo.data);
      if (
        after.finalized &&
        after.merkleRoot.toLowerCase() === normalizedRoot
      ) {
        console.log(
          `  finalized: merkle_root=${after.merkleRoot} prize_snapshot=${after.prizeSnapshot}`
        );
        return {
          skipped: false,
          signature,
          merkleRoot: after.merkleRoot,
          prizeSnapshot: after.prizeSnapshot,
        };
      }
      if (attempt === maxAttempts - 1) {
        throw new Error(
          `Solana readback mismatch after finalize_tournament(${signature}): ` +
            `finalized=${after.finalized}, merkle_root=${after.merkleRoot}, expected=${normalizedRoot}`
        );
      }
    } else if (attempt === maxAttempts - 1) {
      throw new Error(
        `Solana Tournament PDA ${tournamentPda.toBase58()} disappeared after finalize_tournament(${signature})`
      );
    }
    if (retryDelayMs > 0) {
      await new Promise((r) => setTimeout(r, retryDelayMs));
    }
  }
  throw new Error(
    `Solana readback exhausted (${maxAttempts} attempts) for tournament ${tournamentId}`
  );
}

export async function resolveViemChain(chainName: string, rpc?: string) {
  const { base, baseSepolia, foundry, mainnet, sepolia } = await import(
    "viem/chains"
  );
  switch (chainName) {
    case "base":
      return base;
    case "base_sepolia":
    case "base-sepolia":
      return baseSepolia;
    case "ethereum":
    case "mainnet":
      return mainnet;
    case "ethereum_sepolia":
    case "ethereum-sepolia":
    case "sepolia":
      return sepolia;
    case "anvil":
    case "foundry": {
      if (!rpc) return foundry;
      let chainId: number = foundry.id;
      try {
        const res = await fetch(rpc, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            jsonrpc: "2.0",
            id: 1,
            method: "eth_chainId",
            params: [],
          }),
        });
        const json = (await res.json()) as { result?: string };
        if (
          typeof json.result === "string" &&
          /^0x[0-9a-fA-F]+$/.test(json.result)
        ) {
          const parsed = Number.parseInt(json.result, 16);
          if (Number.isSafeInteger(parsed) && parsed > 0) {
            chainId = parsed;
          }
        }
      } catch {
        // Fall back to foundry.id (31337) when probing offline or before RPC startup.
      }
      return {
        ...foundry,
        id: chainId,
        name: chainName === "anvil" ? "Anvil" : foundry.name,
        rpcUrls: {
          default: { http: [rpc] },
        },
      };
    }
    default:
      throw new Error(
        `Unsupported EVM chain "${chainName}" (expected base | base_sepolia | ethereum | ethereum_sepolia | anvil | foundry)`
      );
  }
}

/**
 * Publish the root on-chain. A root is IMMUTABLE once published — finalizeSeason
 * reverts if the season is already finalized — so this runs only after the
 * artifact above has been written and can be inspected.
 *
 * Idempotent: if `seasons(season).finalized === true`, skips submitting on-chain
 * and returns `{ skipped: true, merkleRoot, prizeWei }` (mirroring
 * `submitSolanaFinalize`).
 *
 * `totalWei` is the sum actually distributed, never the pot: the split truncates
 * and a season must not promise more than it holds. The contract enforces the
 * same bound (`totalWei > accruedWei` reverts), so a mismatch here fails loudly
 * rather than stranding a claimant.
 */
async function submitEvmFinalize(
  chainName: string,
  rpc: string,
  contract: string,
  season: bigint,
  root: string,
  totalWei: bigint
): Promise<EvmSubmitResult> {
  const { createWalletClient, createPublicClient, http } = await import("viem");
  const { privateKeyToAccount } = await import("viem/accounts");
  const viemChain = await resolveViemChain(chainName, rpc);

  const abi = [
    {
      type: "function",
      name: "finalizeSeason",
      stateMutability: "nonpayable",
      inputs: [
        { name: "seasonId", type: "uint256" },
        { name: "root", type: "bytes32" },
        { name: "totalWei", type: "uint256" },
      ],
      outputs: [],
    },
    {
      type: "function",
      name: "seasons",
      stateMutability: "view",
      inputs: [{ name: "seasonId", type: "uint256" }],
      outputs: [
        { name: "startTime", type: "uint64" },
        { name: "endTime", type: "uint64" },
        { name: "finalized", type: "bool" },
        { name: "root", type: "bytes32" },
        { name: "accruedWei", type: "uint256" },
        { name: "prizeWei", type: "uint256" },
        { name: "remainingWei", type: "uint256" },
      ],
    },
  ] as const;

  const pub = createPublicClient({ chain: viemChain, transport: http(rpc) });
  const existing = (await pub.readContract({
    address: contract as `0x${string}`,
    abi,
    functionName: "seasons",
    args: [season],
    authorizationList: undefined,
  })) as readonly unknown[];
  if (Boolean(existing[2])) {
    const existingRoot = String(existing[3]);
    const existingPrize = BigInt(String(existing[5]));
    if (existingRoot.toLowerCase() !== root.toLowerCase()) {
      console.warn(
        `warning: season ${season} is already finalized on-chain with root ${existingRoot} (computed ${root})`
      );
    }
    console.log(
      `season ${season} already finalized on-chain (root=${existingRoot}, prizeWei=${existingPrize}) — skipping submit.`
    );
    return {
      skipped: true,
      merkleRoot: existingRoot,
      prizeWei: existingPrize,
    };
  }

  const raw = process.env.OWNER_KEY;
  if (!raw) throw new Error("OWNER_KEY is required to sign finalizeSeason");
  const owner = privateKeyToAccount(
    (raw.trim().startsWith("0x")
      ? raw.trim()
      : `0x${raw.trim()}`) as `0x${string}`
  );

  const wallet = createWalletClient({
    account: owner,
    chain: viemChain,
    transport: http(rpc),
  });

  console.log(
    `submitting finalizeSeason(${season}, ${root}, ${totalWei}) on ${viemChain.name} as ${owner.address}`
  );
  const hash = await wallet.writeContract({
    address: contract as `0x${string}`,
    abi,
    functionName: "finalizeSeason",
    args: [season, root as `0x${string}`, totalWei],
    // Explicit even though the client already carries it: viem only infers the
    // chain away when the account generic is narrowed, and `owner` here is a
    // plain Account, so the parameter type still demands it.
    chain: viemChain,
    account: owner,
  });
  const rcpt = await pub.waitForTransactionReceipt({ hash });
  if (rcpt.status !== "success")
    throw new Error(`finalizeSeason reverted (${hash})`);

  // Read the CHAIN back: a receipt says the tx executed, not that the root the
  // claimants will prove against is the one we just computed.
  //
  // RETRIED, because a receipt does not mean the node serving this read has the
  // block: the first attempt here returned a ZERO root for a season that was in
  // fact finalized, which would have reported a false failure on a good publish.
  for (let i = 0; ; i++) {
    const s = (await pub.readContract({
      address: contract as `0x${string}`,
      abi,
      functionName: "seasons",
      args: [season],
      // viem 2.52 builds ReadContractParameters as
      //   Pick<CallParameters, 'account' | 'authorizationList' | ...>
      // and Pick preserves requiredness, so `authorizationList` is demanded even
      // on a plain `view` call. Passing it explicitly undefined satisfies the
      // type and is a no-op at runtime (viem forwards it to `call`, which
      // ignores an absent list). Remove when viem makes the field optional.
      authorizationList: undefined,
    })) as readonly unknown[];
    if (String(s[3]).toLowerCase() === root.toLowerCase()) {
      const prizeWei = BigInt(String(s[5]));
      console.log(
        `  finalized: root on-chain matches, prizeWei ${String(prizeWei)}`
      );
      return {
        skipped: false,
        hash,
        merkleRoot: String(s[3]),
        prizeWei,
      };
    }
    if (i >= 20)
      throw new Error(`on-chain root ${String(s[3])} != computed ${root}`);
    await new Promise((r) => setTimeout(r, 3000));
  }
}

export function formatSeasonArtifact(params: {
  chain: string;
  season: bigint;
  pot: bigint;
  minGames: bigint;
  result: SeasonResult;
}): SeasonArtifact {
  return {
    chain: params.chain,
    season: params.season.toString(),
    root: params.result.root,
    potTotal: params.pot.toString(),
    totalDistributed: params.result.totalDistributed.toString(),
    minGamesForPayout: params.minGames.toString(),
    zeroScored: params.result.zeroScored,
    zeroAmount: params.result.zeroAmount,
    claims: params.result.entitlements.map((e) => ({
      account: e.account,
      score: e.score.toString(),
      amount: e.amount.toString(),
      proof: e.proof,
    })),
  };
}

export async function runFinalizeSeason(
  args: Args,
  deps?: {
    solanaRead?: SolanaReadOptions;
    solanaSubmit?: SolanaSubmitOptions;
  }
): Promise<{
  artifactPath: string;
  artifact: SeasonArtifact;
  result: SeasonResult;
  submitted: boolean;
  solanaSubmitResult?: SolanaSubmitResult;
  evmSubmitResult?: EvmSubmitResult;
}> {
  // Fail before touching a chain if this script has drifted from the contracts.
  const { minGames } = assertVectorParity();
  console.log(`vector parity OK (minGames=${minGames})`);

  const isSolana = args.chain === "solana" || args.chain === "devnet";
  const defaultEvmRpc = isSolana
    ? undefined
    : (await resolveViemChain(args.chain, args.rpc)).rpcUrls.default.http[0];
  const evmRpc = args.rpc ?? defaultEvmRpc ?? "https://sepolia.base.org";
  const solanaRpc = args.rpc ?? defaultSolanaRpcUrl(args.chain);

  const { records, pot } = isSolana
    ? await readSolanaRecords(args.season, {
        rpcUrl: solanaRpc,
        programId: args.programId,
        allowActive: args.dryRun || args.allowActive,
        ...deps?.solanaRead,
      })
    : await readEvmRecords(
        evmRpc,
        args.contract ??
          (() => {
            throw new Error("--contract is required for an EVM season");
          })(),
        args.season,
        args.players ?? []
      );

  const { PublicKey } = await import("@solana/web3.js");
  const accountBytes = isSolana
    ? (acct: string) => Buffer.from(new PublicKey(acct).toBytes())
    : (acct: string) => Buffer.from(acct.replace(/^0x/, ""), "hex");

  const result = isSolana
    ? buildSeason(records, pot, accountBytes, encodeU64Le)
    : buildSeason(records, pot, accountBytes);

  const artifact = formatSeasonArtifact({
    chain: args.chain,
    season: args.season,
    pot,
    minGames,
    result,
  });
  const artifactPath =
    args.outPath ??
    join(__dirname, `season-${args.chain}-${args.season}-proofs.json`);
  writeFileSync(artifactPath, JSON.stringify(artifact, null, 2) + "\n");
  console.log(`wrote ${artifactPath}`);
  console.log(`  root        ${result.root}`);
  console.log(`  distributed ${result.totalDistributed} of ${pot}`);
  console.log(
    `  claimants   ${result.entitlements.length} (${result.zeroScored.length} eligible but zero-scored, ${result.zeroAmount.length} truncated to 0)`
  );

  if (args.dryRun) {
    console.log(
      "\n--dry-run: nothing sent. A published root is IMMUTABLE, so review the artifact first."
    );
    return { artifactPath, artifact, result, submitted: false };
  }

  if (isSolana) {
    const solanaSubmitResult = await submitSolanaFinalize(
      args.season,
      result.root,
      {
        rpcUrl: solanaRpc,
        programId: args.programId,
        keypairPath: args.keypairPath,
        ...deps?.solanaSubmit,
      }
    );
    return {
      artifactPath,
      artifact,
      result,
      submitted: !solanaSubmitResult.skipped,
      solanaSubmitResult,
    };
  }

  const evmSubmitResult = await submitEvmFinalize(
    args.chain,
    evmRpc,
    args.contract!,
    args.season,
    result.root,
    result.totalDistributed
  );
  return {
    artifactPath,
    artifact,
    result,
    submitted: !evmSubmitResult.skipped,
    evmSubmitResult,
  };
}

async function main() {
  const args = parseArgs();
  await runFinalizeSeason(args);
}

const isDirectRun =
  process.argv[1]?.endsWith("finalize-season.ts") ||
  process.argv[1]?.endsWith("finalize-season");

if (isDirectRun) {
  main().catch((e) => {
    console.error(String(e instanceof Error ? e.message : e));
    process.exit(1);
  });
}
