-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-ym-sc1-single-link-tv.lean`:
    exhibits two distinct links sharing a plaquette on `L = 4` (`(0, 0)` and `(0, 1)` in
    plaquette `p(0, 0, 1)`), verifies `0 < 1 - exp(-4 * (1/100))`, and verifies `18 * (1 - exp(-4/100)) < 1`. -/
theorem nonvacuous_ym_sc1_single_link_tv :
    let e₁ : Edge4 4 := ((0, 0, 0, 0), 0)
    let e₂ : Edge4 4 := ((0, 0, 0, 0), 1)
    SharesPlaquette 4 e₁ e₂ ∧
    0 < 1 - Real.exp (-4 * (1 / 100 : ℝ)) ∧
    18 * (1 - Real.exp (-4 * (1 / 100 : ℝ))) < 1 := by
  refine ⟨⟨by decide, (0, 0, 0, 0), 0, 1, by decide, by decide, by decide⟩, ?_, ?_⟩
  · have hlt : Real.exp (-4 * (1 / 100 : ℝ)) < 1 := Real.exp_lt_one_iff.mpr (by norm_num)
    linarith
  · have hge : 1 - 4 * (1 / 100 : ℝ) ≤ Real.exp (-4 * (1 / 100 : ℝ)) := by
      have h := Real.add_one_le_exp (-4 * (1 / 100 : ℝ))
      linarith
    linarith
