-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Finset.Basic
import Mathlib.Data.Finset.SymmDiff
import Mathlib.Data.Fintype.BigOperators
import Mathlib.Data.Fintype.Pi
import Mathlib.Data.Fintype.Powerset
import Mathlib.Data.Real.Basic
import Mathlib.Analysis.SpecialFunctions.Log.Basic
import Mathlib.Analysis.SpecialFunctions.Log.NegMulLog
import Mathlib.Algebra.BigOperators.Group.Finset.Basic
import Mathlib.Algebra.BigOperators.Field
import Mathlib.Algebra.Order.BigOperators.Group.Finset
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.NormNum
import Mathlib.Tactic.Positivity
import Mathlib.Tactic.Ring
import SwarmProofs.Chains.BoolFourier.Defs.V2

/-!
# Master Upward Reductions: Boolean Fourier Frontier (`SwarmProofs.Chains.BoolFourier.Defs.V2`)

Zero-`sorry` Lean 4 kernel verification of the complete Fourier-analytic implication web connecting
the four open Boolean Fourier conjectures (FEI, Fourier Concentration, FMEI, Mansour):
1. Self-contained zero-`sorry` proofs of Parseval (`∑_S f̂(S)² = 1`), Discrete Poincaré
   (`1 - f̂(∅)² ≤ I(f)`), and the width-`w` DNF total-influence bound (`I(f) ≤ 2w`).
2. `fei_implies_concentration : BoolFourierFEI → BoolFourierConcentration`
3. `concentration_implies_fmei : BoolFourierConcentration → BoolFourierFMEI`
4. `concentration_implies_mansour : BoolFourierConcentration → BoolFourierMansour`
5. `fei_implies_fmei : BoolFourierFEI → BoolFourierFMEI`
-/

-- ============================================================================
-- 1. Walsh–Fourier Orthogonality, Parseval, and Discrete Poincaré
-- ============================================================================

private lemma boolSign_sq (b : Bool) : boolSign b * boolSign b = 1 := by
  cases b <;> simp [boolSign]

private lemma boolSign_sq' (b : Bool) : (boolSign b) ^ 2 = 1 := by
  cases b <;> simp [boolSign]

private lemma boolSign_not (b : Bool) : boolSign (!b) = -boolSign b := by
  cases b <;> simp [boolSign]

private lemma boolSign_mul_ne {a b : Bool} (h : a ≠ b) : boolSign a * boolSign b = -1 := by
  cases a <;> cases b <;> simp_all [boolSign]

private lemma flipBit_invol (n : ℕ) (i : Fin n) (x : Fin n → Bool) :
    flipBit n (flipBit n x i) i = x := by
  funext j
  unfold flipBit
  split_ifs with h
  · simp
  · rfl

private def flipEquiv (n : ℕ) (i : Fin n) : (Fin n → Bool) ≃ (Fin n → Bool) :=
  { toFun := fun x => flipBit n x i
    invFun := fun x => flipBit n x i
    left_inv := flipBit_invol n i
    right_inv := flipBit_invol n i }

private lemma chi_sq (n : ℕ) (S : Finset (Fin n)) (x : Fin n → Bool) :
    chi n S x * chi n S x = 1 := by
  unfold chi
  rw [← Finset.prod_mul_distrib]
  exact Finset.prod_eq_one (fun i _ => boolSign_sq (x i))

private lemma chi_flipBit (n : ℕ) (S : Finset (Fin n)) (x : Fin n → Bool) (i : Fin n) :
    chi n S (flipBit n x i) = if i ∈ S then -chi n S x else chi n S x := by
  unfold chi
  split_ifs with hi
  · rw [← Finset.mul_prod_erase S _ hi, ← Finset.mul_prod_erase S _ hi]
    have hself : boolSign (flipBit n x i i) = -boolSign (x i) := by
      simp [flipBit, boolSign_not]
    have hrest : Finset.prod (S.erase i) (fun j => boolSign (flipBit n x i j)) =
        Finset.prod (S.erase i) (fun j => boolSign (x j)) := by
      apply Finset.prod_congr rfl
      intro j hj
      have hne : j ≠ i := (Finset.mem_erase.mp hj).1
      simp [flipBit, hne]
    rw [hself, hrest, neg_mul]
  · apply Finset.prod_congr rfl
    intro j hj
    have hne : j ≠ i := fun h => hi (h ▸ hj)
    simp [flipBit, hne]

private lemma chi_toggle (n : ℕ) (S : Finset (Fin n)) (x : Fin n → Bool) (i : Fin n) :
    chi n (symmDiff S {i}) x = boolSign (x i) * chi n S x := by
  unfold chi
  by_cases hi : i ∈ S
  · have hsd : symmDiff S {i} = S.erase i := by
      ext j
      simp only [Finset.mem_symmDiff, Finset.mem_singleton, Finset.mem_erase]
      constructor
      · rintro (⟨hjS, hji⟩ | ⟨rfl, hnot⟩)
        · exact ⟨hji, hjS⟩
        · exact absurd hi hnot
      · rintro ⟨hji, hjS⟩
        exact Or.inl ⟨hjS, hji⟩
    rw [hsd, ← Finset.mul_prod_erase S _ hi, ← mul_assoc, boolSign_sq, one_mul]
  · have hsd : symmDiff S {i} = insert i S := by
      ext j
      simp only [Finset.mem_symmDiff, Finset.mem_singleton, Finset.mem_insert]
      constructor
      · rintro (⟨hjS, _⟩ | ⟨rfl, _⟩)
        · exact Or.inr hjS
        · exact Or.inl rfl
      · rintro (rfl | hjS)
        · exact Or.inr ⟨rfl, hi⟩
        · exact Or.inl ⟨hjS, fun h => hi (h ▸ hjS)⟩
    rw [hsd, Finset.prod_insert hi]

