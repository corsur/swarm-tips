import bs58 from "bs58";
import { Buffer } from "buffer";
import {
  anchorEventDiscriminator,
  anchorInstructionDiscriminator,
  bytesEqual,
} from "./discriminator.js";

// ---------------------------------------------------------------------------
// SVM Invoke-Stack-Scoped Program Data Log Parser (anti-log-spoofing)
// ---------------------------------------------------------------------------

const INVOKE_LINE_RE = /^Program ([1-9A-HJ-NP-Za-km-z]{32,44}) invoke \[([1-9]\d*)\]$/;
const SUCCESS_LINE_RE = /^Program ([1-9A-HJ-NP-Za-km-z]{32,44}) success$/;
const FAILED_LINE_RE = /^Program ([1-9A-HJ-NP-Za-km-z]{32,44}) failed: /;
const PROGRAM_DATA_PREFIX = "Program data: ";

/**
 * Solana native signature-verification precompile program IDs.
 *
 * The Solana runtime executes these precompiles in-band during transaction
 * verification WITHOUT emitting `Program <id> invoke [1]` / `success` log
 * lines into `meta.logMessages`. When aligning log frames against
 * `tx.parsed.instructions`, only these program IDs may be skipped without an
 * invoke log frame.
 */
export const SOLANA_PRECOMPILE_PROGRAM_IDS: ReadonlySet<string> = new Set([
  "Ed25519SigVerify111111111111111111111111111",
  "KeccakSecp256k11111111111111111111111111111",
  "Secp256r1SigVerify1111111111111111111111111",
]);

export interface ParsedProgramDataEvent {
  readonly programId: string;
  readonly depth: number;
  readonly topLevelIndex: number;
  /** 0-based sequential CPI invocation ordinal for `programId` within `topLevelIndex` when `depth >= 2`. */
  readonly cpiOrdinal?: number;
  readonly data: Uint8Array;
}

export type ProgramLogParseResult =
  | { readonly ok: true; readonly events: ParsedProgramDataEvent[] }
  | {
      readonly ok: false;
      readonly reason: "logs_truncated" | "malformed_invoke_stack";
      readonly detail: string;
    };

/**
 * Parse Solana `meta.logMessages` with strict SVM invoke-stack tracking.
 *
 * - Fails closed with `logs_truncated` if `logMessages` is missing/empty
 *   (unless `topLevelProgramIds` is non-empty and consists solely of Solana
 *   precompiles) OR contains `"Log truncated"`.
 * - Tracks `Program <id> invoke [N]` / `success` / `failed:` frames so a
 *   malicious program in the same transaction (or CPI callee) cannot spoof
 *   `Program data:` events for `targetProgramId`.
 * - When `topLevelProgramIds` (`tx.parsed.instructions.map(ix => ix.program_id)`)
 *   is provided, aligns each depth-1 invoke frame to its exact message
 *   instruction index (skipping unlogged native precompiles only) and fails
 *   closed if any non-precompile instruction is unlogged or mismatched.
 */
