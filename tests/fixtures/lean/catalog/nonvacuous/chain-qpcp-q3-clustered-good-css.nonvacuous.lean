-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

private def repCSS : CSSCode 2 where
  mX := 1
  mZ := 1
  xChecks := fun _ => {0, 1}
  zChecks := fun _ => {0, 1}
  commutes := fun _ _ => by decide

/-- Machine-checked non-vacuity witness for `chain-qpcp-q3-clustered-good-css.lean`:
    exhibits a concrete CSS code on `n = 2` qubits with disjoint singleton clusters `{00}` and
    `{11}` at Hamming distance `2` covering `lowZSyndromeSet repCSS 0`. -/
theorem nonvacuous_qpcp_q3_clustered_good_css :
    let A : Finset (Fin (2 ^ 2)) := {⟨0, by decide⟩}
    let B : Finset (Fin (2 ^ 2)) := {⟨3, by decide⟩}
    repCSS.mX + repCSS.mZ = 2 ∧
    Disjoint A B ∧
    setHammingDist 2 A B = 2 ∧
    lowZSyndromeSet repCSS 0 ⊆ ({A, B} : Finset (Finset (Fin (2 ^ 2)))).biUnion id := by
  refine ⟨rfl, by decide, by decide, ?_⟩
  intro x hx
  simp only [lowZSyndromeSet, Finset.mem_filter, Finset.mem_univ, true_and] at hx
  fin_cases x
  · decide
  · have hw : zSyndromeWeight repCSS ⟨1, by decide⟩ = 1 := by decide
    change (zSyndromeWeight repCSS ⟨1, by decide⟩ : ℝ) ≤ 0 at hx
    rw [hw] at hx; norm_num at hx
  · have hw : zSyndromeWeight repCSS ⟨2, by decide⟩ = 1 := by decide
    change (zSyndromeWeight repCSS ⟨2, by decide⟩ : ℝ) ≤ 0 at hx
    rw [hw] at hx; norm_num at hx
  · decide
