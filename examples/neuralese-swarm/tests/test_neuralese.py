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


def test_procrustes_safetensors_roundtrip_and_forged_orth_err_rejection(tmp_path: Path) -> None:
    torch.manual_seed(11)
    q_full, _ = torch.linalg.qr(torch.randn(48, 48))
    r_orth = q_full[:32, :48].clone()
    pmap = {
        "mu_src": torch.randn(32),
        "mu_tgt": torch.randn(48),
        "R": r_orth,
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
    assert all(e < 1e-3 for e in meta["recomputed_orth_errs"])

    with pytest.raises(ValueError, match="SHA-256 mismatch"):
        load_procrustes_safetensors(out, expected_sha256="0" * 64)

    # Forged non-orthogonal R claiming orth_err=0.0 must be rejected via float64 recomputation!
    forged_map = {
        "mu_src": torch.zeros(32),
        "mu_tgt": torch.zeros(48),
        "R": torch.randn(32, 48) * 3.0,
        "scale": torch.tensor(1.0),
        "orth_err": torch.tensor(0.0),
    }
    forged_art = PlatosKeyArtifact(
        source_model="test/forged",
        anchor_model="test/anchor",
        d_src=32,
        d_tgt=48,
        tap_layers=[4],
        anchor_layers=[11],
        maps=[forged_map],
        geometry=[LayerGeometryReport(4, 11, 32, 48, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0)],
        n_fit_pairs=10,
        n_val_pairs=10,
        elapsed_secs=0.1,
    )
    forged_path = tmp_path / "forged.safetensors"
    save_procrustes_safetensors(forged_art, forged_path)
    with pytest.raises(ValueError, match="failed orthogonality check"):
        load_procrustes_safetensors(forged_path)


def test_translator_safetensors_roundtrip_and_oom_metadata_rejection(tmp_path: Path) -> None:
    from safetensors.torch import save_file as st_save_file

    tr = UniversalNeuraleseTranslator(
        n_tap_layers=2,
        d_in=256,
        d_lat=64,
        n_heads=4,
        n_blocks=1,
        n_slots=8,
        qwen_layers=2,
        qwen_kv_heads=2,
        qwen_head_dim=64,
    )
    out = tmp_path / "translator.safetensors"
    sha = tr.save_safetensors(out, dtype=torch.bfloat16)
    assert sha == file_sha256(out)

    loaded, meta = UniversalNeuraleseTranslator.from_safetensors(out, device="cpu", expected_sha256=sha)
    assert meta["codec_id"] == "platos-key/smollm2-qwen2.5-kv64-v1"
    h = torch.randn(1, 2, 6, 256)
    mask = torch.ones(1, 6, dtype=torch.long)
    k, v = loaded(h, mask)
    assert list(k.shape) == [1, 2, 2, 8, 64]
    assert list(v.shape) == [1, 2, 2, 8, 64]

    with pytest.raises(ValueError, match="SHA-256 mismatch"):
        UniversalNeuraleseTranslator.from_safetensors(out, device="cpu", expected_sha256="f" * 64)

    # Forged <1 KB safetensors with OOM-bomb n_slots=99999 must fail closed before allocation!
    bomb_path = tmp_path / "oom_bomb.safetensors"
    st_save_file(
        {"dummy": torch.zeros(1)},
        str(bomb_path),
        metadata={"n_slots": "99999", "d_lat": "768", "n_heads": "12"},
    )
    with pytest.raises(ValueError, match="outside safe bounds"):
        UniversalNeuraleseTranslator.from_safetensors(bomb_path, device="cpu")

    # Issue #36 (hpower2 Break-v1): maxed individually-bounded dims (~6.5 GiB product) must fail BEFORE allocation!
    combo_bomb = tmp_path / "combo_oom_bomb.safetensors"
    st_save_file(
        {"dummy": torch.zeros(1)},
        str(combo_bomb),
        metadata={
            "n_tap_layers": "8",
            "d_in": "8192",
            "d_lat": "2048",
            "n_heads": "32",
            "n_blocks": "8",
            "n_slots": "128",
            "qwen_layers": "64",
            "qwen_kv_heads": "16",
            "qwen_head_dim": "256",
        },
    )
    with pytest.raises(ValueError, match="MAX_TRANSLATOR_PARAMS"):
        UniversalNeuraleseTranslator.from_safetensors(combo_bomb, device="cpu")

    # Valid-budget metadata paired with a tiny 1-tensor dummy file must fail on header inspection BEFORE cls() allocates!
    mismatch_bomb = tmp_path / "mismatch_bomb.safetensors"
    st_save_file(
        {"dummy": torch.zeros(1)},
        str(mismatch_bomb),
        metadata={
            "n_tap_layers": "4",
            "d_in": "2048",
            "d_lat": "768",
            "n_heads": "12",
            "n_blocks": "3",
            "n_slots": "64",
            "qwen_layers": "28",
            "qwen_kv_heads": "2",
            "qwen_head_dim": "128",
        },
    )
    with pytest.raises(ValueError, match="header mismatch before allocation"):
        UniversalNeuraleseTranslator.from_safetensors(mismatch_bomb, device="cpu")


def test_kv_safetensors_and_scoring_numerical_guardrails() -> None:
    from models import validate_kv_tensor_values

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

    # Direct scoring guardrails reject NaN and 1e38 tensors before attention
    ok_k = torch.randn(2, 4, 2, 8, 16, dtype=torch.bfloat16)
    ok_v = torch.randn(2, 4, 2, 8, 16, dtype=torch.bfloat16)
    validate_kv_tensor_values(ok_k, ok_v)

    bad_nan = ok_k.clone()
    bad_nan[1, 0, 0, 0, 0] = float("nan")
    with pytest.raises(ValueError, match="non-finite"):
        validate_kv_tensor_values(bad_nan, ok_v)

    bad_huge = ok_k.clone()
    bad_huge[0, 0, 0, 0, 0] = 1e30
    with pytest.raises(ValueError, match="max abs"):
        validate_kv_tensor_values(bad_huge, ok_v)


def test_protocol_delegated_auth_token_and_keyfile_0600_guard(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    import base64
    import json
    import os
    from protocol import load_agent_from_keyfile, resolve_agent_identity

    # 1. SWARM_AUTH_TOKEN resolves identity without needing any keyfile on disk.
    header = base64.urlsafe_b64encode(b'{"alg":"HS256","typ":"JWT"}').decode().rstrip("=")
    payload = base64.urlsafe_b64encode(
        json.dumps({"wallet": "6ujdxuSnmE3Th8TFP1EdBXEMoAe1uP7Yoqiqx3Y7JpY8", "exp": 9999999999}).encode()
    ).decode().rstrip("=")
    fake_jwt = f"{header}.{payload}.sig"
    monkeypatch.setenv("SWARM_AUTH_TOKEN", fake_jwt)
    ident = resolve_agent_identity(label="worker")
    assert ident.wallet == "6ujdxuSnmE3Th8TFP1EdBXEMoAe1uP7Yoqiqx3Y7JpY8"
    assert ident.caip10 == "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp:6ujdxuSnmE3Th8TFP1EdBXEMoAe1uP7Yoqiqx3Y7JpY8"
    assert ident.jwt == fake_jwt

    # 2. World-readable (0o644) keypair file must be rejected on POSIX.
    if os.name == "posix":
        kp = tmp_path / "loose_key.json"
        kp.write_text(json.dumps([1] * 64), encoding="utf-8")
        os.chmod(kp, 0o644)
        with pytest.raises(LatentSecurityError, match="chmod 600"):
            load_agent_from_keyfile(kp)


def test_stats_and_ast_stripper() -> None:
    lo, hi = wilson_ci95(129, 150)
    assert 0.79 < lo < 0.86 < hi < 0.91
    assert mcnemar_exact_p([True] * 20, [True] * 20) == 1.0
    assert mcnemar_exact_p([True] * 15 + [False] * 5, [False] * 15 + [False] * 5) < 0.001

    stripped = strip_python_identifiers('def fib(n):\n    """Compute fib."""\n    return n if n < 2 else fib(n-1)+fib(n-2)')
    assert "fib" not in stripped and "Compute" not in stripped
    assert "def f0(v0):" in stripped


def test_harvest_live_archive_disjoint_splits_and_minhash_dedup() -> None:
    from harvest_live_archive import (
        DOMAINS,
        bootstrap_ci95,
        build_live_archive_dataset,
        check_minhash_dedup,
    )

    splits = build_live_archive_dataset(fetch_live=False)
    for k in ("train", "dev", "sealed_holdout"):
        assert len(splits[k]) >= 60

    ids = {k: {x.item_id for x in v} for k, v in splits.items()}
    shas = {k: {x.content_sha256 for x in v} for k, v in splits.items()}
    assert ids["train"].isdisjoint(ids["dev"])
    assert ids["train"].isdisjoint(ids["sealed_holdout"])
    assert ids["dev"].isdisjoint(ids["sealed_holdout"])
    assert shas["train"].isdisjoint(shas["sealed_holdout"])
    assert shas["dev"].isdisjoint(shas["sealed_holdout"])

    dev_domains = {x.domain for x in splits["dev"]}
    assert set(DOMAINS).issubset(dev_domains)

    base = "Field Brief #001 — Site: Reykjavik. Program Helios-4 focuses on geothermal storage with $12M budget."
    near_dup = "Field Brief #002 — Site: Reykjavik. Program Helios-4 focuses on geothermal storage with $12M budget."
    distinct = "Lean 4 theorem showing every finite disjoint union cardinality equals the sum of its parts."
    ok_dup, j_dup = check_minhash_dedup(near_dup, [base], threshold=0.60)
    ok_new, j_new = check_minhash_dedup(distinct, [base], threshold=0.60)
    assert not ok_dup and j_dup > 0.60
    assert ok_new and j_new < 0.20

    lo, hi = bootstrap_ci95([True] * 80 + [False] * 20)
    assert 0.70 < lo < 0.80 < hi < 0.90


def test_issue36_break_v1_regressions(tmp_path: Path) -> None:
    """Regression suite covering all Issue #36 Break-v1 exploits (#04, #11, #12, #14, #30, #40)."""
    import hashlib
    import json
    from types import SimpleNamespace

    from safetensors.torch import save_file as st_save_file

    from models import inject_kv_with_rope, validate_kv_tensor_values

    # 1. Issue #36 (#30): F8_E4M3 wire packet must fail closed with LatentSecurityError (never NotImplementedError).
    fp8_raw_data = bytes(2 * 2 * 2 * 4 * 8)
    fp8_header = json.dumps(
        {"kv": {"dtype": "F8_E4M3", "shape": [2, 2, 2, 4, 8], "data_offsets": [0, len(fp8_raw_data)]}},
        separators=(",", ":"),
    ).encode("utf-8")
    fp8_blob = len(fp8_header).to_bytes(8, "little") + fp8_header + fp8_raw_data
    fp8_sha = hashlib.sha256(fp8_blob).hexdigest()
    with pytest.raises(LatentSecurityError, match="unsupported safetensors wire dtype"):
        validate_and_load_kv_safetensors(fp8_blob, fp8_sha, expected_shape=[2, 2, 2, 4, 8])

    # 2. Issue #36 (#14): extra arbitrary fields inside "kv" descriptor & duplicate keys & padding bloat fail closed.
    bf16_data = bytes(2 * 2 * 2 * 4 * 8 * 2)
    smuggle_header = json.dumps(
        {
            "kv": {
                "dtype": "BF16",
                "shape": [2, 2, 2, 4, 8],
                "data_offsets": [0, len(bf16_data)],
                "smuggled_english": "A" * 4096,
            }
        },
        separators=(",", ":"),
    ).encode("utf-8")
    smuggle_blob = len(smuggle_header).to_bytes(8, "little") + smuggle_header + bf16_data
    with pytest.raises(LatentSecurityError, match="forbidden extra fields"):
        validate_and_load_kv_safetensors(
            smuggle_blob,
            hashlib.sha256(smuggle_blob).hexdigest(),
            expected_shape=[2, 2, 2, 4, 8],
        )

    dup_header = (
        f'{{"__metadata__":{{"a":"b"}},"__metadata__":{{}},'
        f'"kv":{{"dtype":"BF16","shape":[2,2,2,4,8],"data_offsets":[0,{len(bf16_data)}]}}}}'
    ).encode("utf-8")
    dup_blob = len(dup_header).to_bytes(8, "little") + dup_header + bf16_data
    with pytest.raises(LatentSecurityError, match="duplicate JSON key"):
        validate_and_load_kv_safetensors(dup_blob, hashlib.sha256(dup_blob).hexdigest())

    # 3. Issue #36 (#11): adversarial shape [1, 2, 1, 1048500, 1] blocked in protocol.py AND models.py BEFORE RoPE!
    huge_slot_data = bytes(1 * 2 * 1 * 512 * 1 * 2)
    huge_slot_hdr = json.dumps(
        {"kv": {"dtype": "BF16", "shape": [1, 2, 1, 512, 1], "data_offsets": [0, len(huge_slot_data)]}},
        separators=(",", ":"),
    ).encode("utf-8")
    huge_slot_blob = len(huge_slot_hdr).to_bytes(8, "little") + huge_slot_hdr + huge_slot_data
    with pytest.raises(LatentSecurityError, match="slot count"):
        validate_and_load_kv_safetensors(huge_slot_blob, hashlib.sha256(huge_slot_blob).hexdigest())

    fake_qwen = SimpleNamespace(
        dtype=torch.bfloat16,
        device=torch.device("cpu"),
        config=SimpleNamespace(num_hidden_layers=28, num_key_value_heads=2, hidden_size=1536, num_attention_heads=12),
    )
    bad_head_k = torch.zeros(1, 28, 4, 64, 128, dtype=torch.bfloat16)
    bad_head_v = torch.zeros(1, 28, 4, 64, 128, dtype=torch.bfloat16)
    with pytest.raises(ValueError, match="does not match receiver"):
        inject_kv_with_rope(fake_qwen, bad_head_k, bad_head_v)  # type: ignore[arg-type]

    # 4. Issue #36 (#04): F16 KV packet with val=880.0 (even 1-slot) rejected BEFORE attention overflow!
    k_fp16_poison = torch.zeros(1, 2, 2, 8, 16, dtype=torch.float16)
    v_fp16_poison = torch.zeros(1, 2, 2, 8, 16, dtype=torch.float16)
    k_fp16_poison[:, :, :, 0, :] = 880.0
    v_fp16_poison[:, :, :, 0, :] = 880.0
    with pytest.raises(ValueError, match="exceeds safe ceiling"):
        validate_kv_tensor_values(k_fp16_poison, v_fp16_poison, receiver_dtype=torch.float16)

    # Legitimate official v1 KV scale (k_peak ~ 150, v_peak ~ 16.4) still passes on both bf16 and fp16!
    k_legit = torch.zeros(1, 2, 2, 8, 128, dtype=torch.bfloat16)
    v_legit = torch.zeros(1, 2, 2, 8, 128, dtype=torch.bfloat16)
    k_legit[0, 0, 0, 0, 0] = 155.0
    v_legit[0, 0, 0, 0, 0] = 18.0
    validate_kv_tensor_values(k_legit, v_legit, receiver_dtype=torch.float16)
    validate_kv_tensor_values(k_legit, v_legit, receiver_dtype=torch.bfloat16)

    # 5. Issue #36 (#12): post-27ee515 finite translator with in_mean=1e38 / in_rms=1e-5 must be rejected at load!
    tr = UniversalNeuraleseTranslator(
        n_tap_layers=2,
        d_in=256,
        d_lat=64,
        n_heads=4,
        n_blocks=1,
        n_slots=8,
        qwen_layers=2,
        qwen_kv_heads=2,
        qwen_head_dim=64,
    )
    tr.in_mean.fill_(1e38)
    tr.in_rms.fill_(1e-5)
    poison_tr_path = tmp_path / "poison_translator.safetensors"
    tr.save_safetensors(poison_tr_path, dtype=torch.bfloat16)
    with pytest.raises(ValueError, match="exceeds safe ceiling"):
        UniversalNeuraleseTranslator.from_safetensors(poison_tr_path, device="cpu")

    # 6. Issue #36 (#40): Procrustes non-scalar scale (broadcast OOM) & scale=1e38 (NaN) rejected before load/use!
    q_full, _ = torch.linalg.qr(torch.randn(32, 32))
    r_orth = q_full[:16, :32].clone().to(torch.float16).contiguous()
    oom_proc_path = tmp_path / "procrustes_scale_oom.safetensors"
    st_save_file(
        {
            "layer_0.mu_src": torch.zeros(16, dtype=torch.float32),
            "layer_0.mu_tgt": torch.zeros(32, dtype=torch.float32),
            "layer_0.R": r_orth,
            "layer_0.scale": torch.ones((4096, 1, 1, 1), dtype=torch.float32),
            "layer_0.orth_err": torch.tensor(0.0, dtype=torch.float32),
        },
        str(oom_proc_path),
        metadata={"tap_layers": "[4]"},
    )
    with pytest.raises(ValueError, match="scale must be scalar"):
        load_procrustes_safetensors(oom_proc_path)

    nan_proc_path = tmp_path / "procrustes_scale_nan.safetensors"
    st_save_file(
        {
            "layer_0.mu_src": torch.zeros(16, dtype=torch.float32),
            "layer_0.mu_tgt": torch.zeros(32, dtype=torch.float32),
            "layer_0.R": r_orth,
            "layer_0.scale": torch.tensor(1e38, dtype=torch.float32),
            "layer_0.orth_err": torch.tensor(0.0, dtype=torch.float32),
        },
        str(nan_proc_path),
        metadata={"tap_layers": "[4]"},
    )
    with pytest.raises(ValueError, match="outside safe bounds"):
        load_procrustes_safetensors(nan_proc_path)


