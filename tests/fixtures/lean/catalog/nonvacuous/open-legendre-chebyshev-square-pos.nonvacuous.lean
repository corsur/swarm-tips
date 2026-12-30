-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1
import Mathlib.Tactic.NormNum

/-- Machine-checked non-vacuity witness for `open-legendre-chebyshev-square-pos.lean`:
    at `n = 1`, `θ((1 + 1)² - 1) - θ(1²) = θ(3) - θ(1) = log 2 + log 3 > 0`. -/
theorem nonvacuous_open_legendre_chebyshev_square_pos :
    0 < 1 ∧ 0 < chebyshevTheta ((1 + 1) ^ 2 - 1) - chebyshevTheta (1 ^ 2) := by
  refine ⟨Nat.one_pos, ?_⟩
  unfold chebyshevTheta
  have h3 : (Finset.Icc 1 ((1 + 1) ^ 2 - 1)).filter Nat.Prime = {2, 3} := by decide
  have h1 : (Finset.Icc 1 (1 ^ 2)).filter Nat.Prime = ∅ := by decide
  rw [h3, h1]
  simp only [Finset.sum_empty, sub_zero, Finset.sum_pair (by decide : (2 : ℕ) ≠ 3), Nat.cast_ofNat]
  have hl2 : 0 < Real.log (2 : ℝ) := Real.log_pos (by norm_num)
  have hl3 : 0 < Real.log (3 : ℝ) := Real.log_pos (by norm_num)
  linarith
