-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.YangMills.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-ym-block-dobrushin-engine.lean`:
    verifies `cubeLinks 8 (0,0,0,0) 1` contains the center link, excludes a distant link, and
    `updateLinks` preserves the trivial gauge field. -/
theorem nonvacuous_ym_block_dobrushin_engine :
    ((0, 0, 0, 0), (0 : Fin 4)) ∈ cubeLinks 8 (0, 0, 0, 0) 1 ∧
    ((4, 0, 0, 0), (0 : Fin 4)) ∉ cubeLinks 8 (0, 0, 0, 0) 1 ∧
    updateLinks 8 (cubeLinks 8 (0, 0, 0, 0) 1) (fun _ => 1) (fun _ => 1) = (fun _ => 1) := by
  refine ⟨?_, ?_, ?_⟩
  · simp only [cubeLinks, Finset.mem_filter, Finset.mem_univ, true_and]; decide
  · simp only [cubeLinks, Finset.mem_filter, Finset.mem_univ, true_and]; decide
  · funext e
    unfold updateLinks
    split_ifs <;> rfl
