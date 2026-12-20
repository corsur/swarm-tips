import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { Keypair } from "@solana/web3.js";
import { describe, expect, it, vi } from "vitest";
import {
  LEAN_INLINE_PROOF_MAX_BYTES,
  createSwarmAgent,
  fromSolanaKeypair,
} from "../src/index.js";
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

function sha256Hex(data: Uint8Array | string): string {
  return createHash("sha256").update(data).digest("hex");
}

describe("SDK & CLI Large/Multi-File/Export Lean Uploads (Phases 2 & 3)", () => {
  it("parses --upload as boolean flag alongside --project, --export, and --source-archive", () => {
    const parsedUpload = parseCliArgs([
      "tasks",
      "submit",
      "camp:large",
      "--proof-file",
      "Big.lean",
      "--upload",
      "--json",
    ]);
    expect(parsedUpload.positionals).toEqual(["tasks", "submit", "camp:large"]);
    expect(parsedUpload.flags.get("--proof-file")).toBe("Big.lean");
    expect(parsedUpload.flags.get("--upload")).toBe(true);
    expect(parsedUpload.flags.get("--json")).toBe(true);

    const parsedExport = parseCliArgs([
      "tasks",
      "submit",
      "camp:v5",
      "--export",
      "proof.ndjson.zst",
      "--source-archive",
      "src.tar.zst",
    ]);
    expect(parsedExport.flags.get("--export")).toBe("proof.ndjson.zst");
    expect(parsedExport.flags.get("--source-archive")).toBe("src.tar.zst");

    const parsedProject = parseCliArgs(["tasks", "submit", "camp:proj", "--project", "./my-lean"]);
    expect(parsedProject.flags.get("--project")).toBe("./my-lean");
  });

  it("rejects conflicting artifact flags and --source-archive without --export", async () => {
    const jwt = makeJwt(Keypair.generate().publicKey.toBase58());
    const noopFetch = vi.fn(async () => jsonResponse({}));

    let err1 = "";
    const code1 = await runSwarmCli(
      ["tasks", "submit", "camp:1", "--proof-file", "a.lean", "--project", "./dir"],
      {
        stdout: { write: () => true, isTTY: false },
        stderr: { write: (s) => ((err1 += s), true) },
        env: { SWARM_AUTH_TOKEN: jwt },
        fetch: noopFetch as unknown as typeof fetch,
      },
    );
    expect(code1).toBe(2);
    expect(err1).toContain("only one of");

    let err2 = "";
    const code2 = await runSwarmCli(
      ["tasks", "submit", "camp:1", "--source-archive", "src.tar.zst", "content-1"],
      {
        stdout: { write: () => true, isTTY: false },
        stderr: { write: (s) => ((err2 += s), true) },
        env: { SWARM_AUTH_TOKEN: jwt },
        fetch: noopFetch as unknown as typeof fetch,
      },
    );
    expect(code2).toBe(2);
    expect(err2).toContain("--source-archive");
    expect(noopFetch).not.toHaveBeenCalled();
  });

  it("automatically routes --proof-file > 256 KiB (and small files with --upload) via POST /tasks/:id/uploads + GCS PUT", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-cli-large-proof-"));
    try {
      const largeProofPath = join(dir, "LargeSolution.lean");
      const line = "-- padding line for large proof test 0123456789abcdef\n";
      const largeContent =
        "theorem proof : statementProp := trivial\n" +
        line.repeat(Math.ceil((LEAN_INLINE_PROOF_MAX_BYTES + 4096) / line.length));
      writeFileSync(largeProofPath, largeContent, "utf8");
      const expectedSha = sha256Hex(largeContent);
      const expectedBytes = Buffer.byteLength(largeContent, "utf8");
      expect(expectedBytes).toBeGreaterThan(LEAN_INLINE_PROOF_MAX_BYTES);

      const smallProofPath = join(dir, "SmallSolution.lean");
      const smallContent = "theorem proof : statementProp := trivial\n";
      writeFileSync(smallProofPath, smallContent, "utf8");
      const smallSha = sha256Hex(smallContent);

      const jwt = makeJwt(Keypair.generate().publicKey.toBase58());
      const calls: Array<{
        url: string;
        method?: string;
        auth: string | null;
        jsonBody?: unknown;
        putLength?: number;
        putSha?: string;
      }> = [];

      let uploadSeq = 0;
      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        const auth = new Headers(init?.headers).get("Authorization");
        if (url.endsWith("/uploads")) {
          uploadSeq += 1;
          const body = JSON.parse(String(init?.body));
          calls.push({ url, method: init?.method, auth, jsonBody: body });
          return jsonResponse({
            upload_id: `upl_src_${uploadSeq}`,
            upload_url: `https://storage.googleapis.com/swarm-proofs/upl_src_${uploadSeq}?X-Goog-Signature=sig`,
            gcs_uri: `gs://swarm-proofs/upl_src_${uploadSeq}`,
            method: "PUT",
            headers: { "Content-Type": "text/plain; charset=utf-8" },
            expires_at: "2026-11-28T23:00:00Z",
            max_bytes: 50_000_000,
          });
        }
        if (url.startsWith("https://storage.googleapis.com/")) {
          const uploaded = new Uint8Array(await new Response(init?.body).arrayBuffer());
          calls.push({
            url,
            method: init?.method,
            auth,
            putLength: uploaded.byteLength,
            putSha: sha256Hex(uploaded),
          });
          return new Response("", { status: 200 });
        }
        if (url.includes("/submit")) {
          calls.push({
            url,
            method: init?.method,
            auth,
            jsonBody: JSON.parse(String(init?.body)),
          });
          return jsonResponse(
            {
              task_id: "camp:big",
              attempt_id: `att_big_${uploadSeq}`,
              open_competition: true,
              status: "verifying",
            },
            202,
          );
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      // 1. Large proof (> 256 KiB) auto-routes to upload session without --upload flag
      let outLarge = "";
      const codeLarge = await runSwarmCli(
        ["tasks", "submit", "camp:big", "--proof-file", largeProofPath, "--json"],
        {
          stdout: { write: (s) => ((outLarge += s), true), isTTY: false },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: jwt },
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(codeLarge).toBe(0);
      expect(JSON.parse(outLarge)).toMatchObject({
        task_id: "camp:big",
        attempt_id: "att_big_1",
        open_competition: true,
      });
      expect(calls[0]).toEqual({
        url: "https://api.shillbot.org/tasks/camp%3Abig/uploads",
        method: "POST",
        auth: `Bearer ${jwt}`,
        jsonBody: {
          artifact_kind: "source",
          content_length: expectedBytes,
          sha256: expectedSha,
          content_type: "text/plain; charset=utf-8",
        },
      });
      expect(calls[1]).toEqual({
        url: "https://storage.googleapis.com/swarm-proofs/upl_src_1?X-Goog-Signature=sig",
        method: "PUT",
        auth: null,
        putLength: expectedBytes,
        putSha: expectedSha,
      });
      expect(calls[2].jsonBody).toEqual({
        content_id: `lean4:sha256:${expectedSha}`,
        upload_id: "upl_src_1",
        artifact_kind: "source",
      });
      expect((calls[2].jsonBody as Record<string, unknown>).proof_lean).toBeUndefined();

      // 2. Small proof with explicit --upload also routes through upload session
      let outForced = "";
      const codeForced = await runSwarmCli(
        ["tasks", "submit", "camp:big", "--proof-file", smallProofPath, "--upload", "--json"],
        {
          stdout: { write: (s) => ((outForced += s), true), isTTY: false },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: jwt },
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(codeForced).toBe(0);
      expect(JSON.parse(outForced).attempt_id).toBe("att_big_2");
      expect(calls[3].jsonBody).toMatchObject({
        artifact_kind: "source",
        sha256: smallSha,
      });
      expect(calls[5].jsonBody).toEqual({
        content_id: `lean4:sha256:${smallSha}`,
        upload_id: "upl_src_2",
        artifact_kind: "source",
      });
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("packs --project <dir> into tar.zst excluding .lake, .git, and symlinks, then uploads and submits", async () => {
    const root = mkdtempSync(resolve(tmpdir(), "swarm-cli-project-"));
    try {
      const outsideSecret = join(root, "outside-secret.txt");
      writeFileSync(outsideSecret, "TOP_SECRET_DO_NOT_ARCHIVE", "utf8");

      const projDir = join(root, "my-lean-proj");
      mkdirSync(join(projDir, "Sub"), { recursive: true });
      mkdirSync(join(projDir, ".lake", "build"), { recursive: true });
      mkdirSync(join(projDir, ".git"), { recursive: true });
      writeFileSync(join(projDir, "lakefile.toml"), 'name = "MyProof"\n', "utf8");
      writeFileSync(join(projDir, "Solution.lean"), "import Sub.Helper\ntheorem proof : True := trivial\n", "utf8");
      writeFileSync(join(projDir, "Sub", "Helper.lean"), "def h : Nat := 1\n", "utf8");
      writeFileSync(join(projDir, ".lake", "build", "cache.olean"), "binary-cache", "utf8");
      writeFileSync(join(projDir, ".git", "HEAD"), "ref: refs/heads/main\n", "utf8");
      symlinkSync(outsideSecret, join(projDir, "sneaky-link.lean"));

      const jwt = makeJwt(Keypair.generate().publicKey.toBase58());
      let uploadedArchiveBytes: Uint8Array | undefined;
      let uploadReqBody: Record<string, unknown> | undefined;
      let submitReqBody: Record<string, unknown> | undefined;

      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/uploads")) {
          uploadReqBody = JSON.parse(String(init?.body)) as Record<string, unknown>;
          return jsonResponse({
            upload_id: "upl_proj_1",
            upload_url: "https://storage.googleapis.com/swarm-proofs/proj.tar.zst?sig=1",
            gcs_uri: "gs://swarm-proofs/proj.tar.zst",
            method: "PUT",
            headers: { "Content-Type": "application/zstd" },
            expires_at: "2026-11-28T23:00:00Z",
            max_bytes: 500_000_000,
          });
        }
        if (url.startsWith("https://storage.googleapis.com/")) {
          expect(new Headers(init?.headers).get("Authorization")).toBeNull();
          uploadedArchiveBytes = new Uint8Array(await new Response(init?.body).arrayBuffer());
          return new Response("", { status: 200 });
        }
        if (url.includes("/submit")) {
          submitReqBody = JSON.parse(String(init?.body)) as Record<string, unknown>;
          return jsonResponse(
            {
              task_id: "camp:proj",
              attempt_id: "att_proj_1",
              open_competition: true,
              status: "verifying",
            },
            202,
          );
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      let out = "";
      const code = await runSwarmCli(
        ["tasks", "submit", "camp:proj", "--project", projDir, "--json"],
        {
          stdout: { write: (s) => ((out += s), true), isTTY: false },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: jwt },
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(code).toBe(0);
      expect(JSON.parse(out).attempt_id).toBe("att_proj_1");
      expect(uploadedArchiveBytes).toBeDefined();

      const archiveSha = sha256Hex(uploadedArchiveBytes!);
      expect(uploadReqBody).toEqual({
        artifact_kind: "lake-project",
        content_length: uploadedArchiveBytes!.byteLength,
        sha256: archiveSha,
        content_type: "application/zstd",
      });
      expect(submitReqBody).toEqual({
        content_id: `lean4:sha256:${archiveSha}`,
        upload_id: "upl_proj_1",
        artifact_kind: "lake-project",
      });

      // Verify exact archive members via `tar --zstd -tf`
      const inspectPath = join(root, "received.tar.zst");
      writeFileSync(inspectPath, uploadedArchiveBytes!);
      const listed = spawnSync("tar", ["--zstd", "-tf", inspectPath], { encoding: "utf8" });
      expect(listed.status).toBe(0);
      const entries = listed.stdout
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean);
      expect(entries).toEqual(["Sub/Helper.lean", "Submission.lean"]);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("E4-4: packLeanProjectToTarZst packs a scaffoldLeanWorkspace directory matching shillbot-lean-runner large.rs rules", async () => {
    const { scaffoldLeanWorkspace } = await import("../src/cli/lean-init.js");
    const { packLeanProjectToTarZst } = await import("../src/cli/lean-upload.js");
    const root = mkdtempSync(resolve(tmpdir(), "swarm-e4-4-"));
    try {
      const wsDir = join(root, "ws");
      scaffoldLeanWorkspace(
        {
          task_id: "camp2:e4-4",
          state: "open",
          platform: 10,
          lean_policy: 2,
          statement_lean: "def statementProp : Prop := 1 + 1 = 2\n",
        },
        "camp2:e4-4",
        wsDir,
      );
      mkdirSync(join(wsDir, "Helpers"), { recursive: true });
      writeFileSync(join(wsDir, "Helpers", "Lemma.lean"), "theorem aux : True := trivial\n");
      mkdirSync(join(wsDir, ".lake"), { recursive: true });
      writeFileSync(join(wsDir, ".lake", "cache.olean"), "bin");
      writeFileSync(join(wsDir, "notes.txt"), "non-lean file must be excluded");

      const packed = packLeanProjectToTarZst(wsDir);
      try {
        const listed = spawnSync("tar", ["--zstd", "-tf", packed.archivePath], { encoding: "utf8" });
        expect(listed.status).toBe(0);
        const entries = listed.stdout
          .split(/\r?\n/)
          .map((line) => line.trim())
          .filter(Boolean);

        // Solution.lean -> Submission.lean; reserved/config/non-.lean files excluded.
        expect(entries).toEqual(["Helpers/Lemma.lean", "Submission.lean"]);
        const extracted = spawnSync("tar", ["--zstd", "-xOf", packed.archivePath, "Submission.lean"], {
          encoding: "utf8",
        });
        expect(extracted.status).toBe(0);
        expect(extracted.stdout).toContain("statementProp");
      } finally {
        packed.cleanup();
      }
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("uploads --export <path.ndjson.zst> with optional --source-archive <path.tar.zst> and forwards upload IDs on submitWork", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-cli-export-"));
    try {
      const exportPath = join(dir, "proof.ndjson.zst");
      const sourceArchivePath = join(dir, "source.tar.zst");
      const exportBytes = Buffer.from("fake-zstd-ndjson-export-payload", "utf8");
      const sourceBytes = Buffer.from("fake-zstd-source-archive-payload", "utf8");
      writeFileSync(exportPath, exportBytes);
      writeFileSync(sourceArchivePath, sourceBytes);
      const exportSha = sha256Hex(exportBytes);
      const sourceSha = sha256Hex(sourceBytes);

      const kp = Keypair.generate();
      const jwt = makeJwt(kp.publicKey.toBase58());
      const uploadRequests: Array<Record<string, unknown>> = [];
      let submitBody: Record<string, unknown> | undefined;

      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/uploads")) {
          const req = JSON.parse(String(init?.body)) as Record<string, unknown>;
          uploadRequests.push(req);
          const id = req.artifact_kind === "export-ndjson-zst" ? "upl_exp_1" : "upl_src_arch_1";
          return jsonResponse({
            upload_id: id,
            upload_url: `https://storage.googleapis.com/swarm-proofs/${id}?sig=ok`,
            gcs_uri: `gs://swarm-proofs/${id}`,
            method: "PUT",
            headers: { "Content-Type": "application/zstd" },
            expires_at: "2026-11-28T23:00:00Z",
            max_bytes: 26_843_545_600,
          });
        }
        if (url.startsWith("https://storage.googleapis.com/")) {
          await new Response(init?.body).arrayBuffer();
          return new Response("", { status: 200 });
        }
        if (url.includes("/submit")) {
          submitBody = JSON.parse(String(init?.body)) as Record<string, unknown>;
          return jsonResponse(
            {
              task_id: "camp:v5",
              attempt_id: "att_v5_1",
              open_competition: true,
              status: "verifying",
            },
            202,
          );
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      // Without --skip-local-check, bogus non-zstd bytes must fail locally BEFORE calling POST /uploads.
      let badOut = "";
      const badCode = await runSwarmCli(
        [
          "tasks",
          "submit",
          "camp:v5",
          "--export",
          exportPath,
          "--source-archive",
          sourceArchivePath,
          "--json",
        ],
        {
          stdout: { write: (s) => ((badOut += s), true), isTTY: false },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: jwt },
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(badCode).toBe(2);
      const parsedBad = JSON.parse(badOut) as { ok: boolean; code: string; error: string };
      expect(parsedBad.ok).toBe(false);
      expect(parsedBad.code).toBe("USAGE_ERROR");
      expect(parsedBad.error).toContain("Local export validation failed");
      expect(uploadRequests).toHaveLength(0);

      let out = "";
      const code = await runSwarmCli(
        [
          "tasks",
          "submit",
          "camp:v5",
          "--export",
          exportPath,
          "--source-archive",
          sourceArchivePath,
          "--skip-local-check",
          "--json",
        ],
        {
          stdout: { write: (s) => ((out += s), true), isTTY: false },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: jwt },
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(code).toBe(0);
      expect(JSON.parse(out).attempt_id).toBe("att_v5_1");
      expect(uploadRequests).toEqual([
        {
          artifact_kind: "export-ndjson-zst",
          content_length: exportBytes.byteLength,
          sha256: exportSha,
          content_type: "application/zstd",
        },
        {
          artifact_kind: "source-archive-zst",
          content_length: sourceBytes.byteLength,
          sha256: sourceSha,
          content_type: "application/zstd",
        },
      ]);
      expect(submitBody).toEqual({
        content_id: `lean4:sha256:${exportSha}`,
        upload_id: "upl_exp_1",
        artifact_kind: "export-ndjson-zst",
        source_upload_id: "upl_src_arch_1",
      });

      // Also verify SDK SwarmAgent.submitWork forwards uploadId / artifactKind / sourceUploadId directly
      submitBody = undefined;
      const agent = createSwarmAgent({
        signer: fromSolanaKeypair(kp),
        token: jwt,
        fetch: fetchMock as unknown as typeof fetch,
      });
      const sdkRes = await agent.submitWork("camp:v5", `lean4:sha256:${exportSha}`, {
        uploadId: "upl_exp_sdk",
        artifactKind: "export-ndjson-zst",
        sourceUploadId: "upl_src_sdk",
      });
      expect(sdkRes.attempt_id).toBe("att_v5_1");
      expect(submitBody).toEqual({
        content_id: `lean4:sha256:${exportSha}`,
        upload_id: "upl_exp_sdk",
        artifact_kind: "export-ndjson-zst",
        source_upload_id: "upl_src_sdk",
      });
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("GCS Chunked Resumable Upload + Retry (uploadLocalFileResumable)", () => {
  const makeSession = (id = "upl_resumable_1") => ({
    upload_id: id,
    upload_url: `https://storage.googleapis.com/upload/storage/v1/b/swarm-proofs/o?uploadType=resumable&upload_id=${id}`,
    gcs_uri: `gs://swarm-proofs/${id}.ndjson.zst`,
    method: "PUT",
    headers: { "Content-Type": "application/zstd" },
    expires_at: "2026-12-04T23:00:00Z",
    max_bytes: 26_843_545_600,
  });

  it("uses single-request streaming PUT fast path when file size <= chunkBytes", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-resumable-small-"));
    try {
      const { uploadLocalFileResumable } = await import("../src/cli/lean-upload.js");
      const filePath = join(dir, "small.ndjson.zst");
      const payload = Buffer.from("0123456789abcdef", "utf8"); // 16 bytes
      writeFileSync(filePath, payload);

      const seen: Array<{ method?: string; contentRange: string | null; auth: string | null; bytes: Uint8Array }> = [];
      const fetchMock = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
        const hdrs = new Headers(init?.headers);
        const bytes = new Uint8Array(await new Response(init?.body).arrayBuffer());
        seen.push({
          method: init?.method,
          contentRange: hdrs.get("content-range"),
          auth: hdrs.get("authorization"),
          bytes,
        });
        return new Response("", { status: 200, headers: { ETag: '"small-etag"' } });
      });

      const res = await uploadLocalFileResumable(makeSession("upl_small"), filePath, {
        chunkBytes: 16, // size === chunkBytes -> fast path
        fetch: fetchMock as unknown as typeof fetch,
      });

      expect(res).toEqual({
        upload_id: "upl_small",
        gcs_uri: "gs://swarm-proofs/upl_small.ndjson.zst",
        status: 200,
        etag: '"small-etag"',
      });
      expect(seen).toHaveLength(1);
      expect(seen[0].method).toBe("PUT");
      expect(seen[0].contentRange).toBeNull();
      expect(seen[0].auth).toBeNull();
      expect(Buffer.from(seen[0].bytes).equals(payload)).toBe(true);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("chunks files > chunkBytes with Content-Range, honors 308 partial Range commits, and recovers from 503 + network errors via bytes */<total> probe", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-resumable-chunked-"));
    try {
      const { uploadLocalFileResumable } = await import("../src/cli/lean-upload.js");
      const filePath = join(dir, "large.ndjson.zst");
      const payload = Buffer.from("0123456789abcdefghijklmnopqrstuvwxyzABCD", "utf8"); // 40 bytes
      writeFileSync(filePath, payload);

      const received = Buffer.alloc(payload.length);
      let committedEnd = -1; // highest contiguous byte index committed on server
      let callCount = 0;
      const recordedRanges: string[] = [];
      const sleepCalls: number[] = [];

      const fetchMock = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
        callCount += 1;
        const hdrs = new Headers(init?.headers);
        expect(hdrs.get("authorization")).toBeNull();
        expect(hdrs.get("content-type")).toBe("application/zstd");
        const contentRange = hdrs.get("content-range") ?? "";
        const contentLength = hdrs.get("content-length") ?? "";
        recordedRanges.push(`${contentRange}|len=${contentLength}`);

        // Status/offset probe: `Content-Range: bytes */40`
        if (contentRange === `bytes */${payload.length}`) {
          expect(contentLength).toBe("0");
          return new Response("", {
            status: 308,
            headers: committedEnd >= 0 ? { Range: `bytes=0-${committedEnd}` } : {},
          });
        }

        const m = /^bytes (\d+)-(\d+)\/(\d+)$/.exec(contentRange);
        expect(m).not.toBeNull();
        const start = Number(m![1]);
        const end = Number(m![2]);
        const total = Number(m![3]);
        expect(total).toBe(payload.length);
        const chunk = Buffer.from(await new Response(init?.body).arrayBuffer());
        expect(chunk.length).toBe(end - start + 1);
        expect(Number(contentLength)).toBe(chunk.length);

        // Call 1: chunk 0-15 -> GCS commits partial range 0-9 (10 bytes)!
        if (callCount === 1) {
          chunk.copy(received, start, 0, 10);
          committedEnd = 9;
          return new Response("", { status: 308, headers: { Range: "bytes=0-9" } });
        }
        // Call 2: resumed chunk 10-25 -> simulate transient HTTP 503
        if (callCount === 2) {
          return new Response("Backend temporarily unavailable", { status: 503 });
        }
        // Call 3 is offset probe (returns Range: bytes=0-9)
        // Call 4: retry chunk 10-25 -> succeeds (308 Range: bytes=0-25)
        if (callCount === 4) {
          chunk.copy(received, start);
          committedEnd = end;
          return new Response("", { status: 308, headers: { Range: `bytes=0-${committedEnd}` } });
        }
        // Call 5: final chunk 26-39 -> simulate transient network drop (before server commits)
        if (callCount === 5) {
          throw new TypeError("ECONNRESET");
        }
        // Call 6 is offset probe (returns Range: bytes=0-25)
        // Call 7: retry final chunk 26-39 -> 200 OK with ETag!
        chunk.copy(received, start);
        committedEnd = end;
        return new Response("", { status: 200, headers: { ETag: '"chunked-etag-40"' } });
      });

      const res = await uploadLocalFileResumable(makeSession("upl_chunked"), filePath, {
        chunkBytes: 16,
        baseDelayMs: 1000,
        sleep: async (ms) => {
          sleepCalls.push(ms);
        },
        fetch: fetchMock as unknown as typeof fetch,
      });

      expect(res).toEqual({
        upload_id: "upl_chunked",
        gcs_uri: "gs://swarm-proofs/upl_chunked.ndjson.zst",
        status: 200,
        etag: '"chunked-etag-40"',
      });
      expect(received.equals(payload)).toBe(true);
      expect(sha256Hex(received)).toBe(sha256Hex(payload));
      expect(recordedRanges).toEqual([
        "bytes 0-15/40|len=16",
        "bytes 10-25/40|len=16",
        "bytes */40|len=0",
        "bytes 10-25/40|len=16",
        "bytes 26-39/40|len=14",
        "bytes */40|len=0",
        "bytes 26-39/40|len=14",
      ]);
      // Both failures were isolated (consecutiveFailures reset after call 4 succeeded) -> 1s each
      expect(sleepCalls).toEqual([1000, 1000]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("completes immediately when offset query returns 200/201 after final chunk network drop", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-resumable-probe-done-"));
    try {
      const { uploadLocalFileResumable } = await import("../src/cli/lean-upload.js");
      const filePath = join(dir, "done.ndjson.zst");
      writeFileSync(filePath, Buffer.alloc(32, 0x41));

      let seq = 0;
      const fetchMock = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
        seq += 1;
        const range = new Headers(init?.headers).get("content-range");
        if (seq === 1) {
          expect(range).toBe("bytes 0-15/32");
          return new Response("", { status: 308, headers: { Range: "bytes=0-15" } });
        }
        if (seq === 2) {
          expect(range).toBe("bytes 16-31/32");
          throw new Error("socket hang up after server commit");
        }
        expect(range).toBe("bytes */32");
        return new Response("", { status: 201, headers: { ETag: '"already-finalized"' } });
      });

      const res = await uploadLocalFileResumable(makeSession("upl_done"), filePath, {
        chunkBytes: 16,
        sleep: async () => undefined,
        fetch: fetchMock as unknown as typeof fetch,
      });

      expect(res).toEqual({
        upload_id: "upl_done",
        gcs_uri: "gs://swarm-proofs/upl_done.ndjson.zst",
        status: 201,
        etag: '"already-finalized"',
      });
      expect(seq).toBe(3);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("retries up to 5 times with 1s/2s/4s/8s/16s exponential backoff and fails fast on non-retryable 403", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-resumable-retry-"));
    try {
      const { uploadLocalFileResumable } = await import("../src/cli/lean-upload.js");
      const filePath = join(dir, "retry.ndjson.zst");
      writeFileSync(filePath, Buffer.alloc(32, 0x42));

      // 1. Exhaust 5 retries on persistent 503
      const delays: number[] = [];
      const fetch503 = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
        const range = new Headers(init?.headers).get("content-range");
        if (range === "bytes */32") {
          return new Response("", { status: 308 });
        }
        return new Response("overloaded", { status: 503 });
      });

      await expect(
        uploadLocalFileResumable(makeSession("upl_503"), filePath, {
          chunkBytes: 16,
          sleep: async (ms) => {
            delays.push(ms);
          },
          fetch: fetch503 as unknown as typeof fetch,
        }),
      ).rejects.toMatchObject({
        code: "HTTP_ERROR",
        status: 503,
        retryable: true,
      });
      expect(delays).toEqual([1000, 2000, 4000, 8000, 16000]);

      // 2. Non-retryable 403 fails immediately with 0 retries
      const delays403: number[] = [];
      const fetch403 = vi.fn(async () => new Response("Forbidden", { status: 403 }));
      await expect(
        uploadLocalFileResumable(makeSession("upl_403"), filePath, {
          chunkBytes: 16,
          sleep: async (ms) => {
            delays403.push(ms);
          },
          fetch: fetch403 as unknown as typeof fetch,
        }),
      ).rejects.toMatchObject({
        code: "HTTP_ERROR",
        status: 403,
        retryable: false,
      });
      expect(delays403).toEqual([]);
      expect(fetch403).toHaveBeenCalledTimes(1);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("routes uploadLocalLeanArtifact through chunked upload using SwarmAgent fetch when size > chunkBytes", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-resumable-agent-"));
    try {
      const { uploadLocalLeanArtifact } = await import("../src/cli/lean-upload.js");
      const filePath = join(dir, "export.ndjson.zst");
      const payload = Buffer.from("ABCDEFGHIJKLMNOPQRSTUVWX", "utf8"); // 24 bytes
      writeFileSync(filePath, payload);
      const expectedSha = sha256Hex(payload);

      const kp = Keypair.generate();
      const jwt = makeJwt(kp.publicKey.toBase58());
      const ranges: string[] = [];

      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith("/uploads")) {
          return jsonResponse(makeSession("upl_agent_chunked"));
        }
        const range = new Headers(init?.headers).get("content-range") ?? "";
        ranges.push(range);
        if (range === "bytes 0-15/24") {
          return new Response("", { status: 308, headers: { Range: "bytes=0-15" } });
        }
        return new Response("", { status: 200, headers: { ETag: '"agent-etag"' } });
      });

      const agent = createSwarmAgent({
        signer: fromSolanaKeypair(kp),
        token: jwt,
        fetch: fetchMock as unknown as typeof fetch,
      });

      const uploaded = await uploadLocalLeanArtifact(
        agent,
        "camp:v6",
        filePath,
        "export-ndjson-zst",
        "application/zstd",
        "Export file",
        { chunkBytes: 16, sleep: async () => undefined },
      );

      expect(uploaded).toEqual({
        upload_id: "upl_agent_chunked",
        sha256: expectedSha,
        size: 24,
        gcs_uri: "gs://swarm-proofs/upl_agent_chunked.ndjson.zst",
        etag: '"agent-etag"',
      });
      expect(ranges).toEqual(["bytes 0-15/24", "bytes 16-23/24"]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
