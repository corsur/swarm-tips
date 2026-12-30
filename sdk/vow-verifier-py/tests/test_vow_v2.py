"""Cross-language golden parity & full VOW v2 Hybrid Two-Tier verifier tests.

Mirrors ``sdk/client/src/vow/verify.test.ts`` and verifies byte-for-byte parity
with Rust ``crates/chain-core/src/verify_schema.rs`` golden vectors in
``tests/fixtures/verify-vectors.json``, plus full coverage of P1-02 & P2-04 fixes.
"""

from __future__ import annotations

import base64
import hashlib
import json
import struct
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

import base58
import pytest

from vow_verifier import (
    ATTEST_MAGIC,
    EXTENSION_REGISTRY_PROGRAM_ID,
    SHILLBOT_EVENT_DISCRIMINATORS,
    SHILLBOT_INSTRUCTION_DISCRIMINATORS,
    SHILLBOT_PROGRAM_ID,
    SHILLBOT_PROTOCOL,
    SOLANA_CAIP2_BY_NETWORK,
    TaskReopenedEvent,
    anchor_discriminator,
    anchor_instruction_discriminator,
    check_schema,
    check_schema_v2,
    compute_attestation_cert_digest,
    decode_task_reopened_event,
    decode_wire_solana_transaction,
    derive_extension_pda,
    derive_shillbot_global_state_pda,
    derive_shillbot_task_pda,
    encode_attestation_cert,
    keccak256,
    parse_program_log_events,
    verify_v2,
    verify_v2_offline,
    verify_vow,
)
from vow_verifier.events import SOLANA_PRECOMPILE_PROGRAM_IDS

LEAN_POLICY_V1_ID = "d52a2aa68bdbc5f34d3acb0bc4dcdfd4936ea8ab930e6d0cd37174df19db1eab"
LEAN_POLICY_V8_ID = "8758cb2d03124b3254c52fe8c1bcb9e87c321d175d86c99653853ad2e83ee32c"
MAINNET_GENESIS = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"
MEMO_PROGRAM_ID = "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr"


def _make_pubkey(seed: int) -> str:
    b = bytearray(32)
    b[0] = seed & 0xFF
    b[31] = (seed ^ 0xA5) & 0xFF
    return base58.b58encode(bytes(b)).decode("ascii")


def _make_sig(seed: int) -> str:
    b = bytearray(64)
    b[0] = seed & 0xFF
    b[63] = (seed ^ 0x5A) & 0xFF
    return base58.b58encode(bytes(b)).decode("ascii")


V2_CLIENT = _make_pubkey(0x21)
V2_AGENT = _make_pubkey(0x22)
V2_PAYOUT_TO = _make_pubkey(0x23)
V2_ATTESTER = _make_pubkey(0x24)
V2_TREASURY = _make_pubkey(0x25)
V2_CHALLENGER = _make_pubkey(0x26)
V2_CHALLENGE_PDA = _make_pubkey(0x27)
V2_AUTHORITY = _make_pubkey(0x28)
V2_CLIENT_STATE_PDA = _make_pubkey(0x29)
V2_AGENT_STATE_PDA = _make_pubkey(0x2A)
V2_RECENT_BLOCKHASH = _make_pubkey(0x11)
V2_TASK_ID = 42
V2_TASK_PDA = derive_shillbot_task_pda(V2_TASK_ID, V2_CLIENT, SHILLBOT_PROGRAM_ID)
V2_GLOBAL_STATE_PDA = derive_shillbot_global_state_pda(SHILLBOT_PROGRAM_ID)
V2_STATEMENT_BYTES = b"theorem demo : True := trivial\n"
V2_ARTIFACT_BYTES = b'{"export":"lean4-ndjson-v8"}\n'
V2_STATEMENT_SHA = hashlib.sha256(V2_STATEMENT_BYTES).hexdigest()
V2_ARTIFACT_SHA = hashlib.sha256(V2_ARTIFACT_BYTES).hexdigest()
V2_CONTENT_ID_SHA = hashlib.sha256(b"gs://shillbot-artifacts/demo-proof.ndjson.zst").hexdigest()
V2_VERIFIED_AT_SECS = 1_765_000_000
V2_VERIFIED_AT_ISO = datetime.fromtimestamp(V2_VERIFIED_AT_SECS, tz=timezone.utc).strftime(
    "%Y-%m-%dT%H:%M:%SZ"
)
V2_FINALIZED_AT_SECS = V2_VERIFIED_AT_SECS + 600
V2_FINALIZED_AT_ISO = datetime.fromtimestamp(V2_FINALIZED_AT_SECS, tz=timezone.utc).strftime(
    "%Y-%m-%dT%H:%M:%SZ"
)
V2_CREATE_SIG = _make_sig(0x30)
V2_SUBMIT_SIG = _make_sig(0x2F)
V2_VERIFY_SIG = _make_sig(0x31)
V2_FINALIZE_SIG = _make_sig(0x32)
V2_INTERVENING_SIG = _make_sig(0x33)

V2_CERT_DIGEST = compute_attestation_cert_digest(
    chain=SOLANA_CAIP2_BY_NETWORK["mainnet"],
    program_id=SHILLBOT_PROGRAM_ID,
    subject_id=V2_TASK_ID,
    verification_kind=1,
    statement_commitment=V2_STATEMENT_SHA,
    policy_id=LEAN_POLICY_V8_ID,
    artifact_hash=V2_ARTIFACT_SHA,
    score=1_000_000,
)


def _shortvec(n: int) -> bytes:
    out = bytearray()
    rem = n
    while True:
        elem = rem & 0x7F
        rem >>= 7
        if rem == 0:
            out.append(elem)
            break
        out.append(elem | 0x80)
    return bytes(out)


def _serialize_wire_tx(
    payer: str,
    instructions: Sequence[Dict[str, Any]],
    version: str = "legacy",
) -> bytes:
    """Minimal Solana legacy/v0 wire tx serializer for golden tests."""
    # Collect account metas in Solana canonical order:
    # 1. writable signers (payer first)
    # 2. readonly signers
    # 3. writable non-signers
    # 4. readonly non-signers
    meta_map: Dict[str, Tuple[bool, bool]] = {payer: (True, True)}
    for ix in instructions:
        for k in ix["keys"]:
            pk = k["pubkey"]
            prev_s, prev_w = meta_map.get(pk, (False, False))
            meta_map[pk] = (prev_s or bool(k["isSigner"]), prev_w or bool(k["isWritable"]))
        prog = ix["programId"]
        if prog not in meta_map:
            meta_map[prog] = (False, False)

    w_signers = [payer] + [k for k, (s, w) in meta_map.items() if k != payer and s and w]
    r_signers = [k for k, (s, w) in meta_map.items() if s and not w]
    w_non = [k for k, (s, w) in meta_map.items() if not s and w]
    r_non = [k for k, (s, w) in meta_map.items() if not s and not w]
    ordered = w_signers + r_signers + w_non + r_non
    idx_map = {pk: i for i, pk in enumerate(ordered)}

    num_req_sig = len(w_signers) + len(r_signers)
    buf = bytearray()
    buf.extend(_shortvec(num_req_sig))
    for i in range(num_req_sig):
        sig = bytearray(64)
        sig[0] = 0xAA + i
        buf.extend(sig)
    if version == "v0":
        buf.append(0x80)
    buf.extend([num_req_sig, len(r_signers), len(r_non)])
    buf.extend(_shortvec(len(ordered)))
    for pk in ordered:
        buf.extend(base58.b58decode(pk))
    buf.extend(base58.b58decode(V2_RECENT_BLOCKHASH))
    buf.extend(_shortvec(len(instructions)))
    for ix in instructions:
        buf.append(idx_map[ix["programId"]])
        buf.extend(_shortvec(len(ix["keys"])))
        for k in ix["keys"]:
            buf.append(idx_map[k["pubkey"]])
        data = ix["data"]
        buf.extend(_shortvec(len(data)))
        buf.extend(data)
    if version == "v0":
        buf.extend(_shortvec(0))  # 0 addressTableLookups
    return bytes(buf)


def _make_wire_tx_response(
    *,
    slot: int,
    block_time: int,
    payer: str,
    instructions: Sequence[Dict[str, Any]],
    log_messages: Sequence[str],
    inner_instructions: Any = None,
    err: Any = None,
    version: str = "legacy",
) -> Dict[str, Any]:
    wire = _serialize_wire_tx(payer, instructions, version=version)
    meta: Dict[str, Any] = {
        "err": err,
        "logMessages": list(log_messages),
        "loadedAddresses": {"writable": [], "readonly": []},
    }
    if inner_instructions is not None:
        meta["innerInstructions"] = inner_instructions
    return {
        "slot": slot,
        "blockTime": block_time,
        "version": 0 if version == "v0" else "legacy",
        "transaction": [base64.b64encode(wire).decode("ascii"), "base64"],
        "meta": meta,
    }


def _prog_frame(prog_id: str, data_logs: Sequence[str]) -> List[str]:
    return [f"Program {prog_id} invoke [1]", *data_logs, f"Program {prog_id} success"]


def _ev_log(raw: bytes) -> str:
    return f"Program data: {base64.b64encode(raw).decode('ascii')}"


def _encode_create_ix(
    *, nonce: int = V2_TASK_ID, content_hash: str = V2_STATEMENT_SHA, platform: int = 10, vk: int = 1
) -> bytes:
    buf = bytearray(95)
    buf[0:8] = SHILLBOT_INSTRUCTION_DISCRIMINATORS["create_task"]
    struct.pack_into("<QQ", buf, 8, nonce, 10_000_000)
    buf[24:56] = bytes.fromhex(content_hash)
    struct.pack_into("<qqq", buf, 56, V2_VERIFIED_AT_SECS + 86_400, 600, 1200)
    buf[80] = platform
    buf[94] = vk
    return bytes(buf)


def _encode_submit_ix(kind: str = "submit_work", content_id: str = "gs://demo") -> bytes:
    body = content_id.encode("utf-8")
    return SHILLBOT_INSTRUCTION_DISCRIMINATORS[kind] + struct.pack("<I", len(body)) + body


def _encode_verify_ix(kind: str, score: int, vhash: str) -> bytes:
    return SHILLBOT_INSTRUCTION_DISCRIMINATORS[kind] + struct.pack("<Q", score) + bytes.fromhex(vhash)


def _encode_task_created_ev(task_id: int, client: str, platform: int) -> str:
    buf = bytearray(81)
    buf[0:8] = SHILLBOT_EVENT_DISCRIMINATORS["TaskCreated"]
    struct.pack_into("<Q", buf, 8, task_id)
    buf[16:48] = base58.b58decode(client)
    struct.pack_into("<Q", buf, 48, 10_000_000)
    struct.pack_into("<q", buf, 56, V2_VERIFIED_AT_SECS + 86_400)
    buf[80] = platform
    return _ev_log(bytes(buf))


def _encode_work_submitted_ev(task_id: int, agent: str, content_id_hash: str) -> str:
    buf = bytearray(80)
    buf[0:8] = SHILLBOT_EVENT_DISCRIMINATORS["WorkSubmitted"]
    struct.pack_into("<Q", buf, 8, task_id)
    buf[16:48] = base58.b58decode(agent)
    buf[48:80] = bytes.fromhex(content_id_hash)
    return _ev_log(bytes(buf))


def _encode_task_verified_ev(task_id: int, score: int, payment: int, fee: int, vhash: str) -> str:
    buf = bytearray(72)
    buf[0:8] = SHILLBOT_EVENT_DISCRIMINATORS["TaskVerified"]
    struct.pack_into("<QQQQ", buf, 8, task_id, score, payment, fee)
    buf[40:72] = bytes.fromhex(vhash)
    return _ev_log(bytes(buf))


def _encode_task_finalized_ev(task_id: int, agent: str, payment: int, fee: int) -> str:
    buf = bytearray(64)
    buf[0:8] = SHILLBOT_EVENT_DISCRIMINATORS["TaskFinalized"]
    struct.pack_into("<Q", buf, 8, task_id)
    buf[16:48] = base58.b58decode(agent)
    struct.pack_into("<QQ", buf, 48, payment, fee)
    return _ev_log(bytes(buf))


def _encode_challenge_resolved_ev(task_id: int, challenger_won: bool, bond_slashed: int) -> str:
    buf = bytearray(25)
    buf[0:8] = SHILLBOT_EVENT_DISCRIMINATORS["ChallengeResolved"]
    struct.pack_into("<Q", buf, 8, task_id)
    buf[16] = 1 if challenger_won else 0
    struct.pack_into("<Q", buf, 17, bond_slashed)
    return _ev_log(bytes(buf))


def _encode_challenge_default_resolved_ev(task_id: int, payment: int, fee: int, bond_ret: int) -> str:
    buf = bytearray(40)
    buf[0:8] = SHILLBOT_EVENT_DISCRIMINATORS["ChallengeDefaultResolved"]
    struct.pack_into("<QQQQ", buf, 8, task_id, payment, fee, bond_ret)
    return _ev_log(bytes(buf))


def _make_create_tx(*, slot: int = 300_000_010, platform: int = 10, vk: int = 1, content_hash: str = V2_STATEMENT_SHA):
    return _make_wire_tx_response(
        slot=slot,
        block_time=V2_VERIFIED_AT_SECS - 300,
        payer=V2_CLIENT,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CLIENT_STATE_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CLIENT, "isSigner": True, "isWritable": True},
                ],
                "data": _encode_create_ix(content_hash=content_hash, platform=platform, vk=vk),
            }
        ],
        log_messages=_prog_frame(
            SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(V2_TASK_ID, V2_CLIENT, platform)]
        ),
    )


def _make_submit_tx(*, slot: int = 300_000_050, agent: str = V2_AGENT, kind: str = "submit_work"):
    if kind == "submit_work_session":
        keys = [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_AGENT_STATE_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": _make_pubkey(0x2B), "isSigner": False, "isWritable": False},
            {"pubkey": V2_ATTESTER, "isSigner": True, "isWritable": False},
        ]
        payer = V2_ATTESTER
    else:
        keys = [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_AGENT_STATE_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": agent, "isSigner": True, "isWritable": False},
        ]
        payer = agent
    return _make_wire_tx_response(
        slot=slot,
        block_time=V2_VERIFIED_AT_SECS - 120,
        payer=payer,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": keys,
                "data": _encode_submit_ix(kind),
            }
        ],
        log_messages=_prog_frame(
            SHILLBOT_PROGRAM_ID, [_encode_work_submitted_ev(V2_TASK_ID, agent, V2_CONTENT_ID_SHA)]
        ),
    )


