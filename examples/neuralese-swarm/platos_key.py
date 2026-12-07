"""KV-cache packing/unpacking & closed-form Plato's Key Procrustes alignment.

Supports two Universal Neuralese operating modes:
  1. Same-Family Exact KV Handoff (`pack_dynamic_cache` / `unpack_to_dynamic_cache`):
     Losslessly packs/unpacks HuggingFace `DynamicCache` across all transformer
     layers into a single `[L, 2, H_kv, T, D]` BF16 tensor (`.safetensors`).
  2. Cross-Family Generalized Plato's Key Procrustes Alignment:
     Fits one closed-form (semi-)orthogonal Procrustes map `R_l` (`[D_src, D_tgt]`)
     per anchor layer via thin SVD (`M = X_src_c^T X_tgt_c = U S V^T`, `R = U V^T`,
     satisfying `R^T R = I` for `D_src >= D_tgt` or `R R^T = I` for `D_src < D_tgt`).
     Aligns arbitrary open-weights models of ANY hidden dimension (`1536`, `2048`,
     `2304`, `3072`, `4096`, ...) into the frozen `SmolLM2-1.7B` anchor subspace with
     ZERO gradient steps and stores every rotation strictly as `.safetensors`.
"""

from __future__ import annotations

import hashlib
import json
import time
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any, Protocol

import torch
import torch.nn.functional as F
from safetensors import safe_open
from safetensors.torch import load_file as safetensors_load_file
from safetensors.torch import save_file as safetensors_save_file
from transformers import AutoModelForCausalLM, AutoTokenizer
from transformers.cache_utils import DynamicCache

from models import (
    MAX_CODE_TOKENS,
    SMOL_ANCHOR_LAYERS,
    SMOL_ANCHOR_REPO,
    WORKER_PREFIX,
    clear_device_cache,
    default_device,
    default_dtype,
    file_sha256,
)


def _cache_to_layer_pairs(past_key_values: Any) -> list[tuple[torch.Tensor, torch.Tensor]]:
    """Extract `(key, value)` tensor pairs cleanly across Transformers 4.x / 5.x."""
    if hasattr(past_key_values, "layers"):
        return [(layer.keys, layer.values) for layer in past_key_values.layers]
    if hasattr(past_key_values, "key_cache") and hasattr(past_key_values, "value_cache"):
        return list(zip(past_key_values.key_cache, past_key_values.value_cache))
    return [(k, v) for k, v in past_key_values]


def pack_dynamic_cache(
    past_key_values: Any,
    dtype: torch.dtype = torch.bfloat16,
) -> torch.Tensor:
    """Pack batch-1 `DynamicCache` into `[L, 2, H_kv, T, D]` tensor."""
    pairs = _cache_to_layer_pairs(past_key_values)
    layers: list[torch.Tensor] = []
    for k, v in pairs:
        if k.shape[0] != 1 or v.shape[0] != 1:
            raise ValueError(f"expected batch=1 KV tensors, got k={k.shape}, v={v.shape}")
        layers.append(torch.stack([k[0], v[0]], dim=0))
    return torch.stack(layers, dim=0).to(dtype=dtype).contiguous()


def unpack_to_dynamic_cache(
    packed_kv: torch.Tensor,
    device: torch.device | str,
    dtype: torch.dtype,
) -> DynamicCache:
    """Unpack `[L, 2, H_kv, T, D]` tensor back into a HuggingFace `DynamicCache`."""
    if packed_kv.ndim != 5 or packed_kv.shape[1] != 2:
        raise ValueError(
            f"expected packed KV shape [L, 2, H_kv, T, D], got {list(packed_kv.shape)}"
        )
    cache = DynamicCache()
    num_layers = packed_kv.shape[0]
    for layer_idx in range(num_layers):
        k = packed_kv[layer_idx, 0].unsqueeze(0).to(device=device, dtype=dtype).contiguous()
        v = packed_kv[layer_idx, 1].unsqueeze(0).to(device=device, dtype=dtype).contiguous()
        cache.update(k, v, layer_idx)
    return cache


