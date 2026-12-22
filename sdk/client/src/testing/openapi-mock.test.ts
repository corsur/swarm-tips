import { readFileSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { CodeModeClient } from "../codemode/index.js";
import { ShillbotApiClient } from "../shillbot/api.js";
import {
  createOpenApiMockFetch,
  nullifyNullable,
  OpenApiContractError,
  validateOpenApiPayload,
  type OpenApiDocument,
} from "./index.js";

const __dirname = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(__dirname, "../../../..");
const OPENAPI_PATH = resolve(REPO_ROOT, "services/mcp-server/openapi.merged.json");
const SPEC = JSON.parse(readFileSync(OPENAPI_PATH, "utf8")) as OpenApiDocument;

const VALID_LIMITS = {
  caller_tier: "wallet_verified",
  batch_max_calls: 20,
  batch_per_min: 60,
  execute_allowed: true,
  execute_allow_mutations: true,
  execute_max_tool_calls: 20,
  execute_per_min: 20,
  execute_priority_slot: false,
  max_concurrent_subcalls: 4,
  max_reputation_rpc_subcalls: 5,
  max_response_bytes: 65536,
  next_tier: "reputable",
  upgrade_hint: null,
};

const VALID_PROOF = {
  task_id: "task-proof-1",
  campaign_id: "camp-1",
  slug: "lean-demo",
  title: "Lean Demo Proof",
  lean_policy: 5,
  solver_wallet: "So11111111111111111111111111111111111111112",
  reward_lamports: 10_000_000,
  verified_at: "2026-12-21T00:00:00Z",
  state: "finalized",
  artifact_sha256: "a".repeat(64),
  archive_status: "signed_deliverable",
  proof_url: "https://storage.googleapis.com/example/proof.lean",
  deliverable_url: "https://api.shillbot.org/tasks/task-proof-1/deliverable",
  agent_harness: "claude-code",
  axioms: [],
  axioms_unknown: false,
  child_sub_bounties: [],
  used_swarm_proofs: [],
};

describe("OpenAPI 3.1 contract mock validator (@swarm-tips/client/testing)", () => {
  it("accepts valid SDK requests and responses through CodeModeClient & ShillbotApiClient", async () => {
    const fetch = createOpenApiMockFetch(SPEC, {
      "POST /v1/code/search": (ctx) => {
        expect(ctx.body).toMatchObject({ query: "lean" });
        return {
          status: 200,
          body: {
            surface: "swarm",
            query: "lean",
            total_available: 1,
            caller_tier: "wallet_verified",
            limits: VALID_LIMITS,
            matches: [],
          },
        };
      },
      "GET /proofs": () => ({
        status: 200,
        body: {
          network: "mainnet",
          total_verified: 1,
          proofs: [VALID_PROOF],
          leaderboard: { by_wallet: [], by_model: [] },
        },
      }),
    });

    const code = new CodeModeClient({ baseUrl: "https://mcp.swarm.tips", fetch });
    const searchRes = await code.search({ query: "lean" });
    expect(searchRes.limits.batch_per_min).toBe(60);

    const shillbot = new ShillbotApiClient({ baseUrl: "https://api.shillbot.org", fetch });
    const rawProofs = await shillbot.http.request<{ proofs: Array<typeof VALID_PROOF>; total_verified: number }>("/proofs");
    expect(rawProofs.proofs[0].proof_url).toContain("proof.lean");
    expect(fetch.calls).toHaveLength(2);
  });

  it("catches drifted response field names (batch_rpm vs batch_per_min) under strictAdditionalProperties", async () => {
    const driftedLimits = { ...VALID_LIMITS, batch_rpm: 60 };
    delete (driftedLimits as Record<string, unknown>).batch_per_min;

    const fetch = createOpenApiMockFetch(SPEC, {
      "POST /v1/code/search": {
        status: 200,
        body: {
          surface: "swarm",
          query: "lean",
          total_available: 0,
          caller_tier: "wallet_verified",
          limits: driftedLimits,
          matches: [],
        },
      },
    });

    const code = new CodeModeClient({ baseUrl: "https://mcp.swarm.tips", fetch });
    let caught: unknown;
    try {
      await code.search({ query: "lean" });
    } catch (err) {
      caught = err;
    }
    expect(caught).toBeInstanceOf(Error);
    expect((caught as { cause?: unknown }).cause).toBeInstanceOf(OpenApiContractError);
    expect((caught as Error).message).toMatch(/batch_per_min/);
    expect((caught as Error).message).toMatch(/batch_rpm/);

    // Even if both `batch_per_min` AND an extra undeclared `batch_rpm` appear, strict mode catches it.
    const extraFieldFetch = createOpenApiMockFetch(SPEC, {
      "POST /v1/code/search": {
        status: 200,
        body: {
          surface: "swarm",
          query: "lean",
          total_available: 0,
          caller_tier: "wallet_verified",
          limits: { ...VALID_LIMITS, batch_rpm: 60 },
          matches: [],
        },
      },
    });
    const codeExtra = new CodeModeClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: extraFieldFetch,
    });
    await expect(codeExtra.search({ query: "lean" })).rejects.toThrow(/additional properties/);
  });

  it("nullifyNullable sets every OpenAPI nullable property (including proof_url) to null and stays schema-valid", () => {
    const nullified = nullifyNullable(SPEC, "#/components/schemas/VerifiedProofRecord", VALID_PROOF);
    expect(nullified.proof_url).toBeNull();
    expect(nullified.deliverable_url).toBeNull();
    expect(nullified.agent_harness).toBeNull();
    // Non-nullable required fields remain intact.
    expect(nullified.task_id).toBe("task-proof-1");
    expect(nullified.archive_status).toBe("signed_deliverable");
    expect(() =>
      validateOpenApiPayload(SPEC, "#/components/schemas/VerifiedProofRecord", nullified),
    ).not.toThrow();
  });

  it("rejects undocumented routes, invalid request bodies, and non-canonical 4xx error envelopes", async () => {
    const fetchUndoc = createOpenApiMockFetch(SPEC, {
      "GET /does-not-exist-in-openapi": { status: 200, body: {} },
    });
    await expect(fetchUndoc("https://mcp.swarm.tips/does-not-exist-in-openapi")).rejects.toThrow(
      /not documented in OpenAPI spec/,
    );

    const fetchBadReq = createOpenApiMockFetch(SPEC, {
      "POST /v1/code/search": { status: 200, body: {} },
    });
    await expect(
      fetchBadReq("https://mcp.swarm.tips/v1/code/search", {
        method: "POST",
        body: JSON.stringify({ bogus_param: 123 }),
      }),
    ).rejects.toThrow(OpenApiContractError);

    const fetchBadErr = createOpenApiMockFetch(SPEC, {
      "GET /proofs": { status: 500, body: { bogus_error_shape: 42 } },
    });
    await expect(fetchBadErr("https://api.shillbot.org/proofs")).rejects.toThrow(
      OpenApiContractError,
    );
  });

  it("guards against introducing globalThis.fetch monkey-patching in sdk/client unit tests", () => {
    const srcRoot = resolve(__dirname, "..");
    const offenders: string[] = [];
    function walk(dir: string) {
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const full = join(dir, entry.name);
        if (entry.isDirectory()) {
          walk(full);
        } else if (entry.name.endsWith(".test.ts") && full !== fileURLToPath(import.meta.url)) {
          const text = readFileSync(full, "utf8");
          if (/globalThis\.fetch\s*=/.test(text)) {
            offenders.push(full);
          }
        }
      }
    }
    walk(srcRoot);
    expect(offenders).toEqual([]);
  });

  it("keeps @swarm-tips/client/testing free of static Web3 imports (AGENTS.md pure-HTTP rule)", () => {
    const mockSource = readFileSync(resolve(__dirname, "openapi-mock.ts"), "utf8");
    for (const banned of ["@solana/web3.js", "@coral-xyz/anchor", "@switchboard-xyz/common", "viem"]) {
      expect(mockSource).not.toContain(banned);
    }
  });
});
