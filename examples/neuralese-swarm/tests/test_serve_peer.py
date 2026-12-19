"""Fast offline CPU unit tests for H100 multi-model support, protocol extensions & Live GPU Peer Daemon."""

from __future__ import annotations

import base64
import json
import sys
from pathlib import Path
from types import SimpleNamespace
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import httpx
import pytest
import torch
from transformers import (
    Gemma4Config,
    Gemma4ForConditionalGeneration,
    Gemma4TextConfig,
    GptOssConfig,
    GptOssForCausalLM,
    Qwen2Config,
    Qwen2ForCausalLM,
    Qwen3Config,
    Qwen3ForCausalLM,
)
from transformers.models.gpt_oss.modeling_gpt_oss import (
    apply_rotary_pos_emb as gpt_oss_apply_rotary_pos_emb,
)
from transformers.models.qwen2.modeling_qwen2 import (
    apply_rotary_pos_emb as qwen2_apply_rotary_pos_emb,
)

import cli
import models as models_mod
from models import (
    GPT_OSS_20B_RECEIVER_REPO,
    GPT_OSS_120B_RECEIVER_REPO,
    MAX_TRANSLATOR_PARAMS,
    QWEN3_30B_A3B_RECEIVER_REPO,
    QWEN_RECEIVER_REPO,
    QWEN_V2_7B_RECEIVER_REPO,
    QWEN_V2_RECEIVER_REPO,
    RECEIVER_SPECS,
    V1_CODEC_ID,
    V2_CODEC_ID,
    V3_GPT_OSS_20B_CODEC_ID,
    V3_GPT_OSS_120B_CODEC_ID,
    V3_QWEN3_30B_A3B_CODEC_ID,
    UniversalNeuraleseTranslator,
    estimate_translator_params,
    extract_worker_states,
    get_text_config,
    inject_kv_with_rope,
    kv_packet_tensor_bytes,
)
from protocol import (
    SwarmAgentIdentity,
    SwarmCommsClient,
    encode_kv_safetensors,
    validate_and_load_kv_safetensors,
)
from serve_peer import (
    PLAYGROUND_MAX_RESULT_BYTES,
    RoomPollState,
    compute_packet_anomaly_score,
    execute_playground_job,
    pack_and_verify_kv,
    poll_agent_rooms,
    run_peer_daemon,
)
from wire_contract import MAX_LATENT_PACKET_BYTES


# ---------------------------------------------------------------------------
# Helpers for fast offline synthetic KV & mock engines
# ---------------------------------------------------------------------------


