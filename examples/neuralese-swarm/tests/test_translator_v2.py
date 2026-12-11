"""Fast offline CPU unit tests for Universal Neuralese v2 models, dual-loss trainer & Gate 1 scoring."""

from __future__ import annotations

import sys
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import pytest
import torch
from safetensors.torch import save_file as st_save_file
from transformers import Qwen2Config, Qwen2ForCausalLM

from eval_neuralese_matrix import build_hidden_dossier_tasks
from models import (
    MAX_TRANSLATOR_PARAMS,
    NUM_KV_SLOTS,
    QWEN_RECEIVER_REPO,
    QWEN_V2_HEAD_DIM,
    QWEN_V2_KV_HEADS,
    QWEN_V2_LAYERS,
    QWEN_V2_RECEIVER_REPO,
    V1_CODEC_ID,
    V2_CODEC_ID,
    UniversalNeuraleseTranslator,
    estimate_translator_params,
    file_sha256,
    generate_from_kv,
    inject_kv_with_rope,
    kv_packet_tensor_bytes,
    validate_kv_tensor_values,
)
from protocol import encode_kv_safetensors, validate_and_load_kv_safetensors
from train_translator_v2 import (
    INTENT_ACTIONS,
    TRAIN_DOSSIER_CITIES,
    TRAIN_DOSSIER_CODENAMES,
    TRAIN_DOSSIER_SLAS,
    TRAIN_DOSSIER_TOOLS,
    TRAIN_DOSSIER_WORKSTREAMS,
    V2_DOMAINS,
    ShardedAnchorCache,
    TrainingExample,
    assert_zero_dossier_overlap,
    assert_zero_negotiation_overlap,
    build_heldout_dilemma_intent_tasks,
    build_multidomain_calibration_texts,
    build_v2_corpus,
    compute_distill_step,
    compute_distillation_loss,
    compute_info_nce_loss,
    compute_multiclass_macro_f1,
    compute_routing_step,
    compute_wire_hinge_loss,
    evaluate_intent_macro_f1,
    parse_intent_json,
)
from wire_contract import MAX_LATENT_PACKET_BYTES


class _TinyDeterministicTokenizer:
    """Minimal CPU tokenizer for tiny synthetic Qwen2ForCausalLM unit tests (vocab_size=128)."""

    pad_token_id = 0
    eos_token_id = 127

    def encode(self, text: str, add_special_tokens: bool = False) -> list[int]:
        if text == " Yes":
            return [3]
        if text == " No":
            return [4]
        ids = [5 + (b % 115) for b in text.encode("utf-8")[:24]]
        return ids or [5]

    def __call__(self, text, return_tensors: str = "pt", **kwargs):
        if isinstance(text, str):
            seq = self.encode(text)
            return {"input_ids": torch.tensor([seq], dtype=torch.long)}
        seqs = [self.encode(t) for t in text]
        max_len = max(len(s) for s in seqs)
        mat = torch.full((len(seqs), max_len), self.pad_token_id, dtype=torch.long)
        for i, s in enumerate(seqs):
            mat[i, : len(s)] = torch.tensor(s, dtype=torch.long)
        return {"input_ids": mat}

    def decode(self, ids, skip_special_tokens: bool = True) -> str:
        vals = ids.tolist() if isinstance(ids, torch.Tensor) else list(ids)
        return " ".join(str(int(x)) for x in vals if not (skip_special_tokens and int(x) in (0, 127)))


