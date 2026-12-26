import { Buffer } from "buffer";
import { SwarmClientError } from "../errors.js";

/** Canonical CAIP-2 network identifiers for x402 v2 USDC settlement. */
export const X402_NETWORK_BASE_MAINNET = "eip155:8453" as const;
export const X402_NETWORK_BASE_SEPOLIA = "eip155:84532" as const;
export const X402_NETWORK_SOLANA_MAINNET =
  "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp" as const;
export const X402_NETWORK_SOLANA_DEVNET =
  "solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1" as const;

export type X402CanonicalNetwork =
  | typeof X402_NETWORK_BASE_MAINNET
  | typeof X402_NETWORK_BASE_SEPOLIA
  | typeof X402_NETWORK_SOLANA_MAINNET
  | typeof X402_NETWORK_SOLANA_DEVNET;

/** Canonical USDC asset addresses / mints keyed by CAIP-2 network. */
export const X402_USDC_ASSETS: Readonly<Record<X402CanonicalNetwork, string>> = {
  [X402_NETWORK_BASE_MAINNET]: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
  [X402_NETWORK_BASE_SEPOLIA]: "0x036CbD53842c5426634e7929541eC2318f3dCF7e",
  [X402_NETWORK_SOLANA_MAINNET]: "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
  [X402_NETWORK_SOLANA_DEVNET]: "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU",
};

/** Default EIP-712 domain parameters for Circle USDC EIP-3009 `TransferWithAuthorization`. */
export const X402_EIP3009_DOMAIN_DEFAULTS: Readonly<
  Record<
    typeof X402_NETWORK_BASE_MAINNET | typeof X402_NETWORK_BASE_SEPOLIA,
    { readonly name: string; readonly version: string; readonly chainId: number }
  >
> = {
  [X402_NETWORK_BASE_MAINNET]: {
    name: "USD Coin",
    version: "2",
    chainId: 8453,
  },
  [X402_NETWORK_BASE_SEPOLIA]: {
    name: "USDC",
    version: "2",
    chainId: 84532,
  },
};

export interface X402Resource {
  url: string;
  description?: string;
  mimeType?: string;
  [key: string]: unknown;
}

export interface X402PaymentRequirementExtra {
  /** Base EIP-712 USDC token domain name (`"USD Coin"` on Mainnet, `"USDC"` on Sepolia). */
  name?: string;
  /** Base EIP-712 USDC token domain version (`"2"`). */
  version?: string;
  /** Solana facilitator fee payer pubkey (base58) for gas-sponsored USDC `TransferChecked`. */
  feePayer?: string;
  /** Token decimals (6 for USDC). */
  decimals?: number;
  currency?: string;
  bucket?: string;
  [key: string]: unknown;
}

export interface X402PaymentRequirement {
  scheme: string;
  network: string;
  /** x402 v2 exact atomic amount in base units (micro-USDC for 6-decimal USDC). */
  amount?: string;
  /** Legacy / compatibility alias for `amount` emitted alongside v2 `amount`. */
  maxAmountRequired?: string;
  asset: string;
  payTo: string;
  maxTimeoutSeconds?: number;
  extra?: X402PaymentRequirementExtra;
  [key: string]: unknown;
}

export interface X402PaymentRequired {
  x402Version: number;
  error?: string;
  resource?: X402Resource;
  accepts: X402PaymentRequirement[];
  [key: string]: unknown;
}

export interface X402EvmAuthorization {
  from: `0x${string}`;
  to: `0x${string}`;
  value: string;
  validAfter: string;
  validBefore: string;
  nonce: `0x${string}`;
}

export interface X402PaymentPayload {
  x402Version: 2;
  resource?: X402Resource;
  accepted: X402PaymentRequirement;
  payload:
    | {
        signature: `0x${string}`;
        authorization: X402EvmAuthorization;
      }
    | {
        transaction: string;
      }
    | Record<string, unknown>;
}

/**
 * Normalize shorthand chain names (`"base"`, `"base-sepolia"`, `"solana"`, `"solana-devnet"`)
 * into canonical CAIP-2 x402 network identifiers.
 */
export function normalizeX402Network(network: string): string {
  const trimmed = network.trim();
  const lower = trimmed.toLowerCase();
  if (lower === "base" || lower === "base-mainnet" || lower === "8453") {
    return X402_NETWORK_BASE_MAINNET;
  }
  if (lower === "base-sepolia" || lower === "84532") {
    return X402_NETWORK_BASE_SEPOLIA;
  }
  if (lower === "solana" || lower === "solana-mainnet" || lower === "mainnet") {
    return X402_NETWORK_SOLANA_MAINNET;
  }
  if (lower === "solana-devnet" || lower === "devnet") {
    return X402_NETWORK_SOLANA_DEVNET;
  }
  return trimmed;
}

