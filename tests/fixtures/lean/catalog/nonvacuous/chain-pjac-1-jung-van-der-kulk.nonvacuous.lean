-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.PlanarJacobian.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-pjac-1-jung-van-der-kulk.lean`:
    the nonlinear quadratic shear `(X₀ + X₁², X₁)` admits a polynomial inverse
    `(X₀ - X₁², X₁)` and is explicitly tame via `IsTameAuto2.shearX`. -/
theorem nonvacuous_chain_pjac_1_jung_van_der_kulk :
    ∃ (P Q : MvPolynomial (Fin 2) ℂ),
      HasPolyInverse2 P Q ∧ IsTameAuto2 P Q := by
  let P : MvPolynomial (Fin 2) ℂ := MvPolynomial.X 0 + MvPolynomial.X 1 ^ 2
  let Q : MvPolynomial (Fin 2) ℂ := MvPolynomial.X 1
  refine ⟨P, Q, ⟨MvPolynomial.X 0 - MvPolynomial.X 1 ^ 2, MvPolynomial.X 1, ?_, ?_, ?_, ?_⟩, ?_⟩
  · simp [P, Q, polyComp2, polyComp2R]
  · simp [P, Q, polyComp2, polyComp2R]
  · simp [P, Q, polyComp2, polyComp2R]
  · simp [P, Q, polyComp2, polyComp2R]
  · have h := IsTameAuto2.shearX (Polynomial.X ^ 2 : Polynomial ℂ)
    simpa [P, Q] using h