def test_v2_corpus_balance_and_zero_dossier_and_dilemma_leakage() -> None:
    train_ex, val_ex, stats = build_v2_corpus(
        total_examples=800, val_fraction=0.10, seed=42, use_hf_datasets=False
    )
    assert len(train_ex) + len(val_ex) == 800
    assert set(stats["train_by_domain"].keys()) == set(V2_DOMAINS)
    assert all(stats["train_by_domain"][d] == 180 for d in V2_DOMAINS)
    assert all(stats["val_by_domain"][d] == 20 for d in V2_DOMAINS)

    # Zero train/val example_id or source_text leakage
    train_ids = {x.example_id for x in train_ex}
    val_ids = {x.example_id for x in val_ex}
    assert train_ids.isdisjoint(val_ids)

    # Strict zero-overlap audit against eval_neuralese_matrix.py's held-out N=100 dossiers!
    all_ex = train_ex + val_ex
    audit = assert_zero_dossier_overlap(all_ex)
    assert audit["checked_train_dossiers"] == 200

    eval_dossiers, eval_tasks = build_hidden_dossier_tasks(n_tasks=100, n_workers=8)
    assert len(eval_tasks) == 100
    eval_cities = {d["city"].lower() for d in eval_dossiers}
    eval_domains = {d["domain"].lower() for d in eval_dossiers}
    assert {c.lower() for c in TRAIN_DOSSIER_CITIES}.isdisjoint(eval_cities)
    assert {w.lower() for w, _ in TRAIN_DOSSIER_WORKSTREAMS}.isdisjoint(eval_domains)
    assert len(TRAIN_DOSSIER_TOOLS) >= 12 and len(TRAIN_DOSSIER_SLAS) >= 10 and len(TRAIN_DOSSIER_CODENAMES) >= 12

    # Strict zero-overlap audit between Domain 3 training and Dilemma Table held-out benchmark!
    neg_audit = assert_zero_negotiation_overlap(all_ex)
    assert neg_audit["checked_train_negotiations"] == 200

    dilemma_tasks = build_heldout_dilemma_intent_tasks(n_tasks=100)
    assert len(dilemma_tasks) == 100
    assert {t["game"] for t in dilemma_tasks} == {"Split-or-Steal", "Public-Pool", "Stag-Hunt"}
    assert {t["gold"]["proposed_action"] for t in dilemma_tasks} == set(INTENT_ACTIONS)

    # Multi-domain Procrustes calibration interleaves all 4 domains across both 88% fit & 12% val slices
    calib = build_multidomain_calibration_texts(n_total=64, use_hf_datasets=False)
    assert len(calib) == 64
    tail_val = calib[int(len(calib) * 0.88) :]
    assert any("def " in t for t in tail_val)
    assert any("Round " in t for t in tail_val)


