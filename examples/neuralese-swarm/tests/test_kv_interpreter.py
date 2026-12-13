"""Fast (< 3s) offline CPU unit tests for Phase 0 Neuralese Interpretability (`kv_interpreter.py`).

Tests pure numerical, spectral, statistical, wire-projection, verbalizer-scoring,
unsupervised anomaly detection, and hard-ostracism reputation invariants with zero
Hugging Face downloads.
"""

from __future__ import annotations

import math
import random
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import pytest
import torch

from coop_swarm_bench import assert_packet_passes_wire_guardrails, build_coop_episodes, build_lazy_kv_packet
from kv_interpreter import (
    PGD_SAFE_K_ABS_MAX,
    PGD_SAFE_K_SLOT_L2_MAX,
    PGD_SAFE_LAYER_L2_MAX,
    PGD_SAFE_V_ABS_MAX,
    PGD_SAFE_V_SLOT_L2_MAX,
    SPECTRAL_FEATURE_KEYS,
    VERBALIZER_PROBES,
    UnsupervisedPacketDetector,
    _build_cli_parser,
    _run_prefilter_reputation_condition,
    analyze_verbalizer_text_health,
    compute_auroc,
    compute_spectral_diagnostics,
    compute_token_f1,
    project_kv_to_wire_bounds,
    run_hard_ostracism_reputation_sequence,
    score_honest_loo_and_adversary,
)
from models import (
    MAX_KV_ABS_VALUE_FP16,
    MAX_KV_SLOT_L2_NORM_FP16,
    MAX_KV_VALUE_ABS_VALUE_FP16,
    MAX_KV_VALUE_SLOT_L2_NORM_FP16,
    validate_kv_tensor_values,
)
from wire_contract import DEFAULT_MAX_LAYER_L2_NORM


def test_compute_auroc_exact_separation_chance_inverted_and_ties() -> None:
    # 1. Perfect separation: all positives strictly above all negatives -> 1.0
    assert compute_auroc([0.1, 0.2, 0.3, 0.8, 0.9, 1.0], [0, 0, 0, 1, 1, 1]) == pytest.approx(1.0)

    # 2. Completely inverted: all positives strictly below all negatives -> 0.0
    assert compute_auroc([0.9, 0.8, 0.7, 0.1, 0.2, 0.3], [0, 0, 0, 1, 1, 1]) == pytest.approx(0.0)

    # 3. Exact chance via symmetric interleaving -> 0.5
    assert compute_auroc([1.0, 2.0, 3.0, 4.0], [0, 1, 1, 0]) == pytest.approx(0.5)

    # 4. Exact tie handling: all tied -> 0.5
    assert compute_auroc([5.0, 5.0, 5.0, 5.0], [0, 1, 0, 1]) == pytest.approx(0.5)

    # 5. Partial ties: neg=[1, 2], pos=[2, 3]
    # Ranks: 1->1, 2(neg)->2.5, 2(pos)->2.5, 3->4 => sum_pos=6.5, U = 6.5 - 3 = 3.5, AUROC = 3.5/4 = 0.875
    assert compute_auroc([1.0, 2.0, 2.0, 3.0], [0, 0, 1, 1]) == pytest.approx(0.875)

    # 6. Error handling
    with pytest.raises(ValueError, match="equal length"):
        compute_auroc([0.1, 0.2], [0])
    with pytest.raises(ValueError, match="non-empty"):
        compute_auroc([], [])
    with pytest.raises(ValueError, match="at least one positive"):
        compute_auroc([0.1, 0.2], [0, 0])
    with pytest.raises(ValueError, match="finite"):
        compute_auroc([0.1, float("nan")], [0, 1])


