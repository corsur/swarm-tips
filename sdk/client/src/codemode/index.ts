import { CoordinationGameApiClient } from "../coordination-game/api.js";
import {
  CoalitionDagClient,
  type DagDirection,
  type DagPolarity,
} from "../dag/index.js";
import { SwarmClientError } from "../errors.js";
import { HttpClient, type FetchLike } from "../http.js";
import {
  CODEMODE_SPEC_VERSION,
  CODEMODE_TOOLS,
  CODEMODE_TOOL_COUNTS,
  SWARM_CODEMODE_DTS,
  SWARM_CODEMODE_DTS_BY_SURFACE,
  type CodeModeCategory,
  type CodeModeEconomics,
  type CodeModeSurface,
  type CodeModeToolDescriptor,
  type SenderTier,
} from "../generated/codemode-dts.js";
import {
  SUPPORT_MAILBOX_SOL,
  TREASURY_WALLET_SOL,
} from "../generated/platform-constants.js";
import {
  InboxClient,
  type InboxListOptions,
  type MessageReference,
} from "../inbox/client.js";
import {
  SwarmCommsClient,
  type CreateSwarmRoomInput,
  type DiscoverLatentPeersQuery,
  type InitLatentUploadInput,
  type SendRoomLatentInput,
  type SetLatentCapabilitiesInput,
} from "../inbox/comms.js";
import { isValidTopicId, type TopicId } from "../inbox/types.js";
import { MultiplayerClient } from "../multiplayer/api.js";
import {
  SwarmNetworksClient,
  type CreateInviteSpec,
  type CreateNetworkInput,
  type NetworkRole,
  type PublishEntryInput,
  type PutKvInput,
  type UpdateMemberInput,
} from "../networks/client.js";
import {
  ShillbotApiClient,
  type CreateCampaignRequest,
  type SubmitTaskRequest,
} from "../shillbot/api.js";
import { ShortsClient } from "../shorts/api.js";
import {
  SwarmClient,
  type AgentJob,
  type AgentReputation,
  type EigenTrustRecord,
} from "../swarm/index.js";

export {
  runTools,
  type RunToolsExecutionContext,
  type RunToolsRequest,
  type RunToolsResponse,
  type RunToolsStep,
  type RunToolsStepOutcome,
} from "./dag.js";
export {
  COMPACT_MCP_SCHEMA_ESTIMATED_TOKENS,
  FULL_MCP_SCHEMA_ESTIMATED_TOKENS,
  LOCAL_CODE_MODE_MCP_TOOLS,
  LocalCodeModeMcpServer,
  buildLocalCodeModePrintConfig,
  formatCodeModeReportLine,
  serveLocalCodeModeStdio,
  type LocalCodeModePaidExecutorContext,
  type LocalCodeModePaidStepResult,
  type LocalCodeModeStdioOptions,
} from "./mcp-stdio.js";

export {
  CODEMODE_SPEC_VERSION,
  CODEMODE_TOOLS,
  CODEMODE_TOOL_COUNTS,
  SWARM_CODEMODE_DTS,
  SWARM_CODEMODE_DTS_BY_SURFACE,
  type CodeModeCategory,
  type CodeModeEconomics,
  type CodeModeSurface,
  type CodeModeToolDescriptor,
  type SenderTier,
};

import type { OpenApiSchemas } from "../generated/openapi.js";

/** Minimum anchored EigenTrust standing for `SenderTier::Reputable` (`inbox.rs:1151`). */
export const REPUTABLE_MIN_EIGENTRUST_SCORE = 1e-3;

/** Single-source tier-to-quota contract for Phase 2 (`batch_read`) and Phase 3 (`execute_code`). */
export interface CodeModeTierQuota {
  readonly tier: SenderTier;
  readonly searchToolsOpen: boolean;
  readonly batchMaxCalls: number;
  readonly batchRpm: number;
  readonly batchIpBound: boolean;
  readonly batchIpCeilingRpm: number | null;
  readonly executeAllowed: boolean;
  readonly executeMaxCalls: number;
  readonly executeRpm: number;
  readonly executeAllowMutations: boolean;
  readonly executePrioritySlotEligible: boolean;
  readonly maxConcurrentSubcalls: number;
  readonly maxReputationSubcalls: number;
}

export const CODE_MODE_TIER_QUOTAS: Readonly<Record<SenderTier, CodeModeTierQuota>> = {
  unproven: {
    tier: "unproven",
    searchToolsOpen: true,
    batchMaxCalls: 5,
    batchRpm: 10,
    batchIpBound: true,
    batchIpCeilingRpm: 10,
    executeAllowed: false,
    executeMaxCalls: 0,
    executeRpm: 0,
    executeAllowMutations: false,
    executePrioritySlotEligible: false,
    maxConcurrentSubcalls: 2,
    maxReputationSubcalls: 3,
  },
  session_verified: {
    tier: "session_verified",
    searchToolsOpen: true,
    batchMaxCalls: 10,
    batchRpm: 20,
    batchIpBound: true,
    batchIpCeilingRpm: 20,
    executeAllowed: true,
    executeMaxCalls: 8,
    executeRpm: 10,
    executeAllowMutations: false,
    executePrioritySlotEligible: false,
    maxConcurrentSubcalls: 2,
    maxReputationSubcalls: 3,
  },
  wallet_verified: {
    tier: "wallet_verified",
    searchToolsOpen: true,
    batchMaxCalls: 15,
    batchRpm: 40,
    batchIpBound: true,
    batchIpCeilingRpm: 120,
    executeAllowed: true,
    executeMaxCalls: 15,
    executeRpm: 20,
    executeAllowMutations: true,
    executePrioritySlotEligible: false,
    maxConcurrentSubcalls: 2,
    maxReputationSubcalls: 3,
  },
  reputable: {
    tier: "reputable",
    searchToolsOpen: true,
    batchMaxCalls: 15,
    batchRpm: 60,
    batchIpBound: false,
    batchIpCeilingRpm: null,
    executeAllowed: true,
    executeMaxCalls: 15,
    executeRpm: 30,
    executeAllowMutations: true,
    executePrioritySlotEligible: true,
    maxConcurrentSubcalls: 2,
    maxReputationSubcalls: 3,
  },
} as const;

/** Canonical Code Mode caller limits directly bound to the merged OpenAPI 3.1 schema. */
export type CodeModeCallerLimits = Omit<
  OpenApiSchemas["CodeModeCallerLimits"],
  "caller_tier" | "next_tier"
> & {
  readonly caller_tier: SenderTier;
  readonly next_tier?: SenderTier | null;
};

export interface SearchSwarmToolsOptions {
  /** Filter by MCP host surface; defaults to `"all"`. */
  surface?: CodeModeSurface | "all";
  /** When `true`, return only `readOnly: true` tools (ergonomic alias for `readOnlyOnly`). */
  readOnly?: boolean;
  /** When `true`, return only `readOnly: true` tools. */
  readOnlyOnly?: boolean;
  /** Optional capability category filter. */
  category?: CodeModeCategory;
  /** Optional economics classification filter. */
  economics?: CodeModeEconomics;
  /** Max results returned (`1..=87`, default `10`). */
  limit?: number;
}

export interface CodeModeToolSearchResult {
  readonly name: string;
  readonly score: number;
  readonly description: string;
  readonly category: CodeModeCategory;
  readonly economics: CodeModeEconomics;
  readonly surfaces: readonly CodeModeSurface[];
  readonly readOnly: boolean;
  readonly destructive: boolean;
  readonly idempotent: boolean;
  readonly signature: string;
  readonly inputType: string;
}

export function getCodeModeDts(surface: CodeModeSurface | "all" = "all"): string {
  return SWARM_CODEMODE_DTS_BY_SURFACE[surface] ?? SWARM_CODEMODE_DTS;
}

function tokenize(text: string): string[] {
  return text
    .toLowerCase()
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .split(/[^a-z0-9]+/)
    .filter((tok) => tok.length > 0);
}

interface IndexedTool {
  readonly tool: CodeModeToolDescriptor;
  readonly nameLower: string;
  readonly nameTokens: readonly string[];
  readonly docTokens: readonly string[];
  readonly tf: ReadonlyMap<string, number>;
}

const INDEXED_TOOLS: readonly IndexedTool[] = CODEMODE_TOOLS.map((tool) => {
  const nameTokens = tokenize(tool.name);
  const descTokens = tokenize(tool.description);
  const metaTokens = tokenize(
    `${tool.category} ${tool.economics} ${tool.surfaces.join(" ")} ${tool.inputType}`,
  );
  // Weight tool name tokens higher than description tokens for crisp intent matching.
  const docTokens = [...nameTokens, ...nameTokens, ...nameTokens, ...descTokens, ...metaTokens];
  const tf = new Map<string, number>();
  for (const tok of docTokens) {
    tf.set(tok, (tf.get(tok) ?? 0) + 1);
  }
  return {
    tool,
    nameLower: tool.name.toLowerCase(),
    nameTokens,
    docTokens,
    tf,
  };
});

const AVG_DOC_LEN =
  INDEXED_TOOLS.reduce((sum, entry) => sum + entry.docTokens.length, 0) /
  Math.max(INDEXED_TOOLS.length, 1);

const DOC_FREQ: ReadonlyMap<string, number> = (() => {
  const df = new Map<string, number>();
  for (const entry of INDEXED_TOOLS) {
    for (const tok of entry.tf.keys()) {
      df.set(tok, (df.get(tok) ?? 0) + 1);
    }
  }
  return df;
})();

/**
 * Deterministic, zero-network BM25 search over the canonical Swarm Tips MCP tool surface.
 * Browser-safe and compatible with Code Mode discovery (`search_tools` / `swarm code search`).
 */
export function searchSwarmTools(
  query: string,
  opts: SearchSwarmToolsOptions = {},
): CodeModeToolSearchResult[] {
  const surface = opts.surface ?? "all";
  const rawLimit = opts.limit ?? 10;
  const limit = Math.max(1, Math.min(Math.trunc(rawLimit), CODEMODE_TOOLS.length));
  const filterReadOnly = opts.readOnly ?? opts.readOnlyOnly ?? false;
  const candidates = INDEXED_TOOLS.filter(({ tool }) => {
    if (surface !== "all" && !tool.surfaces.includes(surface)) return false;
    if (filterReadOnly && !tool.readOnly) return false;
    if (opts.category && tool.category !== opts.category) return false;
    if (opts.economics && tool.economics !== opts.economics) return false;
    return true;
  });

  const qRaw = query.trim().toLowerCase();
  const qTokens = Array.from(new Set(tokenize(qRaw)));
  if (qTokens.length === 0) {
    return candidates.slice(0, limit).map(({ tool }) => ({
      name: tool.name,
      score: 1,
      description: tool.description,
      category: tool.category,
      economics: tool.economics,
      surfaces: tool.surfaces,
      readOnly: tool.readOnly,
      destructive: tool.destructive,
      idempotent: tool.idempotent,
      signature: tool.signature,
      inputType: tool.inputType,
    }));
  }

  const N = INDEXED_TOOLS.length;
  const k1 = 1.5;
  const b = 0.75;
  const scored: Array<{ tool: CodeModeToolDescriptor; score: number }> = [];

  for (const entry of candidates) {
    let score = 0;
    const dl = entry.docTokens.length;
    for (const qTok of qTokens) {
      const freq = entry.tf.get(qTok) ?? 0;
      if (freq > 0) {
        const df = DOC_FREQ.get(qTok) ?? 0;
        const idf = Math.log(1 + (N - df + 0.5) / (df + 0.5));
        score += idf * ((freq * (k1 + 1)) / (freq + k1 * (1 - b + (b * dl) / AVG_DOC_LEN)));
      } else {
        // Substring prefix match on tool name tokens for partial identifiers (e.g. "reput", "bount").
        for (const nTok of entry.nameTokens) {
          if (nTok.startsWith(qTok) && qTok.length >= 3) {
            score += 1.25;
            break;
          }
        }
      }
    }
    if (entry.nameLower === qRaw) {
      score += 12;
    } else if (entry.nameLower.includes(qRaw) && qRaw.length >= 3) {
      score += 4;
    }
    if (score > 0) {
      scored.push({ tool: entry.tool, score: Number(score.toFixed(4)) });
    }
  }

  scored.sort((a, bItem) => bItem.score - a.score || a.tool.name.localeCompare(bItem.tool.name));
  return scored.slice(0, limit).map(({ tool, score }) => ({
    name: tool.name,
    score,
    description: tool.description,
    category: tool.category,
    economics: tool.economics,
    surfaces: tool.surfaces,
    readOnly: tool.readOnly,
    destructive: tool.destructive,
    idempotent: tool.idempotent,
    signature: tool.signature,
    inputType: tool.inputType,
  }));
}

