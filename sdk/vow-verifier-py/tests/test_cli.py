"""Flow tests for the CLI's Solana RPC fetcher (mocked I/O + localhost HTTP server).

The fetcher is the CLI's one I/O orchestrator (HTTP POST -> status check ->
JSON decode -> base64 decode); these cover its happy path and each error
path, including the JSON-RPC-error-as-HTTP-200 shape that must abort the
verification rather than read as "account doesn't exist", plus real
urllib.request _NoRedirectHandler and >16 MiB streaming byte-cap enforcement.
"""

from __future__ import annotations

import base64
import http.server
import io
import json
import threading
import urllib.error
from pathlib import Path

import pytest

from vow_verifier import cli as cli_mod
from vow_verifier.cli import MAX_RPC_RESPONSE_BYTES, _NoRedirectHandler, make_solana_rpc_fetcher


class _FakeResponse:
    def __init__(self, payload, status=200, *, raw_bytes: bytes | None = None, headers: dict | None = None):
        self._payload = payload
        self.status = status
        self.headers = dict(headers or {})
        self._raw = raw_bytes if raw_bytes is not None else json.dumps(payload).encode("utf-8")
        self._buf = io.BytesIO(self._raw)
        self.closed = False

    def read(self, size: int = -1) -> bytes:
        return self._buf.read(size)

    def close(self):
        self.closed = True


def _open_returning(
    payload,
    status=200,
    *,
    raw_bytes: bytes | None = None,
    headers: dict | None = None,
    seen_requests: list | None = None,
):
    def fake_open(req, timeout=None):
        if seen_requests is not None:
            seen_requests.append(
                {
                    "url": req.full_url,
                    "method": req.get_method(),
                    "timeout": timeout,
                    "body": json.loads(req.data.decode("utf-8")) if req.data else None,
                }
            )
        if status >= 400:
            raise urllib.error.HTTPError(
                req.full_url, status, f"HTTP {status}", hdrs=headers or {}, fp=None
            )
        return _FakeResponse(payload, status, raw_bytes=raw_bytes, headers=headers)

    return fake_open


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
    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", _open_returning(payload, seen_requests=seen))
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    assert fetch("acct") == ("own3rB58", data)
    assert seen and seen[0]["method"] == "POST" and seen[0]["timeout"] == 15


def test_fetch_missing_account_returns_none(monkeypatch):
    payload = {"jsonrpc": "2.0", "id": 1, "result": {"value": None}}
    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", _open_returning(payload))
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
    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", _open_returning(payload))
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    with pytest.raises(RuntimeError, match="RPC error"):
        fetch("acct")


def test_fetch_http_error_raises(monkeypatch):
    monkeypatch.setattr(
        cli_mod._RPC_OPENER, "open", _open_returning({}, status=503)
    )
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    with pytest.raises(RuntimeError, match="HTTP 503"):
        fetch("acct")


def test_p2_26_fetcher_exposes_get_genesis_hash_and_cli_pins_mainnet_by_default(
    monkeypatch, tmp_path, capsys
):
    from vow_verifier.cli import main

    mainnet_hash = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"
    monkeypatch.setattr(
        cli_mod._RPC_OPENER,
        "open",
        _open_returning({"jsonrpc": "2.0", "id": 1, "result": mainnet_hash}),
    )
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    assert fetch.get_genesis_hash() == mainnet_hash

    # CLI without --network MUST refuse a devnet attestation with network_mismatch
    # and MUST NOT switch RPC to devnet!
    seen_urls = []

    def fail_if_called(req, timeout=None):
        seen_urls.append(req.full_url)
        raise AssertionError(f"should not call RPC on network mismatch: {req.full_url}")

    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", fail_if_called)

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
        cli_mod._RPC_OPENER,
        "open",
        _open_returning({}, status=302, headers={"Location": "http://169.254.169.254/latest/meta-data/"}),
    )
    fetch = make_solana_rpc_fetcher("http://rpc.test")
    with pytest.raises(RuntimeError, match="redirect"):
        fetch("acct")

    # 2. Oversized Content-Length header rejected before streaming
    monkeypatch.setattr(
        cli_mod._RPC_OPENER,
        "open",
        _open_returning({}, status=200, headers={"Content-Length": str(20 * 1024 * 1024)}),
    )
    with pytest.raises(RuntimeError, match="exceeds .* byte limit"):
        fetch("acct")

    # 3. Oversized streamed body rejected even without Content-Length header
    monkeypatch.setattr(
        cli_mod._RPC_OPENER,
        "open",
        _open_returning({}, status=200, raw_bytes=b"x" * (MAX_RPC_RESPONSE_BYTES + 1)),
    )
    with pytest.raises(RuntimeError, match="exceeds .* byte limit"):
        fetch("acct")

    # 4. Non-HTTP(S) schemes (e.g. file://) rejected before opening
    with pytest.raises(RuntimeError, match="must use http:// or https://"):
        make_solana_rpc_fetcher("file:///etc/passwd")("acct")


