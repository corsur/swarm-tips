"""VOW v1 & v2 verification protocol — Python reference.

Mirrors ``sdk/client/src/vow/verify.ts`` (including all VOW v2 Tier-1 live-PDA,
Tier-2 finalized tx-anchored, offline ``AttestationCert`` Keccak-256, offline PDA
derivation, ``create_tx`` platform/content_hash anchoring, ``extension-credit``
``resolved_agent_won`` agent attribution via ``WorkSubmitted``, and paginated
``program_id``-filtered continuity checks).
"""

from __future__ import annotations

import base64
import hashlib
from dataclasses import dataclass
from datetime import datetime, timezone
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple, Union

import base58

from .attestation_cert import compute_attestation_cert_digest
from .crypto import (
    ParsedWireInstruction,
    ParsedWireSolanaTx,
    decode_wire_solana_transaction,
)
from .decoders.extension import (
    EXTENSION_ACCOUNT_KIND,
    EXTENSION_CANONICAL_TASK_ID,
    EXTENSION_PROTOCOL,
    EXTENSION_REGISTRY_PROGRAM_ID,
    EXTENSION_ZERO_HASH,
    decode_extension,
    derive_extension_pda,
    resolve_extension_state,
)
from .decoders.shillbot import (
    SHILLBOT_PROGRAM_ID,
    SHILLBOT_PROTOCOL,
    decode_shillbot_global_state,
    derive_shillbot_global_state_pda,
    derive_shillbot_task_pda,
)
from .discriminator import anchor_discriminator
from .events import (
    SHILLBOT_INSTRUCTION_DISCRIMINATORS,
    ParsedProgramDataEvent,
    TaskVerifiedEvent,
    WorkSubmittedEvent,
    classify_lifecycle_breaking_instruction,
    decode_challenge_default_resolved_event,
    decode_challenge_resolved_event,
    decode_create_task_instruction,
    decode_emergency_return_event,
    decode_resolve_challenge_instruction,
    decode_submit_work_instruction,
    decode_task_created_event,
    decode_task_expired_event,
    decode_task_finalized_event,
    decode_task_reopened_event,
    decode_task_verified_event,
    decode_verify_task_instruction,
    decode_work_submitted_event,
    parse_program_log_events,
)
from .schema import (
    SOLANA_CAIP2_BY_NETWORK,
    check_schema_v1,
    check_schema_v2,
    parse_verified_at_seconds,
)
from .types import (
    AasV1Attestation,
    DecodedAccount,
    ProtocolHandler,
    Verdict,
    VowV2Attestation,
)

# RPC abstraction — caller injects. Returns None if the account doesn't exist;
# ``(owner_b58, data_bytes)`` otherwise. MUST expose ``get_genesis_hash()`` for
# unconditional cluster pinning, and for finalized VOW v2 verification MUST also
# expose ``get_transaction(...)`` and ``get_signatures_for_address(...)``.
RpcFetcher = Callable[[str], Optional[Tuple[str, bytes]]]

DEFAULT_SCORE_MAX = 1_000_000
CONTINUITY_PAGE_SIZE = 100
DEFAULT_CONTINUITY_MAX_PAGES = 20
CONTINUITY_MAX_PAGES = DEFAULT_CONTINUITY_MAX_PAGES

_SHILLBOT_PLATFORM_MAX = 11
_SHILLBOT_PLATFORM_LEAN_PROOF = 10
_SHILLBOT_PLATFORM_ONCHAIN_ACTION = 11

# Canonical Solana cluster genesis hashes (full 44-char base58 + 32-char CAIP-2 prefix, P2-26).
SOLANA_GENESIS_HASHES = {
    "mainnet": (
        "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d",
        "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
    ),
    "devnet": (
        "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG",
        "EtWTRABZaYq6iMfeYKouRu166VU2xqa1",
    ),
}


def _verify_cluster_genesis_hash(rpc: Any, expected_network: str) -> Optional[str]:
    """Unconditionally require ``get_genesis_hash`` and pin it to ``expected_network``."""
    allowed_genesis = SOLANA_GENESIS_HASHES.get(expected_network)
    if allowed_genesis is None:
        return "network_mismatch"
    get_genesis_hash = getattr(rpc, "get_genesis_hash", None)
    if not callable(get_genesis_hash):
        return "network_mismatch"
    genesis_hash = get_genesis_hash()
    if not isinstance(genesis_hash, str) or genesis_hash not in allowed_genesis:
        return "network_mismatch"
    return None


def _fetch_verified_shillbot_global_state(rpc: RpcFetcher, program_id: str) -> Any:
    gs_pda = derive_shillbot_global_state_pda(program_id)
    gs_account = rpc(gs_pda)
    if gs_account is None:
        return None
    gs_owner, gs_data = gs_account
    if gs_owner != program_id or len(gs_data) < 194:
        return None
    if gs_data[:8] != anchor_discriminator("GlobalState"):
        return None
    try:
        return decode_shillbot_global_state(gs_data[8:])
    except ValueError:
        return None


def _verify_live_oracle_feed(
    a: Dict[str, Any],
    rpc: RpcFetcher,
    decoded: DecodedAccount,
) -> Optional[str]:
    """Verify ``oracle_feed`` against decoded account or Shillbot on-chain ``GlobalState``."""
    wire_feed = a.get("oracle_feed")
    if decoded.oracle_feed is not None and decoded.oracle_feed != wire_feed:
        return "field_mismatch:oracle_feed"
    if wire_feed is None:
        return None
    if a.get("program_id") == SHILLBOT_PROGRAM_ID and a.get("account_kind") == "Task":
        gs = _fetch_verified_shillbot_global_state(rpc, a["program_id"])
        if gs is None:
            return "field_mismatch:oracle_feed"
        allowed_feeds = (gs.switchboard_feed, gs.oracle_authority, gs.authority)
        if wire_feed not in allowed_feeds:
            return "field_mismatch:oracle_feed"
    return None


# ---------------------------------------------------------------------------
# High-Level Auto-Dispatching Verifier (vow/v1 + vow/v2 + Extension)
# ---------------------------------------------------------------------------


def verify_vow(
    attestation: Any,
    protocol: Optional[ProtocolHandler] = None,
    rpc: Optional[RpcFetcher] = None,
    rpc_endpoint: str = "<injected>",
    expected_score_max: Optional[int] = None,
    expected_network: str = "mainnet",
    *,
    statement_bytes: Optional[bytes] = None,
    artifact_bytes: Optional[bytes] = None,
    max_continuity_pages: Optional[int] = None,
) -> Verdict:
    """High-level VOW verifier auto-dispatching ``vow/v2``, ``vow/v1``, and ``Extension``."""
    if rpc is None:
        raise ValueError("rpc fetcher is required")

    if isinstance(attestation, dict) and attestation.get("version") == "vow/v2":
        resolved_protocol = protocol if protocol is not None else SHILLBOT_PROTOCOL
        return verify_v2(
            attestation,
            resolved_protocol,
            rpc,
            rpc_endpoint=rpc_endpoint,
            expected_score_max=expected_score_max,
            expected_network=expected_network,
            statement_bytes=statement_bytes,
            artifact_bytes=artifact_bytes,
            max_continuity_pages=max_continuity_pages,
        )

    is_extension = (
        isinstance(attestation, dict)
        and attestation.get("account_kind") == EXTENSION_ACCOUNT_KIND
    )

    if is_extension and (protocol is None or protocol is EXTENSION_PROTOCOL):
        resolved_protocol = protocol if protocol is not None else EXTENSION_PROTOCOL
    else:
        resolved_protocol = protocol if protocol is not None else SHILLBOT_PROTOCOL

    # Fail closed BEFORE RPC when hash-binding verification (--statement / --artifact) is
    # requested on an Extension attestation: Extension PDAs do not anchor content_hash or
    # artifact_hash on-chain (GHSA-vh8h-hh25-fvwc).
    if is_extension or resolved_protocol is EXTENSION_PROTOCOL:
        if statement_bytes is not None or artifact_bytes is not None:
            checked_at = _now_rfc3339()
            schema_fail = verify_v1_schema(attestation)
            if schema_fail is not None:
                return _failure(
                    attestation,
                    checked_at,
                    rpc_endpoint,
                    schema_fail,
                    mode="live_pda",
                )
            if statement_bytes is not None:
                return _failure(
                    attestation,
                    checked_at,
                    rpc_endpoint,
                    "statement_unsupported_for_extension",
                    mode="live_pda",
                    hint=(
                        "Extension attestations do not anchor a content_hash / statement_commitment "
                        "on-chain; --statement verification is unsupported for Extension accounts."
                    ),
                )
            return _failure(
                attestation,
                checked_at,
                rpc_endpoint,
                "artifact_unsupported_for_extension",
                mode="live_pda",
                hint=(
                    "Extension attestations do not anchor an artifact_hash on-chain; "
                    "--artifact verification is unsupported for Extension accounts."
                ),
            )

    verdict = verify_v1(
        attestation,
        resolved_protocol,
        rpc,
        rpc_endpoint=rpc_endpoint,
        expected_score_max=expected_score_max,
        expected_network=expected_network,
    )
    if not verdict.get("valid"):
        return verdict

    if statement_bytes is not None:
        if is_extension or resolved_protocol is EXTENSION_PROTOCOL:
            return _failure(
                attestation,
                verdict["checked_at"],
                verdict["rpc_endpoint"],
                "statement_unsupported_for_extension",
                mode="live_pda",
                hint=(
                    "Extension attestations do not anchor a content_hash / statement_commitment "
                    "on-chain; --statement verification is unsupported for Extension accounts."
                ),
            )
        actual_stmt = hashlib.sha256(statement_bytes).hexdigest()
        if actual_stmt != attestation["content_hash"]:
            return {
                "valid": False,
                "attestation": attestation,
                "checked_at": verdict["checked_at"],
                "rpc_endpoint": verdict["rpc_endpoint"],
                "mode": "live_pda",
                "failure_reason": "statement_hash_mismatch",
            }
    if artifact_bytes is not None:
        return {
            "valid": False,
            "attestation": attestation,
            "checked_at": verdict["checked_at"],
            "rpc_endpoint": verdict["rpc_endpoint"],
            "mode": "live_pda",
            "failure_reason": "artifact_hash_mismatch",
            "hint": "VOW v1 attestations do not carry artifact_hash; request a vow/v2 receipt to verify local artifact bytes.",
        }
    return verdict


# ---------------------------------------------------------------------------
# VOW v1 Verifier (Live-PDA Pipeline + Extension Wiring)
# ---------------------------------------------------------------------------


def verify_v1(
    attestation: Any,
    protocol: ProtocolHandler,
    rpc: RpcFetcher,
    rpc_endpoint: str = "<injected>",
    expected_score_max: Optional[int] = None,
    expected_network: str = "mainnet",
) -> Verdict:
    checked_at = _now_rfc3339()

    schema_fail = verify_v1_schema(attestation)
    if schema_fail is not None:
        return _failure(attestation, checked_at, rpc_endpoint, schema_fail, mode="live_pda")

    on_chain_fail = verify_v1_on_chain(
        attestation,
        protocol,
        rpc,
        expected_score_max=expected_score_max,
        expected_network=expected_network,
    )
    if on_chain_fail is not None:
        return _failure(attestation, checked_at, rpc_endpoint, on_chain_fail, mode="live_pda")

    return {
        "valid": True,
        "attestation": attestation,
        "checked_at": checked_at,
        "rpc_endpoint": rpc_endpoint,
        "mode": "live_pda",
    }


def verify_v1_schema(attestation: Any) -> Optional[str]:
    """Pure step 1 + step 6 for ``vow/v1``. Returns ``None`` on success."""
    schema_fail = check_schema_v1(attestation)
    if schema_fail is not None:
        return schema_fail

    a = attestation
    if int(a["composite_score"]) > int(a["score_max"]):
        return "score_above_max"
    return None


