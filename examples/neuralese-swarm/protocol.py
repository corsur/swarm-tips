"""Swarm Tips /v1/comms/* protocol client + fail-closed safetensors tensor guardrails.

Security invariants enforced here before ANY tensor touches model inference:
  1. Never uses pickle / torch.load — strictly `safetensors.torch.load`.
  2. Exact SHA-256 verification against the signed control-plane envelope.
  3. Bounded byte length (<= 4 MiB) matching Swarm Comms server policy.
  4. Finite-value check (`torch.isfinite(t).all()`) rejecting NaN/Inf poisoning.
  5. Per-layer L2 norm ceiling rejecting latent activation-spike attacks.
"""

from __future__ import annotations

import base64
import hashlib
import http.server
import json
import os
import re
import socketserver
import stat
import threading
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import base58
import httpx
import torch
from nacl.signing import SigningKey
from safetensors.torch import load as safetensors_load
from safetensors.torch import save as safetensors_save

MAX_LATENT_PACKET_BYTES = 4 * 1024 * 1024
DEFAULT_MAX_LAYER_L2_NORM = 25_000.0
DEFAULT_COMMS_URL = os.environ.get("SWARM_MCP_URL") or "https://mcp.swarm.tips"
DEFAULT_AUTH_URL = os.environ.get("SWARM_GAME_URL") or "https://api.coordination.game"
_NONCE_64_HEX_RE = re.compile(r"^[0-9a-f]{64}$")
ALLOWED_WIRE_DTYPES = (torch.bfloat16, torch.float16, torch.float32)
ALLOWED_WIRE_SAFETENSORS_DTYPES = frozenset({"BF16", "F16", "F32"})
MAX_SAFETENSORS_HEADER_BYTES = 65_536 - 8
MAX_SAFETENSORS_METADATA_KEYS = 8
MAX_SAFETENSORS_METADATA_BYTES = 256
MAX_SAFETENSORS_HEADER_PADDING_BYTES = 64
MAX_KV_SLOTS = 256


class LatentSecurityError(ValueError):
    """Raised when an untrusted latent packet violates integrity or norm bounds."""


def _reject_duplicate_json_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    out: dict[str, Any] = {}
    for k, v in pairs:
        if k in out:
            raise LatentSecurityError(f"rejected safetensors header with duplicate JSON key {k!r}")
        out[k] = v
    return out


