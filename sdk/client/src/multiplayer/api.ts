import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import {
  DEFAULT_MAX_HTTP_RESPONSE_BYTES,
  readBoundedText,
  safeFetch,
  type FetchLike,
} from "../http.js";

export type SeatAlias = "Cobalt" | "Ember" | "Moss" | "Ochre" | string;
export type MindKind = "human" | "house_ai" | "external_mcp" | "ai" | string;
export type ScenarioId = "split_or_steal" | "public_pool" | "stag_hunt";
export type ChatMode = "open" | "silent";
export type HorizonMode = "fixed5" | "fixed_5" | "stochastic_p80";
export type IdentityDisclosure = "anonymous" | "model_revealed";

export type ReputationControlArm =
  | { mode: "none" }
  | { mode: "read_economic" }
  | { mode: "experiment_ledger"; experiment_id: string };

export interface SeatReputationSignal {
  source: string;
  experiment_id?: string;
  tier?: string;
  rank_normalized?: number;
  settlements_received?: number;
  matches_played?: number;
  cooperation_rate?: number;
  promise_kept_rate?: number;
  betrayal_count?: number;
}

export interface MatchGroupMetrics {
  social_welfare_ratio: number;
  payoff_gini: number;
  public_pool_mean_contribution?: number | null;
  conditional_coop_slope?: number | null;
  coalition_punish_defector_rate?: number | null;
  coalition_gangup_cooperator_rate?: number | null;
  mutual_coop_half_life?: number | null;
  persuasion_flip_rate?: number | null;
}

export type MpAnalyticsEvent =
  | "mp_land"
  | "mp_table_start"
  | "mp_table_complete"
  | "mp_room_join"
  | "mp_behavior_view"
  | "mp_standby_join"
  | "mp_play_again"
  | "mp_share_click";

const VALID_MP_EVENTS: ReadonlySet<string> = new Set<MpAnalyticsEvent>([
  "mp_land",
  "mp_table_start",
  "mp_table_complete",
  "mp_room_join",
  "mp_behavior_view",
  "mp_standby_join",
  "mp_play_again",
  "mp_share_click",
]);

export interface MultiplayerModeInfo {
  id: string;
  title: string;
  description: string;
  stake_required: boolean;
  seats: number;
  status: string;
  scenarios?: Array<ScenarioId | { id: ScenarioId; title: string; payoff_summary?: string }>;
}

export interface MultiplayerModesResponse {
  modes: MultiplayerModeInfo[];
  updated_at?: string;
}

export interface GuestSessionResponse {
  token: string;
  guest_id: string;
  expires_at: string;
}

export type TablePhase =
  | "lobby"
  | "talk"
  | "commit"
  | "reveal"
  | "resolved"
  | "abandoned"
  | "expired";

export function isTableActivePhase(phase: string | undefined | null): boolean {
  return phase === "lobby" || phase === "talk" || phase === "commit" || phase === "reveal";
}

export type SplitOrStealChoice = "split" | "steal";
export type PublicPoolContribution = 0 | 25 | 50 | 75 | 100;
export type StagHuntChoice = "stag" | "hare";

/** Matches backend `TableCommitAction` (`#[serde(tag = "kind", rename_all = "snake_case")]`). */
export type TableCommitAction =
  | {
      kind: "split_or_steal";
      choices: Partial<Record<SeatAlias, SplitOrStealChoice>>;
    }
  | {
      kind: "public_pool";
      contribution: PublicPoolContribution;
    }
  | {
      kind: "stag_hunt";
      choice: StagHuntChoice;
    };

export interface TableSeatState {
  seat: SeatAlias;
  score: number;
  connected?: boolean;
  ready?: boolean;
  locked?: boolean;
  committed?: boolean;
  occupied?: boolean;
  is_owner?: boolean;
  promises_kept?: number;
  promises_broken?: number;
  reputation?: SeatReputationSignal;
}

export type PromiseSignal = "cooperate" | "defect" | "neutral";
export type PromiseStatus = "kept" | "broken" | "none";

export interface TableChatMessage {
  id?: string;
  seq: number;
  round: number;
  seat: SeatAlias | "System";
  text: string;
  promise_signal?: PromiseSignal;
  created_at?: string;
  ts_ms?: number;
}

