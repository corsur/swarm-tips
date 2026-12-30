-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-condorcet-2-els-log-and-size-five.lean`:
    for `m = 3` candidates and `n = 1` voter with identity ranking, `{0}` is a Condorcet
    winning set of cardinality `1 ≤ Nat.log 2 3 + 1` and `1 ≤ 5`. -/
theorem nonvacuous_chain_condorcet_2_els_log_and_size_five :
    ∃ (S : Finset (Fin 3)),
      S.card ≤ Nat.log 2 3 + 1 ∧ S.card ≤ 5 ∧
      IsCondorcetSet (fun _ : Fin 1 => Equiv.refl (Fin 3)) S := by
  refine ⟨{0}, by decide, by decide, ⟨⟨0, by simp⟩, ?_⟩⟩
  intro c _
  have h0 : oppCount (fun _ : Fin 1 => Equiv.refl (Fin 3)) {0} c = 0 := by
    revert c; decide
  omega
