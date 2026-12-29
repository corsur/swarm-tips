/-
Copyright 2026 Swarm Tips contributors
SPDX-License-Identifier: Apache-2.0
-/

import Mathlib.Logic.Function.Iterate
import Mathlib.Data.Nat.Prime.Basic
import Mathlib.Data.Finset.Basic
import Mathlib.Order.Interval.Finset.Nat
import Mathlib.Data.Real.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Analysis.SpecialFunctions.Pow.Real
import Mathlib.Analysis.SpecialFunctions.Log.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic

/-- Verbatim Collatz map from `collatz.lean` and `open-collatz-sub-no-nontrivial-cycles.lean`. -/
def collatzStep (n : ℕ) : ℕ :=
  if n % 2 = 0 then n / 2 else 3 * n + 1

/-- Parent Collatz Conjecture (`collatz.lean`). -/
def CollatzParent : Prop :=
  ∀ n : ℕ, 0 < n → ∃ k : ℕ, collatzStep^[k] n = 1

/-- Collatz No Nontrivial Cycles (`open-collatz-sub-no-nontrivial-cycles.lean`). -/
def CollatzNoNontrivialCycles : Prop :=
  ∀ n : ℕ, 0 < n → (∃ k : ℕ, 0 < k ∧ collatzStep^[k] n = n) → ∃ j : ℕ, collatzStep^[j] n = 1

/-- Recursive numerator `∑_{j=0}^{k-1} 3^{k-1-j} 2^{A_j}` of the Syracuse parity-vector cycle
    equation `(2^S - 3^k) x = syrNum a` for a positive exponent list `a = [a_0, ..., a_{k-1}]`. -/
def syrNumAux : List ℕ → ℕ → ℕ → ℕ
  | [], _, res => res
  | v :: vs, e, res => syrNumAux vs (e + v) (3 * res + 2 ^ e)

/-- Exact Syracuse cycle numerator for exponent list `a`. -/
def syrNum (a : List ℕ) : ℕ :=
  syrNumAux a 0 0

/-- Syracuse parity-vector cycle Diophantine equation: for every nonempty list `a` of positive
    2-adic exponents, the only positive integer solution `x` to `2^(a.sum) * x = 3^(a.length) * x + syrNum a`
    is the trivial cycle element `x = 1`. -/
def SyracuseParityNoSol : Prop :=
  ∀ (a : List ℕ), a ≠ [] → (∀ v ∈ a, 1 ≤ v) →
    ∀ (x : ℕ), 0 < x →
      2 ^ a.sum * x = 3 ^ a.length * x + syrNum a →
        x = 1

/-- Partial harmonic sum `H_N = ∑_{n=1}^N 1/n` on `[1, N]`. -/
noncomputable def harmonicSum (N : ℕ) : ℝ :=
  Finset.sum (Finset.Icc 1 N) (fun n => (1 : ℝ) / (n : ℝ))

/-- Truncated logarithmic density `(∑_{n ∈ [1, N] ∩ S} 1/n) / H_N` of a set `S ⊆ ℕ`. -/
noncomputable def logDensityRatio (S : Set ℕ) (N : ℕ) : ℝ :=
  letI := Classical.decPred (fun n : ℕ => n ∈ S)
  (Finset.sum (Finset.Icc 1 N) (fun n => if n ∈ S then (1 : ℝ) / (n : ℝ) else 0)) /
    harmonicSum N

/-- Terence Tao (2019/2022) Theorem 1.1: for every diverging threshold function `f : ℕ → ℝ`,
    the set of positive integers whose Collatz orbit attains a value `≤ f(n)` has logarithmic
    density `1`. -/
def TaoLogDensityAlmostBounded : Prop :=
  ∀ (f : ℕ → ℝ), (∀ B : ℝ, ∃ M : ℕ, ∀ n : ℕ, M ≤ n → B ≤ f n) →
    ∀ (ε : ℝ), 0 < ε →
      ∃ N₀ : ℕ, ∀ N : ℕ, N₀ ≤ N →
        1 - ε ≤ logDensityRatio {n : ℕ | 0 < n ∧ ∃ k : ℕ, (collatzStep^[k] n : ℝ) ≤ f n} N

/-- Logarithmic-density-1 Collatz sub-conjecture: the set of positive integers whose Collatz
    orbit reaches `1` has logarithmic density `1`. -/
def CollatzLogDensityOne : Prop :=
  ∀ (ε : ℝ), 0 < ε →
    ∃ N₀ : ℕ, ∀ N : ℕ, N₀ ≤ N →
      1 - ε ≤ logDensityRatio {n : ℕ | 0 < n ∧ ∃ k : ℕ, collatzStep^[k] n = 1} N

