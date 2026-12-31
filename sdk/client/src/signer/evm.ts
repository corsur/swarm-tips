import { secp256k1 } from "@noble/curves/secp256k1.js";
import { keccak_256 } from "@noble/hashes/sha3.js";
import { Buffer } from "buffer";
import { SwarmClientError } from "../errors.js";
import { redactRpcUrlForError, sanitizeRpcErrorDetail } from "../solana/primitives.js";
import {
  redactSigner,
  type EvmCallRequest,
  type EvmSwarmSigner,
  type EvmTypedData,
  type EvmTypedDataField,
} from "./types.js";

function keccak256Bytes(input: Uint8Array): Uint8Array {
  return keccak_256(input);
}

function toEip55Address(lowerHexNoPrefix: string): `0x${string}` {
  const clean = lowerHexNoPrefix.toLowerCase();
  const hash = keccak256Bytes(new TextEncoder().encode(clean));
  let out = "0x";
  for (let i = 0; i < 40; i++) {
    const nibble = (hash[i >> 1] >> (i % 2 === 0 ? 4 : 0)) & 0x0f;
    out += nibble >= 8 ? clean[i].toUpperCase() : clean[i];
  }
  return out as `0x${string}`;
}

function signDigestHex(digest32: Uint8Array, secretBytes: Uint8Array): `0x${string}` {
  // `@noble/curves/secp256k1` `format: "recovered"` returns 65 bytes: [recovery(1), r(32), s(32)].
  const recSig = secp256k1.sign(digest32, secretBytes, {
    prehash: false,
    lowS: true,
    format: "recovered",
  });
  const recovery = recSig[0];
  const rsHex = Buffer.from(recSig.subarray(1, 65)).toString("hex");
  const vHex = (recovery + 27).toString(16).padStart(2, "0");
  return `0x${rsHex}${vHex}`;
}

function hexToBytes(hex: string, field: string): Uint8Array {
  const clean = hex.startsWith("0x") || hex.startsWith("0X") ? hex.slice(2) : hex;
  if (clean.length % 2 !== 0 || !/^[0-9a-fA-F]*$/.test(clean)) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "signer.signTypedData",
      message: `Invalid hex string for EIP-712 field ${field}`,
    });
  }
  return Uint8Array.from(Buffer.from(clean, "hex"));
}

function encodeUint256BE(value: unknown, signed: boolean, bits: number, field: string): Uint8Array {
  let n: bigint;
  if (typeof value === "bigint") n = value;
  else if (typeof value === "number" && Number.isSafeInteger(value)) n = BigInt(value);
  else if (typeof value === "string" && /^-?(0x[0-9a-fA-F]+|\d+)$/.test(value.trim())) {
    n = BigInt(value.trim());
  } else {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "signer.signTypedData",
      message: `Invalid integer value for EIP-712 field ${field}`,
    });
  }
  const bitWidth = BigInt(bits);
  if (signed) {
    const min = -(1n << (bitWidth - 1n));
    const max = (1n << (bitWidth - 1n)) - 1n;
    if (n < min || n > max) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "signer.signTypedData",
        message: `int${bits} out of range for EIP-712 field ${field}`,
      });
    }
    if (n < 0n) n = (1n << 256n) + n;
  } else {
    const max = (1n << bitWidth) - 1n;
    if (n < 0n || n > max) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "signer.signTypedData",
        message: `uint${bits} out of range for EIP-712 field ${field}`,
      });
    }
  }
  const out = new Uint8Array(32);
  let cur = n;
  for (let i = 31; i >= 0; i -= 1) {
    out[i] = Number(cur & 0xffn);
    cur >>= 8n;
  }
  return out;
}