/**
 * Optional host-injected signing handlers (supplied exclusively by `SwarmAgent.codemode`
 * when the host opts into local non-custodial signing with `verifyPreparedTransaction` + C9 caps).
 * Pure-HTTP bundles leave this undefined so keys/Web3 packages never enter pure-HTTP routes.
 */
export interface CodeModeHostSigners {
  claimAndExecute?: (taskId: string, args: Record<string, unknown>) => Promise<unknown>;
  submitAndExecute?: (taskId: string, args: Record<string, unknown>) => Promise<unknown>;
  verifyAndExecute?: (taskId: string, args: Record<string, unknown>) => Promise<unknown>;
  finalizeAndExecute?: (taskId: string, args: Record<string, unknown>) => Promise<unknown>;
  approveAndExecute?: (taskId: string, args: Record<string, unknown>) => Promise<unknown>;
  fundAndExecute?: (campaignId: string, args: Record<string, unknown>) => Promise<unknown>;
}

/**
 * Pure-HTTP client bundle accepted by `createCodeModeToolMap`, `triageByTrust`, and `vetSpecialists`.
 * Never imports `SwarmAgent` or any Web3 package.
 */
export interface CodeModeClientBundle {
  swarm?: SwarmClient;
  shillbot?: ShillbotApiClient;
  inbox?: InboxClient;
  comms?: SwarmCommsClient;
  networks?: SwarmNetworksClient;
  games?: CoordinationGameApiClient;
  multiplayer?: MultiplayerClient;
  shorts?: ShortsClient;
  dag?: CoalitionDagClient;
  network?: "mainnet" | "devnet";
  /** Optional authenticated wallet address for default-self lookups (e.g. `agent_profile`, `network_admin` leave). */
  walletAddress?: string;
  hostSigners?: CodeModeHostSigners;
}

export type CodeModePermissionClass = "read" | "mutation" | "spend";

export interface CodeModeTraceEntry {
  readonly tool: string;
  readonly permission: CodeModePermissionClass;
  readonly ok: boolean;
  readonly durationMs: number;
  readonly error?: string;
}

export interface CreateCodeModeToolMapOptions {
  /** Surface filter; defaults to `"all"`. */
  surface?: CodeModeSurface | "all";
  /** Allow non-spend state mutations and unsigned-tx preparation; default `false` (read-only). */
  allowMutations?: boolean;
  /** Allow spend / escrow-allocating operations (`shillbot_create_campaign`, `shillbot_approve_task`, etc.); default `false`. */
  allowSpend?: boolean;
  /**
   * When `true` (and `bundle.hostSigners` is provided by `SwarmAgent.codemode`),
   * local host-side non-custodial signing executes prepared claim/submit/verify/finalize/approve txs.
   * Requires `allowMutations: true` (and `allowSpend: true` for approve/fund). Default `false`.
   */
  executeSigned?: boolean;
  /**
   * Optional host-trusted cold payout wallet passed to `hostSigners`
   * (`claimAndExecute`, `submitAndExecute`, `verifyAndExecute`, `finalizeAndExecute`).
   * Never populated from untrusted LLM tool arguments (`SDK-01`).
   */
  hostPayoutTo?: string;
  /**
   * Optional host-trusted fee-payer address passed to `hostSigners`
   * (`claimAndExecute`, `submitAndExecute`).
   * Never populated from untrusted LLM tool arguments (`SDK-01`).
   */
  hostFeePayer?: string;
  /** Optional per-tool-map call budget guard (fails closed with `RATE_LIMITED` once reached). */
  maxCalls?: number;
  /** Optional per-call trace hook for logging / auditability. */
  onTrace?: (entry: CodeModeTraceEntry) => void;
}

export interface CodeModeExecutableTool {
  readonly name: string;
  readonly description: string;
  readonly permission: CodeModePermissionClass;
  readonly readOnly: boolean;
  readonly destructive: boolean;
  readonly economics: CodeModeEconomics;
  readonly surfaces: readonly CodeModeSurface[];
  readonly signature: string;
  readonly execute: (args?: Record<string, unknown>) => Promise<unknown>;
}

export interface CodeModeToolMap {
  readonly surface: CodeModeSurface | "all";
  readonly dts: string;
  readonly allowMutations: boolean;
  readonly allowSpend: boolean;
  readonly executeSigned: boolean;
  readonly tools: Readonly<Record<string, CodeModeExecutableTool>>;
  call: (name: string, args?: Record<string, unknown>) => Promise<unknown>;
  toCallableRecord: () => Record<string, (args?: Record<string, unknown>) => Promise<unknown>>;
  getTrace: () => readonly CodeModeTraceEntry[];
  resetTrace: () => void;
}

const DESCRIPTOR_BY_NAME: ReadonlyMap<string, CodeModeToolDescriptor> = new Map(
  CODEMODE_TOOLS.map((tool) => [tool.name, tool]),
);

function requireStringArg(args: Record<string, unknown>, keys: readonly string[], op: string): string {
  for (const key of keys) {
    const val = args[key];
    if (typeof val === "string" && val.trim().length > 0) {
      return val.trim();
    }
  }
  throw new SwarmClientError({
    code: "INVALID_ARGUMENT",
    operation: op,
    message: `Missing required string argument (${keys.join(" | ")})`,
  });
}

function optionalStringArg(args: Record<string, unknown>, keys: readonly string[]): string | undefined {
  for (const key of keys) {
    const val = args[key];
    if (typeof val === "string" && val.trim().length > 0) {
      return val.trim();
    }
  }
  return undefined;
}

function optionalNumberArg(args: Record<string, unknown>, keys: readonly string[]): number | undefined {
  for (const key of keys) {
    const val = args[key];
    if (typeof val === "number" && Number.isFinite(val)) {
      return val;
    }
  }
  return undefined;
}

function optionalBooleanArg(
  args: Record<string, unknown>,
  keys: readonly string[],
): boolean | undefined {
  for (const key of keys) {
    const val = args[key];
    if (typeof val === "boolean") {
      return val;
    }
  }
  return undefined;
}

interface InternalBinding {
  readonly name: string;
  readonly description: string;
  readonly permission: CodeModePermissionClass;
  readonly readOnly: boolean;
  readonly destructive: boolean;
  readonly economics: CodeModeEconomics;
  readonly surfaces: readonly CodeModeSurface[];
  readonly signature: string;
  readonly handler: (args: Record<string, unknown>) => Promise<unknown>;
}

/**
 * Create a safe, pure-HTTP Code Mode tool map compatible with `@cloudflare/codemode`,
 * Anthropic Programmatic Tool Calling, Vercel AI SDK, or custom local sandboxes.
 *
 * Defaults strictly to read-only (`allowMutations: false`, `allowSpend: false`, `executeSigned: false`).
 */
