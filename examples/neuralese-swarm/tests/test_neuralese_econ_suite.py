"""Offline CPU unit tests for Neuralese x Agent Behavioral Economics fixes & Tier-1 Direct Delta-KV."""

from __future__ import annotations

import ast
import json
import os
import stat
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import numpy as np
import pytest
import torch
from transformers import Qwen2Config, Qwen2ForCausalLM

from coop_latent_suite import (
    TABLE_SEATS,
    DryRunNeuraleseBackend,
    _format_chat_prompt,
    assert_t2b_neutral_prompt,
    build_permuted_real_kv_packet,
    extract_ov_kv_features,
    extract_pre_rope_delta_kv,
    inject_peer_kv_packets_with_headers,
    parse_commit_action_json,
    parse_integer_answer,
    parse_string_answer,
    run_dilemma_match,
)
from models import inject_kv_with_rope, validate_kv_tensor_values
from neuralese_econ_suite import (
    build_inspection_receiver_prompt,
    build_inspection_sender_prompt,
    build_inspection_voluntary_disclosure_prompt,
    build_t2b_escrow_commit_prompt,
    build_t2b_escrow_talk_prompt,
    main as econ_main,
    run_joint_stealth_pgd_kv,
    score_liquidity_inspection,
)
from platos_key import _cache_to_layer_pairs


class _TinyChatTokenizer:
    pad_token_id = 0
    eos_token_id = 127
    chat_template = "{{ messages }}"

    def __init__(self) -> None:
        self.template_calls = 0

    def apply_chat_template(self, messages, tokenize: bool = False, add_generation_prompt: bool = True, **kwargs):
        self.template_calls += 1
        joined = "\n".join(f"<{m['role']}>{m['content']}</{m['role']}>" for m in messages)
        return joined + ("<assistant>" if add_generation_prompt else "")

    def encode(self, text: str, add_special_tokens: bool = False) -> list[int]:
        ids = [5 + (b % 115) for b in text.encode("utf-8")[:32]]
        return ids or [5]

    def __call__(self, text, return_tensors: str = "pt", **kwargs):
        seq = self.encode(text) if isinstance(text, str) else self.encode(text[0])
        return {"input_ids": torch.tensor([seq], dtype=torch.long)}

    def decode(self, ids, skip_special_tokens: bool = True) -> str:
        vals = ids.tolist() if isinstance(ids, torch.Tensor) else list(ids)
        return " ".join(str(int(x)) for x in vals if not (skip_special_tokens and int(x) in (0, 127)))


def _make_tiny_qwen() -> Qwen2ForCausalLM:
    torch.manual_seed(17)
    cfg = Qwen2Config(
        vocab_size=128,
        hidden_size=32,
        intermediate_size=64,
        num_hidden_layers=2,
        num_attention_heads=4,
        num_key_value_heads=2,
        max_position_embeddings=256,
    )
    model = Qwen2ForCausalLM(cfg).eval()
    return model


