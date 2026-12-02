-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Finset.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Analysis.SpecialFunctions.Pow.Real

private def IsSidonInW (N : ℕ) (A : Finset ℕ) : Prop :=
  (∀ a ∈ A, 1 ≤ a ∧ a ≤ N) ∧
  (∀ a ∈ A, ∀ b ∈ A, ∀ c ∈ A, ∀ d ∈ A,
    a ≤ b → c ≤ d → a + b = c + d → a = c ∧ b = d)

/-- Machine-checked non-vacuity witness for `open-erdos-30-sidon-epsilon.lean`:
    verifies `{1, 2, 5, 7}` is a 4-element Sidon set in `{1, ..., 7}`, `{1, 2, 5, 10, 12}`
    is a 5-element Sidon set in `{1, ..., 12}`, and `{1, 2, 3}` is NOT Sidon (`2 + 2 = 1 + 3`). -/
theorem nonvacuous_erdos_30_sidon_epsilon :
    (IsSidonInW 7 ({1, 2, 5, 7} : Finset ℕ) ∧ ({1, 2, 5, 7} : Finset ℕ).card = 4) ∧
    (IsSidonInW 12 ({1, 2, 5, 10, 12} : Finset ℕ) ∧ ({1, 2, 5, 10, 12} : Finset ℕ).card = 5) ∧
    ¬ IsSidonInW 4 ({1, 2, 3} : Finset ℕ) := by
  refine ⟨⟨⟨by decide, by decide⟩, by decide⟩,
          ⟨⟨by decide, by decide⟩, by decide⟩,
          ?_⟩
  rintro ⟨_, h⟩
  have hbad := h 2 (by decide) 2 (by decide) 1 (by decide) 3 (by decide)
    (by decide) (by decide) (by decide)
  omega
