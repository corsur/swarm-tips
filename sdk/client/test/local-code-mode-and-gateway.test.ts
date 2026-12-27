import { describe, expect, it } from "vitest";
import { createSwarmAgent } from "../src/agent.js";
import {
  CodeModeClient,
  LOCAL_CODE_MODE_MCP_TOOLS,
  LocalCodeModeMcpServer,
  buildLocalCodeModePrintConfig,
  formatCodeModeReportLine,
  runTools,
  serveLocalCodeModeStdio,
} from "../src/codemode/index.js";
import { runSwarmCli } from "../src/cli/swarm.js";
import { fromEvmPrivateKey } from "../src/signer/evm.js";

const TEST_EVM_KEY =
  "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

function makeChallengeHeader(amountMicroUsdc: number): string {
  const challenge = {
    x402Version: 2,
    resource: { url: "https://mcp.swarm.tips/v1/code/mcp-call", mimeType: "application/json" },
    accepts: [
      {
        scheme: "exact",
        network: "eip155:8453",
        amount: String(amountMicroUsdc),
        asset: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
        payTo: "0x996200000000000000000000000000000000770d",
        maxTimeoutSeconds: 300,
        extra: { name: "USD Coin", version: "2" },
      },
    ],
  };
  return Buffer.from(JSON.stringify(challenge), "utf8").toString("base64");
}

describe("runTools declarative chaining, projections & fail-closed caps", () => {
  it("executes parallel + chained depends_on steps with $steps interpolation and pick/filter/limit", async () => {
    const order: string[] = [];
    const res = await runTools(
      {
        steps: [
          {
            id: "tasks",
            tool: "shillbot_list_available_tasks",
            filter: { open: true },
            limit: 1,
            pick: ["task_id", "title"],
          },
          {
            id: "details",
            tool: "shillbot_get_task_details",
            depends_on: ["tasks"],
            args: { task_id: "$steps.tasks.result[0].task_id" },
          },
          {
            id: "oracle",
            tool: "mcp_call",
            depends_on: ["details"],
            idempotency_key: "idem-oracle-1",
            max_cost_micro_usdc: 10_000,
            args: {
              vendor_id: "lean-oracle",
              tool_name: "suggest_tactic",
              arguments: {
                prompt: "Solve ${$steps.details.result.statement}",
              },
            },
          },
        ],
        max_total_micro_usdc: 20_000,
      },
      {
        allowMutations: false,
        hostMaxSpendMicroUsdc: 25_000,
        isReadOnly: (t) => t !== "shillbot_submit_work",
        invoke: async (tool, args, meta) => {
          order.push(tool);
          if (tool === "shillbot_list_available_tasks") {
            return {
              result: [
                { task_id: "c1:t1", title: "Closed", open: false, extra: "x" },
                { task_id: "c1:t2", title: "Open 1", open: true, extra: "y" },
                { task_id: "c1:t3", title: "Open 2", open: true, extra: "z" },
              ],
            };
          }
          if (tool === "shillbot_get_task_details") {
            expect(args.task_id).toBe("c1:t2");
            return { result: { statement: "1 + 1 = 2" } };
          }
          expect(tool).toBe("mcp_call");
          expect(meta.idempotency_key).toBe("idem-oracle-1");
          expect((args.arguments as Record<string, unknown>).prompt).toBe("Solve 1 + 1 = 2");
          return { result: { tactic: "norm_num" }, cost_micro_usdc: 10_000 };
        },
      },
    );

    expect(res.ok).toBe(true);
    expect(res.total_spent_micro_usdc).toBe(10_000);
    expect(res.fault_billed_micro_usdc).toBe(0);
    expect(order).toEqual([
      "shillbot_list_available_tasks",
      "shillbot_get_task_details",
      "mcp_call",
    ]);
    expect(res.steps[0]?.result).toEqual([{ task_id: "c1:t2", title: "Open 1" }]);
  });

  it("blocks paid tools and mutations under fail-closed defaults and detects cycles", async () => {
    const blocked = await runTools(
      {
        steps: [
          { id: "m", tool: "shillbot_submit_work", on_error: "continue" },
          { id: "p", tool: "mcp_call", args: { vendor_id: "v", tool_name: "t" }, on_error: "continue" },
        ],
      },
      {
        isReadOnly: () => false,
        invoke: async () => ({ result: {} }),
      },
    );
    expect(blocked.ok).toBe(false);
    expect(blocked.steps[0]?.error).toContain("--allow-mutations");
    expect(blocked.steps[1]?.error).toContain("--max-spend-usdc");

    await expect(
      runTools(
        {
          steps: [
            { id: "a", tool: "x", depends_on: ["b"] },
            { id: "b", tool: "y", depends_on: ["a"] },
          ],
        },
        { isReadOnly: () => true, invoke: async () => ({ result: {} }) },
      ),
    ).rejects.toThrow(/Cyclic/);
  });

  it("enforces fail-closed spend cap across parallel paid DAG steps in the same layer", async () => {
    let invokeCount = 0;
    const parallelSteps = Array.from({ length: 10 }, (_, i) => ({
      id: `p${i + 1}`,
      tool: i % 2 === 0 ? "mcp_call" : "external_fetch",
      max_cost_micro_usdc: 10_000,
      on_error: "continue" as const,
      args: { idx: i },
    }));

    // Cap = 10_000: strictly 1 parallel step may invoke; the other 9 fail closed pre-invoke.
    const resSingle = await runTools(
      { steps: parallelSteps, max_total_micro_usdc: 10_000 },
      {
        hostMaxSpendMicroUsdc: 100_000,
        isReadOnly: () => false,
        invoke: async () => {
          invokeCount += 1;
          await new Promise((r) => setTimeout(r, 5));
          return { result: { ok: true }, cost_micro_usdc: 10_000 };
        },
      },
    );
    expect(invokeCount).toBe(1);
    expect(resSingle.total_spent_micro_usdc).toBe(10_000);
    expect(resSingle.steps.filter((s) => s.ok)).toHaveLength(1);
    expect(resSingle.steps.filter((s) => !s.ok)).toHaveLength(9);

    // Cap = 25_000 with implicit default per-step cap (10_000): strictly 2 full 10k calls + 1 capped at 5k = 25_000 total!
    const capsPassed: number[] = [];
    const resImplicit = await runTools(
      {
        steps: Array.from({ length: 6 }, (_, i) => ({
          id: `imp_${i + 1}`,
          tool: "mcp_call",
          on_error: "continue" as const,
        })),
        max_total_micro_usdc: 25_000,
      },
      {
        hostMaxSpendMicroUsdc: 25_000,
        isReadOnly: () => false,
        invoke: async (_tool, _args, meta) => {
          capsPassed.push(meta.max_cost_micro_usdc ?? -1);
          return { result: { ok: true }, cost_micro_usdc: meta.max_cost_micro_usdc ?? 0 };
        },
      },
    );
    expect(capsPassed).toEqual([10_000, 10_000, 5_000]);
    expect(resImplicit.total_spent_micro_usdc).toBe(25_000);
    expect(resImplicit.steps.filter((s) => s.ok)).toHaveLength(3);
    expect(resImplicit.steps.filter((s) => !s.ok)).toHaveLength(3);
  });

  it("accounts worst-case or known spend on failed paid steps and frees unused reservations for later layers", async () => {
    // 1. Layer 0 paid step throws after invoke starts (with on_error: "continue").
    //    Worst-case reserved cap (10_000) MUST count against totalSpent so Layer 1 is blocked.
    const called: string[] = [];
    const failedLayerRes = await runTools(
      {
        steps: [
          {
            id: "s1",
            tool: "mcp_call",
            max_cost_micro_usdc: 10_000,
            on_error: "continue",
          },
          {
            id: "s2",
            tool: "external_fetch",
            max_cost_micro_usdc: 10_000,
            depends_on: ["s1"],
            on_error: "continue",
          },
          {
            id: "s3_independent_layer",
            tool: "mcp_call",
            max_cost_micro_usdc: 10_000,
            depends_on: ["gate"],
            on_error: "continue",
          },
          {
            id: "gate",
            tool: "agent_trust_score",
          },
        ],
        max_total_micro_usdc: 10_000,
      },
      {
        hostMaxSpendMicroUsdc: 10_000,
        isReadOnly: (t) => t === "agent_trust_score",
        invoke: async (tool) => {
          called.push(tool);
          if (tool === "agent_trust_score") return { result: { ok: true } };
          throw new Error("socket closed after server settlement");
        },
      },
    );
    expect(called).toEqual(["mcp_call", "agent_trust_score"]);
    expect(failedLayerRes.steps.find((s) => s.id === "s1")?.cost_micro_usdc).toBe(10_000);
    expect(failedLayerRes.total_spent_micro_usdc).toBe(10_000);
    expect(failedLayerRes.steps.find((s) => s.id === "s3_independent_layer")?.ok).toBe(false);
    expect(failedLayerRes.steps.find((s) => s.id === "s3_independent_layer")?.error).toContain(
      "fail-closed spend cap",
    );

    // 2. Unused reservation freed across layers: Layer 0 reserves 10_000, actually spends 2_000
    //    (e.g. partial cost or 0 on idempotent replay) -> Layer 1 can spend remaining 8_000.
    const freedRes = await runTools(
      {
        steps: [
          { id: "l0", tool: "mcp_call", max_cost_micro_usdc: 10_000 },
          { id: "l1", tool: "mcp_call", depends_on: ["l0"], max_cost_micro_usdc: 8_000 },
        ],
        max_total_micro_usdc: 10_000,
      },
      {
        hostMaxSpendMicroUsdc: 10_000,
        isReadOnly: () => false,
        invoke: async (_tool, _args, meta) => ({
          result: { ok: true },
          cost_micro_usdc: meta.max_cost_micro_usdc === 10_000 ? 2_000 : 8_000,
        }),
      },
    );
    expect(freedRes.ok).toBe(true);
    expect(freedRes.total_spent_micro_usdc).toBe(10_000);

    // 3. Non-finite / zero caps fail closed and never bypass spend guards.
    let nanInvokes = 0;
    const nanRes = await runTools(
      {
        steps: [
          { id: "z", tool: "mcp_call", max_cost_micro_usdc: 0, on_error: "continue" },
          { id: "n", tool: "mcp_call", max_cost_micro_usdc: Number.NaN, on_error: "continue" },
        ],
        max_total_micro_usdc: Number.NaN,
      },
      {
        hostMaxSpendMicroUsdc: 50_000,
        isReadOnly: () => false,
        invoke: async () => {
          nanInvokes += 1;
          return { result: {}, cost_micro_usdc: 10_000 };
        },
      },
    );
    expect(nanInvokes).toBe(0);
    expect(nanRes.ok).toBe(false);
    expect(nanRes.total_spent_micro_usdc).toBe(0);
  });
});