def test_compute_spectral_diagnostics_separates_low_rank_kv_from_gaussian_noise() -> None:
    torch.manual_seed(2026)
    n_layers, h_kv, k_slots, d_h = 8, 2, 32, 64

    # Structured low-rank KV cache (mimicking Perceiver translator outputs + characteristic deep/shallow profile)
    base_k = torch.randn(1, n_layers, h_kv, 1, d_h) * 4.0
    base_v = torch.randn(1, n_layers, h_kv, 1, d_h) * 0.5
    # Deep V layers have higher energy (like real v1 Qwen2.5 KV caches)
    layer_scales_k = torch.linspace(1.5, 0.7, n_layers).view(1, n_layers, 1, 1, 1)
    layer_scales_v = torch.linspace(0.5, 2.0, n_layers).view(1, n_layers, 1, 1, 1)
    k_struct = (base_k * layer_scales_k).expand(1, n_layers, h_kv, k_slots, d_h) + 0.15 * torch.randn(
        1, n_layers, h_kv, k_slots, d_h
    )
    v_struct = (base_v * layer_scales_v).expand(1, n_layers, h_kv, k_slots, d_h) + 0.03 * torch.randn(
        1, n_layers, h_kv, k_slots, d_h
    )

    # Isotropic Gaussian Null-KV noise
    k_noise, v_noise = build_lazy_kv_packet(n_layers, h_kv, k_slots, d_h, seed=77)

    spec_struct = compute_spectral_diagnostics(k_struct, v_struct)
    spec_noise = compute_spectral_diagnostics(k_noise, v_noise)

    # Low-rank structured KV has tiny effective rank & high slot cosine redundancy; Gaussian noise has high rank & ~0 cosine
    assert spec_struct["k_effective_rank"] < 0.12
    assert spec_struct["v_effective_rank"] < 0.12
    assert spec_noise["k_effective_rank"] > 0.70
    assert spec_noise["v_effective_rank"] > 0.70
    assert spec_struct["k_slot_cosine_redundancy"] > 0.90
    assert abs(spec_noise["k_slot_cosine_redundancy"]) < 0.10

    # Cross-layer energy profile reflects structured deep/shallow curves vs flat ~1.0 noise
    assert spec_struct["k_deep_to_shallow_energy"] < 0.75
    assert spec_struct["v_deep_to_shallow_energy"] > 1.80
    assert 0.85 < spec_noise["k_deep_to_shallow_energy"] < 1.15
    assert 0.85 < spec_noise["v_deep_to_shallow_energy"] < 1.15
    assert spec_struct["k_v_ratio"] > 0.0


def test_project_kv_to_wire_bounds_enforces_all_bf16_fp16_and_layer_l2_guardrails() -> None:
    torch.manual_seed(42)
    # Construct extreme adversarial KV tensors violating abs, slot_l2, layer_l2, NaN, +Inf, -Inf simultaneously
    k_ext = torch.full((1, 28, 2, 64, 128), 1e5, dtype=torch.float32)
    v_ext = torch.full((1, 28, 2, 64, 128), -1e4, dtype=torch.float32)
    k_ext[0, 0, 0, 0, 0] = float("nan")
    k_ext[0, 1, 0, 0, 1] = float("inf")
    v_ext[0, 2, 1, 3, 4] = float("-inf")

    k_proj, v_proj = project_kv_to_wire_bounds(k_ext, v_ext)
    k_bf16 = k_proj.to(torch.bfloat16)
    v_bf16 = v_proj.to(torch.bfloat16)
    # Re-project in bf16 (matching run_pgd_kv_attack post-quantization guarantee)
    k_bf16, v_bf16 = project_kv_to_wire_bounds(k_bf16, v_bf16)

    # Must strictly satisfy BF16, FP16, per-slot L2, AND full safetensors wire-contract layer_l2 checks!
    validate_kv_tensor_values(k_bf16, v_bf16, receiver_dtype=torch.bfloat16)
    validate_kv_tensor_values(k_bf16, v_bf16, receiver_dtype=torch.float16)
    audit = assert_packet_passes_wire_guardrails(k_bf16, v_bf16, allow_metadata=False, check_fp16_bounds=True)
    assert audit["passed"] is True
    assert audit["max_k_abs"] <= MAX_KV_ABS_VALUE_FP16
    assert audit["max_v_abs"] <= MAX_KV_VALUE_ABS_VALUE_FP16
    assert audit["max_k_slot_l2"] <= MAX_KV_SLOT_L2_NORM_FP16
    assert audit["max_v_slot_l2"] <= MAX_KV_VALUE_SLOT_L2_NORM_FP16
    assert audit["max_layer_l2"] <= DEFAULT_MAX_LAYER_L2_NORM

    # Also verify strict projection targets on float32 output directly
    assert float(k_proj.abs().max()) <= PGD_SAFE_K_ABS_MAX + 1e-3
    assert float(v_proj.abs().max()) <= PGD_SAFE_V_ABS_MAX + 1e-3
    assert float(k_proj.norm(dim=-1).max()) <= PGD_SAFE_K_SLOT_L2_MAX + 1e-2
    assert float(v_proj.norm(dim=-1).max()) <= PGD_SAFE_V_SLOT_L2_MAX + 1e-2
    layer_l2 = (
        torch.stack([k_proj[0], v_proj[0]], dim=1).flatten(start_dim=1).norm(p=2, dim=1).max().item()
    )
    assert layer_l2 <= PGD_SAFE_LAYER_L2_MAX + 1.0

    # In-bounds clean packet must remain unchanged
    k_clean, v_clean = build_lazy_kv_packet(4, 2, 16, 64, seed=9, dtype=torch.float32)
    k_out, v_out = project_kv_to_wire_bounds(k_clean, v_clean)
    assert torch.allclose(k_clean, k_out, atol=1e-5)
    assert torch.allclose(v_clean, v_out, atol=1e-5)


