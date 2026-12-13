"""Wave-2 S3 security & protocol remediation regression tests for neuralese-swarm."""

from __future__ import annotations

import http.server
import json
import os
import socket
import socketserver
import sys
import threading
import time
from pathlib import Path
from typing import Any

import httpx
import pytest
import torch
from nacl.signing import SigningKey

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import cli
import coop_swarm_bench as csb
import kv_interpreter
import protocol
import serve_peer as sp
from models import QWEN_RECEIVER_REPO, QWEN_V2_RECEIVER_REPO, V2_CODEC_ID
from protocol import (
    LatentSecurityError,
    PeerDirectBlobServer,
    SwarmAgentIdentity,
    SwarmCommsClient,
    _assert_keyfile_mode_0600,
    _read_keyfile_mode_0600,
    _validate_peer_direct_uri,
    encode_kv_safetensors,
    fetch_peer_direct_blob,
)


def _make_kv_blob(
    n_layers: int = 2,
    h_kv: int = 2,
    k_slots: int = 8,
    d_h: int = 16,
    *,
    metadata: dict[str, str] | None = None,
) -> tuple[bytes, str, list[int]]:
    k, v = csb.build_lazy_kv_packet(n_layers=n_layers, h_kv=h_kv, k_slots=k_slots, d_h=d_h, seed=7)
    packed = torch.stack([k[0], v[0]], dim=1).to("cpu", torch.bfloat16).contiguous()
    raw, sha = encode_kv_safetensors(packed, metadata=metadata)
    return raw, sha, list(packed.shape)


# ---------------------------------------------------------------------------
# [F5-5] SSRF / DNS-rebinding / IP pinning / room_id quoting / O_NOFOLLOW
# ---------------------------------------------------------------------------


