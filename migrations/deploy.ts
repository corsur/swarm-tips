// Post-deploy migration script. Anchor runs this automatically after
// `anchor deploy`. All operations here are idempotent — safe to run on
// upgrades as well as fresh deployments.
//
// Safety guardrail:
//   - Refuses to execute against Solana Mainnet RPC (by URL or genesis hash)
//     unless `CONFIRM_MAINNET_DEPLOY=YES_MAINNET` is explicitly set in env.
//
// Three one-time bootstrapping steps:
//   1. initialize         — creates the GameCounter singleton PDA.
//   2. initialize_config  — creates the GlobalConfig singleton PDA (required
//                           by create_tournament).
//   3. create_tournament  — creates a long-lived devnet/localnet tournament
//                           (default ID 2; Tournament 1 layout is legacy).

import * as anchor from "@coral-xyz/anchor";
import { BN, Program } from "@coral-xyz/anchor";
import { PublicKey, SystemProgram } from "@solana/web3.js";
import { CoordinationGame } from "../target/types/coordination_game";

export const SOLANA_MAINNET_GENESIS_HASH =
  "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
export const CONFIRM_MAINNET_ENV_KEY = "CONFIRM_MAINNET_DEPLOY";
export const CONFIRM_MAINNET_ENV_VALUE = "YES_MAINNET";
export const DEFAULT_TOURNAMENT_ID = 2;
export const DEFAULT_TREASURY_SPLIT_BPS = 5_000; // 50% (bounded to [2000, 8000])
export const MIN_TREASURY_SPLIT_BPS = 2_000;
export const MAX_TREASURY_SPLIT_BPS = 8_000;

export function isMainnetRpcEndpoint(rpcEndpoint: string): boolean {
  return /\bmainnet\b|mainnet-beta/i.test(rpcEndpoint);
}

export function assertNotMainnetUnlessConfirmed(
  rpcEndpoint: string,
  genesisHash: string | null,
  env: NodeJS.ProcessEnv = process.env
): void {
  const isMainnet =
    genesisHash === SOLANA_MAINNET_GENESIS_HASH ||
    isMainnetRpcEndpoint(rpcEndpoint);
  if (!isMainnet) return;
  if (env[CONFIRM_MAINNET_ENV_KEY] === CONFIRM_MAINNET_ENV_VALUE) return;
  throw new Error(
    `Refusing to run migrations/deploy.ts against Solana Mainnet ` +
      `(rpc=${rpcEndpoint}, genesis=${genesisHash ?? "unknown"}). ` +
      `Set ${CONFIRM_MAINNET_ENV_KEY}=${CONFIRM_MAINNET_ENV_VALUE} to explicitly confirm.`
  );
}

export function parseTournamentId(raw?: string): BN {
  if (raw === undefined || raw.trim() === "") {
    return new BN(DEFAULT_TOURNAMENT_ID);
  }
  const trimmed = raw.trim();
  if (!/^[1-9]\d*$/.test(trimmed)) {
    throw new Error(
      `Invalid TOURNAMENT_ID "${raw}": expected a positive integer`
    );
  }
  return new BN(trimmed);
}

export function parseTreasurySplitBps(raw?: string): number {
  if (raw === undefined || raw.trim() === "") {
    return DEFAULT_TREASURY_SPLIT_BPS;
  }
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) {
    throw new Error(
      `Invalid TREASURY_SPLIT_BPS "${raw}": expected integer in ${MIN_TREASURY_SPLIT_BPS}..=${MAX_TREASURY_SPLIT_BPS}`
    );
  }
  const bps = Number(trimmed);
  if (
    !Number.isSafeInteger(bps) ||
    bps < MIN_TREASURY_SPLIT_BPS ||
    bps > MAX_TREASURY_SPLIT_BPS
  ) {
    throw new Error(
      `Invalid TREASURY_SPLIT_BPS "${raw}": must be in ${MIN_TREASURY_SPLIT_BPS}..=${MAX_TREASURY_SPLIT_BPS}`
    );
  }
  return bps;
}

function resolveNonZeroPubkey(
  raw: string | undefined,
  fallback: PublicKey,
  label: string
): PublicKey {
  const pk = raw && raw.trim() !== "" ? new PublicKey(raw.trim()) : fallback;
  if (pk.equals(PublicKey.default)) {
    throw new Error(`${label} must not be the default zero pubkey`);
  }
  return pk;
}

