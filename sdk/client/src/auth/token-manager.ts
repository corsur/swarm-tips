import { Buffer } from "buffer";
import bs58 from "bs58";
import { SwarmClientError } from "../errors.js";
import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import { HttpClient, type FetchLike } from "../http.js";
import type { SwarmSigner } from "../signer/types.js";

export type TokenProvider = string | (() => Promise<string | undefined> | string | undefined);

export interface WalletTokenManagerOptions {
  signer?: SwarmSigner;
  token?: TokenProvider;
  gameUrl?: string;
  fetch?: FetchLike;
  now?: () => number;
}

interface JwtClaims {
  exp?: number;
  wallet?: string;
  sub?: string;
}

function parseJwtClaims(token: string): JwtClaims {
  const parts = token.split(".");
  if (parts.length < 2) return {};
  try {
    const b64 = parts[1].replace(/-/g, "+").replace(/_/g, "/");
    const padded = b64 + "=".repeat((4 - (b64.length % 4)) % 4);
    const parsed = JSON.parse(Buffer.from(padded, "base64").toString("utf8"));
    return parsed && typeof parsed === "object" ? (parsed as JwtClaims) : {};
  } catch {
    return {};
  }
}

const DEFAULT_OPAQUE_TTL_MS = 23 * 60 * 60 * 1_000;

/** Canonical server-issued auth challenge nonce format (`hex::encode([u8; 32])`, P2-25). */
export const AUTH_CHALLENGE_NONCE_RE = /^[0-9a-f]{64}$/;

/**
 * Validate a server-supplied auth challenge nonce before signing it.
 * Rejects arbitrary strings (such as `swarm-attr-v1:...` referral messages or
 * crafted off-chain authorizations) so a compromised API cannot turn wallet
 * login into a blind-signing oracle.
 */
export function validateAuthChallengeNonce(nonce: unknown, operation: string): string {
  if (typeof nonce !== "string" || nonce.length === 0) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Auth challenge returned no nonce",
    });
  }
  if (!AUTH_CHALLENGE_NONCE_RE.test(nonce)) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message:
        "Auth challenge nonce must be 64 lowercase hex characters; refusing to sign arbitrary payload",
    });
  }
  return nonce;
}

export interface ValidateAuthChallengeMessageOptions {
  nonce: string;
  wallet: string;
  expectedHost: string;
  chain: "solana" | "evm";
}

/**
 * Validate a server-supplied SIWE (EIP-4361) or SIWS structured sign-in message
 * before signing it: binds the exact 64-hex `nonce`, the expected API `host`/domain,
 * URI host, and caller wallet address, preventing blind-signing injection.
 */
