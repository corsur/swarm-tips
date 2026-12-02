-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Topology.Sets.Opens
import Mathlib.Order.Heyting.Basic

private inductive IntForm : Type where
  | var : ℕ → IntForm
  | bot : IntForm
  | imp : IntForm → IntForm → IntForm
  | and : IntForm → IntForm → IntForm
  | or : IntForm → IntForm → IntForm

private def substIntForm (σ : ℕ → IntForm) : IntForm → IntForm
  | IntForm.var n => σ n
  | IntForm.bot => IntForm.bot
  | IntForm.imp a b => IntForm.imp (substIntForm σ a) (substIntForm σ b)
  | IntForm.and a b => IntForm.and (substIntForm σ a) (substIntForm σ b)
  | IntForm.or a b => IntForm.or (substIntForm σ a) (substIntForm σ b)

private inductive IntDerives (Ax : Set IntForm) : IntForm → Prop where
  | ax {φ : IntForm} : φ ∈ Ax → IntDerives Ax φ
  | k (a b : IntForm) : IntDerives Ax (IntForm.imp a (IntForm.imp b a))
  | s (a b c : IntForm) :
      IntDerives Ax
        (IntForm.imp (IntForm.imp a (IntForm.imp b c))
          (IntForm.imp (IntForm.imp a b) (IntForm.imp a c)))
  | andIntro (a b : IntForm) :
      IntDerives Ax (IntForm.imp a (IntForm.imp b (IntForm.and a b)))
  | andLeft (a b : IntForm) :
      IntDerives Ax (IntForm.imp (IntForm.and a b) a)
  | andRight (a b : IntForm) :
      IntDerives Ax (IntForm.imp (IntForm.and a b) b)
  | orLeft (a b : IntForm) :
      IntDerives Ax (IntForm.imp a (IntForm.or a b))
  | orRight (a b : IntForm) :
      IntDerives Ax (IntForm.imp b (IntForm.or a b))
  | orElim (a b c : IntForm) :
      IntDerives Ax
        (IntForm.imp (IntForm.imp a c)
          (IntForm.imp (IntForm.imp b c) (IntForm.imp (IntForm.or a b) c)))
  | efq (a : IntForm) : IntDerives Ax (IntForm.imp IntForm.bot a)
  | subst {φ : IntForm} (σ : ℕ → IntForm) :
      IntDerives Ax φ → IntDerives Ax (substIntForm σ φ)
  | mp {a b : IntForm} :
      IntDerives Ax (IntForm.imp a b) → IntDerives Ax a → IntDerives Ax b

private noncomputable def evalOpens {X : Type} [TopologicalSpace X]
    (v : ℕ → TopologicalSpace.Opens X) : IntForm → TopologicalSpace.Opens X
  | IntForm.var n => v n
  | IntForm.bot => ⊥
  | IntForm.imp a b => evalOpens v a ⇨ evalOpens v b
  | IntForm.and a b => evalOpens v a ⊓ evalOpens v b
  | IntForm.or a b => evalOpens v a ⊔ evalOpens v b

private def ValidOnTopSpace (X : Type) [TopologicalSpace X] (φ : IntForm) : Prop :=
  ∀ (v : ℕ → TopologicalSpace.Opens X), evalOpens v φ = ⊤

private lemma evalOpens_subst {X : Type} [TopologicalSpace X]
    (v : ℕ → TopologicalSpace.Opens X) (σ : ℕ → IntForm) (φ : IntForm) :
    evalOpens v (substIntForm σ φ) = evalOpens (fun n => evalOpens v (σ n)) φ := by
  induction φ with
  | var n => rfl
  | bot => rfl
  | imp a b iha ihb => simp [substIntForm, evalOpens, iha, ihb]
  | and a b iha ihb => simp [substIntForm, evalOpens, iha, ihb]
  | or a b iha ihb => simp [substIntForm, evalOpens, iha, ihb]

private lemma himp_top_of_le {α : Type*} [HeytingAlgebra α] {a b : α} (h : a ≤ b) :
    a ⇨ b = ⊤ :=
  top_le_iff.mp (le_himp_iff.mpr (by simpa using h))

/-- Soundness of the 9-axiom IPC Hilbert calculus + uniform substitution + modus ponens
    over EVERY topological space `X`. -/
