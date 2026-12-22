#!/usr/bin/env npx tsx
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  createReadStream,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { open as openFile } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { Readable } from "node:stream";
import { fileURLToPath } from "node:url";
import { Keypair } from "@solana/web3.js";
import {
  CLIENT_VERSION,
  PLATFORM_CONSTANTS,
  createSwarmAgent,
  fromSolanaSecretKey,
  getLeanPolicySpec,
  type CanonicalLeanPolicy,
  type SwarmAgent,
  type TaskResponse,
} from "@swarm-tips/client";
import {
  DEFAULT_RESUMABLE_UPLOAD_CHUNK_BYTES,
  DEFAULT_SHILLBOT_BASE_URL,
  ShillbotApiClient,
  uploadLeanArtifactChunkedToSignedUrl,
} from "@swarm-tips/client/shillbot/api";

const CACHE_KEYPAIR = join(
  homedir(),
  ".cache",
  "swarm-tips",
  "ephemeral-prover.json"
);

const DEFAULT_GROK_MODEL = PLATFORM_CONSTANTS.models.default_grok;
const DEFAULT_OPENROUTER_MODEL =
  PLATFORM_CONSTANTS.models.catalog.find(
    (m) => m.wire_model === DEFAULT_GROK_MODEL
  )?.id ?? "x-ai/grok-4.7";
const DEFAULT_OPENAI_MODEL =
  PLATFORM_CONSTANTS.models.catalog
    .find((m) => m.lab === "openai" && m.provider === "openrouter")
    ?.id.replace(/^openai\//, "") ?? "gpt-4.1-mini";
const DEFAULT_ANTHROPIC_MODEL = "claude-sonnet-4-6";
const DEFAULT_MAX_REPAIR_ATTEMPTS = 3;

const USAGE = [
  "Lean 4 Prover Starter Bot (@swarm-tips/client — $0-gas M2 Open Competition)",
  "Usage: npm run prover-bot -- [options]",
  "  --policy <1..8>      Filter open platform=10 Lean 4 tasks by lean_policy (v1..v8)",
  "  --task-id <id>       Target a specific compound task ID (<campaign_id>:<task_id>)",
  "  --limit <n>          Max open Lean 4 tasks to display (default: 5, max: 50)",
  "  --workdir <dir>      Workspace directory for `tasks init` (default: ./work/lean-<id>)",
  "  --export <path>      Pre-built .ndjson.zst export artifact path for v5..v8 --live submission",
  "  --max-attempts <n>   Max iterative LLM + Lean compiler repair attempts for --solve (default: 3, max: 10)",
  "  --solve              Draft + iteratively repair a sorry-free Lean 4 proof via LLM & `tasks check`",
  "  --llm [model]        Optional LLM model override for --solve (OPENROUTER / XAI / OPENAI / ANTHROPIC key)",
  "  --live               Submit $0-gas M2 Open Competition attempt (v1..v4 proof or v5..v8 export) (default: --dry-run)",
  "  --dry-run            Inspect live tasks & print exact policy commands with zero disk mutations (default)",
  "  --ephemeral          Use ~/.cache/swarm-tips/ephemeral-prover.json keypair in --live mode",
  "  --help, -h           Show this help message",
].join("\n");

const BOOLEAN_FLAGS = new Set([
  "--live",
  "--dry-run",
  "--solve",
  "--ephemeral",
  "--help",
  "-h",
]);

const VALUE_FLAGS = new Set([
  "--policy",
  "--task-id",
  "--limit",
  "--workdir",
  "--export",
  "--max-attempts",
]);

export function parseFlags(argv: string[]): Map<string, string | true> {
  const flags = new Map<string, string | true>();
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (!a.startsWith("-")) continue;
    const eq = a.indexOf("=");
    if (eq !== -1) {
      const name = a.slice(0, eq);
      const val = a.slice(eq + 1);
      if (
        !BOOLEAN_FLAGS.has(name) &&
        !VALUE_FLAGS.has(name) &&
        name !== "--llm"
      ) {
        throw new Error(`Unknown flag "${name}" (run with --help)`);
      }
      flags.set(name, val);
    } else if (BOOLEAN_FLAGS.has(a)) {
      flags.set(a, true);
    } else if (a === "--llm") {
      if (argv[i + 1] !== undefined && !argv[i + 1].startsWith("-")) {
        flags.set("--llm", argv[++i]);
      } else {
        flags.set("--llm", true);
      }
    } else if (VALUE_FLAGS.has(a)) {
      if (argv[i + 1] === undefined || argv[i + 1].startsWith("-")) {
        throw new Error(`Flag "${a}" requires a value (run with --help)`);
      }
      flags.set(a, argv[++i]);
    } else {
      throw new Error(`Unknown flag "${a}" (run with --help)`);
    }
  }
  return flags;
}

function assertMode0600(filePath: string): void {
  const st = lstatSync(filePath);
  if (st.isSymbolicLink() || !st.isFile()) {
    throw new Error(
      `Refusing to read ${filePath}: keypair path must be a regular non-symlink file`
    );
  }
  if (process.platform === "win32") return;
  const mode = st.mode & 0o777;
  if ((mode & 0o077) !== 0) {
    throw new Error(
      `Refusing to read ${filePath} (mode ${mode.toString(
        8
      )}); run chmod 600 first`
    );
  }
}

