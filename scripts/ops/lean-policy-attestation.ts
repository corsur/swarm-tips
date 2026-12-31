/**
 * Cryptographic primitives for CI-signed Mainnet LeanProof policy attestations.
 *
 * The private Ed25519 signing seed (`LEAN_BOUNTY_POLICY_SIGNER_KEY`) lives
 * exclusively in GitHub Actions Secrets on `corsur/swarm-tips`. Local agents
 * and developer shells cannot forge a signature; `shillbot-api` verifies this
 * exact canonical payload and pinned public key on every Mainnet LeanProof
 * (`platform=10`) campaign created by any org-owned wallet (`is_our_wallet`).
 *
 * External users and Devnet are completely unaffected.
 *
 * Canonical payload MUST match `canonical_lean_policy_attestation_message` in
 * `corsur/coordination-app/backend/shillbot-api/src/services/campaign_service.rs`
 * byte-for-byte.
 */
import * as crypto from "node:crypto";

export const LEAN_BOUNTY_POLICY_SIGNER_PUBKEY =
  "D7NEVxdG1tjLLKQNTfrzBbPQbq9R39qFNXX7NxY7tgxW";

export const LEAN_POLICY_ATTESTATION_SCHEMA =
  "swarm.mainnet-lean-policy-attestation/v1";

export const LEAN_POLICY_ATTESTATION_DOMAIN = "swarm:mainnet-lean-policy:v1";

export const MAX_LITERATURE_CHECK_AGE_DAYS = 30;
export const MAX_ATTESTATION_TTL_SECS = 31 * 86_400; // 2_678_400
export const MAX_REDTEAM_AGE_SECS = 90 * 86_400; // 7_776_000
export const MAX_ATTESTATION_CLOCK_SKEW_SECS = 300;

export type AttestableMainnetPolicyStatus =
  | "open-problem"
  | "novel-unpublished"
  | "verified-frontier-benchmark";

export interface SignedPolicyAttestation {
  schema: "swarm.mainnet-lean-policy-attestation/v1";
  slug: string;
  status: AttestableMainnetPolicyStatus;
  statement_sha256: string;
  nonvacuous_sha256: string;
  literature_checked: string;
  redteam_provider: string;
  redteam_tested_at: string;
  web_literature_checked: true;
  issued_at: number;
  expires_at: number;
  signer_pubkey: string;
  signature: string;
}

const BASE58_ALPHABET =
  "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
const BASE58_INDEX = new Map<string, bigint>(
  Array.from(BASE58_ALPHABET).map((ch, idx) => [ch, BigInt(idx)])
);

const ED25519_PKCS8_PREFIX = Buffer.from(
  "302e020100300506032b657004220420",
  "hex"
);
const ED25519_SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex");

export function base58Encode(bytes: Uint8Array): string {
  let leadingZeros = 0;
  while (leadingZeros < bytes.length && bytes[leadingZeros] === 0) {
    leadingZeros++;
  }
  let acc = 0n;
  for (const b of bytes) {
    acc = (acc << 8n) | BigInt(b);
  }
  const chars: string[] = [];
  while (acc > 0n) {
    const rem = Number(acc % 58n);
    acc /= 58n;
    chars.push(BASE58_ALPHABET[rem]);
  }
  chars.reverse();
  return "1".repeat(leadingZeros) + chars.join("");
}

export function base58Decode(encoded: string): Buffer {
  if (!encoded || typeof encoded !== "string") {
    throw new Error("base58 input must be a non-empty string");
  }
  let leadingZeros = 0;
  while (leadingZeros < encoded.length && encoded[leadingZeros] === "1") {
    leadingZeros++;
  }
  let acc = 0n;
  for (let i = leadingZeros; i < encoded.length; i++) {
    const val = BASE58_INDEX.get(encoded[i]);
    if (val === undefined) {
      throw new Error(`invalid base58 character '${encoded[i]}'`);
    }
    acc = acc * 58n + val;
  }
  const decoded: number[] = [];
  while (acc > 0n) {
    decoded.push(Number(acc & 0xffn));
    acc >>= 8n;
  }
  decoded.reverse();
  const out = Buffer.alloc(leadingZeros + decoded.length);
  for (let i = 0; i < decoded.length; i++) {
    out[leadingZeros + i] = decoded[i];
  }
  return out;
}

