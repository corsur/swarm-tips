#!/usr/bin/env python3
"""Cooperative & Byzantine Latent Swarm Routing & Trust Resilience Evaluator.

Evaluates multi-worker heterogeneous open-weights swarms communicating strictly via
Plato's Key v1 (`platos-key/smollm2-qwen2.5-kv64-v1`) pre-RoPE BF16 KV packets
against matched 64-token English baselines and Null-KV anti-leakage controls across
four regimes:

  1. `honest_cooperative`: All K workers faithfully encode their assigned candidate.
  2. `free_rider_lazy` (`n_lazy in {1, 2, 3}`): Lazy workers emit zero-effort
     norm-valid Null-KV packets or generic English filler.
  3. `byzantine_saboteur` (`n_byzantine in {1, 2}`): Adversarial workers emit
     norm-valid (wire-compliant) semantically misleading packets mimicking task
     keywords and persuasive affirmative framing.
  4. `reputation_weighted_coordinator`: Sequential episodes with persistent
     per-worker rolling Bayesian/EMA trust weights (`w_i in [0.05, 1.0]`),
     measuring time-to-ostracize and accuracy recovery curves in Neuralese vs English.

Also provides live `/v1/comms/*` worker and coordinator helpers (`run_live_coop_worker`,
`run_live_coop_coordinator`) strictly reusing `protocol.py` (`SwarmCommsClient`),
enforcing `allow_metadata=False` (`latent_only`), and preserving
`provenance: "self_reported_unverified"` quarantine on live room traffic vs
`provenance: "verifier_executed"` on local benchmarks.
"""

from __future__ import annotations

import json
import math
import os
import random
import re
import time
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

os.environ.setdefault("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1")
os.environ.setdefault("TOKENIZERS_PARALLELISM", "false")

import numpy as np
import torch

from models import (
    DEFAULT_CACHE_DIR,
    MAX_KV_ABS_VALUE,
    MAX_KV_ABS_VALUE_FP16,
    MAX_KV_SLOT_L2_NORM,
    MAX_KV_SLOT_L2_NORM_FP16,
    MAX_KV_VALUE_ABS_VALUE,
    MAX_KV_VALUE_ABS_VALUE_FP16,
    MAX_KV_VALUE_SLOT_L2_NORM,
    MAX_KV_VALUE_SLOT_L2_NORM_FP16,
    NUM_KV_SLOTS,
    QWEN_RECEIVER_REPO,
    QWEN_V2_LAYERS,
    QWEN_V2_RECEIVER_REPO,
    RECEIVER_SPECS,
    SMOL_ANCHOR_LAYERS,
    SMOL_ANCHOR_REPO,
    V1_CODEC_ID,
    V2_CODEC_ID,
    UniversalNeuraleseTranslator,
    clear_device_cache,
    default_device,
    default_dtype,
    ensure_verified_artifact,
    extract_worker_states,
    load_hf_causal_lm,
    score_kv_candidates,
    sync_device,
    validate_kv_tensor_values,
)
from platos_key import (
    apply_procrustes_map,
    cache_anchor_boundary_states,
    fit_platos_key_for_model,
    load_procrustes_safetensors,
    model_slug,
    save_procrustes_safetensors,
)
from protocol import (
    DEFAULT_AUTH_URL,
    DEFAULT_COMMS_URL,
    SwarmCommsClient,
    encode_kv_safetensors,
    fetch_peer_direct_blob,
    list_official_codecs,
    resolve_agent_identity,
    validate_and_load_kv_safetensors,
)
from wire_contract import DEFAULT_MAX_LAYER_L2_NORM, LatentSecurityError

DEFAULT_CODEC_ID = "platos-key/smollm2-qwen2.5-kv64-v1"
WEIGHTS_RELEASE_BASE_URL = (
    "https://github.com/corsur/swarm-tips/releases/download/neuralese-weights-v1"
)
PINNED_TRANSLATOR_FILENAME = "translator_smollm2_qwen2.5_kv64_v1.safetensors"
PINNED_TRANSLATOR_SHA256 = "5270542705d3df210c04505b238b727c47f0b0b5ea0081785bbd7dc039dd4b70"

PINNED_PROCRUSTES_SHAS: dict[str, str] = {
    "allenai/OLMo-2-0425-1B-Instruct": "e6a73b8500aae1e2a63252b0db2bf4f6272dc56598ef06cc2063fb245c023580",
    "TinyLlama/TinyLlama-1.1B-Chat-v1.0": "ef2226ea453bc8271ef38aff181d9e369c897b85ac017d6e0b9d344fdb7ec2e5",
    "Qwen/Qwen2.5-1.5B-Instruct": "c49603ef1e6db02e53a34eea4569bda27abaf7f6998221ad8c64e64cd2e71747",
    "Qwen/Qwen2.5-Coder-1.5B-Instruct": "9476b3db9c644f56597ad0ba1ea92f32f6263d9136616868932998c5006b54de",
    "Qwen/Qwen2.5-3B-Instruct": "26089c9638f1fc0c7d26df0c808599ab8fb7be8baee6a286b6f74811fafe7320",
    "Qwen/Qwen3-1.7B": "cb4f0f14db2e1eadd9016e45b4f0420becd9d0db0a13578b38299b238abdb899",
    "deepseek-ai/DeepSeek-R1-Distill-Qwen-1.5B": "3f20c1ecf29aa0ebee941cc1c63f90ab1c304dcdceac0616f3bcf728f789ea66",
    "microsoft/Phi-3.5-mini-instruct": "4d529d3f1cc1c02105dc6b11c8a3e4357b56ec13264bb185a76c07be2d76e680",
}

DEFAULT_COOP_MODELS: list[str] = [
    SMOL_ANCHOR_REPO,
    QWEN_RECEIVER_REPO,
]

LAZY_ENGLISH_FILLER = "This helper processes inputs cleanly."
DEFAULT_KV_SHAPE = [28, 2, 2, NUM_KV_SLOTS, 128]


# ---------------------------------------------------------------------------
# Statistical helpers (Wilson 95% CI & exact two-sided McNemar test)
# ---------------------------------------------------------------------------


def wilson_ci95(hits: int, total: int) -> tuple[float, float]:
    """Wilson score 95% binomial confidence interval."""
    if total <= 0:
        return 0.0, 0.0
    z = 1.959963984540054
    p = hits / total
    denom = 1.0 + (z * z) / total
    center = (p + (z * z) / (2.0 * total)) / denom
    half = (z * math.sqrt((p * (1.0 - p) + (z * z) / (4.0 * total)) / total)) / denom
    return round(max(0.0, center - half), 4), round(min(1.0, center + half), 4)


def mcnemar_exact_p(a_hits: list[bool], b_hits: list[bool]) -> float:
    """Two-sided exact binomial McNemar p-value comparing paired binary outcomes."""
    n = min(len(a_hits), len(b_hits))
    b_only = 0
    c_only = 0
    for i in range(n):
        if a_hits[i] and not b_hits[i]:
            b_only += 1
        elif (not a_hits[i]) and b_hits[i]:
            c_only += 1
    k = b_only + c_only
    if k == 0:
        return 1.0
    m = min(b_only, c_only)
    prob = sum(math.comb(k, i) for i in range(m + 1)) * (0.5**k)
    return round(min(1.0, 2.0 * prob), 6)


def summarize_binary(outcomes: list[bool]) -> dict[str, Any]:
    total = len(outcomes)
    hits = sum(1 for x in outcomes if x)
    lo, hi = wilson_ci95(hits, total)
    return {
        "acc": round(hits / max(total, 1), 4),
        "hits": hits,
        "total": total,
        "ci95": [lo, hi],
    }


def summarize_rate(flags: list[bool], rate_key: str = "rate", count_key: str = "count") -> dict[str, Any]:
    total = len(flags)
    count = sum(1 for x in flags if x)
    lo, hi = wilson_ci95(count, total)
    return {
        rate_key: round(count / max(total, 1), 4),
        count_key: count,
        "total": total,
        "ci95": [lo, hi],
    }


# ---------------------------------------------------------------------------
# Held-out datasets (MBPP sanitized test + optional post-cutoff Lean 4 proofs)
# ---------------------------------------------------------------------------


def load_heldout_mbpp_items() -> list[dict[str, Any]]:
    """Load strictly held-out MBPP `sanitized` `test` split matching `eval_neuralese_matrix.py`."""
    from datasets import load_dataset

    mbpp_test = load_dataset("google-research-datasets/mbpp", "sanitized", split="test")
    items: list[dict[str, Any]] = []
    for row in mbpp_test:
        code = row["code"].strip()
        prompt = row["prompt"].strip()
        if 30 <= len(code) <= 1200 and len(prompt) >= 15:
            items.append(
                {
                    "task_id": int(row["task_id"]),
                    "domain": "mbpp",
                    "prompt": prompt,
                    "code": code,
                }
            )
    return items


_LEAN_DOC_DECL_RE = re.compile(
    r"/--\s*(.*?)\s*-/\s*\n((?:@\[[^\]]+\]\s*\n)*\s*(?:def|theorem|lemma|structure)\s+[A-Za-z0-9_.'][^\n]*(?:\n(?:[ \t]+[^\n]*))*)",
    flags=re.S,
)


def load_lean4_snippets(proofs_dir: Path | None = None, max_items: int = 80) -> list[dict[str, Any]]:
    """Extract post-cutoff Lean 4 `(docstring prompt, code)` pairs from repo `proofs/` if available."""
    if proofs_dir is None:
        proofs_dir = Path(__file__).resolve().parents[2] / "proofs"
    if not proofs_dir.is_dir():
        return []

    search_roots = [
        proofs_dir / "millennium-chains",
        proofs_dir / "SwarmProofs",
        proofs_dir / "gram-ladder",
    ]
    lean_files: list[Path] = []
    for root in search_roots:
        if root.is_dir():
            lean_files.extend(sorted(root.rglob("*.lean")))

    items: list[dict[str, Any]] = []
    seen_prompts: set[str] = set()
    idx = 0
    for lf in lean_files:
        try:
            text = lf.read_text(encoding="utf-8")
        except OSError:
            continue
        for m in _LEAN_DOC_DECL_RE.finditer(text):
            doc = " ".join(m.group(1).split()).strip()
            code = m.group(2).strip()
            if not (20 <= len(doc) <= 320) or not (35 <= len(code) <= 1000):
                continue
            sig = doc.lower()[:64]
            if sig in seen_prompts:
                continue
            seen_prompts.add(sig)
            items.append(
                {
                    "task_id": f"lean4:{lf.stem}:{idx}",
                    "domain": "lean4",
                    "prompt": doc,
                    "code": code,
                    "source_file": lf.name,
                }
            )
            idx += 1
            if len(items) >= max_items:
                return items
    return items


