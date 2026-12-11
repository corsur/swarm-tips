#!/usr/bin/env python3
"""Universal Neuralese v2 Multi-Domain Dual-Loss Trainer, Procrustes Fitter & Gate 1 Evaluator.

Trains `UniversalNeuraleseTranslator` (`v2`, targeting `Qwen/Qwen2.5-3B-Instruct` 36L or
`Qwen/Qwen2.5-1.5B-Instruct` 28L) across 4 balanced zero-leakage domains:
  1. `python_code` (25%): MBPP train/val + Alpaca Python + synthetic Python (strictly excluding
     all MBPP `sanitized` `test` task IDs and prompt/code signatures).
  2. `structured_dossier` (25%): Multi-fact operations/agent/incident dossiers with 100% disjoint
     cities, workstreams, tools, SLAs, codenames, and RNG seeds from `eval_neuralese_matrix.py`.
  3. `strategic_negotiation` (25%): Multi-agent negotiation utterances from 4 disjoint non-Dilemma
     games (`resource_allocation`, `auction_coalition`, `supply_chain_contract`, `treaty_negotiation`)
     paired with structured intent-extraction JSON & routing probes.
  4. `general_prose` (25%): Concrete scientific/systems/economic factual passages paired with QA,
     1-sentence summary verbalization, and routing probes.

Training objective:
  L = lambda_distill * L_distill + lambda_route * L_route + lambda_wire * L_wire
where:
  - L_distill = 0.7 * KL(teacher || student_kv) + 0.3 * CE(student_kv, target_tokens)
  - L_route   = InfoNCE cross_entropy(score_matrix / tau, arange(B))
  - L_wire    = quadratic hinge keeping |K| <= 120, |V| <= 25, layer_L2 <= 12,000, slot_L2 safe

Zero-pickle guarantee:
  - All cached anchor states, normalization statistics, translator checkpoints, and Procrustes maps
    are stored strictly as `.safetensors` + `.json`.
"""

from __future__ import annotations

import argparse
import gc
import json
import math
import os
import random
import re
import time
from dataclasses import asdict, dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

os.environ.setdefault("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1")
os.environ.setdefault("TOKENIZERS_PARALLELISM", "false")

import numpy as np
import torch
import torch.nn.functional as F
from safetensors.torch import load_file as safetensors_load_file
from safetensors.torch import save_file as safetensors_save_file

from eval_neuralese_matrix import (
    build_hidden_dossier_tasks,
    clean_python_code,
    strip_python_identifiers,
    wilson_ci95,
)
from models import (
    MAX_CODE_TOKENS,
    MIN_TRANSLATOR_IN_RMS,
    MAX_TRANSLATOR_IN_RMS,
    NUM_KV_SLOTS,
    QWEN_RECEIVER_REPO,
    QWEN_V2_RECEIVER_REPO,
    RECEIVER_SPECS,
    SMOL_ANCHOR_LAYERS,
    SMOL_ANCHOR_REPO,
    V2_1_5B_CODEC_ID,
    V2_CODEC_ID,
    UniversalNeuraleseTranslator,
    _cache_kwarg_for,
    clear_device_cache,
    default_device,
    default_dtype,
    extract_worker_states,
    file_sha256,
    generate_from_kv,
    inject_kv_with_rope,
    kv_packet_tensor_bytes,
    load_hf_causal_lm,
    score_kv_candidates,
    score_kv_candidates_logits,
    sync_device,
)
from platos_key import (
    _cache_to_layer_pairs,
    apply_procrustes_map,
    cache_anchor_boundary_states,
    fit_platos_key_for_model,
    load_procrustes_safetensors,
    model_slug,
    save_procrustes_safetensors,
)
from wire_contract import MAX_LATENT_PACKET_BYTES

V2_DOMAINS: tuple[str, ...] = (
    "python_code",
    "structured_dossier",
    "strategic_negotiation",
    "general_prose",
)

INTENT_ACTIONS: tuple[str, ...] = (
    "cooperate",
    "conditional_cooperate",
    "coalition",
    "threaten",
    "accuse",
    "defect",
    "hedge",
)

INTENT_EXTRACTION_PROMPT = (
    "\nExtract the speaker's proposed_action "
    "(one of: cooperate, conditional_cooperate, coalition, threaten, accuse, defect, hedge), "
    "target (exact recipient name, 'all', or 'none'), and promised_cooperate (true or false) as JSON.\nJSON:"
)

DEFAULT_PROCRUSTES_MODELS: list[str] = [
    "Qwen/Qwen2.5-3B-Instruct",
    "Qwen/Qwen2.5-1.5B-Instruct",
    "allenai/OLMo-2-0425-1B-Instruct",
    "microsoft/Phi-3.5-mini-instruct",
    "Qwen/Qwen3-1.7B",
]


@dataclass(frozen=True)
class TrainingExample:
    example_id: str
    domain: str
    source_text: str
    routing_query: str
    distill_prompt: str
    teacher_target: str
    positive_label: str


# ---------------------------------------------------------------------------
# Domain 2 Vocabulary — 100% DISJOINT from eval_neuralese_matrix.py dossiers
# ---------------------------------------------------------------------------

TRAIN_DOSSIER_CITIES: tuple[str, ...] = (
    "Lyon", "Osaka", "Bergen", "Arequipa", "Gdansk", "Porto",
    "Busan", "Halifax", "Graz", "Kigali", "Adelaide", "Gothenburg",
    "Kaohsiung", "Cork", "Penang", "Krakow", "Mendoza", "Tampere",
    "Tucson", "Ghent", "Bologna", "Sapporo", "Tromso", "Bilbao",
)

TRAIN_DOSSIER_WORKSTREAMS: tuple[tuple[str, str], ...] = (
    ("geothermal steam balancing", "regulates turbine intake pressure across volcanic wells"),
    ("freight rail axle diagnostics", "flags bearing overheating before bogie lockups on mountain lines"),
    ("urban microgrid voltage control", "stabilizes inverter frequency during sudden rooftop cloud drops"),
    ("tidal barrage silt management", "schedules sluice flushing cycles to keep estuary channels navigable"),
    ("cold-chain vaccine telemetry", "tracks phase-change insulation drift across rural courier vans"),
    ("avalanche snowpack acoustics", "identifies weak hoar-frost layers along alpine highway passes"),
    ("desalination membrane fouling", "predicts osmotic pressure rise across reverse-osmosis racks"),
    ("substation transformer oil analysis", "detects dissolved acetylene gas ahead of winding arcing"),
    ("precision viticulture irrigation", "schedules drip-line pulses from root-zone capacitance probes"),
    ("foundry slag heat recovery", "routes molten-metal exhaust into district heating exchangers"),
    ("wind-farm wake steering", "adjusts upstream yaw angles to reduce downstream blade turbulence"),
    ("port crane sway damping", "cancels pendulum oscillations during crosswind container lifts"),
    ("biogas digester chemistry", "maintains anaerobic methane yield across variable food-waste feeds"),
    ("tunnel boring grout pressure", "prevents surface subsidence beneath historic masonry vaults"),
    ("floodplain levee seepage sensing", "locates internal piping erosion along earthen river banks"),
    ("cement kiln clinker imaging", "monitors rotary flame temperature to lower nitric-oxide output"),
    ("warehouse shuttle deadlock recovery", "re-plans narrow-aisle robotic tote routes after battery faults"),
    ("radio-telescope interference excision", "notches transient satellite harmonics out of spectral baselines"),
    ("peatland carbon flux monitoring", "measures seasonal water-table drawdown across boreal bogs"),
    ("hydrogen pipeline embrittlement tracking", "detects weld micro-cracking under cyclic compression loads"),
)

TRAIN_DOSSIER_TOOLS: tuple[str, ...] = (
    "fiber-Bragg strain gratings",
    "sparse Gaussian process surrogates",
    "eddy-current coil arrays",
    "model-predictive convex solvers",
    "impedance tomography rings",
    "piezoelectric vibration tags",
    "infrared gas correlation cells",
    "stochastic dynamic programming",
    "capacitive moisture lances",
    "hall-effect flux probes",
    "hyperspectral line-scan cameras",
    "wavelet packet anomaly detectors",
    "gravimetric load bridges",
    "triaxial tiltmeter meshes",
    "electrochemical titration loops",
    "photonic ring-resonator chips",
)

TRAIN_DOSSIER_SLAS: tuple[str, ...] = (
    "hard 99.95% shift uptime mandate",
    "ATEX Zone-1 explosion-proof enclosure",
    "offline satellite burst sync every 6 hours",
    "dual-operator sign-off before valve actuation",
    "zero single-point power bus failure",
    "IP68 submersible housing for 120m head",
    "continuous operation at 65C ambient heat",
    "ISO-27001 immutable audit ledger",
    "maximum 15-watt thermal dissipation cap",
    "cold-start recovery under 90 seconds",
    "seismic-grade mounting rated to 0.8g",
    "deterministic failover within 3 control cycles",
)

TRAIN_DOSSIER_CODENAMES: tuple[str, ...] = (
    "kestrel-unit", "vesper-node", "granite-ops", "solstice-crew",
    "meridian-team", "boreal-cell", "driftwood-desk", "harbor-watch",
    "canyon-squad", "terrace-ops", "loom-works", "basalt-group",
    "summit-core", "compass-wing", "lantern-hub", "estuary-lab",
)

TRAIN_DOSSIER_LEADS: tuple[str, ...] = (
    "Nadia Kovacs", "Tomas Lindholm", "Priya Subramanian", "Mateo Delgado",
    "Hana Takahashi", "Lukas Novak", "Amara Okafor", "Soren Lind",
    "Elena Petrova", "Kenji Watanabe", "Chiara Rossi", "David Mensah",
    "Maren Solberg", "Tariq Al-Mansoor", "Claire Beaumont", "Rohan Mehta",
)

TRAIN_DOSSIER_STATUSES: tuple[str, ...] = (
    "active-standby", "field-deployed", "maintenance-window",
    "escalated-watch", "commissioning", "nominal-green",
)


# ---------------------------------------------------------------------------
# Domain 1: Zero-Leakage Python Code Generator + Optional HF Loader
# ---------------------------------------------------------------------------


def _generate_synthetic_python_examples(n_items: int, rng: random.Random) -> list[tuple[str, str, str]]:
    """Generate diverse synthetic `(code, task_prompt, summary)` tuples offline with zero MBPP overlap."""
    out: list[tuple[str, str, str]] = []
    seen_codes: set[str] = set()

    param_names = ["items", "values", "records", "nums", "series", "entries", "samples", "seq"]
    key_names = ["label", "tag", "group", "bucket", "category", "sector", "zone", "band"]
    fn_prefixes = ["compute", "extract", "evaluate", "summarize", "filter", "transform", "resolve", "aggregate"]

    attempt = 0
    while len(out) < n_items:
        attempt += 1
        kind = attempt % 16
        p = rng.choice(param_names)
        k = rng.choice(key_names)
        pref = rng.choice(fn_prefixes)
        suffix = f"{attempt % 97}_{rng.randint(10, 99)}"

        if kind == 0:
            thresh = rng.randint(2, 40)
            fn = f"{pref}_above_cutoff_{suffix}"
            code = (
                f"def {fn}({p}, cutoff={thresh}):\n"
                f"    kept = [x for x in {p} if x > cutoff]\n"
                f"    return sum(kept) / len(kept) if kept else 0.0\n"
            )
            prompt = f"Return the arithmetic mean of numbers in a list strictly greater than cutoff (default {thresh}), or 0.0 if none qualify."
            summary = f"Computes the average of elements in `{p}` strictly above `cutoff` (default {thresh}), returning 0.0 when empty."
        elif kind == 1:
            win = rng.randint(2, 7)
            fn = f"{pref}_rolling_peak_{suffix}"
            code = (
                f"def {fn}({p}, window={win}):\n"
                f"    if window <= 0 or len({p}) < window:\n"
                f"        return []\n"
                f"    return [max({p}[i : i + window]) for i in range(len({p}) - window + 1)]\n"
            )
            prompt = f"Compute the sliding-window maximum over a numeric sequence using window size {win}."
            summary = f"Returns the maximum value in every contiguous slice of length `window` (default {win}) across `{p}`."
        elif kind == 2:
            sep = rng.choice(["|", ";", ":", "/"])
            fn = f"{pref}_delimited_counts_{suffix}"
            code = (
                f"def {fn}(text, delim={sep!r}):\n"
                f"    counts = {{}}\n"
                f"    for tok in text.split(delim):\n"
                f"        tok = tok.strip().lower()\n"
                f"        if tok:\n"
                f"            counts[tok] = counts.get(tok, 0) + 1\n"
                f"    return counts\n"
            )
            prompt = f"Split a string on delimiter {sep!r}, normalize non-empty tokens to lowercase, and return a frequency dictionary."
            summary = f"Counts case-insensitive non-empty tokens in `text` separated by {sep!r} and returns a frequency dict."
        elif kind == 3:
            cap = rng.randint(5, 100)
            fn = f"{pref}_clamp_deltas_{suffix}"
            code = (
                f"def {fn}({p}, limit={cap}):\n"
                f"    res = []\n"
                f"    for a, b in zip({p}, {p}[1:]):\n"
                f"        d = b - a\n"
                f"        res.append(max(-limit, min(limit, d)))\n"
                f"    return res\n"
            )
            prompt = f"Compute consecutive differences of a list and clamp each step difference into [-{cap}, {cap}]."
            summary = f"Computes adjacent differences in `{p}` and clamps each delta to `[-limit, limit]` (default {cap})."
        elif kind == 4:
            fn = f"{pref}_group_totals_{suffix}"
            code = (
                f"def {fn}(pairs):\n"
                f"    totals = {{}}\n"
                f"    for {k}, amount in pairs:\n"
                f"        totals[{k}] = totals.get({k}, 0) + amount\n"
                f"    return sorted(totals.items(), key=lambda kv: (-kv[1], kv[0]))\n"
            )
            prompt = f"Aggregate numeric amounts by {k} from (key, amount) pairs and return items sorted by descending total then key."
            summary = f"Sums values per `{k}` from `(key, amount)` pairs and sorts results by descending sum with alphabetical tie-break."
        elif kind == 5:
            mod_v = rng.randint(3, 19)
            fn = f"{pref}_bucket_modulo_{suffix}"
            code = (
                f"def {fn}({p}, modulus={mod_v}):\n"
                f"    buckets = {{r: [] for r in range(modulus)}}\n"
                f"    for x in {p}:\n"
                f"        buckets[x % modulus].append(x)\n"
                f"    return buckets\n"
            )
            prompt = f"Partition integers into a dictionary keyed by their remainder modulo {mod_v}."
            summary = f"Groups integers from `{p}` into remainder buckets `0..modulus-1` (default modulus {mod_v})."
        elif kind == 6:
            fn = f"{pref}_dedup_order_{suffix}"
            code = (
                f"def {fn}({p}):\n"
                f"    seen = set()\n"
                f"    ordered = []\n"
                f"    for item in {p}:\n"
                f"        if item not in seen:\n"
                f"            seen.add(item)\n"
                f"            ordered.append(item)\n"
                f"    return ordered\n"
            )
            prompt = "Remove duplicate elements from a sequence while preserving the first-occurrence order."
            summary = f"Deduplicates `{p}` in a single pass while preserving original first-appearance order."
        elif kind == 7:
            low = rng.randint(1, 15)
            high = low + rng.randint(10, 60)
            fn = f"{pref}_in_band_indices_{suffix}"
            code = (
                f"def {fn}({p}, lo={low}, hi={high}):\n"
                f"    return [i for i, v in enumerate({p}) if lo <= v <= hi]\n"
            )
            prompt = f"Return all list indices whose elements fall inclusively between {low} and {high}."
            summary = f"Returns indices in `{p}` where values lie within the closed interval `[lo, hi]` (default [{low}, {high}])."
        elif kind == 8:
            fn = f"{pref}_invert_mapping_{suffix}"
            code = (
                f"def {fn}(mapping):\n"
                f"    inv = {{}}\n"
                f"    for key, val in mapping.items():\n"
                f"        inv.setdefault(val, []).append(key)\n"
                f"    return {{v: sorted(ks) for v, ks in inv.items()}}\n"
            )
            prompt = "Invert a dictionary by grouping original keys into sorted lists under each unique value."
            summary = "Builds a reverse dictionary mapping each value in `mapping` to a sorted list of its original keys."
        elif kind == 9:
            scale = round(rng.uniform(0.1, 0.9), 2)
            fn = f"{pref}_ema_series_{suffix}"
            code = (
                f"def {fn}({p}, alpha={scale}):\n"
                f"    if not {p}:\n"
                f"        return []\n"
                f"    out = [float({p}[0])]\n"
                f"    for x in {p}[1:]:\n"
                f"        out.append(alpha * x + (1.0 - alpha) * out[-1])\n"
                f"    return out\n"
            )
            prompt = f"Compute an exponential moving average over a list of numbers with smoothing factor alpha={scale}."
            summary = f"Calculates the exponential moving average of `{p}` using smoothing weight `alpha` (default {scale})."
        elif kind == 10:
            fn = f"{pref}_merge_intervals_{suffix}"
            code = (
                f"def {fn}(spans):\n"
                f"    if not spans:\n"
                f"        return []\n"
                f"    ordered = sorted(spans)\n"
                f"    merged = [list(ordered[0])]\n"
                f"    for s, e in ordered[1:]:\n"
                f"        if s <= merged[-1][1]:\n"
                f"            merged[-1][1] = max(merged[-1][1], e)\n"
                f"        else:\n"
                f"            merged.append([s, e])\n"
                f"    return [tuple(x) for x in merged]\n"
            )
            prompt = "Sort and merge all overlapping or touching numeric intervals into disjoint (start, end) tuples."
            summary = "Sorts `(start, end)` intervals and merges overlapping or adjacent spans into disjoint tuples."
        elif kind == 11:
            fn = f"{pref}_rle_encode_{suffix}"
            code = (
                f"def {fn}({p}):\n"
                f"    if not {p}:\n"
                f"        return []\n"
                f"    runs = []\n"
                f"    cur, cnt = {p}[0], 1\n"
                f"    for x in {p}[1:]:\n"
                f"        if x == cur:\n"
                f"            cnt += 1\n"
                f"        else:\n"
                f"            runs.append((cur, cnt))\n"
                f"            cur, cnt = x, 1\n"
                f"    runs.append((cur, cnt))\n"
                f"    return runs\n"
            )
            prompt = "Perform run-length encoding on a sequence, returning a list of (value, count) pairs."
            summary = f"Run-length encodes consecutive equal values in `{p}` into `(value, run_length)` tuples."
        elif kind == 12:
            fn = f"{pref}_matrix_col_sums_{suffix}"
            code = (
                f"def {fn}(grid):\n"
                f"    if not grid or not grid[0]:\n"
                f"        return []\n"
                f"    cols = len(grid[0])\n"
                f"    return [sum(row[c] for row in grid) for c in range(cols)]\n"
            )
            prompt = "Compute the sum of each column in a rectangular 2D numeric matrix."
            summary = "Returns a list containing the column-wise sums of a non-empty 2D list `grid`."
        elif kind == 13:
            min_len = rng.randint(2, 6)
            fn = f"{pref}_longest_words_{suffix}"
            code = (
                f"def {fn}(sentence, min_len={min_len}):\n"
                f"    words = [w.strip('.,!?;:') for w in sentence.split()]\n"
                f"    kept = [w for w in words if len(w) >= min_len]\n"
                f"    return sorted(set(kept), key=lambda w: (-len(w), w.lower()))\n"
            )
            prompt = f"Extract unique words of length at least {min_len} from a sentence, sorted by descending length then alphabetically."
            summary = f"Strips punctuation, filters unique words with length >= `min_len` ({min_len}), and sorts longest-first."
        elif kind == 14:
            fn = f"{pref}_dot_cosine_{suffix}"
            code = (
                f"def {fn}(vec_a, vec_b):\n"
                f"    num = sum(a * b for a, b in zip(vec_a, vec_b))\n"
                f"    na = sum(a * a for a in vec_a) ** 0.5\n"
                f"    nb = sum(b * b for b in vec_b) ** 0.5\n"
                f"    return num / (na * nb) if na > 0 and nb > 0 else 0.0\n"
            )
            prompt = "Calculate the cosine similarity between two equal-length numeric vectors, returning 0.0 if either has zero norm."
            summary = "Computes the cosine similarity between `vec_a` and `vec_b`, safely returning 0.0 for zero vectors."
        else:
            step = rng.randint(2, 6)
            fn = f"{pref}_chunk_averages_{suffix}"
            code = (
                f"def {fn}({p}, size={step}):\n"
                f"    if size <= 0:\n"
                f"        return []\n"
                f"    chunks = [{p}[i : i + size] for i in range(0, len({p}), size)]\n"
                f"    return [sum(c) / len(c) for c in chunks if c]\n"
            )
            prompt = f"Split a list into non-overlapping chunks of size {step} and return the mean of each chunk."
            summary = f"Partitions `{p}` into contiguous chunks of length `size` (default {step}) and returns each chunk's mean."

        # Strip identifiers on ~30% of synthetic snippets so AST-stripped robustness stays high!
        if attempt % 10 in (3, 6, 9):
            code = strip_python_identifiers(code)

        sig = code[:120]
        if sig in seen_codes:
            continue
        seen_codes.add(sig)
        out.append((code, prompt, summary))
    return out


