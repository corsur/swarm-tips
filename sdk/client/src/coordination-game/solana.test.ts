import { describe, expect, it, vi } from "vitest";
import { Keypair, SystemProgram, type Connection } from "@solana/web3.js";
import {
  CoordinationGameSolanaClient,
  sessionBalanceFloor,
  sessionFundLamports,
} from "./solana.js";

describe("CoordinationGameSolanaClient", () => {
  it("builds the wallet-funded session setup with an auth memo", async () => {
    const wallet = Keypair.generate();
    const session = Keypair.generate();
    const connection = {
      getAccountInfo: vi.fn(async () => ({ data: new Uint8Array() })),
    } as unknown as Connection;
    const client = new CoordinationGameSolanaClient({
      connection,
      wallet: {
        publicKey: wallet.publicKey,
        signTransaction: async (transaction) => transaction,
      },
    });
    const validNonce = "a".repeat(64);
    const transaction = await client.buildSessionSetupTransaction({
      sessionPublicKey: session.publicKey,
      lamports: 20,
      memoNonce: validNonce,
    });
    expect(transaction.instructions).toHaveLength(2);
    expect(transaction.instructions[0].programId.equals(SystemProgram.programId)).toBe(true);
    expect(new TextDecoder().decode(transaction.instructions[1].data)).toBe(validNonce);

    // W3-AUTH-02: reject non-64-hex / arbitrary prose / empty / control-char memoNonces
    for (const badNonce of [
      "",
      "nonce-1",
      "swarm-attr-v1:referrer=attacker",
      `${"a".repeat(63)}g`,
      `${"a".repeat(64)}\n`,
      "a".repeat(65),
    ]) {
      await expect(
        client.buildSessionSetupTransaction({
          sessionPublicKey: session.publicKey,
          lamports: 20,
          memoNonce: badNonce,
        }),
      ).rejects.toMatchObject({
        code: "INVALID_ARGUMENT",
        operation: "solana.buildSessionSetupTransaction",
      });
    }
  });

  it("derives funding and balance floors from the live stake", () => {
    expect(sessionFundLamports(68_500_000n)).toBe(78_500_000);
    expect(sessionBalanceFloor(68_500_000n)).toBe(73_500_000);
  });

  it("uses an injected clock/sleep boundary while polling confirmations", async () => {
    const getSignatureStatus = vi
      .fn()
      .mockResolvedValueOnce({ value: null })
      .mockResolvedValueOnce({ value: { confirmationStatus: "confirmed" } });
    const client = new CoordinationGameSolanaClient({
      connection: { getSignatureStatus } as unknown as Connection,
    });
    const sleep = vi.fn(async () => undefined);
    await client.waitForSignature("sig", { attempts: 2, intervalMs: 1, sleep });
    expect(sleep).toHaveBeenCalledTimes(2);
  });

  it("throws TRANSACTION_FAILED (not CHAIN_ERROR) when waitForSignature observes an on-chain err (regression c168f181)", async () => {
    const getSignatureStatus = vi.fn(async () => ({
      value: { err: { InstructionError: [0, { Custom: 6001 }] } },
    }));
    const client = new CoordinationGameSolanaClient({
      connection: { getSignatureStatus } as unknown as Connection,
    });
    const sleep = vi.fn(async () => undefined);
    await expect(
      client.waitForSignature("failed-sig", { attempts: 1, intervalMs: 1, sleep }),
    ).rejects.toMatchObject({
      code: "TRANSACTION_FAILED",
      operation: "solana.waitForSignature",
    });
  });

  it("throws TRANSACTION_FAILED (not CHAIN_ERROR) when signBroadcastAndConfirm receives a failed confirmation (regression c168f181)", async () => {
    const wallet = Keypair.generate();
    const connection = {
      getAccountInfo: vi.fn(async () => ({ data: new Uint8Array() })),
      getLatestBlockhash: vi.fn(async () => ({
        blockhash: "11111111111111111111111111111111",
        lastValidBlockHeight: 100,
      })),
      sendRawTransaction: vi.fn(async () => "failed-tx-sig"),
      confirmTransaction: vi.fn(async () => ({
        value: { err: { InstructionError: [0, "Custom"] } },
      })),
    } as unknown as Connection;
    const client = new CoordinationGameSolanaClient({
      connection,
      wallet: {
        publicKey: wallet.publicKey,
        signTransaction: async (tx) => {
          if ("partialSign" in tx) {
            tx.partialSign(wallet);
          } else {
            tx.sign([wallet]);
          }
          return tx;
        },
      },
    });
    const tx = await client.buildSessionSetupTransaction({
      sessionPublicKey: Keypair.generate().publicKey,
      lamports: 20,
      memoNonce: "a".repeat(64),
    });
    tx.recentBlockhash = "11111111111111111111111111111111";
    tx.feePayer = wallet.publicKey;
    await expect(client.signBroadcastAndConfirm(tx)).rejects.toMatchObject({
      code: "TRANSACTION_FAILED",
      operation: "solana.signBroadcastAndConfirm",
    });
  });
});
