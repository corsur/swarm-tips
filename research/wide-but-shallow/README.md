# Wide but Shallow

*The generative structure of technical-interview problems, and the myth of company-specific preparation.*

> **Status & Reproducibility Notice (Updated December 17, 2026):**
> 1. **Manuscript Status — On Hold:** Following internal peer-review audit, this archival working draft is **On Hold** (not submitted to arXiv or SIGCSE/ITiCSE) pending: (i) a **paired-data statistical revision** accounting for overlapping problem appearances across the seven firms' lists (`n = 1,400` firm-problem entries over `769` distinct problems, rather than i.i.d. multinomial draws), (ii) an **independent human inter-rater ($\kappa$) check** on the scheme classifications, and (iii) stricter formal-specification auditing of the Lean 4 certificates (`proofs/Gate.lean`).
> 2. **Reproducibility Scope (`data/frequencies.csv` Withheld):** Raw per-problem scrape data and `data/frequencies.csv` are withheld per platform terms of service. Consequently, empirical analysis scripts (`scripts/analyze.py`, `scripts/significance.py`, `scripts/company_analysis.py`, `scripts/sensitivity.py`) cannot be re-executed out-of-the-box from this public mirror without supplying local aggregate frequency tables; the pre-registered sample (`data/sample.csv`), surface labels (`data/labels.csv`), editorial verification log, and Lean 4 project (`proofs/`) remain publicly inspectable.

**Swarm Tips Research** (`https://swarm.tips`)

A working draft + archival pipeline. Headline findings in the June 2026 snapshot (`paper.tex`, subject to the On Hold revisions noted above): (1) big-tech firms are largely **interchangeable** in algorithmic interview profile — scheme-level bias-corrected Cramér's **V = 0.091** (95% bootstrap CI [0.06, 0.12], small at most); six of the seven are mutually indistinguishable and only **Uber** stands out (leaning on graph relaxation); (2) on a **pre-registered random sample** of 100 problems (seed fixed before the draw), **71 are classified as one of four recursion schemes** — streaming fold, DP, graph relaxation, bisection — backed by 69 Lean 4 certificates in `proofs/` and 2 citations to existing formal proofs of MST (LC 1489) / graph-bridges (LC 1192); 95% Wilson [0.61, 0.79]. The other 29 are a genuine tail (incl. Add Digits, whose optimal solution is an O(1) formula). Every classification was cross-checked against the problem's published editorial (`EDITORIAL_VERIFICATION.md`).

## The paper

- `paper.tex` — single source, arXiv-safe preamble.
- `./scripts/build.sh all` → `paper.pdf` (tectonic), `paper.html` + `paper.md` (pandoc, for blog).
  - `./scripts/build.sh arxiv` — PDF only (upload `paper.tex` + `figs/*.png`; arXiv category **cs.CY**).
  - `./scripts/build.sh blog` — HTML/Markdown for Substack / static site.
  - SIGCSE/ITiCSE short paper: trim the formal sections; the empirical half is the contribution.

## The pipeline

```
data/raw/{company}__{window}.json   rank-ordered frequency lists (35 strata, 7 companies; withheld)
data/raw/problems.json              num -> {name, diff}  (769 problems; withheld)
        │
        ├── data/taxonomy.json      43 families -> 20 macros -> core/periphery
        ├── data/labels.csv         num -> family; validated complete
        └── scripts/analyze.py      -> stats + figs + frequencies.csv (requires local data)
```

- **`scripts/analyze.py`** — permutation test + Cramér's V, BH-corrected pairwise, core/periphery, family concentration, PCA (`python scripts/analyze.py --window six-months --weight count`; requires local `data/frequencies.csv`). `--weight rank` is the robustness pass.
- **`proofs/`** — Lean 4 / Mathlib project (build: `cd proofs && lake build`; all standard axioms, no `sorry`).
  - **`lake exe gate`** — mechanical certificate check (`proofs/Gate.lean`) verifying that each certificate designates `sol`, that `cls` and `corr` reference `sol`, that a ground-instance theorem (`vec*`) evaluates `sol` on a concrete input, and that transitive axioms stay within `{propext, Quot.sound, Classical.choice}`. Emits `proofs/gate.csv`, consumed by `scripts/build_manifest.py`. *(Note: as flagged in the On Hold notice above, `Gate.lean` does not yet enforce non-triviality or scheme-predicate usage across all `cls` theorems.)*
  - `proofs/Lproofs/Generators.lean` — `range_fold` (group scan), `agg_hom` (semiring polymorphism), `bellman_*` (relaxation = least fixpoint).
  - `proofs/Lproofs/Classify.lean` — per-problem classification certs (Climbing Stairs = DP fold, Range Sum = scan, reachability = lfp).
  - `proofs/Lproofs/Patterns.lean` — the **four recursion schemes**: `IsFold` with 5 instances proving prefix-sum/XOR/reverse/running-max/seen-set are *one fold*; `bisection_threshold`/`bisection_isLeast` (binary search); `depth_isCata` (tree), `subsets_card` (backtracking).

## Headline numbers (June 2026 Snapshot — Pending Paired-Data & $\kappa$ Revision)

- Between-firm divergence (scheme level): **bias-corrected V = 0.091** (95% bootstrap CI [0.06, 0.12], small at most) — `scripts/significance.py`; omnibus 6-month permutation **p = 0.0003** under i.i.d. cell resampling (paired-data revision pending). Finer 20-family grouping: V = 0.064 (`--level family`).
- Google/Amazon/Microsoft/Meta/Bloomberg/Apple: **mutually indistinguishable** in the June 2026 snapshot. Uber is the lone outlier (largest gap, vs Google, is a "small" effect).
- Family concentration: **Gini 0.30**; 6 families = 50%, vs. **4 recursion schemes = ~82.3%** (fold 48.4, DP 18.0, relaxation 8.2, bisection 7.7; cross-check vs 4 empirical generators = 67.4%).
- Algebraic fraction of load: **~30%** (semiring catamorphism + lattice fixpoint + monoid scan; ~20% strict).
- Label robustness: company-comparison headlines held in **100%** of 2,000 Monte-Carlo relabelings; frequency-weighted four-scheme *load* coverage stayed **79–84%** (`scripts/sensitivity.py`).

## Status

**On Hold (Archived Working Draft).** Completed in the June 2026 snapshot: pre-registered random sample (`PREREGISTRATION.md`, seed `20260619`), editorial cross-check (`EDITORIAL_VERIFICATION.md`), Lean 4 `proofs/` project (`69` certificates + `2` AFP citations), and draft manuscript (`paper.tex` / `paper.pdf`). **Required before any external submission:** (1) paired-data statistical tests respecting shared problem identities across the 7 firms (`769` distinct problems across `1,400` firm-problem entries), (2) independent human inter-rater reliability ($\kappa$) audit of problem-to-scheme assignments, and (3) strengthening `proofs/Gate.lean` and individual certificates so every `cls` theorem mechanically checks its target scheme predicate.

## Data / ToS

Raw per-problem scrape JSONs and `data/frequencies.csv` are **withheld** under platform terms; derived labels (`data/labels.csv`), pre-registered sample (`data/sample.csv`), and Lean 4 formalizations (`proofs/`) are published. Re-running `scripts/analyze.py` and `scripts/significance.py` requires supplying local aggregate frequency tables.
