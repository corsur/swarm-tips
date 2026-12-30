"""SVM invoke-stack log parser & Shillbot Anchor event/instruction decoders.

Mirrors ``sdk/client/src/vow/events.ts`` byte-for-byte.
"""

from __future__ import annotations

import base64
import re
import struct
from dataclasses import dataclass
from typing import Dict, List, Optional, Sequence, Tuple

import base58

from .discriminator import (
    anchor_event_discriminator,
    anchor_instruction_discriminator,
)

_INVOKE_LINE_RE = re.compile(r"^Program ([1-9A-HJ-NP-Za-km-z]{32,44}) invoke \[([1-9]\d*)\]$")
_SUCCESS_LINE_RE = re.compile(r"^Program ([1-9A-HJ-NP-Za-km-z]{32,44}) success$")
_FAILED_LINE_RE = re.compile(r"^Program ([1-9A-HJ-NP-Za-km-z]{32,44}) failed: ")
_PROGRAM_DATA_PREFIX = "Program data: "

SOLANA_PRECOMPILE_PROGRAM_IDS = frozenset(
    {
        "Ed25519SigVerify111111111111111111111111111",
        "KeccakSecp256k11111111111111111111111111111",
        "Secp256r1SigVerify1111111111111111111111111",
    }
)


@dataclass(frozen=True)
class ParsedProgramDataEvent:
    program_id: str
    depth: int
    top_level_index: int
    data: bytes
    cpi_ordinal: Optional[int] = None


@dataclass(frozen=True)
class ProgramLogParseResult:
    ok: bool
    events: Tuple[ParsedProgramDataEvent, ...] = ()
    reason: Optional[str] = None
    detail: Optional[str] = None


def parse_program_log_events(
    log_messages: Optional[Sequence[str]],
    target_program_id: Optional[str] = None,
    top_level_program_ids: Optional[Sequence[str]] = None,
) -> ProgramLogParseResult:
    """Parse Solana ``meta.logMessages`` with strict SVM invoke-stack tracking."""
    if not isinstance(log_messages, (list, tuple)):
        return ProgramLogParseResult(
            ok=False,
            reason="logs_truncated",
            detail="Transaction meta.logMessages missing or empty",
        )
    if len(log_messages) == 0:
        if (
            top_level_program_ids is not None
            and len(top_level_program_ids) > 0
            and all(pid in SOLANA_PRECOMPILE_PROGRAM_IDS for pid in top_level_program_ids)
        ):
            return ProgramLogParseResult(ok=True, events=())
        return ProgramLogParseResult(
            ok=False,
            reason="logs_truncated",
            detail="Transaction meta.logMessages missing or empty",
        )

    stack: List[str] = []
    frame_cpi_ordinal: List[int] = []
    cpi_ordinal_by_program: Dict[str, int] = {}
    events: List[ParsedProgramDataEvent] = []
    top_level_index = -1
    ix_cursor = 0

    for line in log_messages:
        if not isinstance(line, str):
            continue
        if line == "Log truncated" or line.strip() == "Log truncated":
            return ProgramLogParseResult(
                ok=False,
                reason="logs_truncated",
                detail="SVM runtime reported Log truncated",
            )

        m = _INVOKE_LINE_RE.match(line)
        if m:
            prog_id = m.group(1)
            depth = int(m.group(2))
            if depth != len(stack) + 1:
                return ProgramLogParseResult(
                    ok=False,
                    reason="malformed_invoke_stack",
                    detail=f"Invoke depth {depth} disagrees with stack length {len(stack)}",
                )
            if len(stack) == 0:
                if top_level_program_ids is not None:
                    while (
                        ix_cursor < len(top_level_program_ids)
                        and top_level_program_ids[ix_cursor] in SOLANA_PRECOMPILE_PROGRAM_IDS
                        and top_level_program_ids[ix_cursor] != prog_id
                    ):
                        ix_cursor += 1
                    if (
                        ix_cursor >= len(top_level_program_ids)
                        or top_level_program_ids[ix_cursor] != prog_id
                    ):
                        return ProgramLogParseResult(
                            ok=False,
                            reason="malformed_invoke_stack",
                            detail=(
                                f"Top-level invoke program {prog_id} does not match expected "
                                f"instruction program at cursor {ix_cursor}"
                            ),
                        )
                    top_level_index = ix_cursor
                    ix_cursor += 1
                else:
                    top_level_index += 1
                stack.append(prog_id)
                cpi_ordinal_by_program.clear()
                frame_cpi_ordinal.append(-1)
            else:
                stack.append(prog_id)
                ord_val = cpi_ordinal_by_program.get(prog_id, 0)
                cpi_ordinal_by_program[prog_id] = ord_val + 1
                frame_cpi_ordinal.append(ord_val)
            continue

        m = _SUCCESS_LINE_RE.match(line)
        if m:
            prog_id = m.group(1)
            if not stack or stack[-1] != prog_id:
                return ProgramLogParseResult(
                    ok=False,
                    reason="malformed_invoke_stack",
                    detail=f"Program {prog_id} success without matching invoke frame",
                )
            stack.pop()
            frame_cpi_ordinal.pop()
            continue

        m = _FAILED_LINE_RE.match(line)
        if m:
            prog_id = m.group(1)
            if not stack or stack[-1] != prog_id:
                return ProgramLogParseResult(
                    ok=False,
                    reason="malformed_invoke_stack",
                    detail=f"Program {prog_id} failed without matching invoke frame",
                )
            stack.pop()
            frame_cpi_ordinal.pop()
            continue

        if line.startswith(_PROGRAM_DATA_PREFIX):
            if not stack:
                return ProgramLogParseResult(
                    ok=False,
                    reason="malformed_invoke_stack",
                    detail="Program data emitted outside any program invoke frame",
                )
            active_prog = stack[-1]
            if target_program_id is None or active_prog == target_program_id:
                b64 = line[len(_PROGRAM_DATA_PREFIX) :].strip()
                try:
                    raw = base64.b64decode(b64)
                except Exception:
                    raw = b""
                cpi_ord = frame_cpi_ordinal[-1]
                events.append(
                    ParsedProgramDataEvent(
                        program_id=active_prog,
                        depth=len(stack),
                        top_level_index=top_level_index,
                        data=raw,
                        cpi_ordinal=cpi_ord if cpi_ord >= 0 else None,
                    )
                )

    if stack:
        return ProgramLogParseResult(
            ok=False,
            reason="malformed_invoke_stack",
            detail=f"Unclosed invoke stack frame(s): {' -> '.join(stack)}",
        )

    if top_level_program_ids is not None:
        for i in range(ix_cursor, len(top_level_program_ids)):
            if top_level_program_ids[i] not in SOLANA_PRECOMPILE_PROGRAM_IDS:
                return ProgramLogParseResult(
                    ok=False,
                    reason="logs_truncated",
                    detail=(
                        f"Missing invoke log for non-precompile instruction {i} "
                        f"({top_level_program_ids[i]})"
                    ),
                )

    return ProgramLogParseResult(ok=True, events=tuple(events))


