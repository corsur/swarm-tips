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
export const CANONICAL_SOLANA_CAIP2 = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp" as const;
export const CANONICAL_EVM_CAIP2 = "eip155:8453" as const;
/**
 * Maximum valid `e2ee_v1` key epoch (`u32::MAX`, `0xffff_ffff`), matching the
 * 4-byte big-endian `uint32` epoch field in `canonicalCiphertextAad` and Rust
 * `u32` epoch wire types. Values outside `[1, MAX_E2EE_EPOCH]` MUST be rejected
 * fail-closed to prevent silent `DataView.prototype.setUint32` modulo-2^32 truncation.
 */
export const MAX_E2EE_EPOCH = 0xffff_ffff;

/**
 * Type guard validating that `value` is a canonical `e2ee_v1` epoch integer in
 * `[1, MAX_E2EE_EPOCH]` (`1..=4_294_967_295`).
 */
export function isValidE2eeEpoch(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value >= 1 &&
    value <= MAX_E2EE_EPOCH
  );
}

const SECP256K1_N =
  0xfffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141n;
const SECP256K1_HALF_N =
  0x7fffffffffffffffffffffffffffffff5d576e7357a4501ddfe92f46681b20a0n;

const STRICT_HEX_64_RE = /^[0-9a-f]{64}$/;
/**
 * Canonical (`< p = 2^255 - 19`, high bit clear) low-order Curve25519 Montgomery
 * u-coordinates. Non-canonical `>= p` encodings (`edff..7f`, `eeff..7f`, ...) and
 * high-bit variants (`bytes[31] & 0x80 != 0`) are rejected structurally by
 * `isValidX25519PublicKeyHex`. Exact parity with Rust `networks::crypto`.
 */
const CURVE25519_CANONICAL_LOW_ORDER_HEX = new Set<string>([
  "0000000000000000000000000000000000000000000000000000000000000000",
  "0100000000000000000000000000000000000000000000000000000000000000",
  "e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800",
  "5f9c95bca3508c24b1d0b1559c83ef5b04445cc4581c8e86d8224eddd09f1157",
  "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
]);

/**
 * Validate a canonical 32-byte lowercase-hex X25519 public key: rejects all
 * Curve25519 low-order points (RFC 7748 §6.1), all non-canonical `>= 2^255 - 19`
 * encodings (including `edff..7f`, `eeff..7f`), and all high-bit variants.
 */
export function isValidX25519PublicKeyHex(hex: string): boolean {
  if (typeof hex !== "string" || !STRICT_HEX_64_RE.test(hex)) {
    return false;
  }
  const bytes = hexToBytes(hex);
  if (bytes.length !== 32) return false;
  // Reject non-canonical high bit (bit 255 set).
  if ((bytes[31]! & 0x80) !== 0) return false;
  // Reject non-canonical u >= p = 2^255 - 19 (ed ff..ff 7f through ff ff..ff 7f).
  if (bytes[31] === 0x7f && bytes[0]! >= 0xed) {
    let allFf = true;
    for (let i = 1; i < 31; i += 1) {
      if (bytes[i] !== 0xff) {
        allFf = false;
        break;
      }
    }
    if (allFf) return false;
  }
  return !CURVE25519_CANONICAL_LOW_ORDER_HEX.has(hex);
}

function isAllZeroBytes(bytes: Uint8Array): boolean {
  let acc = 0;
  for (let i = 0; i < bytes.length; i += 1) {
    acc |= bytes[i]!;
  }
  return acc === 0;
}
const STRICT_CANONICAL_B64_RE = /^[A-Za-z0-9+/]+={0,2}$/;
const STRICT_RFC3339_RE =
  /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,9}))?(Z|[+-]\d{2}:\d{2})$/;
const MAX_KEY_BINDING_CLOCK_SKEW_MS = 5 * 60_000;
const MAX_KEY_BINDING_TTL_MS = 366 * 86_400_000;
const FORBIDDEN_JSON_KEYS = new Set(["__proto__", "constructor", "prototype"]);

export interface CiphertextV1Envelope {
  alg: "aes-256-gcm-hkdf-sha256" | "xchacha20-poly1305";
  epoch: number;
  salt_b64: string;
  iv_b64: string;
  ct_b64: string;
  aad_version: 1 | 2;
  sender_sig: string;
  blind_tags?: string[];
}

