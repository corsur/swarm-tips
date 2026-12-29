-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Finset.Basic
import Mathlib.Data.Finset.Card
import Mathlib.Data.Finset.Powerset
import Mathlib.Data.Complex.Basic
import Mathlib.Data.Matrix.Basic
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Analysis.SpecialFunctions.Log.Basic
import Mathlib.Analysis.SpecialFunctions.ExpDeriv
import Mathlib.Analysis.Complex.ExponentialBounds
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.BigOperators.Fin
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Ring
import SwarmProofs.Chains.QuantumCircuits.Defs.V1

/-!
# Master Blueprint Verification: Quantum PCP & Beyond-NLTS Upward Hierarchy (v2)

Zero-`sorry` Lean 4 kernel verification for Track 1:
1. `qpcp_sqrt_implies_superlog_v2 : QPCPSqrtDepthV2 → QPCPSuperLogDepthV2`
2. `qpcp_superlog_implies_nlts_v2 : QPCPSuperLogDepthV2 → NLTSLogDepthV2`
3. `abn_three_pillars_imply_nlts : ABN_LightConeConcentration → ABN_FourierClusterUncertainty →
      ABN_ExistsClusteredGoodCSS → NLTSLogDepthV2`
   (full proof via circuit unitarity, exact Walsh–Hadamard energy decomposition, Markov's
   inequality, Donoho–Stark/ABN Fourier–Cluster uncertainty, greedy cluster packing, and
   ABN light-cone concentration!)
4. `qltc_implies_clustered_good_css : QLTCConstantSoundness → ABN_ExistsClusteredGoodCSS`
   (full proof via Hamming ball clustering around logical cosets, triangle inequality, and
   Chernoff Hamming ball volume bound!)
5. `stabilizer_barrier_and_superlog_imply_nlstab : StabilizerLogDepthBarrier →
      QPCPSuperLogDepthV2 → NLStabV2`
6. `shallow_decoder_composition` (ancilla-padded circuit composition into high-depth subspace).
-/

/-! ### Part 1: Analytic Depth Hierarchy (`Ω(√n) → Ω((log n)²) → Ω(log n)`) -/

private lemma log_sq_le_16_sqrt (x : ℝ) (hx : 1 ≤ x) :
    (Real.log x) ^ 2 ≤ 16 * Real.sqrt x := by
  have hxpos : 0 < x := by linarith
  have h4pos : 0 < Real.sqrt (Real.sqrt x) := Real.sqrt_pos.mpr (Real.sqrt_pos.mpr hxpos)
  have hlog : Real.log (Real.sqrt (Real.sqrt x)) ≤ Real.sqrt (Real.sqrt x) - 1 :=
    Real.log_le_sub_one_of_pos h4pos
  have hlog_eq : Real.log (Real.sqrt (Real.sqrt x)) = Real.log x / 4 := by
    rw [Real.log_sqrt (Real.sqrt_nonneg x), Real.log_sqrt (le_of_lt hxpos)]
    ring
  have hlog_nn : 0 ≤ Real.log x := Real.log_nonneg hx
  have hbound : Real.log x ≤ 4 * Real.sqrt (Real.sqrt x) := by linarith
  have hsq : (Real.log x) ^ 2 ≤ (4 * Real.sqrt (Real.sqrt x)) ^ 2 := by nlinarith
  have hrhs : (4 * Real.sqrt (Real.sqrt x)) ^ 2 = 16 * Real.sqrt x := by
    rw [mul_pow, Real.sq_sqrt (Real.sqrt_nonneg x)]
    norm_num
  linarith

private lemma log_le_log_sq_of_three_le (n : ℕ) (hn : 3 ≤ n) :
    Real.log (n : ℝ) ≤ (Real.log (n : ℝ)) ^ 2 := by
  have he3 : Real.exp 1 ≤ (3 : ℝ) := by
    have h := Real.exp_one_lt_d9
    linarith
  have h3n : (3 : ℝ) ≤ (n : ℝ) := by exact_mod_cast hn
  have hen : Real.exp 1 ≤ (n : ℝ) := le_trans he3 h3n
  have h1le : (1 : ℝ) ≤ Real.log (n : ℝ) := by
    calc
      (1 : ℝ) = Real.log (Real.exp 1) := (Real.log_exp 1).symm
      _ ≤ Real.log (n : ℝ) := Real.log_le_log (Real.exp_pos 1) hen
  nlinarith

/-- Theorem 1: `QPCPSqrtDepthV2 → QPCPSuperLogDepthV2`. -/
theorem qpcp_sqrt_implies_superlog_v2 : QPCPSqrtDepthV2 → QPCPSuperLogDepthV2 := by
  rintro ⟨q, g, ε, c, hε, hc, hSqrt⟩
  refine ⟨q, g, ε, c / 16, hε, by linarith, ?_⟩
  intro N₀
  obtain ⟨n, m, hn, hm, P, hff, hloc, hdepth⟩ := hSqrt N₀
  refine ⟨n, m, hn, hm, P, hff, hloc, ?_⟩
  intro a circ hvalid henergy
  have hbase := hdepth a circ hvalid henergy
  have hn1 : (1 : ℝ) ≤ (n : ℝ) := by
    have h2 : 2 ≤ n := le_trans (le_max_right N₀ 2) hn
    have : 1 ≤ n := by omega
    exact_mod_cast this
  have hlog := log_sq_le_16_sqrt (n : ℝ) hn1
  have hstep : (c / 16) * (Real.log (n : ℝ)) ^ 2 ≤ c * Real.sqrt (n : ℝ) := by nlinarith
  exact le_trans hstep hbase

/-- Theorem 2: `QPCPSuperLogDepthV2 → NLTSLogDepthV2`. -/
theorem qpcp_superlog_implies_nlts_v2 : QPCPSuperLogDepthV2 → NLTSLogDepthV2 := by
  rintro ⟨q, g, ε, c, hε, hc, hSuper⟩
  refine ⟨q, g, ε, c, hε, hc, ?_⟩
  intro N₀
  obtain ⟨n, m, hn, hm, P, hff, hloc, hdepth⟩ := hSuper (max N₀ 3)
  have hn2 : max N₀ 2 ≤ n := by omega
  have hn3 : 3 ≤ n := by omega
  refine ⟨n, m, hn2, hm, P, hff, hloc, ?_⟩
  intro a circ hvalid henergy
  have hbase := hdepth a circ hvalid henergy
  have hlog := log_le_log_sq_of_three_le n hn3
  have hstep : c * Real.log (n : ℝ) ≤ c * (Real.log (n : ℝ)) ^ 2 :=
    mul_le_mul_of_nonneg_left hlog (le_of_lt hc)
  exact le_trans hstep hbase

/-! ### Part 2: Circuit Unitarity, Walsh–Hadamard Identities & Bit Arithmetic -/

private lemma qubitBit_lt_two (n : ℕ) (x : Fin (2 ^ n)) (j : Fin n) :
    qubitBit n x j < 2 :=
  Nat.mod_lt _ (by decide)

private lemma qubitBit_testBit (n : ℕ) (x : Fin (2 ^ n)) (j : Fin n) :
    qubitBit n x j = if Nat.testBit x.val j.val then 1 else 0 := by
  unfold qubitBit
  rw [Nat.testBit, Nat.shiftRight_eq_div_pow]
  have hmod : (x.val / 2 ^ j.val) % 2 = 0 ∨ (x.val / 2 ^ j.val) % 2 = 1 :=
    Nat.mod_two_eq_zero_or_one _
  rcases hmod with h0 | h1
  · simp [h0]
  · simp [h1]

private lemma eq_of_qubitBit_eq {n : ℕ} {x y : Fin (2 ^ n)}
    (h : ∀ j : Fin n, qubitBit n x j = qubitBit n y j) : x = y := by
  apply Fin.ext
  apply Nat.eq_of_testBit_eq
  intro k
  by_cases hk : k < n
  · have hb := h ⟨k, hk⟩
    rw [qubitBit_testBit, qubitBit_testBit] at hb
    cases hx : Nat.testBit x.val k <;> cases hy : Nat.testBit y.val k <;> simp_all
  · have hlt_x : x.val < 2 ^ k :=
      lt_of_lt_of_le x.isLt (Nat.pow_le_pow_right (by decide) (by omega))
    have hlt_y : y.val < 2 ^ k :=
      lt_of_lt_of_le y.isLt (Nat.pow_le_pow_right (by decide) (by omega))
    rw [Nat.testBit_lt_two_pow hlt_x, Nat.testBit_lt_two_pow hlt_y]

private lemma qubitBit_bitXor (n : ℕ) (x y : Fin (2 ^ n)) (j : Fin n) :
    qubitBit n (bitXor n x y) j = (qubitBit n x j + qubitBit n y j) % 2 := by
  rw [qubitBit_testBit, qubitBit_testBit, qubitBit_testBit]
  have hxor : Nat.testBit (bitXor n x y).val j.val = (Nat.testBit x.val j.val ^^ Nat.testBit y.val j.val) := by
    change Nat.testBit (x.val ^^^ y.val) j.val = _
    rw [Nat.testBit_xor]
  rw [hxor]
  cases Nat.testBit x.val j.val <;> cases Nat.testBit y.val j.val <;> decide

private lemma bitXor_assoc (n : ℕ) (x y z : Fin (2 ^ n)) :
    bitXor n (bitXor n x y) z = bitXor n x (bitXor n y z) := by
  apply Fin.ext; simp [bitXor, Nat.xor_assoc]

private lemma bitXor_comm (n : ℕ) (x y : Fin (2 ^ n)) :
    bitXor n x y = bitXor n y x := by
  apply Fin.ext; simp [bitXor, Nat.xor_comm]

private lemma bitXor_self (n : ℕ) (x : Fin (2 ^ n)) :
    bitXor n x x = ⟨0, Nat.two_pow_pos n⟩ := by
  apply Fin.ext; simp [bitXor]

private lemma bitXor_zero (n : ℕ) (x : Fin (2 ^ n)) :
    bitXor n x ⟨0, Nat.two_pow_pos n⟩ = x := by
  apply Fin.ext; simp [bitXor]

private lemma bitXor_cancel_left (n : ℕ) (x y : Fin (2 ^ n)) :
    bitXor n x (bitXor n x y) = y := by
  rw [← bitXor_assoc, bitXor_self, bitXor_comm, bitXor_zero]

private lemma qubitHammingDist_eq_hammingWeight_xor (n : ℕ) (x y : Fin (2 ^ n)) :
    qubitHammingDist n x y = hammingWeight n (bitXor n x y) := by
  unfold qubitHammingDist hammingWeight
  congr 1
  ext j
  simp only [Finset.mem_filter, Finset.mem_univ, true_and, qubitBit_bitXor]
  have hx := qubitBit_lt_two n x j
  have hy := qubitBit_lt_two n y j
  omega

private lemma qubitHammingDist_symm (n : ℕ) (x y : Fin (2 ^ n)) :
    qubitHammingDist n x y = qubitHammingDist n y x := by
  unfold qubitHammingDist
  congr 1; ext j; simp [ne_comm]

private lemma qubitHammingDist_triangle (n : ℕ) (x y z : Fin (2 ^ n)) :
    qubitHammingDist n x z ≤ qubitHammingDist n x y + qubitHammingDist n y z := by
  unfold qubitHammingDist
  have hsub :
      Finset.univ.filter (fun j : Fin n => qubitBit n x j ≠ qubitBit n z j) ⊆
      Finset.univ.filter (fun j : Fin n => qubitBit n x j ≠ qubitBit n y j) ∪
      Finset.univ.filter (fun j : Fin n => qubitBit n y j ≠ qubitBit n z j) := by
    intro j hj
    simp only [Finset.mem_filter, Finset.mem_univ, true_and, Finset.mem_union] at hj ⊢
    by_cases h : qubitBit n x j = qubitBit n y j
    · right; rwa [← h]
    · left; exact h
  exact le_trans (Finset.card_le_card hsub) (Finset.card_union_le _ _)

/-- Modify bits `a` and `b` (`a ≠ b`) of `x : Fin (2^n)` to match `q : Fin 4` (`(q/2, q%2)`). -/
private def set2Bits (n : ℕ) (a b : Fin n) (x : Fin (2 ^ n)) (q : Fin 4) : Fin (2 ^ n) :=
  let s : Finset (Fin n) := Finset.univ.filter fun j =>
    if j = a then q.val / 2 = 1
    else if j = b then q.val % 2 = 1
    else qubitBit n x j = 1
  indicatorIdx n s

private lemma qubitBit_indicatorIdx (n : ℕ) (S : Finset (Fin n)) (j : Fin n) :
    qubitBit n (indicatorIdx n S) j = if j ∈ S then 1 else 0 := by
  unfold qubitBit indicatorIdx
  simp only
  let Slo := S.filter (fun i : Fin n => i.val < j.val)
  let Sge := S.filter (fun i : Fin n => ¬ (i.val < j.val))
  have hpart1 : Finset.sum S (fun i : Fin n => 2 ^ i.val) =
      Finset.sum Slo (fun i : Fin n => 2 ^ i.val) + Finset.sum Sge (fun i : Fin n => 2 ^ i.val) :=
    (Finset.sum_filter_add_sum_filter_not S (fun i : Fin n => i.val < j.val) _).symm
  have hlo_lt : Finset.sum Slo (fun i : Fin n => 2 ^ i.val) < 2 ^ j.val := by
    have hsub : Slo ⊆ Finset.univ.filter (fun i : Fin n => i.val < j.val) :=
      Finset.filter_subset_filter _ (Finset.subset_univ _)
    have hle1 : Finset.sum Slo (fun i : Fin n => 2 ^ i.val) ≤
        Finset.sum (Finset.univ.filter (fun i : Fin n => i.val < j.val)) (fun i : Fin n => 2 ^ i.val) :=
      Finset.sum_le_sum_of_subset_of_nonneg hsub (fun _ _ _ => Nat.zero_le _)
    have hsum_range : Finset.sum (Finset.univ.filter (fun i : Fin n => i.val < j.val))
        (fun i : Fin n => 2 ^ i.val) = Finset.sum (Finset.range j.val) (fun k => 2 ^ k) := by
      refine Finset.sum_nbij Fin.val ?_ ?_ ?_ (fun _ _ => rfl)
      · intro i hi; exact Finset.mem_range.mpr (Finset.mem_filter.mp hi).2
      · intro a _ b _ h; exact Fin.ext h
      · intro k hk
        have hkn : k < n := lt_trans (Finset.mem_range.mp hk) j.isLt
        exact ⟨⟨k, hkn⟩, Finset.mem_filter.mpr ⟨Finset.mem_univ _, Finset.mem_range.mp hk⟩, rfl⟩
    have hgeom : ∀ m : ℕ, Finset.sum (Finset.range m) (fun k => 2 ^ k) + 1 = 2 ^ m := by
      intro m; induction m with
      | zero => simp
      | succ m ih => rw [Finset.sum_range_succ, Nat.pow_succ]; omega
    have hlt := hgeom j.val
    omega
  let Shi := Sge.filter (fun i : Fin n => j.val < i.val)
  let Seq := Sge.filter (fun i : Fin n => ¬ (j.val < i.val))
  have hpart2 : Finset.sum Sge (fun i : Fin n => 2 ^ i.val) =
      Finset.sum Seq (fun i : Fin n => 2 ^ i.val) + Finset.sum Shi (fun i : Fin n => 2 ^ i.val) := by
    rw [add_comm]
    exact (Finset.sum_filter_add_sum_filter_not Sge (fun i : Fin n => j.val < i.val) _).symm
  have hSeq_eq : Finset.sum Seq (fun i : Fin n => 2 ^ i.val) = if j ∈ S then 2 ^ j.val else 0 := by
    by_cases hj : j ∈ S
    · have hS : Seq = {j} := by
        ext i; simp only [Seq, Sge, Finset.mem_filter, Finset.mem_singleton]
        constructor
        · rintro ⟨⟨_, h1⟩, h2⟩; exact Fin.ext (by omega)
        · rintro rfl; exact ⟨⟨hj, lt_irrefl _⟩, lt_irrefl _⟩
      simp [hj, hS]
    · have hS : Seq = ∅ := by
        ext i; simp only [Seq, Sge, Finset.mem_filter, Finset.notMem_empty, iff_false]
        rintro ⟨⟨hiS, h1⟩, h2⟩
        have : i = j := Fin.ext (by omega)
        exact hj (this ▸ hiS)
      simp [hj, hS]
  have hShi_dvd : ∃ M : ℕ, Finset.sum Shi (fun i : Fin n => 2 ^ i.val) = 2 ^ j.val * (2 * M) := by
    refine ⟨Finset.sum Shi (fun i : Fin n => 2 ^ (i.val - (j.val + 1))), ?_⟩
    rw [Finset.mul_sum, Finset.mul_sum]
    refine Finset.sum_congr rfl fun i hi => ?_
    have hgt : j.val < i.val := (Finset.mem_filter.mp hi).2
    have heq : j.val + 1 + (i.val - (j.val + 1)) = i.val := by omega
    calc
      2 ^ i.val = 2 ^ (j.val + 1 + (i.val - (j.val + 1))) := by rw [heq]
      _ = 2 ^ (j.val + 1) * 2 ^ (i.val - (j.val + 1)) := pow_add 2 _ _
      _ = 2 ^ j.val * (2 * 2 ^ (i.val - (j.val + 1))) := by rw [Nat.pow_succ]; ring
  obtain ⟨M, hM⟩ := hShi_dvd
  rw [hpart1, hpart2, hSeq_eq, hM]
  have hrearr : Finset.sum Slo (fun i : Fin n => 2 ^ i.val) +
      ((if j ∈ S then 2 ^ j.val else 0) + 2 ^ j.val * (2 * M)) =
      Finset.sum Slo (fun i : Fin n => 2 ^ i.val) +
        2 ^ j.val * ((if j ∈ S then 1 else 0) + 2 * M) := by
    split_ifs <;> ring
  rw [hrearr, Nat.add_mul_div_left _ _ (Nat.two_pow_pos j.val), Nat.div_eq_of_lt hlo_lt,
      Nat.zero_add, Nat.add_mul_mod_self_left]
  split_ifs <;> decide