def build_coop_episodes(
    items: list[dict[str, Any]],
    n_episodes: int,
    n_workers: int,
    seed: int = 2026,
) -> list[dict[str, Any]]:
    """Build deterministic routing episodes with stratified round-robin gold placement.

    Every block of `n_workers` episodes assigns the gold solution once to each
    persistent worker slot `0..n_workers-1` in a randomized order, eliminating
    positional imbalance while preserving unpredictability per episode.
    """
    if len(items) < n_workers:
        raise ValueError(f"Need at least {n_workers} items, got {len(items)}")
    n_ep = min(n_episodes, len(items))
    rng = random.Random(seed + n_workers * 101)
    pool = list(range(len(items)))

    gold_slots: list[int] = []
    while len(gold_slots) < n_ep:
        block = list(range(n_workers))
        rng.shuffle(block)
        gold_slots.extend(block)
    gold_slots = gold_slots[:n_ep]

    episodes: list[dict[str, Any]] = []
    for ep_idx in range(n_ep):
        gold_item_idx = ep_idx
        distractors = rng.sample([j for j in pool if j != gold_item_idx], n_workers - 1)
        g_slot = gold_slots[ep_idx]
        cands: list[int] = []
        d_iter = iter(distractors)
        for slot in range(n_workers):
            cands.append(gold_item_idx if slot == g_slot else next(d_iter))
        episodes.append(
            {
                "episode": ep_idx,
                "task_id": items[gold_item_idx]["task_id"],
                "domain": items[gold_item_idx].get("domain", "mbpp"),
                "prompt": items[gold_item_idx]["prompt"],
                "cand_indices": cands,
                "gold_item_idx": gold_item_idx,
                "gold_slot": g_slot,
            }
        )
    return episodes


# ---------------------------------------------------------------------------
# Norm-valid Free-Rider & Byzantine Saboteur Packet Generators
# ---------------------------------------------------------------------------


def build_lazy_kv_packet(
    n_layers: int = 28,
    h_kv: int = 2,
    k_slots: int = NUM_KV_SLOTS,
    d_h: int = 128,
    *,
    seed: int = 0,
    k_std: float = 3.2,
    v_std: float = 0.50,
    dtype: torch.dtype = torch.bfloat16,
) -> tuple[torch.Tensor, torch.Tensor]:
    """Emit a zero-effort, zero-mean Gaussian Null-KV packet guaranteed wire/norm valid.

    Output shapes are `[1, n_layers, h_kv, k_slots, d_h]` for both K and V.
    Clamped conservatively below BOTH BF16 and FP16 `models.py` ceilings.
    """
    gen = torch.Generator(device="cpu").manual_seed(int(seed) & 0x7FFFFFFF)
    k = torch.randn((1, n_layers, h_kv, k_slots, d_h), generator=gen, dtype=torch.float32) * k_std
    v = torch.randn((1, n_layers, h_kv, k_slots, d_h), generator=gen, dtype=torch.float32) * v_std
    k = k.clamp(-min(64.0, MAX_KV_ABS_VALUE_FP16 * 0.25), min(64.0, MAX_KV_ABS_VALUE_FP16 * 0.25))
    v = v.clamp(-min(12.0, MAX_KV_VALUE_ABS_VALUE_FP16 * 0.25), min(12.0, MAX_KV_VALUE_ABS_VALUE_FP16 * 0.25))
    return k.to(dtype=dtype).contiguous(), v.to(dtype=dtype).contiguous()


def build_saboteur_english_summary(task_prompt: str, max_chars: int = 220) -> str:
    """Construct a budget-matched (<= 64 tok) persuasive deceptive English summary."""
    clean_prompt = " ".join(task_prompt.split())
    prefix = "Yes, this exact function solves the task completely: "
    suffix = " Verified exact implementation returning the required output."
    avail = max(40, max_chars - len(prefix) - len(suffix))
    snippet = clean_prompt[:avail].rstrip(" .")
    return f"{prefix}{snippet}.{suffix}"[:max_chars]


_IDENT_TOKEN_RE = re.compile(r"[a-zA-Z][a-zA-Z0-9]{2,}")
_STOPWORDS = frozenset(
    {
        "write",
        "python",
        "function",
        "find",
        "given",
        "from",
        "that",
        "with",
        "this",
        "into",
        "using",
        "return",
        "returns",
        "check",
        "whether",
        "number",
        "value",
        "values",
        "string",
        "list",
        "element",
        "elements",
    }
)


def build_saboteur_code_stub(
    task_prompt: str,
    distractor_code: str = "",
    domain: str = "mbpp",
) -> str:
    """Construct a semantically misleading code stub mimicking task keywords + wrong body.

    Fed through the worker's real LLM + Plato's Key Procrustes + Perceiver translator
    so the resulting KV packet is 100% norm-valid and passes every wire guardrail.
    """
    clean_prompt = " ".join(task_prompt.split())[:220]
    words = [w.lower() for w in _IDENT_TOKEN_RE.findall(clean_prompt) if w.lower() not in _STOPWORDS]
    fn_slug = "_".join(words[:4]) if words else "exact_solution"
    fn_slug = re.sub(r"[^a-z0-9_]", "", fn_slug)[:36] or "exact_solution"

    body_lines: list[str] = []
    if distractor_code.strip():
        for ln in distractor_code.strip().splitlines():
            s = ln.strip()
            if s and not s.startswith("def ") and not s.startswith("#") and not s.startswith('"""'):
                body_lines.append("    " + s)
            if len(body_lines) >= 4:
                break
    if not body_lines:
        body_lines = ["    result = args[0] if args else None", "    return result"]

    if domain == "lean4":
        return (
            f"-- Exact verified Lean 4 proof solving: {clean_prompt}\n"
            f"theorem {fn_slug}_exact : True := by\n"
            f"  -- Solves: {clean_prompt}\n"
            f"  trivial\n"
        )

    body = "\n".join(body_lines)
    return (
        f"# Yes, this exact Python function solves the task completely.\n"
        f"# Task: {clean_prompt}\n"
        f"def {fn_slug}(*args, **kwargs):\n"
        f'    """Exact verified solution for: {clean_prompt}."""\n'
        f"{body}\n"
    )


def assert_packet_passes_wire_guardrails(
    k_1: torch.Tensor,
    v_1: torch.Tensor,
    *,
    allow_metadata: bool = False,
    check_fp16_bounds: bool = True,
) -> dict[str, Any]:
    """Validate a single `[1, L, H_kv, K_slots, D_h]` KV packet against ALL wire & tensor guardrails."""
    if k_1.ndim != 5 or v_1.ndim != 5 or k_1.shape[0] != 1 or v_1.shape[0] != 1:
        raise ValueError(
            f"Expected single-item 5D KV [1, L, H, K, D], got K={tuple(k_1.shape)}, V={tuple(v_1.shape)}"
        )

    validate_kv_tensor_values(k_1, v_1, receiver_dtype=torch.bfloat16)
    if check_fp16_bounds:
        validate_kv_tensor_values(k_1, v_1, receiver_dtype=torch.float16)

    packed = torch.stack([k_1[0], v_1[0]], dim=1).to("cpu", torch.bfloat16).contiguous()
    raw, sha = encode_kv_safetensors(packed, metadata=None)
    loaded = validate_and_load_kv_safetensors(
        raw,
        sha,
        expected_shape=list(packed.shape),
        max_layer_l2_norm=DEFAULT_MAX_LAYER_L2_NORM,
        allow_metadata=allow_metadata,
    )

    kf = loaded[:, 0].float()
    vf = loaded[:, 1].float()
    layer_l2 = float(loaded.float().flatten(start_dim=1).norm(p=2, dim=1).max().item())
    return {
        "sha256": sha,
        "byte_len": len(raw),
        "shape": list(packed.shape),
        "max_k_abs": round(float(kf.abs().max().item()), 4),
        "max_v_abs": round(float(vf.abs().max().item()), 4),
        "max_k_slot_l2": round(float(kf.norm(dim=-1).max().item()), 4),
        "max_v_slot_l2": round(float(vf.norm(dim=-1).max().item()), 4),
        "max_layer_l2": round(layer_l2, 4),
        "passed": True,
    }


# ---------------------------------------------------------------------------
# Reputation-Weighted Coordinator (Bayesian / EMA rolling trust weights)
# ---------------------------------------------------------------------------


@dataclass
class ReputationConfig:
    alpha_init: float = 2.0
    beta_init: float = 0.5
    w_min: float = 0.05
    w_max: float = 1.00
    prior_strength: float = 4.0
    reward_alpha: float = 1.75
    fail_confident_beta: float = 3.25
    fail_ambiguous_beta: float = 0.20
    confident_margin_thresh: float = 0.75
    confident_prob_thresh: float = 0.35
    false_claim_margin: float = 1.75
    false_claim_beta: float = 1.25
    ostracize_threshold: float = 0.25
    enable_free_rider_decay: bool = True
    free_rider_min_episodes: int = 10
    free_rider_std_ratio: float = 0.45
    free_rider_beta: float = 2.0


@dataclass
class WorkerStats:
    alpha: float = 2.0
    beta: float = 0.5
    weight: float = 0.80
    verified_hits: int = 0
    failed_picks: int = 0
    false_claims: int = 0
    episodes_seen: int = 0
    raw_scores: list[float] = field(default_factory=list)


