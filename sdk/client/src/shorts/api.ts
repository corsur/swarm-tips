import { SwarmClientError } from "../errors.js";
import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import {
  DEFAULT_MAX_ERROR_RESPONSE_BYTES,
  DEFAULT_MAX_HTTP_RESPONSE_BYTES,
  HttpClient,
  readBoundedText,
  type HttpClientOptions,
} from "../http.js";
import {
  parsePaymentRequiredHeader,
  type X402PaymentRequired,
} from "../x402/parse.js";

export {
  X402_EIP3009_DOMAIN_DEFAULTS,
  X402_NETWORK_BASE_MAINNET,
  X402_NETWORK_BASE_SEPOLIA,
  X402_NETWORK_SOLANA_DEVNET,
  X402_NETWORK_SOLANA_MAINNET,
  X402_USDC_ASSETS,
  decodeX402PaymentSignature,
  encodeX402PaymentSignature,
  getRequirementAmountMicroUsdc,
  isX402EvmNetwork,
  isX402SolanaNetwork,
  normalizeX402Network,
  parsePaymentRequiredHeader,
  parseUsdcToMicroUsdc,
  selectX402Requirement,
  type SelectX402RequirementOptions,
  type X402CanonicalNetwork,
  type X402EvmAuthorization,
  type X402PaymentPayload,
  type X402PaymentRequired,
  type X402PaymentRequirement,
  type X402PaymentRequirementExtra,
  type X402Resource,
} from "../x402/parse.js";

export type ShortStatus = "pending_payment" | "generating" | "complete" | "failed";
export type ShortMode = "marketing" | "story";

export interface CreateShortRequest {
  prompt?: string;
  url?: string;
  mode?: ShortMode;
}

export interface CreateShortResponse {
  client_secret: string;
  session_id: string;
}

export interface CreateShortCryptoRequest {
  prompt?: string;
  url?: string;
  mode?: ShortMode;
}

export interface ShortsInfoResponse {
  price_usdc?: number | string;
  price_micro_usdc?: number;
  accepted_networks?: string[];
  accepted_modes?: ShortMode[] | string[];
  min_prompt_chars?: number;
  max_prompt_chars?: number;
  refund_policy?: string;
  endpoints?: Record<string, string>;
  [key: string]: unknown;
}

export interface CreateShortCryptoOptions {
  /**
   * Base64-encoded x402 v2 `Payment-Signature` request header authorizing a USDC
   * payment on Base (`eip155:8453`) or Solana (`solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp`).
   * Obtain payment requirements first by calling `createCrypto` without this header (HTTP 402).
   */
  paymentSignature?: string;
  /** Optional explicit Bearer token override. */
  token?: string | null;
}

export interface CreateShortCryptoPaymentRequiredResponse {
  payment_required: true;
  session_id?: undefined;
  status?: undefined;
  payment_details?: Record<string, unknown>;
  /** Raw `PAYMENT-REQUIRED` header value when server responds HTTP 402. */
  payment_required_header?: string | null;
  /** Decoded x402 v2 `PAYMENT-REQUIRED` challenge when present and well-formed. */
  payment_required_parsed?: X402PaymentRequired | null;
  [key: string]: unknown;
}

export interface CreatedShortCryptoResponse {
  payment_required?: false;
  session_id: string;
  status: ShortStatus | string;
  payment_details?: Record<string, unknown>;
  payment_required_header?: null;
  payment_required_parsed?: null;
  [key: string]: unknown;
}

export type CreateShortCryptoResponse =
  | CreateShortCryptoPaymentRequiredResponse
  | CreatedShortCryptoResponse;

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

export const DEFAULT_SHORTS_BASE_URL = PLATFORM_CONSTANTS.hosts.shillbot_api;

/**
 * Pure-HTTP, zero-Web3 client for Short-Form Video generation (`/shorts/*` & `/campaigns/:id/shorts`).
 * Supports Stripe Checkout (`/shorts/create`) and x402 v2 Base + Solana USDC (`/shorts/create-crypto`).
 */
