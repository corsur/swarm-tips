-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

/-- Machine-checked non-vacuity witness for `chain-qpcp-q2-fourier-cluster-uncertainty.lean`:
    verifies the exact Donoho–Stark / ABN uncertainty bound on `n = 1, a = 0`, `ψ = |0⟩`,
    `A = {0}`, `B = {0}` where `p_Z(A) = 1`, `p_X(B) = 1/2`, and `3/2 ≤ 1 + √(1/2)`. -/
theorem nonvacuous_qpcp_q2_fourier_cluster_uncertainty :
    let ψ := basisZeroState (1 + 0)
    let A : Finset (Fin (2 ^ 1)) := {⟨0, by decide⟩}
    let B : Finset (Fin (2 ^ 1)) := {⟨0, by decide⟩}
    Finset.sum Finset.univ (fun x : Fin (2 ^ (1 + 0)) => Complex.normSq (ψ x)) = 1 ∧
    zBasisMass 1 0 ψ A = 1 ∧
    xBasisMass 1 0 ψ B = 1 / 2 ∧
    zBasisMass 1 0 ψ A + xBasisMass 1 0 ψ B ≤
      1 + Real.sqrt (((A.card * B.card : ℕ) : ℝ) / ((2 : ℝ) ^ 1)) := by
  dsimp only
  have hnorm : Finset.sum Finset.univ (fun x : Fin (2 ^ (1 + 0)) =>
      Complex.normSq (basisZeroState (1 + 0) x)) = 1 := by
    simp [Fin.sum_univ_two, basisZeroState]
  have hZ : zBasisMass 1 0 (basisZeroState (1 + 0)) {⟨0, by decide⟩} = 1 := by
    simp [zBasisMass, zBasisProb, ancSlice, joinIdx, basisZeroState]
  have hX : xBasisMass 1 0 (basisZeroState (1 + 0)) {⟨0, by decide⟩} = 1 / 2 := by
    simp only [xBasisMass, xBasisProb, Finset.sum_singleton, Finset.univ_unique,
      Fin.default_eq_zero, walshHadamardVec, Matrix.mulVec, dotProduct, Fin.sum_univ_two,
      ancSlice, joinIdx, basisZeroState, walshHadamardMat, bitInnerProd, qubitBit]
    norm_num [Complex.normSq_inv, Complex.normSq_ofReal]
  refine ⟨hnorm, hZ, hX, ?_⟩
  rw [hZ, hX]
  simp only [Finset.card_singleton, mul_one, Nat.cast_one, pow_one]
  have hsq : (1 / 2 : ℝ) ≤ Real.sqrt (1 / 2 : ℝ) := by
    have hle : (1 / 2 : ℝ) ^ 2 ≤ (1 / 2 : ℝ) := by norm_num
    calc
      (1 / 2 : ℝ) = Real.sqrt ((1 / 2 : ℝ) ^ 2) := (Real.sqrt_sq (by norm_num)).symm
      _ ≤ Real.sqrt (1 / 2 : ℝ) := Real.sqrt_le_sqrt hle
  linarith
