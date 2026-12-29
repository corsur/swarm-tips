-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-bg-c3a-polymath-m50-eps-gt-4.lean`:
    verifies that `polymathSimplex 50 (1 / 25)` strictly enlarges the standard simplex
    `polymathSimplex 50 0` via the explicit vector `fun _ => 1 / 49` (which satisfies every
    `(k-1)`-sum `49/49 = 1` and total sum `50/49 ≤ 1 + 1/25`, yet lies outside `Δ₅₀`). -/
theorem nonvacuous_bg_c3a_polymath_m50_eps_gt_4 :
    (fun _ : Fin 50 => (1 / 49 : ℝ)) ∈ polymathSimplex 50 (1 / 25) ∧
    (fun _ : Fin 50 => (1 / 49 : ℝ)) ∉ polymathSimplex 50 0 := by
  constructor
  · refine ⟨fun _ => by norm_num, ?_, ?_⟩
    · simp only [Finset.sum_const, Finset.card_univ, Fintype.card_fin, nsmul_eq_mul]
      norm_num
    · intro j
      simp only [Finset.sum_const, Finset.card_erase_of_mem (Finset.mem_univ j),
        Finset.card_univ, Fintype.card_fin, nsmul_eq_mul]
      norm_num
  · intro h
    have hle := h.2.1
    simp only [Finset.sum_const, Finset.card_univ, Fintype.card_fin, nsmul_eq_mul] at hle
    norm_num at hle