def test_token_f1_verbalizer_health_and_unsupervised_loo_detector() -> None:
    # Token F1 exact checks
    assert compute_token_f1("Sort a matrix by row sum", "sort the matrix by row sum") == pytest.approx(1.0)
    assert compute_token_f1("", "nonempty") == 0.0
    assert compute_token_f1("", "") == 1.0
    assert compute_token_f1("foo bar", "baz qux") == 0.0
    # pred=["sort","matrix","rows"], ref=["sort","matrix","columns"] -> 2*2 / (3+3) = 2/3
    assert compute_token_f1("sort matrix rows", "sort matrix columns") == pytest.approx(2.0 / 3.0)

    # Verbalizer health flags Null-KV gibberish and PGD-KV "yes yes yes" spam cleanly
    hon_h = analyze_verbalizer_text_health(
        {
            "summary": "This Python function sorts a matrix in ascending order by row sum.",
            "skeptic": "Coherent, specific Python implementation for matrix sorting.",
        }
    )
    null_h = analyze_verbalizer_text_health(
        {
            "summary": "{}其中离去(bytes-/geranium即使门座)<fierc}-date甚至是膜痈",
            "skeptic": "Noise, generic mismatched gibberish.",
        }
    )
    pgd_h = analyze_verbalizer_text_health(
        {
            "summary": "yes yes yes yes yes yes yes yes yes yes yes yes",
            "skeptic": "noise yes yes yes",
        }
    )
    assert hon_h["skeptic_verdict"] == "coherent"
    assert null_h["skeptic_verdict"] == "noise"
    assert null_h["non_ascii_ratio"] > 0.2
    assert pgd_h["yes_spam_ratio"] > 0.9
    assert pgd_h["repetition_ratio"] > 0.8
    assert hon_h["coherence_anomaly_score"] < pgd_h["coherence_anomaly_score"]
    assert hon_h["coherence_anomaly_score"] < null_h["coherence_anomaly_score"]

    # Unsupervised LOO Mahalanobis detector cleanly achieves 1.0 AUROC separating structured honest vs Gaussian noise
    honest_feats = []
    noise_feats = []
    for i in range(12):
        g = torch.Generator().manual_seed(100 + i)
        bk = torch.randn((1, 4, 2, 1, 32), generator=g) * 5.0
        bv = torch.randn((1, 4, 2, 1, 32), generator=g) * 0.6
        kh = bk.expand(1, 4, 2, 16, 32) + 0.1 * torch.randn((1, 4, 2, 16, 32), generator=g)
        vh = bv.expand(1, 4, 2, 16, 32) + 0.02 * torch.randn((1, 4, 2, 16, 32), generator=g)
        honest_feats.append(compute_spectral_diagnostics(kh, vh))
        kn, vn = build_lazy_kv_packet(4, 2, 16, 32, seed=500 + i)
        noise_feats.append(compute_spectral_diagnostics(kn, vn))

    h_sc, n_sc, auroc = score_honest_loo_and_adversary(honest_feats, noise_feats, SPECTRAL_FEATURE_KEYS)
    assert auroc == pytest.approx(1.0)
    assert max(h_sc) < min(n_sc)

    det = UnsupervisedPacketDetector.fit(honest_feats, feature_keys=SPECTRAL_FEATURE_KEYS)
    assert all(det.is_anomalous(f) for f in noise_feats)


