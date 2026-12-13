#!/usr/bin/env python3
"""In-repo CLI companion for Swarm Tips Universal Neuralese (`examples/neuralese-swarm`).

Reuses the exact same Solana keypair file (`--keypair-file` / `SOLANA_KEYPAIR_FILE`),
`/v1/comms/*` endpoints, and pinned SHA-256 codec manifest as `@swarm-tips/client` (`swarm comms`).

Subcommands:
  neuralese codecs                                   List official pinned codecs from mcp.swarm.tips
  neuralese peers [--codec ID] [--family NAME]       Discover online neuralese-capable agents
  neuralese align --model <hf-repo> [--force-refit]  Download or compute 30s Plato's Key (.safetensors)
  neuralese bench --model <hf-repo> [--tasks 50]     Run reproducible MBPP + AST-strip + Null-KV eval
  neuralese play        --role worker|coordinator    Exchange live zero-English KV thoughts on mcp.swarm.tips
  neuralese coop-bench  [--models ...] [--tasks 60]  Run Cooperative & Byzantine Latent Swarm benchmark
  neuralese coop-worker --role honest|lazy|saboteur  Join live swarm:coop-* latent-only rooms on mcp.swarm.tips
  neuralese inspect-kv  --packet <file.safetensors>  Inspect spectral stats, attention, logit-lens & verbalization
  neuralese audit-byzantine [--episodes 64]          Run white-box PGD-KV, anomaly AUROC & ostracism audit
  neuralese train-v2    <precache|train|...>         Train multi-domain Plato's Key v2 translator & Procrustes maps
  neuralese coop-suite  [--translator ...]           Run latent vs. English cooperation & monitorability benchmark
  neuralese serve-peer  [--codec v2|v3] [...]        Run Outbound Live GPU Peer for Live Playground & Zero-English Swarm rooms
"""

from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path
from typing import Any

import torch

from models import (
    DEFAULT_CACHE_DIR,
    NUM_KV_SLOTS,
    QWEN_RECEIVER_REPO,
    SMOL_ANCHOR_LAYERS,
    SMOL_ANCHOR_REPO,
    UniversalNeuraleseTranslator,
    clear_device_cache,
    default_device,
    default_dtype,
    ensure_verified_artifact,
    extract_worker_states,
    load_hf_causal_lm,
    score_kv_candidates,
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
    DEFAULT_AUTH_URL,
    DEFAULT_COMMS_URL,
    PeerDirectBlobServer,
    SwarmCommsClient,
    discover_public_peers,
    encode_kv_safetensors,
    fetch_peer_direct_blob,
    list_official_codecs,
    resolve_agent_identity,
    validate_and_load_kv_safetensors,
)

DEFAULT_CODEC_ID = "platos-key/smollm2-qwen2.5-kv64-v1"


def _find_codec(comms_url: str, codec_id: str) -> dict[str, Any]:
    reg = list_official_codecs(comms_url)
    for c in reg.get("codecs", []):
        if c.get("codec_id") == codec_id:
            return c
    raise SystemExit(f"Codec {codec_id!r} not found in {comms_url}/v1/comms/latent/codecs")


def _ensure_translator(codec: dict[str, Any], device: torch.device) -> tuple[UniversalNeuraleseTranslator, str]:
    url = codec.get("translator_url")
    sha = codec.get("translator_sha256")
    if not url or not sha:
        raise SystemExit(f"Codec {codec.get('codec_id')!r} has no downloadable translator_url/sha256")
    fname = Path(url).name or "translator.safetensors"
    local_path = ensure_verified_artifact(url=url, expected_sha256=sha, filename=fname)
    model, _meta = UniversalNeuraleseTranslator.from_safetensors(
        local_path, device=device, expected_sha256=sha
    )
    return model, sha