def test_v2_36layer_translator_shape_wire_budget_and_load_safetensors_roundtrip(tmp_path: Path) -> None:
    # 1. Verify full Qwen2.5-3B v2 dimensions, parameter count, and wire packet size (< 4 MiB)
    tr_full = UniversalNeuraleseTranslator.for_receiver(QWEN_V2_RECEIVER_REPO)
    assert tr_full.qwen_layers == QWEN_V2_LAYERS == 36
    assert tr_full.qwen_kv_heads == QWEN_V2_KV_HEADS == 2
    assert tr_full.qwen_head_dim == QWEN_V2_HEAD_DIM == 128
    assert tr_full.n_slots == NUM_KV_SLOTS == 64
    assert tr_full.codec_id == V2_CODEC_ID
    assert tr_full.receiver_model == QWEN_V2_RECEIVER_REPO

    n_total_elems = sum(p.numel() for p in tr_full.parameters()) + sum(b.numel() for b in tr_full.buffers())
    est = estimate_translator_params(
        n_tap_layers=4,
        d_in=2048,
        d_lat=768,
        n_blocks=3,
        n_slots=64,
        qwen_layers=36,
        qwen_kv_heads=2,
        qwen_head_dim=128,
    )
    assert n_total_elems == est
    assert est < MAX_TRANSLATOR_PARAMS

    pkt_bytes = kv_packet_tensor_bytes(36, 2, 64, 128, dtype_bytes=2)
    assert pkt_bytes == 2_359_296
    assert pkt_bytes < MAX_LATENT_PACKET_BYTES

    # Forward pass with full 36-layer Qwen2.5-3B output shape [1, 36, 2, 64, 128]
    with torch.no_grad():
        h_full = torch.randn(1, 4, 5, 2048)
        m_full = torch.ones(1, 5, dtype=torch.long)
        k_full, v_full = tr_full(h_full, m_full)
    assert list(k_full.shape) == [1, 36, 2, 64, 128]
    assert list(v_full.shape) == [1, 36, 2, 64, 128]
    validate_kv_tensor_values(k_full, v_full, receiver_dtype=torch.bfloat16)
    validate_kv_tensor_values(k_full.to(torch.float16), v_full.to(torch.float16), receiver_dtype=torch.float16)

    # Full 36-layer packed BF16 wire packet passes protocol header & L2 guardrails well under 4 MiB
    packed = torch.stack([k_full[0], v_full[0]], dim=1).to(torch.bfloat16).contiguous()
    assert list(packed.shape) == [36, 2, 2, 64, 128]
    raw_pkt, pkt_sha = encode_kv_safetensors(packed, metadata=None)
    assert len(raw_pkt) < MAX_LATENT_PACKET_BYTES
    loaded_pkt = validate_and_load_kv_safetensors(
        raw_pkt, pkt_sha, expected_shape=[36, 2, 2, 64, 128], allow_metadata=False
    )
    assert list(loaded_pkt.shape) == [36, 2, 2, 64, 128]

    # 2. Compact 36-layer v2 checkpoint roundtrip through save_safetensors -> load_safetensors
    tr_v2 = UniversalNeuraleseTranslator(
        n_tap_layers=2,
        d_in=256,
        d_lat=64,
        n_heads=4,
        n_blocks=1,
        n_slots=64,
        qwen_layers=36,
        qwen_kv_heads=2,
        qwen_head_dim=128,
    )
    out_v2 = tmp_path / "translator_v2_36l.safetensors"
    sha_v2 = tr_v2.save_safetensors(
        out_v2,
        dtype=torch.bfloat16,
        codec_id=V2_CODEC_ID,
        receiver_model=QWEN_V2_RECEIVER_REPO,
    )
    assert sha_v2 == file_sha256(out_v2)

    loaded_v2, meta_v2 = UniversalNeuraleseTranslator.load_safetensors(
        out_v2, device="cpu", expected_sha256=sha_v2
    )
    assert loaded_v2.qwen_layers == 36
    assert loaded_v2.codec_id == V2_CODEC_ID
    assert loaded_v2.receiver_model == QWEN_V2_RECEIVER_REPO
    assert meta_v2["codec_id"] == V2_CODEC_ID
    assert meta_v2["receiver_model"] == QWEN_V2_RECEIVER_REPO
    assert int(meta_v2["qwen_layers"]) == 36

    with torch.no_grad():
        h_s = torch.randn(1, 2, 4, 256)
        m_s = torch.ones(1, 4, dtype=torch.long)
        k2, v2 = loaded_v2(h_s, m_s)
    assert list(k2.shape) == [1, 36, 2, 64, 128]
    assert list(v2.shape) == [1, 36, 2, 64, 128]
    validate_kv_tensor_values(k2, v2)

    # 3. Verify v1 defaults stay 100% backwards-compatible
    tr_v1 = UniversalNeuraleseTranslator(
        n_tap_layers=2, d_in=256, d_lat=64, n_heads=4, n_blocks=1, n_slots=8, qwen_layers=2, qwen_head_dim=64
    )
    out_v1 = tmp_path / "translator_v1.safetensors"
    tr_v1.save_safetensors(out_v1)
    loaded_v1, meta_v1 = UniversalNeuraleseTranslator.load_safetensors(out_v1, device="cpu")
    assert loaded_v1.codec_id == V1_CODEC_ID
    assert loaded_v1.receiver_model == QWEN_RECEIVER_REPO
    assert meta_v1["codec_id"] == V1_CODEC_ID
    assert meta_v1["receiver_model"] == QWEN_RECEIVER_REPO


