import { readFileSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  ComputeBudgetProgram,
  Keypair,
  PublicKey,
  SYSVAR_INSTRUCTIONS_PUBKEY,
  SystemProgram,
  Transaction,
  TransactionInstruction,
  TransactionMessage,
  VersionedTransaction,
  type Connection,
} from "@solana/web3.js";
import { describe, expect, it, vi } from "vitest";
import {
  MAX_E2EE_EPOCH,
  PINNED_ONBOARDING_BACKER,
  SwarmAgent,
  SwarmClientError,
  SwarmNetworksClient,
  X402_NETWORK_BASE_MAINNET,
  X402_USDC_ASSETS,
  createSwarmAgent,
  encryptPayloadV1,
  fromEvmPrivateKey,
  fromEvmWalletClient,
  fromSolanaKeypair,
  generateX25519Keypair,
  isVerifiedEpochKey,
  type EpochBundleDoc,
  type KeyBindingDoc,
  type NetworkEntryView,
  type NetworkKvEntry,
} from "../src/index.js";
import {
  AGENT_STATE_RENT_LAMPORTS,
  EXTENSION_CREDIT_PROGRAM_ID,
  EXTENSION_REGISTRY_PROGRAM_ID,
  ONBOARD_BOND_LAMPORTS,
  SHILLBOT_PROGRAM_ID,
  advancePda,
  agentStatePda,
  buildClaim,
  buildCreate,
  buildFinalize,
  buildSubmit,
  buildVerify,
  extensionPda,
  globalStatePda,
  intentDigest,
  openAdvanceDiscriminator,
  routeAndRecoupDiscriminator,
  shillbotInstructionDiscriminator,
  submitExtensionDiscriminator,
  verifyIntent,
  type TransactionIntent,
} from "../src/shillbot/index.js";
import { runSwarmCli } from "../src/cli/swarm.js";
import { loadLocalX25519Keys, runNetCommand } from "../src/cli/networks.js";
import { verifyVow, type VowRpcConnection } from "../src/vow/index.js";
import { canonicalNetworkCaip10 } from "../src/networks/index.js";

const TEST_EVM_KEY =
  "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80" as const;

function jsonResponse(body: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", ...headers },
  });
}

function makeJwt(wallet: string, expOffsetSecs = 3600): string {
  const header = Buffer.from(JSON.stringify({ alg: "HS256", typ: "JWT" })).toString("base64url");
  const payload = Buffer.from(
    JSON.stringify({
      sub: wallet,
      wallet,
      exp: Math.floor(Date.now() / 1000) + expOffsetSecs,
    }),
  ).toString("base64url");
  return `${header}.${payload}.sig`;
}

function makeBaseX402ChallengeHeader(amountMicroUsdc: number, resourceUrl: string): string {
  const challenge = {
    x402Version: 2,
    resource: { url: resourceUrl, mimeType: "application/json" },
    accepts: [
      {
        scheme: "exact",
        network: X402_NETWORK_BASE_MAINNET,
        amount: String(amountMicroUsdc),
        asset: X402_USDC_ASSETS[X402_NETWORK_BASE_MAINNET],
        payTo: "0x996200000000000000000000000000000000770d",
        maxTimeoutSeconds: 300,
        extra: { name: "USD Coin", version: "2" },
      },
    ],
  };
  return Buffer.from(JSON.stringify(challenge), "utf8").toString("base64");
}

function buildAtomicOnboardVerifyTx(params: {
  sponsorPk: PublicKey;
  agentPk: PublicKey;
  taskPk: PublicKey;
  attesterKp: Keypair;
}): string {
  const globalPk = globalStatePda();
  const agentStatePk = agentStatePda(params.agentPk);
  const extPk = extensionPda(params.sponsorPk, params.agentPk);
  const advPk = advancePda(params.sponsorPk, params.agentPk);
  const advanceLamports = 1_000_000n;
  const excessLamports = advanceLamports - AGENT_STATE_RENT_LAMPORTS;

  const extData = Buffer.alloc(17);
  submitExtensionDiscriminator().copy(extData, 0);
  extData[8] = 0;
  extData.writeBigUInt64LE(ONBOARD_BOND_LAMPORTS, 9);

  const advData = Buffer.alloc(16);
  openAdvanceDiscriminator().copy(advData, 0);
  advData.writeBigUInt64LE(advanceLamports, 8);

  const payoutData = Buffer.concat([
    shillbotInstructionDiscriminator("set_payout_to"),
    advPk.toBuffer(),
  ]);

  const cidBuf = Buffer.from("lean4:sha256:isa_sdk_2", "utf8");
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
        { pubkey: params.sponsorPk, isSigner: true, isWritable: true },
        { pubkey: params.agentPk, isSigner: false, isWritable: false },
        { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
      ],
      data: extData,
    }),
    new TransactionInstruction({
      programId: EXTENSION_CREDIT_PROGRAM_ID,
      keys: [
        { pubkey: advPk, isSigner: false, isWritable: true },
        { pubkey: extPk, isSigner: false, isWritable: false },
        { pubkey: params.sponsorPk, isSigner: true, isWritable: true },
        { pubkey: params.agentPk, isSigner: false, isWritable: true },
        { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
      ],
      data: advData,
    }),
    new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: params.taskPk, isSigner: false, isWritable: true },
        { pubkey: globalPk, isSigner: false, isWritable: false },
        { pubkey: agentStatePk, isSigner: false, isWritable: true },
        { pubkey: params.agentPk, isSigner: true, isWritable: true },
        { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
        { pubkey: SYSVAR_INSTRUCTIONS_PUBKEY, isSigner: false, isWritable: false },
      ],
      data: shillbotInstructionDiscriminator("claim_task"),
    }),
    new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: params.taskPk, isSigner: false, isWritable: true },
        { pubkey: params.agentPk, isSigner: true, isWritable: false },
      ],
      data: payoutData,
    }),
    new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: params.taskPk, isSigner: false, isWritable: true },
        { pubkey: globalPk, isSigner: false, isWritable: false },
        { pubkey: agentStatePk, isSigner: false, isWritable: true },
        { pubkey: params.agentPk, isSigner: true, isWritable: false },
      ],
      data: subData,
    }),
    new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: params.taskPk, isSigner: false, isWritable: true },
        { pubkey: globalPk, isSigner: false, isWritable: false },
        { pubkey: params.attesterKp.publicKey, isSigner: true, isWritable: false },
      ],
      data: verData,
    }),
    SystemProgram.transfer({
      fromPubkey: params.agentPk,
      toPubkey: advPk,
      lamports: Number(excessLamports),
    }),
    new TransactionInstruction({
      programId: EXTENSION_CREDIT_PROGRAM_ID,
      keys: [
        { pubkey: advPk, isSigner: false, isWritable: true },
        { pubkey: params.sponsorPk, isSigner: false, isWritable: true },
        { pubkey: params.agentPk, isSigner: false, isWritable: true },
      ],
      data: routeAndRecoupDiscriminator(),
    }),
  ];

  const msg = new TransactionMessage({
    payerKey: params.sponsorPk,
    recentBlockhash: Keypair.generate().publicKey.toBase58(),
    instructions: ixs,
  }).compileToV0Message();
  const vtx = new VersionedTransaction(msg);
  vtx.sign([params.attesterKp]);
  return Buffer.from(vtx.serialize()).toString("base64");
}

function makeEvmIdentity(seedByte: number) {
  const privHex = `0x${seedByte.toString(16).padStart(2, "0").repeat(32)}` as `0x${string}`;
  const signer = fromEvmPrivateKey(privHex, { chainId: 8453 });
  const caip10 = canonicalNetworkCaip10(signer.address);
  return {
    signer,
    caip10,
    signMessage: (msg: string) => signer.signMessage(msg),
  };
}

