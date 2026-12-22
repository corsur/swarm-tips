"""Shillbot ``Task`` & ``GlobalState`` decoders, PDA derivation, and state resolver.

Mirrors ``programs/shillbot/src/state/{task,global}.rs`` and
``sdk/client/src/vow/decoders/shillbot.ts``.
"""

from __future__ import annotations

import struct
from dataclasses import dataclass
from typing import Optional, Union

import base58

from ..crypto import find_program_address
from ..types import DecodedAccount, ProtocolHandler

SHILLBOT_PROGRAM_ID = "2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi"
SHILLBOT_SCORE_MAX = 1_000_000

_TASK_PDA_SEED = b"task"
_GLOBAL_STATE_PDA_SEED = b"shillbot_global"


@dataclass(frozen=True)
class ShillbotGlobalState:
    authority: str
    treasury: str
    oracle_authority: str
    switchboard_feed: str


def decode_shillbot_task(data: bytes, account_kind: str) -> DecodedAccount:
    if account_kind != "Task":
        raise ValueError(
            f'decode_shillbot_task only handles account_kind="Task", got "{account_kind}"'
        )
    if len(data) < 286:
        raise ValueError(
            f"Shillbot Task body too short: {len(data)} bytes "
            f"(need >= 286 for the VOW-relevant fields)"
        )

    task_id = struct.unpack_from("<Q", data, 0)[0]
    client = base58.b58encode(data[8:40]).decode("ascii")
    agent = base58.b58encode(data[40:72]).decode("ascii")
    state = data[72]
    platform = data[73]
    content_hash = data[82:114].hex()
    content_id_hash = data[114:146].hex()
    composite_score = struct.unpack_from("<Q", data, 162)[0]
    payment_amount = struct.unpack_from("<Q", data, 170)[0]
    fee_amount = struct.unpack_from("<Q", data, 178)[0]
    verified_at = struct.unpack_from("<q", data, 226)[0]
    verification_hash = data[254:286].hex()
    verification_kind = data[287] if len(data) >= 288 else None

    return DecodedAccount(
        task_id=task_id,
        client=client,
        agent=agent,
        state=state,
        composite_score=composite_score,
        verified_at=verified_at,
        verification_hash=verification_hash,
        content_hash=content_hash,
        content_id_hash=content_id_hash,
        platform=platform,
        payment_amount=payment_amount,
        fee_amount=fee_amount,
        verification_kind=verification_kind,
    )


def decode_shillbot_global_state(data: bytes) -> ShillbotGlobalState:
    """Decode Shillbot ``GlobalState`` body (bytes AFTER 8-byte Anchor discriminator)."""
    if len(data) < 186:
        raise ValueError(
            f"Shillbot GlobalState body too short: {len(data)} bytes (need >= 186)"
        )
    return ShillbotGlobalState(
        authority=base58.b58encode(data[8:40]).decode("ascii"),
        treasury=base58.b58encode(data[40:72]).decode("ascii"),
        oracle_authority=base58.b58encode(data[119:151]).decode("ascii"),
        switchboard_feed=base58.b58encode(data[154:186]).decode("ascii"),
    )


def derive_shillbot_task_pda(
    task_id: Union[int, str],
    client: str,
    program_id: str = SHILLBOT_PROGRAM_ID,
) -> str:
    """Derive ``PDA(["task", u64_le(task_id), client], program_id)``."""
    tid = int(task_id) if isinstance(task_id, str) else task_id
    id_bytes = struct.pack("<Q", tid)
    client_bytes = base58.b58decode(client)
    if len(client_bytes) != 32:
        raise ValueError(f"client must decode to 32 bytes, got {len(client_bytes)}")
    pda, _ = find_program_address([_TASK_PDA_SEED, id_bytes, client_bytes], program_id)
    return pda


def derive_shillbot_global_state_pda(program_id: str = SHILLBOT_PROGRAM_ID) -> str:
    """Derive ``PDA(["shillbot_global"], program_id)``."""
    pda, _ = find_program_address([_GLOBAL_STATE_PDA_SEED], program_id)
    return pda


_SHILLBOT_STATE_NAMES = {
    0: "open",
    1: "claimed",
    2: "submitted",
    3: "verified",
    4: "finalized",
    5: "disputed",
    6: "resolved",
    7: "approved",
}


def resolve_shillbot_state(state: int, account_kind: str) -> Optional[str]:
    if account_kind != "Task":
        return None
    return _SHILLBOT_STATE_NAMES.get(state)


def shillbot_valid_states(account_kind: str):
    """Shillbot's live-PDA "states valid for attestation" policy: only Verified."""
    if account_kind != "Task":
        return ()
    return ("verified",)


SHILLBOT_PROTOCOL = ProtocolHandler(
    decode=decode_shillbot_task,
    resolve_state=resolve_shillbot_state,
    valid_states=shillbot_valid_states,
    program_id=SHILLBOT_PROGRAM_ID,
    score_max=SHILLBOT_SCORE_MAX,
)
