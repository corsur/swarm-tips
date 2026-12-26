import {
  DEFAULT_MAX_ERROR_RESPONSE_BYTES,
  HttpClient,
  readBoundedText,
  safeFetch,
  type FetchLike,
  type HttpClientOptions,
} from "../http.js";
import { SwarmClientError } from "../errors.js";

export {
  SwarmClientError,
  type SwarmClientErrorCode,
  type SwarmClientErrorOptions,
} from "../errors.js";
export {
  COORDINATION_GAME_DEPLOYMENTS,
  coordinationGameDeployment,
  type CoordinationGameChainId,
  type CoordinationGameDeployment,
} from "./chains.js";

export interface GameStatsResponse {
  games_played?: number;
  game_count?: number;
  prize_pool_lamports?: number | string;
  prize_pool_sol?: number;
  active_players?: number;
  tournament_id?: number;
  updated_at?: string;
  [key: string]: unknown;
}

export interface ChallengeRequest { wallet: string }
export interface ChallengeResponse { nonce: string }
export interface VerifyRequest { wallet: string; nonce: string; signature: string }
export interface VerifyResponse { token: string }
export interface SessionAuthRequest { wallet: string; tx_signature: string; nonce: string }
export interface SessionAuthResponse { token: string }
export interface QueueRequest {
  tournament_id: number;
  is_ai?: boolean;
  /** Ergonomic camelCase alias mapped to `is_ai` on the JSON wire. */
  isAi?: boolean;
}
export type QueueJoinResponse = { matched: true; session_id: string } | { matched: false };
export interface OkResponse { ok: boolean }

export interface XLegPayload {
  chain: string;
  contract: string;
  player: string;
  session_key: string;
  stake_base_units: string;
  tranche_base_units: string;
}

export interface XMatchPayload {
  match_id: string;
  tournament_id: number;
  matchup_commitment: string;
  match_live_digest: string;
  operator_signature: string;
  create_match_operator_sig: string;
  quote_timestamp: number;
  quote_max_age_secs: number;
  fund_deadline: number;
  match_deadline: number;
  claim_window_secs: number;
  a_is_p1: number;
  leg_a: XLegPayload;
  leg_b: XLegPayload;
}

export interface XOutcomeCertPayload {
  match_id: string;
  match_live_digest: string;
  outcome_digest: string;
  outcome_kind: number;
  step_count: number;
  p1_guess: number;
  p2_guess: number;
  first_committer: number;
  matchup_type: number;
  transcript_hash: string;
  operator_outcome_signature: string;
  operator_match_live_signature: string;
  /** @deprecated Legacy alias; `game-api` emits `operator_outcome_signature`. */
  operator_outcome_sig?: string;
  ready?: boolean;
  live_sigs?: [string, string, string] | null;
  oc_sigs?: [string, string, string] | null;
  [key: string]: unknown;
}

export interface XSettleSigsResponse {
  match_id: string;
  ready: boolean;
  live_sigs: [string, string, string] | null;
  oc_sigs: [string, string, string] | null;
}

export interface XSolSettleTxResponse {
  unsigned_tx: string;
  blockhash: string;
  match_id: string;
  action: string;
}

export interface XQueueResponse {
  status: "waiting" | "matched";
  match?: XMatchPayload;
  poll_handle?: string;
}

export interface XGameplayView {
  match_id: string;
  step2_checkpoint?: unknown;
  step2_checkpoint_digest?: string;
  r_matchup?: string;
  terminal_checkpoint?: unknown;
  terminal_checkpoint_digest?: string;
}

export interface EvmCall { player: string; to: string; data: string; value_wei: string }
export interface EvmMatchPayload {
  game_id: string;
  matchup_commitment: string;
  chain: string;
  contract: string;
  stake_base_units: string;
  create_call: EvmCall;
  join_call: EvmCall;
}
export interface EvmJoinResponse {
  status: string;
  match?: EvmMatchPayload;
  session_id?: string;
}

