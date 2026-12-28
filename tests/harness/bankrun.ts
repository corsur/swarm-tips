// In-process SolanaRuntime backed by anchor-bankrun (no validator, no network,
// CI-safe). It owns the clock, so it implements warpTo — the capability deadline
// / claim-window scenarios need. Mirrors the setup in tests/shillbot-lifecycle.ts.

import { startAnchor, BankrunProvider } from "anchor-bankrun";
import { Program } from "@coral-xyz/anchor";
import { CoordinationGame } from "../../target/types/coordination_game";
import { SolanaRuntime } from "./target";
import { createBankrunRuntime } from "./bankrun-runtime";

const IDL = require("../../target/idl/coordination_game.json");

export interface BankrunHandle {
  runtime: SolanaRuntime;
  context: Awaited<ReturnType<typeof startAnchor>>;
  provider: BankrunProvider;
}

/** Boot a fresh in-process Solana VM with the coordination-game program loaded. */
export async function startBankrun(): Promise<BankrunHandle> {
  const context = await startAnchor(".", [], []);
  const provider = new BankrunProvider(context);
  const program = new Program<CoordinationGame>(IDL, provider);
  const runtime = createBankrunRuntime(context, provider, program);

  return { runtime, context, provider };
}
