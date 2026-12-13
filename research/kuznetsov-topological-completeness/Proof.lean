-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Order.Extension.Well











namespace Kuznetsov

structure Base where
  α : Type
  rel : α → α → Prop
  mark : α → ℕ
  refl : ∀ a, rel a a
  trans : ∀ {a b c}, rel a b → rel b c → rel a c
  mono : ∀ {a b}, rel a b → mark a ≤ mark b

structure Good (B : Base) (N : ℕ) : Prop where
  start : ∃ a : B.α, B.mark a = 0
  cover : ∀ n : ℕ, n < N → ∀ a b : B.α, B.mark a = 3*n → B.mark b = 3*(n+1) →
    B.rel a b → ∃ e : B.α, B.rel a e ∧ B.rel e b ∧
      (B.mark e = 3*n+1 ∨ B.mark e = 3*n+2)
  reach : ∀ n : ℕ, n+1 < N → ∀ a : B.α, B.mark a = 3*n → ∀ P : B.α → Prop,
    ∃ z : B.α, B.rel a z ∧ B.mark z = 3*(n+1) ∧
      (∀ e b, B.rel z e → B.rel e b → B.mark b = 3*(n+2) → B.mark e = 3*(n+1)+1 → ¬ P b) ∧
      (∀ e b, B.rel z e → B.rel e b → B.mark b = 3*(n+2) → B.mark e = 3*(n+1)+2 → P b)

inductive Node (B : Base) : Type
  | core : B.α → Node B
  | grid : ℕ → Fin 4 → Node B
  | pin : ℕ → Node B

def up (B : Base) : Node B → Node B → Prop
  | .core a, .core b => B.rel a b
  | .core _, .grid _ _ => True
  | .core a, .pin n => n = 0 ∨ B.mark a < n
  | .grid n i, .grid m j => (n = m ∧ i = j) ∨ (n = m+1 ∧ i ≠ j) ∨ m+1 < n
  | .pin n, .grid m j => m < n ∨ (m = n ∧ (j = 0 ∨ j = 1))
  | .pin n, .pin m => n = m
  | _, _ => False

theorem up_refl {B : Base} (x : Node B) : up B x x := by
  cases x with
  | core a => exact B.refl a
  | grid _ _ => exact Or.inl ⟨rfl, rfl⟩
  | pin _ => exact rfl

theorem up_trans {B : Base} {x y z : Node B} (h : up B x y) (k : up B y z) : up B x z := by
  cases x <;> cases y <;> cases z <;> simp only [up] at h k ⊢ <;> try contradiction
  all_goals try exact B.trans h k
  all_goals try have hh := B.mono h
  all_goals omega

variable {B : Base}

def beacon (p : Fin 4 → Node B → Prop) : ℕ → Fin 4 → Node B → Prop
  | 0, i, y => p i y
  | n+1, i, y => ∀ j, (∃ z, up B y z ∧ beacon p n j z) ↔ j ≠ i

def pinTest (p : Fin 4 → Node B → Prop) (n : ℕ) (y : Node B) : Prop :=
  ∀ j, (∃ z, up B y z ∧ beacon p n j z) ↔ j = 0 ∨ j = 1

def DisjointAt (p : Fin 4 → Node B → Prop) (x : Node B) : Prop :=
  ∀ y, up B x y → ∀ i j, p i y → p j y → i = j

def VisibleAt (p : Fin 4 → Node B → Prop) (x : Node B) : Prop :=
  ∀ i, ∃ y, up B x y ∧ p i y

def Rising (p : Fin 4 → Node B → Prop) : Prop :=
  ∀ i x y, up B x y → p i x → p i y

end Kuznetsov


namespace Kuznetsov


structure Region where
  pos : IntForm
  neg : IntForm

def Region.absent (r : Region) : IntForm := .imp r.pos r.neg

def reachAx (r s : Region) (f : IntForm) : IntForm :=
  .imp (.and r.pos (.imp (.and s.pos f) s.neg)) r.neg

def agreeAx (r s : Region) (f g u w : IntForm) : IntForm :=
  .imp (.and r.pos (.and f g)) (.or r.neg (.imp (.and s.pos u) (.or s.neg w)))

def shade (e₀ e₁ s : Region) (u : IntForm) : IntForm :=
  .and (.imp e₀.pos (.or e₀.neg (.imp (.and s.pos u) s.neg)))
       (.imp e₁.pos (.or e₁.neg (.imp s.pos (.or s.neg u))))

def colorTest (mark : ℕ → Region) (n : ℕ) (u : IntForm) : IntForm :=
  shade (mark (3*n+1)) (mark (3*n+2)) (mark (3*(n+1))) u

def reachLaw (mark : ℕ → Region) (n : ℕ) : IntForm :=
  reachAx (mark (3*n)) (mark (3*(n+1))) (colorTest mark (n+1) (.var 4))

def agreeLaw (mark : ℕ → Region) (n : ℕ) : IntForm :=
  agreeAx (mark (3*n)) (mark (3*(n+1))) (colorTest mark n (.var 4))
    (colorTest mark n (.var 5)) (.var 4) (.var 5)

def towerAx (mark : ℕ → Region) : Set IntForm :=
  {p | ∃ n : ℕ, p = reachLaw mark n ∨ p = agreeLaw mark n}

def FixedMark (mark : ℕ → Region) : Prop :=
  ∀ {X : Type} [TopologicalSpace X] (v w : ℕ → TopologicalSpace.Opens X),
    (∀ i, i < 4 → v i = w i) → ∀ k,
      evalOpens v (mark k).pos = evalOpens w (mark k).pos ∧
      evalOpens v (mark k).neg = evalOpens w (mark k).neg

end Kuznetsov


namespace Kuznetsov

def yesF : IntForm := .imp .bot .bot

def all4 (f : Fin 4 → IntForm) : IntForm :=
  .and (.and (f 0) (f 1)) (.and (f 2) (f 3))

def any4 (f : Fin 4 → IntForm) : IntForm :=
  .or (.or (f 0) (f 1)) (.or (f 2) (f 3))

def flag (i : Fin 4) : Region := ⟨.var i.val, .bot⟩

def select4 (r : Fin 4 → Region) (take : Fin 4 → Bool) : Region :=
  ⟨all4 (fun i => if take i then yesF else (r i).absent),
    any4 (fun i => if take i then (r i).absent else .bot)⟩

def gridRegion : ℕ → Fin 4 → Region
  | 0 => flag
  | n+1 => fun i => select4 (gridRegion n) (fun j => decide (j ≠ i))

def pinRegion (n : ℕ) : Region :=
  select4 (gridRegion n) (fun j => decide (j = 0 ∨ j = 1))

def pairwiseF : IntForm :=
  all4 fun i => all4 fun j =>
    if i = j then yesF else .imp (.and (flag i).pos (flag j).pos) .bot

def hiddenF : IntForm := any4 fun i => (flag i).absent

def noEarlier : ℕ → IntForm
  | 0 => yesF
  | n+1 => .and (noEarlier n) (pinRegion (n+1)).absent

def marks (k : ℕ) : Region :=
  ⟨.and pairwiseF (noEarlier k),
    .or hiddenF (.or (pinRegion 0).absent (pinRegion (k+1)).absent)⟩

end Kuznetsov





namespace Kuznetsov

abbrev Val (B : Base) := ℕ → Node B → Prop

variable {B : Base} (v : Val B)

def Persistent : Prop := ∀ n x y, up B x y → v n x → v n y

def Force : IntForm → Node B → Prop
  | .var n, x => v n x
  | .bot, _ => False
  | .and p q, x => Force p x ∧ Force q x
  | .or p q, x => Force p x ∨ Force q x
  | .imp p q, x => ∀ y, up B x y → Force p y → Force q y