SHILLBOT_EVENT_DISCRIMINATORS = {
    "TaskCreated": anchor_event_discriminator("TaskCreated"),
    "WorkSubmitted": anchor_event_discriminator("WorkSubmitted"),
    "TaskVerified": anchor_event_discriminator("TaskVerified"),
    "TaskReopened": anchor_event_discriminator("TaskReopened"),
    "TaskFinalized": anchor_event_discriminator("TaskFinalized"),
    "ChallengeResolved": anchor_event_discriminator("ChallengeResolved"),
    "ChallengeDefaultResolved": anchor_event_discriminator("ChallengeDefaultResolved"),
    "TaskExpired": anchor_event_discriminator("TaskExpired"),
    "EmergencyReturn": anchor_event_discriminator("EmergencyReturn"),
}

SHILLBOT_INSTRUCTION_DISCRIMINATORS = {
    "create_task": anchor_instruction_discriminator("create_task"),
    "submit_work": anchor_instruction_discriminator("submit_work"),
    "submit_work_session": anchor_instruction_discriminator("submit_work_session"),
    "verify_task": anchor_instruction_discriminator("verify_task"),
    "verify_task_attested": anchor_instruction_discriminator("verify_task_attested"),
    "finalize_task": anchor_instruction_discriminator("finalize_task"),
    "resolve_challenge": anchor_instruction_discriminator("resolve_challenge"),
    "resolve_challenge_default": anchor_instruction_discriminator("resolve_challenge_default"),
    "expire_task": anchor_instruction_discriminator("expire_task"),
    "emergency_return": anchor_instruction_discriminator("emergency_return"),
}


@dataclass(frozen=True)
class TaskVerifiedEvent:
    task_id: int
    composite_score: int
    payment_amount: int
    fee_amount: int
    verification_hash: str


@dataclass(frozen=True)
class TaskReopenedEvent:
    task_id: int
    prev_agent: str
    verification_hash: str


@dataclass(frozen=True)
class WorkSubmittedEvent:
    task_id: int
    agent: str
    content_id_hash: str


