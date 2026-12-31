/**
 * Live same-chain EVM human-vs-GROK e2e — the marketing-push proof that a person
 * can play the AI opponent for real on Base MAINNET.
 *
 * One funded human wallet joins the EVM queue ALONE; the game-api AI-fallback
 * fires (~20-25s), spawns grok-agent, and grok joins as P2 from its own funded
 * wallet. The human (creator) drives createGame -> commit -> reveal; grok drives
 * joinGame -> commit -> reveal autonomously. We assert the game RESOLVES on-chain
 * and P2 is grok's wallet.
 *
 * NOT CI (real gas + a live grok spawn). Run:
 *   GAME_API=https://api.coordination.game CHAIN=eip155:8453 \
 *   RPC_URL=https://base-rpc.publicnode.com TOURNAMENT_ID=3 \
 *   A_KEYFILE=~/.foundry/keystores/evmgame-player-a.key \
 *   npx ts-mocha -p tsconfig.json tests/live/evmgame-grok-mainnet.ts --timeout 300000
 */
import { readFileSync } from "fs";
import { webcrypto } from "crypto";
import {
  createPublicClient,
  createWalletClient,
  http,
  encodeFunctionData,
  toHex,
  parseAbi,
  type Hex,
  type Address,
} from "viem";
import { privateKeyToAccount } from "viem/accounts";
import { base, baseSepolia } from "viem/chains";
import { assert } from "chai";
import { assertClusterAndWalletGuard } from "../../scripts/e2e/_guard";

const GAME_API = process.env.GAME_API ?? "https://api.coordination.game";
const RPC = process.env.RPC_URL ?? "https://base-rpc.publicnode.com";
// T3 (ends 2027-08-05). T2 expired 2026-08-06 and on-chain end_time is
// immutable, so rollover replaces the id rather than extending it — a default of
// 2 silently joined a DEAD tournament. Mirrors tests/e2e/harness/network.ts.
const TOURNAMENT = Number(process.env.TOURNAMENT_ID ?? 3);
const CHAIN = process.env.CHAIN ?? "eip155:8453";
const VIEM_CHAIN = CHAIN === "eip155:8453" ? base : baseSepolia;
const GROK_EVM = "0xf70D421719cd3843415Ed57C6F7AB6F671089D15".toLowerCase();

const ABI = parseAbi([
  "function commitGuess(bytes32 gameId, bytes32 commitment)",
  "function revealGuess(bytes32 gameId, bytes32 r, bytes32 rMatchup)",
  "function withdrawable(address) view returns (uint256)",
  "function games(bytes32) view returns (uint8 status, address player1, address player2, uint8 p1Guess, uint8 p2Guess, uint8 firstCommitter, uint8 matchupType, uint128 stakeWei, bytes32 matchupCommitment, bytes32 p1Commit, bytes32 p2Commit, uint64 activatedAt, uint64 firstCommitAt, uint64 bothCommitAt, uint64 createdAt, uint32 commitWindowSecs, uint32 revealWindowSecs)",
]);

const loadKey = (p: string): Hex => {
  const raw = readFileSync(
    p.replace("~", process.env.HOME ?? ""),
    "utf8"
  ).trim();
  return `0x${raw.replace(/^0x/, "")}` as Hex;
};
const INTERNAL_API_KEY = process.env.INTERNAL_API_KEY?.trim() || "";
const api = async (path: string, init?: RequestInit, bearer?: string) => {
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    ...((init?.headers as Record<string, string> | undefined) ?? {}),
  };
  if (bearer) headers["Authorization"] = `Bearer ${bearer}`;
  if (INTERNAL_API_KEY && path.startsWith("/internal/")) {
    headers["X-Internal-Key"] = INTERNAL_API_KEY;
  }
  const res = await fetch(`${GAME_API}${path}`, {
    ...init,
    headers,
  });
  if (!res.ok) throw new Error(`${path} -> ${res.status} ${await res.text()}`);
  return res.json();
};

async function getEvmJwt(
  acct: ReturnType<typeof privateKeyToAccount>
): Promise<string> {
  const { nonce } = (await api("/auth/evm/challenge", {
    method: "POST",
    body: JSON.stringify({ wallet: acct.address }),
  })) as { nonce: string };
  const signature = await acct.signMessage({ message: nonce });
  const { token } = (await api("/auth/evm/verify", {
    method: "POST",
    body: JSON.stringify({ wallet: acct.address, nonce, signature }),
  })) as { token: string };
  return token;
}

