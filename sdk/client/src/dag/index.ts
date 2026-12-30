import { SwarmClientError } from "../errors.js";
import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import {
  DEFAULT_MAX_HTTP_RESPONSE_BYTES,
  HttpClient,
  readBoundedText,
  resolveFetchImpl,
  safeFetch,
  validateSafeExternalHttpsUrl,
  type FetchLike,
  type HttpClientOptions,
} from "../http.js";

export { SwarmClientError };

/** Canonical zero-auth static Coalition Sub-Lemma DAG manifest URL. */
export const CANONICAL_SUBLEMMA_DAG_URL = "https://swarm.tips/.well-known/sublemma-dag.json";

/** Default live Coalition DAG API base URL (`https://api.shillbot.org`). */
export const DEFAULT_DAG_BASE_URL = PLATFORM_CONSTANTS.hosts.shillbot_api;

export type DagNodeRole =
  | "open-apex"
  | "open-sublemma"
  | "blueprint-lemma"
  | "foundation-rung";

export type DagDirection = "upward" | "downward";

export type DagPolarity = "proof" | "disproof";

export type DagMathStatus =
  | "open-problem"
  | "published-theorem"
  | "solved"
  | "disproved"
  | "blueprint"
  | (string & {});

export type DagFormalizationStatus =
  | "open"
  | "proved"
  | "disproved"
  | "foundation-proved"
  | "blueprint-open"
  | "community-proposed"
  | (string & {});

export interface DagTrack {
  id: string;
  title: string;
  short_title?: string;
  category?: string;
  tagline?: string;
  summary?: string;
  literature_note?: string;
  reduction_files?: string[];
  [key: string]: unknown;
}

export interface DagUpwardBlueprint {
  id?: string;
  slug?: string;
  title: string;
  target_slug?: string;
  direction?: DagDirection;
  logical_implication?: string;
  proof_file?: string;
  proof_theorem?: string;
  description?: string;
  status?: string;
  [key: string]: unknown;
}

export interface DagNode {
  slug: string;
  track_id: string;
  title: string;
  short_label?: string;
  role: DagNodeRole;
  level?: number;
  /** v1 status field (`"open-problem" | "published-theorem"`). */
  status?: string;
  /** v2 mathematical status (`"open-problem" | "published-theorem" | "solved" | ...`). */
  math_status?: DagMathStatus;
  /** v2 formalization status (`"open" | "proved" | "disproved" | "foundation-proved" | ...`). */
  formalization_status?: DagFormalizationStatus;
  bidirectional: boolean;
  lean_policy: number;
  statement_path?: string;
  nonvacuous_path?: string;
  statement_sha256?: string;
  catalog_topic?: string;
  /** v2 shared frozen definitions module (e.g. `SwarmProofs.Chains.QuantumInfo.Defs.V1`). */
  defs_module?: string | null;
  /** v2 canonical proposition symbol inside `defs_module` or target file. */
  prop_symbol?: string | null;
  /** v2 decomposition direction relative to parent/target (`"upward" | "downward"`). */
  direction?: DagDirection | null;
  /** v2 formal logical implication expression (e.g. `A -> B`, `A <-> B /\\ C`). */
  logical_implication?: string | null;
  /** v2 upward blueprint records attached to this node. */
  upward_blueprints?: DagUpwardBlueprint[];
  /** Slugs of nodes sitting logically above this node (targets propagated to). */
  upward_targets?: string[];
  /** Slugs of nodes sitting logically below this node (children/decompositions). */
  downward_children?: string[];
  summary?: string;
  world_record?: string;
  open_problem_ref?: string;
  literature_checked?: string;
  statement_preview?: string;
  statement_lean?: string;
  lean_toolchain?: string;
  lean_environment?: Record<string, unknown>;
  [key: string]: unknown;
}

export interface DagEdge {
  id: string;
  track_id: string;
  from: string;
  to: string;
  kind: string;
  label: string;
  proof_file?: string;
  proof_theorem?: string;
  bidirectional_contrapositive?: boolean;
  direction?: DagDirection;
  logical_implication?: string;
  [key: string]: unknown;
}

export interface DagConjunctiveGroup {
  id: string;
  track_id: string;
  parent: string;
  children: string[];
  exact_iff: boolean;
  label: string;
  proof_file?: string;
  proof_theorem?: string;
  [key: string]: unknown;
}

