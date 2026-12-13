"""Zero-dependency Swarm Comms safetensors wire-contract loader and validator.

Reads `policies/swarm-comms-contract.json` (single source of truth shared with
`crates/swarm-comms` and `sdk/client`) and enforces fail-closed header validation
without importing PyTorch so CI can run `<1s` cross-language parity checks on
every PR without downloading 3 GB GPU wheels.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

_CONTRACT_PATH = Path(__file__).resolve().parents[2] / "policies" / "swarm-comms-contract.json"

_FALLBACK_CONTRACT: dict[str, Any] = {
    "version": 1,
    "allowed_api_dtypes": ["bf16", "fp16", "f16", "f32"],
    "allowed_safetensors_dtypes": ["BF16", "F16", "F32"],
    "dtype_byte_widths": {"BF16": 2, "F16": 2, "F32": 4},
    "allowed_layouts": ["kv"],
    "min_latent_packet_bytes": 64,
    "max_latent_packet_bytes": 4 * 1024 * 1024,
    "safetensors_header_prefix_bytes": 65_536,
    "max_safetensors_header_bytes": 65_528,
    "max_safetensors_metadata_keys": 8,
    "max_safetensors_metadata_bytes": 256,
    "max_safetensors_header_padding_bytes": 64,
    "max_safetensors_header_padding_strict_bytes": 8,
    "max_kv_slots": 256,
    "default_max_layer_l2_norm": 25_000.0,
}


def load_wire_contract() -> dict[str, Any]:
    if _CONTRACT_PATH.is_file():
        return json.loads(_CONTRACT_PATH.read_text(encoding="utf-8"))
    return dict(_FALLBACK_CONTRACT)


WIRE_CONTRACT: dict[str, Any] = load_wire_contract()

MIN_LATENT_PACKET_BYTES: int = int(WIRE_CONTRACT["min_latent_packet_bytes"])
MAX_LATENT_PACKET_BYTES: int = int(WIRE_CONTRACT["max_latent_packet_bytes"])
DEFAULT_MAX_LAYER_L2_NORM: float = float(WIRE_CONTRACT["default_max_layer_l2_norm"])
ALLOWED_WIRE_SAFETENSORS_DTYPES: frozenset[str] = frozenset(
    WIRE_CONTRACT["allowed_safetensors_dtypes"]
)
DTYPE_BYTE_WIDTHS: dict[str, int] = {
    str(k): int(v) for k, v in WIRE_CONTRACT["dtype_byte_widths"].items()
}
ALLOWED_LAYOUTS: frozenset[str] = frozenset(WIRE_CONTRACT["allowed_layouts"])
MAX_SAFETENSORS_HEADER_BYTES: int = int(WIRE_CONTRACT["max_safetensors_header_bytes"])
MAX_SAFETENSORS_METADATA_KEYS: int = int(WIRE_CONTRACT["max_safetensors_metadata_keys"])
MAX_SAFETENSORS_METADATA_BYTES: int = int(WIRE_CONTRACT["max_safetensors_metadata_bytes"])
MAX_SAFETENSORS_HEADER_PADDING_BYTES: int = int(
    WIRE_CONTRACT["max_safetensors_header_padding_bytes"]
)
MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES: int = int(
    WIRE_CONTRACT["max_safetensors_header_padding_strict_bytes"]
)
MAX_KV_SLOTS: int = int(WIRE_CONTRACT["max_kv_slots"])


MAX_SHAPE_RANK: int = 8


class LatentSecurityError(ValueError):
    """Raised when an untrusted latent packet violates integrity or norm bounds."""


def _reject_duplicate_json_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    out: dict[str, Any] = {}
    for k, v in pairs:
        if k in out:
            raise LatentSecurityError(f"rejected safetensors header with duplicate JSON key {k!r}")
        out[k] = v
    return out


def validate_kv_safetensors_header(
    raw_bytes: bytes, *, allow_metadata: bool = True
) -> dict[str, Any]:
    """Fail-closed raw header audit mirroring `crates/swarm-comms/src/safetensors.rs`."""
    if len(raw_bytes) < MIN_LATENT_PACKET_BYTES or len(raw_bytes) > MAX_LATENT_PACKET_BYTES:
        raise LatentSecurityError(
            f"safetensors payload length ({len(raw_bytes)} B) outside {MIN_LATENT_PACKET_BYTES}..={MAX_LATENT_PACKET_BYTES}"
        )
    header_len = int.from_bytes(raw_bytes[:8], "little")
    if header_len < 2 or header_len > MAX_SAFETENSORS_HEADER_BYTES:
        raise LatentSecurityError(
            f"safetensors header_len ({header_len} B) outside 2..={MAX_SAFETENSORS_HEADER_BYTES}"
        )
    header_end = 8 + header_len
    if header_end >= len(raw_bytes):
        raise LatentSecurityError(
            f"safetensors header_end ({header_end} B) >= payload length ({len(raw_bytes)} B)"
        )
    try:
        header_str = raw_bytes[8:header_end].decode("utf-8")
        header_obj = json.loads(header_str, object_pairs_hook=_reject_duplicate_json_keys)
    except LatentSecurityError:
        raise
    except Exception as exc:
        raise LatentSecurityError(f"invalid safetensors header JSON: {exc}") from exc

    if not isinstance(header_obj, dict):
        raise LatentSecurityError("safetensors header JSON must be an object")

    compact_len = len(
        json.dumps(header_obj, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    )
    max_padding = (
        MAX_SAFETENSORS_HEADER_PADDING_BYTES
        if allow_metadata
        else MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES
    )
    if header_len > compact_len + max_padding:
        raise LatentSecurityError(
            f"safetensors header_len ({header_len} B) exceeds compact JSON "
            f"({compact_len} B + {max_padding} B padding allowance)"
        )

    data_len = len(raw_bytes) - header_end
    for key, val in header_obj.items():
        if key == "__metadata__":
            if not allow_metadata:
                raise LatentSecurityError("safetensors __metadata__ is forbidden in this mode")
            if not isinstance(val, dict):
                raise LatentSecurityError("safetensors __metadata__ must be a flat string map")
            if len(val) > MAX_SAFETENSORS_METADATA_KEYS:
                raise LatentSecurityError(
                    f"safetensors __metadata__ has {len(val)} keys (max {MAX_SAFETENSORS_METADATA_KEYS})"
                )
            for mk, mv in val.items():
                if not isinstance(mv, str):
                    raise LatentSecurityError(
                        f"safetensors __metadata__ value for {mk!r} must be a string"
                    )
            meta_bytes = len(
                json.dumps(val, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
            )
            if meta_bytes > MAX_SAFETENSORS_METADATA_BYTES:
                raise LatentSecurityError(
                    f"safetensors __metadata__ ({meta_bytes} B) exceeds {MAX_SAFETENSORS_METADATA_BYTES} B cap"
                )
            continue
        if key not in ALLOWED_LAYOUTS:
            raise LatentSecurityError(
                f"unexpected safetensors tensor key {key!r}; expected packed 'kv'"
            )
        if not isinstance(val, dict):
            raise LatentSecurityError("safetensors 'kv' descriptor must be a JSON object")
        extra_fields = sorted(set(val.keys()) - {"dtype", "shape", "data_offsets"})
        if extra_fields:
            raise LatentSecurityError(
                f"safetensors 'kv' descriptor contains forbidden extra fields {extra_fields}"
            )
        st_dtype = val.get("dtype")
        if not isinstance(st_dtype, str) or st_dtype not in ALLOWED_WIRE_SAFETENSORS_DTYPES:
            raise LatentSecurityError(
                f"unsupported safetensors wire dtype {st_dtype!r}; allowed={sorted(ALLOWED_WIRE_SAFETENSORS_DTYPES)}"
            )
        shape = val.get("shape")
        if (
            not isinstance(shape, list)
            or not (1 <= len(shape) <= MAX_SHAPE_RANK)
            or not all(isinstance(d, int) and not isinstance(d, bool) and d > 0 for d in shape)
        ):
            raise LatentSecurityError(
                f"invalid safetensors 'kv' shape {shape!r} (expected rank 1..={MAX_SHAPE_RANK})"
            )
        offsets = val.get("data_offsets")
        if (
            not isinstance(offsets, list)
            or len(offsets) != 2
            or not all(isinstance(o, int) and not isinstance(o, bool) for o in offsets)
        ):
            raise LatentSecurityError(f"invalid safetensors 'kv' data_offsets {offsets!r}")
        start, end = offsets
        elems = 1
        byte_width = DTYPE_BYTE_WIDTHS[st_dtype]
        for d in shape:
            elems *= d
            if elems * byte_width > MAX_LATENT_PACKET_BYTES:
                raise LatentSecurityError(
                    f"safetensors 'kv' shape {shape!r} exceeds max packet byte cap ({MAX_LATENT_PACKET_BYTES} B)"
                )
        expected_span = elems * byte_width
        if start != 0 or end != expected_span or end != data_len:
            raise LatentSecurityError(
                f"safetensors 'kv' data_offsets [{start}, {end}) mismatch expected span {expected_span} B / data {data_len} B"
            )

    if "kv" not in header_obj:
        raise LatentSecurityError("safetensors header missing required 'kv' tensor")
    return header_obj