private lemma qubitBit_set2Bits_eq_a (n : ℕ) (a b : Fin n) (x : Fin (2 ^ n)) (q : Fin 4) :
    qubitBit n (set2Bits n a b x q) a = q.val / 2 := by
  unfold set2Bits
  rw [qubitBit_indicatorIdx]
  simp only [Finset.mem_filter, Finset.mem_univ, true_and, ↓reduceIte]
  have hq := q.isLt
  split_ifs <;> omega

private lemma qubitBit_set2Bits_eq_b (n : ℕ) (a b : Fin n) (hab : a ≠ b) (x : Fin (2 ^ n))
    (q : Fin 4) : qubitBit n (set2Bits n a b x q) b = q.val % 2 := by
  unfold set2Bits
  rw [qubitBit_indicatorIdx]
  simp only [Finset.mem_filter, Finset.mem_univ, true_and, hab.symm, ↓reduceIte]
  have hq := q.isLt
  split_ifs <;> omega

private lemma qubitBit_set2Bits_other (n : ℕ) (a b : Fin n) (x : Fin (2 ^ n)) (q : Fin 4)
    (j : Fin n) (hja : j ≠ a) (hjb : j ≠ b) :
    qubitBit n (set2Bits n a b x q) j = qubitBit n x j := by
  unfold set2Bits
  rw [qubitBit_indicatorIdx]
  simp only [Finset.mem_filter, Finset.mem_univ, true_and, hja, hjb, ↓reduceIte]
  have hx := qubitBit_lt_two n x j
  split_ifs <;> omega

private lemma twoQubitIdx_set2Bits (n : ℕ) (a b : Fin n) (hab : a ≠ b) (x : Fin (2 ^ n))
    (q : Fin 4) : twoQubitIdx n a b (set2Bits n a b x q) = q := by
  apply Fin.ext
  unfold twoQubitIdx
  simp only [qubitBit_set2Bits_eq_a, qubitBit_set2Bits_eq_b n a b hab]
  omega

private lemma lift2Qubit_conjTranspose_mul_self (n : ℕ) (a b : Fin n) (hab : a ≠ b)
    (U : Matrix (Fin 4) (Fin 4) ℂ) (hU : U.conjTranspose * U = 1) :
    (lift2Qubit n a b U).conjTranspose * lift2Qubit n a b U = 1 := by
  ext x y
  simp only [Matrix.mul_apply, Matrix.conjTranspose_apply, Matrix.one_apply]
  have hcond_iff : ∀ u v : Fin (2 ^ n),
      ((List.finRange n).all (fun j => j == a || j == b || qubitBit n u j == qubitBit n v j) = true) ↔
      (∀ j : Fin n, j ≠ a → j ≠ b → qubitBit n u j = qubitBit n v j) := by
    intro u v
    simp only [List.all_eq_true, List.mem_finRange, true_implies, Bool.or_eq_true, beq_iff_eq]
    constructor
    · intro h j hja hjb
      rcases h j with (rfl | rfl) | hbit
      · exact absurd rfl hja
      · exact absurd rfl hjb
      · exact hbit
    · intro h j
      by_cases hja : j = a
      · left; left; exact hja
      · by_cases hjb : j = b
        · left; right; exact hjb
        · right; exact h j hja hjb
  by_cases hxy_other : ∀ j : Fin n, j ≠ a → j ≠ b → qubitBit n x j = qubitBit n y j
  · let S : Finset (Fin (2 ^ n)) := Finset.univ.image (set2Bits n a b x)
    have hsum_eq :
        Finset.sum Finset.univ (fun z : Fin (2 ^ n) =>
          star (lift2Qubit n a b U z x) * lift2Qubit n a b U z y) =
        Finset.sum S (fun z =>
          star (lift2Qubit n a b U z x) * lift2Qubit n a b U z y) := by
      symm
      refine Finset.sum_subset (Finset.subset_univ _) ?_
      intro z _ hzS
      have hnot : ¬ (∀ j : Fin n, j ≠ a → j ≠ b → qubitBit n z j = qubitBit n x j) := by
        intro hzx
        apply hzS
        rw [Finset.mem_image]
        refine ⟨twoQubitIdx n a b z, Finset.mem_univ _, ?_⟩
        apply eq_of_qubitBit_eq
        intro j
        by_cases hja : j = a
        · subst hja
          rw [qubitBit_set2Bits_eq_a]
          simp only [twoQubitIdx]
          have hb := qubitBit_lt_two n z b
          omega
        · by_cases hjb : j = b
          · subst hjb
            rw [qubitBit_set2Bits_eq_b n a j hab]
            simp only [twoQubitIdx]
            have ha := qubitBit_lt_two n z a
            have hb := qubitBit_lt_two n z j
            omega
          · rw [qubitBit_set2Bits_other n a b x _ j hja hjb]
            exact (hzx j hja hjb).symm
      have hfalse :
          ((List.finRange n).all (fun j => j == a || j == b || qubitBit n z j == qubitBit n x j)) = false := by
        cases hc : (List.finRange n).all (fun j => j == a || j == b || qubitBit n z j == qubitBit n x j)
        · rfl
        · exact absurd ((hcond_iff z x).mp hc) hnot
      simp [lift2Qubit, hfalse]
    rw [hsum_eq]
    have hinj : Set.InjOn (set2Bits n a b x) (Finset.univ : Finset (Fin 4)) := by
      intro q₁ _ q₂ _ hEq
      have := congrArg (twoQubitIdx n a b) hEq
      rwa [twoQubitIdx_set2Bits n a b hab, twoQubitIdx_set2Bits n a b hab] at this
    rw [Finset.sum_image hinj]
    have hterm : ∀ q : Fin 4,
        star (lift2Qubit n a b U (set2Bits n a b x q) x) *
          lift2Qubit n a b U (set2Bits n a b x q) y =
        star (U q (twoQubitIdx n a b x)) * U q (twoQubitIdx n a b y) := by
      intro q
      have hcx : (List.finRange n).all
          (fun j => j == a || j == b || qubitBit n (set2Bits n a b x q) j == qubitBit n x j) = true :=
        (hcond_iff _ _).mpr (fun j hja hjb => qubitBit_set2Bits_other n a b x q j hja hjb)
      have hcy : (List.finRange n).all
          (fun j => j == a || j == b || qubitBit n (set2Bits n a b x q) j == qubitBit n y j) = true :=
        (hcond_iff _ _).mpr (fun j hja hjb =>
          (qubitBit_set2Bits_other n a b x q j hja hjb).trans (hxy_other j hja hjb))
      simp only [lift2Qubit, hcx, hcy, ↓reduceIte, twoQubitIdx_set2Bits n a b hab]
    simp_rw [hterm]
    have hUU := congrFun (congrFun hU (twoQubitIdx n a b x)) (twoQubitIdx n a b y)
    simp only [Matrix.mul_apply, Matrix.conjTranspose_apply, Matrix.one_apply] at hUU
    rw [hUU]
    have hiff_xy : twoQubitIdx n a b x = twoQubitIdx n a b y ↔ x = y := by
      constructor
      · intro hq
        apply eq_of_qubitBit_eq
        intro j
        have hval := congrArg Fin.val hq
        unfold twoQubitIdx at hval
        simp only at hval
        have hxa := qubitBit_lt_two n x a
        have hxb := qubitBit_lt_two n x b
        have hya := qubitBit_lt_two n y a
        have hyb := qubitBit_lt_two n y b
        by_cases hja : j = a
        · subst hja; omega
        · by_cases hjb : j = b
          · subst hjb; omega
          · exact hxy_other j hja hjb
      · intro hEq; subst hEq; rfl
    simp [hiff_xy]
  · have hne : x ≠ y := by
      intro hEq; subst hEq; exact hxy_other (fun _ _ _ => rfl)
    simp only [hne, ↓reduceIte]
    refine Finset.sum_eq_zero fun z _ => ?_
    by_cases hzx : ∀ j : Fin n, j ≠ a → j ≠ b → qubitBit n z j = qubitBit n x j
    · have hzy : ¬ (∀ j : Fin n, j ≠ a → j ≠ b → qubitBit n z j = qubitBit n y j) := by
        intro hzy
        exact hxy_other fun j hja hjb => (hzx j hja hjb).symm.trans (hzy j hja hjb)
      have hfalse :
          ((List.finRange n).all (fun j => j == a || j == b || qubitBit n z j == qubitBit n y j)) = false := by
        cases hc : (List.finRange n).all (fun j => j == a || j == b || qubitBit n z j == qubitBit n y j)
        · rfl
        · exact absurd ((hcond_iff z y).mp hc) hzy
      simp [lift2Qubit, hfalse]
    · have hfalse :
          ((List.finRange n).all (fun j => j == a || j == b || qubitBit n z j == qubitBit n x j)) = false := by
        cases hc : (List.finRange n).all (fun j => j == a || j == b || qubitBit n z j == qubitBit n x j)
        · rfl
        · exact absurd ((hcond_iff z x).mp hc) hzx
      simp [lift2Qubit, hfalse]

private lemma isometry_mul {d : ℕ} {A B : Matrix (Fin d) (Fin d) ℂ}
    (hA : A.conjTranspose * A = 1) (hB : B.conjTranspose * B = 1) :
    (A * B).conjTranspose * (A * B) = 1 := by
  rw [Matrix.conjTranspose_mul, Matrix.mul_assoc, ← Matrix.mul_assoc A.conjTranspose A B,
      hA, Matrix.one_mul, hB]

private lemma eval2QubitLayer_isometry (n : ℕ)
    (L : List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ)) (hL : IsValid2QubitLayer n L) :
    (eval2QubitLayer n L).conjTranspose * eval2QubitLayer n L = 1 := by
  have hfold : ∀ (ls : List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ))
      (acc : Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ),
      acc.conjTranspose * acc = 1 →
      (∀ g ∈ ls, g.1 ≠ g.2.1 ∧ g.2.2.conjTranspose * g.2.2 = 1) →
      (ls.foldl (fun a g => a * lift2Qubit n g.1 g.2.1 g.2.2) acc).conjTranspose *
        (ls.foldl (fun a g => a * lift2Qubit n g.1 g.2.1 g.2.2) acc) = 1 := by
    intro ls
    induction ls with
    | nil => intro acc hacc _; exact hacc
    | cons g rest ih =>
      intro acc hacc hvalid
      simp only [List.foldl_cons]
      have hg := hvalid g (by simp)
      have hstep := isometry_mul hacc (lift2Qubit_conjTranspose_mul_self n g.1 g.2.1 hg.1 g.2.2 hg.2)
      exact ih _ hstep (fun g' hg' => hvalid g' (by simp [hg']))
  exact hfold L 1 (by simp) hL.2

