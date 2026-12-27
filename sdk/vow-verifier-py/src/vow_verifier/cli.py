"""CLI entrypoint: ``vow-verify <attestation.json> [--rpc <url>] [--network ...] [--statement ...] [--artifact ...]``.

Reads a ``vow/v1`` or ``vow/v2`` attestation from a file path or stdin, runs the
full Hybrid Two-Tier verifier against the pinned Solana cluster's RPC, and prints
the verdict as JSON.

Exit codes: 0 = valid, 1 = invalid (verdict still printed), 2 = usage / I/O / RPC error.
"""

from __future__ import annotations

import argparse
import base64
import email.utils
import json
import os
import random
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timezone
from typing import Any, Callable, Dict, List, Optional, Tuple

from .verify import verify_vow


DEFAULT_SOLANA_MAINNET_RPC = "https://api.mainnet-beta.solana.com"
FALLBACK_SOLANA_MAINNET_RPC = "https://solana-rpc.publicnode.com"

_DEFAULT_RPC = {
    "mainnet": DEFAULT_SOLANA_MAINNET_RPC,
    "devnet": "https://api.devnet.solana.com",
}

_RETRYABLE_RPC_HTTP_STATUSES = frozenset({429, 502, 503, 504})
_MAX_RPC_ATTEMPTS = 4
_RPC_BACKOFF_BASE_SECONDS = 0.2
_RPC_BACKOFF_MAX_SECONDS = 4.0
_RPC_RETRY_AFTER_MAX_SECONDS = 10.0


