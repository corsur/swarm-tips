-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Real.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Data.Set.Finite.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.BigOperators.Fin
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.Ring
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Positivity

private def distSq2 (p q : Fin 2 → ℝ) : ℝ :=
  (p 0 - q 0) ^ 2 + (p 1 - q 1) ^ 2

private def IsNormalizedPlanarCC6 (m : Fin 6 → ℝ) (x : Fin 6 → Fin 2 → ℝ) : Prop :=
  (∀ i j : Fin 6, i ≠ j → distSq2 (x i) (x j) ≠ 0) ∧
  (∀ c : Fin 2, Finset.sum Finset.univ (fun i : Fin 6 => m i * x i c) = 0) ∧
  (Finset.sum Finset.univ (fun i : Fin 6 => m i * (x i 0 ^ 2 + x i 1 ^ 2)) = 1) ∧
  (x 1 1 - x 0 1 = 0 ∧ 0 < x 1 0 - x 0 0) ∧
  (∃ lam : ℝ, 0 < lam ∧
    ∀ (i : Fin 6) (c : Fin 2),
      -lam * x i c =
        Finset.sum (Finset.univ.erase i)
          (fun j : Fin 6 => m j * (x j c - x i c) / (Real.sqrt (distSq2 (x i) (x j)) ^ 3)))

private def massFourPlusTwo (μ₁ μ₂ : ℝ) (i : Fin 6) : ℝ :=
  if i.val = 4 then μ₁ else if i.val = 5 then μ₂ else 1

private def statementProp : Prop :=
  ∀ (μ₁ μ₂ : ℝ), 0 < μ₁ → 0 < μ₂ →
    Set.Finite {x : Fin 6 → Fin 2 → ℝ | IsNormalizedPlanarCC6 (massFourPlusTwo μ₁ μ₂) x}

/-- Normalized regular hexagon of `6` equal unit masses (`R = 1/√6`, `x 1 - x 0 = (R, 0)`). -/
private noncomputable def hexPos : Fin 6 → Fin 2 → ℝ
  | ⟨0, _⟩, ⟨0, _⟩ => -(1 / (2 * Real.sqrt 6))
  | ⟨0, _⟩, ⟨1, _⟩ => -(Real.sqrt 3 / (2 * Real.sqrt 6))
  | ⟨1, _⟩, ⟨0, _⟩ => 1 / (2 * Real.sqrt 6)
  | ⟨1, _⟩, ⟨1, _⟩ => -(Real.sqrt 3 / (2 * Real.sqrt 6))
  | ⟨2, _⟩, ⟨0, _⟩ => 1 / Real.sqrt 6
  | ⟨2, _⟩, ⟨1, _⟩ => 0
  | ⟨3, _⟩, ⟨0, _⟩ => 1 / (2 * Real.sqrt 6)
  | ⟨3, _⟩, ⟨1, _⟩ => Real.sqrt 3 / (2 * Real.sqrt 6)
  | ⟨4, _⟩, ⟨0, _⟩ => -(1 / (2 * Real.sqrt 6))
  | ⟨4, _⟩, ⟨1, _⟩ => Real.sqrt 3 / (2 * Real.sqrt 6)
  | ⟨5, _⟩, ⟨0, _⟩ => -(1 / Real.sqrt 6)
  | ⟨5, _⟩, ⟨1, _⟩ => 0

private lemma sqrt_div_6 : Real.sqrt (1 / 6 : ℝ) = 1 / Real.sqrt 6 := by
  rw [Real.sqrt_div (by norm_num), Real.sqrt_one]

private lemma sqrt_div_2 : Real.sqrt (1 / 2 : ℝ) = Real.sqrt 3 / Real.sqrt 6 := by
  have h1 : (1 / 2 : ℝ) = 3 / 6 := by norm_num
  rw [h1, Real.sqrt_div (by norm_num)]