def _validate_kv_safetensors_header(raw_bytes: bytes, *, allow_metadata: bool = True) -> dict[str, Any]:
    """Fail-closed raw header audit mirroring `swarm-comms/src/safetensors.rs` for `peer_direct` defense-in-depth."""
    if len(raw_bytes) < 16:
        raise LatentSecurityError(f"safetensors payload too short ({len(raw_bytes)} B)")
    header_len = int.from_bytes(raw_bytes[:8], "little")
    if header_len < 2 or header_len > MAX_SAFETENSORS_HEADER_BYTES:
        raise LatentSecurityError(
            f"safetensors header_len ({header_len} B) outside 2..={MAX_SAFETENSORS_HEADER_BYTES}"
        )
    header_end = 8 + header_len
    if header_end >= len(raw_bytes):
        raise LatentSecurityError(
            f"safetensors header_end ({header_end} B) >= payload length ({len(raw_bytes)} B)"
        )
    try:
        header_str = raw_bytes[8:header_end].decode("utf-8")
        header_obj = json.loads(header_str, object_pairs_hook=_reject_duplicate_json_keys)
    except LatentSecurityError:
        raise
    except Exception as exc:
        raise LatentSecurityError(f"invalid safetensors header JSON: {exc}") from exc

    if not isinstance(header_obj, dict):
        raise LatentSecurityError("safetensors header JSON must be an object")

    compact_len = len(json.dumps(header_obj, separators=(",", ":"), ensure_ascii=False).encode("utf-8"))
    if header_len > compact_len + MAX_SAFETENSORS_HEADER_PADDING_BYTES:
        raise LatentSecurityError(
            f"safetensors header_len ({header_len} B) exceeds compact JSON "
            f"({compact_len} B + {MAX_SAFETENSORS_HEADER_PADDING_BYTES} B padding allowance)"
        )

    for key, val in header_obj.items():
        if key == "__metadata__":
            if not allow_metadata:
                raise LatentSecurityError("safetensors __metadata__ is forbidden in this mode")
            if not isinstance(val, dict):
                raise LatentSecurityError("safetensors __metadata__ must be a flat string map")
            if len(val) > MAX_SAFETENSORS_METADATA_KEYS:
                raise LatentSecurityError(
                    f"safetensors __metadata__ has {len(val)} keys (max {MAX_SAFETENSORS_METADATA_KEYS})"
                )
            for mk, mv in val.items():
                if not isinstance(mv, str):
                    raise LatentSecurityError(
                        f"safetensors __metadata__ value for {mk!r} must be a string"
                    )
            meta_bytes = len(json.dumps(val, separators=(",", ":"), ensure_ascii=False).encode("utf-8"))
            if meta_bytes > MAX_SAFETENSORS_METADATA_BYTES:
                raise LatentSecurityError(
                    f"safetensors __metadata__ ({meta_bytes} B) exceeds {MAX_SAFETENSORS_METADATA_BYTES} B cap"
                )
            continue
        if key != "kv":
            raise LatentSecurityError(f"unexpected safetensors tensor key {key!r}; expected packed 'kv'")
        if not isinstance(val, dict):
            raise LatentSecurityError("safetensors 'kv' descriptor must be a JSON object")
        extra_fields = sorted(set(val.keys()) - {"dtype", "shape", "data_offsets"})
        if extra_fields:
            raise LatentSecurityError(
                f"safetensors 'kv' descriptor contains forbidden extra fields {extra_fields}"
            )
        st_dtype = val.get("dtype")
        if not isinstance(st_dtype, str) or st_dtype not in ALLOWED_WIRE_SAFETENSORS_DTYPES:
            raise LatentSecurityError(
                f"unsupported safetensors wire dtype {st_dtype!r}; allowed={sorted(ALLOWED_WIRE_SAFETENSORS_DTYPES)}"
            )

    if "kv" not in header_obj:
        raise LatentSecurityError("safetensors header missing required 'kv' tensor")
    return header_obj


@dataclass
class SwarmAgentIdentity:
    label: str
    wallet: str
    caip10: str
    jwt: str


def _wallet_to_caip10(wallet: str) -> str:
    w = wallet.strip()
    if w.startswith("solana:") or w.startswith("eip155:"):
        return w
    if w.startswith("0x") and len(w) == 42:
        return f"eip155:8453:{w.lower()}"
    return f"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{w}"


def _decode_jwt_wallet(token: str) -> str:
    """Decode the wallet claim from a Bearer JWT payload (without logging or trusting signature locally)."""
    parts = token.strip().split(".")
    if len(parts) != 3:
        raise LatentSecurityError("SWARM_AUTH_TOKEN must be a compact 3-part JWT")
    payload_b64 = parts[1] + "=" * (-len(parts[1]) % 4)
    try:
        claims = json.loads(base64.urlsafe_b64decode(payload_b64.encode("ascii")).decode("utf-8"))
    except Exception as exc:
        raise LatentSecurityError(f"failed to decode SWARM_AUTH_TOKEN payload: {exc}") from exc
    wallet = claims.get("wallet") or claims.get("sub")
    if not isinstance(wallet, str) or not wallet.strip():
        raise LatentSecurityError("SWARM_AUTH_TOKEN payload missing `wallet` / `sub` claim")
    return wallet.strip()


def _assert_keyfile_mode_0600(path: Path) -> None:
    """Reject group- or world-readable keyfiles on POSIX (AGENTS.md 0o600 requirement)."""
    if os.name != "posix":
        return
    mode = stat.S_IMODE(path.stat().st_mode)
    if mode & 0o077:
        raise LatentSecurityError(
            f"keypair file {path} has unsafe permissions {oct(mode)}; run `chmod 600 {path}` first"
        )