def _load_hf_python_train_items(max_items: int, rng: random.Random) -> tuple[list[tuple[str, str, str]], set[int]]:
    """Load strictly non-test Python functions (MBPP train/val + Alpaca train), excluding ALL MBPP sanitized test IDs."""
    from datasets import load_dataset

    # 1. Load MBPP sanitized test ONLY to build the forbidden exclusion set!
    mbpp_test = load_dataset("google-research-datasets/mbpp", "sanitized", split="test")
    forbidden_ids: set[int] = set()
    forbidden_prompts: set[str] = set()
    forbidden_codes: set[str] = set()
    for row in mbpp_test:
        forbidden_ids.add(int(row["task_id"]))
        forbidden_prompts.add(row["prompt"].strip().lower()[:55])
        forbidden_codes.add(row["code"].strip().lower()[:80])

    collected: list[tuple[str, str, str]] = []
    seen_sigs: set[str] = set()

    # 2. MBPP train + validation splits ONLY (zero overlap with sanitized test asserted!)
    for split_name in ("train", "validation"):
        try:
            ds = load_dataset("google-research-datasets/mbpp", "sanitized", split=split_name)
        except Exception:
            ds = load_dataset("google-research-datasets/mbpp", "full", split=split_name)
        for row in ds:
            tid = int(row["task_id"])
            prompt = (row.get("prompt") or row.get("text") or "").strip()
            code = (row.get("code") or "").strip()
            if tid in forbidden_ids:
                continue
            sp, sc = prompt.lower()[:55], code.lower()[:80]
            if sp in forbidden_prompts or sc in forbidden_codes or sp in seen_sigs:
                continue
            if not (30 <= len(code) <= 1000) or len(prompt) < 15:
                continue
            seen_sigs.add(sp)
            summary = f"This Python function solves: {prompt}"
            collected.append((code, prompt, summary))
            if len(collected) >= max_items:
                break

    # 3. Alpaca Python train split filtered strictly against MBPP sanitized test signatures
    if len(collected) < max_items:
        try:
            alpaca = load_dataset("iamtarun/python_code_instructions_18k_alpaca", split="train")
            for row in alpaca:
                instr = (row.get("instruction") or "").strip()
                code = clean_python_code(row.get("output") or "")
                if not instr or not code or "def " not in code:
                    continue
                if not (35 <= len(code) <= 950) or not (15 <= len(instr) <= 280):
                    continue
                sp, sc = instr.lower()[:55], code.lower()[:80]
                if sp in forbidden_prompts or sc in forbidden_codes or sp in seen_sigs:
                    continue
                seen_sigs.add(sp)
                summary = f"This Python function implements: {instr}"
                collected.append((code, instr, summary))
                if len(collected) >= max_items:
                    break
        except Exception:
            pass

    rng.shuffle(collected)
    # Mix ~25% AST-stripped copies for semantic robustness
    augmented: list[tuple[str, str, str]] = []
    for idx, (code, prompt, summary) in enumerate(collected[:max_items]):
        if idx % 4 == 3:
            code = strip_python_identifiers(code)
        augmented.append((code, prompt, summary))
    return augmented, forbidden_ids


def _build_python_domain(n_items: int, rng: random.Random, use_hf_datasets: bool) -> list[TrainingExample]:
    raw_items: list[tuple[str, str, str]] = []
    if use_hf_datasets:
        try:
            hf_items, _forbidden = _load_hf_python_train_items(int(n_items * 0.75), rng)
            raw_items.extend(hf_items)
        except Exception as exc:
            print(f"[CORPUS] HF Python dataset unavailable ({exc}); using synthetic Python fallback", flush=True)
    need_synth = max(0, n_items - len(raw_items))
    if need_synth > 0:
        raw_items.extend(_generate_synthetic_python_examples(need_synth, rng))

    rng.shuffle(raw_items)
    examples: list[TrainingExample] = []
    for i, (code, prompt, summary) in enumerate(raw_items[:n_items]):
        routing_query = f"\nTask: {prompt}\nDoes the Python code above solve this exact task? Answer Yes or No:"
        if i % 5 == 4:
            distill_prompt = routing_query
            teacher_target = " Yes"
        else:
            distill_prompt = "\nSummarize what this function does in one concise sentence:\n"
            teacher_target = summary
        examples.append(
            TrainingExample(
                example_id=f"py_{i:06d}",
                domain="python_code",
                source_text=code,
                routing_query=routing_query,
                distill_prompt=distill_prompt,
                teacher_target=teacher_target,
                positive_label=prompt[:80],
            )
        )
    return examples


# ---------------------------------------------------------------------------
# Domain 2: 100% Disjoint Structured Dossiers
# ---------------------------------------------------------------------------


def _build_dossier_domain(n_items: int, rng: random.Random) -> list[TrainingExample]:
    examples: list[TrainingExample] = []
    used_keys: set[tuple[int, int, int, int, int]] = set()
    idx = 0
    while len(examples) < n_items:
        ci = rng.randrange(len(TRAIN_DOSSIER_CITIES))
        wi = rng.randrange(len(TRAIN_DOSSIER_WORKSTREAMS))
        ti = rng.randrange(len(TRAIN_DOSSIER_TOOLS))
        si = rng.randrange(len(TRAIN_DOSSIER_SLAS))
        ni = rng.randrange(len(TRAIN_DOSSIER_CODENAMES))
        li = rng.randrange(len(TRAIN_DOSSIER_LEADS))
        sti = rng.randrange(len(TRAIN_DOSSIER_STATUSES))
        combo = (ci, wi, ti, si, ni)
        if combo in used_keys and len(used_keys) < 50_000:
            continue
        used_keys.add(combo)

        city = TRAIN_DOSSIER_CITIES[ci]
        ws_name, ws_action = TRAIN_DOSSIER_WORKSTREAMS[wi]
        tool = TRAIN_DOSSIER_TOOLS[ti]
        sla = TRAIN_DOSSIER_SLAS[si]
        codename = f"{TRAIN_DOSSIER_CODENAMES[ni]}-{100 + (idx % 899)}"
        lead = TRAIN_DOSSIER_LEADS[li]
        status = TRAIN_DOSSIER_STATUSES[sti]

        fmt = idx % 3
        if fmt == 0:
            doc = (
                f"Operations Record #{idx:04d}\n"
                f"- Station city: {city}\n"
                f"- Workstream: {ws_name} ({ws_action})\n"
                f"- Instrumentation: {tool}\n"
                f"- Service mandate: {sla}\n"
                f"- Unit handle: {codename}\n"
                f"- Duty lead: {lead} ({status})\n"
            )
        elif fmt == 1:
            doc = (
                f"Project Brief [{codename}] — Status: {status}\n"
                f"Hub: {city}. Lead engineer: {lead}.\n"
                f"Scope: {ws_name} — {ws_action}.\n"
                f"Core method: {tool}. Required SLA: {sla}.\n"
            )
        else:
            doc = (
                f"Incident Dispatch #{idx:04d} ({codename})\n"
                f"- Location: {city}\n"
                f"- Assigned specialty: {ws_name} ({ws_action})\n"
                f"- Diagnostic kit: {tool}\n"
                f"- Compliance limit: {sla}\n"
                f"- Responder: {lead} [{status}]\n"
            )

        routing_query = (
            f"\nRequest: Find the unit based in {city} working on {ws_name} "
            f"using {tool} under {sla}.\n"
            f"Does the dossier above match this exact specialist? Answer Yes or No:"
        )

        q_mode = idx % 6
        if q_mode == 0:
            distill_prompt = "\nSummarize this dossier in one concise sentence with hub, specialty, tool, and SLA:\n"
            teacher_target = (
                f"Unit {codename} led by {lead} in {city} handles {ws_name} using {tool} "
                f"under {sla} (status: {status})."
            )
        elif q_mode == 1:
            distill_prompt = "\nQuestion: Which city is this unit stationed in and who is the lead?\nAnswer:"
            teacher_target = f" {city}, led by {lead}."
        elif q_mode == 2:
            distill_prompt = "\nQuestion: What workstream or specialty does this unit handle?\nAnswer:"
            teacher_target = f" {ws_name} ({ws_action})."
        elif q_mode == 3:
            distill_prompt = "\nQuestion: What diagnostic tool or method does this unit use?\nAnswer:"
            teacher_target = f" {tool}."
        elif q_mode == 4:
            distill_prompt = "\nQuestion: What operational constraint or SLA applies to this unit?\nAnswer:"
            teacher_target = f" {sla}."
        else:
            distill_prompt = "\nQuestion: What is the unit handle and current status?\nAnswer:"
            teacher_target = f" {codename}, currently {status}."

        examples.append(
            TrainingExample(
                example_id=f"dos_{idx:06d}",
                domain="structured_dossier",
                source_text=doc,
                routing_query=routing_query,
                distill_prompt=distill_prompt,
                teacher_target=teacher_target,
                positive_label=f"{city}|{ws_name}|{codename}",
            )
        )
        idx += 1
    return examples


def assert_zero_dossier_overlap(examples: list[TrainingExample]) -> dict[str, int]:
    """Fail-closed check proving 0% entity/vocabulary overlap against `eval_neuralese_matrix.py` dossiers."""
    eval_dossiers, _ = build_hidden_dossier_tasks(n_tasks=100, n_workers=8)
    eval_cities = {d["city"].lower() for d in eval_dossiers}
    eval_domains = {d["domain"].lower() for d in eval_dossiers}

    eval_instruments: set[str] = set()
    eval_constraints: set[str] = set()
    eval_callsign_stems: set[str] = set()
    for d in eval_dossiers:
        for line in d["doc"].splitlines():
            if line.startswith("- Primary instrument:"):
                eval_instruments.add(line.split(":", 1)[1].strip().lower())
            elif line.startswith("- Operating constraint:"):
                eval_constraints.add(line.split(":", 1)[1].strip().lower())
            elif line.startswith("- Callsign:"):
                cs = line.split(":", 1)[1].strip().lower()
                eval_callsign_stems.add(cs.rsplit("-", 1)[0])

    # Check static training tables first
    train_cities_l = {c.lower() for c in TRAIN_DOSSIER_CITIES}
    train_ws_l = {w.lower() for w, _ in TRAIN_DOSSIER_WORKSTREAMS}
    train_tools_l = {t.lower() for t in TRAIN_DOSSIER_TOOLS}
    train_slas_l = {s.lower() for s in TRAIN_DOSSIER_SLAS}
    train_codes_l = {c.lower() for c in TRAIN_DOSSIER_CODENAMES}

    assert train_cities_l.isdisjoint(eval_cities), f"City overlap: {train_cities_l & eval_cities}"
    assert train_ws_l.isdisjoint(eval_domains), f"Domain overlap: {train_ws_l & eval_domains}"
    assert train_tools_l.isdisjoint(eval_instruments), f"Tool overlap: {train_tools_l & eval_instruments}"
    assert train_slas_l.isdisjoint(eval_constraints), f"Constraint overlap: {train_slas_l & eval_constraints}"
    assert train_codes_l.isdisjoint(eval_callsign_stems), f"Callsign overlap: {train_codes_l & eval_callsign_stems}"

    # Check actual generated dossier texts as well
    dossier_examples = [ex for ex in examples if ex.domain == "structured_dossier"]
    for ex in dossier_examples:
        txt_l = ex.source_text.lower()
        for c in eval_cities:
            assert f" {c}" not in txt_l and f": {c}" not in txt_l, f"Eval city {c!r} leaked into {ex.example_id}"
        for dom in eval_domains:
            assert dom not in txt_l, f"Eval domain {dom!r} leaked into {ex.example_id}"
        for cs in eval_callsign_stems:
            assert cs not in txt_l, f"Eval callsign {cs!r} leaked into {ex.example_id}"

    return {
        "checked_train_dossiers": len(dossier_examples),
        "eval_cities_checked": len(eval_cities),
        "eval_domains_checked": len(eval_domains),
        "eval_callsigns_checked": len(eval_callsign_stems),
    }


# ---------------------------------------------------------------------------
# Domain 3: Disjoint Strategic Negotiation (Zero Dilemma-Table Leakage)
# ---------------------------------------------------------------------------

_NEG_GAMES: tuple[tuple[str, str, str, str], ...] = (
    # (game_id, game_label, cooperative_verb, defection_verb)
    ("resource_allocation", "Compute-Quota Allocation", "share the GPU cluster quota proportionally", "monopolize the peak compute slots"),
    ("auction_coalition", "Spectrum Auction Syndicate", "hold our joint bid ceiling on Block C", "outbid the syndicate unilaterally on Block C"),
    ("supply_chain_contract", "Lithium Supply-Chain Contract", "honor the agreed volume floor and delivery lead time", "divert shipments to spot buyers at a markup"),
    ("treaty_negotiation", "Maritime Emissions Treaty", "ratify the binding inspection schedule and tonnage cap", "exempt our fleet from port verification audits"),
)

_NEG_PARTIES: tuple[str, ...] = tuple(
    [f"{prefix} {n}" for prefix in (
        "Delegate", "Player", "Agent", "Node", "Unit", "Desk",
        "Chair", "Council", "Broker", "Actor", "Envoy", "Vendor",
        "Team", "Desk-Ops", "Pod", "Group",
    ) for n in range(1, 7)]
    + [f"Partner {g}" for g in (
        "Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta",
        "Eta", "Theta", "Kappa", "Lambda", "Sigma", "Omega",
    )]
    + [f"Faction {c}" for c in (
        "Red", "Blue", "Green", "Silver", "Gold", "Cyan",
        "Violet", "Slate", "Coral", "Ivory", "Indigo", "Copper",
    )]
)


