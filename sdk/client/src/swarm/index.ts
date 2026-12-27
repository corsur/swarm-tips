import {
  DEFAULT_MAX_HTTP_RESPONSE_BYTES,
  HttpClient,
  readBoundedText,
  safeFetch,
  type FetchLike,
} from "../http.js";
import { CLIENT_VERSION } from "../version.js";

export {
  SwarmClientError,
  type SwarmClientErrorCode,
  type SwarmClientErrorOptions,
} from "../errors.js";

export {
  DEFAULT_GROK_MODEL,
  OUR_WALLETS_SOL,
  PLATFORM_CONSTANTS,
  SUPPORT_MAILBOX_SOL,
  TREASURY_WALLET_SOL,
  type PlatformConstants,
  type PlatformModelCatalogEntry,
  type PlatformProtocolConstants,
} from "../generated/platform-constants.js";

export interface AgentJob {
  source: string;
  source_id: string;
  source_url: string;
  title: string;
  description: string;
  category: string;
  vertical?: string;
  tags: string[];
  reward_amount: string;
  reward_token: string;
  reward_chain: string;
  reward_usd_estimate?: number;
  payment_model: string;
  escrow: boolean;
  posted_at: string;
  deadline?: string | null;
  status: string;
  claims_remaining?: number | null;
  required_capabilities?: string[];
  client_address?: string;
  poster_wallet?: string;
  platform?: number;
  lean_policy?: number;
  open_competition?: boolean;
  poster_reputation?: {
    eigentrust_score: number;
    trust_score: number;
    tier: string;
    rank?: number;
    settlements_received: number;
    bug_bounties_received: number;
  } | null;
  how_to_start?: string;
  indexed_at: string;
  slots_open?: number;
}

export interface RankingSignals {
  bm25_score: number;
  final_score: number;
  quality_prior: number;
  source_count: number;
  github_stars: number | null;
  npm_weekly_downloads: number | null;
  upstream_quality_score: number | null;
  llm_confidence: number | null;
}
export interface SearchHit {
  name: string;
  title: string | null;
  description: string | null;
  endpoint: string | null;
  transport: string | null;
  github_repo: string | null;
  npm_package: string | null;
  category: string | null;
  currencies: string[];
  provenance: string;
  ranking_signals: RankingSignals;
}
export interface EigenTrustRecord {
  wallet: string;
  eigentrust_score: number;
  rank: number;
  rank_normalized: number;
  is_anchor?: boolean;
  settlements_received: number;
  settlements_paid: number;
  bug_bounties_received?: number;
  counterparty_count: number;
  computed_at: string;
  newest_edge_settled_at?: string | null;
}
export interface AgentReputation {
  wallet: string;
  web_position: number | null;
  extensions_received: number;
  has_standing: boolean;
  eigentrust?: EigenTrustRecord | null;
}
export interface ExtensionVouchItem {
  extender: string;
  recipient: string;
  bond_lamports: number;
}
export interface ExtensionsListResponse {
  extensions: ExtensionVouchItem[];
  count: number;
}
export interface RelatedServerRemote {
  type: string;
  url: string;
}
export interface RelatedServerEntry {
  name: string;
  title: string;
  description: string;
  category: string;
  remotes: RelatedServerRemote[];
  session_setup: string;
}
export interface RelatedServersDirectory {
  server: string;
  current_endpoint: string;
  related_servers: RelatedServerEntry[];
  directory_kind: string;
  guidance: string;
}

export interface SwarmClientOptions {
  baseUrl: string;
  fetch?: FetchLike;
}

type RpcEnvelope = { result?: { tools?: unknown[] } };
function parseRpc(body: string): RpcEnvelope | null {
  const trimmed = body.trimStart();
  if (trimmed.startsWith("{")) {
    try { return JSON.parse(trimmed) as RpcEnvelope; } catch { return null; }
  }
  for (const line of body.split("\n")) {
    const value = line.trim();
    if (!value.startsWith("data:")) continue;
    try { return JSON.parse(value.slice(5).trim()) as RpcEnvelope; } catch { /* continue */ }
  }
  return null;
}

export class SwarmClient {
  readonly http: HttpClient;
  private readonly fetchImpl?: FetchLike;
  readonly baseUrl: string;

