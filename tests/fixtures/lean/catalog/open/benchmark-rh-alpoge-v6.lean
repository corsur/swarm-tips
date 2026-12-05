-- @lean-policy: 6
import Mathlib.NumberTheory.LSeries.RiemannZeta

/-- Verified Frontier Benchmark (Policy v6 `export-kernel`, Lean `v4.35.0` + Mathlib `56a00585`):
    Mathlib's canonical statement of the Riemann Hypothesis, proved in Lean 4 by
    Levent Alpöge with Claude (Nov 20, 2026, `alpo.ge/remark.pdf`) and compacted by
    Luke Sernau / Anthropic (`github.com/lsernau/grh-lean`, `grh-compact`).

    Posted intentionally as a capped (`0.025 SOL`) end-to-end benchmark so external
    solvers can test submitting multi-gigabyte `lean4export` `.ndjson.zst` proofs
    through dual external kernels (`con-leche --compare` + `con-ron --compare` / `nanoda_bin`). -/
def statementProp : Prop := RiemannHypothesis
