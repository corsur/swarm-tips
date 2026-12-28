-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic

private def statementProp : Prop :=
  ∃ N₀ : ℕ, ∀ n : ℕ, N₀ ≤ n → Even n → ∃ p q : ℕ, Nat.Prime p ∧ Nat.Prime q ∧ n = p + q

/-- Machine-checked non-vacuity and threshold-necessity witness for
    `open-goldbach-sub-asymptotic.lean`:
    (1) Concrete even integers `4, 10, 100` satisfy `Even n` and decompose into sums of two primes;
    (2) `n = 2` is even yet is NOT a sum of two primes (since every prime is `≥ 2`), showing
        any valid threshold `N₀` must satisfy `N₀ ≥ 3` (equivalently `≥ 4` on even integers). -/
theorem nonvacuous_goldbach_sub_asymptotic :
    (Even 4 ∧ ∃ p q : ℕ, Nat.Prime p ∧ Nat.Prime q ∧ 4 = p + q) ∧
    (Even 10 ∧ ∃ p q : ℕ, Nat.Prime p ∧ Nat.Prime q ∧ 10 = p + q) ∧
    (Even 100 ∧ ∃ p q : ℕ, Nat.Prime p ∧ Nat.Prime q ∧ 100 = p + q) ∧
    (Even 2 ∧ ¬ ∃ p q : ℕ, Nat.Prime p ∧ Nat.Prime q ∧ 2 = p + q) := by
  refine ⟨⟨⟨2, by decide⟩, ⟨2, 2, by decide, by decide, by decide⟩⟩,
          ⟨⟨5, by decide⟩, ⟨3, 7, by decide, by decide, by decide⟩⟩,
          ⟨⟨50, by decide⟩, ⟨3, 97, by decide, by decide, by decide⟩⟩,
          ⟨⟨1, by decide⟩, ?_⟩⟩
  rintro ⟨p, q, hp, hq, heq⟩
  have hp2 := hp.two_le
  have hq2 := hq.two_le
  omega

/-- Check #4 triviality probe: neither `statementProp` nor `¬ statementProp` closes by `simp`. -/
theorem check4_nontrivial : True := by
  fail_if_success (have _ : statementProp := by simp)
  fail_if_success (have _ : ¬ statementProp := by simp)
  trivial