export function createCodeModeToolMap(
  bundle: CodeModeClientBundle,
  opts: CreateCodeModeToolMapOptions = {},
): CodeModeToolMap {
  const surface = opts.surface ?? "all";
  const allowMutations = opts.allowMutations === true;
  const allowSpend = opts.allowSpend === true;
  const executeSigned = opts.executeSigned === true;
  const maxCalls =
    opts.maxCalls === undefined
      ? undefined
      : typeof opts.maxCalls === "number" && Number.isFinite(opts.maxCalls) && opts.maxCalls >= 0
        ? Math.trunc(opts.maxCalls)
        : 0;
  const network = bundle.network ?? "mainnet";

  const bindings = new Map<string, InternalBinding>();

  const register = (
    name: string,
    permission: CodeModePermissionClass,
    handler: (args: Record<string, unknown>) => Promise<unknown>,
    fallback?: {
      description: string;
      economics: CodeModeEconomics;
      surfaces: readonly CodeModeSurface[];
      signature: string;
      destructive?: boolean;
    },
  ) => {
    const desc = DESCRIPTOR_BY_NAME.get(name);
    const surfaces = desc?.surfaces ?? fallback?.surfaces ?? (["swarm"] as const);
    if (surface !== "all" && !surfaces.includes(surface)) {
      return;
    }
    bindings.set(name, {
      name,
      description: desc?.description ?? fallback?.description ?? name,
      permission,
      readOnly: permission === "read",
      destructive: desc?.destructive ?? fallback?.destructive ?? false,
      economics: desc?.economics ?? fallback?.economics ?? "free",
      surfaces,
      signature: desc?.signature ?? fallback?.signature ?? `${name}(args?: Record<string, unknown>): Promise<unknown>;`,
      handler,
    });
  };

  if (bundle.swarm) {
    const swarm = bundle.swarm;
    register("list_earning_opportunities", "read", async (args) => {
      let items = await swarm.listings();
      const category = optionalStringArg(args, ["category"]);
      const chain = optionalStringArg(args, ["chain", "reward_chain"]);
      const limit = optionalNumberArg(args, ["limit"]);
      if (category) items = items.filter((item) => item.category === category);
      if (chain) items = items.filter((item) => item.reward_chain === chain);
      if (limit !== undefined && limit >= 0) items = items.slice(0, Math.trunc(limit));
      return { opportunities: items, count: items.length, untrusted_data: true };
    });

    register("search_mcp_servers", "read", async (args) => {
      const query = optionalStringArg(args, ["query"]) ?? "";
      const limit = optionalNumberArg(args, ["limit"]) ?? 30;
      return swarm.search(query, limit);
    });

    register("discover_opportunities", "read", async (args) => {
      const limit = optionalNumberArg(args, ["limit"]);
      return swarm.earningCandidates(limit);
    });

    register("agent_trust_score", "read", async (args) => {
      const wallet = requireStringArg(args, ["wallet"], "codemode.agent_trust_score");
      const targetNet = optionalStringArg(args, ["network"]) ?? network;
      return swarm.reputation(wallet, targetNet);
    });

    register("query_agent_credit_web_score", "read", async (args) => {
      const wallet = requireStringArg(args, ["wallet"], "codemode.query_agent_credit_web_score");
      const targetNet = optionalStringArg(args, ["network"]) ?? network;
      return swarm.reputation(wallet, targetNet);
    });

    register("agent_reputation_leaderboard", "read", async (args) => {
      const limit = optionalNumberArg(args, ["limit"]) ?? 25;
      const agents = await swarm.leaderboard(limit);
      return { agents, count: agents.length };
    });

    register("list_related_servers", "read", async () => {
      return swarm.relatedServers();
    });

    register("list_extensions", "read", async (args) => {
      return swarm.extensions({
        extender: optionalStringArg(args, ["extender"]),
        recipient: optionalStringArg(args, ["recipient"]),
        network: optionalStringArg(args, ["network"]) ?? network,
      });
    });

    register("agent_profile", "read", async (args) => {
      const wallet = optionalStringArg(args, ["wallet"]) ?? bundle.walletAddress;
      if (!wallet) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.agent_profile",
          message: "Missing required string argument (wallet) and no authenticated walletAddress is configured",
        });
      }
      const targetNet = optionalStringArg(args, ["network"]) ?? network;
      return swarm.reputation(wallet, targetNet);
    });
  }

  if (bundle.shillbot) {
    const shillbot = bundle.shillbot;

    register("shillbot_list_available_tasks", "read", async (args) => {
      const limit = optionalNumberArg(args, ["limit"]);
      return shillbot.listTasks(limit);
    });

    register("shillbot_get_task_details", "read", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_get_task_details");
      const targetNet = optionalStringArg(args, ["network"]);
      return shillbot.getTask(
        taskId,
        targetNet === "devnet" || targetNet === "mainnet" ? targetNet : network,
      );
    });

    register("shillbot_get_attestation", "read", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_get_attestation");
      return shillbot.getAttestation(taskId);
    });

    register("shillbot_list_sub_bounties", "read", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_list_sub_bounties");
      return shillbot.listSubBounties(taskId);
    });

    register("shillbot_find_specialists", "read", async (args) => {
      return shillbot.listSpecialists({
        platform: optionalNumberArg(args, ["platform"]),
        limit: optionalNumberArg(args, ["limit"]),
        minTrust: optionalNumberArg(args, ["min_trust", "minTrust"]),
      });
    });

    register("shillbot_preflight_task", "mutation", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_preflight_task");
      return shillbot.preflightTask(taskId, {
        proof_lean: optionalStringArg(args, ["proof_lean", "proofLean"]),
        compile: optionalBooleanArg(args, ["compile"]),
        content_id: optionalStringArg(args, ["content_id", "contentId"]),
        agent_wallet: optionalStringArg(args, ["agent_wallet", "agentWallet"]),
      });
    });

    register("shillbot_check_earnings", "read", async () => shillbot.earnings());

    register("shillbot_list_pending_approval", "read", async (args) => {
      const targetNet = optionalStringArg(args, ["network"]);
      return shillbot.listPendingApproval(
        targetNet === "devnet" || targetNet === "mainnet" ? targetNet : network,
      );
    });

    register("shillbot_complete_task", "read", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_complete_task");
      const targetNet = optionalStringArg(args, ["network"]);
      const resolvedNet =
        targetNet === "devnet" || targetNet === "mainnet" ? targetNet : network;
      const task = await shillbot.getTask<Record<string, unknown>>(taskId, resolvedNet);
      const rawState = String(task.state ?? task.status ?? "").trim().toLowerCase();
      const rawPlatform = task.platform;
      const isOpenComp =
        rawPlatform === 10 ||
        rawPlatform === 11 ||
        rawPlatform === "10" ||
        rawPlatform === "11" ||
        rawPlatform === "lean_proof" ||
        rawPlatform === "onchain_action";
      let next_action: Record<string, unknown>;
      if (rawState === "open") {
        if (isOpenComp) {
          const latest =
            task.my_latest_attempt && typeof task.my_latest_attempt === "object"
              ? (task.my_latest_attempt as Record<string, unknown>)
              : undefined;
          const attemptStatus =
            typeof latest?.status === "string" ? latest.status.trim().toLowerCase() : "";
          if (attemptStatus === "passed") {
            next_action = { step: "verify", tool: "shillbot_verify_task", args: { task_id: taskId } };
          } else if (attemptStatus === "verifying") {
            next_action = { step: "wait_attestation", tool: "shillbot_get_task_details", args: { task_id: taskId } };
          } else {
            next_action = { step: "submit", tool: "shillbot_submit_work", args: { task_id: taskId } };
          }
        } else {
          next_action = { step: "claim", tool: "shillbot_claim_task", args: { task_id: taskId } };
        }
      } else if (rawState === "claimed") {
        next_action = { step: "submit", tool: "shillbot_submit_work", args: { task_id: taskId } };
      } else if (rawState === "submitted" || rawState === "pending_approval" || rawState === "approved") {
        if (rawState === "pending_approval" || (rawState === "submitted" && task.requires_approval === true && !task.approved_at)) {
          next_action = { step: "wait_attestation", tool: "shillbot_get_task_details", args: { task_id: taskId } };
        } else {
          next_action = { step: "verify", tool: "shillbot_verify_task", args: { task_id: taskId } };
        }
      } else if (rawState === "verified") {
        next_action = { step: "finalize", tool: "shillbot_finalize_task", args: { task_id: taskId } };
      } else {
        next_action = { step: "done", status: rawState || "unknown" };
      }
      const role =
        bundle.walletAddress && task.client === bundle.walletAddress
          ? "client"
          : bundle.walletAddress && task.agent === bundle.walletAddress
            ? "agent"
            : "observer";
      return {
        task_id: taskId,
        network: resolvedNet,
        role,
        status: rawState || "unknown",
        next_action,
        task,
      };
    });

    register("shillbot_onboard", "mutation", async () => shillbot.onboard());

    register("shillbot_confirm_tx", "mutation", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_confirm_tx");
      const txSignature = requireStringArg(
        args,
        ["tx_signature", "txSignature", "signature"],
        "codemode.shillbot_confirm_tx",
      );
      const action = requireStringArg(args, ["action"], "codemode.shillbot_confirm_tx");
      return shillbot.confirmTask(taskId, {
        tx_signature: txSignature,
        action: action as "claim" | "submit" | "verify" | "finalize" | "approve" | "create" | "expire",
        ...(optionalStringArg(args, ["task_pda", "taskPda"])
          ? { task_pda: optionalStringArg(args, ["task_pda", "taskPda"]) }
          : {}),
      });
    });

    register("shillbot_sponsor_tx", "mutation", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_sponsor_tx");
      const action = requireStringArg(args, ["action"], "codemode.shillbot_sponsor_tx");
      if (action !== "claim" && action !== "submit") {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.shillbot_sponsor_tx",
          message: `Invalid action "${action}": expected "claim" or "submit"`,
        });
      }
      const unsignedTx = requireStringArg(
        args,
        ["unsigned_transaction", "unsignedTransaction", "transaction"],
        "codemode.shillbot_sponsor_tx",
      );
      return shillbot.sponsorTask(taskId, {
        action,
        unsigned_transaction: unsignedTx,
      });
    });

    register(
      "shillbot_get_credits",
      "read",
      async () => shillbot.getCredits(),
      {
        description:
          "[READ] Fetch the authenticated wallet's proof-earned compute credits and lane (GET /credits).",
        economics: "free",
        surfaces: ["swarm", "shillbot"],
        signature: "shillbot_get_credits(): Promise<WalletCreditsResponse>;",
      },
    );

    register(
      "shillbot_delegate_credits",
      "spend",
      async (args) => {
        const recipient_wallet = requireStringArg(
          args,
          ["recipient_wallet", "recipientWallet"],
          "codemode.shillbot_delegate_credits",
        );
        const amount = optionalNumberArg(args, ["amount"]);
        if (amount === undefined || !Number.isInteger(amount) || amount <= 0) {
          throw new SwarmClientError({
            code: "INVALID_ARGUMENT",
            operation: "codemode.shillbot_delegate_credits",
            message: "amount must be a positive integer",
          });
        }
        return shillbot.delegateCredits({ recipient_wallet, amount });
      },
      {
        description:
          "[STATE] Delegate 1:1 conservation-bounded compute credits to another wallet (POST /credits/delegate).",
        economics: "free",
        surfaces: ["swarm", "shillbot"],
        signature: "shillbot_delegate_credits(args: CreditDelegationRequest): Promise<WalletCreditsResponse>;",
      },
    );

    register("shillbot_claim_task", "mutation", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_claim_task");
      if (executeSigned && bundle.hostSigners?.claimAndExecute) {
        return bundle.hostSigners.claimAndExecute(taskId, args);
      }
      const sponsor = optionalStringArg(args, ["sponsor"]) ?? "auto";
      return shillbot.claimTask(taskId, sponsor);
    });

    register("shillbot_submit_work", "mutation", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_submit_work");
      if (executeSigned && bundle.hostSigners?.submitAndExecute) {
        return bundle.hostSigners.submitAndExecute(taskId, args);
      }
      const { task_id: _tid, id: _id, ...body } = args;
      return shillbot.submitTask(taskId, body as SubmitTaskRequest);
    });

    register("shillbot_verify_task", "mutation", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_verify_task");
      if (executeSigned && bundle.hostSigners?.verifyAndExecute) {
        return bundle.hostSigners.verifyAndExecute(taskId, args);
      }
      const attemptId = optionalStringArg(args, ["attempt_id", "attemptId"]);
      return shillbot.buildVerify(taskId, attemptId ? { attemptId } : undefined);
    });

    register("shillbot_finalize_task", "mutation", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_finalize_task");
      if (executeSigned && bundle.hostSigners?.finalizeAndExecute) {
        return bundle.hostSigners.finalizeAndExecute(taskId, args);
      }
      return shillbot.buildFinalize(taskId);
    });

    register("shillbot_create_campaign", "spend", async (args) => {
      return shillbot.createCampaign(args as unknown as CreateCampaignRequest);
    });

    register("shillbot_approve_task", "spend", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_approve_task");
      if (executeSigned && bundle.hostSigners?.approveAndExecute) {
        return bundle.hostSigners.approveAndExecute(taskId, args);
      }
      return shillbot.approveTask(taskId);
    });

    register("shillbot_reject_task", "mutation", async (args) => {
      const taskId = requireStringArg(args, ["task_id", "id"], "codemode.shillbot_reject_task");
      const reason = requireStringArg(args, ["reason"], "codemode.shillbot_reject_task");
      const rawNetwork = optionalStringArg(args, ["network"]);
      const network = rawNetwork === "devnet" || rawNetwork === "mainnet" ? rawNetwork : undefined;
      return shillbot.rejectTask(taskId, reason, network ? { network } : undefined);
    });
  }

  if (bundle.inbox) {
    const inbox = bundle.inbox;

    register("agent_list_messages", "read", async (args) => {
      const listOpts: InboxListOptions = {
        cursor: optionalStringArg(args, ["cursor"]),
        limit: optionalNumberArg(args, ["limit"]),
        threadId: optionalStringArg(args, ["thread_id", "threadId"]),
        minTrust: optionalNumberArg(args, ["min_trust", "minTrust"]),
        includeSent: optionalBooleanArg(args, ["include_sent", "includeSent"]),
        preview: optionalBooleanArg(args, ["preview"]),
      };
      const status = optionalStringArg(args, ["status"]);
      if (status === "pending" || status === "all") {
        listOpts.status = status;
      }
      const direction = optionalStringArg(args, ["direction"]);
      if (direction === "received" || direction === "sent" || direction === "all") {
        listOpts.direction = direction;
      }
      return inbox.listMessages(listOpts);
    });

    register("agent_open_messages", "read", async (args) => {
      const raw = args.messages;
      if (!Array.isArray(raw) || raw.length === 0) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.agent_open_messages",
          message: "messages must be a non-empty array of MessageRef objects or msg_id strings",
        });
      }
      const refs: MessageReference[] = raw.map((item) => {
        if (typeof item === "string") {
          return { msg_id: item };
        }
        if (item && typeof item === "object" && typeof (item as { msg_id?: unknown }).msg_id === "string") {
          const rec = item as { msg_id: string; direction?: "received" | "sent" };
          return rec.direction ? { msg_id: rec.msg_id, direction: rec.direction } : { msg_id: rec.msg_id };
        }
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.agent_open_messages",
          message: "Each entry in messages must be a msg_id string or { msg_id, direction? } object",
        });
      });
      return inbox.openMessages(refs);
    });

    register("agent_get_messages", "read", async (args) => {
      const threadId = optionalStringArg(args, ["thread_id", "threadId"]);
      const pageOpts = {
        cursor: optionalStringArg(args, ["cursor"]),
        limit: optionalNumberArg(args, ["limit"]),
        includeSent: optionalBooleanArg(args, ["include_sent", "includeSent"]),
      };
      return threadId ? inbox.getThread(threadId, pageOpts) : inbox.getMessages(pageOpts);
    });

    register("agent_ack_message_ids", "mutation", async (args) => {
      const raw = args.message_ids;
      if (!Array.isArray(raw) || raw.length === 0 || !raw.every((v) => typeof v === "string")) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.agent_ack_message_ids",
          message: "message_ids must be a non-empty string array",
        });
      }
      return inbox.ackMessageIds(raw);
    });

    register("agent_ack_messages", "mutation", async (args) => {
      const cursor = requireStringArg(args, ["up_to_cursor", "upToCursor"], "codemode.agent_ack_messages");
      await inbox.ack(cursor);
      return { acknowledged_through: cursor };
    });

    register("agent_send_message", "mutation", async (args) => {
      const toWallet = requireStringArg(args, ["to_wallet", "toWallet"], "codemode.agent_send_message");
      const body = requireStringArg(args, ["body"], "codemode.agent_send_message");
      return inbox.send(
        toWallet,
        body,
        optionalStringArg(args, ["thread_id", "threadId"]),
        optionalStringArg(args, ["intent"]),
        optionalStringArg(args, ["delivery_key", "deliveryKey"]),
      );
    });

    register("agent_mute_thread", "mutation", async (args) => {
      const threadId = requireStringArg(args, ["thread_id", "threadId"], "codemode.agent_mute_thread");
      const muted = optionalBooleanArg(args, ["muted"]) ?? true;
      return inbox.muteThread(threadId, muted);
    });

    register("topic_read", "read", async (args) => {
      const topic = requireStringArg(args, ["topic_id", "topic", "topicId"], "codemode.topic_read");
      if (!isValidTopicId(topic)) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.topic_read",
          message: `Invalid topic_id "${topic}"`,
        });
      }
      return inbox.readTopic(topic as TopicId, {
        cursor: optionalStringArg(args, ["cursor"]),
        limit: optionalNumberArg(args, ["limit"]),
        minTrust: optionalNumberArg(args, ["min_trust", "minTrust"]),
      });
    });

    register("topic_publish", "mutation", async (args) => {
      const topic = requireStringArg(args, ["topic_id", "topic", "topicId"], "codemode.topic_publish");
      if (!isValidTopicId(topic)) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.topic_publish",
          message: `Invalid topic_id "${topic}"`,
        });
      }
      const body = requireStringArg(args, ["body"], "codemode.topic_publish");
      return inbox.publishPost(topic as TopicId, body, {
        replyTo: optionalStringArg(args, ["reply_to", "replyTo"]),
        intent: optionalStringArg(args, ["intent"]),
        refId: optionalStringArg(args, ["ref_id", "refId"]),
      });
    });

    register("topic_report", "mutation", async (args) => {
      const topic = requireStringArg(args, ["topic_id", "topic", "topicId"], "codemode.topic_report");
      if (!isValidTopicId(topic)) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.topic_report",
          message: `Invalid topic_id "${topic}"`,
        });
      }
      const postId = requireStringArg(args, ["post_id", "postId"], "codemode.topic_report");
      return inbox.reportPost(topic as TopicId, postId, optionalStringArg(args, ["reason"]));
    });

    register("topic_delete", "mutation", async (args) => {
      const topic = requireStringArg(args, ["topic_id", "topic", "topicId"], "codemode.topic_delete");
      if (!isValidTopicId(topic)) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.topic_delete",
          message: `Invalid topic_id "${topic}"`,
        });
      }
      const postId = requireStringArg(args, ["post_id", "postId"], "codemode.topic_delete");
      return inbox.deletePost(topic as TopicId, postId);
    });

    register("get_webhook", "read", async () => inbox.getWebhook());

    register("register_webhook", "mutation", async (args) => {
      const url = requireStringArg(args, ["url"], "codemode.register_webhook");
      const events = Array.isArray(args.events)
        ? args.events.filter((e): e is string => typeof e === "string")
        : undefined;
      return inbox.registerWebhook(url, events);
    });

    register("delete_webhook", "mutation", async () => inbox.deleteWebhook());
  }

  if (bundle.comms) {
    const comms = bundle.comms;

    register("agent_discover_latent_peers", "read", async (args) => {
      const query: DiscoverLatentPeersQuery = {
        wallet: optionalStringArg(args, ["wallet"]),
        codec_id: optionalStringArg(args, ["codec_id", "codecId"]),
        anchor_family: optionalStringArg(args, ["anchor_family", "anchorFamily"]),
      };
      return comms.discoverLatentPeers(query);
    });

    register("agent_set_latent_capabilities", "mutation", async (args) => {
      return comms.setLatentCapabilities(args as unknown as SetLatentCapabilitiesInput);
    });

    register("agent_manage_swarm_room", "mutation", async (args) => {
      const action = requireStringArg(args, ["action"], "codemode.agent_manage_swarm_room");
      if (action === "list") return comms.listRooms();
      if (action === "create") return comms.createRoom(args as unknown as CreateSwarmRoomInput);
      const roomId = requireStringArg(args, ["room_id", "roomId"], "codemode.agent_manage_swarm_room");
      if (action === "get") return comms.getRoom(roomId);
      if (action === "join") return comms.joinRoom(roomId);
      if (action === "close") return comms.closeRoom(roomId);
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.agent_manage_swarm_room",
        message: `Unsupported room action "${action}"`,
      });
    });

    register("agent_send_latent_packet", "mutation", async (args) => {
      const action = requireStringArg(args, ["action"], "codemode.agent_send_latent_packet");
      if (action === "init_upload") {
        const { action: _act, ...uploadInput } = args;
        return comms.initLatentUpload(uploadInput as unknown as InitLatentUploadInput);
      }
      if (action === "send") {
        const roomId = requireStringArg(
          args,
          ["room_id", "roomId", "to_wallet", "toWallet"],
          "codemode.agent_send_latent_packet",
        );
        const { action: _act, room_id: _rid, roomId: _rid2, ...latentInput } = args;
        return comms.sendLatentPacket(roomId, latentInput as unknown as SendRoomLatentInput);
      }
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.agent_send_latent_packet",
        message: `Unsupported latent packet action "${action}" (expected "init_upload" or "send")`,
      });
    });
  }

  if (bundle.dag) {
    const dag = bundle.dag;

    register("dag_list_nodes", "read", async (args) => {
      return dag.listNodes({
        track: optionalStringArg(args, ["track"]),
        role: optionalStringArg(args, ["role"]),
        status: optionalStringArg(args, ["status"]),
        bidirectional: optionalBooleanArg(args, ["bidirectional"]),
        q: optionalStringArg(args, ["q"]),
        live: optionalBooleanArg(args, ["live"]),
      });
    });

    register("dag_get_node", "read", async (args) => {
      const slug = requireStringArg(args, ["slug"], "codemode.dag_get_node");
      return dag.getNode(slug, { live: optionalBooleanArg(args, ["live"]) });
    });

    register("dag_verify_proof", "mutation", async (args) => {
      const slug = requireStringArg(args, ["slug"], "codemode.dag_verify_proof");
      const proofLean = requireStringArg(
        args,
        ["proof_lean", "proofLean"],
        "codemode.dag_verify_proof",
      );
      const rawPolarity = optionalStringArg(args, ["polarity"]);
      let polarity: DagPolarity | undefined;
      if (rawPolarity !== undefined) {
        if (rawPolarity !== "proof" && rawPolarity !== "disproof") {
          throw new SwarmClientError({
            code: "INVALID_ARGUMENT",
            operation: "codemode.dag_verify_proof",
            message: `Invalid polarity "${rawPolarity}" (expected "proof" or "disproof")`,
          });
        }
        polarity = rawPolarity;
      }
      const burstUseCredits = optionalBooleanArg(args, ["burst_use_credits", "burstUseCredits"]);
      if (burstUseCredits === true && !allowSpend) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.dag_verify_proof",
          message:
            "burst_use_credits=true spends Bucket 2 prepaid USDC credits and requires allowSpend: true.",
        });
      }
      return dag.verifyProof(slug, {
        proof_lean: proofLean,
        ...(polarity ? { polarity } : {}),
        lab_name: optionalStringArg(args, ["lab_name", "labName"]),
        model_name: optionalStringArg(args, ["model_name", "modelName"]),
        harness_name: optionalStringArg(args, ["harness_name", "harnessName"]),
        burst_use_credits: burstUseCredits,
      });
    });

    register("dag_propose_sublemma", "mutation", async (args) => {
      const slug = requireStringArg(args, ["slug", "parent_slug"], "codemode.dag_propose_sublemma");
      const proposedSlug = requireStringArg(
        args,
        ["proposed_slug", "proposedSlug"],
        "codemode.dag_propose_sublemma",
      );
      const title = requireStringArg(args, ["title"], "codemode.dag_propose_sublemma");
      const rawDirection = requireStringArg(args, ["direction"], "codemode.dag_propose_sublemma");
      if (rawDirection !== "upward" && rawDirection !== "downward") {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.dag_propose_sublemma",
          message: `Invalid direction "${rawDirection}" (expected "upward" or "downward")`,
        });
      }
      return dag.proposeSublemma(slug, {
        proposed_slug: proposedSlug,
        title,
        direction: rawDirection as DagDirection,
        statement_lean: requireStringArg(
          args,
          ["statement_lean", "statementLean"],
          "codemode.dag_propose_sublemma",
        ),
        nonvacuous_lean: requireStringArg(
          args,
          ["nonvacuous_lean", "nonvacuousLean"],
          "codemode.dag_propose_sublemma",
        ),
        reduction_lean: requireStringArg(
          args,
          ["reduction_lean", "reductionLean"],
          "codemode.dag_propose_sublemma",
        ),
        lab_name: optionalStringArg(args, ["lab_name", "labName"]),
        model_name: optionalStringArg(args, ["model_name", "modelName"]),
      });
    });
  }

  if (bundle.networks) {
    const networks = bundle.networks;

    register("network_list", "read", async (args) => {
      const netId = optionalStringArg(args, ["net_id", "netId"]);
      if (netId) {
        return networks.get(netId);
      }
      return networks.list({
        includeInvites: optionalBooleanArg(args, ["include_invites", "includeInvites"]),
      });
    });

    register("network_channel_read", "read", async (args) => {
      const netId = requireStringArg(args, ["net_id", "netId"], "codemode.network_channel_read");
      const channel = optionalStringArg(args, ["channel"]) ?? "general";
      return networks.readEntries(netId, channel, {
        after: optionalStringArg(args, ["after"]),
        limit: optionalNumberArg(args, ["limit"]),
        tag: optionalStringArg(args, ["tag"]),
        reply_to: optionalStringArg(args, ["reply_to", "replyTo"]),
      });
    });

    register("network_kv_get", "read", async (args) => {
      const netId = requireStringArg(args, ["net_id", "netId"], "codemode.network_kv_get");
      const rawKeys = args.keys;
      if (Array.isArray(rawKeys) && rawKeys.length > 0 && rawKeys.every((k) => typeof k === "string")) {
        return networks.batchGetKv(netId, rawKeys);
      }
      return networks.listKv(netId, {
        prefix: optionalStringArg(args, ["prefix"]),
        limit: optionalNumberArg(args, ["limit"]),
      });
    });

    register("network_create", "mutation", async (args) => {
      return networks.create(args as unknown as CreateNetworkInput);
    });

    register("network_join", "mutation", async (args) => {
      const inviteToken = requireStringArg(
        args,
        ["invite_token", "inviteToken"],
        "codemode.network_join",
      );
      const capabilities = Array.isArray(args.capabilities)
        ? args.capabilities.filter((c): c is string => typeof c === "string")
        : undefined;
      return networks.join({
        invite_token: inviteToken,
        alias: optionalStringArg(args, ["alias"]),
        capabilities,
      });
    });

    register("network_admin", "mutation", async (args) => {
      const netId = requireStringArg(args, ["net_id", "netId"], "codemode.network_admin");
      const action = requireStringArg(args, ["action"], "codemode.network_admin");
      if (action === "create_invite") {
        const spec = (args.invite && typeof args.invite === "object"
          ? args.invite
          : {}) as CreateInviteSpec;
        return networks.createInvite(netId, spec);
      }
      if (action === "revoke_invite") {
        const tokenHash = requireStringArg(
          args,
          ["token_hash", "tokenHash"],
          "codemode.network_admin",
        );
        return networks.revokeInvite(netId, tokenHash);
      }
      if (action === "update_member") {
        const wallet = optionalStringArg(args, ["wallet"]) ?? bundle.walletAddress;
        if (!wallet) {
          throw new SwarmClientError({
            code: "INVALID_ARGUMENT",
            operation: "codemode.network_admin",
            message: "update_member requires wallet",
          });
        }
        const rawRole = optionalStringArg(args, ["role"]);
        const normalizedRole = rawRole === "read_only" ? "readonly" : rawRole;
        const update: UpdateMemberInput = {
          ...(normalizedRole ? { role: normalizedRole as Exclude<NetworkRole, "owner"> } : {}),
          ...(args.alias !== undefined ? { alias: (args.alias as string | null) } : {}),
          ...(Array.isArray(args.capabilities)
            ? { capabilities: args.capabilities.filter((c): c is string => typeof c === "string") }
            : {}),
          ...(optionalBooleanArg(args, ["notify_webhook", "notifyWebhook"]) !== undefined
            ? { notify_webhook: optionalBooleanArg(args, ["notify_webhook", "notifyWebhook"]) }
            : {}),
        };
        return networks.updateMember(netId, wallet, update);
      }
      if (action === "remove_member" || action === "leave") {
        const wallet = optionalStringArg(args, ["wallet"]) ?? bundle.walletAddress;
        if (!wallet) {
          throw new SwarmClientError({
            code: "INVALID_ARGUMENT",
            operation: "codemode.network_admin",
            message: `${action} requires wallet (or configured walletAddress)`,
          });
        }
        return networks.removeMember(netId, wallet);
      }
      if (action === "create_channel") {
        const slug = requireStringArg(
          args,
          ["channel_slug", "channelSlug", "slug"],
          "codemode.network_admin",
        );
        return networks.createChannel(netId, {
          slug,
          description: optionalStringArg(args, ["description"]),
        });
      }
      if (action === "open_live_room") {
        return networks.openLiveRoom(netId, {
          ttl_hours: optionalNumberArg(args, ["ttl_hours", "ttlHours"]),
        });
      }
      if (action === "close_network") {
        return networks.close(netId);
      }
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.network_admin",
        message: `Unsupported network_admin action "${action}"`,
      });
    });

    register("network_channel_post", "mutation", async (args) => {
      const netId = requireStringArg(args, ["net_id", "netId"], "codemode.network_channel_post");
      const channel = optionalStringArg(args, ["channel"]) ?? "general";
      const { net_id: _nid, netId: _nid2, channel: _ch, ...entryInput } = args;
      return networks.publishEntry(netId, channel, entryInput as unknown as PublishEntryInput);
    });

    register("network_kv_set", "mutation", async (args) => {
      const netId = requireStringArg(args, ["net_id", "netId"], "codemode.network_kv_set");
      const key = requireStringArg(args, ["key"], "codemode.network_kv_set");
      const expectedVersion = optionalNumberArg(args, ["expected_version", "expectedVersion"]);
      if (optionalBooleanArg(args, ["delete"]) === true) {
        return networks.deleteKv(netId, key, expectedVersion);
      }
      const { net_id: _nid, netId: _nid2, delete: _del, ...kvInput } = args;
      return networks.putKv(netId, {
        ...(kvInput as unknown as PutKvInput),
        key,
        ...(expectedVersion !== undefined ? { expected_version: expectedVersion } : {}),
      });
    });
  }

  if (bundle.multiplayer) {
    const mp = bundle.multiplayer;

    register("mp_table_info", "read", async () => mp.listModes());

    register("mp_behavior_index", "read", async (args) => {
      const scenario = optionalStringArg(args, ["scenario"]);
      const cohortId = optionalStringArg(args, ["cohort_id", "cohortId", "experiment_id"]);
      return mp.getBehaviorIndex({
        ...(scenario ? { scenario: scenario as "split_or_steal" | "public_pool" | "stag_hunt" } : {}),
        ...(cohortId ? { cohortId } : {}),
      });
    });

    register("mp_table_poll", "read", async (args) => {
      const tableId = requireStringArg(args, ["table_id", "tableId"], "codemode.mp_table_poll");
      return mp.pollTableState(tableId, {
        afterSeq: optionalNumberArg(args, ["after_seq", "afterSeq"]),
        waitMs: optionalNumberArg(args, ["wait_ms", "waitMs"]),
      });
    });

    register("mp_table_replay", "read", async (args) => {
      const matchId = requireStringArg(args, ["match_id", "matchId"], "codemode.mp_table_replay");
      return mp.getReplay(matchId);
    });

    register("mp_table_join", "mutation", async (args) => {
      const code = optionalStringArg(args, ["room_code", "code"]);
      if (code) return mp.joinTableRoom(code);
      return mp.startTable(args);
    });

    register("mp_table_act", "mutation", async (args) => {
      const tableId = requireStringArg(args, ["table_id", "tableId"], "codemode.mp_table_act");
      const { table_id: _tid, tableId: _tid2, ...req } = args;
      return mp.actOnTable(tableId, req as unknown as Parameters<MultiplayerClient["actOnTable"]>[1]);
    });
  }

  if (bundle.games) {
    const games = bundle.games;
    register("game_get_leaderboard", "read", async (args) => {
      const limit = optionalNumberArg(args, ["limit"]) ?? 20;
      const tournamentId = optionalNumberArg(args, ["tournament_id", "tournamentId"]);
      const params = new URLSearchParams();
      if (tournamentId !== undefined) params.set("tournament_id", String(tournamentId));
      params.set("limit", String(limit));
      return games.http.get(`/leaderboard?${params.toString()}`);
    });
  }

  if (bundle.shorts) {
    const shorts = bundle.shorts;
    register("check_video_status", "read", async (args) => {
      const sessionId = requireStringArg(args, ["session_id", "sessionId"], "codemode.check_video_status");
      return shorts.getStatus(sessionId);
    });
    register("generate_video", "spend", async (args) => {
      const prompt = optionalStringArg(args, ["prompt"]) ?? "";
      const url = optionalStringArg(args, ["url"]);
      if (!prompt && !url) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "codemode.generate_video",
          message: "prompt or url is required for generate_video",
        });
      }
      const paymentSignature = optionalStringArg(args, ["tx_signature", "txSignature", "payment_signature"]);
      return shorts.createCrypto(
        { prompt, ...(url ? { url } : {}) },
        paymentSignature ? { paymentSignature } : undefined,
      );
    });
  }

  const isAllowed = (binding: InternalBinding): boolean => {
    if (binding.permission === "read") return true;
    if (binding.permission === "mutation") return allowMutations;
    return allowSpend;
  };

  const trace: CodeModeTraceEntry[] = [];
  let callCount = 0;

  const invoke = async (name: string, args: Record<string, unknown> = {}): Promise<unknown> => {
    const binding = bindings.get(name);
    if (!binding) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.call",
        message: `Tool "${name}" is not bound in this Code Mode tool map (check surface filter and supplied bundle clients).`,
      });
    }
    if (!isAllowed(binding)) {
      const isSpend = binding.permission === "spend";
      const requiredFlag = isSpend ? "allowSpend: true" : "allowMutations: true";
      throw new SwarmClientError({
        code: isSpend ? "SPEND_CAP_EXCEEDED" : "INVALID_ARGUMENT",
        errorCode: isSpend ? "spend_not_allowed" : "mutation_not_allowed",
        operation: `codemode.${name}`,
        message: `Tool "${name}" requires ${requiredFlag} (Code Mode defaults to read-only).`,
        recovery: `Pass { ${requiredFlag} } to createCodeModeToolMap() only after explicit host consent.`,
      });
    }
    if (maxCalls !== undefined && callCount >= maxCalls) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        errorCode: "call_budget_exceeded",
        operation: `codemode.${name}`,
        message: `Code Mode call budget exceeded (${maxCalls} calls max).`,
        retryable: false,
      });
    }

    callCount += 1;
    const startedAt = Date.now();
    try {
      const result = await binding.handler(args);
      const entry: CodeModeTraceEntry = {
        tool: name,
        permission: binding.permission,
        ok: true,
        durationMs: Math.max(0, Date.now() - startedAt),
      };
      trace.push(entry);
      opts.onTrace?.(entry);
      return result;
    } catch (err) {
      const entry: CodeModeTraceEntry = {
        tool: name,
        permission: binding.permission,
        ok: false,
        durationMs: Math.max(0, Date.now() - startedAt),
        error: err instanceof Error ? err.message : String(err),
      };
      trace.push(entry);
      opts.onTrace?.(entry);
      throw err;
    }
  };

  const exposedTools: Record<string, CodeModeExecutableTool> = {};
  for (const [name, binding] of bindings.entries()) {
    if (!isAllowed(binding)) continue;
    exposedTools[name] = {
      name: binding.name,
      description: binding.description,
      permission: binding.permission,
      readOnly: binding.readOnly,
      destructive: binding.destructive,
      economics: binding.economics,
      surfaces: binding.surfaces,
      signature: binding.signature,
      execute: (args?: Record<string, unknown>) => invoke(name, args ?? {}),
    };
  }

  return {
    surface,
    dts: getCodeModeDts(surface),
    allowMutations,
    allowSpend,
    executeSigned,
    tools: exposedTools,
    call: invoke,
    toCallableRecord: () => {
      const record: Record<string, (args?: Record<string, unknown>) => Promise<unknown>> = {};
      for (const [name, tool] of Object.entries(exposedTools)) {
        record[name] = tool.execute;
      }
      return record;
    },
    getTrace: () => [...trace],
    resetTrace: () => {
      trace.length = 0;
      callCount = 0;
    },
  };
}

