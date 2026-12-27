"""extension-registry ``Extension`` decoder & VOW verification tests.

Mirrors ``sdk/client/src/vow/extension.test.ts`` and adds regression tests for
``GHSA-vh8h-hh25-fvwc`` (forged unanchored fields / ``--statement`` bypass on
live ``Extension`` PDAs). The primary fixture is a REAL devnet Extension account
(the permanent dogfood extension root CKsZ... -> agent B9H6..., PDA
4gAYnHAChB6PMroRa6Rv7C2MTkf86R2f6qqe6kbWwvSZ), captured verbatim as base64 — so
this decodes and verifies a genuine on-chain record, network-free.
"""

from __future__ import annotations

import base64
import hashlib
import io
import json
import struct
from datetime import datetime, timezone
from typing import Any, Dict

import pytest

from vow_verifier import (
    EXTENSION_ACCOUNT_KIND,
    EXTENSION_CANONICAL_TASK_ID,
    EXTENSION_MIN_BODY_LEN,
    EXTENSION_PROTOCOL,
    EXTENSION_REGISTRY_PROGRAM_ID,
    EXTENSION_ZERO_HASH,
    SHILLBOT_PROGRAM_ID,
    SHILLBOT_PROTOCOL,
    SOLANA_CAIP2_BY_NETWORK,
    ProtocolHandler,
    anchor_discriminator,
    decode_extension,
    derive_extension_pda,
    derive_shillbot_task_pda,
    resolve_extension_type,
    verify_extension_on_chain,
    verify_v1_on_chain,
    verify_v2_offline,
    verify_vow,
)
from vow_verifier import cli as cli_mod

# Real devnet account data (full 106 bytes incl. the 8-byte discriminator).
REAL_DEVNET_EXTENSION_B64 = (
    "jbd+KhftCwWoRiwGfwms/EriH89VTKrVNRnA02kf0yLikuVftJPCQ5azt3iMmNnp+2hG"
    "XMiDkChIC/TXJfvXpZ6D8YT57eObAEBLTAAAAAAAyR4fagAAAAD/AAAAAAAAAAAAAAAA"
    "AAAAAA=="
)
DEVNET_GENESIS = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG"
MAINNET_GENESIS = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"
EXTENDER = "CKsZ7ZMLLUzbHUeu2Vm5mjuB8QQi3vfvqvXFdFxT7xmY"
RECIPIENT = "B9H6dLnZNrYa6Gkho8TsKo7nRKgpuK7SSYBbHNC4qiY2"
REAL_DEVNET_PDA = "4gAYnHAChB6PMroRa6Rv7C2MTkf86R2f6qqe6kbWwvSZ"
REAL_DEVNET_BOND_LAMPORTS = 5_000_000
REAL_DEVNET_CREATED_AT = 1_780_424_393


def _real_account() -> bytes:
    return base64.b64decode(REAL_DEVNET_EXTENSION_B64)


def _canonical_extension_attestation(**overrides: Any) -> Dict[str, Any]:
    created_iso = datetime.fromtimestamp(
        REAL_DEVNET_CREATED_AT, tz=timezone.utc
    ).strftime("%Y-%m-%dT%H:%M:%SZ")
    base: Dict[str, Any] = {
        "version": "vow/v1",
        "network": "devnet",
        "program_id": EXTENSION_REGISTRY_PROGRAM_ID,
        "account": REAL_DEVNET_PDA,
        "account_kind": EXTENSION_ACCOUNT_KIND,
        "task_id": EXTENSION_CANONICAL_TASK_ID,
        "client": EXTENDER,
        "agent": RECIPIENT,
        "state": "active",
        "platform": 0,
        "composite_score": str(REAL_DEVNET_BOND_LAMPORTS),
        "score_max": str(REAL_DEVNET_BOND_LAMPORTS),
        "verified_at": created_iso,
        "verification_hash": EXTENSION_ZERO_HASH,
        "content_hash": EXTENSION_ZERO_HASH,
        "content_id_hash": EXTENSION_ZERO_HASH,
        "oracle_feed": None,
    }
    base.update(overrides)
    return base


def _stub_devnet_rpc(account_data: bytes | None = None, *, call_log: list[str] | None = None):
    raw = _real_account() if account_data is None else account_data

    def fetch(addr: str):
        if call_log is not None:
            call_log.append(f"getAccountInfo:{addr}")
        return (EXTENSION_REGISTRY_PROGRAM_ID, raw)

    def get_genesis_hash() -> str:
        if call_log is not None:
            call_log.append("getGenesisHash")
        return DEVNET_GENESIS

    fetch.get_genesis_hash = get_genesis_hash  # type: ignore[attr-defined]
    return fetch


