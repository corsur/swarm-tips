// Dual-chain cross-chain localnet E2E suite: Anvil (EVM) + solana-bankrun (Solana)
// booted in a single Vitest process with synchronized virtual clocks.
//
// Proves end-to-end cryptographic, ABI/IDL, state-machine, deadline, pool-float,
// rent-reclaim, and exact wei/lamport conservation parity between the compiled
// CrossChainGame UUPS proxy (EVM) and coordination_game.so SBF binary (Solana):
//   1. Co-signed MatchLiveCert + OutcomeCert settle (both directions: Solana P1
//      wins + EVM P2 wins) and post-matchDeadline close_xmatch rent reclaim.
//   2. Dual-chain refundNoCert / refund_xmatch_nocert (pre-deadline rejection,
//      2*skew boundary, exact stake refund, and close_xmatch rent reclaim).
//   3. Dual-chain refundTimeout / refund_xmatch_timeout (pre-timeout rejection,
//      instantaneous ~18-min dual clock warp past D + 8*W + 2*skew, exact stake
//      refund + locked tranche release to free float, and close_xmatch reclaim).

import { spawn, type ChildProcess } from "node:child_process";
import { readFileSync } from "node:fs";
import { createServer } from "node:net";
import path from "node:path";
import { BN, Program } from "@coral-xyz/anchor";
import { BankrunProvider } from "anchor-bankrun";
import { Clock, start, type ProgramTestContext } from "solana-bankrun";
import {
  ComputeBudgetProgram,
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  SystemProgram,
  Transaction,
} from "@solana/web3.js";
import {
  COORDINATION_GAME_IDL,
  COORDINATION_GAME_PROGRAM_ID,
  type CoordinationGame,
} from "@swarm-tips/client/coordination-game";
import { CROSS_CHAIN_GAME_ABI } from "@swarm-tips/client/coordination-game/evm";
import { signDigest as evmSignDigest } from "@swarm-tips/client/evm";
import { assert } from "chai";
import {
  bytesToHex,
  createPublicClient,
  createTestClient,
  createWalletClient,
  decodeErrorResult,
  defineChain,
  encodeAbiParameters,
  encodeFunctionData,
  hexToBytes,
  http,
  keccak256 as viemKeccak256,
  pad,
  parseEther,
  toBytes,
  type Abi,
  type Address,
  type Hex,
} from "viem";
import { privateKeyToAccount } from "viem/accounts";
import {
  TERMINAL_STEP_COUNT,
  keccak256,
  matchLiveDigest,
  newSessionSigner,
  outcomeDigest,
  signDigest as certSignDigest,
  toArray,
  type CertLeg,
  type MatchLiveCert,
  type OutcomeCert,
  type SessionSigner,
} from "./helpers/xchain-cert";

// ── Cross-chain protocol constants ─────────────────────────────────────────

const EVM_CHAIN_ID = 84532;
const EVM_CHAIN_TAG = keccak256(new TextEncoder().encode("eip155:84532"));
const SOLANA_CHAIN_TAG = keccak256(
  new TextEncoder().encode("solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1")
);

const SKEW_MARGIN_SECS = 60;
const MAX_CLAIM_WINDOW_SECS = 121;
const CLAIM_WINDOW_SECS = 121;
const MAX_CLAIM_WINDOW_MULTIPLIER = 8;
const TREASURY_SPLIT_BPS = 5000;

const TOURNAMENT_ID = new BN(9001);
const STAKE_LAMPORTS = BigInt(0.02 * LAMPORTS_PER_SOL);
const TRANCHE_LAMPORTS = BigInt(0.02 * LAMPORTS_PER_SOL);
const MAX_TRANCHE_LAMPORTS = TRANCHE_LAMPORTS * 4n;
const POOL_FLOAT_LAMPORTS = TRANCHE_LAMPORTS * 8n;

const STAKE_WEI = parseEther("0.0025");
const TRANCHE_WEI = parseEther("0.0025");
const MAX_TRANCHE_WEI = parseEther("0.01");
const DAILY_TRANCHE_CAP_WEI = parseEther("10");
const POOL_FLOAT_WEI = parseEther("1");

// Canonical outcome kinds (CertLib.sol / xchain-core).
const HETERO_P1_WINS = 4;
const HETERO_P2_WINS = 5;

// CrossChainGame.Status enum indices.
const EVM_STATUS = {
  None: 0,
  Funded: 1,
  Locked: 2,
  Claiming: 3,
  Settled: 4,
  ClaimSettled: 5,
  RefundedNoCert: 6,
  RefundedTimeout: 7,
} as const;

// Anvil deterministic accounts (distinct owner, operatorSigner/poolDepositor,
// treasury, playerEvm, and permissionless crankerEvm).
const ANVIL_KEYS = {
  owner:
    "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80" as Hex,
  operatorSigner:
    "0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d" as Hex,
  treasury:
    "0x5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a" as Hex,
  playerEvm:
    "0x7c852118294e51e653712a81e05800f419141751be58f605c371e15141b007a6" as Hex,
  crankerEvm:
    "0x47e179ec197488593b187f80a00eb0da91f1b9d0b13f8733639f19c30a34926a" as Hex,
  // 6th distinct account: used to prove CrossChainGame.poolDeposit enforces
  // owner || operatorSigner (P1-06) before operatorSigner funds the pool.
  unauthorizedDepositor:
    "0x8b3a350cf5c34c9194ca85829a2df0ec3153be0318b5e2d3348e872092edffba" as Hex,
};

interface FoundryArtifact {
  abi: Abi;
  bytecode: { object: Hex };
}

function loadFoundryArtifact(relPath: string): FoundryArtifact {
  const fullPath = path.resolve(process.cwd(), relPath);
  const raw = JSON.parse(readFileSync(fullPath, "utf8")) as FoundryArtifact;
  const obj = raw.bytecode?.object;
  if (!obj || !obj.startsWith("0x")) {
    throw new Error(`Missing bytecode in Foundry artifact ${fullPath}`);
  }
  return raw;
}

function u64le(n: number | bigint): Buffer {
  const b = Buffer.alloc(8);
  b.writeBigUInt64LE(BigInt(n));
  return b;
}

function padAddressBytes32(addr: Address): Uint8Array {
  return hexToBytes(pad(addr, { size: 32 }));
}

function toSolanaLegArg(l: CertLeg) {
  return {
    chainTag: toArray(l.chainTag),
    contract: toArray(l.contract),
    player: toArray(l.player),
    sessionKey: toArray(l.sessionKey),
    stake: new BN(l.stake.toString()),
    tranche: new BN(l.tranche.toString()),
  };
}

function toSolanaCertNoAArg(c: MatchLiveCert) {
  return {
    matchId: toArray(c.matchId),
    tournamentId: new BN(c.tournamentId.toString()),
    matchupCommitment: toArray(c.matchupCommitment),
    legB: toSolanaLegArg(c.legB),
    quoteTimestamp: new BN(c.quoteTimestamp.toString()),
    quoteMaxAgeSecs: c.quoteMaxAgeSecs,
    matchDeadline: new BN(c.matchDeadline.toString()),
    claimWindowSecs: c.claimWindowSecs,
    aIsP1: c.aIsP1,
  };
}

function toSolanaCertArg(c: MatchLiveCert) {
  return {
    ...toSolanaCertNoAArg(c),
    legA: toSolanaLegArg(c.legA),
  };
}

function toSolanaOutcomeArg(o: OutcomeCert) {
  return {
    matchId: toArray(o.matchId),
    matchLiveDigest: toArray(o.matchLiveDigest),
    outcomeKind: o.outcomeKind,
    stepCount: o.stepCount,
    p1Guess: o.p1Guess,
    p2Guess: o.p2Guess,
    firstCommitter: o.firstCommitter,
    matchupType: o.matchupType,
    transcriptHash: toArray(o.transcriptHash),
  };
}