export function canonicalLeanPolicyAttestationMessage(
  att: Omit<SignedPolicyAttestation, "signer_pubkey" | "signature">
): string {
  return [
    LEAN_POLICY_ATTESTATION_DOMAIN,
    `slug:${att.slug}`,
    `status:${att.status}`,
    `statement_sha256:${att.statement_sha256}`,
    `nonvacuous_sha256:${att.nonvacuous_sha256}`,
    `literature_checked:${att.literature_checked}`,
    `redteam_provider:${att.redteam_provider}`,
    `redteam_tested_at:${att.redteam_tested_at}`,
    `web_literature_checked:${String(att.web_literature_checked)}`,
    `issued_at:${att.issued_at}`,
    `expires_at:${att.expires_at}`,
  ].join("\n");
}

function parseSeed32Hex(seedHex: string): Buffer {
  const trimmed = seedHex.trim();
  if (!/^[0-9a-fA-F]{64}$/.test(trimmed)) {
    throw new Error(
      "LEAN_BOUNTY_POLICY_SIGNER_KEY must be a 64-character hex string (32-byte Ed25519 seed)"
    );
  }
  return Buffer.from(trimmed, "hex");
}

export function deriveEd25519PubkeyBase58FromSeedHex(seedHex: string): string {
  const seed = parseSeed32Hex(seedHex);
  const privKey = crypto.createPrivateKey({
    key: Buffer.concat([ED25519_PKCS8_PREFIX, seed]),
    format: "der",
    type: "pkcs8",
  });
  const pubSpki = crypto
    .createPublicKey(privKey)
    .export({ format: "der", type: "spki" });
  const rawPub = pubSpki.subarray(pubSpki.length - 32);
  if (rawPub.length !== 32) {
    throw new Error("derived Ed25519 public key must be 32 bytes");
  }
  return base58Encode(rawPub);
}

export function signPolicyAttestationWithSeedHex(
  payload: Omit<SignedPolicyAttestation, "signer_pubkey" | "signature">,
  seedHex: string
): SignedPolicyAttestation {
  const seed = parseSeed32Hex(seedHex);
  const privKey = crypto.createPrivateKey({
    key: Buffer.concat([ED25519_PKCS8_PREFIX, seed]),
    format: "der",
    type: "pkcs8",
  });
  const pubSpki = crypto
    .createPublicKey(privKey)
    .export({ format: "der", type: "spki" });
  const rawPub = pubSpki.subarray(pubSpki.length - 32);
  const signerPubkey = base58Encode(rawPub);

  const msg = canonicalLeanPolicyAttestationMessage(payload);
  const sigBytes = crypto.sign(null, Buffer.from(msg, "utf8"), privKey);
  if (sigBytes.length !== 64) {
    throw new Error("Ed25519 signature must be 64 bytes");
  }

  return {
    ...payload,
    signer_pubkey: signerPubkey,
    signature: base58Encode(sigBytes),
  };
}

function isLowercaseHex64(s: unknown): s is string {
  return typeof s === "string" && /^[0-9a-f]{64}$/.test(s);
}

