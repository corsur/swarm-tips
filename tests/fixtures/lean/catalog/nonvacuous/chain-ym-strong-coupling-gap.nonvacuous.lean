-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-ym-strong-coupling-gap.lean`:
    verifies trivial-field plaquette trace `1`, zero Wilson action, and `torusDist4` on `L = 4`. -/
theorem nonvacuous_ym_strong_coupling_gap :
    (∀ (x : Lat4 4) (μ ν : Fin 4), plaqObs 4 (fun _ => 1) x μ ν = 1) ∧
    wilsonAction 4 (fun _ => 1) = 0 ∧
    torusDist4 4 (0, 0, 0, 0) (2, 0, 0, 0) = 2 := by
  refine ⟨fun x μ ν => by simp [plaqObs, plaqHolonomy, Matrix.trace_one],
          by simp [wilsonAction, plaqObs, plaqHolonomy, Matrix.trace_one],
          by decide⟩
