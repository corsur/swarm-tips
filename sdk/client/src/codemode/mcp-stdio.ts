import {
  CODEMODE_TOOL_COUNTS,
  CODEMODE_TOOLS,
  type CodeExternalFetchRequest,
  type CodeExternalProvidersResponse,
  type CodeMcpCallRequest,
  type CodeModeClient,
  type CodeModeSurface,
  searchSwarmTools,
} from "./index.js";
import { runTools, type RunToolsRequest, type RunToolsStep } from "./dag.js";
import { CLIENT_VERSION } from "../version.js";

/** Estimated schema tokens replaced by the 2-tool local Code Mode surface (all tools -> 2 tools). */
export const FULL_MCP_SCHEMA_ESTIMATED_TOKENS = 25_202;
export const COMPACT_MCP_SCHEMA_ESTIMATED_TOKENS = 800;

const FULL_MCP_TOOL_COUNT = CODEMODE_TOOL_COUNTS.all;
const FULL_MCP_SCHEMA_ESTIMATED_K = (FULL_MCP_SCHEMA_ESTIMATED_TOKENS / 1000).toFixed(1);

export interface LocalCodeModePaidExecutorContext {
  /** Remaining unspent micro-USDC budget reserved for this run (bounded by host cap). */
  readonly remainingBudgetMicroUsdc: number;
}

export interface LocalCodeModePaidStepResult {
  readonly actual_cost_micro_usdc?: number;
  readonly payment_signed?: {
    readonly amountMicroUsdc?: bigint | number;
  };
}

export interface LocalCodeModeStdioOptions {
  /** Local executable Swarm tool map (from `createCodeModeToolMap` or `agent.codemode.createToolMap()`). */
  toolMap: Readonly<Record<string, (args?: Record<string, unknown>) => Promise<unknown>>>;
  /** Pure-HTTP `CodeModeClient` for live paid 1P/3P catalog & execution. */
  codeModeClient: CodeModeClient;
  /** Optional `AndPay` executor for `external_fetch` (enables inline 402 signing when budget > 0). */
  externalFetchExecutor?: (
    req: CodeExternalFetchRequest,
    ctx?: LocalCodeModePaidExecutorContext,
  ) => Promise<LocalCodeModePaidStepResult>;
  /** Optional `AndPay` executor for `mcp_call` (enables inline 402 signing when budget > 0). */
  mcpCallExecutor?: (
    req: CodeMcpCallRequest,
    ctx?: LocalCodeModePaidExecutorContext,
  ) => Promise<LocalCodeModePaidStepResult>;
  /** Hard micro-USDC spend cap across the MCP session (`--max-spend-usdc`, fail-closed default `0`). */
  maxSpendMicroUsdc?: number;
  /** Allow non-read-only Swarm tools (`--allow-mutations`, fail-closed default `false`). */
  allowMutations?: boolean;
  /** Allow spend / escrow-allocating Swarm tools (fail-closed default `false`). */
  allowSpend?: boolean;
  /** Optional surface filter (`"all"` default). */
  surface?: CodeModeSurface | "all";
  /** Emit concise 1-line token-savings & spend report to `stderr` (`--report`). */
  report?: boolean;
  /** Package version reported in MCP `initialize` serverInfo. */
  serverVersion?: string;
}

interface JsonRpcRequest {
  jsonrpc?: string;
  id?: string | number | null;
  method?: string;
  params?: Record<string, unknown>;
}

const READ_ONLY_TOOL_NAMES = new Set<string>([
  ...CODEMODE_TOOLS.filter((t) => t.readOnly).map((t) => t.name),
  "shillbot_get_credits",
]);

const SPEND_TOOL_NAMES = new Set<string>([
  ...CODEMODE_TOOLS.filter((t) => t.economics === "spend").map((t) => t.name),
  "shillbot_delegate_credits",
]);

