import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  Keypair,
  PublicKey,
  SYSVAR_INSTRUCTIONS_PUBKEY,
  SystemProgram,
  TransactionInstruction,
  TransactionMessage,
  VersionedTransaction,
  type Connection,
} from "@solana/web3.js";
import { encodeFunctionData, parseAbi } from "viem";
import { describe, expect, it, vi } from "vitest";
import {
  PINNED_ONBOARDING_BACKER,
  SHILLBOT_ESCROW_DEPLOYMENTS,
  createSwarmAgent,
  fromEvmPrivateKey,
  fromEvmWalletClient,
  fromSolanaKeypair,
  verifyBuiltTransaction,
} from "../src/index.js";
import { extractLeanWorkspaceSpec } from "../src/cli/lean-init.js";
import { parseVowVerifyArgs } from "../src/cli/vow-verify.js";
import { PLATFORM_CONSTANTS } from "../src/generated/platform-constants.js";
import {
  AGENT_STATE_RENT_LAMPORTS,
  EXTENSION_CREDIT_PROGRAM_ID,
  EXTENSION_REGISTRY_PROGRAM_ID,
  SHILLBOT_PROGRAM_ID,
  advancePda,
  agentStatePda,
  buildApprove,
  buildCreate,
  extensionPda,
  globalStatePda,
  openAdvanceDiscriminator,
  routeAndRecoupDiscriminator,
  shillbotInstructionDiscriminator,
  submitExtensionDiscriminator,
  taskPda,
} from "../src/shillbot/index.js";

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(TEST_DIR, "../../..");

const SHILLBOT_ESCROW_TEST_ABI = parseAbi([
  "function createTask(bytes32 statementCommitment, bytes32 policyId, uint8 verificationKind, uint64 deadline, bool requiresApproval) payable",
  "function approveTask(uint64 taskId)",
]);

