-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.KRW.Defs.V1

private def and2S : (Fin 2 → Bool) → Bool := fun x => x 0 && x 1

/-- Machine-checked non-vacuity witness for `open-krw-self-weak.lean`:
    exhibits `AND₂` and its self-composition `AND₂ ◇ AND₂` (4-bit AND) with non-constancy and
    exact depth `≤ 2`. -/
theorem nonvacuous_krw_self_weak :
    NonConst and2S ∧
    NonConst (compFunc and2S and2S) ∧
    dmDepthOf (compFunc and2S and2S) ≤ 2 := by
  refine ⟨⟨⟨fun _ => true, rfl⟩, ⟨fun _ => false, rfl⟩⟩,
          ⟨⟨fun _ => true, rfl⟩, ⟨fun _ => false, rfl⟩⟩, ?_⟩
  let φ : DMFormula (2 * 2) :=
    .and (.and (.lit 0 false) (.lit 1 false)) (.and (.lit 2 false) (.lit 3 false))
  exact Nat.sInf_le ⟨φ, funext fun _ => rfl, by decide⟩
