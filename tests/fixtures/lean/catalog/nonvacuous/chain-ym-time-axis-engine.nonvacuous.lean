-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-ym-time-axis-engine.lean`:
    verifies spatial plaquette orientation `1 ≤ μ < ν < 4` (`μ = 1, ν = 2`), nontrivial
    Euclidean time separation `torusDist1D 4 0 2 = 2`, and `plaqObs = 1` on `U = 1`. -/
theorem nonvacuous_ym_time_axis_engine :
    (1 : ℕ) ≤ (1 : Fin 4).val ∧ (1 : Fin 4).val < (2 : Fin 4).val ∧
    torusDist1D 4 0 2 = 2 ∧
    plaqObs 4 (fun _ => 1) (0, 0, 0, 0) 1 2 = 1 := by
  refine ⟨by decide, by decide, by decide, by simp [plaqObs, plaqHolonomy, Matrix.trace_one]⟩