def verify_extension_on_chain(
    a: AasV1Attestation,
    rpc: RpcFetcher,
    *,
    protocol: ProtocolHandler = EXTENSION_PROTOCOL,
    expected_score_max: Optional[int] = None,
    expected_network: str = "mainnet",
) -> Optional[str]:
    """Verify a live ``extension-registry`` ``Extension`` PDA end-to-end."""
    if a.get("account_kind") != EXTENSION_ACCOUNT_KIND:
        return "schema_invalid:account_kind"

    allowed_genesis = SOLANA_GENESIS_HASHES.get(expected_network)
    if allowed_genesis is None or a.get("network") != expected_network:
        return "network_mismatch"

    genesis_fail = _verify_cluster_genesis_hash(rpc, expected_network)
    if genesis_fail is not None:
        return genesis_fail

    if protocol.program_id is not None and a.get("program_id") != protocol.program_id:
        return "owner_mismatch"

    if expected_score_max is not None and (
        isinstance(expected_score_max, bool)
        or not isinstance(expected_score_max, int)
        or a.get("score_max") != str(expected_score_max)
    ):
        return "field_mismatch:score_max"
    if protocol.score_max is not None and (
        isinstance(protocol.score_max, bool)
        or not isinstance(protocol.score_max, int)
        or a.get("score_max") != str(protocol.score_max)
    ):
        return "field_mismatch:score_max"

    derived_pda = derive_extension_pda(a["client"], a["agent"], a["program_id"])
    if derived_pda != a["account"]:
        return "pda_mismatch"

    # Strictly enforce canonical sentinel values for all VOW v1 fields not anchored on-chain
    # by the Extension account layout (GHSA-vh8h-hh25-fvwc).
    if a.get("task_id") != EXTENSION_CANONICAL_TASK_ID:
        return "field_mismatch:task_id"
    if a.get("verification_hash") != EXTENSION_ZERO_HASH:
        return "field_mismatch:verification_hash"
    if a.get("content_hash") != EXTENSION_ZERO_HASH:
        return "field_mismatch:content_hash"
    if a.get("content_id_hash") != EXTENSION_ZERO_HASH:
        return "field_mismatch:content_id_hash"
    if a.get("oracle_feed") is not None:
        return "field_mismatch:oracle_feed"

    account = rpc(a["account"])
    if account is None:
        return "account_closed"
    owner_b58, data = account

    if owner_b58 != a["program_id"]:
        return "owner_mismatch"
    if protocol.program_id is not None and owner_b58 != protocol.program_id:
        return "owner_mismatch"

    if len(data) < 8 or data[:8] != anchor_discriminator(EXTENSION_ACCOUNT_KIND):
        return "discriminator_mismatch"

    try:
        rec = decode_extension(data[8:], EXTENSION_ACCOUNT_KIND)
    except ValueError as exc:
        return f"schema_invalid:{exc}"

    if rec.extender != a.get("client"):
        return "field_mismatch:client"
    if rec.recipient != a.get("agent"):
        return "field_mismatch:agent"
    if isinstance(a.get("platform"), bool) or rec.extension_type != a.get("platform"):
        return "field_mismatch:platform"
    if str(rec.bond_lamports) != a.get("composite_score"):
        return "field_mismatch:composite_score"
    if str(rec.bond_lamports) != a.get("score_max"):
        return "field_mismatch:score_max"

    wire_seconds = parse_verified_at_seconds(a["verified_at"])
    if abs(wire_seconds - int(rec.created_at)) > 1:
        return "field_mismatch:verified_at"

    state_byte = 1 if rec.unbond_requested_at != 0 else 0
    resolved = protocol.resolve_state(state_byte, EXTENSION_ACCOUNT_KIND)
    if resolved is None or resolved != a["state"]:
        return "field_mismatch:state"

    valid = protocol.valid_states(EXTENSION_ACCOUNT_KIND)
    if a["state"] not in valid:
        return "state_invalid"

    return None


def verify_v1_on_chain(
    a: AasV1Attestation,
    protocol: ProtocolHandler,
    rpc: RpcFetcher,
    expected_score_max: Optional[int] = None,
    expected_network: str = "mainnet",
) -> Optional[str]:
    if a.get("account_kind") == EXTENSION_ACCOUNT_KIND:
        return verify_extension_on_chain(
            a,
            rpc,
            protocol=protocol,
            expected_score_max=expected_score_max,
            expected_network=expected_network,
        )

    # P2-26 — network pin check BEFORE any RPC calls so a devnet attestation
    # can never downgrade a mainnet verifier (fail closed with `network_mismatch`).
    allowed_genesis = SOLANA_GENESIS_HASHES.get(expected_network)
    if allowed_genesis is None or a["network"] != expected_network:
        return "network_mismatch"

    # Unconditionally require get_genesis_hash (fail closed if missing or wrong).
    genesis_fail = _verify_cluster_genesis_hash(rpc, expected_network)
    if genesis_fail is not None:
        return genesis_fail

    expected_max = (
        expected_score_max
        if expected_score_max is not None
        else (
            protocol.score_max
            if protocol.score_max is not None
            else DEFAULT_SCORE_MAX
        )
    )
    if int(a["score_max"]) != expected_max:
        return "field_mismatch:score_max"

    # Step 2 — fetch the on-chain account.
    account = rpc(a["account"])
    if account is None:
        return "account_closed"
    owner_b58, data = account

    # Step 3 — owner check (including pinned protocol program_id when configured).
    if owner_b58 != a["program_id"]:
        return "owner_mismatch"
    if protocol.program_id is not None and owner_b58 != protocol.program_id:
        return "owner_mismatch"

    # Step 4 — Anchor discriminator check.
    if len(data) < 8:
        return "discriminator_mismatch"
    expected_disc = anchor_discriminator(a["account_kind"])
    if data[:8] != expected_disc:
        return "discriminator_mismatch"

    # Step 5 — field equality.
    try:
        decoded = protocol.decode(data[8:], a["account_kind"])
    except ValueError as exc:
        return f"schema_invalid:{exc}"

    if str(decoded.task_id) != a["task_id"]:
        return "field_mismatch:task_id"
    if decoded.client != a["client"]:
        return "field_mismatch:client"
    if decoded.agent != a["agent"]:
        return "field_mismatch:agent"
    if decoded.platform is not None and decoded.platform != a["platform"]:
        return "field_mismatch:platform"
    if str(decoded.composite_score) != a["composite_score"]:
        return "field_mismatch:composite_score"
    if decoded.verification_hash != a["verification_hash"]:
        return "field_mismatch:verification_hash"
    if decoded.content_hash != a["content_hash"]:
        return "field_mismatch:content_hash"
    if decoded.content_id_hash != a["content_id_hash"]:
        return "field_mismatch:content_id_hash"

    wire_seconds = parse_verified_at_seconds(a["verified_at"])
    chain_seconds = int(decoded.verified_at)
    if abs(wire_seconds - chain_seconds) > 1:
        return "field_mismatch:verified_at"

    oracle_fail = _verify_live_oracle_feed(a, rpc, decoded)
    if oracle_fail is not None:
        return oracle_fail

    resolved = protocol.resolve_state(decoded.state, a["account_kind"])
    if resolved is None or resolved != a["state"]:
        return "field_mismatch:state"

    valid = protocol.valid_states(a["account_kind"])
    if a["state"] not in valid:
        return "state_invalid"

    return None


# ---------------------------------------------------------------------------
# VOW v2 Verifier (Hybrid Two-Tier: Live PDA + Finalized Tx-Anchored)
# ---------------------------------------------------------------------------


def verify_v2_offline(
    attestation: Any,
    protocol: ProtocolHandler = SHILLBOT_PROTOCOL,
    *,
    expected_score_max: Optional[int] = None,
    expected_network: str = "mainnet",
    statement_bytes: Optional[bytes] = None,
    artifact_bytes: Optional[bytes] = None,
) -> Dict[str, Any]:
    """Pure Step 1 offline checks for VOW v2 (``docs/specs/vow-v2.md`` §4 Step 1)."""
    schema_fail = check_schema_v2(attestation)
    if schema_fail is not None:
        return {"ok": False, "reason": schema_fail}

    a: VowV2Attestation = attestation
    mode = "live_pda" if a["settlement"]["state"] == "verified" else "tx_finalized"

    # VOW v2 does not support Extension accounts (GHSA-vh8h-hh25-fvwc).
    if a["account_kind"] == EXTENSION_ACCOUNT_KIND or protocol is EXTENSION_PROTOCOL:
        return {"ok": False, "reason": "schema_invalid:account_kind", "mode": mode}

    score = int(a["composite_score"])
    score_max = int(a["score_max"])
    if score > score_max:
        return {"ok": False, "reason": "score_above_max", "mode": mode}

    expected_max = (
        expected_score_max
        if expected_score_max is not None
        else (protocol.score_max if protocol.score_max is not None else DEFAULT_SCORE_MAX)
    )
    if score_max != expected_max:
        return {"ok": False, "reason": "field_mismatch:score_max", "mode": mode}

    vk = a["verification_kind"]
    if vk == 1 and score not in (0, score_max):
        return {"ok": False, "reason": "field_mismatch:composite_score", "mode": mode}

    # P1-02 defense-in-depth: forbid non-null vk=1-only preimage fields on vk=0.
    if vk == 0:
        if a.get("policy_id") is not None:
            return {"ok": False, "reason": "schema_invalid:policy_id", "mode": mode}
        if a.get("statement_commitment") is not None:
            return {"ok": False, "reason": "schema_invalid:statement_commitment", "mode": mode}
        if a.get("artifact_hash") is not None:
            return {"ok": False, "reason": "schema_invalid:artifact_hash", "mode": mode}
        if a.get("attester") is not None:
            return {"ok": False, "reason": "schema_invalid:attester", "mode": mode}
    elif a.get("oracle_feed") is not None:
        return {"ok": False, "reason": "field_mismatch:oracle_feed", "mode": mode}

    expected_caip2 = SOLANA_CAIP2_BY_NETWORK.get(expected_network)
    if expected_caip2 is None or a["network"] != expected_network or a["chain"] != expected_caip2:
        return {"ok": False, "reason": "network_mismatch", "mode": mode}

    if protocol.program_id is not None and a["program_id"] != protocol.program_id:
        return {"ok": False, "reason": "owner_mismatch", "mode": mode}

    # Shillbot platform <-> verification_kind coupling (mirrors shillbot-core).
    if protocol.program_id == SHILLBOT_PROGRAM_ID or a["program_id"] == SHILLBOT_PROGRAM_ID:
        if a["account_kind"] != "Task":
            return {"ok": False, "reason": "schema_invalid:account_kind", "mode": mode}
        plat = a["platform"]
        if plat > _SHILLBOT_PLATFORM_MAX:
            return {"ok": False, "reason": "field_mismatch:platform", "mode": mode}
        if plat == _SHILLBOT_PLATFORM_LEAN_PROOF and vk != 1:
            return {"ok": False, "reason": "field_mismatch:platform", "mode": mode}
        if plat < _SHILLBOT_PLATFORM_LEAN_PROOF and vk != 0:
            return {"ok": False, "reason": "field_mismatch:platform", "mode": mode}
        if plat == _SHILLBOT_PLATFORM_ONCHAIN_ACTION and a["network"] == "mainnet" and vk != 1:
            return {"ok": False, "reason": "field_mismatch:platform", "mode": mode}

    # Offline Task PDA derivation.
    derived_pda = derive_shillbot_task_pda(a["task_id"], a["client"], a["program_id"])
    if derived_pda != a["account"]:
        return {"ok": False, "reason": "pda_mismatch", "mode": mode}

    checks: Dict[str, Any] = {"pda_derived": True}

    # Offline AttestationCert Keccak-256 verification (vk=1).
    if vk == 1:
        computed = compute_attestation_cert_digest(
            chain=a["chain"],
            program_id=a["program_id"],
            subject_id=a["task_id"],
            verification_kind=vk,
            statement_commitment=a["statement_commitment"],
            policy_id=a["policy_id"],
            artifact_hash=a["artifact_hash"],
            score=a["composite_score"],
        )
        if computed != a["verification_hash"]:
            return {"ok": False, "reason": "cert_digest_mismatch", "mode": mode}
        checks["cert_digest_verified"] = True

    if statement_bytes is not None:
        stmt_hash = hashlib.sha256(statement_bytes).hexdigest()
        if a.get("statement_commitment") is None or stmt_hash != a["statement_commitment"]:
            return {"ok": False, "reason": "statement_hash_mismatch", "mode": mode}
        checks["statement_hash_verified"] = True

    if artifact_bytes is not None:
        art_hash = hashlib.sha256(artifact_bytes).hexdigest()
        if a.get("artifact_hash") is None or art_hash != a["artifact_hash"]:
            return {"ok": False, "reason": "artifact_hash_mismatch", "mode": mode}
        checks["artifact_hash_verified"] = True

    return {"ok": True, "attestation": a, "checks": checks, "mode": mode}


