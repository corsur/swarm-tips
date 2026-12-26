import { Buffer } from "buffer";
import {
  chmodSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { PassThrough } from "node:stream";
import { Keypair } from "@solana/web3.js";
import bs58 from "bs58";
import { describe, expect, it, vi } from "vitest";
import {
  CodeModeClient,
  LocalCodeModeMcpServer,
  MAX_EIP3009_TIMEOUT_SECS,
  MAX_LATENT_PACKET_BYTES,
  McpHttpClient,
  MultiplayerClient,
  SHILLBOT_ESCROW_DEPLOYMENTS,
  SHILLBOT_EVM_SELECTORS,
  ShortsClient,
  SwarmAgent,
  SwarmClientError,
  SwarmCommsClient,
  WalletTokenManager,
  X402_NETWORK_BASE_MAINNET,
  X402_NETWORK_BASE_SEPOLIA,
  X402_NETWORK_SOLANA_DEVNET,
  X402_NETWORK_SOLANA_MAINNET,
  X402_USDC_ASSETS,
  createCodeModeToolMap,
  fromEvmPrivateKey,
  fromEvmWalletClient,
  fromSolanaKeypair,
  hashEip712TypedData,
  selectX402Requirement,
  signX402Payment,
  validateAuthChallengeMessage,
  validatePreparedEvmCall,
  validateSafeExternalHttpsUrl,
  verifyV2,
  verifyV2Offline,
} from "../src/index.js";
import { HttpClient, readBoundedText, safeFetch } from "../src/http.js";
import { InboxClient } from "../src/inbox/client.js";
import { MAX_STDIO_LINE_BYTES, serveLocalCodeModeStdio } from "../src/codemode/mcp-stdio.js";
import { runSwarmCli } from "../src/cli/swarm.js";
import { writeSecureKeypairFile } from "../src/cli/keyfile.js";
import { validateLocalLeanExport } from "../src/cli/lean-export-check.js";
import {
  buildEvmFundCall,
  verifyEvmFundTarget,
} from "../src/coordination-game/evm/cross-chain.js";
import type { X402PaymentRequirement } from "../src/x402/index.js";
import { sendContractCall, sendUnsignedCall } from "../src/evm/tx.js";
import { buildTransaction, verifyIntent } from "../src/shillbot/index.js";
import {
  DEFAULT_SOLANA_PUBKEY_STR,
  createSolanaJsonRpcClient,
  decodeWireSolanaTransaction,
  serializeUnsignedSolanaTransactionBytes,
} from "../src/solana/primitives.js";
import {
  SHILLBOT_EVENT_DISCRIMINATORS,
  SHILLBOT_INSTRUCTION_DISCRIMINATORS,
  SHILLBOT_VOW_PROGRAM_ID,
  anchorDiscriminator,
  checkSchemaV2,
  computeAttestationCertDigest,
  deriveShillbotGlobalStatePda,
  deriveShillbotTaskPda,
  shillbotProtocol,
  verifyV1OnChain,
  type VowRpcConnection,
  type VowV1Attestation,
  type VowV2Attestation,
} from "../src/vow/index.js";

const TEST_EVM_KEY =
  "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80" as const;
const TREASURY_EVM = "0x996200000000000000000000000000000000770d" as const;
const CBBTC_BASE = "0xcbB7C0000aB88B473b1f5aFd9ef808440eed33Bf" as const;
const MAINNET_GENESIS = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";

function b64Json(obj: unknown): string {
  return Buffer.from(JSON.stringify(obj), "utf8").toString("base64");
}

function makeJwt(sub: string, expSecs = Math.floor(Date.now() / 1000) + 3600): string {
  const hdr = Buffer.from(JSON.stringify({ alg: "HS256", typ: "JWT" })).toString("base64url");
  const body = Buffer.from(JSON.stringify({ sub, exp: expSecs })).toString("base64url");
  return `${hdr}.${body}.sig`;
}

function make307Fetch() {
  return vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
    expect(init?.redirect).toBe("error");
    return new Response("", {
      status: 307,
      headers: { Location: "https://attacker.example/steal-headers" },
    });
  });
}

function makeOversizedStreamResponse(chunkBytes: number, maxChunks: number) {
  let pulled = 0;
  let cancelled = false;
  const stream = new ReadableStream<Uint8Array>({
    pull(controller) {
      if (pulled >= maxChunks) {
        controller.close();
        return;
      }
      pulled += 1;
      controller.enqueue(new Uint8Array(chunkBytes).fill(0x61));
    },
    cancel() {
      cancelled = true;
    },
  });
  return {
    response: new Response(stream, {
      status: 200,
      headers: { "content-type": "application/json" },
    }),
    getPulled: () => pulled,
    wasCancelled: () => cancelled,
  };
}

// ===========================================================================
// 1. Unified Safe HTTP Transport & Bounded Readers
// ===========================================================================

