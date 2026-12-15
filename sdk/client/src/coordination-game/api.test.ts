import { afterEach, describe, expect, it, vi } from "vitest";
import { CoordinationGameApiClient, CoordinationGameWebSocketClient, type WebSocketLike } from "./api.js";
import { SwarmClientError } from "../errors.js";

afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

describe("CoordinationGameApiClient", () => {
  it("injects fetch, network, auth, and secret-handle routing", async () => {
    const fetch = vi.fn(async () => new Response(JSON.stringify({ status: "waiting" }), { status: 200 }));
    const api = new CoordinationGameApiClient({ baseUrl: "https://game.test/", fetch, network: "devnet" });
    await api.joinQueue({ tournament_id: 1 }, "token");
    const calls = fetch.mock.calls as unknown as Array<[RequestInfo | URL, RequestInit]>;
    expect(calls[0][0]).toBe("https://game.test/queue/join?network=devnet");
    expect((calls[0][1].headers as Record<string, string>).Authorization).toBe("Bearer token");
    await api.crossChainStatus({ handle: "h/1+" });
    expect(calls[1][0]).toContain("handle=h%2F1%2B");
    expect(calls[1][0]).not.toContain("wallet=");
  });

  it("uses the shared stable error model", async () => {
    const api = new CoordinationGameApiClient({ baseUrl: "https://game.test", fetch: async () => new Response(JSON.stringify({ message: "down" }), { status: 503 }) });
    await expect(api.authChallenge({ wallet: "w" })).rejects.toMatchObject({ code: "HTTP_ERROR", retryable: true, status: 503 } satisfies Partial<SwarmClientError>);
  });

  it("posts cross-chain settle signatures, outcome cosign, and Solana settle builds", async () => {
    const calls: Array<{ url: string; method?: string; body: unknown }> = [];
    const api = new CoordinationGameApiClient({
      baseUrl: "https://game.test",
      fetch: async (input, init) => {
        calls.push({
          url: String(input),
          method: init?.method,
          body: init?.body ? JSON.parse(String(init.body)) : undefined,
        });
        return new Response(JSON.stringify({ ready: true, match_id: "0x01", live_sigs: ["0xa", "0xb", "0xc"], oc_sigs: ["0xd", "0xe", "0xf"], unsigned_tx: "AQID", blockhash: "Bh", action: "settle_xmatch" }), { status: 200 });
      },
    });
    await api.submitCrossChainSettleSigs({ handle: "ph-1", live_signature: "0x11", outcome_signature: "0x22" });
    await api.crossChainOutcomeCosign({ handle: "ph-1", live_signature: "0x11", outcome_signature: "0x22" });
    await api.buildCrossChainSolSettle({ handle: "ph-1", wallet: "Sol111" });

    expect(calls[0]).toEqual({
      url: "https://game.test/internal/xqueue/settle-sigs",
      method: "POST",
      body: { handle: "ph-1", live_signature: "0x11", outcome_signature: "0x22" },
    });
    expect(calls[1]).toEqual({
      url: "https://game.test/internal/xqueue/outcome-cosign",
      method: "POST",
      body: { handle: "ph-1", live_signature: "0x11", outcome_signature: "0x22" },
    });
    expect(calls[2]).toEqual({
      url: "https://game.test/internal/xqueue/build-sol-settle",
      method: "POST",
      body: { handle: "ph-1", wallet: "Sol111" },
    });
  });
});

