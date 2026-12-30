-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Machine-checked non-vacuity witness for `open-condorcet4-odd.lean`:
    for `m = 3` candidates and an odd electorate `n = 1`, `{0}` is a strict Condorcet
    winning set of size `1 ≤ 4`. -/
theorem nonvacuous_open_condorcet4_odd :
    0 < 3 ∧ Odd 1 ∧
    ∃ (S : Finset (Fin 3)),
      S.card ≤ 4 ∧
      IsCondorcetSet (fun _ : Fin 1 => Equiv.refl (Fin 3)) S := by
  refine ⟨by decide, ⟨0, rfl⟩, {0}, by decide, ⟨⟨0, by simp⟩, ?_⟩⟩
  intro c _
  have h0 : oppCount (fun _ : Fin 1 => Equiv.refl (Fin 3)) {0} c = 0 := by
    revert c; decide
  omega