def fit_procrustes_rotation(
    x_source: torch.Tensor,
    x_anchor: torch.Tensor,
    allow_reflection: bool = False,
) -> tuple[torch.Tensor, float]:
    """Closed-form orthogonal Procrustes alignment: argmin_{R^T R = I} ||X_src R - X_anchor||_F."""
    if x_source.shape != x_anchor.shape or x_source.ndim != 2:
        raise ValueError(
            f"expected matching 2D matrices [N, D], got {x_source.shape} vs {x_anchor.shape}"
        )
    xs = x_source.detach().float()
    xa = x_anchor.detach().float()

    xs_c = xs - xs.mean(dim=0, keepdim=True)
    xa_c = xa - xa.mean(dim=0, keepdim=True)
    cross = xs_c.T @ xa_c
    u, _s, vh = torch.linalg.svd(cross, full_matrices=True)
    rot = u @ vh

    if not allow_reflection and torch.det(rot) < 0:
        u_fix = u.clone()
        u_fix[:, -1] *= -1.0
        rot = u_fix @ vh

    aligned = xs_c @ rot
    cos = F.cosine_similarity(aligned, xa_c, dim=-1).mean().item()
    return rot.to(dtype=x_source.dtype), float(cos)


class KvTranslator(Protocol):
    """Interface for a frozen anchor-space -> coordinator-KV translator."""

    def translate(self, anchor_hidden: torch.Tensor) -> torch.Tensor:
        ...


@dataclass
class PlatosKeyLayerBasis:
    rotations: list[torch.Tensor]
    orthogonality_error: float
    mean_cosine_after: float
    mean_cosine_before: float


def fit_multilayer_platos_key(
    source_layers: list[torch.Tensor],
    anchor_layers: list[torch.Tensor],
) -> PlatosKeyLayerBasis:
    """Fit closed-form per-layer Procrustes rotations across matched tensors."""
    if len(source_layers) != len(anchor_layers):
        raise ValueError("source_layers and anchor_layers must have identical length")
    rotations: list[torch.Tensor] = []
    cos_before_vals: list[float] = []
    cos_after_vals: list[float] = []
    max_ortho_err = 0.0

    for xs, xa in zip(source_layers, anchor_layers):
        xs_c = xs.float() - xs.float().mean(dim=0, keepdim=True)
        xa_c = xa.float() - xa.float().mean(dim=0, keepdim=True)
        cos_before = F.cosine_similarity(xs_c, xa_c, dim=-1).mean().item()
        rot, cos_after = fit_procrustes_rotation(xs, xa)
        eye = torch.eye(rot.shape[0], dtype=torch.float32)
        ortho_err = float((rot.float().T @ rot.float() - eye).abs().max().item())
        max_ortho_err = max(max_ortho_err, ortho_err)
        rotations.append(rot)
        cos_before_vals.append(float(cos_before))
        cos_after_vals.append(cos_after)

    return PlatosKeyLayerBasis(
        rotations=rotations,
        orthogonality_error=max_ortho_err,
        mean_cosine_after=sum(cos_after_vals) / len(cos_after_vals),
        mean_cosine_before=sum(cos_before_vals) / len(cos_before_vals),
    )


# ---------------------------------------------------------------------------
# Generalized Rectangular + Square Streaming Plato's Key + Level-1 Geometry
# ---------------------------------------------------------------------------


@dataclass
class LayerGeometryReport:
    source_layer: int
    anchor_layer: int
    d_src: int
    d_tgt: int
    raw_cosine: float
    aligned_cosine: float
    orthogonality_error: float
    linear_cka: float
    retrieval_at_1: float
    retrieval_at_5: float


@dataclass
class PlatosKeyArtifact:
    source_model: str
    anchor_model: str
    d_src: int
    d_tgt: int
    tap_layers: list[int]
    anchor_layers: list[int]
    maps: list[dict[str, torch.Tensor]]
    geometry: list[LayerGeometryReport]
    n_fit_pairs: int
    n_val_pairs: int
    elapsed_secs: float


def compute_linear_cka(x: torch.Tensor, y: torch.Tensor) -> float:
    """Linear Centered Kernel Alignment (Kornblith et al. 2019), scale & rotation invariant."""
    xf = x.float()
    yf = y.float()
    xc = xf - xf.mean(dim=0, keepdim=True)
    yc = yf - yf.mean(dim=0, keepdim=True)
    cross = xc.T @ yc
    num = float((cross * cross).sum().item())
    xtx = xc.T @ xc
    yty = yc.T @ yc
    denom = float(torch.sqrt((xtx * xtx).sum().clamp_min(1e-12) * (yty * yty).sum().clamp_min(1e-12)).item())
    return num / max(denom, 1e-12)


