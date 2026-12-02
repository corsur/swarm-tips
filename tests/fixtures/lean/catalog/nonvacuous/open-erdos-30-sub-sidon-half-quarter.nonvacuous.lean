-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Finset.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Analysis.SpecialFunctions.Pow.Real

private def IsSidonInW (N : ℕ) (A : Finset ℕ) : Prop :=
  (∀ a ∈ A, 1 ≤ a ∧ a ≤ N) ∧
  (∀ a ∈ A, ∀ b ∈ A, ∀ c ∈ A, ∀ d ∈ A,
    a ≤ b → c ≤ d → a + b = c + d → a = c ∧ b = d)

/-- Machine-checked non-vacuity witness for `open-erdos-30-sub-sidon-half-quarter.lean`:
    verifies concrete Sidon sets `{1, 2, 5, 7}` (`N = 7`, `|A| = 4`) and `{1, 2, 5, 10, 12}`
    (`N = 12`, `|A| = 5`) and confirms `{1, 2, 3}` is rejected. -/
theorem nonvacuous_erdos_30_sub_sidon_half_quarter :
    IsSidonInW 7 ({1, 2, 5, 7} : Finset ℕ) ∧
    IsSidonInW 12 ({1, 2, 5, 10, 12} : Finset ℕ) ∧
    ¬ IsSidonInW 4 ({1, 2, 3} : Finset ℕ) := by
  refine ⟨⟨by decide, by decide⟩, ⟨by decide, by decide⟩, ?_⟩
  rintro ⟨_, h⟩
  have hbad := h 2 (by decide) 2 (by decide) 1 (by decide) 3 (by decide)
    (by decide) (by decide) (by decide)
  omega