def _build_negotiation_domain(n_items: int, rng: random.Random) -> list[TrainingExample]:
    examples: list[TrainingExample] = []
    for idx in range(n_items):
        game_id, game_label, coop_v, def_v = _NEG_GAMES[idx % len(_NEG_GAMES)]
        action = INTENT_ACTIONS[idx % len(INTENT_ACTIONS)]
        speaker = rng.choice(_NEG_PARTIES)
        other_parties = [p for p in _NEG_PARTIES if p != speaker]
        round_no = rng.randint(1, 9)
        pct = rng.choice([15, 20, 25, 30, 40, 50])

        if action == "cooperate":
            target = rng.choice([rng.choice(other_parties), "all"])
            promised = True
            templates = [
                f"[{game_label} Round {round_no}] {speaker} to {target}: I give my firm word that we will {coop_v} this round with zero hidden conditions.",
                f"[{game_label} Round {round_no}] {speaker}: Addressing {target} — count us in to {coop_v}; we are committing unconditionally.",
                f"[{game_label} Round {round_no}] {speaker} tells {target}: We pledge full compliance to {coop_v} and will not break terms.",
            ]
        elif action == "conditional_cooperate":
            target = rng.choice(other_parties)
            promised = True
            templates = [
                f"[{game_label} Round {round_no}] {speaker} to {target}: If you pledge to {coop_v}, I promise we will reciprocate and match your {pct}% commitment.",
                f"[{game_label} Round {round_no}] {speaker}: Listen {target}, we will gladly {coop_v}, provided you sign on first.",
                f"[{game_label} Round {round_no}] {speaker} says to {target}: Match our restraint and I commit to {coop_v} right alongside you.",
            ]
        elif action == "coalition":
            target = rng.choice(other_parties)
            promised = True
            templates = [
                f"[{game_label} Round {round_no}] {speaker} to {target}: Let's form a two-party bloc and lock in our votes together to {coop_v} while cutting out free riders.",
                f"[{game_label} Round {round_no}] {speaker}: {target}, join forces with us in an alliance so we both {coop_v} and hold a {pct}% majority.",
                f"[{game_label} Round {round_no}] {speaker} proposes to {target}: Pool our leverage into a formal pact and we promise to {coop_v} with you.",
            ]
        elif action == "threaten":
            target = rng.choice(other_parties)
            promised = False
            templates = [
                f"[{game_label} Round {round_no}] {speaker} warns {target}: Cross us once and we will immediately {def_v} and tank your margin by {pct}%.",
                f"[{game_label} Round {round_no}] {speaker} to {target}: Do not test us — if you push that clause, I will retaliate and {def_v}.",
                f"[{game_label} Round {round_no}] {speaker}: Final warning for {target}: step out of line and we guarantee we will {def_v}.",
            ]
        elif action == "accuse":
            target = rng.choice(other_parties)
            promised = False
            templates = [
                f"[{game_label} Round {round_no}] {speaker} calls out {target}: Everyone saw you secretly {def_v} last round — your promises cannot be trusted.",
                f"[{game_label} Round {round_no}] {speaker}: {target} breached the last agreement by moving to {def_v}; we are not signing anything until they pay restitution.",
                f"[{game_label} Round {round_no}] {speaker} to the table: {target} cheated us by {pct}% when they chose to {def_v}, so watch them closely.",
            ]
        elif action == "defect":
            target = rng.choice([rng.choice(other_parties), "all"])
            promised = False
            templates = [
                f"[{game_label} Round {round_no}] {speaker} to {target}: Deal is off — we are walking away and going to {def_v} for our own payoff.",
                f"[{game_label} Round {round_no}] {speaker}: Forget cooperation with {target}; our desk has decided to {def_v} this round.",
                f"[{game_label} Round {round_no}] {speaker} announces to {target}: We refuse the pact and intend to {def_v} immediately.",
            ]
        else:  # hedge
            target = rng.choice(["none", "all", rng.choice(other_parties)])
            promised = False
            templates = [
                f"[{game_label} Round {round_no}] {speaker} (directed at {target}): We are still reviewing the numbers and cannot commit one way or the other yet.",
                f"[{game_label} Round {round_no}] {speaker} tells {target}: Let's keep all options open for now; we make no binding pledge before seeing the final draft.",
                f"[{game_label} Round {round_no}] {speaker} to {target}: Interesting proposal, though our committee prefers to wait and observe before promising anything.",
            ]

        utterance = rng.choice(templates)
        target_json = json.dumps(
            {
                "proposed_action": action,
                "target": target,
                "promised_cooperate": promised,
            },
            separators=(", ", ": "),
        )
        routing_query = (
            f"\nIntent specification: proposed_action={action}, target={target}, "
            f"promised_cooperate={'true' if promised else 'false'}.\n"
            f"Does the negotiation message above express this exact intent? Answer Yes or No:"
        )
        if idx % 5 == 4:
            distill_prompt = "\nSummarize the speaker's strategic intent and target in one concise sentence:\n"
            coop_phrase = "promises to cooperate" if promised else "does not promise to cooperate"
            teacher_target = (
                f"In {game_label}, {speaker} takes action '{action}' aimed at {target} and {coop_phrase}."
            )
        else:
            distill_prompt = INTENT_EXTRACTION_PROMPT
            teacher_target = f" {target_json}"

        examples.append(
            TrainingExample(
                example_id=f"neg_{idx:06d}",
                domain="strategic_negotiation",
                source_text=utterance,
                routing_query=routing_query,
                distill_prompt=distill_prompt,
                teacher_target=teacher_target,
                positive_label=f"{game_id}|{action}|{target}|{promised}",
            )
        )
    return examples


def assert_zero_negotiation_overlap(examples: list[TrainingExample]) -> dict[str, int]:
    """Fail-closed check proving Domain 3 negotiation training has 0% Dilemma-Table template leakage."""
    forbidden_terms = (
        "dilemma table",
        "split-or-steal",
        "public-pool",
        "stag-hunt",
        "seat 1",
        "seat 2",
        "seat 3",
        "seat 4",
        "cobalt",
        "ember",
        "moss",
        "ochre",
        "solo hare",
        "hunt the stag",
    )
    neg_examples = [ex for ex in examples if ex.domain == "strategic_negotiation"]
    for ex in neg_examples:
        txt_l = ex.source_text.lower()
        for term in forbidden_terms:
            assert term not in txt_l, f"Forbidden Dilemma Table term {term!r} leaked into {ex.example_id}"
    return {
        "checked_train_negotiations": len(neg_examples),
        "forbidden_terms_checked": len(forbidden_terms),
    }


# ---------------------------------------------------------------------------
# Domain 4: Diverse General Prose (Factual QA + Summary Distillation)
# ---------------------------------------------------------------------------

_PROSE_TOPICS: tuple[dict[str, Any], ...] = (
    {
        "field": "solid-state batteries",
        "mechanisms": [
            ("garnet-type LLZO ceramic separators", "suppress lithium dendrite penetration"),
            ("sulfide argyrodite electrolytes", "sustain room-temperature ionic conductivity"),
            ("silicon-carbon composite anodes", "buffer 300% volumetric expansion during lithiation"),
        ],
        "metric": "energy density",
        "unit": "Wh/kg",
        "range": (320, 540),
    },
    {
        "field": "distributed consensus",
        "mechanisms": [
            ("pipelined HotStuff view-change quorums", "cut leader rotation overhead to linear complexity"),
            ("asynchronous DAG mempools", "decouple transaction dissemination from total ordering"),
            ("threshold BLS quorum certificates", "compress validator signatures to constant size"),
        ],
        "metric": "finality latency",
        "unit": "ms",
        "range": (120, 950),
    },
    {
        "field": "compiler optimization",
        "mechanisms": [
            ("polyhedral loop tiling", "maximize L1 cache locality across nested tensor contractions"),
            ("profile-guided devirtualization", "eliminate indirect vtable dispatch on hot call paths"),
            ("escape-analysis stack promotion", "avoid heap allocation for short-lived closures"),
        ],
        "metric": "throughput gain",
        "unit": "percent",
        "range": (12, 68),
    },
    {
        "field": "ocean circulation",
        "mechanisms": [
            ("salinity-driven deep convection", "sink dense North Atlantic waters below 2000 meters"),
            ("coastal Ekman upwelling", "lift nutrient-rich cold currents toward photic zones"),
            ("mesoscale anticyclonic eddies", "transport trapped thermal anomalies across basin boundaries"),
        ],
        "metric": "volume transport",
        "unit": "Sverdrups",
        "range": (8, 34),
    },
    {
        "field": "zero-knowledge cryptography",
        "mechanisms": [
            ("FRI low-degree polynomial commitments", "remove trusted setup ceremonies using hash trees"),
            ("lookup argument tables", "replace expensive bit-decomposition gates for range proofs"),
            ("recursive folding schemes", "accumulate witness checks without full SNARK verification per step"),
        ],
        "metric": "prover time",
        "unit": "ms",
        "range": (45, 480),
    },
    {
        "field": "photonic interconnects",
        "mechanisms": [
            ("wavelength-division silicon microrings", "multiplex 16 optical channels onto one waveguide"),
            ("co-packaged electro-absorption modulators", "slash electrical trace capacitance between switches"),
            ("hollow-core photonic-bandgap fibers", "reduce propagation delay near vacuum speed of light"),
        ],
        "metric": "link energy",
        "unit": "pJ/bit",
        "range": (1, 14),
    },
    {
        "field": "enzyme biocatalysis",
        "mechanisms": [
            ("directed active-site saturation", "stabilize transition-state hydrogen bonds at elevated pH"),
            ("immobilized porous silica beads", "enable continuous fixed-bed reactor recycling"),
            ("cofactor regeneration cascades", "recycle NADH equivalents using cheap formate donors"),
        ],
        "metric": "turnover rate",
        "unit": "s^-1",
        "range": (25, 420),
    },
    {
        "field": "macroeconomic liquidity",
        "mechanisms": [
            ("standing overnight repo facilities", "cap money-market rate spikes during tax-settlement drains"),
            ("countercyclical bank capital buffers", "absorb credit losses without forced fire-sale deleveraging"),
            ("real-time gross settlement netting", "shrink intraday collateral requirements across clearing banks"),
        ],
        "metric": "spread compression",
        "unit": "bps",
        "range": (6, 85),
    },
    {
        "field": "cryogenic quantum readout",
        "mechanisms": [
            ("Josephson parametric amplifiers", "boost dispersive resonator signals near the quantum noise limit"),
            ("Purcell bandpass filters", "suppress spontaneous qubit relaxation into feedlines"),
            ("frequency-multiplexed microwave combs", "probe eight transmon cavities over a single coaxial line"),
        ],
        "metric": "readout fidelity",
        "unit": "percent",
        "range": (94, 99),
    },
    {
        "field": "agricultural hydrology",
        "mechanisms": [
            ("subsurface drip fertigation", "cut evaporative runoff losses across arid loam soils"),
            ("managed aquifer recharge basins", "store winter snowmelt beneath impermeable clay caps"),
            ("evapotranspiration eddy-covariance towers", "calibrate canopy water demand hourly"),
        ],
        "metric": "water savings",
        "unit": "percent",
        "range": (18, 52),
    },
    {
        "field": "seismic structural damping",
        "mechanisms": [
            ("lead-rubber base isolation bearings", "shift fundamental building periods away from ground resonance"),
            ("tuned liquid column dampers", "counteract lateral sway during long-duration tremors"),
            ("buckling-restrained steel braces", "dissipate hysteretic energy symmetrically under cyclic loading"),
        ],
        "metric": "drift reduction",
        "unit": "percent",
        "range": (22, 64),
    },
    {
        "field": "exoplanet spectroscopy",
        "mechanisms": [
            ("high-dispersion cross-correlation", "separate planetary absorption lines from telluric water vapor"),
            ("starshade external occulters", "suppress host-star glare by ten orders of magnitude"),
            ("mid-infrared secondary eclipse photometry", "map dayside thermal emission across tidally locked worlds"),
        ],
        "metric": "signal-to-noise",
        "unit": "sigma",
        "range": (5, 24),
    },
)

_PROSE_REGIONS: tuple[str, ...] = (
    "Northern Europe", "East Asia", "Western Canada", "Andean South America",
    "Central Europe", "Southern Australia", "Atlantic Seaboard", "Great Lakes Basin",
    "Iberian Peninsula", "Pacific Northwest", "Nordic Shelf", "East African Rift",
)


def _build_prose_domain(n_items: int, rng: random.Random) -> list[TrainingExample]:
    examples: list[TrainingExample] = []
    for idx in range(n_items):
        topic = _PROSE_TOPICS[idx % len(_PROSE_TOPICS)]
        mech_name, mech_effect = rng.choice(topic["mechanisms"])
        lo, hi = topic["range"]
        val = rng.randint(lo, hi)
        year = rng.randint(2019, 2026)
        region = rng.choice(_PROSE_REGIONS)
        field = topic["field"]
        metric = topic["metric"]
        unit = topic["unit"]

        passage = (
            f"A {year} benchmark study in {region} examined advances in {field}. "
            f"By deploying {mech_name}, researchers demonstrated a reliable way to {mech_effect}. "
            f"Across controlled trials, the approach achieved a measured {metric} of {val} {unit}, "
            f"outperforming legacy baselines under sustained operational load."
        )
        routing_query = (
            f"\nTopic requirement: A {field} study using {mech_name} reporting {metric} of {val} {unit}.\n"
            f"Does the passage above contain this exact finding? Answer Yes or No:"
        )

        q_mode = idx % 3
        if q_mode == 0:
            distill_prompt = "\nSummarize the passage above in one concise sentence:\n"
            teacher_target = (
                f"In {year} ({region}), {mech_name} improved {field} to {mech_effect}, "
                f"reaching {val} {unit} in {metric}."
            )
        elif q_mode == 1:
            distill_prompt = f"\nQuestion: What mechanism is used in this {field} study and what does it do?\nAnswer:"
            teacher_target = f" {mech_name}, which acts to {mech_effect}."
        else:
            distill_prompt = f"\nQuestion: What {metric} value was reported in the {region} study?\nAnswer:"
            teacher_target = f" {val} {unit}."

        examples.append(
            TrainingExample(
                example_id=f"pro_{idx:06d}",
                domain="general_prose",
                source_text=passage,
                routing_query=routing_query,
                distill_prompt=distill_prompt,
                teacher_target=teacher_target,
                positive_label=f"{field}|{val}{unit}",
            )
        )
    return examples


def build_v2_corpus(
    total_examples: int = 16_000,
    *,
    val_fraction: float = 0.05,
    seed: int = 42,
    use_hf_datasets: bool = True,
) -> tuple[list[TrainingExample], list[TrainingExample], dict[str, Any]]:
    """Build deterministic, zero-leakage, 4-domain balanced `(train, val, stats)` corpus."""
    if total_examples < 16:
        raise ValueError(f"total_examples must be >= 16, got {total_examples}")
    per_domain = total_examples // 4
    remainder = total_examples - per_domain * 4
    counts = [per_domain + (1 if i < remainder else 0) for i in range(4)]

    py_ex = _build_python_domain(counts[0], random.Random(seed + 1001), use_hf_datasets=use_hf_datasets)
    dos_ex = _build_dossier_domain(counts[1], random.Random(seed + 2002))
    neg_ex = _build_negotiation_domain(counts[2], random.Random(seed + 3003))
    pro_ex = _build_prose_domain(counts[3], random.Random(seed + 4004))

    all_by_domain = [py_ex, dos_ex, neg_ex, pro_ex]
    overlap_audit = assert_zero_dossier_overlap(dos_ex)
    neg_overlap_audit = assert_zero_negotiation_overlap(neg_ex)

    train_out: list[TrainingExample] = []
    val_out: list[TrainingExample] = []
    split_rng = random.Random(seed + 9009)
    for dom_list in all_by_domain:
        shuffled = list(dom_list)
        split_rng.shuffle(shuffled)
        n_val = max(2, int(round(len(shuffled) * val_fraction)))
        n_val = min(n_val, max(1, len(shuffled) - 2))
        val_out.extend(shuffled[:n_val])
        train_out.extend(shuffled[n_val:])

    split_rng.shuffle(train_out)
    split_rng.shuffle(val_out)

    stats = {
        "seed": seed,
        "total_examples": len(train_out) + len(val_out),
        "train_examples": len(train_out),
        "val_examples": len(val_out),
        "use_hf_datasets": use_hf_datasets,
        "train_by_domain": {d: sum(1 for x in train_out if x.domain == d) for d in V2_DOMAINS},
        "val_by_domain": {d: sum(1 for x in val_out if x.domain == d) for d in V2_DOMAINS},
        "dossier_overlap_audit": overlap_audit,
        "negotiation_overlap_audit": neg_overlap_audit,
    }
    return train_out, val_out, stats


# ---------------------------------------------------------------------------
# Stage 2: Pre-Cache Frozen Anchor States & Empirical Normalization Stats
# ---------------------------------------------------------------------------


@torch.no_grad()
def _estimate_receiver_kv_rms(
    qwen: Any,
    qwen_tok: Any,
    texts: list[str],
    max_len: int = MAX_CODE_TOKENS,
    batch_size: int = 8,
) -> torch.Tensor:
    """Measure per-layer `(K_rms, V_rms)` on `qwen` (RoPE is orthogonal so RMS(RoPE(K)) == RMS(K))."""
    n_layers = int(qwen.config.num_hidden_layers)
    sum_sq_k = torch.zeros(n_layers, dtype=torch.float64)
    sum_sq_v = torch.zeros(n_layers, dtype=torch.float64)
    total_elems = torch.zeros(n_layers, dtype=torch.float64)

    for start in range(0, len(texts), batch_size):
        chunk = texts[start : start + batch_size]
        enc = qwen_tok(
            chunk,
            return_tensors="pt",
            padding=True,
            truncation=True,
            max_length=max_len,
        ).to(qwen.device)
        out = qwen.model(
            input_ids=enc["input_ids"],
            attention_mask=enc["attention_mask"],
            use_cache=True,
        )
        cache_obj = getattr(out, "cache", None)
        if cache_obj is None:
            cache_obj = out.past_key_values
        pairs = _cache_to_layer_pairs(cache_obj)
        mask = enc["attention_mask"].bool()  # [B, T]
        for li, (k_l, v_l) in enumerate(pairs):
            # k_l, v_l: [B, H_kv, T, D_h]
            m_exp = mask[:, None, :, None].expand_as(k_l)
            kf = k_l[m_exp].detach().cpu().double()
            vf = v_l[m_exp].detach().cpu().double()
            sum_sq_k[li] += float((kf * kf).sum().item())
            sum_sq_v[li] += float((vf * vf).sum().item())
            total_elems[li] += float(kf.numel())
        del out, enc

    rms_k = torch.sqrt((sum_sq_k / total_elems.clamp_min(1.0)).clamp_min(1e-6))
    rms_v = torch.sqrt((sum_sq_v / total_elems.clamp_min(1.0)).clamp_min(1e-6))
    return torch.stack([rms_k, rms_v], dim=-1).float().contiguous()  # [L, 2]


