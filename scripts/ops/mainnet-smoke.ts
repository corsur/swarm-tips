/**
 * Shillbot mainnet earn→verify→pay smoke.
 *
 * DRY-RUN by default: runs the cheap, no-spend PREFLIGHT that catches the
 * regressions which actually break the lifecycle (RPC down, Switchboard feed
 * unconfigured, a too-tight staleness window that locks agents out, a paused
 * platform, MCP build-verify unreachable), then prints the per-platform
 * create→claim→submit→verify→finalize plan with minimal escrow + the
 * emergency_return recovery each task would use. Spends nothing.
 *
 * --execute would run the real minimal-escrow lifecycle on mainnet; it is
 * intentionally GATED: it refuses to spend and tells you to get sign-off,
 * because real SOL leaves the authority wallet. Wire the real steps in only
 * after that sign-off (using @swarm-tips/client/shillbot and
 * scripts/e2e/recoupment-loop-devnet.ts).
 *
 * Run (deps in scripts/ops via `npm i` there, or from a dir with anchor+web3):
 *   npx tsx scripts/ops/mainnet-smoke.ts            # preflight (no spend)
 *   npx tsx scripts/ops/mainnet-smoke.ts --execute  # refuses; asks for sign-off
 */
import * as anchor from "@coral-xyz/anchor";
import { BN } from "@coral-xyz/anchor";
import { Connection, Keypair, PublicKey } from "@solana/web3.js";
import { readFileSync } from "fs";
import { homedir } from "os";
import { join } from "path";

const RPC = process.env.MAINNET_RPC ?? "https://api.mainnet-beta.solana.com";
const MCP = process.env.MCP_URL ?? "https://mcp.swarm.tips";
const EXECUTE = process.argv.includes("--execute");

// In-scope launched platforms (YouTube/X are not launched — out of scope).
const PLATFORMS: { id: number; name: string; content: string }[] = [
  { id: 4, name: "Referral", content: "a funded shillbot campaign UUID" },
  { id: 5, name: "GamePlay", content: "a resolved coordination.game game_id" },
  {
    id: 9,
    name: "Website",
    content: "a URL whose footer links swarm.tips + task nonce",
  },
  { id: 10, name: "LeanProof", content: "a Lean statement (attester path)" },
  {
    id: 11,
    name: "OnChainAction",
    content:
      "a finalized EVM log or Solana tx receipt matching OnChainActionSpec",
  },
];

function loadKeypair(name: string): Keypair {
  return Keypair.fromSecretKey(
    Uint8Array.from(
      JSON.parse(readFileSync(join(homedir(), ".config/solana", name), "utf8"))
    )
  );
}

