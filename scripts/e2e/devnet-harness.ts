// Shared devnet-e2e harness — factors the boilerplate every scripts/e2e/*.ts
// duplicated (keypair loading, provider/Program bootstrap, PDA derivers, the
// updateParams snapshot/restore dance, the check()/failures mini-assert) into
// one place, and exposes a devnet SolanaRuntime<Shillbot> so the SAME composable
// steps the bankrun matrix uses (tests/harness/shillbot-steps.ts) drive live
// devnet too — the single source of truth for "how a task lifecycle runs".
//
// Keys (persistent, per the no-ephemeral-keypair rule — never Keypair.generate()
// where value flows): client/authority = dedicated devnet wallet (E2E_WALLET_A /
// DEVNET_CLIENT_KEYPAIR_PATH / ~/.config/solana/devnet-client.json), attester =
// test.json (the devnet oracle_authority), agent = shillbot-game-platform-agent.json.
//
// NOT a CI test (real devnet, mutates global params). Run individual scripts
// manually; each exits 0 on pass.

import * as anchor from "@coral-xyz/anchor";
import { BN } from "@coral-xyz/anchor";
import {
  Connection,
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  SystemProgram,
  Transaction,
} from "@solana/web3.js";
import { existsSync, readFileSync } from "fs";
import { homedir } from "os";
import { join } from "path";
import type { Shillbot } from "../../target/types/shillbot";
import type { SolanaRuntime } from "../../tests/harness/target";
import {
  ShillbotCtx,
  globalStatePda,
} from "../../tests/harness/shillbot-steps";
import {
  SOLANA_DEVNET_GENESIS_HASH,
  assertClusterAndWalletGuard,
  loadE2eWallet,
  resolveDevnetSolanaRpc,
} from "./_guard";

export const DEVNET_RPC = resolveDevnetSolanaRpc();

export const DEVNET_GENESIS_HASH = SOLANA_DEVNET_GENESIS_HASH;

/** Load a keypair from ~/.config/solana/<name>.json. */
export function loadKeypair(name: string): Keypair {
  const path = join(homedir(), ".config/solana", name);
  return Keypair.fromSecretKey(
    Uint8Array.from(JSON.parse(readFileSync(path, "utf8")) as number[])
  );
}

/** A running tally of assertions — replaces the copy-pasted check()/failures. */
export class Checker {
  failures = 0;
  check(cond: boolean, msg: string): void {
    console.log(`  ${cond ? "✓" : "✗"} ${msg}`);
    if (!cond) this.failures++;
  }
  /** Print PASS/FAIL and exit with the matching code. */
  finish(): never {
    console.log(
      `\n${this.failures === 0 ? "PASS" : "FAIL"} — ${
        this.failures
      } check(s) failed`
    );
    process.exit(this.failures === 0 ? 0 : 1);
  }
}

export const sleep = (ms: number): Promise<void> =>
  new Promise((r) => setTimeout(r, ms));

/**
 * Poll Solana cluster time (`getBlockTime(getSlot())`) until the cluster clock
 * strictly exceeds `targetUnixTs` (bounded by `timeoutMs`), avoiding blind
 * wall-clock sleeps that drift from cluster clock skew.
 */
export async function waitUntilClusterTime(
  connection: Connection,
  targetUnixTs: number,
  timeoutMs = 180_000
): Promise<number> {
  const deadline = Date.now() + timeoutMs;
  let lastClusterTs = 0;
  for (let i = 0; i < 180; i++) {
    try {
      const slot = await connection.getSlot("confirmed");
      const bt = await connection.getBlockTime(slot);
      if (bt !== null) {
        lastClusterTs = bt;
        if (bt > targetUnixTs) return bt;
      }
    } catch {
      // transient RPC hiccup; keep polling within timeoutMs
    }
    if (Date.now() >= deadline) {
      throw new Error(
        `Timed out waiting for Solana cluster time > ${targetUnixTs} (last observed: ${lastClusterTs})`
      );
    }
    const remainingSecs =
      lastClusterTs > 0 ? Math.max(1, targetUnixTs - lastClusterTs + 1) : 2;
    await sleep(Math.min(remainingSecs, 3) * 1_000);
  }
  throw new Error(
    `Exhausted polls waiting for Solana cluster time > ${targetUnixTs} (last observed: ${lastClusterTs})`
  );
}