private lemma mulVec_normSq_of_isometry {d : ℕ} (M : Matrix (Fin d) (Fin d) ℂ)
    (hM : M.conjTranspose * M = 1) (v : Fin d → ℂ) :
    Finset.sum Finset.univ (fun i : Fin d => Complex.normSq (Matrix.mulVec M v i)) =
      Finset.sum Finset.univ (fun i : Fin d => Complex.normSq (v i)) := by
  have hcomplex :
      Finset.sum Finset.univ (fun i : Fin d => star (Matrix.mulVec M v i) * Matrix.mulVec M v i) =
      Finset.sum Finset.univ (fun i : Fin d => star (v i) * v i) := by
    calc
      Finset.sum Finset.univ (fun i => star (Matrix.mulVec M v i) * Matrix.mulVec M v i)
          = Finset.sum Finset.univ (fun i =>
              Finset.sum Finset.univ (fun j => star (M i j * v j)) *
              Finset.sum Finset.univ (fun k => M i k * v k)) := by
            refine Finset.sum_congr rfl fun i _ => ?_
            simp [Matrix.mulVec, dotProduct, star_sum]
      _ = Finset.sum Finset.univ (fun j => Finset.sum Finset.univ (fun k =>
            star (v j) * (Finset.sum Finset.univ (fun i => star (M i j) * M i k)) * v k)) := by
            simp_rw [Finset.sum_mul, Finset.mul_sum]
            rw [Finset.sum_comm]
            refine Finset.sum_congr rfl fun j _ => ?_
            rw [Finset.sum_comm]
            refine Finset.sum_congr rfl fun k _ => ?_
            conv_rhs => rw [Finset.sum_mul]
            refine Finset.sum_congr rfl fun i _ => ?_
            rw [star_mul']
            ring
      _ = Finset.sum Finset.univ (fun j => Finset.sum Finset.univ (fun k =>
            star (v j) * (1 : Matrix (Fin d) (Fin d) ℂ) j k * v k)) := by
            refine Finset.sum_congr rfl fun j _ => Finset.sum_congr rfl fun k _ => ?_
            have hij := congrFun (congrFun hM j) k
            simp only [Matrix.mul_apply, Matrix.conjTranspose_apply] at hij
            rw [hij]
      _ = Finset.sum Finset.univ (fun j => star (v j) * v j) := by
            refine Finset.sum_congr rfl fun j _ => ?_
            rw [Finset.sum_eq_single j]
            · simp
            · intro k _ hkj
              have hne : j ≠ k := Ne.symm hkj
              rw [Matrix.one_apply_ne hne]
              simp
            · intro hj; exact absurd (Finset.mem_univ j) hj
  have hre := congrArg Complex.re hcomplex
  simp only [Complex.re_sum] at hre
  have hns : ∀ z : ℂ, (star z * z).re = Complex.normSq z := by
    intro z; simp [Complex.normSq_apply]
  simpa only [hns] using hre

private lemma evalCircuitState_normSq_eq_one (m : ℕ)
    (circ : List (List (Fin m × Fin m × Matrix (Fin 4) (Fin 4) ℂ)))
    (hvalid : ∀ L ∈ circ, IsValid2QubitLayer m L) :
    Finset.sum Finset.univ (fun x : Fin (2 ^ m) => Complex.normSq (evalCircuitState m circ x)) = 1 := by
  have hfold : ∀ (cs : List (List (Fin m × Fin m × Matrix (Fin 4) (Fin 4) ℂ)))
      (ψ : Fin (2 ^ m) → ℂ),
      Finset.sum Finset.univ (fun x => Complex.normSq (ψ x)) = 1 →
      (∀ L ∈ cs, IsValid2QubitLayer m L) →
      Finset.sum Finset.univ (fun x =>
        Complex.normSq ((cs.foldl (fun v L => Matrix.mulVec (eval2QubitLayer m L) v) ψ) x)) = 1 := by
    intro cs
    induction cs with
    | nil => intro ψ hψ _; exact hψ
    | cons L rest ih =>
      intro ψ hψ hcs
      simp only [List.foldl_cons]
      have hL := eval2QubitLayer_isometry m L (hcs L (by simp))
      have hstep := (mulVec_normSq_of_isometry (eval2QubitLayer m L) hL ψ).trans hψ
      exact ih _ hstep (fun L' hL' => hcs L' (by simp [hL']))
  apply hfold circ (basisZeroState m) _ hvalid
  rw [Finset.sum_eq_single ⟨0, Nat.two_pow_pos m⟩]
  · simp [basisZeroState]
  · intro x _ hx
    have hval : x.val ≠ 0 := fun h => hx (Fin.ext h)
    simp [basisZeroState, hval]
  · intro h; exact absurd (Finset.mem_univ _) h

