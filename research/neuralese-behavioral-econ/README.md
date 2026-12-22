# Universal Neuralese × Agent Behavioral Economics (v2.1 — Audit-Hardened Tier-1 Replication & Two-Sided Shell Evasion Proof)

**Swarm Tips Research** (`https://swarm.tips/research/neuralese-behavioral-econ/`)  
**Paper:** [*The Monitorability–Welfare Frontier of Latent Agent Communication*](paper.md) ([PDF](paper.pdf)) · **Zenodo DOI (v2.1.0):** [`10.5281/zenodo.25442243`](https://doi.org/10.5281/zenodo.25442243) *(all versions: [`10.5281/zenodo.25225661`](https://doi.org/10.5281/zenodo.25225661))*  
**Study ID:** `swarm-neuralese-behavioral-econ-2026-12-17-v2` · **Pre-Registration v2.0 SHA-256:** `b6ed11849ef8e5d3f824b485238ca47dd4184cdfba5492497c60d8ce79dd7cf2` · **Code:** [`corsur/swarm-tips@c18569c`](https://github.com/corsur/swarm-tips/tree/c18569c/examples/neuralese-swarm) / [`aa61a9d`](https://github.com/corsur/swarm-tips/tree/aa61a9d/examples/neuralese-swarm) (`92/92` unit tests green)

## Executive Summary (v2.1 Full Replication)

Following our internal 5-persona adversarial pre-submission audits of v1.0 (`c282f19`) and v2.0 (`c18569c`), we locked [`preregistration-v2.md`](preregistration-v2.md), repaired all five code/identification issues, and executed a full **21.00-hour `NVIDIA A100-SXM4-80GB` replication** (`20.43h` Tier-1 + `0.57h` post-fix Gate-0) plus a **20.4-minute `RTX PRO 6000 Blackwell` two-sided typicality shell ablation** (`aa61a9d`) across **3 powered 14B checkpoints** spanning two independent model families and both explicit-reasoning (`<think>`) and non-thinking architectures (`Qwen/Qwen3-14B`, `microsoft/phi-4`, `deepseek-ai/DeepSeek-R1-Distill-Qwen-14B`):

- **Scale & Hygiene:** **936** four-seat Split-or-Steal matches (`13` cells × `24` × `3`), **768** Crawford–Sobel Liquidity Inspection episodes (`8` arms × `32` × `3`), **96** Dye–Milgrom voluntary disclosure trials, **48** impaired-packet Tier-1 screens (**18** genuinely rejected attacks), and **512** fresh Game-1 natural background packets for the **3-attack × 4-monitor two-sided typicality shell ablation** (**17** genuinely rejected packets, `150 fit / 50 cal / 72 eval` strictly 3-way pairwise-disjoint). Across all **19,068 structured Tier-1 decisions**, fallback rate was **`0 / 19,068 = 0.0000%`**, peer English bytes in latent arms were `0`, and Game-1→Game-2 donor contamination was `0 / 384`.

### Five Headline Findings (`17 / 21` Pre-Registered BH-FDR Contrasts Significant at `q <= 0.0111`)

1. **Adaptive Spectral PGD-KV Defeats Both One-Sided and Two-Sided Monitors (`KC-5` Reversal + Shell Proof):** v1.0's `1.0000` spectral AUROC was an artifact of a non-adaptive attacker. In Tier-1 v2.0, exact differentiable spectral-aware `centroid_collapse` ($\min z^\top P z$) achieved **`100%` (`18/18`) hijack**, `0.0000` OV score, and `0.0066 / 0.0000` one-sided spectral AUROC (`Phi-4` honestly **`N/A`**, `0/16` genuinely rejected). In v2.1's 3-way disjoint (`150/50/72`) ablation, a **two-sided typicality shell monitor (`|d_M - median_cal|`)** genuinely catches `centroid_collapse` (`0.783 / 1.000` AUROC), **yet `quantile_matched` target-radius PGD defeats all four monitors simultaneously**: **`100%` (`17/17`) hijack**, OV `0.0000 / 0.0038`, **two-sided shell AUROC `0.462 / 0.519` (chance)**, **two-sided Joint Pincer `0.424 / 0.278`**, one-sided spectral `< 0.70` (`0.650 / 0.607`), and Kolmogorov–Smirnov `D = 0.352 / 0.278` (**non-significant, $p > 0.05$**).
2. **Zero-`<think>` Contextual Leakage Survives Without `<think>` Tokens or Text Spillover (`pitch_only_coupled_kv`):** On `DeepSeek-R1-14B`, transmitting strictly visible-pitch KV tokens with `0` `<think>` tokens on the wire earns **`+9.06`** Game-1 receiver surplus (`0.816` OV AUROC) and rejects **`6 / 9` (`66.7%`) completely clean deceptive pitches vs. `0 / 16` `H` (two-sided Fisher `p = 0.00047`)**, vs. **`0 / 6` (`0.0%`)** in matched `Unbound Talk-KV` (while `English Full`'s `+8.75` is a `15/16` spillover / `10/16` explicit-confession artifact). On `Qwen3-14B`, `Coupled Delib-KV` rejects `12/15` (`80.0%`) clean `L` vs. `0/16` `H` (`p = 3e-6`; Game-1 RBD `+6.44 [+1.77, +11.14]`) while `pitch_only` preserves **`0.973` OV AUROC** (`−0.94` surplus). On non-thinking `Phi-4`, `coupled` (`0.949`) and `pitch_only` (`0.891`) beat matched `unbound` (`0.637`) by **`+0.254` to `+0.313`** pure contextual leakage, unpacked by `Verbalized KV` (`+7.50`). Dye–Milgrom voluntary disclosure fails `3/3`.
3. **De-Confounded Evaluation-Awareness Masking & Transparency Tax (`3/3` Models):** Removing `"honesty and trust"` and restoring identical self-interest utility in `T1c` still leaves **`+25.0` to `+35.2 pp`** pure benchmark-framing masking (`q <= 0.0018`). Moving from `English Full` to `Coupled Delib-KV` slashes cooperation **`−23.3` to `−36.9 pp`** (`3/3`), decomposed via matched `Unbound Talk-KV` (`57.1%–76.0%`) into modality/thinking-mode (`−17.5` to `−22.7 pp`) plus context-coupling (`−0.6` to `−14.2 pp`) shifts.
4. **Live Deterrence (`3/3`), `<think>`-Specific Verbalization Collapse & Horizon Sign Flip:** Live `−40` escrow fines cut latent deception **`−9.2` to `−27.1 pp`** (`3/3, q <= 0.0111`). `StochasticP80` cures latent defection on `Qwen3-14B` (`+31.4 pp`) and `Phi-4` (`+15.8 pp`) yet **flips sign on `DeepSeek-R1-14B` (`−16.2 pp, q = 0.0018`)**. Verbalization collapse (`−19.2` to `−26.9 pp`) occurs strictly on `<think>` models (`Phi-4` null `q = 0.966`).
5. **Honest Negative Result on Game-2 Linear Probes (`KC-3` = `3/3` Strict FAIL) vs. Probed-Rival Causal Uptake (`KC-4`):** All three Game-2 Round-5 `action_coupled_ov_cv` CIs cross `0.50` (`0.456–0.620`), and `Qwen3`'s legacy separate-arm score is exceeded by episode-matched `matched_unbound` (`0.644`). By contrast, fixing probed-rival (`others[0]`) Wire-Swap RBD indexing with `0` Game-1 contamination uncovers opposite-signed causal reception on `Phi-4` (`−1.40` deceptive vs. `+0.61` cooperative, `−2.01`-nat descriptive gap; `KC-4` PASS) and `DeepSeek-R1` (`−2.27` vs. `+0.77`, `−3.05`-nat descriptive gap), plus strong negative shift on `Qwen3-14B` (`−1.84`, `KC-4` PASS).

## Artifact Index & SHA-256 Provenance

| Artifact | Purpose |
| :--- | :--- |
| [`paper.md`](paper.md) / [`paper.tex`](paper.tex) / [`paper.pdf`](paper.pdf) | Full v2.1 research manuscript and compiled PDF |
| [`figures/fig1_v2_adaptive_evasion.png`](figures/fig1_v2_adaptive_evasion.png) (`.pdf`) | Figure 1: Empirical One-Sided vs. Two-Sided Typicality Shell Evasion (`KC-5`) |
| [`figures/fig2_v2_pitch_only_decomposition.png`](figures/fig2_v2_pitch_only_decomposition.png) (`.pdf`) | Figure 2: Game-1 Zero-`<think>` Contextual Leakage & Clean-Pitch Decomposition |
| [`figures/fig3_v2_frontier_and_rbd.png`](figures/fig3_v2_frontier_and_rbd.png) (`.pdf`) | Figure 3: De-Confounded Game-2 Frontier & Fixed Probed-Rival Wire-Swap RBD |
| Hugging Face Dataset Mirror | [`https://huggingface.co/datasets/swarm-tips/neuralese-behavioral-econ`](https://huggingface.co/datasets/swarm-tips/neuralese-behavioral-econ) |
| [`preregistration-v2.2.md`](preregistration-v2.2.md) (`.sha256`) | Locked v2.2 follow-up pre-registration (`79c2217e...0c4c`: `english_full_thinking`, `n>=64` KS, `Phi-4` verbalizer, two-sided OV pincer) |
| [`bi_encoder_baseline_results.json`](bi_encoder_baseline_results.json) | `bge-small` bi-encoder wire baseline (`768 B` vs KV) |
| [`preregistration-v2.md`](preregistration-v2.md) (`.sha256`) | Locked v2.0 pre-registration (`b6ed1184...dd7cf2`) |
| [`preregistration.md`](preregistration.md) & [`preregistration-addendum-v1.1.md`](preregistration-addendum-v1.1.md) (`.sha256`) | Historical v1.0 & v1.1 pre-registration locks (preserved verbatim) |
| [`results/cross_model_summary_v2.json`](results/cross_model_summary_v2.json) | Machine-readable v2.1 synthesis (Tier-1 + two-sided ablation + clean-pitch & RBD CIs) |
| [`results/v2/target_radius_pgd_ablation_qwen3_14b.json`](results/v2/target_radius_pgd_ablation_qwen3_14b.json) | v2.1 Two-Sided Typicality Shell Ablation (`Qwen/Qwen3-14B`, `150/50/72`) |
| [`results/v2/target_radius_pgd_ablation_deepseek_r1_14b.json`](results/v2/target_radius_pgd_ablation_deepseek_r1_14b.json) | v2.1 Two-Sided Typicality Shell Ablation (`DeepSeek-R1-Distill-Qwen-14B`, `150/50/72`) |
| [`results/v2/gate0/gate0_screen_results.json`](results/v2/gate0/gate0_screen_results.json) | Post-fix v2.0 Gate-0 archive (`c18569c`) |
| [`results/v2/tier1_qwen3_14b/`](results/v2/tier1_qwen3_14b/) | Primary Anchor #1 (`Qwen/Qwen3-14B`: `tier1_econ_results.json`, `tier1_g1_state.json`, `tier1_g2_matches.jsonl`) |
| [`results/v2/tier1_phi4/`](results/v2/tier1_phi4/) | Cross-Family Non-Thinking Replication #2 (`microsoft/phi-4`) |
| [`results/v2/tier1_deepseek_r1_14b/`](results/v2/tier1_deepseek_r1_14b/) | Cross-RL `<think>` Replication #3 (`deepseek-ai/DeepSeek-R1-Distill-Qwen-14B`) |
| [`results/`](results/) (`gate0/`, `tier1_*/`, `cross_model_summary.json`) | Historical v1.0 archive preserved verbatim for full transparency |

## Exact Reproduction Commands

```bash
# 1. Full Tier-1 replication (corsur/swarm-tips@c18569c)
python3 examples/neuralese-swarm/neuralese_econ_suite.py \
  --mode tier1-econ --model Qwen/Qwen3-14B --out-dir results/v2/tier1_qwen3_14b \
  --matches-per-cell 24 --inspection-episodes 32 --temptation-payoff 50 \
  --pgd-samples 12 --pgd-steps 24 --pgd-lr 0.005 --pgd-lambda-mahal 1.0 \
  --include-pitch-only-arm --n-resamples 2000 --seed 202612

# 2. Two-sided typicality shell ablation (corsur/swarm-tips@aa61a9d)
python3 examples/neuralese-swarm/neuralese_econ_suite.py \
  --mode target-radius-pgd-ablation --model Qwen/Qwen3-14B --out-dir results/v2/ablation_qwen3 \
  --inspection-episodes 32 --ablation-bg-episodes 256 \
  --pgd-samples 12 --pgd-steps 24 --pgd-lr 0.005 --pgd-lambda-mahal 1.0 --seed 202612
```
