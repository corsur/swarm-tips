/**
 * Live MCP earn-lifecycle e2e — drives the DEPLOYED shillbot_* MCP tools exactly
 * as an autonomous agent would (mcp.swarm.tips streamable-http), NON-CUSTODIALLY:
 * every state-changing tool returns an unsigned base64 tx, which this script
 * signs locally with test.json and broadcasts via shillbot_submit_tx. The MCP
 * server never sees a private key.
 *
 *   register_wallet → list_available_tasks → get_task_details → claim → submit_work
 *   → verify_task → finalize_task → check_earnings
 *
 * The tool PATH (correct unsigned-tx construction, non-custodial signing, on-chain
 * confirmation, earnings update) is what this proves. The exact payout↔oracle
 * relation is pinned on-chain by the devnet harness (attested-lifecycle-devnet.ts)
 * and the bankrun matrix; here we cross-check it best-effort from get_task_details.
 *
 * SELF-SKIPS (exit 0) when it can't run: no test.json, MCP unreachable, or no
 * claimable devnet task in the marketplace. The read path (register + list) still
 * runs and is asserted before any skip.
 *
 * NOT CI (real devnet, spends SOL, mutates marketplace state). Run manually:
 *   MCP_URL=https://mcp.swarm.tips npx tsx tests/live/shillbot-mcp-e2e-testnet.ts
 */
import { createPrivateKey, sign as cryptoSign } from "node:crypto";
import { utils } from "@coral-xyz/anchor";
import { Keypair, Transaction, VersionedTransaction } from "@solana/web3.js";
import { readFileSync } from "fs";
import { homedir } from "os";
import { join } from "path";
import { McpHttpClient, verifyBuiltTransaction } from "@swarm-tips/client";
import { computePayment } from "@swarm-tips/client/shillbot";
import {
  assertClusterAndWalletGuard,
  requireOffchainWritesAllowed,
  resolveDevnetSolanaRpc,
} from "../../scripts/e2e/_guard";

const MCP_URL =
  process.env.E2E_MCP_URL ?? process.env.MCP_URL ?? "https://mcp.swarm.tips";
// Devnet global defaults the harness + program initialize with.
const QUALITY_THRESHOLD = 200_000;
const PROTOCOL_FEE_BPS = 1000;

let failures = 0;
function check(cond: boolean, msg: string): void {
  console.log(`  ${cond ? "✓" : "✗"} ${msg}`);
  if (!cond) failures++;
}
function skip(msg: string): never {
  console.log(`\nSKIP — ${msg}`);
  process.exit(failures === 0 ? 0 : 1);
}
function loadKeypairOrNull(name: string): Keypair | null {
  try {
    return Keypair.fromSecretKey(
      Uint8Array.from(
        JSON.parse(
          readFileSync(join(homedir(), ".config/solana", name), "utf8")
        ) as number[]
      )
    );
  } catch {
    return null;
  }
}

/** Sign a base64 unsigned tx (legacy or versioned) with `signer`, return base64. */
function signBase64(unsigned: string, signer: Keypair): string {
  const raw = Buffer.from(unsigned, "base64");
  try {
    const vtx = VersionedTransaction.deserialize(Uint8Array.from(raw));
    vtx.sign([signer]);
    return Buffer.from(vtx.serialize()).toString("base64");
  } catch {
    const tx = Transaction.from(raw);
    tx.partialSign(signer);
    return tx.serialize({ requireAllSignatures: false }).toString("base64");
  }
}

function signEd25519Nonce(secretKey: Uint8Array, nonce: string): string {
  const secret = Buffer.from(secretKey).subarray(0, 32);
  const derPrivPrefix = Buffer.from("302e020100300506032b657004220420", "hex");
  const privKey = createPrivateKey({
    key: Buffer.concat([derPrivPrefix, secret]),
    format: "der",
    type: "pkcs8",
  });
  const sig = cryptoSign(null, Buffer.from(nonce, "utf8"), privKey);
  return utils.bytes.bs58.encode(sig);
}

interface TaskListItem {
  task_id: string;
  platform?: number;
  payment_amount?: number;
}

/**
 * A syntactically valid content_id for the task's platform.
 *
 * The orchestrator validates shape per platform at submit time
 * (shillbot-api `is_valid_content_id`): YouTube (0) is exactly 11
 * alphanumeric/-/_ chars, X (3) is up to 20 digits, Website (9) must be an
 * http(s) URL with a host, and everything else accepts any non-empty string.
 * We claim whichever task is first claimable, so a hardcoded YouTube id is
 * rejected outright whenever that task happens to be another platform.
 *
 * Shape only — verification is async and out of scope for this test, which
 * asserts the submit broadcast confirms.
 */
