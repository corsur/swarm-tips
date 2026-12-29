-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.KochenSpecker.Defs.V1
import Mathlib.Data.Fin.VecNotation
import Mathlib.Tactic.FinCases

private def basis3Vec (i j : Fin 3) : ℝ := if i = j then 1 else 0

/-- Machine-checked non-vacuity witness for `chain-ks3d-1-graph-bound-18.lean`:
    `K_3` on `3 ≤ 17` vertices is `C_4`-free, admits a 3D orthogonal basis representation,
    and admits a `010`-coloring `(false, true, true)` (confirming it is not a KS graph). -/
theorem nonvacuous_chain_ks3d_1_graph_bound_18 :
    3 ≤ 17 ∧
    SquareFreeGraph (⊤ : SimpleGraph (Fin 3)) ∧
    HasOrthogonalRep3D (⊤ : SimpleGraph (Fin 3)) ∧
    HasGraph010Coloring (⊤ : SimpleGraph (Fin 3)) := by
  refine ⟨by decide, ?_, ?_, ?_⟩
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
  · refine ⟨![false, true, true], ?_, ?_⟩
    · intro i j hij; fin_cases i <;> fin_cases j <;> simp at hij ⊢
    · intro i j k hij hik hjk; fin_cases i <;> fin_cases j <;> fin_cases k <;>
        simp at hij hik hjk ⊢
