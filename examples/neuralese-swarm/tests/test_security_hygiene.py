"""Wave 2 + Wave 3 security hygiene & E5-2 tests for examples/neuralese-swarm.

Covers:
  1. F5-2 shared SSRF IP/host validator enforced identically in both `protocol.py`
     and `models.py` (IPv4-mapped IPv6, NAT64 64:ff9b::/96 & 64:ff9b:1::/48,
     cloud metadata hosts/IPs, RFC1918/loopback/link-local/multicast/unspecified)
     + DNS-rebinding TOCTOU transport & connected-peer-IP guard + redirect hop rejection.
  2. ML loader hygiene: `platos_key.py`, `demo_swarm_routing.py`, and
     `eval_neuralese_matrix.py` route all model loads through `load_hf_causal_lm`
     (`use_safetensors=True`, `trust_remote_code=False`, optional `OFFICIAL_HF_REVISIONS`
     / `revision=` / `SWARM_HF_REVISIONS_JSON` hook preserving local cache compatibility).
  3. E5-2 `neuralese play --peer`: invokes `POST /v1/comms/rooms/{room_id}/join`
     before sending, tolerates 404/405/409, and handles HTTP 403 (`peer_policy_denied` /
     `not_allowed`) with actionable recovery guidance and no Python traceback.
"""

from __future__ import annotations

import ast
import json
import socket
import sys
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import httpx
import pytest
import torch

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import cli as cli_mod  # noqa: E402
import models as models_mod  # noqa: E402
import platos_key as platos_mod  # noqa: E402
import protocol as proto_mod  # noqa: E402
import wire_contract as wc_mod  # noqa: E402


# ---------------------------------------------------------------------------
# 1. F5-2 Shared SSRF Validator in BOTH protocol.py and models.py
# ---------------------------------------------------------------------------

_FORBIDDEN_LITERAL_URLS = [
    "https://[::ffff:127.0.0.1]/blob",
    "https://[::ffff:169.254.169.254]/latest/meta-data/",
    "https://[64:ff9b::7f00:1]/nat64-loopback",
    "https://[64:ff9b:1::a9fe:a9fe]/nat64-local-meta",
    "https://[fd00:ec2::254]/latest/meta-data/",
    "https://169.254.169.254/latest/meta-data/",
    "https://metadata.google.internal/computeMetadata/v1/",
    "https://metadata.google.internal./computeMetadata/v1/",
    "https://metadata.goog/computeMetadata/v1/",
    "https://metadata.goog./computeMetadata/v1/",
    "https://10.0.0.1/secret",
    "https://127.0.0.1/secret",
    "https://[::1]/secret",
    "https://[fe80::1]/secret",
    "https://0.0.0.0/secret",
    "https://224.0.0.1/multicast",
]

_FORBIDDEN_DNS_IPS = [
    ("::ffff:127.0.0.1", socket.AF_INET6),
    ("::ffff:169.254.169.254", socket.AF_INET6),
    ("64:ff9b::7f00:1", socket.AF_INET6),
    ("64:ff9b:1::a9fe:a9fe", socket.AF_INET6),
    ("fd00:ec2::254", socket.AF_INET6),
    ("169.254.169.254", socket.AF_INET),
    ("10.0.0.1", socket.AF_INET),
    ("127.0.0.1", socket.AF_INET),
    ("::1", socket.AF_INET6),
    ("fe80::1", socket.AF_INET6),
    ("224.0.0.1", socket.AF_INET),
    ("ff02::1", socket.AF_INET6),
]


def test_f5_2_shared_ssrf_validator_rejects_literals_and_metadata_in_protocol_and_models() -> None:
    for url in _FORBIDDEN_LITERAL_URLS:
        with pytest.raises(proto_mod.LatentSecurityError):
            proto_mod._validate_peer_direct_uri(url, allow_local=False)
        with pytest.raises(ValueError):
            models_mod._validate_https_hop(url, resolve_dns=False)


