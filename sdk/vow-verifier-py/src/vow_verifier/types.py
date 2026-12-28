"""VOW v1 & v2 wire format and verifier types. Mirrors ``sdk/client/src/vow/types.ts``."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Callable, Dict, Literal, Optional, Sequence, TypedDict, Union


class VowV1Attestation(TypedDict, total=False):
    """v1 wire format. Mirrors ``docs/specs/vow-v1.md`` §3."""

    version: Literal["vow/v1"]
    network: Literal["mainnet", "devnet"]
    program_id: str
    account: str
    account_kind: str
    task_id: str
    client: str
    agent: str
    state: str
    platform: int
    composite_score: str
    score_max: str
    verified_at: str
    verification_hash: str
    content_hash: str
    content_id_hash: str
    oracle_feed: Optional[str]
    verifier_instructions: str
    extensions: Dict[str, Any]


# Deprecated alias kept for backward compatibility.
AasV1Attestation = VowV1Attestation

VowV2SettlementState = Literal["verified", "finalized", "resolved_agent_won"]
VowVerificationMode = Literal["live_pda", "tx_finalized"]


class VowV2LiveSettlement(TypedDict, total=False):
    """Settlement proof anchor for Tier-1 live-PDA (``state == "verified"``) attestations."""

    state: Literal["verified"]
    verify_tx_signature: Optional[str]
    finalize_tx_signature: None
    create_tx_signature: Optional[str]
    submit_tx_signature: Optional[str]
    payment_amount: Optional[str]
    fee_amount: Optional[str]
    finalized_at: None


class VowV2FinalizedSettlement(TypedDict, total=False):
    """Settlement proof anchor for Tier-2 finalized attestations."""

    state: Literal["finalized", "resolved_agent_won"]
    verify_tx_signature: str
    finalize_tx_signature: str
    create_tx_signature: Optional[str]
    submit_tx_signature: Optional[str]
    payment_amount: Optional[str]
    fee_amount: Optional[str]
    finalized_at: Optional[str]


VowV2Settlement = Union[VowV2LiveSettlement, VowV2FinalizedSettlement]


class VowV2Attestation(TypedDict, total=False):
    """VOW v2 Hybrid Two-Tier wire format (``docs/specs/vow-v2.md`` §2)."""

    version: Literal["vow/v2"]
    chain: str
    network: Literal["mainnet", "devnet"]
    program_id: str
    account: str
    account_kind: str
    task_id: str
    client: str
    agent: str
    state: VowV2SettlementState
    platform: int
    verification_kind: Literal[0, 1]
    policy_id: Optional[str]
    statement_commitment: Optional[str]
    artifact_hash: Optional[str]
    composite_score: str
    score_max: str
    verified_at: str
    verification_hash: str
    content_hash: Optional[str]
    content_id_hash: Optional[str]
    oracle_feed: Optional[str]
    attester: Optional[str]
    settlement: VowV2Settlement
    verifier_instructions: str
    extensions: Dict[str, Any]


VowAttestation = Union[VowV1Attestation, VowV2Attestation]


@dataclass(frozen=True)
class DecodedAccount:
    """Subset of the on-chain account body the verifier needs to compare."""

    task_id: int
    client: str
    agent: str
    state: int
    composite_score: int
    verified_at: int
    verification_hash: str
    content_hash: str
    content_id_hash: str
    platform: Optional[int] = None
    payment_amount: Optional[int] = None
    fee_amount: Optional[int] = None
    verification_kind: Optional[int] = None
    oracle_feed: Optional[str] = None


AccountDecoder = Callable[[bytes, str], DecodedAccount]
StateResolver = Callable[[int, str], Optional[str]]
ValidStates = Callable[[str], Sequence[str]]


@dataclass(frozen=True)
class ProtocolHandler:
    decode: AccountDecoder
    resolve_state: StateResolver
    valid_states: ValidStates
    program_id: Optional[str] = None
    score_max: Optional[int] = 1_000_000


Verdict = Dict[str, Any]
