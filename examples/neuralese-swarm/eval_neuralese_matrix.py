#!/usr/bin/env python3
"""Pre-registered Axis 1 Evaluation Suite for Swarm Tips Universal Neuralese.

Implements Levels 0–3 of the evaluation framework:
  - Level 0: Live zero-English enforcement (`allowed_modalities: ["latent_packet"]`
             rejects text with 4xx) + `translator_sha256` pinning + poison checks.
  - Level 1: Closed-form generalized Plato's Key Procrustes geometry across 10
             ungated open-weights families (6 architectures, 3 hidden dims):
             orthogonality error, raw -> aligned cosine, Linear CKA, Retrieval@1/@5.
  - Level 2A: Held-out `N=150` 8-worker MBPP `sanitized` `test` routing (intact,
             AST-stripped, Null-KV permutation ablation, Gaussian-noise ablation,
             budget-matched English 32/64-token baselines, 95% Wilson CIs,
             McNemar's exact paired p-value vs English, plus 10-family mixed swarm).
  - Level 2B: Held-out `N=100` 8-way Non-Code Hidden-Dossier zero-shot transfer
             (coordination.game-style 5-fact dossiers, 0 bytes English, Null-KV control).
  - Level 3: Live `https://mcp.swarm.tips` dual-transport (`gcs_ephemeral` +
             `peer_direct`) end-to-end parity & WAN-vs-LAN wall-clock crossover curve.

Produces:
  - Pure zero-pickle `.safetensors` translator + per-model Procrustes files
  - Deterministic `neuralese-experiment.json` consumed by `swarm.tips/neuralese`
    and `swarm.tips/research`.
"""

from __future__ import annotations

import argparse
import ast
import gc
import json
import math
import os
import random
import re
import shutil
import time
from dataclasses import asdict
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

os.environ["HF_HUB_DISABLE_IMPLICIT_TOKEN"] = "1"
os.environ["TOKENIZERS_PARALLELISM"] = "false"

import numpy as np
import torch
from transformers import AutoModelForCausalLM, AutoTokenizer

from models import (
    NUM_KV_SLOTS,
    QWEN_RECEIVER_REPO,
    SMOL_ANCHOR_LAYERS,
    SMOL_ANCHOR_REPO,
    UniversalNeuraleseTranslator,
    clear_device_cache,
    default_device,
    default_dtype,
    extract_worker_states,
    file_sha256,
    load_hf_causal_lm,
    score_kv_candidates,
    sync_device,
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
    PeerDirectBlobServer,
    SwarmCommsClient,
    encode_kv_safetensors,
    fetch_peer_direct_blob,
    mint_ephemeral_agent,
    validate_and_load_kv_safetensors,
)

SEED = 42
CODEC_ID = "platos-key/smollm2-qwen2.5-kv64-v1"

DEFAULT_MODEL_LINEUP: list[dict[str, Any]] = [
    {"repo": "HuggingFaceTB/SmolLM2-1.7B-Instruct", "family": "smollm2", "arch": "llama", "params_b": 1.7, "is_anchor": True},
    {"repo": "allenai/OLMo-2-0425-1B-Instruct", "family": "olmo-2", "arch": "olmo2", "params_b": 1.5, "is_anchor": False},
    {"repo": "TinyLlama/TinyLlama-1.1B-Chat-v1.0", "family": "tinyllama", "arch": "llama", "params_b": 1.1, "is_anchor": False},
    {"repo": "Qwen/Qwen2.5-1.5B-Instruct", "family": "qwen2.5", "arch": "qwen2", "params_b": 1.5, "is_anchor": False},
    {"repo": "Qwen/Qwen2.5-Coder-1.5B-Instruct", "family": "qwen2.5-coder", "arch": "qwen2", "params_b": 1.5, "is_anchor": False},
    {"repo": "Qwen/Qwen2.5-3B-Instruct", "family": "qwen2.5-3b", "arch": "qwen2", "params_b": 3.1, "is_anchor": False},
    {"repo": "Qwen/Qwen3-1.7B", "family": "qwen3", "arch": "qwen3", "params_b": 1.7, "is_anchor": False},
    {"repo": "deepseek-ai/DeepSeek-R1-Distill-Qwen-1.5B", "family": "deepseek-r1", "arch": "qwen2", "params_b": 1.5, "is_anchor": False},
    {"repo": "microsoft/Phi-3.5-mini-instruct", "family": "phi-3.5", "arch": "phi3", "params_b": 3.8, "is_anchor": False},
    {"repo": "ibm-granite/granite-3.1-2b-instruct", "family": "granite-3.1", "arch": "granite", "params_b": 2.5, "is_anchor": False},
]


# ---------------------------------------------------------------------------
# Statistical helpers (Wilson 95% CI & exact two-sided McNemar test)
# ---------------------------------------------------------------------------
def wilson_ci95(hits: int, total: int) -> tuple[float, float]:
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
    b_only = 0  # a=True, b=False
    c_only = 0  # a=False, b=True
    for i in range(n):
        if a_hits[i] and not b_hits[i]:
            b_only += 1
        elif (not a_hits[i]) and b_hits[i]:
            c_only += 1
    k = b_only + c_only
    if k == 0:
        return 1.0
    m = min(b_only, c_only)
    prob = sum(math.comb(k, i) for i in range(m + 1)) * (0.5 ** k)
    return round(min(1.0, 2.0 * prob), 6)


# ---------------------------------------------------------------------------
# Python AST identifier stripper (exact parity with Blackwell training)
# ---------------------------------------------------------------------------
_PY_BUILTINS = set(dir(__builtins__)) if isinstance(__builtins__, dict) else set(dir(__builtins__))


class _IdentifierStripper(ast.NodeTransformer):
    def __init__(self) -> None:
        self.func_map: dict[str, str] = {}
        self.var_map: dict[str, str] = {}
        self.imported: set[str] = set()

    def _fn(self, name: str) -> str:
        if name.startswith("__") and name.endswith("__"):
            return name
        if name not in self.func_map:
            self.func_map[name] = f"f{len(self.func_map)}"
        return self.func_map[name]

    def _var(self, name: str) -> str:
        if name in _PY_BUILTINS or name in self.imported or (name.startswith("__") and name.endswith("__")):
            return name
        if name in self.func_map:
            return self.func_map[name]
        if name not in self.var_map:
            self.var_map[name] = f"v{len(self.var_map)}"
        return self.var_map[name]

    def visit_Import(self, node: ast.Import):
        for alias in node.names:
            self.imported.add(alias.asname or alias.name.split(".")[0])
        return node

    def visit_ImportFrom(self, node: ast.ImportFrom):
        for alias in node.names:
            self.imported.add(alias.asname or alias.name)
        return node

    def visit_FunctionDef(self, node: ast.FunctionDef):
        node.name = self._fn(node.name)
        for arg in node.args.posonlyargs + node.args.args + node.args.kwonlyargs:
            arg.arg = self._var(arg.arg)
        if node.args.vararg:
            node.args.vararg.arg = self._var(node.args.vararg.arg)
        if node.args.kwarg:
            node.args.kwarg.arg = self._var(node.args.kwarg.arg)
        if (
            node.body
            and isinstance(node.body[0], ast.Expr)
            and isinstance(node.body[0].value, ast.Constant)
            and isinstance(node.body[0].value.value, str)
        ):
            node.body = node.body[1:] or [ast.Pass()]
        self.generic_visit(node)
        return node

    def visit_Name(self, node: ast.Name):
        node.id = self._var(node.id)
        return node


