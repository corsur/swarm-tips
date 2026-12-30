import {
  chmodSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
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
import { loadLocalX25519Keys, runNetCommand } from "../cli/networks.js";
import type { SwarmSigner } from "../signer/types.js";
import {
  MAX_E2EE_EPOCH,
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

    // Explicit legacy aadVersion: 1 KV is rejected by default (ISA-SDK-6 fail-closed requireVersionBinding: true),
    // and only accepted with explicit opt-in (`requireVersionBinding: false` or `allowLegacyAadV1: true`).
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
    await expect(
      client.decryptKvEntry({
        netId,
        expectedKey: "tasks/unversioned",
        entry: kvUnversioned,
        epochKey32: unwrappedByWorker,
      }),
    ).rejects.toThrow(/requireVersionBinding/i);
    expect(
      await client.decryptKvEntry({
        netId,
        expectedKey: "tasks/unversioned",
        entry: kvUnversioned,
        epochKey32: unwrappedByWorker,
        requireVersionBinding: false,
      }),
    ).toEqual({ ok: true });
    expect(
      await client.decryptKvEntry({
        netId,
        expectedKey: "tasks/unversioned",
        entry: kvUnversioned,
        epochKey32: unwrappedByWorker,
        allowLegacyAadV1: true,
      }),
    ).toEqual({ ok: true });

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
      ).rejects.toThrow(/regular file|symbolic link/i);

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
      ).rejects.toThrow(/regular file|symbolic link/i);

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

  it("wires e2ee_v1 post->read, key-history unwrap, per-entry decrypt_error, kv set->get, --raw, and fail-closed missing keys in swarm net CLI", async () => {
    const { fromEvmPrivateKey } = await import("../signer/evm.js");
    const { canonicalNetworkCaip10 } = await import("./crypto.js");
    const tmpDir = mkdtempSync(join(tmpdir(), "swarm-net-e2ee-cli-"));
    try {
      const evmSigner = fromEvmPrivateKey(
        "0x2222222222222222222222222222222222222222222222222222222222222222",
      );
      const evmCaip10 = canonicalNetworkCaip10(evmSigner.address);
      const netId = "pnet_e2ee_cli_roundtrip";
      const keyBindings = new Map<string, Record<string, unknown>>();
      const epochs = new Map<number, EpochBundleDoc>();
      const storedEntries: Array<Record<string, unknown>> = [];
      const storedKv = new Map<string, Record<string, unknown>>();
      let currentEpoch = 0;
      let nextEntrySeq = 1;

      const mockFetch: typeof fetch = async (input, init) => {
        const url = new URL(typeof input === "string" ? input : input.toString());
        const method = (init?.method ?? "GET").toUpperCase();
        const body = init?.body ? JSON.parse(String(init.body)) : undefined;

        if (method === "PUT" && url.pathname === "/v1/networks/keys") {
          const doc = { wallet: evmCaip10, ...body, updated_at: new Date().toISOString() };
          keyBindings.set(evmCaip10, doc);
          return new Response(JSON.stringify(doc), { status: 200 });
        }
        if (method === "GET" && url.pathname.startsWith("/v1/networks/keys/")) {
          const w = decodeURIComponent(url.pathname.slice("/v1/networks/keys/".length));
          const doc = keyBindings.get(w);
          return doc
            ? new Response(JSON.stringify(doc), { status: 200 })
            : new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
        }
        if (method === "GET" && url.pathname === `/v1/networks/${netId}`) {
          return new Response(
            JSON.stringify({
              network: {
                net_id: netId,
                name: "E2EE CLI Net",
                description: "",
                owner_wallet: evmCaip10,
                my_role: "owner",
                privacy_mode: "e2ee_v1",
                min_tier: "session_verified",
                key_epoch: currentEpoch,
                min_write_epoch: Math.max(1, currentEpoch),
                rotation_required: false,
                member_count: 1,
                max_members: 16,
                channel_count: 1,
                max_channels: 16,
                kv_count: storedKv.size,
                max_kv_entries: 100,
                plan: "free",
                created_at: new Date().toISOString(),
                updated_at: new Date().toISOString(),
              },
              channels: [
                {
                  slug: "general",
                  description: "",
                  min_write_role: "member",
                  entry_count: storedEntries.length,
                  created_at: new Date().toISOString(),
                  updated_at: new Date().toISOString(),
                },
              ],
              members: [
                {
                  wallet: evmCaip10,
                  role: "owner",
                  capabilities: [],
                  notify_webhook: false,
                  joined_at: new Date().toISOString(),
                  last_active_at: new Date().toISOString(),
                  untrusted_data: true,
                },
              ],
              untrusted_data: true,
            }),
            { status: 200 },
          );
        }
        if (method === "POST" && url.pathname === `/v1/networks/${netId}/epochs`) {
          const bundle: EpochBundleDoc = {
            net_id: netId,
            epoch: body.epoch,
            admin_wallet: evmCaip10,
            wrapped_keys: body.wrapped_keys,
            manifest_sig: body.manifest_sig,
            created_at: new Date().toISOString(),
          };
          epochs.set(body.epoch, bundle);
          currentEpoch = Math.max(currentEpoch, body.epoch);
          return new Response(JSON.stringify(bundle), { status: 200 });
        }
        const epMatch = url.pathname.match(new RegExp(`^/v1/networks/${netId}/epochs/(\\d+)$`));
        if (method === "GET" && epMatch) {
          const ep = Number(epMatch[1]);
          const bundle = epochs.get(ep);
          return bundle
            ? new Response(JSON.stringify(bundle), { status: 200 })
            : new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
        }
        if (method === "POST" && url.pathname === `/v1/networks/${netId}/channels/general/entries`) {
          // Server must never receive plaintext body on e2ee_v1!
          expect(body.body).toBeUndefined();
          expect(body.ciphertext_v1).toBeDefined();
          const view = {
            entry_id: `ent_${String(nextEntrySeq++).padStart(4, "0")}`,
            net_id: netId,
            channel: "general",
            author_wallet: evmCaip10,
            kind: "ciphertext",
            ciphertext_v1: body.ciphertext_v1,
            tags: [],
            reply_to: body.reply_to,
            created_at: new Date().toISOString(),
            expires_at: new Date(Date.now() + 86_400_000).toISOString(),
            untrusted_data: true,
          };
          storedEntries.push(view);
          return new Response(JSON.stringify(view), { status: 200 });
        }
        if (method === "GET" && url.pathname === `/v1/networks/${netId}/channels/general/entries`) {
          return new Response(
            JSON.stringify({
              net_id: netId,
              channel: "general",
              entries: storedEntries,
              count: storedEntries.length,
              fast_path: true,
              untrusted_data: true,
            }),
            { status: 200 },
          );
        }
        if (method === "PUT" && url.pathname === `/v1/networks/${netId}/kv`) {
          expect(body.value).toBeUndefined();
          expect(body.ciphertext_v1).toBeDefined();
          const prev = storedKv.get(body.key);
          const version = prev ? Number(prev.version) + 1 : 1;
          const entry = {
            key: body.key,
            ciphertext_v1: body.ciphertext_v1,
            tags: [],
            byte_len: JSON.stringify(body.ciphertext_v1).length,
            version,
            updated_by: evmCaip10,
            updated_at: new Date().toISOString(),
            expires_at: new Date(Date.now() + 86_400_000).toISOString(),
            untrusted_data: true,
          };
          storedKv.set(body.key, entry);
          return new Response(JSON.stringify(entry), { status: 200 });
        }
        if (method === "POST" && url.pathname === `/v1/networks/${netId}/kv/batch-get`) {
          const entries = (body.keys as string[])
            .map((k) => storedKv.get(k))
            .filter(Boolean);
          return new Response(
            JSON.stringify({
              net_id: netId,
              entries,
              missing: [],
              untrusted_data: true,
            }),
            { status: 200 },
          );
        }
        return new Response(JSON.stringify({ error: `unexpected ${method} ${url.pathname}` }), {
          status: 500,
        });
      };

      const agent = new SwarmAgent({ token: "jwt-test", fetch: mockFetch });
      const missingKeysFile = join(tmpDir, "missing-keys.json");
      const keysFile = join(tmpDir, "e2ee-keys.json");

      // 1. Fail-closed when local X25519 keys file is missing (helpful recovery mentioning `swarm net keys init`)
      await expect(
        runNetCommand({
          agent,
          signer: evmSigner,
          sub: "post",
          rest: [netId, "general", "top secret"],
          flags: new Map([["--keys-file", missingKeysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/swarm net keys init/i);

      // 2. Initialize keys (v1) + rotate epoch 1
      expect(
        await runNetCommand({
          agent,
          signer: evmSigner,
          sub: "keys",
          rest: ["init"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).toBe(0);
      expect(
        await runNetCommand({
          agent,
          signer: evmSigner,
          sub: "rotate-epoch",
          rest: [netId],
          flags: new Map([
            ["--members", evmSigner.address],
            ["--epoch", "1"],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).toBe(0);

      // 3. `swarm net post` encrypts client-side & `swarm net read` decrypts automatically
      let postOut: Record<string, unknown> | undefined;
      expect(
        await runNetCommand({
          agent,
          signer: evmSigner,
          sub: "post",
          rest: [netId, "general", "classified alpha finding"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            postOut = d as Record<string, unknown>;
          },
          stderr: { write: () => true },
        }),
      ).toBe(0);
      expect(postOut?.ciphertext_v1).toBeDefined();

      // Rotate local keys to v2 (moving v1 into `history`) and verify `read` STILL decrypts epoch 1!
      expect(
        await runNetCommand({
          agent,
          signer: evmSigner,
          sub: "keys",
          rest: ["init"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).toBe(0);

      // Mix in a tampered plaintext downgrade entry to verify per-entry `decrypt_error` without crashing the read
      storedEntries.push({
        entry_id: "ent_9999",
        net_id: netId,
        channel: "general",
        author_wallet: evmCaip10,
        kind: "note",
        body: "downgraded plaintext",
        tags: [],
        created_at: new Date().toISOString(),
        expires_at: new Date(Date.now() + 86_400_000).toISOString(),
        untrusted_data: true,
      });

      let readOut: { entries: Array<Record<string, unknown>> } | undefined;
      expect(
        await runNetCommand({
          agent,
          signer: evmSigner,
          sub: "read",
          rest: [netId, "general"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            readOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: () => true },
        }),
      ).toBe(0);
      expect(readOut?.entries).toHaveLength(2);
      expect(readOut?.entries[0]?.decrypted_body).toBe("classified alpha finding");
      expect(readOut?.entries[0]?.decrypted).toBe("classified alpha finding");
      expect(readOut?.entries[0]?.decrypt_error).toBeUndefined();
      expect(readOut?.entries[1]?.decrypted_body).toBeUndefined();
      expect("body" in (readOut?.entries[1] ?? {})).toBe(false);
      expect(String(readOut?.entries[1]?.decrypt_error)).toMatch(/ciphertext_v1 is missing/i);

      // `--raw` skips decryption cleanly (even without keys file)
      let rawReadOut: { entries: Array<Record<string, unknown>> } | undefined;
      expect(
        await runNetCommand({
          agent,
          signer: evmSigner,
          sub: "read",
          rest: [netId, "general"],
          flags: new Map<string, string | boolean>([
            ["--raw", true],
            ["--keys-file", missingKeysFile],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            rawReadOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: () => true },
        }),
      ).toBe(0);
      expect(rawReadOut?.entries[0]?.decrypted_body).toBeUndefined();
      expect(rawReadOut?.entries[0]?.ciphertext_v1).toBeDefined();

      // 4. `swarm net kv set` -> `swarm net kv get` round-trip under e2ee_v1
      expect(
        await runNetCommand({
          agent,
          signer: evmSigner,
          sub: "kv",
          rest: [netId, "set", "plan/step1", '{"owner":"alpha","budget":42}'],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).toBe(0);

      let kvGetOut: { entries: Array<Record<string, unknown>> } | undefined;
      expect(
        await runNetCommand({
          agent,
          signer: evmSigner,
          sub: "kv",
          rest: [netId, "get", "plan/step1"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            kvGetOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: () => true },
        }),
      ).toBe(0);
      expect(kvGetOut?.entries).toHaveLength(1);
      expect(kvGetOut?.entries[0]?.decrypted_value).toEqual({ owner: "alpha", budget: 42 });
      expect(kvGetOut?.entries[0]?.decrypted).toEqual({ owner: "alpha", budget: 42 });

      // `kv get --raw` returns raw ciphertext without decrypting
      let kvRawOut: { entries: Array<Record<string, unknown>> } | undefined;
      expect(
        await runNetCommand({
          agent,
          signer: evmSigner,
          sub: "kv",
          rest: [netId, "get", "plan/step1"],
          flags: new Map<string, string | boolean>([
            ["--raw", true],
            ["--keys-file", missingKeysFile],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            kvRawOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: () => true },
        }),
      ).toBe(0);
      expect(kvRawOut?.entries[0]?.decrypted_value).toBeUndefined();
      expect(kvRawOut?.entries[0]?.ciphertext_v1).toBeDefined();
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it("NET-01..NET-03, NET-05..NET-07: hardens CLI E2EE pinning, min-epoch, rotation_required, keyfile atomic I/O, minKeyVersions & KV version validation", async () => {
    const tmpDir = mkdtempSync(join(tmpdir(), "swarm-net-audit-hardening-"));
    try {
      const admin = makeEvmTestSigner(121);
      const rogueAdmin = makeEvmTestSigner(122);
      const netId = "pnet_audit_hardening_01";
      const keysFile = join(tmpDir, "keys.json");

      const keyBindings = new Map<string, KeyBindingDoc>();
      const epochs = new Map<number, EpochBundleDoc>();
      let keyEpoch = 0;
      let minWriteEpoch = 1;
      let rotationRequired = false;
      let privacyMode: "e2ee_v1" | "server_acl" = "e2ee_v1";
      let serverMembers = [
        { wallet: admin.caip10, role: "owner" as const, capabilities: [], joined_at: new Date().toISOString() },
        { wallet: rogueAdmin.caip10, role: "admin" as const, capabilities: [], joined_at: new Date().toISOString() },
      ];
      let getEpochCalls = 0;
      let failKeyBindingPublish = false;
      let mockEntries: NetworkEntryView[] = [];
      let mockKvEntries: NetworkKvEntry[] = [];

      const mockFetch: typeof fetch = async (input, init) => {
        const url = new URL(typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url);
        const method = (init?.method ?? "GET").toUpperCase();
        const body = init?.body ? JSON.parse(String(init.body)) : undefined;

        if (url.pathname === "/v1/networks/keys" && method === "PUT") {
          if (failKeyBindingPublish) {
            return new Response(JSON.stringify({ error: "server_down" }), {
              status: 503,
              headers: { "content-type": "application/json" },
            });
          }
          const doc: KeyBindingDoc = {
            wallet: admin.caip10,
            enc_pk_hex: body.enc_pk_hex,
            key_version: body.key_version,
            issued_at: body.issued_at,
            expires_at_iso: body.expires_at_iso,
            wallet_sig: body.wallet_sig,
          };
          keyBindings.set(admin.caip10, doc);
          return new Response(JSON.stringify(doc), {
            status: 200,
            headers: { "content-type": "application/json" },
          });
        }
        const keyGetMatch = url.pathname.match(/^\/v1\/networks\/keys\/(.+)$/);
        if (keyGetMatch && method === "GET") {
          const w = decodeURIComponent(keyGetMatch[1]!);
          const doc = keyBindings.get(w);
          if (!doc) return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
          return new Response(JSON.stringify(doc), {
            status: 200,
            headers: { "content-type": "application/json" },
          });
        }
        if (url.pathname === `/v1/networks/${netId}` && method === "GET") {
          return new Response(
            JSON.stringify({
              network: {
                net_id: netId,
                name: "Hardened E2EE Net",
                owner_wallet: admin.caip10,
                privacy_mode: privacyMode,
                min_tier: "session_verified",
                key_epoch: keyEpoch,
                min_write_epoch: minWriteEpoch,
                rotation_required: rotationRequired,
                max_members: 16,
                max_channels: 10,
                max_kv_entries: 100,
                member_count: serverMembers.length,
                channel_count: 1,
                kv_count: mockKvEntries.length,
                closed: false,
                created_at: new Date().toISOString(),
                updated_at: new Date().toISOString(),
                my_role: "owner",
              },
              channels: [{ slug: "general", description: "general", min_write_role: "member", entry_count: mockEntries.length }],
              members: serverMembers,
              untrusted_data: true,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.pathname === `/v1/networks/${netId}/epochs` && method === "POST") {
          const bundle: EpochBundleDoc = {
            net_id: netId,
            epoch: body.epoch,
            admin_wallet: admin.caip10,
            wrapped_keys: body.wrapped_keys,
            manifest_sig: body.manifest_sig,
            created_at: new Date().toISOString(),
          };
          epochs.set(bundle.epoch, bundle);
          keyEpoch = bundle.epoch;
          rotationRequired = false;
          return new Response(JSON.stringify(bundle), {
            status: 201,
            headers: { "content-type": "application/json" },
          });
        }
        const epochGetMatch = url.pathname.match(new RegExp(`^/v1/networks/${netId}/epochs/(\\d+)$`));
        if (epochGetMatch && method === "GET") {
          getEpochCalls += 1;
          const ep = Number(epochGetMatch[1]!);
          const bundle = epochs.get(ep);
          if (!bundle) return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
          return new Response(JSON.stringify(bundle), {
            status: 200,
            headers: { "content-type": "application/json" },
          });
        }
        if (url.pathname === `/v1/networks/${netId}/channels/general/entries` && method === "GET") {
          return new Response(
            JSON.stringify({
              net_id: netId,
              channel: "general",
              entries: mockEntries,
              count: mockEntries.length,
              fast_path: false,
              untrusted_data: true,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.pathname === `/v1/networks/${netId}/kv/batch-get` && method === "POST") {
          return new Response(
            JSON.stringify({
              net_id: netId,
              entries: mockKvEntries,
              count: mockKvEntries.length,
              untrusted_data: true,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
      };

      const adminSignMsg = (msg: string): Promise<string> =>
        admin.signer.chain === "evm"
          ? admin.signer.signMessage(msg)
          : Promise.reject(new Error("expected evm signer"));
      const agent = new SwarmAgent({
        signer: admin.signer,
        token: "jwt-audit-hardening",
        mcpUrl: "https://mcp.swarm.tips",
        fetch: mockFetch,
      });

      // 1. NET-05: Persist-before-publish — even when server rejects publish with 503,
      //    the new 0o600 keypair is already atomically persisted locally (zero key loss!).
      failKeyBindingPublish = true;
      await expect(
        runNetCommand({
          agent,
          signer: admin.signer,
          sub: "keys",
          rest: ["init"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/server_down/i);
      const persistedAfterFail = JSON.parse(readFileSync(keysFile, "utf8")) as {
        privateKeyHex: string;
        publicKeyHex: string;
        keyVersion: number;
      };
      expect(persistedAfterFail.keyVersion).toBe(1);
      if (process.platform !== "win32") {
        expect(statSync(keysFile).mode & 0o777).toBe(0o600);
      }

      // 2. NET-05: Malformed existing keyfile refuses overwrite without --force, succeeds with --force!
      const malformedFile = join(tmpDir, "malformed.json");
      writeFileSync(malformedFile, "{bad json", { mode: 0o600 });
      failKeyBindingPublish = false;
      await expect(
        runNetCommand({
          agent,
          signer: admin.signer,
          sub: "keys",
          rest: ["init"],
          flags: new Map([["--keys-file", malformedFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/--force/i);

      expect(
        await runNetCommand({
          agent,
          signer: admin.signer,
          sub: "keys",
          rest: ["init"],
          flags: new Map<string, string | boolean>([
            ["--keys-file", malformedFile],
            ["--force", true],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).toBe(0);

      // 3. NET-05: loadLocalX25519Keys rejects mismatched privateKeyHex/publicKeyHex & symlinks!
      const mismatchedFile = join(tmpDir, "mismatch.json");
      const kpA = generateX25519Keypair();
      const kpB = generateX25519Keypair();
      writeFileSync(
        mismatchedFile,
        JSON.stringify({
          privateKeyHex: kpA.privateKeyHex,
          publicKeyHex: kpB.publicKeyHex,
          keyVersion: 1,
          createdAt: new Date().toISOString(),
        }),
        { mode: 0o600 },
      );
      expect(() =>
        loadLocalX25519Keys(new Map([["--keys-file", mismatchedFile]]), {}),
      ).toThrow(/Malformed local X25519 keys file/i);

      const symlinkKeys = join(tmpDir, "sym-keys.json");
      symlinkSync(malformedFile, symlinkKeys);
      expect(() =>
        loadLocalX25519Keys(new Map([["--keys-file", symlinkKeys]]), {}),
      ).toThrow(/symbolic link/i);

      // Initialize clean keysFile (now keyVersion=2 preserving history from #1!)
      expect(
        await runNetCommand({
          agent,
          signer: admin.signer,
          sub: "keys",
          rest: ["init"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).toBe(0);
      const loadedKeys = loadLocalX25519Keys(new Map([["--keys-file", keysFile]]), {});
      expect(loadedKeys.current.keyVersion).toBe(2);
      expect(loadedKeys.history).toHaveLength(1);

      // 4. NET-06: rotateAndPublishEpoch enforces `minKeyVersions` per member!
      await expect(
        agent.networks.client.rotateAndPublishEpoch({
          netId,
          adminCaip10: admin.caip10,
          nextEpoch: 1,
          memberWallets: [admin.caip10],
          strictAllMembers: true,
          minKeyVersions: { [admin.caip10]: 3 },
          signMessage: adminSignMsg,
        }),
      ).rejects.toThrow(/verification failed/i);

      // Valid minKeyVersions == 2 succeeds and publishes epoch 1!
      const { epochKey32: ep1Key } = await agent.networks.client.rotateAndPublishEpoch({
        netId,
        adminCaip10: admin.caip10,
        nextEpoch: 1,
        memberWallets: [admin.caip10],
        strictAllMembers: true,
        minKeyVersions: { [admin.caip10]: 2 },
        signMessage: adminSignMsg,
      });

      // 5. NET-06: putEncryptedKv rejects malicious server `version` (-5, NaN->null, string, float) from batchGetKv!
      for (const badVersion of [
        -5,
        Number.NaN,
        null as unknown as number,
        "1" as unknown as number,
        1.5,
      ]) {
        mockKvEntries = [
          {
            key: "secret/k",
            version: badVersion,
            byte_len: 10,
            updated_by: admin.caip10,
            updated_at: new Date().toISOString(),
            expires_at: new Date(Date.now() + 86_400_000).toISOString(),
            tags: [],
            untrusted_data: true,
          },
        ];
        await expect(
          agent.networks.client.putEncryptedKv({
            netId,
            key: "secret/k",
            value: { ok: true },
            epoch: 1,
            epochKey32: ep1Key,
            senderCaip10: admin.caip10,
            signMessage: adminSignMsg,
          }),
        ).rejects.toThrow(/Invalid expectedVersion/i);
      }

      // 6. NET-01..NET-03 & NET-07:
      //    (a) Write fails closed when rotation_required === true or epoch < max(minEpoch, min_write_epoch)
      rotationRequired = true;
      await expect(
        runNetCommand({
          agent,
          signer: admin.signer,
          sub: "post",
          rest: [netId, "general", "blocked while rotating"],
          flags: new Map([
            ["--keys-file", keysFile],
            ["--allowed-admins", admin.caip10],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/rotation_required=true/i);
      rotationRequired = false;

      minWriteEpoch = 3;
      await expect(
        runNetCommand({
          agent,
          signer: admin.signer,
          sub: "kv",
          rest: [netId, "set", "k1", '{"a":1}'],
          flags: new Map([
            ["--keys-file", keysFile],
            ["--allowed-admins", admin.caip10],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/required epoch >= 3/i);
      minWriteEpoch = 1;

      //    (b) `--e2ee` on `read` and `kv get` refuses `server_acl` network!
      privacyMode = "server_acl";
      await expect(
        runNetCommand({
          agent,
          signer: admin.signer,
          sub: "read",
          rest: [netId, "general"],
          flags: new Map<string, string | boolean>([
            ["--e2ee", true],
            ["--keys-file", keysFile],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/not "e2ee_v1"/i);
      await expect(
        runNetCommand({
          agent,
          signer: admin.signer,
          sub: "kv",
          rest: [netId, "get", "k1"],
          flags: new Map<string, string | boolean>([
            ["--e2ee", true],
            ["--keys-file", keysFile],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/not "e2ee_v1"/i);
      privacyMode = "e2ee_v1";

      //    (c) NET-07: 10 concurrent encrypted entries in epoch 1 fetch `/epochs/1` ONLY ONCE!
      //        Also emit stderr warning when `--allowed-admins` is omitted!
      const env1 = await encryptPayloadV1({
        epochKey32: ep1Key,
        netId,
        scope: "channel:general",
        epoch: 1,
        senderCaip10: admin.caip10,
        itemKind: "entry",
        itemId: "reply:",
        plaintextUtf8: "hello net07",
        signMessage: adminSignMsg,
        aadVersion: 2,
      });
      mockEntries = Array.from({ length: 10 }, (_, i) => ({
        entry_id: `ent_${i}`,
        net_id: netId,
        channel: "general",
        author_wallet: admin.caip10,
        kind: "ciphertext" as const,
        ciphertext_v1: env1,
        tags: [],
        created_at: new Date().toISOString(),
        expires_at: new Date(Date.now() + 86_400_000).toISOString(),
        untrusted_data: true as const,
      }));
      getEpochCalls = 0;
      let warnStderr = "";
      let readDedupeOut: { entries: Array<Record<string, unknown>> } | undefined;
      expect(
        await runNetCommand({
          agent,
          signer: admin.signer,
          sub: "read",
          rest: [netId, "general"],
          flags: new Map<string, string | boolean>([
            ["--e2ee", true],
            ["--keys-file", keysFile],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            readDedupeOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: (s) => ((warnStderr += s), true) },
        }),
      ).toBe(0);
      expect(getEpochCalls).toBe(1);
      expect(warnStderr).toMatch(/--allowed-admins not specified/i);
      expect(readDedupeOut?.entries.every((e) => e.decrypted_body === "hello net07")).toBe(true);

      //    (d) `--allowed-admins` rejects epoch signed by unpinned admin even if server listed them!
      let pinnedRejectOut: { entries: Array<Record<string, unknown>> } | undefined;
      let pinnedStderr = "";
      expect(
        await runNetCommand({
          agent,
          signer: admin.signer,
          sub: "read",
          rest: [netId, "general"],
          flags: new Map<string, string | boolean>([
            ["--e2ee", true],
            ["--keys-file", keysFile],
            ["--allowed-admins", rogueAdmin.signer.address],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            pinnedRejectOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: (s) => ((pinnedStderr += s), true) },
        }),
      ).toBe(0);
      expect(pinnedStderr).toBe("");
      expect(String(pinnedRejectOut?.entries[0]?.decrypt_error)).toMatch(/unauthorized admin/i);

      //    (e) `--min-epoch 2` rejects epoch-1 entry and strips `body`!
      mockEntries = [
        {
          entry_id: "ent_old",
          net_id: netId,
          channel: "general",
          author_wallet: admin.caip10,
          kind: "ciphertext",
          body: "forged-body-must-be-stripped",
          ciphertext_v1: env1,
          tags: [],
          created_at: new Date().toISOString(),
          expires_at: new Date(Date.now() + 86_400_000).toISOString(),
          untrusted_data: true,
        },
      ];
      let minEpochReadOut: { entries: Array<Record<string, unknown>> } | undefined;
      expect(
        await runNetCommand({
          agent,
          signer: admin.signer,
          sub: "read",
          rest: [netId, "general"],
          flags: new Map<string, string | boolean>([
            ["--e2ee", true],
            ["--keys-file", keysFile],
            ["--allowed-admins", admin.caip10],
            ["--min-epoch", "2"],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            minEpochReadOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: () => true },
        }),
      ).toBe(0);
      expect(String(minEpochReadOut?.entries[0]?.decrypt_error)).toMatch(/--min-epoch 2/i);
      expect("body" in (minEpochReadOut?.entries[0] ?? {})).toBe(false);

      //    (f) `kv get` rejects unrequested server-substituted keys (stripping `value`)
      //        AND enforces `requireVersionBinding: true` by default (rejecting aad_version=1
      //        unless `--allow-legacy-aad-v1` is explicitly passed)!
      const kvEnvV1 = await encryptPayloadV1({
        epochKey32: ep1Key,
        netId,
        scope: "kv:requested/k",
        epoch: 1,
        senderCaip10: admin.caip10,
        itemKind: "kv",
        itemId: "requested/k",
        plaintextUtf8: JSON.stringify({ legacy: true }),
        signMessage: adminSignMsg,
        aadVersion: 1,
      });
      const kvEnvSub = await encryptPayloadV1({
        epochKey32: ep1Key,
        netId,
        scope: "kv:injected/other",
        epoch: 1,
        senderCaip10: admin.caip10,
        itemKind: "kv",
        itemId: "injected/other@v1",
        plaintextUtf8: JSON.stringify({ forged: true }),
        signMessage: adminSignMsg,
        aadVersion: 2,
      });
      mockKvEntries = [
        {
          key: "requested/k",
          value: { forged_plaintext: "must-be-stripped" },
          ciphertext_v1: kvEnvV1,
          version: 1,
          byte_len: 32,
          updated_by: admin.caip10,
          updated_at: new Date().toISOString(),
          expires_at: new Date(Date.now() + 86_400_000).toISOString(),
          tags: [],
          untrusted_data: true,
        },
        {
          key: "injected/other",
          value: { forged_injected: "must-be-stripped" },
          ciphertext_v1: kvEnvSub,
          version: 1,
          byte_len: 32,
          updated_by: admin.caip10,
          updated_at: new Date().toISOString(),
          expires_at: new Date(Date.now() + 86_400_000).toISOString(),
          tags: [],
          untrusted_data: true,
        },
      ];
      let kvStrictOut: { entries: Array<Record<string, unknown>> } | undefined;
      expect(
        await runNetCommand({
          agent,
          signer: admin.signer,
          sub: "kv",
          rest: [netId, "get", "requested/k"],
          flags: new Map<string, string | boolean>([
            ["--e2ee", true],
            ["--keys-file", keysFile],
            ["--allowed-admins", admin.caip10],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            kvStrictOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: () => true },
        }),
      ).toBe(0);
      expect(kvStrictOut?.entries).toHaveLength(2);
      // aad_version=1 rejected by default requireVersionBinding=true, raw value stripped!
      expect(String(kvStrictOut?.entries[0]?.decrypt_error)).toMatch(/aad_version=2|version/i);
      expect("value" in (kvStrictOut?.entries[0] ?? {})).toBe(false);
      // Unrequested key rejected before decrypting, raw value stripped!
      expect(String(kvStrictOut?.entries[1]?.decrypt_error)).toMatch(/unrequested KV key/i);
      expect("value" in (kvStrictOut?.entries[1] ?? {})).toBe(false);

      // With `--allow-legacy-aad-v1`, aad_version=1 decrypts cleanly while unrequested key still fails!
      let kvLegacyOut: { entries: Array<Record<string, unknown>> } | undefined;
      expect(
        await runNetCommand({
          agent,
          signer: admin.signer,
          sub: "kv",
          rest: [netId, "get", "requested/k"],
          flags: new Map<string, string | boolean>([
            ["--e2ee", true],
            ["--allow-legacy-aad-v1", true],
            ["--keys-file", keysFile],
            ["--allowed-admins", admin.caip10],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            kvLegacyOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: () => true },
        }),
      ).toBe(0);
      expect(kvLegacyOut?.entries[0]?.decrypted_value).toEqual({ legacy: true });
      expect(String(kvLegacyOut?.entries[1]?.decrypt_error)).toMatch(/unrequested KV key/i);
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it("DISC-6: blocks >u32::MAX epochs in SwarmNetworksClient, decryptEntryWithMetadata, decryptKvEntryWithMetadata, and CLI pinning/flags/rotate-epoch", async () => {
    const tmpDir = mkdtempSync(join(tmpdir(), "pnet-disc6-test-"));
    try {
      const admin = makeEvmTestSigner(93);
      const adminSignMsg = (msg: string): Promise<string> =>
        admin.signer.chain === "evm"
          ? admin.signer.signMessage(msg)
          : Promise.reject(new Error("expected evm signer"));
      const netId = "pnet_disc6_client_cli_u32_guard";
      const U32_OVERFLOW = MAX_E2EE_EPOCH + 1; // 4294967296
      const TRUNCATED_EPOCH_1 = 1 + 2 ** 32; // 4294967297

      let fetchCalls = 0;
      let serverKeyEpoch: unknown = MAX_E2EE_EPOCH;
      let serverMinWriteEpoch: unknown = 1;
      let mockEntries: NetworkEntryView[] = [];
      let mockKvEntries: NetworkKvEntry[] = [];
      const mockFetch: typeof fetch = async (input, init) => {
        fetchCalls += 1;
        const url = new URL(
          typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url,
        );
        const method = (init?.method ?? "GET").toUpperCase();
        if (url.pathname === `/v1/networks/${netId}` && method === "GET") {
          return new Response(
            JSON.stringify({
              network: {
                net_id: netId,
                name: "DISC6 Net",
                owner_wallet: admin.caip10,
                privacy_mode: "e2ee_v1",
                min_tier: "session_verified",
                key_epoch: serverKeyEpoch,
                min_write_epoch: serverMinWriteEpoch,
                rotation_required: false,
                max_members: 16,
                max_channels: 10,
                max_kv_entries: 100,
                member_count: 1,
                channel_count: 1,
                kv_count: mockKvEntries.length,
                created_at: new Date().toISOString(),
                updated_at: new Date().toISOString(),
                my_role: "owner",
              },
              channels: [{ slug: "general", description: "", min_write_role: "member", entry_count: mockEntries.length }],
              members: [
                {
                  wallet: admin.caip10,
                  role: "owner",
                  capabilities: [],
                  notify_webhook: false,
                  joined_at: new Date().toISOString(),
                  last_active_at: new Date().toISOString(),
                  untrusted_data: true,
                },
              ],
              untrusted_data: true,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.pathname === `/v1/networks/${netId}/channels/general/entries` && method === "GET") {
          return new Response(
            JSON.stringify({
              net_id: netId,
              channel: "general",
              entries: mockEntries,
              count: mockEntries.length,
              fast_path: false,
              untrusted_data: true,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        if (url.pathname === `/v1/networks/${netId}/kv/batch-get` && method === "POST") {
          return new Response(
            JSON.stringify({
              net_id: netId,
              entries: mockKvEntries,
              missing: [],
              untrusted_data: true,
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response(JSON.stringify({ error: "unexpected_call", path: url.pathname }), {
          status: 500,
          headers: { "content-type": "application/json" },
        });
      };

      const client = new SwarmNetworksClient({ baseUrl: "https://mcp.swarm.tips", fetch: mockFetch });
      const epochKey = generateEpochKey();

      // 1. Client methods reject 0 and MAX_E2EE_EPOCH + 1 BEFORE any HTTP request
      for (const badEpoch of [0, U32_OVERFLOW, TRUNCATED_EPOCH_1]) {
        await expect(client.getEpoch(netId, badEpoch)).rejects.toThrow(RangeError);
        await expect(
          client.publishEpoch(netId, {
            epoch: badEpoch,
            wrapped_keys: {},
            manifest_sig: "sig",
          }),
        ).rejects.toThrow(RangeError);
        await expect(
          client.rotateAndPublishEpoch({
            netId,
            adminCaip10: admin.caip10,
            nextEpoch: badEpoch,
            memberWallets: [admin.caip10],
            signMessage: adminSignMsg,
          }),
        ).rejects.toThrow(RangeError);
      }
      expect(fetchCalls).toBe(0);

      // 2. Exact exploit replay (1 + 2**32 = 4294967297 against minEpoch: 2) fails closed in
      //    BOTH decryptEntryWithMetadata and decryptKvEntryWithMetadata with raw Uint8Array key!
      const entryEnv1 = await encryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:general",
        epoch: 1,
        senderCaip10: admin.caip10,
        itemKind: "entry",
        itemId: "reply:",
        plaintextUtf8: "epoch 1 entry",
        signMessage: adminSignMsg,
        aadVersion: 2,
      });
      const replayedEntry: NetworkEntryView = {
        entry_id: "ent_replay",
        net_id: netId,
        channel: "general",
        author_wallet: admin.caip10,
        kind: "ciphertext",
        body: "untrusted-plaintext-body",
        ciphertext_v1: { ...entryEnv1, epoch: TRUNCATED_EPOCH_1 },
        tags: [],
        created_at: new Date().toISOString(),
        expires_at: new Date(Date.now() + 86_400_000).toISOString(),
        untrusted_data: true,
      };
      await expect(
        client.decryptEntryWithMetadata({
          entry: replayedEntry,
          expectedNetId: netId,
          expectedChannel: "general",
          epochKey32: epochKey,
          minEpoch: 2,
        }),
      ).rejects.toThrow(RangeError);

      const kvEnv1 = await encryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "kv:secret/k",
        epoch: 1,
        senderCaip10: admin.caip10,
        itemKind: "kv",
        itemId: "secret/k@v1",
        plaintextUtf8: JSON.stringify({ secret: "epoch-1" }),
        signMessage: adminSignMsg,
        aadVersion: 2,
      });
      const replayedKv: NetworkKvEntry = {
        key: "secret/k",
        value: { untrusted: true },
        ciphertext_v1: { ...kvEnv1, epoch: TRUNCATED_EPOCH_1 },
        version: 1,
        byte_len: 64,
        updated_by: admin.caip10,
        updated_at: new Date().toISOString(),
        expires_at: new Date(Date.now() + 86_400_000).toISOString(),
        tags: [],
        untrusted_data: true,
      };
      await expect(
        client.decryptKvEntryWithMetadata({
          netId,
          expectedKey: "secret/k",
          entry: replayedKv,
          epochKey32: epochKey,
          minEpoch: 2,
        }),
      ).rejects.toThrow(RangeError);

      // 3. CLI sanitizePinnedNetworks resets > MAX_E2EE_EPOCH minEpoch to 0 (NEVER clamps to MAX_E2EE_EPOCH!)
      const keysFile = join(tmpDir, "disc6-keys.json");
      const kp = generateX25519Keypair();
      writeFileSync(
        keysFile,
        JSON.stringify({
          privateKeyHex: kp.privateKeyHex,
          publicKeyHex: kp.publicKeyHex,
          keyVersion: 1,
          createdAt: new Date().toISOString(),
          pinnedNetworks: {
            pnet_overflow: {
              privacyMode: "e2ee_v1",
              minEpoch: U32_OVERFLOW,
              updatedAt: new Date().toISOString(),
            },
            pnet_replay: {
              privacyMode: "e2ee_v1",
              minEpoch: TRUNCATED_EPOCH_1,
              updatedAt: new Date().toISOString(),
            },
            pnet_max_valid: {
              privacyMode: "e2ee_v1",
              minEpoch: MAX_E2EE_EPOCH,
              updatedAt: new Date().toISOString(),
            },
            pnet_normal: {
              privacyMode: "e2ee_v1",
              minEpoch: 5,
              updatedAt: new Date().toISOString(),
            },
          },
        }),
        { mode: 0o600 },
      );
      const loaded = loadLocalX25519Keys(new Map([["--keys-file", keysFile]]), {});
      expect(loaded.pinnedNetworks.pnet_overflow?.minEpoch).toBe(0);
      expect(loaded.pinnedNetworks.pnet_replay?.minEpoch).toBe(0);
      expect(loaded.pinnedNetworks.pnet_max_valid?.minEpoch).toBe(MAX_E2EE_EPOCH);
      expect(loaded.pinnedNetworks.pnet_normal?.minEpoch).toBe(5);

      const agent = new SwarmAgent({
        signer: admin.signer,
        token: "jwt-disc6",
        mcpUrl: "https://mcp.swarm.tips",
        fetch: mockFetch,
      });

      // 4. CLI --min-epoch / --epoch > u32::MAX rejected on post, read, kv get, kv set, and rotate-epoch
      await expect(
        runNetCommand({
          agent,
          signer: admin.signer,
          sub: "read",
          rest: [netId, "general"],
          flags: new Map([
            ["--keys-file", keysFile],
            ["--min-epoch", String(U32_OVERFLOW)],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/--min-epoch/i);

      await expect(
        runNetCommand({
          agent,
          signer: admin.signer,
          sub: "post",
          rest: [netId, "general", "hello"],
          flags: new Map([
            ["--keys-file", keysFile],
            ["--epoch", String(U32_OVERFLOW)],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/4294967295/);

      await expect(
        runNetCommand({
          agent,
          signer: admin.signer,
          sub: "kv",
          rest: [netId, "set", "k", '{"a":1}'],
          flags: new Map([
            ["--keys-file", keysFile],
            ["--epoch", String(U32_OVERFLOW)],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/4294967295/);

      await expect(
        runNetCommand({
          agent,
          signer: admin.signer,
          sub: "rotate-epoch",
          rest: [netId],
          flags: new Map([
            ["--keys-file", keysFile],
            ["--members", admin.caip10],
            ["--epoch", String(U32_OVERFLOW)],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/--epoch/i);

      // 5. rotate-epoch overflow guard when server reports key_epoch == MAX_E2EE_EPOCH (key_epoch + 1 > MAX_E2EE_EPOCH)
      serverKeyEpoch = MAX_E2EE_EPOCH;
      await expect(
        runNetCommand({
          agent,
          signer: admin.signer,
          sub: "rotate-epoch",
          rest: [netId],
          flags: new Map([
            ["--keys-file", keysFile],
            ["--members", admin.caip10],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        }),
      ).rejects.toThrow(/MAX_E2EE_EPOCH/);

      // 6. CLI read & kv get reject forged entry/KV with ciphertext_v1.epoch = 1 + 2**32 cleanly per-entry
      //    (strip untrusted body/value and never poison pinnedNetworks[netId].minEpoch!)
      serverKeyEpoch = 2;
      mockEntries = [replayedEntry];
      mockKvEntries = [replayedKv];
      let readOut: { entries: Array<Record<string, unknown>> } | undefined;
      expect(
        await runNetCommand({
          agent,
          signer: admin.signer,
          sub: "read",
          rest: [netId, "general"],
          flags: new Map([
            ["--keys-file", keysFile],
            ["--allowed-admins", admin.caip10],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            readOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: () => true },
        }),
      ).toBe(0);
      expect(readOut?.entries[0]?.verified_e2ee).toBe(false);
      expect(String(readOut?.entries[0]?.decrypt_error)).toMatch(/4294967295/);
      expect("body" in (readOut?.entries[0] ?? {})).toBe(false);

      let kvOut: { entries: Array<Record<string, unknown>> } | undefined;
      expect(
        await runNetCommand({
          agent,
          signer: admin.signer,
          sub: "kv",
          rest: [netId, "get", "secret/k"],
          flags: new Map([
            ["--keys-file", keysFile],
            ["--allowed-admins", admin.caip10],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            kvOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: () => true },
        }),
      ).toBe(0);
      expect(kvOut?.entries[0]?.verified_e2ee).toBe(false);
      expect(String(kvOut?.entries[0]?.decrypt_error)).toMatch(/4294967295/);
      expect("value" in (kvOut?.entries[0] ?? {})).toBe(false);
      expect(
        loadLocalX25519Keys(new Map([["--keys-file", keysFile]]), {}).pinnedNetworks[netId]?.minEpoch,
      ).toBe(0);

      // 7. Audit Finding #4: hostile server min_write_epoch ("x", NaN/null-via-non-number, -1, 4294967296)
      //    MUST fail closed and NEVER poison Math.max(...) to NaN to bypass pinned.minEpoch or --min-epoch
      //    in post, kv set, read, or kv get!
      const pinnedHighKeysFile = join(tmpDir, "disc6-pinned-high.json");
      writeFileSync(
        pinnedHighKeysFile,
        JSON.stringify({
          privateKeyHex: kp.privateKeyHex,
          publicKeyHex: kp.publicKeyHex,
          keyVersion: 1,
          createdAt: new Date().toISOString(),
          pinnedNetworks: {
            [netId]: {
              privacyMode: "e2ee_v1",
              minEpoch: 5,
              allowedAdmins: [admin.caip10],
              updatedAt: new Date().toISOString(),
            },
          },
        }),
        { mode: 0o600 },
      );

      // Server tries to downgrade write epoch to 1 by sending malformed min_write_epoch to poison Math.max -> NaN!
      serverKeyEpoch = 1;
      for (const badServerMinWrite of ["x", "5", -1, 1.5, U32_OVERFLOW, TRUNCATED_EPOCH_1, true, {}]) {
        serverMinWriteEpoch = badServerMinWrite;
        for (const [sub, rest] of [
          ["post", [netId, "general", "should-fail"]],
          ["kv", [netId, "set", "secret/k", '{"x":1}']],
          ["read", [netId, "general"]],
          ["kv", [netId, "get", "secret/k"]],
        ] as const) {
          await expect(
            runNetCommand({
              agent,
              signer: admin.signer,
              sub,
              rest,
              flags: new Map([
                ["--keys-file", pinnedHighKeysFile],
                ["--min-epoch", "5"],
              ]),
              env: {},
              jsonMode: true,
              readStdin: async () => "",
              writeOutput: () => {},
              stderr: { write: () => true },
            }),
            `${sub} ${rest.join(" ")} must reject bad min_write_epoch=${JSON.stringify(badServerMinWrite)}`,
          ).rejects.toThrow(/invalid min_write_epoch/i);
        }
      }

      // Also verify direct NaN min_write_epoch (bypassing JSON stringification via in-memory object) fails closed!
      const nanAgent = new SwarmAgent({
        signer: admin.signer,
        token: "jwt-disc6-nan",
        mcpUrl: "https://mcp.swarm.tips",
        fetch: mockFetch,
      });
      const origGet = nanAgent.networks.get.bind(nanAgent.networks);
      nanAgent.networks.get = async (id: string) => {
        const d = await origGet(id);
        return {
          ...d,
          network: {
            ...d.network,
            key_epoch: 1,
            min_write_epoch: Number.NaN,
          },
        };
      };
      for (const [sub, rest] of [
        ["post", [netId, "general", "should-fail-nan"]],
        ["kv", [netId, "set", "secret/k", '{"x":1}']],
        ["read", [netId, "general"]],
        ["kv", [netId, "get", "secret/k"]],
      ] as const) {
        await expect(
          runNetCommand({
            agent: nanAgent,
            signer: admin.signer,
            sub,
            rest,
            flags: new Map([
              ["--keys-file", pinnedHighKeysFile],
              ["--min-epoch", "5"],
            ]),
            env: {},
            jsonMode: true,
            readStdin: async () => "",
            writeOutput: () => {},
            stderr: { write: () => true },
          }),
          `${sub} ${rest.join(" ")} must reject NaN min_write_epoch`,
        ).rejects.toThrow(/invalid min_write_epoch/i);
      }
      serverMinWriteEpoch = 1;
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });
});