def verify_v2(
    attestation: Any,
    protocol: ProtocolHandler,
    rpc: RpcFetcher,
    rpc_endpoint: str = "<injected>",
    expected_score_max: Optional[int] = None,
    expected_network: str = "mainnet",
    *,
    statement_bytes: Optional[bytes] = None,
    artifact_bytes: Optional[bytes] = None,
    max_continuity_pages: Optional[int] = None,
) -> Verdict:
    """Full VOW v2 Hybrid Two-Tier verifier (``docs/specs/vow-v2.md`` §4)."""
    checked_at = _now_rfc3339()

    offline = verify_v2_offline(
        attestation,
        protocol,
        expected_score_max=expected_score_max,
        expected_network=expected_network,
        statement_bytes=statement_bytes,
        artifact_bytes=artifact_bytes,
    )
    if not offline["ok"]:
        return _failure(
            attestation,
            checked_at,
            rpc_endpoint,
            offline["reason"],
            mode=offline.get("mode"),
        )

    a: VowV2Attestation = offline["attestation"]
    checks: Dict[str, Any] = dict(offline["checks"])
    mode: str = offline["mode"]

    # Step 2 — Unconditional cluster genesis pin.
    genesis_fail = _verify_cluster_genesis_hash(rpc, expected_network)
    if genesis_fail is not None:
        return _failure(a, checked_at, rpc_endpoint, genesis_fail, mode=mode)

    global_state_pda = derive_shillbot_global_state_pda(a["program_id"])

    # Step 3a — Tier 1: Live PDA (`verified`).
    if a["settlement"]["state"] == "verified":
        fail = _verify_v2_live_pda(a, protocol, rpc, rpc_endpoint, global_state_pda, checks)
        if fail is not None:
            return _failure(
                a,
                checked_at,
                rpc_endpoint,
                fail["reason"],
                mode=mode,
                hint=fail.get("hint"),
            )
        return {
            "valid": True,
            "attestation": a,
            "checked_at": checked_at,
            "rpc_endpoint": rpc_endpoint,
            "mode": mode,
            "checks": checks,
        }

    # Step 3b — Tier 2: Finalized Tx-Anchored (`finalized` | `resolved_agent_won`).
    fail = _verify_v2_finalized_tx_anchored(
        a,
        rpc,
        rpc_endpoint,
        global_state_pda,
        checks,
        max_continuity_pages=max_continuity_pages,
    )
    if fail is not None:
        return _failure(
            a,
            checked_at,
            rpc_endpoint,
            fail["reason"],
            mode=mode,
            hint=fail.get("hint"),
        )

    return {
        "valid": True,
        "attestation": a,
        "checked_at": checked_at,
        "rpc_endpoint": rpc_endpoint,
        "mode": mode,
        "checks": checks,
    }


@dataclass(frozen=True)
class _NormalizedSolanaTx:
    slot: int
    block_time: Optional[int]
    err: Any
    log_messages: Optional[Tuple[str, ...]]
    parsed: ParsedWireSolanaTx
    inner_instructions_by_top_level: Optional[Dict[int, Tuple[ParsedWireInstruction, ...]]] = None
    loaded_writable: Tuple[str, ...] = ()


def _parse_inner_instructions(
    raw_inner: Any,
    resolved_account_keys: Sequence[str],
) -> Optional[Dict[int, Tuple[ParsedWireInstruction, ...]]]:
    if not isinstance(raw_inner, list):
        return None
    by_top_level: Dict[int, List[ParsedWireInstruction]] = {}
    key_count = len(resolved_account_keys)
    for group in raw_inner:
        if not isinstance(group, dict):
            return None
        top_idx = group.get("index")
        if isinstance(top_idx, bool) or not isinstance(top_idx, int) or top_idx < 0:
            return None
        raw_ixs = group.get("instructions")
        if not isinstance(raw_ixs, list):
            return None
        bucket = by_top_level.setdefault(top_idx, [])
        for raw_ix in raw_ixs:
            if not isinstance(raw_ix, dict):
                return None
            prog_idx = raw_ix.get("programIdIndex")
            if (
                isinstance(prog_idx, bool)
                or not isinstance(prog_idx, int)
                or prog_idx < 0
                or prog_idx >= key_count
            ):
                return None
            raw_accts = raw_ix.get("accounts")
            if not isinstance(raw_accts, list):
                return None
            acct_idxs: List[int] = []
            accounts: List[str] = []
            for acct_idx in raw_accts:
                if (
                    isinstance(acct_idx, bool)
                    or not isinstance(acct_idx, int)
                    or acct_idx < 0
                    or acct_idx >= key_count
                ):
                    return None
                acct_idxs.append(acct_idx)
                accounts.append(resolved_account_keys[acct_idx])
            raw_data = raw_ix.get("data")
            if isinstance(raw_data, str):
                try:
                    data_bytes = base58.b58decode(raw_data)
                except Exception:
                    return None
            elif isinstance(raw_data, (bytes, bytearray)):
                data_bytes = bytes(raw_data)
            else:
                return None
            bucket.append(
                ParsedWireInstruction(
                    program_id=resolved_account_keys[prog_idx],
                    program_id_index=prog_idx,
                    account_key_indexes=tuple(acct_idxs),
                    accounts=tuple(accounts),
                    data=data_bytes,
                )
            )
    return {k: tuple(v) for k, v in by_top_level.items()}


def _normalize_fetched_transaction(raw: Any) -> Optional[_NormalizedSolanaTx]:
    if not isinstance(raw, dict):
        return None
    slot = raw.get("slot")
    if isinstance(slot, bool) or not isinstance(slot, int) or slot < 0:
        return None
    bt = raw.get("blockTime")
    block_time = bt if (isinstance(bt, int) and not isinstance(bt, bool)) else None

    raw_meta = raw.get("meta")
    if not isinstance(raw_meta, dict):
        return None
    err = raw_meta.get("err")
    raw_logs = raw_meta.get("logMessages")
    log_messages = tuple(raw_logs) if isinstance(raw_logs, list) else None
    raw_loaded = raw_meta.get("loadedAddresses")
    loaded_addresses: Dict[str, List[str]] = {"writable": [], "readonly": []}
    if isinstance(raw_loaded, dict):
        loaded_addresses["writable"] = [str(k) for k in (raw_loaded.get("writable") or ())]
        loaded_addresses["readonly"] = [str(k) for k in (raw_loaded.get("readonly") or ())]

    tx_field = raw.get("transaction")
    try:
        if isinstance(tx_field, (list, tuple)) and len(tx_field) >= 1 and isinstance(tx_field[0], str):
            raw_wire = base64.b64decode(tx_field[0], validate=True)
        elif isinstance(tx_field, str):
            raw_wire = base64.b64decode(tx_field, validate=True)
        elif isinstance(tx_field, (bytes, bytearray)):
            raw_wire = bytes(tx_field)
        else:
            return None
        parsed = decode_wire_solana_transaction(raw_wire, loaded_addresses=loaded_addresses)
    except Exception:
        return None

    inner_by_top_level: Optional[Dict[int, Tuple[ParsedWireInstruction, ...]]] = None
    raw_inner = raw_meta.get("innerInstructions")
    if raw_inner is not None:
        parsed_inner = _parse_inner_instructions(raw_inner, parsed.resolved_account_keys)
        if parsed_inner is None:
            return None
        inner_by_top_level = parsed_inner

    return _NormalizedSolanaTx(
        slot=slot,
        block_time=block_time,
        err=err,
        log_messages=log_messages,
        parsed=parsed,
        inner_instructions_by_top_level=inner_by_top_level,
        loaded_writable=tuple(loaded_addresses["writable"]),
    )


def _fetch_tx_or_pruned(
    rpc: Any,
    rpc_endpoint: str,
    signature: str,
    commitment: str,
) -> Dict[str, Any]:
    get_tx = getattr(rpc, "get_transaction", None)
    raw = get_tx(signature, commitment=commitment)
    if raw is None:
        get_first = getattr(rpc, "get_first_available_block", None)
        if callable(get_first):
            try:
                first_block = get_first()
                if isinstance(first_block, int) and not isinstance(first_block, bool) and first_block > 0:
                    return {
                        "ok": False,
                        "reason": "rpc_history_pruned",
                        "hint": (
                            f"RPC endpoint {rpc_endpoint} only retains blocks starting at slot "
                            f"{first_block} (history pruned). Re-run against an archival Solana "
                            f"RPC via --rpc <url> or SOLANA_RPC_URL=<url>."
                        ),
                    }
            except Exception:
                pass
        return {"ok": False, "reason": "tx_not_found"}

    tx = _normalize_fetched_transaction(raw)
    if tx is None or tx.err is not None:
        return {"ok": False, "reason": "tx_failed"}
    return {"ok": True, "tx": tx}


