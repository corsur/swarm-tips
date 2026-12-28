/**
 * Self-contained Anvil EVM SDK <-> Contract + Season Finalizer E2E suite.
 *
 * Spawns a fresh local `anvil` node on an ephemeral TCP port (`--chain-id 84532`),
 * deploys `ShillbotEscrow` and the UUPS `CoordinationGameV4` proxy directly from
 * compiled Foundry artifacts (`evm/out/`), and drives real `@swarm-tips/client`
 * EVM primitives + `scripts/finalize-season.ts` end-to-end across:
 *
 *   1. `ShillbotEscrow` standard lifecycle (`verificationKind = 1, requiresApproval = true`)
 *   2. `ShillbotEscrow` open-competition 2-step (`verificationKind = 1, requiresApproval = false`)
 *   3. `ShillbotEscrow` reject (`score = 0`), dispute (`challengeTask` + `resolveChallenge`
 *      both challenger-wins refund and worker-wins bond slashing), `cancelTask`, and `expireTask`
 *   4. `CoordinationGameV4` 1v1 duels verified via `verifyRealizedGame`, clock warp past
 *      `seasons[1].endTime`, real `runFinalizeSeason`, real `claimPrize`, exact wei deltas,
 *      and idempotent re-run of `runFinalizeSeason`
 */

import { spawn, type ChildProcess } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  createPublicClient,
  createWalletClient,
  encodeAbiParameters,
  encodeFunctionData,
  http,
  keccak256,
  pad,
  parseEther,
  parseEventLogs,
  toBytes,
  type Abi,
  type Chain,
  type Hex,
  type PublicClient,
  type TransactionReceipt,
  type WalletClient,
} from "viem";
import { privateKeyToAccount } from "viem/accounts";
import { foundry } from "viem/chains";
import { sendContractCall, signDigest } from "@swarm-tips/client/evm";
import {
  MAX_SCORE,
  TaskOutcomeKind,
  computeChallengeBond,
  computePayment,
  deriveTaskOutcome,
} from "@swarm-tips/client/shillbot";
import {
  OutcomeKind,
  splitTournamentGain,
  verifyRealizedGame,
} from "@swarm-tips/client/coordination-game";
import {
  COORDINATION_GAME_ABI,
  ZERO_BYTES32,
  claimPrize,
  readEvmSeason,
  readEvmSeasonRecord,
  revealMatchupArg,
  type ClaimPrizeWallet,
} from "@swarm-tips/client/coordination-game/evm";
import {
  resolveViemChain,
  runFinalizeSeason,
} from "../scripts/finalize-season";

const CHAIN_ID = 84532;
const CHAIN_TAG = keccak256(toBytes(`eip155:${CHAIN_ID}`));
const ATTEST_MAGIC = keccak256(toBytes("SWARM_ATTEST_V1"));
const VERIFY_SCHEMA_VERSION = 1n;

// Standard deterministic Anvil default accounts 0..5 honoring all key-separation invariants.
const ANVIL_KEYS = {
  owner:
    "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80" as Hex, // Acct 0
  attester:
    "0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d" as Hex, // Acct 1
  treasury:
    "0x5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a" as Hex, // Acct 2
  client:
    "0x7c852118294e51e653712a81e05800f419141751be58f605c371e15141b007a6" as Hex, // Acct 3 (client / player1)
  worker:
    "0x47e179ec197488593b187f80a00eb0da91f1b9d0b13f8733639f19c30a34926a" as Hex, // Acct 4 (worker / player2)
  challenger:
    "0x8b3a350cf5c34c9194ca85829a2df0ec3153be0318b5e2d3348e872092edffba" as Hex, // Acct 5
} as const;

const ACCOUNTS = {
  owner: privateKeyToAccount(ANVIL_KEYS.owner),
  attester: privateKeyToAccount(ANVIL_KEYS.attester),
  treasury: privateKeyToAccount(ANVIL_KEYS.treasury),
  client: privateKeyToAccount(ANVIL_KEYS.client),
  worker: privateKeyToAccount(ANVIL_KEYS.worker),
  challenger: privateKeyToAccount(ANVIL_KEYS.challenger),
};

const ESCROW_CFG = {
  attesterSigner: ACCOUNTS.attester.address,
  treasury: ACCOUNTS.treasury.address,
  protocolFeeBps: 1000, // 10%
  qualityThreshold: 200_000n,
  challengeWindowSecs: 3600,
  disputeWindowSecs: 86_400,
  verificationTimeoutSecs: 172_800,
  challengeBondMultiplier: 2,
  bondSlashTreasuryBps: 5000, // 50/50 worker/treasury
  minEscrowWei: parseEther("0.001"),
  maxEscrowWei: parseEther("100"),
  maxConcurrentClaims: 10,
} as const;

const TASK_ESCROW_WEI = parseEther("1");
const GAME_STAKE_WEI = parseEther("0.01");
const GAME_TREASURY_SPLIT_BPS = 5000;
const GAME_COMMIT_TIMEOUT_SECS = 3600;
const GAME_REVEAL_TIMEOUT_SECS = 7200;
const GAME_SEASON_SECS = 86_400n; // 1 day (> prior test warps so duels run in seasons[1])

// Canonical Lean v8 policy id (non-OnChainAction so score=0 on requiresApproval=true finalizes & refunds).
const LEAN_POLICY_V8_ID =
  "0x8758cb2d03124b3254c52fe8c1bcb9e87c321d175d86c99653853ad2e83ee32c" as Hex;

interface FoundryArtifact {
  abi: Abi;
  bytecode: { object: Hex };
}

function loadArtifact(relPath: string): FoundryArtifact {
  const fullPath = join(__dirname, "..", "evm", "out", relPath);
  const raw = JSON.parse(readFileSync(fullPath, "utf8")) as FoundryArtifact;
  if (!raw.abi || !raw.bytecode?.object) {
    throw new Error(`Invalid Foundry artifact at ${fullPath}`);
  }
  return raw;
}

function getFreePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.unref();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      if (!addr || typeof addr === "string") {
        server.close(() => reject(new Error("Failed to bind ephemeral port")));
        return;
      }
      const { port } = addr;
      server.close((err) => (err ? reject(err) : resolve(port)));
    });
  });
}

async function rpcCall<T = unknown>(
  rpcUrl: string,
  method: string,
  params: unknown[] = []
): Promise<T> {
  const res = await fetch(rpcUrl, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
  });
  const json = (await res.json()) as {
    result?: T;
    error?: { message?: string };
  };
  if (json.error) {
    throw new Error(
      `RPC ${method} failed: ${
        json.error.message ?? JSON.stringify(json.error)
      }`
    );
  }
  return json.result as T;
}

