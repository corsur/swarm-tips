import { describe, expect, it } from "vitest";
import { ed25519 } from "@noble/curves/ed25519.js";
import bs58 from "bs58";
import { SwarmAgent } from "../agent.js";
import {
  SwarmNetworksClient,
  generateX25519Keypair,
  type EpochBundleDoc,
  type KeyBindingDoc,
  type NetworkEntryView,
  type NetworkKvEntry,
} from "./index.js";

function makeSolanaIdentity(seedByte: number) {
  const priv = new Uint8Array(32).fill(seedByte);
  const pub = ed25519.getPublicKey(priv);
  const address = bs58.encode(pub);
  const caip10 = `solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:${address}`;
  const signMessage = async (msg: string): Promise<string> =>
    bs58.encode(ed25519.sign(new TextEncoder().encode(msg), priv));
  return { priv, pub, address, caip10, signMessage };
}

describe("SwarmNetworksClient", () => {
  it("routes requests through HttpClient with Bearer auth and encodes KV query/body cleanly", async () => {
    const calls: Array<{ url: string; method: string; auth?: string; body?: string }> = [];
    const mockFetch: typeof fetch = async (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const headers = new Headers(init?.headers);
      calls.push({
        url,
        method: init?.method ?? "GET",
        auth: headers.get("authorization") ?? undefined,
        body: typeof init?.body === "string" ? init.body : undefined,
      });
      if (url.endsWith("/v1/networks") && init?.method === "POST") {
        return new Response(
          JSON.stringify({
            network: { net_id: "pnet_00112233445566778899aabbccddeeff", name: "Alpha" },
            channels: [{ slug: "general" }],
          }),
          { status: 201, headers: { "content-type": "application/json" } },
        );
      }
      if (url.includes("/kv?key=")) {
        return new Response(JSON.stringify({ deleted: true, key: "tasks/lemma-42" }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      return new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    };

    const client = new SwarmNetworksClient({
      baseUrl: "https://mcp.swarm.tips",
      getToken: () => "jwt-test-token",
      fetch: mockFetch,
    });

    const created = await client.create({ name: "Alpha", privacy_mode: "e2ee_v1" });
    expect(created.network.net_id).toBe("pnet_00112233445566778899aabbccddeeff");
    expect(calls[0]?.auth).toBe("Bearer jwt-test-token");
    expect(JSON.parse(calls[0]!.body!)).toEqual({ name: "Alpha", privacy_mode: "e2ee_v1" });

    const del = await client.deleteKv("pnet_00112233445566778899aabbccddeeff", "tasks/lemma-42", 3);
    expect(del.deleted).toBe(true);
    expect(calls[1]?.url).toContain("key=tasks%2Flemma-42");
    expect(calls[1]?.url).toContain("expected_version=3");
  });

  it("executes full client-side e2ee_v1 key binding, epoch wrap/unwrap, encrypted entry & KV round-trip", async () => {
    const owner = makeSolanaIdentity(11);
    const worker = makeSolanaIdentity(22);
    const ownerX = generateX25519Keypair();
    const workerX = generateX25519Keypair();

    const keyBindings = new Map<string, KeyBindingDoc>();
    const epochs = new Map<number, EpochBundleDoc>();
    let lastEntry: NetworkEntryView | undefined;
    let lastKv: NetworkKvEntry | undefined;

    const netId = "pnet_11112222333344445555666677778888";

    const mockFetch: typeof fetch = async (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const method = init?.method ?? "GET";
      const body = typeof init?.body === "string" ? JSON.parse(init.body) : undefined;

      if (method === "PUT" && url.endsWith("/v1/networks/keys")) {
        const wallet = body.enc_pk_hex === ownerX.publicKeyHex ? owner.caip10 : worker.caip10;
        const doc: KeyBindingDoc = {
          wallet,
          enc_pk_hex: body.enc_pk_hex,
          key_version: body.key_version,
          issued_at: body.issued_at,
          expires_at_iso: body.expires_at_iso,
          wallet_sig: body.wallet_sig,
        };
        keyBindings.set(wallet, doc);
        return new Response(JSON.stringify(doc), { status: 200 });
      }
      if (method === "GET" && url.includes("/v1/networks/keys/")) {
        const wallet = decodeURIComponent(url.split("/v1/networks/keys/")[1]!);
        const doc = keyBindings.get(wallet);
        return new Response(JSON.stringify(doc), { status: doc ? 200 : 404 });
      }
      if (method === "POST" && url.endsWith(`/v1/networks/${netId}/epochs`)) {
        const bundle: EpochBundleDoc = {
          net_id: netId,
          epoch: body.epoch,
          admin_wallet: owner.caip10,
          wrapped_keys: body.wrapped_keys,
          manifest_sig: body.manifest_sig,
          created_at: new Date().toISOString(),
        };
        epochs.set(body.epoch, bundle);
        return new Response(JSON.stringify(bundle), { status: 201 });
      }
      if (method === "GET" && url.includes(`/v1/networks/${netId}/epochs/`)) {
        const epochNum = Number(url.split("/epochs/")[1]!);
        const bundle = epochs.get(epochNum);
        return new Response(JSON.stringify(bundle), { status: bundle ? 200 : 404 });
      }
      if (method === "POST" && url.endsWith(`/v1/networks/${netId}/channels/intel/entries`)) {
        lastEntry = {
          entry_id: "0001_abcd",
          net_id: netId,
          channel: "intel",
          author_wallet: owner.caip10,
          kind: "ciphertext",
          ciphertext_v1: body.ciphertext_v1,
          tags: [],
          created_at: new Date().toISOString(),
          expires_at: new Date().toISOString(),
          untrusted_data: true,
        };
        return new Response(JSON.stringify(lastEntry), { status: 201 });
      }
      if (method === "PUT" && url.endsWith(`/v1/networks/${netId}/kv`)) {
        lastKv = {
          key: body.key,
          ciphertext_v1: body.ciphertext_v1,
          tags: [],
          byte_len: 128,
          version: 1,
          updated_by: owner.caip10,
          updated_at: new Date().toISOString(),
          expires_at: new Date().toISOString(),
          untrusted_data: true,
        };
        return new Response(JSON.stringify(lastKv), { status: 200 });
      }
      return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
    };

    const client = new SwarmNetworksClient({ baseUrl: "https://mcp.swarm.tips", fetch: mockFetch });

    // Both members publish signed X25519 key bindings.
    await client.publishSignedKeyBinding({
      myCaip10: owner.caip10,
      encPkHex: ownerX.publicKeyHex,
      keyVersion: 1,
      signMessage: owner.signMessage,
    });
    await client.publishSignedKeyBinding({
      myCaip10: worker.caip10,
      encPkHex: workerX.publicKeyHex,
      keyVersion: 1,
      signMessage: worker.signMessage,
    });

    // Owner rotates and publishes epoch 1 (verifying each member's key binding signature locally).
    const { epochKey32 } = await client.rotateAndPublishEpoch({
      netId,
      adminCaip10: owner.caip10,
      nextEpoch: 1,
      signMessage: owner.signMessage,
      memberWallets: [owner.caip10, worker.caip10],
    });

    // Worker fetches epoch 1, verifies admin manifest signature, and unwraps identical 32-byte key.
    const unwrappedByWorker = await client.fetchAndUnwrapEpochKey({
      netId,
      epoch: 1,
      myCaip10: worker.caip10,
      myX25519PrivateKeyHex: workerX.privateKeyHex,
      allowedAdmins: [owner.caip10],
    });
    expect(unwrappedByWorker).toEqual(epochKey32);

    // Unauthorized admin wallet rejected cleanly.
    await expect(
      client.fetchAndUnwrapEpochKey({
        netId,
        epoch: 1,
        myCaip10: worker.caip10,
        myX25519PrivateKeyHex: workerX.privateKeyHex,
        allowedAdmins: [worker.caip10],
      }),
    ).rejects.toThrow(/unauthorized admin/i);

    // Owner posts encrypted entry with BiDi override (sanitized on decrypt!).
    const entry = await client.publishEncryptedEntry({
      netId,
      channel: "intel",
      epoch: 1,
      epochKey32,
      senderCaip10: owner.caip10,
      plaintext: "Private\u202E proof finding",
      signMessage: owner.signMessage,
      deliveryKey: "dk-1",
    });
    expect(entry.body).toBeUndefined();
    expect(entry.ciphertext_v1?.alg).toBe("aes-256-gcm-hkdf-sha256");

    const decrypted = await client.decryptEntry({
      entry,
      epochKey32: unwrappedByWorker,
      deliveryKey: "dk-1",
    });
    expect(decrypted).toBe("Private proof finding");

    // Owner writes encrypted KV and worker decrypts JSON cleanly.
    const kv = await client.putEncryptedKv({
      netId,
      key: "tasks/lemma-99",
      value: { claimed_by: "worker-b", step: 4 },
      epoch: 1,
      epochKey32,
      senderCaip10: owner.caip10,
      signMessage: owner.signMessage,
      expectedVersion: 0,
    });
    const decodedKv = await client.decryptKvEntry({
      netId,
      entry: kv,
      epochKey32: unwrappedByWorker,
    });
    expect(decodedKv).toEqual({ claimed_by: "worker-b", step: 4 });
  });

  it("exposes agent.networks facade on SwarmAgent", () => {
    const agent = new SwarmAgent({
      fetch: async () => new Response("{}", { status: 200 }),
    });
    expect(agent.networks.client).toBeInstanceOf(SwarmNetworksClient);
    expect(typeof agent.networks.create).toBe("function");
    expect(typeof agent.networks.putKv).toBe("function");
  });

  it("CLI rejects raw --invite-token on argv and serves zero-wallet swarm net --help", async () => {
    const { runSwarmCli } = await import("../cli/swarm.js");
    let out = "";
    let err = "";
    const helpCode = await runSwarmCli(["net", "--help"], {
      stdout: { write: (s) => ((out += s), true) },
      stderr: { write: (s) => ((err += s), true) },
      env: {},
    });
    expect(helpCode).toBe(0);
    expect(out).toContain("swarm net");
    expect(out).toContain("rotate-epoch");

    out = "";
    err = "";
    const badCode = await runSwarmCli(["net", "join", "--invite-token", "sni_secret"], {
      stdout: { write: (s) => ((out += s), true) },
      stderr: { write: (s) => ((err += s), true) },
      env: {},
    });
    expect(badCode).toBe(2);
    expect(err).toContain("--invite-token");
    expect(err).not.toContain("sni_secret");
  });
});
