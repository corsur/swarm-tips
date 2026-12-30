-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `open-ym-wilson-area-law.lean`:
    verifies `rectWilsonLoop` evaluates to `1` on the trivial gauge field for `R = 2, T = 2` on
    `L = 4` (`2R ≤ L`, `2T ≤ L`) and agrees with `plaqObs` at `R = 1, T = 1`. -/
theorem nonvacuous_ym_wilson_area_law :
    rectWilsonLoop 4 (fun _ => 1) (0, 0, 0, 0) 0 1 2 2 = 1 ∧
    rectWilsonLoop 4 (fun _ => 1) (0, 0, 0, 0) 0 1 1 1 = plaqObs 4 (fun _ => 1) (0, 0, 0, 0) 0 1 ∧
    2 * 2 ≤ 4 := by
  refine ⟨?_, ?_, by decide⟩
  · simp [rectWilsonLoop, pathHolonomy, Matrix.trace_one]
  · simp [rectWilsonLoop, pathHolonomy, plaqObs, plaqHolonomy, Matrix.trace_one]
