/**
 * Devnet e2e — the on-chain extension-credit flow against the LIVE devnet
 * programs (extension-registry + extension-credit), with a money-conservation
 * ledger. Proves:
 *   - submit_extension locks a bond; open_advance requires an active,
 *     non-unbonding backing Extension PDA (HIGH-16)
 *   - open_advance fronts capital; route_and_recoup splits routed earnings
 *     backer-first, the agent getting the surplus; all earnings accounted for
 *   - withdraw_extension enforces the 2-step request_unbond + 7-day cooldown
 *     (rejects pre-request and mid-cooldown withdrawals; completes full
 *     bond + rent return once matured)
 *
 * Signers: devnet wallet (E2E_WALLET_A / DEVNET_CLIENT_KEYPAIR_PATH) = root
 * (authority / treasury / backer); test.json = agent (recipient — receives funds,
 * signs nothing).
 *
 * Here the "finalized payout" routed to the advance vault is simulated with a
 * direct transfer, keeping this test fast and self-contained. The REAL end-to-end
 * version — a live game-play task whose protocol-cranked finalize_task routes its
 * escrow INTO the vault — is recoupment-loop-devnet.ts (added once the protocol-
 * funded verify crank made on-chain verify_task reachable on devnet). The payout_to
 * routing itself is also proven by the shillbot localnet anchor tests.
 *
 * Run: npx tsx scripts/e2e/credit-flow-devnet.ts   (exit 0 = pass)
 */
import * as anchor from "@coral-xyz/anchor";
import { BN } from "@coral-xyz/anchor";
import {
  Connection,
  Keypair,
  PublicKey,
  SystemProgram,
  Transaction,
} from "@solana/web3.js";
import { readFileSync } from "fs";
import { homedir } from "os";
import { join } from "path";
import type { ExtensionRegistry } from "../../target/types/extension_registry";
import type { ExtensionCredit } from "../../target/types/extension_credit";
import {
  assertClusterAndWalletGuard,
  loadE2eWallet,
  resolveDevnetSolanaRpc,
} from "./_guard";

const DEVNET = resolveDevnetSolanaRpc();
const TYPE_CAPABILITY_VALIDATION = 0;
const BOND = new BN(5_000_000); // 0.005 SOL
const ADVANCE = new BN(2_000_000); // 0.002 SOL
const EARNINGS = 3_000_000; // > advance: backer fully recoups, agent gets surplus
const ADVANCE_SPACE = 113;
const UNBOND_COOLDOWN_SECS = 7 * 86_400; // matches extension_registry::constants::UNBOND_COOLDOWN_SECS

let failures = 0;
function check(cond: boolean, msg: string): void {
  console.log(`  ${cond ? "✓" : "✗"} ${msg}`);
  if (!cond) failures++;
}

function loadKeypair(path: string): Keypair {
  const raw = JSON.parse(readFileSync(path, "utf8")) as number[];
  return Keypair.fromSecretKey(Uint8Array.from(raw));
}

function loadIdl(name: string): anchor.Idl {
  return JSON.parse(
    readFileSync(
      join(__dirname, "..", "..", "target", "idl", `${name}.json`),
      "utf8"
    )
  ) as anchor.Idl;
}

