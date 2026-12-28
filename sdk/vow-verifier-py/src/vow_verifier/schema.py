"""Step 1 of the VOW v1 & v2 verifiers — pure schema check.

Implements the well-formed-per-type tables from ``docs/specs/vow-v1.md`` §4
and ``docs/specs/vow-v2.md`` §2, mirroring ``sdk/client/src/vow/schema.ts``.
"""

from __future__ import annotations

import re
from datetime import datetime, timezone
from typing import Any, Dict, Optional

import base58


U64_MAX = (1 << 64) - 1

SOLANA_CAIP2_BY_NETWORK: Dict[str, str] = {
    "mainnet": "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
    "devnet": "solana:EtWTRABZaYq6iMfeYKouRu166VU2xqa1",
}

_VALID_V2_STATES = frozenset(("verified", "finalized", "resolved_agent_won"))

_RFC3339_NO_FRACTION = re.compile(
    r"^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(Z|\+00:00)$"
)
_DECIMAL_U64 = re.compile(r"^[0-9]+$")
_HEX32 = re.compile(r"^[0-9a-f]{64}$")
_SOLANA_CAIP2 = re.compile(r"^solana:[1-9A-HJ-NP-Za-km-z]{1,32}$")


def check_schema(input_value: Any) -> Optional[str]:
    """Auto-dispatch schema check for ``vow/v1`` and ``vow/v2``."""
    if not isinstance(input_value, dict):
        return "schema_invalid:<root>"
    version = input_value.get("version")
    if version == "vow/v1":
        return check_schema_v1(input_value)
    if version == "vow/v2":
        return check_schema_v2(input_value)
    return "schema_invalid:version"


def check_schema_v1(input_value: Any) -> Optional[str]:
    """Strict schema check for VOW v1 (``docs/specs/vow-v1.md`` §4)."""
    if not isinstance(input_value, dict):
        return "schema_invalid:<root>"

    a = input_value

    if a.get("version") != "vow/v1":
        return "schema_invalid:version"

    if not _is_pubkey(a.get("program_id")):
        return "schema_invalid:program_id"
    if not _is_pubkey(a.get("account")):
        return "schema_invalid:account"
    if not _is_pubkey(a.get("client")):
        return "schema_invalid:client"
    if not _is_pubkey(a.get("agent")):
        return "schema_invalid:agent"

    oracle_feed = a.get("oracle_feed", "missing")
    if oracle_feed == "missing":
        return "schema_invalid:oracle_feed"
    if oracle_feed is not None and not _is_pubkey(oracle_feed):
        return "schema_invalid:oracle_feed"

    if a.get("network") not in ("mainnet", "devnet"):
        return "schema_invalid:network"

    if not _is_u8(a.get("platform")):
        return "schema_invalid:platform"

    if not _is_decimal_u64(a.get("task_id")):
        return "schema_invalid:task_id"
    if not _is_decimal_u64(a.get("composite_score")):
        return "schema_invalid:composite_score"
    if not _is_decimal_u64(a.get("score_max")):
        return "schema_invalid:score_max"

    if not _is_hex32(a.get("verification_hash")):
        return "schema_invalid:verification_hash"
    if not _is_hex32(a.get("content_hash")):
        return "schema_invalid:content_hash"
    if not _is_hex32(a.get("content_id_hash")):
        return "schema_invalid:content_id_hash"

    if not _is_enum_string(a.get("state")):
        return "schema_invalid:state"
    if not _is_enum_string(a.get("account_kind")):
        return "schema_invalid:account_kind"

    if not _is_rfc3339_no_fraction(a.get("verified_at")):
        return "schema_invalid:verified_at"

    if "extensions" in a and not isinstance(a["extensions"], dict):
        return "schema_invalid:extensions"

    if "verifier_instructions" in a and not isinstance(a["verifier_instructions"], str):
        return "schema_invalid:verifier_instructions"

    return None


