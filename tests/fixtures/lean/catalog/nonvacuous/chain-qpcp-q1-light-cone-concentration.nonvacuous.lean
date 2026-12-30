-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-qpcp-q1-light-cone-concentration.lean`:
    evaluates `setHammingDist`, `zBasisMass`, and the light-cone exponential bound on
    `n = 2, a = 1, circ = []` for maximally separated singletons `{00}` and `{11}`. -/
theorem nonvacuous_qpcp_q1_light_cone_concentration :
    let S₁ : Finset (Fin (2 ^ 2)) := {⟨0, by decide⟩}
    let S₂ : Finset (Fin (2 ^ 2)) := {⟨3, by decide⟩}
    let ψ := evalCircuitState (2 + 1) []
    setHammingDist 2 S₁ S₂ = 2 ∧
    zBasisMass 2 1 ψ S₁ = 1 ∧
    zBasisMass 2 1 ψ S₂ = 0 ∧
    zBasisMass 2 1 ψ S₁ * zBasisMass 2 1 ψ S₂ ≤ Real.exp (-(1 : ℝ) * (2 : ℝ) ^ 2 / ((2 : ℝ) * 4 ^ 0)) := by
  dsimp only
  have h1 : zBasisMass 2 1 (evalCircuitState (2 + 1) []) {⟨0, by decide⟩} = 1 := by
    simp [zBasisMass, zBasisProb, ancSlice, joinIdx, evalCircuitState, basisZeroState]
    decide
  have h2 : zBasisMass 2 1 (evalCircuitState (2 + 1) []) {⟨3, by decide⟩} = 0 := by
    simp [zBasisMass, zBasisProb, ancSlice, joinIdx, evalCircuitState, basisZeroState]
  refine ⟨by decide, h1, h2, ?_⟩
  rw [h1, h2, mul_zero]
  exact le_of_lt (Real.exp_pos _)