def _make_verify_tx(
    *,
    slot: int = 300_000_100,
    m2_work_submitted: bool = True,
    kind: str = "verify_task_attested",
    score: int = 1_000_000,
    vhash: str = V2_CERT_DIGEST,
    attester_signer: bool = True,
    version: str = "legacy",
    err: Any = None,
    log_messages: Optional[Sequence[str]] = None,
):
    instructions: List[Dict[str, Any]] = []
    logs: List[str] = []
    if m2_work_submitted:
        instructions.append(
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_AGENT_STATE_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_AGENT, "isSigner": True, "isWritable": False},
                ],
                "data": _encode_submit_ix("submit_work"),
            }
        )
        logs.extend(
            _prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA)],
            )
        )
    instructions.append(
        {
            "programId": SHILLBOT_PROGRAM_ID,
            "keys": [
                {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                {"pubkey": V2_ATTESTER, "isSigner": attester_signer, "isWritable": False},
            ],
            "data": _encode_verify_ix(kind, score, vhash),
        }
    )
    logs.extend(
        _prog_frame(
            SHILLBOT_PROGRAM_ID,
            [_encode_task_verified_ev(V2_TASK_ID, score, 9_500_000, 500_000, vhash)],
        )
    )
    return _make_wire_tx_response(
        slot=slot,
        block_time=V2_VERIFIED_AT_SECS,
        payer=V2_AGENT,
        version=version,
        instructions=instructions,
        log_messages=log_messages if log_messages is not None else logs,
        err=err,
    )


def _make_finalize_tx(*, slot: int = 300_000_250, payout_account: str = V2_PAYOUT_TO, event_agent: str = V2_AGENT):
    return _make_wire_tx_response(
        slot=slot,
        block_time=V2_FINALIZED_AT_SECS,
        payer=V2_AGENT,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": payout_account, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CLIENT, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_TREASURY, "isSigner": False, "isWritable": True},
                ],
                "data": SHILLBOT_INSTRUCTION_DISCRIMINATORS["finalize_task"],
            }
        ],
        log_messages=_prog_frame(
            SHILLBOT_PROGRAM_ID,
            [_encode_task_finalized_ev(V2_TASK_ID, event_agent, 9_500_000, 500_000)],
        ),
    )


def _make_memo_tx(*, slot: int = 300_000_120, text: str = "memo-spam", truncated: bool = False):
    logs = (
        [f"Program {MEMO_PROGRAM_ID} invoke [1]", "Log truncated", f"Program {MEMO_PROGRAM_ID} success"]
        if truncated
        else _prog_frame(MEMO_PROGRAM_ID, [])
    )
    return _make_wire_tx_response(
        slot=slot,
        block_time=V2_VERIFIED_AT_SECS + 30,
        payer=V2_CHALLENGER,
        instructions=[
            {
                "programId": MEMO_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_CHALLENGER, "isSigner": True, "isWritable": True},
                ],
                "data": text.encode("utf-8"),
            }
        ],
        log_messages=logs,
    )


def _make_v2_att(**overrides: Any) -> Dict[str, Any]:
    base: Dict[str, Any] = {
        "version": "vow/v2",
        "chain": SOLANA_CAIP2_BY_NETWORK["mainnet"],
        "network": "mainnet",
        "program_id": SHILLBOT_PROGRAM_ID,
        "account": V2_TASK_PDA,
        "account_kind": "Task",
        "task_id": str(V2_TASK_ID),
        "client": V2_CLIENT,
        "agent": V2_AGENT,
        "state": "finalized",
        "platform": 10,
        "verification_kind": 1,
        "policy_id": LEAN_POLICY_V8_ID,
        "statement_commitment": V2_STATEMENT_SHA,
        "artifact_hash": V2_ARTIFACT_SHA,
        "composite_score": "1000000",
        "score_max": "1000000",
        "verified_at": V2_VERIFIED_AT_ISO,
        "verification_hash": V2_CERT_DIGEST,
        "content_hash": V2_STATEMENT_SHA,
        "content_id_hash": V2_CONTENT_ID_SHA,
        "oracle_feed": None,
        "attester": V2_ATTESTER,
        "settlement": {
            "state": "finalized",
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    }
    base.update(overrides)
    return base


def _build_v2_task_bytes(a: Dict[str, Any]) -> bytes:
    body = bytearray(339)
    struct.pack_into("<Q", body, 0, int(a["task_id"]))
    body[8:40] = base58.b58decode(a["client"])
    body[40:72] = base58.b58decode(a["agent"])
    body[72] = 3  # Verified
    body[73] = a["platform"]
    body[82:114] = bytes.fromhex(a["content_hash"])
    body[114:146] = bytes.fromhex(a["content_id_hash"])
    struct.pack_into("<Q", body, 162, int(a["composite_score"]))
    struct.pack_into("<Q", body, 170, int(a["settlement"].get("payment_amount") or "9500000"))
    struct.pack_into("<Q", body, 178, int(a["settlement"].get("fee_amount") or "500000"))
    struct.pack_into("<q", body, 226, V2_VERIFIED_AT_SECS)
    body[254:286] = bytes.fromhex(a["verification_hash"])
    body[287] = a["verification_kind"]
    body[306] = 254
    return anchor_discriminator("Task") + bytes(body)


def _make_mock_rpc(
    *,
    genesis_hash: str = MAINNET_GENESIS,
    include_genesis: bool = True,
    account_info: Optional[Tuple[str, bytes]] = None,
    txs: Optional[Dict[str, Any]] = None,
    signatures: Optional[List[Dict[str, Any]]] = None,
    pre_verify_signatures: Optional[List[Dict[str, Any]]] = None,
    create_tx: Any = "DEFAULT",
    first_available_block: int = 0,
):
    tx_map = dict(txs or {})
    if create_tx != "OMIT" and V2_CREATE_SIG not in tx_map:
        tx_map[V2_CREATE_SIG] = _make_create_tx() if create_tx == "DEFAULT" else create_tx

    history: List[Dict[str, Any]] = [
        {"signature": V2_FINALIZE_SIG, "slot": 300_000_250, "err": None},
        *(signatures or []),
        {"signature": V2_VERIFY_SIG, "slot": 300_000_100, "err": None},
        *(pre_verify_signatures or []),
        *([] if create_tx == "OMIT" else [{"signature": V2_CREATE_SIG, "slot": 300_000_010, "err": None}]),
    ]

    def fetch(_addr: str) -> Optional[Tuple[str, bytes]]:
        return account_info

    if include_genesis:
        fetch.get_genesis_hash = lambda: genesis_hash  # type: ignore[attr-defined]
    fetch.get_transaction = lambda sig, commitment="finalized": tx_map.get(sig)  # type: ignore[attr-defined]

    def get_sigs(_addr: str, *, before=None, until=None, limit=100, commitment="finalized"):
        start = 0
        if before is not None:
            idx = next((i for i, row in enumerate(history) if row["signature"] == before), -1)
            start = len(history) if idx == -1 else idx + 1
        out = []
        for row in history[start:]:
            if until is not None and row["signature"] == until:
                break
            out.append(row)
            if len(out) >= limit:
                break
        return out

    fetch.get_signatures_for_address = get_sigs  # type: ignore[attr-defined]
    fetch.get_first_available_block = lambda: first_available_block  # type: ignore[attr-defined]
    return fetch


# ---------------------------------------------------------------------------
# 1. Cross-language Rust <-> TS <-> Python Golden Vector Parity
# ---------------------------------------------------------------------------


def test_cross_language_ts_python_pda_derivation_parity():
    client = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY"
    assert derive_shillbot_task_pda(42, client, SHILLBOT_PROGRAM_ID) == "2Z4dqdjmX6LiF5YYuL41LcaFsuPH3r7bGgeJ8FxwHE4J"
    assert derive_shillbot_global_state_pda(SHILLBOT_PROGRAM_ID) == "FV6v93WcTB1G8xS8Z1kATR12oRKyapQ74uuRwmfTqQud"
    assert (
        derive_extension_pda(
            client,
            "B9H6dLnZNrYa6Gkho8TsKo7nRKgpuK7SSYBbHNC4qiY2",
            EXTENSION_REGISTRY_PROGRAM_ID,
        )
        == "4gAYnHAChB6PMroRa6Rv7C2MTkf86R2f6qqe6kbWwvSZ"
    )


def test_keccak256_and_attestation_cert_match_rust_golden_vectors():
    assert keccak256(b"SWARM_ATTEST_V1") == ATTEST_MAGIC

    fixture_path = Path(__file__).resolve().parents[3] / "tests" / "fixtures" / "verify-vectors.json"
    vectors = json.loads(fixture_path.read_text(encoding="utf-8"))["attestations"]

    pass_payload = encode_attestation_cert(
        chain_tag="61" * 32,
        contract="62" * 32,
        subject_id=42,
        verification_kind=1,
        statement_commitment="51" * 32,
        policy_id=LEAN_POLICY_V1_ID,
        artifact_hash="53" * 32,
        score=1_000_000,
    )
    assert len(pass_payload) == 320
    assert "0x" + pass_payload.hex() == vectors["pass"]["payload"]
    assert "0x" + compute_attestation_cert_digest(
        chain_tag="61" * 32,
        contract="62" * 32,
        subject_id=42,
        verification_kind=1,
        statement_commitment="51" * 32,
        policy_id=LEAN_POLICY_V1_ID,
        artifact_hash="53" * 32,
        score=1_000_000,
    ) == vectors["pass"]["digest"]

    assert "0x" + compute_attestation_cert_digest(
        chain_tag="61" * 32,
        contract="62" * 32,
        subject_id=42,
        verification_kind=1,
        statement_commitment="51" * 32,
        policy_id=LEAN_POLICY_V1_ID,
        artifact_hash="53" * 32,
        score=0,
    ) == vectors["fail"]["digest"]

    assert "0x" + compute_attestation_cert_digest(
        chain_tag="61" * 32,
        contract="62" * 32,
        subject_id=42,
        verification_kind=0,
        statement_commitment="a1" * 32,
        policy_id="a2" * 32,
        artifact_hash="a3" * 32,
        score=734_210,
    ) == vectors["oracle"]["digest"]

    # Pinned Rust Solana Mainnet Policy v8 test vector from chain-core::verify_schema
    v8_digest = compute_attestation_cert_digest(
        chain="solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp",
        program_id="2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi",
        subject_id="42",
        verification_kind=1,
        statement_commitment="11" * 32,
        policy_id=LEAN_POLICY_V8_ID,
        artifact_hash="22" * 32,
        score="1000000",
    )
    assert v8_digest == "0081121300c65aad1900b7a73401105da39f6ee92ae9b9cea2c1abebc75275e3"


def test_v0_alt_wire_decoding_and_svm_log_parser():
    # Minimal v0 wire tx with 1 ALT lookup (1 writable, 1 readonly)
    payer_b = base58.b58decode(V2_ATTESTER)
    prog_b = base58.b58decode(SHILLBOT_PROGRAM_ID)
    alt_b = base58.b58decode(_make_pubkey(0x55))
    bh_b = base58.b58decode(V2_RECENT_BLOCKHASH)
    wire = bytes(
        [1]
        + [0xAA] * 64
        + [0x80, 1, 0, 1, 2]
        + list(payer_b)
        + list(prog_b)
        + list(bh_b)
        + [1, 1, 3, 0, 2, 3, 4, 1, 2, 3, 4, 1]
        + list(alt_b)
        + [1, 0, 1, 1]
    )
    parsed = decode_wire_solana_transaction(
        wire,
        loaded_addresses={"writable": [V2_TASK_PDA], "readonly": [V2_GLOBAL_STATE_PDA]},
    )
    assert parsed.version == "v0"
    assert parsed.resolved_account_keys == (V2_ATTESTER, SHILLBOT_PROGRAM_ID, V2_TASK_PDA, V2_GLOBAL_STATE_PDA)
    assert parsed.instructions[0].accounts == (V2_ATTESTER, V2_TASK_PDA, V2_GLOBAL_STATE_PDA)

    with pytest.raises(ValueError, match="Mismatched loadedAddresses"):
        decode_wire_solana_transaction(wire, loaded_addresses={"writable": [], "readonly": []})

    # Log truncated & spoofed program frame
    trunc = parse_program_log_events(
        [f"Program {SHILLBOT_PROGRAM_ID} invoke [1]", "Log truncated", f"Program {SHILLBOT_PROGRAM_ID} success"],
        SHILLBOT_PROGRAM_ID,
    )
    assert not trunc.ok and trunc.reason == "logs_truncated"

    evil = _make_pubkey(0x99)
    spoof = parse_program_log_events(
        [
            f"Program {evil} invoke [1]",
            _encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST),
            f"Program {evil} success",
        ],
        SHILLBOT_PROGRAM_ID,
    )
    assert spoof.ok and len(spoof.events) == 0


def test_disc4_precompile_log_parser_index_alignment():
    """DISC-4: parse_program_log_events aligns top_level_index across precompiles & fails closed."""
    ed25519_pid = "Ed25519SigVerify111111111111111111111111111"
    keccak_pid = "KeccakSecp256k11111111111111111111111111111"
    secp256r1_pid = "Secp256r1SigVerify1111111111111111111111111"
    wrapper_pid = _make_pubkey(0x77)

    assert ed25519_pid in SOLANA_PRECOMPILE_PROGRAM_IDS
    assert keccak_pid in SOLANA_PRECOMPILE_PROGRAM_IDS
    assert secp256r1_pid in SOLANA_PRECOMPILE_PROGRAM_IDS
    assert MEMO_PROGRAM_ID not in SOLANA_PRECOMPILE_PROGRAM_IDS

    ev_a = _encode_task_verified_ev(1, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)
    ev_b = _encode_task_verified_ev(2, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)

    # 1. Unlogged precompiles at start (0), middle (2), and end (4) -> Shillbot events align to 1 and 3.
    aligned = parse_program_log_events(
        [
            f"Program {SHILLBOT_PROGRAM_ID} invoke [1]",
            ev_a,
            f"Program {SHILLBOT_PROGRAM_ID} success",
            f"Program {SHILLBOT_PROGRAM_ID} invoke [1]",
            ev_b,
            f"Program {SHILLBOT_PROGRAM_ID} success",
        ],
        SHILLBOT_PROGRAM_ID,
        [ed25519_pid, SHILLBOT_PROGRAM_ID, keccak_pid, SHILLBOT_PROGRAM_ID, secp256r1_pid],
    )
    assert aligned.ok is True
    assert len(aligned.events) == 2
    assert aligned.events[0].top_level_index == 1 and aligned.events[0].depth == 1
    assert aligned.events[1].top_level_index == 3 and aligned.events[1].depth == 1

    # 2. Precompile-only tx with empty logs [] succeeds; None / empty program list / non-precompile fails closed.
    pre_only = parse_program_log_events([], SHILLBOT_PROGRAM_ID, [ed25519_pid, keccak_pid])
    assert pre_only.ok is True and pre_only.events == ()
    assert parse_program_log_events(None, SHILLBOT_PROGRAM_ID, [ed25519_pid]).reason == "logs_truncated"
    assert parse_program_log_events([], SHILLBOT_PROGRAM_ID, []).reason == "logs_truncated"
    assert (
        parse_program_log_events([], SHILLBOT_PROGRAM_ID, [ed25519_pid, SHILLBOT_PROGRAM_ID]).reason
        == "logs_truncated"
    )

    # 3. Logged precompile consumes cursor cleanly without shifting subsequent top_level_index.
    logged_pre = parse_program_log_events(
        [
            f"Program {ed25519_pid} invoke [1]",
            f"Program {ed25519_pid} success",
            f"Program {SHILLBOT_PROGRAM_ID} invoke [1]",
            ev_a,
            f"Program {SHILLBOT_PROGRAM_ID} success",
        ],
        SHILLBOT_PROGRAM_ID,
        [ed25519_pid, SHILLBOT_PROGRAM_ID],
    )
    assert logged_pre.ok is True
    assert len(logged_pre.events) == 1 and logged_pre.events[0].top_level_index == 1

    # 4. CPI innerInstructions alignment: [Ed25519, Wrapper -> CPI(Shillbot)] -> depth=2, top_level_index=1, cpi_ordinal=0.
    cpi_aligned = parse_program_log_events(
        [
            f"Program {wrapper_pid} invoke [1]",
            f"Program {SHILLBOT_PROGRAM_ID} invoke [2]",
            ev_a,
            f"Program {SHILLBOT_PROGRAM_ID} success",
            f"Program {wrapper_pid} success",
        ],
        SHILLBOT_PROGRAM_ID,
        [ed25519_pid, wrapper_pid],
    )
    assert cpi_aligned.ok is True
    assert len(cpi_aligned.events) == 1
    assert cpi_aligned.events[0].depth == 2
    assert cpi_aligned.events[0].top_level_index == 1
    assert cpi_aligned.events[0].cpi_ordinal == 0

    # 5. Mismatched program ID / missing leading or trailing non-precompile invoke fails closed.
    bad_lead = parse_program_log_events(
        [
            f"Program {SHILLBOT_PROGRAM_ID} invoke [1]",
            ev_a,
            f"Program {SHILLBOT_PROGRAM_ID} success",
        ],
        SHILLBOT_PROGRAM_ID,
        [MEMO_PROGRAM_ID, SHILLBOT_PROGRAM_ID],
    )
    assert bad_lead.ok is False and bad_lead.reason == "malformed_invoke_stack"

    bad_trail = parse_program_log_events(
        [
            f"Program {SHILLBOT_PROGRAM_ID} invoke [1]",
            ev_a,
            f"Program {SHILLBOT_PROGRAM_ID} success",
        ],
        SHILLBOT_PROGRAM_ID,
        [SHILLBOT_PROGRAM_ID, MEMO_PROGRAM_ID],
    )
    assert bad_trail.ok is False and bad_trail.reason == "logs_truncated"

    extra_frame = parse_program_log_events(
        [
            f"Program {SHILLBOT_PROGRAM_ID} invoke [1]",
            f"Program {SHILLBOT_PROGRAM_ID} success",
            f"Program {MEMO_PROGRAM_ID} invoke [1]",
            f"Program {MEMO_PROGRAM_ID} success",
        ],
        SHILLBOT_PROGRAM_ID,
        [SHILLBOT_PROGRAM_ID],
    )
    assert extra_frame.ok is False and extra_frame.reason == "malformed_invoke_stack"


