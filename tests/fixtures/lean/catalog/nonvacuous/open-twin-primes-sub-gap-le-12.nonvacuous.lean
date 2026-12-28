-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic

private def statementProp : Prop :=
  ∀ N : ℕ, ∃ p q : ℕ, N ≤ p ∧ Nat.Prime p ∧ Nat.Prime q ∧ p < q ∧ q - p ≤ 12

/-- Machine-checked non-vacuity and gap-separation witness for
    `open-twin-primes-sub-gap-le-12.lean`:
    (1) Concrete prime pairs with gap `≤ 12` at thresholds `0`, `20`, and `100`, including the
        gap-`8` pair `(23, 31)` and exact gap-`12` pair `(19, 31)` which satisfy `≤ 12` while
        strictly exceeding the `≤ 6` threshold;
    (2) Negative gap witness: the prime pair `(19, 37)` has gap `18 > 12`. -/
theorem nonvacuous_twin_primes_sub_gap_le_12 :
    (∃ p q : ℕ, 0 ≤ p ∧ Nat.Prime p ∧ Nat.Prime q ∧ p < q ∧ q - p ≤ 12) ∧
    (20 ≤ 23 ∧ Nat.Prime 23 ∧ Nat.Prime 31 ∧ 23 < 31 ∧ 31 - 23 ≤ 12 ∧ ¬ (31 - 23 ≤ 6)) ∧
    (19 ≤ 19 ∧ Nat.Prime 19 ∧ Nat.Prime 31 ∧ 19 < 31 ∧ 31 - 19 = 12 ∧ ¬ (31 - 19 ≤ 6)) ∧
    (∃ p q : ℕ, 100 ≤ p ∧ Nat.Prime p ∧ Nat.Prime q ∧ p < q ∧ q - p ≤ 12) ∧
    (Nat.Prime 19 ∧ Nat.Prime 37 ∧ 19 < 37 ∧ ¬ (37 - 19 ≤ 12)) := by
  refine ⟨⟨7, 11, by decide⟩, by decide, by decide, ⟨101, 103, by decide⟩, by decide⟩

/-- Check #4 triviality probe: neither `statementProp` nor `¬ statementProp` closes by `simp`. -/
theorem check4_nontrivial : True := by
  fail_if_success (have _ : statementProp := by simp)
  fail_if_success (have _ : ¬ statementProp := by simp)
  trivial