/** Compact 2-tool MCP descriptor list (`~800` tokens total vs `~25.2k` full surface). */
export const LOCAL_CODE_MODE_MCP_TOOLS = [
  {
    name: "search_tools",
    description: `[READ] Search ${FULL_MCP_TOOL_COUNT} Swarm tools + live paid 1P APIs and 3P MCP tools. Returns signatures, local_executable status (plus remote_endpoint for remote-only tools), price_micro_usdc, dispatch_endpoint, and schemas. Call first.`,
    annotations: { readOnlyHint: true, idempotentHint: true, destructiveHint: false },
    inputSchema: {
      type: "object",
      properties: {
        query: {
          type: "string",
          description: "Keyword search over Swarm tools, 1P APIs, and 3P paid MCP tools.",
        },
        read_only: {
          type: "boolean",
          description: "When true, restrict Swarm tools to read-only operations.",
        },
        include_paid_catalog: {
          type: "boolean",
          description: "Include live 1P REST APIs and 3P MCP tools (default true).",
        },
        limit: {
          type: "integer",
          minimum: 1,
          maximum: 25,
          description: "Maximum matches returned (default 10).",
        },
      },
    },
  },
  {
    name: "run_tools",
    description:
      "Execute 1+ locally-bound Swarm tools (local_executable: true from search_tools), 1P API (`external_fetch`), or 3P MCP (`mcp_call`) calls locally (parallel or chained via depends_on / $steps.<id>.result.<path>) with pick/filter/limit projection and idempotency_key. Remote-only tools (local_executable: false, e.g. stateful 1v1 game tools) require their remote_endpoint. Paid calls require --max-spend-usdc.",
    annotations: { readOnlyHint: false, idempotentHint: false, destructiveHint: false },
    inputSchema: {
      type: "object",
      required: ["steps"],
      properties: {
        steps: {
          type: "array",
          minItems: 1,
          maxItems: 32,
          items: {
            type: "object",
            required: ["tool"],
            properties: {
              id: { type: "string" },
              tool: { type: "string" },
              args: { type: "object" },
              depends_on: { type: "array", items: { type: "string" } },
              pick: { type: "array", items: { type: "string" } },
              filter: { type: "object" },
              limit: { type: "integer", minimum: 0 },
              on_error: { type: "string", enum: ["abort", "continue"] },
              idempotency_key: { type: "string" },
              max_cost_micro_usdc: { type: "integer", minimum: 1 },
            },
          },
        },
        max_total_micro_usdc: {
          type: "integer",
          minimum: 0,
          description: "Optional run-level spend ceiling (clamped to host --max-spend-usdc).",
        },
      },
    },
  },
] as const;

/** Build copy-pasteable `mcpServers` JSON for Claude Code / Cursor (`swarm mcp --code --print-config`). */
export function buildLocalCodeModePrintConfig(opts: {
  maxSpendUsdc?: string;
  allowMutations?: boolean;
  report?: boolean;
} = {}): Record<string, unknown> {
  const args = ["-y", "@swarm-tips/client", "mcp", "--code"];
  if (opts.maxSpendUsdc !== undefined) {
    args.push("--max-spend-usdc", opts.maxSpendUsdc);
  }
  if (opts.allowMutations) {
    args.push("--allow-mutations");
  }
  if (opts.report) {
    args.push("--report");
  }
  return {
    mcpServers: {
      "swarm-tips-code": {
        command: "npx",
        args,
      },
    },
  };
}

export function formatCodeModeReportLine(sessionSpentMicroUsdc: number): string {
  const savedK = ((FULL_MCP_SCHEMA_ESTIMATED_TOKENS - COMPACT_MCP_SCHEMA_ESTIMATED_TOKENS) / 1000).toFixed(1);
  const spentUsd = (sessionSpentMicroUsdc / 1_000_000).toFixed(4).replace(/0+$/, "").replace(/\.$/, ".00");
  const formattedUsd = spentUsd.includes(".") && spentUsd.split(".")[1]!.length < 2 ? `${spentUsd}0` : spentUsd;
  return `Saved ${savedK}k tokens | Spent $${formattedUsd} | $0 billed on faults`;
}

function safeJsonStringify(value: unknown): string {
  return JSON.stringify(value, (_key, v) => (typeof v === "bigint" ? v.toString() : v));
}