export function parseProgramLogEvents(
  logMessages: readonly string[] | null | undefined,
  targetProgramId?: string,
  topLevelProgramIds?: readonly string[],
): ProgramLogParseResult {
  if (!Array.isArray(logMessages)) {
    return {
      ok: false,
      reason: "logs_truncated",
      detail: "Transaction meta.logMessages missing or empty",
    };
  }
  if (logMessages.length === 0) {
    if (
      topLevelProgramIds !== undefined &&
      topLevelProgramIds.length > 0 &&
      topLevelProgramIds.every((pid) => SOLANA_PRECOMPILE_PROGRAM_IDS.has(pid))
    ) {
      return { ok: true, events: [] };
    }
    return {
      ok: false,
      reason: "logs_truncated",
      detail: "Transaction meta.logMessages missing or empty",
    };
  }

  const stack: string[] = [];
  const frameCpiOrdinal: number[] = [];
  const cpiOrdinalByProgram = new Map<string, number>();
  const events: ParsedProgramDataEvent[] = [];
  let topLevelIndex = -1;
  let ixCursor = 0;

  for (const line of logMessages) {
    if (typeof line !== "string") continue;
    if (line === "Log truncated" || line.trim() === "Log truncated") {
      return {
        ok: false,
        reason: "logs_truncated",
        detail: "SVM runtime reported Log truncated",
      };
    }

    const invokeMatch = INVOKE_LINE_RE.exec(line);
    if (invokeMatch) {
      const programId = invokeMatch[1];
      const depth = Number(invokeMatch[2]);
      if (!Number.isInteger(depth) || depth !== stack.length + 1) {
        return {
          ok: false,
          reason: "malformed_invoke_stack",
          detail: `Invoke depth ${depth} disagrees with stack length ${stack.length}`,
        };
      }
      if (stack.length === 0) {
        if (topLevelProgramIds !== undefined) {
          while (
            ixCursor < topLevelProgramIds.length &&
            SOLANA_PRECOMPILE_PROGRAM_IDS.has(topLevelProgramIds[ixCursor]!) &&
            topLevelProgramIds[ixCursor] !== programId
          ) {
            ixCursor += 1;
          }
          if (ixCursor >= topLevelProgramIds.length || topLevelProgramIds[ixCursor] !== programId) {
            return {
              ok: false,
              reason: "malformed_invoke_stack",
              detail: `Top-level invoke program ${programId} does not match expected instruction program at cursor ${ixCursor}`,
            };
          }
          topLevelIndex = ixCursor;
          ixCursor += 1;
        } else {
          topLevelIndex += 1;
        }
        stack.push(programId);
        cpiOrdinalByProgram.clear();
        frameCpiOrdinal.push(-1);
      } else {
        stack.push(programId);
        const ord = cpiOrdinalByProgram.get(programId) ?? 0;
        cpiOrdinalByProgram.set(programId, ord + 1);
        frameCpiOrdinal.push(ord);
      }
      continue;
    }

    const successMatch = SUCCESS_LINE_RE.exec(line);
    if (successMatch) {
      const programId = successMatch[1];
      if (stack.length === 0 || stack[stack.length - 1] !== programId) {
        return {
          ok: false,
          reason: "malformed_invoke_stack",
          detail: `Program ${programId} success without matching invoke frame`,
        };
      }
      stack.pop();
      frameCpiOrdinal.pop();
      continue;
    }

    const failedMatch = FAILED_LINE_RE.exec(line);
    if (failedMatch) {
      const programId = failedMatch[1];
      if (stack.length === 0 || stack[stack.length - 1] !== programId) {
        return {
          ok: false,
          reason: "malformed_invoke_stack",
          detail: `Program ${programId} failed without matching invoke frame`,
        };
      }
      stack.pop();
      frameCpiOrdinal.pop();
      continue;
    }

    if (line.startsWith(PROGRAM_DATA_PREFIX)) {
      if (stack.length === 0) {
        return {
          ok: false,
          reason: "malformed_invoke_stack",
          detail: "Program data emitted outside any program invoke frame",
        };
      }
      const activeProgram = stack[stack.length - 1];
      if (targetProgramId === undefined || activeProgram === targetProgramId) {
        const b64 = line.slice(PROGRAM_DATA_PREFIX.length).trim();
        const bytes = new Uint8Array(Buffer.from(b64, "base64"));
        const cpiOrd = frameCpiOrdinal[frameCpiOrdinal.length - 1];
        events.push({
          programId: activeProgram,
          depth: stack.length,
          topLevelIndex,
          ...(cpiOrd !== undefined && cpiOrd >= 0 ? { cpiOrdinal: cpiOrd } : {}),
          data: bytes,
        });
      }
    }
  }

  if (stack.length !== 0) {
    return {
      ok: false,
      reason: "malformed_invoke_stack",
      detail: `Unclosed invoke stack frame(s): ${stack.join(" -> ")}`,
    };
  }

  if (topLevelProgramIds !== undefined) {
    for (let i = ixCursor; i < topLevelProgramIds.length; i++) {
      if (!SOLANA_PRECOMPILE_PROGRAM_IDS.has(topLevelProgramIds[i]!)) {
        return {
          ok: false,
          reason: "logs_truncated",
          detail: `Missing invoke log for non-precompile instruction ${i} (${topLevelProgramIds[i]})`,
        };
      }
    }
  }

  return { ok: true, events };
}

// ---------------------------------------------------------------------------
// Shillbot Anchor Event Discriminators & Borsh Decoders (`programs/shillbot/src/events.rs`)
// ---------------------------------------------------------------------------