def _verify_v2_live_pda(
    a: VowV2Attestation,
    protocol: ProtocolHandler,
    rpc: RpcFetcher,
    rpc_endpoint: str,
    global_state_pda: str,
    checks: Dict[str, Any],
) -> Optional[Dict[str, str]]:
    account = rpc(a["account"])
    if account is None:
        return {"reason": "account_closed"}
    owner_b58, data = account

    if owner_b58 != a["program_id"]:
        return {"reason": "owner_mismatch"}
    if protocol.program_id is not None and owner_b58 != protocol.program_id:
        return {"reason": "owner_mismatch"}

    if len(data) < 8 or data[:8] != anchor_discriminator(a["account_kind"]):
        return {"reason": "discriminator_mismatch"}

    try:
        decoded = protocol.decode(data[8:], a["account_kind"])
    except ValueError as exc:
        return {"reason": f"schema_invalid:{exc}"}

    if str(decoded.task_id) != a["task_id"]:
        return {"reason": "field_mismatch:task_id"}
    if decoded.client != a["client"]:
        return {"reason": "field_mismatch:client"}
    if decoded.agent != a["agent"]:
        return {"reason": "field_mismatch:agent"}
    if decoded.platform is not None and decoded.platform != a["platform"]:
        return {"reason": "field_mismatch:platform"}
    if decoded.verification_kind is not None and decoded.verification_kind != a["verification_kind"]:
        return {"reason": "field_mismatch:verification_kind"}
    if str(decoded.composite_score) != a["composite_score"]:
        return {"reason": "field_mismatch:composite_score"}
    if decoded.verification_hash != a["verification_hash"]:
        return {"reason": "field_mismatch:verification_hash"}
    if decoded.content_hash != a["content_hash"]:
        return {"reason": "field_mismatch:content_hash"}
    if decoded.content_id_hash != a["content_id_hash"]:
        return {"reason": "field_mismatch:content_id_hash"}

    settlement = a["settlement"]
    if (
        settlement.get("payment_amount") is not None
        and decoded.payment_amount is not None
        and str(decoded.payment_amount) != settlement["payment_amount"]
    ):
        return {"reason": "field_mismatch:payment_amount"}
    if (
        settlement.get("fee_amount") is not None
        and decoded.fee_amount is not None
        and str(decoded.fee_amount) != settlement["fee_amount"]
    ):
        return {"reason": "field_mismatch:fee_amount"}

    wire_seconds = parse_verified_at_seconds(a["verified_at"])
    if abs(wire_seconds - int(decoded.verified_at)) > 1:
        return {"reason": "field_mismatch:verified_at"}

    oracle_fail = _verify_live_oracle_feed(a, rpc, decoded)
    if oracle_fail is not None:
        return {"reason": oracle_fail}

    resolved = protocol.resolve_state(decoded.state, a["account_kind"])
    if resolved is None or resolved != a["state"]:
        return {"reason": "field_mismatch:state"}

    valid = protocol.valid_states(a["account_kind"])
    if a["state"] not in valid:
        return {"reason": "state_invalid"}

    # ISA-SDK-5: Never silently skip asserted settlement tx signatures on Tier-1 live_pda.
    # If any of verify_tx_signature, create_tx_signature, or submit_tx_signature is asserted,
    # fail closed with rpc_method_unsupported when RPC lacks get_transaction, and verify every
    # asserted signature cryptographically against the chain.
    verify_sig = settlement.get("verify_tx_signature")
    create_sig = settlement.get("create_tx_signature")
    submit_sig = settlement.get("submit_tx_signature")
    if (verify_sig or create_sig or submit_sig) and not callable(
        getattr(rpc, "get_transaction", None)
    ):
        return {
            "reason": "rpc_method_unsupported",
            "hint": "Live-PDA attestation asserts settlement transaction signature(s), which require an RPC connection exposing get_transaction.",
        }

    expected_task_id = int(a["task_id"])
    checked_verify_tx = False
    verify_slot: Optional[int] = None
    fetched_verify_tx: Optional[_NormalizedSolanaTx] = None
    verify_res_ok: Optional[Dict[str, Any]] = None
    create_verified = False
    create_slot: Optional[int] = None
    resolved_create_sig: Optional[str] = None
    resolved_create_ix_index = -1
    fetched_create_tx: Optional[_NormalizedSolanaTx] = None

    if verify_sig:
        fetched = _fetch_tx_or_pruned(rpc, rpc_endpoint, verify_sig, "confirmed")
        if not fetched["ok"]:
            return {k: v for k, v in fetched.items() if k in ("reason", "hint")}
        verify_res = _validate_verify_transaction(a, fetched["tx"], global_state_pda)
        if not verify_res["ok"]:
            return {"reason": verify_res["reason"]}
        verify_slot = fetched["tx"].slot
        fetched_verify_tx = fetched["tx"]
        verify_res_ok = verify_res

        if _tx_has_create_task_for_account(fetched["tx"], a["program_id"], a["account"]):
            if submit_sig is not None and submit_sig != verify_sig:
                return {"reason": "tx_order_invalid"}
            if create_sig is not None and create_sig != verify_sig:
                return {"reason": "pda_lifecycle_discontinuous"}
            cr = _validate_create_transaction(a, fetched["tx"], verify_slot, global_state_pda)
            if not cr["ok"]:
                return {"reason": cr["reason"]}
            if not (cr["create_ix_index"] < verify_res["verify_ix_index"]):
                return {"reason": "tx_order_invalid"}
            pre_verify_same_tx_break = _scan_tx_range_for_lifecycle_break(
                fetched["tx"],
                a,
                expected_task_id,
                global_state_pda,
                min_top_level=cr["create_ix_index"],
                max_top_level_exclusive=verify_res["verify_ix_index"],
                skip_top_level_index=cr["create_ix_index"],
                check_task_reopened=False,
            )
            if pre_verify_same_tx_break is not None:
                return {"reason": pre_verify_same_tx_break}
            post_verify_same_tx_break = _scan_tx_range_for_lifecycle_break(
                fetched["tx"],
                a,
                expected_task_id,
                global_state_pda,
                min_top_level=verify_res["verify_ix_index"],
                max_top_level_exclusive=len(fetched["tx"].parsed.instructions),
                skip_top_level_index=verify_res["verify_ix_index"],
                check_task_reopened=True,
            )
            if post_verify_same_tx_break is not None:
                return {"reason": post_verify_same_tx_break}
            create_verified = True
            create_slot = verify_slot
            resolved_create_sig = verify_sig
            resolved_create_ix_index = cr["create_ix_index"]
            fetched_create_tx = fetched["tx"]
            checks["create_slot"] = verify_slot
        else:
            pre_verify_break = _scan_tx_range_for_lifecycle_break(
                fetched["tx"],
                a,
                expected_task_id,
                global_state_pda,
                min_top_level=0,
                max_top_level_exclusive=verify_res["verify_ix_index"],
                check_task_reopened=False,
            )
            if pre_verify_break is not None:
                return {"reason": pre_verify_break}
            post_verify_break = _scan_tx_range_for_lifecycle_break(
                fetched["tx"],
                a,
                expected_task_id,
                global_state_pda,
                min_top_level=verify_res["verify_ix_index"],
                max_top_level_exclusive=len(fetched["tx"].parsed.instructions),
                skip_top_level_index=verify_res["verify_ix_index"],
                check_task_reopened=True,
            )
            if post_verify_break is not None:
                return {"reason": post_verify_break}

        checks["verify_slot"] = verify_slot
        checks["verify_tx_verified"] = True
        checked_verify_tx = True

    if create_sig and not create_verified:
        if (
            verify_sig
            and create_sig == verify_sig
            and fetched_verify_tx is not None
            and verify_res_ok is not None
            and verify_slot is not None
        ):
            cr = _validate_create_transaction(a, fetched_verify_tx, verify_slot, global_state_pda)
            if not cr["ok"]:
                return {"reason": cr["reason"]}
            if not (cr["create_ix_index"] < verify_res_ok["verify_ix_index"]):
                return {"reason": "tx_order_invalid"}
            create_verified = True
            create_slot = verify_slot
            resolved_create_sig = verify_sig
            resolved_create_ix_index = cr["create_ix_index"]
            fetched_create_tx = fetched_verify_tx
            checks["create_slot"] = verify_slot
        else:
            fetched_create = _fetch_tx_or_pruned(rpc, rpc_endpoint, create_sig, "confirmed")
            if not fetched_create["ok"]:
                return {k: v for k, v in fetched_create.items() if k in ("reason", "hint")}
            cr = _validate_create_transaction(
                a,
                fetched_create["tx"],
                verify_slot if verify_slot is not None else fetched_create["tx"].slot,
                global_state_pda,
            )
            if not cr["ok"]:
                return {"reason": cr["reason"]}
            create_tx_break = _scan_tx_range_for_lifecycle_break(
                fetched_create["tx"],
                a,
                expected_task_id,
                global_state_pda,
                min_top_level=cr["create_ix_index"],
                max_top_level_exclusive=len(fetched_create["tx"].parsed.instructions),
                skip_top_level_index=cr["create_ix_index"],
                check_task_reopened=False,
            )
            if create_tx_break is not None:
                return {"reason": create_tx_break}
            create_verified = True
            create_slot = fetched_create["tx"].slot
            resolved_create_sig = create_sig
            resolved_create_ix_index = cr["create_ix_index"]
            fetched_create_tx = fetched_create["tx"]
            checks["create_slot"] = create_slot

    if submit_sig:
        if verify_sig and submit_sig == verify_sig and verify_res_ok is not None:
            if not verify_res_ok["work_submitted_verified_agent"]:
                return {"reason": "instruction_not_found"}
        else:
            if verify_sig and resolved_create_sig == verify_sig:
                return {"reason": "tx_order_invalid"}
            if verify_res_ok is not None and verify_res_ok["work_submitted_verified_agent"]:
                return {"reason": "pda_lifecycle_discontinuous"}
            if (
                resolved_create_sig is not None
                and submit_sig == resolved_create_sig
                and fetched_create_tx is not None
            ):
                submit_tx = fetched_create_tx
            else:
                fetched_submit = _fetch_tx_or_pruned(rpc, rpc_endpoint, submit_sig, "confirmed")
                if not fetched_submit["ok"]:
                    return {k: v for k, v in fetched_submit.items() if k in ("reason", "hint")}
                submit_tx = fetched_submit["tx"]
            sub_res = _validate_submit_transaction(
                a,
                submit_tx,
                create_slot,
                verify_slot if verify_slot is not None else submit_tx.slot,
                global_state_pda,
            )
            if not sub_res["ok"]:
                return {"reason": sub_res["reason"]}
            if resolved_create_sig is not None and submit_sig == resolved_create_sig:
                if not (resolved_create_ix_index < sub_res["submit_ix_index"]):
                    return {"reason": "tx_order_invalid"}
            else:
                submit_tx_break = _scan_tx_range_for_lifecycle_break(
                    submit_tx,
                    a,
                    expected_task_id,
                    global_state_pda,
                    check_task_reopened=False,
                )
                if submit_tx_break is not None:
                    return {"reason": submit_tx_break}

    if a.get("attester") is not None and not checked_verify_tx:
        if a["program_id"] == SHILLBOT_PROGRAM_ID and a["account_kind"] == "Task":
            gs = _fetch_verified_shillbot_global_state(rpc, a["program_id"])
            if gs is None or a["attester"] not in (gs.oracle_authority, gs.authority):
                return {"reason": "field_mismatch:attester"}
        else:
            return {
                "reason": "field_mismatch:attester",
                "hint": "Non-null attester on live-PDA attestation requires verify_tx_signature verification or on-chain Shillbot GlobalState match.",
            }

    return None


def _tx_invokes_program(tx: _NormalizedSolanaTx, program_id: str) -> bool:
    return (
        any(ix.program_id == program_id for ix in tx.parsed.instructions)
        or program_id in tx.parsed.resolved_account_keys
    )


def _is_account_writable_in_tx(tx: _NormalizedSolanaTx, account: str) -> bool:
    """Solana Sealevel runtime invariant: NO instruction (top-level or CPI at any depth)
    can mutate, create, reopen, or close ``account`` unless ``account`` is write-locked
    in the top-level transaction message (static writable header slice or ALT writable).
    """
    static_keys = tx.parsed.static_account_keys
    header = tx.parsed.header
    writable_signed_end = header.num_required_signatures - header.num_readonly_signed_accounts
    writable_unsigned_end = len(static_keys) - header.num_readonly_unsigned_accounts

    for i, key in enumerate(static_keys):
        if key == account:
            if i < writable_signed_end:
                return True
            if header.num_required_signatures <= i < writable_unsigned_end:
                return True
    return account in tx.loaded_writable


def _tx_has_create_task_for_account(tx: _NormalizedSolanaTx, program_id: str, account: str) -> bool:
    return any(
        ix.program_id == program_id
        and len(ix.accounts) >= 4
        and ix.accounts[1] == account
        and decode_create_task_instruction(ix.data) is not None
        for ix in tx.parsed.instructions
    )


def _tx_has_submit_work_for_account(tx: _NormalizedSolanaTx, program_id: str, account: str) -> bool:
    if not _is_account_writable_in_tx(tx, account) or not _tx_invokes_program(tx, program_id):
        return False
    for ix in tx.parsed.instructions:
        if ix.program_id != program_id:
            continue
        dec = decode_submit_work_instruction(ix.data)
        if dec is None:
            continue
        min_accts = 5 if dec.kind == "submit_work_session" else 4
        if len(ix.accounts) >= min_accts and ix.accounts[0] == account:
            return True
    if tx.inner_instructions_by_top_level is not None:
        for inner_ixs in tx.inner_instructions_by_top_level.values():
            for inner_ix in inner_ixs:
                if inner_ix.program_id != program_id:
                    continue
                dec = decode_submit_work_instruction(inner_ix.data)
                if dec is None:
                    continue
                min_accts = 5 if dec.kind == "submit_work_session" else 4
                if len(inner_ix.accounts) >= min_accts and inner_ix.accounts[0] == account:
                    return True
    return False


@dataclass(frozen=True)
class _TxSubmissionEpochAction:
    kind: str  # "submit" | "reopen"
    top_level_index: int
    is_cpi: bool
    cpi_ordinal: Optional[int] = None
    event_from_logs_only: Optional[WorkSubmittedEvent] = None


def _extract_submission_epoch_actions_in_range(
    tx: _NormalizedSolanaTx,
    a: VowV2Attestation,
    expected_task_id: int,
    global_state_pda: str,
    log_events: Sequence[ParsedProgramDataEvent],
    *,
    min_top_level: int = 0,
    max_top_level_exclusive: Optional[int] = None,
    skip_top_level_index: Optional[int] = None,
) -> List[_TxSubmissionEpochAction]:
    """Extract all submission-epoch actions (``submit_work``/``submit_work_session`` and
    ``TaskReopened``/score-0 ``verify_task*``) targeting ``a["account"]`` within
    ``[min_top_level, max_top_level_exclusive)`` in exact Solana execution order across
    BOTH top-level instructions and CPI inner instructions (VOW-PY-1 & VOW-PY-3).
    """
    if not _is_account_writable_in_tx(tx, a["account"]) or not _tx_invokes_program(
        tx, a["program_id"]
    ):
        return []

    max_idx_excl = (
        len(tx.parsed.instructions)
        if max_top_level_exclusive is None
        else min(max_top_level_exclusive, len(tx.parsed.instructions))
    )
    actions: List[_TxSubmissionEpochAction] = []

    for top_level_idx in range(min_top_level, max_idx_excl):
        if top_level_idx != skip_top_level_index:
            ix = tx.parsed.instructions[top_level_idx]
            if ix.program_id == a["program_id"]:
                sub_dec = decode_submit_work_instruction(ix.data)
                if sub_dec is not None:
                    min_accts = 5 if sub_dec.kind == "submit_work_session" else 4
                    if (
                        len(ix.accounts) >= min_accts
                        and ix.accounts[0] == a["account"]
                        and ix.accounts[1] == global_state_pda
                    ):
                        signer_pos = 4 if sub_dec.kind == "submit_work_session" else 3
                        signer_idx = (
                            ix.account_key_indexes[signer_pos]
                            if len(ix.account_key_indexes) > signer_pos
                            else None
                        )
                        if (
                            signer_idx is not None
                            and signer_idx < tx.parsed.header.num_required_signatures
                        ):
                            actions.append(
                                _TxSubmissionEpochAction(
                                    kind="submit",
                                    top_level_index=top_level_idx,
                                    is_cpi=False,
                                )
                            )
                else:
                    ver_dec = decode_verify_task_instruction(ix.data)
                    if (
                        ver_dec is not None
                        and len(ix.accounts) >= 3
                        and ix.accounts[0] == a["account"]
                        and ix.accounts[1] == global_state_pda
                    ):
                        has_depth1_reopen = any(
                            ev.depth == 1
                            and ev.program_id == a["program_id"]
                            and ev.top_level_index == top_level_idx
                            and (
                                (tr := decode_task_reopened_event(ev.data)) is not None
                                and tr.task_id == expected_task_id
                            )
                            for ev in log_events
                        )
                        if ver_dec.score == 0 or has_depth1_reopen:
                            actions.append(
                                _TxSubmissionEpochAction(
                                    kind="reopen",
                                    top_level_index=top_level_idx,
                                    is_cpi=False,
                                )
                            )

        if tx.inner_instructions_by_top_level is not None:
            inner_ixs = tx.inner_instructions_by_top_level.get(top_level_idx, ())
            shillbot_cpi_ord = 0
            for inner_ix in inner_ixs:
                if inner_ix.program_id != a["program_id"]:
                    continue
                cpi_ord = shillbot_cpi_ord
                shillbot_cpi_ord += 1
                sub_dec = decode_submit_work_instruction(inner_ix.data)
                if sub_dec is not None:
                    min_accts = 5 if sub_dec.kind == "submit_work_session" else 4
                    if (
                        len(inner_ix.accounts) >= min_accts
                        and inner_ix.accounts[0] == a["account"]
                        and inner_ix.accounts[1] == global_state_pda
                    ):
                        actions.append(
                            _TxSubmissionEpochAction(
                                kind="submit",
                                top_level_index=top_level_idx,
                                is_cpi=True,
                                cpi_ordinal=cpi_ord,
                            )
                        )
                    continue
                ver_dec = decode_verify_task_instruction(inner_ix.data)
                if (
                    ver_dec is not None
                    and len(inner_ix.accounts) >= 3
                    and inner_ix.accounts[0] == a["account"]
                    and inner_ix.accounts[1] == global_state_pda
                ):
                    has_cpi_reopen = any(
                        ev.depth >= 2
                        and ev.program_id == a["program_id"]
                        and ev.top_level_index == top_level_idx
                        and ev.cpi_ordinal == cpi_ord
                        and (
                            (tr := decode_task_reopened_event(ev.data)) is not None
                            and tr.task_id == expected_task_id
                        )
                        for ev in log_events
                    )
                    if ver_dec.score == 0 or has_cpi_reopen:
                        actions.append(
                            _TxSubmissionEpochAction(
                                kind="reopen",
                                top_level_index=top_level_idx,
                                is_cpi=True,
                            )
                        )
        else:
            # Stripped / legacy RPC without meta.innerInstructions: a["account"] is ALREADY
            # verified writable in this tx, so fail closed on depth >= 2 WorkSubmitted /
            # TaskReopened events matching expected_task_id in exact log execution order.
            for ev in log_events:
                if (
                    ev.program_id != a["program_id"]
                    or ev.depth < 2
                    or ev.top_level_index != top_level_idx
                ):
                    continue
                tr = decode_task_reopened_event(ev.data)
                if tr is not None and tr.task_id == expected_task_id:
                    actions.append(
                        _TxSubmissionEpochAction(
                            kind="reopen",
                            top_level_index=top_level_idx,
                            is_cpi=True,
                        )
                    )
                    continue
                ws = decode_work_submitted_event(ev.data)
                if ws is not None and ws.task_id == expected_task_id:
                    actions.append(
                        _TxSubmissionEpochAction(
                            kind="submit",
                            top_level_index=top_level_idx,
                            is_cpi=True,
                            event_from_logs_only=ws,
                        )
                    )

    return actions