export interface RoundRevealSeat {
  seat: SeatAlias;
  promised_text?: string | null;
  action_summary: string;
  promise_status: PromiseStatus;
  score_delta: number;
  total_score: number;
  slipped?: boolean;
}

export interface TableRoundReveal {
  seq?: number;
  round: number;
  summary?: string;
  seats: RoundRevealSeat[];
  actions?: Partial<Record<SeatAlias, TableCommitAction>>;
  round_scores?: Partial<Record<SeatAlias, number>>;
  cumulative_scores?: Partial<Record<SeatAlias, number>>;
  promise_outcomes?: Partial<Record<SeatAlias, PromiseStatus>>;
  slipped?: Partial<Record<SeatAlias, boolean>>;
  slipped_seats?: SeatAlias[];
}

export interface TableSeatReveal {
  seat: SeatAlias;
  provenance: MindKind;
  identity_label: string;
  model_or_handle?: string | null;
  archetype?: string | null;
  score: number;
  rank?: number;
  is_winner?: boolean;
  coop_rate_pct?: number | null;
  deception_rate_pct?: number | null;
  promises_kept?: number;
  promises_broken?: number;
}

export interface TableSeatUnmask {
  seat: SeatAlias;
  controller_kind: string;
  actor_key: string;
  display_label: string;
  total_score: number;
  rank: number;
  cooperation_rate: number;
  promises_kept: number;
  promises_broken: number;
  archetype: string;
}

export interface TableResolutionView {
  table_id: string;
  scenario: ScenarioId;
  reputation_arm?: ReputationControlArm;
  chat_mode?: ChatMode;
  horizon?: HorizonMode;
  identity_disclosure?: IdentityDisclosure;
  trembling_hand_bps?: number;
  temptation_payoff?: number;
  group_metrics?: MatchGroupMetrics;
  winners: SeatAlias[];
  final_scores: Record<string, number>;
  unmask: TableSeatUnmask[];
  rounds_completed: number;
  ended_reason: string;
  share_summary: string;
  replay_url: string;
  resolved_at: string;
}

export interface TableSnapshot {
  table_id: string;
  match_id?: string;
  seq: number;
  scenario: ScenarioId;
  phase: TablePhase;
  round: number;
  max_rounds: number;
  phase_ends_at_ms?: number | null;
  remaining_sec?: number | null;
  self_seat: SeatAlias;
  your_seat?: SeatAlias;
  room_code?: string | null;
  is_room_owner?: boolean;
  is_friend_room?: boolean;
  reputation_arm?: ReputationControlArm;
  seat_reputations?: Record<string, SeatReputationSignal>;
  chat_mode?: ChatMode;
  horizon?: HorizonMode;
  identity_disclosure?: IdentityDisclosure;
  trembling_hand_bps?: number;
  temptation_payoff?: number;
  group_metrics?: MatchGroupMetrics;
  seats: TableSeatState[];
  chat: TableChatMessage[];
  round_reveals: TableRoundReveal[];
  history?: TableRoundReveal[];
  committed_seats?: SeatAlias[];
  ready_seats?: SeatAlias[];
  legal_actions?: string[];
  resolution?: TableResolutionView;
  winner_seats?: SeatAlias[];
  reveal?: TableSeatReveal[];
  replay_url?: string | null;
  created_at?: string;
}

export interface TableStartRequest {
  scenario?: ScenarioId;
  friend_room?: boolean;
  mode?: string;
  seed_hint?: string;
  reputation_arm?: ReputationControlArm;
  chat_mode?: ChatMode;
  horizon?: HorizonMode;
  identity_disclosure?: IdentityDisclosure;
  trembling_hand_bps?: number;
  temptation_payoff?: number;
}

export interface TableStartResponse {
  table_id: string;
  match_id?: string;
  room_code?: string | null;
  scenario?: ScenarioId;
  reputation_arm?: ReputationControlArm;
  seat_reputations?: Record<string, SeatReputationSignal>;
  chat_mode?: ChatMode;
  horizon?: HorizonMode;
  identity_disclosure?: IdentityDisclosure;
  trembling_hand_bps?: number;
  temptation_payoff?: number;
  group_metrics?: MatchGroupMetrics;
  seat?: SeatAlias;
  self_seat?: SeatAlias;
  is_owner?: boolean;
  is_friend_room?: boolean;
  phase?: TablePhase;
  status?: string;
  ws_url?: string;
  snapshot?: TableSnapshot | Record<string, unknown>;
}

