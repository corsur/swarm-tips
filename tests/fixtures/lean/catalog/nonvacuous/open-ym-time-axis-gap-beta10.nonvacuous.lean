-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `open-ym-time-axis-gap-beta10.lean`:
    verifies spatial plaquettes on distinct Euclidean time slices `t₁ = 0`, `t₂ = 2` on `L = 4`
    at `β = 10` have `torusDist1D 4 0 2 = 2` and exact unit trace at `U = 1`. -/
theorem nonvacuous_ym_time_axis_gap_beta10 :
    (0 : ℝ) < 10 ∧
    torusDist1D 4 0 2 = 2 ∧
    plaqObs 4 (fun _ => 1) (0, 1, 2, 3) 1 2 = 1 ∧
    plaqObs 4 (fun _ => 1) (2, 1, 2, 3) 1 2 = 1 := by
  exact ⟨by norm_num, by decide,
         by simp [plaqObs, plaqHolonomy, Matrix.trace_one],
         by simp [plaqObs, plaqHolonomy, Matrix.trace_one]⟩
