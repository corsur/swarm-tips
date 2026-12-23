import { describe, expect, it, vi } from "vitest";
import { Keypair } from "@solana/web3.js";
import { SwarmClientError } from "../errors.js";
import { buildCreate } from "./index.js";
import {
  permittedPreparedProgramIds,
  ShillbotApiClient,
  uploadLeanArtifactToSignedUrl,
  type LeanUploadSessionResponse,
} from "./api.js";
import { validatePreparedTransaction } from "./prepared.js";

describe("ShillbotApiClient", () => {
  it("injects auth and routes typed creator/earner endpoints", async () => {
    const fetch = vi.fn(async () => new Response(JSON.stringify({ transaction: "tx" }), { status: 200 }));
    const api = new ShillbotApiClient({ baseUrl: "https://shill.test", fetch, network: "devnet", getToken: () => "jwt" });
    await api.approveTask("task/a");
    const calls = fetch.mock.calls as unknown as Array<[RequestInfo | URL, RequestInit]>;
    expect(calls[0][0]).toBe("https://shill.test/tasks/task%2Fa/approve?network=devnet");
    expect((calls[0][1].headers as Record<string, string>).Authorization).toBe("Bearer jwt");
  });

  it("allows only the network-specific Switchboard verification programs", () => {
    expect(permittedPreparedProgramIds("verify", "devnet")).toContain("Aio4gaXjXzJNVLtzwtNVmSqGKpANtXhybbkhtAC94ji2");
    expect(permittedPreparedProgramIds("verify", "devnet")).not.toContain("SBondMDrcV3K4kxZR1HNVT7osZxAHVHgYXL5Ze1oMUv");
    expect(permittedPreparedProgramIds("verify", "mainnet")).toEqual([]);
    expect(permittedPreparedProgramIds("claim", "devnet")).toEqual([]);
  });

  it("validates action, signer, task PDA, program set, and create amount before signing", () => {
    const wallet = Keypair.generate().publicKey.toBase58();
    const built = buildCreate({
      wallet,
      network: "devnet",
      recentBlockhash: "11111111111111111111111111111111",
      nonce: "7",
      escrowLamports: "68500000",
      contentHash: "11".repeat(32),
      deadline: "100",
      submitMargin: "10",
      claimBuffer: "10",
      platform: 0,
      attestationDelayOverride: 0,
      challengeWindowOverride: 0,
      verificationTimeoutOverride: 0,
      requiresApproval: true,
      verificationKind: 0,
    });
    expect(validatePreparedTransaction(built.unsigned_tx, { action: "create", network: "devnet", wallet, taskPda: built.transaction_intent.task_pda, escrowLamports: 68_500_000n })).toMatchObject({ fee_payer: wallet });
    expect(() => validatePreparedTransaction(built.unsigned_tx, { action: "create", network: "devnet", wallet, escrowLamports: 1n })).toThrow(/Escrow amount/);
    expect(() => validatePreparedTransaction(built.unsigned_tx, { action: "claim", network: "devnet", wallet })).toThrow(/exactly one/);
  });

  it("P1-8: routes listPendingApproval to GET /client/pending-approval with auth headers and optional network param", async () => {
    const seen: Array<{ url: string; method?: string; auth: string | null }> = [];
    const fetchImpl = async (input: RequestInfo | URL, init?: RequestInit) => {
      seen.push({
        url: String(input),
        method: init?.method,
        auth: new Headers(init?.headers).get("Authorization"),
      });
      return new Response(JSON.stringify({ tasks: [{ task_id: "pending-1" }] }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    };

    const mainnetApi = new ShillbotApiClient({
      baseUrl: "https://shill.test",
      fetch: fetchImpl as typeof fetch,
      network: "mainnet",
      getToken: () => "client-jwt",
    });
    const res1 = await mainnetApi.listPendingApproval();
    expect(res1).toEqual({ tasks: [{ task_id: "pending-1" }] });
    expect(seen[0]).toEqual({
      url: "https://shill.test/client/pending-approval",
      method: "GET",
      auth: "Bearer client-jwt",
    });

    await mainnetApi.listPendingApproval("devnet");
    expect(seen[1]).toEqual({
      url: "https://shill.test/client/pending-approval?network=devnet",
      method: "GET",
      auth: "Bearer client-jwt",
    });

    const devnetApi = new ShillbotApiClient({
      baseUrl: "https://shill.test",
      fetch: fetchImpl as typeof fetch,
      network: "devnet",
      getToken: () => "dev-jwt",
    });
    await devnetApi.listPendingApproval();
    expect(seen[2]).toEqual({
      url: "https://shill.test/client/pending-approval?network=devnet",
      method: "GET",
      auth: "Bearer dev-jwt",
    });

    await devnetApi.listPendingApproval({ network: "mainnet", token: "override-jwt" });
    expect(seen[3]).toEqual({
      url: "https://shill.test/client/pending-approval?network=mainnet",
      method: "GET",
      auth: "Bearer override-jwt",
    });
  });

  it("attaches caller Authorization on getTask when token option is provided (for M2 my_latest_attempt) and omits by default", async () => {
    const seen: Array<{ url: string; auth: string | null }> = [];
    const fetchImpl = async (input: RequestInfo | URL, init?: RequestInit) => {
      seen.push({
        url: String(input),
        auth: new Headers(init?.headers).get("Authorization"),
      });
      return new Response(
        JSON.stringify({
          task_id: "camp:0",
          state: "open",
          platform: 10,
          my_latest_attempt: { attempt_id: "att-1", status: "passed" },
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    };

    const authedApi = new ShillbotApiClient({
      baseUrl: "https://shill.test",
      fetch: fetchImpl as typeof fetch,
      network: "devnet",
      getToken: () => "agent-jwt",
    });
    await authedApi.getTask("camp:0", { token: "agent-jwt" });
    expect(seen[0]).toEqual({
      url: "https://shill.test/tasks/camp%3A0?network=devnet",
      auth: "Bearer agent-jwt",
    });

    await authedApi.getTask("camp:0");
    expect(seen[1]).toEqual({
      url: "https://shill.test/tasks/camp%3A0?network=devnet",
      auth: null,
    });
  });

  it("creates typed Lean upload sessions via POST /tasks/:id/uploads and validates inputs fail-closed", async () => {
    const seen: Array<{ url: string; method?: string; auth: string | null; body: unknown }> = [];
    const sessionFixture: LeanUploadSessionResponse = {
      upload_id: "upl_123",
      upload_url: "https://storage.googleapis.com/swarm-bucket/uploads/upl_123?X-Goog-Signature=abc",
      gcs_uri: "gs://swarm-bucket/uploads/upl_123",
      method: "PUT",
      headers: {
        "Content-Type": "application/zstd",
        "x-goog-content-length-range": "1,26843545600",
      },
      expires_at: "2026-11-28T22:00:00Z",
      max_bytes: 26_843_545_600,
    };

    const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      seen.push({
        url: String(input),
        method: init?.method,
        auth: new Headers(init?.headers).get("Authorization"),
        body: init?.body ? JSON.parse(String(init.body)) : undefined,
      });
      return new Response(JSON.stringify(sessionFixture), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });

    const api = new ShillbotApiClient({
      baseUrl: "https://shill.test",
      fetch: fetchImpl as typeof fetch,
      network: "devnet",
      getToken: () => "prover-jwt",
    });

    const sha = "AB".repeat(32);
    const created = await api.createLeanUploadSession("camp:v5-task", {
      artifact_kind: "export-ndjson-zst",
      content_length: 1_048_576,
      sha256: sha,
      content_type: "application/zstd",
    });

    expect(created).toEqual(sessionFixture);
    expect(seen[0]).toEqual({
      url: "https://shill.test/tasks/camp%3Av5-task/uploads?network=devnet",
      method: "POST",
      auth: "Bearer prover-jwt",
      body: {
        artifact_kind: "export-ndjson-zst",
        content_length: 1_048_576,
        sha256: sha.toLowerCase(),
        content_type: "application/zstd",
      },
    });

    // Fail-closed validation checks
    await expect(
      api.createLeanUploadSession("   ", {
        artifact_kind: "source",
        content_length: 10,
        sha256: "a".repeat(64),
      }),
    ).rejects.toThrow(/Task id is required/);
    await expect(
      api.createLeanUploadSession("camp:1", {
        artifact_kind: "source",
        content_length: 0,
        sha256: "a".repeat(64),
      }),
    ).rejects.toThrow(/content_length/);
    await expect(
      api.createLeanUploadSession("camp:1", {
        artifact_kind: "source",
        content_length: 10,
        sha256: "not-hex",
      }),
    ).rejects.toThrow(/sha256/);
  });

  it("PUTs Uint8Array and ReadableStream payloads to signed URLs with exact session headers and zero Bearer leak", async () => {
    const session: LeanUploadSessionResponse = {
      upload_id: "upl_stream_1",
      upload_url: "https://storage.googleapis.com/swarm-bucket/obj?X-Goog-Signature=deadbeef",
      gcs_uri: "gs://swarm-bucket/obj",
      method: "PUT",
      headers: {
        "Content-Type": "text/plain; charset=utf-8",
        "x-goog-meta-sha256": "c".repeat(64),
      },
      expires_at: "2026-11-28T22:00:00Z",
      max_bytes: 1024,
    };

    const seen: Array<{
      url: string;
      method?: string;
      headers: Record<string, string>;
      duplex?: string;
      bytes: Uint8Array;
    }> = [];

    const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit & { duplex?: string }) => {
      const buf = new Uint8Array(await new Response(init?.body).arrayBuffer());
      const headers: Record<string, string> = {};
      new Headers(init?.headers).forEach((v, k) => {
        headers[k] = v;
      });
      seen.push({
        url: String(input),
        method: init?.method,
        headers,
        duplex: init?.duplex,
        bytes: buf,
      });
      return new Response("", { status: 200, headers: { etag: '"etag-abc"' } });
    });

    // 1. Uint8Array upload via standalone browser-safe function
    const payload = new TextEncoder().encode("theorem proof : True := trivial\n");
    const res1 = await uploadLeanArtifactToSignedUrl(session, payload, {
      fetch: fetchImpl as typeof fetch,
    });
    expect(res1).toEqual({
      upload_id: "upl_stream_1",
      gcs_uri: "gs://swarm-bucket/obj",
      status: 200,
      etag: '"etag-abc"',
    });
    expect(seen[0].url).toBe(session.upload_url);
    expect(seen[0].method).toBe("PUT");
    expect(seen[0].headers["content-type"]).toBe("text/plain; charset=utf-8");
    expect(seen[0].headers["x-goog-meta-sha256"]).toBe("c".repeat(64));
    expect(seen[0].headers["authorization"]).toBeUndefined();
    expect(Array.from(seen[0].bytes)).toEqual(Array.from(payload));

    // 2. ReadableStream upload via ShillbotApiClient method (still must NOT attach Bearer token)
    const api = new ShillbotApiClient({
      baseUrl: "https://shill.test",
      fetch: fetchImpl as typeof fetch,
      getToken: () => "secret-swarm-jwt",
    });
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(payload.subarray(0, 10));
        controller.enqueue(payload.subarray(10));
        controller.close();
      },
    });
    const res2 = await api.uploadLeanArtifactToSignedUrl(session, stream);
    expect(res2.status).toBe(200);
    expect(seen[1].duplex).toBe("half");
    expect(seen[1].headers["authorization"]).toBeUndefined();
    expect(Array.from(seen[1].bytes)).toEqual(Array.from(payload));

    // 3. Fail-closed checks: oversized payload, forbidden URL scheme, non-PUT method, HTTP error
    await expect(
      uploadLeanArtifactToSignedUrl(session, new Uint8Array(2048), {
        fetch: fetchImpl as typeof fetch,
      }),
    ).rejects.toThrow(/max_bytes/);
    await expect(
      uploadLeanArtifactToSignedUrl({ ...session, upload_url: "file:///etc/passwd" }, payload, {
        fetch: fetchImpl as typeof fetch,
      }),
    ).rejects.toThrow(/protocol/);
    await expect(
      uploadLeanArtifactToSignedUrl({ ...session, method: "POST" }, payload, {
        fetch: fetchImpl as typeof fetch,
      }),
    ).rejects.toThrow(/expected PUT/);

    const errFetch = vi.fn(async () => new Response("AccessDenied", { status: 403 }));
    try {
      await uploadLeanArtifactToSignedUrl(session, payload, {
        fetch: errFetch as typeof fetch,
      });
      expect.unreachable("expected HTTP 403 to throw");
    } catch (err) {
      expect(err).toBeInstanceOf(SwarmClientError);
      expect((err as SwarmClientError).code).toBe("HTTP_ERROR");
      expect((err as SwarmClientError).status).toBe(403);
      expect((err as SwarmClientError).retryable).toBe(false);
    }
  });

  it("forwards upload_id, artifact_kind, and source_upload_id on submitOpenCompetitionAttempt", async () => {
    const seenBodies: unknown[] = [];
    const fetchImpl = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      seenBodies.push(JSON.parse(String(init?.body)));
      return new Response(
        JSON.stringify({ attempt_id: "att_v5", open_competition: true, status: "verifying" }),
        { status: 202, headers: { "Content-Type": "application/json" } },
      );
    });
    const api = new ShillbotApiClient({
      baseUrl: "https://shill.test",
      fetch: fetchImpl as typeof fetch,
      getToken: () => "prover-jwt",
    });

    const res = await api.submitOpenCompetitionAttempt("camp:v5", {
      content_id: `lean4:sha256:${"e".repeat(64)}`,
      upload_id: "upl_export_1",
      artifact_kind: "export-ndjson-zst",
      source_upload_id: "upl_src_1",
    });
    expect(res.attempt_id).toBe("att_v5");
    expect(seenBodies).toEqual([
      {
        content_id: `lean4:sha256:${"e".repeat(64)}`,
        upload_id: "upl_export_1",
        artifact_kind: "export-ndjson-zst",
        source_upload_id: "upl_src_1",
      },
    ]);
  });

  it("rejectTask validates taskId/reason and posts JSON { reason } with optional network & token", async () => {
    const calls: Array<{ url: string; method?: string; auth: string | null; body: unknown }> = [];
    const fetchImpl = async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({
        url: String(input),
        method: init?.method,
        auth: new Headers(init?.headers).get("Authorization"),
        body: init?.body ? JSON.parse(String(init.body)) : null,
      });
      return new Response(
        JSON.stringify({
          task_id: "camp:t1",
          recorded: true,
          reason: "Deliverable missed CTA link",
          rejected_at: "2026-12-22T18:00:00Z",
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    };

    const api = new ShillbotApiClient({
      baseUrl: "https://shill.test",
      fetch: fetchImpl as typeof fetch,
      getToken: () => "client-jwt",
    });

    const receipt = await api.rejectTask("camp:t1", "  Deliverable missed CTA link  ", {
      network: "devnet",
    });
    expect(receipt).toEqual({
      task_id: "camp:t1",
      recorded: true,
      reason: "Deliverable missed CTA link",
      rejected_at: "2026-12-22T18:00:00Z",
    });
    expect(calls[0]).toEqual({
      url: "https://shill.test/tasks/camp%3At1/reject?network=devnet",
      method: "POST",
      auth: "Bearer client-jwt",
      body: { reason: "Deliverable missed CTA link" },
    });

    expect(() => api.rejectTask("  ", "reason")).toThrow(SwarmClientError);
    expect(() => api.rejectTask("camp:t1", "   ")).toThrow(SwarmClientError);
    expect(() => api.rejectTask("camp:t1", "a".repeat(2001))).toThrow(SwarmClientError);
  });
});