export function isX402EvmNetwork(network: string): boolean {
  return normalizeX402Network(network).startsWith("eip155:");
}

export function isX402SolanaNetwork(network: string): boolean {
  return normalizeX402Network(network).startsWith("solana:");
}

function decodeBase64Utf8(raw: string): string {
  const trimmed = raw.trim();
  const normalized = trimmed.replace(/-/g, "+").replace(/_/g, "/");
  const pad = normalized.length % 4 === 0 ? "" : "=".repeat(4 - (normalized.length % 4));
  return Buffer.from(`${normalized}${pad}`, "base64").toString("utf8");
}

/**
 * Decode a base64 (or raw JSON) x402 `PAYMENT-REQUIRED` header into a validated
 * `X402PaymentRequired` object. Pure HTTP / zero-Web3.
 */
export function parsePaymentRequiredHeader(
  header: string,
  operation = "x402.parsePaymentRequiredHeader",
): X402PaymentRequired {
  if (typeof header !== "string" || !header.trim()) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Missing or empty x402 PAYMENT-REQUIRED header",
    });
  }
  const trimmed = header.trim();
  let parsed: unknown;
  try {
    const jsonText = trimmed.startsWith("{") ? trimmed : decodeBase64Utf8(trimmed);
    parsed = JSON.parse(jsonText);
  } catch (cause) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Malformed x402 PAYMENT-REQUIRED header (expected base64 JSON)",
      cause,
    });
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Malformed x402 PAYMENT-REQUIRED payload (expected JSON object)",
    });
  }
  const rec = parsed as Record<string, unknown>;
  const version = rec.x402Version;
  if (typeof version !== "number" || !Number.isInteger(version) || version < 1) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Invalid x402Version in PAYMENT-REQUIRED header: ${String(version)}`,
    });
  }
  if (!Array.isArray(rec.accepts) || rec.accepts.length === 0) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "x402 PAYMENT-REQUIRED header contains no accepts[] payment requirements",
    });
  }
  const accepts: X402PaymentRequirement[] = [];
  for (let i = 0; i < rec.accepts.length; i += 1) {
    const entry = rec.accepts[i];
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `Malformed accepts[${i}] entry in PAYMENT-REQUIRED header`,
      });
    }
    const item = entry as Record<string, unknown>;
    if (
      typeof item.scheme !== "string" ||
      typeof item.network !== "string" ||
      typeof item.asset !== "string" ||
      typeof item.payTo !== "string"
    ) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `accepts[${i}] is missing required scheme/network/asset/payTo string fields`,
      });
    }
    const amountStr =
      typeof item.amount === "string"
        ? item.amount
        : typeof item.maxAmountRequired === "string"
        ? item.maxAmountRequired
        : undefined;
    if (!amountStr || !/^\d+$/.test(amountStr)) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `accepts[${i}] is missing a valid integer amount/maxAmountRequired string`,
      });
    }
    accepts.push(item as X402PaymentRequirement);
  }
  return {
    ...(rec as Record<string, unknown>),
    x402Version: version,
    accepts,
  } as X402PaymentRequired;
}

/**
 * Extract the atomic micro-USDC integer amount (`bigint`) from an x402 payment requirement.
 */
export function getRequirementAmountMicroUsdc(
  requirement: X402PaymentRequirement,
  operation = "x402.getRequirementAmountMicroUsdc",
): bigint {
  const raw = requirement.amount ?? requirement.maxAmountRequired;
  if (typeof raw !== "string" || !/^\d+$/.test(raw.trim())) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Invalid x402 requirement amount: ${String(raw)}`,
    });
  }
  return BigInt(raw.trim());
}

/**
 * Convert a human USDC decimal amount (e.g. `5`, `"5.00"`, `"0.25"`) into exact 6-decimal
 * micro-USDC atomic units (`bigint`) without floating-point rounding drift.
 */
