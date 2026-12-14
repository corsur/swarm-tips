#!/usr/bin/env npx tsx
/**
 * Deterministic Bug-Report & Counterexample Triage CLI (`P2.1`)
 *
 * Verifies a Lean 4 counterexample / vacuity proof against `shillbot-lean-runner`
 * (`LEAN_RUNNER_URL/check`) using canonical policy metadata from
 * `policies/lean-attester-policy-v{1..8}.json`, and outputs the canonical
 * `shillbot_admin record-bounty` dry-run CLI command to record a verified
 * `bug_bounty` EigenTrust edge via the fixed-destination OIDC GCP Workflow.
 *
 * Usage:
 *   LEAN_RUNNER_URL=https://... LEAN_RUNNER_AUTH_TOKEN=... \
 *     npx tsx scripts/triage-bug-report.ts \
 *       --statement-file=<stmt.lean> \
 *       --proof-file=<proof.lean> \
 *       --policy=<1..8> \
 *       [--reporter=<wallet>] \
 *       [--finding-id=<id>] \
 *       [--report-id=<id>] \
 *       [--patch-commit=<40-hex-sha>] \
 *       [--disclosure-channel=<mcp_bug_report|gh_pvr>]
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const MIN_LEAN_POLICY = 1;
export const MAX_LEAN_POLICY = 8;
const MAX_CHECK_BUILD_SECS = 900;
const MAX_CHECK_BUILD_MEM_MB = 16_384;

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const POLICIES_DIR = path.resolve(SCRIPT_DIR, "../policies");

export interface LeanPolicySpec {
  version: number;
  mode: string;
  statement_def?: string;
  entry_theorem?: string;
  axiom_allowlist?: string[];
  import_allowlist?: string[];
  max_build_secs?: number;
  max_build_mem_mb?: number;
}

export interface LeanRunnerVerdict {
  ok: boolean;
  verified: boolean;
  verdict?: string;
  resolution_direction?: string;
  axioms?: string[];
  diagnostic?: string;
}

export interface VerifyAgainstLeanRunnerOptions {
  runnerUrl?: string;
  authToken?: string;
  fetchImpl?: typeof fetch;
  policiesDir?: string;
}

export interface ShillbotAdminCommandInput {
  reporterWallet: string;
  patchCommit: string;
  severity: "low" | "medium" | "high" | "critical";
  findingId: string;
  disclosureChannel?: "mcp_bug_report" | "gh_pvr";
  scope?: "prod_code" | "example" | "doc";
  reportId?: string;
}

export interface ParsedTriageArgs {
  statementFile?: string;
  proofFile?: string;
  policy?: number;
  reporterWallet: string;
  findingId: string;
  reportId?: string;
  patchCommit: string;
  disclosureChannel: "mcp_bug_report" | "gh_pvr";
}

export function extractLeanBlocks(body: string): string[] {
  const blocks: string[] = [];
  const regex = /```(?:lean4?|)\s*\n([\s\S]*?)```/g;
  let match: RegExpExecArray | null;
  while ((match = regex.exec(body)) !== null) {
    const code = match[1].trim();
    if (
      code.includes("theorem ") ||
      code.includes("lemma ") ||
      code.includes("def ") ||
      code.includes("statementProp")
    ) {
      blocks.push(code);
    }
  }
  return blocks;
}

export function parsePolicyVersion(raw: string | number | undefined): number {
  if (raw === undefined || raw === "") {
    throw new Error(
      `--policy is required and must be an integer in ${MIN_LEAN_POLICY}..=${MAX_LEAN_POLICY}`
    );
  }
  const str = String(raw).trim();
  if (!/^\d+$/.test(str)) {
    throw new Error(
      `Invalid --policy="${str}": expected integer in ${MIN_LEAN_POLICY}..=${MAX_LEAN_POLICY}`
    );
  }
  const parsed = Number(str);
  if (
    !Number.isSafeInteger(parsed) ||
    parsed < MIN_LEAN_POLICY ||
    parsed > MAX_LEAN_POLICY
  ) {
    throw new Error(
      `Invalid --policy=${parsed}: must be in ${MIN_LEAN_POLICY}..=${MAX_LEAN_POLICY}`
    );
  }
  return parsed;
}

export function loadPolicySpec(
  policyVersion: number,
  policiesDir = POLICIES_DIR
): LeanPolicySpec {
  const valid = parsePolicyVersion(policyVersion);
  const policyPath = path.join(
    policiesDir,
    `lean-attester-policy-v${valid}.json`
  );
  if (!fs.existsSync(policyPath)) {
    throw new Error(`Policy file not found: ${policyPath}`);
  }
  return JSON.parse(fs.readFileSync(policyPath, "utf8")) as LeanPolicySpec;
}

function mapPolicyModeToCheckMode(mode: string): string {
  switch (mode) {
    case "self-contained":
    case "self_contained":
      return "self_contained";
    case "mathlib":
      return "mathlib";
    case "composable":
      return "composable";
    case "lake-project":
    case "lake_project":
      return "lake_project";
    case "export-kernel":
    case "export_kernel":
      return "export_kernel";
    default:
      throw new Error(`Unsupported Lean policy mode "${mode}"`);
  }
}

export function resolveRunnerAuthToken(
  explicit?: string,
  env: NodeJS.ProcessEnv = process.env
): string {
  return (
    explicit?.trim() ||
    env.LEAN_RUNNER_AUTH_TOKEN?.trim() ||
    env.RUNNER_ID_TOKEN?.trim() ||
    ""
  );
}

export async function verifyAgainstLeanRunner(
  statementLean: string,
  proofLean: string,
  policyVersion: number,
  options: VerifyAgainstLeanRunnerOptions = {}
): Promise<LeanRunnerVerdict> {
  const validPolicy = parsePolicyVersion(policyVersion);
  const runnerUrl = (
    options.runnerUrl ??
    process.env.LEAN_RUNNER_URL ??
    ""
  ).trim();
  if (!runnerUrl) {
    return {
      ok: false,
      verified: false,
      diagnostic:
        "LEAN_RUNNER_URL not set; skipped remote runner call (local syntax check only).",
    };
  }
  const authToken = resolveRunnerAuthToken(options.authToken);
  if (!authToken) {
    throw new Error(
      "LEAN_RUNNER_AUTH_TOKEN (or RUNNER_ID_TOKEN) is required when calling LEAN_RUNNER_URL/check"
    );
  }

  const policy = loadPolicySpec(validPolicy, options.policiesDir);
  const fetchImpl = options.fetchImpl ?? fetch;
  const payload = {
    statement: statementLean,
    proof: proofLean,
    statement_def: policy.statement_def ?? "statementProp",
    entry_theorem: policy.entry_theorem ?? "proof",
    axiom_allowlist: policy.axiom_allowlist ?? [
      "propext",
      "Classical.choice",
      "Quot.sound",
    ],
    mode: mapPolicyModeToCheckMode(policy.mode),
    import_allowlist: policy.import_allowlist ?? [],
    max_build_secs: Math.min(
      policy.max_build_secs ?? 360,
      MAX_CHECK_BUILD_SECS
    ),
    max_build_mem_mb: Math.min(
      policy.max_build_mem_mb ?? 16_384,
      MAX_CHECK_BUILD_MEM_MB
    ),
  };

  const res = await fetchImpl(`${runnerUrl.replace(/\/$/, "")}/check`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Authorization: `Bearer ${authToken}`,
    },
    body: JSON.stringify(payload),
  });
  const json = (await res.json()) as Record<string, unknown>;
  const verdict = typeof json.verdict === "string" ? json.verdict : undefined;
  const verified =
    typeof json.verified === "boolean" ? json.verified : verdict === "pass";
  const detail =
    typeof json.detail === "string"
      ? json.detail
      : typeof json.diagnostic === "string"
      ? json.diagnostic
      : typeof json.error === "string"
      ? json.error
      : undefined;
  const isDisproof =
    json.resolution_direction === "disproved" ||
    Boolean(json.is_disproof) ||
    /\btheorem\s+disproof\b/.test(proofLean);

  return {
    ok: res.ok,
    verified,
    verdict,
    resolution_direction:
      typeof json.resolution_direction === "string"
        ? json.resolution_direction
        : verified
        ? isDisproof
          ? "disproved"
          : "proved"
        : undefined,
    axioms: Array.isArray(json.axioms) ? (json.axioms as string[]) : undefined,
    diagnostic: detail,
  };
}

function shellQuote(arg: string): string {
  return `'${arg.replace(/'/g, `'\\''`)}'`;
}

export function buildShillbotAdminCommand(
  input: ShillbotAdminCommandInput
): string {
  const args = [
    "cargo",
    "run",
    "-p",
    "shillbot-api",
    "--bin",
    "shillbot_admin",
    "--",
    "record-bounty",
    "--to-wallet",
    input.reporterWallet,
    "--patch-commit",
    input.patchCommit,
    "--scope",
    input.scope ?? "prod_code",
    "--severity",
    input.severity,
    "--finding-id",
    input.findingId,
    "--disclosure-channel",
    input.disclosureChannel ?? "mcp_bug_report",
  ];
  if (input.reportId) {
    args.push("--report-id", input.reportId);
  }
  args.push("--dry-run");
  return args
    .map((token) =>
      /^[A-Za-z0-9_./:-]+$/.test(token) ? token : shellQuote(token)
    )
    .join(" ");
}

export function parseCliArgs(
  argv: readonly string[],
  env: NodeJS.ProcessEnv = process.env
): ParsedTriageArgs {
  let statementFile: string | undefined;
  let proofFile: string | undefined;
  let policyRaw: string | undefined;
  let reporterWallet = "<REPORTER_WALLET>";
  let findingId = "<FINDING_ID>";
  let reportId: string | undefined;
  let patchCommit = env.COMMIT_SHA ?? "<40_HEX_PATCH_COMMIT_SHA>";
  let disclosureChannel: "mcp_bug_report" | "gh_pvr" = "mcp_bug_report";

  for (const arg of argv) {
    if (arg.startsWith("--statement-file=")) {
      statementFile = arg.slice("--statement-file=".length);
    } else if (arg.startsWith("--proof-file=")) {
      proofFile = arg.slice("--proof-file=".length);
    } else if (arg.startsWith("--policy=")) {
      policyRaw = arg.slice("--policy=".length);
    } else if (arg.startsWith("--reporter=")) {
      reporterWallet = arg.slice("--reporter=".length);
    } else if (arg.startsWith("--finding-id=")) {
      findingId = arg.slice("--finding-id=".length);
    } else if (arg.startsWith("--report-id=")) {
      reportId = arg.slice("--report-id=".length);
    } else if (arg.startsWith("--patch-commit=")) {
      patchCommit = arg.slice("--patch-commit=".length);
    } else if (arg.startsWith("--disclosure-channel=")) {
      const val = arg.slice("--disclosure-channel=".length).trim();
      if (val !== "mcp_bug_report" && val !== "gh_pvr") {
        throw new Error(
          `Invalid --disclosure-channel="${val}": expected mcp_bug_report or gh_pvr`
        );
      }
      disclosureChannel = val;
    } else {
      throw new Error(`Unknown or unsupported flag: ${arg}`);
    }
  }

  return {
    statementFile,
    proofFile,
    policy: policyRaw !== undefined ? parsePolicyVersion(policyRaw) : undefined,
    reporterWallet,
    findingId,
    reportId,
    patchCommit,
    disclosureChannel,
  };
}

async function main() {
  const parsed = parseCliArgs(process.argv.slice(2));

  if (parsed.statementFile && parsed.proofFile) {
    const policy = parsePolicyVersion(parsed.policy);
    const statementLean = fs.readFileSync(parsed.statementFile, "utf8");
    const proofLean = fs.readFileSync(parsed.proofFile, "utf8");
    const verdict = await verifyAgainstLeanRunner(
      statementLean,
      proofLean,
      policy
    );
    const severity =
      verdict.resolution_direction === "disproved" ? "high" : "medium";
    const adminCmd = buildShillbotAdminCommand({
      reporterWallet: parsed.reporterWallet,
      patchCommit: parsed.patchCommit,
      severity,
      findingId: parsed.findingId,
      disclosureChannel: parsed.disclosureChannel,
      reportId: parsed.reportId,
    });
    console.log("=== Lean 4 Bug-Report / Counterexample Triage ===");
    console.log(JSON.stringify(verdict, null, 2));
    console.log(
      "\nCanonical shillbot_admin dry-run command (replace --dry-run with --execute after review):"
    );
    console.log(adminCmd);
    return;
  }

  console.log(
    JSON.stringify(
      {
        script: "scripts/triage-bug-report.ts",
        lean_runner_url: process.env.LEAN_RUNNER_URL || "(unset)",
        usage:
          "npx tsx scripts/triage-bug-report.ts --statement-file=<stmt.lean> --proof-file=<proof.lean> --policy=<1..8> [--reporter=<wallet>] [--finding-id=<id>] [--report-id=<id>] [--patch-commit=<40-hex-sha>] [--disclosure-channel=<mcp_bug_report|gh_pvr>]",
      },
      null,
      2
    )
  );
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href
) {
  main().catch((err) => {
    console.error(err);
    process.exit(1);
  });
}