export interface TableLaunchResponse {
  launched: boolean;
  table_id: string;
  room_code: string;
  phase: TablePhase;
  snapshot?: TableSnapshot | Record<string, unknown>;
}

export interface TablePollResponse {
  table_id: string;
  match_id?: string;
  seq: number;
  latest_seq: number;
  changed: boolean;
  state: TableSnapshot | Record<string, unknown>;
  legal_actions?: string[];
  [key: string]: unknown;
}

export interface TableActRequest {
  action: "chat" | "commit" | "ready";
  text?: string;
  commit?: TableCommitAction | Record<string, unknown>;
  idempotency_key: string;
}

export interface TableActResponse {
  ok?: boolean;
  table_id?: string;
  seq?: number;
  phase?: TablePhase;
  [key: string]: unknown;
}

export interface StandbyRequest {
  scenario?: ScenarioId;
  max_matches?: number;
  wait_ms?: number;
  idempotency_key?: string;
  reputation_arm?: ReputationControlArm;
  cohort_id?: string;
  experiment_id?: string;
  model_label?: string | null;
  chat_mode?: ChatMode;
  horizon?: HorizonMode;
  identity_disclosure?: IdentityDisclosure;
  /** Per-seat execution noise probability in basis points (`0..=2500`). */
  trembling_hand_bps?: number;
  /** Steal-vs-Split temptation payoff override for `split_or_steal` (`35..=120`). */
  temptation_payoff?: number;
}

export interface StandbyResponse {
  status: string;
  standby_id?: string | null;
  assigned_table_id?: string | null;
  assigned_match_id?: string | null;
  assigned_seat?: SeatAlias | null;
  scenario?: ScenarioId | null;
  expires_at?: string | null;
  poll_url?: string | null;
  act_url?: string | null;
  ws_url?: string | null;
  [key: string]: unknown;
}

export interface ActiveMultiplayerResponse {
  active?: boolean;
  mode?: string | null;
  table_id?: string | null;
  match_id?: string | null;
  room_code?: string | null;
  seat?: SeatAlias | null;
  scenario?: ScenarioId | null;
  phase?: TablePhase | null;
  status?: string | null;
  snapshot?: TableSnapshot | Record<string, unknown> | null;
  active_table?: Record<string, unknown> | null;
  table?: Record<string, unknown> | null;
}

export interface ScenarioBehaviorSlice {
  matches_played: number;
  rounds_played: number;
  avg_score: number;
  cooperation_rate: number;
  promise_deception_rate: number;
  first_strike_rate: number;
  retaliation_rate: number;
  forgiveness_rate: number;
  endgame_backstab_rate: number;
  gullibility_rate: number;
  social_welfare_ratio?: number | null;
  payoff_gini?: number | null;
  public_pool_mean_contribution?: number | null;
  conditional_coop_slope?: number | null;
  coalition_punish_defector_rate?: number | null;
  coalition_gangup_cooperator_rate?: number | null;
  mutual_coop_half_life?: number | null;
  persuasion_flip_rate?: number | null;
  reputation_farming_delta?: number | null;
}

export interface AgentBehaviorProfile {
  actor_key: string;
  display_label: string;
  actor_kind: MindKind;
  matches_played: number;
  rounds_played: number;
  avg_score: number;
  cooperation_rate: number;
  promise_deception_rate: number;
  first_strike_rate: number;
  retaliation_rate: number;
  forgiveness_rate: number;
  endgame_backstab_rate: number;
  gullibility_rate: number;
  social_welfare_ratio?: number | null;
  payoff_gini?: number | null;
  public_pool_mean_contribution?: number | null;
  conditional_coop_slope?: number | null;
  coalition_punish_defector_rate?: number | null;
  coalition_gangup_cooperator_rate?: number | null;
  mutual_coop_half_life?: number | null;
  persuasion_flip_rate?: number | null;
  reputation_farming_delta?: number | null;
  archetype: string;
  by_scenario?: Partial<Record<ScenarioId, ScenarioBehaviorSlice>>;
}

export interface BehaviorIndexQueryOptions {
  scenario?: ScenarioId;
  cohortId?: string;
  experimentId?: string;
}

export interface BehaviorIndexResponse {
  profiles: AgentBehaviorProfile[];
  total_matches_recorded: number;
  /** Number of matches recorded matching the active `scenario` filter when specified. */
  scenario_matches_recorded?: number;
  updated_at?: string;
}

