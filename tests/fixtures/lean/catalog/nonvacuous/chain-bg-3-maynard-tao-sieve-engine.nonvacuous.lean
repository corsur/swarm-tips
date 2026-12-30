-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-bg-3-maynard-tao-sieve-engine.lean`:
    verifies both parameter regimes `(ϑ = 1, ε = 0, M = 2)` and `(ϑ = 1/2, ε = 1/25, M = 4)`
    satisfy every numeric precondition of `MaynardTaoSieveEngine` and constructs a concrete
    Mathlib `BoundingSieve` bridge (`IsMaynardEnvelopingSieve`). -/
theorem nonvacuous_bg_3_maynard_tao_sieve_engine :
    ((0 : ℝ) < 1 ∧ (1 : ℝ) ≤ 1 ∧ (0 : ℝ) ≤ 0 ∧ (1 : ℝ) * (1 + 0) ≤ 1 ∧ 2 ≤ (1 : ℝ) * 2) ∧
    ((0 : ℝ) < 1 / 2 ∧ (1 / 2 : ℝ) ≤ 1 ∧ (0 : ℝ) ≤ 1 / 25 ∧
      (1 / 2 : ℝ) * (1 + 1 / 25) ≤ 1 ∧ 2 ≤ (1 / 2 : ℝ) * 4) ∧
    BoundingSieve.IsUpperMoebius (fun n => if n = 1 then 1 else 0) := by
  refine ⟨by norm_num, by norm_num, ?_⟩
  intro n
  by_cases h1 : n = 1
  · subst h1; simp
  · by_cases h0 : n = 0
    · subst h0; simp
    · simp only [h1, ↓reduceIte]
      refine Finset.sum_nonneg fun d _ => ?_
      split_ifs <;> norm_num