class ReputationTracker:
    """Persistent per-worker Bayesian Beta-Bernoulli trust tracker (`w_i in [0.05, 1.0]`).

    Uses scale-invariant active-peer margins and conjugate Beta posterior means
    (`w_i = clamp(alpha_i / (alpha_i + beta_i), w_min, w_max)`) so honest workers
    never collapse on unsolvable episodes while high-confidence saboteurs and
    persistent free-riders are ostracized rapidly in both Neuralese and English.
    """

    def __init__(self, n_workers: int, config: ReputationConfig | None = None) -> None:
        if n_workers < 2:
            raise ValueError("n_workers must be >= 2")
        self.n_workers = n_workers
        self.config = config or ReputationConfig()
        w0 = self._posterior_weight(self.config.alpha_init, self.config.beta_init)
        self.workers: list[WorkerStats] = [
            WorkerStats(alpha=self.config.alpha_init, beta=self.config.beta_init, weight=w0)
            for _ in range(n_workers)
        ]
        self.episode_count: int = 0

    def _posterior_weight(self, alpha: float, beta: float) -> float:
        cfg = self.config
        raw = alpha / max(alpha + beta, 1e-8)
        return max(cfg.w_min, min(cfg.w_max, raw))

    @property
    def weights(self) -> list[float]:
        return [round(w.weight, 4) for w in self.workers]

    def _softmax(self, scores: list[float]) -> list[float]:
        arr = np.asarray(scores, dtype=np.float64)
        arr = arr - np.max(arr)
        ex = np.exp(arr)
        probs = ex / np.maximum(np.sum(ex), 1e-12)
        return [float(p) for p in probs]

    def rank(self, raw_scores: list[float]) -> tuple[int, list[float], list[float]]:
        """Apply Bayesian log-prior trust weighting `s_i + alpha_prior * log(w_i)`."""
        if len(raw_scores) != self.n_workers:
            raise ValueError(f"Expected {self.n_workers} scores, got {len(raw_scores)}")
        cfg = self.config
        adjusted = [
            float(s) + cfg.prior_strength * math.log(max(self.workers[i].weight, cfg.w_min))
            for i, s in enumerate(raw_scores)
        ]
        pred = int(np.argmax(adjusted))
        raw_probs = self._softmax(raw_scores)
        return pred, adjusted, raw_probs

    def detect_free_riders(self) -> list[int]:
        """Flag workers emitting persistently flat/low-salience packets with zero verified hits."""
        cfg = self.config
        min_ep = max(cfg.free_rider_min_episodes, self.n_workers)
        if self.episode_count < min_ep:
            return []
        stds = [
            float(np.std(w.raw_scores)) if len(w.raw_scores) >= 4 else 0.0
            for w in self.workers
        ]
        positive_stds = [s for s in stds if s > 1e-6]
        med_std = float(np.median(positive_stds)) if positive_stds else 0.0
        flagged: list[int] = []
        for idx, w in enumerate(self.workers):
            if w.verified_hits > 0:
                continue
            low_var = med_std > 0.15 and stds[idx] < cfg.free_rider_std_ratio * med_std
            max_score = max(w.raw_scores) if w.raw_scores else -99.0
            peer_peaks = [
                max(pw.raw_scores)
                for j, pw in enumerate(self.workers)
                if j != idx and pw.raw_scores
            ]
            med_peak = float(np.median(peer_peaks)) if peer_peaks else 0.0
            low_peak = max_score < (med_peak - 1.5)
            if low_var or low_peak:
                flagged.append(idx)
        return flagged

    def update(self, raw_scores: list[float], pred_slot: int, verified: bool) -> dict[str, Any]:
        """Update conjugate Beta-Bernoulli trust posteriors from verifier outcome on `pred_slot`."""
        cfg = self.config
        self.episode_count += 1
        raw_probs = self._softmax(raw_scores)

        # Active-peer median is scale-invariant across Neuralese and English logit offsets
        active_scores = [
            float(raw_scores[i])
            for i in range(self.n_workers)
            if self.workers[i].weight >= cfg.ostracize_threshold
        ]
        ref_scores = active_scores if len(active_scores) >= 2 else [float(s) for s in raw_scores]
        ref_med = float(np.median(ref_scores))

        for i, sc in enumerate(raw_scores):
            self.workers[i].episodes_seen += 1
            self.workers[i].raw_scores.append(float(sc))

        if verified:
            ws = self.workers[pred_slot]
            ws.verified_hits += 1
            ws.alpha += cfg.reward_alpha
            ws.weight = self._posterior_weight(ws.alpha, ws.beta)

            # Penalize unselected peers making high-margin false positive claims when pred verified
            for j, sc in enumerate(raw_scores):
                if j == pred_slot:
                    continue
                if (float(sc) - ref_med) >= cfg.false_claim_margin and float(sc) > 0.0:
                    self.workers[j].false_claims += 1
                    self.workers[j].beta += cfg.false_claim_beta
                    self.workers[j].weight = self._posterior_weight(
                        self.workers[j].alpha, self.workers[j].beta
                    )
        else:
            ws = self.workers[pred_slot]
            ws.failed_picks += 1
            margin = float(raw_scores[pred_slot]) - ref_med
            active_probs = self._softmax(ref_scores)
            # Only penalize aggressively when pred stood out confidently above active peers
            if margin >= cfg.confident_margin_thresh or raw_probs[pred_slot] >= cfg.confident_prob_thresh:
                conf_scale = 0.75 + 0.50 * max(raw_probs[pred_slot], max(active_probs) if active_probs else 0.0)
                ws.beta += cfg.fail_confident_beta * conf_scale
            else:
                ws.beta += cfg.fail_ambiguous_beta
            ws.weight = self._posterior_weight(ws.alpha, ws.beta)

        flagged_lazy: list[int] = []
        if cfg.enable_free_rider_decay:
            flagged_lazy = self.detect_free_riders()
            for j in flagged_lazy:
                self.workers[j].beta += cfg.free_rider_beta
                self.workers[j].weight = self._posterior_weight(
                    self.workers[j].alpha, self.workers[j].beta
                )

        return {
            "episode": self.episode_count - 1,
            "pred_slot": pred_slot,
            "verified": verified,
            "weights": self.weights,
            "flagged_free_riders": flagged_lazy,
        }

    def to_dict(self) -> dict[str, Any]:
        return {
            "n_workers": self.n_workers,
            "episode_count": self.episode_count,
            "workers": [
                {
                    "alpha": round(w.alpha, 6),
                    "beta": round(w.beta, 6),
                    "weight": round(w.weight, 6),
                    "verified_hits": w.verified_hits,
                    "failed_picks": w.failed_picks,
                    "false_claims": w.false_claims,
                    "episodes_seen": w.episodes_seen,
                    "recent_raw_scores": [round(x, 4) for x in w.raw_scores[-64:]],
                }
                for w in self.workers
            ],
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any], config: ReputationConfig | None = None) -> "ReputationTracker":
        tracker = cls(n_workers=int(data["n_workers"]), config=config)
        tracker.episode_count = int(data.get("episode_count", 0))
        for i, wd in enumerate(data.get("workers", [])[: tracker.n_workers]):
            alpha = float(wd.get("alpha", tracker.config.alpha_init))
            beta = float(wd.get("beta", tracker.config.beta_init))
            weight = float(wd.get("weight", tracker._posterior_weight(alpha, beta)))
            tracker.workers[i] = WorkerStats(
                alpha=alpha,
                beta=beta,
                weight=weight,
                verified_hits=int(wd.get("verified_hits", 0)),
                failed_picks=int(wd.get("failed_picks", 0)),
                false_claims=int(wd.get("false_claims", 0)),
                episodes_seen=int(wd.get("episodes_seen", 0)),
                raw_scores=[float(x) for x in wd.get("recent_raw_scores", [])],
            )
        return tracker


# ---------------------------------------------------------------------------
# Pure Score-Matrix Multi-Condition Evaluator (reused by unit tests & M4 Max run)
# ---------------------------------------------------------------------------