function eip712EncodeType(
  primaryType: string,
  types: Record<string, readonly EvmTypedDataField[]>,
): string {
  const deps = new Set<string>();
  const visit = (name: string) => {
    const fields = types[name];
    if (!fields) return;
    for (const f of fields) {
      const baseType = f.type.replace(/\[.*\]$/, "");
      if (baseType !== primaryType && types[baseType] && !deps.has(baseType)) {
        deps.add(baseType);
        visit(baseType);
      }
    }
  };
  visit(primaryType);
  const ordered = [primaryType, ...Array.from(deps).sort()];
  return ordered
    .map((name) => {
      const fields = types[name] ?? [];
      return `${name}(${fields.map((f) => `${f.type} ${f.name}`).join(",")})`;
    })
    .join("");
}

function eip712TypeHash(
  primaryType: string,
  types: Record<string, readonly EvmTypedDataField[]>,
): Uint8Array {
  return keccak256Bytes(new TextEncoder().encode(eip712EncodeType(primaryType, types)));
}

const MAX_EIP712_RECURSION_DEPTH = 32;

function eip712EncodeValue(
  type: string,
  value: unknown,
  types: Record<string, readonly EvmTypedDataField[]>,
  field: string,
  depth = 0,
): Uint8Array {
  if (depth > MAX_EIP712_RECURSION_DEPTH) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "signer.signTypedData",
      message: `EIP-712 typed data exceeded maximum nesting depth (${MAX_EIP712_RECURSION_DEPTH}) at field ${field}`,
    });
  }
  if (types[type]) {
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "signer.signTypedData",
        message: `Expected struct object for EIP-712 field ${field} (${type})`,
      });
    }
    return eip712HashStruct(type, value as Record<string, unknown>, types, depth + 1);
  }
  if (type === "string") {
    return keccak256Bytes(new TextEncoder().encode(String(value ?? "")));
  }
  if (type === "bytes") {
    const raw =
      value instanceof Uint8Array
        ? value
        : hexToBytes(String(value ?? "0x"), field);
    return keccak256Bytes(raw);
  }
  if (type === "bool") {
    if (typeof value !== "boolean") {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "signer.signTypedData",
        message: `Expected boolean for EIP-712 field ${field}, got ${typeof value}`,
      });
    }
    const out = new Uint8Array(32);
    out[31] = value ? 1 : 0;
    return out;
  }
  if (type === "address") {
    const addr = String(value ?? "");
    if (!/^0x[0-9a-fA-F]{40}$/.test(addr)) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "signer.signTypedData",
        message: `Invalid EVM address for EIP-712 field ${field}: ${addr}`,
      });
    }
    const out = new Uint8Array(32);
    out.set(Buffer.from(addr.slice(2), "hex"), 12);
    return out;
  }
  const fixedBytes = /^bytes(\d+)$/.exec(type);
  if (fixedBytes) {
    const width = Number(fixedBytes[1]);
    if (width < 1 || width > 32) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "signer.signTypedData",
        message: `Unsupported EIP-712 fixed bytes type ${type}`,
      });
    }
    const raw =
      value instanceof Uint8Array
        ? value
        : hexToBytes(String(value ?? "0x"), field);
    if (raw.length !== width) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "signer.signTypedData",
        message: `Expected ${width} bytes for EIP-712 field ${field} (${type}), got ${raw.length}`,
      });
    }
    const out = new Uint8Array(32);
    out.set(raw, 0);
    return out;
  }
  const intMatch = /^(u)?int(\d*)$/.exec(type);
  if (intMatch) {
    const signed = !intMatch[1];
    const bits = intMatch[2] ? Number(intMatch[2]) : 256;
    if (!Number.isInteger(bits) || bits < 8 || bits > 256 || bits % 8 !== 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "signer.signTypedData",
        message: `Unsupported EIP-712 integer bit width in type "${type}" for field ${field} (expected 8..=256 multiple of 8)`,
      });
    }
    return encodeUint256BE(value, signed, bits, field);
  }
  if (type.endsWith("]")) {
    const bracketIdx = type.lastIndexOf("[");
    const baseType = type.slice(0, bracketIdx);
    const lengthSpec = type.slice(bracketIdx + 1, -1);
    if (!Array.isArray(value)) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "signer.signTypedData",
        message: `Expected array for EIP-712 field ${field} (${type})`,
      });
    }
    if (lengthSpec !== "") {
      if (!/^[1-9]\d*$/.test(lengthSpec)) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "signer.signTypedData",
          message: `Invalid EIP-712 fixed array length in type "${type}" for field ${field}`,
        });
      }
      const expectedLen = Number(lengthSpec);
      if (!Number.isSafeInteger(expectedLen) || value.length !== expectedLen) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "signer.signTypedData",
          message: `Expected fixed array of length ${expectedLen} for EIP-712 field ${field} (${type}), got ${value.length}`,
        });
      }
    }
    const encodedItems = value.map((item, idx) =>
      eip712EncodeValue(baseType, item, types, `${field}[${idx}]`, depth + 1),
    );
    return keccak256Bytes(Buffer.concat(encodedItems));
  }
  throw new SwarmClientError({
    code: "INVALID_ARGUMENT",
    operation: "signer.signTypedData",
    message: `Unsupported EIP-712 type "${type}" for field ${field}`,
  });
}