private lemma walshHadamardMat_conjTranspose (n : ℕ) :
    (walshHadamardMat n).conjTranspose = walshHadamardMat n := by
  ext x y
  simp only [Matrix.conjTranspose_apply, walshHadamardMat, star_mul', star_inv₀, Complex.star_def]
  have hre : (starRingEnd ℂ) (Real.sqrt (2 ^ n : ℝ) : ℂ) = (Real.sqrt (2 ^ n : ℝ) : ℂ) :=
    Complex.conj_ofReal _
  have hpow : (starRingEnd ℂ) ((-1 : ℂ) ^ bitInnerProd n x y) = (-1 : ℂ) ^ bitInnerProd n y x := by
    rw [map_pow, map_neg, map_one]
    congr 1
    unfold bitInnerProd
    refine Finset.sum_congr rfl fun j _ => Nat.mul_comm _ _
  rw [hre, hpow]

private lemma walshHadamardMat_mul_self (n : ℕ) :
    walshHadamardMat n * walshHadamardMat n = 1 := by
  have hsum_sign : ∀ (k : ℕ) (x y : Fin (2 ^ k)),
      Finset.sum Finset.univ (fun z : Fin (2 ^ k) =>
        (-1 : ℂ) ^ (bitInnerProd k x z + bitInnerProd k z y)) =
      if x = y then ((2 ^ k : ℕ) : ℂ) else 0 := by
    intro k
    induction k with
    | zero =>
      intro x y
      have hx : x = ⟨0, by decide⟩ := Fin.ext (by omega)
      have hy : y = ⟨0, by decide⟩ := Fin.ext (by omega)
      subst hx; subst hy
      simp [bitInnerProd]
    | succ k ih =>
      intro x y
      let lo : Fin (2 ^ (k + 1)) → Fin (2 ^ k) := fun u => ⟨u.val % 2 ^ k, Nat.mod_lt _ (Nat.two_pow_pos k)⟩
      let hi : Fin (2 ^ (k + 1)) → Fin 2 := fun u => ⟨u.val / 2 ^ k,
        Nat.div_lt_of_lt_mul (by rw [← Nat.pow_succ]; exact u.isLt)⟩
      have hbit_lo : ∀ (u : Fin (2 ^ (k + 1))) (j : Fin k),
          qubitBit (k + 1) u j.castSucc = qubitBit k (lo u) j := by
        intro u j
        simp only [qubitBit, lo, Fin.val_castSucc]
        have hpow : 2 ^ k = 2 ^ (k - j.val) * 2 ^ j.val := by
          rw [← pow_add, Nat.sub_add_cancel (Nat.le_of_lt j.isLt)]
        have hdiv : u.val % (2 ^ (k - j.val) * 2 ^ j.val) / 2 ^ j.val =
            (u.val / 2 ^ j.val) % 2 ^ (k - j.val) := Nat.mod_mul_left_div_self _ _ _
        rw [hpow, hdiv]
        have heven : 2 ∣ 2 ^ (k - j.val) := dvd_pow_self 2 (by omega)
        exact (Nat.mod_mod_of_dvd _ heven).symm
      have hbit_hi : ∀ (u : Fin (2 ^ (k + 1))),
          qubitBit (k + 1) u (Fin.last k) = (hi u).val := by
        intro u
        simp only [qubitBit, hi, Fin.val_last]
        exact Nat.mod_eq_of_lt (Nat.div_lt_of_lt_mul (by rw [← Nat.pow_succ]; exact u.isLt))
      have hprod_split : ∀ (u v : Fin (2 ^ (k + 1))),
          bitInnerProd (k + 1) u v = bitInnerProd k (lo u) (lo v) + (hi u).val * (hi v).val := by
        intro u v
        unfold bitInnerProd
        rw [Fin.sum_univ_castSucc]
        simp only [hbit_lo, hbit_hi]
      -- Biject `Fin (2 ^ (k + 1))` with `Fin (2 ^ k) × Fin 2` via `joinIdx k 1`
      let e : Fin (2 ^ k) × Fin 2 ≃ Fin (2 ^ (k + 1)) :=
        { toFun := fun p => joinIdx k 1 p.1 p.2
          invFun := fun u => (lo u, hi u)
          left_inv := fun ⟨s, t⟩ => by
            ext
            · simp only [lo, joinIdx]
              rw [Nat.add_mul_mod_self_left, Nat.mod_eq_of_lt s.isLt]
            · simp only [hi, joinIdx]
              rw [Nat.add_mul_div_left _ _ (Nat.two_pow_pos k), Nat.div_eq_of_lt s.isLt, Nat.zero_add]
          right_inv := fun u => by
            apply Fin.ext
            simp only [joinIdx, lo, hi]
            have := Nat.mod_add_div u.val (2 ^ k)
            omega }
      rw [← Equiv.sum_comp e, Fintype.sum_prod_type]
      have hinner : ∀ (s : Fin (2 ^ k)) (t : Fin 2),
          (-1 : ℂ) ^ (bitInnerProd (k + 1) x (e (s, t)) + bitInnerProd (k + 1) (e (s, t)) y) =
          (-1 : ℂ) ^ (bitInnerProd k (lo x) s + bitInnerProd k s (lo y)) *
          (-1 : ℂ) ^ (((hi x).val + (hi y).val) * t.val) := by
        intro s t
        have hlo_e : lo (e (s, t)) = s := congrArg Prod.fst (e.left_inv (s, t))
        have hhi_e : hi (e (s, t)) = t := congrArg Prod.snd (e.left_inv (s, t))
        rw [hprod_split x _, hprod_split _ y, hlo_e, hhi_e, ← pow_add]
        congr 1; ring
      simp_rw [hinner, ← Finset.mul_sum, ← Finset.sum_mul, ih (lo x) (lo y)]
      rw [Fin.sum_univ_two]
      simp only [Fin.val_zero, mul_zero, pow_zero, Fin.val_one, mul_one]
      have hxy_iff : x = y ↔ lo x = lo y ∧ hi x = hi y := by
        constructor
        · intro h; subst h; exact ⟨rfl, rfl⟩
        · rintro ⟨h1, h2⟩
          have heq : (lo x, hi x) = (lo y, hi y) := Prod.ext h1 h2
          exact e.symm.injective heq
      have hxi := (hi x).isLt
      have hyi := (hi y).isLt
      by_cases hhi_eq : hi x = hi y
      · have hval : (hi x).val = (hi y).val := congrArg Fin.val hhi_eq
        have heven : (-1 : ℂ) ^ ((hi x).val + (hi y).val) = 1 := by
          rw [hval, ← two_mul, pow_mul]; norm_num
        rw [heven]
        by_cases hlo_eq : lo x = lo y
        · have hxy : x = y := hxy_iff.mpr ⟨hlo_eq, hhi_eq⟩
          simp only [hxy, ↓reduceIte, pow_succ, Nat.cast_mul, Nat.cast_ofNat]
          ring
        · have hxy : x ≠ y := fun h => hlo_eq (hxy_iff.mp h).1
          simp [hlo_eq, hxy]
      · have hne_val : (hi x).val ≠ (hi y).val := fun h => hhi_eq (Fin.ext h)
        have hsum1 : (hi x).val + (hi y).val = 1 := by omega
        have hxy : x ≠ y := fun h => hhi_eq (hxy_iff.mp h).2
        simp [hsum1, hxy]
  ext x y
  simp only [Matrix.mul_apply, walshHadamardMat, Matrix.one_apply]
  have hfactor :
      Finset.sum Finset.univ (fun z : Fin (2 ^ n) =>
        ((Real.sqrt (2 ^ n : ℝ) : ℂ)⁻¹ * (-1 : ℂ) ^ bitInnerProd n z x) *
        ((Real.sqrt (2 ^ n : ℝ) : ℂ)⁻¹ * (-1 : ℂ) ^ bitInnerProd n y z)) =
      (((Real.sqrt (2 ^ n : ℝ) : ℂ)⁻¹) ^ 2) *
      Finset.sum Finset.univ (fun z : Fin (2 ^ n) =>
        (-1 : ℂ) ^ (bitInnerProd n x z + bitInnerProd n z y)) := by
    rw [Finset.mul_sum]
    refine Finset.sum_congr rfl fun z _ => ?_
    have hc1 : bitInnerProd n z x = bitInnerProd n x z := by
      unfold bitInnerProd; exact Finset.sum_congr rfl fun _ _ => Nat.mul_comm _ _
    have hc2 : bitInnerProd n y z = bitInnerProd n z y := by
      unfold bitInnerProd; exact Finset.sum_congr rfl fun _ _ => Nat.mul_comm _ _
    rw [hc1, hc2, pow_add]; ring
  rw [hfactor, hsum_sign n x y]
  have hsq : ((Real.sqrt (2 ^ n : ℝ) : ℂ)⁻¹) ^ 2 * ((2 ^ n : ℕ) : ℂ) = 1 := by
    have h2pos : (0 : ℝ) < (2 ^ n : ℝ) := by positivity
    have hsq_r : (Real.sqrt (2 ^ n : ℝ)) ^ 2 = (2 ^ n : ℝ) := Real.sq_sqrt (le_of_lt h2pos)
    have hne : ((2 ^ n : ℝ) : ℂ) ≠ 0 := by exact_mod_cast (ne_of_gt h2pos)
    have hcast : ((2 ^ n : ℕ) : ℂ) = ((2 ^ n : ℝ) : ℂ) := by norm_cast
    rw [hcast, inv_pow, ← Complex.ofReal_pow, hsq_r, inv_mul_cancel₀ hne]
  split_ifs with hxy
  · exact hsq
  · simp

private lemma zBasisMass_univ_eq (n a : ℕ) (ψ : Fin (2 ^ (n + a)) → ℂ) :
    zBasisMass n a ψ Finset.univ =
      Finset.sum Finset.univ (fun idx : Fin (2 ^ (n + a)) => Complex.normSq (ψ idx)) := by
  unfold zBasisMass zBasisProb ancSlice
  let e : Fin (2 ^ n) × Fin (2 ^ a) ≃ Fin (2 ^ (n + a)) :=
    { toFun := fun p => joinIdx n a p.1 p.2
      invFun := fun idx =>
        (⟨idx.val % 2 ^ n, Nat.mod_lt _ (Nat.two_pow_pos n)⟩,
         ⟨idx.val / 2 ^ n,
           Nat.div_lt_of_lt_mul (by rw [← Nat.pow_add]; exact idx.isLt)⟩)
      left_inv := fun ⟨s, t⟩ => by
        ext
        · simp [joinIdx, Nat.add_mul_mod_self_left, Nat.mod_eq_of_lt s.isLt]
        · simp [joinIdx, Nat.add_mul_div_left _ _ (Nat.two_pow_pos n), Nat.div_eq_of_lt s.isLt]
      right_inv := fun idx => by
        apply Fin.ext
        simp only [joinIdx]
        have := Nat.mod_add_div idx.val (2 ^ n)
        omega }
  rw [← Fintype.sum_prod_type']
  change Finset.sum Finset.univ (fun p => Complex.normSq (ψ (e p))) = _
  exact Equiv.sum_comp e (fun idx => Complex.normSq (ψ idx))

private lemma xBasisMass_univ_eq (n a : ℕ) (ψ : Fin (2 ^ (n + a)) → ℂ) :
    xBasisMass n a ψ Finset.univ = zBasisMass n a ψ Finset.univ := by
  unfold xBasisMass xBasisProb zBasisMass zBasisProb
  rw [Finset.sum_comm]
  conv_rhs => rw [Finset.sum_comm]
  refine Finset.sum_congr rfl fun t _ => ?_
  have hH : (walshHadamardMat n).conjTranspose * walshHadamardMat n = 1 := by
    rw [walshHadamardMat_conjTranspose, walshHadamardMat_mul_self]
  exact mulVec_normSq_of_isometry (walshHadamardMat n) hH (ancSlice n a ψ t)

/-! ### Part 3: Exact CSS Energy Decomposition, Markov & Greedy Cluster Packing -/

private lemma matQuadForm_zCheckProj (n : ℕ) (S : Finset (Fin n)) (v : Fin (2 ^ n) → ℂ) :
    (matQuadForm (2 ^ n) (zCheckProj n S) v).re =
      Finset.sum Finset.univ (fun x : Fin (2 ^ n) =>
        if checkParity n S x = 1 then Complex.normSq (v x) else 0) := by
  unfold matQuadForm
  rw [Complex.re_sum]
  refine Finset.sum_congr rfl fun x _ => ?_
  have hmv : Matrix.mulVec (zCheckProj n S) v x =
      if checkParity n S x = 1 then v x else 0 := by
    simp only [Matrix.mulVec, dotProduct]
    rw [Finset.sum_eq_single x]
    · simp [zCheckProj]
    · intro y _ hyx; simp [zCheckProj, Ne.symm hyx]
    · intro hx; exact absurd (Finset.mem_univ x) hx
  rw [hmv]
  split_ifs
  · simp [Complex.normSq_apply]
  · simp

private lemma matQuadForm_xCheckProj (n : ℕ) (S : Finset (Fin n)) (v : Fin (2 ^ n) → ℂ) :
    (matQuadForm (2 ^ n) (xCheckProj n S) v).re =
      Finset.sum Finset.univ (fun y : Fin (2 ^ n) =>
        if checkParity n S y = 1 then Complex.normSq (walshHadamardVec n v y) else 0) := by
  have hquad : matQuadForm (2 ^ n) (xCheckProj n S) v =
      matQuadForm (2 ^ n) (zCheckProj n S) (walshHadamardVec n v) := by
    unfold matQuadForm xCheckProj walshHadamardVec
    have hH := walshHadamardMat_conjTranspose n
    calc
      Finset.sum Finset.univ (fun x =>
          star (v x) * Matrix.mulVec (walshHadamardMat n * zCheckProj n S * walshHadamardMat n) v x)
          = Finset.sum Finset.univ (fun x =>
              star (v x) * Matrix.mulVec (walshHadamardMat n)
                (Matrix.mulVec (zCheckProj n S) (Matrix.mulVec (walshHadamardMat n) v)) x) := by
            refine Finset.sum_congr rfl fun x _ => ?_
            rw [Matrix.mulVec_mulVec, Matrix.mulVec_mulVec]
      _ = Finset.sum Finset.univ (fun y =>
            star (Matrix.mulVec (walshHadamardMat n) v y) *
              Matrix.mulVec (zCheckProj n S) (Matrix.mulVec (walshHadamardMat n) v) y) := by
            set w := Matrix.mulVec (zCheckProj n S) (Matrix.mulVec (walshHadamardMat n) v)
            simp only [Matrix.mulVec, dotProduct, Finset.mul_sum, Finset.sum_mul, star_sum]
            rw [Finset.sum_comm]
            refine Finset.sum_congr rfl fun y _ => ?_
            refine Finset.sum_congr rfl fun x _ => ?_
            have hxy := congrFun (congrFun hH x) y
            simp only [Matrix.conjTranspose_apply] at hxy
            rw [star_mul', hxy]; ring
  rw [hquad]
  exact matQuadForm_zCheckProj n S (walshHadamardVec n v)

private lemma css_energy_decomp {n : ℕ} (C : CSSCode n) (a : ℕ) (ψ : Fin (2 ^ (n + a)) → ℂ) :
    (ancillaQuadForm n a (localProjectorHam (2 ^ n) (C.mX + C.mZ) (cssProjectorFamily C)) ψ).re =
      Finset.sum Finset.univ (fun y : Fin (2 ^ n) =>
        (xSyndromeWeight C y : ℝ) * xBasisProb n a ψ y) +
      Finset.sum Finset.univ (fun x : Fin (2 ^ n) =>
        (zSyndromeWeight C x : ℝ) * zBasisProb n a ψ x) := by
  have hlin : ∀ v : Fin (2 ^ n) → ℂ,
      (matQuadForm (2 ^ n) (localProjectorHam (2 ^ n) (C.mX + C.mZ) (cssProjectorFamily C)) v).re =
        Finset.sum Finset.univ (fun idx : Fin (C.mX + C.mZ) =>
          (matQuadForm (2 ^ n) (cssProjectorFamily C idx) v).re) := by
    intro v
    unfold matQuadForm localProjectorHam
    have hsum_mv : ∀ i : Fin (2 ^ n),
        Matrix.mulVec (Finset.sum Finset.univ (cssProjectorFamily C)) v i =
          Finset.sum Finset.univ (fun idx => Matrix.mulVec (cssProjectorFamily C idx) v i) := by
      intro i
      simp only [Matrix.mulVec, dotProduct, Matrix.sum_apply, Finset.sum_mul]
      rw [Finset.sum_comm]
    simp_rw [hsum_mv, Finset.mul_sum]
    rw [Finset.sum_comm, Complex.re_sum]
  unfold ancillaQuadForm
  rw [Complex.re_sum]
  simp_rw [hlin]
  rw [Finset.sum_comm]
  rw [Fin.sum_univ_add]
  congr 1
  · -- X-checks sum
    have hX : ∀ i : Fin C.mX,
        cssProjectorFamily C (Fin.castAdd C.mZ i) = xCheckProj n (C.xChecks i) := by
      intro i
      simp [cssProjectorFamily, i.isLt]
    simp_rw [hX, matQuadForm_xCheckProj]
    rw [Finset.sum_comm]
    calc
      Finset.sum Finset.univ (fun t : Fin (2 ^ a) =>
        Finset.sum Finset.univ (fun i : Fin C.mX =>
          Finset.sum Finset.univ (fun y : Fin (2 ^ n) =>
            if checkParity n (C.xChecks i) y = 1 then
              Complex.normSq (walshHadamardVec n (ancSlice n a ψ t) y)
            else 0)))
          = Finset.sum Finset.univ (fun y : Fin (2 ^ n) =>
              Finset.sum Finset.univ (fun i : Fin C.mX =>
                if checkParity n (C.xChecks i) y = 1 then xBasisProb n a ψ y else 0)) := by
            rw [Finset.sum_comm]
            conv_lhs =>
              arg 2; ext i; rw [Finset.sum_comm]
            rw [Finset.sum_comm]
            refine Finset.sum_congr rfl fun y _ => Finset.sum_congr rfl fun i _ => ?_
            split_ifs
            · rfl
            · simp
      _ = Finset.sum Finset.univ (fun y : Fin (2 ^ n) =>
            (xSyndromeWeight C y : ℝ) * xBasisProb n a ψ y) := by
            refine Finset.sum_congr rfl fun y _ => ?_
            rw [← Finset.sum_filter, Finset.sum_const, nsmul_eq_mul]
            rfl
  · -- Z-checks sum
    have hZ : ∀ j : Fin C.mZ,
        cssProjectorFamily C (Fin.natAdd C.mX j) = zCheckProj n (C.zChecks j) := by
      intro j
      have hnot : ¬ (C.mX + j.val < C.mX) := by omega
      simp [cssProjectorFamily, hnot]
    simp_rw [hZ, matQuadForm_zCheckProj]
    rw [Finset.sum_comm]
    calc
      Finset.sum Finset.univ (fun t : Fin (2 ^ a) =>
        Finset.sum Finset.univ (fun j : Fin C.mZ =>
          Finset.sum Finset.univ (fun x : Fin (2 ^ n) =>
            if checkParity n (C.zChecks j) x = 1 then
              Complex.normSq (ancSlice n a ψ t x)
            else 0)))
          = Finset.sum Finset.univ (fun x : Fin (2 ^ n) =>
              Finset.sum Finset.univ (fun j : Fin C.mZ =>
                if checkParity n (C.zChecks j) x = 1 then zBasisProb n a ψ x else 0)) := by
            rw [Finset.sum_comm]
            conv_lhs =>
              arg 2; ext j; rw [Finset.sum_comm]
            rw [Finset.sum_comm]
            refine Finset.sum_congr rfl fun x _ => Finset.sum_congr rfl fun j _ => ?_
            split_ifs
            · rfl
            · simp
      _ = Finset.sum Finset.univ (fun x : Fin (2 ^ n) =>
            (zSyndromeWeight C x : ℝ) * zBasisProb n a ψ x) := by
            refine Finset.sum_congr rfl fun x _ => ?_
            rw [← Finset.sum_filter, Finset.sum_const, nsmul_eq_mul]
            rfl

private lemma markov_low_syndrome {α : Type*} [Fintype α] [DecidableEq α]
    (w : α → ℝ) (p : α → ℝ) (T : ℝ)
    (hw : ∀ x, 0 ≤ w x) (hp : ∀ x, 0 ≤ p x) (hsum1 : Finset.sum Finset.univ p = 1)
    (hT : 0 < T) (hexp : Finset.sum Finset.univ (fun x => w x * p x) ≤ T / 8) :
    7 / 8 ≤ Finset.sum (Finset.univ.filter (fun x => w x ≤ T)) p := by
  let S := Finset.univ.filter (fun x => w x ≤ T)
  let Sc := Finset.univ.filter (fun x => ¬ (w x ≤ T))
  have hpart : Finset.sum S p + Finset.sum Sc p = 1 := by
    rw [← hsum1]
    exact Finset.sum_filter_add_sum_filter_not Finset.univ (fun x => w x ≤ T) p
  have htail : T * Finset.sum Sc p ≤ T / 8 := by
    calc
      T * Finset.sum Sc p = Finset.sum Sc (fun x => T * p x) := by rw [Finset.mul_sum]
      _ ≤ Finset.sum Sc (fun x => w x * p x) := by
            refine Finset.sum_le_sum fun x hx => ?_
            have hgt : T < w x := lt_of_not_ge (Finset.mem_filter.mp hx).2
            exact mul_le_mul_of_nonneg_right (le_of_lt hgt) (hp x)
      _ ≤ Finset.sum Finset.univ (fun x => w x * p x) :=
            Finset.sum_le_univ_sum_of_nonneg fun x => mul_nonneg (hw x) (hp x)
      _ ≤ T / 8 := hexp
  have hSc : Finset.sum Sc p ≤ 1 / 8 := by nlinarith
  linarith

private lemma greedy_cluster_pack {α : Type*} [DecidableEq α] (F : Finset α) (w : α → ℝ)
    (_hw_nn : ∀ A ∈ F, 0 ≤ w A)
    (hw_lt : ∀ A ∈ F, w A < 5 / 8)
    (hsum : 7 / 8 ≤ Finset.sum F w) :
    ∃ G ⊆ F, (1 / 8 ≤ Finset.sum G w) ∧ (1 / 8 ≤ Finset.sum (F \ G) w) := by
  let cands := F.powerset.filter (fun G => 1 / 8 ≤ Finset.sum G w)
  have hne : cands.Nonempty := by
    refine ⟨F, Finset.mem_filter.mpr ⟨Finset.mem_powerset_self F, by linarith⟩⟩
  obtain ⟨G, hG_mem, hG_min⟩ := Finset.exists_min_image cands Finset.card hne
  have hG_sub : G ⊆ F := Finset.mem_powerset.mp (Finset.mem_filter.mp hG_mem).1
  have hG_ge : 1 / 8 ≤ Finset.sum G w := (Finset.mem_filter.mp hG_mem).2
  have hG_ne : G.Nonempty := by
    by_contra hemp
    rw [Finset.not_nonempty_iff_eq_empty] at hemp
    subst hemp
    simp at hG_ge
    linarith
  obtain ⟨A₀, hA₀⟩ := hG_ne
  have hErase_lt : Finset.sum (G.erase A₀) w < 1 / 8 := by
    by_contra hge
    push Not at hge
    have hmem : G.erase A₀ ∈ cands :=
      Finset.mem_filter.mpr ⟨Finset.mem_powerset.mpr (Finset.Subset.trans (Finset.erase_subset _ _) hG_sub), hge⟩
    have hcard := hG_min (G.erase A₀) hmem
    have hlt := Finset.card_erase_lt_of_mem hA₀
    omega
  have hG_sum_eq : Finset.sum G w = Finset.sum (G.erase A₀) w + w A₀ :=
    (Finset.sum_erase_add G w hA₀).symm
  have hG_lt_34 : Finset.sum G w < 3 / 4 := by
    have hA₀_lt := hw_lt A₀ (hG_sub hA₀)
    linarith
  have hsplit : Finset.sum (F \ G) w + Finset.sum G w = Finset.sum F w :=
    Finset.sum_sdiff hG_sub
  refine ⟨G, hG_sub, hG_ge, by linarith⟩

private lemma setHammingDist_biUnion_ge {n : ℕ} (F G : Finset (Finset (Fin (2 ^ n))))
    (hG : G ⊆ F) (δ : ℝ)
    (hsep : ∀ A ∈ F, ∀ B ∈ F, A ≠ B → δ * (n : ℝ) ≤ (setHammingDist n A B : ℝ))
    (hδ : δ ≤ 1) :
    δ * (n : ℝ) ≤ (setHammingDist n (G.biUnion id) ((F \ G).biUnion id) : ℝ) := by
  let S₁ := G.biUnion id
  let S₂ := (F \ G).biUnion id
  let imgs := (S₁ ×ˢ S₂).image (fun p => qubitHammingDist n p.1 p.2)
  unfold setHammingDist
  cases hmin : imgs.min with
  | top =>
      simp only [WithTop.untopD_top]
      have hn : (0 : ℝ) ≤ (n : ℝ) := Nat.cast_nonneg n
      nlinarith
  | coe d =>
      simp only [WithTop.untopD_coe]
      have hd_mem : d ∈ imgs := Finset.mem_of_min hmin
      obtain ⟨⟨x, y⟩, hxy, rfl⟩ := Finset.mem_image.mp hd_mem
      obtain ⟨hx, hy⟩ := Finset.mem_product.mp hxy
      obtain ⟨A, hAG, hxA⟩ := Finset.mem_biUnion.mp hx
      obtain ⟨B, hBFG, hyB⟩ := Finset.mem_biUnion.mp hy
      have hAF : A ∈ F := hG hAG
      have hBF : B ∈ F := (Finset.mem_sdiff.mp hBFG).1
      have hBnotG : B ∉ G := (Finset.mem_sdiff.mp hBFG).2
      have hne : A ≠ B := fun hEq => hBnotG (hEq ▸ hAG)
      have hAB := hsep A hAF B hBF hne
      have hd_ge : setHammingDist n A B ≤ qubitHammingDist n x y := by
        unfold setHammingDist
        let imgAB := (A ×ˢ B).image (fun p => qubitHammingDist n p.1 p.2)
        have hmem_AB : qubitHammingDist n x y ∈ imgAB :=
          Finset.mem_image.mpr ⟨(x, y), Finset.mem_product.mpr ⟨hxA, hyB⟩, rfl⟩
        cases hminAB : imgAB.min with
        | top =>
            have hemp := Finset.min_eq_top.mp hminAB
            rw [hemp] at hmem_AB
            exact absurd hmem_AB (Finset.notMem_empty _)
        | coe dAB =>
            simp only [WithTop.untopD_coe]
            exact Finset.min_le_of_eq hmem_AB hminAB
      have hd_ge_r : (setHammingDist n A B : ℝ) ≤ (qubitHammingDist n x y : ℝ) := by exact_mod_cast hd_ge
      exact le_trans hAB hd_ge_r

/-- Theorem 3 (Anshu–Breuckmann–Nirkhe 2022 Master Assembly):
    Pillar Q1 (`ABN_LightConeConcentration`) + Pillar Q2 (`ABN_FourierClusterUncertainty`) +
    Pillar Q3 (`ABN_ExistsClusteredGoodCSS`) imply `NLTSLogDepthV2`! -/
theorem abn_three_pillars_imply_nlts :
    ABN_LightConeConcentration →
    ABN_FourierClusterUncertainty →
    ABN_ExistsClusteredGoodCSS →
    NLTSLogDepthV2 := by
  rintro ⟨c_lc, B, hc_lc, hB_gt1, hLC⟩ hUnc ⟨q, g, ε₀, δ, η, hε₀, hδ, hη, hCSS⟩
  have hlogB_pos : 0 < Real.log B := Real.log_pos hB_gt1
  set δ' : ℝ := min δ 1 with hδ'_def
  have hδ'_pos : 0 < δ' := lt_min hδ zero_lt_one
  have hδ'_le1 : δ' ≤ 1 := min_le_right δ 1
  have hδ'_le : δ' ≤ δ := min_le_left δ 1
  -- Pick `N_unc` large enough that `exp(-η * n) < 1 / 16` (so `√(exp(-η*n)) < 1/4`)
  obtain ⟨N_unc, hN_unc⟩ := exists_nat_gt (Real.log 16 / η)
  -- Pick `N_lc` large enough that `(c_lc * δ'^2 / Real.log 64) * √n ≥ 1`
  have hlog64_pos : 0 < Real.log 64 := Real.log_pos (by norm_num)
  have hK_pos : 0 < c_lc * δ' ^ 2 / Real.log 64 := by positivity
  obtain ⟨N_lc, hN_lc⟩ := exists_nat_gt ((Real.log 64 / (c_lc * δ' ^ 2)) ^ 2)
  let N_thr := max (max N_unc N_lc) 2
  refine ⟨q, g, ε₀ / 8, 1 / (2 * Real.log B), by linarith, by positivity, ?_⟩
  intro N₀
  obtain ⟨n, C, hn_ge, hm_ge, hff, hloc, FZ, FX, hcovZ, hcovX, hsepZ, hsepX, hsize⟩ :=
    hCSS (max N₀ N_thr)
  have hn_max : max N₀ 2 ≤ n := by omega
  have hn_pos : (0 : ℝ) < (n : ℝ) := by
    have : 2 ≤ n := by omega
    exact_mod_cast (by omega : 0 < n)
  have hn_ge_unc : (N_unc : ℝ) ≤ (n : ℝ) := by
    have : N_unc ≤ n := by omega
    exact_mod_cast this
  have hn_ge_lc : (N_lc : ℝ) ≤ (n : ℝ) := by
    have : N_lc ≤ n := by omega
    exact_mod_cast this
  refine ⟨n, C.mX + C.mZ, hn_max, hm_ge, cssProjectorFamily C, hff, hloc, ?_⟩
  intro a circ hvalid henergy
  set ψ := evalCircuitState (n + a) circ
  have hnorm1 : Finset.sum Finset.univ (fun idx : Fin (2 ^ (n + a)) => Complex.normSq (ψ idx)) = 1 :=
    evalCircuitState_normSq_eq_one (n + a) circ hvalid
  have hZ1 : zBasisMass n a ψ Finset.univ = 1 := (zBasisMass_univ_eq n a ψ).trans hnorm1
  have hX1 : xBasisMass n a ψ Finset.univ = 1 := (xBasisMass_univ_eq n a ψ).trans hZ1
  have hprobZ_nn : ∀ x, 0 ≤ zBasisProb n a ψ x := fun x =>
    Finset.sum_nonneg fun t _ => Complex.normSq_nonneg _
  have hprobX_nn : ∀ y, 0 ≤ xBasisProb n a ψ y := fun y =>
    Finset.sum_nonneg fun t _ => Complex.normSq_nonneg _
  -- Step 1: Energy decomposition + Markov on both Z and X bases
  have hdecomp := css_energy_decomp C a ψ
  rw [hdecomp] at henergy
  have hX_sum_nn : 0 ≤ Finset.sum Finset.univ (fun y : Fin (2 ^ n) =>
      (xSyndromeWeight C y : ℝ) * xBasisProb n a ψ y) :=
    Finset.sum_nonneg fun y _ => mul_nonneg (Nat.cast_nonneg _) (hprobX_nn y)
  have hZ_sum_nn : 0 ≤ Finset.sum Finset.univ (fun x : Fin (2 ^ n) =>
      (zSyndromeWeight C x : ℝ) * zBasisProb n a ψ x) :=
    Finset.sum_nonneg fun x _ => mul_nonneg (Nat.cast_nonneg _) (hprobZ_nn x)
  set T : ℝ := ε₀ * ((C.mX + C.mZ : ℕ) : ℝ)
  have hT_pos : 0 < T := by
    have hm_pos : (0 : ℝ) < ((C.mX + C.mZ : ℕ) : ℝ) := by exact_mod_cast (by omega : 0 < C.mX + C.mZ)
    exact mul_pos hε₀ hm_pos
  have hZ_exp : Finset.sum Finset.univ (fun x : Fin (2 ^ n) =>
      (zSyndromeWeight C x : ℝ) * zBasisProb n a ψ x) ≤ T / 8 := by linarith
  have hX_exp : Finset.sum Finset.univ (fun y : Fin (2 ^ n) =>
      (xSyndromeWeight C y : ℝ) * xBasisProb n a ψ y) ≤ T / 8 := by linarith
  have hZ_markov : 7 / 8 ≤ zBasisMass n a ψ (lowZSyndromeSet C T) :=
    markov_low_syndrome (fun x => (zSyndromeWeight C x : ℝ)) (zBasisProb n a ψ) T
      (fun _ => Nat.cast_nonneg _) hprobZ_nn hZ1 hT_pos hZ_exp
  have hX_markov : 7 / 8 ≤ xBasisMass n a ψ (lowXSyndromeSet C T) :=
    markov_low_syndrome (fun y => (xSyndromeWeight C y : ℝ)) (xBasisProb n a ψ) T
      (fun _ => Nat.cast_nonneg _) hprobX_nn hX1 hT_pos hX_exp
  have hFZ_sum : 7 / 8 ≤ Finset.sum FZ (fun A => zBasisMass n a ψ A) := by
    have hbiU : zBasisMass n a ψ (FZ.biUnion id) = Finset.sum FZ (fun A => zBasisMass n a ψ A) := by
      unfold zBasisMass
      exact Finset.sum_biUnion (fun A hA B hB hne => (hsepZ A hA B hB hne).1)
    rw [← hbiU]
    exact le_trans hZ_markov (Finset.sum_le_sum_of_subset_of_nonneg hcovZ (fun x _ _ => hprobZ_nn x))
  have hFX_sum : 7 / 8 ≤ Finset.sum FX (fun B => xBasisMass n a ψ B) := by
    have hbiU : xBasisMass n a ψ (FX.biUnion id) = Finset.sum FX (fun B => xBasisMass n a ψ B) := by
      unfold xBasisMass
      exact Finset.sum_biUnion (fun A hA B hB hne => (hsepX A hA B hB hne).1)
    rw [← hbiU]
    exact le_trans hX_markov (Finset.sum_le_sum_of_subset_of_nonneg hcovX (fun y _ _ => hprobX_nn y))
  -- Step 2: Pillar Q2 rules out simultaneous heavy Z-cluster and heavy X-cluster
  have h_not_both_heavy :
      (∀ A ∈ FZ, zBasisMass n a ψ A < 5 / 8) ∨ (∀ B ∈ FX, xBasisMass n a ψ B < 5 / 8) := by
    by_contra hboth
    push Not at hboth
    obtain ⟨⟨A, hAFZ, hAZ⟩, ⟨B, hBFX, hBX⟩⟩ := hboth
    have hU := hUnc n a ψ hnorm1 A B
    have hsz := hsize A hAFZ B hBFX
    have h2n_pos : (0 : ℝ) < (2 : ℝ) ^ n := by positivity
    have hdiv : ((A.card * B.card : ℕ) : ℝ) / ((2 : ℝ) ^ n) ≤ Real.exp (-η * (n : ℝ)) := by
      rw [div_le_iff₀ h2n_pos]
      linarith
    have hexp_lt : Real.exp (-η * (n : ℝ)) < 1 / 16 := by
      have hgt : Real.log 16 < η * (n : ℝ) := by
        have h1 : Real.log 16 / η < (N_unc : ℝ) := hN_unc
        have h2 : Real.log 16 / η < (n : ℝ) := lt_of_lt_of_le h1 hn_ge_unc
        have h3 := (div_lt_iff₀ hη).mp h2
        linarith
      have hneg : -η * (n : ℝ) < -Real.log 16 := by linarith
      have hexp16 : Real.exp (-Real.log 16) = 1 / 16 := by
        rw [Real.exp_neg, Real.exp_log (by norm_num)]
        norm_num
      rw [← hexp16]
      exact Real.exp_lt_exp.mpr hneg
    have hsqrt_lt : Real.sqrt (((A.card * B.card : ℕ) : ℝ) / ((2 : ℝ) ^ n)) < 1 / 4 := by
      have hlt : ((A.card * B.card : ℕ) : ℝ) / ((2 : ℝ) ^ n) < (1 / 4 : ℝ) ^ 2 := by
        linarith
      calc
        Real.sqrt (((A.card * B.card : ℕ) : ℝ) / ((2 : ℝ) ^ n))
            < Real.sqrt ((1 / 4 : ℝ) ^ 2) := Real.sqrt_lt_sqrt (by positivity) hlt
        _ = 1 / 4 := Real.sqrt_sq (by norm_num)
    linarith
  -- Step 3: Greedy cluster packing + Pillar Q1 yields `1 / 64 ≤ exp(-c_lc * (δ' n)^2 / (n * B^d))`
  have hLC_bound :
      (1 / 64 : ℝ) ≤ Real.exp (-c_lc * (δ' * (n : ℝ)) ^ 2 / ((n : ℝ) * B ^ circ.length)) := by
    have hfinish : ∀ (S₁ S₂ : Finset (Fin (2 ^ n))),
        δ' * (n : ℝ) ≤ (setHammingDist n S₁ S₂ : ℝ) →
        (1 / 64 : ℝ) ≤ Real.exp (-c_lc * ((setHammingDist n S₁ S₂ : ℝ) ^ 2) /
          ((n : ℝ) * B ^ circ.length)) →
        (1 / 64 : ℝ) ≤ Real.exp (-c_lc * (δ' * (n : ℝ)) ^ 2 / ((n : ℝ) * B ^ circ.length)) := by
      intro S₁ S₂ hΔ hbd
      have hden_pos : 0 < (n : ℝ) * B ^ circ.length := by
        have hBpos : 0 < B := by linarith
        positivity
      have hsq : (δ' * (n : ℝ)) ^ 2 ≤ (setHammingDist n S₁ S₂ : ℝ) ^ 2 := by
        have hnn : 0 ≤ δ' * (n : ℝ) := by positivity
        nlinarith
      have hnum : -c_lc * (setHammingDist n S₁ S₂ : ℝ) ^ 2 ≤ -c_lc * (δ' * (n : ℝ)) ^ 2 := by
        nlinarith
      have hdiv : -c_lc * (setHammingDist n S₁ S₂ : ℝ) ^ 2 / ((n : ℝ) * B ^ circ.length) ≤
          -c_lc * (δ' * (n : ℝ)) ^ 2 / ((n : ℝ) * B ^ circ.length) :=
        div_le_div_of_nonneg_right hnum (le_of_lt hden_pos)
      exact le_trans hbd (Real.exp_le_exp.mpr hdiv)
    rcases h_not_both_heavy with hZ_light | hX_light
    · obtain ⟨G, hG_sub, hG1, hG2⟩ := greedy_cluster_pack FZ (fun A => zBasisMass n a ψ A)
        (fun A _ => Finset.sum_nonneg fun x _ => hprobZ_nn x) hZ_light hFZ_sum
      let S₁ := G.biUnion id
      let S₂ := (FZ \ G).biUnion id
      have hS₁ : 1 / 8 ≤ zBasisMass n a ψ S₁ := by
        have : zBasisMass n a ψ S₁ = Finset.sum G (fun A => zBasisMass n a ψ A) :=
          Finset.sum_biUnion (fun A hA B hB hne => (hsepZ A (hG_sub hA) B (hG_sub hB) hne).1)
        linarith
      have hS₂ : 1 / 8 ≤ zBasisMass n a ψ S₂ := by
        have : zBasisMass n a ψ S₂ = Finset.sum (FZ \ G) (fun A => zBasisMass n a ψ A) :=
          Finset.sum_biUnion (fun A hA B hB hne =>
            (hsepZ A (Finset.mem_sdiff.mp hA).1 B (Finset.mem_sdiff.mp hB).1 hne).1)
        linarith
      have hΔ : δ' * (n : ℝ) ≤ (setHammingDist n S₁ S₂ : ℝ) :=
        setHammingDist_biUnion_ge FZ G hG_sub δ'
          (fun A hA B hB hne => le_trans (mul_le_mul_of_nonneg_right hδ'_le (le_of_lt hn_pos))
            (hsepZ A hA B hB hne).2) hδ'_le1
      have hlc := (hLC n a (by omega) circ hvalid S₁ S₂).1
      have hprod : (1 / 64 : ℝ) ≤ zBasisMass n a ψ S₁ * zBasisMass n a ψ S₂ := by
        have hmul := mul_le_mul hS₁ hS₂ (by norm_num) (by linarith)
        linarith
      exact hfinish S₁ S₂ hΔ (le_trans hprod hlc)
    · obtain ⟨G, hG_sub, hG1, hG2⟩ := greedy_cluster_pack FX (fun B => xBasisMass n a ψ B)
        (fun B _ => Finset.sum_nonneg fun y _ => hprobX_nn y) hX_light hFX_sum
      let S₁ := G.biUnion id
      let S₂ := (FX \ G).biUnion id
      have hS₁ : 1 / 8 ≤ xBasisMass n a ψ S₁ := by
        have : xBasisMass n a ψ S₁ = Finset.sum G (fun B => xBasisMass n a ψ B) :=
          Finset.sum_biUnion (fun A hA B hB hne => (hsepX A (hG_sub hA) B (hG_sub hB) hne).1)
        linarith
      have hS₂ : 1 / 8 ≤ xBasisMass n a ψ S₂ := by
        have : xBasisMass n a ψ S₂ = Finset.sum (FX \ G) (fun B => xBasisMass n a ψ B) :=
          Finset.sum_biUnion (fun A hA B hB hne =>
            (hsepX A (Finset.mem_sdiff.mp hA).1 B (Finset.mem_sdiff.mp hB).1 hne).1)
        linarith
      have hΔ : δ' * (n : ℝ) ≤ (setHammingDist n S₁ S₂ : ℝ) :=
        setHammingDist_biUnion_ge FX G hG_sub δ'
          (fun A hA B hB hne => le_trans (mul_le_mul_of_nonneg_right hδ'_le (le_of_lt hn_pos))
            (hsepX A hA B hB hne).2) hδ'_le1
      have hlc := (hLC n a (by omega) circ hvalid S₁ S₂).2
      have hprod : (1 / 64 : ℝ) ≤ xBasisMass n a ψ S₁ * xBasisMass n a ψ S₂ := by
        have hmul := mul_le_mul hS₁ hS₂ (by norm_num) (by linarith)
        linarith
      exact hfinish S₁ S₂ hΔ (le_trans hprod hlc)
  -- Step 4: Invert the exponential to extract `circ.length ≥ (1 / (2 * log B)) * log n`
  have hlog_inv : -Real.log 64 ≤ -c_lc * (δ' * (n : ℝ)) ^ 2 / ((n : ℝ) * B ^ circ.length) := by
    have h64 : Real.exp (-Real.log 64) = 1 / 64 := by
      rw [Real.exp_neg, Real.exp_log (by norm_num)]; norm_num
    rw [← h64] at hLC_bound
    exact Real.exp_le_exp.mp hLC_bound
  have hBpow_pos : 0 < B ^ circ.length := by
    have : 0 < B := by linarith
    positivity
  have hfrac_le : c_lc * δ' ^ 2 * (n : ℝ) / B ^ circ.length ≤ Real.log 64 := by
    have hsimp : -c_lc * (δ' * (n : ℝ)) ^ 2 / ((n : ℝ) * B ^ circ.length) =
        -(c_lc * δ' ^ 2 * (n : ℝ) / B ^ circ.length) := by
      field_simp [ne_of_gt hn_pos, ne_of_gt hBpow_pos]
    linarith
  have hBpow_ge : (c_lc * δ' ^ 2 / Real.log 64) * (n : ℝ) ≤ B ^ circ.length := by
    have h1 : c_lc * δ' ^ 2 * (n : ℝ) ≤ Real.log 64 * B ^ circ.length :=
      (div_le_iff₀ hBpow_pos).mp hfrac_le
    rw [div_mul_eq_mul_div, div_le_iff₀ hlog64_pos]
    linarith
  have hsqrt_le_Bpow : Real.sqrt (n : ℝ) ≤ B ^ circ.length := by
    have hsq_lt : (Real.log 64 / (c_lc * δ' ^ 2)) ^ 2 < (n : ℝ) := lt_of_lt_of_le hN_lc hn_ge_lc
    have hratio_le_sqrt : Real.log 64 / (c_lc * δ' ^ 2) ≤ Real.sqrt (n : ℝ) := by
      have hpos_r : 0 ≤ Real.log 64 / (c_lc * δ' ^ 2) := by positivity
      calc
        Real.log 64 / (c_lc * δ' ^ 2)
            = Real.sqrt ((Real.log 64 / (c_lc * δ' ^ 2)) ^ 2) := (Real.sqrt_sq hpos_r).symm
        _ ≤ Real.sqrt (n : ℝ) := Real.sqrt_le_sqrt (le_of_lt hsq_lt)
    have hmul : 1 ≤ (c_lc * δ' ^ 2 / Real.log 64) * Real.sqrt (n : ℝ) := by
      have h1 := (div_le_iff₀ (by positivity : 0 < c_lc * δ' ^ 2)).mp hratio_le_sqrt
      have h2 : Real.log 64 ≤ (c_lc * δ' ^ 2) * Real.sqrt (n : ℝ) := by linarith
      rw [div_mul_eq_mul_div, one_le_div hlog64_pos]
      exact h2
    have hstep : Real.sqrt (n : ℝ) ≤ (c_lc * δ' ^ 2 / Real.log 64) * (n : ℝ) := by
      have hsq_n : Real.sqrt (n : ℝ) * Real.sqrt (n : ℝ) = (n : ℝ) :=
        Real.mul_self_sqrt (le_of_lt hn_pos)
      calc
        Real.sqrt (n : ℝ) = 1 * Real.sqrt (n : ℝ) := by ring
        _ ≤ ((c_lc * δ' ^ 2 / Real.log 64) * Real.sqrt (n : ℝ)) * Real.sqrt (n : ℝ) :=
              mul_le_mul_of_nonneg_right hmul (Real.sqrt_nonneg _)
        _ = (c_lc * δ' ^ 2 / Real.log 64) * (n : ℝ) := by rw [mul_assoc, hsq_n]
    exact le_trans hstep hBpow_ge
  have hlog_step : Real.log (Real.sqrt (n : ℝ)) ≤ Real.log (B ^ circ.length) :=
    Real.log_le_log (Real.sqrt_pos.mpr hn_pos) hsqrt_le_Bpow
  rw [Real.log_sqrt (le_of_lt hn_pos), Real.log_pow] at hlog_step
  have hfinal : 1 / (2 * Real.log B) * Real.log (n : ℝ) ≤ (circ.length : ℝ) := by
    rw [one_div, mul_comm, ← div_eq_mul_inv, div_le_iff₀ (by positivity : 0 < 2 * Real.log B)]
    linarith
  exact hfinal

/-! ### Part 4: qLTC Constant Soundness Implies ABN Pillar Q3 (`ABN_ExistsClusteredGoodCSS`) -/

private lemma sum_exp_neg_hammingWeight (n : ℕ) (t : ℝ) :
    Finset.sum Finset.univ (fun x : Fin (2 ^ n) => (Real.exp (-t)) ^ hammingWeight n x) =
      (1 + Real.exp (-t)) ^ n := by
  induction n with
  | zero =>
      simp [hammingWeight]
  | succ k ih =>
      let e : Fin (2 ^ k) × Fin 2 ≃ Fin (2 ^ (k + 1)) :=
        { toFun := fun p => joinIdx k 1 p.1 p.2
          invFun := fun u =>
            (⟨u.val % 2 ^ k, Nat.mod_lt _ (Nat.two_pow_pos k)⟩,
             ⟨u.val / 2 ^ k, Nat.div_lt_of_lt_mul (by rw [← Nat.pow_succ]; exact u.isLt)⟩)
          left_inv := fun ⟨s, b⟩ => by
            ext
            · simp [joinIdx, Nat.add_mul_mod_self_left, Nat.mod_eq_of_lt s.isLt]
            · simp [joinIdx, Nat.add_mul_div_left _ _ (Nat.two_pow_pos k), Nat.div_eq_of_lt s.isLt]
          right_inv := fun u => by
            apply Fin.ext; simp only [joinIdx]
            have := Nat.mod_add_div u.val (2 ^ k); omega }
      have hwt_split : ∀ (s : Fin (2 ^ k)) (b : Fin 2),
          hammingWeight (k + 1) (e (s, b)) = hammingWeight k s + b.val := by
        intro s b
        unfold hammingWeight
        have he_val : (e (s, b)).val = s.val + 2 ^ k * b.val := rfl
        have hbit_lo : ∀ j : Fin k, qubitBit (k + 1) (e (s, b)) j.castSucc = qubitBit k s j := by
          intro j
          simp only [qubitBit, Fin.val_castSucc, he_val]
          have hpow : 2 ^ k = 2 ^ j.val * 2 ^ (k - j.val) := by
            rw [← pow_add, Nat.add_sub_of_le (Nat.le_of_lt j.isLt)]
          have hdiv : (s.val + 2 ^ k * b.val) / 2 ^ j.val =
              s.val / 2 ^ j.val + 2 ^ (k - j.val) * b.val := by
            have hnum : s.val + 2 ^ k * b.val = s.val + 2 ^ j.val * (2 ^ (k - j.val) * b.val) := by
              rw [← mul_assoc, ← hpow]
            rw [hnum, Nat.add_mul_div_left _ _ (Nat.two_pow_pos j.val)]
          rw [hdiv]
          have heven : 2 ∣ 2 ^ (k - j.val) * b.val :=
            dvd_mul_of_dvd_left (dvd_pow_self 2 (by omega)) _
          obtain ⟨m, hm⟩ := heven
          rw [hm, Nat.add_mul_mod_self_left]
        have hbit_hi : qubitBit (k + 1) (e (s, b)) (Fin.last k) = b.val := by
          simp only [qubitBit, Fin.val_last, he_val]
          rw [Nat.add_mul_div_left _ _ (Nat.two_pow_pos k), Nat.div_eq_of_lt s.isLt, Nat.zero_add]
          exact Nat.mod_eq_of_lt b.isLt
        have hcard : ∀ (P : Fin (k + 1) → Prop) [DecidablePred P],
            (Finset.univ.filter P).card =
              (Finset.univ.filter (fun j : Fin k => P j.castSucc)).card +
                if P (Fin.last k) then 1 else 0 := by
          intro P _
          rw [Finset.card_filter, Finset.card_filter, Fin.sum_univ_castSucc]
        rw [hcard]
        simp only [hbit_lo, hbit_hi]
        have hb := b.isLt
        split_ifs <;> omega
      rw [← Equiv.sum_comp e, Fintype.sum_prod_type]
      simp_rw [hwt_split, pow_add, ← Finset.mul_sum, ← Finset.sum_mul, ih]
      rw [Fin.sum_univ_two]
      simp [pow_succ]

private def hammingBallZero (n r : ℕ) : Finset (Fin (2 ^ n)) :=
  Finset.univ.filter (fun x => hammingWeight n x ≤ r)

private lemma hammingBallZero_card_bound (n r : ℕ) (t : ℝ) (ht : 0 < t) :
    ((hammingBallZero n r).card : ℝ) ≤ Real.exp (t * (r : ℝ) + (n : ℝ) * Real.exp (-t)) := by
  have hsum :
      ((hammingBallZero n r).card : ℝ) * Real.exp (-t * (r : ℝ)) ≤ (1 + Real.exp (-t)) ^ n := by
    calc
      ((hammingBallZero n r).card : ℝ) * Real.exp (-t * (r : ℝ))
          = Finset.sum (hammingBallZero n r) (fun _ => Real.exp (-t * (r : ℝ))) := by simp
      _ ≤ Finset.sum (hammingBallZero n r) (fun x => (Real.exp (-t)) ^ hammingWeight n x) := by
            refine Finset.sum_le_sum fun x hx => ?_
            have hle : hammingWeight n x ≤ r := (Finset.mem_filter.mp hx).2
            have hle_r : (hammingWeight n x : ℝ) ≤ (r : ℝ) := by exact_mod_cast hle
            rw [← Real.exp_nat_mul]
            apply Real.exp_le_exp.mpr
            nlinarith
      _ ≤ Finset.sum Finset.univ (fun x : Fin (2 ^ n) => (Real.exp (-t)) ^ hammingWeight n x) :=
            Finset.sum_le_univ_sum_of_nonneg fun x => pow_nonneg (le_of_lt (Real.exp_pos _)) _
      _ = (1 + Real.exp (-t)) ^ n := sum_exp_neg_hammingWeight n t
  have h1u : (1 + Real.exp (-t)) ^ n ≤ Real.exp ((n : ℝ) * Real.exp (-t)) := by
    calc
      (1 + Real.exp (-t)) ^ n ≤ (Real.exp (Real.exp (-t))) ^ n :=
        pow_le_pow_left₀ (by positivity) (by linarith [Real.add_one_le_exp (Real.exp (-t))]) n
      _ = Real.exp ((n : ℝ) * Real.exp (-t)) := by rw [← Real.exp_nat_mul]
  have hcomb : ((hammingBallZero n r).card : ℝ) * Real.exp (-t * (r : ℝ)) ≤
      Real.exp ((n : ℝ) * Real.exp (-t)) := le_trans hsum h1u
  have hmul := mul_le_mul_of_nonneg_right hcomb (le_of_lt (Real.exp_pos (t * (r : ℝ))))
  rw [mul_assoc, ← Real.exp_add, ← Real.exp_add] at hmul
  have h0 : -t * (r : ℝ) + t * (r : ℝ) = 0 := by ring
  rw [h0, Real.exp_zero, mul_one] at hmul
  have hcomm : (n : ℝ) * Real.exp (-t) + t * (r : ℝ) = t * (r : ℝ) + (n : ℝ) * Real.exp (-t) := by ring
  rwa [hcomm] at hmul

private def hammingBallSet (n r : ℕ) (U : Finset (Fin (2 ^ n))) : Finset (Fin (2 ^ n)) :=
  Finset.univ.filter (fun x => pointSetHammingDist n x U ≤ r)

private lemma hammingBallSet_card_le (n r : ℕ) (U : Finset (Fin (2 ^ n))) (hU : U.Nonempty) :
    (hammingBallSet n r U).card ≤ U.card * (hammingBallZero n r).card := by
  have hsub : hammingBallSet n r U ⊆ (U ×ˢ hammingBallZero n r).image (fun p => bitXor n p.1 p.2) := by
    intro x hx
    have hd : pointSetHammingDist n x U ≤ r := (Finset.mem_filter.mp hx).2
    let imgs := U.image (fun u => qubitHammingDist n x u)
    have hne : imgs.Nonempty := hU.image _
    obtain ⟨m, hm_eq⟩ := Finset.min_of_nonempty hne
    have hm_mem : m ∈ imgs := Finset.mem_of_min hm_eq
    obtain ⟨u, huU, hdist_eq⟩ := Finset.mem_image.mp hm_mem
    have hm_le : m ≤ r := by
      unfold pointSetHammingDist at hd
      change (imgs.min).untopD n ≤ r at hd
      rwa [hm_eq, WithTop.untopD_coe] at hd
    rw [Finset.mem_image]
    refine ⟨(u, bitXor n u x),
      Finset.mem_product.mpr ⟨huU, Finset.mem_filter.mpr ⟨Finset.mem_univ (bitXor n u x), ?_⟩⟩, ?_⟩
    · rw [← qubitHammingDist_eq_hammingWeight_xor, qubitHammingDist_symm]
      omega
    · exact bitXor_cancel_left n u x
  calc
    (hammingBallSet n r U).card
        ≤ ((U ×ˢ hammingBallZero n r).image (fun p => bitXor n p.1 p.2)).card :=
          Finset.card_le_card hsub
    _ ≤ (U ×ˢ hammingBallZero n r).card := Finset.card_image_le
    _ = U.card * (hammingBallZero n r).card := Finset.card_product _ _

private lemma pointSetHammingDist_le_of_mem {n : ℕ} {x u : Fin (2 ^ n)}
    {U : Finset (Fin (2 ^ n))} (hu : u ∈ U) :
    pointSetHammingDist n x U ≤ qubitHammingDist n x u := by
  unfold pointSetHammingDist
  let imgs := U.image (fun v => qubitHammingDist n x v)
  have hmem : qubitHammingDist n x u ∈ imgs := Finset.mem_image.mpr ⟨u, hu, rfl⟩
  cases hmin : imgs.min with
  | top =>
      have hemp := Finset.min_eq_top.mp hmin
      rw [hemp] at hmem
      exact absurd hmem (Finset.notMem_empty _)
  | coe d =>
      simp only [WithTop.untopD_coe]
      exact Finset.min_le_of_eq hmem hmin

private lemma exists_witness_in_hammingBallSet {n r : ℕ} {x : Fin (2 ^ n)}
    {U : Finset (Fin (2 ^ n))} (hU : U.Nonempty) (hx : x ∈ hammingBallSet n r U) :
    ∃ u ∈ U, qubitHammingDist n x u ≤ r := by
  have hd : pointSetHammingDist n x U ≤ r := (Finset.mem_filter.mp hx).2
  let imgs : Finset ℕ := U.image (fun v => qubitHammingDist n x v)
  have hne : imgs.Nonempty := hU.image _
  obtain ⟨m, hm_eq⟩ := Finset.min_of_nonempty hne
  obtain ⟨u, hu, hdu⟩ := Finset.mem_image.mp (Finset.mem_of_min hm_eq)
  have hm_le : m ≤ r := by
    unfold pointSetHammingDist at hd
    change (imgs.min).untopD n ≤ r at hd
    rwa [hm_eq, WithTop.untopD_coe] at hd
  exact ⟨u, hu, by omega⟩

private lemma setHammingDist_le_of_mem {n : ℕ} {u v : Fin (2 ^ n)}
    {U V : Finset (Fin (2 ^ n))} (hu : u ∈ U) (hv : v ∈ V) :
    setHammingDist n U V ≤ qubitHammingDist n u v := by
  unfold setHammingDist
  let imgs := (U ×ˢ V).image (fun p => qubitHammingDist n p.1 p.2)
  have hmem : qubitHammingDist n u v ∈ imgs :=
    Finset.mem_image.mpr ⟨(u, v), Finset.mem_product.mpr ⟨hu, hv⟩, rfl⟩
  cases hmin : imgs.min with
  | top =>
      have hemp := Finset.min_eq_top.mp hmin
      rw [hemp] at hmem
      exact absurd hmem (Finset.notMem_empty _)
  | coe d =>
      simp only [WithTop.untopD_coe]
      exact Finset.min_le_of_eq hmem hmin

private lemma setHammingDist_balls_ge_pos {n r : ℕ} {U V : Finset (Fin (2 ^ n))}
    (hU : U.Nonempty) (hV : V.Nonempty) (δ_d : ℝ) (hδ_pos : 0 < δ_d) (hδ1 : δ_d ≤ 1)
    (hn_pos : 0 < n)
    (hsep : δ_d * (n : ℝ) ≤ (setHammingDist n U V : ℝ))
    (hr : (r : ℝ) ≤ (δ_d / 3) * (n : ℝ)) :
    Disjoint (hammingBallSet n r U) (hammingBallSet n r V) ∧
      (δ_d / 3) * (n : ℝ) ≤ (setHammingDist n (hammingBallSet n r U) (hammingBallSet n r V) : ℝ) := by
  have hpair : ∀ x ∈ hammingBallSet n r U, ∀ y ∈ hammingBallSet n r V,
      (δ_d / 3) * (n : ℝ) ≤ (qubitHammingDist n x y : ℝ) := by
    intro x hx y hy
    obtain ⟨u, huU, hxu⟩ := exists_witness_in_hammingBallSet hU hx
    obtain ⟨v, hvV, hyv⟩ := exists_witness_in_hammingBallSet hV hy
    have huv_ge : setHammingDist n U V ≤ qubitHammingDist n u v := setHammingDist_le_of_mem huU hvV
    have htri1 := qubitHammingDist_triangle n u x v
    have htri2 := qubitHammingDist_triangle n x y v
    have hux : qubitHammingDist n u x = qubitHammingDist n x u := qubitHammingDist_symm n u x
    have hnat : setHammingDist n U V ≤ qubitHammingDist n x y + 2 * r := by omega
    have hreal : (setHammingDist n U V : ℝ) ≤ (qubitHammingDist n x y : ℝ) + 2 * (r : ℝ) := by
      exact_mod_cast hnat
    linarith
  have hdisj : Disjoint (hammingBallSet n r U) (hammingBallSet n r V) := by
    rw [Finset.disjoint_left]
    intro x hxU hxV
    have hxx := hpair x hxU x hxV
    have hzero : qubitHammingDist n x x = 0 := by simp [qubitHammingDist]
    rw [hzero, Nat.cast_zero] at hxx
    have hn_r : (0 : ℝ) < (n : ℝ) := by exact_mod_cast hn_pos
    nlinarith
  refine ⟨hdisj, ?_⟩
  unfold setHammingDist
  let imgs := (hammingBallSet n r U ×ˢ hammingBallSet n r V).image (fun p => qubitHammingDist n p.1 p.2)
  cases hmin : imgs.min with
  | top =>
      simp only [WithTop.untopD_top]
      have hn_nn : (0 : ℝ) ≤ (n : ℝ) := Nat.cast_nonneg n
      nlinarith
  | coe d =>
      simp only [WithTop.untopD_coe]
      obtain ⟨⟨x, y⟩, hxy, rfl⟩ := Finset.mem_image.mp (Finset.mem_of_min hmin)
      obtain ⟨hx, hy⟩ := Finset.mem_product.mp hxy
      exact hpair x hx y hy

private lemma xRowspace_nonempty {n : ℕ} (C : CSSCode n) : (xRowspace C).Nonempty :=
  ⟨checkSpanVec n C.mX C.xChecks (fun _ => false),
    Finset.mem_image.mpr ⟨fun _ => false, Finset.mem_univ _, rfl⟩⟩

private lemma zRowspace_nonempty {n : ℕ} (C : CSSCode n) : (zRowspace C).Nonempty :=
  ⟨checkSpanVec n C.mZ C.zChecks (fun _ => false),
    Finset.mem_image.mpr ⟨fun _ => false, Finset.mem_univ _, rfl⟩⟩

private lemma mem_zLogicalCoset_self {n : ℕ} (C : CSSCode n) (u : Fin (2 ^ n)) :
    u ∈ zLogicalCoset C u := by
  have hzero : ⟨0, Nat.two_pow_pos n⟩ ∈ xRowspace C := by
    unfold xRowspace
    refine Finset.mem_image.mpr ⟨fun _ => false, Finset.mem_univ _, ?_⟩
    unfold checkSpanVec
    have hfold : ∀ (ls : List (Fin C.mX)) (acc : Fin (2 ^ n)),
        ls.foldl (fun a _ => a) acc = acc := by
      intro ls; induction ls with | nil => intro _; rfl | cons _ _ ih => intro acc; exact ih acc
    simp [hfold]
  exact Finset.mem_image.mpr ⟨⟨0, Nat.two_pow_pos n⟩, hzero, bitXor_zero n u⟩

private lemma mem_xLogicalCoset_self {n : ℕ} (C : CSSCode n) (v : Fin (2 ^ n)) :
    v ∈ xLogicalCoset C v := by
  have hzero : ⟨0, Nat.two_pow_pos n⟩ ∈ zRowspace C := by
    unfold zRowspace
    refine Finset.mem_image.mpr ⟨fun _ => false, Finset.mem_univ _, ?_⟩
    unfold checkSpanVec
    have hfold : ∀ (ls : List (Fin C.mZ)) (acc : Fin (2 ^ n)),
        ls.foldl (fun a _ => a) acc = acc := by
      intro ls; induction ls with | nil => intro _; rfl | cons _ _ ih => intro acc; exact ih acc
    simp [hfold]
  exact Finset.mem_image.mpr ⟨⟨0, Nat.two_pow_pos n⟩, hzero, bitXor_zero n v⟩

private lemma zCodewords_nonempty {n : ℕ} (C : CSSCode n) : (zCodewords C).Nonempty := by
  refine ⟨⟨0, Nat.two_pow_pos n⟩, Finset.mem_filter.mpr ⟨Finset.mem_univ _, ?_⟩⟩
  unfold zSyndromeWeight
  rw [Finset.card_eq_zero, Finset.filter_eq_empty_iff]
  intro j _
  simp [checkParity, qubitBit]

private lemma xCodewords_nonempty {n : ℕ} (C : CSSCode n) : (xCodewords C).Nonempty := by
  refine ⟨⟨0, Nat.two_pow_pos n⟩, Finset.mem_filter.mpr ⟨Finset.mem_univ _, ?_⟩⟩
  unfold xSyndromeWeight
  rw [Finset.card_eq_zero, Finset.filter_eq_empty_iff]
  intro i _
  simp [checkParity, qubitBit]

/-- Theorem 4 (`QLTCConstantSoundness → ABN_ExistsClusteredGoodCSS`):
    Any constant-soundness, linear-distance, linear-rate CSS qLTC automatically yields
    clustered good CSS codes (ABN Pillar Q3) via Hamming-ball clustering around logical cosets. -/
theorem qltc_implies_clustered_good_css :
    QLTCConstantSoundness → ABN_ExistsClusteredGoodCSS := by
  rintro ⟨q, g, ρ, δ_d, R, hρ, hδ_d, hR, hQLTC⟩
  set δ' : ℝ := min δ_d 1 with hδ'_def
  have hδ'_pos : 0 < δ' := lt_min hδ_d zero_lt_one
  have hδ'_le1 : δ' ≤ 1 := min_le_right δ_d 1
  have hδ'_le : δ' ≤ δ_d := min_le_left δ_d 1
  -- Pick Chernoff parameter `t > 0` with `exp(-t) ≤ R / 8`
  set t : ℝ := max 1 (Real.log (8 / R)) with ht_def
  have ht_pos : 0 < t := lt_of_lt_of_le zero_lt_one (le_max_left _ _)
  have hexp_t : Real.exp (-t) ≤ R / 8 := by
    have h1 : Real.log (8 / R) ≤ t := le_max_right _ _
    have h2 : -t ≤ -Real.log (8 / R) := by linarith
    calc
      Real.exp (-t) ≤ Real.exp (-Real.log (8 / R)) := Real.exp_le_exp.mpr h2
      _ = R / 8 := by rw [Real.exp_neg, Real.exp_log (by positivity)]; field_simp
  set c_rad : ℝ := min (δ' / 3) (R / (8 * t)) with hcrad_def
  have hcrad_pos : 0 < c_rad := lt_min (by linarith) (by positivity)
  have hcrad_le_d3 : c_rad ≤ δ' / 3 := min_le_left _ _
  have hcrad_le_Rt : c_rad ≤ R / (8 * t) := min_le_right _ _
  set ε₀ : ℝ := ρ * c_rad / 2 with hε₀_def
  have hε₀_pos : 0 < ε₀ := by positivity
  obtain ⟨N_rad, hN_rad⟩ := exists_nat_gt (2 / c_rad)
  refine ⟨q, g, ε₀, δ' / 3, R / 2, hε₀_pos, by linarith, by linarith, ?_⟩
  intro N₀
  obtain ⟨n, C, hn_ge, hm_ge, hff, hloc, hsoundZ, hsoundX, hcosZ, hcosX, hrate⟩ :=
    hQLTC (max N₀ (max N_rad 2))
  have hn_max : max N₀ 2 ≤ n := by omega
  have hn_pos : 0 < n := by omega
  have hn_r_pos : (0 : ℝ) < (n : ℝ) := by exact_mod_cast hn_pos
  have hn_rad : (2 : ℝ) < c_rad * (n : ℝ) := by
    have h1 : 2 / c_rad < (N_rad : ℝ) := hN_rad
    have h2 : (N_rad : ℝ) ≤ (n : ℝ) := by exact_mod_cast (by omega : N_rad ≤ n)
    have h3 : 2 / c_rad < (n : ℝ) := lt_of_lt_of_le h1 h2
    have h4 := (div_lt_iff₀ hcrad_pos).mp h3
    linarith
  let r : ℕ := ⌊c_rad * (n : ℝ)⌋₊
  have hr_le : (r : ℝ) ≤ c_rad * (n : ℝ) := Nat.floor_le (by positivity)
  have hr_ge : (c_rad / 2) * (n : ℝ) ≤ (r : ℝ) := by
    have hlt := Nat.lt_floor_add_one (c_rad * (n : ℝ))
    linarith
  have hr_le_d3 : (r : ℝ) ≤ (δ' / 3) * (n : ℝ) :=
    le_trans hr_le (mul_le_mul_of_nonneg_right hcrad_le_d3 (le_of_lt hn_r_pos))
  let FZ := (zLogicalCosets C).image (hammingBallSet n r)
  let FX := (xLogicalCosets C).image (hammingBallSet n r)
  refine ⟨n, C, hn_max, hm_ge, hff, hloc, FZ, FX, ?_, ?_, ?_, ?_, ?_⟩
  · -- Z covering
    intro x hx
    have hwt : (zSyndromeWeight C x : ℝ) ≤ ε₀ * ((C.mX + C.mZ : ℕ) : ℝ) :=
      (Finset.mem_filter.mp hx).2
    have hm_r_pos : (0 : ℝ) < ((C.mX + C.mZ : ℕ) : ℝ) := by exact_mod_cast (by omega : 0 < C.mX + C.mZ)
    have hsd := hsoundZ x
    have hdist_r : (pointSetHammingDist n x (zCodewords C) : ℝ) ≤ (r : ℝ) := by
      have h1 : (pointSetHammingDist n x (zCodewords C) : ℝ) / (n : ℝ) ≤ c_rad / 2 := by
        calc
          (pointSetHammingDist n x (zCodewords C) : ℝ) / (n : ℝ)
              ≤ (1 / ρ) * ((zSyndromeWeight C x : ℝ) / ((C.mX + C.mZ : ℕ) : ℝ)) := hsd
          _ ≤ (1 / ρ) * ε₀ := by
                refine mul_le_mul_of_nonneg_left ?_ (by positivity)
                exact (div_le_iff₀ hm_r_pos).mpr hwt
          _ = c_rad / 2 := by simp only [hε₀_def]; field_simp [ne_of_gt hρ]
      have h2 : (pointSetHammingDist n x (zCodewords C) : ℝ) ≤ (c_rad / 2) * (n : ℝ) :=
        (div_le_iff₀ hn_r_pos).mp h1
      exact le_trans h2 hr_ge
    have hdist_nat : pointSetHammingDist n x (zCodewords C) ≤ r := by exact_mod_cast hdist_r
    obtain ⟨u, hu_mem, hxu⟩ := exists_witness_in_hammingBallSet (zCodewords_nonempty C)
      (Finset.mem_filter.mpr ⟨Finset.mem_univ x, hdist_nat⟩)
    rw [Finset.mem_biUnion]
    refine ⟨hammingBallSet n r (zLogicalCoset C u),
      Finset.mem_image.mpr ⟨zLogicalCoset C u, Finset.mem_image.mpr ⟨u, hu_mem, rfl⟩, rfl⟩, ?_⟩
    exact Finset.mem_filter.mpr ⟨Finset.mem_univ x,
      le_trans (pointSetHammingDist_le_of_mem (mem_zLogicalCoset_self C u)) hxu⟩
  · -- X covering
    intro y hy
    have hwt : (xSyndromeWeight C y : ℝ) ≤ ε₀ * ((C.mX + C.mZ : ℕ) : ℝ) :=
      (Finset.mem_filter.mp hy).2
    have hm_r_pos : (0 : ℝ) < ((C.mX + C.mZ : ℕ) : ℝ) := by exact_mod_cast (by omega : 0 < C.mX + C.mZ)
    have hsd := hsoundX y
    have hdist_r : (pointSetHammingDist n y (xCodewords C) : ℝ) ≤ (r : ℝ) := by
      have h1 : (pointSetHammingDist n y (xCodewords C) : ℝ) / (n : ℝ) ≤ c_rad / 2 := by
        calc
          (pointSetHammingDist n y (xCodewords C) : ℝ) / (n : ℝ)
              ≤ (1 / ρ) * ((xSyndromeWeight C y : ℝ) / ((C.mX + C.mZ : ℕ) : ℝ)) := hsd
          _ ≤ (1 / ρ) * ε₀ := by
                refine mul_le_mul_of_nonneg_left ?_ (by positivity)
                exact (div_le_iff₀ hm_r_pos).mpr hwt
          _ = c_rad / 2 := by simp only [hε₀_def]; field_simp [ne_of_gt hρ]
      have h2 : (pointSetHammingDist n y (xCodewords C) : ℝ) ≤ (c_rad / 2) * (n : ℝ) :=
        (div_le_iff₀ hn_r_pos).mp h1
      exact le_trans h2 hr_ge
    have hdist_nat : pointSetHammingDist n y (xCodewords C) ≤ r := by exact_mod_cast hdist_r
    obtain ⟨v, hv_mem, hyv⟩ := exists_witness_in_hammingBallSet (xCodewords_nonempty C)
      (Finset.mem_filter.mpr ⟨Finset.mem_univ y, hdist_nat⟩)
    rw [Finset.mem_biUnion]
    refine ⟨hammingBallSet n r (xLogicalCoset C v),
      Finset.mem_image.mpr ⟨xLogicalCoset C v, Finset.mem_image.mpr ⟨v, hv_mem, rfl⟩, rfl⟩, ?_⟩
    exact Finset.mem_filter.mpr ⟨Finset.mem_univ y,
      le_trans (pointSetHammingDist_le_of_mem (mem_xLogicalCoset_self C v)) hyv⟩
  · -- Z pairwise separation & disjointness
    intro A hA B hB hne
    obtain ⟨U, hU, rfl⟩ := Finset.mem_image.mp hA
    obtain ⟨V, hV, rfl⟩ := Finset.mem_image.mp hB
    have hUV : U ≠ V := fun hEq => hne (by rw [hEq])
    obtain ⟨u, _, rfl⟩ := Finset.mem_image.mp hU
    obtain ⟨v, _, rfl⟩ := Finset.mem_image.mp hV
    exact setHammingDist_balls_ge_pos ⟨u, mem_zLogicalCoset_self C u⟩
      ⟨v, mem_zLogicalCoset_self C v⟩ δ' hδ'_pos hδ'_le1 hn_pos
      (le_trans (mul_le_mul_of_nonneg_right hδ'_le (le_of_lt hn_r_pos)) (hcosZ _ hU _ hV hUV))
      hr_le_d3
  · -- X pairwise separation & disjointness
    intro A hA B hB hne
    obtain ⟨U, hU, rfl⟩ := Finset.mem_image.mp hA
    obtain ⟨V, hV, rfl⟩ := Finset.mem_image.mp hB
    have hUV : U ≠ V := fun hEq => hne (by rw [hEq])
    obtain ⟨u, _, rfl⟩ := Finset.mem_image.mp hU
    obtain ⟨v, _, rfl⟩ := Finset.mem_image.mp hV
    exact setHammingDist_balls_ge_pos ⟨u, mem_xLogicalCoset_self C u⟩
      ⟨v, mem_xLogicalCoset_self C v⟩ δ' hδ'_pos hδ'_le1 hn_pos
      (le_trans (mul_le_mul_of_nonneg_right hδ'_le (le_of_lt hn_r_pos)) (hcosX _ hU _ hV hUV))
      hr_le_d3
  · -- Cluster size product bound `|A| * |B| ≤ 2^n * exp(-(R/2) * n)`
    intro A hA B hB
    obtain ⟨U, hU, rfl⟩ := Finset.mem_image.mp hA
    obtain ⟨V, hV, rfl⟩ := Finset.mem_image.mp hB
    obtain ⟨u, _, rfl⟩ := Finset.mem_image.mp hU
    obtain ⟨v, _, rfl⟩ := Finset.mem_image.mp hV
    have hU_card : (zLogicalCoset C u).card ≤ (xRowspace C).card := Finset.card_image_le
    have hV_card : (xLogicalCoset C v).card ≤ (zRowspace C).card := Finset.card_image_le
    have hA_card : (hammingBallSet n r (zLogicalCoset C u)).card ≤
        (xRowspace C).card * (hammingBallZero n r).card :=
      le_trans (hammingBallSet_card_le n r _ ⟨u, mem_zLogicalCoset_self C u⟩)
        (Nat.mul_le_mul_right _ hU_card)
    have hB_card : (hammingBallSet n r (xLogicalCoset C v)).card ≤
        (zRowspace C).card * (hammingBallZero n r).card :=
      le_trans (hammingBallSet_card_le n r _ ⟨v, mem_xLogicalCoset_self C v⟩)
        (Nat.mul_le_mul_right _ hV_card)
    have hball_vol : ((hammingBallZero n r).card : ℝ) ≤ Real.exp ((R / 4) * (n : ℝ)) := by
      calc
        ((hammingBallZero n r).card : ℝ)
            ≤ Real.exp (t * (r : ℝ) + (n : ℝ) * Real.exp (-t)) :=
              hammingBallZero_card_bound n r t ht_pos
        _ ≤ Real.exp ((R / 4) * (n : ℝ)) := by
              apply Real.exp_le_exp.mpr
              have htr : t * (r : ℝ) ≤ (R / 8) * (n : ℝ) := by
                calc
                  t * (r : ℝ) ≤ t * (c_rad * (n : ℝ)) := mul_le_mul_of_nonneg_left hr_le (le_of_lt ht_pos)
                  _ ≤ t * ((R / (8 * t)) * (n : ℝ)) := by
                        refine mul_le_mul_of_nonneg_left ?_ (le_of_lt ht_pos)
                        exact mul_le_mul_of_nonneg_right hcrad_le_Rt (le_of_lt hn_r_pos)
                  _ = (R / 8) * (n : ℝ) := by field_simp [ne_of_gt ht_pos]
              have hnt : (n : ℝ) * Real.exp (-t) ≤ (n : ℝ) * (R / 8) :=
                mul_le_mul_of_nonneg_left hexp_t (le_of_lt hn_r_pos)
              linarith
    have hprod_nat :
        (hammingBallSet n r (zLogicalCoset C u)).card *
          (hammingBallSet n r (xLogicalCoset C v)).card ≤
        ((xRowspace C).card * (zRowspace C).card) *
          ((hammingBallZero n r).card * (hammingBallZero n r).card) := by
      have h1 := Nat.mul_le_mul hA_card hB_card
      have h2 : (xRowspace C).card * (hammingBallZero n r).card *
          ((zRowspace C).card * (hammingBallZero n r).card) =
          (xRowspace C).card * (zRowspace C).card *
          ((hammingBallZero n r).card * (hammingBallZero n r).card) := by ring
      omega
    have hprod_r : (((hammingBallSet n r (zLogicalCoset C u)).card *
        (hammingBallSet n r (xLogicalCoset C v)).card : ℕ) : ℝ) ≤
        (((xRowspace C).card * (zRowspace C).card : ℕ) : ℝ) *
        (((hammingBallZero n r).card : ℝ) * ((hammingBallZero n r).card : ℝ)) := by
      exact_mod_cast hprod_nat
    have hball2 : ((hammingBallZero n r).card : ℝ) * ((hammingBallZero n r).card : ℝ) ≤
        Real.exp ((R / 2) * (n : ℝ)) := by
      calc
        ((hammingBallZero n r).card : ℝ) * ((hammingBallZero n r).card : ℝ)
            ≤ Real.exp ((R / 4) * (n : ℝ)) * Real.exp ((R / 4) * (n : ℝ)) :=
              mul_le_mul hball_vol hball_vol (Nat.cast_nonneg _) (le_of_lt (Real.exp_pos _))
        _ = Real.exp ((R / 2) * (n : ℝ)) := by rw [← Real.exp_add]; congr 1; ring
    calc
      (((hammingBallSet n r (zLogicalCoset C u)).card *
          (hammingBallSet n r (xLogicalCoset C v)).card : ℕ) : ℝ)
          ≤ (((xRowspace C).card * (zRowspace C).card : ℕ) : ℝ) * Real.exp ((R / 2) * (n : ℝ)) :=
            le_trans hprod_r (mul_le_mul_of_nonneg_left hball2 (Nat.cast_nonneg _))
      _ ≤ ((2 : ℝ) ^ n * Real.exp (-R * (n : ℝ))) * Real.exp ((R / 2) * (n : ℝ)) :=
            mul_le_mul_of_nonneg_right hrate (le_of_lt (Real.exp_pos _))
      _ = (2 : ℝ) ^ n * Real.exp (-(R / 2) * (n : ℝ)) := by
            rw [mul_assoc, ← Real.exp_add]; congr 2; ring

/-! ### Part 5: Stabilizer Barrier + Super-Log Depth Implies `NLStabV2` -/

/-- Theorem 5 (`StabilizerLogDepthBarrier → QPCPSuperLogDepthV2 → NLStabV2`):
    Super-logarithmic low-energy circuit depth together with `O(log n)` stabilizer synthesis
    implies No Low-Energy Stabilizer States (`NLStabV2`). -/
theorem stabilizer_barrier_and_superlog_imply_nlstab :
    StabilizerLogDepthBarrier → QPCPSuperLogDepthV2 → NLStabV2 := by
  rintro ⟨C_stab, hCs, hBar⟩ ⟨q, g, ε, c, hε, hc, hSuper⟩
  obtain ⟨N_cut, hN_cut⟩ := exists_nat_gt (Real.exp (C_stab / c))
  refine ⟨q, g, ε, hε, ?_⟩
  intro N₀
  obtain ⟨n, m, hn, hm, P, hff, hloc, hdepth⟩ := hSuper (max N₀ (max N_cut 2))
  refine ⟨n, m, by omega, hm, P, hff, hloc, ?_⟩
  intro a ψ hstab
  by_contra hle
  push Not at hle
  have hn2 : 2 ≤ n := by omega
  obtain ⟨a', circ, hvalid, hlen, heq⟩ := hBar n a hn2 ψ hstab
  have henergy : (ancillaQuadForm n a' (localProjectorHam (2 ^ n) m P)
      (evalCircuitState (n + a') circ)).re ≤ ε * (m : ℝ) := by
    rw [heq]; exact hle
  have hlb := hdepth a' circ hvalid henergy
  have hlog_gt : C_stab / c < Real.log (n : ℝ) := by
    have h1 : Real.exp (C_stab / c) < (n : ℝ) :=
      lt_of_lt_of_le hN_cut (by exact_mod_cast (by omega : N_cut ≤ n))
    have h2 := Real.log_lt_log (Real.exp_pos _) h1
    rwa [Real.log_exp] at h2
  have hlog_pos : 0 < Real.log (n : ℝ) := lt_trans (by positivity) hlog_gt
  have hstrict : C_stab * Real.log (n : ℝ) < c * (Real.log (n : ℝ)) ^ 2 := by
    have h1 := (div_lt_iff₀ hc).mp hlog_gt
    nlinarith
  linarith

/-! ### Part 6: Shallow Decoder Composition -/

private lemma padLayer_valid (n b : ℕ) (L : List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ))
    (hL : IsValid2QubitLayer n L) : IsValid2QubitLayer (n + b) (padLayer n b L) := by
  rcases hL with ⟨hnodup, hgates⟩
  constructor
  · have hflat : ∀ ls : List (Fin n × Fin n × Matrix (Fin 4) (Fin 4) ℂ),
        (padLayer n b ls).flatMap (fun g => [g.1, g.2.1]) =
        (ls.flatMap (fun g => [g.1, g.2.1])).map (Fin.castAdd b) := by
      intro ls
      induction ls with
      | nil => rfl
      | cons g rest ih =>
          change (g.1.castAdd b :: g.2.1.castAdd b ::
            (padLayer n b rest).flatMap (fun g => [g.1, g.2.1])) =
            (g.1.castAdd b :: g.2.1.castAdd b ::
            (rest.flatMap (fun g => [g.1, g.2.1])).map (Fin.castAdd b))
          rw [ih]
    rw [hflat L]
    exact hnodup.map (Fin.castAdd_injective n b)
  · intro g hg
    obtain ⟨g₀, hg₀, rfl⟩ := List.mem_map.mp hg
    have hg₀' := hgates g₀ hg₀
    refine ⟨fun hEq => hg₀'.1 (Fin.castAdd_injective n b hEq), hg₀'.2⟩

/-- Theorem 6 (`shallow_decoder_composition`):
    If a family of frustration-free bounded-degree local Hamiltonians admits `O(log n)`-depth
    low-energy decoders into a high-depth target subspace `Ω(f n)` where `log n = o(f n)`, then
    the family satisfies `LowEnergyDepthLB f`. -/
theorem shallow_decoder_composition (f : ℕ → ℝ) (q g : ℕ) (ε c_dec c_sub : ℝ)
    (hε : 0 < ε) (hc_sub : 0 < c_sub)
    (hdom : ∃ N₁ : ℕ, ∀ n : ℕ, N₁ ≤ n → c_dec * Real.log (n : ℝ) ≤ (c_sub / 2) * f n)
    (hfam : ∀ N₀ : ℕ, ∃ (n m : ℕ) (P : Fin m → Matrix (Fin (2 ^ n)) (Fin (2 ^ n)) ℂ)
      (Target : ∀ a' : ℕ, (Fin (2 ^ (n + a')) → ℂ) → Prop),
      max N₀ 2 ≤ n ∧ 1 ≤ m ∧
      IsFrustrationFree (2 ^ n) m P ∧
      IsBoundedDegreeLocal n m q g P ∧
      HasLogDepthLowEnergyDecoder n m P Target ε c_dec ∧
      ExistsHighDepthSubspace n f c_sub Target) :
    LowEnergyDepthLB f := by
  obtain ⟨N₁, hN₁⟩ := hdom
  refine ⟨q, g, ε, c_sub / 2, hε, by linarith, ?_⟩
  intro N₀
  obtain ⟨n, m, P, Target, hn, hm, hff, hloc, hdec, hsub⟩ := hfam (max N₀ N₁)
  refine ⟨n, m, by omega, hm, P, hff, hloc, ?_⟩
  intro a circ hvalid henergy
  obtain ⟨b, dec, hdec_valid, hdec_len, htarget⟩ := hdec a circ hvalid henergy
  let fullRaw := padCircuit (n + a) b circ ++ dec
  let full := Nat.add_assoc n a b ▸ fullRaw
  have hfull_valid : ∀ L ∈ full, IsValid2QubitLayer (n + (a + b)) L := by
    have hraw_valid : ∀ L ∈ fullRaw, IsValid2QubitLayer (n + a + b) L := by
      intro L hL
      rcases List.mem_append.mp hL with hL1 | hL2
      · obtain ⟨L₀, hL₀, rfl⟩ := List.mem_map.mp hL1
        exact padLayer_valid (n + a) b L₀ (hvalid L₀ hL₀)
      · exact hdec_valid L hL2
    have hcast : ∀ (k₁ k₂ : ℕ) (heq : k₁ = k₂)
        (cs : List (List (Fin k₁ × Fin k₁ × Matrix (Fin 4) (Fin 4) ℂ))),
        (∀ L ∈ cs, IsValid2QubitLayer k₁ L) →
        ∀ L ∈ (heq ▸ cs : List (List (Fin k₂ × Fin k₂ × Matrix (Fin 4) (Fin 4) ℂ))),
          IsValid2QubitLayer k₂ L := by
      rintro k₁ _ rfl cs hcs; exact hcs
    exact hcast (n + a + b) (n + (a + b)) (Nat.add_assoc n a b) fullRaw hraw_valid
  have hlb := hsub (a + b) full hfull_valid htarget
  have hfull_len : full.length = circ.length + dec.length := by
    have hcast_len : ∀ (k₁ k₂ : ℕ) (heq : k₁ = k₂)
        (cs : List (List (Fin k₁ × Fin k₁ × Matrix (Fin 4) (Fin 4) ℂ))),
        (heq ▸ cs : List (List (Fin k₂ × Fin k₂ × Matrix (Fin 4) (Fin 4) ℂ))).length = cs.length := by
      rintro k₁ _ rfl _; rfl
    rw [hcast_len (n + a + b) (n + (a + b)) (Nat.add_assoc n a b) fullRaw]
    simp [fullRaw, padCircuit]
  rw [hfull_len, Nat.cast_add] at hlb
  have hdom_n := hN₁ n (by omega)
  linarith

/-- Combined Master Blueprint Statement for Track 1. -/
def statementProp : Prop :=
  (QPCPSqrtDepthV2 → QPCPSuperLogDepthV2) ∧
  (QPCPSuperLogDepthV2 → NLTSLogDepthV2) ∧
  (ABN_LightConeConcentration → ABN_FourierClusterUncertainty →
    ABN_ExistsClusteredGoodCSS → NLTSLogDepthV2) ∧
  (QLTCConstantSoundness → ABN_ExistsClusteredGoodCSS) ∧
  (StabilizerLogDepthBarrier → QPCPSuperLogDepthV2 → NLStabV2)

theorem proof : statementProp :=
  ⟨qpcp_sqrt_implies_superlog_v2,
   qpcp_superlog_implies_nlts_v2,
   abn_three_pillars_imply_nlts,
   qltc_implies_clustered_good_css,
   stabilizer_barrier_and_superlog_imply_nlstab⟩