# ---------------------------------------------------------------------------
# 2. Tier 1 (Live PDA) & Tier 2 (Finalized Tx-Anchored) Full Pipeline
# ---------------------------------------------------------------------------


def test_vow_v2_live_pda_and_finalized_m2_bundle():
    # Tier 1: live_pda
    live_att = _make_v2_att(
        state="verified",
        settlement={
            "state": "verified",
            "verify_tx_signature": V2_VERIFY_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
        },
    )
    assert check_schema(live_att) is None
    rpc_live = _make_mock_rpc(
        account_info=(SHILLBOT_PROGRAM_ID, _build_v2_task_bytes(live_att)),
        txs={V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True)},
    )
    v_live = verify_vow(
        live_att,
        SHILLBOT_PROTOCOL,
        rpc_live,
        statement_bytes=V2_STATEMENT_BYTES,
        artifact_bytes=V2_ARTIFACT_BYTES,
    )
    assert v_live["valid"] is True
    assert v_live["mode"] == "live_pda"
    assert v_live["checks"]["cert_digest_verified"] is True
    assert v_live["checks"]["statement_hash_verified"] is True
    assert v_live["checks"]["artifact_hash_verified"] is True

    # Tier 2: finalized M2 single-tx bundle (even when C2 payout_to != agent and PDA is closed)
    fin_att = _make_v2_att()
    rpc_fin = _make_mock_rpc(
        account_info=None,
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True, version="v0"),
            V2_FINALIZE_SIG: _make_finalize_tx(payout_account=V2_PAYOUT_TO, event_agent=V2_AGENT),
        },
    )
    v_fin = verify_vow(
        fin_att,
        SHILLBOT_PROTOCOL,
        rpc_fin,
        statement_bytes=V2_STATEMENT_BYTES,
        artifact_bytes=V2_ARTIFACT_BYTES,
    )
    assert v_fin["valid"] is True
    assert v_fin["mode"] == "tx_finalized"
    assert v_fin["checks"]["continuity_verified"] is True
    assert v_fin["checks"]["create_slot"] == 300_000_010
    assert v_fin["checks"]["verify_slot"] == 300_000_100
    assert v_fin["checks"]["finalize_slot"] == 300_000_250

    # Unconditional get_genesis_hash enforced on v2 too!
    rpc_no_gen = _make_mock_rpc(
        include_genesis=False,
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
    )
    no_gen = verify_v2(fin_att, SHILLBOT_PROTOCOL, rpc_no_gen)
    assert no_gen["valid"] is False and no_gen["failure_reason"] == "network_mismatch"


def test_vow_v2_p1_02_platform_content_hash_and_vk0_spoofing():
    legacy_hash = "e" * 64
    # 1. Relabeling OnChainAction (platform=11) as LeanProof (platform=10) fails via create_tx
    rpc_onchain = _make_mock_rpc(
        create_tx=_make_create_tx(platform=11, vk=1),
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
    )
    bad_plat = verify_v2(_make_v2_att(platform=10), SHILLBOT_PROTOCOL, rpc_onchain)
    assert bad_plat["valid"] is False and bad_plat["failure_reason"] == "field_mismatch:platform"

    # 2. Mutating content_hash fails via create_tx
    rpc_good = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_FINALIZE_SIG: _make_finalize_tx(),
        }
    )
    bad_ch = verify_v2(_make_v2_att(content_hash="d" * 64), SHILLBOT_PROTOCOL, rpc_good)
    assert bad_ch["valid"] is False and bad_ch["failure_reason"] == "field_mismatch:content_hash"

    # 3. vk=0 forbids non-null policy_id / statement_commitment / artifact_hash / attester
    vk0_att = _make_v2_att(
        platform=3,
        verification_kind=0,
        policy_id=None,
        statement_commitment=None,
        artifact_hash=None,
        composite_score="850000",
        verification_hash=legacy_hash,
        content_id_hash=None,
        oracle_feed=V2_ATTESTER,
        attester=None,
    )
    assert check_schema_v2(vk0_att) is None
    assert check_schema_v2({**vk0_att, "policy_id": LEAN_POLICY_V8_ID}) == "schema_invalid:policy_id"
    assert check_schema_v2({**vk0_att, "statement_commitment": V2_STATEMENT_SHA}) == "schema_invalid:statement_commitment"
    assert check_schema_v2({**vk0_att, "artifact_hash": V2_ARTIFACT_SHA}) == "schema_invalid:artifact_hash"
    assert check_schema_v2({**vk0_att, "attester": V2_ATTESTER}) == "schema_invalid:attester"

    # 4. vk=1 forbids non-null oracle_feed; vk=0 binds oracle_feed to verify_tx accounts[2]
    assert verify_v2_offline(_make_v2_att(oracle_feed=V2_ATTESTER))["reason"] == "field_mismatch:oracle_feed"
    rpc_vk0 = _make_mock_rpc(
        create_tx=_make_create_tx(platform=3, vk=0),
        txs={
            V2_VERIFY_SIG: _make_verify_tx(
                kind="verify_task", score=850_000, vhash=legacy_hash, m2_work_submitted=False
            ),
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
    )
    assert verify_v2(vk0_att, SHILLBOT_PROTOCOL, rpc_vk0)["valid"] is True
    bad_feed_vk0 = verify_v2(
        {**vk0_att, "oracle_feed": _make_pubkey(0x99)}, SHILLBOT_PROTOCOL, rpc_vk0
    )
    assert bad_feed_vk0["valid"] is False and bad_feed_vk0["failure_reason"] == "field_mismatch:oracle_feed"


def test_vow_v2_p1_02_extension_credit_resolved_agent_won():
    rc_tx = _make_wire_tx_response(
        slot=300_000_250,
        block_time=V2_FINALIZED_AT_SECS,
        payer=V2_AUTHORITY,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CHALLENGE_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_AUTHORITY, "isSigner": True, "isWritable": False},
                    {"pubkey": V2_PAYOUT_TO, "isSigner": False, "isWritable": True},  # Advance PDA
                    {"pubkey": V2_CLIENT, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CHALLENGER, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_TREASURY, "isSigner": False, "isWritable": True},
                ],
                "data": SHILLBOT_INSTRUCTION_DISCRIMINATORS["resolve_challenge"] + bytes([0]),
            }
        ],
        log_messages=_prog_frame(
            SHILLBOT_PROGRAM_ID, [_encode_challenge_resolved_ev(V2_TASK_ID, False, 20_000_000)]
        ),
    )

    rpc = _make_mock_rpc(
        txs={
            V2_SUBMIT_SIG: _make_submit_tx(agent=V2_AGENT),
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=False),
            V2_FINALIZE_SIG: rc_tx,
        },
        pre_verify_signatures=[{"signature": V2_SUBMIT_SIG, "slot": 300_000_050, "err": None}],
    )

    real_att = _make_v2_att(
        agent=V2_AGENT,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "submit_tx_signature": V2_SUBMIT_SIG,
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    assert verify_v2(real_att, SHILLBOT_PROTOCOL, rpc)["valid"] is True

    # Spoofed Advance PDA as agent MUST fail!
    spoof_att = _make_v2_att(
        agent=V2_PAYOUT_TO,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    spoof = verify_v2(spoof_att, SHILLBOT_PROTOCOL, rpc)
    assert spoof["valid"] is False and spoof["failure_reason"] == "field_mismatch:agent"


def test_vow_v2_p1_02_survives_25_memo_txs_and_catches_hidden_splice_and_pruned_rpc():
    att = _make_v2_att()
    memo_txs: Dict[str, Any] = {}
    memo_sigs: List[Dict[str, Any]] = []
    for i in range(25):
        raw = bytearray(64)
        raw[0] = 0x60
        raw[1] = i
        sig = base58.b58encode(bytes(raw)).decode("ascii")
        memo_sigs.append({"signature": sig, "slot": 300_000_200 - i, "err": None})
        memo_txs[sig] = _make_memo_tx(slot=300_000_200 - i, text=f"spam-{i}", truncated=(i == 5))

    rpc_25 = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_FINALIZE_SIG: _make_finalize_tx(),
            **memo_txs,
        },
        signatures=memo_sigs,
    )
    assert verify_v2(att, SHILLBOT_PROTOCOL, rpc_25)["valid"] is True

    # Real create_task splice behind 25 memos MUST still fail!
    splice_sig = _make_sig(0x77)
    rpc_splice = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_FINALIZE_SIG: _make_finalize_tx(),
            **memo_txs,
            splice_sig: _make_create_tx(slot=300_000_110),
        },
        signatures=[*memo_sigs, {"signature": splice_sig, "slot": 300_000_110, "err": None}],
    )
    sp = verify_v2(att, SHILLBOT_PROTOCOL, rpc_splice)
    assert sp["valid"] is False and sp["failure_reason"] == "pda_lifecycle_discontinuous"

    # Pruned RPC vs Archival missing tx
    rpc_pruned = _make_mock_rpc(txs={V2_VERIFY_SIG: None}, first_available_block=310_000_000)
    pr = verify_v2(att, SHILLBOT_PROTOCOL, rpc_pruned)
    assert pr["valid"] is False and pr["failure_reason"] == "rpc_history_pruned"
    assert "SOLANA_RPC_URL" in pr["hint"]

    rpc_missing = _make_mock_rpc(txs={V2_VERIFY_SIG: None}, first_available_block=0)
    ms = verify_v2(att, SHILLBOT_PROTOCOL, rpc_missing)
    assert ms["valid"] is False and ms["failure_reason"] == "tx_not_found"


def test_vow_v2_cli_verifies_finalized_receipt_with_statement_and_artifact(
    monkeypatch, tmp_path, capsys
):
    from vow_verifier import cli as cli_mod

    att = _make_v2_att()
    att_file = tmp_path / "v2.json"
    att_file.write_text(json.dumps(att), encoding="utf-8")
    stmt_file = tmp_path / "Statement.lean"
    stmt_file.write_bytes(V2_STATEMENT_BYTES)
    art_file = tmp_path / "proof.ndjson.zst"
    art_file.write_bytes(V2_ARTIFACT_BYTES)

    tx_map = {
        V2_CREATE_SIG: _make_create_tx(),
        V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
        V2_FINALIZE_SIG: _make_finalize_tx(),
    }
    history = [
        {"signature": V2_FINALIZE_SIG, "slot": 300_000_250, "err": None},
        {"signature": V2_VERIFY_SIG, "slot": 300_000_100, "err": None},
        {"signature": V2_CREATE_SIG, "slot": 300_000_010, "err": None},
    ]

    class _Resp:
        def __init__(self, payload: Dict[str, Any]):
            self.status = 200
            self.headers: Dict[str, str] = {}
            self._data = json.dumps(payload).encode("utf-8")
            self._pos = 0

        def read(self, n: int = -1) -> bytes:
            if n < 0:
                chunk = self._data[self._pos :]
                self._pos = len(self._data)
                return chunk
            chunk = self._data[self._pos : self._pos + n]
            self._pos += len(chunk)
            return chunk

        def close(self):
            return None

    def fake_open(req, timeout=None):
        body = json.loads(req.data.decode("utf-8"))
        method = body["method"]
        if method == "getGenesisHash":
            return _Resp({"jsonrpc": "2.0", "id": 1, "result": MAINNET_GENESIS})
        if method == "getTransaction":
            sig = body["params"][0]
            return _Resp({"jsonrpc": "2.0", "id": 1, "result": tx_map.get(sig)})
        if method == "getSignaturesForAddress":
            opts = body["params"][1]
            before = opts.get("before")
            until = opts.get("until")
            limit = opts.get("limit", 100)
            start = 0
            if before:
                idx = next((i for i, r in enumerate(history) if r["signature"] == before), -1)
                start = len(history) if idx == -1 else idx + 1
            out = []
            for row in history[start:]:
                if until and row["signature"] == until:
                    break
                out.append(row)
                if len(out) >= limit:
                    break
            return _Resp({"jsonrpc": "2.0", "id": 1, "result": out})
        if method == "getFirstAvailableBlock":
            return _Resp({"jsonrpc": "2.0", "id": 1, "result": 0})
        raise AssertionError(f"Unexpected RPC method: {method}")

    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", fake_open)
    monkeypatch.setattr(
        "sys.argv",
        [
            "vow-verify",
            str(att_file),
            "--rpc",
            "http://rpc.test",
            "--statement",
            str(stmt_file),
            "--artifact",
            str(art_file),
        ],
    )
    assert cli_mod.main() == 0
    verdict = json.loads(capsys.readouterr().out)
    assert verdict["valid"] is True
    assert verdict["mode"] == "tx_finalized"
    assert verdict["checks"]["cert_digest_verified"] is True
    assert verdict["checks"]["statement_hash_verified"] is True
    assert verdict["checks"]["artifact_hash_verified"] is True
    assert verdict["checks"]["continuity_verified"] is True


