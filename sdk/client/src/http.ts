import { SwarmClientError, errorMessage } from "./errors.js";

export type FetchLike = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;

export interface HttpClientOptions {
  baseUrl: string;
  fetch?: FetchLike;
  network?: string;
  getToken?: () => Promise<string | null | undefined> | string | null | undefined;
  onUnauthorized?: () => Promise<void> | void;
}

export class HttpClient {
  readonly baseUrl: string;
  readonly network?: string;
  readonly fetchImpl: FetchLike;
  readonly getToken?: () => Promise<string | null | undefined> | string | null | undefined;
  readonly onUnauthorized?: () => Promise<void> | void;

  constructor(options: HttpClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/$/, "");
    this.network = options.network;
    const candidate = options.fetch ?? globalThis.fetch;
    if (!candidate) throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "http.constructor",
      message: "A fetch implementation is required",
    });
    this.fetchImpl = options.fetch
      ? (input, init) => options.fetch!(input, init)
      : candidate.bind(globalThis);
    this.getToken = options.getToken;
    this.onUnauthorized = options.onUnauthorized;
  }

  withNetwork(path: string): string {
    if (!this.network || this.network === "mainnet" || /[?&]network=/.test(path)) return path;
    const separator = path.includes("?") ? "&" : "?";
    return `${path}${separator}network=${encodeURIComponent(this.network)}`;
  }

  /**
   * Perform a fetch with network query injection, Bearer auth, and single 401 refresh retry,
   * returning the raw `Response` for callers that handle non-2xx statuses explicitly (e.g. HTTP 402).
   */
  async requestRaw(
    path: string,
    init: RequestInit & { token?: string | null; _retried?: boolean } = {},
  ): Promise<Response> {
    const operation = `${init.method ?? "GET"} ${path}`;
    const token = init.token !== undefined ? init.token : await this.getToken?.();
    const { token: _token, _retried, ...fetchInit } = init;
    const headers: Record<string, string> = {
      ...(fetchInit.headers as Record<string, string> | undefined),
    };
    // A Content-Type header on a bodyless GET turns an otherwise simple
    // cross-origin read into a CORS preflight. Public browser reads should not
    // require OPTIONS for a body that does not exist.
    if (fetchInit.body !== undefined && !headers["Content-Type"]) {
      headers["Content-Type"] = "application/json";
    }
    if (token) headers.Authorization = `Bearer ${token}`;
    let response: Response;
    try {
      response = await this.fetchImpl(`${this.baseUrl}${this.withNetwork(path)}`, {
        ...fetchInit,
        headers,
      });
    } catch (cause) {
      throw new SwarmClientError({
        code: "NETWORK_ERROR",
        operation,
        message: errorMessage(cause, "Network request failed"),
        retryable: true,
        cause,
      });
    }
    if (
      response.status === 401 &&
      !_retried &&
      init.token === undefined &&
      this.onUnauthorized &&
      this.getToken
    ) {
      await this.onUnauthorized();
      const freshToken = await this.getToken();
      if (freshToken && freshToken !== token) {
        return this.requestRaw(path, { ...init, _retried: true });
      }
    }
    return response;
  }

  async parseHttpError(response: Response, operation: string): Promise<SwarmClientError> {
    const raw = await response.text().catch(() => "");
    let message = `HTTP ${response.status}`;
    let errorCode: string | undefined;
    let bodyRetryable: boolean | undefined;
    let retryAfterSecs: number | undefined;
    let recovery: string | undefined;
    let requestId: string | undefined = response.headers?.get?.("x-request-id")?.trim() || undefined;
    const paymentRequired: string | undefined =
      response.headers?.get?.("payment-required")?.trim() ||
      response.headers?.get?.("PAYMENT-REQUIRED")?.trim() ||
      undefined;
    const retryHeader = response.headers?.get?.("retry-after")?.trim();
    if (retryHeader) {
      if (/^\d+$/.test(retryHeader)) {
        retryAfterSecs = Number(retryHeader);
      } else {
        const parsedDate = Date.parse(retryHeader);
        if (Number.isFinite(parsedDate)) {
          retryAfterSecs = Math.max(0, Math.ceil((parsedDate - Date.now()) / 1000));
        }
      }
    }
    try {
      const body = JSON.parse(raw) as {
        message?: string;
        error?: string;
        error_code?: string;
        reason?: string;
        retryable?: boolean;
        retry_after_secs?: number;
        recovery?: string;
        recovery_hints?: string | string[];
        request_id?: string;
      };
      message = body.message ?? body.error ?? message;
      const rawCode = body.error_code ?? body.reason ?? body.error;
      if (typeof rawCode === "string" && rawCode.trim() && rawCode.length <= 80 && !/\s/.test(rawCode.trim())) {
        errorCode = rawCode.trim();
      }
      if (typeof body.retryable === "boolean") {
        bodyRetryable = body.retryable;
      }
      if (typeof body.retry_after_secs === "number" && Number.isFinite(body.retry_after_secs)) {
        retryAfterSecs = body.retry_after_secs;
      }
      if (typeof body.recovery === "string" && body.recovery.trim()) {
        recovery = body.recovery.trim();
      } else if (typeof body.recovery_hints === "string" && body.recovery_hints.trim()) {
        recovery = body.recovery_hints.trim();
      } else if (Array.isArray(body.recovery_hints)) {
        const hints = body.recovery_hints
          .filter((h): h is string => typeof h === "string" && h.trim().length > 0)
          .map((h) => h.trim());
        if (hints.length > 0) {
          recovery = hints.join("; ");
        }
      }
      if (typeof body.request_id === "string" && body.request_id.trim()) {
        requestId = body.request_id.trim();
      }
    } catch {
      if (raw.trim()) message = raw.slice(0, 500);
    }
    return new SwarmClientError({
      code: "HTTP_ERROR",
      operation,
      message,
      retryable:
        bodyRetryable ??
        (response.status === 408 || response.status === 429 || response.status >= 500),
      status: response.status,
      ...(errorCode ? { errorCode } : {}),
      ...(retryAfterSecs !== undefined ? { retryAfterSecs } : {}),
      ...(recovery ? { recovery } : {}),
      ...(requestId ? { requestId } : {}),
      ...(paymentRequired ? { paymentRequired } : {}),
    });
  }

  async request<T>(
    path: string,
    init: RequestInit & { token?: string | null; _retried?: boolean } = {},
  ): Promise<T> {
    const operation = `${init.method ?? "GET"} ${path}`;
    const response = await this.requestRaw(path, init);
    if (!response.ok) {
      throw await this.parseHttpError(response, operation);
    }
    if (response.status === 204) return undefined as T;
    try {
      return (await response.json()) as T;
    } catch (cause) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: "Response was not valid JSON",
        cause,
      });
    }
  }

  get<T>(path: string, token?: string | null): Promise<T> {
    return this.request(path, { method: "GET", token });
  }

  post<T>(path: string, body?: unknown, token?: string | null): Promise<T> {
    return this.request(path, {
      method: "POST",
      body: body === undefined ? undefined : JSON.stringify(body),
      token,
    });
  }

  patch<T>(path: string, body?: unknown, token?: string | null): Promise<T> {
    return this.request(path, {
      method: "PATCH",
      body: body === undefined ? undefined : JSON.stringify(body),
      token,
    });
  }

  delete<T>(path: string, token?: string | null): Promise<T> {
    return this.request(path, { method: "DELETE", token });
  }
}
