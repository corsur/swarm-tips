"""Flow tests for the CLI's Solana RPC fetcher (mocked I/O, no network).

The fetcher is the CLI's one I/O orchestrator (HTTP POST -> status check ->
JSON decode -> base64 decode); these cover its happy path and each error
path, including the JSON-RPC-error-as-HTTP-200 shape that must abort the
verification rather than read as "account doesn't exist".
"""

from __future__ import annotations

import base64

import pytest

from vow_verifier.cli import make_solana_rpc_fetcher


class _FakeResponse:
    def __init__(self, payload, status=200, *, raw_bytes: bytes | None = None, headers: dict | None = None):
        import json as _json

        self._payload = payload
        self.status_code = status
        self.headers = dict(headers or {})
        self._raw = raw_bytes if raw_bytes is not None else _json.dumps(payload).encode("utf-8")
        self.closed = False

    def raise_for_status(self):
        if self.status_code >= 400:
            raise RuntimeError(f"HTTP {self.status_code}")

    def iter_content(self, chunk_size=65536):
        for i in range(0, len(self._raw), chunk_size):
            yield self._raw[i : i + chunk_size]

    def close(self):
        self.closed = True

    def json(self):
        return self._payload


def _post_returning(payload, status=200, *, raw_bytes: bytes | None = None, headers: dict | None = None, seen_kwargs: list | None = None):
    def post(url, json=None, timeout=None, allow_redirects=None, stream=None):  # noqa: A002
        if seen_kwargs is not None:
            seen_kwargs.append({"url": url, "allow_redirects": allow_redirects, "stream": stream})
        assert allow_redirects is False, "RPC POST must disable HTTP redirects (MED-21)"
        return _FakeResponse(payload, status, raw_bytes=raw_bytes, headers=headers)

    return post


def test_fetch_happy_path_decodes_owner_and_data(monkeypatch):
    data = b"\x01\x02\x03hello"
    payload = {
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "value": {
                "owner": "own3rB58",
                "data": [base64.b64encode(data).decode(), "base64"],
            }
        },
    }
    seen = []
    monkeypatch.setattr("vow_verifier.cli.requests.post", _post_returning(payload, seen_kwargs=seen))
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    assert fetch("acct") == ("own3rB58", data)
    assert seen and seen[0]["allow_redirects"] is False and seen[0]["stream"] is True


def test_fetch_missing_account_returns_none(monkeypatch):
    payload = {"jsonrpc": "2.0", "id": 1, "result": {"value": None}}
    monkeypatch.setattr("vow_verifier.cli.requests.post", _post_returning(payload))
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    assert fetch("acct") is None


def test_fetch_jsonrpc_error_raises_not_none(monkeypatch):
    # HTTP 200 with an `error` object and no `result` — must raise, never
    # masquerade as a missing account.
    payload = {
        "jsonrpc": "2.0",
        "id": 1,
        "error": {"code": -32005, "message": "node is behind"},
    }
    monkeypatch.setattr("vow_verifier.cli.requests.post", _post_returning(payload))
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    with pytest.raises(RuntimeError, match="RPC error"):
        fetch("acct")


def test_fetch_http_error_raises(monkeypatch):
    monkeypatch.setattr(
        "vow_verifier.cli.requests.post", _post_returning({}, status=503)
    )
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    with pytest.raises(RuntimeError, match="HTTP 503"):
        fetch("acct")


def test_p2_26_fetcher_exposes_get_genesis_hash_and_cli_pins_mainnet_by_default(
    monkeypatch, tmp_path, capsys
):
    import json
    from vow_verifier.cli import main

    mainnet_hash = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"
    monkeypatch.setattr(
        "vow_verifier.cli.requests.post",
        _post_returning({"jsonrpc": "2.0", "id": 1, "result": mainnet_hash}),
    )
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    assert fetch.get_genesis_hash() == mainnet_hash

    # CLI without --network MUST refuse a devnet attestation with network_mismatch
    # and MUST NOT switch RPC to devnet!
    seen_urls = []

    def fail_if_called(url, json=None, timeout=None, allow_redirects=None, stream=None):  # noqa: A002
        seen_urls.append(url)
        raise AssertionError(f"should not call RPC on network mismatch: {url}")

    monkeypatch.setattr("vow_verifier.cli.requests.post", fail_if_called)

    att_file = tmp_path / "devnet.json"
    att_file.write_text(
        json.dumps(
            {
                "version": "vow/v1",
                "network": "devnet",
                "program_id": "2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi",
                "account": "11111111111111111111111111111112",
                "account_kind": "Task",
                "task_id": "42",
                "client": "11111111111111111111111111111113",
                "agent": "11111111111111111111111111111114",
                "state": "verified",
                "platform": 0,
                "composite_score": "850000",
                "score_max": "1000000",
                "verified_at": "2026-05-02T12:00:00Z",
                "verification_hash": "a" * 64,
                "content_hash": "b" * 64,
                "content_id_hash": "c" * 64,
                "oracle_feed": "11111111111111111111111111111115",
            }
        ),
        encoding="utf-8",
    )

    monkeypatch.setattr("sys.argv", ["vow-verify", str(att_file)])
    exit_code = main()
    assert exit_code == 1
    out = json.loads(capsys.readouterr().out)
    assert out["valid"] is False
    assert out["failure_reason"] == "network_mismatch"
    assert "mainnet" in out["rpc_endpoint"]
    assert seen_urls == []


