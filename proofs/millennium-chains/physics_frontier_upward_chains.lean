-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Finset.Card
import Mathlib.Data.Real.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Analysis.SpecialFunctions.Pow.Real
import Mathlib.Analysis.SpecialFunctions.Complex.Circle
import Mathlib.Analysis.Complex.Norm
import Mathlib.Data.Complex.Basic
import Mathlib.Data.Set.Finite.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.BigOperators.Fin
import Mathlib.Algebra.BigOperators.Ring.Finset
import Mathlib.Algebra.MvPolynomial.Basic
import Mathlib.Algebra.MvPolynomial.CommRing
import Mathlib.Combinatorics.SimpleGraph.Basic
import Mathlib.Data.Matrix.Basic
import Mathlib.Analysis.Matrix.Spectrum
import Mathlib.LinearAlgebra.Matrix.Trace
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.LinearCombination
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Positivity
import Mathlib.Tactic.Ring
import SwarmProofs.Chains.Smale.Defs.V1
import SwarmProofs.Chains.Zauner.Defs.V1
import SwarmProofs.Chains.KochenSpecker.Defs.V1

open scoped Matrix

/-!
# Master Upward Reductions: Physics Frontier Trio (Track 7)

Zero-`sorry` Lean 4 kernel verification connecting all three Track 7 research blueprints to the
live Mainnet physics frontier statements:
1. **Smale's 6th Problem (`N = 6`)** (`SwarmProofs.Chains.Smale.Defs.V1`):
   - `ak_complex_no_singular_implies_smale6 : BoundedComplexAffineVarietyIsFinite → (∀ m, (∀ i, 0 < m i) → NoComplexSingularSeqAK6 m) → Smale6Parent`
2. **Zauner's SIC-POVM Conjecture** (`SwarmProofs.Chains.Zauner.Defs.V1`):
   - `wh_fiducial_implies_sic_povm : ∀ d, 2 ≤ d → (∃ v, IsWHFiducial d v) → (∃ ψ, IsSicPovm d ψ)`
   - `afk_overlap_implies_wh_fiducial : ∀ d, 2 ≤ d → (∃ c, IsAFKOverlapMatrix d c) → (∃ v, IsWHFiducial d v)`
     (proved via `Matrix.IsHermitian.spectral_theorem`)
3. **3D Kochen–Specker Contextuality** (`SwarmProofs.Chains.KochenSpecker.Defs.V1`):
   - `ks3d_minimal_graph_equiv : ∀ N, NoKSSet3DLe N ↔ (∀ n ≤ N, ∀ G : SimpleGraph (Fin n), ¬ IsMinimalEmbeddableKSGraph n G)`
   - `ks3d_sparse_hub_iff : ∀ N, (KS3D_MaxDegLe5 N ∧ KS3D_MaxDegGe6 N) ↔ NoKSSet3DLe N`
-/

-- ============================================================================
-- 1. Smale's 6th Problem: Complexified Albouy–Kaloshin Variety in ℂ^{84}
-- ============================================================================

private lemma noComplexSingularSeq_implies_bounded (m : Fin 6 → ℝ)
    (hNoSing : NoComplexSingularSeqAK6 m) :
    ∃ R : ℝ, ∀ z : Fin 84 → ℂ, IsComplexAKCC6 m z → ∀ k : Fin 84, ‖z k‖ ≤ R := by
  by_contra hunb
  push Not at hunb
  classical
  let seq : ℕ → Fin 84 → ℂ := fun n => Classical.choose (hunb (n : ℝ))
  have hmem : ∀ n : ℕ, IsComplexAKCC6 m (seq n) := fun n => (Classical.choose_spec (hunb (n : ℝ))).1
  have hgt : ∀ n : ℕ, ∃ k : Fin 84, (n : ℝ) < ‖seq n k‖ :=
    fun n => (Classical.choose_spec (hunb (n : ℝ))).2
  apply hNoSing
  refine ⟨seq, hmem, fun R => ?_⟩
  let n : ℕ := Nat.ceil (max R 0)
  rcases hgt n with ⟨k, hk⟩
  have hRn : R ≤ (n : ℝ) := le_trans (le_max_left R 0) (Nat.le_ceil _)
  exact ⟨n, k, lt_of_le_of_lt hRn hk⟩

private noncomputable def akEmbedVec (x : Fin 6 → Fin 2 → ℝ) (t : ℝ) : Fin 84 → ℂ :=
  fun k =>
    if h1 : k.val < 12 then
      ((t * x ⟨k.val / 2, by omega⟩ ⟨k.val % 2, by omega⟩ : ℝ) : ℂ)
    else if h2 : k.val < 48 then
      let idx := k.val - 12
      let i : Fin 6 := ⟨idx / 6, by omega⟩
      let j : Fin 6 := ⟨idx % 6, by omega⟩
      if i = j then 0 else ((t * Real.sqrt (distSq2 (x i) (x j)) : ℝ) : ℂ)
    else
      let idx := k.val - 48
      let i : Fin 6 := ⟨idx / 6, by omega⟩
      let j : Fin 6 := ⟨idx % 6, by omega⟩
      if i = j then 0 else (((t * Real.sqrt (distSq2 (x i) (x j)))⁻¹ : ℝ) : ℂ)

private lemma akEmbedVec_pos (x : Fin 6 → Fin 2 → ℝ) (t : ℝ) (i : Fin 6) (c : Fin 2) :
    akEmbedVec x t (akPosIdx i c) = ((t * x i c : ℝ) : ℂ) := by
  unfold akEmbedVec akPosIdx
  have hlt : 2 * i.val + c.val < 12 := by omega
  simp only [hlt, ↓reduceDIte]
  have hdiv : (2 * i.val + c.val) / 2 = i.val := by omega
  have hmod : (2 * i.val + c.val) % 2 = c.val := by omega
  have hi : (⟨(2 * i.val + c.val) / 2, by omega⟩ : Fin 6) = i := Fin.ext hdiv
  have hc : (⟨(2 * i.val + c.val) % 2, by omega⟩ : Fin 2) = c := Fin.ext hmod
  rw [hi, hc]

private lemma akEmbedVec_dist (x : Fin 6 → Fin 2 → ℝ) (t : ℝ) (i j : Fin 6) :
    akEmbedVec x t (akDistIdx i j) =
      if i = j then 0 else ((t * Real.sqrt (distSq2 (x i) (x j)) : ℝ) : ℂ) := by
  unfold akEmbedVec akDistIdx
  have h1 : ¬ (12 + 6 * i.val + j.val < 12) := by omega
  have h2 : 12 + 6 * i.val + j.val < 48 := by omega
  simp only [h1, h2, ↓reduceDIte]
  have hi : (⟨(12 + 6 * i.val + j.val - 12) / 6, by omega⟩ : Fin 6) = i := by
    ext; change (12 + 6 * i.val + j.val - 12) / 6 = i.val; omega
  have hj : (⟨(12 + 6 * i.val + j.val - 12) % 6, by omega⟩ : Fin 6) = j := by
    ext; change (12 + 6 * i.val + j.val - 12) % 6 = j.val; omega
  rw [hi, hj]

private lemma akEmbedVec_inv (x : Fin 6 → Fin 2 → ℝ) (t : ℝ) (i j : Fin 6) :
    akEmbedVec x t (akInvIdx i j) =
      if i = j then 0 else (((t * Real.sqrt (distSq2 (x i) (x j)))⁻¹ : ℝ) : ℂ) := by
  unfold akEmbedVec akInvIdx
  have h1 : ¬ (48 + 6 * i.val + j.val < 12) := by omega
  have h2 : ¬ (48 + 6 * i.val + j.val < 48) := by omega
  simp only [h1, h2, ↓reduceDIte]
  have hi : (⟨(48 + 6 * i.val + j.val - 48) / 6, by omega⟩ : Fin 6) = i := by
    ext; change (48 + 6 * i.val + j.val - 48) / 6 = i.val; omega
  have hj : (⟨(48 + 6 * i.val + j.val - 48) % 6, by omega⟩ : Fin 6) = j := by
    ext; change (48 + 6 * i.val + j.val - 48) % 6 = j.val; omega
  rw [hi, hj]

private lemma akEmbedVec_mem {m : Fin 6 → ℝ} {x : Fin 6 → Fin 2 → ℝ}
    (hx : IsNormalizedPlanarCC6 m x) {lam : ℝ} (hlam_pos : 0 < lam)
    (hcc : ∀ (i : Fin 6) (c : Fin 2),
      -lam * x i c = Finset.sum (Finset.univ.erase i)
        (fun j : Fin 6 => m j * (x j c - x i c) / (Real.sqrt (distSq2 (x i) (x j)) ^ 3))) :
    IsComplexAKCC6 m (akEmbedVec x (Real.rpow lam (1 / 3 : ℝ))) := by
  let t := Real.rpow lam (1 / 3 : ℝ)
  have ht_pos : 0 < t := Real.rpow_pos_of_pos hlam_pos _
  have ht_cube : t ^ 3 = lam := by
    dsimp [t]
    rw [show (3 : ℕ) = 3 from rfl, ← Real.rpow_natCast, ← Real.rpow_mul (le_of_lt hlam_pos)]
    norm_num
  have hdist_pos : ∀ i j : Fin 6, i ≠ j → 0 < distSq2 (x i) (x j) := by
    intro i j hij
    have hne := hx.1 i j hij
    have hnn : 0 ≤ distSq2 (x i) (x j) := by unfold distSq2; positivity
    exact lt_of_le_of_ne hnn (Ne.symm hne)
  intro f hf
  rcases hf with (((⟨c, rfl⟩ | hfrot) | ⟨i, j, rfl⟩) | ⟨i, j, rfl⟩) | ⟨i, c, rfl⟩
  · -- Center of mass
    simp only [map_sum, map_mul, MvPolynomial.eval_C, MvPolynomial.eval_X, akEmbedVec_pos]
    have hreal : Finset.sum Finset.univ (fun i : Fin 6 => m i * (t * x i c)) = 0 := by
      have hpull : Finset.sum Finset.univ (fun i : Fin 6 => m i * (t * x i c)) =
          t * Finset.sum Finset.univ (fun i : Fin 6 => m i * x i c) := by
        rw [Finset.mul_sum]
        apply Finset.sum_congr rfl; intro i _; ring
      rw [hpull, hx.2.1 c, mul_zero]
    exact_mod_cast hreal
  · -- Rotation normalization
    simp only [Set.mem_singleton_iff] at hfrot
    subst hfrot
    simp only [map_sub, MvPolynomial.eval_X, akEmbedVec_pos]
    have hreal : t * x 1 1 - t * x 0 1 = 0 := by
      have h1 := hx.2.2.2.1.1
      linear_combination t * h1
    exact_mod_cast hreal
  · -- Pairwise distance squares
    by_cases hij : i = j
    · subst hij
      simp [akEmbedVec_dist]
    · simp only [hij, ↓reduceIte, map_sub, map_pow, map_add, MvPolynomial.eval_X,
        akEmbedVec_dist, akEmbedVec_pos]
      have hsq : Real.sqrt (distSq2 (x i) (x j)) ^ 2 = distSq2 (x i) (x j) :=
        Real.sq_sqrt (le_of_lt (hdist_pos i j hij))
      have hreal : (t * Real.sqrt (distSq2 (x i) (x j))) ^ 2 -
          ((t * x i 0 - t * x j 0) ^ 2 + (t * x i 1 - t * x j 1) ^ 2) = 0 := by
        unfold distSq2 at hsq ⊢
        linear_combination t ^ 2 * hsq
      exact_mod_cast hreal
  · -- Reciprocal distances
    by_cases hij : i = j
    · subst hij
      simp [akEmbedVec_inv]
    · simp only [hij, ↓reduceIte, map_sub, map_mul, map_one, MvPolynomial.eval_X,
        akEmbedVec_dist, akEmbedVec_inv]
      have hnz : t * Real.sqrt (distSq2 (x i) (x j)) ≠ 0 := by
        have hs : 0 < Real.sqrt (distSq2 (x i) (x j)) := Real.sqrt_pos.mpr (hdist_pos i j hij)
        exact mul_ne_zero (ne_of_gt ht_pos) (ne_of_gt hs)
      have hreal : (t * Real.sqrt (distSq2 (x i) (x j))) *
          (t * Real.sqrt (distSq2 (x i) (x j)))⁻¹ - 1 = 0 := by
        rw [mul_inv_cancel₀ hnz, sub_self]
      exact_mod_cast hreal
  · -- Complexified λ = 1 Albouy–Kaloshin force balance
    simp only [map_add, map_sum, map_mul, map_sub, map_pow, MvPolynomial.eval_C,
      MvPolynomial.eval_X, akEmbedVec_pos, akEmbedVec_inv]
    have hreal : t * x i c + Finset.sum (Finset.univ.erase i) (fun j : Fin 6 =>
        m j * (t * x j c - t * x i c) *
          (if i = j then (0 : ℝ) else (t * Real.sqrt (distSq2 (x i) (x j)))⁻¹) ^ 3) = 0 := by
      have hsum_eq :
          Finset.sum (Finset.univ.erase i) (fun j : Fin 6 =>
            m j * (t * x j c - t * x i c) *
              (if i = j then (0 : ℝ) else (t * Real.sqrt (distSq2 (x i) (x j)))⁻¹) ^ 3) =
          (t ^ 2)⁻¹ * Finset.sum (Finset.univ.erase i) (fun j : Fin 6 =>
            m j * (x j c - x i c) / (Real.sqrt (distSq2 (x i) (x j)) ^ 3)) := by
        rw [Finset.mul_sum]
        apply Finset.sum_congr rfl
        intro j hj
        have hne : i ≠ j := Ne.symm (Finset.mem_erase.mp hj).1
        simp only [hne, ↓reduceIte]
        have ht_ne : t ≠ 0 := ne_of_gt ht_pos
        have hr_ne : Real.sqrt (distSq2 (x i) (x j)) ≠ 0 :=
          ne_of_gt (Real.sqrt_pos.mpr (hdist_pos i j hne))
        field_simp [ht_ne, hr_ne]
      rw [hsum_eq, ← hcc i c]
      have ht_ne : t ≠ 0 := ne_of_gt ht_pos
      rw [← ht_cube]
      field_simp [ht_ne]
      ring
    have hcast : (((t * x i c : ℝ) : ℂ) + Finset.sum (Finset.univ.erase i) (fun j : Fin 6 =>
        (m j : ℂ) * ((t * x j c : ℝ) - (t * x i c : ℝ)) *
          (if i = j then (0 : ℂ) else (((t * Real.sqrt (distSq2 (x i) (x j)))⁻¹ : ℝ) : ℂ)) ^ 3)) =
        ((t * x i c + Finset.sum (Finset.univ.erase i) (fun j : Fin 6 =>
          m j * (t * x j c - t * x i c) *
            (if i = j then (0 : ℝ) else (t * Real.sqrt (distSq2 (x i) (x j)))⁻¹) ^ 3) : ℝ) : ℂ) := by
      push_cast
      congr 1
      apply Finset.sum_congr rfl
      intro j _
      split_ifs <;> simp
    rw [hcast, hreal, Complex.ofReal_zero]

