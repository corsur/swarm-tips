/**
 * MAINNET LeanProof (platform 10, Open-Competition M2) e2e via mcp.swarm.tips
 * (non-custodial):
 *   register_wallet → agent_verify_wallet → shillbot_submit_work ($0 gas M2 attempt)
 *   → poll attempt to "passed" → shillbot_verify_task (1-tx Open->Verified bundle)
 *   → shillbot_submit_tx action="verify" → wait for settlement & assert payment > 0.
 *
 * Agent = worker wallet (NOT the attester/client, clears both on-chain guards).
 * Usage:
 *   AGENT_KEYPAIR=… TASK_ID=… (PROOF_URL=… | PROOF_FILE=… | UPLOAD_ID=…) \
 *     npx tsx tests/live/shillbot-mcp-lean-mainnet.ts
 */
import { createPrivateKey, sign as cryptoSign } from "node:crypto";
import { utils } from "@coral-xyz/anchor";
import { Keypair, Transaction, VersionedTransaction } from "@solana/web3.js";
import { McpHttpClient, verifyBuiltTransaction } from "@swarm-tips/client";
import { readFileSync } from "fs";
import { assertClusterAndWalletGuard } from "../../scripts/e2e/_guard";

const MCP_URL = process.env.MCP_URL ?? "https://mcp.swarm.tips";
const NETWORK = "mainnet";

function required(name: string): string {
  const v = process.env[name];
  if (!v)
    throw new Error(
      `${name} is required. Usage: AGENT_KEYPAIR=<path> TASK_ID=<id> ` +
        `(PROOF_URL=<https url> | PROOF_FILE=<path.lean> | UPLOAD_ID=<id>) ` +
        `npx tsx tests/live/shillbot-mcp-lean-mainnet.ts`
    );
  return v;
}

const TASK_ID = required("TASK_ID");
const PROOF_URL = process.env.PROOF_URL?.trim() || undefined;
const PROOF_FILE = process.env.PROOF_FILE?.trim() || undefined;
const UPLOAD_ID = process.env.UPLOAD_ID?.trim() || undefined;
const ARTIFACT_KIND = process.env.ARTIFACT_KIND?.trim() || undefined;
if (!PROOF_URL && !PROOF_FILE && !UPLOAD_ID) {
  throw new Error(
    "One of PROOF_URL, PROOF_FILE, or UPLOAD_ID is required to submit a LeanProof M2 attempt."
  );
}
const agent = Keypair.fromSecretKey(
  Uint8Array.from(JSON.parse(readFileSync(required("AGENT_KEYPAIR"), "utf8")))
);
const wallet = agent.publicKey.toBase58();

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

async function signSubmitTx(
  mcp: McpHttpClient,
  action: "submit" | "verify" | "finalize",
  built: {
    unsigned_tx?: string;
    transaction?: string;
    task_pda?: string;
  },
  taskPda?: string,
  contentId?: string
): Promise<unknown> {
  const unsigned = built.unsigned_tx ?? built.transaction;
  if (!unsigned) {
    throw new Error(
      `${action} returned no unsigned transaction: ${JSON.stringify(
        built
      ).slice(0, 200)}`
    );
  }
  const expectedTaskPda =
    taskPda ??
    (typeof built.task_pda === "string" ? built.task_pda : undefined);
  verifyBuiltTransaction(
    unsigned,
    {
      action,
      network: NETWORK,
      wallet,
      taskPda: expectedTaskPda,
      contentId: action === "submit" ? contentId : undefined,
    },
    `live.shillbotMcpLeanMainnet.${action}`
  );
  const signed = signBase64(unsigned, agent);
  return mcp.callTool("shillbot_submit_tx", {
    task_id: TASK_ID,
    action,
    signed_transaction: signed,
    network: NETWORK,
  });
}

