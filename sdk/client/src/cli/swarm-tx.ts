#!/usr/bin/env node
import { readFile } from "node:fs/promises";
import {
  buildTransaction,
  inspectTransaction,
  signAndBroadcast,
  verifyIntent,
  type BuildRequest,
  type TransactionIntent,
} from "../shillbot/index.js";
import { createSolanaJsonRpcClient } from "../solana/primitives.js";
import { CliUsageError, assertNoSecretCliFlags } from "./usage.js";

async function input(): Promise<Record<string, unknown>> {
  const path = process.argv[3];
  const raw = path
    ? await readFile(path, "utf8")
    : await new Promise<string>((resolve, reject) => {
        const chunks: Buffer[] = [];
        process.stdin.on("data", (chunk) => chunks.push(Buffer.from(chunk)));
        process.stdin.on("end", () =>
          resolve(Buffer.concat(chunks).toString("utf8"))
        );
        process.stdin.on("error", reject);
      });
  return JSON.parse(raw) as Record<string, unknown>;
}

async function main(): Promise<void> {
  assertNoSecretCliFlags(process.argv.slice(2));
  const command = process.argv[2];
  const value = await input();
  if (command === "build") {
    process.stdout.write(
      `${JSON.stringify(buildTransaction(value as unknown as BuildRequest))}\n`
    );
    return;
  }
  if (command === "inspect") {
    process.stdout.write(
      `${JSON.stringify(inspectTransaction(String(value.transaction)))}\n`
    );
    return;
  }
  if (command === "verify") {
    if (
      typeof value.transaction !== "string" ||
      !value.transaction.trim() ||
      !value.intent ||
      typeof value.intent !== "object" ||
      Array.isArray(value.intent)
    ) {
      throw new CliUsageError(
        "swarm-tx verify requires JSON input with string `transaction` and object `intent`"
      );
    }
    const intent = value.intent as unknown as TransactionIntent;
    if (value.wallet !== undefined && String(value.wallet) !== intent.wallet) {
      throw new Error(
        `intent wallet "${String(intent.wallet)}" differs from expected wallet "${String(value.wallet)}"`
      );
    }
    const result = verifyIntent(value.transaction, intent);
    process.stdout.write(
      `${JSON.stringify({ valid: true, inspection: result })}\n`
    );
    return;
  }
  if (command === "broadcast") {
    const connection = createSolanaJsonRpcClient(String(value.rpcUrl));
    // Broadcast accepts only an already-signed wire transaction. The callback
    // returns it unchanged; the SDK never reads private-key files.
    const signature = await signAndBroadcast(
      connection,
      String(value.transaction),
      async (transaction) => transaction
    );
    process.stdout.write(`${JSON.stringify({ signature })}\n`);
    return;
  }
  throw new Error(
    "usage: swarm-tx <build|inspect|verify|broadcast> [input.json]; otherwise JSON is read from stdin"
  );
}

main().then(
  () => {
    if (process.stdout.writableNeedDrain) {
      process.stdout.once("drain", () => process.exit(0));
      return;
    }
    process.exit(0);
  },
  (error: unknown) => {
    process.stderr.write(
      `${error instanceof Error ? error.message : String(error)}\n`
    );
    const exitCode = error instanceof CliUsageError ? error.exitCode : 1;
    process.exit(exitCode);
  }
);
