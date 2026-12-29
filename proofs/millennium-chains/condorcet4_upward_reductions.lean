-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Fin
import Mathlib.Data.Fintype.Powerset
import Mathlib.Data.Finset.Card
import Mathlib.Data.Real.Basic
import Mathlib.GroupTheory.Perm.Basic
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.BigOperators.Fin
import Mathlib.Algebra.Order.BigOperators.Group.Finset
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum
import SwarmProofs.Chains.Condorcet.Defs.V1

/-!
# Master Upward Reductions: Condorcet Winning Set Size ≤ 4 (`SwarmProofs.Chains.Condorcet.Defs.V1`)

Zero-`sorry` Lean 4 kernel verification of the exact bidirectional equivalences and upward
reductions for the live Mainnet Condorcet-4 open problem (`bidir-phil-condorcet-winning-set-4.lean`):
1. `condorcet4_weighted_iff_parent : Condorcet4Weighted ↔ Condorcet4Parent`
2. `condorcet4_hypergraph_iff_parent : Condorcet4HypergraphTransversal ↔ Condorcet4Parent`
3. `condorcet4_prob_cert_iff_parent : Condorcet4ProbabilisticCert ↔ Condorcet4Parent`
4. `condorcet4_weak_iff_odd : Condorcet4Weak ↔ Condorcet4Odd`
5. `condorcet4_parent_implies_weak : Condorcet4Parent → Condorcet4Weak`
-/

-- ============================================================================
-- 1. Weighted Profiles ↔ Unweighted Profiles (`Condorcet4Weighted ↔ Condorcet4Parent`)
-- ============================================================================

private lemma card_filter_list_get {α : Type*} (L : List α) (p : α → Bool) :
    (Finset.univ.filter (fun j : Fin L.length => p (L.get j) = true)).card = L.countP p := by
  induction L with
  | nil => simp
  | cons a tl ih =>
    rw [List.countP_cons]
    have hsplit :
        (Finset.univ.filter (fun j : Fin (a :: tl).length => p ((a :: tl).get j) = true)).card =
        (if p a = true then 1 else 0) +
        (Finset.univ.filter (fun j : Fin tl.length => p (tl.get j) = true)).card := by
      have hcard_eq :
          (Finset.univ.filter (fun j : Fin (tl.length + 1) => p ((a :: tl).get j) = true)).card =
          Finset.sum Finset.univ
            (fun j : Fin (tl.length + 1) => if p ((a :: tl).get j) = true then 1 else 0) := by
        rw [Finset.card_filter]
      have hcard_tl :
          (Finset.univ.filter (fun j : Fin tl.length => p (tl.get j) = true)).card =
          Finset.sum Finset.univ
            (fun j : Fin tl.length => if p (tl.get j) = true then 1 else 0) := by
        rw [Finset.card_filter]
      change (Finset.univ.filter (fun j : Fin (tl.length + 1) => p ((a :: tl).get j) = true)).card = _
      rw [hcard_eq, Fin.sum_univ_succ, hcard_tl]
      rfl
    rw [hsplit, ih]
    cases p a <;> simp [Nat.add_comm]

private lemma list_sum_map_finRange {n : ℕ} (f : Fin n → ℕ) :
    ((List.finRange n).map f).sum = Finset.sum Finset.univ f := by
  induction n with
  | zero => simp
  | succ n ih =>
    rw [Fin.sum_univ_succ, List.finRange_succ, List.map_cons, List.sum_cons,
      List.map_map]
    exact congrArg (f 0 + ·) (ih (fun i => f i.succ))

private lemma countP_flatMap_replicate {n : ℕ} (w : Fin n → ℕ) (p : Fin n → Bool) :
    ((List.finRange n).flatMap (fun i => List.replicate (w i) i)).countP p =
      Finset.sum (Finset.univ.filter (fun i : Fin n => p i = true)) w := by
  rw [List.countP_flatMap]
  have hmap : ((List.finRange n).map (List.countP p ∘ fun i => List.replicate (w i) i)) =
      ((List.finRange n).map (fun i => if p i = true then w i else 0)) := by
    apply List.map_congr_left
    intro i _
    simp only [Function.comp_apply, List.countP_replicate]
  rw [hmap, list_sum_map_finRange, Finset.sum_filter]

/-- Exact bidirectional equivalence between integer-weighted and unweighted strict-preference
    elections for Condorcet winning set size `≤ 4`. -/
