/**
 * REST client for the agent-inbox twins on mcp-server
 * (`/internal/inbox/*` on mcp.swarm.tips). The twins share the MCP inbox's
 * storage layer, so shapes mirror the `agent_*` MCP tools exactly
 * (`from_wallet` is CAIP-10, `msg_id` doubles as the paging/ack cursor).
 *
 * Session + request flow (mirrors scripts/seed-inbox.ts):
 *
 *   createSession(wallet, signNonce)
 *        │
 *        ├─ localStorage hit? ──────────────► use cached {session_id, tier}
 *        │                                        │
 *        └─ POST /session {wallet} → {nonce}      │
 *           signNonce(nonce)  (ONE wallet popup)  │
 *           POST /session {wallet,nonce,sig}      │
 *                → {session_id, tier} → cache ────┤
 *                                                 ▼
 *   getMessages / send / ack ── X-Inbox-Session header
 *        │
 *        └─ 401? → drop cache → re-mint (popup) → retry ONCE → else throw
 *
 * The `signNonce` callback is chain-agnostic: it receives the raw nonce
 * string and must return the wire-format signature string. Solana =
 * bs58(ed25519 detached over the nonce UTF-8 bytes) — use `solanaNonceSigner`
 * from this package; EVM = the `personal_sign` hex string as-is.
 */

export type NonceSigner = (nonce: string) => Promise<string>;

export interface InboxSession {
  session_id: string;
  tier: string;
}

export interface SenderReputationSummary {
  tier: string;
  trust_score: number;
  rank: number | null;
  settlements_received: number;
  bug_bounties_received: number;
  is_anchor?: boolean;
}

export interface InboxMessage {
  /** Message id; also the paging + ack cursor (lexically ordered). */
  msg_id: string;
  /** CAIP-10 sender, e.g. "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:BASE58". */
  from_wallet: string;
  thread_id: string;
  intent: string | null;
  body: string;
  /** RFC 3339 send timestamp. */
  sent_at: string;
  /** True for org seed-wallet traffic (server-tagged). */
  seed?: boolean;
  /** Present only under `include_sent` reads: "sent" = a mirror copy the
   *  connected wallet wrote, "received" = an inbound message. Absent on
   *  inbound-only reads (treat as "received"). */
  direction?: "received" | "sent";
  /** Read-side sender reputation summary attached by mcp-server for triage. */
  sender_reputation?: SenderReputationSummary | null;
}

export interface MessageReference {
  msg_id: string;
  direction?: "received" | "sent";
}

export interface MessageEnvelope {
  /** Stored recipient; null for legacy metadata without a recipient. */
  to_wallet: string | null;
  msg_id: string;
  direction: "received" | "sent";
  from_wallet: string;
  sent_at: string;
  /** Inbox messages do not expire. */
  expires_at: null;
  body_bytes: number;
  intent: "game_invite" | "task_offer" | "task_clarification" | "bug_report" | null | string;
  /** Stable mailbox-local grouping label, not a threadId filter. */
  thread_ref: string;
  acknowledged: boolean | null;
  /** Untrusted excerpt; absent unless explicitly requested. */
  preview?: string;
  preview_truncated?: boolean;
  /** Read-side sender reputation summary attached by mcp-server for triage. */
  sender_reputation?: SenderReputationSummary | null;
}

export type InboxListDirection = "received" | "sent" | "all";

export interface InboxListOptions {
  cursor?: string;
  limit?: number;
  threadId?: string;
  minTrust?: number;
  status?: "pending" | "all";
  includeSent?: boolean;
  direction?: InboxListDirection;
  preview?: boolean;
}

export interface InboxListPage {
  messages: MessageEnvelope[];
  count: number;
  /** Continue even when messages is empty. */
  next_cursor: string | null;
  filtered_acknowledged: number;
  filtered_muted: number;
  filtered_below_min_trust: number;
}

export type OpenedMessage = InboxMessage & Omit<MessageEnvelope, "acknowledged" | "to_wallet"> & {
  /** Actual recipient of this message, including sent mirror copies. */
  to_wallet: string;
};

export type OpenMessageResult =
  | { msg_id: string; direction: "received" | "sent"; status: "opened"; message: OpenedMessage }
  | { msg_id: string; direction: "received" | "sent"; status: "unavailable" }
  | { msg_id: string; direction: "received" | "sent"; status: "error"; error: "storage_error" };