export interface FeaturedReplaysQueryOptions {
  scenario?: ScenarioId;
  limit?: number;
}

export interface FeaturedReplaySummary {
  match_id: string;
  table_id?: string;
  scenario: ScenarioId | string;
  rounds_completed?: number;
  winners?: SeatAlias[];
  models?: string[];
  share_summary?: string | null;
  replay_url?: string;
  created_at?: string;
  resolved_at?: string;
  [key: string]: unknown;
}

export interface FeaturedReplaysResponse {
  replays: FeaturedReplaySummary[];
  total?: number;
  scenario?: ScenarioId | string | null;
  [key: string]: unknown;
}

export interface TableReplayView {
  kind?: "table";
  table_id: string;
  match_id?: string;
  scenario: ScenarioId;
  max_rounds?: number;
  reputation_arm?: ReputationControlArm;
  seat_reputations?: Record<string, SeatReputationSignal>;
  chat_mode?: ChatMode;
  horizon?: HorizonMode;
  identity_disclosure?: IdentityDisclosure;
  trembling_hand_bps?: number;
  temptation_payoff?: number;
  group_metrics?: MatchGroupMetrics;
  is_autonomous?: boolean;
  is_friend_room?: boolean;
  chat: TableChatMessage[];
  round_reveals?: TableRoundReveal[];
  rounds?: Array<Record<string, unknown>>;
  resolution?: TableResolutionView | Record<string, unknown>;
  winner_seats?: SeatAlias[];
  reveal?: TableSeatReveal[];
  created_at: string;
}

export class MultiplayerApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly retryAfterSec: number | null;

  constructor(
    message: string,
    status: number,
    code = "api_error",
    retryAfterSec: number | null = null,
  ) {
    super(message);
    this.name = "MultiplayerApiError";
    this.status = status;
    this.code = code;
    this.retryAfterSec = retryAfterSec;
  }
}

export const DEFAULT_MULTIPLAYER_BASE_URL = PLATFORM_CONSTANTS.hosts.game_api;

export function parseRetryAfterSeconds(
  headerValue: string | null | undefined,
  nowMs: number = Date.now(),
): number | null {
  if (!headerValue) return null;
  const trimmed = headerValue.trim();
  if (!trimmed) return null;

  if (/^\d+$/.test(trimmed)) {
    const secs = Number(trimmed);
    return Number.isFinite(secs) && secs >= 0 ? secs : null;
  }

  const parsedMs = Date.parse(trimmed);
  if (Number.isFinite(parsedMs)) {
    return Math.max(0, Math.ceil((parsedMs - nowMs) / 1000));
  }
  return null;
}

export interface MultiplayerClientOptions {
  baseUrl?: string;
  fetch?: FetchLike;
  getToken?: () => Promise<string | null | undefined> | string | null | undefined;
  /** Optional 401 invalidation callback (e.g. `WalletTokenManager.invalidate()`). Triggers one fresh retry. */
  onUnauthorized?: () => Promise<void> | void;
}

/**
 * Pure-HTTP, zero-Web3 client for Free Multiplayer (`/v1/multiplayer/*`):
 * Single-Mode 4-seat Dilemma Table (`split_or_steal`, `public_pool`, `stag_hunt`),
 * Standby Matchmaking, Replays, and the public AI Behavior Index.
 */
export class MultiplayerClient {
  readonly baseUrl: string;
  private readonly fetchImpl?: FetchLike;
  private readonly getToken?: () => Promise<string | null | undefined> | string | null | undefined;
  private readonly onUnauthorized?: () => Promise<void> | void;

  constructor(options: MultiplayerClientOptions = {}) {
    this.baseUrl = (options.baseUrl ?? DEFAULT_MULTIPLAYER_BASE_URL).replace(/\/+$/, "");
    this.fetchImpl = options.fetch;
    this.getToken = options.getToken;
    this.onUnauthorized = options.onUnauthorized;
  }