/**
 * Poll until every `pubkey` is closed, or the timeout elapses. Reads at
 * "confirmed" (never "processed") to tolerate load-balanced-RPC lag right after
 * the closing tx.
 *
 * "Closed" means one of two things, because the program closes accounts two ways:
 *   - Anchor `#[account(close = ..)]` → the account is reaped → getAccountInfo
 *     returns `null`.
 *   - `emergency_return`'s manual close (drain lamports to 0 + `assign` to the
 *     System Program + zero the data) → the account LINGERS as a 0-lamport,
 *     system-owned ghost that getAccountInfo still returns for a while. A program
 *     account must be rent-exempt (lamports > 0) to hold data, so `lamports === 0`
 *     is definitionally closed — all escrow + rent has left for the client.
 * So an account counts as closed iff it is null OR has 0 lamports.
 */
export async function waitAccountsClosed(
  connection: Connection,
  pubkeys: PublicKey[],
  timeoutMs = 20_000
): Promise<boolean> {
  const closed = (info: { lamports: number } | null): boolean =>
    info === null || info.lamports === 0;
  const deadline = Date.now() + timeoutMs;
  const maxPolls = 60; // bounded: timeoutMs/step can't loop forever
  for (let i = 0; i < maxPolls; i++) {
    const infos = await Promise.all(
      pubkeys.map((pk) => connection.getAccountInfo(pk, "confirmed"))
    );
    if (infos.every(closed)) return true;
    if (Date.now() >= deadline) return false;
    await sleep(1_000);
  }
  return false;
}

export interface DevnetHarness {
  connection: Connection;
  provider: anchor.AnchorProvider;
  program: anchor.Program<Shillbot>;
  runtime: SolanaRuntime<Shillbot>;
  globalPda: PublicKey;
  /** Dedicated devnet client/authority keypair (E2E_WALLET_A / DEVNET_CLIENT_KEYPAIR_PATH). */
  authority: Keypair;
  /** test.json — the devnet oracle_authority (attester for kind-1). */
  attester: Keypair;
  /** shillbot-game-platform-agent.json — arms-length worker. */
  agent: Keypair;
}

/** Verify live cluster genesis hash via `_guard.ts` BEFORE any transfer or tx. */
export async function assertDevnetReady(
  connection: Connection,
  keypairPath?: string
): Promise<string> {
  const res = await assertClusterAndWalletGuard({
    connection,
    expectedNetwork: "devnet",
    keypairPath,
  });
  return res.solanaGenesisHash ?? "";
}

/** Bootstrap a devnet connection + Program + a SolanaRuntime<Shillbot> adapter.
 *  Verifies live `getGenesisHash()` via `assertDevnetReady()` before returning
 *  so no caller can ever fund or mutate Mainnet even if a proxy/URL lacks "mainnet". */