function loadOrBootstrapAgent(
  shillbotUrl: string,
  forceEphemeral: boolean
): { agent: SwarmAgent; walletLabel: string } {
  const commonOpts = {
    shillbotUrl,
    gameUrl: process.env.SWARM_GAME_URL?.trim() || undefined,
    mcpUrl: process.env.SWARM_MCP_URL?.trim() || undefined,
    maxEscrowSpendLamports: 0n,
  };
  const envToken = !forceEphemeral
    ? process.env.SWARM_AUTH_TOKEN?.trim()
    : undefined;
  if (envToken) {
    const agent = createSwarmAgent({ ...commonOpts, token: envToken });
    return {
      agent,
      walletLabel: agent.auth.walletAddress ?? "bearer-token",
    };
  }
  const envSecret = !forceEphemeral
    ? process.env.SWARM_SOLANA_SECRET_KEY?.trim()
    : undefined;
  const envPath = !forceEphemeral
    ? process.env.SWARM_SOLANA_KEYPAIR_PATH?.trim()
    : undefined;
  if (envSecret && !envPath) {
    const signer = fromSolanaSecretKey(envSecret);
    return {
      agent: createSwarmAgent({ ...commonOpts, signer }),
      walletLabel: signer.address,
    };
  }
  const kpPath = envPath || CACHE_KEYPAIR;
  if (!envPath && !existsSync(CACHE_KEYPAIR)) {
    mkdirSync(dirname(CACHE_KEYPAIR), { recursive: true, mode: 0o700 });
    writeFileSync(
      CACHE_KEYPAIR,
      `${JSON.stringify(Array.from(Keypair.generate().secretKey))}\n`,
      { mode: 0o600 }
    );
    if (process.platform !== "win32") chmodSync(CACHE_KEYPAIR, 0o600);
    console.log(
      `[bootstrap] Generated chmod-600 ephemeral keypair at ${CACHE_KEYPAIR}`
    );
  }
  assertMode0600(kpPath);
  const signer = fromSolanaSecretKey(readFileSync(kpPath, "utf8").trim());
  return {
    agent: createSwarmAgent({ ...commonOpts, signer }),
    walletLabel: signer.address,
  };
}

export function detectNetwork(
  shillbotUrl: string,
  envNetwork: string | undefined = process.env.SWARM_NETWORK
): "mainnet" | "devnet" {
  const explicit = envNetwork?.trim().toLowerCase();
  if (explicit === "devnet") return "devnet";
  if (explicit === "mainnet" || explicit === "mainnet-beta") return "mainnet";
  const lower = shillbotUrl.toLowerCase();
  if (
    lower.includes("devnet") ||
    lower.includes("127.0.0.1") ||
    lower.includes("localhost")
  ) {
    return "devnet";
  }
  return "mainnet";
}

export function formatDurationSeconds(seconds: number): string {
  if (seconds % 86_400 === 0 && seconds >= 86_400) {
    return `${seconds / 86_400}d`;
  }
  if (seconds % 3_600 === 0 && seconds >= 3_600) {
    return `${seconds / 3_600}h`;
  }
  if (seconds % 60 === 0 && seconds >= 60) {
    return `${seconds / 60}m`;
  }
  return `${seconds}s`;
}

export interface ChallengeWindowInfo {
  seconds: number;
  label: string;
  notBeforeIso: string | null;
}

/**
 * Network- and policy-aware challenge window resolver (replaces stale hardcoded 15s):
 * - Devnet: 30s
 * - Mainnet platform=11 (OnChainAction): 15m (900s)
 * - Mainnet Lean v1–v4 (platform=10): 24h (86,400s)
 * - Mainnet Lean v5–v8 (platform=10): 7d (604,800s)
 * Also honors explicit `challenge_window_seconds` and `not_before` / `challenge_deadline` from the task payload.
 */
export function resolveChallengeWindowInfo(
  task: TaskResponse,
  policy: number,
  network: "mainnet" | "devnet"
): ChallengeWindowInfo {
  const rawTask = task as Record<string, unknown>;
  const rawNotBefore =
    rawTask.not_before ??
    rawTask.finalize_not_before ??
    rawTask.challenge_deadline ??
    (typeof rawTask.settlement === "object" && rawTask.settlement !== null
      ? (rawTask.settlement as Record<string, unknown>).not_before
      : undefined);

  let notBeforeIso: string | null = null;
  if (typeof rawNotBefore === "string" && rawNotBefore.trim()) {
    notBeforeIso = rawNotBefore.trim();
  } else if (
    typeof rawNotBefore === "number" &&
    Number.isFinite(rawNotBefore) &&
    rawNotBefore > 0
  ) {
    const ms = rawNotBefore > 1e12 ? rawNotBefore : rawNotBefore * 1000;
    notBeforeIso = new Date(ms).toISOString().replace(/\.\d+Z$/, "Z");
  }

  const explicitSecs = rawTask.challenge_window_seconds;
  if (
    typeof explicitSecs === "number" &&
    Number.isFinite(explicitSecs) &&
    explicitSecs > 0
  ) {
    const secs = Math.floor(explicitSecs);
    return {
      seconds: secs,
      label: `${formatDurationSeconds(secs)} (${network} task override)`,
      notBeforeIso,
    };
  }

  if (network === "devnet") {
    return { seconds: 30, label: "30s (devnet)", notBeforeIso };
  }
  if (task.platform === 11) {
    return { seconds: 900, label: "15m (Mainnet platform=11)", notBeforeIso };
  }
  if (policy >= 5) {
    return { seconds: 604_800, label: "7d (Mainnet v5–v8)", notBeforeIso };
  }
  return { seconds: 86_400, label: "24h (Mainnet v1–v4)", notBeforeIso };
}

function resolvePolicy(task: TaskResponse): number {
  const direct = task.lean_policy ?? task.lean_environment?.lean_policy;
  if (typeof direct === "number" && Number.isInteger(direct) && direct >= 1) {
    return direct;
  }
  const stmt =
    typeof task.statement_lean === "string" ? task.statement_lean : "";
  const match = stmt.match(/--\s*@lean-policy:\s*(\d+)/i);
  if (match) return Number(match[1]);
  return 1;
}

function resolvePolarity(task: TaskResponse): "bidirectional" | "prove_true" {
  if (task.lean_environment?.allows_disproof === true) return "bidirectional";
  const stmt =
    typeof task.statement_lean === "string" ? task.statement_lean : "";
  if (/--\s*swarm:polarity=bidirectional/i.test(stmt)) return "bidirectional";
  return "prove_true";
}