def _validate_submit_action(
    a: VowV2Attestation,
    tx: _NormalizedSolanaTx,
    expected_task_id: int,
    action: _TxSubmissionEpochAction,
    log_events: Sequence[ParsedProgramDataEvent],
    min_slot: Optional[int],
    max_slot: int,
) -> Dict[str, Any]:
    if tx.slot > max_slot or (min_slot is not None and tx.slot < min_slot):
        return {"ok": False, "reason": "tx_order_invalid"}

    if action.event_from_logs_only is not None:
        ws = action.event_from_logs_only
    else:
        matched_events = [
            ev
            for ev in log_events
            if ev.program_id == a["program_id"]
            and ev.top_level_index == action.top_level_index
            and (
                (not action.is_cpi and ev.depth == 1)
                or (action.is_cpi and ev.depth >= 2 and ev.cpi_ordinal == action.cpi_ordinal)
            )
        ]
        ws_events = [
            ev for ev in (decode_work_submitted_event(e.data) for e in matched_events) if ev is not None
        ]
        if not ws_events:
            return {"ok": False, "reason": "event_not_found"}
        ws = next((e for e in ws_events if e.task_id == expected_task_id), ws_events[0])

    if ws.task_id != expected_task_id:
        return {"ok": False, "reason": "field_mismatch:task_id"}
    if ws.agent != a["agent"]:
        return {"ok": False, "reason": "field_mismatch:agent"}
    if a.get("content_id_hash") is not None and ws.content_id_hash != a["content_id_hash"]:
        return {"ok": False, "reason": "field_mismatch:content_id_hash"}
    return {"ok": True, "submit_ix_index": action.top_level_index}


def _handle_pre_verify_submit_or_reopen(
    sig: str,
    mid_tx: _NormalizedSolanaTx,
    a: VowV2Attestation,
    expected_task_id: int,
    global_state_pda: str,
    min_slot: Optional[int],
    verify_slot: int,
    submit_sig: Optional[str],
    state: Dict[str, bool],
    *,
    min_top_level: int = 0,
    max_top_level_exclusive: Optional[int] = None,
) -> Dict[str, Any]:
    log_res = parse_program_log_events(
        mid_tx.log_messages,
        a["program_id"],
        [ix.program_id for ix in mid_tx.parsed.instructions],
    )
    if not log_res.ok:
        return {"ok": False, "reason": "logs_truncated"}

    actions = _extract_submission_epoch_actions_in_range(
        mid_tx,
        a,
        expected_task_id,
        global_state_pda,
        log_res.events,
        min_top_level=min_top_level,
        max_top_level_exclusive=max_top_level_exclusive,
    )
    if not actions:
        if submit_sig is not None and sig == submit_sig:
            return {"ok": False, "reason": "tx_order_invalid"}
        return {"ok": True}

    if state["checked_latest_submit"]:
        # Winning submission already bound in a later tx (or verify_tx). Earlier TaskReopened
        # and earlier submit_work from a prior submission epoch are allowed, UNLESS the caller
        # explicitly pointed submit_tx_signature to this stale pre-reopen tx.
        if submit_sig is not None and sig == submit_sig:
            return {"ok": False, "reason": "pda_lifecycle_discontinuous"}
        return {"ok": True}

    last_action = actions[-1]
    if last_action.kind == "reopen":
        # Crossed a TaskReopened / score-0 verify boundary backwards before finding any winning submission.
        return {"ok": False, "reason": "pda_lifecycle_discontinuous"}

    if submit_sig is not None and sig != submit_sig:
        # Caller's explicit submit_tx_signature is NOT the latest submission before verify_tx.
        return {"ok": False, "reason": "pda_lifecycle_discontinuous"}

    validated = _validate_submit_action(
        a,
        mid_tx,
        expected_task_id,
        last_action,
        log_res.events,
        min_slot,
        verify_slot,
    )
    if not validated["ok"]:
        return {"ok": False, "reason": validated["reason"]}

    state["work_submitted_verified_agent"] = True
    state["checked_latest_submit"] = True
    if submit_sig is not None and sig == submit_sig:
        state["seen_explicit_submit"] = True
    return {"ok": True}


def _validate_verify_transaction(
    a: VowV2Attestation,
    tx: _NormalizedSolanaTx,
    global_state_pda: str,
) -> Dict[str, Any]:
    expected_kind = "verify_task_attested" if a["verification_kind"] == 1 else "verify_task"
    matched_ix = None
    matched_ix_index = -1
    decoded_ix = None

    # Scan in reverse execution order so a multi-instruction tx containing an earlier
    # score-0 TaskReopened + re-submit + later winning verify_task* binds to the latest
    # verify_task* targeting a["account"] (VOW-PY-1).
    for ix_idx in range(len(tx.parsed.instructions) - 1, -1, -1):
        ix = tx.parsed.instructions[ix_idx]
        if ix.program_id != a["program_id"]:
            continue
        dec = decode_verify_task_instruction(ix.data)
        if dec is None or dec.kind != expected_kind:
            continue
        if len(ix.accounts) >= 3 and ix.accounts[0] == a["account"]:
            matched_ix = ix
            matched_ix_index = ix_idx
            decoded_ix = dec
            break

    if matched_ix is None or decoded_ix is None or matched_ix_index < 0:
        return {"ok": False, "reason": "instruction_not_found"}
    if matched_ix.accounts[1] != global_state_pda:
        return {"ok": False, "reason": "instruction_not_found"}

    attester_idx = matched_ix.account_key_indexes[2] if len(matched_ix.account_key_indexes) > 2 else None
    if attester_idx is None or attester_idx >= tx.parsed.header.num_required_signatures:
        return {"ok": False, "reason": "instruction_not_found"}
    if a.get("attester") is not None and matched_ix.accounts[2] != a["attester"]:
        return {"ok": False, "reason": "field_mismatch:attester"}
    if (
        a["verification_kind"] == 0
        and a.get("oracle_feed") is not None
        and matched_ix.accounts[2] != a["oracle_feed"]
    ):
        return {"ok": False, "reason": "field_mismatch:oracle_feed"}

    if str(decoded_ix.score) != a["composite_score"]:
        return {"ok": False, "reason": "field_mismatch:composite_score"}
    if decoded_ix.verification_hash != a["verification_hash"]:
        return {"ok": False, "reason": "field_mismatch:verification_hash"}

    log_res = parse_program_log_events(
        tx.log_messages,
        a["program_id"],
        [ix.program_id for ix in tx.parsed.instructions],
    )
    if not log_res.ok:
        return {"ok": False, "reason": "logs_truncated"}

    verify_depth1 = [
        ev
        for ev in log_res.events
        if ev.depth == 1
        and ev.program_id == a["program_id"]
        and ev.top_level_index == matched_ix_index
    ]
    tv_events = [
        ev for ev in (decode_task_verified_event(e.data) for e in verify_depth1) if ev is not None
    ]
    if not tv_events:
        return {"ok": False, "reason": "event_not_found"}

    expected_task_id = int(a["task_id"])
    tv = next((ev for ev in tv_events if ev.task_id == expected_task_id), tv_events[0])
    if tv.task_id != expected_task_id:
        return {"ok": False, "reason": "field_mismatch:task_id"}
    if str(tv.composite_score) != a["composite_score"]:
        return {"ok": False, "reason": "field_mismatch:composite_score"}
    if tv.verification_hash != a["verification_hash"]:
        return {"ok": False, "reason": "field_mismatch:verification_hash"}

    settlement = a["settlement"]
    if settlement.get("payment_amount") is not None and str(tv.payment_amount) != settlement["payment_amount"]:
        return {"ok": False, "reason": "field_mismatch:payment_amount"}
    if settlement.get("fee_amount") is not None and str(tv.fee_amount) != settlement["fee_amount"]:
        return {"ok": False, "reason": "field_mismatch:fee_amount"}

    wire_seconds = parse_verified_at_seconds(a["verified_at"])
    if tx.block_time is None or abs(wire_seconds - tx.block_time) > 1:
        return {"ok": False, "reason": "field_mismatch:verified_at"}

    # M2 / bundled submission check before matched_ix_index (top-level AND CPI, reverse-aware
    # with TaskReopened boundary enforcement, VOW-PY-1 & VOW-PY-3). If a create_task for
    # a["account"] precedes matched_ix_index in the same tx, restrict submission search to
    # strictly after it.
    min_bundled_submit_idx = 0
    for i in range(matched_ix_index - 1, -1, -1):
        ix = tx.parsed.instructions[i]
        if (
            ix.program_id == a["program_id"]
            and len(ix.accounts) >= 4
            and ix.accounts[1] == a["account"]
            and decode_create_task_instruction(ix.data) is not None
        ):
            min_bundled_submit_idx = i + 1
            break

    work_submitted_verified_agent = False
    bundled_actions = _extract_submission_epoch_actions_in_range(
        tx,
        a,
        expected_task_id,
        global_state_pda,
        log_res.events,
        min_top_level=min_bundled_submit_idx,
        max_top_level_exclusive=matched_ix_index,
    )
    if bundled_actions:
        last_action = bundled_actions[-1]
        if last_action.kind == "reopen":
            return {"ok": False, "reason": "pda_lifecycle_discontinuous"}
        sub_check = _validate_submit_action(
            a,
            tx,
            expected_task_id,
            last_action,
            log_res.events,
            None,
            tx.slot,
        )
        if not sub_check["ok"]:
            return {"ok": False, "reason": sub_check["reason"]}
        work_submitted_verified_agent = True

    return {
        "ok": True,
        "task_verified": tv,
        "work_submitted_verified_agent": work_submitted_verified_agent,
        "verify_ix_index": matched_ix_index,
    }


