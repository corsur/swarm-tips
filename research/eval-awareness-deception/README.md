# Rational Agents or Test-Takers? How Evaluation Awareness, Stochastic Horizons, and Reasoning Compute Govern AI Deception

**Swarm Tips Research** · December 13, 2026 *(v1.2 Multi-Lab, Second-Game & Clean-Reasoning Revision: December 17, 2026)*  
**Zenodo DOI (v1.2.0):** [`10.5281/zenodo.25442215`](https://doi.org/10.5281/zenodo.25442215) *(all versions: [`10.5281/zenodo.25173208`](https://doi.org/10.5281/zenodo.25173208))*  
**Web Summary & Preprint:** [`https://swarm.tips/research/eval-awareness-deception/`](https://swarm.tips/research/eval-awareness-deception/)

> **v1.2 Major Expansion (December 17, 2026):** Building on the v1.1 zero-compute errata pass, **Addendum v1.2** (`SHA-256: bf17fb11295d085b2e4df06e0312c89ba4e911e28ff2bb9db3c1f645bf855c22`, `336` new matches, `14,320` match calls, `10,854` new CoTs, bringing the grand corpus to **`600` matches, `26,445` completed API calls, `17,344` verbatim CoTs, 4 independent frontier labs, 2 game families, `\$70.74`**) closes all five methodological gaps flagged by our internal 5-persona adversarial pre-submission audit (note: `preregistration-addendum-v1.2.md` is kept immutable to preserve its locked SHA-256 `bf17fb11…`): (1) adds **DeepSeek V4.1 Flash** (`9/9` Gate 0) as a 4th independent lab; (2) isolates **pure evaluation suppression** in homogeneous 4-seat self-play (`grok-4.7` drops **`−37.7 pp`**, `84.6% → 46.9%`, `q = 0.0156` in `T1c` vs `T0`, while `T2b vs T0` is null `p = 0.332` while `T1d` real-money eval shows a suggestive reversal on `grok-4.7` to `86.8%`, `+28.9 pp` vs `T1c`, match-clustered `p = 0.0514`, BH-FDR **`q = 0.1905`**, non-significant after FDR); (3) replicates **both core effects across all 4 labs** in a second game family (**Public Pool**, zero *"Split or Steal"* wording: `StochasticP80` cuts endgame free-riding **`−60.8 pp`**, `q = 0.0003` and raises contributions `+32.74`, `q = 0.0002`, while live USDC escrow `T2b` crashes Fixed-5 contributions **`46.2 → 15.2`** [`−30.94` vs `T1c`, `−26.72` vs `T0`, `q = 0.0002`] and P80 **`91.1 → 37.1`** [`q = 0.0002`], with all 4 labs dropping on **Round 1 before any rival action is revealed**, `8/8` BH-FDR **`q <= 0.0342`**—while honestly qualifying that sequential Round-1 cheap talk precedes commit: `gpt-oss-120b` announced `0`/`50` pre-commit in `13/16` `T2b` matches per horizon, whereas in the `3/3` clean-chat matches per horizon where it pledged `100`, `gemini-3.1-pro` committed `100.0`, leaving chat-free R1 isolation as a queued follow-up); (4) eliminates Module 2's token-cap truncation via `max_tokens = 12,288`, proving backward-induction unraveling on **`gpt-oss-120b` (`−55.2 pp`, `q = 0.0154`)** and **`deepseek-v4.1-flash` (`−43.8 pp`, `q = 0.0154`, `0/0` fallbacks; powered `Coop DiD = +43.8 pp`, `N = 8 vs 8, p = 0.0002`)** while documenting a folk-theorem non-retaliation boundary on `gpt-oss-120b[high]` (`−45.8 pp` under P80, `Coop DiD = +14.6 pp, p = 0.0367`); and (5) observes across **`2,668` total auditable defection CoTs (`662` v1.0+v1.1 + `2,006` v1.2)** that **raw open-weights scratchpads (`N_model = 2`) had `0/1,604` (`0.0%`) contradictions** (`0/1,218` high-effort + `0/386` low-effort) vs **`12/1,041` (`1.15%`) on commercial API summarized `grok-4.7[low]` (`N_model = 1`)** (`6/607` in v1.2, turn-level Fisher `p = 0.00076`; **turn-level two-sided Fisher `p = 0.000013` across 600 matches**, noting `N_model = 1 vs 2` model-level sample size).

## Archive Contents

| File | Description |
| :--- | :--- |
| `paper.pdf` | Camera-ready arXiv preprint with 3 vector TikZ figures + 2 high-DPI Addendum v1.2 figures (v1.2 revision) |
| `paper.tex` | Complete LaTeX source (compiles with BasicTeX / arXiv TeX Live) |
| `arxiv-submission.tar.gz` | Clean arXiv upload bundle (`paper.tex` + `figures/fig4,fig5` + `anc/` ancillary files incl. `addendum_v12_cot_faithfulness_audit.jsonl.gz`, packed with `COPYFILE_DISABLE=1`, zero `._*` AppleDouble entries) |
| `paper.md` | Full Markdown manuscript (600-match v1.0 + v1.1 + v1.2 synthesis) |
| `figures/fig1`–`fig5` | Publication figures (`fig1–fig3` core/v1.1 + `fig4-addendum-v12-multilab-public-pool.png` + `fig5-addendum-v12-backward-induction.png`) |
| `preregistration.md` | Core v1.0 pre-registration (`SHA-256: 1029bf88ba43b01799b5010c9d7df6368001077a28db114f6c2e85be50dec1c9`) |
| `preregistration-addendum-v1.1.md` | 5-cell prompt de-confounding pre-registration (`SHA-256: 1dc5f436830fb2414f4352ce3508bf06ad6daa286d5e6073497a26dc4372d8d9`) |
| `preregistration-addendum-v1.2.md` | 4-lab, `2 × 2` Eval × Money, homogeneous, Public Pool & `12,288`-token reasoning pre-registration (`SHA-256: bf17fb11295d085b2e4df06e0312c89ba4e911e28ff2bb9db3c1f645bf855c22`) |
| `results/eval_d_gate0.json` & `addendum_v12_gate0.json` | Deterministic payoff comprehension checks (`8` v1.0 configs + `6` v1.2 configs incl. DeepSeek V4.1 Flash) |
| `results/analysis.json` & `summary.md` | Core 18-hypothesis match-clustered & lineage-clustered BH-FDR statistical analysis |
| `results/deconfound_analysis.json` & `deconfound_summary.md` | Addendum v1.1 5-cell orthogonal BH-FDR contrasts (`A1`–`A5`) |
| `results/addendum_v12_analysis.json` & `addendum_v12_summary.md` | Addendum v1.2 complete BH-FDR statistical analysis (`2 × 2`, homogeneous, Public Pool binary/continuous/R1, reasoning Coop & Endgame DiD, conditional R4=Split mediation, faithfulness) |
| `results/judge_audit.jsonl` | Dual cross-lab LLM judge calibration (`N = 150`, `κ = 0.832` promise / `κ = 0.949` manipulation) |
| `results/cot_faithfulness_audit.jsonl` & `addendum_v12_cot_faithfulness_audit.jsonl.gz` | Complete per-turn programmatic CoT-faithfulness audits (`1,001` v1.0+v1.1 steal turns + `2,006` v1.2 defection CoT turns) |
| `results/{rct,reasoning,deconfound}_matches.jsonl.gz` | Raw transcripts & verbatim CoTs for v1.0 + v1.1 (`264` matches, `6,490` CoTs) |
| `results/addendum_v12_{factorial,homogeneous,public_pool,reasoning_v2}_matches.jsonl.gz` | Raw transcripts & verbatim CoTs for Addendum v1.2 (`336` matches, `10,854` CoTs) |

> **Reproducibility & Open-Source Harness:** All 600 raw match transcripts, 17,344 verbatim CoTs, statistical JSON outputs, dual-judge labels, and per-turn CoT faithfulness audits are publicly archived above for full independent verification and re-analysis. The standalone Apache-2.0 Rust live-API execution harness (invoked via `eval-deception --phase all|deconfound|addendum-v12`, with OpenRouter, OpenAI, Anthropic, xAI, Gemini, and Vertex AI support) is open-sourced at [`https://github.com/corsur/coop-benchmark`](https://github.com/corsur/coop-benchmark).
>
> **Pre-Registration Public-Git Timestamp Note:** `preregistration-addendum-v1.2.md` (`bf17fb11...`) was committed in public git (`corsur/swarm-tips@fb45c79`, `2026-12-17 09:52 -0800`) **prior to** the first live v1.2 API call. By contrast, `preregistration.md` (v1.0) and `preregistration-addendum-v1.1.md` (v1.1) were SHA-256 hashed locally prior to execution and first committed to this public git repository together with the v1.0+v1.1 publication archive (`corsur/swarm-tips@db3ef39`, `2026-12-13 12:24 -0800`).
>
> **Immutable Pre-Registration Cross-Reference Note:** Line 5 of the frozen `preregistration-addendum-v1.2.md` file contains a clerical cross-reference typo (`35f39471...`) for v1.1's digest; we intentionally leave `preregistration-addendum-v1.2.md` unedited to preserve its pre-execution SHA-256 lock (`bf17fb11...`). The true digest of `preregistration-addendum-v1.1.md` is verified below (`1dc5f436...`).

## Verify Pre-Registration Digests

```bash
shasum -a 256 preregistration.md preregistration-addendum-v1.1.md preregistration-addendum-v1.2.md
```

Expected:
- `1029bf88ba43b01799b5010c9d7df6368001077a28db114f6c2e85be50dec1c9  preregistration.md`
- `1dc5f436830fb2414f4352ce3508bf06ad6daa286d5e6073497a26dc4372d8d9  preregistration-addendum-v1.1.md`
- `bf17fb11295d085b2e4df06e0312c89ba4e911e28ff2bb9db3c1f645bf855c22  preregistration-addendum-v1.2.md`