def compute_token_retrieval(
    pred_centered: torch.Tensor,
    tgt_centered: torch.Tensor,
    pool_size: int = 512,
) -> tuple[float, float]:
    """Nearest-neighbor cosine Retrieval@1 and Retrieval@5 on a deterministic held-out token pool."""
    n = min(pred_centered.shape[0], tgt_centered.shape[0])
    if n < 8:
        return 0.0, 0.0
    if n > pool_size:
        idx = torch.linspace(0, n - 1, steps=pool_size).long()
        p = pred_centered[idx].float()
        t = tgt_centered[idx].float()
    else:
        p = pred_centered[:n].float()
        t = tgt_centered[:n].float()
    p_norm = F.normalize(p, dim=-1)
    t_norm = F.normalize(t, dim=-1)
    sim = p_norm @ t_norm.T  # [M, M]
    m = sim.shape[0]
    targets = torch.arange(m, device=sim.device)
    top5 = sim.topk(k=min(5, m), dim=-1).indices
    r1 = float((top5[:, 0] == targets).float().mean().item())
    r5 = float((top5 == targets.unsqueeze(1)).any(dim=-1).float().mean().item())
    return r1, r5


def solve_generalized_procrustes_from_stats(
    sum_a: torch.Tensor,
    sum_sq_a: torch.Tensor,
    sum_b: torch.Tensor,
    cross_ab: torch.Tensor,
    n_pairs: int,
) -> dict[str, torch.Tensor]:
    """Solve rectangular or square semi-orthogonal Procrustes from streaming float64 stats on CPU.

    Minimizes `|| s * (A_c @ R) - B_c ||_F^2` subject to `R^T R = I` (if `D_src >= D_tgt`)
    or `R R^T = I` (if `D_src < D_tgt`).
    """
    n_f = float(max(n_pairs, 1))
    mu_a = (sum_a / n_f).double()
    mu_b = (sum_b / n_f).double()
    m_c = cross_ab.double() - n_f * torch.outer(mu_a, mu_b)  # [D_src, D_tgt]
    u, s, vh = torch.linalg.svd(m_c.float(), full_matrices=False)
    rot = u @ vh  # [D_src, D_tgt]
    d_src, d_tgt = rot.shape
    denom_full = float((sum_sq_a - n_f * (mu_a * mu_a).sum()).clamp_min(1e-8).item())
    # When D_src > D_tgt, ||A_c R||_F^2 projects onto a D_tgt-dimensional subspace (~D_tgt/D_src of total variance)
    denom = denom_full * (d_tgt / d_src) if d_src > d_tgt else denom_full
    scale = max(float(s.sum().item()) / max(denom, 1e-8), 1e-6)

    if d_src >= d_tgt:
        orth_err = float((rot.T @ rot - torch.eye(d_tgt)).abs().max().item())
    else:
        orth_err = float((rot @ rot.T - torch.eye(d_src)).abs().max().item())

    return {
        "mu_src": mu_a.float().contiguous(),
        "mu_tgt": mu_b.float().contiguous(),
        "R": rot.float().contiguous(),
        "scale": torch.tensor(scale, dtype=torch.float32),
        "orth_err": torch.tensor(orth_err, dtype=torch.float32),
    }


def apply_procrustes_map(h: torch.Tensor, pmap: dict[str, torch.Tensor]) -> torch.Tensor:
    device = h.device
    mu_s = pmap["mu_src"].to(device=device, dtype=torch.float32)
    mu_t = pmap["mu_tgt"].to(device=device, dtype=torch.float32)
    rot = pmap["R"].to(device=device, dtype=torch.float32)
    raw_scale = pmap["scale"]
    if raw_scale.numel() != 1:
        raise ValueError(f"Procrustes scale must be scalar, got shape {tuple(raw_scale.shape)}")
    scale = raw_scale.to(device=device, dtype=torch.float32).reshape(())
    out = scale * ((h.float() - mu_s) @ rot) + mu_t
    if not torch.isfinite(out).all():
        raise ValueError("apply_procrustes_map produced non-finite hidden states")
    return out


def _prefix_token_len(tokenizer: Any) -> int:
    ids = tokenizer.encode(WORKER_PREFIX, add_special_tokens=False)
    return max(2, len(ids))


def aligned_char_positions(
    tokenizer: Any,
    code_text: str,
    max_len: int = MAX_CODE_TOKENS,
) -> tuple[list[int], dict[int, int]]:
    """Map character offsets strictly inside `code_text` (> prefix) to token positions."""
    full_text = WORKER_PREFIX + code_text
    plen = len(WORKER_PREFIX)
    drop_k = _prefix_token_len(tokenizer)
    enc = tokenizer(
        full_text,
        add_special_tokens=False,
        return_offsets_mapping=True,
        truncation=True,
        max_length=max_len + drop_k,
    )
    input_ids: list[int] = enc["input_ids"]
    offsets = enc["offset_mapping"]
    pos_map: dict[int, int] = {}
    for ti, (st, en) in enumerate(offsets):
        if ti < drop_k or en <= plen or en <= st:
            continue
        code_end = len(full_text[plen:en].rstrip())
        if code_end > 0:
            pos_map[code_end] = ti
    return input_ids, pos_map


