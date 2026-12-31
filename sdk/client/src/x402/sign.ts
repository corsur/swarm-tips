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
  DEFAULT_SOLANA_PUBKEY_STR,
  SPL_TOKEN_PROGRAM_ID_STR,
  WireSolanaTransaction,
  asSolanaPublicKey,
  assertSolanaRpcMatchesNetwork,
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
  X402_USDC_ASSETS,
  encodeX402PaymentSignature,
  getRequirementAmountMicroUsdc,
  isX402EvmNetwork,
  isX402SolanaNetwork,
  normalizeX402Network,
  parsePaymentRequiredHeader,
  selectX402Requirement,
  type X402CanonicalNetwork,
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
const CANONICAL_USDC_DECIMALS = 6;
const DEFAULT_EIP3009_CLOCK_SKEW_SECS = 600;
const DEFAULT_MAX_TIMEOUT_SECS = 300;
/** Hard upper bound (10 minutes) on server-requested EIP-3009 `maxTimeoutSeconds` (`SDK-3`). */
export const MAX_EIP3009_TIMEOUT_SECS = 600;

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
  /**
   * Explicitly opt in to ambiguous wildcard cluster aliases (`"svm"`, `"evm"`) or
   * omitted `network` when `accepts[]` mixes Mainnet and Testnet on an unbound signer.
   * Defaults to `false` (fail closed to prevent Testnet->Mainnet cross-signing).
   */
  allowWildcardCluster?: boolean;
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
  /**
   * Optional explicit opt-in asset allowlist (contract address or SPL mint) overriding
   * the default canonical `X402_USDC_ASSETS[canonicalNetwork]` pin (`GHSA-m9q3-fhvp-qvc5` / `SDK-1`).
   */
  allowedAssets?: readonly string[];
  /**
   * Optional maximum allowed EIP-3009 `maxTimeoutSeconds` in seconds (defaults to
   * `MAX_EIP3009_TIMEOUT_SECS = 600`; rejects larger or non-finite server timeouts).
   */
  maxTimeoutSecondsCap?: number;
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

function isEvmAddress(value: string): value is `0x${string}` {
  return /^0x[0-9a-fA-F]{40}$/.test(value);
}

