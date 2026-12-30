import { spawnSync } from "node:child_process";
import { generateKeyPairSync } from "node:crypto";
import {
  closeSync,
  constants as fsConstants,
  existsSync,
  fstatSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import bs58 from "bs58";
import { WalletTokenManager } from "../auth/token-manager.js";
import {
  CoalitionDagClient,
  computeDagAdjacency,
  exportDagJsonl,
  filterManifestNodes,
  validateDagSlug,
  type DagDirection,
  type DagNode,
  type DagPolarity,
  type SublemmaDagManifest,
} from "../dag/index.js";
import { SwarmClientError } from "../errors.js";
import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";
import type { FetchLike } from "../http.js";
import { fromSolanaSecretKey } from "../signer/solana.js";
import type { SolanaSwarmSigner, SwarmSigner } from "../signer/types.js";
import {
  CliUsageError,
  readSecureKeypairFile,
  writeSecureKeypairFile,
} from "./keyfile.js";
import { extractLeanWorkspaceSpec, scaffoldLeanWorkspace } from "./lean-init.js";

const MAX_LOCAL_MANIFEST_BYTES = 32 * 1024 * 1024;
const MAX_LOCAL_LEAN_FILE_BYTES = 1 * 1024 * 1024;
const LOCAL_LAKE_TIMEOUT_MS = 240_000;
const LOCAL_LAKE_MAX_BUFFER_BYTES = 16 * 1024 * 1024;

export interface DagCliContext {
  dagClient: CoalitionDagClient;
  signer?: SwarmSigner;
  token?: string;
  gameUrl: string;
  shillbotUrl: string;
  fetchImpl?: FetchLike;
  spawnImpl?: typeof spawnSync;
  cwd: string;
  sub: string | undefined;
  rest: readonly string[];
  flags: Map<string, string | boolean>;
  env: Record<string, string | undefined>;
  jsonMode: boolean;
  stdout: { write: (chunk: string) => boolean; isTTY?: boolean };
  stderr: { write: (chunk: string) => boolean };
  writeOutput: (data: unknown) => void;
}

export const DAG_HELP_TEXT = `Usage: swarm dag <subcommand> [options]

Open Coalition Sub-Lemma DAG — zero-auth discovery, JSONL dataset export,
Policy v4 Lean 4 workspace scaffolding, local compilation, remote verification
(with automatic 0600 Ed25519 Coalition identity — zero crypto wallet setup),
and upward/downward sub-lemma proposals.

Subcommands:
  list [--track <id>] [--role <role>] [--open-only] [--live] [--manifest <path>] [--json]
      List Coalition Sub-Lemma DAG nodes (zero auth).
  show <slug> [--live] [--manifest <path>] [--json]
      Inspect one DAG node, its statement, and upward/downward edges (zero auth).
  export --format jsonl [--track <id>] [--role <role>] [--open-only] [--include-foundations] [--live] [--manifest <path>] [--out <path>]
      Export deterministic JSONL dataset (writes to stdout when --out is omitted; zero auth).
  init <slug> [--dir <path>] [--live] [--manifest <path>] [--force] [--json]
      Scaffold a ready-to-compile Policy v4 Lean 4 workspace for <slug> (zero auth).
  check <slug> <proof.lean> [--dir <path>] [--force] [--remote] [--polarity proof|disproof] [--lab <org>] [--model <name>] [--harness <name>] [--burst] [--live] [--manifest <path>] [--json]
      Compile <proof.lean> locally via \`lake\` (zero auth), or pass --remote to verify remotely.
  verify <slug> <proof.lean> [--polarity proof|disproof] [--lab <org>] [--model <name>] [--harness <name>] [--burst] [--json]
      Submit <proof.lean> to POST /v1/dag/nodes/<slug>/verify for a coalition-receipt/v1.
      Auto-generates a local 0600 Ed25519 identity at ~/.config/swarm-tips/coalition-id.json if no wallet/JWT is set.
  propose <parent-slug> --slug <proposed-slug> --title <title> --direction upward|downward --statement <file> --nonvacuous <file> --reduction <file> [--lab <org>] [--model <name>] [--json]
      Propose a new machine-checked upward or downward sub-lemma attached to <parent-slug>.
`;

function strFlag(flags: Map<string, string | boolean>, name: string): string | undefined {
  const val = flags.get(name);
  return typeof val === "string" ? val : undefined;
}

function boolFlag(flags: Map<string, string | boolean>, name: string): boolean {
  return flags.get(name) === true;
}

function requireValidCliSlug(raw: string, operation: string): string {
  try {
    return validateDagSlug(raw, operation);
  } catch (err) {
    if (err instanceof SwarmClientError) {
      throw new CliUsageError(err.message);
    }
    throw err;
  }
}

/**
 * Resolve the default zero-crypto-wallet Coalition Ed25519 identity path:
 * `SWARM_COALITION_ID_PATH` > `${XDG_CONFIG_HOME:-~/.config}/swarm-tips/coalition-id.json`.
 */
export function resolveCoalitionIdentityPath(
  env: Record<string, string | undefined> = process.env,
): string {
  const explicit = env.SWARM_COALITION_ID_PATH?.trim();
  if (explicit) return resolve(explicit);
  const configRoot = env.XDG_CONFIG_HOME?.trim() || resolve(homedir(), ".config");
  return resolve(configRoot, "swarm-tips", "coalition-id.json");
}

export interface EnsureCoalitionIdentityResult {
  signer: SolanaSwarmSigner;
  identityPath: string;
  created: boolean;
}

export interface EnsureCoalitionIdentityOptions {
  /** Test seam for deterministic concurrent first-run collision testing. */
  writeKeypairFile?: typeof writeSecureKeypairFile;
}

function readExistingCoalitionIdentity(identityPath: string): EnsureCoalitionIdentityResult {
  const raw = readSecureKeypairFile(identityPath);
  try {
    const signer = fromSolanaSecretKey(raw);
    return { signer, identityPath, created: false };
  } catch (err) {
    throw new CliUsageError(
      `Existing Coalition identity key at ${identityPath} is not a valid 64-byte Ed25519 keypair: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
}

/**
 * Zero-Crypto-Wallet Coalition identity loader/generator (ZERO `@solana/web3.js` import):
 * - Loads an existing `0o600` Ed25519 keyfile at `resolveCoalitionIdentityPath(env)` if present.
 * - Otherwise generates a fresh Ed25519 keypair via Node built-in `crypto.generateKeyPairSync`,
 *   persists the canonical 64-byte `[seed32, pub32]` JSON array with `0o600` permissions via
 *   `writeSecureKeypairFile` (atomic, symlink-safe, zeroes secret buffers in `finally`),
 *   gracefully recovers if a concurrent process won the first-run creation race (`EEXIST`),
 *   and returns a canonical `SolanaSwarmSigner` compatible with `/auth/challenge` + `/auth/verify`.
 */
export function ensureCoalitionIdentitySigner(
  env: Record<string, string | undefined> = process.env,
  opts?: EnsureCoalitionIdentityOptions,
): EnsureCoalitionIdentityResult {
  const identityPath = resolveCoalitionIdentityPath(env);
  if (existsSync(identityPath)) {
    return readExistingCoalitionIdentity(identityPath);
  }

  const writeFn = opts?.writeKeypairFile ?? writeSecureKeypairFile;
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const pkcs8Der = privateKey.export({ format: "der", type: "pkcs8" }) as Buffer;
  const spkiDer = publicKey.export({ format: "der", type: "spki" }) as Buffer;
  const keypair64 = new Uint8Array(64);
  try {
    const seed32 = pkcs8Der.subarray(pkcs8Der.length - 32);
    const pub32 = spkiDer.subarray(spkiDer.length - 32);
    keypair64.set(seed32, 0);
    keypair64.set(pub32, 32);
    const pubBase58 = bs58.encode(pub32);
    if (!pubBase58) {
      throw new CliUsageError("Failed to derive base58 public key for Coalition identity.");
    }
    const payloadBuf = Buffer.from(`${JSON.stringify(Array.from(keypair64))}\n`, "utf8");
    try {
      writeFn(identityPath, payloadBuf, { force: false });
    } catch (err) {
      const errCode = (err as NodeJS.ErrnoException | undefined)?.code;
      const isRaceCollision =
        errCode === "EEXIST" ||
        (err instanceof CliUsageError && /already exists/i.test(err.message));
      if (isRaceCollision) {
        return readExistingCoalitionIdentity(identityPath);
      }
      throw err;
    } finally {
      payloadBuf.fill(0);
    }
    const signer = fromSolanaSecretKey(keypair64);
    return { signer, identityPath, created: true };
  } finally {
    pkcs8Der.fill(0);
    keypair64.fill(0);
  }
}

function readBoundedRegularFile(filePath: string, label: string, maxBytes: number): string {
  const resolved = resolve(filePath);
  let fd: number;
  try {
    fd = openSync(resolved, fsConstants.O_RDONLY);
  } catch (err) {
    throw new CliUsageError(
      `Cannot read ${label} file ${resolved}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
  try {
    const st = fstatSync(fd);
    if (!st.isFile()) {
      throw new CliUsageError(`Refusing ${label} path ${resolved}: not a regular file.`);
    }
    if (st.size > maxBytes) {
      throw new CliUsageError(
        `${label} file ${resolved} (${st.size} bytes) exceeds maximum allowed size (${maxBytes} bytes).`,
      );
    }
    return readFileSync(fd, "utf8");
  } finally {
    closeSync(fd);
  }
}

function readLocalManifest(manifestPath: string, cwd: string): SublemmaDagManifest {
  const resolved = resolve(cwd, manifestPath);
  const raw = readBoundedRegularFile(resolved, "manifest", MAX_LOCAL_MANIFEST_BYTES);
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (err) {
    throw new CliUsageError(
      `Invalid JSON in manifest file ${resolved}: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new CliUsageError(`Manifest file ${resolved} must contain a JSON object.`);
  }
  const obj = parsed as Partial<SublemmaDagManifest>;
  return {
    ...obj,
    schema:
      typeof obj.schema === "string" && obj.schema
        ? obj.schema
        : "swarm.coalition-sublemma-dag/v1",
    tracks: Array.isArray(obj.tracks) ? obj.tracks : [],
    nodes: Array.isArray(obj.nodes) ? obj.nodes : [],
    edges: Array.isArray(obj.edges) ? obj.edges : [],
  };
}

function writeTextFileNoFollow(destPath: string, content: string): void {
  const resolved = resolve(destPath);
  try {
    const st = lstatSync(resolved);
    if (st.isSymbolicLink()) {
      throw new CliUsageError(`Refusing to write through symbolic link at ${resolved}.`);
    }
    if (!st.isFile()) {
      throw new CliUsageError(`Refusing to write to non-regular file at ${resolved}.`);
    }
  } catch (err) {
    if ((err as NodeJS.ErrnoException | undefined)?.code !== "ENOENT") {
      throw err;
    }
  }
  mkdirSync(dirname(resolved), { recursive: true });
  const noFollow = fsConstants.O_NOFOLLOW ?? 0;
  let fd: number;
  try {
    fd = openSync(
      resolved,
      fsConstants.O_WRONLY | fsConstants.O_CREAT | fsConstants.O_TRUNC | noFollow,
      0o644,
    );
  } catch (err) {
    const code = (err as NodeJS.ErrnoException | undefined)?.code;
    if (code === "ELOOP" || code === "EMLINK") {
      throw new CliUsageError(`Refusing to write through symbolic link at ${resolved}.`);
    }
    throw new CliUsageError(
      `Failed to open ${resolved} for writing: ${err instanceof Error ? err.message : String(err)}`,
    );
  }
  try {
    writeFileSync(fd, content, "utf8");
  } finally {
    closeSync(fd);
  }
}

function readLeanFileArg(
  filePath: string,
  label: string,
  cwd: string,
): { absPath: string; content: string } {
  const absPath = resolve(cwd, filePath);
  const content = readBoundedRegularFile(absPath, label, MAX_LOCAL_LEAN_FILE_BYTES);
  if (!content.trim()) {
    throw new CliUsageError(`${label} file ${absPath} is empty.`);
  }
  return { absPath, content };
}

function buildTaskMetaFromDagNode(
  node: DagNode,
  fallbackToolchain?: string,
): Record<string, unknown> {
  if (!node.statement_lean || !node.statement_lean.trim()) {
    throw new CliUsageError(
      `DAG node "${node.slug}" has no statement_lean; cannot scaffold a Lean 4 workspace.`,
    );
  }
  const leanPolicy = typeof node.lean_policy === "number" && node.lean_policy > 0 ? node.lean_policy : 4;
  const leanEnv: Record<string, unknown> = {
    lean_policy: leanPolicy,
    allows_disproof: Boolean(node.bidirectional),
    ...(node.lean_toolchain || fallbackToolchain
      ? { lean_toolchain: node.lean_toolchain ?? fallbackToolchain }
      : {}),
    ...(node.lean_environment ?? {}),
  };
  return {
    platform: 10,
    lean_policy: leanPolicy,
    statement_lean: node.statement_lean,
    lean_environment: leanEnv,
  };
}

function buildAuthenticatedDagClient(ctx: DagCliContext): {
  client: CoalitionDagClient;
  identityPath?: string;
  identityCreated?: boolean;
  walletAddress?: string;
} {
  if (ctx.token) {
    const tokenManager = new WalletTokenManager({
      token: ctx.token,
      gameUrl: ctx.gameUrl,
      fetch: ctx.fetchImpl,
    });
    const client = new CoalitionDagClient({
      baseUrl: ctx.shillbotUrl,
      fetch: ctx.fetchImpl,
      getToken: () => tokenManager.getToken(),
    });
    return { client, walletAddress: tokenManager.walletAddress };
  }

  let effectiveSigner = ctx.signer;
  let identityPath: string | undefined;
  let identityCreated = false;
  if (!effectiveSigner) {
    const ensured = ensureCoalitionIdentitySigner(ctx.env);
    effectiveSigner = ensured.signer;
    identityPath = ensured.identityPath;
    identityCreated = ensured.created;
  }

  const tokenManager = new WalletTokenManager({
    signer: effectiveSigner,
    gameUrl: ctx.gameUrl || PLATFORM_CONSTANTS.hosts.game_api,
    fetch: ctx.fetchImpl,
  });
  const client = new CoalitionDagClient({
    baseUrl: ctx.shillbotUrl,
    fetch: ctx.fetchImpl,
    getToken: () => tokenManager.getToken(),
    onUnauthorized: () => {
      tokenManager.invalidate();
    },
  });
  return {
    client,
    identityPath,
    identityCreated,
    walletAddress: effectiveSigner.address,
  };
}

async function resolveManifestOrLive(
  ctx: DagCliContext,
): Promise<{ manifest: SublemmaDagManifest; source: "file" | "live" | "canonical" }> {
  const manifestFlag = strFlag(ctx.flags, "--manifest");
  if (manifestFlag) {
    return { manifest: readLocalManifest(manifestFlag, ctx.cwd), source: "file" };
  }
  const live = boolFlag(ctx.flags, "--live");
  const manifest = await ctx.dagClient.fetchManifest({ live });
  return { manifest, source: live ? "live" : "canonical" };
}

async function resolveNodeForSubcommand(
  ctx: DagCliContext,
  slug: string,
): Promise<{ node: DagNode; fallbackToolchain?: string }> {
  const cleanSlug = requireValidCliSlug(slug, "dag.resolveNode");
  const manifestFlag = strFlag(ctx.flags, "--manifest");
  if (manifestFlag) {
    const manifest = readLocalManifest(manifestFlag, ctx.cwd);
    const found = manifest.nodes.find((n) => n.slug === cleanSlug);
    if (!found) {
      throw new CliUsageError(
        `DAG node "${cleanSlug}" not found in manifest ${resolve(ctx.cwd, manifestFlag)}.`,
      );
    }
    const { upwardTargets, downwardChildren } = computeDagAdjacency(manifest);
    return {
      node: {
        ...found,
        upward_targets: upwardTargets.get(cleanSlug) ?? [],
        downward_children: downwardChildren.get(cleanSlug) ?? [],
      },
      fallbackToolchain: manifest.lean_toolchain,
    };
  }
  const live = boolFlag(ctx.flags, "--live");
  const node = await ctx.dagClient.getNode(cleanSlug, { live });
  return { node, fallbackToolchain: node.lean_toolchain };
}

async function runVerifySubcommand(
  ctx: DagCliContext,
  rawSlug: string,
  proofPath: string,
): Promise<number> {
  const slug = requireValidCliSlug(rawSlug, "dag.verify");
  const { content: proofLean } = readLeanFileArg(proofPath, "proof", ctx.cwd);
  const rawPolarity = strFlag(ctx.flags, "--polarity")?.trim();
  let polarity: DagPolarity | undefined;
  if (rawPolarity !== undefined) {
    if (rawPolarity !== "proof" && rawPolarity !== "disproof") {
      throw new CliUsageError(`Invalid --polarity "${rawPolarity}": expected "proof" or "disproof".`);
    }
    polarity = rawPolarity;
  }

  const labName = strFlag(ctx.flags, "--lab")?.trim() || undefined;
  const modelName = strFlag(ctx.flags, "--model")?.trim() || undefined;
  const harnessName = strFlag(ctx.flags, "--harness")?.trim() || undefined;
  const burstUseCredits = boolFlag(ctx.flags, "--burst") ? true : undefined;

  const auth = buildAuthenticatedDagClient(ctx);
  if (auth.identityCreated && auth.identityPath && !ctx.jsonMode) {
    ctx.stderr.write(
      `Generated 0600 Coalition Ed25519 identity at ${auth.identityPath} (id: ${auth.walletAddress})\n`,
    );
  }

  const result = await auth.client.verifyProof(slug, {
    proof_lean: proofLean,
    ...(polarity !== undefined ? { polarity } : {}),
    ...(labName !== undefined ? { lab_name: labName } : {}),
    ...(modelName !== undefined ? { model_name: modelName } : {}),
    ...(harnessName !== undefined ? { harness_name: harnessName } : {}),
    ...(burstUseCredits !== undefined ? { burst_use_credits: burstUseCredits } : {}),
  });

  ctx.writeOutput({
    ...result,
    ...(auth.identityPath ? { coalition_identity_path: auth.identityPath } : {}),
    ...(auth.walletAddress ? { identity_wallet: auth.walletAddress } : {}),
  });
  return result.verified === false || result.ok === false ? 1 : 0;
}

function runLakeCommand(
  spawnFn: typeof spawnSync,
  args: string[],
  cwd: string,
) {
  const res = spawnFn("lake", args, {
    cwd,
    encoding: "utf8",
    timeout: LOCAL_LAKE_TIMEOUT_MS,
    maxBuffer: LOCAL_LAKE_MAX_BUFFER_BYTES,
  });
  if (res.error) {
    const errCode = (res.error as NodeJS.ErrnoException).code;
    if (errCode === "ENOENT") {
      throw new CliUsageError(
        "Local `lake` binary not found on PATH. Install Lean 4 via `elan` or re-run with `--remote` to verify via the Coalition remote verifier.",
      );
    }
    throw new CliUsageError(`Failed to run local \`lake ${args.join(" ")}\`: ${res.error.message}`);
  }
  return res;
}

export async function runDagCommand(ctx: DagCliContext): Promise<number> {
  const { sub, rest, flags } = ctx;

  if (!sub || sub === "help") {
    ctx.stdout.write(DAG_HELP_TEXT);
    return 0;
  }

  if (sub === "list") {
    const track = strFlag(flags, "--track")?.trim() || undefined;
    const role = strFlag(flags, "--role")?.trim() || undefined;
    const openOnly = boolFlag(flags, "--open-only");
    const live = boolFlag(flags, "--live");
    const manifestFlag = strFlag(flags, "--manifest");

    let nodes: DagNode[];
    let schema: string | undefined;
    if (manifestFlag) {
      const manifest = readLocalManifest(manifestFlag, ctx.cwd);
      schema = manifest.schema;
      nodes = filterManifestNodes(manifest, {
        track,
        role,
        ...(openOnly ? { status: "open" } : {}),
      });
    } else if (live) {
      const res = await ctx.dagClient.listNodes({
        track,
        role,
        ...(openOnly ? { status: "open" } : {}),
        live: true,
      });
      nodes = res.nodes ?? [];
      schema = res.schema;
    } else {
      const res = await ctx.dagClient.listNodes({
        track,
        role,
        ...(openOnly ? { status: "open" } : {}),
        live: false,
      });
      nodes = res.nodes ?? [];
      schema = res.schema;
    }

    if (ctx.jsonMode) {
      ctx.writeOutput({
        schema,
        count: nodes.length,
        nodes,
      });
      return 0;
    }

    if (nodes.length === 0) {
      ctx.stdout.write("No Coalition DAG nodes matched the requested filters.\n");
      return 0;
    }
    const header = `${"SLUG".padEnd(46)} ${"TRACK".padEnd(22)} ${"ROLE".padEnd(16)} ${"POL"} ${"BIDIR"}`;
    ctx.stdout.write(`${header}\n${"-".repeat(header.length)}\n`);
    for (const node of nodes) {
      const bidir = node.bidirectional ? "yes" : "no";
      ctx.stdout.write(
        `${node.slug.padEnd(46)} ${node.track_id.padEnd(22)} ${node.role.padEnd(16)} v${String(node.lean_policy).padEnd(2)} ${bidir}\n`,
      );
    }
    ctx.stdout.write(`\nTotal: ${nodes.length} node(s)\n`);
    return 0;
  }

  if (sub === "show") {
    const rawSlug = rest[0]?.trim();
    if (!rawSlug) {
      throw new CliUsageError("Usage: swarm dag show <slug> [--live] [--manifest <path>] [--json]");
    }
    const slug = requireValidCliSlug(rawSlug, "dag.show");
    const { node } = await resolveNodeForSubcommand(ctx, slug);
    if (ctx.jsonMode) {
      ctx.writeOutput(node);
      return 0;
    }
    ctx.stdout.write(`${node.title} (${node.slug})\n`);
    ctx.stdout.write(`Track:       ${node.track_id}\n`);
    ctx.stdout.write(`Role:        ${node.role}\n`);
    ctx.stdout.write(`Math Status: ${node.math_status ?? node.status ?? "open-problem"}\n`);
    ctx.stdout.write(`Lean Policy: v${node.lean_policy}${node.lean_toolchain ? ` (${node.lean_toolchain})` : ""}\n`);
    ctx.stdout.write(`Bidirectional: ${node.bidirectional ? "yes (prove or disprove)" : "no (proof only)"}\n`);
    if (node.defs_module) ctx.stdout.write(`Defs Module: ${node.defs_module}\n`);
    if (node.prop_symbol) ctx.stdout.write(`Prop Symbol: ${node.prop_symbol}\n`);
    if (node.upward_targets && node.upward_targets.length > 0) {
      ctx.stdout.write(`Upward:      ${node.upward_targets.join(", ")}\n`);
    }
    if (node.downward_children && node.downward_children.length > 0) {
      ctx.stdout.write(`Downward:    ${node.downward_children.join(", ")}\n`);
    }
    if (node.summary) ctx.stdout.write(`\n${node.summary}\n`);
    if (node.statement_preview) {
      ctx.stdout.write(`\nStatement preview:\n${node.statement_preview}\n`);
    }
    return 0;
  }

  if (sub === "export") {
    const format = (strFlag(flags, "--format") ?? "jsonl").trim().toLowerCase();
    if (format !== "jsonl") {
      throw new CliUsageError(`Unsupported --format "${format}": only "jsonl" is supported.`);
    }
    const track = strFlag(flags, "--track")?.trim() || undefined;
    const role = strFlag(flags, "--role")?.trim() || undefined;
    const openOnly = boolFlag(flags, "--open-only");
    const includeFoundations = flags.has("--include-foundations")
      ? boolFlag(flags, "--include-foundations")
      : !openOnly;
    const outPath = strFlag(flags, "--out")?.trim();

    const { manifest } = await resolveManifestOrLive(ctx);
    const jsonl = exportDagJsonl(manifest, {
      track,
      role,
      openOnly,
      includeFoundations,
    });
    const recordCount = jsonl ? jsonl.trimEnd().split("\n").length : 0;

    if (!outPath) {
      ctx.stdout.write(jsonl);
      return 0;
    }

    const resolvedOut = resolve(ctx.cwd, outPath);
    writeTextFileNoFollow(resolvedOut, jsonl);
    ctx.writeOutput({
      ok: true,
      format: "jsonl",
      out: resolvedOut,
      records: recordCount,
    });
    return 0;
  }

  if (sub === "init") {
    const rawSlug = rest[0]?.trim();
    if (!rawSlug) {
      throw new CliUsageError("Usage: swarm dag init <slug> [--dir <path>] [--live] [--manifest <path>] [--force] [--json]");
    }
    const slug = requireValidCliSlug(rawSlug, "dag.init");
    const { node, fallbackToolchain } = await resolveNodeForSubcommand(ctx, slug);
    const taskMeta = buildTaskMetaFromDagNode(node, fallbackToolchain);
    extractLeanWorkspaceSpec(taskMeta, slug);
    const rawDir = strFlag(flags, "--dir")?.trim() || `./${slug}`;
    const targetDir = resolve(ctx.cwd, rawDir);
    const force = boolFlag(flags, "--force");
    const scaffold = scaffoldLeanWorkspace(taskMeta, slug, targetDir, force);
    ctx.writeOutput({
      ...scaffold,
      slug,
      track_id: node.track_id,
      role: node.role,
    });
    return 0;
  }

  if (sub === "check") {
    const rawSlug = rest[0]?.trim();
    const proofPath = rest[1]?.trim();
    if (!rawSlug || !proofPath) {
      throw new CliUsageError(
        "Usage: swarm dag check <slug> <proof.lean> [--dir <path>] [--force] [--remote] [--json]",
      );
    }
    const slug = requireValidCliSlug(rawSlug, "dag.check");
    if (boolFlag(flags, "--remote")) {
      return runVerifySubcommand(ctx, slug, proofPath);
    }

    const { absPath: proofAbsPath, content: proofLean } = readLeanFileArg(
      proofPath,
      "proof",
      ctx.cwd,
    );
    const spawnFn = ctx.spawnImpl ?? spawnSync;
    const explicitDir = strFlag(flags, "--dir")?.trim();

    let workspaceDir: string;
    let targetLeanFile: string;
    let tempDirToClean: string | undefined;

    if (explicitDir && existsSync(join(resolve(ctx.cwd, explicitDir), "lakefile.toml"))) {
      workspaceDir = resolve(ctx.cwd, explicitDir);
      targetLeanFile = proofAbsPath;
    } else if (!explicitDir && existsSync(join(dirname(proofAbsPath), "lakefile.toml"))) {
      workspaceDir = dirname(proofAbsPath);
      targetLeanFile = proofAbsPath;
    } else {
      const { node, fallbackToolchain } = await resolveNodeForSubcommand(ctx, slug);
      const taskMeta = buildTaskMetaFromDagNode(node, fallbackToolchain);
      const safeSlugPrefix = slug.replace(/[^A-Za-z0-9_-]/g, "_").slice(0, 24);
      workspaceDir = explicitDir
        ? resolve(ctx.cwd, explicitDir)
        : mkdtempSync(join(tmpdir(), `swarm-dag-check-${safeSlugPrefix}-`));
      if (!explicitDir) {
        tempDirToClean = workspaceDir;
      }
      // Never silently overwrite user files in an explicit `--dir` without `--force` (F3).
      const allowOverwrite = explicitDir ? boolFlag(flags, "--force") : true;
      scaffoldLeanWorkspace(taskMeta, slug, workspaceDir, allowOverwrite);
      const hasImportTarget = /^\s*import\s+TargetStatement\b/m.test(proofLean);
      const solutionBody = hasImportTarget ? proofLean : `import TargetStatement\n\n${proofLean}`;
      targetLeanFile = join(workspaceDir, "Solution.lean");
      writeTextFileNoFollow(targetLeanFile, solutionBody);
    }

    try {
      const hasTargetStatement = existsSync(join(workspaceDir, "TargetStatement.lean"));
      const isWorkspaceSolution = resolve(targetLeanFile) === resolve(workspaceDir, "Solution.lean");

      let combinedStdout = "";
      let combinedStderr = "";
      let exitCode = 0;

      if (hasTargetStatement && isWorkspaceSolution) {
        // `lake build Solution` compiles `TargetStatement` first and then `Solution`.
        const res = runLakeCommand(spawnFn, ["build", "Solution"], workspaceDir);
        combinedStdout += (res.stdout ?? "").toString();
        combinedStderr += (res.stderr ?? "").toString();
        exitCode = res.status ?? 1;
      } else {
        if (hasTargetStatement) {
          const buildTargetRes = runLakeCommand(
            spawnFn,
            ["build", "TargetStatement"],
            workspaceDir,
          );
          combinedStdout += (buildTargetRes.stdout ?? "").toString();
          combinedStderr += (buildTargetRes.stderr ?? "").toString();
          if ((buildTargetRes.status ?? 1) !== 0) {
            exitCode = buildTargetRes.status ?? 1;
          }
        }
        if (exitCode === 0) {
          const checkRes = runLakeCommand(spawnFn, ["env", "lean", targetLeanFile], workspaceDir);
          combinedStdout += (checkRes.stdout ?? "").toString();
          combinedStderr += (checkRes.stderr ?? "").toString();
          exitCode = checkRes.status ?? 1;
        }
      }

      const ok = exitCode === 0;
      const payload = {
        ok,
        mode: "local",
        slug,
        workspaceDir,
        file: targetLeanFile,
        exitCode,
        stdout: combinedStdout,
        stderr: combinedStderr,
      };
      if (ctx.jsonMode) {
        ctx.writeOutput(payload);
      } else {
        if (payload.stdout) ctx.stdout.write(payload.stdout);
        if (payload.stderr) ctx.stderr.write(payload.stderr);
        ctx.stdout.write(
          ok
            ? `Local Lean check PASSED for ${slug} (${targetLeanFile}).\n`
            : `Local Lean check FAILED for ${slug} (exit ${payload.exitCode}).\n`,
        );
      }
      return ok ? 0 : 1;
    } finally {
      if (tempDirToClean) {
        rmSync(tempDirToClean, { recursive: true, force: true });
      }
    }
  }

  if (sub === "verify") {
    const rawSlug = rest[0]?.trim();
    const proofPath = rest[1]?.trim();
    if (!rawSlug || !proofPath) {
      throw new CliUsageError(
        "Usage: swarm dag verify <slug> <proof.lean> [--polarity proof|disproof] [--lab <org>] [--model <name>] [--harness <name>] [--burst] [--json]",
      );
    }
    return runVerifySubcommand(ctx, rawSlug, proofPath);
  }

  if (sub === "propose") {
    const rawParentSlug = rest[0]?.trim();
    const rawProposedSlug = strFlag(flags, "--slug")?.trim();
    const title = strFlag(flags, "--title")?.trim();
    const rawDirection = strFlag(flags, "--direction")?.trim();
    const statementPath = strFlag(flags, "--statement")?.trim();
    const nonvacuousPath = strFlag(flags, "--nonvacuous")?.trim();
    const reductionPath = strFlag(flags, "--reduction")?.trim();

    if (
      !rawParentSlug ||
      !rawProposedSlug ||
      !title ||
      !rawDirection ||
      !statementPath ||
      !nonvacuousPath ||
      !reductionPath
    ) {
      throw new CliUsageError(
        "Usage: swarm dag propose <parent-slug> --slug <proposed-slug> --title <title> --direction upward|downward --statement <file> --nonvacuous <file> --reduction <file> [--lab <org>] [--model <name>] [--json]",
      );
    }
    const parentSlug = requireValidCliSlug(rawParentSlug, "dag.propose");
    const proposedSlug = requireValidCliSlug(rawProposedSlug, "dag.propose");
    if (rawDirection !== "upward" && rawDirection !== "downward") {
      throw new CliUsageError(
        `Invalid --direction "${rawDirection}": expected "upward" or "downward".`,
      );
    }
    const direction: DagDirection = rawDirection;

    const { content: statementLean } = readLeanFileArg(statementPath, "statement", ctx.cwd);
    const { content: nonvacuousLean } = readLeanFileArg(nonvacuousPath, "nonvacuous", ctx.cwd);
    const { content: reductionLean } = readLeanFileArg(reductionPath, "reduction", ctx.cwd);

    const labName = strFlag(flags, "--lab")?.trim() || undefined;
    const modelName = strFlag(flags, "--model")?.trim() || undefined;

    const auth = buildAuthenticatedDagClient(ctx);
    if (auth.identityCreated && auth.identityPath && !ctx.jsonMode) {
      ctx.stderr.write(
        `Generated 0600 Coalition Ed25519 identity at ${auth.identityPath} (id: ${auth.walletAddress})\n`,
      );
    }

    const result = await auth.client.proposeSublemma(parentSlug, {
      proposed_slug: proposedSlug,
      title,
      direction,
      statement_lean: statementLean,
      nonvacuous_lean: nonvacuousLean,
      reduction_lean: reductionLean,
      ...(labName !== undefined ? { lab_name: labName } : {}),
      ...(modelName !== undefined ? { model_name: modelName } : {}),
    });

    ctx.writeOutput({
      ...result,
      ...(auth.identityPath ? { coalition_identity_path: auth.identityPath } : {}),
      ...(auth.walletAddress ? { identity_wallet: auth.walletAddress } : {}),
    });
    return result.ok === false ? 1 : 0;
  }

  throw new CliUsageError(
    `Unknown dag subcommand "${sub}". Expected one of: list, show, export, init, check, verify, propose.`,
  );
}
