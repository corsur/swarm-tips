-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Collatz.Defs.V1
import Mathlib.Tactic.NormNum

/-- Machine-checked non-vacuity witness for `open-collatz-sub-log-density-one.lean`:
    for `ε = 1/2 > 0` and `N = 1`, the truncated logarithmic density of positive integers
    reaching `1` under `collatzStep` equals `1 ≥ 1 - ε`. -/
theorem nonvacuous_open_collatz_sub_log_density_one :
    0 < (1 / 2 : ℝ) ∧
    1 - (1 / 2 : ℝ) ≤
      logDensityRatio {n : ℕ | 0 < n ∧ ∃ k : ℕ, collatzStep^[k] n = 1} 1 := by
  refine ⟨by norm_num, ?_⟩
  have h1 : 1 ∈ {n : ℕ | 0 < n ∧ ∃ k : ℕ, collatzStep^[k] n = 1} :=
    ⟨Nat.one_pos, ⟨0, rfl⟩⟩
  unfold logDensityRatio harmonicSum
  simp only [Finset.Icc_self, Finset.sum_singleton, Nat.cast_one, div_one]
  rw [if_pos h1]
  norm_num