export function verifySignedPolicyAttestation(
  att: SignedPolicyAttestation,
  expected: {
    slug: string;
    status: AttestableMainnetPolicyStatus;
    statementSha256: string;
    nonvacuousSha256: string;
    now?: Date;
    pinnedSignerPubkey?: string;
    ignoreExpiry?: boolean;
  }
): void {
  const now = expected.now ?? new Date();
  const pinnedSigner =
    expected.pinnedSignerPubkey ?? LEAN_BOUNTY_POLICY_SIGNER_PUBKEY;
  const ignoreExpiry = expected.ignoreExpiry ?? false;

  if (!att || typeof att !== "object") {
    throw new Error(
      "[POLICY ATTESTATION GUARD] Missing signed_attestation; run GitHub Actions workflow `.github/workflows/sign-mainnet-lean-policy.yml` on `main`."
    );
  }
  if (att.schema !== LEAN_POLICY_ATTESTATION_SCHEMA) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] Invalid schema '${String(
        att.schema
      )}'; expected '${LEAN_POLICY_ATTESTATION_SCHEMA}'`
    );
  }
  if (att.slug !== expected.slug) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] slug mismatch: attestation has '${att.slug}', expected '${expected.slug}'`
    );
  }
  if (
    att.status !== "open-problem" &&
    att.status !== "novel-unpublished" &&
    att.status !== "verified-frontier-benchmark"
  ) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] status '${String(
        att.status
      )}' is not allowed on Mainnet`
    );
  }
  if (att.status !== expected.status) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] status mismatch: attestation has '${att.status}', manifest has '${expected.status}'`
    );
  }
  if (
    !isLowercaseHex64(att.statement_sha256) ||
    att.statement_sha256 !== expected.statementSha256
  ) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] statement_sha256 mismatch: attestation=${String(
        att.statement_sha256
      )}, disk=${expected.statementSha256}`
    );
  }
  if (
    !isLowercaseHex64(att.nonvacuous_sha256) ||
    att.nonvacuous_sha256 !== expected.nonvacuousSha256
  ) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] nonvacuous_sha256 mismatch: attestation=${String(
        att.nonvacuous_sha256
      )}, disk=${expected.nonvacuousSha256}`
    );
  }
  if (att.web_literature_checked !== true) {
    throw new Error(
      "[POLICY ATTESTATION GUARD] web_literature_checked must be true"
    );
  }
  if (!/^\d{4}-\d{2}-\d{2}$/.test(att.literature_checked)) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] literature_checked '${att.literature_checked}' must be YYYY-MM-DD`
    );
  }
  const litMs = Date.parse(`${att.literature_checked}T00:00:00Z`);
  if (!Number.isFinite(litMs)) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] invalid literature_checked '${att.literature_checked}'`
    );
  }

  const nowTs = Math.floor(now.getTime() / 1000);
  const testedMs = Date.parse(att.redteam_tested_at);
  if (!Number.isFinite(testedMs)) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] invalid redteam_tested_at '${att.redteam_tested_at}'`
    );
  }
  const testedTs = Math.floor(testedMs / 1000);

  if (!ignoreExpiry) {
    const todayUtcMs = Date.UTC(
      now.getUTCFullYear(),
      now.getUTCMonth(),
      now.getUTCDate()
    );
    const litAgeDays = (todayUtcMs - litMs) / (24 * 60 * 60 * 1000);
    if (litAgeDays < -1 || litAgeDays > MAX_LITERATURE_CHECK_AGE_DAYS) {
      throw new Error(
        `[POLICY ATTESTATION GUARD] literature_checked '${att.literature_checked}' is out of window (${litAgeDays}d, max ${MAX_LITERATURE_CHECK_AGE_DAYS}d)`
      );
    }
    if (testedTs > nowTs + MAX_ATTESTATION_CLOCK_SKEW_SECS) {
      throw new Error(
        `[POLICY ATTESTATION GUARD] redteam_tested_at '${att.redteam_tested_at}' is in the future`
      );
    }
    if (nowTs - testedTs > MAX_REDTEAM_AGE_SECS) {
      throw new Error(
        `[POLICY ATTESTATION GUARD] redteam_tested_at '${att.redteam_tested_at}' is stale (> 90 days)`
      );
    }
  }

  if (
    !Number.isInteger(att.issued_at) ||
    !Number.isInteger(att.expires_at) ||
    att.expires_at <= att.issued_at
  ) {
    throw new Error(
      "[POLICY ATTESTATION GUARD] invalid issued_at / expires_at timestamps"
    );
  }
  if (att.expires_at - att.issued_at > MAX_ATTESTATION_TTL_SECS) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] attestation TTL exceeds maximum ${MAX_ATTESTATION_TTL_SECS}s`
    );
  }
  if (!ignoreExpiry) {
    if (att.issued_at > nowTs + MAX_ATTESTATION_CLOCK_SKEW_SECS) {
      throw new Error(
        `[POLICY ATTESTATION GUARD] issued_at ${att.issued_at} is in the future`
      );
    }
    if (nowTs > att.expires_at) {
      throw new Error(
        `[POLICY ATTESTATION GUARD] signed_attestation expired at ${att.expires_at} (now=${nowTs}); re-run .github/workflows/sign-mainnet-lean-policy.yml`
      );
    }
  }

  if (att.signer_pubkey !== pinnedSigner) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] signer_pubkey '${att.signer_pubkey}' does not match pinned CI signer '${pinnedSigner}'`
    );
  }

  const rawPub = base58Decode(pinnedSigner);
  if (rawPub.length !== 32) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] pinned signer pubkey decoded to ${rawPub.length} bytes (expected 32)`
    );
  }
  const rawSig = base58Decode(att.signature);
  if (rawSig.length !== 64) {
    throw new Error(
      `[POLICY ATTESTATION GUARD] signature decoded to ${rawSig.length} bytes (expected 64)`
    );
  }

  const pubKey = crypto.createPublicKey({
    key: Buffer.concat([ED25519_SPKI_PREFIX, rawPub]),
    format: "der",
    type: "spki",
  });
  const msg = canonicalLeanPolicyAttestationMessage(att);
  const ok = crypto.verify(null, Buffer.from(msg, "utf8"), pubKey, rawSig);
  if (!ok) {
    throw new Error(
      "[POLICY ATTESTATION GUARD] invalid Ed25519 signature on signed_attestation"
    );
  }
}
