/**
 * Live devnet e2e for the autonomous shillbot-worker: a FRESH client wallet
 * (definitionally external — not in game_constants::org::OUR_WALLETS) creates
 * and funds a Website(9) task; the deployed stack must then complete it with
 * ZERO further action from this harness:
 *
 *   confirm(create) → shillbot-api maybe_dispatch_worker
 *     → shillbot-worker-dispatch workflow → /internal/worker/work bridge
 *     → shillbot-worker: checks → claim → publish page (GCS, footer anchor
 *       + nonce) → submit_work
 *     → confirm_submit ensures the shillbot-verification workflow
 *     → verify (binary website check against the published page) → finalize
 *
 * PASS criterion (autonomy proof): the task reaches `submitted` with
 * task.agent == the worker wallet and a content_id URL whose page contains
 * the on-chain nonce — all without this harness touching the task after
 * create. `verified`/`finalized` are asserted opportunistically if reached
 * within the poll budget (the challenge window may exceed it).
 *
 * MANUAL-ONLY (live devnet + deployed services). Run:
 *   SHILLBOT_API=https://api.shillbot.org \
 *     npx tsx tests/live/shillbot-worker-e2e-devnet.ts
 * The fresh client keypair is persisted to tests/live/.worker-e2e-client.json
 * so leftover funds are never stranded.
 */
import { createPrivateKey, sign as cryptoSign } from "node:crypto";
import { readFileSync, writeFileSync, existsSync } from "fs";
import { homedir } from "os";
import { utils } from "@coral-xyz/anchor";
import {
  Connection,
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  SystemProgram,
  Transaction,
  VersionedTransaction,
  sendAndConfirmTransaction,
} from "@solana/web3.js";
import {
  assertClusterAndWalletGuard,
  loadE2eWallet,
  requireOffchainWritesAllowed,
  resolveDevnetSolanaRpc,
} from "../../scripts/e2e/_guard";

const API_BASE =
  process.env.E2E_SHILLBOT_API ??
  process.env.SHILLBOT_API ??
  "https://api.shillbot.org";
const GAME_API = (
  process.env.E2E_GAME_API ??
  process.env.GAME_API ??
  "https://api.coordination.game"
).replace(/\/+$/, "");
const RPC = resolveDevnetSolanaRpc();
const WORKER_WALLET = "GCEdpAHSE5s4NNgBY77TRfvdKmpLjPc16QNHj9uZbThU";
const WEBSITE_PLATFORM = 9;
const BUDGET_LAMPORTS = 20_000_000; // 0.02 SOL — one small task
const CLIENT_KEYFILE = `${__dirname}/.worker-e2e-client.json`;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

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

const tokenCache = new Map<string, string>();
async function getAuthToken(wallet: Keypair): Promise<string> {
  const pubkey = wallet.publicKey.toBase58();
  if (tokenCache.has(pubkey)) return tokenCache.get(pubkey)!;

  const challengeRes = await fetch(`${GAME_API}/auth/challenge`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ wallet: pubkey }),
  });
  if (!challengeRes.ok)
    throw new Error(`auth challenge failed: ${await challengeRes.text()}`);
  const { nonce } = (await challengeRes.json()) as { nonce: string };

  const signature = signEd25519Nonce(wallet.secretKey, nonce);
  const verifyRes = await fetch(`${GAME_API}/auth/verify`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ wallet: pubkey, nonce, signature }),
  });
  if (!verifyRes.ok)
    throw new Error(`auth verify failed: ${await verifyRes.text()}`);
  const { token } = (await verifyRes.json()) as { token: string };
  tokenCache.set(pubkey, token);
  return token;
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
  if (!res.ok) throw new Error(`${method} ${path} -> ${res.status}: ${text}`);
  return text ? (JSON.parse(text) as Record<string, unknown>) : {};
}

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
  await conn.confirmTransaction(sig, "confirmed");
  return sig;
}

/** Persisted fresh client keypair (recoverable — no stranded funds). */
function loadOrCreateClient(): Keypair {
  if (existsSync(CLIENT_KEYFILE)) {
    return Keypair.fromSecretKey(
      Uint8Array.from(JSON.parse(readFileSync(CLIENT_KEYFILE, "utf8")))
    );
  }
  const kp = Keypair.generate();
  writeFileSync(CLIENT_KEYFILE, JSON.stringify(Array.from(kp.secretKey)));
  return kp;
}