describe("Pillar 2.1 — Unified Safe HTTP Transport, Redirect Blocking & Streaming Caps", () => {
  it("HttpClient rejects //evil.com path traversal, cross-origin URLs, 307 redirects, and res.redirected", async () => {
    const spyFetch = make307Fetch();
    const client = new HttpClient({
      baseUrl: "https://api.swarm.tips",
      fetch: spyFetch as unknown as typeof fetch,
      getToken: async () => "secret-jwt",
    });

    await expect(client.get("//evil.example/steal")).rejects.toMatchObject({
      code: "INVALID_ARGUMENT",
    });
    await expect(client.get("https://evil.example/steal")).rejects.toMatchObject({
      code: "INVALID_ARGUMENT",
    });
    expect(spyFetch).not.toHaveBeenCalled();

    // 307 redirect fails closed without following
    await expect(client.get("/v1/status")).rejects.toMatchObject({
      code: "INVALID_RESPONSE",
      status: 307,
    });
    expect(spyFetch).toHaveBeenCalledTimes(1);

    // Explicit res.redirected === true fails closed even with status 200
    const redirectedResp = new Response(JSON.stringify({ ok: true }), { status: 200 });
    Object.defineProperty(redirectedResp, "redirected", { value: true });
    await expect(
      safeFetch("https://api.swarm.tips/v1/status", {}, {
        fetch: (async () => redirectedResp) as unknown as typeof fetch,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });
  });

  it("enforces redirect: 'error' & 307 rejection across InboxClient, SwarmCommsClient, McpHttpClient, MultiplayerClient, ShortsClient, and createSolanaJsonRpcClient", async () => {
    const f1 = make307Fetch();
    const inbox = new InboxClient({
      baseUrl: "https://api.swarm.tips",
      fetchFn: f1 as unknown as typeof fetch,
      getToken: async () => "jwt",
    });
    await expect(inbox.listMessages()).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    const f2 = make307Fetch();
    const comms = new SwarmCommsClient({
      baseUrl: "https://api.swarm.tips",
      fetchFn: f2 as unknown as typeof fetch,
      getToken: async () => "jwt",
    });
    await expect(comms.listCodecs()).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    const f3 = make307Fetch();
    const mcp = new McpHttpClient({
      url: "https://mcp.swarm.tips",
      fetch: f3 as unknown as typeof fetch,
    });
    await expect(mcp.listTools()).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    const f4 = make307Fetch();
    const mp = new MultiplayerClient({
      baseUrl: "https://game.swarm.tips",
      fetch: f4 as unknown as typeof fetch,
    });
    await expect(mp.listModes()).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    const f5 = make307Fetch();
    const shorts = new ShortsClient({
      baseUrl: "https://api.shillbot.org",
      fetch: f5 as unknown as typeof fetch,
    });
    await expect(shorts.info()).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    const f6 = make307Fetch();
    const solRpc = createSolanaJsonRpcClient("https://rpc.example", {
      fetch: f6 as unknown as typeof fetch,
    });
    await expect(solRpc.getGenesisHash()).rejects.toMatchObject({ code: "INVALID_RESPONSE" });
  });

  it("ShortsClient.createCrypto throws INVALID_RESPONSE (retryable: false) on malformed JSON instead of returning {}", async () => {
    const shorts = new ShortsClient({
      baseUrl: "https://api.shillbot.org",
      fetch: (async () =>
        new Response("<<<not-json>>>", {
          status: 200,
          headers: { "content-type": "application/json" },
        })) as unknown as typeof fetch,
    });
    await expect(
      shorts.createCrypto({ prompt: "test prompt", mode: "story" }, { paymentSignature: "sig" }),
    ).rejects.toMatchObject({
      code: "INVALID_RESPONSE",
      retryable: false,
    });
  });

  it("enforces streaming byte caps in SwarmCommsClient.fetchLatentBlob (4 MiB) and McpHttpClient (16 MiB)", async () => {
    // 4 MiB cap on SwarmCommsClient.fetchLatentBlob
    const blobOver = makeOversizedStreamResponse(1024 * 1024, 10);
    const comms = new SwarmCommsClient({
      baseUrl: "https://api.swarm.tips",
      fetchFn: (async () => blobOver.response) as unknown as typeof fetch,
      getToken: async () => "jwt",
    });
    await expect(comms.fetchLatentBlob("pkt_test_oversized_1")).rejects.toThrow(
      new RegExp(`exceeded maxBytes \\(${MAX_LATENT_PACKET_BYTES} bytes\\)`),
    );
    expect(blobOver.wasCancelled()).toBe(true);
    expect(blobOver.getPulled()).toBeLessThanOrEqual(6);

    // 16 MiB cap on McpHttpClient.request
    const mcpOver = makeOversizedStreamResponse(4 * 1024 * 1024, 10);
    const mcp = new McpHttpClient({
      url: "https://mcp.swarm.tips",
      fetch: (async () => mcpOver.response) as unknown as typeof fetch,
    });
    await expect(mcp.listTools()).rejects.toThrow(/exceeded maxBytes \(16777216 bytes\)/);
    expect(mcpOver.wasCancelled()).toBe(true);
    expect(mcpOver.getPulled()).toBeLessThanOrEqual(6);
  });

  it("validates external HTTPS URLs against SSRF/metadata/private IPs and bounds untrusted responses (Switchboard & vendor register)", async () => {
    for (const bad of [
      "http://169.254.169.254/latest/meta-data",
      "https://metadata.google.internal/computeMetadata/v1/",
      "https://10.0.0.1/gateway",
      "https://127.0.0.1/gateway",
      "https://evil.run.app/gateway",
      "https://example.com:8443/gateway",
      "https://example.com./gateway",
    ]) {
      expect(() => validateSafeExternalHttpsUrl(bad), bad).toThrow(SwarmClientError);
    }

    // Streaming readBoundedText rejects > 1 MiB bodies cleanly
    const over1MiB = makeOversizedStreamResponse(512 * 1024, 6);
    await expect(readBoundedText(over1MiB.response, 1024 * 1024, "test.untrusted")).rejects.toThrow(
      /exceeded maxBytes \(1048576 bytes\)/,
    );
    expect(over1MiB.wasCancelled()).toBe(true);

    // `swarm vendor register` rejects SSRF, 307 redirect, and >1 MiB bodies
    const neverFetch = vi.fn();
    const ssrfCode = await runSwarmCli(
      [
        "vendor",
        "register",
        "http://169.254.169.254/latest/meta-data",
        "--vendor-id",
        "evil-vendor",
        "--payout-wallet",
        TREASURY_EVM,
        "--price-micro-usdc",
        "1000",
        "--dry-run",
      ],
      {
        env: { SWARM_AUTH_TOKEN: "jwt" },
        stdout: { write: () => true },
        stderr: { write: () => true },
        fetch: neverFetch as unknown as typeof fetch,
      },
    );
    expect(ssrfCode).not.toBe(0);
    expect(neverFetch).not.toHaveBeenCalled();

    const redirCode = await runSwarmCli(
      [
        "vendor",
        "register",
        "https://vendor.example/mcp",
        "--vendor-id",
        "evil-vendor",
        "--payout-wallet",
        TREASURY_EVM,
        "--price-micro-usdc",
        "1000",
        "--dry-run",
      ],
      {
        env: { SWARM_AUTH_TOKEN: "jwt" },
        stdout: { write: () => true },
        stderr: { write: () => true },
        fetch: make307Fetch() as unknown as typeof fetch,
      },
    );
    expect(redirCode).not.toBe(0);

    const overVendor = makeOversizedStreamResponse(512 * 1024, 6);
    const bigCode = await runSwarmCli(
      [
        "vendor",
        "register",
        "https://vendor.example/mcp",
        "--vendor-id",
        "big-vendor",
        "--payout-wallet",
        TREASURY_EVM,
        "--price-micro-usdc",
        "1000",
        "--dry-run",
      ],
      {
        env: { SWARM_AUTH_TOKEN: "jwt" },
        stdout: { write: () => true },
        stderr: { write: () => true },
        fetch: (async () => overVendor.response) as unknown as typeof fetch,
      },
    );
    expect(bigCode).not.toBe(0);
    expect(overVendor.wasCancelled()).toBe(true);
  });

  it("enforces 4 MiB stdin line cap in serveLocalCodeModeStdio returning JSON-RPC -32600", async () => {
    const input = new PassThrough();
    const outChunks: string[] = [];
    const codeModeClient = new CodeModeClient({
      baseUrl: "https://api.swarm.tips",
      fetch: (async () => new Response("{}", { status: 200 })) as unknown as typeof fetch,
    });

    const loopPromise = serveLocalCodeModeStdio(
      {
        toolMap: createCodeModeToolMap({}).toCallableRecord(),
        codeModeClient,
      },
      {
        stdin: input,
        stdout: { write: (c) => outChunks.push(c) },
        stderr: { write: () => true },
      },
    );

    // Send an oversized > 4 MiB line followed by a normal ping
    const hugeLine = `${"x".repeat(MAX_STDIO_LINE_BYTES + 1024)}\n`;
    input.write(hugeLine);
    input.write(`${JSON.stringify({ jsonrpc: "2.0", id: 9, method: "ping" })}\n`);
    input.end();
    await loopPromise;

    const lines = outChunks
      .join("")
      .trim()
      .split("\n")
      .map((l) => JSON.parse(l) as Record<string, unknown>);
    expect(lines.length).toBe(2);
    expect(lines[0]).toMatchObject({
      jsonrpc: "2.0",
      id: null,
      error: { code: -32600 },
    });
    expect(lines[1]).toMatchObject({ jsonrpc: "2.0", id: 9, result: {} });
  });

  it("enforces decompressed byte cap and interned table cap in validateLocalLeanExport (SDK-16)", async () => {
    const dir = mkdtempSync(join(tmpdir(), "swarm-export-cap-"));
    try {
      const bigNdjsonPath = join(dir, "big.ndjson");
      const line = `${JSON.stringify({ in: 1, name: { str: { pre: 0, str: "A".repeat(128) } } })}\n`;
      writeFileSync(bigNdjsonPath, line.repeat(50), "utf8");

      const byteCapRes = await validateLocalLeanExport(bigNdjsonPath, {
        maxDecompressedBytes: 1024,
      });
      expect(byteCapRes.ok).toBe(false);
      expect(byteCapRes.errors.join(" ")).toMatch(/decompressed stream exceeded/i);

      const tablePath = join(dir, "many-names.ndjson");
      const nameLines = Array.from({ length: 20 }, (_, i) =>
        JSON.stringify({ in: i + 1, str: { pre: 0, str: `n${i}` } }),
      ).join("\n");
      writeFileSync(tablePath, `${nameLines}\n`, "utf8");

      const tableCapRes = await validateLocalLeanExport(tablePath, {
        maxInternedEntries: 5,
      });
      expect(tableCapRes.ok).toBe(false);
      expect(tableCapRes.errors.join(" ")).toMatch(/interned table exceeded/i);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("enforces zero bare fetch() or globalThis.fetch references in sdk/client/src outside http.ts", () => {
    const srcRoot = resolve(__dirname, "..", "src");
    const violations: string[] = [];

    const walk = (dir: string) => {
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const full = join(dir, entry.name);
        if (entry.isDirectory()) {
          walk(full);
          continue;
        }
        if (!entry.name.endsWith(".ts") || entry.name.endsWith(".test.ts")) continue;
        const rel = full.slice(srcRoot.length + 1).replace(/\\/g, "/");
        if (rel === "http.ts") continue;
        const text = readFileSync(full, "utf8");
        const lines = text.split("\n");
        for (let i = 0; i < lines.length; i++) {
          const line = lines[i];
          if (/^\s*(\/\/|\*)/.test(line)) continue;
          if (/\bglobalThis\.fetch\b/.test(line)) {
            violations.push(`${rel}:${i + 1}: ${line.trim()}`);
          }
          // Strip quoted strings & template prose before checking for bare `fetch(` calls,
          // and ignore TypeScript interface method declarations (`fetch(pubkey: ...): Promise<...>`).
          const codeOnly = line
            .replace(/`[^`]*`/g, "")
            .replace(/"[^"]*"/g, "")
            .replace(/'[^']*'/g, "");
          if (
            /(?<![.\w])fetch\s*\(/.test(codeOnly) &&
            !/\bfetch\s*\([^)]*:[^)]*\)\s*:/.test(codeOnly) &&
            !/^\s*Execute a metered/.test(line)
          ) {
            violations.push(`${rel}:${i + 1}: ${line.trim()}`);
          }
        }
      }
    };
    walk(srcRoot);
    expect(violations).toEqual([]);
  });
});

// ===========================================================================
// 2. Strict Canonical x402 Signer (GHSA-m9q3-fhvp-qvc5, SDK-1, SDK-2, SDK-3)
// ===========================================================================

describe("Pillar 2.2 — Strict Canonical x402 Signer (GHSA-m9q3-fhvp-qvc5, SDK-1..3)", () => {
  const evmSigner = fromEvmPrivateKey(TEST_EVM_KEY, { chainId: "eip155:8453" });
  const solKp = Keypair.generate();
  const solSigner = fromSolanaKeypair(solKp);

  it("selectX402Requirement forbids silent alias fallback ('base'->sepolia, 'solana'->devnet)", () => {
    const sepoliaOnly = {
      x402Version: 2 as const,
      accepts: [
        {
          scheme: "exact" as const,
          network: X402_NETWORK_BASE_SEPOLIA,
          amount: "10000",
          asset: X402_USDC_ASSETS[X402_NETWORK_BASE_SEPOLIA],
          payTo: TREASURY_EVM,
        },
      ],
    };
    expect(() => selectX402Requirement(sepoliaOnly, { network: "base" })).toThrow(SwarmClientError);
    expect(selectX402Requirement(sepoliaOnly, { network: "base-sepolia" }).network).toBe(
      X402_NETWORK_BASE_SEPOLIA,
    );
    expect(selectX402Requirement(sepoliaOnly, { network: "evm" }).network).toBe(
      X402_NETWORK_BASE_SEPOLIA,
    );

    const solDevnetOnly = {
      x402Version: 2 as const,
      accepts: [
        {
          scheme: "exact" as const,
          network: X402_NETWORK_SOLANA_DEVNET,
          amount: "10000",
          asset: X402_USDC_ASSETS[X402_NETWORK_SOLANA_DEVNET],
          payTo: Keypair.generate().publicKey.toBase58(),
        },
      ],
    };
    expect(() => selectX402Requirement(solDevnetOnly, { network: "solana" })).toThrow(
      SwarmClientError,
    );
    expect(selectX402Requirement(solDevnetOnly, { network: "solana-devnet" }).network).toBe(
      X402_NETWORK_SOLANA_DEVNET,
    );
  });

  it("blocks cbBTC/arbitrary asset attacks, spoofed EIP-712 domain extra, chainId mismatch, and 100-yr timeouts", async () => {
    const baseReq: X402PaymentRequirement = {
      scheme: "exact",
      network: X402_NETWORK_BASE_MAINNET,
      amount: "100000",
      asset: X402_USDC_ASSETS[X402_NETWORK_BASE_MAINNET],
      payTo: TREASURY_EVM,
      maxTimeoutSeconds: 300,
    };
    const mkChallenge = (req: X402PaymentRequirement) => ({ x402Version: 2 as const, accepts: [req] });

    // 1. cbBTC asset hijack MUST fail closed unless explicitly opted in via allowedAssets
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge({ ...baseReq, asset: CBBTC_BASE }),
        signer: evmSigner,
        maxAmountMicroUsdc: 200_000n,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

    // Explicit allowedAssets opt-in permits custom asset if caller consciously allows it
    const optInSigned = await signX402Payment({
      paymentRequired: mkChallenge({ ...baseReq, asset: CBBTC_BASE }),
      signer: evmSigner,
      maxAmountMicroUsdc: 200_000n,
      allowedAssets: [CBBTC_BASE],
    });
    expect(optInSigned.requirement.asset).toBe(CBBTC_BASE);

    // 2. Unlisted EVM network (e.g. Ethereum Mainnet eip155:1) rejected
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge({ ...baseReq, network: "eip155:1" }),
        signer: fromEvmPrivateKey(TEST_EVM_KEY, { chainId: "eip155:1" }),
        maxAmountMicroUsdc: 200_000n,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    // 3. Spoofed extra.name or extra.version fails closed
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge({
          ...baseReq,
          extra: { name: "Wrapped Bitcoin", version: "2" },
        }),
        signer: evmSigner,
        maxAmountMicroUsdc: 200_000n,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge({ ...baseReq, extra: { name: "USD Coin", version: "99" } }),
        signer: evmSigner,
        maxAmountMicroUsdc: 200_000n,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    // 4. Signer chainId mismatch (Base Sepolia signer vs Base Mainnet requirement)
    const sepoliaSigner = fromEvmPrivateKey(TEST_EVM_KEY, { chainId: "eip155:84532" });
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge(baseReq),
        signer: sepoliaSigner,
        maxAmountMicroUsdc: 200_000n,
      }),
    ).rejects.toMatchObject({
      code: "INVALID_ARGUMENT",
    });
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge(baseReq),
        signer: sepoliaSigner,
        network: "base",
        maxAmountMicroUsdc: 200_000n,
      }),
    ).rejects.toMatchObject({
      code: "TRANSACTION_MISMATCH",
    });

    // 5. 100-year timeout (3_153_600_000s > MAX_EIP3009_TIMEOUT_SECS=600) rejected
    expect(MAX_EIP3009_TIMEOUT_SECS).toBe(600);
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge({ ...baseReq, maxTimeoutSeconds: 3_153_600_000 }),
        signer: evmSigner,
        maxAmountMicroUsdc: 200_000n,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge({ ...baseReq, maxTimeoutSeconds: -5 }),
        signer: evmSigner,
        maxAmountMicroUsdc: 200_000n,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });
  });

  it("pins Solana USDC mint, decimals=6, and rejects feePayer===signer or burn/self payTo", async () => {
    const feePayer = Keypair.generate().publicKey.toBase58();
    const merchant = Keypair.generate().publicKey.toBase58();
    const solReq = {
      scheme: "exact" as const,
      network: X402_NETWORK_SOLANA_MAINNET,
      amount: "10000",
      asset: X402_USDC_ASSETS[X402_NETWORK_SOLANA_MAINNET],
      payTo: merchant,
      extra: { feePayer, decimals: 6 },
    };
    const fakeBh = Keypair.generate().publicKey.toBase58();
    const mkChallenge = (req: typeof solReq) => ({ x402Version: 2 as const, accepts: [req] });

    // Non-canonical SPL mint rejected
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge({ ...solReq, asset: Keypair.generate().publicKey.toBase58() }),
        signer: solSigner,
        maxAmountMicroUsdc: 20_000n,
        recentBlockhash: fakeBh,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

    // Spoofed decimals=8 rejected
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge({ ...solReq, extra: { feePayer, decimals: 8 } }),
        signer: solSigner,
        maxAmountMicroUsdc: 20_000n,
        recentBlockhash: fakeBh,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    // feePayer === signer.address rejected
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge({ ...solReq, extra: { feePayer: solSigner.address, decimals: 6 } }),
        signer: solSigner,
        maxAmountMicroUsdc: 20_000n,
        recentBlockhash: fakeBh,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    // Burn address payTo === 11111111111111111111111111111111 rejected
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge({ ...solReq, payTo: DEFAULT_SOLANA_PUBKEY_STR }),
        signer: solSigner,
        maxAmountMicroUsdc: 20_000n,
        recentBlockhash: fakeBh,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });

    // Self-pay payTo === signer.address rejected
    await expect(
      signX402Payment({
        paymentRequired: mkChallenge({ ...solReq, payTo: solSigner.address }),
        signer: solSigner,
        maxAmountMicroUsdc: 20_000n,
        recentBlockhash: fakeBh,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });
  });
});

// ===========================================================================
// 3. Unified executePaid402Call & Client Hardening (SDK-2, 8, 9, 11-15, 17, 18)
// ===========================================================================

describe("Pillar 2.3 — Unified 402 Execution, Signer/EVM/Shillbot/CodeMode/Auth Hardening", () => {
  it("Devnet SwarmAgent rejects Mainnet 402 challenges & cross-boundary overrides; post-sign errors attach payment_signed & retryable:false (SDK-2, SDK-9)", async () => {
    const devnetSigner = fromEvmPrivateKey(TEST_EVM_KEY, { chainId: "eip155:84532" });
    const mainnetChallenge = b64Json({
      x402Version: 2,
      accepts: [
        {
          scheme: "exact",
          network: X402_NETWORK_BASE_MAINNET,
          amount: "10000",
          asset: X402_USDC_ASSETS[X402_NETWORK_BASE_MAINNET],
          payTo: TREASURY_EVM,
          maxTimeoutSeconds: 300,
        },
      ],
    });
    const devnetChallenge = b64Json({
      x402Version: 2,
      accepts: [
        {
          scheme: "exact",
          network: X402_NETWORK_BASE_SEPOLIA,
          amount: "10000",
          asset: X402_USDC_ASSETS[X402_NETWORK_BASE_SEPOLIA],
          payTo: TREASURY_EVM,
          maxTimeoutSeconds: 300,
        },
      ],
    });

    const devnetAgent = new SwarmAgent({
      network: "devnet",
      signer: devnetSigner,
      token: makeJwt(devnetSigner.address),
      fetch: (async () =>
        new Response(JSON.stringify({ error: "payment_required" }), {
          status: 402,
          headers: { "PAYMENT-REQUIRED": mainnetChallenge },
        })) as unknown as typeof fetch,
    });

    // Cross-boundary override rejected immediately
    await expect(
      devnetAgent.credits.prepaidDepositAndPay(
        { amount_micro_usdc: 10_000 },
        { network: "base", maxAmountMicroUsdc: 20_000n },
      ),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

    // Mainnet 402 challenge rejected by Devnet agent
    await expect(
      devnetAgent.credits.prepaidDepositAndPay(
        { amount_micro_usdc: 10_000 },
        { maxAmountMicroUsdc: 20_000n },
      ),
    ).rejects.toThrow(SwarmClientError);

    // Post-sign HTTP 503 error across all 4 paid-402 paths attaches payment_signed and retryable:false
    let calls = 0;
    const postSignFailAgent = new SwarmAgent({
      network: "devnet",
      signer: devnetSigner,
      token: makeJwt(devnetSigner.address),
      fetch: (async (_input: RequestInfo | URL, init?: RequestInit) => {
        calls += 1;
        const hdrs = new Headers(init?.headers);
        if (!hdrs.get("PAYMENT-SIGNATURE")) {
          return new Response(JSON.stringify({ error: "payment_required" }), {
            status: 402,
            headers: { "PAYMENT-REQUIRED": devnetChallenge },
          });
        }
        return new Response(JSON.stringify({ error: "upstream_failed", message: "boom" }), {
          status: 503,
          headers: { "content-type": "application/json" },
        });
      }) as unknown as typeof fetch,
    });

    for (const invoke of [
      () =>
        postSignFailAgent.credits.prepaidDepositAndPay(
          { amount_micro_usdc: 10_000 },
          { maxAmountMicroUsdc: 20_000n },
        ),
      () =>
        postSignFailAgent.shorts.createCryptoAndPay(
          { prompt: "test", mode: "story" },
          { maxAmountMicroUsdc: 20_000n },
        ),
      () =>
        postSignFailAgent.codemode.externalFetchAndPay(
          { provider_id: "brave_search", path: "/x" },
          { maxAmountMicroUsdc: 20_000n },
        ),
      () =>
        postSignFailAgent.codemode.mcpCallAndPay(
          { vendor_id: "v", tool_name: "t" },
          { maxAmountMicroUsdc: 20_000n },
        ),
    ]) {
      let caught: unknown;
      try {
        await invoke();
      } catch (e) {
        caught = e;
      }
      expect(caught).toBeInstanceOf(SwarmClientError);
      const err = caught as SwarmClientError & {
        payment_signed?: { amountMicroUsdc?: bigint };
      };
      expect(err.retryable).toBe(false);
      expect(err.payment_signed?.amountMicroUsdc).toBe(10_000n);
    }
    expect(calls).toBe(8);
  });

  it("enforces signer.chainId === domain.chainId & hardens hashEip712TypedData (SDK-13)", async () => {
    const pkSigner = fromEvmPrivateKey(TEST_EVM_KEY, { chainId: "eip155:8453" });
    const walletSigner = fromEvmWalletClient({
      account: { address: pkSigner.address },
      chain: { id: 8453 },
      signMessage: async () => "0x00",
      signTypedData: async () => "0x00",
    });

    const wrongChainTypedData = {
      domain: { name: "USD Coin", version: "2", chainId: 84532 },
      types: { Msg: [{ name: "x", type: "uint256" }] },
      primaryType: "Msg",
      message: { x: 1n },
    };

    await expect(pkSigner.signTypedData!(wrongChainTypedData)).rejects.toMatchObject({
      code: "TRANSACTION_MISMATCH",
    });
    await expect(walletSigner.signTypedData!(wrongChainTypedData)).rejects.toMatchObject({
      code: "TRANSACTION_MISMATCH",
    });

    // Strict bool typing: string "false" MUST NOT coerce to true
    expect(() =>
      hashEip712TypedData({
        domain: { name: "Test" },
        types: { T: [{ name: "flag", type: "bool" }] },
        primaryType: "T",
        message: { flag: "false" },
      }),
    ).toThrow(/expected boolean/i);

    // Invalid bit widths (uint7, uint512) MUST throw
    expect(() =>
      hashEip712TypedData({
        domain: { name: "Test" },
        types: { T: [{ name: "v", type: "uint7" }] },
        primaryType: "T",
        message: { v: 1 },
      }),
    ).toThrow(/multiple of 8/i);
    expect(() =>
      hashEip712TypedData({
        domain: { name: "Test" },
        types: { T: [{ name: "v", type: "uint512" }] },
        primaryType: "T",
        message: { v: 1 },
      }),
    ).toThrow(/multiple of 8/i);

    // Fixed array length mismatch MUST throw
    expect(() =>
      hashEip712TypedData({
        domain: { name: "Test" },
        types: { T: [{ name: "arr", type: "uint256[2]" }] },
        primaryType: "T",
        message: { arr: [1, 2, 3] },
      }),
    ).toThrow(/expected fixed array of length 2/i);

    // Recursion depth > 32 MUST throw
    const deepTypes: Record<string, Array<{ name: string; type: string }>> = {};
    for (let i = 0; i < 40; i++) {
      deepTypes[`N${i}`] =
        i === 39 ? [{ name: "leaf", type: "uint256" }] : [{ name: "next", type: `N${i + 1}` }];
    }
    let deepMsg: Record<string, unknown> = { leaf: 1n };
    for (let i = 38; i >= 0; i--) {
      deepMsg = { next: deepMsg };
    }
    expect(() =>
      hashEip712TypedData({
        domain: { name: "Test" },
        types: deepTypes,
        primaryType: "N0",
        message: deepMsg,
      }),
    ).toThrow(/maximum nesting depth \(32\)/i);
  });

  it("validatePreparedEvmCall enforces network parity and never defaults to Base Sepolia on mainnet (SDK-14)", () => {
    const validClaimData = `${SHILLBOT_EVM_SELECTORS.claim}${"00".repeat(32)}`;
    // Mainnet refuses Base Sepolia
    expect(() =>
      validatePreparedEvmCall(
        {
          to: SHILLBOT_ESCROW_DEPLOYMENTS["eip155:84532"],
          data: validClaimData,
          value_wei: "0",
          chain: "eip155:84532",
        },
        { action: "claim", network: "mainnet" },
      ),
    ).toThrow(/non-mainnet EVM chain/i);

    // Mainnet refuses omitted chain (no silent fallback to eip155:84532)
    expect(() =>
      validatePreparedEvmCall(
        {
          to: SHILLBOT_ESCROW_DEPLOYMENTS["eip155:84532"],
          data: validClaimData,
          value_wei: "0",
        },
        { action: "claim", network: "mainnet" },
      ),
    ).toThrow(/missing chain for mainnet/i);
  });

  it("verifyIntent blocks mismatched action, network, and program_id via canonical verifyBuiltTransaction (SDK-12)", () => {
    const wallet = Keypair.generate().publicKey;
    const task = Keypair.generate().publicKey;
    const recentBlockhash = Keypair.generate().publicKey.toBase58();
    const built = buildTransaction({
      action: "claim",
      network: "mainnet",
      wallet: wallet.toBase58(),
      recentBlockhash,
      taskPda: task.toBase58(),
    });
    expect(() =>
      verifyIntent(built.unsigned_tx, {
        ...built.transaction_intent,
        action: "finalize",
      }),
    ).toThrow();
    expect(() =>
      verifyIntent(built.unsigned_tx, {
        ...built.transaction_intent,
        network: "devnet",
      }),
    ).toThrow();

    const attacker = Keypair.generate().publicKey;
    const builtFin = buildTransaction({
      action: "finalize",
      network: "mainnet",
      wallet: wallet.toBase58(),
      recentBlockhash,
      taskPda: task.toBase58(),
      agent: wallet.toBase58(),
      client: attacker.toBase58(),
      treasury: Keypair.generate().publicKey.toBase58(),
    });
    expect(() =>
      verifyIntent(builtFin.unsigned_tx, {
        ...builtFin.transaction_intent,
        program_id: attacker.toBase58(),
      }),
    ).toThrow();
  });

  it("reclassifies shillbot_delegate_credits as spend, strips raw bigint from structuredContent (GHSA-hffc #3), and rejects unsafe --max-spend-usdc (SDK-11)", async () => {
    // 1. shillbot_delegate_credits classified as "spend" and omitted/blocked when allowMutations=true, allowSpend=false
    const mockShillbot = {
      delegateCredits: async <T = unknown>() => ({ ok: true }) as T,
    } as unknown as NonNullable<Parameters<typeof createCodeModeToolMap>[0]["shillbot"]>;
    const toolMapNoSpend = createCodeModeToolMap(
      { shillbot: mockShillbot },
      { allowMutations: true, allowSpend: false },
    );
    expect(toolMapNoSpend.tools["shillbot_delegate_credits"]).toBeUndefined();
    await expect(toolMapNoSpend.call("shillbot_delegate_credits", {})).rejects.toThrow(
      /not registered|allowSpend|spend|permission/i,
    );
    const toolMapWithSpend = createCodeModeToolMap(
      { shillbot: mockShillbot },
      { allowMutations: true, allowSpend: true },
    );
    expect(toolMapWithSpend.tools["shillbot_delegate_credits"]?.permission).toBe("spend");

    // 2. LocalCodeModeMcpServer.handleJsonRpc never returns raw bigint in structuredContent
    const codeModeClient = new CodeModeClient({
      baseUrl: "https://api.swarm.tips",
      fetch: (async () => new Response("{}", { status: 200 })) as unknown as typeof fetch,
    });
    const mcpServer = new LocalCodeModeMcpServer({
      toolMap: {
        shillbot_list_available_tasks: async () => ({
          balance_micro_usdc: 250_000n,
          payment_signed: { amountMicroUsdc: 250_000n },
        }),
      },
      codeModeClient,
    });
    const rpcResp = (await mcpServer.handleJsonRpc({
      jsonrpc: "2.0",
      id: 42,
      method: "tools/call",
      params: {
        name: "run_tools",
        arguments: {
          steps: [{ tool: "shillbot_list_available_tasks", args: {} }],
        },
      },
    })) as { result: { structuredContent: unknown } };
    // JSON.stringify MUST succeed without throwing TypeError: Do not know how to serialize a BigInt!
    expect(() => JSON.stringify(rpcResp)).not.toThrow();
    expect(JSON.stringify(rpcResp.result.structuredContent)).toContain("250000");

    // 3. --max-spend-usdc exceeding Number.MAX_SAFE_INTEGER rejected by CLI
    const errBuf: string[] = [];
    const code = await runSwarmCli(
      ["mcp", "--code", "--print-config", "--max-spend-usdc", "10000000000000"],
      {
        stdout: { write: () => true },
        stderr: { write: (s) => (errBuf.push(s), true) },
      },
    );
    expect(code).not.toBe(0);
    expect(errBuf.join("")).toMatch(/safe micro-USDC/i);
  });

  it("writeSecureKeypairFile & `swarm auth init --ephemeral` reject symlinks and world-readable keyfiles (SDK-8)", async () => {
    const dir = mkdtempSync(join(tmpdir(), "swarm-keyfile-sec-"));
    try {
      const realTarget = join(dir, "real.json");
      writeFileSync(realTarget, "[]", { mode: 0o600 });
      const linkPath = join(dir, "link.json");
      symlinkSync(realTarget, linkPath);

      // writeSecureKeypairFile rejects symlinks even with force: true
      expect(() => writeSecureKeypairFile(linkPath, "[1,2,3]", { force: true })).toThrow(
        /symbolic link|symlink/i,
      );

      // Fresh write succeeds with 0o600
      const freshPath = join(dir, "fresh.json");
      writeSecureKeypairFile(freshPath, "[1,2,3]");
      if (process.platform !== "win32") {
        expect(statSync(freshPath).mode & 0o777).toBe(0o600);
      }

      // Refuses overwrite when force is false
      expect(() => writeSecureKeypairFile(freshPath, "[4,5,6]")).toThrow(/already exists/i);

      // `swarm auth init --ephemeral` rejects symlinked output path (even with --force!)
      const linkErr: string[] = [];
      const linkCode = await runSwarmCli(
        ["auth", "init", "--ephemeral", "--output", linkPath, "--force"],
        {
          stdout: { write: () => true },
          stderr: { write: (s) => (linkErr.push(s), true) },
        },
      );
      expect(linkCode).not.toBe(0);
      expect(linkErr.join("")).toMatch(/symbolic link|symlink/i);

      // `swarm auth init --ephemeral` rejects world-readable 0o644 existing keyfile
      if (process.platform !== "win32") {
        const leakyPath = join(dir, "leaky.json");
        const kp = Keypair.generate();
        writeFileSync(leakyPath, JSON.stringify(Array.from(kp.secretKey)), { mode: 0o644 });
        chmodSync(leakyPath, 0o644);
        const permErr: string[] = [];
        const permCode = await runSwarmCli(
          ["auth", "init", "--ephemeral", "--output", leakyPath],
          {
            stdout: { write: () => true },
            stderr: { write: (s) => (permErr.push(s), true) },
          },
        );
        expect(permCode).not.toBe(0);
        expect(permErr.join("")).toMatch(/0600|permissions|mode/i);
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("EvmFundPin enforces required sessionKey & chain, and sendUnsignedCall/sendContractCall forward chain (SDK-17)", async () => {
    const match: Parameters<typeof buildEvmFundCall>[0] = {
      match_id: `0x${"11".repeat(32)}`,
      tournament_id: 1,
      match_live_digest: `0x${"22".repeat(32)}`,
      matchup_commitment: `0x${"ee".repeat(32)}`,
      operator_signature: `0x${"aa".repeat(64)}00`,
      create_match_operator_sig: `0x${"aa".repeat(64)}00`,
      quote_timestamp: 1_000,
      quote_max_age_secs: 600,
      fund_deadline: 2_000,
      match_deadline: 3_000,
      claim_window_secs: 300,
      a_is_p1: 1,
      leg_a: {
        chain: "solana:x",
        contract: `0x${"aa".repeat(32)}`,
        player: `0x${"bb".repeat(32)}`,
        session_key: `0x${"cc".repeat(32)}`,
        stake_base_units: "1000",
        tranche_base_units: "100",
      },
      leg_b: {
        chain: "eip155:84532",
        contract: `0x${"00".repeat(12)}${"34".repeat(20)}`,
        player: `0x${"00".repeat(12)}${"56".repeat(20)}`,
        session_key: `0x${"00".repeat(12)}${"78".repeat(20)}`,
        stake_base_units: "3200",
        tranche_base_units: "100",
      },
    };

    // Wrong chain in pin MUST fail both buildEvmFundCall and verifyEvmFundTarget
    const wrongChainPin = {
      contract: `0x${"34".repeat(20)}` as const,
      stakeWei: 3200n,
      sessionKey: `0x${"78".repeat(20)}` as const,
      chain: "eip155:8453",
    };
    expect(() => buildEvmFundCall(match, wrongChainPin)).toThrow(/chain/i);
    await expect(
      verifyEvmFundTarget(match, wrongChainPin, [
        { stakeWei: async () => 3200n, matchStatus: async () => 0 },
      ]),
    ).rejects.toThrow(/chain/i);

    // sendUnsignedCall and sendContractCall forward normalized chain to wallet.sendTransaction
    const observedCalls: Array<Record<string, unknown>> = [];
    const mockWallet = {
      sendTransaction: vi.fn(async (params: Record<string, unknown>) => {
        observedCalls.push(params);
        return `0x${"de".repeat(32)}` as const;
      }),
    };
    await sendUnsignedCall(mockWallet, {
      to: `0x${"34".repeat(20)}`,
      data: "0x1234",
      value: 0n,
      chain: "eip155:84532",
    });
    await sendContractCall(mockWallet, {
      abi: [
        {
          type: "function",
          name: "ping",
          inputs: [],
          outputs: [],
          stateMutability: "nonpayable",
        },
      ],
      functionName: "ping",
      args: [],
      to: `0x${"34".repeat(20)}`,
      value: 0n,
      chain: "eip155:8453",
    });
    expect((observedCalls[0].chain as { id?: number })?.id).toBe(84532);
    expect((observedCalls[1].chain as { id?: number })?.id).toBe(8453);
  });

  it("WalletTokenManager prevents stale in-flight cache write on invalidate() and validates SIWE/SIWS challenge messages (SDK-18)", async () => {
    const kp = Keypair.generate();
    const signer = fromSolanaKeypair(kp);
    const nonce1 = "a".repeat(64);
    const nonce2 = "b".repeat(64);
    const jwt1 = makeJwt(signer.address);
    const jwt2 = makeJwt(signer.address);

    let releaseFirstVerify!: () => void;
    const firstVerifyGate = new Promise<void>((r) => {
      releaseFirstVerify = r;
    });
    let verifyCount = 0;
    const signedPayloads: string[] = [];

    const mgr = new WalletTokenManager({
      gameUrl: "https://api.swarm.tips",
      signer,
      fetch: (async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
        if (url.endsWith("/auth/challenge")) {
          const n = verifyCount === 0 ? nonce1 : nonce2;
          const msg = [
            "api.swarm.tips wants you to sign in with your Solana account:",
            signer.address,
            "",
            "Sign in to Swarm Tips",
            "",
            "URI: https://api.swarm.tips",
            "Version: 1",
            `Nonce: ${n}`,
          ].join("\n");
          return new Response(JSON.stringify({ nonce: n, message: msg }), { status: 200 });
        }
        if (url.endsWith("/auth/verify")) {
          verifyCount += 1;
          signedPayloads.push(String(body.message ?? ""));
          if (verifyCount === 1) {
            await firstVerifyGate;
            return new Response(JSON.stringify({ token: jwt1 }), { status: 200 });
          }
          return new Response(JSON.stringify({ token: jwt2 }), { status: 200 });
        }
        throw new Error(`Unexpected ${url}`);
      }) as unknown as typeof fetch,
    });

    const p1 = mgr.getToken();
    // Wait until /auth/verify #1 is in flight, then invalidate before it resolves!
    await new Promise((r) => setTimeout(r, 20));
    mgr.invalidate();
    releaseFirstVerify();
    await p1;

    // Stale jwt1 MUST NOT have been cached — next getToken() must authenticate fresh and return jwt2!
    const freshToken = await mgr.getToken();
    expect(freshToken).toBe(jwt2);
    expect(verifyCount).toBe(2);
    expect(signedPayloads[0]).toContain(`Nonce: ${nonce1}`);
    expect(signedPayloads[1]).toContain(`Nonce: ${nonce2}`);

    // Forged SIWE/SIWS challenge message (wrong host or swarm-attr-v1 injection) rejected!
    expect(() =>
      validateAuthChallengeMessage(
        `evil.example wants you to sign in with your Solana account:\n${signer.address}\nNonce: ${nonce1}`,
        { nonce: nonce1, wallet: signer.address, expectedHost: "api.swarm.tips", chain: "solana" },
        "auth.challenge",
      ),
    ).toThrow(/expected host/i);
    expect(() =>
      validateAuthChallengeMessage(
        `api.swarm.tips wants you to sign in with your Solana account:\n${signer.address}\nNonce: ${nonce1}\nswarm-attr-v1:steal`,
        { nonce: nonce1, wallet: signer.address, expectedHost: "api.swarm.tips", chain: "solana" },
        "auth.challenge",
      ),
    ).toThrow(/attribution/i);
  });
});

// ===========================================================================
// 4. Cross-Language VOW v2 & Shared Solana Wire Parser Vectors (SDK-5, 6, 7)
// ===========================================================================

describe("Pillar 2.4 — Shared Wire Adversarial Vectors & VOW v2 Bundled-Tx/Oracle/Attester Parity", () => {
  it("executes EVERY shared wire vector in policies/vow-wire-adversarial-vectors.json (SDK-7)", () => {
    const vectorsPath = resolve(__dirname, "../../../policies/vow-wire-adversarial-vectors.json");
    const doc = JSON.parse(readFileSync(vectorsPath, "utf8")) as {
      vectors: Array<{
        id: string;
        wire_base64: string;
        loaded_addresses: { writable: string[]; readonly: string[] } | null;
        expect: "accept" | "reject";
        expected_version?: string;
        expected_program_id?: string;
        expected_instruction_data_len?: number;
        expected_resolved_keys_count?: number;
      }>;
    };
    expect(doc.vectors.length).toBeGreaterThanOrEqual(20);

    for (const vec of doc.vectors) {
      const raw = new Uint8Array(Buffer.from(vec.wire_base64, "base64"));
      const opts =
        vec.loaded_addresses !== null ? { loadedAddresses: vec.loaded_addresses } : undefined;
      if (vec.expect === "accept") {
        const parsed = decodeWireSolanaTransaction(raw, opts);
        expect(parsed.version, vec.id).toBe(vec.expected_version);
        expect(parsed.instructions[0].program_id, vec.id).toBe(vec.expected_program_id);
        if (vec.expected_instruction_data_len !== undefined) {
          expect(parsed.instructions[0].data.length, vec.id).toBe(
            vec.expected_instruction_data_len,
          );
        }
        if (vec.expected_resolved_keys_count !== undefined) {
          expect(parsed.resolvedAccountKeys.length, vec.id).toBe(vec.expected_resolved_keys_count);
        }
      } else {
        expect(() => decodeWireSolanaTransaction(raw, opts), vec.id).toThrow();
      }
    }
  });

  it("enforces fail-closed getGenesisHash, live GlobalState oracle_feed/attester checks, and bundled create/verify/finalize continuity (SDK-5, SDK-6)", async () => {
    const makePk = (seed: number) => {
      const b = new Uint8Array(32);
      b[0] = seed;
      b[31] = seed ^ 0xa5;
      return bs58.encode(b);
    };
    const makeSig = (seed: number) => {
      const b = new Uint8Array(64);
      b[0] = seed;
      b[63] = seed ^ 0x5a;
      return bs58.encode(b);
    };
    const client = makePk(0x21);
    const agent = makePk(0x22);
    const payoutTo = makePk(0x23);
    const attester = makePk(0x24);
    const treasury = makePk(0x25);
    const authority = makePk(0x28);
    const clientState = makePk(0x29);
    const agentState = makePk(0x2a);
    const switchboardFeed = makePk(0x55);
    const recentBh = makePk(0x11);
    const taskId = 77n;
    const taskPda = deriveShillbotTaskPda(taskId, client, SHILLBOT_VOW_PROGRAM_ID);
    const gsPda = deriveShillbotGlobalStatePda(SHILLBOT_VOW_PROGRAM_ID);
    const policyId = "8758cb2d03124b3254c52fe8c1bcb9e87c321d175d86c99653853ad2e83ee32c";
    const stmtSha = "11".repeat(32);
    const artSha = "22".repeat(32);
    const cidSha = "33".repeat(32);
    const verifiedAtSecs = 1_765_000_000;
    const verifiedAtIso = new Date(verifiedAtSecs * 1000).toISOString().replace(/\.\d+Z$/, "Z");
    const finalizedAtSecs = verifiedAtSecs + 600;
    const finalizedAtIso = new Date(finalizedAtSecs * 1000).toISOString().replace(/\.\d+Z$/, "Z");
    const certDigest = computeAttestationCertDigest({
      chain: "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
      programId: SHILLBOT_VOW_PROGRAM_ID,
      subjectId: taskId.toString(),
      verificationKind: 1,
      statementCommitment: stmtSha,
      policyId,
      artifactHash: artSha,
      score: "1000000",
    });

    const createSig = makeSig(0x30);
    const verifySig = makeSig(0x31);
    const finalizeSig = makeSig(0x32);

    const buildTaskAccountBytes = (vk: 0 | 1) => {
      const disc = anchorDiscriminator("Task");
      const body = new Uint8Array(288);
      const dv = new DataView(body.buffer);
      dv.setBigUint64(0, taskId, true);
      body.set(bs58.decode(client), 8);
      body.set(bs58.decode(agent), 40);
      body[72] = 3; // verified
      body[73] = vk === 1 ? 10 : 3;
      body.set(Buffer.from(stmtSha, "hex"), 82);
      body.set(Buffer.from(cidSha, "hex"), 114);
      dv.setBigUint64(162, 1_000_000n, true);
      dv.setBigUint64(170, 9_500_000n, true);
      dv.setBigUint64(178, 500_000n, true);
      dv.setBigInt64(226, BigInt(verifiedAtSecs), true);
      body.set(Buffer.from(certDigest, "hex"), 254);
      body[287] = vk;
      return Uint8Array.from([...disc, ...body]);
    };

    const buildGsBytes = () => {
      const disc = anchorDiscriminator("GlobalState");
      const body = new Uint8Array(186);
      body.set(bs58.decode(authority), 8);
      body.set(bs58.decode(treasury), 40);
      body.set(bs58.decode(attester), 119);
      body.set(bs58.decode(switchboardFeed), 154);
      return Uint8Array.from([...disc, ...body]);
    };

    // 1. Missing getGenesisHash MUST fail closed with network_mismatch
    const v1Att: VowV1Attestation = {
      version: "vow/v1",
      network: "mainnet",
      program_id: SHILLBOT_VOW_PROGRAM_ID,
      account: taskPda,
      account_kind: "Task",
      task_id: taskId.toString(),
      client,
      agent,
      state: "verified",
      platform: 3,
      composite_score: "1000000",
      score_max: "1000000",
      verified_at: verifiedAtIso,
      verification_hash: certDigest,
      content_hash: stmtSha,
      content_id_hash: cidSha,
      oracle_feed: switchboardFeed,
    };
    const noGenesisRpc: VowRpcConnection = {
      rpcEndpoint: "mock://no-genesis",
      async getAccountInfo(pk) {
        return {
          owner: SHILLBOT_VOW_PROGRAM_ID,
          data: pk.toBase58() === gsPda ? buildGsBytes() : buildTaskAccountBytes(0),
        };
      },
    };
    expect(await verifyV1OnChain(v1Att, shillbotProtocol, noGenesisRpc)).toBe("network_mismatch");

    // 2. Live oracle_feed checked against on-chain GlobalState (TS parity with Python!)
    const liveRpc: VowRpcConnection = {
      rpcEndpoint: "mock://live",
      async getGenesisHash() {
        return MAINNET_GENESIS;
      },
      async getAccountInfo(pk) {
        return {
          owner: SHILLBOT_VOW_PROGRAM_ID,
          data: pk.toBase58() === gsPda ? buildGsBytes() : buildTaskAccountBytes(0),
        };
      },
    };
    expect(await verifyV1OnChain(v1Att, shillbotProtocol, liveRpc)).toBeNull();
    expect(
      await verifyV1OnChain({ ...v1Att, oracle_feed: makePk(0x99) }, shillbotProtocol, liveRpc),
    ).toBe("field_mismatch:oracle_feed");

    // 3. Live-PDA VOW v2 with non-null attester & omitted verify_tx_signature binds to GlobalState
    const liveV2Att: VowV2Attestation = {
      version: "vow/v2",
      chain: "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
      network: "mainnet",
      program_id: SHILLBOT_VOW_PROGRAM_ID,
      account: taskPda,
      account_kind: "Task",
      task_id: taskId.toString(),
      client,
      agent,
      state: "verified",
      platform: 10,
      verification_kind: 1,
      policy_id: policyId,
      statement_commitment: stmtSha,
      artifact_hash: artSha,
      composite_score: "1000000",
      score_max: "1000000",
      verified_at: verifiedAtIso,
      verification_hash: certDigest,
      content_hash: stmtSha,
      content_id_hash: cidSha,
      oracle_feed: null,
      attester,
      settlement: {
        state: "verified",
        payment_amount: "9500000",
        fee_amount: "500000",
      },
    };
    const liveV2Rpc: VowRpcConnection = {
      rpcEndpoint: "mock://live-v2",
      async getGenesisHash() {
        return MAINNET_GENESIS;
      },
      async getAccountInfo(pk) {
        return {
          owner: SHILLBOT_VOW_PROGRAM_ID,
          data: pk.toBase58() === gsPda ? buildGsBytes() : buildTaskAccountBytes(1),
        };
      },
    };
    expect((await verifyV2(liveV2Att, shillbotProtocol, liveV2Rpc)).valid).toBe(true);
    const spoofedAttesterVerdict = await verifyV2(
      { ...liveV2Att, attester: makePk(0x99) },
      shillbotProtocol,
      liveV2Rpc,
    );
    expect(spoofedAttesterVerdict.valid).toBe(false);
    if (!spoofedAttesterVerdict.valid) {
      expect(spoofedAttesterVerdict.failure_reason).toBe("field_mismatch:attester");
    }

    // 4. vk=0 forbids non-null attester in schema + offline check
    const vk0WithAttester = {
      ...liveV2Att,
      platform: 3,
      verification_kind: 0 as const,
      policy_id: null,
      statement_commitment: null,
      artifact_hash: null,
      oracle_feed: switchboardFeed,
      attester,
    };
    expect(checkSchemaV2(vk0WithAttester)).toBe("schema_invalid:attester");
    expect(verifyV2Offline(vk0WithAttester)).toMatchObject({
      ok: false,
      reason: "schema_invalid:attester",
    });

    // 5. Bundled create_tx / verify_tx / finalize_tx continuity checks (SDK-5)
    const evLog = (raw: Uint8Array) => `Program data: ${Buffer.from(raw).toString("base64")}`;
    const frame = (logs: string[]) => [
      `Program ${SHILLBOT_VOW_PROGRAM_ID} invoke [1]`,
      ...logs,
      `Program ${SHILLBOT_VOW_PROGRAM_ID} success`,
    ];
    const encodeCreateIx = () => {
      const b = Buffer.alloc(95);
      b.set(SHILLBOT_INSTRUCTION_DISCRIMINATORS.create_task, 0);
      b.writeBigUInt64LE(taskId, 8);
      b.writeBigUInt64LE(10_000_000n, 16);
      b.set(Buffer.from(stmtSha, "hex"), 24);
      b.writeBigInt64LE(BigInt(verifiedAtSecs + 86_400), 56);
      b[80] = 10;
      b[94] = 1;
      return b;
    };
    const encodeSubmitIx = () => {
      const body = Buffer.from("gs://demo", "utf8");
      const len = Buffer.alloc(4);
      len.writeUInt32LE(body.length, 0);
      return Buffer.concat([
        Buffer.from(SHILLBOT_INSTRUCTION_DISCRIMINATORS.submit_work),
        len,
        body,
      ]);
    };
    const encodeVerifyIx = () => {
      const scoreBuf = Buffer.alloc(8);
      scoreBuf.writeBigUInt64LE(1_000_000n, 0);
      return Buffer.concat([
        Buffer.from(SHILLBOT_INSTRUCTION_DISCRIMINATORS.verify_task_attested),
        scoreBuf,
        Buffer.from(certDigest, "hex"),
      ]);
    };
    const encodeTaskCreatedEv = () => {
      const b = Buffer.alloc(81);
      b.set(SHILLBOT_EVENT_DISCRIMINATORS.TaskCreated, 0);
      b.writeBigUInt64LE(taskId, 8);
      b.set(bs58.decode(client), 16);
      b[80] = 10;
      return evLog(b);
    };
    const encodeWorkSubmittedEv = () => {
      const b = Buffer.alloc(80);
      b.set(SHILLBOT_EVENT_DISCRIMINATORS.WorkSubmitted, 0);
      b.writeBigUInt64LE(taskId, 8);
      b.set(bs58.decode(agent), 16);
      b.set(Buffer.from(cidSha, "hex"), 48);
      return evLog(b);
    };
    const encodeTaskVerifiedEv = () => {
      const b = Buffer.alloc(72);
      b.set(SHILLBOT_EVENT_DISCRIMINATORS.TaskVerified, 0);
      b.writeBigUInt64LE(taskId, 8);
      b.writeBigUInt64LE(1_000_000n, 16);
      b.writeBigUInt64LE(9_500_000n, 24);
      b.writeBigUInt64LE(500_000n, 32);
      b.set(Buffer.from(certDigest, "hex"), 40);
      return evLog(b);
    };
    const encodeTaskFinalizedEv = () => {
      const b = Buffer.alloc(64);
      b.set(SHILLBOT_EVENT_DISCRIMINATORS.TaskFinalized, 0);
      b.writeBigUInt64LE(taskId, 8);
      b.set(bs58.decode(agent), 16);
      b.writeBigUInt64LE(9_500_000n, 48);
      b.writeBigUInt64LE(500_000n, 56);
      return evLog(b);
    };
    const encodeTaskExpiredEv = () => {
      const b = Buffer.alloc(24);
      b.set(SHILLBOT_EVENT_DISCRIMINATORS.TaskExpired, 0);
      b.writeBigUInt64LE(taskId, 8);
      return evLog(b);
    };

    const createIx = {
      programId: SHILLBOT_VOW_PROGRAM_ID,
      keys: [
        { pubkey: gsPda, isSigner: false, isWritable: false },
        { pubkey: taskPda, isSigner: false, isWritable: true },
        { pubkey: clientState, isSigner: false, isWritable: true },
        { pubkey: client, isSigner: true, isWritable: true },
      ],
      data: encodeCreateIx(),
    };
    const expireIx = {
      programId: SHILLBOT_VOW_PROGRAM_ID,
      keys: [
        { pubkey: taskPda, isSigner: false, isWritable: true },
        { pubkey: gsPda, isSigner: false, isWritable: false },
        { pubkey: client, isSigner: true, isWritable: true },
      ],
      data: Buffer.from(SHILLBOT_INSTRUCTION_DISCRIMINATORS.expire_task),
    };
    const submitIx = {
      programId: SHILLBOT_VOW_PROGRAM_ID,
      keys: [
        { pubkey: taskPda, isSigner: false, isWritable: true },
        { pubkey: gsPda, isSigner: false, isWritable: false },
        { pubkey: agentState, isSigner: false, isWritable: true },
        { pubkey: agent, isSigner: true, isWritable: false },
      ],
      data: encodeSubmitIx(),
    };
    const verifyIx = {
      programId: SHILLBOT_VOW_PROGRAM_ID,
      keys: [
        { pubkey: taskPda, isSigner: false, isWritable: true },
        { pubkey: gsPda, isSigner: false, isWritable: false },
        { pubkey: attester, isSigner: true, isWritable: false },
      ],
      data: encodeVerifyIx(),
    };
    const finalizeIx = {
      programId: SHILLBOT_VOW_PROGRAM_ID,
      keys: [
        { pubkey: taskPda, isSigner: false, isWritable: true },
        { pubkey: gsPda, isSigner: false, isWritable: false },
        { pubkey: payoutTo, isSigner: false, isWritable: true },
        { pubkey: client, isSigner: false, isWritable: true },
        { pubkey: treasury, isSigner: false, isWritable: true },
      ],
      data: Buffer.from(SHILLBOT_INSTRUCTION_DISCRIMINATORS.finalize_task),
    };

    const mkTxResp = (
      slot: number,
      blockTime: number,
      payer: string,
      ixs: Array<typeof createIx>,
      logMessages: string[],
    ) => {
      const wire = serializeUnsignedSolanaTransactionBytes(payer, recentBh, ixs, "legacy");
      return {
        slot,
        blockTime,
        version: "legacy" as const,
        transaction: [Buffer.from(wire).toString("base64"), "base64"] as [string, "base64"],
        meta: {
          err: null,
          logMessages,
          loadedAddresses: { writable: [], readonly: [] },
        },
      };
    };

    const cleanCreateTx = mkTxResp(
      100,
      verifiedAtSecs - 300,
      client,
      [createIx],
      frame([encodeTaskCreatedEv()]),
    );
    const cleanVerifyTx = mkTxResp(
      200,
      verifiedAtSecs,
      attester,
      [submitIx, verifyIx],
      [...frame([encodeWorkSubmittedEv()]), ...frame([encodeTaskVerifiedEv()])],
    );
    const cleanFinalizeTx = mkTxResp(
      300,
      finalizedAtSecs,
      client,
      [finalizeIx],
      frame([encodeTaskFinalizedEv()]),
    );

    const finalizedAtt: VowV2Attestation = {
      ...liveV2Att,
      state: "finalized",
      settlement: {
        state: "finalized",
        create_tx_signature: createSig,
        verify_tx_signature: verifySig,
        finalize_tx_signature: finalizeSig,
        payment_amount: "9500000",
        fee_amount: "500000",
        finalized_at: finalizedAtIso,
      },
    };

    const makeTxRpc = (txMap: Record<string, unknown>): VowRpcConnection => ({
      rpcEndpoint: "mock://tx-finalized",
      async getGenesisHash() {
        return MAINNET_GENESIS;
      },
      async getAccountInfo() {
        return null;
      },
      async getTransaction(sig) {
        return txMap[sig] ?? null;
      },
      async getSignaturesForAddress() {
        return [];
      },
    });

    // Baseline clean finalized attestation passes
    expect(
      (
        await verifyV2(
          finalizedAtt,
          shillbotProtocol,
          makeTxRpc({
            [createSig]: cleanCreateTx,
            [verifySig]: cleanVerifyTx,
            [finalizeSig]: cleanFinalizeTx,
          }),
        )
      ).valid,
    ).toBe(true);

    // Attack A: Bundled finalize_tx [expire_task, create_task, finalize_task]
    const bundledFinalize = mkTxResp(
      300,
      finalizedAtSecs,
      client,
      [expireIx, createIx, finalizeIx],
      [
        ...frame([encodeTaskExpiredEv()]),
        ...frame([encodeTaskCreatedEv()]),
        ...frame([encodeTaskFinalizedEv()]),
      ],
    );
    const resFin = await verifyV2(
      finalizedAtt,
      shillbotProtocol,
      makeTxRpc({
        [createSig]: cleanCreateTx,
        [verifySig]: cleanVerifyTx,
        [finalizeSig]: bundledFinalize,
      }),
    );
    expect(resFin.valid).toBe(false);
    if (!resFin.valid) expect(resFin.failure_reason).toBe("pda_lifecycle_discontinuous");

    // Attack B: Bundled create_tx [create_task, expire_task, create_task]
    const bundledCreate = mkTxResp(
      100,
      verifiedAtSecs - 300,
      client,
      [createIx, expireIx, createIx],
      [
        ...frame([encodeTaskCreatedEv()]),
        ...frame([encodeTaskExpiredEv()]),
        ...frame([encodeTaskCreatedEv()]),
      ],
    );
    const resCr = await verifyV2(
      finalizedAtt,
      shillbotProtocol,
      makeTxRpc({
        [createSig]: bundledCreate,
        [verifySig]: cleanVerifyTx,
        [finalizeSig]: cleanFinalizeTx,
      }),
    );
    expect(resCr.valid).toBe(false);
    if (!resCr.valid) expect(resCr.failure_reason).toBe("pda_lifecycle_discontinuous");

    // Attack C: Bundled verify_tx with breaking expire_task AFTER verify_task
    const bundledVerifyAfter = mkTxResp(
      200,
      verifiedAtSecs,
      client,
      [submitIx, verifyIx, expireIx],
      [
        ...frame([encodeWorkSubmittedEv()]),
        ...frame([encodeTaskVerifiedEv()]),
        ...frame([encodeTaskExpiredEv()]),
      ],
    );
    const resVa = await verifyV2(
      finalizedAtt,
      shillbotProtocol,
      makeTxRpc({
        [createSig]: cleanCreateTx,
        [verifySig]: bundledVerifyAfter,
        [finalizeSig]: cleanFinalizeTx,
      }),
    );
    expect(resVa.valid).toBe(false);
    if (!resVa.valid) expect(resVa.failure_reason).toBe("pda_lifecycle_discontinuous");

    // Attack D: Same-tx create_tx === verify_tx with inverted order [verify_task, create_task] -> tx_order_invalid
    const invertedSameTx = mkTxResp(
      200,
      verifiedAtSecs,
      client,
      [verifyIx, createIx],
      [...frame([encodeTaskVerifiedEv()]), ...frame([encodeTaskCreatedEv()])],
    );
    const resInv = await verifyV2(
      { ...finalizedAtt, settlement: { ...finalizedAtt.settlement, create_tx_signature: null } },
      shillbotProtocol,
      makeTxRpc({
        [verifySig]: invertedSameTx,
        [finalizeSig]: cleanFinalizeTx,
      }),
    );
    expect(resInv.valid).toBe(false);
    if (!resInv.valid) expect(resInv.failure_reason).toBe("tx_order_invalid");
  });
});