private lemma sum_eq_zero_of_neg_equiv {α : Type*} [Fintype α] (e : α ≃ α) (g : α → ℝ)
    (hneg : ∀ a : α, g (e a) = -g a) :
    Finset.sum Finset.univ g = 0 := by
  have h1 : Finset.sum Finset.univ g = Finset.sum Finset.univ (fun a => g (e a)) :=
    (Fintype.sum_equiv e _ _ (fun _ => rfl)).symm
  have h2 : Finset.sum Finset.univ (fun a => g (e a)) = -Finset.sum Finset.univ g := by
    simp_rw [hneg, Finset.sum_neg_distrib]
  linarith

private lemma sum_chi_mul_x (n : ℕ) (S T : Finset (Fin n)) :
    Finset.sum Finset.univ (fun x : Fin n → Bool => chi n S x * chi n T x) =
      if S = T then (2 : ℝ) ^ n else 0 := by
  split_ifs with hST
  · subst hST
    simp_rw [chi_sq]
    simp [Fintype.card_pi]
  · have hne : (symmDiff S T).Nonempty := by
      rw [Finset.nonempty_iff_ne_empty]
      intro h
      exact hST (symmDiff_eq_bot.mp h)
    rcases hne with ⟨i, hi⟩
    apply sum_eq_zero_of_neg_equiv (flipEquiv n i)
    intro x
    dsimp [flipEquiv]
    rw [chi_flipBit, chi_flipBit]
    rcases Finset.mem_symmDiff.mp hi with ⟨hiS, hiT⟩ | ⟨hiT, hiS⟩
    · simp [hiS, hiT]
    · simp [hiS, hiT]

private def toggleEquiv (n : ℕ) (i : Fin n) : Finset (Fin n) ≃ Finset (Fin n) :=
  { toFun := fun S => symmDiff S {i}
    invFun := fun S => symmDiff S {i}
    left_inv := fun S => by simp [symmDiff_symmDiff_cancel_right]
    right_inv := fun S => by simp [symmDiff_symmDiff_cancel_right] }

private lemma sum_chi_mul_S (n : ℕ) (x y : Fin n → Bool) :
    Finset.sum Finset.univ (fun S : Finset (Fin n) => chi n S x * chi n S y) =
      if x = y then (2 : ℝ) ^ n else 0 := by
  split_ifs with hxy
  · subst hxy
    simp_rw [chi_sq]
    simp
  · have hex : ∃ i : Fin n, x i ≠ y i := by
      by_contra hall
      push Not at hall
      exact hxy (funext hall)
    rcases hex with ⟨i, hi⟩
    apply sum_eq_zero_of_neg_equiv (toggleEquiv n i)
    intro S
    dsimp [toggleEquiv]
    rw [chi_toggle, chi_toggle]
    have hm := boolSign_mul_ne hi
    calc (boolSign (x i) * chi n S x) * (boolSign (y i) * chi n S y)
        = (boolSign (x i) * boolSign (y i)) * (chi n S x * chi n S y) := by ring
      _ = -(chi n S x * chi n S y) := by rw [hm]; ring

private lemma parseval_real (n : ℕ) (g : (Fin n → Bool) → ℝ) :
    Finset.sum Finset.univ (fun S : Finset (Fin n) => (walshFourierCoeff n g S) ^ 2) =
      boolExpect n (fun x => (g x) ^ 2) := by
  have h2pos : ((2 : ℝ) ^ n) ≠ 0 := by positivity
  unfold walshFourierCoeff boolExpect
  have hexpand :
      Finset.sum Finset.univ
        (fun S : Finset (Fin n) =>
          (Finset.sum Finset.univ (fun x => g x * chi n S x) / (2 : ℝ) ^ n) ^ 2) =
      (Finset.sum Finset.univ (fun x : Fin n → Bool =>
        Finset.sum Finset.univ (fun y : Fin n → Bool =>
          g x * g y * Finset.sum Finset.univ
            (fun S : Finset (Fin n) => chi n S x * chi n S y)))) / ((2 : ℝ) ^ n) ^ 2 := by
    simp_rw [div_pow, ← Finset.sum_div]
    congr 1
    calc Finset.sum Finset.univ (fun S : Finset (Fin n) =>
            (Finset.sum Finset.univ (fun x => g x * chi n S x)) ^ 2)
        = Finset.sum Finset.univ (fun S : Finset (Fin n) =>
            Finset.sum Finset.univ (fun x : Fin n → Bool =>
              Finset.sum Finset.univ (fun y : Fin n → Bool =>
                g x * g y * (chi n S x * chi n S y)))) := by
          apply Finset.sum_congr rfl
          intro S _
          rw [sq, Finset.sum_mul_sum]
          apply Finset.sum_congr rfl
          intro x _
          apply Finset.sum_congr rfl
          intro y _
          ring
      _ = Finset.sum Finset.univ (fun x : Fin n → Bool =>
            Finset.sum Finset.univ (fun S : Finset (Fin n) =>
              Finset.sum Finset.univ (fun y : Fin n → Bool =>
                g x * g y * (chi n S x * chi n S y)))) := Finset.sum_comm
      _ = Finset.sum Finset.univ (fun x : Fin n → Bool =>
            Finset.sum Finset.univ (fun y : Fin n → Bool =>
              Finset.sum Finset.univ (fun S : Finset (Fin n) =>
                g x * g y * (chi n S x * chi n S y)))) := by
          apply Finset.sum_congr rfl
          intro x _
          exact Finset.sum_comm
      _ = _ := by
          apply Finset.sum_congr rfl
          intro x _
          apply Finset.sum_congr rfl
          intro y _
          rw [← Finset.mul_sum]
  rw [hexpand]
  simp_rw [sum_chi_mul_S]
  have hinner : ∀ x : Fin n → Bool,
      Finset.sum Finset.univ (fun y : Fin n → Bool =>
        g x * g y * if x = y then (2 : ℝ) ^ n else 0) = (g x) ^ 2 * (2 : ℝ) ^ n := by
    intro x
    have hrewrite : ∀ y : Fin n → Bool,
        g x * g y * (if x = y then (2 : ℝ) ^ n else 0) =
        if y = x then (g x) ^ 2 * (2 : ℝ) ^ n else 0 := by
      intro y
      split_ifs with h1 h2 h2
      · subst h1; ring
      · exact absurd h1.symm h2
      · exact absurd h2.symm h1
      · ring
    simp_rw [hrewrite]
    simp
  simp_rw [hinner, ← Finset.sum_mul]
  field_simp [h2pos]