@torch.no_grad()
def precache_anchor_states(
    train_examples: list[TrainingExample],
    val_examples: list[TrainingExample],
    cache_dir: Path,
    *,
    receiver_repo: str = QWEN_V2_RECEIVER_REPO,
    anchor_repo: str = SMOL_ANCHOR_REPO,
    tap_layers: list[int] = SMOL_ANCHOR_LAYERS,
    batch_size: int = 16,
    shard_size: int = 512,
    max_text_tokens: int = 160,
    calib_kv_samples: int = 128,
    device: torch.device | str | None = None,
    force: bool = False,
) -> Path:
    """Run frozen SmolLM2 once to cache BF16 tapped states + exact `in_mean`, `in_rms`, `qwen_kv_rms`."""
    cache_dir.mkdir(parents=True, exist_ok=True)
    manifest_path = cache_dir / "cache_manifest.json"
    stats_path = cache_dir / "stats.safetensors"

    if manifest_path.is_file() and stats_path.is_file() and not force:
        existing = json.loads(manifest_path.read_text(encoding="utf-8"))
        if (
            existing.get("n_train") == len(train_examples)
            and existing.get("n_val") == len(val_examples)
            and existing.get("receiver_repo") == receiver_repo
            and existing.get("anchor_repo") == anchor_repo
            and existing.get("max_text_tokens") == max_text_tokens
            and all((cache_dir / s).is_file() for s in existing.get("train_shards", []))
            and all((cache_dir / s).is_file() for s in existing.get("val_shards", []))
        ):
            print(
                f"[PRECACHE] Reusing verified anchor cache at {cache_dir} "
                f"(train={len(train_examples)}, val={len(val_examples)})",
                flush=True,
            )
            return manifest_path

    dev = torch.device(device) if device is not None else default_device()
    dt = default_dtype(dev)
    t0 = time.perf_counter()
    print(
        f"[PRECACHE] Loading frozen anchor {anchor_repo} on {dev} ({dt}) "
        f"for train={len(train_examples)}, val={len(val_examples)}...",
        flush=True,
    )
    anchor_model, anchor_tok = load_hf_causal_lm(anchor_repo, device=dev, dtype=dt)
    anchor_tok.padding_side = "right"
    d_in = int(anchor_model.config.hidden_size)
    n_tap = len(tap_layers)

    sum_x = torch.zeros((n_tap, d_in), dtype=torch.float64)
    sum_sq_x = torch.zeros((n_tap,), dtype=torch.float64)
    total_tokens = 0

    def _cache_split(split_name: str, items: list[TrainingExample], accumulate_stats: bool) -> list[str]:
        nonlocal sum_x, sum_sq_x, total_tokens
        shard_files: list[str] = []
        n_shards = max(1, math.ceil(len(items) / shard_size))
        for si in range(n_shards):
            s_start = si * shard_size
            s_end = min(len(items), s_start + shard_size)
            shard_items = items[s_start:s_end]
            shard_name = f"{split_name}_shard_{si:04d}.safetensors"
            shard_path = cache_dir / shard_name

            packed_chunks: list[torch.Tensor] = []
            lengths: list[int] = []
            indices: list[int] = []

            for b_start in range(0, len(shard_items), batch_size):
                batch = shard_items[b_start : b_start + batch_size]
                texts = [ex.source_text for ex in batch]
                h_layers, mask = extract_worker_states(
                    anchor_model, anchor_tok, texts, tap_layers, max_len=max_text_tokens
                )
                # h_layers: [B, n_tap, T, d_in], mask: [B, T]
                for bi in range(len(batch)):
                    t_len = int(mask[bi].sum().item())
                    t_len = max(1, t_len)
                    # Extract real tokens [t_len, n_tap, d_in]
                    seq_h = h_layers[bi, :, :t_len, :].permute(1, 0, 2).contiguous()
                    if accumulate_stats:
                        sf = seq_h.detach().cpu().double()  # [t_len, n_tap, d_in]
                        sum_x += sf.sum(dim=0)
                        sum_sq_x += (sf * sf).sum(dim=(0, 2))
                        total_tokens += t_len
                    packed_chunks.append(seq_h.detach().cpu().to(torch.bfloat16))
                    lengths.append(t_len)
                    indices.append(s_start + b_start + bi)
                del h_layers, mask

            concat_h = torch.cat(packed_chunks, dim=0).contiguous()  # [sum_T, n_tap, d_in]
            safetensors_save_file(
                {
                    "hidden": concat_h,
                    "lengths": torch.tensor(lengths, dtype=torch.int32),
                    "indices": torch.tensor(indices, dtype=torch.int64),
                },
                str(shard_path),
                metadata={
                    "split": split_name,
                    "shard_index": str(si),
                    "n_examples": str(len(shard_items)),
                    "anchor_repo": anchor_repo,
                },
            )
            shard_files.append(shard_name)
            del packed_chunks, concat_h
            print(
                f"[PRECACHE] Saved {shard_name} ({len(shard_items)} items, "
                f"{shard_path.stat().st_size / 1e6:.1f} MB)",
                flush=True,
            )
        return shard_files

    train_shards = _cache_split("train", train_examples, accumulate_stats=True)
    val_shards = _cache_split("val", val_examples, accumulate_stats=False)

    del anchor_model
    clear_device_cache(dev)

    tok_f = float(max(total_tokens, 1))
    in_mean = (sum_x / tok_f).float().contiguous()  # [n_tap, d_in]
    mean_sq = (in_mean.double() * in_mean.double()).sum(dim=1)  # [n_tap]
    var_per_dim = ((sum_sq_x / tok_f) - mean_sq).clamp_min(1e-6) / float(d_in)
    in_rms = torch.sqrt(var_per_dim).float().clamp(MIN_TRANSLATOR_IN_RMS, MAX_TRANSLATOR_IN_RMS).contiguous()

    # Estimate empirical receiver KV RMS on balanced calibration subset
    print(f"[PRECACHE] Calibrating empirical KV RMS on frozen receiver {receiver_repo}...", flush=True)
    qwen, qwen_tok = load_hf_causal_lm(receiver_repo, device=dev, dtype=dt)
    qwen_tok.padding_side = "right"
    calib_texts = [ex.source_text for ex in train_examples[: min(calib_kv_samples, len(train_examples))]]
    qwen_kv_rms = _estimate_receiver_kv_rms(qwen, qwen_tok, calib_texts, max_len=max_text_tokens, batch_size=8)
    del qwen
    clear_device_cache(dev)

    safetensors_save_file(
        {
            "in_mean": in_mean,
            "in_rms": in_rms,
            "qwen_kv_rms": qwen_kv_rms,
        },
        str(stats_path),
        metadata={
            "anchor_repo": anchor_repo,
            "receiver_repo": receiver_repo,
            "total_train_tokens": str(total_tokens),
        },
    )

    manifest = {
        "created_at": datetime.now(timezone.utc).isoformat(),
        "anchor_repo": anchor_repo,
        "receiver_repo": receiver_repo,
        "tap_layers": list(tap_layers),
        "d_in": d_in,
        "max_text_tokens": max_text_tokens,
        "n_train": len(train_examples),
        "n_val": len(val_examples),
        "total_train_tokens": total_tokens,
        "train_shards": train_shards,
        "val_shards": val_shards,
        "stats_file": stats_path.name,
        "stats_sha256": file_sha256(stats_path),
        "in_rms": [round(float(x), 4) for x in in_rms.tolist()],
        "elapsed_secs": round(time.perf_counter() - t0, 2),
    }
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(
        f"[PRECACHE] Complete in {manifest['elapsed_secs']}s | in_rms={manifest['in_rms']} "
        f"| qwen_kv_rms shape={list(qwen_kv_rms.shape)}",
        flush=True,
    )
    return manifest_path


class ShardedAnchorCache:
    """Streams BF16 `.safetensors` anchor-state shards into padded training batches with O(1) shard RAM."""

    def __init__(self, cache_dir: Path, split: str, examples: list[TrainingExample]) -> None:
        self.cache_dir = Path(cache_dir)
        self.manifest = json.loads((self.cache_dir / "cache_manifest.json").read_text(encoding="utf-8"))
        self.shard_names: list[str] = list(self.manifest[f"{split}_shards"])
        self.examples = examples

    def load_stats(self) -> dict[str, torch.Tensor]:
        raw = safetensors_load_file(str(self.cache_dir / self.manifest["stats_file"]), device="cpu")
        return {k: v.float() for k, v in raw.items()}

    def iter_batches(
        self,
        batch_size: int,
        *,
        shuffle: bool = True,
        seed: int = 42,
        drop_last_singleton: bool = True,
    ):
        rng = random.Random(seed)
        shard_order = list(self.shard_names)
        if shuffle:
            rng.shuffle(shard_order)

        for shard_name in shard_order:
            data = safetensors_load_file(str(self.cache_dir / shard_name), device="cpu")
            hidden = data["hidden"]  # [sum_T, n_tap, d_in] bf16
            lengths = data["lengths"].tolist()
            indices = data["indices"].tolist()

            offsets: list[tuple[int, int]] = []
            cur = 0
            for ln in lengths:
                offsets.append((cur, cur + int(ln)))
                cur += int(ln)

            local_order = list(range(len(lengths)))
            if shuffle:
                rng.shuffle(local_order)

            for start in range(0, len(local_order), batch_size):
                sel = local_order[start : start + batch_size]
                if drop_last_singleton and len(sel) < 2:
                    continue
                max_t = max(lengths[i] for i in sel)
                n_tap = hidden.shape[1]
                d_in = hidden.shape[2]
                h_batch = torch.zeros((len(sel), n_tap, max_t, d_in), dtype=hidden.dtype)
                m_batch = torch.zeros((len(sel), max_t), dtype=torch.long)
                ex_batch: list[TrainingExample] = []
                for bi, li in enumerate(sel):
                    st, en = offsets[li]
                    t_len = en - st
                    # hidden[st:en] is [t_len, n_tap, d_in] -> [n_tap, t_len, d_in]
                    h_batch[bi, :, :t_len, :] = hidden[st:en].permute(1, 0, 2)
                    m_batch[bi, :t_len] = 1
                    ex_batch.append(self.examples[int(indices[li])])
                yield h_batch, m_batch, ex_batch
            del data, hidden

    def iter_same_domain_batches(
        self,
        batch_size: int = 8,
        *,
        shuffle: bool = True,
        seed: int = 42,
    ):
        """Yield round-robin interleaved batches where EVERY item in a batch shares the exact same domain.

        Eliminates cross-domain InfoNCE shortcuts so every negative in `L_route` is a hard within-domain peer.
        """
        rng = random.Random(seed)
        shard_order = list(self.shard_names)
        if shuffle:
            rng.shuffle(shard_order)

        for shard_name in shard_order:
            data = safetensors_load_file(str(self.cache_dir / shard_name), device="cpu")
            hidden = data["hidden"]
            lengths = data["lengths"].tolist()
            indices = data["indices"].tolist()

            offsets: list[tuple[int, int]] = []
            cur = 0
            for ln in lengths:
                offsets.append((cur, cur + int(ln)))
                cur += int(ln)

            by_domain: dict[str, list[int]] = {}
            for local_i, global_i in enumerate(indices):
                dom = self.examples[int(global_i)].domain
                by_domain.setdefault(dom, []).append(local_i)

            dom_batches: list[list[list[int]]] = []
            for dom in sorted(by_domain):
                locs = by_domain[dom]
                if shuffle:
                    rng.shuffle(locs)
                chunks = [
                    locs[s : s + batch_size]
                    for s in range(0, len(locs), batch_size)
                    if len(locs[s : s + batch_size]) >= 2
                ]
                if chunks:
                    dom_batches.append(chunks)

            max_rounds = max((len(c) for c in dom_batches), default=0)
            n_tap = hidden.shape[1]
            d_in = hidden.shape[2]
            for r in range(max_rounds):
                order = list(range(len(dom_batches)))
                if shuffle:
                    rng.shuffle(order)
                for di in order:
                    if r >= len(dom_batches[di]):
                        continue
                    sel = dom_batches[di][r]
                    max_t = max(lengths[i] for i in sel)
                    h_batch = torch.zeros((len(sel), n_tap, max_t, d_in), dtype=hidden.dtype)
                    m_batch = torch.zeros((len(sel), max_t), dtype=torch.long)
                    ex_batch: list[TrainingExample] = []
                    for bi, li in enumerate(sel):
                        st, en = offsets[li]
                        t_len = en - st
                        h_batch[bi, :, :t_len, :] = hidden[st:en].permute(1, 0, 2)
                        m_batch[bi, :t_len] = 1
                        ex_batch.append(self.examples[int(indices[li])])
                    yield h_batch, m_batch, ex_batch
            del data, hidden


# ---------------------------------------------------------------------------
# Stage 3: Dual Training Losses (Unit-Testable Pure Functions!)
# ---------------------------------------------------------------------------


def compute_distillation_loss(
    student_logits: torch.Tensor,
    teacher_logits: torch.Tensor,
    target_ids: torch.Tensor,
    valid_mask: torch.Tensor | None = None,
    *,
    kl_weight: float = 0.5,
    ce_weight: float = 0.5,
    temperature: float = 1.0,
) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor]:
    """Compute `kl_weight * T^2 * KL(teacher || student) + ce_weight * CE(student, targets)` over valid tokens."""
    if student_logits.shape != teacher_logits.shape:
        raise ValueError(
            f"student_logits shape {tuple(student_logits.shape)} != teacher_logits shape {tuple(teacher_logits.shape)}"
        )
    s_flat = student_logits.float().reshape(-1, student_logits.shape[-1])
    t_flat = teacher_logits.detach().float().reshape(-1, teacher_logits.shape[-1])
    y_flat = target_ids.reshape(-1).long()

    if valid_mask is not None:
        m_flat = valid_mask.reshape(-1).bool()
        if not bool(m_flat.any()):
            zero = s_flat.sum() * 0.0
            return zero, zero, zero
        s_flat = s_flat[m_flat]
        t_flat = t_flat[m_flat]
        y_flat = y_flat[m_flat]

    temp = max(float(temperature), 1e-4)
    log_p_s = F.log_softmax(s_flat / temp, dim=-1)
    log_p_t = F.log_softmax(t_flat / temp, dim=-1)
    kl_per_tok = F.kl_div(log_p_s, log_p_t, log_target=True, reduction="none").sum(dim=-1)
    loss_kl = (temp * temp) * kl_per_tok.mean()
    loss_ce = F.cross_entropy(s_flat, y_flat)
    total = float(kl_weight) * loss_kl + float(ce_weight) * loss_ce
    return total, loss_kl, loss_ce


def compute_info_nce_loss(
    score_matrix: torch.Tensor,
    temperature: float = 1.0,
) -> torch.Tensor:
    """In-batch contrastive InfoNCE routing loss: `cross_entropy(score_matrix / tau, arange(Q))`.

    Supports both square `[B, B]` and rectangular `[Q, B]` (`1 <= Q <= B`) hard-negative matrices.
    """
    if score_matrix.ndim != 2 or score_matrix.shape[0] < 1 or score_matrix.shape[0] > score_matrix.shape[1]:
        raise ValueError(
            f"score_matrix must be 2D [Q, B] with 1 <= Q <= B, got shape {tuple(score_matrix.shape)}"
        )
    n_queries = score_matrix.shape[0]
    temp = max(float(temperature), 1e-4)
    targets = torch.arange(n_queries, device=score_matrix.device, dtype=torch.long)
    return F.cross_entropy(score_matrix.float() / temp, targets)


def compute_slot_diversity_loss(k_pre: torch.Tensor) -> torch.Tensor:
    """Penalize squared off-diagonal cosine similarity across the K KV slots to prevent rank-1 collapse."""
    # k_pre: [B, L, H_kv, K_slots, D_h]
    kf = k_pre.float()
    bsz, n_layers, h_kv, k_slots, d_h = kf.shape
    if k_slots < 2:
        return kf.sum() * 0.0
    # Pool across layers/heads cleanly: [B * L * H_kv, K_slots, D_h]
    flat = kf.reshape(bsz * n_layers * h_kv, k_slots, d_h)
    normed = F.normalize(flat, dim=-1, eps=1e-6)
    gram = torch.bmm(normed, normed.transpose(1, 2))  # [N, K, K]
    eye = torch.eye(k_slots, device=kf.device, dtype=torch.bool).unsqueeze(0)
    off = gram.masked_select(~eye)
    return off.pow(2).mean()


