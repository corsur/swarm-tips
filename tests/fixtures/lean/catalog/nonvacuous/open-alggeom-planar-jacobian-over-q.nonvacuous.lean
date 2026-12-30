-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-- Machine-checked non-vacuity witness for `open-alggeom-planar-jacobian-over-q.lean`:
    the rational quadratic shear `(X₀ + X₁², X₁)` in `ℚ[X₀, X₁]` has Jacobian determinant `1`
    and two-sided rational polynomial inverse `(X₀ - X₁², X₁)`. -/
theorem nonvacuous_open_alggeom_planar_jacobian_over_q :
    ∃ (P Q : MvPolynomial (Fin 2) ℚ) (c : ℚ),
      c ≠ 0 ∧ jacobianDet2R P Q = MvPolynomial.C c ∧ HasPolyInverse2R P Q := by
  refine ⟨MvPolynomial.X 0 + MvPolynomial.X 1 ^ 2, MvPolynomial.X 1, 1, one_ne_zero, ?_,
    ⟨MvPolynomial.X 0 - MvPolynomial.X 1 ^ 2, MvPolynomial.X 1, ?_, ?_, ?_, ?_⟩⟩
  · simp [jacobianDet2R, sq, MvPolynomial.pderiv_X_self,
      MvPolynomial.pderiv_X_of_ne (by decide : (0 : Fin 2) ≠ 1),
      MvPolynomial.pderiv_X_of_ne (by decide : (1 : Fin 2) ≠ 0)]
  · simp [polyComp2R]
  · simp [polyComp2R]
  · simp [polyComp2R]
  · simp [polyComp2R]
