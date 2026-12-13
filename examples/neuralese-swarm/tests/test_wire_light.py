"""Zero-PyTorch wire-contract parity tests (<1s on standard Python 3).

Runs on routine PRs without installing 3 GB PyTorch wheels so Rust (`crates/swarm-comms`)
and Python (`examples/neuralese-swarm/wire_contract.py`) can never drift on dtypes,
layouts, padding ceilings, duplicate JSON keys, or extra tensor-descriptor fields.
"""

from __future__ import annotations

import json
import random
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REPO_ROOT = Path(__file__).resolve().parents[3]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import wire_contract as wc  # noqa: E402


def _build_raw_packet(header_bytes: bytes, data: bytes) -> bytes:
    return len(header_bytes).to_bytes(8, "little") + header_bytes + data


class WireContractParityTests(unittest.TestCase):
    def test_contract_json_loaded_and_matches_constants(self) -> None:
        contract_path = REPO_ROOT / "policies" / "swarm-comms-contract.json"
        self.assertTrue(contract_path.is_file(), f"missing {contract_path}")
        raw = json.loads(contract_path.read_text(encoding="utf-8"))
        self.assertEqual(set(raw["allowed_safetensors_dtypes"]), set(wc.ALLOWED_WIRE_SAFETENSORS_DTYPES))
        self.assertEqual(set(raw["allowed_layouts"]), set(wc.ALLOWED_LAYOUTS))
        self.assertEqual(raw["max_safetensors_header_bytes"], wc.MAX_SAFETENSORS_HEADER_BYTES)
        self.assertEqual(
            raw["max_safetensors_header_padding_bytes"],
            wc.MAX_SAFETENSORS_HEADER_PADDING_BYTES,
        )
        self.assertEqual(
            raw["max_safetensors_header_padding_strict_bytes"],
            wc.MAX_SAFETENSORS_HEADER_PADDING_STRICT_BYTES,
        )
        self.assertEqual(raw["max_kv_slots"], wc.MAX_KV_SLOTS)

    def test_valid_packed_kv_and_strict_8b_padding_boundary(self) -> None:
        shape = [2, 2, 2, 4, 8]
        nbytes = 2 * 2 * 2 * 4 * 8 * 2
        data = b"\x00" * nbytes
        compact = json.dumps(
            {"kv": {"dtype": "BF16", "shape": shape, "data_offsets": [0, nbytes]}},
            separators=(",", ":"),
        ).encode("utf-8")

        # 7 B HF alignment padding passes both standard and strict modes.
        pkt_7 = _build_raw_packet(compact + b" " * 7, data)
        wc.validate_kv_safetensors_header(pkt_7, allow_metadata=False)
        wc.validate_kv_safetensors_header(pkt_7, allow_metadata=True)

        # 9 B padding fails under allow_metadata=False (strict 8 B cap), passes under True (<= 64 B).
        pkt_9 = _build_raw_packet(compact + b" " * 9, data)
        with self.assertRaises(wc.LatentSecurityError):
            wc.validate_kv_safetensors_header(pkt_9, allow_metadata=False)
        wc.validate_kv_safetensors_header(pkt_9, allow_metadata=True)

        # 65 B padding fails everywhere.
        pkt_65 = _build_raw_packet(compact + b" " * 65, data)
        with self.assertRaises(wc.LatentSecurityError):
            wc.validate_kv_safetensors_header(pkt_65, allow_metadata=True)

    def test_rejects_unimplemented_dtypes_split_layouts_extra_fields_and_dups(self) -> None:
        data = b"\x00" * 128
        # Unimplemented F8_E4M3 / I8 must fail closed.
        for bad_dtype in ("F8_E4M3", "I8", "F64", "U8"):
            hdr = json.dumps(
                {"kv": {"dtype": bad_dtype, "shape": [2, 2, 4, 8], "data_offsets": [0, len(data)]}},
                separators=(",", ":"),
            ).encode("utf-8")
            with self.assertRaises(wc.LatentSecurityError):
                wc.validate_kv_safetensors_header(_build_raw_packet(hdr, data))

        # Split keys+values layout must fail closed.
        split_hdr = json.dumps(
            {
                "keys": {"dtype": "BF16", "shape": [2, 4, 4], "data_offsets": [0, 64]},
                "values": {"dtype": "BF16", "shape": [2, 4, 4], "data_offsets": [64, 128]},
            },
            separators=(",", ":"),
        ).encode("utf-8")
        with self.assertRaises(wc.LatentSecurityError):
            wc.validate_kv_safetensors_header(_build_raw_packet(split_hdr, data))

        # Extra smuggled field inside `kv` descriptor must fail closed.
        extra_hdr = json.dumps(
            {
                "kv": {
                    "dtype": "BF16",
                    "shape": [2, 2, 4, 4],
                    "data_offsets": [0, 128],
                    "smuggled": "hello world",
                }
            },
            separators=(",", ":"),
        ).encode("utf-8")
        with self.assertRaises(wc.LatentSecurityError):
            wc.validate_kv_safetensors_header(_build_raw_packet(extra_hdr, data))

        # Duplicate JSON key must fail closed.
        dup_hdr = (
            b'{"__metadata__":{"a":"1"},"__metadata__":{},'
            b'"kv":{"dtype":"BF16","shape":[2,2,4,4],"data_offsets":[0,128]}}'
        )
        with self.assertRaises(wc.LatentSecurityError):
            wc.validate_kv_safetensors_header(_build_raw_packet(dup_hdr, data))

        # Trailing garbage byte / mismatched data_offsets must fail closed.
        valid_hdr = json.dumps(
            {"kv": {"dtype": "BF16", "shape": [2, 2, 4, 4], "data_offsets": [0, 128]}},
            separators=(",", ":"),
        ).encode("utf-8")
        with self.assertRaises(wc.LatentSecurityError):
            wc.validate_kv_safetensors_header(_build_raw_packet(valid_hdr, data + b"\x00"))

    def test_deterministic_random_fuzz_never_raises_unhandled_exception(self) -> None:
        rng = random.Random(36_2026)
        for _ in range(256):
            raw = rng.randbytes(rng.randint(0, 512))
            for allow_meta in (False, True):
                try:
                    wc.validate_kv_safetensors_header(raw, allow_metadata=allow_meta)
                except wc.LatentSecurityError:
                    pass

    def test_rejects_undersized_packets_and_excessive_shape_rank(self) -> None:
        # MED-18 parity: packets below MIN_LATENT_PACKET_BYTES (64 B) must fail closed
        self.assertEqual(wc.MIN_LATENT_PACKET_BYTES, 64)
        tiny_pkt = _build_raw_packet(b'{"kv":{"dtype":"BF16"}}', b"\x00" * 16)
        self.assertLess(len(tiny_pkt), wc.MIN_LATENT_PACKET_BYTES)
        with self.assertRaisesRegex(wc.LatentSecurityError, "64"):
            wc.validate_kv_safetensors_header(tiny_pkt)

        # MED-18 parity: shape rank > MAX_SHAPE_RANK (8) must fail closed
        rank9_hdr = json.dumps(
            {"kv": {"dtype": "BF16", "shape": [1, 1, 1, 1, 1, 1, 1, 1, 64], "data_offsets": [0, 128]}},
            separators=(",", ":"),
        ).encode("utf-8")
        with self.assertRaises(wc.LatentSecurityError):
            wc.validate_kv_safetensors_header(_build_raw_packet(rank9_hdr, b"\x00" * 128))


if __name__ == "__main__":
    unittest.main()