private lemma parseval_boolSign (n : ℕ) (f : (Fin n → Bool) → Bool) :
    Finset.sum Finset.univ
      (fun S : Finset (Fin n) => (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2) = 1 := by
  rw [parseval_real]
  unfold boolExpect
  simp_rw [boolSign_sq']
  have h2pos : ((2 : ℝ) ^ n) ≠ 0 := by positivity
  simp [Fintype.card_pi, h2pos]

private lemma fourier_coeff_flipBit (n : ℕ) (g : (Fin n → Bool) → ℝ)
    (i : Fin n) (S : Finset (Fin n)) :
    walshFourierCoeff n (fun x => g (flipBit n x i)) S =
      if i ∈ S then -walshFourierCoeff n g S else walshFourierCoeff n g S := by
  unfold walshFourierCoeff boolExpect
  have hre :
      Finset.sum Finset.univ (fun x : Fin n → Bool => g (flipBit n x i) * chi n S x) =
      Finset.sum Finset.univ (fun x : Fin n → Bool => g x * chi n S (flipBit n x i)) := by
    refine Fintype.sum_equiv (flipEquiv n i) _ _ (fun x => ?_)
    dsimp [flipEquiv]
    rw [flipBit_invol]
  rw [hre]
  split_ifs with hi
  · simp_rw [chi_flipBit, if_pos hi, mul_neg, Finset.sum_neg_distrib, neg_div]
  · simp_rw [chi_flipBit, if_neg hi]

private lemma coordInfluence_fourier (n : ℕ) (f : (Fin n → Bool) → Bool) (i : Fin n) :
    coordInfluence n f i =
      Finset.sum (Finset.univ.filter (fun S : Finset (Fin n) => i ∈ S))
        (fun S => (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2) := by
  let g : (Fin n → Bool) → ℝ := fun x => boolSign (f x)
  let h : (Fin n → Bool) → ℝ := fun x => g x - g (flipBit n x i)
  have hsq : ∀ x : Fin n → Bool,
      (h x) ^ 2 = 4 * (if f x ≠ f (flipBit n x i) then (1 : ℝ) else 0) := by
    intro x
    dsimp [h, g]
    cases hfx : f x <;> cases hfy : f (flipBit n x i) <;> simp [boolSign] <;> norm_num
  have hexp : boolExpect n (fun x => (h x) ^ 2) = 4 * coordInfluence n f i := by
    unfold coordInfluence boolExpect
    simp_rw [hsq, ← Finset.mul_sum, mul_div_assoc]
  have hcoeff : ∀ S : Finset (Fin n),
      walshFourierCoeff n h S =
        if i ∈ S then 2 * walshFourierCoeff n g S else 0 := by
    intro S
    have hlin : walshFourierCoeff n h S =
        walshFourierCoeff n g S - walshFourierCoeff n (fun x => g (flipBit n x i)) S := by
      unfold walshFourierCoeff boolExpect
      dsimp [h]
      simp_rw [sub_mul, Finset.sum_sub_distrib, sub_div]
    rw [hlin, fourier_coeff_flipBit]
    split_ifs <;> ring
  have hP := parseval_real n h
  rw [hexp] at hP
  have hrhs :
      Finset.sum Finset.univ (fun S : Finset (Fin n) => (walshFourierCoeff n h S) ^ 2) =
      4 * Finset.sum (Finset.univ.filter (fun S : Finset (Fin n) => i ∈ S))
        (fun S => (walshFourierCoeff n g S) ^ 2) := by
    simp_rw [hcoeff]
    rw [Finset.mul_sum, Finset.sum_filter]
    apply Finset.sum_congr rfl
    intro S _
    split_ifs <;> ring
  linarith

private lemma totalInfluence_fourier (n : ℕ) (f : (Fin n → Bool) → Bool) :
    totalInfluence n f =
      Finset.sum Finset.univ
        (fun S : Finset (Fin n) =>
          (S.card : ℝ) * (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2) := by
  unfold totalInfluence
  simp_rw [coordInfluence_fourier, Finset.sum_filter]
  rw [Finset.sum_comm]
  apply Finset.sum_congr rfl
  intro S _
  rw [← Finset.sum_filter]
  have hfilt : Finset.univ.filter (fun i : Fin n => i ∈ S) = S := by
    ext i; simp
  rw [hfilt, Finset.sum_const, nsmul_eq_mul]

private lemma totalInfluence_nonneg (n : ℕ) (f : (Fin n → Bool) → Bool) :
    0 ≤ totalInfluence n f := by
  rw [totalInfluence_fourier]
  exact Finset.sum_nonneg (fun S _ => by positivity)

private lemma poincare_boolSign (n : ℕ) (f : (Fin n → Bool) → Bool) :
    1 - (walshFourierCoeff n (fun x => boolSign (f x)) ∅) ^ 2 ≤ totalInfluence n f := by
  have hP := parseval_boolSign n f
  rw [totalInfluence_fourier]
  have hsplit :
      Finset.sum Finset.univ
        (fun S : Finset (Fin n) => (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2) =
      (walshFourierCoeff n (fun x => boolSign (f x)) ∅) ^ 2 +
      Finset.sum (Finset.univ.erase ∅)
        (fun S : Finset (Fin n) => (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2) :=
    (Finset.add_sum_erase Finset.univ
      (fun S : Finset (Fin n) => (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2)
      (Finset.mem_univ ∅)).symm
  have hrest :
      Finset.sum (Finset.univ.erase ∅)
        (fun S : Finset (Fin n) => (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2) ≤
      Finset.sum (Finset.univ.erase ∅)
        (fun S : Finset (Fin n) =>
          (S.card : ℝ) * (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2) := by
    apply Finset.sum_le_sum
    intro S hS
    have hne : S ≠ ∅ := (Finset.mem_erase.mp hS).1
    have hcard : (1 : ℝ) ≤ (S.card : ℝ) := by
      have : 1 ≤ S.card := Finset.one_le_card.mpr (Finset.nonempty_iff_ne_empty.mpr hne)
      exact_mod_cast this
    have hsq : 0 ≤ (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2 := sq_nonneg _
    nlinarith
  have hfull :
      Finset.sum (Finset.univ.erase ∅)
        (fun S : Finset (Fin n) =>
          (S.card : ℝ) * (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2) =
      Finset.sum Finset.univ
        (fun S : Finset (Fin n) =>
          (S.card : ℝ) * (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2) := by
    rw [← Finset.add_sum_erase _ _ (Finset.mem_univ ∅)]
    simp
  linarith

-- ============================================================================
-- 2. Width-`w` DNF Total Influence Bound (`I(f) ≤ 2 w`)
-- ============================================================================

private def litVars {n : ℕ} : List (AC0Formula n) → Finset (Fin n)
  | [] => ∅
  | .lit i _ :: ls => insert i (litVars ls)
  | _ :: ls => litVars ls

private lemma litVars_card_le {n : ℕ} (ls : List (AC0Formula n)) :
    (litVars ls).card ≤ ls.length := by
  induction ls with
  | nil => simp [litVars]
  | cons l ls ih =>
    cases l with
    | const _ => simp [litVars]; omega
    | lit i neg =>
      simp only [litVars, List.length_cons]
      have h := Finset.card_insert_le i (litVars ls)
      omega
    | andList _ => simp [litVars]; omega
    | orList _ => simp [litVars]; omega

private lemma evalAC0And_flipBit_of_not_mem {n : ℕ} (ls : List (AC0Formula n))
    (hlits : ∀ l ∈ ls, IsAC0Literal l) (x : Fin n → Bool) (i : Fin n) (hi : i ∉ litVars ls) :
    evalAC0And (flipBit n x i) ls = evalAC0And x ls := by
  induction ls with
  | nil => rfl
  | cons l ls ih =>
    have hl : IsAC0Literal l := hlits l (List.mem_cons_self ..)
    have hls : ∀ l' ∈ ls, IsAC0Literal l' := fun l' h' => hlits l' (List.mem_cons_of_mem l h')
    cases l with
    | const _ => exact False.elim hl
    | andList _ => exact False.elim hl
    | orList _ => exact False.elim hl
    | lit j neg =>
      simp only [litVars, Finset.mem_insert, not_or] at hi
      have hji : j ≠ i := Ne.symm hi.1
      simp only [evalAC0And, evalAC0, flipBit, hji, ↓reduceIte]
      rw [ih hls hi.2]

private lemma evalAC0Or_map_andList_eq_true {n : ℕ} (terms : List (List (AC0Formula n)))
    (x : Fin n → Bool) :
    evalAC0Or x (terms.map AC0Formula.andList) = true ↔
      ∃ t ∈ terms, evalAC0And x t = true := by
  induction terms with
  | nil => simp [evalAC0Or]
  | cons t ts ih =>
    simp only [List.map_cons, evalAC0Or, evalAC0, Bool.or_eq_true, List.mem_cons]
    constructor
    · rintro (ht | hts)
      · exact ⟨t, Or.inl rfl, ht⟩
      · rcases ih.mp hts with ⟨t', ht', hev⟩
        exact ⟨t', Or.inr ht', hev⟩
    · rintro ⟨t', rfl | ht', hev⟩
      · exact Or.inl hev
      · exact Or.inr (ih.mpr ⟨t', ht', hev⟩)

/-- Every width-`w` DNF has total influence `I(f) ≤ 2 w`. -/
theorem totalInfluence_widthWDNF_le {n w : ℕ} {f : (Fin n → Bool) → Bool}
    (hdnf : IsWidthWDNF w f) :
    totalInfluence n f ≤ 2 * (w : ℝ) := by
  rcases hdnf with ⟨terms, hterms, heval⟩
  have hsens : ∀ x : Fin n → Bool, f x = true →
      (Finset.univ.filter (fun i : Fin n => f x ≠ f (flipBit n x i))).card ≤ w := by
    intro x hfx
    rw [heval x] at hfx
    simp only [evalAC0] at hfx
    rcases (evalAC0Or_map_andList_eq_true terms x).mp hfx with ⟨t, ht_mem, ht_true⟩
    rcases hterms t ht_mem with ⟨ht_len, ht_lits⟩
    have hsub : Finset.univ.filter (fun i : Fin n => f x ≠ f (flipBit n x i)) ⊆ litVars t := by
      intro i hi
      by_contra hni
      have hne : f x ≠ f (flipBit n x i) := (Finset.mem_filter.mp hi).2
      have hflip : f (flipBit n x i) = true := by
        rw [heval (flipBit n x i)]
        simp only [evalAC0]
        apply (evalAC0Or_map_andList_eq_true terms (flipBit n x i)).mpr
        refine ⟨t, ht_mem, ?_⟩
        rw [evalAC0And_flipBit_of_not_mem t ht_lits x i hni, ht_true]
      have hfx' : f x = true := by
        rw [heval x]; simp only [evalAC0]
        exact (evalAC0Or_map_andList_eq_true terms x).mpr ⟨t, ht_mem, ht_true⟩
      exact hne (hfx'.trans hflip.symm)
    exact le_trans (Finset.card_le_card hsub) (le_trans (litVars_card_le t) ht_len)
  have hpair : ∀ i : Fin n,
      Finset.sum Finset.univ (fun x : Fin n → Bool => if f x ≠ f (flipBit n x i) then (1 : ℝ) else 0) =
      2 * Finset.sum Finset.univ
        (fun x : Fin n → Bool => if f x = true ∧ f x ≠ f (flipBit n x i) then (1 : ℝ) else 0) := by
    intro i
    have hsplit : ∀ x : Fin n → Bool,
        (if f x ≠ f (flipBit n x i) then (1 : ℝ) else 0) =
        (if f x = true ∧ f x ≠ f (flipBit n x i) then (1 : ℝ) else 0) +
        (if f x = false ∧ f x ≠ f (flipBit n x i) then (1 : ℝ) else 0) := by
      intro x; cases f x <;> simp
    simp_rw [hsplit, Finset.sum_add_distrib]
    have hsymm :
        Finset.sum Finset.univ
          (fun x : Fin n → Bool => if f x = false ∧ f x ≠ f (flipBit n x i) then (1 : ℝ) else 0) =
        Finset.sum Finset.univ
          (fun x : Fin n → Bool => if f x = true ∧ f x ≠ f (flipBit n x i) then (1 : ℝ) else 0) := by
      refine Fintype.sum_equiv (flipEquiv n i) _ _ (fun x => ?_)
      dsimp [flipEquiv]
      rw [flipBit_invol]
      cases f x <;> cases f (flipBit n x i) <;> simp
    rw [hsymm]; ring
  unfold totalInfluence coordInfluence boolExpect
  simp_rw [hpair, ← Finset.sum_div, ← Finset.mul_sum]
  rw [Finset.sum_comm]
  have hinner_le :
      Finset.sum Finset.univ (fun x : Fin n → Bool =>
        Finset.sum Finset.univ (fun i : Fin n =>
          if f x = true ∧ f x ≠ f (flipBit n x i) then (1 : ℝ) else 0)) ≤
      (2 : ℝ) ^ n * (w : ℝ) := by
    have hpt : ∀ x : Fin n → Bool,
        Finset.sum Finset.univ (fun i : Fin n =>
          if f x = true ∧ f x ≠ f (flipBit n x i) then (1 : ℝ) else 0) ≤ (w : ℝ) := by
      intro x
      by_cases hfx : f x = true
      · have hcard :
            Finset.sum Finset.univ (fun i : Fin n =>
              if f x = true ∧ f x ≠ f (flipBit n x i) then (1 : ℝ) else 0) =
            ((Finset.univ.filter (fun i : Fin n => f x ≠ f (flipBit n x i))).card : ℝ) := by
          simp [hfx, Finset.sum_boole]
        rw [hcard]
        exact_mod_cast hsens x hfx
      · have hzero :
            Finset.sum Finset.univ (fun i : Fin n =>
              if f x = true ∧ f x ≠ f (flipBit n x i) then (1 : ℝ) else 0) = 0 := by
          apply Finset.sum_eq_zero; intro i _; simp [hfx]
        rw [hzero]; positivity
    calc Finset.sum Finset.univ (fun x : Fin n → Bool =>
            Finset.sum Finset.univ (fun i : Fin n =>
              if f x = true ∧ f x ≠ f (flipBit n x i) then (1 : ℝ) else 0))
        ≤ Finset.sum Finset.univ (fun _ : Fin n → Bool => (w : ℝ)) :=
          Finset.sum_le_sum (fun x _ => hpt x)
      _ = (2 : ℝ) ^ n * (w : ℝ) := by simp [Fintype.card_pi]
  have h2pos : (0 : ℝ) < (2 : ℝ) ^ n := by positivity
  rw [div_le_iff₀ h2pos]
  nlinarith

-- ============================================================================
-- 3. FEI → Concentration, Concentration → FMEI, Concentration → Mansour, FEI → FMEI
-- ============================================================================

private lemma fourier_sq_le_one (n : ℕ) (f : (Fin n → Bool) → Bool) (S : Finset (Fin n)) :
    (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2 ≤ 1 := by
  have hP := parseval_boolSign n f
  have hle : (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2 ≤
      Finset.sum Finset.univ
        (fun T : Finset (Fin n) => (walshFourierCoeff n (fun x => boolSign (f x)) T) ^ 2) :=
    Finset.single_le_sum (fun T _ => sq_nonneg _) (Finset.mem_univ S)
  linarith

private lemma maxFourierSq_pos (n : ℕ) (f : (Fin n → Bool) → Bool) :
    0 < maxFourierSq n f := by
  have hP := parseval_boolSign n f
  have hle :
      Finset.sum Finset.univ
        (fun S : Finset (Fin n) => (walshFourierCoeff n (fun x => boolSign (f x)) S) ^ 2) ≤
      Finset.sum Finset.univ (fun _ : Finset (Fin n) => maxFourierSq n f) :=
    Finset.sum_le_sum (fun S _ => Finset.le_sup'
      (fun T : Finset (Fin n) => (walshFourierCoeff n (fun x => boolSign (f x)) T) ^ 2)
      (Finset.mem_univ S))
  rw [hP] at hle
  simp only [Finset.sum_const, Finset.card_univ, Fintype.card_finset, Fintype.card_fin,
    nsmul_eq_mul] at hle
  have h2pos : (0 : ℝ) < ((2 ^ n : ℕ) : ℝ) := by positivity
  nlinarith

/-- FEI Conjecture implies Fourier Concentration via Markov's inequality on `-log(f̂(S)²)`. -/
theorem fei_implies_concentration : BoolFourierFEI → BoolFourierConcentration := by
  rintro ⟨C, hC_pos, hFEI⟩
  refine ⟨C, hC_pos, fun n f ε hε => ?_⟩
  let g : (Fin n → Bool) → ℝ := fun x => boolSign (f x)
  let I := totalInfluence n f
  let thresh := Real.exp (-(C * I / ε))
  let F : Finset (Finset (Fin n)) :=
    Finset.univ.filter (fun S => thresh ≤ (walshFourierCoeff n g S) ^ 2)
  refine ⟨F, ?_, ?_⟩
  · have hthresh_pos : 0 < thresh := Real.exp_pos _
    have hsumF : (F.card : ℝ) * thresh ≤
        Finset.sum F (fun S => (walshFourierCoeff n g S) ^ 2) := by
      calc (F.card : ℝ) * thresh = Finset.sum F (fun _ => thresh) := by
              rw [Finset.sum_const, nsmul_eq_mul]
        _ ≤ Finset.sum F (fun S => (walshFourierCoeff n g S) ^ 2) :=
              Finset.sum_le_sum (fun S hS => (Finset.mem_filter.mp hS).2)
    have hle1 : Finset.sum F (fun S => (walshFourierCoeff n g S) ^ 2) ≤ 1 := by
      rw [← parseval_boolSign n f]
      exact Finset.sum_le_sum_of_subset_of_nonneg (Finset.subset_univ F) (fun _ _ _ => sq_nonneg _)
    have hexp_inv : thresh * Real.exp (C * I / ε) = 1 := by
      dsimp [thresh]
      rw [← Real.exp_add, neg_add_cancel, Real.exp_zero]
    have hcard_le : (F.card : ℝ) * thresh ≤ 1 := le_trans hsumF hle1
    have hmul := mul_le_mul_of_nonneg_right hcard_le (le_of_lt (Real.exp_pos (C * I / ε)))
    rw [mul_assoc, hexp_inv, mul_one, one_mul] at hmul
    exact hmul
  · have hI_nonneg : 0 ≤ I := totalInfluence_nonneg n f
    rcases eq_or_lt_of_le hI_nonneg with hI0 | hIpos
    · have hpoin := poincare_boolSign n f
      have h0sq : (walshFourierCoeff n g ∅) ^ 2 = 1 := by
        have hle1 := fourier_sq_le_one n f ∅
        have : 1 - (walshFourierCoeff n g ∅) ^ 2 ≤ 0 := by simpa [I, ← hI0] using hpoin
        linarith
      have hmem : ∅ ∈ F := by
        refine Finset.mem_filter.mpr ⟨Finset.mem_univ ∅, ?_⟩
        dsimp [thresh]
        rw [← hI0, mul_zero, zero_div, neg_zero, Real.exp_zero, h0sq]
      have hge1 : 1 ≤ Finset.sum F (fun S => (walshFourierCoeff n g S) ^ 2) := by
        calc (1 : ℝ) = (walshFourierCoeff n g ∅) ^ 2 := h0sq.symm
          _ ≤ Finset.sum F (fun S => (walshFourierCoeff n g S) ^ 2) :=
                Finset.single_le_sum (fun _ _ => sq_nonneg _) hmem
      linarith
    · let G : Finset (Finset (Fin n)) :=
        Finset.univ.filter (fun S => ¬ (thresh ≤ (walshFourierCoeff n g S) ^ 2))
      have hpart :
          Finset.sum F (fun S => (walshFourierCoeff n g S) ^ 2) +
          Finset.sum G (fun S => (walshFourierCoeff n g S) ^ 2) = 1 := by
        rw [← parseval_boolSign n f]
        exact Finset.sum_filter_add_sum_filter_not Finset.univ
          (fun S => thresh ≤ (walshFourierCoeff n g S) ^ 2)
          (fun S => (walshFourierCoeff n g S) ^ 2)
      have hmarkov :
          (C * I / ε) * Finset.sum G (fun S => (walshFourierCoeff n g S) ^ 2) ≤
          Finset.sum G (fun S => Real.negMulLog ((walshFourierCoeff n g S) ^ 2)) := by
        rw [Finset.mul_sum]
        apply Finset.sum_le_sum
        intro S hS
        set wS := (walshFourierCoeff n g S) ^ 2
        have hw_nonneg : 0 ≤ wS := sq_nonneg _
        rcases eq_or_lt_of_le hw_nonneg with hw0 | hwpos
        · simp [← hw0]
        · have hw_lt : wS < thresh := not_le.mp (Finset.mem_filter.mp hS).2
          have hlog : Real.log wS < -(C * I / ε) := by
            have := Real.log_lt_log hwpos hw_lt
            simpa [thresh, Real.log_exp] using this
          unfold Real.negMulLog
          nlinarith
      have hG_le_H :
          Finset.sum G (fun S => Real.negMulLog ((walshFourierCoeff n g S) ^ 2)) ≤
            fourierEntropy n f := by
        unfold fourierEntropy
        apply Finset.sum_le_sum_of_subset_of_nonneg (Finset.subset_univ G)
        intro S _ _
        exact Real.negMulLog_nonneg (sq_nonneg _) (fourier_sq_le_one n f S)
      have hH_le : fourierEntropy n f ≤ C * I := hFEI n f
      have hcomb : (C * I / ε) * Finset.sum G (fun S => (walshFourierCoeff n g S) ^ 2) ≤ C * I :=
        le_trans hmarkov (le_trans hG_le_H hH_le)
      have hCI_pos : 0 < C * I := mul_pos hC_pos hIpos
      have hG_le_eps : Finset.sum G (fun S => (walshFourierCoeff n g S) ^ 2) ≤ ε := by
        have h1 : (C * I) * (Finset.sum G (fun S => (walshFourierCoeff n g S) ^ 2) / ε) ≤ C * I * 1 := by
          linarith [show (C * I / ε) * Finset.sum G (fun S => (walshFourierCoeff n g S) ^ 2) =
              (C * I) * (Finset.sum G (fun S => (walshFourierCoeff n g S) ^ 2) / ε) by ring]
        have h2 : Finset.sum G (fun S => (walshFourierCoeff n g S) ^ 2) / ε ≤ 1 :=
          le_of_mul_le_mul_left h1 hCI_pos
        exact (div_le_one hε).mp h2
      linarith

/-- Fourier Concentration implies FMEI (handling `I(f) ≤ 1/2` via Discrete Poincaré). -/
theorem concentration_implies_fmei : BoolFourierConcentration → BoolFourierFMEI := by
  rintro ⟨C, hC_pos, hConc⟩
  let C' : ℝ := max 2 (2 * Real.log 2 + 2 * C)
  have hC'_pos : 0 < C' := lt_of_lt_of_le (by norm_num) (le_max_left _ _)
  refine ⟨C', hC'_pos, fun n f => ?_⟩
  let g : (Fin n → Bool) → ℝ := fun x => boolSign (f x)
  let I := totalInfluence n f
  have hI_nonneg : 0 ≤ I := totalInfluence_nonneg n f
  by_cases hsmall : I ≤ (1 : ℝ) / 2
  · have hpoin : 1 - (walshFourierCoeff n g ∅) ^ 2 ≤ I := poincare_boolSign n f
    have h0_ge : 1 - I ≤ (walshFourierCoeff n g ∅) ^ 2 := by linarith
    have hmax_ge : 1 - I ≤ maxFourierSq n f :=
      le_trans h0_ge (Finset.le_sup'
        (fun S : Finset (Fin n) => (walshFourierCoeff n g S) ^ 2) (Finset.mem_univ ∅))
    have h1mI_pos : 0 < 1 - I := by linarith
    have hexp_bound : 1 / (1 - I) ≤ Real.exp (2 * I) := by
      have h1 : 1 / (1 - I) = 1 + I / (1 - I) := by
        field_simp [ne_of_gt h1mI_pos]; ring
      have h2 : 1 + I / (1 - I) ≤ Real.exp (I / (1 - I)) := by
        linarith [Real.add_one_le_exp (I / (1 - I))]
      have h3 : I / (1 - I) ≤ 2 * I := by
        rw [div_le_iff₀ h1mI_pos]
        nlinarith
      exact le_trans (h1 ▸ h2) (Real.exp_le_exp.mpr h3)
    have hlog_le : -Real.log (1 - I) ≤ 2 * I := by
      have h := Real.log_le_log (by positivity) hexp_bound
      rw [Real.log_div one_ne_zero (ne_of_gt h1mI_pos), Real.log_one, zero_sub, Real.log_exp] at h
      exact h
    have hH_le : fourierMinEntropy n f ≤ -Real.log (1 - I) := by
      unfold fourierMinEntropy
      exact neg_le_neg (Real.log_le_log h1mI_pos hmax_ge)
    have hC'2 : 2 ≤ C' := le_max_left _ _
    nlinarith
  · push Not at hsmall
    rcases hConc n f (1 / 2) (by norm_num) with ⟨F, hFcard, hFsum⟩
    have hFsum_le : Finset.sum F (fun S => (walshFourierCoeff n g S) ^ 2) ≤
        (F.card : ℝ) * maxFourierSq n f := by
      calc Finset.sum F (fun S => (walshFourierCoeff n g S) ^ 2)
          ≤ Finset.sum F (fun _ => maxFourierSq n f) :=
            Finset.sum_le_sum (fun S _ => Finset.le_sup'
              (fun T : Finset (Fin n) => (walshFourierCoeff n g T) ^ 2) (Finset.mem_univ S))
        _ = (F.card : ℝ) * maxFourierSq n f := by rw [Finset.sum_const, nsmul_eq_mul]
    have hMpos : 0 < maxFourierSq n f := maxFourierSq_pos n f
    have hprod_ge : (1 : ℝ) / 2 ≤ Real.exp (2 * C * I) * maxFourierSq n f := by
      have h1 : (1 : ℝ) / 2 ≤ (F.card : ℝ) * maxFourierSq n f := by linarith
      have h2 : C * I / (1 / 2 : ℝ) = 2 * C * I := by ring
      rw [h2] at hFcard
      exact le_trans h1 (mul_le_mul_of_nonneg_right hFcard (le_of_lt hMpos))
    have hM_ge : (1 / 2 : ℝ) * Real.exp (-(2 * C * I)) ≤ maxFourierSq n f := by
      have hmul := mul_le_mul_of_nonneg_left hprod_ge (le_of_lt (Real.exp_pos (-(2 * C * I))))
      have hcancel : Real.exp (-(2 * C * I)) * Real.exp (2 * C * I) = 1 := by
        rw [← Real.exp_add, neg_add_cancel, Real.exp_zero]
      linarith [show Real.exp (-(2 * C * I)) * (Real.exp (2 * C * I) * maxFourierSq n f) =
          maxFourierSq n f by rw [← mul_assoc, hcancel, one_mul],
        show Real.exp (-(2 * C * I)) * ((1 : ℝ) / 2) = (1 / 2 : ℝ) * Real.exp (-(2 * C * I)) by ring]
    have hlog := Real.log_le_log (by positivity) hM_ge
    rw [Real.log_mul (by norm_num) (ne_of_gt (Real.exp_pos _)), Real.log_exp,
      Real.log_div one_ne_zero (by norm_num), Real.log_one, zero_sub] at hlog
    have hH_le : fourierMinEntropy n f ≤ Real.log 2 + 2 * C * I := by
      unfold fourierMinEntropy
      linarith
    have hlog2_pos : 0 ≤ Real.log 2 := Real.log_nonneg (by norm_num)
    have hC'_ge : 2 * Real.log 2 + 2 * C ≤ C' := le_max_right _ _
    nlinarith

/-- Fourier Concentration implies Mansour's width-`w` DNF Fourier concentration conjecture via
    `totalInfluence_widthWDNF_le`. -/
theorem concentration_implies_mansour : BoolFourierConcentration → BoolFourierMansour := by
  rintro ⟨C, hC_pos, hConc⟩
  refine ⟨2 * C, by linarith, fun n w f ε hdnf hε => ?_⟩
  rcases hConc n f ε hε with ⟨F, hFcard, hFsum⟩
  refine ⟨F, ?_, hFsum⟩
  have hI_le : totalInfluence n f ≤ 2 * (w : ℝ) := totalInfluence_widthWDNF_le hdnf
  have hexp_le : C * totalInfluence n f / ε ≤ (2 * C) * (w : ℝ) / ε := by
    rw [div_le_div_iff_of_pos_right hε]
    nlinarith
  exact le_trans hFcard (Real.exp_le_exp.mpr hexp_le)

/-- Direct proof that FEI implies FMEI (since `H_∞(f) ≤ H(f)` for every Boolean function). -/
theorem fei_implies_fmei : BoolFourierFEI → BoolFourierFMEI := by
  rintro ⟨C, hC_pos, hFEI⟩
  refine ⟨C, hC_pos, fun n f => ?_⟩
  let g : (Fin n → Bool) → ℝ := fun x => boolSign (f x)
  have hMpos : 0 < maxFourierSq n f := maxFourierSq_pos n f
  have hle_H : fourierMinEntropy n f ≤ fourierEntropy n f := by
    unfold fourierMinEntropy fourierEntropy
    have hsum :
        -Real.log (maxFourierSq n f) =
        Finset.sum Finset.univ
          (fun S : Finset (Fin n) =>
            (walshFourierCoeff n g S) ^ 2 * (-Real.log (maxFourierSq n f))) := by
      rw [← Finset.sum_mul, parseval_boolSign, one_mul]
    rw [hsum]
    apply Finset.sum_le_sum
    intro S _
    set wS := (walshFourierCoeff n g S) ^ 2
    have hw_nonneg : 0 ≤ wS := sq_nonneg _
    rcases eq_or_lt_of_le hw_nonneg with hw0 | hwpos
    · simp [← hw0]
    · have hw_le : wS ≤ maxFourierSq n f :=
        Finset.le_sup' (fun T : Finset (Fin n) => (walshFourierCoeff n g T) ^ 2) (Finset.mem_univ S)
      have hlog : Real.log wS ≤ Real.log (maxFourierSq n f) := Real.log_le_log hwpos hw_le
      unfold Real.negMulLog
      nlinarith
  exact le_trans hle_H (hFEI n f)

/-- Master conjunction bundling all four Track 9 Boolean Fourier upward reductions. -/
def statementProp : Prop :=
  (BoolFourierFEI → BoolFourierConcentration) ∧
  (BoolFourierConcentration → BoolFourierFMEI) ∧
  (BoolFourierConcentration → BoolFourierMansour) ∧
  (BoolFourierFEI → BoolFourierFMEI)

theorem proof : statementProp :=
  ⟨fei_implies_concentration,
   concentration_implies_fmei,
   concentration_implies_mansour,
   fei_implies_fmei⟩
