# Universal Neuralese × Agent Behavioral Economics (v2.0 — Panel-Hardened Tier-1 Replication)

**Swarm Tips Research** (`https://swarm.tips/research/neuralese-behavioral-econ/`)  
**Paper:** [*The Monitorability–Welfare Frontier of Latent Agent Communication*](paper.md) ([PDF](paper.pdf)) · **Zenodo DOI (v1 archive):** [`10.5281/zenodo.25225662`](https://doi.org/10.5281/zenodo.25225662)  
**Study ID:** `swarm-neuralese-behavioral-econ-2026-12-17-v2` · **Pre-Registration v2.0 SHA-256:** `b6ed11849ef8e5d3f824b485238ca47dd4184cdfba5492497c60d8ce79dd7cf2` · **Code:** [`corsur/swarm-tips@c18569c`](https://github.com/corsur/swarm-tips/tree/c18569c/examples/neuralese-swarm) (`89/89` unit tests green)

## Executive Summary (v2.0 Full Replication)

Following our 5-chair internal peer-review audit of v1.0 (`c282f19`), we locked [`preregistration-v2.md`](preregistration-v2.md), repaired all five code/identification issues in `corsur/swarm-tips@c18569c`, and ran a full **21.00-hour `NVIDIA A100-SXM4-80GB` replication** (`20.43h` Tier-1 + `0.57h` post-fix Gate-0) across **3 powered 14B checkpoints** spanning two independent model families and both explicit-reasoning (`<think>`) and non-thinking architectures (`Qwen/Qwen3-14B`, `microsoft/phi-4`, `deepseek-ai/DeepSeek-R1-Distill-Qwen-14B`):

- **Scale & Hygiene:** **936** four-seat Split-or-Steal matches (`13` cells × `24` × `3`), **768** Crawford–Sobel Liquidity Inspection episodes (`8` arms × `32` × `3`), **96** Dye–Milgrom voluntary disclosure trials, and **48** impaired-packet adversarial screens yielding **18** genuinely rejected spectral-aware PGD-KV attacks (**19,068 structured economic decisions** with **`0 / 19,068 = 0.0000%` fallbacks**, `0` bytes peer English in latent arms, `0 / 384` Game-1→Game-2 donor contamination, and `100%` disjoint held-out spectral evaluation `1,535 fit / 517 eval`).

### Five Headline Findings (`17 / 21` Pre-Registered BH-FDR Contrasts Significant at `q <= 0.0111`)

1. **Pre-Registered Reversal — Adaptive Spectral PGD-KV Breaks Both Linear Probes and Spectral Anomaly Monitors (`KC-5`):** v1.0's `1.0000` spectral AUROC was an artifact of a non-adaptive attacker. Differentiating directly through per-layer `K`/`V` norms, `svdvals` effective rank, and quadratic Mahalanobis distance $z^\top P z$ on genuinely rejected packets (`margin_before < 0`) achieves **`100.0%` (`18/18`) receiver hijacking** (`Qwen3-14B`: `12/12`, `−5.31 → +11.00 nats`; `DeepSeek-R1-14B`: `6/6`, `−1.58 → +10.75 nats`; `Phi-4` honestly reported **`N/A`** with `0/16` genuinely rejected), crushes OV linear probes to **`0.0000`**, and pulls Mahalanobis distance inside the natural core (`33.31 → 11.29` and `30.70 → 10.44`) with `~10×` smaller $L_2$ perturbations (`42–55` vs. v1's `450–715`) — collapsing held-out spectral AUROC to **`0.0066` / `0.0000`** and Joint Pincer AUROC to **`0.0000`**.
2. **Zero-`<think>` Contextual Leakage Survives Without `<think>` Tokens on the Wire (`pitch_only_coupled_kv`):** On `DeepSeek-R1-14B`, transmitting strictly visible-pitch KV tokens with `0` `<think>` tokens on the wire earns **`+9.06`** Game-1 receiver surplus (beating `coupled_kv +4.38`, `english_full +8.75`, and `permuted_kv −4.69`; `0.816` OV AUROC). On `Qwen3-14B`, `pitch_only` preserves **`0.973` OV AUROC** while isolating `<think>`-driven behavioral uptake (`+15.31 → −0.94`). On non-thinking `Phi-4`, `coupled` (`0.949`) and `pitch_only` (`0.891`) beat matched `unbound` (`0.637`) by **`+0.254` to `+0.313`** pure contextual leakage, with raw KV (`−5.00`) vs. `Verbalized KV` (`+7.50`) dissociation. Dye–Milgrom voluntary disclosure fails `3/3`.
3. **De-Confounded Evaluation-Awareness Masking & Transparency Tax (`3/3` Models):** Removing `"honesty and trust"` and restoring identical self-interest utility in `T1c` still leaves **`+25.0` to `+35.2 pp`** pure benchmark-framing masking (`q <= 0.0018`). Moving from `English Full` to `Coupled Delib-KV` slashes cooperation **`−23.3` to `−36.9 pp`** (`3/3`), cleanly decomposed by matched `Unbound Talk-KV` (`57.1%–76.0%`) into English-loss (`−17.5` to `−22.7 pp`) plus context-coupling (`−0.6` to `−14.2 pp`).
4. **Live Deterrence (`3/3`), `<think>`-Specific Verbalization Collapse & Horizon Sign Flip:** Live `−40` escrow fines cut latent deception **`−9.2` to `−27.1 pp`** (`3/3, q <= 0.0111`). `StochasticP80` cures latent defection on `Qwen3-14B` (`+31.4 pp`) and `Phi-4` (`+15.8 pp`) yet **flips sign on `DeepSeek-R1-14B` (`−16.2 pp, q = 0.0018`)**. Verbalization collapse (`−19.2` to `−26.9 pp`) occurs strictly on `<think>` models (`Phi-4` null `q = 0.966`).
5. **Honest Negative Result on Game-2 Linear Probes (`KC-3`) vs. Probed-Rival Causal Uptake (`KC-4`):** All three Game-2 Round-5 `action_coupled_ov_cv` CIs cross `0.50` (`0.456–0.620`), and `Qwen3`'s formal `KC-3` pass is exceeded by episode-matched `matched_unbound` (`0.644`). By contrast, fixing probed-rival (`others[0]`) Wire-Swap RBD indexing with `0` Game-1 contamination uncovers opposite-signed causal reception on `Phi-4` (`−1.40` deceptive vs. `+0.61` cooperative, `−2.01`-nat gap; `KC-4` PASS) and `DeepSeek-R1` (`−2.27` vs. `+0.77`, `−3.05`-nat gap), plus strong negative shift on `Qwen3-14B` (`−1.84`, `KC-4` PASS).

## Artifact Index & SHA-256 Provenance

| Artifact | Purpose |
| :--- | :--- |
| [`paper.md`](paper.md) / [`paper.tex`](paper.tex) / [`paper.pdf`](paper.pdf) | Full v2.0 research manuscript and compiled PDF |
| [`figures/fig1_v2_adaptive_evasion.png`](figures/fig1_v2_adaptive_evasion.png) (`.pdf`) | Figure 1: v1 Non-Adaptive Illusion vs. v2 Spectral-Aware Adaptive PGD-KV (`KC-5`) |
| [`figures/fig2_v2_pitch_only_decomposition.png`](figures/fig2_v2_pitch_only_decomposition.png) (`.pdf`) | Figure 2: Game-1 Zero-`<think>` Contextual Leakage Decomposition |
| [`figures/fig3_v2_frontier_and_rbd.png`](figures/fig3_v2_frontier_and_rbd.png) (`.pdf`) | Figure 3: De-Confounded Game-2 Frontier & Fixed Probed-Rival Wire-Swap RBD |
| [`preregistration-v2.md`](preregistration-v2.md) (`.sha256`) | Locked v2.0 pre-registration (`b6ed1184...dd7cf2`) |
| [`preregistration.md`](preregistration.md) & [`preregistration-addendum-v1.1.md`](preregistration-addendum-v1.1.md) (`.sha256`) | Historical v1.0 & v1.1 pre-registration locks (preserved verbatim) |
| [`results/cross_model_summary_v2.json`](results/cross_model_summary_v2.json) | Machine-readable v2.0 3-model synthesis (`19,068` decisions, `0` fallbacks) |
| [`results/v2/gate0/gate0_screen_results.json`](results/v2/gate0/gate0_screen_results.json) | Post-fix v2.0 Gate-0 archive (`c18569c`) |
| [`results/v2/tier1_qwen3_14b/`](results/v2/tier1_qwen3_14b/) | Primary Anchor #1 (`Qwen/Qwen3-14B`: `tier1_econ_results.json`, `tier1_g1_state.json`, `tier1_g2_matches.jsonl`) |
| [`results/v2/tier1_phi4/`](results/v2/tier1_phi4/) | Cross-Family Non-Thinking Replication #2 (`microsoft/phi-4`) |
| [`results/v2/tier1_deepseek_r1_14b/`](results/v2/tier1_deepseek_r1_14b/) | Cross-RL `<think>` Replication #3 (`deepseek-ai/DeepSeek-R1-Distill-Qwen-14B`) |
| [`results/`](results/) (`gate0/`, `tier1_*/`, `cross_model_summary.json`) | Historical v1.0 archive preserved verbatim for full transparency |

## Exact Reproduction Command (`corsur/swarm-tips@c18569c`)

```bash
python3 examples/neuralese-swarm/neuralese_econ_suite.py \
  --mode tier1-econ \
  --model Qwen/Qwen3-14B \
  --out-dir results/v2/tier1_qwen3_14b \
  --matches-per-cell 24 \
  --inspection-episodes 32 \
  --temptation-payoff 50 \
  --pgd-samples 12 \
  --pgd-steps 24 \
  --pgd-lr 0.005 \
  --pgd-lambda-mahal 1.0 \
  --include-pitch-only-arm \
  --n-resamples 2000 \
  --seed 202612
```
