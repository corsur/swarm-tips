-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Condorcet.Defs.V1
import Mathlib.Algebra.BigOperators.Fin
import Mathlib.Tactic.NormNum

/-- Machine-checked non-vacuity witness for `chain-condorcet-1-minimax-and-fractional.lean`:
    for `m = 3` candidates and `n = 1` voter with identity ranking, the point-mass lottery
    on candidate `0` achieves `0 ≤ 1 / 2` expected opposition against every candidate. -/
theorem nonvacuous_chain_condorcet_1_minimax_and_fractional :
    ∃ (p : Fin 3 → ℝ),
      (∀ s : Fin 3, 0 ≤ p s) ∧
      (Finset.sum Finset.univ p = 1) ∧
      (∀ c : Fin 3,
        Finset.sum Finset.univ
          (fun s : Fin 3 => p s * (oppCount (fun _ : Fin 1 => Equiv.refl (Fin 3)) {s} c : ℝ)) ≤
          (1 : ℝ) / 2) := by
  refine ⟨fun s => if s = 0 then 1 else 0, ?_, ?_, ?_⟩
  · intro s; dsimp only; split_ifs <;> norm_num
  · rw [Fin.sum_univ_three]
    have h1 : (1 : Fin 3) ≠ 0 := by decide
    have h2 : (2 : Fin 3) ≠ 0 := by decide
    simp [h1, h2]
  · intro c
    rw [Fin.sum_univ_three]
    have h0 : oppCount (fun _ : Fin 1 => Equiv.refl (Fin 3)) {0} c = 0 := by
      revert c; decide
    have h1 : (1 : Fin 3) ≠ 0 := by decide
    have h2 : (2 : Fin 3) ≠ 0 := by decide
    simp [h0, h1, h2]