export interface VerifyKeyBindingOptions {
  /** Reference wall-clock timestamp in epoch milliseconds (defaults to `Date.now()`). */
  nowMs?: number;
  /** Optional minimum required `key_version` (anti-downgrade). */
  minKeyVersion?: number;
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

/**
 * Cryptographically verified epoch key unwrapped from an admin-signed `EpochBundleDoc`
 * (`ISA-SDK-6`). Retains the verified `netId`, `epoch`, `adminWallet`, and exact
 * `members` set (`Object.keys(bundle.wrapped_keys)`) so decryption verifies sender
 * epoch membership and resists cross-network/cross-epoch key confusion.
 */
export interface VerifiedEpochKey {
  readonly kind: "verified_epoch_key";
  readonly netId: string;
  readonly epoch: number;
  readonly key32: Uint8Array;
  readonly adminWallet: string;
  readonly members: ReadonlySet<string>;
}

export function isVerifiedEpochKey(value: unknown): value is VerifiedEpochKey {
  return (
    typeof value === "object" &&
    value !== null &&
    (value as { kind?: unknown }).kind === "verified_epoch_key" &&
    typeof (value as { netId?: unknown }).netId === "string" &&
    isValidE2eeEpoch((value as { epoch?: unknown }).epoch) &&
    (value as { key32?: unknown }).key32 instanceof Uint8Array &&
    typeof (value as { adminWallet?: unknown }).adminWallet === "string" &&
    (value as { members?: unknown }).members instanceof Set
  );
}

/**
 * Explicit discriminated union separating E2EE-authenticated plaintexts from
 * explicit `allowPlaintext: true` downgrade fallbacks (`ISA-SDK-6`).
 */
export type VerifiedDecryptResult<T> =
  | {
      readonly verified: true;
      readonly plaintextDowngrade: false;
      readonly epoch: number;
      readonly aadVersion: 1 | 2;
      readonly sender: string;
      readonly senderMembershipVerified: boolean;
      readonly value: T;
    }
  | {
      readonly verified: false;
      readonly plaintextDowngrade: true;
      readonly sender: string;
      readonly value: T;
    };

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

function strictBase64ToBytes(
  b64: string,
  expectedByteLen?: number,
  label = "base64 field",
): Uint8Array {
  if (typeof b64 !== "string" || b64.length === 0) {
    throw new Error(`${label} must be a non-empty canonical base64 string`);
  }
  if (/[\s:\r\n]/.test(b64) || b64.length % 4 !== 0 || !STRICT_CANONICAL_B64_RE.test(b64)) {
    throw new Error(`${label} contains invalid or non-canonical base64 characters`);
  }
  let binary: string;
  try {
    binary = atob(b64);
  } catch {
    throw new Error(`${label} is not valid base64`);
  }
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    out[i] = binary.charCodeAt(i);
  }
  if (bytesToBase64(out) !== b64) {
    throw new Error(`${label} is not canonical RFC 4648 base64`);
  }
  if (expectedByteLen !== undefined && out.length !== expectedByteLen) {
    throw new Error(
      `${label} must decode to exactly ${expectedByteLen} bytes (got ${out.length})`,
    );
  }
  return out;
}

function bytesToBigIntBE(bytes: Uint8Array): bigint {
  let acc = 0n;
  for (let i = 0; i < bytes.length; i += 1) {
    acc = (acc << 8n) | BigInt(bytes[i]!);
  }
  return acc;
}

