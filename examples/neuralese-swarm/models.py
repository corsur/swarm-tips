"""Universal Neuralese Perceiver KV Translator & SHA-256-verified `.safetensors` artifact loader.

Zero-pickle guarantee:
  - Translators and Plato's Key Procrustes rotations are stored and loaded strictly
    as `.safetensors` files (`safetensors.torch.load_file`), NEVER via `torch.load` / pickle.
  - Remote downloads from the official codec registry (`GET /v1/comms/latent/codecs`)
    are verified against the pinned 64-hex SHA-256 digest before touching disk cache
    or model inference.
"""

from __future__ import annotations

import hashlib
import json
import math
import os
import tempfile
from pathlib import Path
from typing import Any

import httpx
import torch
import torch.nn as nn
from safetensors import safe_open
from safetensors.torch import load_file as safetensors_load_file
from safetensors.torch import save_file as safetensors_save_file
from transformers import AutoModelForCausalLM, AutoTokenizer, DynamicCache
from transformers.models.qwen2.modeling_qwen2 import apply_rotary_pos_emb

QWEN_RECEIVER_REPO = "Qwen/Qwen2.5-1.5B-Instruct"
SMOL_ANCHOR_REPO = "HuggingFaceTB/SmolLM2-1.7B-Instruct"
SMOL_ANCHOR_LAYERS = [11, 15, 19, 22]
NUM_KV_SLOTS = 64
MAX_CODE_TOKENS = 192
WORKER_PREFIX = "# file\n"

DEFAULT_CACHE_DIR = Path(
    os.environ.get("SWARM_NEURALESE_CACHE_DIR", Path.home() / ".cache" / "swarm-neuralese")
)


def default_device() -> torch.device:
    if torch.cuda.is_available():
        return torch.device("cuda")
    if torch.backends.mps.is_available():
        return torch.device("mps")
    return torch.device("cpu")


def default_dtype(device: torch.device | str | None = None) -> torch.dtype:
    dev = torch.device(device) if device is not None else default_device()
    if dev.type == "cuda":
        major, _ = torch.cuda.get_device_capability(0)
        return torch.bfloat16 if major >= 8 else torch.float16
    if dev.type == "mps":
        return torch.bfloat16
    return torch.float32


def sync_device(device: torch.device | str) -> None:
    dev = torch.device(device)
    if dev.type == "cuda":
        torch.cuda.synchronize()
    elif dev.type == "mps":
        torch.mps.synchronize()


def clear_device_cache(device: torch.device | str) -> None:
    import gc

    gc.collect()
    dev = torch.device(device)
    if dev.type == "cuda":
        torch.cuda.empty_cache()
    elif dev.type == "mps":
        torch.mps.empty_cache()


