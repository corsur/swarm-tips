-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

open scoped Classical in
/-- Machine-checked non-vacuity witness for `open-ym-block-dobrushin-beta10.lean`:
    verifies `R = 1` cube geometry on `L = 8 ≥ 4 * 1 + 4` and nontrivial exterior plaquette
    boundary `extBoundary 8 (cubeLinks 8 (0,0,0,0) 1)`. -/
theorem nonvacuous_ym_block_dobrushin_beta10 :
    4 * 1 + 4 ≤ 8 ∧
    ((0, 0, 0, 0), (0 : Fin 4)) ∈ cubeLinks 8 (0, 0, 0, 0) 1 ∧
    ((2, 0, 0, 0), (1 : Fin 4)) ∈ extBoundary 8 (cubeLinks 8 (0, 0, 0, 0) 1) := by
  refine ⟨by decide, ?_, ?_⟩
  · simp only [cubeLinks, Finset.mem_filter, Finset.mem_univ, true_and]; decide
  · simp only [extBoundary, cubeLinks, Finset.mem_filter, Finset.mem_univ, true_and]
    refine ⟨by decide, ⟨((1, 0, 0, 0), 0), by decide, ?_⟩⟩
    exact ⟨by decide, (1, 0, 0, 0), 0, 1, by decide, by decide, by decide⟩