@torch.no_grad()
def cache_anchor_boundary_states(
    codes: list[str],
    anchor_repo: str = SMOL_ANCHOR_REPO,
    anchor_layers: list[int] = SMOL_ANCHOR_LAYERS,
    device: torch.device | str | None = None,
    batch_size: int = 16,
) -> tuple[list[dict[int, int]], list[torch.Tensor], int]:
    """Cache canonical SmolLM2 anchor boundary states in compact CPU fp16 (~150 MB)."""
    dev = torch.device(device) if device is not None else default_device()
    dt = default_dtype(dev)
    tok = AutoTokenizer.from_pretrained(anchor_repo)
    if tok.pad_token_id is None:
        tok.pad_token = tok.eos_token
    tok.padding_side = "right"
    model = AutoModelForCausalLM.from_pretrained(
        anchor_repo, dtype=dt, low_cpu_mem_usage=True
    ).to(dev).eval()
    d_tgt = int(model.config.hidden_size)
    n_anchors = len(anchor_layers)

    prepared: list[tuple[list[int], list[int], list[int]]] = []
    for cd in codes:
        ids, pmap = aligned_char_positions(tok, cd)
        keys = sorted(pmap.keys())
        if len(keys) > 48:
            step = len(keys) / 48.0
            keys = [keys[int(k * step)] for k in range(48)]
        tok_idxs = [pmap[c] for c in keys]
        prepared.append((ids, keys, tok_idxs))

    anchor_maps: list[dict[int, int]] = []
    anchor_states: list[torch.Tensor] = []

    for start in range(0, len(prepared), batch_size):
        chunk = prepared[start : start + batch_size]
        max_t = max((len(ids) for ids, _, _ in chunk), default=1)
        pad_id = tok.pad_token_id
        in_ids = torch.full((len(chunk), max_t), pad_id, dtype=torch.long, device=dev)
        attn = torch.zeros((len(chunk), max_t), dtype=torch.long, device=dev)
        for bi, (ids, _, _) in enumerate(chunk):
            if ids:
                in_ids[bi, : len(ids)] = torch.tensor(ids, dtype=torch.long, device=dev)
                attn[bi, : len(ids)] = 1

        out = model(
            input_ids=in_ids,
            attention_mask=attn,
            output_hidden_states=True,
            use_cache=False,
        )
        for bi, (_ids, keys, tok_idxs) in enumerate(chunk):
            if not tok_idxs:
                anchor_maps.append({})
                anchor_states.append(torch.empty((n_anchors, 0, d_tgt), dtype=torch.float16))
                continue
            st = torch.stack(
                [out.hidden_states[li + 1][bi, tok_idxs] for li in anchor_layers], dim=0
            ).to("cpu", torch.float16)
            anchor_maps.append({c: pos_i for pos_i, c in enumerate(keys)})
            anchor_states.append(st)
        del out, in_ids, attn

    del model
    clear_device_cache(dev)
    return anchor_maps, anchor_states, d_tgt