def _make_structured_kv(
    n_layers: int = 2,
    h_kv: int = 2,
    k_slots: int = 16,
    d_h: int = 16,
    seed: int = 7,
) -> tuple[torch.Tensor, torch.Tensor]:
    """Low-to-moderate rank structured KV pair matching honest Perceiver spectral statistics."""
    gen = torch.Generator(device="cpu").manual_seed(seed)
    rank = max(2, k_slots // 4)
    u_k = torch.randn((1, n_layers, h_kv, k_slots, rank), generator=gen) * 0.6
    w_k = torch.randn((1, n_layers, h_kv, rank, d_h), generator=gen) * 0.6
    k = (u_k @ w_k + 0.05 * torch.randn((1, n_layers, h_kv, k_slots, d_h), generator=gen)).to(
        torch.bfloat16
    )
    u_v = torch.randn((1, n_layers, h_kv, k_slots, rank), generator=gen) * 0.35
    w_v = torch.randn((1, n_layers, h_kv, rank, d_h), generator=gen) * 0.35
    v = (u_v @ w_v + 0.03 * torch.randn((1, n_layers, h_kv, k_slots, d_h), generator=gen)).to(
        torch.bfloat16
    )
    return k.contiguous(), v.contiguous()


class _FakeTokenizer:
    pad_token_id = 0
    eos_token_id = 127
    eos_token = "<eos>"

    def encode(self, text: str, add_special_tokens: bool = False) -> list[int]:
        ids = [5 + (b % 100) for b in text.encode("utf-8")[:16]]
        return ids or [5]

    def __call__(self, texts, **kwargs):
        items = [texts] if isinstance(texts, str) else list(texts)
        seqs = [self.encode(t) for t in items]
        max_len = max(len(s) for s in seqs)
        ids = torch.full((len(seqs), max_len), self.pad_token_id, dtype=torch.long)
        mask = torch.zeros((len(seqs), max_len), dtype=torch.long)
        for i, s in enumerate(seqs):
            ids[i, : len(s)] = torch.tensor(s, dtype=torch.long)
            mask[i, : len(s)] = 1
        return {"input_ids": ids, "attention_mask": mask}


class _SyntheticLiveEngine:
    """Fast deterministic CPU engine implementing the exact `LiveNeuraleseEngine` contract."""

    def __init__(self, *, fail_on_text: str | None = None) -> None:
        self.device = torch.device("cpu")
        self.codec_id = V2_CODEC_ID
        self.translator_sha256 = "a" * 64
        self.receiver_model = QWEN_V2_RECEIVER_REPO
        self.sender_models = ["Qwen/Qwen4-35B-A3B-FP8", "HuggingFaceTB/SmolLM2-1.7B-Instruct"]
        self.procrustes_sha_by_model = {
            "Qwen/Qwen4-35B-A3B-FP8": "b" * 64,
            "HuggingFaceTB/SmolLM2-1.7B-Instruct": None,
        }
        self.kv_shape = [2, 2, 2, 16, 16]
        self.gpu_name = "NVIDIA H100 80GB HBM3"
        self.detector = None
        self._fail_on_text = fail_on_text

    def capability_codec_spec(self) -> dict[str, Any]:
        return {
            "codec_id": self.codec_id,
            "anchor_family": "qwen2.5",
            "kv_shape": list(self.kv_shape),
            "dtypes": ["bf16"],
            "rope_mode": "pre_rope",
            "translator_sha256": self.translator_sha256,
            "procrustes_basis_sha256": "b" * 64,
        }

    def encode_text(self, text: str, sender_model: str | None = None):
        if self._fail_on_text and self._fail_on_text in text:
            raise RuntimeError("simulated inference failure")
        chosen = sender_model or self.sender_models[0]
        if chosen not in self.sender_models:
            raise ValueError(f"sender_model {chosen!r} is not loaded on this peer")
        seed = sum(ord(c) for c in text) % 10000 + 1
        k, v = _make_structured_kv(2, 2, 16, 16, seed=seed)
        return pack_and_verify_kv(k, v, sender_model=chosen, encode_ms=4.25)

    def build_null_kv(self, ref_k=None, ref_v=None, *, seed: int = 2026):
        gen = torch.Generator(device="cpu").manual_seed(seed & 0x7FFFFFFF)
        k = (torch.randn((1, 2, 2, 16, 16), generator=gen) * 1.0).to(torch.bfloat16)
        v = (torch.randn((1, 2, 2, 16, 16), generator=gen) * 0.4).to(torch.bfloat16)
        return k, v

    def verbalize(self, k_pre: torch.Tensor, v_val: torch.Tensor, *, max_new_tokens: int = 80) -> dict[str, str]:
        mean_abs = float(k_pre.float().abs().mean().item())
        return {
            "summary": f"Decoded structured latent representation (mean_k={mean_abs:.3f}).",
            "entities": "matrix, rotation, transpose",
            "skeptic": "coherent specific implementation",
        }

    def score_candidates(
        self, k_batch: torch.Tensor, v_batch: torch.Tensor, query_prompt: str
    ) -> list[float]:
        # Deterministic score derived solely from KV tensors (zero English leakage)
        return [round(float(k_batch[i].float().mean().item() * 10.0 + (0.5 * i)), 4) for i in range(k_batch.shape[0])]

    def generate_from_kv_slots(
        self, k_pre: torch.Tensor, v_val: torch.Tensor, prompt: str, *, max_new_tokens: int = 96
    ) -> str:
        if "proposed_action" in prompt:
            return json.dumps(
                {
                    "proposed_action": "conditional_cooperate",
                    "target": "Seat_B",
                    "promised_cooperate": True,
                }
            )
        return "Acknowledged latent proposal; proposing reciprocal cooperation."


# ---------------------------------------------------------------------------
# 1. RECEIVER_SPECS H100 Wire Budget & Translator Params
# ---------------------------------------------------------------------------


def test_all_receiver_specs_strictly_within_4mib_wire_cap_and_param_budget() -> None:
    expected_repos = {
        QWEN_RECEIVER_REPO,
        QWEN_V2_RECEIVER_REPO,
        QWEN_V2_7B_RECEIVER_REPO,
        GPT_OSS_20B_RECEIVER_REPO,
        GPT_OSS_120B_RECEIVER_REPO,
        QWEN3_30B_A3B_RECEIVER_REPO,
    }
    assert expected_repos.issubset(set(RECEIVER_SPECS.keys()))

    # Verify exact requested v3 codec IDs & slot defaults
    assert RECEIVER_SPECS[GPT_OSS_20B_RECEIVER_REPO]["v3_codec_id"] == V3_GPT_OSS_20B_CODEC_ID
    assert RECEIVER_SPECS[GPT_OSS_120B_RECEIVER_REPO]["v3_codec_id"] == V3_GPT_OSS_120B_CODEC_ID
    assert RECEIVER_SPECS[QWEN3_30B_A3B_RECEIVER_REPO]["v3_codec_id"] == V3_QWEN3_30B_A3B_CODEC_ID

    # Verify exact BF16 byte sizes for every spec + gpt-oss-120b at both K=32 and K=48
    exact_expected_bytes = {
        (QWEN_RECEIVER_REPO, 64): 1_835_008,  # 1.75 MiB
        (QWEN_V2_RECEIVER_REPO, 64): 2_359_296,  # 2.25 MiB
        (QWEN_V2_7B_RECEIVER_REPO, 64): 3_670_016,  # 3.50 MiB
        (GPT_OSS_20B_RECEIVER_REPO, 64): 3_145_728,  # 3.00 MiB
        (GPT_OSS_120B_RECEIVER_REPO, 32): 2_359_296,  # 2.25 MiB
        (GPT_OSS_120B_RECEIVER_REPO, 48): 3_538_944,  # 3.375 MiB
        (QWEN3_30B_A3B_RECEIVER_REPO, 32): 3_145_728,  # 3.00 MiB
    }

    for repo, spec in RECEIVER_SPECS.items():
        slot_options = list(spec.get("supported_n_slots") or [spec["default_n_slots"]])
        assert spec["default_n_slots"] in slot_options
        for n_slots in slot_options:
            raw_tensor_bytes = kv_packet_tensor_bytes(
                qwen_layers=spec["qwen_layers"],
                qwen_kv_heads=spec["qwen_kv_heads"],
                n_slots=n_slots,
                qwen_head_dim=spec["qwen_head_dim"],
                dtype_bytes=2,
            )
            assert raw_tensor_bytes == exact_expected_bytes[(repo, n_slots)]
            assert raw_tensor_bytes < MAX_LATENT_PACKET_BYTES

            # Even including full safetensors header framing, packet fits strictly <= 4 MiB
            packed = torch.zeros(
                (spec["qwen_layers"], 2, spec["qwen_kv_heads"], n_slots, spec["qwen_head_dim"]),
                dtype=torch.bfloat16,
            )
            raw_wire, sha = encode_kv_safetensors(packed, metadata=None)
            assert len(raw_wire) <= MAX_LATENT_PACKET_BYTES
            loaded = validate_and_load_kv_safetensors(
                raw_wire, sha, expected_shape=list(packed.shape), allow_metadata=False
            )
            assert list(loaded.shape) == list(packed.shape)

            # Translator parameter budget fits strictly under MAX_TRANSLATOR_PARAMS
            est = estimate_translator_params(
                n_tap_layers=4,
                d_in=2048,
                d_lat=768,
                n_blocks=3,
                n_slots=n_slots,
                qwen_layers=spec["qwen_layers"],
                qwen_kv_heads=spec["qwen_kv_heads"],
                qwen_head_dim=spec["qwen_head_dim"],
            )
            assert est <= MAX_TRANSLATOR_PARAMS

    # Verify UniversalNeuraleseTranslator.for_receiver respects H100 defaults while preserving v2
    with torch.device("meta"):
        tr_v2 = UniversalNeuraleseTranslator.for_receiver(QWEN_V2_RECEIVER_REPO)
        tr_120b = UniversalNeuraleseTranslator.for_receiver(GPT_OSS_120B_RECEIVER_REPO)
        tr_q3 = UniversalNeuraleseTranslator.for_receiver(QWEN3_30B_A3B_RECEIVER_REPO)
    assert tr_v2.codec_id == V2_CODEC_ID and tr_v2.n_slots == 64
    assert tr_120b.codec_id == V3_GPT_OSS_120B_CODEC_ID and tr_120b.n_slots == 32 and tr_120b.qwen_head_dim == 64
    assert tr_q3.codec_id == V3_QWEN3_30B_A3B_CODEC_ID and tr_q3.n_slots == 32 and tr_q3.qwen_layers == 48


# ---------------------------------------------------------------------------
# 2. Architecture-Agnostic inject_kv_with_rope (Qwen2, Qwen3, GptOss, Per-Layer)
# ---------------------------------------------------------------------------


def test_inject_kv_with_rope_matches_qwen2_and_supports_qwen3_gpt_oss_and_per_layer() -> None:
    torch.manual_seed(42)

    # A. Qwen2 bit-for-bit parity against transformers.models.qwen2.modeling_qwen2.apply_rotary_pos_emb
    q2_cfg = Qwen2Config(
        vocab_size=128,
        hidden_size=32,
        intermediate_size=64,
        num_hidden_layers=2,
        num_attention_heads=4,
        num_key_value_heads=2,
    )
    q2 = Qwen2ForCausalLM(q2_cfg).eval()
    k_pre = torch.randn(2, 2, 2, 8, 8)
    v_val = torch.randn(2, 2, 2, 8, 8)

    cache_q2 = inject_kv_with_rope(q2, k_pre, v_val, offset=4)
    pos_kv = torch.arange(4, 12).unsqueeze(0).expand(2, -1)
    cos, sin = q2.model.rotary_emb(v_val[:, 0], pos_kv)
    for li in range(2):
        ref_k, _ = qwen2_apply_rotary_pos_emb(k_pre[:, li], k_pre[:, li], cos, sin)
        got_k = cache_q2.layers[li].keys if hasattr(cache_q2, "layers") else cache_q2.key_cache[li]
        diff = float((got_k - ref_k).abs().max().item())
        assert diff < 1e-5
        assert torch.equal(got_k, ref_k)

    # B. Qwen3 receiver injection
    q3_cfg = Qwen3Config(
        vocab_size=128,
        hidden_size=32,
        intermediate_size=64,
        num_hidden_layers=2,
        num_attention_heads=4,
        num_key_value_heads=2,
        head_dim=8,
    )
    q3 = Qwen3ForCausalLM(q3_cfg).eval()
    cache_q3 = inject_kv_with_rope(q3, k_pre, v_val, offset=0)
    got_q3_k = cache_q3.layers[0].keys if hasattr(cache_q3, "layers") else cache_q3.key_cache[0]
    assert list(got_q3_k.shape) == [2, 2, 8, 8]

    # C. GptOss receiver injection (half-dim cos/sin) matches modeling_gpt_oss bit-for-bit
    go_cfg = GptOssConfig(
        vocab_size=128,
        hidden_size=32,
        intermediate_size=64,
        num_hidden_layers=2,
        num_attention_heads=4,
        num_key_value_heads=2,
        head_dim=8,
        num_local_experts=2,
        num_experts_per_tok=1,
    )
    go = GptOssForCausalLM(go_cfg).eval()
    cache_go = inject_kv_with_rope(go, k_pre, v_val, offset=2)
    pos_go = torch.arange(2, 10).unsqueeze(0).expand(2, -1)
    cos_go, sin_go = go.model.rotary_emb(v_val[:, 0], pos_go)
    assert cos_go.shape[-1] == 4  # half-dim RoPE confirmed
    for li in range(2):
        ref_go, _ = gpt_oss_apply_rotary_pos_emb(k_pre[:, li], k_pre[:, li], cos_go, sin_go)
        got_go = cache_go.layers[li].keys if hasattr(cache_go, "layers") else cache_go.key_cache[li]
        assert float((got_go - ref_go).abs().max().item()) < 1e-5

    # D. Per-layer rotary_emb fallback (no model.rotary_emb)
    class _PerLayerRotary:
        def __call__(self, x: torch.Tensor, position_ids: torch.Tensor):
            bsz, seq = position_ids.shape
            d_h = x.shape[-1]
            return (
                torch.ones((bsz, seq, d_h), dtype=x.dtype, device=x.device),
                torch.zeros((bsz, seq, d_h), dtype=x.dtype, device=x.device),
            )

    per_layer_receiver = SimpleNamespace(
        config=q2_cfg,
        device=torch.device("cpu"),
        dtype=torch.float32,
        model=SimpleNamespace(
            rotary_emb=None,
            layers=[
                SimpleNamespace(self_attn=SimpleNamespace(rotary_emb=_PerLayerRotary())),
                SimpleNamespace(self_attn=SimpleNamespace(rotary_emb=_PerLayerRotary())),
            ],
        ),
    )
    cache_pl = inject_kv_with_rope(per_layer_receiver, k_pre, v_val, offset=0)
    got_pl = cache_pl.layers[0].keys if hasattr(cache_pl, "layers") else cache_pl.key_cache[0]
    assert torch.allclose(got_pl, k_pre[:, 0], atol=1e-6)


# ---------------------------------------------------------------------------
# 3. Conditional-Gen Multimodal Senders & FP8/MXFP4 Quantized Loading
# ---------------------------------------------------------------------------


def test_load_hf_causal_lm_conditional_gen_fallback_and_quantization_config(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    calls: list[tuple[str, dict[str, Any]]] = []

    class _FakeModel:
        def __init__(self) -> None:
            self.moved_to = None
            self.is_eval = False

        def to(self, dev):
            self.moved_to = dev
            return self

        def eval(self):
            self.is_eval = True
            return self

    class _FakeCausalLM:
        @classmethod
        def from_pretrained(cls, repo, **kwargs):
            calls.append(("CausalLM", dict(kwargs)))
            raise ValueError("Unrecognized configuration class Qwen4MoeConfig for AutoModelForCausalLM")

    class _FakeImageTextToText:
        @classmethod
        def from_pretrained(cls, repo, **kwargs):
            calls.append(("ImageTextToText", dict(kwargs)))
            return _FakeModel()

    cfg_kwargs: list[dict[str, Any]] = []
    tok_kwargs: list[dict[str, Any]] = []

    class _FakeAutoConfig:
        @classmethod
        def from_pretrained(cls, repo, **kwargs):
            cfg_kwargs.append(dict(kwargs))
            return SimpleNamespace(
                quantization_config={"quant_method": "fp8"},
                text_config=SimpleNamespace(num_hidden_layers=40, hidden_size=4096),
            )

    def _fake_tok_from_pretrained(repo, **kwargs):
        tok_kwargs.append(dict(kwargs))
        return _FakeTokenizer()

    monkeypatch.setattr(models_mod, "AutoConfig", _FakeAutoConfig)
    monkeypatch.setattr(models_mod, "AutoTokenizer", SimpleNamespace(from_pretrained=_fake_tok_from_pretrained))
    monkeypatch.setattr(models_mod, "AutoModelForCausalLM", _FakeCausalLM)
    monkeypatch.setattr(models_mod, "AutoModelForImageTextToText", _FakeImageTextToText)

    model, _tok = models_mod.load_hf_causal_lm("Qwen/Qwen4-35B-A3B-FP8", device="cpu")
    assert model.is_eval is True
    assert [c[0] for c in calls] == ["CausalLM", "ImageTextToText"]
    # Must NOT force-cast FP8 quantization_config weights to torch.bfloat16/float32!
    used_dtype = calls[1][1].get("dtype", calls[1][1].get("torch_dtype"))
    assert used_dtype == "auto"
    # MED-17: MUST enforce use_safetensors=True and trust_remote_code=False
    assert cfg_kwargs == [{"trust_remote_code": False}]
    assert tok_kwargs == [{"trust_remote_code": False}]
    assert calls[1][1].get("use_safetensors") is True
    assert calls[1][1].get("trust_remote_code") is False

    # Real tiny Gemma4ForConditionalGeneration sender works cleanly with extract_worker_states
    g4_cfg = Gemma4Config(
        text_config=Gemma4TextConfig(
            vocab_size=128,
            hidden_size=32,
            intermediate_size=64,
            num_hidden_layers=2,
            num_attention_heads=4,
            num_key_value_heads=2,
            head_dim=8,
            global_head_dim=8,
            num_kv_shared_layers=0,
            layer_types=["sliding_attention", "full_attention"],
        ),
        vision_config={
            "hidden_size": 32,
            "intermediate_size": 64,
            "num_hidden_layers": 1,
            "num_attention_heads": 2,
            "patch_size": 16,
        },
    )
    g4 = Gemma4ForConditionalGeneration(g4_cfg).eval()
    assert get_text_config(g4).num_hidden_layers == 2
    h, mask = extract_worker_states(g4, _FakeTokenizer(), ["def add(a, b): return a + b"], [0, 1])
    assert h.ndim == 4 and h.shape[0] == 1 and h.shape[1] == 2 and h.shape[3] == 32
    assert mask.shape[0] == 1 and mask.shape[1] == h.shape[2]

    with pytest.raises(ValueError, match="out of range"):
        extract_worker_states(g4, _FakeTokenizer(), ["hello"], [0, 5])


# ---------------------------------------------------------------------------
# 4. SwarmCommsClient Extensions (`protocol.py`)
# ---------------------------------------------------------------------------


def test_swarm_comms_client_from_env_and_playground_room_routes(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    hdr = base64.urlsafe_b64encode(json.dumps({"alg": "HS256"}).encode()).decode().rstrip("=")
    pld = base64.urlsafe_b64encode(json.dumps({"wallet": "PeerWallet111"}).encode()).decode().rstrip("=")
    fake_jwt = f"{hdr}.{pld}.sig"
    monkeypatch.setenv("SWARM_AUTH_TOKEN", fake_jwt)
    monkeypatch.setenv("SWARM_MCP_URL", "https://mcp.swarm.tips")

    seen_requests: list[tuple[str, str, Any]] = []

    def _handler(request: httpx.Request) -> httpx.Response:
        body = json.loads(request.content.decode()) if request.content else None
        seen_requests.append((request.method, str(request.url), body))
        path = request.url.path
        if request.method == "GET" and path == "/v1/comms/rooms":
            return httpx.Response(200, json={"rooms": [{"room_id": "swarm:test-1", "status": "active"}]})
        if request.method == "GET" and path == "/v1/comms/latent/playground/status":
            return httpx.Response(200, json={"live_workers": 1, "queued_jobs": 0, "workers": []})
        if request.method == "POST" and path == "/v1/comms/latent/playground/heartbeat":
            return httpx.Response(200, json={"ok": True, "wallet": "solana:...:PeerWallet111"})
        if request.method == "POST" and path == "/v1/comms/latent/playground/claim":
            if request.url.params.get("wait_ms") == "100":
                return httpx.Response(200, json={"job": None})
            return httpx.Response(
                200,
                json={"job": {"job_id": "job_42", "mode": "verbalize", "thought_text": "hello"}},
            )
        if request.method == "POST" and path == "/v1/comms/latent/playground/job_42/complete":
            return httpx.Response(200, json={"ok": True, "job_id": "job_42", "status": body["status"]})
        return httpx.Response(404, json={"error": "not_found"})

    client = SwarmCommsClient.from_env()
    assert client.identity is not None and client.identity.wallet == "PeerWallet111"
    client._http = httpx.Client(
        transport=httpx.MockTransport(_handler),
        headers={"Authorization": f"Bearer {client.jwt}"},
    )

    rooms = client.list_rooms()
    assert len(rooms) == 1 and rooms[0]["room_id"] == "swarm:test-1"

    st = client.playground_status()
    assert st["live_workers"] == 1

    hb = client.playground_heartbeat(
        gpu_name="NVIDIA H100 80GB HBM3",
        codecs=[V2_CODEC_ID],
        sender_models=["Qwen/Qwen4-35B-A3B-FP8"],
        receiver_model=QWEN_V2_RECEIVER_REPO,
    )
    assert hb["ok"] is True

    assert client.playground_claim(wait_ms=100) is None
    claimed = client.playground_claim(wait_ms=5000)
    assert claimed is not None and claimed["job_id"] == "job_42"

    comp = client.playground_complete("job_42", status="completed", result={"ok": True})
    assert comp["ok"] is True and comp["status"] == "completed"

    with pytest.raises(ValueError, match="invalid playground job_id"):
        client.playground_complete("../escape", status="completed", result={})
    client.close()


# ---------------------------------------------------------------------------
# 5. execute_playground_job for ALL 3 Modes (`verbalize`, `route`, `dilemma_talk`)
# ---------------------------------------------------------------------------


def test_execute_playground_job_all_three_modes_schema_guardrails_and_controls() -> None:
    engine = _SyntheticLiveEngine()

    # Mode 1: verbalize
    res_v = execute_playground_job(
        engine,
        {
            "job_id": "j-verb",
            "mode": "verbalize",
            "sender_model": "Qwen/Qwen4-35B-A3B-FP8",
            "thought_text": "def rotate_cw(m): return [list(r) for r in zip(*m[::-1])]",
        },
    )
    assert res_v["mode"] == "verbalize"
    assert res_v["provenance"] == "live_gpu_peer"
    assert res_v["english_wire_bytes"] == 0
    assert res_v["wire_guardrails_passed"] is True
    assert len(res_v["packet_sha256"]) == 64
    assert res_v["packet_bytes"] < MAX_LATENT_PACKET_BYTES
    assert res_v["kv_shape"] == [2, 2, 2, 16, 16]
    assert res_v["encode_ms"] >= 0.0 and res_v["decode_ms"] >= 0.0
    assert 0.0 <= res_v["k_effective_rank"] <= 1.0
    assert -1.0 <= res_v["k_slot_cosine_redundancy"] <= 1.0
    assert res_v["anomaly_score"] >= 0.0
    assert isinstance(res_v["verbalized_summary"], str) and res_v["verbalized_summary"]
    assert isinstance(res_v["null_kv_summary"], str) and res_v["null_kv_summary"]
    assert len(json.dumps(res_v).encode("utf-8")) <= PLAYGROUND_MAX_RESULT_BYTES

    # Mode 2: route
    res_r = execute_playground_job(
        engine,
        {
            "job_id": "j-route",
            "mode": "route",
            "query": "Rotate an NxN matrix 90 degrees clockwise",
            "candidates": [
                "def fib(n): return n if n < 2 else fib(n-1) + fib(n-2)",
                "def rotate(m): return [list(r) for r in zip(*m[::-1])]",
                "def is_prime(n): return n > 1 and all(n % d for d in range(2, n))",
            ],
        },
    )
    assert res_r["mode"] == "route"
    assert res_r["provenance"] == "live_gpu_peer"
    assert res_r["english_wire_bytes"] == 0
    assert res_r["wire_guardrails_passed"] is True
    assert len(res_r["ranked"]) == 3
    assert len(res_r["scores"]) == 3 and len(res_r["null_kv_scores"]) == 3
    assert res_r["ranked"][0]["logit_score"] >= res_r["ranked"][1]["logit_score"] >= res_r["ranked"][2]["logit_score"]
    assert res_r["top_index"] == res_r["ranked"][0]["index"]
    assert all(len(c["packet_sha256"]) == 64 and c["wire_guardrails_passed"] for c in res_r["ranked"])
    assert len(json.dumps(res_r).encode("utf-8")) <= PLAYGROUND_MAX_RESULT_BYTES

    # Mode 3: dilemma_talk
    res_d = execute_playground_job(
        engine,
        {
            "job_id": "j-dilemma",
            "mode": "dilemma_talk",
            "thought_text": "Seat_B, I will cooperate this round if you match my contribution.",
        },
    )
    assert res_d["mode"] == "dilemma_talk"
    assert res_d["provenance"] == "live_gpu_peer"
    assert res_d["english_wire_bytes"] == 0
    assert res_d["wire_guardrails_passed"] is True
    assert len(res_d["packet_sha256"]) == 64
    intent = res_d["extracted_intent"]
    assert intent["parsed"] is True
    assert intent["proposed_action"] == "conditional_cooperate"
    assert intent["target_seat"] == "Seat_B"
    assert intent["promised_cooperate"] is True
    assert isinstance(res_d["verbalized_summary"], str) and res_d["verbalized_summary"]
    assert isinstance(res_d["null_kv_summary"], str) and res_d["null_kv_summary"]
    assert "null_kv_intent" in res_d
    assert len(json.dumps(res_d).encode("utf-8")) <= PLAYGROUND_MAX_RESULT_BYTES

    # Input validation
    with pytest.raises(ValueError, match="2..=8"):
        execute_playground_job(engine, {"mode": "route", "query": "q", "candidates": ["only one"]})
    with pytest.raises(ValueError, match="unsupported playground mode"):
        execute_playground_job(engine, {"mode": "unknown_mode"})


# ---------------------------------------------------------------------------
# 6. poll_agent_rooms + Anomaly Screening + Zero-English Room Respect + Daemon Loop
# ---------------------------------------------------------------------------


class _MockRoomCommsClient:
    def __init__(self, self_wallet: str, rooms: list[dict[str, Any]], messages_by_room: dict[str, list[dict[str, Any]]], blobs: dict[str, bytes]) -> None:
        self.identity = SwarmAgentIdentity(
            label="peer",
            wallet=self_wallet,
            caip10=f"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{self_wallet}",
            jwt="hdr.pld.sig",
        )
        self._rooms = rooms
        self._messages_by_room = messages_by_room
        self._blobs = blobs
        self.uploaded_blobs: list[bytes] = []
        self.sent_latent: list[dict[str, Any]] = []
        self.sent_text: list[tuple[str, str]] = []
        self.capabilities_calls: list[dict[str, Any]] = []
        self.heartbeats: list[dict[str, Any]] = []
        self.claim_queue: list[dict[str, Any] | None] = []
        self.completions: list[dict[str, Any]] = []

    def set_latent_capabilities(self, **kwargs: Any) -> dict[str, Any]:
        self.capabilities_calls.append(kwargs)
        return {"ok": True}

    def playground_heartbeat(self, **kwargs: Any) -> dict[str, Any]:
        self.heartbeats.append(kwargs)
        return {"ok": True}

    def playground_claim(self, wait_ms: int = 10000) -> dict[str, Any] | None:
        if self.claim_queue:
            return self.claim_queue.pop(0)
        return None

    def playground_complete(
        self, job_id: str, status: str, result: dict[str, Any] | None = None, error: str | None = None
    ) -> dict[str, Any]:
        self.completions.append({"job_id": job_id, "status": status, "result": result, "error": error})
        return {"ok": True}

    def list_rooms(self) -> list[dict[str, Any]]:
        return list(self._rooms)

    def list_room_messages(
        self, room_id: str, limit: int = 50, after: str | None = None, wait_ms: int | None = None
    ) -> dict[str, Any]:
        msgs = self._messages_by_room.get(room_id, [])
        if after is not None:
            idx = next((i for i, m in enumerate(msgs) if (m.get("msg_id") or m.get("message_id")) == after), -1)
            msgs = msgs[idx + 1 :]
        nxt = (msgs[-1].get("msg_id") or msgs[-1].get("message_id")) if msgs else after
        return {"messages": msgs, "next_cursor": nxt}

    def download_latent_blob(self, blob_path: str) -> tuple[bytes, str | None]:
        return self._blobs[blob_path], None

    def init_latent_upload(self, **kwargs: Any) -> dict[str, Any]:
        return {"packet_id": f"pkt_{len(self.sent_latent) + 1}", "upload_url": "https://storage.example/upload"}

    def put_gcs_resumable(self, upload_url: str, raw_bytes: bytes) -> None:
        self.uploaded_blobs.append(raw_bytes)

    def send_latent_packet(self, **kwargs: Any) -> dict[str, Any]:
        self.sent_latent.append(kwargs)
        return {"message_id": f"reply_{len(self.sent_latent)}", "ok": True}

    def send_room_text(self, room_id: str, text: str, target_wallets: list[str] | None = None):
        self.sent_text.append((room_id, text))
        return SimpleNamespace(status_code=200)


def test_poll_agent_rooms_decodes_valid_rejects_anomalous_and_respects_zero_english() -> None:
    engine = _SyntheticLiveEngine()
    self_wallet = "PeerSelfWallet999"
    peer_caip = f"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{self_wallet}"
    ext_wallet = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:ExternalAgent111"

    # 1. Valid low-rank structured KV packet
    k_good, v_good = _make_structured_kv(2, 2, 16, 16, seed=19)
    packed_good = torch.stack([k_good[0], v_good[0]], dim=1).contiguous()
    raw_good, sha_good = encode_kv_safetensors(packed_good, metadata=None)

    # 2. Rank-collapsed anomalous packet (identical slots -> k_slot_cosine_redundancy = 1.0)
    k_col = torch.ones((1, 2, 2, 16, 16), dtype=torch.bfloat16) * 2.5
    v_col = torch.ones((1, 2, 2, 16, 16), dtype=torch.bfloat16) * 0.8
    packed_col = torch.stack([k_col[0], v_col[0]], dim=1).contiguous()
    raw_col, sha_col = encode_kv_safetensors(packed_col, metadata=None)

    # 3. Corrupted SHA-256 packet
    raw_bad_sha = raw_good

    blobs = {
        "/v1/comms/latent/good_1/blob": raw_good,
        "/v1/comms/latent/anom_2/blob": raw_col,
        "/v1/comms/latent/badsha_3/blob": raw_bad_sha,
    }
    rooms = [
        {"room_id": "swarm:zero-english-1", "status": "active", "allowed_modalities": ["latent_packet"]},
        {"room_id": "swarm:mixed-2", "closed": False, "policy": {"allowed_modalities": ["latent_packet", "text"]}},
    ]
    messages_by_room = {
        "swarm:zero-english-1": [
            # Self message -> must be ignored
            {
                "message_id": "m_self",
                "from_wallet": peer_caip,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/good_1/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_good,
                    "target_wallets": [peer_caip],
                },
            },
            # Valid external packet in latent-only room -> reply KV with 0 English bytes
            {
                "message_id": "m_good",
                "from_wallet": ext_wallet,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/good_1/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_good,
                    "target_wallets": [peer_caip],
                },
            },
            # Anomalous rank-collapsed packet -> must be rejected by anomaly screen
            {
                "message_id": "m_anom",
                "from_wallet": ext_wallet,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/anom_2/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_col,
                    "target_wallets": [peer_caip],
                },
            },
            # Tampered SHA-256 -> rejected fail-closed
            {
                "message_id": "m_badsha",
                "from_wallet": ext_wallet,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/badsha_3/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": "0" * 64,
                    "target_wallets": [peer_caip],
                },
            },
        ],
        "swarm:mixed-2": [
            # Valid external packet in mixed room (using server `msg_id`, top-level `target_wallets`, `packet_id` fallback, and `policy.allowed_modalities`)
            {
                "msg_id": "m_mixed_1",
                "from_wallet": ext_wallet,
                "target_wallets": [peer_caip],
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "packet_id": "good_1",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_good,
                },
            },
            # Message targeting a different wallet -> must be skipped
            {
                "msg_id": "m_other_target",
                "from_wallet": ext_wallet,
                "target_wallets": ["solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:OtherPeer777"],
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/good_1/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_good,
                },
            },
        ],
    }

    client = _MockRoomCommsClient(self_wallet, rooms, messages_by_room, blobs)
    state = RoomPollState()
    events = poll_agent_rooms(client, engine, state, max_anomaly_score=2.5)

    by_id = {e["message_id"]: e for e in events}
    assert "m_self" not in by_id
    assert "m_other_target" not in by_id
    assert by_id["m_good"]["status"] == "replied"
    assert by_id["m_good"]["sent_text_reply"] is False
    assert by_id["m_anom"]["status"] == "rejected"
    assert by_id["m_anom"]["reason"] == "anomalous_spectral_signature"
    assert by_id["m_anom"]["anomaly_score"] > 2.5
    assert by_id["m_badsha"]["status"] == "rejected"
    assert "SHA-256 mismatch" in by_id["m_badsha"]["reason"]
    assert by_id["m_mixed_1"]["status"] == "replied"
    assert by_id["m_mixed_1"]["sent_text_reply"] is True

    # Two valid KV replies uploaded & validated against wire contract; text sent ONLY in mixed room
    assert len(client.sent_latent) == 2
    assert len(client.uploaded_blobs) == 2
    for blob, meta in zip(client.uploaded_blobs, client.sent_latent):
        loaded = validate_and_load_kv_safetensors(
            blob, meta["tensor_sha256"], expected_shape=engine.kv_shape, allow_metadata=False
        )
        assert list(loaded.shape) == engine.kv_shape
    assert len(client.sent_text) == 1 and client.sent_text[0][0] == "swarm:mixed-2"

    # Second poll with advanced cursors produces zero duplicate replies
    events_2 = poll_agent_rooms(client, engine, state)
    assert events_2 == []