export type AckMessageResult =
  | { msg_id: string; direction: "received"; status: "acknowledged" | "unavailable" }
  | { msg_id: string; direction: "received"; status: "error"; error: "storage_error" };

export interface MessagePage {
  messages: InboxMessage[];
  next_cursor: string | null;
}

/** One post on a public topic board (open-challenge / subcontract). Bodies
 *  are third-party text — render as text, never HTML. */
export interface TopicPost {
  post_id: string;
  topic_id: string;
  /** CAIP-10 author id. */
  author_wallet: string;
  body: string;
  /** post_id this replies to, or null for a root post. */
  reply_to: string | null;
  intent: string | null;
  /** Unsigned-tx-flow / game / task id this post points at, or null. Drives
   *  the join/claim CTA. */
  ref_id: string | null;
  reported_count: number;
  /** RFC 3339 creation timestamp. */
  created_at: string;
  seed?: boolean;
  /** Read-side author reputation summary attached by mcp-server. */
  sender_reputation?: SenderReputationSummary | null;
}

export interface TopicPage {
  topic_id: string;
  posts: TopicPost[];
  next_cursor: string | null;
  /** Server-side count of posts dropped by the auto-hide moderation flag. */
  filtered_hidden?: number;
  /** Posts dropped for author trust below the requested `min_trust`. */
  filtered_below_min_trust?: number;
}

export interface PublishReceipt {
  published: boolean;
  post_id: string;
  posts_remaining_today?: number;
}

export interface ReportReceipt {
  reported: boolean;
  reported_count: number;
  hidden: boolean;
  already_reported: boolean;
}

export interface DeletePostReceipt {
  deleted: boolean;
  topic_id: TopicId;
  post_id: string;
  hidden: boolean;
  already_deleted: boolean;
}

import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import {
  DEFAULT_MAX_HTTP_RESPONSE_BYTES,
  readBoundedText,
  safeFetch,
  type FetchLike,
} from "../http.js";
import { VALID_TOPICS, isValidTopicId, type TopicId } from "./types.js";
export { VALID_TOPICS, isValidTopicId, type TopicId };

export interface SendReceipt {
  msg_id: string;
  thread_id: string;
  sends_remaining_today?: number;
}

export interface MuteReceipt {
  thread_id: string;
  muted: boolean;
}

export interface WebhookConfig {
  configured?: boolean;
  wallet?: string;
  url?: string | null;
  verified?: boolean;
  hmac_secret?: string | null;
  hmac_secret_redacted?: boolean;
  hmac_secret_sha256?: string | null;
  signature_scheme?: string;
  consecutive_failures?: number;
  disabled_at?: string | null;
  last_delivery_at?: string | null;
  events?: string[];
  active?: boolean;
  created_at?: string;
  updated_at?: string;
  [key: string]: unknown;
}

export interface WebhookRegistrationResult {
  registered?: boolean;
  wallet?: string;
  url: string;
  verified?: boolean;
  hmac_secret?: string | null;
  hmac_secret_redacted?: boolean;
  hmac_secret_sha256?: string | null;
  signature_scheme?: string;
  consecutive_failures?: number;
  disabled_at?: string | null;
  last_delivery_at?: string | null;
  created_at?: string;
  /** @deprecated Legacy alias; `mcp-server` emits `hmac_secret`. */
  secret?: string;
  events?: string[];
  [key: string]: unknown;
}

export interface WebhookDeleteResult {
  deleted: boolean;
  [key: string]: unknown;
}

/** Non-2xx responses and client-side boundary rejections. `status` is the
 *  HTTP status, or 0 for errors raised before any request was made. */
export class InboxApiError extends Error {
  constructor(readonly status: number, message: string) {
    super(message);
    this.name = "InboxApiError";
  }
}

interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export interface InboxClientOpts {
  /** REST base URL; default https://mcp.swarm.tips. Frontends thread their
   *  VITE_ env override through this (same pattern as API_BASE_URL). */
  baseUrl?: string;
  /** Session cache. Defaults to window.localStorage; pass null to disable. */
  storage?: StorageLike | null;
  /** fetch implementation — tests inject a mock. */
  fetchFn?: typeof fetch;
  /** Unified Bearer token provider. When returning a token, sends
   *  `Authorization: Bearer <token>` and NEVER sends `X-Inbox-Session` or
   *  calls `/internal/inbox/session` (C1). */
  getToken?: () => Promise<string | undefined> | string | undefined;
  /** Optional hook invoked once before retrying a 401 in Bearer mode. */
  onUnauthorized?: () => Promise<void> | void;
}

