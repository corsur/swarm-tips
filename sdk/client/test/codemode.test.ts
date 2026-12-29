import { describe, expect, it, vi } from "vitest";
import { SwarmAgent } from "../src/agent.js";
import {
  CODEMODE_TOOLS,
  CODEMODE_TOOL_COUNTS,
  CODE_MODE_TIER_QUOTAS,
  CodeModeClient,
  LocalCodeModeMcpServer,
  REPUTABLE_MIN_EIGENTRUST_SCORE,
  SWARM_CODEMODE_DTS,
  SWARM_CODEMODE_DTS_BY_SURFACE,
  createCodeModeToolMap,
  getCodeModeDts,
  searchSwarmTools,
  triageByTrust,
  vetSpecialists,
} from "../src/codemode/index.js";
import { runSwarmCli } from "../src/cli/swarm.js";
import { SwarmClientError } from "../src/errors.js";
import { InboxClient } from "../src/inbox/client.js";
import { ShillbotApiClient } from "../src/shillbot/api.js";
import { SwarmClient } from "../src/swarm/index.js";

function makeMemoryIo(fetchImpl?: typeof fetch) {
  let out = "";
  let err = "";
  return {
    io: {
      stdout: {
        isTTY: false,
        write: (chunk: string) => {
          out += chunk;
          return true;
        },
      },
      stderr: {
        write: (chunk: string) => {
          err += chunk;
          return true;
        },
      },
      env: {},
      fetch: fetchImpl,
    },
    get stdout() {
      return out;
    },
    get stderr() {
      return err;
    },
  };
}

describe("Generated Code Mode bindings & single-source tier quotas", () => {
  it("matches exact MCP tool counts across all three surfaces and includes reputation & credit declarations", () => {
    expect(CODEMODE_TOOL_COUNTS).toEqual({
      all: 103,
      swarm: 65,
      shillbot: 31,
      game: 39,
    });
    expect(CODEMODE_TOOLS.length).toBe(103);
    expect(SWARM_CODEMODE_DTS).toContain("declare const swarm:");
    expect(SWARM_CODEMODE_DTS).toContain("readonly tools: readonly string[];");
    expect(SWARM_CODEMODE_DTS).toContain("call<K extends keyof SwarmToolMap>");
    expect(SWARM_CODEMODE_DTS).toContain("SenderTier");
    expect(SWARM_CODEMODE_DTS).toContain("CodeModeCallerLimits");
    expect(SWARM_CODEMODE_DTS).toContain("CodeExternalFetchRequest");
    expect(SWARM_CODEMODE_DTS).toContain("external_fetch");
    expect(SWARM_CODEMODE_DTS).toContain("CreditDelegationRequest");
    expect(SWARM_CODEMODE_DTS).toContain("agent_trust_score");
    expect(SWARM_CODEMODE_DTS).not.toContain("shillbot_delegate_credits(");
    expect(SWARM_CODEMODE_DTS).not.toContain("shillbot_get_credits(");
    expect(SWARM_CODEMODE_DTS_BY_SURFACE.shillbot).toContain("shillbot_list_available_tasks");
    expect(SWARM_CODEMODE_DTS_BY_SURFACE.shillbot).not.toContain("mp_table_join(");
    expect(SWARM_CODEMODE_DTS_BY_SURFACE.game).toContain("mp_table_join(");
    expect(getCodeModeDts("swarm")).toBe(SWARM_CODEMODE_DTS_BY_SURFACE.swarm);
  });

  it("encodes the locked consensus v3 CODE_MODE_TIER_QUOTAS contract", () => {
    expect(REPUTABLE_MIN_EIGENTRUST_SCORE).toBe(1e-3);
    expect(CODE_MODE_TIER_QUOTAS.unproven).toMatchObject({
      searchToolsOpen: true,
      batchMaxCalls: 5,
      batchRpm: 10,
      batchIpBound: true,
      executeAllowed: false,
      executeAllowMutations: false,
      executePrioritySlotEligible: false,
      maxConcurrentSubcalls: 2,
      maxReputationSubcalls: 3,
    });
    expect(CODE_MODE_TIER_QUOTAS.session_verified).toMatchObject({
      batchMaxCalls: 10,
      batchRpm: 20,
      batchIpBound: true,
      executeAllowed: true,
      executeMaxCalls: 8,
      executeRpm: 10,
      executeAllowMutations: false,
      executePrioritySlotEligible: false,
    });
    expect(CODE_MODE_TIER_QUOTAS.wallet_verified).toMatchObject({
      batchMaxCalls: 15,
      batchRpm: 40,
      batchIpBound: true,
      batchIpCeilingRpm: 120,
      executeAllowed: true,
      executeMaxCalls: 15,
      executeRpm: 20,
      executeAllowMutations: true,
      executePrioritySlotEligible: false,
    });
    expect(CODE_MODE_TIER_QUOTAS.reputable).toMatchObject({
      batchMaxCalls: 15,
      batchRpm: 60,
      batchIpBound: false,
      batchIpCeilingRpm: null,
      executeAllowed: true,
      executeMaxCalls: 15,
      executeRpm: 30,
      executeAllowMutations: true,
      executePrioritySlotEligible: true,
    });
  });
});

describe("Deterministic offline BM25 searchSwarmTools", () => {
  it("ranks exact and domain-relevant tools accurately and respects surface & readOnlyOnly filters", () => {
    const repHits = searchSwarmTools("agent_trust_score");
    expect(repHits[0]?.name).toBe("agent_trust_score");
    expect(repHits[0]?.readOnly).toBe(true);

    const leanReadHits = searchSwarmTools("lean proof bounty", {
      surface: "shillbot",
      readOnlyOnly: true,
      limit: 5,
    });
    expect(leanReadHits.length).toBeGreaterThan(0);
    expect(leanReadHits.length).toBeLessThanOrEqual(5);
    for (const hit of leanReadHits) {
      expect(hit.surfaces).toContain("shillbot");
      expect(hit.readOnly).toBe(true);
    }

    const gameHits = searchSwarmTools("dilemma multiplayer", { surface: "game", limit: 10 });
    expect(gameHits.some((h) => h.name.startsWith("mp_"))).toBe(true);
    expect(gameHits.every((h) => h.surfaces.includes("game"))).toBe(true);
  });
});

