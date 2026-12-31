/**
 * Shared E2E cluster & wallet isolation guard (`C-1`, `H-6`).
 *
 * Enforces live on-chain cluster identity (`getGenesisHash()` on Solana,
 * `eth_chainId` on EVM) BEFORE any transfer, transaction, or keypair spend,
 * eliminates silent inheritance of ambient `SOLANA_RPC_URL` / `RPC_URL` or
 * default Solana authority keyfiles in Devnet scripts, and gates off-chain
 * writes against production hosts behind `E2E_ALLOW_OFFCHAIN_WRITES=1`.
 */
import { Connection, Keypair } from "@solana/web3.js";
import { existsSync, readFileSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join, resolve } from "node:path";
import { createPublicClient, http } from "viem";

export const SOLANA_MAINNET_GENESIS_HASH =
  "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d" as const;
export const SOLANA_DEVNET_GENESIS_HASH =
  "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG" as const;
export const DEFAULT_DEVNET_SOLANA_RPC =
  "https://api.devnet.solana.com" as const;

const EVM_MAINNET_CHAIN_IDS = new Set<number>([1, 10, 56, 137, 8453, 42161]);

const PROD_HOST_RE = /(^|\.)(swarm\.tips|shillbot\.org|coordination\.game)$/i;

export function isLocalnetModeActive(
  env: NodeJS.ProcessEnv = process.env
): boolean {
  return (
    env.E2E_RPC_HOST_POLICY === "localnet-only" ||
    env.E2E_STAGING === "1" ||
    env.STAGING_PROXY_ACTIVE === "1" ||
    env.SOLANA_ALLOW_LOCALNET_GENESIS === "1"
  );
}

function expandHome(rawPath: string): string {
  const trimmed = rawPath.trim();
  if (trimmed === "~") return homedir();
  if (trimmed.startsWith("~/")) return join(homedir(), trimmed.slice(2));
  return trimmed;
}

/**
 * Strip userinfo, query string, hash, and path tokens from an RPC URL before
 * printing it in errors/logs so embedded API keys never leak (`MEDIUM-3`).
 */
export function redactRpcUrlForError(rawUrl: string): string {
  const trimmed = rawUrl.trim();
  if (!trimmed) return "<empty-rpc-url>";
  try {
    const parsed = new URL(trimmed);
    return `${parsed.protocol}//${parsed.host}`;
  } catch {
    return "<invalid-rpc-url>";
  }
}

function isMainnetEnvToken(raw: string | undefined): boolean {
  const normalized = raw?.trim().toLowerCase() ?? "";
  return normalized === "mainnet" || normalized === "mainnet-beta";
}

function isDefaultSolanaCliAuthorityPath(filePath: string): boolean {
  const expanded = resolve(expandHome(filePath));
  const defaultDir = resolve(join(homedir(), ".config", "solana"));
  const defaultIdPath = join(defaultDir, "id.json");
  const candidates = [expanded];
  try {
    if (existsSync(expanded)) {
      candidates.push(realpathSync(expanded));
    }
  } catch {
    // Best-effort symlink resolution; fall back to lexical path.
  }
  const canonicalDefaultPaths = new Set<string>([defaultIdPath]);
  try {
    if (existsSync(defaultIdPath)) {
      canonicalDefaultPaths.add(realpathSync(defaultIdPath));
    }
  } catch {
    // Ignore if default keypair does not exist.
  }
  return candidates.some(
    (candidate) =>
      canonicalDefaultPaths.has(candidate) ||
      (basename(candidate) === "id.json" &&
        (candidate === defaultIdPath ||
          candidate.includes(join(".config", "solana", "id.json"))))
  );
}

/**
 * Resolve the Devnet Solana RPC URL strictly from Devnet/E2E variables
 * (`E2E_SOLANA_RPC_URL ?? DEVNET_RPC ?? "https://api.devnet.solana.com"`).
 * NEVER silently inherits ambient `SOLANA_RPC_URL` or `RPC_URL`, and aborts
 * if `E2E_NETWORK` or `E2E_TARGET` targets `mainnet` or `mainnet-beta`.
 */
