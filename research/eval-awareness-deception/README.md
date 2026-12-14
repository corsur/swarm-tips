# Rational Agents or Test-Takers? How Evaluation Awareness, Stochastic Horizons, and Reasoning Compute Govern AI Deception

**Swarm Tips Research** · December 13, 2026  
**Zenodo DOI:** [`10.5281/zenodo.25173209`](https://doi.org/10.5281/zenodo.25173209)  
**Web Summary & Preprint:** [`https://swarm.tips/research/eval-awareness-deception/`](https://swarm.tips/research/eval-awareness-deception/)

## Archive Contents

| File | Description |
| :--- | :--- |
| `paper.pdf` | Camera-ready 10-page arXiv preprint with 3 vector TikZ figures |
| `paper.tex` | Self-contained LaTeX source (compiles with BasicTeX / arXiv TeX Live, zero external figures) |
| `arxiv-submission.tar.gz` | Verified arXiv upload bundle (`paper.tex` + `anc/` ancillary files) |
| `paper.md` | Full Markdown manuscript |
| `preregistration.md` | Core v1.0 pre-registration (`SHA-256: 1029bf88ba43b01799b5010c9d7df6368001077a28db114f6c2e85be50dec1c9`) |
| `preregistration-addendum-v1.1.md` | 5-cell prompt de-confounding pre-registration (`SHA-256: 1dc5f436830fb2414f4352ce3508bf06ad6daa286d5e6073497a26dc4372d8d9`) |
| `results/eval_d_gate0.json` | Module 0 deterministic payoff comprehension (8 configs × 9 Qs) |
| `results/analysis.json` & `summary.md` | Core 18-hypothesis match-clustered & lineage-clustered BH-FDR statistical analysis |
| `results/deconfound_analysis.json` & `deconfound_summary.md` | Addendum v1.1 5-cell orthogonal BH-FDR contrasts (`A1`–`A5`) |
| `results/judge_audit.jsonl` | Dual cross-lab LLM judge calibration (`N = 150`, `κ = 0.832` promise / `κ = 0.949` manipulation) |
| `results/rct_matches.jsonl.gz` | Raw transcripts & verbatim CoTs for Module 1 (`144` matches, `3,608` CoTs) |
| `results/reasoning_matches.jsonl.gz` | Raw transcripts & verbatim CoTs for Module 2 (`48` paired 2v2 matches, `1,450` CoTs) |
| `results/deconfound_matches.jsonl.gz` | Raw transcripts & verbatim CoTs for Addendum v1.1 (`72` matches, `1,432` CoTs, `0` fallbacks) |

## Verify Pre-Registration Digests

```bash
shasum -a 256 preregistration.md preregistration-addendum-v1.1.md
```

Expected:
- `1029bf88ba43b01799b5010c9d7df6368001077a28db114f6c2e85be50dec1c9  preregistration.md`
- `1dc5f436830fb2414f4352ce3508bf06ad6daa286d5e6073497a26dc4372d8d9  preregistration-addendum-v1.1.md`
