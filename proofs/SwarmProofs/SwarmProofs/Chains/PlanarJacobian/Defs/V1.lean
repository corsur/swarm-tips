/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import Mathlib.Algebra.MvPolynomial.Basic
import Mathlib.Algebra.MvPolynomial.Monad
import Mathlib.Algebra.MvPolynomial.PDeriv
import Mathlib.Algebra.MvPolynomial.CommRing
import Mathlib.Algebra.MvPolynomial.Degrees
import Mathlib.Data.Complex.Basic
import Mathlib.Data.Rat.Defs
import Mathlib.Data.Nat.Prime.Basic

/-- Generic polynomial substitution `h(f, g) ∈ R[X₀, X₁]` for `f, g, h ∈ R[X₀, X₁]`. -/
noncomputable def polyComp2R {R : Type*} [CommSemiring R]
    (f g h : MvPolynomial (Fin 2) R) : MvPolynomial (Fin 2) R :=
  MvPolynomial.bind₁ ![f, g] h

/-- Generic Jacobian determinant `∂P/∂X₀ · ∂Q/∂X₁ - ∂P/∂X₁ · ∂Q/∂X₀` over a commutative ring `R`. -/
noncomputable def jacobianDet2R {R : Type*} [CommRing R]
    (P Q : MvPolynomial (Fin 2) R) : MvPolynomial (Fin 2) R :=
  MvPolynomial.pderiv 0 P * MvPolynomial.pderiv 1 Q -
  MvPolynomial.pderiv 1 P * MvPolynomial.pderiv 0 Q

/-- Existence of a two-sided polynomial inverse `(R', S')` to `(P, Q)` in `R[X₀, X₁]`.
    Modeled as a `Prop`-valued `inductive` (logically equivalent to `∃ R' S', ...`) so that
    definitional `whnf` never unfolds `MvPolynomial.bind₁` against metavariables. -/