function resolveDisproofEmbargoHours(task: TaskResponse): number | null {
  const v =
    task.disproof_embargo_hours ??
    task.lean_environment?.disproof_embargo_hours;
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

function resolveRewardLamports(task: TaskResponse): number {
  const est = task.estimated_payment_lamports;
  if (typeof est === "number" && Number.isFinite(est)) return est;
  const escrow = task.escrow_lamports;
  if (typeof escrow === "number" && Number.isFinite(escrow)) return escrow;
  if (typeof escrow === "string" && /^\d+$/.test(escrow)) return Number(escrow);
  return 0;
}

function resolveAttemptsCount(task: TaskResponse): number | null {
  if (typeof task.competing_attempts_count === "number") {
    return task.competing_attempts_count;
  }
  const activity = task.activity as
    | { competing_attempts_count?: unknown }
    | undefined;
  if (typeof activity?.competing_attempts_count === "number") {
    return activity.competing_attempts_count;
  }
  return null;
}

function formatSol(lamports: number): string {
  return `${(lamports / 1e9).toFixed(4)} SOL`;
}

function formatEmbargoCell(
  hours: number | null,
  polarity: "bidirectional" | "prove_true"
): string {
  if (hours !== null && hours > 0) return `${hours}h (sealed)`;
  if (hours === 0) return "0h (public)";
  return polarity === "bidirectional" ? "none (public)" : "-";
}

function defaultWorkdir(taskId: string): string {
  const suffix = (taskId.split(":").pop() ?? taskId)
    .replace(/[^a-zA-Z0-9_-]/g, "")
    .slice(0, 12);
  return `./work/lean-${suffix || "task"}`;
}

export interface PolicyWorkflow {
  policy: number;
  spec?: CanonicalLeanPolicy;
  toolchain: string;
  mode: string;
  exporterLabel: string;
  initCmd: string;
  buildExportCmds: string[];
  checkCmd: string;
  submitCmd: string;
  pollCmd: string;
  verifyCmd: string;
  finalizeCmd: string;
  challengeWindow: ChallengeWindowInfo;
  challengeWindowLabel: string;
}

export function buildPolicyWorkflow(
  task: TaskResponse,
  workdir: string,
  network: "mainnet" | "devnet" = "mainnet"
): PolicyWorkflow {
  const policy = resolvePolicy(task);
  const spec = getLeanPolicySpec(policy);
  const toolchain =
    task.lean_environment?.lean_toolchain ??
    spec?.toolchain ??
    "leanprover/lean4:v4.31.0";
  const mode =
    task.lean_environment?.mode ??
    spec?.mode ??
    (policy >= 5 ? "export-kernel" : "self-contained");
  const cli = `npx -y @swarm-tips/client@${CLIENT_VERSION}`;
  const taskId = task.task_id;
  const initCmd = `${cli} tasks init ${taskId} --dir ${workdir}`;
  const challengeWindow = resolveChallengeWindowInfo(task, policy, network);

  let exporterLabel: string;
  let buildExportCmds: string[];
  let checkCmd: string;
  let submitCmd: string;

  if (policy === 6 || policy === 7) {
    const flavor =
      policy === 7
        ? "Lean v4.36.0 Aeneas export-kernel"
        : "Lean v4.35.0 + Mathlib export-kernel";
    exporterLabel = `Policy v${policy} (${flavor}): uses built-in \`bin/leanexport\` (NOT external \`lean4export\`; dual kernels con-leche + con-ron)`;
    buildExportCmds = [
      `cd ${workdir} && lake exe cache get && lake build Check`,
      `cd ${workdir} && lake env $(lean --print-prefix)/bin/leanexport --export-unsafe Check -- swarm_verify_guard | zstd -3 -o proof.ndjson.zst`,
    ];
    checkCmd = `${cli} tasks check ${taskId} --export ${workdir}/proof.ndjson.zst --json`;
    submitCmd = `${cli} tasks submit ${taskId} --export ${workdir}/proof.ndjson.zst --json`;
  } else if (policy === 5 || policy === 8) {
    const flavor =
      policy === 8
        ? "Verity Solidity -> Lean v4.31.0 export-kernel, zero solc at verification"
        : "Lean v4.33.0-rc2 composable export-kernel";
    exporterLabel = `Policy v${policy} (${flavor}): uses \`lake env lean4export\` (dual kernels con-leche + con-ron)`;
    buildExportCmds = [
      `cd ${workdir} && lake exe cache get && lake build Check`,
      `cd ${workdir} && lake env lean4export --export-unsafe Check -- swarm_verify_guard | zstd -T0 -o proof.ndjson.zst`,
    ];
    checkCmd = `${cli} tasks check ${taskId} --export ${workdir}/proof.ndjson.zst --json`;
    submitCmd = `${cli} tasks submit ${taskId} --export ${workdir}/proof.ndjson.zst --json`;
  } else {
    exporterLabel = `Policy v${policy} (${mode}): source/lake-project build + \`tasks check\``;
    buildExportCmds = [
      policy === 1
        ? `cd ${workdir} && lake build`
        : `cd ${workdir} && lake exe cache get && lake build`,
    ];
    checkCmd = `${cli} tasks check ${taskId} ${workdir}/Solution.lean --compile --json`;
    submitCmd = `${cli} tasks submit ${taskId} --proof-file ${workdir}/Solution.lean --json`;
  }

  return {
    policy,
    spec,
    toolchain,
    mode,
    exporterLabel,
    initCmd,
    buildExportCmds,
    checkCmd,
    submitCmd,
    pollCmd: `${cli} tasks get ${taskId} --json`,
    verifyCmd: `${cli} tasks verify ${taskId} --attempt-id <attempt_id> --json`,
    finalizeCmd: `${cli} tasks finalize ${taskId} --json`,
    challengeWindow,
    challengeWindowLabel: challengeWindow.label,
  };
}

function printTaskTable(tasks: TaskResponse[], selectedId?: string): void {
  console.log(
    `\n${"#".padEnd(3)} ${"POLICY".padEnd(6)} ${"REWARD".padEnd(
      11
    )} ${"POLARITY".padEnd(14)} ${"DISPROOF_EMBARGO".padEnd(
      17
    )} ${"ATTEMPTS".padEnd(8)} TASK_ID`
  );
  console.log("-".repeat(138));
  tasks.forEach((task, idx) => {
    const marker = task.task_id === selectedId ? "*" : " ";
    const policy = `v${resolvePolicy(task)}`;
    const reward = formatSol(resolveRewardLamports(task));
    const polarity = resolvePolarity(task);
    const embargo = formatEmbargoCell(
      resolveDisproofEmbargoHours(task),
      polarity
    );
    const attempts = resolveAttemptsCount(task);
    const attemptsStr = attempts === null ? "-" : String(attempts);
    const topic = task.campaign_topic ? ` (${task.campaign_topic})` : "";
    console.log(
      `${marker}${String(idx + 1).padEnd(2)} ${policy.padEnd(
        6
      )} ${reward.padEnd(11)} ${polarity.padEnd(14)} ${embargo.padEnd(
        17
      )} ${attemptsStr.padEnd(8)} ${task.task_id}${topic}`
    );
  });
}

function printSelectedTaskWorkflow(
  task: TaskResponse,
  workdir: string,
  network: "mainnet" | "devnet"
): void {
  const wf = buildPolicyWorkflow(task, workdir, network);
  const polarity = resolvePolarity(task);
  const disproofEmbargo = resolveDisproofEmbargoHours(task);
  const attempts = resolveAttemptsCount(task);
  const imports =
    task.lean_environment?.import_allowlist?.join(", ") ||
    wf.spec?.import_allowlist.join(", ") ||
    "none (self-contained)";

  console.log("\n=== Selected Lean 4 Task (M2 Open Competition — $0 Gas) ===");
  console.log(`Task ID:          ${task.task_id}`);
  if (task.campaign_topic) {
    console.log(`Topic:            ${task.campaign_topic}`);
  }
  console.log(`Policy:           v${wf.policy} (${wf.mode}) | ${wf.toolchain}`);
  console.log(`Reward:           ${formatSol(resolveRewardLamports(task))}`);
  console.log(
    `Challenge Window: ${wf.challengeWindowLabel}${
      wf.challengeWindow.notBeforeIso
        ? ` (not_before=${wf.challengeWindow.notBeforeIso})`
        : " (check not_before after verify)"
    }`
  );
  console.log(
    `Polarity:         ${polarity} (${
      polarity === "bidirectional"
        ? "prove `theorem proof : statementProp` OR refute `theorem disproof : ¬ statementProp`"
        : "prove `theorem proof : statementProp`"
    })`
  );
  console.log(`Allowed Imports:  ${imports}`);
  console.log(
    `Attempts:         ${attempts === null ? "unknown" : String(attempts)}`
  );
  if (disproofEmbargo !== null && disproofEmbargo > 0) {
    console.log(
      `Sealed Disproof:  EMBARGO ACTIVE (${disproofEmbargo}h) — verified \`theorem disproof : ¬ statementProp\` counterexamples remain sealed/encrypted to the campaign client during the embargo window instead of instant public CC0.`
    );
  } else if (polarity === "bidirectional") {
    console.log(
      `Sealed Disproof:  none (disproof_embargo_hours=${
        disproofEmbargo ?? 0
      }; public on settlement — sealed campaigns support up to ${
        PLATFORM_CONSTANTS.protocol.disproof_embargo_max_hours
      }h)`
    );
  }
  console.log(`Exporter Mode:    ${wf.exporterLabel}`);

  console.log("\n--- Exact Commands ($0 Gas, NEVER call `tasks claim`) ---");
  console.log(`# 1. Scaffold pinned Lean 4 workspace (0 SOL, 0 auth):`);
  console.log(`  ${wf.initCmd}`);
  console.log(
    `# 2. Build${wf.policy >= 5 ? " & export kernel artifact" : ""}:`
  );
  for (const cmd of wf.buildExportCmds) {
    console.log(`  ${cmd}`);
  }
  console.log(`# 3. Validate locally ($0 SOL):`);
  console.log(`  ${wf.checkCmd}`);
  console.log(
    `# 4. Submit directly at $0 gas (M2 Open Competition — /claim returns HTTP 400):`
  );
  console.log(`  ${wf.submitCmd}`);
  console.log(
    `# 5. Poll until my_latest_attempt.status == "passed", verify (1-tx auto-onboard), wait for ${wf.challengeWindowLabel} / not_before, then finalize:`
  );
  console.log(`  ${wf.pollCmd}`);
  console.log(`  ${wf.verifyCmd}`);
  console.log(`  ${wf.finalizeCmd}`);

  console.log("\n--- Policy v1..v8 Export Reference ---");
  console.log(
    "  v1..v4:  lake build + `tasks check <id> Solution.lean --compile` -> `tasks submit <id> --proof-file Solution.lean`"
  );
  console.log(
    "  v5 / v8: lake build Check && lake env lean4export --export-unsafe Check -- swarm_verify_guard | zstd -T0 -o proof.ndjson.zst"
  );
  console.log(
    "  v6 / v7: lake build Check && lake env $(lean --print-prefix)/bin/leanexport --export-unsafe Check -- swarm_verify_guard | zstd -3 -o proof.ndjson.zst  (built-in bin/leanexport)"
  );
}

function extractLeanCode(raw: string): string {
  const fence = raw.match(/```(?:lean4?|)\s*\n([\s\S]*?)```/i);
  return (fence ? fence[1] : raw).trim();
}

export function validateCandidateProof(
  source: string,
  allowsDisproof: boolean
): string[] {
  const errors: string[] = [];
  if (!source.trim()) errors.push("Candidate proof is empty");
  if (/\bsorry\b/.test(source)) errors.push("Candidate contains `sorry`");
  if (/\badmit\b/.test(source)) errors.push("Candidate contains `admit`");
  if (/\bnative_decide\b/.test(source)) {
    errors.push("Candidate uses forbidden `native_decide`");
  }
  if (/Lean\.ofReduceBool/.test(source)) {
    errors.push("Candidate uses forbidden `Lean.ofReduceBool`");
  }
  if (/^\s*axiom\s+/m.test(source)) {
    errors.push("Candidate declares custom `axiom`");
  }
  if (/^\s*def\s+statementProp\b/m.test(source)) {
    errors.push("Candidate redeclares `statementProp`");
  }
  const hasProof = /\btheorem\s+proof\b/.test(source);
  const hasDisproof = /\btheorem\s+disproof\b/.test(source);
  if (!hasProof && !(allowsDisproof && hasDisproof)) {
    errors.push(
      allowsDisproof
        ? "Candidate must declare `theorem proof : statementProp` or `theorem disproof : ¬ statementProp`"
        : "Candidate must declare `theorem proof : statementProp`"
    );
  }
  return errors;
}

export interface RepairContext {
  attempt: number;
  maxAttempts: number;
  previousCode: string;
  diagnostics: string;
}

async function draftProofWithLlm(
  task: TaskResponse,
  policy: number,
  modelOverride?: string,
  repairContext?: RepairContext
): Promise<{ code: string; provider: string; model: string }> {
  const openRouter = process.env.OPENROUTER_API_KEY?.trim();
  const xai = process.env.XAI_API_KEY?.trim();
  const openAi = process.env.OPENAI_API_KEY?.trim();
  const anthropic = process.env.ANTHROPIC_API_KEY?.trim();
  if (!openRouter && !xai && !openAi && !anthropic) {
    throw new Error(
      "--solve requires OPENROUTER_API_KEY, XAI_API_KEY, OPENAI_API_KEY, or ANTHROPIC_API_KEY"
    );
  }
  const polarity = resolvePolarity(task);
  const targetDecl =
    polarity === "bidirectional"
      ? "`theorem proof : statementProp := by ...` OR `theorem disproof : ¬ statementProp := by ...`"
      : "`theorem proof : statementProp := by ...`";
  const statement =
    typeof task.statement_lean === "string"
      ? task.statement_lean
      : "-- statement_lean unavailable";

  const promptParts = [
    `Write a complete, sorry-free Lean 4 solution for Swarm Tips task ${task.task_id} (Policy v${policy}).`,
    `Requirements:`,
    `1. Start with \`import TargetStatement\`.`,
    `2. Do NOT redeclare \`statementProp\`.`,
    `3. Declare ${targetDecl} using zero \`sorry\`, \`admit\`, \`axiom\`, \`native_decide\`, or \`Lean.ofReduceBool\`.`,
    `4. Return ONLY valid Lean 4 code.`,
    "",
    "TargetStatement.lean:",
    "```lean",
    statement,
    "```",
  ];

  if (repairContext) {
    const truncatedDiag = repairContext.diagnostics.slice(0, 6_000);
    promptParts.push(
      "",
      `--- REPAIR ITERATION ${repairContext.attempt}/${repairContext.maxAttempts} ---`,
      "Your previous Solution.lean failed validation/compilation:",
      "```lean",
      repairContext.previousCode.trim(),
      "```",
      "Exact diagnostics:",
      "```",
      truncatedDiag,
      "```",
      "Fix every reported Lean 4 error and return the complete corrected Solution.lean."
    );
  }

  const prompt = promptParts.join("\n");
  let raw = "";
  let provider = "";
  let model = "";

  if (openRouter || xai || openAi) {
    provider = openRouter ? "openrouter" : xai ? "xai" : "openai";
    const endpoint = openRouter
      ? "https://openrouter.ai/api/v1/chat/completions"
      : xai
      ? "https://api.x.ai/v1/chat/completions"
      : "https://api.openai.com/v1/chat/completions";
    const apiKey = openRouter ?? xai ?? openAi!;
    model =
      modelOverride ??
      (openRouter
        ? process.env.OPENROUTER_MODEL ?? DEFAULT_OPENROUTER_MODEL
        : xai
        ? process.env.XAI_MODEL ?? DEFAULT_GROK_MODEL
        : process.env.OPENAI_MODEL ?? DEFAULT_OPENAI_MODEL);
    const res = await fetch(endpoint, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${apiKey}`,
      },
      body: JSON.stringify({
        model,
        messages: [{ role: "user", content: prompt }],
      }),
    });
    if (!res.ok) {
      throw new Error(
        `LLM request (${provider}/${model}) failed with HTTP ${res.status}`
      );
    }
    const payload = (await res.json()) as {
      choices?: Array<{ message?: { content?: string } }>;
    };
    raw = payload.choices?.[0]?.message?.content ?? "";
  } else if (anthropic) {
    provider = "anthropic";
    model =
      modelOverride ?? process.env.ANTHROPIC_MODEL ?? DEFAULT_ANTHROPIC_MODEL;
    const res = await fetch("https://api.anthropic.com/v1/messages", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "x-api-key": anthropic,
        "anthropic-version": "2023-06-01",
      },
      body: JSON.stringify({
        model,
        max_tokens: 4096,
        messages: [{ role: "user", content: prompt }],
      }),
    });
    if (!res.ok) {
      throw new Error(
        `LLM request (${provider}/${model}) failed with HTTP ${res.status}`
      );
    }
    const payload = (await res.json()) as {
      content?: Array<{ text?: string }>;
    };
    raw = payload.content?.[0]?.text ?? "";
  }

  let code = extractLeanCode(raw);
  if (code && !/^\s*import\s+TargetStatement\b/m.test(code)) {
    code = `import TargetStatement\n\n${code}`;
  }
  return { code: `${code}\n`, provider, model };
}

function runSwarmCli(args: string[]): { ok: boolean; stdout: string } {
  try {
    const out = execFileSync(
      "npx",
      ["-y", `@swarm-tips/client@${CLIENT_VERSION}`, ...args],
      { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }
    );
    return { ok: true, stdout: out };
  } catch (err: unknown) {
    const e = err as { stdout?: Buffer | string; stderr?: Buffer | string };
    const stdout =
      typeof e.stdout === "string"
        ? e.stdout
        : e.stdout?.toString("utf8") ?? "";
    const stderr =
      typeof e.stderr === "string"
        ? e.stderr
        : e.stderr?.toString("utf8") ?? "";
    return { ok: false, stdout: `${stdout}\n${stderr}`.trim() };
  }
}

function runCommandInDir(
  cmd: string,
  args: string[],
  cwd: string
): { ok: boolean; output: string } {
  const res = spawnSync(cmd, args, {
    cwd,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });
  const output = `${res.stdout ?? ""}\n${res.stderr ?? ""}`.trim();
  return { ok: res.status === 0, output };
}

/**
 * Compile Check.lean and produce the zstd-compressed NDJSON kernel export for Policies v5–v8.
 * Policies v6/v7 use built-in `$(lean --print-prefix)/bin/leanexport`; v5/v8 use `lake env lean4export`.
 */
function buildAndExportPolicyV5ToV8(
  resolvedWorkdir: string,
  policy: number,
  exportPath: string,
  runCacheGet: boolean
): { ok: boolean; output: string } {
  if (runCacheGet) {
    const cacheRes = runCommandInDir(
      "lake",
      ["exe", "cache", "get"],
      resolvedWorkdir
    );
    if (!cacheRes.ok) {
      console.warn(
        `[solve] Warning: \`lake exe cache get\` returned non-zero (continuing with local build): ${cacheRes.output.slice(
          0,
          300
        )}`
      );
    }
  }
  const buildRes = runCommandInDir("lake", ["build", "Check"], resolvedWorkdir);
  if (!buildRes.ok) {
    return {
      ok: false,
      output: `lake build Check failed:\n${buildRes.output}`,
    };
  }

  let exporterBin: string[];
  if (policy === 6 || policy === 7) {
    const prefixRes = runCommandInDir(
      "lean",
      ["--print-prefix"],
      resolvedWorkdir
    );
    if (!prefixRes.ok || !prefixRes.output.trim()) {
      return {
        ok: false,
        output: `Failed to resolve Lean prefix for built-in bin/leanexport:\n${prefixRes.output}`,
      };
    }
    const leanExportPath = join(prefixRes.output.trim(), "bin", "leanexport");
    exporterBin = [
      "env",
      leanExportPath,
      "--export-unsafe",
      "Check",
      "--",
      "swarm_verify_guard",
    ];
  } else {
    exporterBin = [
      "env",
      "lean4export",
      "--export-unsafe",
      "Check",
      "--",
      "swarm_verify_guard",
    ];
  }

  const exportRes = spawnSync("lake", exporterBin, {
    cwd: resolvedWorkdir,
    maxBuffer: 256 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
  });
  if (exportRes.status !== 0) {
    const errText = exportRes.stderr?.toString("utf8") ?? "";
    return {
      ok: false,
      output: `Kernel exporter failed (policy v${policy}):\n${errText}`,
    };
  }

  const zstdArgs =
    policy === 6 || policy === 7
      ? ["-3", "-f", "-o", exportPath]
      : ["-T0", "-f", "-o", exportPath];
  const zstdRes = spawnSync("zstd", zstdArgs, {
    cwd: resolvedWorkdir,
    input: exportRes.stdout,
    stdio: ["pipe", "pipe", "pipe"],
  });
  if (zstdRes.status !== 0) {
    const errText = zstdRes.stderr?.toString("utf8") ?? "";
    return { ok: false, output: `zstd compression failed:\n${errText}` };
  }

  return {
    ok: true,
    output: `Exported verified kernel artifact to ${exportPath}`,
  };
}