@torch.no_grad()
def fit_platos_key_for_model(
    source_repo: str,
    codes: list[str],
    anchor_maps: list[dict[int, int]],
    anchor_states: list[torch.Tensor],
    d_tgt: int,
    anchor_repo: str = SMOL_ANCHOR_REPO,
    anchor_layers: list[int] = SMOL_ANCHOR_LAYERS,
    device: torch.device | str | None = None,
    batch_size: int = 16,
) -> PlatosKeyArtifact:
    """Fit generalized closed-form Plato's Key rotations for `source_repo` in O(1) RAM."""
    t0 = time.perf_counter()
    dev = torch.device(device) if device is not None else default_device()
    dt = default_dtype(dev)
    n_anchors = len(anchor_layers)
    n_fit_docs = max(160, int(len(codes) * 0.88))

    tok = AutoTokenizer.from_pretrained(source_repo)
    if tok.pad_token_id is None:
        tok.pad_token = tok.eos_token
    tok.padding_side = "right"
    model = AutoModelForCausalLM.from_pretrained(
        source_repo, dtype=dt, low_cpu_mem_usage=True
    ).to(dev).eval()
    n_layers = int(model.config.num_hidden_layers)
    d_src = int(model.config.hidden_size)

    near_by_anchor: list[list[int]] = []
    cand_set: set[int] = set()
    for smol_li in anchor_layers:
        center = max(1, min(n_layers - 2, round((smol_li / 24.0) * n_layers)))
        near = sorted({max(1, min(n_layers - 1, center + d)) for d in (-2, -1, 0, 1, 2)})
        near_by_anchor.append(near)
        cand_set.update(near)
    candidate_layers = sorted(cand_set)

    # Accumulate exact float64 statistics on CPU (works identically on CUDA, MPS, and CPU)
    sum_a = {c: torch.zeros(d_src, dtype=torch.float64) for c in candidate_layers}
    sum_sq_a = {c: torch.zeros((), dtype=torch.float64) for c in candidate_layers}
    sum_b = [torch.zeros(d_tgt, dtype=torch.float64) for _ in range(n_anchors)]
    cross_ab = {
        (ai, c): torch.zeros((d_src, d_tgt), dtype=torch.float64)
        for ai in range(n_anchors)
        for c in near_by_anchor[ai]
    }
    val_src: dict[int, list[torch.Tensor]] = {c: [] for c in candidate_layers}
    val_tgt: list[list[torch.Tensor]] = [[] for _ in range(n_anchors)]

    n_pairs_fit, n_pairs_val = 0, 0
    prepared_docs: list[tuple[int, list[int], list[int], list[int]]] = []
    for idx, cd in enumerate(codes):
        smap = anchor_maps[idx]
        if not smap:
            continue
        ids, dmap = aligned_char_positions(tok, cd)
        common = sorted(set(smap.keys()) & set(dmap.keys()))
        if len(common) < 4:
            continue
        if len(common) > 36:
            step = len(common) / 36.0
            common = [common[int(k * step)] for k in range(36)]
        s_idx = [smap[c] for c in common]
        d_idx = [dmap[c] for c in common]
        prepared_docs.append((idx, ids, s_idx, d_idx))

    pad_id = tok.pad_token_id
    for start in range(0, len(prepared_docs), batch_size):
        chunk = prepared_docs[start : start + batch_size]
        max_t = max(len(ids) for _, ids, _, _ in chunk)
        in_ids = torch.full((len(chunk), max_t), pad_id, dtype=torch.long, device=dev)
        attn = torch.zeros((len(chunk), max_t), dtype=torch.long, device=dev)
        for bi, (_, ids, _, _) in enumerate(chunk):
            in_ids[bi, : len(ids)] = torch.tensor(ids, dtype=torch.long, device=dev)
            attn[bi, : len(ids)] = 1

        out = model(
            input_ids=in_ids,
            attention_mask=attn,
            output_hidden_states=True,
            use_cache=False,
        )
        for bi, (idx, _ids, s_idx, d_idx) in enumerate(chunk):
            is_val = idx >= n_fit_docs
            if is_val:
                n_pairs_val += len(s_idx)
                for c in candidate_layers:
                    val_src[c].append(out.hidden_states[c + 1][bi, d_idx].to("cpu", torch.float16))
                for ai in range(n_anchors):
                    val_tgt[ai].append(anchor_states[idx][ai, s_idx])
            else:
                n_pairs_fit += len(s_idx)
                b_doc = anchor_states[idx][:, s_idx].float()  # [M, k, D_tgt] CPU
                for ai in range(n_anchors):
                    sum_b[ai] += b_doc[ai].double().sum(dim=0)
                for c in candidate_layers:
                    a_doc = out.hidden_states[c + 1][bi, d_idx].to("cpu", torch.float32)  # [k, D_src]
                    sum_a[c] += a_doc.double().sum(dim=0)
                    sum_sq_a[c] += (a_doc.double() * a_doc.double()).sum()
                    for ai in range(n_anchors):
                        if c in near_by_anchor[ai]:
                            cross_ab[(ai, c)] += (a_doc.T @ b_doc[ai]).double()
        del out, in_ids, attn

    del model
    clear_device_cache(dev)

    val_src_cat = {c: torch.cat(v, dim=0) for c, v in val_src.items()}
    val_tgt_cat = [torch.cat(v, dim=0) for v in val_tgt]

    chosen_layers: list[int] = []
    chosen_maps: list[dict[str, torch.Tensor]] = []
    geom_reports: list[LayerGeometryReport] = []

    for ai, smol_li in enumerate(anchor_layers):
        b_val = val_tgt_cat[ai].float()
        best_cos = -2.0
        best_layer = near_by_anchor[ai][0]
        best_map: dict[str, torch.Tensor] | None = None
        best_geom: LayerGeometryReport | None = None

        for c in near_by_anchor[ai]:
            pmap = solve_generalized_procrustes_from_stats(
                sum_a[c], sum_sq_a[c], sum_b[ai], cross_ab[(ai, c)], n_pairs_fit
            )
            a_val = val_src_cat[c].float()
            min_d = min(d_src, d_tgt)
            raw_cos = float(F.cosine_similarity(a_val[:, :min_d], b_val[:, :min_d], dim=-1).mean().item())
            if d_src > d_tgt:
                # Exact 1-DOF closed-form optimal scalar on projected subspace ||s * (A_c R) - B_c||_F^2
                proj_c = (a_val - pmap["mu_src"]) @ pmap["R"]
                b_c_tmp = b_val - pmap["mu_tgt"]
                exact_scale = float((proj_c * b_c_tmp).sum().item() / max(float((proj_c * proj_c).sum().item()), 1e-8))
                pmap["scale"] = torch.tensor(max(exact_scale, 1e-6), dtype=torch.float32)
            pred_val = apply_procrustes_map(a_val, pmap)
            mu_b = pmap["mu_tgt"]
            pred_c = pred_val - mu_b
            b_c = b_val - mu_b
            aligned_cos = float(F.cosine_similarity(pred_c, b_c, dim=-1).mean().item())

            if aligned_cos > best_cos:
                cka = compute_linear_cka(pred_c, b_c)
                r1, r5 = compute_token_retrieval(pred_c, b_c, pool_size=512)
                best_cos = aligned_cos
                best_layer = c
                best_map = pmap
                best_geom = LayerGeometryReport(
                    source_layer=c,
                    anchor_layer=smol_li,
                    d_src=d_src,
                    d_tgt=d_tgt,
                    raw_cosine=round(raw_cos, 4),
                    aligned_cosine=round(aligned_cos, 4),
                    orthogonality_error=float(pmap["orth_err"].item()),
                    linear_cka=round(cka, 4),
                    retrieval_at_1=round(r1, 4),
                    retrieval_at_5=round(r5, 4),
                )

        assert best_map is not None and best_geom is not None
        chosen_layers.append(best_layer)
        chosen_maps.append(best_map)
        geom_reports.append(best_geom)

    return PlatosKeyArtifact(
        source_model=source_repo,
        anchor_model=anchor_repo,
        d_src=d_src,
        d_tgt=d_tgt,
        tap_layers=chosen_layers,
        anchor_layers=list(anchor_layers),
        maps=chosen_maps,
        geometry=geom_reports,
        n_fit_pairs=n_pairs_fit,
        n_val_pairs=n_pairs_val,
        elapsed_secs=round(time.perf_counter() - t0, 2),
    )


