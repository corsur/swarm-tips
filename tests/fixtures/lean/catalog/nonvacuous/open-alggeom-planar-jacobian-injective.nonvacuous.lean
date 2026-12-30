-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-- Machine-checked non-vacuity witness for `open-alggeom-planar-jacobian-injective.lean`:
    the quadratic shear `(X₀ + X₁², X₁)` has constant nonzero Jacobian determinant `1`
    and is globally injective on `ℂ²`. -/
theorem nonvacuous_open_alggeom_planar_jacobian_injective :
    ∃ (P Q : MvPolynomial (Fin 2) ℂ) (c : ℂ),
      c ≠ 0 ∧ jacobianDet2 P Q = MvPolynomial.C c ∧ Function.Injective (evalPair2 P Q) := by
  let P : MvPolynomial (Fin 2) ℂ := MvPolynomial.X 0 + MvPolynomial.X 1 ^ 2
  let Q : MvPolynomial (Fin 2) ℂ := MvPolynomial.X 1
  refine ⟨P, Q, 1, one_ne_zero, ?_, ?_⟩
  · simp [P, Q, jacobianDet2, jacobianDet2R, sq, MvPolynomial.pderiv_X_self,
      MvPolynomial.pderiv_X_of_ne (by decide : (0 : Fin 2) ≠ 1),
      MvPolynomial.pderiv_X_of_ne (by decide : (1 : Fin 2) ≠ 0)]
  · intro x y hxy
    have h0 : x 0 + x 1 ^ 2 = y 0 + y 1 ^ 2 := by
      have := congrFun hxy 0
      simpa [P, evalPair2] using this
    have h1 : x 1 = y 1 := by
      have := congrFun hxy 1
      simpa [Q, evalPair2] using this
    funext i
    fin_cases i
    · rw [h1] at h0; exact add_right_cancel h0
    · exact h1
