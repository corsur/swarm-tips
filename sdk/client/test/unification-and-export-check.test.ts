import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import {
  CoordinationGameWebSocketClient,
  type WebSocketLike,
} from "../src/coordination-game/api.js";
import { SwarmClientError } from "../src/errors.js";
import { LEAN_POLICIES, LEAN_POLICY_VERSIONS } from "../src/generated/lean-policies.js";
import { HttpClient } from "../src/http.js";
import { InboxClient } from "../src/inbox/client.js";
import { MultiplayerClient } from "../src/multiplayer/index.js";
import { ShortsClient } from "../src/shorts/index.js";
import { validateLocalLeanExport } from "../src/cli/lean-export-check.js";
import { buildLeanWorkspaceFiles } from "../src/cli/lean-init.js";
import { runSwarmCli } from "../src/cli/swarm.js";

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
const SRC_ROOT = resolve(TEST_DIR, "../src");

const FORBIDDEN_WEB3_SPECIFIERS = [
  "@solana/web3.js",
  "@coral-xyz/anchor",
  "@switchboard-xyz/common",
  "viem",
];

function collectTransitiveStaticImports(entryAbsPath: string): string[] {
  const visited = new Set<string>();
  const externalSpecifiers = new Set<string>();
  const stack = [entryAbsPath];

  while (stack.length > 0) {
    const file = stack.pop()!;
    if (visited.has(file)) continue;
    visited.add(file);
    const src = readFileSync(file, "utf8");
    const importRe = /(?:^|\n)\s*(?:import|export)\s+(?:type\s+)?[\s\S]*?\bfrom\s+["']([^"']+)["']/g;
    let m: RegExpExecArray | null;
    while ((m = importRe.exec(src)) !== null) {
      const spec = m[1];
      if (spec.startsWith(".")) {
        const tsCandidate = resolve(dirname(file), spec.replace(/\.js$/, ".ts"));
        stack.push(tsCandidate);
      } else {
        externalSpecifiers.add(spec);
      }
    }
  }
  return [...externalSpecifiers];
}

describe("Zero-Web3 pure-HTTP subpath boundary guard", () => {
  const pureHttpEntries = [
    "multiplayer/index.ts",
    "shorts/index.ts",
    "comms/index.ts",
    "inbox/index.ts",
    "swarm/index.ts",
    "shillbot/api.ts",
    "coordination-game/api.ts",
  ];

  for (const relEntry of pureHttpEntries) {
    it(`subpath src/${relEntry} has ZERO transitive Web3 imports`, () => {
      const specs = collectTransitiveStaticImports(resolve(SRC_ROOT, relEntry));
      for (const forbidden of FORBIDDEN_WEB3_SPECIFIERS) {
        expect(
          specs.some((s) => s === forbidden || s.startsWith(`${forbidden}/`)),
          `${relEntry} unexpectedly imported Web3 package "${forbidden}" (imports: ${specs.join(", ")})`,
        ).toBe(false);
      }
    });
  }
});

describe("Single-source Lean policies & tasks init v1..v8 contract", () => {
  it("generates all policies v1..v8 from policies/ JSON with exact export-kernel workspaces", () => {
    expect(LEAN_POLICY_VERSIONS).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
    for (const policy of LEAN_POLICY_VERSIONS) {
      const spec = LEAN_POLICIES[policy];
      const files = buildLeanWorkspaceFiles(
        {
          platform: 10,
          lean_policy: policy,
          statement_lean: "-- swarm:polarity=bidirectional\ndef statementProp : Prop := True\n",
        },
        `camp:task-v${policy}`,
      );
      expect(files["lean-toolchain"]).toBe(`${spec.toolchain}\n`);
      expect(files["TargetStatement.lean"]).toContain(
        "def _root_.SwarmVerifyTarget.statementProp : Prop := @_root_.statementProp",
      );
      expect(files["Check.lean"]).toBeDefined();
      expect(files["Check.lean"]).toContain(
        "theorem swarm_verify_guard : SwarmVerifyTarget.statementProp := @_root_.proof",
      );
      expect(files["lakefile.toml"]).toContain('name = "Check"');
      if (spec.mode === "export-kernel") {
        expect(files["README.md"]).toContain("swarm_verify_guard");
        expect(files["README.md"]).not.toContain("nanoda");
      }
    }
  });
});

