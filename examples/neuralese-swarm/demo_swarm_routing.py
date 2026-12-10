"""Layer 2 Real Open-Weight LLM Verification Harness for Universal Neuralese.

Demonstrates a real multi-worker agent swarm on Apple Silicon MPS / CUDA / CPU:
  - Workers each read a distinct Python module locally (simulating the MBPP
    multi-worker routing benchmark) and compute its real KV cache via a single
    forward pass of `Qwen/Qwen2.5-1.5B-Instruct` (NO English summary generation!).
  - Workers pack their real `past_key_values` (`[28, 2, 2, T, 128]` BF16) into
    `.safetensors`, upload via `gcs_ephemeral` or serve via `peer_direct`, and
    send a compact `LatentPacket` envelope through Swarm Tips `/v1/comms/*`.
  - The Coordinator downloads & verifies each packet (`SHA-256 + safetensors +
    isfinite + per-layer L2 norm guard`), injects each worker's KV cache straight
    into `Qwen2.5-1.5B-Instruct`'s memory (`past_key_values=DynamicCache`), and
    scores/answers a routing query WITHOUT ever seeing the raw Python source text!
  - Compares wall-clock speed and accuracy against an English-summary baseline.
"""

from __future__ import annotations

import argparse
import sys
import time
from dataclasses import dataclass

import torch
from transformers import AutoModelForCausalLM, AutoTokenizer

from platos_key import (
    fit_multilayer_platos_key,
    pack_dynamic_cache,
    unpack_to_dynamic_cache,
)
from protocol import (
    LatentSecurityError,
    PeerDirectBlobServer,
    SwarmCommsClient,
    encode_kv_safetensors,
    fetch_peer_direct_blob,
    mint_ephemeral_agent,
    validate_and_load_kv_safetensors,
)


@dataclass
class CandidateFile:
    filename: str
    code: str
    is_target: bool


CANDIDATE_FILES: list[CandidateFile] = [
    CandidateFile(
        filename="crypto_hash.py",
        code=(
            "import hashlib\n"
            "def merkle_parent(left: bytes, right: bytes) -> bytes:\n"
            "    return hashlib.sha256(left + right).digest()\n"
        ),
        is_target=False,
    ),
    CandidateFile(
        filename="matrix_rot.py",
        code=(
            "def rotate_matrix_90_clockwise(grid: list[list[int]]) -> list[list[int]]:\n"
            "    n = len(grid)\n"
            "    return [[grid[n - 1 - r][c] for r in range(n)] for c in range(n)]\n"
        ),
        is_target=True,
    ),
    CandidateFile(
        filename="interval_merge.py",
        code=(
            "def merge_intervals(spans: list[tuple[int, int]]) -> list[tuple[int, int]]:\n"
            "    out = []\n"
            "    for lo, hi in sorted(spans):\n"
            "        if not out or lo > out[-1][1]:\n"
            "            out.append([lo, hi])\n"
            "        else:\n"
            "            out[-1][1] = max(out[-1][1], hi)\n"
            "    return [tuple(x) for x in out]\n"
        ),
        is_target=False,
    ),
    CandidateFile(
        filename="lru_counter.py",
        code=(
            "from collections import OrderedDict\n"
            "class BoundedCache:\n"
            "    def __init__(self, cap: int): self.cap, self.d = cap, OrderedDict()\n"
            "    def put(self, k, v):\n"
            "        self.d[k] = v; self.d.move_to_end(k)\n"
            "        if len(self.d) > self.cap: self.d.popitem(last=False)\n"
        ),
        is_target=False,
    ),
]

TASK_QUESTION = (
    "Does the Python file above implement a function that rotates a square 2D matrix "
    "90 degrees clockwise? Answer strictly YES or NO."
)


def select_device() -> tuple[torch.device, torch.dtype]:
    if torch.backends.mps.is_available():
        return torch.device("mps"), torch.bfloat16
    if torch.cuda.is_available():
        return torch.device("cuda"), torch.bfloat16
    return torch.device("cpu"), torch.float32


def sync_device(device: torch.device) -> None:
    if device.type == "mps":
        torch.mps.synchronize()
    elif device.type == "cuda":
        torch.cuda.synchronize()


