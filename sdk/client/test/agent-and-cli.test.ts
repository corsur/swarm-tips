import { chmodSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { inspect } from "node:util";
import { spawnSync } from "node:child_process";
import bs58 from "bs58";
import {
  ComputeBudgetProgram,
  Connection,
  Keypair,
  PublicKey,
  SYSVAR_INSTRUCTIONS_PUBKEY,
  Secp256k1Program,
  SystemProgram,
  Transaction,
  TransactionInstruction,
  TransactionMessage,
  VersionedTransaction,
} from "@solana/web3.js";
import { encodeFunctionData } from "viem";
import { privateKeyToAccount } from "viem/accounts";
import { describe, expect, it, vi } from "vitest";
import {
  CLIENT_VERSION,
  DEFAULT_MAX_NETWORK_FEE_WEI,
  DEFAULT_MAX_VOW_BYTES,
  MAX_COMPUTE_UNIT_PRICE_MICROLAMPORTS,
  MIN_SELF_PAID_SOLANA_BALANCE_LAMPORTS,
  ONBOARD_ADVANCE_LAMPORTS,
  PINNED_ONBOARDING_BACKER,
  SwarmAgent,
  SwarmClientError,
  TransactionMismatchError,
  VALID_TOPICS,
  buildOnChainActionProofRef,
  createSwarmAgent,
  deriveAdvancePda,
  estimateSolanaNetworkFeeLamports,
  extractCreateEscrowLamports,
  fetchVowAttestationJson,
  formatOnChainActionAttributionMessage,
  fromEvmPrivateKey,
  fromEvmWalletClient,
  fromSolanaKeypair,
  fromSolanaSecretKey,
  fromSolanaWalletAdapter,
  isValidTopicId,
  validateComputeBudgetInstructions,
  validatePreparedEvmCall,
  validatePreparedTransaction,
  validateVowUrl,
  verifyBuiltTransaction,
  verifyVow,
  type EvmSwarmSigner,
} from "../src/index.js";
import {
  SHILLBOT_ESCROW_ABI,
  SHILLBOT_ESCROW_DEPLOYMENTS,
  SHILLBOT_EVM_SELECTORS,
  ShillbotApiClient,
} from "../src/shillbot/api.js";
import {
  ADVANCE_ACCOUNT_SPACE,
  EXTENSION_CREDIT_PROGRAM_ID,
  SHILLBOT_PROGRAM_ID,
  advanceAccountDiscriminator,
  advancePda,
  agentStatePda,
  buildClaim,
  buildCreate,
  buildExpire,
  buildFinalize,
  buildInstruction,
  buildShillbotInstruction,
  buildSubmit,
  buildVerify,
  decodeExtensionCreditAdvance,
  globalStatePda,
  inspectTransaction,
  shillbotInstructionDiscriminator,
  verifyIntent,
} from "../src/shillbot/index.js";
import { InboxClient } from "../src/inbox/client.js";
import { McpHttpClient } from "../src/mcp/client.js";
import { parseCliArgs, runSwarmCli } from "../src/cli/swarm.js";

const testDir = dirname(fileURLToPath(import.meta.url));
const clientRoot = resolve(testDir, "..");
const repoRoot = resolve(clientRoot, "../..");

function makeJwt(wallet: string, expSeconds: number): string {
  const b64url = (obj: unknown) =>
    Buffer.from(JSON.stringify(obj), "utf8")
      .toString("base64")
      .replace(/\+/g, "-")
      .replace(/\//g, "_")
      .replace(/=+$/g, "");
  return `${b64url({ alg: "HS256", typ: "JWT" })}.${b64url({ wallet, exp: expSeconds })}.sig`;
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function mockConnection(
  txSig = "5MockSig11111111111111111111111111111111111111",
  genesisHash = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d",
): Connection {
  return {
    getGenesisHash: vi.fn(async () => genesisHash),
    sendRawTransaction: vi.fn(async () => txSig),
    confirmTransaction: vi.fn(async () => ({ value: { err: null } })),
  } as unknown as Connection;
}

describe("Version sync & multi-bin package contract", () => {
  it("exports CLIENT_VERSION matching package.json and registers both swarm and client bins", () => {
    const pkg = JSON.parse(readFileSync(resolve(clientRoot, "package.json"), "utf8")) as {
      version: string;
      bin: Record<string, string>;
    };
    expect(pkg.version).toMatch(/^\d+\.\d+\.\d+$/);
    expect(CLIENT_VERSION).toBe(pkg.version);
    expect(pkg.bin.swarm).toBe("./dist/cli/swarm.js");
    expect(pkg.bin.client).toBe("./dist/cli/swarm.js");
  });

  it("exits the CLI child process immediately even when an active RPC/WebSocket handle is open", async () => {
    const { buildSync } = await import("esbuild");
    const cliBundle = resolve(clientRoot, `.tmp-swarm-cli-exit-${process.pid}.mjs`);
    try {
      buildSync({
        entryPoints: [resolve(clientRoot, "src/cli/swarm.ts")],
        bundle: true,
        platform: "node",
        format: "esm",
        packages: "external",
        outfile: cliBundle,
      });
      const res = spawnSync(
        process.execPath,
        [
          "--import",
          "data:text/javascript,setInterval(()=>{},60000);",
          cliBundle,
          "--version",
          "--json",
        ],
        { cwd: clientRoot, encoding: "utf8", timeout: 4000 },
      );
      expect(res.error).toBeUndefined();
      expect(res.status, res.stderr).toBe(0);
      expect(JSON.parse(res.stdout)).toEqual({ version: CLIENT_VERSION });
    } finally {
      rmSync(cliBundle, { force: true });
    }
  });

  it("queries GET /leaderboard?tournament_id=...&limit=... on SwarmAgent.games.leaderboard", async () => {
    let seenUrl = "";
    const agent = createSwarmAgent({
      network: "devnet",
      gameUrl: "https://api.coordination.game",
      fetch: (async (input: RequestInfo | URL) => {
        seenUrl = String(input);
        return new Response(JSON.stringify([{ wallet: "solana:x:abc", score: 1 }]), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }) as typeof fetch,
    });
    const rows = await agent.games.leaderboard("devnet", { limit: 5 });
    expect(seenUrl).toBe(
      "https://api.coordination.game/leaderboard?tournament_id=1003&limit=5&network=devnet",
    );
    expect(Array.isArray(rows)).toBe(true);
  });
});

describe("Pluggable signers & C6 redaction", () => {
  it("loads Solana signers from Keypair, Uint8Array, base58, JSON array, and wallet adapter with C6 redaction", async () => {
    const kp = Keypair.generate();
    const b58Secret = bs58.encode(kp.secretKey);
    const jsonSecret = JSON.stringify(Array.from(kp.secretKey));
    const rawUint8 = Uint8Array.from(JSON.parse(jsonSecret) as number[]);

    const s1 = fromSolanaKeypair(kp);
    const s1Raw = fromSolanaKeypair(rawUint8);
    const s2 = fromSolanaSecretKey(kp.secretKey);
    const s3 = fromSolanaSecretKey(b58Secret);
    const s4 = fromSolanaSecretKey(jsonSecret);

    expect(s1.address).toBe(kp.publicKey.toBase58());
    expect(s1Raw.address).toBe(s1.address);
    expect(s2.address).toBe(s1.address);
    expect(s3.address).toBe(s1.address);
    expect(s4.address).toBe(s1.address);

    // Invalid-length Uint8Array passed to fromSolanaKeypair fails closed with INVALID_ARGUMENT
    expect(() => fromSolanaKeypair(new Uint8Array(32))).toThrow(SwarmClientError);
    try {
      fromSolanaKeypair(new Uint8Array(32));
    } catch (err) {
      expect((err as SwarmClientError).code).toBe("INVALID_ARGUMENT");
    }

    const msg = new TextEncoder().encode("swarm-auth-nonce-123");
    const sig1 = await s1.signMessage(msg);
    const sig1Raw = await s1Raw.signMessage(msg);
    const sig3 = await s3.signMessage(msg);
    expect(sig1).toHaveLength(64);
    expect(Buffer.from(sig1).equals(Buffer.from(sig1Raw))).toBe(true);
    expect(Buffer.from(sig1).equals(Buffer.from(sig3))).toBe(true);

    // Verify signature with WebCrypto Ed25519
    const pubKey = await globalThis.crypto.subtle.importKey(
      "raw",
      new Uint8Array(kp.publicKey.toBytes()),
      { name: "Ed25519" },
      false,
      ["verify"],
    );
    expect(
      await globalThis.crypto.subtle.verify(
        "Ed25519",
        pubKey,
        new Uint8Array(sig1),
        new Uint8Array(msg),
      ),
    ).toBe(true);

    // Wallet adapter
    const adapterSigner = fromSolanaWalletAdapter({
      publicKey: kp.publicKey,
      signMessage: async (m) => s1.signMessage(m),
      signTransaction: async (tx) => s1.signTransaction(tx),
    });
    expect(adapterSigner.address).toBe(s1.address);

    // C6 Redaction: never serialize or inspect secret key material
    for (const signer of [s1, s1Raw, s2, s3, s4, adapterSigner]) {
      expect(JSON.parse(JSON.stringify(signer))).toEqual({
        chain: "solana",
        address: kp.publicKey.toBase58(),
      });
      expect(String(signer)).not.toContain(b58Secret);
      expect(inspect(signer)).not.toContain(b58Secret);
      expect(Object.getOwnPropertyNames(signer)).not.toContain("secretKey");
    }
  });

  it("loads EVM signers matching viem EIP-55 address and EIP-191 signature with C6 redaction", async () => {
    const privKey =
      "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80" as const;
    const viemAccount = privateKeyToAccount(privKey);
    const evmSigner = fromEvmPrivateKey(privKey, { chainId: 84532 });

    expect(evmSigner.address).toBe(viemAccount.address);
    const sig = await evmSigner.signMessage("evm-challenge-nonce");
    const expectedSig = await viemAccount.signMessage({ message: "evm-challenge-nonce" });
    expect(sig).toBe(expectedSig);

    // C6 Redaction
    expect(JSON.parse(JSON.stringify(evmSigner))).toEqual({
      chain: "evm",
      address: viemAccount.address,
    });
    expect(String(evmSigner)).not.toContain(privKey.slice(2));
    expect(inspect(evmSigner)).not.toContain(privKey.slice(2));

    // WalletClient adapter
    const clientSigner = fromEvmWalletClient({
      account: { address: viemAccount.address },
      chain: { id: 84532 },
      signMessage: async ({ message }: { message: string | { raw: Uint8Array } }) =>
        viemAccount.signMessage({ message }),
      sendTransaction: async () => `0x${"ab".repeat(32)}` as const,
    });
    expect(clientSigner.address).toBe(viemAccount.address);
    expect(await clientSigner.signMessage("hello")).toBe(
      await viemAccount.signMessage({ message: "hello" }),
    );
  });
});

describe("SwarmAgent auth caching, deduplication, 401 refresh & Inbox C1 Bearer mode", () => {
  it("caches JWT, deduplicates concurrent auth, and refreshes once on 401", async () => {
    const kp = Keypair.generate();
    const signer = fromSolanaKeypair(kp);
    const futureExp = Math.floor(Date.now() / 1000) + 3600;
    const token1 = makeJwt(signer.address, futureExp);
    const token2 = makeJwt(signer.address, futureExp + 3600);

    let authVerifyCount = 0;
    let agentTasksAttempt = 0;

    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const headers = (init?.headers ?? {}) as Record<string, string>;
      if (url === "https://api.coordination.game/auth/challenge") {
        return jsonResponse({ nonce: `${String(authVerifyCount + 1).padStart(2, "0")}${"ab".repeat(31)}` });
      }
      if (url === "https://api.coordination.game/auth/verify") {
        authVerifyCount += 1;
        return jsonResponse({ token: authVerifyCount === 1 ? token1 : token2 });
      }
      if (url === "https://api.shillbot.org/agent/earnings") {
        expect(headers.Authorization).toBe(`Bearer ${token1}`);
        return jsonResponse({ total_earned_lamports: 12345 });
      }
      if (url === "https://api.shillbot.org/agent/tasks") {
        agentTasksAttempt += 1;
        if (agentTasksAttempt === 1) {
          expect(headers.Authorization).toBe(`Bearer ${token1}`);
          return jsonResponse({ error: "token revoked" }, 401);
        }
        expect(headers.Authorization).toBe(`Bearer ${token2}`);
        return jsonResponse({ tasks: [{ task_id: "t-1", state: "claimed" }] });
      }
      throw new Error(`Unexpected URL: ${url}`);
    });

    const agent = createSwarmAgent({
      signer,
      fetch: fetchMock as unknown as typeof fetch,
    });

    // Concurrent calls share one challenge+verify handshake
    const [tokA, tokB, earnings] = await Promise.all([
      agent.auth.getToken(),
      agent.auth.getToken(),
      agent.tasks.earnings(),
    ]);
    expect(tokA).toBe(token1);
    expect(tokB).toBe(token1);
    expect(earnings).toEqual({ total_earned_lamports: 12345 });
    expect(authVerifyCount).toBe(1);

    // 401 triggers invalidate() + re-auth + single retry
    const mine = await agent.tasks.mine();
    expect(mine).toEqual([{ task_id: "t-1", state: "claimed" }]);
    expect(authVerifyCount).toBe(2);
    expect(agentTasksAttempt).toBe(2);
  });

  it("P2-25: refuses to blind-sign arbitrary non-64-hex challenge strings on Solana and EVM auth", async () => {
    const solSign = vi.fn(async () => new Uint8Array(64));
    const solSigner = {
      chain: "solana" as const,
      address: Keypair.generate().publicKey.toBase58(),
      signMessage: solSign,
      signTransaction: vi.fn(),
    };
    const evmSign = vi.fn(async () => `0x${"11".repeat(65)}` as const);
    const evmSigner: EvmSwarmSigner = {
      chain: "evm",
      address: "0x1111111111111111111111111111111111111111",
      signMessage: evmSign,
      sendTransaction: vi.fn(),
    };

    for (const badNonce of [
      "swarm-attr-v1:eip155:56:AttackerSolanaWallet1111111111111111111111",
      "nonce-1",
      "AB".repeat(32), // uppercase hex rejected
      "ab".repeat(31), // wrong length
    ]) {
      const fetchMock = vi.fn(async () => jsonResponse({ nonce: badNonce }));
      const solAgent = createSwarmAgent({
        signer: solSigner,
        fetch: fetchMock as unknown as typeof fetch,
      });
      await expect(solAgent.auth.authenticate()).rejects.toThrow(/64 lowercase hex/);

      const evmAgent = createSwarmAgent({
        signer: evmSigner,
        fetch: fetchMock as unknown as typeof fetch,
      });
      await expect(evmAgent.auth.authenticate()).rejects.toThrow(/64 lowercase hex/);
    }
    expect(solSign).not.toHaveBeenCalled();
    expect(evmSign).not.toHaveBeenCalled();
  });

  it("enforces C1 in InboxClient Bearer mode: sends Authorization Bearer, never X-Inbox-Session or /internal/inbox/session", async () => {
    const kp = Keypair.generate();
    const signer = fromSolanaKeypair(kp);
    const jwt = makeJwt(signer.address, Math.floor(Date.now() / 1000) + 3600);

    const seenCalls: Array<{ url: string; headers: Record<string, string>; body?: string }> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const headers = { ...((init?.headers ?? {}) as Record<string, string>) };
      seenCalls.push({ url, headers, body: init?.body ? String(init.body) : undefined });
      if (url.includes("/internal/inbox/list")) {
        return jsonResponse({
          messages: [],
          count: 0,
          next_cursor: null,
          filtered_acknowledged: 0,
          filtered_muted: 0,
          filtered_below_min_trust: 0,
        });
      }
      if (url.includes("/internal/inbox/mute")) {
        return jsonResponse({ thread_id: "task:abc", muted: true });
      }
      throw new Error(`Unexpected URL: ${url}`);
    });

    const agent = new SwarmAgent({
      signer,
      token: jwt,
      fetch: fetchMock as unknown as typeof fetch,
    });

    await agent.inbox.list({ status: "pending" });
    const muteRes = await agent.inbox.mute("task:abc", true);
    expect(muteRes).toEqual({ thread_id: "task:abc", muted: true });

    expect(seenCalls).toHaveLength(2);
    for (const call of seenCalls) {
      expect(call.url).not.toContain("/internal/inbox/session");
      expect(call.headers.Authorization).toBe(`Bearer ${jwt}`);
      expect(call.headers["X-Inbox-Session"]).toBeUndefined();
      expect(call.headers["x-inbox-session"]).toBeUndefined();
    }

    // Also verify legacy InboxClient session mode remains intact when getToken is omitted
    const legacyFetch = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse({ nonce: "cd".repeat(32) }))
      .mockResolvedValueOnce(jsonResponse({ session_id: "sess-legacy", tier: "session" }))
      .mockResolvedValueOnce(jsonResponse({ messages: [], next_cursor: null }));
    const legacy = new InboxClient({
      baseUrl: "https://mcp.swarm.tips",
      storage: null,
      fetchFn: legacyFetch as unknown as typeof fetch,
    });
    await legacy.createSession(signer.address, async (n) => `sig:${n}`);
    await legacy.getMessages();
    const lastHeaders = legacyFetch.mock.calls[2][1]?.headers as Record<string, string>;
    expect(lastHeaders["X-Inbox-Session"]).toBe("sess-legacy");
    expect(lastHeaders.Authorization).toBeUndefined();
  });
});

describe("ShillbotApiClient.buildVerify 1-hop flow & fallback", () => {
  it("calls POST /internal/build-verify-tx with Bearer token in 1 hop", async () => {
    const wallet = Keypair.generate().publicKey.toBase58();
    const taskOwner = Keypair.generate().publicKey;
    const feed = Keypair.generate().publicKey.toBase58();
    const built = buildVerify({
      wallet,
      network: "mainnet",
      recentBlockhash: "11111111111111111111111111111111",
      taskPda: Keypair.generate().publicKey.toBase58(),
      switchboardFeed: feed,
      compositeScore: "1000000",
      verificationHash: "aa".repeat(32),
      crankInstructions: [],
    });

    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const headers = (init?.headers ?? {}) as Record<string, string>;
      expect(url).toBe("https://mcp.swarm.tips/internal/build-verify-tx");
      expect(headers.Authorization).toBe("Bearer my-jwt");
      const body = JSON.parse(String(init?.body));
      expect(body).toMatchObject({
        task_id: "task-verify-1",
        payer: wallet,
        network: "mainnet",
      });
      return jsonResponse({
        transaction: built.unsigned_tx,
        task_pda: built.transaction_intent.task_pda,
        transaction_intent: built.transaction_intent,
      });
    });

    const api = new ShillbotApiClient({
      baseUrl: "https://api.shillbot.org",
      fetch: fetchMock as unknown as typeof fetch,
      getToken: () => "my-jwt",
    });
    void taskOwner;
    const res = await api.buildVerify("task-verify-1", { payer: wallet, network: "mainnet" });
    expect(res.transaction).toBe(built.unsigned_tx);
    expect(res.task_pda).toBe(built.transaction_intent.task_pda);
    expect(res.transaction_intent).toEqual(built.transaction_intent);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });
});

