-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Machine-checked non-vacuity witness for `open-condorcet4-weak.lean`:
    for `m = 3` candidates and `n = 2` voters with identity ranking, `{0}` is a weak Condorcet
    winning set of size `1 ≤ 4`. -/
theorem nonvacuous_open_condorcet4_weak :
    ∃ (S : Finset (Fin 3)),
      S.card ≤ 4 ∧
      IsWeakCondorcetSet (fun _ : Fin 2 => Equiv.refl (Fin 3)) S := by
  refine ⟨{0}, by decide, ⟨⟨0, by simp⟩, ?_⟩⟩
  intro c _
  have h0 : oppCount (fun _ : Fin 2 => Equiv.refl (Fin 3)) {0} c = 0 := by
    revert c; decide
  omega
