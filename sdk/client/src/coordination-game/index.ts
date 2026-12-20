export {
  COORDINATION_GAME_IDL,
  COORDINATION_GAME_IDL as IDL,
  COORDINATION_GAME_PROGRAM_ID,
} from "../contracts/coordination-game.js";
export type { CoordinationGame } from "../contracts/coordination-game.js";
export * from "./outcome-oracle.js";
export * from "./battery.js";
export * from "./protocol.js";
export * from "./chains.js";
export type {
  EvmGameJoinInput,
  XLegPayload,
  XMatchPayload,
  XOutcomeCertPayload,
  XQueueJoinInput,
  XSettleSigsResponse,
  XSolSettleTxResponse,
} from "./api.js";