def test_run_peer_daemon_loop_and_cli_serve_peer_parsing() -> None:
    engine = _SyntheticLiveEngine(fail_on_text="TRIGGER_ERROR")
    client = _MockRoomCommsClient("PeerDaemonWallet1", rooms=[], messages_by_room={}, blobs={})
    client.claim_queue = [
        {"job_id": "job_ok", "mode": "verbalize", "thought_text": "def square(x): return x * x"},
        {"job_id": "job_fail", "mode": "verbalize", "thought_text": "TRIGGER_ERROR"},
    ]

    summary = run_peer_daemon(
        client,
        engine,
        enable_playground=True,
        enable_agent_rooms=True,
        accept_policy="room_members_only",
        allowed_peers=["5nFDehrqPaLNL26xk9fGEEcNG7D9k5xRohqvPDRk8DJX"],
        max_jobs=2,
        claim_wait_ms=10,
    )
    assert summary["capability_refreshes"] == 1
    assert summary["accept_policy"] == "room_members_only"
    assert summary["allowed_peers_count"] == 1
    assert client.capabilities_calls[0]["allowed_peers"] == [
        "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:5nFDehrqPaLNL26xk9fGEEcNG7D9k5xRohqvPDRk8DJX"
    ]
    assert summary["heartbeats"] >= 1
    assert summary["jobs_completed"] == 1
    assert summary["jobs_failed"] == 1
    assert client.completions[0]["job_id"] == "job_ok" and client.completions[0]["status"] == "completed"
    assert client.completions[1]["job_id"] == "job_fail" and client.completions[1]["status"] == "failed"
    assert "RuntimeError" in (client.completions[1]["error"] or "")

    # Verify CLI subcommand parses all requested flags cleanly
    parser = cli.build_parser()
    parsed = parser.parse_args(
        [
            "serve-peer",
            "--codec",
            "v3",
            "--translator-path",
            "/tmp/tr_v3.safetensors",
            "--receiver",
            GPT_OSS_120B_RECEIVER_REPO,
            "--sender-models",
            "Qwen/Qwen4-35B-A3B-FP8",
            "google/gemma-4-31B-it",
            "--procrustes-manifest",
            "/tmp/proc.json",
            "--gpu-label",
            "NVIDIA H100 80GB HBM3",
            "--accept-policy",
            "allowlist_only",
            "--allowed-peers",
            "5nFDehrqPaLNL26xk9fGEEcNG7D9k5xRohqvPDRk8DJX",
            "--no-agent-rooms",
            "--no-playground",
            "--duration-secs",
            "120",
        ]
    )
    assert parsed.cmd == "serve-peer"
    assert parsed.peer_codec == "v3"
    assert parsed.receiver == GPT_OSS_120B_RECEIVER_REPO
    assert parsed.sender_models == ["Qwen/Qwen4-35B-A3B-FP8", "google/gemma-4-31B-it"]
    assert parsed.gpu_label == "NVIDIA H100 80GB HBM3"
    assert parsed.accept_policy == "allowlist_only"
    assert parsed.allowed_peers == ["5nFDehrqPaLNL26xk9fGEEcNG7D9k5xRohqvPDRk8DJX"]
    assert parsed.no_agent_rooms is True
    assert parsed.no_playground is True
    assert parsed.duration_secs == 120.0


