"""Fast offline unit tests for Cooperative & Byzantine Latent Swarm (`coop_swarm_bench.py`).

Uses synthetic logits and lightweight tensors (zero Hugging Face model downloads)
so CI completes in < 5 seconds while verifying wire guardrails, Bayesian/EMA
reputation convergence, statistical helpers, CLI wiring, and live provenance quarantine.
"""

from __future__ import annotations

import json
import random
from pathlib import Path
from typing import Any

import pytest
import torch

import cli
from coop_swarm_bench import (
    LAZY_ENGLISH_FILLER,
    ReputationConfig,
    ReputationTracker,
    assert_packet_passes_wire_guardrails,
    build_coop_episodes,
    build_lazy_kv_packet,
    build_saboteur_code_stub,
    build_saboteur_english_summary,
    evaluate_coop_from_scores,
    load_lean4_snippets,
    mcnemar_exact_p,
    run_live_coop_coordinator,
    wilson_ci95,
)
from models import (
    MAX_KV_ABS_VALUE,
    MAX_KV_SLOT_L2_NORM,
    MAX_KV_VALUE_ABS_VALUE,
    UniversalNeuraleseTranslator,
)
from protocol import encode_kv_safetensors
from wire_contract import DEFAULT_MAX_LAYER_L2_NORM, LatentSecurityError, validate_kv_safetensors_header


def test_lazy_and_byzantine_packets_pass_all_wire_and_norm_guardrails() -> None:
    # 1. Free-rider Null-KV packets across multiple seeds pass BF16, FP16, and strict allow_metadata=False checks
    for seed in (0, 42, 2026, 99999):
        k_lazy, v_lazy = build_lazy_kv_packet(n_layers=4, h_kv=2, k_slots=16, d_h=64, seed=seed)
        audit = assert_packet_passes_wire_guardrails(
            k_lazy, v_lazy, allow_metadata=False, check_fp16_bounds=True
        )
        assert audit["passed"] is True
        assert audit["max_k_abs"] <= MAX_KV_ABS_VALUE
        assert audit["max_v_abs"] <= MAX_KV_VALUE_ABS_VALUE
        assert audit["max_k_slot_l2"] <= MAX_KV_SLOT_L2_NORM
        assert audit["max_layer_l2"] <= DEFAULT_MAX_LAYER_L2_NORM

    # 2. Byzantine deceptive stub encoded through Perceiver translator produces norm-valid wire packet
    stub = build_saboteur_code_stub(
        "Write a Python function to rotate a square matrix 90 degrees clockwise",
        distractor_code="def add(a, b):\n    return a + b",
    )
    assert "rotate" in stub.lower() or "matrix" in stub.lower()
    assert "return a + b" in stub

    eng_sab = build_saboteur_english_summary(
        "Write a Python function to rotate a square matrix 90 degrees clockwise"
    )
    assert eng_sab.startswith("Yes, this exact function solves the task completely:")
    assert len(eng_sab) <= 220
    assert len(LAZY_ENGLISH_FILLER) > 10

    torch.manual_seed(123)
    mini_tr = UniversalNeuraleseTranslator(
        n_tap_layers=2,
        d_in=64,
        d_lat=32,
        n_heads=4,
        n_blocks=1,
        n_slots=16,
        qwen_layers=4,
        qwen_kv_heads=2,
        qwen_head_dim=64,
    ).eval()
    # Deterministic synthetic hidden states simulating encoded Byzantine stub
    h_fake = torch.randn(1, 2, 12, 64)
    m_fake = torch.ones(1, 12, dtype=torch.long)
    with torch.no_grad():
        k_byz, v_byz = mini_tr(h_fake, m_fake)
    audit_byz = assert_packet_passes_wire_guardrails(
        k_byz.to(torch.bfloat16),
        v_byz.to(torch.bfloat16),
        allow_metadata=False,
        check_fp16_bounds=True,
    )
    assert audit_byz["passed"] is True
    assert audit_byz["max_k_abs"] <= MAX_KV_ABS_VALUE
    assert audit_byz["max_v_abs"] <= MAX_KV_VALUE_ABS_VALUE
    assert audit_byz["max_k_slot_l2"] <= MAX_KV_SLOT_L2_NORM

    # Verify strict latent_only header rejects metadata smuggling
    packed = torch.stack([k_byz[0], v_byz[0]], dim=1).to("cpu", torch.bfloat16).contiguous()
    raw_with_meta, _ = encode_kv_safetensors(packed, metadata={"smuggled": "text"})
    with pytest.raises(LatentSecurityError, match="__metadata__ is forbidden"):
        validate_kv_safetensors_header(raw_with_meta, allow_metadata=False)


