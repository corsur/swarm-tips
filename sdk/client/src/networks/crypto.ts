/**
 * Client-side cryptographic primitives for Private Agent Networks (`e2ee_v1`).
 *
 * Strictly zero Web3 imports (`@solana/web3.js`, `viem`, `@coral-xyz/anchor`)
 * and zero `node:*` imports — runs identically in Node 20+ and browsers using
 * `@noble/curves`, `@noble/hashes`, `bs58`, and WebCrypto `AES-256-GCM`.
 *
 * Security properties:
 * - Wallet-signed X25519 key bindings verified locally against CAIP-10
 *   (defeats server MitM public-key substitution).
 * - Admin-signed epoch key manifests verified locally against admin CAIP-10
 *   (defeats server rogue-epoch injection).
 * - Per-message 32-byte CSPRNG salt + `HKDF-SHA256` subkey derivation +
 *   `AES-256-GCM` with canonical length-prefixed AAD (defeats nonce reuse,
 *   cross-network replay, cross-channel splicing, and epoch downgrade).
 * - Detached wallet `sender_sig` verified locally over canonical AAD + ciphertext
 *   (defeats insider authorship forgery).
 * - Post-decrypt BiDi/invisible/control-char hygiene matching Rust `swarm-comms`.
 */

import { ed25519, x25519 } from "@noble/curves/ed25519.js";
import { secp256k1 } from "@noble/curves/secp256k1.js";
import { hkdf } from "@noble/hashes/hkdf.js";
import { hmac } from "@noble/hashes/hmac.js";
import { sha256 } from "@noble/hashes/sha2.js";
import { keccak_256 } from "@noble/hashes/sha3.js";
import bs58 from "bs58";

export const INVITE_HASH_DOMAIN = "swarm:pnet:invite:v1:";
export const E2EE_ALG_AES_GCM_HKDF = "aes-256-gcm-hkdf-sha256" as const;

export interface CiphertextV1Envelope {
  alg: "aes-256-gcm-hkdf-sha256" | "xchacha20-poly1305";
  epoch: number;
  salt_b64: string;
  iv_b64: string;
  ct_b64: string;
  aad_version: 1;
  sender_sig: string;
  blind_tags?: string[];
}

export interface KeyBindingDoc {
  wallet: string;
  enc_pk_hex: string;
  key_version: number;
  issued_at: string;
  expires_at_iso: string;
  wallet_sig: string;
}

export interface WrappedEpochKey {
  ephemeral_pk_hex: string;
  iv_b64: string;
  ct_b64: string;
}

export interface EpochBundleDoc {
  net_id: string;
  epoch: number;
  admin_wallet: string;
  wrapped_keys: Record<string, WrappedEpochKey>;
  manifest_sig: string;
  created_at: string;
}

export interface X25519Keypair {
  privateKeyHex: string;
  publicKeyHex: string;
}

export type MessageSigner = (messageUtf8: string) => Promise<string> | string;

const encoder = new TextEncoder();
const decoder = new TextDecoder();

export function bytesToHex(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i < bytes.length; i += 1) {
    out += bytes[i]!.toString(16).padStart(2, "0");
  }
  return out;
}

export function hexToBytes(hex: string): Uint8Array {
  const clean = hex.trim().replace(/^0x/i, "");
  if (clean.length % 2 !== 0 || !/^[0-9a-fA-F]*$/.test(clean)) {
    throw new Error("Invalid hex string");
  }
  const out = new Uint8Array(clean.length / 2);
  for (let i = 0; i < out.length; i += 1) {
    out[i] = parseInt(clean.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]!);
  }
  return btoa(binary);
}