function parseStrictRfc3339Ms(value: string): number | null {
  if (typeof value !== "string" || /[\r\n]/.test(value)) return null;
  const match = STRICT_RFC3339_RE.exec(value);
  if (!match) return null;
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  const hour = Number(match[4]);
  const minute = Number(match[5]);
  const second = Number(match[6]);
  const fracRaw = match[7] ?? "";
  const tzRaw = match[8]!;

  if (
    month < 1 ||
    month > 12 ||
    day < 1 ||
    day > 31 ||
    hour > 23 ||
    minute > 59 ||
    second > 59
  ) {
    return null;
  }
  const calendarCheck = new Date(Date.UTC(year, month - 1, day));
  if (
    calendarCheck.getUTCFullYear() !== year ||
    calendarCheck.getUTCMonth() !== month - 1 ||
    calendarCheck.getUTCDate() !== day
  ) {
    return null;
  }

  let tzOffsetMs = 0;
  if (tzRaw !== "Z") {
    const sign = tzRaw[0] === "+" ? 1 : -1;
    const tzHours = Number(tzRaw.slice(1, 3));
    const tzMinutes = Number(tzRaw.slice(4, 6));
    if (tzHours > 23 || tzMinutes > 59) return null;
    tzOffsetMs = sign * (tzHours * 60 + tzMinutes) * 60_000;
  }

  const fracMs = fracRaw.length > 0 ? Number(fracRaw.slice(0, 3).padEnd(3, "0")) : 0;
  const ms = Date.UTC(year, month - 1, day, hour, minute, second, fracMs) - tzOffsetMs;
  return Number.isFinite(ms) ? ms : null;
}

function decodeCanonicalSolanaPubkey(addr: string): Uint8Array | null {
  if (!addr || /[\s:\r\n]/.test(addr)) return null;
  try {
    const decoded = bs58.decode(addr);
    if (decoded.length !== 32) return null;
    if (bs58.encode(decoded) !== addr) return null;
    return decoded;
  } catch {
    return null;
  }
}

function isValidCaip10(caip10: string): boolean {
  if (typeof caip10 !== "string" || caip10.length === 0 || /[\s\r\n]/.test(caip10)) {
    return false;
  }
  const parts = caip10.split(":");
  if (parts.length !== 3) return false;
  const [ns, ref, addr] = parts;
  if (ns === "solana") {
    if (!/^[A-Za-z0-9_-]{1,64}$/.test(ref!)) return false;
    return decodeCanonicalSolanaPubkey(addr!) !== null;
  }
  if (ns === "eip155") {
    if (!/^[1-9]\d*$/.test(ref!)) return false;
    return /^0[xX][0-9a-fA-F]{40}$/.test(addr!);
  }
  return false;
}

/**
 * Normalize a raw wallet address or CAIP-10 identifier into the server-canonical
 * Private Agent Networks CAIP-10 form (exact parity with Rust `inbox::mailbox_address`):
 * - EVM (`0x...` or `eip155:<chainId>:0x...`) -> `eip155:8453:<lowercase 0x...>`
 * - Solana (`<base58>` or `solana:<ref>:<base58>`) -> `solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:<base58>`
 */
export function canonicalNetworkCaip10(wallet: string): string {
  if (typeof wallet !== "string") {
    throw new Error("Wallet identifier must be a string");
  }
  if (/[\r\n]/.test(wallet)) {
    throw new Error("Wallet identifier must not contain newline or carriage-return characters");
  }
  const trimmed = wallet.trim();
  if (!trimmed || /\s/.test(trimmed)) {
    throw new Error("Wallet identifier must not be empty or contain whitespace");
  }
  if (/^0[xX]/.test(trimmed)) {
    const hex = trimmed.slice(2);
    if (!/^[0-9a-fA-F]{40}$/.test(hex)) {
      throw new Error("EVM address must be 0x followed by 40 hex characters");
    }
    return `${CANONICAL_EVM_CAIP2}:0x${hex.toLowerCase()}`;
  }
  if (trimmed.includes(":")) {
    const parts = trimmed.split(":");
    if (parts.length !== 3) {
      throw new Error(`Invalid CAIP-10 wallet identifier: "${wallet}"`);
    }
    const [ns, ref, addr] = parts;
    if (ns === "eip155") {
      if (!/^[1-9]\d*$/.test(ref!) || !/^0[xX][0-9a-fA-F]{40}$/.test(addr!)) {
        throw new Error(`Invalid EVM CAIP-10 wallet identifier: "${wallet}"`);
      }
      return `${CANONICAL_EVM_CAIP2}:0x${addr!.slice(2).toLowerCase()}`;
    }
    if (ns === "solana") {
      if (!/^[A-Za-z0-9_-]{1,64}$/.test(ref!) || !decodeCanonicalSolanaPubkey(addr!)) {
        throw new Error(`Invalid Solana CAIP-10 wallet identifier: "${wallet}"`);
      }
      return `${CANONICAL_SOLANA_CAIP2}:${addr!}`;
    }
    throw new Error(`Unsupported CAIP-10 namespace "${ns}" in "${wallet}"`);
  }
  if (!decodeCanonicalSolanaPubkey(trimmed)) {
    throw new Error(`Invalid Solana base58 public key: "${wallet}"`);
  }
  return `${CANONICAL_SOLANA_CAIP2}:${trimmed}`;
}