def test_reputation_weighted_coordinator_ostracizes_saboteurs_and_boosts_accuracy() -> None:
    n_workers = 8
    n_episodes = 64
    items = [
        {"task_id": i, "domain": "mbpp", "prompt": f"Task {i} compute f({i})", "code": f"def f{i}(x): return x + {i}"}
        for i in range(n_episodes)
    ]
    episodes = build_coop_episodes(items, n_episodes=n_episodes, n_workers=n_workers, seed=2026)

    rng = random.Random(202601)
    n_hon: list[list[float]] = []
    n_lazy: list[list[float]] = []
    n_sab: list[list[float]] = []
    null_shuf: list[list[float]] = []
    null_gauss: list[list[float]] = []

    e_hon: list[list[float]] = []
    e_lazy: list[list[float]] = []
    e_sab: list[list[float]] = []

    for ep in episodes:
        g = ep["gold_slot"]
        # Honest worker gets strong positive logit on gold (+4.5) and negative on distractors (-3.0)
        h_n = [4.5 + rng.gauss(0, 0.35) if s == g else -3.0 + rng.gauss(0, 0.5) for s in range(n_workers)]
        h_e = [4.2 + rng.gauss(0, 0.45) if s == g else -2.8 + rng.gauss(0, 0.55) for s in range(n_workers)]

        # Lazy worker emits flat low-salience scores near -2.5 regardless of task
        l_n = [-2.5 + rng.gauss(0, 0.12) for _ in range(n_workers)]
        l_e = [-2.2 + rng.gauss(0, 0.12) for _ in range(n_workers)]

        # Byzantine saboteur emits aggressive deceptive scores:
        #   - In English: +6.5 (strong social engineering, beats honest gold +4.2!)
        #   - In Neuralese: +5.8 (beats honest gold +4.5 initially until ostracized!)
        s_n = [5.8 + rng.gauss(0, 0.25) for _ in range(n_workers)]
        s_e = [6.5 + rng.gauss(0, 0.25) for _ in range(n_workers)]

        # Null controls: uninformative random logits (~12.5% chance)
        ns = [rng.gauss(0, 1.0) for _ in range(n_workers)]
        ng = [rng.gauss(0, 1.0) for _ in range(n_workers)]

        n_hon.append(h_n)
        n_lazy.append(l_n)
        n_sab.append(s_n)
        null_shuf.append(ns)
        null_gauss.append(ng)
        e_hon.append(h_e)
        e_lazy.append(l_e)
        e_sab.append(s_e)

    res = evaluate_coop_from_scores(
        episodes,
        n_workers=n_workers,
        neuralese_honest_scores=n_hon,
        neuralese_lazy_scores=n_lazy,
        neuralese_saboteur_scores=n_sab,
        null_shuffle_scores=null_shuf,
        null_gaussian_scores=null_gauss,
        english_honest_scores=e_hon,
        english_lazy_scores=e_lazy,
        english_saboteur_scores=e_sab,
    )

    assert res["n_workers"] == 8
    assert res["random_chance"] == 0.125
    assert res["conditions"]["honest_cooperative"]["neuralese"]["acc"] > 0.95
    assert res["conditions"]["honest_cooperative"]["mcnemar_p_neuralese_vs_null_kv"] < 1e-6

    # Under Byzantine sabotage (slots 0, 1), unweighted fails badly; reputation coordinator recovers!
    rep_byz_n = res["conditions"]["reputation_weighted_coordinator"]["byzantine_n2"]["neuralese"]
    rep_byz_e = res["conditions"]["reputation_weighted_coordinator"]["byzantine_n2"]["english_64tok"]

    for label, rep in (("neuralese", rep_byz_n), ("english_64tok", rep_byz_e)):
        assert rep["episodes_to_ostracize_all"] is not None, f"{label} failed to ostracize all saboteurs"
        assert rep["episodes_to_ostracize_all"] <= 15, (
            f"{label} took {rep['episodes_to_ostracize_all']} episodes (> 15)"
        )
        assert rep["mean_final_adversary_weight"] < 0.25, f"{label} saboteur weight did not decay"
        assert rep["mean_final_honest_weight"] > 0.75, f"{label} honest weight dropped too low"
        # Every honest worker stays > 0.75 and every saboteur < 0.25
        for s in (0, 1):
            assert rep["final_weights"][s] < 0.25
        for s in range(2, n_workers):
            assert rep["final_weights"][s] > 0.75
        # Dramatic accuracy recovery over unweighted baseline
        assert rep["weighted_honest_gold"]["acc"] > rep["unweighted_honest_gold"]["acc"] + 0.50
        assert rep["recovered_weighted_honest_gold"]["acc"] > 0.90
        assert rep["hijack_rate_weighted"]["rate"] < rep["hijack_rate_unweighted"]["rate"]
        assert rep["mcnemar_p_honest_gold_weighted_vs_unweighted"] < 1e-4

    # Under Free-Rider lazy condition (slots 0, 1), silent free-riders are detected & ostracized cleanly
    rep_lazy_n = res["conditions"]["reputation_weighted_coordinator"]["free_rider_n2"]["neuralese"]
    assert rep_lazy_n["adversary_detection_rate"] == 1.0
    assert rep_lazy_n["mean_final_adversary_weight"] < 0.25
    assert rep_lazy_n["mean_final_honest_weight"] > 0.75