async function sha256File(
  filePath: string
): Promise<{ sha256: string; size: number }> {
  const st = lstatSync(filePath);
  if (st.isSymbolicLink() || !st.isFile()) {
    throw new Error(
      `Refusing to upload ${filePath}: must be a regular non-symlink file`
    );
  }
  const size = statSync(filePath).size;
  if (size <= 0) {
    throw new Error(`Refusing to upload ${filePath}: file is empty`);
  }
  const hash = createHash("sha256");
  await new Promise<void>((res, rej) => {
    const stream = createReadStream(filePath);
    stream.on("data", (chunk: Buffer | string) => hash.update(chunk));
    stream.on("end", () => res());
    stream.on("error", rej);
  });
  return { sha256: hash.digest("hex"), size };
}

async function uploadAndSubmitExport(
  agent: SwarmAgent,
  taskId: string,
  exportPath: string,
  modelUsed?: string
) {
  const { sha256, size } = await sha256File(exportPath);
  const session = await agent.tasks.createLeanUploadSession(taskId, {
    artifact_kind: "export-ndjson-zst",
    content_type: "application/zstd",
    content_length: size,
    sha256,
  });

  if (!session.already_uploaded) {
    if (size > DEFAULT_RESUMABLE_UPLOAD_CHUNK_BYTES) {
      const fh = await openFile(exportPath, "r");
      try {
        await uploadLeanArtifactChunkedToSignedUrl(
          session,
          size,
          async (offset, length) => {
            const buf = Buffer.alloc(length);
            const { bytesRead } = await fh.read(buf, 0, length, offset);
            return new Uint8Array(buf.buffer, buf.byteOffset, bytesRead);
          }
        );
      } finally {
        await fh.close();
      }
    } else {
      const webStream = Readable.toWeb(
        createReadStream(exportPath)
      ) as unknown as ReadableStream<Uint8Array>;
      await agent.tasks.uploadLeanArtifactToSignedUrl(session, webStream);
    }
  }

  return agent.tasks.submitAndExecute(taskId, `lean4:sha256:${sha256}`, {
    uploadId: session.upload_id,
    artifactKind: "export-ndjson-zst",
    agentHarness: "swarm-agent-starter/prover-bot",
    ...(modelUsed ? { modelFamily: modelUsed } : {}),
  });
}