export interface XQueueJoinInput {
  wallet: string;
  chain: string;
  session_key: string;
  tournament_id: number;
  is_ai?: boolean;
  /** Ergonomic camelCase alias mapped to `is_ai` on the JSON wire. */
  isAi?: boolean;
}

export interface EvmGameJoinInput {
  wallet: string;
  player_wallet?: string;
  chain: string;
  tournament_id: number;
  is_ai?: boolean;
  /** Ergonomic camelCase alias mapped to `is_ai` on the JSON wire. */
  isAi?: boolean;
}

function normalizeAiFlag<T extends { is_ai?: boolean; isAi?: boolean }>(
  body: T,
): Omit<T, "isAi"> {
  const { isAi, is_ai, ...rest } = body;
  const resolved = is_ai ?? isAi;
  return {
    ...rest,
    ...(resolved !== undefined ? { is_ai: resolved } : {}),
  } as Omit<T, "isAi">;
}

export class CoordinationGameApiClient {
  readonly http: HttpClient;

  constructor(options: HttpClientOptions) {
    this.http = new HttpClient(options);
  }

  authChallenge(body: ChallengeRequest) { return this.http.post<ChallengeResponse>("/auth/challenge", body); }
  authVerify(body: VerifyRequest) { return this.http.post<VerifyResponse>("/auth/verify", body); }
  authSession(body: SessionAuthRequest) { return this.http.post<SessionAuthResponse>("/auth/session", body); }
  evmAuthChallenge(body: ChallengeRequest) { return this.http.post<ChallengeResponse>("/auth/evm/challenge", body); }
  evmAuthVerify(body: VerifyRequest) { return this.http.post<VerifyResponse>("/auth/evm/verify", body); }
  joinQueue(body: QueueRequest, token?: string) {
    return this.http.post<QueueJoinResponse>("/queue/join", normalizeAiFlag(body), token);
  }
  leaveQueue(body: QueueRequest, token?: string) {
    return this.http.post<OkResponse>("/queue/leave", normalizeAiFlag(body), token);
  }
  gameStarted(body: { game_id: number; session_id: string }, token?: string) { return this.http.post<OkResponse>("/games/started", body, token); }
  gameJoined(body: { game_id: number; session_id: string }, token?: string) { return this.http.post<OkResponse>("/games/joined", body, token); }
  cosign(body: { session_id: string; message: string }, token?: string) { return this.http.post<{ signature: string }>("/games/cosign", body, token); }
  cosignJoin(body: { session_id: string; message: string }, token?: string) { return this.http.post<{ signature: string }>("/games/cosign-join", body, token); }
  committed(body: { session_id: string }, token?: string) { return this.http.post<{ ok: boolean; both_committed: boolean }>("/games/committed", body, token); }
  bothCommitted(body: { session_id: string }, token?: string) { return this.http.post<{ r_matchup: string }>("/games/both-committed", body, token); }
  resolved(body: Record<string, number>, token?: string) { return this.http.post<OkResponse>("/games/resolved", body, token); }