theorem intDerives_sound (Ax : Set IntForm) (X : Type) [TopologicalSpace X]
    (hAx : ∀ ψ ∈ Ax, ValidOnTopSpace X ψ) :
    ∀ φ, IntDerives Ax φ → ValidOnTopSpace X φ := by
  intro φ hderiv
  induction hderiv with
  | ax hmem => exact hAx _ hmem
  | k a b =>
    intro v
    simp only [evalOpens]
    apply himp_top_of_le
    exact le_himp_iff.mpr inf_le_left
  | s a b c =>
    intro v
    simp only [evalOpens]
    apply himp_top_of_le
    rw [le_himp_iff, le_himp_iff]
    have h1 : (evalOpens v a ⇨ evalOpens v b ⇨ evalOpens v c) ⊓ (evalOpens v a ⇨ evalOpens v b) ⊓ evalOpens v a ≤ evalOpens v b := by
      calc (evalOpens v a ⇨ evalOpens v b ⇨ evalOpens v c) ⊓ (evalOpens v a ⇨ evalOpens v b) ⊓ evalOpens v a
        _ ≤ (evalOpens v a ⇨ evalOpens v b) ⊓ evalOpens v a := inf_le_inf_right _ inf_le_right
        _ ≤ evalOpens v b := himp_inf_le
    have h2 : (evalOpens v a ⇨ evalOpens v b ⇨ evalOpens v c) ⊓ (evalOpens v a ⇨ evalOpens v b) ⊓ evalOpens v a ≤ evalOpens v b ⇨ evalOpens v c := by
      calc (evalOpens v a ⇨ evalOpens v b ⇨ evalOpens v c) ⊓ (evalOpens v a ⇨ evalOpens v b) ⊓ evalOpens v a
        _ ≤ (evalOpens v a ⇨ evalOpens v b ⇨ evalOpens v c) ⊓ evalOpens v a := inf_le_inf_right _ inf_le_left
        _ ≤ evalOpens v b ⇨ evalOpens v c := himp_inf_le
    calc (evalOpens v a ⇨ evalOpens v b ⇨ evalOpens v c) ⊓ (evalOpens v a ⇨ evalOpens v b) ⊓ evalOpens v a
      _ ≤ (evalOpens v b ⇨ evalOpens v c) ⊓ evalOpens v b := le_inf h2 h1
      _ ≤ evalOpens v c := himp_inf_le
  | andIntro a b =>
    intro v
    simp only [evalOpens]
    apply himp_top_of_le
    exact le_himp_iff.mpr le_rfl
  | andLeft a b =>
    intro v
    simp only [evalOpens]
    exact himp_top_of_le inf_le_left
  | andRight a b =>
    intro v
    simp only [evalOpens]
    exact himp_top_of_le inf_le_right
  | orLeft a b =>
    intro v
    simp only [evalOpens]
    exact himp_top_of_le le_sup_left
  | orRight a b =>
    intro v
    simp only [evalOpens]
    exact himp_top_of_le le_sup_right
  | orElim a b c =>
    intro v
    simp only [evalOpens]
    apply himp_top_of_le
    rw [le_himp_iff, le_himp_iff, inf_sup_left]
    apply sup_le
    · calc (evalOpens v a ⇨ evalOpens v c) ⊓ (evalOpens v b ⇨ evalOpens v c) ⊓ evalOpens v a
        _ ≤ (evalOpens v a ⇨ evalOpens v c) ⊓ evalOpens v a := inf_le_inf_right _ inf_le_left
        _ ≤ evalOpens v c := himp_inf_le
    · calc (evalOpens v a ⇨ evalOpens v c) ⊓ (evalOpens v b ⇨ evalOpens v c) ⊓ evalOpens v b
        _ ≤ (evalOpens v b ⇨ evalOpens v c) ⊓ evalOpens v b := inf_le_inf_right _ inf_le_right
        _ ≤ evalOpens v c := himp_inf_le
  | efq a =>
    intro v
    simp only [evalOpens]
    exact himp_top_of_le bot_le
  | subst σ _ ih =>
    intro v
    rw [evalOpens_subst]
    exact ih _
  | mp _ _ ihab iha =>
    intro v
    have h1 := ihab v
    have h2 := iha v
    simp only [evalOpens] at h1
    rw [h2, top_himp] at h1
    exact h1

