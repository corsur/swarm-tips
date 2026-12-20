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
    "codemode/index.ts",
    "shillbot/api.ts",
    "coordination-game/api.ts",
    "vow/index.ts",
    "x402/parse.ts",
    "generated/codemode-dts.ts",
    "generated/platform-constants.ts",
    "generated/swarm-comms-contract.ts",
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

  it("MED-19: validateLocalLeanExport passes -- to zstd for dash-prefixed filenames and terminates cleanly on large corrupt streams", async () => {
    const hasZstd = spawnSync("zstd", ["--version"]).status === 0;
    if (!hasZstd) return;
    const dir = mkdtempSync(join(tmpdir(), "swarm-zstd-med19-"));
    try {
      // 1. Filename starting with '-' MUST NOT be parsed as a zstd option flag
      const rawOk = join(dir, "ok.ndjson");
      const dashZst = join(dir, "-leading-dash.ndjson.zst");
      const validLines = [
        { in: 1, str: { pre: 0, str: "SwarmVerifyTarget" } },
        { in: 2, str: { pre: 1, str: "statementProp" } },
        { in: 3, str: { pre: 0, str: "swarm_verify_guard" } },
        { ie: 1, const: { name: 2, us: [] } },
        { def: { name: 2, levelParams: [], type: 1, value: 1, hints: "abbrev", all: [2] } },
        { thm: { name: 3, levelParams: [], type: 1, value: 1 } },
      ];
      writeFileSync(rawOk, `${validLines.map((l) => JSON.stringify(l)).join("\n")}\n`, "utf8");
      expect(spawnSync("zstd", ["-q", rawOk, "-o", dashZst]).status).toBe(0);

      const okRes = await validateLocalLeanExport(dashZst);
      expect(okRes.ok).toBe(true);
      expect(okRes.polarity).toBe("proof");

      // 2. Large (>256 KiB uncompressed) corrupt stream triggers early break at 5 errors without deadlock or bogus zstd exit-null error
      const rawBigBad = join(dir, "big-bad.ndjson");
      const bigBadZst = join(dir, "big-bad.ndjson.zst");
      const badChunk = `${"not-json-line-".repeat(20)}\n`.repeat(1500); // ~420 KiB > 64 KiB OS pipe buffer
      writeFileSync(rawBigBad, badChunk, "utf8");
      expect(spawnSync("zstd", ["-q", rawBigBad, "-o", bigBadZst]).status).toBe(0);

      const badRes = await validateLocalLeanExport(bigBadZst);
      expect(badRes.ok).toBe(false);
      expect(badRes.errors.length).toBeGreaterThanOrEqual(5);
      expect(badRes.errors.join("\n")).not.toContain("zstd decompression failed");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("MED-22 / LOW-11: HttpClient parses recovery_hints & request_id, subpaths re-export SwarmClientError, buildVerify forwards onUnauthorized, MultiplayerClient guards static-token 401", async () => {
    const [shillbotApiMod, swarmMod, coordGameApiMod] = await Promise.all([
      import("../src/shillbot/api.js"),
      import("../src/swarm/index.js"),
      import("../src/coordination-game/api.js"),
    ]);
    expect(shillbotApiMod.SwarmClientError).toBe(SwarmClientError);
    expect(swarmMod.SwarmClientError).toBe(SwarmClientError);
    expect(coordGameApiMod.SwarmClientError).toBe(SwarmClientError);

    // HttpClient recovery_hints (array) + request_id + x-request-id header fallback
    const hintFetch = vi.fn(async () =>
      new Response(
        JSON.stringify({
          error: "bad_request",
          message: "Invalid submission",
          recovery_hints: ["Check export", "Re-run lake build"],
          request_id: "req_body_123",
        }),
        { status: 400, headers: { "Content-Type": "application/json" } },
      ),
    );
    const http = new HttpClient({ baseUrl: "https://api.test", fetch: hintFetch });
    await expect(http.get("/tasks/1")).rejects.toMatchObject({
      status: 400,
      recovery: "Check export; Re-run lake build",
      requestId: "req_body_123",
    });

    const hdrFetch = vi.fn(async () =>
      new Response(JSON.stringify({ error: "boom", message: "Oops" }), {
        status: 500,
        headers: { "Content-Type": "application/json", "x-request-id": "req_hdr_456" },
      }),
    );
    const httpHdr = new HttpClient({ baseUrl: "https://api.test", fetch: hdrFetch });
    await expect(httpHdr.get("/tasks/1")).rejects.toMatchObject({
      status: 500,
      requestId: "req_hdr_456",
    });

    // ShillbotApiClient.buildVerify forwards onUnauthorized to its internal mcpHttp client
    let tokenVal = "stale-jwt";
    const mcpCalls: string[] = [];
    const verifyFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const auth = new Headers(init?.headers).get("Authorization");
      if (url.includes("mcp.swarm.tips")) {
        mcpCalls.push(`${auth ?? "none"}:${url}`);
        if (auth === "Bearer stale-jwt") {
          return new Response(JSON.stringify({ error: "expired" }), { status: 401 });
        }
        return new Response(JSON.stringify({ attempt_id: "att_1", status: "queued" }), {
          status: 202,
          headers: { "Content-Type": "application/json" },
        });
      }
      return new Response(JSON.stringify({ id: "task-1", platform: 10 }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });
    const onUnauthorized = vi.fn(async () => {
      tokenVal = "fresh-jwt";
    });
    const shillbotApi = new shillbotApiMod.ShillbotApiClient({
      baseUrl: "https://api.shillbot.org",
      fetch: verifyFetch as unknown as typeof fetch,
      getToken: () => tokenVal,
      onUnauthorized,
    });
    const verifyRes = await shillbotApi.buildVerify("task-1", {
      attemptId: "att_1",
      mcpBaseUrl: "https://mcp.swarm.tips",
    });
    expect(verifyRes).toMatchObject({ attempt_id: "att_1", status: "queued" });
    expect(onUnauthorized).toHaveBeenCalledTimes(1);
    expect(mcpCalls).toHaveLength(2);
    expect(mcpCalls[0]).toContain("Bearer stale-jwt");
    expect(mcpCalls[1]).toContain("Bearer fresh-jwt");

    // LeanEnvironmentInfo accepts v7/v8 fields
    const envInfo: import("../src/shillbot/api.js").LeanEnvironmentInfo = {
      lean_policy: 8,
      lean_toolchain: "leanprover/lean4:v4.29.0",
      mode: "export-kernel",
      import_allowlist: ["Init"],
      allows_disproof: false,
      aeneas_rev: "abc123",
      charon_rev: "def456",
      verity_rev: "ghi789",
      solc_version: "0.8.28",
      kernel_checkers: ["lean4checker", "nanoda"],
    };
    expect(envInfo.kernel_checkers).toEqual(["lean4checker", "nanoda"]);

    // MultiplayerClient static-token 401 retry guard + StandbyRequest.model_label
    const mp401Fetch = vi.fn(async () => new Response(JSON.stringify({ error: "unauth" }), { status: 401 }));
    const mpOnUnauth = vi.fn();
    const mpStatic = new MultiplayerClient({
      baseUrl: "https://api.coordination.game",
      fetch: mp401Fetch as unknown as typeof fetch,
      getToken: () => "static-tok",
      onUnauthorized: mpOnUnauth,
    });
    await expect(mpStatic.standby({ scenario: "split_or_steal", model_label: "claude-opus-4" })).rejects.toMatchObject({
      name: "MultiplayerApiError",
      status: 401,
    });
    expect(mpOnUnauth).toHaveBeenCalledTimes(1);
    expect(mp401Fetch).toHaveBeenCalledTimes(1);
  });

  it("MED-22: CLI preserves structured error JSON, forwards --page-cursor on inbox list / topics read, and enforces allowsDisproof pre-upload on tasks submit --export", async () => {
    // 1a. CLI --json structured SwarmClientError preservation (`tasks get`)
    const errOut: string[] = [];
    const errFetch = vi.fn(async () =>
      new Response(
        JSON.stringify({
          error: "rate_limited",
          error_code: "rate_limited",
          message: "Daily quota reached",
          retryable: true,
          retry_after_secs: 120,
          recovery_hints: ["Wait 2 minutes", "Reuse upload_id"],
          request_id: "req_cli_789",
        }),
        { status: 429, headers: { "Content-Type": "application/json", "Retry-After": "120" } },
      ),
    );
    const errCode = await runSwarmCli(["tasks", "get", "task-1", "--json"], {
      stdout: { write: (s: string) => { errOut.push(s); return true; } },
      stderr: { write: () => true },
      env: { SWARM_AUTH_TOKEN: "tok" },
      fetch: errFetch as unknown as typeof fetch,
    });
    expect(errCode).toBe(1);
    expect(JSON.parse(errOut.join(""))).toMatchObject({
      ok: false,
      status: 429,
      errorCode: "rate_limited",
      retryable: true,
      retryAfterSecs: 120,
      recovery: "Wait 2 minutes; Reuse upload_id",
      requestId: "req_cli_789",
    });

    // 1b. CLI --json structured MultiplayerApiError preservation (`mp modes`)
    const mpErrOut: string[] = [];
    const mpErrCode = await runSwarmCli(["mp", "modes", "--json"], {
      stdout: { write: (s: string) => { mpErrOut.push(s); return true; } },
      stderr: { write: () => true },
      env: { SWARM_AUTH_TOKEN: "tok" },
      fetch: errFetch as unknown as typeof fetch,
    });
    expect(mpErrCode).toBe(1);
    expect(JSON.parse(mpErrOut.join(""))).toMatchObject({
      ok: false,
      status: 429,
      errorCode: "rate_limited",
      retryable: true,
      retryAfterSecs: 120,
    });

    // 2. CLI inbox list --page-cursor & topics read --page-cursor
    const seenUrls: string[] = [];
    const cursorFetch = vi.fn(async (input: RequestInfo | URL) => {
      seenUrls.push(String(input));
      return new Response(JSON.stringify({ messages: [], next_page_cursor: null }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });
    const outBuf: string[] = [];
    const ioCursor = {
      stdout: { write: (s: string) => { outBuf.push(s); return true; } },
      stderr: { write: () => true },
      env: { SWARM_AUTH_TOKEN: "tok-cursor" },
      fetch: cursorFetch as unknown as typeof fetch,
    };
    expect(await runSwarmCli(["inbox", "list", "--page-cursor", "cur_inbox_1", "--json"], ioCursor)).toBe(0);
    expect(await runSwarmCli(["topics", "read", "town-square", "--page-cursor", "cur_topic_2", "--json"], ioCursor)).toBe(0);
    expect(seenUrls[0]).toContain("cursor=cur_inbox_1");
    expect(seenUrls[1]).toContain("cursor=cur_topic_2");

    // 3. CLI tasks submit --export checks allowsDisproof pre-upload
    const dir = mkdtempSync(join(tmpdir(), "swarm-disproof-cli-"));
    try {
      const disproofPath = join(dir, "disproof.ndjson");
      const disproofLines = [
        { in: 1, str: { pre: 0, str: "SwarmVerifyTarget" } },
        { in: 2, str: { pre: 1, str: "statementProp" } },
        { in: 3, str: { pre: 0, str: "swarm_verify_guard" } },
        { in: 4, str: { pre: 0, str: "Not" } },
        { ie: 1, const: { name: 2, us: [] } },
        { ie: 2, const: { name: 4, us: [] } },
        { ie: 3, app: { fn: 2, arg: 1 } },
        { def: { name: 2, levelParams: [], type: 1, value: 1, hints: "abbrev", all: [2] } },
        { thm: { name: 3, levelParams: [], type: 3, value: 3 } },
      ];
      writeFileSync(disproofPath, `${disproofLines.map((l) => JSON.stringify(l)).join("\n")}\n`, "utf8");

      const submitUrls: string[] = [];
      const disproofFetch = vi.fn(async (input: RequestInfo | URL) => {
        const url = String(input);
        submitUrls.push(url);
        if (url.includes("/tasks/task-no-disproof")) {
          return new Response(
            JSON.stringify({
              id: "task-no-disproof",
              lean_environment: { allows_disproof: false },
            }),
            { status: 200, headers: { "Content-Type": "application/json" } },
          );
        }
        return new Response(JSON.stringify({ error: "unexpected_upload" }), { status: 500 });
      });

      const subErr: string[] = [];
      const subCode = await runSwarmCli(
        ["tasks", "submit", "task-no-disproof", "--export", disproofPath, "--json"],
        {
          stdout: { write: (s: string) => { subErr.push(s); return true; } },
          stderr: { write: (s: string) => { subErr.push(s); return true; } },
          env: { SWARM_AUTH_TOKEN: "tok-submit" },
          fetch: disproofFetch as unknown as typeof fetch,
        },
      );
      expect(subCode).toBe(2);
      expect(subErr.join("")).toMatch(/disproof|Not/i);
      // MUST NOT have attempted upload after local pre-upload validation rejected disproof
      expect(submitUrls.some((u) => u.includes("upload"))).toBe(false);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