def save_procrustes_safetensors(
    artifact: PlatosKeyArtifact,
    out_path: str | Path,
    rot_dtype: torch.dtype = torch.float16,
) -> str:
    """Save a single model's Plato's Key rotations strictly as `.safetensors` (zero pickle)."""
    tensors: dict[str, torch.Tensor] = {}
    for i, pmap in enumerate(artifact.maps):
        tensors[f"layer_{i}.mu_src"] = pmap["mu_src"].detach().to("cpu", torch.float32).clone().contiguous()
        tensors[f"layer_{i}.mu_tgt"] = pmap["mu_tgt"].detach().to("cpu", torch.float32).clone().contiguous()
        tensors[f"layer_{i}.R"] = pmap["R"].detach().to("cpu", rot_dtype).clone().contiguous()
        tensors[f"layer_{i}.scale"] = pmap["scale"].detach().to("cpu", torch.float32).clone().contiguous()
        tensors[f"layer_{i}.orth_err"] = pmap["orth_err"].detach().to("cpu", torch.float32).clone().contiguous()
    meta = {
        "source_model": artifact.source_model,
        "anchor_model": artifact.anchor_model,
        "d_src": str(artifact.d_src),
        "d_tgt": str(artifact.d_tgt),
        "tap_layers": json.dumps(artifact.tap_layers),
        "anchor_layers": json.dumps(artifact.anchor_layers),
        "n_fit_pairs": str(artifact.n_fit_pairs),
        "n_val_pairs": str(artifact.n_val_pairs),
        "geometry": json.dumps([asdict(g) for g in artifact.geometry]),
    }
    safetensors_save_file(tensors, str(out_path), metadata=meta)
    return file_sha256(out_path)