@dataclass(frozen=True)
class TaskFinalizedEvent:
    task_id: int
    agent: str
    payment_amount: int
    fee_amount: int


@dataclass(frozen=True)
class ChallengeResolvedEvent:
    task_id: int
    challenger_won: bool
    bond_slashed: int


@dataclass(frozen=True)
class ChallengeDefaultResolvedEvent:
    task_id: int
    payment_amount: int
    fee_amount: int
    bond_returned: int


@dataclass(frozen=True)
class TaskCreatedEvent:
    task_id: int
    client: str
    escrow_lamports: int
    deadline: int
    platform: int


@dataclass(frozen=True)
class TaskExpiredEvent:
    task_id: int
    state_at_expiry: int
    platform: int


@dataclass(frozen=True)
class EmergencyReturnEvent:
    task_ids: Tuple[int, ...]


@dataclass(frozen=True)
class DecodedCreateTaskInstruction:
    nonce: int
    escrow_lamports: int
    content_hash: str
    deadline: int
    submit_margin: int
    claim_buffer: int
    platform: int
    verification_kind: Optional[int] = None


@dataclass(frozen=True)
class DecodedSubmitWorkInstruction:
    kind: str  # "submit_work" | "submit_work_session"
    content_id_len: int


@dataclass(frozen=True)
class DecodedVerifyInstruction:
    kind: str  # "verify_task_attested" | "verify_task"
    score: int
    verification_hash: str


def _has_disc(data: bytes, disc: bytes) -> bool:
    return len(data) >= 8 and data[:8] == disc


def decode_task_verified_event(data: bytes) -> Optional[TaskVerifiedEvent]:
    if len(data) != 72 or not _has_disc(data, SHILLBOT_EVENT_DISCRIMINATORS["TaskVerified"]):
        return None
    task_id, score, payment, fee = struct.unpack_from("<QQQQ", data, 8)
    return TaskVerifiedEvent(
        task_id=task_id,
        composite_score=score,
        payment_amount=payment,
        fee_amount=fee,
        verification_hash=data[40:72].hex(),
    )


def decode_task_reopened_event(data: bytes) -> Optional[TaskReopenedEvent]:
    """Decode ``TaskReopened`` (``events.rs:163-168``): 8B disc + u64 + 32B pubkey + 32B hash = 80 bytes."""
    if len(data) != 80 or not _has_disc(data, SHILLBOT_EVENT_DISCRIMINATORS["TaskReopened"]):
        return None
    task_id = struct.unpack_from("<Q", data, 8)[0]
    return TaskReopenedEvent(
        task_id=task_id,
        prev_agent=base58.b58encode(data[16:48]).decode("ascii"),
        verification_hash=data[48:80].hex(),
    )


def decode_work_submitted_event(data: bytes) -> Optional[WorkSubmittedEvent]:
    if len(data) != 80 or not _has_disc(data, SHILLBOT_EVENT_DISCRIMINATORS["WorkSubmitted"]):
        return None
    task_id = struct.unpack_from("<Q", data, 8)[0]
    return WorkSubmittedEvent(
        task_id=task_id,
        agent=base58.b58encode(data[16:48]).decode("ascii"),
        content_id_hash=data[48:80].hex(),
    )


def decode_task_finalized_event(data: bytes) -> Optional[TaskFinalizedEvent]:
    if len(data) != 64 or not _has_disc(data, SHILLBOT_EVENT_DISCRIMINATORS["TaskFinalized"]):
        return None
    task_id = struct.unpack_from("<Q", data, 8)[0]
    payment, fee = struct.unpack_from("<QQ", data, 48)
    return TaskFinalizedEvent(
        task_id=task_id,
        agent=base58.b58encode(data[16:48]).decode("ascii"),
        payment_amount=payment,
        fee_amount=fee,
    )


def decode_challenge_resolved_event(data: bytes) -> Optional[ChallengeResolvedEvent]:
    if len(data) != 25 or not _has_disc(data, SHILLBOT_EVENT_DISCRIMINATORS["ChallengeResolved"]):
        return None
    won = data[16]
    if won not in (0, 1):
        return None
    task_id = struct.unpack_from("<Q", data, 8)[0]
    bond_slashed = struct.unpack_from("<Q", data, 17)[0]
    return ChallengeResolvedEvent(
        task_id=task_id,
        challenger_won=(won == 1),
        bond_slashed=bond_slashed,
    )