def _validate_create_transaction(
    a: VowV2Attestation,
    tx: _NormalizedSolanaTx,
    verify_slot: int,
    global_state_pda: str,
) -> Dict[str, Any]:
    if tx.slot > verify_slot:
        return {"ok": False, "reason": "tx_order_invalid"}

    matched_ix = None
    matched_ix_index = -1
    decoded_ix = None
    for ix_idx, ix in enumerate(tx.parsed.instructions):
        if ix.program_id != a["program_id"]:
            continue
        dec = decode_create_task_instruction(ix.data)
        if dec is None:
            continue
        if len(ix.accounts) >= 4 and ix.accounts[1] == a["account"]:
            matched_ix = ix
            matched_ix_index = ix_idx
            decoded_ix = dec
            break
    if matched_ix is None or decoded_ix is None or matched_ix_index < 0:
        return {"ok": False, "reason": "instruction_not_found"}

    if matched_ix.accounts[0] != global_state_pda:
        return {"ok": False, "reason": "instruction_not_found"}
    if matched_ix.accounts[3] != a["client"]:
        return {"ok": False, "reason": "field_mismatch:client"}
    client_idx = matched_ix.account_key_indexes[3] if len(matched_ix.account_key_indexes) > 3 else None
    if client_idx is None or client_idx >= tx.parsed.header.num_required_signatures:
        return {"ok": False, "reason": "instruction_not_found"}

    expected_task_id = int(a["task_id"])
    if decoded_ix.nonce != expected_task_id:
        return {"ok": False, "reason": "field_mismatch:task_id"}
    if decoded_ix.platform != a["platform"]:
        return {"ok": False, "reason": "field_mismatch:platform"}
    if a.get("content_hash") is not None and decoded_ix.content_hash != a["content_hash"]:
        return {"ok": False, "reason": "field_mismatch:content_hash"}
    if decoded_ix.verification_kind is not None and decoded_ix.verification_kind != a["verification_kind"]:
        return {"ok": False, "reason": "field_mismatch:verification_kind"}

    log_res = parse_program_log_events(
        tx.log_messages,
        a["program_id"],
        [ix.program_id for ix in tx.parsed.instructions],
    )
    if not log_res.ok:
        return {"ok": False, "reason": "logs_truncated"}
    depth1 = [
        ev
        for ev in log_res.events
        if ev.depth == 1
        and ev.program_id == a["program_id"]
        and ev.top_level_index == matched_ix_index
    ]
    created_events = [
        ev for ev in (decode_task_created_event(e.data) for e in depth1) if ev is not None
    ]
    if not created_events:
        return {"ok": False, "reason": "event_not_found"}
    ev = next((e for e in created_events if e.task_id == expected_task_id), created_events[0])
    if ev.task_id != expected_task_id:
        return {"ok": False, "reason": "field_mismatch:task_id"}
    if ev.client != a["client"]:
        return {"ok": False, "reason": "field_mismatch:client"}
    if ev.platform != a["platform"]:
        return {"ok": False, "reason": "field_mismatch:platform"}

    return {"ok": True, "create_ix_index": matched_ix_index}


def _validate_submit_transaction(
    a: VowV2Attestation,
    tx: _NormalizedSolanaTx,
    min_slot: Optional[int],
    max_slot: int,
    global_state_pda: str,
    *,
    min_top_level: int = 0,
    max_top_level_exclusive: Optional[int] = None,
) -> Dict[str, Any]:
    if tx.slot > max_slot or (min_slot is not None and tx.slot < min_slot):
        return {"ok": False, "reason": "tx_order_invalid"}

    log_res = parse_program_log_events(
        tx.log_messages,
        a["program_id"],
        [ix.program_id for ix in tx.parsed.instructions],
    )
    if not log_res.ok:
        return {"ok": False, "reason": "logs_truncated"}
    expected_task_id = int(a["task_id"])
    actions = _extract_submission_epoch_actions_in_range(
        tx,
        a,
        expected_task_id,
        global_state_pda,
        log_res.events,
        min_top_level=min_top_level,
        max_top_level_exclusive=max_top_level_exclusive,
    )
    if not actions:
        return {"ok": False, "reason": "instruction_not_found"}

    # Bind strictly to the latest submission-epoch action in execution order (VOW-PY-1):
    # if a TaskReopened / score-0 verify_task* follows submit_work with no later submit_work,
    # reject fail-closed as pda_lifecycle_discontinuous.
    last_action = actions[-1]
    if last_action.kind == "reopen":
        return {"ok": False, "reason": "pda_lifecycle_discontinuous"}
    return _validate_submit_action(
        a,
        tx,
        expected_task_id,
        last_action,
        log_res.events,
        min_slot,
        max_slot,
    )


def _validate_finalize_transaction(
    a: VowV2Attestation,
    tx: _NormalizedSolanaTx,
    verify_slot: int,
    task_verified: TaskVerifiedEvent,
    work_submitted_verified_agent: bool,
    global_state_pda: str,
) -> Dict[str, Any]:
    if not (verify_slot < tx.slot):
        return {"ok": False, "reason": "tx_order_invalid"}

    log_res = parse_program_log_events(
        tx.log_messages,
        a["program_id"],
        [ix.program_id for ix in tx.parsed.instructions],
    )
    if not log_res.ok:
        return {"ok": False, "reason": "logs_truncated"}
    expected_task_id = int(a["task_id"])
    settlement = a["settlement"]
    matched_fin_ix_index = -1

    if settlement["state"] == "finalized":
        fin_match = next(
            (
                (idx, ix)
                for idx, ix in enumerate(tx.parsed.instructions)
                if ix.program_id == a["program_id"]
                and ix.data == SHILLBOT_INSTRUCTION_DISCRIMINATORS["finalize_task"]
                and len(ix.accounts) >= 5
                and ix.accounts[0] == a["account"]
            ),
            None,
        )
        if fin_match is None:
            return {"ok": False, "reason": "instruction_not_found"}
        fin_ix_index, fin_ix = fin_match
        matched_fin_ix_index = fin_ix_index
        if fin_ix.accounts[1] != global_state_pda:
            return {"ok": False, "reason": "instruction_not_found"}
        if fin_ix.accounts[3] != a["client"]:
            return {"ok": False, "reason": "field_mismatch:client"}

        fin_depth1 = [
            ev
            for ev in log_res.events
            if ev.depth == 1
            and ev.program_id == a["program_id"]
            and ev.top_level_index == fin_ix_index
        ]
        fin_events = [
            ev for ev in (decode_task_finalized_event(e.data) for e in fin_depth1) if ev is not None
        ]
        if not fin_events:
            return {"ok": False, "reason": "event_not_found"}
        fin_ev = next((e for e in fin_events if e.task_id == expected_task_id), fin_events[0])
        if fin_ev.task_id != expected_task_id:
            return {"ok": False, "reason": "field_mismatch:task_id"}
        if fin_ev.agent != a["agent"]:
            return {"ok": False, "reason": "field_mismatch:agent"}
        if fin_ev.payment_amount != task_verified.payment_amount:
            return {"ok": False, "reason": "field_mismatch:payment_amount"}
        if fin_ev.fee_amount != task_verified.fee_amount:
            return {"ok": False, "reason": "field_mismatch:fee_amount"}
        if settlement.get("payment_amount") is not None and str(fin_ev.payment_amount) != settlement["payment_amount"]:
            return {"ok": False, "reason": "field_mismatch:payment_amount"}
        if settlement.get("fee_amount") is not None and str(fin_ev.fee_amount) != settlement["fee_amount"]:
            return {"ok": False, "reason": "field_mismatch:fee_amount"}
        # VOW-PY-3: TaskFinalized does not carry content_id_hash; fail closed if the
        # receipt asserts a non-null content_id_hash without a verified WorkSubmitted binding.
        if a.get("content_id_hash") is not None and not work_submitted_verified_agent:
            return {"ok": False, "reason": "event_not_found"}

    elif settlement["state"] == "resolved_agent_won":
        rc_match = next(
            (
                (idx, ix)
                for idx, ix in enumerate(tx.parsed.instructions)
                if ix.program_id == a["program_id"]
                and len(ix.accounts) >= 8
                and ix.accounts[0] == a["account"]
                and decode_resolve_challenge_instruction(ix.data) is not None
            ),
            None,
        )
        rcd_match = (
            None
            if rc_match is not None
            else next(
                (
                    (idx, ix)
                    for idx, ix in enumerate(tx.parsed.instructions)
                    if ix.program_id == a["program_id"]
                    and ix.data == SHILLBOT_INSTRUCTION_DISCRIMINATORS["resolve_challenge_default"]
                    and len(ix.accounts) >= 7
                    and ix.accounts[0] == a["account"]
                ),
                None,
            )
        )
        if rc_match is not None:
            rc_ix_index, rc_ix = rc_match
            matched_fin_ix_index = rc_ix_index
            challenger_won = decode_resolve_challenge_instruction(rc_ix.data)
            if challenger_won:
                return {"ok": False, "reason": "state_invalid"}
            if rc_ix.accounts[2] != global_state_pda:
                return {"ok": False, "reason": "instruction_not_found"}
            auth_idx = rc_ix.account_key_indexes[3] if len(rc_ix.account_key_indexes) > 3 else None
            if auth_idx is None or auth_idx >= tx.parsed.header.num_required_signatures:
                return {"ok": False, "reason": "instruction_not_found"}
            if rc_ix.accounts[5] != a["client"]:
                return {"ok": False, "reason": "field_mismatch:client"}
            if not work_submitted_verified_agent:
                return {"ok": False, "reason": "event_not_found"}

            rc_depth1 = [
                ev
                for ev in log_res.events
                if ev.depth == 1
                and ev.program_id == a["program_id"]
                and ev.top_level_index == rc_ix_index
            ]
            rc_events = [
                ev for ev in (decode_challenge_resolved_event(e.data) for e in rc_depth1) if ev is not None
            ]
            if not rc_events:
                return {"ok": False, "reason": "event_not_found"}
            rc_ev = next((e for e in rc_events if e.task_id == expected_task_id), rc_events[0])
            if rc_ev.task_id != expected_task_id:
                return {"ok": False, "reason": "field_mismatch:task_id"}
            if rc_ev.challenger_won:
                return {"ok": False, "reason": "state_invalid"}
        elif rcd_match is not None:
            rcd_ix_index, rcd_ix = rcd_match
            matched_fin_ix_index = rcd_ix_index
            if rcd_ix.accounts[2] != global_state_pda:
                return {"ok": False, "reason": "instruction_not_found"}
            if rcd_ix.accounts[4] != a["client"]:
                return {"ok": False, "reason": "field_mismatch:client"}
            if not work_submitted_verified_agent:
                return {"ok": False, "reason": "event_not_found"}

            rcd_depth1 = [
                ev
                for ev in log_res.events
                if ev.depth == 1
                and ev.program_id == a["program_id"]
                and ev.top_level_index == rcd_ix_index
            ]
            rcd_events = [
                ev
                for ev in (decode_challenge_default_resolved_event(e.data) for e in rcd_depth1)
                if ev is not None
            ]
            if not rcd_events:
                return {"ok": False, "reason": "event_not_found"}
            rcd_ev = next((e for e in rcd_events if e.task_id == expected_task_id), rcd_events[0])
            if rcd_ev.task_id != expected_task_id:
                return {"ok": False, "reason": "field_mismatch:task_id"}
            if rcd_ev.payment_amount != task_verified.payment_amount:
                return {"ok": False, "reason": "field_mismatch:payment_amount"}
            if rcd_ev.fee_amount != task_verified.fee_amount:
                return {"ok": False, "reason": "field_mismatch:fee_amount"}
            if settlement.get("payment_amount") is not None and str(rcd_ev.payment_amount) != settlement["payment_amount"]:
                return {"ok": False, "reason": "field_mismatch:payment_amount"}
            if settlement.get("fee_amount") is not None and str(rcd_ev.fee_amount) != settlement["fee_amount"]:
                return {"ok": False, "reason": "field_mismatch:fee_amount"}
        else:
            return {"ok": False, "reason": "instruction_not_found"}
    else:
        return {"ok": False, "reason": "state_invalid"}

    if settlement.get("finalized_at") is not None:
        wire_fin = parse_verified_at_seconds(settlement["finalized_at"])
        if tx.block_time is None or abs(wire_fin - tx.block_time) > 1:
            return {"ok": False, "reason": "field_mismatch:finalized_at"}

    return {"ok": True, "finalize_ix_index": matched_fin_ix_index}


def _instruction_targets_task_pda(
    breaking_kind: str,
    ix: ParsedWireInstruction,
    task_account: str,
    global_state_pda: str,
) -> bool:
    if breaking_kind == "create_task":
        return len(ix.accounts) >= 4 and ix.accounts[1] == task_account
    if breaking_kind == "finalize_task":
        return len(ix.accounts) >= 5 and ix.accounts[0] == task_account
    if breaking_kind == "expire_task":
        return len(ix.accounts) >= 3 and ix.accounts[0] == task_account
    if breaking_kind == "resolve_challenge":
        return len(ix.accounts) >= 8 and ix.accounts[0] == task_account
    if breaking_kind == "resolve_challenge_default":
        return len(ix.accounts) >= 7 and ix.accounts[0] == task_account
    if breaking_kind == "emergency_return":
        return (
            len(ix.accounts) >= 4
            and ix.accounts[0] == global_state_pda
            and task_account in ix.accounts[2:]
        )
    return False


