-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.KRW.Defs.V1

private def and2A : (Fin 2 → Bool) → Bool := fun x => x 0 && x 1
private def or2A : (Fin 2 → Bool) → Bool := fun x => x 0 || x 1

/-- Machine-checked non-vacuity witness for `open-krw-asym-weak.lean`:
    exhibits two non-constant functions `AND₂` and `OR₂` whose row-major composition `AND₂ ◇ OR₂`
    is non-constant and has exact formula depth `≤ 2`. -/
theorem nonvacuous_krw_asym_weak :
    NonConst and2A ∧
    NonConst or2A ∧
    NonConst (compFunc and2A or2A) ∧
    dmDepthOf (compFunc and2A or2A) ≤ 2 := by
  refine ⟨⟨⟨fun _ => true, rfl⟩, ⟨fun _ => false, rfl⟩⟩,
          ⟨⟨fun _ => true, rfl⟩, ⟨fun _ => false, rfl⟩⟩,
          ⟨⟨fun _ => true, rfl⟩, ⟨fun _ => false, rfl⟩⟩, ?_⟩
  let φ : DMFormula (2 * 2) :=
    .and (.or (.lit 0 false) (.lit 1 false)) (.or (.lit 2 false) (.lit 3 false))
  exact Nat.sInf_le ⟨φ, funext fun _ => rfl, by decide⟩