class _FakeHttpResponse:
    def __init__(self, payload: dict):
        self.status = 200
        self.headers: dict[str, str] = {}
        self._buf = io.BytesIO(json.dumps(payload).encode("utf-8"))

    def read(self, size: int = -1) -> bytes:
        return self._buf.read(size)

    def close(self) -> None:
        return None


def _mock_devnet_cli_rpc(monkeypatch: pytest.MonkeyPatch, account_b64: str = REAL_DEVNET_EXTENSION_B64):
    seen_methods: list[str] = []

    def fake_open(req, timeout=None):
        body = json.loads(req.data.decode("utf-8"))
        method = body.get("method")
        seen_methods.append(str(method))
        if method == "getGenesisHash":
            return _FakeHttpResponse({"jsonrpc": "2.0", "id": 1, "result": DEVNET_GENESIS})
        if method == "getAccountInfo":
            return _FakeHttpResponse(
                {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "value": {
                            "owner": EXTENSION_REGISTRY_PROGRAM_ID,
                            "data": [account_b64, "base64"],
                        }
                    },
                }
            )
        raise AssertionError(f"unexpected RPC method: {method}")

    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", fake_open)
    return seen_methods


def test_decodes_real_devnet_record() -> None:
    account = _real_account()
    assert len(account) == 106  # Extension::SPACE

    # Step 4 parity: the first 8 bytes are the Anchor discriminator.
    assert account[:8] == anchor_discriminator(EXTENSION_ACCOUNT_KIND)

    ext = decode_extension(account[8:], EXTENSION_ACCOUNT_KIND)
    assert ext.extender == EXTENDER
    assert ext.recipient == RECIPIENT
    assert ext.extension_type == 0
    assert resolve_extension_type(ext.extension_type) == "capability_validation"
    assert ext.bond_lamports == REAL_DEVNET_BOND_LAMPORTS
    assert ext.created_at == REAL_DEVNET_CREATED_AT
    assert ext.bump == 255
    assert derive_extension_pda(EXTENDER, RECIPIENT, EXTENSION_REGISTRY_PROGRAM_ID) == REAL_DEVNET_PDA


def test_rejects_wrong_account_kind() -> None:
    with pytest.raises(ValueError, match='only handles account_kind="Extension"'):
        decode_extension(bytes(EXTENSION_MIN_BODY_LEN), "Task")


def test_rejects_short_body() -> None:
    with pytest.raises(ValueError, match="too short"):
        decode_extension(bytes(EXTENSION_MIN_BODY_LEN - 1), EXTENSION_ACCOUNT_KIND)


def test_resolve_extension_type_taxonomy() -> None:
    assert resolve_extension_type(0) == "capability_validation"
    assert resolve_extension_type(1) == "mentorship"
    assert resolve_extension_type(2) == "sponsorship"
    assert resolve_extension_type(3) == "validation"
    assert resolve_extension_type(4) is None


# ---------------------------------------------------------------------------
# GHSA-vh8h-hh25-fvwc regression tests
# ---------------------------------------------------------------------------


def test_ghsa_vh8h_poc_forged_content_hash_with_statement_rejected_in_verify_vow_and_cli(
    monkeypatch: pytest.MonkeyPatch, tmp_path, capsys
) -> None:
    """Reproduces @Drax3041-tech's exact PoC: arbitrary statement + forged content_hash on live Extension PDA."""
    evil_statement = b"theorem forged_claim : False := by sorry\n"
    forged_content_hash = hashlib.sha256(evil_statement).hexdigest()
    forged_att = _canonical_extension_attestation(content_hash=forged_content_hash)

    # 1. verify_vow with statement_bytes MUST fail closed BEFORE any RPC call.
    calls: list[str] = []
    verdict_with_stmt = verify_vow(
        forged_att,
        None,
        _stub_devnet_rpc(call_log=calls),
        expected_network="devnet",
        statement_bytes=evil_statement,
    )
    assert verdict_with_stmt["valid"] is False
    assert verdict_with_stmt["failure_reason"] == "statement_unsupported_for_extension"
    assert calls == []

    # 2. verify_vow WITHOUT statement_bytes MUST STILL reject forged content_hash.
    verdict_no_stmt = verify_vow(
        forged_att,
        None,
        _stub_devnet_rpc(),
        expected_network="devnet",
    )
    assert verdict_no_stmt["valid"] is False
    assert verdict_no_stmt["failure_reason"] == "field_mismatch:content_hash"

    # 3. CLI `vow-verify --network devnet --statement <evil_file>` MUST exit non-zero (1).
    att_file = tmp_path / "forged_ext.json"
    stmt_file = tmp_path / "evil_statement.lean"
    att_file.write_text(json.dumps(forged_att), encoding="utf-8")
    stmt_file.write_bytes(evil_statement)

    seen_methods = _mock_devnet_cli_rpc(monkeypatch)
    monkeypatch.setattr(
        "sys.argv",
        ["vow-verify", str(att_file), "--network", "devnet", "--statement", str(stmt_file)],
    )
    rc_stmt = cli_mod.main()
    assert rc_stmt == 1
    out_stmt = json.loads(capsys.readouterr().out)
    assert out_stmt["valid"] is False
    assert out_stmt["failure_reason"] == "statement_unsupported_for_extension"
    assert seen_methods == []

    # 4. CLI WITHOUT --statement MUST ALSO exit 1 with field_mismatch:content_hash.
    monkeypatch.setattr(
        "sys.argv",
        ["vow-verify", str(att_file), "--network", "devnet"],
    )
    rc_no_stmt = cli_mod.main()
    assert rc_no_stmt == 1
    out_no_stmt = json.loads(capsys.readouterr().out)
    assert out_no_stmt["valid"] is False
    assert out_no_stmt["failure_reason"] == "field_mismatch:content_hash"


