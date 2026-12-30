-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.EFX.Defs.V1

private def idoVal4 (_ : Fin 4) (g : Fin 4) : ℕ := 5 - g.val

/-- Machine-checked non-vacuity witness for `chain-efx-2-ido-and-charity.lean`:
    the strictly positive identical-order profile `v(i, g) = 5 - g` admits both a complete EFX
    allocation and a partial EFX allocation assigning all `4 ≥ 4 - 1` goods. -/
theorem nonvacuous_chain_efx_2_ido_and_charity :
    ∃ (v : Fin 4 → Fin 4 → ℕ),
      (∀ i g, 0 < v i g) ∧
      IsIdenticalOrder v ∧
      (∃ alloc : Fin 4 → Fin 4, IsEFX v alloc) ∧
      (∃ alloc : Fin 4 → Option (Fin 4), IsPartialEFX v alloc ∧ 4 - 1 ≤ allocatedCount alloc) := by
  refine ⟨idoVal4, by decide, ?_, ⟨fun g => g, ?_⟩, ⟨fun g => some g, ?_, by decide⟩⟩
  · intro i g₁ g₂ h
    dsimp [idoVal4]
    omega
  · intro i j g hg
    revert i j g hg; decide
  · intro i j g hg
    revert i j g hg; decide