function validateWrappedEpochKey(wrapped: WrappedEpochKey): {
  ephPk: Uint8Array;
  iv: Uint8Array;
  ct: Uint8Array;
} {
  if (!wrapped || typeof wrapped !== "object" || Array.isArray(wrapped)) {
    throw new Error("WrappedEpochKey must be an object");
  }
  if (
    typeof wrapped.ephemeral_pk_hex !== "string" ||
    !isValidX25519PublicKeyHex(wrapped.ephemeral_pk_hex)
  ) {
    throw new Error(
      "WrappedEpochKey.ephemeral_pk_hex must be a canonical high-order 32-byte lowercase-hex X25519 public key",
    );
  }
  const ephPk = hexToBytes(wrapped.ephemeral_pk_hex);
  const iv = strictBase64ToBytes(wrapped.iv_b64, 12, "WrappedEpochKey.iv_b64");
  const ct = strictBase64ToBytes(wrapped.ct_b64, 48, "WrappedEpochKey.ct_b64");
  return { ephPk, iv, ct };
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
      (cp >= 0xd800 && cp <= 0xdfff) ||
      cp === 0xfeff ||
      (cp >= 0xfff9 && cp <= 0xfffb) ||
      (cp >= 0xe0000 && cp <= 0xe007f);
    if (!forbidden) out += ch;
  }
  return out;
}

/**
 * Recursively sanitize an untrusted parsed JSON value: strips BiDi/invisible/control
 * characters from every string value and object key, drops prototype-pollution keys
 * (`__proto__`, `constructor`, `prototype`, both before and after key sanitization),
 * and enforces a strict nesting depth limit (`default 32`).
 */
