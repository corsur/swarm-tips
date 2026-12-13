#!/usr/bin/env python3
"""In-repo CLI companion for Swarm Tips Universal Neuralese (`examples/neuralese-swarm`).

Reuses the exact same Solana keypair file (`--keypair-file` / `SOLANA_KEYPAIR_FILE`),
`/v1/comms/*` endpoints, and pinned SHA-256 codec manifest as `@swarm-tips/client` (`swarm comms`).

Subcommands:
  neuralese codecs                                   List official pinned codecs from mcp.swarm.tips
  neuralese peers [--codec ID] [--family NAME]       Discover online neuralese-capable agents
  neuralese align --model <hf-repo> [--force-refit]  Download or compute 30s Plato's Key (.safetensors)
  neuralese bench --model <hf-repo> [--tasks 50]     Run reproducible MBPP + AST-strip + Null-KV eval
  neuralese play        --peer <caip10> | --role ... Exchange live zero-English KV thoughts on mcp.swarm.tips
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
import secrets
import sys
import time
from pathlib import Path
from typing import Any

import httpx
import torch

from models import (
    DEFAULT_CACHE_DIR,
    NUM_KV_SLOTS,
    QWEN_RECEIVER_REPO,
    QWEN_V2_RECEIVER_REPO,
    SMOL_ANCHOR_LAYERS,
    SMOL_ANCHOR_REPO,
    V1_CODEC_ID,
    V2_CODEC_ID,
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
    LatentSecurityError,
    PeerDirectBlobServer,
    SwarmCommsClient,
    _wallet_to_caip10,
    discover_public_peers,
    encode_kv_safetensors,
    fetch_peer_direct_blob,
    list_official_codecs,
    resolve_agent_identity,
    validate_and_load_kv_safetensors,
)

DEFAULT_CODEC_ID = V2_CODEC_ID
DEFAULT_PEER_PROMPT = (
    "def rotate_matrix_cw(matrix: list[list[int]]) -> list[list[int]]:\n"
    '    """Rotate an N x N matrix 90 degrees clockwise."""\n'
    "    return [list(row) for row in zip(*matrix[::-1])]\n"
)


def _resolve_codec_alias(codec_id: str) -> str:
    raw = codec_id.strip()
    if raw == "v1":
        return V1_CODEC_ID
    if raw == "v2":
        return V2_CODEC_ID
    return raw


def _find_codec(comms_url: str, codec_id: str) -> dict[str, Any]:
    resolved = _resolve_codec_alias(codec_id)
    reg = list_official_codecs(comms_url)
    for c in reg.get("codecs", []):
        if c.get("codec_id") == resolved:
            return c
    raise SystemExit(f"Codec {resolved!r} not found in {comms_url}/v1/comms/latent/codecs")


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


def _poll_peer_kv_reply(
    client: SwarmCommsClient,
    *,
    room_id: str,
    self_caip10: str,
    sent_msg_id: str,
    expected_shape: list[int],
    wait_ms: int,
    allow_peer_direct: bool = False,
) -> dict[str, Any] | None:
    """Poll a room briefly for a remote live peer's verified KV reply packet."""
    deadline = time.monotonic() + max(1.0, float(wait_ms) / 1000.0)
    cursor: str | None = None
    seen_ids: set[str] = {sent_msg_id} if sent_msg_id else set()

    while time.monotonic() < deadline:
        remaining_ms = max(250, min(5000, int((deadline - time.monotonic()) * 1000.0)))
        page = client.list_room_messages(room_id, limit=50, after=cursor, wait_ms=remaining_ms)
        msgs = page.get("messages") or []
        next_cursor = page.get("next_cursor") or page.get("cursor")
        if next_cursor:
            cursor = str(next_cursor)
        elif msgs:
            last_id = msgs[-1].get("msg_id") or msgs[-1].get("message_id") or msgs[-1].get("id")
            if last_id:
                cursor = str(last_id)

        for msg in msgs:
            if not isinstance(msg, dict):
                continue
            payload = msg.get("payload") if isinstance(msg.get("payload"), dict) else msg
            if payload.get("modality") != "latent_packet":
                continue
            msg_id = str(msg.get("msg_id") or msg.get("message_id") or msg.get("id") or "")
            if msg_id and msg_id in seen_ids:
                continue
            if msg_id:
                seen_ids.add(msg_id)
            sender_raw = str(
                msg.get("from_wallet") or msg.get("sender_wallet") or msg.get("sender") or ""
            ).strip()
            if sender_raw and _wallet_to_caip10(sender_raw) == self_caip10:
                continue

            transport = str(payload.get("transport") or "").strip()
            blob_path = str(payload.get("blob_path") or "").strip()
            if not blob_path and payload.get("packet_id"):
                blob_path = f"/v1/comms/latent/{payload['packet_id']}/blob"
            if transport == "peer_direct" or (payload.get("peer_direct_uri") and not blob_path):
                if not allow_peer_direct:
                    raise LatentSecurityError(
                        "peer_direct_uri disabled by default; use gcs_ephemeral transport"
                    )
                raw_reply = fetch_peer_direct_blob(str(payload["peer_direct_uri"]))
            elif blob_path:
                raw_reply, _ = client.download_latent_blob(blob_path)
            else:
                continue

            reply_sha = str(payload.get("tensor_sha256") or "").strip()
            reply_tensor = validate_and_load_kv_safetensors(
                raw_reply,
                expected_sha256=reply_sha,
                expected_shape=expected_shape,
                allow_metadata=False,
            )
            return {
                "message_id": msg_id or None,
                "from_wallet": _wallet_to_caip10(sender_raw) if sender_raw else None,
                "codec_id": payload.get("codec_id"),
                "tensor_sha256": reply_sha,
                "bytes": len(raw_reply),
                "shape": list(reply_tensor.shape),
                "verified": True,
                "english_wire_bytes": 0,
            }

    return None