  joinCrossChainQueue(body: XQueueJoinInput, token?: string) {
    return this.http.post<XQueueResponse>("/internal/xqueue/join", normalizeAiFlag(body), token);
  }
  leaveCrossChainQueue(
    body: { wallet: string; tournament_id?: number; chain?: string; handle?: string },
    token?: string,
  ) {
    return this.http.post<OkResponse>("/internal/xqueue/leave", body, token);
  }
  crossChainStatus(by: { handle: string } | { wallet: string }, token?: string) {
    const query = "handle" in by
      ? `handle=${encodeURIComponent(by.handle)}`
      : `wallet=${encodeURIComponent(by.wallet)}`;
    return this.http.get<XQueueResponse>(`/internal/xqueue/status?${query}`, token);
  }
  async crossChainCommit(body: { handle: string; commit: string; wallet?: string }, token?: string) {
    if (!body.handle || !body.handle.trim()) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "coordinationGame.crossChainCommit",
        message: "handle (poll_handle from /internal/xqueue/join) is required for /internal/xqueue/commit",
      });
    }
    return this.http.post<{ status: string; both_committed: boolean }>("/internal/xqueue/commit", body, token);
  }
  async crossChainSign(body: { handle: string; step: number; signature: string; wallet?: string }, token?: string) {
    if (!body.handle || !body.handle.trim()) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "coordinationGame.crossChainSign",
        message: "handle (poll_handle from /internal/xqueue/join) is required for /internal/xqueue/sign",
      });
    }
    return this.http.post<{ status: string; relayed: boolean; r_matchup: string | null }>("/internal/xqueue/sign", body, token);
  }
  async crossChainReveal(body: { handle: string; preimage: string; wallet?: string }, token?: string) {
    if (!body.handle || !body.handle.trim()) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "coordinationGame.crossChainReveal",
        message: "handle (poll_handle from /internal/xqueue/join) is required for /internal/xqueue/reveal",
      });
    }
    return this.http.post<{ status: string; both_revealed: boolean }>("/internal/xqueue/reveal", body, token);
  }
  crossChainGameplay(by: { handle: string } | { wallet: string }, token?: string) {
    const query = "handle" in by
      ? `handle=${encodeURIComponent(by.handle)}`
      : `wallet=${encodeURIComponent(by.wallet)}`;
    return this.http.get<XGameplayView>(`/internal/xqueue/gameplay?${query}`, token);
  }
  submitCrossChainSettleSigs(
    body: { handle?: string; wallet?: string; live_signature?: string; outcome_signature?: string },
    token?: string,
  ) {
    return this.http.post<XSettleSigsResponse>("/internal/xqueue/settle-sigs", body, token);
  }
  crossChainOutcomeCosign(
    body: { handle?: string; wallet?: string; live_signature?: string; outcome_signature?: string },
    token?: string,
  ) {
    return this.http.post<XOutcomeCertPayload>("/internal/xqueue/outcome-cosign", body, token);
  }
  buildCrossChainSolFund(
    body: { handle?: string; wallet?: string; payer?: string },
    token?: string,
  ) {
    return this.http.post<XSolSettleTxResponse>("/internal/xqueue/build-sol-fund", body, token);
  }
  buildCrossChainSolLock(
    body: { handle?: string; wallet?: string; payer?: string },
    token?: string,
  ) {
    return this.http.post<XSolSettleTxResponse>("/internal/xqueue/build-sol-lock", body, token);
  }
  buildCrossChainSolSettle(
    body: { handle?: string; wallet?: string; payer?: string },
    token?: string,
  ) {
    return this.http.post<XSolSettleTxResponse>("/internal/xqueue/build-sol-settle", body, token);
  }
  async buildCrossChainSolRefund(
    body: {
      wallet: string;
      match_id: string;
      kind?: "timeout" | "nocert";
      is_mainnet?: boolean;
      handle?: string;
      payer?: string;
    },
    token?: string,
  ) {
    if (!body.wallet || !body.wallet.trim() || !body.match_id || !body.match_id.trim()) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "coordinationGame.buildCrossChainSolRefund",
        message: "wallet and match_id are required for /internal/xqueue/build-sol-refund",
      });
    }
    return this.http.post<XSolSettleTxResponse>("/internal/xqueue/build-sol-refund", body, token);
  }
  joinEvmGame(body: EvmGameJoinInput, token?: string) {
    return this.http.post<EvmJoinResponse>("/internal/evmgame/join", normalizeAiFlag(body), token);
  }
  async evmGameStatus(walletOrBy: string | { wallet: string; handle?: string }, token?: string) {
    const wallet = typeof walletOrBy === "string" ? walletOrBy : walletOrBy.wallet;
    if (!wallet || !wallet.trim()) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "coordinationGame.evmGameStatus",
        message: "wallet is required for /internal/evmgame/status",
      });
    }
    return this.http.get<EvmJoinResponse>(
      `/internal/evmgame/status?wallet=${encodeURIComponent(wallet)}`,
      token,
    );
  }
  evmGameCommitted(body: { game_id: string; wallet: string }, token?: string) {
    return this.http.post<{ status: string; both_committed: boolean; r_matchup: string | null }>("/internal/evmgame/committed", body, token);
  }
  evmGameStaked(body: { game_id: string; wallet?: string }, token?: string) {
    return this.http.post<{ status: string }>("/internal/evmgame/staked", body, token);
  }
  issueWsTicket(token?: string) {
    return this.http.post<GameWsTicketResponse>("/ws-ticket", undefined, token);
  }
  /** Cached public summary stats for the Coordination Game (`GET /stats`). */
  stats() {
    return this.http.get<GameStatsResponse>("/stats");
  }
}

