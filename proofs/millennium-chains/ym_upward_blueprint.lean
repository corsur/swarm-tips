-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Analysis.SpecialFunctions.ExpDeriv
import Mathlib.Analysis.SpecialFunctions.Log.Basic
import Mathlib.Tactic.FinCases
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Ring
import SwarmProofs.Chains.YangMills.Defs.V1

/-!
# Master Blueprint Verification: 4D `SU(2)` Lattice Yang–Mills Stage A1 & Upward Reductions

Zero-`sorry` Lean 4 kernel verification for Track 3:
1. **Master Theorem A1 (`ym_stage_a1_dobrushin_master`)**:
   `YM_SC1_SingleLinkTV → YM_SC2_DobrushinCovariance → YM_SC3_PlaquetteGraphNeumann →
    YM_SC4_PlaquetteBounds → YMStrongCouplingGap`
   with explicit strong-coupling threshold `β₀ = 1 / 100`, Dobrushin contraction factor
   `α(β) = 18 (1 - e^{-4β}) ≤ 0.72 < 1`, explicit mass gap `m(β) = log(1 / α(β)) / 2 > 0`,
   and explicit prefactor `C(β) = 64 · exp(2 m(β)) / (1 - α(β)) > 0`.
2. **Stage A2 Upward Engines**:
   - `ym_block_dobrushin_implies_beta10 : YMBlockDobrushinEngine → YMBlockDobrushin 10 → YMBeta10Gap`
   - `ym_block_dobrushin_implies_uniform : YMBlockDobrushinEngine → (∀ β > 0, YMBlockDobrushin β) → YMUniformGap`
   - `ym_time_axis_implies_beta10 : YMTimeAxisEngine → YMTimeAxisGapAt 10 → YMBeta10Gap`
3. **Exact Conjunctive Partition (`ym_strong_plus_weak_iff_uniform`)**:
   `((∀ β, 0 < β → β ≤ 1 / 100 → YMUniformGapAt β) ∧ (∀ β, 1 / 100 < β → YMUniformGapAt β)) ↔ YMUniformGap`.
-/

private lemma shiftLat4_comm (L : ℕ) (x : Lat4 L) (μ ν : Fin 4) :
    shiftLat4 L (shiftLat4 L x μ) ν = shiftLat4 L (shiftLat4 L x ν) μ := by
  fin_cases μ <;> fin_cases ν <;> rfl

private lemma shiftBackLat4_shiftLat4 (L : ℕ) (x : Lat4 L) (μ : Fin 4) :
    shiftBackLat4 L (shiftLat4 L x μ) μ = x := by
  have hmod : ∀ a : ℕ, a < L → ((a + 1) % L + L - 1) % L = a := by
    intro a ha
    by_cases h : a + 1 = L
    · have : (a + 1) % L = 0 := by rw [h, Nat.mod_self]
      rw [this]
      simp only [Nat.zero_add]
      have hLa : L - 1 = a := by omega
      rw [hLa]
      exact Nat.mod_eq_of_lt ha
    · have hlt : a + 1 < L := by omega
      rw [Nat.mod_eq_of_lt hlt]
      have : a + 1 + L - 1 = a + L := by omega
      rw [this, Nat.add_mod_right, Nat.mod_eq_of_lt ha]
  fin_cases μ
  · cases x with | mk x0 r => cases r with | mk x1 r => cases r with | mk x2 x3 =>
      simp only [shiftLat4, shiftBackLat4]
      congr 1; apply Fin.ext; exact hmod x0.val x0.isLt
  · cases x with | mk x0 r => cases r with | mk x1 r => cases r with | mk x2 x3 =>
      simp only [shiftLat4, shiftBackLat4]
      congr 1; congr 1; apply Fin.ext; exact hmod x1.val x1.isLt
  · cases x with | mk x0 r => cases r with | mk x1 r => cases r with | mk x2 x3 =>
      simp only [shiftLat4, shiftBackLat4]
      congr 1; congr 1; congr 1; apply Fin.ext; exact hmod x2.val x2.isLt
  · cases x with | mk x0 r => cases r with | mk x1 r => cases r with | mk x2 x3 =>
      simp only [shiftLat4, shiftBackLat4]
      congr 1; congr 1; congr 1; apply Fin.ext; exact hmod x3.val x3.isLt