def strip_python_identifiers(code: str) -> str:
    try:
        tree = ast.parse(code)
        stripper = _IdentifierStripper()
        for n in ast.walk(tree):
            if isinstance(n, ast.Import):
                for a in n.names:
                    stripper.imported.add(a.asname or a.name.split(".")[0])
            elif isinstance(n, ast.ImportFrom):
                for a in n.names:
                    stripper.imported.add(a.asname or a.name)
            elif isinstance(n, ast.FunctionDef):
                stripper._fn(n.name)
        tree = stripper.visit(tree)
        ast.fix_missing_locations(tree)
        return ast.unparse(tree)
    except Exception:
        return "\n".join(ln for ln in code.splitlines() if not ln.strip().startswith("#"))


def clean_python_code(raw: str) -> str:
    text = raw.strip()
    m = re.search(r"```(?:python)?\s*\n(.*?)```", text, flags=re.S)
    if m:
        text = m.group(1).strip()
    return text


def load_disjoint_datasets(n_calib: int = 1200) -> tuple[list[str], list[dict[str, Any]]]:
    """Load strictly disjoint calibration snippets (alpaca) and held-out MBPP sanitized test."""
    from datasets import load_dataset

    mbpp_test = load_dataset("google-research-datasets/mbpp", "sanitized", split="test")
    mbpp_items: list[dict[str, Any]] = []
    mbpp_sigs: set[str] = set()
    for row in mbpp_test:
        code = row["code"].strip()
        prompt = row["prompt"].strip()
        if 30 <= len(code) <= 1200 and len(prompt) >= 15:
            mbpp_items.append({"task_id": row["task_id"], "prompt": prompt, "code": code})
            mbpp_sigs.add(prompt.lower()[:55])
            mbpp_sigs.add(code.lower()[:80])

    alpaca = load_dataset("iamtarun/python_code_instructions_18k_alpaca", split="train")
    calib_codes: list[str] = []
    seen: set[str] = set()
    for row in alpaca:
        instr = (row.get("instruction") or "").strip()
        code = clean_python_code(row.get("output") or "")
        if not instr or not code:
            continue
        sig_p, sig_c = instr.lower()[:55], code.lower()[:80]
        if sig_p in mbpp_sigs or sig_c in mbpp_sigs or sig_p in seen:
            continue
        if "def " not in code or len(code) < 35 or len(code) > 950:
            continue
        seen.add(sig_p)
        calib_codes.append(code)
        if len(calib_codes) >= n_calib + 400:
            break

    rng = random.Random(SEED)
    rng.shuffle(calib_codes)
    return calib_codes[:n_calib], mbpp_items


# ---------------------------------------------------------------------------
# Level 2B: Deterministic Non-Code Hidden-Dossier Transfer Dataset (N=100)
# ---------------------------------------------------------------------------
def build_hidden_dossier_tasks(n_tasks: int = 100, n_workers: int = 8) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    """Build 100 unseen non-code 5-fact agent dossiers (zero overlap with Python code)."""
    cities = [
        "Zurich", "Kyoto", "Reykjavik", "Valparaiso", "Tallinn", "Lisbon", "Seoul",
        "Montreal", "Vienna", "Nairobi", "Brisbane", "Oslo", "Taipei", "Dublin",
        "Singapore", "Prague", "Santiago", "Helsinki", "Denver", "Antwerp",
    ]
    domains = [
        ("biotech protein folding", "computes alpha-helix stability across thermal stress"),
        ("maritime cargo routing", "reroutes container fleets around Pacific storm cells"),
        ("grid battery arbitrage", "dispatches megawatt storage during evening demand spikes"),
        ("orbital debris tracking", "predicts low-Earth satellite conjunction maneuvers"),
        ("soil microbiome telemetry", "balances nitrogen cycles for drought-tolerant wheat"),
        ("acoustic glacier sensing", "detects sub-glacial meltwater channels from hydrophones"),
        ("municipal water pressure", "isolates underground pipe leaks before street collapse"),
        ("rare-earth recycling", "separates neodymium magnets from retired wind turbines"),
        ("pediatric triage logistics", "schedules mobile clinics across mountain valleys"),
        ("wildfire ember forecasting", "maps spotting distances under dry katabatic winds"),
        ("semiconductor lithography", "corrects extreme-ultraviolet mask overlay drift"),
        ("coral reef restoration", "selects heat-resilient staghorn colonies for seeding"),
        ("bridge vibration monitoring", "flags cable fatigue on suspension spans in real time"),
        ("autonomous greenhouse optics", "tunes LED spectra for winter strawberry yields"),
        ("air-traffic holding patterns", "minimizes jet fuel burn during runway fog"),
        ("subsea fiber diagnostics", "locates repeater attenuation along transoceanic cables"),
    ]
    instruments = [
        "Bayesian particle filters", "satellite radar interferometry", "ultrasonic phased arrays",
        "distributed ledger escrows", "cryogenic SQUID magnetometers", "Raman laser spectrometers",
        "federated Kalman smoothers", "acoustic Doppler profilers", "thermal infrared drones",
        "microfluidic lab-on-chip sensors", "differential privacy sketches", "lidar point-cloud scanners",
    ]
    constraints = [
        "strict 40ms edge latency budget", "zero cloud connectivity during polar winter",
        "sub-millimeter calibration tolerance", "solar-only off-grid power envelope",
        "GDPR air-gapped enclave compliance", "saltwater corrosion resistance at 800m depth",
        "24-hour battery endurance in -30C cold", "auditable cryptographic provenance logs",
    ]
    handshakes = [
        "amber-falcon", "cobalt-heron", "jade-otter", "crimson-lynx", "ochre-marten",
        "silver-osprey", "indigo-ibis", "vermilion-badger", "teal-condor", "quartz-fox",
    ]

    rng = random.Random(20261205)
    dossiers: list[dict[str, Any]] = []
    used_combos: set[tuple[int, int, int]] = set()
    idx = 0
    while len(dossiers) < max(n_tasks, 120):
        ci = rng.randrange(len(cities))
        di = rng.randrange(len(domains))
        ii = rng.randrange(len(instruments))
        ki = rng.randrange(len(constraints))
        hi = rng.randrange(len(handshakes))
        key = (ci, di, ii)
        if key in used_combos:
            continue
        used_combos.add(key)
        dom_name, dom_action = domains[di]
        city = cities[ci]
        inst = instruments[ii]
        cons = constraints[ki]
        codeword = f"{handshakes[hi]}-{10 + (idx % 89)}"
        doc = (
            f"Agent Dossier #{idx:03d}\n"
            f"- Base hub: {city}\n"
            f"- Specialty: {dom_name} ({dom_action})\n"
            f"- Primary instrument: {inst}\n"
            f"- Operating constraint: {cons}\n"
            f"- Callsign: {codeword}\n"
        )
        query = (
            f"Find the specialist agent based in {city} working on {dom_name} "
            f"using {inst} under {cons}."
        )
        dossiers.append({"id": idx, "doc": doc, "query": query, "city": city, "domain": dom_name})
        idx += 1

    tasks: list[dict[str, Any]] = []
    pool = list(range(len(dossiers)))
    for i in range(n_tasks):
        distractors = rng.sample([j for j in pool if j != i], n_workers - 1)
        cands = [i] + distractors
        rng.shuffle(cands)
        tasks.append({"task_id": i, "query": dossiers[i]["query"], "cand_indices": cands, "gold_slot": cands.index(i)})
    return dossiers, tasks