theorem condorcet4_weighted_iff_parent : Condorcet4Weighted ↔ Condorcet4Parent := by
  constructor
  · intro hW m n hm hn rank
    rcases hW m n hm hn rank (fun _ => 1) (by simpa using hn) with ⟨S, hcard, hne, hcond⟩
    refine ⟨S, hcard, hne, fun c hc => ?_⟩
    have h := hcond c hc
    simpa [weightedOpp, oppCount] using h
  · intro hP m n hm hn rank w hw
    let L : List (Fin n) := (List.finRange n).flatMap (fun i => List.replicate (w i) i)
    have hlen : L.length = Finset.sum Finset.univ w := by
      dsimp [L]
      rw [List.length_flatMap]
      have hmap : (List.finRange n).map (fun i => (List.replicate (w i) i).length) =
          (List.finRange n).map w := by
        apply List.map_congr_left
        intro i _
        exact List.length_replicate
      rw [hmap, list_sum_map_finRange]
    have hLpos : 0 < L.length := by omega
    let rank' : Fin L.length → Equiv.Perm (Fin m) := fun j => rank (L.get j)
    rcases hP m L.length hm hLpos rank' with ⟨S, hcard, hne, hcond⟩
    refine ⟨S, hcard, hne, fun c hc => ?_⟩
    have h := hcond c hc
    have hopp : oppCount rank' S c = weightedOpp rank w S c := by
      unfold oppCount weightedOpp
      let p : Fin n → Bool := fun i => decide (∀ s ∈ S, (rank i c).val < (rank i s).val)
      have h1 : (Finset.univ.filter (fun j : Fin L.length =>
          ∀ s ∈ S, (rank' j c).val < (rank' j s).val)).card =
          (Finset.univ.filter (fun j : Fin L.length => p (L.get j) = true)).card := by
        congr 1; ext j; simp [p, rank']
      rw [h1, card_filter_list_get L p]
      dsimp [L]
      rw [countP_flatMap_replicate w p]
      congr 1; ext i; simp [p]
    rw [hopp] at h
    exact lt_of_lt_of_eq h hlen

-- ============================================================================
-- 2. Majority-Hypergraph Transversal ↔ Parent
-- ============================================================================

/-- Exact bidirectional equivalence between majority-upper-set hypergraph transversals of size
    `≤ 4` and Condorcet winning sets of size `≤ 4`. -/
theorem condorcet4_hypergraph_iff_parent :
    Condorcet4HypergraphTransversal ↔ Condorcet4Parent := by
  constructor
  · intro hH m n hm hn rank
    rcases hH m n hm hn rank with ⟨S, hcard, htrans⟩
    refine ⟨S, hcard, ?_, ?_⟩
    · rcases htrans ⟨0, hm⟩ Finset.univ (by simp; omega) with ⟨s, hs⟩
      exact ⟨s, (Finset.mem_inter.mp hs).1⟩
    · intro c hc
      let V : Finset (Fin n) :=
        Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)
      change 2 * V.card < n
      by_contra hge
      push Not at hge
      rcases htrans c V hge with ⟨s, hs⟩
      rcases Finset.mem_inter.mp hs with ⟨hsS, hsU⟩
      rcases Finset.mem_filter.mp hsU with ⟨_, ⟨i, hiV, hle⟩⟩
      have hlt : (rank i c).val < (rank i s).val := (Finset.mem_filter.mp hiV).2 s hsS
      omega
  · intro hP m n hm hn rank
    rcases hP m n hm hn rank with ⟨S, hcard, hne, hcond⟩
    refine ⟨S, hcard, fun c V hV => ?_⟩
    have hVne : V.Nonempty := by
      rw [Finset.nonempty_iff_ne_empty]
      intro hemp
      rw [hemp, Finset.card_empty] at hV
      omega
    by_cases hc : c ∈ S
    · rcases hVne with ⟨i, hiV⟩
      refine ⟨c, Finset.mem_inter.mpr ⟨hc, Finset.mem_filter.mpr ⟨Finset.mem_univ c, i, hiV, le_rfl⟩⟩⟩
    · have hlt := hcond c hc
      let oppV : Finset (Fin n) :=
        Finset.univ.filter (fun i : Fin n => ∀ s ∈ S, (rank i c).val < (rank i s).val)
      have hnot_sub : ¬ (V ⊆ oppV) := by
        intro hsub
        have hcle : V.card ≤ oppV.card := Finset.card_le_card hsub
        change 2 * oppV.card < n at hlt
        omega
      rcases Finset.not_subset.mp hnot_sub with ⟨i, hiV, hiNot⟩
      have hnot_all : ¬ (∀ s ∈ S, (rank i c).val < (rank i s).val) := by
        intro hall
        exact hiNot (Finset.mem_filter.mpr ⟨Finset.mem_univ i, hall⟩)
      push Not at hnot_all
      rcases hnot_all with ⟨s, hsS, hle⟩
      exact ⟨s, Finset.mem_inter.mpr
        ⟨hsS, Finset.mem_filter.mpr ⟨Finset.mem_univ s, i, hiV, hle⟩⟩⟩

