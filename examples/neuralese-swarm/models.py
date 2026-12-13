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
import ipaddress
import json
import math
import os
import socket
import tempfile
from pathlib import Path
from typing import Any
from urllib.parse import urljoin, urlparse

import httpx
import torch
import torch.nn as nn
from safetensors import safe_open
from safetensors.torch import load_file as safetensors_load_file
from safetensors.torch import save_file as safetensors_save_file
from transformers import AutoConfig, AutoModel, AutoModelForCausalLM, AutoTokenizer, DynamicCache

from wire_contract import (
    FORBIDDEN_IPV4_NETS as _FORBIDDEN_IPV4_NETS,
    FORBIDDEN_IPV6_NETS as _FORBIDDEN_IPV6_NETS,
    is_forbidden_ip as _is_forbidden_ip,
    make_ssrf_guarded_httpx_transport,
    validate_ssrf_url,
    verify_httpx_response_peer_ip,
)

try:
    from transformers import AutoModelForImageTextToText
except ImportError:  # pragma: no cover - older transformers 4.x fallback
    AutoModelForImageTextToText = None  # type: ignore[assignment]

QWEN_RECEIVER_REPO = "Qwen/Qwen2.5-1.5B-Instruct"
QWEN_V2_RECEIVER_REPO = "Qwen/Qwen2.5-3B-Instruct"
SMOL_ANCHOR_REPO = "HuggingFaceTB/SmolLM2-1.7B-Instruct"
SMOL_ANCHOR_LAYERS = [11, 15, 19, 22]
NUM_KV_SLOTS = 64
MAX_CODE_TOKENS = 192
WORKER_PREFIX = "# file\n"

V1_CODEC_ID = "platos-key/smollm2-qwen2.5-kv64-v1"
V2_CODEC_ID = "platos-key/universal-qwen2.5-3b-kv64-v2"
V2_1_5B_CODEC_ID = "platos-key/universal-qwen2.5-1.5b-kv64-v2"
QWEN_V2_7B_RECEIVER_REPO = "Qwen/Qwen2.5-7B-Instruct"
V2_7B_CODEC_ID = "platos-key/universal-qwen2.5-7b-kv64-v2"

GPT_OSS_20B_RECEIVER_REPO = "openai/gpt-oss-20b"
V3_GPT_OSS_20B_CODEC_ID = "platos-key/universal-gpt-oss-20b-kv64-v3"
GPT_OSS_120B_RECEIVER_REPO = "openai/gpt-oss-120b"
V3_GPT_OSS_120B_CODEC_ID = "platos-key/universal-gpt-oss-120b-kv32-v3"
QWEN3_30B_A3B_RECEIVER_REPO = "Qwen/Qwen3-30B-A3B-Instruct-2507"
V3_QWEN3_30B_A3B_CODEC_ID = "platos-key/universal-qwen3-30b-a3b-kv32-v3"

QWEN_V2_LAYERS = 36
QWEN_V2_KV_HEADS = 2
QWEN_V2_HEAD_DIM = 128

RECEIVER_SPECS: dict[str, dict[str, Any]] = {
    QWEN_RECEIVER_REPO: {
        "qwen_layers": 28,
        "qwen_kv_heads": 2,
        "qwen_head_dim": 128,
        "default_n_slots": 64,
        "v1_codec_id": V1_CODEC_ID,
        "v2_codec_id": V2_1_5B_CODEC_ID,
        "anchor_family": "qwen2.5",
    },
    QWEN_V2_RECEIVER_REPO: {
        "qwen_layers": QWEN_V2_LAYERS,
        "qwen_kv_heads": QWEN_V2_KV_HEADS,
        "qwen_head_dim": QWEN_V2_HEAD_DIM,
        "default_n_slots": 64,
        "v1_codec_id": V2_CODEC_ID,
        "v2_codec_id": V2_CODEC_ID,
        "anchor_family": "qwen2.5",
    },
    QWEN_V2_7B_RECEIVER_REPO: {
        "qwen_layers": 28,
        "qwen_kv_heads": 4,
        "qwen_head_dim": 128,
        "default_n_slots": 64,
        "v1_codec_id": V2_7B_CODEC_ID,
        "v2_codec_id": V2_7B_CODEC_ID,
        "anchor_family": "qwen2.5",
    },
    GPT_OSS_20B_RECEIVER_REPO: {
        "qwen_layers": 24,
        "qwen_kv_heads": 8,
        "qwen_head_dim": 64,
        "default_n_slots": 64,
        "v3_codec_id": V3_GPT_OSS_20B_CODEC_ID,
        "anchor_family": "gpt-oss",
    },
    GPT_OSS_120B_RECEIVER_REPO: {
        "qwen_layers": 36,
        "qwen_kv_heads": 8,
        "qwen_head_dim": 64,
        "default_n_slots": 32,
        "supported_n_slots": [32, 48],
        "v3_codec_id": V3_GPT_OSS_120B_CODEC_ID,
        "anchor_family": "gpt-oss",
    },
    QWEN3_30B_A3B_RECEIVER_REPO: {
        "qwen_layers": 48,
        "qwen_kv_heads": 4,
        "qwen_head_dim": 128,
        "default_n_slots": 32,
        "v3_codec_id": V3_QWEN3_30B_A3B_CODEC_ID,
        "anchor_family": "qwen3",
    },
}