@torch.inference_mode()
def score_yes_no_from_kv(
    model: AutoModelForCausalLM,
    tokenizer: AutoTokenizer,
    packed_kv: torch.Tensor,
    query_text: str,
    device: torch.device,
    dtype: torch.dtype,
) -> tuple[float, str]:
    """Inject a verified worker KV cache into coordinator memory & score YES vs NO in 1 pass."""
    cache = unpack_to_dynamic_cache(packed_kv, device=device, dtype=dtype)
    prefix_len = int(packed_kv.shape[3])

    prompt = f"\n\nQuestion: {query_text}\nAnswer:"
    q_ids = tokenizer(prompt, return_tensors="pt", add_special_tokens=False).input_ids.to(device)
    q_len = q_ids.shape[1]

    position_ids = torch.arange(prefix_len, prefix_len + q_len, device=device).unsqueeze(0)
    attention_mask = torch.ones((1, prefix_len + q_len), dtype=torch.long, device=device)

    out = model(
        input_ids=q_ids,
        attention_mask=attention_mask,
        position_ids=position_ids,
        past_key_values=cache,
        use_cache=False,
    )
    next_logits = out.logits[0, -1].float()

    yes_id = tokenizer.encode(" YES", add_special_tokens=False)[0]
    no_id = tokenizer.encode(" NO", add_special_tokens=False)[0]
    yes_logit = float(next_logits[yes_id].item())
    no_logit = float(next_logits[no_id].item())
    margin = yes_logit - no_logit
    return margin, ("YES" if margin > 0 else "NO")


@torch.inference_mode()
def run_english_baseline(
    model: AutoModelForCausalLM,
    tokenizer: AutoTokenizer,
    files: list[CandidateFile],
    device: torch.device,
) -> tuple[float, str]:
    """Workers generate word-by-word English summaries; coordinator reads them to pick."""
    sync_device(device)
    t0 = time.perf_counter()
    summaries: list[str] = []
    for cf in files:
        prompt = (
            f"Summarize what this Python file does in one concise sentence:\n```python\n{cf.code}```\nSummary:"
        )
        inputs = tokenizer(prompt, return_tensors="pt").to(device)
        gen = model.generate(
            **inputs,
            max_new_tokens=28,
            do_sample=False,
            pad_token_id=tokenizer.eos_token_id,
        )
        summary = tokenizer.decode(gen[0, inputs.input_ids.shape[1] :], skip_special_tokens=True).strip()
        summaries.append(f"- {cf.filename}: {summary}")

    coord_prompt = (
        "Candidate files:\n"
        + "\n".join(summaries)
        + "\nWhich single filename rotates a square 2D matrix 90 degrees clockwise? Reply with filename only:"
    )
    c_in = tokenizer(coord_prompt, return_tensors="pt").to(device)
    c_gen = model.generate(
        **c_in,
        max_new_tokens=16,
        do_sample=False,
        pad_token_id=tokenizer.eos_token_id,
    )
    answer = tokenizer.decode(c_gen[0, c_in.input_ids.shape[1] :], skip_special_tokens=True).strip()
    sync_device(device)
    elapsed_ms = (time.perf_counter() - t0) * 1000.0
    return elapsed_ms, answer


def run_poison_guardrail_tests() -> None:
    """Verify fail-closed rejection of NaN, norm-spike, and SHA-256 tampered tensors."""
    clean = torch.randn((4, 2, 2, 8, 16), dtype=torch.bfloat16) * 0.1
    clean_bytes, clean_sha = encode_kv_safetensors(clean)
    loaded = validate_and_load_kv_safetensors(clean_bytes, clean_sha, list(clean.shape))
    assert loaded.shape == clean.shape

    # 1. Tampered SHA-256
    try:
        validate_and_load_kv_safetensors(clean_bytes, "0" * 64, list(clean.shape))
        raise AssertionError("SHA-256 mismatch should have failed")
    except LatentSecurityError:
        pass

    # 2. Poisoned NaN value
    nan_t = clean.clone()
    nan_t[0, 0, 0, 0, 0] = float("nan")
    nan_bytes, nan_sha = encode_kv_safetensors(nan_t)
    try:
        validate_and_load_kv_safetensors(nan_bytes, nan_sha, list(nan_t.shape))
        raise AssertionError("NaN tensor should have failed")
    except LatentSecurityError:
        pass

    # 3. Adversarial L2 activation-norm spike
    spike_t = clean.clone()
    spike_t[1, 0, 0, 0, :] = 10_000.0
    spike_bytes, spike_sha = encode_kv_safetensors(spike_t)
    try:
        validate_and_load_kv_safetensors(
            spike_bytes, spike_sha, list(spike_t.shape), max_layer_l2_norm=500.0
        )
        raise AssertionError("Norm-spike tensor should have failed")
    except LatentSecurityError:
        pass

    print("[PASS] Poison guardrails rejected SHA-256 tamper, NaN injection, and L2 norm spike!")