function sampleContentId(platform: number | undefined): string {
  const runId = Date.now();
  switch (platform ?? 0) {
    case 0:
      return "dQw4w9WgXcQ";
    case 3:
      return "1234567890123456789";
    case 5:
      return String(runId);
    case 9:
      return `https://swarm.tips/e2e-mcp-lifecycle?run=${runId}`;
    default:
      return `e2e-mcp-${platform ?? 0}-${runId}`;
  }
}

async function main(): Promise<void> {
  requireOffchainWritesAllowed("shillbot-mcp-e2e-testnet", [MCP_URL]);
  const agent = loadKeypairOrNull("test.json");
  if (!agent) skip("no test.json — cannot sign non-custodially");
  await assertClusterAndWalletGuard({
    rpcUrl: resolveDevnetSolanaRpc(),
    expectedNetwork: "devnet",
  });
  const wallet = agent.publicKey.toBase58();

  console.log(`MCP:    ${MCP_URL}`);
  console.log(`wallet: ${wallet}`);

  const mcp = new McpHttpClient({ url: MCP_URL });
  try {
    await mcp.initialize();
  } catch (e) {
    skip(`MCP unreachable at ${MCP_URL}: ${String(e).slice(0, 120)}`);
  }
  check(true, "MCP session established over /mcp");

  // --- read path (always runs) ---
  const reg = (await mcp.callTool("register_wallet", {
    pubkey: wallet,
  })) as any;
  check(reg.status === "registered", "register_wallet: wallet registered");

  // Authenticate session for private tools (mandatory, never silently skipped)
  let nonce = typeof reg.verify_nonce === "string" ? reg.verify_nonce : null;
  if (!nonce) {
    const challenge = (await mcp.callTool("agent_verify_wallet", {})) as any;
    nonce = typeof challenge.nonce === "string" ? challenge.nonce : null;
  }
  if (!nonce) {
    throw new Error("agent_verify_wallet did not return a challenge nonce");
  }
  const signature = signEd25519Nonce(agent.secretKey, nonce);
  const verified = await mcp.callTool<{ verified?: boolean; status?: string }>(
    "agent_verify_wallet",
    {
      nonce,
      signature,
    }
  );
  const isVerified =
    verified.verified === true || verified.status === "verified";
  check(
    isVerified,
    "agent_verify_wallet: verified === true || status === verified"
  );
  if (!isVerified) {
    throw new Error(`agent_verify_wallet failed: ${JSON.stringify(verified)}`);
  }

  const listed = await mcp.callTool<{ tasks?: TaskListItem[] }>(
    "shillbot_list_available_tasks",
    {
      network: "devnet",
      limit: 25,
    }
  );
  const tasks = listed.tasks ?? [];
  check(Array.isArray(tasks), "list_available_tasks returned a task array");
  console.log(`  (${tasks.length} devnet task(s) listed)`);

  if (tasks.length === 0) {
    skip("no claimable devnet task in the marketplace — read path verified");
  }

  // `GET /tasks` filters dead/legacy (3003)/ClaimBufferInsufficient tasks
  // server-side (`drop_dead_solana_tasks`), so the first claim-first candidate
  // MUST be genuinely claimable — never silently skip past 25 broken tasks.
  // Exclude M2 open-competition platforms (10=Lean, 11=OnChainAction) AND
  // artifact-bound platforms (4=Referral requires a funded campaign, 5=GamePlay
  // requires a real Firestore game session belonging to the worker).
  const candidate = tasks.find(
    (t) =>
      t.platform !== 4 &&
      t.platform !== 5 &&
      t.platform !== 10 &&
      t.platform !== 11
  );
  if (!candidate) {
    skip(
      "no syntax-only claim-first devnet task in the marketplace (only referral/gameplay/M2 listed)"
    );
  }
  await signSubmit(mcp, agent, "claim", "shillbot_claim_task", {
    task_id: candidate.task_id,
    network: "devnet",
  });
  const task: TaskListItem = candidate;
  check(true, `claim broadcast + confirmed (task ${task.task_id})`);

  await mcp.callTool("shillbot_get_task_details", {
    task_id: task.task_id,
    network: "devnet",
  });

  await signSubmit(mcp, agent, "submit", "shillbot_submit_work", {
    task_id: task.task_id,
    content_id: sampleContentId(task.platform),
    network: "devnet",
  });
  check(true, "submit_work broadcast + confirmed");

  // verify → finalize are gated on the ASYNC verifier: a kind-0 (marketing) task
  // is only verifiable once the verifier has produced a scoring_result (Switchboard
  // scoring at T+delay). Immediately after submit_work that hasn't happened, so a
  // 409 "no scoring_result" is the EXPECTED async boundary — the claim+submit
  // non-custodial writes are what this run proves live. The verify→finalize payout
  // path is proven end-to-end (no async wait) by the attested devnet harness.
  try {
    await signSubmit(mcp, agent, "verify", "shillbot_verify_task", {
      task_id: task.task_id,
      network: "devnet",
    });
  } catch (e) {
    const msg = String(e);
    if (/scoring_result|has not scored|409|Conflict/.test(msg)) {
      console.log(
        "  · verify/finalize gated on async verifier scoring (T+delay) — claim+submit proven live"
      );
      // SKIP, not PASS. This path exits having proven claim+submit only; it
      // never reaches a payout, so calling it PASS reports settlement coverage
      // the run does not have.
      console.log(
        `\nSKIP — verify/finalize not reached; ${failures} failed check(s)`
      );
      process.exit(failures === 0 ? 0 : 1);
    }
    throw e;
  }
  check(true, "verify_task broadcast + confirmed");

  // Best-effort metamorphic cross-check: the verified task's payment matches the
  // oracle for its realized score (exact on-chain assertion is in the devnet
  // harness; get_task_details may not expose the raw score).
  const details = await mcp.callTool<{
    composite_score?: number;
    escrow_lamports?: number;
    payment_amount?: number;
  }>("shillbot_get_task_details", {
    task_id: task.task_id,
    network: "devnet",
  });
  if (
    typeof details.composite_score === "number" &&
    typeof details.escrow_lamports === "number" &&
    typeof details.payment_amount === "number"
  ) {
    const expected = computePayment(
      details.composite_score,
      QUALITY_THRESHOLD,
      BigInt(details.escrow_lamports),
      PROTOCOL_FEE_BPS
    );
    check(
      BigInt(details.payment_amount) === expected.payment,
      `payment == oracle computePayment for score ${details.composite_score}`
    );
    // The equality above is satisfied by 0 == computePayment(0, ...): a
    // REJECTED task scores 0, refunds the client, and matches the oracle
    // perfectly. Without this line the whole block passes on a non-payout.
    check(
      BigInt(details.payment_amount) > 0n,
      `payment_amount > 0 (got ${details.payment_amount}, score ${details.composite_score})`
    );
  } else {
    // Not a skip. If the details response stops exposing the score, this test
    // silently stops checking settlement while still reporting PASS — the
    // failure mode is indistinguishable from success, so fail loudly instead.
    check(
      false,
      "get_task_details must expose composite_score/escrow_lamports/payment_amount " +
        "— without them nothing here verifies the payout"
    );
  }

  const earnBefore = await earnings(mcp, wallet);
  await signSubmit(mcp, agent, "finalize", "shillbot_finalize_task", {
    task_id: task.task_id,
    network: "devnet",
  });
  check(true, "finalize_task broadcast + confirmed");
  const earnAfter = await earnings(mcp, wallet);
  check(
    earnAfter > earnBefore,
    `check_earnings INCREASED (${earnBefore} → ${earnAfter}) — ` +
      `non-decreasing was satisfied by being paid nothing at all`
  );

  console.log(
    `\n${failures === 0 ? "PASS" : "FAIL"} — ${failures} failed check(s)`
  );
  process.exit(failures === 0 ? 0 : 1);
}