private def plaqNeighborCandidates (L : ℕ) (e : Edge4 L) : Finset (Edge4 L) :=
  let x := e.1
  let μ := e.2
  (Finset.univ.erase μ).biUnion fun ν =>
    {(shiftLat4 L x μ, ν), (shiftLat4 L x ν, μ), (x, ν),
     (shiftLat4 L (shiftBackLat4 L x ν) μ, ν), (shiftBackLat4 L x ν, μ), (shiftBackLat4 L x ν, ν)}

private lemma plaqNeighborCandidates_card_le (L : ℕ) (e : Edge4 L) :
    (plaqNeighborCandidates L e).card ≤ 18 := by
  unfold plaqNeighborCandidates
  calc
    ((Finset.univ.erase e.2).biUnion _).card
        ≤ Finset.sum (Finset.univ.erase e.2) (fun ν =>
            ({(shiftLat4 L e.1 e.2, ν), (shiftLat4 L e.1 ν, e.2), (e.1, ν),
              (shiftLat4 L (shiftBackLat4 L e.1 ν) e.2, ν), (shiftBackLat4 L e.1 ν, e.2),
              (shiftBackLat4 L e.1 ν, ν)} : Finset (Edge4 L)).card) := Finset.card_biUnion_le
    _ ≤ Finset.sum (Finset.univ.erase e.2) (fun _ => 6) := by
          refine Finset.sum_le_sum fun ν _ => ?_
          exact le_trans (Finset.card_insert_le _ _) (Nat.succ_le_succ
            (le_trans (Finset.card_insert_le _ _) (Nat.succ_le_succ
            (le_trans (Finset.card_insert_le _ _) (Nat.succ_le_succ
            (le_trans (Finset.card_insert_le _ _) (Nat.succ_le_succ
            (le_trans (Finset.card_insert_le _ _) (Nat.succ_le_succ (by simp))))))))))
    _ = (Finset.univ.erase e.2).card * 6 := by simp
    _ = 18 := by
          rw [Finset.card_erase_of_mem (Finset.mem_univ _), Finset.card_fin]