def test_urllib_real_server_rejects_redirects_and_oversized_over_16mib():
    """End-to-end test against a real local HTTP server proving _NoRedirectHandler & 16 MiB cap."""
    target_hits: list[str] = []

    class _Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, format, *args):  # noqa: A002
            return

        def do_GET(self):
            target_hits.append(f"GET {self.path}")
            self.send_response(200)
            self.end_headers()
            self.wfile.write(b"should never be reached")

        def do_POST(self):
            cl = int(self.headers.get("Content-Length", "0"))
            if cl:
                self.rfile.read(cl)

            if self.path.startswith("/redirect/"):
                code = int(self.path.rsplit("/", 1)[-1])
                self.send_response(code)
                self.send_header("Location", f"http://127.0.0.1:{self.server.server_port}/secret")
                self.send_header("Content-Length", "0")
                self.end_headers()
                return

            if self.path == "/oversized-header":
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(MAX_RPC_RESPONSE_BYTES + 1024))
                self.end_headers()
                return

            if self.path == "/oversized-stream":
                # HTTP/1.0 close-delimited stream (no Content-Length) exceeding 16 MiB.
                self.protocol_version = "HTTP/1.0"
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                chunk = b"a" * (256 * 1024)
                sent = 0
                try:
                    while sent <= MAX_RPC_RESPONSE_BYTES + 65_536:
                        self.wfile.write(chunk)
                        self.wfile.flush()
                        sent += len(chunk)
                except (BrokenPipeError, ConnectionResetError):
                    pass
                return

            if self.path == "/secret":
                target_hits.append("POST /secret")
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b"{}")
                return

            body = json.dumps({"jsonrpc": "2.0", "id": 1, "result": {"value": None}}).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
    port = server.server_port
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        # Sanity check: normal POST succeeds and _NoRedirectHandler is installed
        assert any(isinstance(h, _NoRedirectHandler) for h in cli_mod._RPC_OPENER.handlers)
        assert make_solana_rpc_fetcher(f"http://127.0.0.1:{port}/ok")("acct") is None

        # All standard HTTP redirect status codes MUST be refused without contacting /secret
        for code in (301, 302, 303, 307, 308):
            with pytest.raises(RuntimeError, match=rf"HTTP {code} redirect \(disallowed\)"):
                make_solana_rpc_fetcher(f"http://127.0.0.1:{port}/redirect/{code}")("acct")
        assert target_hits == [], f"redirect target was contacted: {target_hits}"

        # Oversized Content-Length (>16 MiB) MUST be rejected
        with pytest.raises(RuntimeError, match="exceeds .* byte limit"):
            make_solana_rpc_fetcher(f"http://127.0.0.1:{port}/oversized-header")("acct")

        # Oversized streamed body (>16 MiB, no Content-Length) MUST be rejected
        with pytest.raises(RuntimeError, match="exceeds .* byte limit"):
            make_solana_rpc_fetcher(f"http://127.0.0.1:{port}/oversized-stream")("acct")
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=2)


def test_zero_requests_dependency():
    pyproject = Path(__file__).resolve().parents[1] / "pyproject.toml"
    text = pyproject.read_text(encoding="utf-8")
    assert "requests" not in text
    assert not hasattr(cli_mod, "requests")


def test_med_21_malformed_non_null_account_value_raises_instead_of_account_closed(
    monkeypatch, tmp_path, capsys
):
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
        monkeypatch.setattr(cli_mod._RPC_OPENER, "open", _open_returning(payload))
        with pytest.raises(RuntimeError):
            fetch("acct")

    # End-to-end CLI MUST exit 2 (RPC error), NEVER exit 1 (account_closed)!
    mainnet_hash = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"

    def open_malformed_account(req, timeout=None):
        body = json.loads(req.data.decode("utf-8"))
        if body.get("method") == "getGenesisHash":
            return _FakeResponse({"jsonrpc": "2.0", "id": 1, "result": mainnet_hash})
        return _FakeResponse(
            {"jsonrpc": "2.0", "id": 1, "result": {"value": {"owner": "own3r", "data": ["AA==", "base58"]}}}
        )

    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", open_malformed_account)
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


def test_p1_03_retry_after_and_exponential_backoff_on_429_and_5xx(monkeypatch):
    sleeps: list[float] = []
    urls: list[str] = []
    responses = [
        ("err", 429, {"Retry-After": "2"}),
        ("err", 502, {}),
        ("err", 504, {}),
        ("ok", 200, {"jsonrpc": "2.0", "id": 1, "result": "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"}),
    ]
    idx = [0]

    def fake_open(req, timeout=None):
        urls.append(req.full_url)
        kind, status, data = responses[idx[0]]
        idx[0] += 1
        if kind == "err":
            raise urllib.error.HTTPError(req.full_url, status, f"HTTP {status}", hdrs=data, fp=None)
        return _FakeResponse(data, status=status)

    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", fake_open)
    monkeypatch.setattr(cli_mod.time, "sleep", lambda s: sleeps.append(s))
    monkeypatch.setattr(cli_mod.random, "random", lambda: 1.0)

    fetch = make_solana_rpc_fetcher("https://custom-rpc.example")
    assert fetch.get_genesis_hash() == "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"
    assert urls == ["https://custom-rpc.example"] * 4
    # Attempt 0: Retry-After=2.0s; Attempt 1: 0.2 * 2^1 * 1.0 = 0.4s; Attempt 2: 0.2 * 2^2 * 1.0 = 0.8s
    assert sleeps == pytest.approx([2.0, 0.4, 0.8])