def test_ghsa_vh8h_canonical_extension_rejects_statement_and_artifact_flags(
    monkeypatch: pytest.MonkeyPatch, tmp_path, capsys
) -> None:
    """Even a canonical Extension attestation MUST fail closed on --statement and --artifact."""
    canonical = _canonical_extension_attestation()
    calls: list[str] = []
    rpc = _stub_devnet_rpc(call_log=calls)

    for proto in (None, EXTENSION_PROTOCOL, SHILLBOT_PROTOCOL):
        v_stmt = verify_vow(
            canonical,
            proto,
            rpc,
            expected_network="devnet",
            statement_bytes=b"some statement",
        )
        assert v_stmt["valid"] is False
        assert v_stmt["failure_reason"] == "statement_unsupported_for_extension"

        v_art = verify_vow(
            canonical,
            proto,
            rpc,
            expected_network="devnet",
            artifact_bytes=b"some artifact",
        )
        assert v_art["valid"] is False
        assert v_art["failure_reason"] == "artifact_unsupported_for_extension"
    assert calls == []

    # CLI end-to-end with canonical Extension + --statement / --artifact
    att_file = tmp_path / "canonical_ext.json"
    stmt_file = tmp_path / "stmt.txt"
    art_file = tmp_path / "art.bin"
    att_file.write_text(json.dumps(canonical), encoding="utf-8")
    stmt_file.write_bytes(b"statement")
    art_file.write_bytes(b"artifact")
    seen = _mock_devnet_cli_rpc(monkeypatch)

    monkeypatch.setattr(
        "sys.argv",
        ["vow-verify", str(att_file), "--network", "devnet", "--statement", str(stmt_file)],
    )
    assert cli_mod.main() == 1
    out = json.loads(capsys.readouterr().out)
    assert out["valid"] is False
    assert out["failure_reason"] == "statement_unsupported_for_extension"

    monkeypatch.setattr(
        "sys.argv",
        ["vow-verify", str(att_file), "--network", "devnet", "--artifact", str(art_file)],
    )
    assert cli_mod.main() == 1
    out = json.loads(capsys.readouterr().out)
    assert out["valid"] is False
    assert out["failure_reason"] == "artifact_unsupported_for_extension"
    assert seen == []


@pytest.mark.parametrize(
    "field,forged_value,expected_vow_reason,expected_direct_reason",
    [
        ("task_id", "1", "field_mismatch:task_id", "field_mismatch:task_id"),
        ("task_id", "42", "field_mismatch:task_id", "field_mismatch:task_id"),
        ("verification_hash", "a" * 64, "field_mismatch:verification_hash", "field_mismatch:verification_hash"),
        ("verification_hash", "0" * 63 + "1", "field_mismatch:verification_hash", "field_mismatch:verification_hash"),
        ("content_hash", "b" * 64, "field_mismatch:content_hash", "field_mismatch:content_hash"),
        ("content_hash", "0" * 63 + "f", "field_mismatch:content_hash", "field_mismatch:content_hash"),
        ("content_id_hash", "c" * 64, "field_mismatch:content_id_hash", "field_mismatch:content_id_hash"),
        ("content_id_hash", "0" * 63 + "1", "field_mismatch:content_id_hash", "field_mismatch:content_id_hash"),
        ("oracle_feed", "11111111111111111111111111111115", "field_mismatch:oracle_feed", "field_mismatch:oracle_feed"),
        ("score_max", "5000001", "field_mismatch:score_max", "field_mismatch:score_max"),
        ("score_max", "999999999", "field_mismatch:score_max", "field_mismatch:score_max"),
        ("score_max", "18446744073709551615", "field_mismatch:score_max", "field_mismatch:score_max"),
        ("score_max", "1000000", "score_above_max", "field_mismatch:score_max"),
    ],
)
def test_ghsa_vh8h_forged_unanchored_fields_rejected(
    field: str,
    forged_value: Any,
    expected_vow_reason: str,
    expected_direct_reason: str,
) -> None:
    att = _canonical_extension_attestation(**{field: forged_value})
    rpc = _stub_devnet_rpc()

    verdict = verify_vow(att, None, rpc, expected_network="devnet")
    assert verdict["valid"] is False
    assert verdict["failure_reason"] == expected_vow_reason

    direct = verify_extension_on_chain(att, rpc, expected_network="devnet")
    assert direct == expected_direct_reason