def test_f5_5_validate_peer_direct_uri_blocks_trailing_dot_metadata_and_special_ipv6(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    # Trailing dot tricks (localhost., metadata.google.internal., *.nip.io.)
    for bad_uri in (
        "https://localhost./pkt.safetensors",
        "https://127.0.0.1.nip.io./pkt.safetensors",
        "https://metadata.google.internal./computeMetadata/v1/",
        "https://sub.metadata.google.internal/x",
        "https://[fe80::1%25lo0]/pkt.safetensors",
    ):
        with pytest.raises(LatentSecurityError):
            _validate_peer_direct_uri(bad_uri, allow_local=False)

    # Cloud metadata hostnames & IPs MUST be blocked EVEN when allow_local=True!
    for meta_uri in (
        "http://metadata.google.internal/computeMetadata/v1/",
        "http://metadata.google.internal./computeMetadata/v1/",
        "http://169.254.169.254/latest/meta-data/",
        "http://100.100.100.200/latest/meta-data/",
        "http://[fd00:ec2::254]/latest/meta-data/",
        "http://[fe80::1]/pkt",
        "http://[::ffff:169.254.169.254]/latest/meta-data/",
        "http://[64:ff9b::a9fe:a9fe]/latest/meta-data/",
    ):
        with pytest.raises(LatentSecurityError):
            _validate_peer_direct_uri(meta_uri, allow_local=True)

    # Special IPv6 ranges (NAT64, 6to4, Teredo, doc, ULA, IPv4-mapped) blocked when allow_local=False
    for bad_ip in (
        "64:ff9b::1.2.3.4",
        "64:ff9b:1::1",
        "2002:0102:0304::1",
        "2001::1",
        "2001:db8::1",
        "fc00::1",
        "fe80::1",
        "::ffff:8.8.8.8",
        "100.64.0.1",
    ):
        monkeypatch.setattr(
            socket,
            "getaddrinfo",
            lambda host, port, type=0, _ip=bad_ip: [
                (socket.AF_INET6 if ":" in _ip else socket.AF_INET, socket.SOCK_STREAM, 6, "", (_ip, port))
            ],
        )
        with pytest.raises(LatentSecurityError):
            _validate_peer_direct_uri("https://peer.example.com/pkt.safetensors", allow_local=False)

    # Strict 2000::/3 global unicast IPv6 & public IPv4 pass
    for good_ip in ("93.184.216.34", "2606:4700:4700::1111"):
        monkeypatch.setattr(
            socket,
            "getaddrinfo",
            lambda host, port, type=0, _ip=good_ip: [
                (socket.AF_INET6 if ":" in _ip else socket.AF_INET, socket.SOCK_STREAM, 6, "", (_ip, port))
            ],
        )
        pinned = _validate_peer_direct_uri("https://peer.example.com/pkt.safetensors", allow_local=False)
        assert pinned == [good_ip]


def test_f5_5_fetch_peer_direct_blob_pins_ip_and_refuses_redirects(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    # 1. Start a local PeerDirectBlobServer and verify allow_local=True succeeds via pinned IP
    srv = PeerDirectBlobServer(bind_host="127.0.0.1")
    try:
        payload = b"pinned-safetensors-payload"
        uri = srv.publish("blob.safetensors", payload)
        assert fetch_peer_direct_blob(uri, allow_local=True) == payload
    finally:
        srv.close()

    # 2. Verify HTTP 302 redirect is refused with LatentSecurityError (even with allow_local=True)
    class _RedirectHandler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            self.send_response(302)
            self.send_header("Location", "http://169.254.169.254/latest/meta-data/")
            self.end_headers()

        def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
            return

    redir_srv = socketserver.TCPServer(("127.0.0.1", 0), _RedirectHandler)
    port = redir_srv.server_address[1]
    t = threading.Thread(target=redir_srv.serve_forever, daemon=True)
    t.start()
    try:
        with pytest.raises(LatentSecurityError, match="redirect refused"):
            fetch_peer_direct_blob(f"http://127.0.0.1:{port}/evil", allow_local=True)
    finally:
        redir_srv.shutdown()
        redir_srv.server_close()

    # 3. Verify DNS rebinding cannot hijack TCP connect_tcp: second lookup is never consulted
    connected_hosts: list[str] = []
    orig_connect = protocol.httpcore.SyncBackend.connect_tcp

    def _spy_connect(self: Any, host: str, port: int, **kw: Any) -> Any:
        connected_hosts.append(host)
        raise OSError("spy stop")

    monkeypatch.setattr(protocol.httpcore.SyncBackend, "connect_tcp", _spy_connect)
    calls = {"n": 0}

    def _rebinding_getaddrinfo(host: str, port: int, type: int = 0) -> list[Any]:
        calls["n"] += 1
        ip = "93.184.216.34" if calls["n"] == 1 else "127.0.0.1"
        return [(socket.AF_INET, socket.SOCK_STREAM, 6, "", (ip, port))]

    monkeypatch.setattr(socket, "getaddrinfo", _rebinding_getaddrinfo)
    with pytest.raises(Exception):
        fetch_peer_direct_blob("https://rebind.example.com/pkt", allow_local=False)
    monkeypatch.setattr(protocol.httpcore.SyncBackend, "connect_tcp", orig_connect)
    assert connected_hosts == ["93.184.216.34"]
    assert calls["n"] == 1


def test_f5_5_room_id_url_encoded_and_keyfile_rejects_symlinks_and_loose_perms(
    tmp_path: Path,
) -> None:
    # 1. URL-encode room_id in all room path interpolations
    seen_paths: list[str] = []

    def _handler(req: httpx.Request) -> httpx.Response:
        seen_paths.append(req.url.raw_path.decode("ascii"))
        return httpx.Response(200, json={"ok": True, "messages": []})

    client = SwarmCommsClient("https://mcp.test", "jwt-1")
    client._http = httpx.Client(transport=httpx.MockTransport(_handler))
    try:
        evil_room = "swarm:../admin?x=1#frag"
        client.get_room(evil_room)
        client.join_room(evil_room)
        client.close_room(evil_room)
        client.send_room_text(evil_room, "hi")
        client.list_room_messages(evil_room)
    finally:
        client.close()

    for p in seen_paths:
        assert "swarm%3A..%2Fadmin%3Fx%3D1%23frag" in p
        assert "/admin" not in p

    # 2. O_NOFOLLOW rejects symlinks & fstat rejects group/world-readable files
    if os.name == "posix":
        real_kp = tmp_path / "real.json"
        real_kp.write_text("[1,2,3]", encoding="utf-8")
        os.chmod(real_kp, 0o600)
        assert _read_keyfile_mode_0600(real_kp) == "[1,2,3]"

        link_kp = tmp_path / "link.json"
        link_kp.symlink_to(real_kp)
        with pytest.raises(LatentSecurityError, match="symlink"):
            _assert_keyfile_mode_0600(link_kp)
        with pytest.raises(LatentSecurityError, match="symlink"):
            _read_keyfile_mode_0600(link_kp)

        os.chmod(real_kp, 0o644)
        with pytest.raises(LatentSecurityError, match="unsafe permissions"):
            _read_keyfile_mode_0600(real_kp)


# ---------------------------------------------------------------------------
# [E5-4] Automatic 401 Bearer JWT refresh + background heartbeat during jobs
# ---------------------------------------------------------------------------


def test_e5_4_comms_client_auto_refreshes_jwt_on_401(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    sk = SigningKey.generate()
    ident = SwarmAgentIdentity(
        label="peer",
        wallet="Wallet111",
        caip10="solana:mainnet:Wallet111",
        jwt="expired-jwt",
        _signing_key=sk,
        _auth_base_url="https://auth.test",
    )

    auth_headers: list[str] = []

    def _handler(req: httpx.Request) -> httpx.Response:
        auth = req.headers.get("Authorization", "")
        auth_headers.append(auth)
        if auth == "Bearer expired-jwt":
            return httpx.Response(401, json={"error": "jwt expired"})
        if req.url.path.endswith("/blob"):
            return httpx.Response(200, content=b"blob-ok")
        return httpx.Response(200, json={"rooms": [{"room_id": "swarm:ok"}]})

    refresh_calls = {"n": 0}

    def _fake_auth(sk_arg: SigningKey, label: str, auth_base_url: str = "") -> SwarmAgentIdentity:
        refresh_calls["n"] += 1
        assert sk_arg is sk
        return SwarmAgentIdentity(
            label=label,
            wallet=ident.wallet,
            caip10=ident.caip10,
            jwt=f"fresh-jwt-{refresh_calls['n']}",
            _signing_key=sk_arg,
            _auth_base_url=auth_base_url,
        )

    monkeypatch.setattr(protocol, "_authenticate_signing_key", _fake_auth)

    client = SwarmCommsClient("https://mcp.test", ident.jwt, identity=ident)
    client._http = httpx.Client(transport=httpx.MockTransport(_handler))
    try:
        rooms = client.list_rooms()
        assert rooms == [{"room_id": "swarm:ok"}]
        assert client.jwt == "fresh-jwt-1"
        assert ident.jwt == "fresh-jwt-1"
        assert refresh_calls["n"] == 1
        assert auth_headers == ["Bearer expired-jwt", "Bearer fresh-jwt-1"]

        # Simulate expiry again on streaming download_latent_blob
        client.jwt = "expired-jwt"
        blob, _ = client.download_latent_blob("/v1/comms/latent/pkt_1/blob")
        assert blob == b"blob-ok"
        assert client.jwt == "fresh-jwt-2"
        assert refresh_calls["n"] == 2
    finally:
        client.close()


def test_e5_4_serve_peer_pulses_heartbeat_during_slow_dilemma_talk_job(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    heartbeats = {"count": 0}
    completed: list[tuple[str, str]] = []

    class _FakeClient:
        identity = SwarmAgentIdentity("peer", "W1", "solana:mainnet:W1", "jwt")

        def set_latent_capabilities(self, *a: Any, **kw: Any) -> dict[str, Any]:
            return {"ok": True}

        def playground_heartbeat(self, *a: Any, **kw: Any) -> dict[str, Any]:
            heartbeats["count"] += 1
            return {"ok": True}

        def playground_claim(self, wait_ms: int = 1000) -> dict[str, Any] | None:
            return {"job_id": "pg_slow_dilemma", "mode": "dilemma_talk"}

        def playground_complete(
            self, job_id: str, status: str, result: Any = None, error: Any = None
        ) -> dict[str, Any]:
            completed.append((job_id, status))
            return {"ok": True}

    class _FakeEngine:
        gpu_name = "TestGPU"
        codec_id = V2_CODEC_ID
        anchor_family = "qwen2.5"
        kv_shape = [36, 2, 2, 64, 128]
        translator_sha256 = "a" * 64
        sender_models = ["HuggingFaceTB/SmolLM2-1.7B-Instruct"]
        receiver_model = QWEN_V2_RECEIVER_REPO

        def capability_codec_spec(self) -> dict[str, Any]:
            return {
                "codec_id": self.codec_id,
                "anchor_family": self.anchor_family,
                "kv_shape": self.kv_shape,
                "dtypes": ["bf16"],
                "rope_mode": "pre_rope",
                "translator_sha256": self.translator_sha256,
            }

    def _slow_exec(engine: Any, job: dict[str, Any]) -> dict[str, Any]:
        time.sleep(0.22)
        return {"ok": True}

    monkeypatch.setattr(sp, "execute_playground_job", _slow_exec)

    stats = sp.run_peer_daemon(
        _FakeClient(),  # type: ignore[arg-type]
        _FakeEngine(),  # type: ignore[arg-type]
        enable_playground=True,
        enable_agent_rooms=False,
        once=True,
        heartbeat_interval_secs=0.05,
    )
    assert stats["jobs_completed"] == 1
    assert completed == [("pg_slow_dilemma", "completed")]
    # Initial heartbeat (1) + at least 2 background heartbeats during the 220ms job!
    assert heartbeats["count"] >= 3


# ---------------------------------------------------------------------------
# [E5-6] serve_peer.py allow_meta parity with comms.rs:1484
# ---------------------------------------------------------------------------


def test_e5_6_serve_peer_allows_metadata_in_text_plus_latent_coop_room() -> None:
    raw_meta, sha_meta, kv_shape = _make_kv_blob(metadata={"note": "allowed-in-text-room"})

    class _FakeEngine:
        codec_id = V2_CODEC_ID
        anchor_family = "qwen2.5"
        kv_shape = [2, 2, 2, 8, 16]
        translator_sha256 = "b" * 64
        receiver_dtype = torch.bfloat16
        detector = None

        def verbalize(self, k: Any, v: Any, *, max_new_tokens: int = 80) -> dict[str, Any]:
            return {"summary": "decoded ok"}

        def generate_from_kv_slots(
            self, k: Any, v: Any, prompt: str, *, max_new_tokens: int = 80
        ) -> str:
            return "confirmed alignment"

        def encode_text(self, text: str) -> Any:
            from types import SimpleNamespace

            raw_r, sha_r, shape_r = _make_kv_blob(metadata=None)
            return SimpleNamespace(
                sender_model="HuggingFaceTB/SmolLM2-1.7B-Instruct",
                packet_sha256=sha_r,
                kv_shape=shape_r,
                packet_bytes=len(raw_r),
                raw_bytes=raw_r,
            )

    class _FakeClient:
        identity = SwarmAgentIdentity("peer", "PeerW", "solana:mainnet:PeerW", "jwt")

        def list_rooms(self) -> list[dict[str, Any]]:
            return [
                {
                    "room_id": "swarm:coop-text-enabled",
                    "kind": "swarm",
                    "allowed_modalities": ["text", "latent_packet"],
                },
                {
                    "room_id": "swarm:coop-latent-only",
                    "kind": "swarm",
                    "allowed_modalities": ["latent_packet"],
                },
            ]

        def list_room_messages(self, room_id: str, **kw: Any) -> dict[str, Any]:
            return {
                "messages": [
                    {
                        "msg_id": f"m_{room_id}",
                        "from_wallet": "solana:mainnet:SenderW",
                        "payload": {
                            "modality": "latent_packet",
                            "transport": "gcs_ephemeral",
                            "blob_path": "/v1/comms/latent/pkt_meta/blob",
                            "codec_id": V2_CODEC_ID,
                            "tensor_sha256": sha_meta,
                        },
                    }
                ]
            }

        def download_latent_blob(self, blob_path: str) -> tuple[bytes, str | None]:
            return raw_meta, sha_meta

        def init_latent_upload(self, **kw: Any) -> dict[str, Any]:
            return {"packet_id": "pkt_r", "upload_url": "https://gcs.test/up"}

        def put_gcs_resumable(self, upload_url: str, raw: bytes) -> None:
            pass

        def send_latent_packet(self, **kw: Any) -> dict[str, Any]:
            return {"msg_id": "reply_1"}

    state = sp.RoomPollState()
    events = sp.poll_agent_rooms(
        _FakeClient(),  # type: ignore[arg-type]
        _FakeEngine(),  # type: ignore[arg-type]
        state,
        max_anomaly_score=100.0,
    )
    by_room = {ev["room_id"]: ev for ev in events}
    # Text+latent `swarm:coop-*` room permits metadata (matching comms.rs:1484)
    assert by_room["swarm:coop-text-enabled"]["status"] == "replied"
    # Strict latent-only `swarm:coop-*` room still rejects __metadata__
    assert by_room["swarm:coop-latent-only"]["status"] == "rejected"
    assert "__metadata__" in by_room["swarm:coop-latent-only"]["reason"]


# ---------------------------------------------------------------------------
# [E5-2] `neuralese play --peer` room reuse/join & 403 RoomMembersOnly fallback
# ---------------------------------------------------------------------------


def test_e5_2_play_peer_falls_back_to_playground_on_403_room_members_only(
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    k_out, v_out = csb.build_lazy_kv_packet(2, 2, 8, 16, seed=11)
    kv_shape = [2, 2, 2, 8, 16]
    peer_wallet = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:PeerTarget111111111111111111111111111111"

    pg_submitted: list[dict[str, Any]] = []

    class _Mock403Client:
        def __init__(self, base_url: str, jwt: str, *, identity: Any = None) -> None:
            self.identity = identity

        def set_latent_capabilities(self, *a: Any, **kw: Any) -> dict[str, Any]:
            return {"ok": True}

        def list_rooms(self, **kw: Any) -> list[dict[str, Any]]:
            return []

        def create_room(self, **kw: Any) -> dict[str, Any]:
            return {"room_id": f"swarm:{kw['room_slug']}"}

        def init_latent_upload(self, **kw: Any) -> dict[str, Any]:
            req = httpx.Request("POST", "https://mcp.test/v1/comms/latent/init-upload")
            resp = httpx.Response(403, text="RoomMembersOnly: peer has not consented", request=req)
            raise httpx.HTTPStatusError("403 Forbidden", request=req, response=resp)

        def submit_playground_job(self, **kw: Any) -> dict[str, Any]:
            pg_submitted.append(kw)
            return {"job_id": "pg_fb_1", "status": "queued"}

        def get_playground_job(self, job_id: str, wait_ms: int = 1000) -> dict[str, Any]:
            return {
                "job_id": job_id,
                "status": "completed",
                "result": {"verbalization": "rotates N x N matrix 90 degrees clockwise"},
            }

        def close(self) -> None:
            pass

    class _FakeTranslator:
        def __call__(self, h: Any, m: Any):
            return k_out, v_out

    monkeypatch.setattr(cli, "default_device", lambda: torch.device("cpu"))
    monkeypatch.setattr(
        cli,
        "_find_codec",
        lambda url, cid: {
            "codec_id": V2_CODEC_ID,
            "anchor_family": "qwen2.5",
            "kv_shape": kv_shape,
            "receiver_model": QWEN_V2_RECEIVER_REPO,
        },
    )
    monkeypatch.setattr(cli, "_ensure_translator", lambda codec, dev: (_FakeTranslator(), "c" * 64))
    monkeypatch.setattr(cli, "_ensure_procrustes", lambda codec, repo: ([11, 15, 19, 22], None, None, {}))
    monkeypatch.setattr(cli, "load_hf_causal_lm", lambda repo, device: (object(), object()))
    monkeypatch.setattr(cli, "extract_worker_states", lambda model, tok, texts, taps: (torch.zeros(1), torch.ones(1)))
    monkeypatch.setattr(
        cli,
        "resolve_agent_identity",
        lambda *a, **kw: SwarmAgentIdentity("worker", "CallerW", "solana:mainnet:CallerW", "jwt"),
    )
    monkeypatch.setattr(cli, "SwarmCommsClient", _Mock403Client)
    monkeypatch.setattr(sys.stdin, "isatty", lambda: True)

    args = cli.build_parser().parse_args(["play", "--peer", peer_wallet, "--wait-ms", "2000"])
    cli.cmd_play(args)

    out = json.loads(capsys.readouterr().out)
    assert out["routed_via"] == "playground"
    assert out["round_trip_verified"] is True
    assert out["playground_job"]["job_id"] == "pg_fb_1"
    assert len(pg_submitted) == 1
    assert pg_submitted[0]["mode"] == "verbalize"


# ---------------------------------------------------------------------------
# [F5-2][F5-3] coop_swarm_bench peer_direct gate + V2 36L receiver + kv_interpreter argv
# ---------------------------------------------------------------------------


def test_f5_2_and_f5_3_live_coop_coordinator_gates_peer_direct_and_loads_v2_36l_receiver(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    # 1. CLI coop-worker defaults allow_peer_direct to False and accepts --allow-peer-direct
    parser = cli.build_parser()
    a_default = parser.parse_args(
        ["coop-worker", "--role", "coordinator", "--room", "swarm:coop-1", "--query", "q"]
    )
    assert a_default.allow_peer_direct is False
    a_optin = parser.parse_args(
        ["coop-worker", "--role", "coordinator", "--room", "swarm:coop-1", "--query", "q", "--allow-peer-direct"]
    )
    assert a_optin.allow_peer_direct is True

    # 2. V2 36-layer packet loads QWEN_V2_RECEIVER_REPO while peer_direct_uri is quarantined
    raw_36, sha_36, kv_shape_36 = _make_kv_blob(n_layers=36, h_kv=2, k_slots=4, d_h=16)

    class _FakeClient:
        def __init__(self, base_url: str, jwt: str) -> None:
            pass

        def set_latent_capabilities(self, *a: Any, **kw: Any) -> dict[str, Any]:
            return {"ok": True}

        def list_room_messages(self, room_id: str, **kw: Any) -> dict[str, Any]:
            return {
                "messages": [
                    {
                        "from_wallet": "solana:v2_worker",
                        "payload": {
                            "modality": "latent_packet",
                            "transport": "gcs_ephemeral",
                            "source_family": "qwen2.5",
                            "tensor_sha256": sha_36,
                            "blob_path": "/v1/comms/latent/pkt36/blob",
                        },
                    },
                    {
                        "from_wallet": "solana:ssrf_attacker",
                        "payload": {
                            "modality": "latent_packet",
                            "transport": "peer_direct",
                            "source_family": "evil",
                            "tensor_sha256": sha_36,
                            "peer_direct_uri": "http://169.254.169.254/latest/meta-data/",
                        },
                    },
                ]
            }

        def download_latent_blob(self, path: str) -> tuple[bytes, str | None]:
            return raw_36, sha_36

        def close(self) -> None:
            pass

    loaded_repos: list[str] = []

    def _forbidden_peer_direct(uri: str, **kw: Any) -> bytes:
        raise AssertionError(f"fetch_peer_direct_blob must not run when allow_peer_direct=False: {uri}")

    monkeypatch.setattr(csb, "SwarmCommsClient", _FakeClient)
    monkeypatch.setattr(csb, "fetch_peer_direct_blob", _forbidden_peer_direct)
    monkeypatch.setattr(
        csb,
        "resolve_codec_manifest",
        lambda **kw: {"codec_id": V2_CODEC_ID, "kv_shape": kv_shape_36},
    )
    monkeypatch.setattr(csb, "load_verified_translator", lambda codec, device: (None, "a" * 64))
    monkeypatch.setattr(
        csb,
        "resolve_agent_identity",
        lambda **kw: SwarmAgentIdentity("coord", "w", "solana:coord", "jwt"),
    )
    monkeypatch.setattr(
        csb,
        "load_hf_causal_lm",
        lambda repo, device: (loaded_repos.append(repo), (object(), object()))[1],
    )
    monkeypatch.setattr(csb, "score_kv_candidates", lambda q, qt, kb, vb, prompt: [4.2] * kb.shape[0])

    out = csb.run_live_coop_coordinator(
        room_id="swarm:coop-v2",
        query="Test V2",
        codec_id=V2_CODEC_ID,
    )
    assert loaded_repos == [QWEN_V2_RECEIVER_REPO]
    assert len(out["ranked"]) == 1
    assert out["ranked"][0]["sender"] == "solana:v2_worker"
    assert len(out["quarantined"]) == 1
    assert out["quarantined"][0]["sender"] == "solana:ssrf_attacker"
    assert "peer_direct_uri disabled" in out["quarantined"][0]["reason"]

    # Helper sanity check for v1 vs v2
    assert csb._resolve_receiver_repo(None, V2_CODEC_ID) == QWEN_V2_RECEIVER_REPO
    assert csb._resolve_receiver_repo(None, "v2") == QWEN_V2_RECEIVER_REPO
    assert csb._resolve_receiver_repo(None, None, n_layers=36) == QWEN_V2_RECEIVER_REPO
    assert csb._resolve_receiver_repo(None, csb.DEFAULT_CODEC_ID) == QWEN_RECEIVER_REPO

    # 3. [F5-3] kv_interpreter.main(argv) accepts argv (used by `neuralese audit-byzantine`)
    with pytest.raises(SystemExit) as exc_info:
        kv_interpreter.main(["--help"])
    assert exc_info.value.code == 0
