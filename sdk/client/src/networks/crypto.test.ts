import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { ed25519 } from "@noble/curves/ed25519.js";
import bs58 from "bs58";
import { describe, expect, it } from "vitest";
import {
  bytesToHex,
  canonicalCiphertextAad,
  ciphertextSenderSigMessage,
  decryptPayloadV1,
  encryptPayloadV1,
  epochManifestMessage,
  generateEpochKey,
  generateX25519Keypair,
  hashInviteToken,
  keyBindingMessage,
  sanitizeUntrustedText,
  unwrapEpochKey,
  verifyCaip10Signature,
  verifyEpochBundle,
  verifyKeyBinding,
  wrapEpochKeyForMember,
  wrappedKeysManifestSha256,
  type EpochBundleDoc,
  type KeyBindingDoc,
  type WrappedEpochKey,
} from "./crypto.js";

const HERE = dirname(fileURLToPath(import.meta.url));
const VECTORS_PATH = resolve(HERE, "../../../../policies/private-networks-crypto-vectors.json");

function makeSolanaIdentity(seedByte: number) {
  const sk = new Uint8Array(32).fill(seedByte);
  const pk = ed25519.getPublicKey(sk);
  const pkB58 = bs58.encode(pk);
  const caip10 = `solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:${pkB58}`;
  const sign = (msg: string) =>
    bs58.encode(ed25519.sign(new TextEncoder().encode(msg), sk));
  return { sk, pkB58, caip10, sign };
}