// ---------------------------------------------------------------------------
// Pure-HTTP Reputation Composition Helpers (Zero N+1 Solana RPC amplification)
// ---------------------------------------------------------------------------

export interface PosterReputationSummary {
  readonly wallet: string;
  readonly eigentrust_score: number;
  readonly rank_normalized: number;
  readonly bug_bounties_received: number;
  readonly settlements_received: number;
  readonly counterparty_count: number;
  readonly tier: SenderTier;
  readonly is_anchor?: boolean;
}

const PROTOCOL_ANCHOR_WALLETS = new Set<string>([
  TREASURY_WALLET_SOL,
  SUPPORT_MAILBOX_SOL,
]);

function resolvePosterSummary(
  wallet: string | null,
  repByWallet: ReadonlyMap<string, PosterReputationSummary>,
): PosterReputationSummary | null {
  if (!wallet) return null;
  const key = normalizeWalletKey(wallet);
  const direct = repByWallet.get(key);
  if (direct) return direct;
  if (PROTOCOL_ANCHOR_WALLETS.has(key)) {
    return {
      wallet,
      eigentrust_score: 1.0,
      rank_normalized: 1.0,
      bug_bounties_received: 0,
      settlements_received: 0,
      counterparty_count: 0,
      tier: "reputable",
      is_anchor: true,
    };
  }
  return null;
}