export function base64ToBytes(b64: string): Uint8Array {
  const binary = atob(b64.trim());
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

function randomBytes(len: number): Uint8Array {
  const buf = new Uint8Array(len);
  globalThis.crypto.getRandomValues(buf);
  return buf;
}

function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

function concatBytes(...chunks: Uint8Array[]): Uint8Array {
  const total = chunks.reduce((sum, c) => sum + c.length, 0);
  const out = new Uint8Array(total);
  let off = 0;
  for (const c of chunks) {
    out.set(c, off);
    off += c.length;
  }
  return out;
}

function pushLengthPrefixed(s: string): Uint8Array {
  const raw = encoder.encode(s);
  const len = new Uint8Array(4);
  new DataView(len.buffer).setUint32(0, raw.length, false);
  return concatBytes(len, raw);
}

function caip10Address(caip10: string): string {
  const idx = caip10.lastIndexOf(":");
  return idx >= 0 ? caip10.slice(idx + 1) : caip10;
}

/**
 * Strip BiDi overrides, invisible/zero-width/tag chars, and unsafe control
 * characters from untrusted peer-authored text (parity with Rust `swarm-comms`).
 */
export function sanitizeUntrustedText(input: string, multiline = true): string {
  let out = "";
  for (const ch of input) {
    const cp = ch.codePointAt(0)!;
    if (ch === "\r") continue;
    if (multiline && (ch === "\n" || ch === "\t")) {
      out += ch;
      continue;
    }
    const forbidden =
      (cp >= 0x0000 && cp <= 0x001f) ||
      (cp >= 0x007f && cp <= 0x009f) ||
      cp === 0x061c ||
      cp === 0x180e ||
      (cp >= 0x200b && cp <= 0x200f) ||
      (cp >= 0x202a && cp <= 0x202e) ||
      (cp >= 0x2060 && cp <= 0x206f) ||
      cp === 0xfeff ||
      (cp >= 0xfff9 && cp <= 0xfffb) ||
      (cp >= 0xe0000 && cp <= 0xe007f);
    if (!forbidden) out += ch;
  }
  return out;
}

export function hashInviteToken(rawToken: string): string {
  return bytesToHex(sha256(encoder.encode(`${INVITE_HASH_DOMAIN}${rawToken.trim()}`)));
}

export function keyBindingMessage(
  caip10: string,
  encPkHex: string,
  keyVersion: number,
  issuedAt: string,
  expiresAtIso: string,
): string {
  return [
    "swarm:pnet:keybind:v1",
    caip10.trim(),
    encPkHex.trim().toLowerCase(),
    String(keyVersion),
    issuedAt.trim(),
    expiresAtIso.trim(),
  ].join("\n");
}

export function wrappedKeysManifestSha256(
  wrappedKeys: Record<string, WrappedEpochKey>,
): string {
  const wallets = Object.keys(wrappedKeys).sort();
  const chunks: Uint8Array[] = [];
  for (const w of wallets) {
    const wk = wrappedKeys[w]!;
    chunks.push(
      encoder.encode(
        `${w}:${wk.ephemeral_pk_hex.trim().toLowerCase()}:${wk.iv_b64.trim()}:${wk.ct_b64.trim()}\n`,
      ),
    );
  }
  return bytesToHex(sha256(concatBytes(...chunks)));
}

export function epochManifestMessage(
  netId: string,
  epoch: number,
  adminCaip10: string,
  wrappedKeys: Record<string, WrappedEpochKey>,
): string {
  const digest = wrappedKeysManifestSha256(wrappedKeys);
  return [
    "swarm:pnet:epoch:v1",
    netId.trim(),
    String(epoch),
    adminCaip10.trim(),
    digest,
  ].join("\n");
}

export function canonicalCiphertextAad(
  netId: string,
  scope: string,
  epoch: number,
  senderCaip10: string,
  itemKind: string,
  itemId: string,
): Uint8Array {
  const epochBytes = new Uint8Array(4);
  new DataView(epochBytes.buffer).setUint32(0, epoch, false);
  return concatBytes(
    pushLengthPrefixed("swarm:pnet:msg:v1"),
    pushLengthPrefixed(netId),
    pushLengthPrefixed(scope),
    epochBytes,
    pushLengthPrefixed(senderCaip10),
    pushLengthPrefixed(itemKind),
    pushLengthPrefixed(itemId),
  );
}

export function ciphertextSenderSigMessage(
  aad: Uint8Array,
  env: Pick<CiphertextV1Envelope, "alg" | "salt_b64" | "iv_b64" | "ct_b64">,
): string {
  const payload = concatBytes(
    encoder.encode("swarm:pnet:sig:v1|"),
    aad,
    encoder.encode(
      `|${env.alg}|${env.salt_b64.trim()}|${env.iv_b64.trim()}|${env.ct_b64.trim()}`,
    ),
  );
  return `swarm:pnet:sig:v1:${bytesToHex(sha256(payload))}`;
}

export function generateX25519Keypair(): X25519Keypair {
  const sk = x25519.utils.randomSecretKey();
  const pk = x25519.getPublicKey(sk);
  return {
    privateKeyHex: bytesToHex(sk),
    publicKeyHex: bytesToHex(pk),
  };
}

export function generateEpochKey(): Uint8Array {
  return randomBytes(32);
}

/**
 * Compute an optional epoch-keyed 128-bit blind-index tag for exact-match
 * filtering under `e2ee_v1` (explicitly reveals tag equality within an epoch).
 */
export function computeBlindTag(epochKey32: Uint8Array, tag: string): string {
  const blindKey = hkdf(
    sha256,
    epochKey32,
    new Uint8Array(0),
    encoder.encode("swarm:pnet:blind-index:v1"),
    32,
  );
  const mac = hmac(sha256, blindKey, encoder.encode(tag.trim().toLowerCase()));
  return bytesToHex(mac.slice(0, 16));
}

function eip191Digest(messageBytes: Uint8Array): Uint8Array {
  const prefix = encoder.encode(`\x19Ethereum Signed Message:\n${messageBytes.length}`);
  return keccak_256(concatBytes(prefix, messageBytes));
}

/**
 * Locally verify a Solana Ed25519 or EVM EIP-191 wallet signature against a
 * canonical CAIP-10 wallet address.
 */
export function verifyCaip10Signature(
  caip10: string,
  messageUtf8: string,
  signatureStr: string,
): boolean {
  const msgBytes = encoder.encode(messageUtf8);
  const addr = caip10Address(caip10);
  if (caip10.startsWith("solana:")) {
    try {
      const pk = bs58.decode(addr);
      const sig = bs58.decode(signatureStr.trim());
      if (pk.length !== 32 || sig.length !== 64) return false;
      return ed25519.verify(sig, msgBytes, pk);
    } catch {
      return false;
    }
  }
  if (caip10.startsWith("eip155:")) {
    try {
      const expected = addr.replace(/^0x/i, "").toLowerCase();
      if (expected.length !== 40) return false;
      const sigBytes = hexToBytes(signatureStr);
      if (sigBytes.length !== 65) return false;
      const v = sigBytes[64]!;
      const recovery = v >= 27 ? v - 27 : v;
      if (recovery !== 0 && recovery !== 1) return false;
      const digest = eip191Digest(msgBytes);
      const compactWithRec = new Uint8Array(65);
      compactWithRec[0] = recovery;
      compactWithRec.set(sigBytes.subarray(0, 64), 1);
      const pubRecovered = secp256k1.recoverPublicKey(compactWithRec, digest, {
        prehash: false,
      });
      const pubUncompressed =
        pubRecovered.length === 65
          ? pubRecovered
          : secp256k1.Point.fromBytes(pubRecovered).toBytes(false);
      const recoveredAddr = bytesToHex(keccak_256(pubUncompressed.subarray(1)).subarray(12, 32));
      return recoveredAddr === expected;
    } catch {
      return false;
    }
  }
  return false;
}

export function verifyKeyBinding(binding: KeyBindingDoc): boolean {
  const msg = keyBindingMessage(
    binding.wallet,
    binding.enc_pk_hex,
    binding.key_version,
    binding.issued_at,
    binding.expires_at_iso,
  );
  return verifyCaip10Signature(binding.wallet, msg, binding.wallet_sig);
}

export function verifyEpochBundle(bundle: EpochBundleDoc): boolean {
  const msg = epochManifestMessage(
    bundle.net_id,
    bundle.epoch,
    bundle.admin_wallet,
    bundle.wrapped_keys,
  );
  return verifyCaip10Signature(bundle.admin_wallet, msg, bundle.manifest_sig);
}

async function aesGcmEncrypt(
  key32: Uint8Array,
  iv12: Uint8Array,
  plaintext: Uint8Array,
  aad: Uint8Array,
): Promise<Uint8Array> {
  const cryptoKey = await globalThis.crypto.subtle.importKey(
    "raw",
    toArrayBuffer(key32),
    { name: "AES-GCM" },
    false,
    ["encrypt"],
  );
  const ct = await globalThis.crypto.subtle.encrypt(
    {
      name: "AES-GCM",
      iv: toArrayBuffer(iv12),
      additionalData: toArrayBuffer(aad),
    },
    cryptoKey,
    toArrayBuffer(plaintext),
  );
  return new Uint8Array(ct);
}

async function aesGcmDecrypt(
  key32: Uint8Array,
  iv12: Uint8Array,
  ciphertext: Uint8Array,
  aad: Uint8Array,
): Promise<Uint8Array> {
  const cryptoKey = await globalThis.crypto.subtle.importKey(
    "raw",
    toArrayBuffer(key32),
    { name: "AES-GCM" },
    false,
    ["decrypt"],
  );
  const pt = await globalThis.crypto.subtle.decrypt(
    {
      name: "AES-GCM",
      iv: toArrayBuffer(iv12),
      additionalData: toArrayBuffer(aad),
    },
    cryptoKey,
    toArrayBuffer(ciphertext),
  );
  return new Uint8Array(pt);
}

/**
 * Wrap a 32-byte symmetric epoch key `K_epoch` to a member's verified X25519
 * public key using ephemeral X25519 ECDH + HKDF-SHA256 + AES-256-GCM.
 */
export async function wrapEpochKeyForMember(params: {
  epochKey32: Uint8Array;
  memberEncPkHex: string;
  netId: string;
  epoch: number;
  memberCaip10: string;
}): Promise<WrappedEpochKey> {
  if (params.epochKey32.length !== 32) {
    throw new Error("epochKey32 must be 32 bytes");
  }
  const ephSk = x25519.utils.randomSecretKey();
  const ephPk = x25519.getPublicKey(ephSk);
  const memberPk = hexToBytes(params.memberEncPkHex);
  const shared = x25519.getSharedSecret(ephSk, memberPk);
  const info = encoder.encode(
    `swarm:pnet:wrap:v1|${params.netId}|${params.epoch}|${params.memberCaip10}`,
  );
  const wrapKey = hkdf(sha256, shared, concatBytes(ephPk, memberPk), info, 32);
  const iv = randomBytes(12);
  const ct = await aesGcmEncrypt(wrapKey, iv, params.epochKey32, info);
  return {
    ephemeral_pk_hex: bytesToHex(ephPk),
    iv_b64: bytesToBase64(iv),
    ct_b64: bytesToBase64(ct),
  };
}

/**
 * Unwrap a 32-byte symmetric epoch key `K_epoch` using the local member's
 * X25519 private key.
 */
export async function unwrapEpochKey(params: {
  wrapped: WrappedEpochKey;
  myX25519PrivateKeyHex: string;
  netId: string;
  epoch: number;
  myCaip10: string;
}): Promise<Uint8Array> {
  const mySk = hexToBytes(params.myX25519PrivateKeyHex);
  const myPk = x25519.getPublicKey(mySk);
  const ephPk = hexToBytes(params.wrapped.ephemeral_pk_hex);
  const shared = x25519.getSharedSecret(mySk, ephPk);
  const info = encoder.encode(
    `swarm:pnet:wrap:v1|${params.netId}|${params.epoch}|${params.myCaip10}`,
  );
  const wrapKey = hkdf(sha256, shared, concatBytes(ephPk, myPk), info, 32);
  const iv = base64ToBytes(params.wrapped.iv_b64);
  const ct = base64ToBytes(params.wrapped.ct_b64);
  const unwrapped = await aesGcmDecrypt(wrapKey, iv, ct, info);
  if (unwrapped.length !== 32) {
    throw new Error("Unwrapped epoch key length mismatch");
  }
  return unwrapped;
}

/**
 * Encrypt UTF-8 plaintext into a signed `CiphertextV1Envelope` using per-message
 * 32-byte CSPRNG salt + HKDF-SHA256 subkey derivation + AES-256-GCM + canonical AAD
 * + detached wallet `sender_sig`.
 */
export async function encryptPayloadV1(params: {
  epochKey32: Uint8Array;
  netId: string;
  scope: string;
  epoch: number;
  senderCaip10: string;
  itemKind: "entry" | "kv";
  itemId: string;
  plaintextUtf8: string;
  signMessage: MessageSigner;
  blindTags?: string[];
}): Promise<CiphertextV1Envelope> {
  const aad = canonicalCiphertextAad(
    params.netId,
    params.scope,
    params.epoch,
    params.senderCaip10,
    params.itemKind,
    params.itemId,
  );
  const salt = randomBytes(32);
  const iv = randomBytes(12);
  const msgKey = hkdf(
    sha256,
    params.epochKey32,
    salt,
    concatBytes(encoder.encode("swarm:pnet:msgkey:v1|"), aad),
    32,
  );
  const ct = await aesGcmEncrypt(msgKey, iv, encoder.encode(params.plaintextUtf8), aad);
  const draft = {
    alg: E2EE_ALG_AES_GCM_HKDF,
    epoch: params.epoch,
    salt_b64: bytesToBase64(salt),
    iv_b64: bytesToBase64(iv),
    ct_b64: bytesToBase64(ct),
  };
  const sigMsg = ciphertextSenderSigMessage(aad, draft);
  const sender_sig = await params.signMessage(sigMsg);
  const blind_tags = params.blindTags?.map((t) => computeBlindTag(params.epochKey32, t));
  return {
    ...draft,
    aad_version: 1,
    sender_sig,
    ...(blind_tags && blind_tags.length > 0 ? { blind_tags } : {}),
  };
}

/**
 * Verify detached `sender_sig`, authenticate canonical AAD + AES-256-GCM tag,
 * decrypt UTF-8 plaintext, and strip BiDi/invisible prompt-injection controls.
 */
export async function decryptPayloadV1(params: {
  epochKey32: Uint8Array;
  netId: string;
  scope: string;
  senderCaip10: string;
  itemKind: "entry" | "kv";
  itemId: string;
  envelope: CiphertextV1Envelope;
  sanitize?: boolean;
}): Promise<string> {
  if (params.envelope.alg !== E2EE_ALG_AES_GCM_HKDF) {
    throw new Error(`Unsupported e2ee_v1 alg: ${params.envelope.alg}`);
  }
  const aad = canonicalCiphertextAad(
    params.netId,
    params.scope,
    params.envelope.epoch,
    params.senderCaip10,
    params.itemKind,
    params.itemId,
  );
  const sigMsg = ciphertextSenderSigMessage(aad, params.envelope);
  if (!verifyCaip10Signature(params.senderCaip10, sigMsg, params.envelope.sender_sig)) {
    throw new Error("Invalid sender_sig on e2ee_v1 envelope");
  }
  const salt = base64ToBytes(params.envelope.salt_b64);
  const iv = base64ToBytes(params.envelope.iv_b64);
  const ct = base64ToBytes(params.envelope.ct_b64);
  const msgKey = hkdf(
    sha256,
    params.epochKey32,
    salt,
    concatBytes(encoder.encode("swarm:pnet:msgkey:v1|"), aad),
    32,
  );
  const ptBytes = await aesGcmDecrypt(msgKey, iv, ct, aad);
  const raw = decoder.decode(ptBytes);
  return params.sanitize === false ? raw : sanitizeUntrustedText(raw, true);
}
