-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Logic.Function.Iterate
import Mathlib.Tactic.IntervalCases

private def collatz (n : ℕ) : ℕ := if n % 2 = 0 then n / 2 else 3 * n + 1

private def statementProp : Prop :=
  ∀ n : ℕ, 0 < n → ∃ B : ℕ, ∀ k : ℕ, collatz^[k] n ≤ B

private lemma collatz_iter_three_mul_one (q : ℕ) : collatz^[3 * q] 1 = 1 := by
  induction q with
  | zero => rfl
  | succ q ih =>
    have hmul : 3 * (q + 1) = 3 + 3 * q := by omega
    rw [hmul, Function.iterate_add_apply, ih]
    decide

private lemma collatz_iter_one_le_four (k : ℕ) : collatz^[k] 1 ≤ 4 := by
  have hsplit : k = k % 3 + 3 * (k / 3) := (Nat.mod_add_div k 3).symm
  rw [hsplit, Function.iterate_add_apply, collatz_iter_three_mul_one]
  have hlt : k % 3 < 3 := Nat.mod_lt k (by decide)
  interval_cases (k % 3) <;> decide

/-- Machine-checked non-vacuity and sharp-bound witness for
    `open-collatz-sub-all-orbits-bounded.lean`:
    (1) Orbit of `n = 1` is uniformly bounded by `B = 4` (and not by `3`, since `collatz^[1] 1 = 4`);
    (2) Orbit of `n = 3` reaches `1` at step `7` and is uniformly bounded by `B = 16`
        (and not by `15`, since `collatz^[3] 3 = 16`). -/
theorem nonvacuous_collatz_sub_all_orbits_bounded :
    ((∀ k : ℕ, collatz^[k] 1 ≤ 4) ∧ ¬ (∀ k : ℕ, collatz^[k] 1 ≤ 3)) ∧
    (collatz^[7] 3 = 1 ∧ (∀ k : ℕ, collatz^[k] 3 ≤ 16) ∧ ¬ (∀ k : ℕ, collatz^[k] 3 ≤ 15)) := by
  refine ⟨⟨collatz_iter_one_le_four, ?_⟩, by decide, ?_, ?_⟩
  · intro hle
    have h1 := hle 1
    have hval : collatz^[1] 1 = 4 := by decide
    omega
  · intro k
    by_cases hlt : k < 7
    · interval_cases k <;> decide
    · have hsplit : k = (k - 7) + 7 := by omega
      rw [hsplit, Function.iterate_add_apply, show collatz^[7] 3 = 1 by decide]
      have h4 := collatz_iter_one_le_four (k - 7)
      omega
  · intro hle
    have h3 := hle 3
    have hval : collatz^[3] 3 = 16 := by decide
    omega

/-- Check #4 triviality probe: neither `statementProp` nor `¬ statementProp` closes by `simp`. -/
theorem check4_nontrivial : True := by
  fail_if_success (have _ : statementProp := by simp)
  fail_if_success (have _ : ¬ statementProp := by simp)
  trivial
