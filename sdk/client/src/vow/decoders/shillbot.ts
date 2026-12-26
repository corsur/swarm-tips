import bs58 from "bs58";
import { PLATFORM_CONSTANTS } from "../../generated/platform-constants.js";
import { findProgramAddressSync, SolanaPublicKey } from "../../solana/primitives.js";
import type {
  AccountDecoder,
  DecodedAccount,
  ProtocolHandler,
  StateResolver,
} from "../types.js";

const TASK_PDA_SEED = new TextEncoder().encode("task");
const GLOBAL_STATE_PDA_SEED = new TextEncoder().encode("shillbot_global");

export interface ShillbotGlobalState {
  authority: string;
  treasury: string;
  oracle_authority: string;
  switchboard_feed: string;
}

/**
 * Decode Shillbot `GlobalState` body (bytes AFTER the 8-byte Anchor discriminator).
 * Mirrors `programs/shillbot/src/state/global.rs` and
 * `sdk/vow-verifier-py/src/vow_verifier/decoders/shillbot.py`.
 */
export function decodeShillbotGlobalState(data: Uint8Array): ShillbotGlobalState {
  if (data.length < 186) {
    throw new Error(
      `Shillbot GlobalState body too short: ${data.length} bytes (need >= 186)`,
    );
  }
  return {
    authority: bs58.encode(data.slice(8, 40)),
    treasury: bs58.encode(data.slice(40, 72)),
    oracle_authority: bs58.encode(data.slice(119, 151)),
    switchboard_feed: bs58.encode(data.slice(154, 186)),
  };
}

/**
 * Shillbot Task account decoder (post-#12 layout).
 *
 * Accepts the on-chain Task account body — i.e. the bytes AFTER the
 * 8-byte Anchor discriminator. Layout mirrors
 * `programs/shillbot/src/state/task.rs::Task` exactly. Only the
 * fields the VOW verifier needs are decoded; the rest of the body
 * (escrow_lamports, deadlines, overrides, _reserved, bump) is
 * skipped via byte offsets.
 *
 * Field offsets within the body (post-discriminator):
 *
 *   off  size  field
 *     0     8  task_id            (u64 LE)
 *     8    32  client             (Pubkey)
 *    40    32  agent              (Pubkey)
 *    72     1  state              (TaskState u8)
 *    73     1  platform           (u8)
 *    74     8  escrow_lamports    (u64 LE)         skipped
 *    82    32  content_hash       (sha256)
 *   114    32  content_id_hash    (sha256)
 *   146    16  task_nonce         (skipped)
 *   162     8  composite_score    (u64 LE)
 *   170     8  payment_amount     (u64 LE)
 *   178     8  fee_amount         (u64 LE)
 *   186     8  deadline           (skipped)
 *   194     8  submit_margin      (skipped)
 *   202     8  claim_buffer       (skipped)
 *   210     8  created_at         (skipped)
 *   218     8  submitted_at       (skipped)
 *   226     8  verified_at        (i64 LE)
 *   234     8  challenge_deadline (skipped)
 *   242    12  three u32 overrides (skipped)
 *   254    32  verification_hash  (sha256/keccak256)
 *   286     1  requires_approval  (skipped; D1 — carved from _reserved)
 *   287     1  verification_kind  (u8; 2026-07-07 — carved from _reserved)
 *   288    18  _reserved          (skipped)
 *   306     1  bump               (skipped)
 *   307    32  payout_to          (skipped; C2 — appended after bump)
 *
 * Total body = 339 bytes. With the 8-byte discriminator, the full
 * account is 347 bytes (matches `Task::SPACE`); pre-C2 accounts are 315
 * bytes until `migrate_task` reallocs them — the decoder only requires
 * >= 286 bytes and reads `verification_kind` when >= 288 bytes.
 */