-- ============================================================================
-- 3. First-Moment Probabilistic Certificate ↔ Parent
-- ============================================================================

private lemma condorcetViolationCount_eq_zero_iff {m n : ℕ}
    (rank : Fin n → Equiv.Perm (Fin m)) (S : Finset (Fin m)) (hne : S.Nonempty) :
    condorcetViolationCount rank S = 0 ↔ IsCondorcetSet rank S := by
  unfold condorcetViolationCount IsCondorcetSet
  rw [Finset.card_eq_zero, Finset.filter_eq_empty_iff]
  constructor
  · intro h
    refine ⟨hne, fun c hc => ?_⟩
    have hnot := h (Finset.mem_univ c)
    push Not at hnot
    exact hnot hc
  · rintro ⟨_, hcond⟩ c _
    intro ⟨hc, hge⟩
    have hlt := hcond c hc
    omega

/-- Exact bidirectional equivalence between the Erdős first-moment probabilistic certificate over
    committees of size `≤ 4` and universal Condorcet winning set size `≤ 4`. -/
theorem condorcet4_prob_cert_iff_parent :
    Condorcet4ProbabilisticCert ↔ Condorcet4Parent := by
  constructor
  · intro hProb m n hm hn rank
    rcases hProb m n hm hn rank with ⟨μ, hnonneg, hsum1, hexp⟩
    by_contra hnone
    push Not at hnone
    have hge1 : ∀ S ∈ committeesLe m 4, (1 : ℝ) ≤ (condorcetViolationCount rank S : ℝ) := by
      intro S hS
      rcases Finset.mem_filter.mp hS with ⟨_, hne, hcard⟩
      have hnotCWS : ¬ IsCondorcetSet rank S := hnone S hcard
      have hpos : 0 < condorcetViolationCount rank S := by
        by_contra hz
        have hzero : condorcetViolationCount rank S = 0 := by omega
        exact hnotCWS ((condorcetViolationCount_eq_zero_iff rank S hne).mp hzero)
      have h1 : (1 : ℕ) ≤ condorcetViolationCount rank S := hpos
      exact_mod_cast h1
    have hsum_ge :
        Finset.sum (committeesLe m 4) μ ≤
        Finset.sum (committeesLe m 4)
          (fun S => μ S * (condorcetViolationCount rank S : ℝ)) := by
      apply Finset.sum_le_sum
      intro S hS
      have h0 := hnonneg S hS
      have h1 := hge1 S hS
      nlinarith
    linarith
  · intro hP m n hm hn rank
    rcases hP m n hm hn rank with ⟨S₀, hcard, hCWS⟩
    have hmem : S₀ ∈ committeesLe m 4 :=
      Finset.mem_filter.mpr ⟨Finset.mem_univ S₀, hCWS.1, hcard⟩
    let μ : Finset (Fin m) → ℝ := fun S => if S = S₀ then 1 else 0
    refine ⟨μ, ?_, ?_, ?_⟩
    · intro S _
      dsimp [μ]
      split_ifs <;> norm_num
    · dsimp [μ]
      simp [hmem]
    · have hzero : condorcetViolationCount rank S₀ = 0 :=
        (condorcetViolationCount_eq_zero_iff rank S₀ hCWS.1).mpr hCWS
      have hterm : ∀ S ∈ committeesLe m 4,
          μ S * (condorcetViolationCount rank S : ℝ) = 0 := by
        intro S _
        dsimp [μ]
        split_ifs with hEq
        · subst hEq; simp [hzero]
        · simp
      rw [Finset.sum_eq_zero hterm]
      norm_num

-- ============================================================================
-- 4. Weak Condorcet-4 ↔ Odd-Electorate Condorcet-4 & Parent → Weak
-- ============================================================================

