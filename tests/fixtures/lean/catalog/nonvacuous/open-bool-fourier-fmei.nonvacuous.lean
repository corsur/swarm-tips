-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BoolFourier.Defs.V2
import Mathlib.Tactic.NormNum

private def constFalse0 : (Fin 0 → Bool) → Bool := fun _ => false

private lemma walsh_constFalse0 :
    walshFourierCoeff 0 (fun x => boolSign (constFalse0 x)) ∅ = 1 := by
  unfold walshFourierCoeff boolExpect chi constFalse0 boolSign
  simp [Finset.sum_const]

/-- Machine-checked non-vacuity witness for `open-bool-fourier-fmei.lean`:
    for `C = 1 > 0` and `constFalse0`, `maxFourierSq 0 constFalse0 = 1`, so
    `fourierMinEntropy 0 constFalse0 = 0 ≤ 1 * totalInfluence 0 constFalse0 = 0`. -/
theorem nonvacuous_open_bool_fourier_fmei :
    (0 < (1 : ℝ)) ∧
    fourierMinEntropy 0 constFalse0 ≤ (1 : ℝ) * totalInfluence 0 constFalse0 := by
  refine ⟨by norm_num, ?_⟩
  have hM : maxFourierSq 0 constFalse0 = 1 := by
    unfold maxFourierSq
    let g : Finset (Fin 0) → ℝ :=
      fun S => (walshFourierCoeff 0 (fun x => boolSign (constFalse0 x)) S) ^ 2
    have hsub : ∀ S : Finset (Fin 0), g S = 1 := by
      intro S
      dsimp [g]
      rw [Finset.eq_empty_of_isEmpty S, walsh_constFalse0]
      norm_num
    apply le_antisymm
    · exact Finset.sup'_le _ _ (fun S _ => le_of_eq (hsub S))
    · exact le_trans (le_of_eq (hsub ∅).symm) (Finset.le_sup' g (Finset.mem_univ ∅))
  have hI : totalInfluence 0 constFalse0 = 0 := by unfold totalInfluence; simp
  unfold fourierMinEntropy
  rw [hM, hI]
  norm_num