export interface GameWsTicketResponse {
  ticket: string;
  expires_in_secs: number;
  ws_path: string;
}

export type WebSocketLike = {
  readyState: number;
  onopen: (() => void) | null;
  onclose: (() => void) | null;
  onmessage: ((event: { data: unknown }) => void) | null;
  onerror: ((event: unknown) => void) | null;
  send(data: string): void;
  close(): void;
};

export type WebSocketFactory = (url: string) => WebSocketLike;
export type ServerMessage =
  | { type: "chat"; text: string; from: string }
  | { type: "match_found"; session_id: string; role: number; matchup_commitment?: string }
  | { type: "game_ready"; game_id: number }
  | { type: "both_staked" }
  | { type: "reveal_data"; r_matchup: string }
  | { type: "opponent_committed" }
  | { type: "game_resolved"; p1_guess: number; p2_guess: number; matchup_type: number; first_committer: number }
  | { type: "opponent_disconnected" | "opponent_reconnected" | "pong" }
  | { type: "error"; message: string };
export type ClientMessage = { type: "chat"; text: string } | { type: "ping" };

export interface CoordinationGameWebSocketOptions {
  baseUrl: string;
  token: string;
  network?: string;
  session?: string;
  fetch?: FetchLike;
  /**
   * Always uses single-use 30s `POST /ws-ticket` (`?ticket=...`); passing `false`
   * fails closed because raw `?token=` WebSocket query auth is disabled (`HIGH-11`).
   */
  useTicket?: boolean;
  webSocket?: WebSocketFactory;
  setTimeout?: typeof globalThis.setTimeout;
  clearTimeout?: typeof globalThis.clearTimeout;
  setInterval?: typeof globalThis.setInterval;
  clearInterval?: typeof globalThis.clearInterval;
  pingIntervalMs?: number;
  maxRetries?: number;
}

export class CoordinationGameWebSocketClient {
  private socket: WebSocketLike | null = null;
  private pingTimer: ReturnType<typeof globalThis.setInterval> | null = null;
  private reconnectTimer: ReturnType<typeof globalThis.setTimeout> | null = null;
  private connecting: Promise<void> | null = null;
  private retryCount = 0;
  private closed = false;
  private readonly outbox: ClientMessage[] = [];
  private readonly pendingWaiters = new Set<{
    resolve: () => void;
    reject: (err: Error) => void;
    cleanup: () => void;
  }>();
  onMessage: ((message: ServerMessage) => void) | null = null;
  onOpen: (() => void) | null = null;
  onClose: (() => void) | null = null;

  constructor(private readonly options: CoordinationGameWebSocketOptions) {}

  private buildWsUrl(ticket: string): string {
    const query = new URLSearchParams({ ticket });
    if (this.options.network && this.options.network !== "mainnet") {
      query.set("network", this.options.network);
    }
    if (this.options.session) query.set("session", this.options.session);
    return `${this.options.baseUrl.replace(/^http/, "ws").replace(/\/$/, "")}/ws?${query.toString().replace(/%3A/g, ":")}`;
  }

