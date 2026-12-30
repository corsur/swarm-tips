-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Condorcet.Defs.V1
import Mathlib.Tactic.NormNum

/-- Machine-checked non-vacuity witness for `open-condorcet4-probabilistic-certificate.lean`:
    for `m = 3` candidates and `n = 1` voter with identity ranking, the point-mass distribution
    on `{0} ∈ committeesLe 3 4` has total mass `1` and expected violation count `0 < 1`. -/
theorem nonvacuous_open_condorcet4_probabilistic_certificate :
    ∃ (μ : Finset (Fin 3) → ℝ),
      (∀ S ∈ committeesLe 3 4, 0 ≤ μ S) ∧
      (Finset.sum (committeesLe 3 4) μ = 1) ∧
      (Finset.sum (committeesLe 3 4)
        (fun S => μ S * (condorcetViolationCount (fun _ : Fin 1 => Equiv.refl (Fin 3)) S : ℝ)) < 1) := by
  let S0 : Finset (Fin 3) := {0}
  have hmem : S0 ∈ committeesLe 3 4 := by decide
  have hviol : condorcetViolationCount (fun _ : Fin 1 => Equiv.refl (Fin 3)) S0 = 0 := by decide
  refine ⟨fun S => if S = S0 then 1 else 0, ?_, ?_, ?_⟩
  · intro S _; dsimp only; split_ifs <;> norm_num
  · rw [← Finset.add_sum_erase _ _ hmem, if_pos rfl,
      Finset.sum_eq_zero (fun S hS => if_neg (Finset.mem_erase.mp hS).1), add_zero]
  · have hterm : ∀ S : Finset (Fin 3),
        (if S = S0 then (1 : ℝ) else 0) *
          (condorcetViolationCount (fun _ : Fin 1 => Equiv.refl (Fin 3)) S : ℝ) = 0 := by
      intro S
      by_cases hS : S = S0
      · subst hS; simp [hviol]
      · simp [hS]
    simp_rw [hterm, Finset.sum_const_zero]
    norm_num