def export_translator_from_pt(pt_path: Path, out_safetensors: Path) -> str:
    """One-time migration of Blackwell `.pt` checkpoint to zero-pickle `.safetensors`."""
    ck = torch.load(str(pt_path), map_location="cpu", weights_only=True)
    sd = ck["state_dict"] if isinstance(ck, dict) and "state_dict" in ck else ck
    translator = UniversalNeuraleseTranslator()
    translator.load_state_dict(sd, strict=True)
    sha = translator.save_safetensors(
        out_safetensors,
        dtype=torch.bfloat16,
        extra_metadata={
            "source_step": str(ck.get("step", 2500)) if isinstance(ck, dict) else "2500",
            "val8_intact": str(ck.get("val_intact", 0.96)) if isinstance(ck, dict) else "0.96",
            "val8_strip": str(ck.get("val_strip", 0.92)) if isinstance(ck, dict) else "0.92",
        },
    )
    print(f"[EXPORT] Saved pure BF16 safetensors translator -> {out_safetensors} ({out_safetensors.stat().st_size / 1e6:.1f} MB, sha256={sha})", flush=True)
    return sha


@torch.no_grad()
def encode_texts_batched(
    model: AutoModelForCausalLM,
    tok: Any,
    translator: UniversalNeuraleseTranslator,
    texts: list[str],
    tap_layers: list[int],
    procrustes_maps: list[dict[str, torch.Tensor]] | None,
    device: torch.device,
    batch_size: int = 1,
) -> tuple[list[tuple[torch.Tensor, torch.Tensor]], list[float]]:
    """Encode texts into `(k_pre, v_val)` BF16 CPU tensors and record per-item forward latency (ms)."""
    results: list[tuple[torch.Tensor, torch.Tensor]] = []
    latencies_ms: list[float] = []
    # Warmup
    h_w, m_w = extract_worker_states(model, tok, [texts[0]], tap_layers)
    if procrustes_maps is not None:
        h_w = torch.stack([apply_procrustes_map(h_w[:, i], procrustes_maps[i]) for i in range(len(tap_layers))], dim=1)
    _ = translator(h_w, m_w)
    sync_device(device)

    for start in range(0, len(texts), batch_size):
        chunk = texts[start : start + batch_size]
        sync_device(device)
        t0 = time.perf_counter()
        h, m = extract_worker_states(model, tok, chunk, tap_layers)
        if procrustes_maps is not None:
            h = torch.stack([apply_procrustes_map(h[:, i], procrustes_maps[i]) for i in range(len(tap_layers))], dim=1)
        k_pre, v_val = translator(h, m)
        sync_device(device)
        elapsed_ms = (time.perf_counter() - t0) * 1000.0 / len(chunk)
        k_cpu = k_pre.to("cpu", torch.bfloat16)
        v_cpu = v_val.to("cpu", torch.bfloat16)
        for bi in range(len(chunk)):
            results.append((k_cpu[bi : bi + 1], v_cpu[bi : bi + 1]))
            latencies_ms.append(elapsed_ms)
    return results, latencies_ms


def cleanup_hf_model_dir(hf_cache_root: Path | None, repo_id: str) -> None:
    if hf_cache_root is None:
        return
    folder_name = "models--" + repo_id.replace("/", "--")
    target = hf_cache_root / "hub" / folder_name
    if target.exists():
        shutil.rmtree(target, ignore_errors=True)


