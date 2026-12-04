"""KV-cache packing/unpacking & closed-form Plato's Key Procrustes alignment.

Supports two Universal Neuralese operating modes:
  1. Same-Family Exact KV Handoff (`SameFamilyKvCodec`):
     Losslessly packs/unpacks HuggingFace `DynamicCache` across all transformer
     layers into a single `[L, 2, H_kv, T, D]` BF16 tensor (`.safetensors`).
     Works out-of-the-box with zero training on `Qwen/Qwen2.5-1.5B-Instruct`
     (28 layers x 2 K/V x 2 KV heads x T tokens x 128 head_dim).
  2. Cross-Family Plato's Key Procrustes Alignment (`PlatosKeyProcrustesAligner`):
     Fits one closed-form orthogonal Procrustes rotation `R_l` per layer via SVD
     (`M = X_src^T X_anchor = U S V^T`, `R = U V^T`) aligning a foreign model
     family's hidden states (e.g. TinyLlama / OLMo-2) into an anchor model
     family's latent space (e.g. SmolLM2) so a single frozen KV translator can be
     reused across arbitrary model families.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Protocol

import torch
from transformers.cache_utils import DynamicCache


def _cache_to_layer_pairs(past_key_values: Any) -> list[tuple[torch.Tensor, torch.Tensor]]:
    """Extract `(key, value)` tensor pairs cleanly across Transformers 4.x / 5.x."""
    if hasattr(past_key_values, "layers"):
        # Transformers >= 4.50 DynamicCache exposes `.layers[i].keys / .values`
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
        # k, v shape: [1, H_kv, T, D]
        if k.shape[0] != 1 or v.shape[0] != 1:
            raise ValueError(f"expected batch=1 KV tensors, got k={k.shape}, v={v.shape}")
        layers.append(torch.stack([k[0], v[0]], dim=0))  # [2, H_kv, T, D]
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
    """Closed-form orthogonal Procrustes alignment: argmin_{R^T R = I} ||X_src R - X_anchor||_F.

    Args:
        x_source: `[N, D]` unlabeled token hidden states from the new model family.
        x_anchor: `[N, D]` matched token hidden states from the anchor model family.
        allow_reflection: If False, enforces special orthogonal group SO(D) (`det(R) = +1`).

    Returns:
        `(R, mean_cosine_sim)` where `R` has shape `[D, D]` and satisfies `R^T R = I`.
    """
    if x_source.shape != x_anchor.shape or x_source.ndim != 2:
        raise ValueError(
            f"expected matching 2D matrices [N, D], got {x_source.shape} vs {x_anchor.shape}"
        )
    xs = x_source.detach().float()
    xa = x_anchor.detach().float()

    # Center & solve M = X_src^T X_anchor = U S V^T -> R = U V^T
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
    cos = torch.nn.functional.cosine_similarity(aligned, xa_c, dim=-1).mean().item()
    return rot.to(dtype=x_source.dtype), float(cos)


class KvTranslator(Protocol):
    """Interface for a frozen anchor-space -> coordinator-KV translator (e.g. SmolLM2 -> Qwen2.5)."""

    def translate(self, anchor_hidden: torch.Tensor) -> torch.Tensor:
        """Map `[L_src, T, D_anchor]` hidden states into `[L_dst, 2, H_kv, K_slots, D_head]`."""
        ...


@dataclass
class PlatosKeyLayerBasis:
    rotations: list[torch.Tensor]  # per-layer [D, D] orthogonal matrices
    orthogonality_error: float
    mean_cosine_after: float
    mean_cosine_before: float


def fit_multilayer_platos_key(
    source_layers: list[torch.Tensor],
    anchor_layers: list[torch.Tensor],
) -> PlatosKeyLayerBasis:
    """Fit closed-form per-layer Procrustes rotations across all layers."""
    if len(source_layers) != len(anchor_layers):
        raise ValueError("source_layers and anchor_layers must have identical length")
    rotations: list[torch.Tensor] = []
    cos_before_vals: list[float] = []
    cos_after_vals: list[float] = []
    max_ortho_err = 0.0

    for xs, xa in zip(source_layers, anchor_layers):
        xs_c = xs.float() - xs.float().mean(dim=0, keepdim=True)
        xa_c = xa.float() - xa.float().mean(dim=0, keepdim=True)
        cos_before = torch.nn.functional.cosine_similarity(xs_c, xa_c, dim=-1).mean().item()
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


from typing import Any  # noqa: E402