# ---------------------------------------------------------------------------
# 3. Security Disclosure e59af038 Regression Tests (1:1 TS <-> Python Parity)
# ---------------------------------------------------------------------------


def _encode_task_expired_ev(task_id: int) -> str:
    buf = bytearray(18)
    buf[0:8] = SHILLBOT_EVENT_DISCRIMINATORS["TaskExpired"]
    struct.pack_into("<Q", buf, 8, task_id)
    buf[16] = 3
    buf[17] = 10
    return _ev_log(bytes(buf))


def _encode_emergency_return_ev(task_ids: Sequence[int]) -> str:
    buf = bytearray(12 + len(task_ids) * 8)
    buf[0:8] = SHILLBOT_EVENT_DISCRIMINATORS["EmergencyReturn"]
    struct.pack_into("<I", buf, 8, len(task_ids))
    for i, tid in enumerate(task_ids):
        struct.pack_into("<Q", buf, 12 + i * 8, tid)
    return _ev_log(bytes(buf))


def _make_cpi_tx(
    *,
    slot: int,
    payer: str,
    wrapper_prog: str,
    outer_keys: List[Dict[str, Any]],
    inner_prog: str,
    inner_account_pubkeys: Sequence[str],
    inner_data: bytes,
    inner_logs: Sequence[str],
    include_inner_instructions: bool,
) -> Dict[str, Any]:
    keys = list(outer_keys)
    if not any(k["pubkey"] == inner_prog for k in keys):
        keys.append({"pubkey": inner_prog, "isSigner": False, "isWritable": False})
    wire = _serialize_wire_tx(
        payer,
        [{"programId": wrapper_prog, "keys": keys, "data": b"\xde\xad"}],
        version="legacy",
    )
    parsed = decode_wire_solana_transaction(wire)
    key_index = {pk: i for i, pk in enumerate(parsed.resolved_account_keys)}
    meta: Dict[str, Any] = {
        "err": None,
        "logMessages": [
            f"Program {wrapper_prog} invoke [1]",
            f"Program {inner_prog} invoke [2]",
            *inner_logs,
            f"Program {inner_prog} success",
            f"Program {wrapper_prog} success",
        ],
        "loadedAddresses": {"writable": [], "readonly": []},
    }
    if include_inner_instructions:
        meta["innerInstructions"] = [
            {
                "index": 0,
                "instructions": [
                    {
                        "programIdIndex": key_index[inner_prog],
                        "accounts": [key_index[pk] for pk in inner_account_pubkeys],
                        "data": base58.b58encode(inner_data).decode("ascii"),
                        "stackHeight": 2,
                    }
                ],
            }
        ]
    return {
        "slot": slot,
        "blockTime": V2_VERIFIED_AT_SECS + 60,
        "version": "legacy",
        "transaction": [base64.b64encode(wire).decode("ascii"), "base64"],
        "meta": meta,
    }


def test_e59af038_attack_1a_remaining_accounts_dos_top_level_and_cpi():
    eve_client = _make_pubkey(0x71)
    eve_agent = _make_pubkey(0x72)
    eve_client_state = _make_pubkey(0x73)
    eve_wrapper = _make_pubkey(0x75)
    eve_pda_same_id = derive_shillbot_task_pda(V2_TASK_ID, eve_client, SHILLBOT_PROGRAM_ID)
    eve_pda_other_id = derive_shillbot_task_pda(999_999, eve_client, SHILLBOT_PROGRAM_ID)

    poison_create_other = _make_wire_tx_response(
        slot=300_000_150,
        block_time=V2_VERIFIED_AT_SECS + 60,
        payer=eve_client,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": eve_pda_other_id, "isSigner": False, "isWritable": True},
                    {"pubkey": eve_client_state, "isSigner": False, "isWritable": True},
                    {"pubkey": eve_client, "isSigner": True, "isWritable": True},
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": False},
                ],
                "data": _encode_create_ix(nonce=999_999),
            }
        ],
        log_messages=_prog_frame(
            SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(999_999, eve_client, 10)]
        ),
        inner_instructions=[],
    )

    poison_create_same_id = _make_wire_tx_response(
        slot=300_000_160,
        block_time=V2_VERIFIED_AT_SECS + 70,
        payer=eve_client,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": eve_pda_same_id, "isSigner": False, "isWritable": True},
                    {"pubkey": eve_client_state, "isSigner": False, "isWritable": True},
                    {"pubkey": eve_client, "isSigner": True, "isWritable": True},
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": False},
                ],
                "data": _encode_create_ix(nonce=V2_TASK_ID),
            }
        ],
        log_messages=_prog_frame(
            SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(V2_TASK_ID, eve_client, 10)]
        ),
        inner_instructions=[],
    )

    poison_cpi_finalize = _make_cpi_tx(
        slot=300_000_170,
        payer=eve_client,
        wrapper_prog=eve_wrapper,
        outer_keys=[
            {"pubkey": eve_pda_same_id, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": eve_agent, "isSigner": False, "isWritable": True},
            {"pubkey": eve_client, "isSigner": True, "isWritable": True},
            {"pubkey": V2_TREASURY, "isSigner": False, "isWritable": True},
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": False},
        ],
        inner_prog=SHILLBOT_PROGRAM_ID,
        inner_account_pubkeys=[
            eve_pda_same_id,
            V2_GLOBAL_STATE_PDA,
            eve_agent,
            eve_client,
            V2_TREASURY,
            V2_TASK_PDA,
        ],
        inner_data=SHILLBOT_INSTRUCTION_DISCRIMINATORS["finalize_task"],
        inner_logs=[_encode_task_finalized_ev(V2_TASK_ID, eve_agent, 9_500_000, 500_000)],
        include_inner_instructions=True,
    )

    sig1, sig2, sig3 = _make_sig(0x39), _make_sig(0x3A), _make_sig(0x3B)
    rpc = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            sig1: poison_create_other,
            sig2: poison_create_same_id,
            sig3: poison_cpi_finalize,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=[
            {"signature": sig3, "slot": 300_000_170, "err": None},
            {"signature": sig2, "slot": 300_000_160, "err": None},
            {"signature": sig1, "slot": 300_000_150, "err": None},
        ],
    )
    assert verify_v2(_make_v2_att(), SHILLBOT_PROTOCOL, rpc)["valid"] is True


def test_e59af038_attack_1b_i_bundled_finalize_and_create_top_level_index():
    eve_client = _make_pubkey(0x71)
    eve_agent = _make_pubkey(0x72)
    eve_client_state = _make_pubkey(0x73)
    eve_pda_same_id = derive_shillbot_task_pda(V2_TASK_ID, eve_client, SHILLBOT_PROGRAM_ID)

    bundled_finalize = _make_wire_tx_response(
        slot=300_000_250,
        block_time=V2_FINALIZED_AT_SECS,
        payer=eve_client,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": eve_pda_same_id, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": eve_agent, "isSigner": False, "isWritable": True},
                    {"pubkey": eve_client, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_TREASURY, "isSigner": False, "isWritable": True},
                ],
                "data": SHILLBOT_INSTRUCTION_DISCRIMINATORS["finalize_task"],
            },
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_PAYOUT_TO, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CLIENT, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_TREASURY, "isSigner": False, "isWritable": True},
                ],
                "data": SHILLBOT_INSTRUCTION_DISCRIMINATORS["finalize_task"],
            },
        ],
        log_messages=[
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_finalized_ev(V2_TASK_ID, eve_agent, 9_500_000, 500_000)],
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_finalized_ev(V2_TASK_ID, V2_AGENT, 9_500_000, 500_000)],
            ),
        ],
    )

    bundled_create = _make_wire_tx_response(
        slot=300_000_010,
        block_time=V2_VERIFIED_AT_SECS - 300,
        payer=eve_client,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": eve_pda_same_id, "isSigner": False, "isWritable": True},
                    {"pubkey": eve_client_state, "isSigner": False, "isWritable": True},
                    {"pubkey": eve_client, "isSigner": True, "isWritable": True},
                ],
                "data": _encode_create_ix(
                    nonce=V2_TASK_ID, content_hash="1" * 64, platform=11, vk=1
                ),
            },
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CLIENT_STATE_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CLIENT, "isSigner": True, "isWritable": True},
                ],
                "data": _encode_create_ix(
                    nonce=V2_TASK_ID, content_hash=V2_STATEMENT_SHA, platform=10, vk=1
                ),
            },
        ],
        log_messages=[
            *_prog_frame(
                SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(V2_TASK_ID, eve_client, 11)]
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(V2_TASK_ID, V2_CLIENT, 10)]
            ),
        ],
    )

    rpc = _make_mock_rpc(
        create_tx=bundled_create,
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_FINALIZE_SIG: bundled_finalize,
        },
    )
    assert verify_v2(_make_v2_att(), SHILLBOT_PROTOCOL, rpc)["valid"] is True

    forged = verify_v2(_make_v2_att(agent=eve_agent), SHILLBOT_PROTOCOL, rpc)
    assert forged["valid"] is False and forged["failure_reason"] == "field_mismatch:agent"


def test_e59af038_attack_1b_ii_bundled_verify_tx_agent_forgery():
    eve_client = _make_pubkey(0x71)
    eve_agent = _make_pubkey(0x72)
    eve_agent_state = _make_pubkey(0x74)
    eve_pda_same_id = derive_shillbot_task_pda(V2_TASK_ID, eve_client, SHILLBOT_PROGRAM_ID)
    eve_content_id_sha = hashlib.sha256(b"gs://shillbot-artifacts/eve-spoof.ndjson.zst").hexdigest()

    bundled_verify = _make_wire_tx_response(
        slot=300_000_100,
        block_time=V2_VERIFIED_AT_SECS,
        payer=V2_ATTESTER,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": eve_pda_same_id, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": eve_agent_state, "isSigner": False, "isWritable": True},
                    {"pubkey": eve_agent, "isSigner": True, "isWritable": False},
                ],
                "data": _encode_submit_ix("submit_work"),
            },
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_ATTESTER, "isSigner": True, "isWritable": False},
                ],
                "data": _encode_verify_ix("verify_task_attested", 1_000_000, V2_CERT_DIGEST),
            },
        ],
        log_messages=[
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_work_submitted_ev(V2_TASK_ID, eve_agent, eve_content_id_sha)],
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)],
            ),
        ],
    )

    resolve_tx = _make_wire_tx_response(
        slot=300_000_250,
        block_time=V2_FINALIZED_AT_SECS,
        payer=V2_AUTHORITY,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CHALLENGE_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_AUTHORITY, "isSigner": True, "isWritable": False},
                    {"pubkey": V2_PAYOUT_TO, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CLIENT, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CHALLENGER, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_TREASURY, "isSigner": False, "isWritable": True},
                ],
                "data": SHILLBOT_INSTRUCTION_DISCRIMINATORS["resolve_challenge"] + bytes([0]),
            }
        ],
        log_messages=_prog_frame(
            SHILLBOT_PROGRAM_ID, [_encode_challenge_resolved_ev(V2_TASK_ID, False, 0)]
        ),
    )

    rpc = _make_mock_rpc(
        txs={
            V2_SUBMIT_SIG: _make_submit_tx(agent=V2_AGENT),
            V2_VERIFY_SIG: bundled_verify,
            V2_FINALIZE_SIG: resolve_tx,
        },
        pre_verify_signatures=[{"signature": V2_SUBMIT_SIG, "slot": 300_000_050, "err": None}],
    )

    forged_att = _make_v2_att(
        agent=eve_agent,
        content_id_hash=eve_content_id_sha,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    forged = verify_v2(forged_att, SHILLBOT_PROTOCOL, rpc)
    assert forged["valid"] is False and forged["failure_reason"] == "field_mismatch:agent"

    honest_att = _make_v2_att(
        agent=V2_AGENT,
        content_id_hash=V2_CONTENT_ID_SHA,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    assert verify_v2(honest_att, SHILLBOT_PROTOCOL, rpc)["valid"] is True

    # Valid bundled submit_work_session (5 accounts, signer at slot 4) + verify_task_attested for VICTIM_PDA passes fast-path!
    bundled_session_verify = _make_wire_tx_response(
        slot=300_000_100,
        block_time=V2_VERIFIED_AT_SECS,
        payer=V2_ATTESTER,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_AGENT_STATE_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": _make_pubkey(0x2B), "isSigner": False, "isWritable": False},
                    {"pubkey": V2_ATTESTER, "isSigner": True, "isWritable": False},
                ],
                "data": _encode_submit_ix("submit_work_session"),
            },
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_ATTESTER, "isSigner": True, "isWritable": False},
                ],
                "data": _encode_verify_ix("verify_task_attested", 1_000_000, V2_CERT_DIGEST),
            },
        ],
        log_messages=[
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA)],
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)],
            ),
        ],
    )
    rpc_session_fast_path = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: bundled_session_verify,
            V2_FINALIZE_SIG: resolve_tx,
        },
        pre_verify_signatures=[],
    )
    assert verify_v2(honest_att, SHILLBOT_PROTOCOL, rpc_session_fast_path)["valid"] is True