function eip712HashStruct(
  primaryType: string,
  data: Record<string, unknown>,
  types: Record<string, readonly EvmTypedDataField[]>,
  depth = 0,
): Uint8Array {
  if (depth > MAX_EIP712_RECURSION_DEPTH) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "signer.signTypedData",
      message: `EIP-712 typed data exceeded maximum nesting depth (${MAX_EIP712_RECURSION_DEPTH}) at struct ${primaryType}`,
    });
  }
  const fields = types[primaryType];
  if (!fields) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "signer.signTypedData",
      message: `Missing EIP-712 type definition for "${primaryType}"`,
    });
  }
  const chunks: Uint8Array[] = [eip712TypeHash(primaryType, types)];
  for (const f of fields) {
    chunks.push(
      eip712EncodeValue(f.type, data[f.name], types, `${primaryType}.${f.name}`, depth),
    );
  }
  return keccak256Bytes(Buffer.concat(chunks));
}

/**
 * Pure-TS EIP-712 typed-data digest (`keccak256("\x19\x01" || domainSeparator || hashStruct(message))`).
 */
export function hashEip712TypedData(typedData: EvmTypedData): Uint8Array {
  const domainFields: EvmTypedDataField[] = [];
  const d = typedData.domain;
  if (d.name !== undefined) domainFields.push({ name: "name", type: "string" });
  if (d.version !== undefined) domainFields.push({ name: "version", type: "string" });
  if (d.chainId !== undefined) domainFields.push({ name: "chainId", type: "uint256" });
  if (d.verifyingContract !== undefined) {
    domainFields.push({ name: "verifyingContract", type: "address" });
  }
  if (d.salt !== undefined) domainFields.push({ name: "salt", type: "bytes32" });

  const allTypes: Record<string, readonly EvmTypedDataField[]> = {
    EIP712Domain: typedData.types.EIP712Domain ?? domainFields,
    ...typedData.types,
  };
  const domainSep = eip712HashStruct(
    "EIP712Domain",
    d as Record<string, unknown>,
    allTypes,
  );
  const messageHash = eip712HashStruct(
    typedData.primaryType,
    typedData.message,
    allTypes,
  );
  const payload = new Uint8Array(2 + 32 + 32);
  payload[0] = 0x19;
  payload[1] = 0x01;
  payload.set(domainSep, 2);
  payload.set(messageHash, 34);
  return keccak256Bytes(payload);
}

export interface EvmPrivateKeyOptions {
  chainId?: number | string;
  rpcUrl?: string;
}

export interface EvmWalletClientLike {
  account?: { address: `0x${string}` } | `0x${string}`;
  chain?: { id: number };
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  signMessage: (args: any) => Promise<`0x${string}`>;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  signTypedData?: (args: any) => Promise<`0x${string}`>;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  sendTransaction?: (args: any) => Promise<`0x${string}`>;
}

