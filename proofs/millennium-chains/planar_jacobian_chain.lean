-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Algebra.MvPolynomial.Basic
import Mathlib.Algebra.MvPolynomial.Monad
import Mathlib.Algebra.MvPolynomial.PDeriv
import Mathlib.Algebra.MvPolynomial.CommRing
import Mathlib.Data.Complex.Basic

/-!
# Master Reduction Verification: Planar Jacobian Conjecture (`n = 2`, Keller 1939) Hierarchy

Zero-`sorry` Lean 4 kernel verification linking the 3-level bidirectional Planar Jacobian Conjecture
hierarchy (`n = 2`, still open following Levent Alpöge's July 2026 disproof of `n ≥ 3`):
1. `PlanarJacobianFull` (`open-alggeom-planar-jacobian.lean`):
   every `(P, Q) ∈ ℂ[X₀, X₁]²` with constant nonzero Jacobian determinant admits a polynomial inverse.
2. `PlanarJacobianDeg200` (`open-alggeom-planar-jacobian-deg200.lean`):
   normalized unit-Jacobian degree `≤ 200` slice (strictly above Moh's 1983 `deg ≤ 100` & 2026 `deg ≤ 104`).
3. `PlanarJacobianDeg150` (`open-alggeom-planar-jacobian-deg150.lean`):
   normalized unit-Jacobian degree `≤ 150` slice.

Proves both forward reductions (`PlanarJacobianFull → PlanarJacobianDeg200 → PlanarJacobianDeg150`)
and contrapositive refutation cascades (`¬ PlanarJacobianDeg150 → ¬ PlanarJacobianDeg200 → ¬ PlanarJacobianFull`).
-/

/-- Polynomial substitution `h(f, g) ∈ ℂ[X₀, X₁]`. -/
noncomputable def polyComp2 (f g h : MvPolynomial (Fin 2) ℂ) : MvPolynomial (Fin 2) ℂ :=
  MvPolynomial.bind₁ ![f, g] h

/-- Jacobian determinant `∂P/∂X₀ · ∂Q/∂X₁ - ∂P/∂X₁ · ∂Q/∂X₀`. -/
noncomputable def jacobianDet2 (P Q : MvPolynomial (Fin 2) ℂ) : MvPolynomial (Fin 2) ℂ :=
  MvPolynomial.pderiv 0 P * MvPolynomial.pderiv 1 Q -
  MvPolynomial.pderiv 1 P * MvPolynomial.pderiv 0 Q

/-- Existence of a two-sided polynomial inverse `(R, S)` to `(P, Q)` in `ℂ[X₀, X₁]`. -/
def HasPolyInverse2 (P Q : MvPolynomial (Fin 2) ℂ) : Prop :=
  ∃ (R S : MvPolynomial (Fin 2) ℂ),
    polyComp2 P Q R = MvPolynomial.X 0 ∧
    polyComp2 P Q S = MvPolynomial.X 1 ∧
    polyComp2 R S P = MvPolynomial.X 0 ∧
    polyComp2 R S Q = MvPolynomial.X 1

/-- Parent statement (`open-alggeom-planar-jacobian.lean`). -/
def PlanarJacobianFull : Prop :=
  ∀ (P Q : MvPolynomial (Fin 2) ℂ) (c : ℂ),
    c ≠ 0 → jacobianDet2 P Q = MvPolynomial.C c → HasPolyInverse2 P Q

/-- Child L1 statement (`open-alggeom-planar-jacobian-deg200.lean`). -/
def PlanarJacobianDeg200 : Prop :=
  ∀ (P Q : MvPolynomial (Fin 2) ℂ),
    P.totalDegree ≤ 200 → Q.totalDegree ≤ 200 →
    jacobianDet2 P Q = 1 → HasPolyInverse2 P Q

/-- Child L2 statement (`open-alggeom-planar-jacobian-deg150.lean`). -/
def PlanarJacobianDeg150 : Prop :=
  ∀ (P Q : MvPolynomial (Fin 2) ℂ),
    P.totalDegree ≤ 150 → Q.totalDegree ≤ 150 →
    jacobianDet2 P Q = 1 → HasPolyInverse2 P Q

/-- Master Reduction Theorem for the Planar Jacobian Conjecture hierarchy. -/
def statementProp : Prop :=
  (PlanarJacobianFull → PlanarJacobianDeg200) ∧
  (PlanarJacobianDeg200 → PlanarJacobianDeg150) ∧
  (¬ PlanarJacobianDeg150 → ¬ PlanarJacobianDeg200) ∧
  (¬ PlanarJacobianDeg200 → ¬ PlanarJacobianFull)

lemma planar_jacobian_full_implies_deg200_aux : PlanarJacobianFull → PlanarJacobianDeg200 := by
  intro hFull P Q _ _ hdet
  exact hFull P Q 1 one_ne_zero (by simpa [map_one] using hdet)

lemma planar_jacobian_deg200_implies_deg150_aux : PlanarJacobianDeg200 → PlanarJacobianDeg150 := by
  intro h200 P Q hP hQ hdet
  exact h200 P Q (by omega) (by omega) hdet

theorem proof : statementProp :=
  ⟨planar_jacobian_full_implies_deg200_aux,
   planar_jacobian_deg200_implies_deg150_aux,
   fun hnot h200 => hnot (planar_jacobian_deg200_implies_deg150_aux h200),
   fun hnot hFull => hnot (planar_jacobian_full_implies_deg200_aux hFull)⟩

theorem planar_jacobian_full_implies_deg200 : PlanarJacobianFull → PlanarJacobianDeg200 :=
  proof.1

theorem planar_jacobian_deg200_implies_deg150 : PlanarJacobianDeg200 → PlanarJacobianDeg150 :=
  proof.2.1

theorem planar_jacobian_not_deg150_implies_not_deg200 :
    ¬ PlanarJacobianDeg150 → ¬ PlanarJacobianDeg200 :=
  proof.2.2.1

theorem planar_jacobian_not_deg200_implies_not_full :
    ¬ PlanarJacobianDeg200 → ¬ PlanarJacobianFull :=
  proof.2.2.2
