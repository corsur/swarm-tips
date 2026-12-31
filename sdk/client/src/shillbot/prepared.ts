import type { BlockhashWithExpiryBlockHeight, Connection } from "@solana/web3.js";
import { SwarmClientError } from "../errors.js";
import type { FetchLike } from "../http.js";
import { assertSolanaConnectionMatchesNetwork } from "../solana/primitives.js";
import {
  EXTENSION_CREDIT_PROGRAM_ID,
  signAndBroadcast,
  type WalletSignCallback,
} from "./index.js";
import type { PreparedTransactionExpectation, TransactionInspection } from "./types.js";
import {
  MAX_COMPUTE_UNIT_LIMIT,
  MAX_COMPUTE_UNIT_PRICE_MICROLAMPORTS,
  PINNED_ONBOARDING_BACKER,
  SHILLBOT_INSTRUCTION_SPECS,
  deriveAdvancePda,
  validateComputeBudgetInstruction,
  validateComputeBudgetInstructions,
  verifyBuiltTransaction,
  type AuthoritySlotRule,
  type ExpireTaskState,
  type ShillbotInstructionName,
  type ShillbotInstructionSpec,
  type VerifyBuiltTransactionExpectation,
} from "./verify-tx.js";

export {
  EXTENSION_CREDIT_PROGRAM_ID,
  MAX_COMPUTE_UNIT_LIMIT,
  MAX_COMPUTE_UNIT_PRICE_MICROLAMPORTS,
  PINNED_ONBOARDING_BACKER,
  SHILLBOT_INSTRUCTION_SPECS,
  deriveAdvancePda,
  validateComputeBudgetInstruction,
  validateComputeBudgetInstructions,
  verifyBuiltTransaction,
  type AuthoritySlotRule,
  type ExpireTaskState,
  type PreparedTransactionExpectation,
  type ShillbotInstructionName,
  type ShillbotInstructionSpec,
  type VerifyBuiltTransactionExpectation,
};

/**
 * Fail-closed local validation for a server-prepared Shillbot transaction.
 * The network is an explicit part of the expectation; callers must construct
 * their Connection for that same network before signing.
 */
export function validatePreparedTransaction(
  encoded: string,
  expected: PreparedTransactionExpectation,
): TransactionInspection {
  return verifyBuiltTransaction(encoded, expected, "shillbot.validatePreparedTransaction");
}

export async function signBroadcastPreparedTransaction(input: {
  connection: Connection;
  transaction: string;
  expected: PreparedTransactionExpectation;
  sign: WalletSignCallback;
  confirmation?: BlockhashWithExpiryBlockHeight;
  timeoutMs?: number;
  allowLocalnetGenesis?: boolean;
  fetchImpl?: FetchLike;
  rpcUrl?: string;
  setTimeout?: typeof globalThis.setTimeout;
  clearTimeout?: typeof globalThis.clearTimeout;
}): Promise<string> {
  validatePreparedTransaction(input.transaction, input.expected);
  await assertSolanaConnectionMatchesNetwork(
    input.connection as unknown as {
      getGenesisHash?: () => Promise<string>;
      rpcEndpoint?: string;
    },
    input.expected.network,
    {
      allowLocalnetGenesis: input.allowLocalnetGenesis,
      fetchImpl: input.fetchImpl,
      rpcUrl: input.rpcUrl,
    },
  );
  const timeoutMs = input.timeoutMs ?? 60_000;
  let timeout: ReturnType<typeof globalThis.setTimeout> | undefined;
  try {
    return await Promise.race([
      signAndBroadcast(input.connection, input.transaction, input.sign, input.confirmation),
      new Promise<never>((_, reject) => {
        timeout = (input.setTimeout ?? globalThis.setTimeout)(
          () =>
            reject(
              new SwarmClientError({
                code: "TIMEOUT",
                operation: "shillbot.signBroadcastPreparedTransaction",
                message: `Transaction did not confirm within ${timeoutMs}ms`,
                retryable: true,
              }),
            ),
          timeoutMs,
        );
      }),
    ]);
  } finally {
    if (timeout !== undefined) (input.clearTimeout ?? globalThis.clearTimeout)(timeout);
  }
}
