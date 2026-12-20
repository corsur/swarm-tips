import { Buffer } from "buffer";
import { SwarmClientError } from "../errors.js";
import type { FetchLike } from "../http.js";
import type {
  EvmSwarmSigner,
  EvmTypedData,
  SolanaSwarmSigner,
  SwarmSigner,
} from "../signer/types.js";
import {
  SPL_TOKEN_PROGRAM_ID_STR,
  WireSolanaTransaction,
  asSolanaPublicKey,
  associatedTokenAddress,
  buildComputeBudgetSetLimitInstruction,
  buildComputeBudgetSetPriceInstruction,
  buildSplMemoInstruction,
  buildSplTransferCheckedInstruction,
  createSolanaJsonRpcClient,
  isValidCanonicalSolanaPubkey,
  serializeUnsignedSolanaTransaction,
  type SolanaInstructionInput,
} from "../solana/primitives.js";
import {
  X402_EIP3009_DOMAIN_DEFAULTS,
  X402_NETWORK_BASE_MAINNET,
  X402_NETWORK_BASE_SEPOLIA,
  X402_NETWORK_SOLANA_DEVNET,
  X402_NETWORK_SOLANA_MAINNET,
  encodeX402PaymentSignature,
  getRequirementAmountMicroUsdc,
  isX402EvmNetwork,
  isX402SolanaNetwork,
  normalizeX402Network,
  parsePaymentRequiredHeader,
  selectX402Requirement,
  type X402EvmAuthorization,
  type X402PaymentPayload,
  type X402PaymentRequired,
  type X402PaymentRequirement,
} from "./parse.js";

const DEFAULT_SOLANA_RPC_BY_CAIP2: Readonly<Record<string, string>> = {
  [X402_NETWORK_SOLANA_MAINNET]: "https://api.mainnet-beta.solana.com",
  [X402_NETWORK_SOLANA_DEVNET]: "https://api.devnet.solana.com",
};

const DEFAULT_SOLANA_CU_LIMIT = 200_000;
const DEFAULT_SOLANA_CU_PRICE_MICROLAMPORTS = 1n;
const MAX_SOLANA_CU_PRICE_MICROLAMPORTS = 5_000_000n;
const DEFAULT_USDC_DECIMALS = 6;
const DEFAULT_EIP3009_CLOCK_SKEW_SECS = 600;
const DEFAULT_MAX_TIMEOUT_SECS = 300;

export interface SignX402PaymentOptions {
  /** Base64 `PAYMENT-REQUIRED` header string or pre-parsed `X402PaymentRequired` challenge. */
  paymentRequired: string | X402PaymentRequired;
  /** Solana or EVM signer matching the chosen requirement network. */
  signer: SwarmSigner;
  /**
   * C9 Fail-Closed Spend Cap in micro-USDC (`1 USDC = 1_000_000n`).
   * **Defaults to `0n`**, so callers MUST explicitly opt in to a spend budget
   * before signing any non-zero payment.
   */
  maxAmountMicroUsdc?: bigint;
  /** Optional network preference (`"base"`, `"solana"`, `"base-sepolia"`, `"solana-devnet"`, or CAIP-2). */
  network?: string;
  /** Optional explicit Solana RPC URL (used only for Solana `getLatestBlockhash` if `recentBlockhash` is omitted). */
  solanaRpcUrl?: string;
  /** Optional pre-fetched Solana recent blockhash (skips RPC fetch when provided). */
  recentBlockhash?: string;
  /** Optional custom `fetch` implementation for Solana JSON-RPC `getLatestBlockhash`. */
  fetch?: FetchLike;
  /** Optional Solana SPL Token program override (defaults to classic SPL Token). */
  tokenProgramId?: string;
  /** Optional Solana ComputeUnitLimit (defaults to `200_000`). */
  computeUnitLimit?: number;
  /** Optional Solana ComputeUnitPrice in micro-lamports/CU (defaults to `1n`, capped at `5_000_000n`). */
  computeUnitPriceMicroLamports?: bigint;
  /** Optional short UTF-8 SPL Memo attached to Solana x402 transactions. */
  memo?: string;
  /** Optional deterministic 32-byte `0x`-hex nonce override for EVM EIP-3009 signing. */
  nonce?: `0x${string}`;
  /** Optional deterministic unix timestamp (seconds) override for EVM EIP-3009 validity window. */
  nowSecs?: number;
  /** Optional custom `validAfter` unix seconds override for EVM EIP-3009. */
  validAfter?: number;
  /** Optional custom `validBefore` unix seconds override for EVM EIP-3009. */
  validBefore?: number;
  /** Optional operation label for structured `SwarmClientError`. */
  operation?: string;
}

