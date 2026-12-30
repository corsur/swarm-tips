-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `open-ym-sub-su2-beta10-uniform-gap.lean`
    (consolidated onto `SwarmProofs.Chains.YangMills.Defs.V1`). -/
theorem nonvacuous_ym_sub_su2_beta10_uniform_gap :
    (∀ (x : Lat4 4) (μ ν : Fin 4), plaqObs 4 (fun _ => 1) x μ ν = 1) ∧
    wilsonAction 4 (fun _ => 1) = 0 ∧
    torusDist4 4 (0, 0, 0, 0) (2, 0, 0, 0) = 2 ∧
    (0 : ℝ) < 10 := by
  refine ⟨fun x μ ν => by simp [plaqObs, plaqHolonomy, Matrix.trace_one],
          by simp [wilsonAction, plaqObs, plaqHolonomy, Matrix.trace_one],
          by decide, by norm_num⟩