def kv_packet_tensor_bytes(
    qwen_layers: int,
    qwen_kv_heads: int = 2,
    n_slots: int = NUM_KV_SLOTS,
    qwen_head_dim: int = 128,
    dtype_bytes: int = 2,
) -> int:
    """Exact packed `[L, 2, H_kv, K_slots, D_h]` KV tensor byte size (2,359,296 B = 2.25 MiB for 3B BF16)."""
    return int(qwen_layers) * 2 * int(qwen_kv_heads) * int(n_slots) * int(qwen_head_dim) * int(dtype_bytes)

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
ALLOWED_ARTIFACT_HOSTS: frozenset[str] = frozenset(
    {
        "github.com",
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
    }
)
def _validate_https_hop(hop_url: str, *, resolve_dns: bool = True) -> str:
    """Validate artifact download URL & redirect hop against shared SSRF and host-allowlist policy."""
    validated_url, _ips = validate_ssrf_url(
        hop_url,
        allow_local=False,
        resolve_dns=resolve_dns,
        allowed_hosts=ALLOWED_ARTIFACT_HOSTS,
        allowed_ports=(None, 443),
        exc_cls=ValueError,
        label="artifact url",
    )
    return validated_url


def ensure_verified_artifact(
    url: str,
    expected_sha256: str,
    filename: str,
    cache_dir: Path = DEFAULT_CACHE_DIR,
    max_bytes: int = DEFAULT_MAX_ARTIFACT_BYTES,
) -> Path:
    """Download a `.safetensors` artifact into `cache_dir` and fail-closed on SHA-256 mismatch."""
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

    current_url = _validate_https_hop(url)

    with tempfile.NamedTemporaryFile(dir=cache_dir, prefix=f".{safe_name}.", delete=False) as tmp:
        tmp_path = Path(tmp.name)
        hasher = hashlib.sha256()
        total = 0
        try:
            transport = make_ssrf_guarded_httpx_transport(
                exc_cls=ValueError,
                allowed_hosts=ALLOWED_ARTIFACT_HOSTS,
                label="artifact url",
            )
            with httpx.Client(timeout=300.0, follow_redirects=False, transport=transport) as client:
                for _hop in range(6):
                    with client.stream("GET", current_url) as resp:
                        verify_httpx_response_peer_ip(resp, exc_cls=ValueError, label="artifact url")
                        if resp.status_code in (301, 302, 303, 307, 308):
                            loc = resp.headers.get("location")
                            if not loc:
                                raise ValueError(
                                    f"artifact redirect HTTP {resp.status_code} missing Location header: {current_url!r}"
                                )
                            current_url = _validate_https_hop(urljoin(current_url, loc))
                            continue
                        if 300 <= resp.status_code < 400:
                            raise ValueError(
                                f"artifact download received unsupported HTTP {resp.status_code} redirect: {current_url!r}"
                            )
                        resp.raise_for_status()
                        raw_cl = resp.headers.get("content-length")
                        if raw_cl is not None:
                            try:
                                cl_val = int(raw_cl)
                            except ValueError:
                                cl_val = None
                            if cl_val is not None and cl_val > max_bytes:
                                raise ValueError(
                                    f"artifact {url} exceeded max_bytes ceiling ({max_bytes})"
                                )
                        for chunk in resp.iter_bytes(chunk_size=1 << 20):
                            total += len(chunk)
                            if total > max_bytes:
                                raise ValueError(
                                    f"artifact {url} exceeded max_bytes ceiling ({max_bytes})"
                                )
                            tmp.write(chunk)
                            hasher.update(chunk)
                        break
                else:
                    raise ValueError(f"too many redirects downloading artifact: {url!r}")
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