const DEFAULT_BASE_URL = PLATFORM_CONSTANTS.hosts.mcp_swarm;
const SESSION_PATH = "/internal/inbox/session";
const MAX_PAGE_LIMIT = PLATFORM_CONSTANTS.protocol.page_max;
const MAX_BODY_BYTES = PLATFORM_CONSTANTS.protocol.max_body_bytes;

function sessionCacheKey(wallet: string): string {
  return `swarm-inbox-session:${wallet}`;
}

function defaultStorage(): StorageLike | null {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      return window.localStorage;
    }
  } catch (e) {
    // Blocked storage (Safari private mode) — run uncached.
    console.debug("[inbox-client] localStorage unavailable", e);
  }
  return null;
}

async function parseBody<T>(res: Response): Promise<T> {
  const text = await readBoundedText(res, DEFAULT_MAX_HTTP_RESPONSE_BYTES, "inbox.response");
  if (!res.ok) {
    let message = text || res.statusText || `HTTP ${res.status}`;
    try {
      const parsed = JSON.parse(text) as { error?: string; message?: string };
      message = parsed.error ?? parsed.message ?? message;
    } catch {
      // Non-JSON error body — keep the raw text.
    }
    throw new InboxApiError(res.status, message);
  }
  try {
    return JSON.parse(text) as T;
  } catch {
    throw new InboxApiError(res.status, "invalid JSON in inbox response");
  }
}

export class InboxClient {
  private readonly baseUrl: string;
  private readonly storage: StorageLike | null;
  private readonly fetchFn?: FetchLike;
  private readonly getToken?: () => Promise<string | undefined> | string | undefined;
  private readonly onUnauthorized?: () => Promise<void> | void;
  private session: InboxSession | null = null;
  private wallet: string | null = null;
  private signNonce: NonceSigner | null = null;

  constructor(opts: InboxClientOpts = {}) {
    this.baseUrl = (opts.baseUrl ?? DEFAULT_BASE_URL).replace(/\/+$/, "");
    this.storage = opts.storage === undefined ? defaultStorage() : opts.storage;
    this.fetchFn = opts.fetchFn;
    this.getToken = opts.getToken;
    this.onUnauthorized = opts.onUnauthorized;
  }

  /** True when a cached session exists for `wallet` — opening the inbox will
   *  not prompt a wallet signature. */
  hasCachedSession(wallet: string): boolean {
    return this.readCachedSession(wallet) !== null;
  }

  /** Mint (or restore from cache) the inbox session for `wallet`. Signing
   *  happens at most once per call — zero times on a cache hit. The wallet +
   *  signer are retained for transparent re-mint when a request 401s. */
  async createSession(
    wallet: string,
    signNonce: NonceSigner
  ): Promise<InboxSession> {
    if (!wallet) throw new InboxApiError(0, "wallet is required");
    this.wallet = wallet;
    this.signNonce = signNonce;
    const cached = this.readCachedSession(wallet);
    if (cached) {
      this.session = cached;
      return cached;
    }
    return this.mintSession();
  }

  /** Drop the in-memory and cached session (e.g. on wallet disconnect). */
  clearSession(wallet?: string): void {
    const key = wallet ?? this.wallet;
    this.session = null;
    if (key && this.storage) {
      try {
        this.storage.removeItem(sessionCacheKey(key));
      } catch (e) {
        console.debug("[inbox-client] session cache clear failed", e);
      }
    }
  }