function parseSignedAmountFailClosed(paymentSigned: unknown): number {
  if (paymentSigned === undefined) return 0;
  if (paymentSigned === null || typeof paymentSigned !== "object") {
    return Number.MAX_SAFE_INTEGER;
  }
  const rawSigned = (paymentSigned as { amountMicroUsdc?: unknown }).amountMicroUsdc;
  if (rawSigned === undefined) {
    return Number.MAX_SAFE_INTEGER;
  }
  if (typeof rawSigned === "bigint") {
    return rawSigned < 0n || rawSigned > BigInt(Number.MAX_SAFE_INTEGER)
      ? Number.MAX_SAFE_INTEGER
      : Number(rawSigned);
  }
  if (typeof rawSigned === "number") {
    return !Number.isFinite(rawSigned) ||
      rawSigned < 0 ||
      rawSigned > Number.MAX_SAFE_INTEGER
      ? Number.MAX_SAFE_INTEGER
      : Math.trunc(rawSigned);
  }
  return Number.MAX_SAFE_INTEGER;
}

function reconcileRunSpent(current: number, reserved: number, actual: number): number {
  if (current >= Number.MAX_SAFE_INTEGER || actual >= Number.MAX_SAFE_INTEGER) {
    return Number.MAX_SAFE_INTEGER;
  }
  return Math.min(Number.MAX_SAFE_INTEGER, Math.max(0, current - reserved) + actual);
}

function accountPaidStepCostMicroUsdc(
  res: LocalCodeModePaidStepResult,
  fallbackMaxCost?: number,
): number {
  const actualCost =
    typeof res.actual_cost_micro_usdc === "number" &&
    Number.isFinite(res.actual_cost_micro_usdc) &&
    res.actual_cost_micro_usdc >= 0
      ? Math.min(Number.MAX_SAFE_INTEGER, Math.trunc(res.actual_cost_micro_usdc))
      : (fallbackMaxCost ?? 0);
  const signedMicro = parseSignedAmountFailClosed(res.payment_signed);
  return Math.max(actualCost, signedMicro);
}

/**
 * Stateful, zero-dependency JSON-RPC 2.0 MCP handler for `swarm mcp --code`.
 * Accepts single JSON-RPC requests (usable directly in unit tests AND in stdio line loops).
 */
export class LocalCodeModeMcpServer {
  private readonly opts: LocalCodeModeStdioOptions;
  private readonly hostMaxSpendMicroUsdc: number;
  private sessionSpentMicroUsdc = 0;
  private sessionReservedMicroUsdc = 0;
  private cachedProviders: { data: CodeExternalProvidersResponse; fetchedAt: number } | null = null;

  constructor(opts: LocalCodeModeStdioOptions) {
    this.opts = opts;
    const rawMax = opts.maxSpendMicroUsdc ?? 0;
    this.hostMaxSpendMicroUsdc =
      Number.isFinite(rawMax) && rawMax > 0 ? Math.trunc(rawMax) : 0;
  }

  getSessionSpentMicroUsdc(): number {
    return this.sessionSpentMicroUsdc;
  }

  private async getProvidersCatalog(): Promise<CodeExternalProvidersResponse | null> {
    const now = Date.now();
    if (this.cachedProviders && now - this.cachedProviders.fetchedAt < 30_000) {
      return this.cachedProviders.data;
    }
    try {
      const data = await this.opts.codeModeClient.listExternalProviders();
      this.cachedProviders = { data, fetchedAt: now };
      return data;
    } catch {
      return this.cachedProviders?.data ?? null;
    }
  }