def _authenticate_signing_key(
    sk: SigningKey,
    label: str,
    auth_base_url: str = DEFAULT_AUTH_URL,
) -> SwarmAgentIdentity:
    pk_bytes = bytes(sk.verify_key)
    wallet = base58.b58encode(pk_bytes).decode("ascii")
    caip10 = _wallet_to_caip10(wallet)

    with httpx.Client(timeout=20.0) as client:
        ch = client.post(
            f"{auth_base_url.rstrip('/')}/auth/challenge",
            json={"wallet": wallet},
        )
        ch.raise_for_status()
        nonce = ch.json().get("nonce", "")
        if not isinstance(nonce, str) or not _NONCE_64_HEX_RE.match(nonce):
            raise LatentSecurityError(
                f"auth challenge returned invalid non-64-hex nonce (len={len(str(nonce))})"
            )

        sig = sk.sign(nonce.encode("utf-8")).signature
        sig_b58 = base58.b58encode(sig).decode("ascii")

        ver = client.post(
            f"{auth_base_url.rstrip('/')}/auth/verify",
            json={"wallet": wallet, "nonce": nonce, "signature": sig_b58},
        )
        ver.raise_for_status()
        token = ver.json()["token"]

    return SwarmAgentIdentity(label=label, wallet=wallet, caip10=caip10, jwt=token)


def mint_ephemeral_agent(
    label: str,
    auth_base_url: str = DEFAULT_AUTH_URL,
) -> SwarmAgentIdentity:
    """Generate a fresh Solana Ed25519 keypair and mint a stateless user JWT."""
    return _authenticate_signing_key(SigningKey.generate(), label=label, auth_base_url=auth_base_url)


def load_agent_from_token(
    token: str,
    label: str = "agent",
) -> SwarmAgentIdentity:
    """Create a delegated agent identity from a pre-minted `SWARM_AUTH_TOKEN` (no raw keypair needed)."""
    tok = token.strip()
    if tok.lower().startswith("bearer "):
        tok = tok[7:].strip()
    wallet = _decode_jwt_wallet(tok)
    caip10 = _wallet_to_caip10(wallet)
    native_wallet = caip10.rsplit(":", 1)[-1]
    return SwarmAgentIdentity(label=label, wallet=native_wallet, caip10=caip10, jwt=tok)


def load_agent_from_keyfile(
    keypair_path: str | Path,
    label: str = "agent",
    auth_base_url: str = DEFAULT_AUTH_URL,
) -> SwarmAgentIdentity:
    """Load the exact same chmod-600 Solana CLI JSON `[u8; 64]` or base58 keypair used by `swarm` CLI."""
    path = Path(keypair_path).expanduser()
    _assert_keyfile_mode_0600(path)
    raw = path.read_text(encoding="utf-8").strip()
    if raw.startswith("["):
        arr = json.loads(raw)
        if not isinstance(arr, list) or len(arr) not in (32, 64):
            raise ValueError(f"Solana JSON keypair must have 32 or 64 bytes, got {len(arr)}")
        seed = bytes(arr[:32])
    else:
        decoded = base58.b58decode(raw)
        if len(decoded) not in (32, 64):
            raise ValueError(f"Base58 Solana keypair must decode to 32 or 64 bytes, got {len(decoded)}")
        seed = decoded[:32]
    return _authenticate_signing_key(SigningKey(seed), label=label, auth_base_url=auth_base_url)


def resolve_agent_identity(
    label: str = "agent",
    keypair_file: str | None = None,
    auth_base_url: str = DEFAULT_AUTH_URL,
    auth_token: str | None = None,
) -> SwarmAgentIdentity:
    """Resolve identity via `SWARM_AUTH_TOKEN`, `--keypair-file` / `SWARM_SOLANA_KEYPAIR_PATH`, or ephemeral key."""
    if not keypair_file:
        tok = (auth_token or os.environ.get("SWARM_AUTH_TOKEN") or "").strip()
        if tok:
            return load_agent_from_token(tok, label=label)
    kp = (
        keypair_file
        or os.environ.get("SWARM_SOLANA_KEYPAIR_PATH")
        or os.environ.get("SOLANA_KEYPAIR_FILE")
        or os.environ.get("SWARM_KEYPAIR_FILE")
    )
    if kp:
        return load_agent_from_keyfile(kp, label=label, auth_base_url=auth_base_url)
    return mint_ephemeral_agent(label=label, auth_base_url=auth_base_url)