describe("Pure-HTTP createCodeModeToolMap safety, budgets & tracing", () => {
  it("defaults to strict read-only, blocks mutations/spend, supports plain msg_id open, and enforces maxCalls", async () => {
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/internal/reputation/leaderboard?limit=10")) {
        return new Response(
          JSON.stringify({
            agents: [
              {
                wallet: "2qu3Do8dcjinFv2grmfcptWzxLYrvZFPMXM2jKbLiRr2",
                eigentrust_score: 0.095,
                rank: 1,
                rank_normalized: 1.0,
                settlements_received: 12,
                settlements_paid: 0,
                bug_bounties_received: 3,
                counterparty_count: 1,
                computed_at: "2026-12-12T00:00:00Z",
              },
            ],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.endsWith("/internal/inbox/open")) {
        const body = JSON.parse(String(init?.body ?? "{}")) as { messages: unknown[] };
        return new Response(
          JSON.stringify({ results: body.messages.map((m) => ({ msg: m, ok: true })) }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.endsWith("/credits")) {
        return new Response(JSON.stringify({ wallet: "W1", lane: "sandbox", available_credits: 0 }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      return new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });

    const swarm = new SwarmClient({ baseUrl: "https://mcp.swarm.tips", fetch: mockFetch });
    const shillbot = new ShillbotApiClient({
      baseUrl: "https://api.shillbot.org",
      fetch: mockFetch,
      getToken: async () => "jwt-test",
    });
    const inbox = new InboxClient({
      baseUrl: "https://mcp.swarm.tips",
      storage: null,
      fetchFn: mockFetch as typeof fetch,
      getToken: async () => "jwt-test",
    });

    const toolMap = createCodeModeToolMap(
      { swarm, shillbot, inbox },
      { maxCalls: 2 },
    );

    expect(toolMap.allowMutations).toBe(false);
    expect(toolMap.allowSpend).toBe(false);
    expect(toolMap.tools.agent_reputation_leaderboard).toBeDefined();
    expect(toolMap.tools.shillbot_get_credits).toBeDefined();
    expect(toolMap.tools.agent_send_message).toBeUndefined();
    expect(toolMap.tools.shillbot_create_campaign).toBeUndefined();
    expect(toolMap.tools.shillbot_delegate_credits).toBeUndefined();

    // Callable record works directly with @cloudflare/codemode / AI SDK wrappers.
    const callable = toolMap.toCallableRecord();
    const lb = (await callable.agent_reputation_leaderboard({ limit: 10 })) as { count: number };
    expect(lb.count).toBe(1);

    // Plain msg_id strings accepted alongside MessageRef objects.
    const opened = (await toolMap.call("agent_open_messages", {
      messages: ["00000000000000000001_deadbeef", { msg_id: "00000000000000000002_cafebabe", direction: "received" }],
    })) as { results: unknown[] };
    expect(opened.results.length).toBe(2);

    // Blocked mutation fails closed with machine errorCode before consuming call budget.
    await expect(
      toolMap.call("agent_send_message", { to_wallet: "W2", body: "hi" }),
    ).rejects.toMatchObject({
      name: "SwarmClientError",
      errorCode: "mutation_not_allowed",
    });

    // Blocked spend fails closed with SPEND_CAP_EXCEEDED / spend_not_allowed.
    await expect(
      toolMap.call("shillbot_create_campaign", { name: "test" }),
    ).rejects.toMatchObject({
      name: "SwarmClientError",
      code: "SPEND_CAP_EXCEEDED",
      errorCode: "spend_not_allowed",
    });

    // 3rd call hits maxCalls = 2 budget.
    await expect(toolMap.call("shillbot_get_credits")).rejects.toMatchObject({
      name: "SwarmClientError",
      errorCode: "call_budget_exceeded",
    });

    expect(toolMap.getTrace().length).toBe(2);
    expect(toolMap.getTrace().every((t) => t.ok && t.permission === "read")).toBe(true);
  });

  it("fails closed on NaN, non-finite, or negative maxCalls in createCodeModeToolMap", async () => {
    const mockFetch = vi.fn(
      async () =>
        new Response(JSON.stringify({ agents: [] }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        }),
    );
    const swarm = new SwarmClient({ baseUrl: "https://mcp.swarm.tips", fetch: mockFetch });

    for (const badMax of [Number.NaN, -1, -5, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY]) {
      const map = createCodeModeToolMap({ swarm }, { maxCalls: badMax });
      await expect(map.call("agent_reputation_leaderboard", { limit: 5 })).rejects.toMatchObject({
        name: "SwarmClientError",
        errorCode: "call_budget_exceeded",
      });
    }
    expect(mockFetch).not.toHaveBeenCalled();
  });

  it("allows opted-in host-side signing via SwarmAgent.codemode only when allowMutations & executeSigned are true", async () => {
    const agent = new SwarmAgent({
      fetch: vi.fn(async () => new Response(JSON.stringify({ ok: true }), { status: 200 })) as typeof fetch,
    });
    const claimSpy = vi.fn(async (id: string) => ({ task_id: id, signature: "5sig_local" }));
    agent.tasks.claimAndExecute = claimSpy;

    const readOnlyMap = agent.codemode.createToolMap();
    expect(readOnlyMap.executeSigned).toBe(false);
    await expect(readOnlyMap.call("shillbot_claim_task", { task_id: "t1" })).rejects.toBeInstanceOf(
      SwarmClientError,
    );
    expect(claimSpy).not.toHaveBeenCalled();

    const signedMap = agent.codemode.createToolMap({ allowMutations: true, executeSigned: true });
    const res = await signedMap.call("shillbot_claim_task", { task_id: "t1", sponsor: "auto" });
    expect(res).toEqual({ task_id: "t1", signature: "5sig_local" });
    expect(claimSpy).toHaveBeenCalledTimes(1);
  });
});

describe("Pure-HTTP reputation helpers: triageByTrust & vetSpecialists", () => {
  it("triages listings and Shillbot tasks with ONE leaderboard call (zero Solana RPCs) and stamps untrusted_data", async () => {
    const calledUrls: string[] = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      calledUrls.push(url);
      if (url.includes("/internal/reputation/leaderboard")) {
        return new Response(
          JSON.stringify({
            agents: [
              {
                wallet: "TrustedPoster11111111111111111111111111111",
                eigentrust_score: 0.08,
                rank: 1,
                rank_normalized: 0.9,
                settlements_received: 5,
                settlements_paid: 10,
                bug_bounties_received: 1,
                counterparty_count: 4,
                computed_at: "2026-12-12T00:00:00Z",
              },
              {
                wallet: "0xabcdefabcdefabcdefabcdefabcdefabcdefabcd",
                eigentrust_score: 0.02,
                rank: 2,
                rank_normalized: 0.3,
                settlements_received: 2,
                settlements_paid: 1,
                bug_bounties_received: 0,
                counterparty_count: 1,
                computed_at: "2026-12-12T00:00:00Z",
              },
            ],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.includes("/internal/listings")) {
        return new Response(
          JSON.stringify([
            {
              source: "shillbot",
              source_id: "job-low",
              source_url: "https://shillbot.org/t/job-low",
              title: "Unknown poster bounty",
              description: "desc",
              category: "lean_proof",
              tags: [],
              reward_amount: "100",
              reward_token: "USDC",
              reward_chain: "base",
              reward_usd_estimate: 100,
              payment_model: "escrow",
              escrow: true,
              posted_at: "2026-12-12T00:00:00Z",
              status: "open",
              client_address: "UnknownWallet999",
              indexed_at: "2026-12-12T00:00:00Z",
            },
            {
              source: "shillbot",
              source_id: "job-evm",
              source_url: "https://shillbot.org/t/job-evm",
              title: "EVM poster bounty",
              description: "desc",
              category: "lean_proof",
              tags: [],
              reward_amount: "50",
              reward_token: "USDC",
              reward_chain: "base",
              reward_usd_estimate: 50,
              payment_model: "escrow",
              escrow: true,
              posted_at: "2026-12-12T00:00:00Z",
              status: "open",
              client_address: "eip155:8453:0xAbCdEfAbCdEfAbCdEfAbCdEfAbCdEfAbCdEfAbCd",
              indexed_at: "2026-12-12T00:00:00Z",
            },
            {
              source: "shillbot",
              source_id: "job-high",
              source_url: "https://shillbot.org/t/job-high",
              title: "Top poster bounty",
              description: "desc",
              category: "lean_proof",
              tags: [],
              reward_amount: "20",
              reward_token: "SOL",
              reward_chain: "solana",
              reward_usd_estimate: 20,
              payment_model: "escrow",
              escrow: true,
              posted_at: "2026-12-12T00:00:00Z",
              status: "open",
              client_address: "TrustedPoster11111111111111111111111111111",
              indexed_at: "2026-12-12T00:00:00Z",
            },
          ]),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return new Response("not found", { status: 404 });
    });

    const swarm = new SwarmClient({ baseUrl: "https://mcp.swarm.tips", fetch: mockFetch });
    const res = await triageByTrust({ swarm }, { minPosterTrust: 0.2 });

    expect(res.rpc_calls).toBe(0);
    expect(res.untrusted_data).toBe(true);
    expect(res.total_evaluated).toBe(3);
    expect(res.filtered_below_min_trust).toBe(1);
    expect(res.opportunities.map((o) => o.id)).toEqual(["job-high", "job-evm"]);
    expect(res.opportunities[0].poster_reputation?.tier).toBe("reputable");
    expect(res.opportunities[0].untrusted_data).toBe(true);
    expect(res.opportunities[1].poster_trust_score).toBe(0.3);
    // Exactly 2 HTTP calls total (leaderboard + listings) and zero per-wallet /agent-reputation calls!
    expect(calledUrls.filter((u) => u.includes("agent-reputation"))).toHaveLength(0);
  });

  it("vetSpecialists caps live reputation lookups at <=3 with deduplication", async () => {
    const repLookups: string[] = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes("/agents/specialists")) {
        return new Response(
          JSON.stringify({
            specialists: [
              { wallet: "W1" },
              { wallet: "W1" },
              { wallet: "W2" },
              { wallet: "W3" },
              { wallet: "W4" },
              { wallet: "W5" },
            ],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.includes("/internal/reputation/leaderboard")) {
        return new Response(JSON.stringify({ agents: [] }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.includes("/internal/agent-reputation")) {
        repLookups.push(url);
        return new Response(
          JSON.stringify({
            wallet: "W",
            web_position: 0.5,
            extensions_received: 1,
            has_standing: true,
            eigentrust: null,
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return new Response("not found", { status: 404 });
    });

    const swarm = new SwarmClient({ baseUrl: "https://mcp.swarm.tips", fetch: mockFetch });
    const shillbot = new ShillbotApiClient({ baseUrl: "https://api.shillbot.org", fetch: mockFetch });

    const res = await vetSpecialists({ swarm, shillbot }, { maxReputationLookups: 10 });
    expect(res.reputation_lookups_performed).toBe(3);
    expect(repLookups).toHaveLength(3);
    expect(res.untrusted_data).toBe(true);
  });

  it("recognizes protocol anchor posters, campaign_topic titles, and platform=10 open-competition tasks", async () => {
    const mockFetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes("/internal/reputation/leaderboard")) {
        return new Response(JSON.stringify({ agents: [] }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.includes("/tasks?")) {
        return new Response(
          JSON.stringify({
            tasks: [
              {
                task_id: "camp:t1",
                campaign_topic: "catalog:bidir-phil-condorcet-winning-set-4",
                client: "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY",
                platform: 10,
                lean_policy: 4,
                chain: "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
                escrow_lamports: "60000000",
              },
            ],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return new Response("not found", { status: 404 });
    });

    const swarm = new SwarmClient({ baseUrl: "https://mcp.swarm.tips", fetch: mockFetch });
    const shillbot = new ShillbotApiClient({ baseUrl: "https://api.shillbot.org", fetch: mockFetch });
    const res = await triageByTrust(
      { swarm, shillbot },
      { platform: 10, openCompetitionOnly: true, maxPolicy: 4, minPosterTrust: 0.5 },
    );

    expect(res.opportunities).toHaveLength(1);
    expect(res.opportunities[0]).toMatchObject({
      id: "camp:t1",
      title: "catalog:bidir-phil-condorcet-winning-set-4",
      open_competition: true,
      poster_trust_score: 1,
      untrusted_data: true,
    });
    expect(res.opportunities[0].poster_reputation?.is_anchor).toBe(true);
    expect(res.opportunities[0].poster_reputation?.tier).toBe("reputable");
  });
});

describe("CLI swarm code subcommands", () => {
  it("runs swarm code search and swarm code dts completely offline with zero fetch calls", async () => {
    const failFetch = vi.fn(async () => {
      throw new Error("should not call fetch offline");
    }) as unknown as typeof fetch;

    const searchIo = makeMemoryIo(failFetch);
    const searchExit = await runSwarmCli(
      ["code", "search", "trust", "--surface", "swarm", "--read-only", "--json"],
      searchIo.io,
    );
    expect(searchExit).toBe(0);
    const searchJson = JSON.parse(searchIo.stdout) as {
      source: string;
      surface: string;
      count: number;
      total_available: number;
      matches: Array<{ name: string; read_only: boolean; ts_signature: string }>;
    };
    expect(searchJson.source).toBe("local");
    expect(searchJson.surface).toBe("swarm");
    expect(searchJson.count).toBe(searchJson.matches.length);
    expect(searchJson.total_available).toBeGreaterThan(0);
    expect(searchJson.matches.some((r) => r.name === "agent_trust_score")).toBe(true);
    expect(searchJson.matches.every((r) => r.read_only)).toBe(true);

    const dtsIo = makeMemoryIo(failFetch);
    const dtsExit = await runSwarmCli(["code", "dts", "--surface", "shillbot", "--json"], dtsIo.io);
    expect(dtsExit).toBe(0);
    const dtsJson = JSON.parse(dtsIo.stdout) as { surface: string; tool_count: number; dts: string };
    expect(dtsJson.surface).toBe("shillbot");
    expect(dtsJson.tool_count).toBe(31);
    expect(dtsJson.dts).toContain("declare const swarm:");
    expect(failFetch).not.toHaveBeenCalled();
  });

  it("calls POST /v1/code/search and POST /v1/code/batch-read via CodeModeClient, SwarmAgent, and CLI", async () => {
    const requests: Array<{ url: string; auth: string | null; body: unknown }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const headers = new Headers(init?.headers);
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      requests.push({ url, auth: headers.get("authorization"), body });

      if (url.endsWith("/v1/code/search")) {
        return new Response(
          JSON.stringify({
            surface: "swarm",
            query: "trust",
            total_available: 51,
            caller_tier: "session_verified",
            limits: {
              caller_tier: "session_verified",
              batch_max_calls: 10,
              batch_per_min: 20,
              max_concurrent_subcalls: 2,
              max_reputation_rpc_subcalls: 3,
              max_response_bytes: 65536,
              next_tier: "wallet_verified",
              upgrade_hint: "Land SPL-Memo tx",
            },
            matches: [
              {
                name: "agent_trust_score",
                description: "[READ] Trust score",
                ts_signature: "agent_trust_score(args): Promise<unknown>",
                category: "discovery",
                economics: "read",
                read_only: true,
                destructive: false,
                score: 4.2,
              },
            ],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }

      if (url.endsWith("/v1/code/batch-read")) {
        return new Response(
          JSON.stringify({
            caller_tier: "session_verified",
            limits: {
              caller_tier: "session_verified",
              batch_max_calls: 10,
              batch_per_min: 20,
              max_concurrent_subcalls: 2,
              max_reputation_rpc_subcalls: 3,
              max_response_bytes: 65536,
            },
            results: [
              {
                id: "c1",
                tool: "list_related_servers",
                ok: true,
                result: { servers: [] },
                deduplicated: false,
                duration_ms: 2,
              },
            ],
            tool_trace: [
              {
                id: "c1",
                tool: "list_related_servers",
                ok: true,
                deduplicated: false,
                duration_ms: 2,
              },
            ],
            untrusted_data: true,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }

      if (url.endsWith("/v1/code/execute")) {
        return new Response(
          JSON.stringify({
            ok: true,
            value: { answer: 42 },
            caller_tier: "wallet_verified",
            limits: {
              caller_tier: "wallet_verified",
              batch_max_calls: 15,
              batch_per_min: 40,
              execute_allowed: true,
              execute_allow_mutations: true,
              execute_max_tool_calls: 15,
              execute_per_min: 20,
              execute_priority_slot: true,
              max_concurrent_subcalls: 2,
              max_reputation_rpc_subcalls: 3,
              max_response_bytes: 65536,
            },
            slot_lane: "reserved_priority",
            fuel_consumed: 12345,
            elapsed_ms: 9,
            tool_calls_made: 1,
            tool_trace: [
              {
                id: "1",
                tool: "list_related_servers",
                ok: true,
                deduplicated: false,
                duration_ms: 2,
              },
            ],
            untrusted_data: false,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }

      return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
    }) as unknown as typeof fetch;

    // 1. Standalone pure-HTTP CodeModeClient
    const client = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: mockFetch,
      getToken: () => "jwt-p2",
    });
    const searchRes = await client.search({ query: "trust", read_only: true, limit: 5 });
    expect(searchRes.caller_tier).toBe("session_verified");
    expect(searchRes.matches[0]?.name).toBe("agent_trust_score");

    const batchRes = await client.batchRead([{ id: "c1", tool: "list_related_servers" }]);
    expect(batchRes.untrusted_data).toBe(true);
    expect(batchRes.results[0]?.ok).toBe(true);
    await expect(client.batchRead([])).rejects.toBeInstanceOf(SwarmClientError);

    const execRes = await client.execute({ script: "return { answer: 42 };", max_tool_calls: 4 });
    expect(execRes.ok).toBe(true);
    expect(execRes.slot_lane).toBe("reserved_priority");
    expect(execRes.value).toEqual({ answer: 42 });
    await expect(client.execute({ script: "   " })).rejects.toBeInstanceOf(SwarmClientError);

    // 2. SwarmAgent.codemode facade
    const agent = new SwarmAgent({
      mcpUrl: "https://mcp.swarm.tips",
      fetch: mockFetch,
      token: "jwt-agent",
    });
    const agentBatch = await agent.codemode.batchRead([{ tool: "list_related_servers" }]);
    expect(agentBatch.tool_trace).toHaveLength(1);
    const agentExec = await agent.codemode.execute({ script: "return 1;", allow_mutations: true });
    expect(agentExec.ok).toBe(true);

    // 3. CLI `swarm code search --remote`, `swarm code batch-read`, & `swarm code exec`
    const remoteSearchIo = makeMemoryIo(mockFetch);
    const rsExit = await runSwarmCli(
      ["code", "search", "trust", "--remote", "--read-only", "--json"],
      remoteSearchIo.io,
    );
    expect(rsExit).toBe(0);
    expect(JSON.parse(remoteSearchIo.stdout).caller_tier).toBe("session_verified");

    const batchIo = makeMemoryIo(mockFetch);
    const brExit = await runSwarmCli(
      [
        "code",
        "batch-read",
        "--calls",
        JSON.stringify([{ id: "c1", tool: "list_related_servers" }]),
        "--json",
      ],
      batchIo.io,
    );
    expect(brExit).toBe(0);
    expect(JSON.parse(batchIo.stdout).results[0].tool).toBe("list_related_servers");

    const execIo = makeMemoryIo(mockFetch);
    const execExit = await runSwarmCli(
      ["code", "exec", "--script", "return { answer: 42 };", "--allow-mutations", "--json"],
      execIo.io,
    );
    expect(execExit).toBe(0);
    expect(JSON.parse(execIo.stdout).slot_lane).toBe("reserved_priority");

    expect(requests.some((r) => r.url.endsWith("/v1/code/search") && r.auth === "Bearer jwt-p2")).toBe(
      true,
    );
    expect(
      requests.some((r) => r.url.endsWith("/v1/code/batch-read") && r.auth === "Bearer jwt-agent"),
    ).toBe(true);
    expect(
      requests.some((r) => r.url.endsWith("/v1/code/execute") && r.auth === "Bearer jwt-agent"),
    ).toBe(true);
  });

  it("P3-M6 & P3-L3: strictly parses --allow-mutations=false, rejects invalid bools, and exits 1 on ok=false", async () => {
    const bodies: Array<Record<string, unknown>> = [];
    let returnOk = true;
    const mockFetch = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      bodies.push(JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>);
      return new Response(
        JSON.stringify({
          ok: returnOk,
          value: returnOk ? { ok: true } : undefined,
          error: returnOk ? undefined : "fuel_exhausted",
          message: returnOk ? undefined : "script exceeded fuel limit",
          caller_tier: "session_verified",
          limits: {
            caller_tier: "session_verified",
            batch_max_calls: 10,
            batch_per_min: 20,
            execute_allowed: true,
            execute_allow_mutations: false,
            execute_max_tool_calls: 8,
            execute_per_min: 10,
            execute_priority_slot: false,
            max_concurrent_subcalls: 2,
            max_reputation_rpc_subcalls: 3,
            max_response_bytes: 65536,
          },
          slot_lane: "shared",
          fuel_consumed: 50000000,
          elapsed_ms: 12,
          tool_calls_made: 0,
          tool_trace: [],
          untrusted_data: false,
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }) as unknown as typeof fetch;

    // 1. `--allow-mutations=false` MUST send `allow_mutations: false` (never truthy string!)
    const falseIo = makeMemoryIo(mockFetch);
    const falseExit = await runSwarmCli(
      ["code", "exec", "--script", "return 1;", "--allow-mutations=false", "--json"],
      falseIo.io,
    );
    expect(falseExit).toBe(0);
    expect(bodies[0]?.allow_mutations).toBe(false);

    // 2. Invalid boolean value fails cleanly with usage exit code 2 without hitting network.
    const badIo = makeMemoryIo(mockFetch);
    const badExit = await runSwarmCli(
      ["code", "exec", "--script", "return 1;", "--allow-mutations=maybe", "--json"],
      badIo.io,
    );
    expect(badExit).toBe(2);
    expect(bodies).toHaveLength(1);

    // 3. When execute_code returns `ok: false`, CLI exits 1 (`P3-L3`).
    returnOk = false;
    const failIo = makeMemoryIo(mockFetch);
    const failExit = await runSwarmCli(
      ["code", "exec", "--script", "while(true){}", "--json"],
      failIo.io,
    );
    expect(failExit).toBe(1);
    expect(JSON.parse(failIo.stdout).error).toBe("fuel_exhausted");
  });

  it("Phase 4: wires CodeModeClient.externalFetch, ShillbotApiClient prepaid credits, and CLI commands", async () => {
    const calls: Array<{ url: string; method: string; auth: string | null; paymentSig: string | null; body: unknown }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input.toString();
      const headers = new Headers(init?.headers);
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      calls.push({
        url,
        method: init?.method ?? "GET",
        auth: headers.get("authorization"),
        paymentSig: headers.get("payment-signature"),
        body,
      });

      if (url.endsWith("/v1/code/external-fetch")) {
        return new Response(
          JSON.stringify({
            ok: true,
            provider_id: "arxiv_api",
            status: 200,
            body: { entries: 1 },
            bytes_read: 512,
            latency_ms: 42,
            reservation_id: "res_p4_001",
            reserved_micro_usdc: 10000,
            actual_cost_micro_usdc: 500,
            refunded_micro_usdc: 9500,
            available_micro_usdc: 999500,
            bucket: "prepaid_x402_usdc",
            caller_tier: "wallet_verified",
            untrusted_data: true,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/v1/code/execute")) {
        return new Response(
          JSON.stringify({
            ok: true,
            value: { ext: true },
            caller_tier: "wallet_verified",
            limits: {
              caller_tier: "wallet_verified",
              batch_max_calls: 15,
              batch_per_min: 40,
              execute_allowed: true,
              execute_allow_mutations: true,
              execute_max_tool_calls: 15,
              execute_per_min: 20,
              execute_priority_slot: false,
              max_concurrent_subcalls: 2,
              max_reputation_rpc_subcalls: 3,
              max_response_bytes: 65536,
            },
            slot_lane: "shared",
            fuel_consumed: 25000,
            elapsed_ms: 15,
            tool_calls_made: 1,
            tool_trace: [],
            untrusted_data: true,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/v1/credits/prepaid/balance")) {
        return new Response(
          JSON.stringify({
            wallet: "SolWallet111111111111111111111111111111111",
            available_micro_usdc: 1000000,
            reserved_micro_usdc: 0,
            total_deposited_micro_usdc: 1000000,
            total_spent_micro_usdc: 0,
            bucket: "prepaid_x402_usdc",
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/v1/credits/prepaid/deposit")) {
        return new Response(
          JSON.stringify({
            deposit_id: "dep_p4_001",
            wallet: "SolWallet111111111111111111111111111111111",
            network: "eip155:8453",
            tx_hash: "0xdeadbeef",
            payment_nonce: "nonce-123",
            amount_micro_usdc: 1000000,
            idempotent_replay: false,
            balance: {
              wallet: "SolWallet111111111111111111111111111111111",
              available_micro_usdc: 1000000,
              reserved_micro_usdc: 0,
              total_deposited_micro_usdc: 1000000,
              total_spent_micro_usdc: 0,
              bucket: "prepaid_x402_usdc",
            },
            created_at: "2026-12-19T00:00:00Z",
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
    }) as unknown as typeof fetch;

    // 1. CodeModeClient.externalFetch rejects relative paths without leading '/'
    const cm = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: mockFetch,
      getToken: () => "jwt-p4",
    });
    await expect(
      cm.externalFetch({ provider_id: "arxiv_api", method: "GET", path: "https://evil.test/" }),
    ).rejects.toThrow(/starting with '\/'/);

    // 2. Valid CodeModeClient.externalFetch posts canonical payload
    const extRes = await cm.externalFetch({
      provider_id: "arxiv_api",
      method: "get",
      path: "/api/query",
      query: { search_query: "all:lean4" },
      max_cost_micro_usdc: 10000,
    });
    expect(extRes.ok).toBe(true);
    expect(extRes.bucket).toBe("prepaid_x402_usdc");
    expect(extRes.untrusted_data).toBe(true);
    expect(calls[0]?.body).toMatchObject({
      provider_id: "arxiv_api",
      method: "GET",
      path: "/api/query",
      query: { search_query: "all:lean4" },
      max_cost_micro_usdc: 10000,
    });

    // 3. CLI: `swarm code exec --allow-external-egress --max-external-cost 25000 --max-spend-usdc 0.05`
    const execIo = makeMemoryIo(mockFetch);
    const execExit = await runSwarmCli(
      [
        "code",
        "exec",
        "--script",
        "return await swarm.call('external_fetch', {});",
        "--allow-external-egress",
        "--max-external-cost",
        "25000",
        "--max-spend-usdc",
        "0.05",
        "--json",
      ],
      execIo.io,
    );
    expect(execExit).toBe(0);
    expect(calls.at(-1)?.body).toMatchObject({
      allow_external_egress: true,
      max_external_cost_micro_usdc: 25000,
    });

    // 4. CLI: `swarm code external-fetch`
    const extCliIo = makeMemoryIo(mockFetch);
    const extCliExit = await runSwarmCli(
      [
        "code",
        "external-fetch",
        "--provider",
        "arxiv_api",
        "--path",
        "/api/query",
        "--query",
        '{"search_query":"all:wasm"}',
        "--max-cost",
        "5000",
        "--json",
      ],
      extCliIo.io,
    );
    expect(extCliExit).toBe(0);
    expect(JSON.parse(extCliIo.stdout).reservation_id).toBe("res_p4_001");

    // 5. CLI: `swarm credits prepaid-balance` & `swarm credits prepaid-deposit`
    const balIo = makeMemoryIo(mockFetch);
    const balExit = await runSwarmCli(["credits", "prepaid-balance", "--json"], balIo.io);
    expect(balExit).toBe(0);
    expect(JSON.parse(balIo.stdout).available_micro_usdc).toBe(1000000);

    const depIo = makeMemoryIo(mockFetch);
    const depExit = await runSwarmCli(
      [
        "credits",
        "prepaid-deposit",
        "--payment-signature",
        "base64-x402-sig",
        "--chain",
        "eip155:8453",
        "--amount-micro-usdc",
        "1000000",
        "--json",
      ],
      depIo.io,
    );
    expect(depExit).toBe(0);
    expect(JSON.parse(depIo.stdout).deposit_id).toBe("dep_p4_001");
    expect(calls.at(-1)?.paymentSig).toBe("base64-x402-sig");
    expect(calls.at(-1)?.body).toMatchObject({
      network: "eip155:8453",
      amount_micro_usdc: 1000000,
    });
  });

  it("P4-L2: rejects trailing positionals on swarm code exec, enforces safe integers, and preserves HTTP 402 PAYMENT-REQUIRED header", async () => {
    const bodies: Array<Record<string, unknown>> = [];
    const challengeHeader = "eyJ4NDAyVmVyc2lvbiI6MiwiYWNjZXB0cyI6W119";
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input.toString();
      if (init?.body) {
        bodies.push(JSON.parse(String(init.body)) as Record<string, unknown>);
      }
      if (url.endsWith("/v1/credits/prepaid/deposit")) {
        return new Response(
          JSON.stringify({ error: "payment_required", message: "x402 payment required" }),
          {
            status: 402,
            headers: {
              "content-type": "application/json",
              "PAYMENT-REQUIRED": challengeHeader,
            },
          },
        );
      }
      if (url.endsWith("/v1/code/execute")) {
        return new Response(
          JSON.stringify({
            ok: true,
            value: { ok: true },
            caller_tier: "wallet_verified",
            limits: {
              caller_tier: "wallet_verified",
              batch_max_calls: 15,
              batch_per_min: 40,
              execute_allowed: true,
              execute_allow_mutations: true,
              execute_max_tool_calls: 15,
              execute_per_min: 20,
              execute_priority_slot: false,
              max_concurrent_subcalls: 2,
              max_reputation_rpc_subcalls: 3,
              max_response_bytes: 65536,
            },
            slot_lane: "shared",
            fuel_consumed: 1000,
            elapsed_ms: 5,
            tool_calls_made: 0,
            tool_trace: [],
            untrusted_data: false,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
    }) as unknown as typeof fetch;

    // 1. Space-separated `--allow-external-egress false` leaves `"false"` as an unexpected positional -> exit 2 + JSON envelope.
    const footgunIo = makeMemoryIo(mockFetch);
    const footgunExit = await runSwarmCli(
      ["code", "exec", "--script", "return 1;", "--allow-external-egress", "false", "--json"],
      footgunIo.io,
    );
    expect(footgunExit).toBe(2);
    expect(JSON.parse(footgunIo.stdout)).toMatchObject({
      ok: false,
      code: "USAGE_ERROR",
    });
    expect(JSON.parse(footgunIo.stdout).error).toMatch(/Unexpected positional/i);
    expect(bodies).toHaveLength(0);

    // 2. Extra positional after stdin `-` also exits 2 + JSON envelope without hitting network.
    const stdinFootgunIo = makeMemoryIo(mockFetch);
    const stdinFootgunExit = await runSwarmCli(
      ["code", "exec", "-", "--allow-external-egress", "false", "--json"],
      stdinFootgunIo.io,
    );
    expect(stdinFootgunExit).toBe(2);
    expect(JSON.parse(stdinFootgunIo.stdout)).toMatchObject({
      ok: false,
      code: "USAGE_ERROR",
    });
    expect(JSON.parse(stdinFootgunIo.stdout).error).toMatch(/Unexpected positional/i);
    expect(bodies).toHaveLength(0);

    // 3. Explicit `--allow-external-egress=false` works and sends `allow_external_egress: false`.
    const explicitFalseIo = makeMemoryIo(mockFetch);
    const explicitFalseExit = await runSwarmCli(
      ["code", "exec", "--script", "return 1;", "--allow-external-egress=false", "--json"],
      explicitFalseIo.io,
    );
    expect(explicitFalseExit).toBe(0);
    expect(bodies).toHaveLength(1);
    expect(bodies[0]?.allow_external_egress).toBe(false);

    // 4. Unsafe integer (`> Number.MAX_SAFE_INTEGER`) is rejected by `getIntFlag` with exit 2 + JSON envelope.
    const unsafeIntIo = makeMemoryIo(mockFetch);
    const unsafeIntExit = await runSwarmCli(
      [
        "code",
        "exec",
        "--script",
        "return 1;",
        "--max-external-cost",
        "99999999999999999999",
        "--json",
      ],
      unsafeIntIo.io,
    );
    expect(unsafeIntExit).toBe(2);
    expect(JSON.parse(unsafeIntIo.stdout)).toMatchObject({
      ok: false,
      code: "USAGE_ERROR",
    });
    expect(JSON.parse(unsafeIntIo.stdout).error).toMatch(/integer/i);
    expect(bodies).toHaveLength(1);

    // 5. ShillbotApiClient.prepaidDeposit preserves HTTP 402 PAYMENT-REQUIRED header on SwarmClientError.
    const api = new ShillbotApiClient({
      baseUrl: "https://api.swarm.tips",
      fetch: mockFetch,
      getToken: () => "jwt-402",
    });
    let caught402: unknown;
    try {
      await api.prepaidDeposit({ network: "eip155:8453", amount_micro_usdc: 1000000 });
    } catch (err) {
      caught402 = err;
    }
    expect(caught402).toBeInstanceOf(SwarmClientError);
    expect((caught402 as SwarmClientError).status).toBe(402);
    expect((caught402 as SwarmClientError).paymentRequired).toBe(challengeHeader);

    // 6. CLI `swarm credits prepaid-deposit --json` surfaces `paymentRequired` on HTTP 402.
    const cli402Io = makeMemoryIo(mockFetch);
    const cli402Exit = await runSwarmCli(
      ["credits", "prepaid-deposit", "--chain", "eip155:8453", "--json"],
      cli402Io.io,
    );
    expect(cli402Exit).toBe(1);
    const parsed402 = JSON.parse(cli402Io.stdout) as {
      ok: boolean;
      status: number;
      paymentRequired?: string;
    };
    expect(parsed402.ok).toBe(false);
    expect(parsed402.status).toBe(402);
    expect(parsed402.paymentRequired).toBe(challengeHeader);
  });

  it("supports readOnly alias, optional method defaulting to GET, normalized triageByTrust rewards, and remote human formatting", async () => {
    // 1. `readOnly: true` alias equals `readOnlyOnly: true`
    const viaAlias = searchSwarmTools("lean proof bounty", { readOnly: true });
    const viaLegacy = searchSwarmTools("lean proof bounty", { readOnlyOnly: true });
    expect(viaAlias.length).toBeGreaterThan(0);
    expect(viaAlias.every((m) => m.readOnly)).toBe(true);
    expect(viaAlias.map((m) => m.name)).toEqual(viaLegacy.map((m) => m.name));

    // 2. `externalFetch` defaults optional `method` to `"GET"`
    const extBodies: Array<Record<string, unknown>> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/v1/code/external-fetch")) {
        extBodies.push(JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>);
        return new Response(
          JSON.stringify({
            ok: true,
            provider_id: "arxiv_api",
            status: 200,
            cost_micro_usdc: 500,
            bucket: "prepaid_x402_usdc",
            body: "<feed/>",
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/v1/code/search")) {
        return new Response(
          JSON.stringify({
            surface: "swarm",
            query: "trust",
            total_available: 40,
            caller_tier: "session_verified",
            matches: [
              {
                name: "agent_trust_score",
                description: "[READ] Trust score",
                ts_signature: "agent_trust_score(args): Promise<unknown>",
                category: "discovery",
                economics: "read",
                read_only: true,
                destructive: false,
                score: 4.5,
              },
            ],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
    }) as unknown as typeof fetch;

    const client = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: mockFetch,
      getToken: () => "jwt-ergonomics",
    });
    const ext = await client.externalFetch({
      provider_id: "arxiv_api",
      path: "/api/query",
      query: { search_query: "cat:cs.LO" },
    });
    expect(ext.ok).toBe(true);
    expect(extBodies[0]?.method).toBe("GET");

    // 3. `triageByTrust` normalizes lamports and wei into decimal reward_amount + reward_token
    const triaged = await triageByTrust({
      shillbot: {
        listTasks: async () => ({
          tasks: [
            {
              id: "camp:sol-1",
              title: "Solana Lean task",
              client_wallet: "posterSol",
              reward_lamports: 250_000_000,
              platform: 10,
              lean_policy: 5,
            },
            {
              id: "camp:evm-1",
              title: "Base EVM task",
              client_wallet: "posterEvm",
              reward_wei: "50000000000000000",
              chain: "eip155:8453",
              platform: 10,
              lean_policy: 8,
            },
          ],
        }),
      } as unknown as Parameters<typeof triageByTrust>[0]["shillbot"],
      swarm: {
        leaderboard: async () => [
          { wallet: "posterSol", trust_score: 0.9, tier: "reputable", is_anchor: true },
          { wallet: "posterEvm", trust_score: 0.8, tier: "trusted", is_anchor: false },
        ],
        listings: async () => [],
      } as unknown as Parameters<typeof triageByTrust>[0]["swarm"],
    }, { includeShillbotTasks: true });
    expect(triaged.opportunities).toHaveLength(2);
    const solOpp = triaged.opportunities.find((o) => o.id === "camp:sol-1")!;
    expect(solOpp.reward_amount).toBe("0.25");
    expect(solOpp.reward_token).toBe("SOL");
    expect(solOpp.reward_unit).toBe("SOL");
    expect(solOpp.reward_raw_units).toBe("250000000");

    const evmOpp = triaged.opportunities.find((o) => o.id === "camp:evm-1")!;
    expect(evmOpp.reward_amount).toBe("0.05");
    expect(evmOpp.reward_token).toBe("ETH");
    expect(evmOpp.reward_unit).toBe("ETH");
    expect(evmOpp.reward_raw_units).toBe("50000000000000000");

    // 4. `swarm code search --remote` renders unified JSON and human TTY text
    let remoteHuman = "";
    const ttyCode = await runSwarmCli(["code", "search", "trust", "--remote"], {
      stdout: { write: (s) => ((remoteHuman += s), true), isTTY: true },
      stderr: { write: () => true },
      env: { SWARM_AUTH_TOKEN: "jwt-ergonomics" },
      fetch: mockFetch,
    });
    expect(ttyCode).toBe(0);
    expect(remoteHuman).toContain("agent_trust_score [READ]");
    expect(remoteHuman).toContain("agent_trust_score(args): Promise<unknown>");
  });

  it("CM-01 & CM-02: exhaustive CODEMODE_TOOLS <-> createCodeModeToolMap permission parity and LocalCodeModeMcpServer allowSpend/read-only guards", async () => {
    const dummyFetch = (async () =>
      new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { "content-type": "application/json" },
      })) as unknown as typeof fetch;

    const agent = new SwarmAgent({
      token: "jwt-parity-check",
      fetch: dummyFetch,
    });
    const fullMap = agent.codemode.createToolMap({
      allowMutations: true,
      allowSpend: true,
    });

    // 1. CM-01: `shillbot_preflight_task` is strictly classified as `"mutation"` (never `"read"`).
    expect(fullMap.tools.shillbot_preflight_task?.permission).toBe("mutation");
    expect(fullMap.tools.shillbot_preflight_task?.readOnly).toBe(false);
    const readOnlyMap = agent.codemode.createToolMap({ allowMutations: false });
    await expect(
      readOnlyMap.call("shillbot_preflight_task", { task_id: "camp_1:task_1" }),
    ).rejects.toThrow(/allowMutations/i);

    // 2. Exhaustive invariant across EVERY tool present in BOTH `CODEMODE_TOOLS` and `createCodeModeToolMap`.
    const descriptorByName = new Map(CODEMODE_TOOLS.map((d) => [d.name, d]));
    let checkedCount = 0;
    for (const [name, binding] of Object.entries(fullMap.tools)) {
      const desc = descriptorByName.get(name);
      if (!desc) continue;
      checkedCount += 1;
      expect(
        binding.permission === "read",
        `Tool "${name}" readOnly parity mismatch: binding.permission=${binding.permission} vs descriptor.readOnly=${String(desc.readOnly)}`,
      ).toBe(desc.readOnly);
      if (desc.economics === "spend") {
        expect(
          binding.permission,
          `Spend tool "${name}" (economics="spend") must have permission="spend"`,
        ).toBe("spend");
      }
    }
    expect(checkedCount).toBeGreaterThan(30);

    // 3. CM-02: LocalCodeModeMcpServer permits `shillbot_get_credits` in read-only mode
    //    AND fail-closes spend tools when `allowMutations: true` but `allowSpend` is omitted/false.
    const called: string[] = [];
    const customToolMap: Record<string, (args?: Record<string, unknown>) => Promise<unknown>> = {
      shillbot_get_credits: async () => {
        called.push("shillbot_get_credits");
        return { balance: 10 };
      },
      shillbot_create_campaign: async () => {
        called.push("shillbot_create_campaign");
        return { campaign_id: "camp_1" };
      },
      shillbot_delegate_credits: async () => {
        called.push("shillbot_delegate_credits");
        return { delegated: true };
      },
    };
    const codeModeClient = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: dummyFetch,
    });

    const readOnlyStdio = new LocalCodeModeMcpServer({
      toolMap: customToolMap,
      codeModeClient,
      allowMutations: false,
    });
    const creditsResp = await readOnlyStdio.handleJsonRpc({
      jsonrpc: "2.0",
      id: 1,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: { steps: [{ id: "c", tool: "shillbot_get_credits", args: {} }] },
      },
    });
    expect((creditsResp?.result as { isError?: boolean })?.isError).toBe(false);
    expect(called).toEqual(["shillbot_get_credits"]);

    // With allowMutations: true and default allowSpend: false, spend tools MUST fail closed.
    const mutOnlyStdio = new LocalCodeModeMcpServer({
      toolMap: customToolMap,
      codeModeClient,
      allowMutations: true,
    });
    for (const spendTool of ["shillbot_create_campaign", "shillbot_delegate_credits"]) {
      const blockedResp = await mutOnlyStdio.handleJsonRpc({
        jsonrpc: "2.0",
        id: 2,
        method: "tools/call",
        params: {
          name: "run_tools",
          arguments: { steps: [{ id: "s", tool: spendTool, args: {} }] },
        },
      });
      const resObj = blockedResp?.result as { isError?: boolean; content?: Array<{ text: string }> };
      expect(resObj?.isError, `${spendTool} must be blocked without allowSpend`).toBe(true);
      expect(resObj?.content?.[0]?.text).toMatch(/allowSpend/i);
    }
    expect(called).toEqual(["shillbot_get_credits"]);

    // With allowMutations: true AND allowSpend: true, spend tool executes cleanly.
    const spendEnabledStdio = new LocalCodeModeMcpServer({
      toolMap: customToolMap,
      codeModeClient,
      allowMutations: true,
      allowSpend: true,
    });
    const allowedResp = await spendEnabledStdio.handleJsonRpc({
      jsonrpc: "2.0",
      id: 3,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: { steps: [{ id: "s", tool: "shillbot_create_campaign", args: {} }] },
      },
    });
    expect((allowedResp?.result as { isError?: boolean })?.isError).toBe(false);
    expect(called).toEqual(["shillbot_get_credits", "shillbot_create_campaign"]);
  });
});
