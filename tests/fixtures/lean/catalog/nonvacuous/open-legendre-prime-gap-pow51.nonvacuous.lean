-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1
import Mathlib.Tactic.NormNum

/-- Machine-checked non-vacuity witness for `open-legendre-prime-gap-pow51.lean`:
    at `x = 4`, the prime `p = 5` lies in `(4, 4 + 4^{51/100}]`. -/
theorem nonvacuous_open_legendre_prime_gap_pow51 :
    Nat.Prime 5 ∧ (4 : ℝ) < (5 : ℝ) ∧
    (5 : ℝ) ≤ (4 : ℝ) + (4 : ℝ) ^ (51 / 100 : ℝ) := by
  refine ⟨by decide, by norm_num, ?_⟩
  have h1 : (1 : ℝ) ≤ (4 : ℝ) ^ (51 / 100 : ℝ) :=
    Real.one_le_rpow (by norm_num) (by norm_num)
  linarith
