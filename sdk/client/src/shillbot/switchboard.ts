import { Buffer } from "buffer";
import type {
  Connection,
  PublicKey,
  Transaction,
  TransactionInstruction,
  VersionedTransaction,
} from "@solana/web3.js";
import {
  DEFAULT_UNTRUSTED_MAX_BYTES,
  DEFAULT_UNTRUSTED_TIMEOUT_MS,
  readBoundedText,
  safeFetch,
  validateSafeExternalHttpsUrl,
} from "../http.js";
import {
  SECP256K1_PROGRAM_ID_STR,
  asSolanaPublicKey,
  createTransactionInstruction,
} from "../solana/primitives.js";
import { buildInstruction, type Network, type VerifyBuild } from "./index.js";

const ASSOCIATED_TOKEN_PROGRAM_ID_STR =
  "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL";
const SPL_TOKEN_PROGRAM_ID_STR =
  "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
const SOL_NATIVE_MINT_STR = "So11111111111111111111111111111111111111112";
const SYSVAR_SLOT_HASHES_STR =
  "SysvarS1otHashes111111111111111111111111111";
const SYSVAR_INSTRUCTIONS_STR =
  "Sysvar1nstructions1111111111111111111111111";
const SWITCHBOARD_PROGRAM_STRS: Record<Network, string> = {
  mainnet: "SBondMDrcV3K4kxZR1HNVT7osZxAHVHgYXL5Ze1oMUv",
  devnet: "Aio4gaXjXzJNVLtzwtNVmSqGKpANtXhybbkhtAC94ji2",
};

const CROSSBAR_URL = "https://crossbar.switchboard.xyz";
const SWITCHBOARD_GATEWAY_API_VERSION = "1.0.0";
type SwitchboardFeedData = {
  feedHash: Uint8Array;
  queue: PublicKey;
  maxVariance: { toNumber(): number };
  minResponses: number;
};

type SwitchboardOracleResponse = {
  eth_address: string;
  signature: string;
  checksum: string;
  recovery_id: number;
  oracle_pubkey: string;
};

type SwitchboardMedianResponse = {
  feed_hash: string;
  value: string | number;
};

type SwitchboardConsensusResponse = {
  oracle_responses?: SwitchboardOracleResponse[];
  median_responses: SwitchboardMedianResponse[];
  slot: string | number;
};

async function jsonResponse<T>(response: Response, description: string): Promise<T> {
  if (!response.ok) {
    await response.body?.cancel?.().catch(() => undefined);
    throw new Error(`${description} failed with HTTP ${response.status}`);
  }
  const text = await readBoundedText(response, DEFAULT_UNTRUSTED_MAX_BYTES, description);
  try {
    return JSON.parse(text) as T;
  } catch (cause) {
    throw new Error(
      `${description} returned invalid JSON: ${cause instanceof Error ? cause.message : String(cause)}`,
    );
  }
}

async function loadSwitchboardPeerDeps() {
  try {
    const [anchorMod, bnMod, protosMod, web3Mod] = await Promise.all([
      import("@coral-xyz/anchor"),
      import("bn.js"),
      import("@switchboard-xyz/common/protos"),
      import("@solana/web3.js"),
    ]);
    const BN = ((bnMod as unknown as { default?: unknown }).default ??
      bnMod) as new (value: string | number) => unknown;
    return {
      AnchorProvider: anchorMod.AnchorProvider,
      Program: anchorMod.Program,
      BN,
      OracleJob: protosMod.OracleJob,
      web3: web3Mod,
    };
  } catch (err) {
    throw new Error(
      `buildSwitchboardCrankAndVerify requires optional peer dependencies (@solana/web3.js, @coral-xyz/anchor, bn.js, @switchboard-xyz/common): ${
        err instanceof Error ? err.message : String(err)
      }`
    );
  }
}

