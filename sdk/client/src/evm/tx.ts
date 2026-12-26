import { encodeFunctionData, type Abi, type Chain, type Hex } from "viem";

/** An unsigned EVM call the connected wallet signs + submits. */
export interface UnsignedEvmCall {
  to: Hex;
  data: Hex;
  /** Native value in wei; defaults to 0. */
  value?: bigint;
  /**
   * Optional EVM chain pin forwarded to `wallet.sendTransaction({ chain })` (`SDK-17`).
   * Accepts a viem `Chain` object, a CAIP-2 `"eip155:<chainId>"` string, or a positive
   * numeric chain ID (normalized to a minimal viem `Chain` object so mismatched wallets fail closed).
   */
  chain?: Chain | string | number;
}

/**
 * Any wallet able to submit a prepared transaction — structurally satisfied by a
 * wagmi / viem `WalletClient` (whose `sendTransaction` accepts a superset of
 * these fields). Loosely typed on the argument so the kit doesn't depend on
 * wagmi's full generic `SendTransactionParameters`.
 */
export interface CallSender {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  sendTransaction: (args: any) => Promise<Hex>;
}

function resolveViemChain(chain: Chain | string | number): Chain {
  if (typeof chain === "object" && chain !== null && typeof chain.id === "number") {
    if (!Number.isSafeInteger(chain.id) || chain.id <= 0) {
      throw new Error(`invalid EVM chain.id: ${String(chain.id)}`);
    }
    return chain;
  }
  let numericId: number;
  if (typeof chain === "number") {
    numericId = chain;
  } else if (typeof chain === "string") {
    const trimmed = chain.trim().toLowerCase();
    const match = /^(?:eip155:)?([1-9]\d*)$/.exec(trimmed);
    numericId = match ? Number(match[1]) : Number.NaN;
  } else {
    numericId = Number.NaN;
  }
  if (!Number.isSafeInteger(numericId) || numericId <= 0) {
    throw new Error(`invalid EVM chain specifier: ${String(chain)}`);
  }
  return {
    id: numericId,
    name: `eip155:${numericId}`,
    nativeCurrency: { name: "Ether", symbol: "ETH", decimals: 18 },
    rpcUrls: { default: { http: [] } },
  };
}

/** Submit an unsigned `{to,data,value,chain?}` call via the connected wallet. */
export function sendUnsignedCall(
  wallet: CallSender,
  call: UnsignedEvmCall
): Promise<Hex> {
  const resolvedChain = call.chain !== undefined ? resolveViemChain(call.chain) : undefined;
  return wallet.sendTransaction({
    to: call.to,
    data: call.data,
    value: call.value ?? 0n,
    ...(resolvedChain !== undefined ? { chain: resolvedChain } : {}),
  });
}

/** Encode a contract call (viem `encodeFunctionData`) and submit it. */
export function sendContractCall(
  wallet: CallSender,
  args: {
    abi: Abi;
    functionName: string;
    args: readonly unknown[];
    to: Hex;
    value?: bigint;
    chain?: Chain | string | number;
  }
): Promise<Hex> {
  const data = encodeFunctionData({
    abi: args.abi,
    functionName: args.functionName,
    args: args.args,
  });
  return sendUnsignedCall(wallet, {
    to: args.to,
    data,
    value: args.value,
    ...(args.chain !== undefined ? { chain: args.chain } : {}),
  });
}
