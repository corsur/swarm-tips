-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Machine-checked non-vacuity witness for `open-bg-elliott-halberstam.lean`:
    evaluates `thetaAP 3 1 0 = Chebyshev.theta 3 = log 2 + log 3 > 0`, confirming `maxApError 3 1 = 0`
    and non-degeneracy of the `thetaAP` / `Chebyshev.theta` bridge. -/
theorem nonvacuous_bg_elliott_halberstam :
    thetaAP 3 1 0 = Chebyshev.theta 3 ∧
    maxApError 3 1 = 0 ∧
    0 < Chebyshev.theta 3 := by
  have hθ : thetaAP 3 1 0 = Chebyshev.theta 3 := by
    unfold thetaAP Chebyshev.theta
    congr 1
    ext p
    simp [Nat.mod_one]
  refine ⟨hθ, ?_, Chebyshev.theta_pos (by norm_num)⟩
  unfold maxApError
  simp [Finset.range_one, hθ]