describe("Local streaming lean4export pre-upload validator", () => {
  function writeTempNdjson(lines: unknown[]): { dir: string; path: string } {
    const dir = mkdtempSync(join(tmpdir(), "swarm-export-check-"));
    const path = join(dir, "proof.ndjson");
    writeFileSync(path, `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`, "utf8");
    return { dir, path };
  }

  it("accepts valid positive export and rejects mistyped guard / disallowed axiom / malformed def.hints", async () => {
    const valid = writeTempNdjson([
      { in: 1, str: { pre: 0, str: "SwarmVerifyTarget" } },
      { in: 2, str: { pre: 1, str: "statementProp" } },
      { in: 3, str: { pre: 0, str: "swarm_verify_guard" } },
      { in: 4, str: { pre: 0, str: "propext" } },
      { ie: 1, const: { name: 2, us: [] } },
      { axiom: { name: 4, levelParams: [], type: 1 } },
      { def: { name: 2, levelParams: [], type: 1, value: 1, hints: { regular: 1 }, all: [2] } },
      { thm: { name: 3, levelParams: [], type: 1, value: 1 } },
    ]);
    try {
      const ok = await validateLocalLeanExport(valid.path, { allowsDisproof: false });
      expect(ok.ok).toBe(true);
      expect(ok.polarity).toBe("proof");
      expect(ok.axioms).toEqual(["propext"]);
    } finally {
      rmSync(valid.dir, { recursive: true, force: true });
    }

    const bad = writeTempNdjson([
      { in: 1, str: { pre: 0, str: "SwarmVerifyTarget" } },
      { in: 2, str: { pre: 1, str: "statementProp" } },
      { in: 3, str: { pre: 0, str: "swarm_verify_guard" } },
      { in: 4, str: { pre: 0, str: "RiemannHypothesis" } },
      { in: 5, str: { pre: 0, str: "sorryAx" } },
      { ie: 1, const: { name: 2, us: [] } },
      { ie: 2, const: { name: 4, us: [] } },
      { axiom: { name: 5, levelParams: [], type: 1 } },
      { def: { name: 2, levelParams: [], type: 1, value: 1, hints: "regular", all: [2] } },
      { thm: { name: 3, levelParams: [], type: 2, value: 2 } },
    ]);
    try {
      const fail = await validateLocalLeanExport(bad.path, { allowsDisproof: false });
      expect(fail.ok).toBe(false);
      expect(fail.errors.join("\n")).toContain("sorryAx");
      expect(fail.errors.join("\n")).toContain("malformed def.hints");
      expect(fail.errors.join("\n")).toContain("const RiemannHypothesis");
    } finally {
      rmSync(bad.dir, { recursive: true, force: true });
    }
  });

  it("validates real zstd-compressed export when zstd binary is available", async () => {
    const hasZstd = spawnSync("zstd", ["--version"]).status === 0;
    if (!hasZstd) return;
    const dir = mkdtempSync(join(tmpdir(), "swarm-zstd-check-"));
    try {
      const rawPath = join(dir, "proof.ndjson");
      const zstPath = join(dir, "proof.ndjson.zst");
      const lines = [
        { in: 1, str: { pre: 0, str: "SwarmVerifyTarget" } },
        { in: 2, str: { pre: 1, str: "statementProp" } },
        { in: 3, str: { pre: 0, str: "swarm_verify_guard" } },
        { ie: 1, const: { name: 2, us: [] } },
        { def: { name: 2, levelParams: [], type: 1, value: 1, hints: "abbrev", all: [2] } },
        { thm: { name: 3, levelParams: [], type: 1, value: 1 } },
      ];
      writeFileSync(rawPath, `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`, "utf8");
      const res = spawnSync("zstd", ["-q", rawPath, "-o", zstPath]);
      expect(res.status).toBe(0);

      const checked = await validateLocalLeanExport(zstPath);
      expect(checked.ok).toBe(true);
      expect(checked.polarity).toBe("proof");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("Canonical HTTP error envelope, /ws-ticket, Multiplayer, Shorts, Webhooks, and CLI", () => {
  it("HttpClient preserves errorCode, retryable, retryAfterSecs, and recovery", async () => {
    const mockFetch = vi.fn(async () =>
      new Response(
        JSON.stringify({
          error: "rate_limited",
          error_code: "rate_limited",
          message: "Daily quota reached",
          retryable: true,
          retry_after_secs: 4200,
          recovery: "Reuse upload_id",
        }),
        { status: 429, headers: { "Content-Type": "application/json", "Retry-After": "4200" } },
      ),
    );
    const http = new HttpClient({ baseUrl: "https://api.test", fetch: mockFetch });
    let caught: unknown;
    try {
      await http.get("/tasks/1");
    } catch (err) {
      caught = err;
    }
    expect(caught).toBeInstanceOf(SwarmClientError);
    const sce = caught as SwarmClientError;
    expect(sce.status).toBe(429);
    expect(sce.errorCode).toBe("rate_limited");
    expect(sce.retryable).toBe(true);
    expect(sce.retryAfterSecs).toBe(4200);
    expect(sce.recovery).toBe("Reuse upload_id");
  });

  it("CoordinationGameWebSocketClient mints single-use POST /ws-ticket when fetch is configured", async () => {
    const openedUrls: string[] = [];
    const mockFetch = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      expect(String(url)).toBe("https://api.coordination.game/ws-ticket");
      expect((init?.headers as Record<string, string>)?.Authorization).toBe("Bearer jwt-secret");
      return new Response(
        JSON.stringify({ ticket: "tkt_abc", expires_in_secs: 30, ws_path: "/ws?ticket=tkt_abc" }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    });
    const fakeWs = (url: string): WebSocketLike => {
      openedUrls.push(url);
      return {
        readyState: 1,
        onopen: null,
        onclose: null,
        onmessage: null,
        onerror: null,
        send: () => {},
        close: () => {},
      };
    };
    const ws = new CoordinationGameWebSocketClient({
      baseUrl: "https://api.coordination.game",
      token: "jwt-secret",
      fetch: mockFetch as unknown as typeof fetch,
      webSocket: fakeWs,
      useTicket: true,
    });
    await ws.connectWithTicket();
    expect(openedUrls).toEqual(["wss://api.coordination.game/ws?ticket=tkt_abc"]);
    ws.close();
  });

  it("MultiplayerClient, ShortsClient, and InboxClient webhooks route to canonical paths", async () => {
    const calls: Array<{ url: string; method: string }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({ url: String(input), method: init?.method ?? "GET" });
      return new Response(JSON.stringify({ ok: true, modes: [], shorts: [], deleted: true }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });

    const mp = new MultiplayerClient({
      baseUrl: "https://api.coordination.game",
      fetch: mockFetch,
      getToken: () => "tok-1",
    });
    await mp.listModes();
    await mp.getBehaviorIndex("split_or_steal");
    await mp.standby({ scenario: "split_or_steal" });
    await mp.pollTableState("tbl_1", { afterSeq: 2, waitMs: 5000 });

    const shorts = new ShortsClient({
      baseUrl: "https://api.shillbot.org",
      fetch: mockFetch,
    });
    await shorts.getStatus("short_123");
    await shorts.getCampaignShorts("camp_1");

    const inbox = new InboxClient({
      baseUrl: "https://mcp.swarm.tips",
      storage: null,
      fetchFn: mockFetch as unknown as typeof fetch,
      getToken: () => "tok-1",
    });
    await inbox.getWebhook();
    await inbox.registerWebhook("https://example.com/hook", ["inbox"]);
    await inbox.deleteWebhook();

    expect(calls).toEqual([
      { url: "https://api.coordination.game/v1/multiplayer/modes", method: "GET" },
      { url: "https://api.coordination.game/v1/multiplayer/behavior?scenario=split_or_steal", method: "GET" },
      { url: "https://api.coordination.game/v1/multiplayer/standby", method: "POST" },
      { url: "https://api.coordination.game/v1/multiplayer/table/tbl_1/state?after_seq=2&wait_ms=5000", method: "GET" },
      { url: "https://api.shillbot.org/shorts/short_123", method: "GET" },
      { url: "https://api.shillbot.org/campaigns/camp_1/shorts", method: "GET" },
      { url: "https://mcp.swarm.tips/internal/inbox/webhook", method: "GET" },
      { url: "https://mcp.swarm.tips/internal/inbox/webhook", method: "POST" },
      { url: "https://mcp.swarm.tips/internal/inbox/webhook", method: "DELETE" },
    ]);
  });

  it("CLI supports mp modes, mp behavior, webhooks get, and discovery search", async () => {
    const stdoutBuf: string[] = [];
    const stderrBuf: string[] = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/v1/multiplayer/modes")) {
        return new Response(JSON.stringify({ modes: [{ id: "dilemma_table" }], updated_at: "2026-12-06T00:00:00Z" }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.includes("/v1/multiplayer/behavior")) {
        return new Response(JSON.stringify({ profiles: [{ actor_key: "gpt", archetype: "cooperator" }], total_matches_recorded: 12 }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.includes("/internal/mcp/search")) {
        return new Response(JSON.stringify({ results: [{ name: "swarm-tips" }], corpus_size: 1 }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      return new Response(JSON.stringify({ configured: false }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });

    const io = {
      stdout: { write: (s: string) => { stdoutBuf.push(s); return true; } },
      stderr: { write: (s: string) => { stderrBuf.push(s); return true; } },
      env: { SWARM_AUTH_TOKEN: "tok-cli" },
      fetch: mockFetch as unknown as typeof fetch,
    };

    expect(await runSwarmCli(["mp", "modes", "--json"], io)).toBe(0);
    expect(stdoutBuf.join("")).toContain('"dilemma_table"');

    stdoutBuf.length = 0;
    expect(await runSwarmCli(["mp", "behavior", "--json"], io)).toBe(0);
    expect(stdoutBuf.join("")).toContain('"cooperator"');

    stdoutBuf.length = 0;
    expect(await runSwarmCli(["discovery", "search", "lean", "--json"], io)).toBe(0);
    expect(stdoutBuf.join("")).toContain('"swarm-tips"');

    stdoutBuf.length = 0;
    expect(await runSwarmCli(["webhooks", "get", "--json"], io)).toBe(0);
    expect(JSON.parse(stdoutBuf.join(""))).toEqual({ configured: false });
    expect(stderrBuf.join("")).toBe("");
  });
});
