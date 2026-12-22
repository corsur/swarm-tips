"""VOW v2 offline AttestationCert encoder & Keccak-256 digest.

Mirrors ``crates/chain-core/src/verify_schema.rs::AttestationCert`` and
``sdk/client/src/vow/attestation-cert.ts`` byte-for-byte.
"""

from __future__ import annotations

from typing import Optional, Union

import base58

from .crypto import keccak256

ATTEST_MAGIC = bytes([
    0xBF, 0x58, 0xED, 0xDE, 0xF1, 0x6C, 0x0F, 0x8D, 0x19, 0xB1, 0x09, 0x88, 0x73, 0xEB, 0x58, 0xCA,
    0xBB, 0x7A, 0xA9, 0x8C, 0xA4, 0x0B, 0x6E, 0x0A, 0xA0, 0x3D, 0x9C, 0xD1, 0xD9, 0x96, 0x34, 0xEC,
])

VERIFY_SCHEMA_VERSION = 1
ATTESTATION_CERT_BYTES = 320
_U64_MAX = (1 << 64) - 1


def chain_tag_from_caip2(chain: str) -> bytes:
    """Compute ``chain_tag = keccak256(utf8(caip2_chain))``."""
    if not isinstance(chain, str) or not chain:
        raise ValueError("CAIP-2 chain string must be non-empty")
    return keccak256(chain.encode("utf-8"))


def _parse_bytes32(value: Union[bytes, bytearray, str], label: str) -> bytes:
    if isinstance(value, (bytes, bytearray)):
        if len(value) != 32:
            raise ValueError(f"{label} must be exactly 32 bytes, got {len(value)}")
        return bytes(value)
    if not isinstance(value, str):
        raise ValueError(f"{label} must be 32 bytes or 64-char hex string")
    clean = value[2:] if value.startswith(("0x", "0X")) else value
    if len(clean) != 64:
        raise ValueError(f"{label} must be 64 hex characters")
    try:
        raw = bytes.fromhex(clean)
    except ValueError as exc:
        raise ValueError(f"{label} contains invalid hex") from exc
    if len(raw) != 32:
        raise ValueError(f"{label} must be 32 bytes")
    return raw


def _parse_u64(value: Union[int, str], label: str) -> int:
    if isinstance(value, bool):
        raise ValueError(f"{label} cannot be bool")
    if isinstance(value, int):
        n = value
    elif isinstance(value, str):
        if not value.isdigit():
            raise ValueError(f"{label} must be a canonical non-negative decimal string")
        n = int(value)
    else:
        raise ValueError(f"Invalid {label}")
    if n < 0 or n > _U64_MAX:
        raise ValueError(f"{label} out of u64 range: {n}")
    return n


def encode_attestation_cert(
    *,
    subject_id: Union[int, str],
    verification_kind: int,
    statement_commitment: Union[bytes, str],
    policy_id: Union[bytes, str],
    artifact_hash: Union[bytes, str],
    score: Union[int, str],
    chain: Optional[str] = None,
    chain_tag: Optional[Union[bytes, str]] = None,
    program_id: Optional[str] = None,
    contract: Optional[Union[bytes, str]] = None,
) -> bytes:
    """Encode ``AttestationCert`` to the canonical 320-byte (10 × 32-byte BE word) payload."""
    if chain_tag is not None:
        ct = _parse_bytes32(chain_tag, "chain_tag")
    elif chain is not None:
        ct = chain_tag_from_caip2(chain)
    else:
        raise ValueError("Either chain or chain_tag is required")

    if contract is not None:
        ctr = _parse_bytes32(contract, "contract")
    elif program_id is not None:
        ctr = base58.b58decode(program_id)
        if len(ctr) != 32:
            raise ValueError(f"program_id must decode to 32 bytes, got {len(ctr)}")
    else:
        raise ValueError("Either program_id or contract is required")

    subj = _parse_u64(subject_id, "subject_id")
    sc = _parse_u64(score, "score")
    if isinstance(verification_kind, bool) or not isinstance(verification_kind, int) or not (0 <= verification_kind <= 255):
        raise ValueError(f"verification_kind must be a u8, got {verification_kind!r}")

    stmt = _parse_bytes32(statement_commitment, "statement_commitment")
    pol = _parse_bytes32(policy_id, "policy_id")
    art = _parse_bytes32(artifact_hash, "artifact_hash")

    out = bytearray(ATTESTATION_CERT_BYTES)
    out[0:32] = ATTEST_MAGIC
    out[62:64] = VERIFY_SCHEMA_VERSION.to_bytes(2, "big")
    out[64:96] = ct
    out[96:128] = ctr
    out[152:160] = subj.to_bytes(8, "big")
    out[191] = verification_kind
    out[192:224] = stmt
    out[224:256] = pol
    out[256:288] = art
    out[312:320] = sc.to_bytes(8, "big")
    return bytes(out)


def compute_attestation_cert_digest_bytes(**kwargs) -> bytes:
    """Compute raw 32-byte ``keccak256(encode_attestation_cert(...))``."""
    return keccak256(encode_attestation_cert(**kwargs))


def compute_attestation_cert_digest(**kwargs) -> str:
    """Compute lowercase 64-char hex ``keccak256(encode_attestation_cert(...))``."""
    return compute_attestation_cert_digest_bytes(**kwargs).hex()
