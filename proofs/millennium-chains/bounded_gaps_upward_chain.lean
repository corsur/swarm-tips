-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Nat.Prime.Basic
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fin.VecNotation
import Mathlib.Data.Finset.Card
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Ring
import SwarmProofs.Chains.BoundedGaps.Defs.V1

/-!
# Master Reduction Verification: Bounded Prime Gaps via Maynard–Tao / Polymath8b

Zero-`sorry` Lean 4 kernel verification for Track 4:
1. `admissible_5tuple_0_2_6_8_12`: live Day-1 calibration proof that `![0, 2, 6, 8, 12]` is an
   admissible 5-tuple of exact diameter `12`.
2. `eh_implies_bv`: Elliott–Halberstam (`HasLevelOfDistribution 1`) implies Bombieri–Vinogradov
   (`HasLevelOfDistribution (1 / 2)`).
3. `maynard_upward_master_le_12`: BG-1 + BG-2 (`M_5 > 2`) + BG-3 (`MaynardTaoSieveEngine`) +
   Elliott–Halberstam (`ϑ = 1`) implies `PrimeGapLe 12` (`open-twin-primes-sub-gap-le-12`).
4. `polymath8b_calibration_master_le_246`: Bombieri–Vinogradov (`ϑ = 1/2`) + admissible 50-tuple
   of diameter `≤ 246` + Polymath8b `M_{50}^{[ε]} > 4` + `MaynardTaoSieveEngine` implies
   `PrimeGapLe 246`.
-/

/-- Day-1 calibration witness: `![0, 2, 6, 8, 12]` is an admissible 5-tuple of diameter `12`. -/
theorem admissible_5tuple_0_2_6_8_12 :
    IsAdmissibleTuple (![0, 2, 6, 8, 12] : Fin 5 → ℕ) ∧
    tupleDiam (![0, 2, 6, 8, 12] : Fin 5 → ℕ) = 12 := by
  refine ⟨⟨?_, ?_⟩, by decide⟩
  · intro i j hij
    fin_cases i <;> fin_cases j <;> simp_all
  · intro p hp
    by_cases h2 : p = 2
    · subst h2
      exact ⟨1, by decide, fun i => by fin_cases i <;> decide⟩
    by_cases h3 : p = 3
    · subst h3
      exact ⟨1, by decide, fun i => by fin_cases i <;> decide⟩
    by_cases h5 : p = 5
    · subst h5
      exact ⟨4, by decide, fun i => by fin_cases i <;> decide⟩
    have hp7 : 6 ≤ p := by
      have hp2 := hp.two_le
      have hne4 : p ≠ 4 := fun h => by subst h; exact absurd hp (by decide)
      omega
    let img : Finset ℕ :=
      (Finset.univ : Finset (Fin 5)).image (fun i => (![0, 2, 6, 8, 12] : Fin 5 → ℕ) i % p)
    have hcard : img.card < (Finset.range p).card := by
      have hle : img.card ≤ (Finset.univ : Finset (Fin 5)).card := Finset.card_image_le
      rw [Finset.card_fin] at hle
      rw [Finset.card_range]
      omega
    have hnot : ¬ (Finset.range p ⊆ img) := fun hsub =>
      not_le_of_gt hcard (Finset.card_le_card hsub)
    rw [Finset.not_subset] at hnot
    obtain ⟨r, hr_mem, hr_not⟩ := hnot
    refine ⟨r, Finset.mem_range.mp hr_mem, ?_⟩
    intro i hi
    apply hr_not
    exact Finset.mem_image.mpr ⟨i, Finset.mem_univ i, hi⟩

/-- Monotonicity of `PrimeGapLe`: `H₁ ≤ H₂ → PrimeGapLe H₁ → PrimeGapLe H₂`. -/
lemma primeGapLe_mono {H₁ H₂ : ℕ} (hle : H₁ ≤ H₂) (h : PrimeGapLe H₁) : PrimeGapLe H₂ := by
  intro N
  obtain ⟨p, q, hNp, hp, hq, hpq, hgap⟩ := h N
  exact ⟨p, q, hNp, hp, hq, hpq, le_trans hgap hle⟩

