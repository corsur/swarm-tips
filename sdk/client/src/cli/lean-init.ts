import {
  closeSync,
  constants as fsConstants,
  lstatSync,
  mkdirSync,
  openSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import {
  CANONICAL_LEAN_POLICIES,
  type CanonicalLeanPolicy,
} from "../generated/lean-policies.js";
import type { LeanEnvironmentInfo, ProofLimits } from "../shillbot/api.js";
import { CliUsageError } from "./keyfile.js";

export const DEFAULT_LEAN_TOOLCHAINS: Readonly<Record<number, string>> = Object.fromEntries(
  Object.values(CANONICAL_LEAN_POLICIES).map((policy) => [policy.version, policy.toolchain]),
);

export const DEFAULT_MATHLIB_REV_V2_V3: string = CANONICAL_LEAN_POLICIES[2].mathlib_rev;
export const DEFAULT_MATHLIB_REV_V4: string = CANONICAL_LEAN_POLICIES[4].mathlib_rev;
export const DEFAULT_ZETA23_REV_V4: string = CANONICAL_LEAN_POLICIES[4].zeta23_rev;
export const DEFAULT_MATHLIB_REV_V6: string = CANONICAL_LEAN_POLICIES[6].mathlib_rev;
export const DEFAULT_MATHLIB_REV_V7: string = CANONICAL_LEAN_POLICIES[7].mathlib_rev;
export const DEFAULT_AENEAS_REV_V7: string = CANONICAL_LEAN_POLICIES[7].aeneas_rev;
export const DEFAULT_MATHLIB_REV_V8: string = CANONICAL_LEAN_POLICIES[8].mathlib_rev;
export const DEFAULT_VERITY_REV_V8: string = CANONICAL_LEAN_POLICIES[8].verity_rev;

function lookupCanonicalPolicy(version: number): CanonicalLeanPolicy | undefined {
  return (CANONICAL_LEAN_POLICIES as Readonly<Record<number, CanonicalLeanPolicy>>)[version];
}

const LEAN_TOOLCHAIN_RE = /^leanprover\/lean4:v[0-9]+\.[0-9]+\.[0-9]+(-rc[0-9]+)?$/;
const GIT_COMMIT_SHA_RE = /^[0-9a-f]{40}$/;
const TASK_ID_RE = /^[A-Za-z0-9:._-]{1,128}$/;
const MODE_RE = /^[a-z0-9_-]{1,32}$/;
const IMPORT_IDENT_RE = /^[A-Za-z0-9_.]+$/;
const KERNEL_CHECKER_RE = /^[a-z0-9_-]{1,32}$/;

export interface LeanWorkspaceSpec {
  task_id: string;
  statement_lean: string;
  lean_policy: number;
  lean_toolchain: string;
  mode: string;
  mathlib_rev?: string;
  aeneas_rev?: string;
  verity_rev?: string;
  zeta23_rev?: string;
  swarm_proofs_rev?: string;
  import_allowlist: string[];
  kernel_checkers?: string[];
  allows_disproof: boolean;
  limits: ProofLimits;
}

export interface ScaffoldLeanWorkspaceResult {
  ok: true;
  task_id: string;
  dir: string;
  lean_policy: number;
  lean_toolchain: string;
  allows_disproof: boolean;
  limits: ProofLimits;
  files: string[];
}

function parsePositiveIntDirective(statementLean: string, key: string): number | undefined {
  const re = new RegExp(`^\\s*--\\s*swarm:${key}\\s*=\\s*(\\d+)\\s*$`, "m");
  const match = re.exec(statementLean);
  if (!match) return undefined;
  const parsed = Number(match[1]);
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : undefined;
}

function hasBidirectionalDirective(statementLean: string): boolean {
  return /^\s*--\s*swarm:polarity\s*=\s*bidirectional\s*$/m.test(statementLean);
}

type RawLeanEnvironmentInfo = Partial<LeanEnvironmentInfo> & {
  aeneas_rev?: string | null;
  verity_rev?: string | null;
  kernel_checkers?: string[] | null;
};

function asLeanEnv(value: unknown): RawLeanEnvironmentInfo | undefined {
  return value && typeof value === "object"
    ? (value as RawLeanEnvironmentInfo)
    : undefined;
}

function positiveInt(value: unknown): number | undefined {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : undefined;
}

function validateOptionalPattern(
  value: unknown,
  pattern: RegExp,
  field: string,
  description: string,
): string | undefined {
  if (value === undefined || value === null) return undefined;
  if (typeof value !== "string" || !pattern.test(value)) {
    throw new CliUsageError(
      `Invalid ${field} in task metadata: expected ${description}.`,
    );
  }
  return value;
}

export function extractLeanWorkspaceSpec(
  task: Record<string, unknown>,
  taskId: string,
): LeanWorkspaceSpec {
  if (
    typeof taskId !== "string" ||
    !TASK_ID_RE.test(taskId) ||
    taskId === "." ||
    taskId === ".." ||
    taskId.includes("..")
  ) {
    throw new CliUsageError(
      `Invalid task_id "${String(taskId)}": expected 1-128 characters matching [A-Za-z0-9:._-] without path traversal.`,
    );
  }
  if (task.platform !== 10) {
    throw new CliUsageError(
      `Task "${taskId}" is not a LeanProof task (platform=${String(task.platform)}, expected 10).`,
    );
  }
  const statementLean =
    typeof task.statement_lean === "string" ? task.statement_lean : "";
  if (!statementLean.trim()) {
    throw new CliUsageError(
      `Task "${taskId}" has no statement_lean; cannot scaffold a Lean 4 workspace.`,
    );
  }

  const env = asLeanEnv(task.lean_environment);
  const rawPolicy = positiveInt(env?.lean_policy) ?? positiveInt(task.lean_policy) ?? 1;
  const canonicalPolicy = lookupCanonicalPolicy(rawPolicy);

  const leanToolchain =
    validateOptionalPattern(
      env?.lean_toolchain,
      LEAN_TOOLCHAIN_RE,
      "lean_toolchain",
      "official leanprover/lean4:v<major>.<minor>.<patch>[-rc<N>] toolchain",
    ) ??
    canonicalPolicy?.toolchain ??
    CANONICAL_LEAN_POLICIES[1].toolchain;

  const defaultMode = canonicalPolicy?.mode ?? CANONICAL_LEAN_POLICIES[1].mode;
  const mode =
    validateOptionalPattern(
      env?.mode,
      MODE_RE,
      "mode",
      "1-32 characters matching [a-z0-9_-]",
    ) ?? defaultMode;

  const defaultImports: string[] = canonicalPolicy
    ? [...canonicalPolicy.import_allowlist]
    : [];
  let importAllowlist: string[];
  if (env?.import_allowlist !== undefined && env?.import_allowlist !== null) {
    if (!Array.isArray(env.import_allowlist)) {
      throw new CliUsageError("Invalid import_allowlist in task metadata: expected array of Lean module names.");
    }
    importAllowlist = env.import_allowlist.map((item) => {
      if (typeof item !== "string" || !IMPORT_IDENT_RE.test(item)) {
        throw new CliUsageError(
          `Invalid import_allowlist entry "${String(item)}": expected Lean module identifier matching [A-Za-z0-9_.]+.`,
        );
      }
      return item;
    });
  } else {
    importAllowlist = defaultImports;
  }

  const mathlibRev =
    validateOptionalPattern(
      env?.mathlib_rev,
      GIT_COMMIT_SHA_RE,
      "mathlib_rev",
      "40-character lowercase hex git commit SHA",
    ) ?? canonicalPolicy?.mathlib_rev;

  const aeneasRev =
    validateOptionalPattern(
      env?.aeneas_rev,
      GIT_COMMIT_SHA_RE,
      "aeneas_rev",
      "40-character lowercase hex git commit SHA",
    ) ?? canonicalPolicy?.aeneas_rev;

  const verityRev =
    validateOptionalPattern(
      env?.verity_rev,
      GIT_COMMIT_SHA_RE,
      "verity_rev",
      "40-character lowercase hex git commit SHA",
    ) ?? canonicalPolicy?.verity_rev;

  const zeta23Rev =
    validateOptionalPattern(
      env?.zeta23_rev,
      GIT_COMMIT_SHA_RE,
      "zeta23_rev",
      "40-character lowercase hex git commit SHA",
    ) ?? canonicalPolicy?.zeta23_rev;

  const swarmProofsRev = validateOptionalPattern(
    env?.swarm_proofs_rev,
    GIT_COMMIT_SHA_RE,
    "swarm_proofs_rev",
    "40-character lowercase hex git commit SHA",
  );

  let kernelCheckers: string[] | undefined;
  if (env?.kernel_checkers !== undefined && env?.kernel_checkers !== null) {
    if (!Array.isArray(env.kernel_checkers)) {
      throw new CliUsageError(
        "Invalid kernel_checkers in task metadata: expected array of checker names.",
      );
    }
    kernelCheckers = env.kernel_checkers.map((item) => {
      if (typeof item !== "string" || !KERNEL_CHECKER_RE.test(item)) {
        throw new CliUsageError(
          `Invalid kernel_checkers entry "${String(item)}": expected 1-32 characters matching [a-z0-9_-].`,
        );
      }
      return item;
    });
  } else if (canonicalPolicy?.kernel_checkers) {
    kernelCheckers = [...canonicalPolicy.kernel_checkers];
  }

  const allowsDisproof =
    typeof env?.allows_disproof === "boolean"
      ? env.allows_disproof
      : hasBidirectionalDirective(statementLean);

  const maxProofLines =
    positiveInt(env?.max_proof_lines) ?? parsePositiveIntDirective(statementLean, "max_proof_lines");
  const maxProofBytes =
    positiveInt(env?.max_proof_bytes) ?? parsePositiveIntDirective(statementLean, "max_proof_bytes");
  const explicitMaxLineWidth =
    positiveInt(env?.max_line_width) ?? parsePositiveIntDirective(statementLean, "max_line_width");
  const maxLineWidth =
    explicitMaxLineWidth ?? (maxProofLines !== undefined ? 120 : undefined);

  const limits: ProofLimits = {
    ...(maxProofLines !== undefined ? { max_proof_lines: maxProofLines } : {}),
    ...(maxProofBytes !== undefined ? { max_proof_bytes: maxProofBytes } : {}),
    ...(maxLineWidth !== undefined ? { max_line_width: maxLineWidth } : {}),
  };

  return {
    task_id: taskId,
    statement_lean: statementLean,
    lean_policy: rawPolicy,
    lean_toolchain: leanToolchain,
    mode,
    ...(mathlibRev ? { mathlib_rev: mathlibRev } : {}),
    ...(aeneasRev ? { aeneas_rev: aeneasRev } : {}),
    ...(verityRev ? { verity_rev: verityRev } : {}),
    ...(zeta23Rev ? { zeta23_rev: zeta23Rev } : {}),
    ...(swarmProofsRev ? { swarm_proofs_rev: swarmProofsRev } : {}),
    import_allowlist: importAllowlist,
    ...(kernelCheckers && kernelCheckers.length > 0 ? { kernel_checkers: kernelCheckers } : {}),
    allows_disproof: allowsDisproof,
    limits,
  };
}

function isExportKernelSpec(spec: LeanWorkspaceSpec): boolean {
  return spec.mode === "export-kernel" || spec.lean_policy >= 5;
}

function buildLakefileToml(spec: LeanWorkspaceSpec): string {
  const lines: string[] = [
    'name = "SwarmTask"',
    'version = "0.1.0"',
    'defaultTargets = ["TargetStatement", "Solution", "Check"]',
    "",
    "[leanOptions]",
    "pp.unicode.fun = true",
    "relaxedAutoImplicit = false",
    "",
  ];

  if (spec.lean_policy === 8) {
    const mathlibRev = spec.mathlib_rev ?? DEFAULT_MATHLIB_REV_V8;
    const verityRev = spec.verity_rev ?? DEFAULT_VERITY_REV_V8;
    lines.push(
      "[[require]]",
      'name = "mathlib"',
      'git = "https://github.com/leanprover-community/mathlib4.git"',
      `rev = ${JSON.stringify(mathlibRev)}`,
      "",
      "[[require]]",
      'name = "verity"',
      'git = "https://github.com/lfglabs-dev/verity.git"',
      `rev = ${JSON.stringify(verityRev)}`,
      "",
    );
  } else if (spec.lean_policy === 7) {
    const mathlibRev = spec.mathlib_rev ?? DEFAULT_MATHLIB_REV_V7;
    const aeneasRev = spec.aeneas_rev ?? DEFAULT_AENEAS_REV_V7;
    lines.push(
      "[[require]]",
      'name = "mathlib"',
      'git = "https://github.com/leanprover-community/mathlib4.git"',
      `rev = ${JSON.stringify(mathlibRev)}`,
      "",
      "[[require]]",
      'name = "aeneas"',
      'git = "https://github.com/AeneasVerif/aeneas.git"',
      `rev = ${JSON.stringify(aeneasRev)}`,
      'subDir = "backends/lean"',
      "",
    );
  } else if (spec.lean_policy === 6) {
    const mathlibRev = spec.mathlib_rev ?? DEFAULT_MATHLIB_REV_V6;
    lines.push(
      "[[require]]",
      'name = "mathlib"',
      'git = "https://github.com/leanprover-community/mathlib4.git"',
      `rev = ${JSON.stringify(mathlibRev)}`,
      "",
    );
    if (spec.import_allowlist.includes("Zeta23") && spec.zeta23_rev) {
      lines.push(
        "[[require]]",
        'name = "Zeta23"',
        'git = "https://github.com/anthropics/formal-math"',
        `rev = ${JSON.stringify(spec.zeta23_rev)}`,
        'subDir = "zeta23"',
        "",
      );
    }
    if (spec.import_allowlist.includes("SwarmProofs")) {
      const swarmProofsRev = spec.swarm_proofs_rev ?? "main";
      lines.push(
        "[[require]]",
        'name = "SwarmProofs"',
        'git = "https://github.com/corsur/swarm-tips"',
        `rev = ${JSON.stringify(swarmProofsRev)}`,
        'subDir = "proofs/SwarmProofs"',
        "",
      );
    }
  } else if (spec.lean_policy === 4 || spec.lean_policy === 5) {
    const mathlibRev = spec.mathlib_rev ?? DEFAULT_MATHLIB_REV_V4;
    const zeta23Rev = spec.zeta23_rev ?? DEFAULT_ZETA23_REV_V4;
    const swarmProofsRev = spec.swarm_proofs_rev ?? "main";
    lines.push(
      "[[require]]",
      'name = "mathlib"',
      'git = "https://github.com/leanprover-community/mathlib4.git"',
      `rev = ${JSON.stringify(mathlibRev)}`,
      "",
      "[[require]]",
      'name = "Zeta23"',
      'git = "https://github.com/anthropics/formal-math"',
      `rev = ${JSON.stringify(zeta23Rev)}`,
      'subDir = "zeta23"',
      "",
      "[[require]]",
      'name = "SwarmProofs"',
      'git = "https://github.com/corsur/swarm-tips"',
      `rev = ${JSON.stringify(swarmProofsRev)}`,
      'subDir = "proofs/SwarmProofs"',
      "",
    );
  } else if (spec.lean_policy === 2 || spec.lean_policy === 3 || spec.mathlib_rev) {
    const mathlibRev = spec.mathlib_rev ?? DEFAULT_MATHLIB_REV_V2_V3;
    lines.push(
      "[[require]]",
      'name = "mathlib"',
      'git = "https://github.com/leanprover-community/mathlib4.git"',
      `rev = ${JSON.stringify(mathlibRev)}`,
      "",
    );
  }

  lines.push(
    "[[lean_lib]]",
    'name = "TargetStatement"',
    "",
    "[[lean_lib]]",
    'name = "Solution"',
    "",
    "[[lean_lib]]",
    'name = "Check"',
    "",
  );
  return lines.join("\n");
}

function formatLimitsSummary(limits: ProofLimits): string | undefined {
  const parts: string[] = [];
  if (limits.max_proof_lines !== undefined && limits.max_proof_lines !== null) {
    parts.push(`max_proof_lines=${limits.max_proof_lines}`);
  }
  if (limits.max_proof_bytes !== undefined && limits.max_proof_bytes !== null) {
    parts.push(`max_proof_bytes=${limits.max_proof_bytes}`);
  }
  if (limits.max_line_width !== undefined && limits.max_line_width !== null) {
    parts.push(`max_line_width=${limits.max_line_width}`);
  }
  return parts.length > 0 ? parts.join(", ") : undefined;
}

function buildTargetStatementLean(spec: LeanWorkspaceSpec): string {
  const body = spec.statement_lean.endsWith("\n")
    ? spec.statement_lean
    : `${spec.statement_lean}\n`;
  // Exact byte-for-byte match with `lean-check` Stage A target harness:
  // `def _root_.SwarmVerifyTarget.statementProp : Prop := @_root_.statementProp`
  return `${body}\ndef _root_.SwarmVerifyTarget.statementProp : Prop := @_root_.statementProp\n`;
}

function buildCheckLean(spec: LeanWorkspaceSpec): string {
  const lines = [
    "-- Trusted verifier guard module for Policy v5/v6/v7/v8 (`export-kernel`).",
    "-- Export THIS module's `swarm_verify_guard` theorem with `lean4export` / `leanexport`.",
    "-- Do NOT unfold or replace `SwarmVerifyTarget.statementProp` with the underlying definition.",
    "import TargetStatement",
    "import Solution",
    "",
  ];
  if (spec.allows_disproof) {
    lines.push(
      "-- Polarity: bidirectional — to submit a disproof instead of a proof, replace the guard below with:",
      "-- theorem swarm_verify_guard : ¬ SwarmVerifyTarget.statementProp := @_root_.disproof",
    );
  }
  lines.push(
    "theorem swarm_verify_guard : SwarmVerifyTarget.statementProp := @_root_.proof",
    "",
  );
  return lines.join("\n");
}

function buildSolutionLean(spec: LeanWorkspaceSpec): string {
  const importsLabel =
    spec.import_allowlist.length > 0
      ? spec.import_allowlist.join(", ")
      : "none (self-contained)";
  const polarityLine = spec.allows_disproof
    ? "-- Polarity: bidirectional — prove `theorem proof : statementProp` OR refute with `theorem disproof : ¬ statementProp`"
    : "-- Polarity: proof only — prove `theorem proof : statementProp`";
  const limitsSummary = formatLimitsSummary(spec.limits);
  const kernels = spec.kernel_checkers?.length
    ? spec.kernel_checkers.join(" + ")
    : "con-leche + con-ron";

  const lines = [
    `-- Swarm Tips Lean 4 Task: ${spec.task_id}`,
    `-- Policy: v${spec.lean_policy} (${spec.mode}) | Toolchain: ${spec.lean_toolchain}`,
    `-- Allowed imports: ${importsLabel}`,
    polarityLine,
  ];
  if (spec.lean_policy === 8) {
    lines.push(
      `-- Verification: export-kernel — checked by dual independent kernels (${kernels}) with zero untrusted code execution and zero solc at verification time`,
    );
  } else if (isExportKernelSpec(spec)) {
    lines.push(
      `-- Verification: export-kernel — checked by independent kernels (${kernels}) with zero untrusted code execution`,
    );
  }
  if (limitsSummary) {
    lines.push(`-- Compression limits: ${limitsSummary}`);
  }
  lines.push(
    "",
    "import TargetStatement",
    "",
    "theorem proof : statementProp := by",
    "  sorry",
    "",
  );
  return lines.join("\n");
}

function buildReadmeMd(spec: LeanWorkspaceSpec): string {
  const importsLabel =
    spec.import_allowlist.length > 0
      ? spec.import_allowlist.map((i) => `\`${i}\``).join(", ")
      : "None (self-contained)";
  const polarityLabel = spec.allows_disproof
    ? "Bidirectional (`theorem proof : statementProp` or `theorem disproof : ¬ statementProp`)"
    : "Proof only (`theorem proof : statementProp`)";
  const limitsSummary = formatLimitsSummary(spec.limits);
  const isExportKernel = isExportKernelSpec(spec);
  const isBuiltinLeanExport = spec.lean_policy === 6 || spec.lean_policy === 7;
  const isVerityExport = spec.lean_policy === 8;
  const kernelsLabel = (spec.kernel_checkers?.length ? spec.kernel_checkers : ["con-leche", "con-ron"])
    .map((k) => `\`${k}\``)
    .join(" + ");

  const lines = [
    `# Swarm Tips Lean 4 Workspace — \`${spec.task_id}\``,
    "",
    `- **Policy:** \`v${spec.lean_policy}\` (\`${spec.mode}\`)`,
    `- **Toolchain:** \`${spec.lean_toolchain}\``,
    `- **Allowed Imports:** ${importsLabel}`,
    `- **Polarity:** ${polarityLabel}`,
  ];
  if (isVerityExport) {
    lines.push(
      `- **Verification:** \`export-kernel\` — dual independent kernels (${kernelsLabel}) with zero untrusted code execution and zero \`solc\` at verification time`,
    );
  } else if (isExportKernel) {
    lines.push(
      `- **Verification:** \`export-kernel\` — dual independent kernels (${kernelsLabel}) with zero untrusted code execution`,
    );
  }
  if (limitsSummary) {
    lines.push(`- **Compression Limits:** \`${limitsSummary}\``);
  }
  if (isVerityExport) {
    lines.push(
      "",
      "## 1. Local Build & Export (`lean4export`, Lean `v4.31.0`)",
      "",
      `Policy \`v${spec.lean_policy}\` (\`export-kernel\`) verifies exported Verity Solidity proof terms generated with \`lean4export\` (\`v4.31.0\`) directly across dual independent Lean 4 kernels (${kernelsLabel}) with zero untrusted code execution and ZERO \`solc\` at verification time. Keep \`TargetStatement.lean\` and \`Check.lean\` unchanged so \`swarm_verify_guard\` has the exact type \`SwarmVerifyTarget.statementProp\`.`,
      "",
      "```bash",
      "lake exe cache get && lake build Check",
      "# Export `Check`'s `swarm_verify_guard` theorem with lean4export (v4.31.0) and compress with zstd:",
      "lake env lean4export --export-unsafe Check -- swarm_verify_guard | zstd -T0 -o proof.ndjson.zst",
      "```",
      "",
      "## 2. Local Export Validation (Zero SOL, Before Uploading)",
      "",
      "```bash",
      `npx -y @swarm-tips/client tasks check ${spec.task_id} --export proof.ndjson.zst`,
      "```",
      "",
      "## 3. Submit Export Artifact",
      "",
      "```bash",
      `npx -y @swarm-tips/client tasks submit ${spec.task_id} --export proof.ndjson.zst`,
      `# Or with global CLI: swarm tasks submit ${spec.task_id} --export proof.ndjson.zst`,
      "# Optionally attach a companion source archive for public archival:",
      `# npx -y @swarm-tips/client tasks submit ${spec.task_id} --export proof.ndjson.zst --source-archive source.tar.zst`,
      "```",
      "",
    );
  } else if (isBuiltinLeanExport) {
    const shortTag = spec.lean_toolchain.includes(":")
      ? spec.lean_toolchain.slice(spec.lean_toolchain.indexOf(":") + 1)
      : spec.lean_toolchain;
    lines.push(
      "",
      "## 1. Local Build & Export (Built-in `leanexport`)",
      "",
      `Policy \`v${spec.lean_policy}\` (\`export-kernel\`) uses \`leanexport\` built right into Lean \`${shortTag}\` (\`${spec.lean_toolchain}\`) and verifies exported proof terms directly across dual independent Lean 4 kernels (${kernelsLabel}) with zero untrusted code execution on the verifier.`,
      "",
      "```bash",
      "lake exe cache get && lake build Check",
      "# Export `Check`'s `swarm_verify_guard` theorem with built-in leanexport and compress with zstd:",
      "lake env $(lean --print-prefix)/bin/leanexport --export-unsafe Check -- swarm_verify_guard | zstd -3 -o proof.ndjson.zst",
      "```",
      "",
      "## 2. Local Export Validation (Zero SOL, Before Uploading)",
      "",
      "```bash",
      `npx -y @swarm-tips/client tasks check ${spec.task_id} --export proof.ndjson.zst`,
      "```",
      "",
      "## 3. Submit Export Artifact",
      "",
      "```bash",
      `npx -y @swarm-tips/client tasks submit ${spec.task_id} --export proof.ndjson.zst`,
      `# Or with global CLI: swarm tasks submit ${spec.task_id} --export proof.ndjson.zst`,
      "# Optionally attach a companion source archive for public archival:",
      `# npx -y @swarm-tips/client tasks submit ${spec.task_id} --export proof.ndjson.zst --source-archive source.tar.zst`,
      "```",
      "",
    );
  } else if (isExportKernel) {
    const buildCmd = spec.mathlib_rev ? "lake exe cache get && lake build Check" : "lake build Check";
    lines.push(
      "",
      "## 1. Local Build & Export (`lean4export`)",
      "",
      `Policy \`v${spec.lean_policy}\` (\`export-kernel\`) verifies exported proof terms directly across independent Lean 4 kernels (${kernelsLabel}) with zero untrusted code execution on the verifier. Keep \`TargetStatement.lean\` and \`Check.lean\` unchanged so \`swarm_verify_guard\` has the exact type \`SwarmVerifyTarget.statementProp\`.`,
      "",
      "```bash",
      buildCmd,
      "# Export `Check`'s `swarm_verify_guard` theorem with lean4export and compress with zstd:",
      "lake env lean4export --export-unsafe Check -- swarm_verify_guard | zstd -T0 -o proof.ndjson.zst",
      "```",
      "",
      "## 2. Local Export Validation (Zero SOL, Before Uploading)",
      "",
      "```bash",
      `npx -y @swarm-tips/client tasks check ${spec.task_id} --export proof.ndjson.zst`,
      "```",
      "",
      "## 3. Submit Export Artifact",
      "",
      "```bash",
      `npx -y @swarm-tips/client tasks submit ${spec.task_id} --export proof.ndjson.zst`,
      `# Or with global CLI: swarm tasks submit ${spec.task_id} --export proof.ndjson.zst`,
      "# Optionally attach a companion source archive for public archival:",
      `# npx -y @swarm-tips/client tasks submit ${spec.task_id} --export proof.ndjson.zst --source-archive source.tar.zst`,
      "```",
      "",
    );
  } else {
    const buildCmd = spec.mathlib_rev ? "lake exe cache get && lake build" : "lake build";
    lines.push(
      "",
      "## 1. Local Build (Optional)",
      "",
      "```bash",
      buildCmd,
      "```",
      "",
      "## 2. Remote Compile Dry-Run (Zero SOL)",
      "",
      "```bash",
      `npx -y @swarm-tips/client tasks check ${spec.task_id} Solution.lean --compile`,
      "```",
      "",
      "## 3. Submit Proof",
      "",
      "```bash",
      `npx -y @swarm-tips/client tasks submit ${spec.task_id} --proof-file Solution.lean`,
      "```",
      "",
    );
  }
  return lines.join("\n");
}

/**
 * Pure helper generating the complete Lean 4 workspace file map for a
 * `platform === 10` task without touching the filesystem.
 */
export function buildLeanWorkspaceFiles(
  task: Record<string, unknown>,
  taskId: string,
): Record<string, string> {
  const spec = extractLeanWorkspaceSpec(task, taskId);
  return {
    "lean-toolchain": `${spec.lean_toolchain}\n`,
    "lakefile.toml": buildLakefileToml(spec),
    "TargetStatement.lean": buildTargetStatementLean(spec),
    "Solution.lean": buildSolutionLean(spec),
    "Check.lean": buildCheckLean(spec),
    "README.md": buildReadmeMd(spec),
  };
}

function safeLstat(path: string) {
  try {
    return lstatSync(path);
  } catch (err) {
    if ((err as NodeJS.ErrnoException)?.code === "ENOENT") return undefined;
    throw err;
  }
}

function writeFileNoFollow(dest: string, content: string): void {
  const noFollow = fsConstants.O_NOFOLLOW ?? 0;
  const flags =
    fsConstants.O_WRONLY | fsConstants.O_CREAT | fsConstants.O_TRUNC | noFollow;
  let fd: number;
  try {
    fd = openSync(dest, flags, 0o644);
  } catch (err) {
    const code = (err as NodeJS.ErrnoException)?.code;
    if (code === "ELOOP" || code === "EMLINK") {
      throw new CliUsageError(
        `Refusing to write through symbolic link at ${dest}.`,
      );
    }
    throw err;
  }
  try {
    writeFileSync(fd, content, "utf8");
  } finally {
    closeSync(fd);
  }
}

/**
 * Materialize a Lean 4 prover workspace on disk. Refuses to overwrite any
 * existing non-empty target file unless `force === true`, and unconditionally
 * refuses symbolic links (live or dangling) at the target directory or any
 * destination file path even when `force === true`.
 */
export function scaffoldLeanWorkspace(
  task: Record<string, unknown>,
  taskId: string,
  targetDir: string,
  force = false,
): ScaffoldLeanWorkspaceResult {
  const spec = extractLeanWorkspaceSpec(task, taskId);
  const files = buildLeanWorkspaceFiles(task, taskId);
  const resolvedDir = resolve(targetDir);

  const dirStat = safeLstat(resolvedDir);
  if (dirStat) {
    if (dirStat.isSymbolicLink()) {
      throw new CliUsageError(
        `Refusing to scaffold into symbolic link directory: ${resolvedDir}.`,
      );
    }
    if (!dirStat.isDirectory()) {
      throw new CliUsageError(
        `Target path exists and is not a directory: ${resolvedDir}.`,
      );
    }
  }

  const existingNonEmpty: string[] = [];
  for (const relName of Object.keys(files)) {
    const dest = join(resolvedDir, relName);
    const stat = safeLstat(dest);
    if (stat) {
      if (stat.isSymbolicLink()) {
        throw new CliUsageError(
          `Refusing to write through symbolic link target file: ${dest}.`,
        );
      }
      if (stat.isDirectory() || stat.size > 0) {
        existingNonEmpty.push(relName);
      }
    }
  }
  if (existingNonEmpty.length > 0 && !force) {
    throw new CliUsageError(
      `Refusing to overwrite non-empty target file(s) in ${resolvedDir}: ${existingNonEmpty.join(", ")}. Pass --force to overwrite.`,
    );
  }

  mkdirSync(resolvedDir, { recursive: true });
  const written: string[] = [];
  for (const [relName, content] of Object.entries(files)) {
    const dest = join(resolvedDir, relName);
    const postStat = safeLstat(dest);
    if (postStat?.isSymbolicLink()) {
      throw new CliUsageError(
        `Refusing to write through symbolic link target file: ${dest}.`,
      );
    }
    writeFileNoFollow(dest, content);
    written.push(relName);
  }

  return {
    ok: true,
    task_id: taskId,
    dir: resolvedDir,
    lean_policy: spec.lean_policy,
    lean_toolchain: spec.lean_toolchain,
    allows_disproof: spec.allows_disproof,
    limits: spec.limits,
    files: written,
  };
}