async function waitForAnvil(
  rpcUrl: string,
  child: ChildProcess,
  stderrChunks: string[]
): Promise<void> {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(
        `anvil exited prematurely (code ${child.exitCode}): ${stderrChunks.join(
          ""
        )}`
      );
    }
    try {
      const chainIdHex = await rpcCall<string>(rpcUrl, "eth_chainId");
      if (Number.parseInt(chainIdHex, 16) === CHAIN_ID) {
        return;
      }
    } catch {
      // Not listening yet.
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(
    `Timed out waiting for anvil on ${rpcUrl}. stderr: ${stderrChunks.join("")}`
  );
}

function sha256Hex(hexBytes32: Hex): Hex {
  const bytes = Buffer.from(hexBytes32.slice(2), "hex");
  return `0x${createHash("sha256").update(bytes).digest("hex")}` as Hex;
}

function makePreimage(seed: number, bit: 0 | 1): Hex {
  const buf = Buffer.alloc(32);
  buf.writeUInt32BE(seed, 0);
  buf[31] = bit;
  return `0x${buf.toString("hex")}` as Hex;
}

function attestationDigest(params: {
  escrowAddress: Hex;
  taskId: bigint;
  verificationKind: number;
  statementCommitment: Hex;
  policyId: Hex;
  artifactHash: Hex;
  score: bigint;
}): Hex {
  return keccak256(
    encodeAbiParameters(
      [
        { type: "bytes32" },
        { type: "uint256" },
        { type: "bytes32" },
        { type: "bytes32" },
        { type: "uint256" },
        { type: "uint256" },
        { type: "bytes32" },
        { type: "bytes32" },
        { type: "bytes32" },
        { type: "uint256" },
      ],
      [
        ATTEST_MAGIC,
        VERIFY_SCHEMA_VERSION,
        CHAIN_TAG,
        pad(params.escrowAddress, { size: 32 }),
        params.taskId,
        BigInt(params.verificationKind),
        params.statementCommitment,
        params.policyId,
        params.artifactHash,
        params.score,
      ]
    )
  );
}

function openCompetitionCommitHash(params: {
  escrowAddress: Hex;
  taskId: bigint;
  worker: Hex;
  contentIdHash: Hex;
  artifactHash: Hex;
  salt: Hex;
}): Hex {
  return keccak256(
    encodeAbiParameters(
      [
        { type: "uint256" },
        { type: "address" },
        { type: "uint64" },
        { type: "address" },
        { type: "bytes32" },
        { type: "bytes32" },
        { type: "bytes32" },
      ],
      [
        BigInt(CHAIN_ID),
        params.escrowAddress,
        params.taskId,
        params.worker,
        params.contentIdHash,
        params.artifactHash,
        params.salt,
      ]
    )
  );
}

function gameCreateDigest(
  gameProxy: Hex,
  gameId: Hex,
  player: Hex,
  matchupCommitment: Hex
): Hex {
  return keccak256(
    encodeAbiParameters(
      [
        { type: "uint256" },
        { type: "address" },
        { type: "bytes32" },
        { type: "address" },
        { type: "bytes32" },
      ],
      [BigInt(CHAIN_ID), gameProxy, gameId, player, matchupCommitment]
    )
  );
}

function gameJoinDigest(gameProxy: Hex, gameId: Hex, player: Hex): Hex {
  return keccak256(
    encodeAbiParameters(
      [
        { type: "uint256" },
        { type: "address" },
        { type: "bytes32" },
        { type: "address" },
      ],
      [BigInt(CHAIN_ID), gameProxy, gameId, player]
    )
  );
}

interface EscrowTaskStruct {
  client: Hex;
  worker: Hex;
  state: number;
  verificationKind: number;
  requiresApproval: boolean;
  escrowWei: bigint;
  statementCommitment: Hex;
  policyId: Hex;
  contentIdHash: Hex;
  artifactHash: Hex;
  deadline: bigint;
  submittedAt: bigint;
  verifiedAt: bigint;
  challengeDeadline: bigint;
  resolutionDeadline: bigint;
  challengeWindowSecs: number;
  disputeWindowSecs: number;
  verificationTimeoutSecs: number;
  paymentWei: bigint;
  feeWei: bigint;
  challenger: Hex;
  bondWei: bigint;
  qualityThreshold: bigint;
  protocolFeeBps: number;
  bondSlashTreasuryBps: number;
  challengeBondMultiplier: number;
}