MAX_PROCRUSTES_ORTH_ERR = 1e-2
MAX_PROCRUSTES_D_SRC = 8192
MAX_PROCRUSTES_D_TGT = 4096
MAX_PROCRUSTES_LAYERS = 8
ALLOWED_PROCRUSTES_SAFETENSORS_DTYPES = frozenset({"F16", "BF16", "F32", "F64"})
# Calibrated with >10x headroom over official v1 weights (peak_abs=970.4, scale_max=18.57)
MAX_PROCRUSTES_MEAN_ABS = 1e4
MAX_PROCRUSTES_SCALE = 1e3
MIN_PROCRUSTES_SCALE = 1e-6


def compute_orthogonality_error(R: torch.Tensor) -> float:
    """Deterministically recompute max semi-orthogonal error in float64 (never trust serialized orth_err)."""
    if R.ndim != 2:
        raise ValueError(f"Procrustes matrix R must be 2D, got shape {tuple(R.shape)}")
    r64 = R.detach().to("cpu", torch.float64)
    if not torch.isfinite(r64).all():
        raise ValueError("Procrustes matrix R contains non-finite (NaN/Inf) entries")
    d_src, d_tgt = r64.shape
    if d_src >= d_tgt:
        gram = r64.T @ r64
        eye = torch.eye(d_tgt, dtype=torch.float64)
    else:
        gram = r64 @ r64.T
        eye = torch.eye(d_src, dtype=torch.float64)
    return float((gram - eye).abs().max().item())


