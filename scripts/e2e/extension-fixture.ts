/**
 * Devnet extension fixture for the human reputation-UI e2e: open, request
 * unbond, or finalize withdrawal of a live root -> agent extension so the
 * served /reputation page has something to render. Idempotent and aligned with
 * the 2-step `request_unbond` + 7-day cooldown (HIGH-16).
 *
 *   npx tsx scripts/e2e/extension-fixture.ts open    # submit_extension (if absent)
 *   npx tsx scripts/e2e/extension-fixture.ts unbond  # request_unbond (starts 7-day cooldown)
 *   npx tsx scripts/e2e/extension-fixture.ts close   # request_unbond if active; withdraw_extension once cooldown elapsed
 *
 * Signers: devnet root wallet (E2E_WALLET_A / DEVNET_CLIENT_KEYPAIR_PATH) = root
 * (= web-position root). The recipient never signs
 * (only the extender attests), so it can be any pubkey: defaults to test.json,
 * override with RECIPIENT_PUBKEY=<base58> (used to open the permanent dogfood
 * extension the human reputation-UI CI reads). Prints the agent pubkey on `open`
 * so the runner can pass it to Playwright.
 */
import * as anchor from "@coral-xyz/anchor";
import { BN } from "@coral-xyz/anchor";
import { Connection, Keypair, PublicKey, SystemProgram } from "@solana/web3.js";
import { readFileSync } from "fs";
import { homedir } from "os";
import { join } from "path";
import type { ExtensionRegistry } from "../../target/types/extension_registry";
import {
  assertClusterAndWalletGuard,
  loadE2eWallet,
  resolveDevnetSolanaRpc,
} from "./_guard";

const DEVNET = resolveDevnetSolanaRpc();
const TYPE_CAPABILITY_VALIDATION = 0;
const BOND = new BN(5_000_000);
export const UNBOND_COOLDOWN_SECS = 7 * 86_400;

function loadKeypair(path: string): Keypair {
  return Keypair.fromSecretKey(
    Uint8Array.from(JSON.parse(readFileSync(path, "utf8")) as number[])
  );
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
  const mode = process.argv[2];
  if (mode !== "open" && mode !== "unbond" && mode !== "close") {
    throw new Error("usage: extension-fixture.ts <open|unbond|close>");
  }
  const rootWallet = loadE2eWallet("DEVNET_ROOT_KEYPAIR_PATH");
  const root = rootWallet.keypair;
  // Recipient is account-only (never a signer): prefer RECIPIENT_PUBKEY, else
  // fall back to the test.json keypair's pubkey.
  const recipientPubkey = process.env.RECIPIENT_PUBKEY
    ? new PublicKey(process.env.RECIPIENT_PUBKEY)
    : loadKeypair(join(homedir(), ".config/solana/test.json")).publicKey;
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
  } catch {
    /* already initialized */
  }

  const [extension] = PublicKey.findProgramAddressSync(
    [
      Buffer.from("extension"),
      root.publicKey.toBuffer(),
      recipientPubkey.toBuffer(),
    ],
    registry.programId
  );
  const info = await connection.getAccountInfo(extension);
  const exists = info !== null;
  const nowSecs = Math.floor(Date.now() / 1000);

  if (mode === "open") {
    if (exists) {
      const acct = await registry.account.extension.fetch(extension);
      const reqAt = acct.unbondRequestedAt.toNumber();
      if (reqAt > 0) {
        const withdrawableAt = reqAt + UNBOND_COOLDOWN_SECS;
        if (nowSecs < withdrawableAt) {
          throw new Error(
            `extension is unbonding until ${new Date(
              withdrawableAt * 1000
            ).toISOString()} (${
              withdrawableAt - nowSecs
            }s remaining); cannot re-open yet`
          );
        }
        await registry.methods
          .withdrawExtension()
          .accountsPartial({
            extension,
            extender: root.publicKey,
            recipient: recipientPubkey,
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
          recipient: recipientPubkey,
          systemProgram: SystemProgram.programId,
        })
        .rpc({ commitment: "confirmed" });
    }
    // Stdout contract: the agent pubkey, for the runner to export.
    console.log(recipientPubkey.toBase58());
    return;
  }

  if (!exists) {
    console.error("extension already closed");
    return;
  }

  const acct = await registry.account.extension.fetch(extension);
  const reqAt = acct.unbondRequestedAt.toNumber();
  if (reqAt === 0) {
    await registry.methods
      .requestUnbond()
      .accountsPartial({
        extension,
        extender: root.publicKey,
        recipient: recipientPubkey,
      })
      .rpc({ commitment: "confirmed" });
    const withdrawableAt = nowSecs + UNBOND_COOLDOWN_SECS;
    console.error(
      `unbond requested (7-day cooldown active until ${new Date(
        withdrawableAt * 1000
      ).toISOString()}). Re-run 'extension-fixture.ts close' after cooldown to finalize withdraw_extension.`
    );
    return;
  }

  if (mode === "unbond") {
    const withdrawableAt = reqAt + UNBOND_COOLDOWN_SECS;
    console.error(
      `unbond already requested; withdrawable at ${new Date(
        withdrawableAt * 1000
      ).toISOString()}`
    );
    return;
  }

  const withdrawableAt = reqAt + UNBOND_COOLDOWN_SECS;
  if (nowSecs < withdrawableAt) {
    throw new Error(
      `unbond cooldown still active until ${new Date(
        withdrawableAt * 1000
      ).toISOString()} (${
        withdrawableAt - nowSecs
      }s remaining); withdraw_extension cannot execute yet`
    );
  }

  await registry.methods
    .withdrawExtension()
    .accountsPartial({
      extension,
      extender: root.publicKey,
      recipient: recipientPubkey,
    })
    .rpc({ commitment: "confirmed" });
  console.error("extension closed");
}

main().catch((e: unknown) => {
  console.error(e);
  process.exit(1);
});