export function sanitizeUntrustedJsonValue(
  value: unknown,
  maxDepth = 32,
  depth = 0,
): unknown {
  if (depth > maxDepth) {
    throw new Error(`Untrusted JSON value exceeds maximum nesting depth of ${maxDepth}`);
  }
  if (
    value === null ||
    value === undefined ||
    typeof value === "boolean" ||
    typeof value === "number"
  ) {
    return value;
  }
  if (typeof value === "string") {
    return sanitizeUntrustedText(value, true);
  }
  if (Array.isArray(value)) {
    return value.map((item) => sanitizeUntrustedJsonValue(item, maxDepth, depth + 1));
  }
  if (typeof value === "object") {
    const src = value as Record<string, unknown>;
    const out: Record<string, unknown> = {};
    for (const rawKey of Object.keys(src)) {
      const cleanKey = sanitizeUntrustedText(rawKey, false);
      if (FORBIDDEN_JSON_KEYS.has(rawKey) || FORBIDDEN_JSON_KEYS.has(cleanKey)) {
        continue;
      }
      const sanitizedVal = sanitizeUntrustedJsonValue(src[rawKey], maxDepth, depth + 1);
      Object.defineProperty(out, cleanKey, {
        value: sanitizedVal,
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    return out;
  }
  return value;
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
  if (!isValidE2eeEpoch(epoch)) {
    throw new RangeError(
      `Invalid e2ee_v1 epoch ${String(epoch)}: must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
    );
  }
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
  aadVersion: 1 | 2 = 1,
): Uint8Array {
  if (!isValidE2eeEpoch(epoch)) {
    throw new RangeError(
      `Invalid e2ee_v1 epoch ${String(epoch)}: must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
    );
  }
  const domain =
    aadVersion === 1
      ? "swarm:pnet:msg:v1"
      : aadVersion === 2
        ? "swarm:pnet:msg:v2"
        : (() => {
            throw new Error(`Unsupported e2ee_v1 aad_version: ${String(aadVersion)}`);
          })();
  const epochBytes = new Uint8Array(4);
  new DataView(epochBytes.buffer).setUint32(0, epoch, false);
  return concatBytes(
    pushLengthPrefixed(domain),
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
 * Locally verify a Solana Ed25519 (strict RFC 8032 / `zip215: false`, rejecting
 * small-order points) or EVM EIP-191 (canonical low-S secp256k1) wallet signature
 * against a canonical CAIP-10 wallet address.
 */
export function verifyCaip10Signature(
  caip10: string,
  messageUtf8: string,
  signatureStr: string,
): boolean {
  if (
    typeof caip10 !== "string" ||
    typeof messageUtf8 !== "string" ||
    typeof signatureStr !== "string"
  ) {
    return false;
  }
  if (!isValidCaip10(caip10)) {
    return false;
  }
  const msgBytes = encoder.encode(messageUtf8);
  const addr = caip10Address(caip10);
  if (caip10.startsWith("solana:")) {
    try {
      const pk = decodeCanonicalSolanaPubkey(addr);
      if (!pk) return false;
      const sig = bs58.decode(signatureStr.trim());
      if (sig.length !== 64) return false;
      // Reject small-order R component in addition to zip215:false small-order A rejection
      // (full parity with Rust ed25519_dalek::VerifyingKey::verify_strict).
      if (ed25519.Point.fromBytes(sig.subarray(0, 32), false).isSmallOrder()) {
        return false;
      }
      return ed25519.verify(sig, msgBytes, pk, { zip215: false });
    } catch {
      return false;
    }
  }
  if (caip10.startsWith("eip155:")) {
    try {
      const expected = addr.replace(/^0x/i, "").toLowerCase();
      if (!/^[0-9a-f]{40}$/.test(expected)) return false;
      const sigBytes = hexToBytes(signatureStr);
      if (sigBytes.length !== 65) return false;
      const r = bytesToBigIntBE(sigBytes.subarray(0, 32));
      const s = bytesToBigIntBE(sigBytes.subarray(32, 64));
      if (r <= 0n || r >= SECP256K1_N) return false;
      if (s <= 0n || s > SECP256K1_HALF_N) return false;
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

export function verifyKeyBinding(
  binding: KeyBindingDoc,
  opts?: VerifyKeyBindingOptions,
): boolean {
  if (!binding || typeof binding !== "object") return false;
  if (!isValidCaip10(binding.wallet)) return false;
  if (!isValidX25519PublicKeyHex(binding.enc_pk_hex)) {
    return false;
  }
  if (!Number.isSafeInteger(binding.key_version) || binding.key_version < 1) {
    return false;
  }
  if (opts?.minKeyVersion !== undefined) {
    if (!Number.isSafeInteger(opts.minKeyVersion) || binding.key_version < opts.minKeyVersion) {
      return false;
    }
  }
  const issuedMs = parseStrictRfc3339Ms(binding.issued_at);
  const expiresMs = parseStrictRfc3339Ms(binding.expires_at_iso);
  if (issuedMs === null || expiresMs === null) return false;
  const nowMs = opts?.nowMs ?? Date.now();
  if (!Number.isFinite(nowMs)) return false;
  if (issuedMs > nowMs + MAX_KEY_BINDING_CLOCK_SKEW_MS) return false;
  if (expiresMs <= nowMs) return false;
  if (expiresMs <= issuedMs) return false;
  if (expiresMs - issuedMs > MAX_KEY_BINDING_TTL_MS) return false;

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
  if (!bundle || typeof bundle !== "object") return false;
  if (
    typeof bundle.net_id !== "string" ||
    bundle.net_id.length === 0 ||
    /[\s:\r\n]/.test(bundle.net_id)
  ) {
    return false;
  }
  if (!isValidE2eeEpoch(bundle.epoch)) {
    return false;
  }
  if (!isValidCaip10(bundle.admin_wallet)) {
    return false;
  }
  if (
    !bundle.wrapped_keys ||
    typeof bundle.wrapped_keys !== "object" ||
    Array.isArray(bundle.wrapped_keys)
  ) {
    return false;
  }
  const wallets = Object.keys(bundle.wrapped_keys);
  if (wallets.length === 0) return false;
  for (const w of wallets) {
    if (FORBIDDEN_JSON_KEYS.has(w) || !isValidCaip10(w)) {
      return false;
    }
    try {
      validateWrappedEpochKey(bundle.wrapped_keys[w]!);
    } catch {
      return false;
    }
  }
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
  if (!isValidE2eeEpoch(params.epoch)) {
    throw new RangeError(
      `Invalid e2ee_v1 epoch ${String(params.epoch)}: must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
    );
  }
  if (!isValidX25519PublicKeyHex(params.memberEncPkHex)) {
    throw new Error(
      "memberEncPkHex must be a canonical non-low-order 64-char lowercase hex X25519 public key",
    );
  }
  const ephSk = x25519.utils.randomSecretKey();
  const ephPk = x25519.getPublicKey(ephSk);
  const memberPk = hexToBytes(params.memberEncPkHex);
  const shared = x25519.getSharedSecret(ephSk, memberPk);
  if (isAllZeroBytes(shared)) {
    throw new Error("X25519 ECDH produced an all-zero shared secret (low-order peer key)");
  }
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
  if (!isValidE2eeEpoch(params.epoch)) {
    throw new RangeError(
      `Invalid e2ee_v1 epoch ${String(params.epoch)}: must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
    );
  }
  const { ephPk, iv, ct } = validateWrappedEpochKey(params.wrapped);
  const mySk = hexToBytes(params.myX25519PrivateKeyHex);
  if (mySk.length !== 32) {
    throw new Error("myX25519PrivateKeyHex must decode to 32 bytes");
  }
  const myPk = x25519.getPublicKey(mySk);
  const shared = x25519.getSharedSecret(mySk, ephPk);
  if (isAllZeroBytes(shared)) {
    throw new Error("X25519 ECDH produced an all-zero shared secret (low-order ephemeral key)");
  }
  const info = encoder.encode(
    `swarm:pnet:wrap:v1|${params.netId}|${params.epoch}|${params.myCaip10}`,
  );
  const wrapKey = hkdf(sha256, shared, concatBytes(ephPk, myPk), info, 32);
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
  aadVersion?: 1 | 2;
}): Promise<CiphertextV1Envelope> {
  if (params.epochKey32.length !== 32) {
    throw new Error("epochKey32 must be 32 bytes");
  }
  if (!isValidE2eeEpoch(params.epoch)) {
    throw new RangeError(
      `Invalid e2ee_v1 epoch ${String(params.epoch)}: must be an integer in [1, ${MAX_E2EE_EPOCH}]`,
    );
  }
  const aadVersion = params.aadVersion ?? 1;
  if (aadVersion !== 1 && aadVersion !== 2) {
    throw new Error(`Unsupported e2ee_v1 aad_version: ${String(aadVersion)}`);
  }
  const aad = canonicalCiphertextAad(
    params.netId,
    params.scope,
    params.epoch,
    params.senderCaip10,
    params.itemKind,
    params.itemId,
    aadVersion,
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
    aad_version: aadVersion,
    sender_sig,
    ...(blind_tags && blind_tags.length > 0 ? { blind_tags } : {}),
  };
}

/**
 * Verify detached `sender_sig`, authenticate canonical AAD + AES-256-GCM tag,
 * decrypt UTF-8 plaintext, and strip BiDi/invisible prompt-injection controls.
 */
export async function decryptPayloadV1(params: {
  epochKey32: Uint8Array | VerifiedEpochKey;
  netId: string;
  scope: string;
  senderCaip10: string;
  itemKind: "entry" | "kv";
  itemId: string;
  envelope: CiphertextV1Envelope;
  expectedEpoch?: number;
  minEpoch?: number;
  minAadVersion?: 1 | 2;
  allowedSenders?: ReadonlySet<string> | readonly string[];
  sanitize?: boolean;
}): Promise<string> {
  const verifiedKey = isVerifiedEpochKey(params.epochKey32) ? params.epochKey32 : undefined;
  const rawKey32 = verifiedKey ? verifiedKey.key32 : (params.epochKey32 as Uint8Array);
  if (rawKey32.length !== 32) {
    throw new Error("epochKey32 must be 32 bytes");
  }
  if (params.envelope.alg !== E2EE_ALG_AES_GCM_HKDF) {
    throw new Error(`Unsupported e2ee_v1 alg: ${params.envelope.alg}`);
  }
  if (params.envelope.aad_version !== 1 && params.envelope.aad_version !== 2) {
    throw new Error(`Unsupported e2ee_v1 aad_version: ${String(params.envelope.aad_version)}`);
  }
  if (params.minAadVersion !== undefined) {
    if (params.minAadVersion !== 1 && params.minAadVersion !== 2) {
      throw new Error(`Invalid minAadVersion: ${String(params.minAadVersion)}`);
    }
    if (params.envelope.aad_version < params.minAadVersion) {
      throw new Error(
        `e2ee_v1 aad_version downgrade rejected: envelope aad_version ${params.envelope.aad_version} < minAadVersion ${params.minAadVersion}`,
      );
    }
  }
  if (!isValidE2eeEpoch(params.envelope.epoch)) {
    throw new RangeError(
      `Invalid e2ee_v1 epoch: ${String(params.envelope.epoch)} (must be an integer in [1, ${MAX_E2EE_EPOCH}])`,
    );
  }
  if (verifiedKey) {
    if (verifiedKey.netId !== params.netId) {
      throw new Error(
        `VerifiedEpochKey netId mismatch: key bound to "${verifiedKey.netId}", got "${params.netId}"`,
      );
    }
    if (verifiedKey.epoch !== params.envelope.epoch) {
      throw new Error(
        `VerifiedEpochKey epoch mismatch: key bound to epoch ${verifiedKey.epoch}, got envelope epoch ${params.envelope.epoch}`,
      );
    }
    if (!verifiedKey.members.has(params.senderCaip10)) {
      throw new Error(
        `Sender ${params.senderCaip10} is not a verified member of epoch ${verifiedKey.epoch}`,
      );
    }
  }
  if (params.allowedSenders !== undefined) {
    const allowedSet =
      params.allowedSenders instanceof Set
        ? params.allowedSenders
        : new Set(params.allowedSenders);
    if (!allowedSet.has(params.senderCaip10)) {
      throw new Error(
        `Sender ${params.senderCaip10} is not in allowedSenders for epoch ${params.envelope.epoch}`,
      );
    }
  }
  if (params.expectedEpoch !== undefined) {
    if (!isValidE2eeEpoch(params.expectedEpoch)) {
      throw new RangeError(
        `Invalid expectedEpoch: ${String(params.expectedEpoch)} (must be an integer in [1, ${MAX_E2EE_EPOCH}])`,
      );
    }
    if (params.envelope.epoch !== params.expectedEpoch) {
      throw new Error(
        `e2ee_v1 epoch mismatch: expected ${params.expectedEpoch}, got ${params.envelope.epoch}`,
      );
    }
  }
  if (params.minEpoch !== undefined) {
    if (!isValidE2eeEpoch(params.minEpoch)) {
      throw new RangeError(
        `Invalid minEpoch: ${String(params.minEpoch)} (must be an integer in [1, ${MAX_E2EE_EPOCH}])`,
      );
    }
    if (params.envelope.epoch < params.minEpoch) {
      throw new Error(
        `e2ee_v1 epoch downgrade rejected: envelope epoch ${params.envelope.epoch} < minEpoch ${params.minEpoch}`,
      );
    }
  }
  const salt = strictBase64ToBytes(params.envelope.salt_b64, 32, "ciphertext_v1.salt_b64");
  const iv = strictBase64ToBytes(params.envelope.iv_b64, 12, "ciphertext_v1.iv_b64");
  const ct = strictBase64ToBytes(params.envelope.ct_b64, undefined, "ciphertext_v1.ct_b64");
  if (ct.length < 16) {
    throw new Error("ciphertext_v1.ct_b64 must include at least a 16-byte AEAD authentication tag");
  }
  const aad = canonicalCiphertextAad(
    params.netId,
    params.scope,
    params.envelope.epoch,
    params.senderCaip10,
    params.itemKind,
    params.itemId,
    params.envelope.aad_version,
  );
  const sigMsg = ciphertextSenderSigMessage(aad, params.envelope);
  if (!verifyCaip10Signature(params.senderCaip10, sigMsg, params.envelope.sender_sig)) {
    throw new Error("Invalid sender_sig on e2ee_v1 envelope");
  }
  const msgKey = hkdf(
    sha256,
    rawKey32,
    salt,
    concatBytes(encoder.encode("swarm:pnet:msgkey:v1|"), aad),
    32,
  );
  const ptBytes = await aesGcmDecrypt(msgKey, iv, ct, aad);
  const raw = decoder.decode(ptBytes);
  return params.sanitize === false ? raw : sanitizeUntrustedText(raw, true);
}