export class ShortsClient {
  readonly http: HttpClient;

  constructor(options: Partial<HttpClientOptions> = {}) {
    this.http = new HttpClient({
      baseUrl: (options.baseUrl ?? DEFAULT_SHORTS_BASE_URL).replace(/\/$/, ""),
      fetch: options.fetch,
      network: options.network,
      getToken: options.getToken,
      onUnauthorized: options.onUnauthorized,
    });
  }

  /** Fetch public Short-Form Video pricing, supported modes, and x402 payment networks (`GET /shorts/info`). */
  info(): Promise<ShortsInfoResponse> {
    return this.http.get<ShortsInfoResponse>("/shorts/info", null);
  }

  /** Initiate a Stripe Embedded Checkout short video session (`POST /shorts/create`). */
  create(body: CreateShortRequest): Promise<CreateShortResponse> {
    return this.http.post<CreateShortResponse>("/shorts/create", body, null);
  }

  /**
   * Initiate or settle an x402 v2 USDC crypto short video session (`POST /shorts/create-crypto`)
   * payable in USDC on Base (`eip155:8453`) or Solana (`solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp`).
   * Call once without `paymentSignature` to receive structured HTTP 402 `PAYMENT-REQUIRED`
   * discovery details, then retry with the signed x402 payload in `options.paymentSignature`
   * (sent as the `Payment-Signature` HTTP header; never put a raw tx signature in the JSON body).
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
    if (opts.paymentSignature) {
      headers["Payment-Signature"] = opts.paymentSignature;
    }
    const res = await this.http.requestRaw("/shorts/create-crypto", {
      method: "POST",
      headers,
      body: JSON.stringify(body),
      ...(opts.token !== undefined ? { token: opts.token } : {}),
    });
    if (res.status === 402) {
      const text = await readBoundedText(
        res,
        DEFAULT_MAX_ERROR_RESPONSE_BYTES,
        "POST /shorts/create-crypto",
      ).catch(() => "");
      let parsed: Record<string, unknown> = {};
      if (text) {
        try {
          const raw = JSON.parse(text);
          if (raw && typeof raw === "object" && !Array.isArray(raw)) {
            parsed = raw as Record<string, unknown>;
          }
        } catch {
          // non-JSON 402 body still returns structured payment_required + header
        }
      }
      const header =
        res.headers.get("PAYMENT-REQUIRED") ?? res.headers.get("payment-required");
      let paymentRequiredParsed: X402PaymentRequired | null = null;
      if (header) {
        try {
          paymentRequiredParsed = parsePaymentRequiredHeader(
            header,
            "shorts.createCrypto",
          );
        } catch {
          paymentRequiredParsed = null;
        }
      }
      return {
        ...parsed,
        payment_required: true,
        payment_required_header: header,
        payment_required_parsed: paymentRequiredParsed,
      };
    }
    if (!res.ok) {
      throw await this.http.parseHttpError(res, "POST /shorts/create-crypto");
    }
    const text = await readBoundedText(
      res,
      DEFAULT_MAX_HTTP_RESPONSE_BYTES,
      "POST /shorts/create-crypto",
    );
    if (!text.trim()) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation: "POST /shorts/create-crypto",
        status: res.status,
        retryable: false,
        message: "Shorts response body was empty (expected JSON)",
      });
    }
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch (cause) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation: "POST /shorts/create-crypto",
        status: res.status,
        retryable: false,
        message: "Shorts response was not valid JSON",
        cause,
      });
    }
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation: "POST /shorts/create-crypto",
        status: res.status,
        retryable: false,
        message: "Shorts response JSON must be an object",
      });
    }
    if ((parsed as Record<string, unknown>).payment_required === true) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation: "POST /shorts/create-crypto",
        status: res.status,
        retryable: false,
        message: "Shorts 2xx response unexpectedly indicated payment_required: true",
      });
    }
    return parsed as CreatedShortCryptoResponse;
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