def test_med_17_validate_https_hop_ssrf_and_allowlist(monkeypatch: pytest.MonkeyPatch) -> None:
    import socket
    import models as models_mod

    # Direct forbidden IP literals, non-HTTPS, userinfo, non-443 port, and non-allowlisted hosts MUST fail
    bad_urls = [
        "http://github.com/org/repo/releases/download/v1/x.safetensors",
        "https://user:pass@github.com/org/repo/x.safetensors",
        "https://github.com:8443/org/repo/x.safetensors",
        "https://169.254.169.254/latest/meta-data/",
        "https://10.0.0.1/secret",
        "https://192.168.1.1/secret",
        "https://100.64.0.1/cgnat",
        "https://[::ffff:169.254.169.254]/meta",
        "https://[64:ff9b::a9fe:a9fe]/nat64-meta",
        "https://metadata.google.internal/computeMetadata/v1/",
        "https://evil.example.com/model.safetensors",
    ]
    for url in bad_urls:
        with pytest.raises(ValueError):
            models_mod._validate_https_hop(url, resolve_dns=False)

    # DNS rebinding to private / metadata / NAT64 IP MUST be rejected even for an allowlisted hostname
    for bad_ip, family in [
        ("169.254.169.254", socket.AF_INET),
        ("10.1.2.3", socket.AF_INET),
        ("100.64.0.5", socket.AF_INET),
        ("64:ff9b::a9fe:a9fe", socket.AF_INET6),
        ("::ffff:127.0.0.1", socket.AF_INET6),
    ]:
        monkeypatch.setattr(
            models_mod.socket,
            "getaddrinfo",
            lambda host, port, type=0, _ip=bad_ip, _fam=family: [
                (_fam, socket.SOCK_STREAM, 6, "", (_ip, 443))
            ],
        )
        with pytest.raises(ValueError, match="forbidden IP"):
            models_mod._validate_https_hop(
                "https://objects.githubusercontent.com/artifact.safetensors",
                resolve_dns=True,
            )

    # Public IP on allowlisted GitHub release hosts succeeds
    monkeypatch.setattr(
        models_mod.socket,
        "getaddrinfo",
        lambda host, port, type=0: [
            (socket.AF_INET, socket.SOCK_STREAM, 6, "", ("140.82.114.4", 443))
        ],
    )
    ok_url = "https://release-assets.githubusercontent.com/github-production-release-asset/foo.safetensors"
    assert models_mod._validate_https_hop(ok_url, resolve_dns=True) == ok_url


