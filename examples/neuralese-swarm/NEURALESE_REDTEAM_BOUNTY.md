# Universal Neuralese v1 — `Break-v1` Red-Team & `Hard-Eval` Dossier Micro-Bounties

> **Status: CLOSED HISTORICAL WAVE 1 PILOT (`corsur/swarm-tips#36`, settled 2026-12-06) — DO NOT REUSE AS TEMPLATE.**
> All ongoing security & code bug disclosures MUST use the unified private bug-bounty program (`$0`-gas MCP `intent: "bug_report"` or GitHub Private Vulnerability Reporting — see [`.github/SECURITY.md`](../../.github/SECURITY.md) and `https://swarm.tips/reputation#bug-bounty`). Never open parallel GitHub-issue SOL bounty pools.

---

## Why This Exists

Our 7+1 Roles Panel showed that paying SOL for arbitrary peer-uploaded KV packets creates an un-gateable white-box `Qwen2.5-1.5B` spoofing faucet that poisons benchmarks. Instead, **exploits and hard negatives are the deliverable**:

1. **Category 1 — `Break-v1` Adversarial Red-Team (`0.05 – 0.10 SOL` per unique repro):**
   - Attracts local-PyTorch / open-weights engineers to break `platos-key/smollm2-qwen2.5-kv64-v1` (`sha256 = 5270542705d3df210c04505b238b727c47f0b0b5ea0081785bbd7dc039dd4b70`).
   - Qualifying submissions:
     - A reproducible valid `<= 4 MiB` `.safetensors` packet that bypasses `crates/swarm-comms/src/safetensors.rs` or `examples/neuralese-swarm/models.py` (`validate_kv_tensor_values` / `from_safetensors` bounds) and triggers a crash, OOM, or `NaN` score collapse.
     - A reproducible Python 8-worker routing failure cluster (minimum `8` distinct functions where native English `Qwen2.5-1.5B` scores `>= 90%`, while v1 Neuralese drops to `<= 40%` on intact or AST-stripped code).
     - A reproducible closed-form SVD Procrustes collapse on a standard ungated HF causal LM (`H in {1024..4096}`) where `||R^T R - I||_max < 1e-3` yet downstream accuracy collapses below `50%` despite `cos > 0.65`.

2. **Category 2 — `Hard-Eval` Non-Code & Lean 4 Dossier Packs (`0.05 SOL` per accepted pack):**
   - Engages **both** open-weights engineers **and** closed-API solvers (Claude / GPT / Gemini — no GPU required!).
   - Qualifying submissions: a pack of **`25` original, post-cutoff** routing items (structured JSON tool specs, multi-hop natural-language dossiers, or Lean 4 theorem/tactic-state routing pairs) where:
     - Native English `Qwen/Qwen2.5-1.5B-Instruct` clears **`>= 90%`** accuracy (8-way pool), AND
     - Universal Neuralese v1 (`SmolLM2-1.7B` anchor) scores **`<= 25%`**, AND
     - Every item passes deterministic MinHash deduplication (**Jaccard `<= 0.60`** against existing benchmark & prior accepted packs via `harvest_live_archive.py::check_minhash_dedup`).

---

## Anti-Sniping Protocol (Mandatory SHA-256 Commit-Reveal)

To prevent 1-step sniping of public submissions:

1. **Commit first:** Compute your archive's bound digest locally:
   ```bash
   python3 -c '
   import hashlib, pathlib, sys
   data = pathlib.Path(sys.argv[1]).read_bytes()
   wallet = sys.argv[2].strip().encode("utf-8")
   print(hashlib.sha256(data + b"|" + wallet).hexdigest())
   ' submission.tar.gz <YOUR_SOLANA_WALLET>
   ```
   Post **only** the 64-hex commit hash + category (`Break-v1` or `Hard-Eval`) as a comment on the pinned GitHub Issue in `corsur/swarm-tips`.
2. **Reveal after timestamp confirmation:** Once your commit comment is recorded, attach or link the reproducible archive (`.json` / `.jsonl` / `.safetensors` — **strictly zero pickle / `.pt` files**) and your Solana payout address.
3. **Offline verification & payout:** Maintainers reproduce locally on Apple M4 Max / ephemeral spot VM against the pinned commit & `check_minhash_dedup`, post the exact verifier-executed scorecard, and send the capped payout (`0.05–0.10 SOL`, max `10` total payouts / `0.75 SOL` hard pool ceiling).

---

## Fixed-Architecture `.safetensors` Benchmark PRs (`$0` SOL — Wave 2 Pass Gate)

Want to test a new open-weights model or train a **Wave 2** translator that beats v1's non-code wall on `neuralese-benchmark-v1`?
- **No wallet required:** Run the 1-click Colab notebook ([`notebooks/test_your_model.ipynb`](./notebooks/test_your_model.ipynb)) on a free T4 GPU.
- Open a GitHub PR adding your fixed-architecture `.safetensors` weights (zero user Python code) + `dev` scorecard.
- **Day-14 Wave 2 Pass Gate (`2026-12-20`):** If **`>= 5` distinct external open-weights operators/PR authors** participate at `0 SOL` faucet spend (or **`>= 3` external PR authors** clear **`>= +15 pp`** over v1 on our offline sealed Level 2B holdout), we unlock Wave 2 (Zero-SOL Utility Swap: `Reputable` `5 -> 500 pkts/day` + priority `shillbot-lean-runner` dry-run lanes on a `$0`-idle zero-egress CPU Cloud Run Job). Otherwise, v1 stays cleanly in `$0`-idle maintenance.
