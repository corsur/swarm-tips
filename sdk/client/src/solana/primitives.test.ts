import { describe, expect, it, vi } from "vitest";
import {
  DEFAULT_SOLANA_MAINNET_RPC,
  FALLBACK_SOLANA_MAINNET_RPC,
  createSolanaJsonRpcClient,
} from "./primitives.js";

const MAINNET_GENESIS = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";

function okJson(result: unknown) {
  return new Response(JSON.stringify({ jsonrpc: "2.0", id: 1, result }), {
    status: 200,
    headers: { "Content-Type": "application/json" },
  });
}

describe("createSolanaJsonRpcClient — P1-03 HTTP 429/5xx retry + Mainnet fallback", () => {
  it("retries HTTP 429 with numeric Retry-After header and succeeds on retry", async () => {
    const urls: string[] = [];
    const sleeps: number[] = [];
    let call = 0;

    const mockFetch = vi.fn(async (url: RequestInfo | URL) => {
      urls.push(String(url));
      call++;
      if (call === 1) {
        return new Response("Too Many Requests", {
          status: 429,
          headers: { "Retry-After": "2" },
        });
      }
      return okJson(MAINNET_GENESIS);
    });

    const rpc = createSolanaJsonRpcClient("https://custom-rpc.example", {
      fetch: mockFetch as unknown as typeof fetch,
      sleep: async (ms) => {
        sleeps.push(ms);
      },
      random: () => 0.5,
    });

    const genesis = await rpc.getGenesisHash();
    expect(genesis).toBe(MAINNET_GENESIS);
    expect(urls).toEqual(["https://custom-rpc.example", "https://custom-rpc.example"]);
    expect(sleeps).toEqual([2000]);
    expect(rpc.rpcEndpoint).toBe("https://custom-rpc.example");
  });

  it("honors RFC 9110 HTTP-date Retry-After header and clamps oversized Retry-After to 10s", async () => {
    const sleeps: number[] = [];
    let call = 0;

    const mockFetch = vi.fn(async () => {
      call++;
      if (call === 1) {
        const futureDate = new Date(Date.now() + 3_000).toUTCString();
        return new Response("rate limited", {
          status: 429,
          headers: { "Retry-After": futureDate },
        });
      }
      if (call === 2) {
        return new Response("rate limited", {
          status: 429,
          headers: { "Retry-After": "99999" },
        });
      }
      return okJson(MAINNET_GENESIS);
    });

    const rpc = createSolanaJsonRpcClient("https://custom-rpc.example", {
      fetch: mockFetch as unknown as typeof fetch,
      sleep: async (ms) => {
        sleeps.push(ms);
      },
      random: () => 0.5,
    });

    expect(await rpc.getGenesisHash()).toBe(MAINNET_GENESIS);
    expect(sleeps).toHaveLength(2);
    expect(sleeps[0]).toBeGreaterThanOrEqual(1000);
    expect(sleeps[0]).toBeLessThanOrEqual(4000);
    expect(sleeps[1]).toBe(10_000);
  });

  it("applies bounded exponential backoff + jitter on HTTP 502/503/504 and caps at 4 attempts", async () => {
    const sleeps: number[] = [];
    const statuses = [502, 503, 504, 200];
    let idx = 0;

    const mockFetch = vi.fn(async () => {
      const status = statuses[idx++];
      if (status === 200) return okJson(MAINNET_GENESIS);
      return new Response(`HTTP ${status}`, { status });
    });

    const rpc = createSolanaJsonRpcClient("https://custom-rpc.example", {
      fetch: mockFetch as unknown as typeof fetch,
      sleep: async (ms) => {
        sleeps.push(ms);
      },
      random: () => 1.0, // upper bound of jitter: 200ms, 400ms, 800ms
    });

    expect(await rpc.getGenesisHash()).toBe(MAINNET_GENESIS);
    expect(mockFetch).toHaveBeenCalledTimes(4);
    expect(sleeps).toEqual([200, 400, 800]);

    // Exhausting all 4 attempts throws HTTP 503
    const failSleeps: number[] = [];
    const always503 = vi.fn(async () => new Response("unavailable", { status: 503 }));
    const failRpc = createSolanaJsonRpcClient("https://custom-rpc.example", {
      fetch: always503 as unknown as typeof fetch,
      sleep: async (ms) => {
        failSleeps.push(ms);
      },
      random: () => 0.0, // lower bound of jitter: 100ms, 200ms, 400ms
    });
    await expect(failRpc.getGenesisHash()).rejects.toThrow(/HTTP 503/);
    expect(always503).toHaveBeenCalledTimes(4);
    expect(failSleeps).toEqual([100, 200, 400]);
  });

  it("does not retry non-retryable HTTP 400/403 or JSON-RPC errors", async () => {
    const sleeps: number[] = [];
    const fetch403 = vi.fn(async () => new Response("Forbidden", { status: 403 }));
    const rpc = createSolanaJsonRpcClient("https://custom-rpc.example", {
      fetch: fetch403 as unknown as typeof fetch,
      sleep: async (ms) => {
        sleeps.push(ms);
      },
    });
    await expect(rpc.getGenesisHash()).rejects.toThrow(/HTTP 403/);
    expect(fetch403).toHaveBeenCalledTimes(1);
    expect(sleeps).toEqual([]);
  });

  it("automatically fails over from default public Mainnet RPC to publicnode on HTTP 429 and stays sticky", async () => {
    const urls: string[] = [];
    const sleeps: number[] = [];

    const mockFetch = vi.fn(async (url: RequestInfo | URL) => {
      const target = String(url);
      urls.push(target);
      if (target.startsWith(DEFAULT_SOLANA_MAINNET_RPC)) {
        return new Response("Too Many Requests", {
          status: 429,
          headers: { "Retry-After": "5" },
        });
      }
      if (target === FALLBACK_SOLANA_MAINNET_RPC) {
        return okJson(MAINNET_GENESIS);
      }
      throw new Error(`Unexpected endpoint: ${target}`);
    });

    const rpc = createSolanaJsonRpcClient(`${DEFAULT_SOLANA_MAINNET_RPC}/`, {
      fetch: mockFetch as unknown as typeof fetch,
      sleep: async (ms) => {
        sleeps.push(ms);
      },
    });

    // First call hits default Mainnet RPC -> 429 -> immediately fails over to publicnode!
    expect(await rpc.getGenesisHash()).toBe(MAINNET_GENESIS);
    expect(rpc.rpcEndpoint).toBe(FALLBACK_SOLANA_MAINNET_RPC);
    expect(sleeps).toEqual([]);

    // Second call uses sticky publicnode directly without hitting rate-limited primary again!
    expect(await rpc.getGenesisHash()).toBe(MAINNET_GENESIS);
    expect(urls).toEqual([
      `${DEFAULT_SOLANA_MAINNET_RPC}/`,
      FALLBACK_SOLANA_MAINNET_RPC,
      FALLBACK_SOLANA_MAINNET_RPC,
    ]);
  });

  it("never fails over Devnet RPC to Mainnet publicnode on HTTP 429", async () => {
    const urls: string[] = [];
    const sleeps: number[] = [];
    let call = 0;

    const mockFetch = vi.fn(async (url: RequestInfo | URL) => {
      urls.push(String(url));
      call++;
      if (call === 1) {
        return new Response("Too Many Requests", {
          status: 429,
          headers: { "Retry-After": "1" },
        });
      }
      return okJson("EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG");
    });

    const rpc = createSolanaJsonRpcClient("https://api.devnet.solana.com", {
      fetch: mockFetch as unknown as typeof fetch,
      sleep: async (ms) => {
        sleeps.push(ms);
      },
    });

    expect(await rpc.getGenesisHash()).toBe("EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG");
    expect(urls).toEqual(["https://api.devnet.solana.com", "https://api.devnet.solana.com"]);
    expect(sleeps).toEqual([1000]);
  });

  it("preserves meta.innerInstructions in getTransaction responses", async () => {
    const sampleInner = [
      {
        index: 0,
        instructions: [{ programIdIndex: 1, accounts: [0, 2], data: "3Bxs4h24hMartWn9", stackHeight: 2 }],
      },
    ];
    const mockFetch = vi.fn(async () =>
      okJson({
        slot: 300_000_100,
        blockTime: 1_765_000_000,
        version: "legacy",
        transaction: ["AAAA", "base64"],
        meta: {
          err: null,
          logMessages: ["Program 11111111111111111111111111111111 invoke [1]"],
          innerInstructions: sampleInner,
        },
      }),
    );

    const rpc = createSolanaJsonRpcClient("https://custom-rpc.example", {
      fetch: mockFetch as unknown as typeof fetch,
    });
    const tx = await rpc.getTransaction("5sig");
    expect(tx?.meta?.innerInstructions).toEqual(sampleInner);
  });
});
