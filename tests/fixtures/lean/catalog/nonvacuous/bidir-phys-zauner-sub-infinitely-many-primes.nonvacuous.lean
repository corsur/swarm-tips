-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Complex.Basic
import Mathlib.Data.Nat.Prime.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.BigOperators.Fin
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.Ring
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Positivity

private def complexInner {d : ℕ} (u v : Fin d → ℂ) : ℂ :=
  Finset.sum Finset.univ (fun k : Fin d => starRingEnd ℂ (u k) * v k)

private def complexNormSq {d : ℕ} (u : Fin d → ℂ) : ℝ :=
  Finset.sum Finset.univ (fun k : Fin d => Complex.normSq (u k))

private def IsSicPovm (d : ℕ) (ψ : Fin (d * d) → Fin d → ℂ) : Prop :=
  (∀ i : Fin (d * d), complexNormSq (ψ i) = 1) ∧
  (∀ i j : Fin (d * d), i ≠ j →
    Complex.normSq (complexInner (ψ i) (ψ j)) = 1 / ((d : ℝ) + 1))

private def statementProp : Prop :=
  ∀ (N : ℕ), ∃ (p : ℕ), N ≤ p ∧ Nat.Prime p ∧
    ∃ (ψ : Fin (p * p) → Fin p → ℂ), IsSicPovm p ψ

/-- Exact tetrahedral SIC-POVM in `ℂ^2` (`p = 2` prime). -/
private noncomputable def sic2 : Fin (2 * 2) → Fin 2 → ℂ
  | ⟨0, _⟩, ⟨0, _⟩ => ⟨1, 0⟩
  | ⟨0, _⟩, ⟨1, _⟩ => ⟨0, 0⟩
  | ⟨1, _⟩, ⟨0, _⟩ => ⟨1 / Real.sqrt 3, 0⟩
  | ⟨1, _⟩, ⟨1, _⟩ => ⟨Real.sqrt 2 / Real.sqrt 3, 0⟩
  | ⟨2, _⟩, ⟨0, _⟩ => ⟨1 / Real.sqrt 3, 0⟩
  | ⟨2, _⟩, ⟨1, _⟩ => ⟨-(Real.sqrt 2 / (2 * Real.sqrt 3)), Real.sqrt 2 / 2⟩
  | ⟨3, _⟩, ⟨0, _⟩ => ⟨1 / Real.sqrt 3, 0⟩
  | ⟨3, _⟩, ⟨1, _⟩ => ⟨-(Real.sqrt 2 / (2 * Real.sqrt 3)), -(Real.sqrt 2 / 2)⟩

/-- Four identical unit vectors `(1, 0) ∈ ℂ^2` (satisfies unit norm, fails `1/3` overlap). -/
private def constE0 : Fin (2 * 2) → Fin 2 → ℂ
  | _, ⟨0, _⟩ => ⟨1, 0⟩
  | _, ⟨1, _⟩ => ⟨0, 0⟩

private lemma sic2_valid : IsSicPovm 2 sic2 := by
  have hs2 : Real.sqrt 2 ^ 2 = 2 := Real.sq_sqrt (by norm_num)
  have hs2_4 : Real.sqrt 2 ^ 4 = 4 := by
    have : Real.sqrt 2 ^ 4 = (Real.sqrt 2 ^ 2) ^ 2 := by ring
    rw [this, hs2]; norm_num
  have hs3 : Real.sqrt 3 ^ 2 = 3 := Real.sq_sqrt (by norm_num)
  have hs3_4 : Real.sqrt 3 ^ 4 = 9 := by
    have : Real.sqrt 3 ^ 4 = (Real.sqrt 3 ^ 2) ^ 2 := by ring
    rw [this, hs3]; norm_num
  have hs3_ne : Real.sqrt 3 ≠ 0 := by positivity
  constructor
  · intro i
    fin_cases i <;>
    · simp only [complexNormSq, Fin.sum_univ_two, sic2, Complex.normSq_mk]
      field_simp [hs3_ne]
      ring_nf
      try simp only [hs2, hs3]
      try norm_num
  · intro i j hij
    fin_cases i <;> fin_cases j
    all_goals first
      | exact absurd rfl hij
      | (simp only [complexInner, Fin.sum_univ_two, sic2, Complex.normSq_apply,
            Complex.add_re, Complex.add_im, Complex.mul_re, Complex.mul_im,
            Complex.conj_re, Complex.conj_im];
         push_cast;
         field_simp [hs3_ne];
         ring_nf;
         try simp only [hs2, hs2_4, hs3, hs3_4];
         try norm_num)

/-- Machine-checked non-vacuity and negative witnesses for
    `bidir-phys-zauner-sub-infinitely-many-primes.lean`:
    (1) Proves the `N ≤ 2` base case of `statementProp` via prime `p = 2` and the exact `ℂ^2`
        tetrahedral SIC-POVM;
    (2) Proves the zero family fails unit normalization (`¬ IsSicPovm 2 (fun _ _ => 0)`);
    (3) Proves four identical unit vectors `(1, 0)` satisfy unit norm yet fail the `1/3` overlap;
    (4) Certifies primality filtering excludes composite dimensions (`¬ Nat.Prime 4`). -/
theorem nonvacuous_zauner_sub_infinitely_many_primes :
    (∀ N : ℕ, N ≤ 2 → ∃ p : ℕ, N ≤ p ∧ Nat.Prime p ∧
      ∃ ψ : Fin (p * p) → Fin p → ℂ, IsSicPovm p ψ) ∧
    (¬ IsSicPovm 2 (fun _ _ => 0)) ∧
    ((∀ i : Fin (2 * 2), complexNormSq (constE0 i) = 1) ∧ ¬ IsSicPovm 2 constE0) ∧
    (¬ Nat.Prime 4) := by
  refine ⟨?_, ?_, ⟨?_, ?_⟩, by decide⟩
  · intro N hN
    exact ⟨2, hN, Nat.prime_two, sic2, sic2_valid⟩
  · intro hZero
    have h0 := hZero.1 0
    simp only [complexNormSq, Fin.sum_univ_two, Complex.normSq_zero, add_zero] at h0
    norm_num at h0
  · intro i
    simp only [complexNormSq, Fin.sum_univ_two, constE0, Complex.normSq_mk]
    norm_num
  · intro hConst
    have h01 := hConst.2 0 1 (by decide)
    simp only [complexInner, Fin.sum_univ_two, constE0, Complex.normSq_apply,
      Complex.add_re, Complex.add_im, Complex.mul_re, Complex.mul_im,
      Complex.conj_re, Complex.conj_im] at h01
    norm_num at h01

/-- Check #4 triviality probe: neither `statementProp` nor `¬ statementProp` closes by `simp`. -/
theorem check4_nontrivial : True := by
  fail_if_success (have _ : statementProp := by simp)
  fail_if_success (have _ : ¬ statementProp := by simp)
  trivial