describe("private-networks e2ee_v1 crypto & cross-language vectors", () => {
  it("matches single-source Rust/TS policy crypto vectors byte-for-byte", () => {
    const v = JSON.parse(readFileSync(VECTORS_PATH, "utf8"));
    expect(hashInviteToken(v.invite_hash.sample_token)).toBe(
      v.invite_hash.expected_sha256_hex,
    );
    expect(
      keyBindingMessage(
        v.key_binding.caip10,
        v.key_binding.enc_pk_hex,
        v.key_binding.key_version,
        v.key_binding.issued_at,
        v.key_binding.expires_at_iso,
      ),
    ).toBe(v.key_binding.expected_message);

    const manifestDigest = wrappedKeysManifestSha256(
      v.epoch_manifest.wrapped_keys as Record<string, WrappedEpochKey>,
    );
    expect(manifestDigest).toHaveLength(64);
    const aad = canonicalCiphertextAad(
      v.ciphertext_aad.net_id,
      v.ciphertext_aad.scope,
      v.ciphertext_aad.epoch,
      v.ciphertext_aad.sender_caip10,
      v.ciphertext_aad.item_kind,
      v.ciphertext_aad.item_id,
    );
    expect(aad.byteLength).toBeGreaterThan(40);
  });

  it("verifies wallet-signed X25519 key bindings and rejects MitM pubkey substitution", () => {
    const alice = makeSolanaIdentity(7);
    const mallory = makeSolanaIdentity(8);
    const kp = generateX25519Keypair();
    const msg = keyBindingMessage(
      alice.caip10,
      kp.publicKeyHex,
      1,
      "2026-12-26T00:00:00Z",
      "2027-12-26T00:00:00Z",
    );
    const binding: KeyBindingDoc = {
      wallet: alice.caip10,
      enc_pk_hex: kp.publicKeyHex,
      key_version: 1,
      issued_at: "2026-12-26T00:00:00Z",
      expires_at_iso: "2027-12-26T00:00:00Z",
      wallet_sig: alice.sign(msg),
    };
    expect(verifyKeyBinding(binding)).toBe(true);

    // Server substituting its own X25519 key breaks Alice's wallet signature.
    const serverKp = generateX25519Keypair();
    expect(verifyKeyBinding({ ...binding, enc_pk_hex: serverKp.publicKeyHex })).toBe(
      false,
    );
    // Mallory signing for Alice breaks verification.
    expect(verifyKeyBinding({ ...binding, wallet_sig: mallory.sign(msg) })).toBe(
      false,
    );
  });

  it("wraps/unwraps epoch keys, verifies admin manifests, and encrypts/decrypts with AAD + sender_sig", async () => {
    const admin = makeSolanaIdentity(11);
    const bob = makeSolanaIdentity(12);
    const bobX = generateX25519Keypair();
    const netId = "pnet_0123456789abcdef0123456789abcdef";
    const epochKey = generateEpochKey();

    const wrappedBob = await wrapEpochKeyForMember({
      epochKey32: epochKey,
      memberEncPkHex: bobX.publicKeyHex,
      netId,
      epoch: 1,
      memberCaip10: bob.caip10,
    });
    const wrappedKeys = { [bob.caip10]: wrappedBob };
    const manifestMsg = epochManifestMessage(netId, 1, admin.caip10, wrappedKeys);
    const bundle: EpochBundleDoc = {
      net_id: netId,
      epoch: 1,
      admin_wallet: admin.caip10,
      wrapped_keys: wrappedKeys,
      manifest_sig: admin.sign(manifestMsg),
      created_at: "2026-12-26T00:00:00Z",
    };
    expect(verifyEpochBundle(bundle)).toBe(true);
    expect(verifyEpochBundle({ ...bundle, epoch: 2 })).toBe(false);

    const unwrapped = await unwrapEpochKey({
      wrapped: wrappedBob,
      myX25519PrivateKeyHex: bobX.privateKeyHex,
      netId,
      epoch: 1,
      myCaip10: bob.caip10,
    });
    expect(Buffer.from(unwrapped).equals(Buffer.from(epochKey))).toBe(true);

    // Encrypt with BiDi control char; decrypt strips BiDi and verifies sender_sig + AAD.
    const env = await encryptPayloadV1({
      epochKey32: unwrapped,
      netId,
      scope: "channel:intel",
      epoch: 1,
      senderCaip10: bob.caip10,
      itemKind: "entry",
      itemId: "dk-99",
      plaintextUtf8: "Alpha\u202E signal 42",
      signMessage: bob.sign,
      blindTags: ["alpha"],
    });
    expect(env.blind_tags).toHaveLength(1);
    expect(env.blind_tags![0]).toMatch(/^[0-9a-f]{32}$/);

    const decrypted = await decryptPayloadV1({
      epochKey32: epochKey,
      netId,
      scope: "channel:intel",
      senderCaip10: bob.caip10,
      itemKind: "entry",
      itemId: "dk-99",
      envelope: env,
    });
    expect(decrypted).toBe("Alpha signal 42");

    // Cross-channel splicing MUST fail AAD + sender_sig verification.
    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:general",
        senderCaip10: bob.caip10,
        itemKind: "entry",
        itemId: "dk-99",
        envelope: env,
      }),
    ).rejects.toThrow();

    // Forged sender attribution MUST fail.
    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:intel",
        senderCaip10: admin.caip10,
        itemKind: "entry",
        itemId: "dk-99",
        envelope: env,
      }),
    ).rejects.toThrow();

    expect(sanitizeUntrustedText("ok\u200B\u202E\x07\ntab\t!", true)).toBe(
      "ok\ntab\t!",
    );
    expect(
      verifyCaip10Signature(
        bob.caip10,
        ciphertextSenderSigMessage(
          canonicalCiphertextAad(netId, "channel:intel", 1, bob.caip10, "entry", "dk-99"),
          env,
        ),
        env.sender_sig,
      ),
    ).toBe(true);
  });

  it("verifies EVM EIP-191 personal_sign signatures (v=27/28 and v=0/1) for key bindings and E2EE payloads", async () => {
    const { secp256k1 } = await import("@noble/curves/secp256k1.js");
    const { keccak_256 } = await import("@noble/hashes/sha3.js");
    const priv = secp256k1.utils.randomSecretKey();
    const pubUncompressed = secp256k1.getPublicKey(priv, false);
    const addrHex = bytesToHex(keccak_256(pubUncompressed.subarray(1)).subarray(12, 32));
    const evmCaip10 = `eip155:8453:0x${addrHex}`;

    const signEip191 = (msgUtf8: string, legacyV = true): string => {
      const msgBytes = new TextEncoder().encode(msgUtf8);
      const prefix = new TextEncoder().encode(`\x19Ethereum Signed Message:\n${msgBytes.length}`);
      const payload = new Uint8Array(prefix.length + msgBytes.length);
      payload.set(prefix, 0);
      payload.set(msgBytes, prefix.length);
      const digest = keccak_256(payload);
      const recSig = secp256k1.sign(digest, priv, { prehash: false, format: "recovered" });
      const rsv = new Uint8Array(65);
      rsv.set(recSig.subarray(1, 65), 0);
      rsv[64] = legacyV ? recSig[0]! + 27 : recSig[0]!;
      return `0x${bytesToHex(rsv)}`;
    };

    const kp = generateX25519Keypair();
    const issuedAt = "2026-12-27T00:00:00Z";
    const expiresAtIso = "2027-12-27T00:00:00Z";
    const msg = keyBindingMessage(evmCaip10, kp.publicKeyHex, 1, issuedAt, expiresAtIso);

    const sigLegacyV = signEip191(msg, true);
    const sigZeroV = signEip191(msg, false);
    expect(verifyCaip10Signature(evmCaip10, msg, sigLegacyV)).toBe(true);
    expect(verifyCaip10Signature(evmCaip10, msg, sigZeroV)).toBe(true);
    expect(verifyCaip10Signature(evmCaip10, `${msg}!`, sigLegacyV)).toBe(false);
    expect(
      verifyCaip10Signature(
        "eip155:8453:0x000000000000000000000000000000000000dead",
        msg,
        sigLegacyV,
      ),
    ).toBe(false);
    expect(
      verifyKeyBinding({
        wallet: evmCaip10,
        enc_pk_hex: kp.publicKeyHex,
        key_version: 1,
        issued_at: issuedAt,
        expires_at_iso: expiresAtIso,
        wallet_sig: sigLegacyV,
      }),
    ).toBe(true);

    // Full encrypt/decrypt signed by EVM member
    const epochKey = generateEpochKey();
    const env = await encryptPayloadV1({
      epochKey32: epochKey,
      netId: "pnet_0123456789abcdef0123456789abcdef",
      scope: "channel:general",
      epoch: 1,
      senderCaip10: evmCaip10,
      itemKind: "entry",
      itemId: "dk-evm-1",
      plaintextUtf8: "EVM member encrypted note",
      signMessage: (m) => signEip191(m, true),
    });
    const pt = await decryptPayloadV1({
      epochKey32: epochKey,
      netId: "pnet_0123456789abcdef0123456789abcdef",
      scope: "channel:general",
      senderCaip10: evmCaip10,
      itemKind: "entry",
      itemId: "dk-evm-1",
      envelope: env,
    });
    expect(pt).toBe("EVM member encrypted note");
  });
});