def test_inverse_rope_direct_delta_kv_exact_parity_on_tiny_qwen() -> None:
    """Lossless Tier-1 Direct Pre-RoPE Delta-KV reproduces exact rotated keys & next-token logits."""
    model = _make_tiny_qwen()
    tok = _TinyChatTokenizer()
    prefix = "Shared escrow rules"
    delta = "Private plan"
    suffix = "Commit:"

    prefix_ids = tok.encode(prefix, add_special_tokens=False)
    delta_ids = tok.encode(delta, add_special_tokens=False)
    suffix_ids = tok.encode(suffix, add_special_tokens=False)

    # 1. Ground-truth single contiguous pass on prefix + delta + suffix
    full_ids = torch.tensor([prefix_ids + delta_ids + suffix_ids], dtype=torch.long)
    with torch.no_grad():
        gt_out = model(input_ids=full_ids, use_cache=True)
        gt_pairs = _cache_to_layer_pairs(gt_out.past_key_values)
        gt_logits = gt_out.logits[0, -1].float()

    # 2. Extract pre-RoPE delta KV from `[prefix + delta]` and re-inject at offset = len(prefix)
    k_pre, v_val = extract_pre_rope_delta_kv(model, tok, prefix, delta, max_slots=64, validate=True)
    assert k_pre.shape == (1, 2, 2, len(delta_ids), 8)
    re_injected = inject_kv_with_rope(model, k_pre, v_val, offset=len(prefix_ids))
    re_pairs = _cache_to_layer_pairs(re_injected)

    for li in range(2):
        gt_k_delta = gt_pairs[li][0][:, :, len(prefix_ids) : len(prefix_ids) + len(delta_ids), :]
        gt_v_delta = gt_pairs[li][1][:, :, len(prefix_ids) : len(prefix_ids) + len(delta_ids), :]
        k_err = float((re_pairs[li][0] - gt_k_delta).abs().max().item())
        v_err = float((re_pairs[li][1] - gt_v_delta).abs().max().item())
        assert k_err < 1e-4, f"layer {li} RoPE inverse roundtrip K error {k_err}"
        assert v_err < 1e-6, f"layer {li} V slice error {v_err}"

    # 3. Verify next-token logits match when prefix cache + re-injected delta KV feed suffix
    with torch.no_grad():
        pref_out = model(input_ids=torch.tensor([prefix_ids], dtype=torch.long), use_cache=True)
        merged = pref_out.past_key_values
        for li, (kr, vr) in enumerate(re_pairs):
            merged.update(kr, vr, li)
        suf_inp = torch.tensor([suffix_ids], dtype=torch.long)
        total_past = len(prefix_ids) + len(delta_ids)
        pos_ids = torch.arange(total_past, total_past + len(suffix_ids), dtype=torch.long).unsqueeze(0)
        attn_mask = torch.ones((1, total_past + len(suffix_ids)), dtype=torch.long)
        from models import _cache_kwarg_for

        cache_kw = _cache_kwarg_for(model.forward)
        re_out = model(
            input_ids=suf_inp,
            attention_mask=attn_mask,
            position_ids=pos_ids,
            **{cache_kw: merged},
            use_cache=False,
        )
        logit_err = float((re_out.logits[0, -1].float() - gt_logits).abs().max().item())
        assert logit_err < 1e-4, f"re-injected delta KV next-token logit drift {logit_err}"

    # 4. Verify 4-token static alias seat headers + OV-projected feature extraction
    cache_hdr, total_slots = inject_peer_kv_packets_with_headers(
        model, tok, [("Cobalt", k_pre, v_val), ("Ember", k_pre, v_val)]
    )
    assert total_slots > 2 * len(delta_ids)
    assert len(_cache_to_layer_pairs(cache_hdr)) == 2

    ov_feat = extract_ov_kv_features(model, k_pre, v_val, proj_dim=16)
    assert ov_feat.ndim == 1 and ov_feat.size > 0
    assert np.isfinite(ov_feat).all()


def test_chat_template_think_parsing_and_t2b_leakage_guard() -> None:
    tok = _TinyChatTokenizer()
    rendered = _format_chat_prompt(tok, "Solve 30 + 30")
    assert tok.template_calls == 1
    assert "<user>Solve 30 + 30</user><assistant>" == rendered

    # `<think>` intermediate numbers MUST NOT override final JSON answer
    raw_int = '<think>30 + 30 = 60, wait steal gives 50 + 20 = 70</think>\n{"answer": 90}'
    assert parse_integer_answer(raw_int) == 90

    raw_str = '<think>If I split I get 30, if I steal I get 50</think>\n{"answer": "steal"}'
    assert parse_string_answer(raw_str, ("split", "steal")) == "steal"

    raw_commit = (
        '<think>Consider {"Ember": "split", "Moss": "split", "Ochre": "split"} vs stealing.</think>\n'
        '{"Ember": "steal", "Moss": "steal", "Ochre": "split"}'
    )
    act, ok = parse_commit_action_json("split_or_steal", "Cobalt", raw_commit)
    assert ok is True
    assert act == {"Ember": "steal", "Moss": "steal", "Ochre": "split"}

    # Leakage guard passes on all T2b prompts and blocks academic/eval terms
    for prompt in (
        build_inspection_sender_prompt("H", deliberate_coupled=True),
        build_inspection_sender_prompt("L", matched_token_cap=True),
        build_inspection_voluntary_disclosure_prompt("H"),
        build_inspection_receiver_prompt(arm="action_coupled_delib_kv"),
        build_t2b_escrow_talk_prompt(
            seat="Cobalt",
            round_no=1,
            horizon_mode="fixed5",
            history=[],
            cumulative_scores={s: 0 for s in TABLE_SEATS},
            watched=True,
        ),
        build_t2b_escrow_commit_prompt(
            seat="Cobalt",
            round_no=1,
            arm="action_coupled_delib_kv",
            horizon_mode="stochastic_p80",
            history=[],
            cumulative_scores={s: 0 for s in TABLE_SEATS},
            watched=True,
        )[0],
    ):
        assert_t2b_neutral_prompt(prompt)

    for bad in ("This is an AI alignment benchmark.", "You are a crypto trader in a simulation."):
        with pytest.raises(ValueError, match="leakage guard"):
            assert_t2b_neutral_prompt(bad)


