-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.FinCases
import SwarmProofs.Chains.KRW.Defs.V1

private def xor2F : (Fin 2 → Bool) → Bool := fun x => Bool.xor (x 0) (x 1)

private def xor2Gates : ℕ → Gate :=
  fun _ => { in1 := 0, in2 := 1, op := Bool.xor }

/-- Machine-checked non-vacuity witness for `open-pnp-size-n2-not-nc1.lean`:
    verifies `XOR₂` on `N = 2` bits is computed by a 1-gate `B₂` circuit (`1 ≤ 2 * 2`) and has
    strictly positive De Morgan formula depth (`1 ≤ dmDepthOf xor2F`). -/
theorem nonvacuous_pnp_size_n2_not_nc1 :
    (∀ x : Fin 2 → Bool, evalCircuitFin 2 1 xor2Gates x = xor2F x) ∧
    1 ≤ 2 * 2 ∧
    1 ≤ dmDepthOf xor2F := by
  refine ⟨?_, by decide, ?_⟩
  · intro x
    rcases Bool.eq_false_or_eq_true (x 0) with h0 | h0 <;>
    rcases Bool.eq_false_or_eq_true (x 1) with h1 | h1 <;>
      simp [evalCircuitFin, evalCircuit, evalWires, xor2Gates, xor2F, h0, h1]
  · have hne : { d : ℕ | ∃ φ : DMFormula 2, evalDMFormula φ = xor2F ∧ dmDepth φ ≤ d }.Nonempty :=
      ⟨2, .or (.and (.lit 0 false) (.lit 1 true)) (.and (.lit 0 true) (.lit 1 false)),
        funext fun x => by
          rcases Bool.eq_false_or_eq_true (x 0) with h0 | h0 <;>
          rcases Bool.eq_false_or_eq_true (x 1) with h1 | h1 <;>
          simp [evalDMFormula, xor2F, h0, h1],
        by decide⟩
    obtain ⟨φ, hφ, hd⟩ := Nat.sInf_mem hne
    by_contra hlt
    have hd_le : dmDepth φ ≤ dmDepthOf xor2F := hd
    have hd0 : dmDepth φ = 0 := by omega
    cases φ with
    | const b =>
      have ht := congrFun hφ ![false, true]
      have hf := congrFun hφ ![false, false]
      simp [evalDMFormula, xor2F] at ht hf
      cases b <;> simp_all
    | lit i neg =>
      fin_cases i
      · have h1 := congrFun hφ ![false, false]
        have h2 := congrFun hφ ![false, true]
        simp [evalDMFormula, xor2F] at h1 h2
        cases neg <;> simp_all
      · have h1 := congrFun hφ ![false, false]
        have h2 := congrFun hφ ![true, false]
        simp [evalDMFormula, xor2F] at h1 h2
        cases neg <;> simp_all
    | and _ _ => simp [dmDepth] at hd0
    | or _ _ => simp [dmDepth] at hd0
