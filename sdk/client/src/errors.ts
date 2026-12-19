export type SwarmClientErrorCode =
  | "INVALID_ARGUMENT"
  | "INVALID_RESPONSE"
  | "NETWORK_ERROR"
  | "HTTP_ERROR"
  | "TIMEOUT"
  | "TRANSACTION_MISMATCH"
  | "TRANSACTION_FAILED"
  | "SPEND_CAP_EXCEEDED"
  | "AUTH_REQUIRED"
  | "STORAGE_ERROR"
  | "WEBSOCKET_ERROR";

export interface SwarmClientErrorOptions {
  code: SwarmClientErrorCode;
  operation: string;
  message: string;
  retryable?: boolean;
  cause?: unknown;
  status?: number;
  /** Machine-readable server error code from canonical envelope (`error_code` / `reason` / `error`). */
  errorCode?: string;
  /** Parsed Retry-After / retry_after_secs duration in seconds (for 429 / 503 responses). */
  retryAfterSecs?: number;
  /** Optional server-provided actionable recovery hint. */
  recovery?: string;
  /** Optional server-provided correlation request ID (`request_id` / `x-request-id`). */
  requestId?: string;
  /** Optional raw x402 `PAYMENT-REQUIRED` challenge header returned on HTTP 402 responses. */
  paymentRequired?: string;
}

/** Stable error boundary shared by every headless client entrypoint. */
export class SwarmClientError extends Error {
  readonly code: SwarmClientErrorCode;
  readonly operation: string;
  readonly retryable: boolean;
  readonly cause?: unknown;
  readonly status?: number;
  readonly errorCode?: string;
  readonly retryAfterSecs?: number;
  readonly recovery?: string;
  readonly requestId?: string;
  readonly paymentRequired?: string;

  constructor(options: SwarmClientErrorOptions) {
    super(options.message);
    this.name = "SwarmClientError";
    this.code = options.code;
    this.operation = options.operation;
    this.retryable = options.retryable ?? false;
    this.cause = options.cause;
    this.status = options.status;
    this.errorCode = options.errorCode;
    this.retryAfterSecs = options.retryAfterSecs;
    this.recovery = options.recovery;
    this.requestId = options.requestId;
    this.paymentRequired = options.paymentRequired;
  }
}

/** Specialized `SwarmClientError` (`code === "TRANSACTION_MISMATCH"`) thrown by transaction verifiers. */
export class TransactionMismatchError extends SwarmClientError {
  constructor(options: Omit<SwarmClientErrorOptions, "code">) {
    super({ ...options, code: "TRANSACTION_MISMATCH" });
  }
}

export function errorMessage(error: unknown, fallback: string): string {
  return error instanceof Error && error.message ? error.message : fallback;
}