/-- Upward Reduction (Smale's 6th Problem): Absence of complex singular sequences on the
    Albouy–Kaloshin `λ = 1` variety in `ℂ^{84}` plus finiteness of bounded complex affine varieties
    implies Smale's 6th Problem for 6 bodies with all positive masses (`Smale6Parent`). -/
theorem ak_complex_no_singular_implies_smale6 :
    BoundedComplexAffineVarietyIsFinite →
    (∀ m : Fin 6 → ℝ, (∀ i : Fin 6, 0 < m i) → NoComplexSingularSeqAK6 m) →
    Smale6Parent := by
  intro hFin hNoSing m hm
  have hBound := noComplexSingularSeq_implies_bounded m (hNoSing m hm)
  have hFinAK : Set.Finite {z : Fin 84 → ℂ | IsComplexAKCC6 m z} :=
    hFin 84 (akPolys6 m) hBound
  classical
  let φ : {x : Fin 6 → Fin 2 → ℝ | IsNormalizedPlanarCC6 m x} → Fin 84 → ℂ :=
    fun x => akEmbedVec x.1 (Real.rpow (Classical.choose x.2.2.2.2.2) (1 / 3 : ℝ))
  have hφ_mem : ∀ x, φ x ∈ {z : Fin 84 → ℂ | IsComplexAKCC6 m z} := by
    intro x
    have hspec := Classical.choose_spec x.2.2.2.2.2
    exact akEmbedVec_mem x.2 hspec.1 hspec.2
  have hφ_inj : Function.Injective φ := by
    intro x₁ x₂ heq
    set lam₁ := Classical.choose x₁.2.2.2.2.2
    set lam₂ := Classical.choose x₂.2.2.2.2.2
    have hlam₁ : 0 < lam₁ := (Classical.choose_spec x₁.2.2.2.2.2).1
    have hlam₂ : 0 < lam₂ := (Classical.choose_spec x₂.2.2.2.2.2).1
    set t₁ := Real.rpow lam₁ (1 / 3 : ℝ)
    set t₂ := Real.rpow lam₂ (1 / 3 : ℝ)
    have ht₁ : 0 < t₁ := Real.rpow_pos_of_pos hlam₁ _
    have ht₂ : 0 < t₂ := Real.rpow_pos_of_pos hlam₂ _
    have hcoord : ∀ (i : Fin 6) (c : Fin 2), t₁ * x₁.1 i c = t₂ * x₂.1 i c := by
      intro i c
      have h1 := congrFun heq (akPosIdx i c)
      dsimp only [φ] at h1
      rw [akEmbedVec_pos, akEmbedVec_pos] at h1
      exact Complex.ofReal_injective h1
    have hsq : t₁ ^ 2 = t₂ ^ 2 := by
      have hI₁ : Finset.sum Finset.univ
          (fun i : Fin 6 => m i * ((t₁ * x₁.1 i 0) ^ 2 + (t₁ * x₁.1 i 1) ^ 2)) = t₁ ^ 2 := by
        have hpull : Finset.sum Finset.univ
            (fun i : Fin 6 => m i * ((t₁ * x₁.1 i 0) ^ 2 + (t₁ * x₁.1 i 1) ^ 2)) =
            t₁ ^ 2 * Finset.sum Finset.univ (fun i : Fin 6 => m i * (x₁.1 i 0 ^ 2 + x₁.1 i 1 ^ 2)) := by
          rw [Finset.mul_sum]; apply Finset.sum_congr rfl; intro i _; ring
        rw [hpull, x₁.2.2.2.1, mul_one]
      have hI₂ : Finset.sum Finset.univ
          (fun i : Fin 6 => m i * ((t₂ * x₂.1 i 0) ^ 2 + (t₂ * x₂.1 i 1) ^ 2)) = t₂ ^ 2 := by
        have hpull : Finset.sum Finset.univ
            (fun i : Fin 6 => m i * ((t₂ * x₂.1 i 0) ^ 2 + (t₂ * x₂.1 i 1) ^ 2)) =
            t₂ ^ 2 * Finset.sum Finset.univ (fun i : Fin 6 => m i * (x₂.1 i 0 ^ 2 + x₂.1 i 1 ^ 2)) := by
          rw [Finset.mul_sum]; apply Finset.sum_congr rfl; intro i _; ring
        rw [hpull, x₂.2.2.2.1, mul_one]
      rw [← hI₁, ← hI₂]
      apply Finset.sum_congr rfl
      intro i _
      rw [hcoord i 0, hcoord i 1]
    have ht_eq : t₁ = t₂ := by nlinarith
    apply Subtype.ext
    funext i c
    have h1 := hcoord i c
    rw [ht_eq] at h1
    exact mul_left_cancel₀ (ne_of_gt ht₂) h1
  have _ : Finite {z : Fin 84 → ℂ | IsComplexAKCC6 m z} := hFinAK.to_subtype
  let φ' : {x : Fin 6 → Fin 2 → ℝ | IsNormalizedPlanarCC6 m x} →
      {z : Fin 84 → ℂ | IsComplexAKCC6 m z} := fun x => ⟨φ x, hφ_mem x⟩
  have hφ'_inj : Function.Injective φ' := fun a b hab => hφ_inj (congrArg Subtype.val hab)
  have _ : Finite {x : Fin 6 → Fin 2 → ℝ | IsNormalizedPlanarCC6 m x} := Finite.of_injective φ' hφ'_inj
  exact Set.toFinite _

-- ============================================================================
-- 2. Zauner's SIC-POVM Conjecture: AFK Overlap Phases → WH Fiducial → SIC-POVM
-- ============================================================================

private lemma omegaD_normSq (d : ℕ) : Complex.normSq (omegaD d) = 1 := by
  unfold omegaD
  have h : (2 * Real.pi * Complex.I / (d : ℂ)) = (((2 * Real.pi / (d : ℝ)) : ℝ) : ℂ) * Complex.I := by
    push_cast; ring
  rw [h, Complex.normSq_eq_norm_sq, Complex.norm_exp_ofReal_mul_I]
  norm_num

private lemma omegaD_ne_zero (d : ℕ) : omegaD d ≠ 0 := Complex.exp_ne_zero _

private lemma omegaD_star (d : ℕ) : starRingEnd ℂ (omegaD d) = (omegaD d)⁻¹ := by
  have h := Complex.mul_conj (omegaD d)
  rw [omegaD_normSq, Complex.ofReal_one] at h
  exact eq_inv_of_mul_eq_one_right (by simpa [mul_comm] using h)

private lemma omegaD_pow_d {d : ℕ} (hd : 0 < d) : (omegaD d) ^ d = 1 := by
  unfold omegaD
  rw [← Complex.exp_nat_mul]
  have hd_ne : (d : ℂ) ≠ 0 := Nat.cast_ne_zero.mpr (ne_of_gt hd)
  have harg : (d : ℂ) * (2 * Real.pi * Complex.I / (d : ℂ)) = 2 * Real.pi * Complex.I := by
    field_simp [hd_ne]
  rw [harg]
  exact Complex.exp_two_pi_mul_I

private lemma omegaD_pow_mod {d : ℕ} (hd : 0 < d) (a : ℕ) :
    (omegaD d) ^ (a % d) = (omegaD d) ^ a := by
  conv_rhs => rw [← Nat.div_add_mod a d]
  rw [pow_add, pow_mul, omegaD_pow_d hd, one_pow, one_mul]

private lemma omegaD_pow_eq_of_mod_eq {d : ℕ} (hd : 0 < d) {a b : ℕ} (h : a % d = b % d) :
    (omegaD d) ^ a = (omegaD d) ^ b := by
  rw [← omegaD_pow_mod hd a, h, omegaD_pow_mod hd b]

private lemma omegaD_pow_ne_one_of_lt {d : ℕ} {q : ℕ} (hq_pos : 0 < q) (hq_lt : q < d) :
    (omegaD d) ^ q ≠ 1 := by
  unfold omegaD
  rw [← Complex.exp_nat_mul]
  intro h1
  rcases Complex.exp_eq_one_iff.mp h1 with ⟨n, hn⟩
  have hI : Complex.I ≠ 0 := Complex.I_ne_zero
  have h2pi : (2 * Real.pi : ℂ) ≠ 0 := by
    have : (2 * Real.pi : ℝ) ≠ 0 := mul_ne_zero (by norm_num) Real.pi_ne_zero
    exact_mod_cast this
  have hd_ne : (d : ℂ) ≠ 0 := Nat.cast_ne_zero.mpr (by omega)
  have hqeq : (q : ℂ) = (n : ℂ) * (d : ℂ) := by
    have hmul := congrArg (fun z => z * (d : ℂ)) hn
    have hL : (q : ℂ) * (2 * Real.pi * Complex.I / (d : ℂ)) * (d : ℂ) =
        (q : ℂ) * (2 * Real.pi * Complex.I) := by
      field_simp [hd_ne]
    have hsimp : (q : ℂ) * (2 * Real.pi * Complex.I) =
        ((n : ℂ) * (d : ℂ)) * (2 * Real.pi * Complex.I) := by
      rw [← hL, hmul]; ring
    exact mul_right_cancel₀ (mul_ne_zero h2pi hI) hsimp
  have hqint : (q : ℤ) = n * (d : ℤ) := by exact_mod_cast hqeq
  have hq_gt0 : (0 : ℤ) < (q : ℤ) := by exact_mod_cast hq_pos
  have hq_ltd : (q : ℤ) < (d : ℤ) := by exact_mod_cast hq_lt
  have hd_gt0 : (0 : ℤ) < (d : ℤ) := by omega
  have hn_ge1 : 1 ≤ n := by nlinarith
  nlinarith

private lemma omegaD_sum_eq {d : ℕ} (hd : 0 < d) (q : ℕ) :
    Finset.sum Finset.univ (fun k : Fin d => (omegaD d) ^ (q * k.val)) =
      if q % d = 0 then (d : ℂ) else 0 := by
  split_ifs with hq
  · have hterm : ∀ k : Fin d, (omegaD d) ^ (q * k.val) = 1 := by
      intro k
      have hmod : (q * k.val) % d = 0 % d := by
        rw [Nat.mul_mod, hq, zero_mul, Nat.zero_mod]
      rw [omegaD_pow_eq_of_mod_eq hd hmod, pow_zero]
    simp [hterm]
  · set r : ℂ := (omegaD d) ^ q
    have hr_ne1 : r ≠ 1 := by
      dsimp [r]
      rw [← omegaD_pow_mod hd q]
      exact omegaD_pow_ne_one_of_lt (Nat.pos_of_ne_zero hq) (Nat.mod_lt q hd)
    have hsum_geom : Finset.sum Finset.univ (fun k : Fin d => r ^ k.val) =
        Finset.sum (Finset.range d) (fun k => r ^ k) := by
      rw [Fin.sum_univ_eq_sum_range (fun k => r ^ k) d]
    have hpow_d : r ^ d = 1 := by
      dsimp [r]
      rw [← pow_mul, mul_comm, pow_mul, omegaD_pow_d hd, one_pow]
    have hmul : (r - 1) * Finset.sum (Finset.range d) (fun k => r ^ k) = 0 := by
      rw [mul_comm, geom_sum_mul, hpow_d, sub_self]
    have h0 : Finset.sum (Finset.range d) (fun k => r ^ k) = 0 :=
      (mul_eq_zero.mp hmul).resolve_left (sub_ne_zero.mpr hr_ne1)
    have hr_eq : ∀ k : Fin d, (omegaD d) ^ (q * k.val) = r ^ k.val := fun k => pow_mul (omegaD d) q k.val
    simp_rw [hr_eq, hsum_geom, h0]

private def shiftEquiv {d : ℕ} (hd : 0 < d) (p : Fin d) : Fin d ≃ Fin d :=
  { toFun := fun k => ⟨(k.val + p.val) % d, Nat.mod_lt _ hd⟩
    invFun := fun j => ⟨(j.val + d - p.val) % d, Nat.mod_lt _ hd⟩
    left_inv := fun k => by
      ext; dsimp
      have h1 : (k.val + p.val) % d + d - p.val = (k.val + p.val) % d + (d - p.val) := by omega
      rw [h1, Nat.mod_add_mod]
      have h2 : k.val + p.val + (d - p.val) = k.val + d := by omega
      rw [h2, Nat.add_mod_right, Nat.mod_eq_of_lt k.isLt]
    right_inv := fun j => by
      ext; dsimp
      rw [Nat.mod_add_mod]
      have h1 : j.val + d - p.val + p.val = j.val + d := by omega
      rw [h1, Nat.add_mod_right, Nat.mod_eq_of_lt j.isLt] }

private lemma complexNormSq_whDisplace {d : ℕ} (hd : 0 < d) (p q : Fin d) (v : Fin d → ℂ) :
    complexNormSq (whDisplace d p q v) = complexNormSq v := by
  unfold complexNormSq whDisplace
  have hterm : ∀ k : Fin d,
      Complex.normSq ((omegaD d) ^ (q.val * k.val) *
        v ⟨(k.val + p.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt k.isLt)⟩) =
      Complex.normSq (v (shiftEquiv hd p k)) := by
    intro k
    rw [map_mul, map_pow, omegaD_normSq, one_pow, one_mul]
    rfl
  simp_rw [hterm]
  exact Fintype.sum_equiv (shiftEquiv hd p) _ _ (fun _ => rfl)

private lemma normSq_inner_whDisplace {d : ℕ} (hd : 0 < d)
    (p₁ q₁ p₂ q₂ : Fin d) (v : Fin d → ℂ) :
    Complex.normSq (complexInner (whDisplace d p₁ q₁ v) (whDisplace d p₂ q₂ v)) =
      Complex.normSq (complexInner v (whDisplace d (finSub p₂ p₁) (finSub q₂ q₁) v)) := by
  let qdiff := finSub q₂ q₁
  let pdiff := finSub p₂ p₁
  have hphase : complexInner (whDisplace d p₁ q₁ v) (whDisplace d p₂ q₂ v) =
      starRingEnd ℂ ((omegaD d) ^ (qdiff.val * p₁.val)) *
        complexInner v (whDisplace d pdiff qdiff v) := by
    unfold complexInner whDisplace
    rw [Finset.mul_sum]
    have hre := Fintype.sum_equiv (shiftEquiv hd p₁)
      (fun k : Fin d =>
        starRingEnd ℂ ((omegaD d) ^ (q₁.val * k.val) *
          v ⟨(k.val + p₁.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt k.isLt)⟩) *
        ((omegaD d) ^ (q₂.val * k.val) *
          v ⟨(k.val + p₂.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt k.isLt)⟩))
      (fun j : Fin d =>
        starRingEnd ℂ ((omegaD d) ^ (qdiff.val * p₁.val)) *
          (starRingEnd ℂ (v j) *
            ((omegaD d) ^ (qdiff.val * j.val) *
              v ⟨(j.val + pdiff.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt j.isLt)⟩)))
    apply hre
    intro k
    set j := shiftEquiv hd p₁ k
    have hjval : j.val = (k.val + p₁.val) % d := rfl
    have hshift2 : (⟨(k.val + p₂.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt k.isLt)⟩ : Fin d) =
        ⟨(j.val + pdiff.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt j.isLt)⟩ := by
      ext; dsimp [j, shiftEquiv, pdiff, finSub]
      rw [Nat.mod_add_mod, Nat.add_mod_mod]
      have h1 : k.val + p₁.val + (p₂.val + d - p₁.val) = k.val + p₂.val + d := by omega
      rw [h1, Nat.add_mod_right]
    have hphase_eq :
        starRingEnd ℂ ((omegaD d) ^ (q₁.val * k.val)) * (omegaD d) ^ (q₂.val * k.val) =
        starRingEnd ℂ ((omegaD d) ^ (qdiff.val * p₁.val)) * (omegaD d) ^ (qdiff.val * j.val) := by
      have hw_ne : omegaD d ≠ 0 := omegaD_ne_zero d
      simp only [map_pow, omegaD_star, inv_pow]
      have hpow_eq : (omegaD d) ^ (q₂.val * k.val) * (omegaD d) ^ (qdiff.val * p₁.val) =
          (omegaD d) ^ (q₁.val * k.val) * (omegaD d) ^ (qdiff.val * j.val) := by
        rw [← pow_add, ← pow_add]
        apply omegaD_pow_eq_of_mod_eq hd
        have hqd : qdiff.val = (q₂.val + d - q₁.val) % d := rfl
        have hmul_j : (qdiff.val * j.val) % d =
            ((q₂.val + d - q₁.val) * (k.val + p₁.val)) % d := by
          rw [Nat.mul_mod, hqd, hjval, Nat.mod_mod, Nat.mod_mod, ← Nat.mul_mod]
        have hmul_p : (qdiff.val * p₁.val) % d =
            ((q₂.val + d - q₁.val) * p₁.val) % d := by
          rw [Nat.mul_mod, hqd, Nat.mod_mod, ← Nat.mul_mod]
        rw [Nat.add_mod, hmul_p, ← Nat.add_mod]
        rw [Nat.add_mod (q₁.val * k.val), hmul_j, ← Nat.add_mod]
        have halg : q₁.val * k.val + (q₂.val + d - q₁.val) * (k.val + p₁.val) =
            q₂.val * k.val + (q₂.val + d - q₁.val) * p₁.val + d * k.val := by
          zify [Nat.le_of_lt q₁.isLt, show q₁.val ≤ q₂.val + d by omega]
          ring
        rw [halg, Nat.add_mul_mod_self_left]
      have h1 : (omegaD d ^ (q₁.val * k.val)) ≠ 0 := pow_ne_zero _ hw_ne
      have h2 : (omegaD d ^ (qdiff.val * p₁.val)) ≠ 0 := pow_ne_zero _ hw_ne
      field_simp [h1, h2]
      linear_combination hpow_eq
    rw [hshift2]
    simp only [map_mul]
    calc (starRingEnd ℂ (omegaD d ^ (q₁.val * k.val)) * starRingEnd ℂ (v j)) *
          (omegaD d ^ (q₂.val * k.val) *
            v ⟨(j.val + pdiff.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt j.isLt)⟩)
        = (starRingEnd ℂ (omegaD d ^ (q₁.val * k.val)) * omegaD d ^ (q₂.val * k.val)) *
          (starRingEnd ℂ (v j) *
            v ⟨(j.val + pdiff.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt j.isLt)⟩) := by ring
      _ = (starRingEnd ℂ (omegaD d ^ (qdiff.val * p₁.val)) * omegaD d ^ (qdiff.val * j.val)) *
          (starRingEnd ℂ (v j) *
            v ⟨(j.val + pdiff.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt j.isLt)⟩) := by rw [hphase_eq]
      _ = _ := by ring
  rw [hphase, map_mul, Complex.normSq_conj, map_pow, omegaD_normSq, one_pow, one_mul]

/-- Upward Reduction (Zauner Part 1): Any Weyl–Heisenberg fiducial vector in `ℂ^d` (`d ≥ 2`)
    generates a rank-1 SIC-POVM of `d²` unit vectors. -/
theorem wh_fiducial_implies_sic_povm :
    ∀ (d : ℕ), 2 ≤ d → (∃ v : Fin d → ℂ, IsWHFiducial d v) →
      (∃ ψ : Fin (d * d) → Fin d → ℂ, IsSicPovm d ψ) := by
  intro d hd ⟨v, hv_norm, hv_ov⟩
  have hd_pos : 0 < d := by omega
  let pOf : Fin (d * d) → Fin d := fun i => ⟨i.val / d, Nat.div_lt_of_lt_mul i.isLt⟩
  let qOf : Fin (d * d) → Fin d := fun i => ⟨i.val % d, Nat.mod_lt _ hd_pos⟩
  let ψ : Fin (d * d) → Fin d → ℂ := fun i => whDisplace d (pOf i) (qOf i) v
  refine ⟨ψ, fun i => ?_, fun i j hij => ?_⟩
  · dsimp [ψ]
    rw [complexNormSq_whDisplace hd_pos, hv_norm]
  · dsimp [ψ]
    rw [normSq_inner_whDisplace hd_pos]
    have hne : (finSub (pOf j) (pOf i)).val ≠ 0 ∨ (finSub (qOf j) (qOf i)).val ≠ 0 := by
      by_contra hboth
      push Not at hboth
      have hp_eq : (pOf i).val = (pOf j).val := by
        have h1 : ((pOf j).val + d - (pOf i).val) % d = 0 := hboth.1
        have hpi : (pOf i).val < d := (pOf i).isLt
        have hpj : (pOf j).val < d := (pOf j).isLt
        by_cases hle : (pOf i).val ≤ (pOf j).val
        · have hsub : (pOf j).val + d - (pOf i).val = ((pOf j).val - (pOf i).val) + d := by omega
          rw [hsub, Nat.add_mod_right, Nat.mod_eq_of_lt (by omega)] at h1
          omega
        · rw [Nat.mod_eq_of_lt (by omega)] at h1
          omega
      have hq_eq : (qOf i).val = (qOf j).val := by
        have h1 : ((qOf j).val + d - (qOf i).val) % d = 0 := hboth.2
        have hqi : (qOf i).val < d := (qOf i).isLt
        have hqj : (qOf j).val < d := (qOf j).isLt
        by_cases hle : (qOf i).val ≤ (qOf j).val
        · have hsub : (qOf j).val + d - (qOf i).val = ((qOf j).val - (qOf i).val) + d := by omega
          rw [hsub, Nat.add_mod_right, Nat.mod_eq_of_lt (by omega)] at h1
          omega
        · rw [Nat.mod_eq_of_lt (by omega)] at h1
          omega
      apply hij
      ext
      have hi_eq := (Nat.div_add_mod i.val d).symm
      have hj_eq := (Nat.div_add_mod j.val d).symm
      change i.val / d = j.val / d at hp_eq
      change i.val % d = j.val % d at hq_eq
      rw [hi_eq, hj_eq, hp_eq, hq_eq]
    exact hv_ov _ _ hne

-- AFK Matrix Reconstruction & Spectral Theorem Proof

private noncomputable def whMat (d : ℕ) (p q : Fin d) : Matrix (Fin d) (Fin d) ℂ :=
  Matrix.of fun k l =>
    if l.val = (k.val + p.val) % d then (omegaD d) ^ (q.val * k.val) else 0

private lemma whMat_mulVec {d : ℕ} (p q : Fin d) (v : Fin d → ℂ) :
    (whMat d p q).mulVec v = whDisplace d p q v := by
  funext k
  simp only [Matrix.mulVec, dotProduct, whMat, Matrix.of_apply, whDisplace]
  let l₀ : Fin d := ⟨(k.val + p.val) % d, Nat.mod_lt _ (Nat.zero_lt_of_lt k.isLt)⟩
  have hterm : ∀ l : Fin d,
      (if l.val = (k.val + p.val) % d then (omegaD d) ^ (q.val * k.val) else 0) * v l =
      if l = l₀ then (omegaD d) ^ (q.val * k.val) * v l₀ else 0 := by
    intro l
    by_cases h : l = l₀
    · subst h; simp [l₀]
    · have hval : l.val ≠ (k.val + p.val) % d := fun hv => h (Fin.ext hv)
      simp [h, hval]
  simp_rw [hterm]
  simp [l₀]

private lemma whMat_conjTranspose_eq {d : ℕ} (hd : 0 < d) (p q : Fin d) :
    (whMat d p q)ᴴ = (omegaD d) ^ (p.val * q.val) • whMat d (finNeg p) (finNeg q) := by
  ext l k
  simp only [Matrix.conjTranspose_apply, whMat, Matrix.of_apply, Matrix.smul_apply, smul_eq_mul]
  have hiff : k.val = (l.val + (finNeg p).val) % d ↔ l.val = (k.val + p.val) % d := by
    dsimp [finNeg]
    constructor
    · intro hk
      have h1 : (k.val + p.val) % d = ((l.val + (d - p.val) % d) % d + p.val) % d := by
        rw [hk]
      have h2 : ((l.val + (d - p.val) % d) % d + p.val) % d = (l.val + (d - p.val + p.val)) % d := by
        rw [Nat.mod_add_mod, Nat.add_assoc, ← Nat.add_mod_mod l.val ((d - p.val) % d + p.val) d,
          Nat.mod_add_mod, Nat.add_mod_mod]
      rw [h1, h2, show d - p.val + p.val = d by omega, Nat.add_mod_right, Nat.mod_eq_of_lt l.isLt]
    · intro hl
      have h1 : (l.val + (d - p.val) % d) % d = ((k.val + p.val) % d + (d - p.val) % d) % d := by
        rw [hl]
      rw [h1, Nat.mod_add_mod, Nat.add_mod_mod]
      have h2 : k.val + p.val + (d - p.val) = k.val + d := by omega
      rw [h2, Nat.add_mod_right, Nat.mod_eq_of_lt k.isLt]
  by_cases h : l.val = (k.val + p.val) % d
  · have h' : k.val = (l.val + (finNeg p).val) % d := hiff.mpr h
    rw [if_pos h, if_pos h', star_pow]
    change (starRingEnd ℂ (omegaD d)) ^ (q.val * k.val) = _
    rw [omegaD_star, inv_pow]
    symm
    apply eq_inv_of_mul_eq_one_left
    rw [mul_assoc, ← pow_add, ← pow_add]
    have hmod : (p.val * q.val + ((finNeg q).val * l.val + q.val * k.val)) % d = 0 := by
      dsimp [finNeg]
      have h1 : ((d - q.val) % d * l.val) % d = ((d - q.val) * (k.val + p.val)) % d := by
        rw [Nat.mul_mod, h, Nat.mod_mod, Nat.mod_mod, ← Nat.mul_mod]
      have h2 : ((d - q.val) % d * l.val + q.val * k.val) % d =
          ((d - q.val) * (k.val + p.val) + q.val * k.val) % d := by
        rw [Nat.add_mod, h1, ← Nat.add_mod]
      rw [Nat.add_mod (p.val * q.val), h2, ← Nat.add_mod]
      have halg : p.val * q.val + ((d - q.val) * (k.val + p.val) + q.val * k.val) =
          d * (k.val + p.val) := by
        zify [Nat.le_of_lt q.isLt]
        ring
      rw [halg, Nat.mul_mod_right]
    rw [← omegaD_pow_mod hd, hmod, pow_zero]
  · have h' : ¬ (k.val = (l.val + (finNeg p).val) % d) := fun hc => h (hiff.mp hc)
    rw [if_neg h, if_neg h', star_zero, mul_zero]

private lemma whMat_mul {d : ℕ} (hd : 0 < d) (p₁ q₁ p₂ q₂ : Fin d) :
    whMat d p₁ q₁ * whMat d p₂ q₂ =
      (omegaD d) ^ (q₂.val * p₁.val) •
        whMat d ⟨(p₁.val + p₂.val) % d, Nat.mod_lt _ hd⟩
                ⟨(q₁.val + q₂.val) % d, Nat.mod_lt _ hd⟩ := by
  ext k m
  simp only [Matrix.mul_apply, whMat, Matrix.of_apply, Matrix.smul_apply, smul_eq_mul]
  let l₀ : Fin d := ⟨(k.val + p₁.val) % d, Nat.mod_lt _ hd⟩
  have hterm : ∀ l : Fin d,
      (if l.val = (k.val + p₁.val) % d then (omegaD d) ^ (q₁.val * k.val) else 0) *
      (if m.val = (l.val + p₂.val) % d then (omegaD d) ^ (q₂.val * l.val) else 0) =
      if l = l₀ then
        (omegaD d) ^ (q₁.val * k.val) *
        (if m.val = (l₀.val + p₂.val) % d then (omegaD d) ^ (q₂.val * l₀.val) else 0)
      else 0 := by
    intro l
    by_cases h : l = l₀
    · subst h; simp [l₀]
    · have hv : l.val ≠ (k.val + p₁.val) % d := fun hv => h (Fin.ext hv)
      simp [h, hv]
  simp_rw [hterm]
  simp only [Finset.sum_ite_eq', Finset.mem_univ, ↓reduceIte]
  have hmod_m : (l₀.val + p₂.val) % d = (k.val + (p₁.val + p₂.val) % d) % d := by
    dsimp [l₀]
    rw [Nat.mod_add_mod, Nat.add_mod_mod, Nat.add_assoc]
  rw [hmod_m]
  split_ifs with hm
  · rw [← pow_add, ← pow_add]
    apply omegaD_pow_eq_of_mod_eq hd
    have hl : (q₂.val * l₀.val) % d = (q₂.val * (k.val + p₁.val)) % d := by
      dsimp [l₀]; rw [Nat.mul_mod, Nat.mod_mod, ← Nat.mul_mod]
    have hq : ((q₁.val + q₂.val) % d * k.val) % d = ((q₁.val + q₂.val) * k.val) % d := by
      rw [Nat.mul_mod, Nat.mod_mod, ← Nat.mul_mod]
    rw [Nat.add_mod, hl, ← Nat.add_mod]
    rw [Nat.add_mod (q₂.val * p₁.val), hq, ← Nat.add_mod]
    congr 1; ring
  · simp

private lemma whMat_conjTranspose_mul {d : ℕ} (hd : 0 < d) (p₁ q₁ p₂ q₂ : Fin d) :
    (whMat d p₁ q₁)ᴴ * (whMat d p₂ q₂)ᴴ =
      starRingEnd ℂ ((omegaD d) ^ (q₁.val * p₂.val)) •
        (whMat d ⟨(p₁.val + p₂.val) % d, Nat.mod_lt _ hd⟩
                 ⟨(q₁.val + q₂.val) % d, Nat.mod_lt _ hd⟩)ᴴ := by
  rw [← Matrix.conjTranspose_mul, whMat_mul hd p₂ q₂ p₁ q₁, Matrix.conjTranspose_smul]
  have hp : (p₂.val + p₁.val) % d = (p₁.val + p₂.val) % d := by rw [Nat.add_comm]
  have hq : (q₂.val + q₁.val) % d = (q₁.val + q₂.val) % d := by rw [Nat.add_comm]
  have hpf : (⟨(p₂.val + p₁.val) % d, Nat.mod_lt _ hd⟩ : Fin d) =
      ⟨(p₁.val + p₂.val) % d, Nat.mod_lt _ hd⟩ := Fin.ext hp
  have hqf : (⟨(q₂.val + q₁.val) % d, Nat.mod_lt _ hd⟩ : Fin d) =
      ⟨(q₁.val + q₂.val) % d, Nat.mod_lt _ hd⟩ := Fin.ext hq
  rw [hpf, hqf]
  rfl

private lemma trace_whMat_mul_conjTranspose {d : ℕ} (hd : 0 < d) (r s p q : Fin d) :
    (whMat d r s * (whMat d p q)ᴴ).trace =
      if r = p ∧ s = q then (d : ℂ) else 0 := by
  simp only [Matrix.trace, Matrix.diag_apply, Matrix.mul_apply, Matrix.conjTranspose_apply,
    whMat, Matrix.of_apply]
  have hinner : ∀ k : Fin d,
      Finset.sum Finset.univ (fun l : Fin d =>
        (if l.val = (k.val + r.val) % d then (omegaD d) ^ (s.val * k.val) else 0) *
        starRingEnd ℂ (if l.val = (k.val + p.val) % d then (omegaD d) ^ (q.val * k.val) else 0)) =
      if r = p then (omegaD d) ^ ((finSub s q).val * k.val) else 0 := by
    intro k
    let l₀ : Fin d := ⟨(k.val + r.val) % d, Nat.mod_lt _ hd⟩
    have hterm : ∀ l : Fin d,
        (if l.val = (k.val + r.val) % d then (omegaD d) ^ (s.val * k.val) else 0) *
        starRingEnd ℂ (if l.val = (k.val + p.val) % d then (omegaD d) ^ (q.val * k.val) else 0) =
        if l = l₀ then
          (omegaD d) ^ (s.val * k.val) *
          starRingEnd ℂ (if l₀.val = (k.val + p.val) % d then (omegaD d) ^ (q.val * k.val) else 0)
        else 0 := by
      intro l
      by_cases h : l = l₀
      · subst h; simp [l₀]
      · have hv : l.val ≠ (k.val + r.val) % d := fun hv => h (Fin.ext hv)
        simp [h, hv]
    simp_rw [hterm]
    simp only [Finset.sum_ite_eq', Finset.mem_univ, ↓reduceIte]
    have hrp_iff : l₀.val = (k.val + p.val) % d ↔ r = p := by
      dsimp [l₀]
      constructor
      · intro h
        ext
        have h1 : (k.val + r.val) % d = (k.val + p.val) % d := h
        have hr := r.isLt; have hp := p.isLt; have hk := k.isLt
        by_cases hkr : k.val + r.val < d
        · by_cases hkp : k.val + p.val < d
          · rw [Nat.mod_eq_of_lt hkr, Nat.mod_eq_of_lt hkp] at h1; omega
          · have hmodp : (k.val + p.val) % d = k.val + p.val - d := by
              have hsub : k.val + p.val = (k.val + p.val - d) + d := by omega
              conv_lhs => rw [hsub]
              rw [Nat.add_mod_right, Nat.mod_eq_of_lt (by omega)]
            rw [Nat.mod_eq_of_lt hkr, hmodp] at h1; omega
        · have hmodr : (k.val + r.val) % d = k.val + r.val - d := by
            have hsub : k.val + r.val = (k.val + r.val - d) + d := by omega
            conv_lhs => rw [hsub]
            rw [Nat.add_mod_right, Nat.mod_eq_of_lt (by omega)]
          by_cases hkp : k.val + p.val < d
          · rw [hmodr, Nat.mod_eq_of_lt hkp] at h1; omega
          · have hmodp : (k.val + p.val) % d = k.val + p.val - d := by
              have hsub : k.val + p.val = (k.val + p.val - d) + d := by omega
              conv_lhs => rw [hsub]
              rw [Nat.add_mod_right, Nat.mod_eq_of_lt (by omega)]
            rw [hmodr, hmodp] at h1; omega
      · intro h; subst h; rfl
    by_cases hrp : r = p
    · have hl : l₀.val = (k.val + p.val) % d := hrp_iff.mpr hrp
      simp only [hrp, hl, ↓reduceIte, map_pow, omegaD_star, inv_pow]
      rw [mul_inv_eq_iff_eq_mul₀ (pow_ne_zero _ (omegaD_ne_zero d)), ← pow_add]
      apply omegaD_pow_eq_of_mod_eq hd
      dsimp [finSub]
      have h1 : ((s.val + d - q.val) % d * k.val) % d = ((s.val + d - q.val) * k.val) % d := by
        rw [Nat.mul_mod, Nat.mod_mod, ← Nat.mul_mod]
      rw [Nat.add_mod, h1, ← Nat.add_mod]
      have halg : (s.val + d - q.val) * k.val + q.val * k.val = s.val * k.val + d * k.val := by
        zify [show q.val ≤ s.val + d by omega]
        ring
      rw [halg, Nat.add_mul_mod_self_left]
    · have hl : ¬ (l₀.val = (k.val + p.val) % d) := fun h => hrp (hrp_iff.mp h)
      rw [if_neg hrp, if_neg hl, map_zero, mul_zero]
  change Finset.sum Finset.univ (fun k : Fin d =>
    Finset.sum Finset.univ (fun l : Fin d =>
      (if l.val = (k.val + r.val) % d then (omegaD d) ^ (s.val * k.val) else 0) *
      starRingEnd ℂ (if l.val = (k.val + p.val) % d then (omegaD d) ^ (q.val * k.val) else 0))) = _
  simp_rw [hinner]
  by_cases hrp : r = p
  · simp only [hrp, ↓reduceIte, true_and]
    rw [omegaD_sum_eq hd (finSub s q).val]
    have hsq_iff : (finSub s q).val % d = 0 ↔ s = q := by
      dsimp [finSub]
      rw [Nat.mod_mod]
      have hs := s.isLt; have hq := q.isLt
      constructor
      · intro h
        rcases Nat.dvd_of_mod_eq_zero h with ⟨m, hm⟩
        ext
        have hm1 : m = 1 := by
          rcases m with _ | _ | m
          · omega
          · rfl
          · have hge : 2 * d ≤ d * (m + 1 + 1) := by nlinarith
            omega
        subst hm1; omega
      · intro h; subst h; simp
    by_cases hsq : s = q
    · rw [if_pos (hsq_iff.mpr hsq), if_pos hsq]
    · rw [if_neg (fun h => hsq (hsq_iff.mp h)), if_neg hsq]
  · simp [hrp]

private noncomputable def afkProjector (d : ℕ) (c : Fin d → Fin d → ℂ) :
    Matrix (Fin d) (Fin d) ℂ :=
  ((1 : ℂ) / (d : ℂ)) •
    Finset.sum Finset.univ (fun p : Fin d =>
      Finset.sum Finset.univ (fun q : Fin d => c p q • (whMat d p q)ᴴ))

private lemma afkProjector_isHermitian {d : ℕ} (hd : 0 < d) {c : Fin d → Fin d → ℂ}
    (hc : IsAFKOverlapMatrix d c) : (afkProjector d c).IsHermitian := by
  unfold Matrix.IsHermitian afkProjector
  rw [Matrix.conjTranspose_smul]
  have h1d : star ((1 : ℂ) / (d : ℂ)) = (1 : ℂ) / (d : ℂ) := by simp
  rw [h1d]
  congr 1
  simp only [Matrix.conjTranspose_sum, Matrix.conjTranspose_smul, Matrix.conjTranspose_conjTranspose]
  let negE : Fin d ≃ Fin d :=
    { toFun := finNeg
      invFun := finNeg
      left_inv := fun x => by
        ext; dsimp [finNeg]; have hx := x.isLt
        by_cases h0 : x.val = 0
        · simp [h0]
        · rw [Nat.mod_eq_of_lt (by omega : d - x.val < d),
            show d - (d - x.val) = x.val by omega, Nat.mod_eq_of_lt hx]
      right_inv := fun x => by
        ext; dsimp [finNeg]; have hx := x.isLt
        by_cases h0 : x.val = 0
        · simp [h0]
        · rw [Nat.mod_eq_of_lt (by omega : d - x.val < d),
            show d - (d - x.val) = x.val by omega, Nat.mod_eq_of_lt hx] }
  refine Fintype.sum_equiv negE _ _ (fun p => ?_)
  refine Fintype.sum_equiv negE _ _ (fun q => ?_)
  dsimp [negE]
  have hherm := hc.2.2.1 p q
  change starRingEnd ℂ (c p q) • whMat d p q = c (finNeg p) (finNeg q) • (whMat d (finNeg p) (finNeg q))ᴴ
  rw [hherm, whMat_conjTranspose_eq hd (finNeg p) (finNeg q)]
  have hnegp : finNeg (finNeg p) = p := negE.left_inv p
  have hnegq : finNeg (finNeg q) = q := negE.left_inv q
  rw [hnegp, hnegq, smul_smul]
  congr 1
  rw [mul_comm]
  congr 1
  apply omegaD_pow_eq_of_mod_eq hd
  dsimp [finNeg]
  have h1 : ((d - p.val) % d * ((d - q.val) % d)) % d = ((d - p.val) * (d - q.val)) % d := by
    rw [Nat.mul_mod, Nat.mod_mod, Nat.mod_mod, ← Nat.mul_mod]
  rw [h1]
  have halg : (d - p.val) * (d - q.val) + d * (p.val + q.val) = p.val * q.val + d * d := by
    zify [Nat.le_of_lt p.isLt, Nat.le_of_lt q.isLt]
    ring
  have h2 : ((d - p.val) * (d - q.val)) % d =
      ((d - p.val) * (d - q.val) + d * (p.val + q.val)) % d := (Nat.add_mul_mod_self_left _ _ _).symm
  rw [h2, halg, Nat.add_mul_mod_self_left]

private lemma afkProjector_idempotent {d : ℕ} (hd : 0 < d) {c : Fin d → Fin d → ℂ}
    (hc : IsAFKOverlapMatrix d c) : afkProjector d c * afkProjector d c = afkProjector d c := by
  let S : Matrix (Fin d) (Fin d) ℂ :=
    Finset.sum Finset.univ (fun p : Fin d =>
      Finset.sum Finset.univ (fun q : Fin d => c p q • (whMat d p q)ᴴ))
  have hP : afkProjector d c = ((1 : ℂ) / (d : ℂ)) • S := rfl
  rw [hP, Matrix.smul_mul, Matrix.mul_smul, smul_smul]
  have hS2 : S * S = (d : ℂ) • S := by
    dsimp [S]
    have hexpand :
        (Finset.sum Finset.univ (fun p₁ : Fin d =>
          Finset.sum Finset.univ (fun q₁ : Fin d => c p₁ q₁ • (whMat d p₁ q₁)ᴴ))) *
        (Finset.sum Finset.univ (fun p₂ : Fin d =>
          Finset.sum Finset.univ (fun q₂ : Fin d => c p₂ q₂ • (whMat d p₂ q₂)ᴴ))) =
        Finset.sum Finset.univ (fun p₁ : Fin d =>
          Finset.sum Finset.univ (fun q₁ : Fin d =>
            Finset.sum Finset.univ (fun p₂ : Fin d =>
              Finset.sum Finset.univ (fun q₂ : Fin d =>
                (c p₁ q₁ * (c p₂ q₂ * starRingEnd ℂ ((omegaD d) ^ (q₁.val * p₂.val)))) •
                  (whMat d ⟨(p₁.val + p₂.val) % d, Nat.mod_lt _ hd⟩
                           ⟨(q₁.val + q₂.val) % d, Nat.mod_lt _ hd⟩)ᴴ)))) := by
      rw [Finset.sum_mul]
      apply Finset.sum_congr rfl; intro p₁ _
      rw [Finset.sum_mul]
      apply Finset.sum_congr rfl; intro q₁ _
      rw [Finset.mul_sum]
      apply Finset.sum_congr rfl; intro p₂ _
      rw [Finset.mul_sum]
      apply Finset.sum_congr rfl; intro q₂ _
      rw [Matrix.smul_mul, Matrix.mul_smul, smul_smul, whMat_conjTranspose_mul hd, smul_smul]
      congr 1; ring
    rw [hexpand]
    have hreindex :
        Finset.sum Finset.univ (fun p₁ : Fin d =>
          Finset.sum Finset.univ (fun q₁ : Fin d =>
            Finset.sum Finset.univ (fun p₂ : Fin d =>
              Finset.sum Finset.univ (fun q₂ : Fin d =>
                (c p₁ q₁ * (c p₂ q₂ * starRingEnd ℂ ((omegaD d) ^ (q₁.val * p₂.val)))) •
                  (whMat d ⟨(p₁.val + p₂.val) % d, Nat.mod_lt _ hd⟩
                           ⟨(q₁.val + q₂.val) % d, Nat.mod_lt _ hd⟩)ᴴ)))) =
        Finset.sum Finset.univ (fun r : Fin d =>
          Finset.sum Finset.univ (fun s : Fin d =>
            (Finset.sum Finset.univ (fun p₁ : Fin d =>
              Finset.sum Finset.univ (fun q₁ : Fin d =>
                starRingEnd ℂ ((omegaD d) ^ (q₁.val * (finSub r p₁).val)) *
                  c p₁ q₁ * c (finSub r p₁) (finSub s q₁)))) • (whMat d r s)ᴴ)) := by
      have hswap : ∀ p₁ q₁ : Fin d,
          Finset.sum Finset.univ (fun p₂ : Fin d =>
            Finset.sum Finset.univ (fun q₂ : Fin d =>
              (c p₁ q₁ * (c p₂ q₂ * starRingEnd ℂ ((omegaD d) ^ (q₁.val * p₂.val)))) •
                (whMat d ⟨(p₁.val + p₂.val) % d, Nat.mod_lt _ hd⟩
                         ⟨(q₁.val + q₂.val) % d, Nat.mod_lt _ hd⟩)ᴴ)) =
          Finset.sum Finset.univ (fun r : Fin d =>
            Finset.sum Finset.univ (fun s : Fin d =>
              (starRingEnd ℂ ((omegaD d) ^ (q₁.val * (finSub r p₁).val)) *
                c p₁ q₁ * c (finSub r p₁) (finSub s q₁)) • (whMat d r s)ᴴ)) := by
        intro p₁ q₁
        let shiftP : Fin d ≃ Fin d :=
          { toFun := fun p₂ => ⟨(p₁.val + p₂.val) % d, Nat.mod_lt _ hd⟩
            invFun := fun r => finSub r p₁
            left_inv := fun p₂ => by
              ext; dsimp [finSub]
              have h1 : (p₁.val + p₂.val) % d + d - p₁.val =
                  (p₁.val + p₂.val) % d + (d - p₁.val) := by omega
              rw [h1, Nat.mod_add_mod]
              have h2 : p₁.val + p₂.val + (d - p₁.val) = p₂.val + d := by omega
              rw [h2, Nat.add_mod_right, Nat.mod_eq_of_lt p₂.isLt]
            right_inv := fun r => by
              ext; dsimp [finSub]
              rw [Nat.add_mod_mod]
              have h1 : p₁.val + (r.val + d - p₁.val) = r.val + d := by omega
              rw [h1, Nat.add_mod_right, Nat.mod_eq_of_lt r.isLt] }
        let shiftQ : Fin d ≃ Fin d :=
          { toFun := fun q₂ => ⟨(q₁.val + q₂.val) % d, Nat.mod_lt _ hd⟩
            invFun := fun s => finSub s q₁
            left_inv := fun q₂ => by
              ext; dsimp [finSub]
              have h1 : (q₁.val + q₂.val) % d + d - q₁.val =
                  (q₁.val + q₂.val) % d + (d - q₁.val) := by omega
              rw [h1, Nat.mod_add_mod]
              have h2 : q₁.val + q₂.val + (d - q₁.val) = q₂.val + d := by omega
              rw [h2, Nat.add_mod_right, Nat.mod_eq_of_lt q₂.isLt]
            right_inv := fun s => by
              ext; dsimp [finSub]
              rw [Nat.add_mod_mod]
              have h1 : q₁.val + (s.val + d - q₁.val) = s.val + d := by omega
              rw [h1, Nat.add_mod_right, Nat.mod_eq_of_lt s.isLt] }
        refine Fintype.sum_equiv shiftP _ _ (fun p₂ => ?_)
        refine Fintype.sum_equiv shiftQ _ _ (fun q₂ => ?_)
        have hp2 : finSub (shiftP p₂) p₁ = p₂ := shiftP.left_inv p₂
        have hq2 : finSub (shiftQ q₂) q₁ = q₂ := shiftQ.left_inv q₂
        rw [hp2, hq2]
        congr 1; ring
      simp_rw [hswap]
      -- Swap (p₁, q₁) with (r, s) cleanly step by step
      calc Finset.sum Finset.univ (fun p₁ : Fin d =>
              Finset.sum Finset.univ (fun q₁ : Fin d =>
                Finset.sum Finset.univ (fun r : Fin d =>
                  Finset.sum Finset.univ (fun s : Fin d =>
                    (starRingEnd ℂ ((omegaD d) ^ (q₁.val * (finSub r p₁).val)) *
                      c p₁ q₁ * c (finSub r p₁) (finSub s q₁)) • (whMat d r s)ᴴ))))
          = Finset.sum Finset.univ (fun p₁ : Fin d =>
              Finset.sum Finset.univ (fun r : Fin d =>
                Finset.sum Finset.univ (fun q₁ : Fin d =>
                  Finset.sum Finset.univ (fun s : Fin d =>
                    (starRingEnd ℂ ((omegaD d) ^ (q₁.val * (finSub r p₁).val)) *
                      c p₁ q₁ * c (finSub r p₁) (finSub s q₁)) • (whMat d r s)ᴴ)))) := by
            apply Finset.sum_congr rfl; intro p₁ _; exact Finset.sum_comm
        _ = Finset.sum Finset.univ (fun r : Fin d =>
              Finset.sum Finset.univ (fun p₁ : Fin d =>
                Finset.sum Finset.univ (fun q₁ : Fin d =>
                  Finset.sum Finset.univ (fun s : Fin d =>
                    (starRingEnd ℂ ((omegaD d) ^ (q₁.val * (finSub r p₁).val)) *
                      c p₁ q₁ * c (finSub r p₁) (finSub s q₁)) • (whMat d r s)ᴴ)))) := Finset.sum_comm
        _ = Finset.sum Finset.univ (fun r : Fin d =>
              Finset.sum Finset.univ (fun p₁ : Fin d =>
                Finset.sum Finset.univ (fun s : Fin d =>
                  Finset.sum Finset.univ (fun q₁ : Fin d =>
                    (starRingEnd ℂ ((omegaD d) ^ (q₁.val * (finSub r p₁).val)) *
                      c p₁ q₁ * c (finSub r p₁) (finSub s q₁)) • (whMat d r s)ᴴ)))) := by
            apply Finset.sum_congr rfl; intro r _
            apply Finset.sum_congr rfl; intro p₁ _
            exact Finset.sum_comm
        _ = Finset.sum Finset.univ (fun r : Fin d =>
              Finset.sum Finset.univ (fun s : Fin d =>
                Finset.sum Finset.univ (fun p₁ : Fin d =>
                  Finset.sum Finset.univ (fun q₁ : Fin d =>
                    (starRingEnd ℂ ((omegaD d) ^ (q₁.val * (finSub r p₁).val)) *
                      c p₁ q₁ * c (finSub r p₁) (finSub s q₁)) • (whMat d r s)ᴴ)))) := by
            apply Finset.sum_congr rfl; intro r _; exact Finset.sum_comm
        _ = _ := by
            apply Finset.sum_congr rfl; intro r _
            apply Finset.sum_congr rfl; intro s _
            rw [Finset.sum_smul]
            apply Finset.sum_congr rfl; intro p₁ _
            rw [Finset.sum_smul]
    rw [hreindex]
    rw [Finset.smul_sum]
    apply Finset.sum_congr rfl; intro r _
    rw [Finset.smul_sum]
    apply Finset.sum_congr rfl; intro s _
    rw [smul_smul]
    congr 1
    have hconv := hc.2.2.2 r s
    have hd_ne : (d : ℂ) ≠ 0 := Nat.cast_ne_zero.mpr (ne_of_gt hd)
    have hmul := congrArg (fun z => (d : ℂ) * z) hconv
    field_simp [hd_ne] at hmul
    exact hmul.symm
  rw [hS2, smul_smul]
  have hd_ne : (d : ℂ) ≠ 0 := Nat.cast_ne_zero.mpr (ne_of_gt hd)
  congr 1
  field_simp [hd_ne]

private lemma trace_whMat_afkProjector {d : ℕ} (hd : 0 < d) (c : Fin d → Fin d → ℂ)
    (r s : Fin d) :
    (whMat d r s * afkProjector d c).trace = c r s := by
  unfold afkProjector
  rw [Matrix.mul_smul, Matrix.trace_smul, smul_eq_mul]
  rw [Finset.mul_sum, Matrix.trace_sum]
  have houter : ∀ p : Fin d,
      (whMat d r s * Finset.sum Finset.univ (fun q : Fin d => c p q • (whMat d p q)ᴴ)).trace =
      if p = r then c r s * (d : ℂ) else 0 := by
    intro p
    rw [Finset.mul_sum, Matrix.trace_sum]
    have hinner : ∀ q : Fin d,
        (whMat d r s * (c p q • (whMat d p q)ᴴ)).trace =
        if p = r ∧ q = s then c r s * (d : ℂ) else 0 := by
      intro q
      rw [Matrix.mul_smul, Matrix.trace_smul, smul_eq_mul, trace_whMat_mul_conjTranspose hd]
      by_cases hpr : p = r
      · by_cases hqs : q = s
        · subst hpr; subst hqs; simp
        · subst hpr; simp [hqs, Ne.symm hqs]
      · simp [hpr, Ne.symm hpr]
    simp_rw [hinner]
    by_cases hpr : p = r
    · subst hpr; simp
    · simp [hpr]
  simp_rw [houter]
  simp only [Finset.sum_ite_eq', Finset.mem_univ, ↓reduceIte]
  have hd_ne : (d : ℂ) ≠ 0 := Nat.cast_ne_zero.mpr (ne_of_gt hd)
  field_simp [hd_ne]

private lemma whMat_zero {d : ℕ} (hd : 0 < d) :
    whMat d ⟨0, hd⟩ ⟨0, hd⟩ = 1 := by
  ext k l
  simp only [whMat, Matrix.of_apply, Matrix.one_apply, Nat.add_zero, Nat.mod_eq_of_lt k.isLt,
    zero_mul, pow_zero]
  by_cases h : k = l
  · subst h; simp
  · have hv : l.val ≠ k.val := fun hv => h (Fin.ext hv.symm)
    simp [h, hv]

/-- Upward Reduction (Zauner Part 2): Any Appleby–Flammia–Kopp (2025) overlap-phase matrix in
    dimension `d ≥ 2` yields an explicit Weyl–Heisenberg SIC fiducial vector via
    `Matrix.IsHermitian.spectral_theorem`. -/
theorem afk_overlap_implies_wh_fiducial :
    ∀ (d : ℕ), 2 ≤ d → (∃ c : Fin d → Fin d → ℂ, IsAFKOverlapMatrix d c) →
      (∃ v : Fin d → ℂ, IsWHFiducial d v) := by
  intro d hd ⟨c, hc⟩
  have hd_pos : 0 < d := by omega
  let P : Matrix (Fin d) (Fin d) ℂ := afkProjector d c
  have hHerm : P.IsHermitian := afkProjector_isHermitian hd_pos hc
  have hIdem : P * P = P := afkProjector_idempotent hd_pos hc
  have hTr : P.trace = 1 := by
    have h0 := trace_whMat_afkProjector hd_pos c ⟨0, hd_pos⟩ ⟨0, hd_pos⟩
    rw [whMat_zero hd_pos, Matrix.one_mul] at h0
    rw [h0, hc.1 hd_pos]
  let U : Matrix (Fin d) (Fin d) ℂ := (hHerm.eigenvectorUnitary : Matrix (Fin d) (Fin d) ℂ)
  let μ : Fin d → ℝ := hHerm.eigenvalues
  have hU_mul : U * Uᴴ = 1 := Matrix.mem_unitaryGroup_iff.mp hHerm.eigenvectorUnitary.2
  have hU_mul' : Uᴴ * U = 1 := Matrix.mem_unitaryGroup_iff'.mp hHerm.eigenvectorUnitary.2
  have hSpec : P = U * Matrix.diagonal ((RCLike.ofReal (K := ℂ)) ∘ μ) * Uᴴ := by
    simpa [U, μ, Unitary.conjStarAlgAut_apply, Matrix.star_eq_conjTranspose] using hHerm.spectral_theorem
  have hDiag : Uᴴ * P * U = Matrix.diagonal ((RCLike.ofReal (K := ℂ)) ∘ μ) := by
    rw [hSpec]
    calc Uᴴ * (U * Matrix.diagonal ((RCLike.ofReal (K := ℂ)) ∘ μ) * Uᴴ) * U
        = (Uᴴ * U) * Matrix.diagonal ((RCLike.ofReal (K := ℂ)) ∘ μ) * (Uᴴ * U) := by
            simp only [Matrix.mul_assoc]
      _ = Matrix.diagonal ((RCLike.ofReal (K := ℂ)) ∘ μ) := by rw [hU_mul', Matrix.one_mul, Matrix.mul_one]
  have hμ_idem : ∀ k : Fin d, μ k = 0 ∨ μ k = 1 := by
    intro k
    have hD2 : Matrix.diagonal ((RCLike.ofReal (K := ℂ)) ∘ μ) * Matrix.diagonal ((RCLike.ofReal (K := ℂ)) ∘ μ) =
        Matrix.diagonal ((RCLike.ofReal (K := ℂ)) ∘ μ) := by
      rw [← hDiag]
      calc (Uᴴ * P * U) * (Uᴴ * P * U)
          = Uᴴ * P * (U * Uᴴ) * P * U := by simp only [Matrix.mul_assoc]
        _ = Uᴴ * (P * P) * U := by rw [hU_mul, Matrix.mul_one]; simp only [Matrix.mul_assoc]
        _ = Uᴴ * P * U := by rw [hIdem]
    have hk := congrArg (fun M : Matrix (Fin d) (Fin d) ℂ => M k k) hD2
    simp only [Matrix.diagonal_mul_diagonal, Matrix.diagonal_apply_eq, Function.comp_apply,
      RCLike.ofReal_real_eq_id] at hk
    have hk_real : μ k * μ k = μ k := by
      have := congrArg Complex.re hk
      simpa using this
    have hfac : μ k * (μ k - 1) = 0 := by linarith
    rcases mul_eq_zero.mp hfac with h0 | h1
    · exact Or.inl h0
    · exact Or.inr (sub_eq_zero.mp h1)
  have hμ_sum : Finset.sum Finset.univ μ = 1 := by
    have htr_eq : P.trace = (Matrix.diagonal ((RCLike.ofReal (K := ℂ)) ∘ μ)).trace := by
      rw [← hDiag, Matrix.trace_mul_cycle, hU_mul, Matrix.one_mul]
    rw [hTr, Matrix.trace_diagonal] at htr_eq
    have hre := congrArg Complex.re htr_eq
    simp only [Complex.one_re, Function.comp_apply, Complex.re_sum, Complex.ofReal_re] at hre
    exact hre.symm
  have hμ_nonneg : ∀ k : Fin d, 0 ≤ μ k := fun k => by
    rcases hμ_idem k with h0 | h1 <;> linarith
  have hex_k0 : ∃ k₀ : Fin d, μ k₀ = 1 := by
    by_contra hall
    push Not at hall
    have hall0 : ∀ k : Fin d, μ k = 0 := fun k => (hμ_idem k).resolve_right (hall k)
    rw [Finset.sum_eq_zero (fun k _ => hall0 k)] at hμ_sum
    norm_num at hμ_sum
  rcases hex_k0 with ⟨k₀, hk₀⟩
  have hμ_other : ∀ k : Fin d, k ≠ k₀ → μ k = 0 := by
    intro k hne
    rcases hμ_idem k with h0 | h1
    · exact h0
    · exfalso
      have hge2 : (2 : ℝ) ≤ Finset.sum Finset.univ μ := by
        have hsub : ({k, k₀} : Finset (Fin d)) ⊆ Finset.univ := Finset.subset_univ _
        have hle := Finset.sum_le_sum_of_subset_of_nonneg hsub (fun x _ _ => hμ_nonneg x)
        rw [Finset.sum_pair hne, h1, hk₀] at hle
        linarith
      linarith
  let v : Fin d → ℂ := fun i => U i k₀
  have hP_rank1 : ∀ i j : Fin d, P i j = v i * starRingEnd ℂ (v j) := by
    intro i j
    rw [hSpec, Matrix.mul_apply]
    have hterm : ∀ k : Fin d,
        (U * Matrix.diagonal ((RCLike.ofReal (K := ℂ)) ∘ μ)) i k * (Uᴴ) k j =
        if k = k₀ then v i * starRingEnd ℂ (v j) else 0 := by
      intro k
      rw [Matrix.mul_diagonal, Matrix.conjTranspose_apply, Function.comp_apply]
      change U i k * (μ k : ℂ) * starRingEnd ℂ (U j k) = _
      by_cases hk : k = k₀
      · subst hk; simp [v, hk₀]
      · simp [hk, hμ_other k hk]
    simp_rw [hterm]
    simp
  have hv_norm : complexNormSq v = 1 := by
    have h1 := congrArg (fun M : Matrix (Fin d) (Fin d) ℂ => M k₀ k₀) hU_mul'
    simp only [Matrix.mul_apply, Matrix.conjTranspose_apply, Matrix.one_apply_eq] at h1
    have hsum : Finset.sum Finset.univ (fun k : Fin d => (Complex.normSq (v k) : ℂ)) = 1 := by
      rw [← h1]
      apply Finset.sum_congr rfl
      intro k _
      dsimp [v]
      rw [Complex.normSq_eq_conj_mul_self]
    have hre := congrArg Complex.re hsum
    simp only [Complex.re_sum, Complex.ofReal_re, Complex.one_re] at hre
    exact hre
  have hv_inner : ∀ (p q : Fin d), complexInner v (whDisplace d p q v) = c p q := by
    intro p q
    rw [← trace_whMat_afkProjector hd_pos c p q]
    change complexInner v (whDisplace d p q v) = (whMat d p q * P).trace
    rw [← whMat_mulVec]
    unfold complexInner
    simp only [Matrix.trace, Matrix.diag_apply, Matrix.mul_apply, Matrix.mulVec, dotProduct, hP_rank1]
    simp_rw [Finset.mul_sum]
    apply Finset.sum_congr rfl
    intro k _
    apply Finset.sum_congr rfl
    intro l _
    ring
  refine ⟨v, hv_norm, fun p q hpq => ?_⟩
  rw [hv_inner p q]
  exact hc.2.1 p q hpq

-- ============================================================================
-- 3. 3D Kochen–Specker Contextuality: Minimal Graph & Sparse/Hub Equivalences
-- ============================================================================

private lemma ortho_rep_squareFree {n : ℕ} {G : SimpleGraph (Fin n)}
    (hrep : HasOrthogonalRep3D G) : SquareFreeGraph G := by
  rcases hrep with ⟨v, _, hcross, hadj⟩
  intro a b c d hac hbd ⟨hab, hbc, hcd, hda⟩
  have hAB : dot3 (v a) (v b) = 0 := hadj a b hab
  have hCB : dot3 (v c) (v b) = 0 := hadj c b hbc.symm
  have hAD : dot3 (v a) (v d) = 0 := hadj a d hda.symm
  have hCD : dot3 (v c) (v d) = 0 := hadj c d hcd
  have hAC_ne : cross3Sq (v a) (v c) ≠ 0 := hcross a c hac
  have hBD_ne : cross3Sq (v b) (v d) ≠ 0 := hcross b d hbd
  let u0 := v a 1 * v c 2 - v a 2 * v c 1
  let u1 := v a 2 * v c 0 - v a 0 * v c 2
  let u2 := v a 0 * v c 1 - v a 1 * v c 0
  let w0 := v b 1 * v d 2 - v b 2 * v d 1
  let w1 := v b 2 * v d 0 - v b 0 * v d 2
  let w2 := v b 0 * v d 1 - v b 1 * v d 0
  unfold dot3 at hAB hCB hAD hCD
  have hUB0 : u1 * v b 2 - u2 * v b 1 = 0 := by dsimp [u1, u2]; linear_combination v c 0 * hAB - v a 0 * hCB
  have hUB1 : u2 * v b 0 - u0 * v b 2 = 0 := by dsimp [u2, u0]; linear_combination v c 1 * hAB - v a 1 * hCB
  have hUB2 : u0 * v b 1 - u1 * v b 0 = 0 := by dsimp [u0, u1]; linear_combination v c 2 * hAB - v a 2 * hCB
  have hUD0 : u1 * v d 2 - u2 * v d 1 = 0 := by dsimp [u1, u2]; linear_combination v c 0 * hAD - v a 0 * hCD
  have hUD1 : u2 * v d 0 - u0 * v d 2 = 0 := by dsimp [u2, u0]; linear_combination v c 1 * hAD - v a 1 * hCD
  have hUD2 : u0 * v d 1 - u1 * v d 0 = 0 := by dsimp [u0, u1]; linear_combination v c 2 * hAD - v a 2 * hCD
  have hp00 : u0 * w0 = 0 := by dsimp [w0]; linear_combination v d 2 * hUB2 + v d 1 * hUB1 + v b 0 * hUD0
  have hp01 : u0 * w1 = 0 := by dsimp [w1]; linear_combination -v d 0 * hUB1 + v b 0 * hUD1
  have hp02 : u0 * w2 = 0 := by dsimp [w2]; linear_combination -v d 0 * hUB2 + v b 0 * hUD2
  have hp10 : u1 * w0 = 0 := by dsimp [w0]; linear_combination -v d 1 * hUB0 + v b 1 * hUD0
  have hp11 : u1 * w1 = 0 := by dsimp [w1]; linear_combination v d 0 * hUB0 + v d 2 * hUB2 + v b 1 * hUD1
  have hp12 : u1 * w2 = 0 := by dsimp [w2]; linear_combination -v d 1 * hUB2 + v b 1 * hUD2
  have hp20 : u2 * w0 = 0 := by dsimp [w0]; linear_combination -v d 2 * hUB0 + v b 2 * hUD0
  have hp21 : u2 * w1 = 0 := by dsimp [w1]; linear_combination -v d 2 * hUB1 + v b 2 * hUD1
  have hp22 : u2 * w2 = 0 := by dsimp [w2]; linear_combination v d 1 * hUB1 + v d 0 * hUB0 + v b 2 * hUD2
  have hprod_zero : cross3Sq (v a) (v c) * cross3Sq (v b) (v d) = 0 := by
    have hAC : cross3Sq (v a) (v c) = u0 ^ 2 + u1 ^ 2 + u2 ^ 2 := rfl
    have hBD : cross3Sq (v b) (v d) = w0 ^ 2 + w1 ^ 2 + w2 ^ 2 := rfl
    rw [hAC, hBD]
    have h00 : (u0 * w0) ^ 2 = 0 := by rw [hp00]; ring
    have h01 : (u0 * w1) ^ 2 = 0 := by rw [hp01]; ring
    have h02 : (u0 * w2) ^ 2 = 0 := by rw [hp02]; ring
    have h10 : (u1 * w0) ^ 2 = 0 := by rw [hp10]; ring
    have h11 : (u1 * w1) ^ 2 = 0 := by rw [hp11]; ring
    have h12 : (u1 * w2) ^ 2 = 0 := by rw [hp12]; ring
    have h20 : (u2 * w0) ^ 2 = 0 := by rw [hp20]; ring
    have h21 : (u2 * w1) ^ 2 = 0 := by rw [hp21]; ring
    have h22 : (u2 * w2) ^ 2 = 0 := by rw [hp22]; ring
    linear_combination h00 + h01 + h02 + h10 + h11 + h12 + h20 + h21 + h22
  exact mul_ne_zero hAC_ne hBD_ne hprod_zero

private lemma graphDeg_dichotomy {n : ℕ} (G : SimpleGraph (Fin n)) (v : Fin n) (k : ℕ) :
    graphDegLe G v k ∨ graphDegGe G v (k + 1) := by
  classical
  let Nv : Finset (Fin n) := Finset.univ.filter (fun w => G.Adj v w)
  by_cases h : Nv.card ≤ k
  · left
    intro S hS
    have hsub : S ⊆ Nv := fun w hw => Finset.mem_filter.mpr ⟨Finset.mem_univ w, hS w hw⟩
    exact le_trans (Finset.card_le_card hsub) h
  · right
    refine ⟨Nv, by omega, fun w hw => (Finset.mem_filter.mp hw).2⟩

private lemma minimal_ks_deg_ge_3 {n : ℕ} {G : SimpleGraph (Fin n)}
    (hNoCol : ¬ HasGraph010Coloring G)
    (hMin : ∀ m < n, ∀ H : SimpleGraph (Fin m), HasOrthogonalRep3D H → HasGraph010Coloring H)
    (hRep : HasOrthogonalRep3D G) :
    ∀ u : Fin n, graphDegGe G u 3 := by
  intro u
  rcases graphDeg_dichotomy G u 2 with hle2 | hge3
  · exfalso
    have hn_pos : 0 < n := Nat.zero_lt_of_lt u.isLt
    let m := n - 1
    have hmn : m < n := by omega
    let emb : Fin m → Fin n := fun i => if i.val < u.val then ⟨i.val, by omega⟩ else ⟨i.val + 1, by omega⟩
    have hemb_inj : Function.Injective emb := by
      intro a b hab
      dsimp [emb] at hab
      split_ifs at hab with ha hb hb
      · exact Fin.ext (by have := congrArg Fin.val hab; exact this)
      · exfalso; have := congrArg Fin.val hab; dsimp at this; omega
      · exfalso; have := congrArg Fin.val hab; dsimp at this; omega
      · exact Fin.ext (by have := congrArg Fin.val hab; dsimp at this; omega)
    have hemb_ne : ∀ i : Fin m, emb i ≠ u := by
      intro i hi
      dsimp [emb] at hi
      split_ifs at hi with hlt
      · have := congrArg Fin.val hi; dsimp at this; omega
      · have := congrArg Fin.val hi; dsimp at this; omega
    have hemb_surj : ∀ w : Fin n, w ≠ u → ∃ i : Fin m, emb i = w := by
      intro w hwu
      by_cases hlt : w.val < u.val
      · refine ⟨⟨w.val, by omega⟩, ?_⟩
        ext; dsimp [emb]; rw [if_pos hlt]
      · refine ⟨⟨w.val - 1, by omega⟩, ?_⟩
        have hwgt : u.val < w.val := by
          have : w.val ≠ u.val := fun h => hwu (Fin.ext h)
          omega
        ext; dsimp [emb]; rw [if_neg (by omega)]; change w.val - 1 + 1 = w.val; omega
    let H : SimpleGraph (Fin m) :=
      { Adj := fun i j => G.Adj (emb i) (emb j)
        symm := ⟨fun _ _ h => h.symm⟩
        loopless := ⟨fun i h => G.loopless.irrefl (emb i) h⟩ }
    have hHrep : HasOrthogonalRep3D H := by
      rcases hRep with ⟨v, hdot, hcross, hadj⟩
      refine ⟨fun i => v (emb i), fun i => hdot (emb i),
        fun i j hij => hcross _ _ (fun he => hij (hemb_inj he)),
        fun i j had => hadj _ _ had⟩
    rcases hMin m hmn H hHrep with ⟨cH, hcH_edge, hcH_tri⟩
    classical
    let cRest : Fin n → Bool := fun w =>
      if h : w = u then false
      else cH (Classical.choose (hemb_surj w h))
    have hcRest_emb : ∀ i : Fin m, cRest (emb i) = cH i := by
      intro i
      dsimp [cRest]
      rw [dif_neg (hemb_ne i)]
      congr 1
      exact hemb_inj (Classical.choose_spec (hemb_surj (emb i) (hemb_ne i)))
    have hcolor_u : ∃ b : Bool,
        let c : Fin n → Bool := fun w => if w = u then b else cRest w
        (∀ i j, G.Adj i j → c i = true ∨ c j = true) ∧
        (∀ i j k, G.Adj i j → G.Adj i k → G.Adj j k →
          c i = false ∨ c j = false ∨ c k = false) := by
      by_cases hall1 : ∀ w : Fin n, G.Adj u w → cRest w = true
      · refine ⟨false, ?_, ?_⟩
        · intro i j hij
          by_cases hiu : i = u
          · subst hiu
            right
            have hju : j ≠ i := hij.ne.symm
            simp [hju, hall1 j hij]
          · by_cases hju : j = u
            · subst hju
              left
              simp [hiu, hall1 i hij.symm]
            · simp only [hiu, hju, ↓reduceIte]
              rcases hemb_surj i hiu with ⟨i', rfl⟩
              rcases hemb_surj j hju with ⟨j', rfl⟩
              rw [hcRest_emb, hcRest_emb]
              exact hcH_edge i' j' hij
        · intro i j k hij hik hjk
          by_cases hiu : i = u
          · subst hiu; left; simp
          · by_cases hju : j = u
            · subst hju; right; left; simp
            · by_cases hku : k = u
              · subst hku; right; right; simp
              · simp only [hiu, hju, hku, ↓reduceIte]
                rcases hemb_surj i hiu with ⟨i', rfl⟩
                rcases hemb_surj j hju with ⟨j', rfl⟩
                rcases hemb_surj k hku with ⟨k', rfl⟩
                rw [hcRest_emb, hcRest_emb, hcRest_emb]
                exact hcH_tri i' j' k' hij hik hjk
      · push Not at hall1
        rcases hall1 with ⟨w₀, huw₀, hcw₀⟩
        have hcw₀_false : cRest w₀ = false := Bool.eq_false_iff.mpr hcw₀
        refine ⟨true, ?_, ?_⟩
        · intro i j hij
          by_cases hiu : i = u
          · subst hiu; left; simp
          · by_cases hju : j = u
            · subst hju; right; simp
            · simp only [hiu, hju, ↓reduceIte]
              rcases hemb_surj i hiu with ⟨i', rfl⟩
              rcases hemb_surj j hju with ⟨j', rfl⟩
              rw [hcRest_emb, hcRest_emb]
              exact hcH_edge i' j' hij
        · intro i j k hij hik hjk
          have htri_u : ∀ a b : Fin n, G.Adj u a → G.Adj u b → G.Adj a b →
              cRest a = false ∨ cRest b = false := by
            intro a b hua hub hab
            have hne_ab : a ≠ b := hab.ne
            by_cases haw : a = w₀
            · left; rwa [haw]
            · by_cases hbw : b = w₀
              · right; rwa [hbw]
              · exfalso
                let S : Finset (Fin n) := {a, b, w₀}
                have hScard : S.card = 3 := by
                  dsimp [S]
                  rw [Finset.card_insert_of_notMem, Finset.card_pair hbw]
                  simp [hne_ab, haw]
                have hSadj : ∀ x ∈ S, G.Adj u x := by
                  intro x hx
                  simp only [S, Finset.mem_insert, Finset.mem_singleton] at hx
                  rcases hx with rfl | rfl | rfl
                  · exact hua
                  · exact hub
                  · exact huw₀
                have hle := hle2 S hSadj
                omega
          by_cases hiu : i = u
          · subst hiu
            have hju : j ≠ i := hij.ne.symm
            have hku : k ≠ i := hik.ne.symm
            simp only [hju, hku, ↓reduceIte]
            rcases htri_u j k hij hik hjk with hj | hk
            · exact Or.inr (Or.inl hj)
            · exact Or.inr (Or.inr hk)
          · by_cases hju : j = u
            · subst hju
              have hku : k ≠ j := hjk.ne.symm
              simp only [hiu, hku, ↓reduceIte]
              rcases htri_u i k hij.symm hjk hik with hi | hk
              · exact Or.inl hi
              · exact Or.inr (Or.inr hk)
            · by_cases hku : k = u
              · subst hku
                simp only [hiu, hju, ↓reduceIte]
                rcases htri_u i j hik.symm hjk.symm hij with hi | hj
                · exact Or.inl hi
                · exact Or.inr (Or.inl hj)
              · simp only [hiu, hju, hku, ↓reduceIte]
                rcases hemb_surj i hiu with ⟨i', rfl⟩
                rcases hemb_surj j hju with ⟨j', rfl⟩
                rcases hemb_surj k hku with ⟨k', rfl⟩
                rw [hcRest_emb, hcRest_emb, hcRest_emb]
                exact hcH_tri i' j' k' hij hik hjk
    rcases hcolor_u with ⟨b, hcol⟩
    exact hNoCol ⟨fun w => if w = u then b else cRest w, hcol⟩
  · exact hge3

/-- Exact bidirectional equivalence between `NoKSSet3DLe N` (vector systems in `ℝ^3`) and the
    absence of minimal 3D-embeddable KS graphs of order `≤ N`. -/
theorem ks3d_minimal_graph_equiv :
    ∀ (N : ℕ), NoKSSet3DLe N ↔
      (∀ n : ℕ, n ≤ N → ∀ G : SimpleGraph (Fin n), ¬ IsMinimalEmbeddableKSGraph n G) := by
  intro N
  constructor
  · intro hNo n hn G ⟨hNoCol, _, ⟨v, hdot, hcross, hadj⟩, _⟩
    apply hNo n hn v
    refine ⟨hdot, hcross, ?_⟩
    rintro ⟨c, hc1, hc2⟩
    apply hNoCol
    refine ⟨c, fun i j hij => hc1 i j hij.ne (hadj i j hij),
      fun i j k hij hik hjk => hc2 i j k hij.ne hik.ne hjk.ne
        (hadj i j hij) (hadj i k hik) (hadj j k hjk)⟩
  · intro hNoG n hn v ⟨hdot, hcross, hNoCol⟩
    let G₀ : SimpleGraph (Fin n) :=
      { Adj := fun i j => i ≠ j ∧ dot3 (v i) (v j) = 0
        symm := ⟨fun i j ⟨hne, hd⟩ => ⟨hne.symm, by unfold dot3 at hd ⊢; linarith⟩⟩
        loopless := ⟨fun i ⟨h, _⟩ => h rfl⟩ }
    have hG₀_rep : HasOrthogonalRep3D G₀ := ⟨v, hdot, hcross, fun _ _ h => h.2⟩
    have hG₀_nocol : ¬ HasGraph010Coloring G₀ := by
      rintro ⟨c, hc1, hc2⟩
      apply hNoCol
      exact ⟨c, fun i j hij hd => hc1 i j ⟨hij, hd⟩,
        fun i j k hij hik hjk h1 h2 h3 => hc2 i j k ⟨hij, h1⟩ ⟨hik, h2⟩ ⟨hjk, h3⟩⟩
    classical
    have hex : ∃ m : ℕ, ∃ H : SimpleGraph (Fin m), HasOrthogonalRep3D H ∧ ¬ HasGraph010Coloring H :=
      ⟨n, G₀, hG₀_rep, hG₀_nocol⟩
    let m := Nat.find hex
    obtain ⟨H, hHrep, hHnocol⟩ := Nat.find_spec hex
    have hm_le : m ≤ n := Nat.find_min' hex ⟨G₀, hG₀_rep, hG₀_nocol⟩
    have hMin : ∀ m' < m, ∀ H' : SimpleGraph (Fin m'),
        HasOrthogonalRep3D H' → HasGraph010Coloring H' := by
      intro m' hm' H' hrep'
      by_contra hnocol'
      exact Nat.find_min hex hm' ⟨H', hrep', hnocol'⟩
    have hMinimal : IsMinimalEmbeddableKSGraph m H :=
      ⟨hHnocol, ortho_rep_squareFree hHrep, hHrep, minimal_ks_deg_ge_3 hHnocol hMin hHrep⟩
    exact hNoG m (le_trans hm_le hn) H hMinimal

/-- Exact bidirectional sparse/hub decomposition of the 3D Kochen–Specker lower-bound search
    at every order threshold `N` (including `N = 25` and `N = 30`). -/
theorem ks3d_sparse_hub_iff :
    ∀ (N : ℕ), (KS3D_MaxDegLe5 N ∧ KS3D_MaxDegGe6 N) ↔ NoKSSet3DLe N := by
  intro N
  rw [ks3d_minimal_graph_equiv N]
  constructor
  · rintro ⟨hLe5, hGe6⟩ n hn G hMin
    by_cases hhub : ∃ v : Fin n, graphDegGe G v 6
    · exact hGe6 n hn G hMin hhub
    · push Not at hhub
      apply hLe5 n hn G hMin
      intro v
      rcases graphDeg_dichotomy G v 5 with hle5 | hge6
      · exact hle5
      · exact False.elim (hhub v hge6)
  · intro hNo
    exact ⟨fun n hn G hMin _ => hNo n hn G hMin,
           fun n hn G hMin _ => hNo n hn G hMin⟩

/-- Master conjunction bundling all Track 7 physics frontier upward reductions. -/
def statementProp : Prop :=
  (BoundedComplexAffineVarietyIsFinite →
    (∀ m : Fin 6 → ℝ, (∀ i : Fin 6, 0 < m i) → NoComplexSingularSeqAK6 m) →
    Smale6Parent) ∧
  (∀ d : ℕ, 2 ≤ d → (∃ v : Fin d → ℂ, IsWHFiducial d v) →
    (∃ ψ : Fin (d * d) → Fin d → ℂ, IsSicPovm d ψ)) ∧
  (∀ d : ℕ, 2 ≤ d → (∃ c : Fin d → Fin d → ℂ, IsAFKOverlapMatrix d c) →
    (∃ v : Fin d → ℂ, IsWHFiducial d v)) ∧
  (∀ N : ℕ, NoKSSet3DLe N ↔
    (∀ n : ℕ, n ≤ N → ∀ G : SimpleGraph (Fin n), ¬ IsMinimalEmbeddableKSGraph n G)) ∧
  (∀ N : ℕ, (KS3D_MaxDegLe5 N ∧ KS3D_MaxDegGe6 N) ↔ NoKSSet3DLe N)

theorem proof : statementProp :=
  ⟨ak_complex_no_singular_implies_smale6,
   wh_fiducial_implies_sic_povm,
   afk_overlap_implies_wh_fiducial,
   ks3d_minimal_graph_equiv,
   ks3d_sparse_hub_iff⟩