async function fetchConsensus(
  OracleJob: {
    encodeDelimited(msg: unknown): { finish(): Uint8Array };
    fromObject(obj: Record<string, unknown>): unknown;
  },
  network: Network,
  jobs: unknown[],
  maxVariance: number,
  minResponses: number,
  taskId: string
): Promise<SwitchboardConsensusResponse> {
  const encodeOracleJob = (job: unknown): string => {
    const encoded = OracleJob.encodeDelimited(
      OracleJob.fromObject(job as Record<string, unknown>)
    ).finish();
    return Buffer.from(encoded).toString("base64");
  };
  const gatewaysUrl = validateSafeExternalHttpsUrl(
    `${CROSSBAR_URL}/gateways?network=${encodeURIComponent(network)}`,
    { operation: "switchboard.gateways", label: "Switchboard Crossbar URL" },
  );
  const gateways = await jsonResponse<string[]>(
    await safeFetch(
      gatewaysUrl,
      { method: "GET" },
      { operation: "switchboard.gateways", timeoutMs: DEFAULT_UNTRUSTED_TIMEOUT_MS },
    ),
    "Switchboard gateway discovery"
  );
  const gateway = gateways[0];
  if (!gateway || typeof gateway !== "string") throw new Error(`no Switchboard gateways for ${network}`);
  const validatedGateway = validateSafeExternalHttpsUrl(
    `${gateway.replace(/\/$/, "")}/gateway/api/v1/fetch_signatures_consensus`,
    { operation: "switchboard.fetchConsensus", label: "Switchboard gateway URL" },
  );
  return jsonResponse<SwitchboardConsensusResponse>(
    await safeFetch(
      validatedGateway,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          api_version: SWITCHBOARD_GATEWAY_API_VERSION,
          recent_hash: "",
          signature_scheme: "Secp256k1",
          hash_scheme: "Sha256",
          feed_requests: [
            {
              jobs_b64_encoded: jobs.map(encodeOracleJob),
              max_variance: Math.floor(maxVariance * 1e9),
              min_responses: minResponses,
            },
          ],
          num_oracles: 1,
          use_timestamp: false,
          use_ed25519: false,
          variable_overrides: { TASK_ID: taskId },
        }),
      },
      { operation: "switchboard.fetchConsensus", timeoutMs: DEFAULT_UNTRUSTED_TIMEOUT_MS },
    ),
    "Switchboard consensus request"
  );
}

export type SecpSignature = {
  ethAddress: Uint8Array;
  signature: Uint8Array;
  message: Uint8Array;
  recoveryId: number;
  oracleIdx: number;
};

function writeUInt16LE(value: number): Uint8Array {
  if (!Number.isInteger(value) || value < 0 || value > 0xffff) {
    throw new Error(`invalid secp256k1 offset: ${value}`);
  }
  const bytes = new Uint8Array(2);
  new DataView(bytes.buffer).setUint16(0, value, true);
  return bytes;
}

/** Build Solana's compact multi-signature secp256k1 verification instruction. */
export function buildSecp256k1Instruction(
  signatures: readonly SecpSignature[],
  instructionIndex: number
): TransactionInstruction {
  if (signatures.length === 0) {
    throw new Error("Switchboard returned no secp256k1 signatures");
  }
  if (!Number.isInteger(instructionIndex) || instructionIndex < 0 || instructionIndex > 0xff) {
    throw new Error("invalid secp256k1 instruction index");
  }
  const sorted = [...signatures].sort((a, b) => a.oracleIdx - b.oracleIdx);
  const message = sorted[0].message;
  if (sorted.some((signature) => !Buffer.from(signature.message).equals(Buffer.from(message)))) {
    throw new Error("all Switchboard signatures must share one message");
  }
  for (const signature of sorted) {
    if (signature.signature.length !== 64) throw new Error("invalid secp256k1 signature length");
    if (signature.ethAddress.length !== 20) throw new Error("invalid secp256k1 address length");
    if (!Number.isInteger(signature.recoveryId) || signature.recoveryId < 0 || signature.recoveryId > 0xff) {
      throw new Error("invalid secp256k1 recovery id");
    }
  }

  const offsetsSize = 1 + sorted.length * 11;
  const signatureBlockSize = 64 + 1 + 20;
  const messageOffset = offsetsSize + sorted.length * signatureBlockSize;
  const data = new Uint8Array(messageOffset + message.length);
  data[0] = sorted.length;
  let blockOffset = offsetsSize;
  sorted.forEach((signature, index) => {
    const offset = 1 + index * 11;
    data.set(writeUInt16LE(blockOffset), offset);
    data[offset + 2] = instructionIndex;
    data.set(writeUInt16LE(blockOffset + 65), offset + 3);
    data[offset + 5] = instructionIndex;
    data.set(writeUInt16LE(messageOffset), offset + 6);
    data.set(writeUInt16LE(message.length), offset + 8);
    data[offset + 10] = instructionIndex;
    data.set(signature.signature, blockOffset);
    data[blockOffset + 64] = signature.recoveryId;
    data.set(signature.ethAddress, blockOffset + 65);
    blockOffset += signatureBlockSize;
  });
  data.set(message, messageOffset);
  return createTransactionInstruction({
    programId: asSolanaPublicKey(SECP256K1_PROGRAM_ID_STR),
    keys: [],
    data: Buffer.from(data),
  }) as unknown as TransactionInstruction;
}

