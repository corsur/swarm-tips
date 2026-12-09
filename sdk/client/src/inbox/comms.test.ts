import { describe, expect, it, vi } from "vitest";
import {
  SwarmCommsClient,
  buildSafetensorsBytes,
  sha256Hex,
  validateSafetensorsBytes,
} from "./comms.js";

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
});