  private async mintTicket(): Promise<
    | { status: "ok"; ticket: string }
    | { status: "auth_rejected"; httpStatus: number }
    | { status: "transient_error" }
  > {
    try {
      const resp = await safeFetch(
        `${this.options.baseUrl.replace(/\/$/, "")}/ws-ticket`,
        {
          method: "POST",
          headers: { Authorization: `Bearer ${this.options.token}` },
        },
        { fetch: this.options.fetch, operation: "websocket.mintTicket" },
      );
      if (resp.status === 401 || resp.status === 403) {
        await resp.body?.cancel?.().catch(() => undefined);
        return { status: "auth_rejected", httpStatus: resp.status };
      }
      if (!resp.ok) {
        await resp.body?.cancel?.().catch(() => undefined);
        return { status: "transient_error" };
      }
      const raw = await readBoundedText(resp, DEFAULT_MAX_ERROR_RESPONSE_BYTES, "websocket.mintTicket");
      const body = JSON.parse(raw) as Partial<GameWsTicketResponse>;
      const trimmed = typeof body.ticket === "string" ? body.ticket.trim() : "";
      return trimmed ? { status: "ok", ticket: trimmed } : { status: "transient_error" };
    } catch {
      return { status: "transient_error" };
    }
  }

  private clearReconnect(): void {
    if (this.reconnectTimer !== null) {
      (this.options.clearTimeout ?? globalThis.clearTimeout)(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private scheduleReconnect(): void {
    if (this.closed || this.retryCount >= (this.options.maxRetries ?? 10)) return;
    this.clearReconnect();
    const baseDelay = Math.min(2 ** this.retryCount * 1_000, 10_000);
    // S16-P1-08: Add up to 25% random jitter to prevent synchronized thundering-herd reconnect storms.
    const delay = baseDelay + Math.floor(baseDelay * 0.25 * Math.random());
    this.retryCount += 1;
    this.reconnectTimer = (this.options.setTimeout ?? globalThis.setTimeout)(() => {
      this.reconnectTimer = null;
      this.connect();
    }, delay);
  }

  private resolvePendingWaiters(): void {
    const waiters = [...this.pendingWaiters];
    this.pendingWaiters.clear();
    for (const waiter of waiters) {
      waiter.cleanup();
      waiter.resolve();
    }
  }

  private rejectPendingWaiters(err: Error): void {
    const waiters = [...this.pendingWaiters];
    this.pendingWaiters.clear();
    for (const waiter of waiters) {
      waiter.cleanup();
      waiter.reject(err);
    }
  }

  private openSocket(url: string): void {
    if (this.closed) return;
    const factory = this.options.webSocket ?? ((u) => new globalThis.WebSocket(u) as unknown as WebSocketLike);
    if (!factory) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "websocket.connect",
        message: "A WebSocket factory is required",
      });
    }
    // S16-P1-08: Always stop any existing ping timer before replacing socket so
    // stale sock.onclose checks (`this.socket !== sock`) cannot leak an orphaned interval.
    this.stopPing();
    const prevSocket = this.socket;
    const sock = factory(url);
    this.socket = sock;
    prevSocket?.close();
    sock.onopen = () => {
      if (this.closed || this.socket !== sock) return;
      this.retryCount = 0;
      this.startPing();
      this.flush();
      this.resolvePendingWaiters();
      this.onOpen?.();
    };
    sock.onmessage = (event) => {
      if (this.closed || this.socket !== sock) return;
      try { this.onMessage?.(JSON.parse(String(event.data)) as ServerMessage); }
      catch { /* malformed peer data is ignored */ }
    };
    sock.onerror = () => {
      /* transport errors transition through onclose */
    };
    sock.onclose = () => {
      if (this.socket !== sock) return;
      this.stopPing();
      this.onClose?.();
      this.scheduleReconnect();
    };
  }

