"""extension-registry ``Extension`` account decoder & PDA/verifier helpers.

Mirrors ``programs/extension-registry/src/state/extension.rs`` and
``sdk/client/src/vow/decoders/extension.ts``.

Body offsets (after the 8-byte Anchor discriminator):

    off  size  field
      0    32  extender            (Pubkey)
     32    32  recipient           (Pubkey)
     64     1  extension_type      (u8)
     65     8  bond_lamports       (u64 LE)
     73     8  created_at          (i64 LE, unix seconds)
     81     1  bump                (u8)
     82     8  unbond_requested_at (i64 LE, 0 while actively bonded)
     90     8  _reserved           (skipped)

Body = 98 bytes; full account (with discriminator) = 106 = ``Extension::SPACE``.
"""

from __future__ import annotations

import struct
from dataclasses import dataclass
from typing import Optional

import base58

from ..crypto import find_program_address
from ..types import DecodedAccount, ProtocolHandler

EXTENSION_REGISTRY_PROGRAM_ID = "H7whziapWzGDH1b3QQzxno69TD4braekyBZhfjNGof4j"

#: Anchor account name (-> discriminator ``sha256("account:Extension")[0:8]``).
EXTENSION_ACCOUNT_KIND = "Extension"

#: Minimum body length carrying every decoded field (through ``bump``).
EXTENSION_MIN_BODY_LEN = 82

#: A live Extension with ``unbond_requested_at == 0`` is ``"active"``.
EXTENSION_ACTIVE_STATE = "active"
EXTENSION_UNBONDING_STATE = "unbonding"

#: Canonical sentinel values for VOW v1 fields not anchored on-chain by ``Extension``.
EXTENSION_CANONICAL_TASK_ID = "0"
EXTENSION_ZERO_HASH = "0" * 64

_EXTENSION_PDA_SEED = b"extension"

_EXTENSION_TYPE_NAMES = {
    0: "capability_validation",
    1: "mentorship",
    2: "sponsorship",
    3: "validation",
}


@dataclass(frozen=True)
class ExtensionRecord:
    extender: str
    recipient: str
    extension_type: int
    bond_lamports: int
    created_at: int
    bump: int
    unbond_requested_at: int = 0


def decode_extension(data: bytes, account_kind: str) -> ExtensionRecord:
    """Decode an ``Extension`` account body (bytes AFTER the discriminator)."""
    if account_kind != EXTENSION_ACCOUNT_KIND:
        raise ValueError(
            f'decode_extension only handles account_kind="Extension", got "{account_kind}"'
        )
    if len(data) < EXTENSION_MIN_BODY_LEN:
        raise ValueError(
            f"Extension body too short: {len(data)} bytes "
            f"(need >= {EXTENSION_MIN_BODY_LEN})"
        )
    unbond_requested_at = struct.unpack_from("<q", data, 82)[0] if len(data) >= 90 else 0
    return ExtensionRecord(
        extender=base58.b58encode(data[0:32]).decode("ascii"),
        recipient=base58.b58encode(data[32:64]).decode("ascii"),
        extension_type=data[64],
        bond_lamports=struct.unpack_from("<Q", data, 65)[0],
        created_at=struct.unpack_from("<q", data, 73)[0],
        bump=data[81],
        unbond_requested_at=unbond_requested_at,
    )


def resolve_extension_type(extension_type: int) -> Optional[str]:
    """Extension-type discriminant -> name (constants.rs taxonomy)."""
    return _EXTENSION_TYPE_NAMES.get(extension_type)


def resolve_extension_state(state: int, account_kind: str = EXTENSION_ACCOUNT_KIND) -> Optional[str]:
    """Map synthetic Extension state byte (0 = active, 1 = unbonding) -> name."""
    if account_kind != EXTENSION_ACCOUNT_KIND:
        return None
    if state == 0:
        return EXTENSION_ACTIVE_STATE
    if state == 1:
        return EXTENSION_UNBONDING_STATE
    return None


def extension_valid_states(account_kind: str):
    if account_kind != EXTENSION_ACCOUNT_KIND:
        return ()
    return (EXTENSION_ACTIVE_STATE,)


def derive_extension_pda(
    extender: str,
    recipient: str,
    program_id: str = EXTENSION_REGISTRY_PROGRAM_ID,
) -> str:
    """Derive ``PDA(["extension", extender, recipient], program_id)``."""
    ext_bytes = base58.b58decode(extender)
    rec_bytes = base58.b58decode(recipient)
    if len(ext_bytes) != 32 or len(rec_bytes) != 32:
        raise ValueError("extender and recipient must decode to 32 bytes")
    pda, _ = find_program_address([_EXTENSION_PDA_SEED, ext_bytes, rec_bytes], program_id)
    return pda


def decode_extension_as_vow_account(data: bytes, account_kind: str) -> DecodedAccount:
    """Adapt an on-chain ``Extension`` record to ``DecodedAccount`` for VOW verification."""
    rec = decode_extension(data, account_kind)
    return DecodedAccount(
        task_id=0,
        client=rec.extender,
        agent=rec.recipient,
        state=1 if rec.unbond_requested_at != 0 else 0,
        composite_score=rec.bond_lamports,
        verified_at=rec.created_at,
        verification_hash=EXTENSION_ZERO_HASH,
        content_hash=EXTENSION_ZERO_HASH,
        content_id_hash=EXTENSION_ZERO_HASH,
        platform=rec.extension_type,
    )


# ``score_max`` is ``None`` because on-chain ``Extension`` accounts anchor a variable
# ``u64`` ``bond_lamports`` rather than a fixed score domain; ``verify_extension_on_chain``
# anchors ``score_max`` strictly to ``rec.bond_lamports`` (and enforces any explicit
# ``expected_score_max``).
EXTENSION_PROTOCOL = ProtocolHandler(
    decode=decode_extension_as_vow_account,
    resolve_state=resolve_extension_state,
    valid_states=extension_valid_states,
    program_id=EXTENSION_REGISTRY_PROGRAM_ID,
    score_max=None,
)
