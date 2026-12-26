import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { describe, expect, it, vi } from "vitest";
import { parseAbi, type AbiFunction } from "viem";
import { ShortsClient } from "../src/shorts/index.js";

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(TEST_DIR, "../../..");

function readRepoFile(relPath: string): string {
  return readFileSync(resolve(REPO_ROOT, relPath), "utf8");
}

async function importRepoTsModule<T>(relPath: string): Promise<T> {
  const moduleUrl = pathToFileURL(resolve(REPO_ROOT, relPath)).href;
  return (await import(moduleUrl)) as T;
}

function scanWorkflowForForbiddenPython(content: string): string[] {
  const violations: string[] = [];
  content.split("\n").forEach((line, idx) => {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) return;
    for (const token of trimmed.split(/[^A-Za-z0-9_./-]+/)) {
      if (!token) continue;
      const base = token.split("/").pop() ?? token;
      const isPyBin =
        base === "python" ||
        base === "python3" ||
        base === "pytest" ||
        base === "pip" ||
        base === "pip3" ||
        /^python3\.\d+$/.test(base);
      if (isPyBin || base.endsWith(".py")) {
        violations.push(`line ${idx + 1}: ${trimmed}`);
      }
    }
  });
  return violations;
}

describe("Wave-3 W3-S3 Remediations", () => {
  describe("[E7-4] ShortsClient request types and Base + Solana USDC x402 documentation", () => {
    it("removes dead ShortGenMode/mode/tx_signature fields and sends x402 Payment-Signature header cleanly", async () => {
      const seen: Array<{ url: string; headers: Headers; body: unknown }> = [];
      const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        seen.push({
          url: String(input),
          headers: new Headers(init?.headers),
          body: init?.body ? JSON.parse(String(init.body)) : undefined,
        });
        return new Response(JSON.stringify({ session_id: "sh_1", status: "generating" }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      });

      const shorts = new ShortsClient({
        baseUrl: "https://shorts.test",
        fetch: mockFetch as unknown as typeof fetch,
      });
      const res = await shorts.createCrypto(
        { prompt: "launch teaser", url: "https://swarm.tips" },
        { paymentSignature: "base64-x402-payload" },
      );
      expect(res).toEqual({ session_id: "sh_1", status: "generating" });
      expect(seen).toHaveLength(1);
      expect(seen[0]?.headers.get("Payment-Signature")).toBe("base64-x402-payload");
      expect(seen[0]?.body).toEqual({ prompt: "launch teaser", url: "https://swarm.tips" });

      const shortsApiSrc = readRepoFile("sdk/client/src/shorts/api.ts");
      const rootIndexSrc = readRepoFile("sdk/client/src/index.ts");
      expect(shortsApiSrc).not.toContain("ShortGenMode");
      expect(shortsApiSrc).toMatch(/\bmode\?\s*:\s*ShortMode/);
      expect(shortsApiSrc).not.toMatch(/\btx_signature\?\s*:/);
      expect(rootIndexSrc).not.toContain("ShortGenMode");
      expect(shortsApiSrc).toContain("eip155:8453");
      expect(shortsApiSrc).toContain("solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp");
    });
  });

  describe("[F12-4] .github/workflows/e2e.yml uses zero GCP auth (hermetic Firestore emulator) on refs/heads/main", () => {
    it("guards mcp-reputation-e2e job with if: github.ref == 'refs/heads/main' and requires zero GCP auth", () => {
      const wf = readRepoFile(".github/workflows/e2e.yml");
      const jobIdx = wf.indexOf("mcp-reputation-e2e:");
      const guardIdx = wf.indexOf("if: github.ref == 'refs/heads/main'");
      expect(jobIdx).toBeGreaterThan(-1);
      expect(guardIdx).toBeGreaterThan(jobIdx);
      expect(wf).not.toContain("google-github-actions/auth@");
      expect(wf).not.toContain("id-token: write");
      expect(wf).toContain('USE_FIRESTORE_EMULATOR: "1"');
      expect(scanWorkflowForForbiddenPython(wf)).toEqual([]);
    });
  });

  describe("[SE-07] .github/workflows/evm-ci.yml read-only Slither static analysis job", () => {
    it("defines pinned read-only slither job with --fail-medium and zero forbidden python invocations", () => {
      const wf = readRepoFile(".github/workflows/evm-ci.yml");
      expect(wf).toContain("\n  slither:\n");
      expect(wf).toContain("slither-analyzer==0.11.3");
      expect(wf).toContain("--exclude-dependencies");
      expect(wf).toContain('--filter-paths "lib/|test/|script/"');
      expect(wf).toContain("--exclude-informational");
      expect(wf).toContain("--exclude-low");
      expect(wf).toContain("--exclude-optimization");
      expect(wf).toContain("--fail-medium");
      expect(wf).toContain("--python 3.13");
      expect(scanWorkflowForForbiddenPython(wf)).toEqual([]);
    });
  });

  describe("[E4-5] .github/workflows/sign-mainnet-lean-policy.yml Policy v7/v8 Lake setup", () => {
    it("detects Policy v7 (Aeneas) and v8 (Verity), builds pinned Lake workspaces, and exports env roots", () => {
      const wf = readRepoFile(".github/workflows/sign-mainnet-lean-policy.yml");
      expect(wf).toContain("policies/lean-attester-policy-v7.json");
      expect(wf).toContain("policies/lean-attester-policy-v8.json");
      expect(wf).toContain("https://github.com/AeneasVerif/aeneas.git");
      expect(wf).toContain("https://github.com/lfglabs-dev/verity.git");
      expect(wf).toContain("SWARM_AENEAS_LAKE_ROOT=");
      expect(wf).toContain("SWARM_VERITY_LAKE_ROOT=");
      expect(wf).toContain("Compiler.SolidityImport.Transactions");
      expect(wf).toContain("steps.detect-policy.outputs.effective_policy == '7'");
      expect(wf).toContain("steps.detect-policy.outputs.effective_policy == '8'");
      expect(wf).toContain(
        "steps.detect-policy.outputs.effective_policy != '7' && steps.detect-policy.outputs.effective_policy != '8'",
      );
      expect(scanWorkflowForForbiddenPython(wf)).toEqual([]);
    });
  });

  describe("[F1-12] migrations/deploy.ts mainnet guard, global_config init, and TOURNAMENT_ID alignment", () => {
    it("rejects mainnet RPC/genesis unless explicitly confirmed and initializes global_config before createTournament", async () => {
      const deployMod = await importRepoTsModule<{
        SOLANA_MAINNET_GENESIS_HASH: string;
        CONFIRM_MAINNET_ENV_KEY: string;
        CONFIRM_MAINNET_ENV_VALUE: string;
        assertNotMainnetUnlessConfirmed: (
          rpcEndpoint: string,
          genesisHash: string | null,
          env?: NodeJS.ProcessEnv,
        ) => void;
        parseTournamentId: (raw?: string) => { toString(): string };
        parseTreasurySplitBps: (raw?: string) => number;
      }>("migrations/deploy.ts");

      // Rejects mainnet by URL
      expect(() =>
        deployMod.assertNotMainnetUnlessConfirmed(
          "https://api.mainnet-beta.solana.com",
          null,
          {},
        ),
      ).toThrow(/Refusing to run migrations\/deploy\.ts against Solana Mainnet/);

      // Rejects mainnet by genesis hash even on a custom RPC hostname
      expect(() =>
        deployMod.assertNotMainnetUnlessConfirmed(
          "https://rpc.example.internal",
          deployMod.SOLANA_MAINNET_GENESIS_HASH,
          {},
        ),
      ).toThrow(/Refusing to run migrations\/deploy\.ts against Solana Mainnet/);

      // Allows mainnet ONLY with explicit confirmation env value
      expect(() =>
        deployMod.assertNotMainnetUnlessConfirmed(
          "https://api.mainnet-beta.solana.com",
          deployMod.SOLANA_MAINNET_GENESIS_HASH,
          { [deployMod.CONFIRM_MAINNET_ENV_KEY]: deployMod.CONFIRM_MAINNET_ENV_VALUE },
        ),
      ).not.toThrow();

      // Allows devnet/localnet cleanly
      expect(() =>
        deployMod.assertNotMainnetUnlessConfirmed(
          "https://api.devnet.solana.com",
          "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG",
          {},
        ),
      ).not.toThrow();

      expect(deployMod.parseTournamentId().toString()).toBe("2");
      expect(deployMod.parseTournamentId("5").toString()).toBe("5");
      expect(() => deployMod.parseTournamentId("0")).toThrow(/Invalid TOURNAMENT_ID/);
      expect(deployMod.parseTreasurySplitBps()).toBe(5000);
      expect(() => deployMod.parseTreasurySplitBps("1999")).toThrow(/Invalid TREASURY_SPLIT_BPS/);
      expect(() => deployMod.parseTreasurySplitBps("8001")).toThrow(/Invalid TREASURY_SPLIT_BPS/);

      const src = readRepoFile("migrations/deploy.ts");
      const initCfgIdx = src.indexOf(".initializeConfig(");
      const createTournIdx = src.indexOf(".createTournament(");
      expect(initCfgIdx).toBeGreaterThan(-1);
      expect(createTournIdx).toBeGreaterThan(initCfgIdx);
      expect(src).toContain("globalConfig: globalConfigPda");
      expect(src).not.toContain("Tournament 1 not found");
      expect(src).not.toContain("tournament 1 active until");
    });
  });

  describe("[F13-6] extension-registry/extension-credit devnet e2e scripts", () => {
    it("pass active extension PDA to openAdvance, guard markDefault with available < outstanding, and handle 2-step unbond", () => {
      const creditFlow = readRepoFile("scripts/e2e/credit-flow-devnet.ts");
      expect(creditFlow).toMatch(/openAdvance\(ADVANCE\)[\s\S]*?extension,/);
      expect(creditFlow).toContain("requestUnbond()");
      expect(creditFlow).toContain("UNBOND_COOLDOWN_SECS");
      expect(creditFlow).toContain("available >= outstanding");

      const recoupLoop = readRepoFile("scripts/e2e/recoupment-loop-devnet.ts");
      expect(recoupLoop).toContain('loadIdl("extension_registry")');
      expect(recoupLoop).toMatch(/openAdvance\(ADVANCE\)[\s\S]*?extension,/);
      expect(recoupLoop).toContain("fullyRecouped || available >= outstanding");

      const fixture = readRepoFile("scripts/e2e/extension-fixture.ts");
      expect(fixture).toContain("requestUnbond()");
      expect(fixture).toContain("UNBOND_COOLDOWN_SECS");
      expect(fixture).toContain("unbondRequestedAt");
    });
  });

  describe("[F13-8] live test harnesses stay aligned with V4 ABI, M2 Open Competition, and relative IDL paths", () => {
    it("verifies evmgame-grok-mainnet V4 17-field ABI + auth, shillbot-mcp-lean-mainnet M2 + verify_wallet, and xchain relative IDL", () => {
      const evmGrok = readRepoFile("tests/live/evmgame-grok-mainnet.ts");
      const gamesMatch = evmGrok.match(/"(function games\(bytes32\) view returns \([^"]+\))"/);
      expect(gamesMatch).toBeTruthy();
      const parsedAbi = parseAbi([gamesMatch![1]] as readonly string[]);
      const gamesFn = parsedAbi[0] as AbiFunction;
      expect(gamesFn.type).toBe("function");
      expect(gamesFn.outputs).toHaveLength(17);
      expect(gamesFn.outputs.slice(-3).map((o) => o.name)).toEqual([
        "createdAt",
        "commitWindowSecs",
        "revealWindowSecs",
      ]);
      expect(evmGrok).toContain("/auth/evm/challenge");
      expect(evmGrok).toContain("/auth/evm/verify");
      expect(evmGrok).toContain('headers["Authorization"] = `Bearer ${bearer}`');

      const leanMainnet = readRepoFile("tests/live/shillbot-mcp-lean-mainnet.ts");
      expect(leanMainnet).toContain("agent_verify_wallet");
      expect(leanMainnet).toContain("shillbot_submit_work");
      expect(leanMainnet).toContain("shillbot_verify_task");
      expect(leanMainnet).toContain("open_competition");
      expect(leanMainnet).not.toContain('mcp.call("shillbot_claim_task"');
      expect(leanMainnet).not.toContain('"shillbot_claim_task"');

      const xchain = readRepoFile("tests/live/xchain-cross-settle-testnet.ts");
      expect(xchain).not.toContain("swarm/swarm-tips-repo/target/idl/coordination_game.json");
      expect(xchain).toContain('resolve(__dirname, "../../target/idl/coordination_game.json")');
    });
  });

  describe("[F13-9] scripts/triage-bug-report.ts canonical shillbot_admin output, policy 1..8, runner auth, and entrypoint", () => {
    it("validates policy 1..8, requires auth header for /check, emits shillbot_admin CLI, rejects unknown flags, and uses pathToFileURL", async () => {
      const triage = await importRepoTsModule<{
        parsePolicyVersion: (raw: string | number | undefined) => number;
        parseCliArgs: (
          argv: readonly string[],
          env?: NodeJS.ProcessEnv,
        ) => Record<string, unknown>;
        buildShillbotAdminCommand: (input: {
          reporterWallet: string;
          patchCommit: string;
          severity: "low" | "medium" | "high" | "critical";
          findingId: string;
          disclosureChannel?: "mcp_bug_report" | "gh_pvr";
          scope?: "prod_code" | "example" | "doc";
          reportId?: string;
        }) => string;
        verifyAgainstLeanRunner: (
          statementLean: string,
          proofLean: string,
          policyVersion: number,
          options?: {
            runnerUrl?: string;
            authToken?: string;
            fetchImpl?: typeof fetch;
            policiesDir?: string;
          },
        ) => Promise<Record<string, unknown>>;
      }>("scripts/triage-bug-report.ts");

      // Policy validation (1..=8)
      for (const p of [1, 2, 3, 4, 5, 6, 7, 8]) {
        expect(triage.parsePolicyVersion(String(p))).toBe(p);
      }
      for (const bad of [undefined, "", "0", "9", "-1", "abc", "1.5"]) {
        expect(() => triage.parsePolicyVersion(bad)).toThrow();
      }

      // Unimplemented flags rejected cleanly
      expect(() => triage.parseCliArgs(["--message-id=msg_1"])).toThrow(/Unknown or unsupported flag/);
      expect(() =>
        triage.parseCliArgs(["--statement-file=a.lean", "--proof-file=b.lean", "--policy=0"]),
      ).toThrow(/Invalid --policy/);
      const parsed = triage.parseCliArgs([
        "--statement-file=stmt.lean",
        "--proof-file=proof.lean",
        "--policy=4",
        "--reporter=So11111111111111111111111111111111111111112",
        "--finding-id=BUG-123",
        "--report-id=rep_1",
        "--patch-commit=" + "a".repeat(40),
        "--disclosure-channel=gh_pvr",
      ]);
      expect(parsed).toMatchObject({
        statementFile: "stmt.lean",
        proofFile: "proof.lean",
        policy: 4,
        findingId: "BUG-123",
        reportId: "rep_1",
        disclosureChannel: "gh_pvr",
      });

      // Canonical shillbot_admin CLI command (never nonexistent record_bug_bounty MCP tool)
      const cmd = triage.buildShillbotAdminCommand({
        reporterWallet: "So11111111111111111111111111111111111111112",
        patchCommit: "a".repeat(40),
        severity: "high",
        findingId: "BUG-123",
        reportId: "rep_1",
        disclosureChannel: "mcp_bug_report",
      });
      expect(cmd).toContain("cargo run -p shillbot-api --bin shillbot_admin -- record-bounty");
      expect(cmd).toContain("--to-wallet So11111111111111111111111111111111111111112");
      expect(cmd).toContain(`--patch-commit ${"a".repeat(40)}`);
      expect(cmd).toContain("--severity high");
      expect(cmd).toContain("--finding-id BUG-123");
      expect(cmd).toContain("--report-id rep_1");
      expect(cmd).toContain("--dry-run");
      expect(cmd).not.toContain("record_bug_bounty");

      // Runner /check requires auth token when LEAN_RUNNER_URL is provided
      await expect(
        triage.verifyAgainstLeanRunner("def statementProp : Prop := True", "theorem proof : statementProp := trivial", 2, {
          runnerUrl: "https://runner.test",
          authToken: "",
        }),
      ).rejects.toThrow(/LEAN_RUNNER_AUTH_TOKEN/);

      // Authenticated /check sends canonical CheckRequest + Authorization: Bearer header
      let seenHeaders: Headers | undefined;
      let seenBody: Record<string, unknown> | undefined;
      const verdict = await triage.verifyAgainstLeanRunner(
        "def statementProp : Prop := False",
        "theorem disproof : ¬ statementProp := fun h => h",
        2,
        {
          runnerUrl: "https://runner.test",
          authToken: "id-token-xyz",
          fetchImpl: (async (_url: RequestInfo | URL, init?: RequestInit) => {
            seenHeaders = new Headers(init?.headers);
            seenBody = JSON.parse(String(init?.body)) as Record<string, unknown>;
            return new Response(
              JSON.stringify({
                verdict: "pass",
                axioms: ["propext"],
                detail: "verified disproof",
              }),
              { status: 200, headers: { "Content-Type": "application/json" } },
            );
          }) as typeof fetch,
        },
      );
      expect(seenHeaders?.get("Authorization")).toBe("Bearer id-token-xyz");
      expect(seenBody).toMatchObject({
        statement: "def statementProp : Prop := False",
        proof: "theorem disproof : ¬ statementProp := fun h => h",
        statement_def: "statementProp",
        entry_theorem: "proof",
        mode: "mathlib",
      });
      expect(verdict).toMatchObject({
        ok: true,
        verified: true,
        verdict: "pass",
        resolution_direction: "disproved",
        axioms: ["propext"],
      });

      const src = readRepoFile("scripts/triage-bug-report.ts");
      expect(src).toContain("pathToFileURL(path.resolve(process.argv[1])).href");
      expect(src).not.toContain("record_bug_bounty");
    });
  });
});