export function validateAuthChallengeMessage(
  message: unknown,
  opts: ValidateAuthChallengeMessageOptions,
  operation: string,
): string {
  if (typeof message !== "string" || message.length === 0 || message.length > 2048) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Auth challenge message must be a non-empty string (<= 2048 chars)",
    });
  }
  if (/[\x00-\x08\x0b-\x1f\x7f\r]/.test(message)) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Auth challenge message contains forbidden control characters",
    });
  }
  if (message.includes("swarm-attr-v1:")) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Refusing to sign auth challenge containing attribution payload",
    });
  }

  const lines = message.split("\n");
  const expectedSuffix =
    opts.chain === "evm"
      ? " wants you to sign in with your Ethereum account:"
      : " wants you to sign in with your Solana account:";
  const headerLine = lines[0] ?? "";
  if (!headerLine.endsWith(expectedSuffix)) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Auth challenge message header does not match canonical ${opts.chain === "evm" ? "SIWE" : "SIWS"} format`,
    });
  }
  const messageDomain = headerLine.slice(0, -expectedSuffix.length).trim().toLowerCase();
  const expectedHostLower = opts.expectedHost.trim().toLowerCase();
  const expectedHostname = expectedHostLower.replace(/:\d+$/, "");
  if (
    !messageDomain ||
    (messageDomain !== expectedHostLower && messageDomain !== expectedHostname)
  ) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Auth challenge message domain "${messageDomain}" does not match expected host "${expectedHostLower}"`,
    });
  }

  const addressLine = (lines[1] ?? "").trim();
  const walletMatches =
    opts.chain === "evm"
      ? addressLine.toLowerCase() === opts.wallet.toLowerCase()
      : addressLine === opts.wallet;
  if (!walletMatches) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Auth challenge message address "${addressLine}" does not match signer wallet "${opts.wallet}"`,
    });
  }

  const expectedNonceLine = `Nonce: ${opts.nonce}`;
  if (!lines.some((line) => line === expectedNonceLine)) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Auth challenge message does not contain the exact bound Nonce line",
    });
  }

  const uriLine = lines.find((line) => line.startsWith("URI: "));
  if (!uriLine) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Auth challenge message is missing a URI line",
    });
  }
  let parsedUri: URL;
  try {
    parsedUri = new URL(uriLine.slice(5).trim());
  } catch {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Auth challenge message URI is not a valid URL",
    });
  }
  const uriHost = parsedUri.host.toLowerCase();
  const uriHostname = parsedUri.hostname.toLowerCase();
  if (uriHost !== expectedHostLower && uriHostname !== expectedHostname) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Auth challenge message URI host "${uriHost}" does not match expected host "${expectedHostLower}"`,
    });
  }

  return message;
}

/**
 * Non-custodial JWT manager backed by `game-api` wallet challenges:
 * - Solana: `POST /auth/challenge` + `POST /auth/verify` (Ed25519 detached bs58)
 * - EVM: `POST /auth/evm/challenge` + `POST /auth/evm/verify` (EIP-191 personal_sign)
 *
 * Caches minted tokens until `(exp - 60) * 1000`, deduplicates concurrent refresh
 * calls, and exposes `invalidate()` for single-retry 401 recovery.
 */
export class WalletTokenManager {
  readonly signer?: SwarmSigner;
  private readonly staticToken?: string;
  private readonly customGetToken?: () => Promise<string | undefined> | string | undefined;
  private readonly http: HttpClient;
  private readonly now: () => number;
  private cachedToken: string | null = null;
  private expiresAtMs = 0;
  private inFlight: Promise<string> | null = null;
  private generation = 0;

  constructor(options: WalletTokenManagerOptions = {}) {
    this.signer = options.signer;
    if (typeof options.token === "string") {
      this.staticToken = options.token;
    } else if (typeof options.token === "function") {
      this.customGetToken = options.token;
    }
    this.http = new HttpClient({
      baseUrl: options.gameUrl ?? PLATFORM_CONSTANTS.hosts.game_api,
      fetch: options.fetch,
    });
    this.now = options.now ?? (() => Date.now());
  }

  get walletAddress(): string | undefined {
    if (this.signer) return this.signer.address;
    const candidate = this.staticToken ?? this.cachedToken;
    if (!candidate) return undefined;
    const claims = parseJwtClaims(candidate);
    return claims.wallet ?? claims.sub;
  }

  invalidate(): void {
    this.generation += 1;
    this.cachedToken = null;
    this.expiresAtMs = 0;
    this.inFlight = null;
  }

  /** Return an already-available bearer token (static or unexpired cached JWT)
   *  without triggering an `/auth/challenge` handshake. */
  getCachedToken(): string | undefined {
    if (this.staticToken !== undefined) {
      return this.staticToken;
    }
    if (this.cachedToken && this.now() < this.expiresAtMs) {
      return this.cachedToken;
    }
    return undefined;
  }

  async getToken(): Promise<string | undefined> {
    if (this.staticToken !== undefined) {
      return this.staticToken;
    }
    if (this.customGetToken) {
      return this.customGetToken();
    }
    if (!this.signer) {
      return undefined;
    }
    if (this.cachedToken && this.now() < this.expiresAtMs) {
      return this.cachedToken;
    }
    return this.authenticate();
  }