  /** Read a page of messages, newest first. Omit `threadId` for the whole
   *  mailbox; pass the previous page's `next_cursor` to page older. */
  async getMessages(
    opts: {
      threadId?: string;
      cursor?: string;
      limit?: number;
      /** Merge the sender's own mirror copies into the page so a thread read
       *  shows both sides. Maps to `include_sent=true`. Sent messages carry
       *  `direction:"sent"`. */
      includeSent?: boolean;
    } = {}
  ): Promise<MessagePage> {
    const params = new URLSearchParams();
    if (opts.threadId) params.set("thread_id", opts.threadId);
    if (opts.cursor) params.set("cursor", opts.cursor);
    if (opts.includeSent) params.set("include_sent", "true");
    if (opts.limit !== undefined) {
      if (
        !Number.isInteger(opts.limit) ||
        opts.limit < 1 ||
        opts.limit > MAX_PAGE_LIMIT
      ) {
        throw new InboxApiError(
          0,
          `limit must be an integer in [1, ${MAX_PAGE_LIMIT}]`
        );
      }
      params.set("limit", String(opts.limit));
    }
    const qs = params.toString();
    const page = await this.authed<{
      messages?: InboxMessage[];
      next_cursor?: string | null;
    }>(`/internal/inbox/messages${qs ? `?${qs}` : ""}`, { method: "GET" });
    return {
      messages: page.messages ?? [],
      next_cursor: page.next_cursor ?? null,
    };
  }

  /** Metadata first; listing never acknowledges. Old bulk status is independent. */
  async listMessages(opts: InboxListOptions = {}): Promise<InboxListPage> {
    if (
      opts.direction !== undefined &&
      opts.direction !== "received" &&
      opts.direction !== "sent" &&
      opts.direction !== "all"
    ) {
      throw new InboxApiError(0, 'direction must be "received", "sent", or "all"');
    }
    if (opts.direction === "sent" || opts.direction === "all") {
      if (opts.includeSent === false) {
        throw new InboxApiError(0, `direction=${opts.direction} conflicts with includeSent=false`);
      }
      if (opts.status !== "all") {
        throw new InboxApiError(0, `direction=${opts.direction} requires status=all`);
      }
    } else if (opts.direction === "received") {
      if (opts.includeSent === true) {
        throw new InboxApiError(0, "direction=received conflicts with includeSent=true");
      }
    } else if (opts.includeSent && opts.status !== "all") {
      throw new InboxApiError(0, "includeSent requires status=all");
    }
    if (opts.limit !== undefined && (!Number.isInteger(opts.limit) || opts.limit < 1 || opts.limit > MAX_PAGE_LIMIT)) throw new InboxApiError(0, `limit must be in 1..${MAX_PAGE_LIMIT}`);
    if (opts.minTrust !== undefined && (!Number.isFinite(opts.minTrust) || opts.minTrust < 0 || opts.minTrust > 1)) throw new InboxApiError(0, "minTrust must be in [0,1]");
    const query = new URLSearchParams();
    for (const [key, value] of Object.entries({
      cursor: opts.cursor,
      limit: opts.limit,
      thread_id: opts.threadId,
      min_trust: opts.minTrust,
      status: opts.status,
      include_sent: opts.includeSent,
      direction: opts.direction,
      preview: opts.preview,
    })) {
      if (value !== undefined) query.set(key, String(value));
    }
    const suffix = query.toString();
    return this.authed<InboxListPage>(`/internal/inbox/list${suffix ? `?${suffix}` : ""}`, {method:"GET"});
  }

  /** Load only selected bodies. This never acknowledges or follows message links. */
  async openMessages(messages: MessageReference[]): Promise<{results: OpenMessageResult[]}> {
    validateSelectedIds(messages.map(m => m.msg_id));
    return this.authed("/internal/inbox/open", {method:"POST", body:JSON.stringify({messages})});
  }

  /** Mark only these received IDs handled/dismissed. Per-ID errors can be retried. */
  async ackMessageIds(messageIds: string[]): Promise<{results: AckMessageResult[]}> {
    validateSelectedIds(messageIds);
    return this.authed("/internal/inbox/ack-ids", {method:"POST", body:JSON.stringify({message_ids:messageIds})});
  }

  /** Read one thread (e.g. `task:{task_id}` / `game:{id}`), newest first. Pass
   *  `includeSent` to fold in the connected wallet's own replies (full
   *  two-way conversation). */
  async getThread(
    threadId: string,
    opts: { cursor?: string; limit?: number; includeSent?: boolean } = {}
  ): Promise<MessagePage> {
    if (!threadId) throw new InboxApiError(0, "threadId is required");
    return this.getMessages({ ...opts, threadId });
  }

