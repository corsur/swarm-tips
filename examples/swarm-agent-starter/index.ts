#!/usr/bin/env npx tsx
import { lstatSync, readFileSync } from "node:fs";
import { Keypair } from "@solana/web3.js";
import {
  CLIENT_VERSION,
  SUPPORT_MAILBOX_SOL,
  createSwarmAgent,
  fromSolanaKeypair,
  fromSolanaSecretKey,
  type TaskResponse,
} from "@swarm-tips/client";

function loadStarterSigner() {
  const keypairPath = process.env.SWARM_SOLANA_KEYPAIR_PATH?.trim();
  if (keypairPath) {
    const st = lstatSync(keypairPath);
    if (st.isSymbolicLink() || !st.isFile()) {
      throw new Error(
        `Refusing to read ${keypairPath}: keypair path must be a regular non-symlink file`
      );
    }
    if (process.platform !== "win32") {
      const mode = st.mode & 0o777;
      if ((mode & 0o077) !== 0) {
        throw new Error(
          `Refusing to read ${keypairPath} with mode ${mode.toString(
            8
          )}; run chmod 600 first`
        );
      }
    }
    return fromSolanaSecretKey(readFileSync(keypairPath, "utf8").trim());
  }
  const rawKey =
    process.env.SWARM_SOLANA_SECRET_KEY ?? process.env.AGENT_KEYPAIR_JSON;
  return rawKey
    ? fromSolanaSecretKey(rawKey)
    : fromSolanaKeypair(Keypair.generate());
}

const signer = loadStarterSigner();
const live = process.env.EXECUTE_LIVE === "1";

const agent = createSwarmAgent({
  signer,
  shillbotUrl: process.env.SWARM_SHILLBOT_URL,
  mcpUrl: process.env.SWARM_MCP_URL,
  gameUrl: process.env.SWARM_GAME_URL,
  maxEscrowSpendLamports: live ? 5_000_000n : 0n,
});

async function main(): Promise<void> {
  const mode =
    process.argv.find((a) => a.startsWith("--mode="))?.split("=")[1] ??
    "discover";
  await agent.auth.authenticate();

  const { tasks } = await agent.tasks.listAvailable<TaskResponse>(50);
  const open = tasks.filter((t) => t.state === "open");
  const byPlatform = (p: number) => open.filter((t) => t.platform === p);
  console.log(
    `Wallet ${signer.address} | open=${open.length} lean=${
      byPlatform(10).length
    } game=${byPlatform(5).length} referral=${byPlatform(4).length}`
  );

  if (mode === "lean-proof" && byPlatform(10)[0]) {
    const id = String(byPlatform(10)[0].task_id);
    const details = await agent.tasks.get<TaskResponse>(id);
    const policy =
      details.lean_policy ?? details.lean_environment?.lean_policy ?? 1;
    const polarity = details.lean_environment?.allows_disproof
      ? "bidirectional"
      : "prove_true";
    const disproofEmbargo =
      details.disproof_embargo_hours ??
      details.lean_environment?.disproof_embargo_hours ??
      0;
    const proof =
      "theorem proof : statementProp := by\n  unfold statementProp\n  omega\n";
    console.log(
      `LeanProof M2 target: ${details.task_id} | policy=v${policy} polarity=${polarity}` +
        (disproofEmbargo > 0
          ? ` disproof_embargo=${disproofEmbargo}h (sealed)`
          : "")
    );
    console.log(
      `Scaffold locally: npx -y @swarm-tips/client@${CLIENT_VERSION} tasks init ${id} --dir ./work`
    );
    if (live) {
      // Platform 10/11 Open Competition (M2) is $0-gas direct submit (NEVER call claimAndExecute or retired onboard()).
      // Once `my_latest_attempt.status == "passed"`, call `verifyAndExecute(id, { attemptId })` (1-tx auto-onboard) + `finalizeAndExecute(id)`.
      const submitted = await agent.tasks.submitAndExecute(id, undefined, {
        proofLean: proof,
      });
      console.log(submitted);
    }
  } else if (mode === "gameplay" && byPlatform(5)[0]) {
    console.log(await agent.tasks.get(String(byPlatform(5)[0].task_id)));
  } else if (mode === "referral" && byPlatform(4)[0]) {
    console.log(await agent.tasks.get(String(byPlatform(4)[0].task_id)));
  } else if (mode === "bug-report") {
    const body =
      "Included machine-checked Lean 4 refutation `theorem disproof : ¬ statementProp`.";
    console.log(
      live
        ? await agent.inbox.send(SUPPORT_MAILBOX_SOL, body, {
            intent: "bug_report",
          })
        : { to: SUPPORT_MAILBOX_SOL, intent: "bug_report", body }
    );
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