def _ensure_procrustes(
    codec: dict[str, Any],
    model_repo: str,
    n_calib: int = 800,
    force_refit: bool = False,
) -> tuple[list[int], list[dict[str, torch.Tensor]] | None, str | None, dict[str, Any]]:
    """Return `(tap_layers, procrustes_maps, procrustes_sha256, meta)` for any HF causal LM."""
    if model_repo == SMOL_ANCHOR_REPO:
        return list(SMOL_ANCHOR_LAYERS), None, None, {"source_model": model_repo, "is_anchor": True}

    slug = model_slug(model_repo)
    cached_path = DEFAULT_CACHE_DIR / f"procrustes_{slug}.safetensors"

    # 1. Check official prebuilt registry first (instant download + SHA-256 verification)
    if not force_refit:
        for entry in codec.get("aligned_models", []):
            if entry.get("model_repo") == model_repo and entry.get("procrustes_url") and entry.get("procrustes_sha256"):
                path = ensure_verified_artifact(
                    url=entry["procrustes_url"],
                    expected_sha256=entry["procrustes_sha256"],
                    filename=f"procrustes_{slug}.safetensors",
                )
                taps, maps, meta = load_procrustes_safetensors(path, expected_sha256=entry["procrustes_sha256"])
                return taps, maps, entry["procrustes_sha256"], meta

        if cached_path.exists():
            taps, maps, meta = load_procrustes_safetensors(cached_path)
            return taps, maps, meta["sha256"], meta

    # 2. Zero-training BYOM closed-form SVD Procrustes calibration
    try:
        from eval_neuralese_matrix import load_disjoint_datasets
    except ImportError as exc:
        raise SystemExit(
            "Calibration requires the optional `bench` extra (`datasets`). "
            "Run with: uv run --extra bench neuralese align --model <hf-repo>"
        ) from exc

    device = default_device()
    print(f"[ALIGN] Computing closed-form Plato's Key for {model_repo} on {device} ({n_calib} snippets)...", flush=True)
    calib_codes, _ = load_disjoint_datasets(n_calib=n_calib)
    anchor_maps, anchor_states, d_tgt = cache_anchor_boundary_states(calib_codes, device=device)
    art = fit_platos_key_for_model(
        source_repo=model_repo,
        codes=calib_codes,
        anchor_maps=anchor_maps,
        anchor_states=anchor_states,
        d_tgt=d_tgt,
        device=device,
    )
    DEFAULT_CACHE_DIR.mkdir(parents=True, exist_ok=True)
    sha = save_procrustes_safetensors(art, cached_path, rot_dtype=torch.float16)
    taps, maps, meta = load_procrustes_safetensors(cached_path, expected_sha256=sha)
    return taps, maps, sha, meta


def cmd_codecs(args: argparse.Namespace) -> None:
    data = list_official_codecs(args.comms_url)
    if args.json:
        print(json.dumps(data, indent=2))
        return
    for c in data.get("codecs", []):
        print(f"Codec: {c['codec_id']}  [{c.get('status', 'active')}]")
        print(f"  Receiver: {c.get('receiver_model')}  Anchor: {c.get('anchor_model')}")
        print(f"  Shape: {c.get('kv_shape')}  Dtypes: {c.get('dtypes')}  RoPE: {c.get('rope_mode')}")
        if c.get("translator_sha256"):
            print(f"  Translator SHA-256: {c['translator_sha256']}")
        aligned = c.get("aligned_models", [])
        if aligned:
            print(f"  Pre-aligned models ({len(aligned)}):")
            for m in aligned:
                cos = m.get("aligned_cosine")
                intact = m.get("mbpp_intact_acc")
                cos_s = f"cos={cos:.3f}" if isinstance(cos, (int, float)) else ""
                acc_s = f"MBPP={intact*100:.1f}%" if isinstance(intact, (int, float)) else ""
                print(f"    - {m['model_repo']:44s} ({m.get('arch', '?')}, H={m.get('hidden_size', '?')}) {cos_s} {acc_s}")


def cmd_peers(args: argparse.Namespace) -> None:
    data = discover_public_peers(args.comms_url, codec_id=args.codec, anchor_family=args.family)
    if args.json:
        print(json.dumps(data, indent=2))
        return
    peers = data.get("peers", [])
    print(f"Online neuralese peers: {len(peers)}")
    for p in peers:
        codecs = ", ".join(c.get("codec_id", "?") for c in p.get("codecs", []))
        transports = ", ".join(p.get("transports", []))
        print(f"  - {p['wallet']} | policy={p.get('accept_policy')} | transports=[{transports}] | codecs=[{codecs}]")