private lemma sharesPlaquette_mem_candidates (L : ℕ) (e e' : Edge4 L)
    (h : SharesPlaquette L e e') : e' ∈ plaqNeighborCandidates L e := by
  rcases h with ⟨hne, p, a, b, hab, he, he'⟩
  have hne_ab : a ≠ b := fun hEq => by subst hEq; exact lt_irrefl _ hab
  unfold plaqLinks at he he'
  simp only [Finset.mem_insert, Finset.mem_singleton] at he he'
  unfold plaqNeighborCandidates
  rw [Finset.mem_biUnion]
  rcases he with rfl | rfl | rfl | rfl
  · refine ⟨b, Finset.mem_erase.mpr ⟨hne_ab.symm, Finset.mem_univ _⟩, ?_⟩
    rcases he' with rfl | rfl | rfl | rfl
    · exact absurd rfl hne
    · simp
    · simp
    · simp
  · refine ⟨a, Finset.mem_erase.mpr ⟨hne_ab, Finset.mem_univ _⟩, ?_⟩
    have hp : shiftBackLat4 L (shiftLat4 L p a) a = p := shiftBackLat4_shiftLat4 L p a
    rcases he' with rfl | rfl | rfl | rfl
    · simp [hp]
    · exact absurd rfl hne
    · simp [hp, shiftLat4_comm L p a b]
    · simp [hp]
  · refine ⟨b, Finset.mem_erase.mpr ⟨hne_ab.symm, Finset.mem_univ _⟩, ?_⟩
    have hp : shiftBackLat4 L (shiftLat4 L p b) b = p := shiftBackLat4_shiftLat4 L p b
    rcases he' with rfl | rfl | rfl | rfl
    · simp [hp]
    · simp [hp]
    · exact absurd rfl hne
    · simp [hp]
  · refine ⟨a, Finset.mem_erase.mpr ⟨hne_ab, Finset.mem_univ _⟩, ?_⟩
    rcases he' with rfl | rfl | rfl | rfl
    · simp
    · simp
    · simp
    · exact absurd rfl hne

private lemma torusDist1D_mod_eq {L u v : ℕ} (hu : u < L) (hv : v < L) :
    (u + L - v) % L = if u = v then 0 else if v < u then u - v else u + L - v := by
  by_cases heq : u = v
  · subst heq
    simp only [↓reduceIte]
    have : u + L - u = L := by omega
    rw [this, Nat.mod_self]
  · simp only [heq, ↓reduceIte]
    by_cases hlt : v < u
    · simp only [hlt, ↓reduceIte]
      have : u + L - v = (u - v) + L := by omega
      rw [this, Nat.add_mod_right, Nat.mod_eq_of_lt (by omega)]
    · simp only [hlt, ↓reduceIte]
      exact Nat.mod_eq_of_lt (by omega)

private lemma torusDist1D_eq_min {L u v : ℕ} (hu : u < L) (hv : v < L) :
    torusDist1D L u v =
      if v ≤ u then min (u - v) (L - (u - v)) else min (v - u) (L - (v - u)) := by
  unfold torusDist1D
  rw [torusDist1D_mod_eq hu hv, torusDist1D_mod_eq hv hu]
  by_cases h1 : u = v
  · subst h1; simp
  · by_cases h2 : v < u
    · have hle : v ≤ u := le_of_lt h2
      have hnot : ¬ (u < v) := by omega
      have hne' : v ≠ u := Ne.symm h1
      simp only [h1, hne', h2, hnot, hle, ↓reduceIte]
      have : v + L - u = L - (u - v) := by omega
      rw [this]
    · have hnot : ¬ (v ≤ u) := by omega
      have hlt : u < v := by omega
      have hne' : v ≠ u := Ne.symm h1
      simp only [h1, hne', h2, hlt, hnot, ↓reduceIte]
      have : u + L - v = L - (v - u) := by omega
      rw [this, min_comm]

private lemma torusDist1D_triangle {L a b c : ℕ} (ha : a < L) (hb : b < L) (hc : c < L) :
    torusDist1D L a c ≤ torusDist1D L a b + torusDist1D L b c := by
  rw [torusDist1D_eq_min ha hc, torusDist1D_eq_min ha hb, torusDist1D_eq_min hb hc]
  by_cases h1 : b ≤ a <;> by_cases h2 : c ≤ b <;> by_cases h3 : c ≤ a <;>
    simp only [h1, h2, h3, ↓reduceIte] <;> omega

private lemma torusDist4_symm (L : ℕ) (x y : Lat4 L) :
    torusDist4 L x y = torusDist4 L y x := by
  unfold torusDist4 torusDist1D
  simp only [min_comm]

private lemma torusDist4_triangle (L : ℕ) (x y z : Lat4 L) :
    torusDist4 L x z ≤ torusDist4 L x y + torusDist4 L y z := by
  unfold torusDist4
  have h1 := torusDist1D_triangle x.1.isLt y.1.isLt z.1.isLt
  have h2 := torusDist1D_triangle x.2.1.isLt y.2.1.isLt z.2.1.isLt
  have h3 := torusDist1D_triangle x.2.2.1.isLt y.2.2.1.isLt z.2.2.1.isLt
  have h4 := torusDist1D_triangle x.2.2.2.isLt y.2.2.2.isLt z.2.2.2.isLt
  omega

private lemma plaqLinks_card_le_four (L : ℕ) (x : Lat4 L) (μ ν : Fin 4) :
    (plaqLinks L x μ ν).card ≤ 4 := by
  unfold plaqLinks
  exact le_trans (Finset.card_insert_le _ _) (Nat.succ_le_succ
    (le_trans (Finset.card_insert_le _ _) (Nat.succ_le_succ
    (le_trans (Finset.card_insert_le _ _) (Nat.succ_le_succ (by simp))))))

/-- Master Theorem A1 (Osterwalder–Seiler Strong-Coupling Uniform Mass Gap via Dobrushin):
    Combines SC1 (Single-Link TV), SC2 (Dobrushin–Föllmer Covariance), SC3 (Plaquette-Graph
    Neumann Series), and SC4 (Plaquette Bounds) to prove `YMStrongCouplingGap` at explicit
    threshold `β₀ = 1 / 100` (`α(β) = 18 (1 - e^{-4β}) ≤ 0.72 < 1`). -/
theorem ym_stage_a1_dobrushin_master :
    YM_SC1_SingleLinkTV →
    YM_SC2_DobrushinCovariance →
    YM_SC3_PlaquetteGraphNeumann →
    YM_SC4_PlaquetteBounds →
    YMStrongCouplingGap := by
  intro hSC1 hSC2 hSC3 hSC4
  refine ⟨1 / 100, by norm_num, ?_⟩
  intro β hβ_pos hβ_le
  set r : ℝ := 1 - Real.exp (-4 * β) with hr_def
  have hexp_lt : Real.exp (-4 * β) < 1 := by
    rw [Real.exp_lt_one_iff]
    linarith
  have hr_pos : 0 < r := by linarith
  have hexp_ge : 1 - 4 * β ≤ Real.exp (-4 * β) := by
    have h := Real.add_one_le_exp (-4 * β)
    linarith
  have hr_le : r ≤ 4 * β := by linarith
  set α : ℝ := 18 * r with hα_def
  have hα_pos : 0 < α := by linarith
  have hα_le : α ≤ 72 / 100 := by linarith
  have hα_lt_one : α < 1 := by linarith
  have hinv_gt_one : 1 < 1 / α := by
    rw [one_lt_div hα_pos]
    exact hα_lt_one
  set m : ℝ := Real.log (1 / α) / 2 with hm_def
  have hm_pos : 0 < m := by
    have hlog_pos : 0 < Real.log (1 / α) := Real.log_pos hinv_gt_one
    linarith
  set C : ℝ := 64 * Real.exp (2 * m) / (1 - α) with hC_def
  have hC_pos : 0 < C := by
    have h1 : 0 < 1 - α := by linarith
    have h2 : 0 < Real.exp (2 * m) := Real.exp_pos _
    positivity
  refine ⟨C, m, hC_pos, hm_pos, ?_⟩
  intro L hL x y μ ν hμν
  have hrow : ∀ e : Edge4 L, Finset.sum Finset.univ (fun e' => dobrushinCoeff L β e e') ≤ α := by
    intro e
    have hsplit : Finset.sum Finset.univ (fun e' => dobrushinCoeff L β e e') =
        Finset.sum (plaqNeighborCandidates L e) (fun e' => dobrushinCoeff L β e e') := by
      symm
      refine Finset.sum_subset (Finset.subset_univ _) ?_
      intro e' _ hnot
      have hns : ¬ SharesPlaquette L e e' := fun hs =>
        hnot (sharesPlaquette_mem_candidates L e e' hs)
      exact (hSC1 L hL β hβ_pos e e').2.1 hns
    rw [hsplit]
    calc
      Finset.sum (plaqNeighborCandidates L e) (fun e' => dobrushinCoeff L β e e')
          ≤ Finset.sum (plaqNeighborCandidates L e) (fun _ => r) := by
            refine Finset.sum_le_sum fun e' _ => ?_
            by_cases hs : SharesPlaquette L e e'
            · exact (hSC1 L hL β hβ_pos e e').2.2 hs
            · rw [(hSC1 L hL β hβ_pos e e').2.1 hs]
              exact le_of_lt hr_pos
      _ = ((plaqNeighborCandidates L e).card : ℝ) * r := by simp
      _ ≤ (18 : ℝ) * r := by
            have hc : ((plaqNeighborCandidates L e).card : ℝ) ≤ (18 : ℝ) := by
              exact_mod_cast plaqNeighborCandidates_card_le L e
            exact mul_le_mul_of_nonneg_right hc (le_of_lt hr_pos)
      _ = α := rfl
  obtain ⟨hx_bd, hx_supp, hx_osc, hx_dist⟩ := hSC4 L hL x μ ν hμν
  obtain ⟨hy_bd, hy_supp, hy_osc, hy_dist⟩ := hSC4 L hL y μ ν hμν
  have hcov := hSC2 L hL β α hβ_pos hα_pos hα_lt_one hrow
    (fun U => plaqObs L U x μ ν) (fun U => plaqObs L U y μ ν) hx_bd hy_bd
  have hneum : ∀ e e' : Edge4 L,
      neumannSeries (dobrushinCoeff L β) e e' ≤
        (1 / (1 - α)) * Real.exp (-m * (torusDist4 L e.1 e'.1 : ℝ)) := by
    intro e e'
    exact hSC3 L hL (dobrushinCoeff L β) r hr_pos hα_lt_one
      (fun a b => (hSC1 L hL β hβ_pos a b).1)
      (fun a b => (hSC1 L hL β hβ_pos a b).2.1)
      (fun a b => (hSC1 L hL β hβ_pos a b).2.2) e e'
  have hosc_nonneg : ∀ (z : Lat4 L) (e : Edge4 L),
      0 ≤ linkOsc L (fun U => plaqObs L U z μ ν) e := by
    intro z e
    unfold linkOsc
    refine le_csSup ?_ ⟨fun _ => 1, 1, 1, by simp⟩
    refine ⟨2, ?_⟩
    rintro _ ⟨U, g₁, g₂, rfl⟩
    have h1 := (hSC4 L hL z μ ν hμν).1 (Function.update U e g₁)
    have h2 := (hSC4 L hL z μ ν hμν).1 (Function.update U e g₂)
    have htri := abs_sub (plaqObs L (Function.update U e g₁) z μ ν)
      (plaqObs L (Function.update U e g₂) z μ ν)
    linarith
  have hneum_nonneg : ∀ e e' : Edge4 L, 0 ≤ neumannSeries (dobrushinCoeff L β) e e' := by
    intro e e'
    unfold neumannSeries
    refine tsum_nonneg fun k => ?_
    induction k generalizing e with
    | zero =>
      simp only [matPow]
      split_ifs <;> norm_num
    | succ k ih =>
      simp only [matPow]
      refine Finset.sum_nonneg fun l _ =>
        mul_nonneg (hSC1 L hL β hβ_pos e l).1 (ih l)
  have hsum_eq :
      Finset.sum Finset.univ (fun e : Edge4 L =>
        Finset.sum Finset.univ (fun e' : Edge4 L =>
          linkOsc L (fun U => plaqObs L U x μ ν) e *
          neumannSeries (dobrushinCoeff L β) e e' *
          linkOsc L (fun U => plaqObs L U y μ ν) e')) =
      Finset.sum (plaqLinks L x μ ν) (fun e : Edge4 L =>
        Finset.sum (plaqLinks L y μ ν) (fun e' : Edge4 L =>
          linkOsc L (fun U => plaqObs L U x μ ν) e *
          neumannSeries (dobrushinCoeff L β) e e' *
          linkOsc L (fun U => plaqObs L U y μ ν) e')) := by
    symm
    rw [Finset.sum_subset (Finset.subset_univ _)]
    · refine Finset.sum_congr rfl fun e _ => ?_
      rw [Finset.sum_subset (Finset.subset_univ _)]
      intro e' _ hnot
      rw [hy_supp e' hnot, mul_zero]
    · intro e _ hnot
      refine Finset.sum_eq_zero fun e' _ => ?_
      rw [hx_supp e hnot, zero_mul, zero_mul]
  rw [hsum_eq] at hcov
  have hterm : ∀ e ∈ plaqLinks L x μ ν, ∀ e' ∈ plaqLinks L y μ ν,
      linkOsc L (fun U => plaqObs L U x μ ν) e *
        neumannSeries (dobrushinCoeff L β) e e' *
        linkOsc L (fun U => plaqObs L U y μ ν) e' ≤
      4 * (Real.exp (2 * m) / (1 - α)) * Real.exp (-m * (torusDist4 L x y : ℝ)) := by
    intro e he e' he'
    have htri1 : torusDist4 L x y ≤ torusDist4 L x e.1 + torusDist4 L e.1 y :=
      torusDist4_triangle L x e.1 y
    have htri2 : torusDist4 L e.1 y ≤ torusDist4 L e.1 e'.1 + torusDist4 L e'.1 y :=
      torusDist4_triangle L e.1 e'.1 y
    have hd1 : torusDist4 L x e.1 ≤ 1 := hx_dist e he
    have hd2 : torusDist4 L e'.1 y ≤ 1 := by
      rw [torusDist4_symm]
      exact hy_dist e' he'
    have hd_nat : torusDist4 L x y ≤ torusDist4 L e.1 e'.1 + 2 := by omega
    have hd_real : (torusDist4 L x y : ℝ) ≤ (torusDist4 L e.1 e'.1 : ℝ) + 2 := by
      exact_mod_cast hd_nat
    have hexp_shift :
        Real.exp (-m * (torusDist4 L e.1 e'.1 : ℝ)) ≤
          Real.exp (2 * m) * Real.exp (-m * (torusDist4 L x y : ℝ)) := by
      rw [← Real.exp_add]
      apply Real.exp_le_exp.mpr
      nlinarith
    have h1 : 0 < 1 - α := by linarith
    have hD : neumannSeries (dobrushinCoeff L β) e e' ≤
        (Real.exp (2 * m) / (1 - α)) * Real.exp (-m * (torusDist4 L x y : ℝ)) := by
      calc
        neumannSeries (dobrushinCoeff L β) e e'
            ≤ (1 / (1 - α)) * Real.exp (-m * (torusDist4 L e.1 e'.1 : ℝ)) := hneum e e'
        _ ≤ (1 / (1 - α)) * (Real.exp (2 * m) * Real.exp (-m * (torusDist4 L x y : ℝ))) :=
              mul_le_mul_of_nonneg_left hexp_shift (by positivity)
        _ = (Real.exp (2 * m) / (1 - α)) * Real.exp (-m * (torusDist4 L x y : ℝ)) := by ring
    have hx0 := hosc_nonneg x e
    have hy0 := hosc_nonneg y e'
    have hD0 := hneum_nonneg e e'
    have hprod1 : linkOsc L (fun U => plaqObs L U x μ ν) e *
        neumannSeries (dobrushinCoeff L β) e e' ≤
        2 * ((Real.exp (2 * m) / (1 - α)) * Real.exp (-m * (torusDist4 L x y : ℝ))) :=
      mul_le_mul (hx_osc e) hD hD0 (by norm_num)
    have hprod2 := mul_le_mul hprod1 (hy_osc e') hy0 (by positivity)
    linarith
  have hbound :
      Finset.sum (plaqLinks L x μ ν) (fun e =>
        Finset.sum (plaqLinks L y μ ν) (fun e' =>
          linkOsc L (fun U => plaqObs L U x μ ν) e *
          neumannSeries (dobrushinCoeff L β) e e' *
          linkOsc L (fun U => plaqObs L U y μ ν) e')) ≤
      C * Real.exp (-m * (torusDist4 L x y : ℝ)) := by
    let B : ℝ := 4 * (Real.exp (2 * m) / (1 - α)) * Real.exp (-m * (torusDist4 L x y : ℝ))
    have hB_nn : 0 ≤ B := by
      have : 0 < 1 - α := by linarith
      positivity
    calc
      Finset.sum (plaqLinks L x μ ν) (fun e =>
        Finset.sum (plaqLinks L y μ ν) (fun e' =>
          linkOsc L (fun U => plaqObs L U x μ ν) e *
          neumannSeries (dobrushinCoeff L β) e e' *
          linkOsc L (fun U => plaqObs L U y μ ν) e'))
          ≤ Finset.sum (plaqLinks L x μ ν) (fun _ =>
              Finset.sum (plaqLinks L y μ ν) (fun _ => B)) := by
            refine Finset.sum_le_sum fun e he => Finset.sum_le_sum fun e' he' => hterm e he e' he'
      _ = ((plaqLinks L x μ ν).card : ℝ) * (((plaqLinks L y μ ν).card : ℝ) * B) := by
            simp
      _ ≤ 4 * (4 * B) := by
            have hcx : ((plaqLinks L x μ ν).card : ℝ) ≤ 4 := by
              exact_mod_cast plaqLinks_card_le_four L x μ ν
            have hcy : ((plaqLinks L y μ ν).card : ℝ) ≤ 4 := by
              exact_mod_cast plaqLinks_card_le_four L y μ ν
            have hinner : ((plaqLinks L y μ ν).card : ℝ) * B ≤ 4 * B :=
              mul_le_mul_of_nonneg_right hcy hB_nn
            exact mul_le_mul hcx hinner (by positivity) (by norm_num)
      _ = C * Real.exp (-m * (torusDist4 L x y : ℝ)) := by
            simp only [B, hC_def]
            ring
  exact le_trans hcov hbound

/-- Stage A2 Upward Reduction 1: Dobrushin–Shlosman Engine + `DS(R)` at `β = 10` implies `YMBeta10Gap`. -/
theorem ym_block_dobrushin_implies_beta10 :
    YMBlockDobrushinEngine → YMBlockDobrushin (10 : ℝ) → YMBeta10Gap :=
  fun hEngine hDS10 => hEngine 10 (by norm_num) hDS10

/-- Stage A2 Upward Reduction 2: Dobrushin–Shlosman Engine + universal `DS(R)` implies `YMUniformGap`. -/
theorem ym_block_dobrushin_implies_uniform :
    YMBlockDobrushinEngine → (∀ β : ℝ, 0 < β → YMBlockDobrushin β) → YMUniformGap :=
  fun hEngine hAll β hβ => hEngine β hβ (hAll β hβ)

/-- Stage A2 Upward Reduction 3: Time-Axis Engine + `YMTimeAxisGapAt 10` implies `YMBeta10Gap`. -/
theorem ym_time_axis_implies_beta10 :
    YMTimeAxisEngine → YMTimeAxisGapAt (10 : ℝ) → YMBeta10Gap :=
  fun hEngine hTA10 => hEngine 10 (by norm_num) hTA10

/-- Exact Conjunctive Partition of `YMUniformGap` at strong-coupling threshold `β₀ = 1 / 100`. -/
theorem ym_strong_plus_weak_iff_uniform :
    ((∀ β : ℝ, 0 < β → β ≤ 1 / 100 → YMUniformGapAt β) ∧
     (∀ β : ℝ, 1 / 100 < β → YMUniformGapAt β)) ↔ YMUniformGap := by
  constructor
  · rintro ⟨hStrong, hWeak⟩ β hβ
    by_cases h : β ≤ 1 / 100
    · exact hStrong β hβ h
    · exact hWeak β (lt_of_not_ge h)
  · intro hAll
    exact ⟨fun β hβ _ => hAll β hβ, fun β hβ => hAll β (by linarith)⟩

/-- Combined Master Blueprint Statement for Track 3. -/
def statementProp : Prop :=
  (YM_SC1_SingleLinkTV → YM_SC2_DobrushinCovariance →
    YM_SC3_PlaquetteGraphNeumann → YM_SC4_PlaquetteBounds → YMStrongCouplingGap) ∧
  (YMBlockDobrushinEngine → YMBlockDobrushin (10 : ℝ) → YMBeta10Gap) ∧
  (YMBlockDobrushinEngine → (∀ β : ℝ, 0 < β → YMBlockDobrushin β) → YMUniformGap) ∧
  (YMTimeAxisEngine → YMTimeAxisGapAt (10 : ℝ) → YMBeta10Gap) ∧
  (((∀ β : ℝ, 0 < β → β ≤ 1 / 100 → YMUniformGapAt β) ∧
    (∀ β : ℝ, 1 / 100 < β → YMUniformGapAt β)) ↔ YMUniformGap)

theorem proof : statementProp :=
  ⟨ym_stage_a1_dobrushin_master,
   ym_block_dobrushin_implies_beta10,
   ym_block_dobrushin_implies_uniform,
   ym_time_axis_implies_beta10,
   ym_strong_plus_weak_iff_uniform⟩