def InRegion (r : Region) (x : Node B) := Force v r.pos x ∧ ¬ Force v r.neg x

def Sees (r : Region) (x : Node B) := ∃ y, up B x y ∧ InRegion v r y

def flags (i : Fin 4) := v i.val

variable {v}

theorem Persistent.flags_rise (hv : Persistent v) : Rising (flags v) :=
  fun i => hv i.val

theorem Persistent.force (hv : Persistent v) {x y : Node B} (h : up B x y)
    (p : IntForm) : Force v p x → Force v p y :=
  match p with
  | .var n => hv n x y h
  | .bot => False.elim
  | .and p q => fun k => ⟨force hv h p k.1, force hv h q k.2⟩
  | .or p q => fun k => k.imp (force hv h p) (force hv h q)
  | .imp _ _ => fun k z hz => k z (up_trans h hz)

theorem force_subst (v : Val B) (σ : ℕ → IntForm) (p : IntForm) (x : Node B) :
    Force v (substIntForm σ p) x = Force (Force v ∘ σ) p x := by
  induction p generalizing x with
  | var | bot => rfl
  | and _ _ ih jh | or _ _ ih jh | imp _ _ ih jh =>
      simp only [substIntForm, Force, ih, jh]

variable (v)

theorem force_yes (x : Node B) : Force v yesF x := fun _ _ h => h

theorem force_absent (r : Region) (x : Node B) :
    Force v r.absent x ↔ ¬ Sees v r x :=
  ⟨fun h k => k.elim fun y hy => hy.2.2 (h y hy.1 hy.2.1),
    fun k y hy h => Classical.byContradiction fun hn => k ⟨y, hy, h, hn⟩⟩

theorem force_all4 (f : Fin 4 → IntForm) (x : Node B) :
    Force v (all4 f) x ↔ ∀ i, Force v (f i) x := by
  change ((_ ∧ _) ∧ (_ ∧ _)) ↔ _
  constructor
  · intro h i
    exact Fin.cases h.1.1 (Fin.cases h.1.2 (Fin.cases h.2.1
      (Fin.cases h.2.2 (fun i => Fin.elim0 i)))) i
  · exact fun h => ⟨⟨h 0, h 1⟩, h 2, h 3⟩

theorem force_any4 (f : Fin 4 → IntForm) (x : Node B) :
    ¬ Force v (any4 f) x ↔ ∀ i, ¬ Force v (f i) x := by
  simp only [any4, Force, not_or]
  constructor
  · intro h i
    exact Fin.cases h.1.1 (Fin.cases h.1.2 (Fin.cases h.2.1
      (Fin.cases h.2.2 (fun i => Fin.elim0 i)))) i
  · exact fun h => ⟨⟨h 0, h 1⟩, h 2, h 3⟩

theorem region_flag (i : Fin 4) (x : Node B) :
    InRegion v (flag i) x ↔ flags v i x :=
  ⟨And.left, fun h => ⟨h, id⟩⟩

theorem region_select4 (r : Fin 4 → Region) (take : Fin 4 → Bool) (x : Node B) :
    InRegion v (select4 r take) x ↔ ∀ i, Sees v (r i) x ↔ take i = true := by
  unfold InRegion select4
  simp only [force_all4, force_any4]
  constructor
  · intro h i
    by_cases hi : take i = true
    · have h₁ := h.2 i
      rw [if_pos hi, force_absent, not_not] at h₁
      exact iff_of_true h₁ hi
    · have h₁ := h.1 i
      rw [if_neg hi, force_absent] at h₁
      exact iff_of_false h₁ hi
  · intro h
    constructor
    · intro i
      split
      · exact force_yes _ _
      · exact (force_absent _ _ _).mpr (fun k => ‹¬ take i = true› ((h i).mp k))
    · intro i
      split
      · exact fun k => (force_absent _ _ _).mp k ((h i).mpr ‹_›)
      · exact id


theorem region_grid (n : ℕ) (i : Fin 4) (x : Node B) :
    InRegion v (gridRegion n i) x ↔ beacon (flags v) n i x := by
  induction n generalizing i x with
  | zero => exact region_flag v i x
  | succ n ih =>
      rw [gridRegion, region_select4, beacon]
      simp only [Sees, ih, decide_eq_true_eq]

theorem region_pin (n : ℕ) (x : Node B) :
    InRegion v (pinRegion n) x ↔ pinTest (flags v) n x := by
  rw [pinRegion, region_select4]
  simp only [Sees, pinTest, region_grid, decide_eq_true_eq]

theorem pin_visible (n : ℕ) (x : Node B) :
    Sees v (pinRegion n) x ↔ ∃ y, up B x y ∧ pinTest (flags v) n y := by
  simp only [Sees, region_pin]

theorem force_pairwise (x : Node B) :
    Force v pairwiseF x ↔ DisjointAt (flags v) x := by
  simp only [pairwiseF, force_all4]
  constructor
  · intro h y hy i j hi hj
    by_contra hn
    have d := h i j
    rw [if_neg hn] at d
    exact d y hy ⟨hi, hj⟩
  · intro h i j
    split
    · exact force_yes v x
    · exact fun y hy d => ‹i ≠ j› (h y hy i j d.1 d.2)

theorem force_hidden (x : Node B) :
    ¬ Force v hiddenF x ↔ VisibleAt (flags v) x := by
  simp only [hiddenF, force_any4, force_absent, not_not, Sees, region_flag, VisibleAt]

theorem force_earlier (k : ℕ) (x : Node B) :
    Force v (noEarlier k) x ↔ ∀ m < k, ¬ Sees v (pinRegion (m+1)) x := by
  induction k with
  | zero =>
      exact iff_of_true (force_yes _ _) fun _ h => (Nat.not_lt_zero _ h).elim
  | succ n ih =>
      rw [noEarlier, Force, ih, force_absent]
      exact ⟨fun h m hm => (Nat.lt_or_eq_of_le (Nat.le_of_lt_succ hm)).elim
        (fun k => h.1 m k) (fun k => k.symm ▸ h.2),
        fun h => ⟨fun m hm => h m (Nat.lt_succ_of_lt hm), h n (Nat.lt_succ_self n)⟩⟩

theorem region_marks (k : ℕ) (x : Node B) :
    InRegion v (marks k) x ↔
      DisjointAt (flags v) x ∧ VisibleAt (flags v) x ∧ Sees v (pinRegion 0) x ∧
      Sees v (pinRegion (k+1)) x ∧ ∀ m < k, ¬ Sees v (pinRegion (m+1)) x := by
  change (Force v pairwiseF x ∧ Force v (noEarlier k) x) ∧
    ¬ (Force v hiddenF x ∨ Force v (pinRegion 0).absent x ∨
      Force v (pinRegion (k+1)).absent x) ↔ _
  rw [force_pairwise, force_earlier, not_or, not_or, force_hidden, force_absent,
    force_absent, not_not, not_not]
  exact ⟨fun h => ⟨h.1.1, h.2.1, h.2.2.1, h.2.2.2, h.1.2⟩,
    fun h => ⟨⟨h.1, h.2.2.2.2⟩, h.2.1, h.2.2.1, h.2.2.2.1⟩⟩

end Kuznetsov


namespace Kuznetsov

namespace CoreFrame

def iter : ℕ → Type
  | 0 => Unit
  | n+1 => iter n → Prop

def key (N n : ℕ) := iter (N-n)

theorem oneStep (N n : ℕ) (h : n < N) : key N n = (key N (n+1) → Prop) := by
  have hn : N - n = N - (n+1) + 1 := by omega
  exact congrArg iter hn

def member (N n : ℕ) (x : key N n) : key N (n+1) → Prop :=
  if h : n < N then cast (oneStep N n h) x else fun _ => False