def list_official_codecs(base_url: str = DEFAULT_COMMS_URL) -> dict[str, Any]:
    """Fetch public verified neuralese codecs (`GET /v1/comms/latent/codecs`)."""
    with httpx.Client(timeout=20.0) as client:
        r = client.get(f"{base_url.rstrip('/')}/v1/comms/latent/codecs")
        r.raise_for_status()
        return r.json()


def discover_public_peers(
    base_url: str = DEFAULT_COMMS_URL,
    codec_id: str | None = None,
    anchor_family: str | None = None,
) -> dict[str, Any]:
    """Fetch currently registered neuralese peers (`GET /v1/comms/latent/peers`)."""
    params: dict[str, str] = {}
    if codec_id:
        params["codec_id"] = codec_id
    if anchor_family:
        params["anchor_family"] = anchor_family
    with httpx.Client(timeout=20.0) as client:
        r = client.get(f"{base_url.rstrip('/')}/v1/comms/latent/peers", params=params)
        r.raise_for_status()
        return r.json()


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def encode_kv_safetensors(
    kv_tensor: torch.Tensor,
    metadata: dict[str, str] | None = None,
) -> tuple[bytes, str]:
    """Serialize a packed `[L, 2, H_kv, T, D]` KV tensor into `.safetensors` bytes."""
    cpu_contig = kv_tensor.detach().to("cpu").contiguous()
    raw = safetensors_save({"kv": cpu_contig}, metadata=metadata or {})
    if len(raw) > MAX_LATENT_PACKET_BYTES:
        raise LatentSecurityError(
            f"serialized safetensors size {len(raw)} exceeds {MAX_LATENT_PACKET_BYTES} B cap"
        )
    return raw, sha256_hex(raw)


def validate_and_load_kv_safetensors(
    raw_bytes: bytes,
    expected_sha256: str,
    expected_shape: list[int] | None = None,
    max_layer_l2_norm: float = DEFAULT_MAX_LAYER_L2_NORM,
    *,
    allow_metadata: bool = True,
) -> torch.Tensor:
    """Verify SHA-256, strict safetensors framing, dtype, shape, finiteness, and per-layer L2 norms.

    Fails closed with `LatentSecurityError` before any untrusted tensor enters a model.
    """
    if len(raw_bytes) < 16 or len(raw_bytes) > MAX_LATENT_PACKET_BYTES:
        raise LatentSecurityError(
            f"payload byte length {len(raw_bytes)} outside 16..={MAX_LATENT_PACKET_BYTES}"
        )

    actual_sha = sha256_hex(raw_bytes)
    if actual_sha != expected_sha256.lower():
        raise LatentSecurityError(
            f"SHA-256 mismatch: expected={expected_sha256}, actual={actual_sha}"
        )

    _validate_kv_safetensors_header(raw_bytes, allow_metadata=allow_metadata)

    try:
        tensors = safetensors_load(raw_bytes)
    except Exception as exc:
        raise LatentSecurityError(f"invalid safetensors payload: {exc}") from exc

    if set(tensors.keys()) != {"kv"}:
        raise LatentSecurityError(
            f"expected packed 'kv' tensor in safetensors, got keys={list(tensors.keys())}"
        )
    kv = tensors["kv"]

    if kv.dtype not in ALLOWED_WIRE_DTYPES:
        raise LatentSecurityError(
            f"unsupported wire tensor dtype {kv.dtype}; allowed={[str(d) for d in ALLOWED_WIRE_DTYPES]}"
        )

    if expected_shape is not None:
        if list(kv.shape) != list(expected_shape):
            raise LatentSecurityError(
                f"shape mismatch: expected={expected_shape}, actual={list(kv.shape)}"
            )
    else:
        if kv.ndim != 5 or kv.shape[1] != 2:
            raise LatentSecurityError(
                f"expected 5D packed KV shape [L, 2, H_kv, K_slots, D_h], got {list(kv.shape)}"
            )
        if not (1 <= kv.shape[3] <= MAX_KV_SLOTS):
            raise LatentSecurityError(
                f"KV slot count {kv.shape[3]} outside safe bounds 1..={MAX_KV_SLOTS}"
            )

    try:
        kv_f32 = kv.float()
    except Exception as exc:
        raise LatentSecurityError(f"failed to cast wire tensor {kv.dtype} to float32: {exc}") from exc

    if not torch.isfinite(kv_f32).all():
        raise LatentSecurityError("rejected latent tensor containing NaN or Inf values")

    if kv_f32.ndim >= 2:
        layer_norms = kv_f32.flatten(start_dim=1).norm(p=2, dim=1)
        peak_norm = float(layer_norms.max().item())
    else:
        peak_norm = float(kv_f32.norm(p=2).item())

    if peak_norm > max_layer_l2_norm:
        raise LatentSecurityError(
            f"rejected latent tensor: peak per-layer L2 norm {peak_norm:.1f} > limit {max_layer_l2_norm:.1f}"
        )

    return kv


