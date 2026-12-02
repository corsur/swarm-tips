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

/-- Erdős Problem #30 Stepping Stone [Child 1]: Break the Balogh–Füredi–Roy (2023)
    `√N + 0.998 · N^(1/4)` world record for Sidon sets down to `≤ √N + (1/2) · N^(1/4)`
    for all sufficiently large `N`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∃ (N₀ : ℕ), ∀ (N : ℕ), N₀ ≤ N →
    ∀ (A : Finset ℕ), IsSidonIn N A →
      (A.card : ℝ) ≤ Real.sqrt (N : ℝ) + (1 / 2 : ℝ) * (N : ℝ) ^ (1 / 4 : ℝ)
