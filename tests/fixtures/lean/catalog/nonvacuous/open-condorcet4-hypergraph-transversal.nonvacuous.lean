-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Condorcet.Defs.V1

/-- Machine-checked non-vacuity witness for `open-condorcet4-hypergraph-transversal.lean`:
    for `m = 3` candidates and `n = 1` voter with identity ranking, `{0}` has size `1 ≤ 4`
    and hits every majority upper-set hyperedge `majUpperSet rank V c`. -/
theorem nonvacuous_open_condorcet4_hypergraph_transversal :
    ∃ (S : Finset (Fin 3)),
      S.card ≤ 4 ∧
      IsMajHypergraphTransversal (fun _ : Fin 1 => Equiv.refl (Fin 3)) S := by
  refine ⟨{0}, by decide, ?_⟩
  intro c V hV
  have hVne : V.Nonempty := Finset.card_pos.mp (by omega)
  rcases hVne with ⟨i, hi⟩
  refine ⟨0, Finset.mem_inter.mpr ⟨by simp, ?_⟩⟩
  simp only [majUpperSet, Finset.mem_filter, Finset.mem_univ, true_and]
  exact ⟨i, hi, Nat.zero_le _⟩