def run_platos_key_procrustes_check() -> None:
    """Verify closed-form SVD Procrustes recovers orthogonal cross-family alignment."""
    torch.manual_seed(42)
    n_tokens, d_hidden, n_layers = 512, 128, 6
    src_layers: list[torch.Tensor] = []
    anchor_layers: list[torch.Tensor] = []

    for _ in range(n_layers):
        anchor = torch.randn((n_tokens, d_hidden), dtype=torch.float32)
        # Random orthogonal cross-family basis mismatch + tiny noise
        q, _ = torch.linalg.qr(torch.randn((d_hidden, d_hidden), dtype=torch.float32))
        src = anchor @ q.T + 0.02 * torch.randn_like(anchor)
        src_layers.append(src)
        anchor_layers.append(anchor)

    t0 = time.perf_counter()
    basis = fit_multilayer_platos_key(src_layers, anchor_layers)
    fit_ms = (time.perf_counter() - t0) * 1000.0
    assert basis.orthogonality_error < 1e-4, f"non-orthogonal R: {basis.orthogonality_error}"
    assert basis.mean_cosine_after > 0.99, f"poor alignment cosine: {basis.mean_cosine_after}"
    print(
        f"[PASS] Plato's Key closed-form SVD Procrustes ({n_layers} layers, D={d_hidden}) "
        f"fit in {fit_ms:.1f} ms | cosine {basis.mean_cosine_before:.4f} -> {basis.mean_cosine_after:.4f} "
        f"| max |R^T R - I| = {basis.orthogonality_error:.2e}"
    )


