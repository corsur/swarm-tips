import type { Idl } from "@coral-xyz/anchor";
import type { PublicKey } from "@solana/web3.js";
import { asSolanaPublicKey } from "../solana/primitives.js";
import coordinationGameIdl from "./idl/coordination_game.json" with { type: "json" };

export type { CoordinationGame } from "./generated/coordination_game.js";

/**
 * Canonical raw Anchor IDL for the Coordination Game program (docs stripped).
 * Isolated in its own module so browser routes importing Coordination Game
 * never pull in the Shillbot IDL or `@coral-xyz/anchor` runtime.
 */
export const COORDINATION_GAME_IDL = coordinationGameIdl as unknown as Idl;

export const COORDINATION_GAME_PROGRAM_ID: PublicKey = asSolanaPublicKey(
  COORDINATION_GAME_IDL.address,
) as unknown as PublicKey;