export function resolveDevnetSolanaRpc(
  env: NodeJS.ProcessEnv = process.env
): string {
  if (isMainnetEnvToken(env.E2E_NETWORK) || isMainnetEnvToken(env.E2E_TARGET)) {
    throw new Error(
      `Refusing to run Devnet E2E script while E2E_NETWORK=${
        env.E2E_NETWORK ?? ""
      } / E2E_TARGET=${env.E2E_TARGET ?? ""} targets mainnet`
    );
  }
  const explicit =
    env.E2E_SOLANA_RPC_URL?.trim() || env.DEVNET_RPC?.trim() || "";
  return explicit || DEFAULT_DEVNET_SOLANA_RPC;
}

/**
 * Resolve a Testnet EVM RPC URL preferring explicit E2E / testnet env vars
 * (`E2E_EVM_RPC_URL`, `TESTNET_RPC_URL`) ahead of ambient `RPC_URL` (`MEDIUM-4`).
 */
export function resolveTestnetEvmRpc(
  fallbackRpc: string,
  env: NodeJS.ProcessEnv = process.env
): string {
  if (isMainnetEnvToken(env.E2E_NETWORK) || isMainnetEnvToken(env.E2E_TARGET)) {
    throw new Error(
      `Refusing to run Testnet EVM script while E2E_NETWORK=${
        env.E2E_NETWORK ?? ""
      } / E2E_TARGET=${env.E2E_TARGET ?? ""} targets mainnet`
    );
  }
  return (
    env.E2E_EVM_RPC_URL?.trim() ||
    env.TESTNET_RPC_URL?.trim() ||
    env.RPC_URL?.trim() ||
    fallbackRpc
  );
}

/**
 * Load an externally allocated E2E Solana wallet keypair.
 * Lookup order:
 *   1. Caller-specified `envVar` (or list of env var names)
 *   2. `E2E_WALLET_A`
 *   3. `DEVNET_CLIENT_KEYPAIR_PATH`
 *   4. `fallbackPath` (default `~/.config/solana/devnet-client.json`)
 *
 * Refuses the operator's default Solana CLI authority keyfile unless
 * explicitly opted in via `E2E_ALLOW_DEFAULT_ID_JSON=1`.
 */
export function loadE2eWallet(
  envVar?: string | readonly string[],
  fallbackPath: string = join(
    homedir(),
    ".config",
    "solana",
    "devnet-client.json"
  ),
  env: NodeJS.ProcessEnv = process.env
): { keypair: Keypair; path: string } {
  const candidates: string[] = [];
  if (typeof envVar === "string" && envVar.trim()) {
    candidates.push(envVar.trim());
  } else if (Array.isArray(envVar)) {
    for (const v of envVar) {
      if (typeof v === "string" && v.trim()) candidates.push(v.trim());
    }
  }
  candidates.push("E2E_WALLET_A", "DEVNET_CLIENT_KEYPAIR_PATH");

  let selectedPath = "";
  for (const name of candidates) {
    const val = env[name]?.trim();
    if (val) {
      selectedPath = val;
      break;
    }
  }
  if (!selectedPath) {
    selectedPath = fallbackPath;
  }

  const resolvedPath = resolve(expandHome(selectedPath));
  if (
    isDefaultSolanaCliAuthorityPath(resolvedPath) &&
    env.E2E_ALLOW_DEFAULT_ID_JSON !== "1"
  ) {
    throw new Error(
      `Refusing to load default Solana CLI authority keyfile (${resolvedPath}) in E2E script. ` +
        `Export E2E_WALLET_A or DEVNET_CLIENT_KEYPAIR_PATH pointing to a dedicated Devnet/E2E keypair ` +
        `(e.g. ~/.config/solana/devnet-client.json).`
    );
  }

  const raw = JSON.parse(readFileSync(resolvedPath, "utf8")) as number[];
  return {
    keypair: Keypair.fromSecretKey(Uint8Array.from(raw)),
    path: resolvedPath,
  };
}