export function parseUsdcToMicroUsdc(
  amountUsdc: number | string | bigint,
  operation = "x402.parseUsdcToMicroUsdc",
): bigint {
  if (typeof amountUsdc === "bigint") {
    if (amountUsdc < 0n) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: "USDC amount must be non-negative",
      });
    }
    return amountUsdc * 1_000_000n;
  }
  const str = typeof amountUsdc === "number" ? String(amountUsdc) : amountUsdc.trim();
  if (!/^\d+(?:\.\d{1,6})?$/.test(str)) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Invalid USDC amount "${str}" (expected non-negative decimal with up to 6 fractional digits)`,
    });
  }
  const [whole, frac = ""] = str.split(".");
  return BigInt(whole) * 1_000_000n + BigInt(frac.padEnd(6, "0"));
}

export interface SelectX402RequirementOptions {
  /** Preferred chain/network (`"base"`, `"solana"`, `"base-sepolia"`, `"solana-devnet"`, or full CAIP-2). */
  network?: string;
  /** Optional signer chain family filter (`"solana"` or `"evm"`). */
  signerChain?: "solana" | "evm";
  /** Required payment scheme; defaults to `"exact"`. */
  scheme?: string;
  /** Optional asset contract/mint filter. */
  asset?: string;
  /**
   * Explicitly opt in to selecting the first matching requirement when a wildcard
   * filter (`"evm"`, `"svm"`, `signerChain`, or omitted `network`) matches multiple
   * distinct networks (e.g., mixed Mainnet and Testnet entries in `accepts[]`).
   * Defaults to `false` (fail closed to prevent Testnet->Mainnet cross-signing).
   */
  allowAmbiguousNetwork?: boolean;
}

/**
 * Select a single matching `accepts[]` entry from a decoded `PAYMENT-REQUIRED` challenge.
 */
export function selectX402Requirement(
  paymentRequired: X402PaymentRequired,
  opts: SelectX402RequirementOptions = {},
  operation = "x402.selectRequirement",
): X402PaymentRequirement {
  const scheme = opts.scheme ?? "exact";
  const byScheme = paymentRequired.accepts.filter((r) => r.scheme === scheme);
  if (byScheme.length === 0) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `No x402 payment requirement matched scheme "${scheme}"`,
    });
  }

  let candidates = byScheme;
  let isWildcardSelection = false;
  if (opts.network) {
    const rawLower = opts.network.trim().toLowerCase();
    if (rawLower === "evm") {
      isWildcardSelection = true;
      candidates = candidates.filter((r) => isX402EvmNetwork(r.network));
    } else if (rawLower === "svm") {
      isWildcardSelection = true;
      candidates = candidates.filter((r) => isX402SolanaNetwork(r.network));
    } else {
      const normalized = normalizeX402Network(opts.network);
      candidates = candidates.filter(
        (r) => normalizeX402Network(r.network) === normalized,
      );
    }
  } else if (opts.signerChain === "evm") {
    isWildcardSelection = true;
    candidates = candidates.filter((r) => isX402EvmNetwork(r.network));
  } else if (opts.signerChain === "solana") {
    isWildcardSelection = true;
    candidates = candidates.filter((r) => isX402SolanaNetwork(r.network));
  } else {
    isWildcardSelection = true;
  }

  if (opts.asset) {
    const targetAsset = opts.asset.toLowerCase();
    candidates = candidates.filter((r) => r.asset.toLowerCase() === targetAsset);
  }

  if (candidates.length === 0) {
    const offered = byScheme.map((r) => r.network).join(", ");
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `No x402 payment requirement matched network "${opts.network ?? "any"}" (offered: ${offered})`,
    });
  }

  if (isWildcardSelection && !opts.allowAmbiguousNetwork) {
    const distinctNetworks = new Set(
      candidates.map((r) => normalizeX402Network(r.network)),
    );
    if (distinctNetworks.size > 1) {
      const offered = Array.from(distinctNetworks).join(", ");
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Ambiguous x402 requirement selection for "${opts.network ?? opts.signerChain ?? "any"}": accepts[] mixes multiple networks (${offered}). Pass an explicit CAIP-2 network ("${X402_NETWORK_BASE_MAINNET}", "${X402_NETWORK_BASE_SEPOLIA}", "${X402_NETWORK_SOLANA_MAINNET}", "${X402_NETWORK_SOLANA_DEVNET}") or canonical cluster alias ("base", "base-sepolia", "solana", "solana-devnet").`,
      });
    }
  }

  return candidates[0];
}

/**
 * Encode an x402 v2 `X402PaymentPayload` as a base64 `PAYMENT-SIGNATURE` header value.
 */
export function encodeX402PaymentSignature(payload: X402PaymentPayload): string {
  return Buffer.from(JSON.stringify(payload), "utf8").toString("base64");
}

/**
 * Decode a base64 `PAYMENT-SIGNATURE` header back into an `X402PaymentPayload`.
 */
export function decodeX402PaymentSignature(
  header: string,
  operation = "x402.decodePaymentSignature",
): X402PaymentPayload {
  try {
    const parsed = JSON.parse(decodeBase64Utf8(header)) as X402PaymentPayload;
    if (!parsed || typeof parsed !== "object" || parsed.x402Version !== 2) {
      throw new Error("expected x402Version === 2");
    }
    return parsed;
  } catch (cause) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "Malformed x402 PAYMENT-SIGNATURE header",
      cause,
    });
  }
}