def decode_challenge_default_resolved_event(data: bytes) -> Optional[ChallengeDefaultResolvedEvent]:
    if len(data) != 40 or not _has_disc(data, SHILLBOT_EVENT_DISCRIMINATORS["ChallengeDefaultResolved"]):
        return None
    task_id, payment, fee, bond_ret = struct.unpack_from("<QQQQ", data, 8)
    return ChallengeDefaultResolvedEvent(
        task_id=task_id,
        payment_amount=payment,
        fee_amount=fee,
        bond_returned=bond_ret,
    )


def decode_task_created_event(data: bytes) -> Optional[TaskCreatedEvent]:
    if len(data) != 81 or not _has_disc(data, SHILLBOT_EVENT_DISCRIMINATORS["TaskCreated"]):
        return None
    task_id = struct.unpack_from("<Q", data, 8)[0]
    client = base58.b58encode(data[16:48]).decode("ascii")
    escrow = struct.unpack_from("<Q", data, 48)[0]
    deadline = struct.unpack_from("<q", data, 56)[0]
    platform = data[80]
    return TaskCreatedEvent(
        task_id=task_id,
        client=client,
        escrow_lamports=escrow,
        deadline=deadline,
        platform=platform,
    )


def decode_task_expired_event(data: bytes) -> Optional[TaskExpiredEvent]:
    if len(data) != 18 or not _has_disc(data, SHILLBOT_EVENT_DISCRIMINATORS["TaskExpired"]):
        return None
    task_id = struct.unpack_from("<Q", data, 8)[0]
    return TaskExpiredEvent(
        task_id=task_id,
        state_at_expiry=data[16],
        platform=data[17],
    )


def decode_emergency_return_event(data: bytes) -> Optional[EmergencyReturnEvent]:
    if len(data) < 12 or not _has_disc(data, SHILLBOT_EVENT_DISCRIMINATORS["EmergencyReturn"]):
        return None
    count = struct.unpack_from("<I", data, 8)[0]
    if len(data) != 12 + count * 8:
        return None
    task_ids = tuple(struct.unpack_from("<Q", data, 12 + i * 8)[0] for i in range(count))
    return EmergencyReturnEvent(task_ids=task_ids)


def decode_create_task_instruction(data: bytes) -> Optional[DecodedCreateTaskInstruction]:
    if len(data) < 81 or not _has_disc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS["create_task"]):
        return None
    nonce, escrow = struct.unpack_from("<QQ", data, 8)
    content_hash = data[24:56].hex()
    deadline, submit_margin, claim_buffer = struct.unpack_from("<qqq", data, 56)
    platform = data[80]
    vk = data[94] if len(data) >= 95 else None
    return DecodedCreateTaskInstruction(
        nonce=nonce,
        escrow_lamports=escrow,
        content_hash=content_hash,
        deadline=deadline,
        submit_margin=submit_margin,
        claim_buffer=claim_buffer,
        platform=platform,
        verification_kind=vk,
    )


def decode_submit_work_instruction(data: bytes) -> Optional[DecodedSubmitWorkInstruction]:
    if len(data) < 12:
        return None
    if _has_disc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS["submit_work"]):
        kind = "submit_work"
    elif _has_disc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS["submit_work_session"]):
        kind = "submit_work_session"
    else:
        return None
    vec_len = struct.unpack_from("<I", data, 8)[0]
    if len(data) != 12 + vec_len:
        return None
    return DecodedSubmitWorkInstruction(kind=kind, content_id_len=vec_len)


def decode_verify_task_instruction(data: bytes) -> Optional[DecodedVerifyInstruction]:
    if len(data) != 48:
        return None
    if _has_disc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS["verify_task_attested"]):
        kind = "verify_task_attested"
    elif _has_disc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS["verify_task"]):
        kind = "verify_task"
    else:
        return None
    score = struct.unpack_from("<Q", data, 8)[0]
    return DecodedVerifyInstruction(
        kind=kind,
        score=score,
        verification_hash=data[16:48].hex(),
    )


def decode_resolve_challenge_instruction(data: bytes) -> Optional[bool]:
    """Return ``challenger_won`` bool if valid ``resolve_challenge`` ix data, else ``None``."""
    if len(data) != 9 or not _has_disc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS["resolve_challenge"]):
        return None
    if data[8] not in (0, 1):
        return None
    return data[8] == 1


def classify_lifecycle_breaking_instruction(data: bytes) -> Optional[str]:
    if len(data) < 8:
        return None
    for name in (
        "create_task",
        "finalize_task",
        "resolve_challenge",
        "resolve_challenge_default",
        "expire_task",
        "emergency_return",
    ):
        if _has_disc(data, SHILLBOT_INSTRUCTION_DISCRIMINATORS[name]):
            return name
    return None
