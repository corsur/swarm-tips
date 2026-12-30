-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.KRW.Defs.V1

private def id1 : (Fin 1 → Bool) → Bool := fun x => x 0

/-- Machine-checked non-vacuity witness for `open-krw-universal-outer.lean`:
    proves `SolvesUnivCompKW` for `n = 1, m = 1, g = id₁` with depth-0 protocol `.output 0`,
    witnessing `univCompKWDepth id1 = 0` and non-constancy of `id₁`. -/
theorem nonvacuous_krw_universal_outer :
    NonConst id1 ∧
    SolvesUnivCompKW (n := 1) (.output (0 : Fin (1 * 1))) id1 ∧
    univCompKWDepth (n := 1) id1 = 0 := by
  have hsol : SolvesUnivCompKW (n := 1) (.output (0 : Fin (1 * 1))) id1 := by
    intro x y ⟨i, hi⟩
    have hi0 : i = 0 := Fin.ext (by omega)
    subst hi0
    simpa [id1, blockIdx, runKW] using hi
  refine ⟨⟨⟨fun _ => true, rfl⟩, ⟨fun _ => false, rfl⟩⟩, hsol, ?_⟩
  exact Nat.eq_zero_of_le_zero (Nat.sInf_le ⟨.output 0, hsol, by rfl⟩)