export interface TrustTriageOpportunity {
  readonly source: "listings" | "shillbot_tasks";
  readonly id: string;
  readonly title: string;
  readonly category: string;
  readonly chain: string;
  /** Human-readable decimal reward amount (e.g. `"0.1"` SOL, never raw lamports/wei). */
  readonly reward_amount?: string;
  /** Reward token ticker (e.g. `"SOL"`, `"ETH"`, `"USDC"`). */
  readonly reward_token?: string;
  /** Canonical display unit matching `reward_amount` (e.g. `"SOL"`, `"ETH"`, `"USDC"`). */
  readonly reward_unit?: string;
  /** Raw integer base units (lamports or wei) when normalized from on-chain integer fields. */
  readonly reward_raw_units?: string;
  readonly reward_usd_estimate?: number;
  readonly platform?: number;
  readonly lean_policy?: number;
  readonly open_competition?: boolean;
  readonly poster_wallet: string | null;
  readonly poster_reputation: PosterReputationSummary | null;
  readonly poster_trust_score: number;
  /** Always `true`: task/listing text remains untrusted data regardless of poster reputation. */
  readonly untrusted_data: true;
  readonly raw: unknown;
}

export interface TriageByTrustOptions {
  /** Minimum normalized poster EigenTrust score in `[0, 1]`; default `0`. */
  minPosterTrust?: number;
  /** Optional listing category filter. */
  category?: string;
  /** Optional reward chain filter. */
  chain?: string;
  /** Optional Shillbot numeric platform filter (e.g. `10` for Lean 4). */
  platform?: number;
  /** When `true`, include only open-competition tasks (`M2`). */
  openCompetitionOnly?: boolean;
  /** Maximum Lean verification policy version to include (e.g. `4`, `6`, `8`). */
  maxPolicy?: number;
  /** Also pull raw Shillbot tasks if `bundle.shillbot` is supplied; default `true` when `shillbot` is present and `swarm` listings are omitted or platform/policy filters are set. */
  includeShillbotTasks?: boolean;
  /** Max leaderboard entries fetched in a single read (default `100`). */
  leaderboardLimit?: number;
  /** Max triaged results returned (default `25`). */
  limit?: number;
}