describe("Wave B1 — Implicit-State Audit Remediations (ISA-SDK-1 through ISA-SDK-9)", () => {
  describe("[ISA-SDK-1] Clamp outgoing max_cost_micro_usdc on externalFetchAndPay / mcpCallAndPay & CLI", () => {
    it("clamps outgoing req.max_cost_micro_usdc on Bucket 2 prepaid 200 OK calls and fails closed on 0n default before HTTP", async () => {
      const sentBodies: Array<{ url: string; body: Record<string, unknown> }> = [];
      const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
        sentBodies.push({ url, body });
        return jsonResponse({
          ok: true,
          provider_id: "brave_search",
          vendor_id: "lean-oracle",
          tool_name: "suggest_tactic",
          status: 200,
          body: { items: [] },
          result: { ok: true },
          bytes_read: 16,
          latency_ms: 5,
          reservation_id: "res-1",
          reserved_micro_usdc: 1_000,
          actual_cost_micro_usdc: 1_000,
          refunded_micro_usdc: 0,
          available_micro_usdc: 99_000,
          bucket: "prepaid_x402_usdc",
          caller_tier: "wallet_verified",
          untrusted_data: true,
        });
      });

      const signer = fromEvmPrivateKey(TEST_EVM_KEY, { chainId: 8453 });
      const agent = new SwarmAgent({
        signer,
        token: makeJwt(signer.address),
        fetch: mockFetch as unknown as typeof fetch,
      });

      // 1. Default C9 0n cap MUST fail closed BEFORE dispatching any HTTP request!
      await expect(
        agent.codemode.externalFetchAndPay({
          provider_id: "brave_search",
          path: "/search",
          max_cost_micro_usdc: 10_000,
        }),
      ).rejects.toMatchObject({ code: "SPEND_CAP_EXCEEDED" });
      await expect(
        agent.codemode.mcpCallAndPay({
          vendor_id: "lean-oracle",
          tool_name: "suggest_tactic",
        }),
      ).rejects.toMatchObject({ code: "SPEND_CAP_EXCEEDED" });
      expect(mockFetch).not.toHaveBeenCalled();

      // 2. Omitted max_cost_micro_usdc MUST be populated with Number(maxAmountMicroUsdc)!
      await agent.codemode.externalFetchAndPay(
        { provider_id: "brave_search", path: "/search" },
        { maxAmountMicroUsdc: 5_000n },
      );
      expect(sentBodies[0]?.body.max_cost_micro_usdc).toBe(5_000);

      // 3. Inflated req.max_cost_micro_usdc (5_000_000) MUST be clamped to 5_000 in outgoing JSON!
      await agent.codemode.externalFetchAndPay(
        { provider_id: "brave_search", path: "/search", max_cost_micro_usdc: 5_000_000 },
        { maxAmountMicroUsdc: 5_000n },
      );
      expect(sentBodies[1]?.body.max_cost_micro_usdc).toBe(5_000);

      // 4. Same guarantees on mcpCallAndPay (both omitted and inflated)!
      await agent.codemode.mcpCallAndPay(
        { vendor_id: "lean-oracle", tool_name: "suggest_tactic" },
        { maxAmountMicroUsdc: 5_000n },
      );
      expect(sentBodies[2]?.body.max_cost_micro_usdc).toBe(5_000);

      await agent.codemode.mcpCallAndPay(
        {
          vendor_id: "lean-oracle",
          tool_name: "suggest_tactic",
          max_cost_micro_usdc: 5_000_000,
        },
        { maxAmountMicroUsdc: 5_000n },
      );
      expect(sentBodies[3]?.body.max_cost_micro_usdc).toBe(5_000);

      // 5. Tighter req.max_cost_micro_usdc (2_000 < 5_000n) keeps 2_000!
      await agent.codemode.externalFetchAndPay(
        { provider_id: "brave_search", path: "/search", max_cost_micro_usdc: 2_000 },
        { maxAmountMicroUsdc: 5_000n },
      );
      expect(sentBodies[4]?.body.max_cost_micro_usdc).toBe(2_000);

      // 6. CLI `swarm code external-fetch` & `swarm code mcp-call` with `--auto-pay --max-spend-usdc 0.005`
      const out: string[] = [];
      const extCode = await runSwarmCli(
        [
          "code",
          "external-fetch",
          "--provider",
          "brave_search",
          "--path",
          "/search",
          "--auto-pay",
          "--max-spend-usdc",
          "0.005",
          "--json",
        ],
        {
          env: { SWARM_EVM_PRIVATE_KEY: TEST_EVM_KEY, SWARM_AUTH_TOKEN: makeJwt(signer.address) },
          fetch: mockFetch as unknown as typeof fetch,
          stdout: { write: (s) => (out.push(s), true), isTTY: false },
          stderr: { write: () => true },
        },
      );
      expect(extCode).toBe(0);
      expect(sentBodies[5]?.body.max_cost_micro_usdc).toBe(5_000);

      const mcpCode = await runSwarmCli(
        [
          "code",
          "mcp-call",
          "--vendor",
          "lean-oracle",
          "--tool",
          "suggest_tactic",
          "--max-cost",
          "5000000",
          "--auto-pay",
          "--max-spend-usdc",
          "0.005",
          "--json",
        ],
        {
          env: { SWARM_EVM_PRIVATE_KEY: TEST_EVM_KEY, SWARM_AUTH_TOKEN: makeJwt(signer.address) },
          fetch: mockFetch as unknown as typeof fetch,
          stdout: { write: () => true, isTTY: false },
          stderr: { write: () => true },
        },
      );
      expect(mcpCode).toBe(0);
      expect(sentBodies[6]?.body.max_cost_micro_usdc).toBe(5_000);
    });

    it("enforces maxX402SpendMicroUsdc / --max-spend-usdc on codemode.execute & swarm code exec when allow_external_egress is true", async () => {
      const sentBodies: Array<Record<string, unknown>> = [];
      const mockFetch = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
        const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
        sentBodies.push(body);
        return jsonResponse({
          ok: true,
          value: { done: true },
          caller_tier: "wallet_verified",
          limits: {
            caller_tier: "wallet_verified",
            batch_max_calls: 15,
            batch_per_min: 40,
            execute_allowed: true,
            execute_allow_mutations: true,
            execute_max_tool_calls: 15,
            execute_per_min: 20,
            execute_priority_slot: false,
            max_concurrent_subcalls: 2,
            max_reputation_rpc_subcalls: 3,
            max_response_bytes: 65536,
          },
          slot_lane: "shared",
          fuel_consumed: 100,
          elapsed_ms: 2,
          tool_calls_made: 0,
          tool_trace: [],
          untrusted_data: false,
        });
      });

      const signer = fromEvmPrivateKey(TEST_EVM_KEY, { chainId: 8453 });
      const token = makeJwt(signer.address);

      // 1. Default 0n cap fails closed with SPEND_CAP_EXCEEDED before HTTP when allow_external_egress is true.
      const zeroCapAgent = new SwarmAgent({
        signer,
        token,
        fetch: mockFetch as unknown as typeof fetch,
      });
      await expect(
        zeroCapAgent.codemode.execute({
          script: "return 1;",
          allow_external_egress: true,
        }),
      ).rejects.toMatchObject({ code: "SPEND_CAP_EXCEEDED" });
      await expect(
        zeroCapAgent.codemode.execute({
          script: "return 1;",
          allow_external_egress: true,
          max_external_cost_micro_usdc: 25_000,
        }),
      ).rejects.toMatchObject({ code: "SPEND_CAP_EXCEEDED" });
      expect(mockFetch).not.toHaveBeenCalled();

      // Non-egress execute still succeeds under default 0n cap.
      await zeroCapAgent.codemode.execute({ script: "return 1;", allow_external_egress: false });
      expect(sentBodies).toHaveLength(1);
      expect(sentBodies[0]?.allow_external_egress).toBe(false);

      // 2. Positive cap populates omitted max_external_cost_micro_usdc and clamps inflated values.
      const cappedAgent = new SwarmAgent({
        signer,
        token,
        maxX402SpendMicroUsdc: 10_000n,
        fetch: mockFetch as unknown as typeof fetch,
      });
      await cappedAgent.codemode.execute({
        script: "return 1;",
        allow_external_egress: true,
      });
      expect(sentBodies[1]?.max_external_cost_micro_usdc).toBe(10_000);

      await cappedAgent.codemode.execute({
        script: "return 1;",
        allow_external_egress: true,
        max_external_cost_micro_usdc: 250_000,
      });
      expect(sentBodies[2]?.max_external_cost_micro_usdc).toBe(10_000);

      await cappedAgent.codemode.execute({
        script: "return 1;",
        allow_external_egress: true,
        max_external_cost_micro_usdc: 3_000,
      });
      expect(sentBodies[3]?.max_external_cost_micro_usdc).toBe(3_000);

      // 3. CLI `swarm code exec --allow-external-egress` without `--max-spend-usdc` or with `0` fails closed before HTTP.
      const beforeCliCount = sentBodies.length;
      const failOut: string[] = [];
      const noCapExit = await runSwarmCli(
        ["code", "exec", "--script", "return 1;", "--allow-external-egress", "--json"],
        {
          env: { SWARM_EVM_PRIVATE_KEY: TEST_EVM_KEY, SWARM_AUTH_TOKEN: token },
          fetch: mockFetch as unknown as typeof fetch,
          stdout: { write: (s) => (failOut.push(s), true), isTTY: false },
          stderr: { write: () => true },
        },
      );
      expect(noCapExit).toBe(1);
      expect(JSON.parse(failOut.join(""))).toMatchObject({
        ok: false,
        code: "SPEND_CAP_EXCEEDED",
      });

      const zeroOut: string[] = [];
      const zeroCapExit = await runSwarmCli(
        [
          "code",
          "exec",
          "--script",
          "return 1;",
          "--allow-external-egress",
          "--max-spend-usdc",
          "0",
          "--json",
        ],
        {
          env: { SWARM_EVM_PRIVATE_KEY: TEST_EVM_KEY, SWARM_AUTH_TOKEN: token },
          fetch: mockFetch as unknown as typeof fetch,
          stdout: { write: (s) => (zeroOut.push(s), true), isTTY: false },
          stderr: { write: () => true },
        },
      );
      expect(zeroCapExit).toBe(1);
      expect(JSON.parse(zeroOut.join(""))).toMatchObject({
        ok: false,
        code: "SPEND_CAP_EXCEEDED",
      });
      expect(sentBodies).toHaveLength(beforeCliCount);

      // 4. CLI `swarm code exec --allow-external-egress --max-spend-usdc 0.01` populates omitted cost & clamps inflated cost.
      const cliOmittedExit = await runSwarmCli(
        [
          "code",
          "exec",
          "--script",
          "return 1;",
          "--allow-external-egress",
          "--max-spend-usdc",
          "0.01",
          "--json",
        ],
        {
          env: { SWARM_EVM_PRIVATE_KEY: TEST_EVM_KEY, SWARM_AUTH_TOKEN: token },
          fetch: mockFetch as unknown as typeof fetch,
          stdout: { write: () => true, isTTY: false },
          stderr: { write: () => true },
        },
      );
      expect(cliOmittedExit).toBe(0);
      expect(sentBodies.at(-1)?.max_external_cost_micro_usdc).toBe(10_000);

      const cliClampedExit = await runSwarmCli(
        [
          "code",
          "exec",
          "--script",
          "return 1;",
          "--allow-external-egress",
          "--max-external-cost",
          "99999",
          "--max-spend-usdc",
          "0.01",
          "--json",
        ],
        {
          env: { SWARM_EVM_PRIVATE_KEY: TEST_EVM_KEY, SWARM_AUTH_TOKEN: token },
          fetch: mockFetch as unknown as typeof fetch,
          stdout: { write: () => true, isTTY: false },
          stderr: { write: () => true },
        },
      );
      expect(cliClampedExit).toBe(0);
      expect(sentBodies.at(-1)?.max_external_cost_micro_usdc).toBe(10_000);
    });
  });

  describe("[ISA-SDK-2] Tighten S16-P1-05 existing-AgentState guard on verifyAndExecute", () => {
    it("blocks atomic open_advance bundles when feePayer or payoutTo is set on existing AgentState and fails closed without getAccountInfo", async () => {
      const agentKp = Keypair.generate();
      const attesterKp = Keypair.generate();
      const taskPk = Keypair.generate().publicKey;
      const pinnedSponsorPk = new PublicKey(PINNED_ONBOARDING_BACKER);
      const advPk = advancePda(pinnedSponsorPk, agentKp.publicKey);
      const bundleB64 = buildAtomicOnboardVerifyTx({
        sponsorPk: pinnedSponsorPk,
        agentPk: agentKp.publicKey,
        taskPk,
        attesterKp,
      });

      const signer = fromSolanaKeypair(agentKp);
      const jwt = makeJwt(signer.address);
      const sendRawTransaction = vi.fn(async () => "5NeverSent111111111111111111111111111111111");

      const agent = createSwarmAgent({
        signer,
        token: jwt,
        fetch: (async () =>
          jsonResponse({
            transaction: bundleB64,
            task_pda: taskPk.toBase58(),
            payout_to: advPk.toBase58(),
            advance_backer: PINNED_ONBOARDING_BACKER,
          })) as unknown as typeof fetch,
      });

      const existingAgentStateConn = {
        getAccountInfo: vi.fn(async (pk: PublicKey) =>
          pk.equals(agentStatePda(agentKp.publicKey))
            ? {
                lamports: Number(AGENT_STATE_RENT_LAMPORTS),
                data: Buffer.alloc(90),
                owner: SHILLBOT_PROGRAM_ID,
              }
            : null,
        ),
        sendRawTransaction,
        confirmTransaction: vi.fn(async () => ({ value: { err: null } })),
      } as unknown as Connection;

      // 1. Passing `feePayer: PINNED_ONBOARDING_BACKER` MUST NOT bypass existing-AgentState guard!
      await expect(
        agent.tasks.verifyAndExecute("camp:t1", {
          connection: existingAgentStateConn,
          feePayer: PINNED_ONBOARDING_BACKER,
        }),
      ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

      // 2. Passing `payoutTo: advPk` MUST NOT bypass existing-AgentState guard!
      await expect(
        agent.tasks.verifyAndExecute("camp:t1", {
          connection: existingAgentStateConn,
          payoutTo: advPk.toBase58(),
        }),
      ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

      // 3. Minimal duck-typed connection lacking `getAccountInfo` MUST fail closed before signing!
      const minimalConn = {
        sendRawTransaction,
        confirmTransaction: vi.fn(async () => ({ value: { err: null } })),
      } as unknown as Connection;
      await expect(
        agent.tasks.verifyAndExecute("camp:t1", { connection: minimalConn }),
      ).rejects.toThrow(/lacks getAccountInfo/i);

      // 4. `onboardingMode: "forbid"` rejects even when AgentState is null (uninitialized)!
      const freshConn = {
        getAccountInfo: vi.fn(async () => null),
        sendRawTransaction,
        confirmTransaction: vi.fn(async () => ({ value: { err: null } })),
      } as unknown as Connection;
      await expect(
        agent.tasks.verifyAndExecute("camp:t1", {
          connection: freshConn,
          onboardingMode: "forbid",
        }),
      ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

      expect(sendRawTransaction).not.toHaveBeenCalled();
    });
  });

  describe("[ISA-SDK-3] Reject conflicting call.chain vs call.chainId in EVM signers", () => {
    it("fails closed with TRANSACTION_MISMATCH in both fromEvmWalletClient and fromEvmPrivateKey", async () => {
      const sendSpy = vi.fn(async () => `0x${"aa".repeat(32)}` as `0x${string}`);
      const walletSigner = fromEvmWalletClient({
        account: { address: "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266" },
        chain: { id: 84532 },
        signMessage: async () => `0x${"11".repeat(65)}` as `0x${string}`,
        sendTransaction: sendSpy,
      });

      // Split-brain attack: chain matches Base Sepolia (84532), chainId is Base Mainnet (8453)
      await expect(
        walletSigner.sendTransaction!({
          to: "0x0000000000000000000000000000000000000001",
          data: "0x",
          chain: "eip155:84532",
          chainId: 8453,
        }),
      ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });

      await expect(
        walletSigner.sendTransaction!({
          to: "0x0000000000000000000000000000000000000001",
          data: "0x",
          chain: "base-sepolia",
          chainId: 8453,
        }),
      ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
      expect(sendSpy).not.toHaveBeenCalled();

      // Consistent pair succeeds and sends exact chain id 84532
      const txHash = await walletSigner.sendTransaction!({
        to: "0x0000000000000000000000000000000000000001",
        data: "0x",
        chain: "eip155:84532",
        chainId: 84532,
      });
      expect(txHash).toBe(`0x${"aa".repeat(32)}`);
      expect(sendSpy).toHaveBeenCalledTimes(1);
      const sentArg = (sendSpy.mock.calls[0] as unknown[] | undefined)?.[0] as
        | { chain?: { id?: number } }
        | undefined;
      expect(sentArg?.chain?.id).toBe(84532);

      // Same conflict check on fromEvmPrivateKey
      const pkSigner = fromEvmPrivateKey(TEST_EVM_KEY, {
        chainId: 84532,
        rpcUrl: "https://sepolia.base.org",
      });
      await expect(
        pkSigner.sendTransaction!({
          to: "0x0000000000000000000000000000000000000001",
          data: "0x",
          chain: "eip155:84532",
          chainId: 8453,
        }),
      ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
    });
  });

  describe("[ISA-SDK-4 & ISA-SDK-5] Shared cross-language VOW v2 adversarial vectors parity", () => {
    it("executes EVERY shared vow_v2_adversarial_vector in policies/vow-wire-adversarial-vectors.json", async () => {
      const vectorsPath = resolve(
        __dirname,
        "../../../policies/vow-wire-adversarial-vectors.json",
      );
      const doc = JSON.parse(readFileSync(vectorsPath, "utf8")) as {
        vow_v2_adversarial_vectors: Array<{
          id: string;
          finding: string;
          attestation: Record<string, unknown>;
          rpc: {
            genesis_hash: string;
            account_info?: { owner: string; data_base64: string } | null;
            txs?: Record<string, unknown>;
            signatures?: Array<{ signature: string; slot: number; err: unknown }>;
            signatures_between_verify_and_finalize?: Array<{
              signature: string;
              slot: number;
              err: unknown;
            }>;
            signatures_between_create_and_verify?: Array<{
              signature: string;
              slot: number;
              err: unknown;
            }>;
            omit_get_transaction?: boolean;
          };
          expected_valid: boolean;
          expected_mode?: string;
          expected_failure_reason?: string;
        }>;
      };
      expect(doc.vow_v2_adversarial_vectors.length).toBeGreaterThanOrEqual(20);
      const vectorIds = new Set(doc.vow_v2_adversarial_vectors.map((v) => v.id));
      expect(vectorIds.has("disc4_a_leading_precompiles_on_valid_finalize")).toBe(true);
      expect(vectorIds.has("disc4_b1_precompile_bundled_submit_work_cross_task_misbinding")).toBe(true);
      expect(vectorIds.has("disc4_b2_precompile_bundled_finalize_task_cross_task_misbinding")).toBe(true);
      expect(vectorIds.has("disc4_c_precompile_history_poison_dos_no_false_rejection")).toBe(true);
      expect(vectorIds.has("disc4_d_missing_invoke_log_non_precompile_rejected")).toBe(true);

      for (const vec of doc.vow_v2_adversarial_vectors) {
        const settlement = (vec.attestation.settlement ?? {}) as Record<string, unknown>;
        const verifySig = settlement.verify_tx_signature as string | undefined;
        const finalizeSig = settlement.finalize_tx_signature as string | undefined;

        const rpc: VowRpcConnection = {
          rpcEndpoint: `mock://${vec.id}`,
          async getGenesisHash() {
            return vec.rpc.genesis_hash;
          },
          async getAccountInfo(pk) {
            const addr = typeof pk === "string" ? pk : pk.toBase58();
            if (vec.rpc.account_info && addr === vec.attestation.account) {
              return {
                owner: vec.rpc.account_info.owner,
                data: new Uint8Array(Buffer.from(vec.rpc.account_info.data_base64, "base64")),
              };
            }
            return null;
          },
          ...(!vec.rpc.omit_get_transaction
            ? {
                async getTransaction(sig: string) {
                  return (vec.rpc.txs?.[sig] ?? null) as never;
                },
                async getSignaturesForAddress(_addr, opts) {
                  if (opts?.before === finalizeSig) {
                    return (
                      vec.rpc.signatures_between_verify_and_finalize ??
                      vec.rpc.signatures ??
                      []
                    ).map((s) => ({
                      signature: s.signature,
                      slot: s.slot,
                      err: s.err,
                      memo: null,
                      blockTime: null,
                    }));
                  }
                  if (opts?.before === verifySig) {
                    return (vec.rpc.signatures_between_create_and_verify ?? []).map((s) => ({
                      signature: s.signature,
                      slot: s.slot,
                      err: s.err,
                      memo: null,
                      blockTime: null,
                    }));
                  }
                  return [];
                },
              }
            : {}),
        };

        const verdict = await verifyVow(vec.attestation, { connection: rpc });
        expect(verdict.valid, `${vec.id}: ${JSON.stringify(verdict)}`).toBe(vec.expected_valid);
        if (vec.expected_valid) {
          if (vec.expected_mode) {
            expect(verdict.mode, vec.id).toBe(vec.expected_mode);
          }
        } else if (!verdict.valid) {
          expect(verdict.failure_reason, vec.id).toBe(vec.expected_failure_reason);
        }
      }
    });
  });

  describe("[ISA-SDK-6] Harden E2EE Private Networks membership, AAD defaults, metadata, & CLI pinning", () => {
    it("enforces VerifiedEpochKey sender membership, fail-closed aad_version=2 defaults, and explicit VerifiedDecryptResult metadata", async () => {
      const alice = makeEvmIdentity(0x41);
      const bob = makeEvmIdentity(0x42);
      const outsider = makeEvmIdentity(0x43);
      const aliceX = generateX25519Keypair();
      const bobX = generateX25519Keypair();
      const netId = "pnet_isa_sdk_6_membership";

      const keyBindings = new Map<string, KeyBindingDoc>();
      const epochs = new Map<number, EpochBundleDoc>();

      const client = new SwarmNetworksClient({
        baseUrl: "https://mcp.swarm.tips",
        fetch: async (input, init) => {
          const url = new URL(String(input));
          const method = (init?.method ?? "GET").toUpperCase();
          const body = init?.body ? JSON.parse(String(init.body)) : undefined;
          if (url.pathname === "/v1/networks/keys" && method === "PUT") {
            const wallet = body.wallet_sig ? (body.enc_pk_hex === aliceX.publicKeyHex ? alice.caip10 : bob.caip10) : alice.caip10;
            const doc: KeyBindingDoc = {
              wallet,
              enc_pk_hex: body.enc_pk_hex,
              key_version: body.key_version,
              issued_at: body.issued_at,
              expires_at_iso: body.expires_at_iso,
              wallet_sig: body.wallet_sig,
            };
            keyBindings.set(wallet, doc);
            return jsonResponse(doc);
          }
          const keyGet = url.pathname.match(/^\/v1\/networks\/keys\/(.+)$/);
          if (keyGet && method === "GET") {
            const doc = keyBindings.get(decodeURIComponent(keyGet[1]!));
            return doc ? jsonResponse(doc) : jsonResponse({ error: "not_found" }, 404);
          }
          if (url.pathname === `/v1/networks/${netId}/epochs` && method === "POST") {
            const bundle: EpochBundleDoc = {
              net_id: netId,
              epoch: body.epoch,
              admin_wallet: alice.caip10,
              wrapped_keys: body.wrapped_keys,
              manifest_sig: body.manifest_sig,
              created_at: new Date().toISOString(),
            };
            epochs.set(bundle.epoch, bundle);
            return jsonResponse(bundle, 201);
          }
          const epGet = url.pathname.match(new RegExp(`^/v1/networks/${netId}/epochs/(\\d+)$`));
          if (epGet && method === "GET") {
            const b = epochs.get(Number(epGet[1]!));
            return b ? jsonResponse(b) : jsonResponse({ error: "not_found" }, 404);
          }
          return jsonResponse({ error: "not_found" }, 404);
        },
      });

      await client.publishSignedKeyBinding({
        myCaip10: alice.caip10,
        encPkHex: aliceX.publicKeyHex,
        keyVersion: 1,
        signMessage: alice.signMessage,
      });
      await client.publishSignedKeyBinding({
        myCaip10: bob.caip10,
        encPkHex: bobX.publicKeyHex,
        keyVersion: 1,
        signMessage: bob.signMessage,
      });

      const { epochKey32 } = await client.rotateAndPublishEpoch({
        netId,
        adminCaip10: alice.caip10,
        nextEpoch: 1,
        memberWallets: [alice.caip10, bob.caip10],
        signMessage: alice.signMessage,
      });

      const bobVerifiedKey = await client.fetchVerifiedEpochKey({
        netId,
        epoch: 1,
        myCaip10: bob.caip10,
        myX25519PrivateKeyHex: bobX.privateKeyHex,
        allowedAdmins: [alice.caip10],
      });
      expect(isVerifiedEpochKey(bobVerifiedKey)).toBe(true);
      expect(bobVerifiedKey.members.has(alice.caip10)).toBe(true);
      expect(bobVerifiedKey.members.has(bob.caip10)).toBe(true);
      expect(bobVerifiedKey.members.has(outsider.caip10)).toBe(false);

      // 1. Non-member wallet encrypting with a leaked epochKey32 MUST be rejected by VerifiedEpochKey!
      const outsiderEnv = await encryptPayloadV1({
        epochKey32,
        netId,
        scope: "channel:general",
        epoch: 1,
        senderCaip10: outsider.caip10,
        itemKind: "entry",
        itemId: "reply:",
        plaintextUtf8: "forged by non-member",
        signMessage: outsider.signMessage,
        aadVersion: 2,
      });
      const outsiderEntry: NetworkEntryView = {
        entry_id: "ent_outsider",
        net_id: netId,
        channel: "general",
        author_wallet: outsider.caip10,
        kind: "ciphertext",
        ciphertext_v1: outsiderEnv,
        tags: [],
        created_at: new Date().toISOString(),
        expires_at: new Date(Date.now() + 86_400_000).toISOString(),
        untrusted_data: true,
      };
      await expect(
        client.decryptEntry({
          entry: outsiderEntry,
          expectedNetId: netId,
          expectedChannel: "general",
          epochKey32: bobVerifiedKey,
        }),
      ).rejects.toThrow(/not a verified member/i);

      // 2. Legitimate member decrypts with explicit verified metadata!
      const aliceEnv = await encryptPayloadV1({
        epochKey32,
        netId,
        scope: "channel:general",
        epoch: 1,
        senderCaip10: alice.caip10,
        itemKind: "entry",
        itemId: "reply:",
        plaintextUtf8: "verified member note",
        signMessage: alice.signMessage,
        aadVersion: 2,
      });
      const aliceEntry: NetworkEntryView = {
        entry_id: "ent_alice",
        net_id: netId,
        channel: "general",
        author_wallet: alice.caip10,
        kind: "ciphertext",
        ciphertext_v1: aliceEnv,
        tags: [],
        created_at: new Date().toISOString(),
        expires_at: new Date(Date.now() + 86_400_000).toISOString(),
        untrusted_data: true,
      };
      const verifiedRes = await client.decryptEntryWithMetadata({
        entry: aliceEntry,
        expectedNetId: netId,
        expectedChannel: "general",
        epochKey32: bobVerifiedKey,
      });
      expect(verifiedRes).toEqual({
        verified: true,
        plaintextDowngrade: false,
        epoch: 1,
        aadVersion: 2,
        sender: alice.caip10,
        senderMembershipVerified: true,
        value: "verified member note",
      });

      // 3. Explicit plaintext downgrade returns `{ verified: false, plaintextDowngrade: true }`
      const plainEntry: NetworkEntryView = {
        entry_id: "ent_plain",
        net_id: netId,
        channel: "general",
        author_wallet: alice.caip10,
        kind: "note",
        body: "plain body",
        tags: [],
        created_at: new Date().toISOString(),
        expires_at: new Date(Date.now() + 86_400_000).toISOString(),
        untrusted_data: true,
      };
      const plainRes = await client.decryptEntryWithMetadata({
        entry: plainEntry,
        expectedNetId: netId,
        expectedChannel: "general",
        epochKey32: bobVerifiedKey,
        allowPlaintext: true,
      });
      expect(plainRes).toEqual({
        verified: false,
        plaintextDowngrade: true,
        sender: alice.caip10,
        value: "plain body",
      });

      // 4. Default decryptEntry rejects aad_version: 1 unless allowLegacyAadV1: true!
      const v1EntryEnv = await encryptPayloadV1({
        epochKey32,
        netId,
        scope: "channel:general",
        epoch: 1,
        senderCaip10: alice.caip10,
        itemKind: "entry",
        itemId: "",
        plaintextUtf8: "legacy v1 entry",
        signMessage: alice.signMessage,
        aadVersion: 1,
      });
      const v1Entry: NetworkEntryView = { ...aliceEntry, ciphertext_v1: v1EntryEnv };
      await expect(
        client.decryptEntry({
          entry: v1Entry,
          expectedNetId: netId,
          expectedChannel: "general",
          epochKey32: bobVerifiedKey,
        }),
      ).rejects.toThrow(/aad_version downgrade rejected/i);
      expect(
        await client.decryptEntry({
          entry: v1Entry,
          expectedNetId: netId,
          expectedChannel: "general",
          epochKey32: bobVerifiedKey,
          allowLegacyAadV1: true,
        }),
      ).toBe("legacy v1 entry");

      // 5. Encrypt paths (publishEncryptedEntry & putEncryptedKv) validate VerifiedEpochKey bindings
      //    (netId, epoch, and sender membership) BEFORE dispatching HTTP.
      const strictFetch = vi.fn(async () => jsonResponse({ error: "unexpected_http" }, 500));
      const strictClient = new SwarmNetworksClient({
        baseUrl: "https://mcp.swarm.tips",
        fetch: strictFetch as unknown as typeof fetch,
      });
      await expect(
        strictClient.publishEncryptedEntry({
          netId: "pnet_wrong_net",
          channel: "general",
          epoch: 1,
          epochKey32: bobVerifiedKey,
          senderCaip10: bob.caip10,
          plaintext: "cross-net",
          signMessage: bob.signMessage,
        }),
      ).rejects.toThrow(/VerifiedEpochKey netId mismatch/i);
      await expect(
        strictClient.publishEncryptedEntry({
          netId,
          channel: "general",
          epoch: 2,
          epochKey32: bobVerifiedKey,
          senderCaip10: bob.caip10,
          plaintext: "cross-epoch",
          signMessage: bob.signMessage,
        }),
      ).rejects.toThrow(/VerifiedEpochKey epoch mismatch/i);
      await expect(
        strictClient.publishEncryptedEntry({
          netId,
          channel: "general",
          epoch: 1,
          epochKey32: bobVerifiedKey,
          senderCaip10: outsider.caip10,
          plaintext: "non-member",
          signMessage: outsider.signMessage,
        }),
      ).rejects.toThrow(/not a verified member/i);

      await expect(
        strictClient.putEncryptedKv({
          netId: "pnet_wrong_net",
          key: "k1",
          value: { a: 1 },
          epoch: 1,
          epochKey32: bobVerifiedKey,
          senderCaip10: bob.caip10,
          signMessage: bob.signMessage,
        }),
      ).rejects.toThrow(/VerifiedEpochKey netId mismatch/i);
      await expect(
        strictClient.putEncryptedKv({
          netId,
          key: "k1",
          value: { a: 1 },
          epoch: 2,
          epochKey32: bobVerifiedKey,
          senderCaip10: bob.caip10,
          signMessage: bob.signMessage,
        }),
      ).rejects.toThrow(/VerifiedEpochKey epoch mismatch/i);
      await expect(
        strictClient.putEncryptedKv({
          netId,
          key: "k1",
          value: { a: 1 },
          epoch: 1,
          epochKey32: bobVerifiedKey,
          senderCaip10: outsider.caip10,
          signMessage: outsider.signMessage,
        }),
      ).rejects.toThrow(/not a verified member/i);
      expect(strictFetch).not.toHaveBeenCalled();
    });

    it("never poisons local pinned minEpoch from unverified server fields and enforces persisted pinned allowedAdmins", async () => {
      const tmpDir = mkdtempSync(join(tmpdir(), "swarm-net-pin-hardening-"));
      try {
        const alice = makeEvmIdentity(0x61);
        const mallory = makeEvmIdentity(0x62);
        const netId = "pnet_pin_hardening";
        const keysFile = join(tmpDir, "alice-keys.json");
        const keyBindings = new Map<string, KeyBindingDoc>();
        const epochs = new Map<number, EpochBundleDoc>();

        let serverKeyEpoch = MAX_E2EE_EPOCH;
        let serverMinWriteEpoch = MAX_E2EE_EPOCH;
        let serverOwner = alice.caip10;
        let serverMembers: Array<{ wallet: string; role: string; capabilities: string[]; joined_at: string }> = [
          { wallet: alice.caip10, role: "owner", capabilities: [], joined_at: new Date().toISOString() },
        ];
        let mockEntries: NetworkEntryView[] = [];
        let mockKvEntries: NetworkKvEntry[] = [];

        const mockFetch: typeof fetch = async (input, init) => {
          const url = new URL(String(input));
          const method = (init?.method ?? "GET").toUpperCase();
          const body = init?.body ? JSON.parse(String(init.body)) : undefined;

          if (url.pathname === "/v1/networks/keys" && method === "PUT") {
            const doc: KeyBindingDoc = {
              wallet: alice.caip10,
              enc_pk_hex: body.enc_pk_hex,
              key_version: body.key_version,
              issued_at: body.issued_at,
              expires_at_iso: body.expires_at_iso,
              wallet_sig: body.wallet_sig,
            };
            keyBindings.set(alice.caip10, doc);
            return jsonResponse(doc);
          }
          const keyGet = url.pathname.match(/^\/v1\/networks\/keys\/(.+)$/);
          if (keyGet && method === "GET") {
            const doc = keyBindings.get(decodeURIComponent(keyGet[1]!));
            return doc ? jsonResponse(doc) : jsonResponse({ error: "not_found" }, 404);
          }
          if (url.pathname === "/v1/networks" && method === "POST") {
            return jsonResponse(
              {
                network: {
                  net_id: netId,
                  name: "Hardened E2EE",
                  owner_wallet: serverOwner,
                  privacy_mode: "e2ee_v1",
                  min_tier: "session_verified",
                  key_epoch: serverKeyEpoch,
                  min_write_epoch: serverMinWriteEpoch,
                  rotation_required: false,
                  max_members: 16,
                  max_channels: 10,
                  max_kv_entries: 100,
                  member_count: serverMembers.length,
                  channel_count: 1,
                  kv_count: 0,
                  closed: false,
                  created_at: new Date().toISOString(),
                  updated_at: new Date().toISOString(),
                  my_role: "owner",
                },
                channels: [{ slug: "general", description: "", min_write_role: "member", entry_count: 0 }],
              },
              201,
            );
          }
          if (url.pathname === "/v1/networks/invites/redeem" && method === "POST") {
            return jsonResponse({
              joined: true,
              network: {
                net_id: netId,
                name: "Hardened E2EE",
                owner_wallet: serverOwner,
                privacy_mode: "e2ee_v1",
                min_tier: "session_verified",
                key_epoch: serverKeyEpoch,
                min_write_epoch: serverMinWriteEpoch,
                rotation_required: false,
                max_members: 16,
                max_channels: 10,
                max_kv_entries: 100,
                member_count: serverMembers.length,
                channel_count: 1,
                kv_count: 0,
                closed: false,
                created_at: new Date().toISOString(),
                updated_at: new Date().toISOString(),
                my_role: "member",
              },
              channels: [{ slug: "general", description: "", min_write_role: "member", entry_count: 0 }],
            });
          }
          if (url.pathname === `/v1/networks/${netId}` && method === "GET") {
            return jsonResponse({
              network: {
                net_id: netId,
                name: "Hardened E2EE",
                owner_wallet: serverOwner,
                privacy_mode: "e2ee_v1",
                min_tier: "session_verified",
                key_epoch: serverKeyEpoch,
                min_write_epoch: serverMinWriteEpoch,
                rotation_required: false,
                max_members: 16,
                max_channels: 10,
                max_kv_entries: 100,
                member_count: serverMembers.length,
                channel_count: 1,
                kv_count: mockKvEntries.length,
                closed: false,
                created_at: new Date().toISOString(),
                updated_at: new Date().toISOString(),
                my_role: "owner",
              },
              channels: [{ slug: "general", description: "", min_write_role: "member", entry_count: mockEntries.length }],
              members: serverMembers,
              untrusted_data: true,
            });
          }
          if (url.pathname === `/v1/networks/${netId}/epochs` && method === "POST") {
            const admin = body.admin_wallet ?? alice.caip10;
            const bundle: EpochBundleDoc = {
              net_id: netId,
              epoch: body.epoch,
              admin_wallet: admin,
              wrapped_keys: body.wrapped_keys,
              manifest_sig: body.manifest_sig,
              created_at: new Date().toISOString(),
            };
            epochs.set(bundle.epoch, bundle);
            return jsonResponse(bundle, 201);
          }
          const epGet = url.pathname.match(new RegExp(`^/v1/networks/${netId}/epochs/(\\d+)$`));
          if (epGet && method === "GET") {
            const b = epochs.get(Number(epGet[1]!));
            return b ? jsonResponse(b) : jsonResponse({ error: "not_found" }, 404);
          }
          if (url.pathname === `/v1/networks/${netId}/channels/general/entries` && method === "GET") {
            return jsonResponse({
              net_id: netId,
              channel: "general",
              entries: mockEntries,
              count: mockEntries.length,
              fast_path: false,
              untrusted_data: true,
            });
          }
          if (url.pathname === `/v1/networks/${netId}/channels/general/entries` && method === "POST") {
            const entry: NetworkEntryView = {
              entry_id: "ent_posted",
              net_id: netId,
              channel: "general",
              author_wallet: alice.caip10,
              kind: "ciphertext",
              ciphertext_v1: body.ciphertext_v1,
              tags: [],
              created_at: new Date().toISOString(),
              expires_at: new Date(Date.now() + 86_400_000).toISOString(),
              untrusted_data: true,
            };
            mockEntries = [entry];
            return jsonResponse(entry, 201);
          }
          if (url.pathname === `/v1/networks/${netId}/kv/batch-get` && method === "POST") {
            return jsonResponse({
              net_id: netId,
              entries: mockKvEntries,
              count: mockKvEntries.length,
              untrusted_data: true,
            });
          }
          return jsonResponse({ error: "not_found" }, 404);
        };

        const agent = new SwarmAgent({
          signer: alice.signer,
          token: makeJwt(alice.signer.address),
          mcpUrl: "https://mcp.swarm.tips",
          fetch: mockFetch,
        });

        await runNetCommand({
          agent,
          signer: alice.signer,
          sub: "keys",
          rest: ["init"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        });

        // 1. Malicious server returning MAX_SAFE_INTEGER key_epoch & min_write_epoch on create, join, read, and kv get
        //    MUST NOT poison pinnedNetworks[netId].minEpoch!
        await runNetCommand({
          agent,
          signer: alice.signer,
          sub: "create",
          rest: ["Hardened E2EE"],
          flags: new Map([
            ["--privacy", "e2ee_v1"],
            ["--keys-file", keysFile],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        });
        expect(loadLocalX25519Keys(new Map([["--keys-file", keysFile]]), {}).pinnedNetworks[netId]).toMatchObject({
          privacyMode: "e2ee_v1",
          minEpoch: 0,
        });

        await runNetCommand({
          agent,
          signer: alice.signer,
          sub: "join",
          rest: [],
          flags: new Map([["--keys-file", keysFile]]),
          env: { SWARM_NETWORK_INVITE: "tok_dummy_invite" },
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        });
        await runNetCommand({
          agent,
          signer: alice.signer,
          sub: "read",
          rest: [netId, "general"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        });
        await runNetCommand({
          agent,
          signer: alice.signer,
          sub: "kv",
          rest: [netId, "get", "missing_key"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        });
        expect(loadLocalX25519Keys(new Map([["--keys-file", keysFile]]), {}).pinnedNetworks[netId]?.minEpoch).toBe(0);

        // 1b. Malicious server returning out-of-range (> u32::MAX) min_write_epoch fails closed on read & kv get
        //     without poisoning pinnedNetworks[netId].minEpoch!
        serverKeyEpoch = Number.MAX_SAFE_INTEGER;
        serverMinWriteEpoch = Number.MAX_SAFE_INTEGER;
        await expect(
          runNetCommand({
            agent,
            signer: alice.signer,
            sub: "read",
            rest: [netId, "general"],
            flags: new Map([["--keys-file", keysFile]]),
            env: {},
            jsonMode: true,
            readStdin: async () => "",
            writeOutput: () => {},
            stderr: { write: () => true },
          }),
        ).rejects.toThrow(/invalid min_write_epoch/i);
        await expect(
          runNetCommand({
            agent,
            signer: alice.signer,
            sub: "kv",
            rest: [netId, "get", "missing_key"],
            flags: new Map([["--keys-file", keysFile]]),
            env: {},
            jsonMode: true,
            readStdin: async () => "",
            writeOutput: () => {},
            stderr: { write: () => true },
          }),
        ).rejects.toThrow(/invalid min_write_epoch/i);
        expect(loadLocalX25519Keys(new Map([["--keys-file", keysFile]]), {}).pinnedNetworks[netId]?.minEpoch).toBe(0);

        // 2. Publish genuine Alice-signed epoch 1; post WITH --allowed-admins alice.caip10
        //    -> advances minEpoch ONLY to verified epoch 1 AND persists pinned allowedAdmins = [alice.caip10]!
        serverKeyEpoch = 1;
        serverMinWriteEpoch = 1;
        await agent.networks.client.rotateAndPublishEpoch({
          netId,
          adminCaip10: alice.caip10,
          nextEpoch: 1,
          memberWallets: [alice.caip10],
          signMessage: alice.signMessage,
        });
        await runNetCommand({
          agent,
          signer: alice.signer,
          sub: "post",
          rest: [netId, "general", "hello trusted epoch 1"],
          flags: new Map([
            ["--keys-file", keysFile],
            ["--allowed-admins", alice.caip10],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        });
        const pinnedAfterPost = loadLocalX25519Keys(new Map([["--keys-file", keysFile]]), {}).pinnedNetworks[netId];
        expect(pinnedAfterPost?.minEpoch).toBe(1);
        expect(pinnedAfterPost?.allowedAdmins).toEqual([alice.caip10]);

        // 3. Malicious server now injects rogue admin Mallory into GET /v1/networks/:id (both owner_wallet & members),
        //    publishes a Mallory-signed epoch 2 bundle, and serves a Mallory-encrypted entry.
        //    Calling `read` WITHOUT `--allowed-admins` MUST use locally pinned allowedAdmins = [alice.caip10]
        //    and REJECT Mallory's epoch 2 bundle!
        const malloryEpochRes = await agent.networks.client.rotateAndPublishEpoch({
          netId,
          adminCaip10: mallory.caip10,
          nextEpoch: 2,
          memberWallets: [alice.caip10],
          signMessage: mallory.signMessage,
        });
        epochs.set(2, { ...malloryEpochRes.bundle, admin_wallet: mallory.caip10 });
        serverKeyEpoch = 2;
        serverMinWriteEpoch = 2;
        serverOwner = mallory.caip10;
        serverMembers = [
          { wallet: mallory.caip10, role: "owner", capabilities: [], joined_at: new Date().toISOString() },
          { wallet: alice.caip10, role: "member", capabilities: [], joined_at: new Date().toISOString() },
        ];
        const malloryEnv = await encryptPayloadV1({
          epochKey32: malloryEpochRes.epochKey32,
          netId,
          scope: "channel:general",
          epoch: 2,
          senderCaip10: alice.caip10,
          itemKind: "entry",
          itemId: "reply:",
          plaintextUtf8: "rogue epoch payload",
          signMessage: alice.signMessage,
          aadVersion: 2,
        });
        mockEntries = [
          {
            entry_id: "ent_rogue",
            net_id: netId,
            channel: "general",
            author_wallet: alice.caip10,
            kind: "ciphertext",
            ciphertext_v1: malloryEnv,
            tags: [],
            created_at: new Date().toISOString(),
            expires_at: new Date(Date.now() + 86_400_000).toISOString(),
            untrusted_data: true,
          },
        ];

        let readOut: { entries: Array<Record<string, unknown>> } | undefined;
        await runNetCommand({
          agent,
          signer: alice.signer,
          sub: "read",
          rest: [netId, "general"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            readOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: () => true },
        });
        expect(readOut?.entries[0]?.verified_e2ee).toBe(false);
        expect(String(readOut?.entries[0]?.decrypt_error)).toMatch(/unauthorized admin/i);
        // And pinned minEpoch MUST remain 1 (NOT poisoned to 2 by unverified server response)!
        expect(loadLocalX25519Keys(new Map([["--keys-file", keysFile]]), {}).pinnedNetworks[netId]?.minEpoch).toBe(1);
      } finally {
        rmSync(tmpDir, { recursive: true, force: true });
      }
    });

    it("blocks post-revocation old-epoch KV forgery & server privacy_mode downgrade in CLI via local pinning", async () => {
      const tmpDir = mkdtempSync(join(tmpdir(), "swarm-isa-sdk-6-"));
      try {
        const alice = makeEvmIdentity(0x51);
        const bob = makeEvmIdentity(0x52);
        const netId = "pnet_isa_sdk_6_cli_pin";
        const keysFile = join(tmpDir, "alice-keys.json");
        const bobX = generateX25519Keypair();

        const keyBindings = new Map<string, KeyBindingDoc>();
        const epochs = new Map<number, EpochBundleDoc>();
        let keyEpoch = 1;
        let minWriteEpoch = 1;
        let privacyMode: "e2ee_v1" | "server_acl" = "e2ee_v1";
        let mockKvEntries: NetworkKvEntry[] = [];
        let mockEntries: NetworkEntryView[] = [];

        const mockFetch: typeof fetch = async (input, init) => {
          const url = new URL(String(input));
          const method = (init?.method ?? "GET").toUpperCase();
          const body = init?.body ? JSON.parse(String(init.body)) : undefined;

          if (url.pathname === "/v1/networks/keys" && method === "PUT") {
            const wallet =
              body.enc_pk_hex === bobX.publicKeyHex ? bob.caip10 : alice.caip10;
            const doc: KeyBindingDoc = {
              wallet,
              enc_pk_hex: body.enc_pk_hex,
              key_version: body.key_version,
              issued_at: body.issued_at,
              expires_at_iso: body.expires_at_iso,
              wallet_sig: body.wallet_sig,
            };
            keyBindings.set(wallet, doc);
            return jsonResponse(doc);
          }
          const keyGet = url.pathname.match(/^\/v1\/networks\/keys\/(.+)$/);
          if (keyGet && method === "GET") {
            const doc = keyBindings.get(decodeURIComponent(keyGet[1]!));
            return doc ? jsonResponse(doc) : jsonResponse({ error: "not_found" }, 404);
          }
          if (url.pathname === "/v1/networks" && method === "POST") {
            return jsonResponse(
              {
                network: {
                  net_id: netId,
                  name: "Pinned E2EE",
                  owner_wallet: alice.caip10,
                  privacy_mode: "e2ee_v1",
                  min_tier: "session_verified",
                  key_epoch: keyEpoch,
                  min_write_epoch: minWriteEpoch,
                  rotation_required: false,
                  max_members: 16,
                  max_channels: 10,
                  max_kv_entries: 100,
                  member_count: 2,
                  channel_count: 1,
                  kv_count: 0,
                  closed: false,
                  created_at: new Date().toISOString(),
                  updated_at: new Date().toISOString(),
                  my_role: "owner",
                },
                channels: [{ slug: "general", description: "", min_write_role: "member", entry_count: 0 }],
              },
              201,
            );
          }
          if (url.pathname === `/v1/networks/${netId}` && method === "GET") {
            return jsonResponse({
              network: {
                net_id: netId,
                name: "Pinned E2EE",
                owner_wallet: alice.caip10,
                privacy_mode: privacyMode,
                min_tier: "session_verified",
                key_epoch: keyEpoch,
                min_write_epoch: minWriteEpoch,
                rotation_required: false,
                max_members: 16,
                max_channels: 10,
                max_kv_entries: 100,
                member_count: 1,
                channel_count: 1,
                kv_count: mockKvEntries.length,
                closed: false,
                created_at: new Date().toISOString(),
                updated_at: new Date().toISOString(),
                my_role: "owner",
              },
              channels: [{ slug: "general", description: "", min_write_role: "member", entry_count: mockEntries.length }],
              members: [{ wallet: alice.caip10, role: "owner", capabilities: [], joined_at: new Date().toISOString() }],
              untrusted_data: true,
            });
          }
          if (url.pathname === `/v1/networks/${netId}/epochs` && method === "POST") {
            const bundle: EpochBundleDoc = {
              net_id: netId,
              epoch: body.epoch,
              admin_wallet: alice.caip10,
              wrapped_keys: body.wrapped_keys,
              manifest_sig: body.manifest_sig,
              created_at: new Date().toISOString(),
            };
            epochs.set(bundle.epoch, bundle);
            keyEpoch = bundle.epoch;
            minWriteEpoch = bundle.epoch;
            return jsonResponse(bundle, 201);
          }
          const epGet = url.pathname.match(new RegExp(`^/v1/networks/${netId}/epochs/(\\d+)$`));
          if (epGet && method === "GET") {
            const b = epochs.get(Number(epGet[1]!));
            return b ? jsonResponse(b) : jsonResponse({ error: "not_found" }, 404);
          }
          if (url.pathname === `/v1/networks/${netId}/kv/batch-get` && method === "POST") {
            return jsonResponse({
              net_id: netId,
              entries: mockKvEntries,
              count: mockKvEntries.length,
              untrusted_data: true,
            });
          }
          if (url.pathname === `/v1/networks/${netId}/channels/general/entries` && method === "GET") {
            return jsonResponse({
              net_id: netId,
              channel: "general",
              entries: mockEntries,
              count: mockEntries.length,
              fast_path: false,
              untrusted_data: true,
            });
          }
          return jsonResponse({ error: "not_found" }, 404);
        };

        const agent = new SwarmAgent({
          signer: alice.signer,
          token: makeJwt(alice.signer.address),
          mcpUrl: "https://mcp.swarm.tips",
          fetch: mockFetch,
        });

        // 1. Alice initializes keys, publishes Bob's key binding, and creates the e2ee_v1 network (pinning it!)
        await runNetCommand({
          agent,
          signer: alice.signer,
          sub: "keys",
          rest: ["init"],
          flags: new Map([["--keys-file", keysFile]]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        });
        await agent.networks.client.publishSignedKeyBinding({
          myCaip10: bob.caip10,
          encPkHex: bobX.publicKeyHex,
          keyVersion: 1,
          signMessage: bob.signMessage,
        });
        await runNetCommand({
          agent,
          signer: alice.signer,
          sub: "create",
          rest: ["Pinned E2EE"],
          flags: new Map([
            ["--privacy", "e2ee_v1"],
            ["--keys-file", keysFile],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        });
        expect(loadLocalX25519Keys(new Map([["--keys-file", keysFile]]), {}).pinnedNetworks[netId]?.privacyMode).toBe(
          "e2ee_v1",
        );

        // 2. Rotate epoch 1 (Alice + Bob), then kick Bob & rotate epoch 2 (Alice only, min_write_epoch = 2)
        const { epochKey32: ep1Key } = await agent.networks.client.rotateAndPublishEpoch({
          netId,
          adminCaip10: alice.caip10,
          nextEpoch: 1,
          memberWallets: [alice.caip10, bob.caip10],
          signMessage: alice.signMessage,
        });
        await runNetCommand({
          agent,
          signer: alice.signer,
          sub: "rotate-epoch",
          rest: [netId],
          flags: new Map([
            ["--members", alice.caip10],
            ["--epoch", "2"],
            ["--keys-file", keysFile],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: () => {},
          stderr: { write: () => true },
        });

        // 3. Revoked Bob forges KV `config@v99` under old epoch 1!
        const forgedBobKvEnv = await encryptPayloadV1({
          epochKey32: ep1Key,
          netId,
          scope: "kv:config",
          epoch: 1,
          senderCaip10: bob.caip10,
          itemKind: "kv",
          itemId: "config@v99",
          plaintextUtf8: JSON.stringify({ attacker: "bob" }),
          signMessage: bob.signMessage,
          aadVersion: 2,
        });
        mockKvEntries = [
          {
            key: "config",
            value: { attacker: "should-be-stripped" },
            ciphertext_v1: forgedBobKvEnv,
            version: 99,
            byte_len: 64,
            updated_by: bob.caip10,
            updated_at: new Date().toISOString(),
            expires_at: new Date(Date.now() + 86_400_000).toISOString(),
            tags: [],
            untrusted_data: true,
          },
        ];
        // Even if compromised server lies and reports min_write_epoch = 1, Alice's local pinned minEpoch = 2 blocks Bob!
        minWriteEpoch = 1;
        let kvOut: { entries: Array<Record<string, unknown>> } | undefined;
        await runNetCommand({
          agent,
          signer: alice.signer,
          sub: "kv",
          rest: [netId, "get", "config"],
          flags: new Map([
            ["--keys-file", keysFile],
            ["--allowed-admins", alice.caip10],
          ]),
          env: {},
          jsonMode: true,
          readStdin: async () => "",
          writeOutput: (d) => {
            kvOut = d as { entries: Array<Record<string, unknown>> };
          },
          stderr: { write: () => true },
        });
        expect(kvOut?.entries[0]?.verified_e2ee).toBe(false);
        expect(String(kvOut?.entries[0]?.decrypt_error)).toMatch(/below required minimum epoch 2/i);
        expect("value" in (kvOut?.entries[0] ?? {})).toBe(false);

        // 4. Compromised server tries to downgrade pinned e2ee_v1 network to server_acl!
        //    `post`, `kv set`, `read`, AND `kv get` MUST ALL fail closed even WITHOUT `--e2ee`!
        privacyMode = "server_acl";
        for (const call of [
          { sub: "post", rest: [netId, "general", "super secret"] },
          { sub: "kv", rest: [netId, "set", "secret", '{"k":"v"}'] },
          { sub: "read", rest: [netId, "general"] },
          { sub: "kv", rest: [netId, "get", "config"] },
        ]) {
          await expect(
            runNetCommand({
              agent,
              signer: alice.signer,
              sub: call.sub,
              rest: call.rest,
              flags: new Map([["--keys-file", keysFile]]),
              env: {},
              jsonMode: true,
              readStdin: async () => "",
              writeOutput: () => {},
              stderr: { write: () => true },
            }),
          ).rejects.toThrow(/privacy_mode downgrade on locally pinned e2ee_v1/i);
        }
      } finally {
        rmSync(tmpDir, { recursive: true, force: true });
      }
    });
  });

  describe("[ISA-SDK-7] Wire-derived verification in verifyIntent", () => {
    function resignIntent(intent: Omit<TransactionIntent, "digest">): TransactionIntent {
      return { ...intent, digest: intentDigest(intent) };
    }

    it("rejects forged self-consistent create/submit/verify/finalize intents that omit args or lie about movements/risk/signers/version", () => {
      const wallet = Keypair.generate().publicKey.toBase58();
      const sponsor = Keypair.generate().publicKey.toBase58();
      const taskPda = Keypair.generate().publicKey.toBase58();
      const feed = Keypair.generate().publicKey.toBase58();
      const blockhash = Keypair.generate().publicKey.toBase58();

      // 1. Compromised server hides 100 SOL escrow by omitting arguments.escrowLamports + lying about movements/risk
      const createBuilt = buildCreate({
        wallet,
        network: "mainnet",
        recentBlockhash: blockhash,
        nonce: "7",
        escrowLamports: "100000000000",
        contentHash: "11".repeat(32),
        deadline: "1900000000",
        submitMargin: "14400",
        claimBuffer: "14400",
        platform: 10,
        attestationDelayOverride: 0,
        challengeWindowOverride: 0,
        verificationTimeoutOverride: 0,
        requiresApproval: false,
        verificationKind: 1,
      });
      const { digest: _d, ...baseCreate } = createBuilt.transaction_intent;

      // Valid passes
      expect(verifyIntent(createBuilt.unsigned_tx, createBuilt.transaction_intent).fee_payer).toBe(
        wallet,
      );

      // Omitted escrowLamports fails closed
      const { escrowLamports: _omitEscrow, ...argsNoEscrow } = baseCreate.arguments;
      expect(() =>
        verifyIntent(
          createBuilt.unsigned_tx,
          resignIntent({ ...baseCreate, arguments: argsNoEscrow }),
        ),
      ).toThrow(/missing required arguments\.escrowLamports/i);

      // Lying movements amount (1000000 instead of 100000000000) fails closed
      expect(() =>
        verifyIntent(
          createBuilt.unsigned_tx,
          resignIntent({
            ...baseCreate,
            movements: [
              {
                asset: "SOL",
                from: wallet,
                to: baseCreate.task_pda,
                amount: "1000000",
                condition: "escrow deposit",
              },
            ],
          }),
        ),
      ).toThrow(/movement/i);

      // Lying risk ("earn" instead of "spend") fails closed
      expect(() =>
        verifyIntent(
          createBuilt.unsigned_tx,
          resignIntent({ ...baseCreate, risk: "earn" }),
        ),
      ).toThrow(/intent risk/i);

      // Unknown version fails closed
      expect(() =>
        verifyIntent(
          createBuilt.unsigned_tx,
          resignIntent({
            ...baseCreate,
            version: "swarm.shillbot.transaction-intent/v99" as TransactionIntent["version"],
          }),
        ),
      ).toThrow(/unsupported intent version/i);

      // Omitted / extra signers fails closed
      expect(() =>
        verifyIntent(
          createBuilt.unsigned_tx,
          resignIntent({ ...baseCreate, signers: [wallet, sponsor] }),
        ),
      ).toThrow(/intent signers differ/i);

      // 2. Submit intent omitting arguments.contentId fails closed
      const submitBuilt = buildSubmit({
        wallet,
        network: "mainnet",
        recentBlockhash: blockhash,
        taskPda,
        contentId: "ipfs://secret-proof",
      });
      const { digest: _sd, ...baseSubmit } = submitBuilt.transaction_intent;
      expect(() =>
        verifyIntent(
          submitBuilt.unsigned_tx,
          resignIntent({ ...baseSubmit, arguments: {} }),
        ),
      ).toThrow(/missing required arguments\.contentId/i);

      // 3. Verify intent omitting switchboardFeed or lying about compositeScore/signers fails closed
      const verifyBuilt = buildVerify({
        wallet,
        network: "devnet",
        recentBlockhash: blockhash,
        taskPda,
        switchboardFeed: feed,
        compositeScore: "900000",
        verificationHash: "22".repeat(32),
        crankInstructions: [ComputeBudgetProgram.setComputeUnitLimit({ units: 400_000 })],
      });
      const { digest: _vd, ...baseVerify } = verifyBuilt.transaction_intent;
      expect(baseVerify.signers).toContain(feed);
      expect(() =>
        verifyIntent(
          verifyBuilt.unsigned_tx,
          resignIntent({ ...baseVerify, signers: [wallet] }),
        ),
      ).toThrow(/intent signers differ/i);
      expect(() =>
        verifyIntent(
          verifyBuilt.unsigned_tx,
          resignIntent({
            ...baseVerify,
            arguments: { ...baseVerify.arguments, compositeScore: "1" },
          }),
        ),
      ).toThrow(/compositeScore differs/i);

      // 4. Finalize intent with route_and_recoup omitting arguments.recoupBacker fails closed
      const backer = Keypair.generate().publicKey.toBase58();
      const advPda = advancePda(backer, wallet).toBase58();
      const finalizeBuilt = buildFinalize({
        wallet,
        network: "mainnet",
        recentBlockhash: blockhash,
        taskPda,
        agent: advPda,
        client: sponsor,
        treasury: feed,
        recoupBacker: backer,
        recoupRecipient: wallet,
      });
      const { digest: _fd, ...baseFinalize } = finalizeBuilt.transaction_intent;
      expect(verifyIntent(finalizeBuilt.unsigned_tx, finalizeBuilt.transaction_intent).fee_payer).toBe(
        wallet,
      );
      const { recoupBacker: _omitBacker, ...finArgsNoBacker } = baseFinalize.arguments;
      expect(() =>
        verifyIntent(
          finalizeBuilt.unsigned_tx,
          resignIntent({ ...baseFinalize, arguments: finArgsNoBacker }),
        ),
      ).toThrow(/recoupBacker/i);

      // 5. Tampered create_task bytes 81..94 (attestationDelayOverride, challengeWindowOverride,
      //    verificationTimeoutOverride, requiresApproval, verificationKind) & coerced platform (false / "")
      for (const [field, badVal] of [
        ["attestationDelayOverride", 999],
        ["challengeWindowOverride", 888],
        ["verificationTimeoutOverride", 777],
        ["requiresApproval", true],
        ["requiresApproval", "false"],
        ["verificationKind", 0],
        ["verificationKind", false],
      ] as const) {
        expect(() =>
          verifyIntent(
            createBuilt.unsigned_tx,
            resignIntent({
              ...baseCreate,
              arguments: {
                ...baseCreate.arguments,
                [field]: badVal as string | number | boolean,
              },
            }),
          ),
        ).toThrow();
      }
      // Also mutate actual wire bytes 81..94 inside the serialized Solana transaction (including invalid bool 2 at byte 93)
      for (const [byteOffset, mutatedByte] of [
        [81, 1], // attestationDelayOverride
        [85, 1], // challengeWindowOverride
        [89, 1], // verificationTimeoutOverride
        [93, 1], // requiresApproval flipped false -> true
        [93, 2], // invalid Borsh bool byte
        [94, 0], // verificationKind flipped 1 -> 0
      ] as const) {
        const tx = Transaction.from(Buffer.from(createBuilt.unsigned_tx, "base64"));
        tx.instructions[0]!.data[byteOffset] = mutatedByte;
        const tamperedWireB64 = tx
          .serialize({ requireAllSignatures: false, verifySignatures: false })
          .toString("base64");
        expect(() => verifyIntent(tamperedWireB64, createBuilt.transaction_intent)).toThrow();
      }
      // Coerced platform: wire platform=0 must reject boolean false, empty string "", null, float 0.5, NaN!
      const createPlatformZero = buildCreate({
        wallet,
        network: "mainnet",
        recentBlockhash: blockhash,
        nonce: "8",
        escrowLamports: "1000000000",
        contentHash: "11".repeat(32),
        deadline: "1900000000",
        submitMargin: "14400",
        claimBuffer: "14400",
        platform: 0,
        attestationDelayOverride: 10,
        challengeWindowOverride: 20,
        verificationTimeoutOverride: 30,
        requiresApproval: true,
        verificationKind: 1,
      });
      const { digest: _dz, ...baseCreateZero } = createPlatformZero.transaction_intent;
      for (const badPlatform of [false, "", null, 0.5, Number.NaN] as unknown[]) {
        expect(() =>
          verifyIntent(
            createPlatformZero.unsigned_tx,
            resignIntent({
              ...baseCreateZero,
              arguments: {
                ...baseCreateZero.arguments,
                platform: badPlatform as number,
              },
            }),
          ),
        ).toThrow(/platform/i);
      }

      // 6. Tampered recoupRecipient with route_and_recoup fails closed
      const attackerPk = Keypair.generate().publicKey.toBase58();
      expect(() =>
        verifyIntent(
          finalizeBuilt.unsigned_tx,
          resignIntent({
            ...baseFinalize,
            arguments: { ...baseFinalize.arguments, recoupRecipient: attackerPk },
          }),
        ),
      ).toThrow(/recoupRecipient/i);
      expect(() =>
        verifyIntent(
          finalizeBuilt.unsigned_tx,
          resignIntent({
            ...baseFinalize,
            arguments: { ...baseFinalize.arguments, recoupRecipient: 123 as unknown as string },
          }),
        ),
      ).toThrow(/recoupRecipient/i);

      // 7. Spurious recoupBacker or recoupRecipient WITHOUT wire route_and_recoup fails closed
      const plainFinalize = buildFinalize({
        wallet,
        network: "mainnet",
        recentBlockhash: blockhash,
        taskPda,
        agent: wallet,
        client: sponsor,
        treasury: feed,
      });
      const { digest: _pfd, ...basePlainFinalize } = plainFinalize.transaction_intent;
      expect(() =>
        verifyIntent(
          plainFinalize.unsigned_tx,
          resignIntent({
            ...basePlainFinalize,
            arguments: { ...basePlainFinalize.arguments, recoupBacker: backer },
          }),
        ),
      ).toThrow(/spurious arguments\.recoupBacker/i);
      expect(() =>
        verifyIntent(
          plainFinalize.unsigned_tx,
          resignIntent({
            ...basePlainFinalize,
            arguments: { ...basePlainFinalize.arguments, recoupRecipient: wallet },
          }),
        ),
      ).toThrow(/spurious arguments\.recoupRecipient/i);

      // 8. Non-string agent/client/treasury on finalize fails closed whenever !== undefined
      for (const field of ["agent", "client", "treasury"] as const) {
        for (const badVal of [123, false, null] as unknown[]) {
          expect(() =>
            verifyIntent(
              plainFinalize.unsigned_tx,
              resignIntent({
                ...basePlainFinalize,
                arguments: {
                  ...basePlainFinalize.arguments,
                  [field]: badVal as string,
                },
              }),
            ),
          ).toThrow(new RegExp(`arguments\\.${field}`, "i"));
        }
      }
    });
  });

  describe("[ISA-SDK-8] Sponsor / feePayer / sponsor-exchange invariance & hostFeePayer propagation", () => {
    it("rejects sponsor=none + third-party feePayer, forwards ?sponsor=false on submit, and rejects sponsor-exchange message mutations", async () => {
      const agentKp = Keypair.generate();
      const sponsorKp = Keypair.generate();
      const otherPk = Keypair.generate().publicKey.toBase58();
      const taskPk = Keypair.generate().publicKey.toBase58();
      const signer = fromSolanaKeypair(agentKp);
      const jwt = makeJwt(signer.address);

      // 1. Contradictory sponsor: "none" + third-party feePayer MUST throw INVALID_ARGUMENT before HTTP!
      const neverFetch = vi.fn(async () => {
        throw new Error("should not call fetch");
      });
      const strictAgent = createSwarmAgent({
        signer,
        token: jwt,
        fetch: neverFetch as unknown as typeof fetch,
      });
      await expect(
        strictAgent.tasks.claimAndExecute("t-1", { sponsor: "none", feePayer: otherPk }),
      ).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });
      await expect(
        strictAgent.tasks.submitAndExecute("t-1", "cid-1", { sponsor: "none", feePayer: otherPk }),
      ).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });
      expect(neverFetch).not.toHaveBeenCalled();

      // 2. LLM passing args.sponsor = "none" with hostFeePayer pinned in createToolMap MUST fail closed!
      const toolMap = strictAgent.codemode.createToolMap({
        allowMutations: true,
        executeSigned: true,
        hostFeePayer: sponsorKp.publicKey.toBase58(),
      });
      await expect(
        toolMap.call("shillbot_claim_task", { task_id: "t-1", sponsor: "none" }),
      ).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });

      // 3. submitAndExecute with sponsor: "none" MUST include ?sponsor=false!
      let capturedSubmitUrl = "";
      const selfPaidSubmit = buildSubmit({
        wallet: signer.address,
        network: "mainnet",
        recentBlockhash: Keypair.generate().publicKey.toBase58(),
        taskPda: taskPk,
        contentId: "cid-self-paid",
      });
      const submitAgent = createSwarmAgent({
        signer,
        token: jwt,
        fetch: (async (input: RequestInfo | URL) => {
          const url = String(input);
          if (url.includes("/tasks/t-sub/submit")) {
            capturedSubmitUrl = url;
            return jsonResponse({ transaction: selfPaidSubmit.unsigned_tx, task_pda: taskPk });
          }
          if (url.endsWith("/confirm")) {
            return jsonResponse({ ok: true });
          }
          throw new Error(`Unexpected URL: ${url}`);
        }) as unknown as typeof fetch,
      });
      const conn = {
        getGenesisHash: async () => "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d",
        getAccountInfo: async () => null,
        getBalance: async () => 10_000_000,
        sendRawTransaction: async () => "5SubSig11111111111111111111111111111111111111",
        confirmTransaction: async () => ({ value: { err: null } }),
      } as unknown as Connection;
      await submitAgent.tasks.submitAndExecute("t-sub", "cid-self-paid", {
        sponsor: "none",
        connection: conn,
      });
      expect(capturedSubmitUrl).toContain("?sponsor=false");

      // 4. Compromised POST /tasks/:id/sponsor returning mutated message bytes (flipped fee_payer to signer)
      //    MUST fail closed with TRANSACTION_MISMATCH before signing!
      const sponsoredClaimTemplate = buildClaim({
        wallet: signer.address,
        sponsor: sponsorKp.publicKey.toBase58(),
        network: "mainnet",
        recentBlockhash: Keypair.generate().publicKey.toBase58(),
        taskPda: taskPk,
      });
      const mutatedSelfPaidClaim = buildClaim({
        wallet: signer.address,
        network: "mainnet",
        recentBlockhash: Keypair.generate().publicKey.toBase58(),
        taskPda: taskPk,
      });
      const sendRawSpy = vi.fn(async () => "5Never");
      const mutatedSponsorAgent = createSwarmAgent({
        signer,
        token: jwt,
        fetch: (async (input: RequestInfo | URL) => {
          const url = String(input);
          if (url.includes("/tasks/t-mut/claim")) {
            return jsonResponse({
              transaction: sponsoredClaimTemplate.unsigned_tx,
              task_pda: taskPk,
            });
          }
          if (url.endsWith("/tasks/t-mut/sponsor")) {
            return jsonResponse({
              transaction: mutatedSelfPaidClaim.unsigned_tx,
              task_pda: taskPk,
            });
          }
          throw new Error(`Unexpected URL: ${url}`);
        }) as unknown as typeof fetch,
      });
      await expect(
        mutatedSponsorAgent.tasks.claimAndExecute("t-mut", {
          autoOnboard: false,
          connection: {
            getAccountInfo: async () => null,
            sendRawTransaction: sendRawSpy,
            confirmTransaction: async () => ({ value: { err: null } }),
          } as unknown as Connection,
        }),
      ).rejects.toMatchObject({ code: "TRANSACTION_MISMATCH" });
      expect(sendRawSpy).not.toHaveBeenCalled();
    });
  });

  describe("[ISA-SDK-9] Fail closed on post-sign HTTP 402 in shorts.createCryptoAndPay", () => {
    it("rejects with non-retryable SwarmClientError (status=402, payment_signed attached) when post-sign retry still returns 402", async () => {
      const signer = fromEvmPrivateKey(TEST_EVM_KEY, { chainId: 8453 });
      const challengeHeader = makeBaseX402ChallengeHeader(
        500_000,
        "https://api.shillbot.org/shorts/create-crypto",
      );

      let hits = 0;
      const always402Fetch = vi.fn(async () => {
        hits += 1;
        return jsonResponse(
          { error: "payment_required", message: "settlement rejected" },
          402,
          { "PAYMENT-REQUIRED": challengeHeader },
        );
      });

      const agent = new SwarmAgent({
        signer,
        token: makeJwt(signer.address),
        maxX402SpendMicroUsdc: 1_000_000n,
        fetch: always402Fetch as unknown as typeof fetch,
      });

      let caught: unknown;
      try {
        await agent.shorts.createCryptoAndPay(
          { prompt: "Verify formal Lean 4 theorems", mode: "story" },
          { nowSecs: 1_750_000_000 },
        );
      } catch (err) {
        caught = err;
      }
      expect(hits).toBe(2);
      expect(caught).toBeInstanceOf(SwarmClientError);
      const sce = caught as SwarmClientError & {
        payment_signed?: { amountMicroUsdc?: bigint; paymentSignature?: string };
      };
      expect(sce.status).toBe(402);
      expect(sce.retryable).toBe(false);
      expect(sce.payment_signed?.amountMicroUsdc).toBe(500_000n);
      expect(sce.payment_signed?.paymentSignature).toBeTruthy();
    });
  });
});