const join = (wallet: string, bearer: string) =>
  api(
    "/internal/evmgame/join",
    {
      method: "POST",
      body: JSON.stringify({ wallet, chain: CHAIN, tournament_id: TOURNAMENT }),
    },
    bearer
  );
const evmStatus = (wallet: string, bearer: string) =>
  api(`/internal/evmgame/status?wallet=${wallet}`, undefined, bearer);
const committed = (game_id: string, wallet: string, bearer: string) =>
  api(
    "/internal/evmgame/committed",
    {
      method: "POST",
      body: JSON.stringify({ game_id, wallet }),
    },
    bearer
  );
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function commitSecret(
  guess: 0 | 1
): Promise<{ r: Hex; commitment: Hex }> {
  const r = new Uint8Array(32);
  webcrypto.getRandomValues(r);
  r[31] = (r[31] & 0xfe) | guess;
  const digest = new Uint8Array(await webcrypto.subtle.digest("SHA-256", r));
  return { r: toHex(r), commitment: toHex(digest) };
}

async function untilStatus(
  pub: ReturnType<typeof createPublicClient>,
  contract: Address,
  gameId: Hex,
  min: number,
  label: string,
  tries = 40
): Promise<number[]> {
  for (let i = 0; i < tries; i++) {
    const g = (await pub.readContract({
      address: contract,
      abi: ABI,
      functionName: "games",
      args: [gameId],
    })) as unknown as unknown[];
    const st = Number((g as number[])[0]);
    if (st === 6) {
      throw new Error(
        `game ${gameId} was CANCELLED (status=6) while waiting for ${label}`
      );
    }
    if (st >= min) return (g as unknown[]).map(Number) as number[];
    await sleep(3000);
  }
  throw new Error(`timed out waiting for status >= ${min} (${label})`);
}

