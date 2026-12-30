-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-pjac-3-lefschetz-q-to-c.lean`:
    the rational shear `(X₀ + X₁², X₁)` over `ℚ` and its complex lift over `ℂ` both have
    constant nonzero Jacobian determinant `1` and explicit two-sided polynomial inverses. -/
theorem nonvacuous_chain_pjac_3_lefschetz_q_to_c :
    (∃ (P Q : MvPolynomial (Fin 2) ℚ) (c : ℚ),
      c ≠ 0 ∧ jacobianDet2R P Q = MvPolynomial.C c ∧ HasPolyInverse2R P Q) ∧
    (∃ (P Q : MvPolynomial (Fin 2) ℂ) (c : ℂ),
      c ≠ 0 ∧ jacobianDet2 P Q = MvPolynomial.C c ∧ HasPolyInverse2 P Q) := by
  constructor
  · refine ⟨MvPolynomial.X 0 + MvPolynomial.X 1 ^ 2, MvPolynomial.X 1, 1, one_ne_zero, ?_,
      ⟨MvPolynomial.X 0 - MvPolynomial.X 1 ^ 2, MvPolynomial.X 1, ?_, ?_, ?_, ?_⟩⟩
    · simp [jacobianDet2R, sq, MvPolynomial.pderiv_X_self,
        MvPolynomial.pderiv_X_of_ne (by decide : (0 : Fin 2) ≠ 1),
        MvPolynomial.pderiv_X_of_ne (by decide : (1 : Fin 2) ≠ 0)]
    · simp [polyComp2R]
    · simp [polyComp2R]
    · simp [polyComp2R]
    · simp [polyComp2R]
  · refine ⟨MvPolynomial.X 0 + MvPolynomial.X 1 ^ 2, MvPolynomial.X 1, 1, one_ne_zero, ?_,
      ⟨MvPolynomial.X 0 - MvPolynomial.X 1 ^ 2, MvPolynomial.X 1, ?_, ?_, ?_, ?_⟩⟩
    · simp [jacobianDet2, jacobianDet2R, sq, MvPolynomial.pderiv_X_self,
        MvPolynomial.pderiv_X_of_ne (by decide : (0 : Fin 2) ≠ 1),
        MvPolynomial.pderiv_X_of_ne (by decide : (1 : Fin 2) ≠ 0)]
    · simp [polyComp2, polyComp2R]
    · simp [polyComp2, polyComp2R]
    · simp [polyComp2, polyComp2R]
    · simp [polyComp2, polyComp2R]
