import { ed25519 } from "@noble/curves/ed25519.js";
import bs58 from "bs58";
import {
  chmodSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import { SwarmAgent } from "../src/agent.js";
import {
  ensureCoalitionIdentitySigner,
  resolveCoalitionIdentityPath,
} from "../src/cli/dag.js";
import { writeSecureKeypairFile } from "../src/cli/keyfile.js";
import { extractLeanWorkspaceSpec } from "../src/cli/lean-init.js";
import { runSwarmCli } from "../src/cli/swarm.js";
import {
  CANONICAL_SUBLEMMA_DAG_URL,
  CoalitionDagClient,
  exportDagJsonl,
  validateDagSlug,
  type DagJsonlRecord,
  type SublemmaDagManifest,
} from "../src/dag/index.js";
import { SwarmClientError } from "../src/errors.js";

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(TEST_DIR, "../../..");
const CANONICAL_DAG_FIXTURE_PATH = resolve(
  REPO_ROOT,
  "tests/fixtures/lean/catalog/sublemma-dag.json",
);

const SAMPLE_V2_MANIFEST: SublemmaDagManifest = {
  schema: "swarm.coalition-sublemma-dag/v2",
  generated_at: "2026-12-29",
  lean_toolchain: "leanprover/lean4:v4.33.0-rc2",
  policy_version: 4,
  tracks: [
    {
      id: "frontier-accord",
      title: "Accord v2 Frontier",
    },
    {
      id: "quantum-pcp",
      title: "Quantum PCP",
    },
  ],
  nodes: [
    {
      slug: "apex-conjecture",
      track_id: "frontier-accord",
      title: "Open Apex Conjecture",
      role: "open-apex",
      level: 0,
      status: "open-problem",
      math_status: "open-problem",
      formalization_status: "open",
      bidirectional: true,
      lean_policy: 4,
      defs_module: "SwarmProofs.Chains.Frontier.Defs.V1",
      prop_symbol: "SwarmProofs.Chains.Frontier.Defs.V1.ApexProp",
      statement_sha256: "a".repeat(64),
      statement_lean: "-- @lean-policy: 4\n-- swarm:polarity=bidirectional\ndef statementProp : Prop := True\n",
      world_record: "Open as of Dec 2026",
    },
    {
      slug: "mid-sublemma",
      track_id: "frontier-accord",
      title: "Intermediate Sub-Lemma",
      role: "open-sublemma",
      level: 1,
      status: "open-problem",
      bidirectional: true,
      lean_policy: 4,
      direction: "downward",
      logical_implication: "apex-conjecture -> mid-sublemma",
      statement_sha256: "b".repeat(64),
      statement_lean: "-- @lean-policy: 4\n-- swarm:polarity=bidirectional\ndef statementProp : Prop := True\n",
      world_record: "Intermediate slice",
    },
    {
      slug: "upward-blueprint-bridge",
      track_id: "quantum-pcp",
      title: "Upward Blueprint Bridge Lemma",
      role: "blueprint-lemma",
      level: 1,
      math_status: "open-problem",
      formalization_status: "blueprint-open",
      bidirectional: false,
      lean_policy: 4,
      defs_module: "SwarmProofs.Chains.QuantumInfo.Defs.V1",
      prop_symbol: "SwarmProofs.Chains.QuantumInfo.Defs.V1.BridgeProp",
      direction: "upward",
      logical_implication: "upward-blueprint-bridge -> apex-conjecture",
      upward_blueprints: [
        {
          id: "bp-1",
          title: "Upward Bridge to Apex",
          target_slug: "apex-conjecture",
          direction: "upward",
        },
      ],
      statement_sha256: "c".repeat(64),
      statement_lean: "-- @lean-policy: 4\ndef statementProp : Prop := True\n",
      world_record: "Blueprint target",
    },
    {
      slug: "foundation-rung-1",
      track_id: "quantum-pcp",
      title: "Published Foundation Theorem",
      role: "foundation-rung",
      level: 3,
      status: "published-theorem",
      bidirectional: false,
      lean_policy: 4,
      statement_sha256: "d".repeat(64),
      statement_lean: "-- @lean-policy: 4\ndef statementProp : Prop := True\n",
    },
  ],
  edges: [
    {
      id: "e-down",
      track_id: "frontier-accord",
      from: "apex-conjecture",
      to: "mid-sublemma",
      kind: "implies",
      label: "Apex implies mid",
      bidirectional_contrapositive: true,
    },
    {
      id: "e-up",
      track_id: "quantum-pcp",
      from: "upward-blueprint-bridge",
      to: "apex-conjecture",
      kind: "upward-implies",
      direction: "upward",
      label: "Upward bridge implies apex",
    },
  ],
};

function makeIo(opts: {
  fetch?: typeof fetch;
  env?: Record<string, string | undefined>;
  cwd?: string;
  spawn?: Parameters<typeof runSwarmCli>[1] extends infer T
    ? T extends { spawn?: infer S }
      ? S
      : never
    : never;
} = {}) {
  const stdoutChunks: string[] = [];
  const stderrChunks: string[] = [];
  return {
    io: {
      stdout: {
        isTTY: false,
        write: (s: string) => {
          stdoutChunks.push(s);
          return true;
        },
      },
      stderr: {
        write: (s: string) => {
          stderrChunks.push(s);
          return true;
        },
      },
      env: opts.env ?? {},
      fetch: opts.fetch,
      cwd: opts.cwd,
      spawn: opts.spawn,
    },
    get stdout() {
      return stdoutChunks.join("");
    },
    get stderr() {
      return stderrChunks.join("");
    },
  };
}

describe("CoalitionDagClient (zero-Web3 pure-HTTP subpath)", () => {
  it("has zero node:* imports and zero bare fetch() calls in src/dag/index.ts", () => {
    const src = readFileSync(resolve(TEST_DIR, "../src/dag/index.ts"), "utf8");
    expect(src).not.toMatch(/from\s+["']node:/);
    expect(src).not.toContain("@solana/web3.js");
    expect(src).not.toContain("@coral-xyz/anchor");
    expect(src).not.toContain("viem");
    expect(src).not.toMatch(/(?<![A-Za-z0-9_$.])fetch\(/);
  });

  it("fetches static manifest (zero auth) and live /v1/dag/{nodes,proofs,leaderboard}", async () => {
    const calls: Array<{ url: string; method: string; auth: string | null }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const auth = new Headers(init?.headers).get("Authorization");
      calls.push({ url, method: init?.method ?? "GET", auth });

      if (url === CANONICAL_SUBLEMMA_DAG_URL) {
        return new Response(JSON.stringify(SAMPLE_V2_MANIFEST), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.startsWith("https://api.shillbot.org/v1/dag/nodes?")) {
        return new Response(JSON.stringify({ nodes: [SAMPLE_V2_MANIFEST.nodes[0]], total: 1 }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url === "https://api.shillbot.org/v1/dag/nodes") {
        return new Response(JSON.stringify(SAMPLE_V2_MANIFEST), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url === "https://api.shillbot.org/v1/dag/nodes/apex-conjecture") {
        return new Response(JSON.stringify(SAMPLE_V2_MANIFEST.nodes[0]), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.startsWith("https://api.shillbot.org/v1/dag/proofs")) {
        return new Response(JSON.stringify({ proofs: [{ slug: "apex-conjecture" }], total: 1 }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url === "https://api.shillbot.org/v1/dag/leaderboard") {
        return new Response(JSON.stringify({ entries: [{ lab_name: "TestLab", verified_proofs: 3 }] }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      return new Response("not found", { status: 404 });
    });

    const client = new CoalitionDagClient({
      fetch: mockFetch as unknown as typeof fetch,
      getToken: () => "should-not-be-sent-on-public-reads",
    });

    const staticManifest = await client.fetchManifest();
    expect(staticManifest.schema).toBe("swarm.coalition-sublemma-dag/v2");
    expect(staticManifest.nodes).toHaveLength(4);

    const liveManifest = await client.fetchManifest({ live: true });
    expect(liveManifest.nodes).toHaveLength(4);

    const staticFiltered = await client.listNodes({
      track: "frontier-accord",
      bidirectional: true,
      q: "intermediate",
      live: false,
    });
    expect(staticFiltered.nodes.map((n) => n.slug)).toEqual(["mid-sublemma"]);
    expect(staticFiltered.nodes[0].upward_targets).toEqual(["apex-conjecture"]);

    const liveFiltered = await client.listNodes({
      track: "frontier-accord",
      role: "open-apex",
      status: "open",
      bidirectional: true,
      q: "apex",
    });
    expect(liveFiltered.nodes).toHaveLength(1);

    const staticNode = await client.getNode("upward-blueprint-bridge", { live: false });
    expect(staticNode.upward_targets).toEqual(["apex-conjecture"]);
    expect(staticNode.defs_module).toBe("SwarmProofs.Chains.QuantumInfo.Defs.V1");

    const liveNode = await client.getNode("apex-conjecture");
    expect(liveNode.slug).toBe("apex-conjecture");

    const proofs = await client.listProofs({
      slug: "apex-conjecture",
      track: "frontier-accord",
      lab: "TestLab",
      model: "deepseek-prover",
      limit: 10,
    });
    expect(proofs.proofs).toHaveLength(1);

    const lb = await client.getLeaderboard();
    expect(lb.entries?.[0]?.verified_proofs).toBe(3);

    // Every read call must be strictly zero-auth!
    for (const c of calls) {
      expect(c.auth).toBeNull();
    }

    // Reject path traversal & unknown static node
    await expect(client.getNode("../etc/passwd")).rejects.toThrow(SwarmClientError);
    await expect(client.getNode("missing-node", { live: false })).rejects.toMatchObject({
      status: 404,
      errorCode: "not_found",
    });
  });

  it("authenticates verifyProof and proposeSublemma with Bearer JWT and validates inputs", async () => {
    const seen: Array<{ url: string; auth: string | null; body: unknown }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      seen.push({
        url: String(input),
        auth: new Headers(init?.headers).get("Authorization"),
        body: init?.body ? JSON.parse(String(init.body)) : null,
      });
      if (String(input).endsWith("/verify")) {
        return new Response(
          JSON.stringify({
            ok: true,
            status: "verified",
            verified: true,
            receipt: { schema: "coalition-receipt/v1", slug: "apex-conjecture", status: "verified" },
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return new Response(
        JSON.stringify({
          ok: true,
          status: "accepted",
          proposed_slug: "new-upward-lemma",
          direction: "upward",
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    });

    const client = new CoalitionDagClient({
      fetch: mockFetch as unknown as typeof fetch,
      getToken: () => "jwt-coalition-123",
    });

    const vRes = await client.verifyProof("apex-conjecture", {
      proof_lean: "theorem proof : statementProp := trivial",
      polarity: "proof",
      lab_name: "OpenLab",
      model_name: "goedel-v2",
      harness_name: "lean-4.33",
      burst_use_credits: true,
    });
    expect(vRes.receipt?.schema).toBe("coalition-receipt/v1");

    const pRes = await client.proposeSublemma("apex-conjecture", {
      proposed_slug: "new-upward-lemma",
      title: "Upward Lemma",
      direction: "upward",
      statement_lean: "def statementProp : Prop := True",
      nonvacuous_lean: "example : statementProp := trivial",
      reduction_lean: "theorem red : statementProp -> True := fun _ => trivial",
      lab_name: "OpenLab",
      model_name: "goedel-v2",
    });
    expect(pRes.proposed_slug).toBe("new-upward-lemma");

    expect(seen[0]).toMatchObject({
      url: "https://api.shillbot.org/v1/dag/nodes/apex-conjecture/verify",
      auth: "Bearer jwt-coalition-123",
    });
    expect(seen[1]).toMatchObject({
      url: "https://api.shillbot.org/v1/dag/nodes/apex-conjecture/propose-sublemma",
      auth: "Bearer jwt-coalition-123",
    });

    await expect(
      client.verifyProof("apex-conjecture", { proof_lean: "   " }),
    ).rejects.toThrow(SwarmClientError);
    await expect(
      client.proposeSublemma("apex-conjecture", {
        proposed_slug: "../evil",
        title: "Bad",
        direction: "upward",
        statement_lean: "x",
        nonvacuous_lean: "y",
        reduction_lean: "z",
      }),
    ).rejects.toThrow(SwarmClientError);
  });

  it("exportDagJsonl is deterministic and exports canonical fields across both v1 catalog and v2 blueprints", () => {
    const out1 = exportDagJsonl(SAMPLE_V2_MANIFEST);
    const out2 = exportDagJsonl(SAMPLE_V2_MANIFEST);
    expect(out1).toBe(out2);

    const records = out1
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line) as DagJsonlRecord);
    expect(records).toHaveLength(4);
    expect(Object.keys(records[0])).toEqual([
      "slug",
      "track_id",
      "title",
      "role",
      "math_status",
      "formalization_status",
      "bidirectional",
      "lean_policy",
      "defs_module",
      "prop_symbol",
      "statement_sha256",
      "statement_lean",
      "world_record",
      "upward_targets",
      "downward_children",
    ]);

    const apex = records.find((r) => r.slug === "apex-conjecture")!;
    expect(apex.downward_children).toEqual(["mid-sublemma", "upward-blueprint-bridge"]);
    expect(apex.defs_module).toBe("SwarmProofs.Chains.Frontier.Defs.V1");

    const bp = records.find((r) => r.slug === "upward-blueprint-bridge")!;
    expect(bp.role).toBe("blueprint-lemma");
    expect(bp.upward_targets).toEqual(["apex-conjecture"]);

    const openOnly = exportDagJsonl(SAMPLE_V2_MANIFEST, { openOnly: true })
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l) as DagJsonlRecord);
    expect(openOnly.some((r) => r.role === "foundation-rung")).toBe(false);
    expect(openOnly).toHaveLength(3);

    // Real catalog fixture export check
    const realManifest = JSON.parse(
      readFileSync(CANONICAL_DAG_FIXTURE_PATH, "utf8"),
    ) as SublemmaDagManifest;
    const realJsonl = exportDagJsonl(realManifest);
    const realRecords = realJsonl
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l) as DagJsonlRecord);
    expect(realRecords.length).toBe(realManifest.nodes.length);
    expect(realRecords.length).toBeGreaterThanOrEqual(50);
  });

  it("wires SwarmAgent.dag facade and Code Mode dag_* tool map entries", async () => {
    const mockFetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes("/v1/dag/nodes/apex-conjecture")) {
        return new Response(JSON.stringify(SAMPLE_V2_MANIFEST.nodes[0]), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      return new Response(JSON.stringify({ nodes: SAMPLE_V2_MANIFEST.nodes }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });

    const agent = new SwarmAgent({
      token: "jwt-agent-test",
      fetch: mockFetch as unknown as typeof fetch,
    });
    const list = await agent.dag.listNodes();
    expect(list.nodes).toHaveLength(4);

    const map = agent.codemode.createToolMap({ allowMutations: true });
    expect(map.tools.dag_list_nodes?.permission).toBe("read");
    expect(map.tools.dag_get_node?.permission).toBe("read");
    expect(map.tools.dag_verify_proof?.permission).toBe("mutation");
    expect(map.tools.dag_propose_sublemma?.permission).toBe("mutation");
    const node = (await map.call("dag_get_node", { slug: "apex-conjecture" })) as { slug: string };
    expect(node.slug).toBe("apex-conjecture");

    // F1: burst_use_credits=true requires allowSpend=true in Code Mode
    await expect(
      map.call("dag_verify_proof", {
        slug: "apex-conjecture",
        proof_lean: "theorem proof : statementProp := trivial",
        burst_use_credits: true,
      }),
    ).rejects.toThrow(/allowSpend: true/i);

    // F11: invalid polarity throws INVALID_ARGUMENT rather than silently coercing
    await expect(
      map.call("dag_verify_proof", {
        slug: "apex-conjecture",
        proof_lean: "theorem proof : statementProp := trivial",
        polarity: "bogus",
      }),
    ).rejects.toThrow(/Invalid polarity/i);

    // Allowed when allowSpend=true
    const spendMap = agent.codemode.createToolMap({ allowMutations: true, allowSpend: true });
    await expect(
      spendMap.call("dag_verify_proof", {
        slug: "apex-conjecture",
        proof_lean: "theorem proof : statementProp := trivial",
        polarity: "proof",
        burst_use_credits: true,
      }),
    ).resolves.toBeDefined();
  });

  it("F6: validates custom manifestUrl against SSRF and tolerates malformed manifest entries", () => {
    for (const badUrl of [
      "http://169.254.169.254/latest/meta-data",
      "http://localhost:8080/sublemma-dag.json",
      "https://metadata.google.internal/dag.json",
      "file:///etc/passwd",
    ]) {
      expect(
        () => new CoalitionDagClient({ manifestUrl: badUrl }),
        `expected SSRF/unsafe manifestUrl "${badUrl}" to throw`,
      ).toThrow(SwarmClientError);
    }

    const localClient = new CoalitionDagClient({
      manifestUrl: "http://127.0.0.1:8787/sublemma-dag.json",
      allowLocalhostHttp: true,
      manifestTimeoutMs: 5_000,
    });
    expect(localClient.manifestUrl).toBe("http://127.0.0.1:8787/sublemma-dag.json");
    expect(localClient.manifestTimeoutMs).toBe(5_000);

    // Malformed nodes in a manifest must not crash exportDagJsonl
    const malformed = {
      schema: "swarm.coalition-sublemma-dag/v2",
      tracks: [],
      nodes: [
        null,
        { slug: 123, track_id: null },
        SAMPLE_V2_MANIFEST.nodes[0],
      ] as unknown as SublemmaDagManifest["nodes"],
      edges: [null, { from: 1, to: 2 }] as unknown as SublemmaDagManifest["edges"],
    };
    const jsonl = exportDagJsonl(malformed);
    expect(jsonl.trim().split("\n")).toHaveLength(1);
  });
});

describe("Local 0600 Ed25519 Coalition identity key generation", () => {
  it("auto-generates a 0600 Ed25519 keypair under XDG_CONFIG_HOME, reuses it, and verifies Ed25519 signatures", async () => {
    const tempRoot = mkdtempSync(join(tmpdir(), "swarm-coalition-id-"));
    try {
      const env = { XDG_CONFIG_HOME: tempRoot };
      const expectedPath = resolve(tempRoot, "swarm-tips", "coalition-id.json");
      expect(resolveCoalitionIdentityPath(env)).toBe(expectedPath);

      const first = ensureCoalitionIdentitySigner(env);
      expect(first.created).toBe(true);
      expect(first.identityPath).toBe(expectedPath);
      expect(existsSync(expectedPath)).toBe(true);

      if (process.platform !== "win32") {
        expect(statSync(expectedPath).mode & 0o777).toBe(0o600);
      }

      const raw = JSON.parse(readFileSync(expectedPath, "utf8")) as number[];
      expect(raw).toHaveLength(64);
      const pubBytes = bs58.decode(first.signer.address);
      expect(pubBytes).toHaveLength(32);

      // Sign a canonical 64-hex auth nonce and verify with @noble/curves/ed25519!
      const nonce = "a".repeat(64);
      const msgBytes = new TextEncoder().encode(nonce);
      const sigBytes = await first.signer.signMessage(msgBytes);
      expect(sigBytes).toHaveLength(64);
      expect(ed25519.verify(sigBytes, msgBytes, pubBytes)).toBe(true);

      // Second call reuses the persisted identity without regenerating
      const second = ensureCoalitionIdentitySigner(env);
      expect(second.created).toBe(false);
      expect(second.signer.address).toBe(first.signer.address);

      // SWARM_COALITION_ID_PATH overrides XDG_CONFIG_HOME
      const customPath = join(tempRoot, "custom-id.json");
      const custom = ensureCoalitionIdentitySigner({
        XDG_CONFIG_HOME: tempRoot,
        SWARM_COALITION_ID_PATH: customPath,
      });
      expect(custom.identityPath).toBe(customPath);
      expect(custom.created).toBe(true);

      // Rejects insecure permissions (0644) and symlinks!
      if (process.platform !== "win32") {
        chmodSync(customPath, 0o644);
        expect(() =>
          ensureCoalitionIdentitySigner({ SWARM_COALITION_ID_PATH: customPath }),
        ).toThrow(/insecure permissions/i);
      }
      const linkPath = join(tempRoot, "link-id.json");
      symlinkSync(expectedPath, linkPath);
      expect(() =>
        ensureCoalitionIdentitySigner({ SWARM_COALITION_ID_PATH: linkPath }),
      ).toThrow(/symbolic link/i);

      // F7: concurrent first-run EEXIST race falls back to reading the winning keyfile
      const racePath = join(tempRoot, "race-id.json");
      const raceRes = ensureCoalitionIdentitySigner(
        { SWARM_COALITION_ID_PATH: racePath },
        {
          writeKeypairFile: (filePath, content) => {
            // Simulate another process winning the atomic write right before us
            writeSecureKeypairFile(filePath, content, { force: false });
            const err = new Error("EEXIST: file already exists") as NodeJS.ErrnoException;
            err.code = "EEXIST";
            throw err;
          },
        },
      );
      expect(raceRes.created).toBe(false);
      expect(raceRes.identityPath).toBe(racePath);
      expect(bs58.decode(raceRes.signer.address)).toHaveLength(32);

      // F7: writeSecureKeypairFile refuses symlinked parent directory
      const realParent = join(tempRoot, "real-parent");
      writeSecureKeypairFile(join(realParent, "seed.json"), "[]\n", { force: false });
      const symlinkParent = join(tempRoot, "symlink-parent");
      symlinkSync(realParent, symlinkParent);
      expect(() =>
        writeSecureKeypairFile(join(symlinkParent, "new.json"), "[]\n", { force: false }),
      ).toThrow(/not a symbolic link/i);
    } finally {
      rmSync(tempRoot, { recursive: true, force: true });
    }
  });
});

describe("Unified CLI `swarm dag` subcommands", () => {
  it("supports list, show, export (stdout + --out), init (Policy v4), and local check", async () => {
    const workDir = mkdtempSync(join(tmpdir(), "swarm-dag-cli-"));
    try {
      const manifestPath = join(workDir, "sublemma-dag.json");
      writeFileSync(manifestPath, JSON.stringify(SAMPLE_V2_MANIFEST), "utf8");

      // 1. `swarm dag` bare help
      const helpRun = makeIo({ cwd: workDir });
      expect(await runSwarmCli(["dag"], helpRun.io)).toBe(0);
      expect(helpRun.stdout).toContain("Usage: swarm dag");

      // 2. `swarm dag list --open-only --manifest ... --json`
      const listRun = makeIo({ cwd: workDir });
      expect(
        await runSwarmCli(
          ["dag", "list", "--open-only", "--manifest", manifestPath, "--json"],
          listRun.io,
        ),
      ).toBe(0);
      const listJson = JSON.parse(listRun.stdout) as { count: number; nodes: Array<{ slug: string }> };
      expect(listJson.count).toBe(3);
      expect(listJson.nodes.map((n) => n.slug)).not.toContain("foundation-rung-1");

      // 3. `swarm dag show apex-conjecture --manifest ... --json`
      const showRun = makeIo({ cwd: workDir });
      expect(
        await runSwarmCli(
          ["dag", "show", "apex-conjecture", "--manifest", manifestPath, "--json"],
          showRun.io,
        ),
      ).toBe(0);
      expect(JSON.parse(showRun.stdout)).toMatchObject({
        slug: "apex-conjecture",
        downward_children: ["mid-sublemma", "upward-blueprint-bridge"],
      });

      // 4. `swarm dag export --format jsonl` to stdout AND `--out`
      const expStdout = makeIo({ cwd: workDir });
      expect(
        await runSwarmCli(
          ["dag", "export", "--format", "jsonl", "--open-only", "--manifest", manifestPath],
          expStdout.io,
        ),
      ).toBe(0);
      const stdoutLines = expStdout.stdout.trim().split("\n");
      expect(stdoutLines).toHaveLength(3);

      const outJsonlPath = join(workDir, "out", "dag.jsonl");
      const expFile = makeIo({ cwd: workDir });
      expect(
        await runSwarmCli(
          [
            "dag",
            "export",
            "--format",
            "jsonl",
            "--manifest",
            manifestPath,
            "--out",
            outJsonlPath,
            "--json",
          ],
          expFile.io,
        ),
      ).toBe(0);
      expect(JSON.parse(expFile.stdout)).toMatchObject({ ok: true, records: 4 });
      expect(readFileSync(outJsonlPath, "utf8").trim().split("\n")).toHaveLength(4);

      // 5. `swarm dag init apex-conjecture --dir ...`
      const initDir = join(workDir, "ws-apex");
      const initRun = makeIo({ cwd: workDir });
      expect(
        await runSwarmCli(
          ["dag", "init", "apex-conjecture", "--dir", initDir, "--manifest", manifestPath, "--json"],
          initRun.io,
        ),
      ).toBe(0);
      expect(JSON.parse(initRun.stdout)).toMatchObject({
        ok: true,
        slug: "apex-conjecture",
        lean_policy: 4,
        allows_disproof: true,
      });
      expect(readFileSync(join(initDir, "lean-toolchain"), "utf8").trim()).toBe(
        "leanprover/lean4:v4.33.0-rc2",
      );
      expect(readFileSync(join(initDir, "TargetStatement.lean"), "utf8")).toContain(
        "def _root_.SwarmVerifyTarget.statementProp : Prop := @_root_.statementProp",
      );
      expect(readFileSync(join(initDir, "lakefile.toml"), "utf8")).toContain('name = "SwarmProofs"');

      // 6. `swarm dag check apex-conjecture Solution.lean` with mocked local `lake`
      const proofFile = join(initDir, "Solution.lean");
      writeFileSync(proofFile, "import TargetStatement\ntheorem proof : statementProp := trivial\n", "utf8");
      const fakeSpawn = vi.fn(() => ({
        status: 0,
        stdout: "checked ok\n",
        stderr: "",
        pid: 1234,
        output: [null, "checked ok\n", ""],
        signal: null,
      })) as unknown as NonNullable<Parameters<typeof runSwarmCli>[1]>["spawn"];
      const checkRun = makeIo({ cwd: workDir, spawn: fakeSpawn });
      expect(
        await runSwarmCli(
          ["dag", "check", "apex-conjecture", proofFile, "--json"],
          checkRun.io,
        ),
      ).toBe(0);
      expect(JSON.parse(checkRun.stdout)).toMatchObject({
        ok: true,
        mode: "local",
        slug: "apex-conjecture",
      });
      expect(fakeSpawn).toHaveBeenCalledWith(
        "lake",
        ["build", "Solution"],
        expect.objectContaining({
          cwd: initDir,
          timeout: 240_000,
          maxBuffer: 16 * 1024 * 1024,
        }),
      );

      // F3: reject path-traversal slugs before manifest/fs access + protect existing --dir without --force
      for (const badSlug of [".", "..", "../escape", "a..b"]) {
        expect(() => validateDagSlug(badSlug)).toThrow(SwarmClientError);
        expect(() =>
          extractLeanWorkspaceSpec(
            { platform: 10, statement_lean: "def statementProp : Prop := True" },
            badSlug,
          ),
        ).toThrow(/path traversal/i);
      }
      const badInit = makeIo({ cwd: workDir });
      expect(
        await runSwarmCli(
          ["dag", "init", "../escape", "--manifest", manifestPath, "--json"],
          badInit.io,
        ),
      ).toBe(2);
      const badCheck = makeIo({ cwd: workDir });
      expect(
        await runSwarmCli(
          ["dag", "check", "../escape", proofFile, "--manifest", manifestPath, "--json"],
          badCheck.io,
        ),
      ).toBe(2);

      // F3: `swarm dag check --dir <existing-non-empty>` refuses overwrite without --force
      const userDir = join(workDir, "user-existing");
      const existingFile = join(userDir, "README.md");
      writeSecureKeypairFile(existingFile, "precious user notes\n", { force: false });
      const standaloneProof = join(workDir, "standalone.lean");
      writeFileSync(standaloneProof, "theorem proof : statementProp := trivial\n", "utf8");
      const protectedCheck = makeIo({ cwd: workDir, spawn: fakeSpawn });
      expect(
        await runSwarmCli(
          [
            "dag",
            "check",
            "apex-conjecture",
            standaloneProof,
            "--dir",
            userDir,
            "--manifest",
            manifestPath,
            "--json",
          ],
          protectedCheck.io,
        ),
      ).toBe(2);
      expect(readFileSync(existingFile, "utf8")).toBe("precious user notes\n");

      // F12: `swarm dag list --open-only --manifest` filters out proved/solved v2 nodes
      const solvedManifest: SublemmaDagManifest = {
        ...SAMPLE_V2_MANIFEST,
        nodes: [
          ...SAMPLE_V2_MANIFEST.nodes,
          {
            slug: "solved-v2-node",
            track_id: "frontier-accord",
            title: "Already Proved Node",
            role: "open-sublemma",
            math_status: "open-problem",
            formalization_status: "proved",
            bidirectional: false,
            lean_policy: 4,
          },
        ],
      };
      const solvedManifestPath = join(workDir, "solved-dag.json");
      writeFileSync(solvedManifestPath, JSON.stringify(solvedManifest), "utf8");
      const openListRun = makeIo({ cwd: workDir });
      expect(
        await runSwarmCli(
          ["dag", "list", "--open-only", "--manifest", solvedManifestPath, "--json"],
          openListRun.io,
        ),
      ).toBe(0);
      const openSlugs = (JSON.parse(openListRun.stdout) as { nodes: Array<{ slug: string }> }).nodes.map(
        (n) => n.slug,
      );
      expect(openSlugs).not.toContain("solved-v2-node");
      expect(openSlugs).not.toContain("foundation-rung-1");
    } finally {
      rmSync(workDir, { recursive: true, force: true });
    }
  });

  it("supports zero-crypto-wallet `swarm dag verify`, `check --remote`, and `swarm dag propose` end-to-end", async () => {
    const workDir = mkdtempSync(join(tmpdir(), "swarm-dag-auth-"));
    try {
      const idPath = join(workDir, "coalition-id.json");
      const proofFile = join(workDir, "proof.lean");
      const stmtFile = join(workDir, "stmt.lean");
      const nvFile = join(workDir, "nv.lean");
      const redFile = join(workDir, "red.lean");
      writeFileSync(proofFile, "theorem proof : statementProp := trivial\n", "utf8");
      writeFileSync(stmtFile, "def statementProp : Prop := True\n", "utf8");
      writeFileSync(nvFile, "example : statementProp := trivial\n", "utf8");
      writeFileSync(redFile, "theorem red : statementProp → True := fun _ => trivial\n", "utf8");

      const nonce = "0123456789abcdef".repeat(4);
      let verifiedWallet: string | undefined;
      const seenRequests: Array<{ url: string; auth: string | null; body: Record<string, unknown> }> = [];

      const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        const auth = new Headers(init?.headers).get("Authorization");
        const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
        seenRequests.push({ url, auth, body });

        if (url.endsWith("/auth/challenge")) {
          return new Response(JSON.stringify({ nonce }), {
            status: 200,
            headers: { "Content-Type": "application/json" },
          });
        }
        if (url.endsWith("/auth/verify")) {
          const wallet = String(body.wallet);
          const sigBytes = bs58.decode(String(body.signature));
          const pubBytes = bs58.decode(wallet);
          expect(ed25519.verify(sigBytes, new TextEncoder().encode(nonce), pubBytes)).toBe(true);
          verifiedWallet = wallet;
          return new Response(JSON.stringify({ token: "jwt-from-coalition-ed25519" }), {
            status: 200,
            headers: { "Content-Type": "application/json" },
          });
        }
        if (url.endsWith("/v1/dag/nodes/collatz/verify")) {
          expect(auth).toBe("Bearer jwt-from-coalition-ed25519");
          return new Response(
            JSON.stringify({
              ok: true,
              status: "verified",
              verified: true,
              receipt: { schema: "coalition-receipt/v1", slug: "collatz", status: "verified" },
            }),
            { status: 200, headers: { "Content-Type": "application/json" } },
          );
        }
        if (url.endsWith("/v1/dag/nodes/collatz/propose-sublemma")) {
          expect(auth).toBe("Bearer jwt-from-coalition-ed25519");
          return new Response(
            JSON.stringify({
              ok: true,
              status: "accepted",
              proposed_slug: "collatz-upward-step",
              direction: "upward",
            }),
            { status: 200, headers: { "Content-Type": "application/json" } },
          );
        }
        return new Response("unexpected", { status: 404 });
      });

      // 1. `swarm dag verify` with ZERO SWARM_SOLANA_KEYPAIR_PATH / SWARM_AUTH_TOKEN!
      const verifyRun = makeIo({
        cwd: workDir,
        env: { SWARM_COALITION_ID_PATH: idPath },
        fetch: mockFetch as unknown as typeof fetch,
      });
      expect(
        await runSwarmCli(
          [
            "dag",
            "verify",
            "collatz",
            proofFile,
            "--polarity",
            "proof",
            "--lab",
            "DeepFormal",
            "--model",
            "prover-v2",
            "--harness",
            "lean-4.33",
            "--burst",
            "--json",
          ],
          verifyRun.io,
        ),
      ).toBe(0);
      expect(existsSync(idPath)).toBe(true);
      const verifyOut = JSON.parse(verifyRun.stdout);
      expect(verifyOut.receipt.schema).toBe("coalition-receipt/v1");
      expect(verifyOut.identity_wallet).toBe(verifiedWallet);
      expect(verifyOut.coalition_identity_path).toBe(idPath);

      const verifyPost = seenRequests.find((r) => r.url.endsWith("/v1/dag/nodes/collatz/verify"))!;
      expect(verifyPost.body).toMatchObject({
        polarity: "proof",
        lab_name: "DeepFormal",
        model_name: "prover-v2",
        harness_name: "lean-4.33",
        burst_use_credits: true,
      });

      // 2. `swarm dag check --remote` delegates cleanly to verify
      const remoteCheckRun = makeIo({
        cwd: workDir,
        env: { SWARM_COALITION_ID_PATH: idPath },
        fetch: mockFetch as unknown as typeof fetch,
      });
      expect(
        await runSwarmCli(
          ["dag", "check", "collatz", proofFile, "--remote", "--json"],
          remoteCheckRun.io,
        ),
      ).toBe(0);
      expect(JSON.parse(remoteCheckRun.stdout).verified).toBe(true);

      // 3. `swarm dag propose` reuses the persisted Coalition Ed25519 identity
      const proposeRun = makeIo({
        cwd: workDir,
        env: { SWARM_COALITION_ID_PATH: idPath },
        fetch: mockFetch as unknown as typeof fetch,
      });
      expect(
        await runSwarmCli(
          [
            "dag",
            "propose",
            "collatz",
            "--slug",
            "collatz-upward-step",
            "--title",
            "Collatz Upward Bridge",
            "--direction",
            "upward",
            "--statement",
            stmtFile,
            "--nonvacuous",
            nvFile,
            "--reduction",
            redFile,
            "--lab",
            "DeepFormal",
            "--model",
            "prover-v2",
            "--json",
          ],
          proposeRun.io,
        ),
      ).toBe(0);
      expect(JSON.parse(proposeRun.stdout)).toMatchObject({
        ok: true,
        proposed_slug: "collatz-upward-step",
        direction: "upward",
        identity_wallet: verifiedWallet,
      });
    } finally {
      rmSync(workDir, { recursive: true, force: true });
    }
  });
});