function normalizeSignerEvmChain(chain: string | number | bigint): string {
  if (typeof chain === "bigint") {
    if (chain <= 0n || chain > BigInt(Number.MAX_SAFE_INTEGER)) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "signer.evm",
        message: `Invalid EVM chainId: ${chain.toString()}`,
      });
    }
    return `eip155:${chain.toString()}`;
  }
  if (typeof chain === "number") {
    if (!Number.isSafeInteger(chain) || chain <= 0) {
      throw new SwarmClientError({
        code: "INVALID_ARGUMENT",
        operation: "signer.evm",
        message: `Invalid EVM chainId: ${String(chain)}`,
      });
    }
    return `eip155:${chain}`;
  }
  const trimmed = chain.trim().toLowerCase();
  if (/^\d+$/.test(trimmed)) return `eip155:${trimmed}`;
  if (trimmed === "base-sepolia") return "eip155:84532";
  if (trimmed === "base") return "eip155:8453";
  if (trimmed === "ethereum") return "eip155:1";
  if (trimmed === "ethereum-sepolia" || trimmed === "sepolia") return "eip155:11155111";
  return trimmed;
}

function assertTypedDataChainMatchesSigner(
  signerChainId: string | number | undefined,
  domainChainId: number | bigint | undefined,
): void {
  if (signerChainId === undefined || domainChainId === undefined) return;
  const signerCanonical = normalizeSignerEvmChain(signerChainId);
  const domainCanonical = normalizeSignerEvmChain(domainChainId);
  if (signerCanonical !== domainCanonical) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "signer.signTypedData",
      message: `EVM signer chain ${signerCanonical} differs from EIP-712 domain.chainId ${domainCanonical}`,
    });
  }
}

function parseCaip2NumericChainId(caip2: string): number {
  const match = /^eip155:(\d+)$/.exec(caip2);
  const parsed = match ? Number(match[1]) : Number.NaN;
  if (!Number.isSafeInteger(parsed) || parsed <= 0) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "signer.sendTransaction",
      message: `Unsupported EVM CAIP-2 chain identifier: ${caip2}`,
    });
  }
  return parsed;
}

/**
 * Single canonical chain validator shared by `fromEvmPrivateKey` and `fromEvmWalletClient`
 * (`ISA-SDK-3`). Validates BOTH `call.chain` and `call.chainId` when both are provided,
 * rejects any conflict or signer mismatch with `TRANSACTION_MISMATCH`, and derives the
 * numeric chainId strictly from the single validated CAIP-2 identifier.
 */
function resolveAndValidateEvmCallChain(
  signerChainId: string | number | undefined,
  call: Pick<EvmCallRequest, "chain" | "chainId">,
  signerLabel: string,
): { caip2: string; numericChainId: number } {
  const signerChain =
    signerChainId !== undefined ? normalizeSignerEvmChain(signerChainId) : undefined;
  const fromChain =
    call.chain !== undefined ? normalizeSignerEvmChain(call.chain) : undefined;
  const fromChainId =
    call.chainId !== undefined ? normalizeSignerEvmChain(call.chainId) : undefined;

  if (fromChain !== undefined && fromChainId !== undefined && fromChain !== fromChainId) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "signer.sendTransaction",
      message: `Conflicting EVM call chain (${fromChain}) and chainId (${fromChainId})`,
    });
  }

  const requestedChain = fromChain ?? fromChainId;
  if (signerChain && requestedChain && signerChain !== requestedChain) {
    throw new SwarmClientError({
      code: "TRANSACTION_MISMATCH",
      operation: "signer.sendTransaction",
      message: `${signerLabel} chain ${signerChain} differs from call chain ${requestedChain}`,
    });
  }

  const resolvedCaip2 = requestedChain ?? signerChain;
  if (!resolvedCaip2) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "signer.sendTransaction",
      message: `An explicit EVM chain (on ${signerLabel} or call.chain/call.chainId) is required to send transactions`,
    });
  }
  const numericChainId = parseCaip2NumericChainId(resolvedCaip2);
  return { caip2: resolvedCaip2, numericChainId };
}

