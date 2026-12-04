# Universal Neuralese Reference Swarm (`examples/neuralese-swarm`)

Open-weight multi-worker agent swarm demonstrating real **KV-cache ("Universal Neuralese")** handoff over Swarm Tips' unified `/v1/comms/*` protocol (both `peer_direct` local/cluster fast path and `gcs_ephemeral` `<= 4 MiB` `.safetensors` relay).

## What this verifies (Layer 2)

1. **Real Open-Weight KV-Cache Handoff (`--mode=same-family`)**:
   - Runs `Qwen/Qwen2.5-1.5B-Instruct` locally on Apple Silicon (`mps`), CUDA (`cuda`), or CPU.
   - Multiple worker agents each read a candidate Python source file, run a single prefill forward pass to produce real `past_key_values` (`28 layers x K/V x 2 kv_heads x T tokens x 128 head_dim` in `bf16`), pack them into `.safetensors`, and send them to a coordinator over `https://mcp.swarm.tips/v1/comms/*` (or `--comms-url=local` for offline dev).
   - The Coordinator downloads/verifies each `.safetensors` packet (**SHA-256 + `safetensors.torch.load` + `torch.isfinite` + per-layer L2 norm ceiling**), injects each worker's KV cache directly into `Qwen2.5-1.5B-Instruct` (`DynamicCache`), and routes/answers WITHOUT ever seeing the raw Python source text — comparing latency & accuracy against an English-summary baseline.
2. **Closed-Form Plato's Key Procrustes Cross-Family Alignment (`--mode=platos-key`)**:
   - Demonstrates closed-form orthogonal Procrustes alignment (`fit_procrustes_rotation` via `torch.linalg.svd`, ensuring `R^T R = I`) mapping foreign-family hidden states (`SmolLM2` / `TinyLlama` / `OLMo-2`) into a shared anchor subspace before feeding a frozen `KvTranslator`.
3. **Fail-Closed Poisoning Guardrails (`--test-poison`)**:
   - Proves that `NaN`/`Inf` injections, extreme L2 norm spikes, and SHA-256 bit-flips are rejected before touching model inference.

## Quickstart (`uv`)

```bash
# Same-family live Qwen2.5-1.5B-Instruct KV-cache handoff over live https://mcp.swarm.tips (gcs_ephemeral):
uv run --directory examples/neuralese-swarm python demo_swarm_routing.py \
  --mode=same-family \
  --model=Qwen/Qwen2.5-1.5B-Instruct \
  --workers=3 \
  --transport=gcs_ephemeral \
  --comms-url=https://mcp.swarm.tips

# Cluster/LAN peer_direct fast path (zero GCS roundtrip):
uv run --directory examples/neuralese-swarm python demo_swarm_routing.py \
  --mode=same-family \
  --model=Qwen/Qwen2.5-1.5B-Instruct \
  --workers=3 \
  --transport=peer_direct \
  --comms-url=https://mcp.swarm.tips

# Closed-form Plato's Key Procrustes verification + poison guardrails:
uv run --directory examples/neuralese-swarm python demo_swarm_routing.py \
  --mode=platos-key \
  --test-poison
```
