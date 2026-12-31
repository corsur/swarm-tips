/**
 * Live Base Sepolia e2e for ShillbotEscrow — the deterministic ATTESTED
 * lifecycle end-to-end against the deployed contract, proving the
 * cross-language attester → on-chain `ecrecover` path: an off-chain signer
 * (mirroring chain-core `cosign::sign_digest_eth`, v=27/28) signs the
 * VerifyLib attestation digest, and the deployed bytecode's
 * `verifyTaskAttested` accepts it and pins the payout.
 *
 *   createTask(kind=1) → claimTask (worker) → submitWork → verifyTaskAttested
 *   (attester sig) → finalize (after the 60s challenge window) → assert the
 *   worker's withdrawable = escrow − fee.
 *
 * Roles (funded Base Sepolia keys): xchain-testnet = owner + client;
 * evmgame-player-a = worker AND treasury (demo overlap — so the worker's
 * post-finalize withdrawable is payment + fee = the full escrow; in production
 * the treasury is a distinct DAO address); evmgame-player-b = the attester
 * signer configured on the deployed contract. The attestation digest binds the
 * deployed contract address, so a signature can't replay to another instance.
 *
 * NOT a CI test (real testnet gas + a 60s wait). Run:
 *   ESCROW_ADDR=0x… npx tsx tests/live/shillbot-escrow-testnet.ts
 */
import { readFileSync } from "fs";
import { createHash } from "crypto";
import {
  createPublicClient,
  createWalletClient,
  http,
  encodeAbiParameters,
  encodeFunctionData,
  keccak256,
  parseAbi,
  parseEventLogs,
  type Hex,
  type Address,
  type PublicClient,
  type TransactionReceipt,
} from "viem";
import { privateKeyToAccount } from "viem/accounts";
import { baseSepolia } from "viem/chains";
import {
  pinnedGameReader,
  sendConfirmedTx,
  type FallbackReader,
  type PinnedReader,
  type TxSender,
} from "@swarm-tips/client/evm";
import {
  assertClusterAndWalletGuard,
  resolveTestnetEvmRpc,
} from "../../scripts/e2e/_guard";

const RPC = resolveTestnetEvmRpc("https://sepolia.base.org");
const ESCROW = (process.env.ESCROW_ADDR ??
  "0xaFe061778f9A76fCe7da4124dC89DAF8309E5F3c") as Address;
const CAIP2 = "eip155:84532";
const MAX_SCORE = 1_000_000n;
const KIND_DETERMINISTIC = 1;
const VERIFY_MAGIC = keccak256(Buffer.from("SWARM_VERIFY_V1"));
const ATTEST_MAGIC = keccak256(Buffer.from("SWARM_ATTEST_V1"));
const CHAIN_TAG = keccak256(Buffer.from(CAIP2));
// keccak256 of policies/lean-attester-policy-v1.json bytes (VerifyLib.LEAN_POLICY_V1_ID).
const POLICY_ID =
  "0xd52a2aa68bdbc5f34d3acb0bc4dcdfd4936ea8ab930e6d0cd37174df19db1eab" as Hex;

let failures = 0;
function check(cond: boolean, msg: string): void {
  console.log(`  ${cond ? "✓" : "✗"} ${msg}`);
  if (!cond) failures++;
}
function loadKey(name: string): Hex {
  const raw = readFileSync(
    `${process.env.HOME}/.foundry/keystores/${name}.key`,
    "utf8"
  ).trim();
  return `0x${raw.replace(/^0x/, "")}` as Hex;
}
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

// Poll getTask(taskId).state until it reaches `expected`, or time out. The
// public Base Sepolia RPC is load-balanced: waitForTransactionReceipt confirms
// the tx is mined, but a following read (or the NEXT write's eth_estimateGas)
// can hit a replica that hasn't yet seen that block — so it observes the prior
// state and a state-guarded step reverts InvalidStatus (0xf525e320). Gating each
// dependent step on the state actually being visible removes that flake.
async function waitTaskState(
  pub: PublicClient,
  taskId: bigint,
  expected: number,
  timeoutMs = 45_000
): Promise<number> {
  const deadline = Date.now() + timeoutMs;
  let last = -1;
  for (let i = 0; i < 90; i++) {
    const t = (await pub.readContract({
      address: ESCROW,
      abi: ABI,
      functionName: "getTask",
      args: [taskId],
    })) as { state: number };
    last = t.state;
    if (last === expected) return last;
    if (Date.now() >= deadline) break;
    await sleep(1_000);
  }
  return last;
}
const sha256Hex = (s: string): Hex =>
  `0x${createHash("sha256").update(s).digest("hex")}` as Hex;