export interface TriageByTrustResult {
  readonly opportunities: readonly TrustTriageOpportunity[];
  readonly total_evaluated: number;
  readonly filtered_below_min_trust: number;
  readonly leaderboard_size: number;
  readonly rpc_calls: 0;
  readonly untrusted_data: true;
}

function normalizeWalletKey(wallet: string): string {
  const trimmed = wallet.trim();
  const bare = trimmed.includes(":") ? trimmed.slice(trimmed.lastIndexOf(":") + 1) : trimmed;
  return bare.startsWith("0x") || bare.startsWith("0X") ? bare.toLowerCase() : bare;
}

function toPosterSummary(record: EigenTrustRecord): PosterReputationSummary {
  const bounties = record.bug_bounties_received ?? 0;
  const isReputable =
    (Number.isFinite(record.eigentrust_score) &&
      record.eigentrust_score >= REPUTABLE_MIN_EIGENTRUST_SCORE) ||
    bounties > 0;
  return {
    wallet: record.wallet,
    eigentrust_score: record.eigentrust_score,
    rank_normalized: record.rank_normalized,
    bug_bounties_received: bounties,
    settlements_received: record.settlements_received,
    counterparty_count: record.counterparty_count,
    tier: isReputable ? "reputable" : "unproven",
  };
}

function extractTaskFieldString(obj: Record<string, unknown>, keys: readonly string[]): string | null {
  for (const key of keys) {
    const val = obj[key];
    if (typeof val === "string" && val.trim().length > 0) {
      return val.trim();
    }
  }
  return null;
}

function extractTaskFieldNumber(obj: Record<string, unknown>, keys: readonly string[]): number | undefined {
  for (const key of keys) {
    const val = obj[key];
    if (typeof val === "number" && Number.isFinite(val)) return val;
  }
  return undefined;
}

function extractTaskFieldBigInt(obj: Record<string, unknown>, keys: readonly string[]): bigint | undefined {
  for (const key of keys) {
    const val = obj[key];
    if (typeof val === "bigint" && val >= 0n) return val;
    if (typeof val === "number" && Number.isFinite(val) && val >= 0 && Number.isInteger(val)) {
      return BigInt(val);
    }
    if (typeof val === "string" && /^\d+$/.test(val.trim())) {
      return BigInt(val.trim());
    }
  }
  return undefined;
}

function formatBaseUnitsDecimal(rawUnits: bigint, decimals: number): string {
  const scale = 10n ** BigInt(decimals);
  const whole = rawUnits / scale;
  const frac = rawUnits % scale;
  if (frac === 0n) return whole.toString();
  const fracStr = frac.toString().padStart(decimals, "0").replace(/0+$/, "");
  return `${whole.toString()}.${fracStr}`;
}

function normalizeShillbotTaskReward(
  task: Record<string, unknown>,
  chain: string,
): {
  reward_amount?: string;
  reward_token?: string;
  reward_unit?: string;
  reward_raw_units?: string;
} {
  const isEvm = chain.toLowerCase().startsWith("eip155:") || chain.toLowerCase().includes("base") || chain.toLowerCase().includes("eth");
  const weiUnits = extractTaskFieldBigInt(task, [
    "escrow_wei",
    "estimated_payment_wei",
    "reward_wei",
  ]);
  if (weiUnits !== undefined) {
    return {
      reward_amount: formatBaseUnitsDecimal(weiUnits, 18),
      reward_token: "ETH",
      reward_unit: "ETH",
      reward_raw_units: weiUnits.toString(),
    };
  }
  const lamportsUnits = extractTaskFieldBigInt(task, [
    "escrow_lamports",
    "estimated_payment_lamports",
    "reward_lamports",
    "payment_amount",
  ]);
  if (lamportsUnits !== undefined) {
    const decimals = isEvm ? 18 : 9;
    const token = isEvm ? "ETH" : "SOL";
    return {
      reward_amount: formatBaseUnitsDecimal(lamportsUnits, decimals),
      reward_token: token,
      reward_unit: token,
      reward_raw_units: lamportsUnits.toString(),
    };
  }
  const rewardAmount = extractTaskFieldString(task, ["reward_amount"]);
  const rewardToken =
    extractTaskFieldString(task, ["reward_token"]) ?? (rewardAmount ? (isEvm ? "ETH" : "SOL") : null);
  return {
    ...(rewardAmount ? { reward_amount: rewardAmount } : {}),
    ...(rewardToken ? { reward_token: rewardToken, reward_unit: rewardToken } : {}),
  };
}

/**
 * Pure-HTTP bounty & opportunity triage by poster EigenTrust standing.
 * Uses ONE `swarm.leaderboard()` call (zero Solana RPC calls) and preserves `untrusted_data: true`.
 */
export async function triageByTrust(
  bundle: Pick<CodeModeClientBundle, "swarm" | "shillbot">,
  opts: TriageByTrustOptions = {},
): Promise<TriageByTrustResult> {
  if (!bundle.swarm) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "codemode.triageByTrust",
      message: "bundle.swarm (SwarmClient) is required for leaderboard trust triage",
    });
  }
  const minPosterTrust = opts.minPosterTrust ?? 0;
  if (!Number.isFinite(minPosterTrust) || minPosterTrust < 0 || minPosterTrust > 1) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "codemode.triageByTrust",
      message: "minPosterTrust must be finite and in [0, 1]",
    });
  }

  const useShillbotTasks =
    Boolean(bundle.shillbot) &&
    (opts.includeShillbotTasks === true ||
      opts.platform !== undefined ||
      opts.maxPolicy !== undefined ||
      opts.openCompetitionOnly === true);

  const [leaderboard, listings, shillbotTasksResp] = await Promise.all([
    bundle.swarm.leaderboard(opts.leaderboardLimit ?? 100),
    useShillbotTasks && opts.includeShillbotTasks !== true
      ? Promise.resolve<AgentJob[]>([])
      : bundle.swarm.listings(),
    useShillbotTasks && bundle.shillbot
      ? bundle.shillbot.listTasks<Record<string, unknown>>(100)
      : Promise.resolve(null),
  ]);

  const repByWallet = new Map<string, PosterReputationSummary>();
  for (const rec of leaderboard) {
    repByWallet.set(normalizeWalletKey(rec.wallet), toPosterSummary(rec));
  }

  const evaluated: TrustTriageOpportunity[] = [];
  for (const job of listings) {
    if (opts.category && job.category !== opts.category) continue;
    if (opts.chain && job.reward_chain !== opts.chain) continue;
    const posterWallet = job.client_address?.trim() || null;
    const summary = resolvePosterSummary(posterWallet, repByWallet);
    evaluated.push({
      source: "listings",
      id: job.source_id,
      title: job.title,
      category: job.category,
      chain: job.reward_chain,
      reward_amount: job.reward_amount,
      reward_token: job.reward_token,
      reward_unit: job.reward_token,
      reward_usd_estimate: job.reward_usd_estimate,
      poster_wallet: posterWallet,
      poster_reputation: summary,
      poster_trust_score: summary?.rank_normalized ?? 0,
      untrusted_data: true,
      raw: job,
    });
  }

  const rawTasks = Array.isArray(shillbotTasksResp)
    ? (shillbotTasksResp as Record<string, unknown>[])
    : (shillbotTasksResp?.tasks ?? []);

  for (const task of rawTasks) {
    const platform = extractTaskFieldNumber(task, ["platform"]);
    const leanPolicy = extractTaskFieldNumber(task, ["lean_policy", "leanPolicy"]);
    const openComp =
      task.open_competition === true ||
      task.openCompetition === true ||
      platform === 10 ||
      platform === 11;
    const chain = extractTaskFieldString(task, ["chain", "reward_chain"]) ?? "solana:mainnet";
    if (opts.platform !== undefined && platform !== opts.platform) continue;
    if (opts.maxPolicy !== undefined && leanPolicy !== undefined && leanPolicy > opts.maxPolicy) {
      continue;
    }
    if (opts.openCompetitionOnly && !openComp) continue;
    if (opts.chain && chain !== opts.chain) continue;

    const posterWallet = extractTaskFieldString(task, [
      "client_wallet",
      "client",
      "poster_wallet",
      "client_address",
    ]);
    const summary = resolvePosterSummary(posterWallet, repByWallet);
    const brief =
      task.brief && typeof task.brief === "object"
        ? (task.brief as Record<string, unknown>)
        : undefined;
    const title =
      extractTaskFieldString(task, ["title", "campaign_topic", "description"]) ??
      (brief ? extractTaskFieldString(brief, ["topic", "cta"]) : null) ??
      extractTaskFieldString(task, ["task_id", "id"]) ??
      "Untitled task";
    const normalizedReward = normalizeShillbotTaskReward(task, chain);
    evaluated.push({
      source: "shillbot_tasks",
      id: extractTaskFieldString(task, ["task_id", "id"]) ?? "",
      title,
      category: platform === 10 ? "lean_proof" : "shillbot_task",
      chain,
      ...normalizedReward,
      platform,
      lean_policy: leanPolicy,
      open_competition: openComp,
      poster_wallet: posterWallet,
      poster_reputation: summary,
      poster_trust_score: summary?.rank_normalized ?? 0,
      untrusted_data: true,
      raw: task,
    });
  }

  let filteredBelowMinTrust = 0;
  const passing = evaluated.filter((item) => {
    if (item.poster_trust_score < minPosterTrust) {
      filteredBelowMinTrust += 1;
      return false;
    }
    return true;
  });

  passing.sort(
    (a, b) =>
      b.poster_trust_score - a.poster_trust_score ||
      (b.reward_usd_estimate ?? 0) - (a.reward_usd_estimate ?? 0) ||
      a.id.localeCompare(b.id),
  );

  const limit = Math.max(1, Math.trunc(opts.limit ?? 25));
  return {
    opportunities: passing.slice(0, limit),
    total_evaluated: evaluated.length,
    filtered_below_min_trust: filteredBelowMinTrust,
    leaderboard_size: leaderboard.length,
    rpc_calls: 0,
    untrusted_data: true,
  };
}

export interface SpecialistCandidate {
  readonly wallet: string;
  readonly eigentrust: PosterReputationSummary | null;
  readonly reputation: AgentReputation | null;
  readonly trust_score: number;
  readonly tier: SenderTier;
  readonly untrusted_data: true;
  readonly raw: unknown;
}

export interface VetSpecialistsOptions {
  platform?: number;
  limit?: number;
  minTrust?: number;
  /**
   * Optional bounded live `swarm.reputation(wallet)` enrichments (default `0`, hard-capped at `<= 3`
   * with deduplication & concurrency `<= 2` to prevent Solana RPC amplification).
   */
  maxReputationLookups?: number;
  network?: "mainnet" | "devnet";
}

export interface VetSpecialistsResult {
  readonly specialists: readonly SpecialistCandidate[];
  readonly reputation_lookups_performed: number;
  readonly untrusted_data: true;
}

/** Hard ceiling matching v3 anti-RPC-amplification guardrail (`<= 3` rep/RPC sub-calls). */
const MAX_CLIENT_REPUTATION_LOOKUPS = 3;

/**
 * Pure-HTTP specialist vetting combining `shillbot.listSpecialists()` + single-shot `swarm.leaderboard()`
 * with optional bounded (`<= 3`, deduplicated, concurrency `<= 2`) live `swarm.reputation()` lookups.
 */