theorem represent (N n : ℕ) (h : n < N) (P : key N (n+1) → Prop) :
    ∃ x : key N n, member N n x = P := by
  exact ⟨cast (oneStep N n h).symm P, (dif_pos h).trans (cast_cast _ _ _)⟩

def first : (n : ℕ) → iter n
  | 0 => ()
  | _+1 => fun _ => False

inductive Seed (N : ℕ) where
  | vertex (n : ℕ) (x : key N n) : Seed N
  | edge (n : ℕ) (x : key N n) (y : key N (n+1)) : Seed N

def stage {N : ℕ} : Seed N → ℕ
  | .vertex n _ => 2*n
  | .edge n _ _ => 2*n+1

noncomputable def label {N : ℕ} : Seed N → ℕ
  | .vertex n _ => 3*n
  | .edge n x y => @ite ℕ (member N n x y) (Classical.propDecidable _) (3*n+2) (3*n+1)

inductive adjacent {N : ℕ} : Seed N → Seed N → Prop where
  | lower (n : ℕ) (x : key N n) (y : key N (n+1)) :
      adjacent (.vertex n x) (.edge n x y)
  | upper (n : ℕ) (x : key N n) (y : key N (n+1)) :
      adjacent (.edge n x y) (.vertex (n+1) y)

def relate {N : ℕ} (a b : Seed N) : Prop :=
  a = b ∨ stage a + 2 ≤ stage b ∨ adjacent a b

theorem progresses {N : ℕ} {a b : Seed N} (h : relate a b) (hne : a ≠ b) :
    stage a + 1 ≤ stage b :=
  (h.resolve_left hne).elim
    (fun h => le_trans (Nat.le_succ _) h)
    (fun h => match h with
       | .lower _ _ _ => le_rfl
       | .upper n _ _ => (Nat.mul_succ 2 n).ge)

theorem compose {N : ℕ} {a b c : Seed N} (h : relate a b) (k : relate b c) :
    relate a c :=
  Classical.byCases (p := a = b) (fun e => e.symm ▸ k) fun hb =>
    Classical.byCases (p := b = c) (fun e => e ▸ h) fun hc =>
      Or.inr (Or.inl (le_trans (Nat.succ_le_succ (progresses h hb)) (progresses k hc)))

theorem bounds {N : ℕ} (a : Seed N) :
    3 * stage a ≤ 2 * label a + 1 ∧ 2 * label a ≤ 3 * stage a + 1 := by
  cases a <;> simp only [stage, label] <;> (try split) <;> omega

theorem rising {N : ℕ} {a b : Seed N} (h : relate a b) : label a ≤ label b := by
  refine Classical.byCases (p := a = b) (fun e => (congrArg label e).le) fun hn => ?_
  have hm := And.intro (progresses h hn) (And.intro (bounds a).2 (bounds b).1)
  omega

noncomputable def model (N : ℕ) : Base where
  α := Seed N
  rel := relate
  mark := label
  refl _ := Or.inl rfl
  trans := compose
  mono := rising

theorem atVertex {N : ℕ} (a : Seed N) (n : ℕ) (h : label a = 3*n) :
    ∃ x : key N n, a = Seed.vertex n x := by
  cases a with
  | vertex m x => exact (Nat.eq_of_mul_eq_mul_left (show 0 < 3 from Nat.zero_lt_succ _)
      (show 3*m = 3*n from h)) ▸ ⟨x,rfl⟩
  | edge m x y =>
    simp only [label] at h
    split at h <;> omega

theorem direct {N : ℕ} {a b : Seed N} (h : relate a b)
    (hs : stage b = stage a + 1) : adjacent a b :=
  (h.resolve_left fun he => Nat.succ_ne_self _ (hs.symm.trans (congrArg stage he).symm)).resolve_left
    (fun hm => Nat.not_succ_le_self _ (hs ▸ hm))

theorem middle {N : ℕ} (n : ℕ) (x : key N n) (y : key N (n+1)) (e : Seed N)
    (h : relate (.vertex n x) e) (k : relate e (.vertex (n+1) y))
    (hl : label e = 3*n+1 ∨ label e = 3*n+2) :
    e = Seed.edge n x y := by
  have he := bounds e
  have hm : stage e = 2*n+1 := by omega
  have ha := direct h hm
  have hb := direct k ((Nat.mul_succ 2 n).trans (congrArg Nat.succ hm.symm))
  cases ha
  cases hb
  rfl

theorem transmitted {N : ℕ} (n : ℕ) (P : Seed N → Prop) (x : key N n)
    (hx : member N n x = fun y => P (.vertex (n+1) y))
    (e b : Seed N) (h : relate (.vertex n x) e) (k : relate e b)
    (hb : label b = 3*(n+1)) (hl : label e = 3*n+1 ∨ label e = 3*n+2) :
    label e = @ite ℕ (P b) (Classical.propDecidable _) (3*n+2) (3*n+1) := by
  obtain ⟨y,rfl⟩ := atVertex b (n+1) hb
  rw [middle n x y e h k hl,label,hx]

theorem good (N : ℕ) : Good (model N) N := by
  refine ⟨⟨Seed.vertex 0 (first N),rfl⟩,fun n _ a b ha hb _ => ?_,fun n hn a ha P => ?_⟩
  · obtain ⟨x,rfl⟩ := atVertex (N := N) a n ha
    obtain ⟨y,rfl⟩ := atVertex (N := N) b (n+1) hb
    exact ⟨Seed.edge n x y, Or.inr (Or.inr (adjacent.lower n x y)),
      Or.inr (Or.inr (adjacent.upper n x y)),
      Classical.byCases (p := member N n x y)
        (fun h => Or.inr (if_pos h)) (fun h => Or.inl (if_neg h))⟩
  · obtain ⟨x,rfl⟩ := atVertex (N := N) a n ha
    obtain ⟨z,hz⟩ := represent N (n+1) hn (fun y => P (Seed.vertex (n+2) y))
    have ht := transmitted (N := N) (n+1) P z hz
    exact ⟨Seed.vertex (n+1) z,Or.inr (Or.inl (Nat.mul_succ 2 n).ge),rfl,
      (fun e b h k hb he hp => Nat.succ_ne_self (3*(n+1)+1)
        (((ht e b h k hb (Or.inl he)).trans (if_pos hp)).symm.trans he)),
      (fun e b h k hb he => Classical.byContradiction fun hp =>
        Nat.succ_ne_self (3*(n+1)+1)
          (he.symm.trans ((ht e b h k hb (Or.inr he)).trans (if_neg hp))))⟩

end CoreFrame

theorem core_exists (N : ℕ) : ∃ B : Base, Good B N :=
  ⟨CoreFrame.model N, CoreFrame.good N⟩

end Kuznetsov


namespace Kuznetsov

def EventuallyTrue (p : IntForm) : Prop :=
  ∃ n : ℕ, ∀ m : ℕ, n ≤ m → ∀ B : Base, Good B m →
    ∀ v : Val B, Persistent v → ∀ x : Node B, Force v p x

