export class CliUsageError extends Error {
  readonly exitCode = 2;

  constructor(message: string) {
    super(message);
    this.name = "CliUsageError";
  }
}

const FORBIDDEN_SECRET_FLAGS = [
  "--private-key",
  "--secret-key",
  "--mnemonic",
  "--seed",
  "--invite-token",
] as const;

/**
 * C6 CLI security invariant: reject raw secret material passed on argv
 * (visible to `ps` and shell history) without ever echoing the secret value.
 */
export function assertNoSecretCliFlags(argv: readonly string[]): void {
  for (const arg of argv) {
    const lower = arg.toLowerCase();
    for (const forbidden of FORBIDDEN_SECRET_FLAGS) {
      if (lower === forbidden || lower.startsWith(`${forbidden}=`)) {
        const hint =
          forbidden === "--invite-token"
            ? `Pass --invite-file <path> (chmod 600), set SWARM_NETWORK_INVITE, or pipe the token via stdin.`
            : `Pass --keypair-file <path> (chmod 600) or set SWARM_SOLANA_KEYPAIR_PATH, SWARM_SOLANA_SECRET_KEY, or SWARM_EVM_PRIVATE_KEY.`;
        throw new CliUsageError(
          `Refusing ${forbidden} on the command line (argv is visible in process listings and shell history). ${hint}`,
        );
      }
    }
  }
}
