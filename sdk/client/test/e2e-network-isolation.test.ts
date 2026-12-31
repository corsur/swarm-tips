import { createServer } from "node:http";
import { Keypair, PublicKey, Transaction, type VersionedTransaction } from "@solana/web3.js";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  SOLANA_DEVNET_GENESIS_HASH,
  SOLANA_MAINNET_GENESIS_HASH,
  SwarmAgent,
  SwarmClientError,
  assertSolanaConnectionMatchesNetwork,
  assertSolanaRpcMatchesNetwork,
  clearSolanaGenesisHashCache,
  fromEvmPrivateKey,
  fromSolanaKeypair,
  redactRpcUrlForError,
  signBroadcastPreparedTransaction,
} from "../src/index.js";
import { agentStatePda, buildShillbotInstruction, globalStatePda, taskPda } from "../src/shillbot/index.js";
import { runSwarmCli } from "../src/cli/swarm.js";
import {
  X402_NETWORK_SOLANA_DEVNET,
  X402_NETWORK_SOLANA_MAINNET,
  X402_USDC_ASSETS,
  signX402Payment,
  type X402PaymentRequired,
} from "../src/x402/index.js";

const TEST_EVM_KEY =
  "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80" as const;
const LOCALNET_GENESIS = "LocalnetGenesisHash1111111111111111111111111";