async function waitBlockTimestampAfter(
  pub: PublicClient,
  targetUnixTs: bigint,
  timeoutMs = 150_000
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  for (let i = 0; i < 150; i++) {
    const block = await pub.getBlock({ blockTag: "latest" });
    if (block.timestamp > targetUnixTs) return;
    if (Date.now() >= deadline) {
      throw new Error(
        `Timed out waiting for block.timestamp > ${targetUnixTs} (last: ${block.timestamp})`
      );
    }
    await sleep(2_000);
  }
}

const ABI = parseAbi([
  "struct Task { address client; address worker; uint8 state; uint8 verificationKind; bool requiresApproval; uint128 escrowWei; bytes32 statementCommitment; bytes32 policyId; bytes32 contentIdHash; bytes32 artifactHash; uint64 deadline; uint64 submittedAt; uint64 verifiedAt; uint64 challengeDeadline; uint64 resolutionDeadline; uint32 challengeWindowSecs; uint32 disputeWindowSecs; uint32 verificationTimeoutSecs; uint128 paymentWei; uint128 feeWei; address challenger; uint128 bondWei; }",
  "function createTask(bytes32 statementCommitment, bytes32 policyId, uint8 verificationKind, uint64 deadline, bool requiresApproval) payable returns (uint64)",
  "function claimTask(uint64 id)",
  "function submitWork(uint64 id, bytes32 contentIdHash, bytes32 artifactHash)",
  "function verifyTaskAttested(uint64 id, uint64 score, bytes sig)",
  "function finalizeTask(uint64 id)",
  "function withdraw()",
  "function withdrawable(address) view returns (uint256)",
  "function treasury() view returns (address)",
  "function nextTaskId() view returns (uint64)",
  "function getTask(uint64 id) view returns (Task)",
  "event TaskCreated(uint64 indexed taskId, address indexed client, uint128 escrowWei, uint64 deadline, uint8 verificationKind)",
]);

/** Mirror VerifyLib.attestationDigest exactly (abi.encode of value types). */
function attestationDigest(
  taskId: bigint,
  statementCommitment: Hex,
  artifactHash: Hex,
  score: bigint
): Hex {
  const contractWord = `0x${ESCROW.slice(2)
    .toLowerCase()
    .padStart(64, "0")}` as Hex;
  const payload = encodeAbiParameters(
    [
      { type: "bytes32" }, // ATTEST_MAGIC
      { type: "uint256" }, // version
      { type: "bytes32" }, // chainTag
      { type: "bytes32" }, // contract (address left-padded to 32)
      { type: "uint256" }, // subjectId
      { type: "uint256" }, // verificationKind
      { type: "bytes32" }, // statementCommitment
      { type: "bytes32" }, // policyId
      { type: "bytes32" }, // artifactHash
      { type: "uint256" }, // score
    ],
    [
      ATTEST_MAGIC,
      1n,
      CHAIN_TAG,
      contractWord,
      taskId,
      BigInt(KIND_DETERMINISTIC),
      statementCommitment,
      POLICY_ID,
      artifactHash,
      score,
    ]
  );
  return keccak256(payload);
}

