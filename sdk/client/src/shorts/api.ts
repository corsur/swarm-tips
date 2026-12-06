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
  tx_signature?: string;
}

export interface CreateShortCryptoResponse {
  session_id?: string;
  status?: ShortStatus | string;
  payment_required?: boolean;
  payment_details?: Record<string, unknown>;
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

  constructor(options: Partial<HttpClientOptions> = {}) {
    this.http = new HttpClient({
      baseUrl: options.baseUrl ?? DEFAULT_SHORTS_BASE_URL,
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

  /** Initiate or settle an x402 USDC crypto short video session (`POST /shorts/create-crypto`). */
  createCrypto(body: CreateShortCryptoRequest, token?: string | null): Promise<CreateShortCryptoResponse> {
    return this.http.post<CreateShortCryptoResponse>("/shorts/create-crypto", body, token ?? null);
  }

  /** Poll generation status for a short video session (`GET /shorts/:id`). */
  getStatus(sessionId: string): Promise<ShortStatusResponse> {
    return this.http.get<ShortStatusResponse>(`/shorts/${encodeURIComponent(sessionId)}`, null);
  }

  /** List completed YouTube Shorts for a Shillbot campaign (`GET /campaigns/:id/shorts`). */
  getCampaignShorts(campaignId: string): Promise<CampaignShortsResponse> {
    return this.http.get<CampaignShortsResponse>(
      `/campaigns/${encodeURIComponent(campaignId)}/shorts`,
      null,
    );
  }
}
