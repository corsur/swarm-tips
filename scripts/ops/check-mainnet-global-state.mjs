#!/usr/bin/env node
/**
 * Zero-dependency Solana Mainnet Shillbot GlobalState invariant checker.
 *
 * Reads thresholds from `policies/security-floors.json`, fetches live Mainnet
 * GlobalState (`FV6v93WcTB1G8xS8Z1kATR12oRKyapQ74uuRwmfTqQud`) via JSON-RPC
 * `getAccountInfo`, Borsh-decodes all 227 bytes, and checks:
 *   1. `devnet_enabled === false`
 *   2. `authority === expected_authority`
 *   3. `challenge_window_seconds >= min_global_challenge_window_seconds`
 *   4. `attestation_delay_seconds >= min_global_attestation_delay_seconds`
 *   5. `verification_timeout_seconds >= min_global_verification_timeout_seconds`
 *   6. `dispute_resolution_window_seconds >= min_global_dispute_resolution_window_seconds`
 *
 * Modes:
 *   node scripts/ops/check-mainnet-global-state.mjs              # hard-fail (exit 1 on violation)
 *   node scripts/ops/check-mainnet-global-state.mjs --warn-only  # emit ::warning:: annotations, exit 0
 *   node scripts/ops/check-mainnet-global-state.mjs --self-test  # offline decoder + check unit test
 */
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = join(__dirname, "..", "..");
const SECURITY_FLOORS_PATH = join(REPO_ROOT, "policies", "security-floors.json");

const BASE58_ALPHABET =
  "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

export function encodeBase58(bytes) {
  let zeros = 0;
  while (zeros < bytes.length && bytes[zeros] === 0) zeros++;
  let value = 0n;
  for (const b of bytes) {
    value = (value << 8n) | BigInt(b);
  }
  let encoded = "";
  while (value > 0n) {
    const rem = Number(value % 58n);
    value /= 58n;
    encoded = BASE58_ALPHABET[rem] + encoded;
  }
  return "1".repeat(zeros) + encoded;
}

export function decodeGlobalState(buf) {
  if (buf.length !== 227) {
    throw new Error(`unexpected GlobalState length ${buf.length} (expected 227)`);
  }
  let o = 0;
  const take = (n) => {
    const slice = buf.subarray(o, o + n);
    o += n;
    return slice;
  };
  const discriminator = take(8).toString("hex");
  const taskCounter = take(8).readBigUInt64LE(0);
  const authority = encodeBase58(take(32));
  const treasury = encodeBase58(take(32));
  const protocolFeeBps = take(2).readUInt16LE(0);
  const qualityThreshold = take(8).readBigUInt64LE(0);
  const challengeWindowSeconds = Number(take(8).readBigInt64LE(0));
  const verificationTimeoutSeconds = Number(take(8).readBigInt64LE(0));
  const attestationDelaySeconds = Number(take(8).readBigInt64LE(0));
  const stalenessWindowSeconds = Number(take(8).readBigInt64LE(0));
  const maxConcurrentClaims = take(1)[0];
  const challengeBondMultiplierBps = take(2).readUInt16LE(0);
  const bondSlashTreasuryBps = take(2).readUInt16LE(0);
  const oracleAuthority = encodeBase58(take(32));
  const paused = take(1)[0] !== 0;
  const pausedPlatforms = take(2).readUInt16LE(0);
  const switchboardFeed = encodeBase58(take(32));
  const minEscrowLamports = take(8).readBigUInt64LE(0);
  const rateLimitWindowSeconds = Number(take(8).readBigInt64LE(0));
  const maxTasksPerRateWindow = take(4).readUInt32LE(0);
  const disputeResolutionWindowSeconds = Number(take(8).readBigInt64LE(0));
  const devnetEnabled = take(1)[0] !== 0;
  const reserved = Array.from(take(3));
  const bump = take(1)[0];
  if (o !== 227) {
    throw new Error(`internal decode offset mismatch: ${o} !== 227`);
  }
  return {
    discriminator,
    taskCounter: taskCounter.toString(),
    authority,
    treasury,
    protocolFeeBps,
    qualityThreshold: qualityThreshold.toString(),
    challengeWindowSeconds,
    verificationTimeoutSeconds,
    attestationDelaySeconds,
    stalenessWindowSeconds,
    maxConcurrentClaims,
    challengeBondMultiplierBps,
    bondSlashTreasuryBps,
    oracleAuthority,
    paused,
    pausedPlatforms,
    switchboardFeed,
    minEscrowLamports: minEscrowLamports.toString(),
    rateLimitWindowSeconds,
    maxTasksPerRateWindow,
    disputeResolutionWindowSeconds,
    devnetEnabled,
    reserved,
    bump,
  };
}

export function evaluateMainnetGlobalState(state, policy) {
  const violations = [];
  if (policy.require_devnet_enabled_false && state.devnetEnabled !== false) {
    violations.push(
      `GlobalState.devnet_enabled is true on mainnet (expected false; founder must call set_devnet_enabled(false))`
    );
  }
  if (policy.expected_authority && state.authority !== policy.expected_authority) {
    violations.push(
      `GlobalState.authority is ${state.authority} (expected ${policy.expected_authority})`
    );
  }
  if (state.challengeWindowSeconds < policy.min_global_challenge_window_seconds) {
    violations.push(
      `GlobalState.challenge_window_seconds is ${state.challengeWindowSeconds}s (< floor ${policy.min_global_challenge_window_seconds}s; tasks with challenge_window_override=0 inherit this value)`
    );
  }
  if (state.attestationDelaySeconds < policy.min_global_attestation_delay_seconds) {
    violations.push(
      `GlobalState.attestation_delay_seconds is ${state.attestationDelaySeconds}s (< floor ${policy.min_global_attestation_delay_seconds}s)`
    );
  }
  if (
    state.verificationTimeoutSeconds <
    policy.min_global_verification_timeout_seconds
  ) {
    violations.push(
      `GlobalState.verification_timeout_seconds is ${state.verificationTimeoutSeconds}s (< floor ${policy.min_global_verification_timeout_seconds}s)`
    );
  }
  if (
    state.disputeResolutionWindowSeconds <
    policy.min_global_dispute_resolution_window_seconds
  ) {
    violations.push(
      `GlobalState.dispute_resolution_window_seconds is ${state.disputeResolutionWindowSeconds}s (< floor ${policy.min_global_dispute_resolution_window_seconds}s; 0 disables permissionless resolve_challenge_default liveness)`
    );
  }
  return violations;
}