def test_ghsa_vh8h_expected_score_max_enforced_on_extension() -> None:
    rpc = _stub_devnet_rpc()
    canonical = _canonical_extension_attestation()

    # Mismatched expected_score_max (e.g. Shillbot default 1_000_000 or 0) MUST fail.
    for bad_expected in (0, 1_000_000, 5_000_001, True):
        v = verify_vow(
            canonical,
            None,
            rpc,
            expected_score_max=bad_expected,  # type: ignore[arg-type]
            expected_network="devnet",
        )
        assert v["valid"] is False
        assert v["failure_reason"] == "field_mismatch:score_max"

        direct = verify_v1_on_chain(
            canonical,
            EXTENSION_PROTOCOL,
            rpc,
            expected_score_max=bad_expected,  # type: ignore[arg-type]
            expected_network="devnet",
        )
        assert direct == "field_mismatch:score_max"

    # Even if attacker matches att["score_max"] to caller's expected_score_max,
    # it MUST STILL fail if it disagrees with on-chain bond_lamports (5_000_000).
    forged_match = _canonical_extension_attestation(score_max="9999999")
    v_forged = verify_vow(
        forged_match,
        None,
        rpc,
        expected_score_max=9_999_999,
        expected_network="devnet",
    )
    assert v_forged["valid"] is False
    assert v_forged["failure_reason"] == "field_mismatch:score_max"

    # Custom ProtocolHandler pinning a mismatched score_max MUST fail.
    pinned_proto = ProtocolHandler(
        decode=EXTENSION_PROTOCOL.decode,
        resolve_state=EXTENSION_PROTOCOL.resolve_state,
        valid_states=EXTENSION_PROTOCOL.valid_states,
        program_id=EXTENSION_REGISTRY_PROGRAM_ID,
        score_max=1_000_000,
    )
    v_proto = verify_vow(canonical, pinned_proto, rpc, expected_network="devnet")
    assert v_proto["valid"] is False
    assert v_proto["failure_reason"] == "field_mismatch:score_max"

    # Matching expected_score_max == on-chain bond_lamports (5_000_000) succeeds.
    v_ok = verify_vow(
        canonical,
        None,
        rpc,
        expected_score_max=REAL_DEVNET_BOND_LAMPORTS,
        expected_network="devnet",
    )
    assert v_ok["valid"] is True


def test_ghsa_vh8h_direct_verify_extension_on_chain_rejects_wrong_account_kind_and_uppercase_hex() -> None:
    rpc = _stub_devnet_rpc()
    assert (
        verify_extension_on_chain(
            _canonical_extension_attestation(account_kind="Task"),
            rpc,
            expected_network="devnet",
        )
        == "schema_invalid:account_kind"
    )
    assert (
        verify_extension_on_chain(
            _canonical_extension_attestation(content_hash="A" * 64),
            rpc,
            expected_network="devnet",
        )
        == "field_mismatch:content_hash"
    )
    assert (
        verify_extension_on_chain(
            _canonical_extension_attestation(task_id="00"),
            rpc,
            expected_network="devnet",
        )
        == "field_mismatch:task_id"
    )


