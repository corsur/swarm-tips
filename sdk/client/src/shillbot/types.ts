/**
 * Zero-Web3 pure TypeScript types and Base58 program ID string constants shared
 * across `@swarm-tips/client/shillbot/api` (pure HTTP) and `@swarm-tips/client/shillbot` (Web3).
 */

import { PLATFORM_CONSTANTS } from "../generated/platform-constants.js";

export const SCHEMA_VERSION = "swarm.shillbot.transaction-intent/v1" as const;

export const COMPUTE_BUDGET_PROGRAM_ID_STR =
  "ComputeBudget111111111111111111111111111111" as const;
export const SECP256K1_PROGRAM_ID_STR =
  "KeccakSecp256k11111111111111111111111111111" as const;
export const EXTENSION_CREDIT_PROGRAM_ID_STR =
  PLATFORM_CONSTANTS.programs.extension_credit_sol;
export const EXTENSION_REGISTRY_PROGRAM_ID_STR =
  PLATFORM_CONSTANTS.programs.extension_registry_sol;

export type Action =
  | "create"
  | "claim"
  | "submit"
  | "approve"
  | "verify"
  | "finalize"
  | "expire";

export type Risk = "earn" | "spend" | "escrow_control";
export type Network = "mainnet" | "devnet";
export type TransactionVersion = "legacy" | "v0";
export type ExpireTaskState = "open" | "claimed" | "submitted" | "approved";

export interface TransactionIntent {
  version: typeof SCHEMA_VERSION;
  action: Action;
  network: Network;
  wallet: string;
  task_pda: string;
  program_id: string;
  fee_payer: string;
  accounts: string[];
  signers: string[];
  movements: Array<{
    asset: string;
    from: string;
    to: string;
    amount?: string;
    condition: string;
  }>;
  risk: Risk;
  arguments: Record<string, string | number | boolean>;
  digest: string;
}

export interface TransactionInspection {
  version: TransactionVersion;
  fee_payer: string;
  signers: string[];
  instructions: Array<{
    program_id: string;
    accounts: string[];
    data_base64: string;
  }>;
}

export interface PreparedTransactionExpectation {
  action: Action;
  network: "mainnet" | "devnet";
  wallet: string;
  taskPda?: string;
  feePayer?: string;
  sponsor?: string;
  /** Optional alias for pinning an authorized onboarding/recoup backer pubkey. */
  backer?: string;
  payoutTo?: string;
  expireTaskState?: ExpireTaskState;
  oracleAuthority?: string;
  escrowLamports?: bigint;
  contentId?: string;
  maxComputeUnitPriceMicroLamports?: bigint;
  allowedProgramIds?: string[];
}