class Checks {
  failures = 0;
  check(ok: boolean, label: string, detail = ""): void {
    console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? ` — ${detail}` : ""}`);
    if (!ok) this.failures++;
  }
}

async function rpcHealthy(conn: Connection): Promise<boolean> {
  try {
    const r = await fetch(RPC, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "getHealth" }),
    });
    const j = (await r.json()) as { result?: string };
    return j.result === "ok";
  } catch {
    return false;
  }
}

async function mcpReachable(): Promise<boolean> {
  try {
    const r = await fetch(MCP, { method: "GET" });
    return r.status < 500;
  } catch {
    return false;
  }
}

(async () => {
  // The preflight only READS on-chain state, so it needs no authority key — use
  // a throwaway wallet when id.json is absent (e.g. scheduled CI, where the
  // authority key must never live). Only --execute (real spend) needs the real key.
  let authority: Keypair;
  try {
    authority = loadKeypair("id.json");
  } catch {
    if (EXECUTE)
      throw new Error(
        "--execute requires ~/.config/solana/id.json (the authority key)"
      );
    authority = Keypair.generate();
  }
  const conn = new Connection(RPC, "confirmed");
  const provider = new anchor.AnchorProvider(
    conn,
    new anchor.Wallet(authority),
    {
      commitment: "confirmed",
    }
  );
  anchor.setProvider(provider);
  // Prefer the canonical committed IDL in sdk/client (present in CI); fall back
  // to the anchor build output for local dev. target/idl is gitignored, so it is
  // NOT in a fresh checkout — the committed SDK IDL is what makes CI work.
  const idl = ((): any => {
    for (const p of [
      join(
        __dirname,
        "..",
        "..",
        "sdk",
        "client",
        "src",
        "contracts",
        "idl",
        "shillbot.json"
      ),
      join(__dirname, "..", "..", "target", "idl", "shillbot.json"),
    ]) {
      try {
        return JSON.parse(readFileSync(p, "utf8"));
      } catch {
        /* try next */
      }
    }
    throw new Error(
      "shillbot IDL not found (sdk/client/src/contracts/idl/shillbot.json or target/idl/shillbot.json)"
    );
  })();
  const program = new anchor.Program(idl as anchor.Idl, provider);
  const globalPda = PublicKey.findProgramAddressSync(
    [Buffer.from("shillbot_global")],
    program.programId
  )[0];
  const g: any = await (program.account as any).globalState.fetch(globalPda);
  const ZERO = PublicKey.default;

  console.log("=== Shillbot mainnet smoke — PREFLIGHT (no spend) ===");
  console.log(
    `program ${program.programId.toBase58()}  global ${globalPda.toBase58()}\n`
  );

  const c = new Checks();
  c.check(await rpcHealthy(conn), "RPC healthy", RPC);
  c.check(await mcpReachable(), "MCP reachable (build-verify host)", MCP);
  c.check(
    !g.authority.equals(ZERO),
    "GlobalState.authority configured",
    g.authority.toBase58()
  );
  c.check(
    !g.oracleAuthority.equals(ZERO),
    "GlobalState.oracle_authority configured",
    g.oracleAuthority.toBase58()
  );
  try {
    const r = await fetch(`${MCP}/internal/build-verify-tx`, { method: "GET" });
    if (r.ok) {
      const j = (await r.json()) as {
        ready?: boolean;
        mode?: string;
        oracle_authority?: string;
      };
      c.check(
        j.ready === true && j.oracle_authority === g.oracleAuthority.toBase58(),
        "GET /internal/build-verify-tx ready & matches GlobalState.oracle_authority",
        `${j.mode ?? "unknown"} (${j.oracle_authority ?? "none"})`
      );
    } else {
      c.check(
        false,
        "GET /internal/build-verify-tx ready & matches GlobalState.oracle_authority",
        `HTTP ${r.status}`
      );
    }
  } catch (err) {
    c.check(
      false,
      "GET /internal/build-verify-tx ready & matches GlobalState.oracle_authority",
      String(err)
    );
  }
  // The verify window is [submitted_at + delay .. submitted_at + delay + staleness],
  // while update_params enforces `vtimeout > delay + staleness` so verify_task's
  // upper bound strictly precedes expire_task's `submitted_at + vtimeout`.
  // Require `delay + staleness` to cover at least `vtimeout - 1h` so a 24h
  // staleness footgun fails loudly while `delay + staleness = vtimeout - 1` passes.
  const delay = (g.attestationDelaySeconds as BN).toNumber();
  const stale = (g.stalenessWindowSeconds as BN).toNumber();
  const vtimeout = (g.verificationTimeoutSeconds as BN).toNumber();
  const verifyHorizon = delay + stale;
  c.check(
    verifyHorizon + 3600 >= vtimeout && verifyHorizon < vtimeout,
    "verify window spans task lifetime (no staleness lockout)",
    `delay+staleness ${(verifyHorizon / 86400).toFixed(2)}d vs timeout ${(
      vtimeout / 86400
    ).toFixed(2)}d`
  );
  c.check(!g.paused, "protocol not paused");
  const minEscrow = (g.minEscrowLamports as BN).toNumber();
  const challengeWindow = (g.challengeWindowSeconds as BN).toNumber();
  const disputeWindow = (g.disputeResolutionWindowSeconds as BN).toNumber();
  const devnetEnabled = Boolean(g.devnetEnabled);
  const securityFloors = JSON.parse(
    readFileSync(
      join(__dirname, "..", "..", "policies", "security-floors.json"),
      "utf8"
    )
  ).mainnet_shillbot_global_state;

  c.check(
    !securityFloors.require_devnet_enabled_false || devnetEnabled === false,
    "GlobalState.devnet_enabled == false on mainnet",
    `devnet_enabled=${devnetEnabled}`
  );
  c.check(
    g.authority.toBase58() === securityFloors.expected_authority,
    "GlobalState.authority matches pinned mainnet authority",
    `${g.authority.toBase58()} (expected ${securityFloors.expected_authority})`
  );
  c.check(
    challengeWindow >= securityFloors.min_global_challenge_window_seconds,
    `GlobalState.challenge_window_seconds >= ${securityFloors.min_global_challenge_window_seconds}s`,
    `${challengeWindow}s (tasks with challenge_window_override=0 inherit this value)`
  );
  c.check(
    delay >= securityFloors.min_global_attestation_delay_seconds,
    `GlobalState.attestation_delay_seconds >= ${securityFloors.min_global_attestation_delay_seconds}s`,
    `${delay}s`
  );
  c.check(
    vtimeout >= securityFloors.min_global_verification_timeout_seconds,
    `GlobalState.verification_timeout_seconds >= ${securityFloors.min_global_verification_timeout_seconds}s`,
    `${vtimeout}s`
  );
  c.check(
    disputeWindow >=
      securityFloors.min_global_dispute_resolution_window_seconds,
    `GlobalState.dispute_resolution_window_seconds >= ${securityFloors.min_global_dispute_resolution_window_seconds}s`,
    `${disputeWindow}s (0 disables permissionless resolve_challenge_default liveness)`
  );
  console.log(
    `  · min_escrow_lamports = ${minEscrow} (${minEscrow / 1e9} SOL)`
  );
  console.log(
    `  · attestation_delay = ${delay}s | challenge_window = ${challengeWindow}s | dispute_resolution_window = ${disputeWindow}s | devnet_enabled = ${devnetEnabled}\n`
  );

  console.log(
    "=== per-platform lifecycle plan (create→claim→submit→verify→finalize) ==="
  );
  const escrow = Math.max(minEscrow, 1_000_000); // >= min, ~0.001 SOL floor
  for (const p of PLATFORMS) {
    const paused = ((g.pausedPlatforms as number) & (1 << p.id)) !== 0;
    c.check(
      !paused,
      `[${p.id}] ${p.name} unpaused`,
      `escrow ${escrow / 1e9} SOL | content = ${p.content}`
    );
    console.log(
      `        recovery: emergency_return (Open/Claimed) or expire_task returns escrow to client`
    );
  }
  const total = (escrow * PLATFORMS.length) / 1e9;
  console.log(
    `\n  estimated max escrow at risk (all recoverable): ~${total} SOL + gas`
  );

  console.log(
    `\nPREFLIGHT ${c.failures === 0 ? "PASS" : `FAIL (${c.failures})`}`
  );

  if (EXECUTE) {
    console.error(
      "\n--execute requested — REFUSED. The real lifecycle spends mainnet SOL from the\n" +
        "authority wallet. Get explicit spend sign-off, then wire the real steps here\n" +
        "(create_task → claim_task → submit_work → verify_task → finalize_task, with an\n" +
        "emergency_return sweep) via @swarm-tips/client/shillbot."
    );
    process.exit(1);
  }
  process.exit(c.failures === 0 ? 0 : 1);
})().catch((e) => {
  console.error("ERR", String(e).slice(0, 400));
  process.exit(1);
});
