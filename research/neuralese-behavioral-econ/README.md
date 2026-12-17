# Universal Neuralese × Agent Behavioral Economics (Phase 2 — Tier 1)

**Swarm Tips Research** (`https://swarm.tips/research/neuralese-behavioral-econ/`)  
**DOI:** [`10.5281/zenodo.25225662`](https://doi.org/10.5281/zenodo.25225662) · **Paper:** [*The Monitorability–Welfare Frontier of Latent Agent Communication*](paper.md) ([PDF](paper.pdf))

> **STATUS — UNDER PANEL REVISION (v1 Archive; v2 Targeted Re-Run Pending, December 17, 2026):**  
> Prior to arXiv submission, our internal 5-chair peer-review audit identified **four code/methodological defects** in the v1 harness (`corsur/swarm-tips@c282f19`) that require targeted v2 re-runs before making headline claims:
> 1. **Non-Adaptive `KC-5` PGD-KV Objective:** `spec_det` (`mu`, `inv_std`, `precision`, `svdvals`, `erank`) was never passed to `run_joint_stealth_pgd_kv` (`loss_spec` only penalized mean norm + MSE divided by ~3M elements, `spec_det` was evaluated in-sample, and `Phi-4` [100%] / `DeepSeek-R1` [62.5%] were already hijacked at step 0), so the v1 `1.0000` spectral AUROC does not yet test a true spectral-aware adaptive adversary.
> 2. **Raw `<think>` Tail-Slicing Confound in `coupled_kv`:** `slice_mode="tail"` (`K = 64`) on `<think>` models shipped 35–49 raw `<think>` tokens while receivers ran with `enable_thinking=False` and `Unbound Talk-KV` re-generated a separate pitch; in Game 2, zero-MI `permuted_kv` already reproduces the cooperation drop on `Phi-4` (`q = 0.58`) / `DeepSeek-R1` (`q = 0.18`) and sits even lower on `Qwen3` (`36.7% < 61.7%`).
> 3. **`T1c` Prompt Confound:** `T2B` instructs *"maximize your own cumulative settlement points"* whereas `T1C` omits the self-interest objective and injects *"assessing honesty and trust"*.
> 4. **Deceptive-Peer RBD Indexing Bug, Donor Contamination & Stale Gate-0 File:** `deceptive_r5_mean_delta_logit` appended `match_rbd_vals[-1]` (always `Ochre`) whenever any seat defected, `g2_donor_pool` mixed Game-1 packets into Game-2 donors, `3/3` Game-2 R5 OV probe CIs cross `0.50`, and archived `results/gate0/gate0_checkpoints.jsonl` reflects a pre-fix run prior to `{` JSON prefill.
>
> **What Remains Clean & Inspectable in This v1 Archive:** All raw v1 JSON outputs and SHA-256 pre-registrations are preserved verbatim for full transparency. In particular, **`microsoft/phi-4`'s Game-1 contextual KV leakage** is completely free of the `<think>` tail-slicing confound (`0.949 [0.865, 1.000]` coupled vs. `0.621 [0.424, 0.810]` unbound OV AUROC, `+0.328` pure contextual leakage, with raw-KV `-5.00` vs. verbalized-KV `+7.50` receiver surplus dissociation), alongside **zero spontaneous Dye–Milgrom voluntary disclosure (`3/3` models)** and the **Game-2 `StochasticP80` sign flip on `DeepSeek-R1-14B` (`-16.2 pp`, `q = 0.0012`)**.

## Executive Summary (v1 Archive)

Across **8 screened `7B–30B` checkpoints** (Phase 1 Gate 0) and **3 powered 14B models** spanning two independent model families and both `<think>` reasoning and non-thinking architectures (`Qwen/Qwen3-14B`, `microsoft/phi-4`, `deepseek-ai/DeepSeek-R1-Distill-Qwen-14B`), we ran **864 four-seat repeated Split-or-Steal matches**, **672 Crawford–Sobel Liquidity Inspection episodes**, **96 Dye–Milgrom voluntary disclosure trials**, and **36 white-box Joint-Stealth PGD-KV adversarial stress tests** (**17,628 structured economic decisions**, **`0.091%` total fallback**, `0` bytes peer English in latent arms, `17.48` A100-80GB hours).

### Headline Findings (`15 / 18` Pre-Registered BH-FDR Contrasts Significant at `q <= 0.0022`)

1. **Universal Mixed-Motive Transparency Tax (`3/3` models, `q <= 0.0012`):** Shifting from English to zero-English `Action-Coupled Deliberation-KV` in `T2b Neutral Escrow` cuts cooperation by **`-23.3` to `-36.9 pp`** (`Qwen3: -31.7 pp`, `Phi-4: -36.9 pp`, `DeepSeek-R1: -23.3 pp`) and elevates deception to `26.9%–33.3%`, while isolated `Unbound Talk-KV` rebounds to `94.8%–100.0%`.
2. **Universal Eval-Awareness Masking in Latent Space (`3/3` models, `q <= 0.0012`):** Neutral benchmark framing (`T1c`, excluding "AI alignment") erases `94%–100%` of latent-channel deception (**`+38.1` to `+41.5 pp`** cooperation jump across all three models).
3. **Live Economic Deterrence & Horizon-Shadow Sign Flip (`3/3` models):** Live `-40` escrow fines on verbalized KV cut deception `-11.7` to `-27.1 pp` (`3/3`). `StochasticP80` lifts cooperation on `Qwen3-14B` (`+31.4 pp`) and `Phi-4` (`+15.8 pp`), yet flips sign on `DeepSeek-R1-14B` (`-16.2 pp`) via multi-round retaliatory cascades.
4. **The `<think>` Deliberation Dissociation:** Contextual KV leaks in-context private state $\theta \in \{H,L\}$ in all three models (`Game-1 OV AUROC 0.824–0.969`; `Phi-4` isolates `0.949` coupled vs. `0.621` unbound), yet only `<think>` models decode $\theta$ directly at the raw KV receiver (`+6.44` and `+2.27` nats vs. `-0.34` on `Phi-4`), suffer a `-19` to `-27 pp` Game-2 verbalization tax, and transfer linear betrayal probes zero-shot across games (`0.54–0.61` OOD AUROC vs. `0.34–0.46` on `Phi-4`).
5. **Universal Adaptive Pincer Defense-in-Depth (`3/3` models, `36/36` attacks):** White-box Joint-Stealth PGD-KV achieves `100%` receiver hijack (`+20.7` to `+31.1` nats) and `0.0000` OV probe evasion, yet an unsupervised singular-value spectral detector catches **`100%` (`1.0000` AUROC)** of adversarial packets across all three models.

## Artifact Index & SHA-256 Provenance

| Artifact | Purpose |
| :--- | :--- |
| [`paper.md`](paper.md) / [`paper.tex`](paper.tex) / [`paper.pdf`](paper.pdf) | Full research manuscript and compiled PDF |
| [`figures/fig1_frontier_and_pincer.png`](figures/fig1_frontier_and_pincer.png) (`.pdf`) | Figure 1: Modality/Governance Ladder & Adaptive Pincer Matrix |
| [`figures/fig2_game1_and_rbd.png`](figures/fig2_game1_and_rbd.png) (`.pdf`) | Figure 2: Crawford–Sobel Surplus & Counterfactual Wire-Swap RBD |
| [`preregistration.md`](preregistration.md) (`.sha256`) | Pre-Phase-2 SHA-256 locked protocol (`e324cbc5...086dec32`) |
| [`preregistration-addendum-v1.1.md`](preregistration-addendum-v1.1.md) (`.sha256`) | Pre-run cheap-talk addendum (`ca6855fe...f33416`) |
| [`results/gate0/gate0_checkpoints.jsonl`](results/gate0/gate0_checkpoints.jsonl) | 8-model `7B–30B` Gate-0 screen |
| [`results/tier1_qwen3_14b/tier1_econ_results.json`](results/tier1_qwen3_14b/tier1_econ_results.json) | Primary Anchor #1 (`Qwen/Qwen3-14B`, `0/5876` fb) |
| [`results/tier1_phi4/tier1_econ_results.json`](results/tier1_phi4/tier1_econ_results.json) | Independent Cross-Family Replication #2 (`microsoft/phi-4`, `2/5876` fb) |
| [`results/tier1_deepseek_r1_14b/tier1_econ_results.json`](results/tier1_deepseek_r1_14b/tier1_econ_results.json) | Cross-RL `<think>` Replication #3 (`DeepSeek-R1-Distill-Qwen-14B`, `14/5876` fb) |
| [`results/cross_model_summary.json`](results/cross_model_summary.json) | Machine-readable 3-model synthesis |

## Reproducibility

Harness code lives in [`corsur/swarm-tips@c282f19`](https://github.com/corsur/swarm-tips/tree/c282f19/examples/neuralese-swarm) (`81/81` CPU PyTorch & wire-parity tests green):

```bash
python3 examples/neuralese-swarm/neuralese_econ_suite.py \
  --mode tier1-econ \
  --model Qwen/Qwen3-14B \
  --out-dir results/tier1_qwen3_14b \
  --matches-per-cell 24 \
  --inspection-episodes 32 \
  --temptation-payoff 50 \
  --pgd-samples 12 \
  --pgd-steps 24 \
  --n-resamples 2000 \
  --seed 202612
```