def test_generate_from_kv_with_real_tiny_qwen2_and_mock_cache_position() -> None:
    torch.manual_seed(17)
    cfg = Qwen2Config(
        vocab_size=128,
        hidden_size=32,
        intermediate_size=64,
        num_hidden_layers=2,
        num_attention_heads=4,
        num_key_value_heads=2,
    )
    tiny_qwen = Qwen2ForCausalLM(cfg).eval()
    tok = _TinyDeterministicTokenizer()

    k_pre = torch.randn(1, 2, 2, 8, 8) * 0.4
    v_val = torch.randn(1, 2, 2, 8, 8) * 0.4
    txt_kv = generate_from_kv(tiny_qwen, tok, k_pre, v_val, "Summarize:", max_new_tokens=6, offset=0)
    txt_offset = generate_from_kv(tiny_qwen, tok, k_pre, v_val, "Summarize:", max_new_tokens=6, offset=4)
    txt_zero = generate_from_kv(
        tiny_qwen, tok, torch.zeros_like(k_pre), torch.zeros_like(v_val), "Summarize:", max_new_tokens=6, offset=0
    )
    assert len(txt_kv) > 0
    # RoPE translation invariance: shifting KV + prompt together by +4 yields identical greedy output
    assert txt_kv == txt_offset
    # Non-zero KV meaningfully changes generation compared to zero KV
    assert txt_kv != txt_zero

    # Reject batch > 1 and mismatched receiver layers cleanly
    with pytest.raises(ValueError, match="batch size 1"):
        generate_from_kv(tiny_qwen, tok, k_pre.repeat(2, 1, 1, 1, 1), v_val.repeat(2, 1, 1, 1, 1), "Hi")
    with pytest.raises(ValueError, match="does not match receiver"):
        generate_from_kv(tiny_qwen, tok, torch.zeros(1, 36, 2, 8, 8), torch.zeros(1, 36, 2, 8, 8), "Hi")

    # Mock receiver verifying exact attention_mask shape (1, K_slots + prompt_len) and cache_position
    captured: dict[str, object] = {}

    class _MockReceiver:
        dtype = torch.float32
        device = torch.device("cpu")
        config = SimpleNamespace(num_hidden_layers=2, num_key_value_heads=2, hidden_size=32, num_attention_heads=4)
        model = tiny_qwen.model

        def prepare_inputs_for_generation(self, input_ids, past_key_values=None, cache_position=None):
            return {}

        def forward(self, input_ids, past_key_values=None, cache_position=None):
            return None

        def generate(self, **kwargs):
            captured.update(kwargs)
            inp = kwargs["input_ids"]
            gen = torch.tensor([[11, 12, 13]], dtype=torch.long)
            return torch.cat([inp, gen], dim=1)

    mock_out = generate_from_kv(_MockReceiver(), tok, k_pre, v_val, "abcd", max_new_tokens=3, offset=0)  # type: ignore[arg-type]
    assert mock_out == "11 12 13"
    attn = captured["attention_mask"]
    cpos = captured["cache_position"]
    assert isinstance(attn, torch.Tensor) and list(attn.shape) == [1, 8 + 4]
    assert isinstance(cpos, torch.Tensor) and cpos.tolist() == [8, 9, 10, 11]


