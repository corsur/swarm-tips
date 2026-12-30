-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.BoolFourier.Defs.V2
import Mathlib.Tactic.NormNum

private def constFalse0 : (Fin 0 → Bool) → Bool := fun _ => false

private lemma walsh_constFalse0 :
    walshFourierCoeff 0 (fun x => boolSign (constFalse0 x)) ∅ = 1 := by
  unfold walshFourierCoeff boolExpect chi constFalse0 boolSign
  simp [Finset.sum_const]

/-- Machine-checked non-vacuity witness for `open-bool-fourier-mansour.lean`:
    `parityFin 2` is a nontrivial width-2 DNF, and `constFalse0` is a width-0 DNF satisfying
    Mansour's Fourier concentration inequality at `C = 1`, `ε = 1/2`. -/
theorem nonvacuous_open_bool_fourier_mansour :
    IsWidthWDNF 2 (parityFin 2) ∧
    IsWidthWDNF 0 constFalse0 ∧
    (0 < (1 : ℝ)) ∧ (0 < (1 / 2 : ℝ)) ∧
    ∃ F : Finset (Finset (Fin 0)),
      (F.card : ℝ) ≤ Real.exp ((1 : ℝ) * (0 : ℝ) / (1 / 2 : ℝ)) ∧
      1 - (1 / 2 : ℝ) ≤ Finset.sum F
        (fun S => (walshFourierCoeff 0 (fun x => boolSign (constFalse0 x)) S) ^ 2) := by
  refine ⟨?_, ⟨[], (fun t ht => by cases ht), fun _ => rfl⟩, by norm_num, by norm_num, {∅}, ?_, ?_⟩
  · refine ⟨[ [.lit ⟨0, by decide⟩ false, .lit ⟨1, by decide⟩ true],
              [.lit ⟨0, by decide⟩ true, .lit ⟨1, by decide⟩ false] ], ?_, ?_⟩
    · intro t ht
      simp only [List.mem_cons, List.not_mem_nil, or_false] at ht
      rcases ht with rfl | rfl <;> refine ⟨by decide, fun l hl => ?_⟩ <;>
        · simp only [List.mem_cons, List.not_mem_nil, or_false] at hl
          rcases hl with rfl | rfl <;> trivial
    · intro x
      have hfin : ∀ y : Fin 2 → Bool,
          parityFin 2 y = evalAC0 y (.orList (List.map AC0Formula.andList
            ([ [AC0Formula.lit ⟨0, by decide⟩ false, AC0Formula.lit ⟨1, by decide⟩ true],
               [AC0Formula.lit ⟨0, by decide⟩ true, AC0Formula.lit ⟨1, by decide⟩ false] ]))) := by
        decide
      exact hfin x
  · simp
  · rw [Finset.sum_singleton, walsh_constFalse0]
    norm_num