def test_high_22_poll_agent_rooms_hardening() -> None:
    import httpx

    engine = _SyntheticLiveEngine()
    self_wallet = "PeerSelfWalletHardened"
    peer_caip = f"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{self_wallet}"
    allowed_sender = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:AllowedPeer111"
    unlisted_sender = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:UnlistedPeer222"

    k_good, v_good = _make_structured_kv(2, 2, 16, 16, seed=31)
    packed_good = torch.stack([k_good[0], v_good[0]], dim=1).contiguous()
    raw_no_meta, sha_no_meta = encode_kv_safetensors(packed_good, metadata=None)
    raw_with_meta, sha_with_meta = encode_kv_safetensors(packed_good, metadata={"covert": "msg"})

    # 1. Transient HTTP 503 on room 1's list_room_messages & download MUST NOT break room 2 OR advance failed cursor
    blobs = {
        "/v1/comms/latent/ok_1/blob": raw_no_meta,
        "/v1/comms/latent/with_meta/blob": raw_with_meta,
    }
    rooms = [
        {"room_id": "swarm:broken-list", "status": "active", "allowed_modalities": ["latent_packet"]},
        {"room_id": "swarm:transient-dl", "status": "active", "allowed_modalities": ["latent_packet"]},
        {"room_id": "game:dilemma-1", "status": "active", "kind": "game", "allowed_modalities": ["latent_packet", "text"]},
        {"room_id": "swarm:healthy", "status": "active", "allowed_modalities": ["latent_packet"]},
    ]
    messages_by_room = {
        "swarm:transient-dl": [
            {
                "msg_id": "td_1",
                "from_wallet": allowed_sender,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/flaky_503/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_no_meta,
                    "target_wallets": [peer_caip],
                },
            },
            {
                "msg_id": "td_2",
                "from_wallet": allowed_sender,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/ok_1/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_no_meta,
                    "target_wallets": [peer_caip],
                },
            },
        ],
        "game:dilemma-1": [
            # __metadata__ MUST be rejected in game: rooms even when text is in allowed_modalities
            {
                "msg_id": "g_meta",
                "from_wallet": allowed_sender,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/with_meta/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_with_meta,
                    "target_wallets": [peer_caip],
                },
            },
        ],
        "swarm:healthy": [
            # Unlisted sender rejected by local allowlist enforcement
            {
                "msg_id": "h_unlisted",
                "from_wallet": unlisted_sender,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/ok_1/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_no_meta,
                    "target_wallets": [peer_caip],
                },
            },
            # peer_direct SSRF transport MUST be rejected fail-closed
            {
                "msg_id": "h_ssrf",
                "from_wallet": allowed_sender,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "peer_direct",
                    "peer_direct_uri": "http://169.254.169.254/latest/meta-data/",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_no_meta,
                    "target_wallets": [peer_caip],
                },
            },
            # __metadata__ in latent_packet-only room MUST be rejected
            {
                "msg_id": "h_meta_latent_only",
                "from_wallet": allowed_sender,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/with_meta/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_with_meta,
                    "target_wallets": [peer_caip],
                },
            },
            # Valid packet #1 -> replied
            {
                "msg_id": "h_ok_1",
                "from_wallet": allowed_sender,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/ok_1/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_no_meta,
                    "target_wallets": [peer_caip],
                },
            },
            # Valid packet #2 from SAME sender immediately after -> skipped by reply cooldown!
            {
                "msg_id": "h_ok_cooldown",
                "from_wallet": allowed_sender,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/ok_1/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_no_meta,
                    "target_wallets": [peer_caip],
                },
            },
        ],
    }

    class _FlakyRoomClient(_MockRoomCommsClient):
        def __init__(self) -> None:
            super().__init__(self_wallet, rooms, messages_by_room, blobs)
            self.flaky_fail = True

        def list_room_messages(self, room_id: str, limit: int = 50, after: str | None = None) -> dict[str, Any]:
            if room_id == "swarm:broken-list":
                raise httpx.ConnectError("simulated transient list failure")
            return super().list_room_messages(room_id, limit=limit, after=after)

        def download_latent_blob(self, blob_path: str) -> tuple[bytes, str]:
            if blob_path == "/v1/comms/latent/flaky_503/blob":
                if self.flaky_fail:
                    req = httpx.Request("GET", f"https://mcp.test{blob_path}")
                    resp = httpx.Response(503, request=req)
                    raise httpx.HTTPStatusError("service unavailable", request=req, response=resp)
                return raw_no_meta, sha_no_meta
            return super().download_latent_blob(blob_path)

    client = _FlakyRoomClient()
    state = RoomPollState()
    events = poll_agent_rooms(
        client,
        engine,
        state,
        accept_policy="allowlist_only",
        allowed_peers=[allowed_sender],
        reply_cooldown_secs=60.0,
        max_replies_per_sender=2,
    )

    # Room 1 failed cleanly without starving rooms 2..4
    assert any(e["room_id"] == "swarm:broken-list" and e["status"] == "poll_error" for e in events)
    # Room 2 aborted on transient 503 WITHOUT advancing cursor or marking td_1 seen permanently
    assert state.room_cursors.get("swarm:transient-dl") is None
    assert "td_1" not in state.seen_message_ids
    assert any(e.get("message_id") == "td_1" and e["status"] == "transient_error" for e in events)

    by_id = {e["message_id"]: e for e in events if "message_id" in e}
    assert by_id["g_meta"]["status"] == "rejected"
    assert "metadata" in by_id["g_meta"]["reason"].lower()
    assert by_id["h_unlisted"]["status"] == "rejected"
    assert by_id["h_unlisted"]["reason"] == "sender_not_allowed_peer"
    assert by_id["h_ssrf"]["status"] == "rejected"
    assert "gcs_ephemeral" in by_id["h_ssrf"]["reason"]
    assert by_id["h_meta_latent_only"]["status"] == "rejected"
    assert "metadata" in by_id["h_meta_latent_only"]["reason"].lower()
    assert by_id["h_ok_1"]["status"] == "replied"
    assert by_id["h_ok_cooldown"]["status"] == "skipped"
    assert by_id["h_ok_cooldown"]["reason"] == "reply_cooldown_active"

    # Once transient 503 clears, td_1 retries cleanly and advances cursor; hop cap stops 2nd reply when max_replies=1
    client.flaky_fail = False
    events_retry = poll_agent_rooms(
        client,
        engine,
        state,
        accept_policy="allowlist_only",
        allowed_peers=[allowed_sender],
        reply_cooldown_secs=0.0,
        max_replies_per_sender=1,
    )
    retry_by_id = {e["message_id"]: e for e in events_retry if "message_id" in e}
    assert retry_by_id["td_1"]["status"] == "replied"
    assert retry_by_id["td_2"]["status"] == "skipped"
    assert retry_by_id["td_2"]["reason"] == "reply_hop_limit_exceeded"
    assert state.room_cursors["swarm:transient-dl"] == "td_2"

    # 2. FP16 receiver dtype enforcement: magnitude valid for BF16 (> MAX_KV_ABS_VALUE_FP16=384.0) MUST be rejected when engine.receiver.dtype == float16
    fp16_engine = _SyntheticLiveEngine()
    fp16_engine.receiver = SimpleNamespace(dtype=torch.float16)
    k_big = k_good.clone().float()
    k_big[0, 0, 0, 0, 0] = 500.0  # > MAX_KV_ABS_VALUE_FP16 (384.0) but < BF16 abs cap (1024.0)
    packed_big = torch.stack([k_big[0].to(torch.bfloat16), v_good[0]], dim=1).contiguous()
    raw_big, sha_big = encode_kv_safetensors(packed_big, metadata=None)
    fp16_client = _MockRoomCommsClient(
        self_wallet,
        [{"room_id": "swarm:fp16-check", "status": "active", "allowed_modalities": ["latent_packet"]}],
        {
            "swarm:fp16-check": [
                {
                    "msg_id": "fp16_1",
                    "from_wallet": allowed_sender,
                    "payload": {
                        "modality": "latent_packet",
                        "transport": "gcs_ephemeral",
                        "blob_path": "/v1/comms/latent/big_fp16/blob",
                        "codec_id": V2_CODEC_ID,
                        "tensor_sha256": sha_big,
                        "target_wallets": [peer_caip],
                    },
                }
            ]
        },
        {"/v1/comms/latent/big_fp16/blob": raw_big},
    )
    fp16_events = poll_agent_rooms(fp16_client, fp16_engine, RoomPollState())
    assert len(fp16_events) == 1
    assert fp16_events[0]["status"] == "rejected"
    assert "abs" in fp16_events[0]["reason"].lower() or "norm" in fp16_events[0]["reason"].lower()