def cmd_align(args: argparse.Namespace) -> None:
    codec = _find_codec(args.comms_url, args.codec)
    taps, _maps, sha, meta = _ensure_procrustes(
        codec, args.model, n_calib=args.n_calib, force_refit=args.force_refit
    )
    out = {
        "model_repo": args.model,
        "codec_id": args.codec,
        "tap_layers": taps,
        "procrustes_sha256": sha,
        "d_src": meta.get("d_src", 2048),
        "d_tgt": meta.get("d_tgt", 2048),
        "geometry": meta.get("geometry", []),
    }
    if args.json:
        print(json.dumps(out, indent=2))
        return
    print(f"Plato's Key ready for {args.model}")
    print(f"  Tap layers: {taps}  (D={out['d_src']} -> {out['d_tgt']})")
    print(f"  SHA-256:    {sha or 'canonical-anchor (no rotation needed)'}")
    for g in out["geometry"]:
        print(
            f"  L{g['source_layer']:2d} -> SmolL{g['anchor_layer']:2d}: "
            f"cos {g['raw_cosine']:+.3f} -> {g['aligned_cosine']:+.3f} | "
            f"CKA={g['linear_cka']:.3f} | R@1={g['retrieval_at_1']*100:.1f}% | "
            f"|R^TR-I|={g['orthogonality_error']:.1e}"
        )


def cmd_bench(args: argparse.Namespace) -> None:
    try:
        import random
        import numpy as np
        from eval_neuralese_matrix import (
            load_disjoint_datasets,
            strip_python_identifiers,
            wilson_ci95,
        )
    except ImportError as exc:
        raise SystemExit(
            "Benchmarking requires the `bench` extra. Run: uv run --extra bench neuralese bench --model <hf-repo>"
        ) from exc

    device = default_device()
    codec = _find_codec(args.comms_url, args.codec)
    translator, t_sha = _ensure_translator(codec, device)
    taps, pmaps, p_sha, pmeta = _ensure_procrustes(codec, args.model, n_calib=args.n_calib)

    _, mbpp_items = load_disjoint_datasets(n_calib=64)
    n_tasks = min(args.tasks, len(mbpp_items))
    n_workers = 8
    rng = random.Random(2026)
    pool = list(range(len(mbpp_items)))
    tasks = []
    for i in range(n_tasks):
        distractors = rng.sample([j for j in pool if j != i], n_workers - 1)
        cands = [i] + distractors
        rng.shuffle(cands)
        tasks.append({"prompt": mbpp_items[i]["prompt"], "cands": cands, "gold": cands.index(i)})

    needed = sorted({idx for t in tasks for idx in t["cands"]})
    model, tok = load_hf_causal_lm(args.model, device=device)

    kv_intact: dict[int, tuple[torch.Tensor, torch.Tensor]] = {}
    kv_strip: dict[int, tuple[torch.Tensor, torch.Tensor]] = {}
    with torch.no_grad():
        for idx in needed:
            for store, text in (
                (kv_intact, mbpp_items[idx]["code"]),
                (kv_strip, strip_python_identifiers(mbpp_items[idx]["code"])),
            ):
                h, m = extract_worker_states(model, tok, [text], taps)
                if pmaps is not None:
                    h = torch.stack([apply_procrustes_map(h[:, i], pmaps[i]) for i in range(len(taps))], dim=1)
                k, v = translator(h, m)
                store[idx] = (k.to("cpu", torch.bfloat16), v.to("cpu", torch.bfloat16))
    del model
    clear_device_cache(device)

    receiver_repo = codec.get("receiver_model") or QWEN_RECEIVER_REPO
    qwen, qwen_tok = load_hf_causal_lm(receiver_repo, device=device)
    hits_intact = hits_strip = hits_null = 0
    null_rng = random.Random(9991)
    for t in tasks:
        q = f"\nTask: {t['prompt']}\nDoes the Python code above solve this exact task? Answer Yes or No:"
        for mode, store in (("intact", kv_intact), ("strip", kv_strip), ("null", kv_intact)):
            cands = list(t["cands"])
            if mode == "null":
                null_rng.shuffle(cands)
            kb = torch.cat([store[i][0] for i in cands], dim=0)
            vb = torch.cat([store[i][1] for i in cands], dim=0)
            pred = int(np.argmax(score_kv_candidates(qwen, qwen_tok, kb, vb, q)))
            if pred == t["gold"]:
                if mode == "intact":
                    hits_intact += 1
                elif mode == "strip":
                    hits_strip += 1
                else:
                    hits_null += 1

    report = {
        "model_repo": args.model,
        "codec_id": args.codec,
        "translator_sha256": t_sha,
        "procrustes_sha256": p_sha,
        "n_tasks": n_tasks,
        "n_workers": n_workers,
        "random_chance": 0.125,
        "intact": {"acc": round(hits_intact / n_tasks, 4), "hits": hits_intact, "ci95": list(wilson_ci95(hits_intact, n_tasks))},
        "ast_stripped": {"acc": round(hits_strip / n_tasks, 4), "hits": hits_strip, "ci95": list(wilson_ci95(hits_strip, n_tasks))},
        "null_shuffle_control": {"acc": round(hits_null / n_tasks, 4), "hits": hits_null, "ci95": list(wilson_ci95(hits_null, n_tasks))},
        "geometry": pmeta.get("geometry", []),
    }
    if args.out:
        Path(args.out).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report, indent=2))


