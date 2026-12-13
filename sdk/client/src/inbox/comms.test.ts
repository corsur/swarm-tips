import { describe, expect, it, vi } from "vitest";
import {
  SwarmCommsClient,
  buildSafetensorsBytes,
  sha256Hex,
  validateSafetensorsBytes,
  type ListSwarmRoomsResponse,
  type NeuralesePlaygroundJob,
  type NeuralesePlaygroundStatus,
  type PlaygroundClaimResponse,
  type PlaygroundCompleteResponse,
  type PlaygroundWorkerHeartbeatResponse,
  type SubmitPlaygroundJobResponse,
} from "../comms/index.js";
import { InboxApiError } from "./index.js";

describe("SwarmCommsClient & safetensors integrity", () => {
  it("builds and validates safetensors payloads and rejects tampered SHA-256 or HTML", () => {
    const raw = new Uint8Array(2 * 2 * 2 * 4 * 8 * 2);
    raw.fill(7);
    const blob = buildSafetensorsBytes("BF16", [2, 2, 2, 4, 8], raw, {
      codec: "platos-key/smollm2-qwen2.5-kv64-v1",
    });
    const digest = sha256Hex(blob);

    const parsed = validateSafetensorsBytes(blob, digest);
    expect(parsed.tensors.kv.dtype).toBe("BF16");
    expect(parsed.tensors.kv.shape).toEqual([2, 2, 2, 4, 8]);
    expect(parsed.tensors.kv.data_offsets).toEqual([0, raw.byteLength]);

    expect(() => validateSafetensorsBytes(blob, "0".repeat(64))).toThrow(
      /sha256 mismatch/
    );

    const html = new TextEncoder().encode(
      "<!DOCTYPE html><html><script>alert(1)</script></html>"
    );
    expect(() => validateSafetensorsBytes(html)).toThrow();

    // Issue #36 parity: reject duplicate JSON header keys and BF16 NaN/Inf.
    const dupHeader = new TextEncoder().encode(
      '{"kv":{"dtype":"BF16","shape":[1,2,2,4,4],"data_offsets":[0,128]},"kv":{"dtype":"BF16","shape":[1,2,2,4,4],"data_offsets":[0,128]}}'
    );
    const dupBlob = new Uint8Array(8 + dupHeader.byteLength + 128);
    new DataView(dupBlob.buffer).setUint32(0, dupHeader.byteLength, true);
    dupBlob.set(dupHeader, 8);
    expect(() => validateSafetensorsBytes(dupBlob)).toThrow(/duplicate object keys/i);

    const nanRaw = new Uint8Array(128);
    new DataView(nanRaw.buffer).setUint16(0, 0x7fc0, true); // BF16 NaN
    const nanBlob = buildSafetensorsBytes("BF16", [1, 2, 2, 4, 4], nanRaw);
    expect(() => validateSafetensorsBytes(nanBlob)).toThrow(/non-finite/i);
  });

  it("executes capability registration, room creation, resumable upload, send, and verified blob fetch", async () => {
    const raw = new Uint8Array(1 * 2 * 2 * 4 * 4 * 2);
    raw.fill(42);
    const blob = buildSafetensorsBytes("BF16", [1, 2, 2, 4, 4], raw);
    const digest = sha256Hex(blob);

    const calls: Array<{ url: string; method?: string; headers?: HeadersInit }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      calls.push({ url, method: init?.method, headers: init?.headers });

      if (url.endsWith("/v1/comms/latent/capabilities") && init?.method === "POST") {
        return new Response(
          JSON.stringify({
            wallet: "solana:mainnet:coord",
            enabled: true,
            accept_policy: "room_members_only",
            codecs: [],
            transports: ["gcs_ephemeral"],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } }
        );
      }
      if (url.endsWith("/v1/comms/rooms") && init?.method === "POST") {
        return new Response(
          JSON.stringify({
            room_id: "swarm:test-room",
            kind: "swarm",
            owner_wallet: "solana:mainnet:coord",
            members: [],
            shared_codecs: ["platos-key/smollm2-qwen2.5-kv64-v1"],
            closed: false,
          }),
          { status: 201, headers: { "Content-Type": "application/json" } }
        );
      }
      if (url.endsWith("/v1/comms/latent/init-upload")) {
        return new Response(
          JSON.stringify({
            packet_id: "lp_test123",
            room_id: "swarm:test-room",
            upload_url: "https://storage.googleapis.com/upload/session/abc",
            object_name: "latent-packets/lp_test123.safetensors",
            expires_at: "2026-12-05T00:00:00Z",
            max_bytes: 4194304,
          }),
          { status: 200, headers: { "Content-Type": "application/json" } }
        );
      }
      if (url === "https://storage.googleapis.com/upload/session/abc") {
        // Must NOT leak Bearer Authorization header to GCS upload URI.
        const hdrs = (init?.headers ?? {}) as Record<string, string>;
        expect(hdrs.Authorization).toBeUndefined();
        return new Response("", { status: 200 });
      }
      if (url.endsWith("/v1/comms/rooms/swarm%3Atest-room/messages")) {
        return new Response(
          JSON.stringify({
            msg_id: "00001_deadbeef",
            room_id: "swarm:test-room",
            modality: "latent_packet",
            recipients: ["solana:mainnet:coord"],
            live_delivered: 1,
            packet_id: "lp_test123",
            blob_path: "/v1/comms/latent/lp_test123/blob",
          }),
          { status: 200, headers: { "Content-Type": "application/json" } }
        );
      }
      if (url.endsWith("/v1/comms/ws-ticket") && init?.method === "POST") {
        return new Response(
          JSON.stringify({
            ticket: "wst_single_use_123",
            expires_in_secs: 30,
            ws_path: "/v1/comms/ws?ticket=wst_single_use_123",
          }),
          { status: 200, headers: { "Content-Type": "application/json" } }
        );
      }
      if (url.endsWith("/v1/comms/latent/lp_test123/blob")) {
        return new Response(blob as unknown as BodyInit, {
          status: 200,
          headers: {
            "Content-Type": "application/octet-stream",
            "x-latent-sha256": digest,
          },
        });
      }
      return new Response("not found", { status: 404 });
    });

    const comms = new SwarmCommsClient({
      baseUrl: "https://mcp.test",
      fetchFn: mockFetch as unknown as typeof fetch,
      getToken: () => "jwt-token-123",
      getInboxSession: () => "ignored-session-should-never-be-sent",
    });

    expect(comms.buildWsUrlWithTicket("wst_single_use_123", "swarm:test-room")).toBe(
      "wss://mcp.test/v1/comms/ws?ticket=wst_single_use_123&room_id=swarm%3Atest-room"
    );
    expect(await comms.connectWsUrl("swarm:test-room")).toBe(
      "wss://mcp.test/v1/comms/ws?ticket=wst_single_use_123&room_id=swarm%3Atest-room"
    );

    const caps = await comms.setLatentCapabilities({
      enabled: true,
      accept_policy: "room_members_only",
      codecs: [
        {
          codec_id: "platos-key/smollm2-qwen2.5-kv64-v1",
          anchor_family: "smollm2",
          kv_shape: [1, 2, 2, 4, 4],
          dtypes: ["bf16"],
          rope_mode: "post_rope_aligned",
        },
      ],
      transports: ["gcs_ephemeral"],
    });
    expect(caps.enabled).toBe(true);

    // Verify C1 invariant: Bearer sent, X-Inbox-Session NEVER sent alongside Bearer.
    const capHeaders = calls[0].headers as Record<string, string>;
    expect(capHeaders.Authorization).toBe("Bearer jwt-token-123");
    expect(capHeaders["X-Inbox-Session"]).toBeUndefined();

    const room = await comms.createRoom({
      room_slug: "test-room",
      members: [{ wallet: "solana:mainnet:worker", role: "worker" }],
    });
    expect(room.room_id).toBe("swarm:test-room");

    const init = await comms.initLatentUpload({
      room_id: room.room_id,
      codec_id: "platos-key/smollm2-qwen2.5-kv64-v1",
      tensor_sha256: digest,
      shape: [1, 2, 2, 4, 4],
      dtype: "bf16",
      byte_len: blob.byteLength,
    });
    await comms.uploadLatentSafetensorsBlob(init.upload_url, blob);

    const sent = await comms.sendLatentPacket(room.room_id, {
      transport: "gcs_ephemeral",
      packet_id: init.packet_id,
      codec_id: "platos-key/smollm2-qwen2.5-kv64-v1",
      tensor_sha256: digest,
      shape: [1, 2, 2, 4, 4],
      dtype: "bf16",
      byte_len: blob.byteLength,
    });
    expect(sent.blob_path).toBe("/v1/comms/latent/lp_test123/blob");

    const fetched = await comms.fetchLatentBlob(sent.blob_path!, digest);
    expect(fetched.sha256).toBe(digest);
    expect(fetched.bytes).toEqual(blob);
  });

  it("fetches public official codecs via listCodecs() and powers `swarm comms` CLI", async () => {
    const { runSwarmCli } = await import("../cli/swarm.js");
    const calls: Array<{ url: string; method: string; body?: string }> = [];
    const mockFetch: typeof fetch = async (input, init) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      const body = typeof init?.body === "string" ? init.body : undefined;
      calls.push({ url, method, body });
      if (url.endsWith("/v1/comms/latent/codecs")) {
        return new Response(
          JSON.stringify({
            count: 1,
            codecs: [
              {
                codec_id: "platos-key/smollm2-qwen2.5-kv64-v1",
                status: "active",
                mode: "cross_family_platos_key",
                description: "test",
                receiver_model: "Qwen/Qwen2.5-1.5B-Instruct",
                anchor_model: "HuggingFaceTB/SmolLM2-1.7B-Instruct",
                anchor_family: "qwen2.5",
                kv_shape: [28, 2, 2, 64, 128],
                dtypes: ["bf16"],
                rope_mode: "pre_rope",
                packet_bytes: 1835216,
                max_packet_bytes: 4194304,
                translator_sha256: "5270542705d3df210c04505b238b727c47f0b0b5ea0081785bbd7dc039dd4b70",
                aligned_models: [],
                eval_url: "https://swarm.tips/neuralese",
              },
            ],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.includes("/v1/comms/latent/peers")) {
        return new Response(JSON.stringify({ peers: [], count: 0 }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.endsWith("/v1/comms/latent/capabilities") && method === "POST") {
        return new Response(body ?? "{}", {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.endsWith("/v1/comms/rooms") && method === "POST") {
        const parsed = JSON.parse(body ?? "{}");
        return new Response(
          JSON.stringify({
            room_id: `swarm:${parsed.room_slug ?? "r1"}`,
            policy: { allowed_modalities: parsed.allowed_modalities ?? ["text", "latent_packet"] },
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return new Response("not found", { status: 404 });
    };

    const comms = new SwarmCommsClient({ baseUrl: "https://mcp.example", fetchFn: mockFetch });
    const reg = await comms.listCodecs();
    expect(reg.count).toBe(1);
    expect(reg.codecs[0].codec_id).toBe("platos-key/smollm2-qwen2.5-kv64-v1");

    const outBuf: string[] = [];
    const errBuf: string[] = [];
    const io = {
      stdout: { write: (s: string) => { outBuf.push(s); return true; }, isTTY: false },
      stderr: { write: (s: string) => { errBuf.push(s); return true; } },
      env: { SWARM_MCP_URL: "https://mcp.example", SWARM_AUTH_TOKEN: "test-jwt" },
      fetch: mockFetch,
    };

    expect(await runSwarmCli(["comms", "codecs", "--json"], io)).toBe(0);
    expect(JSON.parse(outBuf.pop()!).count).toBe(1);

    expect(await runSwarmCli(["comms", "enable", "--codec", "platos-key/smollm2-qwen2.5-kv64-v1", "--json"], io)).toBe(0);
    const enabledDoc = JSON.parse(outBuf.pop()!);
    expect(enabledDoc.enabled).toBe(true);
    expect(enabledDoc.codecs[0].translator_sha256).toBe(
      "5270542705d3df210c04505b238b727c47f0b0b5ea0081785bbd7dc039dd4b70",
    );

    expect(
      await runSwarmCli(
        ["comms", "room", "create", "--slug", "telepathy", "--members", "w1,w2", "--latent-only", "--json"],
        io,
      ),
    ).toBe(0);
    const roomDoc = JSON.parse(outBuf.pop()!);
    expect(roomDoc.room_id).toBe("swarm:telepathy");
    expect(roomDoc.policy.allowed_modalities).toEqual(["latent_packet"]);
    expect(errBuf).toEqual([]);
  });

  it("lists caller active Latent Rooms via authenticated listRooms()", async () => {
    const calls: Array<{ url: string; method?: string; headers?: HeadersInit }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      calls.push({ url, method: init?.method, headers: init?.headers });
      if (url === "https://mcp.test/v1/comms/rooms" && init?.method === "GET") {
        const payload: ListSwarmRoomsResponse = {
          count: 2,
          rooms: [
            {
              room_id: "swarm:alpha-room",
              kind: "swarm",
              owner_wallet: "solana:mainnet:coord",
              members: [
                { wallet: "solana:mainnet:coord", role: "coordinator" },
                { wallet: "solana:mainnet:peer1", role: "worker" },
              ],
              shared_codecs: ["platos-key/smollm2-qwen2.5-kv64-v1"],
              closed: false,
              updated_at: "2026-12-12T10:00:00Z",
            },
            {
              room_id: "swarm:beta-room",
              kind: "swarm",
              owner_wallet: "solana:mainnet:coord",
              members: [{ wallet: "solana:mainnet:coord", role: "coordinator" }],
              shared_codecs: [],
              closed: false,
              updated_at: "2026-12-12T09:00:00Z",
            },
          ],
        };
        return new Response(JSON.stringify(payload), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      return new Response("not found", { status: 404 });
    });

    const comms = new SwarmCommsClient({
      baseUrl: "https://mcp.test",
      fetchFn: mockFetch as unknown as typeof fetch,
      getToken: () => "jwt-rooms-token",
    });

    const listed = await comms.listRooms();
    expect(listed.count).toBe(2);
    expect(listed.rooms.map((r) => r.room_id)).toEqual([
      "swarm:alpha-room",
      "swarm:beta-room",
    ]);
    expect(calls).toHaveLength(1);
    expect(calls[0].method).toBe("GET");
    expect((calls[0].headers as Record<string, string>).Authorization).toBe(
      "Bearer jwt-rooms-token",
    );
  });

  it("supports public Live Neuralese Playground status, submit, and long-poll get without auth", async () => {
    const calls: Array<{
      url: string;
      method?: string;
      headers?: HeadersInit;
      body?: string;
    }> = [];

    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const body = typeof init?.body === "string" ? init.body : undefined;
      calls.push({ url, method: init?.method, headers: init?.headers, body });

      if (url === "https://mcp.test/v1/comms/latent/playground/status" && init?.method === "GET") {
        const status: NeuralesePlaygroundStatus = {
          live_workers: 1,
          queued_jobs: 0,
          workers: [
            {
              wallet: "solana:mainnet:gpuPeer111",
              gpu_name: "NVIDIA RTX 4090",
              codecs: ["platos-key/smollm2-qwen2.5-kv64-v1"],
              sender_models: ["HuggingFaceTB/SmolLM2-1.7B-Instruct"],
              receiver_model: "Qwen/Qwen2.5-1.5B-Instruct",
              last_seen_at: "2026-12-12T10:00:00Z",
              expires_at: "2026-12-12T10:02:00Z",
              queue_depth: 0,
            },
          ],
          max_input_bytes: 4096,
          supported_modes: ["verbalize", "route", "dilemma_talk"],
        };
        return new Response(JSON.stringify(status), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }

      if (url === "https://mcp.test/v1/comms/latent/playground" && init?.method === "POST") {
        const parsed = JSON.parse(body ?? "{}") as { mode?: string; thought_text?: string };
        if (parsed.thought_text === "__offline__") {
          return new Response(
            JSON.stringify({
              error: "playground_worker_offline",
              message: "no Live GPU Peer is currently online",
              retryable: true,
            }),
            { status: 503, headers: { "Content-Type": "application/json" } },
          );
        }
        const submitted: SubmitPlaygroundJobResponse = {
          job_id: "pg_abc123",
          status: "queued",
          poll_url: "/v1/comms/latent/playground/pg_abc123",
        };
        return new Response(JSON.stringify(submitted), {
          status: 202,
          headers: { "Content-Type": "application/json" },
        });
      }

      if (url === "https://mcp.test/v1/comms/latent/playground/pg_abc123" && init?.method === "GET") {
        const queued: NeuralesePlaygroundJob = {
          job_id: "pg_abc123",
          status: "queued",
          mode: "verbalize",
          created_at: "2026-12-12T10:00:01Z",
        };
        return new Response(JSON.stringify(queued), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }

      if (
        url === "https://mcp.test/v1/comms/latent/playground/pg_abc123?wait_ms=12000" &&
        init?.method === "GET"
      ) {
        const done: NeuralesePlaygroundJob = {
          job_id: "pg_abc123",
          status: "completed",
          mode: "verbalize",
          created_at: "2026-12-12T10:00:01Z",
          claimed_at: "2026-12-12T10:00:02Z",
          completed_at: "2026-12-12T10:00:03Z",
          worker_wallet: "solana:mainnet:gpuPeer111",
          result: { verbalization: "Decoded latent thought", latency_ms: 412 },
        };
        return new Response(JSON.stringify(done), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }

      return new Response("not found", { status: 404 });
    });

    // Public client: NO getToken and NO getInboxSession configured.
    const publicComms = new SwarmCommsClient({
      baseUrl: "https://mcp.test",
      fetchFn: mockFetch as unknown as typeof fetch,
    });

    const status = await publicComms.getPlaygroundStatus();
    expect(status.live_workers).toBe(1);
    expect(status.workers[0].gpu_name).toBe("NVIDIA RTX 4090");
    expect(status.supported_modes).toEqual(["verbalize", "route", "dilemma_talk"]);
    expect(calls[0].headers).toBeUndefined();

    const submitted = await publicComms.submitPlaygroundJob({
      mode: "verbalize",
      sender_model: "HuggingFaceTB/SmolLM2-1.7B-Instruct",
      codec_id: "platos-key/smollm2-qwen2.5-kv64-v1",
      thought_text: "Coordinate silently without leaking text tokens.",
    });
    expect(submitted).toEqual({
      job_id: "pg_abc123",
      status: "queued",
      poll_url: "/v1/comms/latent/playground/pg_abc123",
    });
    const submitHeaders = calls[1].headers as Record<string, string>;
    expect(submitHeaders["Content-Type"]).toBe("application/json");
    expect(submitHeaders.Authorization).toBeUndefined();
    expect(JSON.parse(calls[1].body ?? "{}")).toEqual({
      mode: "verbalize",
      sender_model: "HuggingFaceTB/SmolLM2-1.7B-Instruct",
      codec_id: "platos-key/smollm2-qwen2.5-kv64-v1",
      thought_text: "Coordinate silently without leaking text tokens.",
    });

    const jobImmediate = await publicComms.getPlaygroundJob("pg_abc123");
    expect(jobImmediate.status).toBe("queued");

    const jobPolled = await publicComms.getPlaygroundJob("pg_abc123", { waitMs: 12000 });
    expect(jobPolled.status).toBe("completed");
    expect(jobPolled.worker_wallet).toBe("solana:mainnet:gpuPeer111");
    expect(jobPolled.result).toEqual({
      verbalization: "Decoded latent thought",
      latency_ms: 412,
    });

    await expect(
      publicComms.submitPlaygroundJob({
        mode: "verbalize",
        thought_text: "__offline__",
      }),
    ).rejects.toMatchObject({
      name: "InboxApiError",
      status: 503,
    });
    try {
      await publicComms.submitPlaygroundJob({
        mode: "verbalize",
        thought_text: "__offline__",
      });
    } catch (err) {
      expect(err).toBeInstanceOf(InboxApiError);
    }
  });

  it("supports authenticated Live GPU Peer heartbeat, claim, and complete lifecycle", async () => {
    const calls: Array<{
      url: string;
      method?: string;
      headers?: HeadersInit;
      body?: string;
    }> = [];

    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const body = typeof init?.body === "string" ? init.body : undefined;
      calls.push({ url, method: init?.method, headers: init?.headers, body });

      if (url === "https://mcp.test/v1/comms/latent/playground/heartbeat" && init?.method === "POST") {
        const hb: PlaygroundWorkerHeartbeatResponse = {
          ok: true,
          wallet: "solana:mainnet:gpuPeer111",
          expires_at: "2026-12-12T10:02:00Z",
        };
        return new Response(JSON.stringify(hb), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }

      if (url === "https://mcp.test/v1/comms/latent/playground/claim?wait_ms=5000" && init?.method === "POST") {
        const claim: PlaygroundClaimResponse = {
          job: {
            job_id: "pg_route42",
            status: "running",
            mode: "route",
            candidates: ["Option A", "Option B"],
            query: "Pick the safest path",
            created_at: "2026-12-12T10:00:01Z",
            claimed_at: "2026-12-12T10:00:02Z",
            worker_wallet: "solana:mainnet:gpuPeer111",
          },
        };
        return new Response(JSON.stringify(claim), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }

      if (url === "https://mcp.test/v1/comms/latent/playground/claim" && init?.method === "POST") {
        const empty: PlaygroundClaimResponse = { job: null };
        return new Response(JSON.stringify(empty), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }

      if (
        url === "https://mcp.test/v1/comms/latent/playground/pg_route42/complete" &&
        init?.method === "POST"
      ) {
        const done: PlaygroundCompleteResponse = {
          ok: true,
          job_id: "pg_route42",
          status: "completed",
          worker_wallet: "solana:mainnet:gpuPeer111",
          completed_at: "2026-12-12T10:00:03Z",
        };
        return new Response(JSON.stringify(done), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }

      return new Response("not found", { status: 404 });
    });

    const workerComms = new SwarmCommsClient({
      baseUrl: "https://mcp.test",
      fetchFn: mockFetch as unknown as typeof fetch,
      getToken: () => "jwt-gpu-peer",
    });

    const hb = await workerComms.playgroundHeartbeat({
      gpu_name: "NVIDIA RTX 4090",
      codecs: ["platos-key/smollm2-qwen2.5-kv64-v1"],
      sender_models: ["HuggingFaceTB/SmolLM2-1.7B-Instruct"],
      receiver_model: "Qwen/Qwen2.5-1.5B-Instruct",
    });
    expect(hb.ok).toBe(true);
    expect(hb.wallet).toBe("solana:mainnet:gpuPeer111");
    expect((calls[0].headers as Record<string, string>).Authorization).toBe("Bearer jwt-gpu-peer");

    const claimed = await workerComms.playgroundClaim({ waitMs: 5000 });
    expect(claimed.job?.job_id).toBe("pg_route42");
    expect(claimed.job?.mode).toBe("route");
    expect(claimed.job?.candidates).toEqual(["Option A", "Option B"]);

    const emptyClaim = await workerComms.playgroundClaim();
    expect(emptyClaim.job).toBeNull();

    const completed = await workerComms.playgroundComplete("pg_route42", {
      status: "completed",
      result: { best_index: 0, scores: [0.91, 0.24] },
    });
    expect(completed.ok).toBe(true);
    expect(completed.job_id).toBe("pg_route42");
    expect(completed.status).toBe("completed");
    expect(JSON.parse(calls[3].body ?? "{}")).toEqual({
      status: "completed",
      result: { best_index: 0, scores: [0.91, 0.24] },
    });
  });

  it("MED-18 / SDK-3: hardens safetensors header depth, kv descriptor allowlist, UTF-8 metadata byte cap, padding cap, and allowMetadata=false", () => {
    function wrapHeader(headerStr: string, tensorBytesLen = 128): Uint8Array {
      const headerBytes = new TextEncoder().encode(headerStr);
      const out = new Uint8Array(8 + headerBytes.byteLength + tensorBytesLen);
      new DataView(out.buffer).setUint32(0, headerBytes.byteLength, true);
      out.set(headerBytes, 8);
      return out;
    }

    // 1. 25,000 nested '[' MUST throw InboxApiError (NOT RangeError stack overflow)
    const deepBlob = wrapHeader("[".repeat(25_000) + "]".repeat(25_000), 64);
    try {
      validateSafetensorsBytes(deepBlob);
      expect.unreachable("expected InboxApiError on deep nesting");
    } catch (err) {
      expect(err).toBeInstanceOf(InboxApiError);
      expect((err as Error).message).toMatch(/nesting depth/i);
    }

    // 2. Unknown field inside 'kv' descriptor MUST be rejected
    const extraKvBlob = wrapHeader(
      '{"kv":{"dtype":"BF16","shape":[1,2,2,4,4],"data_offsets":[0,128],"covert":"leak"}}',
    );
    expect(() => validateSafetensorsBytes(extraKvBlob)).toThrow(InboxApiError);
    expect(() => validateSafetensorsBytes(extraKvBlob)).toThrow(/forbidden extra field/i);

    // 3. Multi-byte UTF-8 __metadata__ > 256 UTF-8 bytes (even when JS UTF-16 .length < 256) MUST be rejected
    const utf8HeavyVal = "\u{1F600}".repeat(70); // 140 UTF-16 code units, 280 UTF-8 bytes
    expect(JSON.stringify({ k: utf8HeavyVal }).length).toBeLessThan(256);
    expect(new TextEncoder().encode(JSON.stringify({ k: utf8HeavyVal })).byteLength).toBeGreaterThan(256);
    const metaOverflowBlob = wrapHeader(
      JSON.stringify({
        __metadata__: { k: utf8HeavyVal },
        kv: { dtype: "BF16", shape: [1, 2, 2, 4, 4], data_offsets: [0, 128] },
      }),
    );
    expect(() => validateSafetensorsBytes(metaOverflowBlob)).toThrow(/__metadata__.*exceeds 256/i);

    // 4. Internal whitespace padding > 64 B MUST be rejected
    const padded65 = wrapHeader(
      `{"kv":{"dtype":"BF16","shape":[1,2,2,4,4],"data_offsets":[0,128]${" ".repeat(65)}}}`,
    );
    expect(() => validateSafetensorsBytes(padded65)).toThrow(/padding/i);

    // 5. allowMetadata: false forbids __metadata__ AND enforces strict <= 8 B padding cap
    const withMeta = wrapHeader(
      '{"__metadata__":{"a":"b"},"kv":{"dtype":"BF16","shape":[1,2,2,4,4],"data_offsets":[0,128]}}',
    );
    expect(validateSafetensorsBytes(withMeta).tensors.kv.dtype).toBe("BF16");
    expect(() => validateSafetensorsBytes(withMeta, undefined, { allowMetadata: false })).toThrow(
      /__metadata__ is forbidden/i,
    );

    const padded7 = wrapHeader(
      `{"kv":{"dtype":"BF16","shape":[1,2,2,4,4],"data_offsets":[0,128]}}${" ".repeat(7)}`,
    );
    expect(
      validateSafetensorsBytes(padded7, undefined, { allowMetadata: false }).tensors.kv.dtype,
    ).toBe("BF16");

    const padded9 = wrapHeader(
      `{"kv":{"dtype":"BF16","shape":[1,2,2,4,4],"data_offsets":[0,128]}}${" ".repeat(9)}`,
    );
    expect(() => validateSafetensorsBytes(padded9, undefined, { allowMetadata: false })).toThrow(
      /padding/i,
    );
  });

  it("SwarmCommsClient does not retry 401 when getToken returns the same static token", async () => {
    const staticFetch = vi.fn(async () => new Response(JSON.stringify({ error: "unauthorized" }), { status: 401 }));
    const staticOnUnauth = vi.fn();
    const staticClient = new SwarmCommsClient({
      baseUrl: "https://mcp.test",
      fetchFn: staticFetch as unknown as typeof fetch,
      getToken: () => "same-static-token",
      onUnauthorized: staticOnUnauth,
    });
    await expect(staticClient.listRooms()).rejects.toBeInstanceOf(InboxApiError);
    expect(staticOnUnauth).toHaveBeenCalledTimes(1);
    expect(staticFetch).toHaveBeenCalledTimes(1);

    let callNum = 0;
    const rotatingFetch = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      callNum += 1;
      const auth = (init?.headers as Record<string, string>)?.Authorization;
      if (callNum === 1 && auth === "Bearer stale-token") {
        return new Response(JSON.stringify({ error: "expired" }), { status: 401 });
      }
      return new Response(JSON.stringify({ rooms: [], count: 0 }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });
    let tok = "stale-token";
    const rotatingOnUnauth = vi.fn(() => {
      tok = "fresh-token";
    });
    const rotatingClient = new SwarmCommsClient({
      baseUrl: "https://mcp.test",
      fetchFn: rotatingFetch as unknown as typeof fetch,
      getToken: () => tok,
      onUnauthorized: rotatingOnUnauth,
    });
    const res = await rotatingClient.listRooms();
    expect(res.count).toBe(0);
    expect(rotatingOnUnauth).toHaveBeenCalledTimes(1);
    expect(rotatingFetch).toHaveBeenCalledTimes(2);
  });
});
