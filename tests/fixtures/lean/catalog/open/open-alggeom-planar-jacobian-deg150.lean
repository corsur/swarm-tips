-- @lean-policy: 4
-- swarm:polarity=bidirectional
import Mathlib.Algebra.MvPolynomial.Basic
import Mathlib.Algebra.MvPolynomial.Monad
import Mathlib.Algebra.MvPolynomial.PDeriv
import Mathlib.Algebra.MvPolynomial.CommRing
import Mathlib.Data.Complex.Basic

/-!
# Bidirectional Open Problem (Prove OR Disprove): Planar Jacobian Conjecture — Degree `≤ 150` Slice [Child L2]

Degree-bounded child sub-lemma of `open-alggeom-planar-jacobian-deg200.lean` and
`open-alggeom-planar-jacobian.lean` (Keller 1939; still open for `n = 2` following Levent Alpöge's
July 2026 disproof of the Jacobian Conjecture for `n ≥ 3`). Restricts to normalized unit-Jacobian
planar maps `(P, Q) ∈ ℂ[X₀, X₁]²` with `totalDegree ≤ 150`, strictly above Moh's (1983) `deg ≤ 100`
and 2026 `deg ≤ 104` frontier.

A positive proof of the degree-`200` slice (or full planar conjecture) immediately implies this
degree-`150` slice; conversely, any planar counterexample of degree `≤ 150` refutes both parents.
Because this campaign carries `-- swarm:polarity=bidirectional`, a solver wins either by proving
`theorem proof : statementProp` or by proving `theorem disproof : ¬ statementProp`.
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

/-- Planar Jacobian Conjecture, Normalized Degree `≤ 150` Slice [Child L2]: every pair
    `(P, Q) ∈ ℂ[X₀, X₁]²` of total degree at most `150` with unit Jacobian determinant `1`
    admits a polynomial inverse.
    Bidirectional bounty: prove `statementProp` or refute it via `¬ statementProp`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ (P Q : MvPolynomial (Fin 2) ℂ),
    P.totalDegree ≤ 150 → Q.totalDegree ≤ 150 →
    jacobianDet2 P Q = 1 → HasPolyInverse2 P Q