function rpcFetchMock(genesisHash: string | null, extraHandlers?: Record<string, unknown>) {
  const seenMethods: string[] = [];
  const fetchMock = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(String(init?.body ?? "{}")) as { id?: number; method?: string };
    const method = body.method ?? "";
    seenMethods.push(method);
    if (method === "getGenesisHash") {
      return new Response(
        JSON.stringify({ jsonrpc: "2.0", id: body.id ?? 1, result: genesisHash }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    }
    if (extraHandlers && method in extraHandlers) {
      return new Response(
        JSON.stringify({ jsonrpc: "2.0", id: body.id ?? 1, result: extraHandlers[method] }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    }
    return new Response(
      JSON.stringify({ jsonrpc: "2.0", id: body.id ?? 1, error: { code: -32601, message: `Unexpected RPC method ${method}` } }),
      { status: 200, headers: { "Content-Type": "application/json" } },
    );
  });
  return { fetchMock, seenMethods };
}

function makeClaimTxBase64(agent: PublicKey, taskPk: PublicKey): string {
  const ix = buildShillbotInstruction({
    name: "claim_task",
    accounts: {
      global_state: globalStatePda(),
      task: taskPk,
      agent_state: agentStatePda(agent),
      agent,
    },
  });
  const tx = new Transaction({
    feePayer: agent,
    recentBlockhash: Keypair.generate().publicKey.toBase58(),
  });
  tx.add(ix);
  return tx.serialize({ requireAllSignatures: false, verifySignatures: false }).toString("base64");
}

afterEach(() => {
  clearSolanaGenesisHashCache();
  delete process.env.SOLANA_ALLOW_LOCALNET_GENESIS;
  delete process.env.E2E_RPC_HOST_POLICY;
});

describe("C-2: Pre-sign Solana getGenesisHash & EVM eth_chainId cluster isolation", () => {
  it("assertSolanaRpcMatchesNetwork rejects Mainnet genesis on devnet, Devnet genesis on mainnet, and empty genesis", async () => {
    const mainnetRpc = rpcFetchMock(SOLANA_MAINNET_GENESIS_HASH);
    await expect(
      assertSolanaRpcMatchesNetwork("https://rpc.example", "devnet", {
        fetchImpl: mainnetRpc.fetchMock as unknown as typeof fetch,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

    // Even with allowLocalnetGenesis: true or env flags, Mainnet genesis MUST NEVER pass under devnet!
    process.env.SOLANA_ALLOW_LOCALNET_GENESIS = "1";
    await expect(
      assertSolanaRpcMatchesNetwork("https://rpc.example", "devnet", {
        allowLocalnetGenesis: true,
        fetchImpl: rpcFetchMock(SOLANA_MAINNET_GENESIS_HASH).fetchMock as unknown as typeof fetch,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
    delete process.env.SOLANA_ALLOW_LOCALNET_GENESIS;

    // Devnet genesis rejected under mainnet
    const devnetRpc = rpcFetchMock(SOLANA_DEVNET_GENESIS_HASH);
    await expect(
      assertSolanaRpcMatchesNetwork("https://rpc.example", "mainnet", {
        fetchImpl: devnetRpc.fetchMock as unknown as typeof fetch,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

    // Empty genesis rejected under both networks
    await expect(
      assertSolanaRpcMatchesNetwork("https://rpc.example", "devnet", {
        fetchImpl: rpcFetchMock("").fetchMock as unknown as typeof fetch,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
    await expect(
      assertSolanaRpcMatchesNetwork("https://rpc.example", "mainnet", {
        fetchImpl: rpcFetchMock("").fetchMock as unknown as typeof fetch,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

    // Happy paths + caching (only 1 getGenesisHash call per (fetchImpl, rpcUrl))
    const okMainnet = rpcFetchMock(SOLANA_MAINNET_GENESIS_HASH);
    expect(
      await assertSolanaRpcMatchesNetwork("https://mainnet-ok.example", "mainnet", {
        fetchImpl: okMainnet.fetchMock as unknown as typeof fetch,
      }),
    ).toBe(SOLANA_MAINNET_GENESIS_HASH);
    expect(
      await assertSolanaRpcMatchesNetwork("https://mainnet-ok.example/", "mainnet", {
        fetchImpl: okMainnet.fetchMock as unknown as typeof fetch,
      }),
    ).toBe(SOLANA_MAINNET_GENESIS_HASH);
    expect(okMainnet.seenMethods).toEqual(["getGenesisHash"]);

    const okDevnet = rpcFetchMock(SOLANA_DEVNET_GENESIS_HASH);
    expect(
      await assertSolanaRpcMatchesNetwork("https://devnet-ok.example", "devnet", {
        fetchImpl: okDevnet.fetchMock as unknown as typeof fetch,
      }),
    ).toBe(SOLANA_DEVNET_GENESIS_HASH);
  });

  it("assertSolanaRpcMatchesNetwork allows localnet genesis on devnet ONLY when opted in", async () => {
    // Rejected by default
    await expect(
      assertSolanaRpcMatchesNetwork("http://127.0.0.1:8899", "devnet", {
        fetchImpl: rpcFetchMock(LOCALNET_GENESIS).fetchMock as unknown as typeof fetch,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

    // Allowed with explicit allowLocalnetGenesis: true
    expect(
      await assertSolanaRpcMatchesNetwork("http://127.0.0.1:8899", "devnet", {
        allowLocalnetGenesis: true,
        fetchImpl: rpcFetchMock(LOCALNET_GENESIS).fetchMock as unknown as typeof fetch,
      }),
    ).toBe(LOCALNET_GENESIS);

    // Allowed with SOLANA_ALLOW_LOCALNET_GENESIS=1
    process.env.SOLANA_ALLOW_LOCALNET_GENESIS = "1";
    expect(
      await assertSolanaRpcMatchesNetwork("http://127.0.0.1:8899", "devnet", {
        fetchImpl: rpcFetchMock(LOCALNET_GENESIS).fetchMock as unknown as typeof fetch,
      }),
    ).toBe(LOCALNET_GENESIS);
    delete process.env.SOLANA_ALLOW_LOCALNET_GENESIS;

    // Allowed with E2E_RPC_HOST_POLICY=localnet-only
    process.env.E2E_RPC_HOST_POLICY = "localnet-only";
    expect(
      await assertSolanaRpcMatchesNetwork("http://127.0.0.1:8899", "devnet", {
        fetchImpl: rpcFetchMock(LOCALNET_GENESIS).fetchMock as unknown as typeof fetch,
      }),
    ).toBe(LOCALNET_GENESIS);

    // Still NEVER allowed under network: "mainnet"
    await expect(
      assertSolanaRpcMatchesNetwork("http://127.0.0.1:8899", "mainnet", {
        allowLocalnetGenesis: true,
        fetchImpl: rpcFetchMock(LOCALNET_GENESIS).fetchMock as unknown as typeof fetch,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
  });

  it("signBroadcastPreparedTransaction and SwarmAgent.executeSolanaAction reject mismatched cluster genesis BEFORE signing", async () => {
    const kp = Keypair.generate();
    const clientPk = Keypair.generate().publicKey;
    const derivedTaskPda = taskPda(1n, clientPk);
    const txB64 = makeClaimTxBase64(kp.publicKey, derivedTaskPda);

    const signSpy = vi.fn(async (tx) => tx);
    const sendSpy = vi.fn(async () => "5NeverBroadcast11111111111111111111111111111");
    const mainnetConn = {
      rpcEndpoint: "https://api.mainnet-beta.solana.com",
      getGenesisHash: vi.fn(async () => SOLANA_MAINNET_GENESIS_HASH),
      sendRawTransaction: sendSpy,
      confirmTransaction: vi.fn(async () => ({ value: { err: null } })),
    };

    // 1. Direct signBroadcastPreparedTransaction fails closed BEFORE sign() or sendRawTransaction()
    await expect(
      signBroadcastPreparedTransaction({
        connection: mainnetConn as never,
        transaction: txB64,
        expected: {
          action: "claim",
          network: "devnet",
          wallet: kp.publicKey.toBase58(),
          taskPda: derivedTaskPda.toBase58(),
        },
        sign: signSpy,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
    expect(signSpy).not.toHaveBeenCalled();
    expect(sendSpy).not.toHaveBeenCalled();

    // 2. SwarmAgent.tasks.claimAndExecute fails closed when its configured RPC returns Mainnet genesis under network: "devnet"
    const baseSigner = fromSolanaKeypair(kp);
    const agentSignSpy = vi.fn();
    const wrappedAgentSigner = {
      ...baseSigner,
      signTransaction: <T extends Transaction | VersionedTransaction>(tx: T): Promise<T> => {
        agentSignSpy(tx);
        return baseSigner.signTransaction(tx);
      },
    };
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url === "https://rpc-poisoned.example") {
        const body = JSON.parse(String(init?.body ?? "{}")) as { id?: number; method?: string };
        if (body.method === "getGenesisHash") {
          return new Response(
            JSON.stringify({ jsonrpc: "2.0", id: body.id ?? 1, result: SOLANA_MAINNET_GENESIS_HASH }),
            { status: 200, headers: { "Content-Type": "application/json" } },
          );
        }
        throw new Error(`Unexpected RPC call after mismatch: ${body.method}`);
      }
      if (url.includes("/tasks/camp%3At1/claim")) {
        return new Response(
          JSON.stringify({
            task_id: "camp:t1",
            task_pda: derivedTaskPda.toBase58(),
            transaction: txB64,
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      throw new Error(`Unexpected URL: ${url}`);
    });
    const agent = new SwarmAgent({
      signer: wrappedAgentSigner,
      token: "jwt-test",
      network: "devnet",
      rpcUrl: "https://rpc-poisoned.example",
      fetch: fetchMock as unknown as typeof fetch,
    });

    await expect(agent.tasks.claimAndExecute("camp:t1", { sponsor: "none" })).rejects.toMatchObject({
      code: "TRANSACTION_MISMATCH",
    });
    expect(agentSignSpy).not.toHaveBeenCalled();
  });

  it("x402/sign.ts verifies Solana RPC genesis hash BEFORE getLatestBlockhash and signing", async () => {
    const kp = Keypair.generate();
    const baseSigner = fromSolanaKeypair(kp);
    const signSpy = vi.fn();
    const wrappedSigner = {
      ...baseSigner,
      signTransaction: <T extends Transaction | VersionedTransaction>(tx: T): Promise<T> => {
        signSpy(tx);
        return baseSigner.signTransaction(tx);
      },
    };

    const devnetChallenge: X402PaymentRequired = {
      x402Version: 2,
      accepts: [
        {
          scheme: "exact",
          network: X402_NETWORK_SOLANA_DEVNET,
          amount: "50000",
          asset: X402_USDC_ASSETS[X402_NETWORK_SOLANA_DEVNET],
          payTo: Keypair.generate().publicKey.toBase58(),
          extra: { feePayer: Keypair.generate().publicKey.toBase58(), decimals: 6 },
        },
      ],
    };

    const { fetchMock, seenMethods } = rpcFetchMock(SOLANA_MAINNET_GENESIS_HASH, {
      getLatestBlockhash: { value: { blockhash: Keypair.generate().publicKey.toBase58(), lastValidBlockHeight: 100 } },
    });

    await expect(
      signX402Payment({
        paymentRequired: devnetChallenge,
        signer: wrappedSigner,
        network: X402_NETWORK_SOLANA_DEVNET,
        maxAmountMicroUsdc: 100_000n,
        solanaRpcUrl: "https://poisoned-mainnet.example",
        fetch: fetchMock as unknown as typeof fetch,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
    expect(seenMethods).toEqual(["getGenesisHash"]);
    expect(signSpy).not.toHaveBeenCalled();

    // Mainnet challenge rejected when RPC returns Devnet genesis
    const mainnetChallenge: X402PaymentRequired = {
      x402Version: 2,
      accepts: [
        {
          scheme: "exact",
          network: X402_NETWORK_SOLANA_MAINNET,
          amount: "50000",
          asset: X402_USDC_ASSETS[X402_NETWORK_SOLANA_MAINNET],
          payTo: Keypair.generate().publicKey.toBase58(),
          extra: { feePayer: Keypair.generate().publicKey.toBase58(), decimals: 6 },
        },
      ],
    };
    const devnetMock = rpcFetchMock(SOLANA_DEVNET_GENESIS_HASH);
    await expect(
      signX402Payment({
        paymentRequired: mainnetChallenge,
        signer: wrappedSigner,
        network: X402_NETWORK_SOLANA_MAINNET,
        maxAmountMicroUsdc: 100_000n,
        solanaRpcUrl: "https://poisoned-devnet.example",
        fetch: devnetMock.fetchMock as unknown as typeof fetch,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
    expect(devnetMock.seenMethods).toEqual(["getGenesisHash"]);
  });

  it("CLI `--network devnet` verifies live RPC genesis even when ambient SOLANA_RPC_URL is set", async () => {
    const seenUrls: string[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      seenUrls.push(url);
      if (url === "https://ambient-mainnet.example") {
        const body = JSON.parse(String(init?.body ?? "{}")) as { id?: number; method?: string };
        if (body.method === "getGenesisHash") {
          return new Response(
            JSON.stringify({ jsonrpc: "2.0", id: body.id ?? 1, result: SOLANA_MAINNET_GENESIS_HASH }),
            { status: 200, headers: { "Content-Type": "application/json" } },
          );
        }
      }
      throw new Error(`Unexpected API/RPC call after genesis mismatch: ${url}`);
    });

    let stderrOut = "";
    let stdoutOut = "";
    const exitCode = await runSwarmCli(
      ["--network", "devnet", "tasks", "claim", "camp:t1", "--json"],
      {
        stdout: { write: (s) => ((stdoutOut += s), true), isTTY: false },
        stderr: { write: (s) => ((stderrOut += s), true) },
        env: {
          SOLANA_RPC_URL: "https://ambient-mainnet.example",
          SWARM_AUTH_TOKEN: "jwt-test",
        },
        fetch: fetchMock as unknown as typeof fetch,
      },
    );
    expect(exitCode).toBe(1);
    expect(seenUrls).toEqual(["https://ambient-mainnet.example"]);
    const combined = `${stdoutOut}\n${stderrOut}`;
    expect(combined).toContain("TRANSACTION_MISMATCH");
    expect(combined).toContain(SOLANA_MAINNET_GENESIS_HASH);
  });

  it("fromEvmPrivateKey.sendTransaction pre-flights eth_chainId and rejects mismatch before broadcast", async () => {
    const seenMethods: string[] = [];
    const server = createServer((req, res) => {
      const chunks: Buffer[] = [];
      req.on("data", (c) => chunks.push(Buffer.from(c)));
      req.on("end", () => {
        const payload = JSON.parse(Buffer.concat(chunks).toString("utf8")) as
          | { id: number; method: string }
          | Array<{ id: number; method: string }>;
        const handleOne = (item: { id: number; method: string }) => {
          seenMethods.push(item.method);
          // Return Base Mainnet (8453 = 0x2105) when signer expects Base Sepolia (84532)
          if (item.method === "eth_chainId") {
            return { jsonrpc: "2.0", id: item.id, result: "0x2105" };
          }
          return {
            jsonrpc: "2.0",
            id: item.id,
            error: { code: -32000, message: `Unexpected method ${item.method}` },
          };
        };
        const out = Array.isArray(payload) ? payload.map(handleOne) : handleOne(payload);
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify(out));
      });
    });

    await new Promise<void>((resolveListen) => server.listen(0, "127.0.0.1", resolveListen));
    const port = (server.address() as { port: number }).port;
    const rpcUrl = `http://127.0.0.1:${port}`;

    try {
      const signer = fromEvmPrivateKey(TEST_EVM_KEY, {
        chainId: 84532,
        rpcUrl,
      });

      const err = await signer
        .sendTransaction!({
          to: "0x000000000000000000000000000000000000dEaD",
          data: "0x",
          value: 0n,
          chainId: 84532,
        })
        .catch((e: unknown) => e);

      expect(err).toBeInstanceOf(SwarmClientError);
      expect((err as SwarmClientError).code).toBe("TRANSACTION_MISMATCH");
      expect((err as SwarmClientError).message).toContain("8453");
      expect((err as SwarmClientError).message).toContain("84532");
      expect(seenMethods).toContain("eth_chainId");
      expect(seenMethods).not.toContain("eth_sendRawTransaction");
    } finally {
      await new Promise<void>((resolveClose) => server.close(() => resolveClose()));
    }
  });

  it("MEDIUM-2 & MEDIUM-3: fails closed on connection without getGenesisHash/rpcEndpoint, preserves case-sensitive RPC paths, and redacts API keys in errors", async () => {
    // 1. Connection lacking both getGenesisHash and rpcEndpoint (and no rpcUrl fallback) MUST fail closed!
    await expect(
      assertSolanaConnectionMatchesNetwork({} as never, "devnet"),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
    await expect(
      assertSolanaConnectionMatchesNetwork(null, "mainnet"),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

    // 2. redactRpcUrlForError strips userinfo, path tokens, query params, and hashes.
    expect(redactRpcUrlForError("https://user:pass@mainnet.helius-rpc.com/v2/SecretToken?api-key=TOPSECRET#frag")).toBe(
      "https://mainnet.helius-rpc.com",
    );
    expect(redactRpcUrlForError("not-a-url?api-key=LEAK")).toBe("<invalid-rpc-url>");

    // 3. Error messages from assertSolanaRpcMatchesNetwork NEVER leak embedded API keys or path tokens.
    const secretRpc = "https://user:pw@mainnet.helius-rpc.com/v2/PathSecret99?api-key=QuerySecret88";
    const mismatchErr = await assertSolanaRpcMatchesNetwork(secretRpc, "devnet", {
      fetchImpl: rpcFetchMock(SOLANA_MAINNET_GENESIS_HASH).fetchMock as unknown as typeof fetch,
    }).catch((e: unknown) => e);
    expect(mismatchErr).toBeInstanceOf(SwarmClientError);
    const errMsg = (mismatchErr as Error).message;
    expect(errMsg).toContain("https://mainnet.helius-rpc.com");
    expect(errMsg).not.toContain("QuerySecret88");
    expect(errMsg).not.toContain("PathSecret99");
    expect(errMsg).not.toContain("user:pw");

    // 4. Cache key preserves case-sensitive path/query tokens (distinct keys -> 2 RPC calls, not 1 collision).
    const multiFetch = rpcFetchMock(SOLANA_DEVNET_GENESIS_HASH);
    await assertSolanaRpcMatchesNetwork("https://rpc.example/v2/TokenA", "devnet", {
      fetchImpl: multiFetch.fetchMock as unknown as typeof fetch,
    });
    await assertSolanaRpcMatchesNetwork("https://rpc.example/v2/tokena", "devnet", {
      fetchImpl: multiFetch.fetchMock as unknown as typeof fetch,
    });
    expect(multiFetch.seenMethods).toEqual(["getGenesisHash", "getGenesisHash"]);

    // 5. CLI pre-flight also runs on mainnet + credits prepaid-deposit + tasks onboard when SOLANA_RPC_URL is set.
    const devnetOnMainnet = rpcFetchMock(SOLANA_DEVNET_GENESIS_HASH);
    let out = "";
    const code = await runSwarmCli(
      ["--network", "mainnet", "credits", "prepaid-deposit", "--amount-usdc", "1", "--json"],
      {
        stdout: { write: (s) => ((out += s), true), isTTY: false },
        stderr: { write: () => true },
        env: {
          SOLANA_RPC_URL: "https://devnet-poison.example/?api-key=CLI_SECRET_77",
          SWARM_AUTH_TOKEN: "jwt-test",
        },
        fetch: devnetOnMainnet.fetchMock as unknown as typeof fetch,
      },
    );
    expect(code).toBe(1);
    expect(devnetOnMainnet.seenMethods).toEqual(["getGenesisHash"]);
    expect(out).toContain("TRANSACTION_MISMATCH");
    expect(out).not.toContain("CLI_SECRET_77");
  });

  it("MEDIUM-A: caller-supplied minimal opts.connection lacking getGenesisHash/rpcEndpoint fails closed without touching agent.rpcUrl or signing", async () => {
    const agentKp = Keypair.generate();
    const clientKp = Keypair.generate();
    const taskNonce = 777n;
    const derivedTaskPda = taskPda(taskNonce, clientKp.publicKey);
    const txB64 = makeClaimTxBase64(agentKp.publicKey, derivedTaskPda);

    const baseSigner = fromSolanaKeypair(agentKp);
    const signSpy = vi.fn();
    const wrappedSigner = {
      ...baseSigner,
      signTransaction: <T extends Transaction | VersionedTransaction>(t: T): Promise<T> => {
        signSpy(t);
        return baseSigner.signTransaction(t);
      },
    };

    const seenUrls: string[] = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      seenUrls.push(url);
      if (url.includes("/tasks/camp%3Amin/claim")) {
        return new Response(
          JSON.stringify({
            task_id: "camp:min",
            task_pda: derivedTaskPda.toBase58(),
            transaction: txB64,
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      throw new Error(`Unexpected fetch to ${url}`);
    });

    const agent = new SwarmAgent({
      signer: wrappedSigner,
      token: "jwt-test",
      network: "devnet",
      rpcUrl: "https://unrelated-agent-devnet.example",
      fetch: fetchMock as unknown as typeof fetch,
    });

    const minimalConn = {
      sendRawTransaction: vi.fn(),
      confirmTransaction: vi.fn(),
    };

    await expect(
      agent.tasks.claimAndExecute("camp:min", {
        sponsor: "none",
        connection: minimalConn as never,
      }),
    ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

    expect(signSpy).not.toHaveBeenCalled();
    expect(minimalConn.sendRawTransaction).not.toHaveBeenCalled();
    expect(seenUrls.some((u) => u.includes("unrelated-agent-devnet.example"))).toBe(false);
  });

  it("LOW-A: fromEvmPrivateKey.sendTransaction redacts secret path/query API keys when getChainId() throws HttpRequestError", async () => {
    const secretRpcUrl =
      "https://base-sepolia.g.alchemy.com/v2/SUPER_SECRET_KEY?api-key=TOP_SECRET";
    const originalFetch = globalThis.fetch;
    globalThis.fetch = vi.fn(async () => {
      return new Response("Unauthorized", {
        status: 401,
        statusText: "Unauthorized",
      });
    }) as unknown as typeof fetch;

    try {
      const signer = fromEvmPrivateKey(TEST_EVM_KEY, {
        chainId: 84532,
        rpcUrl: secretRpcUrl,
      });

      const err = await signer
        .sendTransaction!({
          to: "0x000000000000000000000000000000000000dEaD",
          data: "0x",
          value: 0n,
          chainId: 84532,
        })
        .catch((e: unknown) => e);

      expect(err).toBeInstanceOf(SwarmClientError);
      const clientErr = err as SwarmClientError;
      expect(clientErr.code).toBe("NETWORK_ERROR");
      expect(clientErr.message).toContain("https://base-sepolia.g.alchemy.com");
      expect(clientErr.message).not.toContain("SUPER_SECRET_KEY");
      expect(clientErr.message).not.toContain("TOP_SECRET");
      expect(String(clientErr)).not.toContain("SUPER_SECRET_KEY");
      expect(String(clientErr)).not.toContain("TOP_SECRET");
      expect(clientErr.cause).toBeUndefined();
    } finally {
      globalThis.fetch = originalFetch;
    }
  });

  it("LOW-1: assertSolanaRpcMatchesNetwork redacts credentials, path tokens, and query API keys and omits raw .cause on safeFetch/transport errors", async () => {
    // 1. Credentialed RPC URL rejected by safeFetch (which throws SwarmClientError)
    const credUrl = "https://rpcuser:SUPER_PASS@mainnet.helius-rpc.com/v2/SECRET_PATH?api-key=TOP_SECRET";
    const credErr = await assertSolanaRpcMatchesNetwork(credUrl, "devnet", {
      fetchImpl: vi.fn(async () => {
        throw new Error(`should not reach fetch for ${credUrl}`);
      }) as unknown as typeof fetch,
    }).catch((e: unknown) => e);

    expect(credErr).toBeInstanceOf(SwarmClientError);
    const credClientErr = credErr as SwarmClientError;
    expect(credClientErr.message).toContain("https://mainnet.helius-rpc.com");
    expect(credClientErr.message).not.toContain("rpcuser");
    expect(credClientErr.message).not.toContain("SUPER_PASS");
    expect(credClientErr.message).not.toContain("SECRET_PATH");
    expect(credClientErr.message).not.toContain("TOP_SECRET");
    expect(credClientErr.cause).toBeUndefined();

    // 2. Non-credentialed URL whose fetchImpl throws an error containing the full secret URL
    const tokenUrl = "https://mainnet.helius-rpc.com/v2/SECRET_PATH_2?api-key=TOP_SECRET_2";
    const transportErr = await assertSolanaRpcMatchesNetwork(tokenUrl, "devnet", {
      fetchImpl: vi.fn(async () => {
        throw new Error(`connect ECONNREFUSED ${tokenUrl}`);
      }) as unknown as typeof fetch,
    }).catch((e: unknown) => e);

    expect(transportErr).toBeInstanceOf(SwarmClientError);
    const transportClientErr = transportErr as SwarmClientError;
    expect(transportClientErr.code).toBe("NETWORK_ERROR");
    expect(transportClientErr.message).toContain("https://mainnet.helius-rpc.com");
    expect(transportClientErr.message).not.toContain("SECRET_PATH_2");
    expect(transportClientErr.message).not.toContain("TOP_SECRET_2");
    expect(transportClientErr.cause).toBeUndefined();
  });
});
