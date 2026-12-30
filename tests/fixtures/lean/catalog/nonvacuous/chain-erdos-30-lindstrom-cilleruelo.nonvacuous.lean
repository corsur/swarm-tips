-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1
import Mathlib.Tactic.NormNum

/-- Machine-checked non-vacuity witness for `chain-erdos-30-lindstrom-cilleruelo.lean`:
    `A = {1, 2, 5} ⊆ {1, ..., 6}` is a 3-element Sidon set satisfying the Lindström–Cilleruelo
    upper bound `3 ≤ √6 + 6^{1/4} + 1`. -/
theorem nonvacuous_chain_erdos_30_lindstrom_cilleruelo :
    1 ≤ 6 ∧ IsSidonIn 6 {1, 2, 5} ∧
    (({1, 2, 5} : Finset ℕ).card : ℝ) ≤ Real.sqrt (6 : ℝ) + (6 : ℝ) ^ (1 / 4 : ℝ) + 1 := by
  refine ⟨by decide, ⟨by decide, by decide⟩, ?_⟩
  have hcard : ({1, 2, 5} : Finset ℕ).card = 3 := by decide
  rw [hcard]
  have hsq : (2 : ℝ) ≤ Real.sqrt (6 : ℝ) := by
    rw [← Real.sqrt_sq (by norm_num : (0 : ℝ) ≤ 2)]
    exact Real.sqrt_le_sqrt (by norm_num)
  have hpow : (1 : ℝ) ≤ (6 : ℝ) ^ (1 / 4 : ℝ) :=
    Real.one_le_rpow (by norm_num) (by norm_num)
  norm_num
  linarith
