/**
 * CI-only signer for Mainnet LeanProof policy attestations.
 *
 * Reads the dedicated Ed25519 signing seed from `process.env.LEAN_BOUNTY_POLICY_SIGNER_KEY`
 * (stored exclusively in `corsur/swarm-tips` GitHub Actions Secrets — never on disk
 * or in local developer/agent shells), re-verifies every Mainnet guardrail:
 *   1. Full `mainnet-policy.json` coverage + `open-problem` / `novel-unpublished` status
 *   2. Exact disk `statement_sha256` parity + fresh `literature_checked` (<= 30d)
 *   3. Machine-checked `.nonvacuous.lean` witness compilation (zero `sorry`/axioms)
 *   4. Fresh web-literature-checked adversarial red-team attestation
 *   5. Live Mainnet settled-duplicate check (`GET /proofs?network=mainnet`)
 *
 * Then mints a `SignedPolicyAttestation` bound to exact `statement_sha256` and
 * `nonvacuous_sha256` that `shillbot-api` cryptographically verifies on every
 * org-wallet `POST /campaigns?network=mainnet` (`platform == 10`).
 *
 * Usage (in `.github/workflows/sign-mainnet-lean-policy.yml` on `refs/heads/main`):
 *   npx tsx scripts/e2e/sign-mainnet-policy.ts --task=<slug> [--ttl-days=30] [--write] [--out=/tmp/att.json]
 */
import * as fs from "node:fs";
import * as path from "node:path";
import {
  assertMainnetEntryAllowed,
  assertMainnetPolicyCoverage,
  assertNotPreviouslySettled,
  CATALOG_DIR,
  CatalogEntry,
  DEFAULT_MAINNET_POLICY_PATH,
  fetchSettledMainnetIndex,
  loadCatalog,
  loadMainnetPolicy,
  loadProofRegistry,
  MainnetPolicyEntry,
  MainnetPolicyManifest,
  RedTeamAttestation,
  REQUIRED_REDTEAM_ATTACKS,
  sha256Hex,
  verifyNonVacuousWitness,
} from "./seed-lean-catalog";
import {
  deriveEd25519PubkeyBase58FromSeedHex,
  LEAN_BOUNTY_POLICY_SIGNER_PUBKEY,
  LEAN_POLICY_ATTESTATION_SCHEMA,
  MAX_ATTESTATION_TTL_SECS,
  SignedPolicyAttestation,
  signPolicyAttestationWithSeedHex,
  verifySignedPolicyAttestation,
} from "./lean-policy-attestation";

export const REQUIRED_DISTINCT_REDTEAM_PROVIDERS = 2;

export function selectLatestValidRedteamAttestation(
  pol: MainnetPolicyEntry,
  statementSha256: string,
  now: Date,
  maxRedteamAgeDays: number
): RedTeamAttestation {
  const list = Array.isArray(pol.redteam)
    ? pol.redteam
    : pol.redteam
    ? [pol.redteam]
    : [];
  const minIters = pol.status === "novel-unpublished" ? 10 : 3;
  const valid = list.filter((att) => {
    if (!att || att.passed !== true) return false;
    if (att.web_literature_checked !== true) return false;
    if (att.statement_sha256 !== statementSha256) return false;
    if (!["xai", "antigravity", "gemini", "openai"].includes(att.provider)) {
      return false;
    }
    if (!Number.isInteger(att.iterations) || att.iterations < minIters) {
      return false;
    }
    const attackSet = new Set(att.attacks ?? []);
    if (!REQUIRED_REDTEAM_ATTACKS.every((a) => attackSet.has(a))) return false;
    const ms = Date.parse(att.tested_at);
    if (!Number.isFinite(ms)) return false;
    const ageDays = (now.getTime() - ms) / (24 * 60 * 60 * 1000);
    return ageDays >= -1 && ageDays <= maxRedteamAgeDays;
  });

  if (valid.length === 0) {
    throw new Error(
      `[SIGNER GUARD] No valid web-literature-checked red-team attestation found for sha256=${statementSha256}`
    );
  }

  // Require independent dual-family adversarial review (>= 2 distinct providers)
  // for all open-problem and novel-unpublished Mainnet bounties so no single
  // model family can rubber-stamp its own statement before SOL is escrowed.
  if (pol.status !== "verified-frontier-benchmark") {
    const distinctProviders = new Set(valid.map((att) => att.provider));
    if (distinctProviders.size < REQUIRED_DISTINCT_REDTEAM_PROVIDERS) {
      throw new Error(
        `[SIGNER GUARD] Dual-family adversarial review required for '${
          pol.status
        }' (sha256=${statementSha256}): found ${
          distinctProviders.size
        } distinct provider(s) [${[...distinctProviders].join(
          ", "
        )}], need >= ${REQUIRED_DISTINCT_REDTEAM_PROVIDERS} (e.g. antigravity + xai)`
      );
    }
  }

  valid.sort((a, b) => Date.parse(b.tested_at) - Date.parse(a.tested_at));
  return valid[0];
}

