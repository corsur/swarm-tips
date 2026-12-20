#!/usr/bin/env node
/**
 * `vow-verify <attestation.json> [--network mainnet|devnet] [--rpc <url>]`
 *
 * MVP CLI entrypoint. Reads a VOW v1 attestation from a file path or
 * stdin, runs the full 7-step verifier against the named network's
 * default RPC (or the `--rpc` override), prints the verdict as JSON.
 *
 * Exits with code 0 on `valid: true`, code 1 on `valid: false`, code
 * 2 on usage error / unreadable file.
 */
import { readFileSync, realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createSolanaJsonRpcClient } from "../solana/primitives.js";
import { verifyV1, verifyVow } from "../vow/verify.js";
import { shillbotProtocol } from "../vow/decoders/shillbot.js";

const DEFAULT_RPC: Record<string, string> = {
  mainnet: "https://api.mainnet-beta.solana.com",
  devnet: "https://api.devnet.solana.com",
};

const USAGE =
  "Usage: vow-verify <file-or-url> [--network mainnet|devnet] [--rpc <url>] [--json]\n" +
  "       vow-verify - [--network mainnet|devnet] [--rpc <url>] [--json]   (read from stdin)\n";

export function parseVowVerifyArgs(args: readonly string[]):
  | { ok: true; path: string; expectedNetwork: "mainnet" | "devnet"; rpcUrlOverride?: string }
  | { ok: false; error: string } {
  if (args.length === 0 || args.includes("--help") || args.includes("-h")) {
    return { ok: false, error: USAGE };
  }

  let path: string | undefined;
  let rpcUrlOverride: string | undefined;
  let expectedNetwork: "mainnet" | "devnet" = "mainnet";
  let positionalOnly = false;

  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (!positionalOnly && arg === "--") {
      positionalOnly = true;
      continue;
    }
    if (!positionalOnly && arg === "--json") {
      // Output is always structured JSON; accept --json for parity with `swarm vow-verify`.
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
  return { ok: true, path, expectedNetwork, rpcUrlOverride };
}

async function main(): Promise<number> {
  const parsed = parseVowVerifyArgs(process.argv.slice(2));
  if (!parsed.ok) {
    process.stderr.write(parsed.error);
    return 2;
  }
  const { path, expectedNetwork, rpcUrlOverride } = parsed;

  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(path)) {
    const verdict = await verifyVow(path, {
      network: expectedNetwork,
      rpcUrl: rpcUrlOverride,
      operation: "vow-verify",
    });
    process.stdout.write(JSON.stringify(verdict, null, 2) + "\n");
    return verdict.valid ? 0 : 1;
  }

  let raw: string;
  try {
    raw = path === "-" ? readStdinSync() : readFileSync(path, "utf8");
  } catch (e) {
    process.stderr.write(`failed to read ${path}: ${(e as Error).message}\n`);
    return 2;
  }

  let attestation: unknown;
  try {
    attestation = JSON.parse(raw);
  } catch (e) {
    process.stderr.write(`invalid JSON in ${path}: ${(e as Error).message}\n`);
    return 2;
  }

  const rpcUrl = rpcUrlOverride ?? DEFAULT_RPC[expectedNetwork];

  const rpc = createSolanaJsonRpcClient(rpcUrl);
  const verdict = await verifyV1(
    attestation,
    shillbotProtocol,
    rpc,
    undefined,
    expectedNetwork
  );

  process.stdout.write(JSON.stringify(verdict, null, 2) + "\n");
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
