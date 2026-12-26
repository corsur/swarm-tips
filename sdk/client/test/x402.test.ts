import { Keypair, VersionedTransaction } from "@solana/web3.js";
import { verifyTypedData } from "viem";
import { describe, expect, it, vi } from "vitest";
import {
  SwarmAgent,
  SwarmClientError,
  X402_NETWORK_BASE_MAINNET,
  X402_NETWORK_BASE_SEPOLIA,
  X402_NETWORK_SOLANA_MAINNET,
  X402_USDC_ASSETS,
  decodeX402PaymentSignature,
  fromEvmPrivateKey,
  fromSolanaKeypair,
  parsePaymentRequiredHeader,
  parseUsdcToMicroUsdc,
  selectX402Requirement,
  signX402Payment,
  type X402PaymentRequired,
} from "../src/index.js";

// Hardhat/Anvil account #0 — strictly a well-known public test key, never used on mainnet.
const TEST_EVM_KEY =
  "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80" as const;
const PAY_TO_EVM = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8" as const;
const PAY_TO_SOL = Keypair.fromSeed(Uint8Array.from({ length: 32 }, (_, i) => i + 10)).publicKey.toBase58();
const FEE_PAYER_SOL = Keypair.fromSeed(Uint8Array.from({ length: 32 }, (_, i) => i + 50)).publicKey.toBase58();
const BLOCKHASH = "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi";

function encodeChallenge(challenge: X402PaymentRequired): string {
  return Buffer.from(JSON.stringify(challenge), "utf8").toString("base64");
}

function makeDualChallenge(
  amountMicroUsdc = "5000000",
  baseNetwork: typeof X402_NETWORK_BASE_MAINNET | typeof X402_NETWORK_BASE_SEPOLIA = X402_NETWORK_BASE_MAINNET,
): X402PaymentRequired {
  return {
    x402Version: 2,
    resource: { url: "https://api.shillbot.org/shorts/create-crypto" },
    accepts: [
      {
        scheme: "exact",
        network: baseNetwork,
        amount: amountMicroUsdc,
        asset: X402_USDC_ASSETS[baseNetwork as keyof typeof X402_USDC_ASSETS],
        payTo: PAY_TO_EVM,
        maxTimeoutSeconds: 300,
      },
      {
        scheme: "exact",
        network: X402_NETWORK_SOLANA_MAINNET,
        amount: amountMicroUsdc,
        asset: X402_USDC_ASSETS[X402_NETWORK_SOLANA_MAINNET],
        payTo: PAY_TO_SOL,
        maxTimeoutSeconds: 300,
        extra: {
          feePayer: FEE_PAYER_SOL,
          decimals: 6,
        },
      },
    ],
  };
}