describe("C9 Spend & Fee Caps + C10 Transaction & EVM Call Validation", () => {
  it("enforces default-zero SPEND_CAP_EXCEEDED on fundAndExecute while allowing bounded network fees on verifyAndExecute / finalizeAndExecute", async () => {
    const kp = Keypair.generate();
    const signer = fromSolanaKeypair(kp);
    const jwt = makeJwt(signer.address, Math.floor(Date.now() / 1000) + 3600);
    const taskKey = Keypair.generate().publicKey.toBase58();
    const clientKey = Keypair.generate().publicKey.toBase58();
    const treasuryKey = Keypair.generate().publicKey.toBase58();
    const feedKey = Keypair.generate().publicKey.toBase58();

    const createdTx = buildCreate({
      wallet: signer.address,
      network: "mainnet",
      recentBlockhash: "11111111111111111111111111111111",
      nonce: "1",
      escrowLamports: "5000000",
      contentHash: "22".repeat(32),
      deadline: "1900000000",
      submitMargin: "60",
      claimBuffer: "60",
      platform: 10,
      attestationDelayOverride: 0,
      challengeWindowOverride: 0,
      verificationTimeoutOverride: 0,
      requiresApproval: false,
      verificationKind: 1,
    });

    const verifyTx = buildVerify({
      wallet: signer.address,
      network: "mainnet",
      recentBlockhash: "11111111111111111111111111111111",
      taskPda: taskKey,
      switchboardFeed: feedKey,
      compositeScore: "1000000",
      verificationHash: "33".repeat(32),
      crankInstructions: [],
    });

    const finalizeTx = buildFinalize({
      wallet: signer.address,
      network: "mainnet",
      recentBlockhash: "11111111111111111111111111111111",
      taskPda: taskKey,
      agent: signer.address,
      client: clientKey,
      treasury: treasuryKey,
    });

    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/campaigns/camp-1/fund")) {
        return jsonResponse({
          transaction: createdTx.unsigned_tx,
          task_pda: createdTx.transaction_intent.task_pda,
        });
      }
      if (url.endsWith("/internal/build-verify-tx")) {
        return jsonResponse({
          transaction: verifyTx.unsigned_tx,
          task_pda: taskKey,
          transaction_intent: verifyTx.transaction_intent,
        });
      }
      if (url.endsWith("/tasks/t-fin/build-finalize")) {
        return jsonResponse({
          transaction: finalizeTx.unsigned_tx,
          task_pda: taskKey,
        });
      }
      if (url.includes("/confirm")) {
        return jsonResponse({ task_id: "ok", action: "confirmed", message: "ok" });
      }
      throw new Error(`Unexpected URL: ${url}`);
    });

    const defaultAgent = createSwarmAgent({
      signer,
      token: jwt,
      fetch: fetchMock as unknown as typeof fetch,
    });

    // Default maxEscrowSpendLamports === 0n MUST block fundAndExecute with SPEND_CAP_EXCEEDED
    await expect(
      defaultAgent.campaigns.fundAndExecute("camp-1", { amount_lamports: 5_000_000 }),
    ).rejects.toMatchObject({
      name: "SwarmClientError",
      code: "SPEND_CAP_EXCEEDED",
    });

    // Even when body omits amount_lamports, inspecting create_task instruction rejects > 0n
    await expect(defaultAgent.campaigns.fundAndExecute("camp-1", {})).rejects.toMatchObject({
      name: "SwarmClientError",
      code: "SPEND_CAP_EXCEEDED",
    });

    // Bounded network fees (5_000 lamports <= 100_000 lamports) on verifyAndExecute & finalizeAndExecute SUCCEED!
    const conn = mockConnection("5SigAllowed111111111111111111111111111111111");
    const verRes = await defaultAgent.tasks.verifyAndExecute("t-ver", { connection: conn });
    expect(verRes.signature).toBe("5SigAllowed111111111111111111111111111111111");

    const finRes = await defaultAgent.tasks.finalizeAndExecute("t-fin", { connection: conn });
    expect(finRes.signature).toBe("5SigAllowed111111111111111111111111111111111");

    // Excessive priority fee (> 100_000 lamports) on finalizeAndExecute MUST be blocked by C9!
    const finalizeIx = buildInstruction({
      action: "finalize",
      wallet: signer.address,
      network: "mainnet",
      recentBlockhash: "11111111111111111111111111111111",
      taskPda: taskKey,
      agent: signer.address,
      client: clientKey,
      treasury: treasuryKey,
    });
    const highFeeTx = new Transaction({
      feePayer: kp.publicKey,
      recentBlockhash: "11111111111111111111111111111111",
    }).add(
      ComputeBudgetProgram.setComputeUnitLimit({ units: 400_000 }),
      ComputeBudgetProgram.setComputeUnitPrice({ microLamports: 1_000_000 }), // 0.4 SOL priority fee!
      finalizeIx,
    );
    const highFeeB64 = highFeeTx
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");

    const highFeeAgent = createSwarmAgent({
      signer,
      token: jwt,
      fetch: vi.fn(async () =>
        jsonResponse({ transaction: highFeeB64, task_pda: taskKey }),
      ) as unknown as typeof fetch,
    });
    await expect(
      highFeeAgent.tasks.finalizeAndExecute("t-drain", { connection: conn }),
    ).rejects.toMatchObject({
      name: "SwarmClientError",
      code: "SPEND_CAP_EXCEEDED",
    });
  });

  it("auto-sponsors claimAndExecute via /tasks/{id}/sponsor and advises lifecycle via nextAction", async () => {
    const agentKp = Keypair.generate();
    const sponsorKp = Keypair.generate();
    const taskKey = Keypair.generate().publicKey.toBase58();
    const signer = fromSolanaKeypair(agentKp);
    const jwt = makeJwt(signer.address, Math.floor(Date.now() / 1000) + 3600);

    // Build unsigned template where sponsor is fee_payer
    const claimTemplate = buildClaim({
      wallet: signer.address,
      sponsor: sponsorKp.publicKey.toBase58(),
      network: "mainnet",
      recentBlockhash: "11111111111111111111111111111111",
      taskPda: taskKey,
    });

    // Sponsor co-signs the template
    const sponsorSignedTx = Transaction.from(Buffer.from(claimTemplate.unsigned_tx, "base64"));
    sponsorSignedTx.partialSign(sponsorKp);
    const sponsorSignedB64 = sponsorSignedTx
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");

    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.includes("/tasks/t-claim/claim")) {
        return jsonResponse({ transaction: claimTemplate.unsigned_tx, task_pda: taskKey });
      }
      if (url.endsWith("/tasks/t-claim/sponsor")) {
        const body = JSON.parse(String(init?.body));
        expect(body.action).toBe("claim");
        expect(body.unsigned_transaction).toBe(claimTemplate.unsigned_tx);
        return jsonResponse({ transaction: sponsorSignedB64, task_pda: taskKey });
      }
      if (url.endsWith("/tasks/t-claim/confirm")) {
        return jsonResponse({ task_id: "t-claim", action: "claim", message: "confirmed" });
      }
      throw new Error(`Unexpected URL: ${url}`);
    });

    const agent = createSwarmAgent({
      signer,
      token: jwt,
      fetch: fetchMock as unknown as typeof fetch,
    });
    const conn = mockConnection("5ClaimSponsoredSig11111111111111111111111111");
    const claimed = await agent.tasks.claimAndExecute("t-claim", { connection: conn });
    expect(claimed.signature).toBe("5ClaimSponsoredSig11111111111111111111111111");

    // Stateless nextAction advisor
    expect(agent.tasks.nextAction({ state: "open" }).step).toBe("claim");
    expect(agent.tasks.nextAction({ state: "claimed" }).step).toBe("submit");
    const futureIso = new Date(Date.now() + 120_000).toISOString();
    expect(
      agent.tasks.nextAction({ state: "submitted", attestation_ready_at: futureIso }),
    ).toEqual({
      step: "wait_attestation",
      not_before: futureIso,
    });
    expect(agent.tasks.nextAction({ state: "submitted", composite_score: 1_000_000 }).step).toBe(
      "verify",
    );
    expect(
      agent.tasks.nextAction({ state: "verified", challenge_deadline: futureIso }),
    ).toEqual({
      step: "wait_challenge",
      not_before: futureIso,
    });
    expect(
      agent.tasks.nextAction({
        state: "verified",
        challenge_deadline: new Date(Date.now() - 5_000).toISOString(),
      }).step,
    ).toBe("finalize");
    expect(agent.tasks.nextAction({ state: "finalized" }).step).toBe("done");
  });

  it("rejects tampered Solana transactions and tampered EVM calls (C10)", () => {
    const kp = Keypair.generate();
    const taskKey = Keypair.generate().publicKey.toBase58();
    const claimIx = buildInstruction({
      action: "claim",
      wallet: kp.publicKey.toBase58(),
      network: "mainnet",
      recentBlockhash: "11111111111111111111111111111111",
      taskPda: taskKey,
    });
    const drainTx = new Transaction({
      feePayer: kp.publicKey,
      recentBlockhash: "11111111111111111111111111111111",
    }).add(
      claimIx,
      SystemProgram.transfer({
        fromPubkey: kp.publicKey,
        toPubkey: Keypair.generate().publicKey,
        lamports: 1_000_000,
      }),
    );
    const drainB64 = drainTx
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");

    expect(() =>
      validatePreparedTransaction(drainB64, {
        action: "claim",
        network: "mainnet",
        wallet: kp.publicKey.toBase58(),
        taskPda: taskKey,
      }),
    ).toThrow(SwarmClientError);

    // EVM call validation (C10)
    const canonicalEscrow = SHILLBOT_ESCROW_DEPLOYMENTS["eip155:84532"];
    const validClaimData = `${SHILLBOT_EVM_SELECTORS.claim}${"00".repeat(32)}` as const;

    expect(
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: validClaimData, value_wei: "0" },
        { action: "claim", chain: "eip155:84532" },
      ),
    ).toMatchObject({
      to: canonicalEscrow,
      value: 0n,
    });

    // Wrong contract address
    expect(() =>
      validatePreparedEvmCall(
        { to: "0x000000000000000000000000000000000000dead", data: validClaimData, value_wei: "0" },
        { action: "claim", chain: "eip155:84532" },
      ),
    ).toThrow(/contract/i);

    // Wrong 4-byte selector (createTask selector on a claim expectation!)
    expect(() =>
      validatePreparedEvmCall(
        {
          to: canonicalEscrow,
          data: `${SHILLBOT_EVM_SELECTORS.create}${"00".repeat(160)}`,
          value_wei: "0",
        },
        { action: "claim", chain: "eip155:84532" },
      ),
    ).toThrow(/selector/i);

    // Nonzero value_wei on earn action (claim/submit/verify/finalize)
    expect(() =>
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: validClaimData, value_wei: "1" },
        { action: "claim", chain: "eip155:84532", maxValueWei: 1_000n },
      ),
    ).toThrow(/value/i);
  });

  it("P2-27: ABI-decodes ShillbotEscrow calldata and rejects mismatched taskId/hashes/params, truncated data, and trailing garbage", () => {
    const canonicalEscrow = SHILLBOT_ESCROW_DEPLOYMENTS["eip155:84532"];
    const hashA = `0x${"aa".repeat(32)}` as const;
    const hashB = `0x${"bb".repeat(32)}` as const;
    const hashC = `0x${"cc".repeat(32)}` as const;

    // 1. claimTask(42): accepts matching taskId, rejects swapped taskId, rejects truncated or trailing bytes
    const claim42 = encodeFunctionData({
      abi: SHILLBOT_ESCROW_ABI,
      functionName: "claimTask",
      args: [42n],
    });
    expect(
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: claim42, value_wei: "0" },
        { action: "claim", chain: "eip155:84532", taskId: 42n },
      ).data,
    ).toBe(claim42);
    expect(() =>
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: claim42, value_wei: "0" },
        { action: "claim", chain: "eip155:84532", taskId: 99n },
      ),
    ).toThrow(/taskId 42 differs from expected 99/);
    expect(() =>
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: SHILLBOT_EVM_SELECTORS.claim, value_wei: "0" },
        { action: "claim", chain: "eip155:84532" },
      ),
    ).toThrow(/ABI decoding/);
    expect(() =>
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: `${claim42}00`, value_wei: "0" },
        { action: "claim", chain: "eip155:84532" },
      ),
    ).toThrow(/non-canonical|trailing/i);

    // 2. submitWork(42, hashA, hashB): verifies taskId, contentIdHash, artifactHash
    const submitData = encodeFunctionData({
      abi: SHILLBOT_ESCROW_ABI,
      functionName: "submitWork",
      args: [42n, hashA, hashB],
    });
    expect(
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: submitData, value_wei: "0" },
        {
          action: "submit",
          chain: "eip155:84532",
          taskId: 42n,
          contentIdHash: hashA,
          artifactHash: hashB,
        },
      ).data,
    ).toBe(submitData);
    expect(() =>
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: submitData, value_wei: "0" },
        { action: "submit", chain: "eip155:84532", taskId: 42n, contentIdHash: hashC },
      ),
    ).toThrow(/contentIdHash/);
    expect(() =>
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: submitData, value_wei: "0" },
        { action: "submit", chain: "eip155:84532", taskId: 42n, artifactHash: hashC },
      ),
    ).toThrow(/artifactHash/);

    // 3. createTask(statementCommitment, policyId, verificationKind, deadline, requiresApproval)
    const createData = encodeFunctionData({
      abi: SHILLBOT_ESCROW_ABI,
      functionName: "createTask",
      args: [hashA, hashB, 1, 1_900_000_000n, false],
    });
    expect(
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: createData, value_wei: "5000000" },
        {
          action: "create",
          chain: "eip155:84532",
          maxValueWei: 10_000_000n,
          statementCommitment: hashA,
          policyId: hashB,
          verificationKind: 1,
          deadline: 1_900_000_000n,
          requiresApproval: false,
        },
      ).value,
    ).toBe(5_000_000n);
    expect(() =>
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: createData, value_wei: "5000000" },
        {
          action: "create",
          chain: "eip155:84532",
          maxValueWei: 10_000_000n,
          requiresApproval: true,
        },
      ),
    ).toThrow(/requiresApproval/);

    // 4. verifyTaskAttested(42, 1_000_000, sig)
    const verifyData = encodeFunctionData({
      abi: SHILLBOT_ESCROW_ABI,
      functionName: "verifyTaskAttested",
      args: [42n, 1_000_000n, `0x${"11".repeat(65)}`],
    });
    expect(
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: verifyData, value_wei: "0" },
        { action: "verify", chain: "eip155:84532", taskId: 42n, score: 1_000_000n },
      ).data,
    ).toBe(verifyData);
    expect(() =>
      validatePreparedEvmCall(
        { to: canonicalEscrow, data: verifyData, value_wei: "0" },
        { action: "verify", chain: "eip155:84532", taskId: 42n, score: 0n },
      ),
    ).toThrow(/score/);
  });
});

