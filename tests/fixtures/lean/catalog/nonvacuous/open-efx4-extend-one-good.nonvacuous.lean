-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.EFX.Defs.V1
import Mathlib.Data.Fintype.Powerset

private def pow2Val4 (_ : Fin 4) (g : Fin 4) : ℕ := 2 ^ g.val

/-- Machine-checked non-vacuity witness for `open-efx4-extend-one-good.lean`:
    on the non-degenerate 4-good binary valuation `v(i, g) = 2^g`, the empty partial allocation
    is partial-EFX, envy-cycle-free, and incomplete (`0 < 4`), and extends to a strictly larger
    partial-EFX allocation assigning good `0` to agent `0`. -/
theorem nonvacuous_open_efx4_extend_one_good :
    ∃ (v : Fin 4 → Fin 4 → ℕ) (alloc alloc' : Fin 4 → Option (Fin 4)),
      IsNonDegenerateVal v ∧
      IsPartialEFX v alloc ∧
      IsEnvyCycleFree v alloc ∧
      allocatedCount alloc < 4 ∧
      IsPartialEFX v alloc' ∧
      allocatedCount alloc < allocatedCount alloc' := by
  refine ⟨pow2Val4, fun _ => none, fun g => if g = 0 then some 0 else none,
    ⟨by decide, by decide⟩, ?_, ?_, by decide, ?_, by decide⟩
  · intro i j g hg; cases hg
  · intro k c hc
    have h0 := hc ⟨0, Nat.succ_pos k⟩
    simp [EnviesPartial, partialBundleUtility] at h0
  · intro i j g hg
    revert i j g hg; decide
