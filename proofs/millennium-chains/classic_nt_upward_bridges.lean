-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Logic.Function.Iterate
import Mathlib.Data.Nat.Prime.Basic
import Mathlib.Data.Nat.Sqrt
import Mathlib.Data.Finset.Basic
import Mathlib.Data.Finset.Max
import Mathlib.Order.Interval.Finset.Nat
import Mathlib.Data.Real.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Analysis.SpecialFunctions.Pow.Real
import Mathlib.Analysis.SpecialFunctions.Log.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Positivity
import Mathlib.Tactic.Ring
import SwarmProofs.Chains.Collatz.Defs.V1

/-!
# Master Upward Bridges: Classic Number Theory Open Problems (`SwarmProofs.Chains.Collatz.Defs.V1`)

Zero-`sorry` Lean 4 kernel verification of the five classic number-theory upward bridges linking
Track 9 definitions to the live catalog statements (`erdos-straus.lean`, `collatz.lean`,
`open-collatz-sub-no-nontrivial-cycles.lean`, `legendre.lean`):
1. `mordell_840_implies_erdos_straus : ErdosStrausMordell840 → ErdosStrausParent`
2. `syracuse_parity_implies_no_nontrivial_cycles : SyracuseParityNoSol → CollatzNoNontrivialCycles`
3. `collatz_parent_implies_log_density_one : CollatzParent → CollatzLogDensityOne`
4. `chebyshev_square_pos_implies_legendre : ChebyshevSquareIntervalPos → LegendreParent`
5. `legendre_implies_prime_gap_pow51 : LegendreParent → PrimeGapPow51`
-/

-- ============================================================================
-- 1. Mordell (1967) 840-Residue Reduction → Full Erdős–Straus Conjecture
-- ============================================================================

/-- Mordell's 6-residue-class reduction mod `840` implies the full Erdős–Straus conjecture
    for all `n ≥ 2` via 12 explicit polynomial unit-fraction identities. -/