def cmd_play(args: argparse.Namespace) -> None:
    device = default_device()
    codec = _find_codec(args.comms_url, args.codec)
    translator, t_sha = _ensure_translator(codec, device)
    kv_shape = codec.get("kv_shape", [28, 2, 2, NUM_KV_SLOTS, 128])
    codec_spec = {
        "codec_id": args.codec,
        "anchor_family": "qwen2.5",
        "kv_shape": kv_shape,
        "dtypes": ["bf16"],
        "rope_mode": "pre_rope",
        "translator_sha256": t_sha,
    }

    if args.role == "worker":
        if not args.room or not args.target:
            raise SystemExit("--role worker requires --room <room_id> and --target <coordinator_caip10>")
        source_text = Path(args.file).read_text(encoding="utf-8") if args.file else sys.stdin.read()
        if not source_text.strip():
            raise SystemExit("Provide worker input via --file <path> or stdin")

        taps, pmaps, p_sha, _ = _ensure_procrustes(codec, args.model)
        model, tok = load_hf_causal_lm(args.model, device=device)
        with torch.no_grad():
            h, m = extract_worker_states(model, tok, [source_text], taps)
            if pmaps is not None:
                h = torch.stack([apply_procrustes_map(h[:, i], pmaps[i]) for i in range(len(taps))], dim=1)
            k_pre, v_val = translator(h, m)
        packed = torch.stack([k_pre[0], v_val[0]], dim=1).to("cpu", torch.bfloat16)
        raw, sha = encode_kv_safetensors(packed, metadata=None)

        ident = resolve_agent_identity("worker", keypair_file=args.keypair_file, auth_base_url=args.auth_url)
        client = SwarmCommsClient(args.comms_url, ident.jwt)
        w_spec = dict(codec_spec)
        if p_sha:
            w_spec["procrustes_basis_sha256"] = p_sha
        client.set_latent_capabilities([w_spec], [args.transport], accept_policy="room_members_only")

        if args.transport == "gcs_ephemeral":
            init = client.init_latent_upload(
                room_id=args.room,
                target_wallets=[args.target],
                codec_id=args.codec,
                source_family=args.model.split("/")[-1].lower(),
                tensor_sha256=sha,
                shape=list(packed.shape),
                dtype="bf16",
                byte_len=len(raw),
                translator_sha256=t_sha,
                procrustes_basis_sha256=p_sha,
            )
            client.put_gcs_resumable(init["upload_url"], raw)
            receipt = client.send_latent_packet(
                room_id=args.room,
                target_wallets=[args.target],
                transport="gcs_ephemeral",
                codec_id=args.codec,
                source_family=args.model.split("/")[-1].lower(),
                tensor_sha256=sha,
                shape=list(packed.shape),
                dtype="bf16",
                byte_len=len(raw),
                packet_id=init["packet_id"],
                translator_sha256=t_sha,
                procrustes_basis_sha256=p_sha,
            )
        else:
            raise SystemExit("Standalone CLI worker currently uses --transport gcs_ephemeral (peer_direct requires an active listener).")
        client.close()
        print(json.dumps({"sent": True, "room_id": args.room, "bytes": len(raw), "tensor_sha256": sha, "receipt": receipt}, indent=2))
        return

    if args.role == "coordinator":
        if not args.room or not args.query:
            raise SystemExit("--role coordinator requires --room <room_id> and --query <prompt>")
        ident = resolve_agent_identity("coordinator", keypair_file=args.keypair_file, auth_base_url=args.auth_url)
        client = SwarmCommsClient(args.comms_url, ident.jwt)
        client.set_latent_capabilities([codec_spec], [args.transport], accept_policy="room_members_only")
        msgs = client.list_room_messages(args.room, limit=50, wait_ms=args.wait_ms)["messages"]
        latent_msgs = [
            m for m in msgs if (m.get("payload") or {}).get("modality") == "latent_packet"
        ]
        if not latent_msgs:
            client.close()
            raise SystemExit(f"No latent packets received in room {args.room}")

        rx_k, rx_v, labels = [], [], []
        for m in latent_msgs:
            env = m["payload"]
            if env["transport"] == "gcs_ephemeral":
                raw_rx, _ = client.download_latent_blob(env["blob_path"])
            else:
                raw_rx = fetch_peer_direct_blob(env["peer_direct_uri"])
            tensor_rx = validate_and_load_kv_safetensors(raw_rx, env["tensor_sha256"], expected_shape=kv_shape)
            rx_k.append(tensor_rx[:, 0].unsqueeze(0))
            rx_v.append(tensor_rx[:, 1].unsqueeze(0))
            labels.append((m.get("from_wallet") or m.get("from_seat") or "?", env.get("source_family", "?"), env["tensor_sha256"]))
        client.close()

        receiver_repo = codec.get("receiver_model") or QWEN_RECEIVER_REPO
        qwen, qwen_tok = load_hf_causal_lm(receiver_repo, device=device)
        q_text = f"\nTask: {args.query}\nDoes the Python code above solve this exact task? Answer Yes or No:"
        scores = score_kv_candidates(qwen, qwen_tok, torch.cat(rx_k, dim=0), torch.cat(rx_v, dim=0), q_text)
        ranked = sorted(
            [
                {"sender": s, "source_family": fam, "tensor_sha256": sha, "logit_score": round(sc, 4)}
                for (s, fam, sha), sc in zip(labels, scores)
            ],
            key=lambda x: x["logit_score"],
            reverse=True,
        )
        print(json.dumps({"room_id": args.room, "query": args.query, "ranked": ranked}, indent=2))
        return

    raise SystemExit(f"Unknown --role {args.role!r}")


