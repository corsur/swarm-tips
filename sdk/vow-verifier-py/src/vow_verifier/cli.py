"""CLI entrypoint: ``vow-verify <attestation.json> [--rpc <url>] [--network ...] [--statement ...] [--artifact ...]``.

Reads a ``vow/v1`` or ``vow/v2`` attestation from a file path or stdin, runs the
full Hybrid Two-Tier verifier against the pinned Solana cluster's RPC, and prints
the verdict as JSON.

Exit codes: 0 = valid, 1 = invalid (verdict still printed), 2 = usage / I/O / RPC error.
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request
from typing import Any, Dict, List, Optional, Tuple

from .verify import verify_vow


_DEFAULT_RPC = {
    "mainnet": "https://api.mainnet-beta.solana.com",
    "devnet": "https://api.devnet.solana.com",
}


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
        help="Optional local statement file verified via SHA-256 against statement_commitment / content_hash.",
    )
    parser.add_argument(
        "--artifact",
        help="Optional local artifact file verified via SHA-256 against vow/v2 artifact_hash.",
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
        if args.statement:
            with open(args.statement, "rb") as f:
                statement_bytes = f.read()
        if args.artifact:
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


def _post_rpc_json(
    rpc_url: str,
    body: dict,
    *,
    max_bytes: int = MAX_RPC_RESPONSE_BYTES,
) -> dict:
    parsed = urllib.parse.urlparse(rpc_url)
    if parsed.scheme not in ("http", "https") or not parsed.netloc:
        raise RuntimeError(f"RPC endpoint {rpc_url!r} must use http:// or https://")

    req = urllib.request.Request(
        rpc_url,
        data=json.dumps(body).encode("utf-8"),
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json",
        },
        method="POST",
    )
    try:
        resp = _RPC_OPENER.open(req, timeout=15)
    except urllib.error.HTTPError as exc:
        if 300 <= exc.code < 400:
            raise RuntimeError(
                f"RPC endpoint {rpc_url} attempted HTTP {exc.code} redirect (disallowed)"
            ) from exc
        raise RuntimeError(
            f"RPC HTTP {exc.code} error from {rpc_url}: {exc.reason}"
        ) from exc
    except urllib.error.URLError as exc:
        raise RuntimeError(
            f"RPC request to {rpc_url} failed: {exc.reason}"
        ) from exc

    try:
        status = getattr(resp, "status", None)
        if status is None:
            status = getattr(resp, "status_code", 200)
        if 300 <= status < 400:
            raise RuntimeError(
                f"RPC endpoint {rpc_url} attempted HTTP {status} redirect (disallowed)"
            )
        if status >= 400:
            raise RuntimeError(f"RPC HTTP {status} error from {rpc_url}")

        headers = getattr(resp, "headers", None)
        if headers is not None and hasattr(headers, "get"):
            raw_cl = headers.get("Content-Length") or headers.get("content-length")
            if raw_cl is not None:
                try:
                    cl_val = int(raw_cl)
                except ValueError:
                    cl_val = None
                if cl_val is not None and cl_val > max_bytes:
                    raise RuntimeError(
                        f"RPC response from {rpc_url} exceeds {max_bytes} byte limit"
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
                    f"RPC response from {rpc_url} exceeds {max_bytes} byte limit"
                )
            chunks.append(chunk)
        raw_bytes = b"".join(chunks)
        try:
            payload = json.loads(raw_bytes.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise RuntimeError(
                f"Malformed JSON-RPC response from {rpc_url}: {exc}"
            ) from exc
    finally:
        if hasattr(resp, "close"):
            resp.close()

    if not isinstance(payload, dict):
        raise RuntimeError(
            f"Malformed JSON-RPC response from {rpc_url}: expected JSON object"
        )
    return payload


def make_solana_rpc_fetcher(rpc_url: str, *, max_response_bytes: int = MAX_RPC_RESPONSE_BYTES):
    """Returns a full Solana JSON-RPC fetcher suitable for ``verify_v1`` and ``verify_v2``.

    Exposes:
    * ``fetch(account_b58)`` (``getAccountInfo``, base64)
    * ``fetch.get_genesis_hash()`` (``getGenesisHash``)
    * ``fetch.get_transaction(signature, commitment="finalized")`` (``getTransaction``, base64, v0)
    * ``fetch.get_signatures_for_address(address, before=..., until=..., limit=..., commitment=...)``
    * ``fetch.get_first_available_block()`` (``getFirstAvailableBlock``)
    """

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
        payload = _post_rpc_json(rpc_url, body, max_bytes=max_response_bytes)
        if "error" in payload or "result" not in payload:
            raise RuntimeError(f"RPC error from {rpc_url}: {payload.get('error')}")
        result = payload["result"]
        if not isinstance(result, dict) or "value" not in result:
            raise RuntimeError(f"Malformed getAccountInfo result from {rpc_url}")
        value = result["value"]
        if value is None:
            return None
        if not isinstance(value, dict):
            raise RuntimeError(
                f"Malformed non-null getAccountInfo value from {rpc_url}: expected object"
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
                f"Malformed non-null getAccountInfo value from {rpc_url}: missing owner or base64 data"
            )
        if len(data_field) >= 2 and data_field[1] != "base64":
            raise RuntimeError(
                f"Unexpected getAccountInfo data encoding from {rpc_url}: {data_field[1]!r}"
            )
        try:
            data = base64.b64decode(data_field[0], validate=True)
        except Exception as exc:
            raise RuntimeError(
                f"Malformed base64 account data from {rpc_url}: {exc}"
            ) from exc
        return (owner, data)

    def get_genesis_hash() -> str:
        body = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getGenesisHash",
        }
        payload = _post_rpc_json(rpc_url, body, max_bytes=max_response_bytes)
        if "error" in payload or not isinstance(payload.get("result"), str):
            raise RuntimeError(
                f"RPC error from {rpc_url} (getGenesisHash): {payload.get('error')}"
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
        payload = _post_rpc_json(rpc_url, body, max_bytes=max_response_bytes)
        if "error" in payload or "result" not in payload:
            raise RuntimeError(
                f"RPC error from {rpc_url} (getTransaction): {payload.get('error')}"
            )
        result = payload["result"]
        if result is None:
            return None
        if not isinstance(result, dict):
            raise RuntimeError(f"Malformed getTransaction result from {rpc_url}")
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
        payload = _post_rpc_json(rpc_url, body, max_bytes=max_response_bytes)
        if "error" in payload or not isinstance(payload.get("result"), list):
            raise RuntimeError(
                f"RPC error from {rpc_url} (getSignaturesForAddress): {payload.get('error')}"
            )
        return payload["result"]

    def get_first_available_block() -> int:
        body = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getFirstAvailableBlock",
        }
        payload = _post_rpc_json(rpc_url, body, max_bytes=max_response_bytes)
        if "error" in payload or not isinstance(payload.get("result"), int):
            raise RuntimeError(
                f"RPC error from {rpc_url} (getFirstAvailableBlock): {payload.get('error')}"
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