async function signBaseEip3009Payment(
  paymentRequired: X402PaymentRequired,
  requirement: X402PaymentRequirement,
  canonicalNetwork: typeof X402_NETWORK_BASE_MAINNET | typeof X402_NETWORK_BASE_SEPOLIA,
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
  const defaults = X402_EIP3009_DOMAIN_DEFAULTS[canonicalNetwork];
  const chainId = defaults.chainId;
  if (signer.chainId !== undefined) {
    const signerCanonical = normalizeX402Network(String(signer.chainId));
    if (signerCanonical !== canonicalNetwork) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation,
        message: `EVM signer chain ${signerCanonical} differs from x402 requirement network ${canonicalNetwork}`,
      });
    }
  }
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

  // Always derive EIP-712 domain parameters from canonical Circle USDC defaults,
  // and fail closed if server-supplied extra.name / extra.version disagrees (`SDK-1`).
  if (requirement.extra?.name !== undefined) {
    if (
      typeof requirement.extra.name !== "string" ||
      requirement.extra.name.trim() !== defaults.name
    ) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `x402 EVM requirement extra.name "${String(requirement.extra.name)}" disagrees with canonical USDC EIP-712 domain name "${defaults.name}" for ${canonicalNetwork}`,
      });
    }
  }
  if (requirement.extra?.version !== undefined) {
    if (
      typeof requirement.extra.version !== "string" ||
      requirement.extra.version.trim() !== defaults.version
    ) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `x402 EVM requirement extra.version "${String(requirement.extra.version)}" disagrees with canonical USDC EIP-712 domain version "${defaults.version}" for ${canonicalNetwork}`,
      });
    }
  }
  const domainName = defaults.name;
  const domainVersion = defaults.version;

  const maxTimeoutCap = opts.maxTimeoutSecondsCap ?? MAX_EIP3009_TIMEOUT_SECS;
  if (!Number.isSafeInteger(maxTimeoutCap) || maxTimeoutCap <= 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `maxTimeoutSecondsCap must be a positive safe integer, got ${String(maxTimeoutCap)}`,
    });
  }
  if (requirement.maxTimeoutSeconds !== undefined) {
    if (
      typeof requirement.maxTimeoutSeconds !== "number" ||
      !Number.isFinite(requirement.maxTimeoutSeconds) ||
      requirement.maxTimeoutSeconds <= 0 ||
      requirement.maxTimeoutSeconds > maxTimeoutCap
    ) {
      throw new SwarmClientError({
        code: "INVALID_RESPONSE",
        operation,
        message: `x402 requirement maxTimeoutSeconds (${String(requirement.maxTimeoutSeconds)}) is invalid or exceeds cap (${maxTimeoutCap}s)`,
      });
    }
  }

  const nowSecs = opts.nowSecs ?? Math.floor(Date.now() / 1000);
  if (typeof nowSecs !== "number" || !Number.isSafeInteger(nowSecs) || nowSecs < 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `nowSecs must be a non-negative safe integer, got ${String(nowSecs)}`,
    });
  }
  const timeoutSecs =
    requirement.maxTimeoutSeconds !== undefined
      ? Math.floor(requirement.maxTimeoutSeconds)
      : Math.min(DEFAULT_MAX_TIMEOUT_SECS, maxTimeoutCap);
  if (
    !Number.isSafeInteger(timeoutSecs) ||
    timeoutSecs < 1 ||
    timeoutSecs > maxTimeoutCap
  ) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `x402 requirement timeout (${String(timeoutSecs)}s) must be between 1s and maxTimeoutSecondsCap (${maxTimeoutCap}s)`,
    });
  }
  const validAfterNum =
    opts.validAfter ?? Math.max(0, nowSecs - DEFAULT_EIP3009_CLOCK_SKEW_SECS);
  const validBeforeNum = opts.validBefore ?? nowSecs + timeoutSecs;
  if (
    typeof validAfterNum !== "number" ||
    !Number.isSafeInteger(validAfterNum) ||
    validAfterNum < 0 ||
    typeof validBeforeNum !== "number" ||
    !Number.isSafeInteger(validBeforeNum) ||
    validBeforeNum < 0 ||
    validBeforeNum <= validAfterNum ||
    validBeforeNum <= nowSecs
  ) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Invalid EIP-3009 validity window (validAfter=${String(validAfterNum)}, validBefore=${String(validBeforeNum)}, nowSecs=${nowSecs})`,
    });
  }
  const validAfter = String(validAfterNum);
  const validBefore = String(validBeforeNum);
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
  canonicalNetwork: typeof X402_NETWORK_SOLANA_MAINNET | typeof X402_NETWORK_SOLANA_DEVNET,
  amountMicroUsdc: bigint,
  signer: SolanaSwarmSigner,
  opts: SignX402PaymentOptions,
  operation: string,
): Promise<SignedX402Payment> {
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
  if (feePayer === signer.address) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Refusing to sign x402 Solana payment where facilitator extra.feePayer equals signer address",
    });
  }
  if (requirement.payTo === DEFAULT_SOLANA_PUBKEY_STR || requirement.payTo === signer.address) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: "Refusing to sign x402 Solana payment to default/zero or self payTo address",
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

  if (
    requirement.extra?.decimals !== undefined &&
    requirement.extra.decimals !== CANONICAL_USDC_DECIMALS
  ) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `x402 Solana USDC requirement extra.decimals (${String(requirement.extra.decimals)}) must equal ${CANONICAL_USDC_DECIMALS}`,
    });
  }
  const decimals = CANONICAL_USDC_DECIMALS;

  const isCanonicalUsdcMint = requirement.asset === X402_USDC_ASSETS[canonicalNetwork];
  if (
    isCanonicalUsdcMint &&
    opts.tokenProgramId !== undefined &&
    opts.tokenProgramId !== SPL_TOKEN_PROGRAM_ID_STR
  ) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Canonical Solana USDC requires classic SPL Token program ${SPL_TOKEN_PROGRAM_ID_STR}`,
    });
  }
  const tokenProgramId = isCanonicalUsdcMint
    ? SPL_TOKEN_PROGRAM_ID_STR
    : (opts.tokenProgramId ?? SPL_TOKEN_PROGRAM_ID_STR);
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
    const expectedSolanaNetwork =
      canonicalNetwork === X402_NETWORK_SOLANA_MAINNET ? "mainnet" : "devnet";
    await assertSolanaRpcMatchesNetwork(rpcUrl, expectedSolanaNetwork, {
      fetchImpl: opts.fetch,
    });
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

  const trimmedNetwork = options.network?.trim();
  const explicitNetwork =
    trimmedNetwork && trimmedNetwork.length > 0 ? trimmedNetwork : undefined;
  const rawNetworkLower = explicitNetwork?.toLowerCase();
  const isWildcardNetwork = rawNetworkLower === "svm" || rawNetworkLower === "evm";

  if (isWildcardNetwork && !options.allowWildcardCluster) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation,
      message: `Ambiguous wildcard x402 network "${explicitNetwork}" is rejected in signX402Payment to prevent Testnet->Mainnet cross-signing. Pass an explicit CAIP-2 network ("${X402_NETWORK_BASE_MAINNET}", "${X402_NETWORK_BASE_SEPOLIA}", "${X402_NETWORK_SOLANA_MAINNET}", "${X402_NETWORK_SOLANA_DEVNET}") or canonical cluster alias ("base", "base-sepolia", "solana", "solana-devnet"), or explicitly opt in with allowWildcardCluster: true.`,
    });
  }

  const signerEvmCanonical =
    options.signer.chain === "evm" && options.signer.chainId !== undefined
      ? normalizeX402Network(String(options.signer.chainId))
      : undefined;

  // When network is omitted on a signer without a bound chainId (Solana signer or
  // chainId-less EVM signer), never silently pick between mixed Mainnet and Testnet
  // entries in accepts[] unless allowWildcardCluster is explicitly enabled.
  if (
    explicitNetwork === undefined &&
    signerEvmCanonical === undefined &&
    !options.allowWildcardCluster
  ) {
    const familyAccepts = decoded.accepts.filter(
      (r) =>
        r.scheme === "exact" &&
        (options.signer.chain === "evm"
          ? isX402EvmNetwork(r.network)
          : isX402SolanaNetwork(r.network)),
    );
    const distinctFamilyNetworks = new Set(
      familyAccepts.map((r) => normalizeX402Network(r.network)),
    );
    if (distinctFamilyNetworks.size > 1) {
      const offered = Array.from(distinctFamilyNetworks).join(", ");
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation,
        message: `Ambiguous x402 PAYMENT-REQUIRED challenge offers multiple ${options.signer.chain} networks (${offered}) without an explicit network or signer chainId. Pass an explicit CAIP-2 network ("${X402_NETWORK_BASE_MAINNET}", "${X402_NETWORK_BASE_SEPOLIA}", "${X402_NETWORK_SOLANA_MAINNET}", "${X402_NETWORK_SOLANA_DEVNET}") or canonical cluster alias ("base", "base-sepolia", "solana", "solana-devnet").`,
      });
    }
  }

  let preferredNetwork: string;
  if (rawNetworkLower === "evm" && signerEvmCanonical !== undefined) {
    // Even with allowWildcardCluster: true, never select an EVM network disagreeing with signer.chainId.
    const hasExactSignerMatch = decoded.accepts.some(
      (r) =>
        r.scheme === "exact" &&
        normalizeX402Network(r.network) === signerEvmCanonical,
    );
    const hasOtherEvmOffer = decoded.accepts.some(
      (r) => r.scheme === "exact" && isX402EvmNetwork(r.network),
    );
    if (!hasExactSignerMatch && hasOtherEvmOffer) {
      throw new SwarmClientError({
        code: "TRANSACTION_MISMATCH",
        operation,
        message: `EVM signer chain ${signerEvmCanonical} has no matching x402 requirement in accepts[]`,
      });
    }
    preferredNetwork = signerEvmCanonical;
  } else {
    preferredNetwork =
      explicitNetwork ??
      (options.signer.chain === "evm"
        ? signerEvmCanonical ?? X402_NETWORK_BASE_MAINNET
        : X402_NETWORK_SOLANA_MAINNET);
  }

  const requirement = selectX402Requirement(
    decoded,
    {
      network: preferredNetwork,
      scheme: "exact",
      allowAmbiguousNetwork: Boolean(options.allowWildcardCluster),
    },
    operation,
  );

  const amountMicroUsdc = getRequirementAmountMicroUsdc(requirement, operation);
  if (amountMicroUsdc <= 0n) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Refusing to sign x402 payment for non-positive amount (${amountMicroUsdc} micro-USDC)`,
    });
  }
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

  const canonicalNetwork = normalizeX402Network(requirement.network);
  if (!Object.prototype.hasOwnProperty.call(X402_USDC_ASSETS, canonicalNetwork)) {
    throw new SwarmClientError({
      code: "INVALID_RESPONSE",
      operation,
      message: `Unsupported x402 payment network "${requirement.network}" (not in canonical X402_USDC_ASSETS)`,
    });
  }
  const typedNetwork = canonicalNetwork as X402CanonicalNetwork;
  const canonicalAsset = X402_USDC_ASSETS[typedNetwork];
  const explicitAllowedAssets = options.allowedAssets;
  const isEvm = isX402EvmNetwork(typedNetwork);
  const assetAllowed =
    explicitAllowedAssets && explicitAllowedAssets.length > 0
      ? isEvm
        ? explicitAllowedAssets.some(
            (a) => a.toLowerCase() === requirement.asset.toLowerCase(),
          )
        : explicitAllowedAssets.some((a) => a === requirement.asset)
      : isEvm
        ? requirement.asset.toLowerCase() === canonicalAsset.toLowerCase()
        : requirement.asset === canonicalAsset;
  if (!assetAllowed) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation,
      message: `Refusing to sign x402 payment for non-canonical asset "${requirement.asset}" on ${typedNetwork} (expected ${canonicalAsset})`,
    });
  }

  if (
    typedNetwork === X402_NETWORK_BASE_MAINNET ||
    typedNetwork === X402_NETWORK_BASE_SEPOLIA
  ) {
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
      typedNetwork,
      amountMicroUsdc,
      options.signer,
      options,
      operation,
    );
  }

  if (
    typedNetwork === X402_NETWORK_SOLANA_MAINNET ||
    typedNetwork === X402_NETWORK_SOLANA_DEVNET
  ) {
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
      typedNetwork,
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