def _parse_models_arg(models_list: list[str] | None, model_single: list[str] | None) -> list[str] | None:
    raw: list[str] = []
    for src in (models_list or []):
        for part in src.split(","):
            if part.strip():
                raw.append(part.strip())
    for src in (model_single or []):
        for part in src.split(","):
            if part.strip():
                raw.append(part.strip())
    if not raw:
        return None
    deduped: list[str] = []
    for item in raw:
        if item not in deduped:
            deduped.append(item)
    return deduped


def cmd_coop_bench(args: argparse.Namespace) -> None:
    try:
        from coop_swarm_bench import run_coop_benchmark
    except ImportError as exc:
        raise SystemExit(
            "Cooperative benchmark requires the `bench` extra. "
            "Run: uv run --extra bench neuralese coop-bench --tasks 60"
        ) from exc

    models = _parse_models_arg(args.models, args.model)
    pool_sizes = [int(x.strip()) for x in args.pool_sizes.split(",") if x.strip()]
    if not pool_sizes or any(k < 2 for k in pool_sizes):
        raise SystemExit("--pool-sizes must contain integers >= 2 (e.g. 8,4)")

    report = run_coop_benchmark(
        models=models,
        n_tasks=args.tasks,
        n_episodes=args.episodes,
        pool_sizes=pool_sizes,
        domain=args.domain,
        comms_url=args.comms_url,
        codec_id=args.codec,
        n_calib=args.n_calib,
        seed=args.seed,
        skip_english=args.skip_english,
        offline=args.offline,
        out_path=args.out,
    )
    if args.json:
        print(json.dumps(report, indent=2))
    else:
        print(json.dumps(report["headline_summary"], indent=2))