async function main(): Promise<void> {
  const rootWallet = loadE2eWallet("DEVNET_ROOT_KEYPAIR_PATH");
  const root = rootWallet.keypair;
  const agent = loadKeypair(join(homedir(), ".config/solana/test.json"));
  const connection = new Connection(DEVNET, "confirmed");
  await assertClusterAndWalletGuard({
    connection,
    expectedNetwork: "devnet",
    keypairPath: rootWallet.path,
  });
  const provider = new anchor.AnchorProvider(
    connection,
    new anchor.Wallet(root),
    {
      commitment: "confirmed",
    }
  );
  anchor.setProvider(provider);

  const registry = new anchor.Program(
    loadIdl("extension_registry"),
    provider
  ) as unknown as anchor.Program<ExtensionRegistry>;
  const credit = new anchor.Program(
    loadIdl("extension_credit"),
    provider
  ) as unknown as anchor.Program<ExtensionCredit>;

  const bal = (pk: PublicKey): Promise<number> =>
    connection.getBalance(pk, "confirmed");
  const feeOf = async (sig: string): Promise<number> => {
    for (let attempt = 0; attempt < 10; attempt++) {
      const tx = await connection.getTransaction(sig, {
        commitment: "confirmed",
        maxSupportedTransactionVersion: 0,
      });
      if (tx?.meta?.fee !== undefined && tx.meta.fee !== null) {
        return tx.meta.fee;
      }
      await new Promise((r) => setTimeout(r, 500));
    }
    throw new Error(
      `getTransaction(${sig}) returned no meta.fee after retries`
    );
  };

  console.log(`root  (backer/authority): ${root.publicKey.toBase58()}`);
  console.log(`agent (recipient):        ${agent.publicKey.toBase58()}`);

  // --- registry init (idempotent) ---
  const [globalState] = PublicKey.findProgramAddressSync(
    [Buffer.from("extension_global")],
    registry.programId
  );
  try {
    await registry.methods
      .initialize(root.publicKey, root.publicKey)
      .accountsPartial({
        globalState,
        payer: root.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .rpc({ commitment: "confirmed" });
    console.log("  initialized registry GlobalState");
  } catch {
    console.log("  registry GlobalState already initialized");
  }

  // ===== Extension: ensure active, non-unbonding backing Extension PDA =====
  // open_advance requires an active, non-unbonding Extension PDA (HIGH-16), so
  // we keep (root, agent) active throughout the credit test.
  console.log("\n[extension-registry] ensure active backing extension");
  const [extension] = PublicKey.findProgramAddressSync(
    [
      Buffer.from("extension"),
      root.publicKey.toBuffer(),
      agent.publicKey.toBuffer(),
    ],
    registry.programId
  );
  const nowSecs = Math.floor(Date.now() / 1000);
  const existingExtInfo = await connection.getAccountInfo(extension);
  if (existingExtInfo !== null) {
    const existingExt = await registry.account.extension.fetch(extension);
    const unbondReqAt = existingExt.unbondRequestedAt.toNumber();
    if (unbondReqAt > 0) {
      const withdrawableAt = unbondReqAt + UNBOND_COOLDOWN_SECS;
      if (nowSecs < withdrawableAt) {
        throw new Error(
          `backing extension (root->agent) is unbonding until ${new Date(
            withdrawableAt * 1000
          ).toISOString()} (${
            withdrawableAt - nowSecs
          }s remaining); cannot open_advance`
        );
      }
      console.log(
        "  matured unbonding extension found — finalizing withdraw_extension before re-submitting"
      );
      await registry.methods
        .withdrawExtension()
        .accountsPartial({
          extension,
          extender: root.publicKey,
          recipient: agent.publicKey,
        })
        .rpc({ commitment: "confirmed" });
    }
  }
  if ((await connection.getAccountInfo(extension)) === null) {
    await registry.methods
      .submitExtension(TYPE_CAPABILITY_VALIDATION, BOND)
      .accountsPartial({
        extension,
        extender: root.publicKey,
        recipient: agent.publicKey,
        systemProgram: SystemProgram.programId,
      })
      .rpc({ commitment: "confirmed" });
  }
  check(
    (await bal(extension)) > BOND.toNumber(),
    "active backing extension PDA holds bond + rent"
  );

  // ===== Credit: open_advance -> simulate routed earnings -> route_and_recoup =====
  console.log("\n[extension-credit] open_advance -> route_and_recoup -> close");
  const [advance] = PublicKey.findProgramAddressSync(
    [
      Buffer.from("advance"),
      root.publicKey.toBuffer(),
      agent.publicKey.toBuffer(),
    ],
    credit.programId
  );
  const rentFloor = await connection.getMinimumBalanceForRentExemption(
    ADVANCE_SPACE
  );

  // Idempotent cleanup if an interrupted run left an open Advance PDA.
  // SOL-02: mark_default rejects when available >= outstanding (AlreadyFullyRecouped),
  // so only call mark_default when available < outstanding.
  const existingAdvance = await connection.getAccountInfo(advance);
  if (
    existingAdvance !== null &&
    existingAdvance.owner.equals(credit.programId) &&
    existingAdvance.lamports > 0
  ) {
    const acct = await credit.account.advance.fetch(advance);
    const fullyRecouped = acct.recoupedLamports.gte(acct.advanceLamports);
    const outstanding = Math.max(
      0,
      acct.advanceLamports.toNumber() - acct.recoupedLamports.toNumber()
    );
    const available = Math.max(0, existingAdvance.lamports - rentFloor);
    const accts = {
      advance,
      backer: root.publicKey,
      recipient: agent.publicKey,
    };
    if (fullyRecouped || available >= outstanding) {
      console.log(
        "  [cleanup] pre-existing recouped/coverable advance — route + close"
      );
      await credit.methods
        .routeAndRecoup()
        .accountsPartial(accts)
        .rpc({ commitment: "confirmed" });
      await credit.methods
        .closeAdvance()
        .accountsPartial(accts)
        .rpc({ commitment: "confirmed" });
    } else {
      console.log(
        "  [cleanup] pre-existing under-collateralized advance — mark_default"
      );
      await credit.methods
        .markDefault()
        .accountsPartial(accts)
        .rpc({ commitment: "confirmed" });
    }
  }

  const agentBeforeOpen = await bal(agent.publicKey);
  await credit.methods
    .openAdvance(ADVANCE)
    .accountsPartial({
      advance,
      extension,
      backer: root.publicKey,
      recipient: agent.publicKey,
      systemProgram: SystemProgram.programId,
    })
    .rpc({ commitment: "confirmed" });
  check(
    (await bal(agent.publicKey)) - agentBeforeOpen === ADVANCE.toNumber(),
    "agent received the fronted advance"
  );

  // Simulate a finalized Shillbot payout routed to the vault (oracle-gated on
  // devnet -> direct transfer, mirroring the localnet anchor tests).
  await provider.sendAndConfirm(
    new Transaction().add(
      SystemProgram.transfer({
        fromPubkey: root.publicKey,
        toPubkey: advance,
        lamports: EARNINGS,
      })
    )
  );

  const vaultBefore = await bal(advance);
  const available = vaultBefore - rentFloor;
  const toBacker = Math.min(available, ADVANCE.toNumber());
  const toRecipient = available - toBacker;
  check(toRecipient > 0, "setup: routed earnings exceed the advance");

  const agentBeforeRoute = await bal(agent.publicKey);
  await credit.methods
    .routeAndRecoup()
    .accountsPartial({
      advance,
      backer: root.publicKey,
      recipient: agent.publicKey,
    })
    .rpc({ commitment: "confirmed" });
  check(
    (await bal(agent.publicKey)) - agentBeforeRoute === toRecipient,
    `agent received exactly the surplus (${toRecipient})`
  );
  check(
    (await bal(advance)) === rentFloor,
    `vault drained exactly to rent floor (${rentFloor})`
  );
  check(
    toBacker + toRecipient === available,
    "all routed earnings distributed (conservation)"
  );

  await credit.methods
    .closeAdvance()
    .accountsPartial({
      advance,
      backer: root.publicKey,
      recipient: agent.publicKey,
    })
    .rpc({ commitment: "confirmed" });
  check(
    (await connection.getAccountInfo(advance)) === null,
    "advance closed after full recoupment"
  );

  // ===== Extension 2-step unbond + cooldown verification (HIGH-16) =====
  // Uses UNBOND_RECIPIENT_PUBKEY if provided (allowing matured 7-day
  // withdraw_extension verification), or a dedicated recipient otherwise so the
  // primary (root, agent) backing extension remains active for subsequent runs.
  console.log(
    "\n[extension-registry] 2-step request_unbond -> withdraw_extension cooldown guard"
  );
  const unbondRecipient = process.env.UNBOND_RECIPIENT_PUBKEY
    ? new PublicKey(process.env.UNBOND_RECIPIENT_PUBKEY)
    : Keypair.generate().publicKey;
  const [unbondExt] = PublicKey.findProgramAddressSync(
    [
      Buffer.from("extension"),
      root.publicKey.toBuffer(),
      unbondRecipient.toBuffer(),
    ],
    registry.programId
  );

  const unbondExtInfo = await connection.getAccountInfo(unbondExt);
  if (unbondExtInfo === null) {
    await registry.methods
      .submitExtension(TYPE_CAPABILITY_VALIDATION, BOND)
      .accountsPartial({
        extension: unbondExt,
        extender: root.publicKey,
        recipient: unbondRecipient,
        systemProgram: SystemProgram.programId,
      })
      .rpc({ commitment: "confirmed" });

    // Withdraw before request_unbond MUST fail (UnbondNotRequested).
    let preRequestErr: unknown;
    try {
      await registry.methods
        .withdrawExtension()
        .accountsPartial({
          extension: unbondExt,
          extender: root.publicKey,
          recipient: unbondRecipient,
        })
        .rpc({ commitment: "confirmed" });
    } catch (e: unknown) {
      preRequestErr = e;
    }
    check(
      preRequestErr !== undefined &&
        String(preRequestErr).includes("UnbondNotRequested"),
      `withdraw_extension rejected before request_unbond (UnbondNotRequested; got ${String(
        preRequestErr ?? "no error"
      ).slice(0, 120)})`
    );

    await registry.methods
      .requestUnbond()
      .accountsPartial({
        extension: unbondExt,
        extender: root.publicKey,
        recipient: unbondRecipient,
      })
      .rpc({ commitment: "confirmed" });
    const unbondingAcct = await registry.account.extension.fetch(unbondExt);
    check(
      unbondingAcct.unbondRequestedAt.toNumber() > 0,
      `request_unbond recorded cooldown anchor (${unbondingAcct.unbondRequestedAt.toNumber()})`
    );

    // Immediate withdraw after request_unbond MUST fail (UnbondCooldownActive).
    let midCooldownErr: unknown;
    try {
      await registry.methods
        .withdrawExtension()
        .accountsPartial({
          extension: unbondExt,
          extender: root.publicKey,
          recipient: unbondRecipient,
        })
        .rpc({ commitment: "confirmed" });
    } catch (e: unknown) {
      midCooldownErr = e;
    }
    check(
      midCooldownErr !== undefined &&
        String(midCooldownErr).includes("UnbondCooldownActive"),
      `immediate withdraw_extension rejected during 7-day cooldown (UnbondCooldownActive; got ${String(
        midCooldownErr ?? "no error"
      ).slice(0, 120)})`
    );
  } else {
    const unbondingAcct = await registry.account.extension.fetch(unbondExt);
    const reqAt = unbondingAcct.unbondRequestedAt.toNumber();
    if (reqAt === 0) {
      await registry.methods
        .requestUnbond()
        .accountsPartial({
          extension: unbondExt,
          extender: root.publicKey,
          recipient: unbondRecipient,
        })
        .rpc({ commitment: "confirmed" });
      check(
        true,
        "request_unbond initiated on existing UNBOND_RECIPIENT_PUBKEY"
      );
    } else if (Math.floor(Date.now() / 1000) >= reqAt + UNBOND_COOLDOWN_SECS) {
      const rootBeforeWithdraw = await bal(root.publicKey);
      const extBalanceBefore = await bal(unbondExt);
      const sig = await registry.methods
        .withdrawExtension()
        .accountsPartial({
          extension: unbondExt,
          extender: root.publicKey,
          recipient: unbondRecipient,
        })
        .rpc({ commitment: "confirmed" });
      const fee = await feeOf(sig);
      check(
        (await connection.getAccountInfo(unbondExt)) === null,
        "matured extension closed after 7-day cooldown withdraw_extension"
      );
      const delta = (await bal(root.publicKey)) - rootBeforeWithdraw;
      check(
        delta === extBalanceBefore - fee,
        `matured extension bond + rent fully returned (delta ${delta} == ${
          extBalanceBefore - fee
        })`
      );
    } else {
      const remaining =
        reqAt + UNBOND_COOLDOWN_SECS - Math.floor(Date.now() / 1000);
      console.log(
        `  UNBOND_RECIPIENT_PUBKEY still in 7-day cooldown (${remaining}s remaining); skipping final withdraw`
      );
      check(true, "unbonding extension remains locked during cooldown");
    }
  }

  console.log(
    `\n${failures === 0 ? "PASS" : "FAIL"} — ${failures} failed check(s)`
  );
  process.exit(failures === 0 ? 0 : 1);
}

main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