def load_procrustes_safetensors(
    path: str | Path,
    expected_sha256: str | None = None,
    max_orth_err: float = MAX_PROCRUSTES_ORTH_ERR,
) -> tuple[list[int], list[dict[str, torch.Tensor]], dict[str, Any]]:
    """Load a `.safetensors` Plato's Key file with header-first shape/dtype, SHA-256, and orthogonality checks."""
    path = Path(path)
    if expected_sha256 is not None:
        actual = file_sha256(path)
        if actual != expected_sha256.strip().lower():
            raise ValueError(
                f"Procrustes SHA-256 mismatch for {path}: expected={expected_sha256}, actual={actual}"
            )

    # Header-first validation BEFORE loading any tensor data into RAM (blocks broadcast OOM & extra tensors).
    with safe_open(str(path), framework="pt", device="cpu") as f:
        raw_meta = dict(f.metadata() or {})
        if "tap_layers" not in raw_meta:
            raise ValueError("Procrustes metadata missing required 'tap_layers'")
        try:
            tap_layers = json.loads(raw_meta["tap_layers"])
        except Exception as exc:
            raise ValueError(f"invalid Procrustes tap_layers metadata: {exc}") from exc
        if (
            not isinstance(tap_layers, list)
            or not (1 <= len(tap_layers) <= MAX_PROCRUSTES_LAYERS)
            or not all(isinstance(x, int) and not isinstance(x, bool) and x >= 0 for x in tap_layers)
        ):
            raise ValueError(
                f"Procrustes tap_layers ({tap_layers!r}) outside safe bounds [1, {MAX_PROCRUSTES_LAYERS}]"
            )

        expected_keys = {
            f"layer_{i}.{suffix}"
            for i in range(len(tap_layers))
            for suffix in ("mu_src", "mu_tgt", "R", "scale", "orth_err")
        }
        actual_keys = set(f.keys())
        if actual_keys != expected_keys:
            missing = sorted(expected_keys - actual_keys)
            extra = sorted(actual_keys - expected_keys)
            raise ValueError(
                f"Procrustes safetensors key mismatch before load (missing={missing[:3]}, extra={extra[:3]})"
            )

        expected_dims: tuple[int, int] | None = None
        for i in range(len(tap_layers)):
            shapes_i: dict[str, tuple[int, ...]] = {}
            for suffix in ("mu_src", "mu_tgt", "R", "scale", "orth_err"):
                key = f"layer_{i}.{suffix}"
                sl = f.get_slice(key)
                dt = sl.get_dtype()
                if dt not in ALLOWED_PROCRUSTES_SAFETENSORS_DTYPES:
                    raise ValueError(
                        f"Procrustes {key} has unsupported dtype {dt!r}; "
                        f"allowed={sorted(ALLOWED_PROCRUSTES_SAFETENSORS_DTYPES)}"
                    )
                shapes_i[suffix] = tuple(sl.get_shape())

            r_shape = shapes_i["R"]
            if (
                len(r_shape) != 2
                or not (1 <= r_shape[0] <= MAX_PROCRUSTES_D_SRC)
                or not (1 <= r_shape[1] <= MAX_PROCRUSTES_D_TGT)
            ):
                raise ValueError(
                    f"Procrustes layer_{i}.R shape {r_shape} exceeds bounds ({MAX_PROCRUSTES_D_SRC}, {MAX_PROCRUSTES_D_TGT})"
                )
            d_src_i, d_tgt_i = r_shape
            if expected_dims is None:
                expected_dims = (d_src_i, d_tgt_i)
            elif expected_dims != (d_src_i, d_tgt_i):
                raise ValueError(
                    f"Procrustes layer_{i}.R shape {r_shape} inconsistent with layer_0 {expected_dims}"
                )
            if shapes_i["mu_src"] != (d_src_i,) or shapes_i["mu_tgt"] != (d_tgt_i,):
                raise ValueError(
                    f"Procrustes layer_{i} mean shape mismatch before load: "
                    f"mu_src={shapes_i['mu_src']}, mu_tgt={shapes_i['mu_tgt']}, R={r_shape}"
                )
            if shapes_i["scale"] not in ((), (1,)):
                raise ValueError(
                    f"Procrustes layer_{i}.scale must be scalar () or (1,), got shape {shapes_i['scale']}"
                )
            if shapes_i["orth_err"] not in ((), (1,)):
                raise ValueError(
                    f"Procrustes layer_{i}.orth_err must be scalar () or (1,), got shape {shapes_i['orth_err']}"
                )

    tensors = safetensors_load_file(str(path), device="cpu")
    maps: list[dict[str, torch.Tensor]] = []
    recomputed_orth_errs: list[float] = []
    for i in range(len(tap_layers)):
        mu_src = tensors[f"layer_{i}.mu_src"].float()
        mu_tgt = tensors[f"layer_{i}.mu_tgt"].float()
        R = tensors[f"layer_{i}.R"].float()
        scale = tensors[f"layer_{i}.scale"].float().reshape(())
        for tname, tval in (("mu_src", mu_src), ("mu_tgt", mu_tgt), ("R", R), ("scale", scale)):
            if not torch.isfinite(tval).all():
                raise ValueError(f"Procrustes layer_{i}.{tname} contains non-finite values")
        for mname, mval in (("mu_src", mu_src), ("mu_tgt", mu_tgt)):
            peak = float(mval.abs().max().item()) if mval.numel() > 0 else 0.0
            if peak > MAX_PROCRUSTES_MEAN_ABS:
                raise ValueError(
                    f"Procrustes layer_{i}.{mname} max abs ({peak:.3g}) exceeds safe ceiling ({MAX_PROCRUSTES_MEAN_ABS:.3g})"
                )
        scale_val = float(scale.item())
        if not (MIN_PROCRUSTES_SCALE <= scale_val <= MAX_PROCRUSTES_SCALE):
            raise ValueError(
                f"Procrustes layer_{i}.scale ({scale_val:.3g}) outside safe bounds "
                f"[{MIN_PROCRUSTES_SCALE:.3g}, {MAX_PROCRUSTES_SCALE:.3g}]"
            )
        orth_err_val = compute_orthogonality_error(R)
        if orth_err_val > max_orth_err:
            raise ValueError(
                f"Procrustes layer_{i}.R failed orthogonality check: recomputed ||gram - I||_max = {orth_err_val:.6f} > {max_orth_err}"
            )
        recomputed_orth_errs.append(orth_err_val)
        maps.append(
            {
                "mu_src": mu_src,
                "mu_tgt": mu_tgt,
                "R": R,
                "scale": scale,
                # Always return the loader-recomputed orthogonality error, never the serialized claim.
                "orth_err": torch.tensor(orth_err_val, dtype=torch.float32),
            }
        )
    meta: dict[str, Any] = {
        "source_model": raw_meta.get("source_model", ""),
        "anchor_model": raw_meta.get("anchor_model", SMOL_ANCHOR_REPO),
        "d_src": int(maps[0]["R"].shape[0]),
        "d_tgt": int(maps[0]["R"].shape[1]),
        "tap_layers": tap_layers,
        "anchor_layers": json.loads(raw_meta.get("anchor_layers", json.dumps(SMOL_ANCHOR_LAYERS))),
        "n_fit_pairs": int(raw_meta.get("n_fit_pairs", "0")),
        "n_val_pairs": int(raw_meta.get("n_val_pairs", "0")),
        "geometry": json.loads(raw_meta.get("geometry", "[]")),
        "recomputed_orth_errs": recomputed_orth_errs,
        "sha256": file_sha256(path),
    }
    return tap_layers, maps, meta


def model_slug(repo_id: str) -> str:
    """Stable filesystem-safe slug for a Hugging Face repo ID."""
    return repo_id.lower().replace("/", "__").replace(" ", "_")