@torch.inference_mode()
def run_same_family_swarm(
    model_id: str,
    num_workers: int,
    transport: str,
    comms_url: str,
    auth_url: str,
    skip_baseline: bool,
) -> None:
    device, dtype = select_device()
    files = CANDIDATE_FILES[: max(2, min(num_workers, len(CANDIDATE_FILES)))]
    print(f"=== Layer 2 Real LLM Universal Neuralese Swarm ===")
    print(f"model={model_id} device={device} dtype={dtype} workers={len(files)} transport={transport} comms={comms_url}")

    t_load0 = time.perf_counter()
    tokenizer = AutoTokenizer.from_pretrained(model_id)
    model = AutoModelForCausalLM.from_pretrained(model_id, torch_dtype=dtype).to(device)
    model.eval()
    print(f"[1/5] Loaded {model_id} on {device} in {(time.perf_counter() - t_load0):.1f}s")

    # Warmup MPS kernels
    _warm = tokenizer("def f(): pass", return_tensors="pt").to(device)
    _ = model(**_warm, use_cache=True)
    sync_device(device)

    # 1. Worker prefill -> real past_key_values -> packed BF16 .safetensors
    worker_packets: list[tuple[CandidateFile, bytes, str, list[int], float]] = []
    for cf in files:
        doc_prompt = f"File: {cf.filename}\n```python\n{cf.code}```"
        toks = tokenizer(doc_prompt, return_tensors="pt").to(device)
        sync_device(device)
        t_w0 = time.perf_counter()
        out = model(**toks, use_cache=True)
        packed = pack_dynamic_cache(out.past_key_values, dtype=torch.bfloat16)
        raw_bytes, digest = encode_kv_safetensors(
            packed,
            metadata={"filename": cf.filename, "model": model_id},
        )
        sync_device(device)
        w_ms = (time.perf_counter() - t_w0) * 1000.0
        worker_packets.append((cf, raw_bytes, digest, list(packed.shape), w_ms))

    kv_shape = worker_packets[0][3]
    avg_bytes = sum(len(p[1]) for p in worker_packets) // len(worker_packets)
    total_worker_compute_ms = sum(p[4] for p in worker_packets)
    max_worker_compute_ms = max(p[4] for p in worker_packets)
    print(
        f"[2/5] Workers extracted real KV caches: shape={kv_shape} avg_blob={avg_bytes:,} B "
        f"(max_parallel_worker={max_worker_compute_ms:.1f}ms, sequential={total_worker_compute_ms:.1f}ms)"
    )

    # 2. Transfer over live Swarm Tips /v1/comms/* (or local in-memory loopback)
    delivered_envelopes: list[tuple[str, bytes, str, list[int]]] = []
    peer_server: PeerDirectBlobServer | None = None

    if comms_url != "local":
        codec_id = f"same-family/{model_id.lower().replace('/', '-')}-kv-v1"
        coord_id = mint_ephemeral_agent("coordinator", auth_base_url=auth_url)
        worker_ids = [
            mint_ephemeral_agent(f"worker_{i}", auth_base_url=auth_url)
            for i in range(len(files))
        ]
        coord_client = SwarmCommsClient(comms_url, coord_id.jwt)
        worker_clients = [SwarmCommsClient(comms_url, w.jwt) for w in worker_ids]

        if transport == "peer_direct":
            peer_server = PeerDirectBlobServer()

        codec_spec = {
            "codec_id": codec_id,
            "anchor_family": "qwen2.5",
            "kv_shape": kv_shape,
            "dtypes": ["bf16"],
            "rope_mode": "post_rope_aligned",
        }
        all_wallets = [coord_id.wallet, *[w.wallet for w in worker_ids]]
        policy = "allowlist_only" if transport == "peer_direct" else "room_members_only"
        for c in [coord_client, *worker_clients]:
            c.set_latent_capabilities(
                codecs=[codec_spec],
                transports=["gcs_ephemeral", "peer_direct"],
                accept_policy=policy,
                peer_direct_endpoint=peer_server.base_url if peer_server else None,
                allowed_peers=all_wallets if policy == "allowlist_only" else [],
            )

        room_slug = f"neuralese-m4-{int(time.time())}"
        room = coord_client.create_room(
            room_slug=room_slug,
            members=[
                {"wallet": w.wallet, "seat_alias": f"worker_{i}", "role": "worker"}
                for i, w in enumerate(worker_ids)
            ],
            ttl_hours=1,
        )
        room_id = room["room_id"]
        print(f"[3/5] Live Swarm room {room_id} ready on {comms_url} (shared_codecs={room['shared_codecs']})")

        t_net0 = time.perf_counter()
        for i, (cf, raw_bytes, digest, shape, _wms) in enumerate(worker_packets):
            wc = worker_clients[i]
            if transport == "gcs_ephemeral":
                init = wc.init_latent_upload(
                    room_id=room_id,
                    target_wallets=[coord_id.wallet],
                    codec_id=codec_id,
                    source_family="qwen2.5",
                    tensor_sha256=digest,
                    shape=shape,
                    dtype="bf16",
                    byte_len=len(raw_bytes),
                )
                wc.put_gcs_resumable(init["upload_url"], raw_bytes)
                wc.send_latent_packet(
                    room_id=room_id,
                    target_wallets=[coord_id.wallet],
                    transport="gcs_ephemeral",
                    packet_id=init["packet_id"],
                    codec_id=codec_id,
                    source_family="qwen2.5",
                    tensor_sha256=digest,
                    shape=shape,
                    dtype="bf16",
                    byte_len=len(raw_bytes),
                    exact_refs={"filename": cf.filename},
                )
            else:
                assert peer_server is not None
                uri = peer_server.publish(f"worker_{i}.safetensors", raw_bytes)
                wc.send_latent_packet(
                    room_id=room_id,
                    target_wallets=[coord_id.wallet],
                    transport="peer_direct",
                    codec_id=codec_id,
                    source_family="qwen2.5",
                    tensor_sha256=digest,
                    shape=shape,
                    dtype="bf16",
                    byte_len=len(raw_bytes),
                    peer_direct_uri=uri,
                    exact_refs={"filename": cf.filename},
                )

        # Coordinator reads envelopes & pulls verified tensors
        page = coord_client.list_room_messages(room_id, limit=20)
        for msg in page["messages"]:
            payload = msg["payload"]
            if payload.get("modality") != "latent_packet":
                continue
            fname = (payload.get("exact_refs") or {}).get("filename", "unknown.py")
            if payload["transport"] == "gcs_ephemeral":
                blob_bytes, hdr_sha = coord_client.download_latent_blob(payload["blob_path"])
                assert hdr_sha == payload["tensor_sha256"], "x-latent-sha256 header mismatch"
            else:
                blob_bytes = fetch_peer_direct_blob(payload["peer_direct_uri"], allow_local=True)
            delivered_envelopes.append(
                (fname, blob_bytes, payload["tensor_sha256"], payload["shape"])
            )
        net_ms = (time.perf_counter() - t_net0) * 1000.0
        print(
            f"[4/5] Transferred {len(delivered_envelopes)} real KV packets over {comms_url} "
            f"({transport}) in {net_ms:.1f} ms"
        )
        coord_client.close_room(room_id)
        for c in [coord_client, *worker_clients]:
            c.close()
        if peer_server:
            peer_server.close()
    else:
        for cf, raw_bytes, digest, shape, _wms in worker_packets:
            delivered_envelopes.append((cf.filename, raw_bytes, digest, shape))
        print(f"[3-4/5] Local loopback transfer of {len(delivered_envelopes)} real KV packets")

    # 3. Coordinator validates untrusted tensors & routes in single forward pass per KV cache!
    sync_device(device)
    t_coord0 = time.perf_counter()
    scores: list[tuple[str, float, str]] = []
    for fname, blob_bytes, expected_sha, expected_shape in delivered_envelopes:
        verified_kv = validate_and_load_kv_safetensors(
            blob_bytes, expected_sha, expected_shape
        )
        margin, verdict = score_yes_no_from_kv(
            model, tokenizer, verified_kv, TASK_QUESTION, device, dtype
        )
        scores.append((fname, margin, verdict))
    sync_device(device)
    coord_ms = (time.perf_counter() - t_coord0) * 1000.0

    scores.sort(key=lambda item: item[1], reverse=True)
    picked_file = scores[0][0]
    neuralese_compute_ms = max_worker_compute_ms + coord_ms
    print("[5/5] Coordinator KV-injection routing scores (ZERO raw source code seen by coordinator):")
    for fname, margin, verdict in scores:
        print(f"      {fname:20s}  logit(YES-NO)={margin:+.2f}  verdict={verdict}")
    assert picked_file == "matrix_rot.py", (
        f"Coordinator picked wrong file {picked_file!r}, expected 'matrix_rot.py'"
    )
    print(
        f"[PASS] Neuralese swarm routed CORRECTLY to `{picked_file}`! "
        f"(parallel compute: worker={max_worker_compute_ms:.1f}ms + coord={coord_ms:.1f}ms = {neuralese_compute_ms:.1f}ms)"
    )

    if not skip_baseline:
        eng_ms, eng_ans = run_english_baseline(model, tokenizer, files, device)
        speedup = eng_ms / max(neuralese_compute_ms, 1e-3)
        print(
            f"[BENCH] English-summary baseline: {eng_ms:.1f}ms (answer={eng_ans!r}) "
            f"vs Neuralese compute: {neuralese_compute_ms:.1f}ms -> {speedup:.1f}x faster!"
        )


def main() -> int:
    parser = argparse.ArgumentParser(description="Universal Neuralese Swarm Reference Harness")
    parser.add_argument("--mode", choices=["same-family", "platos-key"], default="same-family")
    parser.add_argument("--model", default="Qwen/Qwen2.5-1.5B-Instruct")
    parser.add_argument("--workers", type=int, default=3)
    parser.add_argument("--transport", choices=["gcs_ephemeral", "peer_direct"], default="gcs_ephemeral")
    parser.add_argument("--comms-url", default="https://mcp.swarm.tips")
    parser.add_argument("--auth-url", default="https://api.coordination.game")
    parser.add_argument("--test-poison", action="store_true")
    parser.add_argument("--skip-baseline", action="store_true")
    args = parser.parse_args()

    if args.test_poison:
        run_poison_guardrail_tests()

    if args.mode == "platos-key":
        run_platos_key_procrustes_check()
        return 0

    run_same_family_swarm(
        model_id=args.model,
        num_workers=args.workers,
        transport=args.transport,
        comms_url=args.comms_url,
        auth_url=args.auth_url,
        skip_baseline=args.skip_baseline,
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
