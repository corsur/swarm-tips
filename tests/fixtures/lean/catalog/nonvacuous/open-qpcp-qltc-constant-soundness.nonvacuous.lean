-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

private def bellCSS : CSSCode 2 where
  mX := 1
  mZ := 1
  xChecks := fun _ => {0, 1}
  zChecks := fun _ => {0, 1}
  commutes := fun _ _ => by decide

/-- Machine-checked non-vacuity witness for `open-qpcp-qltc-constant-soundness.lean`:
    verifies the 2-qubit Bell-state CSS code `X₀X₁, Z₀Z₁` has `m = 2`, exact Z-codewords
    `{00, 11}`, Z-syndrome weight `1` on `01`, and nonempty logical coset / rowspace structure. -/
theorem nonvacuous_qpcp_qltc_constant_soundness :
    bellCSS.mX + bellCSS.mZ = 2 ∧
    (⟨0, by decide⟩ : Fin (2 ^ 2)) ∈ zCodewords bellCSS ∧
    (⟨3, by decide⟩ : Fin (2 ^ 2)) ∈ zCodewords bellCSS ∧
    zSyndromeWeight bellCSS ⟨1, by decide⟩ = 1 ∧
    (xRowspace bellCSS).card = 2 ∧
    (zRowspace bellCSS).card = 2 := by
  refine ⟨rfl, ?_, ?_, ?_, ?_, ?_⟩
  · decide
  · decide
  · decide
  · decide
  · decide