export function signMainnetPolicyEntry(
  entry: CatalogEntry,
  policy: MainnetPolicyManifest,
  seedHex: string,
  opts: {
    now?: Date;
    ttlDays?: number;
    catalogDir?: string;
    pinnedSignerPubkey?: string;
  } = {}
): SignedPolicyAttestation {
  const now = opts.now ?? new Date();
  const ttlDays = opts.ttlDays ?? 30;
  const catalogDir = opts.catalogDir ?? CATALOG_DIR;
  const pinnedSignerPubkey =
    opts.pinnedSignerPubkey ?? LEAN_BOUNTY_POLICY_SIGNER_PUBKEY;

  if (!Number.isInteger(ttlDays) || ttlDays < 1 || ttlDays > 30) {
    throw new Error(
      `[SIGNER GUARD] --ttl-days must be an integer in 1..=30, got ${ttlDays}`
    );
  }

  const derivedPubkey = deriveEd25519PubkeyBase58FromSeedHex(seedHex);
  if (derivedPubkey !== pinnedSignerPubkey) {
    throw new Error(
      `[SIGNER GUARD] LEAN_BOUNTY_POLICY_SIGNER_KEY derives pubkey '${derivedPubkey}', which does NOT match pinned pubkey '${pinnedSignerPubkey}'`
    );
  }

  // Strip any previous (possibly expired) signed_attestation before validating
  // the underlying guardrails so CI can cleanly re-sign after expiry.
  const existing = policy.entries[entry.name];
  const policyForValidation: MainnetPolicyManifest = {
    ...policy,
    entries: {
      ...policy.entries,
      ...(existing
        ? {
            [entry.name]: {
              ...existing,
              signed_attestation: undefined,
            },
          }
        : {}),
    },
  };

  const pol = assertMainnetEntryAllowed(entry, policyForValidation, {
    now,
    requireRedteam: true,
    requireSignedAttestation: false,
    allowVerifiedFrontierBenchmark:
      existing?.status === "verified-frontier-benchmark",
    catalogDir,
  });

  if (
    pol.status !== "open-problem" &&
    pol.status !== "novel-unpublished" &&
    pol.status !== "verified-frontier-benchmark"
  ) {
    throw new Error(
      `[SIGNER GUARD] Refusing to sign status '${pol.status}' for '${entry.name}'`
    );
  }
  if (!pol.literature_checked || !pol.nonvacuous_witness) {
    throw new Error(
      `[SIGNER GUARD] Missing literature_checked or nonvacuous_witness for '${entry.name}'`
    );
  }

  const statementSha = sha256Hex(entry.statement);
  const witnessAbs = path.join(catalogDir, pol.nonvacuous_witness);
  const nonvacuousSha = sha256Hex(fs.readFileSync(witnessAbs, "utf8"));

  const redteam = selectLatestValidRedteamAttestation(
    pol,
    statementSha,
    now,
    policy.max_redteam_age_days || 90
  );

  const issuedAt = Math.floor(now.getTime() / 1000);
  const ttlSecs = ttlDays * 86_400;
  if (ttlSecs > MAX_ATTESTATION_TTL_SECS) {
    throw new Error(`[SIGNER GUARD] TTL ${ttlSecs}s exceeds max`);
  }
  const expiresAt = issuedAt + ttlSecs;

  const signed = signPolicyAttestationWithSeedHex(
    {
      schema: LEAN_POLICY_ATTESTATION_SCHEMA,
      slug: entry.name,
      status: pol.status,
      statement_sha256: statementSha,
      nonvacuous_sha256: nonvacuousSha,
      literature_checked: pol.literature_checked,
      redteam_provider: redteam.provider,
      redteam_tested_at: redteam.tested_at,
      web_literature_checked: true,
      issued_at: issuedAt,
      expires_at: expiresAt,
    },
    seedHex
  );

  // Self-verify immediately so we never emit an unverifiable payload.
  verifySignedPolicyAttestation(signed, {
    slug: entry.name,
    status: pol.status,
    statementSha256: statementSha,
    nonvacuousSha256: nonvacuousSha,
    now,
    pinnedSignerPubkey,
  });

  return signed;
}