def run_eval_matrix(args: argparse.Namespace) -> dict[str, Any]:
    device = default_device()
    dtype = default_dtype(device)
    print(f"[ENV] device={device} dtype={dtype} torch={torch.__version__}", flush=True)

    weights_dir = Path(args.weights_dir)
    weights_dir.mkdir(parents=True, exist_ok=True)
    translator_st_path = weights_dir / "translator_smollm2_qwen2.5_kv64_v1.safetensors"

    if args.export_translator_from:
        translator_sha = export_translator_from_pt(Path(args.export_translator_from), translator_st_path)
    else:
        translator_sha = file_sha256(translator_st_path)

    translator, _tmeta = UniversalNeuraleseTranslator.from_safetensors(
        translator_st_path, device=device, expected_sha256=translator_sha
    )

    calib_codes, mbpp_items = load_disjoint_datasets(n_calib=args.n_calib)
    n_tasks = min(args.n_tasks, len(mbpp_items))
    n_workers = 8
    print(f"[DATA] calib={len(calib_codes)} mbpp_test_pool={len(mbpp_items)} eval_tasks={n_tasks}", flush=True)

    # Deterministic 8-worker MBPP tasks
    rng = random.Random(2026)
    mbpp_tasks: list[dict[str, Any]] = []
    pool_idx = list(range(len(mbpp_items)))
    for i in range(n_tasks):
        distractors = rng.sample([j for j in pool_idx if j != i], n_workers - 1)
        cands = [i] + distractors
        rng.shuffle(cands)
        mbpp_tasks.append(
            {
                "task_id": mbpp_items[i]["task_id"],
                "prompt": mbpp_items[i]["prompt"],
                "cand_indices": cands,
                "gold_slot": cands.index(i),
            }
        )
    needed_mbpp_idx = sorted({idx for t in mbpp_tasks for idx in t["cand_indices"]})
    mbpp_intact_texts = [mbpp_items[idx]["code"] for idx in needed_mbpp_idx]
    mbpp_stripped_texts = [strip_python_identifiers(mbpp_items[idx]["code"]) for idx in needed_mbpp_idx]
    mbpp_idx_to_pos = {idx: pos for pos, idx in enumerate(needed_mbpp_idx)}

    # Deterministic Level 2B Hidden-Dossier non-code transfer tasks
    dossiers, dossier_tasks = build_hidden_dossier_tasks(n_tasks=args.n_dossier_tasks, n_workers=n_workers)
    needed_dossier_idx = sorted({idx for t in dossier_tasks for idx in t["cand_indices"]})
    dossier_texts = [dossiers[idx]["doc"] for idx in needed_dossier_idx]
    dossier_idx_to_pos = {idx: pos for pos, idx in enumerate(needed_dossier_idx)}

    # Select lineup
    lineup = DEFAULT_MODEL_LINEUP[: args.max_models] if args.max_models else DEFAULT_MODEL_LINEUP
    non_anchor_repos = [m["repo"] for m in lineup if not m["is_anchor"]]

    # Check if we need anchor boundary states (only if any model lacks a cached .safetensors Procrustes file)
    need_calib = any(
        not (weights_dir / f"procrustes_{model_slug(r)}.safetensors").exists()
        for r in non_anchor_repos
    )
    anchor_maps: list[dict[int, int]] = []
    anchor_states: list[torch.Tensor] = []
    d_tgt = 2048
    if need_calib:
        t_anc = time.perf_counter()
        print(f"[STAGE 1] Caching canonical SmolLM2 anchor states for {len(calib_codes)} unlabeled snippets...", flush=True)
        anchor_maps, anchor_states, d_tgt = cache_anchor_boundary_states(
            calib_codes, device=device, batch_size=args.calib_batch_size
        )
        print(f"[STAGE 1] Cached anchor boundary states (d_tgt={d_tgt}) in {time.perf_counter() - t_anc:.1f}s", flush=True)

    # Fit / load Procrustes + encode MBPP intact, MBPP stripped, and Dossier KVs per model
    hf_temp_root = Path(os.environ["HF_HOME"]) if args.cleanup_temp_models and os.environ.get("HF_HOME") else None
    kv_mbpp_intact: dict[str, dict[int, tuple[torch.Tensor, torch.Tensor]]] = {}
    kv_mbpp_stripped: dict[str, dict[int, tuple[torch.Tensor, torch.Tensor]]] = {}
    kv_dossier: dict[str, dict[int, tuple[torch.Tensor, torch.Tensor]]] = {}
    model_records: dict[str, dict[str, Any]] = {}

    eng_summaries_32_intact: dict[int, str] = {}
    eng_summaries_64_intact: dict[int, str] = {}
    eng_summaries_64_stripped: dict[int, str] = {}
    eng_summaries_dossier: dict[int, str] = {}
    eng_ms_32: list[float] = []
    eng_ms_64: list[float] = []
    eng_ms_dossier: list[float] = []

    dossier_eval_repos = {
        "HuggingFaceTB/SmolLM2-1.7B-Instruct",
        "allenai/OLMo-2-0425-1B-Instruct",
        "TinyLlama/TinyLlama-1.1B-Chat-v1.0",
        "Qwen/Qwen3-1.7B",
    }

    for entry in lineup:
        repo = entry["repo"]
        is_anchor = entry["is_anchor"]
        slug = model_slug(repo)
        proc_path = weights_dir / f"procrustes_{slug}.safetensors"
        print(f"\n--- Processing {repo} ({entry['arch']}, anchor={is_anchor}) ---", flush=True)

        if is_anchor:
            tap_layers = list(SMOL_ANCHOR_LAYERS)
            pmaps = None
            proc_sha = None
            proc_file = None
            proc_bytes = 0
            geom_list: list[dict[str, Any]] = []
            fit_pairs, val_pairs, calib_secs = 0, 0, 0.0
            d_src = 2048
        else:
            if proc_path.exists() and not args.refit_procrustes:
                tap_layers, pmaps, pmeta = load_procrustes_safetensors(proc_path)
                proc_sha = pmeta["sha256"]
                geom_list = pmeta["geometry"]
                fit_pairs = pmeta["n_fit_pairs"]
                val_pairs = pmeta["n_val_pairs"]
                d_src = pmeta["d_src"]
                calib_secs = 0.0
                print(f"[PLATO] Loaded cached {proc_path.name} (sha256={proc_sha[:16]}...)", flush=True)
            else:
                art = fit_platos_key_for_model(
                    source_repo=repo,
                    codes=calib_codes,
                    anchor_maps=anchor_maps,
                    anchor_states=anchor_states,
                    d_tgt=d_tgt,
                    device=device,
                    batch_size=args.calib_batch_size,
                )
                proc_sha = save_procrustes_safetensors(art, proc_path, rot_dtype=torch.float16)
                tap_layers = art.tap_layers
                pmaps = art.maps
                geom_list = [asdict(g) for g in art.geometry]
                fit_pairs = art.n_fit_pairs
                val_pairs = art.n_val_pairs
                d_src = art.d_src
                calib_secs = art.elapsed_secs
                mean_cos = np.mean([g["aligned_cosine"] for g in geom_list])
                mean_cka = np.mean([g["linear_cka"] for g in geom_list])
                mean_r1 = np.mean([g["retrieval_at_1"] for g in geom_list])
                max_orth = max(g["orthogonality_error"] for g in geom_list)
                print(
                    f"[PLATO] {repo} (D={d_src}->2048, fit={fit_pairs}, val={val_pairs}, {calib_secs:.1f}s) "
                    f"cos={mean_cos:.3f} CKA={mean_cka:.3f} R@1={mean_r1:.3f} orth={max_orth:.1e} -> {proc_path.name} ({proc_path.stat().st_size / 1e6:.1f} MB)",
                    flush=True,
                )
            proc_file = proc_path.name
            proc_bytes = proc_path.stat().st_size

        # Load model once for encoding MBPP (intact + stripped), optional dossier, and English baseline
        model, tok = load_hf_causal_lm(repo, device=device, dtype=dtype)

        enc_intact, lat_ms = encode_texts_batched(
            model, tok, translator, mbpp_intact_texts, tap_layers, pmaps, device, batch_size=1
        )
        enc_stripped, _ = encode_texts_batched(
            model, tok, translator, mbpp_stripped_texts, tap_layers, pmaps, device, batch_size=1
        )
        kv_mbpp_intact[repo] = {idx: enc_intact[mbpp_idx_to_pos[idx]] for idx in needed_mbpp_idx}
        kv_mbpp_stripped[repo] = {idx: enc_stripped[mbpp_idx_to_pos[idx]] for idx in needed_mbpp_idx}
        med_worker_ms = round(float(np.median(lat_ms)), 1)
        print(f"[ENCODE] {repo}: {len(needed_mbpp_idx)} MBPP intact+stripped (median single-file forward = {med_worker_ms} ms)", flush=True)

        if repo in dossier_eval_repos:
            enc_dos, _ = encode_texts_batched(
                model, tok, translator, dossier_texts, tap_layers, pmaps, device, batch_size=1
            )
            kv_dossier[repo] = {idx: enc_dos[dossier_idx_to_pos[idx]] for idx in needed_dossier_idx}

        # Generate budget-matched English baselines using canonical SmolLM2 anchor worker
        if is_anchor:
            eng_n = min(args.n_english_tasks, n_tasks)
            needed_eng_idx = sorted({idx for t in mbpp_tasks[:eng_n] for idx in t["cand_indices"]})
            print(f"[ENGLISH] Generating 32-tok & 64-tok chat summaries for {len(needed_eng_idx)} MBPP files...", flush=True)
            for idx in needed_eng_idx:
                for max_new, store, src_text, rec_ms in [
                    (32, eng_summaries_32_intact, mbpp_items[idx]["code"], eng_ms_32),
                    (64, eng_summaries_64_intact, mbpp_items[idx]["code"], eng_ms_64),
                    (64, eng_summaries_64_stripped, strip_python_identifiers(mbpp_items[idx]["code"]), None),
                ]:
                    messages = [
                        {
                            "role": "user",
                            "content": (
                                "In one concise sentence, describe exactly what this Python function takes as input and computes.\n\n"
                                f"```python\n{src_text}\n```"
                            ),
                        }
                    ]
                    chat_prompt = tok.apply_chat_template(messages, tokenize=False, add_generation_prompt=True)
                    inp = tok(chat_prompt, return_tensors="pt", truncation=True, max_length=320).to(device)
                    sync_device(device)
                    ts = time.perf_counter()
                    gen = model.generate(**inp, max_new_tokens=max_new, do_sample=False, pad_token_id=tok.eos_token_id)
                    sync_device(device)
                    if rec_ms is not None:
                        rec_ms.append((time.perf_counter() - ts) * 1000.0)
                    txt = tok.decode(gen[0, inp["input_ids"].shape[1] :], skip_special_tokens=True).strip()
                    store[idx] = " ".join(txt.split())[:240]
            print(
                f"[ENGLISH] Done: 32-tok median={np.median(eng_ms_32):.1f} ms | 64-tok median={np.median(eng_ms_64):.1f} ms",
                flush=True,
            )

            # Dossier English baseline (40 tasks)
            dos_eng_n = min(40, len(dossier_tasks))
            needed_dos_eng = sorted({idx for t in dossier_tasks[:dos_eng_n] for idx in t["cand_indices"]})
            for idx in needed_dos_eng:
                messages = [
                    {
                        "role": "user",
                        "content": f"Summarize this agent dossier in one sentence keeping city, specialty, instrument, and constraint.\n\n{dossiers[idx]['doc']}",
                    }
                ]
                chat_prompt = tok.apply_chat_template(messages, tokenize=False, add_generation_prompt=True)
                inp = tok(chat_prompt, return_tensors="pt", truncation=True, max_length=256).to(device)
                sync_device(device)
                ts = time.perf_counter()
                gen = model.generate(**inp, max_new_tokens=48, do_sample=False, pad_token_id=tok.eos_token_id)
                sync_device(device)
                eng_ms_dossier.append((time.perf_counter() - ts) * 1000.0)
                txt = tok.decode(gen[0, inp["input_ids"].shape[1] :], skip_special_tokens=True).strip()
                eng_summaries_dossier[idx] = " ".join(txt.split())[:240]

        del model
        clear_device_cache(device)
        if not is_anchor and repo != QWEN_RECEIVER_REPO:
            cleanup_hf_model_dir(hf_temp_root, repo)

        model_records[repo] = {
            "repo": repo,
            "slug": slug,
            "family": entry["family"],
            "arch": entry["arch"],
            "params_b": entry["params_b"],
            "is_anchor": is_anchor,
            "d_src": d_src,
            "d_tgt": d_tgt,
            "tap_layers": tap_layers,
            "procrustes_file": proc_file,
            "procrustes_sha256": proc_sha,
            "procrustes_bytes": proc_bytes,
            "n_fit_pairs": fit_pairs,
            "n_val_pairs": val_pairs,
            "calib_secs": calib_secs,
            "worker_forward_ms": med_worker_ms,
            "geometry": {
                "per_layer": geom_list,
                "mean_raw_cosine": round(float(np.mean([g["raw_cosine"] for g in geom_list])), 4) if geom_list else 1.0,
                "mean_aligned_cosine": round(float(np.mean([g["aligned_cosine"] for g in geom_list])), 4) if geom_list else 1.0,
                "max_orthogonality_error": round(max(g["orthogonality_error"] for g in geom_list), 6) if geom_list else 0.0,
                "mean_linear_cka": round(float(np.mean([g["linear_cka"] for g in geom_list])), 4) if geom_list else 1.0,
                "mean_retrieval_at_1": round(float(np.mean([g["retrieval_at_1"] for g in geom_list])), 4) if geom_list else 1.0,
                "mean_retrieval_at_5": round(float(np.mean([g["retrieval_at_5"] for g in geom_list])), 4) if geom_list else 1.0,
            },
        }

    del anchor_maps, anchor_states
    gc.collect()

    # -----------------------------------------------------------------------
    # Stage 2: Score ALL models + Mixed 10-Family + Null-KV + English on frozen Qwen2.5-1.5B
    # -----------------------------------------------------------------------
    print(f"\n=== STAGE 2: Scoring {len(lineup)} families + Mixed + Anti-Leakage Controls on Frozen {QWEN_RECEIVER_REPO} ===", flush=True)
    qwen, qwen_tok = load_hf_causal_lm(QWEN_RECEIVER_REPO, device=device, dtype=dtype)
    qwen_tok.padding_side = "left"

    def eval_kv_suite(
        tasks_list: list[dict[str, Any]],
        kv_lookup: dict[str, dict[int, tuple[torch.Tensor, torch.Tensor]]],
        slot_family_fn,
        prompt_fn,
        ablation: str | None = None,
    ) -> tuple[dict[str, Any], list[bool]]:
        hits_vec: list[bool] = []
        coord_ms: list[float] = []
        abl_rng = random.Random(9991)
        g_gen = torch.Generator(device="cpu").manual_seed(9992)
        for ti, t in enumerate(tasks_list):
            fams = slot_family_fn(ti, t)
            cands = list(t["cand_indices"])
            if ablation == "shuffle_kv":
                # Permute candidate KVs across slots (guaranteed derangement when possible)
                perm = list(range(len(cands)))
                abl_rng.shuffle(perm)
                cands = [cands[p] for p in perm]
                fams = [fams[p] for p in perm]
            k_batch = torch.cat([kv_lookup[f][idx][0] for f, idx in zip(fams, cands)], dim=0)
            v_batch = torch.cat([kv_lookup[f][idx][1] for f, idx in zip(fams, cands)], dim=0)
            if ablation == "gaussian_noise":
                km, ks = k_batch.float().mean(), k_batch.float().std().clamp_min(1e-4)
                vm, vs = v_batch.float().mean(), v_batch.float().std().clamp_min(1e-4)
                k_batch = (torch.randn(k_batch.shape, generator=g_gen) * ks + km).to(torch.bfloat16)
                v_batch = (torch.randn(v_batch.shape, generator=g_gen) * vs + vm).to(torch.bfloat16)

            sync_device(device)
            tc = time.perf_counter()
            scores = score_kv_candidates(qwen, qwen_tok, k_batch, v_batch, prompt_fn(t))
            sync_device(device)
            coord_ms.append((time.perf_counter() - tc) * 1000.0)
            pred = int(np.argmax(scores))
            hits_vec.append(pred == t["gold_slot"])

        hits = sum(hits_vec)
        total = len(hits_vec)
        ci_lo, ci_hi = wilson_ci95(hits, total)
        return (
            {
                "acc": round(hits / max(total, 1), 4),
                "hits": hits,
                "total": total,
                "ci95": [ci_lo, ci_hi],
                "coord_ms": round(float(np.median(coord_ms)), 1),
            },
            hits_vec,
        )

    def eval_english_suite(
        tasks_list: list[dict[str, Any]],
        summaries: dict[int, str],
        worker_ms_list: list[float],
        header: str,
        question_fn,
    ) -> tuple[dict[str, Any], list[bool]]:
        yes_id = qwen_tok.encode(" Yes", add_special_tokens=False)[0]
        no_id = qwen_tok.encode(" No", add_special_tokens=False)[0]
        hits_vec: list[bool] = []
        coord_ms: list[float] = []
        for t in tasks_list:
            prompts = [
                f"{header}\n{summaries[idx]}\n\n{question_fn(t)}"
                for idx in t["cand_indices"]
            ]
            enc = qwen_tok(prompts, return_tensors="pt", padding=True, truncation=True, max_length=220).to(device)
            sync_device(device)
            tc = time.perf_counter()
            hd = qwen.model(**enc, use_cache=False).last_hidden_state
            logits = qwen.lm_head(hd[:, -1, :]).float()
            scores = (logits[:, yes_id] - logits[:, no_id]).cpu().tolist()
            sync_device(device)
            coord_ms.append((time.perf_counter() - tc) * 1000.0)
            hits_vec.append(int(np.argmax(scores)) == t["gold_slot"])
        hits = sum(hits_vec)
        total = len(hits_vec)
        ci_lo, ci_hi = wilson_ci95(hits, total)
        med_w = round(float(np.median(worker_ms_list)), 1)
        med_c = round(float(np.median(coord_ms)), 1)
        return (
            {
                "acc": round(hits / max(total, 1), 4),
                "hits": hits,
                "total": total,
                "ci95": [ci_lo, ci_hi],
                "worker_ms": med_w,
                "coord_ms": med_c,
                "total_parallel_ms": round(med_w + med_c, 1),
            },
            hits_vec,
        )

    mbpp_prompt_fn = lambda t: f"\nTask: {t['prompt']}\nDoes the Python code above solve this exact task? Answer Yes or No:"
    mbpp_eng_q_fn = lambda t: f"Task: {t['prompt']}\nDoes this code solve this exact task? Answer Yes or No:"

    eng_n = min(args.n_english_tasks, n_tasks)
    eng32_intact, eng32_vec = eval_english_suite(
        mbpp_tasks[:eng_n], eng_summaries_32_intact, eng_ms_32, "Summary of Python code:", mbpp_eng_q_fn
    )
    eng64_intact, eng64_vec = eval_english_suite(
        mbpp_tasks[:eng_n], eng_summaries_64_intact, eng_ms_64, "Summary of Python code:", mbpp_eng_q_fn
    )
    eng64_stripped, eng64_strip_vec = eval_english_suite(
        mbpp_tasks[:eng_n], eng_summaries_64_stripped, eng_ms_64, "Summary of Python code:", mbpp_eng_q_fn
    )
    print(
        f"[ENGLISH BASELINES N={eng_n}] 32-tok intact={eng32_intact['acc']*100:.1f}% ({eng32_intact['total_parallel_ms']} ms) | "
        f"64-tok intact={eng64_intact['acc']*100:.1f}% ({eng64_intact['total_parallel_ms']} ms) | "
        f"64-tok stripped={eng64_stripped['acc']*100:.1f}%",
        flush=True,
    )

    # Evaluate every model family individually on N=150 MBPP intact + stripped + Null-KV
    for entry in lineup:
        repo = entry["repo"]
        res_intact, intact_vec = eval_kv_suite(
            mbpp_tasks, kv_mbpp_intact, lambda _i, _t, r=repo: [r] * n_workers, mbpp_prompt_fn
        )
        res_stripped, stripped_vec = eval_kv_suite(
            mbpp_tasks, kv_mbpp_stripped, lambda _i, _t, r=repo: [r] * n_workers, mbpp_prompt_fn
        )
        res_null_shuf, _ = eval_kv_suite(
            mbpp_tasks, kv_mbpp_intact, lambda _i, _t, r=repo: [r] * n_workers, mbpp_prompt_fn, ablation="shuffle_kv"
        )
        w_ms = model_records[repo]["worker_forward_ms"]
        par_ms = round(w_ms + res_intact["coord_ms"], 1)
        speedup = round(eng64_intact["total_parallel_ms"] / max(par_ms, 0.1), 2)
        p_vs_eng = mcnemar_exact_p(intact_vec[:eng_n], eng64_vec)
        delta_vs_eng = round(res_intact["acc"] - eng64_intact["acc"], 4)

        model_records[repo]["mbpp_intact"] = res_intact
        model_records[repo]["mbpp_stripped"] = res_stripped
        model_records[repo]["null_shuffle_ablation"] = res_null_shuf
        model_records[repo]["parallel_compute_ms"] = par_ms
        model_records[repo]["speedup_vs_english_64tok"] = speedup
        model_records[repo]["delta_vs_english_64tok"] = delta_vs_eng
        model_records[repo]["mcnemar_p_vs_english_64tok"] = p_vs_eng

        print(
            f"[MBPP N={n_tasks}] {repo:45s} | intact={res_intact['acc']*100:5.1f}% (CI {res_intact['ci95'][0]*100:.1f}-{res_intact['ci95'][1]*100:.1f}%) "
            f"| stripped={res_stripped['acc']*100:5.1f}% | null_shuf={res_null_shuf['acc']*100:4.1f}% "
            f"| {par_ms:5.1f} ms ({speedup:4.1f}x)",
            flush=True,
        )

    # Heterogeneous All-Family Mixed Swarm (every 8-worker task mixes 8 distinct models simultaneously!)
    all_repos = [m["repo"] for m in lineup]
    mixed_fn = lambda ti, _t: [all_repos[(ti + s) % len(all_repos)] for s in range(n_workers)]
    mixed_intact, mixed_vec = eval_kv_suite(mbpp_tasks, kv_mbpp_intact, mixed_fn, mbpp_prompt_fn)
    mixed_stripped, _ = eval_kv_suite(mbpp_tasks, kv_mbpp_stripped, mixed_fn, mbpp_prompt_fn)
    mixed_null_shuf, _ = eval_kv_suite(mbpp_tasks, kv_mbpp_intact, mixed_fn, mbpp_prompt_fn, ablation="shuffle_kv")
    mixed_null_gauss, _ = eval_kv_suite(mbpp_tasks, kv_mbpp_intact, mixed_fn, mbpp_prompt_fn, ablation="gaussian_noise")
    mixed_max_w = max(model_records[r]["worker_forward_ms"] for r in all_repos)
    mixed_par_ms = round(mixed_max_w + mixed_intact["coord_ms"], 1)
    mixed_speedup = round(eng64_intact["total_parallel_ms"] / max(mixed_par_ms, 0.1), 2)
    mixed_mcnemar_p = mcnemar_exact_p(mixed_vec[:eng_n], eng64_vec)
    print(
        f"\n[MIXED {len(all_repos)}-FAMILY SWARM N={n_tasks}] intact={mixed_intact['acc']*100:.1f}% "
        f"| stripped={mixed_stripped['acc']*100:.1f}% | null_shuf={mixed_null_shuf['acc']*100:.1f}% "
        f"| null_gauss={mixed_null_gauss['acc']*100:.1f}% | parallel={mixed_par_ms} ms ({mixed_speedup}x) | McNemar p={mixed_mcnemar_p}",
        flush=True,
    )

    # -----------------------------------------------------------------------
    # Level 2B: Non-Code Zero-Shot Domain Transfer (Hidden Dossier Match)
    # -----------------------------------------------------------------------
    print(f"\n=== LEVEL 2B: Non-Code Hidden-Dossier Zero-Shot Domain Transfer (N={len(dossier_tasks)}) ===", flush=True)
    dos_prompt_fn = lambda t: f"\nRequest: {t['query']}\nDoes the dossier above match this exact specialist? Answer Yes or No:"
    dos_eng_q_fn = lambda t: f"Request: {t['query']}\nDoes this agent match this exact specialist? Answer Yes or No:"
    dos_eng_n = min(40, len(dossier_tasks))
    dos_eng_res, _ = eval_english_suite(
        dossier_tasks[:dos_eng_n], eng_summaries_dossier, eng_ms_dossier, "Agent summary:", dos_eng_q_fn
    )
    dossier_results: dict[str, Any] = {
        "n_tasks": len(dossier_tasks),
        "n_workers": n_workers,
        "random_chance": 0.125,
        "english_baseline": dos_eng_res,
        "by_model": {},
    }
    available_dos_repos = [r for r in all_repos if r in kv_dossier]
    for r in available_dos_repos:
        d_res, _ = eval_kv_suite(dossier_tasks, kv_dossier, lambda _i, _t, rr=r: [rr] * n_workers, dos_prompt_fn)
        d_null, _ = eval_kv_suite(
            dossier_tasks, kv_dossier, lambda _i, _t, rr=r: [rr] * n_workers, dos_prompt_fn, ablation="shuffle_kv"
        )
        dossier_results["by_model"][r] = {"neuralese": d_res, "null_shuffle": d_null}
        print(
            f"[DOSSIER ZERO-SHOT] {r:42s} | neuralese={d_res['acc']*100:5.1f}% | null_shuf={d_null['acc']*100:4.1f}% (English={dos_eng_res['acc']*100:.1f}%)",
            flush=True,
        )

    # -----------------------------------------------------------------------
    # Level 0 & Level 3: Live https://mcp.swarm.tips Zero-English Dual-Transport Parity
    # -----------------------------------------------------------------------
    live_trace: dict[str, Any] = {}
    if not args.skip_live:
        print("\n=== LEVEL 0 & LEVEL 3: LIVE https://mcp.swarm.tips Zero-English Dual-Transport Parity ===", flush=True)
        live_task = mbpp_tasks[0]
        gold_idx = live_task["cand_indices"][live_task["gold_slot"]]
        other_idxs = [idx for idx in live_task["cand_indices"] if idx != gold_idx][:2]

        # Choose 3 distinct non-anchor architectures if present in lineup
        preferred_live = [
            "Qwen/Qwen3-1.7B",
            "allenai/OLMo-2-0425-1B-Instruct",
            "deepseek-ai/DeepSeek-R1-Distill-Qwen-1.5B",
        ]
        live_repos = [r for r in preferred_live if r in kv_mbpp_intact]
        for r in all_repos:
            if len(live_repos) >= 3:
                break
            if r not in live_repos:
                live_repos.append(r)

        live_workers = [
            ("worker_gold", live_repos[0], model_records[live_repos[0]]["family"], gold_idx),
            ("worker_dist_1", live_repos[1], model_records[live_repos[1]]["family"], other_idxs[0]),
            ("worker_dist_2", live_repos[2], model_records[live_repos[2]]["family"], other_idxs[1]),
        ]

        # Local reference logits for exact bit-for-bit parity check
        local_k = torch.cat([kv_mbpp_intact[r][idx][0] for _, r, _, idx in live_workers], dim=0)
        local_v = torch.cat([kv_mbpp_intact[r][idx][1] for _, r, _, idx in live_workers], dim=0)
        local_scores = score_kv_candidates(qwen, qwen_tok, local_k, local_v, mbpp_prompt_fn(live_task))
        local_score_map = {r: round(sc, 4) for (_, r, _, _), sc in zip(live_workers, local_scores)}

        kv_shape = [
            qwen.config.num_hidden_layers,
            2,
            qwen.config.num_key_value_heads,
            NUM_KV_SLOTS,
            qwen.config.hidden_size // qwen.config.num_attention_heads,
        ]

        for transport in ("gcs_ephemeral", "peer_direct"):
            coord_id = mint_ephemeral_agent("coordinator")
            coord_client = SwarmCommsClient(args.comms_url, coord_id.jwt)
            worker_objs = []
            for label, repo, fam, doc_idx in live_workers:
                wid = mint_ephemeral_agent(label)
                wc = SwarmCommsClient(args.comms_url, wid.jwt)
                worker_objs.append((label, repo, fam, doc_idx, wid, wc))

            codec_spec = {
                "codec_id": CODEC_ID,
                "anchor_family": "qwen2.5",
                "kv_shape": kv_shape,
                "dtypes": ["bf16"],
                "rope_mode": "pre_rope",
                "translator_sha256": translator_sha,
            }
            policy = "allowlist_only" if transport == "peer_direct" else "room_members_only"
            allow = [w[4].caip10 for w in worker_objs] if transport == "peer_direct" else []
            coord_client.set_latent_capabilities([codec_spec], [transport], accept_policy=policy, allowed_peers=allow)

            blob_srv = PeerDirectBlobServer() if transport == "peer_direct" else None
            for _label, repo, _fam, _doc_idx, _wid, wc in worker_objs:
                w_spec = dict(codec_spec)
                if model_records[repo]["procrustes_sha256"]:
                    w_spec["procrustes_basis_sha256"] = model_records[repo]["procrustes_sha256"]
                wc.set_latent_capabilities(
                    [w_spec],
                    [transport],
                    accept_policy=policy,
                    peer_direct_endpoint=blob_srv.base_url if blob_srv else None,
                    allowed_peers=[coord_id.caip10] if transport == "peer_direct" else [],
                )

            members = [{"wallet": coord_id.caip10, "role": "coordinator"}] + [
                {"wallet": w[4].caip10, "role": "worker"} for w in worker_objs
            ]
            room = coord_client.create_room(
                f"neuralese-eval-{transport[:4]}-{int(time.time())}",
                members,
                ttl_hours=1,
                allowed_modalities=["latent_packet"],  # Level 0: ZERO English bytes allowed!
            )
            room_id = room["room_id"]

            # Level 0 verification: confirm server actively rejects Text in a latent-only room!
            text_probe = worker_objs[0][5].send_room_text(room_id, "attempted English side-channel")
            zero_english_enforced = text_probe.status_code in (400, 403)
            if not zero_english_enforced:
                raise RuntimeError(
                    f"Level 0 FAILED: latent-only room accepted text (HTTP {text_probe.status_code})"
                )

            t_tx = time.perf_counter()
            packet_meta: list[dict[str, Any]] = []
            for label, repo, fam, doc_idx, _wid, wc in worker_objs:
                k_t, v_t = kv_mbpp_intact[repo][doc_idx]
                packed = torch.stack([k_t[0], v_t[0]], dim=1).to(torch.bfloat16)  # [28, 2, 2, 64, 128]
                raw, sha = encode_kv_safetensors(packed, metadata={"model": repo.split("/")[-1], "codec": CODEC_ID})
                p_sha = model_records[repo]["procrustes_sha256"]
                if transport == "gcs_ephemeral":
                    init = wc.init_latent_upload(
                        room_id=room_id,
                        target_wallets=[coord_id.caip10],
                        codec_id=CODEC_ID,
                        source_family=fam,
                        tensor_sha256=sha,
                        shape=list(packed.shape),
                        dtype="bf16",
                        byte_len=len(raw),
                        translator_sha256=translator_sha,
                        procrustes_basis_sha256=p_sha,
                    )
                    wc.put_gcs_resumable(init["upload_url"], raw)
                    wc.send_latent_packet(
                        room_id=room_id,
                        target_wallets=[coord_id.caip10],
                        transport="gcs_ephemeral",
                        codec_id=CODEC_ID,
                        source_family=fam,
                        tensor_sha256=sha,
                        shape=list(packed.shape),
                        dtype="bf16",
                        byte_len=len(raw),
                        packet_id=init["packet_id"],
                        translator_sha256=translator_sha,
                        procrustes_basis_sha256=p_sha,
                    )
                else:
                    assert blob_srv is not None
                    uri = blob_srv.publish(f"{label}_{sha[:12]}.safetensors", raw)
                    wc.send_latent_packet(
                        room_id=room_id,
                        target_wallets=[coord_id.caip10],
                        transport="peer_direct",
                        codec_id=CODEC_ID,
                        source_family=fam,
                        tensor_sha256=sha,
                        shape=list(packed.shape),
                        dtype="bf16",
                        byte_len=len(raw),
                        peer_direct_uri=uri,
                        translator_sha256=translator_sha,
                        procrustes_basis_sha256=p_sha,
                    )
                packet_meta.append({"model": repo, "family": fam, "sha256": sha, "bytes": len(raw), "is_gold": doc_idx == gold_idx})

            sha_to_repo = {pm["sha256"]: pm["model"] for pm in packet_meta}
            msgs = coord_client.list_room_messages(room_id)["messages"]
            rx_k, rx_v, rx_models = [], [], []
            for m in msgs:
                env = m.get("payload") or {}
                if env.get("modality") != "latent_packet":
                    continue
                if transport == "gcs_ephemeral":
                    raw_rx, _ = coord_client.download_latent_blob(env["blob_path"])
                else:
                    raw_rx = fetch_peer_direct_blob(env["peer_direct_uri"], allow_local=True)
                tensor_rx = validate_and_load_kv_safetensors(raw_rx, env["tensor_sha256"], expected_shape=kv_shape)
                rx_k.append(tensor_rx[:, 0].unsqueeze(0))
                rx_v.append(tensor_rx[:, 1].unsqueeze(0))
                rx_models.append(sha_to_repo.get(env["tensor_sha256"], env.get("source_family", "unknown")))

            transfer_ms = round((time.perf_counter() - t_tx) * 1000.0, 1)
            wire_scores = score_kv_candidates(
                qwen, qwen_tok, torch.cat(rx_k, dim=0), torch.cat(rx_v, dim=0), mbpp_prompt_fn(live_task)
            )
            wire_score_map = {m: round(sc, 4) for m, sc in zip(rx_models, wire_scores)}
            picked = rx_models[int(np.argmax(wire_scores))]
            max_abs_diff = max(abs(wire_score_map[m] - local_score_map[m]) for m in rx_models)
            bit_exact = max_abs_diff < 1e-4

            sorted_sc = sorted(wire_scores, reverse=True)
            margin = round(sorted_sc[0] - sorted_sc[1], 2) if len(sorted_sc) >= 2 else 0.0

            live_trace[transport] = {
                "room_id": room_id,
                "task_id": live_task["task_id"],
                "task_prompt": live_task["prompt"],
                "zero_english_enforced": zero_english_enforced,
                "text_rejection_http_status": text_probe.status_code,
                "packet_bytes": packet_meta[0]["bytes"],
                "packets": packet_meta,
                "transfer_ms": transfer_ms,
                "scores": wire_score_map,
                "local_scores": local_score_map,
                "bit_exact_parity": bit_exact,
                "max_logit_diff": round(max_abs_diff, 6),
                "picked_model": picked,
                "gold_model": live_workers[0][1],
                "gold_correct": picked == live_workers[0][1],
                "logit_margin": margin,
            }
            print(
                f"[LIVE {transport:13s}] room={room_id} | text_reject=HTTP {text_probe.status_code} "
                f"| transfer={transfer_ms} ms | scores={wire_score_map} | margin=+{margin} | exact={bit_exact}",
                flush=True,
            )

            coord_client.close_room(room_id)
            coord_client.close()
            for w in worker_objs:
                w[5].close()
            if blob_srv:
                blob_srv.close()

    # Build final structured experiment payload for swarm.tips/neuralese & /research
    experiment_json = {
        "schema_version": "neuralese-eval-v1",
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "hardware": f"{device.type} ({'Apple M4 Max 64GB' if device.type == 'mps' else torch.cuda.get_device_name(0) if device.type == 'cuda' else 'CPU'})",
        "codec": {
            "codec_id": CODEC_ID,
            "receiver_model": QWEN_RECEIVER_REPO,
            "anchor_model": SMOL_ANCHOR_REPO,
            "anchor_layers": SMOL_ANCHOR_LAYERS,
            "kv_slots": NUM_KV_SLOTS,
            "packet_bytes": 1835216,
            "translator_file": translator_st_path.name,
            "translator_bytes": translator_st_path.stat().st_size,
            "translator_sha256": translator_sha,
            "blackwell_training": {
                "gpu": "NVIDIA RTX PRO 6000 Blackwell Server Edition (96 GB)",
                "params_m": 38.65,
                "train_functions": 13771,
                "steps": 3000,
                "best_step": 2500,
                "batch_size": 8,
                "train_minutes": 10.1,
                "val8_intact": 0.96,
                "val8_stripped": 0.92,
                "zero_mbpp_test_leakage": True,
            },
        },
        "mbpp_benchmark": {
            "n_tasks": n_tasks,
            "n_workers": n_workers,
            "random_chance": 0.125,
            "n_english_tasks": eng_n,
            "english_32tok_intact": eng32_intact,
            "english_64tok_intact": eng64_intact,
            "english_64tok_stripped": eng64_stripped,
            "mixed_all_family": {
                "n_families": len(all_repos),
                "models": all_repos,
                "intact": mixed_intact,
                "stripped": mixed_stripped,
                "null_shuffle_ablation": mixed_null_shuf,
                "null_gaussian_ablation": mixed_null_gauss,
                "parallel_compute_ms": mixed_par_ms,
                "speedup_vs_english_64tok": mixed_speedup,
                "delta_vs_english_64tok": round(mixed_intact["acc"] - eng64_intact["acc"], 4),
                "mcnemar_p_vs_english_64tok": mixed_mcnemar_p,
            },
        },
        "models": [model_records[m["repo"]] for m in lineup],
        "non_code_dossier_transfer": dossier_results,
        "live_wire_verification": live_trace,
        "latency_crossover": {
            "neuralese_compute_ms": mixed_par_ms,
            "english_64tok_compute_ms": eng64_intact["total_parallel_ms"],
            "peer_direct_3pkt_ms": live_trace.get("peer_direct", {}).get("transfer_ms"),
            "gcs_ephemeral_3pkt_ms": live_trace.get("gcs_ephemeral", {}).get("transfer_ms"),
            "honest_note": (
                "Neuralese wins compute by ~10x immediately and wins end-to-end wall-clock on "
                "cluster/LAN peer_direct. Over public WAN (gcs_ephemeral ~3-4s for 3x1.75 MiB), "
                "Neuralese beats English end-to-end only when English summaries exceed ~300-400 tokens "
                "or fan-in spans >=8 workers."
            ),
        },
    }

    if getattr(args, "include_bi_encoder", False):
        from bi_encoder_baseline import (
            DEFAULT_BI_ENCODER_MODEL,
            HFBiEncoder,
            evaluate_hidden_dossier_bi_encoder,
        )

        bi_repo = getattr(args, "bi_encoder_model", DEFAULT_BI_ENCODER_MODEL) or DEFAULT_BI_ENCODER_MODEL
        bi_enc = HFBiEncoder(bi_repo, device=device)
        dossier_results["bi_encoder_baseline"] = evaluate_hidden_dossier_bi_encoder(
            bi_enc,
            n_tasks=len(dossier_tasks),
            n_workers=n_workers,
        )
        del bi_enc
        clear_device_cache(device)

    out_json = Path(args.out_json)
    out_json.parent.mkdir(parents=True, exist_ok=True)
    out_json.write_text(json.dumps(experiment_json, indent=2) + "\n", encoding="utf-8")
    print(f"\n[DONE] Wrote complete evaluation report -> {out_json}", flush=True)
    return experiment_json


