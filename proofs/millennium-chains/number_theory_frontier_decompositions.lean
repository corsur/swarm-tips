-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Logic.Function.Iterate
import Mathlib.Data.Nat.Prime.Basic
import Mathlib.Data.Finset.Basic
import Mathlib.Data.Finset.Lattice.Fold
import Mathlib.Data.Fintype.Pigeonhole
import Mathlib.Analysis.Real.Sqrt
import Mathlib.Analysis.SpecialFunctions.Pow.Real
import Mathlib.Algebra.Order.Floor.Ring
import Mathlib.Tactic.IntervalCases
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Positivity
import Mathlib.Tactic.Linarith

/-!
# Master Reduction Verification: Classic Number Theory & Additive Combinatorics Frontier Decompositions

Zero-`sorry` Lean 4 kernel verification linking four classic number-theory and combinatorics
open-problem families in `tests/fixtures/lean/catalog/open/`:
1. **Collatz Conjecture (Exact Bidirectional Conjunctive Equivalence)**:
   `CollatzParent ↔ (CollatzNoNontrivialCycles ∧ CollatzAllOrbitsBounded)`
   (`collatz.lean` ↔ `open-collatz-sub-no-nontrivial-cycles.lean` ∧
   `open-collatz-sub-all-orbits-bounded.lean`).
2. **Erdős Problem #30 — Sidon Sets (3-Level Asymptotic Reduction Chain)**:
   `Erdos30Parent → Erdos30ChildOQuarter → Erdos30ChildHalfQuarter`
   (`open-erdos-30-sidon-epsilon.lean` → `open-erdos-30-sub-sidon-o-quarter.lean` →
   `open-erdos-30-sub-sidon-half-quarter.lean`).
3. **Twin Primes / Bounded Prime Gaps (3-Level Reduction Chain)**:
   `TwinPrimesParent → TwinPrimesGapLe6 → TwinPrimesGapLe12`
   (`twin-primes.lean` → `open-twin-primes-sub-gap-le-6.lean` →
   `open-twin-primes-sub-gap-le-12.lean`).
4. **Binary Goldbach Conjecture (Asymptotic Reduction)**:
   `GoldbachParent → GoldbachAsymptotic`
   (`goldbach.lean` → `open-goldbach-sub-asymptotic.lean`).

All parent and sub-lemma predicates below match the catalog statements verbatim.
-/

-- ============================================================================
-- 1. Collatz Conjecture ↔ (No Nontrivial Cycles ∧ All Orbits Bounded)
-- ============================================================================

/-- Verbatim Collatz map from `collatz.lean`. -/
def collatz (n : ℕ) : ℕ := if n % 2 = 0 then n / 2 else 3 * n + 1

/-- Parent statement (`collatz.lean`). -/
def CollatzParent : Prop :=
  ∀ n : ℕ, 0 < n → ∃ k : ℕ, collatz^[k] n = 1

/-- Conjunct 1 (`open-collatz-sub-no-nontrivial-cycles.lean`). -/
def CollatzNoNontrivialCycles : Prop :=
  ∀ n : ℕ, 0 < n → (∃ k : ℕ, 0 < k ∧ collatz^[k] n = n) → ∃ j : ℕ, collatz^[j] n = 1

/-- Conjunct 2 (`open-collatz-sub-all-orbits-bounded.lean`). -/
def CollatzAllOrbitsBounded : Prop :=
  ∀ n : ℕ, 0 < n → ∃ B : ℕ, ∀ k : ℕ, collatz^[k] n ≤ B

-- ============================================================================
-- 2. Erdős Problem #30: O(N^ε) → o(N^(1/4)) → (1/2) · N^(1/4)
-- ============================================================================

/-- Verbatim Sidon set predicate from `open-erdos-30-sidon-epsilon.lean`. -/
def IsSidonIn (N : ℕ) (A : Finset ℕ) : Prop :=
  (∀ a ∈ A, 1 ≤ a ∧ a ≤ N) ∧
  (∀ a ∈ A, ∀ b ∈ A, ∀ c ∈ A, ∀ d ∈ A,
    a ≤ b → c ≤ d → a + b = c + d → a = c ∧ b = d)

/-- Parent statement (`open-erdos-30-sidon-epsilon.lean`). -/
def Erdos30Parent : Prop :=
  ∀ (ε : ℝ), 0 < ε →
    ∃ (C : ℝ), 0 < C ∧
      ∀ (N : ℕ), 1 ≤ N →
        ∀ (A : Finset ℕ), IsSidonIn N A →
          (A.card : ℝ) ≤ Real.sqrt (N : ℝ) + C * (N : ℝ) ^ ε

