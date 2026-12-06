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
DEFAULT_COMMS_URL = os.environ.get("SWARM_MCP_URL", "https://mcp.swarm.tips")
DEFAULT_AUTH_URL = os.environ.get("SWARM_GAME_URL", "https://api.coordination.game")
CHALLENGE_NONCE_RE = re.compile(r"^[0-9a-f]{64}$")


class LatentSecurityError(ValueError):
    """Raised when an untrusted latent packet violates integrity or norm bounds."""


@dataclass
class SwarmAgentIdentity:
    label: str
    wallet: str
    caip10: str
    jwt: str


def _validate_challenge_nonce(nonce: Any) -> str:
    """Refuse to sign anything other than a canonical 64-char lowercase hex challenge nonce."""
    if not isinstance(nonce, str) or not CHALLENGE_NONCE_RE.match(nonce):
        raise LatentSecurityError(
            "refusing to sign non-canonical auth challenge nonce (expected 64 lowercase hex chars)"
        )
    return nonce


def _check_keyfile_permissions(path: Path) -> None:
    """Enforce owner-only (0o600) permissions on POSIX keypair files, matching `@swarm-tips/client`."""
    if os.name != "posix":
        return
    mode = stat.S_IMODE(path.stat().st_mode)
    if mode & 0o077:
        raise PermissionError(
            f"keypair file {path} has overly permissive mode {oct(mode)}; run `chmod 600 {path}`"
        )


def _decode_jwt_wallet(token: str) -> str:
    parts = token.split(".")
    if len(parts) < 2:
        raise ValueError("SWARM_AUTH_TOKEN is not a valid JWT")
    padded = parts[1] + "=" * (-len(parts[1]) % 4)
    payload = json.loads(base64.urlsafe_b64decode(padded.encode("ascii")).decode("utf-8"))
    wallet = payload.get("wallet") or payload.get("sub")
    if not isinstance(wallet, str) or not wallet:
        raise ValueError("SWARM_AUTH_TOKEN JWT payload missing `wallet` claim")
    return wallet


def _authenticate_signing_key(
    sk: SigningKey,
    label: str,
    auth_base_url: str = DEFAULT_AUTH_URL,
) -> SwarmAgentIdentity:
    pk_bytes = bytes(sk.verify_key)
    wallet = base58.b58encode(pk_bytes).decode("ascii")
    caip10 = f"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}"

    with httpx.Client(timeout=20.0) as client:
        ch = client.post(
            f"{auth_base_url.rstrip('/')}/auth/challenge",
            json={"wallet": wallet},
        )
        ch.raise_for_status()
        nonce = _validate_challenge_nonce(ch.json().get("nonce"))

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


def load_agent_from_keyfile(
    keypair_path: str | Path,
    label: str = "agent",
    auth_base_url: str = DEFAULT_AUTH_URL,
) -> SwarmAgentIdentity:
    """Load the exact same Solana CLI JSON `[u8; 64]` or base58 keypair used by `swarm` CLI."""
    path = Path(keypair_path).expanduser()
    _check_keyfile_permissions(path)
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
) -> SwarmAgentIdentity:
    """Resolve identity using canonical `@swarm-tips/client` env vars (`SWARM_SOLANA_KEYPAIR_PATH`
    or `SWARM_AUTH_TOKEN`), with deprecated fallback to `SOLANA_KEYPAIR_FILE`/`SWARM_KEYPAIR_FILE`
    before falling back to an ephemeral agent."""
    kp = (
        keypair_file
        or os.environ.get("SWARM_SOLANA_KEYPAIR_PATH")
        or os.environ.get("SOLANA_KEYPAIR_FILE")
        or os.environ.get("SWARM_KEYPAIR_FILE")
    )
    if kp:
        return load_agent_from_keyfile(kp, label=label, auth_base_url=auth_base_url)
    auth_token = os.environ.get("SWARM_AUTH_TOKEN", "").strip()
    if auth_token:
        wallet = _decode_jwt_wallet(auth_token)
        caip10 = wallet if ":" in wallet else f"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{wallet}"
        return SwarmAgentIdentity(label=label, wallet=wallet, caip10=caip10, jwt=auth_token)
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
) -> torch.Tensor:
    """Verify SHA-256, safetensors framing, shape, finiteness, and per-layer L2 norms.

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

    try:
        tensors = safetensors_load(raw_bytes)
    except Exception as exc:
        raise LatentSecurityError(f"invalid safetensors payload: {exc}") from exc

    if "kv" not in tensors:
        raise LatentSecurityError(
            f"expected packed 'kv' tensor in safetensors, got keys={list(tensors.keys())}"
        )
    kv = tensors["kv"]

    if expected_shape is not None and list(kv.shape) != list(expected_shape):
        raise LatentSecurityError(
            f"shape mismatch: expected={expected_shape}, actual={list(kv.shape)}"
        )

    if not torch.isfinite(kv).all():
        raise LatentSecurityError("rejected latent tensor containing NaN or Inf values")

    kv_f32 = kv.float()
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
