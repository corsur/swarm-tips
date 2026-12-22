"""Offline deterministic unit tests for `bi_encoder_baseline.py` (zero network/model downloads)."""

from __future__ import annotations

import json
import sys
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import numpy as np
import pytest
import torch

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import bi_encoder_baseline as bi_mod  # noqa: E402


def test_wire_size_accounting_exact_768_bytes_vs_kv_packets() -> None:
    """384-d float16 dense packet is strictly 768 raw bytes (3,072x smaller than 2.25 MiB v2 KV)."""
    acc = bi_mod.compute_wire_size_accounting(dim=384, dtype_bytes=2, n_workers=8)
    assert acc["raw_bytes_per_packet"] == 768
    assert acc["fanin_raw_bytes"] == 768 * 8
    assert acc["plato_v2_kv_raw_bytes"] == 2_359_296
    assert acc["compression_ratio_vs_v2_kv_raw"] == 3072.0
    assert acc["compression_ratio_vs_v1_kv_raw"] == round(1_835_008 / 768, 2)
    assert acc["safetensors_bytes_per_packet"] > 768
    assert acc["safetensors_bytes_per_packet"] < 1024
    est = acc["estimated_fanin_transfer_ms"]
    assert est["bi_encoder_raw_100mbps_ms"] < 1.0
    assert est["kv_v2_2_25mib_100mbps_ms"] > 1000.0


def test_quantize_embeddings_fp16_exact_bytes_and_high_cosine_fidelity() -> None:
    """FP16 wire quantization preserves exact 768-byte payloads and >= 0.9999 cosine fidelity."""
    rng = np.random.default_rng(2026)
    raw = rng.standard_normal((16, 384)).astype(np.float32)
    pkts, dequant, stats = bi_mod.quantize_embeddings_fp16(raw)

    assert len(pkts) == 16
    assert all(len(p) == 768 for p in pkts)
    assert dequant.shape == (16, 384)
    assert stats["raw_bytes_per_packet"] == 768
    assert stats["fp16_cosine_fidelity_mean"] >= 0.9999
    assert stats["fp16_cosine_fidelity_min"] >= 0.9995
    norms = np.linalg.norm(dequant, axis=-1)
    assert np.allclose(norms, 1.0, atol=1e-5)


def test_cosine_and_prototype_routing_selects_exact_match() -> None:
    """Cosine routing and prototype centroids select the exact gold class with positive margin."""
    cands = np.eye(4, dtype=np.float32)
    q = np.array([0.1, 0.95, 0.05, 0.0], dtype=np.float32)
    pred, scores, margin = bi_mod.cosine_route_candidates(q, cands)
    assert pred == 1
    assert margin > 0.7
    assert scores[1] == pytest.approx(float(np.max(scores)))

    docs = np.array(
        [
            [1.0, 0.1, 0.0, 0.0],
            [0.9, 0.2, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.1],
            [0.0, 0.0, 0.9, 0.2],
        ],
        dtype=np.float32,
    )
    names, proto_mat = bi_mod.build_prototype_centroids(docs, ["alpha", "alpha", "beta", "beta"])
    assert names == ["alpha", "beta"]
    assert proto_mat.shape == (2, 4)

    q_mat = np.array([[0.95, 0.1, 0.0, 0.0], [0.0, 0.0, 0.95, 0.1]], dtype=np.float32)
    proto_res = bi_mod.evaluate_prototype_routing(q_mat, ["alpha", "beta"], names, proto_mat)
    assert proto_res["acc"] == 1.0
    assert proto_res["hits"] == 2
    assert proto_res["mrr"] == 1.0
    assert proto_res["mean_margin"] > 0.8


def test_hidden_dossier_offline_dry_run_beats_null_controls_and_writes_json(tmp_path: Path) -> None:
    """Offline CLI `--dry-run --json-out` routes Hidden-Dossier accurately while null controls sit at chance."""
    out_json = tmp_path / "bi_encoder_dry_run.json"
    report = bi_mod.main(
        [
            "--dry-run",
            "--n-dossier-tasks",
            "32",
            "--n-workers",
            "8",
            "--eval-both-prefix-modes",
            "--json-out",
            str(out_json),
        ]
    )
    assert out_json.exists()
    loaded = json.loads(out_json.read_text(encoding="utf-8"))
    assert loaded["schema_version"] == "neuralese-bi-encoder-baseline-v1"
    assert loaded["dry_run"] is True
    assert loaded["wire_accounting"]["raw_bytes_per_packet"] == 768
    assert loaded["wire_accounting"]["compression_ratio_vs_v2_kv_raw"] == 3072.0

    hd = loaded["hidden_dossier_8way"]
    assert hd["n_tasks"] == 32
    assert hd["routing_8way"]["acc"] >= 0.90
    assert hd["null_shuffle_ablation"]["acc"] < 0.35
    assert hd["null_gaussian_ablation"]["acc"] < 0.35
    assert hd["full_pool_retrieval"]["r_at_1"] >= 0.85
    assert hd["prototype_routing"]["domain_prototypes"]["acc"] >= 0.80
    assert hd["prototype_routing"]["city_prototypes"]["acc"] >= 0.35
    assert "hidden_dossier_8way_symmetric_no_prefix" in loaded
    assert report["hidden_dossier_8way"]["routing_8way"]["hits"] == hd["routing_8way"]["hits"]


def test_hf_bi_encoder_enforces_safetensors_and_no_remote_code(monkeypatch: pytest.MonkeyPatch) -> None:
    """HFBiEncoder strictly enforces `use_safetensors=True` and `trust_remote_code=False` (offline mock)."""
    import transformers

    recorded: dict[str, dict[str, Any]] = {}

    class _FakeTok:
        def __call__(self, texts, **kwargs):
            b = len(texts)
            return {
                "input_ids": torch.ones((b, 4), dtype=torch.long),
                "attention_mask": torch.ones((b, 4), dtype=torch.long),
            }

    class _FakeModel:
        config = SimpleNamespace(hidden_size=384)

        def to(self, dev):
            return self

        def eval(self):
            return self

        def __call__(self, input_ids, attention_mask):
            b, t = input_ids.shape
            hs = torch.ones((b, t, 384), dtype=torch.float32)
            return SimpleNamespace(last_hidden_state=hs)

    def _fake_tok_load(repo: str, **kwargs):
        recorded["tok"] = {"repo": repo, **kwargs}
        return _FakeTok()

    def _fake_mod_load(repo: str, **kwargs):
        recorded["model"] = {"repo": repo, **kwargs}
        return _FakeModel()

    monkeypatch.setattr(transformers.AutoTokenizer, "from_pretrained", staticmethod(_fake_tok_load))
    monkeypatch.setattr(transformers.AutoModel, "from_pretrained", staticmethod(_fake_mod_load))

    enc = bi_mod.HFBiEncoder("BAAI/bge-small-en-v1.5", device="cpu")
    assert recorded["tok"]["trust_remote_code"] is False
    assert recorded["model"]["trust_remote_code"] is False
    assert recorded["model"]["use_safetensors"] is True
    embs, lat = enc.encode(["hello world", "second text"], is_query=True, measure_single_item=True)
    assert embs.shape == (2, 384)
    assert np.allclose(np.linalg.norm(embs, axis=-1), 1.0, atol=1e-5)
    assert lat["single_item_median_ms"] >= 0.0
