-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.KochenSpecker.Defs.V1
import Mathlib.Data.Fin.VecNotation
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.NormNum

private def star6Graph : SimpleGraph (Fin 7) where
  Adj i j := (i = 0 ∧ j ≠ 0) ∨ (j = 0 ∧ i ≠ 0)
  symm := ⟨fun _ _ h => h.symm⟩
  loopless := ⟨fun i h => by rcases h with ⟨rfl, h⟩ | ⟨rfl, h⟩ <;> exact h rfl⟩

private def star6Vec (i : Fin 7) : Fin 3 → ℝ :=
  if i = 0 then ![0, 0, 1] else ![1, (i.val : ℝ), 0]

/-- Machine-checked non-vacuity witness for `open-ks3d-25-maxdeg-ge-6.lean`:
    the 6-leaf star graph on `7 ≤ 25` vertices is `C_4`-free, admits a 3D non-collinear
    orthogonal representation (axis `e_3` orthogonal to 6 distinct rays in the `xy`-plane),
    and has a hub vertex of degree `≥ 6`. -/
theorem nonvacuous_open_ks3d_25_maxdeg_ge_6 :
    7 ≤ 25 ∧
    SquareFreeGraph star6Graph ∧
    HasOrthogonalRep3D star6Graph ∧
    (∃ v : Fin 7, graphDegGe star6Graph v 6) := by
  refine ⟨by decide, ?_, ?_, ?_⟩
  · intro a b c d hac hbd ⟨hab, hbc, hcd, hda⟩
    rcases hab with ⟨rfl, hb⟩ | ⟨rfl, ha⟩
    · rcases hbc with ⟨hb0, _⟩ | ⟨rfl, _⟩
      · exact hb hb0
      · exact hac rfl
    · rcases hda with ⟨rfl, _⟩ | ⟨ha0, _⟩
      · exact hbd rfl
      · exact ha ha0
  · refine ⟨star6Vec, ?_, ?_, ?_⟩
    · intro i; fin_cases i <;> simp [dot3, star6Vec] <;> norm_num
    · intro i j hij; fin_cases i <;> fin_cases j <;>
        simp [cross3Sq, star6Vec] at hij ⊢ <;> norm_num
    · intro i j hij; fin_cases i <;> fin_cases j <;>
        simp [star6Graph, dot3, star6Vec] at hij ⊢
  · refine ⟨0, Finset.univ.erase 0, by decide, ?_⟩
    intro w hw
    exact Or.inl ⟨rfl, (Finset.mem_erase.mp hw).1⟩