/-- Child 0 statement (`open-erdos-30-sub-sidon-o-quarter.lean`). -/
def Erdos30ChildOQuarter : Prop :=
  ∀ (δ : ℝ), 0 < δ →
    ∃ (N₀ : ℕ), ∀ (N : ℕ), N₀ ≤ N →
      ∀ (A : Finset ℕ), IsSidonIn N A →
        (A.card : ℝ) ≤ Real.sqrt (N : ℝ) + δ * (N : ℝ) ^ (1 / 4 : ℝ)

/-- Child 1 statement (`open-erdos-30-sub-sidon-half-quarter.lean`). -/
def Erdos30ChildHalfQuarter : Prop :=
  ∃ (N₀ : ℕ), ∀ (N : ℕ), N₀ ≤ N →
    ∀ (A : Finset ℕ), IsSidonIn N A →
      (A.card : ℝ) ≤ Real.sqrt (N : ℝ) + (1 / 2 : ℝ) * (N : ℝ) ^ (1 / 4 : ℝ)

-- ============================================================================
-- 3. Twin Primes: gap = 2 → gap ≤ 6 → gap ≤ 12
-- ============================================================================

/-- Parent statement (`twin-primes.lean`). -/
def TwinPrimesParent : Prop :=
  ∀ n : ℕ, ∃ p, n ≤ p ∧ Nat.Prime p ∧ Nat.Prime (p + 2)

/-- Level-1 stepping stone (`open-twin-primes-sub-gap-le-6.lean`). -/
def TwinPrimesGapLe6 : Prop :=
  ∀ N : ℕ, ∃ p q : ℕ, N ≤ p ∧ Nat.Prime p ∧ Nat.Prime q ∧ p < q ∧ q - p ≤ 6

/-- Level-2 stepping stone (`open-twin-primes-sub-gap-le-12.lean`). -/
def TwinPrimesGapLe12 : Prop :=
  ∀ N : ℕ, ∃ p q : ℕ, N ≤ p ∧ Nat.Prime p ∧ Nat.Prime q ∧ p < q ∧ q - p ≤ 12

-- ============================================================================
-- 4. Goldbach Conjecture: All Even n > 2 → Asymptotic Binary Goldbach
-- ============================================================================

/-- Parent statement (`goldbach.lean`). -/
def GoldbachParent : Prop :=
  ∀ n : ℕ, 2 < n → Even n → ∃ p q, Nat.Prime p ∧ Nat.Prime q ∧ n = p + q

/-- Child statement (`open-goldbach-sub-asymptotic.lean`). -/
def GoldbachAsymptotic : Prop :=
  ∃ N₀ : ℕ, ∀ n : ℕ, N₀ ≤ n → Even n → ∃ p q : ℕ, Nat.Prime p ∧ Nat.Prime q ∧ n = p + q

-- ============================================================================
-- Master Reduction Proposition & Kernel-Verified Proofs
-- ============================================================================

/-- Master Reduction Theorem for Classic Number Theory & Combinatorics Decompositions:
    (1) Exact conjunctive equivalence `CollatzParent ↔ (CollatzNoNontrivialCycles ∧ CollatzAllOrbitsBounded)`;
    (2) 3-level Sidon chain `Erdos30Parent → Erdos30ChildOQuarter → Erdos30ChildHalfQuarter`;
    (3) 3-level bounded prime-gap chain `TwinPrimesParent → TwinPrimesGapLe6 → TwinPrimesGapLe12`;
    (4) Goldbach reduction `GoldbachParent → GoldbachAsymptotic`. -/
def statementProp : Prop :=
  (CollatzParent ↔ (CollatzNoNontrivialCycles ∧ CollatzAllOrbitsBounded)) ∧
  ((Erdos30Parent → Erdos30ChildOQuarter) ∧ (Erdos30ChildOQuarter → Erdos30ChildHalfQuarter)) ∧
  ((TwinPrimesParent → TwinPrimesGapLe6) ∧ (TwinPrimesGapLe6 → TwinPrimesGapLe12)) ∧
  (GoldbachParent → GoldbachAsymptotic)

lemma collatz_pos {n : ℕ} (hn : 0 < n) : 0 < collatz n := by
  unfold collatz
  split_ifs <;> omega