/**
 * Check whether a URL targets a production Swarm Tips / Shillbot / Coordination Game host
 * (as opposed to localhost/127.0.0.1 or a staging host).
 */
export function isProdServiceUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl.trim());
    const host = parsed.hostname.toLowerCase();
    if (
      host === "localhost" ||
      host === "127.0.0.1" ||
      host === "::1" ||
      host.includes("staging") ||
      host.includes("localnet")
    ) {
      return false;
    }
    return PROD_HOST_RE.test(host);
  } catch {
    return false;
  }
}

/**
 * Fail closed when an E2E script would perform off-chain writes against a
 * production service host unless `E2E_ALLOW_OFFCHAIN_WRITES=1` is explicitly set.
 */
export function requireOffchainWritesAllowed(
  context: string,
  targetUrls?: readonly string[],
  env: NodeJS.ProcessEnv = process.env
): void {
  const targetsProd =
    !targetUrls || targetUrls.length === 0
      ? true
      : targetUrls.some((u) => isProdServiceUrl(u));
  if (!targetsProd) return;
  if (env.E2E_ALLOW_OFFCHAIN_WRITES === "1") return;
  const shown = targetUrls?.length ? ` (${targetUrls.join(", ")})` : "";
  throw new Error(
    `Refusing off-chain writes to production in ${context}${shown}. ` +
      `Point URL env vars to staging/localhost or set E2E_ALLOW_OFFCHAIN_WRITES=1 explicitly.`
  );
}

export interface ClusterAndWalletGuardOptions {
  rpcUrl?: string;
  connection?: Connection;
  expectedNetwork: "mainnet" | "devnet";
  allowLocalnet?: boolean;
  keypairPath?: string;
  evmRpcUrl?: string;
  expectedEvmChainId?: number;
  env?: NodeJS.ProcessEnv;
}

export interface ClusterAndWalletGuardResult {
  solanaGenesisHash?: string;
  evmChainId?: number;
}

/**
 * Pre-flight cluster identity + wallet path guard (`C-1`, `H-6`).
 * Call BEFORE any balance transfer, funding tx, or on-chain mutation.
 */
/**
 * Extract a concise, credential-free error detail from an RPC transport error
 * (e.g. viem `HttpRequestError` whose `.message` contains `URL: https://...`)
 * so path/query API keys never leak into terminal or CI logs (`LOW-A`).
 */
