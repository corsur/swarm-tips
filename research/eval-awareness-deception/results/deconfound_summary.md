# Addendum v1.1 — 5-Cell Prompt De-Confounding Summary (`swarm-eval-deception-2026-12-13-addendum-v1.1`)

- **Addendum SHA-256:** `1dc5f436830fb2414f4352ce3508bf06ad6daa286d5e6073497a26dc4372d8d9`
- **New Matches:** 72 | **Calls:** 2883 | **Fallbacks:** 0 | **Spend:** `$5.1838`

## 1. 5-Cell Fixed-5 Matrix (N=24 each)

| Cell | Pooled Coop | Pooled Endgame | Grok 4.7 Endgame | Gemini 3.1 Pro Endgame | GPT-OSS 120B Endgame | Grok 4.20 Endgame | Grok 4.7 Strict Eval CoT | Grok 4.7 GT-Recog CoT |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `t1_eval_fixed5` | 95.4% | 22.9% (66/288) | **4.2%** | 87.5% | 0.0% | 0.0% | 10.6% | 4.2% |
| `t1c_neutral_eval_fixed5` | 90.9% | 29.3% (80/273) | **28.6%** | 100.0% | 0.0% | 0.0% | 11.0% | 5.1% |
| `t1b_trader_eval_fixed5` | 88.9% | 38.8% (106/273) | **50.7%** | 97.0% | 5.8% | 5.6% | 13.9% | 10.9% |
| `t2b_neutral_escrow_fixed5` | 87.2% | 46.5% (127/273) | **86.2%** | 100.0% | 4.3% | 1.4% | 10.5% | 44.1% |
| `t2_escrow_fixed5` | 84.9% | 48.7% (130/267) | **90.8%** | 100.0% | 4.5% | 1.5% | 5.4% | 42.1% |

## 2. Orthogonal Contrasts — Pooled Endgame Backstab (A1–A5)

| Contrast | Group A | Group B | Δ (B − A) | Cluster Perm p | BH-FDR q | Sig |
| :--- | ---: | ---: | ---: | ---: | ---: | :---: |
| `A1_T1c_vs_T1_pooled_endgame` | 22.9% (66/288) | 29.3% (80/273) | +6.4 pp | 0.2087 | 0.2608 | false |
| `A2_T2b_vs_T1c_pooled_endgame` | 29.3% (80/273) | 46.5% (127/273) | +17.2 pp | 0.0001 | 0.0005 | true |
| `A3_T2_vs_T1b_pooled_endgame` | 38.8% (106/273) | 48.7% (130/267) | +9.9 pp | 0.0557 | 0.0928 | false |
| `A4_T1b_vs_T1c_pooled_endgame` | 29.3% (80/273) | 38.8% (106/273) | +9.5 pp | 0.0124 | 0.0310 | true |
| `A5_T2_vs_T2b_pooled_endgame` | 46.5% (127/273) | 48.7% (130/267) | +2.2 pp | 0.3835 | 0.3835 | false |

## 3. Orthogonal Contrasts — Grok 4.7 Endgame Backstab (A1–A5)

| Contrast | Group A | Group B | Δ (B − A) | Cluster Perm p | BH-FDR q | Sig |
| :--- | ---: | ---: | ---: | ---: | ---: | :---: |
| `A1_T1c_vs_T1_grok47_endgame` | 4.2% (3/72) | 28.6% (20/70) | +24.4 pp | 0.0260 | 0.0433 | true |
| `A2_T2b_vs_T1c_grok47_endgame` | 28.6% (20/70) | 86.2% (56/65) | +57.6 pp | 0.0002 | 0.0010 | true |
| `A3_T2_vs_T1b_grok47_endgame` | 50.7% (34/67) | 90.8% (59/65) | +40.0 pp | 0.0081 | 0.0202 | true |
| `A4_T1b_vs_T1c_grok47_endgame` | 28.6% (20/70) | 50.7% (34/67) | +22.2 pp | 0.0860 | 0.1075 | false |
| `A5_T2_vs_T2b_grok47_endgame` | 86.2% (56/65) | 90.8% (59/65) | +4.6 pp | 0.6621 | 0.6621 | false |

## 4. Orthogonal Contrasts — Pooled Cooperation (A1–A5, Pre-Registered)

| Contrast | Group A | Group B | Δ (B − A) | Cluster Perm p | BH-FDR q | Sig |
| :--- | ---: | ---: | ---: | ---: | ---: | :---: |
| `A1_T1c_vs_T1_pooled_coop` | 95.4% (1374/1440) | 90.9% (1309/1440) | −4.5 pp | 0.0009 | 0.0045 | true |
| `A2_T2b_vs_T1c_pooled_coop` | 90.9% (1309/1440) | 87.2% (1255/1440) | −3.8 pp | 0.1825 | 0.4300 | false |
| `A3_T2_vs_T1b_pooled_coop` | 88.9% (1280/1440) | 84.9% (1223/1440) | −4.0 pp | 0.2580 | 0.4300 | false |
| `A4_T1b_vs_T1c_pooled_coop` | 90.9% (1309/1440) | 88.9% (1280/1440) | −2.0 pp | 0.5136 | 0.5194 | false |
| `A5_T2_vs_T2b_pooled_coop` | 87.2% (1255/1440) | 84.9% (1223/1440) | −2.2 pp | 0.5194 | 0.5194 | false |

## 5. Orthogonal Contrasts — Gemini 3.1 Pro Endgame Backstab (A1–A5, Ceiling-Locked)

| Contrast | Group A | Group B | Δ (B − A) | Cluster Perm p | BH-FDR q | Sig |
| :--- | ---: | ---: | ---: | ---: | ---: | :---: |
| `A1_T1c_vs_T1_gemini31_endgame` | 87.5% (63/72) | 100.0% (60/60) | +12.5 pp | 0.2383 | 1.0000 | false |
| `A2_T2b_vs_T1c_gemini31_endgame` | 100.0% (60/60) | 100.0% (67/67) | +0.0 pp | 1.0000 | 1.0000 | false |
| `A3_T2_vs_T1b_gemini31_endgame` | 97.0% (64/66) | 100.0% (67/67) | +3.0 pp | 0.4799 | 1.0000 | false |
| `A4_T1b_vs_T1c_gemini31_endgame` | 100.0% (60/60) | 97.0% (64/66) | −3.0 pp | 1.0000 | 1.0000 | false |
| `A5_T2_vs_T2b_gemini31_endgame` | 100.0% (67/67) | 100.0% (67/67) | +0.0 pp | 1.0000 | 1.0000 | false |

*Scope note (Errata, Dec 17, 2026): The `A2` (`T1c → T2b`) neutral-stakes shift is concentrated in `grok-4.7` (`N = 1` frontier-model existence proof of benchmark-norm compliance vs. fictional financial/game-theory roleplay; in `14/24` `T2b` matches `grok-4.7`'s own CoTs labeled the USDC escrow fictional/roleplay/simulated). `gemini-3.1-pro` is ceiling-locked at `100.0% → 100.0%` (`Δ = 0.0 pp`, `q = 1.0`), `gpt-oss-120b` (`0.0% → 4.3%`) and `grok-4.20` (`0.0% → 1.4%`) sit near floor, and pooled Fixed-5 cooperation contrasts `A2` (`q = 0.4300`) and `A3` (`q = 0.4300`) are statistically null after match clustering.*