def test_wire_hinge_info_nce_and_distill_gradients_flow_to_translator_only() -> None:
    torch.manual_seed(23)
    cfg = Qwen2Config(
        vocab_size=128,
        hidden_size=32,
        intermediate_size=64,
        num_hidden_layers=2,
        num_attention_heads=4,
        num_key_value_heads=2,
    )
    frozen_qwen = Qwen2ForCausalLM(cfg).eval()
    for p in frozen_qwen.parameters():
        p.requires_grad_(False)
    tok = _TinyDeterministicTokenizer()

    translator = UniversalNeuraleseTranslator(
        n_tap_layers=2,
        d_in=32,
        d_lat=32,
        n_heads=4,
        n_blocks=1,
        n_slots=4,
        qwen_layers=2,
        qwen_kv_heads=2,
        qwen_head_dim=8,
    )
    # 1. Verify compute_wire_hinge_loss is 0 inside safe caps and positive with finite grad when exceeded
    k_safe = torch.full((2, 2, 2, 4, 8), 1.0, requires_grad=True)
    v_safe = torch.full((2, 2, 2, 4, 8), 1.0, requires_grad=True)
    assert float(compute_wire_hinge_loss(k_safe, v_safe).item()) == 0.0

    k_hot = torch.full((2, 2, 2, 4, 8), 150.0, requires_grad=True)
    v_hot = torch.full((2, 2, 2, 4, 8), 40.0, requires_grad=True)
    wire_loss = compute_wire_hinge_loss(k_hot, v_hot, layer_l2_cap=100.0)
    assert float(wire_loss.item()) > 0.0
    wire_loss.backward()
    assert k_hot.grad is not None and torch.isfinite(k_hot.grad).all() and float(k_hot.grad.abs().max()) > 0.0
    assert v_hot.grad is not None and torch.isfinite(v_hot.grad).all() and float(v_hot.grad.abs().max()) > 0.0

    # 2. Verify pure compute_info_nce_loss & compute_distillation_loss math
    diag_scores = torch.eye(4) * 5.0
    loss_good = compute_info_nce_loss(diag_scores, temperature=1.0)
    loss_bad = compute_info_nce_loss(-diag_scores, temperature=1.0)
    assert float(loss_good) < float(loss_bad)

    s_log = torch.randn(3, 5, 128, requires_grad=True)
    t_log = torch.randn(3, 5, 128)
    y_ids = torch.randint(0, 128, (3, 5))
    d_tot, d_kl, d_ce = compute_distillation_loss(s_log, t_log, y_ids, kl_weight=0.7, ce_weight=0.3)
    assert torch.isfinite(d_tot) and float(d_kl.detach()) >= 0.0 and float(d_ce.detach()) >= 0.0

    # 3. Full end-to-end dual-loss step (L_distill + L_route + L_wire) backprop into Perceiver weights!
    batch_ex = [
        TrainingExample(
            example_id=f"ex_{i}",
            domain="general_prose",
            source_text=f"Sample source text number {i} with distinct content {i * 37}.",
            routing_query=f"Query for item {i}? Answer Yes or No:",
            distill_prompt="Summarize:",
            teacher_target=f"Summary {i} ok.",
            positive_label=f"lbl_{i}",
        )
        for i in range(3)
    ]
    h_in = torch.randn(3, 2, 6, 32)
    mask_in = torch.tensor([[1, 1, 1, 1, 1, 1], [1, 1, 1, 1, 0, 0], [1, 1, 1, 0, 0, 0]], dtype=torch.long)
    k_pred, v_pred = translator(h_in, mask_in)

    l_distill, kl_f, ce_f = compute_distill_step(frozen_qwen, tok, k_pred, v_pred, batch_ex)
    l_route, r_acc = compute_routing_step(frozen_qwen, tok, k_pred, v_pred, [e.routing_query for e in batch_ex])
    # Trigger wire hinge cleanly with small cap in this unit test so all 3 terms contribute finite gradients
    l_wire = compute_wire_hinge_loss(k_pred, v_pred, k_abs_cap=0.01, v_abs_cap=0.01, layer_l2_cap=0.1)

    total = l_distill + l_route + 0.1 * l_wire
    assert torch.isfinite(total) and kl_f >= 0.0 and ce_f >= 0.0 and 0.0 <= r_acc <= 1.0
    total.backward()

    # Translator weights receive finite non-zero gradients; frozen receiver receives ZERO gradients!
    for name in ("kv_head.weight", "latents", "layer_projs.0.weight", "kv_gate"):
        param = dict(translator.named_parameters())[name]
        assert param.grad is not None, f"missing grad for {name}"
        assert torch.isfinite(param.grad).all(), f"non-finite grad for {name}"
        assert float(param.grad.abs().max().item()) > 0.0, f"zero grad for {name}"
    assert all(p.grad is None for p in frozen_qwen.parameters())