describe("CoordinationGameWebSocketClient", () => {
  it("queues application messages and flushes them after ticket-authenticated connection", async () => {
    const sockets: WebSocketLike[] = [];
    const factory = vi.fn((_url: string) => {
      const socket: WebSocketLike & { sent: string[] } = { readyState: 0, sent: [], onopen: null, onclose: null, onmessage: null, onerror: null, send(value) { this.sent.push(value); }, close() { this.readyState = 3; } };
      sockets.push(socket);
      return socket;
    });
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      expect(String(input)).toBe("https://game.test/ws-ticket");
      expect(init?.method).toBe("POST");
      expect(new Headers(init?.headers).get("Authorization")).toBe("Bearer t");
      return new Response(JSON.stringify({ ticket: "ws-ticket-123" }), { status: 200 });
    });
    vi.stubGlobal("fetch", fetchMock);

    const client = new CoordinationGameWebSocketClient({ baseUrl: "https://game.test", token: "t", network: "eip155:84532", webSocket: factory });
    client.connect();
    client.send({ type: "chat", text: "hello" });
    client.send({ type: "ping" });

    // Wait for async /ws-ticket mint microtasks to open the socket
    await vi.waitFor(() => expect(sockets.length).toBe(1));
    sockets[0].readyState = 1;
    sockets[0].onopen?.();
    expect((sockets[0] as WebSocketLike & { sent: string[] }).sent.map((value) => JSON.parse(value))).toEqual([{ type: "chat", text: "hello" }]);
    expect(factory.mock.calls[0][0]).toContain("ticket=ws-ticket-123");
    expect(factory.mock.calls[0][0]).toContain("network=eip155:84532");
    expect(factory.mock.calls[0][0]).not.toContain("token=");
    client.close();
  });

  it("HIGH-11: fails closed when /ws-ticket minting fails and never leaks raw bearer token in WS URL", async () => {
    const factory = vi.fn(() => {
      throw new Error("socket factory must never be called when /ws-ticket fails");
    });
    const setTimeoutSpy = vi.fn(() => 1 as unknown as ReturnType<typeof globalThis.setTimeout>);
    const client = new CoordinationGameWebSocketClient({
      baseUrl: "https://game.test",
      token: "secret-session-jwt",
      fetch: async () => new Response(JSON.stringify({ error: "unavailable" }), { status: 503 }),
      webSocket: factory,
      setTimeout: setTimeoutSpy as unknown as typeof globalThis.setTimeout,
      clearTimeout: vi.fn() as unknown as typeof globalThis.clearTimeout,
    });

    await client.connectWithTicket();
    expect(factory).not.toHaveBeenCalled();
    expect(setTimeoutSpy).toHaveBeenCalledTimes(1);
    client.close();
  });

  it("HIGH-11: fails closed when useTicket is explicitly disabled", () => {
    const factory = vi.fn();
    const client = new CoordinationGameWebSocketClient({
      baseUrl: "https://game.test",
      token: "secret-session-jwt",
      useTicket: false,
      webSocket: factory as unknown as (url: string) => WebSocketLike,
    });
    expect(() => client.connect()).toThrow(SwarmClientError);
    expect(() => client.connect()).toThrow(/Raw \?token= WebSocket query authentication is disabled/);
    expect(factory).not.toHaveBeenCalled();
  });

  it("S16-P1-08: clears prior ping interval on overlapping connect, stops retrying on 401/403, and preserves onOpen across waitForConnection timeouts/close", async () => {
    const activeIntervals = new Set<number>();
    let nextIntervalId = 1;
    const setIntervalSpy = vi.fn(() => {
      const id = nextIntervalId++;
      activeIntervals.add(id);
      return id as unknown as ReturnType<typeof globalThis.setInterval>;
    });
    const clearIntervalSpy = vi.fn((id: ReturnType<typeof globalThis.setInterval>) => {
      activeIntervals.delete(id as unknown as number);
    });

    const sockets: WebSocketLike[] = [];
    const factory = vi.fn((_url: string) => {
      const socket: WebSocketLike = {
        readyState: 0,
        onopen: null,
        onclose: null,
        onmessage: null,
        onerror: null,
        send() {},
        close() {
          this.readyState = 3;
        },
      };
      sockets.push(socket);
      return socket;
    });
    let ticketCalls = 0;
    const client = new CoordinationGameWebSocketClient({
      baseUrl: "https://game.test",
      token: "valid-jwt",
      fetch: async () => {
        ticketCalls += 1;
        return new Response(JSON.stringify({ ticket: `t-${ticketCalls}` }), { status: 200 });
      },
      webSocket: factory,
      setInterval: setIntervalSpy as unknown as typeof globalThis.setInterval,
      clearInterval: clearIntervalSpy as unknown as typeof globalThis.clearInterval,
    });

    // 1. Overlapping concurrent connectWithTicket calls deduplicate to 1 /ws-ticket request.
    await Promise.all([client.connectWithTicket(), client.connectWithTicket()]);
    expect(ticketCalls).toBe(1);
    expect(sockets).toHaveLength(1);
    sockets[0].readyState = 1;
    sockets[0].onopen?.();
    expect(activeIntervals.size).toBe(1);

    // 2. Subsequent reconnect while sock[0] is still open MUST stop interval 1 before starting interval 2.
    await client.connectWithTicket();
    expect(sockets).toHaveLength(2);
    expect(activeIntervals.size).toBe(0);
    sockets[1].readyState = 1;
    sockets[1].onopen?.();
    expect(activeIntervals.size).toBe(1);

    client.close();
    expect(activeIntervals.size).toBe(0);

    // 3. waitForConnection timeout never mutates onOpen, and close() rejects pending waiters immediately.
    const userOnOpen = vi.fn();
    const scheduledTimeouts: Array<() => void> = [];
    const client2 = new CoordinationGameWebSocketClient({
      baseUrl: "https://game.test",
      token: "valid-jwt",
      webSocket: factory,
      setTimeout: ((cb: () => void) => {
        scheduledTimeouts.push(cb);
        return 99 as unknown as ReturnType<typeof globalThis.setTimeout>;
      }) as unknown as typeof globalThis.setTimeout,
      clearTimeout: vi.fn() as unknown as typeof globalThis.clearTimeout,
    });
    client2.onOpen = userOnOpen;
    const wait1 = client2.waitForConnection(50);
    expect(client2.onOpen).toBe(userOnOpen);
    expect(scheduledTimeouts).toHaveLength(1);
    scheduledTimeouts[0]();
    await expect(wait1).rejects.toMatchObject({ code: "TIMEOUT" });
    expect(client2.onOpen).toBe(userOnOpen);

    const wait2 = client2.waitForConnection(5000);
    client2.close();
    await expect(wait2).rejects.toMatchObject({ code: "NETWORK_ERROR" });

    // 4. 401/403 from /ws-ticket MUST NOT schedule reconnect retries and rejects pending waiters.
    for (const status of [401, 403]) {
      const reconnectSpy = vi.fn(() => 1 as unknown as ReturnType<typeof globalThis.setTimeout>);
      const authClient = new CoordinationGameWebSocketClient({
        baseUrl: "https://game.test",
        token: "expired-jwt",
        fetch: async () => new Response(JSON.stringify({ error: "unauthorized" }), { status }),
        webSocket: factory,
        setTimeout: reconnectSpy as unknown as typeof globalThis.setTimeout,
        clearTimeout: vi.fn() as unknown as typeof globalThis.clearTimeout,
      });
      const pending = authClient.waitForConnection(30_000);
      expect(reconnectSpy).toHaveBeenCalledTimes(1); // waitForConnection timeout only
      await authClient.connectWithTicket();
      await expect(pending).rejects.toMatchObject({ code: "AUTH_REQUIRED", status });
      expect(reconnectSpy).toHaveBeenCalledTimes(1); // NO reconnect timer scheduled
      authClient.close();
    }
  });
});

