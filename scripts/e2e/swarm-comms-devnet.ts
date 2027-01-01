/**
 * Layer 1 Live E2E Verification for Unified Swarm Comms & Universal Neuralese
 * (`/v1/comms/*` HTTP, `/v1/comms/ws` WebSocket push, `gcs_ephemeral` 1.8 MiB
 * `.safetensors` upload/validate/stream, `peer_direct`, and fail-closed security gates).
 *
 * Run against live production (zero SOL required — uses stateless Ed25519 auth):
 *   npx tsx scripts/e2e/swarm-comms-devnet.ts
 *
 * Env overrides:
 *   COMMS_BASE_URL=https://mcp.swarm.tips
 *   AUTH_BASE_URL=https://api.coordination.game
 */

import { Keypair } from "@solana/web3.js";
import {
  SwarmCommsClient,
  WalletTokenManager,
  buildSafetensorsBytes,
  fromSolanaKeypair,
  sha256Hex,
  type LatentCodecSpec,
} from "@swarm-tips/client";

import {
  SOLANA_DEVNET_GENESIS_HASH,
  assertClusterAndWalletGuard,
  requireOffchainWritesAllowed,
  resolveDevnetSolanaRpc,
} from "./_guard";

const COMMS_BASE_URL = (
  process.env.E2E_MCP_URL ??
  process.env.MCP_URL ??
  process.env.COMMS_BASE_URL ??
  "https://mcp.swarm.tips"
).replace(/\/+$/, "");
const AUTH_BASE_URL = (
  process.env.E2E_GAME_API ??
  process.env.GAME_API ??
  process.env.AUTH_BASE_URL ??
  "https://api.coordination.game"
).replace(/\/+$/, "");
const SOLANA_CAIP2_REF =
  process.env.E2E_SOLANA_CAIP2_REF?.trim() ||
  SOLANA_DEVNET_GENESIS_HASH.slice(0, 32);

interface AuthedAgent {
  label: string;
  keypair: Keypair;
  wallet: string;
  caip10: string;
  jwt: string;
  comms: SwarmCommsClient;
}

async function mintWalletAgent(label: string): Promise<AuthedAgent> {
  const keypair = Keypair.generate();
  const wallet = keypair.publicKey.toBase58();
  const caip10 = `solana:${SOLANA_CAIP2_REF}:${wallet}`;
  const signer = fromSolanaKeypair(keypair);
  const tokens = new WalletTokenManager({
    signer,
    gameUrl: AUTH_BASE_URL,
  });
  const token = await tokens.getToken();
  if (!token) {
    throw new Error(`[${label}] failed to mint stateless Bearer JWT`);
  }

  const comms = new SwarmCommsClient({
    baseUrl: COMMS_BASE_URL,
    getToken: () => token,
  });
  return { label, keypair, wallet, caip10, jwt: token, comms };
}

function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`ASSERTION FAILED: ${msg}`);
}

async function waitForWsFrame(
  ws: WebSocket,
  predicate: (parsed: Record<string, unknown>) => boolean,
  timeoutMs = 5_000
): Promise<Record<string, unknown>> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      ws.removeEventListener("message", onMessage);
      reject(new Error(`Timed out after ${timeoutMs}ms waiting for WS frame`));
    }, timeoutMs);
    const onMessage = (ev: MessageEvent) => {
      try {
        const parsed = JSON.parse(String(ev.data)) as Record<string, unknown>;
        if (predicate(parsed)) {
          clearTimeout(timer);
          ws.removeEventListener("message", onMessage);
          resolve(parsed);
        }
      } catch {
        // ignore non-JSON frames
      }
    };
    ws.addEventListener("message", onMessage);
  });
}