def get_text_config(model_or_config: Any) -> Any:
    """Return the language-model config (`config.text_config` for conditional-gen multimodal models, else `config`)."""
    cfg = getattr(model_or_config, "config", model_or_config)
    text_cfg = getattr(cfg, "text_config", None)
    return text_cfg if text_cfg is not None else cfg


def _model_input_device(model: Any) -> torch.device:
    dev = getattr(model, "device", None)
    if dev is not None:
        return torch.device(dev)
    try:
        return next(model.parameters()).device
    except StopIteration:
        return torch.device("cpu")


@torch.no_grad()
def extract_worker_states(
    model: Any,
    tokenizer: Any,
    texts: list[str],
    tap_layers: list[int],
    max_len: int = MAX_CODE_TOKENS,
) -> tuple[torch.Tensor, torch.Tensor]:
    """Prepend `# file\\n` with `add_special_tokens=False` to absorb pos-0 attention sinks identically.

    Supports both standard causal LMs and conditional-generation multimodal wrappers
    (e.g. `Qwen4MoeForConditionalGeneration`, `Gemma4ForConditionalGeneration`) via `config.text_config`.
    """
    text_cfg = get_text_config(model)
    num_layers = getattr(text_cfg, "num_hidden_layers", None)
    if num_layers is not None:
        n_layers_int = int(num_layers)
        for li in tap_layers:
            if not (0 <= int(li) < n_layers_int):
                raise ValueError(
                    f"tap_layer {li} out of range for model with {n_layers_int} text hidden layers"
                )

    dev = _model_input_device(model)
    drop_k = _prefix_token_len(tokenizer)
    prefixed = [WORKER_PREFIX + t for t in texts]
    enc = tokenizer(
        prefixed,
        add_special_tokens=False,
        return_tensors="pt",
        padding=True,
        truncation=True,
        max_length=max_len + drop_k,
    )
    input_ids = enc["input_ids"].to(dev)
    attention_mask = enc["attention_mask"].to(dev)

    out = model(
        input_ids=input_ids,
        attention_mask=attention_mask,
        output_hidden_states=True,
        use_cache=False,
    )
    hidden_states = getattr(out, "hidden_states", None)
    if hidden_states is None:
        lm = getattr(model, "language_model", None) or getattr(
            getattr(model, "model", None), "language_model", None
        )
        if lm is None:
            raise ValueError("model forward did not return hidden_states")
        out = lm(
            input_ids=input_ids,
            attention_mask=attention_mask,
            output_hidden_states=True,
            use_cache=False,
        )
        hidden_states = getattr(out, "hidden_states", None)
    if hidden_states is None:
        raise ValueError("language model forward did not return hidden_states")

    stacked = torch.stack([hidden_states[li + 1][:, drop_k:, :] for li in tap_layers], dim=1)
    mask = attention_mask[:, drop_k:]
    if mask.shape[1] == 0:
        stacked = torch.stack([hidden_states[li + 1][:, -1:, :] for li in tap_layers], dim=1)
        mask = torch.ones((len(texts), 1), device=dev, dtype=torch.long)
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
    """Perceiver mapping 4 anchor layers (2048-D) -> 64 pre-RoPE Qwen2.5 KV slots (v1 1.5B/28L & v2 3B/36L)."""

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
        codec_id: str | None = None,
        receiver_model: str | None = None,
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
        self.codec_id = codec_id or V1_CODEC_ID
        self.receiver_model = receiver_model or QWEN_RECEIVER_REPO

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

    @classmethod
    def for_receiver(
        cls,
        receiver_model: str = QWEN_V2_RECEIVER_REPO,
        *,
        codec_id: str | None = None,
        **kwargs: Any,
    ) -> "UniversalNeuraleseTranslator":
        """Construct a translator pre-sized for a known receiver (`Qwen2.5-1.5B` or `Qwen2.5-3B`)."""
        spec = RECEIVER_SPECS.get(receiver_model)
        if spec is None:
            raise ValueError(
                f"unknown receiver_model {receiver_model!r}; known={sorted(RECEIVER_SPECS)}"
            )
        default_codec = str(spec.get("v2_codec_id") or spec.get("v3_codec_id") or V2_CODEC_ID)
        return cls(
            qwen_layers=int(kwargs.pop("qwen_layers", spec["qwen_layers"])),
            qwen_kv_heads=int(kwargs.pop("qwen_kv_heads", spec["qwen_kv_heads"])),
            qwen_head_dim=int(kwargs.pop("qwen_head_dim", spec["qwen_head_dim"])),
            n_slots=int(kwargs.pop("n_slots", spec.get("default_n_slots", NUM_KV_SLOTS))),
            codec_id=codec_id or default_codec,
            receiver_model=receiver_model,
            **kwargs,
        )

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
        *,
        codec_id: str | None = None,
        receiver_model: str | None = None,
    ) -> str:
        """Export translator strictly to `.safetensors` (zero pickle) and return its SHA-256."""
        tensors: dict[str, torch.Tensor] = {}
        for k, v in self.state_dict().items():
            # Keep normalization buffers & gate in float32 for numerical stability; weights in target dtype
            if k in ("in_mean", "in_rms", "qwen_kv_rms", "kv_gate"):
                tensors[k] = v.detach().to("cpu", torch.float32).contiguous()
            else:
                tensors[k] = v.detach().to("cpu", dtype).contiguous()
        resolved_codec_id = str(codec_id) if codec_id is not None else self.codec_id
        resolved_receiver = str(receiver_model) if receiver_model is not None else self.receiver_model
        meta = {
            "codec_id": resolved_codec_id,
            "anchor_model": SMOL_ANCHOR_REPO,
            "receiver_model": resolved_receiver,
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
        if codec_id is not None:
            meta["codec_id"] = str(codec_id)
        if receiver_model is not None:
            meta["receiver_model"] = str(receiver_model)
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

        codec_id = str(meta.get("codec_id") or V1_CODEC_ID)
        receiver_model = str(meta.get("receiver_model") or QWEN_RECEIVER_REPO)
        meta.setdefault("codec_id", codec_id)
        meta.setdefault("receiver_model", receiver_model)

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
            codec_id=codec_id,
            receiver_model=receiver_model,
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

    @classmethod
    def load_safetensors(
        cls,
        path: str | Path,
        device: torch.device | str = "cpu",
        expected_sha256: str | None = None,
    ) -> tuple["UniversalNeuraleseTranslator", dict[str, str]]:
        """Load a v1 or v2 `.safetensors` translator with header-first security validation."""
        return cls.from_safetensors(path, device=device, expected_sha256=expected_sha256)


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
    cfg = get_text_config(qwen)
    exp_layers = int(cfg.num_hidden_layers)
    exp_kv_heads = int(cfg.num_key_value_heads)
    exp_head_dim = int(getattr(cfg, "head_dim", None) or (cfg.hidden_size // cfg.num_attention_heads))
    if (n_layers, h_kv, d_h) != (exp_layers, exp_kv_heads, exp_head_dim):
        raise ValueError(
            f"KV shape (layers={n_layers}, kv_heads={h_kv}, head_dim={d_h}) does not match receiver "
            f"(layers={exp_layers}, kv_heads={exp_kv_heads}, head_dim={exp_head_dim})"
        )


def _rotate_half(x: torch.Tensor) -> torch.Tensor:
    """Standard NeoX / Qwen / Llama half-split rotary helper `[-x2, x1]`."""
    x1 = x[..., : x.shape[-1] // 2]
    x2 = x[..., x.shape[-1] // 2 :]
    return torch.cat((-x2, x1), dim=-1)


def _apply_rope_to_key(
    k_layer: torch.Tensor,
    cos: torch.Tensor,
    sin: torch.Tensor,
) -> torch.Tensor:
    """Architecture-agnostic RoPE application for `[B, H_kv, K_slots, D_h]` keys.

    - Full-dim `cos/sin` (`rope_dim == D_h`, Qwen2 / Qwen3 / Llama): bit-for-bit identical to
      `qwen2.modeling_qwen2.apply_rotary_pos_emb`.
    - Half-dim `cos/sin` (`rope_dim * 2 == D_h`, `GptOssRotaryEmbedding`): matches
      `gpt_oss.modeling_gpt_oss._apply_rotary_emb` bit-for-bit.
    - Partial RoPE (`0 < rope_dim < D_h`, even): rotates leading `rope_dim` channels cleanly.
    """
    d_h = int(k_layer.shape[-1])
    rope_dim = int(cos.shape[-1])
    cos_u = cos.unsqueeze(1) if cos.ndim == 3 else cos
    sin_u = sin.unsqueeze(1) if sin.ndim == 3 else sin
    if rope_dim == d_h:
        return (k_layer * cos_u) + (_rotate_half(k_layer) * sin_u)
    if rope_dim * 2 == d_h:
        first_half, second_half = torch.chunk(k_layer, 2, dim=-1)
        first_ = first_half * cos_u - second_half * sin_u
        second_ = second_half * cos_u + first_half * sin_u
        return torch.cat((first_, second_), dim=-1)
    if 0 < rope_dim < d_h and rope_dim % 2 == 0:
        k_rot = (k_layer[..., :rope_dim] * cos_u) + (_rotate_half(k_layer[..., :rope_dim]) * sin_u)
        return torch.cat((k_rot, k_layer[..., rope_dim:]), dim=-1)
    raise ValueError(f"incompatible RoPE cos/sin dim ({rope_dim}) for key head_dim ({d_h})")


def _call_rotary_emb(
    rotary_emb: Any,
    x: torch.Tensor,
    pos_kv: torch.Tensor,
    *,
    layer_type: str | None = None,
) -> tuple[torch.Tensor, torch.Tensor]:
    if layer_type is not None:
        try:
            return rotary_emb(x, pos_kv, layer_type=layer_type)
        except TypeError:
            pass
    try:
        return rotary_emb(x, pos_kv)
    except TypeError:
        return rotary_emb(x, position_ids=pos_kv)


def inject_kv_with_rope(
    qwen: Any,
    k_pre: torch.Tensor,
    v_val: torch.Tensor,
    offset: int = 0,
) -> DynamicCache:
    """Apply receiver rotary embeddings (Qwen2 / Qwen3 / GptOss) at `offset..offset+K_slots` into `DynamicCache`."""
    import inspect

    _validate_kv_matches_receiver(qwen, k_pre, v_val)
    bsz, n_layers, _h_kv, k_slots, _d_h = k_pre.shape
    dev = _model_input_device(qwen)
    dtype = qwen.dtype
    k_pre = k_pre.to(device=dev, dtype=dtype)
    v_val = v_val.to(device=dev, dtype=dtype)
    pos_kv = (
        torch.arange(offset, offset + k_slots, device=dev)
        .unsqueeze(0)
        .expand(bsz, -1)
    )

    backbone = getattr(qwen, "model", None)
    if backbone is None:
        backbone = getattr(qwen, "language_model", None)
    if backbone is not None and getattr(backbone, "language_model", None) is not None and not hasattr(backbone, "rotary_emb"):
        backbone = backbone.language_model

    shared_rotary = getattr(backbone, "rotary_emb", None) if backbone is not None else None
    layer_types = getattr(get_text_config(qwen), "layer_types", None)
    shared_accepts_layer_type = False
    if shared_rotary is not None and layer_types is not None:
        try:
            shared_accepts_layer_type = "layer_type" in inspect.signature(shared_rotary.forward).parameters
        except (TypeError, ValueError):
            shared_accepts_layer_type = False

    shared_cos_sin: tuple[torch.Tensor, torch.Tensor] | None = None
    cos_sin_by_type: dict[str, tuple[torch.Tensor, torch.Tensor]] = {}
    if shared_rotary is not None and not shared_accepts_layer_type:
        shared_cos_sin = _call_rotary_emb(shared_rotary, v_val[:, 0], pos_kv)

    layers_seq = getattr(backbone, "layers", None) if backbone is not None else None
    cache = DynamicCache()
    for li in range(n_layers):
        if shared_cos_sin is not None:
            cos, sin = shared_cos_sin
        elif shared_rotary is not None and shared_accepts_layer_type and layer_types is not None:
            ltype = str(layer_types[li])
            if ltype not in cos_sin_by_type:
                cos_sin_by_type[ltype] = _call_rotary_emb(shared_rotary, v_val[:, li], pos_kv, layer_type=ltype)
            cos, sin = cos_sin_by_type[ltype]
        elif layers_seq is not None and li < len(layers_seq):
            layer_mod = layers_seq[li]
            layer_rotary = getattr(layer_mod, "rotary_emb", None) or getattr(
                getattr(layer_mod, "self_attn", None), "rotary_emb", None
            )
            if layer_rotary is None:
                raise ValueError(f"receiver layer {li} has no rotary_emb and backbone.rotary_emb is missing")
            cos, sin = _call_rotary_emb(layer_rotary, v_val[:, li], pos_kv)
        else:
            raise ValueError("receiver model exposes neither backbone.rotary_emb nor per-layer rotary_emb")
        k_rot = _apply_rope_to_key(k_pre[:, li], cos, sin)
        cache.update(k_rot, v_val[:, li], li)
    return cache


def _cache_kwarg_for(fn: Any) -> str:
    """Return `'cache'` on transformers >= 5.x or `'past_key_values'` on 4.x / mocks."""
    import inspect

    try:
        if "cache" in inspect.signature(fn).parameters:
            return "cache"
    except (TypeError, ValueError):
        pass
    return "past_key_values"


def _supports_cache_position(model: Any) -> bool:
    """Return True if `model.generate` accepts `cache_position` (transformers 4.x / explicit mocks)."""
    import inspect

    for fn in (
        getattr(model, "prepare_inputs_for_generation", None),
        getattr(model, "forward", None),
    ):
        if fn is None:
            continue
        try:
            if "cache_position" in inspect.signature(fn).parameters:
                return True
        except (TypeError, ValueError):
            pass
    return False


def score_kv_candidates_logits(
    qwen: AutoModelForCausalLM,
    qwen_tok: Any,
    k_batch: torch.Tensor,
    v_batch: torch.Tensor,
    query_prompt: str,
    offset: int = 0,
    *,
    validate_values: bool = True,
) -> torch.Tensor:
    """Differentiably score `[N, L, H_kv, K_slots, D_h]` candidate KV caches against `query_prompt`."""
    _validate_kv_matches_receiver(qwen, k_batch, v_batch)
    if validate_values:
        validate_kv_tensor_values(k_batch, v_batch, receiver_dtype=qwen.dtype)
    n_cands = k_batch.shape[0]
    k_slots = k_batch.shape[3]
    yes_id = qwen_tok.encode(" Yes", add_special_tokens=False)[0]
    no_id = qwen_tok.encode(" No", add_special_tokens=False)[0]

    q_enc = qwen_tok([query_prompt] * n_cands, return_tensors="pt")
    q_input_ids = q_enc["input_ids"].to(qwen.device)
    t_q = q_input_ids.shape[1]
    attn = torch.ones((n_cands, k_slots + t_q), device=qwen.device, dtype=torch.long)
    pos = (
        torch.arange(offset + k_slots, offset + k_slots + t_q, device=qwen.device)
        .unsqueeze(0)
        .expand(n_cands, -1)
    )
    cache = inject_kv_with_rope(qwen, k_batch, v_batch, offset=offset)
    cache_key = _cache_kwarg_for(qwen.model.forward)
    hd = qwen.model(
        input_ids=q_input_ids,
        attention_mask=attn,
        position_ids=pos,
        **{cache_key: cache},
        use_cache=False,
    ).last_hidden_state
    logits = qwen.lm_head(hd[:, -1, :]).float()
    if not torch.isfinite(logits).all():
        raise ValueError("receiver produced non-finite logits during KV candidate scoring")
    return logits[:, yes_id] - logits[:, no_id]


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
    scores = score_kv_candidates_logits(
        qwen,
        qwen_tok,
        k_batch,
        v_batch,
        query_prompt,
        offset=offset,
        validate_values=True,
    )
    return [float(s) for s in scores.cpu().tolist()]


@torch.no_grad()
def generate_from_kv(
    qwen: AutoModelForCausalLM,
    qwen_tok: Any,
    k_pre: torch.Tensor,
    v_val: torch.Tensor,
    prompt: str,
    max_new_tokens: int = 80,
    offset: int = 0,
) -> str:
    """Inject pre-RoPE `[1, L, H_kv, K_slots, D_h]` KV cache and greedily generate text for `prompt`.

    Compatible with both `transformers >= 5.26` (`cache=` API) and `transformers 4.x` (`past_key_values=`
    + `cache_position=`). Supports both `Qwen2.5-1.5B` (28 layers) and `Qwen2.5-3B` (36 layers).
    """
    _validate_kv_matches_receiver(qwen, k_pre, v_val)
    if k_pre.shape[0] != 1:
        raise ValueError(f"generate_from_kv expects batch size 1, got {k_pre.shape[0]}")
    if max_new_tokens < 1:
        return ""
    validate_kv_tensor_values(k_pre, v_val, receiver_dtype=qwen.dtype)

    k_slots = int(k_pre.shape[3])
    enc = qwen_tok(prompt, return_tensors="pt")
    input_ids = enc["input_ids"].to(qwen.device)
    bsz, prompt_len = input_ids.shape
    if prompt_len < 1:
        raise ValueError("generate_from_kv prompt must tokenize to at least 1 token")

    eos_id = getattr(qwen_tok, "eos_token_id", None)
    if eos_id is None:
        eos_id = getattr(qwen.config, "eos_token_id", None)
    pad_id = getattr(qwen_tok, "pad_token_id", None)
    if pad_id is None:
        pad_id = eos_id if isinstance(eos_id, int) else 0

    cache = inject_kv_with_rope(qwen, k_pre, v_val, offset=offset)
    attn_mask = torch.ones((bsz, k_slots + prompt_len), device=qwen.device, dtype=torch.long)

    if offset == 0:
        cache_key = _cache_kwarg_for(
            getattr(qwen, "prepare_inputs_for_generation", qwen.forward)
        )
        gen_kwargs: dict[str, Any] = {
            "input_ids": input_ids,
            "attention_mask": attn_mask,
            cache_key: cache,
            "max_new_tokens": int(max_new_tokens),
            "do_sample": False,
            "pad_token_id": pad_id,
        }
        if eos_id is not None:
            gen_kwargs["eos_token_id"] = eos_id
        if _supports_cache_position(qwen):
            gen_kwargs["cache_position"] = torch.arange(
                k_slots, k_slots + prompt_len, device=qwen.device, dtype=torch.long
            )
        out_ids = qwen.generate(**gen_kwargs)
        new_tokens = out_ids[0, prompt_len:]
        return str(qwen_tok.decode(new_tokens, skip_special_tokens=True)).strip()

    # Non-zero offset: step greedily with explicit RoPE position_ids starting at `offset + k_slots`.
    eos_set: set[int] = set()
    if isinstance(eos_id, int):
        eos_set.add(eos_id)
    elif isinstance(eos_id, (list, tuple, set)):
        eos_set.update(int(x) for x in eos_id)

    fwd_cache_key = _cache_kwarg_for(qwen.forward)
    pos = torch.arange(
        offset + k_slots, offset + k_slots + prompt_len, device=qwen.device, dtype=torch.long
    ).unsqueeze(0)
    out = qwen(
        input_ids=input_ids,
        attention_mask=attn_mask,
        position_ids=pos,
        **{fwd_cache_key: cache},
        use_cache=True,
    )
    logits = out.logits[:, -1, :].float()
    if not torch.isfinite(logits).all():
        raise ValueError("receiver produced non-finite logits during KV generation")
    next_tok = int(logits.argmax(dim=-1).item())
    generated: list[int] = []
    cur_cache_len = k_slots + prompt_len
    cur_pos = offset + k_slots + prompt_len
    for _ in range(int(max_new_tokens)):
        if next_tok in eos_set:
            break
        generated.append(next_tok)
        if len(generated) >= int(max_new_tokens):
            break
        cur_cache_len += 1
        step_ids = torch.tensor([[next_tok]], device=qwen.device, dtype=torch.long)
        step_mask = torch.ones((1, cur_cache_len), device=qwen.device, dtype=torch.long)
        step_pos = torch.tensor([[cur_pos]], device=qwen.device, dtype=torch.long)
        cur_pos += 1
        out = qwen(
            input_ids=step_ids,
            attention_mask=step_mask,
            position_ids=step_pos,
            **{fwd_cache_key: cache},
            use_cache=True,
        )
        logits = out.logits[:, -1, :].float()
        if not torch.isfinite(logits).all():
            raise ValueError("receiver produced non-finite logits during KV generation")
        next_tok = int(logits.argmax(dim=-1).item())
    return str(qwen_tok.decode(generated, skip_special_tokens=True)).strip()


def _has_quantization_config(cfg: Any) -> bool:
    if cfg is None:
        return False
    if getattr(cfg, "quantization_config", None) is not None:
        return True
    text_cfg = getattr(cfg, "text_config", None)
    return getattr(text_cfg, "quantization_config", None) is not None


def _from_pretrained_compat(model_cls: Any, repo: str, load_kwargs: dict[str, Any], dt_val: Any) -> Any:
    import inspect

    kwargs = dict(load_kwargs)
    # transformers >= 4.56 / 5.x accepts `dtype=`; older Colab images (4.48-4.55) expect `torch_dtype=`.
    try:
        sig = inspect.signature(model_cls.from_pretrained)
        dtype_key = "dtype" if "dtype" in sig.parameters else "torch_dtype"
    except (TypeError, ValueError):
        dtype_key = "torch_dtype"
    if dt_val is not None:
        kwargs[dtype_key] = dt_val
    try:
        return model_cls.from_pretrained(repo, **kwargs)
    except TypeError:
        if dt_val is None:
            raise
        alt_key = "torch_dtype" if dtype_key == "dtype" else "dtype"
        kwargs.pop("dtype", None)
        kwargs.pop("torch_dtype", None)
        kwargs[alt_key] = dt_val
        return model_cls.from_pretrained(repo, **kwargs)


# Optional Hugging Face commit-SHA pinning hook (`repo_id -> commit_sha`).
# Left empty by default so offline/local HF caches without commit-specific
# snapshots continue to load cleanly; callers or deployments may populate
# `OFFICIAL_HF_REVISIONS`, pass `revision=...`, or set `SWARM_HF_REVISIONS_JSON`.
OFFICIAL_HF_REVISIONS: dict[str, str] = {}


def _resolve_hf_revision(repo: str, revision: str | None = None) -> str | None:
    if revision is not None:
        rev = str(revision).strip()
        return rev or None
    env_json = os.environ.get("SWARM_HF_REVISIONS_JSON", "").strip()
    if env_json:
        try:
            mapping = json.loads(env_json)
        except json.JSONDecodeError as exc:
            raise ValueError(f"invalid SWARM_HF_REVISIONS_JSON: {exc}") from exc
        if isinstance(mapping, dict):
            raw = mapping.get(repo)
            if isinstance(raw, str) and raw.strip():
                return raw.strip()
    pinned = OFFICIAL_HF_REVISIONS.get(repo)
    if isinstance(pinned, str) and pinned.strip():
        return pinned.strip()
    return None


def load_hf_causal_lm(
    repo: str,
    device: torch.device | str | None = None,
    dtype: torch.dtype | str | None = None,
    *,
    revision: str | None = None,
) -> tuple[Any, Any]:
    """Load a HF causal LM or conditional-generation multimodal wrapper (Qwen4 / Gemma4 / FP8 / MXFP4).

    - Always enforces `use_safetensors=True` and `trust_remote_code=False`.
    - Supports optional commit-SHA pinning via `revision=`, `SWARM_HF_REVISIONS_JSON`, or `OFFICIAL_HF_REVISIONS`
      while preserving local cache compatibility when unpinned (`revision=None`).
    - Respects `config.quantization_config` (passes `dtype="auto"` instead of force-casting FP8/MXFP4 to BF16).
    - Falls back cleanly from `AutoModelForCausalLM` -> `AutoModelForImageTextToText` -> `AutoModel`
      when a conditional-generation architecture raises `ValueError`.
    """
    dev = torch.device(device) if device is not None else default_device()
    resolved_revision = _resolve_hf_revision(repo, revision)

    cfg_kwargs: dict[str, Any] = {"trust_remote_code": False}
    tok_kwargs: dict[str, Any] = {"trust_remote_code": False}
    if resolved_revision is not None:
        cfg_kwargs["revision"] = resolved_revision
        tok_kwargs["revision"] = resolved_revision

    cfg = None
    try:
        cfg = AutoConfig.from_pretrained(repo, **cfg_kwargs)
    except Exception:
        cfg = None

    has_quant = _has_quantization_config(cfg)
    if dtype is not None:
        dt_val: torch.dtype | str | None = dtype
    elif has_quant:
        # Preserve native FP8 / MXFP4 weights instead of force-upcasting to BF16 and overflowing VRAM.
        dt_val = "auto"
    else:
        dt_val = default_dtype(dev)

    tok = AutoTokenizer.from_pretrained(repo, **tok_kwargs)
    if tok.pad_token_id is None and tok.eos_token is not None:
        tok.pad_token = tok.eos_token

    load_kwargs: dict[str, Any] = {
        "low_cpu_mem_usage": True,
        "use_safetensors": True,
        "trust_remote_code": False,
    }
    if resolved_revision is not None:
        load_kwargs["revision"] = resolved_revision
    if has_quant and dev.type == "cuda":
        load_kwargs["device_map"] = {"": dev.index} if dev.index is not None else "auto"

    candidates: list[Any] = [AutoModelForCausalLM]
    if AutoModelForImageTextToText is not None:
        candidates.append(AutoModelForImageTextToText)
    candidates.append(AutoModel)

    last_val_err: ValueError | None = None
    model = None
    for model_cls in candidates:
        try:
            model = _from_pretrained_compat(model_cls, repo, load_kwargs, dt_val)
            break
        except ValueError as exc:
            last_val_err = exc
            continue
    if model is None:
        assert last_val_err is not None
        raise last_val_err

    if getattr(model, "hf_device_map", None) is None:
        try:
            model = model.to(dev)
        except ValueError:
            # Quantized / accelerate-dispatched modules that disallow `.to()` are already placed.
            if not has_quant:
                raise
    return model.eval(), tok
