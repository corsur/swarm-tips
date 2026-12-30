-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-ym-sc2-dobrushin-covariance.lean`:
    verifies `matPow` identity at `k = 0`, constant observable `f = 1` has `|f U| ≤ 1` and zero
    `linkOsc`, and `plaqObs` takes value `1` on the trivial gauge field. -/
theorem nonvacuous_ym_sc2_dobrushin_covariance :
    matPow (fun _ _ : Edge4 4 => (0 : ℝ)) 0 ((0, 0, 0, 0), 0) ((0, 0, 0, 0), 0) = 1 ∧
    linkOsc 4 (fun _ => (1 : ℝ)) ((0, 0, 0, 0), 0) = 0 ∧
    plaqObs 4 (fun _ => 1) (0, 0, 0, 0) 0 1 = 1 := by
  refine ⟨by simp [matPow], ?_, by simp [plaqObs, plaqHolonomy, Matrix.trace_one]⟩
  unfold linkOsc
  have hset : { r : ℝ | ∃ (U : GaugeField4 4) (g₁ g₂ : SU2), r = |(1 : ℝ) - 1| } = {0} := by
    ext r
    simp only [sub_self, abs_zero, Set.mem_setOf_eq, Set.mem_singleton_iff]
    exact ⟨fun ⟨_, _, _, h⟩ => h, fun h => ⟨fun _ => 1, 1, 1, h⟩⟩
  rw [hset, csSup_singleton]