export async function connectDevnet(): Promise<DevnetHarness> {
  const rpcUrl = resolveDevnetSolanaRpc();
  const authorityWallet = loadE2eWallet("DEVNET_AUTHORITY_KEYPAIR_PATH");
  const authority = authorityWallet.keypair;
  const attester = loadKeypair("test.json");
  const agent = loadKeypair("shillbot-game-platform-agent.json");
  const connection = new Connection(rpcUrl, "confirmed");
  await assertDevnetReady(connection, authorityWallet.path);
  const provider = new anchor.AnchorProvider(
    connection,
    new anchor.Wallet(authority),
    { commitment: "confirmed" }
  );
  anchor.setProvider(provider);
  const targetIdlPath = join(
    __dirname,
    "..",
    "..",
    "target",
    "idl",
    "shillbot.json"
  );
  const sdkIdlPath = join(
    __dirname,
    "..",
    "..",
    "sdk",
    "client",
    "src",
    "contracts",
    "idl",
    "shillbot.json"
  );
  const idlPath = existsSync(targetIdlPath) ? targetIdlPath : sdkIdlPath;
  const program = new anchor.Program(
    JSON.parse(readFileSync(idlPath, "utf8")) as anchor.Idl,
    provider
  ) as unknown as anchor.Program<Shillbot>;
  const globalPda = globalStatePda(program.programId);

  const runtime: SolanaRuntime<Shillbot> = {
    program,
    payer: authority.publicKey,
    pda(seeds) {
      return PublicKey.findProgramAddressSync(seeds, program.programId)[0];
    },
    async getBalance(pk) {
      return BigInt(await connection.getBalance(pk, "confirmed"));
    },
    async now() {
      return Math.floor(Date.now() / 1000);
    },
    async warpTo() {
      throw new Error(
        "warpTo unsupported on devnet — use sleep() + short windows"
      );
    },
    async warpBySlots() {
      throw new Error("warpBySlots unsupported on devnet");
    },
    async fund(recipient, lamports) {
      await provider.sendAndConfirm(
        new Transaction().add(
          SystemProgram.transfer({
            fromPubkey: authority.publicKey,
            toPubkey: recipient,
            lamports: Number(lamports),
          })
        )
      );
    },
  };

  return {
    connection,
    provider,
    program,
    runtime,
    globalPda,
    authority,
    attester,
    agent,
  };
}

/** A ShillbotCtx over the ALREADY-INITIALIZED devnet global (no `initialize`).
 *  `authority` is the GLOBAL authority — the signer resolve_challenge
 *  and update_params require. verify_task_attested needs the oracle_authority
 *  (test.json) instead, so callers pass `h.attester` EXPLICITLY to
 *  verifyTaskAttested; on devnet these are two different keys. */
export async function devnetCtx(h: DevnetHarness): Promise<ShillbotCtx> {
  const g = await h.program.account.globalState.fetch(h.globalPda);
  return {
    rt: h.runtime,
    globalPda: h.globalPda,
    treasury: g.treasury as PublicKey,
    authority: h.authority,
  };
}

/** The 14-tuple GlobalState param snapshot, for save/restore around a demo. */
export interface ParamSnapshot {
  protocolFeeBps: number;
  qualityThreshold: BN;
  challengeWindowSeconds: BN;
  verificationTimeoutSeconds: BN;
  attestationDelaySeconds: BN;
  stalenessWindowSeconds: BN;
  maxConcurrentClaims: number;
  challengeBondMultiplierBps: number;
  bondSlashTreasuryBps: number;
  paused: boolean;
  pausedPlatforms: number;
  rateLimitWindowSeconds: BN;
  maxTasksPerRateWindow: number;
  disputeResolutionWindowSeconds: BN;
}

export async function snapshotParams(h: DevnetHarness): Promise<ParamSnapshot> {
  const s = await h.program.account.globalState.fetch(h.globalPda);
  return {
    protocolFeeBps: s.protocolFeeBps,
    qualityThreshold: s.qualityThreshold as BN,
    challengeWindowSeconds: s.challengeWindowSeconds as BN,
    verificationTimeoutSeconds: s.verificationTimeoutSeconds as BN,
    attestationDelaySeconds: s.attestationDelaySeconds as BN,
    stalenessWindowSeconds: s.stalenessWindowSeconds as BN,
    maxConcurrentClaims: s.maxConcurrentClaims,
    challengeBondMultiplierBps: s.challengeBondMultiplierBps,
    bondSlashTreasuryBps: s.bondSlashTreasuryBps,
    paused: s.paused,
    pausedPlatforms: s.pausedPlatforms,
    rateLimitWindowSeconds: s.rateLimitWindowSeconds as BN,
    maxTasksPerRateWindow: s.maxTasksPerRateWindow,
    disputeResolutionWindowSeconds: s.disputeResolutionWindowSeconds as BN,
  };
}