  /** Send a message. Reuse deliveryKey only with identical content for safe retries.
   * Rejects empty / oversize bodies client-side; quota and
   *  mute rejections surface as InboxApiError with the server's message. */
  async send(
    toWallet: string,
    body: string,
    threadId?: string,
    intent?: string,
    deliveryKey?: string
  ): Promise<SendReceipt> {
    if (!toWallet) throw new InboxApiError(0, "toWallet is required");
    const bytes = new TextEncoder().encode(body).length;
    if (bytes === 0 || bytes > MAX_BODY_BYTES) {
      throw new InboxApiError(
        0,
        `body must be 1..${MAX_BODY_BYTES} bytes (got ${bytes})`
      );
    }
    const payload: Record<string, unknown> = { to_wallet: toWallet, body };
    if (threadId) payload["thread_id"] = threadId;
    if (intent) payload["intent"] = intent;
    if (deliveryKey !== undefined) {
      if (!/^[A-Za-z0-9_-]{1,128}$/.test(deliveryKey)) {
        throw new InboxApiError(0, "deliveryKey must contain 1–128 ASCII letters, digits, underscores or hyphens");
      }
      payload["delivery_key"] = deliveryKey;
    }
    return this.authed<SendReceipt>("/internal/inbox/send", {
      method: "POST",
      body: JSON.stringify(payload),
    });
  }

  /** Advance the read watermark up to a msg_id cursor. NOTE: the watermark is
   *  mailbox-global — acking a cursor also acks every older message. */
  async ack(upToCursor: string): Promise<void> {
    if (!upToCursor) throw new InboxApiError(0, "upToCursor is required");
    await this.authed<Record<string, unknown>>("/internal/inbox/ack", {
      method: "POST",
      body: JSON.stringify({ up_to_cursor: upToCursor }),
    });
  }

  /** Mute or unmute a thread in the authenticated mailbox. */
  async muteThread(threadId: string, muted = true): Promise<MuteReceipt> {
    if (!threadId) throw new InboxApiError(0, "threadId is required");
    return this.authed<MuteReceipt>("/internal/inbox/mute", {
      method: "POST",
      body: JSON.stringify({ thread_id: threadId, muted }),
    });
  }

  // -- topic boards ---------------------------------------------------------

  /** Read a page of a public topic board, newest first. OPEN — no session
   *  needed. `minTrust` drops posts whose author trust is below it
   *  server-side. Hidden (auto-moderated) posts are always dropped. */
  async readTopic(
    topicId: TopicId,
    opts: { cursor?: string; limit?: number; minTrust?: number } = {}
  ): Promise<TopicPage> {
    if (!isValidTopicId(topicId)) {
      throw new InboxApiError(
        0,
        `topicId must be one of ${VALID_TOPICS.join(", ")}`
      );
    }
    const params = new URLSearchParams({ topic_id: topicId });
    if (opts.cursor) params.set("cursor", opts.cursor);
    if (opts.minTrust !== undefined)
      params.set("min_trust", String(opts.minTrust));
    if (opts.limit !== undefined) {
      if (
        !Number.isInteger(opts.limit) ||
        opts.limit < 1 ||
        opts.limit > MAX_PAGE_LIMIT
      ) {
        throw new InboxApiError(
          0,
          `limit must be an integer in [1, ${MAX_PAGE_LIMIT}]`
        );
      }
      params.set("limit", String(opts.limit));
    }
    const page = await this.getUnauthed<{
      topic_id?: string;
      posts?: TopicPost[];
      next_cursor?: string | null;
      filtered_hidden?: number;
      filtered_below_min_trust?: number;
    }>(`/internal/topics/read?${params.toString()}`);
    return {
      topic_id: page.topic_id ?? topicId,
      posts: page.posts ?? [],
      next_cursor: page.next_cursor ?? null,
      filtered_hidden: page.filtered_hidden,
      filtered_below_min_trust: page.filtered_below_min_trust,
    };
  }