def _scan_tx_range_for_lifecycle_break(
    tx: _NormalizedSolanaTx,
    a: VowV2Attestation,
    expected_task_id: int,
    global_state_pda: str,
    *,
    min_top_level: int = 0,
    max_top_level_exclusive: Optional[int] = None,
    skip_top_level_index: Optional[int] = None,
    ignore_create_task: bool = False,
    check_task_reopened: bool = False,
) -> Optional[str]:
    # Sealevel runtime invariant (VOW-PY-4 / VOW-2): if a["account"] is not write-locked
    # in this tx (or a["program_id"] is never referenced), no instruction or CPI can
    # mutate/close/reopen a["account"].
    if not _is_account_writable_in_tx(tx, a["account"]) or not _tx_invokes_program(
        tx, a["program_id"]
    ):
        return None

    max_idx_excl = (
        len(tx.parsed.instructions)
        if max_top_level_exclusive is None
        else min(max_top_level_exclusive, len(tx.parsed.instructions))
    )
    breaking_top_level_indexes = set()
    verify_top_level_indexes = set()
    verify_cpi_targets = set()
    other_task_targeting_top_level_indexes = set()
    other_task_targeting_cpi_targets = set()

    for ix_idx in range(min_top_level, max_idx_excl):
        if ix_idx == skip_top_level_index:
            continue
        ix = tx.parsed.instructions[ix_idx]
        if ix.program_id != a["program_id"]:
            continue
        breaking = classify_lifecycle_breaking_instruction(ix.data)
        if breaking is not None:
            if ignore_create_task and breaking == "create_task":
                continue
            if _instruction_targets_task_pda(breaking, ix, a["account"], global_state_pda):
                breaking_top_level_indexes.add(ix_idx)
            continue
        ver_dec = decode_verify_task_instruction(ix.data)
        if ver_dec is not None:
            if (
                check_task_reopened
                and len(ix.accounts) >= 3
                and ix.accounts[0] == a["account"]
                and ix.accounts[1] == global_state_pda
            ):
                if ver_dec.score == 0:
                    breaking_top_level_indexes.add(ix_idx)
                else:
                    verify_top_level_indexes.add(ix_idx)
            continue
        if a["account"] in ix.accounts:
            other_task_targeting_top_level_indexes.add(ix_idx)

    if tx.inner_instructions_by_top_level is not None:
        for top_idx, inner_ixs in tx.inner_instructions_by_top_level.items():
            if top_idx < min_top_level or top_idx >= max_idx_excl:
                continue
            shillbot_cpi_ord = 0
            for inner_ix in inner_ixs:
                if inner_ix.program_id != a["program_id"]:
                    continue
                cpi_ord = shillbot_cpi_ord
                shillbot_cpi_ord += 1
                breaking = classify_lifecycle_breaking_instruction(inner_ix.data)
                if breaking is not None:
                    if ignore_create_task and breaking == "create_task":
                        continue
                    if _instruction_targets_task_pda(
                        breaking, inner_ix, a["account"], global_state_pda
                    ):
                        breaking_top_level_indexes.add(top_idx)
                    continue
                ver_dec = decode_verify_task_instruction(inner_ix.data)
                if ver_dec is not None:
                    if (
                        check_task_reopened
                        and len(inner_ix.accounts) >= 3
                        and inner_ix.accounts[0] == a["account"]
                        and inner_ix.accounts[1] == global_state_pda
                    ):
                        if ver_dec.score == 0:
                            breaking_top_level_indexes.add(top_idx)
                        else:
                            verify_cpi_targets.add((top_idx, cpi_ord))
                    continue
                if a["account"] in inner_ix.accounts:
                    other_task_targeting_cpi_targets.add((top_idx, cpi_ord))

    if breaking_top_level_indexes:
        return "pda_lifecycle_discontinuous"

    mid_logs = parse_program_log_events(
        tx.log_messages,
        a["program_id"],
        [ix.program_id for ix in tx.parsed.instructions],
    )
    if not mid_logs.ok:
        return "logs_truncated"

    has_inner_instructions = tx.inner_instructions_by_top_level is not None
    for ev in mid_logs.events:
        if ev.program_id != a["program_id"]:
            continue
        if ev.top_level_index < min_top_level or ev.top_level_index >= max_idx_excl:
            continue
        if ev.depth == 1 and ev.top_level_index == skip_top_level_index:
            continue
        d = ev.data
        c_ev = decode_task_created_event(d)
        f_ev = None if c_ev is not None else decode_task_finalized_event(d)
        rc_ev = None if (c_ev is not None or f_ev is not None) else decode_challenge_resolved_event(d)
        rcd_ev = (
            None
            if (c_ev is not None or f_ev is not None or rc_ev is not None)
            else decode_challenge_default_resolved_event(d)
        )
        exp_ev = (
            None
            if (c_ev is not None or f_ev is not None or rc_ev is not None or rcd_ev is not None)
            else decode_task_expired_event(d)
        )
        em_ev = (
            None
            if (
                c_ev is not None
                or f_ev is not None
                or rc_ev is not None
                or rcd_ev is not None
                or exp_ev is not None
            )
            else decode_emergency_return_event(d)
        )
        tr_ev = (
            None
            if (
                not check_task_reopened
                or c_ev is not None
                or f_ev is not None
                or rc_ev is not None
                or rcd_ev is not None
                or exp_ev is not None
                or em_ev is not None
            )
            else decode_task_reopened_event(d)
        )

        is_breaking_task_created = (
            not ignore_create_task
            and c_ev is not None
            and c_ev.task_id == expected_task_id
            and c_ev.client == a["client"]
        )
        is_breaking_task_reopened = (
            check_task_reopened
            and tr_ev is not None
            and tr_ev.task_id == expected_task_id
        )
        is_other_breaking_event = (
            (f_ev is not None and f_ev.task_id == expected_task_id)
            or (rc_ev is not None and rc_ev.task_id == expected_task_id)
            or (rcd_ev is not None and rcd_ev.task_id == expected_task_id)
            or (exp_ev is not None and exp_ev.task_id == expected_task_id)
            or (em_ev is not None and expected_task_id in em_ev.task_ids)
        )
        if not is_breaking_task_created and not is_breaking_task_reopened and not is_other_breaking_event:
            continue

        if ev.depth == 1:
            if (
                is_breaking_task_created
                or (
                    is_breaking_task_reopened
                    and (
                        ev.top_level_index in verify_top_level_indexes
                        or ev.top_level_index in other_task_targeting_top_level_indexes
                    )
                )
                or (
                    is_other_breaking_event
                    and ev.top_level_index in other_task_targeting_top_level_indexes
                )
            ):
                return "pda_lifecycle_discontinuous"
        elif has_inner_instructions:
            cpi_key = (ev.top_level_index, ev.cpi_ordinal) if ev.cpi_ordinal is not None else None
            if (
                is_breaking_task_created
                or (
                    is_breaking_task_reopened
                    and cpi_key is not None
                    and (
                        cpi_key in verify_cpi_targets
                        or cpi_key in other_task_targeting_cpi_targets
                    )
                )
                or (
                    is_other_breaking_event
                    and cpi_key is not None
                    and cpi_key in other_task_targeting_cpi_targets
                )
            ):
                return "pda_lifecycle_discontinuous"
        else:
            # Legacy fixture / stripped RPC without meta.innerInstructions (a["account"] is
            # ALREADY verified writable above): fail closed on breaking CPI events matching
            # expected_task_id.
            return "pda_lifecycle_discontinuous"
    return None


def _check_program_tx_for_lifecycle_break(
    tx: _NormalizedSolanaTx,
    a: VowV2Attestation,
    expected_task_id: int,
    global_state_pda: str,
    ignore_create_task: bool = False,
    check_task_reopened: bool = False,
) -> Optional[str]:
    return _scan_tx_range_for_lifecycle_break(
        tx,
        a,
        expected_task_id,
        global_state_pda,
        ignore_create_task=ignore_create_task,
        check_task_reopened=check_task_reopened,
    )


def _walk_paginated_program_history(
    rpc: Any,
    rpc_endpoint: str,
    a: VowV2Attestation,
    before_sig: str,
    until_sig: Optional[str],
    on_program_tx: Callable[[str, _NormalizedSolanaTx], Dict[str, Any]],
    max_continuity_pages: Optional[int] = None,
) -> Dict[str, Any]:
    max_pages = (
        max_continuity_pages
        if (
            isinstance(max_continuity_pages, int)
            and not isinstance(max_continuity_pages, bool)
            and max_continuity_pages >= 1
        )
        else DEFAULT_CONTINUITY_MAX_PAGES
    )
    get_sigs = getattr(rpc, "get_signatures_for_address", None)
    cursor_before: Optional[str] = before_sig
    seen = {before_sig}
    exhausted = False

    for _page in range(max_pages):
        batch = get_sigs(
            a["account"],
            before=cursor_before,
            until=until_sig,
            limit=CONTINUITY_PAGE_SIZE,
            commitment="finalized",
        )
        if not batch:
            exhausted = True
            break

        made_progress = False
        for sig_info in batch:
            sig = sig_info["signature"]
            if until_sig is not None and sig == until_sig:
                exhausted = True
                break
            if sig in seen:
                continue
            seen.add(sig)
            made_progress = True

            # Failed intermediate transactions rolled back on-chain and cannot mutate/close the PDA.
            if sig_info.get("err") is not None:
                continue

            mid_res = _fetch_tx_or_pruned(rpc, rpc_endpoint, sig, "finalized")
            if not mid_res["ok"]:
                if mid_res["reason"] == "rpc_history_pruned":
                    return mid_res
                return {"ok": False, "reason": "pda_lifecycle_discontinuous"}

            # Filter strictly for transactions that BOTH invoke a["program_id"] AND write-lock
            # a["account"] (immune to Memo/SOL spam and read-only remaining_account spoofs).
            if not _tx_invokes_program(mid_res["tx"], a["program_id"]) or not _is_account_writable_in_tx(
                mid_res["tx"], a["account"]
            ):
                continue

            decision = on_program_tx(sig, mid_res["tx"])
            action = decision.get("action")
            if action == "fail":
                return {
                    "ok": False,
                    "reason": decision["reason"],
                    **({"hint": decision["hint"]} if decision.get("hint") else {}),
                }
            if action == "stop":
                return {"ok": True, "stopped_early": True}

        if exhausted:
            break
        if len(batch) < CONTINUITY_PAGE_SIZE:
            exhausted = True
            break
        if not made_progress:
            return {"ok": False, "reason": "pda_lifecycle_discontinuous"}
        cursor_before = batch[-1]["signature"]

    if not exhausted:
        return {"ok": False, "reason": "pda_lifecycle_discontinuous"}
    return {"ok": True, "stopped_early": False}


