"""Zero-dependency pure-Python cryptographic & Solana wire primitives for VOW v2.

Provides:
* Exact Keccak-256 (0x01 domain padding, matching Ethereum / Rust ``tiny-keccak`` /
  ``@noble/hashes/sha3.js`` — distinct from NIST SHA3-256 which uses 0x06 padding).
* Exact RFC 8032 §5.1.3 Ed25519 compressed point validation & Solana PDA derivation
  (``find_program_address``).
* Solana legacy + v0 wire transaction decoding with ``meta.loadedAddresses`` ALT resolution,
  mirroring ``sdk/client/src/solana/primitives.ts::decodeWireSolanaTransaction``.
"""

from __future__ import annotations

import hashlib
from dataclasses import dataclass
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple

import base58

# ---------------------------------------------------------------------------
# Keccak-256 (FIPS-202 permutation Keccak-f[1600] with Keccak 0x01 padding)
# ---------------------------------------------------------------------------

_MASK64 = (1 << 64) - 1

_KECCAK_RC = (
    0x0000000000000001, 0x0000000000008082, 0x800000000000808A, 0x8000000080008000,
    0x000000000000808B, 0x0000000080000001, 0x8000000080008081, 0x8000000000008009,
    0x000000000000008A, 0x0000000000000088, 0x0000000080008009, 0x000000008000000A,
    0x000000008000808B, 0x800000000000008B, 0x8000000000008089, 0x8000000000008003,
    0x8000000000008002, 0x8000000000000080, 0x000000000000800A, 0x800000008000000A,
    0x8000000080008081, 0x8000000000008080, 0x0000000080000001, 0x8000000080008008,
)

_KECCAK_ROT = (
    (0, 36, 3, 41, 18),
    (1, 44, 10, 45, 2),
    (62, 6, 43, 15, 61),
    (28, 55, 25, 21, 56),
    (27, 20, 39, 8, 14),
)


def _rotl64(val: int, shift: int) -> int:
    if shift == 0:
        return val
    return ((val << shift) | (val >> (64 - shift))) & _MASK64


def _keccak_f1600(state: List[int]) -> None:
    for rc in _KECCAK_RC:
        # Theta
        c = [
            state[x] ^ state[x + 5] ^ state[x + 10] ^ state[x + 15] ^ state[x + 20]
            for x in range(5)
        ]
        d = [c[(x - 1) % 5] ^ _rotl64(c[(x + 1) % 5], 1) for x in range(5)]
        for x in range(5):
            dx = d[x]
            for y in range(5):
                state[x + 5 * y] ^= dx

        # Rho and Pi
        b = [0] * 25
        for x in range(5):
            for y in range(5):
                b[y + 5 * ((2 * x + 3 * y) % 5)] = _rotl64(
                    state[x + 5 * y], _KECCAK_ROT[x][y]
                )

        # Chi
        for y in range(5):
            row = 5 * y
            for x in range(5):
                state[row + x] = b[row + x] ^ (
                    ((~b[row + ((x + 1) % 5)]) & _MASK64) & b[row + ((x + 2) % 5)]
                )

        # Iota
        state[0] ^= rc