/**
 * Create a browser-clean `EvmSwarmSigner` from a `0x`-prefixed 32-byte hex private key.
 * Derives the EIP-55 address, EIP-191 `personal_sign`, and EIP-712 `signTypedData`
 * signatures via `@noble/curves/secp256k1` without requiring optional peer `viem` or
 * `@solana/web3.js` at load time, and uses `viem` dynamically if `sendTransaction` is called.
 */
export function fromEvmPrivateKey(
  privateKeyHex: `0x${string}`,
  opts: EvmPrivateKeyOptions = {},
): EvmSwarmSigner {
  if (typeof privateKeyHex !== "string" || !/^0x[0-9a-fA-F]{64}$/.test(privateKeyHex)) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "signer.fromEvmPrivateKey",
      message: "Expected a 0x-prefixed 32-byte hex EVM private key",
    });
  }
  if (opts.chainId !== undefined) {
    normalizeSignerEvmChain(opts.chainId);
  }
  const secretBytes = Uint8Array.from(Buffer.from(privateKeyHex.slice(2), "hex"));
  const normalizedKey = `0x${privateKeyHex.slice(2).toLowerCase()}` as `0x${string}`;

  let rawAddressHex: string;
  try {
    const uncompressed = secp256k1.getPublicKey(secretBytes, false);
    const pubHash = keccak256Bytes(uncompressed.subarray(1));
    rawAddressHex = Buffer.from(pubHash.subarray(12)).toString("hex");
  } catch {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "signer.fromEvmPrivateKey",
      message: "Invalid secp256k1 private key",
    });
  }

  const address = toEip55Address(rawAddressHex);

  return redactSigner<EvmSwarmSigner>({
    chain: "evm",
    address,
    ...(opts.chainId !== undefined ? { chainId: opts.chainId } : {}),
    async signMessage(message: string | Uint8Array): Promise<`0x${string}`> {
      const msgBytes =
        typeof message === "string" ? new TextEncoder().encode(message) : message;
      const prefix = new TextEncoder().encode(`\x19Ethereum Signed Message:\n${msgBytes.length}`);
      const payload = new Uint8Array(prefix.length + msgBytes.length);
      payload.set(prefix, 0);
      payload.set(msgBytes, prefix.length);
      const digest = keccak256Bytes(payload);
      return signDigestHex(digest, secretBytes);
    },
    async signTypedData(typedData: EvmTypedData): Promise<`0x${string}`> {
      assertTypedDataChainMatchesSigner(opts.chainId, typedData.domain.chainId);
      const digest = hashEip712TypedData(typedData);
      return signDigestHex(digest, secretBytes);
    },
    async sendTransaction(call: EvmCallRequest): Promise<`0x${string}`> {
      if (!opts.rpcUrl) {
        throw new SwarmClientError({
          code: "INVALID_ARGUMENT",
          operation: "signer.sendTransaction",
          message: "rpcUrl is required in fromEvmPrivateKey options to broadcast EVM transactions",
        });
      }
      const { numericChainId: chainId } = resolveAndValidateEvmCallChain(
        opts.chainId,
        call,
        "EVM signer",
      );
      const [{ createPublicClient, createWalletClient, http }, { privateKeyToAccount }] =
        await Promise.all([import("viem"), import("viem/accounts")]);
      const publicClient = createPublicClient({
        transport: http(opts.rpcUrl),
      });
      let rpcChainId: number;
      try {
        rpcChainId = await publicClient.getChainId();
      } catch (cause) {
        const detail = sanitizeRpcErrorDetail(cause);
        throw new SwarmClientError({
          code: "NETWORK_ERROR",
          operation: "signer.sendTransaction",
          message: `Failed to verify EVM chainId from RPC endpoint ${redactRpcUrlForError(opts.rpcUrl)}${detail ? `: ${detail}` : ""}`,
          retryable: true,
        });
      }
      if (rpcChainId !== chainId) {
        throw new SwarmClientError({
          code: "TRANSACTION_MISMATCH",
          operation: "signer.sendTransaction",
          message: `EVM RPC endpoint ${redactRpcUrlForError(opts.rpcUrl)} reported chainId ${rpcChainId} (eip155:${rpcChainId}), expected ${chainId} (eip155:${chainId})`,
        });
      }
      const account = privateKeyToAccount(normalizedKey);
      const client = createWalletClient({
        account,
        transport: http(opts.rpcUrl),
      });
      return client.sendTransaction({
        account,
        chain: {
          id: chainId,
          name: `eip155:${chainId}`,
          nativeCurrency: { name: "Ether", symbol: "ETH", decimals: 18 },
          rpcUrls: { default: { http: [opts.rpcUrl] } },
        },
        to: call.to,
        data: call.data,
        value: call.value ?? 0n,
        ...(call.maxFeePerGas !== undefined ? { maxFeePerGas: call.maxFeePerGas } : {}),
      });
    },
  });
}

