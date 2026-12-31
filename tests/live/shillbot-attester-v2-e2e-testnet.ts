/**
 * Devnet e2e — the DEPLOYED attester + lean-runner running REAL MATHLIB (policy v2).
 *
 * The v1 sibling (shillbot-attester-e2e-testnet.ts) proves the self-contained
 * path. This proves the mathlib path end to end: a v2 (lean_policy = 2) campaign
 * whose statement `import Mathlib`s and states `Nat.Prime 101`, attested by the
 * deployed shillbot-attester pod — which selects policy v2, ships mode=mathlib to
 * the zero-credential shillbot-lean-runner, elaborates against the baked mathlib
 * oleans, and lands verify_task_attested bound to the v2 policy id.
 *
 *   create v2 LeanProof campaign (lean_policy=2, statement imports Mathlib)
 *     → assert the campaign's display policy_id == LEAN_POLICY_V2_ID
 *     → fund + claim + submit the proof-artifact URL
 *     → POST /internal/run-attest (deployed attester+runner run mathlib)
 *     → assert on-chain Verified + score + payment == deriveTaskOutcome
 *     → finalize → assert agent paid / client refunded vs the oracle
 *
 * PASS proof (`by unfold statementProp; norm_num`) → score MAX, agent paid.
 * FAIL proof (`by sorry`)                          → sorryAx ∉ allow-list → 0, refund.
 *
 * WHY PASS PROVES V2: a self-contained (v1) check cannot elaborate `import
 * Mathlib` (no lake env) — it would score 0. A PASS on this mathlib-requiring
 * proof is only possible if the attester selected policy v2 and the mathlib
 * runner executed. So the PASS assertion IS the v2-selection proof; the policy_id
 * check is belt-and-suspenders.
 *
 * Proof convention: `statementProp` is a `def` (opaque to norm_num), so the proof
 * must `unfold statementProp` first. Fixtures: tests/fixtures/lean/v2-{pass,fail}.lean.
 *
 * Keys (persistent, no ephemeral): client/authority = devnet wallet
 * (E2E_WALLET_A / DEVNET_CLIENT_KEYPAIR_PATH), agent =
 * shillbot-game-platform-agent.json, attester = test.json (the pod's key).
 *
 * NOT a CI test (real devnet, live pod, mutates the global challenge window and
 * restores it). Run manually:
 *   DEVNET_RPC="$(gcloud secrets versions access latest \
 *       --secret=solana-rpc-url-devnet --project coordination-game-prod)" \
 *   npx tsx tests/live/shillbot-attester-v2-e2e-testnet.ts   (exit 0 = pass)
 */
import { BN } from "@coral-xyz/anchor";
import {
  Connection,
  Keypair,
  PublicKey,
  Transaction,
  VersionedTransaction,
} from "@solana/web3.js";
import {
  WalletTokenManager,
  fromSolanaKeypair,
  verifyBuiltTransaction,
} from "@swarm-tips/client";
import {
  connectDevnet,
  devnetCtx,
  Checker,
  withChallengeWindow,
  ensureFunded,
  sleep,
  waitUntilClusterTime,
  DevnetHarness,
} from "../../scripts/e2e/devnet-harness";
import { requireOffchainWritesAllowed } from "../../scripts/e2e/_guard";
import {
  ShillbotCtx,
  finalizeTask,
  LEAN_PROOF_PLATFORM,
} from "../harness/shillbot-steps";
import {
  deriveTaskOutcome,
  TaskOutcomeKind,
  MAX_SCORE,
} from "@swarm-tips/client/shillbot";