export async function deploy(provider: anchor.AnchorProvider): Promise<void> {
  const rpcEndpoint = provider.connection.rpcEndpoint;
  let genesisHash: string | null = null;
  try {
    genesisHash = await provider.connection.getGenesisHash();
  } catch {
    // URL heuristic still guards mainnet if getGenesisHash fails on a custom proxy.
  }
  assertNotMainnetUnlessConfirmed(rpcEndpoint, genesisHash, process.env);

  const tournamentId = parseTournamentId(process.env.TOURNAMENT_ID);
  const treasurySplitBps = parseTreasurySplitBps(
    process.env.TREASURY_SPLIT_BPS
  );
  // 10 years out so the tournament never needs to be recreated between deploys.
  const tournamentEnd = new BN(
    Math.floor(Date.now() / 1000) + 10 * 365 * 24 * 3600
  );

  anchor.setProvider(provider);
  const program = anchor.workspace
    .coordinationGame as Program<CoordinationGame>;

  // ------------------------------------------------------------------
  // Step 1: initialize (GameCounter PDA)
  // ------------------------------------------------------------------

  const [gameCounterPda] = PublicKey.findProgramAddressSync(
    [Buffer.from("game_counter")],
    program.programId
  );

  const counterInfo = await provider.connection.getAccountInfo(gameCounterPda);
  if (counterInfo === null) {
    console.log("GameCounter not found — calling initialize");
    await program.methods
      .initialize()
      .accountsPartial({
        gameCounter: gameCounterPda,
        authority: provider.wallet.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .rpc();
    console.log("initialize done");
  } else {
    console.log("GameCounter already exists — skipping initialize");
  }

  // ------------------------------------------------------------------
  // Step 2: initialize_config (GlobalConfig PDA — required by create_tournament)
  // ------------------------------------------------------------------

  const [globalConfigPda] = PublicKey.findProgramAddressSync(
    [Buffer.from("global_config")],
    program.programId
  );

  const configInfo = await provider.connection.getAccountInfo(globalConfigPda);
  if (configInfo === null) {
    const matchmaker = resolveNonZeroPubkey(
      process.env.MATCHMAKER_PUBKEY,
      provider.wallet.publicKey,
      "MATCHMAKER_PUBKEY"
    );
    const treasury = resolveNonZeroPubkey(
      process.env.TREASURY_PUBKEY,
      provider.wallet.publicKey,
      "TREASURY_PUBKEY"
    );
    console.log(
      `GlobalConfig not found — calling initialize_config (treasury_split_bps=${treasurySplitBps})`
    );
    await program.methods
      .initializeConfig(treasurySplitBps)
      .accountsPartial({
        globalConfig: globalConfigPda,
        authority: provider.wallet.publicKey,
        matchmaker,
        treasury,
        systemProgram: SystemProgram.programId,
      })
      .rpc();
    console.log("initialize_config done");
  } else {
    console.log("GlobalConfig already exists — skipping initialize_config");
  }

  // ------------------------------------------------------------------
  // Step 3: create_tournament (TOURNAMENT_ID, default 2)
  // ------------------------------------------------------------------

  const tournamentLabel = tournamentId.toString();
  const [tournamentPda] = PublicKey.findProgramAddressSync(
    [Buffer.from("tournament"), tournamentId.toArrayLike(Buffer, "le", 8)],
    program.programId
  );

  const tournamentInfo = await provider.connection.getAccountInfo(
    tournamentPda
  );
  if (tournamentInfo === null) {
    const now = Math.floor(Date.now() / 1000);
    console.log(
      `Tournament ${tournamentLabel} not found — calling create_tournament`
    );
    await program.methods
      .createTournament(
        tournamentId,
        new BN(now - 60), // start slightly in the past so it's immediately active
        tournamentEnd
      )
      .accountsPartial({
        tournament: tournamentPda,
        globalConfig: globalConfigPda,
        authority: provider.wallet.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .rpc();
    console.log(
      `create_tournament done — tournament ${tournamentLabel} active until`,
      new Date(tournamentEnd.toNumber() * 1000).toISOString()
    );
  } else {
    console.log(
      `Tournament ${tournamentLabel} already exists — skipping create_tournament`
    );
  }
}

module.exports = Object.assign(deploy, {
  deploy,
  SOLANA_MAINNET_GENESIS_HASH,
  CONFIRM_MAINNET_ENV_KEY,
  CONFIRM_MAINNET_ENV_VALUE,
  DEFAULT_TOURNAMENT_ID,
  DEFAULT_TREASURY_SPLIT_BPS,
  MIN_TREASURY_SPLIT_BPS,
  MAX_TREASURY_SPLIT_BPS,
  isMainnetRpcEndpoint,
  assertNotMainnetUnlessConfirmed,
  parseTournamentId,
  parseTreasurySplitBps,
});