function toEvmCertArg(c: MatchLiveCert) {
  return {
    matchId: bytesToHex(c.matchId),
    tournamentId: c.tournamentId,
    matchupCommitment: bytesToHex(c.matchupCommitment),
    legA: {
      chainTag: bytesToHex(c.legA.chainTag),
      contractId: bytesToHex(c.legA.contract),
      player: bytesToHex(c.legA.player),
      sessionKey: bytesToHex(c.legA.sessionKey),
      stake: c.legA.stake,
      tranche: c.legA.tranche,
    },
    legB: {
      chainTag: bytesToHex(c.legB.chainTag),
      contractId: bytesToHex(c.legB.contract),
      player: bytesToHex(c.legB.player),
      sessionKey: bytesToHex(c.legB.sessionKey),
      stake: c.legB.stake,
      tranche: c.legB.tranche,
    },
    quoteTimestamp: c.quoteTimestamp,
    quoteMaxAgeSecs: c.quoteMaxAgeSecs,
    matchDeadline: c.matchDeadline,
    claimWindowSecs: c.claimWindowSecs,
    aIsP1: c.aIsP1,
  } as const;
}

function toEvmOutcomeArg(o: OutcomeCert) {
  return {
    matchId: bytesToHex(o.matchId),
    matchLiveDigest: bytesToHex(o.matchLiveDigest),
    outcomeKind: o.outcomeKind,
    stepCount: o.stepCount,
    p1Guess: o.p1Guess,
    p2Guess: o.p2Guess,
    firstCommitter: o.firstCommitter,
    matchupType: o.matchupType,
    transcriptHash: bytesToHex(o.transcriptHash),
  } as const;
}

async function getFreePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = createServer();
    srv.unref();
    srv.on("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      if (!addr || typeof addr === "string") {
        srv.close(() => reject(new Error("failed to allocate free port")));
        return;
      }
      const { port } = addr;
      srv.close((err) => (err ? reject(err) : resolve(port)));
    });
  });
}

async function startAnvil(): Promise<{
  proc: ChildProcess;
  rpcUrl: string;
  stop: () => Promise<void>;
}> {
  const port = await getFreePort();
  const rpcUrl = `http://127.0.0.1:${port}`;
  const proc = spawn(
    "anvil",
    [
      "--host",
      "127.0.0.1",
      "--port",
      String(port),
      "--chain-id",
      String(EVM_CHAIN_ID),
      "--silent",
    ],
    { stdio: ["ignore", "pipe", "pipe"] }
  );

  let stderr = "";
  proc.stderr?.on("data", (chunk: Buffer) => {
    stderr += chunk.toString();
  });

  let exited = false;
  let exitCode: number | null = null;
  proc.once("exit", (code) => {
    exited = true;
    exitCode = code;
  });

  const probeClient = createPublicClient({ transport: http(rpcUrl) });
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    if (exited) {
      throw new Error(
        `anvil exited prematurely (code=${exitCode}): ${stderr.trim()}`
      );
    }
    try {
      const chainId = await probeClient.getChainId();
      if (chainId === EVM_CHAIN_ID) break;
    } catch {
      // still booting
    }
    await new Promise((r) => setTimeout(r, 50));
  }

  if (exited || (await probeClient.getChainId()) !== EVM_CHAIN_ID) {
    proc.kill("SIGKILL");
    throw new Error(`anvil failed to become ready on ${rpcUrl}: ${stderr}`);
  }

  const stop = async () => {
    if (exited || proc.killed) return;
    await new Promise<void>((resolve) => {
      const timer = setTimeout(() => {
        if (!exited) proc.kill("SIGKILL");
        resolve();
      }, 3_000);
      proc.once("exit", () => {
        clearTimeout(timer);
        resolve();
      });
      proc.kill("SIGTERM");
    });
  };

  return { proc, rpcUrl, stop };
}

function extractHexRevertData(err: unknown): Hex | null {
  const visited = new Set<unknown>();
  const queue: unknown[] = [err];
  while (queue.length > 0) {
    const cur = queue.shift();
    if (!cur || typeof cur !== "object" || visited.has(cur)) continue;
    visited.add(cur);
    const rec = cur as Record<string, unknown>;
    if (typeof rec.data === "string" && /^0x[0-9a-fA-F]{8,}$/.test(rec.data)) {
      return rec.data as Hex;
    }
    if (rec.cause) queue.push(rec.cause);
    if (rec.details && typeof rec.details === "object") queue.push(rec.details);
  }
  const match = String(err).match(/0x[0-9a-fA-F]{8,}/);
  return match ? (match[0] as Hex) : null;
}