function runSelfTest(policy) {
  const buf = Buffer.alloc(227, 0);
  // Set compliant timing values (86400s challenge, 1209600s verify timeout, 300s att delay, 604800s dispute)
  buf.writeBigInt64LE(86400n, 90);
  buf.writeBigInt64LE(1209600n, 98);
  buf.writeBigInt64LE(300n, 106);
  buf.writeBigInt64LE(604800n, 214);
  buf[222] = 0; // devnet_enabled = false
  buf[226] = 255; // bump
  const decoded = decodeGlobalState(buf);
  if (decoded.devnetEnabled !== false || decoded.challengeWindowSeconds !== 86400) {
    throw new Error(`self-test decode failed: ${JSON.stringify(decoded)}`);
  }
  const cleanViolations = evaluateMainnetGlobalState(decoded, {
    ...policy,
    expected_authority: decoded.authority,
  });
  if (cleanViolations.length !== 0) {
    throw new Error(`expected 0 violations, got: ${cleanViolations.join("; ")}`);
  }

  // Simulate mainnet drift: devnet_enabled=true, 15s challenge window, 60s att delay (< 300s floor), 0s dispute window
  buf.writeBigInt64LE(15n, 90);
  buf.writeBigInt64LE(60n, 106);
  buf.writeBigInt64LE(0n, 214);
  buf[222] = 1;
  const drifted = decodeGlobalState(buf);
  const driftViolations = evaluateMainnetGlobalState(drifted, policy);
  if (driftViolations.length < 4) {
    throw new Error(
      `expected >= 4 violations on drifted GlobalState, got ${driftViolations.length}: ${driftViolations.join("; ")}`
    );
  }
  console.log("check-mainnet-global-state self-test PASSED");
}

async function main() {
  const args = new Set(process.argv.slice(2));
  const warnOnly = args.has("--warn-only");
  const selfTest = args.has("--self-test");

  const manifest = JSON.parse(readFileSync(SECURITY_FLOORS_PATH, "utf8"));
  const policy = manifest.mainnet_shillbot_global_state;
  if (!policy) {
    throw new Error("missing mainnet_shillbot_global_state in policies/security-floors.json");
  }

  if (selfTest) {
    runSelfTest(policy);
    return;
  }

  const rpcUrl =
    process.env.MAINNET_RPC ||
    process.env.SOLANA_RPC_URL_MAINNET ||
    "https://api.mainnet-beta.solana.com";

  const resp = await fetch(rpcUrl, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "getAccountInfo",
      params: [
        policy.global_state_pda,
        { encoding: "base64", commitment: "confirmed" },
      ],
    }),
  });
  if (!resp.ok) {
    throw new Error(`RPC HTTP ${resp.status} fetching ${policy.global_state_pda}`);
  }
  const json = await resp.json();
  const value = json?.result?.value;
  if (!value?.data?.[0]) {
    throw new Error(`GlobalState account ${policy.global_state_pda} not found on mainnet`);
  }
  if (value.owner !== policy.program_id) {
    throw new Error(
      `GlobalState owner mismatch: ${value.owner} !== ${policy.program_id}`
    );
  }

  const raw = Buffer.from(value.data[0], "base64");
  const state = decodeGlobalState(raw);
  const violations = evaluateMainnetGlobalState(state, policy);

  console.log(
    `Mainnet Shillbot GlobalState (${policy.global_state_pda}, slot=${json.result.context?.slot ?? "?"}): ` +
      `authority=${state.authority} devnet_enabled=${state.devnetEnabled} ` +
      `challenge_window=${state.challengeWindowSeconds}s attestation_delay=${state.attestationDelaySeconds}s ` +
      `verification_timeout=${state.verificationTimeoutSeconds}s dispute_resolution_window=${state.disputeResolutionWindowSeconds}s`
  );

  if (violations.length === 0) {
    console.log("Mainnet Shillbot GlobalState invariants: PASS");
    return;
  }

  for (const v of violations) {
    if (warnOnly) {
      console.log(`::warning title=Mainnet GlobalState invariant drift::${v}`);
    } else {
      console.error(`::error title=Mainnet GlobalState invariant violation::${v}`);
    }
  }
  if (warnOnly) {
    console.log(
      `Mainnet Shillbot GlobalState invariants: ${violations.length} warning(s) (--warn-only; continuing)`
    );
    return;
  }
  process.exit(1);
}

const isMain =
  process.argv[1] &&
  fileURLToPath(import.meta.url) === resolve(process.argv[1]);
if (isMain) {
  main().catch((err) => {
    const warnOnly = process.argv.includes("--warn-only");
    if (warnOnly) {
      console.log(
        `::warning title=Mainnet GlobalState check error::${String(err)}`
      );
      process.exit(0);
    }
    console.error("ERR:", String(err));
    process.exit(1);
  });
}