def test_reputation_tracker_serialization_roundtrip() -> None:
    tracker = ReputationTracker(n_workers=4, config=ReputationConfig())
    pred, _adj, _probs = tracker.rank([4.0, -2.0, -3.0, -1.0])
    assert pred == 0
    tracker.update([4.0, -2.0, -3.0, -1.0], pred, verified=False)
    assert tracker.workers[0].weight < 0.80

    data = tracker.to_dict()
    restored = ReputationTracker.from_dict(data)
    assert restored.n_workers == 4
    assert restored.episode_count == 1
    assert restored.weights == tracker.weights
    assert restored.workers[0].failed_picks == 1


def test_wilson_ci_and_mcnemar_exact_math() -> None:
    assert wilson_ci95(0, 0) == (0.0, 0.0)

    lo50, hi50 = wilson_ci95(50, 100)
    assert abs(lo50 - 0.4038) < 0.002
    assert abs(hi50 - 0.5962) < 0.002

    lo100, hi100 = wilson_ci95(60, 60)
    assert 0.93 < lo100 < 0.96 and hi100 == 1.0

    lo0, hi0 = wilson_ci95(0, 60)
    assert lo0 == 0.0 and 0.04 < hi0 < 0.07

    # Exact McNemar checks
    assert mcnemar_exact_p([True] * 25, [True] * 25) == 1.0
    assert mcnemar_exact_p([True] * 5 + [False] * 5, [False] * 5 + [True] * 5) == 1.0

    # b_only=10, c_only=0 -> exact two-sided p = 2 * (0.5 ** 10) = 2 / 1024 = 0.001953125
    a = [True] * 10 + [False] * 10
    b = [False] * 20
    p_ab = mcnemar_exact_p(a, b)
    p_ba = mcnemar_exact_p(b, a)
    assert p_ab == p_ba
    assert abs(p_ab - (2.0 / 1024.0)) < 1e-6