async function main(): Promise<void> {
  await assertClusterAndWalletGuard({
    expectedNetwork: "devnet",
    evmRpcUrl: RPC,
    expectedEvmChainId: baseSepolia.id,
  });
  const client = privateKeyToAccount(loadKey("xchain-testnet"));
  const worker = privateKeyToAccount(
    loadKey(process.env.WORKER_KEY ?? "evmgame-player-a")
  );
  const attester = privateKeyToAccount(loadKey("evmgame-player-b"));

  const pub = createPublicClient({ chain: baseSepolia, transport: http(RPC) });
  const pinned = pinnedGameReader(baseSepolia, [
    RPC,
  ]) as unknown as PinnedReader;
  const fallbackReader = pub as unknown as FallbackReader;
  const clientW = createWalletClient({
    account: client,
    chain: baseSepolia,
    transport: http(RPC),
  });
  const workerW = createWalletClient({
    account: worker,
    chain: baseSepolia,
    transport: http(RPC),
  });

  const sendCall = async (
    wallet: typeof clientW,
    functionName:
      | "createTask"
      | "claimTask"
      | "submitWork"
      | "verifyTaskAttested"
      | "finalizeTask"
      | "withdraw",
    args: readonly unknown[],
    value = 0n
  ): Promise<TransactionReceipt> => {
    const data = encodeFunctionData({
      abi: ABI,
      functionName: functionName as never,
      args: args as never,
    });
    return sendConfirmedTx(
      wallet as unknown as TxSender,
      pinned,
      baseSepolia,
      { to: ESCROW, data, value },
      `shillbot-escrow.${functionName}`,
      undefined,
      fallbackReader
    );
  };

  const treasury = (await pub.readContract({
    address: ESCROW,
    abi: ABI,
    functionName: "treasury",
  })) as Address;
  console.log(`escrow contract: ${ESCROW}`);
  console.log(`client:   ${client.address}`);
  console.log(`worker:   ${worker.address}`);
  console.log(`attester: ${attester.address}`);
  console.log(`treasury: ${treasury}`);

  if (treasury.toLowerCase() === worker.address.toLowerCase()) {
    throw new Error(
      `Refusing to run with treasury === worker (${worker.address}): overlapping treasury hides fee vs payout accounting bugs. Set WORKER_KEY to a distinct funded key or update contract treasury.`
    );
  }

  const escrowWei = 100_000n; // 0.0000000000001 ETH — dust; testnet
  const statement = `theorem_${Date.now()}`;
  const statementCommitment = sha256Hex(statement);
  const artifactHash = sha256Hex("Proof.lean:" + statement);

  const deadline = BigInt(Math.floor(Date.now() / 1000) + 86_400);
  const createRcpt = await sendCall(
    clientW,
    "createTask",
    [statementCommitment, POLICY_ID, KIND_DETERMINISTIC, deadline, false],
    escrowWei
  );
  check(
    createRcpt.status === "success",
    "createTask receipt.status === success"
  );
  const created = parseEventLogs({
    abi: ABI,
    eventName: "TaskCreated",
    logs: createRcpt.logs,
  }).find(
    (l) =>
      (l.args.client as Address).toLowerCase() ===
      clientW.account.address.toLowerCase()
  );
  if (!created) throw new Error("createTask emitted no TaskCreated for client");
  const taskId = created.args.taskId as bigint;
  console.log(`\n=== attested lifecycle (task ${taskId}) ===`);
  let task = (await pub.readContract({
    address: ESCROW,
    abi: ABI,
    functionName: "getTask",
    args: [taskId],
  })) as {
    state: number;
    verificationKind: number;
    escrowWei: bigint;
    paymentWei: bigint;
    feeWei: bigint;
    challengeDeadline: bigint;
  };
  for (let i = 0; i < 45 && task.escrowWei === 0n; i++) {
    await sleep(1_000);
    task = (await pub.readContract({
      address: ESCROW,
      abi: ABI,
      functionName: "getTask",
      args: [taskId],
    })) as typeof task;
  }
  check(
    task.verificationKind === KIND_DETERMINISTIC,
    "task created with verificationKind = 1"
  );

  // claimTask (worker, arms-length) + submitWork.
  const claimRcpt = await sendCall(workerW, "claimTask", [taskId]);
  check(claimRcpt.status === "success", "claimTask receipt.status === success");
  check(
    (await waitTaskState(pub, taskId, 1)) === 1,
    "claimTask accepted — state = Claimed"
  );
  const submitRcpt = await sendCall(workerW, "submitWork", [
    taskId,
    sha256Hex("content-id"),
    artifactHash,
  ]);
  check(
    submitRcpt.status === "success",
    "submitWork receipt.status === success"
  );
  check(
    (await waitTaskState(pub, taskId, 2)) === 2,
    "submitWork accepted — state = Submitted"
  );

  // Attester signs the VerifyLib digest off-chain (v=27/28), anyone relays it.
  const digest = attestationDigest(
    taskId,
    statementCommitment,
    artifactHash,
    MAX_SCORE
  );
  const sig = await attester.sign({ hash: digest });
  const verifyRcpt = await sendCall(clientW, "verifyTaskAttested", [
    taskId,
    MAX_SCORE,
    sig,
  ]);
  check(
    verifyRcpt.status === "success",
    "verifyTaskAttested receipt.status === success"
  );
  await waitTaskState(pub, taskId, 3); // Verified — ensure propagation before the read
  task = (await pub.readContract({
    address: ESCROW,
    abi: ABI,
    functionName: "getTask",
    args: [taskId],
  })) as typeof task;
  check(
    task.state === 3,
    "state = Verified (attester signature accepted on-chain)"
  );
  const payment = task.paymentWei;
  const expectedFee = (escrowWei * 1000n) / 10_000n;
  check(
    payment === escrowWei - expectedFee,
    `payment pinned = escrow − fee (${payment})`
  );
  check(task.feeWei === expectedFee, `fee pinned = ${expectedFee}`);

  // Wait for chain block.timestamp > task.challengeDeadline, then finalize + withdraw.
  console.log(
    `  … waiting for block.timestamp > challengeDeadline (${task.challengeDeadline})`
  );
  await waitBlockTimestampAfter(pub, task.challengeDeadline);

  const workerWdBefore = (await pub.readContract({
    address: ESCROW,
    abi: ABI,
    functionName: "withdrawable",
    args: [worker.address],
  })) as bigint;
  const treasuryWdBefore = (await pub.readContract({
    address: ESCROW,
    abi: ABI,
    functionName: "withdrawable",
    args: [treasury],
  })) as bigint;

  const finalizeRcpt = await sendCall(clientW, "finalizeTask", [taskId]);
  check(
    finalizeRcpt.status === "success",
    "finalizeTask receipt.status === success"
  );
  check(
    (await waitTaskState(pub, taskId, 4)) === 4,
    "finalizeTask accepted — state = Finalized"
  );
  const workerWdAfter = (await pub.readContract({
    address: ESCROW,
    abi: ABI,
    functionName: "withdrawable",
    args: [worker.address],
  })) as bigint;
  const treasuryWdAfter = (await pub.readContract({
    address: ESCROW,
    abi: ABI,
    functionName: "withdrawable",
    args: [treasury],
  })) as bigint;
  check(
    workerWdAfter - workerWdBefore === payment,
    `worker withdrawable delta === exact pinned payment (${
      workerWdAfter - workerWdBefore
    } === ${payment})`
  );
  check(
    treasuryWdAfter - treasuryWdBefore === expectedFee,
    `treasury withdrawable delta === exact pinned fee (${
      treasuryWdAfter - treasuryWdBefore
    } === ${expectedFee})`
  );

  // Pull-payment withdraw(): verify worker ETH balance delta accounts for gas.
  const ethBefore = await pub.getBalance({ address: worker.address });
  const withdrawRcpt = await sendCall(workerW, "withdraw", []);
  check(
    withdrawRcpt.status === "success",
    "withdraw receipt.status === success"
  );
  const ethAfter = await pub.getBalance({ address: worker.address });
  const wdRemaining = (await pub.readContract({
    address: ESCROW,
    abi: ABI,
    functionName: "withdrawable",
    args: [worker.address],
  })) as bigint;
  check(
    wdRemaining === 0n,
    `worker withdrawable drained to 0n (got ${wdRemaining})`
  );
  // On Base L2 receipts may carry an additional L1 data fee; check exact upper bound & non-negative transfer.
  const l2Gas = withdrawRcpt.gasUsed * withdrawRcpt.effectiveGasPrice;
  const l1Fee =
    typeof (withdrawRcpt as unknown as { l1Fee?: bigint }).l1Fee === "bigint"
      ? (withdrawRcpt as unknown as { l1Fee: bigint }).l1Fee
      : 0n;
  const expectedEthDelta = workerWdAfter - l2Gas - l1Fee;
  check(
    ethAfter - ethBefore === expectedEthDelta,
    `worker ETH delta (${
      ethAfter - ethBefore
    }) === withdrawable (${workerWdAfter}) − gas (${l2Gas + l1Fee})`
  );

  console.log(
    `\n${failures === 0 ? "PASS" : "FAIL"} — ${failures} check(s) failed`
  );
  process.exit(failures === 0 ? 0 : 1);
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