private lemma sqrt_2_3 : Real.sqrt (2 / 3 : ℝ) = 2 / Real.sqrt 6 := by
  have h1 : (2 / 3 : ℝ) = 4 / 6 := by norm_num
  rw [h1, Real.sqrt_div (by norm_num)]
  have h4 : Real.sqrt 4 = 2 := by
    rw [show (4 : ℝ) = 2 ^ 2 by norm_num, Real.sqrt_sq (by norm_num)]
  rw [h4]

private def hexDistStep (i j : Fin 6) : ℕ :=
  let d := (j.val + 6 - i.val) % 6
  if d ≤ 3 then d else 6 - d

private lemma hex_distSq_eq (i j : Fin 6) :
    distSq2 (hexPos i) (hexPos j) =
      match hexDistStep i j with
      | 0 => 0
      | 1 => 1 / 6
      | 2 => 1 / 2
      | _ => 2 / 3 := by
  have hs3 : Real.sqrt 3 ^ 2 = 3 := Real.sq_sqrt (by norm_num)
  have hs6 : Real.sqrt 6 ^ 2 = 6 := Real.sq_sqrt (by norm_num)
  have hs6_ne : Real.sqrt 6 ≠ 0 := by positivity
  fin_cases i <;> fin_cases j <;>
  · simp only [distSq2, hexPos]
    norm_num [hexDistStep]
    try (field_simp [hs6_ne]; nlinarith [hs3, hs6])

private lemma hex_sqrt_dist (i j : Fin 6) :
    Real.sqrt (distSq2 (hexPos i) (hexPos j)) =
      match hexDistStep i j with
      | 0 => 0
      | 1 => 1 / Real.sqrt 6
      | 2 => Real.sqrt 3 / Real.sqrt 6
      | _ => 2 / Real.sqrt 6 := by
  rw [hex_distSq_eq]
  cases hexDistStep i j with
  | zero => exact Real.sqrt_zero
  | succ n =>
    cases n with
    | zero => exact sqrt_div_6
    | succ m =>
      cases m with
      | zero => exact sqrt_div_2
      | succ _ => exact sqrt_2_3

/-- Machine-checked non-vacuity and two-parameter mass-sensitivity witness for
    `bidir-phys-smale-6th-sub-four-equal-plus-two.lean`:
    (1) At `(μ₁, μ₂) = (1, 1)`, `massFourPlusTwo 1 1 = (1,1,1,1,1,1)` admits the regular hexagon
        `hexPos` as a normalized planar central configuration (solution set nonempty);
    (2) At `(μ₁, μ₂) = (2, 1)`, `hexPos` FAILS `IsNormalizedPlanarCC6 (massFourPlusTwo 2 1) hexPos`
        because perturbing `μ₁` shifts the center of mass to `x_cm = -1/(2√6) ≠ 0`;
    (3) At `(μ₁, μ₂) = (1, 2)`, `hexPos` FAILS `IsNormalizedPlanarCC6 (massFourPlusTwo 1 2) hexPos`
        because perturbing `μ₂` shifts the center of mass to `x_cm = -1/√6 ≠ 0`. -/