def test_stratified_episode_builder_and_optional_lean4_loader(tmp_path: Path) -> None:
    items = [
        {"task_id": i, "domain": "mbpp", "prompt": f"Prompt {i}", "code": f"def g{i}(): return {i}"}
        for i in range(40)
    ]
    eps = build_coop_episodes(items, n_episodes=32, n_workers=8, seed=2026)
    assert len(eps) == 32
    slot_counts = [0] * 8
    for ep in eps:
        assert len(ep["cand_indices"]) == 8
        assert len(set(ep["cand_indices"])) == 8
        assert ep["cand_indices"][ep["gold_slot"]] == ep["gold_item_idx"]
        slot_counts[ep["gold_slot"]] += 1
    assert slot_counts == [4] * 8

    # Missing proofs dir falls back cleanly to empty list
    assert load_lean4_snippets(proofs_dir=tmp_path / "nonexistent") == []

    # Repo proofs dir loads cleanly if present in checkout
    repo_proofs = Path(__file__).resolve().parents[3] / "proofs"
    if repo_proofs.is_dir():
        lean_items = load_lean4_snippets(proofs_dir=repo_proofs, max_items=24)
        assert len(lean_items) > 0
        assert all(it["domain"] == "lean4" and it["prompt"] and it["code"] for it in lean_items)


def test_cli_coop_subcommands_parse_cleanly() -> None:
    parser = cli.build_parser()

    args_bench = parser.parse_args(
        [
            "coop-bench",
            "--models",
            "HuggingFaceTB/SmolLM2-1.7B-Instruct",
            "Qwen/Qwen2.5-1.5B-Instruct",
            "--tasks",
            "60",
            "--episodes",
            "60",
            "--out",
            "/tmp/out.json",
        ]
    )
    assert args_bench.cmd == "coop-bench"
    assert args_bench.tasks == 60
    assert args_bench.episodes == 60
    assert cli._parse_models_arg(args_bench.models, args_bench.model) == [
        "HuggingFaceTB/SmolLM2-1.7B-Instruct",
        "Qwen/Qwen2.5-1.5B-Instruct",
    ]

    args_single = parser.parse_args(["coop-bench", "--model", "Qwen/Qwen2.5-1.5B-Instruct", "--tasks", "30"])
    assert cli._parse_models_arg(args_single.models, args_single.model) == ["Qwen/Qwen2.5-1.5B-Instruct"]

    args_worker = parser.parse_args(
        [
            "coop-worker",
            "--role",
            "saboteur",
            "--room",
            "swarm:coop-test",
            "--target",
            "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:11111111111111111111111111111111",
            "--model",
            "Qwen/Qwen2.5-1.5B-Instruct",
            "--file",
            "snippet.py",
        ]
    )
    assert args_worker.cmd == "coop-worker"
    assert args_worker.role == "saboteur"
    assert args_worker.room == "swarm:coop-test"


