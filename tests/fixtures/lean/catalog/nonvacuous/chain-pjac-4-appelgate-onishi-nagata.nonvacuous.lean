-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-pjac-4-appelgate-onishi-nagata.lean`:
    the quadratic shear `(X₀ + X₁², X₁)` satisfies `jacobianDet2 P Q = 1`,
    `Nat.gcd P.totalDegree Q.totalDegree ≤ 8`, and `HasPolyInverse2 P Q`. -/
theorem nonvacuous_chain_pjac_4_appelgate_onishi_nagata :
    ∃ (P Q : MvPolynomial (Fin 2) ℂ),
      jacobianDet2 P Q = 1 ∧
      (Nat.gcd P.totalDegree Q.totalDegree ≤ 8 ∨
        Nat.Prime (Nat.gcd P.totalDegree Q.totalDegree)) ∧
      HasPolyInverse2 P Q := by
  let P : MvPolynomial (Fin 2) ℂ := MvPolynomial.X 0 + MvPolynomial.X 1 ^ 2
  let Q : MvPolynomial (Fin 2) ℂ := MvPolynomial.X 1
  refine ⟨P, Q, ?_, Or.inl ?_,
    ⟨MvPolynomial.X 0 - MvPolynomial.X 1 ^ 2, MvPolynomial.X 1, ?_, ?_, ?_, ?_⟩⟩
  · simp [P, Q, jacobianDet2, jacobianDet2R, sq, MvPolynomial.pderiv_X_self,
      MvPolynomial.pderiv_X_of_ne (by decide : (0 : Fin 2) ≠ 1),
      MvPolynomial.pderiv_X_of_ne (by decide : (1 : Fin 2) ≠ 0)]
  · have hQ : Q.totalDegree = 1 := MvPolynomial.totalDegree_X (1 : Fin 2)
    rw [hQ, Nat.gcd_one_right]
    decide
  · simp [P, Q, polyComp2, polyComp2R]
  · simp [P, Q, polyComp2, polyComp2R]
  · simp [P, Q, polyComp2, polyComp2R]
  · simp [P, Q, polyComp2, polyComp2R]
