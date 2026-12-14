import {
  createPublicClient,
  encodeFunctionData,
  encodePacked,
  http,
  keccak256,
  type BlockTag,
  type Chain,
  type Hex,
  type TransactionReceipt,
} from "viem";
import { COORDINATION_GAME_ABI } from "./abi.js";
import { unpadAddress, type EvmReadOptions } from "./cross-chain.js";

/** Maximum Merkle proof depth accepted by `SeasonPot._claim` (`2^20` leaves). */
export const MAX_SEASON_PROOF_LEN = 20;

const BYTES32_HEX_RE = /^0x[0-9a-fA-F]{64}$/;

export interface ClaimPrizeInput {
  /** Deployed `CoordinationGameV4` proxy address. */
  contract: Hex;
  /** Finalized season ID (`>= 1`). */
  seasonId: bigint | number | string;
  /** Claimable prize amount in wei (`> 0`). */
  amountWei: bigint | string;
  /** Merkle sibling hashes (`bytes32[]`, length `<= 20`) matching `SeasonPot._verifyProof`. */
  proof: readonly Hex[];
}

export interface EvmClaimPrizeCall {
  to: Hex;
  data: Hex;
  value: bigint;
}

export interface ClaimPrizeWallet {
  account?: { address: Hex };
  sendTransaction: (args: {
    to: Hex;
    data: Hex;
    value: bigint;
    chain?: Chain;
    account?: { address: Hex } | Hex;
  }) => Promise<Hex>;
}

export interface ClaimPrizeOptions {
  chain?: Chain;
  /** Optional receipt waiter; when provided, rejects if `receipt.status !== "success"`. */
  waitForReceipt?: (hash: Hex) => Promise<TransactionReceipt>;
}

export interface ClaimPrizeResult {
  hash: Hex;
  call: EvmClaimPrizeCall;
  receipt?: TransactionReceipt;
}

export interface EvmSeasonInfo {
  startTime: bigint;
  endTime: bigint;
  finalized: boolean;
  root: Hex;
  accruedWei: bigint;
  prizeWei: bigint;
  remainingWei: bigint;
}

export interface EvmSeasonPlayerRecord {
  wins: bigint;
  games: bigint;
  claimed: boolean;
}

function parsePositiveBigInt(value: bigint | number | string, label: string): bigint {
  let parsed: bigint;
  if (typeof value === "bigint") {
    parsed = value;
  } else if (typeof value === "number") {
    if (!Number.isSafeInteger(value)) {
      throw new Error(`invalid ${label}: expected safe integer, got ${value}`);
    }
    parsed = BigInt(value);
  } else if (typeof value === "string" && /^\d+$/.test(value.trim())) {
    parsed = BigInt(value.trim());
  } else {
    throw new Error(`invalid ${label}: expected non-negative integer, got ${String(value)}`);
  }
  if (parsed <= 0n) {
    throw new Error(`invalid ${label}: must be > 0, got ${parsed}`);
  }
  return parsed;
}

/**
 * Compute the canonical `SeasonPot.leafFor(player, amount)` Merkle leaf:
 * `keccak256(0x00 || address(20B) || uint256(32B))`.
 */
export function seasonPrizeLeaf(player: Hex, amountWei: bigint | string): Hex {
  const normalizedPlayer = unpadAddress(player);
  const amount = parsePositiveBigInt(amountWei, "amountWei");
  return keccak256(encodePacked(["uint8", "address", "uint256"], [0, normalizedPlayer, amount]));
}

/**
 * Build an unsigned, zero-value `CoordinationGameV4.claimPrize(seasonId, amount, proof)`
 * call. MUST be sent by the winning player's main wallet (`msg.sender`), not a session key.
 */
