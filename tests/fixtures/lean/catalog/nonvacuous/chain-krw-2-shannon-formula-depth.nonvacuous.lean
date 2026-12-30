-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.KRW.Defs.V1

private def proj0Six : (Fin 6 → Bool) → Bool := fun x => x 0

/-- Machine-checked non-vacuity witness for `chain-krw-2-shannon-formula-depth.lean`:
    verifies non-constancy and depth-0 De Morgan formula evaluation on `b = 6` bits. -/
theorem nonvacuous_krw_2_shannon_formula_depth :
    NonConst proj0Six ∧
    evalDMFormula (.lit (0 : Fin 6) false) = proj0Six ∧
    dmDepth (.lit (0 : Fin 6) false) = 0 := by
  exact ⟨⟨⟨fun _ => true, rfl⟩, ⟨fun _ => false, rfl⟩⟩, funext fun _ => rfl, rfl⟩