def test_e59af038_positive_controls_cpi_and_emergency_return_and_legacy_missing_inner():
    eve_client = _make_pubkey(0x71)
    eve_wrapper = _make_pubkey(0x75)
    multisig_pda = _make_pubkey(0x76)
    eve_pda_same_id = derive_shillbot_task_pda(V2_TASK_ID, eve_client, SHILLBOT_PROGRAM_ID)
    att = _make_v2_att()

    # 1. Genuine top-level expire_task(VICTIM_PDA)
    expire_tx = _make_wire_tx_response(
        slot=300_000_180,
        block_time=V2_VERIFIED_AT_SECS + 100,
        payer=V2_CLIENT,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_CLIENT, "isSigner": False, "isWritable": True},
                ],
                "data": SHILLBOT_INSTRUCTION_DISCRIMINATORS["expire_task"],
            }
        ],
        log_messages=_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_expired_ev(V2_TASK_ID)]),
        inner_instructions=[],
    )
    rpc_expire = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_INTERVENING_SIG: expire_tx,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=[{"signature": V2_INTERVENING_SIG, "slot": 300_000_180, "err": None}],
    )
    res_expire = verify_v2(att, SHILLBOT_PROTOCOL, rpc_expire)
    assert res_expire["valid"] is False and res_expire["failure_reason"] == "pda_lifecycle_discontinuous"

    # 2. Genuine CPI finalize_task(VICTIM_PDA) with base58 innerInstructions
    cpi_finalize = _make_cpi_tx(
        slot=300_000_180,
        payer=V2_CLIENT,
        wrapper_prog=eve_wrapper,
        outer_keys=[
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_PAYOUT_TO, "isSigner": False, "isWritable": True},
            {"pubkey": V2_CLIENT, "isSigner": True, "isWritable": True},
            {"pubkey": V2_TREASURY, "isSigner": False, "isWritable": True},
        ],
        inner_prog=SHILLBOT_PROGRAM_ID,
        inner_account_pubkeys=[
            V2_TASK_PDA,
            V2_GLOBAL_STATE_PDA,
            V2_PAYOUT_TO,
            V2_CLIENT,
            V2_TREASURY,
        ],
        inner_data=SHILLBOT_INSTRUCTION_DISCRIMINATORS["finalize_task"],
        inner_logs=[_encode_task_finalized_ev(V2_TASK_ID, V2_AGENT, 9_500_000, 500_000)],
        include_inner_instructions=True,
    )
    rpc_cpi_fin = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_INTERVENING_SIG: cpi_finalize,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=[{"signature": V2_INTERVENING_SIG, "slot": 300_000_180, "err": None}],
    )
    res_cpi_fin = verify_v2(att, SHILLBOT_PROTOCOL, rpc_cpi_fin)
    assert res_cpi_fin["valid"] is False and res_cpi_fin["failure_reason"] == "pda_lifecycle_discontinuous"

    # 3. Genuine CPI emergency_return signed by a PDA multisig (not a tx signer!)
    cpi_emergency = _make_cpi_tx(
        slot=300_000_180,
        payer=V2_AUTHORITY,
        wrapper_prog=eve_wrapper,
        outer_keys=[
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": multisig_pda, "isSigner": False, "isWritable": False},
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_CLIENT, "isSigner": False, "isWritable": True},
        ],
        inner_prog=SHILLBOT_PROGRAM_ID,
        inner_account_pubkeys=[V2_GLOBAL_STATE_PDA, multisig_pda, V2_TASK_PDA, V2_CLIENT],
        inner_data=SHILLBOT_INSTRUCTION_DISCRIMINATORS["emergency_return"],
        inner_logs=[_encode_emergency_return_ev([V2_TASK_ID])],
        include_inner_instructions=True,
    )
    rpc_cpi_em = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_INTERVENING_SIG: cpi_emergency,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=[{"signature": V2_INTERVENING_SIG, "slot": 300_000_180, "err": None}],
    )
    res_cpi_em = verify_v2(att, SHILLBOT_PROTOCOL, rpc_cpi_em)
    assert res_cpi_em["valid"] is False and res_cpi_em["failure_reason"] == "pda_lifecycle_discontinuous"

    # 4. Legacy fixture without meta.innerInstructions fails closed on depth > 1 non-TaskCreated
    cpi_no_inner = _make_cpi_tx(
        slot=300_000_180,
        payer=V2_CLIENT,
        wrapper_prog=eve_wrapper,
        outer_keys=[
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
        ],
        inner_prog=SHILLBOT_PROGRAM_ID,
        inner_account_pubkeys=[V2_TASK_PDA, V2_GLOBAL_STATE_PDA],
        inner_data=SHILLBOT_INSTRUCTION_DISCRIMINATORS["expire_task"],
        inner_logs=[_encode_task_expired_ev(V2_TASK_ID)],
        include_inner_instructions=False,
    )
    rpc_legacy = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_INTERVENING_SIG: cpi_no_inner,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=[{"signature": V2_INTERVENING_SIG, "slot": 300_000_180, "err": None}],
    )
    res_legacy = verify_v2(att, SHILLBOT_PROTOCOL, rpc_legacy)
    assert res_legacy["valid"] is False and res_legacy["failure_reason"] == "pda_lifecycle_discontinuous"

    # 5. Legacy fixture without meta.innerInstructions checks client on depth > 1 TaskCreated
    cpi_tc_other = _make_cpi_tx(
        slot=300_000_180,
        payer=eve_client,
        wrapper_prog=eve_wrapper,
        outer_keys=[
            {"pubkey": eve_pda_same_id, "isSigner": False, "isWritable": True},
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": False},
        ],
        inner_prog=SHILLBOT_PROGRAM_ID,
        inner_account_pubkeys=[eve_pda_same_id, V2_TASK_PDA],
        inner_data=SHILLBOT_INSTRUCTION_DISCRIMINATORS["create_task"],
        inner_logs=[_encode_task_created_ev(V2_TASK_ID, eve_client, 10)],
        include_inner_instructions=False,
    )
    rpc_tc_other = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_INTERVENING_SIG: cpi_tc_other,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=[{"signature": V2_INTERVENING_SIG, "slot": 300_000_180, "err": None}],
    )
    assert verify_v2(att, SHILLBOT_PROTOCOL, rpc_tc_other)["valid"] is True

    cpi_tc_same = _make_cpi_tx(
        slot=300_000_180,
        payer=V2_CLIENT,
        wrapper_prog=eve_wrapper,
        outer_keys=[{"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True}],
        inner_prog=SHILLBOT_PROGRAM_ID,
        inner_account_pubkeys=[V2_TASK_PDA],
        inner_data=SHILLBOT_INSTRUCTION_DISCRIMINATORS["create_task"],
        inner_logs=[_encode_task_created_ev(V2_TASK_ID, V2_CLIENT, 10)],
        include_inner_instructions=False,
    )
    rpc_tc_same = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_INTERVENING_SIG: cpi_tc_same,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=[{"signature": V2_INTERVENING_SIG, "slot": 300_000_180, "err": None}],
    )
    res_tc_same = verify_v2(att, SHILLBOT_PROTOCOL, rpc_tc_same)
    assert res_tc_same["valid"] is False and res_tc_same["failure_reason"] == "pda_lifecycle_discontinuous"


def test_pillar2_shared_wire_adversarial_vectors():
    """SDK-7: Execute EVERY shared vector in policies/vow-wire-adversarial-vectors.json."""
    vectors_path = (
        Path(__file__).resolve().parents[3]
        / "policies"
        / "vow-wire-adversarial-vectors.json"
    )
    doc = json.loads(vectors_path.read_text(encoding="utf-8"))
    vectors = doc["vectors"]
    assert len(vectors) >= 20

    for vec in vectors:
        raw = base64.b64decode(vec["wire_base64"])
        loaded = vec["loaded_addresses"]
        if vec["expect"] == "accept":
            parsed = decode_wire_solana_transaction(raw, loaded_addresses=loaded)
            assert parsed.version == vec["expected_version"], vec["id"]
            assert parsed.instructions[0].program_id == vec["expected_program_id"], vec["id"]
            if "expected_instruction_data_len" in vec:
                assert len(parsed.instructions[0].data) == vec["expected_instruction_data_len"], vec["id"]
            if "expected_resolved_keys_count" in vec:
                assert len(parsed.resolved_account_keys) == vec["expected_resolved_keys_count"], vec["id"]
        else:
            with pytest.raises(ValueError, match=r".+"):
                decode_wire_solana_transaction(raw, loaded_addresses=loaded)


def test_pillar2_bundled_tx_continuity_and_attester_binding():
    """SDK-5 & SDK-6: Bundled create/verify/finalize continuity scans + live-PDA attester binding."""
    att = _make_v2_att()

    create_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_CLIENT_STATE_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_CLIENT, "isSigner": True, "isWritable": True},
        ],
        "data": _encode_create_ix(content_hash=V2_STATEMENT_SHA, platform=10, vk=1),
    }
    expire_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_CLIENT, "isSigner": True, "isWritable": True},
        ],
        "data": SHILLBOT_INSTRUCTION_DISCRIMINATORS["expire_task"],
    }
    submit_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_AGENT_STATE_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_AGENT, "isSigner": True, "isWritable": False},
        ],
        "data": _encode_submit_ix(),
    }
    verify_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_ATTESTER, "isSigner": True, "isWritable": False},
        ],
        "data": _encode_verify_ix("verify_task_attested", 1_000_000, V2_CERT_DIGEST),
    }
    finalize_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_PAYOUT_TO, "isSigner": False, "isWritable": True},
            {"pubkey": V2_CLIENT, "isSigner": False, "isWritable": True},
            {"pubkey": V2_TREASURY, "isSigner": False, "isWritable": True},
        ],
        "data": SHILLBOT_INSTRUCTION_DISCRIMINATORS["finalize_task"],
    }

    # 1. Bundled finalize_tx: [expire_task, create_task, finalize_task] MUST fail with pda_lifecycle_discontinuous
    bundled_fin_tx = _make_wire_tx_response(
        slot=300_000_200,
        block_time=V2_FINALIZED_AT_SECS,
        payer=V2_CLIENT,
        instructions=[expire_ix, create_ix, finalize_ix],
        log_messages=[
            *_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_expired_ev(V2_TASK_ID)]),
            *_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(V2_TASK_ID, V2_CLIENT, 10)]),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_finalized_ev(V2_TASK_ID, V2_AGENT, 9_500_000, 500_000)],
            ),
        ],
    )
    rpc_bundled_fin = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_FINALIZE_SIG: bundled_fin_tx,
        }
    )
    res_fin = verify_v2(att, SHILLBOT_PROTOCOL, rpc_bundled_fin)
    assert res_fin["valid"] is False and res_fin["failure_reason"] == "pda_lifecycle_discontinuous"

    # 2. Bundled create_tx: [create_task, expire_task, create_task] MUST fail with pda_lifecycle_discontinuous
    bundled_create_tx = _make_wire_tx_response(
        slot=300_000_010,
        block_time=V2_VERIFIED_AT_SECS - 300,
        payer=V2_CLIENT,
        instructions=[create_ix, expire_ix, create_ix],
        log_messages=[
            *_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(V2_TASK_ID, V2_CLIENT, 10)]),
            *_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_expired_ev(V2_TASK_ID)]),
            *_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(V2_TASK_ID, V2_CLIENT, 10)]),
        ],
    )
    rpc_bundled_create = _make_mock_rpc(
        create_tx=bundled_create_tx,
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
    )
    res_create = verify_v2(att, SHILLBOT_PROTOCOL, rpc_bundled_create)
    assert res_create["valid"] is False and res_create["failure_reason"] == "pda_lifecycle_discontinuous"

    # 3. Bundled verify_tx (separate from create_tx): breaking expire_task BEFORE verify_task
    bundled_verify_before = _make_wire_tx_response(
        slot=300_000_100,
        block_time=V2_VERIFIED_AT_SECS,
        payer=V2_CLIENT,
        instructions=[expire_ix, submit_ix, verify_ix],
        log_messages=[
            *_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_expired_ev(V2_TASK_ID)]),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA)],
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)],
            ),
        ],
    )
    rpc_verify_before = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: bundled_verify_before,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        }
    )
    res_vb = verify_v2(att, SHILLBOT_PROTOCOL, rpc_verify_before)
    assert res_vb["valid"] is False and res_vb["failure_reason"] == "pda_lifecycle_discontinuous"

    # 4. Bundled verify_tx (separate from create_tx): breaking expire_task AFTER verify_task
    bundled_verify_after = _make_wire_tx_response(
        slot=300_000_100,
        block_time=V2_VERIFIED_AT_SECS,
        payer=V2_CLIENT,
        instructions=[submit_ix, verify_ix, expire_ix],
        log_messages=[
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA)],
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)],
            ),
            *_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_expired_ev(V2_TASK_ID)]),
        ],
    )
    rpc_verify_after = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: bundled_verify_after,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        }
    )
    res_va = verify_v2(att, SHILLBOT_PROTOCOL, rpc_verify_after)
    assert res_va["valid"] is False and res_va["failure_reason"] == "pda_lifecycle_discontinuous"

    # 5. Same-tx create_tx === verify_tx with inverted order [verify_task, create_task] -> tx_order_invalid
    inverted_same_tx = _make_wire_tx_response(
        slot=300_000_100,
        block_time=V2_VERIFIED_AT_SECS,
        payer=V2_CLIENT,
        instructions=[verify_ix, create_ix],
        log_messages=[
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)],
            ),
            *_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(V2_TASK_ID, V2_CLIENT, 10)]),
        ],
    )
    rpc_inverted = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: inverted_same_tx,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        }
    )
    res_inv = verify_v2(att, SHILLBOT_PROTOCOL, rpc_inverted)
    assert res_inv["valid"] is False and res_inv["failure_reason"] == "tx_order_invalid"

    # 6. Same-tx create_tx === verify_tx legitimate [create_task, submit_work, verify_task] -> valid!
    legit_same_tx = _make_wire_tx_response(
        slot=300_000_100,
        block_time=V2_VERIFIED_AT_SECS,
        payer=V2_CLIENT,
        instructions=[create_ix, submit_ix, verify_ix],
        log_messages=[
            *_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(V2_TASK_ID, V2_CLIENT, 10)]),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA)],
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)],
            ),
        ],
    )
    rpc_legit_same = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: legit_same_tx,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        }
    )
    res_legit = verify_v2(att, SHILLBOT_PROTOCOL, rpc_legit_same)
    assert res_legit["valid"] is True

    # 7. Live-PDA with non-null attester & omitted verify_tx_signature binds attester to GlobalState
    task_body = bytearray(288)
    struct.pack_into("<Q", task_body, 0, V2_TASK_ID)
    task_body[8:40] = base58.b58decode(V2_CLIENT)
    task_body[40:72] = base58.b58decode(V2_AGENT)
    task_body[72] = 3  # verified
    task_body[73] = 10  # LeanProof
    task_body[82:114] = bytes.fromhex(V2_STATEMENT_SHA)
    task_body[114:146] = bytes.fromhex(V2_CONTENT_ID_SHA)
    struct.pack_into("<Q", task_body, 162, 1_000_000)
    struct.pack_into("<Q", task_body, 170, 9_500_000)
    struct.pack_into("<Q", task_body, 178, 500_000)
    struct.pack_into("<q", task_body, 226, V2_VERIFIED_AT_SECS)
    task_body[254:286] = bytes.fromhex(V2_CERT_DIGEST)
    task_body[287] = 1
    task_raw = anchor_discriminator("Task") + bytes(task_body)

    gs_body = bytearray(186)
    gs_body[8:40] = base58.b58decode(V2_AUTHORITY)
    gs_body[40:72] = base58.b58decode(V2_TREASURY)
    gs_body[119:151] = base58.b58decode(V2_ATTESTER)
    gs_body[154:186] = base58.b58decode(_make_pubkey(0x55))
    gs_raw = anchor_discriminator("GlobalState") + bytes(gs_body)

    live_att = _make_v2_att(
        state="verified",
        attester=V2_ATTESTER,
        settlement={
            "state": "verified",
            "payment_amount": "9500000",
            "fee_amount": "500000",
        },
    )

    def _live_rpc(addr: str):
        if addr == V2_TASK_PDA:
            return (SHILLBOT_PROGRAM_ID, task_raw)
        if addr == V2_GLOBAL_STATE_PDA:
            return (SHILLBOT_PROGRAM_ID, gs_raw)
        return None

    _live_rpc.get_genesis_hash = lambda: MAINNET_GENESIS
    assert verify_v2(live_att, SHILLBOT_PROTOCOL, _live_rpc)["valid"] is True

    spoofed_att = {**live_att, "attester": _make_pubkey(0x99)}
    res_spoof = verify_v2(spoofed_att, SHILLBOT_PROTOCOL, _live_rpc)
    assert res_spoof["valid"] is False and res_spoof["failure_reason"] == "field_mismatch:attester"


# ---------------------------------------------------------------------------
# 4. Blind Audit #4 Hardening Regression Tests (VOW-PY-1 .. VOW-PY-5)
# ---------------------------------------------------------------------------