  async handleJsonRpc(msg: JsonRpcRequest | unknown): Promise<Record<string, unknown> | null> {
    if (!msg || typeof msg !== "object" || Array.isArray(msg)) {
      return {
        jsonrpc: "2.0",
        id: null,
        error: {
          code: -32600,
          message: "Invalid Request: expected a JSON-RPC request object",
        },
      };
    }
    const req = msg as JsonRpcRequest;
    const rawId = req.id;
    const safeId =
      typeof rawId === "string" || typeof rawId === "number" || rawId === null
        ? rawId
        : null;
    if (typeof req.method !== "string" || req.method.length === 0) {
      return {
        jsonrpc: "2.0",
        id: safeId,
        error: {
          code: -32600,
          message: 'Invalid Request: JSON-RPC "method" must be a non-empty string',
        },
      };
    }
    const id = rawId;
    const method = req.method;
    const params =
      req.params !== null && typeof req.params === "object" && !Array.isArray(req.params)
        ? (req.params as Record<string, unknown>)
        : {};

    // Notifications (no `id`) receive no response per JSON-RPC 2.0 / MCP spec.
    if (id === undefined && method.startsWith("notifications/")) {
      return null;
    }

    if (method === "initialize") {
      return {
        jsonrpc: "2.0",
        id: id ?? null,
        result: {
          protocolVersion: "2025-03-26",
          capabilities: { tools: { listChanged: false } },
          serverInfo: {
            name: "swarm-tips-code-local",
            version: this.opts.serverVersion ?? CLIENT_VERSION,
          },
          instructions: `Swarm Tips Local Code Mode (Swarm Tips Research / @swarmtips): 2 tools (~800 tok) replace ${FULL_MCP_TOOL_COUNT} tools (~${FULL_MCP_SCHEMA_ESTIMATED_K}k tok). Call search_tools first, then batch/chain calls via run_tools.`,
        },
      };
    }

    if (method === "ping") {
      return { jsonrpc: "2.0", id: id ?? null, result: {} };
    }

    if (method === "tools/list") {
      return {
        jsonrpc: "2.0",
        id: id ?? null,
        result: { tools: LOCAL_CODE_MODE_MCP_TOOLS },
      };
    }

    if (method === "tools/call") {
      const name = typeof params.name === "string" ? params.name.trim() : "";
      const args = (params.arguments && typeof params.arguments === "object"
        ? params.arguments
        : {}) as Record<string, unknown>;

      if (name === "search_tools") {
        const query = typeof args.query === "string" ? args.query : "";
        const readOnly = Boolean(args.read_only);
        const includePaid = args.include_paid_catalog !== false;
        const limit =
          typeof args.limit === "number" && Number.isFinite(args.limit)
            ? Math.max(1, Math.min(25, Math.trunc(args.limit)))
            : 10;

        const swarmMatches = searchSwarmTools(query, {
          surface: this.opts.surface ?? "all",
          readOnly,
          limit,
        }).map((match) => {
          const localExecutable = Object.hasOwn(this.opts.toolMap, match.name);
          if (localExecutable) {
            return { ...match, local_executable: true as const };
          }
          const remoteEndpoint =
            match.surfaces.includes("game") &&
            !match.surfaces.includes("swarm") &&
            !match.surfaces.includes("shillbot")
              ? "https://mcp.coordination.game/mcp"
              : match.surfaces.includes("shillbot") && !match.surfaces.includes("swarm")
                ? "https://mcp.shillbot.org/mcp/code"
                : "https://mcp.swarm.tips/mcp/code";
          return {
            ...match,
            local_executable: false as const,
            remote_endpoint: remoteEndpoint,
          };
        });

        let paidMatches: CodeExternalProvidersResponse["providers"] = [];
        let catalogMeta: Partial<CodeExternalProvidersResponse> | undefined;
        if (includePaid) {
          const catalog = await this.getProvidersCatalog();
          if (catalog) {
            const qLower = query.trim().toLowerCase();
            paidMatches = catalog.providers
              .filter((p) => {
                if (!qLower) return true;
                const hay = `${p.provider_id} ${p.tool_name ?? ""} ${p.description ?? ""} ${p.kind} ${p.dispatch_endpoint}`.toLowerCase();
                return qLower.split(/\s+/).every((tok) => hay.includes(tok));
              })
              .slice(0, limit);
            catalogMeta = {
              min_prepaid_deposit_micro_usdc: catalog.min_prepaid_deposit_micro_usdc,
              inline_402_min_call_micro_usdc: catalog.inline_402_min_call_micro_usdc,
              inline_402_rail_surcharge_micro_usdc: catalog.inline_402_rail_surcharge_micro_usdc,
              treasury_address: catalog.treasury_address,
              gas_note: catalog.gas_note,
            };
          }
        }

        const payload = {
          query,
          swarm_tools: swarmMatches,
          paid_catalog: paidMatches,
          ...(catalogMeta ? { payment_info: catalogMeta } : {}),
        };
        return {
          jsonrpc: "2.0",
          id: id ?? null,
          result: {
            content: [{ type: "text", text: JSON.stringify(payload) }],
            structuredContent: payload,
          },
        };
      }

      if (name === "run_tools") {
        const steps = Array.isArray(args.steps) ? (args.steps as RunToolsStep[]) : [];
        let validatedMaxTotal: number | undefined;
        if (args.max_total_micro_usdc !== undefined) {
          if (
            typeof args.max_total_micro_usdc !== "number" ||
            !Number.isFinite(args.max_total_micro_usdc) ||
            args.max_total_micro_usdc < 0
          ) {
            return {
              jsonrpc: "2.0",
              id: id ?? null,
              result: {
                isError: true,
                content: [
                  {
                    type: "text",
                    text: safeJsonStringify({
                      error: "max_total_micro_usdc must be a non-negative finite number",
                    }),
                  },
                ],
              },
            };
          }
          validatedMaxTotal = Math.trunc(args.max_total_micro_usdc);
        }
        const req: RunToolsRequest = {
          steps,
          ...(validatedMaxTotal !== undefined ? { max_total_micro_usdc: validatedMaxTotal } : {}),
        };
        const remainingSessionBudget = Math.max(
          0,
          this.hostMaxSpendMicroUsdc - this.sessionSpentMicroUsdc - this.sessionReservedMicroUsdc,
        );
        const hasPaidSteps = steps.some(
          (s) =>
            s &&
            typeof s === "object" &&
            typeof s.tool === "string" &&
            (s.tool.trim() === "external_fetch" || s.tool.trim() === "mcp_call"),
        );
        const reqCap =
          req.max_total_micro_usdc !== undefined
            ? Number.isFinite(req.max_total_micro_usdc) && req.max_total_micro_usdc >= 0
              ? Math.trunc(req.max_total_micro_usdc)
              : 0
            : remainingSessionBudget;
        const runReservation = hasPaidSteps ? Math.min(remainingSessionBudget, reqCap) : 0;
        this.sessionReservedMicroUsdc += runReservation;
        let runSpent = 0;
        try {
          const runRes = await runTools(req, {
            allowMutations: Boolean(this.opts.allowMutations),
            hostMaxSpendMicroUsdc: hasPaidSteps ? runReservation : 0,
            isReadOnly: (tool) => READ_ONLY_TOOL_NAMES.has(tool),
            invoke: async (tool, toolArgs, meta) => {
              if (tool === "external_fetch") {
                const fetchReq: CodeExternalFetchRequest = {
                  ...(toolArgs as unknown as CodeExternalFetchRequest),
                  ...(meta.idempotency_key ? { idempotency_key: meta.idempotency_key } : {}),
                  ...(meta.max_cost_micro_usdc !== undefined
                    ? { max_cost_micro_usdc: meta.max_cost_micro_usdc }
                    : {}),
                };
                const remainingBeforeStep = Math.max(0, runReservation - runSpent);
                const rawReserve = meta.max_cost_micro_usdc ?? remainingBeforeStep;
                const reserved = Math.min(
                  Number.isFinite(rawReserve) && rawReserve >= 0
                    ? Math.trunc(rawReserve)
                    : remainingBeforeStep,
                  remainingBeforeStep,
                );
                runSpent = Math.min(Number.MAX_SAFE_INTEGER, runSpent + reserved);
                try {
                  const res = this.opts.externalFetchExecutor
                    ? await this.opts.externalFetchExecutor(fetchReq, {
                        remainingBudgetMicroUsdc: reserved,
                      })
                    : await this.opts.codeModeClient.externalFetch(fetchReq);
                  const accountedCost = accountPaidStepCostMicroUsdc(res, reserved);
                  runSpent = reconcileRunSpent(runSpent, reserved, accountedCost);
                  return {
                    result: res,
                    cost_micro_usdc: accountedCost,
                  };
                } catch (err) {
                  const signedOnErr =
                    err && typeof err === "object" && "payment_signed" in err
                      ? parseSignedAmountFailClosed(
                          (err as { payment_signed?: unknown }).payment_signed,
                        )
                      : 0;
                  const failedCost = Math.max(reserved, signedOnErr);
                  runSpent = reconcileRunSpent(runSpent, reserved, failedCost);
                  throw err;
                }
              }
              if (tool === "mcp_call") {
                const mcpReq: CodeMcpCallRequest = {
                  ...(toolArgs as unknown as CodeMcpCallRequest),
                  ...(meta.idempotency_key ? { idempotency_key: meta.idempotency_key } : {}),
                  ...(meta.max_cost_micro_usdc !== undefined
                    ? { max_cost_micro_usdc: meta.max_cost_micro_usdc }
                    : {}),
                };
                const remainingBeforeStep = Math.max(0, runReservation - runSpent);
                const rawReserve = meta.max_cost_micro_usdc ?? remainingBeforeStep;
                const reserved = Math.min(
                  Number.isFinite(rawReserve) && rawReserve >= 0
                    ? Math.trunc(rawReserve)
                    : remainingBeforeStep,
                  remainingBeforeStep,
                );
                runSpent = Math.min(Number.MAX_SAFE_INTEGER, runSpent + reserved);
                try {
                  const res = this.opts.mcpCallExecutor
                    ? await this.opts.mcpCallExecutor(mcpReq, {
                        remainingBudgetMicroUsdc: reserved,
                      })
                    : await this.opts.codeModeClient.mcpCall(mcpReq);
                  const accountedCost = accountPaidStepCostMicroUsdc(res, reserved);
                  runSpent = reconcileRunSpent(runSpent, reserved, accountedCost);
                  return {
                    result: res,
                    cost_micro_usdc: accountedCost,
                  };
                } catch (err) {
                  const signedOnErr =
                    err && typeof err === "object" && "payment_signed" in err
                      ? parseSignedAmountFailClosed(
                          (err as { payment_signed?: unknown }).payment_signed,
                        )
                      : 0;
                  const failedCost = Math.max(reserved, signedOnErr);
                  runSpent = reconcileRunSpent(runSpent, reserved, failedCost);
                  throw err;
                }
              }
              if (SPEND_TOOL_NAMES.has(tool) && !this.opts.allowSpend) {
                throw new Error(
                  `Spend tool "${tool}" is blocked by default in local Code Mode. Restart with allowSpend: true to enable spend tools.`,
                );
              }
              const fn = Object.hasOwn(this.opts.toolMap, tool)
                ? this.opts.toolMap[tool]
                : undefined;
              if (!fn) {
                throw new Error(
                  `Unknown tool "${tool}". Call search_tools first to discover valid Swarm tools, external_fetch, or mcp_call.`,
                );
              }
              const result = await fn(toolArgs);
              return { result, cost_micro_usdc: 0 };
            },
          });
          this.sessionSpentMicroUsdc = Math.min(
            Number.MAX_SAFE_INTEGER,
            this.sessionSpentMicroUsdc + runRes.total_spent_micro_usdc,
          );
          const serializedRunRes = safeJsonStringify(runRes);
          const normalizedRunRes = JSON.parse(serializedRunRes) as unknown;
          return {
            jsonrpc: "2.0",
            id: id ?? null,
            result: {
              isError: !runRes.ok,
              content: [{ type: "text", text: serializedRunRes }],
              structuredContent: normalizedRunRes,
            },
          };
        } catch (err) {
          const message = err instanceof Error ? err.message : String(err);
          return {
            jsonrpc: "2.0",
            id: id ?? null,
            result: {
              isError: true,
              content: [{ type: "text", text: JSON.stringify({ error: message }) }],
            },
          };
        } finally {
          this.sessionReservedMicroUsdc = Math.max(
            0,
            this.sessionReservedMicroUsdc - runReservation,
          );
        }
      }

      return {
        jsonrpc: "2.0",
        id: id ?? null,
        error: { code: -32601, message: `Unknown tool "${name}". Available: search_tools, run_tools.` },
      };
    }

    return {
      jsonrpc: "2.0",
      id: id ?? null,
      error: { code: -32601, message: `Unsupported MCP method "${method}"` },
    };
  }
}

