-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic

private def statementProp : Prop :=
  ∀ N : ℕ, ∃ p q : ℕ, N ≤ p ∧ Nat.Prime p ∧ Nat.Prime q ∧ p < q ∧ q - p ≤ 6

/-- Machine-checked non-vacuity and gap-separation witness for
    `open-twin-primes-sub-gap-le-6.lean`:
    (1) Concrete prime pairs with gap `≤ 6` at thresholds `0`, `20`, and `100`, including the
        exact gap-`6` ("sexy prime") pair `(23, 29)` where `25` is composite (`23` is not a twin prime);
    (2) Negative gap witness: the prime pair `(19, 29)` has gap `10 > 6`. -/
theorem nonvacuous_twin_primes_sub_gap_le_6 :
    (∃ p q : ℕ, 0 ≤ p ∧ Nat.Prime p ∧ Nat.Prime q ∧ p < q ∧ q - p ≤ 6) ∧
    (20 ≤ 23 ∧ Nat.Prime 23 ∧ Nat.Prime 29 ∧ 23 < 29 ∧ 29 - 23 = 6 ∧ ¬ Nat.Prime 25) ∧
    (∃ p q : ℕ, 100 ≤ p ∧ Nat.Prime p ∧ Nat.Prime q ∧ p < q ∧ q - p ≤ 6) ∧
    (Nat.Prime 19 ∧ Nat.Prime 29 ∧ 19 < 29 ∧ ¬ (29 - 19 ≤ 6)) := by
  refine ⟨⟨7, 11, by decide⟩, by decide, ⟨101, 103, by decide⟩, by decide⟩

/-- Check #4 triviality probe: neither `statementProp` nor `¬ statementProp` closes by `simp`. -/
theorem check4_nontrivial : True := by
  fail_if_success (have _ : statementProp := by simp)
  fail_if_success (have _ : ¬ statementProp := by simp)
  trivial
