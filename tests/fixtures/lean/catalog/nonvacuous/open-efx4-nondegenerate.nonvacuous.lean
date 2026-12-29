-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.EFX.Defs.V1
import Mathlib.Data.Fintype.Powerset

private def pow2Val4 (_ : Fin 4) (g : Fin 4) : ℕ := 2 ^ g.val

/-- Machine-checked non-vacuity witness for `open-efx4-nondegenerate.lean`:
    the binary valuation `v(i, g) = 2^g` on 4 goods is strictly positive and subset-sum-injective
    (`IsNonDegenerateVal`) and admits a complete EFX allocation `alloc g = g`. -/
theorem nonvacuous_open_efx4_nondegenerate :
    ∃ (v : Fin 4 → Fin 4 → ℕ) (alloc : Fin 4 → Fin 4),
      IsNonDegenerateVal v ∧ IsEFX v alloc := by
  refine ⟨pow2Val4, fun g => g, ⟨by decide, by decide⟩, ?_⟩
  intro i j g hg
  revert i j g hg; decide