theorem mordell_840_implies_erdos_straus :
    ErdosStrausMordell840 → ErdosStrausParent := by
  intro hM840 n hn
  by_cases h2 : n % 2 = 0
  · let k := n / 2
    have hnk : n = 2 * k := by omega
    refine ⟨k, 2 * k, 2 * k, by omega, by omega, by omega, ?_⟩
    rw [hnk]; ring
  · by_cases h4 : n % 4 = 3
    · let k := n / 4
      have hnk : n = 4 * k + 3 := by omega
      refine ⟨k + 1, 2 * (k + 1) * n, 2 * (k + 1) * n, by omega, by positivity, by positivity, ?_⟩
      rw [hnk]; ring
    · by_cases h8 : n % 8 = 5
      · let k := n / 8
        have hnk : n = 8 * k + 5 := by omega
        refine ⟨2 * (k + 1), (k + 1) * n, 2 * (k + 1) * n,
          by omega, by positivity, by positivity, ?_⟩
        rw [hnk]; ring
      · by_cases h3 : n % 3 = 0
        · let k := n / 3
          have hnk : n = 3 * k := by omega
          refine ⟨k, 6 * k, 6 * k, by omega, by omega, by omega, ?_⟩
          rw [hnk]; ring
        · by_cases h24 : n % 24 = 17
          · let k := n / 24
            have hnk : n = 24 * k + 17 := by omega
            refine ⟨6 * k + 6, (6 * k + 6) * n, (k + 1) * n,
              by omega, by positivity, by positivity, ?_⟩
            rw [hnk]; ring
          · by_cases h5 : n % 5 = 0
            · let k := n / 5
              have hnk : n = 5 * k := by omega
              refine ⟨2 * k, 5 * k, 10 * k, by omega, by omega, by omega, ?_⟩
              rw [hnk]; ring
            · by_cases h120a : n % 120 = 97
              · let k := n / 120
                have hnk : n = 120 * k + 97 := by omega
                refine ⟨30 * k + 25, (60 * k + 50) * n, (12 * k + 10) * n,
                  by omega, by positivity, by positivity, ?_⟩
                rw [hnk]; ring
              · by_cases h120b : n % 120 = 73
                · let k := n / 120
                  have hnk : n = 120 * k + 73 := by omega
                  refine ⟨30 * k + 20, (15 * k + 10) * n, (6 * k + 4) * n,
                    by omega, by positivity, by positivity, ?_⟩
                  rw [hnk]; ring
                · by_cases h7 : n % 7 = 0
                  · let k := n / 7
                    have hnk : n = 7 * k := by omega
                    refine ⟨2 * k, 28 * k, 28 * k, by omega, by omega, by omega, ?_⟩
                    rw [hnk]; ring
                  · by_cases h168a : n % 168 = 73
                    · let k := n / 168
                      have hnk : n = 168 * k + 73 := by omega
                      refine ⟨42 * k + 21, (84 * k + 42) * n, (4 * k + 2) * n,
                        by omega, by positivity, by positivity, ?_⟩
                      rw [hnk]; ring
                    · by_cases h168b : n % 168 = 145
                      · let k := n / 168
                        have hnk : n = 168 * k + 145 := by omega
                        refine ⟨42 * k + 42, (21 * k + 21) * n, (2 * k + 2) * n,
                          by omega, by positivity, by positivity, ?_⟩
                        rw [hnk]; ring
                      · by_cases h168c : n % 168 = 97
                        · let k := n / 168
                          have hnk : n = 168 * k + 97 := by omega
                          refine ⟨42 * k + 28, (42 * k + 28) * n, (3 * k + 2) * n,
                            by omega, by positivity, by positivity, ?_⟩
                          rw [hnk]; ring
                        · apply hM840 n hn
                          have h24r : n % 24 = 1 := by
                            clear h5 h120a h120b h7 h168a h168b h168c
                            omega
                          have hq_all :
                              (List.range 35).all (fun q =>
                                let r := 24 * q + 1
                                decide (r % 5 = 0 ∨ r % 120 = 97 ∨ r % 120 = 73 ∨
                                  r % 7 = 0 ∨ r % 168 = 73 ∨ r % 168 = 145 ∨ r % 168 = 97 ∨
                                  r = 1 ∨ r = 121 ∨ r = 169 ∨
                                  r = 289 ∨ r = 361 ∨ r = 529)) = true := by decide
                          let q := (n % 840) / 24
                          have hq_lt : q < 35 := by
                            dsimp [q]; have := Nat.mod_lt n (by decide : 0 < 840); omega
                          have hr_eq : n % 840 = 24 * q + 1 := by
                            dsimp [q]
                            have h24' : (n % 840) % 24 = 1 := by
                              rw [Nat.mod_mod_of_dvd n (by decide : 24 ∣ 840)]; exact h24r
                            omega
                          have hdec := List.all_eq_true.mp hq_all q (List.mem_range.mpr hq_lt)
                          have hdisj := of_decide_eq_true hdec
                          rw [← hr_eq,
                            Nat.mod_mod_of_dvd n (by decide : 5 ∣ 840),
                            Nat.mod_mod_of_dvd n (by decide : 120 ∣ 840),
                            Nat.mod_mod_of_dvd n (by decide : 7 ∣ 840),
                            Nat.mod_mod_of_dvd n (by decide : 168 ∣ 840)] at hdisj
                          rcases hdisj with h | h | h | h | h | h | h | h
                          · exact absurd h h5
                          · exact absurd h h120a
                          · exact absurd h h120b
                          · exact absurd h h7
                          · exact absurd h h168a
                          · exact absurd h h168b
                          · exact absurd h h168c
                          · exact h

-- ============================================================================
-- 2. Syracuse Parity-Vector Cycle Equation → No Nontrivial Collatz Cycles
-- ============================================================================

private lemma syrNumAux_shift (a : List ℕ) (e res : ℕ) :
    syrNumAux a e res = 3 ^ a.length * res + 2 ^ e * syrNum a := by
  induction a generalizing e res with
  | nil => simp [syrNum, syrNumAux]
  | cons v vs ih =>
    have hstep1 : syrNumAux (v :: vs) e res = syrNumAux vs (e + v) (3 * res + 2 ^ e) := rfl
    have hstep0 : syrNum (v :: vs) = syrNumAux vs v 1 := by
      simp [syrNum, syrNumAux]
    rw [hstep1, hstep0, List.length_cons, ih (e + v) (3 * res + 2 ^ e), ih v 1]
    rw [pow_add, pow_succ]
    ring

