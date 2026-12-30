-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1
import Mathlib.Tactic.NormNum

/-- Machine-checked non-vacuity witness for `chain-collatz-1-tao-log-density.lean`:
    the diverging threshold `f(n) = n` satisfies `∀ B, ∃ M, ∀ n ≥ M, B ≤ f n`, and at `N = 1`
    the truncated logarithmic density of `{n > 0 | ∃ k, collatzStep^[k] n ≤ f n}` is `1 ≥ 1 - 1/2`. -/
theorem nonvacuous_chain_collatz_1_tao_log_density :
    (∀ B : ℝ, ∃ M : ℕ, ∀ n : ℕ, M ≤ n → B ≤ (n : ℝ)) ∧
    (0 < (1 / 2 : ℝ) ∧
      1 - (1 / 2 : ℝ) ≤
        logDensityRatio {n : ℕ | 0 < n ∧ ∃ k : ℕ, (collatzStep^[k] n : ℝ) ≤ (n : ℝ)} 1) := by
  refine ⟨fun B => ?_, by norm_num, ?_⟩
  · obtain ⟨M, hM⟩ := exists_nat_ge B
    exact ⟨M, fun n hn => le_trans hM (Nat.cast_le.mpr hn)⟩
  · have h1 : 1 ∈ {n : ℕ | 0 < n ∧ ∃ k : ℕ, (collatzStep^[k] n : ℝ) ≤ (n : ℝ)} :=
      ⟨Nat.one_pos, ⟨0, by simp⟩⟩
    unfold logDensityRatio harmonicSum
    simp only [Finset.Icc_self, Finset.sum_singleton, Nat.cast_one, div_one]
    rw [if_pos h1]
    norm_num