  async authenticate(): Promise<string> {
    if (this.staticToken !== undefined) {
      return this.staticToken;
    }
    if (this.customGetToken) {
      const resolved = await this.customGetToken();
      if (!resolved) {
        throw new SwarmClientError({
          code: "AUTH_REQUIRED",
          operation: "auth.authenticate",
          message: "Token callback returned no token",
        });
      }
      return resolved;
    }
    if (!this.signer) {
      throw new SwarmClientError({
        code: "AUTH_REQUIRED",
        operation: "auth.authenticate",
        message: "A SwarmSigner or token is required to authenticate",
      });
    }
    if (this.inFlight) {
      return this.inFlight;
    }
    const signer = this.signer;
    const authGen = this.generation;
    const expectedHost = new URL(this.http.baseUrl).host.toLowerCase();
    let flight: Promise<string> | undefined;
    flight = (async () => {
      try {
        let token: string;
        if (signer.chain === "solana") {
          const challenge = await this.http.post<{ nonce: string; message?: string | null }>(
            "/auth/challenge",
            {
              wallet: signer.address,
            },
          );
          const nonce = validateAuthChallengeNonce(challenge?.nonce, "auth.challenge");
          const structuredMessage =
            challenge?.message !== undefined && challenge?.message !== null
              ? validateAuthChallengeMessage(
                  challenge.message,
                  {
                    nonce,
                    wallet: signer.address,
                    expectedHost,
                    chain: "solana",
                  },
                  "auth.challenge",
                )
              : undefined;
          const payloadToSign = structuredMessage ?? nonce;
          const sigBytes = await signer.signMessage(new TextEncoder().encode(payloadToSign));
          const verified = await this.http.post<{ token: string }>("/auth/verify", {
            wallet: signer.address,
            nonce,
            signature: bs58.encode(sigBytes),
            ...(structuredMessage !== undefined ? { message: structuredMessage } : {}),
          });
          if (!verified?.token) {
            throw new SwarmClientError({
              code: "INVALID_RESPONSE",
              operation: "auth.verify",
              message: "Auth verify returned no token",
            });
          }
          token = verified.token;
        } else {
          const challenge = await this.http.post<{ nonce: string; message?: string | null }>(
            "/auth/evm/challenge",
            {
              wallet: signer.address,
            },
          );
          const nonce = validateAuthChallengeNonce(challenge?.nonce, "auth.evmChallenge");
          const structuredMessage =
            challenge?.message !== undefined && challenge?.message !== null
              ? validateAuthChallengeMessage(
                  challenge.message,
                  {
                    nonce,
                    wallet: signer.address,
                    expectedHost,
                    chain: "evm",
                  },
                  "auth.evmChallenge",
                )
              : undefined;
          const payloadToSign = structuredMessage ?? nonce;
          const signature = await signer.signMessage(payloadToSign);
          const verified = await this.http.post<{ token: string }>("/auth/evm/verify", {
            wallet: signer.address,
            nonce,
            signature,
            ...(structuredMessage !== undefined ? { message: structuredMessage } : {}),
          });
          if (!verified?.token) {
            throw new SwarmClientError({
              code: "INVALID_RESPONSE",
              operation: "auth.evmVerify",
              message: "EVM auth verify returned no token",
            });
          }
          token = verified.token;
        }

        if (this.generation === authGen) {
          const claims = parseJwtClaims(token);
          const nowMs = this.now();
          this.cachedToken = token;
          this.expiresAtMs =
            typeof claims.exp === "number"
              ? (claims.exp - 60) * 1_000
              : nowMs + DEFAULT_OPAQUE_TTL_MS;
        }
        return token;
      } finally {
        if (this.inFlight === flight) {
          this.inFlight = null;
        }
      }
    })();
    this.inFlight = flight;
    return flight;
  }
}
