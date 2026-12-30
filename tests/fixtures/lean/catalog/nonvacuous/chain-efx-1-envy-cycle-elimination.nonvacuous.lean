-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.EFX.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-efx-1-envy-cycle-elimination.lean`:
    for 4 agents and 4 unit-valued goods, the full diagonal partial allocation `g ↦ some g`
    satisfies both `IsPartialEFX` and `IsEnvyCycleFree`. -/
theorem nonvacuous_chain_efx_1_envy_cycle_elimination :
    ∃ (v : Fin 4 → Fin 4 → ℕ) (alloc : Fin 4 → Option (Fin 4)),
      IsPartialEFX v alloc ∧ IsEnvyCycleFree v alloc := by
  have h1 : ∀ i j : Fin 4,
      partialBundleUtility (fun _ _ => 1) (fun g : Fin 4 => some g) i j = 1 := by decide
  refine ⟨fun _ _ => 1, fun g => some g, ?_, ?_⟩
  · intro i j g _
    rw [h1 i j, h1 i i]
    omega
  · intro k c hc
    have h0 := hc ⟨0, Nat.succ_pos k⟩
    unfold EnviesPartial at h0
    rw [h1, h1] at h0
    exact Nat.lt_irrefl 1 h0
