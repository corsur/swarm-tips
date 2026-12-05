import Mathlib.NumberTheory.LSeries.RiemannZeta

/-! Non-vacuity witness for `benchmark-rh-alpoge-v6.lean`:
    Proves that Mathlib's `riemannZeta` is non-degenerate (`riemannZeta 0 = -1 / 2 ≠ 0`)
    and has an explicit trivial zero (`riemannZeta (-2) = 0`), confirming `RiemannHypothesis`
    is a well-typed, non-vacuous proposition over `ℂ`. Zero `sorry`, zero extra axioms. -/

theorem riemannZeta_zero_ne_zero : riemannZeta 0 ≠ 0 := by
  rw [riemannZeta_zero]
  norm_num

theorem riemannZeta_neg_two_eq_zero : riemannZeta (-2) = 0 := by
  simpa using riemannZeta_neg_two_mul_nat_add_one 0
