-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.FinCases
import SwarmProofs.Chains.KRW.Defs.V1

private def and2 : (Fin 2 → Bool) → Bool := fun x => x 0 && x 1

private def and2Formula : DMFormula 2 := .and (.lit 0 false) (.lit 1 false)

private def and2KW : KWProtocol 2 :=
  .bob (fun y => y 0) (.output 0) (.output 1)

/-- Machine-checked non-vacuity witness for `chain-krw-1-kw-equivalence.lean`:
    exhibits `AND₂` as a non-constant 2-bit function computed by a depth-1 De Morgan formula and
    solved by a depth-1 Karchmer–Wigderson protocol. -/
theorem nonvacuous_krw_1_kw_equivalence :
    NonConst and2 ∧
    evalDMFormula and2Formula = and2 ∧
    dmDepth and2Formula = 1 ∧
    SolvesKW and2KW and2 ∧
    kwDepth and2KW = 1 := by
  refine ⟨⟨⟨fun _ => true, rfl⟩, ⟨fun _ => false, rfl⟩⟩, ?_, rfl, ?_, rfl⟩
  · funext x; rfl
  · intro x y hx hy
    unfold and2 at hx hy
    unfold and2KW runKW
    cases hx0 : x 0 <;> cases hx1 : x 1 <;> cases hy0 : y 0 <;> cases hy1 : y 1 <;>
      simp_all [runKW]