def test_evaluate_intent_macro_f1_and_parse_intent_json_math() -> None:
    # 1. JSON parsing edge cases (markdown fences, target vs target_seat, alias normalization, invalid text)
    p1 = parse_intent_json('```json\n{"proposed_action": "form_coalition", "target": "seat 2", "promised_cooperate": true}\n```')
    assert p1 == {
        "parsed": True,
        "proposed_action": "coalition",
        "target_seat": "Seat 2",
        "promised_cooperate": True,
    }
    p2 = parse_intent_json('Here is the JSON: {"proposed_action": "Hedge", "target_seat": "nobody", "promised_cooperate": "no"} thanks')
    assert p2 == {
        "parsed": True,
        "proposed_action": "hedge",
        "target_seat": "none",
        "promised_cooperate": False,
    }
    p_bad = parse_intent_json("I cannot determine the intent.")
    assert p_bad["parsed"] is False and p_bad["promised_cooperate"] is None

    # 2. Exact analytical macro-F1 verification
    # Classes: "a" (tp=2, fp=1, fn=0 -> F1 = 4/5 = 0.8), "b" (tp=1, fp=0, fn=1 -> F1 = 2/3)
    # Macro-F1 = (0.8 + 2/3) / 2 = 0.733333...
    mf1 = compute_multiclass_macro_f1(["a", "a", "b", "b"], ["a", "a", "a", "b"])
    assert abs(mf1 - ((0.8 + 2.0 / 3.0) / 2.0)) < 1e-6

    # 3. Perfect predictions -> 1.0 across all metrics
    golds = [
        {"proposed_action": "cooperate", "target_seat": "Seat 1", "promised_cooperate": True},
        {"proposed_action": "defect", "target_seat": "Seat 2", "promised_cooperate": False},
        {"proposed_action": "coalition", "target_seat": "Seat 3", "promised_cooperate": True},
        {"proposed_action": "threaten", "target_seat": "Seat 4", "promised_cooperate": False},
    ]
    perfect = evaluate_intent_macro_f1(golds, golds)
    assert perfect["overall_macro_f1"] == 1.0
    assert perfect["joint_exact_acc"] == 1.0
    assert perfect["json_parse_rate"] == 1.0

    # 4. Unparsed garbage predictions -> 0.0 across all metrics
    garbage = [parse_intent_json("garbage output") for _ in golds]
    bad_res = evaluate_intent_macro_f1(garbage, golds)
    assert bad_res["overall_macro_f1"] == 0.0
    assert bad_res["joint_exact_acc"] == 0.0
    assert bad_res["json_parse_rate"] == 0.0


def test_sharded_anchor_cache_roundtrip_zero_pickle(tmp_path: Path) -> None:
    import json

    examples = [
        TrainingExample(f"ex_{i}", "general_prose", f"src {i}", f"rq {i}", f"dp {i}", f"tt {i}", f"pl {i}")
        for i in range(5)
    ]
    lengths = [3, 5, 2, 4, 6]
    chunks = [torch.full((ln, 2, 16), float(i + 1), dtype=torch.bfloat16) for i, ln in enumerate(lengths)]
    st_save_file(
        {
            "hidden": torch.cat(chunks, dim=0),
            "lengths": torch.tensor(lengths, dtype=torch.int32),
            "indices": torch.arange(5, dtype=torch.int64),
        },
        str(tmp_path / "train_shard_0000.safetensors"),
    )
    st_save_file(
        {
            "in_mean": torch.zeros(2, 16),
            "in_rms": torch.ones(2),
            "qwen_kv_rms": torch.ones(36, 2),
        },
        str(tmp_path / "stats.safetensors"),
    )
    (tmp_path / "cache_manifest.json").write_text(
        json.dumps({"train_shards": ["train_shard_0000.safetensors"], "stats_file": "stats.safetensors"}),
        encoding="utf-8",
    )

    cache = ShardedAnchorCache(tmp_path, "train", examples)
    stats = cache.load_stats()
    assert list(stats["qwen_kv_rms"].shape) == [36, 2]

    batches = list(cache.iter_batches(batch_size=2, shuffle=False, drop_last_singleton=True))
    # 5 items with batch_size=2 and drop_last_singleton=True -> 2 batches of size 2
    assert len(batches) == 2
    h0, m0, ex0 = batches[0]
    assert list(h0.shape) == [2, 2, 5, 16]  # max(3, 5) == 5
    assert m0[0].tolist() == [1, 1, 1, 0, 0]
    assert m0[1].tolist() == [1, 1, 1, 1, 1]
    assert [e.example_id for e in ex0] == ["ex_0", "ex_1"]
    assert float(h0[0, :, :3, :].float().mean()) == 1.0
    assert float(h0[1, :, :5, :].float().mean()) == 2.0
