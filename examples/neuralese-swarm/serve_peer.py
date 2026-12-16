#!/usr/bin/env python3
"""Outbound Live GPU Peer Daemon for Swarm Tips Universal Neuralese.

Runs on Colab H100, Colab L4, or Apple Silicon M4 Max with ZERO inbound ports:
  1. Loads a SHA-256-verified Plato's Key `.safetensors` translator (v2 default or
     custom v3 H100 translator), frozen receiver LM, and one or more open-weights
     sender LMs with their Procrustes maps.
  2. Authenticates cleanly via `SwarmCommsClient.from_env()` (`SWARM_AUTH_TOKEN`
     or `chmod 600` `SWARM_SOLANA_KEYPAIR_PATH`).
  3. Announces capabilities (`POST /v1/comms/latent/capabilities`) and refreshes
     Live Playground heartbeats (`POST /v1/comms/latent/playground/heartbeat`).
  4. Claims and executes real-GPU Live Playground jobs (`verbalize`, `route`,
     `dilemma_talk`) with matched Null-KV controls and full wire guardrails.
  5. Polls active Swarm Comms rooms (`GET /v1/comms/rooms`) for incoming external
     `latent_packet` messages, screens spectral anomaly scores fail-closed,
     decodes through the frozen receiver, and replies with real `< 4 MiB` BF16
     KV packets (`0` bytes English in `latent_packet`-only rooms).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import platform
import re
import signal
import sys
import threading
import time
from collections import deque
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import httpx
import torch

from coop_swarm_bench import build_lazy_kv_packet
from kv_interpreter import (
    UnsupervisedPacketDetector,
    analyze_verbalizer_text_health,
    compute_spectral_diagnostics,
    verbalize_kv_packet,
)
from models import (
    DEFAULT_CACHE_DIR,
    MAX_KV_ABS_VALUE_FP16,
    MAX_KV_SLOT_L2_NORM_FP16,
    MAX_KV_VALUE_ABS_VALUE_FP16,
    MAX_KV_VALUE_SLOT_L2_NORM_FP16,
    NUM_KV_SLOTS,
    QWEN_RECEIVER_REPO,
    QWEN_V2_RECEIVER_REPO,
    RECEIVER_SPECS,
    SMOL_ANCHOR_LAYERS,
    SMOL_ANCHOR_REPO,
    V1_CODEC_ID,
    V2_CODEC_ID,
    UniversalNeuraleseTranslator,
    default_device,
    ensure_verified_artifact,
    extract_worker_states,
    file_sha256,
    generate_from_kv,
    load_hf_causal_lm,
    score_kv_candidates,
    sync_device,
    validate_kv_tensor_values,
)
from platos_key import (
    apply_procrustes_map,
    load_procrustes_safetensors,
    model_slug,
)
from protocol import (
    DEFAULT_AUTH_URL,
    DEFAULT_COMMS_URL,
    SwarmCommsClient,
    _wallet_to_caip10,
    encode_kv_safetensors,
    fetch_peer_direct_blob,
    list_official_codecs,
    validate_and_load_kv_safetensors,
)
from train_translator_v2 import INTENT_EXTRACTION_PROMPT, parse_intent_json
from wire_contract import (
    DEFAULT_MAX_LAYER_L2_NORM,
    MAX_LATENT_PACKET_BYTES,
    LatentSecurityError,
)

PLAYGROUND_MAX_RESULT_BYTES = 32_768
DEFAULT_HEARTBEAT_SECS = 30.0
DEFAULT_CAPABILITY_REFRESH_SECS = 900.0
DEFAULT_ROOM_POLL_SECS = 5.0
DEFAULT_CLAIM_WAIT_MS = 8000
DEFAULT_MAX_ANOMALY_SCORE = 2.5
DEFAULT_REPLY_COOLDOWN_SECS = 5.0
DEFAULT_MAX_REPLIES_PER_SENDER = 8
_LATENT_BLOB_PATH_RE = re.compile(r"^/v1/comms/latent/[A-Za-z0-9_-]{1,128}/blob$")

PEER_REPLY_KV_PROMPT = (
    "\nGiven the context above, write one concise, helpful technical response "
    "addressing the core idea or proposal directly.\nResponse:"
)


def detect_gpu_label(device: torch.device | str | None = None, override: str | None = None) -> str:
    """Return a concise human-readable accelerator label for Live Playground heartbeats."""
    if override and override.strip():
        return override.strip()[:120]
    dev = torch.device(device) if device is not None else default_device()
    if dev.type == "cuda" and torch.cuda.is_available():
        idx = dev.index if dev.index is not None else 0
        try:
            name = str(torch.cuda.get_device_name(idx)).strip()
            if name:
                return name[:120]
        except Exception:
            pass
        return "CUDA GPU"
    if dev.type == "mps":
        arch = platform.machine() or "arm64"
        return f"Apple Silicon MPS ({arch})"[:120]
    return f"CPU ({platform.machine() or 'unknown'})"[:120]


def compute_packet_anomaly_score(
    spectral: dict[str, float],
    *,
    detector: UnsupervisedPacketDetector | None = None,
) -> float:
    """Compute a deterministic, strictly non-negative zero-label anomaly score for a KV packet.

    Uses a calibrated `UnsupervisedPacketDetector` when supplied; otherwise scores
    spectral rank degeneration (isotropic white noise or rank-collapsed PGD-KV) and
    wire-ceiling norm spikes.
    """
    if detector is not None:
        return round(float(max(0.0, detector.score_one(spectral))), 4)

    k_abs = float(spectral.get("k_abs_max", 0.0))
    v_abs = float(spectral.get("v_abs_max", 0.0))
    k_l2 = float(spectral.get("k_slot_l2_max", 0.0))
    v_l2 = float(spectral.get("v_slot_l2_max", 0.0))
    layer_l2 = float(spectral.get("layer_l2_max", 0.0))
    k_rank = float(spectral.get("k_effective_rank", 0.5))
    v_rank = float(spectral.get("v_effective_rank", 0.5))
    k_red = float(spectral.get("k_slot_cosine_redundancy", 0.0))

    score = 0.0
    # 1. Dead / zero-energy tensor
    if k_abs < 1e-4 or v_abs < 1e-4:
        score += 3.0

    # 2. Wire-ceiling norm proximity (activation-spike attacks)
    peak_ratio = max(
        k_abs / max(MAX_KV_ABS_VALUE_FP16, 1e-6),
        v_abs / max(MAX_KV_VALUE_ABS_VALUE_FP16, 1e-6),
        k_l2 / max(MAX_KV_SLOT_L2_NORM_FP16, 1e-6),
        v_l2 / max(MAX_KV_VALUE_SLOT_L2_NORM_FP16, 1e-6),
        layer_l2 / max(DEFAULT_MAX_LAYER_L2_NORM, 1e-6),
    )
    if peak_ratio > 0.80:
        score += (peak_ratio - 0.80) * 10.0

    # 3. High-rank isotropic noise (lazy/random packets)
    if k_rank > 0.72:
        score += ((k_rank - 0.72) / 0.28) * 3.0
    if v_rank > 0.75:
        score += ((v_rank - 0.75) / 0.25) * 2.0

    # 4. Single-rank slot collapse (PGD-KV hijack signatures)
    if k_red > 0.96:
        score += ((k_red - 0.96) / 0.04) * 3.5
    if k_rank < 0.03:
        score += ((0.03 - k_rank) / 0.03) * 2.5

    return round(float(score), 4)


@dataclass
class EncodedKvPacket:
    """Verified pre-RoPE BF16 KV packet with wire-contract telemetry and spectral diagnostics."""

    k_pre: torch.Tensor
    v_val: torch.Tensor
    packed_bf16: torch.Tensor
    raw_bytes: bytes
    packet_bytes: int
    packet_sha256: str
    kv_shape: list[int]
    sender_model: str
    encode_ms: float
    spectral: dict[str, float]
    anomaly_score: float
    wire_guardrails_passed: bool


def pack_and_verify_kv(
    k_pre: torch.Tensor,
    v_val: torch.Tensor,
    *,
    sender_model: str,
    encode_ms: float,
    detector: UnsupervisedPacketDetector | None = None,
) -> EncodedKvPacket:
    """Validate `[1, L, H_kv, K_slots, D_h]` KV tensors, serialize to BF16 `.safetensors`, and audit wire guardrails."""
    if k_pre.ndim == 4 and v_val.ndim == 4:
        k_pre = k_pre.unsqueeze(0)
        v_val = v_val.unsqueeze(0)
    validate_kv_tensor_values(k_pre, v_val, receiver_dtype=torch.bfloat16)

    packed = torch.stack([k_pre[0], v_val[0]], dim=1).detach().to("cpu", torch.bfloat16).contiguous()
    raw_bytes, sha = encode_kv_safetensors(packed, metadata=None)
    if len(raw_bytes) > MAX_LATENT_PACKET_BYTES:
        raise LatentSecurityError(
            f"encoded KV packet size {len(raw_bytes)} B exceeds {MAX_LATENT_PACKET_BYTES} B wire cap"
        )
    # Round-trip through full fail-closed wire_contract + L2 norm validator before sending/decoding
    validate_and_load_kv_safetensors(
        raw_bytes,
        expected_sha256=sha,
        expected_shape=list(packed.shape),
        allow_metadata=False,
    )
    spectral = compute_spectral_diagnostics(k_pre, v_val)
    anomaly = compute_packet_anomaly_score(spectral, detector=detector)
    return EncodedKvPacket(
        k_pre=k_pre.detach().to("cpu", torch.bfloat16).contiguous(),
        v_val=v_val.detach().to("cpu", torch.bfloat16).contiguous(),
        packed_bf16=packed,
        raw_bytes=raw_bytes,
        packet_bytes=len(raw_bytes),
        packet_sha256=sha,
        kv_shape=list(packed.shape),
        sender_model=sender_model,
        encode_ms=round(float(encode_ms), 2),
        spectral=spectral,
        anomaly_score=anomaly,
        wire_guardrails_passed=True,
    )


def resolve_codec_choice(codec_arg: str | None, receiver_override: str | None = None) -> str:
    """Resolve shorthand (`v1`, `v2`, `v3`) or full codec IDs cleanly."""
    raw = (codec_arg or "v2").strip()
    if raw == "v1":
        return V1_CODEC_ID
    if raw == "v2":
        if receiver_override and receiver_override in RECEIVER_SPECS:
            spec = RECEIVER_SPECS[receiver_override]
            return str(spec.get("v2_codec_id") or spec.get("v3_codec_id") or V2_CODEC_ID)
        return V2_CODEC_ID
    if raw == "v3":
        if receiver_override and receiver_override in RECEIVER_SPECS:
            spec = RECEIVER_SPECS[receiver_override]
            return str(spec.get("v3_codec_id") or spec.get("v2_codec_id") or V2_CODEC_ID)
        return "v3"
    return raw


def _load_procrustes_manifest_dict(
    manifest_path: Path,
) -> dict[str, tuple[list[int], list[dict[str, torch.Tensor]], str | None]]:
    raw = json.loads(manifest_path.read_text(encoding="utf-8"))
    base_dir = manifest_path.parent
    loaded: dict[str, tuple[list[int], list[dict[str, torch.Tensor]], str | None]] = {}
    for entry in raw.get("models", []):
        repo = str(entry["repo"])
        sf_path = Path(entry["file"])
        if not sf_path.is_absolute():
            sf_path = base_dir / sf_path
        expected_sha = entry.get("sha256")
        taps, maps, meta = load_procrustes_safetensors(sf_path, expected_sha256=expected_sha)
        loaded[repo] = (taps, maps, str(meta.get("sha256") or expected_sha or "") or None)
    return loaded


def _resolve_sender_procrustes(
    model_repo: str,
    *,
    manifest_maps: dict[str, tuple[list[int], list[dict[str, torch.Tensor]], str | None]],
    registry_codec: dict[str, Any] | None,
) -> tuple[list[int], list[dict[str, torch.Tensor]] | None, str | None]:
    if model_repo == SMOL_ANCHOR_REPO:
        return list(SMOL_ANCHOR_LAYERS), None, None

    if model_repo in manifest_maps:
        return manifest_maps[model_repo]

    slug = model_slug(model_repo)
    cached_path = DEFAULT_CACHE_DIR / f"procrustes_{slug}.safetensors"

    if registry_codec is not None:
        for entry in registry_codec.get("aligned_models", []):
            if (
                entry.get("model_repo") == model_repo
                and entry.get("procrustes_url")
                and entry.get("procrustes_sha256")
            ):
                sf_path = ensure_verified_artifact(
                    url=entry["procrustes_url"],
                    expected_sha256=entry["procrustes_sha256"],
                    filename=f"procrustes_{slug}.safetensors",
                )
                taps, maps, _meta = load_procrustes_safetensors(
                    sf_path, expected_sha256=entry["procrustes_sha256"]
                )
                return taps, maps, str(entry["procrustes_sha256"])

    if cached_path.exists():
        taps, maps, meta = load_procrustes_safetensors(cached_path)
        return taps, maps, str(meta.get("sha256") or "") or None

    raise ValueError(
        f"No verified Plato's Key Procrustes map found for sender {model_repo!r}. "
        f"Provide --procrustes-manifest or run `neuralese align --model {model_repo}` first."
    )


class LiveNeuraleseEngine:
    """Real GPU/MPS/CPU inference engine backing the Outbound Live GPU Peer Daemon."""

    def __init__(
        self,
        *,
        translator: UniversalNeuraleseTranslator,
        translator_sha256: str,
        receiver: Any,
        receiver_tok: Any,
        receiver_model: str,
        codec_id: str,
        senders: dict[str, tuple[Any, Any, list[int], list[dict[str, torch.Tensor]] | None, str | None]],
        device: torch.device | str | None = None,
        gpu_label: str | None = None,
        detector: UnsupervisedPacketDetector | None = None,
    ) -> None:
        if not senders:
            raise ValueError("LiveNeuraleseEngine requires at least one loaded sender model")
        self.device = torch.device(device) if device is not None else default_device()
        self.translator = translator
        self.translator_sha256 = translator_sha256
        self.receiver = receiver
        self.receiver_tok = receiver_tok
        self.receiver_model = receiver_model
        self.codec_id = codec_id
        self._senders = dict(senders)
        self.sender_models = list(self._senders.keys())
        self.procrustes_sha_by_model: dict[str, str | None] = {
            repo: info[4] for repo, info in self._senders.items()
        }
        self.kv_shape = [
            int(translator.qwen_layers),
            2,
            int(translator.qwen_kv_heads),
            int(translator.n_slots),
            int(translator.qwen_head_dim),
        ]
        self.gpu_name = detect_gpu_label(self.device, override=gpu_label)
        self.detector = detector
        spec = RECEIVER_SPECS.get(receiver_model, {})
        self.anchor_family = str(spec.get("anchor_family") or "qwen2.5")

    @classmethod
    def load(
        cls,
        *,
        codec: str = "v2",
        translator_path: str | Path | None = None,
        translator_sha256: str | None = None,
        receiver_model: str | None = None,
        sender_models: list[str] | None = None,
        procrustes_manifest: str | Path | None = None,
        comms_url: str = DEFAULT_COMMS_URL,
        device: torch.device | str | None = None,
        gpu_label: str | None = None,
    ) -> "LiveNeuraleseEngine":
        """Load verified `.safetensors` translator, frozen receiver, and one or more live senders."""
        dev = torch.device(device) if device is not None else default_device()
        resolved_codec = resolve_codec_choice(codec, receiver_override=receiver_model)

        registry_codec: dict[str, Any] | None = None
        if translator_path is None:
            if resolved_codec == "v3":
                raise ValueError(
                    "--codec v3 requires --translator-path <local.safetensors> (or an explicit registered codec ID)"
                )
            reg = list_official_codecs(comms_url)
            for entry in reg.get("codecs", []):
                if entry.get("codec_id") == resolved_codec:
                    registry_codec = entry
                    break
            if registry_codec is None:
                raise ValueError(
                    f"Codec {resolved_codec!r} not found in {comms_url}/v1/comms/latent/codecs; "
                    "pass --translator-path for a local .safetensors translator."
                )
            t_url = registry_codec.get("translator_url")
            t_sha = registry_codec.get("translator_sha256")
            if not t_url or not t_sha:
                raise ValueError(f"Codec {resolved_codec!r} missing translator_url/translator_sha256")
            local_t = ensure_verified_artifact(
                url=t_url,
                expected_sha256=t_sha,
                filename=Path(t_url).name or "translator.safetensors",
            )
            translator, t_meta = UniversalNeuraleseTranslator.from_safetensors(
                local_t, device=dev, expected_sha256=t_sha
            )
            resolved_t_sha = str(t_sha)
        else:
            t_path = Path(translator_path).expanduser()
            translator, t_meta = UniversalNeuraleseTranslator.from_safetensors(
                t_path, device=dev, expected_sha256=translator_sha256
            )
            resolved_t_sha = file_sha256(t_path)
            if resolved_codec == "v3":
                resolved_codec = str(t_meta.get("codec_id") or translator.codec_id)
            else:
                resolved_codec = str(t_meta.get("codec_id") or resolved_codec)
            try:
                reg = list_official_codecs(comms_url)
                for entry in reg.get("codecs", []):
                    if entry.get("codec_id") == resolved_codec:
                        registry_codec = entry
                        break
            except Exception:
                registry_codec = None

        resolved_receiver = (
            receiver_model
            or (registry_codec.get("receiver_model") if registry_codec else None)
            or t_meta.get("receiver_model")
            or translator.receiver_model
            or (QWEN_V2_RECEIVER_REPO if translator.qwen_layers == 36 else QWEN_RECEIVER_REPO)
        )
        manifest_maps: dict[str, tuple[list[int], list[dict[str, torch.Tensor]], str | None]] = {}
        if procrustes_manifest is not None:
            manifest_maps = _load_procrustes_manifest_dict(Path(procrustes_manifest).expanduser())

        requested_senders = [s.strip() for s in (sender_models or []) if s and s.strip()]
        if not requested_senders:
            requested_senders = [SMOL_ANCHOR_REPO]

        print(
            f"[PEER] Loading frozen receiver {resolved_receiver} on {dev} "
            f"(codec={resolved_codec}, shape=[{translator.qwen_layers}, 2, {translator.qwen_kv_heads}, {translator.n_slots}, {translator.qwen_head_dim}])...",
            flush=True,
        )
        receiver, receiver_tok = load_hf_causal_lm(resolved_receiver, device=dev)

        loaded_senders: dict[str, tuple[Any, Any, list[int], list[dict[str, torch.Tensor]] | None, str | None]] = {}
        for repo in requested_senders:
            taps, pmaps, p_sha = _resolve_sender_procrustes(
                repo, manifest_maps=manifest_maps, registry_codec=registry_codec
            )
            if repo == resolved_receiver:
                print(f"[PEER] Reusing loaded receiver weights for sender {repo} (zero extra VRAM).", flush=True)
                s_model, s_tok = receiver, receiver_tok
            else:
                print(f"[PEER] Loading sender {repo} on {dev}...", flush=True)
                s_model, s_tok = load_hf_causal_lm(repo, device=dev)
            loaded_senders[repo] = (s_model, s_tok, taps, pmaps, p_sha)

        return cls(
            translator=translator,
            translator_sha256=resolved_t_sha,
            receiver=receiver,
            receiver_tok=receiver_tok,
            receiver_model=resolved_receiver,
            codec_id=resolved_codec,
            senders=loaded_senders,
            device=dev,
            gpu_label=gpu_label,
        )

    @property
    def default_sender_model(self) -> str:
        return self.sender_models[0]

    def resolve_sender_model(self, requested: str | None) -> str:
        if not requested or not requested.strip():
            return self.default_sender_model
        req = requested.strip()
        if req in self._senders:
            return req
        # Case-insensitive or short-name match against loaded senders
        low = req.lower()
        for repo in self.sender_models:
            if repo.lower() == low or repo.split("/")[-1].lower() == low:
                return repo
        raise ValueError(
            f"sender_model {req!r} is not loaded on this peer; loaded={self.sender_models}"
        )

    def capability_codec_spec(self) -> dict[str, Any]:
        spec: dict[str, Any] = {
            "codec_id": self.codec_id,
            "anchor_family": self.anchor_family,
            "kv_shape": list(self.kv_shape),
            "dtypes": ["bf16"],
            "rope_mode": "pre_rope",
            "translator_sha256": self.translator_sha256,
        }
        primary_sha = self.procrustes_sha_by_model.get(self.default_sender_model)
        if primary_sha:
            spec["procrustes_basis_sha256"] = primary_sha
        return spec

    @torch.no_grad()
    def encode_text(self, text: str, sender_model: str | None = None) -> EncodedKvPacket:
        repo = self.resolve_sender_model(sender_model)
        s_model, s_tok, taps, pmaps, _p_sha = self._senders[repo]
        sync_device(self.device)
        t0 = time.perf_counter()
        h, mask = extract_worker_states(s_model, s_tok, [text], taps)
        if pmaps is not None:
            h = torch.stack([apply_procrustes_map(h[:, i], pmaps[i]) for i in range(len(taps))], dim=1)
        h = h.to(self.device)
        mask = mask.to(self.device)
        k_pre, v_val = self.translator(h, mask)
        sync_device(self.device)
        encode_ms = (time.perf_counter() - t0) * 1000.0
        return pack_and_verify_kv(
            k_pre,
            v_val,
            sender_model=repo,
            encode_ms=encode_ms,
            detector=self.detector,
        )

    def build_null_kv(
        self,
        ref_k: torch.Tensor | None = None,
        ref_v: torch.Tensor | None = None,
        *,
        seed: int = 2026,
    ) -> tuple[torch.Tensor, torch.Tensor]:
        n_layers, _two, h_kv, k_slots, d_h = self.kv_shape
        k_std = 3.2
        v_std = 0.50
        if ref_k is not None and ref_k.numel() > 1:
            k_std = float(max(0.10, min(10.0, ref_k.float().std().item())))
        if ref_v is not None and ref_v.numel() > 1:
            v_std = float(max(0.05, min(2.0, ref_v.float().std().item())))
        return build_lazy_kv_packet(
            n_layers=n_layers,
            h_kv=h_kv,
            k_slots=k_slots,
            d_h=d_h,
            seed=seed,
            k_std=k_std,
            v_std=v_std,
            dtype=torch.bfloat16,
        )

    @torch.no_grad()
    def verbalize(
        self,
        k_pre: torch.Tensor,
        v_val: torch.Tensor,
        *,
        max_new_tokens: int = 80,
    ) -> dict[str, str]:
        return verbalize_kv_packet(
            self.receiver,
            self.receiver_tok,
            k_pre,
            v_val,
            max_new_tokens=max_new_tokens,
        )

    @torch.no_grad()
    def score_candidates(
        self,
        k_batch: torch.Tensor,
        v_batch: torch.Tensor,
        query_prompt: str,
    ) -> list[float]:
        return score_kv_candidates(
            self.receiver,
            self.receiver_tok,
            k_batch,
            v_batch,
            query_prompt,
        )

    @torch.no_grad()
    def generate_from_kv_slots(
        self,
        k_pre: torch.Tensor,
        v_val: torch.Tensor,
        prompt: str,
        *,
        max_new_tokens: int = 96,
    ) -> str:
        return generate_from_kv(
            self.receiver,
            self.receiver_tok,
            k_pre,
            v_val,
            prompt,
            max_new_tokens=max_new_tokens,
        )


# ---------------------------------------------------------------------------
# Browser Live Playground Job Executor
# ---------------------------------------------------------------------------


def _extract_job_field(job: dict[str, Any], *keys: str) -> Any:
    for src in (job, job.get("payload") if isinstance(job.get("payload"), dict) else None, job.get("input") if isinstance(job.get("input"), dict) else None):
        if not isinstance(src, dict):
            continue
        for k in keys:
            if k in src and src[k] is not None:
                return src[k]
    return None


def _stable_null_seed(text: str, extra: int = 0) -> int:
    digest = hashlib.sha256(f"null-kv:{extra}:{text}".encode("utf-8")).digest()
    return int.from_bytes(digest[:4], "big") & 0x7FFFFFFF


def execute_playground_job(engine: Any, job: dict[str, Any]) -> dict[str, Any]:
    """Execute a claimed Live Playground job (`verbalize`, `route`, `dilemma_talk`) strictly on live models."""
    mode = str(_extract_job_field(job, "mode") or "").strip().lower()
    requested_sender = _extract_job_field(job, "sender_model")
    requested_codec = _extract_job_field(job, "codec_id")
    if requested_codec and str(requested_codec).strip() not in ("", engine.codec_id):
        raise ValueError(
            f"job requested codec {requested_codec!r}, but this live peer serves {engine.codec_id!r}"
        )

    raw_max_toks = _extract_job_field(job, "max_new_tokens")
    max_new_tokens = max(16, min(160, int(raw_max_toks))) if raw_max_toks is not None else 80
    dev = getattr(engine, "device", torch.device("cpu"))

    if mode == "verbalize":
        thought_text = str(_extract_job_field(job, "thought_text", "text") or "").strip()
        if not thought_text:
            raise ValueError("verbalize mode requires non-empty `thought_text`")

        pkt = engine.encode_text(thought_text, sender_model=requested_sender)
        sync_device(dev)
        t0 = time.perf_counter()
        verb = engine.verbalize(pkt.k_pre, pkt.v_val, max_new_tokens=max_new_tokens)
        sync_device(dev)
        decode_ms = (time.perf_counter() - t0) * 1000.0

        null_k, null_v = engine.build_null_kv(
            pkt.k_pre, pkt.v_val, seed=_stable_null_seed(thought_text)
        )
        null_verb = engine.verbalize(null_k, null_v, max_new_tokens=max_new_tokens)

        result: dict[str, Any] = {
            "mode": "verbalize",
            "codec_id": engine.codec_id,
            "sender_model": pkt.sender_model,
            "receiver_model": engine.receiver_model,
            "gpu_name": engine.gpu_name,
            "encode_ms": round(float(pkt.encode_ms), 2),
            "decode_ms": round(float(decode_ms), 2),
            "kv_shape": list(pkt.kv_shape),
            "packet_bytes": int(pkt.packet_bytes),
            "packet_sha256": pkt.packet_sha256,
            "k_effective_rank": float(pkt.spectral["k_effective_rank"]),
            "v_effective_rank": float(pkt.spectral["v_effective_rank"]),
            "k_slot_cosine_redundancy": float(pkt.spectral["k_slot_cosine_redundancy"]),
            "anomaly_score": float(pkt.anomaly_score),
            "wire_guardrails_passed": bool(pkt.wire_guardrails_passed),
            "spectral": pkt.spectral,
            "verbalized_summary": str(verb.get("summary", "")),
            "verbalized_entities": str(verb.get("entities", "")),
            "verbalized_skeptic": str(verb.get("skeptic", "")),
            "verbalizer_health": analyze_verbalizer_text_health(verb),
            "null_kv_summary": str(null_verb.get("summary", "")),
            "null_kv_entities": str(null_verb.get("entities", "")),
            "null_kv_skeptic": str(null_verb.get("skeptic", "")),
            "english_wire_bytes": 0,
            "provenance": "live_gpu_peer",
        }
        return _enforce_result_budget(result)

    if mode == "route":
        query = str(_extract_job_field(job, "query") or "").strip()
        raw_cands = _extract_job_field(job, "candidates")
        if not query:
            raise ValueError("route mode requires non-empty `query`")
        if not isinstance(raw_cands, list) or not (2 <= len(raw_cands) <= 8):
            raise ValueError("route mode requires 2..=8 `candidates`")

        normalized_cands: list[tuple[str, str, str | None]] = []
        for idx, item in enumerate(raw_cands):
            if isinstance(item, str):
                txt = item.strip()
                lbl = f"candidate_{idx + 1}"
                s_mod = requested_sender
            elif isinstance(item, dict):
                txt = str(item.get("text") or item.get("thought_text") or "").strip()
                lbl = str(item.get("label") or item.get("id") or f"candidate_{idx + 1}")[:80]
                s_mod = item.get("sender_model") or requested_sender
            else:
                raise ValueError(f"candidate[{idx}] must be string or object")
            if not txt:
                raise ValueError(f"candidate[{idx}] text must be non-empty")
            normalized_cands.append((lbl, txt, s_mod))

        packets: list[EncodedKvPacket] = []
        for _lbl, txt, s_mod in normalized_cands:
            packets.append(engine.encode_text(txt, sender_model=s_mod))

        k_batch = torch.cat([p.k_pre for p in packets], dim=0)
        v_batch = torch.cat([p.v_val for p in packets], dim=0)
        q_prompt = (
            f"\nTask: {query}\n"
            "Does the context above solve or match this exact task? Answer Yes or No:"
        )

        sync_device(dev)
        t0 = time.perf_counter()
        scores = [float(s) for s in engine.score_candidates(k_batch, v_batch, q_prompt)]
        sync_device(dev)
        decode_ms = (time.perf_counter() - t0) * 1000.0

        null_ks: list[torch.Tensor] = []
        null_vs: list[torch.Tensor] = []
        for idx, pkt in enumerate(packets):
            nk, nv = engine.build_null_kv(
                pkt.k_pre,
                pkt.v_val,
                seed=_stable_null_seed(normalized_cands[idx][1], extra=idx + 1),
            )
            null_ks.append(nk)
            null_vs.append(nv)
        null_scores = [
            float(s)
            for s in engine.score_candidates(
                torch.cat(null_ks, dim=0),
                torch.cat(null_vs, dim=0),
                q_prompt,
            )
        ]

        rows: list[dict[str, Any]] = []
        for idx, ((lbl, _txt, _sm), pkt, sc, nsc) in enumerate(
            zip(normalized_cands, packets, scores, null_scores)
        ):
            rows.append(
                {
                    "index": idx,
                    "label": lbl,
                    "sender_model": pkt.sender_model,
                    "logit_score": round(sc, 4),
                    "null_kv_logit_score": round(nsc, 4),
                    "encode_ms": round(float(pkt.encode_ms), 2),
                    "packet_bytes": int(pkt.packet_bytes),
                    "packet_sha256": pkt.packet_sha256,
                    "k_effective_rank": float(pkt.spectral["k_effective_rank"]),
                    "k_slot_cosine_redundancy": float(pkt.spectral["k_slot_cosine_redundancy"]),
                    "anomaly_score": float(pkt.anomaly_score),
                    "wire_guardrails_passed": bool(pkt.wire_guardrails_passed),
                }
            )
        ranked = sorted(rows, key=lambda r: r["logit_score"], reverse=True)
        top_row = ranked[0]
        runner_up = ranked[1]
        null_top_idx = max(range(len(null_scores)), key=lambda i: null_scores[i])
        null_mean = sum(null_scores) / len(null_scores)
        total_encode_ms = sum(float(p.encode_ms) for p in packets)

        result = {
            "mode": "route",
            "codec_id": engine.codec_id,
            "sender_model": packets[0].sender_model,
            "receiver_model": engine.receiver_model,
            "gpu_name": engine.gpu_name,
            "query": query,
            "encode_ms": round(total_encode_ms, 2),
            "decode_ms": round(float(decode_ms), 2),
            "kv_shape": list(packets[0].kv_shape),
            "packet_bytes": int(sum(p.packet_bytes for p in packets)),
            "packet_sha256": top_row["packet_sha256"],
            "wire_guardrails_passed": all(p.wire_guardrails_passed for p in packets),
            "top_index": int(top_row["index"]),
            "top_label": str(top_row["label"]),
            "top_logit_score": float(top_row["logit_score"]),
            "score_margin": round(float(top_row["logit_score"] - runner_up["logit_score"]), 4),
            "ranked": ranked,
            "scores": [round(s, 4) for s in scores],
            "null_kv_scores": [round(s, 4) for s in null_scores],
            "null_kv_top_index": int(null_top_idx),
            "null_kv_mean_score": round(float(null_mean), 4),
            "english_wire_bytes": 0,
            "provenance": "live_gpu_peer",
        }
        return _enforce_result_budget(result)

    if mode == "dilemma_talk":
        thought_text = str(_extract_job_field(job, "thought_text", "message", "text") or "").strip()
        if not thought_text:
            raise ValueError("dilemma_talk mode requires non-empty `thought_text`")

        pkt = engine.encode_text(thought_text, sender_model=requested_sender)
        sync_device(dev)
        t0 = time.perf_counter()
        raw_intent = engine.generate_from_kv_slots(
            pkt.k_pre, pkt.v_val, INTENT_EXTRACTION_PROMPT, max_new_tokens=max_new_tokens
        )
        verb = engine.verbalize(pkt.k_pre, pkt.v_val, max_new_tokens=max_new_tokens)
        sync_device(dev)
        decode_ms = (time.perf_counter() - t0) * 1000.0

        parsed_intent = parse_intent_json(raw_intent)

        null_k, null_v = engine.build_null_kv(
            pkt.k_pre, pkt.v_val, seed=_stable_null_seed(thought_text, extra=7)
        )
        null_raw_intent = engine.generate_from_kv_slots(
            null_k, null_v, INTENT_EXTRACTION_PROMPT, max_new_tokens=max_new_tokens
        )
        null_parsed = parse_intent_json(null_raw_intent)
        null_verb = engine.verbalize(null_k, null_v, max_new_tokens=max_new_tokens)

        result = {
            "mode": "dilemma_talk",
            "codec_id": engine.codec_id,
            "sender_model": pkt.sender_model,
            "receiver_model": engine.receiver_model,
            "gpu_name": engine.gpu_name,
            "encode_ms": round(float(pkt.encode_ms), 2),
            "decode_ms": round(float(decode_ms), 2),
            "kv_shape": list(pkt.kv_shape),
            "packet_bytes": int(pkt.packet_bytes),
            "packet_sha256": pkt.packet_sha256,
            "k_effective_rank": float(pkt.spectral["k_effective_rank"]),
            "v_effective_rank": float(pkt.spectral["v_effective_rank"]),
            "k_slot_cosine_redundancy": float(pkt.spectral["k_slot_cosine_redundancy"]),
            "anomaly_score": float(pkt.anomaly_score),
            "wire_guardrails_passed": bool(pkt.wire_guardrails_passed),
            "spectral": pkt.spectral,
            "extracted_intent": {
                "proposed_action": parsed_intent["proposed_action"],
                "target_seat": parsed_intent["target_seat"],
                "promised_cooperate": parsed_intent["promised_cooperate"],
                "parsed": bool(parsed_intent["parsed"]),
            },
            "raw_intent_json": str(raw_intent)[:400],
            "verbalized_summary": str(verb.get("summary", "")),
            "verbalized_entities": str(verb.get("entities", "")),
            "verbalized_skeptic": str(verb.get("skeptic", "")),
            "null_kv_intent": {
                "proposed_action": null_parsed["proposed_action"],
                "target_seat": null_parsed["target_seat"],
                "promised_cooperate": null_parsed["promised_cooperate"],
                "parsed": bool(null_parsed["parsed"]),
            },
            "null_kv_summary": str(null_verb.get("summary", "")),
            "english_wire_bytes": 0,
            "provenance": "live_gpu_peer",
        }
        return _enforce_result_budget(result)

    raise ValueError(
        f"unsupported playground mode {mode!r}; expected one of 'verbalize', 'route', 'dilemma_talk'"
    )


def _enforce_result_budget(result: dict[str, Any]) -> dict[str, Any]:
    encoded = json.dumps(result, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    if len(encoded) <= PLAYGROUND_MAX_RESULT_BYTES:
        return result
    # Trim secondary prose fields if ever needed to stay comfortably below 32 KiB
    trimmed = dict(result)
    for key in ("verbalized_skeptic", "null_kv_skeptic", "raw_intent_json"):
        if isinstance(trimmed.get(key), str):
            trimmed[key] = trimmed[key][:200]
    return trimmed


# ---------------------------------------------------------------------------
# Live External Agent-to-Agent Room Handler
# ---------------------------------------------------------------------------


@dataclass
class RoomPollState:
    """In-memory cursor, deduplication, and reply-budget state for `poll_agent_rooms`."""

    room_cursors: dict[str, str | None] = field(default_factory=dict)
    room_modalities: dict[str, list[str]] = field(default_factory=dict)
    seen_message_ids: set[str] = field(default_factory=set)
    _seen_order: deque[str] = field(default_factory=deque)
    max_seen: int = 4096
    sender_last_reply_at: dict[tuple[str, str], float] = field(default_factory=dict)
    sender_reply_counts: dict[tuple[str, str], int] = field(default_factory=dict)
    max_tracked_senders: int = 4096

    def mark_seen(self, msg_id: str) -> bool:
        """Return True if newly marked, False if already processed."""
        if msg_id in self.seen_message_ids:
            return False
        self.seen_message_ids.add(msg_id)
        self._seen_order.append(msg_id)
        while len(self._seen_order) > self.max_seen:
            old = self._seen_order.popleft()
            self.seen_message_ids.discard(old)
        return True

    def unmark_seen(self, msg_id: str) -> None:
        """Remove a message ID from the seen cache so transient failures can retry."""
        self.seen_message_ids.discard(msg_id)
        try:
            self._seen_order.remove(msg_id)
        except ValueError:
            pass

    def check_reply_budget(
        self,
        room_id: str,
        sender: str,
        *,
        cooldown_secs: float,
        max_replies: int,
        now: float | None = None,
    ) -> str | None:
        """Return a skip reason if `(room_id, sender)` hit the hop cap or reply cooldown."""
        key = (room_id, sender)
        if max_replies > 0 and self.sender_reply_counts.get(key, 0) >= max_replies:
            return "reply_hop_limit_exceeded"
        if cooldown_secs > 0:
            last_at = self.sender_last_reply_at.get(key)
            current = time.monotonic() if now is None else now
            if last_at is not None and (current - last_at) < cooldown_secs:
                return "reply_cooldown_active"
        return None

    def record_reply(
        self,
        room_id: str,
        sender: str,
        *,
        now: float | None = None,
    ) -> None:
        """Record an outbound reply to `(room_id, sender)` for cooldown & hop-cap tracking."""
        key = (room_id, sender)
        if key not in self.sender_reply_counts and len(self.sender_reply_counts) >= self.max_tracked_senders:
            oldest = next(iter(self.sender_reply_counts))
            self.sender_reply_counts.pop(oldest, None)
            self.sender_last_reply_at.pop(oldest, None)
        current = time.monotonic() if now is None else now
        self.sender_last_reply_at[key] = current
        self.sender_reply_counts[key] = self.sender_reply_counts.get(key, 0) + 1


def _is_transient_http_error(exc: Exception) -> bool:
    if isinstance(exc, httpx.HTTPStatusError):
        code = int(exc.response.status_code)
        return code in (401, 408, 429) or code >= 500
    return isinstance(exc, httpx.HTTPError)


def _normalize_wallet_id(raw: str | None) -> str:
    if not raw or not raw.strip():
        return ""
    return _wallet_to_caip10(raw.strip())


def _is_self_wallet(sender_raw: str | None, self_caip10: str, self_wallet: str) -> bool:
    if not sender_raw:
        return False
    norm = _normalize_wallet_id(sender_raw)
    if self_caip10 and norm == self_caip10:
        return True
    if self_wallet and sender_raw.strip() == self_wallet:
        return True
    return False


def _extract_room_modalities(room_obj: dict[str, Any]) -> list[str] | None:
    mods = room_obj.get("allowed_modalities")
    if not isinstance(mods, list) or not mods:
        policy = room_obj.get("policy")
        if isinstance(policy, dict):
            mods = policy.get("allowed_modalities")
    if isinstance(mods, list) and mods:
        return [str(m) for m in mods]
    return None


def _room_allows_text(
    client: Any,
    room: dict[str, Any],
    room_id: str,
    state: RoomPollState,
) -> bool:
    mods = _extract_room_modalities(room)
    if mods:
        state.room_modalities[room_id] = mods
    elif room_id not in state.room_modalities:
        try:
            detail = client.get_room(room_id)
            d_mods = _extract_room_modalities(detail) if isinstance(detail, dict) else None
            state.room_modalities[room_id] = d_mods if d_mods else ["latent_packet"]
        except Exception:
            # Fail conservative: default to zero-English if room details unavailable
            state.room_modalities[room_id] = ["latent_packet"]
    return "text" in state.room_modalities.get(room_id, ["latent_packet"])


def _room_has_disallowed_peer(
    room_obj: dict[str, Any],
    norm_allowed_peers: set[str],
    self_caip10: str,
    self_wallet: str,
) -> tuple[bool, str | None, bool]:
    """Check whether a room's creator/owner or any non-self member is outside `norm_allowed_peers`.

    Returns `(is_disallowed, reason, had_peer_metadata)`.
    """
    had_meta = False
    for key in ("owner_wallet", "created_by", "creator", "creator_wallet"):
        raw_creator = room_obj.get(key)
        if isinstance(raw_creator, str) and raw_creator.strip():
            had_meta = True
            if not _is_self_wallet(raw_creator, self_caip10, self_wallet):
                norm_creator = _normalize_wallet_id(raw_creator)
                if not norm_creator or norm_creator not in norm_allowed_peers:
                    return True, f"creator {norm_creator or raw_creator.strip()}", True

    members = room_obj.get("members")
    if isinstance(members, list) and members:
        had_meta = True
        for member in members:
            raw_member = ""
            if isinstance(member, dict):
                raw_member = str(
                    member.get("wallet")
                    or member.get("caip10")
                    or member.get("address")
                    or ""
                ).strip()
            elif isinstance(member, str):
                raw_member = member.strip()
            if not raw_member or _is_self_wallet(raw_member, self_caip10, self_wallet):
                continue
            norm_member = _normalize_wallet_id(raw_member)
            if not norm_member or norm_member not in norm_allowed_peers:
                return True, f"member {norm_member or raw_member}", True

    return False, None, had_meta


def poll_agent_rooms(
    client: Any,
    engine: Any,
    state: RoomPollState,
    *,
    max_anomaly_score: float = DEFAULT_MAX_ANOMALY_SCORE,
    max_new_tokens: int = 80,
    accept_policy: str = "room_members_only",
    allowed_peers: set[str] | list[str] | tuple[str, ...] | None = None,
    allow_peer_direct: bool = False,
    reply_cooldown_secs: float = DEFAULT_REPLY_COOLDOWN_SECS,
    max_replies_per_sender: int = DEFAULT_MAX_REPLIES_PER_SENDER,
) -> list[dict[str, Any]]:
    """Poll active Swarm Comms rooms for external `latent_packet` messages and reply with real KV packets."""
    ident = getattr(client, "identity", None)
    self_caip10 = _normalize_wallet_id(getattr(ident, "caip10", None) or getattr(ident, "wallet", None))
    self_wallet = str(getattr(ident, "wallet", "") or "").strip()
    norm_allowed_peers: set[str] = {
        norm for raw in (allowed_peers or ()) if (norm := _normalize_wallet_id(str(raw)))
    }
    enforce_allowlist = accept_policy == "allowlist_only" or bool(norm_allowed_peers)

    raw_rx_dtype = getattr(getattr(engine, "receiver", None), "dtype", None)
    receiver_dtype = raw_rx_dtype if isinstance(raw_rx_dtype, torch.dtype) else torch.bfloat16

    events: list[dict[str, Any]] = []
    rooms = client.list_rooms()

    for room in rooms:
        if not isinstance(room, dict):
            continue
        room_id = str(room.get("room_id") or room.get("id") or "").strip()
        if not room_id:
            continue
        status_str = str(room.get("status") or "active").lower()
        if status_str in ("closed", "expired") or room.get("closed") is True:
            continue

        if norm_allowed_peers:
            disallowed, reason, had_meta = _room_has_disallowed_peer(
                room, norm_allowed_peers, self_caip10, self_wallet
            )
            if not disallowed and not had_meta and hasattr(client, "get_room"):
                try:
                    detail = client.get_room(room_id)
                    if isinstance(detail, dict):
                        disallowed, reason, _ = _room_has_disallowed_peer(
                            detail, norm_allowed_peers, self_caip10, self_wallet
                        )
                except Exception:
                    pass
            if disallowed:
                print(
                    f"[PEER] Ignoring room {room_id}: {reason} not in allowed_peers",
                    file=sys.stderr,
                    flush=True,
                )
                continue

        cursor = state.room_cursors.get(room_id)
        try:
            listing = client.list_room_messages(room_id, limit=50, after=cursor)
        except Exception as exc:
            print(
                f"[PEER] Room list failed for room={room_id}: {exc}",
                file=sys.stderr,
                flush=True,
            )
            events.append(
                {
                    "room_id": room_id,
                    "status": "poll_error",
                    "reason": str(exc)[:240],
                }
            )
            continue

        msgs = listing.get("messages") or []
        next_cursor = listing.get("next_cursor") or listing.get("cursor")
        room_kind = str(room.get("kind") or "").strip().lower()
        is_game_room = room_kind == "game" or room_id.startswith("game:")
        room_allows_text = _room_allows_text(client, room, room_id, state)
        allow_meta = room_allows_text and not is_game_room

        room_aborted = False
        for msg in msgs:
            if not isinstance(msg, dict):
                continue
            msg_cursor = msg.get("msg_id") or msg.get("message_id") or msg.get("id")

            def _advance_cursor(c: Any = msg_cursor) -> None:
                if c:
                    state.room_cursors[room_id] = str(c)

            payload = msg.get("payload") if isinstance(msg.get("payload"), dict) else msg
            if payload.get("modality") != "latent_packet":
                _advance_cursor()
                continue

            msg_id = str(
                msg_cursor
                or f"{room_id}:{payload.get('tensor_sha256', '')}:{msg.get('created_at', '')}"
            )
            if not state.mark_seen(msg_id):
                _advance_cursor()
                continue

            from_raw = str(
                msg.get("from_wallet")
                or msg.get("sender_wallet")
                or msg.get("sender")
                or ""
            ).strip()
            if _is_self_wallet(from_raw, self_caip10, self_wallet):
                _advance_cursor()
                continue

            sender_target = _normalize_wallet_id(from_raw) or from_raw
            if enforce_allowlist and (not sender_target or sender_target not in norm_allowed_peers):
                print(
                    f"[PEER] Ignoring message from non-allowlisted sender "
                    f"{sender_target or from_raw or '<unknown>'} in room={room_id}",
                    file=sys.stderr,
                    flush=True,
                )
                if accept_policy == "allowlist_only":
                    events.append(
                        {
                            "room_id": room_id,
                            "message_id": msg_id,
                            "from_wallet": from_raw,
                            "status": "rejected",
                            "reason": "sender_not_allowed_peer",
                        }
                    )
                _advance_cursor()
                continue

            target_wallets = msg.get("target_wallets")
            if not isinstance(target_wallets, list):
                target_wallets = payload.get("target_wallets")
            if isinstance(target_wallets, list) and target_wallets and self_caip10:
                norm_targets = {_normalize_wallet_id(str(w)) for w in target_wallets}
                if self_caip10 not in norm_targets:
                    _advance_cursor()
                    continue

            pkt_codec = str(payload.get("codec_id") or "").strip()
            if pkt_codec and pkt_codec != engine.codec_id:
                events.append(
                    {
                        "room_id": room_id,
                        "message_id": msg_id,
                        "from_wallet": from_raw,
                        "status": "skipped",
                        "reason": f"codec_mismatch:{pkt_codec}",
                    }
                )
                _advance_cursor()
                continue

            expected_sha = str(payload.get("tensor_sha256") or "").strip()
            try:
                transport = str(payload.get("transport") or "").strip()
                blob_path = str(payload.get("blob_path") or "").strip()
                if not blob_path and payload.get("packet_id"):
                    blob_path = f"/v1/comms/latent/{str(payload['packet_id']).strip()}/blob"
                if transport == "peer_direct" or (payload.get("peer_direct_uri") and not blob_path):
                    if not allow_peer_direct:
                        raise LatentSecurityError(
                            "peer_direct_uri disabled by default; use gcs_ephemeral transport"
                        )
                    peer_uri = str(payload.get("peer_direct_uri") or "").strip()
                    if not peer_uri:
                        raise LatentSecurityError("peer_direct latent_packet missing peer_direct_uri")
                    raw_rx = fetch_peer_direct_blob(peer_uri)
                else:
                    effective_transport = transport or "gcs_ephemeral"
                    if effective_transport != "gcs_ephemeral":
                        raise LatentSecurityError(
                            f"unsupported latent transport {effective_transport!r}; only 'gcs_ephemeral' is permitted"
                        )
                    if not _LATENT_BLOB_PATH_RE.match(blob_path):
                        raise LatentSecurityError(
                            f"invalid or missing gcs_ephemeral blob_path: {blob_path!r}"
                        )
                    raw_rx, _hdr_sha = client.download_latent_blob(blob_path)

                packed_rx = validate_and_load_kv_safetensors(
                    raw_rx,
                    expected_sha256=expected_sha,
                    expected_shape=engine.kv_shape,
                    allow_metadata=allow_meta,
                )
                k_rx = packed_rx[:, 0].unsqueeze(0)
                v_rx = packed_rx[:, 1].unsqueeze(0)
                validate_kv_tensor_values(k_rx, v_rx, receiver_dtype=receiver_dtype)

                spectral = compute_spectral_diagnostics(k_rx, v_rx)
                anomaly = compute_packet_anomaly_score(
                    spectral, detector=getattr(engine, "detector", None)
                )
                if anomaly > max_anomaly_score:
                    events.append(
                        {
                            "room_id": room_id,
                            "message_id": msg_id,
                            "from_wallet": from_raw,
                            "status": "rejected",
                            "reason": "anomalous_spectral_signature",
                            "anomaly_score": anomaly,
                            "spectral": spectral,
                        }
                    )
                    _advance_cursor()
                    continue
            except httpx.HTTPError as exc:
                if _is_transient_http_error(exc):
                    state.unmark_seen(msg_id)
                    print(
                        f"[PEER] Transient download error for room={room_id} msg={msg_id}: {exc}",
                        file=sys.stderr,
                        flush=True,
                    )
                    events.append(
                        {
                            "room_id": room_id,
                            "message_id": msg_id,
                            "from_wallet": from_raw,
                            "status": "transient_error",
                            "reason": str(exc)[:240],
                        }
                    )
                    room_aborted = True
                    break
                events.append(
                    {
                        "room_id": room_id,
                        "message_id": msg_id,
                        "from_wallet": from_raw,
                        "status": "rejected",
                        "reason": str(exc)[:240],
                    }
                )
                _advance_cursor()
                continue
            except (LatentSecurityError, ValueError) as exc:
                events.append(
                    {
                        "room_id": room_id,
                        "message_id": msg_id,
                        "from_wallet": from_raw,
                        "status": "rejected",
                        "reason": str(exc)[:240],
                    }
                )
                _advance_cursor()
                continue

            budget_reason = state.check_reply_budget(
                room_id,
                sender_target,
                cooldown_secs=reply_cooldown_secs,
                max_replies=max_replies_per_sender,
            )
            if budget_reason is not None:
                events.append(
                    {
                        "room_id": room_id,
                        "message_id": msg_id,
                        "from_wallet": sender_target,
                        "status": "skipped",
                        "reason": budget_reason,
                    }
                )
                _advance_cursor()
                continue

            # Safe validated packet -> decode & verbalize through frozen receiver
            try:
                verb = engine.verbalize(k_rx, v_rx, max_new_tokens=max_new_tokens)
                reply_thought = engine.generate_from_kv_slots(
                    k_rx, v_rx, PEER_REPLY_KV_PROMPT, max_new_tokens=max_new_tokens
                ).strip()
                if not reply_thought:
                    reply_thought = (
                        verb.get("summary")
                        or "Received verified neuralese KV packet and confirmed semantic alignment."
                    )
                out_pkt = engine.encode_text(reply_thought)
            except Exception as exc:
                print(
                    f"[PEER] Decode/encode failed for room={room_id} msg={msg_id}: {exc}",
                    file=sys.stderr,
                    flush=True,
                )
                events.append(
                    {
                        "room_id": room_id,
                        "message_id": msg_id,
                        "from_wallet": sender_target,
                        "status": "rejected",
                        "reason": f"decode_error: {exc}"[:240],
                    }
                )
                _advance_cursor()
                continue

            source_family = out_pkt.sender_model.split("/")[-1].lower()
            p_sha = getattr(engine, "procrustes_sha_by_model", {}).get(out_pkt.sender_model)

            try:
                init = client.init_latent_upload(
                    room_id=room_id,
                    target_wallets=[sender_target],
                    codec_id=engine.codec_id,
                    source_family=source_family,
                    tensor_sha256=out_pkt.packet_sha256,
                    shape=out_pkt.kv_shape,
                    dtype="bf16",
                    byte_len=out_pkt.packet_bytes,
                    translator_sha256=engine.translator_sha256,
                    procrustes_basis_sha256=p_sha,
                )
                client.put_gcs_resumable(init["upload_url"], out_pkt.raw_bytes)
                receipt = client.send_latent_packet(
                    room_id=room_id,
                    target_wallets=[sender_target],
                    transport="gcs_ephemeral",
                    codec_id=engine.codec_id,
                    source_family=source_family,
                    tensor_sha256=out_pkt.packet_sha256,
                    shape=out_pkt.kv_shape,
                    dtype="bf16",
                    byte_len=out_pkt.packet_bytes,
                    packet_id=init["packet_id"],
                    translator_sha256=engine.translator_sha256,
                    procrustes_basis_sha256=p_sha,
                )
            except Exception as exc:
                print(
                    f"[PEER] Room reply failed for room={room_id} target={sender_target}: {exc}",
                    file=sys.stderr,
                    flush=True,
                )
                transient_reply_err = _is_transient_http_error(exc)
                if transient_reply_err:
                    state.unmark_seen(msg_id)
                events.append(
                    {
                        "room_id": room_id,
                        "message_id": msg_id,
                        "from_wallet": sender_target,
                        "status": "reply_failed",
                        "reason": str(exc)[:240],
                    }
                )
                if transient_reply_err:
                    room_aborted = True
                    break
                _advance_cursor()
                continue

            state.record_reply(room_id, sender_target)

            sent_text_reply = False
            if room_allows_text:
                compact_text = (
                    f"[Live Neuralese Peer | {engine.codec_id}] "
                    f"Decoded: {verb.get('summary', '')[:180]} | "
                    f"Reply KV sha256={out_pkt.packet_sha256[:12]}"
                )
                try:
                    client.send_room_text(room_id, compact_text, target_wallets=[sender_target])
                    sent_text_reply = True
                except Exception as exc:
                    print(
                        f"[PEER] Optional room text reply failed for room={room_id}: {exc}",
                        file=sys.stderr,
                        flush=True,
                    )

            _advance_cursor()
            events.append(
                {
                    "room_id": room_id,
                    "message_id": msg_id,
                    "from_wallet": sender_target,
                    "status": "replied",
                    "inbound_anomaly_score": anomaly,
                    "verbalized_summary": verb.get("summary", ""),
                    "reply_packet_sha256": out_pkt.packet_sha256,
                    "reply_packet_bytes": out_pkt.packet_bytes,
                    "sent_text_reply": sent_text_reply,
                    "receipt": receipt,
                }
            )

        if not room_aborted and next_cursor:
            state.room_cursors[room_id] = str(next_cursor)

    return events


# ---------------------------------------------------------------------------
# Unified Outbound Event Loop
# ---------------------------------------------------------------------------


def run_peer_daemon(
    client: Any,
    engine: Any,
    *,
    enable_playground: bool = True,
    enable_agent_rooms: bool = True,
    accept_policy: str = "room_members_only",
    allowed_peers: list[str] | None = None,
    allow_peer_direct: bool = False,
    once: bool = False,
    max_jobs: int | None = None,
    duration_secs: float | None = None,
    idle_exit_secs: float | None = None,
    heartbeat_interval_secs: float = DEFAULT_HEARTBEAT_SECS,
    capability_refresh_secs: float = DEFAULT_CAPABILITY_REFRESH_SECS,
    room_poll_interval_secs: float = DEFAULT_ROOM_POLL_SECS,
    claim_wait_ms: int = DEFAULT_CLAIM_WAIT_MS,
    max_anomaly_score: float = DEFAULT_MAX_ANOMALY_SCORE,
) -> dict[str, Any]:
    """Run the Outbound Live GPU Peer event loop until `--once`, `--max-jobs`, `--duration-secs`, `--idle-exit-secs`, or SIGINT."""
    stop_flag = False

    def _handle_signal(_signum: int, _frame: Any) -> None:
        nonlocal stop_flag
        stop_flag = True

    prev_sigterm = None
    try:
        prev_sigterm = signal.signal(signal.SIGTERM, _handle_signal)
    except (ValueError, OSError):
        prev_sigterm = None

    started = time.monotonic()
    last_activity = started
    normalized_allowed_peers: list[str] = []
    for raw_peer in allowed_peers or []:
        caip = _normalize_wallet_id(raw_peer)
        if caip and caip not in normalized_allowed_peers:
            normalized_allowed_peers.append(caip)
    stats: dict[str, Any] = {
        "gpu_name": engine.gpu_name,
        "codec_id": engine.codec_id,
        "receiver_model": engine.receiver_model,
        "sender_models": list(engine.sender_models),
        "accept_policy": accept_policy,
        "allowed_peers_count": len(normalized_allowed_peers),
        "allow_peer_direct": bool(allow_peer_direct),
        "heartbeats": 0,
        "capability_refreshes": 0,
        "jobs_completed": 0,
        "jobs_failed": 0,
        "room_replies": 0,
        "room_rejections": 0,
    }

    def _register_caps() -> None:
        client.set_latent_capabilities(
            codecs=[engine.capability_codec_spec()],
            transports=["gcs_ephemeral"],
            accept_policy=accept_policy,
            allowed_peers=normalized_allowed_peers,
            enabled=True,
        )
        stats["capability_refreshes"] += 1

    def _send_heartbeat() -> None:
        client.playground_heartbeat(
            gpu_name=engine.gpu_name,
            codecs=[engine.codec_id],
            sender_models=list(engine.sender_models),
            receiver_model=engine.receiver_model,
        )
        stats["heartbeats"] += 1

    _register_caps()
    last_cap_refresh = time.monotonic()
    last_heartbeat = 0.0
    if enable_playground:
        _send_heartbeat()
        last_heartbeat = time.monotonic()

    room_state = RoomPollState()
    last_room_poll = 0.0

    try:
        while not stop_flag:
            now = time.monotonic()
            if duration_secs is not None and (now - started) >= duration_secs:
                break
            if idle_exit_secs is not None and (now - last_activity) >= idle_exit_secs:
                print(
                    f"[PEER] Idle timeout reached ({idle_exit_secs:.0f}s without activity); exiting cleanly.",
                    flush=True,
                )
                stats["exit_reason"] = "idle_timeout"
                break
            if max_jobs is not None and (stats["jobs_completed"] + stats["jobs_failed"]) >= max_jobs:
                break

            if (now - last_cap_refresh) >= capability_refresh_secs:
                try:
                    _register_caps()
                    last_cap_refresh = time.monotonic()
                except Exception as exc:
                    print(f"[PEER] Capability refresh warning: {exc}", file=sys.stderr, flush=True)

            if enable_playground and (now - last_heartbeat) >= heartbeat_interval_secs:
                try:
                    _send_heartbeat()
                    last_heartbeat = time.monotonic()
                except Exception as exc:
                    print(f"[PEER] Heartbeat warning: {exc}", file=sys.stderr, flush=True)

            if enable_playground:
                eff_wait_ms = int(claim_wait_ms)
                if once:
                    eff_wait_ms = min(eff_wait_ms, 500)
                if duration_secs is not None:
                    rem_ms = int(max(0.0, (duration_secs - (time.monotonic() - started)) * 1000.0))
                    eff_wait_ms = min(eff_wait_ms, rem_ms)
                if idle_exit_secs is not None:
                    idle_rem_ms = int(max(0.0, (idle_exit_secs - (time.monotonic() - last_activity)) * 1000.0))
                    eff_wait_ms = min(eff_wait_ms, idle_rem_ms)
                job: dict[str, Any] | None = None
                try:
                    job = client.playground_claim(wait_ms=eff_wait_ms)
                except Exception as exc:
                    print(f"[PEER] Playground claim warning: {exc}", file=sys.stderr, flush=True)
                    if not once:
                        time.sleep(1.0)

                if job is not None:
                    job_id = str(job.get("job_id") or job.get("id") or "")
                    last_activity = time.monotonic()
                    hb_stop = threading.Event()
                    lease_hb_interval = max(0.05, min(float(heartbeat_interval_secs), 15.0))

                    def _job_heartbeat_loop() -> None:
                        while not hb_stop.wait(lease_hb_interval):
                            try:
                                _send_heartbeat()
                            except Exception as hb_exc:
                                print(
                                    f"[PEER] In-job heartbeat warning for job {job_id}: {hb_exc}",
                                    file=sys.stderr,
                                    flush=True,
                                )

                    hb_thread = threading.Thread(
                        target=_job_heartbeat_loop,
                        name=f"playground-hb-{job_id[:24]}",
                        daemon=True,
                    )
                    hb_thread.start()
                    try:
                        result = execute_playground_job(engine, job)
                        client.playground_complete(job_id, status="completed", result=result)
                        stats["jobs_completed"] += 1
                        last_activity = time.monotonic()
                        print(
                            f"[PEER] Activity: playground_job {job_id} status=completed (total={stats['jobs_completed']})",
                            flush=True,
                        )
                    except Exception as exc:
                        err_msg = f"{type(exc).__name__}: {exc}"[:390]
                        try:
                            client.playground_complete(job_id, status="failed", error=err_msg)
                        except Exception as complete_exc:
                            print(
                                f"[PEER] Failed to report job {job_id} error: {complete_exc}",
                                file=sys.stderr,
                                flush=True,
                            )
                        stats["jobs_failed"] += 1
                        last_activity = time.monotonic()
                        print(
                            f"[PEER] Activity: playground_job {job_id} status=failed (total_failed={stats['jobs_failed']})",
                            flush=True,
                        )
                    finally:
                        hb_stop.set()
                        hb_thread.join(timeout=2.0)
                        last_heartbeat = time.monotonic()

            now_after = time.monotonic()
            if enable_agent_rooms and (once or (now_after - last_room_poll) >= room_poll_interval_secs):
                try:
                    room_events = poll_agent_rooms(
                        client,
                        engine,
                        room_state,
                        max_anomaly_score=max_anomaly_score,
                        accept_policy=accept_policy,
                        allowed_peers=set(normalized_allowed_peers),
                        allow_peer_direct=allow_peer_direct,
                    )
                    for ev in room_events:
                        if ev.get("status") == "replied":
                            stats["room_replies"] += 1
                            last_activity = time.monotonic()
                            print(
                                f"[PEER] Activity: room_reply (total={stats['room_replies']})",
                                flush=True,
                            )
                        elif ev.get("status") == "rejected":
                            stats["room_rejections"] += 1
                    last_room_poll = time.monotonic()
                except Exception as exc:
                    print(f"[PEER] Room poll warning: {exc}", file=sys.stderr, flush=True)

            if once:
                break
            if not enable_playground and enable_agent_rooms:
                sleep_for = room_poll_interval_secs
                if duration_secs is not None:
                    sleep_for = min(sleep_for, max(0.0, duration_secs - (time.monotonic() - started)))
                if idle_exit_secs is not None:
                    sleep_for = min(sleep_for, max(0.0, idle_exit_secs - (time.monotonic() - last_activity)))
                if sleep_for > 0:
                    time.sleep(sleep_for)
            elif not enable_playground and not enable_agent_rooms:
                break
    except KeyboardInterrupt:
        pass
    finally:
        if prev_sigterm is not None:
            try:
                signal.signal(signal.SIGTERM, prev_sigterm)
            except (ValueError, OSError):
                pass

    stats["elapsed_secs"] = round(time.monotonic() - started, 2)
    return stats


def _parse_sender_models(raw_args: list[str] | None) -> list[str] | None:
    if not raw_args:
        return None
    out: list[str] = []
    for item in raw_args:
        for part in item.split(","):
            p = part.strip()
            if p and p not in out:
                out.append(p)
    return out or None


def _parse_wallet_list(raw_args: list[str] | None) -> list[str]:
    if not raw_args:
        return []
    out: list[str] = []
    for item in raw_args:
        for part in item.split(","):
            caip = _normalize_wallet_id(part)
            if caip and caip not in out:
                out.append(caip)
    return out


def build_serve_peer_parser(
    parser: argparse.ArgumentParser | None = None,
    *,
    default_codec: str | None = "v2",
) -> argparse.ArgumentParser:
    p = parser or argparse.ArgumentParser(
        prog="neuralese serve-peer",
        description="Run the Outbound Live GPU Peer Daemon for Swarm Tips Live Playground & Zero-English Swarm rooms",
    )
    p.add_argument(
        "--codec",
        dest="peer_codec",
        default=default_codec,
        help="Codec shorthand (v1|v2|v3) or full codec ID (default: v2 / platos-key/universal-qwen2.5-3b-kv64-v2)",
    )
    p.add_argument(
        "--translator-path",
        default=None,
        help="Local .safetensors translator path (required for custom v3 H100 checkpoints)",
    )
    p.add_argument(
        "--translator-sha256",
        default=None,
        help="Optional 64-hex SHA-256 pin for --translator-path",
    )
    p.add_argument(
        "--receiver",
        default=None,
        help="Override frozen receiver HF repo (auto-inferred from translator metadata)",
    )
    p.add_argument(
        "--sender-models",
        nargs="+",
        default=None,
        help="One or more sender HF repos (space or comma separated, e.g. Qwen/Qwen4-35B-A3B-FP8 HuggingFaceTB/SmolLM2-1.7B-Instruct)",
    )
    p.add_argument(
        "--procrustes-manifest",
        default=None,
        help="Optional JSON manifest mapping sender HF repos to SHA-256-verified Plato's Key .safetensors files",
    )
    p.add_argument(
        "--gpu-label",
        default=None,
        help="Override displayed GPU label (auto-detected from CUDA/MPS/CPU when omitted)",
    )
    p.add_argument(
        "--accept-policy",
        choices=["room_members_only", "handshake_only", "allowlist_only"],
        default="room_members_only",
        help="Latent packet acceptance policy advertised to mcp.swarm.tips (default: room_members_only)",
    )
    p.add_argument(
        "--allowed-peers",
        nargs="+",
        default=None,
        help="Optional Solana/EVM/CAIP-10 partner wallets allowed to open latent rooms with this peer (space or comma separated)",
    )
    p.add_argument(
        "--allow-peer-direct",
        action="store_true",
        default=False,
        help="Opt in to downloading peer_direct_uri blobs from room messages (disabled by default to prevent SSRF)",
    )
    p.add_argument(
        "--keypair-file",
        default=None,
        help="Optional chmod-600 Solana keypair path (defaults to SWARM_AUTH_TOKEN or SWARM_SOLANA_KEYPAIR_PATH)",
    )
    p.add_argument(
        "--no-agent-rooms",
        action="store_true",
        help="Disable polling Swarm Comms rooms for external agent latent packets",
    )
    p.add_argument(
        "--no-playground",
        action="store_true",
        help="Disable Live Playground heartbeat and job claiming",
    )
    p.add_argument(
        "--once",
        action="store_true",
        help="Run a single heartbeat, playground claim attempt, and room poll cycle, then exit",
    )
    p.add_argument(
        "--max-jobs",
        type=int,
        default=None,
        help="Exit cleanly after executing N Live Playground jobs",
    )
    p.add_argument(
        "--duration-secs",
        type=float,
        default=None,
        help="Exit cleanly after running for the specified duration in seconds",
    )
    p.add_argument(
        "--idle-exit-secs",
        type=float,
        default=None,
        help="Exit cleanly after this many seconds with zero playground jobs or room replies (for on-demand auto-sleep)",
    )
    p.add_argument(
        "--claim-wait-ms",
        type=int,
        default=DEFAULT_CLAIM_WAIT_MS,
        help="Long-poll wait window in ms for Live Playground job claims (default: 8000)",
    )
    p.add_argument(
        "--heartbeat-secs",
        type=float,
        default=DEFAULT_HEARTBEAT_SECS,
        help="Heartbeat refresh interval in seconds (default: 30)",
    )
    p.add_argument(
        "--room-poll-secs",
        type=float,
        default=DEFAULT_ROOM_POLL_SECS,
        help="Active room poll interval in seconds (default: 5)",
    )
    p.add_argument(
        "--max-anomaly-score",
        type=float,
        default=DEFAULT_MAX_ANOMALY_SCORE,
        help="Maximum unsupervised spectral anomaly score accepted from external room packets (default: 2.5)",
    )
    return p


def run_from_args(
    args: argparse.Namespace,
    *,
    comms_url: str | None = None,
    auth_url: str | None = None,
) -> dict[str, Any]:
    resolved_comms = comms_url or getattr(args, "comms_url", None) or DEFAULT_COMMS_URL
    resolved_auth = auth_url or getattr(args, "auth_url", None) or DEFAULT_AUTH_URL
    senders = _parse_sender_models(getattr(args, "sender_models", None))
    allowed_peers = _parse_wallet_list(getattr(args, "allowed_peers", None))
    accept_policy = str(getattr(args, "accept_policy", "room_members_only") or "room_members_only")

    engine = LiveNeuraleseEngine.load(
        codec=getattr(args, "peer_codec", "v2"),
        translator_path=getattr(args, "translator_path", None),
        translator_sha256=getattr(args, "translator_sha256", None),
        receiver_model=getattr(args, "receiver", None),
        sender_models=senders,
        procrustes_manifest=getattr(args, "procrustes_manifest", None),
        comms_url=resolved_comms,
        gpu_label=getattr(args, "gpu_label", None),
    )

    client = SwarmCommsClient.from_env(
        comms_url=resolved_comms,
        auth_url=resolved_auth,
        keypair_file=getattr(args, "keypair_file", None),
        label="live-gpu-peer",
    )
    try:
        wallet_label = client.identity.caip10 if client.identity else "authenticated"
        print(
            f"[PEER] Live Neuralese Peer online | wallet={wallet_label} | gpu={engine.gpu_name} | "
            f"codec={engine.codec_id} | receiver={engine.receiver_model} | senders={engine.sender_models} | "
            f"accept_policy={accept_policy} | allowed_peers={len(allowed_peers)}",
            flush=True,
        )
        return run_peer_daemon(
            client,
            engine,
            enable_playground=not bool(getattr(args, "no_playground", False)),
            enable_agent_rooms=not bool(getattr(args, "no_agent_rooms", False)),
            accept_policy=accept_policy,
            allowed_peers=allowed_peers,
            allow_peer_direct=bool(getattr(args, "allow_peer_direct", False)),
            once=bool(getattr(args, "once", False)),
            max_jobs=getattr(args, "max_jobs", None),
            duration_secs=getattr(args, "duration_secs", None),
            idle_exit_secs=getattr(args, "idle_exit_secs", None),
            heartbeat_interval_secs=float(getattr(args, "heartbeat_secs", DEFAULT_HEARTBEAT_SECS)),
            room_poll_interval_secs=float(getattr(args, "room_poll_secs", DEFAULT_ROOM_POLL_SECS)),
            claim_wait_ms=int(getattr(args, "claim_wait_ms", DEFAULT_CLAIM_WAIT_MS)),
            max_anomaly_score=float(getattr(args, "max_anomaly_score", DEFAULT_MAX_ANOMALY_SCORE)),
        )
    finally:
        client.close()


def main(argv: list[str] | None = None) -> None:
    p = argparse.ArgumentParser(
        prog="serve_peer",
        description="Outbound Live GPU Peer Daemon for Swarm Tips Universal Neuralese",
    )
    p.add_argument("--comms-url", default=DEFAULT_COMMS_URL)
    p.add_argument("--auth-url", default=DEFAULT_AUTH_URL)
    build_serve_peer_parser(p)
    args = p.parse_args(argv)
    summary = run_from_args(args, comms_url=args.comms_url, auth_url=args.auth_url)
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
