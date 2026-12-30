-- SPDX-License-Identifier: Apache-2.0
import SwarmProofs.Chains.Zauner.Defs.V1
import Mathlib.Algebra.BigOperators.Fin
import Mathlib.Analysis.SpecialFunctions.Trigonometric.Basic
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Ring
import Mathlib.Tactic.LinearCombination

private noncomputable def s2c : ℂ := ((1 / Real.sqrt 2 : ℝ) : ℂ)

private noncomputable def hesseFiducial (k : Fin 3) : ℂ :=
  match k.val with
  | 0 => 0
  | 1 => s2c
  | _ => -s2c

private lemma s2c_conj : starRingEnd ℂ s2c = s2c := Complex.conj_ofReal _

private lemma s2c_sq : s2c * s2c = (1 / 2 : ℂ) := by
  have h2 : Real.sqrt 2 * Real.sqrt 2 = 2 := Real.mul_self_sqrt (by norm_num)
  have hr : (1 / Real.sqrt 2 : ℝ) * (1 / Real.sqrt 2 : ℝ) = (1 / 2 : ℝ) := by
    field_simp; linarith
  have hc := congrArg (fun x : ℝ => (x : ℂ)) hr
  simpa [s2c] using hc

private lemma omegaD3_normSq : Complex.normSq (omegaD 3) = 1 := by
  unfold omegaD
  simp only [Nat.cast_ofNat]
  have h : 2 * Real.pi * Complex.I / (3 : ℂ) = ((2 * Real.pi / 3 : ℝ) : ℂ) * Complex.I := by
    push_cast; ring
  rw [h, Complex.normSq_eq_norm_sq, Complex.norm_exp_ofReal_mul_I, one_pow]

private lemma omegaD3_cube : (omegaD 3) ^ 3 = 1 := by
  unfold omegaD
  rw [← Complex.exp_nat_mul]
  simp only [Nat.cast_ofNat]
  have h : (3 : ℂ) * (2 * Real.pi * Complex.I / (3 : ℂ)) = 2 * Real.pi * Complex.I := by
    ring
  rw [h, Complex.exp_two_pi_mul_I]

private lemma omegaD3_ne_one : omegaD 3 ≠ 1 := by
  intro h
  have hre := congrArg Complex.re h
  unfold omegaD at hre
  simp only [Nat.cast_ofNat] at hre
  have heq : 2 * Real.pi * Complex.I / (3 : ℂ) = ((2 * Real.pi / 3 : ℝ) : ℂ) * Complex.I := by
    push_cast; ring
  rw [heq, Complex.exp_ofReal_mul_I_re] at hre
  have hcos : Real.cos (2 * Real.pi / 3) = -(1 / 2 : ℝ) := by
    have hsplit : 2 * Real.pi / 3 = Real.pi - Real.pi / 3 := by ring
    rw [hsplit, Real.cos_pi_sub, Real.cos_pi_div_three]
  rw [hcos, Complex.one_re] at hre
  norm_num at hre

private lemma omegaD3_add_sq : omegaD 3 + (omegaD 3) ^ 2 = -1 := by
  have hfac : (omegaD 3 - 1) * (1 + omegaD 3 + (omegaD 3) ^ 2) = 0 := by
    linear_combination omegaD3_cube
  have hzero : 1 + omegaD 3 + (omegaD 3) ^ 2 = 0 :=
    (mul_eq_zero.mp hfac).resolve_left (sub_ne_zero.mpr omegaD3_ne_one)
  linear_combination hzero

/-- Machine-checked non-vacuity witness for `open-zauner-wh-fiducial.lean`:
    the Hesse fiducial vector `v = (0, 1/√2, -1/√2) ∈ ℂ³` satisfies `IsWHFiducial 3 v`
    in full (unit norm and all 8 non-identity Weyl–Heisenberg overlaps `|⟨v, D_{p,q} v⟩|² = 1/4`). -/
