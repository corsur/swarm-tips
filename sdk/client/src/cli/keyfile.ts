import { randomBytes } from "node:crypto";
import {
  closeSync,
  constants,
  fchmodSync,
  fstatSync,
  fsyncSync,
  linkSync,
  lstatSync,
  mkdirSync,
  openSync,
  readFileSync,
  renameSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fromEvmPrivateKey } from "../signer/evm.js";
import { fromSolanaSecretKey } from "../signer/solana.js";
import type { SwarmSigner } from "../signer/types.js";

import { CliUsageError, assertNoSecretCliFlags } from "./usage.js";

export { CliUsageError, assertNoSecretCliFlags };

/**
 * Atomically write secret keypair material to `filePath` without following symlinks:
 * 1. Refuses symlinks or non-regular files at the target path (even with `force: true`).
 * 2. Creates a private temp file in the parent directory with `O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW`
 *    and mode `0o600`, enforces `fchmodSync(fd, 0o600)` on POSIX (immune to umask), flushes,
 *    zeroes the secret buffer in `finally`, and atomically links/renames into place.
 */
export function writeSecureKeypairFile(
  filePath: string,
  content: string | Uint8Array,
  opts?: { force?: boolean },
): void {
  const resolved = resolve(filePath);
  const force = opts?.force === true;

  try {
    const existing = lstatSync(resolved);
    if (existing.isSymbolicLink()) {
      throw new CliUsageError(
        `Refusing to write keypair file ${resolved}: target path is a symbolic link.`,
      );
    }
    if (!existing.isFile()) {
      throw new CliUsageError(
        `Refusing to write keypair file ${resolved}: target path is not a regular file.`,
      );
    }
    if (!force) {
      throw new CliUsageError(
        `Keypair file ${resolved} already exists. Pass --force to overwrite.`,
      );
    }
  } catch (err) {
    const code = (err as NodeJS.ErrnoException | undefined)?.code;
    if (code !== "ENOENT") {
      throw err;
    }
  }

  const parentDir = dirname(resolved);
  mkdirSync(parentDir, { recursive: true, mode: 0o700 });

  let parentStat;
  try {
    parentStat = lstatSync(parentDir);
  } catch (err) {
    throw new CliUsageError(
      `Cannot stat keypair parent directory ${parentDir}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
  if (parentStat.isSymbolicLink() || !parentStat.isDirectory()) {
    throw new CliUsageError(
      `Refusing to write keypair file ${resolved}: parent directory ${parentDir} must be a real directory (not a symbolic link).`,
    );
  }
  if (
    process.platform !== "win32" &&
    typeof process.getuid === "function" &&
    parentStat.uid !== process.getuid()
  ) {
    throw new CliUsageError(
      `Refusing to write keypair file ${resolved}: parent directory ${parentDir} is owned by uid ${parentStat.uid} (expected current user uid ${process.getuid()}).`,
    );
  }

  const tmpPath = join(
    parentDir,
    `.${basename(resolved)}.tmp-${process.pid}-${randomBytes(12).toString("hex")}`,
  );
  const openFlags =
    constants.O_WRONLY |
    constants.O_CREAT |
    constants.O_EXCL |
    (constants.O_NOFOLLOW ?? 0);

  const secretBuf =
    typeof content === "string"
      ? Buffer.from(content, "utf8")
      : Buffer.from(content);

  let fd: number | undefined;
  let tmpCreated = false;
  try {
    fd = openSync(tmpPath, openFlags, 0o600);
    tmpCreated = true;
    if (process.platform !== "win32") {
      fchmodSync(fd, 0o600);
    }
    writeFileSync(fd, secretBuf);
    try {
      fsyncSync(fd);
    } catch {
      // Best-effort fsync on filesystems that reject fsync on tmpfs/virtual dirs
    }
  } catch (err) {
    if (tmpCreated) {
      try {
        unlinkSync(tmpPath);
      } catch {
        // ignore cleanup errors
      }
    }
    throw new CliUsageError(
      `Failed to securely write keypair file ${resolved}: ${err instanceof Error ? err.message : String(err)}`,
    );
  } finally {
    secretBuf.fill(0);
    if (fd !== undefined) {
      closeSync(fd);
    }
  }

  try {
    if (!force && process.platform !== "win32") {
      // Atomic fail-if-exists placement on POSIX (zero TOCTOU window).
      linkSync(tmpPath, resolved);
      try {
        unlinkSync(tmpPath);
      } catch {
        // ignore cleanup error after successful link
      }
    } else {
      renameSync(tmpPath, resolved);
    }
  } catch (err) {
    try {
      unlinkSync(tmpPath);
    } catch {
      // ignore cleanup errors
    }
    const code = (err as NodeJS.ErrnoException | undefined)?.code;
    if (code === "EEXIST") {
      throw new CliUsageError(
        `Keypair file ${resolved} already exists. Pass --force to overwrite.`,
      );
    }
    throw new CliUsageError(
      `Failed to atomically install keypair file ${resolved}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
}

/**
 * Open keyfile once without following symlinks (`O_RDONLY | O_NOFOLLOW`), verify via
 * `fstatSync(fd)` that it is a regular file owned by the current user with owner-only
 * permissions (`0o600` / `0o400`) on POSIX, and read directly from the open fd.
 */
export function readSecureKeypairFile(filePath: string): string {
  const resolved = resolve(filePath);
  const openFlags = constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0);
  let fd: number;
  try {
    fd = openSync(resolved, openFlags);
  } catch (err) {
    const code = (err as NodeJS.ErrnoException | undefined)?.code;
    if (code === "ELOOP") {
      throw new CliUsageError(
        `Refusing keypair file ${resolved}: path is a symbolic link.`,
      );
    }
    throw new CliUsageError(
      `Cannot access keypair file ${resolved}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
  try {
    let stat;
    try {
      stat = fstatSync(fd);
    } catch (err) {
      throw new CliUsageError(
        `Cannot stat keypair file ${resolved}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
    if (!stat.isFile()) {
      throw new CliUsageError(`Keypair path ${resolved} is not a regular file.`);
    }
    if (process.platform !== "win32") {
      if (typeof process.getuid === "function" && stat.uid !== process.getuid()) {
        throw new CliUsageError(
          `Refusing keypair file ${resolved} owned by uid ${stat.uid} (expected current user uid ${process.getuid()}).`,
        );
      }
      if ((stat.mode & 0o077) !== 0) {
        const modeOctal = (stat.mode & 0o777).toString(8).padStart(3, "0");
        throw new CliUsageError(
          `Refusing keypair file ${resolved} with insecure permissions 0${modeOctal} (group/world accessible). Run: chmod 600 ${resolved}`,
        );
      }
    }
    try {
      return readFileSync(fd, "utf8").trim();
    } catch (err) {
      throw new CliUsageError(
        `Failed to read keypair file ${resolved}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  } finally {
    closeSync(fd);
  }
}

export interface LoadCliSignerOptions {
  keypairFile?: string;
  env?: Record<string, string | undefined>;
  evmChainId?: number | string;
  evmRpcUrl?: string;
}

/**
 * Load a non-custodial `SwarmSigner` from `--keypair-file` (Solana JSON/base58 or
 * `0x`-prefixed 32-byte hex EVM private key) or `SWARM_*` environment variables.
 */
export function loadSignerFromCliOrEnv(options: LoadCliSignerOptions = {}): SwarmSigner | undefined {
  const env = options.env ?? process.env;
  const resolvedEvmChainId = options.evmChainId ?? env.SWARM_EVM_CHAIN_ID?.trim();
  const resolvedEvmRpcUrl = options.evmRpcUrl ?? env.SWARM_EVM_RPC_URL?.trim();

  const keyfilePath =
    options.keypairFile ?? env.SWARM_SOLANA_KEYPAIR_PATH ?? env.SWARM_EVM_KEYPAIR_PATH;
  if (keyfilePath) {
    const raw = readSecureKeypairFile(keyfilePath);
    if (/^0x/i.test(raw)) {
      if (!/^0x[0-9a-fA-F]{64}$/.test(raw)) {
        throw new CliUsageError(
          `Invalid EVM private key in ${resolve(keyfilePath)}: Expected a 0x-prefixed 32-byte hex EVM private key`,
        );
      }
      try {
        return fromEvmPrivateKey(raw as `0x${string}`, {
          chainId: resolvedEvmChainId,
          rpcUrl: resolvedEvmRpcUrl,
        });
      } catch (err) {
        throw new CliUsageError(
          `Invalid EVM private key in ${resolve(keyfilePath)}: ${err instanceof Error ? err.message : String(err)}`,
        );
      }
    }
    try {
      return fromSolanaSecretKey(raw);
    } catch (err) {
      throw new CliUsageError(
        `Invalid Solana keypair in ${resolve(keyfilePath)}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }

  const solSecret = env.SWARM_SOLANA_SECRET_KEY?.trim();
  if (solSecret) {
    try {
      return fromSolanaSecretKey(solSecret);
    } catch (err) {
      throw new CliUsageError(
        `Invalid SWARM_SOLANA_SECRET_KEY: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }

  const evmPriv = env.SWARM_EVM_PRIVATE_KEY?.trim();
  if (evmPriv) {
    const normalized = (evmPriv.startsWith("0x") ? evmPriv : `0x${evmPriv}`) as `0x${string}`;
    try {
      return fromEvmPrivateKey(normalized, {
        chainId: resolvedEvmChainId,
        rpcUrl: resolvedEvmRpcUrl,
      });
    } catch (err) {
      throw new CliUsageError(
        `Invalid SWARM_EVM_PRIVATE_KEY: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }

  return undefined;
}