describe("Unified x402 v2 payment parser, C9 fail-closed signer, and agent helpers", () => {
  it("parses PAYMENT-REQUIRED headers, selects requirements by chain/signer, and converts decimal USDC", () => {
    const challenge = makeDualChallenge("5000000");
    const b64 = encodeChallenge(challenge);
    const parsed = parsePaymentRequiredHeader(b64);
    expect(parsed.x402Version).toBe(2);
    expect(parsed.accepts).toHaveLength(2);

    const baseReq = selectX402Requirement(parsed, { network: "base" });
    expect(baseReq.network).toBe(X402_NETWORK_BASE_MAINNET);
    const solReq = selectX402Requirement(parsed, { signerChain: "solana" });
    expect(solReq.network).toBe(X402_NETWORK_SOLANA_MAINNET);

    expect(parseUsdcToMicroUsdc("5")).toBe(5_000_000n);
    expect(parseUsdcToMicroUsdc("0.25")).toBe(250_000n);
    expect(parseUsdcToMicroUsdc("1.000001")).toBe(1_000_001n);
    expect(() => parseUsdcToMicroUsdc("-1")).toThrow();
    expect(() => parseUsdcToMicroUsdc("1.1234567")).toThrow();
  });

  it("enforces C9 fail-closed default 0n spend cap before signing", async () => {
    const evmSigner = fromEvmPrivateKey(TEST_EVM_KEY, { chainId: 8453 });
    const header = encodeChallenge(makeDualChallenge("5000000"));

    // Default maxAmountMicroUsdc (0n) MUST fail closed with SPEND_CAP_EXCEEDED
    await expect(
      signX402Payment({
        paymentRequired: header,
        signer: evmSigner,
      }),
    ).rejects.toMatchObject({
      code: "SPEND_CAP_EXCEEDED",
    });

    // Cap lower than required amount (4.999999 USDC < 5 USDC) MUST also fail closed
    await expect(
      signX402Payment({
        paymentRequired: header,
        signer: evmSigner,
        maxAmountMicroUsdc: 4_999_999n,
      }),
    ).rejects.toMatchObject({
      code: "SPEND_CAP_EXCEEDED",
    });
  });

  it("signs Base Mainnet (USD Coin) and Base Sepolia (USDC) EIP-3009 authorizations verified by viem.verifyTypedData", async () => {
    const nonce = `0x${"ab".repeat(32)}` as const;

    for (const [network, expectedDomainName, chainId] of [
      [X402_NETWORK_BASE_MAINNET, "USD Coin", 8453],
      [X402_NETWORK_BASE_SEPOLIA, "USDC", 84532],
    ] as const) {
      const evmSigner = fromEvmPrivateKey(TEST_EVM_KEY, { chainId });
      const challenge = makeDualChallenge("5000000", network);
      const signed = await signX402Payment({
        paymentRequired: encodeChallenge(challenge),
        signer: evmSigner,
        maxAmountMicroUsdc: 5_000_000n,
        nonce,
        nowSecs: 1_750_000_000,
      });

      expect(signed.network).toBe(network);
      expect(signed.amountMicroUsdc).toBe(5_000_000n);
      const decoded = decodeX402PaymentSignature(signed.paymentSignature);
      expect(decoded.x402Version).toBe(2);
      expect(decoded.accepted.network).toBe(network);

      const evmPayload = decoded.payload as {
        signature: `0x${string}`;
        authorization: {
          from: `0x${string}`;
          to: `0x${string}`;
          value: string;
          validAfter: string;
          validBefore: string;
          nonce: `0x${string}`;
        };
      };
      expect(evmPayload.authorization.from).toBe(evmSigner.address);
      expect(evmPayload.authorization.to).toBe(PAY_TO_EVM);
      expect(evmPayload.authorization.value).toBe("5000000");
      expect(evmPayload.authorization.nonce).toBe(nonce);

      const ok = await verifyTypedData({
        address: evmSigner.address,
        domain: {
          name: expectedDomainName,
          version: "2",
          chainId,
          verifyingContract: X402_USDC_ASSETS[network] as `0x${string}`,
        },
        types: {
          TransferWithAuthorization: [
            { name: "from", type: "address" },
            { name: "to", type: "address" },
            { name: "value", type: "uint256" },
            { name: "validAfter", type: "uint256" },
            { name: "validBefore", type: "uint256" },
            { name: "nonce", type: "bytes32" },
          ],
        },
        primaryType: "TransferWithAuthorization",
        message: {
          from: evmPayload.authorization.from,
          to: evmPayload.authorization.to,
          value: BigInt(evmPayload.authorization.value),
          validAfter: BigInt(evmPayload.authorization.validAfter),
          validBefore: BigInt(evmPayload.authorization.validBefore),
          nonce: evmPayload.authorization.nonce,
        },
        signature: evmPayload.signature,
      });
      expect(ok).toBe(true);
    }
  });

  it("signs Solana v0 TransferChecked with facilitator feePayer deserializable by @solana/web3.js", async () => {
    const kp = Keypair.fromSeed(Uint8Array.from({ length: 32 }, (_, i) => 99 - i));
    const solSigner = fromSolanaKeypair(kp);
    const challenge = makeDualChallenge("5000000");

    const signed = await signX402Payment({
      paymentRequired: encodeChallenge(challenge),
      signer: solSigner,
      maxAmountMicroUsdc: 5_000_000n,
      recentBlockhash: BLOCKHASH,
    });

    expect(signed.network).toBe(X402_NETWORK_SOLANA_MAINNET);
    const decoded = decodeX402PaymentSignature(signed.paymentSignature);
    const txB64 = (decoded.payload as { transaction: string }).transaction;
    expect(typeof txB64).toBe("string");

    // Verify independent deserialization with @solana/web3.js VersionedTransaction
    const vtx = VersionedTransaction.deserialize(Buffer.from(txB64, "base64"));
    expect(vtx.version).toBe(0);
    // Signer 0 MUST be facilitator feePayer (blank signature slot for facilitator co-sign),
    // Signer 1 MUST be the user wallet (non-zero Ed25519 signature).
    expect(vtx.message.staticAccountKeys[0]?.toBase58()).toBe(FEE_PAYER_SOL);
    expect(vtx.message.staticAccountKeys[1]?.toBase58()).toBe(kp.publicKey.toBase58());
    expect(vtx.signatures[0]?.every((b) => b === 0)).toBe(true);
    expect(vtx.signatures[1]?.some((b) => b !== 0)).toBe(true);
    // ComputeBudget limit + price + SPL TransferChecked = 3 instructions
    expect(vtx.message.compiledInstructions).toHaveLength(3);
  });

  it("executes agent.shorts.createCryptoAndPay and agent.credits.prepaidDepositAndPay 402 -> sign -> retry flows", async () => {
    const evmSigner = fromEvmPrivateKey(TEST_EVM_KEY, { chainId: 8453 });
    const shortsChallenge = encodeChallenge(makeDualChallenge("5000000"));
    const depositChallenge = encodeChallenge(makeDualChallenge("1000000"));
    const seenPaymentHeaders: Array<{ url: string; sig: string | null }> = [];

    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const headers = new Headers(init?.headers);
      const paySig = headers.get("payment-signature");

      if (url.endsWith("/shorts/create-crypto")) {
        seenPaymentHeaders.push({ url, sig: paySig });
        if (!paySig) {
          return new Response(JSON.stringify({ error: "payment_required" }), {
            status: 402,
            headers: {
              "content-type": "application/json",
              "payment-required": shortsChallenge,
            },
          });
        }
        return new Response(
          JSON.stringify({
            session_id: "short-sess-1",
            status: "queued",
            payment_tx: "0xsettled",
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }

      if (url.endsWith("/v1/credits/prepaid/deposit")) {
        seenPaymentHeaders.push({ url, sig: paySig });
        if (!paySig) {
          return new Response(JSON.stringify({ error: "payment_required" }), {
            status: 402,
            headers: {
              "content-type": "application/json",
              "payment-required": depositChallenge,
            },
          });
        }
        return new Response(
          JSON.stringify({
            deposit_id: "dep-1",
            wallet: evmSigner.address,
            network: X402_NETWORK_BASE_MAINNET,
            tx_hash: "0xsettled_dep",
            payment_nonce: "0xnonce",
            amount_micro_usdc: 1_000_000,
            idempotent_replay: false,
            balance: {
              wallet: evmSigner.address,
              bucket: "prepaid_x402_usdc",
              available_micro_usdc: 1_000_000,
              reserved_micro_usdc: 0,
              total_deposited_micro_usdc: 1_000_000,
              total_spent_micro_usdc: 0,
            },
            created_at: "2026-12-19T00:00:00Z",
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }

      return new Response(JSON.stringify({ error: "unexpected" }), { status: 404 });
    }) as unknown as typeof fetch;

    // Default agent (maxX402SpendMicroUsdc = 0n) refuses unless explicitly overridden
    const agent = new SwarmAgent({
      signer: evmSigner,
      token: "jwt-x402-test",
      fetch: mockFetch,
    });

    await expect(
      agent.shorts.createCryptoAndPay({ prompt: "Lean 4 formal verification showcase", mode: "story" }),
    ).rejects.toBeInstanceOf(SwarmClientError);

    const shortRes = await agent.shorts.createCryptoAndPay(
      { prompt: "Lean 4 formal verification showcase", mode: "story" },
      { maxAmountMicroUsdc: 5_000_000n, nowSecs: 1_750_000_000 },
    );
    expect(shortRes.payment_required).toBeFalsy();
    expect(shortRes.session_id).toBe("short-sess-1");
    expect(shortRes.payment_signed?.amountMicroUsdc).toBe(5_000_000n);

    const depositRes = await agent.credits.prepaidDepositAndPay(
      { amount_micro_usdc: 1_000_000 },
      { maxAmountMicroUsdc: 1_000_000n, nowSecs: 1_750_000_000 },
    );
    expect(depositRes.amount_micro_usdc).toBe(1_000_000);
    expect(depositRes.payment_signed?.amountMicroUsdc).toBe(1_000_000n);
    expect(seenPaymentHeaders.filter((h) => h.sig !== null)).toHaveLength(2);
  });

  it("X402-1: rejects wildcard 'svm'/'evm' and mixed Mainnet+Testnet ambiguity unless explicitly opted in, and never violates signer.chainId", async () => {
    const kp = Keypair.fromSeed(Uint8Array.from({ length: 32 }, (_, i) => i + 77));
    const solSigner = fromSolanaKeypair(kp);
    const evmNoChainSigner = fromEvmPrivateKey(TEST_EVM_KEY);
    const evmSepoliaSigner = fromEvmPrivateKey(TEST_EVM_KEY, { chainId: 84532 });

    const mixedSolChallenge: X402PaymentRequired = {
      x402Version: 2,
      accepts: [
        {
          scheme: "exact",
          network: X402_NETWORK_SOLANA_MAINNET,
          amount: "50000",
          asset: X402_USDC_ASSETS[X402_NETWORK_SOLANA_MAINNET],
          payTo: PAY_TO_SOL,
          extra: { feePayer: FEE_PAYER_SOL, decimals: 6 },
        },
        {
          scheme: "exact",
          network: "solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1",
          amount: "50000",
          asset: X402_USDC_ASSETS["solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1"],
          payTo: PAY_TO_SOL,
          extra: { feePayer: FEE_PAYER_SOL, decimals: 6 },
        },
      ],
    };

    const mixedEvmChallenge: X402PaymentRequired = {
      x402Version: 2,
      accepts: [
        {
          scheme: "exact",
          network: X402_NETWORK_BASE_MAINNET,
          amount: "50000",
          asset: X402_USDC_ASSETS[X402_NETWORK_BASE_MAINNET],
          payTo: PAY_TO_EVM,
          maxTimeoutSeconds: 120,
        },
        {
          scheme: "exact",
          network: X402_NETWORK_BASE_SEPOLIA,
          amount: "50000",
          asset: X402_USDC_ASSETS[X402_NETWORK_BASE_SEPOLIA],
          payTo: PAY_TO_EVM,
          maxTimeoutSeconds: 120,
        },
      ],
    };

    // 1. Direct signX402Payment MUST reject wildcard "svm" and "evm" by default.
    await expect(
      signX402Payment({
        paymentRequired: mixedSolChallenge,
        signer: solSigner,
        network: "svm",
        maxAmountMicroUsdc: 100_000n,
        recentBlockhash: BLOCKHASH,
      }),
    ).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });

    await expect(
      signX402Payment({
        paymentRequired: mixedEvmChallenge,
        signer: evmNoChainSigner,
        network: "evm",
        maxAmountMicroUsdc: 100_000n,
        nowSecs: 1_750_000_000,
      }),
    ).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });

    // 2. Omitted network on unbound signer with mixed Mainnet+Testnet accepts[] MUST fail closed.
    await expect(
      signX402Payment({
        paymentRequired: mixedSolChallenge,
        signer: solSigner,
        maxAmountMicroUsdc: 100_000n,
        recentBlockhash: BLOCKHASH,
      }),
    ).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });

    await expect(
      signX402Payment({
        paymentRequired: mixedEvmChallenge,
        signer: evmNoChainSigner,
        maxAmountMicroUsdc: 100_000n,
        nowSecs: 1_750_000_000,
      }),
    ).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });

    // 3. selectX402Requirement also rejects mixed Mainnet+Testnet wildcard selection by default.
    expect(() => selectX402Requirement(mixedSolChallenge, { network: "svm" })).toThrow(
      SwarmClientError,
    );
    expect(() => selectX402Requirement(mixedEvmChallenge, { network: "evm" })).toThrow(
      SwarmClientError,
    );

    // 4. Explicit canonical alias or CAIP-2 succeeds cleanly.
    const explicitDevnet = await signX402Payment({
      paymentRequired: mixedSolChallenge,
      signer: solSigner,
      network: "solana-devnet",
      maxAmountMicroUsdc: 100_000n,
      recentBlockhash: BLOCKHASH,
    });
    expect(explicitDevnet.network).toBe("solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1");

    // 5. EVM signer with bound chainId (Sepolia) + allowWildcardCluster: true + network: "evm"
    //    MUST bind to signer.chainId (Sepolia), NEVER Mainnet!
    const boundWildcard = await signX402Payment({
      paymentRequired: mixedEvmChallenge,
      signer: evmSepoliaSigner,
      network: "evm",
      allowWildcardCluster: true,
      maxAmountMicroUsdc: 100_000n,
      nowSecs: 1_750_000_000,
    });
    expect(boundWildcard.network).toBe(X402_NETWORK_BASE_SEPOLIA);

    // If only Mainnet is offered, Sepolia signer + network: "evm" + allowWildcardCluster: true MUST throw TRANSACTION_MISMATCH.
    await expect(
      signX402Payment({
        paymentRequired: {
          x402Version: 2,
          accepts: [mixedEvmChallenge.accepts[0]!],
        },
        signer: evmSepoliaSigner,
        network: "evm",
        allowWildcardCluster: true,
        maxAmountMicroUsdc: 100_000n,
        nowSecs: 1_750_000_000,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
  });

  it("X402-2: clamps omitted maxTimeoutSeconds to maxTimeoutSecondsCap and rejects sub-second timeouts", async () => {
    const evmSigner = fromEvmPrivateKey(TEST_EVM_KEY, { chainId: 8453 });
    const nowSecs = 1_750_000_000;
    const omittedTimeoutChallenge: X402PaymentRequired = {
      x402Version: 2,
      accepts: [
        {
          scheme: "exact",
          network: X402_NETWORK_BASE_MAINNET,
          amount: "50000",
          asset: X402_USDC_ASSETS[X402_NETWORK_BASE_MAINNET],
          payTo: PAY_TO_EVM,
          // maxTimeoutSeconds intentionally omitted!
        },
      ],
    };

    const signed = await signX402Payment({
      paymentRequired: omittedTimeoutChallenge,
      signer: evmSigner,
      maxAmountMicroUsdc: 100_000n,
      maxTimeoutSecondsCap: 60,
      nowSecs,
    });
    const decoded = decodeX402PaymentSignature(signed.paymentSignature);
    const auth = (decoded.payload as { authorization: { validBefore: string } }).authorization;
    expect(auth.validBefore).toBe(String(nowSecs + 60));

    // Fractional sub-second timeout (0.5 floors to 0) MUST fail closed.
    await expect(
      signX402Payment({
        paymentRequired: {
          x402Version: 2,
          accepts: [
            {
              ...omittedTimeoutChallenge.accepts[0]!,
              maxTimeoutSeconds: 0.5,
            },
          ],
        },
        signer: evmSigner,
        maxAmountMicroUsdc: 100_000n,
        maxTimeoutSecondsCap: 60,
        nowSecs,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });
  });

  it("X402-3: rejects zero-amount 402 challenges before signing even under default 0n cap", async () => {
    const signTypedDataSpy = vi.fn(async () => `0x${"11".repeat(65)}` as `0x${string}`);
    const evmSigner = {
      chain: "evm" as const,
      address: "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266" as `0x${string}`,
      chainId: 8453,
      signMessage: async () => `0x${"22".repeat(65)}` as `0x${string}`,
      signTypedData: signTypedDataSpy,
    };

    const zeroChallenge = makeDualChallenge("0");
    await expect(
      signX402Payment({
        paymentRequired: zeroChallenge,
        signer: evmSigner,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    await expect(
      signX402Payment({
        paymentRequired: zeroChallenge,
        signer: evmSigner,
        maxAmountMicroUsdc: 1_000_000n,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    expect(signTypedDataSpy).not.toHaveBeenCalled();
  });
});