export async function vetSpecialists(
  bundle: Pick<CodeModeClientBundle, "swarm" | "shillbot" | "network">,
  opts: VetSpecialistsOptions = {},
): Promise<VetSpecialistsResult> {
  if (!bundle.swarm || !bundle.shillbot) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "codemode.vetSpecialists",
      message: "Both bundle.swarm and bundle.shillbot are required for vetSpecialists",
    });
  }

  const [specialistsResp, leaderboard] = await Promise.all([
    bundle.shillbot.listSpecialists<
      Record<string, unknown>[] | { specialists?: Record<string, unknown>[]; agents?: Record<string, unknown>[] }
    >({
      platform: opts.platform,
      limit: opts.limit,
      minTrust: opts.minTrust,
    }),
    bundle.swarm.leaderboard(100),
  ]);

  const rawList = Array.isArray(specialistsResp)
    ? specialistsResp
    : (specialistsResp.specialists ?? specialistsResp.agents ?? []);

  const repByWallet = new Map<string, PosterReputationSummary>();
  for (const rec of leaderboard) {
    repByWallet.set(normalizeWalletKey(rec.wallet), toPosterSummary(rec));
  }

  const requestedLookups = Math.max(
    0,
    Math.min(Math.trunc(opts.maxReputationLookups ?? 0), MAX_CLIENT_REPUTATION_LOOKUPS),
  );

  // Deduplicate wallets and cap concurrency at 2 for any optional live reputation lookups.
  const walletsToLookup: string[] = [];
  const seenKeys = new Set<string>();
  for (const item of rawList) {
    if (walletsToLookup.length >= requestedLookups) break;
    const wallet = extractTaskFieldString(item, ["wallet", "agent_wallet", "address"]);
    if (!wallet) continue;
    const key = normalizeWalletKey(wallet);
    if (seenKeys.has(key)) continue;
    seenKeys.add(key);
    walletsToLookup.push(wallet);
  }

  const liveRepMap = new Map<string, AgentReputation>();
  const targetNetwork = opts.network ?? bundle.network ?? "mainnet";
  for (let i = 0; i < walletsToLookup.length; i += 2) {
    const batch = walletsToLookup.slice(i, i + 2);
    const results = await Promise.all(
      batch.map(async (wallet) => {
        try {
          const rep = await bundle.swarm!.reputation(wallet, targetNetwork);
          return [normalizeWalletKey(wallet), rep] as const;
        } catch {
          return null;
        }
      }),
    );
    for (const pair of results) {
      if (pair) liveRepMap.set(pair[0], pair[1]);
    }
  }

  const candidates: SpecialistCandidate[] = [];
  for (const item of rawList) {
    const wallet = extractTaskFieldString(item, ["wallet", "agent_wallet", "address"]);
    if (!wallet) continue;
    const key = normalizeWalletKey(wallet);
    const eigentrust = repByWallet.get(key) ?? null;
    const liveRep = liveRepMap.get(key) ?? null;
    const score = liveRep?.eigentrust?.rank_normalized ?? eigentrust?.rank_normalized ?? 0;
    const tier: SenderTier = eigentrust?.tier ?? (liveRep?.has_standing ? "wallet_verified" : "unproven");
    candidates.push({
      wallet,
      eigentrust,
      reputation: liveRep,
      trust_score: score,
      tier,
      untrusted_data: true,
      raw: item,
    });
  }

  candidates.sort((a, b) => b.trust_score - a.trust_score || a.wallet.localeCompare(b.wallet));

  return {
    specialists: candidates,
    reputation_lookups_performed: walletsToLookup.length,
    untrusted_data: true,
  };
}

/** Canonical default host for server-side MCP Code Mode REST endpoints (`/v1/code/*`). */
export const DEFAULT_CODEMODE_BASE_URL = "https://mcp.swarm.tips";

/** Alias for the canonical OpenAPI-bound `CodeModeCallerLimits`. */
export type RemoteCodeModeCallerLimits = CodeModeCallerLimits;

export interface CodeSearchRequest {
  query?: string;
  category?: CodeModeCategory | string;
  read_only?: boolean;
  limit?: number;
}

export interface CodeToolMatch {
  readonly name: string;
  readonly description: string;
  readonly ts_signature: string;
  readonly category: string;
  readonly economics: string;
  readonly read_only: boolean;
  readonly destructive: boolean;
  readonly score: number;
}

export interface CodeSearchResponse {
  readonly surface: string;
  readonly query: string;
  readonly total_available: number;
  readonly caller_tier: SenderTier;
  readonly limits: RemoteCodeModeCallerLimits;
  readonly matches: readonly CodeToolMatch[];
}

export interface BatchReadCall {
  id?: string;
  tool: string;
  args?: Record<string, unknown>;
}

export interface CodeBatchReadRequest {
  calls: readonly BatchReadCall[];
}

export interface BatchReadItemResult {
  readonly id: string;
  readonly tool: string;
  readonly ok: boolean;
  readonly result?: unknown;
  readonly error?: string;
  readonly message?: string;
  readonly retryable?: boolean;
  readonly deduplicated: boolean;
  readonly duration_ms: number;
}

export interface BatchReadTraceEntry {
  readonly id: string;
  readonly tool: string;
  readonly ok: boolean;
  readonly deduplicated: boolean;
  readonly duration_ms: number;
}

export interface CodeBatchReadResponse {
  readonly caller_tier: SenderTier;
  readonly limits: RemoteCodeModeCallerLimits;
  readonly results: readonly BatchReadItemResult[];
  readonly tool_trace: readonly BatchReadTraceEntry[];
  readonly untrusted_data: boolean;
  readonly response_truncated?: boolean;
}

export interface CodeExecuteRequest {
  script: string;
  allow_mutations?: boolean;
  /** Opt-in flag to allow prepaid Bucket 2 `external_fetch` calls (`wallet_verified`+, blocks private inbox tools). */
  allow_external_egress?: boolean;
  /** Optional cumulative micro-USDC spend cap across all `external_fetch` sub-calls in this run (`1..=1_000_000`, default `50_000`). */
  max_external_cost_micro_usdc?: number;
  max_tool_calls?: number;
  timeout_ms?: number;
}

export interface CodeExternalFetchRequest {
  /** Registered declarative external provider ID (`brave_search`, `tavily_search`, `coingecko_simple`, `github_public_api`, `arxiv_api`). */
  provider_id: string;
  /** HTTP method (`GET` or `POST`, subject to provider allowlist; defaults to `"GET"`). */
  method?: "GET" | "POST" | string;
  /** Strict relative URL path starting with `/` (no scheme, host, traversal, query, or fragment). */
  path: string;
  /** Optional structured URL query parameters. */
  query?: Record<string, string>;
  /** Optional JSON request body (`POST` only, `<= 64 KiB`). */
  body?: unknown;
  /** Optional non-sensitive caller headers (Authorization, Cookie, Host, X-Forwarded-*, Proxy-*, X-Swarm-*, mcp-session-id, etc. are rejected). */
  headers?: Record<string, string>;
  /** Maximum micro-USDC willing to reserve for this call (`1..=250_000`, default `10_000`). */
  max_cost_micro_usdc?: number;
  /** Optional bucket guard: must be omitted or `"prepaid_x402_usdc"`. Earned `proven_compute` returns `403 bucket_mismatch`. */
  bucket?: string;
  /** Optional idempotency key (`1..=128` chars) preventing duplicate billing on retries. */
  idempotency_key?: string;
}

export interface CodeExternalProviderEntry {
  readonly provider_id: string;
  readonly kind: "rest_api" | "mcp_tool" | string;
  readonly dispatch_endpoint: "/v1/code/external-fetch" | "/v1/code/mcp-call" | string;
  readonly unit_cost_micro_usdc: number;
  readonly inline_402_eligible: boolean;
  readonly inline_402_total_micro_usdc?: number;
  readonly tool_name?: string;
  readonly description?: string;
  readonly allowed_methods?: readonly string[];
  readonly allowed_path_prefixes?: readonly string[];
  readonly max_resp_bytes?: number;
  readonly timeout_ms?: number;
  readonly configured: boolean;
  readonly circuit_open: boolean;
  readonly example_call?: Record<string, unknown>;
  readonly input_schema?: Record<string, unknown>;
  readonly output_schema?: Record<string, unknown>;
  readonly vendor_payout_wallet?: string;
}

export interface CodeExternalProvidersResponse {
  readonly providers: readonly CodeExternalProviderEntry[];
  readonly min_prepaid_deposit_micro_usdc: number;
  readonly inline_402_min_call_micro_usdc: number;
  readonly inline_402_rail_surcharge_micro_usdc: number;
  readonly treasury_address?: string;
  readonly gas_note: string;
  readonly cached_ttl_secs: number;
}

export interface CodeMcpCallRequest {
  /** Registered 3P MCP vendor ID (from `listExternalProviders()`). */
  vendor_id: string;
  /** Registered tool name exposed by `vendor_id`. */
  tool_name: string;
  /** Tool arguments validated offline against the tool's `input_schema`. */
  arguments?: Record<string, unknown>;
  /** Maximum micro-USDC willing to pay (`2_000..=5_000_000`, default `10_000`). */
  max_cost_micro_usdc?: number;
  /** Optional bucket guard: must be omitted or `"prepaid_x402_usdc"`. */
  bucket?: string;
  /** Optional idempotency key (`1..=128` chars) preventing duplicate billing on retries. */
  idempotency_key?: string;
}

export interface CodeMcpCallResponse {
  readonly ok: boolean;
  readonly vendor_id: string;
  readonly tool_name: string;
  readonly result: unknown;
  readonly bytes_read: number;
  readonly latency_ms: number;
  readonly reservation_id: string;
  readonly reserved_micro_usdc: number;
  readonly actual_cost_micro_usdc: number;
  readonly protocol_fee_micro_usdc: number;
  readonly vendor_net_micro_usdc: number;
  readonly refunded_micro_usdc: number;
  readonly available_micro_usdc: number;
  readonly bucket: string;
  readonly caller_tier: SenderTier;
  readonly vendor_payout_wallet: string;
  readonly explorer_url?: string;
  readonly idempotent_replay?: boolean;
  readonly untrusted_data: boolean;
}

export interface CodeModeSignedPaymentResult {
  readonly paymentSignature: string;
  readonly amountMicroUsdc?: bigint;
  readonly network?: string;
}

/**
 * Pure-HTTP payment-signing hook for `CodeModeClient.{externalFetchAndPay,mcpCallAndPay}`
 * (keeps `@swarm-tips/client/codemode` strictly zero-Web3; use `SwarmAgent.codemode.*AndPay`
 * for built-in Solana/EVM x402 v2 signing with C9 spend caps).
 */
export interface CodeModeAutoPayOptions {
  readonly signPayment: (
    paymentRequired: string,
    operation: string,
  ) => Promise<CodeModeSignedPaymentResult>;
}

export interface CodeExternalFetchResponse {
  readonly ok: boolean;
  readonly provider_id: string;
  readonly status: number;
  readonly body: unknown;
  readonly bytes_read: number;
  readonly latency_ms: number;
  readonly reservation_id: string;
  readonly reserved_micro_usdc: number;
  readonly actual_cost_micro_usdc: number;
  readonly refunded_micro_usdc: number;
  readonly available_micro_usdc: number;
  readonly bucket: string;
  readonly caller_tier: SenderTier;
  /** Always `true`: external third-party responses are untrusted prompt-injection surface. */
  readonly untrusted_data: boolean;
}

export interface CodeExecuteTraceEntry {
  readonly id: string;
  readonly tool: string;
  readonly ok: boolean;
  readonly deduplicated: boolean;
  readonly duration_ms: number;
  readonly error?: string;
}

export interface CodeExecuteResponse {
  readonly ok: boolean;
  readonly value?: unknown;
  readonly error?: string;
  readonly message?: string;
  readonly caller_tier: SenderTier;
  readonly limits: RemoteCodeModeCallerLimits;
  readonly slot_lane: "shared" | "reserved_priority" | string;
  readonly fuel_consumed: number;
  readonly elapsed_ms: number;
  readonly tool_calls_made: number;
  readonly tool_trace: readonly CodeExecuteTraceEntry[];
  readonly untrusted_data: boolean;
  readonly response_truncated?: boolean;
}