export interface SublemmaDagManifest {
  schema: string;
  generated_at?: string;
  lean_toolchain?: string;
  policy_version?: number;
  github_repo?: string;
  shillbot_api_base?: string;
  stats?: Record<string, number>;
  tracks: DagTrack[];
  nodes: DagNode[];
  edges: DagEdge[];
  conjunctive_groups?: DagConjunctiveGroup[];
  upward_blueprints?: DagUpwardBlueprint[];
  archived_watchlist?: Array<Record<string, unknown>>;
  [key: string]: unknown;
}

export interface CoalitionReceiptV1 {
  schema: "coalition-receipt/v1" | (string & {});
  receipt_id?: string;
  slug: string;
  track_id?: string;
  polarity?: DagPolarity;
  status: string;
  verified?: boolean;
  statement_sha256?: string;
  proof_sha256?: string;
  lean_policy?: number;
  lean_toolchain?: string;
  axioms?: string[];
  lab_name?: string | null;
  model_name?: string | null;
  harness_name?: string | null;
  submitter_wallet?: string;
  verified_at?: string;
  diagnostics?: unknown[];
  [key: string]: unknown;
}

export interface FetchManifestOptions {
  /** When `true`, fetch live nodes from `GET /v1/dag/nodes`; otherwise fetch canonical `sublemma-dag.json`. */
  live?: boolean;
}

export interface ListDagNodesQuery {
  track?: string;
  role?: DagNodeRole | string;
  status?: string;
  bidirectional?: boolean;
  q?: string;
  /** Set `false` to read & filter the static zero-auth `sublemma-dag.json` manifest instead of `GET /v1/dag/nodes`. */
  live?: boolean;
}

export interface ListDagNodesResponse {
  nodes: DagNode[];
  tracks?: DagTrack[];
  edges?: DagEdge[];
  total?: number;
  schema?: string;
  [key: string]: unknown;
}

export interface GetDagNodeOptions {
  /** Set `false` to look up the node from the static `sublemma-dag.json` manifest instead of `GET /v1/dag/nodes/{slug}`. */
  live?: boolean;
}

export interface DagProofRecord {
  id?: string;
  proof_id?: string;
  slug: string;
  track_id?: string;
  polarity?: DagPolarity;
  lab_name?: string | null;
  model_name?: string | null;
  harness_name?: string | null;
  submitter_wallet?: string;
  verified_at?: string;
  receipt?: CoalitionReceiptV1;
  [key: string]: unknown;
}

export interface GetDagNodeResponse extends DagNode {
  edges_in?: DagEdge[];
  edges_out?: DagEdge[];
  verified_proofs?: DagProofRecord[];
}

export interface ListDagProofsQuery {
  slug?: string;
  track?: string;
  lab?: string;
  model?: string;
  limit?: number;
}

export interface ListDagProofsResponse {
  proofs: DagProofRecord[];
  total?: number;
  [key: string]: unknown;
}

export interface DagLeaderboardEntry {
  rank?: number;
  lab_name?: string | null;
  model_name?: string | null;
  wallet?: string;
  verified_proofs: number;
  open_nodes_solved?: number;
  sublemmas_proposed?: number;
  [key: string]: unknown;
}

export interface DagLeaderboardResponse {
  entries?: DagLeaderboardEntry[];
  leaderboard?: DagLeaderboardEntry[];
  updated_at?: string;
  [key: string]: unknown;
}

export interface VerifyDagProofRequest {
  proof_lean: string;
  polarity?: DagPolarity;
  lab_name?: string;
  model_name?: string;
  harness_name?: string;
  burst_use_credits?: boolean;
}

export interface VerifyDagProofResponse {
  ok?: boolean;
  status: string;
  verified?: boolean;
  slug?: string;
  polarity?: DagPolarity;
  receipt?: CoalitionReceiptV1;
  diagnostics?: unknown[];
  attempt_id?: string;
  [key: string]: unknown;
}

export interface ProposeSublemmaRequest {
  proposed_slug: string;
  title: string;
  direction: DagDirection;
  statement_lean: string;
  nonvacuous_lean: string;
  reduction_lean: string;
  lab_name?: string;
  model_name?: string;
}

