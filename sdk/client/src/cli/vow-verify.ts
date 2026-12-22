#!/usr/bin/env node
/**
 * `vow-verify <file-or-url> [--network mainnet|devnet] [--rpc <url>] [--statement <file>] [--artifact <file>] [--json]`
 *
 * Standalone CLI entrypoint for VOW v1 & v2 verification. Reads a VOW
 * attestation from a file path, HTTPS URL, or stdin (`-`), runs the full
 * verifier (live-PDA or finalized tx-anchored + offline AttestationCert)
 * against `--rpc`, `SOLANA_RPC_URL` / `SWARM_RPC_URL`, or the default cluster
 * RPC, and prints either human-readable output (TTY) or structured JSON
 * (`--json` or non-TTY pipe).
 *
 * Exits with code 0 on `valid: true`, code 1 on `valid: false`, code
 * 2 on usage error / unreadable file.
 */
import { readFileSync, realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { formatVowVerdictHuman, verifyVow } from "../vow/verify.js";

const DEFAULT_RPC: Record<"mainnet" | "devnet", string> = {
  mainnet: "https://api.mainnet-beta.solana.com",
  devnet: "https://api.devnet.solana.com",
};

const USAGE =
  "Usage: vow-verify <file-or-url> [--network mainnet|devnet] [--rpc <url>] [--statement <file>] [--artifact <file>] [--json]\n" +
  "       vow-verify - [--network mainnet|devnet] [--rpc <url>] [--statement <file>] [--artifact <file>] [--json]   (read from stdin)\n" +
  "\nEnvironment:\n" +
  "  SOLANA_RPC_URL   Default Solana RPC URL when --rpc is omitted (archival RPC recommended for finalized vow/v2)\n";

export interface ParsedVowVerifyArgs {
  ok: true;
  path: string;
  expectedNetwork: "mainnet" | "devnet";
  rpcUrlOverride: string | undefined;
  statementPath?: string;
  artifactPath?: string;
}

export function parseVowVerifyArgs(
  args: readonly string[],
): ParsedVowVerifyArgs | { ok: false; error: string } {
  if (args.length === 0 || args.includes("--help") || args.includes("-h")) {
    return { ok: false, error: USAGE };
  }

  let path: string | undefined;
  let rpcUrlOverride: string | undefined;
  let statementPath: string | undefined;
  let artifactPath: string | undefined;
  let expectedNetwork: "mainnet" | "devnet" = "mainnet";
  let positionalOnly = false;

  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (!positionalOnly && arg === "--") {
      positionalOnly = true;
      continue;
    }
    if (!positionalOnly && arg === "--json") {
      // Handled at output formatting time in main(); kept out of returned object for API stability.
      continue;
    }
    if (!positionalOnly && (arg === "--rpc" || arg.startsWith("--rpc="))) {
      const value = arg.startsWith("--rpc=") ? arg.slice("--rpc=".length) : args[++i];
      if (!value) {
        return { ok: false, error: "missing value for --rpc\n" };
      }
      rpcUrlOverride = value;
      continue;
    }
    if (!positionalOnly && (arg === "--statement" || arg.startsWith("--statement="))) {
      const value = arg.startsWith("--statement=")
        ? arg.slice("--statement=".length)
        : args[++i];
      if (!value) {
        return { ok: false, error: "missing value for --statement\n" };
      }
      statementPath = value;
      continue;
    }
    if (!positionalOnly && (arg === "--artifact" || arg.startsWith("--artifact="))) {
      const value = arg.startsWith("--artifact=")
        ? arg.slice("--artifact=".length)
        : args[++i];
      if (!value) {
        return { ok: false, error: "missing value for --artifact\n" };
      }
      artifactPath = value;
      continue;
    }
    if (!positionalOnly && (arg === "--network" || arg.startsWith("--network="))) {
      const candidate = arg.startsWith("--network=")
        ? arg.slice("--network=".length)
        : args[++i];
      if (candidate !== "mainnet" && candidate !== "devnet") {
        return {
          ok: false,
          error: `invalid --network "${candidate ?? ""}" (expected "mainnet" or "devnet")\n`,
        };
      }
      expectedNetwork = candidate;
      continue;
    }
    if (!positionalOnly && arg.startsWith("-") && arg !== "-") {
      return { ok: false, error: `unknown option "${arg}"\n${USAGE}` };
    }
    if (path !== undefined) {
      return { ok: false, error: `unexpected extra argument "${arg}"\n${USAGE}` };
    }
    path = arg;
  }

  if (!path) {
    return { ok: false, error: USAGE };
  }
  return {
    ok: true,
    path,
    expectedNetwork,
    rpcUrlOverride,
    ...(statementPath !== undefined ? { statementPath } : {}),
    ...(artifactPath !== undefined ? { artifactPath } : {}),
  };
}