def test_ghsa_vh8h_vow_v2_rejects_extension_account_kind_and_protocol() -> None:
    """vow/v2 MUST fail closed on account_kind='Extension' or protocol=EXTENSION_PROTOCOL."""
    import base58

    def _sig(seed: int) -> str:
        b = bytearray(64)
        b[0] = seed
        b[63] = seed ^ 0x5A
        return base58.b58encode(bytes(b)).decode("ascii")

    task_pda = derive_shillbot_task_pda(42, EXTENDER, SHILLBOT_PROGRAM_ID)
    base_v2: Dict[str, Any] = {
        "version": "vow/v2",
        "chain": SOLANA_CAIP2_BY_NETWORK["mainnet"],
        "network": "mainnet",
        "program_id": SHILLBOT_PROGRAM_ID,
        "account": task_pda,
        "account_kind": EXTENSION_ACCOUNT_KIND,
        "task_id": "42",
        "client": EXTENDER,
        "agent": RECIPIENT,
        "state": "finalized",
        "platform": 0,
        "verification_kind": 0,
        "policy_id": None,
        "statement_commitment": None,
        "artifact_hash": None,
        "composite_score": "850000",
        "score_max": "1000000",
        "verified_at": "2026-05-02T12:00:00Z",
        "verification_hash": "a" * 64,
        "content_hash": "b" * 64,
        "content_id_hash": "c" * 64,
        "oracle_feed": None,
        "attester": None,
        "settlement": {
            "state": "finalized",
            "verify_tx_signature": _sig(0x11),
            "finalize_tx_signature": _sig(0x22),
        },
    }

    calls: list[str] = []
    rpc = _stub_devnet_rpc(call_log=calls)

    # 1. tx_finalized vow/v2 with account_kind="Extension"
    offline = verify_v2_offline(base_v2, SHILLBOT_PROTOCOL, expected_network="mainnet")
    assert offline["ok"] is False
    assert offline["reason"] == "schema_invalid:account_kind"

    v = verify_vow(
        base_v2,
        None,
        rpc,
        expected_network="mainnet",
        statement_bytes=b"forged",
    )
    assert v["valid"] is False
    assert v["failure_reason"] == "schema_invalid:account_kind"

    # 2. live_pda vow/v2 with account_kind="Extension" & EXTENSION_REGISTRY_PROGRAM_ID
    ext_v2 = dict(
        base_v2,
        program_id=EXTENSION_REGISTRY_PROGRAM_ID,
        account=REAL_DEVNET_PDA,
        state="verified",
        settlement={"state": "verified"},
    )
    for proto in (None, EXTENSION_PROTOCOL):
        v_live = verify_vow(ext_v2, proto, rpc, expected_network="mainnet")
        assert v_live["valid"] is False
        assert v_live["failure_reason"] == "schema_invalid:account_kind"

    # 3. Spoofed non-Task account_kind on Shillbot vow/v2 finalized receipt MUST fail closed.
    spoofed_kind = dict(base_v2, account_kind="FakeKind")
    offline_spoof = verify_v2_offline(spoofed_kind, SHILLBOT_PROTOCOL, expected_network="mainnet")
    assert offline_spoof["ok"] is False
    assert offline_spoof["reason"] == "schema_invalid:account_kind"

    assert calls == []


def test_ghsa_vh8h_canonical_extension_still_passes_verify_vow_and_cli(
    monkeypatch: pytest.MonkeyPatch, tmp_path, capsys
) -> None:
    """Legitimate canonical Extension attestation (without --statement) MUST still pass."""
    canonical = _canonical_extension_attestation()

    verdict = verify_vow(canonical, None, _stub_devnet_rpc(), expected_network="devnet")
    assert verdict["valid"] is True
    assert verdict["mode"] == "live_pda"

    att_file = tmp_path / "canonical_ext.json"
    att_file.write_text(json.dumps(canonical), encoding="utf-8")
    _mock_devnet_cli_rpc(monkeypatch)
    monkeypatch.setattr("sys.argv", ["vow-verify", str(att_file), "--network", "devnet"])
    assert cli_mod.main() == 0
    out = json.loads(capsys.readouterr().out)
    assert out["valid"] is True


def test_unbonding_extension_fails_closed() -> None:
    """An Extension with non-zero unbond_requested_at MUST fail verification."""
    unbonding = bytearray(_real_account())
    # Body starts at byte 8; unbond_requested_at is at body offset 82 => raw offset 90.
    struct.pack_into("<q", unbonding, 90, 1_780_500_000)
    rpc = _stub_devnet_rpc(bytes(unbonding))

    v_active = verify_vow(
        _canonical_extension_attestation(state="active"),
        None,
        rpc,
        expected_network="devnet",
    )
    assert v_active["valid"] is False
    assert v_active["failure_reason"] == "field_mismatch:state"

    v_unbonding = verify_vow(
        _canonical_extension_attestation(state="unbonding"),
        None,
        rpc,
        expected_network="devnet",
    )
    assert v_unbonding["valid"] is False
    assert v_unbonding["failure_reason"] == "state_invalid"