def _encode_task_reopened_ev(task_id: int, prev_agent: str, vhash: str) -> str:
    buf = bytearray(80)
    buf[0:8] = SHILLBOT_EVENT_DISCRIMINATORS["TaskReopened"]
    struct.pack_into("<Q", buf, 8, task_id)
    buf[16:48] = base58.b58decode(prev_agent)
    buf[48:80] = bytes.fromhex(vhash)
    return _ev_log(bytes(buf))


def _make_resolve_challenge_tx(*, slot: int = 300_000_250) -> Dict[str, Any]:
    return _make_wire_tx_response(
        slot=slot,
        block_time=V2_FINALIZED_AT_SECS,
        payer=V2_AUTHORITY,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CHALLENGE_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_AUTHORITY, "isSigner": True, "isWritable": False},
                    {"pubkey": V2_PAYOUT_TO, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CLIENT, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_CHALLENGER, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_TREASURY, "isSigner": False, "isWritable": True},
                ],
                "data": SHILLBOT_INSTRUCTION_DISCRIMINATORS["resolve_challenge"] + bytes([0]),
            }
        ],
        log_messages=_prog_frame(
            SHILLBOT_PROGRAM_ID, [_encode_challenge_resolved_ev(V2_TASK_ID, False, 0)]
        ),
        inner_instructions=[],
    )


def test_vow_py_5_keccak256_pad10star1_boundary_lengths():
    """VOW-PY-5: Verify canonical Keccak-256 pad10*1 digests across rate=136 boundaries."""
    # Canonical digests cross-checked against @noble/hashes/sha3.js keccak_256(b"A" * length).
    expected = {
        0: "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470",
        1: "03783fac2efed8fbc9ad443e592ee30e61d65f471140c10ca155e937b435b760",
        134: "5d416b4cae4c589cf605bfc83e5aceea9f733d54f3c7cdde54a97dc1273c984b",
        135: "5d661f2d3aaf313834b69b2948a73a0ed39cb03726e7c29374a411d8d5d4e71a",
        136: "cfbaa33d0639debd26f425287642acd461b3064b2bae139ea5919adba46f40f1",
        137: "a54656ce134f33ffbc09002c6535ef7ca554c046ed838e2a24a4d1ce9478bc5c",
        270: "03326c3197c0a9f673c39cea7d344250926cb36bbd75d0d2ca24e77aa72e4c23",
        271: "ffe39b1166549d709c585d19a7eef0490fac0d3484b9cca540e71718b4e9bfe4",
        272: "34c197ae40dff92e650de923ef3271e8704253ac873c6c7ae5650457939d3351",
    }
    for length, digest_hex in expected.items():
        actual = keccak256(b"A" * length).hex()
        assert actual == digest_hex, f"keccak256 mismatch at len={length}"


def test_vow_py_1_task_reopened_reverse_scan_and_attribution_forgery():
    """VOW-PY-1: Block TaskReopened agent attribution forgery (cross-tx, CPI, and same-tx multi-ix)."""
    eve_agent = _make_pubkey(0x72)
    eve_agent_state = _make_pubkey(0x74)
    eve_wrapper = _make_pubkey(0x75)
    eve_content_id_sha = hashlib.sha256(b"gs://shillbot-artifacts/eve-reopen.ndjson.zst").hexdigest()
    reopen_hash = "f" * 64

    # Decoder unit sanity check
    reopen_raw = bytearray(80)
    reopen_raw[0:8] = SHILLBOT_EVENT_DISCRIMINATORS["TaskReopened"]
    struct.pack_into("<Q", reopen_raw, 8, V2_TASK_ID)
    reopen_raw[16:48] = base58.b58decode(eve_agent)
    reopen_raw[48:80] = bytes.fromhex(reopen_hash)
    decoded_tr = decode_task_reopened_event(bytes(reopen_raw))
    assert decoded_tr == TaskReopenedEvent(
        task_id=V2_TASK_ID, prev_agent=eve_agent, verification_hash=reopen_hash
    )
    assert decode_task_reopened_event(bytes(reopen_raw[:-1])) is None

    sig_submit_a = _make_sig(0x81)
    sig_reopen = _make_sig(0x82)
    sig_submit_b_cpi = _make_sig(0x83)

    submit_a_tx = _make_wire_tx_response(
        slot=300_000_020,
        block_time=V2_VERIFIED_AT_SECS - 240,
        payer=eve_agent,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": eve_agent_state, "isSigner": False, "isWritable": True},
                    {"pubkey": eve_agent, "isSigner": True, "isWritable": False},
                ],
                "data": _encode_submit_ix("submit_work"),
            }
        ],
        log_messages=_prog_frame(
            SHILLBOT_PROGRAM_ID, [_encode_work_submitted_ev(V2_TASK_ID, eve_agent, eve_content_id_sha)]
        ),
        inner_instructions=[],
    )

    reopen_tx = _make_wire_tx_response(
        slot=300_000_040,
        block_time=V2_VERIFIED_AT_SECS - 200,
        payer=V2_ATTESTER,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_ATTESTER, "isSigner": True, "isWritable": False},
                    {"pubkey": eve_agent_state, "isSigner": False, "isWritable": True},
                ],
                "data": _encode_verify_ix("verify_task_attested", 0, reopen_hash),
            }
        ],
        log_messages=_prog_frame(
            SHILLBOT_PROGRAM_ID, [_encode_task_reopened_ev(V2_TASK_ID, eve_agent, reopen_hash)]
        ),
        inner_instructions=[],
    )

    submit_b_cpi_tx = _make_cpi_tx(
        slot=300_000_060,
        payer=V2_CLIENT,
        wrapper_prog=eve_wrapper,
        outer_keys=[
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_AGENT_STATE_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_AGENT, "isSigner": False, "isWritable": False},
        ],
        inner_prog=SHILLBOT_PROGRAM_ID,
        inner_account_pubkeys=[V2_TASK_PDA, V2_GLOBAL_STATE_PDA, V2_AGENT_STATE_PDA, V2_AGENT],
        inner_data=_encode_submit_ix("submit_work"),
        inner_logs=[_encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA)],
        include_inner_instructions=True,
    )

    resolve_tx = _make_resolve_challenge_tx()
    rpc_cross_tx = _make_mock_rpc(
        txs={
            sig_submit_a: submit_a_tx,
            sig_reopen: reopen_tx,
            sig_submit_b_cpi: submit_b_cpi_tx,
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=False),
            V2_FINALIZE_SIG: resolve_tx,
        },
        pre_verify_signatures=[
            {"signature": sig_submit_b_cpi, "slot": 300_000_060, "err": None},
            {"signature": sig_reopen, "slot": 300_000_040, "err": None},
            {"signature": sig_submit_a, "slot": 300_000_020, "err": None},
        ],
    )

    # 1a. Cross-tx forged receipt with explicit pre-reopen submit_tx_signature -> REJECTED!
    forged_explicit_a = _make_v2_att(
        agent=eve_agent,
        content_id_hash=eve_content_id_sha,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "create_tx_signature": V2_CREATE_SIG,
            "submit_tx_signature": sig_submit_a,
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    res_1a = verify_v2(forged_explicit_a, SHILLBOT_PROTOCOL, rpc_cross_tx)
    assert res_1a["valid"] is False and res_1a["failure_reason"] == "pda_lifecycle_discontinuous"

    # 1b. Cross-tx forged receipt with omitted submit_tx_signature -> REJECTED (CPI submit(B) caught)!
    forged_omitted_a = _make_v2_att(
        agent=eve_agent,
        content_id_hash=eve_content_id_sha,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "create_tx_signature": V2_CREATE_SIG,
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    res_1b = verify_v2(forged_omitted_a, SHILLBOT_PROTOCOL, rpc_cross_tx)
    assert res_1b["valid"] is False and res_1b["failure_reason"] == "field_mismatch:agent"

    # 1c. Only TaskReopened between submit(A) and verify (no submit(B)) -> REJECTED!
    rpc_only_reopen = _make_mock_rpc(
        txs={
            sig_submit_a: submit_a_tx,
            sig_reopen: reopen_tx,
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=False),
            V2_FINALIZE_SIG: resolve_tx,
        },
        pre_verify_signatures=[
            {"signature": sig_reopen, "slot": 300_000_040, "err": None},
            {"signature": sig_submit_a, "slot": 300_000_020, "err": None},
        ],
    )
    res_1c = verify_v2(forged_explicit_a, SHILLBOT_PROTOCOL, rpc_only_reopen)
    assert res_1c["valid"] is False and res_1c["failure_reason"] == "pda_lifecycle_discontinuous"

    # 1d. Honest Agent B receipt (both explicit CPI submit_tx_signature and omitted) -> VALID!
    honest_explicit_b = _make_v2_att(
        agent=V2_AGENT,
        content_id_hash=V2_CONTENT_ID_SHA,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "create_tx_signature": V2_CREATE_SIG,
            "submit_tx_signature": sig_submit_b_cpi,
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    assert verify_v2(honest_explicit_b, SHILLBOT_PROTOCOL, rpc_cross_tx)["valid"] is True

    honest_omitted_b = _make_v2_att(
        agent=V2_AGENT,
        content_id_hash=V2_CONTENT_ID_SHA,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    assert verify_v2(honest_omitted_b, SHILLBOT_PROTOCOL, rpc_cross_tx)["valid"] is True

    # 2. Same-tx [submit_work(A), verify(0 -> TaskReopened), submit_work(B)] binds strictly to submit(B)!
    submit_a_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": eve_agent_state, "isSigner": False, "isWritable": True},
            {"pubkey": eve_agent, "isSigner": True, "isWritable": False},
        ],
        "data": _encode_submit_ix("submit_work"),
    }
    reopen_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_ATTESTER, "isSigner": True, "isWritable": False},
            {"pubkey": eve_agent_state, "isSigner": False, "isWritable": True},
        ],
        "data": _encode_verify_ix("verify_task_attested", 0, reopen_hash),
    }
    submit_b_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_AGENT_STATE_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_AGENT, "isSigner": True, "isWritable": False},
        ],
        "data": _encode_submit_ix("submit_work"),
    }
    verify_max_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_ATTESTER, "isSigner": True, "isWritable": False},
        ],
        "data": _encode_verify_ix("verify_task_attested", 1_000_000, V2_CERT_DIGEST),
    }

    multi_ix_submit_tx = _make_wire_tx_response(
        slot=300_000_050,
        block_time=V2_VERIFIED_AT_SECS - 120,
        payer=V2_ATTESTER,
        instructions=[submit_a_ix, reopen_ix, submit_b_ix],
        log_messages=[
            *_prog_frame(
                SHILLBOT_PROGRAM_ID, [_encode_work_submitted_ev(V2_TASK_ID, eve_agent, eve_content_id_sha)]
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID, [_encode_task_reopened_ev(V2_TASK_ID, eve_agent, reopen_hash)]
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID, [_encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA)]
            ),
        ],
        inner_instructions=[],
    )
    rpc_multi_ix = _make_mock_rpc(
        txs={
            V2_SUBMIT_SIG: multi_ix_submit_tx,
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=False),
            V2_FINALIZE_SIG: resolve_tx,
        },
        pre_verify_signatures=[{"signature": V2_SUBMIT_SIG, "slot": 300_000_050, "err": None}],
    )
    res_2a = verify_v2(
        {
            **forged_explicit_a,
            "settlement": {**forged_explicit_a["settlement"], "submit_tx_signature": V2_SUBMIT_SIG},
        },
        SHILLBOT_PROTOCOL,
        rpc_multi_ix,
    )
    assert res_2a["valid"] is False and res_2a["failure_reason"] == "field_mismatch:agent"
    res_2b = verify_v2(
        {
            **honest_explicit_b,
            "settlement": {**honest_explicit_b["settlement"], "submit_tx_signature": V2_SUBMIT_SIG},
        },
        SHILLBOT_PROTOCOL,
        rpc_multi_ix,
    )
    assert res_2b["valid"] is True

    # 3. Same-tx [submit_work(A), verify(0 -> TaskReopened)] (trailing reopen) -> REJECTED!
    submit_then_reopen_tx = _make_wire_tx_response(
        slot=300_000_050,
        block_time=V2_VERIFIED_AT_SECS - 120,
        payer=V2_ATTESTER,
        instructions=[submit_a_ix, reopen_ix],
        log_messages=[
            *_prog_frame(
                SHILLBOT_PROGRAM_ID, [_encode_work_submitted_ev(V2_TASK_ID, eve_agent, eve_content_id_sha)]
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID, [_encode_task_reopened_ev(V2_TASK_ID, eve_agent, reopen_hash)]
            ),
        ],
        inner_instructions=[],
    )
    rpc_trailing_reopen = _make_mock_rpc(
        txs={
            V2_SUBMIT_SIG: submit_then_reopen_tx,
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=False),
            V2_FINALIZE_SIG: resolve_tx,
        },
        pre_verify_signatures=[{"signature": V2_SUBMIT_SIG, "slot": 300_000_050, "err": None}],
    )
    res_3 = verify_v2(
        {
            **forged_explicit_a,
            "settlement": {**forged_explicit_a["settlement"], "submit_tx_signature": V2_SUBMIT_SIG},
        },
        SHILLBOT_PROTOCOL,
        rpc_trailing_reopen,
    )
    assert res_3["valid"] is False and res_3["failure_reason"] == "pda_lifecycle_discontinuous"

    # 4. TaskReopened BETWEEN verify_tx and finalize_tx breaks post-verify continuity!
    rpc_post_verify_reopen = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            sig_reopen: reopen_tx,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=[{"signature": sig_reopen, "slot": 300_000_180, "err": None}],
    )
    res_4 = verify_v2(_make_v2_att(), SHILLBOT_PROTOCOL, rpc_post_verify_reopen)
    assert res_4["valid"] is False and res_4["failure_reason"] == "pda_lifecycle_discontinuous"

    # 5. Same-tx bundled verify_tx [submit(A), verify(0 -> TaskReopened), submit(B), verify(MAX)]
    #    reverse-scans verify_task* and binds strictly to post-reopen submit(B)!
    bundled_reopen_verify_tx = _make_wire_tx_response(
        slot=300_000_100,
        block_time=V2_VERIFIED_AT_SECS,
        payer=V2_ATTESTER,
        instructions=[submit_a_ix, reopen_ix, submit_b_ix, verify_max_ix],
        log_messages=[
            *_prog_frame(
                SHILLBOT_PROGRAM_ID, [_encode_work_submitted_ev(V2_TASK_ID, eve_agent, eve_content_id_sha)]
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID, [_encode_task_reopened_ev(V2_TASK_ID, eve_agent, reopen_hash)]
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID, [_encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA)]
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)],
            ),
        ],
        inner_instructions=[],
    )
    rpc_bundled_reopen = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: bundled_reopen_verify_tx,
            V2_FINALIZE_SIG: resolve_tx,
        },
        pre_verify_signatures=[],
    )
    res_5a = verify_v2(forged_omitted_a, SHILLBOT_PROTOCOL, rpc_bundled_reopen)
    assert res_5a["valid"] is False and res_5a["failure_reason"] == "field_mismatch:agent"
    assert verify_v2(honest_omitted_b, SHILLBOT_PROTOCOL, rpc_bundled_reopen)["valid"] is True

    # 6. Post-verify CPI TaskReopened inside verify_tx fails closed!
    wire_verify_post_reopen = _serialize_wire_tx(
        V2_ATTESTER,
        [
            submit_b_ix,
            verify_max_ix,
            {
                "programId": eve_wrapper,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_ATTESTER, "isSigner": True, "isWritable": False},
                    {"pubkey": V2_AGENT_STATE_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": SHILLBOT_PROGRAM_ID, "isSigner": False, "isWritable": False},
                ],
                "data": b"\xde\xad",
            },
        ],
        version="legacy",
    )
    parsed_vpr = decode_wire_solana_transaction(wire_verify_post_reopen)
    k_vpr = {pk: i for i, pk in enumerate(parsed_vpr.resolved_account_keys)}
    verify_post_cpi_reopen_tx = {
        "slot": 300_000_100,
        "blockTime": V2_VERIFIED_AT_SECS,
        "version": "legacy",
        "transaction": [base64.b64encode(wire_verify_post_reopen).decode("ascii"), "base64"],
        "meta": {
            "err": None,
            "logMessages": [
                *_prog_frame(
                    SHILLBOT_PROGRAM_ID, [_encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA)]
                ),
                *_prog_frame(
                    SHILLBOT_PROGRAM_ID,
                    [_encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)],
                ),
                f"Program {eve_wrapper} invoke [1]",
                f"Program {SHILLBOT_PROGRAM_ID} invoke [2]",
                _encode_task_reopened_ev(V2_TASK_ID, V2_AGENT, reopen_hash),
                f"Program {SHILLBOT_PROGRAM_ID} success",
                f"Program {eve_wrapper} success",
            ],
            "loadedAddresses": {"writable": [], "readonly": []},
            "innerInstructions": [
                {
                    "index": 2,
                    "instructions": [
                        {
                            "programIdIndex": k_vpr[SHILLBOT_PROGRAM_ID],
                            "accounts": [
                                k_vpr[V2_TASK_PDA],
                                k_vpr[V2_GLOBAL_STATE_PDA],
                                k_vpr[V2_ATTESTER],
                                k_vpr[V2_AGENT_STATE_PDA],
                            ],
                            "data": base58.b58encode(
                                _encode_verify_ix("verify_task_attested", 0, reopen_hash)
                            ).decode("ascii"),
                            "stackHeight": 2,
                        }
                    ],
                }
            ],
        },
    }
    rpc_post_cpi_reopen = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: verify_post_cpi_reopen_tx,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
    )
    res_6 = verify_v2(_make_v2_att(), SHILLBOT_PROTOCOL, rpc_post_cpi_reopen)
    assert res_6["valid"] is False and res_6["failure_reason"] == "pda_lifecycle_discontinuous"