def keccak256(data: bytes) -> bytes:
    """Compute Ethereum/Solidity/chain-core Keccak-256 (32-byte digest)."""
    rate = 136  # 1088 bits
    state = [0] * 25

    padded = bytearray(data)
    padded.append(0x01)
    while len(padded) % rate != rate - 1:
        padded.append(0x00)
    padded.append(0x80)

    for offset in range(0, len(padded), rate):
        block = padded[offset : offset + rate]
        for i in range(rate // 8):
            lane = int.from_bytes(block[i * 8 : (i + 1) * 8], "little")
            state[i] ^= lane
        _keccak_f1600(state)

    out = bytearray()
    for i in range(4):
        out.extend(state[i].to_bytes(8, "little"))
    return bytes(out)


# ---------------------------------------------------------------------------
# Ed25519 Curve Check & Solana PDA Derivation
# ---------------------------------------------------------------------------

_ED25519_P = (1 << 255) - 19
_ED25519_D = (-121665 * pow(121666, _ED25519_P - 2, _ED25519_P)) % _ED25519_P
_ED25519_SQRT_M1 = pow(2, (_ED25519_P - 1) // 4, _ED25519_P)
_PDA_MARKER = b"ProgramDerivedAddress"


def is_on_ed25519_curve(bytes32: bytes) -> bool:
    """Return True iff ``bytes32`` decodes to a valid compressed Edwards25519 point."""
    if len(bytes32) != 32:
        return False
    y = int.from_bytes(bytes32, "little") & ((1 << 255) - 1)
    if y >= _ED25519_P:
        return False
    sign = (bytes32[31] >> 7) & 1
    y2 = (y * y) % _ED25519_P
    u = (y2 - 1) % _ED25519_P
    v = (_ED25519_D * y2 + 1) % _ED25519_P
    v3 = pow(v, 3, _ED25519_P)
    v7 = (v3 * v3 % _ED25519_P) * v % _ED25519_P
    x = (u * v3 % _ED25519_P) * pow(u * v7 % _ED25519_P, (_ED25519_P - 5) // 8, _ED25519_P) % _ED25519_P
    vx2 = (v * x * x) % _ED25519_P
    if vx2 == u:
        pass
    elif vx2 == (-u) % _ED25519_P:
        x = (x * _ED25519_SQRT_M1) % _ED25519_P
    else:
        return False
    if x == 0 and sign == 1:
        return False
    return True


def find_program_address(seeds: Sequence[bytes], program_id: str) -> Tuple[str, int]:
    """Derive a canonical Solana Program Derived Address ``(pubkey_b58, bump)``."""
    program_bytes = base58.b58decode(program_id)
    if len(program_bytes) != 32:
        raise ValueError(f"program_id must decode to 32 bytes, got {len(program_bytes)}")
    for seed in seeds:
        if len(seed) > 32:
            raise ValueError(f"PDA seed length exceeds 32 bytes: {len(seed)}")

    for bump in range(255, -1, -1):
        h = hashlib.sha256()
        for seed in seeds:
            h.update(seed)
        h.update(bytes([bump]))
        h.update(program_bytes)
        h.update(_PDA_MARKER)
        candidate = h.digest()
        if not is_on_ed25519_curve(candidate):
            return base58.b58encode(candidate).decode("ascii"), bump
    raise ValueError("Unable to find a viable program address nonce")


# ---------------------------------------------------------------------------
# Solana Legacy + v0 Wire Transaction Decoder
# ---------------------------------------------------------------------------

@dataclass(frozen=True)
class ParsedWireHeader:
    num_required_signatures: int
    num_readonly_signed_accounts: int
    num_readonly_unsigned_accounts: int


@dataclass(frozen=True)
class ParsedWireInstruction:
    program_id: str
    program_id_index: int
    account_key_indexes: Tuple[int, ...]
    accounts: Tuple[str, ...]
    data: bytes


@dataclass(frozen=True)
class ParsedWireSolanaTx:
    version: str  # "legacy" | "v0"
    signatures: Tuple[str, ...]
    header: ParsedWireHeader
    static_account_keys: Tuple[str, ...]
    resolved_account_keys: Tuple[str, ...]
    recent_blockhash: str
    instructions: Tuple[ParsedWireInstruction, ...]
    address_table_lookup_count: int


def _is_canonical_pubkey(v: Any) -> bool:
    """Return True iff ``v`` is a canonical Base58-encoded 32-byte Solana pubkey (no whitespace)."""
    if not isinstance(v, str) or not v or len(v) > 44 or any(ch.isspace() for ch in v):
        return False
    try:
        raw = base58.b58decode(v)
        return len(raw) == 32 and base58.b58encode(raw).decode("ascii") == v
    except Exception:
        return False


def _decode_short_vec_len(buf: bytes, offset: int) -> Tuple[int, int]:
    length = 0
    for i in range(3):
        if offset >= len(buf):
            raise ValueError("Unexpected EOF while decoding Solana shortvec length")
        elem = buf[offset]
        offset += 1
        # Reject non-canonical compact-u16 encodings:
        # - 2nd byte terminating with 0x00 (values < 128 must use 1 byte)
        # - 3rd byte with continuation bit set (4+ bytes), 0x00 (values < 16384 must use 1-2 bytes),
        #   or > 0x03 (values > 0xffff)
        if i == 1 and (elem & 0x80) == 0 and elem == 0:
            raise ValueError("Non-canonical Solana compact-u16 length")
        if i == 2 and ((elem & 0x80) != 0 or elem == 0 or elem > 0x03):
            raise ValueError("Non-canonical or out-of-range Solana compact-u16 length")
        length |= (elem & 0x7F) << (i * 7)
        if (elem & 0x80) == 0:
            if length > 0xFFFF:
                raise ValueError("Solana compact-u16 length overflow")
            return length, offset
    raise ValueError("Solana shortvec length exceeded 3 bytes")


def decode_wire_solana_transaction(
    raw: bytes,
    loaded_addresses: Optional[Mapping[str, Sequence[str]]] = None,
) -> ParsedWireSolanaTx:
    """Decode a wire-serialized Solana transaction (legacy or v0 + ALT loadedAddresses)."""
    offset = 0
    sig_count, offset = _decode_short_vec_len(raw, offset)
    if offset + sig_count * 64 > len(raw):
        raise ValueError("Truncated transaction signatures")
    signatures: List[str] = []
    for _ in range(sig_count):
        signatures.append(base58.b58encode(raw[offset : offset + 64]).decode("ascii"))
        offset += 64

    if offset >= len(raw):
        raise ValueError("Truncated transaction message")
    prefix = raw[offset]
    if (prefix & 0x80) != 0:
        ver_num = prefix & 0x7F
        if ver_num != 0:
            raise ValueError(f"Unsupported Solana transaction version: v{ver_num}")
        version = "v0"
        offset += 1
    else:
        version = "legacy"

    if offset + 3 > len(raw):
        raise ValueError("Truncated Solana message header")
    header = ParsedWireHeader(
        num_required_signatures=raw[offset],
        num_readonly_signed_accounts=raw[offset + 1],
        num_readonly_unsigned_accounts=raw[offset + 2],
    )
    offset += 3

    key_count, offset = _decode_short_vec_len(raw, offset)
    if offset + key_count * 32 > len(raw):
        raise ValueError("Truncated static account keys")
    static_keys: List[str] = []
    for _ in range(key_count):
        static_keys.append(base58.b58encode(raw[offset : offset + 32]).decode("ascii"))
        offset += 32

    if len(static_keys) == 0:
        raise ValueError("Solana wire transaction contains zero static account keys")
    if header.num_required_signatures < 1 or header.num_required_signatures > len(static_keys):
        raise ValueError(
            f"Invalid num_required_signatures ({header.num_required_signatures}) "
            f"for {len(static_keys)} static account key(s)"
        )
    if len(signatures) != header.num_required_signatures:
        raise ValueError(
            f"Signature count ({len(signatures)}) does not match "
            f"num_required_signatures ({header.num_required_signatures})"
        )
    if header.num_readonly_signed_accounts >= header.num_required_signatures:
        raise ValueError(
            f"num_readonly_signed_accounts ({header.num_readonly_signed_accounts}) must be "
            f"less than num_required_signatures ({header.num_required_signatures})"
        )
    if header.num_readonly_unsigned_accounts > len(static_keys) - header.num_required_signatures:
        raise ValueError(
            f"num_readonly_unsigned_accounts ({header.num_readonly_unsigned_accounts}) exceeds "
            f"unsigned static account count ({len(static_keys) - header.num_required_signatures})"
        )

    if offset + 32 > len(raw):
        raise ValueError("Truncated recent blockhash")
    recent_blockhash = base58.b58encode(raw[offset : offset + 32]).decode("ascii")
    offset += 32

    ix_count, offset = _decode_short_vec_len(raw, offset)
    raw_instructions: List[Tuple[int, Tuple[int, ...], bytes]] = []
    for _ in range(ix_count):
        if offset >= len(raw):
            raise ValueError("Truncated compiled instruction programIdIndex")
        prog_idx = raw[offset]
        offset += 1
        acct_count, offset = _decode_short_vec_len(raw, offset)
        if offset + acct_count > len(raw):
            raise ValueError("Truncated compiled instruction account indexes")
        acct_idxs = tuple(raw[offset : offset + acct_count])
        offset += acct_count
        data_len, offset = _decode_short_vec_len(raw, offset)
        if offset + data_len > len(raw):
            raise ValueError("Truncated compiled instruction data")
        ix_data = bytes(raw[offset : offset + data_len])
        offset += data_len
        raw_instructions.append((prog_idx, acct_idxs, ix_data))

    writable_lookup_total = 0
    readonly_lookup_total = 0
    atl_count = 0
    if version == "v0":
        atl_count, offset = _decode_short_vec_len(raw, offset)
        for _ in range(atl_count):
            if offset + 32 > len(raw):
                raise ValueError("Truncated addressTableLookup account key")
            offset += 32
            w_len, offset = _decode_short_vec_len(raw, offset)
            if offset + w_len > len(raw):
                raise ValueError("Truncated addressTableLookup writable indexes")
            writable_lookup_total += w_len
            offset += w_len
            r_len, offset = _decode_short_vec_len(raw, offset)
            if offset + r_len > len(raw):
                raise ValueError("Truncated addressTableLookup readonly indexes")
            readonly_lookup_total += r_len
            offset += r_len

    if offset != len(raw):
        raise ValueError(f"Trailing bytes in Solana wire transaction: {len(raw) - offset}")

    resolved_keys = list(static_keys)
    if loaded_addresses is not None:
        if not isinstance(loaded_addresses, Mapping):
            raise ValueError("loaded_addresses must be a mapping")
        raw_w = loaded_addresses.get("writable", ())
        raw_r = loaded_addresses.get("readonly", ())
        if raw_w is None:
            raw_w = ()
        if raw_r is None:
            raw_r = ()
        if isinstance(raw_w, (str, bytes, bytearray)) or isinstance(raw_r, (str, bytes, bytearray)):
            raise ValueError("loaded_addresses.writable and readonly must be pubkey sequences")
        loaded_w = list(raw_w)
        loaded_r = list(raw_r)
        if len(loaded_w) != writable_lookup_total or len(loaded_r) != readonly_lookup_total:
            raise ValueError(
                f"Mismatched loadedAddresses count: expected ({writable_lookup_total}, {readonly_lookup_total}), "
                f"got ({len(loaded_w)}, {len(loaded_r)})"
            )
        for key in loaded_w:
            if not _is_canonical_pubkey(key):
                raise ValueError(f"Invalid loadedAddresses.writable pubkey: {key!r}")
        for key in loaded_r:
            if not _is_canonical_pubkey(key):
                raise ValueError(f"Invalid loadedAddresses.readonly pubkey: {key!r}")
        resolved_keys.extend(loaded_w)
        resolved_keys.extend(loaded_r)
    elif writable_lookup_total > 0 or readonly_lookup_total > 0:
        raise ValueError(
            "Mismatched loadedAddresses: v0 ALT lookups require meta.loadedAddresses"
        )

    instructions: List[ParsedWireInstruction] = []
    for prog_idx, acct_idxs, ix_data in raw_instructions:
        # Solana forbids invoking programs loaded via Address Lookup Tables:
        # programIdIndex MUST reference a static account key.
        if prog_idx >= len(static_keys):
            raise ValueError(
                f"Instruction programIdIndex out of static account bounds: {prog_idx} >= {len(static_keys)}"
            )
        accounts: List[str] = []
        for idx in acct_idxs:
            if idx >= len(resolved_keys):
                raise ValueError(f"Instruction account index out of bounds: {idx}")
            accounts.append(resolved_keys[idx])
        instructions.append(
            ParsedWireInstruction(
                program_id=static_keys[prog_idx],
                program_id_index=prog_idx,
                account_key_indexes=acct_idxs,
                accounts=tuple(accounts),
                data=ix_data,
            )
        )

    return ParsedWireSolanaTx(
        version=version,
        signatures=tuple(signatures),
        header=header,
        static_account_keys=tuple(static_keys),
        resolved_account_keys=tuple(resolved_keys),
        recent_blockhash=recent_blockhash,
        instructions=tuple(instructions),
        address_table_lookup_count=atl_count,
    )