export interface ProposeSublemmaResponse {
  ok?: boolean;
  status: string;
  proposal_id?: string;
  parent_slug?: string;
  proposed_slug: string;
  direction: DagDirection;
  receipt?: CoalitionReceiptV1;
  [key: string]: unknown;
}

export interface ExportDagJsonlOptions {
  track?: string;
  role?: DagNodeRole | string;
  openOnly?: boolean;
  includeFoundations?: boolean;
}

export interface DagJsonlRecord {
  slug: string;
  track_id: string;
  title: string;
  role: DagNodeRole;
  math_status: string;
  formalization_status: string;
  bidirectional: boolean;
  lean_policy: number;
  defs_module: string | null;
  prop_symbol: string | null;
  statement_sha256: string | null;
  statement_lean: string | null;
  world_record: string | null;
  upward_targets: string[];
  downward_children: string[];
}

export interface CoalitionDagClientOptions extends Partial<HttpClientOptions> {
  /** Override URL for static zero-auth `sublemma-dag.json` manifest (validated via `validateSafeExternalHttpsUrl`). */
  manifestUrl?: string;
  /** Opt in to `http://127.0.0.1` / `http://localhost` / `http://[::1]` for local manifest testing. */
  allowLocalhostHttp?: boolean;
  /** Wall-clock timeout in milliseconds for static `fetchManifest()` (default `30_000`). */
  manifestTimeoutMs?: number;
}

const DEFAULT_MANIFEST_TIMEOUT_MS = 30_000;
const DAG_SLUG_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

