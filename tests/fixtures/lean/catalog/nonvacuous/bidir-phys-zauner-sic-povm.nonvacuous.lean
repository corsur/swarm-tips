-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Complex.Basic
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

/-- Exact tetrahedral SIC-POVM in `ℂ^2`:
    - `ψ_0 = (1, 0)`
    - `ψ_1 = (1/√3, √(2/3))`
    - `ψ_2 = (1/√3, √(2/3) · (-1/2 + (√3/2)i))`
    - `ψ_3 = (1/√3, √(2/3) · (-1/2 - (√3/2)i))` -/
private noncomputable def sic2 : Fin (2 * 2) → Fin 2 → ℂ
  | ⟨0, _⟩, ⟨0, _⟩ => ⟨1, 0⟩
  | ⟨0, _⟩, ⟨1, _⟩ => ⟨0, 0⟩
  | ⟨1, _⟩, ⟨0, _⟩ => ⟨1 / Real.sqrt 3, 0⟩
  | ⟨1, _⟩, ⟨1, _⟩ => ⟨Real.sqrt 2 / Real.sqrt 3, 0⟩
  | ⟨2, _⟩, ⟨0, _⟩ => ⟨1 / Real.sqrt 3, 0⟩
  | ⟨2, _⟩, ⟨1, _⟩ => ⟨-(Real.sqrt 2 / (2 * Real.sqrt 3)), Real.sqrt 2 / 2⟩
  | ⟨3, _⟩, ⟨0, _⟩ => ⟨1 / Real.sqrt 3, 0⟩
  | ⟨3, _⟩, ⟨1, _⟩ => ⟨-(Real.sqrt 2 / (2 * Real.sqrt 3)), -(Real.sqrt 2 / 2)⟩

/-- Machine-checked non-vacuity witness for `bidir-phys-zauner-sic-povm.lean`:
    constructs the exact tetrahedral SIC-POVM in `ℂ^2` (`d = 2`), verifying unit norms
    and exact pairwise transition probabilities `|⟨ψ_i, ψ_j⟩|² = 1/3`. -/
theorem nonvacuous_zauner_sic_povm_d2 : IsSicPovm 2 sic2 := by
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