def test_vow_py_2_stale_prior_lifecycle_submit_tx_splice_rejected():
    """VOW-PY-2: Reject stale prior-lifecycle submit_tx splice across all create_tx branches."""
    eve_agent = _make_pubkey(0x72)
    eve_content_id_sha = hashlib.sha256(b"gs://shillbot-artifacts/eve-stale.ndjson.zst").hexdigest()
    stale_submit_sig = _make_sig(0x8A)
    out_of_window_submit_sig = _make_sig(0x8B)

    stale_prior_submit_tx = _make_wire_tx_response(
        slot=299_999_000,  # prior PDA lifecycle BEFORE create_slot=300_000_010 / verify_slot=300_000_100
        block_time=V2_VERIFIED_AT_SECS - 10_000,
        payer=eve_agent,
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": _make_pubkey(0x74), "isSigner": False, "isWritable": True},
                    {"pubkey": eve_agent, "isSigner": True, "isWritable": False},
                ],
                "data": _encode_submit_ix("submit_work"),
            }
        ],
        log_messages=_prog_frame(
            SHILLBOT_PROGRAM_ID, [_encode_work_submitted_ev(V2_TASK_ID, eve_agent, eve_content_id_sha)]
        ),
        inner_instructions=[],
    )

    create_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_CLIENT_STATE_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_CLIENT, "isSigner": True, "isWritable": True},
        ],
        "data": _encode_create_ix(content_hash=V2_STATEMENT_SHA, platform=10, vk=1),
    }
    submit_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_AGENT_STATE_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_AGENT, "isSigner": True, "isWritable": False},
        ],
        "data": _encode_submit_ix("submit_work"),
    }
    verify_ix = {
        "programId": SHILLBOT_PROGRAM_ID,
        "keys": [
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": V2_ATTESTER, "isSigner": True, "isWritable": False},
        ],
        "data": _encode_verify_ix("verify_task_attested", 1_000_000, V2_CERT_DIGEST),
    }

    # 1a. create_task bundled in verify_tx WITHOUT bundled submit_work + stale prior-lifecycle submit_tx
    bundled_create_verify_no_submit = _make_wire_tx_response(
        slot=300_000_100,
        block_time=V2_VERIFIED_AT_SECS,
        payer=V2_CLIENT,
        instructions=[create_ix, verify_ix],
        log_messages=[
            *_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(V2_TASK_ID, V2_CLIENT, 10)]),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)],
            ),
        ],
        inner_instructions=[],
    )
    resolve_tx = _make_resolve_challenge_tx()
    rpc_bundled_no_submit = _make_mock_rpc(
        txs={
            stale_submit_sig: stale_prior_submit_tx,
            V2_VERIFY_SIG: bundled_create_verify_no_submit,
            V2_FINALIZE_SIG: resolve_tx,
        },
        create_tx="OMIT",
    )
    spliced_att = _make_v2_att(
        agent=eve_agent,
        content_id_hash=eve_content_id_sha,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "submit_tx_signature": stale_submit_sig,
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    res_1a = verify_v2(spliced_att, SHILLBOT_PROTOCOL, rpc_bundled_no_submit)
    assert res_1a["valid"] is False and res_1a["failure_reason"] == "tx_order_invalid"

    # 1b. create_task + submit_work + verify_task all bundled in verify_tx, attacker sets submit_tx_signature != verify_sig
    bundled_all_in_verify = _make_wire_tx_response(
        slot=300_000_100,
        block_time=V2_VERIFIED_AT_SECS,
        payer=V2_CLIENT,
        instructions=[create_ix, submit_ix, verify_ix],
        log_messages=[
            *_prog_frame(SHILLBOT_PROGRAM_ID, [_encode_task_created_ev(V2_TASK_ID, V2_CLIENT, 10)]),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA)],
            ),
            *_prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)],
            ),
        ],
        inner_instructions=[],
    )
    rpc_bundled_all = _make_mock_rpc(
        txs={
            stale_submit_sig: stale_prior_submit_tx,
            V2_VERIFY_SIG: bundled_all_in_verify,
            V2_FINALIZE_SIG: resolve_tx,
        },
        create_tx="OMIT",
    )
    spliced_honest_agent = _make_v2_att(
        agent=V2_AGENT,
        content_id_hash=V2_CONTENT_ID_SHA,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "submit_tx_signature": stale_submit_sig,
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    res_1b = verify_v2(spliced_honest_agent, SHILLBOT_PROTOCOL, rpc_bundled_all)
    assert res_1b["valid"] is False and res_1b["failure_reason"] == "tx_order_invalid"

    # Positive control: same bundled verify_tx with submit_tx_signature == verify_sig & create_tx_signature == verify_sig -> VALID!
    honest_same_tx = _make_v2_att(
        agent=V2_AGENT,
        content_id_hash=V2_CONTENT_ID_SHA,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "create_tx_signature": V2_VERIFY_SIG,
            "submit_tx_signature": V2_VERIFY_SIG,
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    assert verify_v2(honest_same_tx, SHILLBOT_PROTOCOL, rpc_bundled_all)["valid"] is True

    # 2. Separate create_tx (explicit AND discovered): stale submit_tx with slot < create_slot -> tx_order_invalid
    rpc_sep_stale = _make_mock_rpc(
        txs={
            stale_submit_sig: stale_prior_submit_tx,
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=False),
            V2_FINALIZE_SIG: resolve_tx,
        },
        pre_verify_signatures=[],
    )
    res_2_disc = verify_v2(spliced_att, SHILLBOT_PROTOCOL, rpc_sep_stale)
    assert res_2_disc["valid"] is False and res_2_disc["failure_reason"] == "tx_order_invalid"
    spliced_with_create = {
        **spliced_att,
        "settlement": {**spliced_att["settlement"], "create_tx_signature": V2_CREATE_SIG},
    }
    res_2_expl = verify_v2(spliced_with_create, SHILLBOT_PROTOCOL, rpc_sep_stale)
    assert res_2_expl["valid"] is False and res_2_expl["failure_reason"] == "tx_order_invalid"

    # 3. Separate create_tx (explicit AND discovered): explicit_submit_tx with create_slot < slot < verify_slot
    #    NOT present in the continuous (create_tx, verify_tx) window -> pda_lifecycle_discontinuous!
    out_of_window_tx = _make_submit_tx(slot=300_000_050, agent=V2_AGENT)
    rpc_out_of_window = _make_mock_rpc(
        txs={
            out_of_window_submit_sig: out_of_window_tx,
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=False),
            V2_FINALIZE_SIG: resolve_tx,
        },
        pre_verify_signatures=[],  # NOT in (create_tx, verify_tx) signature walk!
    )
    oow_att_disc = _make_v2_att(
        agent=V2_AGENT,
        content_id_hash=V2_CONTENT_ID_SHA,
        state="resolved_agent_won",
        settlement={
            "state": "resolved_agent_won",
            "submit_tx_signature": out_of_window_submit_sig,
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    res_3_disc = verify_v2(oow_att_disc, SHILLBOT_PROTOCOL, rpc_out_of_window)
    assert res_3_disc["valid"] is False and res_3_disc["failure_reason"] == "pda_lifecycle_discontinuous"
    oow_att_expl = {
        **oow_att_disc,
        "settlement": {**oow_att_disc["settlement"], "create_tx_signature": V2_CREATE_SIG},
    }
    res_3_expl = verify_v2(oow_att_expl, SHILLBOT_PROTOCOL, rpc_out_of_window)
    assert res_3_expl["valid"] is False and res_3_expl["failure_reason"] == "pda_lifecycle_discontinuous"


def test_vow_py_3_cpi_submit_work_and_finalized_content_id_hash_enforcement():
    """VOW-PY-3: Inspect CPI submit_work with ordinal matching & enforce content_id_hash on finalized receipts."""
    from vow_verifier.verify import _normalize_fetched_transaction, _tx_has_submit_work_for_account

    eve_client = _make_pubkey(0x71)
    eve_agent = _make_pubkey(0x72)
    eve_agent_state = _make_pubkey(0x74)
    eve_wrapper = _make_pubkey(0x75)
    eve_pda_same_id = derive_shillbot_task_pda(V2_TASK_ID, eve_client, SHILLBOT_PROGRAM_ID)
    eve_content_id_sha = hashlib.sha256(b"gs://shillbot-artifacts/eve-cpi.ndjson.zst").hexdigest()
    sig_cpi_submit = _make_sig(0x88)

    # Wrapper executes TWO CPI submit_work calls in top_level_index=0:
    # CPI #0 targets EVE_PDA_SAME_ID (EVE_AGENT, EVE_CONTENT_ID_SHA)
    # CPI #1 targets V2_TASK_PDA (V2_AGENT, V2_CONTENT_ID_SHA)
    multi_cpi_outer_keys = [
        {"pubkey": eve_pda_same_id, "isSigner": False, "isWritable": True},
        {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
        {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
        {"pubkey": eve_agent_state, "isSigner": False, "isWritable": True},
        {"pubkey": V2_AGENT_STATE_PDA, "isSigner": False, "isWritable": True},
        {"pubkey": eve_agent, "isSigner": False, "isWritable": False},
        {"pubkey": V2_AGENT, "isSigner": False, "isWritable": False},
        {"pubkey": SHILLBOT_PROGRAM_ID, "isSigner": False, "isWritable": False},
    ]
    wire = _serialize_wire_tx(
        V2_CLIENT,
        [{"programId": eve_wrapper, "keys": multi_cpi_outer_keys, "data": b"\xca\xfe"}],
        version="legacy",
    )
    parsed = decode_wire_solana_transaction(wire)
    k = {pk: i for i, pk in enumerate(parsed.resolved_account_keys)}
    multi_cpi_submit_tx = {
        "slot": 300_000_050,
        "blockTime": V2_VERIFIED_AT_SECS - 120,
        "version": "legacy",
        "transaction": [base64.b64encode(wire).decode("ascii"), "base64"],
        "meta": {
            "err": None,
            "logMessages": [
                f"Program {eve_wrapper} invoke [1]",
                f"Program {SHILLBOT_PROGRAM_ID} invoke [2]",
                _encode_work_submitted_ev(V2_TASK_ID, eve_agent, eve_content_id_sha),
                f"Program {SHILLBOT_PROGRAM_ID} success",
                f"Program {SHILLBOT_PROGRAM_ID} invoke [2]",
                _encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA),
                f"Program {SHILLBOT_PROGRAM_ID} success",
                f"Program {eve_wrapper} success",
            ],
            "loadedAddresses": {"writable": [], "readonly": []},
            "innerInstructions": [
                {
                    "index": 0,
                    "instructions": [
                        {
                            "programIdIndex": k[SHILLBOT_PROGRAM_ID],
                            "accounts": [
                                k[eve_pda_same_id],
                                k[V2_GLOBAL_STATE_PDA],
                                k[eve_agent_state],
                                k[eve_agent],
                            ],
                            "data": base58.b58encode(_encode_submit_ix("submit_work")).decode("ascii"),
                            "stackHeight": 2,
                        },
                        {
                            "programIdIndex": k[SHILLBOT_PROGRAM_ID],
                            "accounts": [
                                k[V2_TASK_PDA],
                                k[V2_GLOBAL_STATE_PDA],
                                k[V2_AGENT_STATE_PDA],
                                k[V2_AGENT],
                            ],
                            "data": base58.b58encode(_encode_submit_ix("submit_work")).decode("ascii"),
                            "stackHeight": 2,
                        },
                    ],
                }
            ],
        },
    }

    norm_cpi = _normalize_fetched_transaction(multi_cpi_submit_tx)
    assert norm_cpi is not None
    assert _tx_has_submit_work_for_account(norm_cpi, SHILLBOT_PROGRAM_ID, V2_TASK_PDA) is True

    rpc_cpi_finalized = _make_mock_rpc(
        txs={
            sig_cpi_submit: multi_cpi_submit_tx,
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=False),
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        pre_verify_signatures=[{"signature": sig_cpi_submit, "slot": 300_000_050, "err": None}],
    )

    # 1. Forged content_id_hash on CPI submit_work finalized receipt -> REJECTED!
    forged_hash_att = _make_v2_att(
        content_id_hash=eve_content_id_sha,
        state="finalized",
        settlement={
            "state": "finalized",
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    res_forged = verify_v2(forged_hash_att, SHILLBOT_PROTOCOL, rpc_cpi_finalized)
    assert res_forged["valid"] is False and res_forged["failure_reason"] == "field_mismatch:content_id_hash"

    # 2. Valid CPI submit_work finalized receipt (both omitted and explicit submit_tx_signature) -> ACCEPTED!
    honest_cpi_att = _make_v2_att(
        content_id_hash=V2_CONTENT_ID_SHA,
        state="finalized",
        settlement={
            "state": "finalized",
            "verify_tx_signature": V2_VERIFY_SIG,
            "finalize_tx_signature": V2_FINALIZE_SIG,
            "payment_amount": "9500000",
            "fee_amount": "500000",
            "finalized_at": V2_FINALIZED_AT_ISO,
        },
    )
    assert verify_v2(honest_cpi_att, SHILLBOT_PROTOCOL, rpc_cpi_finalized)["valid"] is True
    honest_cpi_explicit = {
        **honest_cpi_att,
        "settlement": {**honest_cpi_att["settlement"], "submit_tx_signature": sig_cpi_submit},
    }
    assert verify_v2(honest_cpi_explicit, SHILLBOT_PROTOCOL, rpc_cpi_finalized)["valid"] is True

    # 3. CPI submit_work bundled INSIDE verify_tx before verify_task_attested:
    wire_bundled_cpi_verify = _serialize_wire_tx(
        V2_ATTESTER,
        [
            {"programId": eve_wrapper, "keys": multi_cpi_outer_keys, "data": b"\xca\xfe"},
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_ATTESTER, "isSigner": True, "isWritable": False},
                ],
                "data": _encode_verify_ix("verify_task_attested", 1_000_000, V2_CERT_DIGEST),
            },
        ],
        version="legacy",
    )
    parsed_bcv = decode_wire_solana_transaction(wire_bundled_cpi_verify)
    kb = {pk: i for i, pk in enumerate(parsed_bcv.resolved_account_keys)}
    bundled_cpi_verify_tx = {
        "slot": 300_000_100,
        "blockTime": V2_VERIFIED_AT_SECS,
        "version": "legacy",
        "transaction": [base64.b64encode(wire_bundled_cpi_verify).decode("ascii"), "base64"],
        "meta": {
            "err": None,
            "logMessages": [
                f"Program {eve_wrapper} invoke [1]",
                f"Program {SHILLBOT_PROGRAM_ID} invoke [2]",
                _encode_work_submitted_ev(V2_TASK_ID, eve_agent, eve_content_id_sha),
                f"Program {SHILLBOT_PROGRAM_ID} success",
                f"Program {SHILLBOT_PROGRAM_ID} invoke [2]",
                _encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA),
                f"Program {SHILLBOT_PROGRAM_ID} success",
                f"Program {eve_wrapper} success",
                *_prog_frame(
                    SHILLBOT_PROGRAM_ID,
                    [_encode_task_verified_ev(V2_TASK_ID, 1_000_000, 9_500_000, 500_000, V2_CERT_DIGEST)],
                ),
            ],
            "loadedAddresses": {"writable": [], "readonly": []},
            "innerInstructions": [
                {
                    "index": 0,
                    "instructions": [
                        {
                            "programIdIndex": kb[SHILLBOT_PROGRAM_ID],
                            "accounts": [
                                kb[eve_pda_same_id],
                                kb[V2_GLOBAL_STATE_PDA],
                                kb[eve_agent_state],
                                kb[eve_agent],
                            ],
                            "data": base58.b58encode(_encode_submit_ix("submit_work")).decode("ascii"),
                            "stackHeight": 2,
                        },
                        {
                            "programIdIndex": kb[SHILLBOT_PROGRAM_ID],
                            "accounts": [
                                kb[V2_TASK_PDA],
                                kb[V2_GLOBAL_STATE_PDA],
                                kb[V2_AGENT_STATE_PDA],
                                kb[V2_AGENT],
                            ],
                            "data": base58.b58encode(_encode_submit_ix("submit_work")).decode("ascii"),
                            "stackHeight": 2,
                        },
                    ],
                }
            ],
        },
    }
    rpc_bundled_cpi = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: bundled_cpi_verify_tx,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        pre_verify_signatures=[],
    )
    res_bc_forged = verify_v2(forged_hash_att, SHILLBOT_PROTOCOL, rpc_bundled_cpi)
    assert res_bc_forged["valid"] is False and res_bc_forged["failure_reason"] == "field_mismatch:content_id_hash"
    assert verify_v2(honest_cpi_att, SHILLBOT_PROTOCOL, rpc_bundled_cpi)["valid"] is True

    # 4. Fail closed if content_id_hash is specified on a finalized receipt WITHOUT any WorkSubmitted binding!
    rpc_no_submit = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=False),
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        pre_verify_signatures=[],
    )
    res_no_sub = verify_v2(honest_cpi_att, SHILLBOT_PROTOCOL, rpc_no_submit)
    assert res_no_sub["valid"] is False and res_no_sub["failure_reason"] == "event_not_found"


