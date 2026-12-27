import { SwarmClientError, errorMessage } from "./errors.js";

export type FetchLike = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;

/** Default maximum HTTP response body size (16 MiB) for trusted Swarm JSON/MCP endpoints. */
export const DEFAULT_MAX_HTTP_RESPONSE_BYTES = 16 * 1024 * 1024;

/** Maximum HTTP error body size (1 MiB) parsed by `HttpClient.parseHttpError`. */
export const DEFAULT_MAX_ERROR_RESPONSE_BYTES = 1 * 1024 * 1024;

/** Maximum response body size (1 MiB) for untrusted external discovery calls (vendor MCP, Switchboard). */
export const DEFAULT_UNTRUSTED_MAX_BYTES = 1 * 1024 * 1024;

/** Default wall-clock timeout (15 s) for untrusted external discovery calls. */
export const DEFAULT_UNTRUSTED_TIMEOUT_MS = 15_000;

const MAX_EXTERNAL_URL_LENGTH = 2048;

const FORBIDDEN_EXACT_HOSTS = new Set([
  "localhost",
  "metadata.google.internal",
  "metadata",
  "instance-data",
  "run.app",
]);

const FORBIDDEN_HOST_SUFFIXES = [
  ".internal",
  ".local",
  ".localhost",
  ".run.app",
  ".nip.io",
  ".sslip.io",
  ".xip.io",
] as const;

export interface SafeFetchOptions {
  fetch?: FetchLike;
  operation?: string;
  /** Optional wall-clock timeout in milliseconds (enforced via `AbortSignal.timeout`). */
  timeoutMs?: number;
  /**
   * Allow HTTP `308 Resume Incomplete` responses ONLY when no `Location` header is present
   * (used exclusively by GCS resumable upload chunks). All other 3xx responses and any
   * `response.redirected === true` fail closed.
   */
  allowResumable308?: boolean;
}

export interface ValidateExternalUrlOptions {
  /** Explicitly opt in to `http://127.0.0.1`, `http://localhost`, or `http://[::1]` for local testing. */
  allowLocalhostHttp?: boolean;
  operation?: string;
  label?: string;
}

function isNonGlobalIpv4(o0: number, o1: number, o2: number, _o3: number): boolean {
  if (o0 === 0) return true; // 0.0.0.0/8
  if (o0 === 10) return true; // 10.0.0.0/8 RFC 1918
  if (o0 === 100 && (o1 & 0xc0) === 64) return true; // 100.64.0.0/10 CGNAT
  if (o0 === 127) return true; // 127.0.0.0/8 loopback
  if (o0 === 169 && o1 === 254) return true; // 169.254.0.0/16 link-local / cloud metadata
  if (o0 === 172 && o1 >= 16 && o1 <= 31) return true; // 172.16.0.0/12 RFC 1918
  if (o0 === 192 && o1 === 0 && (o2 === 0 || o2 === 2)) return true; // 192.0.0.0/24 & 192.0.2.0/24
  if (o0 === 192 && o1 === 88 && o2 === 99) return true; // 192.88.99.0/24 6to4 relay
  if (o0 === 192 && o1 === 168) return true; // 192.168.0.0/16 RFC 1918
  if (o0 === 198 && (o1 === 18 || o1 === 19)) return true; // 198.18.0.0/15 benchmarking
  if (o0 === 198 && o1 === 51 && o2 === 100) return true; // 198.51.100.0/24 TEST-NET-2
  if (o0 === 203 && o1 === 0 && o2 === 113) return true; // 203.0.113.0/24 TEST-NET-3
  if (o0 >= 224) return true; // 224.0.0.0/4 multicast + 240.0.0.0/4 reserved/broadcast
  return false;
}

function parseIpv4Octets(host: string): [number, number, number, number] | null {
  const parts = host.split(".");
  if (parts.length !== 4) return null;
  const octets: number[] = [];
  for (const part of parts) {
    if (!/^\d{1,3}$/.test(part)) return null;
    if (part.length > 1 && part.startsWith("0")) return null;
    const n = Number(part);
    if (!Number.isInteger(n) || n < 0 || n > 255) return null;
    octets.push(n);
  }
  return [octets[0], octets[1], octets[2], octets[3]];
}

