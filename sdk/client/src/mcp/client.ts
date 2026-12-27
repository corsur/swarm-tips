import { SwarmClientError } from "../errors.js";
import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import {
  DEFAULT_MAX_HTTP_RESPONSE_BYTES,
  readBoundedText,
  safeFetch,
  type FetchLike,
} from "../http.js";
import type { TokenProvider } from "../auth/token-manager.js";
import { CLIENT_VERSION } from "../version.js";

const MAX_MCP_RESPONSE_BYTES = DEFAULT_MAX_HTTP_RESPONSE_BYTES; // 16 MiB
const MAX_MCP_PROFILE_BYTES = 64;
const MCP_PROFILE_PATTERN = /^[a-z]+(,[a-z]+){0,4}$/;

export interface McpHttpClientOptions {
  /** Base MCP URL (e.g. `https://mcp.swarm.tips` or `https://mcp.shillbot.org`). */
  url?: string;
  /**
   * Optional Wave 2 stateless MCP profile selector (e.g. `"earn"`, `"networks"`,
   * `"core,earn"`, `"all"`). Routes requests to `${url}/mcp/p/${encodeURIComponent(profile)}`.
   */
  profile?: string;
  /** Canonical Bearer JWT provider (e.g. `() => tokenManager.getToken()`). */
  getToken?: TokenProvider;
  /** Optional custom fetch implementation (for tests or Cloud Run IAM transports). */
  fetch?: FetchLike;
  /** Optional extra headers sent with every JSON-RPC call. */
  headers?: Record<string, string>;
}

interface JsonRpcResponse {
  jsonrpc?: string;
  id?: number | string | null;
  result?: {
    isError?: boolean;
    content?: Array<{ type?: string; text?: string }>;
    structuredContent?: unknown;
    tools?: Array<{ name: string; description?: string; inputSchema?: unknown }>;
  };
  error?: {
    code?: number;
    message?: string;
    data?: unknown;
  };
}

function parseJsonOrSse(raw: string): JsonRpcResponse {
  const trimmed = raw.trim();
  if (!trimmed) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation: "mcp.call",
      message: "Empty response body from MCP server",
    });
  }
  if (trimmed.startsWith("{")) {
    try {
      return JSON.parse(trimmed) as JsonRpcResponse;
    } catch (err) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation: "mcp.call",
        message: `Invalid JSON response from MCP server: ${err instanceof Error ? err.message : String(err)}`,
        cause: err,
      });
    }
  }
  let lastData: string | null = null;
  for (const line of trimmed.split(/\r?\n/)) {
    if (line.startsWith("data:")) {
      const payload = line.slice(5).trim();
      if (payload && payload !== "[DONE]") lastData = payload;
    }
  }
  if (!lastData) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation: "mcp.call",
      message: `Unparseable MCP SSE response: ${trimmed.slice(0, 200)}`,
    });
  }
  try {
    return JSON.parse(lastData) as JsonRpcResponse;
  } catch (err) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation: "mcp.call",
      message: `Invalid JSON in MCP SSE data frame: ${err instanceof Error ? err.message : String(err)}`,
      cause: err,
    });
  }
}

/**
 * Pure-HTTP canonical Bearer-JWT MCP JSON-RPC / Streamable-HTTP client.
 *
 * Enforces both HTTP status checks (`res.ok`) and MCP `result.isError === true`
 * checks so tool rejections never pass silently as successful JSON objects.
 */
export class McpHttpClient {
  private readonly baseUrl: string;
  private readonly endpointUrl: string;
  private readonly getToken?: TokenProvider;
  private readonly fetchImpl?: FetchLike;
  private readonly extraHeaders: Record<string, string>;
  private sessionId: string | null = null;
  private nextId = 1;