def test_vow_py_4_memo_spam_550_and_write_lock_filter_and_pagination_cap():
    """VOW-PY-4: Survive 550 Memo spam + 50 failed txs, defeat read-only stripped-inner spoof, enforce bounded cap."""
    att = _make_v2_att()
    eve_client = _make_pubkey(0x71)
    eve_wrapper = _make_pubkey(0x75)
    eve_pda_same_id = derive_shillbot_task_pda(V2_TASK_ID, eve_client, SHILLBOT_PROGRAM_ID)

    # 1. 550 Memo spam txs + 50 failed txs (= 600 txs) between verify_tx and finalize_tx -> PASSES!
    spam_txs: Dict[str, Any] = {}
    spam_sigs: List[Dict[str, Any]] = []
    failed_sigs = set()
    for i in range(600):
        raw = bytearray(64)
        raw[0] = 0x91
        raw[1] = (i >> 8) & 0xFF
        raw[2] = i & 0xFF
        sig = base58.b58encode(bytes(raw)).decode("ascii")
        if i % 12 == 0:
            failed_sigs.add(sig)
            spam_sigs.append(
                {"signature": sig, "slot": 300_000_240, "err": {"InstructionError": [0, 1]}}
            )
        else:
            spam_sigs.append({"signature": sig, "slot": 300_000_240, "err": None})
            spam_txs[sig] = _make_memo_tx(slot=300_000_240, text=f"spam-{i}")

    base_spam_rpc = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_FINALIZE_SIG: _make_finalize_tx(),
            **spam_txs,
        },
        signatures=spam_sigs,
    )
    failed_tx_fetched = 0
    orig_get_tx = base_spam_rpc.get_transaction

    def monitored_get_tx(sig: str, commitment: str = "finalized"):
        nonlocal failed_tx_fetched
        if sig in failed_sigs:
            failed_tx_fetched += 1
        return orig_get_tx(sig, commitment=commitment)

    base_spam_rpc.get_transaction = monitored_get_tx  # type: ignore[attr-defined]
    spam_verdict = verify_v2(att, SHILLBOT_PROTOCOL, base_spam_rpc)
    assert spam_verdict["valid"] is True
    assert failed_tx_fetched == 0

    # 2. Stripped meta.innerInstructions (None) attacker CPI expire_task(EVE_PDA_SAME_ID)
    #    with V2_TASK_PDA passed as a read-only remaining_account -> MUST NOT DoS victim!
    stripped_readonly_spoof = _make_cpi_tx(
        slot=300_000_180,
        payer=eve_client,
        wrapper_prog=eve_wrapper,
        outer_keys=[
            {"pubkey": eve_pda_same_id, "isSigner": False, "isWritable": True},
            {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
            {"pubkey": eve_client, "isSigner": True, "isWritable": True},
            {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": False},  # read-only!
        ],
        inner_prog=SHILLBOT_PROGRAM_ID,
        inner_account_pubkeys=[eve_pda_same_id, V2_GLOBAL_STATE_PDA, eve_client, V2_TASK_PDA],
        inner_data=SHILLBOT_INSTRUCTION_DISCRIMINATORS["expire_task"],
        inner_logs=[_encode_task_expired_ev(V2_TASK_ID)],
        include_inner_instructions=False,
    )
    rpc_spoof = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_INTERVENING_SIG: stripped_readonly_spoof,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=[{"signature": V2_INTERVENING_SIG, "slot": 300_000_180, "err": None}],
    )
    assert verify_v2(att, SHILLBOT_PROTOCOL, rpc_spoof)["valid"] is True

    # 3. v0 ALT write-lock check: loadedAddresses.readonly is skipped, loadedAddresses.writable is enforced!
    payer_b = base58.b58decode(eve_client)
    wrap_b = base58.b58decode(eve_wrapper)
    shill_b = base58.b58decode(SHILLBOT_PROGRAM_ID)
    alt_b = base58.b58decode(_make_pubkey(0x55))
    bh_b = base58.b58decode(V2_RECENT_BLOCKHASH)
    # v0 tx: static=[eve_client(signer,rw), eve_wrapper(ro), SHILLBOT_PROGRAM_ID(ro)],
    # ALT: 1 writable lookup (idx 3), 1 readonly lookup (idx 4)
    v0_wire = bytes(
        [1]
        + [0xAA] * 64
        + [0x80, 1, 0, 2, 3]
        + list(payer_b)
        + list(wrap_b)
        + list(shill_b)
        + list(bh_b)
        + [1, 1, 4, 0, 2, 3, 4, 2, 0xDE, 0xAD, 1]
        + list(alt_b)
        + [1, 0, 1, 1]
    )
    v0_logs = [
        f"Program {eve_wrapper} invoke [1]",
        f"Program {SHILLBOT_PROGRAM_ID} invoke [2]",
        _encode_task_expired_ev(V2_TASK_ID),
        f"Program {SHILLBOT_PROGRAM_ID} success",
        f"Program {eve_wrapper} success",
    ]
    v0_readonly_tx = {
        "slot": 300_000_180,
        "blockTime": V2_VERIFIED_AT_SECS + 60,
        "version": 0,
        "transaction": [base64.b64encode(v0_wire).decode("ascii"), "base64"],
        "meta": {
            "err": None,
            "logMessages": v0_logs,
            "loadedAddresses": {"writable": [eve_pda_same_id], "readonly": [V2_TASK_PDA]},
        },
    }
    rpc_v0_ro = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_INTERVENING_SIG: v0_readonly_tx,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=[{"signature": V2_INTERVENING_SIG, "slot": 300_000_180, "err": None}],
    )
    assert verify_v2(att, SHILLBOT_PROTOCOL, rpc_v0_ro)["valid"] is True

    v0_writable_tx = {
        "slot": 300_000_180,
        "blockTime": V2_VERIFIED_AT_SECS + 60,
        "version": 0,
        "transaction": [base64.b64encode(v0_wire).decode("ascii"), "base64"],
        "meta": {
            "err": None,
            "logMessages": v0_logs,
            "loadedAddresses": {"writable": [V2_TASK_PDA], "readonly": [eve_pda_same_id]},
        },
    }
    rpc_v0_rw = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_INTERVENING_SIG: v0_writable_tx,
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=[{"signature": V2_INTERVENING_SIG, "slot": 300_000_180, "err": None}],
    )
    res_v0_rw = verify_v2(att, SHILLBOT_PROTOCOL, rpc_v0_rw)
    assert res_v0_rw["valid"] is False and res_v0_rw["failure_reason"] == "pda_lifecycle_discontinuous"

    # 4. Bounded pagination cap still fails closed when > 20 pages (2,000 sigs) or custom max_continuity_pages!
    many_sigs = []
    for i in range(2005):
        raw = bytearray(64)
        raw[0] = 0x50
        raw[1] = (i >> 8) & 0xFF
        raw[2] = i & 0xFF
        many_sigs.append(
            {
                "signature": base58.b58encode(bytes(raw)).decode("ascii"),
                "slot": 300_000_110 + i,
                "err": {"InstructionError": [0, "Custom"]},
            }
        )
    rpc_overflow = _make_mock_rpc(
        txs={
            V2_VERIFY_SIG: _make_verify_tx(m2_work_submitted=True),
            V2_FINALIZE_SIG: _make_finalize_tx(),
        },
        signatures=many_sigs,
    )
    res_ov_default = verify_v2(att, SHILLBOT_PROTOCOL, rpc_overflow)
    assert res_ov_default["valid"] is False and res_ov_default["failure_reason"] == "pda_lifecycle_discontinuous"

    res_ov_custom = verify_v2(att, SHILLBOT_PROTOCOL, rpc_overflow, max_continuity_pages=5)
    assert res_ov_custom["valid"] is False and res_ov_custom["failure_reason"] == "pda_lifecycle_discontinuous"


def test_isa_sdk_4_and_5_shared_vow_v2_adversarial_vectors():
    """ISA-SDK-4 & ISA-SDK-5: Execute EVERY shared vow_v2_adversarial_vector in policies/vow-wire-adversarial-vectors.json."""
    vectors_path = (
        Path(__file__).resolve().parents[3]
        / "policies"
        / "vow-wire-adversarial-vectors.json"
    )
    doc = json.loads(vectors_path.read_text(encoding="utf-8"))
    v2_vectors = doc["vow_v2_adversarial_vectors"]
    assert len(v2_vectors) >= 20
    vec_ids = {v["id"] for v in v2_vectors}
    for expected_id in (
        "disc4_a_leading_precompiles_on_valid_finalize",
        "disc4_b1_precompile_bundled_submit_work_cross_task_misbinding",
        "disc4_b2_precompile_bundled_finalize_task_cross_task_misbinding",
        "disc4_c_precompile_history_poison_dos_no_false_rejection",
        "disc4_d_missing_invoke_log_non_precompile_rejected",
    ):
        assert expected_id in vec_ids

    for vec in v2_vectors:
        att = vec["attestation"]
        rpc_spec = vec["rpc"]
        genesis_hash = rpc_spec["genesis_hash"]
        acct_spec = rpc_spec.get("account_info")
        txs = rpc_spec.get("txs") or {}
        settlement = att.get("settlement") or {}
        verify_sig = settlement.get("verify_tx_signature")
        finalize_sig = settlement.get("finalize_tx_signature")

        class _VectorRpc:
            def __call__(self, addr: str):
                if acct_spec is not None and addr == att["account"]:
                    return (acct_spec["owner"], base64.b64decode(acct_spec["data_base64"]))
                return None

            def get_genesis_hash(self):
                return genesis_hash

        rpc = _VectorRpc()
        if not rpc_spec.get("omit_get_transaction", False):
            rpc.get_transaction = lambda sig, commitment="finalized", _txs=txs: _txs.get(sig)

            def _get_sigs(
                addr: str,
                before: Optional[str] = None,
                until: Optional[str] = None,
                limit: int = 100,
                commitment: str = "finalized",
                _spec=rpc_spec,
                _v_sig=verify_sig,
                _f_sig=finalize_sig,
            ):
                if before == _f_sig:
                    return list(
                        _spec.get("signatures_between_verify_and_finalize")
                        or _spec.get("signatures")
                        or []
                    )
                if before == _v_sig:
                    return list(_spec.get("signatures_between_create_and_verify") or [])
                return []

            rpc.get_signatures_for_address = _get_sigs

        verdict = verify_vow(att, SHILLBOT_PROTOCOL, rpc)
        assert verdict["valid"] is vec["expected_valid"], (vec["id"], verdict)
        if vec["expected_valid"]:
            if "expected_mode" in vec:
                assert verdict["mode"] == vec["expected_mode"], vec["id"]
        else:
            assert verdict["failure_reason"] == vec["expected_failure_reason"], (
                vec["id"],
                verdict,
            )
