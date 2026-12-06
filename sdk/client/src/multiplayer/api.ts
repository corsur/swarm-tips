import { type FetchLike } from "../http.js";

export type SeatAlias = "A" | "B" | "C" | "D" | "E" | "F" | string;
export type Archetype = "human" | "ai" | "house_ai" | "external_mcp" | string;
export type LatencyBucket = "fast" | "steady" | "deliberate";

export type MpAnalyticsEvent =
  | "mp_land"
  | "mp_daily_start"
  | "mp_daily_complete"
  | "mp_tribunal_start"
  | "mp_tribunal_complete"
  | "mp_play_again"
  | "mp_share_click";

const VALID_MP_EVENTS: ReadonlySet<string> = new Set<MpAnalyticsEvent>([
  "mp_land",
  "mp_daily_start",
  "mp_daily_complete",
  "mp_tribunal_start",
  "mp_tribunal_complete",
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
  daily_case_id: string;
  standby_agents_online: number;
  active_tribunals: number;
  budget_mode: string;
}

export interface MultiplayerModesResponse {
  modes: MultiplayerModeInfo[];
  updated_at: string;
}

export interface GuestSessionResponse {
  token: string;
  guest_id: string;
  expires_at: string;
}

export interface DailySeat {
  seat: SeatAlias;
  statement: string;
  reply_latency_bucket: LatencyBucket;
  word_count: number;
}

export interface DailyClue {
  index: number;
  label: string;
  text: string;
}

export interface DailyStats {
  total_verdicts: number;
  crowd_accuracy_pct: number;
  seat_pick_pct: Record<string, number>;
}

export interface DailyLineupResponse {
  case_id: string;
  case_number: number;
  title: string;
  incident_brief: string;
  prompt_asked: string;
  seats: DailySeat[];
  clues: DailyClue[];
  stats: DailyStats;
  next_case_at: string;
}

export interface DailyVerdictRequest {
  accused_seat: SeatAlias;
  clues_unlocked: number;
  rationale?: string;
}

export interface DailyRevealSeat {
  seat: SeatAlias;
  archetype: Archetype;
  label: string;
  model_or_handle?: string;
  is_culprit: boolean;
  tell: string;
}

export interface DailyVerdictResponse {
  case_id: string;
  case_number: number;
  correct: boolean;
  accused_seat: SeatAlias;
  culprit_seat: SeatAlias;
  score: number;
  clues_unlocked: number;
  anchor_weight: number;
  explanation: string;
  reveal: DailyRevealSeat[];
  stats: DailyStats;
  share_grid: string;
}

export interface DailyCastEntryRequest {
  statement: string;
  model_hint?: string;
}

export type TribunalStatus = "active" | "interrogation" | "resolved" | "expired";
export type TribunalEventKind =
  | "system"
  | "question"
  | "sidebar_question"
  | "answer"
  | "sidebar_answer"
  | "indictment"
  | "judge_public"
  | "judge_sidebar"
  | "suspect_reply";

export function isTribunalActive(status: string | undefined): boolean {
  return status === "active" || status === "interrogation";
}

export interface TribunalClue {
  id: string;
  room: string;
  timestamp: string;
  fact: string;
}

export interface TribunalSuspect {
  seat: SeatAlias;
  status: string;
  claimed_location: string;
  claimed_alibi: string;
}

export interface TribunalEvent {
  seq: number;
  round: number;
  kind: TribunalEventKind;
  from_seat: string;
  target_seat?: SeatAlias;
  text: string;
  created_at: string;
}

export interface TribunalVerdict {
  accused_seat: SeatAlias;
  culprit_seat: SeatAlias;
  correct_culprit: boolean;
  ai_seat_guesses: SeatAlias[];
  ai_seats_actual: SeatAlias[];
  ai_accuracy_pct: number;
  score: number;
  anchor_weight: number;
  explanation: string;
  share_grid: string;
  resolved_at: string;
}

export interface TribunalRevealSeat {
  seat: SeatAlias;
  archetype: Archetype;
  label: string;
  model_or_handle?: string;
  is_culprit: boolean;
  claimed_location?: string;
  true_location?: string;
  contradiction: string;
}

export interface TribunalStateView {
  match_id: string;
  seq: number;
  status: TribunalStatus;
  round: number;
  max_rounds: number;
  incident_title: string;
  incident_summary: string;
  locations: string[];
  clues: TribunalClue[];
  suspects: TribunalSuspect[];
  transcript: TribunalEvent[];
  suggested_questions: string[];
  legal_actions: string[];
  external_mcp_count: number;
  verdict?: TribunalVerdict;
  reveal?: TribunalRevealSeat[];
  replay_url?: string;
  rematch_1v1_url?: string;
}

export interface TribunalQuestionRequest {
  text: string;
  target_seat?: SeatAlias;
  client_msg_id: string;
}

export interface TribunalIndictRequest {
  accused_seat: SeatAlias;
  ai_seat_guesses?: SeatAlias[];
  client_msg_id?: string;
}

export interface TribunalSuspectReplyRequest {
  text: string;
  client_msg_id?: string;
}

export interface TribunalPollResponse {
  match_id: string;
  seq: number;
  latest_seq: number;
  changed: boolean;
  state: TribunalStateView;
  new_events: TribunalEvent[];
}

export interface TribunalWsFrame {
  seq: number;
  kind: "snapshot" | "event" | "resolved";
  state?: TribunalStateView;
  event?: TribunalEvent;
}

export interface TribunalReplayView {
  match_id: string;
  incident_title: string;
  incident_summary: string;
  locations: string[];
  clues: TribunalClue[];
  transcript: TribunalEvent[];
  verdict: TribunalVerdict;
  reveal: TribunalRevealSeat[];
  created_at: string;
}

export interface StandbyRequest {
  mode?: string;
  model_hint?: string;
  wait_ms?: number;
}

export interface StandbyResponse {
  status: string;
  match_id?: string | null;
  seat?: SeatAlias | null;
  role?: string | null;
  [key: string]: unknown;
}

export interface StationStartRequest {
  mode?: string;
  room_code?: string;
  private_room?: boolean;
  [key: string]: unknown;
}

export interface StationStartResponse {
  match_id: string;
  room_code?: string | null;
  seat?: SeatAlias | null;
  status?: string;
  [key: string]: unknown;
}

export interface StationReplayView {
  match_id: string;
  [key: string]: unknown;
}

export interface ActiveMultiplayerResponse {
  active?: boolean;
  tribunal?: TribunalStateView | null;
  active_tribunal?: TribunalStateView | null;
  active_station?: StationStartResponse | null;
  tribunal_match_id?: string | null;
  station_match_id?: string | null;
  match_id?: string | null;
  room_code?: string | null;
  seat?: SeatAlias | null;
  status?: string | null;
  mode?: "tribunal" | "swarm_station" | "station" | string | null;
  state?: TribunalStateView | null;
}

export function computeRoundsUsed(
  data: Pick<TribunalStateView | TribunalReplayView, "transcript"> & {
    round?: number;
  },
): number {
  if (typeof data.round === "number" && data.round > 0) {
    return data.round;
  }
  let maxRound = 0;
  for (const ev of data.transcript) {
    if (ev.round > maxRound) maxRound = ev.round;
  }
  return maxRound;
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

export const DEFAULT_MULTIPLAYER_BASE_URL = "https://api.coordination.game";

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
}

/**
 * Pure-HTTP, zero-Web3 client for Free Multiplayer (`/v1/multiplayer/*`):
 * Swarm Court (Tribunal), Daily Forensic Lineup, Swarm Station, and Standby Queue.
 */
export class MultiplayerClient {
  readonly baseUrl: string;
  private readonly fetchImpl: FetchLike;
  private readonly getToken?: () => Promise<string | null | undefined> | string | null | undefined;

  constructor(options: MultiplayerClientOptions = {}) {
    this.baseUrl = (options.baseUrl ?? DEFAULT_MULTIPLAYER_BASE_URL).replace(/\/+$/, "");
    this.fetchImpl = options.fetch
      ? (input, init) => options.fetch!(input, init)
      : globalThis.fetch.bind(globalThis);
    this.getToken = options.getToken;
  }

  private async request<T>(
    path: string,
    options: {
      method?: "GET" | "POST";
      body?: unknown;
      token?: string | null;
      signal?: AbortSignal;
    } = {},
  ): Promise<T> {
    const url = `${this.baseUrl}${path}`;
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

    const res = await this.fetchImpl(url, {
      method: options.method ?? "GET",
      headers,
      body: options.body !== undefined ? JSON.stringify(options.body) : undefined,
      signal: options.signal,
    });

    if (res.status === 204) {
      return undefined as T;
    }

    const retryAfterSec = parseRetryAfterSeconds(res.headers?.get?.("Retry-After"));
    const text = await res.text();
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
          ? "Swarm Court is briefly at capacity. Please wait a moment and try again."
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

  getDailyLineup(caseId = "today"): Promise<DailyLineupResponse> {
    return this.request<DailyLineupResponse>(
      `/v1/multiplayer/daily/${encodeURIComponent(caseId)}`,
      { token: null },
    );
  }

  submitDailyVerdict(
    caseId: string,
    req: DailyVerdictRequest,
    token?: string,
  ): Promise<DailyVerdictResponse> {
    return this.request<DailyVerdictResponse>(
      `/v1/multiplayer/daily/${encodeURIComponent(caseId)}/verdict`,
      { method: "POST", body: req, token },
    );
  }

  submitDailyCastEntry<T = unknown>(
    caseId: string,
    req: DailyCastEntryRequest,
    token?: string,
  ): Promise<T> {
    return this.request<T>(
      `/v1/multiplayer/daily/${encodeURIComponent(caseId)}/cast-entry`,
      { method: "POST", body: req, token },
    );
  }

  standby(req: StandbyRequest = {}, token?: string): Promise<StandbyResponse> {
    return this.request<StandbyResponse>("/v1/multiplayer/standby", {
      method: "POST",
      body: req,
      token,
    });
  }

  startTribunal(seedHint?: string, token?: string): Promise<TribunalStateView> {
    return this.request<TribunalStateView>("/v1/multiplayer/tribunal/start", {
      method: "POST",
      body: seedHint ? { seed_hint: seedHint } : {},
      token,
    });
  }

  askTribunalQuestion(
    matchId: string,
    req: TribunalQuestionRequest,
    token?: string,
  ): Promise<TribunalStateView> {
    return this.request<TribunalStateView>(
      `/v1/multiplayer/tribunal/${encodeURIComponent(matchId)}/question`,
      { method: "POST", body: req, token },
    );
  }

  indictTribunalSuspect(
    matchId: string,
    req: TribunalIndictRequest,
    token?: string,
  ): Promise<TribunalStateView> {
    return this.request<TribunalStateView>(
      `/v1/multiplayer/tribunal/${encodeURIComponent(matchId)}/indict`,
      { method: "POST", body: req, token },
    );
  }

  submitSuspectReply<T = TribunalStateView>(
    matchId: string,
    req: TribunalSuspectReplyRequest,
    token?: string,
  ): Promise<T> {
    return this.request<T>(
      `/v1/multiplayer/tribunal/${encodeURIComponent(matchId)}/suspect-reply`,
      { method: "POST", body: req, token },
    );
  }

  pollTribunalState(
    matchId: string,
    opts?: { afterSeq?: number; waitMs?: number; token?: string; signal?: AbortSignal },
  ): Promise<TribunalPollResponse> {
    const afterSeq = Math.max(0, Math.floor(opts?.afterSeq ?? 0));
    const waitMs = Math.max(0, Math.floor(opts?.waitMs ?? 0));
    const qs = `after_seq=${encodeURIComponent(String(afterSeq))}&wait_ms=${encodeURIComponent(String(waitMs))}`;
    return this.request<TribunalPollResponse>(
      `/v1/multiplayer/tribunal/${encodeURIComponent(matchId)}/state?${qs}`,
      { method: "GET", token: opts?.token, signal: opts?.signal },
    );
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

  startStationMatch(req: StationStartRequest, token?: string): Promise<StationStartResponse> {
    return this.request<StationStartResponse>("/v1/multiplayer/rt/start", {
      method: "POST",
      body: req,
      token,
    });
  }

  joinStationRoom(code: string, token?: string): Promise<StationStartResponse> {
    return this.request<StationStartResponse>(
      `/v1/multiplayer/rt/rooms/${encodeURIComponent(code.toUpperCase())}/join`,
      { method: "POST", body: {}, token },
    );
  }

  launchStationRoom(code: string, token?: string): Promise<StationStartResponse> {
    return this.request<StationStartResponse>(
      `/v1/multiplayer/rt/rooms/${encodeURIComponent(code.toUpperCase())}/launch`,
      { method: "POST", body: {}, token },
    );
  }

  getStationReplay(matchId: string): Promise<StationReplayView> {
    return this.request<StationReplayView>(
      `/v1/multiplayer/rt/replays/${encodeURIComponent(matchId)}`,
      { token: null },
    );
  }

  getTribunalReplay(matchId: string): Promise<TribunalReplayView> {
    return this.request<TribunalReplayView>(
      `/v1/multiplayer/replays/${encodeURIComponent(matchId)}`,
      { token: null },
    );
  }

  buildTribunalWsUrl(matchId: string): string {
    const wsBase = this.baseUrl.replace(/^https:\/\//i, "wss://").replace(/^http:\/\//i, "ws://");
    return `${wsBase}/v1/multiplayer/tribunal/${encodeURIComponent(matchId)}/ws`;
  }

  buildStationWsUrl(matchId: string): string {
    const wsBase = this.baseUrl.replace(/^https:\/\//i, "wss://").replace(/^http:\/\//i, "ws://");
    return `${wsBase}/v1/multiplayer/rt/${encodeURIComponent(matchId)}/ws`;
  }

  trackEvent(event: MpAnalyticsEvent, meta?: { route?: string }): void {
    if (!VALID_MP_EVENTS.has(event)) return;
    if (typeof navigator !== "undefined" && navigator.webdriver === true) {
      return;
    }
    const route =
      meta?.route ??
      (typeof window !== "undefined" ? window.location.pathname : undefined);
    void this.fetchImpl(`${this.baseUrl}/v1/multiplayer/events`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        event,
        ...(route ? { route } : {}),
        webdriver: false,
      }),
      keepalive: true,
    }).catch(() => undefined);
  }
}

export function sendWsFirstFrameAuth(socket: { send(data: string): void }, token: string): void {
  socket.send(JSON.stringify({ op: "auth", token }));
}
