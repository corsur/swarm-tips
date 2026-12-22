# Wide but Shallow

*The generative structure of technical-interview problems, and the myth of company-specific preparation.*

> **Status & Reproducibility Notice (Updated December 22, 2026):**
> 1. **Audit Remediation Applied & Remaining Work:** Following internal audit, we have: (i) upgraded `scripts/significance.py` to use **Cohen (1988) $df^*$-scaled thresholds** (`0.05 / 0.15 / 0.25` for $df^* = 4$ instead of `0.10 / 0.30`), compare **uncorrected `raw_V` against `null_expected_V`** (eliminating double-subtraction of Bergsma `corrected_V` against uncorrected null), apply **Benjamini–Hochberg FDR** to all 21 pairwise comparisons, and perform **problem-clustered bootstrap resampling** (grouping overlapping firm appearances by cluster ID across `M = 548` distinct clusters in the `all` window / `769` across all windows); (ii) committed **ToS-compliant aggregated/anonymized contingency datasets** (`data/company_scheme_contingency.csv` and `data/company_clusters_anonymized.csv`, zero scraped LeetCode problem IDs or rankings, unweighted `weight = 1.0`) so `scripts/analyze.py`, `scripts/significance.py`, `scripts/company_analysis.py`, and `scripts/make_scheme_fig.py` run cleanly out of the box; (iii) reconciled `LC 270` (`bisection`) and `LC 736` (`dp`) in `data/sample.csv`; and (iv) hardened `proofs/Gate.lean` (`lake exe gate`) to reject bare definitional-unfolding `rfl` `cls` proofs and enforce explicit scheme-predicate usage (`IsFold` / `IsRightFold` / `Tree.fold` / `reachOp` / `bisection_threshold`), auditing **45 / 69 strictly conforming certificates** vs. **24 / 69 helper-identity certificates** (`11` bare-`rfl` + `13` non-`rfl`). An independent human inter-rater ($\kappa$) audit and refactoring the remaining 24 helper-identity `cls` proofs onto explicit scheme predicates remain queued before external venue submission.
> 2. **Reproducibility Scope (ToS-Compliant Anonymized Data):** Raw per-problem scrape JSONs (`data/raw/*__*.json`) and unanonymized `data/frequencies.csv` remain withheld per platform terms of service (so `scripts/sensitivity.py`'s per-problem-ID perturbation still requires local `data/raw/`). All headline statistical scripts (`analyze.py`, `significance.py`, `company_analysis.py`, `make_scheme_fig.py`) now execute end-to-end out of the box on `data/company_clusters_anonymized.csv` and `data/company_scheme_contingency.csv`, and `proofs/` builds and verifies directly via `lake build && lake exe gate`.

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

- **`scripts/analyze.py`**, **`scripts/significance.py`**, **`scripts/company_analysis.py`** — runnable out of the box on `data/company_clusters_anonymized.csv` / `data/company_scheme_contingency.csv` (`python scripts/significance.py --self-test`, `python scripts/significance.py --window all --level scheme`, `python scripts/company_analysis.py --window all`, `python scripts/analyze.py --window all --weight count`). `--weight rank` requires local `data/raw/`.
- **`proofs/`** — Lean 4 / Mathlib project (build: `cd proofs && lake build && lake exe gate`; all standard axioms, zero `sorry`).
  - **`lake exe gate`** — hardened mechanical certificate check (`proofs/Gate.lean`) verifying that each certificate designates `sol`, that `cls` and `corr` reference `sol`, that `cls` is **not** a bare definitional-unfolding `rfl` proof and explicitly references a canonical scheme predicate (`IsFold` / `IsRightFold` / `Tree.fold` / `reachOp` / `bisection_threshold`), that a closed ground-instance theorem (`vec*`) evaluates `sol` on a concrete input, and that transitive axioms stay within `{propext, Quot.sound, Classical.choice}`. Emits `proofs/gate.csv`, consumed by `scripts/build_manifest.py`.
  - **Exact Hardened Gate Audit (`proofs/gate.csv`):** Of the `69` building Lean certificates (`+ 2` AFP citations = `71/100` editorial-verified in-scheme sample):
    - **`45 / 69` PASS** strict scheme-predicate + non-`rfl` gate (`21` `IsFold`/`IsRightFold`, `10` `Tree.fold`, `8` `reachOp`, `6` `bisection_threshold`; `45/100` sample lower bound, 95% Wilson `[0.36, 0.55]`, or `47/100` with AFP citations).
    - **`24 / 69` FAIL** the hardened `cls` check (`11` bare definitional-`rfl` unfolding proofs: `LC 120, 139, 314, 541, 736, 759, 1268, 1387, 2149, 2791, 2858`; and `13` non-`rfl` problem-specific helper/recurrence identities: `LC 88, 142, 188, 516, 986, 1166, 1823, 1868, 1915, 2912, 3043, 3466, 3742`).
  - `proofs/Lproofs/Generators.lean` — `range_fold` (group scan), `agg_hom` (semiring polymorphism), `bellman_*` (relaxation = least fixpoint).
  - `proofs/Lproofs/Classify.lean` — per-problem classification certs (Climbing Stairs = DP fold, Range Sum = scan, reachability = lfp).
  - `proofs/Lproofs/Patterns.lean` — the **four recursion schemes**: `IsFold` with 5 instances proving prefix-sum/XOR/reverse/running-max/seen-set are *one fold*; `bisection_threshold`/`bisection_isLeast` (binary search); `depth_isCata` (tree), `subsets_card` (backtracking).

## Headline numbers (June 2026 Snapshot — Pending Paired-Data & $\kappa$ Revision)

- Between-firm divergence (scheme level, `window = all`, unweighted `weight = 1.0`, `N = 1,400` over `M = 548` distinct problem clusters, $df^* = 4$ Cohen cutoffs `0.05 / 0.15 / 0.25`): **raw V = 0.112** vs. pure-noise floor `0.065` ($p = 1.8 \times 10^{-6}$); **Bergsma bias-corrected V = 0.091** (null baseline `0.000`, problem-clustered 95% CI `[0.060, 0.122]`, bounded strictly below medium `0.150`) — `scripts/significance.py`. Finer 20-family grouping ($df^* = 6$): raw V = `0.133` vs. noise floor `0.116` ($p = 0.018$), bias-corrected V = `0.064` (`--level family`).
- Pairwise BH-FDR (`21` firm pairs, $df^* = 1$ cutoffs `0.10 / 0.30 / 0.50`): **Uber** differs significantly from all six peers (`6/6` pairs, $q \le 0.0086$; largest gap vs. Google: bias-corrected `V = 0.288`, CI `[0.206, 0.367]`); all `15/15` pairs among Google/Amazon/Microsoft/Meta/Bloomberg/Apple are mutually indistinguishable ($q \ge 0.287$).
- Family concentration: **Gini 0.30**; 6 families = 50%, vs. **4 recursion schemes = ~82.3%** (fold 48.4, DP 18.0, relaxation 8.2, bisection 7.7; cross-check vs 4 empirical generators = 67.4%).
- Algebraic fraction of load: **~30%** (semiring catamorphism + lattice fixpoint + monoid scan; ~20% strict).
- Label robustness: company-comparison headlines held in **100%** of 2,000 Monte-Carlo relabelings; frequency-weighted four-scheme *load* coverage stayed **79–84%** (`scripts/sensitivity.py`).

## Status

**Working Draft (Audit-Hardened Dec 2026).** Completed: pre-registered random sample (`PREREGISTRATION.md`, seed `20260619`, editorial-reconciled `data/sample.csv`), editorial cross-check (`EDITORIAL_VERIFICATION.md`), ToS-compliant anonymized contingency datasets (`data/company_scheme_contingency.csv`, `data/company_clusters_anonymized.csv`), problem-clustered resampling + $df^*$-scaled Cohen thresholds + BH-FDR pairwise tests (`scripts/significance.py`), hardened mechanical Lean 4 gate (`proofs/Gate.lean`: `45/69` strictly conforming scheme-predicate certificates, `24/69` helper-identity certificates), and compiled manuscript (`paper.tex` / `paper.pdf`). **Remaining before external venue submission:** (1) independent human inter-rater reliability ($\kappa$) audit of problem-to-scheme assignments, and (2) refactoring the remaining 24 helper-identity `cls` certificates onto explicit scheme predicates.

## Data / ToS

Raw per-problem scrape JSONs (`data/raw/`) and unanonymized `data/frequencies.csv` are **withheld** under platform terms; aggregated/anonymized contingency tables (`data/company_scheme_contingency.csv`, `data/company_clusters_anonymized.csv`), derived labels (`data/labels.csv`), editorial-reconciled pre-registered sample (`data/sample.csv`), and Lean 4 formalizations (`proofs/`) are published so `analyze.py`, `significance.py`, `company_analysis.py`, and `make_scheme_fig.py` run cleanly out of the box.