/-- Exact bidirectional equivalence between Weak Condorcet-4 (all `n ≥ 1`, opposition `≤ n / 2`)
    and Strict Condorcet-4 on odd electorates (`Odd n`, opposition `< n / 2`). -/
theorem condorcet4_weak_iff_odd : Condorcet4Weak ↔ Condorcet4Odd := by
  constructor
  · intro hW m n hm hodd rank
    rcases hodd with ⟨k, rfl⟩
    rcases hW m (2 * k + 1) hm (by omega) rank with ⟨S, hcard, hne, hweak⟩
    refine ⟨S, hcard, hne, fun c hc => ?_⟩
    have hle := hweak c hc
    omega
  · intro hO m n hm hn rank
    rcases Nat.even_or_odd n with ⟨k, hk⟩ | hodd
    · have hkpos : 0 < k := by omega
      have hn_eq : n = (2 * (k - 1) + 1) + 1 := by omega
      let n' := 2 * (k - 1) + 1
      have hodd' : Odd n' := ⟨k - 1, rfl⟩
      let rank' : Fin n' → Equiv.Perm (Fin m) := fun i => rank ⟨i.val, by omega⟩
      rcases hO m n' hm hodd' rank' with ⟨S, hcard, hne, hcond'⟩
      refine ⟨S, hcard, hne, fun c hc => ?_⟩
      have hlt' := hcond' c hc
      have hle_step : oppCount rank S c ≤ oppCount rank' S c + 1 := by
        unfold oppCount
        let P : Fin n → Prop := fun i => ∀ s ∈ S, (rank i c).val < (rank i s).val
        let last : Fin n := ⟨n', by omega⟩
        let A : Finset (Fin n) := Finset.univ.filter (fun i : Fin n => P i)
        let A' : Finset (Fin n') :=
          Finset.univ.filter (fun i : Fin n' => ∀ s ∈ S, (rank' i c).val < (rank' i s).val)
        let emb : Fin n' → Fin n := fun i => ⟨i.val, by omega⟩
        have hemb_inj : Function.Injective emb := by
          intro a b hab
          exact Fin.ext (congrArg (fun x : Fin n => x.val) hab)
        have hsub : A ⊆ A'.image emb ∪ {last} := by
          intro i hi
          by_cases hlt : i.val < n'
          · apply Finset.mem_union_left
            refine Finset.mem_image.mpr ⟨⟨i.val, hlt⟩, ?_, Fin.ext rfl⟩
            refine Finset.mem_filter.mpr ⟨Finset.mem_univ _, ?_⟩
            exact (Finset.mem_filter.mp hi).2
          · apply Finset.mem_union_right
            simp only [Finset.mem_singleton]
            ext; dsimp [last]; omega
        calc A.card ≤ (A'.image emb ∪ {last}).card := Finset.card_le_card hsub
          _ ≤ (A'.image emb).card + ({last} : Finset (Fin n)).card := Finset.card_union_le _ _
          _ = A'.card + 1 := by rw [Finset.card_image_of_injective _ hemb_inj, Finset.card_singleton]
      omega
    · rcases hO m n hm hodd rank with ⟨S, hcard, hne, hcond⟩
      exact ⟨S, hcard, hne, fun c hc => Nat.le_of_lt (hcond c hc)⟩

/-- Strict Condorcet-4 directly implies Weak Condorcet-4. -/
theorem condorcet4_parent_implies_weak : Condorcet4Parent → Condorcet4Weak := by
  intro hP m n hm hn rank
  rcases hP m n hm hn rank with ⟨S, hcard, hne, hcond⟩
  exact ⟨S, hcard, hne, fun c hc => Nat.le_of_lt (hcond c hc)⟩

/-- Master conjunction bundling all five Track 8 Condorcet-4 upward reductions. -/
def statementProp : Prop :=
  (Condorcet4Weighted ↔ Condorcet4Parent) ∧
  (Condorcet4HypergraphTransversal ↔ Condorcet4Parent) ∧
  (Condorcet4ProbabilisticCert ↔ Condorcet4Parent) ∧
  (Condorcet4Weak ↔ Condorcet4Odd) ∧
  (Condorcet4Parent → Condorcet4Weak)

theorem proof : statementProp :=
  ⟨condorcet4_weighted_iff_parent,
   condorcet4_hypergraph_iff_parent,
   condorcet4_prob_cert_iff_parent,
   condorcet4_weak_iff_odd,
   condorcet4_parent_implies_weak⟩