async function main(): Promise<void> {
  await assertClusterAndWalletGuard({
    rpcUrl:
      process.env.SOLANA_RPC_URL?.trim() ||
      "https://api.mainnet-beta.solana.com",
    expectedNetwork: "mainnet",
  });
  console.log(`MCP: ${MCP_URL}\nagent: ${wallet}\ntask: ${TASK_ID}`);
  const mcp = new McpHttpClient({ url: MCP_URL });
  await mcp.initialize();

  // 1) Register and verify wallet ownership via `agent_verify_wallet` (required
  //    for private Shillbot task submission/verify tools).
  const reg = await mcp.callTool<{
    status?: string;
    verify_nonce?: string;
  }>("register_wallet", { pubkey: wallet });
  console.log(`register_wallet → ${reg.status}`);
  let nonce = typeof reg.verify_nonce === "string" ? reg.verify_nonce : null;
  if (!nonce) {
    const challenge = await mcp.callTool<{
      nonce?: string;
    }>("agent_verify_wallet", {});
    nonce = typeof challenge.nonce === "string" ? challenge.nonce : null;
  }
  if (!nonce) {
    throw new Error("agent_verify_wallet did not return a challenge nonce");
  }
  const sig = signEd25519Nonce(agent.secretKey, nonce);
  const verified = await mcp.callTool<{
    verified?: boolean;
    sender_tier?: string;
  }>("agent_verify_wallet", {
    nonce,
    signature: sig,
  });
  if (!verified.verified) {
    throw new Error(`agent_verify_wallet failed: ${JSON.stringify(verified)}`);
  }
  console.log(
    `✓ agent_verify_wallet → verified (tier=${
      verified.sender_tier ?? "unknown"
    })`
  );

  // 2) Inspect target task details.
  const details = await mcp.callTool<LeanTaskDetails>(
    "shillbot_get_task_details",
    {
      task_id: TASK_ID,
      network: NETWORK,
    }
  );
  console.log(
    `task → platform ${details.platform} state ${details.state} policy ${details.lean_policy}`
  );

  // 3) Open-Competition (M2) $0-gas submission: do NOT call shillbot_claim_task
  //    for LeanProof (platform 10). Submit directly via shillbot_submit_work.
  const submitArgs: Record<string, unknown> = {
    task_id: TASK_ID,
    network: NETWORK,
  };
  if (PROOF_FILE) {
    submitArgs.proof_lean = readFileSync(PROOF_FILE, "utf8");
  } else if (UPLOAD_ID) {
    submitArgs.upload_id = UPLOAD_ID;
    submitArgs.artifact_kind = ARTIFACT_KIND ?? "export-ndjson-zst";
  } else if (PROOF_URL) {
    submitArgs.content_id = PROOF_URL;
  }

  const submitted = await mcp.callTool<{
    mode?: string;
    attempt_id?: string;
    status?: string;
    unsigned_tx?: string;
    transaction?: string;
    task_pda?: string;
  }>("shillbot_submit_work", submitArgs);

  if (submitted.mode === "open_competition" || submitted.attempt_id) {
    const attemptId = submitted.attempt_id;
    console.log(
      `✓ Open-Competition M2 attempt queued at $0 gas (attempt_id=${attemptId}, status=${submitted.status})`
    );

    // 4) Poll shillbot_get_task_details until my_latest_attempt.status == "passed".
    const verifyDeadline = Date.now() + VERIFY_ATTEMPT_TIMEOUT_MS;
    let attemptStatus = submitted.status ?? "verifying";
    let passedAttemptId = attemptId;
    while (Date.now() < verifyDeadline) {
      const polled = await mcp.callTool<LeanTaskDetails>(
        "shillbot_get_task_details",
        {
          task_id: TASK_ID,
          network: NETWORK,
        }
      );
      const latest = polled.my_latest_attempt;
      if (latest?.attempt_id) {
        passedAttemptId = latest.attempt_id;
      }
      if (latest?.status && latest.status !== attemptStatus) {
        attemptStatus = latest.status;
        console.log(`  attempt ${passedAttemptId ?? "?"} → ${attemptStatus}`);
      }
      if (attemptStatus === "passed") break;
      if (attemptStatus === "failed" || attemptStatus === "rejected") {
        throw new Error(
          `Open-Competition attempt ${
            passedAttemptId ?? "?"
          } ${attemptStatus}: ${
            latest?.check_detail ?? latest?.error ?? "no diagnostic"
          }`
        );
      }
      await new Promise((r) => setTimeout(r, 15_000));
    }
    if (attemptStatus !== "passed") {
      throw new Error(
        `Open-Competition attempt ${
          passedAttemptId ?? "?"
        } did not pass within ${
          VERIFY_ATTEMPT_TIMEOUT_MS / 60_000
        }m (status=${attemptStatus})`
      );
    }

    // 5) Build, locally verify, sign, and broadcast the 1-tx M2 Open->Verified bundle.
    const verifyBuilt = await mcp.callTool<{
      unsigned_tx?: string;
      transaction?: string;
      task_pda?: string;
    }>("shillbot_verify_task", {
      task_id: TASK_ID,
      ...(passedAttemptId ? { attempt_id: passedAttemptId } : {}),
      network: NETWORK,
    });
    await signSubmitTx(mcp, "verify", verifyBuilt, details.task_pda);
    console.log(
      "✓ M2 shillbot_verify_task 1-tx Open->Verified bundle confirmed"
    );
  } else {
    // Legacy tx-returning submit fallback (non-M2 task).
    await signSubmitTx(mcp, "submit", submitted, details.task_pda, PROOF_URL);
    console.log("✓ submit_work broadcast + confirmed");
  }

  // 6) Wait for challenge window + settlement (finalized) and assert payment > 0.
  console.log("waiting for settlement (challenge → finalize)…");
  const deadline = Date.now() + SETTLE_TIMEOUT_MS;
  let last = "";
  let settled: LeanTaskDetails = {};
  while (Date.now() < deadline) {
    settled = await mcp.callTool<LeanTaskDetails>("shillbot_get_task_details", {
      task_id: TASK_ID,
      network: NETWORK,
    });
    const state = String(settled.state ?? "?");
    if (state !== last) {
      console.log(`  state → ${state}`);
      last = state;
    }
    if (state === "verified" && settled.payment_amount === null) {
      throw new Error(
        `torn verified mirror: state=verified with payment_amount=null on task ${TASK_ID}`
      );
    }
    if (state === "finalized" || state === "expired") break;
    await new Promise((r) => setTimeout(r, 20_000));
  }

  const state = String(settled.state ?? "?");
  if (state !== "finalized") {
    throw new Error(
      `task did not finalize within ${
        SETTLE_TIMEOUT_MS / 60_000
      }m (state=${state}) — ` +
        `the proof was verified but settlement did not complete`
    );
  }

  const score = Number(settled.composite_score ?? 0);
  const payment = Number(settled.payment_amount ?? 0);
  if (!(payment > 0) || score !== 1_000_000) {
    throw new Error(
      `proof REJECTED or unexpected score: score=${score} payment=${payment}. Expected score=1000000 and payment > 0.`
    );
  }

  console.log(
    `PASS — mainnet LeanProof M2 settled and PAID: state=${state} score=${score} ` +
      `payment=${payment} lamports to ${wallet}`
  );
}

/** Off-chain lean-runner elaboration + attestation budget for an M2 attempt. */
const VERIFY_ATTEMPT_TIMEOUT_MS = 30 * 60 * 1000;

/** Server-side challenge window + finalize budget. */
const SETTLE_TIMEOUT_MS = 90 * 60 * 1000;

interface LeanTaskAttempt {
  attempt_id?: string;
  status?: string;
  check_detail?: string;
  error?: string;
}

interface LeanTaskDetails {
  platform?: number;
  state?: string;
  lean_policy?: number;
  task_pda?: string;
  composite_score?: number | null;
  payment_amount?: number | null;
  my_latest_attempt?: LeanTaskAttempt | null;
}

main().catch((e) => {
  console.error("FAIL:", e instanceof Error ? e.message : e);
  process.exit(1);
});