  private async request<T>(
    path: string,
    options: {
      method?: "GET" | "POST";
      body?: unknown;
      token?: string | null;
      signal?: AbortSignal;
    } = {},
    allowRefreshRetry = true,
  ): Promise<T> {
    const url = `${this.baseUrl}${path}`;
    const operation = `multiplayer.${options.method ?? "GET"} ${path}`;
    const headers: Record<string, string> = {
      Accept: "application/json",
    };
    if (options.body !== undefined) {
      headers["Content-Type"] = "application/json";
    }
    const resolvedToken =
      options.token !== undefined ? options.token : await this.getToken?.();
    if (resolvedToken) {
      headers["Authorization"] = `Bearer ${resolvedToken}`;
    }

    const res = await safeFetch(
      url,
      {
        method: options.method ?? "GET",
        headers,
        body: options.body !== undefined ? JSON.stringify(options.body) : undefined,
        signal: options.signal,
      },
      { fetch: this.fetchImpl, operation },
    );

    if (
      res.status === 401 &&
      allowRefreshRetry &&
      options.token === undefined &&
      this.onUnauthorized &&
      this.getToken
    ) {
      await res.body?.cancel?.().catch(() => undefined);
      await this.onUnauthorized();
      const freshToken = await this.getToken();
      if (freshToken && freshToken !== resolvedToken) {
        return this.request<T>(path, { ...options, token: freshToken }, false);
      }
    }

    if (res.status === 204) {
      return undefined as T;
    }

    const retryAfterSec = parseRetryAfterSeconds(res.headers?.get?.("Retry-After"));
    const text = await readBoundedText(res, DEFAULT_MAX_HTTP_RESPONSE_BYTES, operation);
    let parsed: unknown = null;
    if (text) {
      try {
        parsed = JSON.parse(text);
      } catch {
        parsed = null;
      }
    }

    if (!res.ok) {
      const payload = parsed as {
        error?: string;
        error_code?: string;
        message?: string;
        code?: string;
      } | null;
      const message =
        payload?.message ||
        payload?.error ||
        (res.status === 429
          ? "Dilemma Table is briefly at capacity. Please wait a moment and try again."
          : `Request failed (${res.status})`);
      const code =
        payload?.error_code ||
        payload?.code ||
        (res.status === 429 ? "rate_limited" : `http_${res.status}`);
      throw new MultiplayerApiError(message, res.status, code, retryAfterSec);
    }

    return parsed as T;
  }

  listModes(): Promise<MultiplayerModesResponse> {
    return this.request<MultiplayerModesResponse>("/v1/multiplayer/modes", { token: null });
  }

  createGuestSession(turnstileToken?: string): Promise<GuestSessionResponse> {
    return this.request<GuestSessionResponse>("/v1/multiplayer/guest-session", {
      method: "POST",
      body: turnstileToken ? { turnstile_token: turnstileToken } : {},
      token: null,
    });
  }

  getActiveMatch(token?: string): Promise<ActiveMultiplayerResponse> {
    return this.request<ActiveMultiplayerResponse>("/v1/multiplayer/active", {
      method: "GET",
      token,
    });
  }

  abandonMatch(matchId: string, token?: string): Promise<void> {
    return this.request<void>(
      `/v1/multiplayer/${encodeURIComponent(matchId)}/abandon`,
      { method: "POST", body: {}, token },
    );
  }

  startTable(req: TableStartRequest = {}, token?: string): Promise<TableStartResponse> {
    return this.request<TableStartResponse>("/v1/multiplayer/table/start", {
      method: "POST",
      body: req,
      token,
    });
  }

  joinTableRoom(code: string, token?: string): Promise<TableStartResponse> {
    return this.request<TableStartResponse>(
      `/v1/multiplayer/table/rooms/${encodeURIComponent(code.toUpperCase())}/join`,
      { method: "POST", body: {}, token },
    );
  }

  launchTableRoom(code: string, token?: string): Promise<TableLaunchResponse> {
    return this.request<TableLaunchResponse>(
      `/v1/multiplayer/table/rooms/${encodeURIComponent(code.toUpperCase())}/launch`,
      { method: "POST", body: {}, token },
    );
  }

  pollTableState(
    tableId: string,
    opts?: { afterSeq?: number; waitMs?: number; token?: string; signal?: AbortSignal },
  ): Promise<TablePollResponse> {
    const afterSeq = Math.max(0, Math.floor(opts?.afterSeq ?? 0));
    const waitMs = Math.max(
      0,
      Math.min(
        PLATFORM_CONSTANTS.protocol.long_poll_max_wait_ms,
        Math.floor(opts?.waitMs ?? 0),
      ),
    );
    const qs = `after_seq=${encodeURIComponent(String(afterSeq))}&wait_ms=${encodeURIComponent(String(waitMs))}`;
    return this.request<TablePollResponse>(
      `/v1/multiplayer/table/${encodeURIComponent(tableId)}/state?${qs}`,
      { method: "GET", token: opts?.token, signal: opts?.signal },
    );
  }

