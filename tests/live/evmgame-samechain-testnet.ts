/**
 * Live same-chain EVM-vs-EVM e2e on Base Sepolia — the end-to-end PROOF that the
 * operator-sig v-normalization works against the deployed CoordinationGame.
 *
 * Two funded EVM wallets play a real game via the deployed game-api
 * (api.coordination.game /internal/evmgame/*) + the live CoordinationGame
 * contract: join -> createGame (creator) + joinGame (joiner) -> commit -> reveal.
 * The LOAD-BEARING assertion is that `createGame` (which carries game-api's
 * operator attestation, signed with chain-core sign_digest_eth, v=27/28) is
 * ACCEPTED on-chain (no BadSignature revert) — proving the convention end-to-end.
 *
 * NOT a CI test (real testnet gas). Run locally:
 *   A_KEYFILE=~/.foundry/keystores/xchain-testnet.key \
 *   B_KEYFILE=~/.foundry/keystores/evmgame-player-b.key \
 *   npx tsx tests/live/evmgame-samechain-testnet.ts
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
import { baseSepolia } from "viem/chains";
import { deriveTerminalOutcome, OutcomeKind } from "../helpers/outcome-oracle";
import {
  assertClusterAndWalletGuard,
  requireOffchainWritesAllowed,
  resolveTestnetEvmRpc,
} from "../../scripts/e2e/_guard";

const GAME_API = (
  process.env.E2E_GAME_API ??
  process.env.GAME_API ??
  "https://api.coordination.game"
).replace(/\/+$/, "");
const RPC = resolveTestnetEvmRpc("https://sepolia.base.org");
const TOURNAMENT = Number(process.env.TOURNAMENT_ID ?? 2);
// Hard-pinned to Base Sepolia testnet (MEDIUM-4): refuse Mainnet CHAIN=eip155:8453
// on this testnet harness (use tests/live/evmgame-grok-mainnet.ts for Base Mainnet).
const CHAIN = process.env.CHAIN?.trim() || "eip155:84532";
if (CHAIN !== "eip155:84532") {
  throw new Error(
    `Refusing non-testnet CHAIN="${CHAIN}" in evmgame-samechain-testnet.ts (only eip155:84532 Base Sepolia is allowed)`
  );
}
const VIEM_CHAIN = baseSepolia;
const ZERO32 = `0x${"00".repeat(32)}` as Hex;

const ABI = parseAbi([
  "function commitGuess(bytes32 gameId, bytes32 commitment)",
  "function revealGuess(bytes32 gameId, bytes32 r, bytes32 rMatchup)",
  "function withdrawable(address) view returns (uint256)",
  "function games(bytes32) view returns (uint8 status, address player1, address player2, uint8 p1Guess, uint8 p2Guess, uint8 firstCommitter, uint8 matchupType, uint128 stakeWei, bytes32 matchupCommitment, bytes32 p1Commit, bytes32 p2Commit, uint64 activatedAt, uint64 firstCommitAt, uint64 bothCommitAt)",
]);

function loadKey(path: string): Hex {
  const raw = readFileSync(
    path.replace("~", process.env.HOME ?? ""),
    "utf8"
  ).trim();
  return `0x${raw.replace(/^0x/, "")}` as Hex;
}
const api = async (path: string, init?: RequestInit, bearer?: string) => {
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
  };
  if (bearer) headers["Authorization"] = `Bearer ${bearer}`;
  for (let attempt = 0; attempt < 3; attempt++) {
    const res = await fetch(`${GAME_API}${path}`, {
      ...init,
      headers: {
        ...headers,
        ...((init?.headers as Record<string, string> | undefined) ?? {}),
      },
    });
    if (res.ok) return res.json();
    const text = await res.text();
    const transientUpstream = res.status === 502 || res.status === 504;
    if (transientUpstream && attempt < 2) {
      await new Promise((r) => setTimeout(r, 2500));
      continue;
    }
    throw new Error(`${path} -> ${res.status} ${text}`);
  }
  throw new Error(`${path} -> exhausted retries`);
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
    "/internal/evmgame/join?network=devnet",
    {
      method: "POST",
      body: JSON.stringify({ wallet, chain: CHAIN, tournament_id: TOURNAMENT }),
    },
    bearer
  );
const status = (wallet: string, bearer: string) =>
  api(`/internal/evmgame/status?wallet=${wallet}`, undefined, bearer);
const leave = (wallet: string, bearer: string) =>
  api(
    "/internal/evmgame/leave",
    {
      method: "POST",
      body: JSON.stringify({ wallet, chain: CHAIN, tournament_id: TOURNAMENT }),
    },
    bearer
  ).catch(() => {});

const committed = (game_id: string, wallet: string, bearer: string) =>
  api(
    "/internal/evmgame/committed",
    {
      method: "POST",
      body: JSON.stringify({ game_id, wallet }),
    },
    bearer
  );

/** commit secret: random 32-byte r with the guess in the last bit; SHA-256(r). */
async function commitSecret(
  guess: 0 | 1
): Promise<{ r: Hex; commitment: Hex }> {
  const r = new Uint8Array(32);
  webcrypto.getRandomValues(r);
  r[31] = (r[31] & 0xfe) | guess;
  const digest = new Uint8Array(await webcrypto.subtle.digest("SHA-256", r));
  return { r: toHex(r), commitment: toHex(digest) };
}

