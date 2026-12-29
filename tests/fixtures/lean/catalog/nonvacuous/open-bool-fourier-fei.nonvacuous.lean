-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BoolFourier.Defs.V2
import Mathlib.Tactic.NormNum

private def constFalse0 : (Fin 0 → Bool) → Bool := fun _ => false

private lemma univ_finset_fin0 : (Finset.univ : Finset (Finset (Fin 0))) = {∅} := by
  ext S
  simp only [Finset.mem_univ, Finset.mem_singleton, true_iff]
  exact Finset.eq_empty_of_isEmpty S

private lemma walsh_constFalse0 :
    walshFourierCoeff 0 (fun x => boolSign (constFalse0 x)) ∅ = 1 := by
  unfold walshFourierCoeff boolExpect chi constFalse0 boolSign
  simp [Finset.sum_const]

/-- Machine-checked non-vacuity witness for `open-bool-fourier-fei.lean`:
    for `C = 1 > 0` and the constant Boolean function on `0` bits,
    `fourierEntropy 0 f = 0 ≤ 1 * totalInfluence 0 f = 0`. -/
theorem nonvacuous_open_bool_fourier_fei :
    (0 < (1 : ℝ)) ∧
    fourierEntropy 0 constFalse0 ≤ (1 : ℝ) * totalInfluence 0 constFalse0 := by
  refine ⟨by norm_num, ?_⟩
  have hH : fourierEntropy 0 constFalse0 = 0 := by
    unfold fourierEntropy
    rw [univ_finset_fin0, Finset.sum_singleton, walsh_constFalse0]
    simp [Real.negMulLog]
  have hI : totalInfluence 0 constFalse0 = 0 := by
    unfold totalInfluence
    simp
  rw [hH, hI]
  norm_num