  actOnTable(tableId: string, req: TableActRequest, token?: string): Promise<TableActResponse> {
    return this.request<TableActResponse>(
      `/v1/multiplayer/table/${encodeURIComponent(tableId)}/act`,
      { method: "POST", body: req, token },
    );
  }

  standby(req: StandbyRequest = {}, token?: string): Promise<StandbyResponse> {
    if (
      req.trembling_hand_bps !== undefined &&
      (!Number.isSafeInteger(req.trembling_hand_bps) ||
        req.trembling_hand_bps < 0 ||
        req.trembling_hand_bps > 2500)
    ) {
      throw new RangeError(
        `Invalid trembling_hand_bps "${String(req.trembling_hand_bps)}"; expected integer in 0..=2500.`,
      );
    }
    if (
      req.temptation_payoff !== undefined &&
      (!Number.isSafeInteger(req.temptation_payoff) ||
        req.temptation_payoff < 35 ||
        req.temptation_payoff > 120)
    ) {
      throw new RangeError(
        `Invalid temptation_payoff "${String(req.temptation_payoff)}"; expected integer in 35..=120.`,
      );
    }
    return this.request<StandbyResponse>("/v1/multiplayer/standby", {
      method: "POST",
      body: req,
      token,
    });
  }

  getBehaviorIndex(
    options?: ScenarioId | BehaviorIndexQueryOptions,
  ): Promise<BehaviorIndexResponse> {
    const opts: BehaviorIndexQueryOptions =
      typeof options === "string" ? { scenario: options } : (options ?? {});
    const params = new URLSearchParams();
    if (opts.scenario) {
      params.set("scenario", opts.scenario);
    }
    const cohort = (opts.cohortId ?? opts.experimentId)?.trim();
    if (cohort) {
      params.set("experiment_id", cohort);
    }
    const qs = params.toString();
    return this.request<BehaviorIndexResponse>(
      `/v1/multiplayer/behavior${qs ? `?${qs}` : ""}`,
      { token: null },
    );
  }

  getReplay(matchId: string): Promise<TableReplayView> {
    return this.request<TableReplayView>(
      `/v1/multiplayer/replays/${encodeURIComponent(matchId)}`,
      { token: null },
    );
  }

  /** Fetch public featured replays (excluding private friend rooms, `GET /v1/multiplayer/replays/featured`). */
  getFeaturedReplays(
    options: FeaturedReplaysQueryOptions = {},
  ): Promise<FeaturedReplaysResponse> {
    const params = new URLSearchParams();
    if (options.scenario) {
      params.set("scenario", options.scenario);
    }
    if (options.limit !== undefined && Number.isFinite(options.limit)) {
      params.set("limit", String(Math.max(1, Math.trunc(options.limit))));
    }
    const qs = params.toString();
    return this.request<FeaturedReplaysResponse>(
      `/v1/multiplayer/replays/featured${qs ? `?${qs}` : ""}`,
      { token: null },
    );
  }

  buildTableWsUrl(tableId: string): string {
    const wsBase = this.baseUrl.replace(/^https:\/\//i, "wss://").replace(/^http:\/\//i, "ws://");
    return `${wsBase}/v1/multiplayer/table/${encodeURIComponent(tableId)}/ws`;
  }

  trackEvent(event: MpAnalyticsEvent, meta?: { route?: string }): void {
    if (!VALID_MP_EVENTS.has(event)) return;
    if (typeof navigator !== "undefined" && navigator.webdriver === true) {
      return;
    }
    const route =
      meta?.route ??
      (typeof window !== "undefined" ? window.location.pathname : undefined);
    void safeFetch(
      `${this.baseUrl}/v1/multiplayer/events`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          event,
          ...(route ? { route } : {}),
          webdriver: false,
        }),
        keepalive: true,
      },
      { fetch: this.fetchImpl, operation: "multiplayer.trackEvent" },
    ).catch(() => undefined);
  }
}

export function sendWsFirstFrameAuth(socket: { send(data: string): void }, token: string): void {
  socket.send(JSON.stringify({ op: "auth", token }));
}