theorem eventual_sound {Ax : Set IntForm} (h : ∀ q ∈ Ax, EventuallyTrue q)
    {p : IntForm} (d : IntDerives Ax p) : EventuallyTrue p := by
  induction d
  case mp _ _ ih jh =>
    exact ih.elim fun n hn => jh.elim fun k hk =>
      ⟨max n k,fun m hm B hB v hv x =>
        hn m ((le_max_left _ _).trans hm) B hB v hv x x (up_refl x)
          (hk m ((le_max_right _ _).trans hm) B hB v hv x)⟩
  case subst φ σ _ ih =>
    exact ih.elim fun n hn => ⟨n,fun m hm B hB v hv x =>
      (force_subst v σ φ x).mpr (hn m hm B hB (Force v ∘ σ)
        (fun i _ _ hy => hv.force hy (σ i)) x)⟩
  case s a b c =>
    exact ⟨0,fun _ _ _ _ _ _ _ _ _ f _ hy g w hz ha =>
      f w (up_trans hy hz) ha w (up_refl w) (g w hz ha)⟩
  case orElim =>
    exact ⟨0,fun _ _ _ _ _ _ _ _ _ f _ hy g w hz hab =>
      hab.elim (f w (up_trans hy hz)) (g w hz)⟩
  case k a _ => exact ⟨0,fun _ _ _ _ _ hv _ _ _ ha _ hz _ => hv.force hz a ha⟩
  case andIntro a _ =>
    exact ⟨0,fun _ _ _ _ _ hv _ _ _ ha _ hz hb => ⟨hv.force hz a ha,hb⟩⟩
  case andLeft => exact ⟨0,fun _ _ _ _ _ _ _ _ _ => And.left⟩
  case andRight => exact ⟨0,fun _ _ _ _ _ _ _ _ _ => And.right⟩
  case orLeft => exact ⟨0,fun _ _ _ _ _ _ _ _ _ => Or.inl⟩
  case orRight => exact ⟨0,fun _ _ _ _ _ _ _ _ _ => Or.inr⟩
  case efq => exact ⟨0,fun _ _ _ _ _ _ _ _ _ => False.elim⟩
  case ax ha => exact h _ ha

end Kuznetsov


namespace Kuznetsov

private theorem fourth_label :
    ∀ a b c : Fin 4, ∃ d : Fin 4, d ≠ a ∧ d ≠ b ∧ d ≠ c := by
  decide

variable {B : Base} {p : Fin 4 → Node B → Prop} {x : Node B}

private theorem reaches_peak (y : Node B) : ∃ i, up B y (.grid 0 i) := by
  cases y with
  | core _ => exact ⟨0, True.intro⟩
  | pin n => exact ⟨0, by cases n <;> simp [up]⟩
  | grid n i =>
    by_cases hn : n = 0
    · exact ⟨i, Or.inl ⟨hn, rfl⟩⟩
    obtain ⟨j, hj, _⟩ := fourth_label i i i
    exact ⟨j, by simp only [up]; omega⟩

private theorem unique_peak (y : Node B) (a : Fin 4)
    (h : ∀ i, up B y (.grid 0 i) → i = a) : y = .grid 0 a := by
  cases y
  case core z =>
    have h₀ := h 0 True.intro
    have h₁ := h 1 True.intro
    exact (show (0 : Fin 4) ≠ 1 by decide) (h₀.trans h₁.symm) |>.elim
  case pin n =>
    have h₀ := h 0 (by cases n <;> simp [up])
    have h₁ := h 1 (by cases n <;> simp [up])
    exact (show (0 : Fin 4) ≠ 1 by decide) (h₀.trans h₁.symm) |>.elim
  case grid n i =>
    by_cases hn : n = 0
    · subst n
      exact congrArg (Node.grid 0) (h i (up_refl _))
    obtain ⟨j, hj, ha, _⟩ := fourth_label i a a
    exact (ha (h j (by simp only [up]; omega))).elim

private theorem top_perm (hr : Rising p) (hd : DisjointAt p x) (hv : VisibleAt p x) :
    ∃ σ : Equiv.Perm (Fin 4), ∀ i y, up B x y → (p i y ↔ y = Node.grid 0 (σ i)) := by
  have hs (i : Fin 4) : ∃ a : Fin 4, up B x (.grid 0 a) ∧ p i (.grid 0 a) := by
    obtain ⟨y, hy, hi⟩ := hv i
    obtain ⟨a, ha⟩ := reaches_peak y
    exact ⟨a, up_trans hy ha, hr i _ _ ha hi⟩
  choose f hf using hs
  have inj : Function.Injective f := by
    intro i j e
    exact hd _ (hf i).1 i j (hf i).2 (e.symm ▸ (hf j).2)
  let σ : Equiv.Perm (Fin 4) :=
    Equiv.ofBijective f ⟨inj, Finite.surjective_of_injective inj⟩
  have hh (i : Fin 4) : p i (.grid 0 (σ i)) := (hf i).2
  refine ⟨σ, ?_⟩
  intro i y hy
  constructor
  · intro hi
    apply unique_peak
    intro a ha
    obtain ⟨j, rfl⟩ := σ.surjective a
    exact congrArg σ (hd _ (up_trans hy ha) j i (hh j) (hr i _ _ ha hi))
  · rintro rfl
    exact hh i

private theorem grid_shape (y : Node B) (n : ℕ) (i : Fin 4) :
    (∀ j, up B y (.grid n j) ↔ j ≠ i) ↔ y = Node.grid (n + 1) i := by
  constructor
  · intro h
    have hn : ¬up B y (.grid n i) := fun hi => (h i).mp hi rfl
    cases y
    case core => exact (hn True.intro).elim
    case pin m =>
      obtain ⟨j, hj, hj₀, hj₁⟩ := fourth_label i 0 1
      have hs := (h j).mpr hj
      simp only [up] at hn hs
      omega
    case grid m a =>
      obtain ⟨j, hj, ha, _⟩ := fourth_label i a a
      have hs := (h j).mpr hj
      simp only [up] at hn hs
      have hm : m = n + 1 := by omega
      have he : a = i := by omega
      rw [hm, he]
  · rintro rfl j
    simp [up, ne_comm]

private theorem visible_grid (σ : Equiv.Perm (Fin 4)) {n : ℕ}
    (h : ∀ i y, up B x y → (beacon p n i y ↔ y = Node.grid n (σ i)))
    (i : Fin 4) (y : Node B) (hy : up B x y) :
    (∃ z, up B y z ∧ beacon p n i z) ↔ up B y (.grid n (σ i)) := by
  constructor
  · rintro ⟨z, hz, he⟩
    exact (h i z (up_trans hy hz)).mp he ▸ hz
  · intro hz
    exact ⟨_, hz, (h i _ (up_trans hy hz)).mpr rfl⟩

theorem beacon_grid (σ : Equiv.Perm (Fin 4))
    (h₀ : ∀ i y, up B x y → (p i y ↔ y = Node.grid 0 (σ i))) :
    ∀ n i y, up B x y → (beacon p n i y ↔ y = Node.grid n (σ i)) := by
  intro n
  induction n
  case zero => exact h₀
  case succ n ih =>
    intro i y hy
    rw [beacon, ← grid_shape]
    constructor
    · intro h j
      obtain ⟨l, rfl⟩ := σ.surjective j
      rw [← visible_grid σ ih l y hy, h l, Ne, Ne, σ.injective.eq_iff]
    · intro h j
      rw [visible_grid σ ih j y hy, h (σ j), Ne, Ne, σ.injective.eq_iff]

private theorem pin_shape (σ : Equiv.Perm (Fin 4)) (n : ℕ) (y : Node B) :
    (∀ i, up B y (.grid n (σ i)) ↔ i = 0 ∨ i = 1) ↔
      y = Node.pin n ∧ ∀ i, (σ i = 0 ∨ σ i = 1) ↔ i = 0 ∨ i = 1 := by
  constructor
  · intro h
    have h₀ := (h 0).mpr (Or.inl rfl)
    have h₁ := (h 1).mpr (Or.inr rfl)
    have h₂ : ¬up B y (.grid n (σ 2)) := fun e =>
      (by decide : ¬ ((2 : Fin 4) = 0 ∨ (2 : Fin 4) = 1)) ((h 2).mp e)
    have h₃ : ¬up B y (.grid n (σ 3)) := fun e =>
      (by decide : ¬ ((3 : Fin 4) = 0 ∨ (3 : Fin 4) = 1)) ((h 3).mp e)
    cases y
    case core => exact (h₂ True.intro).elim
    case grid m a =>
      have h₀₁ : σ 0 ≠ σ 1 := σ.injective.ne (by decide)
      have h₂₃ : σ 2 ≠ σ 3 := σ.injective.ne (by decide)
      simp only [up] at h₀ h₁ h₂ h₃
      omega
    case pin m =>
      simp only [up] at h₀ h₂
      have hm : m = n := by omega
      subst m
      exact ⟨rfl, by simpa [up] using h⟩
  · rintro ⟨rfl, h⟩
    simpa [up] using h

