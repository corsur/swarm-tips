// Shared in-process SolanaRuntime<P> factory backed by anchor-bankrun (no
// validator, no network, CI-safe). Used by both bankrun.ts and
// shillbot-bankrun.ts so clock-warping, PDA derivation, balance queries, and
// test funding live in one place.

import { Idl, Program } from "@coral-xyz/anchor";
import { BankrunProvider, startAnchor } from "anchor-bankrun";
import { Clock } from "solana-bankrun";
import { PublicKey, SystemProgram, Transaction } from "@solana/web3.js";
import { SolanaRuntime } from "./target";

export type BankrunContext = Awaited<ReturnType<typeof startAnchor>>;

/** Wrap an anchor-bankrun context, provider, and program as a SolanaRuntime. */
export function createBankrunRuntime<P extends Idl>(
  context: BankrunContext,
  provider: BankrunProvider,
  program: Program<P>
): SolanaRuntime<P> {
  return {
    program,
    payer: provider.wallet.publicKey,

    pda(seeds) {
      return PublicKey.findProgramAddressSync(seeds, program.programId)[0];
    },

    async getBalance(pk) {
      const acct = await context.banksClient.getAccount(pk);
      return acct === null ? 0n : BigInt(acct.lamports);
    },

    async now() {
      const c = await context.banksClient.getClock();
      return Number(c.unixTimestamp);
    },

    async warpTo(ts) {
      const c = await context.banksClient.getClock();
      context.setClock(
        new Clock(
          c.slot,
          c.epochStartTimestamp,
          c.epoch,
          c.leaderScheduleEpoch,
          BigInt(ts)
        )
      );
    },

    async warpBySlots(slots) {
      const c = await context.banksClient.getClock();
      context.setClock(
        new Clock(
          c.slot + BigInt(slots),
          c.epochStartTimestamp,
          c.epoch,
          c.leaderScheduleEpoch,
          c.unixTimestamp
        )
      );
    },

    async fund(recipient, lamports) {
      const tx = new Transaction().add(
        SystemProgram.transfer({
          fromPubkey: provider.wallet.publicKey,
          toPubkey: recipient,
          lamports: Number(lamports),
        })
      );
      await provider.sendAndConfirm!(tx);
    },
  };
}