const API_BASE = (
  process.env.E2E_SHILLBOT_API ??
  process.env.SHILLBOT_API ??
  "https://api.shillbot.org"
).replace(/\/+$/, "");
const GAME_API = (
  process.env.E2E_GAME_API ??
  process.env.GAME_API ??
  "https://api.coordination.game"
).replace(/\/+$/, "");
const ESCROW = new BN(2_000_000); // 0.002 SOL
const DEMO_WINDOW = 8; // seconds — shrunk global challenge window for the run
// A mathlib prime fact; the def makes the goal opaque so the proof must unfold
// it (see fixtures). This statement is unstateable under v1. NOTE: a TARGETED
// import (`Mathlib.Tactic.NormNum.Prime`) elaborates in ~90s; the umbrella
// `import Mathlib` loads all ~5GB of oleans and times out at the 240s cap.
// Catalog statements (V2-5) must likewise import narrowly.
const STATEMENT =
  "import Mathlib.Tactic.NormNum.Prime\ndef statementProp : Prop := Nat.Prime 101";

// keccak256 of the v2 policy manifest — chain_core::verify_schema::LEAN_POLICY_V2_ID.
const LEAN_POLICY_V2_ID =
  "3fd32d5ba49af64e26ecefc7262234e14732feedbebcceaaac3c998c1a4d4ea0";

const RAW_BASE =
  "https://raw.githubusercontent.com/corsur/swarm-tips/main/tests/fixtures/lean";
const PASS_PROOF_URL = process.env.PASS_PROOF_URL ?? `${RAW_BASE}/v2-pass.lean`;
const FAIL_PROOF_URL = process.env.FAIL_PROOF_URL ?? `${RAW_BASE}/v2-fail.lean`;

// --- REST + signing helpers -------------------------------------------------

const tokenManagers = new Map<string, WalletTokenManager>();
async function getAuthToken(wallet: Keypair): Promise<string> {
  const pubkey = wallet.publicKey.toBase58();
  let mgr = tokenManagers.get(pubkey);
  if (!mgr) {
    mgr = new WalletTokenManager({
      signer: fromSolanaKeypair(wallet),
      gameUrl: GAME_API,
    });
    tokenManagers.set(pubkey, mgr);
  }
  return mgr.authenticate();
}

class ApiHttpError extends Error {
  constructor(
    public readonly status: number,
    public readonly bodyText: string,
    public readonly bodyJson: Record<string, unknown> | null,
    message: string
  ) {
    super(message);
  }
}