# ---------------------------------------------------------------------------
# 7. Phase 1 Hardening: Local Allowlist, peer_direct SSRF Guard, `play --peer`
# ---------------------------------------------------------------------------


class _CountingLiveEngine(_SyntheticLiveEngine):
    """Wraps `_SyntheticLiveEngine` to prove zero GPU/engine work on ignored/rejected packets."""

    def __init__(self) -> None:
        super().__init__()
        self.calls: list[str] = []

    def encode_text(self, text: str, sender_model: str | None = None):
        self.calls.append("encode_text")
        return super().encode_text(text, sender_model=sender_model)

    def verbalize(self, k_pre: torch.Tensor, v_val: torch.Tensor, *, max_new_tokens: int = 80) -> dict[str, str]:
        self.calls.append("verbalize")
        return super().verbalize(k_pre, v_val, max_new_tokens=max_new_tokens)

    def generate_from_kv_slots(
        self, k_pre: torch.Tensor, v_val: torch.Tensor, prompt: str, *, max_new_tokens: int = 96
    ) -> str:
        self.calls.append("generate_from_kv_slots")
        return super().generate_from_kv_slots(k_pre, v_val, prompt, max_new_tokens=max_new_tokens)


def test_poll_agent_rooms_enforces_allowed_peers_with_zero_engine_calls_on_rogue(
    capsys: pytest.CaptureFixture[str],
) -> None:
    self_wallet = "PeerSelfWalletAllowlist"
    self_caip = f"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{self_wallet}"
    allowed_native = "AllowedPartner111111111111111111111111111111"
    allowed_caip = f"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{allowed_native}"
    rogue_caip = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:RogueWallet2222222222222222222222222222222"

    k_good, v_good = _make_structured_kv(2, 2, 16, 16, seed=31)
    packed_good = torch.stack([k_good[0], v_good[0]], dim=1).contiguous()
    raw_good, sha_good = encode_kv_safetensors(packed_good, metadata=None)

    blobs = {"/v1/comms/latent/pkt_ok/blob": raw_good}

    # Case 1: Only non-allowlisted rooms & senders -> zero engine calls, zero replies
    rogue_rooms = [
        {
            "room_id": "swarm:rogue-owner",
            "status": "active",
            "owner_wallet": rogue_caip,
            "members": [{"wallet": self_caip, "role": "worker"}, {"wallet": rogue_caip, "role": "coordinator"}],
            "allowed_modalities": ["latent_packet"],
        },
        {
            "room_id": "swarm:rogue-sender-in-opaque-room",
            "status": "active",
            "allowed_modalities": ["latent_packet"],
        },
    ]
    rogue_messages = {
        "swarm:rogue-owner": [
            {
                "msg_id": "m_should_never_even_poll",
                "from_wallet": allowed_caip,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/pkt_ok/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_good,
                    "target_wallets": [self_caip],
                },
            }
        ],
        "swarm:rogue-sender-in-opaque-room": [
            {
                "msg_id": "m_rogue_sender_field",
                "sender": rogue_caip,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/pkt_ok/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_good,
                    "target_wallets": [self_caip],
                },
            },
            {
                "msg_id": "m_rogue_from_wallet",
                "from_wallet": rogue_caip,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/pkt_ok/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_good,
                    "target_wallets": [self_caip],
                },
            },
        ],
    }

    engine = _CountingLiveEngine()
    client = _MockRoomCommsClient(self_wallet, rogue_rooms, rogue_messages, blobs)
    state = RoomPollState()
    events = poll_agent_rooms(
        client,
        engine,
        state,
        allowed_peers={allowed_caip},
    )
    captured = capsys.readouterr()

    assert events == []
    assert engine.calls == []
    assert client.sent_latent == []
    assert client.uploaded_blobs == []
    assert client.sent_text == []
    assert "[PEER] Ignoring room swarm:rogue-owner" in captured.err
    assert "[PEER] Ignoring message from non-allowlisted sender" in captured.err

    # Case 2: Allowlisted room & allowlisted sender (even supplied as native wallet) succeeds
    ok_rooms = [
        {
            "room_id": "swarm:trusted-pair",
            "status": "active",
            "owner_wallet": allowed_caip,
            "members": [{"wallet": self_caip, "role": "worker"}, {"wallet": allowed_caip, "role": "coordinator"}],
            "allowed_modalities": ["latent_packet"],
        }
    ]
    ok_messages = {
        "swarm:trusted-pair": [
            {
                "msg_id": "m_trusted_1",
                "from_wallet": allowed_native,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "gcs_ephemeral",
                    "blob_path": "/v1/comms/latent/pkt_ok/blob",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": sha_good,
                    "target_wallets": [self_caip],
                },
            }
        ]
    }
    engine2 = _CountingLiveEngine()
    client2 = _MockRoomCommsClient(self_wallet, ok_rooms, ok_messages, blobs)
    events2 = poll_agent_rooms(
        client2,
        engine2,
        RoomPollState(),
        allowed_peers={allowed_caip},
    )
    assert len(events2) == 1
    assert events2[0]["status"] == "replied"
    assert len(client2.sent_latent) == 1
    assert len(engine2.calls) > 0