/-- Two-point Sierpiński topology on `Bool`: open sets are `∅`, `{true}`, and `Set.univ`. -/
@[instance_reducible]
private def sierpinskiTop : TopologicalSpace Bool where
  IsOpen s := s = ∅ ∨ s = {true} ∨ s = Set.univ
  isOpen_univ := Or.inr (Or.inr rfl)
  isOpen_inter s t hs ht := by
    rcases hs with rfl | rfl | rfl <;> rcases ht with rfl | rfl | rfl <;> simp
  isOpen_sUnion S hS := by
    by_cases huniv : Set.univ ∈ S
    · right; right
      ext x
      simp only [Set.mem_sUnion, Set.mem_univ, iff_true]
      exact ⟨Set.univ, huniv, trivial⟩
    · by_cases htrue : ({true} : Set Bool) ∈ S
      · right; left
        ext x
        simp only [Set.mem_sUnion, Set.mem_singleton_iff]
        constructor
        · rintro ⟨t, ht, hxt⟩
          rcases hS t ht with rfl | rfl | rfl
          · cases hxt
          · exact hxt
          · exact absurd ht huniv
        · rintro rfl
          exact ⟨{true}, htrue, rfl⟩
      · left
        ext x
        simp only [Set.mem_sUnion, Set.mem_empty_iff_false, iff_false, not_exists, not_and]
        intro t ht hxt
        rcases hS t ht with rfl | rfl | rfl
        · cases hxt
        · exact htrue ht
        · exact huniv ht

private def lemFormula : IntForm :=
  IntForm.or (IntForm.var 0) (IntForm.imp (IntForm.var 0) IntForm.bot)

/-- Machine-checked non-vacuity witness for `bidir-phil-kuznetsov-topological-completeness.lean`:
    proves full soundness of `IntDerives` on topological spaces and exhibits the 2-point
    Sierpiński space refuting the Law of Excluded Middle (`¬ IntDerives ∅ lemFormula` and
    `¬ ValidOnTopSpace Bool lemFormula`). -/
theorem nonvacuous_kuznetsov :
    ¬ IntDerives ∅ lemFormula ∧
    ∃ (X : Type) (_ : TopologicalSpace X),
      (∀ ψ ∈ (∅ : Set IntForm), ValidOnTopSpace X ψ) ∧
      ¬ ValidOnTopSpace X lemFormula := by
  let _ : TopologicalSpace Bool := sierpinskiTop
  have hnotValid : ¬ ValidOnTopSpace Bool lemFormula := by
    intro hvalid
    let uTrue : TopologicalSpace.Opens Bool := ⟨{true}, Or.inr (Or.inl rfl)⟩
    have htop := hvalid (fun _ => uTrue)
    let w : TopologicalSpace.Opens Bool := uTrue ⇨ (⊥ : TopologicalSpace.Opens Bool)
    have hcomp : w = ⊥ := by
      rw [eq_bot_iff]
      have hopen : IsOpen (w : Set Bool) := w.isOpen
      have hdisj : w ⊓ uTrue ≤ (⊥ : TopologicalSpace.Opens Bool) := himp_inf_le
      rcases hopen with hemp | hsing | huniv
      · intro x hx
        have hmem : x ∈ (w : Set Bool) := hx
        rw [hemp] at hmem
        exact hmem
      · exfalso
        have htw : true ∈ w := by
          change true ∈ (w : Set Bool)
          rw [hsing]
          rfl
        have htu : true ∈ uTrue := rfl
        exact hdisj ⟨htw, htu⟩
      · exfalso
        have htw : true ∈ w := by
          change true ∈ (w : Set Bool)
          rw [huniv]
          trivial
        have htu : true ∈ uTrue := rfl
        exact hdisj ⟨htw, htu⟩
    change uTrue ⊔ w = ⊤ at htop
    rw [hcomp, sup_bot_eq] at htop
    have hf : false ∈ (uTrue : Set Bool) := by
      rw [htop]
      trivial
    exact Bool.false_ne_true hf
  refine ⟨?_, Bool, sierpinskiTop, ?_, hnotValid⟩
  · intro hderiv
    exact hnotValid (intDerives_sound ∅ Bool (fun _ h => False.elim h) lemFormula hderiv)
  · intro _ h
    exact False.elim h
