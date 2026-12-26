import http from "node:http";
import type { AddressInfo } from "node:net";
import { describe, expect, it } from "vitest";
import {
  decodeFunctionData,
  encodeAbiParameters,
  encodePacked,
  keccak256,
  parseTransaction,
  toBytes,
  toHex,
} from "viem";
import { baseSepolia } from "viem/chains";
import { CoordinationGameApiClient, type EvmMatchPayload } from "../api.js";
import {
  buildClaimPrizeCall,
  buildEvmFundCall,
  buildEvmLockTrancheCall,
  buildEvmSettleCall,
  certTupleFromMatchPayload,
  claimPrize,
  clearEvmGuess,
  clearEvmSession,
  conservativeBalance,
  COORDINATION_GAME_ABI,
  CROSS_CHAIN_GAME_ABI,
  deriveResumeState,
  EVM_SESSION_STORAGE_KEY,
  evmGameResult,
  evmSessionAddress,
  evmSessionStorageKey,
  findCrossChainMatch,
  findEvmMatch,
  generateEvmSessionKey,
  getStoredEvmSession,
  loadEvmGuess,
  loadSessionKey,
  normalizeEvmSigV,
  persistEvmGuess,
  readEvmSeason,
  readEvmSeasonRecord,
  readEvmXMatchStatus,
  revealMatchupArg,
  rpcFundTargetReaders,
  saveSessionKey,
  seasonPrizeLeaf,
  storeEvmSession,
  SWEEP_GAS_LIMIT,
  sweepEvmSession,
  sweepValueWei,
  timeoutClaimableAt,
  unpadAddress,
  verifyEvmFundTarget,
  ZERO_BYTES32,
  type SessionStorageLike,
  type XMatchPayload,
} from "./index.js";

class MemoryStorage implements SessionStorageLike {
  readonly values = new Map<string, string>();
  getItem(key: string) { return this.values.get(key) ?? null; }
  setItem(key: string, value: string) { this.values.set(key, value); }
  removeItem(key: string) { this.values.delete(key); }
}

class ThrowingStorage implements SessionStorageLike {
  getItem(_key: string): string | null { throw new Error("SecurityError: storage disabled"); }
  setItem(_key: string, _value: string): void { throw new Error("SecurityError: storage disabled"); }
  removeItem(_key: string): void { throw new Error("SecurityError: storage disabled"); }
}

const relaySig0 = `0x${"aa".repeat(64)}00`;
const relaySig1 = `0x${"bb".repeat(64)}01`;
const evmSig27 = `0x${"cc".repeat(64)}1b`;

const match: XMatchPayload = {
  match_id: `0x${"11".repeat(32)}`,
  tournament_id: 1,
  matchup_commitment: `0x${"99".repeat(32)}`,
  match_live_digest: `0x${"22".repeat(32)}`,
  operator_signature: relaySig0,
  create_match_operator_sig: relaySig0,
  quote_timestamp: 1_765_000_000,
  quote_max_age_secs: 600,
  fund_deadline: 10,
  match_deadline: 20,
  claim_window_secs: 30,
  a_is_p1: 1,
  leg_a: { chain: "solana:x", contract: `0x${"00".repeat(32)}`, player: `0x${"00".repeat(32)}`, session_key: `0x${"00".repeat(12)}${"12".repeat(20)}`, stake_base_units: "1", tranche_base_units: "1" },
  leg_b: { chain: "eip155:84532", contract: `0x${"00".repeat(12)}${"34".repeat(20)}`, player: `0x${"00".repeat(12)}${"56".repeat(20)}`, session_key: `0x${"00".repeat(12)}${"78".repeat(20)}`, stake_base_units: "3200", tranche_base_units: "1" },
};