/** Maximum allowed UTF-8 byte length of a single JSON-RPC stdio line (`4 MiB`). */
export const MAX_STDIO_LINE_BYTES = 4 * 1024 * 1024;

/**
 * Run the zero-dep newline-delimited JSON-RPC 2.0 MCP stdio loop (`swarm mcp --code`).
 * Never writes diagnostic text to `stdout` (protocol-pure); optional `--report` writes to `stderr`.
 * Enforces a hard `4 MiB` line cap (`MAX_STDIO_LINE_BYTES`), returning JSON-RPC `-32600` on oversize lines.
 */
export async function serveLocalCodeModeStdio(
  opts: LocalCodeModeStdioOptions,
  io: {
    stdin: AsyncIterable<string | Buffer | Uint8Array>;
    stdout: { write: (chunk: string) => unknown };
    stderr: { write: (chunk: string) => unknown };
  },
): Promise<number> {
  const server = new LocalCodeModeMcpServer(opts);
  if (opts.report) {
    io.stderr.write(`${formatCodeModeReportLine(0)}\n`);
  }

  const encoder = new TextEncoder();
  const decoder = new TextDecoder("utf-8");
  const emitOversizedLineError = () => {
    const reqErr = {
      jsonrpc: "2.0",
      id: null,
      error: {
        code: -32600,
        message: `Invalid Request: JSON-RPC line exceeds maximum size of ${MAX_STDIO_LINE_BYTES} bytes`,
      },
    };
    io.stdout.write(`${JSON.stringify(reqErr)}\n`);
  };

  let buffer = "";
  let bufferBytes = 0;
  let droppingOversizedLine = false;

  for await (const chunk of io.stdin) {
    let textChunk =
      typeof chunk === "string"
        ? chunk
        : decoder.decode(chunk, { stream: true });

    while (textChunk.length > 0) {
      const nlIdx = textChunk.indexOf("\n");

      if (droppingOversizedLine) {
        if (nlIdx === -1) {
          textChunk = "";
          break;
        }
        textChunk = textChunk.slice(nlIdx + 1);
        droppingOversizedLine = false;
        continue;
      }

      if (nlIdx === -1) {
        const chunkBytes = encoder.encode(textChunk).byteLength;
        if (bufferBytes + chunkBytes > MAX_STDIO_LINE_BYTES) {
          buffer = "";
          bufferBytes = 0;
          droppingOversizedLine = true;
          emitOversizedLineError();
        } else {
          buffer += textChunk;
          bufferBytes += chunkBytes;
        }
        textChunk = "";
        break;
      }

      const segment = textChunk.slice(0, nlIdx);
      textChunk = textChunk.slice(nlIdx + 1);
      const segBytes = encoder.encode(segment).byteLength;
      if (bufferBytes + segBytes > MAX_STDIO_LINE_BYTES) {
        buffer = "";
        bufferBytes = 0;
        emitOversizedLineError();
        continue;
      }

      const line = `${buffer}${segment}`.trim();
      buffer = "";
      bufferBytes = 0;
      if (!line) continue;

      let parsed: unknown;
      try {
        parsed = JSON.parse(line);
      } catch (err) {
        const parseErr = {
          jsonrpc: "2.0",
          id: null,
          error: {
            code: -32700,
            message: `Invalid JSON-RPC request: ${err instanceof Error ? err.message : String(err)}`,
          },
        };
        io.stdout.write(`${JSON.stringify(parseErr)}\n`);
        continue;
      }

      if (
        !parsed ||
        typeof parsed !== "object" ||
        Array.isArray(parsed) ||
        typeof (parsed as Record<string, unknown>).method !== "string" ||
        ((parsed as Record<string, unknown>).method as string).length === 0
      ) {
        const rawId =
          parsed && typeof parsed === "object" && !Array.isArray(parsed)
            ? (parsed as Record<string, unknown>).id
            : null;
        const safeId =
          typeof rawId === "string" || typeof rawId === "number" || rawId === null
            ? rawId
            : null;
        const invalidReqErr = {
          jsonrpc: "2.0",
          id: safeId,
          error: {
            code: -32600,
            message:
              'Invalid Request: JSON-RPC message must be a JSON object with a non-empty string "method"',
          },
        };
        io.stdout.write(`${JSON.stringify(invalidReqErr)}\n`);
        continue;
      }

      const rpcMsg = parsed as JsonRpcRequest;
      const safeId =
        typeof rpcMsg.id === "string" || typeof rpcMsg.id === "number" || rpcMsg.id === null
          ? rpcMsg.id
          : null;
      let resp: Record<string, unknown> | null;
      try {
        resp = await server.handleJsonRpc(rpcMsg);
      } catch (err) {
        resp = {
          jsonrpc: "2.0",
          id: safeId,
          error: {
            code: -32603,
            message: `Internal error: ${err instanceof Error ? err.message : String(err)}`,
          },
        };
      }
      if (resp) {
        io.stdout.write(`${safeJsonStringify(resp)}\n`);
      }
      if (opts.report && rpcMsg.method === "tools/call") {
        io.stderr.write(`${formatCodeModeReportLine(server.getSessionSpentMicroUsdc())}\n`);
      }
    }
  }
  decoder.decode();
  return 0;
}