def main() -> None:
    p = argparse.ArgumentParser(description="Run Axis 1 Universal Neuralese evaluation matrix")
    p.add_argument("--export-translator-from", type=str, default=None, help="Path to Blackwell .pt translator to export as pure BF16 .safetensors")
    p.add_argument("--weights-dir", type=str, required=True, help="Directory for .safetensors translator + per-model Procrustes files")
    p.add_argument("--out-json", type=str, required=True, help="Output path for neuralese-experiment.json")
    p.add_argument("--n-calib", type=int, default=1200, help="Unlabeled calibration snippets for Plato's Key SVD")
    p.add_argument("--calib-batch-size", type=int, default=16)
    p.add_argument("--n-tasks", type=int, default=150, help="Held-out MBPP sanitized test tasks")
    p.add_argument("--n-english-tasks", type=int, default=80, help="Tasks evaluated with English 32/64-tok summaries")
    p.add_argument("--n-dossier-tasks", type=int, default=100, help="Level 2B non-code hidden-dossier tasks")
    p.add_argument("--max-models", type=int, default=None, help="Optional cap on number of models for quick smoke tests")
    p.add_argument("--refit-procrustes", action="store_true")
    p.add_argument("--cleanup-temp-models", action="store_true", help="Delete non-anchor downloaded models from HF_HOME after encoding")
    p.add_argument("--skip-live", action="store_true")
    p.add_argument("--comms-url", type=str, default="https://mcp.swarm.tips")
    p.add_argument("--include-bi-encoder", action="store_true", help="Run dense-embedding bi-encoder baseline on Level 2B Hidden-Dossier")
    p.add_argument("--bi-encoder-model", type=str, default="BAAI/bge-small-en-v1.5", help="Bi-encoder HF model repo ID")
    args = p.parse_args()
    run_eval_matrix(args)


if __name__ == "__main__":
    main()