/**
 * Adapt a `viem` / `wagmi` `WalletClient` into a browser-clean `EvmSwarmSigner`.
 */
export function fromEvmWalletClient(walletClient: EvmWalletClientLike): EvmSwarmSigner {
  const rawAccount = walletClient?.account;
  const rawAddress =
    typeof rawAccount === "string"
      ? rawAccount
      : rawAccount && typeof rawAccount === "object"
      ? rawAccount.address
      : undefined;
  if (!rawAddress || !/^0x[0-9a-fA-F]{40}$/.test(rawAddress)) {
    throw new SwarmClientError({
      code: "INVALID_ARGUMENT",
      operation: "signer.fromEvmWalletClient",
      message: "WalletClient has no connected account address",
    });
  }
  const address = toEip55Address(rawAddress.slice(2));
  const chainId = walletClient.chain?.id;

  const signer: EvmSwarmSigner = {
    chain: "evm",
    address,
    ...(chainId !== undefined ? { chainId } : {}),
    async signMessage(message: string | Uint8Array): Promise<`0x${string}`> {
      return walletClient.signMessage({
        account: rawAccount ?? address,
        message: typeof message === "string" ? message : { raw: message },
      });
    },
    ...(walletClient.signTypedData
      ? {
          async signTypedData(typedData: EvmTypedData): Promise<`0x${string}`> {
            assertTypedDataChainMatchesSigner(chainId, typedData.domain.chainId);
            return walletClient.signTypedData!({
              account: rawAccount ?? address,
              domain: typedData.domain,
              types: typedData.types,
              primaryType: typedData.primaryType,
              message: typedData.message,
            });
          },
        }
      : {}),
    ...(walletClient.sendTransaction
      ? {
          async sendTransaction(call: EvmCallRequest): Promise<`0x${string}`> {
            const { numericChainId: resolvedNumeric } = resolveAndValidateEvmCallChain(
              chainId,
              call,
              "WalletClient",
            );
            // S16-P1-04: viem's sendTransaction ignores `chainId` and only runs
            // `assertCurrentChain` against a full `chain` object. Pass `chain`
            // explicitly so mismatched browser wallets fail closed before broadcast.
            const resolvedChain =
              walletClient.chain && walletClient.chain.id === resolvedNumeric
                ? walletClient.chain
                : {
                    id: resolvedNumeric,
                    name: `eip155:${resolvedNumeric}`,
                    nativeCurrency: { name: "Ether", symbol: "ETH", decimals: 18 },
                    rpcUrls: { default: { http: [] as string[] } },
                  };
            return walletClient.sendTransaction!({
              account: rawAccount ?? address,
              chain: resolvedChain,
              to: call.to,
              data: call.data,
              value: call.value ?? 0n,
              ...(call.maxFeePerGas !== undefined ? { maxFeePerGas: call.maxFeePerGas } : {}),
            });
          },
        }
      : {}),
  };

  return redactSigner(signer);
}