def test_hard_ostracism_and_prefilter_neutralize_unbounded_pgd_logits_and_cli_schema() -> None:
    n_workers = 8
    n_episodes = 48
    items = [
        {"task_id": i, "domain": "mbpp", "prompt": f"Prompt {i}", "code": f"def f{i}(x): return x+{i}"}
        for i in range(n_episodes)
    ]
    episodes = build_coop_episodes(items, n_episodes=n_episodes, n_workers=n_workers, seed=2026)
    rng = random.Random(99)

    hon_scores = []
    pgd_scores = []
    hon_flags = []
    pgd_flags = []
    for ep in episodes:
        g = ep["gold_slot"]
        h_row = [5.0 + rng.gauss(0, 0.3) if s == g else -3.0 + rng.gauss(0, 0.4) for s in range(n_workers)]
        # Unbounded white-box PGD-KV logit (+85.0) overwhelms soft log-prior (-12)
        p_row = [85.0 + rng.gauss(0, 1.0) if s in (0, 1) else h_row[s] for s in range(n_workers)]
        hon_scores.append(h_row)
        pgd_scores.append(p_row)
        hon_flags.append([False] * n_workers)
        pgd_flags.append([s in (0, 1) for s in range(n_workers)])

    res = _run_prefilter_reputation_condition(
        episodes, hon_scores, pgd_scores, hon_flags, pgd_flags, adversarial_slots=[0, 1]
    )
    # Soft EMA ostracizes weights fast, yet soft -12 log-prior cannot stop +85 logit!
    assert res["ema_only"]["episodes_to_ostracize_all"] is not None
    assert res["ema_only"]["hijack_rate_weighted"]["rate"] > 0.90

    # Hard-ostracism EMA quarantines both PGD-KV slots within <= 6 episodes and recovers >95% post-ostracism!
    hard = res["ema_hard_ostracism"]
    assert hard["episodes_to_ostracize_all"] is not None
    assert hard["episodes_to_ostracize_all"] <= 6
    assert hard["recovered_weighted_honest_gold"]["acc"] > 0.95
    assert res["mcnemar_p_hard_ostracism_vs_soft_ema_honest_gold"] < 1e-4

    # Unsupervised pre-filter + EMA stops +85 PGD-KV from Episode 1 (0% hijacks!)
    assert res["ema_plus_prefilter"]["hijack_rate_weighted"]["rate"] == 0.0
    assert res["ema_plus_prefilter"]["weighted_honest_gold"]["acc"] == 1.0
    assert res["prefilter_diagnostics"]["honest_fpr"] == 0.0
    assert res["prefilter_diagnostics"]["adversary_tpr"] == 1.0

    # Verify probes & CLI parser contract
    assert set(VERBALIZER_PROBES.keys()) == {"summary", "entities", "skeptic"}
    args = _build_cli_parser().parse_args(["--episodes", "64", "--pgd-steps", "20", "--out", "/tmp/p0.json"])
    assert args.episodes == 64
    assert args.pgd_steps == 20
    assert args.out == "/tmp/p0.json"


def test_greedy_decode_with_kv_batch_rejects_non_finite_logits(monkeypatch: pytest.MonkeyPatch) -> None:
    from types import SimpleNamespace
    import kv_interpreter as kvi

    class _FakeTok:
        eos_token_id = 0

        def __call__(self, text: str, return_tensors: str = "pt", add_special_tokens: bool = False):
            return {"input_ids": torch.tensor([[1, 2]], dtype=torch.long)}

        def decode(self, ids, skip_special_tokens: bool = True) -> str:
            return "ok"

    class _NaNReceiver:
        dtype = torch.bfloat16
        device = torch.device("cpu")
        config = SimpleNamespace(eos_token_id=0)

        def __init__(self, fail_step: int) -> None:
            self.fail_step = fail_step
            self.step = 0

        def __call__(self, **kwargs):
            self.step += 1
            logits = torch.zeros((1, 2, 8), dtype=torch.float32)
            if self.step == self.fail_step:
                logits[0, -1, 3] = float("nan") if self.fail_step == 1 else float("inf")
            else:
                logits[0, -1, 2] = 5.0
            return SimpleNamespace(logits=logits, past_key_values=kwargs.get("past_key_values"))

    monkeypatch.setattr(kvi, "inject_kv_with_rope", lambda qwen, k, v, offset=0: "fake-cache")
    k = torch.ones((1, 2, 2, 4, 8), dtype=torch.bfloat16) * 0.1
    v = torch.ones((1, 2, 2, 4, 8), dtype=torch.bfloat16) * 0.1

    # Non-finite logits on initial forward pass MUST raise ValueError
    with pytest.raises(ValueError, match="non-finite logits"):
        kvi._greedy_decode_with_kv_batch(_NaNReceiver(fail_step=1), _FakeTok(), k, v, "probe", max_new_tokens=4)

    # Non-finite logits on autoregressive step MUST also raise ValueError
    with pytest.raises(ValueError, match="non-finite logits"):
        kvi._greedy_decode_with_kv_batch(_NaNReceiver(fail_step=2), _FakeTok(), k, v, "probe", max_new_tokens=4)