private theorem pin_perm (σ : Equiv.Perm (Fin 4))
    (h₀ : ∀ i y, up B x y → (p i y ↔ y = Node.grid 0 (σ i))) (n : ℕ)
    (y : Node B) (hy : up B x y) :
    pinTest p n y ↔ y = Node.pin n ∧
      ∀ i, (σ i = 0 ∨ σ i = 1) ↔ i = 0 ∨ i = 1 := by
  rw [← pin_shape σ n y]
  unfold pinTest
  exact forall_congr' (fun i => iff_congr
    (visible_grid σ (beacon_grid σ h₀ n) i y hy) Iff.rfl)

theorem pins_rigid (hr : Rising p) (hd : DisjointAt p x) (hv : VisibleAt p x)
    (h0 : ∃ y, up B x y ∧ pinTest p 0 y) :
    ∀ (n : ℕ) y, up B x y → (pinTest p n y ↔ y = Node.pin n) := by
  obtain ⟨σ, hs⟩ := top_perm hr hd hv
  obtain ⟨z, hz, htest⟩ := h0
  have hp := ((pin_perm σ hs 0 z hz).mp htest).2
  intro n y hy
  exact (pin_perm σ hs n y hy).trans (and_iff_left hp)

theorem pins_standard (n : ℕ) (y : Node B) :
    pinTest (fun i z => z = Node.grid 0 i) n y ↔ y = Node.pin n := by
  have hs : ∀ i z, up B y z → ((fun i z => z = Node.grid 0 i) i z ↔
      z = Node.grid 0 ((Equiv.refl (Fin 4)) i)) := fun _ _ _ => Iff.rfl
  exact (pin_perm (p := fun i z => z = Node.grid 0 i) (Equiv.refl (Fin 4))
    hs n y (up_refl _)).trans (and_iff_left (fun _ => Iff.rfl))

end Kuznetsov




namespace Kuznetsov

variable {B : Base} {v : Val B} {x y : Node B}

structure Regular (v : Val B) (x : Node B) : Prop where
  disjoint : DisjointAt (flags v) x
  pins : ∀ (n : ℕ) y, up B x y → (pinTest (flags v) n y ↔ y = Node.pin n)

theorem Regular.restrict (h : Regular v x) (hxy : up B x y) : Regular v y :=
  ⟨fun z hz => h.disjoint z (up_trans hxy hz),
   fun n z hz => h.pins n z (up_trans hxy hz)⟩

theorem Regular.sees_pin (h : Regular v x) (n : ℕ) :
    Sees v (pinRegion n) x ↔ up B x (.pin n) :=
  (pin_visible _ _ _).trans
    ⟨fun k => k.elim fun y hy => (h.pins n y hy.1).mp hy.2 ▸ hy.1,
     fun k => ⟨_, k, (h.pins n _ k).mpr rfl⟩⟩

theorem Regular.visible {a : B.α} (h : Regular v (.core a)) : VisibleAt (flags v) (.core a) := by
  let n := B.mark a + 1
  have ha : up B (.core a) (.pin (n+1)) := Or.inr (by dsimp [n]; omega)
  have hp := (h.pins (n+1) _ ha).mpr rfl
  have visible (i : Fin 4) (hi : i = 0 ∨ i = 1) (j : Fin 4) (hj : j ≠ i) :
      ∃ z, up B (.core a) z ∧ beacon (flags v) n j z := by
    obtain ⟨b, hb, hh⟩ := (hp i).mpr hi
    rw [beacon] at hh
    obtain ⟨z, hz, he⟩ := (hh j).mpr hj
    exact ⟨z, up_trans (up_trans ha hb) hz, he⟩
  have lower (m : ℕ) (hvis : ∀ i, ∃ z, up B (.core a) z ∧ beacon (flags v) m i z) :
      VisibleAt (flags v) (.core a) := by
    induction m with
    | zero => exact hvis
    | succ m ih =>
        apply ih
        intro j
        have hne : ∃ i : Fin 4, j ≠ i := by
          by_cases hj : j = 0
          · exact ⟨1, hj ▸ (by decide : (0 : Fin 4) ≠ 1)⟩
          · exact ⟨0, hj⟩
        obtain ⟨i, hi⟩ := hne
        obtain ⟨y, hy, hh⟩ := hvis i
        rw [beacon] at hh
        obtain ⟨z, hz, he⟩ := (hh j).mpr hi
        exact ⟨z, up_trans hy hz, he⟩
  apply lower n
  intro j
  by_cases hj : j = 0
  · exact visible 1 (Or.inr rfl) j (hj ▸ (by decide : (0 : Fin 4) ≠ 1))
  · exact visible 0 (Or.inl rfl) j hj

theorem Regular.core_mark {a : B.α} (h : Regular v (.core a)) {k : ℕ} (hk : B.mark a = k) :
    InRegion v (marks k) (.core a) := by
  apply (region_marks _ _ _).mpr
  refine ⟨h.disjoint, h.visible, (h.sees_pin 0).mpr (Or.inl rfl),
    (h.sees_pin (k+1)).mpr (Or.inr (by omega)), ?_⟩
  intro m hm he
  have h' := (h.sees_pin _).mp he
  simp only [up] at h'
  omega

theorem Regular.read (h : Regular v x) {k : ℕ} (hx : InRegion v (marks k) x) :
    ∃ a : B.α, x = Node.core a ∧ B.mark a = k := by
  obtain ⟨_, _, h0, hk, hlt⟩ := (region_marks _ _ _).mp hx
  have hp := (h.sees_pin _).mp h0
  have hq := (h.sees_pin _).mp hk
  cases x with
  | grid _ _ => exact hp.elim
  | pin _ =>
      simp only [up] at hp hq
      omega
  | core a =>
      refine ⟨a, rfl, ?_⟩
      simp only [up] at hq
      have hn : ¬ B.mark a < k := fun he =>
        hlt (B.mark a) he ((h.sees_pin _).mpr (Or.inr (Nat.lt_succ_self _)))
      omega


def standard (B : Base) : Val B :=
  fun i x => ∃ j : Fin 4, i = j.val ∧ x = Node.grid 0 j

theorem standard_rises (B : Base) : Persistent (standard B) := by
  rintro i x y h ⟨j, hi, rfl⟩
  refine ⟨j, hi, ?_⟩
  cases y with
  | core _ | pin _ => exact h.elim
  | grid m k =>
      simp only [up] at h
      have hm : m = 0 := by omega
      have hk : k = j := by omega
      rw [hm, hk]

theorem standard_flags (B : Base) :
    flags (standard B) = (fun i z => z = Node.grid 0 i) := by
  funext i z
  exact propext ⟨fun h => h.elim fun j hj => (Fin.ext hj.1).symm ▸ hj.2,
    fun h => ⟨i, rfl, h⟩⟩

theorem standard_disjoint (B : Base) (x : Node B) : DisjointAt (flags (standard B)) x := by
  rw [standard_flags]
  intro y _ i j hi hj
  exact (Node.grid.inj (hi.symm.trans hj)).2

end Kuznetsov




namespace Kuznetsov