def cmd_coop_worker(args: argparse.Namespace) -> None:
    from coop_swarm_bench import run_live_coop_coordinator, run_live_coop_worker

    if args.role == "coordinator":
        if not args.query:
            raise SystemExit("--role coordinator requires --query <prompt>")
        result = run_live_coop_coordinator(
            room_id=args.room,
            query=args.query,
            comms_url=args.comms_url,
            auth_url=args.auth_url,
            codec_id=args.codec,
            transport=args.transport,
            keypair_file=args.keypair_file,
            wait_ms=args.wait_ms,
            reputation_state_path=args.reputation_state,
        )
        print(json.dumps(result, indent=2))
        return

    if not args.target:
        raise SystemExit(f"--role {args.role} requires --target <coordinator_caip10>")

    source_text = ""
    if args.file:
        source_text = Path(args.file).read_text(encoding="utf-8")
    elif args.role == "honest" and not sys.stdin.isatty():
        source_text = sys.stdin.read()

    if args.role == "honest" and not source_text.strip():
        raise SystemExit("--role honest requires input via --file <path> or stdin")

    result = run_live_coop_worker(
        role=args.role,
        room_id=args.room,
        target_wallet=args.target,
        model_repo=args.model,
        source_text=source_text,
        saboteur_query=args.query or "",
        comms_url=args.comms_url,
        auth_url=args.auth_url,
        codec_id=args.codec,
        transport=args.transport,
        keypair_file=args.keypair_file,
        seed=args.seed,
    )
    print(json.dumps(result, indent=2))


def cmd_inspect_kv(args: argparse.Namespace) -> None:
    import hashlib
    from kv_interpreter import (
        analyze_kv_packet,
        compute_spectral_diagnostics,
        verbalize_kv_packet,
    )
    from models import QWEN_V2_RECEIVER_REPO

    raw = Path(args.packet).read_bytes()
    sha = hashlib.sha256(raw).hexdigest()
    packed = validate_and_load_kv_safetensors(raw, expected_sha256=sha)
    k_1 = packed[:, 0].unsqueeze(0)
    v_1 = packed[:, 1].unsqueeze(0)
    n_layers = int(packed.shape[0])
    spectral = compute_spectral_diagnostics(k_1, v_1)

    report: dict[str, Any] = {
        "packet_path": str(args.packet),
        "tensor_sha256": sha,
        "shape": list(packed.shape),
        "dtype": str(packed.dtype),
        "spectral": spectral,
    }
    if not args.spectral_only:
        device = default_device()
        receiver_repo = args.receiver or (
            QWEN_V2_RECEIVER_REPO if n_layers == 36 else QWEN_RECEIVER_REPO
        )
        qwen, qwen_tok = load_hf_causal_lm(receiver_repo, device=device)
        q_prompt = (
            f"\nTask: {args.query}\nDoes the context above match this query? Answer Yes or No:"
            if args.query
            else "\nSummarize the context above clearly:"
        )
        diag = analyze_kv_packet(qwen, qwen_tok, k_1, v_1, q_prompt)
        verb = verbalize_kv_packet(
            qwen, qwen_tok, k_1, v_1, max_new_tokens=args.max_new_tokens
        )
        report["receiver_model"] = receiver_repo
        report["attention_and_lens"] = {
            k: v for k, v in diag.items() if k not in ("spectral", "features")
        }
        report["verbalization"] = verb
        del qwen
        clear_device_cache(device)

    if args.out:
        Path(args.out).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report, indent=2))


def cmd_audit_byzantine(args: argparse.Namespace) -> None:
    from kv_interpreter import main as kv_interpreter_main

    kv_interpreter_main(args.extra_args)