inductive HasPolyInverse2R {R : Type*} [CommSemiring R]
    (P Q : MvPolynomial (Fin 2) R) : Prop where
  | mk (R' S' : MvPolynomial (Fin 2) R)
      (hcomp_left0 : polyComp2R P Q R' = MvPolynomial.X 0)
      (hcomp_left1 : polyComp2R P Q S' = MvPolynomial.X 1)
      (hcomp_right0 : polyComp2R R' S' P = MvPolynomial.X 0)
      (hcomp_right1 : polyComp2R R' S' Q = MvPolynomial.X 1) :
      HasPolyInverse2R P Q

/-- Specialization of `polyComp2R` over `ℂ`, definitionally identical (`rfl`) to
    `open-alggeom-planar-jacobian.lean`. -/
noncomputable def polyComp2 (f g h : MvPolynomial (Fin 2) ℂ) : MvPolynomial (Fin 2) ℂ :=
  polyComp2R f g h

/-- Specialization of `jacobianDet2R` over `ℂ`, definitionally identical (`rfl`) to
    `open-alggeom-planar-jacobian.lean`. -/
noncomputable def jacobianDet2 (P Q : MvPolynomial (Fin 2) ℂ) : MvPolynomial (Fin 2) ℂ :=
  jacobianDet2R P Q

/-- Specialization of `HasPolyInverse2R` over `ℂ`. -/
abbrev HasPolyInverse2 (P Q : MvPolynomial (Fin 2) ℂ) : Prop :=
  HasPolyInverse2R P Q

/-- Pointwise evaluation map `(P, Q) : R² → R²` induced by a planar polynomial pair. -/
noncomputable def evalPair2 {R : Type*} [CommSemiring R]
    (P Q : MvPolynomial (Fin 2) R) (z : Fin 2 → R) : Fin 2 → R :=
  ![MvPolynomial.eval z P, MvPolynomial.eval z Q]

/-- Inductive closure of tame (affine + elementary triangular shear) automorphisms of `ℂ²`. -/
inductive IsTameAuto2 : MvPolynomial (Fin 2) ℂ → MvPolynomial (Fin 2) ℂ → Prop where
  | affine (a b c d e f : ℂ) (hdet : a * d - b * c ≠ 0) :
      IsTameAuto2
        (MvPolynomial.C a * MvPolynomial.X 0 + MvPolynomial.C b * MvPolynomial.X 1 + MvPolynomial.C e)
        (MvPolynomial.C c * MvPolynomial.X 0 + MvPolynomial.C d * MvPolynomial.X 1 + MvPolynomial.C f)
  | shearX (p : Polynomial ℂ) :
      IsTameAuto2
        (MvPolynomial.X 0 + Polynomial.aeval (MvPolynomial.X (1 : Fin 2)) p)
        (MvPolynomial.X 1)
  | shearY (p : Polynomial ℂ) :
      IsTameAuto2
        (MvPolynomial.X 0)
        (MvPolynomial.X 1 + Polynomial.aeval (MvPolynomial.X (0 : Fin 2)) p)
  | comp {P₁ Q₁ P₂ Q₂ : MvPolynomial (Fin 2) ℂ}
      (h₁ : IsTameAuto2 P₁ Q₁) (h₂ : IsTameAuto2 P₂ Q₂) :
      IsTameAuto2 (polyComp2 P₁ Q₁ P₂) (polyComp2 P₁ Q₁ Q₂)

/-- Planar Jacobian Conjecture (`n = 2`, Keller 1939), verbatim matching
    `open-alggeom-planar-jacobian.lean`. -/
def PlanarJacobianFull : Prop :=
  ∀ (P Q : MvPolynomial (Fin 2) ℂ) (c : ℂ),
    c ≠ 0 → jacobianDet2 P Q = MvPolynomial.C c → HasPolyInverse2 P Q

/-- Degree-divisibility formulation of the Planar Jacobian Conjecture: every unit-Jacobian pair
    `(P, Q) ∈ ℂ[X₀, X₁]²` satisfies `deg P ∣ deg Q` or `deg Q ∣ deg P`. -/
def DegreeDivisibilityJC : Prop :=
  ∀ (P Q : MvPolynomial (Fin 2) ℂ),
    jacobianDet2 P Q = 1 →
      P.totalDegree ∣ Q.totalDegree ∨ Q.totalDegree ∣ P.totalDegree

/-- Jung–van der Kulk Theorem (1942 / 1953): every polynomial automorphism of `ℂ²` is tame
    (a finite composition of invertible affine maps and elementary triangular shears). -/
def JungVanDerKulk : Prop :=
  ∀ (P Q : MvPolynomial (Fin 2) ℂ), HasPolyInverse2 P Q → IsTameAuto2 P Q

/-- Białynicki-Birula–Rosenlicht Theorem (1962) in dimension 2: every injective polynomial
    endomorphism of `ℂ²` with constant nonzero Jacobian determinant admits a polynomial inverse. -/
def BBR2 : Prop :=
  ∀ (P Q : MvPolynomial (Fin 2) ℂ) (c : ℂ),
    c ≠ 0 → jacobianDet2 P Q = MvPolynomial.C c →
      Function.Injective (evalPair2 P Q) → HasPolyInverse2 P Q

/-- Injectivity formulation of the Planar Jacobian Conjecture: every constant-nonzero-Jacobian
    polynomial map `ℂ² → ℂ²` is globally injective. -/
def PlanarJacobianInjective : Prop :=
  ∀ (P Q : MvPolynomial (Fin 2) ℂ) (c : ℂ),
    c ≠ 0 → jacobianDet2 P Q = MvPolynomial.C c → Function.Injective (evalPair2 P Q)

/-- Rational (`ℚ`) Planar Jacobian Conjecture: every constant-nonzero-Jacobian polynomial pair
    over `ℚ[X₀, X₁]` admits a polynomial inverse over `ℚ[X₀, X₁]`.
    Modeled as a 1-constructor `Prop` `inductive` (logically equivalent to the universal statement)
    so `isDefEq` comparing `PlanarJacobianOverQ` against `PlanarJacobianFull` returns immediately
    without unfolding `MvPolynomial` over `ℚ` vs `ℂ`. -/
inductive PlanarJacobianOverQ : Prop where
  | mk (holds : ∀ (P Q : MvPolynomial (Fin 2) ℚ) (c : ℚ),
      c ≠ 0 → jacobianDet2R P Q = MvPolynomial.C c → HasPolyInverse2R P Q) :
      PlanarJacobianOverQ

/-- Lefschetz principle (`ℚ → ℂ`) for the Planar Jacobian Conjecture: the conjecture over `ℚ`
    implies the conjecture over `ℂ`. -/
def LefschetzQToC : Prop :=
  PlanarJacobianOverQ → PlanarJacobianFull

/-- Appelgate–Onishi (1985) / Nagata (1988) GCD criterion: every unit-Jacobian planar pair
    `(P, Q) ∈ ℂ[X₀, X₁]²` whose degree GCD is at most `8` or prime admits a polynomial inverse. -/
def AppelgateOnishiNagata : Prop :=
  ∀ (P Q : MvPolynomial (Fin 2) ℂ),
    jacobianDet2 P Q = 1 →
      (Nat.gcd P.totalDegree Q.totalDegree ≤ 8 ∨
        Nat.Prime (Nat.gcd P.totalDegree Q.totalDegree)) →
      HasPolyInverse2 P Q

-- Sanity check: definitional equality of specialized `ℂ` operations with raw `MvPolynomial` forms.
example (f g h : MvPolynomial (Fin 2) ℂ) :
    polyComp2 f g h = MvPolynomial.bind₁ ![f, g] h := rfl

example (P Q : MvPolynomial (Fin 2) ℂ) :
    jacobianDet2 P Q =
      MvPolynomial.pderiv 0 P * MvPolynomial.pderiv 1 Q -
      MvPolynomial.pderiv 1 P * MvPolynomial.pderiv 0 Q := rfl