export interface SwitchboardVerifyRequest {
  connection: Connection;
  taskId: string;
  payer: PublicKey;
  taskPda: PublicKey;
  feed: PublicKey;
  compositeScore: bigint;
  verificationHash: Uint8Array;
  network: Network;
}

/**
 * Fetch Switchboard consensus with the task-id variable override and build the
 * exact v0 bundle: bounded compute budget, secp256k1 proof, feed update, then
 * Shillbot verify. The returned transaction is unsigned.
 */
export async function buildSwitchboardCrankAndVerify(
  request: SwitchboardVerifyRequest
): Promise<VersionedTransaction> {
  const { AnchorProvider, Program, BN, OracleJob, web3 } =
    await loadSwitchboardPeerDeps();
  const {
    ComputeBudgetProgram,
    Keypair,
    PublicKey: Web3PublicKey,
    SystemProgram,
    TransactionMessage,
    VersionedTransaction: Web3VersionedTransaction,
  } = web3;
  const ASSOCIATED_TOKEN_PROGRAM_ID = new Web3PublicKey(ASSOCIATED_TOKEN_PROGRAM_ID_STR);
  const SPL_TOKEN_PROGRAM_ID = new Web3PublicKey(SPL_TOKEN_PROGRAM_ID_STR);
  const SOL_NATIVE_MINT = new Web3PublicKey(SOL_NATIVE_MINT_STR);
  const SYSVAR_SLOT_HASHES = new Web3PublicKey(SYSVAR_SLOT_HASHES_STR);
  const SYSVAR_INSTRUCTIONS = new Web3PublicKey(SYSVAR_INSTRUCTIONS_STR);
  const switchboardProgramId = new Web3PublicKey(
    SWITCHBOARD_PROGRAM_STRS[request.network]
  );

  const associatedTokenAddress = (mint: PublicKey, owner: PublicKey): PublicKey =>
    Web3PublicKey.findProgramAddressSync(
      [owner.toBuffer(), SPL_TOKEN_PROGRAM_ID.toBuffer(), mint.toBuffer()],
      ASSOCIATED_TOKEN_PROGRAM_ID
    )[0];

  const dummy = Keypair.generate();
  const signDummy = async <T extends Transaction | VersionedTransaction>(transaction: T): Promise<T> => {
    if ("partialSign" in transaction) transaction.partialSign(dummy);
    else transaction.sign([dummy]);
    return transaction;
  };
  const dummyWallet: ConstructorParameters<typeof AnchorProvider>[1] = {
    publicKey: dummy.publicKey,
    signTransaction: signDummy,
    signAllTransactions: async (transactions) => Promise.all(transactions.map(signDummy)),
  };
  const provider = new AnchorProvider(
    request.connection,
    dummyWallet,
    { commitment: "confirmed" }
  );
  const idl = await Program.fetchIdl(switchboardProgramId, provider);
  if (!idl) throw new Error("failed to fetch Switchboard IDL");
  const program = new Program(idl, provider);
  const switchboardAccounts = program.account as unknown as {
    pullFeedAccountData: { fetch(pubkey: PublicKey): Promise<unknown> };
  };
  const feedData = (await switchboardAccounts.pullFeedAccountData.fetch(
    request.feed
  )) as SwitchboardFeedData;
  const feedHashHex = Buffer.from(feedData.feedHash).toString("hex");
  const crossbarUrl = validateSafeExternalHttpsUrl(
    `${CROSSBAR_URL}/fetch/${feedHashHex}`,
    { operation: "switchboard.fetchFeedJobs", label: "Switchboard Crossbar URL" },
  );
  const crossbar = await jsonResponse<{ jobs?: unknown[] }>(
    await safeFetch(
      crossbarUrl,
      { method: "GET" },
      { operation: "switchboard.fetchFeedJobs", timeoutMs: DEFAULT_UNTRUSTED_TIMEOUT_MS },
    ),
    `Switchboard feed fetch (${feedHashHex})`,
  );
  const jobs = crossbar.jobs ?? [];
  if (jobs.length === 0)
    throw new Error(`no Switchboard jobs for feed ${feedHashHex}`);

  const response = await fetchConsensus(
    OracleJob,
    request.network,
    jobs,
    feedData.maxVariance.toNumber() / 1e9,
    feedData.minResponses,
    request.taskId
  );
  if (!response.oracle_responses?.length) {
    throw new Error("Switchboard gateway returned no oracle responses");
  }
  const compute: TransactionInstruction[] = [
    ComputeBudgetProgram.setComputeUnitLimit({ units: 400_000 }),
    ComputeBudgetProgram.setComputeUnitPrice({ microLamports: 10_000 }),
  ];
  const secp = buildSecp256k1Instruction(
    response.oracle_responses.map((oracle, oracleIdx) => ({
      ethAddress: Buffer.from(oracle.eth_address, "hex"),
      signature: Buffer.from(oracle.signature, "base64"),
      message: Buffer.from(oracle.checksum, "base64"),
      recoveryId: oracle.recovery_id,
      oracleIdx,
    })),
    compute.length
  );
  const queuePubkey = feedData.queue;
  const oraclePubkeys = response.oracle_responses.map(
    (oracle) => new Web3PublicKey(Buffer.from(oracle.oracle_pubkey, "hex"))
  );
  const oracleStats = oraclePubkeys.map(
    (oracle: PublicKey) =>
      Web3PublicKey.findProgramAddressSync(
        [Buffer.from("OracleStats"), oracle.toBuffer()],
        switchboardProgramId
      )[0]
  );
  const feeds = response.median_responses.map((median) =>
    median.feed_hash === feedHashHex ? request.feed : Web3PublicKey.default
  );
  const submit = program.instruction.pullFeedSubmitResponseConsensus(
    {
      slot: new BN(response.slot),
      values: response.median_responses.map(
        (median) => new BN(median.value)
      ),
    },
    {
      accounts: {
        queue: queuePubkey,
        programState: Web3PublicKey.findProgramAddressSync(
          [Buffer.from("STATE")],
          switchboardProgramId
        )[0],
        recentSlothashes: SYSVAR_SLOT_HASHES,
        payer: request.payer,
        systemProgram: SystemProgram.programId,
        rewardVault: associatedTokenAddress(SOL_NATIVE_MINT, queuePubkey),
        tokenProgram: SPL_TOKEN_PROGRAM_ID,
        tokenMint: SOL_NATIVE_MINT,
        ixSysvar: SYSVAR_INSTRUCTIONS,
      },
      remainingAccounts: [
        ...feeds.map((pubkey: PublicKey) => ({
          pubkey,
          isSigner: false,
          isWritable: true,
        })),
        ...oraclePubkeys.map((pubkey: PublicKey) => ({
          pubkey,
          isSigner: false,
          isWritable: false,
        })),
        ...oracleStats.map((pubkey: PublicKey) => ({
          pubkey,
          isSigner: false,
          isWritable: true,
        })),
      ],
    }
  ) as TransactionInstruction;
  const verify = buildInstruction({
    action: "verify",
    wallet: request.payer.toBase58(),
    network: request.network,
    recentBlockhash: Web3PublicKey.default.toBase58(),
    taskPda: request.taskPda.toBase58(),
    switchboardFeed: request.feed.toBase58(),
    compositeScore: request.compositeScore.toString(),
    verificationHash: Buffer.from(request.verificationHash).toString("hex"),
    crankInstructions: [],
  } satisfies VerifyBuild);
  const { blockhash } = await request.connection.getLatestBlockhash(
    "confirmed"
  );
  const message = new TransactionMessage({
    payerKey: request.payer,
    recentBlockhash: blockhash,
    instructions: [...compute, secp, submit, verify],
  }).compileToV0Message();
  return new Web3VersionedTransaction(message);
}