private lemma collatz_iterate_pos {n : ℕ} (hn : 0 < n) (k : ℕ) : 0 < collatz^[k] n := by
  induction k with
  | zero => exact hn
  | succ k ih =>
    rw [Function.iterate_succ_apply']
    exact collatz_pos ih

private lemma collatz_iter_three_mul_one (q : ℕ) : collatz^[3 * q] 1 = 1 := by
  induction q with
  | zero => rfl
  | succ q ih =>
    have hmul : 3 * (q + 1) = 3 + 3 * q := by omega
    rw [hmul, Function.iterate_add_apply, ih]
    decide

private lemma collatz_iter_one_le_four (k : ℕ) : collatz^[k] 1 ≤ 4 := by
  have hsplit : k = k % 3 + 3 * (k / 3) := (Nat.mod_add_div k 3).symm
  rw [hsplit, Function.iterate_add_apply, collatz_iter_three_mul_one]
  have hlt : k % 3 < 3 := Nat.mod_lt k (by decide)
  interval_cases (k % 3) <;> decide

lemma collatz_iff_aux :
    CollatzParent ↔ (CollatzNoNontrivialCycles ∧ CollatzAllOrbitsBounded) := by
  constructor
  · intro hParent
    refine ⟨?_, ?_⟩
    · intro n hn _
      exact hParent n hn
    · intro n hn
      obtain ⟨k₀, hk₀⟩ := hParent n hn
      refine ⟨max ((Finset.range k₀).sup (fun i => collatz^[i] n)) 4, ?_⟩
      intro k
      by_cases hk : k < k₀
      · have hle : collatz^[k] n ≤ (Finset.range k₀).sup (fun i => collatz^[i] n) :=
          Finset.le_sup (f := fun i => collatz^[i] n) (Finset.mem_range.mpr hk)
        exact le_trans hle (le_max_left _ _)
      · have hsplit : k = (k - k₀) + k₀ := by omega
        rw [hsplit, Function.iterate_add_apply, hk₀]
        exact le_trans (collatz_iter_one_le_four (k - k₀)) (le_max_right _ _)
  · rintro ⟨hNoCyc, hBdd⟩ n hn
    obtain ⟨B, hB⟩ := hBdd n hn
    let f : Fin (B + 2) → Fin (B + 1) :=
      fun i => ⟨collatz^[i.val] n, Nat.lt_succ_of_le (hB i.val)⟩
    have hcard : Fintype.card (Fin (B + 1)) < Fintype.card (Fin (B + 2)) := by
      simp
    obtain ⟨a, b, hab, hfab⟩ := Fintype.exists_ne_map_eq_of_card_lt f hcard
    have hval_eq : collatz^[a.val] n = collatz^[b.val] n := congrArg Fin.val hfab
    have hne_val : a.val ≠ b.val := fun h => hab (Fin.ext h)
    have hpair : ∃ i j : ℕ, i < j ∧ collatz^[i] n = collatz^[j] n := by
      rcases lt_or_gt_of_ne hne_val with hlt | hgt
      · exact ⟨a.val, b.val, hlt, hval_eq⟩
      · exact ⟨b.val, a.val, hgt, hval_eq.symm⟩
    obtain ⟨i, j, hij, heq⟩ := hpair
    have hm_pos : 0 < collatz^[i] n := collatz_iterate_pos hn i
    have hcyc : collatz^[j - i] (collatz^[i] n) = collatz^[i] n := by
      rw [← Function.iterate_add_apply, show (j - i) + i = j by omega]
      exact heq.symm
    obtain ⟨t, ht⟩ := hNoCyc (collatz^[i] n) hm_pos ⟨j - i, by omega, hcyc⟩
    refine ⟨t + i, ?_⟩
    rw [Function.iterate_add_apply]
    exact ht

lemma erdos30_parent_implies_o_quarter_aux : Erdos30Parent → Erdos30ChildOQuarter := by
  intro hParent δ hδ
  obtain ⟨C, hC, hBound⟩ := hParent (1 / 8 : ℝ) (by norm_num)
  refine ⟨max 1 (Nat.ceil ((C / δ) ^ 8)), ?_⟩
  intro N hN A hSidon
  have hN1 : 1 ≤ N := le_trans (le_max_left _ _) hN
  have hNceil : Nat.ceil ((C / δ) ^ 8) ≤ N := le_trans (le_max_right _ _) hN
  have hBase := hBound N hN1 A hSidon
  have hN_pos : (0 : ℝ) < (N : ℝ) := by exact_mod_cast (show 0 < N by omega)
  have hRatio_nonneg : (0 : ℝ) ≤ C / δ := div_nonneg (le_of_lt hC) (le_of_lt hδ)
  have hPow_le : (C / δ) ^ (8 : ℝ) ≤ (N : ℝ) := by
    have h1 : (C / δ) ^ 8 ≤ (Nat.ceil ((C / δ) ^ 8) : ℝ) := Nat.le_ceil _
    have h2 : (Nat.ceil ((C / δ) ^ 8) : ℝ) ≤ (N : ℝ) := by exact_mod_cast hNceil
    rw [show (8 : ℝ) = ((8 : ℕ) : ℝ) by norm_num, Real.rpow_natCast]
    exact le_trans h1 h2
  have hEighth : C / δ ≤ (N : ℝ) ^ (1 / 8 : ℝ) := by
    have hmono :=
      Real.rpow_le_rpow (Real.rpow_nonneg hRatio_nonneg (8 : ℝ)) hPow_le (by norm_num : (0 : ℝ) ≤ 1 / 8)
    rw [← Real.rpow_mul hRatio_nonneg] at hmono
    norm_num at hmono
    exact hmono
  have hC_le : C ≤ δ * (N : ℝ) ^ (1 / 8 : ℝ) := by
    have hmul := mul_le_mul_of_nonneg_left hEighth (le_of_lt hδ)
    have hsimp : δ * (C / δ) = C := mul_div_cancel₀ C (ne_of_gt hδ)
    linarith
  have hSplit : (N : ℝ) ^ (1 / 4 : ℝ) = (N : ℝ) ^ (1 / 8 : ℝ) * (N : ℝ) ^ (1 / 8 : ℝ) := by
    rw [← Real.rpow_add hN_pos]
    norm_num
  have hTerm_le : C * (N : ℝ) ^ (1 / 8 : ℝ) ≤ δ * (N : ℝ) ^ (1 / 4 : ℝ) := by
    rw [hSplit, ← mul_assoc]
    exact mul_le_mul_of_nonneg_right hC_le (Real.rpow_nonneg (le_of_lt hN_pos) _)
  linarith

lemma erdos30_o_quarter_implies_half_quarter_aux :
    Erdos30ChildOQuarter → Erdos30ChildHalfQuarter := by
  intro hO
  exact hO (1 / 2 : ℝ) (by norm_num)

lemma twin_primes_parent_implies_gap_le_6_aux : TwinPrimesParent → TwinPrimesGapLe6 := by
  intro hParent N
  obtain ⟨p, hNp, hp, hp2⟩ := hParent N
  exact ⟨p, p + 2, hNp, hp, hp2, by omega, by omega⟩

lemma twin_primes_gap_le_6_implies_gap_le_12_aux : TwinPrimesGapLe6 → TwinPrimesGapLe12 := by
  intro h6 N
  obtain ⟨p, q, hNp, hp, hq, hlt, hgap⟩ := h6 N
  exact ⟨p, q, hNp, hp, hq, hlt, by omega⟩

lemma goldbach_parent_implies_asymptotic_aux : GoldbachParent → GoldbachAsymptotic := by
  intro hParent
  exact ⟨4, fun n hn heven => hParent n (by omega) heven⟩

theorem proof : statementProp :=
  ⟨collatz_iff_aux,
   ⟨erdos30_parent_implies_o_quarter_aux, erdos30_o_quarter_implies_half_quarter_aux⟩,
   ⟨twin_primes_parent_implies_gap_le_6_aux, twin_primes_gap_le_6_implies_gap_le_12_aux⟩,
   goldbach_parent_implies_asymptotic_aux⟩

-- Named theorem exports
theorem collatz_iff_no_cycles_and_bounded :
    CollatzParent ↔ (CollatzNoNontrivialCycles ∧ CollatzAllOrbitsBounded) := proof.1

theorem collatz_parent_implies_no_nontrivial_cycles :
    CollatzParent → CollatzNoNontrivialCycles := fun h => (proof.1.mp h).1

theorem collatz_parent_implies_all_orbits_bounded :
    CollatzParent → CollatzAllOrbitsBounded := fun h => (proof.1.mp h).2

theorem collatz_no_cycles_and_bounded_implies_parent :
    CollatzNoNontrivialCycles → CollatzAllOrbitsBounded → CollatzParent :=
  fun h1 h2 => proof.1.mpr ⟨h1, h2⟩

theorem erdos30_parent_implies_o_quarter : Erdos30Parent → Erdos30ChildOQuarter := proof.2.1.1

theorem erdos30_o_quarter_implies_half_quarter :
    Erdos30ChildOQuarter → Erdos30ChildHalfQuarter := proof.2.1.2

theorem erdos30_parent_implies_half_quarter : Erdos30Parent → Erdos30ChildHalfQuarter :=
  fun h => erdos30_o_quarter_implies_half_quarter (erdos30_parent_implies_o_quarter h)

theorem twin_primes_parent_implies_gap_le_6 : TwinPrimesParent → TwinPrimesGapLe6 := proof.2.2.1.1

theorem twin_primes_gap_le_6_implies_gap_le_12 : TwinPrimesGapLe6 → TwinPrimesGapLe12 :=
  proof.2.2.1.2

theorem twin_primes_parent_implies_gap_le_12 : TwinPrimesParent → TwinPrimesGapLe12 :=
  fun h => twin_primes_gap_le_6_implies_gap_le_12 (twin_primes_parent_implies_gap_le_6 h)

theorem goldbach_parent_implies_asymptotic : GoldbachParent → GoldbachAsymptotic := proof.2.2.2