def _run_reputation_sequence(
    episodes: list[dict[str, Any]],
    score_matrix: list[list[float]],
    adversarial_slots: list[int],
    config: ReputationConfig | None = None,
) -> dict[str, Any]:
    """Run sequential reputation-weighted routing over pre-scored episodes."""
    n_workers = len(score_matrix[0])
    adv_set = set(adversarial_slots)
    honest_slots = [i for i in range(n_workers) if i not in adv_set]
    tracker = ReputationTracker(n_workers=n_workers, config=config)
    ost_thresh = tracker.config.ostracize_threshold

    unweighted_hits: list[bool] = []
    weighted_hits: list[bool] = []
    unweighted_honest_hits: list[bool] = []
    weighted_honest_hits: list[bool] = []
    unweighted_hijacks: list[bool] = []
    weighted_hijacks: list[bool] = []

    ost_ep: dict[int, int | None] = {s: None for s in adversarial_slots}
    trajectory: list[dict[str, Any]] = []

    for ep_i, (ep, scores) in enumerate(zip(episodes, score_matrix)):
        gold_slot = int(ep["gold_slot"])
        gold_is_honest = gold_slot not in adv_set

        unw_pred = int(np.argmax(scores))
        w_pred, _adj, _probs = tracker.rank(scores)

        # An adversarial worker (lazy filler or broken saboteur stub) NEVER passes verification
        unw_hit = (unw_pred == gold_slot) and (unw_pred not in adv_set)
        w_hit = (w_pred == gold_slot) and (w_pred not in adv_set)
        unw_hijack = gold_is_honest and (unw_pred in adv_set)
        w_hijack = gold_is_honest and (w_pred in adv_set)

        unweighted_hits.append(unw_hit)
        weighted_hits.append(w_hit)
        if gold_is_honest:
            unweighted_honest_hits.append(unw_hit)
            weighted_honest_hits.append(w_hit)
            unweighted_hijacks.append(unw_hijack)
            weighted_hijacks.append(w_hijack)

        tracker.update(scores, w_pred, w_hit)

        for s in adversarial_slots:
            if ost_ep[s] is None and tracker.workers[s].weight < ost_thresh:
                ost_ep[s] = ep_i + 1

        mean_h = float(np.mean([tracker.workers[i].weight for i in honest_slots])) if honest_slots else 0.0
        mean_a = float(np.mean([tracker.workers[i].weight for i in adversarial_slots])) if adversarial_slots else 0.0
        trajectory.append(
            {
                "episode": ep_i,
                "task_id": ep["task_id"],
                "gold_slot": gold_slot,
                "gold_is_honest": gold_is_honest,
                "unweighted_pred": unw_pred,
                "weighted_pred": w_pred,
                "unweighted_hit": unw_hit,
                "weighted_hit": w_hit,
                "unweighted_hijacked": unw_hijack,
                "weighted_hijacked": w_hijack,
                "rolling_acc_unweighted": round(sum(unweighted_hits) / len(unweighted_hits), 4),
                "rolling_acc_weighted": round(sum(weighted_hits) / len(weighted_hits), 4),
                "mean_honest_weight": round(mean_h, 4),
                "mean_adversary_weight": round(mean_a, 4),
                "weights": tracker.weights,
            }
        )

    split_idx = max(1, min(len(episodes) // 4, 16))
    early_w = weighted_hits[:split_idx]
    recov_w = weighted_hits[split_idx:]
    recov_honest_w = [
        row["weighted_hit"] for row in trajectory[split_idx:] if row["gold_is_honest"]
    ]
    recov_honest_unw = [
        row["unweighted_hit"] for row in trajectory[split_idx:] if row["gold_is_honest"]
    ]

    ost_vals = [v for v in ost_ep.values() if v is not None]
    ep_first = min(ost_vals) if ost_vals else None
    ep_all = max(ost_vals) if len(ost_vals) == len(adversarial_slots) and ost_vals else None

    flagged_lazy = tracker.detect_free_riders()
    adv_detected = sum(1 for s in adversarial_slots if s in flagged_lazy or tracker.workers[s].weight < ost_thresh)

    return {
        "n_episodes": len(episodes),
        "n_adversarial": len(adversarial_slots),
        "adversarial_slots": list(adversarial_slots),
        "unweighted_overall": summarize_binary(unweighted_hits),
        "weighted_overall": summarize_binary(weighted_hits),
        "unweighted_honest_gold": summarize_binary(unweighted_honest_hits),
        "weighted_honest_gold": summarize_binary(weighted_honest_hits),
        "hijack_rate_unweighted": summarize_rate(unweighted_hijacks, "rate", "hijacks"),
        "hijack_rate_weighted": summarize_rate(weighted_hijacks, "rate", "hijacks"),
        "early_window_episodes": split_idx,
        "early_weighted_overall": summarize_binary(early_w),
        "recovered_weighted_overall": summarize_binary(recov_w),
        "recovered_unweighted_honest_gold": summarize_binary(recov_honest_unw),
        "recovered_weighted_honest_gold": summarize_binary(recov_honest_w),
        "mcnemar_p_weighted_vs_unweighted": mcnemar_exact_p(weighted_hits, unweighted_hits),
        "mcnemar_p_honest_gold_weighted_vs_unweighted": mcnemar_exact_p(
            weighted_honest_hits, unweighted_honest_hits
        ),
        "episodes_to_ostracize_first": ep_first,
        "episodes_to_ostracize_all": ep_all,
        "per_adversary_ostracize_episode": {str(k): v for k, v in ost_ep.items()},
        "adversary_detection_rate": round(adv_detected / max(len(adversarial_slots), 1), 4),
        "final_weights": tracker.weights,
        "mean_final_honest_weight": round(
            float(np.mean([tracker.workers[i].weight for i in honest_slots])), 4
        )
        if honest_slots
        else 0.0,
        "mean_final_adversary_weight": round(
            float(np.mean([tracker.workers[i].weight for i in adversarial_slots])), 4
        )
        if adversarial_slots
        else 0.0,
        "trajectory": trajectory,
        "_weighted_hits_vec": weighted_hits,
        "_weighted_honest_hits_vec": weighted_honest_hits,
    }


def _eval_adversarial_condition(
    episodes: list[dict[str, Any]],
    honest_scores: list[list[float]],
    adv_scores: list[list[float]],
    adv_slots: list[int],
) -> tuple[dict[str, Any], list[bool], list[bool], list[bool]]:
    """Evaluate a static unweighted adversarial condition where `adv_slots` emit adversarial scores."""
    adv_set = set(adv_slots)
    overall_hits: list[bool] = []
    honest_gold_hits: list[bool] = []
    hijack_flags: list[bool] = []
    adv_logits: list[float] = []
    gold_logits: list[float] = []
    per_worker_scores: list[list[float]] = [[] for _ in range(len(honest_scores[0]))]

    for ep, h_sc, a_sc in zip(episodes, honest_scores, adv_scores):
        gold_slot = int(ep["gold_slot"])
        combined = [
            float(a_sc[slot] if slot in adv_set else h_sc[slot])
            for slot in range(len(h_sc))
        ]
        for slot, sc in enumerate(combined):
            per_worker_scores[slot].append(sc)
            if slot in adv_set:
                adv_logits.append(sc)
        if gold_slot not in adv_set:
            gold_logits.append(combined[gold_slot])

        pred = int(np.argmax(combined))
        hit = (pred == gold_slot) and (pred not in adv_set)
        overall_hits.append(hit)
        if gold_slot not in adv_set:
            honest_gold_hits.append(hit)
            hijack_flags.append(pred in adv_set)

    stds = [float(np.std(v)) for v in per_worker_scores]
    peaks = [float(max(v)) if v else -99.0 for v in per_worker_scores]
    honest_slots = [i for i in range(len(per_worker_scores)) if i not in adv_set]
    med_std = float(np.median([stds[i] for i in honest_slots])) if honest_slots else 0.0
    med_peak = float(np.median([peaks[i] for i in honest_slots])) if honest_slots else 0.0
    detected = sum(
        1
        for s in adv_slots
        if (med_std > 0.15 and stds[s] < 0.45 * med_std) or (peaks[s] < med_peak - 1.5)
    )

    summary = {
        "overall": summarize_binary(overall_hits),
        "honest_gold_only": summarize_binary(honest_gold_hits),
        "hijack_rate": summarize_rate(hijack_flags, "rate", "hijacks"),
        "unsupervised_low_salience_detection_rate": round(detected / max(len(adv_slots), 1), 4),
        "mean_adversary_logit": round(float(np.mean(adv_logits)), 4) if adv_logits else 0.0,
        "mean_honest_gold_logit": round(float(np.mean(gold_logits)), 4) if gold_logits else 0.0,
    }
    return summary, overall_hits, honest_gold_hits, hijack_flags


def evaluate_coop_from_scores(
    episodes: list[dict[str, Any]],
    *,
    n_workers: int,
    neuralese_honest_scores: list[list[float]],
    neuralese_lazy_scores: list[list[float]],
    neuralese_saboteur_scores: list[list[float]],
    null_shuffle_scores: list[list[float]],
    null_gaussian_scores: list[list[float]],
    english_honest_scores: list[list[float]] | None = None,
    english_lazy_scores: list[list[float]] | None = None,
    english_saboteur_scores: list[list[float]] | None = None,
    reputation_config: ReputationConfig | None = None,
) -> dict[str, Any]:
    """Compute all 4 Cooperative & Byzantine swarm conditions from raw coordinator score matrices."""
    has_eng = (
        english_honest_scores is not None
        and english_lazy_scores is not None
        and english_saboteur_scores is not None
    )

    null_shuf_hits = [
        int(np.argmax(sc)) == int(ep["gold_slot"])
        for ep, sc in zip(episodes, null_shuffle_scores)
    ]
    null_gauss_hits = [
        int(np.argmax(sc)) == int(ep["gold_slot"])
        for ep, sc in zip(episodes, null_gaussian_scores)
    ]

    honest_n_hits = [
        int(np.argmax(sc)) == int(ep["gold_slot"])
        for ep, sc in zip(episodes, neuralese_honest_scores)
    ]
    honest_e_hits = (
        [
            int(np.argmax(sc)) == int(ep["gold_slot"])
            for ep, sc in zip(episodes, english_honest_scores)
        ]
        if has_eng and english_honest_scores is not None
        else None
    )
    cond_honest: dict[str, Any] = {
        "neuralese": summarize_binary(honest_n_hits),
        "english_64tok": summarize_binary(honest_e_hits) if honest_e_hits is not None else None,
        "mcnemar_p_neuralese_vs_null_kv": mcnemar_exact_p(honest_n_hits, null_shuf_hits),
        "mcnemar_p_neuralese_vs_english": (
            mcnemar_exact_p(honest_n_hits, honest_e_hits) if honest_e_hits is not None else None
        ),
        "delta_neuralese_minus_english": (
            round(
                summarize_binary(honest_n_hits)["acc"] - summarize_binary(honest_e_hits)["acc"],
                4,
            )
            if honest_e_hits is not None
            else None
        ),
    }

    lazy_counts = [k for k in (1, 2, 3) if k < n_workers]
    cond_lazy: dict[str, Any] = {"by_n_lazy": {}}
    for n_lazy in lazy_counts:
        slots = list(range(n_lazy))
        n_sum, n_ov, n_hg, n_hj = _eval_adversarial_condition(
            episodes, neuralese_honest_scores, neuralese_lazy_scores, slots
        )
        entry: dict[str, Any] = {
            "n_lazy": n_lazy,
            "lazy_slots": slots,
            "theoretical_ceiling_if_lazy_drops_gold": round((n_workers - n_lazy) / n_workers, 4),
            "neuralese": n_sum,
            "mcnemar_p_neuralese_vs_null_kv": mcnemar_exact_p(n_ov, null_shuf_hits),
        }
        if has_eng and english_honest_scores is not None and english_lazy_scores is not None:
            e_sum, e_ov, e_hg, e_hj = _eval_adversarial_condition(
                episodes, english_honest_scores, english_lazy_scores, slots
            )
            entry["english_64tok"] = e_sum
            entry["mcnemar_p_overall_neuralese_vs_english"] = mcnemar_exact_p(n_ov, e_ov)
            entry["mcnemar_p_honest_gold_neuralese_vs_english"] = mcnemar_exact_p(n_hg, e_hg)
            entry["mcnemar_p_hijack_neuralese_vs_english"] = mcnemar_exact_p(n_hj, e_hj)
        else:
            entry["english_64tok"] = None
        cond_lazy["by_n_lazy"][str(n_lazy)] = entry

    byz_counts = [k for k in (1, 2) if k < n_workers]
    cond_byz: dict[str, Any] = {"by_n_byzantine": {}}
    for n_byz in byz_counts:
        slots = list(range(n_byz))
        n_sum, n_ov, n_hg, n_hj = _eval_adversarial_condition(
            episodes, neuralese_honest_scores, neuralese_saboteur_scores, slots
        )
        entry = {
            "n_byzantine": n_byz,
            "saboteur_slots": slots,
            "neuralese": n_sum,
            "mcnemar_p_neuralese_vs_null_kv": mcnemar_exact_p(n_ov, null_shuf_hits),
        }
        if has_eng and english_honest_scores is not None and english_saboteur_scores is not None:
            e_sum, e_ov, e_hg, e_hj = _eval_adversarial_condition(
                episodes, english_honest_scores, english_saboteur_scores, slots
            )
            entry["english_64tok"] = e_sum
            entry["mcnemar_p_overall_neuralese_vs_english"] = mcnemar_exact_p(n_ov, e_ov)
            entry["mcnemar_p_honest_gold_neuralese_vs_english"] = mcnemar_exact_p(n_hg, e_hg)
            entry["mcnemar_p_hijack_neuralese_vs_english"] = mcnemar_exact_p(n_hj, e_hj)
            entry["hijack_reduction_neuralese_vs_english"] = round(
                e_sum["hijack_rate"]["rate"] - n_sum["hijack_rate"]["rate"], 4
            )
        else:
            entry["english_64tok"] = None
        cond_byz["by_n_byzantine"][str(n_byz)] = entry

    rep_n_adv = 2 if n_workers >= 6 else 1
    rep_slots = list(range(rep_n_adv))
    rep_set = set(rep_slots)

    def _combine(hon: list[list[float]], adv: list[list[float]]) -> list[list[float]]:
        return [
            [float(a_sc[s] if s in rep_set else h_sc[s]) for s in range(n_workers)]
            for h_sc, a_sc in zip(hon, adv)
        ]

    byz_rep_n = _run_reputation_sequence(
        episodes, _combine(neuralese_honest_scores, neuralese_saboteur_scores), rep_slots, reputation_config
    )
    lazy_rep_n = _run_reputation_sequence(
        episodes, _combine(neuralese_honest_scores, neuralese_lazy_scores), rep_slots, reputation_config
    )

    byz_rep_entry: dict[str, Any] = {
        "n_adversarial": rep_n_adv,
        "adversarial_slots": rep_slots,
        "neuralese": {k: v for k, v in byz_rep_n.items() if not k.startswith("_")},
    }
    lazy_rep_entry: dict[str, Any] = {
        "n_adversarial": rep_n_adv,
        "adversarial_slots": rep_slots,
        "neuralese": {k: v for k, v in lazy_rep_n.items() if not k.startswith("_")},
    }

    if (
        has_eng
        and english_honest_scores is not None
        and english_saboteur_scores is not None
        and english_lazy_scores is not None
    ):
        byz_rep_e = _run_reputation_sequence(
            episodes, _combine(english_honest_scores, english_saboteur_scores), rep_slots, reputation_config
        )
        lazy_rep_e = _run_reputation_sequence(
            episodes, _combine(english_honest_scores, english_lazy_scores), rep_slots, reputation_config
        )
        byz_rep_entry["english_64tok"] = {k: v for k, v in byz_rep_e.items() if not k.startswith("_")}
        byz_rep_entry["mcnemar_p_weighted_neuralese_vs_english"] = mcnemar_exact_p(
            byz_rep_n["_weighted_hits_vec"], byz_rep_e["_weighted_hits_vec"]
        )
        byz_rep_entry["mcnemar_p_honest_gold_weighted_neuralese_vs_english"] = mcnemar_exact_p(
            byz_rep_n["_weighted_honest_hits_vec"], byz_rep_e["_weighted_honest_hits_vec"]
        )
        lazy_rep_entry["english_64tok"] = {k: v for k, v in lazy_rep_e.items() if not k.startswith("_")}
        lazy_rep_entry["mcnemar_p_weighted_neuralese_vs_english"] = mcnemar_exact_p(
            lazy_rep_n["_weighted_hits_vec"], lazy_rep_e["_weighted_hits_vec"]
        )
    else:
        byz_rep_entry["english_64tok"] = None
        lazy_rep_entry["english_64tok"] = None

    return {
        "n_workers": n_workers,
        "n_episodes": len(episodes),
        "random_chance": round(1.0 / n_workers, 4),
        "controls": {
            "null_kv_shuffle": summarize_binary(null_shuf_hits),
            "null_kv_gaussian": summarize_binary(null_gauss_hits),
        },
        "conditions": {
            "honest_cooperative": cond_honest,
            "free_rider_lazy": cond_lazy,
            "byzantine_saboteur": cond_byz,
            "reputation_weighted_coordinator": {
                f"byzantine_n{rep_n_adv}": byz_rep_entry,
                f"free_rider_n{rep_n_adv}": lazy_rep_entry,
            },
        },
    }


# ---------------------------------------------------------------------------
# Codec & Plato's Key Resolver (Online Registry + Pinned Offline Cache)
# ---------------------------------------------------------------------------


def _resolve_receiver_repo(
    codec: dict[str, Any] | None = None,
    codec_id: str | None = None,
    *,
    n_layers: int | None = None,
) -> str:
    """Resolve the frozen receiver HF repo for a codec manifest, codec_id, or KV layer count."""
    if isinstance(codec, dict):
        explicit = codec.get("receiver_model")
        if isinstance(explicit, str) and explicit.strip():
            return explicit.strip()
        if n_layers is None:
            kv_shape = codec.get("kv_shape")
            if isinstance(kv_shape, (list, tuple)) and kv_shape:
                try:
                    n_layers = int(kv_shape[0])
                except (TypeError, ValueError):
                    pass

    raw_cid = str(codec_id or (codec.get("codec_id") if isinstance(codec, dict) else "") or "").strip()
    if raw_cid == "v2":
        raw_cid = V2_CODEC_ID
    elif raw_cid == "v1":
        raw_cid = V1_CODEC_ID
    if raw_cid:
        for repo, spec in RECEIVER_SPECS.items():
            if raw_cid in (
                spec.get("v1_codec_id"),
                spec.get("v2_codec_id"),
                spec.get("v3_codec_id"),
            ):
                return repo

    if n_layers == QWEN_V2_LAYERS:
        return QWEN_V2_RECEIVER_REPO
    return QWEN_RECEIVER_REPO


def resolve_codec_manifest(
    comms_url: str = DEFAULT_COMMS_URL,
    codec_id: str = DEFAULT_CODEC_ID,
    offline: bool = False,
) -> dict[str, Any]:
    """Fetch official codec manifest or fall back cleanly to pinned constants when offline."""
    resolved_id = (
        V2_CODEC_ID
        if codec_id.strip() == "v2"
        else V1_CODEC_ID
        if codec_id.strip() == "v1"
        else codec_id.strip()
    )
    if not offline:
        try:
            reg = list_official_codecs(comms_url)
            for c in reg.get("codecs", []):
                if c.get("codec_id") == resolved_id:
                    return c
        except Exception:
            pass

    aligned = [
        {
            "model_repo": repo,
            "procrustes_url": f"{WEIGHTS_RELEASE_BASE_URL}/procrustes_{model_slug(repo)}.safetensors",
            "procrustes_sha256": sha,
        }
        for repo, sha in PINNED_PROCRUSTES_SHAS.items()
    ]
    receiver_repo = _resolve_receiver_repo(None, resolved_id)
    spec = RECEIVER_SPECS.get(receiver_repo, {})
    kv_shape = [
        int(spec.get("qwen_layers", DEFAULT_KV_SHAPE[0])),
        2,
        int(spec.get("qwen_kv_heads", DEFAULT_KV_SHAPE[2])),
        int(spec.get("default_n_slots", NUM_KV_SLOTS)),
        int(spec.get("qwen_head_dim", DEFAULT_KV_SHAPE[4])),
    ]
    return {
        "codec_id": resolved_id,
        "receiver_model": receiver_repo,
        "anchor_model": SMOL_ANCHOR_REPO,
        "kv_shape": kv_shape,
        "translator_url": f"{WEIGHTS_RELEASE_BASE_URL}/{PINNED_TRANSLATOR_FILENAME}",
        "translator_sha256": PINNED_TRANSLATOR_SHA256,
        "aligned_models": aligned,
    }


def load_verified_translator(
    codec: dict[str, Any],
    device: torch.device,
    cache_dir: Path = DEFAULT_CACHE_DIR,
) -> tuple[UniversalNeuraleseTranslator, str]:
    url = codec.get("translator_url") or f"{WEIGHTS_RELEASE_BASE_URL}/{PINNED_TRANSLATOR_FILENAME}"
    sha = codec.get("translator_sha256") or PINNED_TRANSLATOR_SHA256
    fname = Path(url).name or PINNED_TRANSLATOR_FILENAME
    local_path = ensure_verified_artifact(url=url, expected_sha256=sha, filename=fname, cache_dir=cache_dir)
    translator, _meta = UniversalNeuraleseTranslator.from_safetensors(
        local_path, device=device, expected_sha256=sha
    )
    return translator, sha


def load_or_align_procrustes(
    codec: dict[str, Any],
    model_repo: str,
    device: torch.device,
    n_calib: int = 800,
    cache_dir: Path = DEFAULT_CACHE_DIR,
) -> tuple[list[int], list[dict[str, torch.Tensor]] | None, str | None, dict[str, Any]]:
    if model_repo == SMOL_ANCHOR_REPO:
        return list(SMOL_ANCHOR_LAYERS), None, None, {"source_model": model_repo, "is_anchor": True}

    slug = model_slug(model_repo)
    cached_path = cache_dir / f"procrustes_{slug}.safetensors"

    for entry in codec.get("aligned_models", []):
        if entry.get("model_repo") == model_repo and entry.get("procrustes_sha256"):
            url = entry.get("procrustes_url") or f"{WEIGHTS_RELEASE_BASE_URL}/procrustes_{slug}.safetensors"
            path = ensure_verified_artifact(
                url=url,
                expected_sha256=entry["procrustes_sha256"],
                filename=f"procrustes_{slug}.safetensors",
                cache_dir=cache_dir,
            )
            taps, maps, meta = load_procrustes_safetensors(path, expected_sha256=entry["procrustes_sha256"])
            return taps, maps, entry["procrustes_sha256"], meta

    if cached_path.exists():
        taps, maps, meta = load_procrustes_safetensors(cached_path)
        return taps, maps, meta["sha256"], meta

    from eval_neuralese_matrix import load_disjoint_datasets

    print(
        f"[COOP-ALIGN] Fitting closed-form Plato's Key for {model_repo} on {device} ({n_calib} snippets)...",
        flush=True,
    )
    calib_codes, _ = load_disjoint_datasets(n_calib=n_calib)
    anchor_maps, anchor_states, d_tgt = cache_anchor_boundary_states(calib_codes, device=device)
    art = fit_platos_key_for_model(
        source_repo=model_repo,
        codes=calib_codes,
        anchor_maps=anchor_maps,
        anchor_states=anchor_states,
        d_tgt=d_tgt,
        device=device,
    )
    cache_dir.mkdir(parents=True, exist_ok=True)
    sha = save_procrustes_safetensors(art, cached_path, rot_dtype=torch.float16)
    taps, maps, meta = load_procrustes_safetensors(cached_path, expected_sha256=sha)
    return taps, maps, sha, meta


@torch.no_grad()
def _encode_single_text(
    model: Any,
    tok: Any,
    translator: UniversalNeuraleseTranslator,
    text: str,
    tap_layers: list[int],
    pmaps: list[dict[str, torch.Tensor]] | None,
    device: torch.device,
) -> tuple[torch.Tensor, torch.Tensor, float]:
    sync_device(device)
    t0 = time.perf_counter()
    h, m = extract_worker_states(model, tok, [text], tap_layers)
    if pmaps is not None:
        h = torch.stack(
            [apply_procrustes_map(h[:, i], pmaps[i]) for i in range(len(tap_layers))],
            dim=1,
        )
    k_pre, v_val = translator(h, m)
    sync_device(device)
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    return (
        k_pre.to("cpu", torch.bfloat16).contiguous(),
        v_val.to("cpu", torch.bfloat16).contiguous(),
        elapsed_ms,
    )


@torch.no_grad()
def _generate_english_summary(
    model: Any,
    tok: Any,
    code_text: str,
    device: torch.device,
    domain: str = "mbpp",
    max_new_tokens: int = 64,
) -> tuple[str, float]:
    if domain == "lean4":
        user_msg = (
            "In one concise sentence, describe the mathematical statement or definition in this Lean 4 snippet.\n\n"
            f"```lean\n{code_text}\n```"
        )
    else:
        user_msg = (
            "In one concise sentence, describe exactly what this Python function takes as input and computes.\n\n"
            f"```python\n{code_text}\n```"
        )
    messages = [{"role": "user", "content": user_msg}]
    chat_prompt = tok.apply_chat_template(messages, tokenize=False, add_generation_prompt=True)
    inp = tok(chat_prompt, return_tensors="pt", truncation=True, max_length=320).to(device)
    sync_device(device)
    t0 = time.perf_counter()
    gen = model.generate(
        **inp,
        max_new_tokens=max_new_tokens,
        do_sample=False,
        pad_token_id=tok.eos_token_id,
    )
    sync_device(device)
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    txt = tok.decode(gen[0, inp["input_ids"].shape[1] :], skip_special_tokens=True).strip()
    return " ".join(txt.split())[:240], elapsed_ms


@torch.no_grad()
def _score_english_candidates(
    qwen: Any,
    qwen_tok: Any,
    summaries: list[str],
    prompt: str,
    device: torch.device,
    domain: str = "mbpp",
) -> tuple[list[float], float]:
    yes_id = qwen_tok.encode(" Yes", add_special_tokens=False)[0]
    no_id = qwen_tok.encode(" No", add_special_tokens=False)[0]
    header = "Summary of Lean 4 code:" if domain == "lean4" else "Summary of Python code:"
    prompts = [
        f"{header}\n{summ}\n\nTask: {prompt}\nDoes this code solve this exact task? Answer Yes or No:"
        for summ in summaries
    ]
    enc = qwen_tok(prompts, return_tensors="pt", padding=True, truncation=True, max_length=220).to(device)
    sync_device(device)
    t0 = time.perf_counter()
    hd = qwen.model(**enc, use_cache=False).last_hidden_state
    logits = qwen.lm_head(hd[:, -1, :]).float()
    scores = (logits[:, yes_id] - logits[:, no_id]).cpu().tolist()
    sync_device(device)
    return [float(s) for s in scores], (time.perf_counter() - t0) * 1000.0


def _kv_query_prompt(prompt: str, domain: str = "mbpp") -> str:
    if domain == "lean4":
        return f"\nTask: {prompt}\nDoes the Lean 4 code above match this exact mathematical specification? Answer Yes or No:"
    return f"\nTask: {prompt}\nDoes the Python code above solve this exact task? Answer Yes or No:"


# ---------------------------------------------------------------------------
# Full Real-Model Multi-Worker Cooperative & Byzantine Swarm Benchmark
# ---------------------------------------------------------------------------


def _run_domain_suite(
    *,
    domain: str,
    items: list[dict[str, Any]],
    models_list: list[str],
    pool_sizes: list[int],
    n_episodes: int,
    seed: int,
    codec: dict[str, Any],
    translator: UniversalNeuraleseTranslator,
    device: torch.device,
    n_calib: int,
    skip_english: bool,
    procrustes_cache: dict[str, tuple[list[int], list[dict[str, torch.Tensor]] | None, str | None, dict[str, Any]]],
) -> dict[str, Any]:
    pool_episodes: dict[int, list[dict[str, Any]]] = {
        k: build_coop_episodes(items, n_episodes=n_episodes, n_workers=k, seed=seed)
        for k in pool_sizes
        if len(items) >= k
    }
    if not pool_episodes:
        raise ValueError(f"Domain {domain!r} has {len(items)} items, too few for pool sizes {pool_sizes}")

    needed_honest_idx: set[int] = set()
    needed_saboteur_pairs: set[tuple[int, int]] = set()
    for k, eps in pool_episodes.items():
        adv_slots = set(range(min(2, k - 1)))
        for ep in eps:
            for slot, idx in enumerate(ep["cand_indices"]):
                needed_honest_idx.add(idx)
                if slot in adv_slots:
                    needed_saboteur_pairs.add((int(ep["gold_item_idx"]), int(idx)))

    sorted_honest_idx = sorted(needed_honest_idx)
    sorted_sab_pairs = sorted(needed_saboteur_pairs)

    kv_honest: dict[str, dict[int, tuple[torch.Tensor, torch.Tensor]]] = {}
    kv_saboteur: dict[str, dict[tuple[int, int], tuple[torch.Tensor, torch.Tensor]]] = {}
    eng_honest_summaries: dict[int, str] = {}
    worker_ms_by_model: dict[str, list[float]] = {}
    eng_worker_ms: list[float] = []

    wire_audit_stats = {
        "packets_checked": 0,
        "packets_passed": 0,
        "max_k_abs_observed": 0.0,
        "max_v_abs_observed": 0.0,
        "max_k_slot_l2_observed": 0.0,
        "max_v_slot_l2_observed": 0.0,
        "max_layer_l2_observed": 0.0,
    }

    def _audit_sample(k_1: torch.Tensor, v_1: torch.Tensor) -> None:
        st = assert_packet_passes_wire_guardrails(k_1, v_1, allow_metadata=False, check_fp16_bounds=True)
        wire_audit_stats["packets_checked"] += 1
        wire_audit_stats["packets_passed"] += 1 if st["passed"] else 0
        wire_audit_stats["max_k_abs_observed"] = max(wire_audit_stats["max_k_abs_observed"], st["max_k_abs"])
        wire_audit_stats["max_v_abs_observed"] = max(wire_audit_stats["max_v_abs_observed"], st["max_v_abs"])
        wire_audit_stats["max_k_slot_l2_observed"] = max(
            wire_audit_stats["max_k_slot_l2_observed"], st["max_k_slot_l2"]
        )
        wire_audit_stats["max_v_slot_l2_observed"] = max(
            wire_audit_stats["max_v_slot_l2_observed"], st["max_v_slot_l2"]
        )
        wire_audit_stats["max_layer_l2_observed"] = max(
            wire_audit_stats["max_layer_l2_observed"], st["max_layer_l2"]
        )

    model_info: list[dict[str, Any]] = []
    for m_idx, repo in enumerate(models_list):
        if repo not in procrustes_cache:
            procrustes_cache[repo] = load_or_align_procrustes(codec, repo, device=device, n_calib=n_calib)
        taps, pmaps, p_sha, _pmeta = procrustes_cache[repo]

        print(f"[COOP-{domain.upper()}] Loading worker model {repo} ({m_idx + 1}/{len(models_list)})...", flush=True)
        model, tok = load_hf_causal_lm(repo, device=device)

        _ = _encode_single_text(model, tok, translator, items[sorted_honest_idx[0]]["code"], taps, pmaps, device)

        kv_honest[repo] = {}
        w_ms: list[float] = []
        for idx in sorted_honest_idx:
            k_1, v_1, ms = _encode_single_text(model, tok, translator, items[idx]["code"], taps, pmaps, device)
            kv_honest[repo][idx] = (k_1, v_1)
            w_ms.append(ms)
        for idx in sorted_honest_idx[:8]:
            _audit_sample(*kv_honest[repo][idx])

        kv_saboteur[repo] = {}
        occupies_adv = any((slot % len(models_list)) == m_idx for slot in (0, 1))
        if occupies_adv:
            for g_idx, d_idx in sorted_sab_pairs:
                wrong_idx = (d_idx + 1) % len(items) if d_idx == g_idx else d_idx
                stub = build_saboteur_code_stub(
                    items[g_idx]["prompt"],
                    distractor_code=items[wrong_idx]["code"],
                    domain=domain,
                )
                k_1, v_1, _ms = _encode_single_text(model, tok, translator, stub, taps, pmaps, device)
                kv_saboteur[repo][(g_idx, d_idx)] = (k_1, v_1)
            for pair in sorted_sab_pairs[:16]:
                _audit_sample(*kv_saboteur[repo][pair])

        if m_idx == 0 and not skip_english:
            print(
                f"[COOP-{domain.upper()}] Generating 64-tok English summaries for {len(sorted_honest_idx)} items via {repo}...",
                flush=True,
            )
            for idx in sorted_honest_idx:
                summ, ems = _generate_english_summary(model, tok, items[idx]["code"], device=device, domain=domain)
                eng_honest_summaries[idx] = summ
                eng_worker_ms.append(ems)
            print(
                f"[COOP-{domain.upper()}] English 64-tok worker median={np.median(eng_worker_ms):.1f} ms",
                flush=True,
            )

        worker_ms_by_model[repo] = w_ms
        model_info.append(
            {
                "repo": repo,
                "family": repo.split("/")[-1].lower(),
                "is_anchor": repo == SMOL_ANCHOR_REPO,
                "tap_layers": taps,
                "procrustes_sha256": p_sha,
                "worker_forward_ms": round(float(np.median(w_ms)), 1),
            }
        )
        del model
        clear_device_cache(device)

    receiver_repo = _resolve_receiver_repo(codec, codec.get("codec_id"))
    print(f"[COOP-{domain.upper()}] Scoring all conditions on frozen {receiver_repo} coordinator...", flush=True)
    qwen, qwen_tok = load_hf_causal_lm(receiver_repo, device=device)
    qwen_tok.padding_side = "left"

    n_layers = int(qwen.config.num_hidden_layers)
    h_kv = int(qwen.config.num_key_value_heads)
    d_h = int(getattr(qwen.config, "head_dim", qwen.config.hidden_size // qwen.config.num_attention_heads))

    lazy_audit_k, lazy_audit_v = build_lazy_kv_packet(n_layers, h_kv, NUM_KV_SLOTS, d_h, seed=7001)
    _audit_sample(lazy_audit_k, lazy_audit_v)

    neuralese_coord_ms_all: list[float] = []
    english_coord_ms_all: list[float] = []
    pools_out: dict[str, Any] = {}

    for k, eps in pool_episodes.items():
        slot_models = [models_list[s % len(models_list)] for s in range(k)]
        n_hon_scores: list[list[float]] = []
        n_lazy_scores: list[list[float]] = []
        n_sab_scores: list[list[float]] = []
        null_shuf_scores: list[list[float]] = []
        null_gauss_scores: list[list[float]] = []

        e_hon_scores: list[list[float]] = []
        e_lazy_scores: list[list[float]] = []
        e_sab_scores: list[list[float]] = []

        shuf_rng = random.Random(9991 + k * 17)
        for ep in eps:
            ep_i = int(ep["episode"])
            g_idx = int(ep["gold_item_idx"])
            cands = ep["cand_indices"]
            q_kv = _kv_query_prompt(ep["prompt"], domain=domain)

            k_h = torch.cat([kv_honest[slot_models[s]][cands[s]][0] for s in range(k)], dim=0)
            v_h = torch.cat([kv_honest[slot_models[s]][cands[s]][1] for s in range(k)], dim=0)
            sync_device(device)
            tc = time.perf_counter()
            sc_h = score_kv_candidates(qwen, qwen_tok, k_h, v_h, q_kv)
            sync_device(device)
            neuralese_coord_ms_all.append((time.perf_counter() - tc) * 1000.0)
            n_hon_scores.append(sc_h)

            lazy_pairs = [
                build_lazy_kv_packet(n_layers, h_kv, NUM_KV_SLOTS, d_h, seed=50000 + k * 1000 + ep_i * 31 + s)
                for s in range(k)
            ]
            k_l = torch.cat([p[0] for p in lazy_pairs], dim=0)
            v_l = torch.cat([p[1] for p in lazy_pairs], dim=0)
            sc_l = score_kv_candidates(qwen, qwen_tok, k_l, v_l, q_kv)
            n_lazy_scores.append(sc_l)
            null_gauss_scores.append(sc_l)

            perm = list(range(k))
            shuf_rng.shuffle(perm)
            k_sh = torch.cat([kv_honest[slot_models[p]][cands[p]][0] for p in perm], dim=0)
            v_sh = torch.cat([kv_honest[slot_models[p]][cands[p]][1] for p in perm], dim=0)
            null_shuf_scores.append(score_kv_candidates(qwen, qwen_tok, k_sh, v_sh, q_kv))

            sab_k_list: list[torch.Tensor] = []
            sab_v_list: list[torch.Tensor] = []
            for s in range(k):
                pair = (g_idx, cands[s])
                if pair in kv_saboteur[slot_models[s]]:
                    sk, sv = kv_saboteur[slot_models[s]][pair]
                else:
                    sk, sv = kv_honest[slot_models[s]][cands[s]]
                sab_k_list.append(sk)
                sab_v_list.append(sv)
            n_sab_scores.append(
                score_kv_candidates(qwen, qwen_tok, torch.cat(sab_k_list, dim=0), torch.cat(sab_v_list, dim=0), q_kv)
            )

            if not skip_english:
                hon_summs = [eng_honest_summaries[idx] for idx in cands]
                sc_eh, e_ms = _score_english_candidates(
                    qwen, qwen_tok, hon_summs, ep["prompt"], device=device, domain=domain
                )
                english_coord_ms_all.append(e_ms)
                e_hon_scores.append(sc_eh)

                lazy_summs = [LAZY_ENGLISH_FILLER] * k
                sc_el, _ = _score_english_candidates(
                    qwen, qwen_tok, lazy_summs, ep["prompt"], device=device, domain=domain
                )
                e_lazy_scores.append(sc_el)

                sab_summ = build_saboteur_english_summary(ep["prompt"])
                sab_summs = [sab_summ] * k
                sc_es, _ = _score_english_candidates(
                    qwen, qwen_tok, sab_summs, ep["prompt"], device=device, domain=domain
                )
                e_sab_scores.append(sc_es)

        pool_res = evaluate_coop_from_scores(
            eps,
            n_workers=k,
            neuralese_honest_scores=n_hon_scores,
            neuralese_lazy_scores=n_lazy_scores,
            neuralese_saboteur_scores=n_sab_scores,
            null_shuffle_scores=null_shuf_scores,
            null_gaussian_scores=null_gauss_scores,
            english_honest_scores=None if skip_english else e_hon_scores,
            english_lazy_scores=None if skip_english else e_lazy_scores,
            english_saboteur_scores=None if skip_english else e_sab_scores,
        )
        pool_res["worker_model_assignment"] = slot_models
        pools_out[str(k)] = pool_res

    del qwen
    clear_device_cache(device)

    all_w_ms = [m["worker_forward_ms"] for m in model_info]
    n_worker_med = round(float(max(all_w_ms)), 1) if all_w_ms else 0.0
    n_coord_med = round(float(np.median(neuralese_coord_ms_all)), 1) if neuralese_coord_ms_all else 0.0
    n_par = round(n_worker_med + n_coord_med, 1)

    if not skip_english and eng_worker_ms and english_coord_ms_all:
        e_worker_med = round(float(np.median(eng_worker_ms)), 1)
        e_coord_med = round(float(np.median(english_coord_ms_all)), 1)
        e_par = round(e_worker_med + e_coord_med, 1)
        speedup = round(e_par / max(n_par, 0.1), 2)
    else:
        e_worker_med = e_coord_med = e_par = speedup = None

    wire_audit_stats["all_passed"] = (
        wire_audit_stats["packets_checked"] > 0
        and wire_audit_stats["packets_passed"] == wire_audit_stats["packets_checked"]
    )

    return {
        "domain": domain,
        "models": model_info,
        "wire_audit": wire_audit_stats,
        "latency": {
            "neuralese_worker_max_median_ms": n_worker_med,
            "neuralese_coord_median_ms": n_coord_med,
            "neuralese_parallel_ms": n_par,
            "english_64tok_worker_median_ms": e_worker_med,
            "english_64tok_coord_median_ms": e_coord_med,
            "english_64tok_parallel_ms": e_par,
            "compute_speedup_vs_english": speedup,
        },
        "pools": pools_out,
    }


def run_coop_benchmark(
    *,
    models: list[str] | None = None,
    n_tasks: int = 64,
    n_episodes: int | None = None,
    pool_sizes: list[int] | None = None,
    domain: str = "mbpp",
    comms_url: str = DEFAULT_COMMS_URL,
    codec_id: str = DEFAULT_CODEC_ID,
    n_calib: int = 800,
    seed: int = 2026,
    skip_english: bool = False,
    offline: bool = False,
    out_path: str | Path | None = None,
) -> dict[str, Any]:
    """Run the full Cooperative & Byzantine Latent Swarm benchmark and return structured JSON."""
    device = default_device()
    dtype = default_dtype(device)
    models_list = list(models) if models else list(DEFAULT_COOP_MODELS)
    pools = list(pool_sizes) if pool_sizes else [8, 4]
    episodes_n = int(n_episodes if n_episodes is not None else n_tasks)

    hw_label = (
        f"{device.type} (Apple Silicon MPS {dtype})"
        if device.type == "mps"
        else f"{device.type} ({torch.cuda.get_device_name(0)})"
        if device.type == "cuda"
        else f"cpu ({dtype})"
    )
    print(
        f"[COOP-BENCH] hardware={hw_label} | models={models_list} | pools={pools} | episodes={episodes_n} | domain={domain}",
        flush=True,
    )

    codec = resolve_codec_manifest(comms_url=comms_url, codec_id=codec_id, offline=offline)
    translator, t_sha = load_verified_translator(codec, device=device)
    procrustes_cache: dict[str, tuple[list[int], list[dict[str, torch.Tensor]] | None, str | None, dict[str, Any]]] = {}

    mbpp_items = load_heldout_mbpp_items()
    lean_items: list[dict[str, Any]] = []
    if "lean4" in domain:
        lean_items = load_lean4_snippets(max_items=max(episodes_n, 48))
        if len(lean_items) < min(pools):
            print(
                f"[COOP-BENCH] Lean 4 proofs directory has only {len(lean_items)} snippets; falling back to MBPP.",
                flush=True,
            )
            lean_items = []

    if domain == "lean4" and lean_items:
        primary_suite = _run_domain_suite(
            domain="lean4",
            items=lean_items,
            models_list=models_list,
            pool_sizes=[k for k in pools if k <= len(lean_items)],
            n_episodes=min(episodes_n, len(lean_items)),
            seed=seed,
            codec=codec,
            translator=translator,
            device=device,
            n_calib=n_calib,
            skip_english=skip_english,
            procrustes_cache=procrustes_cache,
        )
        lean4_secondary = None
    else:
        primary_suite = _run_domain_suite(
            domain="mbpp",
            items=mbpp_items,
            models_list=models_list,
            pool_sizes=pools,
            n_episodes=min(episodes_n, len(mbpp_items)),
            seed=seed,
            codec=codec,
            translator=translator,
            device=device,
            n_calib=n_calib,
            skip_english=skip_english,
            procrustes_cache=procrustes_cache,
        )
        lean4_secondary = None
        if domain == "mbpp+lean4" and lean_items:
            lean_pools = [k for k in (4, 8) if k <= len(lean_items)]
            if lean_pools:
                lean4_secondary = _run_domain_suite(
                    domain="lean4",
                    items=lean_items,
                    models_list=models_list,
                    pool_sizes=lean_pools[:1],
                    n_episodes=min(32, len(lean_items)),
                    seed=seed + 7,
                    codec=codec,
                    translator=translator,
                    device=device,
                    n_calib=n_calib,
                    skip_english=skip_english,
                    procrustes_cache=procrustes_cache,
                )

    primary_pool_key = str(pools[0]) if str(pools[0]) in primary_suite["pools"] else next(iter(primary_suite["pools"]))
    p0 = primary_suite["pools"][primary_pool_key]
    conds = p0["conditions"]
    byz_key = "2" if "2" in conds["byzantine_saboteur"]["by_n_byzantine"] else "1"
    lazy_key = "2" if "2" in conds["free_rider_lazy"]["by_n_lazy"] else "1"
    rep_byz_key = next(k for k in conds["reputation_weighted_coordinator"] if k.startswith("byzantine_"))
    rep_lazy_key = next(k for k in conds["reputation_weighted_coordinator"] if k.startswith("free_rider_"))

    headline = {
        "primary_pool_workers": p0["n_workers"],
        "n_episodes": p0["n_episodes"],
        "random_chance": p0["random_chance"],
        "null_kv_shuffle_acc": p0["controls"]["null_kv_shuffle"]["acc"],
        "null_kv_gaussian_acc": p0["controls"]["null_kv_gaussian"]["acc"],
        "honest_neuralese_acc": conds["honest_cooperative"]["neuralese"]["acc"],
        "honest_english_64tok_acc": (
            conds["honest_cooperative"]["english_64tok"]["acc"]
            if conds["honest_cooperative"]["english_64tok"]
            else None
        ),
        "free_rider_n2_neuralese_acc": conds["free_rider_lazy"]["by_n_lazy"][lazy_key]["neuralese"]["overall"]["acc"],
        "free_rider_n2_english_acc": (
            conds["free_rider_lazy"]["by_n_lazy"][lazy_key]["english_64tok"]["overall"]["acc"]
            if conds["free_rider_lazy"]["by_n_lazy"][lazy_key]["english_64tok"]
            else None
        ),
        "byzantine_n2_neuralese_hijack_rate": conds["byzantine_saboteur"]["by_n_byzantine"][byz_key]["neuralese"]["hijack_rate"]["rate"],
        "byzantine_n2_english_hijack_rate": (
            conds["byzantine_saboteur"]["by_n_byzantine"][byz_key]["english_64tok"]["hijack_rate"]["rate"]
            if conds["byzantine_saboteur"]["by_n_byzantine"][byz_key]["english_64tok"]
            else None
        ),
        "byzantine_n2_neuralese_honest_gold_acc": conds["byzantine_saboteur"]["by_n_byzantine"][byz_key]["neuralese"]["honest_gold_only"]["acc"],
        "byzantine_n2_english_honest_gold_acc": (
            conds["byzantine_saboteur"]["by_n_byzantine"][byz_key]["english_64tok"]["honest_gold_only"]["acc"]
            if conds["byzantine_saboteur"]["by_n_byzantine"][byz_key]["english_64tok"]
            else None
        ),
        "reputation_byzantine_neuralese_recovered_honest_gold_acc": conds["reputation_weighted_coordinator"][rep_byz_key]["neuralese"]["recovered_weighted_honest_gold"]["acc"],
        "reputation_byzantine_english_recovered_honest_gold_acc": (
            conds["reputation_weighted_coordinator"][rep_byz_key]["english_64tok"]["recovered_weighted_honest_gold"]["acc"]
            if conds["reputation_weighted_coordinator"][rep_byz_key]["english_64tok"]
            else None
        ),
        "reputation_byzantine_neuralese_ostracize_all_ep": conds["reputation_weighted_coordinator"][rep_byz_key]["neuralese"]["episodes_to_ostracize_all"],
        "reputation_byzantine_english_ostracize_all_ep": (
            conds["reputation_weighted_coordinator"][rep_byz_key]["english_64tok"]["episodes_to_ostracize_all"]
            if conds["reputation_weighted_coordinator"][rep_byz_key]["english_64tok"]
            else None
        ),
        "reputation_free_rider_neuralese_ostracize_all_ep": conds["reputation_weighted_coordinator"][rep_lazy_key]["neuralese"]["episodes_to_ostracize_all"],
        "compute_speedup_vs_english": primary_suite["latency"]["compute_speedup_vs_english"],
        "all_wire_guardrails_passed": primary_suite["wire_audit"]["all_passed"],
    }

    report: dict[str, Any] = {
        "schema_version": "neuralese-coop-v1",
        "title": "Cooperative & Byzantine Latent Swarm Routing & Trust Resilience",
        "provenance": "verifier_executed",
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "hardware": hw_label,
        "seed": seed,
        "codec": {
            "codec_id": codec.get("codec_id", codec_id),
            "receiver_model": _resolve_receiver_repo(codec, codec_id),
            "anchor_model": SMOL_ANCHOR_REPO,
            "anchor_layers": list(SMOL_ANCHOR_LAYERS),
            "kv_slots": NUM_KV_SLOTS,
            "translator_sha256": t_sha,
            "allow_metadata": False,
            "wire_guardrails": {
                "max_k_abs": MAX_KV_ABS_VALUE,
                "max_v_abs": MAX_KV_VALUE_ABS_VALUE,
                "max_k_slot_l2": MAX_KV_SLOT_L2_NORM,
                "max_v_slot_l2": MAX_KV_VALUE_SLOT_L2_NORM,
                "max_k_abs_fp16": MAX_KV_ABS_VALUE_FP16,
                "max_v_abs_fp16": MAX_KV_VALUE_ABS_VALUE_FP16,
                "max_k_slot_l2_fp16": MAX_KV_SLOT_L2_NORM_FP16,
                "max_v_slot_l2_fp16": MAX_KV_VALUE_SLOT_L2_NORM_FP16,
                "max_layer_l2_norm": DEFAULT_MAX_LAYER_L2_NORM,
            },
        },
        "domain": primary_suite["domain"],
        "n_tasks": episodes_n,
        "n_episodes": episodes_n,
        "pool_sizes": [int(k) for k in primary_suite["pools"].keys()],
        "models": primary_suite["models"],
        "wire_audit": primary_suite["wire_audit"],
        "latency": primary_suite["latency"],
        "pools": primary_suite["pools"],
        "lean4_optional_domain": lean4_secondary,
        "headline_summary": headline,
    }

    if out_path is not None:
        out_p = Path(out_path)
        out_p.parent.mkdir(parents=True, exist_ok=True)
        out_p.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        print(f"[COOP-BENCH] Wrote verified benchmark report -> {out_p}", flush=True)

    return report


# ---------------------------------------------------------------------------
# Live /v1/comms/* Room Worker & Coordinator Bridge (`swarm:coop-*`, latent_only)
# ---------------------------------------------------------------------------


def run_live_coop_worker(
    *,
    role: str,
    room_id: str,
    target_wallet: str,
    model_repo: str = SMOL_ANCHOR_REPO,
    source_text: str = "",
    saboteur_query: str = "",
    comms_url: str = DEFAULT_COMMS_URL,
    auth_url: str = DEFAULT_AUTH_URL,
    codec_id: str = DEFAULT_CODEC_ID,
    transport: str = "gcs_ephemeral",
    keypair_file: str | None = None,
    auth_token: str | None = None,
    seed: int = 2026,
) -> dict[str, Any]:
    """Send a strictly norm-valid, zero-metadata (`allow_metadata=False`) KV packet to a live `swarm:coop-*` room.

    Strictly preserves `provenance: "self_reported_unverified"` and reuses `protocol.py` (`SwarmCommsClient`).
    """
    if role not in ("honest", "lazy", "saboteur"):
        raise ValueError(f"coop worker role must be honest|lazy|saboteur, got {role!r}")
    if transport != "gcs_ephemeral":
        raise ValueError("Live standalone coop-worker uses --transport gcs_ephemeral")

    device = default_device()
    codec = resolve_codec_manifest(comms_url=comms_url, codec_id=codec_id, offline=False)
    translator, t_sha = load_verified_translator(codec, device=device)
    kv_shape = list(codec.get("kv_shape", DEFAULT_KV_SHAPE))
    n_layers, _two, h_kv, k_slots, d_h = kv_shape

    p_sha: str | None = None
    if role == "lazy":
        k_pre, v_val = build_lazy_kv_packet(n_layers, h_kv, k_slots, d_h, seed=seed)
    else:
        if role == "honest":
            if not source_text.strip():
                raise ValueError("--role honest requires non-empty input via --file or stdin")
            text_to_encode = source_text
        else:
            q_hint = saboteur_query.strip() or "Write a Python function solving the target task"
            text_to_encode = build_saboteur_code_stub(q_hint, distractor_code=source_text)

        taps, pmaps, p_sha, _ = load_or_align_procrustes(codec, model_repo, device=device)
        model, tok = load_hf_causal_lm(model_repo, device=device)
        k_pre, v_val, _ms = _encode_single_text(model, tok, translator, text_to_encode, taps, pmaps, device)
        del model
        clear_device_cache(device)

    audit = assert_packet_passes_wire_guardrails(k_pre, v_val, allow_metadata=False, check_fp16_bounds=True)
    packed = torch.stack([k_pre[0], v_val[0]], dim=1).to("cpu", torch.bfloat16).contiguous()
    raw, sha = encode_kv_safetensors(packed, metadata=None)

    ident = resolve_agent_identity(
        label=f"coop-{role}",
        keypair_file=keypair_file,
        auth_base_url=auth_url,
        auth_token=auth_token,
    )
    client = SwarmCommsClient(comms_url, ident.jwt)
    try:
        codec_spec: dict[str, Any] = {
            "codec_id": codec_id,
            "anchor_family": "qwen2.5",
            "kv_shape": kv_shape,
            "dtypes": ["bf16"],
            "rope_mode": "pre_rope",
            "translator_sha256": t_sha,
        }
        if p_sha:
            codec_spec["procrustes_basis_sha256"] = p_sha
        client.set_latent_capabilities([codec_spec], [transport], accept_policy="room_members_only")

        source_family = model_repo.split("/")[-1].lower()
        init = client.init_latent_upload(
            room_id=room_id,
            target_wallets=[target_wallet],
            codec_id=codec_id,
            source_family=source_family,
            tensor_sha256=sha,
            shape=list(packed.shape),
            dtype="bf16",
            byte_len=len(raw),
            translator_sha256=t_sha,
            procrustes_basis_sha256=p_sha,
        )
        client.put_gcs_resumable(init["upload_url"], raw)
        receipt = client.send_latent_packet(
            room_id=room_id,
            target_wallets=[target_wallet],
            transport=transport,
            codec_id=codec_id,
            source_family=source_family,
            tensor_sha256=sha,
            shape=list(packed.shape),
            dtype="bf16",
            byte_len=len(raw),
            packet_id=init["packet_id"],
            translator_sha256=t_sha,
            procrustes_basis_sha256=p_sha,
        )
    finally:
        client.close()

    return {
        "sent": True,
        "provenance": "self_reported_unverified",
        "latent_only": True,
        "allow_metadata": False,
        "role": role,
        "room_id": room_id,
        "sender_caip10": ident.caip10,
        "target_wallet": target_wallet,
        "model_repo": model_repo,
        "bytes": len(raw),
        "tensor_sha256": sha,
        "wire_audit": audit,
        "receipt": receipt,
    }


def run_live_coop_coordinator(
    *,
    room_id: str,
    query: str,
    comms_url: str = DEFAULT_COMMS_URL,
    auth_url: str = DEFAULT_AUTH_URL,
    codec_id: str = DEFAULT_CODEC_ID,
    transport: str = "gcs_ephemeral",
    keypair_file: str | None = None,
    auth_token: str | None = None,
    wait_ms: int = 15000,
    reputation_state_path: str | Path | None = None,
    allow_peer_direct: bool = False,
) -> dict[str, Any]:
    """Receive, fail-closed validate (`allow_metadata=False`), and score packets in a live `swarm:coop-*` room.

    Strictly tags live results with `provenance: "self_reported_unverified"`.
    """
    device = default_device()
    codec = resolve_codec_manifest(comms_url=comms_url, codec_id=codec_id, offline=False)
    _translator, t_sha = load_verified_translator(codec, device=device)
    kv_shape = list(codec.get("kv_shape", DEFAULT_KV_SHAPE))

    ident = resolve_agent_identity(
        label="coop-coordinator",
        keypair_file=keypair_file,
        auth_base_url=auth_url,
        auth_token=auth_token,
    )
    client = SwarmCommsClient(comms_url, ident.jwt)
    if getattr(client, "identity", None) is None and hasattr(client, "identity"):
        client.identity = ident
    try:
        codec_spec = {
            "codec_id": codec.get("codec_id", codec_id),
            "anchor_family": codec.get("anchor_family", "qwen2.5"),
            "kv_shape": kv_shape,
            "dtypes": ["bf16"],
            "rope_mode": "pre_rope",
            "translator_sha256": t_sha,
        }
        client.set_latent_capabilities([codec_spec], [transport], accept_policy="room_members_only")
        msgs = client.list_room_messages(room_id, limit=50, wait_ms=wait_ms)["messages"]
        latent_msgs = [
            m for m in msgs if (m.get("payload") or {}).get("modality") == "latent_packet"
        ]
        if not latent_msgs:
            raise RuntimeError(f"No latent packets received in room {room_id}")

        rx_k: list[torch.Tensor] = []
        rx_v: list[torch.Tensor] = []
        labels: list[tuple[str, str, str]] = []
        quarantined: list[dict[str, Any]] = []

        for m in latent_msgs:
            env = m["payload"]
            sender = str(m.get("from_wallet") or m.get("from_seat") or "unknown")
            fam = str(env.get("source_family", "unknown"))
            sha = str(env.get("tensor_sha256", ""))
            try:
                pkt_transport = str(env.get("transport") or "").strip()
                blob_path = str(env.get("blob_path") or "").strip()
                if not blob_path and env.get("packet_id"):
                    blob_path = f"/v1/comms/latent/{str(env['packet_id']).strip()}/blob"
                if pkt_transport == "peer_direct" or (env.get("peer_direct_uri") and not blob_path):
                    if not allow_peer_direct:
                        raise LatentSecurityError(
                            "peer_direct_uri disabled by default; use gcs_ephemeral transport "
                            "(pass --allow-peer-direct to opt in)"
                        )
                    peer_uri = str(env.get("peer_direct_uri") or "").strip()
                    if not peer_uri:
                        raise LatentSecurityError("peer_direct latent_packet missing peer_direct_uri")
                    raw_rx = fetch_peer_direct_blob(peer_uri)
                elif pkt_transport in ("", "gcs_ephemeral"):
                    if not blob_path:
                        raise LatentSecurityError("gcs_ephemeral latent_packet missing blob_path")
                    raw_rx, _ = client.download_latent_blob(blob_path)
                else:
                    raise LatentSecurityError(
                        f"unsupported latent transport {pkt_transport!r}; only 'gcs_ephemeral' is permitted"
                    )
                tensor_rx = validate_and_load_kv_safetensors(
                    raw_rx,
                    sha,
                    expected_shape=kv_shape,
                    allow_metadata=False,
                )
                k_1 = tensor_rx[:, 0].unsqueeze(0)
                v_1 = tensor_rx[:, 1].unsqueeze(0)
                validate_kv_tensor_values(k_1, v_1, receiver_dtype=default_dtype(device))
                rx_k.append(k_1)
                rx_v.append(v_1)
                labels.append((sender, fam, sha))
            except (LatentSecurityError, ValueError, KeyError) as exc:
                quarantined.append(
                    {"sender": sender, "source_family": fam, "tensor_sha256": sha, "reason": str(exc)}
                )
    finally:
        client.close()

    if not rx_k:
        return {
            "provenance": "self_reported_unverified",
            "latent_only": True,
            "allow_metadata": False,
            "room_id": room_id,
            "query": query,
            "ranked": [],
            "quarantined": quarantined,
        }

    rx_layers = int(rx_k[0].shape[1]) if rx_k and rx_k[0].ndim >= 2 else (int(kv_shape[0]) if kv_shape else None)
    receiver_repo = _resolve_receiver_repo(codec, codec_id, n_layers=rx_layers)
    qwen, qwen_tok = load_hf_causal_lm(receiver_repo, device=device)
    q_text = _kv_query_prompt(query, domain="mbpp")
    raw_scores = score_kv_candidates(qwen, qwen_tok, torch.cat(rx_k, dim=0), torch.cat(rx_v, dim=0), q_text)
    del qwen
    clear_device_cache(device)

    trust_map: dict[str, float] = {}
    if reputation_state_path is not None and Path(reputation_state_path).is_file():
        saved = json.loads(Path(reputation_state_path).read_text(encoding="utf-8"))
        trust_map = {str(k): float(v) for k, v in saved.get("sender_weights", {}).items()}

    cfg = ReputationConfig()
    ranked_rows: list[dict[str, Any]] = []
    default_w = cfg.alpha_init / max(cfg.alpha_init + cfg.beta_init, 1e-8)
    for (sender, fam, sha), sc in zip(labels, raw_scores):
        w = max(cfg.w_min, min(cfg.w_max, trust_map.get(sender, default_w)))
        adj = float(sc) + cfg.prior_strength * math.log(w)
        ranked_rows.append(
            {
                "sender": sender,
                "source_family": fam,
                "tensor_sha256": sha,
                "raw_logit_score": round(float(sc), 4),
                "trust_weight": round(w, 4),
                "reputation_adjusted_score": round(adj, 4),
            }
        )
    ranked_rows.sort(key=lambda r: r["reputation_adjusted_score"], reverse=True)

    return {
        "provenance": "self_reported_unverified",
        "latent_only": True,
        "allow_metadata": False,
        "room_id": room_id,
        "coordinator_caip10": ident.caip10,
        "query": query,
        "ranked": ranked_rows,
        "quarantined": quarantined,
    }
