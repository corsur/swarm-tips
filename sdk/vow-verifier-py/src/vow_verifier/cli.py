"""CLI entrypoint: ``vow-verify <attestation.json> [--rpc <url>]``.

MVP — reads an attestation from a file path or stdin, runs the
full 7-step verifier against the named network's default RPC (or
``--rpc`` override), prints the verdict as JSON.

Exit codes: 0 = valid, 1 = invalid (verdict still printed), 2 =
usage error / unreadable file.
"""

from __future__ import annotations

import argparse
import base64
import json
import sys
import urllib.error
import urllib.parse
import urllib.request
from typing import Optional, Tuple

from .decoders.shillbot import SHILLBOT_PROTOCOL
from .verify import verify_v1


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
        description="Verify a VOW v1 attestation against on-chain state.",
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
        help="Override the default RPC endpoint for the expected network.",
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

    expected_network = args.network
    rpc_url = args.rpc or _DEFAULT_RPC[expected_network]

    # Infra failures (network down, RPC error, malformed response) are neither
    # "valid" nor "invalid" — exit 2 with a message, mirroring the TS CLI's
    # top-level handler, instead of a raw traceback that collides with the
    # exit-1 "invalid" contract.
    try:
        rpc_fetcher = make_solana_rpc_fetcher(rpc_url)
        verdict = verify_v1(
            attestation,
            SHILLBOT_PROTOCOL,
            rpc_fetcher,
            rpc_url,
            expected_network=expected_network,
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
    """Returns a callable suitable for ``verify_v1``'s RPC parameter.

    Calls Solana's JSON-RPC ``getAccountInfo`` with base64 encoding,
    decodes the response, and returns ``(owner_b58, data_bytes)`` or
    ``None`` when the account doesn't exist. Also exposes
    ``get_genesis_hash()`` so ``verify_v1_on_chain`` can pin the cluster.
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
        # A JSON-RPC error arrives as HTTP 200 with an `error` object and no
        # `result`. Treating that as "account doesn't exist" would silently
        # flip a verification verdict — raise instead (the CLI reports it as
        # an aborted verification, exit 2).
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
        # data is [base64, "base64"] in the standard response shape.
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

    fetch.get_genesis_hash = get_genesis_hash  # type: ignore[attr-defined]
    return fetch


if __name__ == "__main__":
    # Match the TS sibling's top-level handler. Without this, an exception
    # escaping main() (an RPC transport failure, an unreadable file) printed a
    # Python traceback and exited 1, which is the same code a legitimate
    # "attestation did not verify" uses — a caller could not tell a failed
    # verification from a crashed verifier.
    try:
        sys.exit(main())
    except Exception as exc:  # noqa: BLE001 - top-level guard, re-reported below
        print(f"unexpected error: {exc}", file=sys.stderr)
        sys.exit(2)