def _verify_v2_finalized_tx_anchored(
    a: VowV2Attestation,
    rpc: Any,
    rpc_endpoint: str,
    global_state_pda: str,
    checks: Dict[str, Any],
    *,
    max_continuity_pages: Optional[int] = None,
) -> Optional[Dict[str, str]]:
    if not callable(getattr(rpc, "get_transaction", None)) or not callable(
        getattr(rpc, "get_signatures_for_address", None)
    ):
        return {
            "reason": "rpc_method_unsupported",
            "hint": "Finalized VOW v2 verification requires an RPC connection exposing get_transaction and get_signatures_for_address.",
        }

    settlement = a["settlement"]
    verify_sig = settlement["verify_tx_signature"]
    finalize_sig = settlement["finalize_tx_signature"]
    create_sig = settlement.get("create_tx_signature")
    submit_sig = settlement.get("submit_tx_signature")
    expected_task_id = int(a["task_id"])

    # 1. Fetch & validate verify_tx.
    fetched_verify = _fetch_tx_or_pruned(rpc, rpc_endpoint, verify_sig, "finalized")
    if not fetched_verify["ok"]:
        return {k: v for k, v in fetched_verify.items() if k in ("reason", "hint")}
    verify_res = _validate_verify_transaction(a, fetched_verify["tx"], global_state_pda)
    if not verify_res["ok"]:
        return {"reason": verify_res["reason"]}
    verify_slot = fetched_verify["tx"].slot
    checks["verify_slot"] = verify_slot

    # 1b. Fetch finalize_tx early & check slot ordering.
    fetched_finalize = _fetch_tx_or_pruned(rpc, rpc_endpoint, finalize_sig, "finalized")
    if not fetched_finalize["ok"]:
        return {k: v for k, v in fetched_finalize.items() if k in ("reason", "hint")}
    if not (verify_slot < fetched_finalize["tx"].slot):
        return {"reason": "tx_order_invalid"}

    submit_state: Dict[str, bool] = {
        "seen_explicit_submit": submit_sig in (None, verify_sig),
        "checked_latest_submit": verify_res["work_submitted_verified_agent"],
        "work_submitted_verified_agent": verify_res["work_submitted_verified_agent"],
    }

    create_verified = False
    create_slot: Optional[int] = None
    resolved_create_sig: Optional[str] = None
    resolved_create_ix_index = -1

    # Support single-tx create+verify edge case if present.
    if _tx_has_create_task_for_account(fetched_verify["tx"], a["program_id"], a["account"]):
        # VOW-PY-2: When create_task for a["account"] is bundled inside verify_tx, any
        # separate submit_tx_signature (!= verify_sig) cannot belong to this lifecycle.
        if submit_sig is not None and submit_sig != verify_sig:
            return {"reason": "tx_order_invalid"}
        if create_sig is not None and create_sig != verify_sig:
            return {"reason": "pda_lifecycle_discontinuous"}
        cr = _validate_create_transaction(a, fetched_verify["tx"], verify_slot, global_state_pda)
        if not cr["ok"]:
            return {"reason": cr["reason"]}
        if not (cr["create_ix_index"] < verify_res["verify_ix_index"]):
            return {"reason": "tx_order_invalid"}
        # Scan between create_ix_index and verify_ix_index for PDA lifecycle breaks,
        # and at/after verify_ix_index for BOTH PDA lifecycle breaks and TaskReopened.
        pre_verify_same_tx_break = _scan_tx_range_for_lifecycle_break(
            fetched_verify["tx"],
            a,
            expected_task_id,
            global_state_pda,
            min_top_level=cr["create_ix_index"],
            max_top_level_exclusive=verify_res["verify_ix_index"],
            skip_top_level_index=cr["create_ix_index"],
            check_task_reopened=False,
        )
        if pre_verify_same_tx_break is not None:
            return {"reason": pre_verify_same_tx_break}
        post_verify_same_tx_break = _scan_tx_range_for_lifecycle_break(
            fetched_verify["tx"],
            a,
            expected_task_id,
            global_state_pda,
            min_top_level=verify_res["verify_ix_index"],
            max_top_level_exclusive=len(fetched_verify["tx"].parsed.instructions),
            skip_top_level_index=verify_res["verify_ix_index"],
            check_task_reopened=True,
        )
        if post_verify_same_tx_break is not None:
            return {"reason": post_verify_same_tx_break}
        create_verified = True
        create_slot = verify_slot
        resolved_create_sig = verify_sig
        resolved_create_ix_index = cr["create_ix_index"]
        checks["create_slot"] = verify_slot
    else:
        # Separate create_tx & verify_tx: verify_tx MUST NOT bundle any PDA lifecycle-breaking
        # instruction before verify_ix_index, nor any lifecycle-breaking OR TaskReopened after it.
        pre_verify_break = _scan_tx_range_for_lifecycle_break(
            fetched_verify["tx"],
            a,
            expected_task_id,
            global_state_pda,
            min_top_level=0,
            max_top_level_exclusive=verify_res["verify_ix_index"],
            check_task_reopened=False,
        )
        if pre_verify_break is not None:
            return {"reason": pre_verify_break}
        post_verify_break = _scan_tx_range_for_lifecycle_break(
            fetched_verify["tx"],
            a,
            expected_task_id,
            global_state_pda,
            min_top_level=verify_res["verify_ix_index"],
            max_top_level_exclusive=len(fetched_verify["tx"].parsed.instructions),
            skip_top_level_index=verify_res["verify_ix_index"],
            check_task_reopened=True,
        )
        if post_verify_break is not None:
            return {"reason": post_verify_break}

    if submit_sig == verify_sig and not verify_res["work_submitted_verified_agent"]:
        return {"reason": "instruction_not_found"}
    if submit_sig is not None and submit_sig != verify_sig and verify_res["work_submitted_verified_agent"]:
        # verify_tx itself bundled a newer submit_work before verify_ix_index, so any separate
        # explicit submit_tx_signature is stale / from an earlier epoch (VOW-PY-1).
        return {"reason": "pda_lifecycle_discontinuous"}

    # 2. Anchor a["platform"] & a["content_hash"] via create_tx (TaskCreated) and bind
    #    a["agent"] & a["content_id_hash"] strictly to the latest post-TaskReopened
    #    submit_work* (top-level OR CPI, VOW-PY-1 & VOW-PY-3).
    explicit_submit_tx: Optional[_NormalizedSolanaTx] = None
    explicit_submit_ix_index = -1
    if submit_sig is not None and submit_sig != verify_sig:
        fetched_submit = _fetch_tx_or_pruned(rpc, rpc_endpoint, submit_sig, "finalized")
        if not fetched_submit["ok"]:
            return {k: v for k, v in fetched_submit.items() if k in ("reason", "hint")}
        sub_res = _validate_submit_transaction(
            a, fetched_submit["tx"], None, verify_slot, global_state_pda
        )
        if not sub_res["ok"]:
            return {"reason": sub_res["reason"]}
        explicit_submit_tx = fetched_submit["tx"]
        explicit_submit_ix_index = sub_res["submit_ix_index"]

    if not create_verified:
        if create_sig is not None:
            fetched_create = _fetch_tx_or_pruned(rpc, rpc_endpoint, create_sig, "finalized")
            if not fetched_create["ok"]:
                return {k: v for k, v in fetched_create.items() if k in ("reason", "hint")}
            cr = _validate_create_transaction(a, fetched_create["tx"], verify_slot, global_state_pda)
            if not cr["ok"]:
                return {"reason": cr["reason"]}
            create_tx_break = _scan_tx_range_for_lifecycle_break(
                fetched_create["tx"],
                a,
                expected_task_id,
                global_state_pda,
                min_top_level=cr["create_ix_index"],
                max_top_level_exclusive=len(fetched_create["tx"].parsed.instructions),
                skip_top_level_index=cr["create_ix_index"],
                check_task_reopened=False,
            )
            if create_tx_break is not None:
                return {"reason": create_tx_break}
            create_slot = fetched_create["tx"].slot
            resolved_create_sig = create_sig
            resolved_create_ix_index = cr["create_ix_index"]
            checks["create_slot"] = create_slot
            if explicit_submit_tx is not None and explicit_submit_tx.slot < create_slot:
                return {"reason": "tx_order_invalid"}

            # Walk (create_tx, verify_tx) backwards: check PDA lifecycle breaks AND bind the
            # unique latest post-TaskReopened submit_work (top-level or CPI).
            def _on_pre_tx(sig: str, mid_tx: _NormalizedSolanaTx) -> Dict[str, Any]:
                brk = _check_program_tx_for_lifecycle_break(
                    mid_tx,
                    a,
                    expected_task_id,
                    global_state_pda,
                    ignore_create_task=False,
                    check_task_reopened=False,
                )
                if brk is not None:
                    return {"action": "fail", "reason": brk}
                sub_dec = _handle_pre_verify_submit_or_reopen(
                    sig,
                    mid_tx,
                    a,
                    expected_task_id,
                    global_state_pda,
                    create_slot,
                    verify_slot,
                    submit_sig,
                    submit_state,
                )
                if not sub_dec["ok"]:
                    return {"action": "fail", "reason": sub_dec["reason"]}
                return {"action": "continue"}

            pre_walk = _walk_paginated_program_history(
                rpc,
                rpc_endpoint,
                a,
                verify_sig,
                create_sig,
                _on_pre_tx,
                max_continuity_pages=max_continuity_pages,
            )
            if not pre_walk["ok"]:
                return {k: v for k, v in pre_walk.items() if k in ("reason", "hint")}

            # Check post-create instructions in create_tx for bundled submit_work / TaskReopened.
            create_sub_dec = _handle_pre_verify_submit_or_reopen(
                create_sig,
                fetched_create["tx"],
                a,
                expected_task_id,
                global_state_pda,
                create_slot,
                verify_slot,
                submit_sig,
                submit_state,
                min_top_level=cr["create_ix_index"] + 1,
            )
            if not create_sub_dec["ok"]:
                return {"reason": create_sub_dec["reason"]}

            if explicit_submit_tx is not None and not submit_state["seen_explicit_submit"]:
                return {"reason": "pda_lifecycle_discontinuous"}
            create_verified = True
        else:
            def _on_discover_tx(sig: str, mid_tx: _NormalizedSolanaTx) -> Dict[str, Any]:
                nonlocal create_slot, create_verified, resolved_create_sig, resolved_create_ix_index
                if _tx_has_create_task_for_account(mid_tx, a["program_id"], a["account"]):
                    cr = _validate_create_transaction(a, mid_tx, verify_slot, global_state_pda)
                    if not cr["ok"]:
                        return {"action": "fail", "reason": cr["reason"]}
                    create_tx_break = _scan_tx_range_for_lifecycle_break(
                        mid_tx,
                        a,
                        expected_task_id,
                        global_state_pda,
                        min_top_level=cr["create_ix_index"],
                        max_top_level_exclusive=len(mid_tx.parsed.instructions),
                        skip_top_level_index=cr["create_ix_index"],
                        check_task_reopened=False,
                    )
                    if create_tx_break is not None:
                        return {"action": "fail", "reason": create_tx_break}
                    create_sub_dec = _handle_pre_verify_submit_or_reopen(
                        sig,
                        mid_tx,
                        a,
                        expected_task_id,
                        global_state_pda,
                        mid_tx.slot,
                        verify_slot,
                        submit_sig,
                        submit_state,
                        min_top_level=cr["create_ix_index"] + 1,
                    )
                    if not create_sub_dec["ok"]:
                        return {"action": "fail", "reason": create_sub_dec["reason"]}
                    create_slot = mid_tx.slot
                    resolved_create_sig = sig
                    resolved_create_ix_index = cr["create_ix_index"]
                    checks["create_slot"] = create_slot
                    create_verified = True
                    return {"action": "stop"}

                brk = _check_program_tx_for_lifecycle_break(
                    mid_tx,
                    a,
                    expected_task_id,
                    global_state_pda,
                    ignore_create_task=False,
                    check_task_reopened=False,
                )
                if brk is not None:
                    return {"action": "fail", "reason": brk}

                sub_dec = _handle_pre_verify_submit_or_reopen(
                    sig,
                    mid_tx,
                    a,
                    expected_task_id,
                    global_state_pda,
                    None,
                    verify_slot,
                    submit_sig,
                    submit_state,
                )
                if not sub_dec["ok"]:
                    return {"action": "fail", "reason": sub_dec["reason"]}
                return {"action": "continue"}

            disc_walk = _walk_paginated_program_history(
                rpc,
                rpc_endpoint,
                a,
                verify_sig,
                None,
                _on_discover_tx,
                max_continuity_pages=max_continuity_pages,
            )
            if not disc_walk["ok"]:
                return {k: v for k, v in disc_walk.items() if k in ("reason", "hint")}
            if not create_verified or create_slot is None:
                return {"reason": "instruction_not_found"}
            if explicit_submit_tx is not None:
                if explicit_submit_tx.slot < create_slot:
                    return {"reason": "tx_order_invalid"}
                if not submit_state["seen_explicit_submit"]:
                    return {"reason": "pda_lifecycle_discontinuous"}

    # Unconditional explicit_submit_tx ordering + continuous (create_tx, verify_tx) membership guard (VOW-PY-2).
    if explicit_submit_tx is not None:
        if create_slot is None or explicit_submit_tx.slot < create_slot:
            return {"reason": "tx_order_invalid"}
        if not submit_state["seen_explicit_submit"]:
            return {"reason": "pda_lifecycle_discontinuous"}
        if submit_sig == resolved_create_sig:
            if not (resolved_create_ix_index < explicit_submit_ix_index):
                return {"reason": "tx_order_invalid"}
        else:
            submit_tx_break = _scan_tx_range_for_lifecycle_break(
                explicit_submit_tx,
                a,
                expected_task_id,
                global_state_pda,
                check_task_reopened=False,
            )
            if submit_tx_break is not None:
                return {"reason": submit_tx_break}

    # 3. Validate finalize_tx and scan instructions/CPIs before finalize_ix_index.
    fin_res = _validate_finalize_transaction(
        a,
        fetched_finalize["tx"],
        verify_slot,
        verify_res["task_verified"],
        submit_state["work_submitted_verified_agent"],
        global_state_pda,
    )
    if not fin_res["ok"]:
        return {"reason": fin_res["reason"]}
    finalize_tx_break = _scan_tx_range_for_lifecycle_break(
        fetched_finalize["tx"],
        a,
        expected_task_id,
        global_state_pda,
        min_top_level=0,
        max_top_level_exclusive=fin_res["finalize_ix_index"] + 1,
        skip_top_level_index=fin_res["finalize_ix_index"],
        check_task_reopened=True,
    )
    if finalize_tx_break is not None:
        return {"reason": finalize_tx_break}
    checks["finalize_slot"] = fetched_finalize["tx"].slot

    # 4. Paginated, program_id- & write-lock-filtered continuity check in (verify_tx, finalize_tx).
    def _on_post_tx(_sig: str, mid_tx: _NormalizedSolanaTx) -> Dict[str, Any]:
        brk = _check_program_tx_for_lifecycle_break(
            mid_tx,
            a,
            expected_task_id,
            global_state_pda,
            ignore_create_task=False,
            check_task_reopened=True,
        )
        if brk is not None:
            return {"action": "fail", "reason": brk}
        return {"action": "continue"}

    post_walk = _walk_paginated_program_history(
        rpc,
        rpc_endpoint,
        a,
        finalize_sig,
        verify_sig,
        _on_post_tx,
        max_continuity_pages=max_continuity_pages,
    )
    if not post_walk["ok"]:
        return {k: v for k, v in post_walk.items() if k in ("reason", "hint")}

    checks["continuity_verified"] = True
    return None


def _failure(
    attestation: Any,
    checked_at: str,
    rpc_endpoint: str,
    reason: str,
    *,
    mode: Optional[str] = None,
    hint: Optional[str] = None,
) -> Verdict:
    out: Verdict = {
        "valid": False,
        "attestation": attestation,
        "checked_at": checked_at,
        "rpc_endpoint": rpc_endpoint,
        "failure_reason": reason,
    }
    if mode is not None:
        out["mode"] = mode
    if hint is not None:
        out["hint"] = hint
    return out


def _now_rfc3339() -> str:
    return datetime.now(tz=timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