def check_schema_v2(input_value: Any) -> Optional[str]:
    """Strict schema check for VOW v2 (``docs/specs/vow-v2.md`` §2)."""
    if not isinstance(input_value, dict):
        return "schema_invalid:<root>"

    a = input_value

    if a.get("version") != "vow/v2":
        return "schema_invalid:version"
    if not _is_solana_caip2(a.get("chain")):
        return "schema_invalid:chain"
    if a.get("network") not in ("mainnet", "devnet"):
        return "schema_invalid:network"
    if not _is_pubkey(a.get("program_id")):
        return "schema_invalid:program_id"
    if not _is_pubkey(a.get("account")):
        return "schema_invalid:account"
    if not _is_enum_string(a.get("account_kind")):
        return "schema_invalid:account_kind"
    if not _is_decimal_u64(a.get("task_id")):
        return "schema_invalid:task_id"
    if not _is_pubkey(a.get("client")):
        return "schema_invalid:client"
    if not _is_pubkey(a.get("agent")):
        return "schema_invalid:agent"

    state = a.get("state")
    if not isinstance(state, str) or state not in _VALID_V2_STATES:
        return "schema_invalid:state"

    if not _is_u8(a.get("platform")):
        return "schema_invalid:platform"

    vk = a.get("verification_kind")
    if isinstance(vk, bool) or vk not in (0, 1):
        return "schema_invalid:verification_kind"

    if vk == 1:
        if not _is_hex32(a.get("policy_id")):
            return "schema_invalid:policy_id"
        if not _is_hex32(a.get("statement_commitment")):
            return "schema_invalid:statement_commitment"
        if not _is_hex32(a.get("artifact_hash")):
            return "schema_invalid:artifact_hash"
    else:
        # P1-02 parity: vk=0 MUST NOT carry non-null vk=1-only AttestationCert preimage fields.
        if a.get("policy_id") is not None:
            return "schema_invalid:policy_id"
        if a.get("statement_commitment") is not None:
            return "schema_invalid:statement_commitment"
        if a.get("artifact_hash") is not None:
            return "schema_invalid:artifact_hash"
        if a.get("attester") is not None:
            return "schema_invalid:attester"

    if not _is_decimal_u64(a.get("composite_score")):
        return "schema_invalid:composite_score"
    if not _is_decimal_u64(a.get("score_max")):
        return "schema_invalid:score_max"
    if not _is_rfc3339_no_fraction(a.get("verified_at")):
        return "schema_invalid:verified_at"
    if not _is_hex32(a.get("verification_hash")):
        return "schema_invalid:verification_hash"

    if state == "verified":
        if not _is_hex32(a.get("content_hash")):
            return "schema_invalid:content_hash"
        if not _is_hex32(a.get("content_id_hash")):
            return "schema_invalid:content_id_hash"
    else:
        if a.get("content_hash") is not None and not _is_hex32(a.get("content_hash")):
            return "schema_invalid:content_hash"
        if a.get("content_id_hash") is not None and not _is_hex32(a.get("content_id_hash")):
            return "schema_invalid:content_id_hash"

    oracle_feed = a.get("oracle_feed", "missing")
    if oracle_feed == "missing":
        return "schema_invalid:oracle_feed"
    if oracle_feed is not None and not _is_pubkey(oracle_feed):
        return "schema_invalid:oracle_feed"

    if a.get("attester") is not None and not _is_pubkey(a.get("attester")):
        return "schema_invalid:attester"

    settlement = a.get("settlement")
    if not isinstance(settlement, dict):
        return "schema_invalid:settlement"
    if settlement.get("state") != state:
        return "schema_invalid:settlement.state"

    is_finalized_tier = state in ("finalized", "resolved_agent_won")
    if is_finalized_tier:
        if not is_solana_signature(settlement.get("verify_tx_signature")):
            return "schema_invalid:settlement.verify_tx_signature"
        if not is_solana_signature(settlement.get("finalize_tx_signature")):
            return "schema_invalid:settlement.finalize_tx_signature"
        if settlement.get("finalized_at") is not None and not _is_rfc3339_no_fraction(
            settlement.get("finalized_at")
        ):
            return "schema_invalid:settlement.finalized_at"
    else:
        if settlement.get("verify_tx_signature") is not None and not is_solana_signature(
            settlement.get("verify_tx_signature")
        ):
            return "schema_invalid:settlement.verify_tx_signature"
        # ISA-SDK-5: Live-PDA (state == "verified") receipts MUST NOT carry finalized-only
        # settlement fields (finalize_tx_signature, finalized_at).
        if settlement.get("finalize_tx_signature") is not None:
            return "schema_invalid:settlement.finalize_tx_signature"
        if settlement.get("finalized_at") is not None:
            return "schema_invalid:settlement.finalized_at"

    if settlement.get("create_tx_signature") is not None and not is_solana_signature(
        settlement.get("create_tx_signature")
    ):
        return "schema_invalid:settlement.create_tx_signature"
    if settlement.get("submit_tx_signature") is not None and not is_solana_signature(
        settlement.get("submit_tx_signature")
    ):
        return "schema_invalid:settlement.submit_tx_signature"
    if settlement.get("payment_amount") is not None and not _is_decimal_u64(
        settlement.get("payment_amount")
    ):
        return "schema_invalid:settlement.payment_amount"
    if settlement.get("fee_amount") is not None and not _is_decimal_u64(
        settlement.get("fee_amount")
    ):
        return "schema_invalid:settlement.fee_amount"

    if "extensions" in a and not isinstance(a["extensions"], dict):
        return "schema_invalid:extensions"
    if "verifier_instructions" in a and not isinstance(a["verifier_instructions"], str):
        return "schema_invalid:verifier_instructions"

    return None