private lemma syrNum_cons (v : ℕ) (vs : List ℕ) :
    syrNum (v :: vs) = 3 ^ vs.length + 2 ^ v * syrNum vs := by
  have hstep0 : syrNum (v :: vs) = syrNumAux vs v 1 := by
    simp [syrNum, syrNumAux]
  rw [hstep0, syrNumAux_shift vs v 1, mul_one]

private lemma collatzStep_pos {n : ℕ} (hn : 0 < n) : 0 < collatzStep n := by
  unfold collatzStep
  split_ifs with h
  · omega
  · omega

private lemma collatzStep_iter_pos {n : ℕ} (hn : 0 < n) (k : ℕ) : 0 < collatzStep^[k] n := by
  induction k with
  | zero => exact hn
  | succ k ih =>
    rw [Function.iterate_succ_apply']
    exact collatzStep_pos ih

private lemma collatzStep_even_iter (v z : ℕ)
    (heven : ∀ j < v, collatzStep^[j] z % 2 = 0) :
    2 ^ v * collatzStep^[v] z = z := by
  induction v generalizing z with
  | zero => simp
  | succ v ih =>
    have hz_even : z % 2 = 0 := heven 0 (Nat.succ_pos v)
    have hstep : collatzStep z = z / 2 := by
      unfold collatzStep; simp [hz_even]
    have heven' : ∀ j < v, collatzStep^[j] (z / 2) % 2 = 0 := by
      intro j hj
      have := heven (j + 1) (Nat.succ_lt_succ hj)
      rwa [Function.iterate_succ_apply, hstep] at this
    have hrec := ih (z / 2) heven'
    rw [Function.iterate_succ_apply, hstep]
    rw [pow_succ, mul_assoc, mul_comm 2, ← mul_assoc, hrec]
    omega

private lemma syracuse_block_decomp :
    ∀ (L : ℕ), 0 < L → ∀ (x : ℕ), 0 < x → x % 2 = 1 →
      collatzStep^[L] x % 2 = 1 →
      ∃ (a : List ℕ), a ≠ [] ∧ (∀ v ∈ a, 1 ≤ v) ∧
        2 ^ a.sum * collatzStep^[L] x = 3 ^ a.length * x + syrNum a := by
  intro L
  induction L using Nat.strong_induction_on with
  | h L ih =>
    intro hL x hx hx_odd hy_odd
    have hstep1 : collatzStep x = 3 * x + 1 := by
      unfold collatzStep; simp [hx_odd]
    set z := 3 * x + 1
    have hz_even : z % 2 = 0 := by omega
    have hLge2 : 2 ≤ L := by
      by_contra hlt
      have hL1 : L = 1 := by omega
      subst hL1
      simp only [Function.iterate_one, hstep1] at hy_odd
      omega
    have hy_eq : collatzStep^[L - 1] z = collatzStep^[L] x := by
      have h1 : L = (L - 1) + 1 := by omega
      conv_rhs => rw [h1, Function.iterate_succ_apply, hstep1]
    have hex_odd : ∃ v : ℕ, collatzStep^[v] z % 2 = 1 :=
      ⟨L - 1, by rwa [hy_eq]⟩
    classical
    let v := Nat.find hex_odd
    have hv_odd : collatzStep^[v] z % 2 = 1 := Nat.find_spec hex_odd
    have hv_le : v ≤ L - 1 := Nat.find_min' hex_odd (by rwa [hy_eq])
    have hv_pos : 1 ≤ v := by
      by_contra hv0
      have hvz : v = 0 := by omega
      rw [hvz, Function.iterate_zero_apply] at hv_odd
      omega
    have heven_lt : ∀ j < v, collatzStep^[j] z % 2 = 0 := by
      intro j hj
      have hnot := Nat.find_min hex_odd hj
      omega
    have hhalve : 2 ^ v * collatzStep^[v] z = z := collatzStep_even_iter v z heven_lt
    by_cases hveq : v = L - 1
    · refine ⟨[v], by simp, by simp [hv_pos], ?_⟩
      simp only [List.sum_cons, List.sum_nil, add_zero, List.length_singleton, pow_one,
        syrNum, syrNumAux, mul_zero, zero_add, pow_zero]
      rw [← hy_eq, ← hveq, hhalve]
    · let L' := (L - 1) - v
      have hL'_pos : 0 < L' := by omega
      have hL'_lt : L' < L := by omega
      set x₁ := collatzStep^[v] z
      have hx₁_pos : 0 < x₁ := collatzStep_iter_pos (by omega) v
      have hy_from_x₁ : collatzStep^[L'] x₁ = collatzStep^[L] x := by
        rw [← hy_eq]
        have hsum : L' + v = L - 1 := by omega
        rw [← hsum, Function.iterate_add_apply]
      have hy'_odd : collatzStep^[L'] x₁ % 2 = 1 := by rwa [hy_from_x₁]
      rcases ih L' hL'_lt hL'_pos x₁ hx₁_pos hv_odd hy'_odd with ⟨a', ha'_ne, ha'_pos, ha'_eq⟩
      refine ⟨v :: a', by simp, ?_, ?_⟩
      · intro u hu
        rcases List.mem_cons.mp hu with rfl | hu'
        · exact hv_pos
        · exact ha'_pos u hu'
      · rw [List.sum_cons, List.length_cons, syrNum_cons, ← hy_from_x₁, pow_add, mul_assoc, ha'_eq]
        rw [mul_add, ← mul_assoc, mul_comm (2 ^ v), mul_assoc, hhalve]
        dsimp [z]
        rw [pow_succ]
        ring

/-- Syracuse parity-vector cycle equation implies no nontrivial positive Collatz cycles. -/
theorem syracuse_parity_implies_no_nontrivial_cycles :
    SyracuseParityNoSol → CollatzNoNontrivialCycles := by
  intro hSyr n hn ⟨k, hk_pos, hcyc⟩
  let S : Finset ℕ := (Finset.range k).image (fun t => collatzStep^[t] n)
  have hSne : S.Nonempty := ⟨n, Finset.mem_image.mpr ⟨0, Finset.mem_range.mpr hk_pos, rfl⟩⟩
  set m := S.min' hSne
  have hm_mem : m ∈ S := Finset.min'_mem S hSne
  rcases Finset.mem_image.mp hm_mem with ⟨r, hr_lt, hrm⟩
  have hm_pos : 0 < m := hrm ▸ collatzStep_iter_pos hn r
  have hm_cyc : collatzStep^[k] m = m := by
    rw [← hrm, ← Function.iterate_add_apply, Nat.add_comm, Function.iterate_add_apply, hcyc]
  have hm_odd : m % 2 = 1 := by
    by_contra hnot
    have hm_even : m % 2 = 0 := by omega
    have hstep_m : collatzStep m = m / 2 := by unfold collatzStep; simp [hm_even]
    have hnext_mem : collatzStep m ∈ S := by
      have hr1 : r < k := Finset.mem_range.mp hr_lt
      by_cases hlast : r + 1 < k
      · refine Finset.mem_image.mpr ⟨r + 1, Finset.mem_range.mpr hlast, ?_⟩
        rw [Function.iterate_succ_apply', hrm]
      · have hrk : r + 1 = k := by omega
        refine Finset.mem_image.mpr ⟨0, Finset.mem_range.mpr hk_pos, ?_⟩
        rw [Function.iterate_zero_apply, ← hcyc, ← hrk, Function.iterate_succ_apply', hrm]
    have hle : m ≤ collatzStep m := Finset.min'_le S _ hnext_mem
    rw [hstep_m] at hle
    omega
  have hm_odd_k : collatzStep^[k] m % 2 = 1 := by rwa [hm_cyc]
  rcases syracuse_block_decomp k hk_pos m hm_pos hm_odd hm_odd_k with ⟨a, ha_ne, ha_pos, ha_eq⟩
  rw [hm_cyc] at ha_eq
  have hm1 : m = 1 := hSyr a ha_ne ha_pos m hm_pos ha_eq
  exact ⟨r, hrm.trans hm1⟩

-- ============================================================================
-- 3. Collatz Parent → Logarithmic Density One
-- ============================================================================

private lemma harmonicSum_pos {N : ℕ} (hN : 1 ≤ N) : 0 < harmonicSum N := by
  unfold harmonicSum
  have h1 : (1 : ℕ) ∈ Finset.Icc 1 N := Finset.mem_Icc.mpr ⟨le_rfl, hN⟩
  have hpos : (0 : ℝ) < (1 : ℝ) / (1 : ℝ) := by norm_num
  have hle : (1 : ℝ) / ((1 : ℕ) : ℝ) ≤ Finset.sum (Finset.Icc 1 N) (fun n => (1 : ℝ) / (n : ℝ)) :=
    Finset.single_le_sum (f := fun n : ℕ => (1 : ℝ) / (n : ℝ))
      (fun k _ => by positivity) h1
  have h11 : (1 : ℝ) / ((1 : ℕ) : ℝ) = 1 := by norm_num
  linarith

/-- Full Collatz conjecture immediately implies logarithmic density `1`. -/
theorem collatz_parent_implies_log_density_one :
    CollatzParent → CollatzLogDensityOne := by
  intro hC ε hε
  refine ⟨1, fun N hN => ?_⟩
  unfold logDensityRatio
  have hsum_eq :
      Finset.sum (Finset.Icc 1 N)
        (fun n =>
          letI := Classical.decPred (fun m : ℕ => m ∈ {n : ℕ | 0 < n ∧ ∃ k : ℕ, collatzStep^[k] n = 1})
          if n ∈ {n : ℕ | 0 < n ∧ ∃ k : ℕ, collatzStep^[k] n = 1} then (1 : ℝ) / (n : ℝ) else 0) =
      harmonicSum N := by
    unfold harmonicSum
    apply Finset.sum_congr rfl
    intro n hn
    have hn_pos : 0 < n := (Finset.mem_Icc.mp hn).1
    have hmem : n ∈ {m : ℕ | 0 < m ∧ ∃ k : ℕ, collatzStep^[k] m = 1} :=
      ⟨hn_pos, hC n hn_pos⟩
    simp [hmem]
  have hHpos : 0 < harmonicSum N := harmonicSum_pos hN
  rw [hsum_eq, div_self (ne_of_gt hHpos)]
  linarith

-- ============================================================================
-- 4. Chebyshev Square-Interval Positivity → Legendre's Conjecture
-- ============================================================================

/-- Positivity of `θ((n+1)² - 1) - θ(n²)` implies Legendre's Conjecture. -/
theorem chebyshev_square_pos_implies_legendre :
    ChebyshevSquareIntervalPos → LegendreParent := by
  intro hCheb n hn
  have hpos := hCheb n hn
  by_contra hno
  push Not at hno
  have hsub : (Finset.Icc 1 ((n + 1) ^ 2 - 1)).filter Nat.Prime =
      (Finset.Icc 1 (n ^ 2)).filter Nat.Prime := by
    ext p
    simp only [Finset.mem_filter, Finset.mem_Icc]
    constructor
    · rintro ⟨⟨h1, hhi⟩, hp⟩
      refine ⟨⟨h1, ?_⟩, hp⟩
      by_contra hgt
      push Not at hgt
      have hlt : p < (n + 1) ^ 2 := by
        have hsq_pos : 1 ≤ (n + 1) ^ 2 := by nlinarith
        omega
      exact hno p hgt hlt hp
    · rintro ⟨⟨h1, hle⟩, hp⟩
      refine ⟨⟨h1, ?_⟩, hp⟩
      have : n ^ 2 ≤ (n + 1) ^ 2 - 1 := by
        have : n ^ 2 + 2 * n + 1 = (n + 1) ^ 2 := by ring
        omega
      omega
  have heq : chebyshevTheta ((n + 1) ^ 2 - 1) = chebyshevTheta (n ^ 2) := by
    unfold chebyshevTheta
    rw [hsub]
  linarith

-- ============================================================================
-- 5. Legendre's Conjecture → Prime Gap Exponent `0.51`
-- ============================================================================

/-- Legendre's Conjecture implies that every sufficiently large `x` (`x ≥ 2^1000`) has a prime
    in `(x, x + x^{51/100}]`. -/
theorem legendre_implies_prime_gap_pow51 :
    LegendreParent → PrimeGapPow51 := by
  intro hLeg
  refine ⟨8 ^ 100, fun x hx => ?_⟩
  let n := Nat.sqrt x + 1
  have hn_pos : 0 < n := Nat.succ_pos _
  rcases hLeg n hn_pos with ⟨p, hlo, hhi, hp⟩
  refine ⟨p, hp, ?_, ?_⟩
  · have hxn : x < n ^ 2 := by
      have := Nat.lt_succ_sqrt x
      simpa [n, sq] using this
    exact_mod_cast (lt_trans hxn hlo)
  · have hsqrt_sq : (Nat.sqrt x) ^ 2 ≤ x := by
      simpa [sq] using Nat.sqrt_le x
    have hsqrt_le : (Nat.sqrt x : ℝ) ≤ Real.sqrt (x : ℝ) := by
      have h1 : ((Nat.sqrt x : ℕ) : ℝ) ^ 2 ≤ (x : ℝ) := by
        exact_mod_cast hsqrt_sq
      exact Real.le_sqrt_of_sq_le h1
    have hp_nat : p ≤ x + 4 * Nat.sqrt x + 4 := by
      have h1 : (n + 1) ^ 2 = (Nat.sqrt x) ^ 2 + 4 * Nat.sqrt x + 4 := by
        dsimp [n]; ring
      omega
    have hp_real : (p : ℝ) ≤ (x : ℝ) + 4 * Real.sqrt (x : ℝ) + 4 := by
      have hcast : (p : ℝ) ≤ (x : ℝ) + 4 * (Nat.sqrt x : ℝ) + 4 := by exact_mod_cast hp_nat
      linarith
    have hx_ge1_nat : 1 ≤ x := le_trans (Nat.one_le_pow 100 8 (by decide)) hx
    have hx_pos : (0 : ℝ) < (x : ℝ) := by exact_mod_cast (Nat.lt_of_lt_of_le Nat.zero_lt_one hx_ge1_nat)
    have hx_ge1 : (1 : ℝ) ≤ (x : ℝ) := by exact_mod_cast hx_ge1_nat
    have hsqrt_ge1 : (1 : ℝ) ≤ Real.sqrt (x : ℝ) := by
      rw [← Real.sqrt_one]
      exact Real.sqrt_le_sqrt hx_ge1
    have hx_ge_pow : ((8 : ℝ) ^ (100 : ℝ)) ≤ (x : ℝ) := by
      have h1 : ((8 ^ 100 : ℕ) : ℝ) ≤ (x : ℝ) := by exact_mod_cast hx
      have h2 : ((8 ^ 100 : ℕ) : ℝ) = (8 : ℝ) ^ (100 : ℝ) := by
        rw [Nat.cast_pow, Nat.cast_ofNat, ← Real.rpow_natCast]
        norm_num
      linarith
    have hrpow_01 : (8 : ℝ) ≤ (x : ℝ) ^ (1 / 100 : ℝ) := by
      have hmono : ((8 : ℝ) ^ (100 : ℝ)) ^ (1 / 100 : ℝ) ≤ (x : ℝ) ^ (1 / 100 : ℝ) :=
        Real.rpow_le_rpow (by positivity) hx_ge_pow (by norm_num)
      have hpow : ((8 : ℝ) ^ (100 : ℝ)) ^ (1 / 100 : ℝ) = (8 : ℝ) := by
        rw [← Real.rpow_mul (by norm_num : (0 : ℝ) ≤ 8)]
        norm_num
      linarith
    have hsplit : (x : ℝ) ^ (51 / 100 : ℝ) = Real.sqrt (x : ℝ) * (x : ℝ) ^ (1 / 100 : ℝ) := by
      rw [Real.sqrt_eq_rpow, ← Real.rpow_add hx_pos]
      norm_num
    have hgap : 4 * Real.sqrt (x : ℝ) + 4 ≤ (x : ℝ) ^ (51 / 100 : ℝ) := by
      rw [hsplit]
      nlinarith
    linarith

/-- Master conjunction bundling all five Track 9 classic number-theory upward bridges. -/
def statementProp : Prop :=
  (ErdosStrausMordell840 → ErdosStrausParent) ∧
  (SyracuseParityNoSol → CollatzNoNontrivialCycles) ∧
  (CollatzParent → CollatzLogDensityOne) ∧
  (ChebyshevSquareIntervalPos → LegendreParent) ∧
  (LegendreParent → PrimeGapPow51)

theorem proof : statementProp :=
  ⟨mordell_840_implies_erdos_straus,
   syracuse_parity_implies_no_nontrivial_cycles,
   collatz_parent_implies_log_density_one,
   chebyshev_square_pos_implies_legendre,
   legendre_implies_prime_gap_pow51⟩