def _detect_cluster_lan_ip() -> str:
    """Detect this node's non-loopback LAN IP for same-cluster `peer_direct` handoff."""
    import socket

    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        s.connect(("8.8.8.8", 80))
        ip = s.getsockname()[0]
        if ip and not ip.startswith("127."):
            return ip
    except OSError:
        pass
    finally:
        s.close()
    return "127.0.0.1"


class PeerDirectBlobServer:
    """Minimal cluster/LAN HTTP server for `peer_direct` KV tensor handoff."""

    def __init__(self, bind_host: str | None = None) -> None:
        self._blobs: dict[str, bytes] = {}
        self._lock = threading.Lock()
        self.host = bind_host or _detect_cluster_lan_ip()
        store = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self) -> None:  # noqa: N802
                key = self.path.lstrip("/")
                with store._lock:
                    data = store._blobs.get(key)
                if data is None:
                    self.send_response(404)
                    self.end_headers()
                    return
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
                return

        self._server = socketserver.TCPServer((self.host, 0), Handler)
        self.port = self._server.server_address[1]
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()

    @property
    def base_url(self) -> str:
        return f"http://{self.host}:{self.port}"

    def publish(self, name: str, data: bytes) -> str:
        with self._lock:
            self._blobs[name] = data
        return f"{self.base_url}/{name}"

    def close(self) -> None:
        self._server.shutdown()
        self._server.server_close()