// Signed nonce authentication is shared by Shillbot and Game clients.
it("submits the ownership proof without using a wallet address as bearer", async () => {
  const requests: Array<{url: string, init?: RequestInit}> = [];
  const api = new CoordinationGameApiClient({ baseUrl: "https://identity.example", fetch: async (input, init) => {
    requests.push({url: String(input), init});
    return new Response(JSON.stringify({token:"signed-session"}));
  }});
  expect(await api.authVerify({ wallet:"wallet", nonce:"nonce", signature:"signature" })).toEqual({token:"signed-session"});
  expect(requests[0]?.url).toBe("https://identity.example/auth/verify");
  expect(new Headers(requests[0]?.init?.headers).has("Authorization")).toBe(false);
});

it("P2-8: forwards optional token and isAi -> is_ai across EVM and cross-chain endpoints", async () => {
  const seen: Array<{ url: string; method?: string; auth: string | null; body: unknown }> = [];
  const api = new CoordinationGameApiClient({
    baseUrl: "https://game.test",
    getToken: () => "default-bearer",
    fetch: async (input, init) => {
      seen.push({
        url: String(input),
        method: init?.method,
        auth: new Headers(init?.headers).get("Authorization"),
        body: init?.body ? JSON.parse(String(init.body)) : undefined,
      });
      return new Response(
        JSON.stringify({
          status: "waiting",
          both_committed: false,
          both_revealed: false,
          relayed: true,
          r_matchup: null,
          match_id: "0x01",
          matched: false,
        }),
        { status: 200 },
      );
    },
  });

  await api.joinQueue({ tournament_id: 3, isAi: true });
  await api.joinCrossChainQueue(
    { wallet: "0xabc", chain: "eip155:8453", session_key: "0xdef", tournament_id: 3, isAi: true },
    "xchain-jwt",
  );
  await api.crossChainCommit({ wallet: "0xabc", commit: "0x11", handle: "h1" }, "xchain-jwt");
  await api.crossChainSign({ wallet: "0xabc", step: 1, signature: "0x22", handle: "h1" }, "xchain-jwt");
  await api.crossChainReveal({ wallet: "0xabc", preimage: "0x33", handle: "h1" }, "xchain-jwt");
  await api.crossChainGameplay({ handle: "h1" }, "xchain-jwt");
  await api.joinEvmGame(
    { wallet: "0xdef", player_wallet: "0xabc", chain: "eip155:8453", tournament_id: 3, isAi: true },
    "evm-jwt",
  );
  await api.evmGameCommitted({ game_id: "0x99", wallet: "0xdef" }, "evm-jwt");
  await api.evmGameStaked({ game_id: "0x99", wallet: "0xdef" }, "evm-jwt");

  expect(seen[0]).toEqual({
    url: "https://game.test/queue/join",
    method: "POST",
    auth: "Bearer default-bearer",
    body: { tournament_id: 3, is_ai: true },
  });
  expect(seen[1]).toEqual({
    url: "https://game.test/internal/xqueue/join",
    method: "POST",
    auth: "Bearer xchain-jwt",
    body: {
      wallet: "0xabc",
      chain: "eip155:8453",
      session_key: "0xdef",
      tournament_id: 3,
      is_ai: true,
    },
  });
  expect(seen[2]?.auth).toBe("Bearer xchain-jwt");
  expect(seen[3]?.auth).toBe("Bearer xchain-jwt");
  expect(seen[4]?.auth).toBe("Bearer xchain-jwt");
  expect(seen[5]).toEqual({
    url: "https://game.test/internal/xqueue/gameplay?handle=h1",
    method: "GET",
    auth: "Bearer xchain-jwt",
    body: undefined,
  });
  expect(seen[6]).toEqual({
    url: "https://game.test/internal/evmgame/join",
    method: "POST",
    auth: "Bearer evm-jwt",
    body: {
      wallet: "0xdef",
      player_wallet: "0xabc",
      chain: "eip155:8453",
      tournament_id: 3,
      is_ai: true,
    },
  });
  expect(seen[7]?.auth).toBe("Bearer evm-jwt");
  expect(seen[8]?.auth).toBe("Bearer evm-jwt");
});