describe("cross-chain dual-localnet E2E (Anvil + solana-bankrun)", () => {
  // ── EVM state ──
  let anvilStop: (() => Promise<void>) | undefined;
  let evmProxyAddress: Address;
  let crossChainGameArtifact: FoundryArtifact;
  let crossChainGameAbiWithErrors: Abi;
  let publicClient: ReturnType<typeof createPublicClient>;
  let testClient: ReturnType<typeof createTestClient>;

  const ownerAccount = privateKeyToAccount(ANVIL_KEYS.owner);
  const operatorSignerAccount = privateKeyToAccount(ANVIL_KEYS.operatorSigner);
  const treasuryAccount = privateKeyToAccount(ANVIL_KEYS.treasury);
  const playerEvmAccount = privateKeyToAccount(ANVIL_KEYS.playerEvm);
  const crankerEvmAccount = privateKeyToAccount(ANVIL_KEYS.crankerEvm);
  const unauthorizedDepositorAccount = privateKeyToAccount(
    ANVIL_KEYS.unauthorizedDepositor
  );

  let ownerWallet: ReturnType<typeof createWalletClient>;
  let poolDepositorWallet: ReturnType<typeof createWalletClient>;
  let playerEvmWallet: ReturnType<typeof createWalletClient>;
  let crankerEvmWallet: ReturnType<typeof createWalletClient>;
  let unauthorizedDepositorWallet: ReturnType<typeof createWalletClient>;

  // ── Solana state ──
  let solContext: ProgramTestContext;
  let solProvider: BankrunProvider;
  let solProgram: Program<CoordinationGame>;

  const solTreasury = Keypair.generate().publicKey;
  const solPoolOperator = Keypair.generate();
  const solPlayer = Keypair.generate();
  const solCranker = Keypair.generate();

  let globalConfigPda: PublicKey;
  let tournamentPda: PublicKey;
  let poolPda: PublicKey;
  let dailyWindowPda: PublicKey;
  let poolShortfallPda: PublicKey;

  let solRetryCounter = 1;

  const pda = (seeds: (Buffer | Uint8Array)[]) =>
    PublicKey.findProgramAddressSync(seeds, solProgram.programId)[0];

  async function solBalance(pk: PublicKey): Promise<bigint> {
    const acct = await solContext.banksClient.getAccount(pk);
    return acct === null ? 0n : BigInt(acct.lamports);
  }

  async function fundSol(recipient: PublicKey, lamports: bigint) {
    const tx = new Transaction().add(
      SystemProgram.transfer({
        fromPubkey: solProvider.wallet.publicKey,
        toPubkey: recipient,
        lamports: Number(lamports),
      })
    );
    await solProvider.sendAndConfirm!(tx);
  }

  async function evmNow(): Promise<number> {
    const block = await publicClient.getBlock({ blockTag: "latest" });
    return Number(block.timestamp);
  }

  async function solNow(): Promise<number> {
    const clock = await solContext.banksClient.getClock();
    return Number(clock.unixTimestamp);
  }

  /** Advance BOTH Anvil and solana-bankrun to the exact same unix timestamp. */
  async function warpBoth(targetUnixSecs: number): Promise<void> {
    const latestEvm = await evmNow();
    if (targetUnixSecs <= latestEvm) {
      throw new Error(
        `warpBoth target (${targetUnixSecs}) must exceed Anvil latest block timestamp (${latestEvm})`
      );
    }
    await testClient.setNextBlockTimestamp({
      timestamp: BigInt(targetUnixSecs),
    });
    await testClient.mine({ blocks: 1 });

    const clock = await solContext.banksClient.getClock();
    solContext.setClock(
      new Clock(
        clock.slot + 1n,
        clock.epochStartTimestamp,
        clock.epoch,
        clock.leaderScheduleEpoch,
        BigInt(targetUnixSecs)
      )
    );

    assert.equal(await evmNow(), targetUnixSecs, "Anvil clock synced");
    assert.equal(await solNow(), targetUnixSecs, "bankrun clock synced");
  }

  /** Resynchronize both chains to a clean shared timestamp strictly ahead of both. */
  async function syncClocks(): Promise<number> {
    const target = Math.max(await evmNow(), await solNow()) + 5;
    await warpBoth(target);
    return target;
  }

  async function sendAndConfirmEvm(
    wallet: ReturnType<typeof createWalletClient>,
    params: {
      address: Address;
      abi: Abi;
      functionName: string;
      args?: readonly unknown[];
      value?: bigint;
    }
  ) {
    const hash = await wallet.writeContract({
      chain: wallet.chain,
      account: wallet.account!,
      address: params.address,
      abi: params.abi,
      functionName: params.functionName,
      args: params.args ?? [],
      value: params.value,
    });
    const receipt = await publicClient.waitForTransactionReceipt({ hash });
    assert.equal(receipt.status, "success", `EVM ${params.functionName} tx`);
    return receipt;
  }

  async function assertEvmReverts(
    fn: () => Promise<unknown>,
    expectedErrorName: string,
    label: string
  ) {
    let caught: unknown;
    try {
      await fn();
    } catch (e) {
      caught = e;
    }
    assert.isDefined(caught, `${label}: expected EVM revert`);
    if (String(caught).includes(expectedErrorName)) return;
    const data = extractHexRevertData(caught);
    assert.isNotNull(
      data,
      `${label}: missing revert data in error: ${String(caught)}`
    );
    const decoded = decodeErrorResult({
      abi: crossChainGameArtifact.abi,
      data: data!,
    });
    assert.equal(decoded.errorName, expectedErrorName, label);
  }

  async function assertSolReverts(
    fn: () => Promise<unknown>,
    expectedPattern: RegExp,
    label: string
  ) {
    let caught: unknown;
    try {
      await fn();
    } catch (e) {
      caught = e;
    }
    assert.isDefined(caught, `${label}: expected Solana revert`);
    assert.match(String(caught), expectedPattern, label);
  }

  async function readEvmState() {
    const [contractEth, poolFree, poolLocked, prizePoolWei, treasuryCredit] =
      await Promise.all([
        publicClient.getBalance({ address: evmProxyAddress }),
        publicClient.readContract({
          address: evmProxyAddress,
          abi: CROSS_CHAIN_GAME_ABI,
          functionName: "poolFree",
        }),
        publicClient.readContract({
          address: evmProxyAddress,
          abi: crossChainGameArtifact.abi,
          functionName: "poolLocked",
        }) as Promise<bigint>,
        publicClient.readContract({
          address: evmProxyAddress,
          abi: crossChainGameArtifact.abi,
          functionName: "prizePoolWei",
        }) as Promise<bigint>,
        publicClient.readContract({
          address: evmProxyAddress,
          abi: CROSS_CHAIN_GAME_ABI,
          functionName: "withdrawable",
          args: [treasuryAccount.address],
        }),
      ]);
    return {
      contractEth,
      poolFree,
      poolLocked,
      prizePoolWei,
      treasuryCredit,
    };
  }

  async function readEvmMatch(matchIdHex: Hex) {
    const row = await publicClient.readContract({
      address: evmProxyAddress,
      abi: CROSS_CHAIN_GAME_ABI,
      functionName: "matches",
      args: [matchIdHex],
    });
    return {
      status: Number(row[0]),
      player: row[1],
      sessionKey: row[2],
      counterSessionKey: row[3],
      playerIsP1: row[4],
      stakeWei: row[7],
      trancheWei: row[8],
      fundDeadline: Number(row[9]),
      matchDeadline: Number(row[10]),
      matchLiveDigest: row[13],
      timeoutOpensAt: Number(row[16]),
    };
  }

  async function readSolLedger() {
    const [player, pool, treasury, tournament] = await Promise.all([
      solBalance(solPlayer.publicKey),
      solBalance(poolPda),
      solBalance(solTreasury),
      solBalance(tournamentPda),
    ]);
    return { player, pool, treasury, tournament };
  }

  interface DualMatch {
    matchId: Uint8Array;
    matchIdHex: Hex;
    xmatchPda: PublicKey;
    playerProfilePda: PublicKey;
    fundDeadline: number;
    matchDeadline: number;
    legASession: SessionSigner;
    legBSession: SessionSigner;
    cert: MatchLiveCert;
    liveDigest: Uint8Array;
    liveSigsSol: number[][];
    liveSigsEvm: [Hex, Hex, Hex];
    xmatchRentLamports: bigint;
  }

  async function createDualMatch(opts: {
    seed: string;
    sessionSeedBase: number;
    now: number;
  }): Promise<DualMatch> {
    const matchId = keccak256(new TextEncoder().encode(opts.seed));
    const matchIdHex = bytesToHex(matchId);
    const xmatchPda = pda([Buffer.from("xmatch"), Buffer.from(matchId)]);
    const playerProfilePda = pda([
      Buffer.from("player"),
      u64le(BigInt(TOURNAMENT_ID.toString())),
      solPlayer.publicKey.toBuffer(),
    ]);

    const fundDeadline = opts.now + 300;
    const matchDeadline = opts.now + 600;
    const legASession = newSessionSigner(opts.sessionSeedBase);
    const legBSession = newSessionSigner(opts.sessionSeedBase + 1);
    const legASessionAddr = bytesToHex(legASession.address) as Address;
    const legBSessionAddr = bytesToHex(legBSession.address) as Address;

    // 1. Solana leg: create_xmatch (playerIsP1 = true).
    await solProgram.methods
      .createXmatch(toArray(matchId), {
        tournamentId: TOURNAMENT_ID,
        playerIsP1: true,
        sessionKey: toArray(legASession.address),
        counterSessionKey: toArray(legBSession.address),
        stakeLamports: new BN(STAKE_LAMPORTS.toString()),
        fundDeadline: new BN(fundDeadline),
        matchDeadline: new BN(matchDeadline),
      })
      .accountsPartial({
        xmatch: xmatchPda,
        globalConfig: globalConfigPda,
        matchmaker: solProvider.wallet.publicKey,
        player: solPlayer.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([solPlayer])
      .rpc();

    const xmatchBalAfterCreate = await solBalance(xmatchPda);
    const xmatchRentLamports = xmatchBalAfterCreate - STAKE_LAMPORTS;
    assert.isTrue(
      xmatchRentLamports > 0n,
      "xmatch PDA holds rent-exempt reserve above stake"
    );

    // 2. EVM leg: createMatch (playerIsP1 = false, authorized by operatorSigner).
    const createDigest = viemKeccak256(
      encodeAbiParameters(
        [
          { type: "uint256" },
          { type: "address" },
          { type: "bytes32" },
          { type: "address" },
          { type: "address" },
          { type: "address" },
          { type: "bool" },
          { type: "uint64" },
          { type: "uint64" },
        ],
        [
          BigInt(EVM_CHAIN_ID),
          evmProxyAddress,
          matchIdHex,
          playerEvmAccount.address,
          legBSessionAddr,
          legASessionAddr,
          false,
          BigInt(fundDeadline),
          BigInt(matchDeadline),
        ]
      )
    );
    const createOperatorSig = await evmSignDigest(
      ANVIL_KEYS.operatorSigner,
      createDigest
    );

    const playerEvmBefore = await publicClient.getBalance({
      address: playerEvmAccount.address,
    });
    const contractBefore = await publicClient.getBalance({
      address: evmProxyAddress,
    });

    const receipt = await sendAndConfirmEvm(playerEvmWallet, {
      address: evmProxyAddress,
      abi: CROSS_CHAIN_GAME_ABI as unknown as Abi,
      functionName: "createMatch",
      args: [
        matchIdHex,
        legBSessionAddr,
        legASessionAddr,
        false,
        BigInt(fundDeadline),
        BigInt(matchDeadline),
        createOperatorSig,
      ],
      value: STAKE_WEI,
    });

    const playerEvmAfter = await publicClient.getBalance({
      address: playerEvmAccount.address,
    });
    const contractAfter = await publicClient.getBalance({
      address: evmProxyAddress,
    });
    const rawReceipt = (await publicClient.request({
      method: "eth_getTransactionReceipt",
      params: [receipt.transactionHash],
    })) as { l1Fee?: string | null } | null;
    const l1Fee = rawReceipt?.l1Fee ? BigInt(rawReceipt.l1Fee) : 0n;
    const gasPaid = receipt.gasUsed * receipt.effectiveGasPrice + l1Fee;
    assert.equal(
      playerEvmBefore - playerEvmAfter,
      STAKE_WEI + gasPaid,
      "EVM createMatch debits exact stake + gas"
    );
    assert.equal(
      contractAfter - contractBefore,
      STAKE_WEI,
      "EVM contract escrows exact stake"
    );

    // Confirm both legs are Funded.
    const solMatch = await solProgram.account.xChainMatch.fetch(xmatchPda);
    assert.deepEqual(solMatch.status, { funded: {} });
    const evmMatch = await readEvmMatch(matchIdHex);
    assert.equal(evmMatch.status, EVM_STATUS.Funded);

    // 3. Build ONE canonical MatchLiveCert binding both legs and co-sign it
    //    with legA session + legB session + shared operatorSigner.
    const cert: MatchLiveCert = {
      matchId,
      tournamentId: BigInt(TOURNAMENT_ID.toString()),
      matchupCommitment: keccak256(
        new TextEncoder().encode(`commit:${opts.seed}`)
      ),
      legA: {
        chainTag: SOLANA_CHAIN_TAG,
        contract: solProgram.programId.toBytes(),
        player: solPlayer.publicKey.toBytes(),
        sessionKey: legASession.address,
        stake: STAKE_LAMPORTS,
        tranche: TRANCHE_LAMPORTS,
      },
      legB: {
        chainTag: EVM_CHAIN_TAG,
        contract: padAddressBytes32(evmProxyAddress),
        player: padAddressBytes32(playerEvmAccount.address),
        sessionKey: legBSession.address,
        stake: STAKE_WEI,
        tranche: TRANCHE_WEI,
      },
      quoteTimestamp: BigInt(opts.now),
      quoteMaxAgeSecs: 180,
      matchDeadline: BigInt(matchDeadline),
      claimWindowSecs: CLAIM_WINDOW_SECS,
      aIsP1: 1,
    };

    const liveDigest = matchLiveDigest(cert);
    const liveSigA = certSignDigest(legASession, liveDigest);
    const liveSigB = certSignDigest(legBSession, liveDigest);
    const liveSigOpHex = await evmSignDigest(
      ANVIL_KEYS.operatorSigner,
      bytesToHex(liveDigest)
    );
    const liveSigOp = Array.from(hexToBytes(liveSigOpHex));

    return {
      matchId,
      matchIdHex,
      xmatchPda,
      playerProfilePda,
      fundDeadline,
      matchDeadline,
      legASession,
      legBSession,
      cert,
      liveDigest,
      liveSigsSol: [liveSigA, liveSigB, liveSigOp],
      liveSigsEvm: [
        bytesToHex(Uint8Array.from(liveSigA)),
        bytesToHex(Uint8Array.from(liveSigB)),
        liveSigOpHex,
      ],
      xmatchRentLamports,
    };
  }

  async function lockDualMatch(m: DualMatch): Promise<void> {
    const solPoolBefore = await solProgram.account.xPayoutPool.fetch(poolPda);
    const evmBefore = await readEvmState();

    // Solana permissionless lock_xtranche (crankerSol pays fee).
    await solProgram.methods
      .lockXtranche(toSolanaCertArg(m.cert), m.liveSigsSol[2])
      .accountsPartial({
        xmatch: m.xmatchPda,
        pool: poolPda,
        dailyWindow: dailyWindowPda,
        poolShortfall: poolShortfallPda,
        cranker: solCranker.publicKey,
      })
      .signers([solCranker])
      .rpc();

    // EVM permissionless lockTranche (crankerEvm pays gas).
    await sendAndConfirmEvm(crankerEvmWallet, {
      address: evmProxyAddress,
      abi: CROSS_CHAIN_GAME_ABI as unknown as Abi,
      functionName: "lockTranche",
      args: [toEvmCertArg(m.cert), m.liveSigsEvm[2]],
    });

    const solMatch = await solProgram.account.xChainMatch.fetch(m.xmatchPda);
    const solPoolAfter = await solProgram.account.xPayoutPool.fetch(poolPda);
    assert.deepEqual(solMatch.status, { locked: {} });
    assert.equal(
      bytesToHex(Uint8Array.from(solMatch.matchLiveDigest)),
      bytesToHex(m.liveDigest),
      "Solana pinned identical matchLiveDigest"
    );
    assert.equal(
      BigInt(solPoolBefore.freeLamports.toString()) -
        BigInt(solPoolAfter.freeLamports.toString()),
      TRANCHE_LAMPORTS
    );
    assert.equal(
      BigInt(solPoolAfter.lockedLamports.toString()) -
        BigInt(solPoolBefore.lockedLamports.toString()),
      TRANCHE_LAMPORTS
    );

    const evmMatch = await readEvmMatch(m.matchIdHex);
    const evmAfter = await readEvmState();
    assert.equal(evmMatch.status, EVM_STATUS.Locked);
    assert.equal(
      evmMatch.matchLiveDigest,
      bytesToHex(m.liveDigest),
      "EVM pinned identical matchLiveDigest"
    );
    assert.equal(evmBefore.poolFree - evmAfter.poolFree, TRANCHE_WEI);
    assert.equal(evmAfter.poolLocked - evmBefore.poolLocked, TRANCHE_WEI);
    assert.equal(evmAfter.contractEth, evmBefore.contractEth);
  }

  async function closeSolXmatch(m: DualMatch): Promise<void> {
    const attempt = solRetryCounter++;
    await solProgram.methods
      .closeXmatch()
      .accountsPartial({
        xmatch: m.xmatchPda,
        player: solPlayer.publicKey,
      })
      .preInstructions([
        ComputeBudgetProgram.setComputeUnitLimit({ units: 200_000 + attempt }),
      ])
      .rpc();
  }

  before(async () => {
    // ── 1. Boot local Anvil on an ephemeral port & deploy CrossChainGame proxy ──
    crossChainGameArtifact = loadFoundryArtifact(
      "evm/out/CrossChainGame.sol/CrossChainGame.json"
    );
    const proxyArtifact = loadFoundryArtifact(
      "evm/out/ERC1967Proxy.sol/ERC1967Proxy.json"
    );
    const errorEntries = crossChainGameArtifact.abi.filter(
      (item) => item.type === "error"
    );
    crossChainGameAbiWithErrors = [
      ...(CROSS_CHAIN_GAME_ABI as unknown as Abi),
      ...errorEntries,
    ];

    const anvil = await startAnvil();
    anvilStop = anvil.stop;

    const localChain = defineChain({
      id: EVM_CHAIN_ID,
      name: "Base Sepolia Local Anvil",
      nativeCurrency: { name: "Ether", symbol: "ETH", decimals: 18 },
      rpcUrls: { default: { http: [anvil.rpcUrl] } },
    });

    const transport = http(anvil.rpcUrl);
    publicClient = createPublicClient({ chain: localChain, transport });
    testClient = createTestClient({
      chain: localChain,
      mode: "anvil",
      transport,
    });
    ownerWallet = createWalletClient({
      chain: localChain,
      account: ownerAccount,
      transport,
    });
    // Per CrossChainGame.poolDeposit (P1-06), only owner or operatorSigner may
    // deposit pool float; use operatorSigner (distinct from owner, treasury,
    // playerEvm, and crankerEvm) as the pool depositor.
    poolDepositorWallet = createWalletClient({
      chain: localChain,
      account: operatorSignerAccount,
      transport,
    });
    playerEvmWallet = createWalletClient({
      chain: localChain,
      account: playerEvmAccount,
      transport,
    });
    crankerEvmWallet = createWalletClient({
      chain: localChain,
      account: crankerEvmAccount,
      transport,
    });
    unauthorizedDepositorWallet = createWalletClient({
      chain: localChain,
      account: unauthorizedDepositorAccount,
      transport,
    });

    // Deploy CrossChainGame implementation.
    const implHash = await ownerWallet.deployContract({
      chain: localChain,
      account: ownerAccount,
      abi: crossChainGameArtifact.abi,
      bytecode: crossChainGameArtifact.bytecode.object,
      args: [],
    });
    const implReceipt = await publicClient.waitForTransactionReceipt({
      hash: implHash,
    });
    assert.isDefined(implReceipt.contractAddress, "impl deployed");

    // Deploy ERC1967Proxy initialized with CrossChainGame.initialize(...).
    const initCalldata = encodeFunctionData({
      abi: crossChainGameArtifact.abi,
      functionName: "initialize",
      args: [
        bytesToHex(EVM_CHAIN_TAG),
        ownerAccount.address,
        operatorSignerAccount.address,
        treasuryAccount.address,
        TREASURY_SPLIT_BPS,
        STAKE_WEI,
        MAX_TRANCHE_WEI,
        DAILY_TRANCHE_CAP_WEI,
        MAX_CLAIM_WINDOW_SECS,
        SKEW_MARGIN_SECS,
      ],
    });
    const proxyHash = await ownerWallet.deployContract({
      chain: localChain,
      account: ownerAccount,
      abi: proxyArtifact.abi,
      bytecode: proxyArtifact.bytecode.object,
      args: [implReceipt.contractAddress!, initCalldata],
    });
    const proxyReceipt = await publicClient.waitForTransactionReceipt({
      hash: proxyHash,
    });
    assert.isDefined(proxyReceipt.contractAddress, "proxy deployed");
    evmProxyAddress = proxyReceipt.contractAddress!;

    // Verify configured chainTag, skew, and poolDeposit access control + float.
    const onchainTag = await publicClient.readContract({
      address: evmProxyAddress,
      abi: CROSS_CHAIN_GAME_ABI,
      functionName: "chainTag",
    });
    assert.equal(onchainTag, bytesToHex(EVM_CHAIN_TAG));
    assert.equal(
      await publicClient.readContract({
        address: evmProxyAddress,
        abi: CROSS_CHAIN_GAME_ABI,
        functionName: "skewMarginSecs",
      }),
      SKEW_MARGIN_SECS
    );

    await assertEvmReverts(
      () =>
        sendAndConfirmEvm(unauthorizedDepositorWallet, {
          address: evmProxyAddress,
          abi: crossChainGameArtifact.abi,
          functionName: "poolDeposit",
          value: POOL_FLOAT_WEI,
        }),
      "UnauthorizedPoolFunder",
      "non-owner/non-operator poolDeposit rejected"
    );

    await sendAndConfirmEvm(poolDepositorWallet, {
      address: evmProxyAddress,
      abi: crossChainGameArtifact.abi,
      functionName: "poolDeposit",
      value: POOL_FLOAT_WEI,
    });
    assert.equal(
      await publicClient.readContract({
        address: evmProxyAddress,
        abi: CROSS_CHAIN_GAME_ABI,
        functionName: "poolFree",
      }),
      POOL_FLOAT_WEI
    );

    // ── 2. Boot solana-bankrun loading ONLY target/deploy/coordination_game.so ──
    process.env.SBF_OUT_DIR ??= path.resolve(process.cwd(), "target/deploy");
    solContext = await start(
      [{ name: "coordination_game", programId: COORDINATION_GAME_PROGRAM_ID }],
      []
    );
    solProvider = new BankrunProvider(solContext);
    solProgram = new Program<CoordinationGame>(
      COORDINATION_GAME_IDL as unknown as CoordinationGame,
      solProvider
    );

    // Synchronize initial unix timestamp across BOTH chains before setup.
    const t0 =
      Math.max(await evmNow(), await solNow(), Math.floor(Date.now() / 1000)) +
      10;
    await warpBoth(t0);

    await fundSol(solTreasury, BigInt(0.1 * LAMPORTS_PER_SOL));
    await fundSol(solPoolOperator.publicKey, BigInt(5 * LAMPORTS_PER_SOL));
    await fundSol(solPlayer.publicKey, BigInt(5 * LAMPORTS_PER_SOL));
    await fundSol(solCranker.publicKey, BigInt(2 * LAMPORTS_PER_SOL));

    globalConfigPda = pda([Buffer.from("global_config")]);
    tournamentPda = pda([
      Buffer.from("tournament"),
      u64le(BigInt(TOURNAMENT_ID.toString())),
    ]);
    poolPda = pda([Buffer.from("xpool")]);
    dailyWindowPda = pda([Buffer.from("xpool_daily")]);
    poolShortfallPda = pda([Buffer.from("xpool_shortfall")]);

    const authority = solProvider.wallet.publicKey;
    await solProgram.methods
      .initialize()
      .accountsPartial({
        gameCounter: pda([Buffer.from("game_counter")]),
        authority,
        systemProgram: SystemProgram.programId,
      })
      .rpc();

    await solProgram.methods
      .initializeConfig(TREASURY_SPLIT_BPS)
      .accountsPartial({
        globalConfig: globalConfigPda,
        authority,
        matchmaker: authority,
        treasury: solTreasury,
        systemProgram: SystemProgram.programId,
      })
      .rpc();

    await solProgram.methods
      .createTournament(TOURNAMENT_ID, new BN(t0 - 60), new BN(t0 + 7 * 86_400))
      .accountsPartial({
        tournament: tournamentPda,
        authority,
        systemProgram: SystemProgram.programId,
      })
      .rpc();

    const operatorAddrBytes = hexToBytes(operatorSignerAccount.address);
    await solProgram.methods
      .initializeXpool(
        solPoolOperator.publicKey,
        toArray(operatorAddrBytes),
        new BN(MAX_TRANCHE_LAMPORTS.toString()),
        MAX_CLAIM_WINDOW_SECS,
        SKEW_MARGIN_SECS
      )
      .accountsPartial({
        pool: poolPda,
        globalConfig: globalConfigPda,
        authority,
        systemProgram: SystemProgram.programId,
      })
      .rpc();

    await solProgram.methods
      .initializeXpoolDailyWindow(new BN((TRANCHE_LAMPORTS * 100n).toString()))
      .accountsPartial({
        pool: poolPda,
        dailyWindow: dailyWindowPda,
        globalConfig: globalConfigPda,
        authority,
        systemProgram: SystemProgram.programId,
      })
      .rpc();

    await solProgram.methods
      .initXpoolShortfall()
      .accountsPartial({
        pool: poolPda,
        poolShortfall: poolShortfallPda,
        globalConfig: globalConfigPda,
        authority,
        systemProgram: SystemProgram.programId,
      })
      .rpc();

    await solProgram.methods
      .xpoolDeposit(new BN(POOL_FLOAT_LAMPORTS.toString()))
      .accountsPartial({
        pool: poolPda,
        funder: solPoolOperator.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .signers([solPoolOperator])
      .rpc();

    const solPool = await solProgram.account.xPayoutPool.fetch(poolPda);
    assert.equal(
      solPool.freeLamports.toString(),
      POOL_FLOAT_LAMPORTS.toString()
    );
  });

  after(async () => {
    if (anvilStop) {
      await anvilStop();
    }
  });

  it("1. co-signed cross-chain settle (both win directions) + close_xmatch rent reclaim", async () => {
    // ── 1a. Solana P1 wins (HETERO_P1_WINS), EVM P2 loses ──
    const t1a = await syncClocks();
    const mA = await createDualMatch({
      seed: "dual-localnet-settle-p1-wins",
      sessionSeedBase: 0x2100,
      now: t1a,
    });
    await lockDualMatch(mA);

    const outcomeA: OutcomeCert = {
      matchId: mA.matchId,
      matchLiveDigest: mA.liveDigest,
      outcomeKind: HETERO_P1_WINS,
      stepCount: TERMINAL_STEP_COUNT,
      p1Guess: 1,
      p2Guess: 0,
      firstCommitter: 1,
      matchupType: 1,
      transcriptHash: keccak256(toBytes("transcript:dual-settle-p1")),
    };
    const ocDigestA = outcomeDigest(outcomeA);
    const ocSigA0 = certSignDigest(mA.legASession, ocDigestA);
    const ocSigA1 = certSignDigest(mA.legBSession, ocDigestA);
    const ocSigA2Hex = await evmSignDigest(
      ANVIL_KEYS.operatorSigner,
      bytesToHex(ocDigestA)
    );
    const ocSigsASol = [ocSigA0, ocSigA1, Array.from(hexToBytes(ocSigA2Hex))];
    const ocSigsAEvm: [Hex, Hex, Hex] = [
      bytesToHex(Uint8Array.from(ocSigA0)),
      bytesToHex(Uint8Array.from(ocSigA1)),
      ocSigA2Hex,
    ];

    const solBeforeA = await readSolLedger();
    const solXmatchBeforeA = await solBalance(mA.xmatchPda);
    const solPoolStateBeforeA = await solProgram.account.xPayoutPool.fetch(
      poolPda
    );
    const evmBeforeA = await readEvmState();
    const evmPlayerBeforeA = await publicClient.getBalance({
      address: playerEvmAccount.address,
    });

    await solProgram.methods
      .settleXmatch(
        toSolanaCertNoAArg(mA.cert),
        toSolanaOutcomeArg(outcomeA),
        mA.liveSigsSol,
        ocSigsASol
      )
      .accountsPartial({
        xmatch: mA.xmatchPda,
        pool: poolPda,
        tournament: tournamentPda,
        playerProfile: mA.playerProfilePda,
        globalConfig: globalConfigPda,
        treasury: solTreasury,
        player: solPlayer.publicKey,
        cranker: solProvider.wallet.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .rpc();

    await sendAndConfirmEvm(crankerEvmWallet, {
      address: evmProxyAddress,
      abi: CROSS_CHAIN_GAME_ABI as unknown as Abi,
      functionName: "settle",
      args: [
        toEvmCertArg(mA.cert),
        toEvmOutcomeArg(outcomeA),
        mA.liveSigsEvm,
        ocSigsAEvm,
      ],
    });

    // Verify Settled status & exact lamport conservation on Solana.
    const solMatchAfterA = await solProgram.account.xChainMatch.fetch(
      mA.xmatchPda
    );
    assert.deepEqual(solMatchAfterA.status, { settled: {} });

    const solAfterA = await readSolLedger();
    const solXmatchAfterA = await solBalance(mA.xmatchPda);
    const solPoolStateAfterA = await solProgram.account.xPayoutPool.fetch(
      poolPda
    );

    const dSolPlayerA = solAfterA.player - solBeforeA.player;
    const dSolXmatchA = solXmatchAfterA - solXmatchBeforeA;
    const dSolPoolA = solAfterA.pool - solBeforeA.pool;
    const dSolTreasuryA = solAfterA.treasury - solBeforeA.treasury;
    const dSolTournamentA = solAfterA.tournament - solBeforeA.tournament;

    assert.equal(dSolPlayerA, STAKE_LAMPORTS + TRANCHE_LAMPORTS);
    assert.equal(dSolXmatchA, -STAKE_LAMPORTS);
    assert.equal(dSolPoolA, -TRANCHE_LAMPORTS);
    assert.equal(dSolTreasuryA, 0n);
    assert.equal(dSolTournamentA, 0n);
    assert.equal(
      dSolPlayerA + dSolXmatchA + dSolPoolA + dSolTreasuryA + dSolTournamentA,
      0n,
      "Solana exact lamport conservation on P1 WinAll"
    );
    assert.equal(
      BigInt(solPoolStateBeforeA.lockedLamports.toString()) -
        BigInt(solPoolStateAfterA.lockedLamports.toString()),
      TRANCHE_LAMPORTS
    );
    assert.equal(solXmatchAfterA, mA.xmatchRentLamports);
    const profileAfterA = await solProgram.account.playerProfile.fetch(
      mA.playerProfilePda
    );
    assert.equal(profileAfterA.wins.toString(), "1");

    // Verify Settled status & exact wei conservation on EVM (P2 LoseAll:
    // stake reimburses float pool, locked tranche released to poolFree).
    const evmMatchAfterA = await readEvmMatch(mA.matchIdHex);
    assert.equal(evmMatchAfterA.status, EVM_STATUS.Settled);

    const evmAfterA = await readEvmState();
    const evmPlayerAfterA = await publicClient.getBalance({
      address: playerEvmAccount.address,
    });
    assert.equal(evmPlayerAfterA - evmPlayerBeforeA, 0n);
    assert.equal(evmAfterA.contractEth - evmBeforeA.contractEth, 0n);
    assert.equal(evmBeforeA.poolLocked - evmAfterA.poolLocked, TRANCHE_WEI);
    assert.equal(
      evmAfterA.poolFree - evmBeforeA.poolFree,
      TRANCHE_WEI + STAKE_WEI
    );
    assert.equal(evmAfterA.prizePoolWei, evmBeforeA.prizePoolWei);
    assert.equal(evmAfterA.treasuryCredit, evmBeforeA.treasuryCredit);
    assert.equal(
      evmAfterA.contractEth,
      evmAfterA.poolFree +
        evmAfterA.poolLocked +
        evmAfterA.prizePoolWei +
        evmAfterA.treasuryCredit,
      "EVM contract wei balance == sum of all accounting buckets"
    );

    // close_xmatch MUST revert before match_deadline.
    await assertSolReverts(
      () => closeSolXmatch(mA),
      /XDeadlineNotReached/,
      "close_xmatch before match_deadline"
    );

    // Warp past match_deadline -> close_xmatch succeeds, returns PDA rent,
    // and account becomes null.
    await warpBoth(mA.matchDeadline + 1);
    const solPlayerPreCloseA = await solBalance(solPlayer.publicKey);
    await closeSolXmatch(mA);
    const solPlayerPostCloseA = await solBalance(solPlayer.publicKey);
    assert.equal(
      solPlayerPostCloseA - solPlayerPreCloseA,
      mA.xmatchRentLamports,
      "close_xmatch returns exact PDA rent to player"
    );
    assert.isNull(
      await solContext.banksClient.getAccount(mA.xmatchPda),
      "closed xmatch PDA account is null"
    );

    // ── 1b. EVM P2 wins (HETERO_P2_WINS), Solana P1 loses ──
    const t1b = await syncClocks();
    const mB = await createDualMatch({
      seed: "dual-localnet-settle-p2-wins",
      sessionSeedBase: 0x2200,
      now: t1b,
    });
    await lockDualMatch(mB);

    const outcomeB: OutcomeCert = {
      matchId: mB.matchId,
      matchLiveDigest: mB.liveDigest,
      outcomeKind: HETERO_P2_WINS,
      stepCount: TERMINAL_STEP_COUNT,
      p1Guess: 0,
      p2Guess: 1,
      firstCommitter: 2,
      matchupType: 1,
      transcriptHash: keccak256(toBytes("transcript:dual-settle-p2")),
    };
    const ocDigestB = outcomeDigest(outcomeB);
    const ocSigB0 = certSignDigest(mB.legASession, ocDigestB);
    const ocSigB1 = certSignDigest(mB.legBSession, ocDigestB);
    const ocSigB2Hex = await evmSignDigest(
      ANVIL_KEYS.operatorSigner,
      bytesToHex(ocDigestB)
    );
    const ocSigsBSol = [ocSigB0, ocSigB1, Array.from(hexToBytes(ocSigB2Hex))];
    const ocSigsBEvm: [Hex, Hex, Hex] = [
      bytesToHex(Uint8Array.from(ocSigB0)),
      bytesToHex(Uint8Array.from(ocSigB1)),
      ocSigB2Hex,
    ];

    const solBeforeB = await readSolLedger();
    const solXmatchBeforeB = await solBalance(mB.xmatchPda);
    const solPoolStateBeforeB = await solProgram.account.xPayoutPool.fetch(
      poolPda
    );
    const evmBeforeB = await readEvmState();
    const evmPlayerBeforeB = await publicClient.getBalance({
      address: playerEvmAccount.address,
    });

    await solProgram.methods
      .settleXmatch(
        toSolanaCertNoAArg(mB.cert),
        toSolanaOutcomeArg(outcomeB),
        mB.liveSigsSol,
        ocSigsBSol
      )
      .accountsPartial({
        xmatch: mB.xmatchPda,
        pool: poolPda,
        tournament: tournamentPda,
        playerProfile: mB.playerProfilePda,
        globalConfig: globalConfigPda,
        treasury: solTreasury,
        player: solPlayer.publicKey,
        cranker: solProvider.wallet.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .rpc();

    await sendAndConfirmEvm(crankerEvmWallet, {
      address: evmProxyAddress,
      abi: CROSS_CHAIN_GAME_ABI as unknown as Abi,
      functionName: "settle",
      args: [
        toEvmCertArg(mB.cert),
        toEvmOutcomeArg(outcomeB),
        mB.liveSigsEvm,
        ocSigsBEvm,
      ],
    });

    // Solana P1 LoseAll: 100% stake reimburses xpool, locked tranche released.
    const solAfterB = await readSolLedger();
    const solXmatchAfterB = await solBalance(mB.xmatchPda);
    const solPoolStateAfterB = await solProgram.account.xPayoutPool.fetch(
      poolPda
    );
    assert.deepEqual(
      (await solProgram.account.xChainMatch.fetch(mB.xmatchPda)).status,
      { settled: {} }
    );
    assert.equal(solAfterB.player - solBeforeB.player, 0n);
    assert.equal(solXmatchAfterB - solXmatchBeforeB, -STAKE_LAMPORTS);
    assert.equal(solAfterB.pool - solBeforeB.pool, STAKE_LAMPORTS);
    assert.equal(
      BigInt(solPoolStateAfterB.freeLamports.toString()) -
        BigInt(solPoolStateBeforeB.freeLamports.toString()),
      TRANCHE_LAMPORTS + STAKE_LAMPORTS
    );
    assert.equal(solPoolStateAfterB.lockedLamports.toString(), "0");
    const profileAfterB = await solProgram.account.playerProfile.fetch(
      mB.playerProfilePda
    );
    assert.equal(
      profileAfterB.wins.toString(),
      "1",
      "Solana P1 LoseAll does not increment wins"
    );

    // EVM P2 WinAll: playerEvm receives exact push payout stakeWei + trancheWei.
    const evmAfterB = await readEvmState();
    const evmPlayerAfterB = await publicClient.getBalance({
      address: playerEvmAccount.address,
    });
    assert.equal(
      (await readEvmMatch(mB.matchIdHex)).status,
      EVM_STATUS.Settled
    );
    assert.equal(evmPlayerAfterB - evmPlayerBeforeB, STAKE_WEI + TRANCHE_WEI);
    assert.equal(
      evmBeforeB.contractEth - evmAfterB.contractEth,
      STAKE_WEI + TRANCHE_WEI
    );
    assert.equal(evmAfterB.poolLocked, 0n);
    assert.equal(evmAfterB.poolFree, evmBeforeB.poolFree);
    assert.equal(
      await publicClient.readContract({
        address: evmProxyAddress,
        abi: CROSS_CHAIN_GAME_ABI,
        functionName: "withdrawable",
        args: [playerEvmAccount.address],
      }),
      0n,
      "push-preferred EOA payout leaves zero pull-payment residual"
    );
    assert.equal(
      evmAfterB.contractEth,
      evmAfterB.poolFree +
        evmAfterB.poolLocked +
        evmAfterB.prizePoolWei +
        evmAfterB.treasuryCredit,
      "EVM contract wei conservation on P2 WinAll"
    );

    await warpBoth(mB.matchDeadline + 1);
    const solPlayerPreCloseB = await solBalance(solPlayer.publicKey);
    await closeSolXmatch(mB);
    assert.equal(
      (await solBalance(solPlayer.publicKey)) - solPlayerPreCloseB,
      mB.xmatchRentLamports
    );
    assert.isNull(await solContext.banksClient.getAccount(mB.xmatchPda));
  });

  it("2. dual-chain refundNoCert / refund_xmatch_nocert + close_xmatch", async () => {
    const t2 = await syncClocks();
    const m = await createDualMatch({
      seed: "dual-localnet-refund-nocert",
      sessionSeedBase: 0x2300,
      now: t2,
    });

    const refundNoCertOpensAt = m.fundDeadline + 2 * SKEW_MARGIN_SECS;

    // Early refund attempts (immediately and just before fundDeadline + 2*skew)
    // MUST revert on BOTH chains.
    const callSolRefundNoCert = async () => {
      const attempt = solRetryCounter++;
      await solProgram.methods
        .refundXmatchNocert()
        .accountsPartial({
          xmatch: m.xmatchPda,
          player: solPlayer.publicKey,
          pool: poolPda,
        })
        .preInstructions([
          ComputeBudgetProgram.setComputeUnitLimit({
            units: 200_000 + attempt,
          }),
        ])
        .rpc();
    };

    const callEvmRefundNoCert = () =>
      sendAndConfirmEvm(crankerEvmWallet, {
        address: evmProxyAddress,
        abi: crossChainGameAbiWithErrors,
        functionName: "refundNoCert",
        args: [m.matchIdHex],
      });

    await assertSolReverts(
      callSolRefundNoCert,
      /XDeadlineNotReached/,
      "Solana early refund_xmatch_nocert"
    );
    await assertEvmReverts(
      callEvmRefundNoCert,
      "DeadlineNotReached",
      "EVM early refundNoCert"
    );

    await warpBoth(refundNoCertOpensAt - 5);
    await assertSolReverts(
      callSolRefundNoCert,
      /XDeadlineNotReached/,
      "Solana pre-2*skew refund_xmatch_nocert"
    );
    await assertEvmReverts(
      callEvmRefundNoCert,
      "DeadlineNotReached",
      "EVM pre-2*skew refundNoCert"
    );

    // Warp strictly past fundDeadline + 2*skew -> both chains refund exact stake.
    await warpBoth(refundNoCertOpensAt + 1);

    const solBefore = await readSolLedger();
    const solXmatchBefore = await solBalance(m.xmatchPda);
    const evmBefore = await readEvmState();
    const evmPlayerBefore = await publicClient.getBalance({
      address: playerEvmAccount.address,
    });

    await callSolRefundNoCert();
    await sendAndConfirmEvm(crankerEvmWallet, {
      address: evmProxyAddress,
      abi: CROSS_CHAIN_GAME_ABI as unknown as Abi,
      functionName: "refundNoCert",
      args: [m.matchIdHex],
    });

    const solAfter = await readSolLedger();
    const solXmatchAfter = await solBalance(m.xmatchPda);
    const evmAfter = await readEvmState();
    const evmPlayerAfter = await publicClient.getBalance({
      address: playerEvmAccount.address,
    });

    assert.deepEqual(
      (await solProgram.account.xChainMatch.fetch(m.xmatchPda)).status,
      { refundedNoCert: {} }
    );
    assert.equal(solAfter.player - solBefore.player, STAKE_LAMPORTS);
    assert.equal(solXmatchBefore - solXmatchAfter, STAKE_LAMPORTS);
    assert.equal(solAfter.pool, solBefore.pool, "Solana pool untouched");

    assert.equal(
      (await readEvmMatch(m.matchIdHex)).status,
      EVM_STATUS.RefundedNoCert
    );
    assert.equal(evmPlayerAfter - evmPlayerBefore, STAKE_WEI);
    assert.equal(evmBefore.contractEth - evmAfter.contractEth, STAKE_WEI);
    assert.equal(evmAfter.poolFree, evmBefore.poolFree, "EVM pool untouched");
    assert.equal(evmAfter.poolLocked, evmBefore.poolLocked);

    // Still before match_deadline -> close_xmatch reverts until matchDeadline + 1.
    await assertSolReverts(
      () => closeSolXmatch(m),
      /XDeadlineNotReached/,
      "close_xmatch on RefundedNoCert before match_deadline"
    );

    await warpBoth(m.matchDeadline + 1);
    const solPlayerPreClose = await solBalance(solPlayer.publicKey);
    await closeSolXmatch(m);
    assert.equal(
      (await solBalance(solPlayer.publicKey)) - solPlayerPreClose,
      m.xmatchRentLamports,
      "close_xmatch reclaims exact PDA rent after RefundedNoCert"
    );
    assert.isNull(await solContext.banksClient.getAccount(m.xmatchPda));
  });

  it("3. dual-chain refundTimeout / refund_xmatch_timeout + close_xmatch", async () => {
    const t3 = await syncClocks();
    const m = await createDualMatch({
      seed: "dual-localnet-refund-timeout",
      sessionSeedBase: 0x2400,
      now: t3,
    });
    await lockDualMatch(m);

    const timeoutOpensAt =
      m.matchDeadline +
      MAX_CLAIM_WINDOW_MULTIPLIER * MAX_CLAIM_WINDOW_SECS +
      2 * SKEW_MARGIN_SECS;

    const lockedEvmMatch = await readEvmMatch(m.matchIdHex);
    assert.equal(
      lockedEvmMatch.timeoutOpensAt,
      timeoutOpensAt,
      "EVM snapshotted timeoutOpensAt matches D + 8*W + 2*skew"
    );

    const callSolRefundTimeout = async () => {
      const attempt = solRetryCounter++;
      await solProgram.methods
        .refundXmatchTimeout()
        .accountsPartial({
          xmatch: m.xmatchPda,
          pool: poolPda,
          player: solPlayer.publicKey,
        })
        .preInstructions([
          ComputeBudgetProgram.setComputeUnitLimit({
            units: 200_000 + attempt,
          }),
        ])
        .rpc();
    };

    const callEvmRefundTimeout = () =>
      sendAndConfirmEvm(crankerEvmWallet, {
        address: evmProxyAddress,
        abi: crossChainGameAbiWithErrors,
        functionName: "refundTimeout",
        args: [m.matchIdHex],
      });

    // Warp past matchDeadline but strictly before timeoutOpensAt -> both revert.
    await warpBoth(timeoutOpensAt - 5);
    await assertSolReverts(
      callSolRefundTimeout,
      /XDeadlineNotReached/,
      "Solana refund_xmatch_timeout before timeoutOpensAt"
    );
    await assertEvmReverts(
      callEvmRefundTimeout,
      "DeadlineNotReached",
      "EVM refundTimeout before timeoutOpensAt"
    );

    // Instantaneous dual-chain warp past timeoutOpensAt (~18 min past matchDeadline).
    await warpBoth(timeoutOpensAt + 1);

    const solBefore = await readSolLedger();
    const solXmatchBefore = await solBalance(m.xmatchPda);
    const solPoolStateBefore = await solProgram.account.xPayoutPool.fetch(
      poolPda
    );
    const evmBefore = await readEvmState();
    const evmPlayerBefore = await publicClient.getBalance({
      address: playerEvmAccount.address,
    });

    await callSolRefundTimeout();
    await sendAndConfirmEvm(crankerEvmWallet, {
      address: evmProxyAddress,
      abi: CROSS_CHAIN_GAME_ABI as unknown as Abi,
      functionName: "refundTimeout",
      args: [m.matchIdHex],
    });

    // Verify RefundedTimeout, full stake return, and locked tranche released
    // back to free float on Solana.
    const solAfter = await readSolLedger();
    const solXmatchAfter = await solBalance(m.xmatchPda);
    const solPoolStateAfter = await solProgram.account.xPayoutPool.fetch(
      poolPda
    );
    assert.deepEqual(
      (await solProgram.account.xChainMatch.fetch(m.xmatchPda)).status,
      { refundedTimeout: {} }
    );
    assert.equal(solAfter.player - solBefore.player, STAKE_LAMPORTS);
    assert.equal(solXmatchBefore - solXmatchAfter, STAKE_LAMPORTS);
    assert.equal(solAfter.pool, solBefore.pool);
    assert.equal(
      BigInt(solPoolStateBefore.lockedLamports.toString()) -
        BigInt(solPoolStateAfter.lockedLamports.toString()),
      TRANCHE_LAMPORTS
    );
    assert.equal(
      BigInt(solPoolStateAfter.freeLamports.toString()) -
        BigInt(solPoolStateBefore.freeLamports.toString()),
      TRANCHE_LAMPORTS
    );
    assert.equal(solPoolStateAfter.lockedLamports.toString(), "0");

    // Verify RefundedTimeout, full stake return, and locked tranche released
    // back to free float on EVM.
    const evmAfter = await readEvmState();
    const evmPlayerAfter = await publicClient.getBalance({
      address: playerEvmAccount.address,
    });
    assert.equal(
      (await readEvmMatch(m.matchIdHex)).status,
      EVM_STATUS.RefundedTimeout
    );
    assert.equal(evmPlayerAfter - evmPlayerBefore, STAKE_WEI);
    assert.equal(evmBefore.contractEth - evmAfter.contractEth, STAKE_WEI);
    assert.equal(evmBefore.poolLocked - evmAfter.poolLocked, TRANCHE_WEI);
    assert.equal(evmAfter.poolFree - evmBefore.poolFree, TRANCHE_WEI);
    assert.equal(evmAfter.poolLocked, 0n);
    assert.equal(
      evmAfter.contractEth,
      evmAfter.poolFree +
        evmAfter.poolLocked +
        evmAfter.prizePoolWei +
        evmAfter.treasuryCredit,
      "EVM contract wei conservation after RefundedTimeout"
    );

    // Already past matchDeadline -> close_xmatch immediately closes PDA and
    // returns exact rent to player.
    const solPlayerPreClose = await solBalance(solPlayer.publicKey);
    await closeSolXmatch(m);
    assert.equal(
      (await solBalance(solPlayer.publicKey)) - solPlayerPreClose,
      m.xmatchRentLamports,
      "close_xmatch reclaims exact PDA rent after RefundedTimeout"
    );
    assert.isNull(await solContext.banksClient.getAccount(m.xmatchPda));
  });
});
