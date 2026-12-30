-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Zauner.Defs.V1
import Mathlib.Algebra.BigOperators.Fin
import Mathlib.Analysis.SpecialFunctions.Trigonometric.Basic
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Ring
import Mathlib.Tactic.LinearCombination

private noncomputable def s3c : ℂ := ((1 / Real.sqrt 3 : ℝ) : ℂ)

private noncomputable def afk2 (p q : Fin 2) : ℂ :=
  match p.val, q.val with
  | 0, 0 => 1
  | 1, 1 => Complex.I * s3c
  | _, _ => s3c

private lemma omegaD2_eq : omegaD 2 = -1 := by
  unfold omegaD
  simp only [Nat.cast_ofNat]
  have h : 2 * Real.pi * Complex.I / (2 : ℂ) = Real.pi * Complex.I := by ring
  rw [h, Complex.exp_pi_mul_I]

private lemma s3c_sq : s3c * s3c = (1 / 3 : ℂ) := by
  have h3 : Real.sqrt 3 * Real.sqrt 3 = 3 := Real.mul_self_sqrt (by norm_num)
  have hr : (1 / Real.sqrt 3 : ℝ) * (1 / Real.sqrt 3 : ℝ) = (1 / 3 : ℝ) := by
    field_simp; linarith
  have hc := congrArg (fun x : ℝ => (x : ℂ)) hr
  simpa [s3c] using hc

/-- Machine-checked non-vacuity witness for `open-zauner-afk-overlap-phases.lean`:
    the `d = 2` tetrahedral overlap-phase matrix `[[1, 1/√3], [1/√3, i/√3]]` satisfies all four
    Appleby–Flammia–Kopp (2025) axioms `IsAFKOverlapMatrix 2`. -/
theorem nonvacuous_open_zauner_afk_overlap_phases :
    ∃ (c : Fin 2 → Fin 2 → ℂ), IsAFKOverlapMatrix 2 c := by
  have hI2 : Complex.I * Complex.I = -1 := Complex.I_mul_I
  refine ⟨afk2, ?_, ?_, ?_, ?_⟩
  · intro _
    rfl
  · intro p q hpq
    have hns3 : Complex.normSq s3c = 1 / (((2 : ℕ) : ℝ) + 1) := by
      unfold s3c
      rw [Complex.normSq_ofReal]
      have h3 : Real.sqrt 3 * Real.sqrt 3 = 3 := Real.mul_self_sqrt (by norm_num)
      norm_num
      field_simp; linarith
    fin_cases p <;> fin_cases q
    · exact False.elim (by simp at hpq)
    · exact hns3
    · exact hns3
    · change Complex.normSq (Complex.I * s3c) = 1 / (((2 : ℕ) : ℝ) + 1)
      rw [map_mul, Complex.normSq_I, one_mul]
      exact hns3
  · intro p q
    have hconj : starRingEnd ℂ s3c = s3c := Complex.conj_ofReal _
    fin_cases p <;> fin_cases q <;>
      simp [afk2, finNeg, omegaD2_eq, hconj]
  · intro r s
    fin_cases r <;> fin_cases s
    · simp only [Fin.sum_univ_two, afk2, finSub, omegaD2_eq,
        Fin.val_zero, Fin.val_one, Nat.cast_ofNat]
      norm_num
      linear_combination -(3 / 2 : ℂ) * s3c_sq + (1 / 2 : ℂ) * s3c * s3c * hI2
    · simp only [Fin.sum_univ_two, afk2, finSub, omegaD2_eq,
        Fin.val_zero, Fin.val_one, Nat.cast_ofNat]
      norm_num
      ring
    · simp only [Fin.sum_univ_two, afk2, finSub, omegaD2_eq,
        Fin.val_zero, Fin.val_one, Nat.cast_ofNat]
      norm_num
      ring
    · simp only [Fin.sum_univ_two, afk2, finSub, omegaD2_eq,
        Fin.val_zero, Fin.val_one, Nat.cast_ofNat]
      norm_num
      ring