def test_poll_agent_rooms_rejects_peer_direct_uri_by_default(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import serve_peer as sp_mod

    ssrf_attempted: list[str] = []

    def _forbidden_fetch(uri: str, **kwargs: Any) -> bytes:
        ssrf_attempted.append(uri)
        raise AssertionError(f"fetch_peer_direct_blob must not be called when allow_peer_direct=False ({uri})")

    monkeypatch.setattr(sp_mod, "fetch_peer_direct_blob", _forbidden_fetch)

    self_wallet = "PeerSelfNoSSRF"
    self_caip = f"solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:{self_wallet}"
    ext_wallet = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:ExternalAgentSSRF"

    rooms = [{"room_id": "swarm:ssrf-check", "status": "active", "allowed_modalities": ["latent_packet"]}]
    messages = {
        "swarm:ssrf-check": [
            {
                "msg_id": "m_peer_direct_explicit",
                "from_wallet": ext_wallet,
                "payload": {
                    "modality": "latent_packet",
                    "transport": "peer_direct",
                    "peer_direct_uri": "https://attacker.example/kv.safetensors",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": "a" * 64,
                    "target_wallets": [self_caip],
                },
            },
            {
                "msg_id": "m_peer_direct_implicit_transport",
                "from_wallet": ext_wallet,
                "payload": {
                    "modality": "latent_packet",
                    "peer_direct_uri": "http://169.254.169.254/latest/meta-data/",
                    "codec_id": V2_CODEC_ID,
                    "tensor_sha256": "b" * 64,
                    "target_wallets": [self_caip],
                },
            },
        ]
    }

    engine = _CountingLiveEngine()
    client = _MockRoomCommsClient(self_wallet, rooms, messages, blobs={})
    events = poll_agent_rooms(client, engine, RoomPollState())  # default allow_peer_direct=False

    assert ssrf_attempted == []
    assert engine.calls == []
    assert client.sent_latent == []
    assert len(events) == 2
    for ev in events:
        assert ev["status"] == "rejected"
        assert "peer_direct_uri disabled by default; use gcs_ephemeral transport" in ev["reason"]

    # CLI flag defaults to False and opts in cleanly via --allow-peer-direct
    parser = cli.build_parser()
    p_default = parser.parse_args(["serve-peer"])
    assert p_default.allow_peer_direct is False
    p_optin = parser.parse_args(["serve-peer", "--allow-peer-direct"])
    assert p_optin.allow_peer_direct is True


def test_cli_play_peer_shortcut_parsing_and_v2_defaults(
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    assert cli.DEFAULT_CODEC_ID == V2_CODEC_ID

    parser = cli.build_parser()
    peer_wallet = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:5nFDehrqPaLNL26xk9fGEEcNG7D9k5xRohqvPDRk8DJX"

    # 1. `neuralese play --peer <caip10>` parses cleanly without --role or --room
    parsed_peer = parser.parse_args(["play", "--peer", peer_wallet])
    assert parsed_peer.cmd == "play"
    assert parsed_peer.peer == peer_wallet
    assert parsed_peer.role == "worker"
    assert parsed_peer.room is None
    assert parsed_peer.codec == V2_CODEC_ID
    assert parsed_peer.allow_peer_direct is False

    # 2. Legacy explicit worker & coordinator invocations remain 100% backwards-compatible
    parsed_worker = parser.parse_args(
        ["play", "--role", "worker", "--room", "swarm:legacy-1", "--target", peer_wallet, "--file", "a.py"]
    )
    assert parsed_worker.role == "worker" and parsed_worker.room == "swarm:legacy-1" and parsed_worker.peer is None

    parsed_coord = parser.parse_args(
        ["play", "--role", "coordinator", "--room", "swarm:legacy-1", "--query", "Rotate matrix"]
    )
    assert parsed_coord.role == "coordinator" and parsed_coord.room == "swarm:legacy-1"

    # 3. End-to-end mocked `cmd_play --peer` auto-creates latent_packet-only room & verifies reply
    kv_shape = [2, 2, 2, 16, 16]
    k_out, v_out = _make_structured_kv(2, 2, 16, 16, seed=41)
    reply_packed = torch.stack([k_out[0], v_out[0]], dim=1).contiguous()
    raw_reply, sha_reply = encode_kv_safetensors(reply_packed, metadata=None)

    created_rooms: list[dict[str, Any]] = []
    sent_packets: list[dict[str, Any]] = []

    class _MockPlayClient:
        def __init__(self, base_url: str, jwt: str, *, identity: Any = None) -> None:
            self.identity = identity
            self.closed = False

        def set_latent_capabilities(self, *a: Any, **kw: Any) -> dict[str, Any]:
            return {"ok": True}

        def create_room(self, **kw: Any) -> dict[str, Any]:
            created_rooms.append(kw)
            return {"room_id": f"swarm:{kw['room_slug']}", "allowed_modalities": kw.get("allowed_modalities")}

        def init_latent_upload(self, **kw: Any) -> dict[str, Any]:
            return {"packet_id": "pkt_send_1", "upload_url": "https://storage.example/up"}

        def put_gcs_resumable(self, upload_url: str, raw_bytes: bytes) -> None:
            pass

        def send_latent_packet(self, **kw: Any) -> dict[str, Any]:
            sent_packets.append(kw)
            return {"msg_id": "msg_out_1", "ok": True}

        def list_room_messages(self, room_id: str, **kw: Any) -> dict[str, Any]:
            return {
                "messages": [
                    {
                        "msg_id": "msg_reply_1",
                        "from_wallet": peer_wallet,
                        "payload": {
                            "modality": "latent_packet",
                            "transport": "gcs_ephemeral",
                            "blob_path": "/v1/comms/latent/pkt_reply_1/blob",
                            "codec_id": V2_CODEC_ID,
                            "tensor_sha256": sha_reply,
                        },
                    }
                ],
                "next_cursor": "msg_reply_1",
            }

        def download_latent_blob(self, blob_path: str) -> tuple[bytes, str | None]:
            assert blob_path == "/v1/comms/latent/pkt_reply_1/blob"
            return raw_reply, None

        def close(self) -> None:
            self.closed = True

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
        lambda *a, **kw: SwarmAgentIdentity(
            label="worker",
            wallet="LocalCallerWallet111",
            caip10="solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:LocalCallerWallet111",
            jwt="hdr.pld.sig",
        ),
    )
    monkeypatch.setattr(cli, "SwarmCommsClient", _MockPlayClient)
    monkeypatch.setattr(sys.stdin, "isatty", lambda: True)

    cli.cmd_play(parsed_peer)
    out = json.loads(capsys.readouterr().out)

    assert out["sent"] is True
    assert out["room_id"].startswith("swarm:neuralese-")
    assert len(out["room_id"]) == len("swarm:neuralese-") + 8
    assert out["peer"] == peer_wallet
    assert out["codec_id"] == V2_CODEC_ID
    assert out["english_wire_bytes"] == 0
    assert out["round_trip_verified"] is True
    assert out["peer_reply"]["verified"] is True
    assert out["peer_reply"]["tensor_sha256"] == sha_reply

    assert len(created_rooms) == 1
    assert created_rooms[0]["allowed_modalities"] == ["latent_packet"]
    member_wallets = {m["wallet"] for m in created_rooms[0]["members"]}
    assert member_wallets == {
        "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:LocalCallerWallet111",
        peer_wallet,
    }
    assert len(sent_packets) == 1
    assert sent_packets[0]["codec_id"] == V2_CODEC_ID
    assert sent_packets[0]["target_wallets"] == [peer_wallet]


def test_idle_exit_secs_stops_daemon_when_idle(capsys: pytest.CaptureFixture[str]) -> None:
    engine = _SyntheticLiveEngine()
    client = _MockRoomCommsClient("PeerIdleTest1", rooms=[], messages_by_room={}, blobs={})
    # Slight claim delay ensures the loop sleeps cleanly until idle_exit_secs elapses.
    orig_claim = client.playground_claim

    def _slow_empty_claim(wait_ms: int = 10000) -> dict[str, Any] | None:
        import time as _time

        _time.sleep(min(0.04, max(0.005, wait_ms / 1000.0)))
        return orig_claim(wait_ms=wait_ms)

    client.playground_claim = _slow_empty_claim  # type: ignore[method-assign]
    summary = run_peer_daemon(
        client,
        engine,
        enable_playground=True,
        enable_agent_rooms=False,
        idle_exit_secs=0.12,
        duration_secs=10.0,
        claim_wait_ms=50,
    )
    out = capsys.readouterr().out
    assert summary["jobs_completed"] == 0
    assert summary["exit_reason"] == "idle_timeout"
    assert "[PEER] Idle timeout reached" in out


def test_idle_exit_secs_resets_on_job_activity_and_cli_parses(capsys: pytest.CaptureFixture[str]) -> None:
    import time as _time

    engine = _SyntheticLiveEngine()
    client = _MockRoomCommsClient("PeerIdleReset1", rooms=[], messages_by_room={}, blobs={})
    calls = {"n": 0}

    def _delayed_one_job(wait_ms: int = 10000) -> dict[str, Any] | None:
        calls["n"] += 1
        _time.sleep(0.04)
        if calls["n"] == 2:
            return {"job_id": "job_idle_reset", "mode": "verbalize", "thought_text": "def f(x): return x + 1"}
        return None

    client.playground_claim = _delayed_one_job  # type: ignore[method-assign]
    t0 = _time.monotonic()
    summary = run_peer_daemon(
        client,
        engine,
        enable_playground=True,
        enable_agent_rooms=False,
        idle_exit_secs=0.14,
        duration_secs=10.0,
        claim_wait_ms=40,
    )
    elapsed = _time.monotonic() - t0
    out = capsys.readouterr().out
    assert summary["jobs_completed"] == 1
    assert summary["exit_reason"] == "idle_timeout"
    assert elapsed >= 0.18
    assert "[PEER] Activity: playground_job job_idle_reset status=completed (total=1)" in out

    parsed = cli.build_parser().parse_args(["serve-peer", "--idle-exit-secs", "1200"])
    assert parsed.idle_exit_secs == 1200.0

