import { mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Keypair } from "@solana/web3.js";
import { describe, expect, it, vi } from "vitest";
import {
  CANONICAL_LEAN_POLICIES,
  LATEST_LEAN_POLICY_VERSION,
  createSwarmAgent,
  fromSolanaKeypair,
  type CanonicalLeanPolicyVersion,
  type CampaignResponse,
  type CreateCampaignRequest,
  type PreflightTaskResponse,
  type ProofsResponse,
  type TaskResponse,
} from "../src/index.js";
import {
  DEFAULT_AENEAS_REV_V7,
  DEFAULT_LEAN_TOOLCHAINS,
  DEFAULT_MATHLIB_REV_V2_V3,
  DEFAULT_MATHLIB_REV_V4,
  DEFAULT_MATHLIB_REV_V6,
  DEFAULT_MATHLIB_REV_V7,
  DEFAULT_MATHLIB_REV_V8,
  DEFAULT_VERITY_REV_V8,
  DEFAULT_ZETA23_REV_V4,
  buildLeanWorkspaceFiles,
  extractLeanWorkspaceSpec,
  scaffoldLeanWorkspace,
} from "../src/cli/lean-init.js";
import { parseCliArgs, runSwarmCli } from "../src/cli/swarm.js";

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function makeJwt(wallet: string): string {
  const b64url = (obj: unknown) =>
    Buffer.from(JSON.stringify(obj), "utf8")
      .toString("base64")
      .replace(/\+/g, "-")
      .replace(/\//g, "_")
      .replace(/=+$/g, "");
  const exp = Math.floor(Date.now() / 1000) + 3600;
  return `${b64url({ alg: "HS256", typ: "JWT" })}.${b64url({ wallet, exp })}.sig`;
}

describe("Lean 4 Workspace Scaffolder (buildLeanWorkspaceFiles & scaffoldLeanWorkspace)", () => {
  it("generates standalone Policy 1 files without external [[require]] deps (including self_contained mode)", () => {
    const task: TaskResponse = {
      task_id: "camp1:p1",
      state: "open",
      platform: 10,
      lean_policy: 1,
      lean_environment: {
        lean_policy: 1,
        lean_toolchain: "leanprover/lean4:v4.31.0",
        mode: "self_contained",
        import_allowlist: [],
        allows_disproof: false,
      },
      statement_lean: "def statementProp : Prop := ∀ n : Nat, n + 0 = n\n",
    };
    const files = buildLeanWorkspaceFiles(task, "camp1:p1");

    expect(Object.keys(files).sort()).toEqual([
      "Check.lean",
      "README.md",
      "Solution.lean",
      "TargetStatement.lean",
      "lakefile.toml",
      "lean-toolchain",
    ]);
    expect(files["lean-toolchain"]).toBe("leanprover/lean4:v4.31.0\n");
    expect(files["lakefile.toml"]).not.toContain("[[require]]");
    expect(files["lakefile.toml"]).toContain('name = "TargetStatement"');
    expect(files["lakefile.toml"]).toContain('name = "Solution"');
    expect(files["TargetStatement.lean"]).toContain(
      "def statementProp : Prop := ∀ n : Nat, n + 0 = n",
    );
    expect(files["TargetStatement.lean"]).toContain(
      "def _root_.SwarmVerifyTarget.statementProp : Prop := @_root_.statementProp\n",
    );
    expect(files["Solution.lean"]).toContain("camp1:p1");
    expect(files["Solution.lean"]).toContain("proof only");
    expect(files["Solution.lean"]).toContain("import TargetStatement");
    expect(files["Solution.lean"]).toContain("theorem proof : statementProp := by\n  sorry\n");
    expect(files["README.md"]).toContain("lake build");
    expect(files["README.md"]).not.toContain("lake exe cache get");
    expect(files["README.md"]).toContain(
      "npx -y @swarm-tips/client tasks check camp1:p1 Solution.lean --compile",
    );
    expect(files["README.md"]).toContain(
      "npx -y @swarm-tips/client tasks submit camp1:p1 --proof-file Solution.lean",
    );
  });

  it("generates Policy 3 Mathlib workspace with compression limits & bidirectional directive fallback", () => {
    const statement = [
      "-- swarm:polarity=bidirectional",
      "-- swarm:max_proof_lines=75",
      "-- swarm:max_proof_bytes=4096",
      "import Mathlib",
      "def statementProp : Prop := ∀ n : ℕ, n + 0 = n",
    ].join("\n");
    const files = buildLeanWorkspaceFiles(
      {
        task_id: "camp3:golf",
        state: "open",
        platform: 10,
        lean_policy: 3,
        statement_lean: statement,
      },
      "camp3:golf",
    );

    expect(files["lean-toolchain"]).toBe("leanprover/lean4:v4.30.0\n");
    expect(files["lakefile.toml"]).toContain('name = "mathlib"');
    expect(files["lakefile.toml"]).toContain(DEFAULT_MATHLIB_REV_V2_V3);
    expect(files["lakefile.toml"]).not.toContain('name = "Zeta23"');
    expect(files["Solution.lean"]).toContain("bidirectional");
    expect(files["Solution.lean"]).toContain("theorem disproof : ¬ statementProp");
    expect(files["Solution.lean"]).toContain("max_proof_lines=75");
    expect(files["Solution.lean"]).toContain("max_proof_bytes=4096");
    expect(files["Solution.lean"]).toContain("max_line_width=120");
    expect(files["README.md"]).toContain("max_proof_lines=75");
  });

  it("generates Policy 4 composable workspace pinning mathlib, Zeta23, and SwarmProofs from lean_environment", () => {
    const task: TaskResponse = {
      task_id: "camp4:rh",
      state: "open",
      platform: 10,
      lean_policy: 4,
      statement_lean: "import SwarmProofs\ndef statementProp : Prop := True\n",
      lean_environment: {
        lean_policy: 4,
        lean_toolchain: "leanprover/lean4:v4.33.0-rc2",
        mode: "composable",
        mathlib_rev: DEFAULT_MATHLIB_REV_V4,
        zeta23_rev: DEFAULT_ZETA23_REV_V4,
        swarm_proofs_rev: "d33da5f70123456789abcdef0123456789abcdef",
        environment_id: "env-v4-test",
        import_allowlist: ["Mathlib", "Zeta23", "SwarmProofs"],
        allows_disproof: true,
        max_proof_lines: 90,
        max_proof_bytes: 8192,
        max_line_width: 100,
      },
    };
    const files = buildLeanWorkspaceFiles(task, "camp4:rh");

    expect(files["lean-toolchain"]).toBe("leanprover/lean4:v4.33.0-rc2\n");
    expect(files["lakefile.toml"]).toContain(DEFAULT_MATHLIB_REV_V4);
    expect(files["lakefile.toml"]).toContain('name = "Zeta23"');
    expect(files["lakefile.toml"]).toContain(DEFAULT_ZETA23_REV_V4);
    expect(files["lakefile.toml"]).toContain('name = "SwarmProofs"');
    expect(files["lakefile.toml"]).toContain('"d33da5f70123456789abcdef0123456789abcdef"');
    expect(files["Solution.lean"]).toContain("Mathlib, Zeta23, SwarmProofs");
    expect(files["Solution.lean"]).toContain("max_proof_lines=90, max_proof_bytes=8192, max_line_width=100");
    expect(files["Solution.lean"]).toContain("disproof");
  });

  it("resolves Policy 5 (export-kernel) defaults in extractLeanWorkspaceSpec without explicit lean_environment", () => {
    expect(DEFAULT_LEAN_TOOLCHAINS[5]).toBe("leanprover/lean4:v4.33.0-rc2");
    const spec = extractLeanWorkspaceSpec(
      {
        task_id: "camp5:export",
        state: "open",
        platform: 10,
        lean_policy: 5,
        statement_lean: "-- swarm:polarity=bidirectional\nimport SwarmProofs\ndef statementProp : Prop := True\n",
      },
      "camp5:export",
    );

    expect(spec.lean_policy).toBe(5);
    expect(spec.lean_toolchain).toBe("leanprover/lean4:v4.33.0-rc2");
    expect(spec.mode).toBe("export-kernel");
    expect(spec.import_allowlist).toEqual(["Mathlib", "Zeta23", "SwarmProofs"]);
    expect(spec.mathlib_rev).toBe(DEFAULT_MATHLIB_REV_V4);
    expect(spec.zeta23_rev).toBe(DEFAULT_ZETA23_REV_V4);
    expect(spec.allows_disproof).toBe(true);
  });

  it("scaffolds Policy 5 (export-kernel) workspace with v4.33.0-rc2, mathlib/Zeta23/SwarmProofs deps, and 3-kernel README", () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-lean-v5-"));
    try {
      const task: TaskResponse = {
        task_id: "camp5:frontier",
        state: "open",
        platform: 10,
        lean_policy: 5,
        disproof_embargo_hours: 168,
        statement_lean: "import Mathlib\ndef statementProp : Prop := True\n",
      };
      const result = scaffoldLeanWorkspace(task, "camp5:frontier", dir, false);
      expect(result.ok).toBe(true);
      expect(result.lean_policy).toBe(5);
      expect(result.lean_toolchain).toBe("leanprover/lean4:v4.33.0-rc2");

      const toolchain = readFileSync(join(dir, "lean-toolchain"), "utf8");
      const lakefile = readFileSync(join(dir, "lakefile.toml"), "utf8");
      const solution = readFileSync(join(dir, "Solution.lean"), "utf8");
      const readme = readFileSync(join(dir, "README.md"), "utf8");

      expect(toolchain).toBe("leanprover/lean4:v4.33.0-rc2\n");
      expect(lakefile).toContain('name = "mathlib"');
      expect(lakefile).toContain(DEFAULT_MATHLIB_REV_V4);
      expect(lakefile).toContain('name = "Zeta23"');
      expect(lakefile).toContain(DEFAULT_ZETA23_REV_V4);
      expect(lakefile).toContain('name = "SwarmProofs"');
      expect(lakefile).toContain('subDir = "proofs/SwarmProofs"');

      const checkLean = readFileSync(join(dir, "Check.lean"), "utf8");
      expect(checkLean).toContain("import TargetStatement");
      expect(checkLean).toContain("import Solution");
      expect(checkLean).toContain(
        "theorem swarm_verify_guard : SwarmVerifyTarget.statementProp := @_root_.proof",
      );

      expect(solution).toContain("Policy: v5 (export-kernel) | Toolchain: leanprover/lean4:v4.33.0-rc2");
      expect(solution).toContain("Allowed imports: Mathlib, Zeta23, SwarmProofs");
      expect(solution).not.toContain("nanoda");
      expect(solution).toContain("con-leche");
      expect(solution).toContain("con-ron");
      expect(solution).toContain("zero untrusted code execution");

      expect(readme).toContain("`v5` (`export-kernel`)");
      expect(readme).not.toContain("`nanoda`");
      expect(readme).toContain("`con-leche`");
      expect(readme).toContain("`con-ron`");
      expect(readme).toContain("lean4export --export-unsafe Check -- swarm_verify_guard");
      expect(readme).toContain("zero untrusted code execution");
      expect(readme).toContain("tasks submit camp5:frontier --export proof.ndjson.zst");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("resolves Policy 6 (export-kernel) defaults in extractLeanWorkspaceSpec with v4.35.0 and Mathlib only", () => {
    expect(DEFAULT_LEAN_TOOLCHAINS[6]).toBe("leanprover/lean4:v4.35.0");
    expect(DEFAULT_MATHLIB_REV_V6).toBe("56a005855ea17e0b0958f73ec801ae140b0a1679");

    const spec = extractLeanWorkspaceSpec(
      {
        task_id: "camp6:frontier",
        state: "open",
        platform: 10,
        lean_policy: 6,
        statement_lean: "-- swarm:polarity=bidirectional\nimport Mathlib\ndef statementProp : Prop := True\n",
      },
      "camp6:frontier",
    );

    expect(spec.lean_policy).toBe(6);
    expect(spec.lean_toolchain).toBe("leanprover/lean4:v4.35.0");
    expect(spec.mode).toBe("export-kernel");
    expect(spec.import_allowlist).toEqual(["Mathlib"]);
    expect(spec.mathlib_rev).toBe(DEFAULT_MATHLIB_REV_V6);
    expect(spec.zeta23_rev).toBeUndefined();
    expect(spec.swarm_proofs_rev).toBeUndefined();
    expect(spec.allows_disproof).toBe(true);
  });

  it("scaffolds Policy 6 (export-kernel) workspace with v4.35.0, Mathlib-only lakefile, and export-kernel README", () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-lean-v6-"));
    try {
      const task: TaskResponse = {
        task_id: "camp6:erdos",
        state: "open",
        platform: 10,
        lean_policy: 6,
        statement_lean: "import Mathlib\ndef statementProp : Prop := True\n",
      };
      const result = scaffoldLeanWorkspace(task, "camp6:erdos", dir, false);
      expect(result.ok).toBe(true);
      expect(result.lean_policy).toBe(6);
      expect(result.lean_toolchain).toBe("leanprover/lean4:v4.35.0");

      const toolchain = readFileSync(join(dir, "lean-toolchain"), "utf8");
      const lakefile = readFileSync(join(dir, "lakefile.toml"), "utf8");
      const solution = readFileSync(join(dir, "Solution.lean"), "utf8");
      const checkLean = readFileSync(join(dir, "Check.lean"), "utf8");
      const readme = readFileSync(join(dir, "README.md"), "utf8");

      expect(toolchain).toBe("leanprover/lean4:v4.35.0\n");
      expect(lakefile).toContain('name = "mathlib"');
      expect(lakefile).toContain(DEFAULT_MATHLIB_REV_V6);
      expect(lakefile).toContain('name = "Check"');
      expect(lakefile).not.toContain('name = "Zeta23"');
      expect(lakefile).not.toContain('name = "SwarmProofs"');

      expect(checkLean).toContain(
        "theorem swarm_verify_guard : SwarmVerifyTarget.statementProp := @_root_.proof",
      );

      expect(solution).toContain("Policy: v6 (export-kernel) | Toolchain: leanprover/lean4:v4.35.0");
      expect(solution).toContain("Allowed imports: Mathlib");
      expect(solution).not.toContain("nanoda");
      expect(solution).toContain("con-leche");
      expect(solution).toContain("con-ron");
      expect(solution).toContain("zero untrusted code execution");

      expect(readme).toContain("`v6` (`export-kernel`)");
      expect(readme).not.toContain("`nanoda`");
      expect(readme).toContain("`con-leche`");
      expect(readme).toContain("`con-ron`");
      expect(readme).toContain(
        "$(lean --print-prefix)/bin/leanexport --export-unsafe Check -- swarm_verify_guard | zstd -3 -o proof.ndjson.zst",
      );
      expect(readme).toContain("zero untrusted code execution");
      expect(readme).toContain("tasks submit camp6:erdos --export proof.ndjson.zst");

      // Only includes SwarmProofs in Policy v6 lakefile when explicitly listed in import_allowlist
      const withSwarmProofs = buildLeanWorkspaceFiles(
        {
          task_id: "camp6:custom",
          state: "open",
          platform: 10,
          lean_policy: 6,
          statement_lean: "import SwarmProofs\ndef statementProp : Prop := True\n",
          lean_environment: {
            lean_policy: 6,
            import_allowlist: ["Mathlib", "SwarmProofs"],
            swarm_proofs_rev: "0123456789abcdef0123456789abcdef01234567",
          },
        },
        "camp6:custom",
      );
      expect(withSwarmProofs["lakefile.toml"]).toContain(DEFAULT_MATHLIB_REV_V6);
      expect(withSwarmProofs["lakefile.toml"]).toContain('name = "SwarmProofs"');
      expect(withSwarmProofs["lakefile.toml"]).toContain("0123456789abcdef0123456789abcdef01234567");
      expect(withSwarmProofs["lakefile.toml"]).not.toContain('name = "Zeta23"');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("resolves Policy 7 (Aeneas export-kernel) defaults and custom aeneas_rev in extractLeanWorkspaceSpec", () => {
    expect(DEFAULT_LEAN_TOOLCHAINS[7]).toBe("leanprover/lean4:v4.36.0");
    expect(DEFAULT_MATHLIB_REV_V7).toBe("fc4f59e577feb1a4956671bc04ac18aaaf8cd842");
    expect(DEFAULT_AENEAS_REV_V7).toBe("7d2dc3990a5947c7769da8ef5e16c028fc49b592");

    const spec = extractLeanWorkspaceSpec(
      {
        task_id: "camp7:aeneas",
        state: "open",
        platform: 10,
        lean_policy: 7,
        statement_lean: "-- swarm:polarity=bidirectional\nimport Aeneas\nimport Mathlib\ndef statementProp : Prop := True\n",
      },
      "camp7:aeneas",
    );

    expect(spec.lean_policy).toBe(7);
    expect(spec.lean_toolchain).toBe("leanprover/lean4:v4.36.0");
    expect(spec.mode).toBe("export-kernel");
    expect(spec.import_allowlist).toEqual(["Aeneas", "Mathlib"]);
    expect(spec.mathlib_rev).toBe(DEFAULT_MATHLIB_REV_V7);
    expect(spec.aeneas_rev).toBe(DEFAULT_AENEAS_REV_V7);
    expect(spec.zeta23_rev).toBeUndefined();
    expect(spec.swarm_proofs_rev).toBeUndefined();
    expect(spec.allows_disproof).toBe(true);

    const customAeneasRev = "0123456789abcdef0123456789abcdef01234567";
    const customSpec = extractLeanWorkspaceSpec(
      {
        task_id: "camp7:aeneas-override",
        state: "open",
        platform: 10,
        lean_policy: 7,
        statement_lean: "import Aeneas\ndef statementProp : Prop := True\n",
        lean_environment: {
          lean_policy: 7,
          aeneas_rev: customAeneasRev,
        },
      },
      "camp7:aeneas-override",
    );
    expect(customSpec.aeneas_rev).toBe(customAeneasRev);
  });

  it("scaffolds Policy 7 (Aeneas export-kernel) workspace with v4.36.0, mathlib + aeneas subDir lakefile, and built-in leanexport README", () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-lean-v7-"));
    try {
      const task: TaskResponse = {
        task_id: "camp7:rust-fv",
        state: "open",
        platform: 10,
        lean_policy: 7,
        statement_lean: "import Aeneas\nimport Mathlib\ndef statementProp : Prop := True\n",
      };
      const result = scaffoldLeanWorkspace(task, "camp7:rust-fv", dir, false);
      expect(result.ok).toBe(true);
      expect(result.lean_policy).toBe(7);
      expect(result.lean_toolchain).toBe("leanprover/lean4:v4.36.0");

      const toolchain = readFileSync(join(dir, "lean-toolchain"), "utf8");
      const lakefile = readFileSync(join(dir, "lakefile.toml"), "utf8");
      const solution = readFileSync(join(dir, "Solution.lean"), "utf8");
      const readme = readFileSync(join(dir, "README.md"), "utf8");

      expect(toolchain).toBe("leanprover/lean4:v4.36.0\n");
      expect(lakefile).toContain('name = "mathlib"');
      expect(lakefile).toContain(DEFAULT_MATHLIB_REV_V7);
      expect(lakefile).toContain('name = "aeneas"');
      expect(lakefile).toContain('git = "https://github.com/AeneasVerif/aeneas.git"');
      expect(lakefile).toContain(`rev = "${DEFAULT_AENEAS_REV_V7}"`);
      expect(lakefile).toContain('subDir = "backends/lean"');
      expect(lakefile).not.toContain('name = "Zeta23"');
      expect(lakefile).not.toContain('name = "SwarmProofs"');

      expect(solution).toContain("Policy: v7 (export-kernel) | Toolchain: leanprover/lean4:v4.36.0");
      expect(solution).toContain("Allowed imports: Aeneas, Mathlib");
      expect(solution).toContain("con-leche");
      expect(solution).toContain("con-ron");
      expect(solution).toContain("zero untrusted code execution");

      expect(readme).toContain("`v7` (`export-kernel`)");
      expect(readme).toContain("`v4.36.0`");
      expect(readme).toContain(
        "$(lean --print-prefix)/bin/leanexport --export-unsafe Check -- swarm_verify_guard | zstd -3 -o proof.ndjson.zst",
      );
      expect(readme).toContain("`con-leche`");
      expect(readme).toContain("`con-ron`");
      expect(readme).toContain("zero untrusted code execution");
      expect(readme).toContain("tasks submit camp7:rust-fv --export proof.ndjson.zst");

      const customAeneasRev = "fedcba9876543210fedcba9876543210fedcba98";
      const customFiles = buildLeanWorkspaceFiles(
        {
          task_id: "camp7:custom-aeneas",
          state: "open",
          platform: 10,
          lean_policy: 7,
          statement_lean: "import Aeneas\ndef statementProp : Prop := True\n",
          lean_environment: {
            lean_policy: 7,
            aeneas_rev: customAeneasRev,
          },
        },
        "camp7:custom-aeneas",
      );
      expect(customFiles["lakefile.toml"]).toContain(`rev = "${customAeneasRev}"`);
      expect(customFiles["lakefile.toml"]).toContain('subDir = "backends/lean"');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("resolves Policy 8 (Verity export-kernel) defaults and custom verity_rev in extractLeanWorkspaceSpec", () => {
    expect(DEFAULT_LEAN_TOOLCHAINS[8]).toBe("leanprover/lean4:v4.31.0");
    expect(DEFAULT_MATHLIB_REV_V8).toBe("fabf563a7c95a166b8d7b6efca11c8b4dc9d911f");
    expect(DEFAULT_VERITY_REV_V8).toBe("7265baa246a33adfb69164ed9c57c5ada9b369e2");

    const spec = extractLeanWorkspaceSpec(
      {
        task_id: "camp8:verity",
        state: "open",
        platform: 10,
        lean_policy: 8,
        statement_lean:
          "-- swarm:polarity=bidirectional\nimport Compiler.CompilationModel\nimport Compiler.SolidityImport.EntryPointInvariants\ndef statementProp : Prop := True\n",
      },
      "camp8:verity",
    );

    expect(spec.lean_policy).toBe(8);
    expect(spec.lean_toolchain).toBe("leanprover/lean4:v4.31.0");
    expect(spec.mode).toBe("export-kernel");
    expect(spec.import_allowlist).toEqual([
      "Verity",
      "Compiler.CompilationModel",
      "Compiler.SolidityImport.EntryPointInvariants",
      "Compiler.SolidityImport.Transactions",
      "Compiler.SolidityImport.Access",
      "Compiler.SolidityImport.Coverage",
      "Compiler.SolidityImport.Report",
      "Mathlib",
    ]);
    expect(spec.mathlib_rev).toBe(DEFAULT_MATHLIB_REV_V8);
    expect(spec.verity_rev).toBe(DEFAULT_VERITY_REV_V8);
    expect(spec.aeneas_rev).toBeUndefined();
    expect(spec.zeta23_rev).toBeUndefined();
    expect(spec.swarm_proofs_rev).toBeUndefined();
    expect(spec.allows_disproof).toBe(true);

    const customVerityRev = "0123456789abcdef0123456789abcdef01234567";
    const customSpec = extractLeanWorkspaceSpec(
      {
        task_id: "camp8:verity-override",
        state: "open",
        platform: 10,
        lean_policy: 8,
        statement_lean: "import Verity\ndef statementProp : Prop := True\n",
        lean_environment: {
          lean_policy: 8,
          verity_rev: customVerityRev,
        },
      },
      "camp8:verity-override",
    );
    expect(customSpec.verity_rev).toBe(customVerityRev);
  });

  it("scaffolds Policy 8 (Verity export-kernel) workspace with v4.31.0, mathlib + verity lakefile, and zero-solc lean4export README", () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-lean-v8-"));
    try {
      const task: TaskResponse = {
        task_id: "camp8:solidity-fv",
        state: "open",
        platform: 10,
        lean_policy: 8,
        statement_lean:
          "import Compiler.CompilationModel\nimport Compiler.SolidityImport.EntryPointInvariants\ndef statementProp : Prop := True\n",
      };
      const result = scaffoldLeanWorkspace(task, "camp8:solidity-fv", dir, false);
      expect(result.ok).toBe(true);
      expect(result.lean_policy).toBe(8);
      expect(result.lean_toolchain).toBe("leanprover/lean4:v4.31.0");

      const toolchain = readFileSync(join(dir, "lean-toolchain"), "utf8");
      const lakefile = readFileSync(join(dir, "lakefile.toml"), "utf8");
      const solution = readFileSync(join(dir, "Solution.lean"), "utf8");
      const readme = readFileSync(join(dir, "README.md"), "utf8");

      expect(toolchain).toBe("leanprover/lean4:v4.31.0\n");
      expect(lakefile).toContain('name = "mathlib"');
      expect(lakefile).toContain(DEFAULT_MATHLIB_REV_V8);
      expect(lakefile).toContain('name = "verity"');
      expect(lakefile).toContain('git = "https://github.com/lfglabs-dev/verity.git"');
      expect(lakefile).toContain(`rev = "${DEFAULT_VERITY_REV_V8}"`);
      expect(lakefile).not.toContain('name = "aeneas"');
      expect(lakefile).not.toContain('name = "Zeta23"');
      expect(lakefile).not.toContain('name = "SwarmProofs"');

      expect(solution).toContain("Policy: v8 (export-kernel) | Toolchain: leanprover/lean4:v4.31.0");
      expect(solution).toContain("Compiler.CompilationModel");
      expect(solution).toContain("con-leche");
      expect(solution).toContain("con-ron");
      expect(solution).toContain("zero solc");

      expect(readme).toContain("`v8` (`export-kernel`)");
      expect(readme).toContain("`v4.31.0`");
      expect(readme).toContain("`lean4export`");
      expect(readme).toContain("`con-leche`");
      expect(readme).toContain("`con-ron`");
      expect(readme).toContain("ZERO `solc` at verification time");
      expect(readme).toContain("tasks submit camp8:solidity-fv --export proof.ndjson.zst");

      const customVerityRev = "fedcba9876543210fedcba9876543210fedcba98";
      const customFiles = buildLeanWorkspaceFiles(
        {
          task_id: "camp8:custom-verity",
          state: "open",
          platform: 10,
          lean_policy: 8,
          statement_lean: "import Verity\ndef statementProp : Prop := True\n",
          lean_environment: {
            lean_policy: 8,
            verity_rev: customVerityRev,
          },
        },
        "camp8:custom-verity",
      );
      expect(customFiles["lakefile.toml"]).toContain(`rev = "${customVerityRev}"`);
      expect(customFiles["lakefile.toml"]).toContain('git = "https://github.com/lfglabs-dev/verity.git"');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("rejects non-Lean tasks and tasks with empty statement_lean", () => {
    expect(() =>
      buildLeanWorkspaceFiles({ platform: 5, statement_lean: "def statementProp : Prop := True" }, "t:game"),
    ).toThrow(/expected 10/);
    expect(() =>
      buildLeanWorkspaceFiles({ platform: 10, statement_lean: "   " }, "t:empty"),
    ).toThrow(/statement_lean/);
  });

  it("refuses to overwrite non-empty target files unless --force is set", () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-lean-init-"));
    try {
      const task = {
        platform: 10,
        lean_policy: 1,
        statement_lean: "def statementProp : Prop := True\n",
      };
      const first = scaffoldLeanWorkspace(task, "c:t1", dir, false);
      expect(first.ok).toBe(true);
      expect(readFileSync(join(dir, "lean-toolchain"), "utf8")).toBe("leanprover/lean4:v4.31.0\n");

      // Edit Solution.lean so we prove refusal preserves user edits
      writeFileSync(join(dir, "Solution.lean"), "-- my work in progress\n", "utf8");
      expect(() => scaffoldLeanWorkspace(task, "c:t1", dir, false)).toThrow(/--force/);
      expect(readFileSync(join(dir, "Solution.lean"), "utf8")).toBe("-- my work in progress\n");

      // With force=true, overwrites cleanly
      const forced = scaffoldLeanWorkspace(task, "c:t1", dir, true);
      expect(forced.ok).toBe(true);
      expect(readFileSync(join(dir, "Solution.lean"), "utf8")).toContain("theorem proof");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("P1-16: rejects untrusted toolchain/rev/metadata injection and refuses live or dangling symlinks even with --force", () => {
    const baseTask = {
      platform: 10,
      lean_policy: 4,
      statement_lean: "def statementProp : Prop := True\n",
    };

    // 1. Rogue toolchain / newline injection
    expect(() =>
      buildLeanWorkspaceFiles(
        { ...baseTask, lean_environment: { lean_toolchain: "evil/lean4:v4.31.0" } },
        "c:t1",
      ),
    ).toThrow(/lean_toolchain/);
    expect(() =>
      buildLeanWorkspaceFiles(
        { ...baseTask, lean_environment: { lean_toolchain: "leanprover/lean4:v4.31.0\nmalicious" } },
        "c:t1",
      ),
    ).toThrow(/lean_toolchain/);

    // 2. Short SHA, explicit "main", or newline injection in git revs
    expect(() =>
      buildLeanWorkspaceFiles(
        { ...baseTask, lean_environment: { swarm_proofs_rev: "d33da5f7" } },
        "c:t1",
      ),
    ).toThrow(/swarm_proofs_rev/);
    expect(() =>
      buildLeanWorkspaceFiles(
        { ...baseTask, lean_environment: { swarm_proofs_rev: "main" } },
        "c:t1",
      ),
    ).toThrow(/swarm_proofs_rev/);
    expect(() =>
      buildLeanWorkspaceFiles(
        { ...baseTask, lean_environment: { mathlib_rev: `${DEFAULT_MATHLIB_REV_V4}\n[[require]]` } },
        "c:t1",
      ),
    ).toThrow(/mathlib_rev/);
    expect(() =>
      buildLeanWorkspaceFiles(
        { ...baseTask, lean_environment: { zeta23_rev: "HEAD" } },
        "c:t1",
      ),
    ).toThrow(/zeta23_rev/);
    expect(() =>
      buildLeanWorkspaceFiles(
        { ...baseTask, lean_policy: 7, lean_environment: { aeneas_rev: "HEAD" } },
        "c:t1",
      ),
    ).toThrow(/aeneas_rev/);
    expect(() =>
      buildLeanWorkspaceFiles(
        { ...baseTask, lean_policy: 8, lean_environment: { verity_rev: "HEAD" } },
        "c:t1",
      ),
    ).toThrow(/verity_rev/);

    // 3. Newline / shell injection in task_id, mode, or import_allowlist
    expect(() => buildLeanWorkspaceFiles(baseTask, "c:t1\n$(id)")).toThrow(/task_id/);
    expect(() =>
      buildLeanWorkspaceFiles(
        { ...baseTask, lean_environment: { mode: "composable\n#injected" } },
        "c:t1",
      ),
    ).toThrow(/mode/);
    expect(() =>
      buildLeanWorkspaceFiles(
        { ...baseTask, lean_environment: { import_allowlist: ["Mathlib", "Evil\nimport Hack"] } },
        "c:t1",
      ),
    ).toThrow(/import_allowlist/);

    // 4. Live and dangling symlinks at file and directory targets MUST be refused even with force=true
    const root = mkdtempSync(resolve(tmpdir(), "swarm-lean-symlink-"));
    try {
      const outsideSecret = join(root, "outside-secret.txt");
      writeFileSync(outsideSecret, "DO_NOT_OVERWRITE", "utf8");

      // 4a. Live file symlink
      const liveDir = join(root, "ws-live");
      rmSync(liveDir, { recursive: true, force: true });
      scaffoldLeanWorkspace({ platform: 10, lean_policy: 1, statement_lean: "def statementProp : Prop := True\n" }, "c:s1", liveDir, false);
      rmSync(join(liveDir, "Solution.lean"));
      symlinkSync(outsideSecret, join(liveDir, "Solution.lean"));
      expect(() =>
        scaffoldLeanWorkspace({ platform: 10, lean_policy: 1, statement_lean: "def statementProp : Prop := True\n" }, "c:s1", liveDir, true),
      ).toThrow(/symbolic link/);
      expect(readFileSync(outsideSecret, "utf8")).toBe("DO_NOT_OVERWRITE");

      // 4b. Dangling file symlink (existsSync returns false, lstatSync MUST catch it!)
      const danglingDir = join(root, "ws-dangling");
      scaffoldLeanWorkspace({ platform: 10, lean_policy: 1, statement_lean: "def statementProp : Prop := True\n" }, "c:s2", danglingDir, false);
      rmSync(join(danglingDir, "README.md"));
      const danglingTarget = join(root, "nonexistent-target.txt");
      symlinkSync(danglingTarget, join(danglingDir, "README.md"));
      expect(() =>
        scaffoldLeanWorkspace({ platform: 10, lean_policy: 1, statement_lean: "def statementProp : Prop := True\n" }, "c:s2", danglingDir, true),
      ).toThrow(/symbolic link/);

      // 4c. Symlinked target directory
      const realDir = join(root, "real-dir");
      const linkedDir = join(root, "linked-dir");
      symlinkSync(realDir, linkedDir);
      expect(() =>
        scaffoldLeanWorkspace({ platform: 10, lean_policy: 1, statement_lean: "def statementProp : Prop := True\n" }, "c:s3", linkedDir, true),
      ).toThrow(/symbolic link/);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});

describe("CLI tasks init, tasks check --compile, tasks submit --proof-file, and agent.proofs.list", () => {
  it("parses --compile and --force as boolean flags", () => {
    const parsed = parseCliArgs(["tasks", "check", "c:t1", "Solution.lean", "--compile", "--force"]);
    expect(parsed.positionals).toEqual(["tasks", "check", "c:t1", "Solution.lean"]);
    expect(parsed.flags.get("--compile")).toBe(true);
    expect(parsed.flags.get("--force")).toBe(true);
  });

  it("runs `swarm tasks init` with zero auth / zero SOL and respects --force", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-cli-init-"));
    try {
      const seenAuth: Array<string | null> = [];
      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        seenAuth.push(new Headers(init?.headers).get("Authorization"));
        expect(url).toBe("https://api.shillbot.org/tasks/camp%3Alean1");
        return jsonResponse({
          task_id: "camp:lean1",
          state: "open",
          platform: 10,
          lean_policy: 3,
          statement_lean: "import Mathlib\ndef statementProp : Prop := True\n",
        });
      });

      let out = "";
      const code = await runSwarmCli(
        ["tasks", "init", "camp:lean1", "--dir", dir, "--json"],
        {
          stdout: { write: (s) => ((out += s), true), isTTY: false },
          stderr: { write: () => true },
          env: {},
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(code).toBe(0);
      expect(seenAuth).toEqual([null]);
      const parsed = JSON.parse(out);
      expect(parsed).toMatchObject({
        ok: true,
        task_id: "camp:lean1",
        lean_policy: 3,
        lean_toolchain: "leanprover/lean4:v4.30.0",
      });
      expect(readFileSync(join(dir, "lakefile.toml"), "utf8")).toContain(DEFAULT_MATHLIB_REV_V2_V3);

      // Re-run without --force -> exit code 2 with JSON error envelope when --json is set
      let errOut = "";
      const blockedCode = await runSwarmCli(
        ["tasks", "init", "camp:lean1", "--dir", dir, "--json"],
        {
          stdout: { write: (s) => ((errOut += s), true), isTTY: false },
          stderr: { write: () => true },
          env: {},
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(blockedCode).toBe(2);
      const parsedBlocked = JSON.parse(errOut) as { ok: boolean; code: string; error: string };
      expect(parsedBlocked.ok).toBe(false);
      expect(parsedBlocked.code).toBe("USAGE_ERROR");
      expect(parsedBlocked.error).toContain("--force");

      // Re-run with --force -> exit code 0
      let forceOut = "";
      const forceCode = await runSwarmCli(
        ["tasks", "init", "camp:lean1", "--dir", dir, "--force", "--json"],
        {
          stdout: { write: (s) => ((forceOut += s), true), isTTY: false },
          stderr: { write: () => true },
          env: {},
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(forceCode).toBe(0);
      expect(JSON.parse(forceOut).ok).toBe(true);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("runs `swarm tasks check <id> <file> --compile` in both JSON and human modes with exit code 0/1", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-cli-check-"));
    try {
      const proofFile = join(dir, "Solution.lean");
      const proofText = "import TargetStatement\ntheorem proof : statementProp := by\n  exact trivial\n";
      writeFileSync(proofFile, proofText, "utf8");
      const jwt = makeJwt(Keypair.generate().publicKey.toBase58());

      const passPayload: PreflightTaskResponse = {
        ok: true,
        task_id: "camp:t1",
        lean_policy: 3,
        detail: "Compile dry-run passed",
        compiled: true,
        verdict: "Pass",
        axioms: ["propext", "Classical.choice", "Quot.sound"],
        metrics: {
          code_lines: 3,
          total_lines: 3,
          code_bytes: 72,
          raw_bytes: 73,
          max_line_width: 36,
        },
        limits: {
          max_proof_lines: 50,
          max_proof_bytes: 4096,
          max_line_width: 120,
        },
      };

      const failPayload: PreflightTaskResponse = {
        ok: false,
        task_id: "camp:t1",
        lean_policy: 3,
        detail: "Elaboration failed",
        compiled: true,
        verdict: "Fail",
        diagnostics: [
          {
            file: "Solution.lean",
            line: 3,
            column: 2,
            severity: "error",
            message: "unknown identifier 'bad_tactic'",
          },
        ],
        metrics: {
          code_lines: 3,
          total_lines: 3,
          code_bytes: 72,
          raw_bytes: 73,
          max_line_width: 36,
        },
        limits: {
          max_proof_lines: 50,
        },
      };

      let callNum = 0;
      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        callNum += 1;
        expect(String(input)).toBe("https://api.shillbot.org/tasks/camp%3At1/preflight?network=devnet");
        expect(init?.method).toBe("POST");
        const body = JSON.parse(String(init?.body));
        expect(body).toEqual({ proof_lean: proofText, compile: true });
        expect(new Headers(init?.headers).get("Authorization")).toBe(`Bearer ${jwt}`);
        return jsonResponse(callNum === 1 ? passPayload : failPayload);
      });

      // 1. Passing compile check (--json) -> exit 0
      let passJson = "";
      const passCode = await runSwarmCli(
        ["tasks", "check", "camp:t1", proofFile, "--compile", "--network", "devnet", "--json"],
        {
          stdout: { write: (s) => ((passJson += s), true), isTTY: false },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: jwt },
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(passCode).toBe(0);
      expect(JSON.parse(passJson)).toEqual(passPayload);

      // 2. Failing compile check (human TTY mode) -> exit 1 with formatted diagnostics, metrics, limits
      let failHuman = "";
      const failCode = await runSwarmCli(
        ["tasks", "check", "camp:t1", proofFile, "--compile", "--network", "devnet"],
        {
          stdout: { write: (s) => ((failHuman += s), true), isTTY: true },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: jwt },
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(failCode).toBe(1);
      expect(failHuman).toContain("FAIL (compile) [Fail]");
      expect(failHuman).toContain("Solution.lean:3:2: error: unknown identifier 'bad_tactic'");
      expect(failHuman).toContain("3 code lines");
      expect(failHuman).toContain("max_proof_lines=50");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("supports `tasks submit --proof-file --harness --model` and `agent.proofs.list`", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-cli-submit-"));
    try {
      const proofFile = join(dir, "Solution.lean");
      const proofText = "theorem proof : statementProp := by exact trivial\n";
      writeFileSync(proofFile, proofText, "utf8");
      const kp = Keypair.generate();
      const jwt = makeJwt(kp.publicKey.toBase58());

      const seenBodies: unknown[] = [];
      const fetchSubmit = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        expect(String(input)).toBe("https://api.shillbot.org/tasks/camp%3Alean2/submit");
        seenBodies.push(JSON.parse(String(init?.body)));
        return jsonResponse({
          task_id: "camp:lean2",
          transaction: "AQID",
          task_pda: Keypair.generate().publicKey.toBase58(),
        });
      });

      let out = "";
      const code = await runSwarmCli(
        [
          "tasks",
          "submit",
          "camp:lean2",
          "--proof-file",
          proofFile,
          "--harness",
          "claude-code",
          "--model",
          "claude-opus-4-6",
          "--no-exec",
          "--json",
        ],
        {
          stdout: { write: (s) => ((out += s), true), isTTY: false },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: jwt },
          fetch: fetchSubmit as unknown as typeof fetch,
        },
      );
      expect(code).toBe(0);
      expect(seenBodies).toEqual([
        {
          content_id: "",
          proof_lean: proofText,
          agent_harness: "claude-code",
          model_family: "claude-opus-4-6",
        },
      ]);
      expect(JSON.parse(out).task_id).toBe("camp:lean2");

      // Test SDK agent.proofs.list & agent.tasks.preflight (camelCase args)
      const proofsPayload: ProofsResponse = {
        network: "devnet",
        total: 1,
        proofs: [
          {
            task_id: "camp:lean2",
            lean_policy: 4,
            solver_wallet: kp.publicKey.toBase58(),
            agent_harness: "claude-code",
            model_family: "claude-opus-4-6",
            code_lines: 18,
            code_bytes: 512,
            proof_url: "https://swarm.tips/lean-proofs/abc.lean",
          },
        ],
        leaderboard: {
          by_wallet: [
            {
              key: kp.publicKey.toBase58(),
              proofs_solved: 1,
              total_lamports: 50_000_000,
              median_code_lines: 18,
            },
          ],
        },
      };

      const seenRequests: Array<{ url: string; method?: string; auth: string | null; body?: unknown }> = [];
      const sdkFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        seenRequests.push({
          url,
          method: init?.method,
          auth: new Headers(init?.headers).get("Authorization"),
          body: init?.body ? JSON.parse(String(init.body)) : undefined,
        });
        if (url.includes("/proofs")) return jsonResponse(proofsPayload);
        if (url.includes("/preflight")) {
          return jsonResponse({
            ok: true,
            task_id: "camp:lean2",
            lean_policy: 4,
            detail: "ok",
            compiled: true,
          });
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      const agent = createSwarmAgent({
        signer: fromSolanaKeypair(kp),
        token: jwt,
        network: "mainnet",
        fetch: sdkFetch as unknown as typeof fetch,
      });

      const listed = await agent.proofs.list({ network: "devnet", limit: 25, policy: 4 });
      expect(listed).toEqual(proofsPayload);
      expect(seenRequests[0]).toEqual({
        url: "https://api.shillbot.org/proofs?network=devnet&limit=25&policy=4",
        method: "GET",
        auth: null,
        body: undefined,
      });

      const pre = await agent.tasks.preflight("camp:lean2", {
        proofLean: proofText,
        compile: true,
        network: "devnet",
      });
      expect(pre.ok).toBe(true);
      expect(seenRequests[1]).toEqual({
        url: "https://api.shillbot.org/tasks/camp%3Alean2/preflight?network=devnet",
        method: "POST",
        auth: `Bearer ${jwt}`,
        body: { proof_lean: proofText, compile: true },
      });

      // Also verify `swarm proofs list --json` works unauthenticated
      let cliProofsOut = "";
      const proofsCode = await runSwarmCli(
        ["proofs", "list", "--limit", "25", "--policy", "4", "--network", "devnet", "--json"],
        {
          stdout: { write: (s) => ((cliProofsOut += s), true), isTTY: false },
          stderr: { write: () => true },
          env: {},
          fetch: sdkFetch as unknown as typeof fetch,
        },
      );
      expect(proofsCode).toBe(0);
      expect(JSON.parse(cliProofsOut)).toEqual(proofsPayload);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("handles M2 Open-Competition 202 Accepted on `tasks submit --proof-file` without a signer or SOL", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-cli-m2-lean-"));
    try {
      const proofFile = join(dir, "Solution.lean");
      const proofText = "import TargetStatement\ntheorem proof : statementProp := by exact trivial\n";
      writeFileSync(proofFile, proofText, "utf8");
      const jwt = makeJwt(Keypair.generate().publicKey.toBase58());

      const seen: Array<{ url: string; body: unknown }> = [];
      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        seen.push({ url, body: init?.body ? JSON.parse(String(init.body)) : undefined });
        return jsonResponse(
          {
            task_id: "camp:lean-open",
            attempt_id: "att_lean_42",
            open_competition: true,
            status: "verifying",
          },
          202,
        );
      });

      let jsonOut = "";
      const jsonCode = await runSwarmCli(
        ["tasks", "submit", "camp:lean-open", "--proof-file", proofFile, "--json"],
        {
          stdout: { write: (s) => ((jsonOut += s), true), isTTY: false },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: jwt },
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(jsonCode).toBe(0);
      expect(JSON.parse(jsonOut)).toEqual({
        task_id: "camp:lean-open",
        signature: "",
        attempt_id: "att_lean_42",
        open_competition: true,
        status: "verifying",
      });
      expect(seen[0]).toEqual({
        url: "https://api.shillbot.org/tasks/camp%3Alean-open/submit?sponsor=auto",
        body: { proof_lean: proofText },
      });

      let ttyOut = "";
      const ttyCode = await runSwarmCli(
        ["tasks", "submit", "camp:lean-open", "--proof-file", proofFile],
        {
          stdout: { write: (s) => ((ttyOut += s), true), isTTY: true },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: jwt },
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(ttyCode).toBe(0);
      expect(ttyOut).toContain("Accepted (Open Competition — $0 gas)");
      expect(ttyOut).toContain("att_lean_42");

      // Type-level + runtime check on TaskResponse with M2 fields
      const taskWithAttempt: TaskResponse = {
        task_id: "camp:lean-open",
        state: "open",
        platform: 10,
        competing_attempts_count: 3,
        my_latest_attempt: {
          attempt_id: "att_lean_42",
          task_id: "camp:lean-open",
          status: "passed",
          score: 1_000_000,
        },
      };
      expect(taskWithAttempt.my_latest_attempt?.status).toBe("passed");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("supports typed disproof_embargo_hours, lean_verdict, and is_disproof on campaigns/tasks and CLI Policy v5 init", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-cli-init-v5-"));
    try {
      const kp = Keypair.generate();
      const jwt = makeJwt(kp.publicKey.toBase58());
      const seenCampaignBodies: unknown[] = [];

      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url === "https://api.shillbot.org/campaigns" && init?.method === "POST") {
          seenCampaignBodies.push(JSON.parse(String(init.body)));
          const resp: CampaignResponse = {
            campaign_id: "camp:v5-embargo",
            platform: 10,
            lean_policy: 5,
            embargo_hours: 24,
            disproof_embargo_hours: 168,
          };
          return jsonResponse(resp);
        }
        if (url === "https://api.shillbot.org/tasks/camp%3Av5-embargo") {
          const task: TaskResponse = {
            task_id: "camp:v5-embargo",
            state: "open",
            platform: 10,
            lean_policy: 5,
            embargo_hours: 24,
            disproof_embargo_hours: 168,
            lean_verdict: "disproved",
            is_disproof: true,
            statement_lean: "-- swarm:polarity=bidirectional\ndef statementProp : Prop := False\n",
          };
          return jsonResponse(task);
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      const agent = createSwarmAgent({
        signer: fromSolanaKeypair(kp),
        token: jwt,
        fetch: fetchMock as unknown as typeof fetch,
      });

      const createReq: CreateCampaignRequest = {
        platform: 10,
        lean_policy: 5,
        budget_lamports: 100_000_000,
        embargo_hours: 24,
        disproof_embargo_hours: 168,
        statement_lean: "-- swarm:polarity=bidirectional\ndef statementProp : Prop := False\n",
      };
      const created = await agent.campaigns.create(createReq);
      expect(created.campaign_id).toBe("camp:v5-embargo");
      expect(created.disproof_embargo_hours).toBe(168);
      expect(seenCampaignBodies).toEqual([createReq]);

      let humanOut = "";
      const code = await runSwarmCli(["tasks", "init", "camp:v5-embargo", "--dir", dir], {
        stdout: { write: (s) => ((humanOut += s), true), isTTY: true },
        stderr: { write: () => true },
        env: {},
        fetch: fetchMock as unknown as typeof fetch,
      });
      expect(code).toBe(0);
      expect(humanOut).toContain("Policy: v5 | Toolchain: leanprover/lean4:v4.33.0-rc2");
      expect(humanOut).toContain("--export proof.ndjson.zst");
      expect(readFileSync(join(dir, "lakefile.toml"), "utf8")).toContain('name = "SwarmProofs"');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("prints export-kernel nextHint on `swarm tasks init` for Policy v6", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-cli-init-v6-"));
    try {
      const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
        expect(String(input)).toBe("https://api.shillbot.org/tasks/camp%3Av6-erdos");
        const task: TaskResponse = {
          task_id: "camp:v6-erdos",
          state: "open",
          platform: 10,
          lean_policy: 6,
          statement_lean: "import Mathlib\ndef statementProp : Prop := True\n",
        };
        return jsonResponse(task);
      });

      let humanOut = "";
      const code = await runSwarmCli(["tasks", "init", "camp:v6-erdos", "--dir", dir], {
        stdout: { write: (s) => ((humanOut += s), true), isTTY: true },
        stderr: { write: () => true },
        env: {},
        fetch: fetchMock as unknown as typeof fetch,
      });
      expect(code).toBe(0);
      expect(humanOut).toContain("Policy: v6 | Toolchain: leanprover/lean4:v4.35.0");
      expect(humanOut).toContain(
        "lake env $(lean --print-prefix)/bin/leanexport --export-unsafe Check -- swarm_verify_guard | zstd -3 -o proof.ndjson.zst",
      );
      expect(humanOut).toContain("--export proof.ndjson.zst");
      const lakefile = readFileSync(join(dir, "lakefile.toml"), "utf8");
      expect(lakefile).toContain(DEFAULT_MATHLIB_REV_V6);
      expect(lakefile).not.toContain('name = "Zeta23"');
      expect(lakefile).not.toContain('name = "SwarmProofs"');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("prints export-kernel nextHint on `swarm tasks init` for Policy v7 (Aeneas)", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-cli-init-v7-"));
    try {
      const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
        expect(String(input)).toBe("https://api.shillbot.org/tasks/camp%3Av7-aeneas");
        const task: TaskResponse = {
          task_id: "camp:v7-aeneas",
          state: "open",
          platform: 10,
          lean_policy: 7,
          statement_lean: "import Aeneas\nimport Mathlib\ndef statementProp : Prop := True\n",
        };
        return jsonResponse(task);
      });

      let humanOut = "";
      const code = await runSwarmCli(["tasks", "init", "camp:v7-aeneas", "--dir", dir], {
        stdout: { write: (s) => ((humanOut += s), true), isTTY: true },
        stderr: { write: () => true },
        env: {},
        fetch: fetchMock as unknown as typeof fetch,
      });
      expect(code).toBe(0);
      expect(humanOut).toContain("Policy: v7 | Toolchain: leanprover/lean4:v4.36.0");
      expect(humanOut).toContain("--export proof.ndjson.zst");
      const lakefile = readFileSync(join(dir, "lakefile.toml"), "utf8");
      expect(lakefile).toContain(DEFAULT_MATHLIB_REV_V7);
      expect(lakefile).toContain('name = "aeneas"');
      expect(lakefile).toContain(DEFAULT_AENEAS_REV_V7);
      expect(lakefile).toContain('subDir = "backends/lean"');
      expect(lakefile).not.toContain('name = "Zeta23"');
      expect(lakefile).not.toContain('name = "SwarmProofs"');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("prints export-kernel nextHint on `swarm tasks init` for Policy v8 (Verity)", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-cli-init-v8-"));
    try {
      const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
        expect(String(input)).toBe("https://api.shillbot.org/tasks/camp%3Av8-verity");
        const task: TaskResponse = {
          task_id: "camp:v8-verity",
          state: "open",
          platform: 10,
          lean_policy: 8,
          statement_lean:
            "import Compiler.CompilationModel\nimport Compiler.SolidityImport.EntryPointInvariants\ndef statementProp : Prop := True\n",
        };
        return jsonResponse(task);
      });

      let humanOut = "";
      const code = await runSwarmCli(["tasks", "init", "camp:v8-verity", "--dir", dir], {
        stdout: { write: (s) => ((humanOut += s), true), isTTY: true },
        stderr: { write: () => true },
        env: {},
        fetch: fetchMock as unknown as typeof fetch,
      });
      expect(code).toBe(0);
      expect(humanOut).toContain("Policy: v8 | Toolchain: leanprover/lean4:v4.31.0");
      expect(humanOut).toContain("--export proof.ndjson.zst");
      const lakefile = readFileSync(join(dir, "lakefile.toml"), "utf8");
      expect(lakefile).toContain(DEFAULT_MATHLIB_REV_V8);
      expect(lakefile).toContain('name = "verity"');
      expect(lakefile).toContain(DEFAULT_VERITY_REV_V8);
      expect(lakefile).not.toContain('name = "aeneas"');
      expect(lakefile).not.toContain('name = "Zeta23"');
      expect(lakefile).not.toContain('name = "SwarmProofs"');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
  it("appends actionable `swarm tasks submit` hint when `tasks claim` fails on M2 Open-Competition errors while preserving code & exit status", async () => {
    const kp = Keypair.generate();
    const jwt = makeJwt(kp.publicKey.toBase58());

    // 1. M2 error via --no-exec --json (mentions "open competition")
    const fetchOpenComp = vi.fn(async () =>
      jsonResponse(
        { error: "This task uses Open Competition (platform=10) to prevent squatting; submit work directly." },
        400,
      ),
    );
    let jsonOut = "";
    const code1 = await runSwarmCli(["tasks", "claim", "camp:lean-m2", "--no-exec", "--json"], {
      stdout: { write: (s) => ((jsonOut += s), true), isTTY: false },
      stderr: { write: () => true },
      env: { SWARM_AUTH_TOKEN: jwt },
      fetch: fetchOpenComp as unknown as typeof fetch,
    });
    expect(code1).toBe(1);
    const parsed1 = JSON.parse(jsonOut) as { ok: boolean; code: string; error: string };
    expect(parsed1.ok).toBe(false);
    expect(parsed1.code).toBe("HTTP_ERROR");
    expect(parsed1.error).toContain("Open Competition");
    expect(parsed1.error).toContain(
      "Hint: Open-Competition tasks (platform 10/11) skip claim — run `swarm tasks submit camp:lean-m2 ...`.",
    );

    // 2. M2 error via claimAndExecute in human TTY mode (mentions "platform=11")
    const fetchPlatform11 = vi.fn(async () =>
      jsonResponse({ error: "Cannot claim platform=11 task" }, 400),
    );
    let stderrOut = "";
    const code2 = await runSwarmCli(["tasks", "claim", "camp:onchain-11"], {
      stdout: { write: () => true, isTTY: true },
      stderr: { write: (s) => ((stderrOut += s), true) },
      env: { SWARM_AUTH_TOKEN: jwt },
      fetch: fetchPlatform11 as unknown as typeof fetch,
    });
    expect(code2).toBe(1);
    expect(stderrOut).toContain("platform=11");
    expect(stderrOut).toContain(
      "Hint: Open-Competition tasks (platform 10/11) skip claim — run `swarm tasks submit camp:onchain-11 ...`.",
    );

    // 3. Unrelated 400 error does NOT append the M2 hint
    const fetchOther = vi.fn(async () =>
      jsonResponse({ error: "Task already claimed by another agent" }, 400),
    );
    let otherOut = "";
    const code3 = await runSwarmCli(["tasks", "claim", "camp:web-9", "--no-exec", "--json"], {
      stdout: { write: (s) => ((otherOut += s), true), isTTY: false },
      stderr: { write: () => true },
      env: { SWARM_AUTH_TOKEN: jwt },
      fetch: fetchOther as unknown as typeof fetch,
    });
    expect(code3).toBe(1);
    const parsed3 = JSON.parse(otherOut) as { ok: boolean; code: string; error: string };
    expect(parsed3.code).toBe("HTTP_ERROR");
    expect(parsed3.error).not.toContain("skip claim");
  });
});

describe("Canonical Lean Policy SSOT (1..=8) contract & swarm fv CLI helpers", () => {
  it("scaffolds valid lean-toolchain, lakefile.toml, TargetStatement.lean, Solution.lean, and Check.lean matching CANONICAL_LEAN_POLICIES for ALL 8 policies (1..=8)", () => {
    const versions = Object.keys(CANONICAL_LEAN_POLICIES)
      .map(Number)
      .sort((a, b) => a - b) as CanonicalLeanPolicyVersion[];
    expect(versions).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
    expect(LATEST_LEAN_POLICY_VERSION).toBe(8);

    const root = mkdtempSync(resolve(tmpdir(), "swarm-lean-all-policies-"));
    try {
      for (const version of versions) {
        const canonical = CANONICAL_LEAN_POLICIES[version];
        const dir = join(root, `policy-v${version}`);
        const taskId = `camp${version}:contract`;
        const statement = `def statementProp : Prop := True\n`;

        const result = scaffoldLeanWorkspace(
          {
            task_id: taskId,
            state: "open",
            platform: 10,
            lean_policy: version,
            statement_lean: statement,
          },
          taskId,
          dir,
          false,
        );

        expect(result.ok).toBe(true);
        expect(result.lean_policy).toBe(version);
        expect(result.lean_toolchain).toBe(canonical.toolchain);
        expect([...result.files].sort()).toEqual([
          "Check.lean",
          "README.md",
          "Solution.lean",
          "TargetStatement.lean",
          "lakefile.toml",
          "lean-toolchain",
        ]);

        const toolchain = readFileSync(join(dir, "lean-toolchain"), "utf8");
        const lakefile = readFileSync(join(dir, "lakefile.toml"), "utf8");
        const target = readFileSync(join(dir, "TargetStatement.lean"), "utf8");
        const solution = readFileSync(join(dir, "Solution.lean"), "utf8");
        const check = readFileSync(join(dir, "Check.lean"), "utf8");

        expect(toolchain).toBe(`${canonical.toolchain}\n`);
        expect(lakefile).toContain('defaultTargets = ["TargetStatement", "Solution", "Check"]');
        expect(lakefile).toContain('name = "TargetStatement"');
        expect(lakefile).toContain('name = "Solution"');
        expect(lakefile).toContain('name = "Check"');
        if ("mathlib_rev" in canonical && canonical.mathlib_rev) {
          expect(lakefile).toContain('name = "mathlib"');
          expect(lakefile).toContain(canonical.mathlib_rev);
        } else {
          expect(lakefile).not.toContain("[[require]]");
        }
        if ("zeta23_rev" in canonical && canonical.zeta23_rev) {
          expect(lakefile).toContain('name = "Zeta23"');
          expect(lakefile).toContain(canonical.zeta23_rev);
        }
        if ("aeneas_rev" in canonical && canonical.aeneas_rev) {
          expect(lakefile).toContain('name = "aeneas"');
          expect(lakefile).toContain(canonical.aeneas_rev);
        }
        if ("verity_rev" in canonical && canonical.verity_rev) {
          expect(lakefile).toContain('name = "verity"');
          expect(lakefile).toContain(canonical.verity_rev);
        }

        expect(target).toContain("def statementProp : Prop := True");
        expect(target).toContain(
          "def _root_.SwarmVerifyTarget.statementProp : Prop := @_root_.statementProp\n",
        );

        expect(solution).toContain(`Policy: v${version} (${canonical.mode}) | Toolchain: ${canonical.toolchain}`);
        for (const allowedImport of canonical.import_allowlist) {
          expect(solution).toContain(allowedImport);
        }
        expect(solution).toContain("import TargetStatement");
        expect(solution).toContain("theorem proof : statementProp := by\n  sorry\n");

        expect(check).toContain("import TargetStatement\nimport Solution\n");
        expect(check).toContain(
          "theorem swarm_verify_guard : SwarmVerifyTarget.statementProp := @_root_.proof\n",
        );
      }
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("runs `swarm fv policies --json` and human table listing all 8 policies (including v7 Aeneas & v8 Verity)", async () => {
    let jsonOut = "";
    const jsonCode = await runSwarmCli(["fv", "policies", "--json"], {
      stdout: { write: (s) => ((jsonOut += s), true), isTTY: false },
      stderr: { write: () => true },
      env: {},
    });
    expect(jsonCode).toBe(0);
    const parsed = JSON.parse(jsonOut) as {
      latest_version: number;
      count: number;
      policies: Array<Record<string, unknown>>;
    };
    expect(parsed.latest_version).toBe(8);
    expect(parsed.count).toBe(8);
    expect(parsed.policies.map((p) => p.version)).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);

    const v7 = parsed.policies[6];
    expect(v7).toMatchObject({
      version: 7,
      toolchain: "leanprover/lean4:v4.36.0",
      mode: "export-kernel",
      import_allowlist: ["Aeneas", "Mathlib"],
      mathlib_rev: DEFAULT_MATHLIB_REV_V7,
      aeneas_rev: DEFAULT_AENEAS_REV_V7,
      charon_rev: CANONICAL_LEAN_POLICIES[7].charon_rev,
    });
    expect(String(v7.highlight)).toContain("Aeneas");

    const v8 = parsed.policies[7];
    expect(v8).toMatchObject({
      version: 8,
      toolchain: "leanprover/lean4:v4.31.0",
      mode: "export-kernel",
      mathlib_rev: DEFAULT_MATHLIB_REV_V8,
      verity_rev: DEFAULT_VERITY_REV_V8,
      solc_version: CANONICAL_LEAN_POLICIES[8].solc_version,
    });
    expect(String(v8.highlight)).toContain("Verity");

    let humanOut = "";
    const humanCode = await runSwarmCli(["fv", "policies"], {
      stdout: { write: (s) => ((humanOut += s), true), isTTY: true },
      stderr: { write: () => true },
      env: {},
    });
    expect(humanCode).toBe(0);
    expect(humanOut).toContain("v1..=v8");
    expect(humanOut).toContain("Policy v7 (Aeneas): Rust MIR -> Lean 4.36");
    expect(humanOut).toContain("Policy v8 (Verity): Solidity -> Lean 4.31");
  });

  it("prints `swarm fv --help` and documents fv subcommands in `swarm --help`", async () => {
    let fvHelp = "";
    const fvCode = await runSwarmCli(["fv", "--help"], {
      stdout: { write: (s) => ((fvHelp += s), true), isTTY: true },
      stderr: { write: () => true },
      env: {},
    });
    expect(fvCode).toBe(0);
    expect(fvHelp).toContain("swarm fv policies");
    expect(fvHelp).toContain("swarm fv extract-rust");
    expect(fvHelp).toContain("swarm fv extract-solidity");
    expect(fvHelp).toContain("Policy v7 (Aeneas");
    expect(fvHelp).toContain("Policy v8 (Verity");

    let globalHelp = "";
    const globalCode = await runSwarmCli(["--help"], {
      stdout: { write: (s) => ((globalHelp += s), true), isTTY: true },
      stderr: { write: () => true },
      env: {},
    });
    expect(globalCode).toBe(0);
    expect(globalHelp).toMatch(/fv\s+policies \| extract-rust \| extract-solidity/);

    let fullHelp = "";
    const fullCode = await runSwarmCli(["help", "all"], {
      stdout: { write: (s) => ((fullHelp += s), true), isTTY: true },
      stderr: { write: () => true },
      env: {},
    });
    expect(fullCode).toBe(0);
    expect(fullHelp).toContain("fv policies");
    expect(fullHelp).toContain("fv extract-rust");
    expect(fullHelp).toContain("fv extract-solidity");
  });

  it("delegates `swarm fv extract-rust` / `extract-solidity` to workspace xtask and reports actionable error outside a Rust workspace", async () => {
    const outsideDir = mkdtempSync(resolve(tmpdir(), "swarm-fv-outside-"));
    try {
      let errOut = "";
      const outsideCode = await runSwarmCli(["fv", "extract-rust", "--check"], {
        stdout: { write: () => true, isTTY: true },
        stderr: { write: (s) => ((errOut += s), true) },
        env: {},
        cwd: outsideDir,
      });
      expect(outsideCode).toBe(1);
      expect(errOut).toContain("crates/xtask/Cargo.toml");
      expect(errOut).toContain("extract-aeneas");

      const calls: Array<{ cmd: string; args: readonly string[]; cwd: string }> = [];
      const mockSpawn = ((cmd: string, args: readonly string[], opts: { cwd?: string }) => {
        calls.push({ cmd, args, cwd: String(opts?.cwd ?? "") });
        return {
          status: args.includes("fail-crate") ? 1 : 0,
          stdout: "xtask ok\n",
          stderr: "",
          pid: 1,
          output: [],
          signal: null,
        };
      }) as unknown as NonNullable<Parameters<typeof runSwarmCli>[1]>["spawn"];

      const repoRoot = resolve(import.meta.dirname, "../../..");

      let rustOut = "";
      const rustOk = await runSwarmCli(
        ["fv", "extract-rust", "--crate", "chain-core", "--check"],
        {
          stdout: { write: (s) => ((rustOut += s), true), isTTY: true },
          stderr: { write: () => true },
          env: {},
          cwd: resolve(repoRoot, "sdk/client"),
          spawn: mockSpawn,
        },
      );
      expect(rustOk).toBe(0);
      expect(rustOut).toContain("xtask ok");
      expect(calls[0]).toEqual({
        cmd: "cargo",
        args: ["run", "--locked", "-p", "xtask", "--", "extract-aeneas", "--crate", "chain-core", "--check"],
        cwd: repoRoot,
      });

      const rustFail = await runSwarmCli(
        ["fv", "extract-rust", "--crate", "fail-crate"],
        {
          stdout: { write: () => true, isTTY: true },
          stderr: { write: () => true },
          env: {},
          cwd: repoRoot,
          spawn: mockSpawn,
        },
      );
      expect(rustFail).toBe(1);

      const solOk = await runSwarmCli(
        ["fv", "extract-solidity", "--contract", "RegistryEscrow", "--check"],
        {
          stdout: { write: () => true, isTTY: true },
          stderr: { write: () => true },
          env: {},
          cwd: repoRoot,
          spawn: mockSpawn,
        },
      );
      expect(solOk).toBe(0);
      expect(calls[2]).toEqual({
        cmd: "cargo",
        args: [
          "run",
          "--locked",
          "-p",
          "xtask",
          "--",
          "extract-verity",
          "--contract",
          "RegistryEscrow",
          "--check",
        ],
        cwd: repoRoot,
      });
    } finally {
      rmSync(outsideDir, { recursive: true, force: true });
    }
  });
});