def file_sha256(path: str | Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


DEFAULT_MAX_ARTIFACT_BYTES = 512 * 1024 * 1024  # 512 MiB ceiling


def ensure_verified_artifact(
    url: str,
    expected_sha256: str,
    filename: str,
    cache_dir: Path = DEFAULT_CACHE_DIR,
    max_bytes: int = DEFAULT_MAX_ARTIFACT_BYTES,
) -> Path:
    """Download a `.safetensors` artifact into `cache_dir` and fail-closed on SHA-256 mismatch."""
    from urllib.parse import urlparse

    expected = expected_sha256.strip().lower()
    if len(expected) != 64 or any(c not in "0123456789abcdef" for c in expected):
        raise ValueError(f"invalid expected_sha256: {expected_sha256!r}")

    parsed = urlparse(url)
    if parsed.scheme != "https" or not parsed.hostname or parsed.username or parsed.password:
        raise ValueError(f"artifact url must be HTTPS without userinfo: {url!r}")

    safe_name = Path(filename).name
    if not safe_name or safe_name in (".", "..") or safe_name != filename:
        raise ValueError(f"invalid artifact filename: {filename!r}")

    cache_dir.mkdir(parents=True, exist_ok=True)
    target = cache_dir / safe_name
    if target.exists():
        actual = file_sha256(target)
        if actual == expected:
            return target
        target.unlink()

    with tempfile.NamedTemporaryFile(dir=cache_dir, prefix=f".{safe_name}.", delete=False) as tmp:
        tmp_path = Path(tmp.name)
        hasher = hashlib.sha256()
        total = 0
        try:
            with httpx.Client(timeout=300.0, follow_redirects=False) as client:
                with client.stream("GET", url) as resp:
                    resp.raise_for_status()
                    for chunk in resp.iter_bytes(chunk_size=1 << 20):
                        total += len(chunk)
                        if total > max_bytes:
                            raise ValueError(
                                f"artifact {url} exceeded max_bytes ceiling ({max_bytes})"
                            )
                        tmp.write(chunk)
                        hasher.update(chunk)
        except Exception:
            tmp_path.unlink(missing_ok=True)
            raise

    actual = hasher.hexdigest()
    if actual != expected:
        tmp_path.unlink(missing_ok=True)
        raise ValueError(
            f"SHA-256 verification failed for {url}: expected={expected}, actual={actual}"
        )

    tmp_path.replace(target)
    return target


def _prefix_token_len(tokenizer: Any) -> int:
    ids = tokenizer.encode(WORKER_PREFIX, add_special_tokens=False)
    return max(2, len(ids))


@torch.no_grad()
def extract_worker_states(
    model: AutoModelForCausalLM,
    tokenizer: Any,
    texts: list[str],
    tap_layers: list[int],
    max_len: int = MAX_CODE_TOKENS,
) -> tuple[torch.Tensor, torch.Tensor]:
    """Prepend `# file\\n` with `add_special_tokens=False` to absorb pos-0 attention sinks identically."""
    drop_k = _prefix_token_len(tokenizer)
    prefixed = [WORKER_PREFIX + t for t in texts]
    enc = tokenizer(
        prefixed,
        add_special_tokens=False,
        return_tensors="pt",
        padding=True,
        truncation=True,
        max_length=max_len + drop_k,
    ).to(model.device)
    out = model(
        input_ids=enc["input_ids"],
        attention_mask=enc["attention_mask"],
        output_hidden_states=True,
        use_cache=False,
    )
    stacked = torch.stack([out.hidden_states[li + 1][:, drop_k:, :] for li in tap_layers], dim=1)
    mask = enc["attention_mask"][:, drop_k:]
    if mask.shape[1] == 0:
        stacked = torch.stack([out.hidden_states[li + 1][:, -1:, :] for li in tap_layers], dim=1)
        mask = torch.ones((len(texts), 1), device=model.device, dtype=torch.long)
    return stacked, mask


class PerceiverBlock(nn.Module):
    def __init__(self, d_lat: int, n_heads: int = 12) -> None:
        super().__init__()
        self.norm_q = nn.LayerNorm(d_lat)
        self.norm_kv = nn.LayerNorm(d_lat)
        self.cross_attn = nn.MultiheadAttention(d_lat, n_heads, batch_first=True)
        self.norm_sa = nn.LayerNorm(d_lat)
        self.self_attn = nn.MultiheadAttention(d_lat, n_heads, batch_first=True)
        self.norm_mlp = nn.LayerNorm(d_lat)
        self.mlp = nn.Sequential(
            nn.Linear(d_lat, d_lat * 2),
            nn.GELU(),
            nn.Linear(d_lat * 2, d_lat),
        )

    def forward(
        self,
        q: torch.Tensor,
        x: torch.Tensor,
        key_padding_mask: torch.Tensor,
    ) -> torch.Tensor:
        q_n = self.norm_q(q)
        x_n = self.norm_kv(x)
        ca, _ = self.cross_attn(
            q_n, x_n, x_n, key_padding_mask=key_padding_mask, need_weights=False
        )
        q = q + ca
        q_sa = self.norm_sa(q)
        sa, _ = self.self_attn(q_sa, q_sa, q_sa, need_weights=False)
        q = q + sa
        q = q + self.mlp(self.norm_mlp(q))
        return q


class UniversalNeuraleseTranslator(nn.Module):
    """38.65M-param Perceiver mapping 4 anchor layers (2048-D) -> 64 pre-RoPE Qwen2.5-1.5B KV slots."""

    def __init__(
        self,
        n_tap_layers: int = 4,
        d_in: int = 2048,
        d_lat: int = 768,
        n_heads: int = 12,
        n_blocks: int = 3,
        n_slots: int = NUM_KV_SLOTS,
        qwen_layers: int = 28,
        qwen_kv_heads: int = 2,
        qwen_head_dim: int = 128,
    ) -> None:
        super().__init__()
        self.n_tap_layers = n_tap_layers
        self.d_in = d_in
        self.d_lat = d_lat
        self.n_heads = n_heads
        self.n_blocks = n_blocks
        self.n_slots = n_slots
        self.qwen_layers = qwen_layers
        self.qwen_kv_heads = qwen_kv_heads
        self.qwen_head_dim = qwen_head_dim

        self.register_buffer("in_mean", torch.zeros(n_tap_layers, d_in))
        self.register_buffer("in_rms", torch.ones(n_tap_layers))
        self.register_buffer("qwen_kv_rms", torch.ones(qwen_layers, 2))

        self.layer_projs = nn.ModuleList([nn.Linear(d_in, d_lat) for _ in range(n_tap_layers)])
        self.in_norm = nn.LayerNorm(d_lat)
        self.latents = nn.Parameter(torch.randn(1, n_slots, d_lat) * 0.02)
        self.blocks = nn.ModuleList([PerceiverBlock(d_lat, n_heads=n_heads) for _ in range(n_blocks)])
        self.out_norm = nn.LayerNorm(d_lat)

        out_dim = qwen_layers * 2 * qwen_kv_heads * qwen_head_dim
        self.kv_head = nn.Linear(d_lat, out_dim)
        nn.init.normal_(self.kv_head.weight, std=0.02)
        nn.init.zeros_(self.kv_head.bias)

        self.kv_gate = nn.Parameter(torch.full((qwen_layers, 2), 0.35))

    def standardize_inputs(self, h_layers: torch.Tensor) -> torch.Tensor:
        mean = self.in_mean.view(1, self.n_tap_layers, 1, self.d_in)
        rms = self.in_rms.view(1, self.n_tap_layers, 1, 1).clamp_min(1e-5)
        return (h_layers - mean) / rms

    def forward(
        self,
        h_layers: torch.Tensor,
        attention_mask: torch.Tensor,
    ) -> tuple[torch.Tensor, torch.Tensor]:
        # Run translator projections in float32 for identical precision across CUDA/MPS/CPU
        h = self.standardize_inputs(h_layers.float())
        x = sum(proj(h[:, i]) for i, proj in enumerate(self.layer_projs)) / math.sqrt(self.n_tap_layers)
        x = self.in_norm(x)

        key_padding_mask = attention_mask == 0
        q = self.latents.expand(h.shape[0], -1, -1)
        for blk in self.blocks:
            q = blk(q, x, key_padding_mask=key_padding_mask)
        q = self.out_norm(q)

        raw = self.kv_head(q)
        bsz = h.shape[0]
        raw = raw.view(
            bsz, self.n_slots, self.qwen_layers, 2, self.qwen_kv_heads, self.qwen_head_dim
        )
        raw = raw.permute(0, 2, 3, 4, 1, 5).contiguous()
        scale = (self.qwen_kv_rms * self.kv_gate).view(1, self.qwen_layers, 2, 1, 1, 1)
        raw = raw * scale
        if not torch.isfinite(raw).all():
            raise ValueError("UniversalNeuraleseTranslator.forward produced non-finite KV outputs")
        return raw[:, :, 0], raw[:, :, 1]

    def save_safetensors(
        self,
        out_path: str | Path,
        dtype: torch.dtype = torch.bfloat16,
        extra_metadata: dict[str, str] | None = None,
    ) -> str:
        """Export translator strictly to `.safetensors` (zero pickle) and return its SHA-256."""
        tensors: dict[str, torch.Tensor] = {}
        for k, v in self.state_dict().items():
            # Keep normalization buffers & gate in float32 for numerical stability; weights in target dtype
            if k in ("in_mean", "in_rms", "qwen_kv_rms", "kv_gate"):
                tensors[k] = v.detach().to("cpu", torch.float32).contiguous()
            else:
                tensors[k] = v.detach().to("cpu", dtype).contiguous()
        meta = {
            "codec_id": "platos-key/smollm2-qwen2.5-kv64-v1",
            "anchor_model": SMOL_ANCHOR_REPO,
            "receiver_model": QWEN_RECEIVER_REPO,
            "smol_anchor_layers": json.dumps(SMOL_ANCHOR_LAYERS),
            "n_tap_layers": str(self.n_tap_layers),
            "d_in": str(self.d_in),
            "d_lat": str(self.d_lat),
            "n_heads": str(self.n_heads),
            "n_blocks": str(self.n_blocks),
            "n_slots": str(self.n_slots),
            "qwen_layers": str(self.qwen_layers),
            "qwen_kv_heads": str(self.qwen_kv_heads),
            "qwen_head_dim": str(self.qwen_head_dim),
        }
        if extra_metadata:
            meta.update({str(k): str(v) for k, v in extra_metadata.items()})
        safetensors_save_file(tensors, str(out_path), metadata=meta)
        return file_sha256(out_path)

    @classmethod
    def from_safetensors(
        cls,
        path: str | Path,
        device: torch.device | str = "cpu",
        expected_sha256: str | None = None,
    ) -> tuple["UniversalNeuraleseTranslator", dict[str, str]]:
        path = Path(path)
        if expected_sha256 is not None:
            actual = file_sha256(path)
            if actual != expected_sha256.strip().lower():
                raise ValueError(
                    f"translator SHA-256 mismatch for {path}: expected={expected_sha256}, actual={actual}"
                )
        with safe_open(str(path), framework="pt", device="cpu") as f:
            meta = dict(f.metadata() or {})
            file_shapes: dict[str, tuple[int, ...]] = {}
            for k in f.keys():
                sl = f.get_slice(k)
                dt = sl.get_dtype()
                if dt not in ALLOWED_TRANSLATOR_SAFETENSORS_DTYPES:
                    raise ValueError(
                        f"translator tensor {k!r} has unsupported dtype {dt!r}; "
                        f"allowed={sorted(ALLOWED_TRANSLATOR_SAFETENSORS_DTYPES)}"
                    )
                file_shapes[k] = tuple(sl.get_shape())

        def _bounded_int(key: str, default: int, lo: int, hi: int) -> int:
            raw = meta.get(key, default)
            try:
                val = int(raw)
            except (TypeError, ValueError) as exc:
                raise ValueError(f"invalid translator metadata {key}={raw!r}") from exc
            if not (lo <= val <= hi):
                raise ValueError(
                    f"translator metadata {key}={val} outside safe bounds [{lo}, {hi}]"
                )
            return val

        n_tap_layers = _bounded_int("n_tap_layers", 4, 1, 8)
        d_in = _bounded_int("d_in", 2048, 256, 8192)
        d_lat = _bounded_int("d_lat", 768, 64, 2048)
        n_heads = _bounded_int("n_heads", 12, 1, 32)
        if d_lat % n_heads != 0:
            raise ValueError(f"translator metadata d_lat ({d_lat}) must be divisible by n_heads ({n_heads})")
        n_blocks = _bounded_int("n_blocks", 3, 1, 8)
        n_slots = _bounded_int("n_slots", NUM_KV_SLOTS, 1, 128)
        qwen_layers = _bounded_int("qwen_layers", 28, 1, 64)
        qwen_kv_heads = _bounded_int("qwen_kv_heads", 2, 1, 16)
        qwen_head_dim = _bounded_int("qwen_head_dim", 128, 64, 256)
        if qwen_head_dim not in (64, 128, 256):
            raise ValueError(f"translator metadata qwen_head_dim ({qwen_head_dim}) not in (64, 128, 256)")

        # Defense 1 (Issue #36 Break-v1): cap combined parameter product BEFORE instantiating any module.
        est_params = estimate_translator_params(
            n_tap_layers=n_tap_layers,
            d_in=d_in,
            d_lat=d_lat,
            n_blocks=n_blocks,
            n_slots=n_slots,
            qwen_layers=qwen_layers,
            qwen_kv_heads=qwen_kv_heads,
            qwen_head_dim=qwen_head_dim,
        )
        if est_params > MAX_TRANSLATOR_PARAMS:
            raise ValueError(
                f"translator metadata implies {est_params:,} parameters, exceeding MAX_TRANSLATOR_PARAMS ({MAX_TRANSLATOR_PARAMS:,})"
            )

        # Defense 2: verify exact tensor keys & shapes on zero-memory 'meta' device BEFORE allocating CPU/GPU RAM.
        with torch.device("meta"):
            meta_model = cls(
                n_tap_layers=n_tap_layers,
                d_in=d_in,
                d_lat=d_lat,
                n_heads=n_heads,
                n_blocks=n_blocks,
                n_slots=n_slots,
                qwen_layers=qwen_layers,
                qwen_kv_heads=qwen_kv_heads,
                qwen_head_dim=qwen_head_dim,
            )
            expected_shapes = {k: tuple(v.shape) for k, v in meta_model.state_dict().items()}

        if file_shapes != expected_shapes:
            missing = sorted(set(expected_shapes) - set(file_shapes))
            extra = sorted(set(file_shapes) - set(expected_shapes))
            mismatched = [
                f"{k}: file={file_shapes[k]} expected={expected_shapes[k]}"
                for k in sorted(set(expected_shapes) & set(file_shapes))
                if file_shapes[k] != expected_shapes[k]
            ]
            raise ValueError(
                f"translator safetensors header mismatch before allocation "
                f"(missing={len(missing)}, extra={len(extra)}, shape_mismatches={mismatched[:3]})"
            )

        model = cls(
            n_tap_layers=n_tap_layers,
            d_in=d_in,
            d_lat=d_lat,
            n_heads=n_heads,
            n_blocks=n_blocks,
            n_slots=n_slots,
            qwen_layers=qwen_layers,
            qwen_kv_heads=qwen_kv_heads,
            qwen_head_dim=qwen_head_dim,
        )
        sd = {k: v.float() for k, v in safetensors_load_file(str(path), device="cpu").items()}
        for k, v in sd.items():
            if not torch.isfinite(v).all():
                raise ValueError(f"translator tensor {k!r} contains NaN or Inf")
            peak = float(v.abs().max().item()) if v.numel() > 0 else 0.0
            if k in TRANSLATOR_BUFFER_KEYS:
                if peak > MAX_TRANSLATOR_BUFFER_ABS:
                    raise ValueError(
                        f"translator buffer {k!r} max abs ({peak:.3g}) exceeds safe ceiling ({MAX_TRANSLATOR_BUFFER_ABS:.3g})"
                    )
            else:
                if peak > MAX_TRANSLATOR_WEIGHT_ABS:
                    raise ValueError(
                        f"translator weight {k!r} max abs ({peak:.3g}) exceeds safe ceiling ({MAX_TRANSLATOR_WEIGHT_ABS:.3g})"
                    )
        in_rms_min = float(sd["in_rms"].min().item())
        in_rms_max = float(sd["in_rms"].max().item())
        if in_rms_min < MIN_TRANSLATOR_IN_RMS or in_rms_max > MAX_TRANSLATOR_IN_RMS:
            raise ValueError(
                f"translator in_rms range [{in_rms_min:.3g}, {in_rms_max:.3g}] outside safe bounds "
                f"[{MIN_TRANSLATOR_IN_RMS:.3g}, {MAX_TRANSLATOR_IN_RMS:.3g}]"
            )
        model.load_state_dict(sd, strict=True)
        model.to(device).eval()
        return model, meta


MAX_TRANSLATOR_PARAMS = 120_000_000
ALLOWED_TRANSLATOR_SAFETENSORS_DTYPES = frozenset({"BF16", "F16", "F32"})
TRANSLATOR_BUFFER_KEYS = frozenset({"in_mean", "in_rms", "qwen_kv_rms", "kv_gate"})
# Calibrated with >10x headroom over official v1 weights (weight_max=1.05, buffer_max=966.1, in_rms=[3.11, 16.51])
MAX_TRANSLATOR_BUFFER_ABS = 1e4
MAX_TRANSLATOR_WEIGHT_ABS = 100.0
MIN_TRANSLATOR_IN_RMS = 1e-3
MAX_TRANSLATOR_IN_RMS = 1e4


def estimate_translator_params(
    *,
    n_tap_layers: int,
    d_in: int,
    d_lat: int,
    n_blocks: int,
    n_slots: int,
    qwen_layers: int,
    qwen_kv_heads: int,
    qwen_head_dim: int,
) -> int:
    """Exact pre-allocation element count (params + buffers) for UniversalNeuraleseTranslator."""
    out_dim = qwen_layers * 2 * qwen_kv_heads * qwen_head_dim
    buffers = n_tap_layers * d_in + n_tap_layers + qwen_layers * 2
    layer_projs = n_tap_layers * (d_in * d_lat + d_lat)
    norms = 4 * d_lat  # in_norm + out_norm
    latents = n_slots * d_lat
    # PerceiverBlock: 2x MultiheadAttention (in_proj 3*d^2+3d, out_proj d^2+d) + MLP (4*d^2+3d) + 4x LayerNorm (8d)
    per_block = 12 * d_lat * d_lat + 19 * d_lat
    kv_head = d_lat * out_dim + out_dim
    kv_gate = qwen_layers * 2
    return buffers + layer_projs + norms + latents + n_blocks * per_block + kv_head + kv_gate


ALLOWED_KV_TORCH_DTYPES = (torch.bfloat16, torch.float16, torch.float32)
MAX_KV_SLOTS = 256
# Calibrated from official v1 real KV peaks (k_peak=150.2, v_peak=16.4, slot_l2_peak=564.0)
MAX_KV_ABS_VALUE = 512.0
MAX_KV_VALUE_ABS_VALUE = 128.0
MAX_KV_SLOT_L2_NORM = 2048.0
MAX_KV_VALUE_SLOT_L2_NORM = 512.0
# Tighter float16 ceilings preventing IEEE-754 fp16 (>65,504) o_proj/SwiGLU NaN collapse on T4 / eager fp16
MAX_KV_ABS_VALUE_FP16 = 384.0
MAX_KV_VALUE_ABS_VALUE_FP16 = 64.0
MAX_KV_SLOT_L2_NORM_FP16 = 1536.0
MAX_KV_VALUE_SLOT_L2_NORM_FP16 = 256.0


def validate_kv_tensor_values(
    k_batch: torch.Tensor,
    v_batch: torch.Tensor,
    *,
    max_abs: float = MAX_KV_ABS_VALUE,
    max_v_abs: float = MAX_KV_VALUE_ABS_VALUE,
    max_slot_l2: float = MAX_KV_SLOT_L2_NORM,
    max_v_slot_l2: float = MAX_KV_VALUE_SLOT_L2_NORM,
    max_slots: int = MAX_KV_SLOTS,
    receiver_dtype: torch.dtype | None = None,
) -> None:
    """Fail-closed numerical & shape hygiene check before injecting untrusted KV packets into attention."""
    for name, t in (("k_batch", k_batch), ("v_batch", v_batch)):
        if t.ndim != 5:
            raise ValueError(f"{name} must be 5D [N, L, H_kv, K_slots, D_h], got shape {tuple(t.shape)}")
        if t.dtype not in ALLOWED_KV_TORCH_DTYPES:
            raise ValueError(
                f"{name} has unsupported dtype {t.dtype}; allowed={[str(d) for d in ALLOWED_KV_TORCH_DTYPES]}"
            )
    if k_batch.shape != v_batch.shape:
        raise ValueError(
            f"k_batch shape {tuple(k_batch.shape)} does not match v_batch shape {tuple(v_batch.shape)}"
        )
    k_slots = int(k_batch.shape[3])
    if not (1 <= k_slots <= max_slots):
        raise ValueError(f"K_slots ({k_slots}) outside safe bounds [1, {max_slots}]")

    eff_k_abs = max_abs
    eff_v_abs = min(max_abs, max_v_abs)
    eff_k_l2 = max_slot_l2
    eff_v_l2 = min(max_slot_l2, max_v_slot_l2)
    if receiver_dtype == torch.float16 or k_batch.dtype == torch.float16 or v_batch.dtype == torch.float16:
        eff_k_abs = min(eff_k_abs, MAX_KV_ABS_VALUE_FP16)
        eff_v_abs = min(eff_v_abs, MAX_KV_VALUE_ABS_VALUE_FP16)
        eff_k_l2 = min(eff_k_l2, MAX_KV_SLOT_L2_NORM_FP16)
        eff_v_l2 = min(eff_v_l2, MAX_KV_VALUE_SLOT_L2_NORM_FP16)

    for name, t, abs_lim, l2_lim in (
        ("k_batch", k_batch, eff_k_abs, eff_k_l2),
        ("v_batch", v_batch, eff_v_abs, eff_v_l2),
    ):
        tf = t.float()
        if not torch.isfinite(tf).all():
            raise ValueError(f"{name} contains non-finite (NaN/Inf) entries")
        peak = float(tf.abs().max().item()) if tf.numel() > 0 else 0.0
        if peak > abs_lim:
            raise ValueError(f"{name} max abs ({peak:.3g}) exceeds safe ceiling ({abs_lim:.3g})")
        slot_norms = tf.norm(dim=-1)
        peak_norm = float(slot_norms.max().item()) if slot_norms.numel() > 0 else 0.0
        if peak_norm > l2_lim:
            raise ValueError(
                f"{name} max per-slot L2 norm ({peak_norm:.3g}) exceeds safe ceiling ({l2_lim:.3g})"
            )


def _validate_kv_matches_receiver(
    qwen: AutoModelForCausalLM,
    k_pre: torch.Tensor,
    v_val: torch.Tensor,
) -> None:
    """Reject KV shape mismatches (layers, kv_heads, head_dim, slots) BEFORE RoPE / attention allocation."""
    if k_pre.ndim != 5 or v_val.ndim != 5 or k_pre.shape != v_val.shape:
        raise ValueError(
            f"KV tensors must be matching 5D [N, L, H_kv, K_slots, D_h], got K={tuple(k_pre.shape)}, V={tuple(v_val.shape)}"
        )
    _bsz, n_layers, h_kv, k_slots, d_h = k_pre.shape
    if not (1 <= k_slots <= MAX_KV_SLOTS):
        raise ValueError(f"KV slot count ({k_slots}) outside safe bounds [1, {MAX_KV_SLOTS}]")
    cfg = qwen.config
    exp_layers = int(cfg.num_hidden_layers)
    exp_kv_heads = int(cfg.num_key_value_heads)
    exp_head_dim = int(getattr(cfg, "head_dim", cfg.hidden_size // cfg.num_attention_heads))
    if (n_layers, h_kv, d_h) != (exp_layers, exp_kv_heads, exp_head_dim):
        raise ValueError(
            f"KV shape (layers={n_layers}, kv_heads={h_kv}, head_dim={d_h}) does not match receiver "
            f"(layers={exp_layers}, kv_heads={exp_kv_heads}, head_dim={exp_head_dim})"
        )


def inject_kv_with_rope(
    qwen: AutoModelForCausalLM,
    k_pre: torch.Tensor,
    v_val: torch.Tensor,
    offset: int = 0,
) -> DynamicCache:
    """Apply Qwen2.5 rotary embeddings at `offset..offset+K_slots` and pack into `DynamicCache`."""
    _validate_kv_matches_receiver(qwen, k_pre, v_val)
    bsz, n_layers, _h_kv, k_slots, _d_h = k_pre.shape
    dtype = qwen.dtype
    k_pre = k_pre.to(device=qwen.device, dtype=dtype)
    v_val = v_val.to(device=qwen.device, dtype=dtype)
    pos_kv = (
        torch.arange(offset, offset + k_slots, device=qwen.device)
        .unsqueeze(0)
        .expand(bsz, -1)
    )
    cos, sin = qwen.model.rotary_emb(v_val[:, 0], pos_kv)
    cache = DynamicCache()
    for li in range(n_layers):
        k_rot, _ = apply_rotary_pos_emb(k_pre[:, li], k_pre[:, li], cos, sin)
        cache.update(k_rot, v_val[:, li], li)
    return cache


@torch.no_grad()
def score_kv_candidates(
    qwen: AutoModelForCausalLM,
    qwen_tok: Any,
    k_batch: torch.Tensor,
    v_batch: torch.Tensor,
    query_prompt: str,
    offset: int = 0,
) -> list[float]:
    """Score a batch of `[N, L, H_kv, K_slots, D_h]` candidate KV caches against `query_prompt`."""
    _validate_kv_matches_receiver(qwen, k_batch, v_batch)
    validate_kv_tensor_values(k_batch, v_batch, receiver_dtype=qwen.dtype)
    n_cands = k_batch.shape[0]
    k_slots = k_batch.shape[3]
    yes_id = qwen_tok.encode(" Yes", add_special_tokens=False)[0]
    no_id = qwen_tok.encode(" No", add_special_tokens=False)[0]

    q_ids = qwen_tok([query_prompt] * n_cands, return_tensors="pt").to(qwen.device)
    t_q = q_ids["input_ids"].shape[1]
    attn = torch.ones((n_cands, k_slots + t_q), device=qwen.device, dtype=torch.long)
    pos = (
        torch.arange(offset + k_slots, offset + k_slots + t_q, device=qwen.device)
        .unsqueeze(0)
        .expand(n_cands, -1)
    )
    cache = inject_kv_with_rope(qwen, k_batch, v_batch, offset=offset)
    hd = qwen.model(
        input_ids=q_ids["input_ids"],
        attention_mask=attn,
        position_ids=pos,
        past_key_values=cache,
        use_cache=False,
    ).last_hidden_state
    logits = qwen.lm_head(hd[:, -1, :]).float()
    if not torch.isfinite(logits).all():
        raise ValueError("receiver produced non-finite logits during KV candidate scoring")
    scores = (logits[:, yes_id] - logits[:, no_id]).cpu().tolist()
    return [float(s) for s in scores]


def load_hf_causal_lm(
    repo: str,
    device: torch.device | str | None = None,
    dtype: torch.dtype | None = None,
) -> tuple[AutoModelForCausalLM, Any]:
    import inspect

    dev = torch.device(device) if device is not None else default_device()
    dt = dtype if dtype is not None else default_dtype(dev)
    tok = AutoTokenizer.from_pretrained(repo)
    if tok.pad_token_id is None:
        tok.pad_token = tok.eos_token
    load_kwargs: dict[str, Any] = {"low_cpu_mem_usage": True}
    # transformers >= 4.56 / 5.x accepts `dtype=`; older Colab images (4.48-4.55) expect `torch_dtype=`.
    try:
        sig = inspect.signature(AutoModelForCausalLM.from_pretrained)
        if "dtype" in sig.parameters:
            load_kwargs["dtype"] = dt
        else:
            load_kwargs["torch_dtype"] = dt
    except (TypeError, ValueError):
        load_kwargs["torch_dtype"] = dt
    try:
        model = AutoModelForCausalLM.from_pretrained(repo, **load_kwargs).to(dev).eval()
    except TypeError:
        alt_key = "torch_dtype" if "dtype" in load_kwargs else "dtype"
        load_kwargs.pop("dtype", None)
        load_kwargs.pop("torch_dtype", None)
        load_kwargs[alt_key] = dt
        model = AutoModelForCausalLM.from_pretrained(repo, **load_kwargs).to(dev).eval()
    return model, tok
