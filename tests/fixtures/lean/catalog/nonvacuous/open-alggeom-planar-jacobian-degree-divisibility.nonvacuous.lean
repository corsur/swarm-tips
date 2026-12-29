-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-- Machine-checked non-vacuity witness for `open-alggeom-planar-jacobian-degree-divisibility.lean`:
    the quadratic shear `(X₀ + X₁², X₁)` has unit Jacobian determinant `1` and satisfies
    `Q.totalDegree ∣ P.totalDegree`. -/
theorem nonvacuous_open_alggeom_planar_jacobian_degree_divisibility :
    ∃ (P Q : MvPolynomial (Fin 2) ℂ),
      jacobianDet2 P Q = 1 ∧
      (P.totalDegree ∣ Q.totalDegree ∨ Q.totalDegree ∣ P.totalDegree) := by
  let P : MvPolynomial (Fin 2) ℂ := MvPolynomial.X 0 + MvPolynomial.X 1 ^ 2
  let Q : MvPolynomial (Fin 2) ℂ := MvPolynomial.X 1
  refine ⟨P, Q, ?_, Or.inr ?_⟩
  · simp [P, Q, jacobianDet2, jacobianDet2R, sq, MvPolynomial.pderiv_X_self,
      MvPolynomial.pderiv_X_of_ne (by decide : (0 : Fin 2) ≠ 1),
      MvPolynomial.pderiv_X_of_ne (by decide : (1 : Fin 2) ≠ 0)]
  · rw [show Q.totalDegree = 1 from MvPolynomial.totalDegree_X (1 : Fin 2)]
    exact one_dvd _
