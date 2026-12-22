#!/usr/bin/env python3
"""Dense-Embedding Bi-Encoder Routing Baseline (`BAAI/bge-small-en-v1.5`).

Provides a reproducible, compact dense-retrieval baseline (`384-d float16 = 768` bytes/packet
vs. `2.25 MiB` Plato's Key v2 KV packet — `3,072x` smaller wire payload) head-to-head against
KV-cache Neuralese and English summaries on the exact Level 2B Hidden-Dossier 8-way routing
tasks (`eval_neuralese_matrix.build_hidden_dossier_tasks`), full-pool retrieval, prototype
centroid routing, and optional Level 2A MBPP sanitized test routing (intact & AST-stripped).

Security & offline hygiene:
  - Enforces `use_safetensors=True` and `trust_remote_code=False` on all HF loads.
  - Supports deterministic zero-network `OfflineHashBiEncoder` (`--dry-run`) so unit tests run
    in <1s without downloading model weights.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import random
import re
import time
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Protocol, Sequence

os.environ.setdefault("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1")
os.environ.setdefault("TOKENIZERS_PARALLELISM", "false")

import numpy as np
import torch
import torch.nn.functional as F
from safetensors.numpy import save as safetensors_np_save

from eval_neuralese_matrix import (
    build_hidden_dossier_tasks,
    strip_python_identifiers,
    wilson_ci95,
)
from models import _resolve_hf_revision, default_device, sync_device

DEFAULT_BI_ENCODER_MODEL = "BAAI/bge-small-en-v1.5"
DEFAULT_BI_ENCODER_DIM = 384
BGE_QUERY_INSTRUCTION = "Represent this sentence for searching relevant passages: "

# Reference wire payload sizes for direct comparison against KV-cache Neuralese
PLATO_V1_KV_RAW_BYTES = 28 * 2 * 2 * 64 * 128 * 2  # 1,835,008 B (1.75 MiB, Qwen2.5-1.5B)
PLATO_V1_KV_FRAMED_BYTES = 1835216  # published .safetensors packet size in neuralese-experiment.json
PLATO_V2_KV_RAW_BYTES = 36 * 2 * 2 * 64 * 128 * 2  # 2,359,296 B (2.25 MiB, Qwen2.5-3B)

# Published reference metrics from corsur/swarm-tips & coordination-app research archives
PUBLISHED_REFERENCE_BENCHMARKS: dict[str, Any] = {
    "hidden_dossier_8way_n100": {
        "platos_key_v1_anchor_smollm2": {
            "acc": 0.14,
            "hits": 14,
            "total": 100,
            "ci95": [0.0853, 0.2214],
            "wire_bytes_raw": PLATO_V1_KV_RAW_BYTES,
            "wire_bytes_framed": PLATO_V1_KV_FRAMED_BYTES,
            "note": "Code-only v1 translator zero-shot transfer (11-20% across 4 models).",
        },
        "platos_key_v2_anchor_smollm2": {
            "acc": 0.76,
            "hits": 76,
            "total": 100,
            "ci95": [0.6677, 0.8331],
            "null_kv_shuffle_acc": 0.12,
            "wire_bytes_raw": PLATO_V2_KV_RAW_BYTES,
            "note": "Multi-domain v2 translator on Qwen2.5-3B receiver (cross-family peaks at 87.5% Qwen2.5-3B / 85.0% Qwen2.5-1.5B).",
        },
        "english_48tok_summary_n40": {
            "acc": 1.0,
            "hits": 40,
            "total": 40,
            "ci95": [0.9124, 1.0],
            "total_parallel_ms": 510.0,
            "note": "SmolLM2-1.7B 48-token summary scored by Qwen2.5-1.5B.",
        },
    },
    "mbpp_8way_n150": {
        "platos_key_v1_mixed_10family": {
            "intact_acc": 0.8667,
            "intact_hits": 130,
            "intact_total": 150,
            "stripped_acc": 0.6667,
            "stripped_hits": 100,
            "stripped_total": 150,
            "parallel_compute_ms": 164.9,
            "coord_ms": 94.2,
            "wire_bytes_framed": PLATO_V1_KV_FRAMED_BYTES,
        },
        "english_64tok_n80": {
            "intact_acc": 0.8875,
            "intact_hits": 71,
            "intact_total": 80,
            "stripped_acc": 0.65,
            "stripped_hits": 52,
            "stripped_total": 80,
            "total_parallel_ms": 558.6,
            "coord_ms": 188.5,
        },
    },
}


class DenseEmbedder(Protocol):
    """Minimal interface for dense text embedders (live HF or deterministic offline)."""

    model_name: str
    dim: int
    device_label: str
    query_instruction: str

    def encode(
        self,
        texts: Sequence[str],
        *,
        batch_size: int = 32,
        is_query: bool = False,
        measure_single_item: bool = False,
    ) -> tuple[np.ndarray, dict[str, float]]:
        ...


def _l2_normalize_np(arr: np.ndarray) -> np.ndarray:
    arr_f = np.asarray(arr, dtype=np.float32)
    if arr_f.ndim == 1:
        norm = float(np.linalg.norm(arr_f))
        return arr_f / max(norm, 1e-12)
    norms = np.linalg.norm(arr_f, axis=-1, keepdims=True)
    return arr_f / np.maximum(norms, 1e-12)


def quantize_embeddings_fp16(
    embs: np.ndarray,
) -> tuple[list[bytes], np.ndarray, dict[str, Any]]:
    """Quantize L2-normalized embeddings to exact `float16` wire packets (`dim * 2` bytes).

    Returns:
      - `raw_packets`: list of little-endian IEEE-754 float16 raw byte buffers (`768` B for `dim=384`)
      - `dequant_embs`: L2-normalized float32 embeddings reconstructed strictly from `raw_packets`
      - `stats`: byte counts (raw + `.safetensors` framed) and fp32-vs-fp16 cosine fidelity
    """
    norm_f32 = _l2_normalize_np(embs)
    if norm_f32.ndim != 2 or norm_f32.shape[0] == 0:
        raise ValueError(f"Expected non-empty 2D embedding array, got shape {norm_f32.shape}")

    n_items, dim = int(norm_f32.shape[0]), int(norm_f32.shape[1])
    arr_f16 = np.ascontiguousarray(norm_f32.astype("<f2"))
    raw_packets: list[bytes] = [arr_f16[i].tobytes() for i in range(n_items)]
    framed_bytes = len(safetensors_np_save({"embedding": arr_f16[0]}))

    reconstructed = np.stack(
        [np.frombuffer(buf, dtype="<f2").astype(np.float32) for buf in raw_packets],
        axis=0,
    )
    dequant_embs = _l2_normalize_np(reconstructed)
    cos_fid = np.sum(norm_f32 * dequant_embs, axis=-1)

    stats = {
        "n_packets": n_items,
        "dim": dim,
        "dtype": "float16",
        "raw_bytes_per_packet": int(len(raw_packets[0])),
        "safetensors_bytes_per_packet": int(framed_bytes),
        "fp16_cosine_fidelity_mean": round(float(np.mean(cos_fid)), 6),
        "fp16_cosine_fidelity_min": round(float(np.min(cos_fid)), 6),
    }
    return raw_packets, dequant_embs, stats


def compute_wire_size_accounting(
    dim: int = DEFAULT_BI_ENCODER_DIM,
    dtype_bytes: int = 2,
    safetensors_bytes: int | None = None,
    n_workers: int = 8,
) -> dict[str, Any]:
    """Exact wire-size & bandwidth comparison between dense float16 packets and KV-cache packets."""
    raw_bytes = int(dim) * int(dtype_bytes)
    if safetensors_bytes is None:
        sample = np.zeros((int(dim),), dtype="<f2")
        safetensors_bytes = len(safetensors_np_save({"embedding": sample}))
    framed = int(safetensors_bytes)

    def _tx_ms(num_bytes: int, mbps: float) -> float:
        bits = float(num_bytes) * 8.0
        return round(bits / (mbps * 1e6) * 1000.0, 4)

    return {
        "embedding_dim": int(dim),
        "wire_dtype": "float16" if dtype_bytes == 2 else f"bytes{dtype_bytes}",
        "raw_bytes_per_packet": raw_bytes,
        "safetensors_bytes_per_packet": framed,
        "fanin_raw_bytes": raw_bytes * int(n_workers),
        "fanin_safetensors_bytes": framed * int(n_workers),
        "plato_v1_kv_raw_bytes": PLATO_V1_KV_RAW_BYTES,
        "plato_v1_kv_framed_bytes": PLATO_V1_KV_FRAMED_BYTES,
        "plato_v2_kv_raw_bytes": PLATO_V2_KV_RAW_BYTES,
        "compression_ratio_vs_v1_kv_raw": round(PLATO_V1_KV_RAW_BYTES / raw_bytes, 2),
        "compression_ratio_vs_v1_kv_framed": round(PLATO_V1_KV_FRAMED_BYTES / framed, 2),
        "compression_ratio_vs_v2_kv_raw": round(PLATO_V2_KV_RAW_BYTES / raw_bytes, 2),
        "compression_ratio_vs_v2_kv_framed": round(PLATO_V2_KV_RAW_BYTES / framed, 2),
        "estimated_fanin_transfer_ms": {
            "n_workers": int(n_workers),
            "bi_encoder_raw_10mbps_ms": _tx_ms(raw_bytes * int(n_workers), 10.0),
            "bi_encoder_raw_100mbps_ms": _tx_ms(raw_bytes * int(n_workers), 100.0),
            "bi_encoder_raw_1000mbps_ms": _tx_ms(raw_bytes * int(n_workers), 1000.0),
            "kv_v2_2_25mib_10mbps_ms": _tx_ms(PLATO_V2_KV_RAW_BYTES * int(n_workers), 10.0),
            "kv_v2_2_25mib_100mbps_ms": _tx_ms(PLATO_V2_KV_RAW_BYTES * int(n_workers), 100.0),
            "kv_v2_2_25mib_1000mbps_ms": _tx_ms(PLATO_V2_KV_RAW_BYTES * int(n_workers), 1000.0),
        },
    }


def cosine_route_candidates(
    query_emb: np.ndarray,
    cand_embs: np.ndarray,
) -> tuple[int, np.ndarray, float]:
    """Score normalized candidate embeddings via cosine similarity and return `(argmax, scores, margin)`."""
    q = _l2_normalize_np(query_emb)
    c = _l2_normalize_np(cand_embs)
    scores = c @ q
    pred = int(np.argmax(scores))
    if len(scores) >= 2:
        order = np.argsort(scores)[::-1]
        margin = float(scores[order[0]] - scores[order[1]])
    else:
        margin = 0.0
    return pred, scores, margin


def build_prototype_centroids(
    doc_embs: np.ndarray,
    labels: Sequence[str],
) -> tuple[list[str], np.ndarray]:
    """Compute L2-normalized class prototype centroids from document embeddings."""
    if len(doc_embs) != len(labels):
        raise ValueError("doc_embs and labels must have equal length")
    grouped: dict[str, list[np.ndarray]] = {}
    for emb, lab in zip(doc_embs, labels):
        grouped.setdefault(str(lab), []).append(np.asarray(emb, dtype=np.float32))
    proto_names = sorted(grouped.keys())
    proto_vecs = [_l2_normalize_np(np.mean(np.stack(grouped[name], axis=0), axis=0)) for name in proto_names]
    return proto_names, np.stack(proto_vecs, axis=0)


def evaluate_prototype_routing(
    query_embs: np.ndarray,
    query_labels: Sequence[str],
    proto_names: Sequence[str],
    proto_matrix: np.ndarray,
) -> dict[str, Any]:
    """Route queries directly to L2-normalized class prototypes via cosine similarity."""
    if len(query_embs) != len(query_labels):
        raise ValueError("query_embs and query_labels must have equal length")
    name_to_idx = {str(n): i for i, n in enumerate(proto_names)}
    hits = 0
    margins: list[float] = []
    lat_ms: list[float] = []
    mrr_sum = 0.0
    for q_emb, gold_label in zip(query_embs, query_labels):
        t0 = time.perf_counter()
        pred, scores, margin = cosine_route_candidates(q_emb, proto_matrix)
        lat_ms.append((time.perf_counter() - t0) * 1000.0)
        gold_idx = name_to_idx[str(gold_label)]
        if pred == gold_idx:
            hits += 1
        order = np.argsort(scores)[::-1].tolist()
        rank = order.index(gold_idx) + 1
        mrr_sum += 1.0 / float(rank)
        margins.append(margin)
    total = len(query_labels)
    lo, hi = wilson_ci95(hits, total)
    return {
        "n_prototypes": len(proto_names),
        "random_chance": round(1.0 / max(len(proto_names), 1), 4),
        "acc": round(hits / max(total, 1), 4),
        "hits": int(hits),
        "total": int(total),
        "ci95": [lo, hi],
        "mrr": round(mrr_sum / max(total, 1), 4),
        "mean_margin": round(float(np.mean(margins)), 4) if margins else 0.0,
        "coord_ms": round(float(np.median(lat_ms)), 4) if lat_ms else 0.0,
    }


@dataclass
class OfflineHashBiEncoder:
    """Deterministic zero-network dense embedder for fast offline unit tests (`<1s` in CI)."""

    model_name: str = "offline/hash-bge-384"
    dim: int = DEFAULT_BI_ENCODER_DIM
    device_label: str = "cpu (offline deterministic)"
    query_instruction: str = ""

    def _embed_one(self, text: str) -> np.ndarray:
        vec = np.zeros((self.dim,), dtype=np.float32)
        tokens = re.findall(r"[a-z0-9]+", text.lower())
        features = list(tokens) + [f"{tokens[i]}_{tokens[i + 1]}" for i in range(len(tokens) - 1)]
        if not features:
            vec[0] = 1.0
            return vec
        for feat in features:
            digest = hashlib.blake2b(feat.encode("utf-8"), digest_size=8).digest()
            idx = int.from_bytes(digest[:4], "little") % self.dim
            sign = 1.0 if (digest[4] & 1) == 0 else -1.0
            vec[idx] += sign
        return _l2_normalize_np(vec)

    def encode(
        self,
        texts: Sequence[str],
        *,
        batch_size: int = 32,
        is_query: bool = False,
        measure_single_item: bool = False,
    ) -> tuple[np.ndarray, dict[str, float]]:
        prefix = self.query_instruction if is_query and self.query_instruction else ""
        prefixed = [prefix + t for t in texts]
        single_ms: list[float] = []
        rows: list[np.ndarray] = []
        t_all = time.perf_counter()
        for t in prefixed:
            t0 = time.perf_counter()
            rows.append(self._embed_one(t))
            single_ms.append((time.perf_counter() - t0) * 1000.0)
        batch_total_ms = (time.perf_counter() - t_all) * 1000.0
        arr = np.stack(rows, axis=0) if rows else np.empty((0, self.dim), dtype=np.float32)
        return arr, {
            "single_item_median_ms": round(float(np.median(single_ms)), 4) if single_ms else 0.0,
            "single_item_p95_ms": round(float(np.percentile(single_ms, 95)), 4) if single_ms else 0.0,
            "batched_ms_per_item": round(batch_total_ms / max(len(prefixed), 1), 4),
            "batched_total_ms": round(batch_total_ms, 3),
        }


class HFBiEncoder:
    """HuggingFace dense bi-encoder (`BAAI/bge-small-en-v1.5`) enforcing safetensors & no remote code."""

    def __init__(
        self,
        model_name: str = DEFAULT_BI_ENCODER_MODEL,
        *,
        device: str | torch.device | None = None,
        pooling: str = "cls",
        query_instruction: str = BGE_QUERY_INSTRUCTION,
        max_length: int = 512,
        revision: str | None = None,
    ) -> None:
        from transformers import AutoModel, AutoTokenizer

        self.model_name = model_name
        self.pooling = pooling
        self.query_instruction = query_instruction
        self.max_length = int(max_length)
        self.device = default_device() if device in (None, "auto") else torch.device(device)
        resolved_revision = _resolve_hf_revision(model_name, revision)

        tok_kwargs: dict[str, Any] = {"trust_remote_code": False}
        mod_kwargs: dict[str, Any] = {
            "use_safetensors": True,
            "trust_remote_code": False,
        }
        if resolved_revision is not None:
            tok_kwargs["revision"] = resolved_revision
            mod_kwargs["revision"] = resolved_revision

        self.tokenizer = AutoTokenizer.from_pretrained(model_name, **tok_kwargs)
        self.model = AutoModel.from_pretrained(model_name, **mod_kwargs)
        self.model.to(self.device)
        self.model.eval()
        self.dim = int(getattr(self.model.config, "hidden_size", DEFAULT_BI_ENCODER_DIM))
        if self.device.type == "mps":
            self.device_label = f"mps ({platform.machine()} / Apple Silicon)"
        elif self.device.type == "cuda":
            self.device_label = f"cuda ({torch.cuda.get_device_name(0)})"
        else:
            self.device_label = f"cpu ({platform.processor() or platform.machine()})"

    @torch.no_grad()
    def _forward_chunk(self, texts: Sequence[str]) -> np.ndarray:
        enc = self.tokenizer(
            list(texts),
            padding=True,
            truncation=True,
            max_length=self.max_length,
            return_tensors="pt",
        )
        enc = {k: v.to(self.device) for k, v in enc.items()}
        out = self.model(**enc)
        hidden = out.last_hidden_state.float()
        if self.pooling == "cls":
            pooled = hidden[:, 0, :]
        elif self.pooling == "mean":
            mask = enc["attention_mask"].unsqueeze(-1).float()
            pooled = (hidden * mask).sum(dim=1) / mask.sum(dim=1).clamp_min(1e-6)
        else:
            raise ValueError(f"Unsupported pooling mode: {self.pooling!r}")
        normed = F.normalize(pooled, p=2, dim=-1)
        return normed.detach().cpu().numpy().astype(np.float32)

    @torch.no_grad()
    def encode(
        self,
        texts: Sequence[str],
        *,
        batch_size: int = 32,
        is_query: bool = False,
        measure_single_item: bool = False,
    ) -> tuple[np.ndarray, dict[str, float]]:
        prefix = self.query_instruction if is_query and self.query_instruction else ""
        prefixed = [prefix + t for t in texts]
        if not prefixed:
            return np.empty((0, self.dim), dtype=np.float32), {
                "single_item_median_ms": 0.0,
                "single_item_p95_ms": 0.0,
                "batched_ms_per_item": 0.0,
                "batched_total_ms": 0.0,
            }

        # Warmup pass so first-call kernel compilation is excluded from steady-state timings
        _ = self._forward_chunk([prefixed[0]])
        sync_device(self.device)

        # Batched encoding (produces the embeddings used for routing)
        chunks: list[np.ndarray] = []
        sync_device(self.device)
        t_batch = time.perf_counter()
        for start in range(0, len(prefixed), max(1, int(batch_size))):
            chunks.append(self._forward_chunk(prefixed[start : start + max(1, int(batch_size))]))
        sync_device(self.device)
        batched_total_ms = (time.perf_counter() - t_batch) * 1000.0
        all_embs = np.concatenate(chunks, axis=0)

        # Single-item latency measurement (batch_size=1, directly comparable to single-worker KV encode)
        single_ms: list[float] = []
        if measure_single_item:
            sample_n = min(len(prefixed), 40)
            for txt in prefixed[:sample_n]:
                sync_device(self.device)
                t0 = time.perf_counter()
                _ = self._forward_chunk([txt])
                sync_device(self.device)
                single_ms.append((time.perf_counter() - t0) * 1000.0)

        return all_embs, {
            "single_item_median_ms": round(float(np.median(single_ms)), 3) if single_ms else round(batched_total_ms / len(prefixed), 3),
            "single_item_p95_ms": round(float(np.percentile(single_ms, 95)), 3) if single_ms else round(batched_total_ms / len(prefixed), 3),
            "batched_ms_per_item": round(batched_total_ms / len(prefixed), 3),
            "batched_total_ms": round(batched_total_ms, 2),
        }


def _evaluate_kway_cosine(
    tasks: Sequence[dict[str, Any]],
    query_embs: np.ndarray,
    cand_lookup: dict[int, np.ndarray],
    *,
    ablation: str | None = None,
    seed: int = 9991,
) -> tuple[dict[str, Any], list[bool]]:
    """Run exact K-way cosine similarity routing with optional Null-Shuffle / Null-Gaussian ablations."""
    hits_vec: list[bool] = []
    margins: list[float] = []
    coord_ms: list[float] = []
    mrr_sum = 0.0
    abl_rng = random.Random(int(seed))
    g_rng = np.random.default_rng(int(seed) + 1)

    for ti, task in enumerate(tasks):
        cands = list(task["cand_indices"])
        if ablation == "shuffle":
            perm = list(range(len(cands)))
            abl_rng.shuffle(perm)
            cands = [cands[p] for p in perm]
        cand_mat = np.stack([cand_lookup[idx] for idx in cands], axis=0)
        if ablation == "gaussian_noise":
            noise = g_rng.standard_normal(size=cand_mat.shape).astype(np.float32)
            cand_mat = _l2_normalize_np(noise)

        t0 = time.perf_counter()
        pred, scores, margin = cosine_route_candidates(query_embs[ti], cand_mat)
        coord_ms.append((time.perf_counter() - t0) * 1000.0)

        gold_slot = int(task["gold_slot"])
        hits_vec.append(pred == gold_slot)
        margins.append(margin)
        order = np.argsort(scores)[::-1].tolist()
        mrr_sum += 1.0 / float(order.index(gold_slot) + 1)

    total = len(hits_vec)
    hits = sum(1 for h in hits_vec if h)
    lo, hi = wilson_ci95(hits, total)
    return (
        {
            "acc": round(hits / max(total, 1), 4),
            "hits": int(hits),
            "total": int(total),
            "ci95": [lo, hi],
            "mrr": round(mrr_sum / max(total, 1), 4),
            "mean_margin": round(float(np.mean(margins)), 4) if margins else 0.0,
            "coord_ms": round(float(np.median(coord_ms)), 4) if coord_ms else 0.0,
        },
        hits_vec,
    )


def evaluate_hidden_dossier_bi_encoder(
    embedder: DenseEmbedder,
    *,
    n_tasks: int = 100,
    n_workers: int = 8,
    batch_size: int = 32,
    seed: int = 9991,
    include_prototype_routing: bool = True,
    measure_single_item: bool = True,
) -> dict[str, Any]:
    """Evaluate a dense bi-encoder (`384-d float16`) on Level 2B Hidden-Dossier routing tasks."""
    dossiers, tasks = build_hidden_dossier_tasks(n_tasks=int(n_tasks), n_workers=int(n_workers))
    needed_idx = sorted({idx for t in tasks for idx in t["cand_indices"]})
    doc_texts = [dossiers[idx]["doc"] for idx in needed_idx]
    query_texts = [t["query"] for t in tasks]

    raw_doc_embs, doc_lat = embedder.encode(
        doc_texts, batch_size=batch_size, is_query=False, measure_single_item=measure_single_item
    )
    raw_query_embs, query_lat = embedder.encode(
        query_texts, batch_size=batch_size, is_query=True, measure_single_item=measure_single_item
    )

    # Round-trip strictly through `float16` wire packets (768 B for 384-d) before scoring!
    _doc_pkts, doc_embs_wire, doc_quant_stats = quantize_embeddings_fp16(raw_doc_embs)
    _q_pkts, query_embs_wire, query_quant_stats = quantize_embeddings_fp16(raw_query_embs)
    cand_lookup = {idx: doc_embs_wire[pos] for pos, idx in enumerate(needed_idx)}

    res_8way, _ = _evaluate_kway_cosine(tasks, query_embs_wire, cand_lookup, ablation=None, seed=seed)
    res_null_shuf, _ = _evaluate_kway_cosine(tasks, query_embs_wire, cand_lookup, ablation="shuffle", seed=seed)
    res_null_gauss, _ = _evaluate_kway_cosine(tasks, query_embs_wire, cand_lookup, ablation="gaussian_noise", seed=seed)

    # Full-pool 1-vs-N retrieval over all encoded dossiers
    idx_to_pool_pos = {idx: pos for pos, idx in enumerate(needed_idx)}
    pool_hits_1 = 0
    pool_hits_5 = 0
    pool_mrr_sum = 0.0
    pool_margins: list[float] = []
    pool_coord_ms: list[float] = []
    for ti, task in enumerate(tasks):
        gold_doc_idx = task["cand_indices"][task["gold_slot"]]
        gold_pool_pos = idx_to_pool_pos[gold_doc_idx]
        t0 = time.perf_counter()
        pred, scores, margin = cosine_route_candidates(query_embs_wire[ti], doc_embs_wire)
        pool_coord_ms.append((time.perf_counter() - t0) * 1000.0)
        order = np.argsort(scores)[::-1].tolist()
        rank = order.index(gold_pool_pos) + 1
        if pred == gold_pool_pos:
            pool_hits_1 += 1
        if rank <= 5:
            pool_hits_5 += 1
        pool_mrr_sum += 1.0 / float(rank)
        pool_margins.append(margin)
    p1_lo, p1_hi = wilson_ci95(pool_hits_1, len(tasks))
    full_pool_res = {
        "pool_size": len(needed_idx),
        "r_at_1": round(pool_hits_1 / max(len(tasks), 1), 4),
        "r_at_1_hits": int(pool_hits_1),
        "r_at_1_ci95": [p1_lo, p1_hi],
        "r_at_5": round(pool_hits_5 / max(len(tasks), 1), 4),
        "r_at_5_hits": int(pool_hits_5),
        "total": int(len(tasks)),
        "mrr": round(pool_mrr_sum / max(len(tasks), 1), 4),
        "mean_margin": round(float(np.mean(pool_margins)), 4) if pool_margins else 0.0,
        "coord_ms": round(float(np.median(pool_coord_ms)), 4) if pool_coord_ms else 0.0,
    }

    proto_res: dict[str, Any] = {}
    if include_prototype_routing:
        dom_names, dom_mat = build_prototype_centroids(
            doc_embs_wire, [dossiers[idx]["domain"] for idx in needed_idx]
        )
        city_names, city_mat = build_prototype_centroids(
            doc_embs_wire, [dossiers[idx]["city"] for idx in needed_idx]
        )
        query_domains = [dossiers[t["cand_indices"][t["gold_slot"]]]["domain"] for t in tasks]
        query_cities = [dossiers[t["cand_indices"][t["gold_slot"]]]["city"] for t in tasks]
        proto_res = {
            "domain_prototypes": evaluate_prototype_routing(query_embs_wire, query_domains, dom_names, dom_mat),
            "city_prototypes": evaluate_prototype_routing(query_embs_wire, query_cities, city_names, city_mat),
        }

    wire_acc = compute_wire_size_accounting(
        dim=int(doc_quant_stats["dim"]),
        dtype_bytes=2,
        safetensors_bytes=int(doc_quant_stats["safetensors_bytes_per_packet"]),
        n_workers=int(n_workers),
    )

    total_parallel_ms = round(
        float(doc_lat["single_item_median_ms"])
        + float(query_lat["single_item_median_ms"])
        + float(res_8way["coord_ms"]),
        3,
    )

    return {
        "task": "level2b_hidden_dossier_8way",
        "model": embedder.model_name,
        "device": embedder.device_label,
        "query_instruction": embedder.query_instruction,
        "n_tasks": int(len(tasks)),
        "n_workers": int(n_workers),
        "n_unique_dossiers": int(len(needed_idx)),
        "random_chance": round(1.0 / max(int(n_workers), 1), 4),
        "routing_8way": res_8way,
        "null_shuffle_ablation": res_null_shuf,
        "null_gaussian_ablation": res_null_gauss,
        "full_pool_retrieval": full_pool_res,
        "prototype_routing": proto_res,
        "quantization": {
            "documents": doc_quant_stats,
            "queries": query_quant_stats,
        },
        "wire_accounting": wire_acc,
        "latency_ms": {
            "worker_encode_single_median_ms": doc_lat["single_item_median_ms"],
            "worker_encode_single_p95_ms": doc_lat["single_item_p95_ms"],
            "worker_encode_batched_ms_per_item": doc_lat["batched_ms_per_item"],
            "query_encode_single_median_ms": query_lat["single_item_median_ms"],
            "query_encode_single_p95_ms": query_lat["single_item_p95_ms"],
            "coord_8way_cosine_median_ms": res_8way["coord_ms"],
            "total_parallel_ms": total_parallel_ms,
        },
    }


def evaluate_mbpp_bi_encoder(
    embedder: DenseEmbedder,
    *,
    n_tasks: int = 150,
    n_workers: int = 8,
    batch_size: int = 32,
    seed: int = 9991,
    measure_single_item: bool = True,
) -> dict[str, Any]:
    """Evaluate a dense bi-encoder on Level 2A MBPP `sanitized` `test` (intact + AST-stripped)."""
    from datasets import load_dataset

    mbpp_test = load_dataset("google-research-datasets/mbpp", "sanitized", split="test")
    mbpp_items: list[dict[str, Any]] = []
    for row in mbpp_test:
        code = row["code"].strip()
        prompt = row["prompt"].strip()
        if 30 <= len(code) <= 1200 and len(prompt) >= 15:
            mbpp_items.append({"task_id": int(row["task_id"]), "prompt": prompt, "code": code})

    eff_n = min(int(n_tasks), len(mbpp_items))
    rng = random.Random(2026)  # exact seed parity with eval_neuralese_matrix.py
    tasks: list[dict[str, Any]] = []
    pool_idx = list(range(len(mbpp_items)))
    for i in range(eff_n):
        distractors = rng.sample([j for j in pool_idx if j != i], int(n_workers) - 1)
        cands = [i] + distractors
        rng.shuffle(cands)
        tasks.append(
            {
                "task_id": mbpp_items[i]["task_id"],
                "prompt": mbpp_items[i]["prompt"],
                "cand_indices": cands,
                "gold_slot": cands.index(i),
            }
        )

    needed_idx = sorted({idx for t in tasks for idx in t["cand_indices"]})
    intact_texts = [mbpp_items[idx]["code"] for idx in needed_idx]
    stripped_texts = [strip_python_identifiers(mbpp_items[idx]["code"]) for idx in needed_idx]
    query_texts = [t["prompt"] for t in tasks]

    raw_intact, intact_lat = embedder.encode(
        intact_texts, batch_size=batch_size, is_query=False, measure_single_item=measure_single_item
    )
    raw_stripped, stripped_lat = embedder.encode(
        stripped_texts, batch_size=batch_size, is_query=False, measure_single_item=False
    )
    raw_queries, query_lat = embedder.encode(
        query_texts, batch_size=batch_size, is_query=True, measure_single_item=measure_single_item
    )

    _, intact_wire, intact_q = quantize_embeddings_fp16(raw_intact)
    _, stripped_wire, _ = quantize_embeddings_fp16(raw_stripped)
    _, query_wire, _ = quantize_embeddings_fp16(raw_queries)

    intact_lookup = {idx: intact_wire[pos] for pos, idx in enumerate(needed_idx)}
    stripped_lookup = {idx: stripped_wire[pos] for pos, idx in enumerate(needed_idx)}

    res_intact, _ = _evaluate_kway_cosine(tasks, query_wire, intact_lookup, ablation=None, seed=seed)
    res_stripped, _ = _evaluate_kway_cosine(tasks, query_wire, stripped_lookup, ablation=None, seed=seed)
    res_null_shuf, _ = _evaluate_kway_cosine(tasks, query_wire, intact_lookup, ablation="shuffle", seed=seed)
    res_null_gauss, _ = _evaluate_kway_cosine(tasks, query_wire, intact_lookup, ablation="gaussian_noise", seed=seed)

    total_parallel_ms = round(
        float(intact_lat["single_item_median_ms"])
        + float(query_lat["single_item_median_ms"])
        + float(res_intact["coord_ms"]),
        3,
    )
    return {
        "task": "level2a_mbpp_sanitized_test_8way",
        "model": embedder.model_name,
        "device": embedder.device_label,
        "query_instruction": embedder.query_instruction,
        "n_tasks": int(eff_n),
        "n_workers": int(n_workers),
        "random_chance": round(1.0 / max(int(n_workers), 1), 4),
        "intact": res_intact,
        "stripped": res_stripped,
        "null_shuffle_ablation": res_null_shuf,
        "null_gaussian_ablation": res_null_gauss,
        "quantization": intact_q,
        "latency_ms": {
            "worker_encode_single_median_ms": intact_lat["single_item_median_ms"],
            "worker_encode_batched_ms_per_item": intact_lat["batched_ms_per_item"],
            "stripped_encode_batched_ms_per_item": stripped_lat["batched_ms_per_item"],
            "query_encode_single_median_ms": query_lat["single_item_median_ms"],
            "coord_8way_cosine_median_ms": res_intact["coord_ms"],
            "total_parallel_ms": total_parallel_ms,
        },
    }


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="Dense-Embedding Bi-Encoder Baseline (BAAI/bge-small-en-v1.5, 384-d float16 = 768 B/packet)"
    )
    p.add_argument("--model", type=str, default=DEFAULT_BI_ENCODER_MODEL, help="HF bi-encoder repo ID")
    p.add_argument("--device", type=str, default="auto", choices=("auto", "mps", "cuda", "cpu"))
    p.add_argument("--pooling", type=str, default="cls", choices=("cls", "mean"))
    p.add_argument("--batch-size", type=int, default=32)
    p.add_argument("--n-dossier-tasks", type=int, default=100)
    p.add_argument("--n-workers", type=int, default=8)
    p.add_argument("--no-query-prefix", action="store_true", help="Disable BGE asymmetric query instruction prefix")
    p.add_argument(
        "--eval-both-prefix-modes",
        action="store_true",
        help="Evaluate BOTH BGE query-instruction (asymmetric) and no-prefix (symmetric) modes",
    )
    p.add_argument("--include-mbpp", action="store_true", help="Also run Level 2A MBPP sanitized test (N=150)")
    p.add_argument("--n-mbpp-tasks", type=int, default=150)
    p.add_argument("--dry-run", action="store_true", help="Offline deterministic hash embedder (zero network)")
    p.add_argument("--json-out", type=str, default=None, help="Path to write JSON results report")
    p.add_argument("--seed", type=int, default=9991)
    return p


def main(argv: list[str] | None = None) -> dict[str, Any]:
    args = build_parser().parse_args(argv)
    t0 = time.perf_counter()

    query_prefix = "" if args.no_query_prefix else BGE_QUERY_INSTRUCTION
    if args.dry_run:
        embedder: DenseEmbedder = OfflineHashBiEncoder(query_instruction=query_prefix)
    else:
        embedder = HFBiEncoder(
            args.model,
            device=args.device,
            pooling=args.pooling,
            query_instruction=query_prefix,
        )

    primary_dossier = evaluate_hidden_dossier_bi_encoder(
        embedder,
        n_tasks=args.n_dossier_tasks,
        n_workers=args.n_workers,
        batch_size=args.batch_size,
        seed=args.seed,
        include_prototype_routing=True,
        measure_single_item=True,
    )

    symmetric_dossier: dict[str, Any] | None = None
    if args.eval_both_prefix_modes and embedder.query_instruction:
        prev_inst = embedder.query_instruction
        embedder.query_instruction = ""
        try:
            symmetric_dossier = evaluate_hidden_dossier_bi_encoder(
                embedder,
                n_tasks=args.n_dossier_tasks,
                n_workers=args.n_workers,
                batch_size=args.batch_size,
                seed=args.seed,
                include_prototype_routing=True,
                measure_single_item=True,
            )
        finally:
            embedder.query_instruction = prev_inst

    mbpp_report: dict[str, Any] | None = None
    if args.include_mbpp:
        mbpp_report = evaluate_mbpp_bi_encoder(
            embedder,
            n_tasks=args.n_mbpp_tasks,
            n_workers=args.n_workers,
            batch_size=args.batch_size,
            seed=args.seed,
            measure_single_item=True,
        )

    report: dict[str, Any] = {
        "schema_version": "neuralese-bi-encoder-baseline-v1",
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "model": embedder.model_name,
        "device": embedder.device_label,
        "pooling": args.pooling,
        "dry_run": bool(args.dry_run),
        "wire_accounting": primary_dossier["wire_accounting"],
        "hidden_dossier_8way": primary_dossier,
        "published_references": PUBLISHED_REFERENCE_BENCHMARKS,
        "elapsed_secs": round(time.perf_counter() - t0, 3),
    }
    if symmetric_dossier is not None:
        report["hidden_dossier_8way_symmetric_no_prefix"] = symmetric_dossier
    if mbpp_report is not None:
        report["mbpp_8way"] = mbpp_report

    if args.json_out:
        out_path = Path(args.json_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")

    r8 = primary_dossier["routing_8way"]
    lat = primary_dossier["latency_ms"]
    wa = primary_dossier["wire_accounting"]
    print(
        f"[BI-ENCODER] {embedder.model_name} ({embedder.device_label}) | "
        f"Dossier 8-way={r8['acc']*100:.1f}% ({r8['hits']}/{r8['total']}, CI {r8['ci95'][0]*100:.1f}-{r8['ci95'][1]*100:.1f}%) | "
        f"NullShuf={primary_dossier['null_shuffle_ablation']['acc']*100:.1f}% | "
        f"Pool120 R@1={primary_dossier['full_pool_retrieval']['r_at_1']*100:.1f}% | "
        f"Wire={wa['raw_bytes_per_packet']} B raw ({wa['compression_ratio_vs_v2_kv_raw']}x < 2.25 MiB KV) | "
        f"Latency={lat['total_parallel_ms']} ms (doc={lat['worker_encode_single_median_ms']}ms, "
        f"q={lat['query_encode_single_median_ms']}ms, cos={lat['coord_8way_cosine_median_ms']}ms)",
        flush=True,
    )
    if mbpp_report is not None:
        mi = mbpp_report["intact"]
        ms = mbpp_report["stripped"]
        ml = mbpp_report["latency_ms"]
        print(
            f"[BI-ENCODER MBPP] intact={mi['acc']*100:.1f}% ({mi['hits']}/{mi['total']}) | "
            f"stripped={ms['acc']*100:.1f}% ({ms['hits']}/{ms['total']}) | "
            f"parallel={ml['total_parallel_ms']} ms",
            flush=True,
        )
    return report


if __name__ == "__main__":
    main()