function parseIpv6Segments(bracketedHost: string): Uint16Array | null {
  if (!bracketedHost.startsWith("[") || !bracketedHost.endsWith("]")) return null;
  const inner = bracketedHost.slice(1, -1);
  if (!inner || inner.includes("%")) return null;

  const doubleColonParts = inner.split("::");
  if (doubleColonParts.length > 2) return null;

  const expandTokens = (chunk: string): number[] | null => {
    if (!chunk) return [];
    const rawTokens = chunk.split(":");
    const out: number[] = [];
    for (let i = 0; i < rawTokens.length; i++) {
      const tok = rawTokens[i];
      if (tok.includes(".")) {
        if (i !== rawTokens.length - 1) return null;
        const v4 = parseIpv4Octets(tok);
        if (!v4) return null;
        out.push((v4[0] << 8) | v4[1], (v4[2] << 8) | v4[3]);
      } else {
        if (!/^[0-9a-fA-F]{1,4}$/.test(tok)) return null;
        out.push(parseInt(tok, 16));
      }
    }
    return out;
  };

  if (doubleColonParts.length === 1) {
    const segs = expandTokens(doubleColonParts[0]);
    if (!segs || segs.length !== 8) return null;
    return Uint16Array.from(segs);
  }

  const left = expandTokens(doubleColonParts[0]);
  const right = expandTokens(doubleColonParts[1]);
  if (!left || !right || left.length + right.length >= 8) return null;
  const zeroFill = new Array<number>(8 - left.length - right.length).fill(0);
  return Uint16Array.from([...left, ...zeroFill, ...right]);
}

function isNonGlobalIpv6(seg: Uint16Array): boolean {
  const allZeroPrefix6 =
    seg[0] === 0 && seg[1] === 0 && seg[2] === 0 && seg[3] === 0 && seg[4] === 0 && seg[5] === 0;
  // :: (unspecified), ::1 (loopback), and ::a.b.c.d (IPv4-compatible)
  if (allZeroPrefix6) return true;
  // ::ffff:0:0/96 (IPv4-mapped IPv6 literals — rejected outright)
  if (seg[0] === 0 && seg[1] === 0 && seg[2] === 0 && seg[3] === 0 && seg[4] === 0 && seg[5] === 0xffff) {
    return true;
  }
  // ::ffff:0:0:0/96 (IPv4-translated)
  if (seg[0] === 0 && seg[1] === 0 && seg[2] === 0 && seg[3] === 0 && seg[4] === 0xffff && seg[5] === 0) {
    return true;
  }
  // 64:ff9b::/96 & 64:ff9b:1::/48 (NAT64)
  if (seg[0] === 0x0064 && seg[1] === 0xff9b) return true;
  // 2002::/16 (6to4)
  if (seg[0] === 0x2002) return true;
  // 2001:0000::/23 (Teredo / IETF protocol) & 2001:db8::/32 (documentation)
  if (seg[0] === 0x2001 && (seg[1] < 0x0200 || seg[1] === 0x0db8)) return true;
  // fc00::/7 (Unique Local)
  if ((seg[0] & 0xfe00) === 0xfc00) return true;
  // fe80::/10 (Link-Local) & fec0::/10 (Site-Local)
  if ((seg[0] & 0xffc0) === 0xfe80 || (seg[0] & 0xffc0) === 0xfec0) return true;
  // ff00::/8 (Multicast)
  if ((seg[0] & 0xff00) === 0xff00) return true;
  return false;
}

/**
 * Validate an untrusted external URL against SSRF, scheme downgrade, embedded
 * credentials, non-standard HTTPS ports, trailing-dot FQDN filter bypasses,
 * internal/metadata suffixes, and private/loopback/link-local IP literals.
 */