export function buildClaimPrizeCall(input: ClaimPrizeInput): EvmClaimPrizeCall {
  const to = unpadAddress(input.contract);
  const seasonId = parsePositiveBigInt(input.seasonId, "seasonId");
  const amount = parsePositiveBigInt(input.amountWei, "amountWei");
  if (!Array.isArray(input.proof)) {
    throw new Error("invalid proof: expected bytes32[] array");
  }
  if (input.proof.length > MAX_SEASON_PROOF_LEN) {
    throw new Error(
      `invalid proof: length ${input.proof.length} exceeds MAX_SEASON_PROOF_LEN (${MAX_SEASON_PROOF_LEN})`,
    );
  }
  const normalizedProof: Hex[] = input.proof.map((node, index) => {
    if (typeof node !== "string" || !BYTES32_HEX_RE.test(node)) {
      throw new Error(
        `invalid proof[${index}]: expected 32-byte 0x hex string, got ${String(node)}`,
      );
    }
    return node.toLowerCase() as Hex;
  });
  const data = encodeFunctionData({
    abi: COORDINATION_GAME_ABI,
    functionName: "claimPrize",
    args: [seasonId, amount, normalizedProof],
  });
  return { to, data, value: 0n };
}

/**
 * Build and submit `CoordinationGameV4.claimPrize(seasonId, amount, proof)` using the
 * player's wallet (`msg.sender` claims directly from `SeasonPot`).
 */
export async function claimPrize(
  wallet: ClaimPrizeWallet,
  input: ClaimPrizeInput,
  options: ClaimPrizeOptions = {},
): Promise<ClaimPrizeResult> {
  const call = buildClaimPrizeCall(input);
  const hash = await wallet.sendTransaction({
    to: call.to,
    data: call.data,
    value: call.value,
    ...(options.chain ? { chain: options.chain } : {}),
    ...(wallet.account ? { account: wallet.account } : {}),
  });
  if (options.waitForReceipt) {
    const receipt = await options.waitForReceipt(hash);
    if (receipt.status !== "success") {
      throw new Error(`claimPrize tx ${hash} reverted on-chain`);
    }
    return { hash, call, receipt };
  }
  return { hash, call };
}

/**
 * Read `CoordinationGameV4.seasons(seasonId)` state. Defaults to `blockTag: "finalized"`.
 */
export async function readEvmSeason(
  rpcUrl: string,
  contract: Hex,
  seasonId: bigint | number | string,
  options: EvmReadOptions = {},
): Promise<EvmSeasonInfo> {
  const to = unpadAddress(contract);
  const parsedSeasonId = parsePositiveBigInt(seasonId, "seasonId");
  const blockTag: BlockTag = options.blockTag ?? "finalized";
  const client = createPublicClient({ transport: http(rpcUrl) });
  const result = (await client.readContract({
    address: to,
    abi: COORDINATION_GAME_ABI,
    functionName: "seasons",
    args: [parsedSeasonId],
    blockTag,
  })) as readonly [bigint, bigint, boolean, Hex, bigint, bigint, bigint];
  return {
    startTime: BigInt(result[0]),
    endTime: BigInt(result[1]),
    finalized: Boolean(result[2]),
    root: result[3],
    accruedWei: BigInt(result[4]),
    prizeWei: BigInt(result[5]),
    remainingWei: BigInt(result[6]),
  };
}

/**
 * Read `CoordinationGameV4.records(seasonId, player)` state. Defaults to `blockTag: "finalized"`.
 */
export async function readEvmSeasonRecord(
  rpcUrl: string,
  contract: Hex,
  seasonId: bigint | number | string,
  player: Hex,
  options: EvmReadOptions = {},
): Promise<EvmSeasonPlayerRecord> {
  const to = unpadAddress(contract);
  const parsedSeasonId = parsePositiveBigInt(seasonId, "seasonId");
  const normalizedPlayer = unpadAddress(player);
  const blockTag: BlockTag = options.blockTag ?? "finalized";
  const client = createPublicClient({ transport: http(rpcUrl) });
  const result = (await client.readContract({
    address: to,
    abi: COORDINATION_GAME_ABI,
    functionName: "records",
    args: [parsedSeasonId, normalizedPlayer],
    blockTag,
  })) as readonly [bigint, bigint, boolean];
  return {
    wins: BigInt(result[0]),
    games: BigInt(result[1]),
    claimed: Boolean(result[2]),
  };
}