export const SHILLBOT_EVENT_DISCRIMINATORS = {
  TaskCreated: anchorEventDiscriminator("TaskCreated"),
  WorkSubmitted: anchorEventDiscriminator("WorkSubmitted"),
  TaskVerified: anchorEventDiscriminator("TaskVerified"),
  TaskReopened: anchorEventDiscriminator("TaskReopened"),
  TaskFinalized: anchorEventDiscriminator("TaskFinalized"),
  ChallengeResolved: anchorEventDiscriminator("ChallengeResolved"),
  ChallengeDefaultResolved: anchorEventDiscriminator("ChallengeDefaultResolved"),
  TaskExpired: anchorEventDiscriminator("TaskExpired"),
  EmergencyReturn: anchorEventDiscriminator("EmergencyReturn"),
} as const;

export const SHILLBOT_INSTRUCTION_DISCRIMINATORS = {
  create_task: anchorInstructionDiscriminator("create_task"),
  submit_work: anchorInstructionDiscriminator("submit_work"),
  submit_work_session: anchorInstructionDiscriminator("submit_work_session"),
  verify_task: anchorInstructionDiscriminator("verify_task"),
  verify_task_attested: anchorInstructionDiscriminator("verify_task_attested"),
  finalize_task: anchorInstructionDiscriminator("finalize_task"),
  resolve_challenge: anchorInstructionDiscriminator("resolve_challenge"),
  resolve_challenge_default: anchorInstructionDiscriminator("resolve_challenge_default"),
  expire_task: anchorInstructionDiscriminator("expire_task"),
  emergency_return: anchorInstructionDiscriminator("emergency_return"),
} as const;

export interface TaskVerifiedEvent {
  readonly task_id: bigint;
  readonly composite_score: bigint;
  readonly payment_amount: bigint;
  readonly fee_amount: bigint;
  readonly verification_hash: string;
}

export interface TaskReopenedEvent {
  readonly task_id: bigint;
  readonly prev_agent: string;
  readonly verification_hash: string;
}

export interface WorkSubmittedEvent {
  readonly task_id: bigint;
  readonly agent: string;
  readonly content_id_hash: string;
}

export interface TaskFinalizedEvent {
  readonly task_id: bigint;
  readonly agent: string;
  readonly payment_amount: bigint;
  readonly fee_amount: bigint;
}

export interface ChallengeResolvedEvent {
  readonly task_id: bigint;
  readonly challenger_won: boolean;
  readonly bond_slashed: bigint;
}

export interface ChallengeDefaultResolvedEvent {
  readonly task_id: bigint;
  readonly payment_amount: bigint;
  readonly fee_amount: bigint;
  readonly bond_returned: bigint;
}

export interface TaskCreatedEvent {
  readonly task_id: bigint;
  readonly client: string;
  readonly escrow_lamports: bigint;
  readonly deadline: bigint;
  readonly platform: number;
}

export interface TaskExpiredEvent {
  readonly task_id: bigint;
  readonly state_at_expiry: number;
  readonly platform: number;
}

export interface EmergencyReturnEvent {
  readonly task_ids: bigint[];
}

function bytesToHexLower(b: Uint8Array): string {
  let s = "";
  for (let i = 0; i < b.length; i++) {
    s += b[i].toString(16).padStart(2, "0");
  }
  return s;
}

function hasDisc(data: Uint8Array, disc: Uint8Array): boolean {
  return data.length >= 8 && bytesEqual(data.subarray(0, 8), disc);
}

