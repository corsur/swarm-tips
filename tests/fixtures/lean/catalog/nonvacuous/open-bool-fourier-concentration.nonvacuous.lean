-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BoolFourier.Defs.V2
import Mathlib.Tactic.NormNum

private def constFalse0 : (Fin 0 → Bool) → Bool := fun _ => false

private lemma walsh_constFalse0 :
    walshFourierCoeff 0 (fun x => boolSign (constFalse0 x)) ∅ = 1 := by
  unfold walshFourierCoeff boolExpect chi constFalse0 boolSign
  simp [Finset.sum_const, Fintype.card_fun]

/-- Machine-checked non-vacuity witness for `open-bool-fourier-concentration.lean`:
    for `C = 1 > 0`, `ε = 1/2 > 0`, and `constFalse0`, the singleton Fourier family `{∅}`
    has size `1 ≤ exp(1 * 0 / (1/2))` and captures weight `1 ≥ 1 - 1/2`. -/
theorem nonvacuous_open_bool_fourier_concentration :
    (0 < (1 : ℝ)) ∧ (0 < (1 / 2 : ℝ)) ∧
    ∃ F : Finset (Finset (Fin 0)),
      (F.card : ℝ) ≤ Real.exp ((1 : ℝ) * totalInfluence 0 constFalse0 / (1 / 2 : ℝ)) ∧
      1 - (1 / 2 : ℝ) ≤ Finset.sum F
        (fun S => (walshFourierCoeff 0 (fun x => boolSign (constFalse0 x)) S) ^ 2) := by
  refine ⟨by norm_num, by norm_num, {∅}, ?_, ?_⟩
  · have hI : totalInfluence 0 constFalse0 = 0 := by unfold totalInfluence; simp
    rw [hI]
    simp
  · rw [Finset.sum_singleton, walsh_constFalse0]
    norm_num