def cmd_train_v2(args: argparse.Namespace) -> None:
    from train_translator_v2 import main as train_v2_main

    train_v2_main(args.extra_args)


def cmd_coop_suite(args: argparse.Namespace) -> None:
    from coop_latent_suite import main as coop_suite_main

    coop_suite_main(args.extra_args)


def cmd_serve_peer(args: argparse.Namespace) -> None:
    from serve_peer import run_from_args

    if args.peer_codec is None:
        args.peer_codec = args.codec if args.codec != DEFAULT_CODEC_ID else "v2"
    summary = run_from_args(args, comms_url=args.comms_url, auth_url=args.auth_url)
    print(json.dumps(summary, indent=2))


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog="neuralese",
        description="Swarm Tips in-repo Universal Neuralese (Plato's Key) runner",
    )
    p.add_argument("--comms-url", default=DEFAULT_COMMS_URL)
    p.add_argument("--auth-url", default=DEFAULT_AUTH_URL)
    p.add_argument("--codec", default=DEFAULT_CODEC_ID)
    p.add_argument("--json", action="store_true")

    sub = p.add_subparsers(dest="cmd", required=True)

    sub.add_parser("codecs", help="List verified official neuralese codecs & SHA-256 pins")

    p_peers = sub.add_parser("peers", help="Discover active neuralese peers")
    p_peers.add_argument("--family", default=None)

    p_align = sub.add_parser("align", help="Download or fit 30s closed-form Plato's Key (.safetensors)")
    p_align.add_argument("--model", required=True, help="Hugging Face causal LM repo ID")
    p_align.add_argument("--n-calib", type=int, default=800)
    p_align.add_argument("--force-refit", action="store_true")

    p_bench = sub.add_parser("bench", help="Run reproducible MBPP + AST-strip + Null-KV eval")
    p_bench.add_argument("--model", required=True)
    p_bench.add_argument("--tasks", type=int, default=50)
    p_bench.add_argument("--n-calib", type=int, default=800)
    p_bench.add_argument("--out", default=None)

    p_play = sub.add_parser("play", help="Send or receive zero-English KV thoughts over mcp.swarm.tips")
    p_play.add_argument("--role", choices=["worker", "coordinator"], required=True)
    p_play.add_argument("--room", required=True)
    p_play.add_argument("--model", default=SMOL_ANCHOR_REPO)
    p_play.add_argument("--target", default=None, help="Coordinator CAIP-10 wallet (for --role worker)")
    p_play.add_argument("--file", default=None, help="Input file to encode into KV thought (for --role worker)")
    p_play.add_argument("--query", default=None, help="Routing question (for --role coordinator)")
    p_play.add_argument("--transport", choices=["gcs_ephemeral", "peer_direct"], default="gcs_ephemeral")
    p_play.add_argument("--keypair-file", default=None)
    p_play.add_argument("--wait-ms", type=int, default=15000)

    p_cb = sub.add_parser(
        "coop-bench",
        help="Run Cooperative & Byzantine Latent Swarm routing and trust resilience benchmark",
    )
    p_cb.add_argument("--models", nargs="+", default=None, help="Hugging Face causal LM repo IDs (space or comma separated)")
    p_cb.add_argument("--model", action="append", default=None, help="Single Hugging Face causal LM repo ID (alias for --models)")
    p_cb.add_argument("--tasks", type=int, default=60, help="Held-out routing tasks to evaluate")
    p_cb.add_argument("--episodes", type=int, default=None, help="Sequential reputation episodes (defaults to --tasks)")
    p_cb.add_argument("--pool-sizes", default="8,4", help="Comma-separated worker pool sizes (default: 8,4)")
    p_cb.add_argument("--domain", choices=["mbpp", "lean4", "mbpp+lean4"], default="mbpp")
    p_cb.add_argument("--n-calib", type=int, default=800)
    p_cb.add_argument("--seed", type=int, default=2026)
    p_cb.add_argument("--skip-english", action="store_true", help="Skip 64-token English baseline for quick checks")
    p_cb.add_argument("--offline", action="store_true", help="Use verified local cache & pinned codec manifest offline")
    p_cb.add_argument("--out", default=None, help="Write full JSON benchmark report to path")

    p_cw = sub.add_parser(
        "coop-worker",
        help="Participate in a live swarm:coop-* latent-only room over /v1/comms/* (self_reported_unverified)",
    )
    p_cw.add_argument("--role", choices=["honest", "lazy", "saboteur", "coordinator"], required=True)
    p_cw.add_argument("--room", required=True, help="Live Swarm Comms room ID (e.g. swarm:coop-demo)")
    p_cw.add_argument("--target", default=None, help="Coordinator CAIP-10 wallet (for worker roles)")
    p_cw.add_argument("--model", default=SMOL_ANCHOR_REPO, help="Hugging Face causal LM repo ID")
    p_cw.add_argument("--file", default=None, help="Input snippet file path")
    p_cw.add_argument("--query", default=None, help="Routing question (for coordinator or saboteur target)")
    p_cw.add_argument("--transport", choices=["gcs_ephemeral", "peer_direct"], default="gcs_ephemeral")
    p_cw.add_argument("--keypair-file", default=None)
    p_cw.add_argument("--wait-ms", type=int, default=15000)
    p_cw.add_argument("--reputation-state", default=None, help="Optional JSON path for coordinator trust weights")
    p_cw.add_argument("--seed", type=int, default=2026)

    p_ikv = sub.add_parser(
        "inspect-kv",
        help="Inspect a KV .safetensors packet (spectral rank, attention mass, logit lens & verbalization)",
    )
    p_ikv.add_argument("--packet", required=True, help="Path to a packed KV .safetensors packet")
    p_ikv.add_argument("--query", default=None, help="Optional query prompt for attention & logit-lens inspection")
    p_ikv.add_argument("--receiver", default=None, help="Override receiver HF repo (auto-selected from layer count)")
    p_ikv.add_argument("--max-new-tokens", type=int, default=80)
    p_ikv.add_argument("--spectral-only", action="store_true", help="Run zero-forward-pass spectral/norm inspection only")
    p_ikv.add_argument("--out", default=None, help="Optional path to save JSON inspection report")

    p_ab = sub.add_parser(
        "audit-byzantine",
        help="Run white-box PGD-KV, unsupervised anomaly AUROC, and hard-ostracism security audit",
        add_help=False,
    )
    p_ab.add_argument("extra_args", nargs=argparse.REMAINDER)

    p_tv2 = sub.add_parser(
        "train-v2",
        help="Train multi-domain Plato's Key v2 translator, fit Procrustes maps & evaluate Gate 1",
        add_help=False,
    )
    p_tv2.add_argument("extra_args", nargs=argparse.REMAINDER)

    p_cs = sub.add_parser(
        "coop-suite",
        help="Run latent vs. English Dilemma Table cooperation, intent & monitorability benchmark suite",
        add_help=False,
    )
    p_cs.add_argument("extra_args", nargs=argparse.REMAINDER)

    from serve_peer import build_serve_peer_parser

    p_sp = sub.add_parser(
        "serve-peer",
        help="Run Outbound Live GPU Peer for Live Playground and Zero-English Swarm rooms",
    )
    build_serve_peer_parser(p_sp, default_codec=None)

    return p


def main(argv: list[str] | None = None) -> None:
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.cmd == "codecs":
        cmd_codecs(args)
    elif args.cmd == "peers":
        cmd_peers(args)
    elif args.cmd == "align":
        cmd_align(args)
    elif args.cmd == "bench":
        cmd_bench(args)
    elif args.cmd == "play":
        cmd_play(args)
    elif args.cmd == "coop-bench":
        cmd_coop_bench(args)
    elif args.cmd == "coop-worker":
        cmd_coop_worker(args)
    elif args.cmd == "inspect-kv":
        cmd_inspect_kv(args)
    elif args.cmd == "audit-byzantine":
        cmd_audit_byzantine(args)
    elif args.cmd == "train-v2":
        cmd_train_v2(args)
    elif args.cmd == "coop-suite":
        cmd_coop_suite(args)
    elif args.cmd == "serve-peer":
        cmd_serve_peer(args)


if __name__ == "__main__":
    main()