def test_f5_2_shared_ssrf_validator_rejects_dns_resolved_forbidden_ips_in_protocol_and_models(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    for bad_ip, family in _FORBIDDEN_DNS_IPS:
        monkeypatch.setattr(
            socket,
            "getaddrinfo",
            lambda host, port, type=0, _ip=bad_ip, _fam=family: [
                (_fam, socket.SOCK_STREAM, 6, "", (_ip, 443))
            ],
        )
        with pytest.raises(proto_mod.LatentSecurityError, match="forbidden IP"):
            proto_mod._validate_peer_direct_uri("https://peer.example.com/kv.safetensors")
        with pytest.raises(ValueError, match="forbidden IP"):
            models_mod._validate_https_hop(
                "https://objects.githubusercontent.com/artifact.safetensors",
                resolve_dns=True,
            )

    # Public IP passes both validators
    monkeypatch.setattr(
        socket,
        "getaddrinfo",
        lambda host, port, type=0: [
            (socket.AF_INET, socket.SOCK_STREAM, 6, "", ("140.82.114.4", 443))
        ],
    )
    proto_mod._validate_peer_direct_uri("https://peer.example.com/kv.safetensors")
    ok_url = "https://objects.githubusercontent.com/artifact.safetensors"
    assert models_mod._validate_https_hop(ok_url, resolve_dns=True) == ok_url


def test_f5_2_toctou_transport_and_peer_ip_check_block_rebinding_and_bad_redirects(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    # 1. DNS rebinding right at TCP connect_tcp MUST raise before opening any socket
    create_conn_called = False

    def _boom_create_connection(*args: Any, **kwargs: Any) -> Any:
        nonlocal create_conn_called
        create_conn_called = True
        raise AssertionError("socket.create_connection must not be called for forbidden IP")

    monkeypatch.setattr(socket, "create_connection", _boom_create_connection)
    transport = wc_mod.make_ssrf_guarded_httpx_transport(
        exc_cls=proto_mod.LatentSecurityError,
        label="peer_direct_uri",
    )
    for rebind_ip, fam in [
        ("::ffff:127.0.0.1", socket.AF_INET6),
        ("64:ff9b::7f00:1", socket.AF_INET6),
        ("169.254.169.254", socket.AF_INET),
        ("10.0.0.1", socket.AF_INET),
    ]:
        monkeypatch.setattr(
            socket,
            "getaddrinfo",
            lambda host, port, type=0, _ip=rebind_ip, _fam=fam: [
                (_fam, socket.SOCK_STREAM, 6, "", (_ip, 443))
            ],
        )
        with pytest.raises(proto_mod.LatentSecurityError, match="forbidden IP"):
            transport._pool._network_backend.connect_tcp("peer.example.com", 443)
    assert create_conn_called is False

    # 2. Connected socket peer IP defense-in-depth check rejects forbidden peername
    for bad_peer in ("169.254.169.254", "::ffff:127.0.0.1", "64:ff9b::7f00:1", "10.0.0.1"):
        fake_stream = SimpleNamespace(get_extra_info=lambda key, _ip=bad_peer: (_ip, 443) if key == "peername" else None)
        fake_resp = SimpleNamespace(extensions={"network_stream": fake_stream})
        with pytest.raises(ValueError, match="forbidden IP"):
            wc_mod.verify_httpx_response_peer_ip(fake_resp, exc_cls=ValueError, label="artifact url")

    # 3. ensure_verified_artifact rejects redirect hops pointing to metadata/private IPs without fallback
    monkeypatch.setattr(
        socket,
        "getaddrinfo",
        lambda host, port, type=0: [
            (socket.AF_INET, socket.SOCK_STREAM, 6, "", ("140.82.114.4", 443))
        ],
    )
    redirect_transport = httpx.MockTransport(
        lambda req: httpx.Response(
            302,
            headers={"Location": "https://169.254.169.254/latest/meta-data/"},
            request=req,
        )
    )
    monkeypatch.setattr(
        models_mod,
        "make_ssrf_guarded_httpx_transport",
        lambda **kwargs: redirect_transport,
    )
    with pytest.raises(ValueError, match="forbidden IP"):
        models_mod.ensure_verified_artifact(
            url="https://github.com/org/repo/releases/download/v1/test.safetensors",
            expected_sha256="a" * 64,
            filename="test.safetensors",
            cache_dir=tmp_path,
        )


# ---------------------------------------------------------------------------
# 2. ML Loader Hygiene & Optional HF Revision Pinning
# ---------------------------------------------------------------------------

def test_ml_loader_hygiene_ast_and_safetensors_enforcement(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    # AST audit: platos_key.py, demo_swarm_routing.py, and eval_neuralese_matrix.py
    # MUST NOT contain any raw `.from_pretrained(...)` calls; all must go via `load_hf_causal_lm`.
    for filename in ("platos_key.py", "demo_swarm_routing.py", "eval_neuralese_matrix.py"):
        src = (ROOT / filename).read_text(encoding="utf-8")
        tree = ast.parse(src, filename=filename)
        raw_from_pretrained = [
            node.lineno
            for node in ast.walk(tree)
            if isinstance(node, ast.Call)
            and isinstance(node.func, ast.Attribute)
            and node.func.attr == "from_pretrained"
        ]
        assert raw_from_pretrained == [], (
            f"{filename} has unguarded .from_pretrained() calls at lines {raw_from_pretrained}"
        )
        load_calls = [
            node.lineno
            for node in ast.walk(tree)
            if isinstance(node, ast.Call)
            and isinstance(node.func, ast.Name)
            and node.func.id == "load_hf_causal_lm"
        ]
        assert load_calls, f"{filename} must route HF model loads through load_hf_causal_lm"

    # Runtime verification through load_hf_causal_lm & platos_key.cache_anchor_boundary_states
    recorded: dict[str, list[dict[str, Any]]] = {"cfg": [], "tok": [], "model": []}

    class _DummyModel:
        config = SimpleNamespace(hidden_size=8)

        def to(self, dev: Any) -> "_DummyModel":
            return self

        def eval(self) -> "_DummyModel":
            return self

        def __call__(self, input_ids: torch.Tensor, attention_mask: torch.Tensor, **kw: Any) -> Any:
            b, t = input_ids.shape
            hs = [torch.zeros((b, t, 8), dtype=torch.float32) for _ in range(24)]
            return SimpleNamespace(hidden_states=hs)

    class _DummyTok:
        pad_token_id = 0
        eos_token = "<eos>"
        padding_side = "left"

        def encode(self, text: str, add_special_tokens: bool = False) -> list[int]:
            return [1, 2]

        def __call__(self, text: str, **kw: Any) -> dict[str, Any]:
            return {
                "input_ids": [1, 2, 3, 4],
                "offset_mapping": [(0, 3), (3, 7), (7, 10), (10, len(text))],
            }

    class _FakeCfg:
        @classmethod
        def from_pretrained(cls, repo: str, **kw: Any) -> Any:
            recorded["cfg"].append(dict(kw))
            return SimpleNamespace()

    class _FakeTok:
        @classmethod
        def from_pretrained(cls, repo: str, **kw: Any) -> Any:
            recorded["tok"].append(dict(kw))
            return _DummyTok()

    class _FakeModelCls:
        @classmethod
        def from_pretrained(cls, repo: str, **kw: Any) -> Any:
            recorded["model"].append(dict(kw))
            return _DummyModel()

    monkeypatch.setattr(models_mod, "AutoConfig", _FakeCfg)
    monkeypatch.setattr(models_mod, "AutoTokenizer", _FakeTok)
    monkeypatch.setattr(models_mod, "AutoModelForCausalLM", _FakeModelCls)
    monkeypatch.delenv("SWARM_HF_REVISIONS_JSON", raising=False)
    monkeypatch.setattr(models_mod, "OFFICIAL_HF_REVISIONS", {})

    # 1. platos_key.cache_anchor_boundary_states routes via load_hf_causal_lm -> safetensors + no remote code
    maps, states, d_tgt = platos_mod.cache_anchor_boundary_states(
        ["def f(x):\n    return x + 1\n"],
        anchor_repo="HuggingFaceTB/SmolLM2-1.7B-Instruct",
        anchor_layers=[11, 15],
        device="cpu",
    )
    assert d_tgt == 8 and len(maps) == 1 and len(states) == 1
    assert recorded["cfg"][-1] == {"trust_remote_code": False}
    assert recorded["tok"][-1] == {"trust_remote_code": False}
    assert recorded["model"][-1]["use_safetensors"] is True
    assert recorded["model"][-1]["trust_remote_code"] is False
    assert "revision" not in recorded["model"][-1]  # local cache compatibility when unpinned!

    # 2. Explicit revision= param pins config, tokenizer, and model
    models_mod.load_hf_causal_lm("org/pinned", device="cpu", revision="deadbeef01")
    assert recorded["cfg"][-1]["revision"] == "deadbeef01"
    assert recorded["tok"][-1]["revision"] == "deadbeef01"
    assert recorded["model"][-1]["revision"] == "deadbeef01"

    # 3. OFFICIAL_HF_REVISIONS hook pins cleanly when populated
    monkeypatch.setattr(models_mod, "OFFICIAL_HF_REVISIONS", {"org/hooked": "cafebabe02"})
    models_mod.load_hf_causal_lm("org/hooked", device="cpu")
    assert recorded["model"][-1]["revision"] == "cafebabe02"

    # 4. SWARM_HF_REVISIONS_JSON env override takes precedence over OFFICIAL_HF_REVISIONS
    monkeypatch.setenv("SWARM_HF_REVISIONS_JSON", json.dumps({"org/hooked": "99887766"}))
    models_mod.load_hf_causal_lm("org/hooked", device="cpu")
    assert recorded["model"][-1]["revision"] == "99887766"


# ---------------------------------------------------------------------------
# 3. E5-2 `neuralese play --peer` room /join & clean HTTP 403 recovery
# ---------------------------------------------------------------------------

def test_e5_2_comms_client_join_room_route() -> None:
    seen: list[tuple[str, str]] = []

    def _handler(req: httpx.Request) -> httpx.Response:
        seen.append((req.method, req.url.path))
        return httpx.Response(200, json={"room_id": "swarm:neuralese-1234abcd", "joined": True})

    client = proto_mod.SwarmCommsClient("https://mcp.swarm.tips", "hdr.pld.sig")
    client._http = httpx.Client(transport=httpx.MockTransport(_handler))
    try:
        res = client.join_room("swarm:neuralese-1234abcd")
        assert res["joined"] is True
        assert seen == [("POST", "/v1/comms/rooms/swarm:neuralese-1234abcd/join")]
    finally:
        client.close()


def _make_403_error(url: str, error_code: str, message: str) -> httpx.HTTPStatusError:
    req = httpx.Request("POST", url)
    resp = httpx.Response(
        403,
        json={"error": error_code, "message": message, "retryable": False},
        request=req,
    )
    return httpx.HTTPStatusError("403 Forbidden", request=req, response=resp)


@pytest.mark.parametrize(
    ("fail_on", "error_code"),
    [
        ("init_latent_upload", "peer_policy_denied"),
        ("send_latent_packet", "not_allowed"),
    ],
)
def test_e5_2_play_peer_calls_join_room_and_handles_403_with_actionable_recovery(
    monkeypatch: pytest.MonkeyPatch,
    fail_on: str,
    error_code: str,
) -> None:
    peer_wallet = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:LivePeerWallet11111111111111111111111111111"
    kv_shape = [2, 2, 2, 16, 16]
    k_out = torch.ones((1, 2, 2, 16, 16), dtype=torch.bfloat16)
    v_out = torch.ones((1, 2, 2, 16, 16), dtype=torch.bfloat16)
    call_order: list[str] = []

    class _Mock403PlayClient:
        def __init__(self, base_url: str, jwt: str, *, identity: Any = None) -> None:
            self.closed = False

        def set_latent_capabilities(self, *a: Any, **kw: Any) -> dict[str, Any]:
            call_order.append("set_latent_capabilities")
            return {"ok": True}

        def create_room(self, **kw: Any) -> dict[str, Any]:
            call_order.append("create_room")
            return {"room_id": f"swarm:{kw['room_slug']}"}

        def join_room(self, room_id: str) -> dict[str, Any]:
            call_order.append(f"join_room:{room_id}")
            return {"room_id": room_id, "joined": True}

        def init_latent_upload(self, **kw: Any) -> dict[str, Any]:
            call_order.append("init_latent_upload")
            if fail_on == "init_latent_upload":
                raise _make_403_error(
                    "https://mcp.swarm.tips/v1/comms/latent/init-upload",
                    error_code,
                    "sender is not authorized under recipient accept_policy (RoomMembersOnly)",
                )
            return {"packet_id": "pkt_1", "upload_url": "https://storage.googleapis.com/up"}

        def put_gcs_resumable(self, upload_url: str, raw_bytes: bytes) -> None:
            call_order.append("put_gcs_resumable")

        def send_latent_packet(self, **kw: Any) -> dict[str, Any]:
            call_order.append("send_latent_packet")
            if fail_on == "send_latent_packet":
                raise _make_403_error(
                    f"https://mcp.swarm.tips/v1/comms/rooms/{kw['room_id']}/messages",
                    error_code,
                    "sender is not authorized under recipient accept_policy (RoomMembersOnly)",
                )
            return {"msg_id": "msg_1"}

        def close(self) -> None:
            self.closed = True

    class _FakeTranslator:
        def __call__(self, h: Any, m: Any) -> tuple[torch.Tensor, torch.Tensor]:
            return k_out, v_out

    monkeypatch.setattr(cli_mod, "default_device", lambda: torch.device("cpu"))
    monkeypatch.setattr(
        cli_mod,
        "_find_codec",
        lambda url, cid: {
            "codec_id": models_mod.V2_CODEC_ID,
            "anchor_family": "qwen2.5",
            "kv_shape": kv_shape,
            "receiver_model": models_mod.QWEN_V2_RECEIVER_REPO,
        },
    )
    monkeypatch.setattr(cli_mod, "_ensure_translator", lambda codec, dev: (_FakeTranslator(), "c" * 64))
    monkeypatch.setattr(cli_mod, "_ensure_procrustes", lambda codec, repo: ([11, 15, 19, 22], None, None, {}))
    monkeypatch.setattr(cli_mod, "load_hf_causal_lm", lambda repo, device: (object(), object()))
    monkeypatch.setattr(cli_mod, "extract_worker_states", lambda model, tok, texts, taps: (torch.zeros(1), torch.ones(1)))
    monkeypatch.setattr(
        cli_mod,
        "resolve_agent_identity",
        lambda *a, **kw: proto_mod.SwarmAgentIdentity(
            label="worker",
            wallet="LocalCallerWallet111",
            caip10="solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:LocalCallerWallet111",
            jwt="hdr.pld.sig",
        ),
    )
    monkeypatch.setattr(cli_mod, "SwarmCommsClient", _Mock403PlayClient)
    monkeypatch.setattr(sys.stdin, "isatty", lambda: True)

    parser = cli_mod.build_parser()
    parsed = parser.parse_args(["play", "--peer", peer_wallet])

    with pytest.raises(SystemExit) as exc_info:
        cli_mod.cmd_play(parsed)

    msg = str(exc_info.value)
    assert "HTTP 403" in msg
    assert error_code in msg
    assert "agent_send_rfq" in msg
    assert "--allowed-peers" in msg
    assert "/join" in msg
    assert "https://swarm.tips/neuralese#playground" in msg

    # Verify join_room was attempted BEFORE init_latent_upload!
    join_idx = next(i for i, c in enumerate(call_order) if c.startswith("join_room:swarm:neuralese-"))
    init_idx = call_order.index("init_latent_upload")
    assert join_idx < init_idx


def test_e5_2_try_join_room_tolerates_legacy_404_and_already_joined_409() -> None:
    for status in (404, 405, 409):
        def _join(room_id: str, _s: int = status) -> dict[str, Any]:
            req = httpx.Request("POST", f"https://mcp.swarm.tips/v1/comms/rooms/{room_id}/join")
            resp = httpx.Response(_s, json={"error": "not_found"}, request=req)
            raise httpx.HTTPStatusError(f"HTTP {_s}", request=req, response=resp)

        client = SimpleNamespace(join_room=_join)
        cli_mod._try_join_room(
            client,
            "swarm:neuralese-deadbeef",
            target_caip10="solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:Peer111",
        )