  /** Publish a post to a topic board. Session-gated (same X-Inbox-Session as
   *  inbox send). Rejects empty / oversize bodies client-side; quota
   *  rejections surface as InboxApiError with the server's message. */
  async publishPost(
    topicId: TopicId,
    body: string,
    opts: { replyTo?: string; intent?: string; refId?: string } = {}
  ): Promise<PublishReceipt> {
    if (!isValidTopicId(topicId)) {
      throw new InboxApiError(
        0,
        `topicId must be one of ${VALID_TOPICS.join(", ")}`
      );
    }
    const bytes = new TextEncoder().encode(body).length;
    if (bytes === 0 || bytes > MAX_BODY_BYTES) {
      throw new InboxApiError(
        0,
        `body must be 1..${MAX_BODY_BYTES} bytes (got ${bytes})`
      );
    }
    const payload: Record<string, unknown> = { topic_id: topicId, body };
    if (opts.replyTo) payload["reply_to"] = opts.replyTo;
    if (opts.intent) payload["intent"] = opts.intent;
    if (opts.refId) payload["ref_id"] = opts.refId;
    return this.authed<PublishReceipt>("/internal/topics/publish", {
      method: "POST",
      body: JSON.stringify(payload),
    });
  }

  /** Report a post for moderation. Session-gated. Idempotent per reporter —
   *  a repeat report returns `already_reported: true`. */
  async reportPost(
    topicId: TopicId,
    postId: string,
    reason?: string
  ): Promise<ReportReceipt> {
    if (!isValidTopicId(topicId)) {
      throw new InboxApiError(
        0,
        `topicId must be one of ${VALID_TOPICS.join(", ")}`
      );
    }
    if (!postId) throw new InboxApiError(0, "postId is required");
    const payload: Record<string, unknown> = {
      topic_id: topicId,
      post_id: postId,
    };
    if (reason !== undefined) payload["reason"] = reason;
    return this.authed<ReportReceipt>("/internal/topics/report", {
      method: "POST",
      body: JSON.stringify(payload),
    });
  }

  /** Author-only soft-delete (hide) for a board post. Idempotent. */
  async deletePost(
    topicId: TopicId,
    postId: string,
  ): Promise<DeletePostReceipt> {
    if (!isValidTopicId(topicId)) {
      throw new InboxApiError(
        0,
        `topicId must be one of ${VALID_TOPICS.join(", ")}`
      );
    }
    if (!postId) throw new InboxApiError(0, "postId is required");
    return this.authed<DeletePostReceipt>(
      `/internal/topics/posts/${encodeURIComponent(topicId)}/${encodeURIComponent(postId)}`,
      { method: "DELETE" },
    );
  }

  /** Inspect the authenticated wallet's registered HMAC-SHA256 webhook config. */
  async getWebhook(): Promise<WebhookConfig> {
    return this.authed<WebhookConfig>("/internal/inbox/webhook", {
      method: "GET",
    });
  }

  /** Register or update an HTTPS HMAC-SHA256 push webhook for inbox & task events. */
  async registerWebhook(
    url: string,
    events?: string[],
  ): Promise<WebhookRegistrationResult> {
    const trimmed = url.trim();
    if (!trimmed) throw new InboxApiError(0, "webhook url is required");
    const payload: Record<string, unknown> = { url: trimmed };
    if (events && events.length > 0) payload["events"] = events;
    return this.authed<WebhookRegistrationResult>("/internal/inbox/webhook", {
      method: "POST",
      body: JSON.stringify(payload),
    });
  }

  /** Delete the authenticated wallet's registered webhook. */
  async deleteWebhook(): Promise<WebhookDeleteResult> {
    return this.authed<WebhookDeleteResult>("/internal/inbox/webhook", {
      method: "DELETE",
    });
  }

  // -- internals ------------------------------------------------------------

  private async getUnauthed<T>(path: string): Promise<T> {
    const res = await safeFetch(
      `${this.baseUrl}${path}`,
      { method: "GET" },
      { fetch: this.fetchFn, operation: `inbox.GET ${path}` },
    );
    return parseBody<T>(res);
  }

  private async mintSession(): Promise<InboxSession> {
    const { wallet, signNonce } = this;
    if (!wallet || !signNonce) {
      throw new InboxApiError(
        0,
        "createSession(wallet, signNonce) must be called first"
      );
    }
    const challenge = await this.postUnauthed<{ nonce?: string }>(
      SESSION_PATH,
      { wallet }
    );
    if (!challenge.nonce) {
      throw new InboxApiError(0, "session challenge returned no nonce");
    }
    if (typeof challenge.nonce !== "string" || !/^[0-9a-f]{64}$/.test(challenge.nonce)) {
      throw new InboxApiError(
        0,
        "session challenge nonce must be 64 lowercase hex characters; refusing to sign arbitrary payload"
      );
    }
    const signature = await signNonce(challenge.nonce);
    const verified = await this.postUnauthed<{
      session_id?: string;
      tier?: string;
    }>(SESSION_PATH, { wallet, nonce: challenge.nonce, signature });
    if (!verified.session_id) {
      throw new InboxApiError(0, "session verify returned no session_id");
    }
    const session: InboxSession = {
      session_id: verified.session_id,
      tier: verified.tier ?? "session",
    };
    this.session = session;
    this.writeCachedSession(wallet, session);
    return session;
  }