export const decodeShillbotTask: AccountDecoder = (data, accountKind) => {
  if (accountKind !== "Task") {
    throw new Error(
      `decodeShillbotTask only handles account_kind="Task", got "${accountKind}"`
    );
  }
  if (data.length < 286) {
    throw new Error(
      `Shillbot Task body too short: ${data.length} bytes (need >= 286 for the VOW-relevant fields)`
    );
  }

  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);

  const task_id = view.getBigUint64(0, /* littleEndian */ true);
  const client = bs58.encode(data.slice(8, 40));
  const agent = bs58.encode(data.slice(40, 72));
  const state = data[72];
  const platform = data[73];
  const content_hash = bytesToHex(data.slice(82, 114));
  const content_id_hash = bytesToHex(data.slice(114, 146));
  const composite_score = view.getBigUint64(162, true);
  const payment_amount = view.getBigUint64(170, true);
  const fee_amount = view.getBigUint64(178, true);
  const verified_at = view.getBigInt64(226, true);
  const verification_hash = bytesToHex(data.slice(254, 286));
  const verification_kind = data.length >= 288 ? data[287] : undefined;

  const decoded: DecodedAccount = {
    task_id,
    client,
    agent,
    state,
    platform,
    composite_score,
    payment_amount,
    fee_amount,
    verified_at,
    verification_hash,
    content_hash,
    content_id_hash,
    ...(verification_kind !== undefined ? { verification_kind } : {}),
  };
  return decoded;
};

/**
 * Shillbot TaskState enum → lowercase name. Mirrors
 * `programs/shillbot/src/state/task.rs::TaskState` discriminants
 * exactly. `Approved = 7` was appended in Phase 3 blocker #3a.
 */
export const resolveShillbotState: StateResolver = (state, accountKind) => {
  if (accountKind !== "Task") return null;
  switch (state) {
    case 0:
      return "open";
    case 1:
      return "claimed";
    case 2:
      return "submitted";
    case 3:
      return "verified";
    case 4:
      return "finalized";
    case 5:
      return "disputed";
    case 6:
      return "resolved";
    case 7:
      return "approved";
    default:
      return null;
  }
};

/** Shillbot's live-PDA "states valid for attestation" policy: only Verified
 *  is attestable via live PDA (finalized accounts are closed and verified via
 *  VOW v2 finalized transaction anchoring). */
export const shillbotValidStates = (accountKind: string): readonly string[] => {
  if (accountKind !== "Task") return [];
  return ["verified"];
};

export const SHILLBOT_VOW_PROGRAM_ID = PLATFORM_CONSTANTS.programs.shillbot_sol;
export const SHILLBOT_SCORE_MAX = BigInt(PLATFORM_CONSTANTS.protocol.max_score);

/**
 * Derive the canonical Shillbot Task PDA:
 * `PDA(["task", u64_le(task_id), client], program_id)`.
 */
export function deriveShillbotTaskPda(
  taskId: bigint | string,
  client: string,
  programId: string = SHILLBOT_VOW_PROGRAM_ID,
): string {
  const id = typeof taskId === "bigint" ? taskId : BigInt(taskId);
  const idBytes = new Uint8Array(8);
  new DataView(idBytes.buffer).setBigUint64(0, id, true);
  const clientBytes = new SolanaPublicKey(client).toBytes();
  const [pda] = findProgramAddressSync([TASK_PDA_SEED, idBytes, clientBytes], programId);
  return pda.toBase58();
}

/**
 * Derive the canonical Shillbot GlobalState PDA:
 * `PDA(["shillbot_global"], program_id)`.
 */
export function deriveShillbotGlobalStatePda(
  programId: string = SHILLBOT_VOW_PROGRAM_ID,
): string {
  const [pda] = findProgramAddressSync([GLOBAL_STATE_PDA_SEED], programId);
  return pda.toBase58();
}

/** Convenience bundle for callers that just want the canonical Shillbot triple. */
export const shillbotProtocol: ProtocolHandler = {
  decode: decodeShillbotTask,
  resolveState: resolveShillbotState,
  validStates: shillbotValidStates,
  programId: SHILLBOT_VOW_PROGRAM_ID,
  scoreMax: SHILLBOT_SCORE_MAX,
};

function bytesToHex(b: Uint8Array): string {
  let s = "";
  for (let i = 0; i < b.length; i++) {
    s += b[i].toString(16).padStart(2, "0");
  }
  return s;
}