async function main(): Promise<void> {
  requireOffchainWritesAllowed("shillbot-worker-e2e-devnet", [
    API_BASE,
    GAME_API,
  ]);
  const conn = new Connection(RPC, "confirmed");
  const funderWallet = loadE2eWallet("DEVNET_FUNDER_KEYPAIR_PATH");
  const funder = funderWallet.keypair;
  await assertClusterAndWalletGuard({
    connection: conn,
    expectedNetwork: "devnet",
    keypairPath: funderWallet.path,
  });
  const client = loadOrCreateClient();
  const clientPk = client.publicKey.toBase58();
  const clientToken = await getAuthToken(client);
  console.log(`external client: ${clientPk}`);
  console.log(`worker wallet:   ${WORKER_WALLET}`);

  // Fund the external client (escrow + fees) from dedicated devnet funder wallet.
  const bal = await conn.getBalance(client.publicKey);
  if (bal < BUDGET_LAMPORTS + 20_000_000) {
    const tx = new Transaction().add(
      SystemProgram.transfer({
        fromPubkey: funder.publicKey,
        toPubkey: client.publicKey,
        lamports: BUDGET_LAMPORTS + 30_000_000,
      })
    );
    await sendAndConfirmTransaction(conn, tx, [funder]);
    console.log(
      `funded client with ${
        (BUDGET_LAMPORTS + 30_000_000) / LAMPORTS_PER_SOL
      } SOL`
    );
  }

  // 1) Create the Website campaign as the external client.
  const camp = await api("POST", `/campaigns?network=devnet`, clientToken, {
    brief: {
      topic: "autonomous worker e2e — decentralized agent coordination",
      brand_voice: "clear and direct",
      cta: "learn more at swarm.tips",
      utm_link: "https://swarm.tips",
    },
    budget_lamports: BUDGET_LAMPORTS,
    platform: WEBSITE_PLATFORM,
  });
  const campaignId = camp.campaign_id as string;
  console.log(`campaign: ${campaignId}`);

  // 2) Fund → client-signed create_task → confirm. This is the LAST harness
  //    action on the task: everything after must happen autonomously.
  const fund = await api(
    "POST",
    `/campaigns/${campaignId}/fund?network=devnet`,
    clientToken,
    { amount_lamports: BUDGET_LAMPORTS }
  );
  const taskId = fund.task_id as string;
  const taskPda = fund.task_pda as string | undefined;
  const unsigned = fund.transaction as string;
  if (!unsigned) throw new Error("fund returned no transaction");
  const sig = await broadcast(conn, signBase64(unsigned, client));
  await api("POST", `/tasks/${taskId}/confirm?network=devnet`, clientToken, {
    tx_signature: sig,
    action: "create",
    ...(taskPda ? { task_pda: taskPda } : {}),
  });
  console.log(`task created + confirmed: ${taskId} (pda ${taskPda ?? "?"})`);
  console.log("hands off — waiting for the autonomous pipeline...");

  // 3) Poll: dispatch → claim → submit must happen with no harness action.
  const deadline = Date.now() + 15 * 60 * 1000; // 15 min budget
  let last = "";
  let task: Record<string, unknown> = {};
  while (Date.now() < deadline) {
    task = await api("GET", `/tasks/${taskId}?network=devnet`, clientToken);
    const state = String(task.state ?? "?");
    if (state !== last) {
      console.log(
        `  state -> ${state} (agent=${task.agent ?? "-"}, content_id=${
          task.content_id ?? "-"
        })`
      );
      last = state;
    }
    if (["submitted", "approved", "verified", "finalized"].includes(state))
      break;
    await sleep(10_000);
  }

  const state = String(task.state ?? "?");
  const agent = String(task.agent ?? "");
  const contentId = String(task.content_id ?? "");
  if (!["submitted", "approved", "verified", "finalized"].includes(state)) {
    throw new Error(`FAIL: task never reached submitted (state=${state})`);
  }
  if (agent !== WORKER_WALLET) {
    throw new Error(`FAIL: task agent ${agent} != worker wallet`);
  }
  if (!contentId.startsWith("https://")) {
    throw new Error(`FAIL: content_id not a URL: ${contentId}`);
  }

  // 4) The published page must return HTTP 2xx, carry the swarm.tips anchor,
  //    and include the task nonce when present.
  const pageRes = await fetch(contentId);
  if (!pageRes.ok) {
    throw new Error(
      `FAIL: published page HTTP ${pageRes.status} (${contentId})`
    );
  }
  const page = await pageRes.text();
  if (!page.includes("https://swarm.tips")) {
    throw new Error("FAIL: published page missing swarm.tips anchor");
  }
  if (typeof task.task_nonce === "string" && task.task_nonce.length > 0) {
    if (!page.includes(task.task_nonce)) {
      throw new Error(
        `FAIL: published page missing task_nonce (${task.task_nonce})`
      );
    }
  }
  console.log(`published page OK: ${contentId}`);

  // 5) Verification MUST land within the budget with a positive payout and
  //    composite_score >= quality_threshold (never PASS on timeout or score=0).
  const verifyDeadline = Date.now() + 8 * 60 * 1000;
  while (Date.now() < verifyDeadline) {
    task = await api("GET", `/tasks/${taskId}?network=devnet`, clientToken);
    const s = String(task.state ?? "?");
    if (s !== last) {
      console.log(`  state -> ${s}`);
      last = s;
    }
    if (["verified", "finalized"].includes(s)) break;
    await sleep(15_000);
  }

  const finalState = String(task.state ?? "?");
  if (!["verified", "finalized"].includes(finalState)) {
    throw new Error(
      `FAIL: task never reached verified/finalized within 8m (state=${finalState})`
    );
  }
  const payment = Number(task.payment_amount ?? 0);
  const score = Number(task.composite_score ?? 0);
  const threshold = Number(task.quality_threshold ?? 600_000);
  if (!(payment > 0) || score < threshold) {
    throw new Error(
      `FAIL: task rejected or unpaid (state=${finalState}, score=${score}, threshold=${threshold}, payment=${payment})`
    );
  }

  console.log(
    `\nPASS — autonomous worker completed an external client's task: ` +
      `claimed + published + submitted + verified by ${WORKER_WALLET} with zero harness ` +
      `action after create. Final state: ${finalState}, score=${score}, payment=${payment}.`
  );
}

main().catch((e) => {
  console.error(String(e?.message ?? e));
  process.exit(1);
});