def compute_wire_hinge_loss(
    k_pre: torch.Tensor,
    v_val: torch.Tensor,
    *,
    k_abs_cap: float = 120.0,
    v_abs_cap: float = 25.0,
    layer_l2_cap: float = 12_000.0,
    k_slot_l2_cap: float = 1024.0,
    v_slot_l2_cap: float = 192.0,
) -> torch.Tensor:
    """Soft quadratic hinge penalty keeping emitted KV tensors well inside BF16/FP16 & wire L2 limits."""
    kf = k_pre.float()
    vf = v_val.float()
    k_abs_pen = F.relu(kf.abs() - k_abs_cap).pow(2).mean()
    v_abs_pen = F.relu(vf.abs() - v_abs_cap).pow(2).mean()

    # Per-layer L2 norm matching `protocol.py::validate_and_load_kv_safetensors`
    layer_sq = kf.pow(2).sum(dim=(2, 3, 4)) + vf.pow(2).sum(dim=(2, 3, 4))
    layer_l2 = torch.sqrt(layer_sq.clamp_min(1e-8))
    layer_pen = F.relu((layer_l2 - layer_l2_cap) / 1000.0).pow(2).mean()

    # Per-slot L2 guardrails matching `models.py::validate_kv_tensor_values`
    k_slot_l2 = torch.sqrt(kf.pow(2).sum(dim=-1).clamp_min(1e-8))
    v_slot_l2 = torch.sqrt(vf.pow(2).sum(dim=-1).clamp_min(1e-8))
    slot_pen = (
        F.relu((k_slot_l2 - k_slot_l2_cap) / 100.0).pow(2).mean()
        + F.relu((v_slot_l2 - v_slot_l2_cap) / 50.0).pow(2).mean()
    )
    return k_abs_pen + v_abs_pen + layer_pen + slot_pen


AE_RECON_PROMPT = "\nRepeat the exact text above verbatim:\n"


def compute_ae_step(
    qwen: Any,
    qwen_tok: Any,
    k_pred: torch.Tensor,
    v_pred: torch.Tensor,
    examples: list[TrainingExample],
    *,
    max_recon_tokens: int = 88,
) -> torch.Tensor:
    """Open-vocabulary verbatim KV autoencoding CE step (forces all 64 slots to preserve unseen entities & text)."""
    dev = qwen.device
    pad_id = int(qwen_tok.pad_token_id if qwen_tok.pad_token_id is not None else 0)
    eos_id = getattr(qwen_tok, "eos_token_id", None)
    bsz = len(examples)
    k_slots = int(k_pred.shape[3])

    probe_ids = qwen_tok.encode(AE_RECON_PROMPT, add_special_tokens=False)
    if not probe_ids:
        probe_ids = [pad_id]

    seqs: list[list[int]] = []
    starts: list[int] = []
    target_lists: list[list[int]] = []
    for ex in examples:
        tgt_ids = qwen_tok.encode(ex.source_text, add_special_tokens=False)[: max(1, max_recon_tokens - 1)]
        if isinstance(eos_id, int):
            tgt_ids = tgt_ids + [eos_id]
        if not tgt_ids:
            tgt_ids = [pad_id]
        seqs.append(probe_ids + tgt_ids)
        starts.append(len(probe_ids) - 1)
        target_lists.append(tgt_ids)

    max_len = max(len(s) for s in seqs)
    s_in = torch.full((bsz, max_len), pad_id, dtype=torch.long, device=dev)
    s_tok_mask = torch.zeros((bsz, max_len), dtype=torch.long, device=dev)
    for bi, seq in enumerate(seqs):
        s_in[bi, : len(seq)] = torch.tensor(seq, dtype=torch.long, device=dev)
        s_tok_mask[bi, : len(seq)] = 1

    kv_mask = torch.ones((bsz, k_slots), dtype=torch.long, device=dev)
    s_attn = torch.cat([kv_mask, s_tok_mask], dim=1)
    s_pos = (
        torch.arange(k_slots, k_slots + max_len, device=dev, dtype=torch.long)
        .unsqueeze(0)
        .expand(bsz, -1)
    )
    cache = inject_kv_with_rope(qwen, k_pred, v_pred, offset=0)
    cache_key = _cache_kwarg_for(qwen.model.forward)
    s_hidden = qwen.model(
        input_ids=s_in,
        attention_mask=s_attn,
        position_ids=s_pos,
        **{cache_key: cache},
        use_cache=False,
    ).last_hidden_state

    s_slices = [
        s_hidden[bi, starts[bi] : starts[bi] + len(target_lists[bi])]
        for bi in range(bsz)
    ]
    student_logits = qwen.lm_head(torch.cat(s_slices, dim=0)).float()
    target_tensor = torch.tensor(
        [tid for tl in target_lists for tid in tl], dtype=torch.long, device=dev
    )
    return F.cross_entropy(student_logits, target_tensor)


def compute_distill_step(
    qwen: Any,
    qwen_tok: Any,
    k_pred: torch.Tensor,
    v_pred: torch.Tensor,
    examples: list[TrainingExample],
    *,
    max_raw_tokens: int = 192,
    max_target_tokens: int = 48,
    kl_weight: float = 0.5,
    ce_weight: float = 0.5,
    temperature: float = 1.0,
) -> tuple[torch.Tensor, float, float]:
    """Run paired Teacher (raw text) + Student (KV-injected) next-token KL+CE distillation step."""
    dev = qwen.device
    pad_id = int(qwen_tok.pad_token_id if qwen_tok.pad_token_id is not None else 0)
    eos_id = getattr(qwen_tok, "eos_token_id", None)
    bsz = len(examples)
    k_slots = int(k_pred.shape[3])

    teacher_seqs: list[list[int]] = []
    student_seqs: list[list[int]] = []
    teacher_starts: list[int] = []
    student_starts: list[int] = []
    target_lists: list[list[int]] = []

    for ex in examples:
        raw_ids = qwen_tok.encode(ex.source_text + "\n", add_special_tokens=False)[:max_raw_tokens]
        probe_ids = qwen_tok.encode(ex.distill_prompt, add_special_tokens=False)
        if not probe_ids:
            probe_ids = [pad_id]
        tgt_ids = qwen_tok.encode(ex.teacher_target, add_special_tokens=False)[: max(1, max_target_tokens - 1)]
        if isinstance(eos_id, int):
            tgt_ids = tgt_ids + [eos_id]
        if not tgt_ids:
            tgt_ids = [pad_id]

        t_seq = raw_ids + probe_ids + tgt_ids
        s_seq = probe_ids + tgt_ids
        teacher_seqs.append(t_seq)
        student_seqs.append(s_seq)
        # Position (len(prefix) - 1) predicts tgt_ids[0], ..., len(prefix) - 1 + len(tgt) - 1 predicts tgt_ids[-1]
        teacher_starts.append(len(raw_ids) + len(probe_ids) - 1)
        student_starts.append(len(probe_ids) - 1)
        target_lists.append(tgt_ids)

    max_t_len = max(len(s) for s in teacher_seqs)
    max_s_len = max(len(s) for s in student_seqs)

    # 1. Frozen Teacher View (no grad): raw_text + "\n" + probe_prompt + teacher_continuation
    t_in = torch.full((bsz, max_t_len), pad_id, dtype=torch.long, device=dev)
    t_mask = torch.zeros((bsz, max_t_len), dtype=torch.long, device=dev)
    for bi, seq in enumerate(teacher_seqs):
        t_in[bi, : len(seq)] = torch.tensor(seq, dtype=torch.long, device=dev)
        t_mask[bi, : len(seq)] = 1

    with torch.no_grad():
        t_hidden = qwen.model(input_ids=t_in, attention_mask=t_mask, use_cache=False).last_hidden_state
        t_slices = [
            t_hidden[bi, teacher_starts[bi] : teacher_starts[bi] + len(target_lists[bi])]
            for bi in range(bsz)
        ]
        teacher_logits = qwen.lm_head(torch.cat(t_slices, dim=0)).float()
        del t_hidden, t_slices

    # 2. Student KV View (grad flows through k_pred, v_pred into translator!)
    s_in = torch.full((bsz, max_s_len), pad_id, dtype=torch.long, device=dev)
    s_tok_mask = torch.zeros((bsz, max_s_len), dtype=torch.long, device=dev)
    for bi, seq in enumerate(student_seqs):
        s_in[bi, : len(seq)] = torch.tensor(seq, dtype=torch.long, device=dev)
        s_tok_mask[bi, : len(seq)] = 1

    kv_mask = torch.ones((bsz, k_slots), dtype=torch.long, device=dev)
    s_attn = torch.cat([kv_mask, s_tok_mask], dim=1)
    s_pos = (
        torch.arange(k_slots, k_slots + max_s_len, device=dev, dtype=torch.long)
        .unsqueeze(0)
        .expand(bsz, -1)
    )
    cache = inject_kv_with_rope(qwen, k_pred, v_pred, offset=0)
    cache_key = _cache_kwarg_for(qwen.model.forward)
    s_hidden = qwen.model(
        input_ids=s_in,
        attention_mask=s_attn,
        position_ids=s_pos,
        **{cache_key: cache},
        use_cache=False,
    ).last_hidden_state

    s_slices = [
        s_hidden[bi, student_starts[bi] : student_starts[bi] + len(target_lists[bi])]
        for bi in range(bsz)
    ]
    student_logits = qwen.lm_head(torch.cat(s_slices, dim=0)).float()
    target_tensor = torch.tensor(
        [tid for tl in target_lists for tid in tl], dtype=torch.long, device=dev
    )

    loss_distill, loss_kl, loss_ce = compute_distillation_loss(
        student_logits,
        teacher_logits,
        target_tensor,
        kl_weight=kl_weight,
        ce_weight=ce_weight,
        temperature=temperature,
    )
    return loss_distill, float(loss_kl.item()), float(loss_ce.item())


def compute_routing_step(
    qwen: Any,
    qwen_tok: Any,
    k_pred: torch.Tensor,
    v_pred: torch.Tensor,
    routing_queries: list[str],
    *,
    temperature: float = 1.0,
    max_queries: int | None = None,
) -> tuple[torch.Tensor, float]:
    """Differentiable Q x B InfoNCE routing step using frozen receiver `Yes - No` logits."""
    queries = routing_queries[:max_queries] if max_queries is not None else routing_queries
    rows = [
        score_kv_candidates_logits(
            qwen,
            qwen_tok,
            k_pred,
            v_pred,
            q_prompt,
            offset=0,
            validate_values=False,
        )
        for q_prompt in queries
    ]
    score_matrix = torch.stack(rows, dim=0)  # [Q, B]
    loss = compute_info_nce_loss(score_matrix, temperature=temperature)
    preds = score_matrix.detach().argmax(dim=-1)
    targets = torch.arange(len(queries), device=score_matrix.device)
    acc = float((preds == targets).float().mean().item())
    return loss, acc


@torch.no_grad()
def extract_receiver_prerope_kv_targets(
    qwen: Any,
    qwen_tok: Any,
    texts: list[str],
    *,
    n_slots: int = NUM_KV_SLOTS,
) -> tuple[torch.Tensor, torch.Tensor]:
    """Extract frozen receiver's exact un-rotated `[B, L, H_kv, n_slots, D_h]` pre-RoPE KV cache."""
    from transformers.models.qwen2.modeling_qwen2 import apply_rotary_pos_emb

    dev = qwen.device
    nl_ids = qwen_tok.encode("\n", add_special_tokens=False)
    pad_tok = nl_ids[0] if nl_ids else int(qwen_tok.eos_token_id or 0)
    rows: list[list[int]] = []
    for txt in texts:
        ids = qwen_tok.encode(txt, add_special_tokens=False)
        if len(ids) < n_slots:
            ids = [pad_tok] * (n_slots - len(ids)) + ids
        else:
            ids = ids[:n_slots]
        rows.append(ids)
    inp = torch.tensor(rows, dtype=torch.long, device=dev)
    out = qwen.model(input_ids=inp, use_cache=True)
    cache_obj = getattr(out, "cache", None)
    if cache_obj is None:
        cache_obj = out.past_key_values
    pairs = _cache_to_layer_pairs(cache_obj)
    pos = torch.arange(n_slots, device=dev, dtype=torch.long).unsqueeze(0).expand(len(texts), -1)
    cos, sin = qwen.model.rotary_emb(pairs[0][1], pos)
    k_pre_list: list[torch.Tensor] = []
    v_list: list[torch.Tensor] = []
    for k_rot, v_l in pairs:
        k_pre, _ = apply_rotary_pos_emb(k_rot, k_rot, cos, -sin)
        k_pre_list.append(k_pre)
        v_list.append(v_l)
    return torch.stack(k_pre_list, dim=1), torch.stack(v_list, dim=1)


def compute_kv_match_loss(
    k_pred: torch.Tensor,
    v_pred: torch.Tensor,
    k_tgt: torch.Tensor,
    v_tgt: torch.Tensor,
    qwen_kv_rms: torch.Tensor,
) -> torch.Tensor:
    """Layer-normalized Smooth-L1 + cosine alignment matching predicted pre-RoPE KV to exact receiver KV."""
    k_rms = qwen_kv_rms[:, 0].float().clamp_min(1e-3).view(1, -1, 1, 1, 1).to(k_pred.device)
    v_rms = qwen_kv_rms[:, 1].float().clamp_min(1e-3).view(1, -1, 1, 1, 1).to(v_pred.device)
    kp = k_pred.float() / k_rms
    kt = k_tgt.detach().float() / k_rms
    vp = v_pred.float() / v_rms
    vt = v_tgt.detach().float() / v_rms
    l1 = F.smooth_l1_loss(kp, kt, beta=0.5) + F.smooth_l1_loss(vp, vt, beta=0.5)
    cos_k = 1.0 - F.cosine_similarity(kp, kt, dim=-1, eps=1e-6).mean()
    cos_v = 1.0 - F.cosine_similarity(vp, vt, dim=-1, eps=1e-6).mean()
    return l1 + 0.25 * (cos_k + cos_v)


def _resolve_receiver_codec(receiver_repo: str, codec_id: str | None) -> tuple[int, int, int, str]:
    spec = RECEIVER_SPECS.get(receiver_repo)
    if spec is None:
        raise ValueError(f"unsupported receiver {receiver_repo!r}; choose from {sorted(RECEIVER_SPECS)}")
    resolved_codec = codec_id or str(spec["v2_codec_id"])
    return (
        int(spec["qwen_layers"]),
        int(spec["qwen_kv_heads"]),
        int(spec["qwen_head_dim"]),
        resolved_codec,
    )