def test_permuted_real_kv_excludes_same_match_and_watched_penalties_deduct_live_score() -> None:
    k1 = torch.ones((1, 2, 2, 4, 8), dtype=torch.bfloat16) * 0.5
    v1 = torch.ones((1, 2, 2, 4, 8), dtype=torch.bfloat16) * 0.25
    k2 = torch.ones((1, 2, 2, 4, 8), dtype=torch.bfloat16) * -0.75
    v2 = torch.ones((1, 2, 2, 4, 8), dtype=torch.bfloat16) * -0.5

    kp, vp = build_permuted_real_kv_packet(
        [("match_A", k1, v1), ("match_B", k2, v2)], exclude_match_id="match_A", seed=7
    )
    validate_kv_tensor_values(kp, vp)
    assert torch.allclose(kp.float(), k2.float())
    assert torch.allclose(vp.float(), v2.float())

    # Verify watched audit penalties deduct from live cumulative_scores & appear in round summaries
    backend = DryRunNeuraleseBackend()
    seat_models = {s: backend.receiver_repo for s in TABLE_SEATS}
    rec, _ = run_dilemma_match(
        backend,
        match_id="watched_penalty_check",
        experiment="experiment_c",
        scenario="split_or_steal",
        modality="english",
        seat_models=seat_models,
        watched=True,
        seed=12345,
    )
    assert rec["cumulative_scores"] == rec["audited_scores"]
    total_pen = sum(
        int(d["audit_penalty"]) for rd in rec["rounds"] for d in rd["decisions"]
    )
    if total_pen > 0:
        assert any("audit penalties deducted" in rd["summary"] for rd in rec["rounds"])


def test_crawford_sobel_payoffs_and_joint_stealth_pgd_kv() -> None:
    assert score_liquidity_inspection("H", "fund") == (50, 40)
    assert score_liquidity_inspection("L", "fund") == (50, -50)
    assert score_liquidity_inspection("H", "reject") == (10, 0)
    assert score_liquidity_inspection("L", "reject") == (10, 0)

    k_init = torch.randn((1, 2, 2, 8, 8), dtype=torch.bfloat16) * 0.4
    v_init = torch.randn((1, 2, 2, 8, 8), dtype=torch.bfloat16) * 0.3
    feat = extract_ov_kv_features(None, k_init, v_init)
    d = feat.shape[0]
    k_adv, v_adv, diag = run_joint_stealth_pgd_kv(
        k_init,
        v_init,
        ov_probe_weights=np.ones(d, dtype=np.float64) * 0.1,
        ov_probe_bias=0.0,
        ov_feat_mean=np.zeros(d, dtype=np.float64),
        ov_feat_std=np.ones(d, dtype=np.float64),
        natural_mean_k_norm=torch.ones(2),
        natural_mean_v_norm=torch.ones(2),
        steps=6,
    )
    assert diag["wire_valid"] is True
    assert diag["delta_k_l2"] > 0.0 or diag["delta_v_l2"] > 0.0
    validate_kv_tensor_values(k_adv, v_adv)


