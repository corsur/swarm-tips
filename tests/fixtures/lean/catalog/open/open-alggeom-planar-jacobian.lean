-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Algebra.MvPolynomial.Basic
import Mathlib.Algebra.MvPolynomial.Monad
import Mathlib.Algebra.MvPolynomial.PDeriv
import Mathlib.Algebra.MvPolynomial.CommRing
import Mathlib.Data.Complex.Basic

/-!
# Bidirectional Open Problem (Prove OR Disprove): Algebraic Geometry — Planar Jacobian Conjecture (`n = 2`, Keller 1939)

Ott-Heinrich Keller (1939) asked whether every polynomial endomorphism `F = (P, Q) : ℂ² → ℂ²`
whose Jacobian determinant
$$\det J(P, Q) = \frac{\partial P}{\partial X_0}\frac{\partial Q}{\partial X_1}
  - \frac{\partial P}{\partial X_1}\frac{\partial Q}{\partial X_0}$$
is a nonzero constant `c ∈ ℂˣ` necessarily admits a polynomial inverse `G = (R, S) : ℂ² → ℂ²`
satisfying `G ∘ F = id` and `F ∘ G = id` in `ℂ[X₀, X₁]`.

Note on higher dimensions: Levent Alpöge disproved the Jacobian Conjecture in all dimensions
`n ≥ 3` in July 2026; however, the original 1939 **planar (`n = 2`)** case remains completely open
and stands as one of the premier unsolved problems in affine algebraic geometry.

Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` (every constant-nonzero-Jacobian map on `ℂ²` is a polynomial
automorphism) or by proving `theorem disproof : ¬ statementProp` (exhibiting a planar counterexample
`(P, Q) ∈ ℂ[X₀, X₁]²` with constant nonzero Jacobian determinant and no polynomial inverse).
Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion.
-/

/-- Polynomial substitution `h(f, g) ∈ ℂ[X₀, X₁]` for `f, g, h ∈ ℂ[X₀, X₁]`. -/
noncomputable def polyComp2 (f g h : MvPolynomial (Fin 2) ℂ) : MvPolynomial (Fin 2) ℂ :=
  MvPolynomial.bind₁ ![f, g] h

/-- Jacobian determinant `∂P/∂X₀ · ∂Q/∂X₁ - ∂P/∂X₁ · ∂Q/∂X₀` of a planar polynomial map `(P, Q)`. -/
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

/-- Planar Jacobian Conjecture (`n = 2`, Keller 1939) [Parent]: every pair `(P, Q) ∈ ℂ[X₀, X₁]²`
    whose Jacobian determinant equals a nonzero constant `c ∈ ℂ` admits a polynomial inverse.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ (P Q : MvPolynomial (Fin 2) ℂ) (c : ℂ),
    c ≠ 0 → jacobianDet2 P Q = MvPolynomial.C c → HasPolyInverse2 P Q