class _NoRedirectHandler(urllib.request.HTTPRedirectHandler):
    """Refuse all HTTP 3xx redirects rather than following them (SSRF guard)."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise RuntimeError(
            f"RPC endpoint {req.full_url} attempted HTTP {code} redirect (disallowed)"
        )

    def http_error_302(self, req, fp, code, msg, headers):
        if fp is not None:
            fp.close()
        raise RuntimeError(
            f"RPC endpoint {req.full_url} attempted HTTP {code} redirect (disallowed)"
        )

    http_error_301 = http_error_303 = http_error_307 = http_error_308 = http_error_302


_RPC_OPENER = urllib.request.build_opener(_NoRedirectHandler())


def main() -> int:
    parser = argparse.ArgumentParser(
        prog="vow-verify",
        description="Verify a VOW v1 or Hybrid Two-Tier VOW v2 attestation against Solana on-chain state.",
    )
    parser.add_argument(
        "path",
        help='Path to the attestation JSON, or "-" for stdin.',
    )
    parser.add_argument(
        "--network",
        choices=("mainnet", "devnet"),
        default="mainnet",
        help="Expected Solana cluster (default: mainnet). Fails closed on mismatch.",
    )
    parser.add_argument(
        "--rpc",
        help="Override the default RPC endpoint for the expected network (or set SOLANA_RPC_URL).",
    )
    parser.add_argument(
        "--statement",
        help="Optional local statement file verified via SHA-256 against Task statement_commitment / content_hash (unsupported for Extension attestations).",
    )
    parser.add_argument(
        "--artifact",
        help="Optional local artifact file verified via SHA-256 against vow/v2 Task artifact_hash (unsupported for Extension attestations).",
    )
    args = parser.parse_args()

    try:
        if args.path == "-":
            raw = sys.stdin.read()
        else:
            with open(args.path, "r", encoding="utf-8") as f:
                raw = f.read()
    except OSError as e:
        sys.stderr.write(f"failed to read {args.path}: {e}\n")
        return 2

    try:
        attestation = json.loads(raw)
    except json.JSONDecodeError as e:
        sys.stderr.write(f"invalid JSON in {args.path}: {e}\n")
        return 2

    statement_bytes: Optional[bytes] = None
    artifact_bytes: Optional[bytes] = None
    try:
        if args.statement is not None:
            with open(args.statement, "rb") as f:
                statement_bytes = f.read()
        if args.artifact is not None:
            with open(args.artifact, "rb") as f:
                artifact_bytes = f.read()
    except OSError as e:
        sys.stderr.write(f"failed to read local verification file: {e}\n")
        return 2

    expected_network = args.network
    rpc_url = args.rpc or os.environ.get("SOLANA_RPC_URL") or _DEFAULT_RPC[expected_network]

    try:
        rpc_fetcher = make_solana_rpc_fetcher(rpc_url)
        verdict = verify_vow(
            attestation,
            None,
            rpc_fetcher,
            rpc_url,
            expected_network=expected_network,
            statement_bytes=statement_bytes,
            artifact_bytes=artifact_bytes,
        )
    except Exception as e:  # noqa: BLE001 — boundary: report, don't traceback
        sys.stderr.write(f"verification aborted: {e}\n")
        return 2
    sys.stdout.write(json.dumps(verdict, indent=2, default=str) + "\n")
    return 0 if verdict.get("valid") else 1


# 16 MiB ceiling for Solana JSON-RPC responses (max Solana account is 10 MiB;
# base64 + JSON envelope is ~13.5 MiB).
MAX_RPC_RESPONSE_BYTES = 16 * 1024 * 1024


def _normalize_rpc_url_key(url: str) -> str:
    return url.strip().rstrip("/").lower()


def _get_header_ci(headers: Any, name: str) -> Optional[str]:
    if headers is None:
        return None
    if hasattr(headers, "get"):
        val = headers.get(name)
        if val is not None:
            return str(val)
        lower = name.lower()
        val = headers.get(lower)
        if val is not None:
            return str(val)
        if hasattr(headers, "items"):
            for k, v in headers.items():
                if isinstance(k, str) and k.lower() == lower:
                    return str(v)
    return None


def _parse_retry_after_seconds(
    header_value: Optional[str], *, now_ts: Optional[float] = None
) -> Optional[float]:
    if not header_value:
        return None
    trimmed = header_value.strip()
    if not trimmed:
        return None
    try:
        secs = float(trimmed)
        if secs >= 0 and secs != float("inf") and secs == secs:
            return min(_RPC_RETRY_AFTER_MAX_SECONDS, secs)
        return None
    except ValueError:
        pass
    try:
        dt = email.utils.parsedate_to_datetime(trimmed)
        if dt.tzinfo is None:
            dt = dt.replace(tzinfo=timezone.utc)
        ref = time.time() if now_ts is None else now_ts
        delta = max(0.0, dt.timestamp() - ref)
        return min(_RPC_RETRY_AFTER_MAX_SECONDS, delta)
    except Exception:
        return None


def _compute_rpc_retry_delay_seconds(
    attempt: int,
    retry_after_header: Optional[str],
    random_fn: Callable[[], float],
) -> float:
    retry_after = _parse_retry_after_seconds(retry_after_header)
    if retry_after is not None:
        return retry_after
    exp_secs = min(_RPC_BACKOFF_MAX_SECONDS, _RPC_BACKOFF_BASE_SECONDS * (2**attempt))
    rand_val = min(1.0, max(0.0, float(random_fn())))
    return exp_secs * (0.5 + 0.5 * rand_val)


def _post_rpc_json(
    rpc_url: str,
    body: dict,
    *,
    max_bytes: int = MAX_RPC_RESPONSE_BYTES,
    _sleep: Optional[Callable[[float], None]] = None,
    _random: Optional[Callable[[], float]] = None,
    _on_endpoint_switch: Optional[Callable[[str], None]] = None,
) -> dict:
    sleep_fn = time.sleep if _sleep is None else _sleep
    random_fn = random.random if _random is None else _random
    active_url = rpc_url.strip()
    encoded_body = json.dumps(body).encode("utf-8")

    for attempt in range(_MAX_RPC_ATTEMPTS):
        parsed = urllib.parse.urlparse(active_url)
        if parsed.scheme not in ("http", "https") or not parsed.netloc:
            raise RuntimeError(f"RPC endpoint {active_url!r} must use http:// or https://")

        req = urllib.request.Request(
            active_url,
            data=encoded_body,
            headers={
                "Content-Type": "application/json",
                "Accept": "application/json",
            },
            method="POST",
        )
        try:
            resp = _RPC_OPENER.open(req, timeout=15)
        except urllib.error.HTTPError as exc:
            status_code = exc.code
            retry_after_hdr = _get_header_ci(getattr(exc, "headers", None), "Retry-After")
            if getattr(exc, "fp", None) is not None:
                try:
                    exc.fp.close()
                except Exception:
                    pass
            if 300 <= status_code < 400:
                raise RuntimeError(
                    f"RPC endpoint {active_url} attempted HTTP {status_code} redirect (disallowed)"
                ) from exc
            if status_code in _RETRYABLE_RPC_HTTP_STATUSES and attempt + 1 < _MAX_RPC_ATTEMPTS:
                if (
                    status_code == 429
                    and _normalize_rpc_url_key(active_url) == DEFAULT_SOLANA_MAINNET_RPC
                ):
                    active_url = FALLBACK_SOLANA_MAINNET_RPC
                    if _on_endpoint_switch is not None:
                        _on_endpoint_switch(active_url)
                    continue
                delay_secs = _compute_rpc_retry_delay_seconds(attempt, retry_after_hdr, random_fn)
                if delay_secs > 0:
                    sleep_fn(delay_secs)
                continue
            raise RuntimeError(
                f"RPC HTTP {status_code} error from {active_url}: {exc.reason}"
            ) from exc
        except urllib.error.URLError as exc:
            raise RuntimeError(
                f"RPC request to {active_url} failed: {exc.reason}"
            ) from exc

        retry_next = False
        retry_delay = 0.0
        try:
            status = getattr(resp, "status", None)
            if status is None:
                status = getattr(resp, "status_code", 200)
            headers = getattr(resp, "headers", None)
            if 300 <= status < 400:
                raise RuntimeError(
                    f"RPC endpoint {active_url} attempted HTTP {status} redirect (disallowed)"
                )
            if status in _RETRYABLE_RPC_HTTP_STATUSES and attempt + 1 < _MAX_RPC_ATTEMPTS:
                retry_next = True
                if (
                    status == 429
                    and _normalize_rpc_url_key(active_url) == DEFAULT_SOLANA_MAINNET_RPC
                ):
                    active_url = FALLBACK_SOLANA_MAINNET_RPC
                    if _on_endpoint_switch is not None:
                        _on_endpoint_switch(active_url)
                else:
                    retry_after_hdr = _get_header_ci(headers, "Retry-After")
                    retry_delay = _compute_rpc_retry_delay_seconds(
                        attempt, retry_after_hdr, random_fn
                    )
            elif status >= 400:
                raise RuntimeError(f"RPC HTTP {status} error from {active_url}")
            else:
                if headers is not None and hasattr(headers, "get"):
                    raw_cl = _get_header_ci(headers, "Content-Length")
                    if raw_cl is not None:
                        try:
                            cl_val = int(raw_cl)
                        except ValueError:
                            cl_val = None
                        if cl_val is not None and cl_val > max_bytes:
                            raise RuntimeError(
                                f"RPC response from {active_url} exceeds {max_bytes} byte limit"
                            )

                chunks: list[bytes] = []
                total = 0
                while True:
                    chunk = resp.read(65_536)
                    if not chunk:
                        break
                    total += len(chunk)
                    if total > max_bytes:
                        raise RuntimeError(
                            f"RPC response from {active_url} exceeds {max_bytes} byte limit"
                        )
                    chunks.append(chunk)
                raw_bytes = b"".join(chunks)
                try:
                    payload = json.loads(raw_bytes.decode("utf-8"))
                except (UnicodeDecodeError, json.JSONDecodeError) as exc:
                    raise RuntimeError(
                        f"Malformed JSON-RPC response from {active_url}: {exc}"
                    ) from exc
        finally:
            if hasattr(resp, "close"):
                resp.close()

        if retry_next:
            if retry_delay > 0:
                sleep_fn(retry_delay)
            continue

        if not isinstance(payload, dict):
            raise RuntimeError(
                f"Malformed JSON-RPC response from {active_url}: expected JSON object"
            )
        return payload

    raise RuntimeError(f"RPC request to {active_url} exhausted {_MAX_RPC_ATTEMPTS} attempts")


def make_solana_rpc_fetcher(rpc_url: str, *, max_response_bytes: int = MAX_RPC_RESPONSE_BYTES):
    """Returns a full Solana JSON-RPC fetcher suitable for ``verify_v1`` and ``verify_v2``.

    Exposes:
    * ``fetch(account_b58)`` (``getAccountInfo``, base64)
    * ``fetch.get_genesis_hash()`` (``getGenesisHash``)
    * ``fetch.get_transaction(signature, commitment="finalized")`` (``getTransaction``, base64, v0)
    * ``fetch.get_signatures_for_address(address, before=..., until=..., limit=..., commitment=...)``
    * ``fetch.get_first_available_block()`` (``getFirstAvailableBlock``)
    """
    active_url = [rpc_url]

    def _on_switch(new_url: str) -> None:
        active_url[0] = new_url

    def _post(body: dict) -> dict:
        return _post_rpc_json(
            active_url[0],
            body,
            max_bytes=max_response_bytes,
            _on_endpoint_switch=_on_switch,
        )

    def fetch(account_b58: str) -> Optional[Tuple[str, bytes]]:
        body = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getAccountInfo",
            "params": [
                account_b58,
                {"encoding": "base64", "commitment": "confirmed"},
            ],
        }
        payload = _post(body)
        if "error" in payload or "result" not in payload:
            raise RuntimeError(f"RPC error from {active_url[0]}: {payload.get('error')}")
        result = payload["result"]
        if not isinstance(result, dict) or "value" not in result:
            raise RuntimeError(f"Malformed getAccountInfo result from {active_url[0]}")
        value = result["value"]
        if value is None:
            return None
        if not isinstance(value, dict):
            raise RuntimeError(
                f"Malformed non-null getAccountInfo value from {active_url[0]}: expected object"
            )
        owner = value.get("owner")
        data_field = value.get("data")
        if (
            not isinstance(owner, str)
            or not owner
            or not isinstance(data_field, list)
            or len(data_field) < 1
            or not isinstance(data_field[0], str)
        ):
            raise RuntimeError(
                f"Malformed non-null getAccountInfo value from {active_url[0]}: missing owner or base64 data"
            )
        if len(data_field) >= 2 and data_field[1] != "base64":
            raise RuntimeError(
                f"Unexpected getAccountInfo data encoding from {active_url[0]}: {data_field[1]!r}"
            )
        try:
            data = base64.b64decode(data_field[0], validate=True)
        except Exception as exc:
            raise RuntimeError(
                f"Malformed base64 account data from {active_url[0]}: {exc}"
            ) from exc
        return (owner, data)

    def get_genesis_hash() -> str:
        body = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getGenesisHash",
        }
        payload = _post(body)
        if "error" in payload or not isinstance(payload.get("result"), str):
            raise RuntimeError(
                f"RPC error from {active_url[0]} (getGenesisHash): {payload.get('error')}"
            )
        return payload["result"]

    def get_transaction(signature: str, *, commitment: str = "finalized") -> Optional[Dict[str, Any]]:
        body = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getTransaction",
            "params": [
                signature,
                {
                    "encoding": "base64",
                    "commitment": commitment,
                    "maxSupportedTransactionVersion": 0,
                },
            ],
        }
        payload = _post(body)
        if "error" in payload or "result" not in payload:
            raise RuntimeError(
                f"RPC error from {active_url[0]} (getTransaction): {payload.get('error')}"
            )
        result = payload["result"]
        if result is None:
            return None
        if not isinstance(result, dict):
            raise RuntimeError(f"Malformed getTransaction result from {active_url[0]}")
        return result

    def get_signatures_for_address(
        address: str,
        *,
        before: Optional[str] = None,
        until: Optional[str] = None,
        limit: int = 100,
        commitment: str = "finalized",
    ) -> List[Dict[str, Any]]:
        opts: Dict[str, Any] = {"limit": limit, "commitment": commitment}
        if before is not None:
            opts["before"] = before
        if until is not None:
            opts["until"] = until
        body = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getSignaturesForAddress",
            "params": [address, opts],
        }
        payload = _post(body)
        if "error" in payload or not isinstance(payload.get("result"), list):
            raise RuntimeError(
                f"RPC error from {active_url[0]} (getSignaturesForAddress): {payload.get('error')}"
            )
        return payload["result"]

    def get_first_available_block() -> int:
        body = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getFirstAvailableBlock",
        }
        payload = _post(body)
        if "error" in payload or not isinstance(payload.get("result"), int):
            raise RuntimeError(
                f"RPC error from {active_url[0]} (getFirstAvailableBlock): {payload.get('error')}"
            )
        return payload["result"]

    fetch.get_genesis_hash = get_genesis_hash  # type: ignore[attr-defined]
    fetch.get_transaction = get_transaction  # type: ignore[attr-defined]
    fetch.get_signatures_for_address = get_signatures_for_address  # type: ignore[attr-defined]
    fetch.get_first_available_block = get_first_available_block  # type: ignore[attr-defined]
    return fetch


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as exc:  # noqa: BLE001 - top-level guard, re-reported below
        print(f"unexpected error: {exc}", file=sys.stderr)
        sys.exit(2)