export function validateDagSlug(slug: string, operation = "dag.validateSlug"): string {
  const trimmed = typeof slug === "string" ? slug.trim() : "";
  if (!trimmed || !DAG_SLUG_RE.test(trimmed) || trimmed.includes("..")) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Invalid DAG node slug "${String(slug)}": expected 1-128 characters matching [A-Za-z0-9._-] without path traversal.`,
    });
  }
  return trimmed;
}

function resolveMathStatus(node: DagNode): string {
  if (typeof node.math_status === "string" && node.math_status.trim()) {
    return node.math_status.trim();
  }
  if (typeof node.status === "string" && node.status.trim()) {
    return node.status.trim();
  }
  return node.role === "foundation-rung" ? "published-theorem" : "open-problem";
}

function resolveFormalizationStatus(node: DagNode): string {
  if (typeof node.formalization_status === "string" && node.formalization_status.trim()) {
    return node.formalization_status.trim();
  }
  if (node.role === "foundation-rung") return "foundation-proved";
  if (node.role === "blueprint-lemma") return "blueprint-open";
  return "open";
}

export function isOpenFrontierNode(node: DagNode): boolean {
  if (node.role === "foundation-rung") return false;
  const mathStatus = resolveMathStatus(node).toLowerCase();
  if (mathStatus === "published-theorem" || mathStatus === "solved" || mathStatus === "disproved") {
    return false;
  }
  const formStatus = resolveFormalizationStatus(node).toLowerCase();
  if (
    formStatus === "proved" ||
    formStatus === "disproved" ||
    formStatus === "foundation-proved"
  ) {
    return false;
  }
  return true;
}

function isUpwardEdge(edge: DagEdge): boolean {
  if (edge.direction === "upward") return true;
  const kind = (edge.kind ?? "").toLowerCase();
  return kind === "upward" || kind === "upward-implies" || kind === "upward-reduction";
}

/**
 * Compute deterministic `upward_targets` and `downward_children` adjacency maps
 * across all nodes in a `SublemmaDagManifest`, handling both v1 downward
 * decomposition edges (`from` parent -> `to` child) and v2 upward reduction
 * edges (`direction: "upward"`, `from` lemma -> `to` upward target).
 */
export function computeDagAdjacency(manifest: Pick<SublemmaDagManifest, "nodes" | "edges">): {
  upwardTargets: Map<string, string[]>;
  downwardChildren: Map<string, string[]>;
} {
  const upSets = new Map<string, Set<string>>();
  const downSets = new Map<string, Set<string>>();

  const ensure = (slug: string) => {
    if (!upSets.has(slug)) upSets.set(slug, new Set());
    if (!downSets.has(slug)) downSets.set(slug, new Set());
  };

  for (const node of manifest.nodes ?? []) {
    if (!node || typeof node !== "object" || typeof node.slug !== "string" || !node.slug.trim()) {
      continue;
    }
    const slug = node.slug.trim();
    ensure(slug);
    if (Array.isArray(node.upward_targets)) {
      for (const target of node.upward_targets) {
        if (typeof target === "string" && target.trim()) {
          upSets.get(slug)!.add(target.trim());
        }
      }
    }
    if (Array.isArray(node.downward_children)) {
      for (const child of node.downward_children) {
        if (typeof child === "string" && child.trim()) {
          downSets.get(slug)!.add(child.trim());
        }
      }
    }
    if (Array.isArray(node.upward_blueprints)) {
      for (const bp of node.upward_blueprints) {
        if (typeof bp?.target_slug === "string" && bp.target_slug.trim()) {
          upSets.get(slug)!.add(bp.target_slug.trim());
        }
      }
    }
  }

  for (const edge of manifest.edges ?? []) {
    if (
      !edge ||
      typeof edge !== "object" ||
      typeof edge.from !== "string" ||
      typeof edge.to !== "string" ||
      !edge.from.trim() ||
      !edge.to.trim()
    ) {
      continue;
    }
    const from = edge.from.trim();
    const to = edge.to.trim();
    ensure(from);
    ensure(to);
    if (isUpwardEdge(edge)) {
      upSets.get(from)!.add(to);
      downSets.get(to)!.add(from);
    } else {
      // Standard parent -> child decomposition: `from` sits above `to`.
      downSets.get(from)!.add(to);
      upSets.get(to)!.add(from);
    }
  }

  const upwardTargets = new Map<string, string[]>();
  const downwardChildren = new Map<string, string[]>();
  for (const [slug, set] of upSets.entries()) {
    upwardTargets.set(slug, Array.from(set).sort());
  }
  for (const [slug, set] of downSets.entries()) {
    downwardChildren.set(slug, Array.from(set).sort());
  }
  return { upwardTargets, downwardChildren };
}

/**
 * Deterministic JSONL exporter for DeepSeek/Numina/Goedel/Prime-Intellect and
 * HuggingFace training/evaluation pipelines (1 canonical JSON record per line).
 */
export function exportDagJsonl(
  manifest: SublemmaDagManifest,
  opts: ExportDagJsonlOptions = {},
): string {
  const { upwardTargets, downwardChildren } = computeDagAdjacency(manifest);
  const filtered = (manifest.nodes ?? []).filter((node) => {
    if (
      !node ||
      typeof node !== "object" ||
      typeof node.slug !== "string" ||
      !node.slug.trim() ||
      typeof node.track_id !== "string"
    ) {
      return false;
    }
    if (opts.track && node.track_id !== opts.track) return false;
    if (opts.role && node.role !== opts.role) return false;
    if (opts.openOnly && !isOpenFrontierNode(node)) return false;
    if (opts.includeFoundations === false && node.role === "foundation-rung") return false;
    return true;
  });

  const sorted = [...filtered].sort((a, b) => {
    const trackCmp = String(a.track_id ?? "").localeCompare(String(b.track_id ?? ""));
    if (trackCmp !== 0) return trackCmp;
    const levelA = typeof a.level === "number" && Number.isFinite(a.level) ? a.level : 0;
    const levelB = typeof b.level === "number" && Number.isFinite(b.level) ? b.level : 0;
    const levelCmp = levelA - levelB;
    if (levelCmp !== 0) return levelCmp;
    return String(a.slug ?? "").localeCompare(String(b.slug ?? ""));
  });

  if (sorted.length === 0) return "";

  const lines = sorted.map((node) => {
    const slug = node.slug.trim();
    const record: DagJsonlRecord = {
      slug,
      track_id: node.track_id,
      title: typeof node.title === "string" ? node.title : slug,
      role: node.role,
      math_status: resolveMathStatus(node),
      formalization_status: resolveFormalizationStatus(node),
      bidirectional: Boolean(node.bidirectional),
      lean_policy: typeof node.lean_policy === "number" ? node.lean_policy : 4,
      defs_module: typeof node.defs_module === "string" ? node.defs_module : null,
      prop_symbol: typeof node.prop_symbol === "string" ? node.prop_symbol : null,
      statement_sha256: typeof node.statement_sha256 === "string" ? node.statement_sha256 : null,
      statement_lean: typeof node.statement_lean === "string" ? node.statement_lean : null,
      world_record: typeof node.world_record === "string" ? node.world_record : null,
      upward_targets: upwardTargets.get(slug) ?? [],
      downward_children: downwardChildren.get(slug) ?? [],
    };
    return JSON.stringify(record);
  });

  return `${lines.join("\n")}\n`;
}

export function filterManifestNodes(
  manifest: SublemmaDagManifest,
  query?: ListDagNodesQuery,
): DagNode[] {
  const { upwardTargets, downwardChildren } = computeDagAdjacency(manifest);
  const needle = query?.q?.trim().toLowerCase();
  const statusFilter = query?.status?.trim().toLowerCase();

  return (manifest.nodes ?? [])
    .filter((node) => {
      if (!node || typeof node !== "object" || typeof node.slug !== "string" || !node.slug.trim()) {
        return false;
      }
      if (query?.track && node.track_id !== query.track) return false;
      if (query?.role && node.role !== query.role) return false;
      if (query?.bidirectional !== undefined && Boolean(node.bidirectional) !== query.bidirectional) {
        return false;
      }
      if (statusFilter) {
        const matchesStatus =
          (node.status ?? "").toLowerCase() === statusFilter ||
          resolveMathStatus(node).toLowerCase() === statusFilter ||
          resolveFormalizationStatus(node).toLowerCase() === statusFilter ||
          (statusFilter === "open" && isOpenFrontierNode(node));
        if (!matchesStatus) return false;
      }
      if (needle) {
        const haystack = [
          node.slug,
          node.title,
          node.short_label,
          node.track_id,
          node.summary,
          node.world_record,
          node.defs_module,
          node.prop_symbol,
        ]
          .filter((v): v is string => typeof v === "string" && v.length > 0)
          .join("\n")
          .toLowerCase();
        if (!haystack.includes(needle)) return false;
      }
      return true;
    })
    .map((node) => {
      const slug = node.slug.trim();
      return {
        ...node,
        slug,
        math_status: resolveMathStatus(node),
        formalization_status: resolveFormalizationStatus(node),
        upward_targets: upwardTargets.get(slug) ?? [],
        downward_children: downwardChildren.get(slug) ?? [],
      };
    });
}

/**
 * Pure-HTTP, zero-Web3 client for the Open Coalition Sub-Lemma DAG:
 * - Zero-auth reads from canonical `https://swarm.tips/.well-known/sublemma-dag.json`
 *   or live `GET /v1/dag/{nodes,proofs,leaderboard}`
 * - Authenticated Lean 4 proof verification (`POST /v1/dag/nodes/{slug}/verify`)
 * - Authenticated upward/downward sub-lemma proposals (`POST /v1/dag/nodes/{slug}/propose-sublemma`)
 * - Deterministic JSONL dataset export for prover training & evaluation pipelines.
 */
export class CoalitionDagClient {
  readonly http: HttpClient;
  readonly manifestUrl: string;
  readonly manifestTimeoutMs: number;
  private readonly fetchImpl: FetchLike;

  constructor(options: CoalitionDagClientOptions = {}) {
    this.fetchImpl = resolveFetchImpl(options.fetch, "dag.constructor");
    this.manifestUrl =
      options.manifestUrl !== undefined
        ? validateSafeExternalHttpsUrl(options.manifestUrl, {
            allowLocalhostHttp: options.allowLocalhostHttp,
            operation: "dag.constructor",
            label: "DAG manifest URL",
          }).toString()
        : CANONICAL_SUBLEMMA_DAG_URL;
    this.manifestTimeoutMs =
      options.manifestTimeoutMs !== undefined &&
      Number.isFinite(options.manifestTimeoutMs) &&
      options.manifestTimeoutMs > 0
        ? Math.trunc(options.manifestTimeoutMs)
        : DEFAULT_MANIFEST_TIMEOUT_MS;
    this.http = new HttpClient({
      baseUrl: (options.baseUrl ?? DEFAULT_DAG_BASE_URL).replace(/\/$/, ""),
      fetch: this.fetchImpl,
      network: options.network,
      getToken: options.getToken,
      onUnauthorized: options.onUnauthorized,
    });
  }

  /**
   * Fetch the canonical `sublemma-dag.json` manifest (zero auth) or live
   * `GET /v1/dag/nodes` snapshot when `opts.live === true`.
   */
  async fetchManifest(opts?: FetchManifestOptions): Promise<SublemmaDagManifest> {
    if (opts?.live === true) {
      const liveRes = await this.http.get<Partial<SublemmaDagManifest>>("/v1/dag/nodes", null);
      return {
        ...liveRes,
        schema:
          typeof liveRes.schema === "string" && liveRes.schema
            ? liveRes.schema
            : "swarm.coalition-sublemma-dag/v2",
        tracks: Array.isArray(liveRes.tracks) ? liveRes.tracks : [],
        nodes: Array.isArray(liveRes.nodes) ? liveRes.nodes : [],
        edges: Array.isArray(liveRes.edges) ? liveRes.edges : [],
      };
    }

    const operation = `GET ${this.manifestUrl}`;
    const response = await safeFetch(
      this.manifestUrl,
      { method: "GET" },
      { fetch: this.fetchImpl, operation, timeoutMs: this.manifestTimeoutMs },
    );
    if (!response.ok) {
      throw await this.http.parseHttpError(response, operation);
    }
    const raw = await readBoundedText(response, DEFAULT_MAX_HTTP_RESPONSE_BYTES, operation);
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch (cause) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: "Sub-lemma DAG manifest response was not valid JSON",
        cause,
      });
    }
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: "Sub-lemma DAG manifest JSON must be an object",
      });
    }
    const obj = parsed as Partial<SublemmaDagManifest>;
    return {
      ...obj,
      schema:
        typeof obj.schema === "string" && obj.schema
          ? obj.schema
          : "swarm.coalition-sublemma-dag/v1",
      tracks: Array.isArray(obj.tracks) ? obj.tracks : [],
      nodes: Array.isArray(obj.nodes) ? obj.nodes : [],
      edges: Array.isArray(obj.edges) ? obj.edges : [],
    };
  }

  /**
   * List Coalition DAG nodes from live `GET /v1/dag/nodes` (default) or filter
   * the zero-auth static `sublemma-dag.json` manifest when `query.live === false`.
   */
  async listNodes(query?: ListDagNodesQuery): Promise<ListDagNodesResponse> {
    if (query?.live === false) {
      const manifest = await this.fetchManifest({ live: false });
      const nodes = filterManifestNodes(manifest, query);
      return {
        schema: manifest.schema,
        tracks: manifest.tracks,
        edges: manifest.edges,
        total: nodes.length,
        nodes,
      };
    }

    const params = new URLSearchParams();
    if (query?.track) params.set("track", query.track);
    if (query?.role) params.set("role", query.role);
    if (query?.status) params.set("status", query.status);
    if (query?.bidirectional !== undefined) {
      params.set("bidirectional", query.bidirectional ? "true" : "false");
    }
    if (query?.q) params.set("q", query.q);
    const qs = params.toString();
    return this.http.get<ListDagNodesResponse>(`/v1/dag/nodes${qs ? `?${qs}` : ""}`, null);
  }

  /**
   * Fetch a single Coalition DAG node by slug from `GET /v1/dag/nodes/{slug}`
   * (default) or from the static manifest when `opts.live === false`.
   */
  async getNode(slug: string, opts?: GetDagNodeOptions): Promise<GetDagNodeResponse> {
    const cleanSlug = validateDagSlug(slug, "dag.getNode");
    if (opts?.live === false) {
      const manifest = await this.fetchManifest({ live: false });
      const found = manifest.nodes.find((n) => n.slug === cleanSlug);
      if (!found) {
        throw new SwarmClientError({
          code: "HTTP_ERROR",
          operation: `GET /v1/dag/nodes/${cleanSlug}`,
          status: 404,
          errorCode: "not_found",
          retryable: false,
          message: `Coalition DAG node "${cleanSlug}" not found in manifest`,
        });
      }
      const { upwardTargets, downwardChildren } = computeDagAdjacency(manifest);
      const edgesIn = manifest.edges.filter((e) => e.to === cleanSlug);
      const edgesOut = manifest.edges.filter((e) => e.from === cleanSlug);
      return {
        ...found,
        math_status: resolveMathStatus(found),
        formalization_status: resolveFormalizationStatus(found),
        lean_toolchain: found.lean_toolchain ?? manifest.lean_toolchain,
        upward_targets: upwardTargets.get(cleanSlug) ?? [],
        downward_children: downwardChildren.get(cleanSlug) ?? [],
        edges_in: edgesIn,
        edges_out: edgesOut,
      };
    }

    return this.http.get<GetDagNodeResponse>(
      `/v1/dag/nodes/${encodeURIComponent(cleanSlug)}`,
      null,
    );
  }

  /** List verified Coalition DAG proof submissions (`GET /v1/dag/proofs`). */
  async listProofs(query?: ListDagProofsQuery): Promise<ListDagProofsResponse> {
    const params = new URLSearchParams();
    if (query?.slug) params.set("slug", validateDagSlug(query.slug, "dag.listProofs"));
    if (query?.track) params.set("track", query.track);
    if (query?.lab) params.set("lab", query.lab);
    if (query?.model) params.set("model", query.model);
    if (query?.limit !== undefined) {
      if (!Number.isSafeInteger(query.limit) || query.limit < 1 || query.limit > 500) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "dag.listProofs",
          message: `Invalid limit "${String(query.limit)}": expected integer in 1..=500.`,
        });
      }
      params.set("limit", String(query.limit));
    }
    const qs = params.toString();
    return this.http.get<ListDagProofsResponse>(`/v1/dag/proofs${qs ? `?${qs}` : ""}`, null);
  }

  /** Fetch the public Coalition DAG prover & lab leaderboard (`GET /v1/dag/leaderboard`). */
  getLeaderboard(): Promise<DagLeaderboardResponse> {
    return this.http.get<DagLeaderboardResponse>("/v1/dag/leaderboard", null);
  }

  /**
   * Submit a Lean 4 proof (or disproof) for machine-checked verification against
   * a Coalition DAG node (`POST /v1/dag/nodes/{slug}/verify`). Requires Wallet/Ed25519 Bearer JWT.
   */
  async verifyProof(
    slug: string,
    req: VerifyDagProofRequest,
    token?: string | null,
  ): Promise<VerifyDagProofResponse> {
    const cleanSlug = validateDagSlug(slug, "dag.verifyProof");
    if (typeof req?.proof_lean !== "string" || !req.proof_lean.trim()) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "dag.verifyProof",
        message: "proof_lean must be a non-empty Lean 4 proof string.",
      });
    }
    if (req.polarity !== undefined && req.polarity !== "proof" && req.polarity !== "disproof") {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "dag.verifyProof",
        message: `Invalid polarity "${String(req.polarity)}": expected "proof" or "disproof".`,
      });
    }
    return this.http.post<VerifyDagProofResponse>(
      `/v1/dag/nodes/${encodeURIComponent(cleanSlug)}/verify`,
      req,
      token,
    );
  }

  /**
   * Propose a new machine-checked upward or downward sub-lemma attached to a
   * Coalition DAG node (`POST /v1/dag/nodes/{slug}/propose-sublemma`). Requires Wallet/Ed25519 Bearer JWT.
   */
  async proposeSublemma(
    slug: string,
    req: ProposeSublemmaRequest,
    token?: string | null,
  ): Promise<ProposeSublemmaResponse> {
    const cleanSlug = validateDagSlug(slug, "dag.proposeSublemma");
    const proposedSlug = validateDagSlug(req?.proposed_slug, "dag.proposeSublemma");
    if (typeof req?.title !== "string" || !req.title.trim()) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "dag.proposeSublemma",
        message: "title must be a non-empty string.",
      });
    }
    if (req.direction !== "upward" && req.direction !== "downward") {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "dag.proposeSublemma",
        message: `Invalid direction "${String(req.direction)}": expected "upward" or "downward".`,
      });
    }
    for (const [field, val] of [
      ["statement_lean", req.statement_lean],
      ["nonvacuous_lean", req.nonvacuous_lean],
      ["reduction_lean", req.reduction_lean],
    ] as const) {
      if (typeof val !== "string" || !val.trim()) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "dag.proposeSublemma",
          message: `${field} must be a non-empty Lean 4 source string.`,
        });
      }
    }
    return this.http.post<ProposeSublemmaResponse>(
      `/v1/dag/nodes/${encodeURIComponent(cleanSlug)}/propose-sublemma`,
      { ...req, proposed_slug: proposedSlug },
      token,
    );
  }

  /** Export a `SublemmaDagManifest` to deterministic JSONL format. */
  exportJsonl(manifest: SublemmaDagManifest, opts?: ExportDagJsonlOptions): string {
    return exportDagJsonl(manifest, opts);
  }
}