describe("coordination-game EVM", () => {
  it("ports reveal, timeout, resume, and result rules", () => {
    expect(revealMatchupArg(0, `0x${"ff".repeat(32)}`)).toBe(ZERO_BYTES32);
    expect(timeoutClaimableAt({ status: 2, activatedAt: 10n, firstCommitAt: 0n, bothCommitAt: 0n, commitWindowSecs: 5n, revealWindowSecs: 5n }, 15n)).toBe(true);
    expect(deriveResumeState({ status: 4, player1: "0xAA", player2: "0xbb", p1Commit: `0x${"01".repeat(32)}`, p2Commit: `0x${"01".repeat(32)}`, p1Guess: 255, p2Guess: 0 }, "0xaa")).toEqual({ phase: "committed", bothCommitted: true });
    expect(evmGameResult({ player1: "0xaa", player2: "0xbb", p1Guess: 1, p2Guess: 0, matchupType: 1, firstCommitter: 1 }, "0xbb")).toMatchObject({ myGuess: 0, opponentGuess: 1, iAmP1: false });
  });

  it("stores sessions only through injected storage and clocks", () => {
    const storage = new MemoryStorage();
    const key = `0x${"01".repeat(32)}` as const;
    storeEvmSession(storage, key, "0xabc", () => 100);
    expect(getStoredEvmSession(storage, "0xABC", () => 101)).toBe(key);
    expect(getStoredEvmSession(storage, "0xdef", () => 101)).toBeNull();
  });

  it("persists EVM session keys and pending guesses across simulated tab close, migrates legacy sessionStorage keys, isolates wallets, and falls back when localStorage throws (P1-5 / F5-7)", () => {
    const localStorage = new MemoryStorage();
    const sessionStorage = new MemoryStorage();
    const wallet = "0xAbCdEf0000000000000000000000000000001234";
    const walletB = "0x9999990000000000000000000000000000005678";
    const scopedKey = `${EVM_SESSION_STORAGE_KEY}:${wallet.toLowerCase()}`;
    const scopedKeyB = `${EVM_SESSION_STORAGE_KEY}:${walletB.toLowerCase()}`;
    const sessionKey = generateEvmSessionKey();
    const sessionKeyB = generateEvmSessionKey();

    saveSessionKey(sessionKey, wallet, { localStorage, sessionStorage, now: () => 1_000 });
    expect(localStorage.getItem(scopedKey)).toBeTruthy();
    expect(sessionStorage.getItem(scopedKey)).toBeTruthy();
    // F5-7: saving Wallet B must NOT overwrite Wallet A's scoped session key.
    saveSessionKey(sessionKeyB, walletB, { localStorage, sessionStorage, now: () => 1_000 });
    expect(loadSessionKey(wallet, { localStorage, sessionStorage })).toBe(sessionKey);
    expect(loadSessionKey(walletB, { localStorage, sessionStorage })).toBe(sessionKeyB);
    expect(localStorage.getItem(scopedKeyB)).toBeTruthy();
    // Clearing Wallet B leaves Wallet A untouched.
    clearEvmSession({ localStorage, sessionStorage }, walletB);
    expect(loadSessionKey(walletB, { localStorage, sessionStorage })).toBeNull();
    expect(loadSessionKey(wallet, { localStorage, sessionStorage })).toBe(sessionKey);

    // Simulate browser tab close + reopen (sessionStorage wiped, localStorage survives; >24h elapsed).
    sessionStorage.values.clear();
    expect(sessionStorage.getItem(scopedKey)).toBeNull();

    const sevenDaysLater = 1_000 + 7 * 86_400_000;
    expect(
      getStoredEvmSession({ localStorage, sessionStorage }, wallet.toLowerCase(), () => sevenDaysLater),
    ).toBe(sessionKey);
    expect(loadSessionKey(wallet, { localStorage, sessionStorage })).toBe(sessionKey);
    // Re-mirrored back into the new tab's sessionStorage under the scoped key.
    expect(sessionStorage.getItem(scopedKey)).toBeTruthy();

    // Legacy migration: key originally written only under global key in sessionStorage is migrated
    // to scoped localStorage key on read (and NOT exposed to a different wallet).
    const legacyLocal = new MemoryStorage();
    const legacySession = new MemoryStorage();
    const legacyKey = generateEvmSessionKey();
    legacySession.setItem(
      EVM_SESSION_STORAGE_KEY,
      JSON.stringify({ privateKey: legacyKey, createdAt: 500, wallet }),
    );
    expect(loadSessionKey(walletB, { localStorage: legacyLocal, sessionStorage: legacySession })).toBeNull();
    expect(loadSessionKey(wallet, { localStorage: legacyLocal, sessionStorage: legacySession })).toBe(legacyKey);
    expect(legacyLocal.getItem(scopedKey)).toBeTruthy();
    legacySession.values.clear();
    expect(loadSessionKey(wallet, { localStorage: legacyLocal, sessionStorage: legacySession })).toBe(legacyKey);

    // Fallback when localStorage throws SecurityError (e.g. strict privacy mode).
    const fallbackSession = new MemoryStorage();
    const fallbackPair = { localStorage: new ThrowingStorage(), sessionStorage: fallbackSession };
    saveSessionKey(sessionKey, wallet, fallbackPair);
    expect(loadSessionKey(wallet, fallbackPair)).toBe(sessionKey);

    // Committed guess preimage also survives simulated tab close.
    const preimage = new Uint8Array(32).fill(0x5a);
    persistEvmGuess({ localStorage, sessionStorage }, "game-77", preimage);
    sessionStorage.values.clear();
    expect(loadEvmGuess({ localStorage, sessionStorage }, "game-77")).toEqual(preimage);
    clearEvmGuess({ localStorage, sessionStorage });
    expect(loadEvmGuess({ localStorage, sessionStorage }, "game-77")).toBeNull();
  });

  it("retains EVM session keys in localStorage until on-chain ETH balance is swept to 0 over real JSON-RPC (P1-5)", async () => {
    const localStorage = new MemoryStorage();
    const sessionStorage = new MemoryStorage();
    const storagePair = { localStorage, sessionStorage };
    const mainWallet = "0x1111111111111111111111111111111111111111" as const;
    const sessionKey = generateEvmSessionKey();
    const sessionAddr = evmSessionAddress(sessionKey).toLowerCase();
    saveSessionKey(sessionKey, mainWallet, storagePair);

    const maxFeePerGas = 1_000_000_000n; // 1 gwei
    let currentBalance = 1_000_000_000_000_000n; // 0.001 ETH
    let nextReceiptStatus: "0x1" | "0x0" = "0x1";
    const broadcastTxs: ReturnType<typeof parseTransaction>[] = [];

    const rpcServer = http.createServer(async (req, res) => {
      const chunks: Buffer[] = [];
      for await (const chunk of req) chunks.push(Buffer.from(chunk));
      const payload = JSON.parse(Buffer.concat(chunks).toString("utf8")) as
        | { id: number; method: string; params?: unknown[] }
        | Array<{ id: number; method: string; params?: unknown[] }>;

      const handleOne = (item: { id: number; method: string; params?: unknown[] }) => {
        switch (item.method) {
          case "eth_chainId":
            return { jsonrpc: "2.0", id: item.id, result: toHex(baseSepolia.id) };
          case "eth_getBalance": {
            const addr = String(item.params?.[0] ?? "").toLowerCase();
            const bal = addr === sessionAddr ? currentBalance : 0n;
            return { jsonrpc: "2.0", id: item.id, result: toHex(bal) };
          }
          case "eth_getBlockByNumber":
            return {
              jsonrpc: "2.0",
              id: item.id,
              result: {
                number: "0x10",
                hash: `0x${"aa".repeat(32)}`,
                parentHash: `0x${"00".repeat(32)}`,
                nonce: "0x0000000000000000",
                sha3Uncles: `0x${"00".repeat(32)}`,
                logsBloom: `0x${"00".repeat(256)}`,
                transactionsRoot: `0x${"00".repeat(32)}`,
                stateRoot: `0x${"00".repeat(32)}`,
                receiptsRoot: `0x${"00".repeat(32)}`,
                miner: mainWallet,
                difficulty: "0x0",
                totalDifficulty: "0x0",
                extraData: "0x",
                size: "0x100",
                gasLimit: toHex(30_000_000n),
                gasUsed: "0x0",
                timestamp: toHex(1_765_000_000n),
                transactions: [],
                uncles: [],
                baseFeePerGas: toHex(500_000_000n),
              },
            };
          case "eth_maxPriorityFeePerGas":
            return { jsonrpc: "2.0", id: item.id, result: "0x0" };
          case "eth_gasPrice":
            return { jsonrpc: "2.0", id: item.id, result: toHex(maxFeePerGas) };
          case "eth_getTransactionCount":
            return { jsonrpc: "2.0", id: item.id, result: toHex(BigInt(broadcastTxs.length)) };
          case "eth_sendRawTransaction": {
            const rawTx = String(item.params?.[0] ?? "") as `0x${string}`;
            const parsed = parseTransaction(rawTx);
            broadcastTxs.push(parsed);
            if (nextReceiptStatus === "0x1") {
              const txGasCost = SWEEP_GAS_LIMIT * (parsed.maxFeePerGas ?? maxFeePerGas);
              const deducted = (parsed.value ?? 0n) + txGasCost;
              currentBalance = currentBalance > deducted ? currentBalance - deducted : 0n;
            }
            return { jsonrpc: "2.0", id: item.id, result: keccak256(rawTx) };
          }
          case "eth_getTransactionReceipt": {
            const txHash = String(item.params?.[0] ?? `0x${"11".repeat(32)}`);
            return {
              jsonrpc: "2.0",
              id: item.id,
              result: {
                transactionHash: txHash,
                transactionIndex: "0x0",
                blockHash: `0x${"aa".repeat(32)}`,
                blockNumber: "0x11",
                from: sessionAddr,
                to: mainWallet,
                cumulativeGasUsed: toHex(SWEEP_GAS_LIMIT),
                gasUsed: toHex(SWEEP_GAS_LIMIT),
                contractAddress: null,
                logs: [],
                logsBloom: `0x${"00".repeat(256)}`,
                status: nextReceiptStatus,
                effectiveGasPrice: toHex(maxFeePerGas),
                type: "0x2",
              },
            };
          }
          default:
            return {
              jsonrpc: "2.0",
              id: item.id,
              error: { code: -32601, message: `Method not supported: ${item.method}` },
            };
        }
      };

      const bodyOut = Array.isArray(payload) ? payload.map(handleOne) : handleOne(payload);
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify(bodyOut));
    });

    await new Promise<void>((resolve) => rpcServer.listen(0, "127.0.0.1", () => resolve()));
    const rpcUrl = `http://127.0.0.1:${(rpcServer.address() as AddressInfo).port}`;

    try {
      // 1. Reverted sweep MUST throw and retain the session key in storage.
      nextReceiptStatus = "0x0";
      await expect(
        sweepEvmSession(sessionKey, mainWallet, baseSepolia, [rpcUrl], { storage: storagePair }),
      ).rejects.toThrow(/reverted/);
      expect(loadSessionKey(mainWallet, storagePair)).toBe(sessionKey);

      // 2. Conservative sweep leaves dust (> 0n): session key MUST still be retained.
      nextReceiptStatus = "0x1";
      const estimatedMaxFeePerGas = 600_000_000n; // viem EIP-1559: 1.2 * 500_000_000n baseFee + 0 priorityFee
      const expectedConservative = sweepValueWei(currentBalance, estimatedMaxFeePerGas);
      const sweptConservative = await sweepEvmSession(
        sessionKey,
        mainWallet,
        baseSepolia,
        [rpcUrl],
        { storage: storagePair },
      );
      expect(sweptConservative).toBe(expectedConservative);
      expect(currentBalance).toBeGreaterThan(0n);
      expect(loadSessionKey(mainWallet, storagePair)).toBe(sessionKey);

      // 3. Exact sweep drains funded balance to 0n: storage MUST now be cleared in both stores.
      currentBalance = 500_000_000_000_000n;
      const sweptExact = await sweepEvmSession(
        sessionKey,
        mainWallet,
        baseSepolia,
        [rpcUrl],
        { storage: storagePair, exact: true },
      );
      expect(sweptExact).toBeGreaterThan(0n);
      expect(currentBalance).toBe(0n);
      expect(loadSessionKey(mainWallet, storagePair)).toBeNull();
      expect(localStorage.getItem(evmSessionStorageKey(mainWallet))).toBeNull();
      expect(sessionStorage.getItem(evmSessionStorageKey(mainWallet))).toBeNull();
      expect(localStorage.getItem(EVM_SESSION_STORAGE_KEY)).toBeNull();
      expect(sessionStorage.getItem(EVM_SESSION_STORAGE_KEY)).toBeNull();
      expect(broadcastTxs.at(-1)?.to?.toLowerCase()).toBe(mainWallet.toLowerCase());
    } finally {
      await new Promise<void>((resolve) => rpcServer.close(() => resolve()));
    }
  });

  it("forwards optional token and isAi in findCrossChainMatch and findEvmMatch (P2-8)", async () => {
    const requests: Array<{
      method: string;
      url: string;
      auth: string | undefined;
      body: Record<string, unknown> | null;
    }> = [];

    const evmMatch: EvmMatchPayload = {
      game_id: "77",
      matchup_commitment: `0x${"88".repeat(32)}`,
      chain: "eip155:84532",
      contract: `0x${"34".repeat(20)}`,
      stake_base_units: "3200",
      create_call: { player: `0x${"11".repeat(20)}`, to: `0x${"34".repeat(20)}`, data: "0x01", value_wei: "3200" },
      join_call: { player: `0x${"22".repeat(20)}`, to: `0x${"34".repeat(20)}`, data: "0x02", value_wei: "3200" },
    };

    const server = http.createServer(async (req, res) => {
      const chunks: Buffer[] = [];
      for await (const chunk of req) chunks.push(Buffer.from(chunk));
      const raw = Buffer.concat(chunks).toString("utf8");
      const parsedBody = raw ? (JSON.parse(raw) as Record<string, unknown>) : null;
      requests.push({
        method: req.method ?? "GET",
        url: req.url ?? "/",
        auth: req.headers.authorization,
        body: parsedBody,
      });

      res.writeHead(200, { "content-type": "application/json" });
      if (req.url === "/internal/xqueue/join") {
        res.end(JSON.stringify({ status: "waiting", poll_handle: "x-handle-1" }));
      } else if (req.url?.startsWith("/internal/xqueue/status")) {
        res.end(JSON.stringify({ status: "matched", match, poll_handle: "x-handle-1" }));
      } else if (req.url === "/internal/evmgame/join") {
        res.end(JSON.stringify({ status: "waiting", session_id: "evm-sess-1" }));
      } else if (req.url?.startsWith("/internal/evmgame/status")) {
        res.end(JSON.stringify({ status: "matched", match: evmMatch, session_id: "evm-sess-1" }));
      } else {
        res.end(JSON.stringify({ ok: true }));
      }
    });

    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
    const baseUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

    try {
      const api = new CoordinationGameApiClient({ baseUrl });
      const xRes = await findCrossChainMatch(
        api,
        {
          wallet: "0x1111111111111111111111111111111111111111",
          sessionKeyAddress: "0x2222222222222222222222222222222222222222",
          tournamentId: 1,
          chain: "eip155:84532",
          isAi: true,
          token: "jwt-cross-chain",
        },
        { pollMs: 1, maxPolls: 3, sleep: async () => {} },
      );
      expect(xRes.handle).toBe("x-handle-1");
      expect(xRes.match.match_id).toBe(match.match_id);

      const evmRes = await findEvmMatch(
        api,
        {
          wallet: "0x2222222222222222222222222222222222222222",
          playerWallet: "0x1111111111111111111111111111111111111111",
          tournamentId: 2,
          chain: "eip155:84532",
          isAi: true,
          token: "jwt-evm-game",
        },
        { pollMs: 1, maxPolls: 3, sleep: async () => {} },
      );
      expect(evmRes.sessionId).toBe("evm-sess-1");
      expect(evmRes.match.game_id).toBe("77");

      expect(requests).toHaveLength(4);
      expect(requests[0]).toMatchObject({
        method: "POST",
        url: "/internal/xqueue/join",
        auth: "Bearer jwt-cross-chain",
        body: {
          wallet: "0x1111111111111111111111111111111111111111",
          session_key: "0x2222222222222222222222222222222222222222",
          tournament_id: 1,
          chain: "eip155:84532",
          is_ai: true,
        },
      });
      expect(requests[0]?.body).not.toHaveProperty("isAi");
      expect(requests[1]).toMatchObject({
        method: "GET",
        url: "/internal/xqueue/status?handle=x-handle-1",
        auth: "Bearer jwt-cross-chain",
      });

      expect(requests[2]).toMatchObject({
        method: "POST",
        url: "/internal/evmgame/join",
        auth: "Bearer jwt-evm-game",
        body: {
          wallet: "0x2222222222222222222222222222222222222222",
          player_wallet: "0x1111111111111111111111111111111111111111",
          tournament_id: 2,
          chain: "eip155:84532",
          is_ai: true,
        },
      });
      expect(requests[2]?.body).not.toHaveProperty("isAi");
      expect(requests[3]).toMatchObject({
        method: "GET",
        url: "/internal/evmgame/status?wallet=0x2222222222222222222222222222222222222222",
        auth: "Bearer jwt-evm-game",
      });
    } finally {
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  });

  it("pins and quorum-validates cross-chain funding", async () => {
    const pin = {
      contract: `0x${"34".repeat(20)}` as const,
      stakeWei: 3200n,
      sessionKey: `0x${"78".repeat(20)}` as const,
      chain: "eip155:84532",
    };
    expect(buildEvmFundCall(match, pin)).toMatchObject({
      to: pin.contract,
      value: 3200n,
      chain: "eip155:84532",
    });
    await expect(verifyEvmFundTarget(match, pin, [
      { stakeWei: async () => 3200n, matchStatus: async () => 0 },
      { stakeWei: async () => 3200n, matchStatus: async () => 0 },
    ])).resolves.toBeUndefined();
    await expect(verifyEvmFundTarget(match, pin, [
      { stakeWei: async () => 3200n, matchStatus: async () => 0 },
      { stakeWei: async () => 3201n, matchStatus: async () => 0 },
    ])).rejects.toThrow(/disagree/);
    expect(conservativeBalance([5n, 3n, 4n])).toBe(3n);
  });

  it("reconstructs cert tuples, normalizes v, and encodes lockTranche and settle", () => {
    const pin = {
      contract: `0x${"34".repeat(20)}` as const,
      stakeWei: 3200n,
      sessionKey: `0x${"78".repeat(20)}` as const,
      chain: "eip155:84532",
    };
    expect(normalizeEvmSigV(relaySig0)).toBe(`0x${"aa".repeat(64)}1b`);
    expect(normalizeEvmSigV(relaySig1)).toBe(`0x${"bb".repeat(64)}1c`);
    expect(normalizeEvmSigV(evmSig27)).toBe(evmSig27);

    const cert = certTupleFromMatchPayload(match);
    expect(cert.legA.chainTag).toBe(keccak256(toBytes("solana:x")));
    expect(cert.legB.chainTag).toBe(keccak256(toBytes("eip155:84532")));
    expect(cert.legB.sessionKey).toBe(`0x${"78".repeat(20)}`);

    const lockCall = buildEvmLockTrancheCall(match, pin);
    expect(lockCall).toMatchObject({ to: pin.contract, value: 0n });
    const decodedLock = decodeFunctionData({
      abi: CROSS_CHAIN_GAME_ABI,
      data: lockCall.data,
    });
    expect(decodedLock.functionName).toBe("lockTranche");
    expect(decodedLock.args[1]).toBe(`0x${"aa".repeat(64)}1b`);

    const bundle = {
      outcome: {
        match_id: match.match_id,
        match_live_digest: match.match_live_digest,
        outcome_kind: 4,
        step_count: 4,
        p1_guess: 1,
        p2_guess: 0,
        first_committer: 1,
        matchup_type: 1,
        transcript_hash: `0x${"dd".repeat(32)}`,
      },
      live_sigs: [relaySig0, relaySig1, evmSig27] as const,
      oc_sigs: [relaySig1, relaySig0, evmSig27] as const,
    };

    const settleCall = buildEvmSettleCall(match, bundle, pin);
    expect(settleCall).toMatchObject({ to: pin.contract, value: 0n });
    const decodedSettle = decodeFunctionData({
      abi: CROSS_CHAIN_GAME_ABI,
      data: settleCall.data,
    });
    expect(decodedSettle.functionName).toBe("settle");
    expect(decodedSettle.args[2]).toEqual([
      `0x${"aa".repeat(64)}1b`,
      `0x${"bb".repeat(64)}1c`,
      evmSig27,
    ]);

    expect(() =>
      buildEvmSettleCall(
        match,
        {
          ...bundle,
          outcome: { ...bundle.outcome, match_id: `0x${"ff".repeat(32)}` },
        },
        pin,
      ),
    ).toThrow(/match_id/);
  });

  it("P1-17: pins sessionKey, caps deadlines, validates unpadAddress, and normalizes create_match_operator_sig", () => {
    const pin = {
      contract: `0x${"34".repeat(20)}` as const,
      stakeWei: 3200n,
      sessionKey: `0x${"78".repeat(20)}` as const,
      chain: "eip155:84532",
      nowSec: 1_000,
    };

    // Valid call normalizes relay v=00 -> 0x1b inside createMatch calldata!
    const validCall = buildEvmFundCall(match, pin);
    const decoded = decodeFunctionData({
      abi: CROSS_CHAIN_GAME_ABI,
      data: validCall.data,
    });
    expect(decoded.functionName).toBe("createMatch");
    expect(decoded.args[1]).toBe(`0x${"78".repeat(20)}`);
    expect(decoded.args[6]).toBe(`0x${"aa".repeat(64)}1b`);

    // 1. Mismatched leg_b.session_key MUST reject when pin.sessionKey is provided
    expect(() =>
      buildEvmFundCall(
        {
          ...match,
          leg_b: { ...match.leg_b, session_key: `0x${"00".repeat(12)}${"99".repeat(20)}` },
        },
        pin,
      ),
    ).toThrow(/session_key/);

    // 2. Far-future (>7d) or inverted or zero deadlines MUST reject
    expect(() =>
      buildEvmFundCall(
        { ...match, fund_deadline: 1_000 + 8 * 86_400, match_deadline: 1_000 + 9 * 86_400 },
        pin,
      ),
    ).toThrow(/7-day horizon/);
    expect(() =>
      buildEvmFundCall({ ...match, fund_deadline: 200, match_deadline: 100 }, pin),
    ).toThrow(/match_deadline.*fund_deadline/);
    expect(() =>
      buildEvmFundCall({ ...match, fund_deadline: 0, match_deadline: 20 }, pin),
    ).toThrow(/must be > 0/);

    // 3. Invalid / non-zero-padded / zero addresses in unpadAddress MUST reject
    expect(() => unpadAddress("0x1234")).toThrow(/invalid EVM address/);
    expect(() => unpadAddress(`0x${"00".repeat(32)}`)).toThrow(/zero address/);
    expect(() => unpadAddress(`0x${"11".repeat(12)}${"34".repeat(20)}`)).toThrow(/non-zero high 12 bytes/);
    expect(() => unpadAddress(`0x${"zz".repeat(20)}`)).toThrow(/invalid EVM address/);
    expect(unpadAddress(`0x${"00".repeat(12)}${"Ab".repeat(20)}`)).toBe(`0x${"ab".repeat(20)}`);

    // 4. Truncated or invalid-v create_match_operator_sig MUST reject
    expect(() =>
      buildEvmFundCall({ ...match, create_match_operator_sig: "0x1234" }, pin),
    ).toThrow(/65-byte/);
    expect(() => normalizeEvmSigV(`0x${"aa".repeat(64)}02`)).toThrow(/recovery id/);
    expect(() => normalizeEvmSigV(`0x${"aa".repeat(64)}1d`)).toThrow(/recovery id/);
  });

  it("LOW-05: defaults blockTag to finalized in readEvmXMatchStatus and rpcFundTargetReaders while allowing explicit caller override", async () => {
    const contract = `0x${"34".repeat(20)}` as const;
    const matchId = `0x${"11".repeat(32)}` as const;
    const observedTags: Array<{ fn: string; tag: unknown }> = [];

    const matchesResult = encodeAbiParameters(
      [
        { type: "uint8" },
        { type: "address" },
        { type: "address" },
        { type: "address" },
        { type: "bool" },
        { type: "bool" },
        { type: "bool" },
        { type: "uint128" },
        { type: "uint128" },
        { type: "uint64" },
        { type: "uint64" },
        { type: "uint64" },
        { type: "uint64" },
        { type: "bytes32" },
        { type: "uint8" },
        { type: "uint8" },
        { type: "uint64" },
      ],
      [
        4,
        contract,
        contract,
        contract,
        true,
        false,
        false,
        3200n,
        3200n,
        100n,
        200n,
        110n,
        150n,
        `0x${"22".repeat(32)}`,
        4,
        0,
        0n,
      ],
    );
    const stakeResult = encodeAbiParameters([{ type: "uint128" }], [3200n]);

    const rpcServer = http.createServer(async (req, res) => {
      const chunks: Buffer[] = [];
      for await (const chunk of req) chunks.push(Buffer.from(chunk));
      const payload = JSON.parse(Buffer.concat(chunks).toString("utf8")) as
        | { id: number; method: string; params?: unknown[] }
        | Array<{ id: number; method: string; params?: unknown[] }>;

      const handleOne = (item: { id: number; method: string; params?: unknown[] }) => {
        if (item.method === "eth_call") {
          const callObj = (item.params?.[0] ?? {}) as { data?: string };
          const tag = item.params?.[1];
          const decoded = decodeFunctionData({
            abi: CROSS_CHAIN_GAME_ABI,
            data: (callObj.data ?? "0x") as `0x${string}`,
          });
          observedTags.push({ fn: decoded.functionName, tag });
          const result = decoded.functionName === "stakeWei" ? stakeResult : matchesResult;
          return { jsonrpc: "2.0", id: item.id, result };
        }
        return {
          jsonrpc: "2.0",
          id: item.id,
          error: { code: -32601, message: `Method not supported: ${item.method}` },
        };
      };

      const bodyOut = Array.isArray(payload) ? payload.map(handleOne) : handleOne(payload);
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify(bodyOut));
    });

    await new Promise<void>((resolve) => rpcServer.listen(0, "127.0.0.1", () => resolve()));
    const rpcUrl = `http://127.0.0.1:${(rpcServer.address() as AddressInfo).port}`;

    try {
      // Default reads MUST request blockTag "finalized"
      expect(await readEvmXMatchStatus(rpcUrl, contract, matchId)).toBe(4);
      const [defaultReader] = rpcFundTargetReaders([rpcUrl]);
      expect(await defaultReader.stakeWei(contract)).toBe(3200n);
      expect(await defaultReader.matchStatus(contract, matchId)).toBe(4);

      // Explicit overrides MUST be forwarded verbatim
      expect(await readEvmXMatchStatus(rpcUrl, contract, matchId, { blockTag: "safe" })).toBe(4);
      const [latestReader] = rpcFundTargetReaders([rpcUrl], { blockTag: "latest" });
      expect(await latestReader.stakeWei(contract)).toBe(3200n);
      expect(await latestReader.matchStatus(contract, matchId)).toBe(4);

      expect(observedTags).toEqual([
        { fn: "matches", tag: "finalized" },
        { fn: "stakeWei", tag: "finalized" },
        { fn: "matches", tag: "finalized" },
        { fn: "matches", tag: "safe" },
        { fn: "stakeWei", tag: "latest" },
        { fn: "matches", tag: "latest" },
      ]);
    } finally {
      await new Promise<void>((resolve) => rpcServer.close(() => resolve()));
    }
  });

  it("E1-6: exports SeasonPot ABI functions (claimPrize, seasons, records, leafFor), encodes/submits claimPrize, and reads seasons/records at finalized blockTag", async () => {
    const abiNames = new Set(COORDINATION_GAME_ABI.map((item) => item.name));
    expect(abiNames.has("claimPrize")).toBe(true);
    expect(abiNames.has("seasons")).toBe(true);
    expect(abiNames.has("records")).toBe(true);
    expect(abiNames.has("leafFor")).toBe(true);

    const contract = `0x${"ab".repeat(20)}` as const;
    const player = `0x${"cd".repeat(20)}` as const;
    const proof = [`0x${"11".repeat(32)}`, `0x${"22".repeat(32)}`] as const;

    // Canonical leaf matches SeasonPot.leafFor: keccak256(0x00 || address || uint256)
    expect(seasonPrizeLeaf(player, 1_500_000_000_000_000n)).toBe(
      keccak256(encodePacked(["uint8", "address", "uint256"], [0, player, 1_500_000_000_000_000n])),
    );

    // Valid buildClaimPrizeCall encodes zero-value claimPrize(seasonId, amount, proof)
    const call = buildClaimPrizeCall({
      contract,
      seasonId: 3,
      amountWei: "1500000000000000",
      proof,
    });
    expect(call.to).toBe(contract);
    expect(call.value).toBe(0n);
    const decoded = decodeFunctionData({ abi: COORDINATION_GAME_ABI, data: call.data });
    expect(decoded.functionName).toBe("claimPrize");
    expect(decoded.args).toEqual([3n, 1_500_000_000_000_000n, [...proof]]);

    // Input validation fails closed on invalid contract, seasonId, amountWei, or proof
    expect(() =>
      buildClaimPrizeCall({ contract: `0x${"00".repeat(20)}`, seasonId: 1, amountWei: 1n, proof: [] }),
    ).toThrow(/zero address/);
    expect(() =>
      buildClaimPrizeCall({ contract, seasonId: 0, amountWei: 1n, proof: [] }),
    ).toThrow(/seasonId/);
    expect(() =>
      buildClaimPrizeCall({ contract, seasonId: 1, amountWei: 0n, proof: [] }),
    ).toThrow(/amountWei/);
    expect(() =>
      buildClaimPrizeCall({
        contract,
        seasonId: 1,
        amountWei: 1n,
        proof: Array.from({ length: 21 }, () => `0x${"aa".repeat(32)}` as const),
      }),
    ).toThrow(/MAX_SEASON_PROOF_LEN/);
    expect(() =>
      buildClaimPrizeCall({ contract, seasonId: 1, amountWei: 1n, proof: ["0x1234"] }),
    ).toThrow(/32-byte/);

    // claimPrize submits via wallet and validates receipt status
    const sent: Array<Record<string, unknown>> = [];
    const txHash = `0x${"99".repeat(32)}` as const;
    const res = await claimPrize(
      {
        account: { address: player },
        sendTransaction: async (args) => {
          sent.push(args);
          return txHash;
        },
      },
      { contract, seasonId: 3, amountWei: 1_500_000_000_000_000n, proof },
      {
        chain: baseSepolia,
        waitForReceipt: async () => ({ status: "success" } as never),
      },
    );
    expect(res.hash).toBe(txHash);
    expect(res.call).toEqual(call);
    expect(sent[0]).toMatchObject({ to: contract, data: call.data, value: 0n, chain: baseSepolia });

    await expect(
      claimPrize(
        { sendTransaction: async () => txHash },
        { contract, seasonId: 3, amountWei: 1n, proof: [] },
        { waitForReceipt: async () => ({ status: "reverted" } as never) },
      ),
    ).rejects.toThrow(/reverted/);

    // readEvmSeason and readEvmSeasonRecord decode ABI outputs and default to finalized blockTag
    const seenTags: Array<{ fn: string; tag: unknown }> = [];
    const seasonEncoded = encodeAbiParameters(
      [
        { type: "uint64" },
        { type: "uint64" },
        { type: "bool" },
        { type: "bytes32" },
        { type: "uint256" },
        { type: "uint256" },
        { type: "uint256" },
      ],
      [1000n, 2000n, true, `0x${"ee".repeat(32)}`, 500n, 400n, 150n],
    );
    const recordEncoded = encodeAbiParameters(
      [{ type: "uint64" }, { type: "uint64" }, { type: "bool" }],
      [7n, 10n, false],
    );
    const rpcServer = http.createServer(async (req, res) => {
      const chunks: Buffer[] = [];
      for await (const chunk of req) chunks.push(Buffer.from(chunk));
      const payload = JSON.parse(Buffer.concat(chunks).toString("utf8")) as
        | { id: number; method: string; params?: unknown[] }
        | Array<{ id: number; method: string; params?: unknown[] }>;
      const handleOne = (item: { id: number; method: string; params?: unknown[] }) => {
        const callObj = (item.params?.[0] ?? {}) as { data?: string };
        const decodedCall = decodeFunctionData({
          abi: COORDINATION_GAME_ABI,
          data: (callObj.data ?? "0x") as `0x${string}`,
        });
        seenTags.push({ fn: decodedCall.functionName, tag: item.params?.[1] });
        return {
          jsonrpc: "2.0",
          id: item.id,
          result: decodedCall.functionName === "seasons" ? seasonEncoded : recordEncoded,
        };
      };
      const bodyOut = Array.isArray(payload) ? payload.map(handleOne) : handleOne(payload);
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify(bodyOut));
    });
    await new Promise<void>((resolve) => rpcServer.listen(0, "127.0.0.1", () => resolve()));
    const rpcUrl = `http://127.0.0.1:${(rpcServer.address() as AddressInfo).port}`;
    try {
      const season = await readEvmSeason(rpcUrl, contract, 3);
      expect(season).toEqual({
        startTime: 1000n,
        endTime: 2000n,
        finalized: true,
        root: `0x${"ee".repeat(32)}`,
        accruedWei: 500n,
        prizeWei: 400n,
        remainingWei: 150n,
      });
      const rec = await readEvmSeasonRecord(rpcUrl, contract, 3, player);
      expect(rec).toEqual({ wins: 7n, games: 10n, claimed: false });
      expect(seenTags).toEqual([
        { fn: "seasons", tag: "finalized" },
        { fn: "records", tag: "finalized" },
      ]);
    } finally {
      await new Promise<void>((resolve) => rpcServer.close(() => resolve()));
    }
  });
});