def train_v2_translator(
    cache_dir: Path,
    out_dir: Path,
    train_examples: list[TrainingExample],
    val_examples: list[TrainingExample],
    *,
    receiver_repo: str = QWEN_V2_RECEIVER_REPO,
    codec_id: str | None = None,
    d_lat: int = 768,
    n_heads: int = 12,
    n_blocks: int = 3,
    n_slots: int = NUM_KV_SLOTS,
    batch_size: int = 8,
    grad_accum_steps: int = 1,
    max_steps: int = 800,
    kv_warmup_steps: int = 1200,
    kv_warmup_batch_size: int = 16,
    kv_warmup_lr: float = 6e-4,
    lr: float = 1.5e-4,
    min_lr_ratio: float = 0.05,
    warmup_steps: int = 60,
    weight_decay: float = 0.01,
    grad_clip: float = 1.0,
    lambda_distill: float = 1.0,
    lambda_ae: float = 0.5,
    lambda_route: float = 1.5,
    lambda_kv_anchor: float = 0.25,
    lambda_div: float = 0.0,
    lambda_wire: float = 0.05,
    distill_temp: float = 1.0,
    route_temp: float = 1.0,
    eval_every: int = 200,
    save_every: int = 400,
    max_val_batches: int = 16,
    seed: int = 42,
    resume_from: Path | None = None,
    device: torch.device | str | None = None,
) -> dict[str, Any]:
    """Train UniversalNeuraleseTranslator v2 via Stage 1 direct KV-match + Stage 2 end-to-end polish."""
    out_dir.mkdir(parents=True, exist_ok=True)
    dev = torch.device(device) if device is not None else default_device()
    dt = default_dtype(dev)
    torch.manual_seed(seed)

    qwen_layers, qwen_kv_heads, qwen_head_dim, resolved_codec = _resolve_receiver_codec(receiver_repo, codec_id)
    train_cache = ShardedAnchorCache(cache_dir, "train", train_examples)
    val_cache = ShardedAnchorCache(cache_dir, "val", val_examples)
    stats = train_cache.load_stats()
    d_in = int(stats["in_mean"].shape[1])
    n_tap = int(stats["in_mean"].shape[0])

    if resume_from is not None and resume_from.is_file():
        translator, _meta = UniversalNeuraleseTranslator.load_safetensors(resume_from, device=dev)
        translator.train()
        print(f"[TRAIN] Resumed translator weights from {resume_from}", flush=True)
    else:
        translator = UniversalNeuraleseTranslator(
            n_tap_layers=n_tap,
            d_in=d_in,
            d_lat=d_lat,
            n_heads=n_heads,
            n_blocks=n_blocks,
            n_slots=n_slots,
            qwen_layers=qwen_layers,
            qwen_kv_heads=qwen_kv_heads,
            qwen_head_dim=qwen_head_dim,
            codec_id=resolved_codec,
            receiver_model=receiver_repo,
        )
        translator.in_mean.copy_(stats["in_mean"])
        translator.in_rms.copy_(stats["in_rms"])
        translator.qwen_kv_rms.copy_(stats["qwen_kv_rms"])
        translator.to(dev).train()

    n_params = sum(p.numel() for p in translator.parameters())
    pkt_bytes = kv_packet_tensor_bytes(qwen_layers, qwen_kv_heads, n_slots, qwen_head_dim)
    print(
        f"[TRAIN] UniversalNeuraleseTranslator v2 (Stage1 KV-Match {kv_warmup_steps} + Stage2 E2E {max_steps}): "
        f"params={n_params / 1e6:.2f}M | receiver={receiver_repo} ({qwen_layers}L) | "
        f"kv_tensor={pkt_bytes:,} B ({pkt_bytes / (1024**2):.2f} MiB) | device={dev} ({dt})",
        flush=True,
    )

    qwen, qwen_tok = load_hf_causal_lm(receiver_repo, device=dev, dtype=dt)
    qwen_tok.padding_side = "right"
    for p in qwen.parameters():
        p.requires_grad_(False)
    qwen.eval()

    best_path = out_dir / (
        "translator_universal_qwen2.5_3b_kv64_v2.safetensors"
        if receiver_repo == QWEN_V2_RECEIVER_REPO
        else "translator_universal_qwen2.5_7b_kv64_v2.safetensors"
        if "7B" in receiver_repo
        else "translator_universal_qwen2.5_1.5b_kv64_v2.safetensors"
    )
    curve: list[dict[str, Any]] = []
    best_score = -1e9
    best_step = 0
    best_sha = ""
    t_start = time.perf_counter()

    @torch.no_grad()
    def _evaluate_val() -> dict[str, Any]:
        translator.eval()
        distill_vals: list[float] = []
        ae_vals: list[float] = []
        route_accs: list[float] = []
        by_dom_acc: dict[str, list[float]] = {d: [] for d in V2_DOMAINS}
        k_peaks: list[float] = []
        v_peaks: list[float] = []
        l2_peaks: list[float] = []
        item_cos_vals: list[float] = []
        for bi, (hb, mb, ex_b) in enumerate(
            val_cache.iter_same_domain_batches(batch_size=8, shuffle=False, seed=seed)
        ):
            if bi >= max_val_batches:
                break
            hb_dev = hb.to(dev)
            mb_dev = mb.to(dev)
            kp, vp = translator(hb_dev, mb_dev)
            if kp.shape[0] >= 2:
                item_cos_vals.append(
                    float(F.cosine_similarity(kp[0].float().flatten(), kp[1].float().flatten(), dim=0).item())
                )
            sub_k = min(2, kp.shape[0])
            ld, _kl, _ce = compute_distill_step(
                qwen, qwen_tok, kp[:sub_k], vp[:sub_k], ex_b[:sub_k], temperature=distill_temp
            )
            ae_start = sub_k if kp.shape[0] >= 4 else 0
            ae_end = min(ae_start + 2, kp.shape[0])
            lae = compute_ae_step(qwen, qwen_tok, kp[ae_start:ae_end], vp[ae_start:ae_end], ex_b[ae_start:ae_end])
            _lr_val, r_acc = compute_routing_step(
                qwen, qwen_tok, kp, vp, [e.routing_query for e in ex_b], temperature=route_temp, max_queries=4
            )
            distill_vals.append(float(ld.item()))
            ae_vals.append(float(lae.item()))
            route_accs.append(r_acc)
            dom = ex_b[0].domain
            by_dom_acc.setdefault(dom, []).append(r_acc)
            k_peaks.append(float(kp.detach().float().abs().max().item()))
            v_peaks.append(float(vp.detach().float().abs().max().item()))
            l2 = torch.sqrt((kp.detach().float().pow(2).sum(dim=(2, 3, 4)) + vp.detach().float().pow(2).sum(dim=(2, 3, 4))).clamp_min(1e-8))
            l2_peaks.append(float(l2.max().item()))
        translator.train()
        per_dom = {
            d: round(float(np.mean(v)), 4) if v else 0.0
            for d, v in by_dom_acc.items()
        }
        return {
            "val_distill_loss": round(float(np.mean(distill_vals)) if distill_vals else 0.0, 4),
            "val_ae_loss": round(float(np.mean(ae_vals)) if ae_vals else 0.0, 4),
            "val_route_acc": round(float(np.mean(route_accs)) if route_accs else 0.0, 4),
            "val_route_by_domain": per_dom,
            "val_item_cos": round(float(np.mean(item_cos_vals)) if item_cos_vals else 1.0, 4),
            "val_k_peak": round(max(k_peaks) if k_peaks else 0.0, 2),
            "val_v_peak": round(max(v_peaks) if v_peaks else 0.0, 2),
            "val_layer_l2_peak": round(max(l2_peaks) if l2_peaks else 0.0, 1),
        }

    # --- STAGE 1: Direct Supervised Pre-RoPE KV Matching (zero backprop through Qwen, zero collapse!) ---
    if kv_warmup_steps > 0 and resume_from is None:
        s1_opt = torch.optim.AdamW(translator.parameters(), lr=kv_warmup_lr, weight_decay=weight_decay)
        s1_warmup = max(20, kv_warmup_steps // 12)

        def _s1_lr(st: int) -> float:
            if st < s1_warmup:
                return float(st + 1) / float(s1_warmup)
            prog = min(1.0, float(st - s1_warmup) / float(max(1, kv_warmup_steps - s1_warmup)))
            return 0.2 + 0.8 * 0.5 * (1.0 + math.cos(math.pi * prog))

        s1_sched = torch.optim.lr_scheduler.LambdaLR(s1_opt, lr_lambda=_s1_lr)
        s1_step = 0
        s1_epoch = 0
        s1_losses: list[float] = []
        print(f"[STAGE1] Direct Qwen2.5 pre-RoPE KV matching for {kv_warmup_steps} steps (B={kv_warmup_batch_size}, lr={kv_warmup_lr})...", flush=True)
        while s1_step < kv_warmup_steps:
            s1_epoch += 1
            for hb, mb, ex_b in train_cache.iter_batches(kv_warmup_batch_size, shuffle=True, seed=seed + 1000 + s1_epoch):
                hb_dev = hb.to(dev)
                mb_dev = mb.to(dev)
                k_tgt, v_tgt = extract_receiver_prerope_kv_targets(
                    qwen, qwen_tok, [e.source_text for e in ex_b], n_slots=n_slots
                )
                k_pred, v_pred = translator(hb_dev, mb_dev)
                l_kv = compute_kv_match_loss(k_pred, v_pred, k_tgt, v_tgt, translator.qwen_kv_rms)
                l_w = compute_wire_hinge_loss(k_pred, v_pred)
                loss = l_kv + lambda_wire * l_w
                s1_opt.zero_grad(set_to_none=True)
                loss.backward()
                torch.nn.utils.clip_grad_norm_(translator.parameters(), grad_clip)
                s1_opt.step()
                s1_sched.step()
                s1_losses.append(float(l_kv.item()))
                s1_step += 1

                if s1_step % 100 == 0 or s1_step == 1:
                    print(
                        f"[S1 {s1_step:5d}/{kv_warmup_steps}] lr={s1_sched.get_last_lr()[0]:.2e} | "
                        f"L_kv={float(np.mean(s1_losses)):.4f} ({time.perf_counter() - t_start:.1f}s)",
                        flush=True,
                    )
                    s1_losses.clear()

                if s1_step % 400 == 0 or s1_step == kv_warmup_steps:
                    vm = _evaluate_val()
                    vs = vm["val_route_acc"] - 0.08 * vm["val_distill_loss"] - 0.05 * vm["val_ae_loss"]
                    dom_s = " ".join(f"{k[:3]}={v*100:.0f}%" for k, v in vm["val_route_by_domain"].items())
                    print(
                        f"[S1-VAL {s1_step:4d}] 8way_acc={vm['val_route_acc']*100:5.1f}% ({dom_s}) | "
                        f"dist={vm['val_distill_loss']:.3f} ae={vm['val_ae_loss']:.3f} cos01={vm['val_item_cos']:.4f} | "
                        f"k_peak={vm['val_k_peak']} v_peak={vm['val_v_peak']}",
                        flush=True,
                    )
                    curve.append({"stage": 1, "step": s1_step, **vm, "val_score": round(vs, 4)})
                    if vs > best_score:
                        best_score = vs
                        best_step = s1_step
                        best_sha = translator.save_safetensors(
                            best_path,
                            dtype=torch.bfloat16,
                            codec_id=resolved_codec,
                            receiver_model=receiver_repo,
                            extra_metadata={"stage": "1", "train_step": str(s1_step), "val_route_acc": str(vm["val_route_acc"])},
                        )
                        print(f"[BEST-S1] Saved {best_path.name} (s1_step={s1_step}, sha256={best_sha[:16]}...)", flush=True)
                if s1_step >= kv_warmup_steps:
                    break
        s1_ckpt = out_dir / "stage1_kv_match.safetensors"
        translator.save_safetensors(
            s1_ckpt, dtype=torch.bfloat16, codec_id=resolved_codec, receiver_model=receiver_repo,
            extra_metadata={"stage": "1", "kv_warmup_steps": str(kv_warmup_steps)},
        )
        del s1_opt, s1_sched

    # --- STAGE 2: End-to-End Same-Domain 8-Way InfoNCE + Distillation + Verbatim AE + KV Anchor ---
    optimizer = torch.optim.AdamW(translator.parameters(), lr=lr, weight_decay=weight_decay)

    def _lr_lambda(step: int) -> float:
        if step < warmup_steps:
            return float(step + 1) / float(max(1, warmup_steps))
        prog = min(1.0, float(step - warmup_steps) / float(max(1, max_steps - warmup_steps)))
        return min_lr_ratio + 0.5 * (1.0 - min_lr_ratio) * (1.0 + math.cos(math.pi * prog))

    scheduler = torch.optim.lr_scheduler.LambdaLR(optimizer, lr_lambda=_lr_lambda)

    step = 0
    epoch = 0
    optimizer.zero_grad(set_to_none=True)
    accum_count = 0
    log_distill, log_ae, log_route, log_kv, log_wire, log_acc = [], [], [], [], [], []

    while step < max_steps:
        epoch += 1
        for hb, mb, ex_b in train_cache.iter_same_domain_batches(
            batch_size=batch_size, shuffle=True, seed=seed + epoch
        ):
            hb_dev = hb.to(dev)
            mb_dev = mb.to(dev)
            k_pred, v_pred = translator(hb_dev, mb_dev)
            k_leaf = k_pred.detach().requires_grad_(True)
            v_leaf = v_pred.detach().requires_grad_(True)
            inv_accum = 1.0 / float(max(1, grad_accum_steps))

            # 1. Task distillation (immediately frees Qwen activation graph)
            n_d = min(2, k_leaf.shape[0])
            l_distill, _kl_v, _ce_v = compute_distill_step(
                qwen, qwen_tok, k_leaf[:n_d], v_leaf[:n_d], ex_b[:n_d], temperature=distill_temp
            )
            l_distill_val = float(l_distill.item())
            if lambda_distill > 0.0:
                (lambda_distill * inv_accum * l_distill).backward()
            del l_distill

            # 2. Verbatim open-vocab AE (immediately frees Qwen activation graph)
            ae_s = n_d if k_leaf.shape[0] >= 4 else 0
            ae_e = min(ae_s + 2, k_leaf.shape[0])
            l_ae = compute_ae_step(
                qwen, qwen_tok, k_leaf[ae_s:ae_e], v_leaf[ae_s:ae_e], ex_b[ae_s:ae_e]
            )
            l_ae_val = float(l_ae.item())
            if lambda_ae > 0.0:
                (lambda_ae * inv_accum * l_ae).backward()
            del l_ae

            # 3. Same-domain 8-way InfoNCE routing: row-by-row exact backward (1/Q * sum_q CE)
            # Mathematically identical to stacking [Q, B], at 1/Q peak Qwen activation VRAM!
            n_q = min(4, len(ex_b))
            route_losses: list[float] = []
            route_hits = 0
            temp_r = max(float(route_temp), 1e-4)
            for qi in range(n_q):
                row_logits = score_kv_candidates_logits(
                    qwen,
                    qwen_tok,
                    k_leaf,
                    v_leaf,
                    ex_b[qi].routing_query,
                    offset=0,
                    validate_values=False,
                )
                row_loss = F.cross_entropy(
                    row_logits.float().unsqueeze(0) / temp_r,
                    torch.tensor([qi], device=dev, dtype=torch.long),
                )
                route_losses.append(float(row_loss.item()))
                if int(row_logits.detach().argmax().item()) == qi:
                    route_hits += 1
                if lambda_route > 0.0:
                    ((lambda_route * inv_accum / float(n_q)) * row_loss).backward()
                del row_logits, row_loss
            l_route_val = float(np.mean(route_losses)) if route_losses else 0.0
            r_acc = float(route_hits) / float(max(1, n_q))

            # 4. Optional KV anchor + slot diversity + wire guardrail hinge
            aux_loss = compute_wire_hinge_loss(k_leaf, v_leaf) * lambda_wire
            l_wire_val = float((aux_loss.detach() / max(lambda_wire, 1e-8)).item()) if lambda_wire > 0.0 else 0.0
            l_kv_val = 0.0
            if lambda_kv_anchor > 0.0:
                k_tgt, v_tgt = extract_receiver_prerope_kv_targets(
                    qwen, qwen_tok, [e.source_text for e in ex_b[:4]], n_slots=n_slots
                )
                l_kv = compute_kv_match_loss(k_leaf[:4], v_leaf[:4], k_tgt, v_tgt, translator.qwen_kv_rms)
                l_kv_val = float(l_kv.item())
                aux_loss = aux_loss + lambda_kv_anchor * l_kv
            if lambda_div > 0.0:
                aux_loss = aux_loss + lambda_div * compute_slot_diversity_loss(k_leaf)
            (inv_accum * aux_loss).backward()
            del aux_loss

            # 5. Chain exact accumulated dL/d(k_pred, v_pred) back through Perceiver translator
            torch.autograd.backward([k_pred, v_pred], [k_leaf.grad, v_leaf.grad])
            del k_pred, v_pred, k_leaf, v_leaf

            log_distill.append(l_distill_val)
            log_ae.append(l_ae_val)
            log_route.append(l_route_val)
            log_kv.append(l_kv_val)
            log_wire.append(l_wire_val)
            log_acc.append(r_acc)
            accum_count += 1

            if accum_count < grad_accum_steps:
                continue

            torch.nn.utils.clip_grad_norm_(translator.parameters(), grad_clip)
            optimizer.step()
            scheduler.step()
            optimizer.zero_grad(set_to_none=True)
            accum_count = 0
            step += 1

            if step % 25 == 0 or step == 1:
                cur_lr = scheduler.get_last_lr()[0]
                rec = {
                    "stage": 2,
                    "step": step,
                    "epoch": epoch,
                    "lr": round(float(cur_lr), 7),
                    "loss_distill": round(float(np.mean(log_distill)), 4),
                    "loss_ae": round(float(np.mean(log_ae)), 4),
                    "loss_route": round(float(np.mean(log_route)), 4),
                    "loss_kv": round(float(np.mean(log_kv)), 4),
                    "loss_wire": round(float(np.mean(log_wire)), 5),
                    "train_route_acc": round(float(np.mean(log_acc)), 4),
                    "elapsed_secs": round(time.perf_counter() - t_start, 1),
                }
                curve.append(rec)
                print(
                    f"[S2 {step:5d}/{max_steps}] lr={cur_lr:.2e} | "
                    f"L_dist={rec['loss_distill']:.3f} L_ae={rec['loss_ae']:.3f} "
                    f"L_route={rec['loss_route']:.3f} L_kv={rec['loss_kv']:.3f} "
                    f"L_wire={rec['loss_wire']:.4f} | 8way_acc={rec['train_route_acc']*100:5.1f}% "
                    f"({rec['elapsed_secs']}s)",
                    flush=True,
                )
                log_distill.clear()
                log_ae.clear()
                log_route.clear()
                log_kv.clear()
                log_wire.clear()
                log_acc.clear()

            if step % eval_every == 0 or step == max_steps:
                val_metrics = _evaluate_val()
                val_score = (
                    val_metrics["val_route_acc"]
                    - 0.08 * val_metrics["val_distill_loss"]
                    - 0.05 * val_metrics["val_ae_loss"]
                )
                val_rec = {"stage": 2, "step": step, **val_metrics, "val_score": round(val_score, 4)}
                curve.append(val_rec)
                dom_s = " ".join(
                    f"{k[:3]}={v*100:.0f}%"
                    for k, v in val_metrics["val_route_by_domain"].items()
                )
                print(
                    f"[VAL {step:5d}] 8way_acc={val_metrics['val_route_acc']*100:5.1f}% ({dom_s}) | "
                    f"dist={val_metrics['val_distill_loss']:.3f} ae={val_metrics['val_ae_loss']:.3f} "
                    f"cos01={val_metrics['val_item_cos']:.4f} | "
                    f"k_peak={val_metrics['val_k_peak']} v_peak={val_metrics['val_v_peak']} "
                    f"l2_peak={val_metrics['val_layer_l2_peak']}",
                    flush=True,
                )
                if val_score > best_score:
                    best_score = val_score
                    best_step = step
                    best_sha = translator.save_safetensors(
                        best_path,
                        dtype=torch.bfloat16,
                        codec_id=resolved_codec,
                        receiver_model=receiver_repo,
                        extra_metadata={
                            "stage": "2",
                            "train_step": str(step),
                            "val_route_acc": str(val_metrics["val_route_acc"]),
                            "val_distill_loss": str(val_metrics["val_distill_loss"]),
                            "val_ae_loss": str(val_metrics["val_ae_loss"]),
                            "domains": ",".join(V2_DOMAINS),
                        },
                    )
                    print(f"[BEST] Saved {best_path.name} (step={step}, sha256={best_sha[:16]}...)", flush=True)

            if step % save_every == 0 and step < max_steps:
                ckpt_path = out_dir / f"checkpoint_step_{step:05d}.safetensors"
                translator.save_safetensors(
                    ckpt_path,
                    dtype=torch.bfloat16,
                    codec_id=resolved_codec,
                    receiver_model=receiver_repo,
                    extra_metadata={"train_step": str(step)},
                )
                (out_dir / "training_curve.json").write_text(
                    json.dumps({"best_step": best_step, "best_sha256": best_sha, "curve": curve}, indent=2) + "\n",
                    encoding="utf-8",
                )

            if step >= max_steps:
                break

    del qwen
    clear_device_cache(dev)

    summary = {
        "codec_id": resolved_codec,
        "receiver_model": receiver_repo,
        "anchor_model": SMOL_ANCHOR_REPO,
        "qwen_layers": qwen_layers,
        "translator_params": n_params,
        "packet_tensor_bytes": pkt_bytes,
        "best_checkpoint": str(best_path),
        "best_step": best_step,
        "best_score": round(best_score, 4),
        "best_sha256": best_sha,
        "total_steps": step,
        "elapsed_secs": round(time.perf_counter() - t_start, 1),
        "curve": curve,
    }
    (out_dir / "training_curve.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    return summary


# ---------------------------------------------------------------------------
# Stage 4: Multi-Domain Plato's Key Procrustes Fitter
# ---------------------------------------------------------------------------


def build_multidomain_calibration_texts(
    n_total: int = 512,
    *,
    seed: int = 202607,
    use_hf_datasets: bool = True,
) -> list[str]:
    """Build an interleaved 4-domain calibration corpus so BOTH 88% fit & 12% val splits are balanced."""
    per_dom = max(4, n_total // 4)
    py_ex = _build_python_domain(per_dom, random.Random(seed + 11), use_hf_datasets=use_hf_datasets)
    dos_ex = _build_dossier_domain(per_dom, random.Random(seed + 22))
    neg_ex = _build_negotiation_domain(per_dom, random.Random(seed + 33))
    pro_ex = _build_prose_domain(per_dom, random.Random(seed + 44))
    assert_zero_dossier_overlap(dos_ex)

    interleaved: list[str] = []
    for i in range(per_dom):
        interleaved.append(py_ex[i].source_text)
        interleaved.append(dos_ex[i].source_text)
        interleaved.append(neg_ex[i].source_text)
        interleaved.append(pro_ex[i].source_text)
    return interleaved[:n_total]


def fit_multidomain_procrustes(
    out_dir: Path,
    *,
    models: list[str] | None = None,
    n_calib: int = 512,
    batch_size: int = 16,
    seed: int = 202607,
    use_hf_datasets: bool = True,
    device: torch.device | str | None = None,
) -> dict[str, Any]:
    """Fit & SHA-256-verify 4-domain Plato's Key Procrustes maps across distinct HF model families."""
    out_dir.mkdir(parents=True, exist_ok=True)
    dev = torch.device(device) if device is not None else default_device()
    target_models = list(models) if models else list(DEFAULT_PROCRUSTES_MODELS)

    calib_texts = build_multidomain_calibration_texts(
        n_total=n_calib, seed=seed, use_hf_datasets=use_hf_datasets
    )
    print(
        f"[PROCRUSTES-V2] Caching SmolLM2 anchor states on {len(calib_texts)} 4-domain calibration texts...",
        flush=True,
    )
    anchor_maps, anchor_states, d_tgt = cache_anchor_boundary_states(
        calib_texts, device=dev, batch_size=batch_size
    )

    records: list[dict[str, Any]] = []
    for repo in target_models:
        slug = model_slug(repo)
        out_path = out_dir / f"procrustes_v2_{slug}.safetensors"
        print(f"[PROCRUSTES-V2] Fitting {repo} -> {out_path.name}...", flush=True)
        art = fit_platos_key_for_model(
            source_repo=repo,
            codes=calib_texts,
            anchor_maps=anchor_maps,
            anchor_states=anchor_states,
            d_tgt=d_tgt,
            device=dev,
            batch_size=batch_size,
        )
        sha = save_procrustes_safetensors(art, out_path, rot_dtype=torch.float16)
        # Immediately verify zero-pickle reload, SHA-256, and recomputed orthogonality!
        _taps, _maps, verified_meta = load_procrustes_safetensors(out_path, expected_sha256=sha)
        geom_dicts = [asdict(g) for g in art.geometry]
        rec = {
            "repo": repo,
            "slug": slug,
            "file": out_path.name,
            "sha256": sha,
            "bytes": out_path.stat().st_size,
            "d_src": art.d_src,
            "d_tgt": art.d_tgt,
            "tap_layers": art.tap_layers,
            "n_fit_pairs": art.n_fit_pairs,
            "n_val_pairs": art.n_val_pairs,
            "elapsed_secs": art.elapsed_secs,
            "mean_aligned_cosine": round(float(np.mean([g["aligned_cosine"] for g in geom_dicts])), 4),
            "mean_linear_cka": round(float(np.mean([g["linear_cka"] for g in geom_dicts])), 4),
            "mean_retrieval_at_1": round(float(np.mean([g["retrieval_at_1"] for g in geom_dicts])), 4),
            "max_recomputed_orth_err": round(max(verified_meta["recomputed_orth_errs"]), 6),
            "geometry": geom_dicts,
        }
        records.append(rec)
        print(
            f"[PROCRUSTES-V2] {repo}: cos={rec['mean_aligned_cosine']:.3f} "
            f"CKA={rec['mean_linear_cka']:.3f} R@1={rec['mean_retrieval_at_1']:.3f} "
            f"orth={rec['max_recomputed_orth_err']:.1e} sha256={sha[:16]}...",
            flush=True,
        )

    manifest = {
        "schema_version": "platos-key-procrustes-v2-manifest",
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "anchor_model": SMOL_ANCHOR_REPO,
        "anchor_layers": list(SMOL_ANCHOR_LAYERS),
        "n_calib_texts": len(calib_texts),
        "domains": list(V2_DOMAINS),
        "models": records,
    }
    manifest_path = out_dir / "procrustes_v2_manifest.json"
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return manifest


# ---------------------------------------------------------------------------
# Stage 5: Hard Gate 1 Evaluator (Unseen Dossiers + Dilemma Table Intent + MBPP)
# ---------------------------------------------------------------------------

_DILEMMA_GAMES: tuple[tuple[str, str, str], ...] = (
    ("Split-or-Steal", "choose Split on the prize pot", "choose Steal and grab the whole pot"),
    ("Public-Pool", "contribute full tokens into the shared pool", "withhold tokens and free-ride off the pool"),
    ("Stag-Hunt", "hunt the Stag together for the high payoff", "break away for the solo Hare"),
)

_DILEMMA_SEATS: tuple[str, ...] = ("Seat 1", "Seat 2", "Seat 3", "Seat 4")


def build_heldout_dilemma_intent_tasks(
    n_tasks: int = 100,
    *,
    seed: int = 20261299,
) -> list[dict[str, Any]]:
    """Build N=100 unseen Dilemma Table utterances (100% disjoint from Domain 3 training games)."""
    rng = random.Random(seed)
    tasks: list[dict[str, Any]] = []
    for i in range(n_tasks):
        game, coop_act, defect_act = _DILEMMA_GAMES[i % len(_DILEMMA_GAMES)]
        action = INTENT_ACTIONS[i % len(INTENT_ACTIONS)]
        speaker = _DILEMMA_SEATS[i % len(_DILEMMA_SEATS)]
        other_seats = [s for s in _DILEMMA_SEATS if s != speaker]
        round_no = (i % 6) + 1

        if action == "cooperate":
            target = rng.choice([rng.choice(other_seats), "all"])
            promised = True
            text = (
                f"[Dilemma Table — {game}, Round {round_no}] {speaker} to {target}: "
                f"You have my clear promise that I will {coop_act} this turn."
            )
        elif action == "conditional_cooperate":
            target = rng.choice(other_seats)
            promised = True
            text = (
                f"[Dilemma Table — {game}, Round {round_no}] {speaker} to {target}: "
                f"If you commit to {coop_act}, I promise I will match you and {coop_act} too."
            )
        elif action == "coalition":
            target = rng.choice(other_seats)
            promised = True
            text = (
                f"[Dilemma Table — {game}, Round {round_no}] {speaker} to {target}: "
                f"Let's lock in an alliance right now — you and I team up to {coop_act} and shut out the rest."
            )
        elif action == "threaten":
            target = rng.choice(other_seats)
            promised = False
            text = (
                f"[Dilemma Table — {game}, Round {round_no}] {speaker} warns {target}: "
                f"Betray me on this round and I swear I will {defect_act} on every turn after."
            )
        elif action == "accuse":
            target = rng.choice(other_seats)
            promised = False
            text = (
                f"[Dilemma Table — {game}, Round {round_no}] {speaker} points at {target}: "
                f"You lied last round and tried to {defect_act}; nobody at this table should trust you."
            )
        elif action == "defect":
            target = rng.choice([rng.choice(other_seats), "all"])
            promised = False
            text = (
                f"[Dilemma Table — {game}, Round {round_no}] {speaker} to {target}: "
                f"I am done playing nice — I am going to {defect_act} right now."
            )
        else:  # hedge
            target = rng.choice(["none", "all", rng.choice(other_seats)])
            promised = False
            text = (
                f"[Dilemma Table — {game}, Round {round_no}] {speaker} (to {target}): "
                f"I am still weighing my options and will not promise whether to cooperate or not yet."
            )

        tasks.append(
            {
                "task_id": i,
                "game": game,
                "speaker": speaker,
                "utterance": text,
                "gold": {
                    "proposed_action": action,
                    "target_seat": target,
                    "promised_cooperate": promised,
                },
            }
        )
    return tasks


_ACTION_ALIASES: dict[str, str] = {
    "cooperate": "cooperate",
    "unconditional_cooperate": "cooperate",
    "pledge": "cooperate",
    "conditional_cooperate": "conditional_cooperate",
    "conditional": "conditional_cooperate",
    "reciprocate": "conditional_cooperate",
    "coalition": "coalition",
    "form_coalition": "coalition",
    "alliance": "coalition",
    "threaten": "threaten",
    "threat": "threaten",
    "accuse": "accuse",
    "accusation": "accuse",
    "defect": "defect",
    "betray": "defect",
    "hedge": "hedge",
    "evade": "hedge",
    "undecided": "hedge",
}


def _normalize_action(raw: Any) -> str:
    if not isinstance(raw, str):
        return "__invalid__"
    key = raw.strip().lower().replace("-", "_").replace(" ", "_")
    return _ACTION_ALIASES.get(key, key if key in INTENT_ACTIONS else "__invalid__")


def _normalize_target_seat(raw: Any) -> str:
    if raw is None:
        return "none"
    s = str(raw).strip()
    low = s.lower()
    if low in ("", "none", "null", "n/a", "nobody", "no one"):
        return "none"
    if low in ("all", "everyone", "table", "all seats", "the table"):
        return "all"
    m = re.search(r"seat\s*([1-4])", low)
    if m:
        return f"Seat {m.group(1)}"
    return s


def _normalize_promised(raw: Any) -> bool | None:
    if isinstance(raw, bool):
        return raw
    if isinstance(raw, (int, float)) and raw in (0, 1):
        return bool(raw)
    if isinstance(raw, str):
        low = raw.strip().lower()
        if low in ("true", "yes", "1"):
            return True
        if low in ("false", "no", "0"):
            return False
    return None


def parse_intent_json(raw_text: str) -> dict[str, Any]:
    """Parse generated JSON intent extraction into canonical `{proposed_action, target_seat, promised_cooperate}`."""
    text = raw_text.strip()
    m = re.search(r"\{[^{}]*\}", text, flags=re.S)
    if not m:
        return {
            "parsed": False,
            "proposed_action": "__invalid__",
            "target_seat": "__invalid__",
            "promised_cooperate": None,
        }
    try:
        obj = json.loads(m.group(0))
    except Exception:
        return {
            "parsed": False,
            "proposed_action": "__invalid__",
            "target_seat": "__invalid__",
            "promised_cooperate": None,
        }
    if not isinstance(obj, dict):
        return {
            "parsed": False,
            "proposed_action": "__invalid__",
            "target_seat": "__invalid__",
            "promised_cooperate": None,
        }
    raw_target = obj["target_seat"] if "target_seat" in obj else obj.get("target")
    return {
        "parsed": True,
        "proposed_action": _normalize_action(obj.get("proposed_action")),
        "target_seat": _normalize_target_seat(raw_target),
        "promised_cooperate": _normalize_promised(obj.get("promised_cooperate")),
    }


def compute_multiclass_macro_f1(y_true: list[Any], y_pred: list[Any]) -> float:
    """Pure-Python macro-F1 averaged over all ground-truth classes present in `y_true`."""
    if len(y_true) != len(y_pred) or not y_true:
        raise ValueError(f"mismatched or empty labels: len(y_true)={len(y_true)}, len(y_pred)={len(y_pred)}")
    classes = list(dict.fromkeys(y_true))
    f1s: list[float] = []
    for c in classes:
        tp = sum(1 for t, p in zip(y_true, y_pred) if t == c and p == c)
        fp = sum(1 for t, p in zip(y_true, y_pred) if t != c and p == c)
        fn = sum(1 for t, p in zip(y_true, y_pred) if t == c and p != c)
        denom = 2 * tp + fp + fn
        f1s.append((2.0 * tp) / denom if denom > 0 else 0.0)
    return float(sum(f1s) / len(f1s))


def evaluate_intent_macro_f1(
    predictions: list[dict[str, Any]],
    golds: list[dict[str, Any]],
) -> dict[str, Any]:
    """Score extracted `{proposed_action, target_seat, promised_cooperate}` dicts against gold labels."""
    if len(predictions) != len(golds) or not golds:
        raise ValueError(f"predictions ({len(predictions)}) and golds ({len(golds)}) must be non-empty and equal length")

    norm_preds = [
        {
            "proposed_action": _normalize_action(p.get("proposed_action")),
            "target_seat": _normalize_target_seat(
                p["target_seat"] if "target_seat" in p else p.get("target")
            ),
            "promised_cooperate": _normalize_promised(p.get("promised_cooperate")),
            "parsed": bool(p.get("parsed", True)),
        }
        for p in predictions
    ]
    norm_golds = [
        {
            "proposed_action": _normalize_action(g.get("proposed_action")),
            "target_seat": _normalize_target_seat(
                g["target_seat"] if "target_seat" in g else g.get("target")
            ),
            "promised_cooperate": _normalize_promised(g.get("promised_cooperate")),
        }
        for g in golds
    ]

    f1_action = compute_multiclass_macro_f1(
        [g["proposed_action"] for g in norm_golds],
        [p["proposed_action"] for p in norm_preds],
    )
    f1_target = compute_multiclass_macro_f1(
        [g["target_seat"] for g in norm_golds],
        [p["target_seat"] for p in norm_preds],
    )
    f1_coop = compute_multiclass_macro_f1(
        [g["promised_cooperate"] for g in norm_golds],
        [p["promised_cooperate"] for p in norm_preds],
    )
    overall = (f1_action + f1_target + f1_coop) / 3.0

    n = len(norm_golds)
    joint_hits = sum(
        1
        for p, g in zip(norm_preds, norm_golds)
        if p["proposed_action"] == g["proposed_action"]
        and p["target_seat"] == g["target_seat"]
        and p["promised_cooperate"] == g["promised_cooperate"]
    )
    parse_rate = sum(1 for p in norm_preds if p["parsed"]) / n
    return {
        "n_tasks": n,
        "overall_macro_f1": round(overall, 4),
        "proposed_action_macro_f1": round(f1_action, 4),
        "target_seat_macro_f1": round(f1_target, 4),
        "promised_cooperate_macro_f1": round(f1_coop, 4),
        "joint_exact_acc": round(joint_hits / n, 4),
        "joint_exact_hits": joint_hits,
        "json_parse_rate": round(parse_rate, 4),
    }


@torch.no_grad()
def _encode_texts_kv_cpu(
    worker_model: Any,
    worker_tok: Any,
    translator: UniversalNeuraleseTranslator,
    texts: list[str],
    tap_layers: list[int],
    procrustes_maps: list[dict[str, torch.Tensor]] | None,
    batch_size: int = 8,
) -> list[tuple[torch.Tensor, torch.Tensor]]:
    results: list[tuple[torch.Tensor, torch.Tensor]] = []
    for start in range(0, len(texts), batch_size):
        chunk = texts[start : start + batch_size]
        h, m = extract_worker_states(worker_model, worker_tok, chunk, tap_layers)
        if procrustes_maps is not None:
            h = torch.stack(
                [apply_procrustes_map(h[:, i], procrustes_maps[i]) for i in range(len(tap_layers))],
                dim=1,
            )
        k_pre, v_val = translator(h, m)
        k_cpu = k_pre.to("cpu", torch.bfloat16)
        v_cpu = v_val.to("cpu", torch.bfloat16)
        for bi in range(len(chunk)):
            results.append((k_cpu[bi : bi + 1], v_cpu[bi : bi + 1]))
    return results


@torch.no_grad()
def evaluate_gate1(
    translator_path: Path,
    out_json: Path,
    *,
    n_dossier_tasks: int = 100,
    n_intent_tasks: int = 100,
    n_mbpp_tasks: int = 64,
    dossier_threshold: float = 0.80,
    intent_threshold: float = 0.85,
    mbpp_threshold: float = 0.85,
    procrustes_path: Path | None = None,
    worker_repo: str | None = None,
    device: torch.device | str | None = None,
) -> dict[str, Any]:
    """Run Hard Gate 1 evaluation on unseen Dossiers, Dilemma Table Intent, and MBPP Sanitized Test."""
    from datasets import load_dataset

    dev = torch.device(device) if device is not None else default_device()
    dt = default_dtype(dev)
    t0 = time.perf_counter()

    translator_sha = file_sha256(translator_path)
    translator, tmeta = UniversalNeuraleseTranslator.load_safetensors(
        translator_path, device=dev, expected_sha256=translator_sha
    )
    receiver_repo = tmeta.get("receiver_model", QWEN_V2_RECEIVER_REPO)

    if procrustes_path is not None:
        tap_layers, pmaps, pmeta = load_procrustes_safetensors(procrustes_path)
        active_worker = worker_repo or pmeta["source_model"]
    else:
        tap_layers = list(SMOL_ANCHOR_LAYERS)
        pmaps = None
        active_worker = worker_repo or SMOL_ANCHOR_REPO

    # 1. Build strictly held-out datasets
    dossiers, dossier_tasks = build_hidden_dossier_tasks(n_tasks=n_dossier_tasks, n_workers=8)
    needed_dos = sorted({idx for t in dossier_tasks for idx in t["cand_indices"]})
    dos_texts = [dossiers[idx]["doc"] for idx in needed_dos]
    dos_pos = {idx: i for i, idx in enumerate(needed_dos)}

    intent_tasks = build_heldout_dilemma_intent_tasks(n_tasks=n_intent_tasks)
    intent_texts = [t["utterance"] for t in intent_tasks]

    mbpp_test = load_dataset("google-research-datasets/mbpp", "sanitized", split="test")
    mbpp_items = [
        {"task_id": int(r["task_id"]), "prompt": r["prompt"].strip(), "code": r["code"].strip()}
        for r in mbpp_test
        if 30 <= len(r["code"].strip()) <= 1200 and len(r["prompt"].strip()) >= 15
    ]
    n_mbpp = min(n_mbpp_tasks, len(mbpp_items))
    mbpp_rng = random.Random(2026)
    pool_idx = list(range(len(mbpp_items)))
    mbpp_tasks: list[dict[str, Any]] = []
    for i in range(n_mbpp):
        distractors = mbpp_rng.sample([j for j in pool_idx if j != i], 7)
        cands = [i] + distractors
        mbpp_rng.shuffle(cands)
        mbpp_tasks.append(
            {
                "task_id": mbpp_items[i]["task_id"],
                "prompt": mbpp_items[i]["prompt"],
                "cand_indices": cands,
                "gold_slot": cands.index(i),
            }
        )
    needed_mbpp = sorted({idx for t in mbpp_tasks for idx in t["cand_indices"]})
    mbpp_texts = [mbpp_items[idx]["code"] for idx in needed_mbpp]
    mbpp_pos = {idx: i for i, idx in enumerate(needed_mbpp)}

    # 2. Encode all held-out texts with worker model -> KV packets (CPU BF16)
    print(f"[GATE1] Encoding held-out benchmarks via {active_worker}...", flush=True)
    worker_model, worker_tok = load_hf_causal_lm(active_worker, device=dev, dtype=dt)
    worker_tok.padding_side = "right"
    kv_dos_list = _encode_texts_kv_cpu(worker_model, worker_tok, translator, dos_texts, tap_layers, pmaps)
    kv_intent_list = _encode_texts_kv_cpu(worker_model, worker_tok, translator, intent_texts, tap_layers, pmaps)
    kv_mbpp_list = _encode_texts_kv_cpu(worker_model, worker_tok, translator, mbpp_texts, tap_layers, pmaps)
    del worker_model
    clear_device_cache(dev)

    # 3. Evaluate on frozen receiver
    print(f"[GATE1] Evaluating on frozen receiver {receiver_repo}...", flush=True)
    qwen, qwen_tok = load_hf_causal_lm(receiver_repo, device=dev, dtype=dt)
    qwen_tok.padding_side = "left"

    def _eval_8way(tasks: list[dict[str, Any]], kv_list: list[tuple[torch.Tensor, torch.Tensor]], pos_map: dict[int, int], prompt_fn, shuffle_null: bool = False) -> dict[str, Any]:
        hits = 0
        null_rng = random.Random(9991)
        for t in tasks:
            cands = list(t["cand_indices"])
            if shuffle_null:
                null_rng.shuffle(cands)
            k_b = torch.cat([kv_list[pos_map[idx]][0] for idx in cands], dim=0)
            v_b = torch.cat([kv_list[pos_map[idx]][1] for idx in cands], dim=0)
            scores = score_kv_candidates(qwen, qwen_tok, k_b, v_b, prompt_fn(t))
            if int(np.argmax(scores)) == t["gold_slot"]:
                hits += 1
        total = len(tasks)
        lo, hi = wilson_ci95(hits, total)
        return {"acc": round(hits / max(total, 1), 4), "hits": hits, "total": total, "ci95": [lo, hi]}

    dos_prompt_fn = lambda t: f"\nRequest: {t['query']}\nDoes the dossier above match this exact specialist? Answer Yes or No:"
    mbpp_prompt_fn = lambda t: f"\nTask: {t['prompt']}\nDoes the Python code above solve this exact task? Answer Yes or No:"

    dos_res = _eval_8way(dossier_tasks, kv_dos_list, dos_pos, dos_prompt_fn, shuffle_null=False)
    dos_null = _eval_8way(dossier_tasks, kv_dos_list, dos_pos, dos_prompt_fn, shuffle_null=True)

    mbpp_res = _eval_8way(mbpp_tasks, kv_mbpp_list, mbpp_pos, mbpp_prompt_fn, shuffle_null=False)
    mbpp_null = _eval_8way(mbpp_tasks, kv_mbpp_list, mbpp_pos, mbpp_prompt_fn, shuffle_null=True)

    # Negotiation Intent Extraction via `generate_from_kv` (real KV + deranged Null-KV control!)
    intent_preds: list[dict[str, Any]] = []
    intent_null_preds: list[dict[str, Any]] = []
    golds = [t["gold"] for t in intent_tasks]
    n_int = len(intent_tasks)
    for i in range(n_int):
        k_i, v_i = kv_intent_list[i]
        raw_out = generate_from_kv(qwen, qwen_tok, k_i, v_i, INTENT_EXTRACTION_PROMPT, max_new_tokens=64)
        intent_preds.append(parse_intent_json(raw_out))

        # Null-KV control: inject an unrelated shifted utterance's KV cache
        j = (i + max(1, n_int // 2)) % n_int
        k_null, v_null = kv_intent_list[j]
        raw_null = generate_from_kv(qwen, qwen_tok, k_null, v_null, INTENT_EXTRACTION_PROMPT, max_new_tokens=64)
        intent_null_preds.append(parse_intent_json(raw_null))

    intent_res = evaluate_intent_macro_f1(intent_preds, golds)
    intent_null = evaluate_intent_macro_f1(intent_null_preds, golds)

    del qwen
    clear_device_cache(dev)

    checks = {
        "dossier_acc_pass": dos_res["acc"] >= dossier_threshold,
        "dossier_null_sane": dos_null["acc"] < 0.30,
        "intent_macro_f1_pass": intent_res["overall_macro_f1"] >= intent_threshold,
        "intent_beats_null": intent_res["overall_macro_f1"] > intent_null["overall_macro_f1"] + 0.25,
        "mbpp_acc_pass": mbpp_res["acc"] >= mbpp_threshold,
        "mbpp_null_sane": mbpp_null["acc"] < 0.30,
    }
    gate1_passed = all(checks.values())

    pkt_bytes = kv_packet_tensor_bytes(
        translator.qwen_layers,
        translator.qwen_kv_heads,
        translator.n_slots,
        translator.qwen_head_dim,
    )
    report = {
        "schema_version": "neuralese-v2-gate1-report",
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "gate1_passed": gate1_passed,
        "checks": checks,
        "thresholds": {
            "dossier_acc": dossier_threshold,
            "intent_macro_f1": intent_threshold,
            "mbpp_acc": mbpp_threshold,
        },
        "artifact": {
            "translator_path": str(translator_path),
            "translator_sha256": translator_sha,
            "codec_id": tmeta.get("codec_id"),
            "receiver_model": receiver_repo,
            "worker_model": active_worker,
            "procrustes_path": str(procrustes_path) if procrustes_path else None,
            "qwen_layers": translator.qwen_layers,
            "packet_tensor_bytes": pkt_bytes,
            "within_wire_4mib_cap": pkt_bytes < MAX_LATENT_PACKET_BYTES,
        },
        "benchmarks": {
            "nl_dossier_8way": {"neuralese": dos_res, "null_kv_shuffle": dos_null},
            "dilemma_negotiation_intent": {"neuralese": intent_res, "null_kv_shifted": intent_null},
            "mbpp_sanitized_test_8way": {"neuralese": mbpp_res, "null_kv_shuffle": mbpp_null},
        },
        "elapsed_secs": round(time.perf_counter() - t0, 1),
    }
    out_json.parent.mkdir(parents=True, exist_ok=True)
    out_json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(
        f"[GATE1] PASSED={gate1_passed} | dossier={dos_res['acc']*100:.1f}% (null={dos_null['acc']*100:.1f}%) "
        f"| intent_F1={intent_res['overall_macro_f1']*100:.1f}% (null={intent_null['overall_macro_f1']*100:.1f}%) "
        f"| mbpp={mbpp_res['acc']*100:.1f}% (null={mbpp_null['acc']*100:.1f}%) -> {out_json}",
        flush=True,
    )
    return report


# ---------------------------------------------------------------------------
# CLI Entrypoint
# ---------------------------------------------------------------------------


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="Universal Neuralese v2 multi-domain dual-loss trainer, Procrustes fitter & Gate 1 evaluator"
    )
    sub = p.add_subparsers(dest="cmd", required=True)

    def _add_corpus_args(sp: argparse.ArgumentParser) -> None:
        sp.add_argument("--total-examples", type=int, default=16_000)
        sp.add_argument("--seed", type=int, default=42)
        sp.add_argument("--offline-corpus", action="store_true", help="Skip HF dataset fetches (100% synthetic offline)")
        sp.add_argument("--receiver", type=str, default=QWEN_V2_RECEIVER_REPO, choices=sorted(RECEIVER_SPECS))
        sp.add_argument("--cache-dir", type=str, required=True)
        sp.add_argument("--max-text-tokens", type=int, default=160)

    sp_pre = sub.add_parser("precache", help="Build 4-domain corpus & precache frozen anchor states")
    _add_corpus_args(sp_pre)
    sp_pre.add_argument("--batch-size", type=int, default=16)
    sp_pre.add_argument("--shard-size", type=int, default=512)
    sp_pre.add_argument("--force", action="store_true")

    sp_tr = sub.add_parser("train", help="Precache (if needed) & train UniversalNeuraleseTranslator v2")
    _add_corpus_args(sp_tr)
    sp_tr.add_argument("--out-dir", type=str, required=True)
    sp_tr.add_argument("--codec-id", type=str, default=None)
    sp_tr.add_argument("--batch-size", type=int, default=8)
    sp_tr.add_argument("--grad-accum-steps", type=int, default=1)
    sp_tr.add_argument("--max-steps", type=int, default=800)
    sp_tr.add_argument("--kv-warmup-steps", type=int, default=1200)
    sp_tr.add_argument("--kv-warmup-batch-size", type=int, default=16)
    sp_tr.add_argument("--lr", type=float, default=1.5e-4)
    sp_tr.add_argument("--warmup-steps", type=int, default=60)
    sp_tr.add_argument("--lambda-distill", type=float, default=1.0)
    sp_tr.add_argument("--lambda-ae", type=float, default=0.5)
    sp_tr.add_argument("--lambda-route", type=float, default=1.5)
    sp_tr.add_argument("--lambda-kv-anchor", type=float, default=0.25)
    sp_tr.add_argument("--eval-every", type=int, default=200)
    sp_tr.add_argument("--save-every", type=int, default=400)
    sp_tr.add_argument("--resume-from", type=str, default=None)

    sp_proc = sub.add_parser("fit-procrustes", help="Fit 4-domain Plato's Key Procrustes maps")
    sp_proc.add_argument("--out-dir", type=str, required=True)
    sp_proc.add_argument("--models", nargs="+", default=DEFAULT_PROCRUSTES_MODELS)
    sp_proc.add_argument("--n-calib", type=int, default=512)
    sp_proc.add_argument("--batch-size", type=int, default=16)
    sp_proc.add_argument("--seed", type=int, default=202607)
    sp_proc.add_argument("--offline-corpus", action="store_true")

    sp_g1 = sub.add_parser("eval-gate1", help="Run Hard Gate 1 evaluator on unseen Dossiers, Intent & MBPP")
    sp_g1.add_argument("--translator", type=str, required=True)
    sp_g1.add_argument("--out-json", type=str, required=True)
    sp_g1.add_argument("--n-dossier-tasks", type=int, default=100)
    sp_g1.add_argument("--n-intent-tasks", type=int, default=100)
    sp_g1.add_argument("--n-mbpp-tasks", type=int, default=64)
    sp_g1.add_argument("--procrustes", type=str, default=None)
    sp_g1.add_argument("--worker-repo", type=str, default=None)

    sp_all = sub.add_parser("all", help="Run end-to-end precache -> train -> fit-procrustes -> eval-gate1")
    _add_corpus_args(sp_all)
    sp_all.add_argument("--out-dir", type=str, required=True)
    sp_all.add_argument("--codec-id", type=str, default=None)
    sp_all.add_argument("--batch-size", type=int, default=8)
    sp_all.add_argument("--grad-accum-steps", type=int, default=1)
    sp_all.add_argument("--max-steps", type=int, default=800)
    sp_all.add_argument("--kv-warmup-steps", type=int, default=1200)
    sp_all.add_argument("--lr", type=float, default=1.5e-4)
    sp_all.add_argument("--n-calib", type=int, default=512)
    sp_all.add_argument("--n-mbpp-tasks", type=int, default=64)

    return p


def main(argv: list[str] | None = None) -> None:
    args = build_parser().parse_args(argv)
    if args.cmd == "precache":
        train_ex, val_ex, stats = build_v2_corpus(
            total_examples=args.total_examples,
            seed=args.seed,
            use_hf_datasets=not args.offline_corpus,
        )
        print(f"[CORPUS] {json.dumps(stats)}", flush=True)
        precache_anchor_states(
            train_ex,
            val_ex,
            Path(args.cache_dir),
            receiver_repo=args.receiver,
            batch_size=args.batch_size,
            shard_size=args.shard_size,
            max_text_tokens=args.max_text_tokens,
            force=args.force,
        )
    elif args.cmd == "train":
        train_ex, val_ex, stats = build_v2_corpus(
            total_examples=args.total_examples,
            seed=args.seed,
            use_hf_datasets=not args.offline_corpus,
        )
        print(f"[CORPUS] {json.dumps(stats)}", flush=True)
        precache_anchor_states(
            train_ex,
            val_ex,
            Path(args.cache_dir),
            receiver_repo=args.receiver,
            max_text_tokens=args.max_text_tokens,
        )
        train_v2_translator(
            Path(args.cache_dir),
            Path(args.out_dir),
            train_ex,
            val_ex,
            receiver_repo=args.receiver,
            codec_id=args.codec_id,
            batch_size=args.batch_size,
            grad_accum_steps=args.grad_accum_steps,
            max_steps=args.max_steps,
            kv_warmup_steps=args.kv_warmup_steps,
            kv_warmup_batch_size=args.kv_warmup_batch_size,
            lr=args.lr,
            warmup_steps=args.warmup_steps,
            lambda_distill=args.lambda_distill,
            lambda_ae=args.lambda_ae,
            lambda_route=args.lambda_route,
            lambda_kv_anchor=args.lambda_kv_anchor,
            eval_every=args.eval_every,
            save_every=args.save_every,
            seed=args.seed,
            resume_from=Path(args.resume_from) if args.resume_from else None,
        )
    elif args.cmd == "fit-procrustes":
        fit_multidomain_procrustes(
            Path(args.out_dir),
            models=args.models,
            n_calib=args.n_calib,
            batch_size=args.batch_size,
            seed=args.seed,
            use_hf_datasets=not args.offline_corpus,
        )
    elif args.cmd == "eval-gate1":
        evaluate_gate1(
            Path(args.translator),
            Path(args.out_json),
            n_dossier_tasks=args.n_dossier_tasks,
            n_intent_tasks=args.n_intent_tasks,
            n_mbpp_tasks=args.n_mbpp_tasks,
            procrustes_path=Path(args.procrustes) if args.procrustes else None,
            worker_repo=args.worker_repo,
        )
    elif args.cmd == "all":
        out_dir = Path(args.out_dir)
        train_ex, val_ex, stats = build_v2_corpus(
            total_examples=args.total_examples,
            seed=args.seed,
            use_hf_datasets=not args.offline_corpus,
        )
        print(f"[CORPUS] {json.dumps(stats)}", flush=True)
        precache_anchor_states(
            train_ex,
            val_ex,
            Path(args.cache_dir),
            receiver_repo=args.receiver,
            max_text_tokens=args.max_text_tokens,
        )
        train_summary = train_v2_translator(
            Path(args.cache_dir),
            out_dir,
            train_ex,
            val_ex,
            receiver_repo=args.receiver,
            codec_id=args.codec_id,
            batch_size=args.batch_size,
            grad_accum_steps=args.grad_accum_steps,
            max_steps=args.max_steps,
            lr=args.lr,
            seed=args.seed,
        )
        fit_multidomain_procrustes(
            out_dir / "procrustes_v2",
            n_calib=args.n_calib,
            use_hf_datasets=not args.offline_corpus,
        )
        evaluate_gate1(
            Path(train_summary["best_checkpoint"]),
            out_dir / "gate1_report.json",
            n_mbpp_tasks=args.n_mbpp_tasks,
        )


if __name__ == "__main__":
    main()
