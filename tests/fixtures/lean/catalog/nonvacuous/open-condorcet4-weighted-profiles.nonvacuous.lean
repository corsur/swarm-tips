-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Machine-checked non-vacuity witness for `open-condorcet4-weighted-profiles.lean`:
    for `m = 3` candidates and `n = 1` voter of weight `2 > 0`, `{0}` is a weighted Condorcet
    winning set of size `1 ≤ 4`. -/
theorem nonvacuous_open_condorcet4_weighted_profiles :
    ∃ (w : Fin 1 → ℕ) (S : Finset (Fin 3)),
      0 < Finset.sum Finset.univ w ∧ S.card ≤ 4 ∧
      IsWeightedCondorcetSet (fun _ : Fin 1 => Equiv.refl (Fin 3)) w S := by
  refine ⟨fun _ => 2, {0}, by decide, by decide, ⟨⟨0, by simp⟩, ?_⟩⟩
  intro c _
  have h0 : weightedOpp (fun _ : Fin 1 => Equiv.refl (Fin 3)) (fun _ => 2) {0} c = 0 := by
    revert c; decide
  have hw : Finset.sum Finset.univ (fun _ : Fin 1 => (2 : ℕ)) = 2 := by decide
  omega