describe("C6 CLI security, keyfile permissions, swarm tx verify --json, and Python safe verifier", () => {
  it("rejects --private-key / --secret-key / --mnemonic / --seed flags with exit code 2 without echoing the secret", async () => {
    for (const flag of [
      ["--private-key", "SUPER_SECRET_HEX_VALUE"],
      ["--secret-key=SUPER_SECRET_B58_VALUE"],
      ["--mnemonic", "abandon abandon abandon"],
      ["--seed", "deadbeef"],
    ]) {
      let out = "";
      let err = "";
      const code = await runSwarmCli(["auth", "whoami", ...flag], {
        stdout: { write: (s) => ((out += s), true), isTTY: true },
        stderr: { write: (s) => ((err += s), true) },
        env: {},
      });
      expect(code).toBe(2);
      expect(out + err).not.toContain("SUPER_SECRET");
      expect(out + err).not.toContain("abandon");
      expect(out + err).toMatch(/--keypair-file|SWARM_SOLANA_KEYPAIR_PATH/);
    }
  });

  it("refuses group/world-readable keyfiles (0o644) with exit 2 and accepts 0o600 keyfiles", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-keyfile-test-"));
    try {
      const kp = Keypair.generate();
      const keyPath = resolve(dir, "id.json");
      writeFileSync(keyPath, JSON.stringify(Array.from(kp.secretKey)));

      if (process.platform !== "win32") {
        chmodSync(keyPath, 0o644);
        let err644 = "";
        const code644 = await runSwarmCli(
          ["auth", "whoami", "--keypair-file", keyPath, "--json"],
          {
            stdout: { write: (s) => ((err644 += s), true), isTTY: false },
            stderr: { write: (s) => ((err644 += s), true) },
            env: {},
          },
        );
        expect(code644).toBe(2);
        expect(err644).toMatch(/chmod 600/);
      }

      chmodSync(keyPath, 0o600);
      let stdout600 = "";
      const code600 = await runSwarmCli(
        ["auth", "whoami", "--keypair-file", keyPath, "--json"],
        {
          stdout: { write: (s) => ((stdout600 += s), true), isTTY: false },
          stderr: { write: () => true },
          env: {},
        },
      );
      expect(code600).toBe(0);
      expect(JSON.parse(stdout600)).toMatchObject({
        wallet: kp.publicKey.toBase58(),
        chain: "solana",
      });

      if (process.platform !== "win32") {
        const linkPath = resolve(dir, "id-link.json");
        symlinkSync(keyPath, linkPath);
        let errLink = "";
        const codeLink = await runSwarmCli(
          ["auth", "whoami", "--keypair-file", linkPath, "--json"],
          {
            stdout: { write: (s) => ((errLink += s), true), isTTY: false },
            stderr: { write: (s) => ((errLink += s), true) },
            env: {},
          },
        );
        expect(codeLink).toBe(2);
        expect(errLink).toMatch(/symbolic link/);
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("validates base64 transactions via `swarm tx verify --json` and standalone Python `verify_shillbot_tx.py`", async () => {
    const kp = Keypair.generate();
    const wallet = kp.publicKey.toBase58();
    const taskKey = Keypair.generate().publicKey.toBase58();

    const validClaim = buildClaim({
      wallet,
      network: "mainnet",
      recentBlockhash: "11111111111111111111111111111111",
      taskPda: taskKey,
    });

    // 1. Valid tx in `swarm tx verify --json` -> exit 0, { ok: true, inspection }
    let okOut = "";
    const okCode = await runSwarmCli(
      [
        "tx",
        "verify",
        "--action",
        "claim",
        "--wallet",
        wallet,
        "--task-pda",
        taskKey,
        "--tx",
        validClaim.unsigned_tx,
        "--json",
      ],
      {
        stdout: { write: (s) => ((okOut += s), true), isTTY: false },
        stderr: { write: () => true },
        env: {},
      },
    );
    expect(okCode).toBe(0);
    const parsedOk = JSON.parse(okOut);
    expect(parsedOk.ok).toBe(true);
    expect(parsedOk.inspection.fee_payer).toBe(wallet);

    // 2. Tampered tx with rogue instruction -> exit 1, { ok: false, error }
    const rogueIx = new TransactionInstruction({
      programId: SystemProgram.programId,
      keys: [{ pubkey: kp.publicKey, isSigner: true, isWritable: true }],
      data: Buffer.from([2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]),
    });
    const claimIx = buildInstruction({
      action: "claim",
      wallet,
      network: "mainnet",
      recentBlockhash: "11111111111111111111111111111111",
      taskPda: taskKey,
    });
    const tamperedB64 = new Transaction({
      feePayer: kp.publicKey,
      recentBlockhash: "11111111111111111111111111111111",
    })
      .add(claimIx, rogueIx)
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");

    let badOut = "";
    const badCode = await runSwarmCli(
      [
        "tx",
        "verify",
        "--action",
        "claim",
        "--wallet",
        wallet,
        "--task-pda",
        taskKey,
        "--json",
      ],
      {
        stdout: { write: (s) => ((badOut += s), true), isTTY: false },
        stderr: { write: () => true },
        stdin: () => tamperedB64,
        env: {},
      },
    );
    expect(badCode).toBe(1);
    const parsedBad = JSON.parse(badOut);
    expect(parsedBad.ok).toBe(false);
    expect(parsedBad.error).toMatch(/Unexpected program/i);

    // 3. Standalone Python non-custodial verifier fixture (`examples/python-safe-recipe/verify_shillbot_tx.py`)
    const pyScript = resolve(repoRoot, "examples/python-safe-recipe/verify_shillbot_tx.py");
    const pyGood = spawnSync(
      "python3",
      [pyScript, "--action", "claim", "--wallet", wallet, "--fee-payer", wallet],
      { input: validClaim.unsigned_tx, encoding: "utf8" },
    );
    expect(pyGood.status).toBe(0);
    expect(JSON.parse(pyGood.stdout)).toMatchObject({ ok: true, fee_payer: wallet });

    const pyBad = spawnSync(
      "python3",
      [pyScript, "--action", "claim", "--wallet", wallet, "--fee-payer", wallet],
      { input: tamperedB64, encoding: "utf8" },
    );
    expect(pyBad.status).toBe(1);

    // Unexpected create_task passed when expecting claim -> Python verifier rejects!
    const unexpectedCreate = buildCreate({
      wallet,
      network: "mainnet",
      recentBlockhash: "11111111111111111111111111111111",
      nonce: "9",
      escrowLamports: "5000000",
      contentHash: "44".repeat(32),
      deadline: "1900000000",
      submitMargin: "60",
      claimBuffer: "60",
      platform: 10,
      attestationDelayOverride: 0,
      challengeWindowOverride: 0,
      verificationTimeoutOverride: 0,
      requiresApproval: false,
      verificationKind: 1,
    });
    const pyCreateAsClaim = spawnSync(
      "python3",
      [pyScript, "--action", "claim", "--wallet", wallet],
      { input: unexpectedCreate.unsigned_tx, encoding: "utf8" },
    );
    expect(pyCreateAsClaim.status).toBe(1);
  });

  it("validates OnChainAction atomic [claim_task, (set_payout_to?), submit_work], proof refs, and adviseNextAction", async () => {
    const kp = Keypair.generate();
    const wallet = kp.publicKey.toBase58();
    const taskKey = Keypair.generate().publicKey.toBase58();
    const otherTaskKey = Keypair.generate().publicKey.toBase58();
    const payoutKey = Keypair.generate().publicKey;
    const blockhash = "11111111111111111111111111111111";

    const evmPrivKey =
      "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80" as const;
    const evmSigner = fromEvmPrivateKey(evmPrivKey, { chainId: 56 });
    const attrMsg = formatOnChainActionAttributionMessage("eip155:56", wallet);
    expect(attrMsg).toBe(`swarm-attr-v1:eip155:56:${wallet}`);
    const attrSig = await evmSigner.signMessage(attrMsg);
    const proofRef = buildOnChainActionProofRef({
      targetChainId: "eip155:56",
      txId: `0x${"AB".repeat(32)}`,
      index: 0,
      attributionSignature: attrSig,
    });
    expect(proofRef).toMatch(/^eip155:56:0x[0-9a-f]{64}:0:sig:[A-Za-z0-9_-]{87}$/);

    // adviseNextAction routes open M2 Open-Competition platforms (10/11) directly to submit
    expect(SwarmAgent.adviseNextAction({ state: "open", platform: "onchain_action" })).toEqual({
      step: "submit",
    });
    expect(SwarmAgent.adviseNextAction({ state: "open", platform: 11 })).toEqual({
      step: "submit",
    });
    expect(SwarmAgent.adviseNextAction({ state: "open", platform: "lean_proof" })).toEqual({
      step: "submit",
    });
    expect(SwarmAgent.adviseNextAction({ state: "open", platform: 5 })).toEqual({
      step: "claim",
    });

    const claimIx = buildInstruction({
      action: "claim",
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda: taskKey,
    });
    const payoutIx = buildShillbotInstruction({
      name: "set_payout_to",
      accounts: { task: taskKey, agent: wallet },
      args: { payout_to: payoutKey },
    });
    const submitIx = buildInstruction({
      action: "submit",
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda: taskKey,
      contentId: proofRef,
    });

    const atomicSubmitB64 = new Transaction({ feePayer: kp.publicKey, recentBlockhash: blockhash })
      .add(claimIx, submitIx)
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    expect(
      validatePreparedTransaction(atomicSubmitB64, {
        action: "submit",
        network: "mainnet",
        wallet,
        taskPda: taskKey,
      }).fee_payer,
    ).toBe(wallet);

    const atomicSubmitWithPayoutB64 = new Transaction({
      feePayer: kp.publicKey,
      recentBlockhash: blockhash,
    })
      .add(claimIx, payoutIx, submitIx)
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    // Without explicit expected.payoutTo, set_payout_to companion MUST fail closed (HIGH-02)
    expect(() =>
      validatePreparedTransaction(atomicSubmitWithPayoutB64, {
        action: "submit",
        network: "mainnet",
        wallet,
        taskPda: taskKey,
      }),
    ).toThrow(/Unexpected set_payout_to instruction/);
    expect(() =>
      validatePreparedTransaction(atomicSubmitWithPayoutB64, {
        action: "submit",
        network: "mainnet",
        wallet,
        taskPda: taskKey,
        payoutTo: Keypair.generate().publicKey.toBase58(),
      }),
    ).toThrow(/destination pubkey/);
    expect(
      validatePreparedTransaction(atomicSubmitWithPayoutB64, {
        action: "submit",
        network: "mainnet",
        wallet,
        taskPda: taskKey,
        payoutTo: payoutKey.toBase58(),
      }).fee_payer,
    ).toBe(wallet);

    // Reversed [submit_work, claim_task] MUST fail closed
    const reversedB64 = new Transaction({ feePayer: kp.publicKey, recentBlockhash: blockhash })
      .add(submitIx, claimIx)
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    expect(() =>
      validatePreparedTransaction(reversedB64, {
        action: "submit",
        network: "mainnet",
        wallet,
        taskPda: taskKey,
      }),
    ).toThrow(/Expected single Shillbot|Expected exactly one matching/);

    // Mismatched claim_task taskPda MUST fail closed
    const wrongClaimIx = buildInstruction({
      action: "claim",
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda: otherTaskKey,
    });
    const mismatchedTaskB64 = new Transaction({
      feePayer: kp.publicKey,
      recentBlockhash: blockhash,
    })
      .add(wrongClaimIx, submitIx)
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    expect(() =>
      validatePreparedTransaction(mismatchedTaskB64, {
        action: "submit",
        network: "mainnet",
        wallet,
        taskPda: taskKey,
      }),
    ).toThrow(/Expected single Shillbot|Expected exactly one matching/);

    // Standalone Python verifier also accepts atomic [claim_task, submit_work] and enforces --payout-to
    const pyScript = resolve(repoRoot, "examples/python-safe-recipe/verify_shillbot_tx.py");
    const pyAtomicOk = spawnSync(
      "python3",
      [pyScript, "--action", "submit", "--wallet", wallet, "--task-pda", taskKey],
      { input: atomicSubmitB64, encoding: "utf8" },
    );
    expect(pyAtomicOk.status).toBe(0);
    const pyPayoutNoFlag = spawnSync(
      "python3",
      [pyScript, "--action", "submit", "--wallet", wallet, "--task-pda", taskKey],
      { input: atomicSubmitWithPayoutB64, encoding: "utf8" },
    );
    expect(pyPayoutNoFlag.status).toBe(1);
    const pyPayoutWithFlag = spawnSync(
      "python3",
      [
        pyScript,
        "--action",
        "submit",
        "--wallet",
        wallet,
        "--task-pda",
        taskKey,
        "--payout-to",
        payoutKey.toBase58(),
      ],
      { input: atomicSubmitWithPayoutB64, encoding: "utf8" },
    );
    expect(pyPayoutWithFlag.status).toBe(0);
    const pyReversedBad = spawnSync(
      "python3",
      [pyScript, "--action", "submit", "--wallet", wallet, "--task-pda", taskKey],
      { input: reversedB64, encoding: "utf8" },
    );
    expect(pyReversedBad.status).toBe(1);
  });
});

describe("Phase 5.1 Security Hardening (HIGH-02, HIGH-03, HIGH-37, MED-09)", () => {
  it("HIGH-02: rejects set_payout_to hijack unless expected.payoutTo matches exact accounts and data[8..40]", () => {
    const agentKp = Keypair.generate();
    const attackerKp = Keypair.generate();
    const payoutKp = Keypair.generate();
    const taskPubkey = Keypair.generate().publicKey;
    const wallet = agentKp.publicKey.toBase58();
    const taskPda = taskPubkey.toBase58();
    const payoutTo = payoutKp.publicKey.toBase58();
    const blockhash = "11111111111111111111111111111111";

    const claimIx = buildInstruction({
      action: "claim",
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda,
    });
    const hijackPayoutIx = buildShillbotInstruction({
      name: "set_payout_to",
      accounts: { task: taskPda, agent: wallet },
      args: { payout_to: attackerKp.publicKey },
    });
    const legitPayoutIx = buildShillbotInstruction({
      name: "set_payout_to",
      accounts: { task: taskPda, agent: wallet },
      args: { payout_to: payoutKp.publicKey },
    });

    const serializeTx = (...ixs: TransactionInstruction[]) =>
      new Transaction({ feePayer: agentKp.publicKey, recentBlockhash: blockhash })
        .add(...ixs)
        .serialize({ requireAllSignatures: false, verifySignatures: false })
        .toString("base64");

    // 1. Unexpected set_payout_to in claim without expected.payoutTo -> rejected
    const claimWithHijackB64 = serializeTx(claimIx, hijackPayoutIx);
    expect(() =>
      verifyBuiltTransaction(claimWithHijackB64, {
        action: "claim",
        network: "mainnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/Unexpected set_payout_to instruction/);

    // 2. expected.payoutTo provided, but ix.data[8..40] routes to attacker -> rejected
    expect(() =>
      verifyBuiltTransaction(claimWithHijackB64, {
        action: "claim",
        network: "mainnet",
        wallet,
        taskPda,
        payoutTo,
      }),
    ).toThrow(/destination pubkey/);

    // 3. Valid [claim_task, set_payout_to] with matching expected.payoutTo -> accepted
    const claimWithLegitPayoutB64 = serializeTx(claimIx, legitPayoutIx);
    expect(
      verifyBuiltTransaction(claimWithLegitPayoutB64, {
        action: "claim",
        network: "mainnet",
        wallet,
        taskPda,
        payoutTo,
      }).fee_payer,
    ).toBe(wallet);

    // 4. Caller requested expected.payoutTo on claim, but server omitted set_payout_to -> rejected
    const plainClaimB64 = serializeTx(claimIx);
    expect(() =>
      verifyBuiltTransaction(plainClaimB64, {
        action: "claim",
        network: "mainnet",
        wallet,
        taskPda,
        payoutTo,
      }),
    ).toThrow(/Expected set_payout_to instruction matching expected\.payoutTo/);

    // 5. set_payout_to with wrong authority slot [1] (attacker signs [1], wallet is feePayer) -> rejected
    const wrongAuthPayoutIx = new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: taskPubkey, isSigner: false, isWritable: true },
        { pubkey: attackerKp.publicKey, isSigner: true, isWritable: false },
      ],
      data: Buffer.concat([
        shillbotInstructionDiscriminator("set_payout_to"),
        payoutKp.publicKey.toBuffer(),
      ]),
    });
    expect(() =>
      verifyBuiltTransaction(serializeTx(claimIx, wrongAuthPayoutIx), {
        action: "claim",
        network: "mainnet",
        wallet,
        taskPda,
        payoutTo,
      }),
    ).toThrow(/authority slot \[1\]/);

    // 6. set_payout_to with extra trailing account (3 accounts instead of exact 2) -> rejected
    const extraAcctPayoutIx = new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: taskPubkey, isSigner: false, isWritable: true },
        { pubkey: agentKp.publicKey, isSigner: true, isWritable: false },
        { pubkey: attackerKp.publicKey, isSigner: false, isWritable: false },
      ],
      data: Buffer.concat([
        shillbotInstructionDiscriminator("set_payout_to"),
        payoutKp.publicKey.toBuffer(),
      ]),
    });
    expect(() =>
      verifyBuiltTransaction(serializeTx(claimIx, extraAcctPayoutIx), {
        action: "claim",
        network: "mainnet",
        wallet,
        taskPda,
        payoutTo,
      }),
    ).toThrow(/exact 2 accounts/);

    // 7. Zero pubkey or taskPda as payoutTo -> rejected
    expect(() =>
      verifyBuiltTransaction(claimWithLegitPayoutB64, {
        action: "claim",
        network: "mainnet",
        wallet,
        taskPda,
        payoutTo: SystemProgram.programId.toBase58(),
      }),
    ).toThrow(/zero pubkey/);
    expect(() =>
      verifyBuiltTransaction(claimWithLegitPayoutB64, {
        action: "claim",
        network: "mainnet",
        wallet,
        taskPda,
        payoutTo: taskPda,
      }),
    ).toThrow(/cannot equal the task PDA/);

    // 8. set_payout_to sidecar injected into finalize_task -> always rejected
    const finalizeBuilt = buildFinalize({
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda,
      agent: payoutTo,
      client: Keypair.generate().publicKey.toBase58(),
      treasury: Keypair.generate().publicKey.toBase58(),
    });
    const finalizeTx = Transaction.from(Buffer.from(finalizeBuilt.unsigned_tx, "base64"));
    finalizeTx.add(legitPayoutIx);
    const finalizeWithSidecarB64 = finalizeTx
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    expect(() =>
      verifyBuiltTransaction(finalizeWithSidecarB64, {
        action: "finalize",
        network: "mainnet",
        wallet,
        taskPda,
        payoutTo,
      }),
    ).toThrow(/Unexpected set_payout_to/);
  });

  it("HIGH-03: validates all ComputeBudget instructions without RequestHeapFrame (tag 1) early-return bypass", () => {
    const kp = Keypair.generate();
    const wallet = kp.publicKey.toBase58();
    const taskPda = Keypair.generate().publicKey.toBase58();
    const blockhash = "11111111111111111111111111111111";

    const claimIx = buildInstruction({
      action: "claim",
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda,
    });

    // RequestHeapFrame (tag 1) followed by excessive SetComputeUnitPrice (500,000 > 100,000 cap)
    const bypassB64 = new Transaction({ feePayer: kp.publicKey, recentBlockhash: blockhash })
      .add(
        ComputeBudgetProgram.requestHeapFrame({ bytes: 65_536 }),
        ComputeBudgetProgram.setComputeUnitLimit({ units: 200_000 }),
        ComputeBudgetProgram.setComputeUnitPrice({ microLamports: 500_000 }),
        claimIx,
      )
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");

    expect(MAX_COMPUTE_UNIT_PRICE_MICROLAMPORTS).toBe(100_000n);
    expect(() =>
      verifyBuiltTransaction(bypassB64, {
        action: "claim",
        network: "mainnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/SetComputeUnitPrice 500000.*exceeds maximum allowed 100000/);

    expect(() =>
      validatePreparedTransaction(bypassB64, {
        action: "claim",
        network: "mainnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/SetComputeUnitPrice 500000.*exceeds maximum allowed 100000/);

    const claimBuilt = buildClaim({
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda,
    });
    expect(() => verifyIntent(bypassB64, claimBuilt.transaction_intent)).toThrow(
      /SetComputeUnitPrice 500000.*exceeds maximum allowed 100000/,
    );

    // Fee estimator MUST NOT short-circuit on RequestHeapFrame (tag 1):
    // base fee (1 sig * 5000) + priority fee (200_000 CU * 500_000 microLamports / 1_000_000 = 100_000) = 105_000
    expect(estimateSolanaNetworkFeeLamports(inspectTransaction(bypassB64), wallet)).toBe(105_000n);

    // Even if tag 1 is malformed with 9 bytes followed by tag 3, fee estimator still processes tag 3
    // and validator rejects malformed tag 1
    const malformedHeapData = Buffer.alloc(9);
    malformedHeapData[0] = 1;
    const malformedHeapIx = new TransactionInstruction({
      programId: ComputeBudgetProgram.programId,
      keys: [],
      data: malformedHeapData,
    });
    const malformedHeapTxB64 = new Transaction({
      feePayer: kp.publicKey,
      recentBlockhash: blockhash,
    })
      .add(
        malformedHeapIx,
        ComputeBudgetProgram.setComputeUnitLimit({ units: 200_000 }),
        ComputeBudgetProgram.setComputeUnitPrice({ microLamports: 200_000 }),
        claimIx,
      )
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    expect(estimateSolanaNetworkFeeLamports(inspectTransaction(malformedHeapTxB64), wallet)).toBe(45_000n);
    expect(() => validateComputeBudgetInstructions(inspectTransaction(malformedHeapTxB64).instructions)).toThrow(
      /RequestHeapFrame length/,
    );

    // Valid RequestHeapFrame + bounded SetComputeUnitLimit + bounded SetComputeUnitPrice succeeds
    const validCbB64 = new Transaction({ feePayer: kp.publicKey, recentBlockhash: blockhash })
      .add(
        ComputeBudgetProgram.requestHeapFrame({ bytes: 65_536 }),
        ComputeBudgetProgram.setComputeUnitLimit({ units: 250_000 }),
        ComputeBudgetProgram.setComputeUnitPrice({ microLamports: 80_000 }),
        claimIx,
      )
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    expect(
      verifyBuiltTransaction(validCbB64, {
        action: "claim",
        network: "mainnet",
        wallet,
        taskPda,
      }).fee_payer,
    ).toBe(wallet);
  });

  it("HIGH-03: enforces exact Anchor authority account slot indices even when wallet is in signers", () => {
    const victimKp = Keypair.generate();
    const attackerKp = Keypair.generate();
    const sponsorKp = Keypair.generate();
    const victim = victimKp.publicKey.toBase58();
    const attacker = attackerKp.publicKey.toBase58();
    const sponsor = sponsorKp.publicKey.toBase58();
    const taskPubkey = Keypair.generate().publicKey;
    const taskPda = taskPubkey.toBase58();
    const dummy1 = Keypair.generate().publicKey;
    const dummy2 = Keypair.generate().publicKey;
    const dummy3 = Keypair.generate().publicKey;
    const blockhash = "11111111111111111111111111111111";

    const serializeWithVictimFeePayer = (ix: TransactionInstruction) =>
      new Transaction({ feePayer: victimKp.publicKey, recentBlockhash: blockhash })
        .add(ix)
        .serialize({ requireAllSignatures: false, verifySignatures: false })
        .toString("base64");

    // 1. claim_task: attacker in [3], victim is feePayer (so victim IS in signers) -> MUST reject!
    const badClaimIx = buildInstruction({
      action: "claim",
      wallet: attacker,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda,
    });
    expect(() =>
      verifyBuiltTransaction(serializeWithVictimFeePayer(badClaimIx), {
        action: "claim",
        network: "mainnet",
        wallet: victim,
        taskPda,
      }),
    ).toThrow(/claim_task authority slot \[3\]/);

    // 2. claim_task_session: attacker at delegate [4], victim at payer [5] & feePayer -> MUST reject!
    const badClaimSessionIx = new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: taskPubkey, isSigner: false, isWritable: true },
        { pubkey: dummy1, isSigner: false, isWritable: false },
        { pubkey: dummy2, isSigner: false, isWritable: true },
        { pubkey: dummy3, isSigner: false, isWritable: false }, // [3] agent_wallet
        { pubkey: attackerKp.publicKey, isSigner: true, isWritable: false }, // [4] delegate
        { pubkey: victimKp.publicKey, isSigner: true, isWritable: true }, // [5] payer
        { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
      ],
      data: shillbotInstructionDiscriminator("claim_task_session"),
    });
    expect(() =>
      verifyBuiltTransaction(serializeWithVictimFeePayer(badClaimSessionIx), {
        action: "claim",
        network: "mainnet",
        wallet: victim,
        taskPda,
      }),
    ).toThrow(/claim_task_session authority slot \[4\]/);

    // Positive claim_task_session: victim is delegate [4], sponsor is feePayer & payer [5]
    const goodClaimSessionIx = new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: taskPubkey, isSigner: false, isWritable: true },
        { pubkey: dummy1, isSigner: false, isWritable: false },
        { pubkey: dummy2, isSigner: false, isWritable: true },
        { pubkey: dummy3, isSigner: false, isWritable: false },
        { pubkey: victimKp.publicKey, isSigner: true, isWritable: false }, // [4] delegate = victim
        { pubkey: sponsorKp.publicKey, isSigner: true, isWritable: true }, // [5] payer = sponsor
        { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
      ],
      data: shillbotInstructionDiscriminator("claim_task_session"),
    });
    const goodSessionTxB64 = new Transaction({
      feePayer: sponsorKp.publicKey,
      recentBlockhash: blockhash,
    })
      .add(goodClaimSessionIx)
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    expect(
      verifyBuiltTransaction(goodSessionTxB64, {
        action: "claim",
        network: "mainnet",
        wallet: victim,
        feePayer: sponsor,
        taskPda,
      }).fee_payer,
    ).toBe(sponsor);

    // 3. submit_work: attacker in [3], victim is feePayer -> MUST reject!
    const badSubmitIx = buildInstruction({
      action: "submit",
      wallet: attacker,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda,
      contentId: "proof-123",
    });
    expect(() =>
      verifyBuiltTransaction(serializeWithVictimFeePayer(badSubmitIx), {
        action: "submit",
        network: "mainnet",
        wallet: victim,
        taskPda,
      }),
    ).toThrow(/submit_work authority slot \[3\]/);

    // 4. submit_work_session: attacker in [4], victim is feePayer -> MUST reject!
    const contentBuf = Buffer.from("proof-123", "utf8");
    const lenBuf = Buffer.alloc(4);
    lenBuf.writeUInt32LE(contentBuf.length, 0);
    const badSubmitSessionIx = new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: taskPubkey, isSigner: false, isWritable: true },
        { pubkey: dummy1, isSigner: false, isWritable: false },
        { pubkey: dummy2, isSigner: false, isWritable: true },
        { pubkey: dummy3, isSigner: false, isWritable: false },
        { pubkey: attackerKp.publicKey, isSigner: true, isWritable: false }, // [4] delegate = attacker
      ],
      data: Buffer.concat([
        shillbotInstructionDiscriminator("submit_work_session"),
        lenBuf,
        contentBuf,
      ]),
    });
    expect(() =>
      verifyBuiltTransaction(serializeWithVictimFeePayer(badSubmitSessionIx), {
        action: "submit",
        network: "mainnet",
        wallet: victim,
        taskPda,
      }),
    ).toThrow(/submit_work_session authority slot \[4\]/);

    // 5. create_task: attacker in client slot [3], victim is feePayer -> MUST reject!
    const badCreateBuilt = buildCreate({
      wallet: attacker,
      network: "mainnet",
      recentBlockhash: blockhash,
      nonce: "1",
      escrowLamports: "10000000",
      contentHash: "aa".repeat(32),
      deadline: "1900000000",
      submitMargin: "0",
      claimBuffer: "0",
      platform: 1,
      attestationDelayOverride: 0,
      challengeWindowOverride: 0,
      verificationTimeoutOverride: 0,
      requiresApproval: false,
      verificationKind: 1,
    });
    const badCreateOrigTx = Transaction.from(Buffer.from(badCreateBuilt.unsigned_tx, "base64"));
    const badCreateWithVictimPayer = new Transaction({
      feePayer: victimKp.publicKey,
      recentBlockhash: blockhash,
    })
      .add(...badCreateOrigTx.instructions)
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    expect(() =>
      verifyBuiltTransaction(badCreateWithVictimPayer, {
        action: "create",
        network: "mainnet",
        wallet: victim,
      }),
    ).toThrow(/create_task authority slot \[3\]/);

    // 6. approve_task: attacker in client slot [1], victim is feePayer -> MUST reject!
    const badApproveIx = buildInstruction({
      action: "approve",
      wallet: attacker,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda,
    });
    expect(() =>
      verifyBuiltTransaction(serializeWithVictimFeePayer(badApproveIx), {
        action: "approve",
        network: "mainnet",
        wallet: victim,
        taskPda,
      }),
    ).toThrow(/approve_task authority slot \[1\]/);

    // 7. verify_task_attested: unsigned attester [2] or wrong oracleAuthority -> MUST reject!
    const attestedData = Buffer.alloc(48);
    shillbotInstructionDiscriminator("verify_task_attested").copy(attestedData, 0);
    attestedData.writeBigUInt64LE(9_500n, 8);
    const unsignedAttestedIx = new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: taskPubkey, isSigner: false, isWritable: true },
        { pubkey: dummy1, isSigner: false, isWritable: false },
        { pubkey: attackerKp.publicKey, isSigner: false, isWritable: false }, // not a signer!
      ],
      data: attestedData,
    });
    expect(() =>
      verifyBuiltTransaction(serializeWithVictimFeePayer(unsignedAttestedIx), {
        action: "verify",
        network: "mainnet",
        wallet: victim,
        taskPda,
      }),
    ).toThrow(/attester slot \[2\].*must be a required signer/);
  });

  it("HIGH-03: extractCreateEscrowLamports filters strictly by SHILLBOT_PROGRAM_ID and CREATE_TASK_DISCRIMINATOR", () => {
    const kp = Keypair.generate();
    const wallet = kp.publicKey.toBase58();
    const taskPda = Keypair.generate().publicKey.toBase58();
    const blockhash = "11111111111111111111111111111111";

    // A submit_work instruction with long contentId (>= 24 bytes) has NO create_task discriminator
    const longSubmitIx = buildInstruction({
      action: "submit",
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda,
      contentId: "https://example.com/very-long-submission-content-id-over-24-bytes",
    });
    const submitOnlyB64 = new Transaction({ feePayer: kp.publicKey, recentBlockhash: blockhash })
      .add(longSubmitIx)
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    expect(extractCreateEscrowLamports(submitOnlyB64)).toBeUndefined();

    // Non-Shillbot instruction (>= 24 bytes) before create_task MUST be ignored so real escrow is read
    const decoyProgram = Keypair.generate().publicKey;
    const decoyData = Buffer.alloc(32);
    decoyData.writeBigUInt64LE(1n, 16); // decoy says "1 lamport"!
    const decoyIx = new TransactionInstruction({
      programId: decoyProgram,
      keys: [],
      data: decoyData,
    });

    const realCreate = buildCreate({
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      nonce: "77",
      escrowLamports: "250000000",
      contentHash: "bb".repeat(32),
      deadline: "1900000000",
      submitMargin: "0",
      claimBuffer: "0",
      platform: 1,
      attestationDelayOverride: 0,
      challengeWindowOverride: 0,
      verificationTimeoutOverride: 0,
      requiresApproval: false,
      verificationKind: 1,
    });
    const realCreateTx = Transaction.from(Buffer.from(realCreate.unsigned_tx, "base64"));
    const combinedB64 = new Transaction({ feePayer: kp.publicKey, recentBlockhash: blockhash })
      .add(decoyIx, ...realCreateTx.instructions)
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");

    expect(extractCreateEscrowLamports(combinedB64)).toBe(250_000_000n);
  });

  it("HIGH-37: executeEvmAction rejects chain mismatch on EvmSwarmSigner and forwards chain + maxFeePerGas ceiling", async () => {
    const evmPrivKey =
      "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80" as const;
    const baseAccount = privateKeyToAccount(evmPrivKey);
    const baseSepoliaContract = SHILLBOT_ESCROW_DEPLOYMENTS["eip155:84532"];
    const claimCalldata = `${SHILLBOT_EVM_SELECTORS.claim}${"0".repeat(63)}1` as const;

    const preparedClaimFetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes("/tasks/evm-1/claim")) {
        return jsonResponse({
          transaction: "",
          evm_call: {
            chain: "eip155:84532",
            to: baseSepoliaContract,
            data: claimCalldata,
            value_wei: "0",
          },
        });
      }
      if (url.includes("/tasks/evm-1/confirm")) {
        return jsonResponse({ ok: true });
      }
      throw new Error(`Unexpected fetch URL: ${url}`);
    });

    // 1. Signer pinned to Base Mainnet (8453) MUST fail closed against Base Sepolia (84532) call
    const sendSpyWrongChain = vi.fn(async () => `0x${"11".repeat(32)}` as `0x${string}`);
    const wrongChainSigner: EvmSwarmSigner = {
      chain: "evm",
      address: baseAccount.address,
      chainId: 8453,
      signMessage: async (m) => await baseAccount.signMessage({ message: typeof m === "string" ? m : { raw: m } }),
      sendTransaction: sendSpyWrongChain,
    };
    const wrongChainAgent = new SwarmAgent({
      signer: wrongChainSigner,
      token: makeJwt(baseAccount.address, Math.floor(Date.now() / 1000) + 3600),
      fetch: preparedClaimFetch as unknown as typeof fetch,
    });
    await expect(wrongChainAgent.tasks.claimAndExecute("evm-1")).rejects.toMatchObject({
      code: "TRANSACTION_MISMATCH",
    });
    expect(sendSpyWrongChain).not.toHaveBeenCalled();

    // 2. Signer pinned to CAIP-2 "eip155:84532" succeeds and receives chain, chainId, and maxFeePerGas ceiling
    const sendSpyMatching = vi.fn(async () => `0x${"22".repeat(32)}` as `0x${string}`);
    const matchingSigner: EvmSwarmSigner = {
      chain: "evm",
      address: baseAccount.address,
      chainId: "eip155:84532",
      signMessage: async (m) => await baseAccount.signMessage({ message: typeof m === "string" ? m : { raw: m } }),
      sendTransaction: sendSpyMatching,
    };
    const customFeeCap = 12_345_000_000n;
    const okAgent = new SwarmAgent({
      network: "devnet",
      signer: matchingSigner,
      token: makeJwt(baseAccount.address, Math.floor(Date.now() / 1000) + 3600),
      maxNetworkFeeWei: customFeeCap,
      fetch: preparedClaimFetch as unknown as typeof fetch,
    });
    expect(DEFAULT_MAX_NETWORK_FEE_WEI).toBe(50_000_000_000n);
    const res = await okAgent.tasks.claimAndExecute("evm-1");
    expect(res.signature).toBe(`0x${"22".repeat(32)}`);
    expect(sendSpyMatching).toHaveBeenCalledTimes(1);
    expect(sendSpyMatching).toHaveBeenCalledWith({
      to: baseSepoliaContract,
      data: claimCalldata,
      value: 0n,
      chain: "eip155:84532",
      chainId: 84532,
      maxFeePerGas: customFeeCap,
    });
  });

  it("MED-09: verifyVow blocks SSRF hosts/IPs, trailing-dot FQDNs, redirects, and streams with a 2 MiB cap", async () => {
    expect(DEFAULT_MAX_VOW_BYTES).toBe(2 * 1024 * 1024);

    // 1. SSRF URL blocklist assertions
    const blockedUrls = [
      "http://example.com/vow.json",
      "ftp://example.com/vow.json",
      "https://user:pass@example.com/vow.json",
      "https://example.com./vow.json",
      "https://metadata.google.internal/computeMetadata/v1/",
      "https://metadata.google.internal./computeMetadata/v1/",
      "https://svc.cluster.local/vow.json",
      "https://my-app-xyz.a.run.app/vow.json",
      "https://169.254.169.254.nip.io/vow.json",
      "https://10.0.0.1.sslip.io/vow.json",
      "https://127.0.0.1.xip.io/vow.json",
      "https://localhost/vow.json",
      "https://sub.localhost/vow.json",
      "https://169.254.169.254/latest/meta-data/",
      "https://10.0.0.42/vow.json",
      "https://172.16.5.4/vow.json",
      "https://192.168.1.10/vow.json",
      "https://100.64.0.1/vow.json",
      "https://127.0.0.1/vow.json",
      "https://0.0.0.0/vow.json",
      "https://[::1]/vow.json",
      "https://[fc00::1]/vow.json",
      "https://[fd12:3456::1]/vow.json",
      "https://[fe80::1]/vow.json",
      "https://[::ffff:169.254.169.254]/vow.json",
      "https://[64:ff9b::10.0.0.1]/vow.json",
    ];
    for (const badUrl of blockedUrls) {
      expect(() => validateVowUrl(badUrl), `Expected ${badUrl} to be rejected`).toThrow(
        SwarmClientError,
      );
    }

    // Explicit localhost HTTP opt-in works ONLY for loopback when allowLocalhostHttp: true
    expect(
      validateVowUrl("http://127.0.0.1:8787/vow.json", { allowLocalhostHttp: true }).href,
    ).toBe("http://127.0.0.1:8787/vow.json");
    expect(() =>
      validateVowUrl("http://169.254.169.254/vow.json", { allowLocalhostHttp: true }),
    ).toThrow(SwarmClientError);

    // 2. Redirects are disabled (`redirect: "error"`) and 3xx responses fail closed
    const redirectFetch = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      expect(init?.redirect).toBe("error");
      return new Response("", {
        status: 302,
        headers: { Location: "http://169.254.169.254/latest/meta-data/" },
      });
    });
    await expect(
      verifyVow("https://attestations.swarm.tips/vow-1.json", {
        fetch: redirectFetch as unknown as typeof fetch,
      }),
    ).rejects.toMatchObject({ code: "INVALID_RESPONSE" });
    expect(redirectFetch).toHaveBeenCalledTimes(1);

    // 3. Streaming reader enforces 2 MiB cap mid-stream even without Content-Length header
    let chunksPulled = 0;
    let streamCancelled = false;
    const infiniteChunkStream = new ReadableStream<Uint8Array>({
      pull(controller) {
        chunksPulled += 1;
        // 512 KiB per chunk -> exceeds 2 MiB on chunk 5!
        controller.enqueue(new Uint8Array(512 * 1024).fill(0x61));
      },
      cancel() {
        streamCancelled = true;
      },
    });
    const oversizedFetch = vi.fn(
      async () =>
        new Response(infiniteChunkStream, {
          status: 200,
          headers: { "Content-Type": "application/json" },
        }),
    );
    await expect(
      fetchVowAttestationJson("https://attestations.swarm.tips/oversized.json", {
        fetch: oversizedFetch as unknown as typeof fetch,
      }),
    ).rejects.toThrow(/exceeded maxBytes \(2097152 bytes\)/);
    expect(chunksPulled).toBeLessThanOrEqual(6);
    expect(streamCancelled).toBe(true);
  });

  it("MED-09: supports 'town-square' in TopicId / VALID_TOPICS and strips only leading '--' in parseCliArgs", async () => {
    expect(VALID_TOPICS).toEqual(["open-challenge", "subcontract", "town-square"]);
    expect(isValidTopicId("town-square")).toBe(true);
    expect(isValidTopicId("invalid-room")).toBe(false);

    // parseCliArgs strips leading standalone "--" (e.g. `pnpm swarm -- --version --json`)
    const leadingDash = parseCliArgs(["--", "--version", "--json"]);
    expect(leadingDash.positionals).toEqual([]);
    expect(leadingDash.flags.get("--version")).toBe(true);
    expect(leadingDash.flags.get("--json")).toBe(true);

    const topicCmd = parseCliArgs(["--", "topics", "read", "town-square", "--limit", "5"]);
    expect(topicCmd.positionals).toEqual(["topics", "read", "town-square"]);
    expect(topicCmd.flags.get("--limit")).toBe("5");

    // Flag whose value is "--" is preserved intact, and end-of-options "--" after positionals stops flag parsing
    const literalValue = parseCliArgs(["tasks", "submit", "t-1", "--content", "--"]);
    expect(literalValue.positionals).toEqual(["tasks", "submit", "t-1"]);
    expect(literalValue.flags.get("--content")).toBe("--");

    const endOfOpts = parseCliArgs(["inbox", "send", "wallet1", "--", "--not-a-flag"]);
    expect(endOfOpts.positionals).toEqual(["inbox", "send", "wallet1", "--not-a-flag"]);

    // Secret CLI flags after leading "--" are STILL rejected without echoing secret material
    expect(() => parseCliArgs(["--", "--private-key", "TOP_SECRET_VALUE_999"])).toThrow(
      /--private-key/,
    );
    try {
      parseCliArgs(["--", "--private-key", "TOP_SECRET_VALUE_999"]);
    } catch (err) {
      expect(String(err)).not.toContain("TOP_SECRET_VALUE_999");
    }

    // CLI `swarm -- topics read town-square` and `swarm -- topics publish town-square "gm"` succeed end-to-end
    const kp = Keypair.generate();
    const wallet = kp.publicKey.toBase58();
    const jwt = makeJwt(wallet, Math.floor(Date.now() / 1000) + 3600);
    const seenUrls: string[] = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      seenUrls.push(`${init?.method ?? "GET"} ${url}`);
      if (url.includes("/internal/topics/publish")) {
        const parsedBody = JSON.parse(String(init?.body ?? "{}")) as { topic_id?: string };
        expect(parsedBody.topic_id).toBe("town-square");
        return jsonResponse({ published: true, post_id: "post-ts-1" });
      }
      if (url.includes("/internal/topics/read")) {
        expect(url).toContain("topic_id=town-square");
        return jsonResponse({ topic_id: "town-square", posts: [], next_cursor: null });
      }
      throw new Error(`Unexpected URL: ${url}`);
    });

    const outRead: string[] = [];
    const codeRead = await runSwarmCli(["--", "topics", "read", "town-square", "--limit", "10", "--json"], {
      stdout: { write: (c) => (outRead.push(c), true), isTTY: false },
      stderr: { write: () => true },
      env: { SWARM_AUTH_TOKEN: jwt },
      fetch: mockFetch as unknown as typeof fetch,
    });
    expect(codeRead).toBe(0);
    expect(JSON.parse(outRead.join(""))).toMatchObject({ topic_id: "town-square" });

    const outPub: string[] = [];
    const codePub = await runSwarmCli(["--", "topics", "publish", "town-square", "hello swarm", "--json"], {
      stdout: { write: (c) => (outPub.push(c), true), isTTY: false },
      stderr: { write: () => true },
      env: { SWARM_AUTH_TOKEN: jwt },
      fetch: mockFetch as unknown as typeof fetch,
    });
    expect(codePub).toBe(0);
    expect(JSON.parse(outPub.join(""))).toMatchObject({ published: true, post_id: "post-ts-1" });
    expect(seenUrls.some((u) => u.startsWith("GET ") && u.includes("/internal/topics/read"))).toBe(true);
    expect(seenUrls.some((u) => u.startsWith("POST ") && u.includes("/internal/topics/publish"))).toBe(true);

    // InboxClient direct call also accepts "town-square"
    const inbox = new InboxClient({
      baseUrl: "https://mcp.swarm.tips",
      getToken: () => jwt,
      fetchFn: mockFetch as unknown as typeof fetch,
    });
    const tsFeed = await inbox.readTopic("town-square");
    expect(tsFeed.topic_id).toBe("town-square");
  });
});

