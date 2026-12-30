-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-bg-c1-bombieri-vinogradov.lean`:
    verifies `thetaAP 5 1 0 = Chebyshev.theta 5`, `maxApError 5 1 = 0`, and `0 < Chebyshev.theta 5`. -/
theorem nonvacuous_bg_c1_bombieri_vinogradov :
    thetaAP 5 1 0 = Chebyshev.theta 5 ∧
    maxApError 5 1 = 0 ∧
    0 < Chebyshev.theta 5 := by
  have hθ : thetaAP 5 1 0 = Chebyshev.theta 5 := by
    unfold thetaAP Chebyshev.theta
    congr 1; ext p; simp [Nat.mod_one]
  refine ⟨hθ, ?_, Chebyshev.theta_pos (by norm_num)⟩
  unfold maxApError
  simp [Finset.range_one, hθ]
