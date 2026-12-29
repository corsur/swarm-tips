-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-qpcp-stabilizer-log-depth-barrier.lean`:
    proves the 2-qubit identity gate is Clifford (`IsClifford2Qubit 1`), `|000⟩` is a valid
    stabilizer state (`IsStabilizerState 2 1`), and its ancilla-extended `zCheckProj 2 {0}`
    energy vanishes. -/
theorem nonvacuous_qpcp_stabilizer_log_depth_barrier :
    IsClifford2Qubit (1 : Matrix (Fin 4) (Fin 4) ℂ) ∧
    IsStabilizerState 2 1 (evalCircuitState (2 + 1) []) ∧
    (ancillaQuadForm 2 1 (zCheckProj 2 {0}) (evalCircuitState (2 + 1) [])).re = 0 := by
  refine ⟨⟨by simp, fun a b => ⟨0, a, b, by simp⟩⟩, ⟨[], fun _ h => by simp at h, rfl⟩, ?_⟩
  have heval : evalCircuitState (2 + 1) [] = basisZeroState (2 + 1) := rfl
  rw [heval]
  unfold ancillaQuadForm matQuadForm
  rw [Complex.re_sum]
  refine Finset.sum_eq_zero fun t _ => ?_
  rw [Complex.re_sum]
  refine Finset.sum_eq_zero fun x _ => ?_
  fin_cases t <;> fin_cases x <;>
    simp [ancSlice, joinIdx, basisZeroState, Matrix.mulVec, dotProduct,
      zCheckProj, checkParity, qubitBit]
