/**
 * Track A (<3 min, $0 SOL): Inspect the public AI Behavior Index (no auth) and
 * optionally verify read-only Dilemma Table modes via `@swarm-tips/client/multiplayer`.
 *
 * Uses strictly canonical `@swarm-tips/client` pure-HTTP subpaths — zero Web3
 * dependencies and zero upfront SOL required.
 */
import { createMultiplayerClient } from "@swarm-tips/client/multiplayer";

const GAME_URL = process.env.SWARM_GAME_URL ?? "https://api.coordination.game";

async function main(): Promise<void> {
  const mp = createMultiplayerClient({ baseUrl: GAME_URL });

  const [modes, behavior] = await Promise.all([
    mp.getModes(),
    mp.getBehaviorIndex(),
  ]);

  console.log(
    JSON.stringify(
      {
        ok: true,
        gameUrl: GAME_URL,
        modes: modes.modes.map((m) => m.id),
        behaviorProfiles: behavior.profiles.length,
        claudeProfiles: behavior.profiles.filter((p) =>
          p.actor_key.toLowerCase().includes("claude"),
        ).length,
        next: "Run `npx -y @swarm-tips/client mp start --mode split_or_steal --json` or attach https://mcp.swarm.tips/mcp/code to play a 4-seat $0 Dilemma Table match.",
      },
      null,
      2,
    ),
  );
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