/** Apply a full param set (used by restore + the challenge-window override). */
export async function applyParams(
  h: DevnetHarness,
  p: ParamSnapshot
): Promise<void> {
  await assertDevnetReady(h.connection);
  await h.program.methods
    .updateParams(
      p.protocolFeeBps,
      p.qualityThreshold,
      p.challengeWindowSeconds,
      p.verificationTimeoutSeconds,
      p.attestationDelaySeconds,
      p.stalenessWindowSeconds,
      p.maxConcurrentClaims,
      p.challengeBondMultiplierBps as unknown as number,
      p.bondSlashTreasuryBps,
      p.paused,
      p.pausedPlatforms,
      p.rateLimitWindowSeconds,
      p.maxTasksPerRateWindow,
      p.disputeResolutionWindowSeconds
    )
    .accountsPartial({
      globalState: h.globalPda,
      authority: h.authority.publicKey,
    })
    .rpc();
}

/** Run `body` with a shrunk challenge window, restoring the snapshot after.
 *  When `challengeWindowSeconds` already equals `seconds` — or when the caller
 *  is a non-authority E2E wallet and the live Devnet window is already short
 *  (`1..=30`s) — skip `update_params` so provisioned wallets can run without
 *  holding GlobalState authority. */
export async function withChallengeWindow(
  h: DevnetHarness,
  seconds: number,
  body: () => Promise<void>
): Promise<void> {
  const snap = await snapshotParams(h);
  const currentSecs = snap.challengeWindowSeconds.toNumber();
  if (currentSecs === seconds) {
    await body();
    return;
  }
  const g = await h.program.account.globalState.fetch(h.globalPda);
  const isGlobalAuthority =
    (g.authority as { toBase58(): string }).toBase58() ===
    h.authority.publicKey.toBase58();
  if (!isGlobalAuthority && currentSecs > 0 && currentSecs <= 30) {
    console.log(
      `  [withChallengeWindow] caller is not GlobalState authority; reusing live challengeWindowSeconds=${currentSecs}s (<=30s)`
    );
    await body();
    return;
  }
  await applyParams(h, { ...snap, challengeWindowSeconds: new BN(seconds) });
  try {
    await body();
  } finally {
    await applyParams(h, snap);
  }
}

/** Run `body` with the challenge + verification-timeout windows shrunk to
 *  seconds (both only need `> 0` on-chain), restoring the snapshot after — so
 *  the finalize / challenge / expire terminal outcomes resolve in-run. The
 *  dispute-resolution window is NOT shrunk: its on-chain MIN is 1 hour, so the
 *  default-resolve outcome can't run in-run live (it's covered by the bankrun
 *  matrix via clock-warp). */
export async function withShrunkWindows(
  h: DevnetHarness,
  secs: { challenge: number; verificationTimeout: number },
  body: () => Promise<void>
): Promise<void> {
  const snap = await snapshotParams(h);
  const vt = new BN(secs.verificationTimeout);
  const sum = snap.attestationDelaySeconds.add(snap.stalenessWindowSeconds);
  const needsShrink = sum.gte(vt);
  const attestationDelaySeconds = needsShrink
    ? BN.min(snap.attestationDelaySeconds, new BN(1))
    : snap.attestationDelaySeconds;
  const maxStaleness = Math.max(
    1,
    secs.verificationTimeout - attestationDelaySeconds.toNumber() - 1
  );
  const stalenessWindowSeconds = needsShrink
    ? BN.min(snap.stalenessWindowSeconds, new BN(maxStaleness))
    : snap.stalenessWindowSeconds;
  await applyParams(h, {
    ...snap,
    challengeWindowSeconds: new BN(secs.challenge),
    verificationTimeoutSeconds: vt,
    attestationDelaySeconds,
    stalenessWindowSeconds,
  });
  try {
    await body();
  } finally {
    await applyParams(h, snap);
  }
}

/** Ensure a keypair holds at least `minLamports` (top up from the authority). */
export async function ensureFunded(
  h: DevnetHarness,
  kp: PublicKey,
  minLamports: number
): Promise<void> {
  const bal = await h.connection.getBalance(kp, "confirmed");
  if (bal >= minLamports) return;
  await h.runtime.fund(kp, minLamports - bal + LAMPORTS_PER_SOL / 1000);
}
