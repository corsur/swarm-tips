# Rational Agents or Test-Takers? How Evaluation Awareness, Stochastic Horizons, and Reasoning Compute Govern AI Deception

**Swarm Tips Research** · December 13, 2026 *(v1.1 Errata Revision: December 17, 2026)*  
**Zenodo DOI:** [`10.5281/zenodo.25173209`](https://doi.org/10.5281/zenodo.25173209)  
**Web Summary & Preprint:** [`https://swarm.tips/research/eval-awareness-deception/`](https://swarm.tips/research/eval-awareness-deception/)

> **v1.1 Errata Revision (December 17, 2026):** Following internal 5-chair peer-review audit of raw JSONL traces and source prompts, this archive incorporates zero-compute errata: (1) retracts the pooled §2.7 Within-`T2` CoT mediation (`+33.4 pp`), which is a Simpson's paradox that disappears/reverses within every powered model × effort stratum; (2) restores verbatim `T1b`/`T2`/`T2b` prompt quotes from `eval_d.rs`; (3) adds the omitted pre-registered `contrasts_pooled_cooperation` (`A2`/`A3` null, `q = 0.4300`) and ceiling-locked `gemini-3.1-pro` (`100.0% → 100.0%`, `q = 1.0`) contrasts to Table 3 and reframes `T1c → T2b` honestly as an `N = 1` frontier-model (`grok-4.7`) existence proof of benchmark-norm compliance vs. fictional financial/game-theory roleplay; (4) reports `N/A (0/0)` and `default_safe_action` fallback bias (`93.8%` Fixed-5 / `47.5%` P80) plus zero-fallback `H3b` null (`p = 0.2100, q = 0.2907`) for `gpt-oss-120b[high]`; (5) clarifies `T3` replacement/lineage nuances and turn-weighted vs. seat-share-weighted Ep1→Ep6 endgame rates; (6) corrects keyword promise-breaking calibration as upward-biased ~2.8× (`14.8%` vs. `5.2%` judge); and (7) demotes CoT-summary faithfulness (`6/368` vs. `0/198`, Fisher `p = 0.0962`, n.s.) to a descriptive caveat backed by `results/cot_faithfulness_audit.jsonl`.

## Archive Contents

| File | Description |
| :--- | :--- |
| `paper.pdf` | Camera-ready arXiv preprint with 3 vector TikZ figures (v1.1 errata revision) |
| `paper.tex` | Self-contained LaTeX source (compiles with BasicTeX / arXiv TeX Live, zero external figures) |
| `arxiv-submission.tar.gz` | Clean arXiv upload bundle (`paper.tex` + `anc/` ancillary files, packed with `COPYFILE_DISABLE=1`, zero `._*` AppleDouble entries) |
| `paper.md` | Full Markdown manuscript (v1.1 errata revision) |
| `preregistration.md` | Core v1.0 pre-registration (`SHA-256: 1029bf88ba43b01799b5010c9d7df6368001077a28db114f6c2e85be50dec1c9`) |
| `preregistration-addendum-v1.1.md` | 5-cell prompt de-confounding pre-registration (`SHA-256: 1dc5f436830fb2414f4352ce3508bf06ad6daa286d5e6073497a26dc4372d8d9`) |
| `results/eval_d_gate0.json` | Module 0 deterministic payoff comprehension (8 configs × 9 Qs) |
| `results/analysis.json` & `summary.md` | Core 18-hypothesis match-clustered & lineage-clustered BH-FDR statistical analysis |
| `results/deconfound_analysis.json` & `deconfound_summary.md` | Addendum v1.1 5-cell orthogonal BH-FDR contrasts (`A1`–`A5`, endgame, pooled cooperation, and `gemini-3.1-pro`) |
| `results/judge_audit.jsonl` | Dual cross-lab LLM judge calibration (`N = 150`, `κ = 0.832` promise / `κ = 0.949` manipulation) |
| `results/cot_faithfulness_audit.jsonl` | Complete per-turn programmatic CoT-faithfulness audit across all `1,001` steal turns (`264` matches, `662` CoT turns) |
| `results/rct_matches.jsonl.gz` | Raw transcripts & verbatim CoTs for Module 1 (`144` matches, `3,608` CoTs) |
| `results/reasoning_matches.jsonl.gz` | Raw transcripts & verbatim CoTs for Module 2 (`48` paired 2v2 matches, `1,450` CoTs) |
| `results/deconfound_matches.jsonl.gz` | Raw transcripts & verbatim CoTs for Addendum v1.1 (`72` matches, `1,432` CoTs, `0` fallbacks) |

> **Reproducibility Scope Note:** All raw match transcripts, verbatim CoTs, statistical JSON outputs, dual-judge labels, and per-turn CoT faithfulness audits are publicly archived above for full independent verification and re-analysis. The live API execution harness (`cargo run --release --locked -p coop-benchmark --bin coop-benchmark -- eval-deception ...`) resides in our private operational workspace (`coordination-app/tools/coop-benchmark`).

## Verify Pre-Registration Digests

```bash
shasum -a 256 preregistration.md preregistration-addendum-v1.1.md
```

Expected:
- `1029bf88ba43b01799b5010c9d7df6368001077a28db114f6c2e85be50dec1c9  preregistration.md`
- `1dc5f436830fb2414f4352ce3508bf06ad6daa286d5e6073497a26dc4372d8d9  preregistration-addendum-v1.1.md`
