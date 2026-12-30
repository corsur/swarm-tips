-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-ym-sc4-plaquette-bounds.lean`:
    verifies on `L = 4`, `x = (0,0,0,0)`, `μ = 0, ν = 1` that `plaqLinks` has cardinality `4`,
    every link in `plaqLinks` has `torusDist4 ≤ 1` from `x`, and `|plaqObs| = 1 ≤ 1` at `U = 1`. -/
theorem nonvacuous_ym_sc4_plaquette_bounds :
    (plaqLinks 4 (0, 0, 0, 0) 0 1).card = 4 ∧
    (∀ e ∈ plaqLinks 4 (0, 0, 0, 0) 0 1, torusDist4 4 (0, 0, 0, 0) e.1 ≤ 1) ∧
    |plaqObs 4 (fun _ => 1) (0, 0, 0, 0) 0 1| ≤ 1 := by
  refine ⟨by decide, ?_, ?_⟩
  · intro e he
    simp only [plaqLinks, Finset.mem_insert, Finset.mem_singleton] at he
    rcases he with rfl | rfl | rfl | rfl <;> decide
  · simp [plaqObs, plaqHolonomy, Matrix.trace_one]
