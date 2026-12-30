-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.KRW.Defs.V1

private def and2M : (Fin 2 → Bool) → Bool := fun x => x 0 && x 1

/-- Machine-checked non-vacuity witness for `open-krw-exist-inner-mux.lean`:
    verifies `NonConst` inner and outer functions and nontrivial `compFunc` evaluation. -/
theorem nonvacuous_krw_exist_inner_mux :
    NonConst and2M ∧
    compFunc and2M and2M (fun _ => true) = true ∧
    compFunc and2M and2M (fun _ => false) = false := by
  exact ⟨⟨⟨fun _ => true, rfl⟩, ⟨fun _ => false, rfl⟩⟩, rfl, rfl⟩