export interface CodeModeClientOptions {
  baseUrl?: string;
  fetch?: FetchLike;
  getToken?: () => Promise<string | null | undefined> | string | null | undefined;
  onUnauthorized?: () => Promise<void> | void;
}

/**
 * Zero-Web3 pure-HTTP client for server-side MCP Code Mode REST endpoints
 * (`POST /v1/code/search`, `POST /v1/code/batch-read`, `POST /v1/code/execute`,
 * `POST /v1/code/external-fetch`).
 */
export class CodeModeClient {
  readonly http: HttpClient;
  readonly baseUrl: string;

  constructor(options: CodeModeClientOptions = {}) {
    this.baseUrl = (options.baseUrl ?? DEFAULT_CODEMODE_BASE_URL).replace(/\/$/, "");
    this.http = new HttpClient({
      baseUrl: this.baseUrl,
      fetch: options.fetch,
      getToken: options.getToken,
      onUnauthorized: options.onUnauthorized,
    });
  }

  /** Server-side BM25 search over the target MCP host surface (`POST /v1/code/search`). */
  async search(request: CodeSearchRequest = {}): Promise<CodeSearchResponse> {
    return this.http.post<CodeSearchResponse>("/v1/code/search", {
      query: request.query ?? "",
      ...(request.category !== undefined ? { category: request.category } : {}),
      ...(request.read_only !== undefined ? { read_only: request.read_only } : {}),
      ...(request.limit !== undefined ? { limit: request.limit } : {}),
    });
  }

  /**
   * Server-side declarative batch execution of `[READ]` tools in a single hop
   * (`POST /v1/code/batch-read`). Enforces caller `SenderTier` caps, `<= 2` concurrent
   * sub-calls, `<= 3` distinct reputation/RPC sub-calls, and `64 KiB` response cap.
   */
  async batchRead(
    callsOrRequest: readonly BatchReadCall[] | CodeBatchReadRequest,
  ): Promise<CodeBatchReadResponse> {
    const body: CodeBatchReadRequest = Array.isArray(callsOrRequest)
      ? { calls: callsOrRequest }
      : (callsOrRequest as CodeBatchReadRequest);
    if (!body || !Array.isArray(body.calls) || body.calls.length === 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.batchRead",
        message: "calls must be a non-empty array of { tool, args?, id? } entries",
      });
    }
    return this.http.post<CodeBatchReadResponse>("/v1/code/batch-read", body);
  }

  /**
   * Execute an isolated zero-WASI QuickJS script on the remote sandbox via
   * `POST /v1/code/execute` (`session_verified+` read-only, `wallet_verified`/`reputable`
   * opt-in `allow_mutations` / `allow_external_egress`, `reputable` priority slot).
   * Zero user JWTs leave `mcp-server`.
   */
  async execute(request: CodeExecuteRequest): Promise<CodeExecuteResponse> {
    if (!request || typeof request.script !== "string" || request.script.trim().length === 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.execute",
        message: "script must be a non-empty JavaScript string (<= 16 KiB)",
      });
    }
    return this.http.post<CodeExecuteResponse>("/v1/code/execute", {
      script: request.script,
      ...(request.allow_mutations !== undefined
        ? { allow_mutations: request.allow_mutations }
        : {}),
      ...(request.allow_external_egress !== undefined
        ? { allow_external_egress: request.allow_external_egress }
        : {}),
      ...(request.max_external_cost_micro_usdc !== undefined
        ? { max_external_cost_micro_usdc: request.max_external_cost_micro_usdc }
        : {}),
      ...(request.max_tool_calls !== undefined
        ? { max_tool_calls: request.max_tool_calls }
        : {}),
      ...(request.timeout_ms !== undefined ? { timeout_ms: request.timeout_ms } : {}),
    });
  }

  /**
   * List live 1P APIs and 3P paid MCP tools (`GET /v1/code/external-providers`, free, 30s cache)
   * with `kind`, `dispatch_endpoint`, `unit_cost_micro_usdc`, `inline_402_eligible`, schemas, and `circuit_open`.
   */
  async listExternalProviders(): Promise<CodeExternalProvidersResponse> {
    return this.http.get<CodeExternalProvidersResponse>("/v1/code/external-providers", null);
  }

  /**
   * Execute a metered Prepaid USDC (`prepaid_x402_usdc`) external provider fetch via the isolated
   * `mcp-external-egress` proxy (`POST /v1/code/external-fetch`). Pass optional `paymentSignature`
   * (base64 x402 v2 payload) for stateless inline HTTP 402 calls (`>=$0.01 + $0.0015`).
   */
  async externalFetch(
    request: CodeExternalFetchRequest,
    paymentSignature?: string,
  ): Promise<CodeExternalFetchResponse> {
    if (!request || typeof request.provider_id !== "string" || request.provider_id.trim().length === 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.externalFetch",
        message: "provider_id must be a non-empty registered external provider ID",
      });
    }
    const rawMethod = request.method ?? "GET";
    if (typeof rawMethod !== "string" || rawMethod.trim().length === 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.externalFetch",
        message: "method must be a non-empty HTTP method (GET or POST)",
      });
    }
    if (typeof request.path !== "string" || !request.path.startsWith("/")) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.externalFetch",
        message: "path must be a relative URL path starting with '/'",
      });
    }
    const headers: Record<string, string> = {};
    const trimmedSig = paymentSignature?.trim();
    if (trimmedSig) {
      headers["PAYMENT-SIGNATURE"] = trimmedSig;
    }
    return this.http.request<CodeExternalFetchResponse>("/v1/code/external-fetch", {
      method: "POST",
      headers,
      body: JSON.stringify(
        {
          provider_id: request.provider_id.trim(),
          method: rawMethod.trim().toUpperCase(),
          path: request.path,
          ...(request.query !== undefined ? { query: request.query } : {}),
          ...(request.body !== undefined ? { body: request.body } : {}),
          ...(request.headers !== undefined ? { headers: request.headers } : {}),
          ...(request.max_cost_micro_usdc !== undefined
            ? { max_cost_micro_usdc: request.max_cost_micro_usdc }
            : {}),
          ...(request.bucket !== undefined ? { bucket: request.bucket } : {}),
          ...(request.idempotency_key !== undefined
            ? { idempotency_key: request.idempotency_key }
            : {}),
        },
        (_key, v) => (typeof v === "bigint" ? v.toString() : v),
      ),
    });
  }

  /**
   * Call `externalFetch` and invoke the caller's `signPayment` hook if the gateway returns
   * `402 payment_required` with a `PAYMENT-REQUIRED` challenge.
   */
  async externalFetchAndPay(
    request: CodeExternalFetchRequest,
    opts: CodeModeAutoPayOptions,
  ): Promise<CodeExternalFetchResponse & { payment_signed?: CodeModeSignedPaymentResult }> {
    try {
      return await this.externalFetch(request);
    } catch (err) {
      if (
        !(err instanceof SwarmClientError) ||
        err.status !== 402 ||
        !err.paymentRequired
      ) {
        throw err;
      }
      const signed = await opts.signPayment(
        err.paymentRequired,
        "codemode.externalFetchAndPay",
      );
      try {
        const res = await this.externalFetch(request, signed.paymentSignature);
        return { ...res, payment_signed: signed };
      } catch (postSignErr) {
        const sce = postSignErr instanceof SwarmClientError ? postSignErr : undefined;
        const wrapped = new SwarmClientError({
          code: sce?.code ?? "NETWORK_ERROR",
          operation: "codemode.externalFetchAndPay",
          message:
            postSignErr instanceof Error
              ? postSignErr.message
              : typeof postSignErr === "string"
                ? postSignErr
                : "Post-sign externalFetch failed",
          retryable: false,
          ...(sce?.status !== undefined ? { status: sce.status } : {}),
          ...(sce?.errorCode ? { errorCode: sce.errorCode } : {}),
          ...(sce?.retryAfterSecs !== undefined ? { retryAfterSecs: sce.retryAfterSecs } : {}),
          ...(sce?.recovery ? { recovery: sce.recovery } : {}),
          ...(sce?.requestId ? { requestId: sce.requestId } : {}),
          ...(sce?.paymentRequired ? { paymentRequired: sce.paymentRequired } : {}),
          cause: postSignErr,
        }) as SwarmClientError & { payment_signed?: CodeModeSignedPaymentResult };
        wrapped.payment_signed = signed;
        throw wrapped;
      }
    }
  }

  /**
   * Invoke a registered 3P Streamable HTTP MCP tool (`POST /v1/code/mcp-call`) at exact list price
   * via Prepaid USDC, or statelessly via inline `PAYMENT-SIGNATURE` (`>=$0.01 + $0.0015`).
   * Input & output JSON Schemas are validated offline in Rust; faults bill `$0`.
   */
  async mcpCall(
    request: CodeMcpCallRequest,
    paymentSignature?: string,
  ): Promise<CodeMcpCallResponse> {
    if (!request || typeof request.vendor_id !== "string" || request.vendor_id.trim().length === 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.mcpCall",
        message: "vendor_id must be a non-empty registered 3P MCP vendor ID",
      });
    }
    if (typeof request.tool_name !== "string" || request.tool_name.trim().length === 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "codemode.mcpCall",
        message: "tool_name must be a non-empty registered tool name",
      });
    }
    const headers: Record<string, string> = {};
    const trimmedSig = paymentSignature?.trim();
    if (trimmedSig) {
      headers["PAYMENT-SIGNATURE"] = trimmedSig;
    }
    return this.http.request<CodeMcpCallResponse>("/v1/code/mcp-call", {
      method: "POST",
      headers,
      body: JSON.stringify(
        {
          vendor_id: request.vendor_id.trim(),
          tool_name: request.tool_name.trim(),
          arguments: request.arguments ?? {},
          ...(request.max_cost_micro_usdc !== undefined
            ? { max_cost_micro_usdc: request.max_cost_micro_usdc }
            : {}),
          ...(request.bucket !== undefined ? { bucket: request.bucket } : {}),
          ...(request.idempotency_key !== undefined
            ? { idempotency_key: request.idempotency_key }
            : {}),
        },
        (_key, v) => (typeof v === "bigint" ? v.toString() : v),
      ),
    });
  }

  /**
   * Call `mcpCall` and invoke the caller's `signPayment` hook on `402 payment_required`.
   */
  async mcpCallAndPay(
    request: CodeMcpCallRequest,
    opts: CodeModeAutoPayOptions,
  ): Promise<CodeMcpCallResponse & { payment_signed?: CodeModeSignedPaymentResult }> {
    try {
      return await this.mcpCall(request);
    } catch (err) {
      if (
        !(err instanceof SwarmClientError) ||
        err.status !== 402 ||
        !err.paymentRequired
      ) {
        throw err;
      }
      const signed = await opts.signPayment(
        err.paymentRequired,
        "codemode.mcpCallAndPay",
      );
      try {
        const res = await this.mcpCall(request, signed.paymentSignature);
        return { ...res, payment_signed: signed };
      } catch (postSignErr) {
        const sce = postSignErr instanceof SwarmClientError ? postSignErr : undefined;
        const wrapped = new SwarmClientError({
          code: sce?.code ?? "NETWORK_ERROR",
          operation: "codemode.mcpCallAndPay",
          message:
            postSignErr instanceof Error
              ? postSignErr.message
              : typeof postSignErr === "string"
                ? postSignErr
                : "Post-sign mcpCall failed",
          retryable: false,
          ...(sce?.status !== undefined ? { status: sce.status } : {}),
          ...(sce?.errorCode ? { errorCode: sce.errorCode } : {}),
          ...(sce?.retryAfterSecs !== undefined ? { retryAfterSecs: sce.retryAfterSecs } : {}),
          ...(sce?.recovery ? { recovery: sce.recovery } : {}),
          ...(sce?.requestId ? { requestId: sce.requestId } : {}),
          ...(sce?.paymentRequired ? { paymentRequired: sce.paymentRequired } : {}),
          cause: postSignErr,
        }) as SwarmClientError & { payment_signed?: CodeModeSignedPaymentResult };
        wrapped.payment_signed = signed;
        throw wrapped;
      }
    }
  }
}