  constructor(opts: McpHttpClientOptions = {}) {
    this.baseUrl = (opts.url ?? PLATFORM_CONSTANTS.hosts.mcp_swarm).replace(/\/+$/, "");
    if (opts.profile !== undefined) {
      const profile = opts.profile;
      if (
        typeof profile !== "string" ||
        profile.length === 0 ||
        profile.length > MAX_MCP_PROFILE_BYTES ||
        !MCP_PROFILE_PATTERN.test(profile)
      ) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "mcp.constructor",
          message:
            `Invalid MCP profile "${String(profile)}": must be 1..5 comma-separated lowercase ASCII [a-z] tokens (<= ${MAX_MCP_PROFILE_BYTES} bytes), e.g. "earn", "networks", "core,earn", or "all".`,
        });
      }
      this.endpointUrl = `${this.baseUrl}/mcp/p/${encodeURIComponent(profile)}`;
    } else {
      this.endpointUrl = `${this.baseUrl}/mcp`;
    }
    this.getToken = opts.getToken;
    this.fetchImpl = opts.fetch;
    this.extraHeaders = opts.headers ?? {};
  }

  get currentSessionId(): string | null {
    return this.sessionId;
  }

  private async buildHeaders(): Promise<Record<string, string>> {
    const hdrs = new Headers({
      "content-type": "application/json",
      accept: "application/json, text/event-stream",
    });
    for (const [key, value] of Object.entries(this.extraHeaders)) {
      hdrs.set(key, value);
    }
    if (this.sessionId) {
      hdrs.set("mcp-session-id", this.sessionId);
    }
    if (this.getToken) {
      const token =
        typeof this.getToken === "function" ? await this.getToken() : this.getToken;
      if (token) hdrs.set("authorization", `Bearer ${token}`);
    }
    const out: Record<string, string> = {};
    hdrs.forEach((value, key) => {
      out[key] = value;
    });
    return out;
  }

  private async request(method: string, params: Record<string, unknown>): Promise<JsonRpcResponse> {
    const id = this.nextId++;
    const operation = `mcp.${method}`;
    const headers = await this.buildHeaders();

    const res = await safeFetch(
      this.endpointUrl,
      {
        method: "POST",
        headers,
        body: JSON.stringify({ jsonrpc: "2.0", id, method, params }),
      },
      { fetch: this.fetchImpl, operation },
    );
    const newSid = res.headers.get("mcp-session-id");
    if (newSid) this.sessionId = newSid;

    const raw = await readBoundedText(res, MAX_MCP_RESPONSE_BYTES, operation);
    if (!res.ok) {
      throw new SwarmClientError({
        code: res.status === 401 || res.status === 403 ? "AUTH_REQUIRED" : "HTTP_ERROR",
        operation,
        status: res.status,
        message: `MCP HTTP ${res.status}: ${raw.slice(0, 400)}`,
        retryable: res.status === 429 || res.status >= 500,
      });
    }

    const rpc = parseJsonOrSse(raw);
    if (rpc.error) {
      const codeNum = rpc.error.code ?? -32000;
      const errMsg = rpc.error.message ?? "MCP JSON-RPC error";
      const dataObj =
        rpc.error.data && typeof rpc.error.data === "object"
          ? (rpc.error.data as Record<string, unknown>)
          : undefined;
      const errorCode =
        typeof dataObj?.error === "string"
          ? dataObj.error
          : typeof dataObj?.reason === "string"
          ? dataObj.reason
          : typeof dataObj?.error_code === "string"
          ? dataObj.error_code
          : undefined;
      const recovery = typeof dataObj?.recovery === "string" ? dataObj.recovery : undefined;
      throw new SwarmClientError({
        code: codeNum === -32602 ? "INVALID_ARGUMENT" : "HTTP_ERROR",
        operation: `mcp.${method}`,
        message: `MCP error ${codeNum}: ${errMsg}`,
        errorCode,
        recovery,
        cause: rpc.error.data,
        retryable: codeNum === -32001,
      });
    }
    return rpc;
  }

  async initialize(
    clientInfo = { name: "@swarm-tips/client", version: CLIENT_VERSION },
  ): Promise<string | null> {
    await this.request("initialize", {
      protocolVersion: "2025-03-26",
      capabilities: {},
      clientInfo,
    });
    const headers = await this.buildHeaders();
    const res = await safeFetch(
      this.endpointUrl,
      {
        method: "POST",
        headers,
        body: JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }),
      },
      { fetch: this.fetchImpl, operation: "mcp.notifications/initialized" },
    );
    await res.body?.cancel?.().catch(() => undefined);
    return this.sessionId;
  }

  async listTools(): Promise<Array<{ name: string; description?: string; inputSchema?: unknown }>> {
    const rpc = await this.request("tools/list", {});
    return rpc.result?.tools ?? [];
  }

  async callTool<T = Record<string, unknown>>(
    name: string,
    args: Record<string, unknown> = {},
  ): Promise<T> {
    const rpc = await this.request("tools/call", { name, arguments: args });
    const result = rpc.result;
    const text = result?.content?.map((c) => c.text ?? "").join("\n") ?? "";
    if (result?.isError) {
      let parsed: unknown = text;
      try {
        parsed = JSON.parse(text);
      } catch {
        // non-JSON tool error text
      }
      const obj =
        parsed && typeof parsed === "object" ? (parsed as Record<string, unknown>) : undefined;
      const errorCode =
        typeof obj?.error === "string"
          ? obj.error
          : typeof obj?.reason === "string"
          ? obj.reason
          : typeof obj?.error_code === "string"
          ? obj.error_code
          : undefined;
      const recovery = typeof obj?.recovery === "string" ? obj.recovery : undefined;
      throw new SwarmClientError({
        code: "HTTP_ERROR",
        operation: `mcp.tools/call:${name}`,
        message: `MCP tool '${name}' returned isError: ${text.slice(0, 500)}`,
        errorCode,
        recovery,
        cause: parsed,
        retryable: obj?.retryable === true,
      });
    }
    if (!text.trim()) {
      return (result?.structuredContent ?? {}) as T;
    }
    try {
      return JSON.parse(text) as T;
    } catch {
      return { text } as unknown as T;
    }
  }
}
