-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.FinCases
import SwarmProofs.Chains.KRW.Defs.V1

private def disp3 : (Fin 3 → Bool) → Bool :=
  fun x => Bool.xor (x 0 && x 1) (x 2)

private def disp3Gates : ℕ → Gate
  | 0 => { in1 := 0, in2 := 1, op := fun a b => a && b }
  | _ => { in1 := 3, in2 := 2, op := Bool.xor }

private lemma disp3_quad_nonconst :
    ∀ b0 b1 b2 u0 u1 u2 v0 v1 v2 : Bool,
      ¬ (u0 = false ∧ u1 = false ∧ u2 = false) →
      ¬ (v0 = false ∧ v1 = false ∧ v2 = false) →
      ¬ (u0 = v0 ∧ u1 = v1 ∧ u2 = v2) →
      ¬ (Bool.xor ((Bool.xor b0 u0) && (Bool.xor b1 u1)) (Bool.xor b2 u2) = Bool.xor (b0 && b1) b2 ∧
         Bool.xor ((Bool.xor b0 v0) && (Bool.xor b1 v1)) (Bool.xor b2 v2) = Bool.xor (b0 && b1) b2 ∧
         Bool.xor ((Bool.xor b0 (Bool.xor u0 v0)) && (Bool.xor b1 (Bool.xor u1 v1)))
           (Bool.xor b2 (Bool.xor u2 v2)) = Bool.xor (b0 && b1) b2) := by
  decide

/-- Machine-checked non-vacuity witness for `chain-pnp-circuit-3-affine-disperser-3n.lean`:
    proves `f(x₀, x₁, x₂) = (x₀ ∧ x₁) ⊕ x₂` is a genuine `(3, 2)`-affine disperser over `𝔽₂³`
    and is computed by an explicit 2-gate `B₂` circuit (`3*3 = 9 ≤ 2 + 3*2 + 6 = 14`). -/
theorem nonvacuous_pnp_circuit_3_affine_disperser_3n :
    IsAffineDisperser 3 2 disp3 ∧
    (∀ x : Fin 3 → Bool, evalCircuitFin 3 2 disp3Gates x = disp3 x) ∧
    3 * 3 ≤ 2 + 3 * 2 + 6 := by
  refine ⟨?_, ?_, by decide⟩
  · intro base basis hli
    by_contra hconst
    push Not at hconst
    have h1 := hconst ![true, false] ![false, false]
    have h2 := hconst ![false, true] ![false, false]
    have h3 := hconst ![true, true] ![false, false]
    have hxor_eval : ∀ (c0 c1 : Bool) (i : Fin 3),
        affinePoint base basis ![c0, c1] i =
          Bool.xor (base i) (Bool.xor (if c0 then basis 0 i else false) (if c1 then basis 1 i else false)) := by
      intro c0 c1 i
      simp [affinePoint, xorList, List.finRange]
    have hlin0 : ¬ (basis 0 0 = false ∧ basis 0 1 = false ∧ basis 0 2 = false) := by
      rintro ⟨hb0, hb1, hb2⟩
      have hc := hli ![true, false] (fun i => by
        fin_cases i <;> simp [xorList, List.finRange, hb0, hb1, hb2]) 0
      simp at hc
    have hlin1 : ¬ (basis 1 0 = false ∧ basis 1 1 = false ∧ basis 1 2 = false) := by
      rintro ⟨hb0, hb1, hb2⟩
      have hc := hli ![false, true] (fun i => by
        fin_cases i <;> simp [xorList, List.finRange, hb0, hb1, hb2]) 1
      simp at hc
    have hlin2 : ¬ (basis 0 0 = basis 1 0 ∧ basis 0 1 = basis 1 1 ∧ basis 0 2 = basis 1 2) := by
      rintro ⟨hb0, hb1, hb2⟩
      have hc := hli ![true, true] (fun i => by
        fin_cases i <;> simp [xorList, List.finRange, hb0, hb1, hb2]) 0
      simp at hc
    simp only [disp3, hxor_eval, Bool.false_eq_true, ↓reduceIte, Bool.xor_false, Bool.false_xor] at h1 h2 h3
    exact disp3_quad_nonconst (base 0) (base 1) (base 2)
      (basis 0 0) (basis 0 1) (basis 0 2) (basis 1 0) (basis 1 1) (basis 1 2)
      hlin0 hlin1 hlin2 ⟨h1, h2, h3⟩
  · intro x
    rcases Bool.eq_false_or_eq_true (x 0) with h0 | h0 <;>
    rcases Bool.eq_false_or_eq_true (x 1) with h1 | h1 <;>
    rcases Bool.eq_false_or_eq_true (x 2) with h2 | h2 <;>
      simp [evalCircuitFin, evalCircuit, evalWires, disp3Gates, disp3, h0, h1, h2]