function parseArg(prefix: string, argv: string[]): string | undefined {
  const found = argv.find((a) => a.startsWith(prefix));
  return found ? found.slice(prefix.length).trim() : undefined;
}

async function main(): Promise<void> {
  const argv = process.argv.slice(2);
  const slug = parseArg("--task=", argv);
  if (!slug) {
    throw new Error(
      "Usage: npx tsx scripts/e2e/sign-mainnet-policy.ts --task=<slug> [--ttl-days=30] [--write] [--out=<path>]"
    );
  }
  const ttlRaw = parseArg("--ttl-days=", argv);
  const ttlDays = ttlRaw ? Number(ttlRaw) : 30;
  const shouldWrite = argv.includes("--write");
  const outPath = parseArg("--out=", argv);
  const nonvacuousVerifiedByIsolatedJob = argv.includes(
    "--nonvacuous-verified-by-isolated-job"
  );

  const seedHex = process.env.LEAN_BOUNTY_POLICY_SIGNER_KEY?.trim() ?? "";
  if (!seedHex) {
    throw new Error(
      "[SIGNER GUARD] LEAN_BOUNTY_POLICY_SIGNER_KEY env var is missing. Signing must run in GitHub Actions workflow `.github/workflows/sign-mainnet-lean-policy.yml` on `main`."
    );
  }

  const openEntries = loadCatalog(false);
  const policy = loadMainnetPolicy();
  const registry = loadProofRegistry();

  assertMainnetPolicyCoverage(openEntries, policy);

  const entry = openEntries.find((e) => e.name === slug);
  if (!entry) {
    throw new Error(
      `[SIGNER GUARD] Catalog slug '${slug}' not found under tests/fixtures/lean/catalog/open/`
    );
  }

  const settledIndex = await fetchSettledMainnetIndex("mainnet");
  assertNotPreviouslySettled(entry, settledIndex, registry);

  const polEntry = policy.entries[slug];
  if (!polEntry) {
    throw new Error(
      `[SIGNER GUARD] Missing entry '${slug}' in mainnet-policy.json`
    );
  }
  verifyNonVacuousWitness(entry, polEntry, {
    strictFvEnv: !nonvacuousVerifiedByIsolatedJob,
    skipCompile: nonvacuousVerifiedByIsolatedJob,
  });

  const signed = signMainnetPolicyEntry(entry, policy, seedHex, {
    ttlDays,
  });

  if (outPath) {
    fs.writeFileSync(outPath, `${JSON.stringify(signed, null, 2)}\n`, "utf8");
    console.log(`Wrote signed attestation JSON to ${outPath}`);
  }

  if (shouldWrite) {
    policy.entries[slug].signed_attestation = signed;
    fs.writeFileSync(
      DEFAULT_MAINNET_POLICY_PATH,
      `${JSON.stringify(policy, null, 2)}\n`,
      "utf8"
    );
    console.log(
      `Updated ${DEFAULT_MAINNET_POLICY_PATH} with signed_attestation for '${slug}'`
    );
  }

  console.log(
    `[SIGNED PASS] slug=${signed.slug} status=${signed.status} statement_sha256=${signed.statement_sha256} nonvacuous_sha256=${signed.nonvacuous_sha256} signer=${signed.signer_pubkey} expires_at=${signed.expires_at}`
  );
}

const isDirectRun =
  process.argv[1]?.endsWith("sign-mainnet-policy.ts") ||
  process.argv[1]?.endsWith("sign-mainnet-policy");

if (isDirectRun) {
  main().catch((err) => {
    console.error(err);
    process.exit(1);
  });
}