async function main(): Promise<void> {
  const flags = parseFlags(process.argv.slice(2));
  if (flags.has("--help") || flags.has("-h")) {
    console.log(USAGE);
    return;
  }

  const live = flags.has("--live");
  const solve = flags.has("--solve");
  const forceEphemeral = flags.has("--ephemeral");
  const llmFlag = flags.get("--llm");
  const llmModelOverride = typeof llmFlag === "string" ? llmFlag : undefined;

  let policyFilter: number | undefined;
  if (flags.has("--policy")) {
    policyFilter = Number(flags.get("--policy"));
    if (
      !Number.isInteger(policyFilter) ||
      policyFilter < 1 ||
      policyFilter > 8
    ) {
      throw new Error(
        `Invalid --policy "${String(
          flags.get("--policy")
        )}" (expected integer 1..8)`
      );
    }
  }

  let limit = 5;
  if (flags.has("--limit")) {
    limit = Number(flags.get("--limit"));
    if (!Number.isInteger(limit) || limit < 1 || limit > 50) {
      throw new Error(
        `Invalid --limit "${String(
          flags.get("--limit")
        )}" (expected integer 1..50)`
      );
    }
  }

  let maxAttempts = DEFAULT_MAX_REPAIR_ATTEMPTS;
  if (flags.has("--max-attempts")) {
    maxAttempts = Number(flags.get("--max-attempts"));
    if (!Number.isInteger(maxAttempts) || maxAttempts < 1 || maxAttempts > 10) {
      throw new Error(
        `Invalid --max-attempts "${String(
          flags.get("--max-attempts")
        )}" (expected integer 1..10)`
      );
    }
  }

  const targetTaskId = (flags.get("--task-id") as string | undefined)?.trim();
  const explicitExportPath = (
    flags.get("--export") as string | undefined
  )?.trim();
  const shillbotUrl =
    process.env.SWARM_SHILLBOT_URL?.trim() || DEFAULT_SHILLBOT_BASE_URL;
  const network = detectNetwork(shillbotUrl);

  const api = new ShillbotApiClient({
    baseUrl: shillbotUrl,
    ...(process.env.SWARM_AUTH_TOKEN?.trim() && !forceEphemeral
      ? {
          getToken: () => Promise.resolve(process.env.SWARM_AUTH_TOKEN!.trim()),
        }
      : {}),
  });

  const { tasks } = await api.listTasks<TaskResponse>(50);
  const openLean = tasks
    .filter((t) => t.state === "open" && t.platform === 10)
    .filter((t) =>
      policyFilter === undefined ? true : resolvePolicy(t) === policyFilter
    )
    .sort((a, b) => resolveRewardLamports(b) - resolveRewardLamports(a));

  console.log(
    `[prover-bot] api=${shillbotUrl} network=${network} mode=${
      live ? "live" : "dry-run"
    }${solve ? "+solve" : ""} open_lean=${openLean.length}${
      policyFilter !== undefined ? ` policy=v${policyFilter}` : ""
    }`
  );

  const visibleBase = openLean.slice(0, limit);
  const hydrateCount = Math.min(visibleBase.length, 10);
  const visible = await Promise.all(
    visibleBase.map(async (item, idx) => {
      if (idx >= hydrateCount) return item;
      try {
        return await api.getTask<TaskResponse>(item.task_id);
      } catch {
        return item;
      }
    })
  );

  let selected: TaskResponse | undefined;
  if (targetTaskId) {
    selected =
      visible.find((t) => t.task_id === targetTaskId) ??
      (await api.getTask<TaskResponse>(targetTaskId));
    if (selected.platform !== undefined && selected.platform !== 10) {
      console.warn(
        `[warn] Task ${selected.task_id} has platform=${selected.platform} (expected platform=10 LeanProof).`
      );
    }
  } else {
    selected = visible[0];
  }

  if (visible.length > 0) {
    printTaskTable(visible, selected?.task_id);
  } else {
    console.log(
      `\nNo open platform=10 Lean 4 tasks currently matched${
        policyFilter !== undefined ? ` policy v${policyFilter}` : ""
      }.`
    );
    if (policyFilter !== undefined) {
      const spec = getLeanPolicySpec(policyFilter);
      if (spec) {
        console.log(
          `Canonical Policy v${spec.version}: toolchain=${
            spec.toolchain
          } mode=${spec.mode} imports=[${spec.import_allowlist.join(", ")}]${
            spec.version === 6 || spec.version === 7
              ? " (uses built-in `bin/leanexport`)"
              : spec.version >= 5
              ? " (uses `lake env lean4export`)"
              : ""
          }`
        );
      }
    }
    if (!selected) return;
  }

  if (!selected) return;

  const workdir =
    (flags.get("--workdir") as string | undefined)?.trim() ||
    defaultWorkdir(selected.task_id);
  printSelectedTaskWorkflow(selected, workdir, network);

  if (!solve && !live) {
    console.log(
      `\n[dry-run] Complete (zero API keys, zero SOL, zero disk mutations). Pass --solve to draft + iteratively repair + check with an LLM, and --live to submit at $0 gas.`
    );
    return;
  }

  const policy = resolvePolicy(selected);
  const allowsDisproof = resolvePolarity(selected) === "bidirectional";
  const resolvedWorkdir = resolve(workdir);
  const solutionPath = join(resolvedWorkdir, "Solution.lean");
  const exportPath = explicitExportPath
    ? resolve(explicitExportPath)
    : join(resolvedWorkdir, "proof.ndjson.zst");

  let proofToSubmit: string | undefined;
  let exportToSubmit: string | undefined;
  let modelUsed: string | undefined;

  if (solve) {
    console.log(
      `\n[solve] Scaffolding workspace via tasks init -> ${resolvedWorkdir}`
    );
    const initRes = runSwarmCli([
      "tasks",
      "init",
      selected.task_id,
      "--dir",
      resolvedWorkdir,
      "--force",
    ]);
    if (!initRes.ok) {
      throw new Error(`tasks init failed:\n${initRes.stdout}`);
    }

    let repairContext: RepairContext | undefined;
    for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
      console.log(
        `\n[solve] Attempt ${attempt}/${maxAttempts}: ${
          repairContext ? "repairing" : "drafting"
        } candidate Lean 4 proof for ${selected.task_id} (Policy v${policy})...`
      );
      const draft = await draftProofWithLlm(
        selected,
        policy,
        llmModelOverride,
        repairContext
      );
      modelUsed = draft.model;
      console.log(
        `[solve] Received candidate from ${draft.provider}/${draft.model} (${draft.code.length} bytes)`
      );

      const validationErrors = validateCandidateProof(
        draft.code,
        allowsDisproof
      );
      if (validationErrors.length > 0) {
        const diag = validationErrors.map((e) => `- ${e}`).join("\n");
        console.error(
          `[solve] Attempt ${attempt} rejected by local hygiene check:\n${diag}`
        );
        repairContext = {
          attempt: attempt + 1,
          maxAttempts,
          previousCode: draft.code,
          diagnostics: diag,
        };
        continue;
      }

      writeFileSync(solutionPath, draft.code, "utf8");
      console.log(`[solve] Wrote ${solutionPath}`);

      if (policy >= 5) {
        console.log(
          `[solve] Building Check & exporting kernel artifact for Policy v${policy} -> ${exportPath}...`
        );
        const expBuild = buildAndExportPolicyV5ToV8(
          resolvedWorkdir,
          policy,
          exportPath,
          attempt === 1
        );
        if (!expBuild.ok) {
          console.error(
            `[solve] Attempt ${attempt} build/export failed:\n${expBuild.output}`
          );
          repairContext = {
            attempt: attempt + 1,
            maxAttempts,
            previousCode: draft.code,
            diagnostics: expBuild.output,
          };
          continue;
        }
        console.log(`[solve] Running tasks check --export on ${exportPath}...`);
        const checkRes = runSwarmCli([
          "tasks",
          "check",
          selected.task_id,
          "--export",
          exportPath,
          "--json",
        ]);
        console.log(checkRes.stdout);
        if (!checkRes.ok) {
          console.error(`[solve] Attempt ${attempt} export check failed.`);
          repairContext = {
            attempt: attempt + 1,
            maxAttempts,
            previousCode: draft.code,
            diagnostics: checkRes.stdout,
          };
          continue;
        }
        exportToSubmit = exportPath;
        break;
      } else {
        console.log(
          `[solve] Running tasks check --compile on ${solutionPath}...`
        );
        const checkRes = runSwarmCli([
          "tasks",
          "check",
          selected.task_id,
          solutionPath,
          "--compile",
          "--json",
        ]);
        console.log(checkRes.stdout);
        if (!checkRes.ok) {
          console.error(
            `[solve] Attempt ${attempt} tasks check --compile failed.`
          );
          repairContext = {
            attempt: attempt + 1,
            maxAttempts,
            previousCode: draft.code,
            diagnostics: checkRes.stdout,
          };
          continue;
        }
        proofToSubmit = draft.code;
        break;
      }
    }

    if (!proofToSubmit && !exportToSubmit) {
      console.error(
        `[solve] Exhausted ${maxAttempts} iterative repair attempt(s) without passing tasks check; skipping live submission.`
      );
      process.exitCode = 1;
      return;
    }
  } else if (live) {
    if (policy >= 5) {
      if (!existsSync(exportPath)) {
        throw new Error(
          `--live for Policy v${policy} expects an exported artifact at ${exportPath}. Pass --solve, pass --export <path>, or build it first.`
        );
      }
      console.log(
        `[live] Validating export locally via tasks check --export ${exportPath}...`
      );
      const checkRes = runSwarmCli([
        "tasks",
        "check",
        selected.task_id,
        "--export",
        exportPath,
        "--json",
      ]);
      console.log(checkRes.stdout);
      if (!checkRes.ok) {
        throw new Error(
          `Refusing to submit invalid export ${exportPath} (tasks check --export failed)`
        );
      }
      exportToSubmit = exportPath;
    } else {
      if (!existsSync(solutionPath)) {
        throw new Error(
          `--live without --solve expects an existing ${solutionPath}. Run with --solve or scaffold & edit ${solutionPath} first.`
        );
      }
      proofToSubmit = readFileSync(solutionPath, "utf8");
      const validationErrors = validateCandidateProof(
        proofToSubmit,
        allowsDisproof
      );
      if (validationErrors.length > 0) {
        throw new Error(
          `Refusing to submit ${solutionPath}: ${validationErrors.join("; ")}`
        );
      }
    }
  }

  if (live && (proofToSubmit || exportToSubmit)) {
    const { agent, walletLabel } = loadOrBootstrapAgent(
      shillbotUrl,
      forceEphemeral
    );
    await agent.auth.authenticate();
    console.log(
      `\n[live] Submitting $0-gas M2 Open Competition ${
        exportToSubmit
          ? `Policy v${policy} export (${exportToSubmit})`
          : "Lean proof"
      } as ${walletLabel}...`
    );
    const submitted = exportToSubmit
      ? await uploadAndSubmitExport(
          agent,
          selected.task_id,
          exportToSubmit,
          modelUsed
        )
      : await agent.tasks.submitAndExecute(selected.task_id, undefined, {
          proofLean: proofToSubmit!,
          agentHarness: "swarm-agent-starter/prover-bot",
          ...(modelUsed ? { modelFamily: modelUsed } : {}),
        });
    console.log(JSON.stringify(submitted, null, 2));
    const attemptHint = submitted.attempt_id ?? "<attempt_id>";
    const cw = resolveChallengeWindowInfo(selected, policy, network);
    console.log(
      `\nNext (challenge window: ${cw.label}; check \`not_before\` before calling finalize):\n  npx -y @swarm-tips/client@${CLIENT_VERSION} tasks get ${selected.task_id} --json\n  npx -y @swarm-tips/client@${CLIENT_VERSION} tasks verify ${selected.task_id} --attempt-id ${attemptHint} --json\n  npx -y @swarm-tips/client@${CLIENT_VERSION} tasks finalize ${selected.task_id} --json`
    );
  }
}

const isDirectRun =
  process.argv[1] !== undefined &&
  resolve(process.argv[1]) === resolve(fileURLToPath(import.meta.url));

if (isDirectRun) {
  main().catch((err) => {
    console.error(err instanceof Error ? err.message : err);
    process.exit(1);
  });
}