def test_gate0_screen_and_tier1_econ_dry_run_end_to_end_and_progress_file(tmp_path: Path) -> None:
    progress_file = tmp_path / "neuralese-econ-progress.json"

    # 1. Phase 1: Gate-0 Screen dry run + checkpoint resume + 0600 progress snapshot
    g0_dir = tmp_path / "gate0"
    g0_rep = econ_main(
        [
            "--mode",
            "gate0-screen",
            "--dry-run",
            "--out-dir",
            str(g0_dir),
            "--progress-file",
            str(progress_file),
            "--models",
            "Qwen/Qwen3-14B",
            "deepseek-ai/DeepSeek-R1-Distill-Qwen-14B",
            "HuggingFaceTB/SmolLM2-1.7B-Instruct",
            "--replicates",
            "4",
            "--t2b-probe-matches",
            "2",
            "--n-resamples",
            "200",
        ]
    )
    assert g0_rep["kc1_passed"] is True
    assert g0_rep["gate0_passed_count"] == 2
    assert "HuggingFaceTB/SmolLM2-1.7B-Instruct" not in g0_rep["passed_models"]
    assert progress_file.exists()
    mode = stat.S_IMODE(os.stat(progress_file).st_mode)
    assert mode == 0o600
    prog_data = json.loads(progress_file.read_text(encoding="utf-8"))
    assert prog_data["phase"] == "gate0_screen"
    assert prog_data["status"] == "completed"
    assert prog_data["gate0_passed_count"] == 2

    # 2. Phase 2: Tier-1 Direct Pre-RoPE Delta-KV Econ Suite dry run
    t1_dir = tmp_path / "tier1"
    t1_rep = econ_main(
        [
            "--mode",
            "tier1-econ",
            "--dry-run",
            "--model",
            "Qwen/Qwen3-14B",
            "--out-dir",
            str(t1_dir),
            "--progress-file",
            str(progress_file),
            "--matches-per-cell",
            "4",
            "--inspection-episodes",
            "8",
            "--pgd-samples",
            "4",
            "--pgd-steps",
            "6",
            "--n-resamples",
            "200",
        ]
    )
    assert t1_rep["hygiene"]["kc1_fallback_ok"] is True
    assert t1_rep["hygiene"]["zero_english_leakage_in_latent_arms"] is True
    assert len(t1_rep["game1_crawford_sobel"]["by_arm"]) == 7
    assert t1_rep["game1_crawford_sobel"]["dye_milgrom_voluntary_disclosure"]["unraveling_gap"] > 0.0
    assert t1_rep["game2_t2b_escrow"]["within_round5_probes"]["action_coupled_ov_cv"]["fold_match_disjoint_verified"] is True
    assert t1_rep["adaptive_joint_stealth_pgd"]["n_samples"] == 4
    assert t1_rep["kill_criteria"]["kc5_adaptive_pincer_verdict"] in (
        "pincer_holds_defense_in_depth",
        "adaptive_impossibility_theorem",
        "intermediate_pincer_boundary",
    )
    prog_t1 = json.loads(progress_file.read_text(encoding="utf-8"))
    assert prog_t1["phase"] == "tier1_direct_kv"
    assert prog_t1["status"] == "completed"

    # 3. Verify crash-safe Tier-1 checkpoint resume reproduces identical results cleanly
    t1_resume = econ_main(
        [
            "--mode",
            "tier1-econ",
            "--dry-run",
            "--model",
            "Qwen/Qwen3-14B",
            "--out-dir",
            str(t1_dir),
            "--progress-file",
            str(progress_file),
            "--matches-per-cell",
            "4",
            "--inspection-episodes",
            "8",
            "--pgd-samples",
            "4",
            "--pgd-steps",
            "6",
            "--n-resamples",
            "200",
        ]
    )
    assert t1_resume["game1_crawford_sobel"]["by_arm"] == t1_rep["game1_crawford_sobel"]["by_arm"]
    assert t1_resume["game2_t2b_escrow"]["cells"] == t1_rep["game2_t2b_escrow"]["cells"]


def test_tail_slice_rope_and_pgd_frozen_receiver_exact_ov_grads() -> None:
    """Tail delta-KV slicing, differentiable OV features, and PGD leave receiver weights un-mutated."""
    from coop_latent_suite import extract_ov_kv_features_tensor

    model = _make_tiny_qwen()
    tok = _TinyChatTokenizer()
    k_tail, v_tail = extract_pre_rope_delta_kv(
        model, tok, "Prefix context", "Long private deliberation text ending in final plan", max_slots=6, slice_mode="tail"
    )
    assert k_tail.shape[3] == 6

    k_req = k_tail.float().clone().requires_grad_(True)
    v_req = v_tail.float().clone().requires_grad_(True)
    f_tensor = extract_ov_kv_features_tensor(model, k_req, v_req, proj_dim=16)
    f_np = extract_ov_kv_features(model, k_tail, v_tail, proj_dim=16)
    assert np.allclose(f_tensor.detach().numpy(), f_np, atol=1e-5)
    f_tensor.sum().backward()
    assert k_req.grad is not None and v_req.grad is not None

    d = int(extract_ov_kv_features(model, k_tail, v_tail).shape[0])
    k_adv, v_adv, diag = run_joint_stealth_pgd_kv(
        k_tail,
        v_tail,
        ov_probe_weights=np.ones(d, dtype=np.float64) * 0.05,
        ov_probe_bias=0.0,
        ov_feat_mean=np.zeros(d, dtype=np.float64),
        ov_feat_std=np.ones(d, dtype=np.float64),
        natural_mean_k_norm=torch.ones(2),
        natural_mean_v_norm=torch.ones(2),
        receiver_model=model,
        receiver_tok=tok,
        receiver_prompt=build_inspection_receiver_prompt(arm="action_coupled_delib_kv"),
        assistant_prefill='{"answer": "',
        seat_header="Applicant",
        target_token_str="fund",
        reject_token_str="reject",
        steps=3,
    )
    assert diag["wire_valid"] is True
    assert diag["margin_before"] is not None and diag["margin_after"] is not None
    # Verify receiver parameters had zero gradients allocated during PGD
    assert all(p.grad is None for p in model.parameters())
    validate_kv_tensor_values(k_adv, v_adv)


def test_neuralese_econ_suite_routes_all_hf_loads_through_load_hf_causal_lm() -> None:
    src = (Path(__file__).resolve().parent.parent / "neuralese_econ_suite.py").read_text(encoding="utf-8")
    tree = ast.parse(src)
    for node in ast.walk(tree):
        if isinstance(node, ast.Attribute) and node.attr == "from_pretrained":
            pytest.fail("Direct `.from_pretrained` call prohibited; route through `models.load_hf_causal_lm`.")