variable {B : Base} {v : Val B} {x : Node B}

theorem force_guarded (v : Val B) (r : Region) (f : IntForm) (x : Node B) :
    Force v (.imp r.pos (.or r.neg f)) x ↔
      ∀ y, up B x y → InRegion v r y → Force v f y :=
  ⟨fun h y hy hr => (h y hy hr.1).resolve_left hr.2,
    fun h y hy he => Classical.or_iff_not_imp_left.mpr fun k => h y hy ⟨he, k⟩⟩

theorem force_forbidden (v : Val B) (r : Region) (f : IntForm) (x : Node B) :
    Force v (.imp (.and r.pos f) r.neg) x ↔
      ∀ y, up B x y → InRegion v r y → ¬ Force v f y :=
  ⟨fun h y hy hr hf => hr.2 (h y hy ⟨hr.1, hf⟩),
    fun h y hy he => Classical.byContradiction fun k => h y hy ⟨he.1, k⟩ he.2⟩

theorem force_shade (v : Val B) (e₀ e₁ s : Region) (u : IntForm) (x : Node B) :
    Force v (shade e₀ e₁ s u) x ↔
      (∀ y, up B x y → InRegion v e₀ y → ∀ z, up B y z → InRegion v s z → ¬ Force v u z) ∧
      (∀ y, up B x y → InRegion v e₁ y → ∀ z, up B y z → InRegion v s z → Force v u z) := by
  rw [shade, Force]
  simp only [force_guarded, force_forbidden]

def Painted (v : Val B) (a : B.α) (n : ℕ) (u : IntForm) : Prop :=
  (∀ e b, B.rel a e → B.rel e b → B.mark b = 3*(n+1) → B.mark e = 3*n+1 →
    ¬ Force v u (.core b)) ∧
  (∀ e b, B.rel a e → B.rel e b → B.mark b = 3*(n+1) → B.mark e = 3*n+2 →
    Force v u (.core b))

theorem force_painted {a : B.α} (h : Regular v (.core a)) (n : ℕ) (u : IntForm) :
    Force v (colorTest marks n u) (.core a) ↔ Painted v a n u := by
  rw [colorTest, force_shade]
  constructor
  · intro k
    constructor
    · intro e b hae heb hb he
      have ht := h.restrict (y := .core e) hae
      exact k.1 (.core e) hae (ht.core_mark he) (.core b) heb
        ((ht.restrict (y := .core b) heb).core_mark hb)
    · intro e b hae heb hb he
      have ht := h.restrict (y := .core e) hae
      exact k.2 (.core e) hae (ht.core_mark he) (.core b) heb
        ((ht.restrict (y := .core b) heb).core_mark hb)
  · intro k
    constructor
    · intro y hy yh z hz zh
      obtain ⟨e, rfl, he⟩ := (h.restrict hy).read yh
      obtain ⟨b, rfl, hb⟩ := (h.restrict (up_trans hy hz)).read zh
      exact k.1 e b hy hz hb he
    · intro y hy yh z hz zh
      obtain ⟨e, rfl, he⟩ := (h.restrict hy).read yh
      obtain ⟨b, rfl, hb⟩ := (h.restrict (up_trans hy hz)).read zh
      exact k.2 e b hy hz hb he

def Readable (v : Val B) : Prop :=
  ∀ k x, InRegion v (marks k) x → Regular v x

variable {N : ℕ}

theorem model_reach (hB : Good B N) (hv : Readable v)
    (n : ℕ) (hn : n+1 < N) (x : Node B) : Force v (reachLaw marks n) x := by
  intro y _ h
  by_contra neg
  have hr : InRegion v (marks (3*n)) y := ⟨h.1, neg⟩
  have hreg := hv _ _ hr
  obtain ⟨a, rfl, ha⟩ := hreg.read hr
  obtain ⟨z, haz, hz, hp⟩ := hB.reach n hn a ha (fun b => Force v (.var 4) (.core b))
  have hzreg := hreg.restrict (y := .core z) haz
  have hmark := hzreg.core_mark hz
  have hf := (force_painted hzreg (n+1) (.var 4)).mpr hp
  exact hmark.2 (h.2 _ haz ⟨hmark.1, hf⟩)

