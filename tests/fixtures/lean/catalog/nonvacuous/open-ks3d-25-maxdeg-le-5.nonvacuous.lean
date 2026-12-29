-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.KochenSpecker.Defs.V1
import Mathlib.Data.Fin.VecNotation
import Mathlib.Tactic.FinCases

private def basis3Vec (i j : Fin 3) : ℝ := if i = j then 1 else 0

/-- Machine-checked non-vacuity witness for `open-ks3d-25-maxdeg-le-5.lean`:
    `K_3` on `3 ≤ 25` vertices satisfies `SquareFreeGraph`, `HasOrthogonalRep3D`, and
    maximum degree `∀ v, graphDegLe G v 5`, while admitting a `010`-coloring. -/
theorem nonvacuous_open_ks3d_25_maxdeg_le_5 :
    3 ≤ 25 ∧
    SquareFreeGraph (⊤ : SimpleGraph (Fin 3)) ∧
    HasOrthogonalRep3D (⊤ : SimpleGraph (Fin 3)) ∧
    (∀ v : Fin 3, graphDegLe (⊤ : SimpleGraph (Fin 3)) v 5) ∧
    HasGraph010Coloring (⊤ : SimpleGraph (Fin 3)) := by
  refine ⟨by decide, ?_, ?_, ?_, ?_⟩
  · intro a b c d hac hbd ⟨hab, hbc, hcd, hda⟩
    have h1 : a ≠ b := hab
    have h2 : b ≠ c := hbc
    have h3 : c ≠ d := hcd
    have h4 : d ≠ a := hda
    omega
  · refine ⟨basis3Vec, ?_, ?_, ?_⟩
    · intro i; fin_cases i <;> simp [dot3, basis3Vec]
    · intro i j hij; fin_cases i <;> fin_cases j <;> simp [cross3Sq, basis3Vec] at hij ⊢
    · intro i j hij; fin_cases i <;> fin_cases j <;> simp [dot3, basis3Vec] at hij ⊢
  · intro v S _
    calc S.card ≤ (Finset.univ : Finset (Fin 3)).card := Finset.card_le_univ S
      _ = 3 := by decide
      _ ≤ 5 := by decide
  · refine ⟨![false, true, true], ?_, ?_⟩
    · intro i j hij; fin_cases i <;> fin_cases j <;> simp at hij ⊢
    · intro i j k hij hik hjk; fin_cases i <;> fin_cases j <;> fin_cases k <;>
        simp at hij hik hjk ⊢