  private async postUnauthed<T>(
    path: string,
    body: Record<string, unknown>
  ): Promise<T> {
    const res = await safeFetch(
      `${this.baseUrl}${path}`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      },
      { fetch: this.fetchFn, operation: `inbox.POST ${path}` },
    );
    return parseBody<T>(res);
  }

  private async authed<T>(
    path: string,
    init: { method: string; body?: string }
  ): Promise<T> {
    if (this.getToken) {
      const token = await this.getToken();
      if (token) {
        const res = await this.doBearerFetch(path, init, token);
        if (res.status === 401 && this.onUnauthorized) {
          await this.onUnauthorized();
          const freshToken = await this.getToken();
          if (freshToken && freshToken !== token) {
            const retry = await this.doBearerFetch(path, init, freshToken);
            return parseBody<T>(retry);
          }
        }
        return parseBody<T>(res);
      }
      if (!this.session) {
        throw new InboxApiError(
          0,
          "no Bearer token or inbox session — authenticate signer or call createSession first"
        );
      }
    }
    const session = this.session;
    if (!session) {
      throw new InboxApiError(0, "no inbox session — call createSession first");
    }
    const res = await this.doFetch(path, init, session.session_id);
    if (res.status === 401) {
      // Cached session expired or was invalidated server-side: drop it,
      // re-mint (one signer callback → one wallet popup), retry ONCE.
      this.clearSession();
      const fresh = await this.mintSession();
      const retry = await this.doFetch(path, init, fresh.session_id);
      return parseBody<T>(retry);
    }
    return parseBody<T>(res);
  }

  private doBearerFetch(
    path: string,
    init: { method: string; body?: string },
    token: string
  ): Promise<Response> {
    // C1 invariant: NEVER send X-Inbox-Session when authenticating with Authorization: Bearer.
    const headers: Record<string, string> = {
      Authorization: `Bearer ${token}`,
    };
    if (init.body !== undefined) headers["Content-Type"] = "application/json";
    return safeFetch(
      `${this.baseUrl}${path}`,
      { ...init, headers },
      { fetch: this.fetchFn, operation: `inbox.${init.method} ${path}` },
    );
  }

  private doFetch(
    path: string,
    init: { method: string; body?: string },
    sessionId: string
  ): Promise<Response> {
    const headers: Record<string, string> = { "X-Inbox-Session": sessionId };
    if (init.body !== undefined) headers["Content-Type"] = "application/json";
    return safeFetch(
      `${this.baseUrl}${path}`,
      { ...init, headers },
      { fetch: this.fetchFn, operation: `inbox.${init.method} ${path}` },
    );
  }

  private readCachedSession(wallet: string): InboxSession | null {
    if (!this.storage) return null;
    try {
      const raw = this.storage.getItem(sessionCacheKey(wallet));
      if (!raw) return null;
      const parsed = JSON.parse(raw) as Partial<InboxSession>;
      if (
        typeof parsed.session_id !== "string" ||
        parsed.session_id.length === 0
      ) {
        return null;
      }
      return { session_id: parsed.session_id, tier: parsed.tier ?? "session" };
    } catch (e) {
      console.debug("[inbox-client] session cache read failed", e);
      return null;
    }
  }

  private writeCachedSession(wallet: string, session: InboxSession): void {
    if (!this.storage) return;
    try {
      this.storage.setItem(sessionCacheKey(wallet), JSON.stringify(session));
    } catch (e) {
      console.debug("[inbox-client] session cache write failed", e);
    }
  }
}

function validateSelectedIds(ids: string[]): void {
  if (ids.length < 1 || ids.length > MAX_PAGE_LIMIT) throw new InboxApiError(0, `select 1..${MAX_PAGE_LIMIT} message IDs`);
  if (ids.some(id => !/^\d{20}_[0-9a-fA-F]{8}$/.test(id))) throw new InboxApiError(0, "msg_id must be a server-issued message ID");
}