theorem model_agree (hB : Good B N) (hv : Readable v)
    (n : ℕ) (hn : n < N) (x : Node B) : Force v (agreeLaw marks n) x := by
  intro y _ h
  apply Classical.or_iff_not_imp_left.mpr
  intro neg
  have hr : InRegion v (marks (3*n)) y := ⟨h.1, neg⟩
  have hreg := hv _ _ hr
  obtain ⟨a, rfl, ha⟩ := hreg.read hr
  have hp := (force_painted hreg n (.var 4)).mp h.2.1
  have hq := (force_painted hreg n (.var 5)).mp h.2.2
  intro z hz h'
  apply Classical.or_iff_not_imp_left.mpr
  intro neg'
  have hr' : InRegion v (marks (3*(n+1))) z := ⟨h'.1, neg'⟩
  obtain ⟨b, rfl, hb⟩ := (hreg.restrict hz).read hr'
  obtain ⟨e, hae, heb, he⟩ := hB.cover n hn a b ha hb hz
  exact he.elim (fun h₀ => (hp.1 _ _ hae heb hb h₀ h'.2).elim)
    (fun h₁ => hq.2 _ _ hae heb hb h₁)

end Kuznetsov





namespace Kuznetsov

theorem marks_readable {B : Base} {v : Val B} (h : Persistent v) : Readable v := by
  intro k x hx
  obtain ⟨hd, hv, h0, _⟩ := (region_marks _ _ _).mp hx
  exact ⟨hd, pins_rigid h.flags_rise hd hv ((pin_visible _ _ _).mp h0)⟩

theorem standard_regular {B : Base} (x : Node B) : Regular (standard B) x := by
  refine ⟨standard_disjoint _ _, ?_⟩
  rw [standard_flags]
  exact fun n y _ => pins_standard n y

theorem tower_laws_hold (q : IntForm) (hq : q ∈ towerAx marks) : EventuallyTrue q := by
  obtain ⟨n, he⟩ := hq
  refine ⟨n+2, ?_⟩
  intro m hm B hB v hv x
  rcases he with rfl | rfl
  · exact model_reach hB (marks_readable hv) n hm x
  · exact model_agree hB (marks_readable hv) n ((Nat.le_succ (n+1)).trans hm) x

theorem marks_underivable : ¬ IntDerives (towerAx marks) (marks 0).absent := by
  intro d
  obtain ⟨n, hn⟩ := eventual_sound tower_laws_hold d
  obtain ⟨B, hB⟩ := core_exists n
  obtain ⟨a, ha⟩ := hB.start
  have hm := (standard_regular (Node.core a)).core_mark ha
  have hf := hn n le_rfl B hB (standard B) (standard_rises B) (Node.core a)
  exact hm.2 (hf (Node.core a) (up_refl _) hm.1)

end Kuznetsov









namespace Kuznetsov

namespace Tower

variable {X : Type} [TopologicalSpace X]

abbrev Index (X : Type) [TopologicalSpace X] := Set (TopologicalSpace.Opens X)

theorem well (X : Type) [TopologicalSpace X] : WellFounded (@WellOrderingRel (Index X)) :=
  IsWellFounded.wf

noncomputable def color (F : ℕ → TopologicalSpace.Opens X → TopologicalSpace.Opens X)
    (a : Index X) : ℕ → TopologicalSpace.Opens X :=
  (well X).fix (C := fun _ => ℕ → TopologicalSpace.Opens X)
    (fun i r n => ⨆ j : {b // WellOrderingRel b i}, F n (r j.val j.property (n+1))) a

theorem mem_color (F : ℕ → TopologicalSpace.Opens X → TopologicalSpace.Opens X)
    (a : Index X) (n : ℕ) (x : X) :
    x ∈ color F a n ↔ ∃ b : Index X, WellOrderingRel b a ∧ x ∈ F n (color F b (n+1)) := by
  rw [color, WellFounded.fix_eq, TopologicalSpace.Opens.mem_iSup]
  exact ⟨fun ⟨b,hb⟩ => ⟨b.val,b.property,hb⟩, fun ⟨b,hb,h⟩ => ⟨⟨b,hb⟩,h⟩⟩

theorem distinct (V : ℕ → Set X)
    (F : ℕ → TopologicalSpace.Opens X → TopologicalSpace.Opens X)
    (reach : ∀ n (U : TopologicalSpace.Opens X) (x : X), x ∈ V n →
      ∀ O : TopologicalSpace.Opens X, x ∈ O → ∃ y ∈ V (n+1), y ∈ O ∧ y ∈ F (n+1) U)
    (agree : ∀ n (U W : TopologicalSpace.Opens X) (x : X), x ∈ V n →
      x ∈ F n U → x ∈ F n W → ∃ O : TopologicalSpace.Opens X,
        x ∈ O ∧ ∀ y ∈ V (n+1), y ∈ O → (y ∈ U ↔ y ∈ W))
    (a : Index X) : ∀ b : Index X, WellOrderingRel b a → ∀ n (x : X), x ∈ V n →
      ∀ O : TopologicalSpace.Opens X, x ∈ O → ∃ y ∈ V (n+1),
        y ∈ O ∧ y ∈ color F a (n+1) ∧ y ∉ color F b (n+1) := by
  induction a using (well X).induction
  rename_i a ih
  intro b hba n x hx O ho
  obtain ⟨y,hy,hyo,hyb⟩ := reach n (color F b (n+2)) x hx O ho
  refine ⟨y,hy,hyo,(mem_color F a (n+1) y).mpr ⟨b,hba,hyb⟩,?_⟩
  intro h
  obtain ⟨c,hcb,hyc⟩ := (mem_color F b (n+1) y).mp h
  obtain ⟨W,hyw,hw⟩ := agree (n+1) _ _ y hy hyb hyc
  obtain ⟨z,hz,hzw,hzb,hzc⟩ := ih b hba c hcb (n+1) y hy W hyw
  exact hzc ((hw z hz hzw).mp hzb)

end Tower

theorem no_tower {X : Type} [TopologicalSpace X] (V : ℕ → Set X)
    (F : ℕ → TopologicalSpace.Opens X → TopologicalSpace.Opens X)
    (hV : ∀ n, (V n).Nonempty)
    (reach : ∀ n (U : TopologicalSpace.Opens X) (x : X), x ∈ V n →
      ∀ O : TopologicalSpace.Opens X, x ∈ O → ∃ y ∈ V (n+1), y ∈ O ∧ y ∈ F (n+1) U)
    (agree : ∀ n (U W : TopologicalSpace.Opens X) (x : X), x ∈ V n →
      x ∈ F n U → x ∈ F n W → ∃ O : TopologicalSpace.Opens X,
        x ∈ O ∧ ∀ y ∈ V (n+1), y ∈ O → (y ∈ U ↔ y ∈ W)) :
    False := by
  obtain ⟨x,hx⟩ := hV 0
  have distinguish (a b : Tower.Index X) (h : WellOrderingRel b a) :
      Tower.color F a 1 ≠ Tower.color F b 1 := by
    obtain ⟨y,_,_,hya,hyb⟩ := Tower.distinct V F reach agree a b h 0 x hx ⊤
      (TopologicalSpace.Opens.mem_top x)
    exact fun e => hyb (e ▸ hya)
  apply Function.cantor_injective (fun a : Tower.Index X => Tower.color F a 1)
  intro a b hab
  exact Std.Trichotomous.trichotomous (r := WellOrderingRel) a b
    (fun h => distinguish b a h hab.symm) (fun h => distinguish a b h hab)

end Kuznetsov


namespace Kuznetsov
namespace Topology

variable {X : Type} [TopologicalSpace X]

abbrev Val (X : Type) [TopologicalSpace X] := ℕ → TopologicalSpace.Opens X

def patch (v : Val X) (U W : TopologicalSpace.Opens X) : Val X := fun i =>
  if i = 4 then U else if i = 5 then W else v i

def level (mark : ℕ → Region) (v : Val X) (n : ℕ) : Set X :=
  {x | x ∈ evalOpens v (mark (3*n)).pos ∧ x ∉ evalOpens v (mark (3*n)).neg}

noncomputable def test (mark : ℕ → Region) (v : Val X)
    (n : ℕ) (U : TopologicalSpace.Opens X) : TopologicalSpace.Opens X :=
  evalOpens (patch v U U) (colorTest mark n (.var 4))

theorem patch_same (v : Val X) (U W : TopologicalSpace.Opens X) :
    ∀ i, i < 4 → patch v U W i = v i := by
  intro i hi
  exact (if_neg (by omega : i ≠ 4)).trans (if_neg (by omega : i ≠ 5))

theorem test_eq {mark : ℕ → Region} (fixed : FixedMark mark) (v w : Val X)
    (hw : ∀ i, i < 4 → w i = v i) (n i : ℕ) :
    evalOpens w (colorTest mark n (.var i)) = test mark v n (w i) := by
  have em := fixed w (patch v (w i) (w i)) (fun k hk =>
    (hw k hk).trans (patch_same v (w i) (w i) k hk).symm)
  have ep : patch v (w i) (w i) 4 = w i := rfl
  simp only [test, colorTest, shade, evalOpens, (em _).1, (em _).2, ep]

theorem reaches {mark : ℕ → Region} (fixed : FixedMark mark)
    (ok : ∀ φ ∈ towerAx mark, ValidOnTopSpace X φ) (v : Val X)
    (n : ℕ) (U : TopologicalSpace.Opens X) (x : X) (hx : x ∈ level mark v n)
    (O : TopologicalSpace.Opens X) (ho : x ∈ O) :
    ∃ y ∈ level mark v (n+1), y ∈ O ∧ y ∈ test mark v (n+1) U := by
  let w := patch v U U
  have hw : ∀ i, i < 4 → w i = v i := patch_same v U U
  have em := fixed w v hw
  have ev := ok _ (show reachLaw mark n ∈ towerAx mark from ⟨n,.inl rfl⟩) w
  have eu : w 4 = U := rfl
  simp only [reachLaw,reachAx,evalOpens,test_eq fixed v w hw,(em _).1,(em _).2,eu,
    himp_eq_top_iff] at ev
  by_contra h
  apply hx.2
  apply SetLike.le_def.mp ev
  refine TopologicalSpace.Opens.mem_inf.mpr ⟨hx.1, TopologicalSpace.Opens.mem_himp.mpr ⟨O,?_,ho⟩⟩
  apply SetLike.le_def.mpr
  intro y hy
  obtain ⟨hyo,hy'⟩ := TopologicalSpace.Opens.mem_inf.mp hy
  obtain ⟨hyp,hyt⟩ := TopologicalSpace.Opens.mem_inf.mp hy'
  exact Classical.byContradiction fun hyn => h ⟨y,⟨hyp,hyn⟩,hyo,hyt⟩

theorem directs {mark : ℕ → Region} (fixed : FixedMark mark)
    (ok : ∀ φ ∈ towerAx mark, ValidOnTopSpace X φ) (v : Val X)
    (n : ℕ) (U W : TopologicalSpace.Opens X) (x : X) (hx : x ∈ level mark v n)
    (hu : x ∈ test mark v n U) (hw' : x ∈ test mark v n W) :
    ∃ O : TopologicalSpace.Opens X, x ∈ O ∧
      ∀ y ∈ level mark v (n+1), y ∈ O → y ∈ U → y ∈ W := by
  let w := patch v U W
  have hw : ∀ i, i < 4 → w i = v i := patch_same v U W
  have em := fixed w v hw
  have ev := ok _ (show agreeLaw mark n ∈ towerAx mark from ⟨n,.inr rfl⟩) w
  have eu : w 4 = U := rfl
  have ew : w 5 = W := rfl
  simp only [agreeLaw,agreeAx,evalOpens,test_eq fixed v w hw,(em _).1,(em _).2,eu,ew,
    himp_eq_top_iff] at ev
  have he := SetLike.le_def.mp ev
    (TopologicalSpace.Opens.mem_inf.mpr ⟨hx.1, TopologicalSpace.Opens.mem_inf.mpr ⟨hu,hw'⟩⟩)
  have h := (TopologicalSpace.Opens.mem_sup.mp he).resolve_left hx.2
  obtain ⟨O,ho,hxo⟩ := TopologicalSpace.Opens.mem_himp.mp h
  refine ⟨O,hxo,?_⟩
  intro y hy hyo hyu
  exact (TopologicalSpace.Opens.mem_sup.mp (SetLike.le_def.mp ho
    (TopologicalSpace.Opens.mem_inf.mpr ⟨hyo, TopologicalSpace.Opens.mem_inf.mpr
      ⟨hy.1,hyu⟩⟩))).resolve_left hy.2

theorem agrees {mark : ℕ → Region} (fixed : FixedMark mark)
    (ok : ∀ φ ∈ towerAx mark, ValidOnTopSpace X φ) (v : Val X)
    (n : ℕ) (U W : TopologicalSpace.Opens X) (x : X) (hx : x ∈ level mark v n)
    (hu : x ∈ test mark v n U) (hw' : x ∈ test mark v n W) :
    ∃ O : TopologicalSpace.Opens X, x ∈ O ∧
      ∀ y ∈ level mark v (n+1), y ∈ O → (y ∈ U ↔ y ∈ W) := by
  obtain ⟨O,hxo,hO⟩ := directs fixed ok v n U W x hx hu hw'
  obtain ⟨P,hxp,hP⟩ := directs fixed ok v n W U x hx hw' hu
  refine ⟨O ⊓ P,TopologicalSpace.Opens.mem_inf.mpr ⟨hxo,hxp⟩,?_⟩
  intro y hy hyi
  obtain ⟨hyo,hyp⟩ := TopologicalSpace.Opens.mem_inf.mp hyi
  exact ⟨hO y hy hyo, hP y hy hyp⟩

theorem invalid {mark : ℕ → Region} (fixed : FixedMark mark)
    (ok : ∀ φ ∈ towerAx mark, ValidOnTopSpace X φ) (v : Val X)
    (h0 : (level mark v 0).Nonempty) : False := by
  have hV : ∀ n, (level mark v n).Nonempty := by
    intro n
    induction n with
    | zero => exact h0
    | succ n ih =>
      obtain ⟨x,hx⟩ := ih
      obtain ⟨y,hy,_⟩ := reaches fixed ok v n ⊤ x hx ⊤ (TopologicalSpace.Opens.mem_top _)
      exact ⟨y,hy⟩
  exact no_tower (level mark v) (test mark v) hV (reaches fixed ok v) (agrees fixed ok v)

theorem validates {mark : ℕ → Region} (fixed : FixedMark mark)
    (ok : ∀ φ ∈ towerAx mark, ValidOnTopSpace X φ) :
    ValidOnTopSpace X (mark 0).absent := by
  intro v
  rw [Region.absent,evalOpens,himp_eq_top_iff]
  apply SetLike.le_def.mpr
  intro x hx
  exact Classical.byContradiction fun h => invalid fixed ok v ⟨x,hx,h⟩

end Topology

theorem tower_refutation (mark : ℕ → Region) (fixed : FixedMark mark)
    (h : ¬ IntDerives (towerAx mark) (mark 0).absent) : ¬ statementProp := by
  intro hp
  obtain ⟨X,t,ok,bad⟩ := hp _ _ h
  exact bad (Topology.validates fixed ok)

end Kuznetsov




namespace Kuznetsov

namespace Fixed

def Same (f : IntForm) : Prop :=
  ∀ (Y : Type) (_ : TopologicalSpace Y) (v w : ℕ → TopologicalSpace.Opens Y),
    (∀ i, i < 4 → v i = w i) → evalOpens v f = evalOpens w f

def Both (r : Region) : Prop := Same r.pos ∧ Same r.neg

variable {f g : IntForm} {r : Region}

theorem bottom : Same .bot := fun _ _ _ _ _ => rfl

theorem Same.imp (hf : Same f) (hg : Same g) : Same (.imp f g) :=
  fun X t v w h => congrArg₂ (· ⇨ ·) (hf X t v w h) (hg X t v w h)

theorem Same.meet (hf : Same f) (hg : Same g) : Same (.and f g) :=
  fun X t v w h => congrArg₂ (· ⊓ ·) (hf X t v w h) (hg X t v w h)

theorem Same.join (hf : Same f) (hg : Same g) : Same (.or f g) :=
  fun X t v w h => congrArg₂ (· ⊔ ·) (hf X t v w h) (hg X t v w h)

theorem yes : Same yesF := bottom.imp bottom

theorem Both.absent (hr : Both r) : Same r.absent := hr.1.imp hr.2

theorem every {t : Fin 4 → IntForm} (h : ∀ i, Same (t i)) : Same (all4 t) :=
  ((h 0).meet (h 1)).meet ((h 2).meet (h 3))

theorem any {t : Fin 4 → IntForm} (h : ∀ i, Same (t i)) : Same (any4 t) :=
  ((h 0).join (h 1)).join ((h 2).join (h 3))

theorem marked (i : Fin 4) : Both (flag i) :=
  ⟨fun _ _ _ _ h => h i.val i.isLt, bottom⟩

theorem select (t : Fin 4 → Region) (take : Fin 4 → Bool) (h : ∀ i, Both (t i)) :
    Both (select4 t take) := by
  unfold Both select4
  constructor
  · apply every (t := fun i => if take i then yesF else (t i).absent)
    intro i
    split
    · exact yes
    · exact (h i).absent
  · apply any (t := fun i => if take i then (t i).absent else .bot)
    intro i
    split
    · exact (h i).absent
    · exact bottom

theorem grid (n : ℕ) (i : Fin 4) : Both (gridRegion n i) := by
  induction n generalizing i with
  | zero => exact marked i
  | succ n ih => exact select _ _ ih

theorem pin (n : ℕ) : Both (pinRegion n) := select _ _ (grid n)

theorem pairwise : Same pairwiseF := by
  apply every
  intro i
  apply every
  intro j
  split
  · exact yes
  · exact ((marked i).1.meet (marked j).1).imp bottom

theorem hidden : Same hiddenF := any (fun i => (marked i).absent)

theorem earlier : ∀ k, Same (noEarlier k)
  | 0 => yes
  | k+1 => (earlier k).meet (pin (k+1)).absent

theorem fixed (k : ℕ) : Both (marks k) :=
  ⟨pairwise.meet (earlier k), hidden.join ((pin 0).absent.join (pin (k+1)).absent)⟩

end Fixed

theorem marks_fixed : FixedMark marks :=
  fun v w h k => ⟨(Fixed.fixed k).1 _ _ v w h, (Fixed.fixed k).2 _ _ v w h⟩

end Kuznetsov




theorem disproof : ¬ statementProp :=
  Kuznetsov.tower_refutation Kuznetsov.marks Kuznetsov.marks_fixed Kuznetsov.marks_underivable