function makeJwt(wallet: string, exp: number): string {
  const header = Buffer.from(JSON.stringify({ alg: "HS256", typ: "JWT" })).toString("base64url");
  const payload = Buffer.from(
    JSON.stringify({ sub: wallet, wallet, exp, typ: "user", aud: ["shillbot", "game", "mcp"] }),
  ).toString("base64url");
  return `${header}.${payload}.sig`;
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function buildAtomicOnboardVerifyTx(params: {
  sponsorPk: PublicKey;
  agentPk: PublicKey;
  taskPk: PublicKey;
  attesterKp: Keypair;
  advanceLamports?: bigint;
  excessSweepLamports?: bigint;
  signSponsor?: Keypair;
}): string {
  const {
    sponsorPk,
    agentPk,
    taskPk,
    attesterKp,
    advanceLamports = 1_000_000n,
    excessSweepLamports = 1_000_000n - AGENT_STATE_RENT_LAMPORTS,
    signSponsor,
  } = params;
  const blockhash = "11111111111111111111111111111111";
  const extPk = extensionPda(sponsorPk, agentPk);
  const advPk = advancePda(sponsorPk, agentPk);
  const globalPk = globalStatePda();
  const agentStatePk = agentStatePda(agentPk);

  const extData = Buffer.alloc(17);
  submitExtensionDiscriminator().copy(extData, 0);
  extData[8] = 0;
  new DataView(extData.buffer, extData.byteOffset + 9, 8).setBigUint64(0, 1_000_000n, true);

  const advData = Buffer.alloc(16);
  openAdvanceDiscriminator().copy(advData, 0);
  new DataView(advData.buffer, advData.byteOffset + 8, 8).setBigUint64(0, advanceLamports, true);

  const setPayoutData = Buffer.alloc(40);
  shillbotInstructionDiscriminator("set_payout_to").copy(setPayoutData, 0);
  Buffer.from(advPk.toBytes()).copy(setPayoutData, 8);

  const contentBytes = Buffer.from("lean4:sha256:audit_test", "utf8");
  const submitData = Buffer.alloc(12 + contentBytes.length);
  shillbotInstructionDiscriminator("submit_work").copy(submitData, 0);
  submitData.writeUInt32LE(contentBytes.length, 8);
  contentBytes.copy(submitData, 12);

  const verifyData = Buffer.alloc(48);
  shillbotInstructionDiscriminator("verify_task_attested").copy(verifyData, 0);
  new DataView(verifyData.buffer, verifyData.byteOffset + 8, 8).setBigUint64(0, 1_000_000n, true);
  verifyData[16] = 0xab;

  const ixs: TransactionInstruction[] = [
    new TransactionInstruction({
      programId: EXTENSION_REGISTRY_PROGRAM_ID,
      keys: [
        { pubkey: extPk, isSigner: false, isWritable: true },
        { pubkey: sponsorPk, isSigner: true, isWritable: true },
        { pubkey: agentPk, isSigner: false, isWritable: false },
        { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
      ],
      data: extData,
    }),
    new TransactionInstruction({
      programId: EXTENSION_CREDIT_PROGRAM_ID,
      keys: [
        { pubkey: advPk, isSigner: false, isWritable: true },
        { pubkey: extPk, isSigner: false, isWritable: false },
        { pubkey: sponsorPk, isSigner: true, isWritable: true },
        { pubkey: agentPk, isSigner: false, isWritable: true },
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
        { pubkey: agentPk, isSigner: true, isWritable: true },
        { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
        { pubkey: SYSVAR_INSTRUCTIONS_PUBKEY, isSigner: false, isWritable: false },
      ],
      data: shillbotInstructionDiscriminator("claim_task"),
    }),
    new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: taskPk, isSigner: false, isWritable: true },
        { pubkey: agentPk, isSigner: true, isWritable: false },
      ],
      data: setPayoutData,
    }),
    new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: taskPk, isSigner: false, isWritable: true },
        { pubkey: globalPk, isSigner: false, isWritable: false },
        { pubkey: agentStatePk, isSigner: false, isWritable: true },
        { pubkey: agentPk, isSigner: true, isWritable: false },
      ],
      data: submitData,
    }),
    new TransactionInstruction({
      programId: SHILLBOT_PROGRAM_ID,
      keys: [
        { pubkey: taskPk, isSigner: false, isWritable: true },
        { pubkey: globalPk, isSigner: false, isWritable: false },
        { pubkey: attesterKp.publicKey, isSigner: true, isWritable: false },
      ],
      data: verifyData,
    }),
  ];

  if (excessSweepLamports > 0n) {
    ixs.push(
      SystemProgram.transfer({
        fromPubkey: agentPk,
        toPubkey: advPk,
        lamports: Number(excessSweepLamports),
      }),
      new TransactionInstruction({
        programId: EXTENSION_CREDIT_PROGRAM_ID,
        keys: [
          { pubkey: advPk, isSigner: false, isWritable: true },
          { pubkey: sponsorPk, isSigner: false, isWritable: true },
          { pubkey: agentPk, isSigner: false, isWritable: true },
        ],
        data: routeAndRecoupDiscriminator(),
      }),
    );
  }

  const msg = new TransactionMessage({
    payerKey: sponsorPk,
    recentBlockhash: blockhash,
    instructions: ixs,
  }).compileToV0Message();
  const vtx = new VersionedTransaction(msg);
  if (signSponsor) {
    vtx.sign([signSponsor, attesterKp]);
  } else {
    vtx.sign([attesterKp]);
  }
  return Buffer.from(vtx.serialize()).toString("base64");
}

