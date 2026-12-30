-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-ym-strong-coupling-area-law.lean`:
    verifies the `2 × 2` rectangular Wilson loop on `L = 4` evaluates to `1` on the trivial gauge
    field and satisfies `2 * 2 ≤ 4`, `1 ≤ 2`, with enclosed area `2 * 2 = 4`. -/
theorem nonvacuous_ym_strong_coupling_area_law :
    rectWilsonLoop 4 (fun _ => 1) (0, 0, 0, 0) 0 1 2 2 = 1 ∧
    rectWilsonLoop 4 (fun _ => 1) (0, 0, 0, 0) 0 1 1 1 = plaqObs 4 (fun _ => 1) (0, 0, 0, 0) 0 1 ∧
    2 * 2 ≤ 4 := by
  refine ⟨?_, ?_, by decide⟩
  · simp [rectWilsonLoop, pathHolonomy, Matrix.trace_one]
  · simp [rectWilsonLoop, pathHolonomy, plaqObs, plaqHolonomy, Matrix.trace_one]
