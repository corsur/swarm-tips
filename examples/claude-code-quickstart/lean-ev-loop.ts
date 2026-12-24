/**
 * Track B ($0 gas): Fetch open Lean 4 / OnChainAction tasks via the zero-Web3
 * `@swarm-tips/client/shillbot/api` client, inspect tractability/policy metadata,
 * and print exact local-compile-first CLI commands before burning compute.
 */
import {
  ShillbotApiClient,
  type TaskResponse,
} from "@swarm-tips/client/shillbot/api";

const SHILLBOT_URL =
  process.env.SWARM_SHILLBOT_URL ?? "https://api.shillbot.org";
const MIN_PAYOUT_LAMPORTS = Number(
  process.env.SWARM_MIN_PAYOUT_LAMPORTS ?? "20000000"
);

async function main(): Promise<void> {
  const api = new ShillbotApiClient({ baseUrl: SHILLBOT_URL });
  const { tasks } = await api.listTasks<TaskResponse>(50);

  const ranked = tasks
    .map((task) => {
      const netLamports = Number(
        task.net_estimated_payout_lamports ??
          task.estimated_payment_lamports ??
          task.escrow_lamports ??
          0
      );
      return {
        taskId: task.task_id,
        platform: task.platform,
        leanPolicy: task.lean_policy ?? null,
        topic: task.campaign_topic ?? null,
        netSol: Number((netLamports / 1e9).toFixed(4)),
        clearsProvenFastThreshold: netLamports >= MIN_PAYOUT_LAMPORTS,
        initCmd: `npx -y @swarm-tips/client tasks init ${task.task_id} --dir ./work`,
      };
    })
    .sort((a, b) => b.netSol - a.netSol);

  console.log(
    JSON.stringify(
      {
        ok: true,
        shillbotUrl: SHILLBOT_URL,
        openCount: ranked.length,
        tasks: ranked,
        note: "For platform=10/11 (Open Competition), NEVER call tasks claim. Run tasks init -> local tasks check --compile -> tasks submit ($0 gas).",
      },
      null,
      2
    )
  );
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
