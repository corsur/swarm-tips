/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import Mathlib.Data.Nat.Prime.Basic
import Mathlib.Data.Nat.Totient
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fin.Tuple.Basic
import Mathlib.Data.Finset.Basic
import Mathlib.Data.Finset.Card
import Mathlib.Data.Real.Basic
import Mathlib.Analysis.SpecialFunctions.Log.Basic
import Mathlib.Analysis.SpecialFunctions.Pow.Real
import Mathlib.NumberTheory.SelbergSieve
import Mathlib.NumberTheory.Chebyshev
import Mathlib.Algebra.MvPolynomial.Eval
import Mathlib.MeasureTheory.Integral.Bochner.Basic
import Mathlib.MeasureTheory.Measure.Lebesgue.Basic

/-!
# Track 4 Definitions: Bounded Prime Gaps via Maynard–Tao / Polymath8b (V1)

Canonical frozen definitions for the Maynard–Tao / Polymath8b bounded-prime-gaps program:
1. Prime gaps `PrimeGapLe H` (matching `open-twin-primes-sub-gap-le-12.lean`), admissible tuples
   `IsAdmissibleTuple`, and tuple diameter `tupleDiam`.
2. Primes in arithmetic progressions `thetaAP` (bridged to Mathlib's `Chebyshev.theta`) and
   level of distribution `HasLevelOfDistribution ϑ` (Bombieri–Vinogradov at `ϑ = 1/2`,
   Elliott–Halberstam at `ϑ = 1`).
3. Polymath8b `ε`-enlarged simplex `polymathSimplex n ε` (guarding `M_50 < 4` on the standard
   simplex `ε = 0` while capturing `M_50^{[ε]} > 4` for `ε > 0`), variational integrals
   `maynardI`, `maynardJ`, `MaynardVariationalBound`, Mathlib `BoundingSieve` bridge
   `IsMaynardEnvelopingSieve`, and the Maynard–Tao / Polymath8b sieve engine
   `MaynardTaoSieveEngine`.
-/

/-- Infinitely many prime pairs with gap `≤ H`: for every `N`, there exist primes `N ≤ p < q`
    with `q - p ≤ H`. -/
def PrimeGapLe (H : ℕ) : Prop :=
  ∀ N : ℕ, ∃ p q : ℕ, N ≤ p ∧ Nat.Prime p ∧ Nat.Prime q ∧ p < q ∧ q - p ≤ H

/-- A `k`-tuple `h : Fin k → ℕ` is admissible iff its entries are pairwise distinct and do not
    cover all residue classes modulo any prime `p`. -/
def IsAdmissibleTuple {k : ℕ} (h : Fin k → ℕ) : Prop :=
  Function.Injective h ∧
  ∀ p : ℕ, Nat.Prime p → ∃ r : ℕ, r < p ∧ ∀ i : Fin k, h i % p ≠ r

/-- Diameter `max_{i, j} (h i - h j)` of a finite tuple `h : Fin k → ℕ`. -/
def tupleDiam {k : ℕ} (h : Fin k → ℕ) : ℕ :=
  Finset.univ.sup (fun i : Fin k => Finset.univ.sup (fun j : Fin k => h i - h j))

/-- Chebyshev prime sum `θ(x; q, a) = ∑_{p ≤ x, p ≡ a (mod q)} log p` in arithmetic progressions. -/
noncomputable def thetaAP (x : ℝ) (q a : ℕ) : ℝ :=
  Finset.sum ((Finset.Ioc 0 ⌊x⌋₊).filter (fun p => Nat.Prime p ∧ p % q = a % q))
    (fun p => Real.log (p : ℝ))

/-- Maximum reduced-residue error `max_{a < q, gcd(a, q) = 1} |θ(x; q, a) - θ(x)/φ(q)|`. -/
noncomputable def maxApError (x : ℝ) (q : ℕ) : ℝ :=
  (Finset.range q).fold max (0 : ℝ) (fun a =>
    if Nat.Coprime a q then
      |thetaAP x q a - Chebyshev.theta x / (Nat.totient q : ℝ)|
    else
      0)

/-- Level of distribution `ϑ` for primes in arithmetic progressions (Bombieri–Vinogradov at
    `ϑ = 1/2`, Elliott–Halberstam at `ϑ = 1`): for every `ε > 0` and `A : ℕ`, there exists
    `C > 0` such that `∑_{1 ≤ q ≤ x^{ϑ - ε}} max_{gcd(a,q)=1} |θ(x;q,a) - θ(x)/φ(q)| ≤ C x / (log x)^A`
    for all `x ≥ 2`. -/
def HasLevelOfDistribution (ϑ : ℝ) : Prop :=
  ∀ (ε : ℝ), 0 < ε → ∀ (A : ℕ),
    ∃ C : ℝ, 0 < C ∧
      ∀ x : ℝ, 2 ≤ x →
        Finset.sum (Finset.Icc 1 ⌊x ^ (ϑ - ε)⌋₊) (fun q => maxApError x q) ≤
          C * x / (Real.log x) ^ A

/-- Polymath8b `ε`-enlarged simplex `{ t ∈ [0, ∞)^n | ∑ t_i ≤ 1 + ε ∧ ∀ j, ∑_{i ≠ j} t_i ≤ 1 }`.
    At `ε = 0`, coincides with the standard simplex `Δ_n`; at `ε > 0`, unlocks `M_{50}^{[ε]} > 4`
    (whereas `M_{50} < 4` on `Δ_{50}`). -/
def polymathSimplex (n : ℕ) (ε : ℝ) : Set (Fin n → ℝ) :=
  { t | (∀ i : Fin n, 0 ≤ t i) ∧
        (Finset.sum Finset.univ t ≤ 1 + ε) ∧
        (∀ j : Fin n, Finset.sum (Finset.univ.erase j) t ≤ 1) }

/-- Maynard–Tao / Polymath8b denominator integral `I_k(P) = ∫_{polymathSimplex (k+1) ε} P(t)² dt`. -/
noncomputable def maynardI (k : ℕ) (ε : ℝ) (P : MvPolynomial (Fin (k + 1)) ℝ) : ℝ :=
  ∫ t : Fin (k + 1) → ℝ in polymathSimplex (k + 1) ε, (MvPolynomial.eval t P) ^ 2

open scoped Classical in
/-- Maynard–Tao / Polymath8b `m`-th marginal numerator integral
    `J_k^{(m)}(P) = ∫_{ℝ^k} (∫_{ℝ} 1_{polymathSimplex}(insertNth m s u) P(insertNth m s u) ds)² du`. -/
noncomputable def maynardJ (k : ℕ) (ε : ℝ) (P : MvPolynomial (Fin (k + 1)) ℝ)
    (m : Fin (k + 1)) : ℝ :=
  ∫ u : Fin k → ℝ,
    (∫ s : ℝ,
      if Fin.insertNth m s u ∈ polymathSimplex (k + 1) ε then
        MvPolynomial.eval (Fin.insertNth m s u) P
      else 0) ^ 2

/-- Maynard–Tao / Polymath8b variational ratio lower bound `M_{k+1}^{[ε]} > M`:
    there exists a multivariate polynomial `P` on `k + 1` variables with `I_k(P) > 0` and
    `M · I_k(P) < ∑_{m=0}^k J_k^{(m)}(P)`. -/
def MaynardVariationalBound (k : ℕ) (ε M : ℝ) : Prop :=
  0 ≤ ε ∧
  ∃ P : MvPolynomial (Fin (k + 1)) ℝ,
    0 < maynardI k ε P ∧
    M * maynardI k ε P <
      Finset.sum Finset.univ (fun m : Fin (k + 1) => maynardJ k ε P m)

/-- Structural bridge connecting a Maynard–Tao admissible tuple `h` to Mathlib's `BoundingSieve`
    upper-bound Selberg sieve (`Mathlib.NumberTheory.SelbergSieve`). -/
def IsMaynardEnvelopingSieve (s : BoundingSieve) {k : ℕ} (h : Fin (k + 1) → ℕ)
    (X : ℕ) (muPlus : ℕ → ℝ) : Prop :=
  IsAdmissibleTuple h ∧
  s.support = Finset.Icc X (2 * X) ∧
  BoundingSieve.IsUpperMoebius muPlus ∧
  s.siftedSum ≤ s.totalMass * s.mainSum muPlus + s.errSum muPlus

/-- Maynard–Tao (2015) / Polymath8b (2014) Sieve Engine:
    Given level of distribution `ϑ ∈ (0, 1]`, an admissible `(k + 1)`-tuple `h` (`k ≥ 1`), and
    a variational cutoff on `polymathSimplex (k + 1) ε` with `ϑ (1 + ε) ≤ 1` and `ϑ · M ≥ 2`
    (yielding strict ratio `ϑ · (∑ J / I) > 2`), there exist infinitely many prime pairs with
    gap `≤ tupleDiam h`. -/
def MaynardTaoSieveEngine : Prop :=
  ∀ (k : ℕ) (h : Fin (k + 1) → ℕ) (ϑ ε M : ℝ),
    1 ≤ k →
    0 < ϑ → ϑ ≤ 1 →
    0 ≤ ε → ϑ * (1 + ε) ≤ 1 →
    2 ≤ ϑ * M →
    HasLevelOfDistribution ϑ →
    IsAdmissibleTuple h →
    MaynardVariationalBound k ε M →
    PrimeGapLe (tupleDiam h)

/-- Canonical admissible 5-tuple `(0, 2, 6, 8, 12)` of diameter `12`. -/
def tuple5Diam12 : Fin 5 → ℕ := ![0, 2, 6, 8, 12]

/-- Polymath8b / Engelsma calibration: existence of an admissible 50-tuple of diameter `≤ 246`. -/
def Admissible50Diam246 : Prop :=
  ∃ h : Fin 50 → ℕ, IsAdmissibleTuple h ∧ tupleDiam h ≤ 246

/-- Polymath8b calibration: existence of `ε ∈ [0, 1]` with `M_{50}^{[ε]} > 4`. -/
def PolymathM50EpsGt4 : Prop :=
  ∃ ε : ℝ, 0 ≤ ε ∧ ε ≤ 1 ∧ MaynardVariationalBound 49 ε 4

#guard tupleDiam tuple5Diam12 = 12