describe("LocalCodeModeMcpServer, stdio --report, --print-config & AndPay", () => {
  it("exposes strictly 2 compact tools and routes search_tools + run_tools over stdio", async () => {
    expect(LOCAL_CODE_MODE_MCP_TOOLS.map((t) => t.name)).toEqual(["search_tools", "run_tools"]);
    const schemaBytes = Buffer.byteLength(JSON.stringify(LOCAL_CODE_MODE_MCP_TOOLS), "utf8");
    expect(schemaBytes).toBeLessThan(3_500);

    const mockFetch: typeof fetch = async (input) => {
      const url = String(input);
      if (url.endsWith("/v1/code/external-providers")) {
        return new Response(
          JSON.stringify({
            providers: [
              {
                provider_id: "lean-oracle",
                kind: "mcp_tool",
                dispatch_endpoint: "/v1/code/mcp-call",
                unit_cost_micro_usdc: 10_000,
                inline_402_eligible: true,
                tool_name: "suggest_tactic",
                configured: true,
                circuit_open: false,
              },
            ],
            min_prepaid_deposit_micro_usdc: 250_000,
            inline_402_min_call_micro_usdc: 10_000,
            inline_402_rail_surcharge_micro_usdc: 1_500,
            gas_note: "Base: $0 gas",
            cached_ttl_secs: 30,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      return new Response(
        JSON.stringify({
          ok: true,
          vendor_id: "lean-oracle",
          tool_name: "suggest_tactic",
          result: { tactic: "ring" },
          bytes_read: 20,
          latency_ms: 8,
          reservation_id: "r1",
          reserved_micro_usdc: 10_000,
          actual_cost_micro_usdc: 10_000,
          protocol_fee_micro_usdc: 1_500,
          vendor_net_micro_usdc: 8_500,
          refunded_micro_usdc: 0,
          available_micro_usdc: 240_000,
          bucket: "prepaid_x402_usdc",
          caller_tier: "session_verified",
          vendor_payout_wallet: "0x1111111111111111111111111111111111111111",
          untrusted_data: true,
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    };

    const client = new CodeModeClient({ baseUrl: "https://mcp.swarm.tips", fetch: mockFetch });
    const server = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: client,
      maxSpendMicroUsdc: 50_000,
    });

    const searchResp = await server.handleJsonRpc({
      jsonrpc: "2.0",
      id: 1,
      method: "tools/call",
      params: { name: "search_tools", arguments: { query: "lean" } },
    });
    const searchStruct = (searchResp?.result as Record<string, unknown>)?.structuredContent as {
      swarm_tools: unknown[];
      paid_catalog: Array<{ provider_id: string }>;
    };
    expect(searchStruct.swarm_tools.length).toBeGreaterThan(0);
    expect(searchStruct.paid_catalog[0]?.provider_id).toBe("lean-oracle");

    const outLines: string[] = [];
    const errLines: string[] = [];
    const reqPayload =
      JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: {} }) +
      "\n" +
      JSON.stringify({
        jsonrpc: "2.0",
        id: 2,
        method: "tools/call",
        params: {
          name: "run_tools",
          arguments: {
            steps: [
              {
                id: "call1",
                tool: "mcp_call",
                args: { vendor_id: "lean-oracle", tool_name: "suggest_tactic", arguments: {} },
                max_cost_micro_usdc: 10_000,
              },
            ],
          },
        },
      }) +
      "\n";

    await serveLocalCodeModeStdio(
      { toolMap: {}, codeModeClient: client, maxSpendMicroUsdc: 20_000, report: true },
      {
        stdin: (async function* () {
          yield reqPayload;
        })(),
        stdout: { write: (s) => outLines.push(s) },
        stderr: { write: (s) => errLines.push(s) },
      },
    );
    expect(outLines.length).toBe(2);
    expect(errLines.join("")).toContain("Saved 24.4k tokens");
    expect(formatCodeModeReportLine(10_000)).toBe(
      "Saved 24.4k tokens | Spent $0.01 | $0 billed on faults",
    );

    // Concurrent `run_tools` RPC calls on the same server instance cannot race past `maxSpendMicroUsdc`.
    let concurrentMcpCalls = 0;
    const raceServer = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: client,
      maxSpendMicroUsdc: 10_000,
      mcpCallExecutor: async () => {
        concurrentMcpCalls += 1;
        await new Promise((r) => setTimeout(r, 10));
        return { actual_cost_micro_usdc: 10_000 };
      },
    });
    const makeRpc = (id: number) => ({
      jsonrpc: "2.0",
      id,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: {
          max_total_micro_usdc: 10_000,
          steps: [
            {
              id: `c_${id}`,
              tool: "mcp_call",
              args: { vendor_id: "lean-oracle", tool_name: "suggest_tactic", arguments: {} },
              max_cost_micro_usdc: 10_000,
            },
          ],
        },
      },
    });
    const [r1, r2, r3] = await Promise.all([
      raceServer.handleJsonRpc(makeRpc(10)),
      raceServer.handleJsonRpc(makeRpc(11)),
      raceServer.handleJsonRpc(makeRpc(12)),
    ]);
    expect(concurrentMcpCalls).toBe(1);
    expect(raceServer.getSessionSpentMicroUsdc()).toBe(10_000);
    const okCount = [r1, r2, r3].filter(
      (r) => !(r?.result as { isError?: boolean } | undefined)?.isError,
    ).length;
    expect(okCount).toBe(1);
  });

  it("signs inline 402 PAYMENT-SIGNATURE automatically in mcpCallAndPay and respects C9 cap", async () => {
    const signer = fromEvmPrivateKey(TEST_EVM_KEY);
    let attempts = 0;
    const mockFetch: typeof fetch = async (_input, init) => {
      attempts += 1;
      const headers = new Headers(init?.headers);
      if (!headers.get("PAYMENT-SIGNATURE")) {
        return new Response(
          JSON.stringify({ error: "payment_required", message: "pay 11500" }),
          {
            status: 402,
            headers: {
              "content-type": "application/json",
              "PAYMENT-REQUIRED": makeChallengeHeader(11_500),
            },
          },
        );
      }
      return new Response(
        JSON.stringify({
          ok: true,
          vendor_id: "lean-oracle",
          tool_name: "suggest_tactic",
          result: { tactic: "simp" },
          bytes_read: 16,
          latency_ms: 9,
          reservation_id: "r-inline",
          reserved_micro_usdc: 10_000,
          actual_cost_micro_usdc: 10_000,
          protocol_fee_micro_usdc: 1_500,
          vendor_net_micro_usdc: 8_500,
          refunded_micro_usdc: 0,
          available_micro_usdc: 0,
          bucket: "prepaid_x402_usdc",
          caller_tier: "session_verified",
          vendor_payout_wallet: "0x1111111111111111111111111111111111111111",
          explorer_url: "https://basescan.org/tx/0x123",
          untrusted_data: true,
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    };

    const agent = createSwarmAgent({
      signer,
      token: "test-jwt",
      mcpUrl: "https://mcp.swarm.tips",
      fetch: mockFetch,
    });
    // Fail-closed default 0n cap rejects signing
    await expect(
      agent.codemode.mcpCallAndPay({
        vendor_id: "lean-oracle",
        tool_name: "suggest_tactic",
        max_cost_micro_usdc: 10_000,
      }),
    ).rejects.toThrow();

    // Per-call req.max_cost_micro_usdc (10_000) clamps opts.maxAmountMicroUsdc (12_000n) -> rejects 11_500 (GHSA-vcx4-4735-453r)
    await expect(
      agent.codemode.mcpCallAndPay(
        { vendor_id: "lean-oracle", tool_name: "suggest_tactic", max_cost_micro_usdc: 10_000 },
        { maxAmountMicroUsdc: 12_000n },
      ),
    ).rejects.toMatchObject({ code: "SPEND_CAP_EXCEEDED" });

    attempts = 0;
    const paid = await agent.codemode.mcpCallAndPay(
      { vendor_id: "lean-oracle", tool_name: "suggest_tactic", max_cost_micro_usdc: 12_000 },
      { maxAmountMicroUsdc: 12_000n },
    );
    expect(attempts).toBe(2);
    expect(paid.ok).toBe(true);
    expect(paid.payment_signed?.amountMicroUsdc).toBe(11_500n);
  });

  it("supports CLI --print-config, --amount-usdc preview cancellation, and vendor register --dry-run", async () => {
    const out: string[] = [];
    const code = await runSwarmCli(["mcp", "--code", "--print-config", "--max-spend-usdc", "0.25"], {
      stdout: { write: (s) => (out.push(s), true), isTTY: true },
      stderr: { write: () => true },
    });
    expect(code).toBe(0);
    const cfg = JSON.parse(out.join(""));
    expect(cfg.mcpServers["swarm-tips-code"].args).toContain("--max-spend-usdc");
    expect(buildLocalCodeModePrintConfig({ report: true }).mcpServers).toBeTruthy();

    // TTY preview fetches the real 402 challenge first, displays exact bound (payTo, amount, asset, network),
    // and cancels cleanly on "n" BEFORE signing or submitting PAYMENT-SIGNATURE (SDK-15).
    let unpaidChallengeHits = 0;
    let signedDepositHits = 0;
    const previewErr: string[] = [];
    const treasury = "0x996200000000000000000000000000000000770d";
    const baseUsdc = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
    const challengeB64 = Buffer.from(
      JSON.stringify({
        x402Version: 2,
        accepts: [
          {
            scheme: "exact",
            network: "eip155:8453",
            amount: "250000",
            asset: baseUsdc,
            payTo: treasury,
            maxTimeoutSeconds: 300,
          },
        ],
      }),
      "utf8",
    ).toString("base64");
    const cancelCode = await runSwarmCli(
      ["credits", "prepaid-deposit", "--amount-usdc", "0.25", "--auto-pay", "--max-spend-usdc", "0.25"],
      {
        env: { SWARM_EVM_PRIVATE_KEY: TEST_EVM_KEY, SWARM_AUTH_TOKEN: "test-jwt" },
        stdin: () => "n\n",
        stdout: { write: () => true, isTTY: true },
        stderr: { write: (s) => (previewErr.push(s), true) },
        fetch: async (input, init) => {
          const url = String(input);
          if (url.includes("/prepaid/deposit")) {
            const hdrs = new Headers(init?.headers);
            if (hdrs.get("PAYMENT-SIGNATURE")) {
              signedDepositHits += 1;
              return new Response(JSON.stringify({ ok: true }), { status: 200 });
            }
            unpaidChallengeHits += 1;
            return new Response(JSON.stringify({ error: "payment_required" }), {
              status: 402,
              headers: {
                "content-type": "application/json",
                "PAYMENT-REQUIRED": challengeB64,
              },
            });
          }
          return new Response(
            JSON.stringify({
              enabled: true,
              base_treasury_address: treasury,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        },
      },
    );
    expect(cancelCode).toBe(1);
    expect(unpaidChallengeHits).toBe(1);
    expect(signedDepositHits).toBe(0);
    expect(previewErr.join("")).toContain("Send $0.25 USDC");
    expect(previewErr.join("")).toContain(treasury);
    expect(previewErr.join("")).toContain(baseUsdc);
    expect(previewErr.join("")).toContain("eip155:8453");
    expect(previewErr.join("")).toContain("$0 gas EIP-3009");

    // swarm vendor register <url> --dry-run parses single-frame SSE tools/list and calls ?dry_run=true
    const vendorOut: string[] = [];
    let postedDryRunBody: Record<string, unknown> | undefined;
    const vendorCode = await runSwarmCli(
      [
        "vendor",
        "register",
        "https://oracle.example.com/mcp",
        "--vendor-id",
        "lean-oracle",
        "--payout-wallet",
        "0x1111111111111111111111111111111111111111",
        "--price-micro-usdc",
        "10000",
        "--dry-run",
        "--json",
      ],
      {
        env: { SWARM_AUTH_TOKEN: "test-jwt" },
        stdout: { write: (s) => (vendorOut.push(s), true), isTTY: false },
        stderr: { write: () => true },
        fetch: async (input, init) => {
          const url = String(input);
          if (url === "https://oracle.example.com/mcp") {
            return new Response(
              'data: {"jsonrpc":"2.0","id":"1","result":{"tools":[{"name":"suggest_tactic","description":"Lean tactic","inputSchema":{"type":"object"},"outputSchema":{"type":"object"}}]}}\n\n',
              { status: 200, headers: { "content-type": "text/event-stream" } },
            );
          }
          expect(url).toContain("/v1/mcp/vendors?dry_run=true");
          postedDryRunBody = JSON.parse(String(init?.body ?? "{}"));
          return new Response(
            JSON.stringify({
              dry_run: true,
              ok: true,
              protocol_fee_bps: 1500,
              vendor_net_bps: 8500,
              payout_hold_hours: 24,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        },
      },
    );
    expect(vendorCode).toBe(0);
    expect(postedDryRunBody?.vendor_id).toBe("lean-oracle");
    expect((postedDryRunBody?.tools as Array<{ name: string }>)[0]?.name).toBe("suggest_tactic");
    expect(JSON.parse(vendorOut.join("")).dry_run).toBe(true);
  });

  it("trims whitespace-padded paid tool names and caps concurrent run_tools RPCs to maxSpendMicroUsdc", async () => {
    const client = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: async () => new Response(JSON.stringify({ ok: true }), { status: 200 }),
    });
    let mcpCalls = 0;
    let fetchCalls = 0;
    const server = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: client,
      maxSpendMicroUsdc: 10_000,
      mcpCallExecutor: async () => {
        mcpCalls += 1;
        await new Promise((r) => setTimeout(r, 15));
        return { actual_cost_micro_usdc: 10_000 };
      },
      externalFetchExecutor: async () => {
        fetchCalls += 1;
        await new Promise((r) => setTimeout(r, 15));
        return { actual_cost_micro_usdc: 10_000 };
      },
    });

    const paddedMcpRpc = (id: number) => ({
      jsonrpc: "2.0",
      id,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: {
          max_total_micro_usdc: 10_000,
          steps: [
            {
              id: `pad_mcp_${id}`,
              tool: " mcp_call ",
              args: { vendor_id: "lean-oracle", tool_name: "suggest_tactic", arguments: {} },
              max_cost_micro_usdc: 10_000,
            },
          ],
        },
      },
    });
    const paddedFetchRpc = (id: number) => ({
      jsonrpc: "2.0",
      id,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: {
          max_total_micro_usdc: 10_000,
          steps: [
            {
              id: `pad_ext_${id}`,
              tool: " external_fetch ",
              args: { provider_id: "arxiv_api", method: "GET", path: "/api/query" },
              max_cost_micro_usdc: 10_000,
            },
          ],
        },
      },
    });

    const responses = await Promise.all([
      server.handleJsonRpc(paddedMcpRpc(1)),
      server.handleJsonRpc(paddedMcpRpc(2)),
      server.handleJsonRpc(paddedFetchRpc(3)),
      server.handleJsonRpc(paddedFetchRpc(4)),
    ]);

    expect(mcpCalls + fetchCalls).toBe(1);
    expect(server.getSessionSpentMicroUsdc()).toBe(10_000);
    const okCount = responses.filter(
      (r) => !(r?.result as { isError?: boolean } | undefined)?.isError,
    ).length;
    expect(okCount).toBe(1);
  });

  it("accounts inline-402 rail surcharge from payment_signed.amountMicroUsdc in LocalCodeModeMcpServer", async () => {
    const client = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: async () => new Response(JSON.stringify({ ok: true }), { status: 200 }),
    });
    const server = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: client,
      maxSpendMicroUsdc: 20_000,
      mcpCallExecutor: async () => ({
        actual_cost_micro_usdc: 10_000,
        payment_signed: { amountMicroUsdc: 11_500n },
      }),
    });

    const res1 = await server.handleJsonRpc({
      jsonrpc: "2.0",
      id: 1,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: {
          steps: [
            {
              id: "inline1",
              tool: "mcp_call",
              args: { vendor_id: "lean-oracle", tool_name: "suggest_tactic", arguments: {} },
              max_cost_micro_usdc: 12_000,
            },
          ],
        },
      },
    });
    const struct1 = (res1?.result as Record<string, unknown>)?.structuredContent as {
      ok: boolean;
      total_spent_micro_usdc: number;
    };
    expect(struct1.ok).toBe(true);
    expect(struct1.total_spent_micro_usdc).toBe(11_500);
    expect(server.getSessionSpentMicroUsdc()).toBe(11_500);

    // Remaining session budget is 20_000 - 11_500 = 8_500, so a second 10_000 step MUST fail closed!
    const res2 = await server.handleJsonRpc({
      jsonrpc: "2.0",
      id: 2,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: {
          steps: [
            {
              id: "inline2",
              tool: "mcp_call",
              args: { vendor_id: "lean-oracle", tool_name: "suggest_tactic", arguments: {} },
              max_cost_micro_usdc: 10_000,
            },
          ],
        },
      },
    });
    expect((res2?.result as { isError?: boolean })?.isError).toBe(true);
    expect(server.getSessionSpentMicroUsdc()).toBe(11_500);
  });

  it("wires executable Swarm tools cleanly in `swarm mcp --code` via toolMap.toCallableRecord()", async () => {
    const outLines: string[] = [];
    const reqLine =
      JSON.stringify({
        jsonrpc: "2.0",
        id: 42,
        method: "tools/call",
        params: {
          name: "run_tools",
          arguments: {
            steps: [
              {
                id: "lb",
                tool: "agent_reputation_leaderboard",
                args: { limit: 5 },
              },
            ],
          },
        },
      }) + "\n";

    const exitCode = await runSwarmCli(["mcp", "--code"], {
      env: {},
      stdinStream: (async function* () {
        yield reqLine;
      })(),
      stdout: {
        isTTY: false,
        write: (s) => {
          outLines.push(s);
          return true;
        },
      },
      stderr: { write: () => true },
      fetch: async (input) => {
        const url = String(input);
        expect(url).toContain("/internal/reputation/leaderboard");
        return new Response(
          JSON.stringify({
            agents: [
              {
                wallet: "2qu3Do8dcjinFv2grmfcptWzxLYrvZFPMXM2jKbLiRr2",
                eigentrust_score: 0.123,
                rank: 1,
                rank_normalized: 1.0,
                settlements_received: 7,
                settlements_paid: 0,
                bug_bounties_received: 2,
                counterparty_count: 1,
                computed_at: "2026-12-24T00:00:00Z",
              },
            ],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });

    expect(exitCode).toBe(0);
    expect(outLines.length).toBe(1);
    const parsed = JSON.parse(outLines[0]!) as {
      id: number;
      result: {
        isError: boolean;
        structuredContent: {
          ok: boolean;
          steps: Array<{
            id: string;
            ok: boolean;
            result?: { count: number; agents: Array<{ wallet: string }> };
            error?: string;
          }>;
        };
      };
    };
    expect(parsed.id).toBe(42);
    expect(parsed.result.isError).toBe(false);
    expect(parsed.result.structuredContent.ok).toBe(true);
    expect(parsed.result.structuredContent.steps[0]?.ok).toBe(true);
    expect(parsed.result.structuredContent.steps[0]?.result?.count).toBe(1);
    expect(parsed.result.structuredContent.steps[0]?.result?.agents[0]?.wallet).toBe(
      "2qu3Do8dcjinFv2grmfcptWzxLYrvZFPMXM2jKbLiRr2",
    );
  });

  it("#90-M1/#90-L1/#90-H5: blocks prototype lookups, rejects non-number max_total_micro_usdc, bounds string expansion, and fails closed on BigInt overflow", async () => {
    const client = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: async () => new Response(JSON.stringify({ ok: true }), { status: 200 }),
    });
    const server = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: client,
      allowMutations: true,
      maxSpendMicroUsdc: 50_000,
    });

    // 1. #90-M1: Object.prototype properties (`toString`, `constructor`, `__proto__`) MUST NOT resolve on toolMap.
    for (const protoTool of ["toString", "constructor", "__proto__"]) {
      const resp = await server.handleJsonRpc({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: {
          name: "run_tools",
          arguments: { steps: [{ id: "p", tool: protoTool }] },
        },
      });
      const sc = (resp?.result as Record<string, unknown>)?.structuredContent as {
        ok: boolean;
        steps: Array<{ ok: boolean; error?: string }>;
      };
      expect(sc.ok).toBe(false);
      expect(sc.steps[0]?.error).toContain("Unknown tool");
    }

    // 2. #90-M1: Forbidden prototype segments blocked in $steps interpolation & pick projections.
    const protoDagRes = await runTools(
      {
        steps: [
          {
            id: "s1",
            tool: "read_one",
            pick: ["safe", "toString", "constructor", "__proto__"],
          },
          {
            id: "s2",
            tool: "read_two",
            depends_on: ["s1"],
            args: { x: "$steps.s1.result.constructor" },
            on_error: "continue",
          },
          {
            id: "s3",
            tool: "read_two",
            depends_on: ["s1"],
            args: { x: "$steps.s1.result.__proto__.polluted" },
            on_error: "continue",
          },
        ],
      },
      {
        isReadOnly: () => true,
        invoke: async () => ({ result: { safe: "ok" } }),
      },
    );
    expect(protoDagRes.steps[0]?.ok).toBe(true);
    expect(protoDagRes.steps[0]?.result).toEqual({ safe: "ok" });
    expect(protoDagRes.steps[1]?.ok).toBe(false);
    expect(protoDagRes.steps[1]?.error).toContain("Forbidden prototype path segment");
    expect(protoDagRes.steps[2]?.ok).toBe(false);
    expect(protoDagRes.steps[2]?.error).toContain("Forbidden prototype path segment");

    // 3. #90-L1: String/non-finite/negative max_total_micro_usdc fails closed (never widens to remainingSessionBudget).
    let paidInvoked = 0;
    const strictCapServer = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: client,
      maxSpendMicroUsdc: 50_000,
      mcpCallExecutor: async () => {
        paidInvoked += 1;
        return { actual_cost_micro_usdc: 10_000 };
      },
    });
    for (const badCap of ["1000", -1, Number.NaN, Number.POSITIVE_INFINITY, null]) {
      const resp = await strictCapServer.handleJsonRpc({
        jsonrpc: "2.0",
        id: 2,
        method: "tools/call",
        params: {
          name: "run_tools",
          arguments: {
            max_total_micro_usdc: badCap,
            steps: [{ id: "m1", tool: "mcp_call", max_cost_micro_usdc: 10_000 }],
          },
        },
      });
      expect((resp?.result as { isError?: boolean })?.isError).toBe(true);
    }
    expect(paidInvoked).toBe(0);

    // 4. #90-L1: Exponential string doubling via chained ${$steps.<id>.result} fails cleanly at 256 KiB cap.
    const bigSeed = "A".repeat(40_000);
    const bombRes = await runTools(
      {
        steps: [
          { id: "s1", tool: "seed" },
          {
            id: "s2",
            tool: "echo",
            depends_on: ["s1"],
            args: {
              // 8 * 40_000 = 320_000 bytes > 262_144 (256 KiB) per-string cap!
              payload:
                "${$steps.s1.result}${$steps.s1.result}${$steps.s1.result}${$steps.s1.result}${$steps.s1.result}${$steps.s1.result}${$steps.s1.result}${$steps.s1.result}",
            },
          },
        ],
      },
      {
        isReadOnly: () => true,
        invoke: async (tool, args) =>
          tool === "seed" ? { result: bigSeed } : { result: args.payload },
      },
    );
    expect(bombRes.ok).toBe(false);
    expect(bombRes.steps[1]?.ok).toBe(false);
    expect(bombRes.steps[1]?.error).toContain("262144");

    // 5. #90-H5: BigInt overflow (> MAX_SAFE_INTEGER) or negative signed amount fails closed,
    //    exhausting remaining session budget so follow-up paid calls are blocked.
    let overflowCalls = 0;
    const overflowServer = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: client,
      maxSpendMicroUsdc: 50_000,
      mcpCallExecutor: async () => {
        overflowCalls += 1;
        return {
          actual_cost_micro_usdc: 10_000,
          payment_signed: { amountMicroUsdc: BigInt(Number.MAX_SAFE_INTEGER) + 123n },
        };
      },
    });
    await overflowServer.handleJsonRpc({
      jsonrpc: "2.0",
      id: 3,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: { steps: [{ id: "o1", tool: "mcp_call", max_cost_micro_usdc: 10_000 }] },
      },
    });
    expect(overflowServer.getSessionSpentMicroUsdc()).toBe(Number.MAX_SAFE_INTEGER);
    const blockedAfterOverflow = await overflowServer.handleJsonRpc({
      jsonrpc: "2.0",
      id: 4,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: { steps: [{ id: "o2", tool: "mcp_call", max_cost_micro_usdc: 10_000 }] },
      },
    });
    expect((blockedAfterOverflow?.result as { isError?: boolean })?.isError).toBe(true);
    expect(overflowCalls).toBe(1);
  });

  it("reaudit #90-H5/#90-L1/#90-M1: synchronous runSpent reservation, post-sign throw surcharge, empty payment_signed fail-closed, BigInt/circular bytes, and exact interpolation sanitization", async () => {
    const client = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: async () => new Response(JSON.stringify({ providers: [] }), { status: 200 }),
    });

    // 1. Parallel Layer-1 paid steps each receive strictly their reserved cap (sum <= host cap),
    //    NOT the overlapping remainingBeforeStep sum!
    const observedBudgets: number[] = [];
    const parallelServer = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: client,
      maxSpendMicroUsdc: 25_000,
      mcpCallExecutor: async (_req, ctx) => {
        observedBudgets.push(ctx?.remainingBudgetMicroUsdc ?? -1);
        await new Promise((r) => setTimeout(r, 15));
        return { actual_cost_micro_usdc: 10_000 };
      },
    });
    const parResp = await parallelServer.handleJsonRpc({
      jsonrpc: "2.0",
      id: 10,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: {
          steps: [
            { id: "p1", tool: "mcp_call", max_cost_micro_usdc: 10_000 },
            { id: "p2", tool: "mcp_call", max_cost_micro_usdc: 10_000 },
          ],
        },
      },
    });
    expect((parResp?.result as { isError?: boolean })?.isError).toBe(false);
    expect(observedBudgets).toEqual([10_000, 10_000]);
    expect(observedBudgets.reduce((a, b) => a + b, 0)).toBeLessThanOrEqual(25_000);
    expect(parallelServer.getSessionSpentMicroUsdc()).toBe(20_000);

    // 2. Post-sign throw in CodeModeClient.{mcpCallAndPay,externalFetchAndPay} attaches
    //    payment_signed.amountMicroUsdc (+1,500 rail surcharge), accounted by both runTools & LocalCodeModeMcpServer!
    let fetchAttempt = 0;
    const challengePayload = Buffer.from(
      JSON.stringify({
        x402Version: 2,
        accepts: [
          {
            scheme: "exact",
            network: "eip155:8453",
            amount: "11500",
            payTo: "0x1111111111111111111111111111111111111111",
            asset: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
            maxTimeoutSeconds: 60,
          },
        ],
      }),
    ).toString("base64");
    const postSignDropClient = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: async () => {
        fetchAttempt += 1;
        if (fetchAttempt === 1) {
          return new Response(
            JSON.stringify({ error: "payment_required", message: "need 11500" }),
            {
              status: 402,
              headers: {
                "content-type": "application/json",
                "payment-required": challengePayload,
              },
            },
          );
        }
        throw new Error("socket hang up after inline 402 signing");
      },
    });
    const postSignServer = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: postSignDropClient,
      maxSpendMicroUsdc: 20_000,
      mcpCallExecutor: async (req) =>
        postSignDropClient.mcpCallAndPay(req, {
          signPayment: async () => ({
            paymentSignature: "signed-tx-blob",
            network: "eip155:8453",
            amountMicroUsdc: 11_500n,
          }),
        }),
    });
    const postSignResp = await postSignServer.handleJsonRpc({
      jsonrpc: "2.0",
      id: 11,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: {
          steps: [
            {
              id: "ps1",
              tool: "mcp_call",
              args: { vendor_id: "lean-oracle", tool_name: "suggest_tactic", arguments: {} },
              max_cost_micro_usdc: 10_000,
            },
          ],
        },
      },
    });
    expect((postSignResp?.result as { isError?: boolean })?.isError).toBe(true);
    // Must account 11_500 (including the +1_500 rail surcharge), NOT just 10_000!
    expect(postSignServer.getSessionSpentMicroUsdc()).toBe(11_500);

    // Also verify externalFetchAndPay attaches payment_signed on post-sign throw!
    let extAttempt = 0;
    const extDropClient = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: async () => {
        extAttempt += 1;
        if (extAttempt === 1) {
          return new Response(
            JSON.stringify({ error: "payment_required", message: "need 11500" }),
            {
              status: 402,
              headers: {
                "content-type": "application/json",
                "payment-required": challengePayload,
              },
            },
          );
        }
        throw new Error("post-sign network reset");
      },
    });
    let caughtExtErr: unknown;
    try {
      await extDropClient.externalFetchAndPay(
        { provider_id: "tavily_search", method: "POST", path: "/search", max_cost_micro_usdc: 10_000 },
        {
          signPayment: async () => ({
            paymentSignature: "sig-ext",
            network: "eip155:8453",
            amountMicroUsdc: 11_500n,
          }),
        },
      );
    } catch (e) {
      caughtExtErr = e;
    }
    expect(
      (caughtExtErr as { payment_signed?: { amountMicroUsdc?: bigint } })?.payment_signed
        ?.amountMicroUsdc,
    ).toBe(11_500n);

    // 3. payment_signed: {} (missing amountMicroUsdc) fails closed to MAX_SAFE_INTEGER!
    const missingAmtServer = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: client,
      maxSpendMicroUsdc: 50_000,
      mcpCallExecutor: async () => ({
        actual_cost_micro_usdc: 10_000,
        payment_signed: {},
      }),
    });
    await missingAmtServer.handleJsonRpc({
      jsonrpc: "2.0",
      id: 12,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: { steps: [{ id: "m1", tool: "mcp_call", max_cost_micro_usdc: 10_000 }] },
      },
    });
    expect(missingAmtServer.getSessionSpentMicroUsdc()).toBe(Number.MAX_SAFE_INTEGER);

    // 4. dag.ts estimateSerializedBytes counts BigInt-bearing objects accurately and rejects
    //    oversized BigInt objects AND circular/unserializable objects instead of returning 0!
    const bigBigIntArray = Array.from({ length: 500 }, (_, i) => ({
      n: BigInt(i) + 100_000_000n,
      pad: "X".repeat(2_500),
    }));
    const bigIntRes = await runTools(
      {
        steps: [
          { id: "b1", tool: "bigint_seed" },
          { id: "b2", tool: "sink", depends_on: ["b1"], args: { data: "$steps.b1.result" } },
        ],
      },
      {
        isReadOnly: () => true,
        invoke: async (tool) => (tool === "bigint_seed" ? { result: bigBigIntArray } : { result: "ok" }),
      },
    );
    expect(bigIntRes.ok).toBe(false);
    expect(bigIntRes.steps[1]?.ok).toBe(false);
    expect(bigIntRes.steps[1]?.error).toContain("1048576");

    const circular: Record<string, unknown> = { ok: 1 };
    circular.self = circular;
    const circRes = await runTools(
      {
        steps: [
          { id: "c1", tool: "circ_seed" },
          { id: "c2", tool: "sink", depends_on: ["c1"], args: { data: "$steps.c1.result" } },
        ],
      },
      {
        isReadOnly: () => true,
        invoke: async (tool) => (tool === "circ_seed" ? { result: circular } : { result: "ok" }),
      },
    );
    expect(circRes.ok).toBe(false);
    expect(circRes.steps[0]?.ok).toBe(false);
    expect(circRes.steps[0]?.error).toContain("Circular reference");

    // 5. Exact $steps.s1.result interpolation AND RunToolsResponse.steps[i].result (with & without pick)
    //    strip own __proto__/constructor/prototype keys, and >64 nesting depth fails cleanly!
    let receivedSanitized: unknown;
    const poisoned = JSON.parse(
      '{"safe":"yes","__proto__":{"polluted":true},"constructor":{"bad":1},"prototype":{"bad":2},"nested":{"__proto__":{"deep":true},"ok":42}}',
    );
    const sanRes = await runTools(
      {
        steps: [
          { id: "s1", tool: "seed", pick: ["safe", "nested"] },
          { id: "s2", tool: "sink", depends_on: ["s1"], args: { payload: "$steps.s1.result" } },
        ],
      },
      {
        isReadOnly: () => true,
        invoke: async (tool, args) => {
          if (tool === "seed") return { result: poisoned };
          receivedSanitized = args.payload;
          return { result: poisoned };
        },
      },
    );
    expect(sanRes.ok).toBe(true);
    expect(receivedSanitized).toEqual({ safe: "yes", nested: { ok: 42 } });
    expect(Object.hasOwn(receivedSanitized as object, "__proto__")).toBe(false);
    expect(Object.hasOwn(receivedSanitized as object, "constructor")).toBe(false);
    expect(Object.hasOwn(receivedSanitized as object, "prototype")).toBe(false);
    expect(Object.hasOwn((receivedSanitized as { nested: object }).nested, "__proto__")).toBe(
      false,
    );
    // Step results returned in RunToolsResponse are also sanitized (both picked s1 and unpicked s2)!
    expect(sanRes.steps[0]?.result).toEqual({ safe: "yes", nested: { ok: 42 } });
    expect(
      Object.hasOwn((sanRes.steps[0]?.result as { nested: object }).nested, "__proto__"),
    ).toBe(false);
    expect(sanRes.steps[1]?.result).toEqual({ safe: "yes", nested: { ok: 42 } });
    expect(Object.hasOwn(sanRes.steps[1]?.result as object, "__proto__")).toBe(false);
    expect(Object.hasOwn(sanRes.steps[1]?.result as object, "constructor")).toBe(false);
    expect(Object.hasOwn(sanRes.steps[1]?.result as object, "prototype")).toBe(false);

    // >64 nesting depth throws cleanly without stack overflow!
    let deepObj: Record<string, unknown> = { leaf: 1 };
    for (let i = 0; i < 70; i += 1) {
      deepObj = { child: deepObj };
    }
    const deepRes = await runTools(
      { steps: [{ id: "d1", tool: "deep_seed" }] },
      {
        isReadOnly: () => true,
        invoke: async () => ({ result: deepObj }),
      },
    );
    expect(deepRes.ok).toBe(false);
    expect(deepRes.steps[0]?.ok).toBe(false);
    expect(deepRes.steps[0]?.error).toContain("maximum nesting depth");

    // 6. Frozen post-sign error in mcpCallAndPay / externalFetchAndPay wraps cleanly and retains +1,500 surcharge!
    let frozenAttempt = 0;
    const frozenClient = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: async () => {
        frozenAttempt += 1;
        if (frozenAttempt === 1) {
          return new Response(
            JSON.stringify({ error: "payment_required", message: "need 11500" }),
            {
              status: 402,
              headers: {
                "content-type": "application/json",
                "payment-required": challengePayload,
              },
            },
          );
        }
        throw Object.freeze(new Error("frozen post-sign failure"));
      },
    });
    const frozenServer = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: frozenClient,
      maxSpendMicroUsdc: 20_000,
      mcpCallExecutor: async (req) =>
        frozenClient.mcpCallAndPay(req, {
          signPayment: async () => ({
            paymentSignature: "sig-frozen",
            network: "eip155:8453",
            amountMicroUsdc: 11_500n,
          }),
        }),
    });
    const frozenResp = await frozenServer.handleJsonRpc({
      jsonrpc: "2.0",
      id: 13,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: {
          steps: [
            {
              id: "f1",
              tool: "mcp_call",
              args: { vendor_id: "lean-oracle", tool_name: "suggest_tactic", arguments: {} },
              max_cost_micro_usdc: 10_000,
            },
          ],
        },
      },
    });
    expect((frozenResp?.result as { isError?: boolean })?.isError).toBe(true);
    expect(frozenServer.getSessionSpentMicroUsdc()).toBe(11_500);

    // 7. Saturated runSpent stays saturated at MAX_SAFE_INTEGER across parallel step completion
    //    (second step completing with actual_cost=10_000 must NOT unsaturate runSpent!).
    const satServer = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: client,
      maxSpendMicroUsdc: 50_000,
      mcpCallExecutor: async (req) => {
        if (req.tool_name === "overflow_step") {
          return { actual_cost_micro_usdc: 10_000, payment_signed: {} };
        }
        await new Promise((r) => setTimeout(r, 20));
        return { actual_cost_micro_usdc: 10_000 };
      },
    });
    const satResp = await satServer.handleJsonRpc({
      jsonrpc: "2.0",
      id: 14,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: {
          steps: [
            {
              id: "sat1",
              tool: "mcp_call",
              args: { vendor_id: "v", tool_name: "overflow_step" },
              max_cost_micro_usdc: 10_000,
            },
            {
              id: "sat2",
              tool: "mcp_call",
              args: { vendor_id: "v", tool_name: "slow_normal_step" },
              max_cost_micro_usdc: 10_000,
            },
            {
              id: "sat3",
              tool: "mcp_call",
              depends_on: ["sat1", "sat2"],
              args: { vendor_id: "v", tool_name: "must_be_blocked" },
              max_cost_micro_usdc: 10_000,
            },
          ],
        },
      },
    });
    expect((satResp?.result as { isError?: boolean })?.isError).toBe(true);
    expect(satServer.getSessionSpentMicroUsdc()).toBe(Number.MAX_SAFE_INTEGER);
  });

  it("CM-1/CM-2/CM-3: hardens stdio JSON-RPC validation, streaming UTF-8 decoding, resolveInterpolations depth guard, and BigInt interpolation", async () => {
    const client = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: async () => new Response(JSON.stringify({ ok: true }), { status: 200 }),
    });

    // 1. CM-1: Non-object JSON-RPC payloads & non-string method return clean -32600 without crashing,
    //    and subsequent valid requests in the same stdio stream still succeed.
    const cm1Out: string[] = [];
    const cm1Err: string[] = [];
    const malformedLines = [
      "null",
      "123",
      '"plain-string"',
      "[]",
      JSON.stringify({ jsonrpc: "2.0", id: 1, method: 42 }),
      JSON.stringify({ jsonrpc: "2.0", id: 2, method: null }),
      JSON.stringify({ jsonrpc: "2.0", id: 3 }),
      JSON.stringify({ jsonrpc: "2.0", id: 4, method: "" }),
      JSON.stringify({ jsonrpc: "2.0", id: 5, method: "ping" }),
    ];
    const exitCode = await serveLocalCodeModeStdio(
      { toolMap: {}, codeModeClient: client },
      {
        stdin: (async function* () {
          yield `${malformedLines.join("\n")}\n`;
        })(),
        stdout: { write: (s) => cm1Out.push(s) },
        stderr: { write: (s) => cm1Err.push(s) },
      },
    );
    expect(exitCode).toBe(0);
    expect(cm1Out).toHaveLength(9);
    for (let i = 0; i < 8; i++) {
      const parsed = JSON.parse(cm1Out[i]!) as { error?: { code: number } };
      expect(parsed.error?.code).toBe(-32600);
    }
    expect(JSON.parse(cm1Out[8]!)).toEqual({ jsonrpc: "2.0", id: 5, result: {} });

    // Direct handleJsonRpc also returns -32600 on non-object or non-string method.
    const directServer = new LocalCodeModeMcpServer({ toolMap: {}, codeModeClient: client });
    expect((await directServer.handleJsonRpc(null))?.error).toMatchObject({ code: -32600 });
    expect((await directServer.handleJsonRpc([]))?.error).toMatchObject({ code: -32600 });
    expect((await directServer.handleJsonRpc({ id: 9, method: 123 }))?.error).toMatchObject({
      code: -32600,
    });

    // Unexpected throw inside handleJsonRpc returns clean -32603 without crashing the stdio loop,
    // and subsequent valid requests still succeed.
    const crashOut: string[] = [];
    const origHandle = LocalCodeModeMcpServer.prototype.handleJsonRpc;
    let threwOnce = false;
    LocalCodeModeMcpServer.prototype.handleJsonRpc = async function (msg) {
      if (!threwOnce) {
        threwOnce = true;
        throw new Error("unexpected internal explosion");
      }
      return origHandle.call(this, msg);
    };
    try {
      await serveLocalCodeModeStdio(
        { toolMap: {}, codeModeClient: client },
        {
          stdin: (async function* () {
            yield `${JSON.stringify({ jsonrpc: "2.0", id: 10, method: "ping" })}\n${JSON.stringify({ jsonrpc: "2.0", id: 11, method: "ping" })}\n`;
          })(),
          stdout: { write: (s) => crashOut.push(s) },
          stderr: { write: () => undefined },
        },
      );
    } finally {
      LocalCodeModeMcpServer.prototype.handleJsonRpc = origHandle;
    }
    expect(crashOut).toHaveLength(2);
    expect(JSON.parse(crashOut[0]!)).toMatchObject({
      jsonrpc: "2.0",
      id: 10,
      error: { code: -32603 },
    });
    expect(JSON.parse(crashOut[1]!)).toEqual({ jsonrpc: "2.0", id: 11, result: {} });

    // 2. CM-2a: Streaming UTF-8 decoder preserves multi-byte characters split mid-codepoint across Buffer chunks.
    const utf8Text = "🚀 résumé 日本語";
    let receivedQuery: string | undefined;
    const utf8Out: string[] = [];
    const utf8ReqBytes = Buffer.from(
      `${JSON.stringify({
        jsonrpc: "2.0",
        id: 77,
        method: "tools/call",
        params: {
          name: "run_tools",
          arguments: {
            steps: [{ id: "u", tool: "agent_trust_score", args: { label: utf8Text } }],
          },
        },
      })}\n`,
      "utf8",
    );
    await serveLocalCodeModeStdio(
      {
        toolMap: {
          agent_trust_score: async (args) => {
            receivedQuery = String(args?.label ?? "");
            return { echoed: receivedQuery };
          },
        },
        codeModeClient: client,
      },
      {
        // Split into 2-byte Buffer chunks so every 3-byte and 4-byte UTF-8 sequence crosses chunk boundaries!
        stdin: (async function* () {
          for (let off = 0; off < utf8ReqBytes.length; off += 2) {
            yield utf8ReqBytes.subarray(off, Math.min(off + 2, utf8ReqBytes.length));
          }
        })(),
        stdout: { write: (s) => utf8Out.push(s) },
        stderr: { write: () => undefined },
      },
    );
    expect(receivedQuery).toBe(utf8Text);
    expect(utf8Out).toHaveLength(1);
    const utf8Parsed = JSON.parse(utf8Out[0]!) as {
      result: { structuredContent: { steps: Array<{ result: { echoed: string } }> } };
    };
    expect(utf8Parsed.result.structuredContent.steps[0]?.result.echoed).toBe(utf8Text);

    // 3. CM-2b: resolveInterpolations enforces MAX_SANITIZE_DEPTH (64) on deeply nested step.args
    //    without throwing RangeError: Maximum call stack size exceeded.
    let deepArgs: Record<string, unknown> = { leaf: "ok" };
    for (let i = 0; i < 80; i++) {
      deepArgs = { nested: deepArgs };
    }
    const deepArgsRes = await runTools(
      { steps: [{ id: "deep_args", tool: "agent_trust_score", args: deepArgs }] },
      {
        isReadOnly: () => true,
        invoke: async () => ({ result: "should-not-run" }),
      },
    );
    expect(deepArgsRes.ok).toBe(false);
    expect(deepArgsRes.steps[0]?.ok).toBe(false);
    expect(deepArgsRes.steps[0]?.error).toContain("maximum nesting depth");

    // 4. CM-3: Interpolating BigInt values (e.g. step1.payment_signed.amountMicroUsdc) into step 2
    //    serializes cleanly to decimal strings before HTTP send instead of crashing JSON.stringify!
    const sentBodies: string[] = [];
    const bigIntHttpClient = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: async (_input, init) => {
        sentBodies.push(String(init?.body ?? ""));
        return new Response(
          JSON.stringify({
            ok: true,
            vendor_id: "lean-oracle",
            tool_name: "suggest_tactic",
            result: { ok: true },
            bytes_read: 12,
            latency_ms: 5,
            reservation_id: "r-bigint",
            reserved_micro_usdc: 10_000,
            actual_cost_micro_usdc: 5_000,
            protocol_fee_micro_usdc: 750,
            vendor_net_micro_usdc: 4_250,
            refunded_micro_usdc: 5_000,
            available_micro_usdc: 100_000,
            bucket: "prepaid_x402_usdc",
            caller_tier: "session_verified",
            vendor_payout_wallet: "0x1111111111111111111111111111111111111111",
            untrusted_data: true,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });
    const bigIntServer = new LocalCodeModeMcpServer({
      toolMap: {},
      codeModeClient: bigIntHttpClient,
      maxSpendMicroUsdc: 30_000,
      mcpCallExecutor: async (req) => {
        if (req.tool_name === "step_one_inline_402") {
          return {
            actual_cost_micro_usdc: 10_000,
            payment_signed: { amountMicroUsdc: 11_500n },
          };
        }
        return bigIntHttpClient.mcpCall(req);
      },
    });
    const bigIntChainResp = await bigIntServer.handleJsonRpc({
      jsonrpc: "2.0",
      id: 88,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: {
          steps: [
            {
              id: "step1",
              tool: "mcp_call",
              args: { vendor_id: "lean-oracle", tool_name: "step_one_inline_402", arguments: {} },
              max_cost_micro_usdc: 12_000,
            },
            {
              id: "step2",
              tool: "mcp_call",
              depends_on: ["step1"],
              args: {
                vendor_id: "lean-oracle",
                tool_name: "suggest_tactic",
                arguments: {
                  paid_exact: "$steps.step1.result.payment_signed.amountMicroUsdc",
                  paid_obj: "$steps.step1.result.payment_signed",
                },
              },
              max_cost_micro_usdc: 10_000,
            },
          ],
        },
      },
    });
    const bigIntStruct = (bigIntChainResp?.result as Record<string, unknown>)
      ?.structuredContent as {
      ok: boolean;
      total_spent_micro_usdc: number;
      steps: Array<{ ok: boolean; cost_micro_usdc: number }>;
    };
    expect(bigIntStruct.ok).toBe(true);
    expect(bigIntStruct.steps[1]?.ok).toBe(true);
    // Step 2 succeeded at actual cost 5_000 (not 10_000 failed-cap charge!)
    expect(bigIntStruct.steps[1]?.cost_micro_usdc).toBe(5_000);
    expect(bigIntStruct.total_spent_micro_usdc).toBe(16_500);
    expect(sentBodies).toHaveLength(1);
    const parsedStep2Body = JSON.parse(sentBodies[0]!) as {
      arguments: { paid_exact: string; paid_obj: { amountMicroUsdc: string } };
    };
    expect(parsedStep2Body.arguments.paid_exact).toBe("11500");
    expect(parsedStep2Body.arguments.paid_obj.amountMicroUsdc).toBe("11500");
  });
});

