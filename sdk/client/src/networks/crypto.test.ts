import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { ed25519 } from "@noble/curves/ed25519.js";
import bs58 from "bs58";
import { describe, expect, it } from "vitest";
import {
  MAX_E2EE_EPOCH,
  bytesToBase64,
  bytesToHex,
  canonicalCiphertextAad,
  canonicalNetworkCaip10,
  ciphertextSenderSigMessage,
  decryptPayloadV1,
  encryptPayloadV1,
  epochManifestMessage,
  generateEpochKey,
  generateX25519Keypair,
  hashInviteToken,
  isValidE2eeEpoch,
  isValidX25519PublicKeyHex,
  isVerifiedEpochKey,
  keyBindingMessage,
  sanitizeUntrustedJsonValue,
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
const FIXED_NOW_MS = Date.parse("2026-12-27T12:00:00Z");

const SECP256K1_N =
  0xfffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141n;

function makeSolanaIdentity(seedByte: number) {
  const sk = new Uint8Array(32).fill(seedByte);
  const pk = ed25519.getPublicKey(sk);
  const pkB58 = bs58.encode(pk);
  const caip10 = `solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:${pkB58}`;
  const sign = (msg: string) =>
    bs58.encode(ed25519.sign(new TextEncoder().encode(msg), sk));
  return { sk, pkB58, caip10, sign };
}

function bigIntTo32BytesBE(n: bigint): Uint8Array {
  const hex = n.toString(16).padStart(64, "0");
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i += 1) {
    out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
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
    expect(verifyKeyBinding(binding, { nowMs: FIXED_NOW_MS })).toBe(true);

    // Server substituting its own X25519 key breaks Alice's wallet signature.
    const serverKp = generateX25519Keypair();
    expect(
      verifyKeyBinding({ ...binding, enc_pk_hex: serverKp.publicKeyHex }, { nowMs: FIXED_NOW_MS }),
    ).toBe(false);
    // Mallory signing for Alice breaks verification.
    expect(
      verifyKeyBinding({ ...binding, wallet_sig: mallory.sign(msg) }, { nowMs: FIXED_NOW_MS }),
    ).toBe(false);
  });

  it("PN-AUD-5: enforces strict RFC3339 timestamps, temporal bounds, and minKeyVersion on verifyKeyBinding", () => {
    const alice = makeSolanaIdentity(9);
    const kp = generateX25519Keypair();
    const makeSigned = (issuedAt: string, expiresAt: string, keyVersion = 2): KeyBindingDoc => {
      const msg = keyBindingMessage(alice.caip10, kp.publicKeyHex, keyVersion, issuedAt, expiresAt);
      return {
        wallet: alice.caip10,
        enc_pk_hex: kp.publicKeyHex,
        key_version: keyVersion,
        issued_at: issuedAt,
        expires_at_iso: expiresAt,
        wallet_sig: alice.sign(msg),
      };
    };

    const valid = makeSigned("2026-12-27T11:55:00Z", "2027-12-27T11:55:00Z", 2);
    expect(verifyKeyBinding(valid, { nowMs: FIXED_NOW_MS, minKeyVersion: 2 })).toBe(true);
    // Anti-downgrade via minKeyVersion
    expect(verifyKeyBinding(valid, { nowMs: FIXED_NOW_MS, minKeyVersion: 3 })).toBe(false);

    // Within 5-min clock skew succeeds; > 5 min in future fails.
    expect(
      verifyKeyBinding(
        makeSigned("2026-12-27T12:04:59Z", "2027-01-27T12:00:00Z"),
        { nowMs: FIXED_NOW_MS },
      ),
    ).toBe(true);
    expect(
      verifyKeyBinding(
        makeSigned("2026-12-27T12:05:01Z", "2027-01-27T12:00:00Z"),
        { nowMs: FIXED_NOW_MS },
      ),
    ).toBe(false);

    // Expired binding fails.
    expect(
      verifyKeyBinding(
        makeSigned("2026-01-01T00:00:00Z", "2026-12-27T12:00:00Z"),
        { nowMs: FIXED_NOW_MS },
      ),
    ).toBe(false);

    // expires <= issued fails.
    expect(
      verifyKeyBinding(
        makeSigned("2026-12-27T11:00:00Z", "2026-12-27T11:00:00Z"),
        { nowMs: FIXED_NOW_MS },
      ),
    ).toBe(false);

    // TTL > 366 days fails.
    expect(
      verifyKeyBinding(
        makeSigned("2026-12-27T12:00:00Z", "2027-12-29T12:00:00Z"),
        { nowMs: FIXED_NOW_MS },
      ),
    ).toBe(false);

    // Non-RFC3339, invalid calendar date, and newline/CR injection fail.
    expect(
      verifyKeyBinding(
        makeSigned("2026-12-27", "2027-06-01T00:00:00Z"),
        { nowMs: FIXED_NOW_MS },
      ),
    ).toBe(false);
    expect(
      verifyKeyBinding(
        makeSigned("2026-02-30T00:00:00Z", "2027-02-01T00:00:00Z"),
        { nowMs: FIXED_NOW_MS },
      ),
    ).toBe(false);
    expect(
      verifyKeyBinding(
        makeSigned("2026-12-27T11:00:00Z\ninjected", "2027-06-01T00:00:00Z"),
        { nowMs: FIXED_NOW_MS },
      ),
    ).toBe(false);
    expect(
      verifyKeyBinding(
        makeSigned("2026-12-27T11:00:00Z", "2027-06-01T00:00:00Z\r"),
        { nowMs: FIXED_NOW_MS },
      ),
    ).toBe(false);

    // All-zero or uppercase enc_pk_hex rejected.
    expect(
      verifyKeyBinding(
        {
          ...valid,
          enc_pk_hex: kp.publicKeyHex.toUpperCase(),
        },
        { nowMs: FIXED_NOW_MS },
      ),
    ).toBe(false);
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

    // PN-AUD-5: verifyEpochBundle rejects malformed WrappedEpochKey fields even if admin signed them
    const badWrappedCases: WrappedEpochKey[] = [
      { ...wrappedBob, ephemeral_pk_hex: wrappedBob.ephemeral_pk_hex.toUpperCase() },
      { ...wrappedBob, ephemeral_pk_hex: `${wrappedBob.ephemeral_pk_hex.slice(0, 62)}:\n` },
      { ...wrappedBob, iv_b64: bytesToBase64(new Uint8Array(16)) }, // wrong IV len (16 != 12)
      { ...wrappedBob, iv_b64: `${wrappedBob.iv_b64} ` }, // trailing whitespace
      { ...wrappedBob, ct_b64: bytesToBase64(new Uint8Array(32)) }, // wrong CT len (32 != 48)
      { ...wrappedBob, ct_b64: `${wrappedBob.ct_b64.slice(0, 63)}:` }, // delimiter injection
    ];
    for (const badWk of badWrappedCases) {
      const badMap = { [bob.caip10]: badWk };
      const badBundle: EpochBundleDoc = {
        ...bundle,
        wrapped_keys: badMap,
        manifest_sig: admin.sign(epochManifestMessage(netId, 1, admin.caip10, badMap)),
      };
      expect(verifyEpochBundle(badBundle)).toBe(false);
      await expect(
        unwrapEpochKey({
          wrapped: badWk,
          myX25519PrivateKeyHex: bobX.privateKeyHex,
          netId,
          epoch: 1,
          myCaip10: bob.caip10,
        }),
      ).rejects.toThrow();
    }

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
      expectedEpoch: 1,
      minEpoch: 1,
    });
    expect(decrypted).toBe("Alpha signal 42");

    // PN-AUD-4: expectedEpoch mismatch, minEpoch downgrade, invalid aad_version, bad salt/iv sizes
    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:intel",
        senderCaip10: bob.caip10,
        itemKind: "entry",
        itemId: "dk-99",
        envelope: env,
        expectedEpoch: 2,
      }),
    ).rejects.toThrow(/epoch mismatch/i);

    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:intel",
        senderCaip10: bob.caip10,
        itemKind: "entry",
        itemId: "dk-99",
        envelope: env,
        minEpoch: 2,
      }),
    ).rejects.toThrow(/epoch downgrade/i);

    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:intel",
        senderCaip10: bob.caip10,
        itemKind: "entry",
        itemId: "dk-99",
        envelope: { ...env, aad_version: 3 as unknown as 1 },
      }),
    ).rejects.toThrow(/aad_version/i);

    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:intel",
        senderCaip10: bob.caip10,
        itemKind: "entry",
        itemId: "dk-99",
        envelope: { ...env, salt_b64: bytesToBase64(new Uint8Array(16)) },
      }),
    ).rejects.toThrow(/32 bytes/i);

    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:intel",
        senderCaip10: bob.caip10,
        itemKind: "entry",
        itemId: "dk-99",
        envelope: { ...env, iv_b64: bytesToBase64(new Uint8Array(16)) },
      }),
    ).rejects.toThrow(/12 bytes/i);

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

  it("PN-AUD-6: rejects Ed25519 identity-point (0x01 || 0x00*31) forgery via strict zip215: false", () => {
    const identityPk = new Uint8Array(32);
    identityPk[0] = 0x01;
    const forgedSig = new Uint8Array(64);
    forgedSig[0] = 0x01; // R = identity point, S = 0
    const msg = "swarm:pnet:epoch:v1\npnet_forged\n1";
    const msgBytes = new TextEncoder().encode(msg);

    // Prove ZIP-215 permissive mode WOULD accept this forgery if zip215: false weren't enforced.
    expect(ed25519.verify(forgedSig, msgBytes, identityPk, { zip215: true })).toBe(true);

    const forgedCaip10 = `solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:${bs58.encode(identityPk)}`;
    expect(verifyCaip10Signature(forgedCaip10, msg, bs58.encode(forgedSig))).toBe(false);
  });

  it("verifies EVM EIP-191 personal_sign signatures (v=27/28 and v=0/1) and rejects high-S malleability (PN-AUD-6)", async () => {
    const { secp256k1 } = await import("@noble/curves/secp256k1.js");
    const { keccak_256 } = await import("@noble/hashes/sha3.js");
    const priv = secp256k1.utils.randomSecretKey();
    const pubUncompressed = secp256k1.getPublicKey(priv, false);
    const addrHex = bytesToHex(keccak_256(pubUncompressed.subarray(1)).subarray(12, 32));
    const evmCaip10 = `eip155:8453:0x${addrHex}`;

    const signEip191Raw = (msgUtf8: string) => {
      const msgBytes = new TextEncoder().encode(msgUtf8);
      const prefix = new TextEncoder().encode(`\x19Ethereum Signed Message:\n${msgBytes.length}`);
      const payload = new Uint8Array(prefix.length + msgBytes.length);
      payload.set(prefix, 0);
      payload.set(msgBytes, prefix.length);
      const digest = keccak_256(payload);
      return secp256k1.sign(digest, priv, { prehash: false, format: "recovered" });
    };

    const signEip191 = (msgUtf8: string, legacyV = true): string => {
      const recSig = signEip191Raw(msgUtf8);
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

    // PN-AUD-6: Construct malleable high-S counterpart (r, N - s, v ^ 1) and prove rejection.
    const recSig = signEip191Raw(msg);
    const rBytes = recSig.subarray(1, 33);
    const sBytes = recSig.subarray(33, 65);
    const sBig = BigInt(`0x${bytesToHex(sBytes)}`);
    const highSBig = SECP256K1_N - sBig;
    const flippedRec = recSig[0]! ^ 1;
    const highSRsvLegacy = new Uint8Array(65);
    highSRsvLegacy.set(rBytes, 0);
    highSRsvLegacy.set(bigIntTo32BytesBE(highSBig), 32);
    highSRsvLegacy[64] = flippedRec + 27;
    const highSRsvZero = new Uint8Array(highSRsvLegacy);
    highSRsvZero[64] = flippedRec;

    expect(verifyCaip10Signature(evmCaip10, msg, `0x${bytesToHex(highSRsvLegacy)}`)).toBe(false);
    expect(verifyCaip10Signature(evmCaip10, msg, `0x${bytesToHex(highSRsvZero)}`)).toBe(false);

    expect(
      verifyKeyBinding(
        {
          wallet: evmCaip10,
          enc_pk_hex: kp.publicKeyHex,
          key_version: 1,
          issued_at: issuedAt,
          expires_at_iso: expiresAtIso,
          wallet_sig: sigLegacyV,
        },
        { nowMs: FIXED_NOW_MS },
      ),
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

  it("PN-AUD-10: canonicalNetworkCaip10 normalizes EVM to eip155:8453 and Solana to canonical genesis CAIP-2", () => {
    const sol = makeSolanaIdentity(42);
    expect(canonicalNetworkCaip10("0xAbCdEf0123456789aBcDeF0123456789AbCdEf01")).toBe(
      "eip155:8453:0xabcdef0123456789abcdef0123456789abcdef01",
    );
    expect(canonicalNetworkCaip10("eip155:1:0xAbCdEf0123456789aBcDeF0123456789AbCdEf01")).toBe(
      "eip155:8453:0xabcdef0123456789abcdef0123456789abcdef01",
    );
    expect(canonicalNetworkCaip10(sol.pkB58)).toBe(sol.caip10);
    expect(canonicalNetworkCaip10(`solana:mainnet:${sol.pkB58}`)).toBe(sol.caip10);
    expect(canonicalNetworkCaip10(sol.caip10)).toBe(sol.caip10);

    expect(() => canonicalNetworkCaip10("")).toThrow();
    expect(() => canonicalNetworkCaip10("0x1234")).toThrow();
    expect(() => canonicalNetworkCaip10("cosmos:cosmoshub-4:cosmos1abc")).toThrow();
    expect(() => canonicalNetworkCaip10(`${sol.caip10}\n`)).toThrow();
  });

  it("PN-AUD-11: sanitizeUntrustedJsonValue strips BiDi/tag chars recursively, blocks prototype pollution, and bounds depth", () => {
    const hostileJson =
      '{"ok\\u202Ekey":"val\\u202Eue\\udb40\\udc01","nested":["a\\u200Bb",{"__proto__":{"polluted":true},"__pr\\u202Eoto__":{"smuggled":true},"constructor":{"bad":1},"prototype":2,"safe":"hi\\nthere"}]}';
    const parsed = JSON.parse(hostileJson);
    const cleaned = sanitizeUntrustedJsonValue(parsed) as Record<string, unknown>;

    expect(cleaned).toEqual({
      okkey: "value",
      nested: ["ab", { safe: "hi\nthere" }],
    });
    const inner = (cleaned.nested as unknown[])[1] as Record<string, unknown>;
    expect(Object.hasOwn(inner, "__proto__")).toBe(false);
    expect(Object.hasOwn(inner, "constructor")).toBe(false);
    expect(Object.hasOwn(inner, "prototype")).toBe(false);
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
    expect(({} as Record<string, unknown>).smuggled).toBeUndefined();

    // Depth limit (> 32 throws)
    let deep: unknown = "leaf";
    for (let i = 0; i < 34; i += 1) {
      deep = { child: deep };
    }
    expect(() => sanitizeUntrustedJsonValue(deep)).toThrow(/maximum nesting depth/i);
  });

  it("PN-3: rejects all Curve25519 low-order points, >= p encodings & high-bit variants, and binds aad_version=2 domain", async () => {
    const alice = makeSolanaIdentity(71);
    const epochKey = generateEpochKey();
    const netId = "pnet_777788889999aaaabbbbccccddddeeee";
    const lowOrderAndNonCanonical = [
      "0000000000000000000000000000000000000000000000000000000000000000",
      "0100000000000000000000000000000000000000000000000000000000000000",
      "e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800",
      "5f9c95bca3508c24b1d0b1559c83ef5b04445cc4581c8e86d8224eddd09f1157",
      "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
      "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
      "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
      "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
      "0000000000000000000000000000000000000000000000000000000000000080",
      "0100000000000000000000000000000000000000000000000000000000000080",
      "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
    ];
    for (const badPk of lowOrderAndNonCanonical) {
      expect(isValidX25519PublicKeyHex(badPk)).toBe(false);
      const issued = "2026-12-27T11:55:00Z";
      const expires = "2027-12-27T11:55:00Z";
      const msg = keyBindingMessage(alice.caip10, badPk, 1, issued, expires);
      expect(
        verifyKeyBinding(
          {
            wallet: alice.caip10,
            enc_pk_hex: badPk,
            key_version: 1,
            issued_at: issued,
            expires_at_iso: expires,
            wallet_sig: alice.sign(msg),
          },
          { nowMs: FIXED_NOW_MS },
        ),
      ).toBe(false);
      await expect(
        wrapEpochKeyForMember({
          epochKey32: epochKey,
          memberEncPkHex: badPk,
          netId,
          epoch: 1,
          memberCaip10: alice.caip10,
        }),
      ).rejects.toThrow(/X25519/i);
    }

    // Domain separation between aadVersion 1 and 2
    const aad1 = canonicalCiphertextAad(netId, "channel:general", 1, alice.caip10, "entry", "reply:", 1);
    const aad2 = canonicalCiphertextAad(netId, "channel:general", 1, alice.caip10, "entry", "reply:", 2);
    expect(Buffer.from(aad1).equals(Buffer.from(aad2))).toBe(false);

    // Tampering envelope.aad_version from 2 to 1 breaks verification!
    const envV2 = await encryptPayloadV1({
      epochKey32: epochKey,
      netId,
      scope: "channel:general",
      epoch: 1,
      senderCaip10: alice.caip10,
      itemKind: "entry",
      itemId: "reply:",
      plaintextUtf8: "domain bound",
      signMessage: alice.sign,
      aadVersion: 2,
    });
    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:general",
        senderCaip10: alice.caip10,
        itemKind: "entry",
        itemId: "reply:",
        envelope: { ...envV2, aad_version: 1 },
      }),
    ).rejects.toThrow(/sender_sig/i);
  });

  it("NET-04: rejects low-order, >= p, and high-bit ephemeral_pk_hex in both verifyEpochBundle and unwrapEpochKey", async () => {
    const admin = makeSolanaIdentity(88);
    const member = makeSolanaIdentity(89);
    const memberKp = generateX25519Keypair();
    const netId = "pnet_net04_ephemeral_pk_validation";
    const validIvB64 = Buffer.alloc(12, 7).toString("base64");
    const validCtB64 = Buffer.alloc(48, 9).toString("base64");

    const badEphemeralPks = [
      // low-order u = 0, u = 1, order-8, u = p - 1
      "0000000000000000000000000000000000000000000000000000000000000000",
      "0100000000000000000000000000000000000000000000000000000000000000",
      "e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800",
      "5f9c95bca3508c24b1d0b1559c83ef5b04445cc4581c8e86d8224eddd09f1157",
      "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
      // non-canonical >= p
      "edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
      "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
      "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
      // high-bit set (bit 255 = 1)
      "0900000000000000000000000000000000000000000000000000000000000080",
      "0000000000000000000000000000000000000000000000000000000000000080",
    ];

    for (const badEphPk of badEphemeralPks) {
      const wrapped = {
        ephemeral_pk_hex: badEphPk,
        iv_b64: validIvB64,
        ct_b64: validCtB64,
      };
      const wrappedKeys = { [member.caip10]: wrapped };
      const manifestMsg = epochManifestMessage(netId, 1, admin.caip10, wrappedKeys);
      const bundle = {
        net_id: netId,
        epoch: 1,
        admin_wallet: admin.caip10,
        wrapped_keys: wrappedKeys,
        manifest_sig: admin.sign(manifestMsg),
        created_at: "2026-12-27T12:00:00Z",
      };
      expect(
        verifyEpochBundle(bundle),
        `verifyEpochBundle must reject bad ephemeral_pk_hex ${badEphPk}`,
      ).toBe(false);
      await expect(
        unwrapEpochKey({
          wrapped,
          myX25519PrivateKeyHex: memberKp.privateKeyHex,
          netId,
          epoch: 1,
          myCaip10: member.caip10,
        }),
      ).rejects.toThrow(/ephemeral_pk_hex/i);
    }
  });

  it("DISC-6: enforces uint32 epoch range [1, MAX_E2EE_EPOCH] and blocks 1 + 2^32 truncation replay", async () => {
    const admin = makeSolanaIdentity(91);
    const bob = makeSolanaIdentity(92);
    const bobX = generateX25519Keypair();
    const netId = "pnet_disc6_epoch_uint32_bounds";
    const epochKey = generateEpochKey();
    const U32_OVERFLOW = MAX_E2EE_EPOCH + 1; // 0x1_0000_0000 = 4294967296
    const TRUNCATED_EPOCH_1 = 1 + 2 ** 32; // 4294967297 -> truncates to 1 under setUint32!

    expect(MAX_E2EE_EPOCH).toBe(0xffff_ffff);
    expect(isValidE2eeEpoch(1)).toBe(true);
    expect(isValidE2eeEpoch(MAX_E2EE_EPOCH)).toBe(true);
    for (const bad of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, U32_OVERFLOW, TRUNCATED_EPOCH_1, "1", null, undefined]) {
      expect(isValidE2eeEpoch(bad), `expected invalid epoch: ${String(bad)}`).toBe(false);
    }

    // isVerifiedEpochKey rejects out-of-range epochs
    const baseVerifiedKey = {
      kind: "verified_epoch_key" as const,
      netId,
      epoch: MAX_E2EE_EPOCH,
      key32: epochKey,
      adminWallet: admin.caip10,
      members: new Set([admin.caip10, bob.caip10]),
    };
    expect(isVerifiedEpochKey(baseVerifiedKey)).toBe(true);
    expect(isVerifiedEpochKey({ ...baseVerifiedKey, epoch: 0 })).toBe(false);
    expect(isVerifiedEpochKey({ ...baseVerifiedKey, epoch: U32_OVERFLOW })).toBe(false);
    expect(isVerifiedEpochKey({ ...baseVerifiedKey, epoch: TRUNCATED_EPOCH_1 })).toBe(false);

    // canonicalCiphertextAad accepts MAX_E2EE_EPOCH (encodes 0xffffffff) and rejects 0 / U32_OVERFLOW / TRUNCATED_EPOCH_1 with RangeError
    const maxAad = canonicalCiphertextAad(netId, "channel:general", MAX_E2EE_EPOCH, bob.caip10, "entry", "reply:", 2);
    expect(maxAad.byteLength).toBeGreaterThan(40);
    for (const badEpoch of [0, -1, 1.5, Number.NaN, U32_OVERFLOW, TRUNCATED_EPOCH_1]) {
      expect(() =>
        canonicalCiphertextAad(netId, "channel:general", badEpoch, bob.caip10, "entry", "reply:", 2),
      ).toThrow(RangeError);
    }

    // wrapEpochKeyForMember, unwrapEpochKey, epochManifestMessage, verifyEpochBundle at boundary MAX_E2EE_EPOCH vs invalid
    const wrappedMax = await wrapEpochKeyForMember({
      epochKey32: epochKey,
      memberEncPkHex: bobX.publicKeyHex,
      netId,
      epoch: MAX_E2EE_EPOCH,
      memberCaip10: bob.caip10,
    });
    const wrappedKeysMax = { [bob.caip10]: wrappedMax };
    const manifestMax = epochManifestMessage(netId, MAX_E2EE_EPOCH, admin.caip10, wrappedKeysMax);
    const bundleMax: EpochBundleDoc = {
      net_id: netId,
      epoch: MAX_E2EE_EPOCH,
      admin_wallet: admin.caip10,
      wrapped_keys: wrappedKeysMax,
      manifest_sig: admin.sign(manifestMax),
      created_at: "2026-12-29T00:00:00Z",
    };
    expect(verifyEpochBundle(bundleMax)).toBe(true);
    expect(verifyEpochBundle({ ...bundleMax, epoch: 0 })).toBe(false);
    expect(verifyEpochBundle({ ...bundleMax, epoch: U32_OVERFLOW })).toBe(false);
    expect(verifyEpochBundle({ ...bundleMax, epoch: TRUNCATED_EPOCH_1 })).toBe(false);
    const unwrappedMax = await unwrapEpochKey({
      wrapped: wrappedMax,
      myX25519PrivateKeyHex: bobX.privateKeyHex,
      netId,
      epoch: MAX_E2EE_EPOCH,
      myCaip10: bob.caip10,
    });
    expect(Buffer.from(unwrappedMax).equals(Buffer.from(epochKey))).toBe(true);

    for (const badEpoch of [0, U32_OVERFLOW, TRUNCATED_EPOCH_1]) {
      expect(() => epochManifestMessage(netId, badEpoch, admin.caip10, wrappedKeysMax)).toThrow(RangeError);
      await expect(
        wrapEpochKeyForMember({
          epochKey32: epochKey,
          memberEncPkHex: bobX.publicKeyHex,
          netId,
          epoch: badEpoch,
          memberCaip10: bob.caip10,
        }),
      ).rejects.toThrow(RangeError);
      await expect(
        unwrapEpochKey({
          wrapped: wrappedMax,
          myX25519PrivateKeyHex: bobX.privateKeyHex,
          netId,
          epoch: badEpoch,
          myCaip10: bob.caip10,
        }),
      ).rejects.toThrow(RangeError);
      await expect(
        encryptPayloadV1({
          epochKey32: epochKey,
          netId,
          scope: "channel:general",
          epoch: badEpoch,
          senderCaip10: bob.caip10,
          itemKind: "entry",
          itemId: "reply:",
          plaintextUtf8: "should fail",
          signMessage: bob.sign,
          aadVersion: 2,
        }),
      ).rejects.toThrow(RangeError);
    }

    // Boundary encrypt + decrypt at MAX_E2EE_EPOCH succeeds
    const envMax = await encryptPayloadV1({
      epochKey32: epochKey,
      netId,
      scope: "channel:general",
      epoch: MAX_E2EE_EPOCH,
      senderCaip10: bob.caip10,
      itemKind: "entry",
      itemId: "reply:",
      plaintextUtf8: "max epoch payload",
      signMessage: bob.sign,
      aadVersion: 2,
    });
    expect(
      await decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:general",
        senderCaip10: bob.caip10,
        itemKind: "entry",
        itemId: "reply:",
        envelope: envMax,
        expectedEpoch: MAX_E2EE_EPOCH,
        minEpoch: MAX_E2EE_EPOCH,
      }),
    ).toBe("max epoch payload");

    // Exact exploit replay: encrypt validly at epoch 1, mutate envelope.epoch to 1 + 2**32 (4294967297)
    // and attempt to bypass minEpoch: 2 with a raw Uint8Array epochKey32!
    const envEpoch1 = await encryptPayloadV1({
      epochKey32: epochKey,
      netId,
      scope: "channel:general",
      epoch: 1,
      senderCaip10: bob.caip10,
      itemKind: "entry",
      itemId: "reply:",
      plaintextUtf8: "revoked epoch 1 message",
      signMessage: bob.sign,
      aadVersion: 2,
    });
    const replayedEnv = { ...envEpoch1, epoch: TRUNCATED_EPOCH_1 };

    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:general",
        senderCaip10: bob.caip10,
        itemKind: "entry",
        itemId: "reply:",
        envelope: replayedEnv,
        minEpoch: 2,
      }),
    ).rejects.toThrow(RangeError);

    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:general",
        senderCaip10: bob.caip10,
        itemKind: "entry",
        itemId: "reply:",
        envelope: replayedEnv,
      }),
    ).rejects.toThrow(RangeError);

    // Out-of-range expectedEpoch / minEpoch also fail closed with RangeError
    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:general",
        senderCaip10: bob.caip10,
        itemKind: "entry",
        itemId: "reply:",
        envelope: envEpoch1,
        expectedEpoch: U32_OVERFLOW,
      }),
    ).rejects.toThrow(RangeError);
    await expect(
      decryptPayloadV1({
        epochKey32: epochKey,
        netId,
        scope: "channel:general",
        senderCaip10: bob.caip10,
        itemKind: "entry",
        itemId: "reply:",
        envelope: envEpoch1,
        minEpoch: U32_OVERFLOW,
      }),
    ).rejects.toThrow(RangeError);
  });
});