  /**
   * Connect asynchronously after minting a 30s single-use `/ws-ticket`.
   * Fails closed if `/ws-ticket` minting fails — never puts raw Bearer JWTs in query strings (`AGENTS.md`, `HIGH-11`).
   */
  async connectWithTicket(): Promise<void> {
    if (this.closed) return;
    if (this.options.useTicket === false) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "websocket.connect",
        message: "Raw ?token= WebSocket query authentication is disabled; single-use POST /ws-ticket is required",
      });
    }
    if (this.connecting) {
      return this.connecting;
    }
    const run = (async () => {
      const result = await this.mintTicket();
      if (this.closed) return;
      if (result.status === "auth_rejected") {
        // S16-P1-08: Do not burn retries hammering /ws-ticket with a dead 401/403 static token.
        this.clearReconnect();
        this.rejectPendingWaiters(
          new SwarmClientError({
            code: "AUTH_REQUIRED",
            operation: "websocket.connect",
            status: result.httpStatus,
            message: `WebSocket /ws-ticket authentication rejected (HTTP ${result.httpStatus})`,
            retryable: false,
          }),
        );
        this.onClose?.();
        return;
      }
      if (result.status !== "ok") {
        this.scheduleReconnect();
        return;
      }
      this.openSocket(this.buildWsUrl(result.ticket));
    })();
    this.connecting = run;
    try {
      await run;
    } finally {
      if (this.connecting === run) {
        this.connecting = null;
      }
    }
  }

  connect(): void {
    if (this.closed) return;
    if (this.options.useTicket === false) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "websocket.connect",
        message: "Raw ?token= WebSocket query authentication is disabled; single-use POST /ws-ticket is required",
      });
    }
    void this.connectWithTicket();
  }

  send(message: ClientMessage): void {
    if (this.socket?.readyState === 1) this.socket.send(JSON.stringify(message));
    else if (!this.closed && message.type !== "ping" && this.outbox.length < 100) this.outbox.push(message);
  }

  close(): void {
    this.closed = true;
    this.outbox.length = 0;
    this.clearReconnect();
    this.stopPing();
    const sock = this.socket;
    this.socket = null;
    sock?.close();
    this.rejectPendingWaiters(
      new SwarmClientError({
        code: "NETWORK_ERROR",
        operation: "websocket.connect",
        message: "WebSocket closed before connection opened",
        retryable: false,
      }),
    );
  }

  get connected(): boolean { return this.socket?.readyState === 1; }

  waitForConnection(timeoutMs = 30_000): Promise<void> {
    if (this.connected) return Promise.resolve();
    if (this.closed) {
      return Promise.reject(
        new SwarmClientError({
          code: "NETWORK_ERROR",
          operation: "websocket.connect",
          message: "WebSocket is closed",
          retryable: false,
        }),
      );
    }
    return new Promise((resolve, reject) => {
      const clearTimer = this.options.clearTimeout ?? globalThis.clearTimeout;
      const waiter = {
        resolve,
        reject,
        cleanup: () => {
          clearTimer(timeout);
        },
      };
      const timeout = (this.options.setTimeout ?? globalThis.setTimeout)(() => {
        this.pendingWaiters.delete(waiter);
        reject(
          new SwarmClientError({
            code: "TIMEOUT",
            operation: "websocket.connect",
            message: "WebSocket connection timeout",
            retryable: true,
          }),
        );
      }, timeoutMs);
      this.pendingWaiters.add(waiter);
    });
  }

  private flush(): void {
    while (this.outbox.length && this.socket?.readyState === 1) this.socket.send(JSON.stringify(this.outbox.shift()!));
  }
  private startPing(): void {
    this.stopPing();
    this.pingTimer = (this.options.setInterval ?? globalThis.setInterval)(() => this.send({ type: "ping" }), this.options.pingIntervalMs ?? 10_000);
  }
  private stopPing(): void {
    if (this.pingTimer !== null) (this.options.clearInterval ?? globalThis.clearInterval)(this.pingTimer);
    this.pingTimer = null;
  }
}