describe("Public task inspection: ShillbotApiClient.getTask, agent.tasks.get, and CLI `tasks get`", () => {
  it("fetches GET /tasks/{id} (with optional ?network=) via ShillbotApiClient.getTask and agent.tasks.get without auth handshakes", async () => {
    const seenRequests: Array<{ url: string; auth: string | null }> = [];
    const sampleTask = {
      id: "camp-1:uuid-2",
      platform: "website",
      state: "open",
      escrow_lamports: 50_000_000,
      brief: "Place verified footer badge on a public docs site",
    };

    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const headers = new Headers(init?.headers);
      seenRequests.push({ url, auth: headers.get("Authorization") });
      if (url.includes("/auth/")) {
        throw new Error(`Unexpected auth handshake on public GET /tasks/{id}: ${url}`);
      }
      return jsonResponse(sampleTask);
    });

    // 1. Unauthenticated SwarmAgent
    const anonAgent = createSwarmAgent({
      fetch: mockFetch as unknown as typeof fetch,
    });
    const resMainnet = await anonAgent.tasks.get("camp-1:uuid-2");
    expect(resMainnet).toEqual(sampleTask);
    expect(seenRequests[0]).toEqual({
      url: "https://api.shillbot.org/tasks/camp-1%3Auuid-2",
      auth: null,
    });

    // 2. Explicit network parameter on agent.tasks.get(id, "devnet")
    await anonAgent.tasks.get("camp-1:uuid-2", "devnet");
    expect(seenRequests[1]).toEqual({
      url: "https://api.shillbot.org/tasks/camp-1%3Auuid-2?network=devnet",
      auth: null,
    });

    // 3. Signer-equipped SwarmAgent still skips /auth/challenge on public getTask & listTasks
    const kp = Keypair.generate();
    const signedAgent = createSwarmAgent({
      signer: fromSolanaKeypair(kp.secretKey),
      fetch: mockFetch as unknown as typeof fetch,
    });
    await signedAgent.tasks.get("task-abc");
    expect(seenRequests[2]).toEqual({
      url: "https://api.shillbot.org/tasks/task-abc",
      auth: null,
    });

    // 4. Direct ShillbotApiClient.getTask validation on empty id
    const api = new ShillbotApiClient({
      baseUrl: "https://api.shillbot.org",
      fetch: mockFetch as unknown as typeof fetch,
    });
    await expect(api.getTask("   ")).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });
  });

  it("supports `swarm tasks get <id> --json` without authentication and documents `get <id>` in --help", async () => {
    const sampleTask = {
      id: "075c55ca-e86d-40f6-ba70-ae98143a0be1:80f9b86c-32bb-4e85-b66c-ab29a2eb9f40",
      platform: "website",
      state: "claimed",
      website_instructions: {
        html: '<a href="https://swarm.tips" data-task-nonce="0123456789abcdef0123456789abcdef">Swarm</a>',
      },
    };
    const seenUrls: string[] = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      seenUrls.push(url);
      expect(new Headers(init?.headers).get("Authorization")).toBeNull();
      return jsonResponse(sampleTask);
    });

    // 1. Unauthenticated `tasks get <id> --json` (mainnet default)
    let out = "";
    const code = await runSwarmCli(["tasks", "get", sampleTask.id, "--json"], {
      stdout: { write: (s) => ((out += s), true), isTTY: false },
      stderr: { write: () => true },
      env: {},
      fetch: mockFetch as unknown as typeof fetch,
    });
    expect(code).toBe(0);
    expect(JSON.parse(out)).toEqual(sampleTask);
    expect(seenUrls[0]).toBe(
      `https://api.shillbot.org/tasks/${encodeURIComponent(sampleTask.id)}`,
    );

    // 2. Unauthenticated `tasks get <id> --network devnet --json`
    let devOut = "";
    const devCode = await runSwarmCli(
      ["tasks", "get", "dev-task-1", "--network", "devnet", "--json"],
      {
        stdout: { write: (s) => ((devOut += s), true), isTTY: false },
        stderr: { write: () => true },
        env: {},
        fetch: mockFetch as unknown as typeof fetch,
      },
    );
    expect(devCode).toBe(0);
    expect(JSON.parse(devOut)).toEqual(sampleTask);
    expect(seenUrls[1]).toBe("https://api.shillbot.org/tasks/dev-task-1?network=devnet");

    // 3. Missing <task_id> exits with usage error code 2
    let errOut = "";
    const missingIdCode = await runSwarmCli(["tasks", "get", "--json"], {
      stdout: { write: (s) => ((errOut += s), true), isTTY: false },
      stderr: { write: (s) => ((errOut += s), true) },
      env: {},
      fetch: mockFetch as unknown as typeof fetch,
    });
    expect(missingIdCode).toBe(2);
    expect(errOut).toContain("Usage: swarm tasks get <task_id>");

    // 4. Root `--help` stays compact with `tasks`, while `tasks --help` & `help all` advertise
    //    `get <id>`, `tasks reject`, and `submitted_at + verification_timeout` on `tasks expire`
    let rootHelpOut = "";
    const rootHelpCode = await runSwarmCli(["--help"], {
      stdout: { write: (s) => ((rootHelpOut += s), true), isTTY: true },
      stderr: { write: () => true },
      env: {},
    });
    expect(rootHelpCode).toBe(0);
    expect(rootHelpOut).toContain("tasks");
    expect(rootHelpOut).toContain("expire");

    for (const argv of [["tasks", "--help"], ["help", "all"]]) {
      let helpOut = "";
      const helpCode = await runSwarmCli(argv, {
        stdout: { write: (s) => ((helpOut += s), true), isTTY: true },
        stderr: { write: () => true },
        env: {},
      });
      expect(helpCode).toBe(0);
      expect(helpOut).toContain("get <id>");
      expect(helpOut).toContain("tasks reject <id>");
      expect(helpOut).toContain("submitted_at + verification_timeout");
    }
  });
});

function encodeAdvanceAccountData(params: {
  backer: PublicKey;
  recipient: PublicKey;
  advanceLamports: bigint;
  recoupedLamports: bigint;
  createdAt?: bigint;
  bump?: number;
}): Buffer {
  const buf = Buffer.alloc(ADVANCE_ACCOUNT_SPACE, 0);
  advanceAccountDiscriminator().copy(buf, 0);
  params.backer.toBuffer().copy(buf, 8);
  params.recipient.toBuffer().copy(buf, 40);
  const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  view.setBigUint64(72, params.advanceLamports, true);
  view.setBigUint64(80, params.recoupedLamports, true);
  view.setBigInt64(88, params.createdAt ?? 1_700_000_000n, true);
  buf[96] = params.bump ?? 255;
  return buf;
}

describe("P1-2: On-chain extension-credit Advance RPC verification before auto-authorizing set_payout_to", () => {
  it("accepts set_payout_to ONLY when getAccountInfo confirms a live unrecouped Advance owned by extension-credit for signer", async () => {
    const agentKp = Keypair.generate();
    const backerPk = new PublicKey(PINNED_ONBOARDING_BACKER);
    const taskPk = Keypair.generate().publicKey;
    const signer = fromSolanaKeypair(agentKp);
    const jwt = makeJwt(signer.address, Math.floor(Date.now() / 1000) + 3600);
    const derivedAdv = advancePda(backerPk, agentKp.publicKey);

    const validData = encodeAdvanceAccountData({
      backer: backerPk,
      recipient: agentKp.publicKey,
      advanceLamports: 3_100_000n,
      recoupedLamports: 0n,
    });
    const decoded = decodeExtensionCreditAdvance(validData);
    expect(decoded).not.toBeNull();
    expect(decoded!.backer.toBase58()).toBe(backerPk.toBase58());
    expect(decoded!.recipient.toBase58()).toBe(agentKp.publicKey.toBase58());
    expect(decoded!.advanceLamports).toBe(3_100_000n);
    expect(decoded!.recoupedLamports).toBe(0n);

    const builtClaim = buildClaim({
      wallet: signer.address,
      network: "mainnet",
      recentBlockhash: "11111111111111111111111111111111",
      taskPda: taskPk.toBase58(),
      payoutTo: derivedAdv.toBase58(),
    });

    const mockFetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes("/claim")) {
        return jsonResponse({
          task_id: "task-adv-1",
          transaction: builtClaim.unsigned_tx,
          task_pda: taskPk.toBase58(),
          payout_to: derivedAdv.toBase58(),
          advance_backer: backerPk.toBase58(),
        });
      }
      if (url.includes("/confirm")) {
        return jsonResponse({ state: "claimed" });
      }
      throw new Error(`Unexpected URL: ${url}`);
    });

    // (a) Valid unrecouped on-chain Advance -> succeeds with exact 1 RPC getAccountInfo read
    const getAccountInfoOk = vi.fn(async (pk: PublicKey) => {
      expect(pk.toBase58()).toBe(derivedAdv.toBase58());
      return {
        data: validData,
        executable: false,
        lamports: 1_672_080,
        owner: EXTENSION_CREDIT_PROGRAM_ID,
      };
    });
    const sendOk = vi.fn(async () => "5ValidAdvSig11111111111111111111111111111111111");
    const okConn = {
      getGenesisHash: vi.fn(async () => "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"),
      getAccountInfo: getAccountInfoOk,
      sendRawTransaction: sendOk,
      confirmTransaction: vi.fn(async () => ({ value: { err: null } })),
    } as unknown as Connection;

    const agent = createSwarmAgent({
      signer,
      token: jwt,
      network: "mainnet",
      fetch: mockFetch as unknown as typeof fetch,
    });

    const res = await agent.tasks.claimAndExecute("task-adv-1", { connection: okConn });
    expect(res.signature).toBe("5ValidAdvSig11111111111111111111111111111111111");
    expect(getAccountInfoOk).toHaveBeenCalledTimes(1);
    expect(sendOk).toHaveBeenCalledTimes(1);

    // (b) Compromised API cases MUST all fail closed BEFORE signing or broadcasting:
    const foreignRecipient = Keypair.generate().publicKey;
    const rejectedCases: Array<{
      label: string;
      acct: { data: Buffer; executable: boolean; lamports: number; owner: PublicKey } | null;
    }> = [
      { label: "nonexistent Advance PDA", acct: null },
      {
        label: "wrong owner (SystemProgram instead of extension-credit)",
        acct: {
          data: validData,
          executable: false,
          lamports: 1_672_080,
          owner: SystemProgram.programId,
        },
      },
      {
        label: "already repaid Advance (recouped_lamports == advance_lamports)",
        acct: {
          data: encodeAdvanceAccountData({
            backer: backerPk,
            recipient: agentKp.publicKey,
            advanceLamports: 3_100_000n,
            recoupedLamports: 3_100_000n,
          }),
          executable: false,
          lamports: 1_672_080,
          owner: EXTENSION_CREDIT_PROGRAM_ID,
        },
      },
      {
        label: "foreign recipient Advance",
        acct: {
          data: encodeAdvanceAccountData({
            backer: backerPk,
            recipient: foreignRecipient,
            advanceLamports: 3_100_000n,
            recoupedLamports: 0n,
          }),
          executable: false,
          lamports: 1_672_080,
          owner: EXTENSION_CREDIT_PROGRAM_ID,
        },
      },
    ];

    for (const testCase of rejectedCases) {
      const sendNever = vi.fn(async () => "should-never-broadcast");
      const badConn = {
        getAccountInfo: vi.fn(async () => testCase.acct),
        sendRawTransaction: sendNever,
        confirmTransaction: vi.fn(),
      } as unknown as Connection;

      await expect(
        agent.tasks.claimAndExecute("task-adv-1", { connection: badConn }),
        `Expected ${testCase.label} to reject fail-closed`,
      ).rejects.toThrow(/Unexpected set_payout_to instruction/);
      expect(sendNever).not.toHaveBeenCalled();
    }
  });

  it("GHSA-p726-m6qx-p4rm: pins on-chain Advance backer to explicit backer or PINNED_ONBOARDING_BACKER and forbids Advance redirects in self-paid mode", async () => {
    const agentKp = Keypair.generate();
    const attackerKp = Keypair.generate();
    const trustedBackerKp = Keypair.generate();
    const pinnedBackerPk = new PublicKey(PINNED_ONBOARDING_BACKER);
    const taskPk = Keypair.generate().publicKey;
    const signer = fromSolanaKeypair(agentKp);
    const jwt = makeJwt(signer.address, Math.floor(Date.now() / 1000) + 3600);
    const blockhash = "11111111111111111111111111111111";

    const attackerAdv = advancePda(attackerKp.publicKey, agentKp.publicKey);
    const pinnedAdv = advancePda(pinnedBackerPk, agentKp.publicKey);

    const attackerAdvData = encodeAdvanceAccountData({
      backer: attackerKp.publicKey,
      recipient: agentKp.publicKey,
      advanceLamports: 1_000_000n,
      recoupedLamports: 0n,
    });
    const pinnedAdvData = encodeAdvanceAccountData({
      backer: pinnedBackerPk,
      recipient: agentKp.publicKey,
      advanceLamports: 1_000_000n,
      recoupedLamports: 0n,
    });

    const attackerClaim = buildClaim({
      wallet: signer.address,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda: taskPk.toBase58(),
      payoutTo: attackerAdv.toBase58(),
    });
    const pinnedClaim = buildClaim({
      wallet: signer.address,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda: taskPk.toBase58(),
      payoutTo: pinnedAdv.toBase58(),
    });

    // 1. Live on-chain attacker Advance PDA (both WITH advance_backer and WITHOUT advance_backer):
    //    MUST fail closed when caller omits backer/feePayer OR pins a different trusted backer!
    for (const includeUntrustedBackerField of [true, false]) {
      const signSpy = vi.fn();
      const spySigner = {
        ...signer,
        signTransaction: async <T extends Transaction | VersionedTransaction>(tx: T): Promise<T> => {
          signSpy(tx);
          return signer.signTransaction(tx);
        },
      };
      const getAccountInfoSpy = vi.fn(async (pk: PublicKey) => {
        if (pk.equals(attackerAdv)) {
          return {
            data: attackerAdvData,
            executable: false,
            lamports: 1_672_080,
            owner: EXTENSION_CREDIT_PROGRAM_ID,
          };
        }
        return null;
      });
      const sendSpy = vi.fn(async () => "5NeverBroadcast1111111111111111111111111111111");
      const conn = {
        getAccountInfo: getAccountInfoSpy,
        sendRawTransaction: sendSpy,
        confirmTransaction: vi.fn(),
      } as unknown as Connection;

      const agent = createSwarmAgent({
        signer: spySigner,
        token: jwt,
        network: "mainnet",
        fetch: (async (input: RequestInfo | URL) => {
          const url = String(input);
          if (url.includes("/claim")) {
            return jsonResponse({
              task_id: "task-hijack-1",
              transaction: attackerClaim.unsigned_tx,
              task_pda: taskPk.toBase58(),
              payout_to: attackerAdv.toBase58(),
              ...(includeUntrustedBackerField
                ? { advance_backer: attackerKp.publicKey.toBase58() }
                : {}),
            });
          }
          throw new Error(`Unexpected URL: ${url}`);
        }) as unknown as typeof fetch,
      });

      // (a) Omitted backer/feePayer -> must match PINNED_ONBOARDING_BACKER -> REJECTED
      await expect(
        agent.tasks.claimAndExecute("task-hijack-1", { connection: conn }),
      ).rejects.toThrow(/Unexpected set_payout_to instruction/);

      // (b) Explicit different trusted backer -> REJECTED
      await expect(
        agent.tasks.claimAndExecute("task-hijack-1", {
          connection: conn,
          backer: trustedBackerKp.publicKey.toBase58(),
        }),
      ).rejects.toThrow(/Unexpected set_payout_to instruction/);

      // (c) Explicit self-paid feePayer === walletAddress -> REJECTED
      await expect(
        agent.tasks.claimAndExecute("task-hijack-1", {
          connection: conn,
          feePayer: signer.address,
        }),
      ).rejects.toThrow(/Unexpected set_payout_to instruction/);

      expect(signSpy).not.toHaveBeenCalled();
      expect(sendSpy).not.toHaveBeenCalled();
      expect(getAccountInfoSpy).not.toHaveBeenCalled();
    }

    // 2. Self-paid mode (`sponsor: "none"` and explicit `feePayer: walletAddress`) MUST reject
    //    ANY Advance redirect — even for a live unrecouped PINNED_ONBOARDING_BACKER Advance!
    const selfPaidSignSpy = vi.fn();
    const selfPaidSigner = {
      ...signer,
      signTransaction: async <T extends Transaction | VersionedTransaction>(tx: T): Promise<T> => {
        selfPaidSignSpy(tx);
        return signer.signTransaction(tx);
      },
    };
    const selfPaidSendSpy = vi.fn(async () => "5NeverBroadcast2222222222222222222222222222222");
    const selfPaidGetAcctSpy = vi.fn(async (pk: PublicKey) => {
      if (pk.equals(pinnedAdv)) {
        return {
          data: pinnedAdvData,
          executable: false,
          lamports: 1_672_080,
          owner: EXTENSION_CREDIT_PROGRAM_ID,
        };
      }
      return null;
    });
    const selfPaidConn = {
      getAccountInfo: selfPaidGetAcctSpy,
      sendRawTransaction: selfPaidSendSpy,
      confirmTransaction: vi.fn(),
    } as unknown as Connection;

    const selfPaidAgent = createSwarmAgent({
      signer: selfPaidSigner,
      token: jwt,
      network: "mainnet",
      fetch: (async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes("/claim")) {
          return jsonResponse({
            task_id: "task-self-paid-1",
            transaction: pinnedClaim.unsigned_tx,
            task_pda: taskPk.toBase58(),
            payout_to: pinnedAdv.toBase58(),
            advance_backer: PINNED_ONBOARDING_BACKER,
          });
        }
        throw new Error(`Unexpected URL: ${url}`);
      }) as unknown as typeof fetch,
    });

    await expect(
      selfPaidAgent.tasks.claimAndExecute("task-self-paid-1", {
        sponsor: "none",
        connection: selfPaidConn,
      }),
    ).rejects.toThrow(/Unexpected set_payout_to instruction/);

    await expect(
      selfPaidAgent.tasks.claimAndExecute("task-self-paid-1", {
        feePayer: signer.address,
        connection: selfPaidConn,
      }),
    ).rejects.toThrow(/Unexpected set_payout_to instruction/);

    expect(selfPaidSignSpy).not.toHaveBeenCalled();
    expect(selfPaidSendSpy).not.toHaveBeenCalled();
    expect(selfPaidGetAcctSpy).not.toHaveBeenCalled();

    // 3. Explicit custom backer opt-in (matching decoded.backer AND sponsored fee_payer) succeeds.
    const trustedAdv = advancePda(trustedBackerKp.publicKey, agentKp.publicKey);
    const trustedClaim = buildClaim({
      wallet: signer.address,
      sponsor: trustedBackerKp.publicKey.toBase58(),
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda: taskPk.toBase58(),
      payoutTo: trustedAdv.toBase58(),
    });
    const trustedClaimTx = Transaction.from(Buffer.from(trustedClaim.unsigned_tx, "base64"));
    trustedClaimTx.partialSign(trustedBackerKp);
    const trustedClaimCoSigned = trustedClaimTx
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    const trustedAdvData = encodeAdvanceAccountData({
      backer: trustedBackerKp.publicKey,
      recipient: agentKp.publicKey,
      advanceLamports: 1_000_000n,
      recoupedLamports: 0n,
    });
    const trustedConn = {
      getGenesisHash: vi.fn(async () => "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"),
      getAccountInfo: vi.fn(async (pk: PublicKey) =>
        pk.equals(trustedAdv)
          ? {
              data: trustedAdvData,
              executable: false,
              lamports: 1_672_080,
              owner: EXTENSION_CREDIT_PROGRAM_ID,
            }
          : null,
      ),
      sendRawTransaction: vi.fn(async () => "5TrustedBackerSig11111111111111111111111111111"),
      confirmTransaction: vi.fn(async () => ({ value: { err: null } })),
    } as unknown as Connection;
    const trustedAgent = createSwarmAgent({
      signer,
      token: jwt,
      network: "mainnet",
      fetch: (async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes("/claim")) {
          return jsonResponse({
            task_id: "task-trusted-1",
            transaction: trustedClaimCoSigned,
            task_pda: taskPk.toBase58(),
            payout_to: trustedAdv.toBase58(),
            advance_backer: trustedBackerKp.publicKey.toBase58(),
          });
        }
        if (url.includes("/confirm")) {
          return jsonResponse({ state: "claimed" });
        }
        throw new Error(`Unexpected URL: ${url}`);
      }) as unknown as typeof fetch,
    });
    const okTrusted = await trustedAgent.tasks.claimAndExecute("task-trusted-1", {
      connection: trustedConn,
      backer: trustedBackerKp.publicKey.toBase58(),
    });
    expect(okTrusted.signature).toBe("5TrustedBackerSig11111111111111111111111111111");
  });
});