def test_med_21_rejects_http_redirect_and_oversized_rpc_response(monkeypatch):
    # 1. 302 redirect MUST be rejected (not followed)
    monkeypatch.setattr(
        "vow_verifier.cli.requests.post",
        _post_returning({}, status=302, headers={"Location": "http://169.254.169.254/latest/meta-data/"}),
    )
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    with pytest.raises(RuntimeError, match="redirect"):
        fetch("acct")

    # 2. Oversized Content-Length header rejected before streaming
    monkeypatch.setattr(
        "vow_verifier.cli.requests.post",
        _post_returning({}, status=200, headers={"Content-Length": str(20 * 1024 * 1024)}),
    )
    with pytest.raises(RuntimeError, match="exceeds .* byte limit"):
        fetch("acct")

    # 3. Oversized streamed body rejected even without Content-Length header
    monkeypatch.setattr(
        "vow_verifier.cli.requests.post",
        _post_returning({}, status=200, raw_bytes=b"x" * (16 * 1024 * 1024 + 1)),
    )
    with pytest.raises(RuntimeError, match="exceeds .* byte limit"):
        fetch("acct")


def test_med_21_malformed_non_null_account_value_raises_instead_of_account_closed(
    monkeypatch, tmp_path, capsys
):
    import json
    from vow_verifier.cli import main

    bad_payloads = [
        {"jsonrpc": "2.0", "id": 1, "result": {"value": "unexpected-string"}},
        {"jsonrpc": "2.0", "id": 1, "result": {"value": {"owner": "", "data": ["AA==", "base64"]}}},
        {"jsonrpc": "2.0", "id": 1, "result": {"value": {"owner": "own3r", "data": ["AA==", "base58"]}}},
        {"jsonrpc": "2.0", "id": 1, "result": {"value": {"owner": "own3r", "data": ["!!!not-b64!!!", "base64"]}}},
        {"jsonrpc": "2.0", "id": 1, "result": "not-a-dict"},
    ]
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    for payload in bad_payloads:
        monkeypatch.setattr("vow_verifier.cli.requests.post", _post_returning(payload))
        with pytest.raises(RuntimeError):
            fetch("acct")

    # End-to-end CLI MUST exit 2 (RPC error), NEVER exit 1 (account_closed)!
    mainnet_hash = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"

    def post_malformed_account(url, json=None, timeout=None, allow_redirects=None, stream=None):  # noqa: A002
        assert allow_redirects is False
        if json and json.get("method") == "getGenesisHash":
            return _FakeResponse({"jsonrpc": "2.0", "id": 1, "result": mainnet_hash})
        return _FakeResponse(
            {"jsonrpc": "2.0", "id": 1, "result": {"value": {"owner": "own3r", "data": ["AA==", "base58"]}}}
        )

    monkeypatch.setattr("vow_verifier.cli.requests.post", post_malformed_account)
    att_file = tmp_path / "mainnet.json"
    att_file.write_text(
        json.dumps(
            {
                "version": "vow/v1",
                "network": "mainnet",
                "program_id": "2tR37nqMpwdV4DVUHjzUmL1rH2DtkA8zrRA4EAhT7KMi",
                "account": "11111111111111111111111111111112",
                "account_kind": "Task",
                "task_id": "42",
                "client": "11111111111111111111111111111113",
                "agent": "11111111111111111111111111111114",
                "state": "verified",
                "platform": 0,
                "composite_score": "850000",
                "score_max": "1000000",
                "verified_at": "2026-05-02T12:00:00Z",
                "verification_hash": "a" * 64,
                "content_hash": "b" * 64,
                "content_id_hash": "c" * 64,
                "oracle_feed": "11111111111111111111111111111115",
            }
        ),
        encoding="utf-8",
    )
    monkeypatch.setattr("sys.argv", ["vow-verify", str(att_file)])
    assert main() == 2
    assert "account_closed" not in capsys.readouterr().out