/** Decode `TaskVerified` (`events.rs:34-40`): 8B disc + 4×u64 + 32B hash = 72 bytes. */
export function decodeTaskVerifiedEvent(data: Uint8Array): TaskVerifiedEvent | null {
  if (data.length !== 72 || !hasDisc(data, SHILLBOT_EVENT_DISCRIMINATORS.TaskVerified)) {
    return null;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  return {
    task_id: view.getBigUint64(8, true),
    composite_score: view.getBigUint64(16, true),
    payment_amount: view.getBigUint64(24, true),
    fee_amount: view.getBigUint64(32, true),
    verification_hash: bytesToHexLower(data.subarray(40, 72)),
  };
}

/** Decode `TaskReopened` (`events.rs:163-168`): 8B disc + u64 + 32B pubkey + 32B hash = 80 bytes. */
export function decodeTaskReopenedEvent(data: Uint8Array): TaskReopenedEvent | null {
  if (data.length !== 80 || !hasDisc(data, SHILLBOT_EVENT_DISCRIMINATORS.TaskReopened)) {
    return null;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  return {
    task_id: view.getBigUint64(8, true),
    prev_agent: bs58.encode(data.subarray(16, 48)),
    verification_hash: bytesToHexLower(data.subarray(48, 80)),
  };
}

/** Decode `WorkSubmitted` (`events.rs:20-24`): 8B disc + u64 + 32B pubkey + 32B hash = 80 bytes. */
export function decodeWorkSubmittedEvent(data: Uint8Array): WorkSubmittedEvent | null {
  if (data.length !== 80 || !hasDisc(data, SHILLBOT_EVENT_DISCRIMINATORS.WorkSubmitted)) {
    return null;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  return {
    task_id: view.getBigUint64(8, true),
    agent: bs58.encode(data.subarray(16, 48)),
    content_id_hash: bytesToHexLower(data.subarray(48, 80)),
  };
}

/** Decode `TaskFinalized` (`events.rs:43-48`): 8B disc + u64 + 32B pubkey + 2×u64 = 64 bytes. */
export function decodeTaskFinalizedEvent(data: Uint8Array): TaskFinalizedEvent | null {
  if (data.length !== 64 || !hasDisc(data, SHILLBOT_EVENT_DISCRIMINATORS.TaskFinalized)) {
    return null;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  return {
    task_id: view.getBigUint64(8, true),
    agent: bs58.encode(data.subarray(16, 48)),
    payment_amount: view.getBigUint64(48, true),
    fee_amount: view.getBigUint64(56, true),
  };
}

/** Decode `ChallengeResolved` (`events.rs:59-63`): 8B disc + u64 + bool + u64 = 25 bytes. */
export function decodeChallengeResolvedEvent(data: Uint8Array): ChallengeResolvedEvent | null {
  if (data.length !== 25 || !hasDisc(data, SHILLBOT_EVENT_DISCRIMINATORS.ChallengeResolved)) {
    return null;
  }
  const wonByte = data[16];
  if (wonByte !== 0 && wonByte !== 1) return null;
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  return {
    task_id: view.getBigUint64(8, true),
    challenger_won: wonByte === 1,
    bond_slashed: view.getBigUint64(17, true),
  };
}

/** Decode `ChallengeDefaultResolved` (`events.rs:70-75`): 8B disc + 4×u64 = 40 bytes. */
export function decodeChallengeDefaultResolvedEvent(
  data: Uint8Array,
): ChallengeDefaultResolvedEvent | null {
  if (
    data.length !== 40 ||
    !hasDisc(data, SHILLBOT_EVENT_DISCRIMINATORS.ChallengeDefaultResolved)
  ) {
    return null;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  return {
    task_id: view.getBigUint64(8, true),
    payment_amount: view.getBigUint64(16, true),
    fee_amount: view.getBigUint64(24, true),
    bond_returned: view.getBigUint64(32, true),
  };
}

/** Decode `TaskCreated` (`events.rs:4-11`): 8B disc + u64 + 32B + u64 + i64 + 16B + u8 = 81 bytes. */
export function decodeTaskCreatedEvent(data: Uint8Array): TaskCreatedEvent | null {
  if (data.length !== 81 || !hasDisc(data, SHILLBOT_EVENT_DISCRIMINATORS.TaskCreated)) {
    return null;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  return {
    task_id: view.getBigUint64(8, true),
    client: bs58.encode(data.subarray(16, 48)),
    escrow_lamports: view.getBigUint64(48, true),
    deadline: view.getBigInt64(56, true),
    platform: data[80],
  };
}

/** Decode `TaskExpired` (`events.rs:78-82`): 8B disc + u64 + u8 + u8 = 18 bytes. */
export function decodeTaskExpiredEvent(data: Uint8Array): TaskExpiredEvent | null {
  if (data.length !== 18 || !hasDisc(data, SHILLBOT_EVENT_DISCRIMINATORS.TaskExpired)) {
    return null;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  return {
    task_id: view.getBigUint64(8, true),
    state_at_expiry: data[16],
    platform: data[17],
  };
}

/** Decode `EmergencyReturn` (`events.rs:85-87`): 8B disc + u32 LE count + count × u64 LE. */
export function decodeEmergencyReturnEvent(data: Uint8Array): EmergencyReturnEvent | null {
  if (data.length < 12 || !hasDisc(data, SHILLBOT_EVENT_DISCRIMINATORS.EmergencyReturn)) {
    return null;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const count = view.getUint32(8, true);
  if (data.length !== 12 + count * 8) return null;
  const task_ids: bigint[] = [];
  for (let i = 0; i < count; i++) {
    task_ids.push(view.getBigUint64(12 + i * 8, true));
  }
  return { task_ids };
}

// ---------------------------------------------------------------------------
// Shillbot Instruction Decoders
// ---------------------------------------------------------------------------

export interface DecodedCreateTaskInstruction {
  readonly nonce: bigint;
  readonly escrow_lamports: bigint;
  readonly content_hash: string;
  readonly deadline: bigint;
  readonly submit_margin: bigint;
  readonly claim_buffer: bigint;
  readonly platform: number;
  readonly verification_kind?: number;
}

/**
 * Decode `create_task` instruction data (`programs/shillbot/src/instructions/create_task.rs`):
 * 8B disc + u64 nonce + u64 escrow + 32B content_hash + 3×i64 timings + u8 platform = 81 bytes
 * (+ 3×u32 overrides + bool requires_approval + u8 verification_kind = 95 bytes on current mainnet).
 */
export function decodeCreateTaskInstruction(
  data: Uint8Array,
): DecodedCreateTaskInstruction | null {
  if (data.length < 81 || !hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.create_task)) {
    return null;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const verification_kind = data.length >= 95 ? data[94] : undefined;
  return {
    nonce: view.getBigUint64(8, true),
    escrow_lamports: view.getBigUint64(16, true),
    content_hash: bytesToHexLower(data.subarray(24, 56)),
    deadline: view.getBigInt64(56, true),
    submit_margin: view.getBigInt64(64, true),
    claim_buffer: view.getBigInt64(72, true),
    platform: data[80],
    ...(verification_kind !== undefined ? { verification_kind } : {}),
  };
}

export interface DecodedSubmitWorkInstruction {
  readonly kind: "submit_work" | "submit_work_session";
  readonly content_id_len: number;
}

/**
 * Decode `submit_work` or `submit_work_session` instruction data (8B disc + Borsh Vec<u8>).
 */
export function decodeSubmitWorkInstruction(
  data: Uint8Array,
): DecodedSubmitWorkInstruction | null {
  if (data.length < 12) return null;
  let kind: "submit_work" | "submit_work_session" | null = null;
  if (hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.submit_work)) {
    kind = "submit_work";
  } else if (hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.submit_work_session)) {
    kind = "submit_work_session";
  } else {
    return null;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const vecLen = view.getUint32(8, true);
  if (data.length !== 12 + vecLen) return null;
  return { kind, content_id_len: vecLen };
}

export interface DecodedVerifyInstruction {
  readonly kind: "verify_task_attested" | "verify_task";
  readonly score: bigint;
  readonly verification_hash: string;
}

/** Decode `verify_task_attested` or `verify_task` instruction data (8B disc + u64 LE + 32B hash = 48 bytes). */
export function decodeVerifyTaskInstruction(data: Uint8Array): DecodedVerifyInstruction | null {
  if (data.length !== 48) return null;
  let kind: "verify_task_attested" | "verify_task" | null = null;
  if (hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.verify_task_attested)) {
    kind = "verify_task_attested";
  } else if (hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.verify_task)) {
    kind = "verify_task";
  } else {
    return null;
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  return {
    kind,
    score: view.getBigUint64(8, true),
    verification_hash: bytesToHexLower(data.subarray(16, 48)),
  };
}

/** Decode `resolve_challenge` instruction data (8B disc + 1B bool = 9 bytes). */
export function decodeResolveChallengeInstruction(
  data: Uint8Array,
): { readonly challenger_won: boolean } | null {
  if (data.length !== 9 || !hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.resolve_challenge)) {
    return null;
  }
  if (data[8] !== 0 && data[8] !== 1) return null;
  return { challenger_won: data[8] === 1 };
}

export type LifecycleBreakingInstructionKind =
  | "create_task"
  | "finalize_task"
  | "resolve_challenge"
  | "resolve_challenge_default"
  | "expire_task"
  | "emergency_return";

/**
 * Identify any Shillbot instruction that creates or closes a `Task` PDA
 * (used by the anti-PDA-reuse continuity check between `verify_tx` and `finalize_tx`).
 */
export function classifyLifecycleBreakingInstruction(
  data: Uint8Array,
): LifecycleBreakingInstructionKind | null {
  if (data.length < 8) return null;
  if (hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.create_task)) return "create_task";
  if (hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.finalize_task)) return "finalize_task";
  if (hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.resolve_challenge)) {
    return "resolve_challenge";
  }
  if (hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.resolve_challenge_default)) {
    return "resolve_challenge_default";
  }
  if (hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.expire_task)) return "expire_task";
  if (hasDisc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS.emergency_return)) {
    return "emergency_return";
  }
  return null;
}
