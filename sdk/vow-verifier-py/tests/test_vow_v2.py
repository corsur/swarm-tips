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
    anchor_discriminator,
    anchor_instruction_discriminator,
    check_schema,
    check_schema_v2,
    compute_attestation_cert_digest,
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
    err: Any = None,
    version: str = "legacy",
) -> Dict[str, Any]:
    wire = _serialize_wire_tx(payer, instructions, version=version)
    return {
        "slot": slot,
        "blockTime": block_time,
        "version": 0 if version == "v0" else "legacy",
        "transaction": [base64.b64encode(wire).decode("ascii"), "base64"],
        "meta": {
            "err": err,
            "logMessages": list(log_messages),
            "loadedAddresses": {"writable": [], "readonly": []},
        },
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
    logs: List[str] = []
    if m2_work_submitted:
        logs.extend(
            _prog_frame(
                SHILLBOT_PROGRAM_ID,
                [_encode_work_submitted_ev(V2_TASK_ID, V2_AGENT, V2_CONTENT_ID_SHA)],
            )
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
        instructions=[
            {
                "programId": SHILLBOT_PROGRAM_ID,
                "keys": [
                    {"pubkey": V2_TASK_PDA, "isSigner": False, "isWritable": True},
                    {"pubkey": V2_GLOBAL_STATE_PDA, "isSigner": False, "isWritable": False},
                    {"pubkey": V2_ATTESTER, "isSigner": attester_signer, "isWritable": False},
                ],
                "data": _encode_verify_ix(kind, score, vhash),
            }
        ],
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

    # 3. vk=0 forbids non-null policy_id / statement_commitment / artifact_hash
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
    )
    assert check_schema_v2(vk0_att) is None
    assert check_schema_v2({**vk0_att, "policy_id": LEAN_POLICY_V8_ID}) == "schema_invalid:policy_id"
    assert check_schema_v2({**vk0_att, "statement_commitment": V2_STATEMENT_SHA}) == "schema_invalid:statement_commitment"
    assert check_schema_v2({**vk0_att, "artifact_hash": V2_ARTIFACT_SHA}) == "schema_invalid:artifact_hash"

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