/-- Elliott–Halberstam (`ϑ = 1`) implies Bombieri–Vinogradov (`ϑ = 1 / 2`). -/
theorem eh_implies_bv :
    HasLevelOfDistribution 1 → HasLevelOfDistribution (1 / 2) := by
  intro hEH ε hε A
  obtain ⟨C, hC, hbd⟩ := hEH (ε + 1 / 2) (by linarith) A
  refine ⟨C, hC, fun x hx => ?_⟩
  have heq : (1 : ℝ) - (ε + 1 / 2) = 1 / 2 - ε := by ring
  rw [← heq]
  exact hbd x hx

/-- Upward Master Theorem (`H₁ ≤ 12` under Elliott–Halberstam):
    BG-1 + BG-2 (`M_5 > 2`) + BG-3 (`MaynardTaoSieveEngine`) + Elliott–Halberstam (`ϑ = 1`)
    implies `PrimeGapLe 12`. -/
theorem maynard_upward_master_le_12 :
    (IsAdmissibleTuple (![0, 2, 6, 8, 12] : Fin 5 → ℕ) ∧
      tupleDiam (![0, 2, 6, 8, 12] : Fin 5 → ℕ) = 12) →
    MaynardVariationalBound 4 0 2 →
    MaynardTaoSieveEngine →
    HasLevelOfDistribution 1 →
    PrimeGapLe 12 := by
  intro h5 hM5 hEngine hEH
  have hgap := hEngine 4 (![0, 2, 6, 8, 12] : Fin 5 → ℕ) 1 0 2
    (by decide) (by norm_num) (by norm_num) (by norm_num) (by norm_num) (by norm_num)
    hEH h5.1 hM5
  rw [h5.2] at hgap
  exact hgap

/-- Unconditional Calibration Master Theorem (`H₁ ≤ 246`, Polymath8b):
    Bombieri–Vinogradov (`ϑ = 1 / 2`) + admissible 50-tuple of diameter `≤ 246` +
    Polymath8b `M_{50}^{[ε]} > 4` + `MaynardTaoSieveEngine` implies `PrimeGapLe 246`. -/
theorem polymath8b_calibration_master_le_246 :
    HasLevelOfDistribution (1 / 2) →
    Admissible50Diam246 →
    PolymathM50EpsGt4 →
    MaynardTaoSieveEngine →
    PrimeGapLe 246 := by
  intro hBV h50 hPoly hEngine
  obtain ⟨h, hadm, hdiam⟩ := h50
  obtain ⟨ε, hε0, hε1, hvar⟩ := hPoly
  have hgap := hEngine 49 h (1 / 2) ε 4
    (by decide) (by norm_num) (by norm_num) hε0 (by linarith) (by norm_num)
    hBV hadm hvar
  exact primeGapLe_mono hdiam hgap

/-- Combined Master Blueprint Statement for Track 4. -/
def statementProp : Prop :=
  (IsAdmissibleTuple (![0, 2, 6, 8, 12] : Fin 5 → ℕ) ∧
    tupleDiam (![0, 2, 6, 8, 12] : Fin 5 → ℕ) = 12) ∧
  (HasLevelOfDistribution 1 → HasLevelOfDistribution (1 / 2)) ∧
  ((IsAdmissibleTuple (![0, 2, 6, 8, 12] : Fin 5 → ℕ) ∧
      tupleDiam (![0, 2, 6, 8, 12] : Fin 5 → ℕ) = 12) →
    MaynardVariationalBound 4 0 2 →
    MaynardTaoSieveEngine →
    HasLevelOfDistribution 1 →
    PrimeGapLe 12) ∧
  (HasLevelOfDistribution (1 / 2) →
    Admissible50Diam246 →
    PolymathM50EpsGt4 →
    MaynardTaoSieveEngine →
    PrimeGapLe 246)

theorem proof : statementProp :=
  ⟨admissible_5tuple_0_2_6_8_12,
   eh_implies_bv,
   maynard_upward_master_le_12,
   polymath8b_calibration_master_le_246⟩