theorem nonvacuous_open_zauner_wh_fiducial :
    ∃ (v : Fin 3 → ℂ), IsWHFiducial 3 v := by
  refine ⟨hesseFiducial, ?_, ?_⟩
  · unfold complexNormSq hesseFiducial s2c
    rw [Fin.sum_univ_three]
    simp only [Fin.val_zero, Fin.val_one, Fin.val_two,
      Complex.normSq_zero, Complex.normSq_neg, Complex.normSq_ofReal, zero_add]
    have h2 : Real.sqrt 2 * Real.sqrt 2 = 2 := Real.mul_self_sqrt (by norm_num)
    field_simp
    linarith
  · intro p q hpq
    have hns_half : Complex.normSq (-(1 / 2 : ℂ)) = 1 / (((3 : ℕ) : ℝ) + 1) := by
      rw [Complex.normSq_neg]
      have hcast : (1 / 2 : ℂ) = ((1 / 2 : ℝ) : ℂ) := by push_cast; rfl
      rw [hcast, Complex.normSq_ofReal]
      norm_num
    have hns_pow : ∀ k : ℕ, Complex.normSq (-(1 / 2 : ℂ) * (omegaD 3) ^ k) = 1 / (((3 : ℕ) : ℝ) + 1) := by
      intro k
      rw [map_mul, map_pow, omegaD3_normSq, one_pow, mul_one, hns_half]
    fin_cases p <;> fin_cases q
    · exact False.elim (by simp at hpq)
    · have hval : complexInner hesseFiducial (whDisplace 3 ⟨0, by decide⟩ ⟨1, by decide⟩ hesseFiducial) =
          -(1 / 2 : ℂ) := by
        unfold complexInner whDisplace hesseFiducial
        rw [Fin.sum_univ_three]
        simp only [Fin.val_zero, Fin.val_one, Fin.val_two, map_zero, zero_mul, zero_add,
          map_neg, s2c_conj]
        linear_combination (omegaD 3 + omegaD 3 ^ 2) * s2c_sq + (1 / 2 : ℂ) * omegaD3_add_sq
      rw [hval, hns_half]
    · have hval : complexInner hesseFiducial (whDisplace 3 ⟨0, by decide⟩ ⟨2, by decide⟩ hesseFiducial) =
          -(1 / 2 : ℂ) := by
        unfold complexInner whDisplace hesseFiducial
        rw [Fin.sum_univ_three]
        simp only [Fin.val_zero, Fin.val_one, Fin.val_two, map_zero, zero_mul, zero_add,
          map_neg, s2c_conj]
        linear_combination (omegaD 3 ^ 2 + omegaD 3 ^ 4) * s2c_sq +
          (1 / 2 : ℂ) * omegaD 3 * omegaD3_cube + (1 / 2 : ℂ) * omegaD3_add_sq
      rw [hval, hns_half]
    · have hval : complexInner hesseFiducial (whDisplace 3 ⟨1, by decide⟩ ⟨0, by decide⟩ hesseFiducial) =
          -(1 / 2 : ℂ) * (omegaD 3) ^ 0 := by
        unfold complexInner whDisplace hesseFiducial
        rw [Fin.sum_univ_three]
        simp only [Fin.val_zero, Fin.val_one, Fin.val_two, map_zero, zero_mul, zero_add,
          map_neg, s2c_conj, mul_zero, add_zero]
        linear_combination -s2c_sq
      rw [hval, hns_pow]
    · have hval : complexInner hesseFiducial (whDisplace 3 ⟨1, by decide⟩ ⟨1, by decide⟩ hesseFiducial) =
          -(1 / 2 : ℂ) * (omegaD 3) ^ 1 := by
        unfold complexInner whDisplace hesseFiducial
        rw [Fin.sum_univ_three]
        simp only [Fin.val_zero, Fin.val_one, Fin.val_two, map_zero, zero_mul, zero_add,
          map_neg, s2c_conj, mul_zero, add_zero]
        linear_combination -(omegaD 3) * s2c_sq
      rw [hval, hns_pow]
    · have hval : complexInner hesseFiducial (whDisplace 3 ⟨1, by decide⟩ ⟨2, by decide⟩ hesseFiducial) =
          -(1 / 2 : ℂ) * (omegaD 3) ^ 2 := by
        unfold complexInner whDisplace hesseFiducial
        rw [Fin.sum_univ_three]
        simp only [Fin.val_zero, Fin.val_one, Fin.val_two, map_zero, zero_mul, zero_add,
          map_neg, s2c_conj, mul_zero, add_zero]
        linear_combination -(omegaD 3 ^ 2) * s2c_sq
      rw [hval, hns_pow]
    · have hval : complexInner hesseFiducial (whDisplace 3 ⟨2, by decide⟩ ⟨0, by decide⟩ hesseFiducial) =
          -(1 / 2 : ℂ) * (omegaD 3) ^ 0 := by
        unfold complexInner whDisplace hesseFiducial
        rw [Fin.sum_univ_three]
        simp only [Fin.val_zero, Fin.val_one, Fin.val_two, map_zero, zero_mul, zero_add,
          map_neg, s2c_conj, mul_zero, add_zero]
        linear_combination -s2c_sq
      rw [hval, hns_pow]
    · have hval : complexInner hesseFiducial (whDisplace 3 ⟨2, by decide⟩ ⟨1, by decide⟩ hesseFiducial) =
          -(1 / 2 : ℂ) * (omegaD 3) ^ 2 := by
        unfold complexInner whDisplace hesseFiducial
        rw [Fin.sum_univ_three]
        simp only [Fin.val_zero, Fin.val_one, Fin.val_two, map_zero, zero_mul, zero_add,
          map_neg, s2c_conj, mul_zero, add_zero]
        linear_combination -(omegaD 3 ^ 2) * s2c_sq
      rw [hval, hns_pow]
    · have hval : complexInner hesseFiducial (whDisplace 3 ⟨2, by decide⟩ ⟨2, by decide⟩ hesseFiducial) =
          -(1 / 2 : ℂ) * (omegaD 3) ^ 4 := by
        unfold complexInner whDisplace hesseFiducial
        rw [Fin.sum_univ_three]
        simp only [Fin.val_zero, Fin.val_one, Fin.val_two, map_zero, zero_mul, zero_add,
          map_neg, s2c_conj, mul_zero, add_zero]
        linear_combination -(omegaD 3 ^ 4) * s2c_sq
      rw [hval, hns_pow]
