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

/-- Erdős Problem #30 ($1,000 prize) [Parent]: For every `ε > 0`, there exists `C > 0`
    such that every Sidon set `A ⊆ {1, ..., N}` (`N ≥ 1`) satisfies
    `|A| ≤ √N + C · N^ε`.
    Solver proofs must start with `-- SPDX-License-Identifier: Apache-2.0` for registry promotion. -/
def statementProp : Prop :=
  ∀ (ε : ℝ), 0 < ε →
    ∃ (C : ℝ), 0 < C ∧
      ∀ (N : ℕ), 1 ≤ N →
        ∀ (A : Finset ℕ), IsSidonIn N A →
          (A.card : ℝ) ≤ Real.sqrt (N : ℝ) + C * (N : ℝ) ^ ε