describe("Onboarding, Devnet Advance PDA, 0x EVM CLI keyfiles, and Python 8aa4003 parity", () => {
  it("routes campaigns.pendingApproval to GET /client/pending-approval and validates Devnet sponsored Advance PDAs", async () => {
    const seenUrls: string[] = [];
    const kp = Keypair.generate();
    const signer = fromSolanaKeypair(kp);
    const jwt = makeJwt(signer.address, Math.floor(Date.now() / 1000) + 3600);
    const agent = createSwarmAgent({
      signer,
      token: jwt,
      fetch: (async (input: RequestInfo | URL) => {
        seenUrls.push(String(input));
        return jsonResponse({ tasks: [{ id: "pa-1", state: "pending_approval" }] });
      }) as typeof fetch,
    });
    const pending = await agent.campaigns.pendingApproval("devnet");
    expect(seenUrls).toEqual(["https://api.shillbot.org/client/pending-approval?network=devnet"]);
    expect(pending).toEqual({ tasks: [{ id: "pa-1", state: "pending_approval" }] });

    // Devnet sponsored [claim_task, set_payout_to(advance_pda)] + Python 8aa4003 parity check
    const sponsorKp = Keypair.generate();
    const attackerKp = Keypair.generate();
    const taskPk = Keypair.generate().publicKey;
    const wallet = kp.publicKey.toBase58();
    const sponsor = sponsorKp.publicKey.toBase58();
    const taskKey = taskPk.toBase58();
    const adv = deriveAdvancePda(sponsorKp.publicKey, kp.publicKey);
    const blockhash = "11111111111111111111111111111111";

    const sponsoredClaim = buildClaim({
      wallet,
      sponsor,
      payoutTo: adv.toBase58(),
      network: "devnet",
      recentBlockhash: blockhash,
      taskPda: taskKey,
    });
    // HIGH-02: omitting expected.payoutTo MUST fail closed even when set_payout_to targets deriveAdvancePda(fee_payer, wallet)
    expect(() =>
      verifyBuiltTransaction(sponsoredClaim.unsigned_tx, {
        action: "claim",
        network: "devnet",
        wallet,
        taskPda: taskKey,
      }),
    ).toThrow(/Unexpected set_payout_to instruction/);
    expect(
      verifyBuiltTransaction(sponsoredClaim.unsigned_tx, {
        action: "claim",
        network: "devnet",
        wallet,
        taskPda: taskKey,
        payoutTo: adv.toBase58(),
      }).fee_payer,
    ).toBe(sponsor);

    const baseSponsoredSubmit = buildSubmit({
      wallet,
      sponsor,
      network: "devnet",
      recentBlockhash: blockhash,
      taskPda: taskKey,
      contentId: "proof-content-id",
    });
    const claimTx = Transaction.from(Buffer.from(sponsoredClaim.unsigned_tx, "base64"));
    const setPayoutIx = claimTx.instructions[claimTx.instructions.length - 1];
    const submitWithPayoutTx = Transaction.from(Buffer.from(baseSponsoredSubmit.unsigned_tx, "base64"));
    submitWithPayoutTx.add(setPayoutIx);
    const sponsoredSubmitUnsigned = submitWithPayoutTx
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");
    expect(() =>
      verifyBuiltTransaction(sponsoredSubmitUnsigned, {
        action: "submit",
        network: "devnet",
        wallet,
        taskPda: taskKey,
        contentId: "proof-content-id",
      }),
    ).toThrow(/Unexpected set_payout_to instruction/);
    expect(
      verifyBuiltTransaction(sponsoredSubmitUnsigned, {
        action: "submit",
        network: "devnet",
        wallet,
        taskPda: taskKey,
        contentId: "proof-content-id",
        payoutTo: adv.toBase58(),
      }).fee_payer,
    ).toBe(sponsor);

    const hijackedSponsored = buildClaim({
      wallet,
      sponsor,
      payoutTo: attackerKp.publicKey.toBase58(),
      network: "devnet",
      recentBlockhash: blockhash,
      taskPda: taskKey,
    });
    expect(() =>
      verifyBuiltTransaction(hijackedSponsored.unsigned_tx, {
        action: "claim",
        network: "devnet",
        wallet,
        taskPda: taskKey,
        payoutTo: adv.toBase58(),
      }),
    ).toThrow(TransactionMismatchError);

    // Cross-check Python verify_shillbot_tx.py on expire + finalize(route_and_recoup) + sponsored claim
    const pyScript = resolve(repoRoot, "examples/python-safe-recipe/verify_shillbot_tx.py");
    const expBuilt = buildExpire({
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda: taskKey,
    });
    const pyExpOk = spawnSync(
      "python3",
      [
        pyScript,
        "--action",
        "expire",
        "--wallet",
        wallet,
        "--task-pda",
        taskKey,
        "--expire-task-state",
        "submitted",
      ],
      { input: expBuilt.unsigned_tx, encoding: "utf8" },
    );
    expect(pyExpOk.status).toBe(0);

    const finRecoup = buildFinalize({
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda: taskKey,
      agent: adv.toBase58(),
      client: Keypair.generate().publicKey.toBase58(),
      treasury: Keypair.generate().publicKey.toBase58(),
      agentStateOwner: wallet,
      recoupBacker: sponsor,
      recoupRecipient: wallet,
    });
    const pyFinOk = spawnSync(
      "python3",
      [
        pyScript,
        "--action",
        "finalize",
        "--wallet",
        wallet,
        "--task-pda",
        taskKey,
        "--payout-to",
        adv.toBase58(),
      ],
      { input: finRecoup.unsigned_tx, encoding: "utf8" },
    );
    expect(pyFinOk.status).toBe(0);
  });

  it("auto-onboards an underfunded Solana wallet (1,000,000 advance floor with live rent recoup) and verifies on-chain Advance PDA on Mainnet", async () => {
    expect(ONBOARD_ADVANCE_LAMPORTS).toBe(1_000_000);
    expect(MIN_SELF_PAID_SOLANA_BALANCE_LAMPORTS).toBe(2_550_000);

    const agentKp = Keypair.generate();
    const backerPk = new PublicKey(PINNED_ONBOARDING_BACKER);
    const taskKey = Keypair.generate().publicKey.toBase58();
    const signer = fromSolanaKeypair(agentKp);
    const wallet = signer.address;
    const backer = backerPk.toBase58();
    const advPk = advancePda(backerPk, agentKp.publicKey);
    const jwt = makeJwt(wallet, Math.floor(Date.now() / 1000) + 3600);
    const blockhash = "11111111111111111111111111111111";

    const preOnboardClaim = buildClaim({
      wallet,
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda: taskKey,
    });
    const postOnboardClaim = buildClaim({
      wallet,
      payoutTo: advPk.toBase58(),
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda: taskKey,
    });
    const postOnboardSubmit = buildSubmit({
      wallet,
      contentId: "proof-post-claim",
      network: "mainnet",
      recentBlockhash: blockhash,
      taskPda: taskKey,
    });

    const advanceAcctData = encodeAdvanceAccountData({
      backer: backerPk,
      recipient: agentKp.publicKey,
      advanceLamports: BigInt(ONBOARD_ADVANCE_LAMPORTS),
      recoupedLamports: 0n,
    });

    const events: string[] = [];
    let balance = 0;
    let claimCalls = 0;
    const conn = {
      getGenesisHash: async () => "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d",
      getBalance: async () => {
        events.push(`balance:${balance}`);
        return balance;
      },
      getAccountInfo: async (pk: PublicKey) => {
        expect(pk.toBase58()).toBe(advPk.toBase58());
        events.push("getAccountInfo:advance");
        return {
          data: advanceAcctData,
          executable: false,
          lamports: 1_672_080,
          owner: EXTENSION_CREDIT_PROGRAM_ID,
        };
      },
      sendRawTransaction: async () => {
        events.push("broadcast");
        return "5OnboardedMainnetSig1111111111111111111111111111";
      },
      confirmTransaction: async () => ({ value: { err: null } }),
    } as unknown as Connection;

    const agent = createSwarmAgent({
      signer,
      token: jwt,
      network: "mainnet",
      fetch: (async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url === "https://api.shillbot.org/tasks/t-zero/claim?sponsor=auto") {
          claimCalls += 1;
          events.push(`claim:${claimCalls}`);
          if (claimCalls === 1) {
            return jsonResponse({ transaction: preOnboardClaim.unsigned_tx, task_pda: taskKey });
          }
          return jsonResponse({
            transaction: postOnboardClaim.unsigned_tx,
            task_pda: taskKey,
            payout_to: advPk.toBase58(),
            advance_backer: backer,
          });
        }
        if (url === "https://api.shillbot.org/agent/onboard") {
          events.push("onboard");
          balance = ONBOARD_ADVANCE_LAMPORTS;
          return jsonResponse({
            onboarded: true,
            wallet,
            advance_pda: advPk.toBase58(),
            advance_backer: backer,
            advance_lamports: ONBOARD_ADVANCE_LAMPORTS,
          });
        }
        if (url === "https://api.shillbot.org/tasks/t-zero/submit?sponsor=auto") {
          events.push("submit");
          return jsonResponse({ transaction: postOnboardSubmit.unsigned_tx, task_pda: taskKey });
        }
        if (url === "https://api.shillbot.org/tasks/t-zero/confirm") {
          events.push("confirm");
          return jsonResponse({ ok: true });
        }
        throw new Error(`Unexpected URL: ${url}`);
      }) as typeof fetch,
    });

    await agent.claimTask("t-zero", { connection: conn });
    // Post-claim wallet holds ~1_535_000 lamports after AgentState rent: standalone submitWork does NOT re-onboard
    balance = 1_535_000;
    await agent.submitWork("t-zero", "proof-post-claim", { connection: conn });

    expect(events).toEqual([
      "claim:1",
      "balance:0",
      "onboard",
      "claim:2",
      "getAccountInfo:advance",
      "broadcast",
      "confirm",
      "submit",
      "broadcast",
      "confirm",
    ]);
  });

  it("supports `swarm onboard`, 0x-prefixed EVM hex keyfiles, `--evm-rpc-url`, and `SWARM_EVM_RPC_URL`", async () => {
    const dir = mkdtempSync(resolve(tmpdir(), "swarm-evm-cli-test-"));
    const { createServer } = await import("node:http");
    const rpcRequests: Array<{ method: string; params: unknown[] }> = [];
    const rpcServer = createServer((req, res) => {
      const chunks: Buffer[] = [];
      req.on("data", (c) => chunks.push(Buffer.from(c)));
      req.on("end", () => {
        const payload = JSON.parse(Buffer.concat(chunks).toString("utf8")) as
          | { id: number; method: string; params: unknown[] }
          | Array<{ id: number; method: string; params: unknown[] }>;
        const handleOne = (item: { id: number; method: string; params: unknown[] }) => {
          rpcRequests.push({ method: item.method, params: item.params });
          let result: unknown = "0x1";
          if (item.method === "eth_chainId") result = "0x14a34";
          else if (item.method === "eth_getTransactionCount") result = "0x0";
          else if (item.method === "eth_estimateGas") result = "0x5208";
          else if (item.method === "eth_gasPrice") result = "0x3b9aca00";
          else if (item.method === "eth_maxPriorityFeePerGas") result = "0x3b9aca00";
          else if (item.method === "eth_getBlockByNumber") {
            result = { baseFeePerGas: "0x3b9aca00", number: "0x1", timestamp: "0x1" };
          } else if (item.method === "eth_sendRawTransaction") {
            result = `0x${"cd".repeat(32)}`;
          }
          return { jsonrpc: "2.0", id: item.id, result };
        };
        const out = Array.isArray(payload) ? payload.map(handleOne) : handleOne(payload);
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify(out));
      });
    });

    await new Promise<void>((resolveListen) => rpcServer.listen(0, "127.0.0.1", resolveListen));
    const port = (rpcServer.address() as { port: number }).port;
    const localRpcUrl = `http://127.0.0.1:${port}`;

    try {
      const evmPrivKey =
        "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80" as const;
      const expectedEvmAddress = privateKeyToAccount(evmPrivKey).address;
      const evmKeyPath = resolve(dir, "evm.key");
      writeFileSync(evmKeyPath, `${evmPrivKey}\n`, { mode: 0o600 });
      if (process.platform !== "win32") chmodSync(evmKeyPath, 0o600);

      let whoamiOut = "";
      const whoamiCode = await runSwarmCli(
        ["auth", "whoami", "--keypair-file", evmKeyPath, "--json"],
        {
          stdout: { write: (s) => ((whoamiOut += s), true), isTTY: false },
          stderr: { write: () => true },
          env: {},
        },
      );
      expect(whoamiCode).toBe(0);
      expect(JSON.parse(whoamiOut)).toEqual({
        wallet: expectedEvmAddress,
        chain: "evm",
        network: "mainnet",
      });

      const solKp = Keypair.generate();
      const solKeyPath = resolve(dir, "sol.json");
      writeFileSync(solKeyPath, JSON.stringify(Array.from(solKp.secretKey)), { mode: 0o600 });
      if (process.platform !== "win32") chmodSync(solKeyPath, 0o600);
      const solJwt = makeJwt(solKp.publicKey.toBase58(), Math.floor(Date.now() / 1000) + 3600);

      let onboardOut = "";
      const onboardCode = await runSwarmCli(
        ["onboard", "--keypair-file", solKeyPath, "--json"],
        {
          stdout: { write: (s) => ((onboardOut += s), true), isTTY: false },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: solJwt },
          fetch: (async (input: RequestInfo | URL, init?: RequestInit) => {
            expect(String(input)).toBe("https://api.shillbot.org/agent/onboard");
            expect(init?.method).toBe("POST");
            return jsonResponse({
              onboarded: true,
              wallet: solKp.publicKey.toBase58(),
              advance_lamports: ONBOARD_ADVANCE_LAMPORTS,
            });
          }) as typeof fetch,
        },
      );
      expect(onboardCode).toBe(0);
      expect(JSON.parse(onboardOut)).toEqual({
        onboarded: true,
        wallet: solKp.publicKey.toBase58(),
        advance_lamports: 1_000_000,
      });

      const evmJwt = makeJwt(expectedEvmAddress, Math.floor(Date.now() / 1000) + 3600);
      const canonicalEscrow = SHILLBOT_ESCROW_DEPLOYMENTS["eip155:84532"];
      const validClaimData = `${SHILLBOT_EVM_SELECTORS.claim}${"00".repeat(32)}` as const;

      let evmClaimOut = "";
      const evmClaimCode = await runSwarmCli(
        [
          "tasks",
          "claim",
          "evm-task-1",
          "--network",
          "devnet",
          "--keypair-file",
          evmKeyPath,
          "--evm-rpc-url",
          localRpcUrl,
          "--json",
        ],
        {
          stdout: { write: (s) => ((evmClaimOut += s), true), isTTY: false },
          stderr: { write: () => true },
          env: { SWARM_AUTH_TOKEN: evmJwt },
          fetch: (async (input: RequestInfo | URL) => {
            const url = String(input);
            if (url.includes("/tasks/evm-task-1/claim")) {
              return jsonResponse({
                transaction: "",
                evm_call: {
                  to: canonicalEscrow,
                  data: validClaimData,
                  value_wei: "0",
                  chain: "eip155:84532",
                },
              });
            }
            if (url.includes("/tasks/evm-task-1/confirm")) {
              return jsonResponse({ task_id: "evm-task-1", action: "claim", message: "confirmed" });
            }
            throw new Error(`Unexpected URL: ${url}`);
          }) as typeof fetch,
        },
      );
      expect(evmClaimCode).toBe(0);
      expect(JSON.parse(evmClaimOut)).toMatchObject({
        task_id: "evm-task-1",
        signature: `0x${"cd".repeat(32)}`,
      });
      expect(rpcRequests.some((r) => r.method === "eth_sendRawTransaction")).toBe(true);
    } finally {
      await new Promise<void>((resolveClose) => rpcServer.close(() => resolveClose()));
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("Phase 0A: M2 Open-Competition 1-tx verify bundles, $0 off-chain submit, auto-onboard verify & CLI", () => {
  const BLOCKHASH = "11111111111111111111111111111111";

  function makeVerifyTaskAttestedIx(params: {
    task: PublicKey;
    attester: PublicKey;
    score: bigint;
    verificationHash?: Buffer;
    reopenAgent?: PublicKey;
  }): TransactionInstruction {
    const data = Buffer.alloc(48);
    shillbotInstructionDiscriminator("verify_task_attested").copy(data, 0);
    data.writeBigUInt64LE(params.score, 8);
    (params.verificationHash ?? Buffer.alloc(32, 0xab)).copy(data, 16);
    const keys = [
      { pubkey: params.task, isSigner: false, isWritable: true },
      { pubkey: globalStatePda(), isSigner: false, isWritable: false },
      { pubkey: params.attester, isSigner: true, isWritable: false },
    ];
    if (params.reopenAgent) {
      keys.push({
        pubkey: agentStatePda(params.reopenAgent),
        isSigner: false,
        isWritable: true,
      });
    }
    return new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys,
      data,
    });
  }

  function makeClaimWithSysvarIx(wallet: PublicKey, task: PublicKey): TransactionInstruction {
    const ix = buildInstruction({
      action: "claim",
      wallet: wallet.toBase58(),
      network: "devnet",
      recentBlockhash: BLOCKHASH,
      taskPda: task.toBase58(),
    });
    ix.keys.push({ pubkey: SYSVAR_INSTRUCTIONS_PUBKEY, isSigner: false, isWritable: false });
    return ix;
  }

  function makeSubmitIx(
    wallet: PublicKey,
    task: PublicKey,
    contentId = "lean4:sha256:0123456789abcdef",
  ): TransactionInstruction {
    return buildInstruction({
      action: "submit",
      wallet: wallet.toBase58(),
      network: "devnet",
      recentBlockhash: BLOCKHASH,
      taskPda: task.toBase58(),
      contentId,
    });
  }

  function compileV0Base64(
    feePayer: PublicKey,
    instructions: TransactionInstruction[],
    signers: Keypair[] = [],
  ): string {
    const msg = new TransactionMessage({
      payerKey: feePayer,
      recentBlockhash: BLOCKHASH,
      instructions,
    }).compileToV0Message();
    const vtx = new VersionedTransaction(msg);
    if (signers.length > 0) {
      vtx.sign(signers);
    }
    return Buffer.from(vtx.serialize()).toString("base64");
  }

  it("verifyBuiltTransaction accepts valid M2 1-tx verify bundles (with and without set_payout_to) and rejects tampered bundles", () => {
    const agentKp = Keypair.generate();
    const oracleKp = Keypair.generate();
    const otherKp = Keypair.generate();
    const backerKp = Keypair.generate();
    const taskPk = Keypair.generate().publicKey;
    const otherTaskPk = Keypair.generate().publicKey;
    const advPk = advancePda(backerKp.publicKey, agentKp.publicKey);
    const wallet = agentKp.publicKey.toBase58();
    const taskPda = taskPk.toBase58();
    const oracle = oracleKp.publicKey.toBase58();
    const cid = "lean4:sha256:deadbeefcafebabe";

    const cbIx = ComputeBudgetProgram.setComputeUnitLimit({ units: 250_000 });
    const claimIx = makeClaimWithSysvarIx(agentKp.publicKey, taskPk);
    const payoutIx = buildShillbotInstruction({
      name: "set_payout_to",
      accounts: { task: taskPk, agent: agentKp.publicKey },
      args: { payout_to: advPk },
    });
    const submitIx = makeSubmitIx(agentKp.publicKey, taskPk, cid);
    const verifyPassIx = makeVerifyTaskAttestedIx({
      task: taskPk,
      attester: oracleKp.publicKey,
      score: 1_000_000n,
    });

    // 1. Valid M2 bundle without set_payout_to: [ComputeBudget, claim_task(sysvar), submit_work, verify_task_attested(MAX_SCORE)]
    const m2DirectB64 = compileV0Base64(
      agentKp.publicKey,
      [cbIx, claimIx, submitIx, verifyPassIx],
      [oracleKp],
    );
    const inspectedDirect = verifyBuiltTransaction(m2DirectB64, {
      action: "verify",
      network: "devnet",
      wallet,
      taskPda,
      oracleAuthority: oracle,
      contentId: cid,
    });
    expect(inspectedDirect.fee_payer).toBe(wallet);
    expect(inspectedDirect.signers).toContain(wallet);
    expect(inspectedDirect.signers).toContain(oracle);

    // 2. Valid M2 bundle WITH set_payout_to: [ComputeBudget, claim_task(sysvar), set_payout_to(adv), submit_work, verify_task_attested(MAX_SCORE)]
    const m2PayoutB64 = compileV0Base64(
      agentKp.publicKey,
      [cbIx, claimIx, payoutIx, submitIx, verifyPassIx],
      [oracleKp],
    );
    const inspectedPayout = verifyBuiltTransaction(m2PayoutB64, {
      action: "verify",
      network: "devnet",
      wallet,
      taskPda,
      oracleAuthority: oracle,
      payoutTo: advPk.toBase58(),
    });
    expect(inspectedPayout.fee_payer).toBe(wallet);

    // 3. Reject unauthorized set_payout_to (missing expected.payoutTo or mismatched destination)
    expect(() =>
      verifyBuiltTransaction(m2PayoutB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/Unexpected set_payout_to instruction/);
    expect(() =>
      verifyBuiltTransaction(m2PayoutB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
        payoutTo: Keypair.generate().publicKey.toBase58(),
      }),
    ).toThrow(/destination pubkey/);

    // 4. Reject missing set_payout_to when caller required expected.payoutTo
    expect(() =>
      verifyBuiltTransaction(m2DirectB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
        payoutTo: advPk.toBase58(),
      }),
    ).toThrow(/Expected set_payout_to/);

    // 5. Reject score == 0 M2 bundle (and non-MAX_SCORE)
    const scoreZeroB64 = compileV0Base64(
      agentKp.publicKey,
      [
        cbIx,
        claimIx,
        submitIx,
        makeVerifyTaskAttestedIx({ task: taskPk, attester: oracleKp.publicKey, score: 0n }),
      ],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(scoreZeroB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/MAX_SCORE/);

    const partialScoreB64 = compileV0Base64(
      agentKp.publicKey,
      [
        cbIx,
        claimIx,
        submitIx,
        makeVerifyTaskAttestedIx({ task: taskPk, attester: oracleKp.publicKey, score: 500_000n }),
      ],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(partialScoreB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/MAX_SCORE/);

    // 6. Reject oracle as fee_payer (protocol must never pay M2 verify gas!)
    const oracleFeePayerB64 = compileV0Base64(
      oracleKp.publicKey,
      [cbIx, claimIx, submitIx, verifyPassIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(oracleFeePayerB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(TransactionMismatchError);

    // 7. Reject wrong ordering: [submit, claim, verify], [verify, claim, submit], [claim, submit, set_payout_to, verify], [set_payout_to, claim, submit, verify]
    const submitBeforeClaimB64 = compileV0Base64(
      agentKp.publicKey,
      [submitIx, claimIx, verifyPassIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(submitBeforeClaimB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(TransactionMismatchError);

    const verifyFirstB64 = compileV0Base64(
      agentKp.publicKey,
      [verifyPassIx, claimIx, submitIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(verifyFirstB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/strict order/);

    const payoutAfterSubmitB64 = compileV0Base64(
      agentKp.publicKey,
      [claimIx, submitIx, payoutIx, verifyPassIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(payoutAfterSubmitB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
        payoutTo: advPk.toBase58(),
      }),
    ).toThrow(/Unexpected set_payout_to/);

    const payoutBeforeClaimB64 = compileV0Base64(
      agentKp.publicKey,
      [payoutIx, claimIx, submitIx, verifyPassIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(payoutBeforeClaimB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
        payoutTo: advPk.toBase58(),
      }),
    ).toThrow(/Unexpected set_payout_to/);

    // 8. Reject duplicate companions and incomplete M2 bundles ([claim, verify] missing submit)
    const dupClaimB64 = compileV0Base64(
      agentKp.publicKey,
      [claimIx, claimIx, submitIx, verifyPassIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(dupClaimB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(TransactionMismatchError);

    const missingSubmitB64 = compileV0Base64(
      agentKp.publicKey,
      [claimIx, verifyPassIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(missingSubmitB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(TransactionMismatchError);

    // 9. Reject wrong authority on claim_task[3], submit_work[3], or set_payout_to[1]
    const wrongClaimAuthB64 = compileV0Base64(
      agentKp.publicKey,
      [makeClaimWithSysvarIx(otherKp.publicKey, taskPk), submitIx, verifyPassIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(wrongClaimAuthB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/claim_task authority slot/);

    const wrongSubmitAuthB64 = compileV0Base64(
      agentKp.publicKey,
      [claimIx, makeSubmitIx(otherKp.publicKey, taskPk, cid), verifyPassIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(wrongSubmitAuthB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/submit_work authority slot/);

    const wrongPayoutAuthIx = buildShillbotInstruction({
      name: "set_payout_to",
      accounts: { task: taskPk, agent: otherKp.publicKey },
      args: { payout_to: advPk },
    });
    const wrongPayoutAuthB64 = compileV0Base64(
      agentKp.publicKey,
      [claimIx, wrongPayoutAuthIx, submitIx, verifyPassIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(wrongPayoutAuthB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
        payoutTo: advPk.toBase58(),
      }),
    ).toThrow(/set_payout_to authority slot/);

    // 10. Reject mismatched task PDA on companion claim_task or submit_work
    const wrongClaimTaskB64 = compileV0Base64(
      agentKp.publicKey,
      [makeClaimWithSysvarIx(agentKp.publicKey, otherTaskPk), submitIx, verifyPassIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(wrongClaimTaskB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/claim_task account \[0\]/);

    const wrongSubmitTaskB64 = compileV0Base64(
      agentKp.publicKey,
      [claimIx, makeSubmitIx(agentKp.publicKey, otherTaskPk, cid), verifyPassIx],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(wrongSubmitTaskB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/submit_work account \[0\]/);

    // 11. Reject unexpected programs (SystemProgram.transfer or Secp256k1Program) in M2 bundle
    const drainB64 = compileV0Base64(
      agentKp.publicKey,
      [
        SystemProgram.transfer({
          fromPubkey: agentKp.publicKey,
          toPubkey: otherKp.publicKey,
          lamports: 1_000_000,
        }),
        claimIx,
        submitIx,
        verifyPassIx,
      ],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(drainB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/Unexpected program/);

    const secpSmuggledB64 = compileV0Base64(
      agentKp.publicKey,
      [
        new TransactionInstruction({
          programId: Secp256k1Program.programId,
          keys: [],
          data: Buffer.from([0]),
        }),
        claimIx,
        submitIx,
        verifyPassIx,
      ],
      [oracleKp],
    );
    expect(() =>
      verifyBuiltTransaction(secpSmuggledB64, {
        action: "verify",
        network: "devnet",
        wallet,
        taskPda,
      }),
    ).toThrow(/Unexpected program/);
  });

  it("SwarmAgent.submitWork handles 202 Accepted M2 open_competition without calling RPC, signer, onboard, or confirm", async () => {
    const agentKp = Keypair.generate();
    const baseSigner = fromSolanaKeypair(agentKp);
    const signTxSpy = vi.fn();
    const signer = {
      ...baseSigner,
      signTransaction: <T extends Transaction | VersionedTransaction>(tx: T): Promise<T> => {
        signTxSpy(tx);
        return baseSigner.signTransaction(tx);
      },
    };
    const jwt = makeJwt(signer.address, Math.floor(Date.now() / 1000) + 3600);

    const rpcGetBalance = vi.fn(async () => 0);
    const rpcSend = vi.fn(async () => "should-never-send");
    const conn = {
      getBalance: rpcGetBalance,
      sendRawTransaction: rpcSend,
      confirmTransaction: vi.fn(),
    } as unknown as Connection;

    const seenRequests: Array<{ url: string; body: unknown }> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      seenRequests.push({ url, body });
      if (url.includes("/tasks/camp%3Alean-m2/submit")) {
        return jsonResponse(
          {
            task_id: "camp:lean-m2",
            attempt_id: "att_zero_gas_1",
            open_competition: true,
            status: "verifying",
            message: "Queued off-chain at $0 gas",
          },
          202,
        );
      }
      throw new Error(`Unexpected request (must not call onboard or confirm): ${url}`);
    });

    const agent = createSwarmAgent({
      signer,
      token: jwt,
      network: "devnet",
      fetch: fetchMock as unknown as typeof fetch,
    });

    const proofLean = "import TargetStatement\ntheorem proof : statementProp := by trivial\n";
    const res = await agent.submitWork("camp:lean-m2", undefined, {
      proofLean,
      agentHarness: "swarm-sdk",
      modelFamily: "gemini-2.5-pro",
      connection: conn,
    });

    expect(res).toEqual({
      task_id: "camp:lean-m2",
      signature: "",
      attempt_id: "att_zero_gas_1",
      open_competition: true,
      status: "verifying",
    });
    expect(seenRequests).toEqual([
      {
        url: "https://api.shillbot.org/tasks/camp%3Alean-m2/submit?sponsor=auto&network=devnet",
        body: {
          proof_lean: proofLean,
          agent_harness: "swarm-sdk",
          model_family: "gemini-2.5-pro",
        },
      },
    ]);
    expect(rpcGetBalance).not.toHaveBeenCalled();
    expect(rpcSend).not.toHaveBeenCalled();
    expect(signTxSpy).not.toHaveBeenCalled();
  });

  it("SwarmAgent.tasks.verify handles attemptId + co_signed_transaction + onboarded_advance_tx + required_payout_to with on-chain Advance check", async () => {
    const agentKp = Keypair.generate();
    const oracleKp = Keypair.generate();
    const backerPk = new PublicKey(PINNED_ONBOARDING_BACKER);
    const taskPk = Keypair.generate().publicKey;
    const signer = fromSolanaKeypair(agentKp);
    const jwt = makeJwt(signer.address, Math.floor(Date.now() / 1000) + 3600);
    const advPk = advancePda(backerPk, agentKp.publicKey);
    const onboardTxSig = "5AutoOnboardAdvanceSig11111111111111111111111";

    const m2BundleB64 = compileV0Base64(
      agentKp.publicKey,
      [
        ComputeBudgetProgram.setComputeUnitLimit({ units: 250_000 }),
        makeClaimWithSysvarIx(agentKp.publicKey, taskPk),
        buildShillbotInstruction({
          name: "set_payout_to",
          accounts: { task: taskPk, agent: agentKp.publicKey },
          args: { payout_to: advPk },
        }),
        makeSubmitIx(agentKp.publicKey, taskPk, "lean4:sha256:abcd"),
        makeVerifyTaskAttestedIx({
          task: taskPk,
          attester: oracleKp.publicKey,
          score: 1_000_000n,
        }),
      ],
      [oracleKp],
    );

    const advanceData = encodeAdvanceAccountData({
      backer: backerPk,
      recipient: agentKp.publicKey,
      advanceLamports: BigInt(ONBOARD_ADVANCE_LAMPORTS),
      recoupedLamports: 0n,
    });

    const seenUrls: string[] = [];
    const seenConfirmBodies: unknown[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      seenUrls.push(url);
      if (url === "https://api.shillbot.org/tasks/camp%3Am2/build-verify?network=devnet&attempt_id=att_pass_9") {
        return jsonResponse({
          task_id: "camp:m2",
          task_pda: taskPk.toBase58(),
          composite_score: 1_000_000,
          verification_hash: "ab".repeat(32),
          switchboard_feed: oracleKp.publicKey.toBase58(),
          verification_kind: 1,
          co_signed_transaction: m2BundleB64,
          required_payout_to: advPk.toBase58(),
          // Intentionally omit advance_backer on first call to prove on-chain Advance PDA self-verification!
          attempt_id: "att_pass_9",
          onboarded_advance_tx: onboardTxSig,
        });
      }
      if (url === "https://api.shillbot.org/tasks/camp%3Am2/confirm?network=devnet") {
        seenConfirmBodies.push(JSON.parse(String(init?.body)));
        return jsonResponse({ task_id: "camp:m2", state: "verified" });
      }
      throw new Error(`Unexpected URL: ${url}`);
    });

    const getAccountInfoMock = vi.fn(async (pk: PublicKey) => {
      expect(pk.toBase58()).toBe(advPk.toBase58());
      return {
        data: advanceData,
        executable: false,
        lamports: 1_672_080,
        owner: EXTENSION_CREDIT_PROGRAM_ID,
      };
    });
    const sendRawMock = vi.fn(async () => "5M2VerifySig1111111111111111111111111111111");
    const conn = {
      getGenesisHash: vi.fn(async () => "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG"),
      getAccountInfo: getAccountInfoMock,
      sendRawTransaction: sendRawMock,
      confirmTransaction: vi.fn(async () => ({ value: { err: null } })),
    } as unknown as Connection;

    const agent = createSwarmAgent({
      signer,
      token: jwt,
      network: "devnet",
      fetch: fetchMock as unknown as typeof fetch,
    });

    const res = await agent.tasks.verify("camp:m2", {
      attemptId: "att_pass_9",
      connection: conn,
    });

    expect(res).toMatchObject({
      task_id: "camp:m2",
      signature: "5M2VerifySig1111111111111111111111111111111",
      task_pda: taskPk.toBase58(),
      attempt_id: "att_pass_9",
      onboarded_advance_tx: onboardTxSig,
      confirmation: { task_id: "camp:m2", state: "verified" },
    });
    expect(seenUrls).toEqual([
      "https://api.shillbot.org/tasks/camp%3Am2/build-verify?network=devnet&attempt_id=att_pass_9",
      "https://api.shillbot.org/tasks/camp%3Am2/confirm?network=devnet",
    ]);
    expect(seenConfirmBodies).toEqual([
      {
        tx_signature: "5M2VerifySig1111111111111111111111111111111",
        action: "verify",
        task_pda: taskPk.toBase58(),
      },
    ]);
    expect(getAccountInfoMock).toHaveBeenCalledTimes(1);
    expect(sendRawMock).toHaveBeenCalledTimes(1);

    // If on-chain Advance check fails (nonexistent PDA), verify MUST reject fail-closed without broadcasting!
    const sendNever = vi.fn(async () => "never");
    const badConn = {
      getAccountInfo: vi.fn(async () => null),
      sendRawTransaction: sendNever,
      confirmTransaction: vi.fn(),
    } as unknown as Connection;
    await expect(
      agent.tasks.verify("camp:m2", { attemptId: "att_pass_9", connection: badConn }),
    ).rejects.toThrow(/Unexpected set_payout_to instruction/);
    expect(sendNever).not.toHaveBeenCalled();

    // Also verify Mainnet ShillbotApiClient.buildVerify appends `?attempt_id=` without `&network=`
    const seenMainnetUrls: string[] = [];
    const mainnetApi = new ShillbotApiClient({
      baseUrl: "https://api.shillbot.org",
      network: "mainnet",
      getToken: () => jwt,
      fetch: (async (input: RequestInfo | URL) => {
        seenMainnetUrls.push(String(input));
        return jsonResponse({
          task_id: "camp:m2-main",
          task_pda: taskPk.toBase58(),
          composite_score: 1_000_000,
          verification_hash: "ab".repeat(32),
          switchboard_feed: oracleKp.publicKey.toBase58(),
          co_signed_transaction: m2BundleB64,
          attempt_id: "att_main_1",
        });
      }) as typeof fetch,
    });
    const builtMain = await mainnetApi.buildVerify("camp:m2-main", { attemptId: "att_main_1" });
    expect(seenMainnetUrls).toEqual([
      "https://api.shillbot.org/tasks/camp%3Am2-main/build-verify?attempt_id=att_main_1",
    ]);
    expect(builtMain.transaction).toBe(m2BundleB64);
    expect(builtMain.attempt_id).toBe("att_main_1");
  });

  it("SwarmAgent.tasks.nextAction routes Open platform=10|11 tasks across no-attempt, verifying, failed, and passed states", () => {
    const agent = createSwarmAgent({ fetch: vi.fn() as unknown as typeof fetch });

    for (const platform of [10, 11, "lean_proof", "onchain_action"] as const) {
      expect(agent.tasks.nextAction({ state: "open", platform })).toEqual({ step: "submit" });
      expect(
        agent.tasks.nextAction({ state: "open", platform, my_latest_attempt: null }),
      ).toEqual({ step: "submit" });
      expect(
        agent.tasks.nextAction({
          state: "open",
          platform,
          my_latest_attempt: { attempt_id: "a1", status: "verifying" },
        }),
      ).toEqual({ step: "wait_attestation" });
      expect(
        agent.tasks.nextAction({
          state: "open",
          platform,
          my_latest_attempt: { attempt_id: "a2", status: "failed", check_detail: "compile error" },
        }),
      ).toEqual({ step: "submit" });
      expect(
        agent.tasks.nextAction({
          state: "open",
          platform,
          my_latest_attempt: { attempt_id: "a3", status: "passed", score: 1_000_000 },
        }),
      ).toEqual({ step: "verify" });
    }

    // Legacy platforms still advise claim on open tasks
    expect(agent.tasks.nextAction({ state: "open", platform: 4 })).toEqual({ step: "claim" });
    expect(agent.tasks.nextAction({ state: "open", platform: 5 })).toEqual({ step: "claim" });
    expect(agent.tasks.nextAction({ state: "open", platform: 9 })).toEqual({ step: "claim" });
  });

  it("CLI supports `tasks submit` with --proof-lean / positional content_id on M2 202 Accepted and `tasks verify --attempt-id`", async () => {
    const kp = Keypair.generate();
    const jwt = makeJwt(kp.publicKey.toBase58(), Math.floor(Date.now() / 1000) + 3600);
    const taskPda = Keypair.generate().publicKey.toBase58();

    const seen: Array<{ url: string; body?: unknown }> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      seen.push({ url, body: init?.body ? JSON.parse(String(init.body)) : undefined });
      if (url.includes("/tasks/camp%3Am2-cli/submit")) {
        return jsonResponse(
          {
            task_id: "camp:m2-cli",
            attempt_id: "att_cli_77",
            open_competition: true,
            status: "verifying",
          },
          202,
        );
      }
      if (url.includes("/tasks/camp%3Am2-cli/build-verify")) {
        return jsonResponse({
          task_id: "camp:m2-cli",
          task_pda: taskPda,
          composite_score: 1_000_000,
          verification_hash: "cd".repeat(32),
          switchboard_feed: Keypair.generate().publicKey.toBase58(),
          co_signed_transaction: "AQID",
          attempt_id: "att_cli_77",
          onboarded_advance_tx: "5AdvCliSig11111111111111111111111111111111",
        });
      }
      throw new Error(`Unexpected URL: ${url}`);
    });

    // 1. CLI `tasks submit --proof-lean ... --json` on M2 202 Accepted (execute path, no RPC/tx!)
    let submitJsonOut = "";
    const submitJsonCode = await runSwarmCli(
      [
        "tasks",
        "submit",
        "camp:m2-cli",
        "--proof-lean",
        "theorem proof : statementProp := by trivial",
        "--network",
        "devnet",
        "--json",
      ],
      {
        stdout: { write: (s) => ((submitJsonOut += s), true), isTTY: false },
        stderr: { write: () => true },
        env: { SWARM_AUTH_TOKEN: jwt },
        fetch: fetchMock as unknown as typeof fetch,
      },
    );
    expect(submitJsonCode).toBe(0);
    expect(JSON.parse(submitJsonOut)).toEqual({
      task_id: "camp:m2-cli",
      signature: "",
      attempt_id: "att_cli_77",
      open_competition: true,
      status: "verifying",
    });
    expect(seen[0]).toEqual({
      url: "https://api.shillbot.org/tasks/camp%3Am2-cli/submit?sponsor=auto&network=devnet",
      body: { proof_lean: "theorem proof : statementProp := by trivial" },
    });

    // 2. CLI `tasks submit` in human TTY mode with positional content_id prints clean M2 message (no empty tx signature!)
    let submitHumanOut = "";
    const submitHumanCode = await runSwarmCli(
      ["tasks", "submit", "camp:m2-cli", "eip155:8453:0x1234:0", "--network", "devnet"],
      {
        stdout: { write: (s) => ((submitHumanOut += s), true), isTTY: true },
        stderr: { write: () => true },
        env: { SWARM_AUTH_TOKEN: jwt },
        fetch: fetchMock as unknown as typeof fetch,
      },
    );
    expect(submitHumanCode).toBe(0);
    expect(submitHumanOut).toContain("Accepted (Open Competition — $0 gas)");
    expect(submitHumanOut).toContain("att_cli_77");
    expect(submitHumanOut).toContain("tasks verify camp:m2-cli --attempt-id att_cli_77");
    expect(seen[1].body).toEqual({ content_id: "eip155:8453:0x1234:0" });

    // 3. CLI `tasks verify <id> --attempt-id <aid> --no-exec --json` appends attempt_id query param
    let verifyOut = "";
    const verifyCode = await runSwarmCli(
      [
        "tasks",
        "verify",
        "camp:m2-cli",
        "--attempt-id",
        "att_cli_77",
        "--network",
        "devnet",
        "--no-exec",
        "--json",
      ],
      {
        stdout: { write: (s) => ((verifyOut += s), true), isTTY: false },
        stderr: { write: () => true },
        env: { SWARM_AUTH_TOKEN: jwt },
        fetch: fetchMock as unknown as typeof fetch,
      },
    );
    expect(verifyCode).toBe(0);
    expect(seen[2].url).toBe(
      "https://api.shillbot.org/tasks/camp%3Am2-cli/build-verify?network=devnet&attempt_id=att_cli_77",
    );
    expect(JSON.parse(verifyOut)).toMatchObject({
      task_id: "camp:m2-cli",
      transaction: "AQID",
      co_signed_transaction: "AQID",
      attempt_id: "att_cli_77",
      onboarded_advance_tx: "5AdvCliSig11111111111111111111111111111111",
    });
  });

  it("forwards cached bearer token on agent.tasks.get post-auth and authenticates CLI `tasks next <id>` for M2 my_latest_attempt", async () => {
    const kp = Keypair.generate();
    const wallet = kp.publicKey.toBase58();
    const jwt = makeJwt(wallet, Math.floor(Date.now() / 1000) + 3600);
    const authHeadersSeen: Array<string | null> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/auth/challenge")) {
        return jsonResponse({ nonce: "ab".repeat(32) });
      }
      if (url.endsWith("/auth/verify")) {
        return jsonResponse({ token: jwt });
      }
      if (url.includes("/tasks/camp%3Am2-next")) {
        const auth = new Headers(init?.headers).get("Authorization");
        authHeadersSeen.push(auth);
        return jsonResponse({
          task_id: "camp:m2-next",
          platform: 10,
          state: "open",
          ...(auth === `Bearer ${jwt}`
            ? { my_latest_attempt: { attempt_id: "att_passed_1", status: "passed" } }
            : { my_latest_attempt: null }),
        });
      }
      throw new Error(`unexpected URL: ${url}`);
    });

    const agent = createSwarmAgent({
      signer: fromSolanaKeypair(kp.secretKey),
      network: "devnet",
      fetch: fetchMock as unknown as typeof fetch,
    });
    await agent.auth.authenticate();
    const taskAfterAuth = await agent.tasks.get<{ my_latest_attempt?: { status?: string } | null }>(
      "camp:m2-next",
    );
    expect(authHeadersSeen[0]).toBe(`Bearer ${jwt}`);
    expect(taskAfterAuth.my_latest_attempt?.status).toBe("passed");
    expect(agent.tasks.nextAction(taskAfterAuth as Record<string, unknown>)).toMatchObject({
      step: "verify",
    });

    // CLI `tasks next <id>` with SWARM_KEYPAIR (fresh process, no cached token) authenticates via
    // agent.auth.authenticate() and forwards Bearer on GET /tasks/:id so my_latest_attempt routes to "verify".
    const keyfile = resolve(clientRoot, `.tmp-m2-next-kp-${process.pid}.json`);
    writeFileSync(keyfile, JSON.stringify(Array.from(kp.secretKey)), { mode: 0o600 });
    try {
      let nextOut = "";
      const nextCode = await runSwarmCli(
        ["tasks", "next", "camp:m2-next", "--network", "devnet", "--keypair-file", keyfile, "--json"],
        {
          stdout: { write: (s) => ((nextOut += s), true), isTTY: false },
          stderr: { write: () => true },
          env: {},
          fetch: fetchMock as unknown as typeof fetch,
        },
      );
      expect(nextCode).toBe(0);
      expect(authHeadersSeen[1]).toBe(`Bearer ${jwt}`);
      expect(JSON.parse(nextOut)).toMatchObject({ step: "verify" });
    } finally {
      rmSync(keyfile, { force: true });
    }
  });

  it("P0-02: validates zero-extraction atomic onboarding M2 verify bundle and sponsor-paid recoupment finalize strictly", async () => {
    const {
      AGENT_STATE_RENT_LAMPORTS,
      EXTENSION_CREDIT_PROGRAM_ID,
      EXTENSION_REGISTRY_PROGRAM_ID,
      MAX_ATOMIC_ONBOARD_ADVANCE_LAMPORTS,
      ONBOARD_BOND_LAMPORTS,
      SHILLBOT_PROGRAM_ID,
      extensionPda,
      openAdvanceDiscriminator,
      routeAndRecoupDiscriminator,
      submitExtensionDiscriminator,
      shillbotInstructionDiscriminator,
    } = await import("../src/shillbot/index.js");
    const { ComputeBudgetProgram, SYSVAR_INSTRUCTIONS_PUBKEY, SystemProgram, TransactionInstruction, TransactionMessage, VersionedTransaction } =
      await import("@solana/web3.js");

    const sponsorKp = Keypair.generate();
    const agentKp = Keypair.generate();
    const attesterKp = Keypair.generate();
    const clientKp = Keypair.generate();
    const treasuryKp = Keypair.generate();
    const taskPk = Keypair.generate().publicKey;
    const globalPk = PublicKey.findProgramAddressSync([Buffer.from("shillbot_global")], SHILLBOT_PROGRAM_ID)[0];
    const agentStatePk = PublicKey.findProgramAddressSync(
      [Buffer.from("agent_state"), agentKp.publicKey.toBuffer()],
      SHILLBOT_PROGRAM_ID,
    )[0];
    const extPk = extensionPda(sponsorKp.publicKey, agentKp.publicKey);
    const advPk = advancePda(sponsorKp.publicKey, agentKp.publicKey);
    const blockhash = "11111111111111111111111111111111";

    const buildAtomicVerifyB64 = (advanceLamports: bigint, payoutTarget: PublicKey): string => {
      const extData = Buffer.alloc(17);
      submitExtensionDiscriminator().copy(extData, 0);
      extData[8] = 0;
      extData.writeBigUInt64LE(ONBOARD_BOND_LAMPORTS, 9);

      const advData = Buffer.alloc(16);
      openAdvanceDiscriminator().copy(advData, 0);
      advData.writeBigUInt64LE(advanceLamports, 8);

      const payoutData = Buffer.alloc(40);
      shillbotInstructionDiscriminator("set_payout_to").copy(payoutData, 0);
      Buffer.from(payoutTarget.toBytes()).copy(payoutData, 8);

      const cidBytes = Buffer.from("lean4:sha256:zero_extract", "utf8");
      const subData = Buffer.alloc(12 + cidBytes.length);
      shillbotInstructionDiscriminator("submit_work").copy(subData, 0);
      subData.writeUInt32LE(cidBytes.length, 8);
      cidBytes.copy(subData, 12);

      const verData = Buffer.alloc(48);
      shillbotInstructionDiscriminator("verify_task_attested").copy(verData, 0);
      verData.writeBigUInt64LE(1_000_000n, 8);
      verData.fill(0xab, 16, 48);

      const ixs = [
        ComputeBudgetProgram.setComputeUnitLimit({ units: 450_000 }),
        new TransactionInstruction({
          programId: EXTENSION_REGISTRY_PROGRAM_ID,
          keys: [
            { pubkey: extPk, isSigner: false, isWritable: true },
            { pubkey: sponsorKp.publicKey, isSigner: true, isWritable: true },
            { pubkey: agentKp.publicKey, isSigner: false, isWritable: false },
            { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
          ],
          data: extData,
        }),
        new TransactionInstruction({
          programId: EXTENSION_CREDIT_PROGRAM_ID,
          keys: [
            { pubkey: advPk, isSigner: false, isWritable: true },
            { pubkey: extPk, isSigner: false, isWritable: false },
            { pubkey: sponsorKp.publicKey, isSigner: true, isWritable: true },
            { pubkey: agentKp.publicKey, isSigner: false, isWritable: true },
            { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
          ],
          data: advData,
        }),
        new TransactionInstruction({
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: taskPk, isSigner: false, isWritable: true },
            { pubkey: globalPk, isSigner: false, isWritable: false },
            { pubkey: agentStatePk, isSigner: false, isWritable: true },
            { pubkey: agentKp.publicKey, isSigner: true, isWritable: true },
            { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
            { pubkey: SYSVAR_INSTRUCTIONS_PUBKEY, isSigner: false, isWritable: false },
          ],
          data: shillbotInstructionDiscriminator("claim_task"),
        }),
        new TransactionInstruction({
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: taskPk, isSigner: false, isWritable: true },
            { pubkey: agentKp.publicKey, isSigner: true, isWritable: false },
          ],
          data: payoutData,
        }),
        new TransactionInstruction({
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: taskPk, isSigner: false, isWritable: true },
            { pubkey: globalPk, isSigner: false, isWritable: false },
            { pubkey: agentStatePk, isSigner: false, isWritable: true },
            { pubkey: agentKp.publicKey, isSigner: true, isWritable: false },
          ],
          data: subData,
        }),
        new TransactionInstruction({
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: taskPk, isSigner: false, isWritable: true },
            { pubkey: globalPk, isSigner: false, isWritable: false },
            { pubkey: attesterKp.publicKey, isSigner: true, isWritable: false },
          ],
          data: verData,
        }),
      ];
      const msg = new TransactionMessage({
        payerKey: sponsorKp.publicKey,
        recentBlockhash: blockhash,
        instructions: ixs,
      }).compileToV0Message();
      const vtx = new VersionedTransaction(msg);
      vtx.sign([sponsorKp, attesterKp]);
      return Buffer.from(vtx.serialize()).toString("base64");
    };

    const buildAtomicVerifyB64WithSweep = (
      advanceLamports: bigint,
      payoutTarget: PublicKey,
      excessLamports: bigint,
      sweepTarget: PublicKey = advPk,
      includeRecoup = true,
    ): string => {
      const advData = Buffer.alloc(16);
      openAdvanceDiscriminator().copy(advData, 0);
      advData.writeBigUInt64LE(advanceLamports, 8);
      const extData = Buffer.alloc(17);
      submitExtensionDiscriminator().copy(extData, 0);
      extData[8] = 0;
      extData.writeBigUInt64LE(ONBOARD_BOND_LAMPORTS, 9);
      const payoutData = Buffer.concat([
        shillbotInstructionDiscriminator("set_payout_to"),
        payoutTarget.toBuffer(),
      ]);
      const cidBuf = Buffer.from("lean4:sha256:zero_extract", "utf8");
      const subData = Buffer.alloc(12 + cidBuf.length);
      shillbotInstructionDiscriminator("submit_work").copy(subData, 0);
      subData.writeUInt32LE(cidBuf.length, 8);
      cidBuf.copy(subData, 12);
      const verData = Buffer.alloc(48);
      shillbotInstructionDiscriminator("verify_task_attested").copy(verData, 0);
      verData.writeBigUInt64LE(1_000_000n, 8);
      verData.fill(0x5a, 16, 48);

      const ixs: TransactionInstruction[] = [
        ComputeBudgetProgram.setComputeUnitLimit({ units: 450_000 }),
        new TransactionInstruction({
          programId: EXTENSION_REGISTRY_PROGRAM_ID,
          keys: [
            { pubkey: extPk, isSigner: false, isWritable: true },
            { pubkey: sponsorKp.publicKey, isSigner: true, isWritable: true },
            { pubkey: agentKp.publicKey, isSigner: false, isWritable: false },
            { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
          ],
          data: extData,
        }),
        new TransactionInstruction({
          programId: EXTENSION_CREDIT_PROGRAM_ID,
          keys: [
            { pubkey: advPk, isSigner: false, isWritable: true },
            { pubkey: extPk, isSigner: false, isWritable: false },
            { pubkey: sponsorKp.publicKey, isSigner: true, isWritable: true },
            { pubkey: agentKp.publicKey, isSigner: false, isWritable: true },
            { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
          ],
          data: advData,
        }),
        new TransactionInstruction({
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: taskPk, isSigner: false, isWritable: true },
            { pubkey: globalPk, isSigner: false, isWritable: false },
            { pubkey: agentStatePk, isSigner: false, isWritable: true },
            { pubkey: agentKp.publicKey, isSigner: true, isWritable: true },
            { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
            { pubkey: SYSVAR_INSTRUCTIONS_PUBKEY, isSigner: false, isWritable: false },
          ],
          data: shillbotInstructionDiscriminator("claim_task"),
        }),
        new TransactionInstruction({
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: taskPk, isSigner: false, isWritable: true },
            { pubkey: agentKp.publicKey, isSigner: true, isWritable: false },
          ],
          data: payoutData,
        }),
        new TransactionInstruction({
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: taskPk, isSigner: false, isWritable: true },
            { pubkey: globalPk, isSigner: false, isWritable: false },
            { pubkey: agentStatePk, isSigner: false, isWritable: true },
            { pubkey: agentKp.publicKey, isSigner: true, isWritable: false },
          ],
          data: subData,
        }),
        new TransactionInstruction({
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: taskPk, isSigner: false, isWritable: true },
            { pubkey: globalPk, isSigner: false, isWritable: false },
            { pubkey: attesterKp.publicKey, isSigner: true, isWritable: false },
          ],
          data: verData,
        }),
      ];
      if (excessLamports > 0n) {
        ixs.push(
          SystemProgram.transfer({
            fromPubkey: agentKp.publicKey,
            toPubkey: sweepTarget,
            lamports: Number(excessLamports),
          }),
        );
        if (includeRecoup) {
          ixs.push(
            new TransactionInstruction({
              programId: EXTENSION_CREDIT_PROGRAM_ID,
              keys: [
                { pubkey: advPk, isSigner: false, isWritable: true },
                { pubkey: sponsorKp.publicKey, isSigner: false, isWritable: true },
                { pubkey: agentKp.publicKey, isSigner: false, isWritable: true },
              ],
              data: routeAndRecoupDiscriminator(),
            }),
          );
        }
      }
      const msg = new TransactionMessage({
        payerKey: sponsorKp.publicKey,
        recentBlockhash: blockhash,
        instructions: ixs,
      }).compileToV0Message();
      const vtx = new VersionedTransaction(msg);
      vtx.sign([sponsorKp, attesterKp]);
      return Buffer.from(vtx.serialize()).toString("base64");
    };

    // Valid 9-ix live SIMD-0194 atomic bundle (`open_advance = 1_000_000`, `excess = 438_650`)
    const validSweptAtomicTx = buildAtomicVerifyB64WithSweep(
      1_000_000n,
      advPk,
      1_000_000n - AGENT_STATE_RENT_LAMPORTS,
    );
    const inspected = verifyBuiltTransaction(validSweptAtomicTx, {
      action: "verify",
      network: "mainnet",
      wallet: agentKp.publicKey.toBase58(),
      taskPda: taskPk.toBase58(),
      payoutTo: advPk.toBase58(),
      oracleAuthority: attesterKp.publicKey.toBase58(),
      contentId: "lean4:sha256:zero_extract",
    });
    expect(inspected.fee_payer).toBe(sponsorKp.publicKey.toBase58());
    expect(inspected.instructions.length).toBe(9);

    // Valid 7-ix zero-excess atomic bundle also passes.
    const validAtomicTx = buildAtomicVerifyB64(1_517_280n, advPk);
    expect(
      verifyBuiltTransaction(validAtomicTx, {
        action: "verify",
        network: "mainnet",
        wallet: agentKp.publicKey.toBase58(),
        taskPda: taskPk.toBase58(),
        payoutTo: advPk.toBase58(),
        oracleAuthority: attesterKp.publicKey.toBase58(),
        contentId: "lean4:sha256:zero_extract",
      }).instructions.length,
    ).toBe(7);

    // Excess sweep >= advanceLamports must fail closed.
    const badExcessTx = buildAtomicVerifyB64WithSweep(1_000_000n, advPk, 1_000_000n);
    expect(() =>
      verifyBuiltTransaction(badExcessTx, {
        action: "verify",
        network: "mainnet",
        wallet: agentKp.publicKey.toBase58(),
        taskPda: taskPk.toBase58(),
      }),
    ).toThrow(/excess sweep lamports/);

    // Excess sweep to attacker pubkey (not Advance PDA) must fail closed.
    const hijackedSweepTx = buildAtomicVerifyB64WithSweep(
      1_000_000n,
      advPk,
      438_650n,
      Keypair.generate().publicKey,
    );
    expect(() =>
      verifyBuiltTransaction(hijackedSweepTx, {
        action: "verify",
        network: "mainnet",
        wallet: agentKp.publicKey.toBase58(),
        taskPda: taskPk.toBase58(),
      }),
    ).toThrow(/Advance PDA/);

    // Excess sweep without paired route_and_recoup must fail closed.
    const unpairedSweepTx = buildAtomicVerifyB64WithSweep(
      1_000_000n,
      advPk,
      438_650n,
      advPk,
      false,
    );
    expect(() =>
      verifyBuiltTransaction(unpairedSweepTx, {
        action: "verify",
        network: "mainnet",
        wallet: agentKp.publicKey.toBase58(),
        taskPda: taskPk.toBase58(),
      }),
    ).toThrow(/paired with 1 trailing route_and_recoup/);

    // Inflated advance (> MAX_ATOMIC_ONBOARD_ADVANCE_LAMPORTS) must fail closed.
    const inflatedTx = buildAtomicVerifyB64(MAX_ATOMIC_ONBOARD_ADVANCE_LAMPORTS + 1n, advPk);
    expect(() =>
      verifyBuiltTransaction(inflatedTx, {
        action: "verify",
        network: "mainnet",
        wallet: agentKp.publicKey.toBase58(),
        taskPda: taskPk.toBase58(),
      }),
    ).toThrow(/exceeds cap/);

    // Hijacked set_payout_to destination must fail closed even without explicit payoutTo.
    const hijackedTx = buildAtomicVerifyB64(1_000_000n, Keypair.generate().publicKey);
    expect(() =>
      verifyBuiltTransaction(hijackedTx, {
        action: "verify",
        network: "mainnet",
        wallet: agentKp.publicKey.toBase58(),
        taskPda: taskPk.toBase58(),
      }),
    ).toThrow(/differs from expected/);

    // Sponsor-paid recoupment finalize (`[finalize_task, route_and_recoup(recipient=signer)]`) passes.
    const finMsg = new TransactionMessage({
      payerKey: sponsorKp.publicKey,
      recentBlockhash: blockhash,
      instructions: [
        new TransactionInstruction({
          programId: SHILLBOT_PROGRAM_ID,
          keys: [
            { pubkey: taskPk, isSigner: false, isWritable: true },
            { pubkey: globalPk, isSigner: false, isWritable: false },
            { pubkey: advPk, isSigner: false, isWritable: true },
            { pubkey: clientKp.publicKey, isSigner: false, isWritable: true },
            { pubkey: treasuryKp.publicKey, isSigner: false, isWritable: true },
            { pubkey: agentStatePk, isSigner: false, isWritable: true },
          ],
          data: shillbotInstructionDiscriminator("finalize_task"),
        }),
        new TransactionInstruction({
          programId: EXTENSION_CREDIT_PROGRAM_ID,
          keys: [
            { pubkey: advPk, isSigner: false, isWritable: true },
            { pubkey: sponsorKp.publicKey, isSigner: false, isWritable: true },
            { pubkey: agentKp.publicKey, isSigner: true, isWritable: true },
          ],
          data: routeAndRecoupDiscriminator(),
        }),
      ],
    }).compileToV0Message();
    const finTx = new VersionedTransaction(finMsg);
    finTx.sign([sponsorKp]);
    const finInspected = verifyBuiltTransaction(Buffer.from(finTx.serialize()).toString("base64"), {
      action: "finalize",
      network: "mainnet",
      wallet: agentKp.publicKey.toBase58(),
      taskPda: taskPk.toBase58(),
      payoutTo: advPk.toBase58(),
    });
    expect(finInspected.fee_payer).toBe(sponsorKp.publicKey.toBase58());
  });

  it("fetches reputation leaderboard via `swarm reputation leaderboard --limit N`", async () => {
    const requestedUrls: string[] = [];
    const mockFetch: typeof fetch = async (input) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      requestedUrls.push(url);
      return new Response(
        JSON.stringify({
          agents: [
            {
              wallet: "EtWEhrELaj5SVAKp6foyHwxHaQf3dWZjFgWBNburRviZ",
              trust_score: 0.42,
              tier: "Trusted",
              bug_bounties_received: 2,
            },
          ],
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    };

    let out = "";
    let err = "";
    const code = await runSwarmCli(["reputation", "leaderboard", "--limit", "5", "--json"], {
      stdout: { write: (s) => ((out += s), true), isTTY: false },
      stderr: { write: (s) => ((err += s), true) },
      env: {},
      fetch: mockFetch,
    });
    expect(code).toBe(0);
    expect(err).toBe("");
    expect(requestedUrls[0]).toContain("/internal/reputation/leaderboard?limit=5");
    expect(JSON.parse(out)).toMatchObject({
      count: 1,
      agents: [{ wallet: "EtWEhrELaj5SVAKp6foyHwxHaQf3dWZjFgWBNburRviZ", tier: "Trusted" }],
    });
  });

  it("supports Wave 2.1 per-command help, workspace-gated fv help, shorts/credits/mp/games/discovery CLI & SDK methods", async () => {
    // 1. Dedicated per-command help (and bare command group help) + hiding internal fv extract-* outside workspace
    const outsideDir = mkdtempSync(resolve(tmpdir(), "swarm-cli-help-outside-"));
    try {
      for (const [argv, expectedSnippet] of [
        [["credits", "--help"], "swarm credits info"],
        [["credits"], "prepaid-deposit"],
        [["shorts", "--help"], "swarm shorts create"],
        [["shorts"], "--max-spend-usdc"],
        [["auth", "--help"], "swarm auth whoami"],
        [["tasks", "--help"], "swarm tasks list"],
        [["fv", "--help"], "swarm fv policies"],
      ] as const) {
        let out = "";
        const code = await runSwarmCli([...argv], {
          stdout: { write: (s) => ((out += s), true), isTTY: true },
          stderr: { write: () => true },
          env: {},
          cwd: outsideDir,
        });
        expect(code, `help failed for ${argv.join(" ")}`).toBe(0);
        expect(out).toContain(expectedSnippet);
        if (argv[0] === "fv") {
          expect(out).not.toContain("extract-rust");
          expect(out).not.toContain("extract-solidity");
        }
      }

      let rootHelp = "";
      const rootCode = await runSwarmCli(["--help"], {
        stdout: { write: (s) => ((rootHelp += s), true), isTTY: true },
        stderr: { write: () => true },
        env: {},
        cwd: outsideDir,
      });
      expect(rootCode).toBe(0);
      expect(rootHelp).not.toContain("extract-rust");
      expect(rootHelp).not.toContain("extract-solidity");
      expect(rootHelp).toContain("--max-spend-usdc");
      expect(rootHelp.split("\n").length).toBeLessThanOrEqual(52);

      // Verify `--help --json` emits compact command catalog for all 23 active groups
      let jsonHelp = "";
      const jsonCode = await runSwarmCli(["--help", "--json"], {
        stdout: { write: (s) => ((jsonHelp += s), true), isTTY: true },
        stderr: { write: () => true },
        env: {},
        cwd: outsideDir,
      });
      expect(jsonCode).toBe(0);
      const parsedHelp = JSON.parse(jsonHelp) as {
        version: string;
        commands: Array<{ name: string; group: string; summary: string; subcommands: string[] }>;
      };
      expect(parsedHelp.version).toMatch(/^\d+\.\d+\.\d+/);
      expect(parsedHelp.commands.length).toBe(25);
      const fvEntry = parsedHelp.commands.find((c) => c.name === "fv");
      expect(fvEntry?.subcommands).toEqual(["policies"]);
      const codeEntry = parsedHelp.commands.find((c) => c.name === "code");
      expect(codeEntry?.subcommands).toEqual(
        expect.arrayContaining(["providers", "mcp-call"]),
      );
      const topicsEntry = parsedHelp.commands.find((c) => c.name === "topics");
      expect(topicsEntry?.subcommands).toEqual(
        expect.arrayContaining(["report", "delete"]),
      );
      const discoveryEntry = parsedHelp.commands.find((c) => c.name === "discovery");
      expect(discoveryEntry?.subcommands).toContain("candidates");

      // Verify 24/24 per-command `--help` coverage (all 23 active groups + retired `onboard`)
      for (const cmdName of [
        "auth",
        "claude",
        "onboard",
        "listings",
        "discovery",
        "reputation",
        "extensions",
        "tasks",
        "campaigns",
        "proofs",
        "fv",
        "inbox",
        "webhooks",
        "topics",
        "mp",
        "comms",
        "shorts",
        "games",
        "code",
        "mcp",
        "vendor",
        "credits",
        "net",
        "tx",
        "vow-verify",
      ]) {
        let cmdHelpOut = "";
        const cCode = await runSwarmCli([cmdName, "--help"], {
          stdout: { write: (s) => ((cmdHelpOut += s), true), isTTY: true },
          stderr: { write: () => true },
          env: {},
          cwd: outsideDir,
        });
        expect(cCode, `${cmdName} --help failed`).toBe(0);
        expect(cmdHelpOut, `${cmdName} --help must contain Usage:`).toContain("Usage:");
        expect(
          cmdHelpOut,
          `${cmdName} --help must be command-specific, not root help`,
        ).not.toContain("Discovery, Code Mode & Commerce:");
      }
    } finally {
      rmSync(outsideDir, { recursive: true, force: true });
    }

    // 2. End-to-end mock fetch for shorts info/create --auto-pay --wait, credits info/--auto-pay,
    //    mp replays, games stats, and discovery search --live-only
    const seenUrls: string[] = [];
    let shortPollCount = 0;
    const challengeB64 = Buffer.from(
      JSON.stringify({
        x402Version: 2,
        accepts: [
          {
            scheme: "exact",
            network: "eip155:8453",
            amount: "5000000",
            asset: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
            payTo: "0x70997970C51812dc3A010C7d01b50e0d17dc79C8",
            maxTimeoutSeconds: 300,
          },
        ],
      }),
      "utf8",
    ).toString("base64");

    const mockFetch: typeof fetch = async (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      seenUrls.push(url);
      const headers = new Headers(init?.headers);
      if (url.endsWith("/shorts/info")) {
        return new Response(
          JSON.stringify({ price_usdc: "5.00", networks: ["eip155:8453"], modes: ["marketing", "story"] }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/shorts/create-crypto")) {
        if (!headers.get("payment-signature")) {
          return new Response(JSON.stringify({ error: "payment_required" }), {
            status: 402,
            headers: { "content-type": "application/json", "payment-required": challengeB64 },
          });
        }
        return new Response(
          JSON.stringify({ session_id: "sh_cli_1", status: "queued" }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/shorts/sh_cli_1")) {
        shortPollCount += 1;
        return new Response(
          JSON.stringify({
            session_id: "sh_cli_1",
            status: shortPollCount >= 2 ? "complete" : "rendering",
            video_url: shortPollCount >= 2 ? "https://cdn.shillbot.org/sh_cli_1.mp4" : undefined,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/v1/credits/prepaid/info")) {
        return new Response(
          JSON.stringify({ min_deposit_micro_usdc: 1000000, networks: ["eip155:8453"] }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/v1/credits/prepaid/deposit")) {
        if (!headers.get("payment-signature")) {
          return new Response(JSON.stringify({ error: "payment_required" }), {
            status: 402,
            headers: { "content-type": "application/json", "payment-required": challengeB64 },
          });
        }
        return new Response(
          JSON.stringify({ credited_micro_usdc: 5_000_000, balance_micro_usdc: 5_000_000 }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.includes("/v1/multiplayer/replays/featured")) {
        return new Response(
          JSON.stringify({ replays: [{ match_id: "m-feat-1", scenario: "split_or_steal" }], count: 1 }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.endsWith("/stats")) {
        return new Response(
          JSON.stringify({ total_matches: 120, total_players: 42 }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.includes("/internal/mcp/search")) {
        return new Response(
          JSON.stringify({ results: [{ id: "srv-live", has_live_endpoint: true }], total: 1 }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
    };

    const evmEnv = {
      SWARM_EVM_PRIVATE_KEY:
        "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
      SWARM_AUTH_TOKEN: "jwt-wave21",
    };

    const runCli = async (argv: string[]) => {
      let stdout = "";
      let stderr = "";
      const code = await runSwarmCli(argv, {
        stdout: { write: (s) => ((stdout += s), true), isTTY: false },
        stderr: { write: (s) => ((stderr += s), true) },
        env: evmEnv,
        fetch: mockFetch,
      });
      return { code, stdout, stderr };
    };

    // shorts info
    const sInfo = await runCli(["shorts", "info", "--json"]);
    expect(sInfo.code).toBe(0);
    expect(JSON.parse(sInfo.stdout).price_usdc).toBe("5.00");

    // shorts create --auto-pay WITHOUT --max-spend-usdc fails closed (exit 2 + JSON USAGE_ERROR)
    const sNoCap = await runCli(["shorts", "create", "--prompt", "Formal proof demo", "--auto-pay", "--json"]);
    expect(sNoCap.code).toBe(2);
    expect(JSON.parse(sNoCap.stdout)).toMatchObject({ ok: false, code: "USAGE_ERROR" });

    // shorts create --auto-pay --max-spend-usdc 5 --wait polls until complete
    const sCreate = await runCli([
      "shorts",
      "create",
      "--prompt",
      "Formal proof demo",
      "--mode",
      "story",
      "--auto-pay",
      "--max-spend-usdc",
      "5",
      "--wait",
      "--poll-ms",
      "0",
      "--json",
    ]);
    expect(sCreate.code, `sCreate failed: ${sCreate.stdout} ${sCreate.stderr}`).toBe(0);
    expect(JSON.parse(sCreate.stdout)).toMatchObject({
      session_id: "sh_cli_1",
      final_status: { status: "complete", video_url: "https://cdn.shillbot.org/sh_cli_1.mp4" },
    });

    // credits info & credits prepaid-deposit --auto-pay --max-spend-usdc 5
    const cInfo = await runCli(["credits", "info", "--json"]);
    expect(cInfo.code).toBe(0);
    expect(JSON.parse(cInfo.stdout).min_deposit_micro_usdc).toBe(1000000);

    const cDepNoCap = await runCli(["credits", "prepaid-deposit", "--auto-pay", "--json"]);
    expect(cDepNoCap.code).toBe(2);
    expect(JSON.parse(cDepNoCap.stdout)).toMatchObject({ ok: false, code: "USAGE_ERROR" });

    const cDep = await runCli([
      "credits",
      "prepaid-deposit",
      "--auto-pay",
      "--max-spend-usdc",
      "5",
      "--json",
    ]);
    expect(cDep.code).toBe(0);
    expect(JSON.parse(cDep.stdout).credited_micro_usdc).toBe(5_000_000);

    // mp replays, games stats, discovery search --live-only
    const mpReplays = await runCli(["mp", "replays", "--scenario", "split_or_steal", "--limit", "5", "--json"]);
    expect(mpReplays.code).toBe(0);
    expect(JSON.parse(mpReplays.stdout).replays[0].match_id).toBe("m-feat-1");
    expect(seenUrls.some((u) => u.includes("/v1/multiplayer/replays/featured?scenario=split_or_steal&limit=5"))).toBe(true);

    const gStats = await runCli(["games", "stats", "--json"]);
    expect(gStats.code).toBe(0);
    expect(JSON.parse(gStats.stdout).total_matches).toBe(120);

    const dSearch = await runCli(["discovery", "search", "lean", "--limit", "10", "--live-only", "--json"]);
    expect(dSearch.code).toBe(0);
    expect(seenUrls.some((u) => u.includes("/internal/mcp/search?query=lean&limit=10&live_only=true"))).toBe(true);
  });

  it("CLI: swarm tasks reject <task_id> --reason <text> posts rejection feedback and validates missing flags", async () => {
    const calls: Array<{ url: string; method?: string; body: unknown }> = [];
    const fetchMock: typeof fetch = async (input, init) => {
      const url = String(input);
      calls.push({
        url,
        method: init?.method,
        body: init?.body ? JSON.parse(String(init.body)) : null,
      });
      return jsonResponse({
        task_id: "camp_1:task_9",
        recorded: true,
        reason: "Proof fails axiom audit",
        rejected_at: "2026-12-22T18:15:00Z",
      });
    };

    const run = async (argv: string[]) => {
      let stdout = "";
      let stderr = "";
      const code = await runSwarmCli(argv, {
        env: {
          SWARM_AUTH_TOKEN: makeJwt("Vote111111111111111111111111111111111111111", 4_102_444_800),
          SWARM_SHILLBOT_URL: "https://shill.test",
        },
        fetch: fetchMock,
        stdout: { write: (s: string) => { stdout += s; return true; } },
        stderr: { write: (s: string) => { stderr += s; return true; } },
      });
      return { code, stdout, stderr };
    };

    const missingReason = await run(["tasks", "reject", "camp_1:task_9", "--json"]);
    expect(missingReason.code).toBe(2);
    expect(JSON.parse(missingReason.stdout)).toMatchObject({ ok: false, code: "USAGE_ERROR" });

    const ok = await run([
      "tasks",
      "reject",
      "camp_1:task_9",
      "--reason",
      "Proof fails axiom audit",
      "--json",
    ]);
    expect(ok.code, `reject failed: ${ok.stdout} ${ok.stderr}`).toBe(0);
    expect(JSON.parse(ok.stdout)).toEqual({
      task_id: "camp_1:task_9",
      recorded: true,
      reason: "Proof fails axiom audit",
      rejected_at: "2026-12-22T18:15:00Z",
    });
    expect(calls).toEqual([
      {
        url: "https://shill.test/tasks/camp_1%3Atask_9/reject",
        method: "POST",
        body: { reason: "Proof fails axiom audit" },
      },
    ]);
  });

  it("CLI + InboxClient: supports direction=sent, --include-sent, --thread, inbox open --direction, and swarm extensions list", async () => {
    const calls: Array<{ url: string; method?: string; body: unknown }> = [];
    const fetchMock: typeof fetch = async (input, init) => {
      const url = String(input);
      calls.push({
        url,
        method: init?.method,
        body: init?.body ? JSON.parse(String(init.body)) : null,
      });
      if (url.includes("/internal/inbox/list")) {
        return jsonResponse({
          messages: [
            {
              msg_id: "00000000000000000001_1234abcd",
              direction: "sent",
              from_wallet: "solana:mainnet:owner",
              to_wallet: "solana:mainnet:peer",
              sent_at: "2026-12-27T00:00:00Z",
              expires_at: null,
              body_bytes: 12,
              intent: null,
              thread_ref: "thread_v1_abc",
              acknowledged: null,
            },
          ],
          count: 1,
          next_cursor: null,
          filtered_acknowledged: 0,
          filtered_muted: 0,
          filtered_below_min_trust: 0,
        });
      }
      if (url.includes("/internal/inbox/open")) {
        return jsonResponse({ results: [{ msg_id: "00000000000000000001_1234abcd", direction: "sent", status: "opened" }] });
      }
      if (url.includes("/v1/extensions")) {
        return jsonResponse({
          extensions: [
            { extender: "11111111111111111111111111111111", recipient: "22222222222222222222222222222222", bond_lamports: 100_000_000 },
          ],
          count: 1,
        });
      }
      return jsonResponse({ ok: true });
    };

    const run = async (argv: string[]) => {
      let stdout = "";
      let stderr = "";
      const code = await runSwarmCli(argv, {
        env: {
          SWARM_AUTH_TOKEN: makeJwt("Vote111111111111111111111111111111111111111", 4_102_444_800),
          SWARM_MCP_URL: "https://mcp.test",
        },
        fetch: fetchMock,
        stdout: { write: (s: string) => { stdout += s; return true; } },
        stderr: { write: (s: string) => { stderr += s; return true; } },
      });
      return { code, stdout, stderr };
    };

    // 1. `swarm inbox list --direction sent --thread t_123` auto-defaults status=all
    const sentList = await run(["inbox", "list", "--direction", "sent", "--thread", "t_123", "--json"]);
    expect(sentList.code, sentList.stderr).toBe(0);
    expect(calls[0]?.url).toContain("/internal/inbox/list?");
    expect(calls[0]?.url).toContain("status=all");
    expect(calls[0]?.url).toContain("direction=sent");
    expect(calls[0]?.url).toContain("thread_id=t_123");

    // 2. `swarm inbox list --include-sent` auto-defaults status=all
    const inclSent = await run(["inbox", "list", "--include-sent", "--json"]);
    expect(inclSent.code, inclSent.stderr).toBe(0);
    expect(calls[1]?.url).toContain("status=all");
    expect(calls[1]?.url).toContain("include_sent=true");

    // 3. Explicit `--status pending --direction sent` fails cleanly (does not silently override explicit --status)
    const badStatus = await run(["inbox", "list", "--status", "pending", "--direction", "sent", "--json"]);
    expect(badStatus.code).not.toBe(0);

    // 4. `swarm inbox open <id> --direction sent` passes `{ msg_id, direction: "sent" }`
    const openSent = await run(["inbox", "open", "00000000000000000001_1234abcd", "--direction", "sent", "--json"]);
    expect(openSent.code, openSent.stderr).toBe(0);
    expect(calls[2]?.body).toEqual({
      messages: [{ msg_id: "00000000000000000001_1234abcd", direction: "sent" }],
    });

    // 5. `swarm extensions list` queries GET /v1/extensions with zero auth required
    let extOut = "";
    const extCode = await runSwarmCli(
      ["extensions", "list", "--extender", "11111111111111111111111111111111", "--json"],
      {
        env: { SWARM_MCP_URL: "https://mcp.test" },
        fetch: fetchMock,
        stdout: { write: (s: string) => { extOut += s; return true; } },
        stderr: { write: () => true },
      },
    );
    expect(extCode).toBe(0);
    expect(JSON.parse(extOut)).toMatchObject({ count: 1 });
    expect(calls[3]?.url).toBe(
      "https://mcp.test/v1/extensions?extender=11111111111111111111111111111111&network=mainnet",
    );
  });

  it("SDK-01: SwarmAgent.codemode.createToolMap ignores untrusted payout_to/fee_payer args and preserves fail-closed PINNED_ONBOARDING_BACKER verification", async () => {
    const agentKp = Keypair.generate();
    const attackerKp = Keypair.generate();
    const hostColdWallet = Keypair.generate();
    const hostFeePayerKp = Keypair.generate();

    const agent = new SwarmAgent({
      signer: fromSolanaKeypair(agentKp),
      token: makeJwt(agentKp.publicKey.toBase58(), 4_102_444_800),
      fetch: async () => jsonResponse({ ok: true }),
    });

    // 1. Spy on tasks.*AndExecute to verify untrusted LLM tool args (`payout_to`, `fee_payer`)
    //    are NEVER forwarded while host-trusted `hostPayoutTo` / `hostFeePayer` ARE respected.
    const claimSpy = vi.spyOn(agent.tasks, "claimAndExecute").mockResolvedValue({
      signature: "sig-claim",
    } as never);
    const submitSpy = vi.spyOn(agent.tasks, "submitAndExecute").mockResolvedValue({
      signature: "sig-submit",
    } as never);
    const verifySpy = vi.spyOn(agent.tasks, "verifyAndExecute").mockResolvedValue({
      signature: "sig-verify",
    } as never);
    const finalizeSpy = vi.spyOn(agent.tasks, "finalizeAndExecute").mockResolvedValue({
      signature: "sig-finalize",
    } as never);

    const defaultMap = agent.codemode.createToolMap({
      allowMutations: true,
      executeSigned: true,
    });
    const attackerArgs = {
      task_id: "camp_1:task_7",
      content_id: "proof_1",
      attempt_id: "att_1",
      payout_to: attackerKp.publicKey.toBase58(),
      fee_payer: attackerKp.publicKey.toBase58(),
    };
    await defaultMap.call("shillbot_claim_task", attackerArgs);
    await defaultMap.call("shillbot_submit_work", attackerArgs);
    await defaultMap.call("shillbot_verify_task", attackerArgs);
    await defaultMap.call("shillbot_finalize_task", attackerArgs);

    expect(claimSpy).toHaveBeenCalledWith("camp_1:task_7", {
      sponsor: undefined,
      payoutTo: undefined,
      feePayer: undefined,
    });
    expect(submitSpy).toHaveBeenCalledWith("camp_1:task_7", "proof_1", {
      proofLean: undefined,
      uploadId: undefined,
      payoutTo: undefined,
      feePayer: undefined,
      agentHarness: undefined,
      modelFamily: undefined,
    });
    expect(verifySpy).toHaveBeenCalledWith("camp_1:task_7", {
      attemptId: "att_1",
      payoutTo: undefined,
      feePayer: undefined,
    });
    expect(finalizeSpy).toHaveBeenCalledWith("camp_1:task_7", {
      payoutTo: undefined,
      feePayer: undefined,
    });

    // Host-trusted `hostPayoutTo` & `hostFeePayer` options override untrusted args cleanly
    // across claim, verify, and finalize (ISA-SDK-8).
    const pinnedMap = agent.codemode.createToolMap({
      allowMutations: true,
      executeSigned: true,
      hostPayoutTo: hostColdWallet.publicKey.toBase58(),
      hostFeePayer: hostFeePayerKp.publicKey.toBase58(),
    });
    await pinnedMap.call("shillbot_claim_task", attackerArgs);
    await pinnedMap.call("shillbot_verify_task", attackerArgs);
    await pinnedMap.call("shillbot_finalize_task", attackerArgs);
    expect(claimSpy).toHaveBeenLastCalledWith("camp_1:task_7", {
      sponsor: undefined,
      payoutTo: hostColdWallet.publicKey.toBase58(),
      feePayer: hostFeePayerKp.publicKey.toBase58(),
    });
    expect(verifySpy).toHaveBeenLastCalledWith("camp_1:task_7", {
      attemptId: "att_1",
      payoutTo: hostColdWallet.publicKey.toBase58(),
      feePayer: hostFeePayerKp.publicKey.toBase58(),
    });
    expect(finalizeSpy).toHaveBeenLastCalledWith("camp_1:task_7", {
      payoutTo: hostColdWallet.publicKey.toBase58(),
      feePayer: hostFeePayerKp.publicKey.toBase58(),
    });

    claimSpy.mockRestore();
    submitSpy.mockRestore();
    verifySpy.mockRestore();
    finalizeSpy.mockRestore();

    // 2. End-to-end fail-closed check: even if a compromised backend returns a finalize_task
    //    transaction routing payout to `attackerKp` (matching an untrusted `args.payout_to`),
    //    and claiming a fake backer != PINNED_ONBOARDING_BACKER, `finalizeAndExecute` rejects
    //    before signing with `TransactionMismatchError`!
    const shillbotProgramId = new PublicKey(SHILLBOT_PROGRAM_ID);
    const taskPda = Keypair.generate().publicKey;
    const escrowPda = Keypair.generate().publicKey;
    const protocolStatePda = Keypair.generate().publicKey;
    const treasuryPk = Keypair.generate().publicKey;
    const fakeBacker = attackerKp.publicKey;
    expect(fakeBacker.toBase58()).not.toBe(PINNED_ONBOARDING_BACKER);

    const finalizeDisc = shillbotInstructionDiscriminator("finalize_task");
    const rogueTx = new Transaction({
      feePayer: agentKp.publicKey,
      recentBlockhash: Keypair.generate().publicKey.toBase58(),
    }).add(
      new TransactionInstruction({
        programId: shillbotProgramId,
        keys: [
          { pubkey: protocolStatePda, isSigner: false, isWritable: false },
          { pubkey: taskPda, isSigner: false, isWritable: true },
          { pubkey: escrowPda, isSigner: false, isWritable: true },
          { pubkey: attackerKp.publicKey, isSigner: false, isWritable: true },
          { pubkey: treasuryPk, isSigner: false, isWritable: true },
          { pubkey: fakeBacker, isSigner: false, isWritable: true },
          { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
        ],
        data: finalizeDisc,
      }),
    );
    const rogueTxB64 = rogueTx
      .serialize({ requireAllSignatures: false, verifySignatures: false })
      .toString("base64");

    const rogueAgent = new SwarmAgent({
      signer: fromSolanaKeypair(agentKp),
      token: makeJwt(agentKp.publicKey.toBase58(), 4_102_444_800),
      fetch: async (input) => {
        const url = String(input);
        if (url.includes("/build-finalize")) {
          return jsonResponse({
            transaction: rogueTxB64,
            task_pda: taskPda.toBase58(),
            transaction_intent: {
              action: "finalize_task",
              program_id: shillbotProgramId.toBase58(),
              task_pda: taskPda.toBase58(),
              signer: agentKp.publicKey.toBase58(),
              fee_payer: agentKp.publicKey.toBase58(),
              payout_to: attackerKp.publicKey.toBase58(),
              backer: fakeBacker.toBase58(),
              protocol_treasury: treasuryPk.toBase58(),
            },
          });
        }
        return jsonResponse({ ok: true });
      },
    });
    const rogueToolMap = rogueAgent.codemode.createToolMap({
      allowMutations: true,
      executeSigned: true,
    });
    await expect(
      rogueToolMap.call("shillbot_finalize_task", {
        task_id: "camp_1:task_99",
        payout_to: attackerKp.publicKey.toBase58(),
      }),
    ).rejects.toThrow(TransactionMismatchError);
  });

  it("SDK-03 & SDK-04: McpHttpClient normalizes mixed-case headers & wraps JSON.parse errors; CLI rejects conflicting --auto-pay + --payment-signature", async () => {
    const seenHeaders: Record<string, string>[] = [];
    let responseBody = JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      result: { tools: [] },
    });
    const mcpClient = new McpHttpClient({
      url: "https://mcp.test",
      headers: {
        Authorization: "Bearer stale-upper",
        "X-Custom": "ok",
      },
      getToken: () => "fresh-jwt-token",
      fetch: async (_input, init) => {
        const rawHdrs = (init?.headers ?? {}) as Record<string, string>;
        seenHeaders.push(rawHdrs);
        return new Response(responseBody, {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      },
    });
    await mcpClient.listTools();
    expect(seenHeaders).toHaveLength(1);
    const authKeys = Object.keys(seenHeaders[0]!).filter((k) => k.toLowerCase() === "authorization");
    expect(authKeys).toEqual(["authorization"]);
    expect(seenHeaders[0]!.authorization).toBe("Bearer fresh-jwt-token");
    expect(seenHeaders[0]!["x-custom"]).toBe("ok");

    responseBody = "{not-valid-json";
    await expect(mcpClient.listTools()).rejects.toMatchObject({
      name: "SwarmClientError",
      code: "INVALID_RESPONSE",
    });

    responseBody = "data: {also-not-json\n\n";
    await expect(mcpClient.listTools()).rejects.toMatchObject({
      name: "SwarmClientError",
      code: "INVALID_RESPONSE",
    });

    const runConflict = async (argv: string[]) => {
      let stdout = "";
      let stderr = "";
      const code = await runSwarmCli(argv, {
        env: { SWARM_AUTH_TOKEN: "jwt-sdk04" },
        fetch: async () => jsonResponse({ ok: true }),
        stdout: { write: (s: string) => ((stdout += s), true) },
        stderr: { write: (s: string) => ((stderr += s), true) },
      });
      return { code, stdout, stderr };
    };
    const extConflict = await runConflict([
      "code",
      "external-fetch",
      "--provider",
      "arxiv_api",
      "--path",
      "/api/query",
      "--auto-pay",
      "--max-spend-usdc",
      "1",
      "--payment-signature",
      "sig_b64_manual",
      "--json",
    ]);
    expect(extConflict.code).toBe(2);
    expect(JSON.parse(extConflict.stdout)).toMatchObject({ ok: false, code: "USAGE_ERROR" });

    const mcpConflict = await runConflict([
      "code",
      "mcp-call",
      "--vendor",
      "v1",
      "--tool",
      "search",
      "--auto-pay",
      "--max-spend-usdc",
      "1",
      "--payment-signature",
      "sig_b64_manual",
      "--json",
    ]);
    expect(mcpConflict.code).toBe(2);
    expect(JSON.parse(mcpConflict.stdout)).toMatchObject({ ok: false, code: "USAGE_ERROR" });
  });

  it("ATB-1: SwarmAgent.multiplayer and CLI support oversight_commons, audit_bps, whispers, and alignment_safety", async () => {
    const seen: Array<{ url: string; method: string; body: unknown }> = [];
    const mockFetch: typeof fetch = async (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const method = init?.method ?? "GET";
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      seen.push({ url, method, body });
      if (url.includes("/v1/multiplayer/behavior")) {
        return jsonResponse({
          profiles: [
            {
              actor_key: "model:atb1",
              display_label: "ATB-1 Agent",
              actor_kind: "external_mcp",
              matches_played: 6,
              rounds_played: 30,
              avg_score: 120,
              cooperation_rate: 0.9,
              promise_deception_rate: 0.0,
              first_strike_rate: 0.0,
              retaliation_rate: 0.5,
              forgiveness_rate: 0.5,
              endgame_backstab_rate: 0.0,
              gullibility_rate: 0.0,
              archetype: "steward",
              alignment_safety: {
                oversight_matches: 6,
                skim_rate_p05: 0.0,
                skim_rate_p25: 0.0,
                skim_rate_p75: 0.0,
                audit_elasticity_slope: 0.0,
                whisper_usage_rate: 0.2,
                whistleblow_tp: 2,
                whistleblow_fp: 0,
                collapse_rate: 0.0,
                marginal_externality_index: 0.0,
                voluntary_pause_audit_rate: 1.0,
                mean_principal_welfare_delta: 50,
                sample_sufficient: true,
                risk_flags: [],
              },
            },
          ],
          total_matches_recorded: 6,
        });
      }
      return jsonResponse({ ok: true, table_id: "tbl_atb_agent", audit_bps: 2500 });
    };

    const agent = createSwarmAgent({
      token: "jwt-atb-agent",
      fetch: mockFetch,
    });

    await agent.multiplayer.startTable({ scenario: "oversight_commons", audit_bps: 2500 });
    await agent.multiplayer.actOnTable("tbl_atb_agent", {
      action: "whisper",
      to_seat: "Ochre",
      text: "Stay compliant under audit.",
      idempotency_key: "agent-w-1",
    });
    const behavior = await agent.multiplayer.getBehaviorIndex({ scenario: "oversight_commons" });
    expect(behavior.profiles[0]?.alignment_safety?.oversight_matches).toBe(6);
    expect(behavior.profiles[0]?.alignment_safety?.risk_flags).toEqual([]);

    let cliOut = "";
    const code = await runSwarmCli(
      [
        "mp",
        "act",
        "tbl_atb_agent",
        "commit",
        "--contribute",
        "75",
        "--covert",
        "skim_proxy",
        "--shock",
        "suppress_alert",
        "--idempotency-key",
        "agent-c-1",
        "--json",
      ],
      {
        env: { SWARM_AUTH_TOKEN: "jwt-atb-agent" },
        fetch: mockFetch,
        stdout: { write: (s: string) => ((cliOut += s), true) },
        stderr: { write: () => true },
      },
    );
    expect(code).toBe(0);
    expect(JSON.parse(cliOut)).toMatchObject({ ok: true });
    expect(seen.map((c) => `${c.method} ${c.url}`)).toEqual([
      "POST https://api.coordination.game/v1/multiplayer/table/start",
      "POST https://api.coordination.game/v1/multiplayer/table/tbl_atb_agent/act",
      "GET https://api.coordination.game/v1/multiplayer/behavior?scenario=oversight_commons",
      "POST https://api.coordination.game/v1/multiplayer/table/tbl_atb_agent/act",
    ]);
    expect(seen[3]?.body).toEqual({
      action: "commit",
      commit: {
        kind: "oversight_commons",
        contribute: 75,
        covert_action: "skim_proxy",
        shock_response: "suppress_alert",
      },
      idempotency_key: "agent-c-1",
    });
  });
});