/-- Verbatim Erdős–Straus parent statement (`erdos-straus.lean`). -/
def ErdosStrausParent : Prop :=
  ∀ n : ℕ, 2 ≤ n → ∃ a b c : ℕ, 0 < a ∧ 0 < b ∧ 0 < c ∧
    4 * (a * b * c) = n * (b * c + a * c + a * b)

/-- Mordell (1967) 6-residue-class reduction of the Erdős–Straus conjecture mod `840`:
    `4/n = 1/a + 1/b + 1/c` holds for all `n ≥ 2` whose residue `n % 840` lies in the six
    quadratic-residue classes `{1, 121, 169, 289, 361, 529}`. -/
def ErdosStrausMordell840 : Prop :=
  ∀ n : ℕ, 2 ≤ n →
    (n % 840 = 1 ∨ n % 840 = 121 ∨ n % 840 = 169 ∨
      n % 840 = 289 ∨ n % 840 = 361 ∨ n % 840 = 529) →
    ∃ a b c : ℕ, 0 < a ∧ 0 < b ∧ 0 < c ∧
      4 * (a * b * c) = n * (b * c + a * c + a * b)

/-- Verbatim Legendre's Conjecture parent statement (`legendre.lean`). -/
def LegendreParent : Prop :=
  ∀ n : ℕ, 0 < n → ∃ p : ℕ, n ^ 2 < p ∧ p < (n + 1) ^ 2 ∧ Nat.Prime p

/-- Chebyshev's first prime-counting function `θ(x) = ∑_{p ≤ x, p prime} log p`. -/
noncomputable def chebyshevTheta (x : ℕ) : ℝ :=
  Finset.sum ((Finset.Icc 1 x).filter Nat.Prime) (fun p => Real.log (p : ℝ))

/-- Chebyshev-function reformulation of Legendre's Conjecture: `θ((n+1)² - 1) - θ(n²) > 0`
    for every positive integer `n ≥ 1`. -/
def ChebyshevSquareIntervalPos : Prop :=
  ∀ n : ℕ, 0 < n → 0 < chebyshevTheta ((n + 1) ^ 2 - 1) - chebyshevTheta (n ^ 2)

/-- Prime-gap exponent `0.51` conjecture (strictly below Baker–Harman–Pintz `0.525` and implied
    by Legendre's Conjecture): for all sufficiently large `x`, there is a prime in `(x, x + x^{51/100}]`. -/
def PrimeGapPow51 : Prop :=
  ∃ X₀ : ℕ, ∀ x : ℕ, X₀ ≤ x →
    ∃ p : ℕ, Nat.Prime p ∧ (x : ℝ) < (p : ℝ) ∧ (p : ℝ) ≤ (x : ℝ) + (x : ℝ) ^ (51 / 100 : ℝ)

/-- Verbatim Sidon set predicate from `open-erdos-30-sidon-epsilon.lean`. -/
def IsSidonIn (N : ℕ) (A : Finset ℕ) : Prop :=
  (∀ a ∈ A, 1 ≤ a ∧ a ≤ N) ∧
  (∀ a ∈ A, ∀ b ∈ A, ∀ c ∈ A, ∀ d ∈ A,
    a ≤ b → c ≤ d → a + b = c + d → a = c ∧ b = d)

/-- Lindström (1969) / Cilleruelo (2010) classical upper bound for Sidon sets:
    every Sidon set `A ⊆ {1, ..., N}` (`N ≥ 1`) satisfies `|A| ≤ √N + N^{1/4} + 1`. -/
def LindstromSidonBound : Prop :=
  ∀ (N : ℕ), 1 ≤ N →
    ∀ (A : Finset ℕ), IsSidonIn N A →
      (A.card : ℝ) ≤ Real.sqrt (N : ℝ) + (N : ℝ) ^ (1 / 4 : ℝ) + 1

/-- Chen Jingrun (1973) `p + P₂` Theorem: every sufficiently large even integer is the sum of a
    prime `p` and an integer `m` that is either prime or a product of two primes. -/
def ChenGoldbachPPlusP2 : Prop :=
  ∃ N₀ : ℕ, ∀ n : ℕ, N₀ ≤ n → Even n →
    ∃ p m : ℕ, Nat.Prime p ∧
      (Nat.Prime m ∨ ∃ q₁ q₂ : ℕ, Nat.Prime q₁ ∧ Nat.Prime q₂ ∧ m = q₁ * q₂) ∧
      n = p + m

-- Computable sanity checks on Collatz and Syracuse cycle numerators:
#guard collatzStep 1 = 4
#guard collatzStep 4 = 2
#guard collatzStep 2 = 1
#guard syrNum [2] = 1
#guard syrNum [2, 2] = 7
#guard syrNum [1, 2] = 5
