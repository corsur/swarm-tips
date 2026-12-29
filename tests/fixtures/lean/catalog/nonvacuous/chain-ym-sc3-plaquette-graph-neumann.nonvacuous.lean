-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-ym-sc3-plaquette-graph-neumann.lean`:
    verifies the zero matrix satisfies all SC3 hypotheses with `r = 1/36` (`18 * r = 1/2 < 1`),
    computes `neumannSeries 0 e e = 1` and `neumannSeries 0 e₁ e₂ = 0` (`e₁ ≠ e₂`), and checks
    `torusDist4 4 e₁.1 e₂.1 = 2`. -/
theorem nonvacuous_ym_sc3_plaquette_graph_neumann :
    let A : Edge4 4 → Edge4 4 → ℝ := fun _ _ => 0
    let e₁ : Edge4 4 := ((0, 0, 0, 0), 0)
    let e₂ : Edge4 4 := ((2, 0, 0, 0), 0)
    (0 : ℝ) < 1 / 36 ∧ 18 * (1 / 36 : ℝ) < 1 ∧
    neumannSeries A e₁ e₁ = 1 ∧
    neumannSeries A e₁ e₂ = 0 ∧
    torusDist4 4 e₁.1 e₂.1 = 2 := by
  refine ⟨by norm_num, by norm_num, ?_, ?_, by decide⟩
  · unfold neumannSeries
    rw [tsum_eq_single 0]
    · simp [matPow]
    · intro k hk
      cases k with
      | zero => exact absurd rfl hk
      | succ k => simp [matPow]
  · unfold neumannSeries
    have hzero : (fun k : ℕ => matPow (fun _ _ : Edge4 4 => (0 : ℝ)) k
        ((0, 0, 0, 0), 0) ((2, 0, 0, 0), 0)) = fun _ => 0 := by
      funext k
      cases k with
      | zero => simp [matPow]
      | succ k => simp [matPow]
    rw [hzero, tsum_zero]
