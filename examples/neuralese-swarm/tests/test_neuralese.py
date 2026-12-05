"""Unit tests for Universal Neuralese `.safetensors` guardrails, rectangular Procrustes, and stats."""

from __future__ import annotations

from pathlib import Path

import pytest
import torch

from eval_neuralese_matrix import mcnemar_exact_p, strip_python_identifiers, wilson_ci95
from models import UniversalNeuraleseTranslator, file_sha256
from platos_key import (
    LayerGeometryReport,
    PlatosKeyArtifact,
    apply_procrustes_map,
    compute_linear_cka,
    compute_token_retrieval,
    load_procrustes_safetensors,
    save_procrustes_safetensors,
    solve_generalized_procrustes_from_stats,
)
from protocol import (
    LatentSecurityError,
    encode_kv_safetensors,
    validate_and_load_kv_safetensors,
)


@pytest.mark.parametrize("d_src,d_tgt", [(64, 64), (48, 64), (96, 64)])
def test_generalized_procrustes_square_and_rectangular(d_src: int, d_tgt: int) -> None:
    torch.manual_seed(7)
    n = 1600
    a = torch.randn(n, d_src)
    # Create a known semi-orthogonal ground-truth linear map
    q_full, _ = torch.linalg.qr(torch.randn(max(d_src, d_tgt), max(d_src, d_tgt)))
    r_true = q_full[:d_src, :d_tgt]
    b = 1.7 * (a @ r_true) + torch.randn(1, d_tgt) * 0.5 + 0.01 * torch.randn(n, d_tgt)

    pmap = solve_generalized_procrustes_from_stats(
        sum_a=a.double().sum(dim=0),
        sum_sq_a=(a.double() * a.double()).sum(),
        sum_b=b.double().sum(dim=0),
        cross_ab=(a.T @ b).double(),
        n_pairs=n,
    )
    assert pmap["R"].shape == (d_src, d_tgt)
    assert float(pmap["orth_err"].item()) < 1e-4
    assert abs(float(pmap["scale"].item()) - 1.7) < 0.15

    pred = apply_procrustes_map(a, pmap)
    cos = torch.nn.functional.cosine_similarity(
        pred - pmap["mu_tgt"], b - pmap["mu_tgt"], dim=-1
    ).mean().item()
    if d_src >= d_tgt:
        assert cos > 0.98
    else:
        assert cos > 0.85

    cka = compute_linear_cka(pred - pmap["mu_tgt"], b - pmap["mu_tgt"])
    r1, r5 = compute_token_retrieval(pred - pmap["mu_tgt"], b - pmap["mu_tgt"], pool_size=128)
    assert cka > 0.85
    assert r5 >= r1 > 0.80


def test_procrustes_safetensors_roundtrip_and_sha_tamper(tmp_path: Path) -> None:
    pmap = {
        "mu_src": torch.randn(32),
        "mu_tgt": torch.randn(48),
        "R": torch.randn(32, 48),
        "scale": torch.tensor(1.25),
        "orth_err": torch.tensor(1e-5),
    }
    art = PlatosKeyArtifact(
        source_model="test/src",
        anchor_model="test/anchor",
        d_src=32,
        d_tgt=48,
        tap_layers=[4, 8],
        anchor_layers=[11, 15],
        maps=[pmap, pmap],
        geometry=[
            LayerGeometryReport(4, 11, 32, 48, 0.0, 0.75, 1e-5, 0.72, 0.25, 0.50),
            LayerGeometryReport(8, 15, 32, 48, 0.0, 0.74, 1e-5, 0.71, 0.24, 0.49),
        ],
        n_fit_pairs=1000,
        n_val_pairs=200,
        elapsed_secs=1.2,
    )
    out = tmp_path / "proc.safetensors"
    sha = save_procrustes_safetensors(art, out)
    taps, maps, meta = load_procrustes_safetensors(out, expected_sha256=sha)
    assert taps == [4, 8]
    assert len(maps) == 2
    assert meta["d_src"] == 32 and meta["d_tgt"] == 48

    with pytest.raises(ValueError, match="SHA-256 mismatch"):
        load_procrustes_safetensors(out, expected_sha256="0" * 64)


def test_translator_safetensors_roundtrip_and_sha_verification(tmp_path: Path) -> None:
    tr = UniversalNeuraleseTranslator(
        n_tap_layers=2, d_in=32, d_lat=24, n_heads=4, n_blocks=1, n_slots=8, qwen_layers=2, qwen_kv_heads=2, qwen_head_dim=8
    )
    out = tmp_path / "translator.safetensors"
    sha = tr.save_safetensors(out, dtype=torch.bfloat16)
    assert sha == file_sha256(out)

    loaded, meta = UniversalNeuraleseTranslator.from_safetensors(out, device="cpu", expected_sha256=sha)
    assert meta["codec_id"] == "platos-key/smollm2-qwen2.5-kv64-v1"
    h = torch.randn(1, 2, 6, 32)
    mask = torch.ones(1, 6, dtype=torch.long)
    k, v = loaded(h, mask)
    assert list(k.shape) == [1, 2, 2, 8, 8]
    assert list(v.shape) == [1, 2, 2, 8, 8]

    with pytest.raises(ValueError, match="SHA-256 mismatch"):
        UniversalNeuraleseTranslator.from_safetensors(out, device="cpu", expected_sha256="f" * 64)


def test_kv_safetensors_poison_guardrails() -> None:
    clean = torch.randn(4, 2, 2, 8, 16, dtype=torch.bfloat16)
    raw, sha = encode_kv_safetensors(clean)
    loaded = validate_and_load_kv_safetensors(raw, sha, expected_shape=[4, 2, 2, 8, 16])
    assert list(loaded.shape) == [4, 2, 2, 8, 16]

    # Tampered SHA-256
    with pytest.raises(LatentSecurityError, match="SHA-256 mismatch"):
        validate_and_load_kv_safetensors(raw, "a" * 64)

    # NaN poison
    nan_t = clean.clone()
    nan_t[0, 0, 0, 0, 0] = float("nan")
    raw_nan, sha_nan = encode_kv_safetensors(nan_t)
    with pytest.raises(LatentSecurityError, match="NaN or Inf"):
        validate_and_load_kv_safetensors(raw_nan, sha_nan)

    # L2 norm spike poison
    spike = torch.full((4, 2, 2, 8, 16), 5000.0, dtype=torch.float32)
    raw_sp, sha_sp = encode_kv_safetensors(spike)
    with pytest.raises(LatentSecurityError, match="L2 norm"):
        validate_and_load_kv_safetensors(raw_sp, sha_sp)


def test_stats_and_ast_stripper() -> None:
    lo, hi = wilson_ci95(129, 150)
    assert 0.79 < lo < 0.86 < hi < 0.91
    assert mcnemar_exact_p([True] * 20, [True] * 20) == 1.0
    assert mcnemar_exact_p([True] * 15 + [False] * 5, [False] * 15 + [False] * 5) < 0.001

    stripped = strip_python_identifiers('def fib(n):\n    """Compute fib."""\n    return n if n < 2 else fib(n-1)+fib(n-2)')
    assert "fib" not in stripped and "Compute" not in stripped
    assert "def f0(v0):" in stripped
