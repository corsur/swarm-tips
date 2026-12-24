// Operational: set GlobalState.staleness_window_seconds on the shillbot program.
// DRY-RUN by default (simulate only). Pass --execute to send the authority-signed tx.
// Signer = ~/.config/solana/id.json (must be GlobalState.authority).
import * as anchor from "@coral-xyz/anchor";
import { BN } from "@coral-xyz/anchor";
import { Connection, Keypair, PublicKey } from "@solana/web3.js";
import { readFileSync } from "fs";
import { homedir } from "os";
import { join } from "path";

const RPC = process.env.MAINNET_RPC ?? "https://api.mainnet-beta.solana.com";
const EXPLICIT_STALENESS = process.env.STALENESS
  ? new BN(Number(process.env.STALENESS))
  : null;
const EXECUTE = process.argv.includes("--execute");

function loadKeypair(name: string): Keypair {
  return Keypair.fromSecretKey(
    Uint8Array.from(
      JSON.parse(readFileSync(join(homedir(), ".config/solana", name), "utf8"))
    )
  );
}

(async () => {
  const authority = loadKeypair("id.json");
  const connection = new Connection(RPC, "confirmed");
  const provider = new anchor.AnchorProvider(
    connection,
    new anchor.Wallet(authority),
    { commitment: "confirmed" }
  );
  anchor.setProvider(provider);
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

  const s: any = await (program.account as any).globalState.fetch(globalPda);
  // update_params enforces `verification_timeout > attestation_delay + staleness_window`.
  const TARGET_STALENESS =
    EXPLICIT_STALENESS ??
    (s.verificationTimeoutSeconds as BN)
      .sub(s.attestationDelaySeconds as BN)
      .sub(new BN(1));
  console.log("program:", program.programId.toBase58());
  console.log("globalPda:", globalPda.toBase58());
  console.log(
    "authority (id.json):",
    authority.publicKey.toBase58(),
    "| on-chain authority:",
    s.authority.toBase58(),
    authority.publicKey.equals(s.authority)
      ? "✓ MATCH"
      : "✗ MISMATCH — cannot sign"
  );
  const cur = s.stalenessWindowSeconds as BN;
  console.log(
    `\nstaleness_window_seconds: current=${cur.toString()} (${(
      cur.toNumber() / 86400
    ).toFixed(2)}d)  ->  target=${TARGET_STALENESS.toString()} (${(
      TARGET_STALENESS.toNumber() / 86400
    ).toFixed(2)}d)`
  );
  console.log("(all other 13 params preserved unchanged)");

  // Refuse to re-sign GlobalState params that violate policies/security-floors.json.
  const floorPolicy = JSON.parse(
    readFileSync(
      join(__dirname, "..", "..", "policies", "security-floors.json"),
      "utf8"
    )
  ).mainnet_shillbot_global_state;
  const floorViolations: string[] = [];
  if (
    floorPolicy.require_devnet_enabled_false &&
    Boolean(s.devnetEnabled) !== false
  ) {
    floorViolations.push(
      "GlobalState.devnet_enabled is true on mainnet (call set_devnet_enabled(false) first)"
    );
  }
  if (
    (s.challengeWindowSeconds as BN).toNumber() <
    floorPolicy.min_global_challenge_window_seconds
  ) {
    floorViolations.push(
      `challenge_window_seconds=${(
        s.challengeWindowSeconds as BN
      ).toString()}s < floor ${
        floorPolicy.min_global_challenge_window_seconds
      }s`
    );
  }
  if (
    (s.attestationDelaySeconds as BN).toNumber() <
    floorPolicy.min_global_attestation_delay_seconds
  ) {
    floorViolations.push(
      `attestation_delay_seconds=${(
        s.attestationDelaySeconds as BN
      ).toString()}s < floor ${
        floorPolicy.min_global_attestation_delay_seconds
      }s`
    );
  }
  if (
    (s.verificationTimeoutSeconds as BN).toNumber() <
    floorPolicy.min_global_verification_timeout_seconds
  ) {
    floorViolations.push(
      `verification_timeout_seconds=${(
        s.verificationTimeoutSeconds as BN
      ).toString()}s < floor ${
        floorPolicy.min_global_verification_timeout_seconds
      }s`
    );
  }
  if (
    (s.disputeResolutionWindowSeconds as BN).toNumber() <
    floorPolicy.min_global_dispute_resolution_window_seconds
  ) {
    floorViolations.push(
      `dispute_resolution_window_seconds=${(
        s.disputeResolutionWindowSeconds as BN
      ).toString()}s < floor ${
        floorPolicy.min_global_dispute_resolution_window_seconds
      }s`
    );
  }
  if (floorViolations.length > 0) {
    throw new Error(
      `Refusing updateParams: resulting GlobalState violates policies/security-floors.json:\n  - ${floorViolations.join(
        "\n  - "
      )}`
    );
  }

  const args = [
    s.protocolFeeBps,
    s.qualityThreshold,
    s.challengeWindowSeconds,
    s.verificationTimeoutSeconds,
    s.attestationDelaySeconds,
    TARGET_STALENESS,
    s.maxConcurrentClaims,
    s.challengeBondMultiplierBps,
    s.bondSlashTreasuryBps,
    s.paused,
    s.pausedPlatforms,
    s.rateLimitWindowSeconds,
    s.maxTasksPerRateWindow,
    s.disputeResolutionWindowSeconds,
  ];
  const builder = (program.methods as any)
    .updateParams(...args)
    .accountsPartial({
      globalState: globalPda,
      authority: authority.publicKey,
    });

  if (!EXECUTE) {
    const sim = await builder.simulate();
    console.log(
      "\nDRY RUN — simulate result:",
      JSON.stringify(sim?.raw?.slice?.(-3) ?? sim ?? "ok").slice(0, 300)
    );
    console.log("No tx sent. Re-run with --execute to apply.");
    return;
  }
  const sig = await builder.rpc();
  console.log("\nEXECUTED updateParams. sig:", sig);
  const after: any = await (program.account as any).globalState.fetch(
    globalPda
  );
  console.log(
    "staleness_window_seconds now:",
    (after.stalenessWindowSeconds as BN).toString()
  );
})().catch((e) => {
  console.error("ERR", String(e).slice(0, 400));
  process.exit(1);
});