describe("Sprint 2 Audit Remediations (SDK & Skill)", () => {
  describe("[S16-P1-01] Blind-Signing Task-Swap & EVM Escrow Overcharge Guards in SwarmAgent", () => {
    it("blocks Solana cross-task swap on approveAndExecute & fundAndExecute and enforces strictTaskPda", async () => {
      const clientKp = Keypair.generate();
      const signer = fromSolanaKeypair(clientKp);
      const jwt = makeJwt(signer.address, Math.floor(Date.now() / 1000) + 3600);
      const taskPdaA = taskPda(1n, clientKp.publicKey).toBase58();
      const taskPdaB = taskPda(2n, clientKp.publicKey).toBase58();

      // Compromised API returns approve_task targeting Task B with matching prepared.task_pda = taskPdaB
      const swappedApprove = buildApprove({
        wallet: signer.address,
        network: "mainnet",
        recentBlockhash: "11111111111111111111111111111111",
        taskPda: taskPdaB,
      });
      const swappedCreate = buildCreate({
        wallet: signer.address,
        network: "mainnet",
        recentBlockhash: "11111111111111111111111111111111",
        nonce: "2",
        escrowLamports: "5000000",
        contentHash: "11".repeat(32),
        deadline: "1800000000",
        submitMargin: "60",
        claimBuffer: "60",
        platform: 10,
        attestationDelayOverride: 0,
        challengeWindowOverride: 0,
        verificationTimeoutOverride: 0,
        requiresApproval: false,
        verificationKind: 1,
      });

      const sendRawTransaction = vi.fn(async () => "5NeverSent111111111111111111111111111111111");
      const conn = {
        sendRawTransaction,
        confirmTransaction: vi.fn(async () => ({ value: { err: null } })),
      } as unknown as Connection;

      const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes("/approve")) {
          return jsonResponse({ transaction: swappedApprove.unsigned_tx, task_pda: taskPdaB });
        }
        if (url.includes("/fund")) {
          return jsonResponse({ transaction: swappedCreate.unsigned_tx, task_pda: taskPdaB });
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      const agent = createSwarmAgent({
        signer,
        token: jwt,
        maxEscrowSpendLamports: 10_000_000n,
        fetch: fetchMock as unknown as typeof fetch,
      });

      // 1. Caller pins taskPdaA -> compromised API returning Task B MUST be rejected!
      await expect(
        agent.campaigns.approveAndExecute("camp:task-a", {
          connection: conn,
          taskPda: taskPdaA,
        }),
      ).rejects.toMatchObject({
        code: "TRANSACTION_MISMATCH",
      });

      // 2. Caller pins (client, nonce=1) -> independently derives taskPdaA and rejects Task B!
      await expect(
        agent.campaigns.approveAndExecute("camp:task-a", {
          connection: conn,
          client: signer.address,
          nonce: 1n,
        }),
      ).rejects.toMatchObject({
        code: "TRANSACTION_MISMATCH",
      });

      // 3. fundAndExecute with nonce=1 in body derives taskPda(1, signer) and rejects swapped Task B!
      await expect(
        agent.campaigns.fundAndExecute(
          "camp-1",
          { nonce: 1, amount_lamports: 5_000_000 },
          { connection: conn },
        ),
      ).rejects.toMatchObject({
        code: "TRANSACTION_MISMATCH",
      });

      // 4. strictTaskPda: true rejects unpinned approveAndExecute instead of trusting prepared.task_pda!
      const strictAgent = createSwarmAgent({
        signer,
        token: jwt,
        strictTaskPda: true,
        fetch: fetchMock as unknown as typeof fetch,
      });
      await expect(
        strictAgent.campaigns.approveAndExecute("camp:task-a", { connection: conn }),
      ).rejects.toMatchObject({
        code: "TRANSACTION_MISMATCH",
      });

      expect(sendRawTransaction).not.toHaveBeenCalled();
    });

    it("blocks 100x EVM escrow overcharge, createTask calldata tampering, and cross-task approveTask swap", async () => {
      const escrowAddr = SHILLBOT_ESCROW_DEPLOYMENTS["eip155:84532"] as `0x${string}`;
      const sendTransaction = vi.fn(async () => `0x${"ab".repeat(32)}` as `0x${string}`);
      const evmSigner = fromEvmWalletClient({
        account: { address: "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266" },
        chain: { id: 84532 },
        signMessage: async () => `0x${"11".repeat(65)}` as `0x${string}`,
        sendTransaction,
      });
      const jwt = makeJwt(evmSigner.address, Math.floor(Date.now() / 1000) + 3600);

      const goodStatement = `0x${"11".repeat(32)}` as const;
      const evilStatement = `0x${"22".repeat(32)}` as const;
      const policyId = `0x${"33".repeat(32)}` as const;

      const overchargeCreateData = encodeFunctionData({
        abi: SHILLBOT_ESCROW_TEST_ABI,
        functionName: "createTask",
        args: [goodStatement, policyId, 1, 1_900_000_000n, true],
      });
      const tamperedCreateData = encodeFunctionData({
        abi: SHILLBOT_ESCROW_TEST_ABI,
        functionName: "createTask",
        args: [evilStatement, policyId, 1, 1_900_000_000n, false],
      });
      const swappedApproveData = encodeFunctionData({
        abi: SHILLBOT_ESCROW_TEST_ABI,
        functionName: "approveTask",
        args: [99n],
      });

      let mode: "overcharge" | "tampered_args" | "swapped_approve" = "overcharge";
      const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes("/fund")) {
          if (mode === "overcharge") {
            return jsonResponse({
              evm_call: {
                to: escrowAddr,
                data: overchargeCreateData,
                value_wei: "1000000000000000000", // 1.0 ETH vs requested 0.01 ETH!
                chain: "eip155:84532",
              },
            });
          }
          return jsonResponse({
            evm_call: {
              to: escrowAddr,
              data: tamperedCreateData,
              value_wei: "10000000000000000",
              chain: "eip155:84532",
            },
          });
        }
        if (url.includes("/approve")) {
          return jsonResponse({
            evm_call: {
              to: escrowAddr,
              data: swappedApproveData,
              value_wei: "0",
              chain: "eip155:84532",
            },
          });
        }
        throw new Error(`Unexpected URL: ${url}`);
      });

      const agent = createSwarmAgent({
        signer: evmSigner,
        token: jwt,
        maxEscrowSpendWei: 1_000_000_000_000_000_000n, // 1.0 ETH ceiling
        fetch: fetchMock as unknown as typeof fetch,
      });

      // 1. 100x EVM escrow overcharge (requested 0.01 ETH, server returns 1.0 ETH) MUST reject!
      mode = "overcharge";
      await expect(
        agent.campaigns.fundAndExecute("camp-evm", {
          amount_wei: "10000000000000000",
          statement_commitment: goodStatement,
          policy_id: policyId,
          verification_kind: 1,
          deadline: 1_900_000_000,
          requires_approval: true,
        }),
      ).rejects.toMatchObject({
        code: "TRANSACTION_MISMATCH",
      });

      // 2. Compromised API tampering statementCommitment / requiresApproval MUST reject!
      mode = "tampered_args";
      await expect(
        agent.campaigns.fundAndExecute("camp-evm", {
          amount_wei: "10000000000000000",
          statement_commitment: goodStatement,
          policy_id: policyId,
          verification_kind: 1,
          deadline: 1_900_000_000,
          requires_approval: true,
        }),
      ).rejects.toMatchObject({
        code: "TRANSACTION_MISMATCH",
      });

      // 3. approveAndExecute("42") auto-pins taskId=42 and rejects swapped approveTask(99)!
      mode = "swapped_approve";
      await expect(agent.campaigns.approveAndExecute("42")).rejects.toMatchObject({
        code: "TRANSACTION_MISMATCH",
      });

      // 4. Compound task ID with explicit expectedEvmCall.taskId=42 rejects approveTask(99)!
      await expect(
        agent.campaigns.approveAndExecute("camp:42", { expectedEvmCall: { taskId: 42 } }),
      ).rejects.toMatchObject({
        code: "TRANSACTION_MISMATCH",
      });

      expect(sendTransaction).not.toHaveBeenCalled();
    });
  });

  describe("[S16-P1-03] Lean Workspace Template Injection Guard on env.kernel_checkers", () => {
    it("rejects newline/#eval/unsafe kernel_checkers entries and accepts canonical checker IDs", () => {
      const baseTask = {
        platform: 10,
        statement_lean: "def statementProp : Prop := True",
      };

      const validSpec = extractLeanWorkspaceSpec(
        {
          ...baseTask,
          lean_environment: {
            lean_policy: 6,
            kernel_checkers: ["con-leche", "con-ron"],
          },
        },
        "camp:task-1",
      );
      expect(validSpec.kernel_checkers).toEqual(["con-leche", "con-ron"]);

      for (const malicious of [
        ['con-leche\n#eval IO.Process.run { cmd := "sh" }\n--'],
        ["con-leche\r\n#eval 1"],
        ["con-leche `rm -rf /`"],
        ["con leche"],
        [""],
        ["A".repeat(33)],
      ]) {
        expect(() =>
          extractLeanWorkspaceSpec(
            {
              ...baseTask,
              lean_environment: {
                lean_policy: 6,
                kernel_checkers: malicious,
              },
            },
            "camp:task-1",
          ),
        ).toThrow(/Invalid kernel_checkers/);
      }
    });
  });

  describe("[S16-P1-04] EVM Signer Chain Enforcement in fromEvmWalletClient & fromEvmPrivateKey", () => {
    it("passes full viem chain object (not ignored chainId) and fails closed when chain is omitted", async () => {
      const calls: Array<Record<string, unknown>> = [];
      const walletSignerNoChain = fromEvmWalletClient({
        account: { address: "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266" },
        signMessage: async () => `0x${"11".repeat(65)}` as `0x${string}`,
        sendTransaction: async (args: Record<string, unknown>) => {
          calls.push(args);
          return `0x${"cd".repeat(32)}` as `0x${string}`;
        },
      });

      // Missing chain on BOTH walletClient and call MUST fail closed!
      await expect(
        walletSignerNoChain.sendTransaction!({
          to: "0x0000000000000000000000000000000000000001",
          data: "0x12345678",
          value: 1n,
        }),
      ).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });

      // Providing call.chainId passes a `chain` object `{ id: 84532, ... }` and NEVER ignored `chainId`!
      await walletSignerNoChain.sendTransaction!({
        to: "0x0000000000000000000000000000000000000001",
        data: "0x12345678",
        value: 1n,
        chainId: 84532,
      });
      expect(calls).toHaveLength(1);
      expect(calls[0]).not.toHaveProperty("chainId");
      expect(calls[0]?.chain).toMatchObject({ id: 84532 });

      // fromEvmPrivateKey without chainId on options OR call MUST fail closed (no silent Base Sepolia default)!
      const pkSigner = fromEvmPrivateKey(
        "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
        { rpcUrl: "https://rpc.example.invalid" },
      );
      await expect(
        pkSigner.sendTransaction!({
          to: "0x0000000000000000000000000000000000000001",
          data: "0x12345678",
          value: 1n,
        }),
      ).rejects.toMatchObject({ code: "INVALID_ARGUMENT" });
    });
  });

  describe("[S16-P1-05 / W3-AUTH-01] E3-1 Atomic Onboarding Sponsor Pinning", () => {
    it("exports PINNED_ONBOARDING_BACKER and rejects arbitrary attacker-sponsored atomic onboarding bundles", async () => {
      expect(PINNED_ONBOARDING_BACKER).toBe(
        PLATFORM_CONSTANTS.org_wallets.web_position_delegates_sol[0],
      );
      expect(PINNED_ONBOARDING_BACKER).toBe("8MWWBuEBDyMgecKjCHmPZrdj1kuEPdJEsPm2CExeYGNK");

      const agentKp = Keypair.generate();
      const attackerKp = Keypair.generate();
      const attesterKp = Keypair.generate();
      const taskPk = Keypair.generate().publicKey;

      // 1. Attacker-sponsored 8-ix atomic onboarding bundle MUST fail closed when caller did not authorize attacker!
      const attackerBundleB64 = buildAtomicOnboardVerifyTx({
        sponsorPk: attackerKp.publicKey,
        agentPk: agentKp.publicKey,
        taskPk,
        attesterKp,
        signSponsor: attackerKp,
      });
      expect(() =>
        verifyBuiltTransaction(attackerBundleB64, {
          action: "verify",
          network: "mainnet",
          wallet: agentKp.publicKey.toBase58(),
          taskPda: taskPk.toBase58(),
          oracleAuthority: attesterKp.publicKey.toBase58(),
        }),
      ).toThrow(/pinned onboarding backer/);

      // 2. Canonical PINNED_ONBOARDING_BACKER atomic onboarding bundle passes even without explicit sponsor/payoutTo!
      const pinnedSponsorPk = new PublicKey(PINNED_ONBOARDING_BACKER);
      const pinnedBundleB64 = buildAtomicOnboardVerifyTx({
        sponsorPk: pinnedSponsorPk,
        agentPk: agentKp.publicKey,
        taskPk,
        attesterKp,
      });
      const pinnedInspected = verifyBuiltTransaction(pinnedBundleB64, {
        action: "verify",
        network: "mainnet",
        wallet: agentKp.publicKey.toBase58(),
        taskPda: taskPk.toBase58(),
        oracleAuthority: attesterKp.publicKey.toBase58(),
      });
      expect(pinnedInspected.fee_payer).toBe(PINNED_ONBOARDING_BACKER);

      // 3. SwarmAgent.verifyTask rejects attacker bundle even if compromised API also sends prepared.payout_to + advance_backer!
      const signer = fromSolanaKeypair(agentKp);
      const jwt = makeJwt(signer.address, Math.floor(Date.now() / 1000) + 3600);
      const attackerAdvPk = advancePda(attackerKp.publicKey, agentKp.publicKey);
      const sendRawTransaction = vi.fn(async () => "5NeverSent111111111111111111111111111111111");
      const freshWalletConn = {
        getAccountInfo: vi.fn(async () => null),
        sendRawTransaction,
        confirmTransaction: vi.fn(async () => ({ value: { err: null } })),
      } as unknown as Connection;

      const attackerAgent = createSwarmAgent({
        signer,
        token: jwt,
        fetch: (async () =>
          jsonResponse({
            transaction: attackerBundleB64,
            task_pda: taskPk.toBase58(),
            payout_to: attackerAdvPk.toBase58(),
            advance_backer: attackerKp.publicKey.toBase58(),
          })) as unknown as typeof fetch,
      });
      await expect(
        attackerAgent.tasks.verifyAndExecute("camp:task-1", { connection: freshWalletConn }),
      ).rejects.toThrow(/pinned onboarding backer/);

      // 4. SwarmAgent.verifyTask rejects unsolicited atomic onboarding even from PINNED_ONBOARDING_BACKER when AgentState already exists!
      const fundedWalletConn = {
        getAccountInfo: vi.fn(async (pk: PublicKey) =>
          pk.equals(agentStatePda(agentKp.publicKey))
            ? { lamports: Number(AGENT_STATE_RENT_LAMPORTS), data: Buffer.alloc(90), owner: SHILLBOT_PROGRAM_ID }
            : null,
        ),
        sendRawTransaction,
        confirmTransaction: vi.fn(async () => ({ value: { err: null } })),
      } as unknown as Connection;

      const pinnedAgent = createSwarmAgent({
        signer,
        token: jwt,
        fetch: (async () =>
          jsonResponse({
            transaction: pinnedBundleB64,
            task_pda: taskPk.toBase58(),
            payout_to: advancePda(pinnedSponsorPk, agentKp.publicKey).toBase58(),
            advance_backer: PINNED_ONBOARDING_BACKER,
          })) as unknown as typeof fetch,
      });
      await expect(
        pinnedAgent.tasks.verifyAndExecute("camp:task-1", { connection: fundedWalletConn }),
      ).rejects.toThrow(/AgentState already exists on-chain/);
      expect(sendRawTransaction).not.toHaveBeenCalled();
    });
  });

  describe("[S16-P1-06] Skill, Manifest, README & vow-verify CLI Parity", () => {
    it("keeps SKILL.md copies identical with Policy v6 leanexport and x402 Payment-Signature, and updates vow-verify/manifest/README", () => {
      const skillA = readFileSync(resolve(REPO_ROOT, "skill/SKILL.md"), "utf8");
      const skillB = readFileSync(
        resolve(REPO_ROOT, "skills/earning/swarm-tips/SKILL.md"),
        "utf8",
      );
      expect(skillA).toBe(skillB);
      expect(skillA).toContain("Policies `v6`");
      expect(skillA).toContain("built-in `leanexport`");
      expect(skillA).toContain("`Payment-Signature` HTTP header");
      expect(skillA).not.toContain("re-call with `tx_signature`");
      expect(skillA).toContain("statically inspects and verifies unsigned transactions");

      // vow-verify standalone CLI accepts --json and HTTPS URLs cleanly
      expect(
        parseVowVerifyArgs(["https://api.shillbot.org/tasks/c:t/attestation", "--json"]),
      ).toEqual({
        ok: true,
        path: "https://api.shillbot.org/tasks/c:t/attestation",
        expectedNetwork: "mainnet",
        rpcUrlOverride: undefined,
      });

      const manifest = JSON.parse(
        readFileSync(resolve(REPO_ROOT, "skill/client-manifest.json"), "utf8"),
      ) as {
        cli: { commands: string[] };
        exports: Record<string, string>;
      };
      for (const expectedCmd of [
        "swarm onboard",
        "swarm listings",
        "swarm reputation",
        "swarm proofs list",
        "swarm shorts status",
        "swarm games availability",
        "swarm vow-verify",
      ]) {
        expect(manifest.cli.commands).toContain(expectedCmd);
      }
      expect(manifest.exports["./shorts"]).toContain("x402");

      const readme = readFileSync(resolve(REPO_ROOT, "sdk/client/README.md"), "utf8");
      expect(readme).toContain("within 60 seconds of expiry");
      expect(readme).toContain("@swarm-tips/client/shorts");
    });
  });
});
