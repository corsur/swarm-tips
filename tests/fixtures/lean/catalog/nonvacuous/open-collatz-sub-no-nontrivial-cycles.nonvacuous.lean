-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Logic.Function.Iterate
import Mathlib.Tactic.IntervalCases

private def collatz (n : ℕ) : ℕ := if n % 2 = 0 then n / 2 else 3 * n + 1

private def statementProp : Prop :=
  ∀ n : ℕ, 0 < n → (∃ k : ℕ, 0 < k ∧ collatz^[k] n = n) → ∃ j : ℕ, collatz^[j] n = 1

private lemma collatz_iter_three_mul_one (q : ℕ) : collatz^[3 * q] 1 = 1 := by
  induction q with
  | zero => rfl
  | succ q ih =>
    have hmul : 3 * (q + 1) = 3 + 3 * q := by omega
    rw [hmul, Function.iterate_add_apply, ih]
    decide

private lemma collatz_iter_one_mem (m : ℕ) :
    collatz^[m] 1 = 1 ∨ collatz^[m] 1 = 4 ∨ collatz^[m] 1 = 2 := by
  have hsplit : m = m % 3 + 3 * (m / 3) := (Nat.mod_add_div m 3).symm
  rw [hsplit, Function.iterate_add_apply, collatz_iter_three_mul_one]
  have hlt : m % 3 < 3 := Nat.mod_lt m (by decide)
  interval_cases (m % 3) <;> decide

/-- Machine-checked non-vacuity witness for `open-collatz-sub-no-nontrivial-cycles.lean`:
    (1) Elements of the trivial cycle `{1, 2, 4}` satisfy the positive-period hypothesis and
        reach `1` (`j = 0, 1, 2`);
    (2) `n = 3` reaches `1` in `7` steps yet is NOT periodic (`∀ k > 0, collatz^[k] 3 ≠ 3`),
        certifying the cycle premise is non-vacuously selective. -/
theorem nonvacuous_collatz_sub_no_nontrivial_cycles :
    ((0 < 1 ∧ 0 < 3 ∧ collatz^[3] 1 = 1 ∧ collatz^[0] 1 = 1) ∧
     (0 < 2 ∧ 0 < 3 ∧ collatz^[3] 2 = 2 ∧ collatz^[1] 2 = 1) ∧
     (0 < 4 ∧ 0 < 3 ∧ collatz^[3] 4 = 4 ∧ collatz^[2] 4 = 1)) ∧
    (collatz^[7] 3 = 1 ∧ ∀ k : ℕ, 0 < k → collatz^[k] 3 ≠ 3) := by
  refine ⟨⟨by decide, by decide, by decide⟩, by decide, ?_⟩
  intro k hk
  by_cases hlt : k < 7
  · interval_cases k <;> decide
  · have hge : 7 ≤ k := by omega
    have hsplit : k = (k - 7) + 7 := by omega
    rw [hsplit, Function.iterate_add_apply, show collatz^[7] 3 = 1 by decide]
    rcases collatz_iter_one_mem (k - 7) with h1 | h4 | h2 <;> omega

/-- Check #4 triviality probe: neither `statementProp` nor `¬ statementProp` closes by `simp`. -/
theorem check4_nontrivial : True := by
  fail_if_success (have _ : statementProp := by simp)
  fail_if_success (have _ : ¬ statementProp := by simp)
  trivial
