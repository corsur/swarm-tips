-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `open-ym-sub-su2-weak-coupling-gap.lean`
    (consolidated onto `SwarmProofs.Chains.YangMills.Defs.V1`). -/
theorem nonvacuous_ym_sub_su2_weak_coupling_gap :
    (∀ (x : Lat4 4) (μ ν : Fin 4), plaqObs 4 (fun _ => 1) x μ ν = 1) ∧
    wilsonAction 4 (fun _ => 1) = 0 ∧
    torusDist4 4 (0, 0, 0, 0) (2, 0, 0, 0) = 2 ∧
    (4 : ℝ) ≤ 4 := by
  refine ⟨fun x μ ν => by simp [plaqObs, plaqHolonomy, Matrix.trace_one],
          by simp [wilsonAction, plaqObs, plaqHolonomy, Matrix.trace_one],
          by decide, le_refl _⟩