export interface SignedX402Payment {
  /** Base64-encoded `PAYMENT-SIGNATURE` HTTP header value ready for retry. */
  paymentSignature: string;
  /** Decoded x402 v2 payment payload object prior to base64 encoding. */
  payload: X402PaymentPayload;
  /** The exact `accepts[]` requirement selected and signed. */
  requirement: X402PaymentRequirement;
  /** Exact atomic amount authorized in micro-USDC (`bigint`). */
  amountMicroUsdc: bigint;
  /** Canonical CAIP-2 network identifier signed for. */
  network: string;
}

function randomBytes32Hex(): `0x${string}` {
  const bytes = new Uint8Array(32);
  if (globalThis.crypto?.getRandomValues) {
    globalThis.crypto.getRandomValues(bytes);
  } else {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "x402.signPayment",
      message: "globalThis.crypto.getRandomValues is required to generate EIP-3009 nonces",
    });
  }
  return `0x${Buffer.from(bytes).toString("hex")}`;
}

function parseEvmChainId(caip2: string, operation: string): number {
  const match = /^eip155:(\d+)$/.exec(caip2);
  const parsed = match ? Number(match[1]) : Number.NaN;
  if (!Number.isSafeInteger(parsed) || parsed <= 0) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Unsupported EVM CAIP-2 network in x402 requirement: ${caip2}`,
    });
  }
  return parsed;
}

function isEvmAddress(value: string): value is `0x${string}` {
  return /^0x[0-9a-fA-F]{40}$/.test(value);
}

async function signBaseEip3009Payment(
  paymentRequired: X402PaymentRequired,
  requirement: X402PaymentRequirement,
  amountMicroUsdc: bigint,
  signer: EvmSwarmSigner,
  opts: SignX402PaymentOptions,
  operation: string,
): Promise<SignedX402Payment> {
  if (typeof signer.signTypedData !== "function") {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message:
        "EVM signer does not support EIP-712 signTypedData (required for x402 Base EIP-3009 USDC authorization)",
    });
  }
  const canonicalNetwork = normalizeX402Network(requirement.network);
  const chainId = parseEvmChainId(canonicalNetwork, operation);
  if (!isEvmAddress(requirement.asset)) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Invalid EVM USDC asset address in x402 requirement: ${requirement.asset}`,
    });
  }
  if (!isEvmAddress(requirement.payTo)) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Invalid EVM payTo address in x402 requirement: ${requirement.payTo}`,
    });
  }
  if (requirement.payTo.toLowerCase() === "0x0000000000000000000000000000000000000000") {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Refusing to sign x402 payment to zero EVM address",
    });
  }

  const defaults =
    canonicalNetwork === X402_NETWORK_BASE_MAINNET
      ? X402_EIP3009_DOMAIN_DEFAULTS[X402_NETWORK_BASE_MAINNET]
      : canonicalNetwork === X402_NETWORK_BASE_SEPOLIA
      ? X402_EIP3009_DOMAIN_DEFAULTS[X402_NETWORK_BASE_SEPOLIA]
      : undefined;

  const domainName =
    typeof requirement.extra?.name === "string" && requirement.extra.name.trim()
      ? requirement.extra.name.trim()
      : defaults?.name;
  const domainVersion =
    typeof requirement.extra?.version === "string" && requirement.extra.version.trim()
      ? requirement.extra.version.trim()
      : defaults?.version ?? "2";
  if (!domainName) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `x402 EVM requirement for ${canonicalNetwork} is missing EIP-712 domain extra.name`,
    });
  }

  const nowSecs = opts.nowSecs ?? Math.floor(Date.now() / 1000);
  const timeoutSecs =
    typeof requirement.maxTimeoutSeconds === "number" &&
    Number.isFinite(requirement.maxTimeoutSeconds) &&
    requirement.maxTimeoutSeconds > 0
      ? Math.floor(requirement.maxTimeoutSeconds)
      : DEFAULT_MAX_TIMEOUT_SECS;
  const validAfter = String(
    opts.validAfter ?? Math.max(0, nowSecs - DEFAULT_EIP3009_CLOCK_SKEW_SECS),
  );
  const validBefore = String(opts.validBefore ?? nowSecs + timeoutSecs);
  const nonce: `0x${string}` = opts.nonce ?? randomBytes32Hex();
  if (!/^0x[0-9a-fA-F]{64}$/.test(nonce)) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "EIP-3009 nonce must be a 0x-prefixed 32-byte hex string",
    });
  }

  const authorization: X402EvmAuthorization = {
    from: signer.address,
    to: requirement.payTo,
    value: amountMicroUsdc.toString(),
    validAfter,
    validBefore,
    nonce,
  };

  const typedData: EvmTypedData = {
    domain: {
      name: domainName,
      version: domainVersion,
      chainId,
      verifyingContract: requirement.asset,
    },
    types: {
      TransferWithAuthorization: [
        { name: "from", type: "address" },
        { name: "to", type: "address" },
        { name: "value", type: "uint256" },
        { name: "validAfter", type: "uint256" },
        { name: "validBefore", type: "uint256" },
        { name: "nonce", type: "bytes32" },
      ],
    },
    primaryType: "TransferWithAuthorization",
    message: {
      from: authorization.from,
      to: authorization.to,
      value: amountMicroUsdc,
      validAfter: BigInt(validAfter),
      validBefore: BigInt(validBefore),
      nonce: authorization.nonce,
    },
  };

  const signature = await signer.signTypedData(typedData);
  const payload: X402PaymentPayload = {
    x402Version: 2,
    ...(paymentRequired.resource ? { resource: paymentRequired.resource } : {}),
    accepted: requirement,
    payload: {
      signature,
      authorization,
    },
  };

  return {
    paymentSignature: encodeX402PaymentSignature(payload),
    payload,
    requirement,
    amountMicroUsdc,
    network: canonicalNetwork,
  };
}

async function signSolanaTransferCheckedPayment(
  paymentRequired: X402PaymentRequired,
  requirement: X402PaymentRequirement,
  amountMicroUsdc: bigint,
  signer: SolanaSwarmSigner,
  opts: SignX402PaymentOptions,
  operation: string,
): Promise<SignedX402Payment> {
  const canonicalNetwork = normalizeX402Network(requirement.network);
  const feePayer = requirement.extra?.feePayer;
  if (typeof feePayer !== "string" || !isValidCanonicalSolanaPubkey(feePayer)) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message:
        "x402 Solana requirement is missing a valid canonical facilitator extra.feePayer pubkey",
    });
  }
  if (!isValidCanonicalSolanaPubkey(requirement.asset)) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Invalid Solana USDC mint in x402 requirement: ${requirement.asset}`,
    });
  }
  if (!isValidCanonicalSolanaPubkey(requirement.payTo)) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Invalid Solana payTo pubkey in x402 requirement: ${requirement.payTo}`,
    });
  }
  if (!isValidCanonicalSolanaPubkey(signer.address)) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Invalid Solana signer address: ${signer.address}`,
    });
  }

  const cuLimit = opts.computeUnitLimit ?? DEFAULT_SOLANA_CU_LIMIT;
  if (!Number.isInteger(cuLimit) || cuLimit < 1 || cuLimit > 1_400_000) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `computeUnitLimit out of bounds (1..1400000): ${cuLimit}`,
    });
  }
  const cuPrice =
    opts.computeUnitPriceMicroLamports ?? DEFAULT_SOLANA_CU_PRICE_MICROLAMPORTS;
  if (cuPrice < 0n || cuPrice > MAX_SOLANA_CU_PRICE_MICROLAMPORTS) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `computeUnitPriceMicroLamports out of bounds (0..${MAX_SOLANA_CU_PRICE_MICROLAMPORTS}): ${cuPrice}`,
    });
  }

  const decimals =
    typeof requirement.extra?.decimals === "number" &&
    Number.isInteger(requirement.extra.decimals) &&
    requirement.extra.decimals >= 0 &&
    requirement.extra.decimals <= 18
      ? requirement.extra.decimals
      : DEFAULT_USDC_DECIMALS;

  const tokenProgramId = opts.tokenProgramId ?? SPL_TOKEN_PROGRAM_ID_STR;
  const sourceAta = associatedTokenAddress(
    requirement.asset,
    signer.address,
    tokenProgramId,
  );
  const destinationAta = associatedTokenAddress(
    requirement.asset,
    requirement.payTo,
    tokenProgramId,
  );

  let blockhash = opts.recentBlockhash;
  if (!blockhash) {
    const rpcUrl =
      opts.solanaRpcUrl ?? DEFAULT_SOLANA_RPC_BY_CAIP2[canonicalNetwork];
    if (!rpcUrl) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `solanaRpcUrl or recentBlockhash is required for Solana network ${canonicalNetwork}`,
      });
    }
    const rpc = createSolanaJsonRpcClient(rpcUrl, { fetch: opts.fetch });
    const latest = await rpc.getLatestBlockhash("confirmed");
    blockhash = latest.blockhash;
  }

  const instructions: SolanaInstructionInput[] = [
    buildComputeBudgetSetLimitInstruction(cuLimit),
    buildComputeBudgetSetPriceInstruction(cuPrice),
    buildSplTransferCheckedInstruction({
      sourceAta,
      mint: requirement.asset,
      destinationAta,
      owner: signer.address,
      amount: amountMicroUsdc,
      decimals,
      tokenProgramId,
    }),
  ];
  if (opts.memo !== undefined) {
    instructions.push(buildSplMemoInstruction(opts.memo));
  }

  const unsignedBase64 = serializeUnsignedSolanaTransaction({
    feePayer: asSolanaPublicKey(feePayer),
    recentBlockhash: blockhash,
    instructions,
    version: "v0",
  });
  const unsignedBytes = Buffer.from(unsignedBase64, "base64");

  // Prefer `@solana/web3.js` `VersionedTransaction` when installed so browser wallet adapters
  // receive a genuine `VersionedTransaction` instance, falling back to zero-dep `WireSolanaTransaction`.
  const web3 = await import("@solana/web3.js").catch(() => null);
  let signedBytes: Uint8Array;
  if (web3) {
    const vtx = web3.VersionedTransaction.deserialize(unsignedBytes);
    const signed = await signer.signTransaction(vtx);
    signedBytes = signed.serialize();
  } else {
    const wireTx = WireSolanaTransaction.fromBytes(unsignedBytes);
    const signed = await signer.signTransaction(
      wireTx as unknown as Parameters<SolanaSwarmSigner["signTransaction"]>[0],
    );
    signedBytes = (signed as unknown as { serialize(): Uint8Array }).serialize();
  }

  const txBase64 = Buffer.from(signedBytes).toString("base64");
  const payload: X402PaymentPayload = {
    x402Version: 2,
    ...(paymentRequired.resource ? { resource: paymentRequired.resource } : {}),
    accepted: requirement,
    payload: {
      transaction: txBase64,
    },
  };

  return {
    paymentSignature: encodeX402PaymentSignature(payload),
    payload,
    requirement,
    amountMicroUsdc,
    network: canonicalNetwork,
  };
}

