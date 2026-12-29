-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

private def hamFamilySuperV2 : Fin 1 → Matrix (Fin (2 ^ 2)) (Fin (2 ^ 2)) ℂ :=
  fun _ => zCheckProj 2 {0}

/-- Machine-checked non-vacuity witness for `open-qpcp-superlog-depth-nlts-v2.lean`:
    exhibits a frustration-free `(1, 1)`-bounded-degree projector Hamiltonian on `n = 2` qubits
    with zero ancilla-extended energy (`a = 1`, `circ = []`) and positive `(log 2)²`. -/
theorem nonvacuous_qpcp_superlog_depth_nlts_v2 :
    IsFrustrationFree (2 ^ 2) 1 hamFamilySuperV2 ∧
    IsBoundedDegreeLocal 2 1 1 1 hamFamilySuperV2 ∧
    0 < (Real.log (2 : ℝ)) ^ 2 ∧
    (ancillaQuadForm 2 1 (localProjectorHam (2 ^ 2) 1 hamFamilySuperV2)
      (evalCircuitState (2 + 1) [])).re = 0 := by
  have hmul_zero : Matrix.mulVec (zCheckProj 2 {0}) (basisZeroState 2) = 0 := by
    funext x
    simp only [Matrix.mulVec, dotProduct, Pi.zero_apply]
    refine Finset.sum_eq_zero fun y _ => ?_
    fin_cases x <;> fin_cases y <;> simp [zCheckProj, basisZeroState, checkParity, qubitBit]
  refine ⟨⟨?_, ?_⟩, ?_, ?_, ?_⟩
  · intro i; fin_cases i
    constructor
    · ext x y
      fin_cases x <;> fin_cases y <;>
        simp [hamFamilySuperV2, zCheckProj, Matrix.conjTranspose_apply, checkParity, qubitBit]
    · ext x y
      simp only [hamFamilySuperV2, Matrix.mul_apply]
      rw [Finset.sum_eq_single x]
      · fin_cases x <;> fin_cases y <;> simp [zCheckProj, checkParity, qubitBit]
      · intro b _ hbx; simp [zCheckProj, Ne.symm hbx]
      · intro hx; exact absurd (Finset.mem_univ x) hx
  · refine ⟨basisZeroState 2, ?_, fun i => by fin_cases i; exact hmul_zero⟩
    intro h0; have hz := congrFun h0 ⟨0, by decide⟩; simp [basisZeroState] at hz
  · refine ⟨fun _ => ({0} : Finset (Fin 2)), ?_, fun j => by fin_cases j <;> decide⟩
    intro i; fin_cases i
    refine ⟨by decide, by decide, ?_, ?_⟩
    · intro x y ⟨j, _, hne⟩
      have hxy : x ≠ y := fun h => hne (by subst h; rfl)
      simp [hamFamilySuperV2, zCheckProj, hxy]
    · intro x y x' y' hS hSc
      have h0 := hS 0 (by simp); have h1 := hSc 1 (by simp)
      have hbitEq : ∀ a b : Fin (2 ^ 2),
          a = b ↔ qubitBit 2 a 0 = qubitBit 2 b 0 ∧ qubitBit 2 a 1 = qubitBit 2 b 1 := by
        intro a b; fin_cases a <;> fin_cases b <;> decide
      have hxy_iff : x = y ↔ x' = y' := by
        rw [hbitEq x y, hbitEq x' y']
        exact ⟨fun ⟨hb0, _⟩ => ⟨h0.1.symm.trans (hb0.trans h0.2), h1.2⟩,
               fun ⟨hb0, _⟩ => ⟨h0.1.trans (hb0.trans h0.2.symm), h1.1⟩⟩
      simp only [hamFamilySuperV2, zCheckProj, checkParity, Finset.sum_singleton, hxy_iff, h0.1]
  · have hlog2 : 0 < Real.log (2 : ℝ) := Real.log_pos (by norm_num)
    positivity
  · have hham : localProjectorHam (2 ^ 2) 1 hamFamilySuperV2 = zCheckProj 2 {0} := by
      simp [localProjectorHam, hamFamilySuperV2]
    rw [hham]
    have heval : evalCircuitState (2 + 1) [] = basisZeroState (2 + 1) := rfl
    rw [heval]
    unfold ancillaQuadForm matQuadForm
    rw [Complex.re_sum]
    refine Finset.sum_eq_zero fun t _ => ?_
    rw [Complex.re_sum]
    refine Finset.sum_eq_zero fun x _ => ?_
    fin_cases t <;> fin_cases x <;>
      simp [ancSlice, joinIdx, basisZeroState, Matrix.mulVec, dotProduct, Fin.sum_univ_four,
        zCheckProj, checkParity, qubitBit]