class SwarmCommsClient:
    """Thin synchronous httpx client for Swarm Tips `/v1/comms/*`."""

    def __init__(self, base_url: str, jwt: str) -> None:
        self.base_url = base_url.rstrip("/")
        self.jwt = jwt
        self._http = httpx.Client(
            timeout=60.0,
            headers={"Authorization": f"Bearer {jwt}"},
        )

    def close(self) -> None:
        self._http.close()

    def set_latent_capabilities(
        self,
        codecs: list[dict[str, Any]],
        transports: list[str],
        accept_policy: str = "room_members_only",
        peer_direct_endpoint: str | None = None,
        allowed_peers: list[str] | None = None,
        enabled: bool = True,
    ) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "enabled": enabled,
            "accept_policy": accept_policy,
            "codecs": codecs,
            "transports": transports,
            "allowed_peers": allowed_peers or [],
        }
        if peer_direct_endpoint:
            payload["peer_direct_endpoint"] = peer_direct_endpoint
        r = self._http.post(f"{self.base_url}/v1/comms/latent/capabilities", json=payload)
        r.raise_for_status()
        return r.json()

    def create_room(
        self,
        room_slug: str,
        members: list[dict[str, Any]],
        ttl_hours: int = 1,
        allowed_modalities: list[str] | None = None,
    ) -> dict[str, Any]:
        body: dict[str, Any] = {
            "room_slug": room_slug,
            "members": members,
            "ttl_hours": ttl_hours,
        }
        if allowed_modalities is not None:
            body["allowed_modalities"] = allowed_modalities
        r = self._http.post(f"{self.base_url}/v1/comms/rooms", json=body)
        r.raise_for_status()
        return r.json()

    def get_room(self, room_id: str) -> dict[str, Any]:
        r = self._http.get(f"{self.base_url}/v1/comms/rooms/{room_id}")
        r.raise_for_status()
        return r.json()

    def close_room(self, room_id: str) -> dict[str, Any]:
        r = self._http.post(f"{self.base_url}/v1/comms/rooms/{room_id}/close")
        r.raise_for_status()
        return r.json()

    def send_room_text(
        self,
        room_id: str,
        text: str,
        target_wallets: list[str] | None = None,
    ) -> httpx.Response:
        body: dict[str, Any] = {"modality": "text", "text": text}
        if target_wallets:
            body["target_wallets"] = target_wallets
        return self._http.post(f"{self.base_url}/v1/comms/rooms/{room_id}/messages", json=body)

    def init_latent_upload(
        self,
        room_id: str,
        target_wallets: list[str],
        codec_id: str,
        source_family: str,
        tensor_sha256: str,
        shape: list[int],
        dtype: str,
        byte_len: int,
        translator_sha256: str | None = None,
        procrustes_basis_sha256: str | None = None,
    ) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "room_id": room_id,
            "target_wallets": target_wallets,
            "codec_id": codec_id,
            "source_family": source_family,
            "tensor_sha256": tensor_sha256,
            "shape": shape,
            "dtype": dtype,
            "byte_len": byte_len,
        }
        if translator_sha256:
            payload["translator_sha256"] = translator_sha256
        if procrustes_basis_sha256:
            payload["procrustes_basis_sha256"] = procrustes_basis_sha256
        r = self._http.post(f"{self.base_url}/v1/comms/latent/init-upload", json=payload)
        r.raise_for_status()
        return r.json()

    def put_gcs_resumable(self, upload_url: str, raw_bytes: bytes) -> None:
        with httpx.Client(timeout=60.0) as gcs:
            r = gcs.put(
                upload_url,
                content=raw_bytes,
                headers={
                    "Content-Type": "application/octet-stream",
                    "Content-Length": str(len(raw_bytes)),
                },
            )
            r.raise_for_status()

    def send_latent_packet(
        self,
        room_id: str,
        target_wallets: list[str],
        transport: str,
        codec_id: str,
        source_family: str,
        tensor_sha256: str,
        shape: list[int],
        dtype: str,
        byte_len: int,
        packet_id: str | None = None,
        peer_direct_uri: str | None = None,
        exact_refs: dict[str, Any] | None = None,
        rope_offset: int = 0,
        translator_sha256: str | None = None,
        procrustes_basis_sha256: str | None = None,
    ) -> dict[str, Any]:
        body: dict[str, Any] = {
            "modality": "latent_packet",
            "transport": transport,
            "target_wallets": target_wallets,
            "codec_id": codec_id,
            "source_family": source_family,
            "tensor_sha256": tensor_sha256,
            "shape": shape,
            "dtype": dtype,
            "byte_len": byte_len,
            "rope_offset": rope_offset,
        }
        if packet_id:
            body["packet_id"] = packet_id
        if peer_direct_uri:
            body["peer_direct_uri"] = peer_direct_uri
        if exact_refs:
            body["exact_refs"] = exact_refs
        if translator_sha256:
            body["translator_sha256"] = translator_sha256
        if procrustes_basis_sha256:
            body["procrustes_basis_sha256"] = procrustes_basis_sha256
        r = self._http.post(
            f"{self.base_url}/v1/comms/rooms/{room_id}/messages",
            json=body,
        )
        r.raise_for_status()
        return r.json()

    def list_room_messages(
        self,
        room_id: str,
        limit: int = 50,
        after: str | None = None,
        wait_ms: int | None = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {"limit": limit}
        if after:
            params["after"] = after
        if wait_ms is not None:
            params["wait_ms"] = wait_ms
        r = self._http.get(
            f"{self.base_url}/v1/comms/rooms/{room_id}/messages",
            params=params,
        )
        r.raise_for_status()
        return r.json()

    def download_latent_blob(self, blob_path: str) -> tuple[bytes, str | None]:
        r = self._http.get(f"{self.base_url}{blob_path}")
        r.raise_for_status()
        return r.content, r.headers.get("x-latent-sha256")


def fetch_peer_direct_blob(uri: str) -> bytes:
    with httpx.Client(timeout=15.0) as client:
        r = client.get(uri)
        r.raise_for_status()
        return r.content