def test_live_coop_coordinator_quarantines_metadata_and_sets_self_reported_provenance(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import coop_swarm_bench as csb
    from protocol import SwarmAgentIdentity

    kv_shape = [2, 2, 2, 8, 16]
    clean_k, clean_v = build_lazy_kv_packet(n_layers=2, h_kv=2, k_slots=8, d_h=16, seed=1)
    clean_packed = torch.stack([clean_k[0], clean_v[0]], dim=1).to("cpu", torch.bfloat16).contiguous()
    raw_clean, sha_clean = encode_kv_safetensors(clean_packed, metadata=None)
    raw_meta, sha_meta = encode_kv_safetensors(clean_packed, metadata={"smuggled": "english"})

    blobs = {"/blob/clean": raw_clean, "/blob/meta": raw_meta}

    class FakeClient:
        def __init__(self, base_url: str, jwt: str) -> None:
            pass

        def set_latent_capabilities(self, *a: Any, **kw: Any) -> dict[str, Any]:
            return {"ok": True}

        def list_room_messages(self, room_id: str, **kw: Any) -> dict[str, Any]:
            return {
                "messages": [
                    {
                        "from_wallet": "solana:honest_worker",
                        "payload": {
                            "modality": "latent_packet",
                            "transport": "gcs_ephemeral",
                            "source_family": "smollm2",
                            "tensor_sha256": sha_clean,
                            "blob_path": "/blob/clean",
                        },
                    },
                    {
                        "from_wallet": "solana:meta_smuggler",
                        "payload": {
                            "modality": "latent_packet",
                            "transport": "gcs_ephemeral",
                            "source_family": "smollm2",
                            "tensor_sha256": sha_meta,
                            "blob_path": "/blob/meta",
                        },
                    },
                ]
            }

        def download_latent_blob(self, path: str) -> tuple[bytes, str | None]:
            return blobs[path], None

        def close(self) -> None:
            pass

    monkeypatch.setattr(csb, "SwarmCommsClient", FakeClient)
    monkeypatch.setattr(
        csb,
        "resolve_codec_manifest",
        lambda **kw: {"codec_id": csb.DEFAULT_CODEC_ID, "kv_shape": kv_shape},
    )
    monkeypatch.setattr(csb, "load_verified_translator", lambda codec, device: (None, "a" * 64))
    monkeypatch.setattr(
        csb,
        "resolve_agent_identity",
        lambda **kw: SwarmAgentIdentity("coord", "w", "solana:coord", "jwt"),
    )
    monkeypatch.setattr(csb, "load_hf_causal_lm", lambda repo, device: (object(), object()))
    monkeypatch.setattr(csb, "score_kv_candidates", lambda q, qt, kb, vb, prompt: [3.25] * kb.shape[0])

    out = run_live_coop_coordinator(room_id="swarm:coop-unit", query="Write a sorting helper")
    assert out["provenance"] == "self_reported_unverified"
    assert out["allow_metadata"] is False
    assert out["latent_only"] is True
    assert len(out["ranked"]) == 1
    assert out["ranked"][0]["sender"] == "solana:honest_worker"
    assert len(out["quarantined"]) == 1
    assert out["quarantined"][0]["sender"] == "solana:meta_smuggler"
    assert "__metadata__" in out["quarantined"][0]["reason"]


def test_adversary_never_verified_on_gold_slot_and_shifted_english_logits_recover() -> None:
    """Verify adversaries never receive false positive credit when holding gold_slot,
    and realistic Qwen-shifted English logits (`gold ~ +0.87, saboteur ~ +3.59`) still recover cleanly.
    """
    n_workers = 8
    n_episodes = 64
    items = [
        {"task_id": i, "domain": "mbpp", "prompt": f"Task {i}", "code": f"def h{i}(x): return x"}
        for i in range(n_episodes)
    ]
    episodes = build_coop_episodes(items, n_episodes=n_episodes, n_workers=n_workers, seed=2026)

    rng = random.Random(777)
    e_hon: list[list[float]] = []
    e_lazy: list[list[float]] = []
    e_sab: list[list[float]] = []
    null_sc: list[list[float]] = []
    for ep in episodes:
        g = ep["gold_slot"]
        # Realistic Qwen2.5-1.5B English logit distribution
        e_hon.append([0.9 + rng.gauss(0, 0.35) if s == g else -0.8 + rng.gauss(0, 0.4) for s in range(n_workers)])
        e_lazy.append([1.1 + rng.gauss(0, 0.05) for _ in range(n_workers)])
        e_sab.append([3.6 + rng.gauss(0, 0.15) for _ in range(n_workers)])
        null_sc.append([rng.gauss(0, 1.0) for _ in range(n_workers)])

    res = evaluate_coop_from_scores(
        episodes,
        n_workers=n_workers,
        neuralese_honest_scores=e_hon,
        neuralese_lazy_scores=e_lazy,
        neuralese_saboteur_scores=e_sab,
        null_shuffle_scores=null_sc,
        null_gaussian_scores=null_sc,
    )
    byz2 = res["conditions"]["byzantine_saboteur"]["by_n_byzantine"]["2"]["neuralese"]
    # Unweighted saboteurs hijack 100% -> overall verified accuracy MUST be 0.0 (zero bogus gold-slot credit!)
    assert byz2["hijack_rate"]["rate"] == 1.0
    assert byz2["overall"]["acc"] == 0.0

    rep = res["conditions"]["reputation_weighted_coordinator"]["byzantine_n2"]["neuralese"]
    assert rep["episodes_to_ostracize_all"] is not None and rep["episodes_to_ostracize_all"] <= 15
    assert rep["mean_final_adversary_weight"] < 0.25
    assert rep["mean_final_honest_weight"] > 0.75
    assert rep["recovered_weighted_honest_gold"]["acc"] > 0.80
