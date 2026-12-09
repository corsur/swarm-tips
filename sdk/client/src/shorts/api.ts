import { HttpClient, type HttpClientOptions } from "../http.js";

export type ShortGenMode = "marketing" | "story";
export type ShortStatus = "pending_payment" | "generating" | "complete" | "failed";

export interface CreateShortRequest {
  prompt?: string;
  url?: string;
  mode?: ShortGenMode;
}

export interface CreateShortResponse {
  client_secret: string;
  session_id: string;
}

export interface CreateShortCryptoRequest {
  prompt?: string;
  url?: string;
  mode?: ShortGenMode;
  tx_signature?: string;
}

export interface CreateShortCryptoOptions {
  /** Base64 x402 `Payment-Signature` header for paid USDC requests. */
  paymentSignature?: string;
  /** Optional explicit Bearer token override. */
  token?: string | null;
}

export interface CreateShortCryptoResponse {
  session_id?: string;
  status?: ShortStatus | string;
  payment_required?: boolean;
  payment_details?: Record<string, unknown>;
  /** Raw `PAYMENT-REQUIRED` header value when server responds HTTP 402. */
  payment_required_header?: string | null;
  [key: string]: unknown;
}

export interface ShortStatusResponse {
  session_id: string;
  status: ShortStatus;
  video_url?: string | null;
  error_message?: string | null;
}

export interface CampaignShortEntry {
  task_id: string;
  video_url: string;
  [key: string]: unknown;
}

export interface CampaignShortsResponse {
  shorts: CampaignShortEntry[];
}

export const DEFAULT_SHORTS_BASE_URL = "https://api.shillbot.org";

/**
 * Pure-HTTP, zero-Web3 client for Short-Form Video generation (`/shorts/*` & `/campaigns/:id/shorts`).
 */
export class ShortsClient {
  readonly http: HttpClient;
  private readonly rawBaseUrl: string;
  private readonly rawFetch: typeof fetch;
  private readonly rawGetToken?: HttpClientOptions["getToken"];

  constructor(options: Partial<HttpClientOptions> = {}) {
    this.rawBaseUrl = (options.baseUrl ?? DEFAULT_SHORTS_BASE_URL).replace(/\/$/, "");
    this.rawFetch = options.fetch ?? globalThis.fetch.bind(globalThis);
    this.rawGetToken = options.getToken;
    this.http = new HttpClient({
      baseUrl: this.rawBaseUrl,
      fetch: options.fetch,
      network: options.network,
      getToken: options.getToken,
      onUnauthorized: options.onUnauthorized,
    });
  }

  /** Initiate a Stripe Embedded Checkout short video session (`POST /shorts/create`). */
  create(body: CreateShortRequest): Promise<CreateShortResponse> {
    return this.http.post<CreateShortResponse>("/shorts/create", body, null);
  }

  /**
   * Initiate or settle an x402 USDC crypto short video session (`POST /shorts/create-crypto`).
   * Supports both the `Payment-Signature` header and structured `402 Payment Required` discovery.
   */
  async createCrypto(
    body: CreateShortCryptoRequest,
    tokenOrOpts?: string | null | CreateShortCryptoOptions,
  ): Promise<CreateShortCryptoResponse> {
    const opts: CreateShortCryptoOptions =
      typeof tokenOrOpts === "string" || tokenOrOpts === null || tokenOrOpts === undefined
        ? { token: tokenOrOpts }
        : tokenOrOpts;
    const headers: Record<string, string> = { "Content-Type": "application/json" };
    const token = opts.token !== undefined ? opts.token : await this.rawGetToken?.();
    if (token) {
      headers.Authorization = `Bearer ${token}`;
    }
    if (opts.paymentSignature) {
      headers["Payment-Signature"] = opts.paymentSignature;
    }
    const res = await this.rawFetch(`${this.rawBaseUrl}/shorts/create-crypto`, {
      method: "POST",
      headers,
      body: JSON.stringify(body),
    });
    const text = await res.text();
    let parsed: Record<string, unknown> = {};
    if (text) {
      try {
        const raw = JSON.parse(text);
        if (raw && typeof raw === "object" && !Array.isArray(raw)) {
          parsed = raw as Record<string, unknown>;
        }
      } catch {
        // handled below
      }
    }
    if (res.status === 402) {
      return {
        ...parsed,
        payment_required: true,
        payment_required_header: res.headers.get("PAYMENT-REQUIRED") ?? res.headers.get("payment-required"),
      };
    }
    if (!res.ok) {
      const msg =
        typeof parsed.message === "string"
          ? parsed.message
          : typeof parsed.error === "string"
            ? parsed.error
            : text || `HTTP ${res.status}`;
      throw new Error(`POST /shorts/create-crypto failed (${res.status}): ${msg}`);
    }
    return parsed as CreateShortCryptoResponse;
  }

  /** Poll generation status for a short video session (`GET /shorts/:id`). */
  getStatus(sessionId: string): Promise<ShortStatusResponse> {
    return this.http.get<ShortStatusResponse>(`/shorts/${encodeURIComponent(sessionId)}`, null);
  }

  /** List completed YouTube Shorts for a Shillbot campaign (`GET /campaigns/:id/shorts`). */
  getCampaignShorts(campaignId: string, token?: string | null): Promise<CampaignShortsResponse> {
    return this.http.get<CampaignShortsResponse>(
      `/campaigns/${encodeURIComponent(campaignId)}/shorts`,
      token,
    );
  }
}