/**
 * Sign an x402 v2 `PAYMENT-REQUIRED` challenge for either Base USDC (EIP-3009
 * `TransferWithAuthorization`) or Solana USDC (v0 `VersionedTransaction` `TransferChecked`
 * with facilitator `feePayer`).
 *
 * **C9 Safety Invariant:** `maxAmountMicroUsdc` defaults to `0n` (fail closed). Callers
 * MUST pass an explicit positive `maxAmountMicroUsdc` cap authorizing the maximum micro-USDC
 * spend before any payment authorization is signed.
 */
export async function signX402Payment(
  options: SignX402PaymentOptions,
): Promise<SignedX402Payment> {
  const operation = options.operation ?? "x402.signPayment";
  const cap = options.maxAmountMicroUsdc ?? 0n;
  if (typeof cap !== "bigint" || cap < 0n) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: "maxAmountMicroUsdc must be a non-negative bigint",
    });
  }

  const decoded =
    typeof options.paymentRequired === "string"
      ? parsePaymentRequiredHeader(options.paymentRequired, operation)
      : options.paymentRequired;

  const preferredNetwork =
    options.network ??
    (options.signer.chain === "evm"
      ? options.signer.chainId !== undefined
        ? normalizeX402Network(String(options.signer.chainId))
        : "evm"
      : "solana");

  const requirement = selectX402Requirement(
    decoded,
    { network: preferredNetwork, scheme: "exact" },
    operation,
  );

  const amountMicroUsdc = getRequirementAmountMicroUsdc(requirement, operation);
  if (amountMicroUsdc > cap) {
    const reqUsdc = (Number(amountMicroUsdc) / 1_000_000).toFixed(6);
    const capUsdc = (Number(cap) / 1_000_000).toFixed(6);
    throw new SwarmClientError({
      code: "SPEND_CAP_EXCEEDED",
      operation,
      message:
        cap === 0n
          ? `x402 payment requires ${amountMicroUsdc} micro-USDC ($${reqUsdc}), but maxAmountMicroUsdc is 0 (default fail-closed C9 spend cap — pass an explicit maxAmountMicroUsdc cap to authorize spend)`
          : `x402 payment requires ${amountMicroUsdc} micro-USDC ($${reqUsdc}), exceeding maxAmountMicroUsdc cap ${cap} ($${capUsdc})`,
    });
  }

  if (isX402EvmNetwork(requirement.network)) {
    if (options.signer.chain !== "evm") {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Selected x402 network ${requirement.network} requires an EVM signer, got ${options.signer.chain}`,
      });
    }
    return signBaseEip3009Payment(
      decoded,
      requirement,
      amountMicroUsdc,
      options.signer,
      options,
      operation,
    );
  }

  if (isX402SolanaNetwork(requirement.network)) {
    if (options.signer.chain !== "solana") {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Selected x402 network ${requirement.network} requires a Solana signer, got ${options.signer.chain}`,
      });
    }
    return signSolanaTransferCheckedPayment(
      decoded,
      requirement,
      amountMicroUsdc,
      options.signer,
      options,
      operation,
    );
  }

  throw new SwarmClientError({
    code: "INVALID_ARGUMENT",
    operation,
    message: `Unsupported x402 payment network: ${requirement.network}`,
  });
}