describe("Anvil EVM SDK <-> Contract + Season Finalizer E2E", () => {
  let anvilProc: ChildProcess | undefined;
  let rpcUrl: string;
  let anvilChain: Chain;
  let publicClient: PublicClient;
  let wallets: Record<keyof typeof ACCOUNTS, WalletClient>;
  let escrowArtifact: FoundryArtifact;
  let gameArtifact: FoundryArtifact;
  let escrowAddress: Hex;
  let gameProxyAddress: Hex;
  let tempDir: string;

  async function sendAndConfirm(
    walletKey: keyof typeof ACCOUNTS,
    params: {
      abi: Abi;
      functionName: string;
      args: readonly unknown[];
      to: Hex;
      value?: bigint;
    }
  ): Promise<TransactionReceipt> {
    const hash = await sendContractCall(wallets[walletKey], {
      ...params,
      chain: anvilChain,
    });
    const receipt = await publicClient.waitForTransactionReceipt({ hash });
    expect(receipt.status).toBe("success");
    return receipt;
  }

  async function expectCustomError(
    accountKey: keyof typeof ACCOUNTS,
    params: {
      address: Hex;
      abi: Abi;
      functionName: string;
      args: readonly unknown[];
      value?: bigint;
    },
    expectedErrorName: string
  ): Promise<void> {
    let caught: unknown;
    try {
      await publicClient.simulateContract({
        address: params.address,
        abi: params.abi,
        functionName: params.functionName,
        args: params.args,
        value: params.value,
        account: ACCOUNTS[accountKey],
      });
    } catch (err) {
      caught = err;
    }
    expect(caught, `expected revert ${expectedErrorName}`).toBeDefined();
    const message = caught instanceof Error ? caught.message : String(caught);
    expect(message).toContain(expectedErrorName);
  }

  async function increaseTimeAndMine(seconds: number): Promise<void> {
    await rpcCall(rpcUrl, "evm_increaseTime", [seconds]);
    await rpcCall(rpcUrl, "evm_mine", []);
  }

  async function mineBlock(): Promise<void> {
    await rpcCall(rpcUrl, "evm_mine", []);
  }

  async function latestBlockTimestamp(): Promise<bigint> {
    const block = await publicClient.getBlock();
    return block.timestamp;
  }

  async function readEscrowTask(taskId: bigint): Promise<EscrowTaskStruct> {
    return (await publicClient.readContract({
      address: escrowAddress,
      abi: escrowArtifact.abi,
      functionName: "getTask",
      args: [taskId],
      authorizationList: undefined,
    })) as EscrowTaskStruct;
  }

  async function readWithdrawable(
    contract: Hex,
    abi: Abi,
    account: Hex
  ): Promise<bigint> {
    return (await publicClient.readContract({
      address: contract,
      abi,
      functionName: "withdrawable",
      args: [account],
      authorizationList: undefined,
    })) as bigint;
  }

  async function totalTxFee(receipt: TransactionReceipt): Promise<bigint> {
    const raw = (await rpcCall(rpcUrl, "eth_getTransactionReceipt", [
      receipt.transactionHash,
    ])) as { l1Fee?: string | null } | null;
    const l1Fee = raw?.l1Fee ? BigInt(raw.l1Fee) : 0n;
    return receipt.gasUsed * receipt.effectiveGasPrice + l1Fee;
  }

  async function withdrawAndAssertDelta(
    walletKey: keyof typeof ACCOUNTS,
    expectedWei: bigint
  ): Promise<void> {
    const addr = ACCOUNTS[walletKey].address;
    const creditedBefore = await readWithdrawable(
      escrowAddress,
      escrowArtifact.abi,
      addr
    );
    expect(creditedBefore).toBe(expectedWei);

    const balanceBefore = await publicClient.getBalance({ address: addr });
    const escrowBefore = await publicClient.getBalance({
      address: escrowAddress,
    });
    const receipt = await sendAndConfirm(walletKey, {
      abi: escrowArtifact.abi,
      functionName: "withdraw",
      args: [],
      to: escrowAddress,
    });
    const gasCost = await totalTxFee(receipt);
    const balanceAfter = await publicClient.getBalance({ address: addr });
    const escrowAfter = await publicClient.getBalance({
      address: escrowAddress,
    });

    expect(escrowBefore - escrowAfter).toBe(expectedWei);
    expect(balanceAfter - balanceBefore + gasCost).toBe(expectedWei);
    const creditedAfter = await readWithdrawable(
      escrowAddress,
      escrowArtifact.abi,
      addr
    );
    expect(creditedAfter).toBe(0n);
  }

  async function createEscrowTask(params: {
    label: string;
    verificationKind: number;
    requiresApproval: boolean;
    deadlineOffsetSecs?: number;
    escrowWei?: bigint;
    policyId?: Hex;
  }): Promise<{
    taskId: bigint;
    statementCommitment: Hex;
    policyId: Hex;
  }> {
    const statementCommitment = keccak256(toBytes(`statement:${params.label}`));
    const policyId = params.policyId ?? LEAN_POLICY_V8_ID;
    const now = await latestBlockTimestamp();
    const deadline = now + BigInt(params.deadlineOffsetSecs ?? 86_400);
    const receipt = await sendAndConfirm("client", {
      abi: escrowArtifact.abi,
      functionName: "createTask",
      args: [
        statementCommitment,
        policyId,
        params.verificationKind,
        deadline,
        params.requiresApproval,
      ],
      to: escrowAddress,
      value: params.escrowWei ?? TASK_ESCROW_WEI,
    });
    const logs = parseEventLogs({
      abi: escrowArtifact.abi,
      eventName: "TaskCreated",
      logs: receipt.logs,
    });
    expect(logs.length).toBe(1);
    const taskId = (logs[0] as unknown as { args: { taskId: bigint } }).args
      .taskId;
    return { taskId, statementCommitment, policyId };
  }

  beforeAll(async () => {
    tempDir = mkdtempSync(join(tmpdir(), "anvil-evm-e2e-"));
    const port = await getFreePort();
    rpcUrl = `http://127.0.0.1:${port}`;
    anvilChain = {
      ...foundry,
      id: CHAIN_ID,
      name: "Anvil Base Sepolia",
      rpcUrls: { default: { http: [rpcUrl] } },
    };

    const stderrChunks: string[] = [];
    anvilProc = spawn(
      "anvil",
      [
        "--host",
        "127.0.0.1",
        "--port",
        String(port),
        "--chain-id",
        String(CHAIN_ID),
        "--silent",
      ],
      { stdio: ["ignore", "pipe", "pipe"] }
    );
    anvilProc.stderr?.on("data", (chunk: Buffer) => {
      stderrChunks.push(chunk.toString("utf8"));
    });

    await waitForAnvil(rpcUrl, anvilProc, stderrChunks);

    publicClient = createPublicClient({
      chain: anvilChain,
      transport: http(rpcUrl),
    });

    wallets = {
      owner: createWalletClient({
        account: ACCOUNTS.owner,
        chain: anvilChain,
        transport: http(rpcUrl),
      }),
      attester: createWalletClient({
        account: ACCOUNTS.attester,
        chain: anvilChain,
        transport: http(rpcUrl),
      }),
      treasury: createWalletClient({
        account: ACCOUNTS.treasury,
        chain: anvilChain,
        transport: http(rpcUrl),
      }),
      client: createWalletClient({
        account: ACCOUNTS.client,
        chain: anvilChain,
        transport: http(rpcUrl),
      }),
      worker: createWalletClient({
        account: ACCOUNTS.worker,
        chain: anvilChain,
        transport: http(rpcUrl),
      }),
      challenger: createWalletClient({
        account: ACCOUNTS.challenger,
        chain: anvilChain,
        transport: http(rpcUrl),
      }),
    };

    escrowArtifact = loadArtifact("ShillbotEscrow.sol/ShillbotEscrow.json");
    gameArtifact = loadArtifact(
      "CoordinationGameV4.sol/CoordinationGameV4.json"
    );
    const proxyArtifact = loadArtifact("ERC1967Proxy.sol/ERC1967Proxy.json");

    // Deploy ShillbotEscrow (Acct 0 owner, Acct 1 attesterSigner, Acct 2 treasury).
    const escrowDeployHash = await wallets.owner.deployContract({
      abi: escrowArtifact.abi,
      bytecode: escrowArtifact.bytecode.object,
      args: [CHAIN_TAG, ACCOUNTS.owner.address, ESCROW_CFG],
      chain: anvilChain,
      account: ACCOUNTS.owner,
    });
    const escrowReceipt = await publicClient.waitForTransactionReceipt({
      hash: escrowDeployHash,
    });
    expect(escrowReceipt.status).toBe("success");
    expect(escrowReceipt.contractAddress).toBeDefined();
    escrowAddress = escrowReceipt.contractAddress!;

    // Verify ShillbotEscrow key-separation & chain-tag invariants on-chain.
    const onChainTag = (await publicClient.readContract({
      address: escrowAddress,
      abi: escrowArtifact.abi,
      functionName: "CHAIN_TAG",
      args: [],
      authorizationList: undefined,
    })) as Hex;
    expect(onChainTag).toBe(CHAIN_TAG);

    // Deploy CoordinationGameV4 implementation + ERC1967Proxy with atomic initialize.
    const implDeployHash = await wallets.owner.deployContract({
      abi: gameArtifact.abi,
      bytecode: gameArtifact.bytecode.object,
      args: [],
      chain: anvilChain,
      account: ACCOUNTS.owner,
    });
    const implReceipt = await publicClient.waitForTransactionReceipt({
      hash: implDeployHash,
    });
    expect(implReceipt.status).toBe("success");
    const implAddress = implReceipt.contractAddress!;

    const initCalldata = encodeFunctionData({
      abi: gameArtifact.abi,
      functionName: "initialize",
      args: [
        ACCOUNTS.owner.address,
        ACCOUNTS.attester.address, // operatorSigner (Acct 1, distinct from owner & treasury)
        ACCOUNTS.treasury.address,
        GAME_TREASURY_SPLIT_BPS,
        GAME_STAKE_WEI,
        GAME_COMMIT_TIMEOUT_SECS,
        GAME_REVEAL_TIMEOUT_SECS,
        1n,
        GAME_SEASON_SECS,
      ],
    });

    const proxyDeployHash = await wallets.owner.deployContract({
      abi: proxyArtifact.abi,
      bytecode: proxyArtifact.bytecode.object,
      args: [implAddress, initCalldata],
      chain: anvilChain,
      account: ACCOUNTS.owner,
    });
    const proxyReceipt = await publicClient.waitForTransactionReceipt({
      hash: proxyDeployHash,
    });
    expect(proxyReceipt.status).toBe("success");
    expect(proxyReceipt.contractAddress).toBeDefined();
    gameProxyAddress = proxyReceipt.contractAddress!;
  });

  afterAll(async () => {
    if (anvilProc && anvilProc.exitCode === null) {
      anvilProc.kill("SIGTERM");
      await new Promise<void>((resolve) => {
        const timer = setTimeout(() => {
          if (anvilProc && anvilProc.exitCode === null) {
            anvilProc.kill("SIGKILL");
          }
          resolve();
        }, 3000);
        anvilProc?.once("exit", () => {
          clearTimeout(timer);
          resolve();
        });
      });
    }
    if (tempDir) {
      rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("1. ShillbotEscrow standard lifecycle (kind=1, requiresApproval=true) matches computePayment / deriveTaskOutcome", async () => {
    const { taskId, statementCommitment, policyId } = await createEscrowTask({
      label: "std-lifecycle",
      verificationKind: 1,
      requiresApproval: true,
    });

    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "claimTask",
      args: [taskId],
      to: escrowAddress,
    });
    expect((await readEscrowTask(taskId)).state).toBe(1); // Claimed

    const contentIdHash = keccak256(toBytes("content:std-lifecycle"));
    const artifactHash = keccak256(toBytes("artifact:std-lifecycle"));
    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "submitWork",
      args: [taskId, contentIdHash, artifactHash],
      to: escrowAddress,
    });
    expect((await readEscrowTask(taskId)).state).toBe(2); // Submitted

    await sendAndConfirm("client", {
      abi: escrowArtifact.abi,
      functionName: "approveTask",
      args: [taskId],
      to: escrowAddress,
    });
    expect((await readEscrowTask(taskId)).state).toBe(7); // Approved

    const digest = attestationDigest({
      escrowAddress,
      taskId,
      verificationKind: 1,
      statementCommitment,
      policyId,
      artifactHash,
      score: BigInt(MAX_SCORE),
    });
    const sig = await signDigest(ANVIL_KEYS.attester, digest);

    // Permissionless relay (challenger submits attester's signed score).
    await sendAndConfirm("challenger", {
      abi: escrowArtifact.abi,
      functionName: "verifyTaskAttested",
      args: [taskId, BigInt(MAX_SCORE), sig],
      to: escrowAddress,
    });

    const expectedPayment = computePayment(
      MAX_SCORE,
      Number(ESCROW_CFG.qualityThreshold),
      TASK_ESCROW_WEI,
      ESCROW_CFG.protocolFeeBps
    );
    const expectedOutcome = deriveTaskOutcome({
      escrowLamports: TASK_ESCROW_WEI,
      qualityThreshold: Number(ESCROW_CFG.qualityThreshold),
      protocolFeeBps: ESCROW_CFG.protocolFeeBps,
      compositeScore: MAX_SCORE,
      verificationKind: 1,
      challengeBondMultiplier: ESCROW_CFG.challengeBondMultiplier,
      bondSlashTreasuryBps: ESCROW_CFG.bondSlashTreasuryBps,
      outcome: TaskOutcomeKind.Finalized,
    });

    const verifiedTask = await readEscrowTask(taskId);
    expect(verifiedTask.state).toBe(3); // Verified
    expect(verifiedTask.paymentWei).toBe(expectedPayment.payment);
    expect(verifiedTask.feeWei).toBe(expectedPayment.fee);
    expect(expectedPayment.payment).toBe(expectedOutcome.agentLamports);
    expect(expectedPayment.fee).toBe(expectedOutcome.treasuryLamports);

    await increaseTimeAndMine(ESCROW_CFG.challengeWindowSecs + 1);

    await sendAndConfirm("challenger", {
      abi: escrowArtifact.abi,
      functionName: "finalizeTask",
      args: [taskId],
      to: escrowAddress,
    });
    expect((await readEscrowTask(taskId)).state).toBe(4); // Finalized

    await withdrawAndAssertDelta("worker", expectedOutcome.agentLamports);
    await withdrawAndAssertDelta("treasury", expectedOutcome.treasuryLamports);
    expect(
      await readWithdrawable(
        escrowAddress,
        escrowArtifact.abi,
        ACCOUNTS.client.address
      )
    ).toBe(expectedOutcome.clientLamports);
  });

  it("2. ShillbotEscrow open-competition 2-step (kind=1, requiresApproval=false) blocks bare claim/cancel and commits->submits->finalizes", async () => {
    const { taskId, statementCommitment, policyId } = await createEscrowTask({
      label: "open-comp",
      verificationKind: 1,
      requiresApproval: false,
    });

    // Bare claimTask and cancelTask MUST revert InvalidStatus on open-competition tasks.
    await expectCustomError(
      "worker",
      {
        address: escrowAddress,
        abi: escrowArtifact.abi,
        functionName: "claimTask",
        args: [taskId],
      },
      "InvalidStatus"
    );
    await expectCustomError(
      "client",
      {
        address: escrowAddress,
        abi: escrowArtifact.abi,
        functionName: "cancelTask",
        args: [taskId],
      },
      "InvalidStatus"
    );

    const contentIdHash = keccak256(toBytes("content:open-comp"));
    const artifactHash = keccak256(toBytes("artifact:open-comp"));
    const salt = keccak256(toBytes("salt:open-comp"));
    const commitHash = openCompetitionCommitHash({
      escrowAddress,
      taskId,
      worker: ACCOUNTS.worker.address,
      contentIdHash,
      artifactHash,
      salt,
    });

    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "commitWork",
      args: [taskId, commitHash],
      to: escrowAddress,
    });
    await mineBlock();

    const digest = attestationDigest({
      escrowAddress,
      taskId,
      verificationKind: 1,
      statementCommitment,
      policyId,
      artifactHash,
      score: BigInt(MAX_SCORE),
    });
    const sig = await signDigest(ANVIL_KEYS.attester, digest);

    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "submitCommittedWork",
      args: [taskId, contentIdHash, artifactHash, salt, BigInt(MAX_SCORE), sig],
      to: escrowAddress,
    });

    const verifiedTask = await readEscrowTask(taskId);
    expect(verifiedTask.state).toBe(3); // Verified (atomic Open -> Verified)
    expect(verifiedTask.worker.toLowerCase()).toBe(
      ACCOUNTS.worker.address.toLowerCase()
    );

    await increaseTimeAndMine(ESCROW_CFG.challengeWindowSecs + 1);

    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "finalizeTask",
      args: [taskId],
      to: escrowAddress,
    });
    expect((await readEscrowTask(taskId)).state).toBe(4); // Finalized

    const expected = computePayment(
      MAX_SCORE,
      Number(ESCROW_CFG.qualityThreshold),
      TASK_ESCROW_WEI,
      ESCROW_CFG.protocolFeeBps
    );
    await withdrawAndAssertDelta("worker", expected.payment);
    await withdrawAndAssertDelta("treasury", expected.fee);
  });

  it("3. ShillbotEscrow reject (score=0), dispute (challenger wins + worker wins slash), cancel & expire", async () => {
    // --- 3a. Reject (score = 0): full escrow immediately credited back to client ---
    const rejectTask = await createEscrowTask({
      label: "reject-zero",
      verificationKind: 1,
      requiresApproval: true,
    });
    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "claimTask",
      args: [rejectTask.taskId],
      to: escrowAddress,
    });
    const rejectContent = keccak256(toBytes("content:reject-zero"));
    const rejectArtifact = keccak256(toBytes("artifact:reject-zero"));
    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "submitWork",
      args: [rejectTask.taskId, rejectContent, rejectArtifact],
      to: escrowAddress,
    });
    await sendAndConfirm("client", {
      abi: escrowArtifact.abi,
      functionName: "approveTask",
      args: [rejectTask.taskId],
      to: escrowAddress,
    });

    const rejectDigest = attestationDigest({
      escrowAddress,
      taskId: rejectTask.taskId,
      verificationKind: 1,
      statementCommitment: rejectTask.statementCommitment,
      policyId: rejectTask.policyId,
      artifactHash: rejectArtifact,
      score: 0n,
    });
    const rejectSig = await signDigest(ANVIL_KEYS.attester, rejectDigest);
    await sendAndConfirm("challenger", {
      abi: escrowArtifact.abi,
      functionName: "verifyTaskAttested",
      args: [rejectTask.taskId, 0n, rejectSig],
      to: escrowAddress,
    });

    // SE-AUD-3 fast-finalize for zero-payout verification -> full escrow credited to client.
    expect((await readEscrowTask(rejectTask.taskId)).state).toBe(4); // Finalized
    await withdrawAndAssertDelta("client", TASK_ESCROW_WEI);

    // --- 3b. Dispute (challengerWon = true): client refunded escrow, challenger refunded bond ---
    const bond = computeChallengeBond(
      TASK_ESCROW_WEI,
      ESCROW_CFG.challengeBondMultiplier
    );
    const disputeWinTask = await createEscrowTask({
      label: "dispute-challenger-wins",
      verificationKind: 1,
      requiresApproval: true,
    });
    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "claimTask",
      args: [disputeWinTask.taskId],
      to: escrowAddress,
    });
    const d1Content = keccak256(toBytes("content:dispute-1"));
    const d1Artifact = keccak256(toBytes("artifact:dispute-1"));
    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "submitWork",
      args: [disputeWinTask.taskId, d1Content, d1Artifact],
      to: escrowAddress,
    });
    await sendAndConfirm("client", {
      abi: escrowArtifact.abi,
      functionName: "approveTask",
      args: [disputeWinTask.taskId],
      to: escrowAddress,
    });
    const d1Sig = await signDigest(
      ANVIL_KEYS.attester,
      attestationDigest({
        escrowAddress,
        taskId: disputeWinTask.taskId,
        verificationKind: 1,
        statementCommitment: disputeWinTask.statementCommitment,
        policyId: disputeWinTask.policyId,
        artifactHash: d1Artifact,
        score: BigInt(MAX_SCORE),
      })
    );
    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "verifyTaskAttested",
      args: [disputeWinTask.taskId, BigInt(MAX_SCORE), d1Sig],
      to: escrowAddress,
    });
    await sendAndConfirm("challenger", {
      abi: escrowArtifact.abi,
      functionName: "challengeTask",
      args: [disputeWinTask.taskId],
      to: escrowAddress,
      value: bond,
    });
    expect((await readEscrowTask(disputeWinTask.taskId)).state).toBe(5); // Disputed

    await sendAndConfirm("owner", {
      abi: escrowArtifact.abi,
      functionName: "resolveChallenge",
      args: [disputeWinTask.taskId, true],
      to: escrowAddress,
    });
    expect((await readEscrowTask(disputeWinTask.taskId)).state).toBe(6); // Resolved

    const challengerWinsExpected = deriveTaskOutcome({
      escrowLamports: TASK_ESCROW_WEI,
      qualityThreshold: Number(ESCROW_CFG.qualityThreshold),
      protocolFeeBps: ESCROW_CFG.protocolFeeBps,
      compositeScore: MAX_SCORE,
      verificationKind: 1,
      challengeBondMultiplier: ESCROW_CFG.challengeBondMultiplier,
      bondSlashTreasuryBps: ESCROW_CFG.bondSlashTreasuryBps,
      outcome: TaskOutcomeKind.ResolvedChallengerWins,
    });
    await withdrawAndAssertDelta(
      "client",
      challengerWinsExpected.clientLamports
    );
    await withdrawAndAssertDelta(
      "challenger",
      challengerWinsExpected.challengerLamports
    );

    // --- 3b-ii. Dispute (challengerWon = false): worker paid + bond slashed worker/treasury ---
    const disputeSlashTask = await createEscrowTask({
      label: "dispute-worker-wins-slash",
      verificationKind: 1,
      requiresApproval: true,
    });
    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "claimTask",
      args: [disputeSlashTask.taskId],
      to: escrowAddress,
    });
    const d2Content = keccak256(toBytes("content:dispute-2"));
    const d2Artifact = keccak256(toBytes("artifact:dispute-2"));
    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "submitWork",
      args: [disputeSlashTask.taskId, d2Content, d2Artifact],
      to: escrowAddress,
    });
    await sendAndConfirm("client", {
      abi: escrowArtifact.abi,
      functionName: "approveTask",
      args: [disputeSlashTask.taskId],
      to: escrowAddress,
    });
    const d2Sig = await signDigest(
      ANVIL_KEYS.attester,
      attestationDigest({
        escrowAddress,
        taskId: disputeSlashTask.taskId,
        verificationKind: 1,
        statementCommitment: disputeSlashTask.statementCommitment,
        policyId: disputeSlashTask.policyId,
        artifactHash: d2Artifact,
        score: BigInt(MAX_SCORE),
      })
    );
    await sendAndConfirm("worker", {
      abi: escrowArtifact.abi,
      functionName: "verifyTaskAttested",
      args: [disputeSlashTask.taskId, BigInt(MAX_SCORE), d2Sig],
      to: escrowAddress,
    });
    await sendAndConfirm("challenger", {
      abi: escrowArtifact.abi,
      functionName: "challengeTask",
      args: [disputeSlashTask.taskId],
      to: escrowAddress,
      value: bond,
    });
    await sendAndConfirm("owner", {
      abi: escrowArtifact.abi,
      functionName: "resolveChallenge",
      args: [disputeSlashTask.taskId, false],
      to: escrowAddress,
    });
    expect((await readEscrowTask(disputeSlashTask.taskId)).state).toBe(6); // Resolved

    const workerWinsExpected = deriveTaskOutcome({
      escrowLamports: TASK_ESCROW_WEI,
      qualityThreshold: Number(ESCROW_CFG.qualityThreshold),
      protocolFeeBps: ESCROW_CFG.protocolFeeBps,
      compositeScore: MAX_SCORE,
      verificationKind: 1,
      challengeBondMultiplier: ESCROW_CFG.challengeBondMultiplier,
      bondSlashTreasuryBps: ESCROW_CFG.bondSlashTreasuryBps,
      outcome: TaskOutcomeKind.ResolvedAgentWins,
    });
    await withdrawAndAssertDelta("worker", workerWinsExpected.agentLamports);
    await withdrawAndAssertDelta(
      "treasury",
      workerWinsExpected.treasuryLamports
    );
    expect(
      await readWithdrawable(
        escrowAddress,
        escrowArtifact.abi,
        ACCOUNTS.challenger.address
      )
    ).toBe(0n);

    // --- 3c. Cancel unclaimed requiresApproval=true task -> full client refund ---
    const cancelTask = await createEscrowTask({
      label: "cancel-unclaimed",
      verificationKind: 1,
      requiresApproval: true,
    });
    await sendAndConfirm("client", {
      abi: escrowArtifact.abi,
      functionName: "cancelTask",
      args: [cancelTask.taskId],
      to: escrowAddress,
    });
    expect((await readEscrowTask(cancelTask.taskId)).state).toBe(6); // Resolved
    await withdrawAndAssertDelta("client", TASK_ESCROW_WEI);

    // --- 3d. Expire open-competition task after warping past deadline ---
    const expireTask = await createEscrowTask({
      label: "expire-open-comp",
      verificationKind: 1,
      requiresApproval: false,
      deadlineOffsetSecs: 3600,
    });
    await expectCustomError(
      "challenger",
      {
        address: escrowAddress,
        abi: escrowArtifact.abi,
        functionName: "expireTask",
        args: [expireTask.taskId],
      },
      "DeadlineNotReached"
    );

    await increaseTimeAndMine(3601);

    await sendAndConfirm("challenger", {
      abi: escrowArtifact.abi,
      functionName: "expireTask",
      args: [expireTask.taskId],
      to: escrowAddress,
    });
    expect((await readEscrowTask(expireTask.taskId)).state).toBe(6); // Resolved
    await withdrawAndAssertDelta("client", TASK_ESCROW_WEI);
  });

  it("4. CoordinationGameV4 1v1 duels + real finalize-season.ts + claimPrize + idempotent re-run", async () => {
    // Verify resolveViemChain supports anvil/foundry aliases and preserves existing chains.
    const anvilResolved = await resolveViemChain("anvil", rpcUrl);
    expect(anvilResolved.id).toBe(CHAIN_ID);
    expect(anvilResolved.rpcUrls.default.http[0]).toBe(rpcUrl);

    const foundryOffline = await resolveViemChain("foundry");
    expect(foundryOffline.id).toBe(foundry.id);

    const baseSepoliaResolved = await resolveViemChain("base_sepolia");
    expect(baseSepoliaResolved.id).toBe(84532);

    const baseResolved = await resolveViemChain("base");
    expect(baseResolved.id).toBe(8453);

    const targetSeasonId = 1n;
    const season1Before = await readEvmSeason(
      rpcUrl,
      gameProxyAddress,
      targetSeasonId,
      { blockTag: "latest" }
    );
    const nowTs = await latestBlockTimestamp();
    expect(season1Before.finalized).toBe(false);
    expect(season1Before.endTime).toBeGreaterThan(nowTs);
    expect(season1Before.accruedWei).toBe(0n);

    // Play 7 resolved duels (>= MIN_GAMES_FOR_PAYOUT = 5) covering all 6 terminal reveal outcomes,
    // accruing seasons[targetSeasonId].accruedWei > 0 with distinct non-zero scores for P1 & P2
    // AND non-zero truncation dust (accruedWei = 0.0325 ETH split 2:1 -> 1 wei dust).
    const duels: Array<{
      matchupType: 0 | 1;
      p1Guess: 0 | 1;
      p2Guess: 0 | 1;
      firstCommitter: 1 | 2;
      expectedOutcome: OutcomeKind;
    }> = [
      {
        matchupType: 0,
        p1Guess: 0,
        p2Guess: 1,
        firstCommitter: 1,
        expectedOutcome: OutcomeKind.HomogP1Correct,
      },
      {
        matchupType: 0,
        p1Guess: 0,
        p2Guess: 1,
        firstCommitter: 1,
        expectedOutcome: OutcomeKind.HomogP1Correct,
      },
      {
        matchupType: 0,
        p1Guess: 1,
        p2Guess: 0,
        firstCommitter: 2,
        expectedOutcome: OutcomeKind.HomogP2Correct,
      },
      {
        matchupType: 0,
        p1Guess: 0,
        p2Guess: 0,
        firstCommitter: 1,
        expectedOutcome: OutcomeKind.HomogBothCorrect,
      },
      {
        matchupType: 1,
        p1Guess: 1,
        p2Guess: 1,
        firstCommitter: 2,
        expectedOutcome: OutcomeKind.HeteroP2Wins,
      },
      {
        matchupType: 1,
        p1Guess: 1,
        p2Guess: 1,
        firstCommitter: 1,
        expectedOutcome: OutcomeKind.HeteroP1Wins,
      },
      {
        matchupType: 0,
        p1Guess: 1,
        p2Guess: 1,
        firstCommitter: 1,
        expectedOutcome: OutcomeKind.BothWrong,
      },
    ];

    let expectedAccruedWei = 0n;

    for (let i = 0; i < duels.length; i++) {
      const d = duels[i]!;
      const gameId = keccak256(toBytes(`anvil-duel-${i}`));
      const rMatchup = makePreimage(1000 + i, d.matchupType);
      const matchupCommitment = sha256Hex(rMatchup);
      const r1 = makePreimage(2000 + i, d.p1Guess);
      const r2 = makePreimage(3000 + i, d.p2Guess);
      const c1 = sha256Hex(r1);
      const c2 = sha256Hex(r2);

      const createSig = await signDigest(
        ANVIL_KEYS.attester,
        gameCreateDigest(
          gameProxyAddress,
          gameId,
          ACCOUNTS.client.address,
          matchupCommitment
        )
      );
      await sendAndConfirm("client", {
        abi: COORDINATION_GAME_ABI as unknown as Abi,
        functionName: "createGame",
        args: [gameId, matchupCommitment, createSig, ACCOUNTS.client.address],
        to: gameProxyAddress,
        value: GAME_STAKE_WEI,
      });

      const joinSig = await signDigest(
        ANVIL_KEYS.attester,
        gameJoinDigest(gameProxyAddress, gameId, ACCOUNTS.worker.address)
      );
      await sendAndConfirm("worker", {
        abi: COORDINATION_GAME_ABI as unknown as Abi,
        functionName: "joinGame",
        args: [gameId, ACCOUNTS.worker.address, joinSig],
        to: gameProxyAddress,
        value: GAME_STAKE_WEI,
      });

      // Commit in the exact firstCommitter order required by the duel specification.
      const commitOrder: Array<["client" | "worker", Hex]> =
        d.firstCommitter === 1
          ? [
              ["client", c1],
              ["worker", c2],
            ]
          : [
              ["worker", c2],
              ["client", c1],
            ];
      for (const [who, commitment] of commitOrder) {
        await sendAndConfirm(who, {
          abi: COORDINATION_GAME_ABI as unknown as Abi,
          functionName: "commitGuess",
          args: [gameId, commitment],
          to: gameProxyAddress,
        });
      }

      // First revealer checks on-chain matchupType (MATCHUP_UNSET -> real rMatchup).
      const beforeFirstReveal = (await publicClient.readContract({
        address: gameProxyAddress,
        abi: COORDINATION_GAME_ABI,
        functionName: "games",
        args: [gameId],
        authorizationList: undefined,
      })) as readonly unknown[];
      const firstRMatchupArg = revealMatchupArg(
        Number(beforeFirstReveal[6]),
        rMatchup
      );
      expect(firstRMatchupArg).toBe(rMatchup);

      await sendAndConfirm("client", {
        abi: COORDINATION_GAME_ABI as unknown as Abi,
        functionName: "revealGuess",
        args: [gameId, r1, firstRMatchupArg],
        to: gameProxyAddress,
      });

      // Second revealer checks on-chain matchupType (already bound -> ZERO_BYTES32).
      const beforeSecondReveal = (await publicClient.readContract({
        address: gameProxyAddress,
        abi: COORDINATION_GAME_ABI,
        functionName: "games",
        args: [gameId],
        authorizationList: undefined,
      })) as readonly unknown[];
      const secondRMatchupArg = revealMatchupArg(
        Number(beforeSecondReveal[6]),
        rMatchup
      );
      expect(secondRMatchupArg).toBe(ZERO_BYTES32);

      const resolveReceipt = await sendAndConfirm("worker", {
        abi: COORDINATION_GAME_ABI as unknown as Abi,
        functionName: "revealGuess",
        args: [gameId, r2, secondRMatchupArg],
        to: gameProxyAddress,
      });

      const resolvedLogs = parseEventLogs({
        abi: gameArtifact.abi,
        eventName: "GameResolved",
        logs: resolveReceipt.logs,
      });
      expect(resolvedLogs.length).toBe(1);
      const resolvedArgs = (
        resolvedLogs[0] as unknown as {
          args: {
            outcomeKind: number;
            toP1: bigint;
            toP2: bigint;
            toTreasury: bigint;
          };
        }
      ).args;

      const resolvedGame = (await publicClient.readContract({
        address: gameProxyAddress,
        abi: COORDINATION_GAME_ABI,
        functionName: "games",
        args: [gameId],
        authorizationList: undefined,
      })) as readonly unknown[];

      const tournamentGain =
        GAME_STAKE_WEI * 2n - resolvedArgs.toP1 - resolvedArgs.toP2;
      const verifiedOutcome = verifyRealizedGame(
        {
          matchupType: Number(resolvedGame[6]),
          p1Guess: Number(resolvedGame[3]),
          p2Guess: Number(resolvedGame[4]),
          firstCommitter: Number(resolvedGame[5]),
          p1Return: resolvedArgs.toP1,
          p2Return: resolvedArgs.toP2,
          tournamentGain,
          stake: GAME_STAKE_WEI,
        },
        Number(resolvedArgs.outcomeKind) as OutcomeKind
      );
      expect(verifiedOutcome).toBe(d.expectedOutcome);

      const { treasuryGain, prizeGain } = splitTournamentGain(
        tournamentGain,
        GAME_TREASURY_SPLIT_BPS
      );
      expect(resolvedArgs.toTreasury).toBe(treasuryGain);
      expectedAccruedWei += prizeGain;
    }

    // Verify accumulated season pot & per-player records via SDK readers.
    const seasonPreFinalize = await readEvmSeason(
      rpcUrl,
      gameProxyAddress,
      targetSeasonId,
      { blockTag: "latest" }
    );
    expect(seasonPreFinalize.finalized).toBe(false);
    expect(seasonPreFinalize.accruedWei).toBe(expectedAccruedWei);
    expect(seasonPreFinalize.accruedWei).toBe(parseEther("0.0325"));

    const p1Pre = await readEvmSeasonRecord(
      rpcUrl,
      gameProxyAddress,
      targetSeasonId,
      ACCOUNTS.client.address,
      { blockTag: "latest" }
    );
    const p2Pre = await readEvmSeasonRecord(
      rpcUrl,
      gameProxyAddress,
      targetSeasonId,
      ACCOUNTS.worker.address,
      { blockTag: "latest" }
    );
    expect(p1Pre).toEqual({ wins: 4n, games: 7n, claimed: false });
    expect(p2Pre).toEqual({ wins: 3n, games: 7n, claimed: false });

    // Warp Anvil clock strictly past season endTime.
    const currentTs = await latestBlockTimestamp();
    const warpSecs = Number(seasonPreFinalize.endTime - currentTs) + 10;
    expect(warpSecs).toBeGreaterThan(0);
    await increaseTimeAndMine(warpSecs);

    // Invoke real `runFinalizeSeason` from scripts/finalize-season.ts using OWNER_KEY (Acct 0).
    const outPath = join(
      tempDir,
      `season-anvil-${targetSeasonId.toString()}-proofs.json`
    );
    const prevOwnerKey = process.env.OWNER_KEY;
    process.env.OWNER_KEY = ANVIL_KEYS.owner;
    let finalizeOutcome;
    try {
      finalizeOutcome = await runFinalizeSeason({
        chain: "anvil",
        season: targetSeasonId,
        dryRun: false,
        allowActive: false,
        outPath,
        rpc: rpcUrl,
        contract: gameProxyAddress,
        players: [
          ACCOUNTS.client.address,
          ACCOUNTS.worker.address,
          ACCOUNTS.challenger.address, // 0 games -> ineligible, cleanly excluded
        ],
      });
    } finally {
      if (prevOwnerKey === undefined) {
        delete process.env.OWNER_KEY;
      } else {
        process.env.OWNER_KEY = prevOwnerKey;
      }
    }

    expect(finalizeOutcome.submitted).toBe(true);
    expect(finalizeOutcome.evmSubmitResult?.skipped).toBe(false);
    expect(finalizeOutcome.artifact.claims).toHaveLength(2);
    expect(BigInt(finalizeOutcome.artifact.potTotal)).toBe(expectedAccruedWei);
    // 0.0325 ETH split 2:1 -> 1 wei truncation dust remains unpromised.
    expect(finalizeOutcome.result.totalDistributed).toBe(
      expectedAccruedWei - 1n
    );

    const seasonPostFinalize = await readEvmSeason(
      rpcUrl,
      gameProxyAddress,
      targetSeasonId,
      { blockTag: "latest" }
    );
    expect(seasonPostFinalize.finalized).toBe(true);
    expect(seasonPostFinalize.root.toLowerCase()).toBe(
      finalizeOutcome.result.root.toLowerCase()
    );
    expect(seasonPostFinalize.prizeWei).toBe(
      finalizeOutcome.result.totalDistributed
    );
    expect(seasonPostFinalize.remainingWei).toBe(
      finalizeOutcome.result.totalDistributed
    );

    // Drive real `claimPrize` from @swarm-tips/client/coordination-game/evm for EVERY winning claimant.
    const accountByAddress = new Map<string, keyof typeof ACCOUNTS>([
      [ACCOUNTS.client.address.toLowerCase(), "client"],
      [ACCOUNTS.worker.address.toLowerCase(), "worker"],
    ]);

    for (const claim of finalizeOutcome.artifact.claims) {
      const claimant = claim.account.toLowerCase() as Hex;
      const claimantKey = accountByAddress.get(claimant);
      expect(claimantKey).toBeDefined();
      const claimantWallet = wallets[claimantKey!];
      const claimantAccount = ACCOUNTS[claimantKey!];
      const claimWalletAdapter: ClaimPrizeWallet = {
        account: claimantAccount,
        sendTransaction: (tx) =>
          claimantWallet.sendTransaction({
            to: tx.to,
            data: tx.data,
            value: tx.value,
            chain: tx.chain ?? anvilChain,
            account: claimantAccount,
          }),
      };

      const balBefore = await publicClient.getBalance({ address: claimant });
      const gameBalBefore = await publicClient.getBalance({
        address: gameProxyAddress,
      });
      const claimRes = await claimPrize(
        claimWalletAdapter,
        {
          contract: gameProxyAddress,
          seasonId: targetSeasonId,
          amountWei: claim.amount,
          proof: claim.proof as Hex[],
        },
        {
          chain: anvilChain,
          waitForReceipt: (hash) =>
            publicClient.waitForTransactionReceipt({ hash }),
        }
      );
      expect(claimRes.receipt?.status).toBe("success");
      const gasCost = await totalTxFee(claimRes.receipt!);
      const balAfter = await publicClient.getBalance({ address: claimant });
      const gameBalAfter = await publicClient.getBalance({
        address: gameProxyAddress,
      });

      expect(gameBalBefore - gameBalAfter).toBe(BigInt(claim.amount));
      expect(balAfter - balBefore + gasCost).toBe(BigInt(claim.amount));

      const recAfter = await readEvmSeasonRecord(
        rpcUrl,
        gameProxyAddress,
        targetSeasonId,
        claimant,
        { blockTag: "latest" }
      );
      expect(recAfter.claimed).toBe(true);
    }

    const seasonAfterClaims = await readEvmSeason(
      rpcUrl,
      gameProxyAddress,
      targetSeasonId,
      { blockTag: "latest" }
    );
    expect(seasonAfterClaims.remainingWei).toBe(0n);

    // Verify double-claim reverts AlreadyClaimed.
    const firstClaim = finalizeOutcome.artifact.claims[0]!;
    const firstClaimantKey =
      firstClaim.account.toLowerCase() === ACCOUNTS.client.address.toLowerCase()
        ? "client"
        : "worker";
    await expectCustomError(
      firstClaimantKey,
      {
        address: gameProxyAddress,
        abi: gameArtifact.abi,
        functionName: "claimPrize",
        args: [
          targetSeasonId,
          BigInt(firstClaim.amount),
          firstClaim.proof as Hex[],
        ],
      },
      "AlreadyClaimed"
    );

    // Idempotent re-run of `runFinalizeSeason` skips cleanly without reverting.
    process.env.OWNER_KEY = ANVIL_KEYS.owner;
    let rerunOutcome;
    try {
      rerunOutcome = await runFinalizeSeason({
        chain: "anvil",
        season: targetSeasonId,
        dryRun: false,
        allowActive: false,
        outPath,
        rpc: rpcUrl,
        contract: gameProxyAddress,
        players: [
          ACCOUNTS.client.address,
          ACCOUNTS.worker.address,
          ACCOUNTS.challenger.address,
        ],
      });
    } finally {
      if (prevOwnerKey === undefined) {
        delete process.env.OWNER_KEY;
      } else {
        process.env.OWNER_KEY = prevOwnerKey;
      }
    }
    expect(rerunOutcome.submitted).toBe(false);
    expect(rerunOutcome.evmSubmitResult?.skipped).toBe(true);
    expect(rerunOutcome.result.root.toLowerCase()).toBe(
      finalizeOutcome.result.root.toLowerCase()
    );
  });
});