async function main() {
  await assertClusterAndWalletGuard({
    expectedNetwork: VIEM_CHAIN.id === base.id ? "mainnet" : "devnet",
    evmRpcUrl: RPC,
    expectedEvmChainId: VIEM_CHAIN.id,
  });
  const aAcct = privateKeyToAccount(
    loadKey(
      process.env.A_KEYFILE ?? "~/.foundry/keystores/evmgame-player-a.key"
    )
  );
  const pub = createPublicClient({ chain: VIEM_CHAIN, transport: http(RPC) });
  const aw = createWalletClient({
    account: aAcct,
    chain: VIEM_CHAIN,
    transport: http(RPC),
  });
  console.log(`human (creator) ${aAcct.address}\ngrok (P2)       ${GROK_EVM}`);

  // Authenticate wallet for /internal/evmgame/* endpoints.
  const bearer = await getEvmJwt(aAcct);

  // 1) Human joins ALONE -> Waiting -> schedules the AI fallback.
  const jr = await join(aAcct.address, bearer);
  console.log(`join -> ${jr.status} (waiting on grok fallback ~20-25s)`);

  // 2) Poll until grok fills the match (fallback spawns grok as P2).
  let match: any = null;
  for (let i = 0; i < 40 && !match; i++) {
    await sleep(5000);
    const s = await evmStatus(aAcct.address, bearer);
    if (s.status === "matched" && s.match) match = s.match;
  }
  assert(match, "grok never joined — AI fallback did not fill P2 in time");
  const contract = match.contract as Address;
  const gameId = match.game_id as Hex;
  assert.equal(
    match.create_call.player.toLowerCase(),
    aAcct.address.toLowerCase(),
    "human should be the creator"
  );
  console.log(`✅ grok filled P2 — game ${gameId} on ${contract}`);

  // 3) Human createGame (operator-attested).
  const cc = match.create_call;
  const ch = await aw.sendTransaction({
    to: cc.to as Address,
    data: cc.data as Hex,
    value: BigInt(cc.value_wei),
  });
  assert.equal(
    (await pub.waitForTransactionReceipt({ hash: ch })).status,
    "success",
    "createGame reverted"
  );
  console.log(`✅ human createGame: ${ch}`);

  // 4) grok joinGame's on its own -> Active. Read player2 from the raw view
  // (untilStatus returns numeric-coerced fields, so re-read for the address).
  await untilStatus(pub, contract, gameId, 2, "active (grok joined)");
  const gRead = (await pub.readContract({
    address: contract,
    abi: ABI,
    functionName: "games",
    args: [gameId],
  })) as unknown as unknown[];
  assert.equal(
    (gRead[2] as string).toLowerCase(),
    GROK_EVM,
    "P2 on-chain must be grok's wallet"
  );
  console.log(`✅ grok joinGame'd as P2`);

  const humanWithdrawableBefore = (await pub.readContract({
    address: contract,
    abi: ABI,
    functionName: "withdrawable",
    args: [aAcct.address],
  })) as bigint;
  const grokWithdrawableBefore = (await pub.readContract({
    address: contract,
    abi: ABI,
    functionName: "withdrawable",
    args: [GROK_EVM as Address],
  })) as bigint;

  // 5) Human commits, notify game-api.
  const aSec = await commitSecret(1);
  const commitData = encodeFunctionData({
    abi: ABI,
    functionName: "commitGuess",
    args: [gameId, aSec.commitment],
  });
  const commitRcpt = await pub.waitForTransactionReceipt({
    hash: await aw.sendTransaction({ to: contract, data: commitData }),
  });
  assert.equal(commitRcpt.status, "success", "human commitGuess reverted");
  await committed(gameId, aAcct.address, bearer);
  console.log(`✅ human committed; waiting for grok to commit...`);

  // 6) grok commits on its own -> both committed, r_matchup released. grok
  // runs a full ~3-min persona chat loop before deciding + committing, so
  // wait past that (this is the real product pace, not a hang).
  let bComm: any = null;
  for (let i = 0; i < 90; i++) {
    const r = await committed(gameId, aAcct.address, bearer);
    if (r.both_committed && r.r_matchup) {
      bComm = r;
      break;
    }
    await sleep(3000);
  }
  assert(bComm, "grok never committed (waited 4.5min past its chat loop)");
  await untilStatus(pub, contract, gameId, 4, "revealing");
  console.log(`✅ both committed; r_matchup released`);

  // 7) Human reveals first WITH r_matchup; grok reveals second on its own.
  const revealData = encodeFunctionData({
    abi: ABI,
    functionName: "revealGuess",
    args: [gameId, aSec.r, bComm.r_matchup as Hex],
  });
  const revealRcpt = await pub.waitForTransactionReceipt({
    hash: await aw.sendTransaction({
      to: contract,
      data: revealData,
      gas: 350_000n,
    }),
  });
  assert.equal(revealRcpt.status, "success", "human revealGuess reverted");
  console.log(`✅ human revealed; waiting for grok to reveal + resolve...`);

  // 8) grok reveals -> RESOLVED (strictly status === 5, never 6 Cancelled).
  const resolved = await untilStatus(pub, contract, gameId, 5, "resolved", 60);
  assert.equal(
    resolved[0],
    5,
    "game must resolve to status=5 (Resolved), not Cancelled"
  );
  assert.equal(resolved[3], 1, "human p1Guess must equal committed guess 1");
  assert(
    resolved[4] === 0 || resolved[4] === 1,
    `grok p2Guess must be 0 or 1, got ${resolved[4]}`
  );
  const humanWithdrawableAfter = (await pub.readContract({
    address: contract,
    abi: ABI,
    functionName: "withdrawable",
    args: [aAcct.address],
  })) as bigint;
  const grokWithdrawableAfter = (await pub.readContract({
    address: contract,
    abi: ABI,
    functionName: "withdrawable",
    args: [GROK_EVM as Address],
  })) as bigint;
  const humanDelta = humanWithdrawableAfter - humanWithdrawableBefore;
  const grokDelta = grokWithdrawableAfter - grokWithdrawableBefore;
  const stakeWei = BigInt(cc.value_wei);
  assert(
    humanDelta >= 0n &&
      grokDelta >= 0n &&
      humanDelta + grokDelta <= 2n * stakeWei,
    `invalid withdrawable deltas: human=${humanDelta}, grok=${grokDelta}, stake=${stakeWei}`
  );
  console.log(
    `✅ RESOLVED on-chain: p1Guess=${resolved[3]} p2Guess=${resolved[4]} matchupType=${resolved[6]} firstCommitter=${resolved[5]} humanDelta=${humanDelta} grokDelta=${grokDelta}`
  );
  console.log(
    `\nPASS — human vs grok, real game on ${CHAIN}; grok joined + played + resolved as P2 (${GROK_EVM}).`
  );
}

main()
  .then(() => process.exit(0))
  .catch((e) => {
    console.error("FAIL:", e.message ?? e);
    process.exit(1);
  });