def test_p1_03_retry_after_http_date_and_clamp_and_max_4_attempts(monkeypatch):
    from datetime import datetime, timedelta, timezone
    import email.utils

    sleeps: list[float] = []
    future_hdr = email.utils.format_datetime(datetime.now(timezone.utc) + timedelta(seconds=3))
    responses = [
        (429, {"Retry-After": future_hdr}),
        (429, {"Retry-After": "99999"}),
        (503, {}),
        (503, {}),
    ]
    idx = [0]

    def fake_open(req, timeout=None):
        status, hdrs = responses[idx[0]]
        idx[0] += 1
        raise urllib.error.HTTPError(req.full_url, status, f"HTTP {status}", hdrs=hdrs, fp=None)

    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", fake_open)
    monkeypatch.setattr(cli_mod.time, "sleep", lambda s: sleeps.append(s))
    monkeypatch.setattr(cli_mod.random, "random", lambda: 0.0)

    with pytest.raises(RuntimeError, match="HTTP 503"):
        cli_mod._post_rpc_json("https://custom-rpc.example", {"jsonrpc": "2.0", "id": 1, "method": "getGenesisHash"})
    assert idx[0] == 4
    assert len(sleeps) == 3
    assert 0.5 <= sleeps[0] <= 4.0
    assert sleeps[1] == pytest.approx(10.0)
    assert sleeps[2] == pytest.approx(0.4)  # 0.2 * 2^2 * 0.5


def test_p1_03_mainnet_default_429_fails_over_to_publicnode_and_sticks(monkeypatch):
    sleeps: list[float] = []
    urls: list[str] = []
    mainnet_hash = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"

    def fake_open(req, timeout=None):
        urls.append(req.full_url)
        if req.full_url.startswith(cli_mod.DEFAULT_SOLANA_MAINNET_RPC):
            raise urllib.error.HTTPError(
                req.full_url, 429, "Too Many Requests", hdrs={"Retry-After": "5"}, fp=None
            )
        assert req.full_url == cli_mod.FALLBACK_SOLANA_MAINNET_RPC
        return _FakeResponse({"jsonrpc": "2.0", "id": 1, "result": mainnet_hash})

    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", fake_open)
    monkeypatch.setattr(cli_mod.time, "sleep", lambda s: sleeps.append(s))

    fetch = make_solana_rpc_fetcher(f"{cli_mod.DEFAULT_SOLANA_MAINNET_RPC}/")
    assert fetch.get_genesis_hash() == mainnet_hash
    # Subsequent call sticks to publicnode directly without re-hitting rate-limited primary
    assert fetch.get_genesis_hash() == mainnet_hash
    assert urls == [
        f"{cli_mod.DEFAULT_SOLANA_MAINNET_RPC}/",
        cli_mod.FALLBACK_SOLANA_MAINNET_RPC,
        cli_mod.FALLBACK_SOLANA_MAINNET_RPC,
    ]
    assert sleeps == []


def test_p1_03_devnet_and_non_retryable_400_do_not_fail_over_or_retry(monkeypatch):
    sleeps: list[float] = []
    urls: list[str] = []
    devnet_hash = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG"
    call = [0]

    def fake_devnet_open(req, timeout=None):
        urls.append(req.full_url)
        call[0] += 1
        if call[0] == 1:
            raise urllib.error.HTTPError(
                req.full_url, 429, "Too Many Requests", hdrs={"Retry-After": "1"}, fp=None
            )
        return _FakeResponse({"jsonrpc": "2.0", "id": 1, "result": devnet_hash})

    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", fake_devnet_open)
    monkeypatch.setattr(cli_mod.time, "sleep", lambda s: sleeps.append(s))

    fetch = make_solana_rpc_fetcher("https://api.devnet.solana.com")
    assert fetch.get_genesis_hash() == devnet_hash
    assert urls == ["https://api.devnet.solana.com", "https://api.devnet.solana.com"]
    assert sleeps == pytest.approx([1.0])

    # Non-retryable HTTP 400 fails on attempt 1 with zero sleeps
    bad_calls = [0]
    bad_sleeps: list[float] = []

    def fake_400(req, timeout=None):
        bad_calls[0] += 1
        raise urllib.error.HTTPError(req.full_url, 400, "Bad Request", hdrs={}, fp=None)

    monkeypatch.setattr(cli_mod._RPC_OPENER, "open", fake_400)
    monkeypatch.setattr(cli_mod.time, "sleep", lambda s: bad_sleeps.append(s))
    with pytest.raises(RuntimeError, match="HTTP 400"):
        make_solana_rpc_fetcher("https://custom-rpc.example")("acct")
    assert bad_calls[0] == 1
    assert bad_sleeps == []
