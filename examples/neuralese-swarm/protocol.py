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

from wire_contract import (
    ALLOWED_WIRE_SAFETENSORS_DTYPES,
    DEFAULT_MAX_LAYER_L2_NORM,
    MAX_KV_SLOTS,
    MAX_LATENT_PACKET_BYTES,
    MAX_SAFETENSORS_HEADER_BYTES,
    MAX_SAFETENSORS_HEADER_PADDING_BYTES,
    MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES,
    MAX_SAFETENSORS_METADATA_BYTES,
    MAX_SAFETENSORS_METADATA_KEYS,
    MIN_LATENT_PACKET_BYTES,
    LatentSecurityError,
    is_forbidden_host,
    is_forbidden_ip,
    make_ssrf_guarded_httpx_transport,
    validate_kv_safetensors_header as _validate_kv_safetensors_header,
    validate_ssrf_url,
    verify_httpx_response_peer_ip,
)

DEFAULT_COMMS_URL = os.environ.get("SWARM_MCP_URL") or "https://mcp.swarm.tips"
DEFAULT_AUTH_URL = os.environ.get("SWARM_GAME_URL") or "https://api.coordination.game"
_NONCE_64_HEX_RE = re.compile(r"\A[0-9a-f]{64}\Z")
ALLOWED_WIRE_DTYPES = (torch.bfloat16, torch.float16, torch.float32)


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
        if not isinstance(nonce, str) or not _NONCE_64_HEX_RE.fullmatch(nonce):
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
    raw = safetensors_save({"kv": cpu_contig}, metadata=metadata if metadata else None)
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
    if len(raw_bytes) < MIN_LATENT_PACKET_BYTES or len(raw_bytes) > MAX_LATENT_PACKET_BYTES:
        raise LatentSecurityError(
            f"payload byte length {len(raw_bytes)} outside {MIN_LATENT_PACKET_BYTES}..={MAX_LATENT_PACKET_BYTES}"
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


_PLAYGROUND_JOB_ID_RE = re.compile(r"\A[A-Za-z0-9_.:-]{1,128}\Z")


class SwarmCommsClient:
    """Thin synchronous httpx client for Swarm Tips `/v1/comms/*`."""

    def __init__(
        self,
        base_url: str,
        jwt: str,
        *,
        identity: SwarmAgentIdentity | None = None,
    ) -> None:
        self.base_url = base_url.rstrip("/")
        self.jwt = jwt
        self.identity = identity
        self._http = httpx.Client(
            timeout=60.0,
            headers={"Authorization": f"Bearer {jwt}"},
        )

    @classmethod
    def from_env(
        cls,
        *,
        comms_url: str | None = None,
        auth_url: str | None = None,
        keypair_file: str | None = None,
        auth_token: str | None = None,
        label: str = "live-gpu-peer",
    ) -> "SwarmCommsClient":
        """Authenticate via `SWARM_AUTH_TOKEN`, `SWARM_SOLANA_KEYPAIR_PATH` (`0o600`), or ephemeral keypair."""
        resolved_comms = (
            comms_url or os.environ.get("SWARM_MCP_URL") or DEFAULT_COMMS_URL
        ).strip()
        resolved_auth = (
            auth_url or os.environ.get("SWARM_GAME_URL") or DEFAULT_AUTH_URL
        ).strip()
        ident = resolve_agent_identity(
            label=label,
            keypair_file=keypair_file,
            auth_base_url=resolved_auth,
            auth_token=auth_token,
        )
        return cls(resolved_comms, ident.jwt, identity=ident)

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

    def list_rooms(
        self,
        *,
        status: str | None = None,
        limit: int | None = None,
    ) -> list[dict[str, Any]]:
        """List active Swarm Comms rooms this wallet belongs to (`GET /v1/comms/rooms`)."""
        params: dict[str, Any] = {}
        if status is not None:
            params["status"] = status
        if limit is not None:
            params["limit"] = int(limit)
        r = self._http.get(
            f"{self.base_url}/v1/comms/rooms",
            params=params or None,
        )
        r.raise_for_status()
        data = r.json()
        if isinstance(data, list):
            return data
        if isinstance(data, dict):
            rooms = data.get("rooms")
            if isinstance(rooms, list):
                return rooms
        return []

    def get_room(self, room_id: str) -> dict[str, Any]:
        r = self._http.get(f"{self.base_url}/v1/comms/rooms/{room_id}")
        r.raise_for_status()
        return r.json()

    def join_room(self, room_id: str) -> dict[str, Any]:
        """Explicitly accept/join a Swarm Comms room (`POST /v1/comms/rooms/{room_id}/join`)."""
        r = self._http.post(f"{self.base_url}/v1/comms/rooms/{room_id}/join")
        r.raise_for_status()
        return r.json() if r.content else {"room_id": room_id, "joined": True}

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
        from urllib.parse import urlparse

        base_host = (urlparse(self.base_url).hostname or "").strip().lower()
        allow_local = base_host in ("localhost", "127.0.0.1", "::1")
        _validate_peer_direct_uri(upload_url, allow_local=allow_local)
        client_kwargs: dict[str, Any] = {"timeout": 60.0, "follow_redirects": False}
        if not allow_local:
            client_kwargs["transport"] = make_ssrf_guarded_httpx_transport(
                exc_cls=LatentSecurityError,
                label="gcs_upload_url",
            )
        with httpx.Client(**client_kwargs) as gcs:
            r = gcs.put(
                upload_url,
                content=raw_bytes,
                headers={
                    "Content-Type": "application/octet-stream",
                    "Content-Length": str(len(raw_bytes)),
                },
            )
            if not allow_local:
                verify_httpx_response_peer_ip(
                    r, exc_cls=LatentSecurityError, label="gcs_upload_url"
                )
            if 300 <= r.status_code < 400:
                raise LatentSecurityError(
                    f"gcs_upload_url attempted HTTP {r.status_code} redirect (disallowed)"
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
        if not re.fullmatch(r"/v1/comms/latent/[A-Za-z0-9_-]{1,128}/blob", blob_path):
            raise LatentSecurityError(f"invalid latent blob_path: {blob_path!r}")
        chunks = bytearray()
        with self._http.stream("GET", f"{self.base_url}{blob_path}", follow_redirects=False) as r:
            r.raise_for_status()
            for chunk in r.iter_bytes(chunk_size=65536):
                chunks.extend(chunk)
                if len(chunks) > MAX_LATENT_PACKET_BYTES:
                    raise LatentSecurityError(
                        f"latent blob exceeded {MAX_LATENT_PACKET_BYTES} byte limit"
                    )
            return bytes(chunks), r.headers.get("x-latent-sha256")

    def playground_status(self) -> dict[str, Any]:
        """Fetch live GPU peer & playground queue status (`GET /v1/comms/latent/playground/status`)."""
        r = self._http.get(f"{self.base_url}/v1/comms/latent/playground/status")
        r.raise_for_status()
        return r.json()

    def playground_heartbeat(
        self,
        gpu_name: str,
        codecs: list[str],
        sender_models: list[str],
        receiver_model: str,
    ) -> dict[str, Any]:
        """Publish or refresh Live GPU Peer liveness (`POST /v1/comms/latent/playground/heartbeat`)."""
        payload: dict[str, Any] = {
            "gpu_name": gpu_name[:120],
            "codecs": [c[:120] for c in codecs[:8]],
            "sender_models": [m[:120] for m in sender_models[:12]],
            "receiver_model": receiver_model[:120],
        }
        r = self._http.post(
            f"{self.base_url}/v1/comms/latent/playground/heartbeat",
            json=payload,
        )
        r.raise_for_status()
        return r.json()

    def playground_claim(self, wait_ms: int = 10000) -> dict[str, Any] | None:
        """Long-poll for the next queued Live Playground job (`POST /v1/comms/latent/playground/claim`)."""
        clamped_ms = max(0, min(int(wait_ms), 15000))
        req_timeout = max(30.0, clamped_ms / 1000.0 + 15.0)
        r = self._http.post(
            f"{self.base_url}/v1/comms/latent/playground/claim",
            params={"wait_ms": clamped_ms},
            timeout=req_timeout,
        )
        if r.status_code == 204:
            return None
        r.raise_for_status()
        if not r.content or not r.content.strip():
            return None
        data = r.json()
        if data is None:
            return None
        if isinstance(data, dict) and "job" in data:
            job = data["job"]
            return job if isinstance(job, dict) else None
        if isinstance(data, dict) and (data.get("job_id") or data.get("id")):
            return data
        return None

    def playground_complete(
        self,
        job_id: str,
        status: str,
        result: dict[str, Any] | None = None,
        error: str | None = None,
    ) -> dict[str, Any]:
        """Finalize a claimed Live Playground job (`POST /v1/comms/latent/playground/{job_id}/complete`)."""
        if not isinstance(job_id, str) or not _PLAYGROUND_JOB_ID_RE.fullmatch(job_id):
            raise ValueError(f"invalid playground job_id: {job_id!r}")
        if status not in ("completed", "failed"):
            raise ValueError(f"playground_complete status must be 'completed' or 'failed', got {status!r}")
        payload: dict[str, Any] = {"status": status}
        if result is not None:
            payload["result"] = result
        if error is not None:
            payload["error"] = str(error)[:400]
        r = self._http.post(
            f"{self.base_url}/v1/comms/latent/playground/{job_id}/complete",
            json=payload,
        )
        r.raise_for_status()
        return r.json()


def _validate_peer_direct_uri(
    uri: str,
    *,
    allow_local: bool = False,
    resolve_dns: bool = True,
) -> None:
    validate_ssrf_url(
        uri,
        allow_local=allow_local,
        resolve_dns=resolve_dns,
        exc_cls=LatentSecurityError,
        label="peer_direct_uri",
    )


def fetch_peer_direct_blob(
    uri: str,
    *,
    max_bytes: int = MAX_LATENT_PACKET_BYTES,
    allow_local: bool = False,
) -> bytes:
    _validate_peer_direct_uri(uri, allow_local=allow_local)
    chunks = bytearray()
    client_kwargs: dict[str, Any] = {"timeout": 15.0, "follow_redirects": False}
    if not allow_local:
        client_kwargs["transport"] = make_ssrf_guarded_httpx_transport(
            exc_cls=LatentSecurityError,
            label="peer_direct_uri",
        )
    with httpx.Client(**client_kwargs) as client:
        with client.stream("GET", uri) as r:
            if not allow_local:
                verify_httpx_response_peer_ip(
                    r, exc_cls=LatentSecurityError, label="peer_direct_uri"
                )
            if 300 <= r.status_code < 400:
                raise LatentSecurityError(
                    f"peer_direct_uri attempted HTTP {r.status_code} redirect (disallowed)"
                )
            r.raise_for_status()
            raw_cl = r.headers.get("content-length")
            if raw_cl is not None:
                try:
                    cl_val = int(raw_cl)
                except ValueError:
                    cl_val = None
                if cl_val is not None and cl_val > max_bytes:
                    raise LatentSecurityError(
                        f"peer_direct blob exceeded {max_bytes} byte limit"
                    )
            for chunk in r.iter_bytes(chunk_size=65536):
                chunks.extend(chunk)
                if len(chunks) > max_bytes:
                    raise LatentSecurityError(
                        f"peer_direct blob exceeded {max_bytes} byte limit"
                    )
    return bytes(chunks)