export function validateSafeExternalHttpsUrl(
  rawUrl: string,
  opts?: ValidateExternalUrlOptions,
): URL {
  const operation = opts?.operation ?? "http.validateExternalUrl";
  const label = opts?.label ?? "External URL";
  const trimmed = typeof rawUrl === "string" ? rawUrl.trim() : "";
  if (!trimmed || trimmed.length > MAX_EXTERNAL_URL_LENGTH) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `${label} is empty or exceeds maximum length (${MAX_EXTERNAL_URL_LENGTH} chars)`,
    });
  }

  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch (cause) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Invalid ${label}: ${trimmed}`,
      cause,
    });
  }

  if (parsed.username || parsed.password) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `${label} must not include embedded credentials`,
    });
  }

  const host = parsed.hostname.toLowerCase();
  if (!host || host.endsWith(".")) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `${label} hostname "${parsed.hostname}" is forbidden (trailing-dot FQDNs are rejected)`,
    });
  }

  const isLoopbackHost = host === "127.0.0.1" || host === "localhost" || host === "[::1]";
  if (parsed.protocol === "http:") {
    if (opts?.allowLocalhostHttp === true && isLoopbackHost) {
      return parsed;
    }
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `${label} must use https: (http: is only allowed on loopback with allowLocalhostHttp: true)`,
    });
  }

  if (parsed.protocol !== "https:") {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Unsupported ${label} scheme "${parsed.protocol}" (expected https:)`,
    });
  }

  if (parsed.port !== "" && parsed.port !== "443") {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Non-standard HTTPS port "${parsed.port}" is forbidden for ${label}`,
    });
  }

  if (
    FORBIDDEN_EXACT_HOSTS.has(host) ||
    FORBIDDEN_HOST_SUFFIXES.some((suffix) => host.endsWith(suffix))
  ) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Forbidden internal or metadata hostname "${host}" in ${label}`,
    });
  }

  if (host.startsWith("[")) {
    const ipv6 = parseIpv6Segments(host);
    if (!ipv6 || isNonGlobalIpv6(ipv6)) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Forbidden non-global or malformed IPv6 literal "${host}" in ${label}`,
      });
    }
    return parsed;
  }

  const ipv4 = parseIpv4Octets(host);
  if (ipv4) {
    if (isNonGlobalIpv4(ipv4[0], ipv4[1], ipv4[2], ipv4[3])) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Forbidden private, loopback, or link-local IPv4 literal "${host}" in ${label}`,
      });
    }
    return parsed;
  }

  if (/^[\d.]+$/.test(host) || !host.includes(".")) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Invalid or single-label hostname "${host}" in ${label}`,
    });
  }

  return parsed;
}

/**
 * Resolve a custom or global `fetch` implementation. This is the single canonical
 * boundary in `@swarm-tips/client` referencing `globalThis.fetch`.
 */
export function resolveFetchImpl(
  customFetch?: FetchLike,
  operation = "http.resolveFetch",
): FetchLike {
  if (customFetch) {
    return (input, init) => customFetch(input, init);
  }
  const globalFetch = globalThis.fetch;
  if (typeof globalFetch !== "function") {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "A fetch implementation is required",
    });
  }
  return globalFetch.bind(globalThis);
}

function buildCombinedSignal(
  callerSignal: AbortSignal | null | undefined,
  timeoutMs: number | undefined,
): AbortSignal | undefined {
  if (timeoutMs === undefined || !Number.isFinite(timeoutMs) || timeoutMs <= 0) {
    return callerSignal ?? undefined;
  }
  const timeoutSignal =
    typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function"
      ? AbortSignal.timeout(Math.trunc(timeoutMs))
      : undefined;
  if (!timeoutSignal) {
    return callerSignal ?? undefined;
  }
  if (!callerSignal) {
    return timeoutSignal;
  }
  if (typeof AbortSignal.any === "function") {
    return AbortSignal.any([callerSignal, timeoutSignal]);
  }
  return callerSignal;
}

/**
 * Hardened SDK `fetch` wrapper enforcing:
 * - `redirect: "error"` on every outbound request,
 * - explicit post-fetch rejection of `res.redirected`, `res.type === "opaqueredirect"`,
 *   and `300 <= res.status < 400` (so `Authorization`, `PAYMENT-SIGNATURE`,
 *   `X-Inbox-Session`, and `mcp-session-id` can never leak across origins),
 * - optional `AbortSignal.timeout(timeoutMs)` enforcement.
 */
export async function safeFetch(
  url: string | URL,
  init: RequestInit = {},
  opts?: SafeFetchOptions,
): Promise<Response> {
  const operation = opts?.operation ?? `${init.method ?? "GET"} ${String(url)}`;
  const fetchImpl = resolveFetchImpl(opts?.fetch, operation);
  const signal = buildCombinedSignal(init.signal, opts?.timeoutMs);
  const effectiveInit: RequestInit = {
    ...init,
    redirect: "error",
    ...(signal !== undefined ? { signal } : {}),
  };

  let response: Response;
  try {
    response = await fetchImpl(typeof url === "string" ? url : url.toString(), effectiveInit);
  } catch (cause) {
    if (cause instanceof SwarmClientError) throw cause;
    const isTimeout =
      cause instanceof Error &&
      (cause.name === "TimeoutError" ||
        (cause.name === "AbortError" && opts?.timeoutMs !== undefined && !init.signal?.aborted));
    throw new SwarmClientError({
      code: isTimeout ? "TIMEOUT" : "NETWORK_ERROR",
      operation,
      message: errorMessage(cause, isTimeout ? "Request timed out" : "Network request failed"),
      retryable: true,
      cause,
    });
  }

  const isAllowedResumable308 =
    opts?.allowResumable308 === true &&
    response.status === 308 &&
    !response.headers?.get?.("location");
  if (
    response.redirected === true ||
    response.type === "opaqueredirect" ||
    (response.status >= 300 && response.status < 400 && !isAllowedResumable308)
  ) {
    await response.body?.cancel?.().catch(() => undefined);
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      status: response.status,
      retryable: false,
      message: `HTTP redirects are forbidden (status ${response.status})`,
    });
  }

  return response;
}

/**
 * Stream and read an HTTP response body into a `Uint8Array`, aborting and cancelling
 * the stream immediately if declared `Content-Length` or streamed bytes exceed `maxBytes`.
 */
export async function readBoundedBytes(
  response: Response,
  maxBytes: number,
  operation = "http.readBoundedBytes",
): Promise<Uint8Array> {
  if (!Number.isSafeInteger(maxBytes) || maxBytes <= 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `maxBytes must be a positive safe integer, got ${String(maxBytes)}`,
    });
  }

  const contentLengthHeader = response.headers?.get?.("content-length") ?? null;
  if (contentLengthHeader !== null && contentLengthHeader.trim() !== "") {
    const declaredLength = Number(contentLengthHeader.trim());
    if (!Number.isFinite(declaredLength) || declaredLength < 0) {
      await response.body?.cancel?.().catch(() => undefined);
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `Malformed Content-Length header: ${contentLengthHeader}`,
      });
    }
    if (declaredLength > maxBytes) {
      await response.body?.cancel?.().catch(() => undefined);
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `Response Content-Length (${declaredLength} bytes) exceeds maxBytes (${maxBytes})`,
      });
    }
  }

  if (response.body && typeof response.body.getReader === "function") {
    const reader = response.body.getReader();
    const chunks: Uint8Array[] = [];
    let totalBytes = 0;
    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        if (value) {
          totalBytes += value.byteLength;
          if (totalBytes > maxBytes) {
            await reader.cancel().catch(() => undefined);
            throw new SwarmClientError({
              code: "INVALID_RESPONSE",
              operation,
              message: `Response body exceeded maxBytes (${maxBytes} bytes)`,
            });
          }
          chunks.push(value);
        }
      }
    } finally {
      reader.releaseLock?.();
    }
    const combined = new Uint8Array(totalBytes);
    let offset = 0;
    for (const chunk of chunks) {
      combined.set(chunk, offset);
      offset += chunk.byteLength;
    }
    return combined;
  }

  if (typeof response.arrayBuffer === "function") {
    const bytes = new Uint8Array(await response.arrayBuffer());
    if (bytes.byteLength > maxBytes) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `Response body exceeded maxBytes (${maxBytes} bytes)`,
      });
    }
    return bytes;
  }

  if (typeof response.text === "function") {
    const text = await response.text();
    const bytes = new TextEncoder().encode(text);
    if (bytes.byteLength > maxBytes) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `Response body exceeded maxBytes (${maxBytes} bytes)`,
      });
    }
    return bytes;
  }

  throw new SwarmClientError({
    code: "INVALID_RESPONSE",
    operation,
    message: "Response object has no readable body",
  });
}

/**
 * Stream and UTF-8 decode an HTTP response body with a strict `maxBytes` cap.
 */
export async function readBoundedText(
  response: Response,
  maxBytes: number,
  operation = "http.readBoundedText",
  opts?: { fatalUtf8?: boolean },
): Promise<string> {
  const bytes = await readBoundedBytes(response, maxBytes, operation);
  try {
    return new TextDecoder("utf-8", { fatal: opts?.fatalUtf8 ?? false }).decode(bytes);
  } catch (cause) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Response body is not valid UTF-8",
      cause,
    });
  }
}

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
    this.fetchImpl = resolveFetchImpl(options.fetch, "http.constructor");
    this.getToken = options.getToken;
    this.onUnauthorized = options.onUnauthorized;
  }

  withNetwork(path: string): string {
    if (!this.network || this.network === "mainnet" || /[?&]network=/.test(path)) return path;
    const separator = path.includes("?") ? "&" : "?";
    return `${path}${separator}network=${encodeURIComponent(this.network)}`;
  }

  /**
   * Perform a fetch with strict relative path/origin validation, `redirect: "error"`,
   * network query injection, Bearer auth, and single 401 refresh retry, returning the
   * raw `Response` for callers that handle non-2xx statuses explicitly (e.g. HTTP 402).
   */
  async requestRaw(
    path: string,
    init: RequestInit & { token?: string | null; _retried?: boolean } = {},
  ): Promise<Response> {
    const operation = `${init.method ?? "GET"} ${path}`;
    if (typeof path !== "string" || !path.startsWith("/") || path.startsWith("//")) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Request path must start with a single '/': ${String(path)}`,
      });
    }
    const fullUrl = `${this.baseUrl}${this.withNetwork(path)}`;
    let baseOrigin: string;
    let fullOrigin: string;
    try {
      baseOrigin = new URL(this.baseUrl).origin;
      fullOrigin = new URL(fullUrl).origin;
    } catch (cause) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Invalid request URL resolved from baseUrl "${this.baseUrl}" and path "${path}"`,
        cause,
      });
    }
    if (fullOrigin !== baseOrigin) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Resolved request origin ${fullOrigin} does not match baseUrl origin ${baseOrigin}`,
      });
    }

    const token = init.token !== undefined ? init.token : await this.getToken?.();
    const { token: _token, _retried, ...fetchInit } = init;
    const headers: Record<string, string> = {};
    if (fetchInit.headers !== undefined) {
      const normalized = new Headers(fetchInit.headers);
      normalized.forEach((value, key) => {
        headers[key] = value;
      });
    }
    // A Content-Type header on a bodyless GET turns an otherwise simple
    // cross-origin read into a CORS preflight. Public browser reads should not
    // require OPTIONS for a body that does not exist.
    if (fetchInit.body !== undefined && !("content-type" in headers)) {
      headers["Content-Type"] = "application/json";
    }
    if (token) {
      delete headers["authorization"];
      headers.Authorization = `Bearer ${token}`;
    }

    const response = await safeFetch(
      fullUrl,
      {
        ...fetchInit,
        headers,
      },
      {
        fetch: this.fetchImpl,
        operation,
      },
    );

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
        await response.body?.cancel?.().catch(() => undefined);
        return this.requestRaw(path, { ...init, _retried: true });
      }
    }
    return response;
  }

  async parseHttpError(response: Response, operation: string): Promise<SwarmClientError> {
    const raw = await readBoundedText(
      response,
      DEFAULT_MAX_ERROR_RESPONSE_BYTES,
      operation,
    ).catch(() => "");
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
    if (
      !response.body &&
      typeof response.arrayBuffer !== "function" &&
      typeof response.text !== "function" &&
      typeof response.json === "function"
    ) {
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
    const raw = await readBoundedText(response, DEFAULT_MAX_HTTP_RESPONSE_BYTES, operation);
    try {
      return JSON.parse(raw) as T;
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