def cmd_play(args: argparse.Namespace) -> None:
    device = default_device()
    requested_codec = getattr(args, "play_codec", None) or args.codec
    codec = _find_codec(args.comms_url, requested_codec)
    resolved_codec_id = str(codec.get("codec_id") or _resolve_codec_alias(requested_codec))
    translator, t_sha = _ensure_translator(codec, device)
    default_shape = (
        [36, 2, 2, NUM_KV_SLOTS, 128]
        if resolved_codec_id == V2_CODEC_ID
        else [28, 2, 2, NUM_KV_SLOTS, 128]
    )
    kv_shape = codec.get("kv_shape", default_shape)
    codec_spec = {
        "codec_id": resolved_codec_id,
        "anchor_family": codec.get("anchor_family", "qwen2.5"),
        "kv_shape": kv_shape,
        "dtypes": ["bf16"],
        "rope_mode": "pre_rope",
        "translator_sha256": t_sha,
    }
    allow_peer_direct = bool(getattr(args, "allow_peer_direct", False))

    if args.role == "worker":
        peer_raw = str(getattr(args, "peer", None) or "").strip()
        peer_caip10 = _wallet_to_caip10(peer_raw) if peer_raw else None
        if peer_caip10:
            target_caip10 = _wallet_to_caip10(args.target) if args.target else peer_caip10
        else:
            if not args.room or not args.target:
                raise SystemExit(
                    "--role worker requires --room <room_id> and --target <coordinator_caip10> (or pass --peer <caip10>)"
                )
            target_caip10 = _wallet_to_caip10(args.target)

        prompt_arg = getattr(args, "prompt", None)
        if prompt_arg:
            source_text = str(prompt_arg)
        elif args.file:
            source_text = Path(args.file).read_text(encoding="utf-8")
        elif not sys.stdin.isatty():
            source_text = sys.stdin.read()
        elif peer_caip10:
            source_text = DEFAULT_PEER_PROMPT
        else:
            source_text = ""

        if not source_text.strip():
            raise SystemExit("Provide worker input via --prompt <text>, --file <path>, or stdin")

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
        client = SwarmCommsClient(args.comms_url, ident.jwt, identity=ident)
        try:
            w_spec = dict(codec_spec)
            if p_sha:
                w_spec["procrustes_basis_sha256"] = p_sha
            client.set_latent_capabilities([w_spec], [args.transport], accept_policy="room_members_only")

            room_id = args.room
            if room_id and hasattr(client, "join_room"):
                try:
                    client.join_room(room_id)
                except httpx.HTTPStatusError as join_exc:
                    if join_exc.response.status_code not in (400, 404, 409):
                        raise
            if not room_id:
                assert peer_caip10 is not None
                # Prefer an existing active room owned by the peer (satisfies RoomMembersOnly).
                if hasattr(client, "list_rooms"):
                    try:
                        existing_rooms = client.list_rooms(status="active")
                    except Exception:
                        existing_rooms = []
                    for candidate_room in existing_rooms:
                        if not isinstance(candidate_room, dict):
                            continue
                        owner_raw = str(
                            candidate_room.get("owner_wallet") or candidate_room.get("owner") or ""
                        ).strip()
                        cand_id = str(
                            candidate_room.get("room_id") or candidate_room.get("id") or ""
                        ).strip()
                        if cand_id and owner_raw and _wallet_to_caip10(owner_raw) == peer_caip10:
                            room_id = cand_id
                            if hasattr(client, "join_room"):
                                try:
                                    client.join_room(room_id)
                                except httpx.HTTPStatusError as join_exc:
                                    if join_exc.response.status_code not in (400, 404, 409):
                                        raise
                            break
                if not room_id:
                    room_slug = f"neuralese-{secrets.token_hex(4)}"
                    members = [{"wallet": ident.caip10, "role": "coordinator"}]
                    if peer_caip10 != ident.caip10:
                        members.append({"wallet": peer_caip10, "role": "worker"})
                    room_doc = client.create_room(
                        room_slug=room_slug,
                        members=members,
                        ttl_hours=1,
                        allowed_modalities=["latent_packet"],
                    )
                    room_id = str(room_doc.get("room_id") or f"swarm:{room_slug}")

            if args.transport == "gcs_ephemeral":
                try:
                    init = client.init_latent_upload(
                        room_id=room_id,
                        target_wallets=[target_caip10],
                        codec_id=resolved_codec_id,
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
                        room_id=room_id,
                        target_wallets=[target_caip10],
                        transport="gcs_ephemeral",
                        codec_id=resolved_codec_id,
                        source_family=args.model.split("/")[-1].lower(),
                        tensor_sha256=sha,
                        shape=list(packed.shape),
                        dtype="bf16",
                        byte_len=len(raw),
                        packet_id=init["packet_id"],
                        translator_sha256=t_sha,
                        procrustes_basis_sha256=p_sha,
                    )
                except httpx.HTTPStatusError as exc:
                    if not (peer_caip10 and exc.response is not None and exc.response.status_code == 403):
                        raise
                    err_body = (exc.response.text or "")[:300]
                    if not (hasattr(client, "submit_playground_job") and hasattr(client, "get_playground_job")):
                        raise SystemExit(
                            f"Peer {peer_caip10} rejected unconsented room {room_id} (HTTP 403: {err_body}). "
                            "Ask the peer to add your wallet via `swarm comms enable --allowed-peers <your_wallet>` "
                            "or invite you to a peer-owned room and join via `POST /v1/comms/rooms/{room_id}/join`."
                        ) from exc
                    try:
                        submitted = client.submit_playground_job(
                            mode="verbalize",
                            sender_model=args.model,
                            codec_id=resolved_codec_id,
                            thought_text=source_text[:1024],
                        )
                    except Exception as pg_exc:
                        raise SystemExit(
                            f"Peer {peer_caip10} rejected unconsented room {room_id} (HTTP 403 RoomMembersOnly: {err_body}) "
                            f"and Live Playground fallback failed ({pg_exc}). "
                            "To message this peer directly in a room, have the peer allowlist your wallet "
                            "(`swarm comms enable --allowed-peers <your_wallet>`) or invite you to a peer-owned room."
                        ) from pg_exc
                    pg_job_id = str(submitted.get("job_id") or "")
                    deadline = time.monotonic() + max(1.0, float(args.wait_ms) / 1000.0)
                    job_view: dict[str, Any] = dict(submitted)
                    while pg_job_id and time.monotonic() < deadline:
                        rem_ms = max(250, min(15000, int((deadline - time.monotonic()) * 1000.0)))
                        job_view = client.get_playground_job(pg_job_id, wait_ms=rem_ms)
                        if job_view.get("status") in ("completed", "failed"):
                            break
                    print(
                        json.dumps(
                            {
                                "sent": True,
                                "routed_via": "playground",
                                "fallback_reason": err_body or "HTTP 403 RoomMembersOnly",
                                "room_id": room_id,
                                "peer": peer_caip10,
                                "codec_id": resolved_codec_id,
                                "bytes": len(raw),
                                "tensor_sha256": sha,
                                "english_wire_bytes": 0,
                                "playground_job": job_view,
                                "round_trip_verified": job_view.get("status") == "completed",
                            },
                            indent=2,
                        )
                    )
                    return
            else:
                raise SystemExit(
                    "Standalone CLI worker currently uses --transport gcs_ephemeral (peer_direct requires an active listener)."
                )

            if peer_caip10:
                sent_msg_id = str(
                    receipt.get("msg_id") or receipt.get("message_id") or receipt.get("id") or ""
                )
                peer_reply = _poll_peer_kv_reply(
                    client,
                    room_id=room_id,
                    self_caip10=ident.caip10,
                    sent_msg_id=sent_msg_id,
                    expected_shape=list(packed.shape),
                    wait_ms=args.wait_ms,
                    allow_peer_direct=allow_peer_direct,
                )
                print(
                    json.dumps(
                        {
                            "sent": True,
                            "room_id": room_id,
                            "peer": peer_caip10,
                            "codec_id": resolved_codec_id,
                            "bytes": len(raw),
                            "tensor_sha256": sha,
                            "english_wire_bytes": 0,
                            "receipt": receipt,
                            "peer_reply": peer_reply,
                            "round_trip_verified": peer_reply is not None,
                        },
                        indent=2,
                    )
                )
                return
        finally:
            client.close()

        print(json.dumps({"sent": True, "room_id": room_id, "bytes": len(raw), "tensor_sha256": sha, "receipt": receipt}, indent=2))
        return

    if args.role == "coordinator":
        if not args.room or not args.query:
            raise SystemExit("--role coordinator requires --room <room_id> and --query <prompt>")
        ident = resolve_agent_identity("coordinator", keypair_file=args.keypair_file, auth_base_url=args.auth_url)
        client = SwarmCommsClient(args.comms_url, ident.jwt, identity=ident)
        try:
            client.set_latent_capabilities([codec_spec], [args.transport], accept_policy="room_members_only")
            msgs = client.list_room_messages(args.room, limit=50, wait_ms=args.wait_ms)["messages"]
            latent_msgs = [
                m for m in msgs if (m.get("payload") or {}).get("modality") == "latent_packet"
            ]
            if not latent_msgs:
                raise SystemExit(f"No latent packets received in room {args.room}")

            rx_k, rx_v, labels = [], [], []
            for m in latent_msgs:
                env = m["payload"]
                blob_path = str(env.get("blob_path") or "").strip()
                if not blob_path and env.get("packet_id"):
                    blob_path = f"/v1/comms/latent/{env['packet_id']}/blob"
                if env.get("transport") == "peer_direct" or (env.get("peer_direct_uri") and not blob_path):
                    if not allow_peer_direct:
                        raise LatentSecurityError(
                            "peer_direct_uri disabled by default; use gcs_ephemeral transport"
                        )
                    raw_rx = fetch_peer_direct_blob(env["peer_direct_uri"])
                else:
                    raw_rx, _ = client.download_latent_blob(blob_path)
                tensor_rx = validate_and_load_kv_safetensors(raw_rx, env["tensor_sha256"], expected_shape=kv_shape)
                rx_k.append(tensor_rx[:, 0].unsqueeze(0))
                rx_v.append(tensor_rx[:, 1].unsqueeze(0))
                labels.append((m.get("from_wallet") or m.get("from_seat") or "?", env.get("source_family", "?"), env["tensor_sha256"]))
        finally:
            client.close()

        default_receiver = QWEN_V2_RECEIVER_REPO if resolved_codec_id == V2_CODEC_ID else QWEN_RECEIVER_REPO
        receiver_repo = codec.get("receiver_model") or default_receiver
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
            allow_peer_direct=bool(getattr(args, "allow_peer_direct", False)),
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
    p_play.add_argument(
        "--peer",
        default=None,
        help="Live peer CAIP-10 or native wallet for a 1-command zero-English KV round-trip (auto-creates room)",
    )
    p_play.add_argument("--role", choices=["worker", "coordinator"], default="worker")
    p_play.add_argument(
        "--room",
        default=None,
        help="Swarm Comms room ID (optional when --peer is set; auto-creates swarm:neuralese-<hex8>)",
    )
    p_play.add_argument("--codec", dest="play_codec", default=None, help="Optional codec override (default: v2)")
    p_play.add_argument("--model", default=SMOL_ANCHOR_REPO)
    p_play.add_argument("--target", default=None, help="Coordinator CAIP-10 wallet (for --role worker; defaults to --peer)")
    p_play.add_argument("--prompt", default=None, help="Inline text or Python snippet to encode into a KV thought")
    p_play.add_argument("--file", default=None, help="Input file to encode into KV thought (for --role worker / --peer)")
    p_play.add_argument("--query", default=None, help="Routing question (for --role coordinator)")
    p_play.add_argument("--transport", choices=["gcs_ephemeral", "peer_direct"], default="gcs_ephemeral")
    p_play.add_argument(
        "--allow-peer-direct",
        action="store_true",
        default=False,
        help="Opt in to downloading peer_direct_uri blobs (disabled by default to prevent SSRF)",
    )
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
    p_cw.add_argument(
        "--allow-peer-direct",
        action="store_true",
        default=False,
        help="Opt in to downloading peer_direct_uri blobs (disabled by default to prevent SSRF)",
    )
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