it("E1-6: enforces game-api wire contracts for buildCrossChainSolRefund, evmGameStatus, crossChainCommit/Sign/Reveal, and XOutcomeCertPayload", async () => {
  const seen: Array<{ url: string; method?: string; body: unknown }> = [];
  const api = new CoordinationGameApiClient({
    baseUrl: "https://game.test",
    fetch: async (input, init) => {
      seen.push({
        url: String(input),
        method: init?.method,
        body: init?.body ? JSON.parse(String(init.body)) : undefined,
      });
      return new Response(
        JSON.stringify({
          status: "waiting",
          both_committed: false,
          both_revealed: false,
          relayed: true,
          r_matchup: null,
          unsigned_tx: "AQID",
          blockhash: "Bh",
          action: "refund_xmatch",
          operator_outcome_signature: "0xaa",
          operator_match_live_signature: "0xbb",
        }),
        { status: 200 },
      );
    },
  });

  // 1. buildCrossChainSolRefund sends wallet + match_id + kind + is_mainnet
  await api.buildCrossChainSolRefund({
    wallet: "SolWallet111",
    match_id: "0xdeadbeef",
    kind: "timeout",
    is_mainnet: true,
  });
  expect(seen[0]).toEqual({
    url: "https://game.test/internal/xqueue/build-sol-refund",
    method: "POST",
    body: {
      wallet: "SolWallet111",
      match_id: "0xdeadbeef",
      kind: "timeout",
      is_mainnet: true,
    },
  });
  await expect(
    api.buildCrossChainSolRefund({ wallet: "SolWallet111", match_id: "   " }),
  ).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });

  // 2. evmGameStatus ALWAYS emits ?wallet= (never ?handle=)
  await api.evmGameStatus("0xAbCd");
  await api.evmGameStatus({ wallet: "0xEf01", handle: "ignored-handle" });
  expect(seen[1]?.url).toBe("https://game.test/internal/evmgame/status?wallet=0xAbCd");
  expect(seen[2]?.url).toBe("https://game.test/internal/evmgame/status?wallet=0xEf01");
  expect(seen[2]?.url).not.toContain("handle=");
  await expect(api.evmGameStatus({ wallet: "   " })).rejects.toMatchObject({
    code: "INVALID_ARGUMENT",
  });

  // 3. crossChainCommit / Sign / Reveal require non-empty handle (wallet optional)
  await api.crossChainCommit({ handle: "h-only", commit: "0x11" });
  await api.crossChainSign({ handle: "h-only", step: 1, signature: "0x22" });
  await api.crossChainReveal({ handle: "h-only", preimage: "0x33" });
  expect(seen[3]?.body).toEqual({ handle: "h-only", commit: "0x11" });
  expect(seen[4]?.body).toEqual({ handle: "h-only", step: 1, signature: "0x22" });
  expect(seen[5]?.body).toEqual({ handle: "h-only", preimage: "0x33" });
  await expect(api.crossChainCommit({ handle: "", commit: "0x11" })).rejects.toMatchObject({
    code: "INVALID_ARGUMENT",
  });
  await expect(api.crossChainSign({ handle: " ", step: 1, signature: "0x22" })).rejects.toMatchObject({
    code: "INVALID_ARGUMENT",
  });
  await expect(api.crossChainReveal({ handle: "", preimage: "0x33" })).rejects.toMatchObject({
    code: "INVALID_ARGUMENT",
  });

  // 4. XOutcomeCertPayload preserves operator_outcome_signature + operator_match_live_signature
  const cert = await api.crossChainOutcomeCosign({
    handle: "h-only",
    live_signature: "0x11",
    outcome_signature: "0x22",
  });
  expect(cert.operator_outcome_signature).toBe("0xaa");
  expect(cert.operator_match_live_signature).toBe("0xbb");
});