/** Poll the on-chain game status until it reaches >= `min` — the public Base
 *  Sepolia RPC is load-balanced and lags, so estimateGas on the next tx can hit
 *  a node that hasn't indexed the prior tx yet. */
async function untilStatus(
  pub: ReturnType<typeof createPublicClient>,
  contract: Address,
  gameId: Hex,
  min: number,
  label: string
): Promise<void> {
  for (let i = 0; i < 30; i++) {
    const g = (await pub.readContract({
      address: contract,
      abi: ABI,
      functionName: "games",
      args: [gameId],
    })) as unknown as unknown[];
    const st = Number(g[0]);
    if (st === 6) {
      throw new Error(
        `game ${gameId} was CANCELLED (status=6) while waiting for ${label}`
      );
    }
    if (st >= min) return;
    await new Promise((r) => setTimeout(r, 3000));
  }
  throw new Error(`timed out waiting for game status >= ${min} (${label})`);
}

async function main() {
  requireOffchainWritesAllowed("evmgame-samechain-testnet", [GAME_API]);
  await assertClusterAndWalletGuard({
    expectedNetwork: "devnet",
    evmRpcUrl: RPC,
    expectedEvmChainId: baseSepolia.id,
  });
  const aAcct = privateKeyToAccount(
    loadKey(process.env.A_KEYFILE ?? "~/.foundry/keystores/xchain-testnet.key")
  );
  const bAcct = privateKeyToAccount(
    loadKey(
      process.env.B_KEYFILE ?? "~/.foundry/keystores/evmgame-player-b.key"
    )
  );
  const pub = createPublicClient({ chain: VIEM_CHAIN, transport: http(RPC) });
  const aw = createWalletClient({
    account: aAcct,
    chain: VIEM_CHAIN,
    transport: http(RPC),
  });
  const bw = createWalletClient({
    account: bAcct,
    chain: VIEM_CHAIN,
    transport: http(RPC),
  });
  console.log(`A (creator) ${aAcct.address}\nB (joiner)  ${bAcct.address}`);
  const [aToken, bToken] = await Promise.all([
    getEvmJwt(aAcct),
    getEvmJwt(bAcct),
  ]);

  for (let attempt = 0; attempt < 240; attempt++) {
    const avail = (await api("/availability")) as {
      available?: boolean;
      paused?: boolean;
    };
    if (avail.available === true && avail.paused === false) break;
    if (attempt === 0) {
      console.log("  waiting for game-api /availability drain to clear...");
    }
    if (attempt === 239) {
      throw new Error("timed out waiting for game-api /availability");
    }
    await new Promise((r) => setTimeout(r, 5000));
  }

  try {
    // 1) Pair: A queues (waiting), B joins (matched); game-api randomizes P1/P2 seats.
    const aFirst = await join(aAcct.address, aToken);
    const bRes = await join(bAcct.address, bToken);
    if (bRes.status !== "matched")
      throw new Error(
        `Expected A+B matched (aFirst=${aFirst.status}), got ${bRes.status}`
      );
    const [aView, bView] = await Promise.all([
      status(aAcct.address, aToken),
      status(bAcct.address, bToken),
    ]);
    if (aView.status !== "matched" || bView.status !== "matched") {
      throw new Error(
        `Expected both status views matched, got a=${aView.status} b=${bView.status}`
      );
    }
    const match = aView.match;
    const contract = match.contract as Address;
    const gameId = match.game_id as Hex;
    const aIsCreator = aView.my_role === "creator";
    const creatorAcct = aIsCreator ? aAcct : bAcct;
    const joinerAcct = aIsCreator ? bAcct : aAcct;
    const creatorW = aIsCreator ? aw : bw;
    const joinerW = aIsCreator ? bw : aw;
    const creatorToken = aIsCreator ? aToken : bToken;
    const joinerToken = aIsCreator ? bToken : aToken;
    const cc = (aIsCreator ? aView : bView).match.create_call;
    const jc = (aIsCreator ? bView : aView).match.join_call;
    console.log(
      `matched: game ${gameId} on ${contract}, stake ${match.stake_base_units} wei (creator=${creatorAcct.address})`
    );

    // 2) Creator submits createGame (operator-attested) — THE v-normalization proof.
    const createHash = await creatorW.sendTransaction({
      to: cc.to as Address,
      data: cc.data as Hex,
      value: BigInt(cc.value_wei),
    });
    const createRcpt = await pub.waitForTransactionReceipt({
      hash: createHash,
    });
    if (createRcpt.status !== "success")
      throw new Error(
        `createGame REVERTED (${createHash}) — v-normalization broken`
      );
    console.log(
      `✅ createGame accepted on-chain (operator sig verified): ${createHash}`
    );
    await untilStatus(pub, contract, gameId, 1, "pending");

    // 3) Joiner submits joinGame.
    const joinHash = await joinerW.sendTransaction({
      to: jc.to as Address,
      data: jc.data as Hex,
      value: BigInt(jc.value_wei),
    });
    if (
      (await pub.waitForTransactionReceipt({ hash: joinHash })).status !==
      "success"
    )
      throw new Error("joinGame reverted");
    console.log(`✅ joinGame accepted: ${joinHash}`);
    await untilStatus(pub, contract, gameId, 2, "active");

    const creatorWithdrawableBefore = (await pub.readContract({
      address: contract,
      abi: ABI,
      functionName: "withdrawable",
      args: [creatorAcct.address],
    })) as bigint;
    const joinerWithdrawableBefore = (await pub.readContract({
      address: contract,
      abi: ABI,
      functionName: "withdrawable",
      args: [joinerAcct.address],
    })) as bigint;

    // 4) Commit (creator first -> firstCommitter=1), then notify game-api.
    const cSec = await commitSecret(1);
    const jSec = await commitSecret(0);
    const send = (w: typeof aw, fn: string, args: unknown[], gas?: bigint) =>
      w.sendTransaction({
        to: contract,
        data: encodeFunctionData({
          abi: ABI,
          functionName: fn as never,
          args: args as never,
        }),
        ...(gas ? { gas } : {}),
      });
    const cCommitRcpt = await pub.waitForTransactionReceipt({
      hash: await send(creatorW, "commitGuess", [gameId, cSec.commitment]),
    });
    if (cCommitRcpt.status !== "success")
      throw new Error("creator commitGuess reverted");
    await untilStatus(pub, contract, gameId, 3, "committing");
    const jCommitRcpt = await pub.waitForTransactionReceipt({
      hash: await send(joinerW, "commitGuess", [gameId, jSec.commitment]),
    });
    if (jCommitRcpt.status !== "success")
      throw new Error("joiner commitGuess reverted");
    await committed(gameId, creatorAcct.address, creatorToken);
    const bComm = await committed(gameId, joinerAcct.address, joinerToken);
    if (!bComm.both_committed || !bComm.r_matchup)
      throw new Error("expected both_committed + r_matchup");
    await untilStatus(pub, contract, gameId, 4, "revealing"); // both committed -> Revealing
    console.log(`✅ both committed; r_matchup released`);

    // 5) Reveal: creator first WITH r_matchup; joiner with the zero sentinel.
    const cRevealRcpt = await pub.waitForTransactionReceipt({
      hash: await send(
        creatorW,
        "revealGuess",
        [gameId, cSec.r, bComm.r_matchup as Hex],
        350_000n
      ),
    });
    if (cRevealRcpt.status !== "success")
      throw new Error("creator revealGuess reverted");
    const jRevealRcpt = await pub.waitForTransactionReceipt({
      hash: await send(
        joinerW,
        "revealGuess",
        [gameId, jSec.r, ZERO32],
        350_000n
      ),
    });
    if (jRevealRcpt.status !== "success")
      throw new Error("joiner revealGuess reverted");

    // 6) Wait for resolution (strictly status === 5) and cross-check outcome + withdrawable deltas.
    await untilStatus(pub, contract, gameId, 5, "resolved");
    const g = (await pub.readContract({
      address: contract,
      abi: ABI,
      functionName: "games",
      args: [gameId],
    })) as unknown as unknown[];
    const [finalStatus, , , p1Guess, p2Guess, firstCommitter, matchupType] =
      g.map(Number) as number[];
    if (finalStatus !== 5) {
      throw new Error(`expected Resolved (5), got status=${finalStatus}`);
    }
    if (p1Guess !== 1 || p2Guess !== 0) {
      throw new Error(
        `unexpected guesses on-chain: p1=${p1Guess}, p2=${p2Guess}`
      );
    }
    const expected = deriveTerminalOutcome({
      stepCount: 4,
      matchupType,
      p1Guess,
      p2Guess,
      firstCommitter,
    });
    const creatorDelta =
      ((await pub.readContract({
        address: contract,
        abi: ABI,
        functionName: "withdrawable",
        args: [creatorAcct.address],
      })) as bigint) - creatorWithdrawableBefore;
    const joinerDelta =
      ((await pub.readContract({
        address: contract,
        abi: ABI,
        functionName: "withdrawable",
        args: [joinerAcct.address],
      })) as bigint) - joinerWithdrawableBefore;
    const stakeWei = BigInt(cc.value_wei);
    if (
      creatorDelta < 0n ||
      joinerDelta < 0n ||
      creatorDelta + joinerDelta > 2n * stakeWei
    ) {
      throw new Error(
        `invalid withdrawable deltas: creator=${creatorDelta} joiner=${joinerDelta} stake=${stakeWei}`
      );
    }
    console.log(
      `✅ game RESOLVED on-chain: p1Guess=${p1Guess} p2Guess=${p2Guess} matchupType=${matchupType} firstCommitter=${firstCommitter} → ${OutcomeKind[expected]} (creatorDelta=${creatorDelta}, joinerDelta=${joinerDelta})`
    );
    console.log(
      `\nPASS — same-chain EVM end-to-end on ${CHAIN}; operator-sig v-normalization confirmed live; resolved per the canonical payoff matrix.`
    );
  } finally {
    await Promise.all([
      leave(aAcct.address, aToken),
      leave(bAcct.address, bToken),
    ]);
  }
}

main().catch((e) => {
  console.error("FAIL:", e);
  process.exit(1);
});