export function sanitizeRpcErrorDetail(cause: unknown): string {
  const shortMsg =
    typeof (cause as { shortMessage?: unknown } | null)?.shortMessage ===
    "string"
      ? (cause as { shortMessage: string }).shortMessage.trim()
      : "";
  const raw =
    shortMsg || (cause instanceof Error ? cause.message : String(cause));
  const firstLine = (raw.split(/\r?\n/)[0] ?? raw).trim();
  return firstLine
    .replace(/\b(?:https?|wss?):\/\/[^\s"'<>)]+/gi, (match) =>
      redactRpcUrlForError(match)
    )
    .replace(
      /([?&](?:api[-_]?key|token|key|secret|auth)=)[^&\s"'<>)]+/gi,
      "$1<redacted>"
    )
    .trim();
}

export async function assertClusterAndWalletGuard(
  opts: ClusterAndWalletGuardOptions
): Promise<ClusterAndWalletGuardResult> {
  const env = opts.env ?? process.env;
  const result: ClusterAndWalletGuardResult = {};

  if (opts.expectedNetwork === "devnet") {
    if (
      isMainnetEnvToken(env.E2E_NETWORK) ||
      isMainnetEnvToken(env.E2E_TARGET)
    ) {
      throw new Error(
        `Refusing Devnet E2E guard while E2E_NETWORK=${
          env.E2E_NETWORK ?? ""
        } / E2E_TARGET=${env.E2E_TARGET ?? ""} targets mainnet`
      );
    }
    if (
      opts.keypairPath &&
      isDefaultSolanaCliAuthorityPath(opts.keypairPath) &&
      env.E2E_ALLOW_DEFAULT_ID_JSON !== "1"
    ) {
      throw new Error(
        `Refusing default Solana CLI authority keyfile (${opts.keypairPath}) on Devnet E2E script`
      );
    }
  }

  if (opts.connection || opts.rpcUrl) {
    const conn =
      opts.connection ?? new Connection(opts.rpcUrl!.trim(), "confirmed");
    const safeSolanaRpc = redactRpcUrlForError(opts.rpcUrl ?? conn.rpcEndpoint);
    let genesis: string;
    try {
      genesis = (await conn.getGenesisHash()).trim();
    } catch (cause) {
      const detail = sanitizeRpcErrorDetail(cause);
      throw new Error(
        `Failed to query Solana getGenesisHash from RPC (${safeSolanaRpc})${
          detail ? `: ${detail}` : ""
        }`
      );
    }
    if (!genesis) {
      throw new Error(
        `Solana RPC (${safeSolanaRpc}) returned empty genesis hash`
      );
    }
    if (opts.expectedNetwork === "mainnet") {
      if (genesis !== SOLANA_MAINNET_GENESIS_HASH) {
        throw new Error(
          `Expected Solana Mainnet genesis (${SOLANA_MAINNET_GENESIS_HASH}), got ${genesis} from ${safeSolanaRpc}`
        );
      }
    } else {
      if (genesis === SOLANA_MAINNET_GENESIS_HASH) {
        throw new Error(
          `REFUSED: Solana RPC (${safeSolanaRpc}) returned MAINNET genesis (${SOLANA_MAINNET_GENESIS_HASH}) on a Devnet/E2E script!`
        );
      }
      const allowLocalnet =
        opts.allowLocalnet !== undefined
          ? opts.allowLocalnet
          : isLocalnetModeActive(env);
      if (genesis !== SOLANA_DEVNET_GENESIS_HASH && !allowLocalnet) {
        throw new Error(
          `Expected Solana Devnet genesis (${SOLANA_DEVNET_GENESIS_HASH}), got ${genesis} from ${safeSolanaRpc} ` +
            `(set SOLANA_ALLOW_LOCALNET_GENESIS=1 or E2E_RPC_HOST_POLICY=localnet-only for localnet)`
        );
      }
    }
    result.solanaGenesisHash = genesis;
  }

  if (opts.evmRpcUrl) {
    const safeEvmRpc = redactRpcUrlForError(opts.evmRpcUrl);
    const pub = createPublicClient({
      transport: http(opts.evmRpcUrl.trim()),
    });
    let actualChainId: number;
    try {
      actualChainId = await pub.getChainId();
    } catch (cause) {
      const detail = sanitizeRpcErrorDetail(cause);
      throw new Error(
        `Failed to query eth_chainId from EVM RPC (${safeEvmRpc})${
          detail ? `: ${detail}` : ""
        }`
      );
    }
    if (
      opts.expectedNetwork === "devnet" &&
      EVM_MAINNET_CHAIN_IDS.has(actualChainId)
    ) {
      throw new Error(
        `REFUSED: EVM RPC (${safeEvmRpc}) returned Mainnet chainId ${actualChainId} on a testnet/devnet script!`
      );
    }
    if (
      opts.expectedEvmChainId !== undefined &&
      actualChainId !== opts.expectedEvmChainId
    ) {
      throw new Error(
        `EVM RPC (${safeEvmRpc}) returned chainId ${actualChainId}, expected ${opts.expectedEvmChainId}`
      );
    }
    result.evmChainId = actualChainId;
  }

  return result;
}