theorem nonvacuous_smale_6th_sub_four_equal_plus_two :
    IsNormalizedPlanarCC6 (massFourPlusTwo 1 1) hexPos ∧
    ¬ IsNormalizedPlanarCC6 (massFourPlusTwo 2 1) hexPos ∧
    ¬ IsNormalizedPlanarCC6 (massFourPlusTwo 1 2) hexPos := by
  refine ⟨?_, ?_, ?_⟩
  · have hm1 : massFourPlusTwo 1 1 = fun _ => 1 := by
      funext i
      unfold massFourPlusTwo
      split_ifs <;> rfl
    rw [hm1]
    have hs3 : Real.sqrt 3 ^ 2 = 3 := Real.sq_sqrt (by norm_num)
    have hs6 : Real.sqrt 6 ^ 2 = 6 := Real.sq_sqrt (by norm_num)
    have hs3_3 : Real.sqrt 3 ^ 3 = 3 * Real.sqrt 3 := by
      calc Real.sqrt 3 ^ 3 = Real.sqrt 3 ^ 2 * Real.sqrt 3 := by ring
        _ = 3 * Real.sqrt 3 := by rw [hs3]
    have hs3_4 : Real.sqrt 3 ^ 4 = 9 := by
      calc Real.sqrt 3 ^ 4 = (Real.sqrt 3 ^ 2) ^ 2 := by ring
        _ = 9 := by rw [hs3]; norm_num
    have hs3_ne : Real.sqrt 3 ≠ 0 := by positivity
    have hs6_ne : Real.sqrt 6 ≠ 0 := by positivity
    refine ⟨?_, ?_, ?_, ?_, ?_⟩
    · intro i j hij
      rw [hex_distSq_eq]
      fin_cases i <;> fin_cases j
      all_goals first
        | exact absurd rfl hij
        | (norm_num [hexDistStep])
    · intro c
      fin_cases c <;>
      · simp only [Fin.sum_univ_six, hexPos]
        ring
    · simp only [Fin.sum_univ_six, hexPos]
      field_simp [hs6_ne]
      nlinarith [hs3, hs6]
    · constructor
      · simp only [hexPos]; ring
      · simp only [hexPos]
        have hsum : 1 / (2 * Real.sqrt 6) - -(1 / (2 * Real.sqrt 6)) = 1 / Real.sqrt 6 := by
          field_simp [hs6_ne]; ring
        rw [hsum]
        positivity
    · refine ⟨6 * Real.sqrt 6 * (5 / 4 + Real.sqrt 3 / 3), by positivity, ?_⟩
      intro i c
      have hsum_erase :
          ∀ f : Fin 6 → ℝ, ∀ k : Fin 6,
            Finset.sum (Finset.univ.erase k) f = Finset.sum Finset.univ f - f k := by
        intro f k
        exact Finset.sum_erase_eq_sub (Finset.mem_univ k)
      rw [hsum_erase]
      simp only [hex_sqrt_dist]
      fin_cases i <;> fin_cases c <;>
      · simp only [Fin.sum_univ_six, hexPos, one_mul, sub_self, zero_div, sub_zero, add_zero, zero_add]
        norm_num [hexDistStep]
        try simp only [div_pow]
        field_simp [hs3_ne, hs6_ne]
        try ring_nf
        try simp only [hs3_3, hs3_4, hs6]
        try ring
  · intro hCC
    have hcm0 := hCC.2.1 0
    have hval :
        Finset.sum Finset.univ (fun i : Fin 6 => massFourPlusTwo 2 1 i * hexPos i 0) =
          -(1 / (2 * Real.sqrt 6)) := by
      simp only [Fin.sum_univ_six, massFourPlusTwo, hexPos]
      norm_num
      ring
    rw [hval] at hcm0
    have hpos : (0 : ℝ) < 1 / (2 * Real.sqrt 6) := by positivity
    linarith
  · intro hCC
    have hcm0 := hCC.2.1 0
    have hval :
        Finset.sum Finset.univ (fun i : Fin 6 => massFourPlusTwo 1 2 i * hexPos i 0) =
          -(1 / Real.sqrt 6) := by
      simp only [Fin.sum_univ_six, massFourPlusTwo, hexPos]
      norm_num
      ring
    rw [hval] at hcm0
    have hpos : (0 : ℝ) < 1 / Real.sqrt 6 := by positivity
    linarith

/-- Check #4 triviality probe: neither `statementProp` nor `¬ statementProp` closes by `simp`. -/
theorem check4_nontrivial : True := by
  fail_if_success (have _ : statementProp := by simp)
  fail_if_success (have _ : ¬ statementProp := by simp)
  trivial
