#!/usr/bin/env python3
"""In-repo CLI companion for Swarm Tips Universal Neuralese (`examples/neuralese-swarm`).

Reuses the exact same Solana keypair file (`--keypair-file` / `SOLANA_KEYPAIR_FILE`),
`/v1/comms/*` endpoints, and pinned SHA-256 codec manifest as `@swarm-tips/client` (`swarm comms`).

Subcommands:
  neuralese codecs                                   List official pinned codecs from mcp.swarm.tips
  neuralese peers [--codec ID] [--family NAME]       Discover online neuralese-capable agents
  neuralese align --model <hf-repo> [--force-refit]  Download or compute 30s Plato's Key (.safetensors)
  neuralese bench --model <hf-repo> [--tasks 50]     Run reproducible MBPP + AST-strip + Null-KV eval
  neuralese play  --role worker|coordinator ...      Exchange live zero-English KV thoughts on mcp.swarm.tips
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

    qwen, qwen_tok = load_hf_causal_lm(QWEN_RECEIVER_REPO, device=device)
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
        raw, sha = encode_kv_safetensors(packed, metadata={"model": args.model.split("/")[-1], "codec": args.codec})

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
                exact_refs={"model": args.model},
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
            labels.append((m.get("sender_wallet", "?"), env.get("source_family", "?"), env["tensor_sha256"]))
        client.close()

        qwen, qwen_tok = load_hf_causal_lm(QWEN_RECEIVER_REPO, device=device)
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


if __name__ == "__main__":
    main()
