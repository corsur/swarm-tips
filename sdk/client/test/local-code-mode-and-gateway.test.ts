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
    expect(errLines.join("")).toContain("Saved 21.7k tokens");
    expect(formatCodeModeReportLine(10_000)).toBe(
      "Saved 21.7k tokens | Spent $0.01 | $0 billed on faults",
    );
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

    attempts = 0;
    const paid = await agent.codemode.mcpCallAndPay(
      { vendor_id: "lean-oracle", tool_name: "suggest_tactic", max_cost_micro_usdc: 10_000 },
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

    // TTY preview cancels cleanly on "n" BEFORE calling deposit/signing
    let depositHits = 0;
    const previewErr: string[] = [];
    const cancelCode = await runSwarmCli(
      ["credits", "prepaid-deposit", "--amount-usdc", "0.25", "--auto-pay", "--max-spend-usdc", "0.25"],
      {
        env: { SWARM_EVM_PRIVATE_KEY: TEST_EVM_KEY },
        stdin: () => "n\n",
        stdout: { write: () => true, isTTY: true },
        stderr: { write: (s) => (previewErr.push(s), true) },
        fetch: async (input) => {
          if (String(input).includes("/prepaid/deposit")) depositHits += 1;
          return new Response(
            JSON.stringify({
              enabled: true,
              base_treasury_address: "0x996200000000000000000000000000000000770d",
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        },
      },
    );
    expect(cancelCode).toBe(1);
    expect(depositHits).toBe(0);
    expect(previewErr.join("")).toContain("Send $0.25 USDC");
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
});
