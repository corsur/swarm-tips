-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-bg-2-maynard-m5-gt-2.lean`:
    verifies `polymathSimplex 5 0` contains the origin and interior point `fun _ => 1 / 10`
    while excluding `fun _ => 1`, and evaluates `MvPolynomial.eval` of constant `1`. -/
theorem nonvacuous_bg_2_maynard_m5_gt_2 :
    (fun _ : Fin 5 => (0 : ℝ)) ∈ polymathSimplex 5 0 ∧
    (fun _ : Fin 5 => (1 / 10 : ℝ)) ∈ polymathSimplex 5 0 ∧
    (fun _ : Fin 5 => (1 : ℝ)) ∉ polymathSimplex 5 0 ∧
    MvPolynomial.eval (fun _ : Fin 5 => (0 : ℝ)) (1 : MvPolynomial (Fin 5) ℝ) = 1 := by
  refine ⟨?_, ?_, ?_, by simp⟩
  · refine ⟨fun _ => le_refl _, by simp, fun j => by simp⟩
  · refine ⟨fun _ => by norm_num, by norm_num [Fin.sum_univ_five], fun j => ?_⟩
    have hsum : Finset.sum (Finset.univ.erase j) (fun _ : Fin 5 => (1 / 10 : ℝ)) = 4 / 10 := by
      simp [Finset.card_erase_of_mem (Finset.mem_univ j)]
      norm_num
    rw [hsum]; norm_num
  · intro h
    have hle := h.2.1
    norm_num [Fin.sum_univ_five] at hle
