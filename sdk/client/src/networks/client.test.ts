import {
  chmodSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { ed25519 } from "@noble/curves/ed25519.js";
import { secp256k1 } from "@noble/curves/secp256k1.js";
import { keccak_256 } from "@noble/hashes/sha3.js";
import bs58 from "bs58";
import { SwarmAgent } from "../agent.js";
import { runNetCommand } from "../cli/networks.js";
import type { SwarmSigner } from "../signer/types.js";
import {
  SwarmNetworksClient,
  bytesToHex,
  encryptPayloadV1,
  generateEpochKey,
  generateX25519Keypair,
  verifyEpochBundle,
  verifyKeyBinding,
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

function makeEvmTestSigner(seedByte: number): {
  signer: SwarmSigner;
  caip10: string;
} {
  const priv = new Uint8Array(32).fill(seedByte);
  const pubUncompressed = secp256k1.getPublicKey(priv, false);
  const addrHex = bytesToHex(keccak_256(pubUncompressed.subarray(1)).subarray(12, 32));
  const mixedCaseAddr: `0x${string}` = `0x${addrHex.slice(0, 20).toUpperCase()}${addrHex.slice(20)}`;
  const caip10 = `eip155:8453:0x${addrHex}`;
  const signer: SwarmSigner = {
    chain: "evm",
    address: mixedCaseAddr,
    signMessage: async (msg: string | Uint8Array) => {
      const msgBytes = typeof msg === "string" ? new TextEncoder().encode(msg) : msg;
      const prefix = new TextEncoder().encode(`\x19Ethereum Signed Message:\n${msgBytes.length}`);
      const payload = new Uint8Array(prefix.length + msgBytes.length);
      payload.set(prefix, 0);
      payload.set(msgBytes, prefix.length);
      const digest = keccak_256(payload);
      const recSig = secp256k1.sign(digest, priv, { prehash: false, format: "recovered" });
      const rsv = new Uint8Array(65);
      rsv.set(recSig.subarray(1, 65), 0);
      rsv[64] = recSig[0]! + 27;
      return `0x${bytesToHex(rsv)}` as `0x${string}`;
    },
  };
  return { signer, caip10 };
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

    // PN-OBS-5: getEpoch validates positive safe integer before HTTP request
    const callsBefore = calls.length;
    await expect(client.getEpoch("pnet_00112233445566778899aabbccddeeff", 0)).rejects.toThrow();
    await expect(client.getEpoch("pnet_00112233445566778899aabbccddeeff", -1)).rejects.toThrow();
    await expect(client.getEpoch("pnet_00112233445566778899aabbccddeeff", 1.5)).rejects.toThrow();
    await expect(client.getEpoch("pnet_00112233445566778899aabbccddeeff", Number.NaN)).rejects.toThrow();
    expect(calls.length).toBe(callsBefore);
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
          reply_to: body.reply_to,
          tags: [],
          created_at: new Date().toISOString(),
          expires_at: new Date().toISOString(),
          untrusted_data: true,
        };
        return new Response(JSON.stringify(lastEntry), { status: 201 });
      }
      if (method === "POST" && url.endsWith(`/v1/networks/${netId}/kv/batch-get`)) {
        const keys: string[] = Array.isArray(body?.keys) ? body.keys : [];
        const entries = lastKv && keys.includes(lastKv.key) ? [lastKv] : [];
        const missing = keys.filter((k) => !entries.some((e) => e.key === k));
        return new Response(
          JSON.stringify({ net_id: netId, entries, missing, untrusted_data: true }),
          { status: 200 },
        );
      }
      if (method === "PUT" && url.endsWith(`/v1/networks/${netId}/kv`)) {
        const nextVersion =
          typeof body.expected_version === "number" ? body.expected_version + 1 : 1;
        lastKv = {
          key: body.key,
          ciphertext_v1: body.ciphertext_v1,
          tags: [],
          byte_len: 128,
          version: nextVersion,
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
    const { epochKey32, skippedMembers } = await client.rotateAndPublishEpoch({
      netId,
      adminCaip10: owner.caip10,
      nextEpoch: 1,
      signMessage: owner.signMessage,
      memberWallets: [owner.caip10, worker.caip10],
    });
    expect(skippedMembers).toEqual([]);

    // Worker fetches epoch 1, verifies admin manifest signature, and unwraps identical 32-byte key.
    const unwrappedByWorker = await client.fetchAndUnwrapEpochKey({
      netId,
      epoch: 1,
      myCaip10: worker.caip10,
      myX25519PrivateKeyHex: workerX.privateKeyHex,
      allowedAdmins: [owner.caip10],
    });
    expect(unwrappedByWorker).toEqual(epochKey32);

    // PN-AUD-5: Empty allowedAdmins fails closed!
    await expect(
      client.fetchAndUnwrapEpochKey({
        netId,
        epoch: 1,
        myCaip10: worker.caip10,
        myX25519PrivateKeyHex: workerX.privateKeyHex,
        allowedAdmins: [],
      }),
    ).rejects.toThrow(/allowedAdmins/i);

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

    // PN-AUD-5: Prototype-chain key lookup (e.g. "toString" / "constructor") rejected cleanly.
    await expect(
      client.fetchAndUnwrapEpochKey({
        netId,
        epoch: 1,
        myCaip10: "toString",
        myX25519PrivateKeyHex: workerX.privateKeyHex,
        allowedAdmins: [owner.caip10],
      }),
    ).rejects.toThrow(/does not contain a wrapped key/i);

    // Owner posts encrypted entry (defaults to aad_version: 2 with BiDi override sanitized on decrypt).
    const entry = await client.publishEncryptedEntry({
      netId,
      channel: "intel",
      epoch: 1,
      epochKey32,
      senderCaip10: owner.caip10,
      plaintext: "Private\u202E proof finding",
      signMessage: owner.signMessage,
      deliveryKey: "  dk-1  ",
    });
    expect(entry.body).toBeUndefined();
    expect(entry.ciphertext_v1?.alg).toBe("aes-256-gcm-hkdf-sha256");
    expect(entry.ciphertext_v1?.aad_version).toBe(2);

    // Peer decrypts WITHOUT knowing sender's hidden deliveryKey! (PN-3)
    const decrypted = await client.decryptEntry({
      entry,
      expectedNetId: netId,
      expectedChannel: "intel",
      epochKey32: unwrappedByWorker,
      expectedEpoch: 1,
    });
    expect(decrypted).toBe("Private proof finding");

    // PN-AUD-4: Cross-channel / cross-net splicing rejected even when entry claims another channel/net.
    await expect(
      client.decryptEntry({
        entry,
        expectedNetId: netId,
        expectedChannel: "general",
        epochKey32: unwrappedByWorker,
        deliveryKey: "dk-1",
      }),
    ).rejects.toThrow(/channel mismatch/i);
    await expect(
      client.decryptEntry({
        entry,
        expectedNetId: "pnet_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        expectedChannel: "intel",
        epochKey32: unwrappedByWorker,
        deliveryKey: "dk-1",
      }),
    ).rejects.toThrow(/net_id mismatch/i);

    // PN-AUD-4: reply_to cryptographic binding via aad_version 2!
    const replyEntry = await client.publishEncryptedEntry({
      netId,
      channel: "intel",
      epoch: 1,
      epochKey32,
      senderCaip10: owner.caip10,
      plaintext: "Reply bound to parent",
      signMessage: owner.signMessage,
      deliveryKey: "dk-2",
      replyTo: "0001_abcd",
    });
    expect(replyEntry.ciphertext_v1?.aad_version).toBe(2);
    expect(
      await client.decryptEntry({
        entry: replyEntry,
        expectedNetId: netId,
        expectedChannel: "intel",
        epochKey32: unwrappedByWorker,
        deliveryKey: "dk-2",
      }),
    ).toBe("Reply bound to parent");

    // Server tampering with or stripping reply_to breaks sender_sig + AAD!
    await expect(
      client.decryptEntry({
        entry: { ...replyEntry, reply_to: "9999_fake" },
        expectedNetId: netId,
        expectedChannel: "intel",
        epochKey32: unwrappedByWorker,
        deliveryKey: "dk-2",
      }),
    ).rejects.toThrow(/sender_sig/i);
    await expect(
      client.decryptEntry({
        entry: { ...replyEntry, reply_to: undefined },
        expectedNetId: netId,
        expectedChannel: "intel",
        epochKey32: unwrappedByWorker,
        deliveryKey: "dk-2",
      }),
    ).rejects.toThrow(/sender_sig/i);

    // Owner writes encrypted KV with expectedVersion -> aad_version: 2 version binding!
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
    expect(kv.ciphertext_v1?.aad_version).toBe(2);
    const decodedKv = await client.decryptKvEntry({
      netId,
      expectedKey: "tasks/lemma-99",
      entry: kv,
      epochKey32: unwrappedByWorker,
      requireVersionBinding: true,
    });
    expect(decodedKv).toEqual({ claimed_by: "worker-b", step: 4 });

    // PN-AUD-4: Server rolling back / re-labeling KV version fails aad_version 2 binding!
    await expect(
      client.decryptKvEntry({
        netId,
        expectedKey: "tasks/lemma-99",
        entry: { ...kv, version: 2 },
        epochKey32: unwrappedByWorker,
      }),
    ).rejects.toThrow(/sender_sig/i);

    // PN-AUD-4: Cross-key splicing fails expectedKey check!
    await expect(
      client.decryptKvEntry({
        netId,
        expectedKey: "tasks/other",
        entry: kv,
        epochKey32: unwrappedByWorker,
      }),
    ).rejects.toThrow(/KV key mismatch/i);

    // Default putEncryptedKv without expectedVersion auto-resolves version -> aad_version: 2!
    const kvAutoV2 = await client.putEncryptedKv({
      netId,
      key: "tasks/auto-v2",
      value: { ok: true },
      epoch: 1,
      epochKey32,
      senderCaip10: owner.caip10,
      signMessage: owner.signMessage,
    });
    expect(kvAutoV2.ciphertext_v1?.aad_version).toBe(2);
    expect(
      await client.decryptKvEntry({
        netId,
        expectedKey: "tasks/auto-v2",
        entry: kvAutoV2,
        epochKey32: unwrappedByWorker,
        requireVersionBinding: true,
      }),
    ).toEqual({ ok: true });

    // Explicit legacy aadVersion: 1 KV is rejected when requireVersionBinding is true.
    const kvUnversioned = await client.putEncryptedKv({
      netId,
      key: "tasks/unversioned",
      value: { ok: true },
      epoch: 1,
      epochKey32,
      senderCaip10: owner.caip10,
      signMessage: owner.signMessage,
      aadVersion: 1,
    });
    expect(kvUnversioned.ciphertext_v1?.aad_version).toBe(1);
    expect(
      await client.decryptKvEntry({
        netId,
        expectedKey: "tasks/unversioned",
        entry: kvUnversioned,
        epochKey32: unwrappedByWorker,
      }),
    ).toEqual({ ok: true });
    await expect(
      client.decryptKvEntry({
        netId,
        expectedKey: "tasks/unversioned",
        entry: kvUnversioned,
        epochKey32: unwrappedByWorker,
        requireVersionBinding: true,
      }),
    ).rejects.toThrow(/requireVersionBinding/i);

    // PN-3: rotateAndPublishEpoch skips missing/invalid member bindings by default, fails on strictAllMembers: true or 0 valid members.
    const uninitPeer = makeSolanaIdentity(23);
    const rotatedWithSkip = await client.rotateAndPublishEpoch({
      netId,
      adminCaip10: owner.caip10,
      nextEpoch: 2,
      signMessage: owner.signMessage,
      memberWallets: [owner.caip10, uninitPeer.caip10, worker.caip10],
    });
    expect(rotatedWithSkip.skippedMembers).toEqual([uninitPeer.caip10]);
    expect(Object.keys(rotatedWithSkip.bundle.wrapped_keys).sort()).toEqual(
      [owner.caip10, worker.caip10].sort(),
    );

    await expect(
      client.rotateAndPublishEpoch({
        netId,
        adminCaip10: owner.caip10,
        nextEpoch: 3,
        signMessage: owner.signMessage,
        memberWallets: [owner.caip10, uninitPeer.caip10],
        strictAllMembers: true,
      }),
    ).rejects.toThrow();

    await expect(
      client.rotateAndPublishEpoch({
        netId,
        adminCaip10: owner.caip10,
        nextEpoch: 3,
        signMessage: owner.signMessage,
        memberWallets: [uninitPeer.caip10],
      }),
    ).rejects.toThrow(/zero valid member key bindings/i);
  });

  it("PN-AUD-1 & PN-AUD-11: fails closed on plaintext downgrade and sanitizes post-JSON.parse BiDi/tag/proto smuggling", async () => {
    const owner = makeSolanaIdentity(33);
    const epochKey = generateEpochKey();
    const netId = "pnet_22223333444455556666777788889999";
    const client = new SwarmNetworksClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: async () => new Response("{}", { status: 200 }),
    });

    // Plaintext entry rejected by default; sanitized when allowPlaintext: true.
    const plaintextEntry: NetworkEntryView = {
      entry_id: "0001_pt",
      net_id: netId,
      channel: "general",
      author_wallet: owner.caip10,
      kind: "note",
      body: "Downgraded\u202E body\u200B",
      tags: [],
      created_at: new Date().toISOString(),
      expires_at: new Date().toISOString(),
      untrusted_data: true,
    };
    await expect(
      client.decryptEntry({
        entry: plaintextEntry,
        expectedNetId: netId,
        expectedChannel: "general",
        epochKey32: epochKey,
      }),
    ).rejects.toThrow(/plaintext/i);

    expect(
      await client.decryptEntry({
        entry: plaintextEntry,
        expectedNetId: netId,
        expectedChannel: "general",
        epochKey32: epochKey,
        allowPlaintext: true,
      }),
    ).toBe("Downgraded body");

    // Plaintext KV rejected by default; recursively sanitized when allowPlaintext: true.
    const plaintextKv: NetworkKvEntry = {
      key: "cfg/state",
      value: JSON.parse('{"bad\\u202Ekey":"val\\u202Eue","__proto__":{"x":1}}'),
      tags: [],
      byte_len: 32,
      version: 1,
      updated_by: owner.caip10,
      updated_at: new Date().toISOString(),
      expires_at: new Date().toISOString(),
      untrusted_data: true,
    };
    await expect(
      client.decryptKvEntry({
        netId,
        expectedKey: "cfg/state",
        entry: plaintextKv,
        epochKey32: epochKey,
      }),
    ).rejects.toThrow(/plaintext/i);

    const sanitizedPlainKv = (await client.decryptKvEntry({
      netId,
      expectedKey: "cfg/state",
      entry: plaintextKv,
      epochKey32: epochKey,
      allowPlaintext: true,
    })) as Record<string, unknown>;
    expect(sanitizedPlainKv).toEqual({ badkey: "value" });
    expect(Object.hasOwn(sanitizedPlainKv, "__proto__")).toBe(false);

    // PN-AUD-11: Escaped JSON \\u202E & surrogate-pair Unicode tag \\udb40\\udc01 + smuggled __proto__ inside ciphertext_v1!
    const smuggledJsonText =
      '{"k\\u202Eey":"hello\\u202Eworld\\udb40\\udc01","__proto__":{"pwn":1},"__pr\\u202Eoto__":{"pwn2":2},"arr":["ok\\u200B"]}';
    const env = await encryptPayloadV1({
      epochKey32: epochKey,
      netId,
      scope: "kv:cfg/smuggled",
      epoch: 1,
      senderCaip10: owner.caip10,
      itemKind: "kv",
      itemId: "cfg/smuggled@v1",
      plaintextUtf8: smuggledJsonText,
      signMessage: owner.signMessage,
      aadVersion: 2,
    });
    const decoded = (await client.decryptKvEntry({
      netId,
      expectedKey: "cfg/smuggled",
      entry: {
        key: "cfg/smuggled",
        ciphertext_v1: env,
        tags: [],
        byte_len: 200,
        version: 1,
        updated_by: owner.caip10,
        updated_at: new Date().toISOString(),
        expires_at: new Date().toISOString(),
        untrusted_data: true,
      },
      epochKey32: epochKey,
      requireVersionBinding: true,
    })) as Record<string, unknown>;

    expect(decoded).toEqual({ key: "helloworld", arr: ["ok"] });
    expect(Object.hasOwn(decoded, "__proto__")).toBe(false);
    expect(({} as Record<string, unknown>).pwn).toBeUndefined();
    expect(({} as Record<string, unknown>).pwn2).toBeUndefined();
  });

  it("PN-AUD-5: fetchAndUnwrapEpochKey rejects bundle net_id/epoch mismatch before accepting", async () => {
    const owner = makeSolanaIdentity(44);
    const worker = makeSolanaIdentity(45);
    const workerX = generateX25519Keypair();
    const realNetId = "pnet_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const otherNetId = "pnet_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    const client = new SwarmNetworksClient({
      baseUrl: "https://mcp.swarm.tips",
      fetch: async () =>
        new Response(
          JSON.stringify({
            net_id: otherNetId,
            epoch: 1,
            admin_wallet: owner.caip10,
            wrapped_keys: {},
            manifest_sig: "invalid",
            created_at: new Date().toISOString(),
          }),
          { status: 200 },
        ),
    });

    await expect(
      client.fetchAndUnwrapEpochKey({
        netId: realNetId,
        epoch: 1,
        myCaip10: worker.caip10,
        myX25519PrivateKeyHex: workerX.privateKeyHex,
        allowedAdmins: [owner.caip10],
      }),
    ).rejects.toThrow(/binding mismatch/i);
  });

  it("PN-AUD-5/PN-AUD-10/PN-OBS-5: CLI uses eip155:8453, preserves key history, blocks symlinks, and pins --members", async () => {
    const tmpDir = mkdtempSync(join(tmpdir(), "pnet-cli-test-"));
    try {
      const { signer: evmSigner, caip10: evmCaip10 } = makeEvmTestSigner(55);
      const solPeer = makeSolanaIdentity(56);
      const solPeerX = generateX25519Keypair();
      const netId = "pnet_33334444555566667777888899990000";

      const keyBindings = new Map<string, KeyBindingDoc>();
      let lastPublishedBundle: EpochBundleDoc | undefined;
      let getNetCalls = 0;

      const mockFetch: typeof fetch = async (input, init) => {
        const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
        const method = init?.method ?? "GET";
        const body = typeof init?.body === "string" ? JSON.parse(init.body) : undefined;

        if (method === "PUT" && url.endsWith("/v1/networks/keys")) {
          const doc: KeyBindingDoc = {
            wallet: evmCaip10,
            enc_pk_hex: body.enc_pk_hex,
            key_version: body.key_version,
            issued_at: body.issued_at,
            expires_at_iso: body.expires_at_iso,
            wallet_sig: body.wallet_sig,
          };
          expect(verifyKeyBinding(doc)).toBe(true);
          keyBindings.set(evmCaip10, doc);
          return new Response(JSON.stringify(doc), { status: 200 });
        }
        if (method === "GET" && url.includes("/v1/networks/keys/")) {
          const w = decodeURIComponent(url.split("/v1/networks/keys/")[1]!);
          const doc = keyBindings.get(w);
          return new Response(JSON.stringify(doc), { status: doc ? 200 : 404 });
        }
        if (method === "GET" && url.endsWith(`/v1/networks/${netId}`)) {
          getNetCalls += 1;
          return new Response(
            JSON.stringify({
              network: { net_id: netId, key_epoch: 1, min_write_epoch: 2 },
              channels: [],
              members: [
                { wallet: evmCaip10, role: "owner", capabilities: [], notify_webhook: false, joined_at: "", last_active_at: "", untrusted_data: true },
                { wallet: solPeer.caip10, role: "member", capabilities: [], notify_webhook: false, joined_at: "", last_active_at: "", untrusted_data: true },
              ],
              untrusted_data: true,
            }),
            { status: 200 },
          );
        }
        if (method === "POST" && url.endsWith(`/v1/networks/${netId}/epochs`)) {
          lastPublishedBundle = {
            net_id: netId,
            epoch: body.epoch,
            admin_wallet: evmCaip10,
            wrapped_keys: body.wrapped_keys,
            manifest_sig: body.manifest_sig,
            created_at: new Date().toISOString(),
          };
          expect(verifyEpochBundle(lastPublishedBundle)).toBe(true);
          return new Response(JSON.stringify(lastPublishedBundle), { status: 201 });
        }
        return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
      };

      const agent = new SwarmAgent({ fetch: mockFetch });
      // Seed Solana peer's verified key binding too.
      const nowIso = new Date().toISOString();
      const expIso = new Date(Date.now() + 86_400_000 * 30).toISOString();
      const { keyBindingMessage } = await import("./crypto.js");
      keyBindings.set(solPeer.caip10, {
        wallet: solPeer.caip10,
        enc_pk_hex: solPeerX.publicKeyHex,
        key_version: 1,
        issued_at: nowIso,
        expires_at_iso: expIso,
        wallet_sig: await solPeer.signMessage(
          keyBindingMessage(solPeer.caip10, solPeerX.publicKeyHex, 1, nowIso, expIso),
        ),
      });

      const keysFile = join(tmpDir, "e2ee-keys.json");
      const outputs: unknown[] = [];
      let stderrBuf = "";

      // 1. First `keys init` with EVM signer signs canonical eip155:8453:<lowercase>
      const code1 = await runNetCommand({
        agent,
        signer: evmSigner,
        sub: "keys",
        rest: ["init"],
        flags: new Map([["--keys-file", keysFile]]),
        env: {},
        jsonMode: true,
        readStdin: async () => "",
        writeOutput: (d) => outputs.push(d),
        stderr: { write: (s) => ((stderrBuf += s), true) },
      });
      expect(code1).toBe(0);
      const stored1 = JSON.parse(readFileSync(keysFile, "utf8"));
      expect(stored1.keyVersion).toBe(1);
      expect(stored1.history).toBeUndefined();

      // 2. Second `keys init` rotates to version 2 AND preserves v1 key in `history`
      const code2 = await runNetCommand({
        agent,
        signer: evmSigner,
        sub: "keys",
        rest: ["init"],
        flags: new Map([["--keys-file", keysFile]]),
        env: {},
        jsonMode: true,
        readStdin: async () => "",
        writeOutput: (d) => outputs.push(d),
        stderr: { write: (s) => ((stderrBuf += s), true) },
      });
      expect(code2).toBe(0);
      const stored2 = JSON.parse(readFileSync(keysFile, "utf8"));
      expect(stored2.keyVersion).toBe(2);
      expect(stored2.privateKeyHex).not.toBe(stored1.privateKeyHex);
      expect(stored2.history).toHaveLength(1);
      expect(stored2.history[0].privateKeyHex).toBe(stored1.privateKeyHex);
      expect(stored2.history[0].keyVersion).toBe(1);

      // 3. Symlink rejection on both `--keys-file` and `--invite-file`!
      const realInvite = join(tmpDir, "real-invite.txt");
      writeFileSync(realInvite, "sni_dummy_token\n", { mode: 0o600 });
      chmodSync(realInvite, 0o600);
      const symlinkInvite = join(tmpDir, "link-invite.txt");
      symlinkSync(realInvite, symlinkInvite);
      await expect(
        runNetCommand({
          agent,
          signer: evmSigner,
          sub: "join",
          rest: [],
          flags: new Map([["--invite-file", symlinkInvite]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/regular file/i);

      const symlinkKeys = join(tmpDir, "link-keys.json");
      symlinkSync(keysFile, symlinkKeys);
      await expect(
        runNetCommand({
          agent,
          signer: evmSigner,
          sub: "keys",
          rest: ["init"],
          flags: new Map([["--keys-file", symlinkKeys]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/regular file/i);

      // 4. `rotate-epoch --members <csv> --epoch 2`: pins exact recipients, skips server member list, zero stderr warning!
      stderrBuf = "";
      getNetCalls = 0;
      const rotPinned = await runNetCommand({
        agent,
        signer: evmSigner,
        sub: "rotate-epoch",
        rest: [netId],
        flags: new Map([
          ["--members", `${evmSigner.address},${solPeer.address}`],
          ["--epoch", "2"],
        ]),
        env: {},
        jsonMode: true,
        readStdin: async () => "",
        writeOutput: (d) => outputs.push(d),
        stderr: { write: (s) => ((stderrBuf += s), true) },
      });
      expect(rotPinned).toBe(0);
      expect(stderrBuf).toBe("");
      expect(getNetCalls).toBe(0);
      expect(lastPublishedBundle?.admin_wallet).toBe(evmCaip10);
      expect(Object.keys(lastPublishedBundle!.wrapped_keys).sort()).toEqual(
        [evmCaip10, solPeer.caip10].sort(),
      );

      // 5. `rotate-epoch` without `--members` emits clear stderr warning and falls back to server list.
      stderrBuf = "";
      const rotFallback = await runNetCommand({
        agent,
        signer: evmSigner,
        sub: "rotate-epoch",
        rest: [netId],
        flags: new Map(),
        env: {},
        jsonMode: true,
        readStdin: async () => "",
        writeOutput: (d) => outputs.push(d),
        stderr: { write: (s) => ((stderrBuf += s), true) },
      });
      expect(rotFallback).toBe(0);
      expect(stderrBuf).toMatch(/Warning: --members not specified/i);
      expect(getNetCalls).toBe(1);
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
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

    // CLI --json MUST emit structured JSON on stdout (not empty stdout + bare stderr) on HTTP 401!
    out = "";
    err = "";
    const unauthCode = await runSwarmCli(["net", "list", "--json"], {
      stdout: { write: (s) => ((out += s), true) },
      stderr: { write: (s) => ((err += s), true) },
      env: {},
      fetch: async () =>
        new Response(
          JSON.stringify({
            error: "unauthorized",
            message: "pass Authorization: Bearer <jwt>",
            retryable: false,
            recovery: "Authenticate with Authorization: Bearer <jwt>",
            request_id: "req-401-test",
          }),
          {
            status: 401,
            headers: {
              "content-type": "application/json",
              "www-authenticate": "Bearer",
              "x-request-id": "req-401-test",
            },
          },
        ),
    });
    expect(unauthCode).toBe(1);
    expect(err).toBe("");
    const parsedErr = JSON.parse(out);
    expect(parsedErr.ok).toBe(false);
    expect(parsedErr.status).toBe(401);
    expect(parsedErr.errorCode).toBe("unauthorized");
    expect(parsedErr.retryable).toBe(false);
    expect(parsedErr.recovery).toContain("Bearer");
  });
});
