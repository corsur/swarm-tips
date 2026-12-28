-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Algebra.MvPolynomial.Basic
import Mathlib.Algebra.MvPolynomial.Monad
import Mathlib.Algebra.MvPolynomial.PDeriv
import Mathlib.Algebra.MvPolynomial.CommRing
import Mathlib.Algebra.MvPolynomial.Degrees
import Mathlib.Data.Complex.Basic
import Mathlib.Tactic.Ring
import Mathlib.Tactic.NormNum

private noncomputable def polyComp2 (f g h : MvPolynomial (Fin 2) ℂ) : MvPolynomial (Fin 2) ℂ :=
  MvPolynomial.bind₁ ![f, g] h

private noncomputable def jacobianDet2 (P Q : MvPolynomial (Fin 2) ℂ) : MvPolynomial (Fin 2) ℂ :=
  MvPolynomial.pderiv 0 P * MvPolynomial.pderiv 1 Q -
  MvPolynomial.pderiv 1 P * MvPolynomial.pderiv 0 Q

private def HasPolyInverse2 (P Q : MvPolynomial (Fin 2) ℂ) : Prop :=
  ∃ (R S : MvPolynomial (Fin 2) ℂ),
    polyComp2 P Q R = MvPolynomial.X 0 ∧
    polyComp2 P Q S = MvPolynomial.X 1 ∧
    polyComp2 R S P = MvPolynomial.X 0 ∧
    polyComp2 R S Q = MvPolynomial.X 1

/-- Nonlinear elementary shear `(P, Q) = (X₀ + X₁², X₁)` with explicit inverse `(X₀ - X₁², X₁)`. -/
private noncomputable def shearP : MvPolynomial (Fin 2) ℂ :=
  MvPolynomial.X 0 + (MvPolynomial.X 1) ^ 2

private noncomputable def shearQ : MvPolynomial (Fin 2) ℂ :=
  MvPolynomial.X 1

private noncomputable def shearR : MvPolynomial (Fin 2) ℂ :=
  MvPolynomial.X 0 - (MvPolynomial.X 1) ^ 2

private noncomputable def shearS : MvPolynomial (Fin 2) ℂ :=
  MvPolynomial.X 1

/-- Non-constant Jacobian control map `(P, Q) = (X₀², X₁)` with `det J = 2 X₀`. -/
private noncomputable def sqP : MvPolynomial (Fin 2) ℂ :=
  (MvPolynomial.X 0) ^ 2

private noncomputable def sqQ : MvPolynomial (Fin 2) ℂ :=
  MvPolynomial.X 1

/-- Machine-checked non-vacuity witness for `open-alggeom-planar-jacobian.lean`:
    exhibits (1) the nonlinear shear `(X₀ + X₁², X₁)` satisfying `det J = C 1`, `totalDegree ≤ 2`,
    and `HasPolyInverse2`, and (2) the control map `(X₀², X₁)` whose Jacobian determinant
    `2 X₀` is not a constant polynomial `C c` for any `c ∈ ℂ`. -/
theorem nonvacuous_alggeom_planar_jacobian :
    jacobianDet2 shearP shearQ = MvPolynomial.C (1 : ℂ) ∧
    HasPolyInverse2 shearP shearQ ∧
    shearP.totalDegree ≤ 2 ∧
    shearQ.totalDegree ≤ 1 ∧
    (∀ c : ℂ, jacobianDet2 sqP sqQ ≠ MvPolynomial.C c) := by
  have hp0 : MvPolynomial.pderiv (0 : Fin 2) shearP = 1 := by
    unfold shearP
    simp
  have hp1 : MvPolynomial.pderiv (1 : Fin 2) shearP = 2 * MvPolynomial.X 1 := by
    unfold shearP
    simp
  have hq0 : MvPolynomial.pderiv (0 : Fin 2) shearQ = 0 := by
    unfold shearQ
    simp
  have hq1 : MvPolynomial.pderiv (1 : Fin 2) shearQ = 1 := by
    unfold shearQ
    simp
  refine ⟨?_, ?_, ?_, ?_, ?_⟩
  · unfold jacobianDet2
    rw [hp0, hp1, hq0, hq1]
    simp
  · refine ⟨shearR, shearS, ?_, ?_, ?_, ?_⟩
    · unfold polyComp2 shearR shearP shearQ
      simp [map_sub, map_pow, MvPolynomial.bind₁_X_right]
    · unfold polyComp2 shearS shearP shearQ
      simp [MvPolynomial.bind₁_X_right]
    · unfold polyComp2 shearP shearR shearS
      simp [map_add, map_pow, MvPolynomial.bind₁_X_right]
    · unfold polyComp2 shearQ shearR shearS
      simp [MvPolynomial.bind₁_X_right]
  · unfold shearP
    refine le_trans (MvPolynomial.totalDegree_add _ _) (max_le ?_ ?_)
    · rw [MvPolynomial.totalDegree_X]
      norm_num
    · exact le_trans (MvPolynomial.totalDegree_pow _ 2) (by
        rw [MvPolynomial.totalDegree_X])
  · unfold shearQ
    rw [MvPolynomial.totalDegree_X]
  · intro c hc
    have hdet : jacobianDet2 sqP sqQ = 2 * MvPolynomial.X 0 := by
      unfold jacobianDet2 sqP sqQ
      simp
    rw [hdet] at hc
    have h0 := congrArg (MvPolynomial.eval ![0, 0]) hc
    have h1 := congrArg (MvPolynomial.eval ![1, 0]) hc
    simp at h0 h1
    have h02 : (0 : ℂ) = 2 := h0.trans h1.symm
    norm_num at h02
