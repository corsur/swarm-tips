-- @lean-policy: 4
import Mathlib.Data.Finset.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Analysis.SpecialFunctions.Pow.Real

/-- A finite set `A ⊆ {1, ..., N}` is a Sidon (`B₂`) set iff all unordered pairwise sums
    `a + b` (`a ≤ b`, including `a = b`) are distinct. -/
def IsSidonIn (N : ℕ) (A : Finset ℕ) : Prop :=
  (∀ a ∈ A, 1 ≤ a ∧ a ≤ N) ∧
  (∀ a ∈ A, ∀ b ∈ A, ∀ c ∈ A, ∀ d ∈ A,
    a ≤ b → c ≤ d → a + b = c + d → a = c ∧ b = d)

/-- Erdős Problem #30 Stepping Stone [Child 0]: Break the 57-year Lindström (1969) /
    Balogh–Füredi–Roy (2023) `N^(1/4)` exponent barrier for Sidon sets: prove
    `h(N) = √N + o(N^(1/4))`, i.e., for every `δ > 0`, eventually every Sidon set
    `A ⊆ {1, ..., N}` satisfies `|A| ≤ √N + δ · N^(1/4)`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ (δ : ℝ), 0 < δ →
    ∃ (N₀ : ℕ), ∀ (N : ℕ), N₀ ≤ N →
      ∀ (A : Finset ℕ), IsSidonIn N A →
        (A.card : ℝ) ≤ Real.sqrt (N : ℝ) + δ * (N : ℝ) ^ (1 / 4 : ℝ)