function hasExplicitJsonFlag(args: readonly string[]): boolean {
  for (const arg of args) {
    if (arg === "--") break;
    if (arg === "--json") return true;
  }
  return false;
}

async function main(): Promise<number> {
  const argv = process.argv.slice(2);
  const parsed = parseVowVerifyArgs(argv);
  if (!parsed.ok) {
    process.stderr.write(parsed.error);
    return 2;
  }
  const { path, expectedNetwork, rpcUrlOverride, statementPath, artifactPath } = parsed;
  const jsonOutput = hasExplicitJsonFlag(argv) || !process.stdout.isTTY;

  let statementBytes: Uint8Array | undefined;
  if (statementPath !== undefined) {
    try {
      statementBytes = new Uint8Array(readFileSync(statementPath));
    } catch (e) {
      process.stderr.write(
        `failed to read --statement ${statementPath}: ${(e as Error).message}\n`,
      );
      return 2;
    }
  }

  let artifactBytes: Uint8Array | undefined;
  if (artifactPath !== undefined) {
    try {
      artifactBytes = new Uint8Array(readFileSync(artifactPath));
    } catch (e) {
      process.stderr.write(
        `failed to read --artifact ${artifactPath}: ${(e as Error).message}\n`,
      );
      return 2;
    }
  }

  const resolvedRpcUrl =
    rpcUrlOverride ??
    (process.env.SOLANA_RPC_URL?.trim() ||
      process.env.SWARM_RPC_URL?.trim() ||
      DEFAULT_RPC[expectedNetwork]);

  let payload: string | Record<string, unknown>;
  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(path)) {
    payload = path;
  } else {
    let raw: string;
    try {
      raw = path === "-" ? readStdinSync() : readFileSync(path, "utf8");
    } catch (e) {
      process.stderr.write(`failed to read ${path}: ${(e as Error).message}\n`);
      return 2;
    }

    try {
      payload = JSON.parse(raw) as Record<string, unknown>;
    } catch (e) {
      process.stderr.write(`invalid JSON in ${path}: ${(e as Error).message}\n`);
      return 2;
    }
  }

  const verdict = await verifyVow(payload, {
    network: expectedNetwork,
    rpcUrl: resolvedRpcUrl,
    statementBytes,
    artifactBytes,
    operation: "vow-verify",
  });

  if (jsonOutput) {
    process.stdout.write(JSON.stringify(verdict, null, 2) + "\n");
  } else {
    process.stdout.write(formatVowVerdictHuman(verdict));
  }
  return verdict.valid ? 0 : 1;
}

function readStdinSync(): string {
  // Sync read works on Node 16+ for piped input (small files).
  return readFileSync(0, "utf8");
}

function isDirectExecution(): boolean {
  const entry = process.argv[1];
  if (!entry) return false;
  try {
    return realpathSync(entry) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

if (isDirectExecution()) {
  main().then(
    (code) => process.exit(code),
    (err) => {
      process.stderr.write(`unexpected error: ${(err as Error).message}\n`);
      process.exit(2);
    }
  );
}