def _is_pubkey(v: Any) -> bool:
    """Canonical Base58 (no whitespace), decodes to exactly 32 bytes."""
    if not isinstance(v, str) or not v or len(v) > 44 or any(ch.isspace() for ch in v):
        return False
    try:
        raw = base58.b58decode(v)
        return len(raw) == 32 and base58.b58encode(raw).decode("ascii") == v
    except Exception:
        return False


def is_solana_signature(v: Any) -> bool:
    """Canonical Base58 Solana Ed25519 signature, decodes to exactly 64 bytes."""
    if not isinstance(v, str) or not (64 <= len(v) <= 96) or any(ch.isspace() for ch in v):
        return False
    try:
        raw = base58.b58decode(v)
        return len(raw) == 64 and base58.b58encode(raw).decode("ascii") == v
    except Exception:
        return False


def _is_solana_caip2(v: Any) -> bool:
    return isinstance(v, str) and bool(_SOLANA_CAIP2.fullmatch(v))


def _is_u8(v: Any) -> bool:
    return isinstance(v, int) and not isinstance(v, bool) and 0 <= v <= 255


def _is_decimal_u64(v: Any) -> bool:
    if not isinstance(v, str) or not (1 <= len(v) <= 20) or not _DECIMAL_U64.fullmatch(v):
        return False
    if len(v) > 1 and v.startswith("0"):
        return False
    try:
        n = int(v)
    except ValueError:
        return False
    return 0 <= n <= U64_MAX


def _is_hex32(v: Any) -> bool:
    return isinstance(v, str) and bool(_HEX32.fullmatch(v))


def _is_enum_string(v: Any) -> bool:
    return isinstance(v, str) and len(v) > 0 and not any(ch.isspace() for ch in v)


def _is_rfc3339_no_fraction(v: Any) -> bool:
    if not isinstance(v, str):
        return False
    if not _RFC3339_NO_FRACTION.fullmatch(v):
        return False
    s = v.replace("Z", "+00:00")
    try:
        datetime.fromisoformat(s)
    except ValueError:
        return False
    return True


def parse_verified_at_seconds(v: str) -> int:
    """Parse RFC 3339 wire timestamp to unix seconds."""
    s = v.replace("Z", "+00:00")
    dt = datetime.fromisoformat(s).astimezone(timezone.utc)
    return int(dt.timestamp())