  constructor(options: SwarmClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/$/, "");
    this.fetchImpl = options.fetch;
    this.http = new HttpClient(options);
  }

  async listings(): Promise<AgentJob[]> { return this.http.get<AgentJob[]>("/internal/listings"); }
  async search(
    query: string,
    limitOrOpts: number | { limit?: number; liveOnly?: boolean } = 30,
  ): Promise<{ results: SearchHit[]; corpus_size: number }> {
    const opts =
      typeof limitOrOpts === "number"
        ? { limit: limitOrOpts, liveOnly: undefined }
        : limitOrOpts;
    const limit = opts.limit ?? 30;
    const params = new URLSearchParams();
    if (query) params.set("query", query);
    params.set("limit", String(limit));
    if (opts.liveOnly) params.set("live_only", "true");
    return this.http.get(`/internal/mcp/search?${params.toString()}`);
  }
  async earningCandidates<T = unknown>(limit?: number): Promise<T> {
    const qs = limit !== undefined ? `?limit=${encodeURIComponent(String(limit))}` : "";
    return this.http.get<T>(`/internal/mcp/earning-candidates${qs}`);
  }
  reputation(wallet: string, network = "mainnet") {
    if (!wallet) return Promise.reject(new TypeError("wallet is required"));
    return this.http.get<AgentReputation>(`/internal/agent-reputation?wallet=${encodeURIComponent(wallet)}&network=${encodeURIComponent(network)}`);
  }
  async leaderboard(limit = 25): Promise<EigenTrustRecord[]> {
    const body = await this.http.get<{ agents?: EigenTrustRecord[] }>(`/internal/reputation/leaderboard?limit=${encodeURIComponent(String(limit))}`);
    return body.agents ?? [];
  }
  async extensions(
    opts: { extender?: string; recipient?: string; network?: "mainnet" | "devnet" | string } = {},
  ): Promise<ExtensionsListResponse> {
    const params = new URLSearchParams();
    if (opts.extender) params.set("extender", opts.extender);
    if (opts.recipient) params.set("recipient", opts.recipient);
    if (opts.network) params.set("network", opts.network);
    const qs = params.toString();
    return this.http.get<ExtensionsListResponse>(`/v1/extensions${qs ? `?${qs}` : ""}`);
  }
  async relatedServers(): Promise<RelatedServersDirectory> {
    return this.http.get<RelatedServersDirectory>("/related-servers");
  }

  private async fetchToolCountFromEndpoint(
    endpointPath: string,
  ): Promise<{ count: number | null; fallbackEligible: boolean }> {
    const headers = { "Content-Type": "application/json", Accept: "application/json, text/event-stream" };
    const url = `${this.baseUrl}${endpointPath}`;
    try {
      const init = await safeFetch(
        url,
        {
          method: "POST",
          headers,
          body: JSON.stringify({
            jsonrpc: "2.0",
            id: 1,
            method: "initialize",
            params: {
              protocolVersion: "2025-03-26",
              capabilities: {},
              clientInfo: { name: "swarm-client", version: CLIENT_VERSION },
            },
          }),
        },
        { fetch: this.fetchImpl, operation: "swarm.toolCount.initialize" },
      );
      if (!init.ok) {
        const status = init.status;
        await init.body?.cancel?.().catch(() => undefined);
        return { count: null, fallbackEligible: status === 404 || status === 400 };
      }
      const session = init.headers.get("mcp-session-id");
      await init.body?.cancel?.().catch(() => undefined);
      if (!session) return { count: null, fallbackEligible: false };
      const sessionHeaders = { ...headers, "mcp-session-id": session };
      const notif = await safeFetch(
        url,
        {
          method: "POST",
          headers: sessionHeaders,
          body: JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }),
        },
        { fetch: this.fetchImpl, operation: "swarm.toolCount.initialized" },
      );
      await notif.body?.cancel?.().catch(() => undefined);
      const listed = await safeFetch(
        url,
        {
          method: "POST",
          headers: sessionHeaders,
          body: JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }),
        },
        { fetch: this.fetchImpl, operation: "swarm.toolCount.list" },
      );
      if (!listed.ok) {
        const status = listed.status;
        await listed.body?.cancel?.().catch(() => undefined);
        return { count: null, fallbackEligible: status === 404 || status === 400 };
      }
      const text = await readBoundedText(listed, DEFAULT_MAX_HTTP_RESPONSE_BYTES, "swarm.toolCount.list");
      const tools = parseRpc(text)?.result?.tools;
      return {
        count: Array.isArray(tools) && tools.length ? tools.length : null,
        fallbackEligible: false,
      };
    } catch {
      return { count: null, fallbackEligible: false };
    }
  }

  async toolCount(): Promise<number | null> {
    const full = await this.fetchToolCountFromEndpoint("/mcp/p/all");
    if (full.count !== null || !full.fallbackEligible) {
      return full.count;
    }
    const fallback = await this.fetchToolCountFromEndpoint("/mcp");
    return fallback.count;
  }
}