describe("Phase 1A: Local Code Mode pure-HTTP parity, local_executable invariant & McpHttpClient Wave 2 profiles", () => {
  it("binds all 8 network_* and remaining pure-HTTP tools and maintains strict search_tools local_executable invariant", async () => {
    const { CODEMODE_TOOLS } = await import("../src/codemode/index.js");
    const hitUrls: string[] = [];
    const mockFetch: typeof fetch = async (input, init) => {
      const url = String(input);
      hitUrls.push(`${init?.method ?? "GET"} ${url}`);
      return new Response(JSON.stringify({ ok: true, extensions: [], count: 0, networks: [], entries: [] }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    };

    const agent = createSwarmAgent({
      token: "jwt-test",
      fetch: mockFetch,
    });

    const fullMap = agent.codemode.createToolMap({
      surface: "all",
      allowMutations: true,
      allowSpend: true,
    });
    const boundNames = new Set(Object.keys(fullMap.tools));

    for (const requiredTool of [
      "network_create",
      "network_list",
      "network_join",
      "network_admin",
      "network_channel_post",
      "network_channel_read",
      "network_kv_get",
      "network_kv_set",
      "list_related_servers",
      "list_extensions",
      "agent_profile",
      "topic_delete",
      "agent_send_latent_packet",
      "generate_video",
      "shillbot_complete_task",
      "shillbot_preflight_task",
      "shillbot_list_sub_bounties",
      "shillbot_check_earnings",
      "shillbot_list_pending_approval",
      "shillbot_find_specialists",
    ]) {
      expect(boundNames.has(requiredTool), `missing expected local binding: ${requiredTool}`).toBe(true);
    }

    // Exercise a newly wired read tool (`list_extensions` -> GET /v1/extensions, `network_list` -> GET /v1/networks)
    await fullMap.call("list_extensions", { extender: "Ext111" });
    await fullMap.call("network_list", {});
    await fullMap.call("list_related_servers", {});
    expect(hitUrls.some((u) => u.includes("GET ") && u.includes("/v1/extensions?extender=Ext111"))).toBe(true);
    expect(hitUrls.some((u) => u.includes("GET ") && u.includes("/v1/networks"))).toBe(true);
    expect(hitUrls.some((u) => u.includes("GET ") && u.includes("/related-servers"))).toBe(true);

    // Verify `search_tools` annotates EVERY tool dynamically with `local_executable`
    // and `remote_endpoint` when `local_executable === false` across BOTH read-only and mutation modes.
    for (const allowMutations of [false, true]) {
      const activeMap = agent.codemode.createToolMap({
        surface: "all",
        allowMutations,
        allowSpend: false,
      });
      const callable = activeMap.toCallableRecord();
      const server = new LocalCodeModeMcpServer({
        toolMap: callable,
        codeModeClient: new CodeModeClient({ baseUrl: "https://mcp.test", fetch: mockFetch }),
        allowMutations,
      });

      // Check every tool in CODEMODE_TOOLS via search_tools
      for (const desc of CODEMODE_TOOLS) {
        const resp = await server.handleJsonRpc({
          jsonrpc: "2.0",
          id: `check-${desc.name}`,
          method: "tools/call",
          params: {
            name: "search_tools",
            arguments: { query: desc.name, include_paid_catalog: false, limit: 25 },
          },
        });
        const struct = (resp?.result as Record<string, unknown>)?.structuredContent as {
          swarm_tools: Array<{
            name: string;
            local_executable: boolean;
            remote_endpoint?: string;
          }>;
        };
        const match = struct.swarm_tools.find((t) => t.name === desc.name);
        expect(match, `search_tools did not return exact tool ${desc.name}`).toBeDefined();
        expect(typeof match!.local_executable).toBe("boolean");
        if (match!.local_executable) {
          expect(
            Object.hasOwn(callable, match!.name),
            `INVARIANT VIOLATION: ${match!.name} marked local_executable=true but missing from toolMap`,
          ).toBe(true);
          expect(match!.remote_endpoint).toBeUndefined();
        } else {
          expect(Object.hasOwn(callable, match!.name)).toBe(false);
          expect(match!.remote_endpoint).toMatch(/^https:\/\/mcp\.(swarm\.tips|shillbot\.org|coordination\.game)\/mcp/);
        }
      }
    }

    // Verify stateful 1v1 game tool explicitly reports local_executable: false + game remote_endpoint
    const roCallable = agent.codemode.createToolMap({ surface: "all" }).toCallableRecord();
    const roServer = new LocalCodeModeMcpServer({
      toolMap: roCallable,
      codeModeClient: new CodeModeClient({ baseUrl: "https://mcp.test", fetch: mockFetch }),
    });
    const gameSearch = await roServer.handleJsonRpc({
      jsonrpc: "2.0",
      id: 999,
      method: "tools/call",
      params: {
        name: "search_tools",
        arguments: { query: "game_find_match", include_paid_catalog: false, limit: 5 },
      },
    });
    const gameMatch = (
      (gameSearch?.result as Record<string, unknown>)?.structuredContent as {
        swarm_tools: Array<{ name: string; local_executable: boolean; remote_endpoint?: string }>;
      }
    ).swarm_tools.find((t) => t.name === "game_find_match");
    expect(gameMatch).toMatchObject({
      name: "game_find_match",
      local_executable: false,
      remote_endpoint: "https://mcp.coordination.game/mcp",
    });

    // Verify honest LOCAL_CODE_MODE_MCP_TOOLS descriptions mention local_executable & remote_endpoint
    expect(LOCAL_CODE_MODE_MCP_TOOLS[0].description).toContain("local_executable");
    expect(LOCAL_CODE_MODE_MCP_TOOLS[1].description).toContain("local_executable");
    expect(LOCAL_CODE_MODE_MCP_TOOLS[1].description).toContain("remote_endpoint");
  });

  it("McpHttpClient routes Wave 2 profiles to /mcp/p/<encoded>, validates format, and sends CLIENT_VERSION on initialize", async () => {
    const { McpHttpClient } = await import("../src/mcp/client.js");
    const { CLIENT_VERSION } = await import("../src/version.js");

    const calls: Array<{ url: string; body: Record<string, unknown> }> = [];
    const mockFetch: typeof fetch = async (input, init) => {
      const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
      calls.push({ url: String(input), body });
      return new Response(
        JSON.stringify({
          jsonrpc: "2.0",
          id: body.id ?? null,
          result: { tools: [{ name: "network_list" }], content: [{ type: "text", text: '{"ok":true}' }] },
        }),
        {
          status: 200,
          headers: { "content-type": "application/json", "mcp-session-id": "sid-123" },
        },
      );
    };

    // 1. Default (no profile) -> /mcp + CLIENT_VERSION
    const defaultClient = new McpHttpClient({ url: "https://mcp.test/", fetch: mockFetch });
    await defaultClient.initialize();
    await defaultClient.listTools();
    expect(calls[0]?.url).toBe("https://mcp.test/mcp");
    expect(
      ((calls[0]?.body.params as Record<string, unknown>)?.clientInfo as Record<string, unknown>)
        ?.version,
    ).toBe(CLIENT_VERSION);
    expect(calls[1]?.url).toBe("https://mcp.test/mcp");
    expect(calls[2]?.url).toBe("https://mcp.test/mcp");

    // 2. Single profile -> /mcp/p/networks
    calls.length = 0;
    const netClient = new McpHttpClient({
      url: "https://mcp.test",
      profile: "networks",
      fetch: mockFetch,
    });
    await netClient.initialize();
    await netClient.callTool("network_list", {});
    expect(calls.every((c) => c.url === "https://mcp.test/mcp/p/networks")).toBe(true);

    // 3. Multi-profile -> /mcp/p/core%2Cearn
    calls.length = 0;
    const multiClient = new McpHttpClient({
      url: "https://mcp.test",
      profile: "core,earn",
      fetch: mockFetch,
    });
    await multiClient.listTools();
    expect(calls[0]?.url).toBe("https://mcp.test/mcp/p/core%2Cearn");

    // 4. Invalid profiles rejected fail-closed in constructor
    for (const bad of ["", "EARN", "../evil", "earn, ", "a,b,c,d,e,f", "a".repeat(65)]) {
      expect(() => new McpHttpClient({ url: "https://mcp.test", profile: bad })).toThrow(
        /Invalid MCP profile/i,
      );
    }
  });
});