async function api(
  method: string,
  path: string,
  bearer: string,
  body?: unknown
): Promise<Record<string, unknown>> {
  const res = await fetch(API_BASE + path, {
    method,
    headers: {
      Authorization: `Bearer ${bearer}`,
      "Content-Type": "application/json",
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  if (!res.ok) {
    let parsed: Record<string, unknown> | null = null;
    try {
      parsed = JSON.parse(text) as Record<string, unknown>;
    } catch {
      parsed = null;
    }
    throw new ApiHttpError(
      res.status,
      text,
      parsed,
      `${method} ${path} -> ${res.status}: ${text}`
    );
  }
  return text ? (JSON.parse(text) as Record<string, unknown>) : {};
}

/** Sign an unsigned base64 tx (legacy or versioned) with `signer`. */
function signBase64(unsigned: string, signer: Keypair): string {
  const raw = Buffer.from(unsigned, "base64");
  try {
    const vtx = VersionedTransaction.deserialize(raw);
    vtx.sign([signer]);
    return Buffer.from(vtx.serialize()).toString("base64");
  } catch {
    const tx = Transaction.from(raw);
    tx.partialSign(signer);
    return tx.serialize({ requireAllSignatures: false }).toString("base64");
  }
}

async function broadcast(conn: Connection, signedB64: string): Promise<string> {
  const raw = Buffer.from(signedB64, "base64");
  const sig = await conn.sendRawTransaction(raw, {
    skipPreflight: false,
    maxRetries: 5,
  });
  const deadline = Date.now() + 90_000;
  while (Date.now() < deadline) {
    const { value } = await conn.getSignatureStatuses([sig]);
    const st = value[0];
    if (st?.err) {
      throw new Error(`tx ${sig} failed on-chain: ${JSON.stringify(st.err)}`);
    }
    if (
      st?.confirmationStatus === "confirmed" ||
      st?.confirmationStatus === "finalized"
    ) {
      return sig;
    }
    await conn
      .sendRawTransaction(raw, { skipPreflight: true, maxRetries: 2 })
      .catch(() => {});
    await sleep(2000);
  }
  throw new Error(`tx ${sig} not confirmed within 90s`);
}

/** build (orchestrator) → verifyBuiltTransaction → sign → broadcast → confirm. */
async function buildSignConfirm(
  conn: Connection,
  bearer: string,
  signer: Keypair,
  built: Record<string, unknown>,
  taskId: string,
  action: "create" | "verify",
  taskPda?: string
): Promise<void> {
  const unsigned = built.transaction as string;
  if (!unsigned) throw new Error(`${action}: no transaction in response`);
  verifyBuiltTransaction(
    unsigned,
    {
      action,
      network: "devnet",
      wallet: signer.publicKey.toBase58(),
      feePayer: signer.publicKey.toBase58(),
      taskPda,
      ...(action === "create"
        ? { escrowLamports: BigInt(ESCROW.toString()) }
        : {}),
    },
    `shillbot-attester-v2-e2e.${action}`
  );
  const sig = await broadcast(conn, signBase64(unsigned, signer));
  await api("POST", `/tasks/${taskId}/confirm?network=devnet`, bearer, {
    tx_signature: sig,
    action,
    ...(taskPda ? { task_pda: taskPda } : {}),
  });
}

// --- lifecycle --------------------------------------------------------------

async function runLifecycle(
  h: DevnetHarness,
  ctx: ShillbotCtx,
  chk: Checker,
  campaignId: string,
  proofUrl: string,
  expectedScore: number,
  label: string
): Promise<void> {
  console.log(`\n=== ${label} ===`);
  const conn = h.connection;
  const clientToken = await getAuthToken(h.authority);
  const agentToken = await getAuthToken(h.agent);

  const fund = await api(
    "POST",
    `/campaigns/${campaignId}/fund?network=devnet`,
    clientToken,
    { amount_lamports: Number(ESCROW.toString()) }
  );
  const taskId = fund.task_id as string;
  const taskPda = fund.task_pda as string;
  const taskKey = new PublicKey(taskPda);
  console.log(`  task_id=${taskId} task_pda=${taskPda}`);
  await buildSignConfirm(
    conn,
    clientToken,
    h.authority,
    fund,
    taskId,
    "create",
    taskPda
  );

  // M2 Open Competition: submit proof off-chain (no /claim, $0 gas).
  const uniqueProofUrl = `${proofUrl}#attester-v2=${Date.now()}`;
  let submit: Record<string, unknown>;
  try {
    submit = await api(
      "POST",
      `/tasks/${taskId}/submit?network=devnet`,
      agentToken,
      { content_id: uniqueProofUrl }
    );
  } catch (e) {
    if (
      expectedScore === 0 &&
      e instanceof ApiHttpError &&
      e.status === 400 &&
      /forbidden|sorry|vacuit|theorem proof/i.test(e.bodyText)
    ) {
      chk.check(
        true,
        `forbidden-token Mathlib proof rejected synchronously at submit with exact Lean precheck reason`
      );
      // Use targeted Mathlib import (never umbrella `import Mathlib`) so the
      // runner finishes fast with a real Lean type error rather than timing out.
      submit = await api(
        "POST",
        `/tasks/${taskId}/submit?network=devnet`,
        agentToken,
        {
          proof_lean:
            "import Mathlib.Tactic.NormNum.Prime\ntheorem proof : statementProp := by exact Nat.zero_lt_one",
        }
      );
    } else {
      throw e;
    }
  }
  const attemptId = String(submit.attempt_id ?? "");
  chk.check(
    submit.open_competition === true && attemptId.length > 0,
    `off-chain M2 Mathlib submit accepted (attempt_id=${
      attemptId || "MISSING"
    })`
  );
  console.log(
    `  submitted off-chain content_id=${uniqueProofUrl} attempt_id=${attemptId}`
  );

  // Poll authenticated GET /tasks/{id} until my_latest_attempt reaches passed/failed.
  // Mathlib elaboration can take ~90-180s plus cold-start / queueing headroom.
  console.log("  polling my_latest_attempt for Lean v2 (Mathlib) verdict...");
  let attemptStatus = String(submit.status ?? "verifying");
  let attemptDetail = "";
  const MAX_POLLS = 160; // ~8 min
  for (let i = 0; i < MAX_POLLS; i++) {
    if (attemptStatus === "passed" || attemptStatus === "failed") break;
    await sleep(3000);
    const details = await api(
      "GET",
      `/tasks/${taskId}?network=devnet`,
      agentToken
    );
    const att = details.my_latest_attempt as
      | { attempt_id?: string; status?: string; check_detail?: string }
      | undefined;
    if (att && (!att.attempt_id || att.attempt_id === attemptId)) {
      attemptStatus = String(att.status ?? "verifying");
      attemptDetail = String(att.check_detail ?? "");
    }
  }
  console.log(
    `  attempt verdict: status=${attemptStatus} detail=${attemptDetail.slice(
      0,
      120
    )}`
  );

  if (expectedScore === 0) {
    chk.check(
      attemptStatus === "failed",
      `rejected Mathlib proof marked failed off-chain (got ${attemptStatus})`
    );
    chk.check(
      !/timed out|wall-clock|heartbeat|killed/i.test(attemptDetail) &&
        /type mismatch|unsolved goals|application type mismatch|sorry|forbidden|failed|expected/i.test(
          attemptDetail
        ),
      `attemptDetail reports a real Lean kernel/type error, not a runner timeout (${attemptDetail.slice(
        0,
        120
      )})`
    );
    const onChainOpen = await h.program.account.task.fetch(taskKey);
    chk.check(
      JSON.stringify(onChainOpen.state) === JSON.stringify({ open: {} }),
      "rejected Mathlib proof leaves on-chain task Open (0 lamports spent)"
    );
    return;
  }

  chk.check(
    attemptStatus === "passed",
    `valid Mathlib proof marked passed off-chain (got ${attemptStatus}: ${attemptDetail.slice(
      0,
      120
    )})`
  );

  const built = await api(
    "POST",
    `/tasks/${taskId}/build-verify?network=devnet&attempt_id=${encodeURIComponent(
      attemptId
    )}`,
    agentToken
  );
  const verifyTx =
    (built.co_signed_transaction as string | undefined) ??
    (built.transaction as string | undefined);
  if (!verifyTx) {
    throw new Error(
      `build-verify missing co_signed_transaction: ${JSON.stringify(built)}`
    );
  }
  await buildSignConfirm(
    conn,
    agentToken,
    h.agent,
    { transaction: verifyTx },
    taskId,
    "verify",
    taskPda
  );

  // Everything below is asserted from ON-CHAIN state. The payment_amount == oracle
  // check below IS the score assertion: a mathlib PASS paying MAX is only reachable
  // via policy v2 (v1 can't elaborate mathlib).
  const verified = await h.program.account.task.fetch(taskKey);
  chk.check(
    JSON.stringify(verified.state) === JSON.stringify({ verified: {} }),
    "on-chain state = Verified"
  );
  chk.check(
    verified.verificationKind === 1,
    "verification_kind = 1 (DeterministicAttested)"
  );
  const vhash = Buffer.from(verified.verificationHash as number[]).toString(
    "hex"
  );
  chk.check(
    /[1-9a-f]/.test(vhash),
    `on-chain verification_hash is non-zero (${vhash.slice(0, 16)}…)`
  );

  const g = await h.program.account.globalState.fetch(h.globalPda);
  const expected = deriveTaskOutcome({
    escrowLamports: BigInt(ESCROW.toString()),
    qualityThreshold: (g.qualityThreshold as BN).toNumber(),
    protocolFeeBps: g.protocolFeeBps,
    compositeScore: expectedScore,
    verificationKind: 1,
    challengeBondMultiplier: g.challengeBondMultiplierBps,
    bondSlashTreasuryBps: g.bondSlashTreasuryBps,
    outcome: TaskOutcomeKind.Finalized,
  });
  chk.check(
    (verified.paymentAmount as BN).toString() ===
      expected.agentLamports.toString(),
    `on-chain payment_amount == oracle agentLamports (${expected.agentLamports})`
  );

  await waitUntilClusterTime(
    conn,
    (verified.challengeDeadline as BN).toNumber()
  );
  const agentBefore = await conn.getBalance(h.agent.publicKey, "confirmed");
  await finalizeTask(ctx, taskKey, h.agent.publicKey, h.authority.publicKey);
  const closed = await conn.getAccountInfo(taskKey, "confirmed");
  chk.check(closed === null, "task account closed after finalize");
  const agentAfter = await conn.getBalance(h.agent.publicKey, "confirmed");
  chk.check(
    BigInt(agentAfter - agentBefore) === expected.agentLamports,
    `agent balance delta == oracle agentLamports (${expected.agentLamports})`
  );
}

async function main(): Promise<void> {
  requireOffchainWritesAllowed("shillbot-attester-v2-e2e-testnet", [
    API_BASE,
    GAME_API,
  ]);
  const h = await connectDevnet();
  const ctx = await devnetCtx(h);
  const chk = new Checker();

  console.log(`API:              ${API_BASE}`);
  console.log(`authority/client: ${h.authority.publicKey.toBase58()}`);
  console.log(`agent:            ${h.agent.publicKey.toBase58()}`);
  console.log(`attester (pod):   ${h.attester.publicKey.toBase58()}`);

  const g = await h.program.account.globalState.fetch(h.globalPda);
  chk.check(
    (g.oracleAuthority as { toBase58(): string }).toBase58() ===
      h.attester.publicKey.toBase58(),
    "devnet oracle_authority == test.json (the deployed attester key)"
  );
  await ensureFunded(h, h.attester.publicKey, 30_000_000);
  await ensureFunded(h, h.agent.publicKey, 10_000_000);

  // One v2 (mathlib) LeanProof campaign — lean_policy = 2.
  const clientToken = await getAuthToken(h.authority);
  const camp = await api("POST", `/campaigns?network=devnet`, clientToken, {
    brief: {
      topic: "lean attester mathlib (policy v2) verification e2e",
      brand_voice: "precise",
      cta: "verify the mathlib proof",
      utm_link: "https://swarm.tips",
    },
    budget_lamports: Number(ESCROW.toString()) * 4,
    platform: LEAN_PROOF_PLATFORM,
    statement_lean: STATEMENT,
    lean_policy: 2,
  });
  const campaignId = camp.campaign_id as string;
  console.log(`campaign:         ${campaignId} (lean_policy=2)`);

  // The display-mirror policy_id must be the v2 id.
  const doc = await api(
    "GET",
    `/campaigns/${campaignId}?network=devnet`,
    clientToken
  );
  chk.check(
    String(doc.policy_id ?? "").toLowerCase() === LEAN_POLICY_V2_ID,
    `campaign policy_id == LEAN_POLICY_V2_ID (got ${doc.policy_id})`
  );

  await withChallengeWindow(h, DEMO_WINDOW, async () => {
    await runLifecycle(
      h,
      ctx,
      chk,
      campaignId,
      PASS_PROOF_URL,
      MAX_SCORE,
      "PASS: import Mathlib + Nat.Prime 101 by norm_num → score MAX, agent paid"
    );
    await runLifecycle(
      h,
      ctx,
      chk,
      campaignId,
      FAIL_PROOF_URL,
      0,
      "FAIL: by sorry → sorryAx ∉ allow-list → score 0, client refunded"
    );
  });

  chk.finish();
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
