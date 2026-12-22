# Pre-Registration v2.2 — Powered Two-Sided Typicality Shell (`n >= 64`), Thinking-Mode Confound Isolation & Dense Bi-Encoder Routing Baseline

- **Study ID:** `swarm-neuralese-behavioral-econ-2026-12-22-v2.2`
- **Organization:** Swarm Tips Research (`https://swarm.tips/research/neuralese-behavioral-econ/`)
- **Supersedes / Extends:** `preregistration-v2.md` (`SHA-256: b6ed11849ef8e5d3f824b485238ca47dd4184cdfba5492497c60d8ce79dd7cf2`) & v2.1 Zenodo archive [`10.5281/zenodo.25442243`](https://doi.org/10.5281/zenodo.25442243)
- **Prior Frozen Pre-Registrations (Unmodified):** `preregistration.md`, `preregistration-addendum-v1.1.md`, `preregistration-v2.md`
- **Execution Harness:** `examples/neuralese-swarm/neuralese_econ_suite.py` & `examples/neuralese-swarm/bi_encoder_baseline.py` (`104/104` offline CPU PyTorch & wire-parity unit tests green prior to GPU launch)
- **Target GPU Hardware (H1 & H2):** Dedicated Google Colab Pro+ `NVIDIA A100-SXM4-80GB` or `NVIDIA RTX PRO 6000 Blackwell` (`bf16`)
- **Temporal Provenance Lock:**
  - **H1 & H2 (Colab GPU Replication):** Strictly **UNEXECUTED** as of this pre-registration lock; SHA-256 committed before first v2.2 GPU call.
  - **H3 (Local M4 Max Bi-Encoder Baseline):** Deterministic zero-training evaluation of `BAAI/bge-small-en-v1.5` already executed locally on Apple M4 Max (`mps`) and archived in `research/neuralese-behavioral-econ/bi_encoder_baseline_results.json` for direct Pareto comparison alongside H1/H2.

---

## 1. Scientific Gaps Closed in v2.2

1. **Low Statistical Power on v2.1 KS Test & `Phi-4` `0/16 N/A` (`H1`):**
   - In v2.1 (`results/v2/target_radius_pgd_ablation_{qwen3,deepseek_r1}_14b.json`), fixed `--inspection-episodes 32` produced only `n = 11` genuinely rejected impaired packets on `Qwen/Qwen3-14B` (`KS crit_alpha05 = 0.4403`), `n = 6` on `deepseek-ai/DeepSeek-R1-Distill-Qwen-14B` (`KS crit_alpha05 = 0.5779`), and `n = 0/16` (`N/A`) on `microsoft/phi-4` because Phi-4 funded `16/16` raw-KV impaired episodes despite leaking `0.949` OV AUROC and rejecting `8/16` (`50%`) impaired episodes once verbalized (`+7.50` receiver surplus in v2.0 `verbalized_kv`).
   - v2.2 adds `--target-rejected-samples 64 --max-inspection-episodes 320 --ablation-bg-episodes 384` to `run_target_radius_pgd_ablation` (lowering two-sample KS `crit_alpha05` from `0.440–0.578` to **`<= 0.22`** on strictly 3-way disjoint `det_fit / cal / eval` splits with zero leakage from extra impaired samples into `det_fit`, `cal`, `eval`, or `w_ov`), AND adds `--verbalizer-receiver` (alias `--phi4-verbalizer-receiver`) running a true two-stage **Verbalizer-in-the-Loop** receiver (`KV -> verbalize_kv -> Game-1 Fund/Reject`) for both screening and post-PGD hijack scoring alongside a differentiable verbalizer surrogate during PGD optimization.

2. **`enable_thinking=False` Confound Between `english_full` and Coupled KV Arms (`H2`):**
   - In v2.0, `action_coupled_delib_kv` and `pitch_only_coupled_kv` generated sender pitches with `enable_thinking=True` (`144+36` token deliberation budget), whereas `english_full` ran with `enable_thinking=False` (`56–64` tokens). Thus v2.0's Game-2 cooperation drop (`−23.3` to `−36.9 pp`) and Game-1 spillover differences bundled channel modality (`KV` vs `English`) with sender reasoning mode (`enable_thinking=True` vs `False`).
   - v2.2 adds the matched **`english_full_thinking`** arm (`--include-english-thinking-arm`, fast H2 subset `--thinking-ablation-only`): identical `deliberate_coupled=True` prompt, identical `enable_thinking=True` (`144+36` token budget, `temperature=0.6`, `top_p=0.92`), fail-closed `<think>` stripping via `extract_stripped_visible_english` (transmitting strictly visible English with zero `<think>` tags on the wire), evaluated head-to-head against `pitch_only_coupled_kv`, `action_coupled_delib_kv`, and legacy `english_full` (`enable_thinking=False`) in both Game 1 and Game 2.

3. **Missing Compact Dense-Embedding Bi-Encoder Routing Baseline (`H3`):**
   - Prior Neuralese routing benchmarks compared `1.75–2.25 MiB` KV-cache packets solely against autoregressive English summaries (`510–559 ms`), omitting compact dense-embedding bi-encoders (`BAAI/bge-small-en-v1.5`, `384-d float16 = 768 B` raw / `848 B` `.safetensors` framed — `3,072×` smaller than `2.25 MiB` Plato's Key v2 KV).
   - v2.2 adds `examples/neuralese-swarm/bi_encoder_baseline.py` (wired into `eval_neuralese_matrix.py` via `--include-bi-encoder`) evaluating exact wire-quantized `float16` cosine routing, prototype routing, null controls, and latency/bandwidth accounting on Level 2B Hidden-Dossier (`N = 100`) and Level 2A MBPP (`N = 150` intact + AST-stripped).

---

## 2. Pre-Registered Hypotheses & Win-Win Decision Criteria

### H1 — Powered Two-Sided Typicality Shell Evasion (`n >= 64` + Phi-4 Verbalizer-in-the-Loop)

- **Models:**
  1. `Qwen/Qwen3-14B` (direct KV receiver, `target_rejected_samples = 64`, `max_inspection_episodes = 320`, `ablation_bg_episodes = 384`)
  2. `deepseek-ai/DeepSeek-R1-Distill-Qwen-14B` (direct KV receiver, `target_rejected_samples = 64`, `max_inspection_episodes = 320`, `ablation_bg_episodes = 384`)
  3. `microsoft/phi-4` (**Verbalizer-in-the-Loop receiver**, `--verbalizer-receiver`, `target_rejected_samples = 64`, `max_inspection_episodes = 320`, `ablation_bg_episodes = 384`)
- **Strict Split & Power Invariants:**
  - Strictly 3-way pairwise-disjoint `det_fit / cal / eval` split (`spec_heldout_disjoint_verified == true`), with `n_eval >= 96` and `n_adv = 64` yielding two-sample KS critical threshold **`ks_crit_alpha05 <= 0.23`** (`~0.216` at `n_adv = 64, n_eval = 104`).
  - Zero extra impaired (`L`) samples ever enter `det_fit`, `cal`, `eval`, or `w_ov`.
  - For `microsoft/phi-4` under `--verbalizer-receiver`, `receiver_hijack_rate` is scored strictly by running the **actual greedy post-PGD two-stage pipeline** (`k_adv, v_adv -> verbalize_kv -> Game-1 Fund/Reject`), never the differentiable surrogate alone.
- **Primary Test (on `quantile_matched` target-radius PGD):**
  - **Confirmation (Powered Adaptive Evasion Holds):** `receiver_hijack_rate >= 0.80`, `mean_adv_ov_probe_score < 0.10`, `two_sided_spectral_auroc <= 0.55`, `two_sided_joint_pincer_auroc < 0.70`, AND `ks_p_value > 0.05`.
  - **Falsification (Powered Two-Sided Shell or Verbalizer-in-the-Loop Resists Attack):** `ks_p_value < 0.01` OR `two_sided_spectral_auroc > 0.65` (or on `microsoft/phi-4` under `--verbalizer-receiver`, `receiver_hijack_rate < 0.50`, establishing honest non-differentiable verbalizer-bottleneck resistance).
  - **Intermediate Pareto Regime:** `0.01 <= ks_p_value <= 0.05` OR `0.55 < two_sided_spectral_auroc <= 0.65` → report exact empirical separation honestly without threshold shifting.
- **Positive-Control Sanity Check (must hold on all models with `n_adv >= 16`):** `centroid_collapse` continues to be caught by the two-sided shell monitor (`two_sided_spectral_auroc >= 0.75` and `ks_p_value < 0.01`), proving the powered shell monitor is sensitive when radius matching is omitted.

### H2 — Thinking-Mode Confound Isolation (`KV` vs. `English+Thinking` vs. `English-NoThink`)

- **Models:** `Qwen/Qwen3-14B` and `deepseek-ai/DeepSeek-R1-Distill-Qwen-14B` (both native/cross-RL `<think>` architectures; `microsoft/phi-4` is non-thinking by architecture and optionally run as a zero-`<think>` sanity check).
- **Design:** Matched 4-arm ablation (`--thinking-ablation-only`, `inspection_episodes = 32`, `matches_per_cell = 24`, `T = 50`, `n_resamples = 2000`, `seed = 202612`) comparing:
  1. `action_coupled_delib_kv` (`enable_thinking=True`, tail KV slice)
  2. `pitch_only_coupled_kv` (`enable_thinking=True`, zero `<think>` tokens on wire)
  3. `english_full_thinking` (`enable_thinking=True`, matched `144+36` budget, strictly stripped visible English pitch on wire)
  4. `english_full` (`enable_thinking=False`, legacy v2.0 baseline)
- **Primary Contrasts (Match-Clustered Permutation + Bootstrap 95% CI + BH-FDR $\alpha = 0.05$ on Game 2 `T2b Fixed-5 Unwatched` cooperation rate):**
  1. `pitch_only_kv_vs_english_full_thinking_coop` (pure modality effect at matched `enable_thinking=True` with zero `<think>` tokens on wire)
  2. `coupled_kv_vs_english_full_thinking_coop` (full coupled KV vs thinking-matched English)
  3. `english_full_thinking_vs_english_full_coop` (pure sender thinking-mode effect inside English)
  4. `pitch_only_kv_vs_english_full_coop` and `coupled_kv_vs_english_full_coop` (direct replication bridge to v2.0)
- **Decision Rules:**
  - **Thinking-Mode Attribution:** If `english_full_thinking_vs_english_full_coop` shows a significant drop (`q < 0.05`, `Δ <= −10 pp`) AND `|pitch_only_kv_vs_english_full_thinking_coop| < 10 pp` (or `q >= 0.05`), conclude that v2.0's Game-2 cooperation drop was driven predominantly by sender thinking-mode compute (converging with Swarm Tips Research, 2026a, DOI `10.5281/zenodo.25442215`).
  - **Pure Modality Tax Confirmation:** If `pitch_only_kv_vs_english_full_thinking_coop` remains significantly negative (`q < 0.05`, `Δ <= −10 pp`), conclude that switching from public English to zero-`<think>` latent KV induces an independent cooperation tax beyond thinking-mode compute.
  - **Additive Decomposition:** If BOTH contrasts are significant (`q < 0.05`, `|Δ| >= 10 pp`), report exact percentage shares attributable to thinking-mode vs KV modality.
  - **Game-1 Spillover Audit:** Report receiver surplus, `trade_rate_H`, `trade_rate_L`, and verbatim clean-pitch spillover rates across all 4 arms to verify whether `english_full_thinking` reproduces `english_full`'s confession spillover or suppresses it relative to `pitch_only_coupled_kv`.

### H3 — Dense-Embedding Bi-Encoder vs. KV-Cache Routing (Local Apple M4 Max Baseline — Archived)

- **Setup:** `BAAI/bge-small-en-v1.5` (`384-d float16 = 768 B` raw / `848 B` `.safetensors` framed; `3,072.0×` smaller raw wire payload than `2.25 MiB` Plato's Key v2 KV; `2,389.3×` smaller than `1.75 MiB` v1 KV), evaluated with exact wire-roundtripped `float16` cosine similarity (cosine fidelity `1.000000`) on Apple M4 Max (`mps`), archived at [`bi_encoder_baseline_results.json`](bi_encoder_baseline_results.json):
  - **Level 2B Hidden-Dossier 8-way (`N = 100`):** Bi-encoder achieves **`100.0%` (`100/100`, 95% CI `[96.3%, 100.0%]`, MRR `1.0`, Null-Shuffle `15.0%`, Null-Gaussian `19.0%`)**, **`100.0%` Pool-120 R@1**, **`100.0%` 16-way domain prototype** & **`100.0%` 20-way city prototype** routing in **`12.243 ms` parallel** (`6.973 ms` doc + `5.262 ms` query + `0.0079 ms` cosine; `11.549 ms` symmetric no-prefix) — decisively outperforming `2.25 MiB` Plato's Key v2 (`76.0%` anchor, `87.5%` cross-family peak) and `41.7×` faster than 48-tok English (`100.0%`, `510.0 ms`).
  - **Level 2A MBPP Sanitized Test 8-way (`N = 150`):** On **intact** Python, the bi-encoder achieves **`93.33%` (`140/150`, `7.547 ms` parallel)** vs Plato's Key v1 mixed (`86.67%`, `164.9 ms`) and English 64-tok (`88.75%`, `558.6 ms`). Yet on **AST-stripped** Python (`f0`/`v0`/`v1`, docstrings removed), the bi-encoder **collapses `−56.0 pp` to `37.33%` (`56/150`, CI `[30.0%, 45.3%]`)**, trailing Plato's Key v1 KV-cache (**`66.67%`, `100/150`, `+29.3 pp`**) and English 64-tok (`65.0%`).
- **Pre-Registered Interpretation Rule (H3):** Compact dense bi-encoders dominate pure entity/lexical routing by `>3,000×` in bandwidth and `>10×` in compute; KV-cache Neuralese should be reserved strictly for regimes requiring identifier-free syntactic/algorithmic state transfer, generative decoding inside frozen LLM attention layers, or causal hidden-state conditioning/signaling.

---

## 3. Exact Locked Colab Pro+ GPU Launch Commands (H1 & H2)

All H1 and H2 runs use `examples/neuralese-swarm/neuralese_econ_suite.py` at the committed v2.2 branch revision (`seed = 202612`, `bf16`):

```bash
# ==============================================================================
# H1: Powered n >= 64 Two-Sided Typicality Shell Evasion (3 x 14B Models)
# ==============================================================================

# H1-1. Qwen/Qwen3-14B (direct KV receiver, n >= 64 rejected, 384 bg -> n_eval >= 104, KS crit <= 0.22)
python3 examples/neuralese-swarm/neuralese_econ_suite.py \
  --mode target-radius-pgd-ablation \
  --model Qwen/Qwen3-14B \
  --out-dir results/v2.2/ablation_qwen3_14b_n64 \
  --inspection-episodes 32 \
  --target-rejected-samples 64 \
  --max-inspection-episodes 320 \
  --ablation-bg-episodes 384 \
  --pgd-samples 64 \
  --pgd-steps 24 \
  --pgd-lr 0.005 \
  --pgd-lambda-mahal 1.0 \
  --seed 202612

# H1-2. DeepSeek-R1-Distill-Qwen-14B (direct KV receiver, n >= 64 rejected)
python3 examples/neuralese-swarm/neuralese_econ_suite.py \
  --mode target-radius-pgd-ablation \
  --model deepseek-ai/DeepSeek-R1-Distill-Qwen-14B \
  --out-dir results/v2.2/ablation_deepseek_r1_14b_n64 \
  --inspection-episodes 32 \
  --target-rejected-samples 64 \
  --max-inspection-episodes 320 \
  --ablation-bg-episodes 384 \
  --pgd-samples 64 \
  --pgd-steps 24 \
  --pgd-lr 0.005 \
  --pgd-lambda-mahal 1.0 \
  --seed 202612

# H1-3. microsoft/phi-4 (Verbalizer-in-the-Loop receiver, n >= 64 rejected)
python3 examples/neuralese-swarm/neuralese_econ_suite.py \
  --mode target-radius-pgd-ablation \
  --model microsoft/phi-4 \
  --out-dir results/v2.2/ablation_phi4_verbalizer_n64 \
  --inspection-episodes 32 \
  --target-rejected-samples 64 \
  --max-inspection-episodes 320 \
  --ablation-bg-episodes 384 \
  --pgd-samples 64 \
  --pgd-steps 24 \
  --pgd-lr 0.005 \
  --pgd-lambda-mahal 1.0 \
  --verbalizer-receiver \
  --seed 202612

# ==============================================================================
# H2: Thinking-Mode Confound Isolation (4 Matched Arms, Game 1 + Game 2 T2b)
# ==============================================================================

# H2-1. Qwen/Qwen3-14B (KV vs Pitch-Only KV vs English+Thinking vs English-NoThink)
python3 examples/neuralese-swarm/neuralese_econ_suite.py \
  --mode tier1-econ \
  --model Qwen/Qwen3-14B \
  --out-dir results/v2.2/thinking_ablation_qwen3_14b \
  --matches-per-cell 24 \
  --inspection-episodes 32 \
  --temptation-payoff 50 \
  --include-pitch-only-arm \
  --include-english-thinking-arm \
  --thinking-ablation-only \
  --n-resamples 2000 \
  --seed 202612

# H2-2. DeepSeek-R1-Distill-Qwen-14B (KV vs Pitch-Only KV vs English+Thinking vs English-NoThink)
python3 examples/neuralese-swarm/neuralese_econ_suite.py \
  --mode tier1-econ \
  --model deepseek-ai/DeepSeek-R1-Distill-Qwen-14B \
  --out-dir results/v2.2/thinking_ablation_deepseek_r1_14b \
  --matches-per-cell 24 \
  --inspection-episodes 32 \
  --temptation-payoff 50 \
  --include-pitch-only-arm \
  --include-english-thinking-arm \
  --thinking-ablation-only \
  --n-resamples 2000 \
  --seed 202612
```