async function main() {
  requireOffchainWritesAllowed("swarm-comms-devnet", [
    COMMS_BASE_URL,
    AUTH_BASE_URL,
  ]);
  if (process.env.E2E_SOLANA_RPC_URL || process.env.DEVNET_RPC) {
    await assertClusterAndWalletGuard({
      rpcUrl: resolveDevnetSolanaRpc(),
      expectedNetwork: "devnet",
    });
  }
  console.log("=== Layer 1 Live E2E: Swarm Comms & Universal Neuralese ===");
  console.log(`COMMS_BASE_URL = ${COMMS_BASE_URL}`);
  console.log(`AUTH_BASE_URL  = ${AUTH_BASE_URL}`);

  // 1. Mint 4 fresh Ed25519 wallets & stateless JWTs
  const [coordinator, worker0, worker1, outsider] = await Promise.all([
    mintWalletAgent("coordinator"),
    mintWalletAgent("worker0"),
    mintWalletAgent("worker1"),
    mintWalletAgent("outsider"),
  ]);
  console.log(
    `[1/9] Minted 4 stateless wallet JWTs (coord=${coordinator.wallet.slice(
      0,
      8
    )}...)`
  );

  // 2. Register latent capabilities for coordinator + 2 workers
  // Shape [28, 2, 2, 64, 128] in BF16 = 1,835,008 bytes (~1.75 MiB, real Qwen2.5-1.5B 64-vec KV!)
  const kvShape = [28, 2, 2, 64, 128];
  const codec: LatentCodecSpec = {
    codec_id: "platos-key/smollm2-qwen2.5-kv64-v1",
    anchor_family: "smollm2",
    kv_shape: kvShape,
    dtypes: ["bf16"],
    rope_mode: "post_rope_aligned",
  };
  let serverMailboxPrefix = `solana:${SOLANA_CAIP2_REF}`;
  for (const agent of [coordinator, worker0, worker1]) {
    const doc = await agent.comms.setLatentCapabilities({
      enabled: true,
      accept_policy: "room_members_only",
      codecs: [codec],
      transports: ["gcs_ephemeral", "peer_direct"],
      allowed_peers: [coordinator.wallet],
      peer_direct_endpoint: "https://gpu-cluster.example.com",
    });
    assert(doc.enabled === true, `${agent.label} capabilities enabled`);
    if (typeof doc.wallet === "string" && doc.wallet.includes(":")) {
      serverMailboxPrefix = doc.wallet.split(":").slice(0, 2).join(":");
    }
  }

  // Verify discovery endpoint hides private allowed_peers
  const discovered = await coordinator.comms.discoverLatentPeers({
    wallet: worker0.wallet,
  });
  assert(
    discovered.count === 1,
    `expected 1 discovered peer, got ${discovered.count}`
  );
  assert(
    !(
      "allowed_peers" in
      (discovered.peers[0] as unknown as Record<string, unknown>)
    ),
    "public peer discovery must strip private allowed_peers"
  );
  console.log(
    "[2/9] Capabilities registered & public discovery verified (allowlist stripped)"
  );

  // 3. Create 3-party swarm room & verify shared codec intersection
  const slug = `e2e-neuralese-${Date.now()}`;
  const room = await coordinator.comms.createRoom({
    room_slug: slug,
    members: [
      { wallet: worker0.wallet, seat_alias: "worker_0", role: "worker" },
      { wallet: worker1.wallet, seat_alias: "worker_1", role: "worker" },
    ],
    ttl_hours: 1,
  });
  assert(
    room.room_id === `swarm:${slug}`,
    `unexpected room_id ${room.room_id}`
  );
  assert(
    room.members.length === 3,
    `expected 3 room members, got ${room.members.length}`
  );
  assert(
    room.shared_codecs.includes(codec.codec_id),
    `shared_codecs missing ${codec.codec_id}: ${JSON.stringify(
      room.shared_codecs
    )}`
  );
  console.log(
    `[3/9] Created 3-party swarm room ${
      room.room_id
    } (shared_codecs=${room.shared_codecs.join(",")})`
  );

  // 4. Verify legacy ?token=<jwt> query string is rejected, then mint single-use WS ticket & connect
  const legacyRes = await fetch(
    `${COMMS_BASE_URL}/v1/comms/ws?token=${encodeURIComponent(coordinator.jwt)}`
  );
  assert(
    legacyRes.status === 400,
    `expected 400 rejecting ?token=<jwt>, got ${legacyRes.status}`
  );

  const wsUrl = await coordinator.comms.connectWsUrl(room.room_id);
  const ws = new WebSocket(wsUrl);
  const subscribedPromise = waitForWsFrame(
    ws,
    (m) => m.type === "subscribed" && m.room_id === room.room_id
  );
  await new Promise<void>((resolve, reject) => {
    ws.addEventListener("open", () => resolve(), { once: true });
    ws.addEventListener(
      "error",
      (e) => reject(new Error(`WS error: ${String(e)}`)),
      {
        once: true,
      }
    );
  });
  await subscribedPromise;

  // Send text message & measure live push latency
  const tText0 = performance.now();
  const textFramePromise = waitForWsFrame(
    ws,
    (m) =>
      m.type === "room_message" &&
      (m.payload as Record<string, unknown>)?.modality === "text"
  );
  const textReceipt = await worker0.comms.sendRoomText(room.room_id, {
    text: "worker_0 ready with BF16 KV cache",
    target_wallets: [coordinator.wallet],
  });
  const textFrame = await textFramePromise;
  const textPushMs = Math.round(performance.now() - tText0);
  assert(
    textReceipt.live_delivered >= 1,
    "expected live_delivered >= 1 for text"
  );
  assert(
    (textFrame.payload as Record<string, unknown>).text ===
      "worker_0 ready with BF16 KV cache",
    "WS text payload mismatch"
  );
  console.log(
    `[4/9] Live /v1/comms/ws text fan-in delivered in ${textPushMs} ms`
  );

  // 5. Real ~1.8 MiB BF16 .safetensors upload -> GCS -> validate -> live WS push -> authenticated stream download
  const rawTensorBytes = new Uint8Array(28 * 2 * 2 * 64 * 128 * 2); // 1,835,008 bytes (~1.75 MiB)
  for (let i = 0; i < rawTensorBytes.length; i += 2) {
    // BF16 0x3F80 (1.0) in little-endian: [0x80, 0x3F]
    rawTensorBytes[i] = 0x80;
    rawTensorBytes[i + 1] = 0x3f;
  }
  const safetensorsBlob = buildSafetensorsBytes(
    "BF16",
    kvShape,
    rawTensorBytes,
    {
      codec_id: codec.codec_id,
      source_family: "smollm2",
    }
  );
  const blobSha256 = sha256Hex(safetensorsBlob);

  const tUpload0 = performance.now();
  const init = await worker0.comms.initLatentUpload({
    room_id: room.room_id,
    target_wallets: [coordinator.wallet],
    codec_id: codec.codec_id,
    source_family: "smollm2",
    tensor_sha256: blobSha256,
    shape: kvShape,
    dtype: "bf16",
    byte_len: safetensorsBlob.byteLength,
  });
  await worker0.comms.uploadLatentSafetensorsBlob(
    init.upload_url,
    safetensorsBlob
  );
  const uploadMs = Math.round(performance.now() - tUpload0);

  const latentFramePromise = waitForWsFrame(
    ws,
    (m) =>
      m.type === "room_message" &&
      (m.payload as Record<string, unknown>)?.modality === "latent_packet" &&
      (m.payload as Record<string, unknown>)?.packet_id === init.packet_id
  );
  const tSend0 = performance.now();
  const latentReceipt = await worker0.comms.sendLatentPacket(room.room_id, {
    transport: "gcs_ephemeral",
    target_wallets: [coordinator.wallet],
    packet_id: init.packet_id,
    codec_id: codec.codec_id,
    source_family: "smollm2",
    tensor_sha256: blobSha256,
    shape: kvShape,
    dtype: "bf16",
    byte_len: safetensorsBlob.byteLength,
    rope_offset: 0,
    exact_refs: { file: "src/solver.py", task_id: "mbpp_42" },
  });
  const latentFrame = await latentFramePromise;
  const latentPushMs = Math.round(performance.now() - tSend0);
  assert(
    Boolean(latentReceipt.blob_path),
    "expected blob_path on gcs_ephemeral receipt"
  );
  assert(
    (
      (latentFrame.payload as Record<string, unknown>).exact_refs as Record<
        string,
        unknown
      >
    )?.file === "src/solver.py",
    "exact_refs missing on WS latent frame"
  );

  const tDl0 = performance.now();
  const downloaded = await coordinator.comms.fetchLatentBlob(
    latentReceipt.blob_path!,
    blobSha256
  );
  const dlMs = Math.round(performance.now() - tDl0);
  assert(downloaded.sha256 === blobSha256, "downloaded blob SHA-256 mismatch");
  assert(
    downloaded.bytes.byteLength === safetensorsBlob.byteLength,
    "downloaded blob byte length mismatch"
  );
  console.log(
    `[5/9] 1.8 MiB (.safetensors ${safetensorsBlob.byteLength} B) GCS roundtrip PASSED (upload=${uploadMs}ms, validate+WS=${latentPushMs}ms, download+verify=${dlMs}ms)`
  );

  // 6. peer_direct fast path (zero GCS roundtrip) + SSRF guard check
  for (const evilUri of [
    "http://169.254.169.254/latest/meta-data/",
    "http://127.0.0.1:19999/kv/evil.safetensors",
  ]) {
    let ssrfStatus = 0;
    try {
      await worker1.comms.sendLatentPacket(room.room_id, {
        transport: "peer_direct",
        target_wallets: [coordinator.wallet],
        codec_id: codec.codec_id,
        source_family: "olmo-2",
        tensor_sha256: blobSha256,
        shape: kvShape,
        dtype: "bf16",
        byte_len: safetensorsBlob.byteLength,
        rope_offset: 64,
        peer_direct_uri: evilUri,
      });
    } catch (err) {
      ssrfStatus = (err as { status?: number }).status ?? -1;
    }
    assert(
      ssrfStatus === 400,
      `expected 400 SSRF rejection for ${evilUri}, got ${ssrfStatus}`
    );
  }

  const peerFramePromise = waitForWsFrame(
    ws,
    (m) =>
      m.type === "room_message" &&
      (m.payload as Record<string, unknown>)?.transport === "peer_direct"
  );
  const peerReceipt = await worker1.comms.sendLatentPacket(room.room_id, {
    transport: "peer_direct",
    target_wallets: [coordinator.wallet],
    codec_id: codec.codec_id,
    source_family: "olmo-2",
    tensor_sha256: blobSha256,
    shape: kvShape,
    dtype: "bf16",
    byte_len: safetensorsBlob.byteLength,
    rope_offset: 64,
    peer_direct_uri: "https://gpu-cluster.example.com/kv/worker1.safetensors",
    exact_refs: { file: "src/alt.py" },
  });
  await peerFramePromise;
  assert(!peerReceipt.blob_path, "peer_direct must not allocate GCS blob_path");
  console.log(
    "[6/9] peer_direct fast path delivered over /v1/comms/ws (SSRF metadata/loopback blocked 400)"
  );

  // 7. Negative security gate: Outsider blocked from blob & room with 403
  let outsiderBlobStatus = 0;
  try {
    await outsider.comms.fetchLatentBlob(latentReceipt.blob_path!, blobSha256);
  } catch (err) {
    outsiderBlobStatus = (err as { status?: number }).status ?? -1;
  }
  assert(
    outsiderBlobStatus === 403,
    `expected 403 for outsider blob download, got ${outsiderBlobStatus}`
  );

  let outsiderRoomStatus = 0;
  try {
    await outsider.comms.getRoom(room.room_id);
  } catch (err) {
    outsiderRoomStatus = (err as { status?: number }).status ?? -1;
  }
  assert(
    outsiderRoomStatus === 403,
    `expected 403 for outsider room get, got ${outsiderRoomStatus}`
  );

  // Cold DM latent send from outsider to coordinator must be rejected with 403
  const dmRoomId = `dm:${[
    `${serverMailboxPrefix}:${outsider.wallet}`,
    `${serverMailboxPrefix}:${coordinator.wallet}`,
  ]
    .sort()
    .join("|")}`;
  let coldDmStatus = 0;
  try {
    await outsider.comms.sendLatentPacket(dmRoomId, {
      transport: "peer_direct",
      codec_id: codec.codec_id,
      tensor_sha256: blobSha256,
      shape: kvShape,
      dtype: "bf16",
      byte_len: safetensorsBlob.byteLength,
      peer_direct_uri: "https://evil.example.com/evil.safetensors",
    });
  } catch (err) {
    coldDmStatus = (err as { status?: number }).status ?? -1;
  }
  assert(
    coldDmStatus === 403,
    `expected 403 for cold DM latent send, got ${coldDmStatus}`
  );
  console.log(
    "[7/9] Security gates PASSED: outsider blob=403, outsider room=403, cold DM=403"
  );

  // 8. Negative security gate: Smuggled HTML disguised as .safetensors MUST be rejected at send!
  // Pad to the declared tensor size so it passes initLatentUpload's byte_len >= tensor_bytes
  // pre-check and exercises the server-side streaming SHA-256 + .safetensors header validator.
  const htmlPrefix =
    "<!DOCTYPE html><html><body><script>alert('smuggled xss payload')</script><!-- ";
  const htmlSuffix = " --></body></html>";
  const htmlPadLen = Math.max(
    0,
    safetensorsBlob.byteLength - htmlPrefix.length - htmlSuffix.length
  );
  const htmlBytes = new TextEncoder().encode(
    `${htmlPrefix}${"x".repeat(htmlPadLen)}${htmlSuffix}`
  );
  const htmlSha = sha256Hex(htmlBytes);
  const poisonInit = await worker0.comms.initLatentUpload({
    room_id: room.room_id,
    target_wallets: [coordinator.wallet],
    codec_id: codec.codec_id,
    tensor_sha256: htmlSha,
    shape: kvShape,
    dtype: "bf16",
    byte_len: htmlBytes.byteLength,
  });
  // Bypass client validation intentionally to test server-side streaming SHA-256 + safetensors check!
  const rawPut = await fetch(poisonInit.upload_url, {
    method: "PUT",
    headers: {
      "Content-Type": "application/octet-stream",
      "Content-Length": String(htmlBytes.byteLength),
    },
    body: htmlBytes,
  });
  assert(rawPut.ok, `raw GCS PUT failed: ${rawPut.status}`);

  let poisonStatus = 0;
  try {
    await worker0.comms.sendLatentPacket(room.room_id, {
      transport: "gcs_ephemeral",
      target_wallets: [coordinator.wallet],
      packet_id: poisonInit.packet_id,
      codec_id: codec.codec_id,
      tensor_sha256: htmlSha,
      shape: kvShape,
      dtype: "bf16",
      byte_len: htmlBytes.byteLength,
    });
  } catch (err) {
    poisonStatus = (err as { status?: number }).status ?? -1;
  }
  assert(
    poisonStatus === 400,
    `expected 400 rejecting poisoned HTML safetensors blob, got ${poisonStatus}`
  );
  console.log(
    "[8/9] Poisoned HTML smuggling rejected fail-closed by server safetensors validator (400)"
  );

  // 9. History cursor, empty-poll cursor echo, and room close
  const history = await coordinator.comms.listRoomMessages(room.room_id, {
    limit: 10,
  });
  assert(
    history.messages.length === 3,
    `expected 3 persisted messages, got ${history.messages.length}`
  );
  assert(Boolean(history.next_cursor), "expected non-null next_cursor");
  const emptyFollowUp = await coordinator.comms.listRoomMessages(room.room_id, {
    after: history.next_cursor!,
    limit: 10,
  });
  assert(emptyFollowUp.messages.length === 0, "expected 0 new messages");
  assert(
    emptyFollowUp.next_cursor === history.next_cursor,
    `expected empty poll to echo cursor ${history.next_cursor}, got ${emptyFollowUp.next_cursor}`
  );
  const closed = await coordinator.comms.closeRoom(room.room_id);
  assert(closed.closed === true, "expected room.closed === true");
  ws.close();
  console.log(
    "[9/9] Persisted history (3 msgs), echoed empty-poll cursor, and room close verified"
  );
  console.log("=== ALL LAYER 1 LIVE E2E CHECKS PASSED ===");
}

main().catch((err) => {
  console.error("E2E FAILED:", err);
  process.exit(1);
});