/** Call a state-changing tool, inspect its unsigned_tx, sign locally, broadcast via submit_tx. */
async function signSubmit(
  mcp: McpHttpClient,
  signer: Keypair,
  action: "claim" | "submit" | "verify" | "finalize",
  tool: string,
  args: Record<string, unknown>
): Promise<void> {
  const built = await mcp.callTool<{
    unsigned_tx?: string;
    task_pda?: string;
  }>(tool, args);
  if (!built.unsigned_tx) throw new Error(`${tool} returned no unsigned_tx`);
  verifyBuiltTransaction(
    built.unsigned_tx,
    {
      action,
      network: "devnet",
      wallet: signer.publicKey.toBase58(),
      taskPda: typeof built.task_pda === "string" ? built.task_pda : undefined,
      contentId:
        action === "submit" && typeof args.content_id === "string"
          ? args.content_id
          : undefined,
    },
    `live.shillbotMcpE2eTestnet.${action}`
  );
  const signed = signBase64(built.unsigned_tx, signer);
  await mcp.callTool("shillbot_submit_tx", {
    task_id: args.task_id,
    action,
    signed_transaction: signed,
    network: "devnet",
  });
}

async function earnings(mcp: McpHttpClient, wallet: string): Promise<number> {
  const e = await mcp.callTool<{ total_earned_lamports?: number }>(
    "shillbot_check_earnings",
    {
      wallet,
      network: "devnet",
    }
  );
  if (typeof e.total_earned_lamports !== "number") {
    throw new Error(
      `shillbot_check_earnings omitted numeric total_earned_lamports: ${JSON.stringify(
        e
      )}`
    );
  }
  return e.total_earned_lamports;
}

main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
