-- SPDX-License-Identifier: Apache-2.0
import Mathlib.Data.Fin.Basic
import Mathlib.Data.Fintype.Basic
import Mathlib.Order.Lattice.Nat
import Mathlib.Tactic.Linarith
import Mathlib.Tactic.Ring
import SwarmProofs.Chains.KRW.Defs.V1

/-!
# Master Reduction Verification: Post-Dec-2026 Surviving KRW Program (`SIZE(n²) ⊄ NC¹`)

Zero-`sorry` Lean 4 kernel verification for Track 2:
1. `krw_asym_implies_self : KRWAsymWeak → KRWSelfWeak`.
2. `krw_asym_and_shannon_imply_exist_inner_mux : KRWAsymWeak → ShannonFormulaDepthLB → KRWExistInnerMux`.
3. `univ_iter_comp_circuit_upper : UnivIterCompCircuitUpper` (explicit constructive `B₂` MUX-tree
   circuit compiler for `univIteratedComp b r` of size `≤ 6 · b^(r - 1) · 2^b + 1`).
4. `krw_self_and_shannon_imply_size_n2_not_nc1 : ShannonFormulaDepthLB → KRWSelfWeak → SizeN2NotInNC1`
   via the exact zero-log parameterization `b = 2^(2s)`, `r = 2^s`, `N = 2^b + b^r`!
-/

/-! ### Part 1: De Morgan Formula Existence, Restriction & Reindexing Monotonicity -/

private def liftFormula {n : ℕ} : DMFormula n → DMFormula (n + 1)
  | .const b => .const b
  | .lit i neg => .lit i.succ neg
  | .and l r => .and (liftFormula l) (liftFormula r)
  | .or l r => .or (liftFormula l) (liftFormula r)

private lemma evalDMFormula_lift {n : ℕ} (φ : DMFormula n) (x : Fin (n + 1) → Bool) :
    evalDMFormula (liftFormula φ) x = evalDMFormula φ (fun i => x i.succ) := by
  induction φ with
  | const b => rfl
  | lit i neg => rfl
  | and l r ihl ihr => simp [liftFormula, evalDMFormula, ihl, ihr]
  | or l r ihl ihr => simp [liftFormula, evalDMFormula, ihl, ihr]

private lemma exists_dmFormula : ∀ {n : ℕ} (f : (Fin n → Bool) → Bool),
    ∃ φ : DMFormula n, evalDMFormula φ = f
  | 0, f => by
      refine ⟨.const (f Fin.elim0), ?_⟩
      funext x
      have hx : x = Fin.elim0 := funext fun i => i.elim0
      rw [hx]
      rfl
  | n + 1, f => by
      let fT : (Fin n → Bool) → Bool := fun x => f (Fin.cons true x)
      let fF : (Fin n → Bool) → Bool := fun x => f (Fin.cons false x)
      obtain ⟨φT, hT⟩ := exists_dmFormula fT
      obtain ⟨φF, hF⟩ := exists_dmFormula fF
      refine ⟨.or (.and (.lit 0 false) (liftFormula φT)) (.and (.lit 0 true) (liftFormula φF)), ?_⟩
      funext x
      have hx : x = Fin.cons (x 0) (fun i => x i.succ) := by
        funext i
        cases i using Fin.cases <;> rfl
      simp only [evalDMFormula, evalDMFormula_lift, hT, hF]
      cases h0 : x 0
      · simp only [Bool.false_eq_true, ↓reduceIte, Bool.not_false, Bool.false_and,
          Bool.true_and, Bool.false_or]
        conv_rhs => rw [hx, h0]
      · simp only [Bool.false_eq_true, ↓reduceIte, Bool.not_true, Bool.true_and,
          Bool.false_and, Bool.or_false]
        conv_rhs => rw [hx, h0]

private lemma dmDepthOf_nonempty {n : ℕ} (f : (Fin n → Bool) → Bool) :
    { d : ℕ | ∃ φ : DMFormula n, evalDMFormula φ = f ∧ dmDepth φ ≤ d }.Nonempty := by
  obtain ⟨φ, hφ⟩ := exists_dmFormula f
  exact ⟨dmDepth φ, φ, hφ, le_refl _⟩

private lemma exists_optimal_dmFormula {n : ℕ} (f : (Fin n → Bool) → Bool) :
    ∃ φ : DMFormula n, evalDMFormula φ = f ∧ dmDepth φ ≤ dmDepthOf f :=
  Nat.sInf_mem (dmDepthOf_nonempty f)

private lemma dmDepthOf_le_of_formula {n : ℕ} {f : (Fin n → Bool) → Bool}
    (φ : DMFormula n) (heval : evalDMFormula φ = f) : dmDepthOf f ≤ dmDepth φ :=
  Nat.sInf_le ⟨φ, heval, le_refl _⟩

private def reindexFormula {n m : ℕ} (σ : Fin n → Fin m) : DMFormula n → DMFormula m
  | .const b => .const b
  | .lit i neg => .lit (σ i) neg
  | .and l r => .and (reindexFormula σ l) (reindexFormula σ r)
  | .or l r => .or (reindexFormula σ l) (reindexFormula σ r)

private lemma dmDepth_reindexFormula {n m : ℕ} (σ : Fin n → Fin m) (φ : DMFormula n) :
    dmDepth (reindexFormula σ φ) = dmDepth φ := by
  induction φ with
  | const b => rfl
  | lit i neg => rfl
  | and l r ihl ihr => simp [reindexFormula, dmDepth, ihl, ihr]
  | or l r ihl ihr => simp [reindexFormula, dmDepth, ihl, ihr]

private lemma evalDMFormula_reindexFormula {n m : ℕ} (σ : Fin n → Fin m)
    (φ : DMFormula n) (x : Fin m → Bool) :
    evalDMFormula (reindexFormula σ φ) x = evalDMFormula φ (fun i => x (σ i)) := by
  induction φ with
  | const b => rfl
  | lit i neg => rfl
  | and l r ihl ihr => simp [reindexFormula, evalDMFormula, ihl, ihr]
  | or l r ihl ihr => simp [reindexFormula, evalDMFormula, ihl, ihr]

private lemma dmDepthOf_reindex_le {n m : ℕ} (σ : Fin n → Fin m)
    (f : (Fin n → Bool) → Bool) :
    dmDepthOf (fun x : Fin m → Bool => f (fun i => x (σ i))) ≤ dmDepthOf f := by
  obtain ⟨φ, hφ, hd⟩ := exists_optimal_dmFormula f
  have heval : evalDMFormula (reindexFormula σ φ) = (fun x => f (fun i => x (σ i))) := by
    funext x
    rw [evalDMFormula_reindexFormula, hφ]
  calc
    dmDepthOf (fun x => f (fun i => x (σ i)))
        ≤ dmDepth (reindexFormula σ φ) := dmDepthOf_le_of_formula _ heval
    _ = dmDepth φ := dmDepth_reindexFormula σ φ
    _ ≤ dmDepthOf f := hd

private lemma dmDepthOf_cast_eq {n m : ℕ} (h : n = m) (f : (Fin n → Bool) → Bool) :
    dmDepthOf (fun x : Fin m → Bool => f (fun i => x (Fin.cast h i))) = dmDepthOf f := by
  subst h
  rfl

private def restrictUnivFormula (b r : ℕ) (tt : Fin (2 ^ b) → Bool) :
    DMFormula (2 ^ b + b ^ r) → DMFormula (b ^ r)
  | .const c => .const c
  | .lit i neg =>
      if h : i.val < 2 ^ b then
        .const (if neg then !(tt ⟨i.val, h⟩) else tt ⟨i.val, h⟩)
      else
        .lit ⟨i.val - 2 ^ b, by omega⟩ neg
  | .and l1 r1 => .and (restrictUnivFormula b r tt l1) (restrictUnivFormula b r tt r1)
  | .or l1 r1 => .or (restrictUnivFormula b r tt l1) (restrictUnivFormula b r tt r1)

private lemma dmDepth_restrictUnivFormula (b r : ℕ) (tt : Fin (2 ^ b) → Bool)
    (φ : DMFormula (2 ^ b + b ^ r)) :
    dmDepth (restrictUnivFormula b r tt φ) ≤ dmDepth φ := by
  induction φ with
  | const c => simp [restrictUnivFormula, dmDepth]
  | lit i neg =>
      simp only [restrictUnivFormula]
      split_ifs <;> simp [dmDepth]
  | and l r ihl ihr =>
      simp only [restrictUnivFormula, dmDepth]
      omega
  | or l r ihl ihr =>
      simp only [restrictUnivFormula, dmDepth]
      omega

private def combineTT (b r : ℕ) (tt : Fin (2 ^ b) → Bool) (x : Fin (b ^ r) → Bool) :
    Fin (2 ^ b + b ^ r) → Bool :=
  fun i =>
    if h : i.val < 2 ^ b then tt ⟨i.val, h⟩ else x ⟨i.val - 2 ^ b, by omega⟩

private lemma evalDMFormula_restrictUnivFormula (b r : ℕ) (tt : Fin (2 ^ b) → Bool)
    (φ : DMFormula (2 ^ b + b ^ r)) (x : Fin (b ^ r) → Bool) :
    evalDMFormula (restrictUnivFormula b r tt φ) x = evalDMFormula φ (combineTT b r tt x) := by
  induction φ with
  | const c => rfl
  | lit i neg =>
      by_cases h : i.val < 2 ^ b
      · cases neg <;> simp [restrictUnivFormula, evalDMFormula, combineTT, h]
      · cases neg <;> simp [restrictUnivFormula, evalDMFormula, combineTT, h]
  | and l r ihl ihr => simp [restrictUnivFormula, evalDMFormula, ihl, ihr]
  | or l r ihl ihr => simp [restrictUnivFormula, evalDMFormula, ihl, ihr]

private lemma univIteratedComp_combineTT (b r : ℕ) (tt : Fin (2 ^ b) → Bool)
    (x : Fin (b ^ r) → Bool) :
    univIteratedComp b r (combineTT b r tt x) = iterSelfComp b (truthTableFunc b tt) r x := by
  unfold univIteratedComp combineTT
  have htt : (fun i : Fin (2 ^ b) =>
      if h : i.val < 2 ^ b then tt ⟨i.val, h⟩
      else x ⟨i.val - 2 ^ b, by omega⟩) = tt := by
    funext i
    simp [i.isLt]
  have hx : (fun j : Fin (b ^ r) =>
      if h : 2 ^ b + j.val < 2 ^ b then tt ⟨2 ^ b + j.val, h⟩
      else x ⟨2 ^ b + j.val - 2 ^ b, by omega⟩) = x := by
    funext j
    have hnot : ¬ (2 ^ b + j.val < 2 ^ b) := by omega
    simp [hnot]
  simp only [htt, hx]

private lemma dmDepthOf_iter_le_univ (b r : ℕ) (tt : Fin (2 ^ b) → Bool) :
    dmDepthOf (iterSelfComp b (truthTableFunc b tt) r) ≤ dmDepthOf (univIteratedComp b r) := by
  obtain ⟨φ, hφ, hd⟩ := exists_optimal_dmFormula (univIteratedComp b r)
  have heval : evalDMFormula (restrictUnivFormula b r tt φ) =
      iterSelfComp b (truthTableFunc b tt) r := by
    funext x
    rw [evalDMFormula_restrictUnivFormula, hφ, univIteratedComp_combineTT]
  exact le_trans (dmDepthOf_le_of_formula _ heval)
    (le_trans (dmDepth_restrictUnivFormula b r tt φ) hd)

private def funcToTT (b : ℕ) (f : (Fin b → Bool) → Bool) : Fin (2 ^ b) → Bool :=
  fun i => f (fun j : Fin b => (i.val / 2 ^ j.val) % 2 == 1)

private lemma truthTableFunc_funcToTT (b : ℕ) (f : (Fin b → Bool) → Bool) :
    truthTableFunc b (funcToTT b f) = f := by
  funext x
  unfold truthTableFunc funcToTT
  congr 1
  funext j
  have hrec : ∀ {m : ℕ} (v : Fin m → Bool) (i : Fin m),
      ((bitsToNat v / 2 ^ i.val) % 2 == 1) = v i := by
    intro m v
    induction m with
    | zero => intro i; exact i.elim0
    | succ m ih =>
      intro i
      cases i using Fin.cases with
      | zero =>
        simp only [bitsToNat, Fin.val_zero, pow_zero, Nat.div_one]
        have hz : v 0 = v ⟨0, Nat.zero_lt_succ m⟩ := rfl
        rw [hz]
        cases hv : v ⟨0, Nat.zero_lt_succ m⟩ <;> simp [Nat.add_mul_mod_self_left]
      | succ j =>
        simp only [bitsToNat, Fin.val_succ]
        have hdiv : ((if v ⟨0, Nat.zero_lt_succ m⟩ = true then 1 else 0) +
            2 * bitsToNat (fun i : Fin m => v ⟨i.val + 1, Nat.succ_lt_succ i.isLt⟩)) / 2 ^ (j.val + 1) =
            bitsToNat (fun i : Fin m => v ⟨i.val + 1, Nat.succ_lt_succ i.isLt⟩) / 2 ^ j.val := by
          rw [Nat.pow_succ', ← Nat.div_div_eq_div_mul]
          have hstep : ((if v ⟨0, Nat.zero_lt_succ m⟩ = true then 1 else 0) +
              2 * bitsToNat (fun i : Fin m => v ⟨i.val + 1, Nat.succ_lt_succ i.isLt⟩)) / 2 =
              bitsToNat (fun i : Fin m => v ⟨i.val + 1, Nat.succ_lt_succ i.isLt⟩) := by
            cases v ⟨0, Nat.zero_lt_succ m⟩
            · simp
            · simp; omega
          rw [hstep]
        rw [hdiv]
        exact ih (fun i => v ⟨i.val + 1, Nat.succ_lt_succ i.isLt⟩) j
  exact hrec x j

/-! ### Part 2: Strict Associativity & Iterated Self-Composition Depth Lower Bound -/

private lemma compFunc_nonConst {n m : ℕ} {f : (Fin n → Bool) → Bool}
    {g : (Fin m → Bool) → Bool} (hf : NonConst f) (hg : NonConst g) :
    NonConst (compFunc f g) := by
  rcases hf with ⟨⟨xf1, hxf1⟩, ⟨xf0, hxf0⟩⟩
  rcases hg with ⟨⟨xg1, hxg1⟩, ⟨xg0, hxg0⟩⟩
  have hrealize : ∀ a : Fin n → Bool,
      ∃ z : Fin (n * m) → Bool, compFunc f g z = f a := by
    intro a
    by_cases hm : m = 0
    · subst hm
      have h0 : xg1 = xg0 := funext fun j => j.elim0
      rw [h0, hxg0] at hxg1
      exact absurd hxg1 (by decide)
    · have hm_pos : 0 < m := Nat.pos_of_ne_zero hm
      refine ⟨fun idx =>
        let q := idx.val / m
        let r := idx.val % m
        if hq : q < n then
          if a ⟨q, hq⟩ then xg1 ⟨r, Nat.mod_lt _ hm_pos⟩ else xg0 ⟨r, Nat.mod_lt _ hm_pos⟩
        else false, ?_⟩
      unfold compFunc
      congr 1
      funext i
      have hblock : (fun j : Fin m =>
          let idx := blockIdx i j
          let q := idx.val / m
          let r := idx.val % m
          if hq : q < n then
            if a ⟨q, hq⟩ then xg1 ⟨r, Nat.mod_lt _ hm_pos⟩ else xg0 ⟨r, Nat.mod_lt _ hm_pos⟩
          else false) = if a i then xg1 else xg0 := by
        funext j
        have hq_eq : (blockIdx i j).val / m = i.val := by
          unfold blockIdx
          simp only
          rw [Nat.mul_comm, Nat.mul_add_div hm_pos, Nat.div_eq_of_lt j.isLt, Nat.add_zero]
        have hr_eq : (blockIdx i j).val % m = j.val := by
          unfold blockIdx
          simp only
          rw [Nat.mul_comm, Nat.mul_add_mod, Nat.mod_eq_of_lt j.isLt]
        simp only [hq_eq, hr_eq, i.isLt, ↓reduceDIte, Fin.eta]
        cases a i <;> rfl
      rw [hblock]
      cases h : a i <;> simp [hxg0, hxg1]
  obtain ⟨z1, hz1⟩ := hrealize xf1
  obtain ⟨z0, hz0⟩ := hrealize xf0
  exact ⟨⟨z1, hz1.trans hxf1⟩, ⟨z0, hz0.trans hxf0⟩⟩

private lemma iterSelfComp_one_eq (b : ℕ) (f : (Fin b → Bool) → Bool) (z : Fin (b ^ 1) → Bool) :
    iterSelfComp b f 1 z = f (fun j : Fin b => z (Fin.cast (pow_one b).symm j)) := by
  change f (fun j : Fin b => z ⟨0 * b + j.val, _⟩) = _
  congr 1
  funext j
  apply congrArg z
  apply Fin.ext
  simp

private lemma iterSelfComp_nonConst (b : ℕ) {f : (Fin b → Bool) → Bool} (hf : NonConst f) :
    ∀ r : ℕ, 1 ≤ r → NonConst (iterSelfComp b f r) := by
  intro r hr
  induction r with
  | zero => omega
  | succ r ih =>
      by_cases hr0 : r = 0
      · subst hr0
        rcases hf with ⟨⟨x1, hx1⟩, ⟨x0, hx0⟩⟩
        refine ⟨⟨fun i => x1 (Fin.cast (pow_one b) i), ?_⟩,
                ⟨fun i => x0 (Fin.cast (pow_one b) i), ?_⟩⟩
        · rw [iterSelfComp_one_eq]; exact hx1
        · rw [iterSelfComp_one_eq]; exact hx0
      · exact compFunc_nonConst (ih (by omega)) hf

private lemma iterSelfComp_add (b : ℕ) (f : (Fin b → Bool) → Bool) (r₁ r₂ : ℕ)
    (z : Fin (b ^ (r₁ + r₂)) → Bool) :
    iterSelfComp b f (r₁ + r₂) z =
      compFunc (iterSelfComp b f r₁) (iterSelfComp b f r₂)
        (fun idx => z (Fin.cast (Nat.pow_add b r₁ r₂).symm idx)) := by
  induction r₂ with
  | zero =>
      simp only [Nat.add_zero]
      change iterSelfComp b f r₁ z = iterSelfComp b f r₁ (fun i => z (Fin.cast _ ⟨i.val * 1 + 0, _⟩))
      congr 1
      funext i
      apply congrArg z
      apply Fin.ext
      simp only [Fin.val_cast, mul_one, add_zero]
  | succ r₂ ih =>
      change iterSelfComp b f ((r₁ + r₂) + 1) z = _
      simp only [iterSelfComp, compFunc]
      rw [ih]
      unfold compFunc
      congr 1
      funext i
      congr 1
      funext j
      dsimp only
      congr 1
      funext t
      apply congrArg z
      apply Fin.ext
      simp only [blockIdx, Fin.val_cast]
      have hpow : b ^ (r₂ + 1) = b ^ r₂ * b := Nat.pow_succ b r₂
      rw [hpow]
      ring

private lemma dmDepthOf_iterSelfComp_one (b : ℕ) (f : (Fin b → Bool) → Bool) :
    dmDepthOf (iterSelfComp b f 1) = dmDepthOf f := by
  have heq : iterSelfComp b f 1 =
      (fun z : Fin (b ^ 1) → Bool => f (fun j => z (Fin.cast (pow_one b).symm j))) := by
    funext z
    exact iterSelfComp_one_eq b f z
  rw [heq]
  exact dmDepthOf_cast_eq (pow_one b).symm f

private lemma dmDepthOf_iterSelfComp_double (b : ℕ) (f : (Fin b → Bool) → Bool) (r : ℕ) :
    dmDepthOf (iterSelfComp b f (r + r)) =
      dmDepthOf (compFunc (iterSelfComp b f r) (iterSelfComp b f r)) := by
  have heq : iterSelfComp b f (r + r) =
      (fun z : Fin (b ^ (r + r)) → Bool =>
        compFunc (iterSelfComp b f r) (iterSelfComp b f r)
          (fun idx => z (Fin.cast (Nat.pow_add b r r).symm idx))) := by
    funext z
    exact iterSelfComp_add b f r r z
  rw [heq]
  exact dmDepthOf_cast_eq (Nat.pow_add b r r).symm _

private lemma krw_self_iterate (k c : ℕ)
    (hStep : ∀ (n : ℕ) (g : (Fin n → Bool) → Bool), NonConst g →
      (k + 1) * dmDepthOf g ≤ k * dmDepthOf (compFunc g g) + c)
    (b : ℕ) (f : (Fin b → Bool) → Bool) (hf : NonConst f) :
    ∀ s : ℕ,
      (k + 1) ^ s * dmDepthOf f + k ^ s * c ≤
        k ^ s * dmDepthOf (iterSelfComp b f (2 ^ s)) + (k + 1) ^ s * c := by
  intro s
  induction s with
  | zero =>
      simp only [pow_zero, one_mul]
      have h20 : (2 ^ 0 : ℕ) = 1 := rfl
      rw [h20, dmDepthOf_iterSelfComp_one]
  | succ s ih =>
      have h2s_pos : 1 ≤ 2 ^ s := Nat.one_le_two_pow
      have hnc : NonConst (iterSelfComp b f (2 ^ s)) :=
        iterSelfComp_nonConst b hf (2 ^ s) h2s_pos
      have hs := hStep (b ^ (2 ^ s)) (iterSelfComp b f (2 ^ s)) hnc
      have hdouble : 2 ^ (s + 1) = 2 ^ s + 2 ^ s := by ring
      rw [hdouble, dmDepthOf_iterSelfComp_double]
      have h1 : (k + 1) ^ (s + 1) * dmDepthOf f + (k + 1) * (k ^ s * c) ≤
          (k + 1) * (k ^ s * dmDepthOf (iterSelfComp b f (2 ^ s))) + (k + 1) ^ (s + 1) * c := by
        have hmul := Nat.mul_le_mul_left (k + 1) ih
        have hl : (k + 1) * ((k + 1) ^ s * dmDepthOf f + k ^ s * c) =
            (k + 1) ^ (s + 1) * dmDepthOf f + (k + 1) * (k ^ s * c) := by ring
        have hr : (k + 1) * (k ^ s * dmDepthOf (iterSelfComp b f (2 ^ s)) + (k + 1) ^ s * c) =
            (k + 1) * (k ^ s * dmDepthOf (iterSelfComp b f (2 ^ s))) + (k + 1) ^ (s + 1) * c := by
          ring
        linarith
      have h2 : (k + 1) * (k ^ s * dmDepthOf (iterSelfComp b f (2 ^ s))) ≤
          k ^ (s + 1) * dmDepthOf (compFunc (iterSelfComp b f (2 ^ s)) (iterSelfComp b f (2 ^ s))) +
            k ^ s * c := by
        have hmul := Nat.mul_le_mul_left (k ^ s) hs
        have hl : k ^ s * ((k + 1) * dmDepthOf (iterSelfComp b f (2 ^ s))) =
            (k + 1) * (k ^ s * dmDepthOf (iterSelfComp b f (2 ^ s))) := by ring
        have hr : k ^ s * (k * dmDepthOf (compFunc (iterSelfComp b f (2 ^ s))
            (iterSelfComp b f (2 ^ s))) + c) =
            k ^ (s + 1) * dmDepthOf (compFunc (iterSelfComp b f (2 ^ s))
              (iterSelfComp b f (2 ^ s))) + k ^ s * c := by ring
        linarith
      have hsplit : (k + 1) * (k ^ s * c) = k ^ (s + 1) * c + k ^ s * c := by ring
      linarith

/-! ### Part 3: Constructive `B₂` MUX-Tree Circuit Compiler (`UnivIterCompCircuitUpper`) -/

private def dummyGate : Gate := { in1 := 0, in2 := 0, op := fun _ _ => false }

private def listToGates (gs : List Gate) (k : ℕ) : Gate :=
  gs.getD k dummyGate

private lemma evalWires_congr (n : ℕ) (g₁ g₂ : ℕ → Gate) (x : ℕ → Bool) (k : ℕ)
    (h : ∀ j < k, g₁ j = g₂ j) :
    evalWires n g₁ x k = evalWires n g₂ x k := by
  induction k with
  | zero => rfl
  | succ k ih =>
      simp only [evalWires]
      rw [ih (fun j hj => h j (Nat.lt_succ_of_lt hj)), h k (Nat.lt_succ_self k)]

private lemma evalWires_preserve (n : ℕ) (gates : ℕ → Gate) (x : ℕ → Bool)
    {k₁ k₂ i : ℕ} (hle : k₁ ≤ k₂) (hi : i < n + k₁) :
    evalWires n gates x k₂ i = evalWires n gates x k₁ i := by
  induction hle with
  | refl => rfl
  | @step m hle ih =>
      simp only [evalWires]
      have hm : k₁ ≤ m := hle
      have hne : i ≠ n + m := by omega
      simp [hne, ih]

private lemma listToGates_append_left (gs₁ gs₂ : List Gate) {k : ℕ} (hk : k < gs₁.length) :
    listToGates (gs₁ ++ gs₂) k = listToGates gs₁ k := by
  unfold listToGates
  simp [List.getD_eq_getElem?_getD, List.getElem?_append_left hk]

private lemma evalWires_append_preserve (n : ℕ) (gs₁ gs₂ : List Gate) (x : ℕ → Bool)
    {i : ℕ} (hi : i < n + gs₁.length) :
    evalWires n (listToGates (gs₁ ++ gs₂)) x (gs₁ ++ gs₂).length i =
      evalWires n (listToGates gs₁) x gs₁.length i := by
  rw [evalWires_preserve n (listToGates (gs₁ ++ gs₂)) x (by simp) hi]
  rw [evalWires_congr n (listToGates (gs₁ ++ gs₂)) (listToGates gs₁) x gs₁.length
    (fun j hj => listToGates_append_left gs₁ gs₂ hj)]

private lemma evalWires_snoc_last (n : ℕ) (gs : List Gate) (g : Gate) (x : ℕ → Bool)
    (h1 : g.in1 < n + gs.length) (h2 : g.in2 < n + gs.length) :
    evalWires n (listToGates (gs ++ [g])) x (gs ++ [g]).length (n + gs.length) =
      g.op (evalWires n (listToGates gs) x gs.length g.in1)
           (evalWires n (listToGates gs) x gs.length g.in2) := by
  have hlen : (gs ++ [g]).length = gs.length + 1 := by simp
  rw [hlen]
  simp only [evalWires, ↓reduceIte]
  have hgl : listToGates (gs ++ [g]) gs.length = g := by
    unfold listToGates
    simp [List.getD_eq_getElem?_getD]
  rw [hgl, evalWires_congr n (listToGates (gs ++ [g])) (listToGates gs) x gs.length
    (fun j hj => listToGates_append_left gs [g] hj)]
  rw [Nat.mod_eq_of_lt h1, Nat.mod_eq_of_lt h2]

private def appendMux (n : ℕ) : (b : ℕ) → (Fin (2 ^ b) → ℕ) → (Fin b → ℕ) →
    List Gate → List Gate × ℕ
  | 0, ttW, _, gs => (gs, ttW ⟨0, by decide⟩)
  | b + 1, ttW, selW, gs =>
      let evenW : Fin (2 ^ b) → ℕ := fun m => ttW ⟨2 * m.val, by
        have hm := m.isLt; have hpow : 2 ^ (b + 1) = 2 * 2 ^ b := Nat.pow_succ'; omega⟩
      let oddW : Fin (2 ^ b) → ℕ := fun m => ttW ⟨2 * m.val + 1, by
        have hm := m.isLt; have hpow : 2 ^ (b + 1) = 2 * 2 ^ b := Nat.pow_succ'; omega⟩
      let restSel : Fin b → ℕ := fun i => selW ⟨i.val + 1, Nat.succ_lt_succ i.isLt⟩
      let (gs1, wEven) := appendMux n b evenW restSel gs
      let (gs2, wOdd) := appendMux n b oddW restSel gs1
      let s0 := selW ⟨0, Nat.zero_lt_succ b⟩
      let wA := n + gs2.length
      let gA : Gate := { in1 := wEven, in2 := s0, op := fun a s => a && !s }
      let wB := n + gs2.length + 1
      let gB : Gate := { in1 := wOdd, in2 := s0, op := fun a s => a && s }
      let gOr : Gate := { in1 := wA, in2 := wB, op := fun a c => a || c }
      (gs2 ++ [gA, gB, gOr], n + gs2.length + 2)

private lemma appendMux_spec (n : ℕ) :
    ∀ (b : ℕ) (ttW : Fin (2 ^ b) → ℕ) (selW : Fin b → ℕ) (gs : List Gate),
      (∀ m, ttW m < n + gs.length) →
      (∀ i, selW i < n + gs.length) →
      ∃ (delta : List Gate),
        (appendMux n b ttW selW gs).1 = gs ++ delta ∧
        delta.length = 3 * (2 ^ b - 1) ∧
        (appendMux n b ttW selW gs).2 < n + (appendMux n b ttW selW gs).1.length ∧
        ∀ (x : ℕ → Bool),
          let res := appendMux n b ttW selW gs
          let env0 := evalWires n (listToGates gs) x gs.length
          evalWires n (listToGates res.1) x res.1.length res.2 =
            env0 (ttW ⟨bitsToNat (fun i => env0 (selW i)), bitsToNat_lt _⟩)
  | 0, ttW, selW, gs, htt, _ => by
      refine ⟨[], by simp [appendMux], by simp, by simpa [appendMux] using htt ⟨0, by decide⟩, ?_⟩
      intro x
      simp [appendMux, bitsToNat]
  | b + 1, ttW, selW, gs, htt, hsel => by
      let evenW : Fin (2 ^ b) → ℕ := fun m => ttW ⟨2 * m.val, by
        have hm := m.isLt; have hpow : 2 ^ (b + 1) = 2 * 2 ^ b := Nat.pow_succ'; omega⟩
      let oddW : Fin (2 ^ b) → ℕ := fun m => ttW ⟨2 * m.val + 1, by
        have hm := m.isLt; have hpow : 2 ^ (b + 1) = 2 * 2 ^ b := Nat.pow_succ'; omega⟩
      let restSel : Fin b → ℕ := fun i => selW ⟨i.val + 1, Nat.succ_lt_succ i.isLt⟩
      obtain ⟨d1, hd1_eq, hd1_len, hwE_lt, hwE_val⟩ :=
        appendMux_spec n b evenW restSel gs (fun m => htt _) (fun i => hsel _)
      set gs1 := (appendMux n b evenW restSel gs).1
      set wEven := (appendMux n b evenW restSel gs).2
      have hlen1 : gs.length ≤ gs1.length := by rw [hd1_eq]; simp
      obtain ⟨d2, hd2_eq, hd2_len, hwO_lt, hwO_val⟩ :=
        appendMux_spec n b oddW restSel gs1
          (fun m => lt_of_lt_of_le (htt _) (Nat.add_le_add_left hlen1 n))
          (fun i => lt_of_lt_of_le (hsel _) (Nat.add_le_add_left hlen1 n))
      set gs2 := (appendMux n b oddW restSel gs1).1
      set wOdd := (appendMux n b oddW restSel gs1).2
      have hlen2 : gs1.length ≤ gs2.length := by rw [hd2_eq]; simp
      set s0 := selW ⟨0, Nat.zero_lt_succ b⟩
      set gA : Gate := { in1 := wEven, in2 := s0, op := fun a s => a && !s }
      set gB : Gate := { in1 := wOdd, in2 := s0, op := fun a s => a && s }
      set gOr : Gate := { in1 := n + gs2.length, in2 := n + gs2.length + 1, op := fun a c => a || c }
      have hres1 : (appendMux n (b + 1) ttW selW gs).1 = gs2 ++ [gA, gB, gOr] := rfl
      have hres2 : (appendMux n (b + 1) ttW selW gs).2 = n + gs2.length + 2 := rfl
      refine ⟨d1 ++ d2 ++ [gA, gB, gOr], ?_, ?_, ?_, ?_⟩
      · rw [hres1, hd2_eq, hd1_eq]; simp [List.append_assoc]
      · simp only [List.length_append, List.length_cons, List.length_nil, hd1_len, hd2_len]
        have hpow : 2 ^ (b + 1) = 2 * 2 ^ b := Nat.pow_succ'
        have hpos : 1 ≤ 2 ^ b := Nat.one_le_two_pow
        omega
      · rw [hres1, hres2]; simp; omega
      · intro x
        dsimp only
        rw [hres1, hres2]
        have hgsA_eq : gs2 ++ [gA, gB, gOr] = ((gs2 ++ [gA]) ++ [gB]) ++ [gOr] := by simp
        rw [hgsA_eq]
        have hwEven_lt2 : wEven < n + gs2.length := lt_of_lt_of_le hwE_lt (Nat.add_le_add_left hlen2 n)
        have hs0_lt2 : s0 < n + gs2.length :=
          lt_of_lt_of_le (hsel ⟨0, Nat.zero_lt_succ b⟩) (Nat.add_le_add_left (le_trans hlen1 hlen2) n)
        have hval_Or := evalWires_snoc_last n ((gs2 ++ [gA]) ++ [gB]) gOr x
          (by simp [gOr]) (by simp [gOr]; omega)
        have hlen_AB : ((gs2 ++ [gA]) ++ [gB]).length = gs2.length + 2 := by simp
        rw [hlen_AB] at hval_Or
        have hidx_eq : n + (gs2.length + 2) = n + gs2.length + 2 := by omega
        rw [hidx_eq] at hval_Or
        rw [hval_Or]
        have hval_A_in_AB :
            evalWires n (listToGates ((gs2 ++ [gA]) ++ [gB])) x ((gs2 ++ [gA]) ++ [gB]).length
              (n + gs2.length) =
            evalWires n (listToGates (gs2 ++ [gA])) x (gs2 ++ [gA]).length (n + gs2.length) :=
          evalWires_append_preserve n (gs2 ++ [gA]) [gB] x (by simp)
        have hval_A := evalWires_snoc_last n gs2 gA x hwEven_lt2 hs0_lt2
        have hval_B := evalWires_snoc_last n (gs2 ++ [gA]) gB x
          (by simp [gB]; omega) (by simp [gB]; omega)
        have hlen_A : (gs2 ++ [gA]).length = gs2.length + 1 := by simp
        rw [hlen_A] at hval_B
        have hidxB : n + (gs2.length + 1) = n + gs2.length + 1 := by omega
        rw [hidxB] at hval_B
        have hval_wOdd_in_A :
            evalWires n (listToGates (gs2 ++ [gA])) x (gs2 ++ [gA]).length wOdd =
            evalWires n (listToGates gs2) x gs2.length wOdd :=
          evalWires_append_preserve n gs2 [gA] x hwO_lt
        have hval_s0_in_A :
            evalWires n (listToGates (gs2 ++ [gA])) x (gs2 ++ [gA]).length s0 =
            evalWires n (listToGates gs2) x gs2.length s0 :=
          evalWires_append_preserve n gs2 [gA] x hs0_lt2
        dsimp only [gOr]
        rw [← hlen_AB, hval_A_in_AB, hval_A, hval_B, ← hlen_A, hval_wOdd_in_A, hval_s0_in_A]
        simp only [gA, gB]
        have heven_pres :
            evalWires n (listToGates gs2) x gs2.length wEven =
            evalWires n (listToGates gs1) x gs1.length wEven := by
          rw [hd2_eq]
          exact evalWires_append_preserve n gs1 d2 x hwE_lt
        have hs0_pres :
            evalWires n (listToGates gs2) x gs2.length s0 =
            evalWires n (listToGates gs) x gs.length s0 := by
          rw [hd2_eq, hd1_eq, List.append_assoc]
          exact evalWires_append_preserve n gs (d1 ++ d2) x (hsel _)
        have hrest_pres1 : ∀ i : Fin b,
            evalWires n (listToGates gs1) x gs1.length (restSel i) =
            evalWires n (listToGates gs) x gs.length (restSel i) := by
          intro i
          rw [hd1_eq]
          exact evalWires_append_preserve n gs d1 x (hsel _)
        have htt_pres1 : ∀ m : Fin (2 ^ b),
            evalWires n (listToGates gs1) x gs1.length (oddW m) =
            evalWires n (listToGates gs) x gs.length (oddW m) := by
          intro m
          rw [hd1_eq]
          exact evalWires_append_preserve n gs d1 x (htt _)
        rw [heven_pres, hs0_pres, hwE_val x, hwO_val x]
        simp only [hrest_pres1, htt_pres1]
        simp only [bitsToNat]
        rcases Bool.eq_false_or_eq_true (evalWires n (listToGates gs) x gs.length s0) with hs | hs
        · conv_lhs => rw [hs]
          simp only [Bool.not_true, Bool.and_false, Bool.and_true, Bool.false_or]
          apply congrArg (evalWires n (listToGates gs) x gs.length)
          simp only [oddW]
          apply congrArg ttW
          apply Fin.ext
          change 2 * bitsToNat (fun i => evalWires n (listToGates gs) x gs.length (restSel i)) + 1 =
            (if evalWires n (listToGates gs) x gs.length s0 = true then 1 else 0) +
              2 * bitsToNat (fun i => evalWires n (listToGates gs) x gs.length (restSel i))
          simp [hs, Nat.add_comm]
        · conv_lhs => rw [hs]
          simp only [Bool.not_false, Bool.and_true, Bool.and_false, Bool.or_false]
          apply congrArg (evalWires n (listToGates gs) x gs.length)
          simp only [evenW]
          apply congrArg ttW
          apply Fin.ext
          change 2 * bitsToNat (fun i => evalWires n (listToGates gs) x gs.length (restSel i)) =
            (if evalWires n (listToGates gs) x gs.length s0 = true then 1 else 0) +
              2 * bitsToNat (fun i => evalWires n (listToGates gs) x gs.length (restSel i))
          simp [hs]

private def appendMuxLayer (n b : ℕ) (ttW : Fin (2 ^ b) → ℕ) :
    (m : ℕ) → (Fin m → Fin b → ℕ) → List Gate → List Gate × (Fin m → ℕ)
  | 0, _, gs => (gs, Fin.elim0)
  | m + 1, selMat, gs =>
      let (gs1, prevOut) := appendMuxLayer n b ttW m (fun i => selMat i.castSucc) gs
      let (gs2, lastOut) := appendMux n b ttW (selMat (Fin.last m)) gs1
      (gs2, Fin.snoc prevOut lastOut)

private lemma appendMuxLayer_spec (n b : ℕ) (ttW : Fin (2 ^ b) → ℕ) :
    ∀ (m : ℕ) (selMat : Fin m → Fin b → ℕ) (gs : List Gate),
      (∀ t, ttW t < n + gs.length) →
      (∀ i j, selMat i j < n + gs.length) →
      ∃ (delta : List Gate),
        (appendMuxLayer n b ttW m selMat gs).1 = gs ++ delta ∧
        delta.length = m * (3 * (2 ^ b - 1)) ∧
        (∀ i, (appendMuxLayer n b ttW m selMat gs).2 i <
          n + (appendMuxLayer n b ttW m selMat gs).1.length) ∧
        ∀ (x : ℕ → Bool) (i : Fin m),
          let res := appendMuxLayer n b ttW m selMat gs
          let env0 := evalWires n (listToGates gs) x gs.length
          evalWires n (listToGates res.1) x res.1.length (res.2 i) =
            env0 (ttW ⟨bitsToNat (fun j => env0 (selMat i j)), bitsToNat_lt _⟩)
  | 0, _, gs, _, _ => by
      refine ⟨[], by simp [appendMuxLayer], by simp, fun i => i.elim0, fun _ i => i.elim0⟩
  | m + 1, selMat, gs, htt, hsel => by
      obtain ⟨d1, hd1_eq, hd1_len, hprev_lt, hprev_val⟩ :=
        appendMuxLayer_spec n b ttW m (fun i => selMat i.castSucc) gs htt (fun i j => hsel _ j)
      set gs1 := (appendMuxLayer n b ttW m (fun i => selMat i.castSucc) gs).1
      set prevOut := (appendMuxLayer n b ttW m (fun i => selMat i.castSucc) gs).2
      have hlen1 : gs.length ≤ gs1.length := by rw [hd1_eq]; simp
      obtain ⟨d2, hd2_eq, hd2_len, hlast_lt, hlast_val⟩ :=
        appendMux_spec n b ttW (selMat (Fin.last m)) gs1
          (fun t => lt_of_lt_of_le (htt t) (Nat.add_le_add_left hlen1 n))
          (fun j => lt_of_lt_of_le (hsel (Fin.last m) j) (Nat.add_le_add_left hlen1 n))
      set gs2 := (appendMux n b ttW (selMat (Fin.last m)) gs1).1
      set lastOut := (appendMux n b ttW (selMat (Fin.last m)) gs1).2
      have hlen2 : gs1.length ≤ gs2.length := by rw [hd2_eq]; simp
      refine ⟨d1 ++ d2, ?_, ?_, ?_, ?_⟩
      · change gs2 = gs ++ (d1 ++ d2)
        rw [hd2_eq, hd1_eq, List.append_assoc]
      · simp only [List.length_append, hd1_len, hd2_len]
        ring
      · intro i
        change Fin.snoc (α := fun _ => ℕ) prevOut lastOut i < n + gs2.length
        cases i using Fin.lastCases with
        | last => simpa using hlast_lt
        | cast i =>
            simpa using lt_of_lt_of_le (hprev_lt i) (Nat.add_le_add_left hlen2 n)
      · intro x i
        change evalWires n (listToGates gs2) x gs2.length (Fin.snoc (α := fun _ => ℕ) prevOut lastOut i) = _
        cases i using Fin.lastCases with
        | last =>
            simp only [Fin.snoc_last]
            rw [hlast_val x]
            have hsel_pres : ∀ j : Fin b,
                evalWires n (listToGates gs1) x gs1.length (selMat (Fin.last m) j) =
                evalWires n (listToGates gs) x gs.length (selMat (Fin.last m) j) := by
              intro j; rw [hd1_eq]; exact evalWires_append_preserve n gs d1 x (hsel _ j)
            have htt_pres : ∀ t : Fin (2 ^ b),
                evalWires n (listToGates gs1) x gs1.length (ttW t) =
                evalWires n (listToGates gs) x gs.length (ttW t) := by
              intro t; rw [hd1_eq]; exact evalWires_append_preserve n gs d1 x (htt t)
            simp only [hsel_pres, htt_pres]
        | cast i =>
            simp only [Fin.snoc_castSucc]
            rw [hd2_eq, evalWires_append_preserve n gs1 d2 x (hprev_lt i)]
            exact hprev_val x i

private def appendIterTree (n b : ℕ) (ttW : Fin (2 ^ b) → ℕ) :
    (r : ℕ) → (Fin (b ^ r) → ℕ) → List Gate → List Gate × ℕ
  | 0, leafW, gs => (gs, leafW ⟨0, by simp⟩)
  | r + 1, leafW, gs =>
      let (gs1, midW) := appendMuxLayer n b ttW (b ^ r)
        (fun i j => leafW (blockIdx i j)) gs
      appendIterTree n b ttW r midW gs1

private def geomSum (b : ℕ) : ℕ → ℕ
  | 0 => 0
  | r + 1 => b ^ r + geomSum b r

private lemma geomSum_le (b : ℕ) (hb : 2 ≤ b) :
    ∀ r : ℕ, 1 ≤ r → geomSum b r ≤ 2 * b ^ (r - 1) := by
  intro r hr
  induction r with
  | zero => omega
  | succ r ih =>
      by_cases hr0 : r = 0
      · subst hr0; simp [geomSum]
      · have hih := ih (by omega)
        simp only [geomSum, Nat.add_sub_cancel]
        have hpow : b ^ r = b * b ^ (r - 1) := by
          cases r with
          | zero => omega
          | succ k => simp [Nat.pow_succ']
        have h2b : 2 * b ^ (r - 1) ≤ b * b ^ (r - 1) := Nat.mul_le_mul_right _ hb
        omega

private lemma appendIterTree_spec (n b : ℕ) (ttW : Fin (2 ^ b) → ℕ) :
    ∀ (r : ℕ) (leafW : Fin (b ^ r) → ℕ) (gs : List Gate),
      (∀ t, ttW t < n + gs.length) →
      (∀ j, leafW j < n + gs.length) →
      ∃ (delta : List Gate),
        (appendIterTree n b ttW r leafW gs).1 = gs ++ delta ∧
        delta.length = geomSum b r * (3 * (2 ^ b - 1)) ∧
        (appendIterTree n b ttW r leafW gs).2 <
          n + (appendIterTree n b ttW r leafW gs).1.length ∧
        ∀ (x : ℕ → Bool),
          let res := appendIterTree n b ttW r leafW gs
          let env0 := evalWires n (listToGates gs) x gs.length
          evalWires n (listToGates res.1) x res.1.length res.2 =
            iterSelfComp b (truthTableFunc b (fun t => env0 (ttW t))) r
              (fun j => env0 (leafW j))
  | 0, leafW, gs, _, hleaf => by
      refine ⟨[], by simp [appendIterTree], by simp [geomSum],
        by simpa [appendIterTree] using hleaf ⟨0, by simp⟩, ?_⟩
      intro x
      simp [appendIterTree, iterSelfComp]
  | r + 1, leafW, gs, htt, hleaf => by
      obtain ⟨d1, hd1_eq, hd1_len, hmid_lt, hmid_val⟩ :=
        appendMuxLayer_spec n b ttW (b ^ r) (fun i j => leafW (blockIdx i j)) gs htt
          (fun i j => hleaf _)
      set gs1 := (appendMuxLayer n b ttW (b ^ r) (fun i j => leafW (blockIdx i j)) gs).1
      set midW := (appendMuxLayer n b ttW (b ^ r) (fun i j => leafW (blockIdx i j)) gs).2
      have hlen1 : gs.length ≤ gs1.length := by rw [hd1_eq]; simp
      obtain ⟨d2, hd2_eq, hd2_len, hout_lt, hout_val⟩ :=
        appendIterTree_spec n b ttW r midW gs1
          (fun t => lt_of_lt_of_le (htt t) (Nat.add_le_add_left hlen1 n))
          hmid_lt
      refine ⟨d1 ++ d2, ?_, ?_, ?_, ?_⟩
      · change (appendIterTree n b ttW r midW gs1).1 = gs ++ (d1 ++ d2)
        rw [hd2_eq, hd1_eq, List.append_assoc]
      · simp only [List.length_append, hd1_len, hd2_len, geomSum]
        ring
      · exact hout_lt
      · intro x
        change evalWires n (listToGates (appendIterTree n b ttW r midW gs1).1) x
          (appendIterTree n b ttW r midW gs1).1.length
          (appendIterTree n b ttW r midW gs1).2 = _
        rw [hout_val x]
        simp only [iterSelfComp, compFunc]
        have htt_pres : (fun t : Fin (2 ^ b) => evalWires n (listToGates gs1) x gs1.length (ttW t)) =
            (fun t : Fin (2 ^ b) => evalWires n (listToGates gs) x gs.length (ttW t)) := by
          funext t
          rw [hd1_eq]
          exact evalWires_append_preserve n gs d1 x (htt t)
        rw [htt_pres]
        congr 1
        funext i
        exact hmid_val x i

/-- Constructive proof of Foundation KRW-3 (`UnivIterCompCircuitUpper`):
    explicit `B₂` MUX-tree circuit computing `univIteratedComp b r` in size
    `≤ 6 · b^(r - 1) · 2^b + 1` for all `b ≥ 2, r ≥ 1`. -/
theorem univ_iter_comp_circuit_upper : UnivIterCompCircuitUpper := by
  intro b r hb hr
  let N := 2 ^ b + b ^ r
  let ttW : Fin (2 ^ b) → ℕ := fun i => i.val
  let leafW : Fin (b ^ r) → ℕ := fun j => 2 ^ b + j.val
  obtain ⟨delta, hdelta_eq, hdelta_len, hout_lt, hout_val⟩ :=
    appendIterTree_spec N b ttW r leafW []
      (fun i => by simp [ttW, N]; omega)
      (fun j => by simp [leafW, N])
  set gs := (appendIterTree N b ttW r leafW []).1
  set outW := (appendIterTree N b ttW r leafW []).2
  let copyGate : Gate := { in1 := outW, in2 := outW, op := fun a _ => a }
  let finalGs := gs ++ [copyGate]
  refine ⟨finalGs.length, listToGates finalGs, ?_, ?_⟩
  · have hlen : finalGs.length = geomSum b r * (3 * (2 ^ b - 1)) + 1 := by
      simp [finalGs, hdelta_eq, hdelta_len]
    rw [hlen]
    have hg := geomSum_le b hb r hr
    have hmul : geomSum b r * (3 * (2 ^ b - 1)) ≤ 2 * b ^ (r - 1) * (3 * 2 ^ b) :=
      Nat.mul_le_mul hg (Nat.mul_le_mul_left 3 (Nat.sub_le _ _))
    have hring : 2 * b ^ (r - 1) * (3 * 2 ^ b) = 6 * b ^ (r - 1) * 2 ^ b := by ring
    omega
  · intro z
    unfold evalCircuitFin evalCircuit
    have hidx : N + finalGs.length - 1 = N + gs.length := by
      simp [finalGs]
    rw [hidx]
    have hcopy := evalWires_snoc_last N gs copyGate
      (fun i => if h : i < N then z ⟨i, h⟩ else false) hout_lt hout_lt
    change evalWires N (listToGates (gs ++ [copyGate])) _ (gs ++ [copyGate]).length (N + gs.length) = _
    rw [hcopy]
    simp only [copyGate]
    rw [hout_val]
    dsimp only [univIteratedComp]
    simp only [List.length_nil, evalWires]
    have htt_eq : (fun t : Fin (2 ^ b) =>
        if h : ttW t < N then z ⟨ttW t, h⟩ else false) =
        (fun i : Fin (2 ^ b) => z ⟨i.val, Nat.lt_of_lt_of_le i.isLt (Nat.le_add_right _ _)⟩) := by
      funext t
      have ht : ttW t < N := by simp [ttW, N]; have := t.isLt; omega
      simp [ttW, ht]
    have hleaf_eq : (fun j : Fin (b ^ r) =>
        if h : leafW j < N then z ⟨leafW j, h⟩ else false) =
        (fun j : Fin (b ^ r) => z ⟨2 ^ b + j.val, Nat.add_lt_add_left j.isLt (2 ^ b)⟩) := by
      funext j
      have hj : leafW j < N := by simp [leafW, N]
      simp [leafW, hj]
    rw [htt_eq, hleaf_eq]

/-! ### Part 4: Zero-Log Arithmetic & Master KRW Theorems -/

/-- Theorem 1: Weak Asymmetric KRW implies Weak Self-Composition KRW. -/
theorem krw_asym_implies_self : KRWAsymWeak → KRWSelfWeak := by
  rintro ⟨k, c, hk, hAsym⟩
  refine ⟨k, c, hk, ?_⟩
  intro n f hf
  have h := hAsym n n f f hf hf
  linarith

/-- Theorem 2: Weak Asymmetric KRW + Shannon Formula Depth Counting implies Existential Inner Mux KRW. -/
theorem krw_asym_and_shannon_imply_exist_inner_mux :
    KRWAsymWeak → ShannonFormulaDepthLB → KRWExistInnerMux := by
  rintro ⟨k, c, hk, hAsym⟩ hShan
  refine ⟨2 * k, 2 * c, 6, by omega, ?_⟩
  intro m hm
  obtain ⟨g, hg_nc, hg_d⟩ := hShan m hm
  refine ⟨g, hg_nc, ?_⟩
  intro n f hf
  have h := hAsym n m f g hf hg_nc
  linarith

private lemma two_mul_s_mul_two_pow_lt_four_pow :
    ∀ s : ℕ, 3 ≤ s → 2 * s * 2 ^ s < 4 ^ s := by
  intro s hs
  induction s, hs using Nat.le_induction with
  | base => decide
  | succ s hs ih =>
      have h1 : 2 * (s + 1) * 2 ^ (s + 1) ≤ 4 * (2 * s * 2 ^ s) := by
        have hpow : 2 ^ (s + 1) = 2 * 2 ^ s := Nat.pow_succ'
        rw [hpow]
        have hlin : s + 1 ≤ 2 * s := by omega
        nlinarith [Nat.one_le_two_pow (n := s)]
      have h2 : 4 * (2 * s * 2 ^ s) < 4 * 4 ^ s := Nat.mul_lt_mul_of_pos_left ih (by decide)
      have hpow4 : 4 ^ (s + 1) = 4 * 4 ^ s := Nat.pow_succ'
      omega

private lemma exists_pow_ratio_gt (k M : ℕ) (hk : 1 ≤ k) :
    ∃ s : ℕ, M * k ^ s < (k + 1) ^ s := by
  -- Use `(k + 1)^t ≥ k^t + t * k^(t - 1)` by induction; iterate `t = k` so `(k + 1)^k ≥ 2 * k^k`!
  have hstep : ∀ t : ℕ, k ^ t + t * k ^ (t - 1) ≤ (k + 1) ^ t := by
    intro t
    induction t with
    | zero => simp
    | succ t ih =>
        by_cases ht : t = 0
        · subst ht; simp
        · have hkt : k ^ t = k * k ^ (t - 1) := by
            cases t with
            | zero => omega
            | succ m => simp [Nat.pow_succ']
          have h1 : (k + 1) ^ (t + 1) = (k + 1) * (k + 1) ^ t := Nat.pow_succ'
          rw [h1]
          have hmul : (k + 1) * (k ^ t + t * k ^ (t - 1)) ≤ (k + 1) * (k + 1) ^ t :=
            Nat.mul_le_mul_left (k + 1) ih
          have hexp : (k + 1) * (k ^ t + t * k ^ (t - 1)) =
              k ^ (t + 1) + (t + 1) * k ^ t + t * k ^ (t - 1) := by
            have hkp : k ^ (t + 1) = k * k ^ t := Nat.pow_succ'
            rw [hkp]
            have : k * (t * k ^ (t - 1)) = t * k ^ t := by rw [hkt]; ring
            linarith
          simp only [Nat.add_sub_cancel]
          omega
  have hdouble : 2 * k ^ k ≤ (k + 1) ^ k := by
    have hk_step := hstep k
    have hkk : k * k ^ (k - 1) = k ^ k := by
      cases k with
      | zero => omega
      | succ m => simp [Nat.pow_succ']
    omega
  have hiter : ∀ m : ℕ, 2 ^ m * k ^ (k * m) ≤ (k + 1) ^ (k * m) := by
    intro m
    induction m with
    | zero => simp
    | succ m ih =>
        have hkm : k * (m + 1) = k * m + k := by ring
        rw [hkm, pow_add, pow_add, pow_add, pow_one]
        calc
          2 ^ m * 2 * (k ^ (k * m) * k ^ k)
              = (2 ^ m * k ^ (k * m)) * (2 * k ^ k) := by ring
          _ ≤ (k + 1) ^ (k * m) * (k + 1) ^ k := Nat.mul_le_mul ih hdouble
  refine ⟨k * (M + 1), ?_⟩
  have hlt : M < 2 ^ (M + 1) := lt_trans (Nat.lt_succ_self M) Nat.lt_two_pow_self
  have hkpos : 0 < k ^ (k * (M + 1)) := Nat.pos_of_ne_zero (pow_ne_zero _ (by omega))
  exact lt_of_lt_of_le (Nat.mul_lt_mul_of_pos_right hlt hkpos) (hiter (M + 1))

/-- Theorem 3 (Exact Zero-Log `b = 2^(2s), r = 2^s` Separation):
    `ShannonFormulaDepthLB` + `KRWSelfWeak` implies `SizeN2NotInNC1` (`SIZE(n²) ⊄ NC¹`). -/
theorem krw_self_and_shannon_imply_size_n2_not_nc1 :
    ShannonFormulaDepthLB → KRWSelfWeak → SizeN2NotInNC1 := by
  intro hShan hSelf C
  rcases hSelf with ⟨k, c, hk, hStep⟩
  obtain ⟨s₀, hs₀⟩ := exists_pow_ratio_gt k (4 * C + 4) hk
  let s : ℕ := max s₀ (max 3 (2 * c + 3))
  have hs3 : 3 ≤ s := le_trans (le_max_left _ _) (le_max_right _ _)
  have hsc : 2 * c + 3 ≤ s := le_trans (le_max_right _ _) (le_max_right _ _)
  have hs_s0 : s₀ ≤ s := le_max_left _ _
  -- Monotonicity of `(4C + 4) * k^s < (k + 1)^s` from `s₀` to `s`
  have hratio : (4 * C + 4) * k ^ s < (k + 1) ^ s := by
    obtain ⟨d, hd⟩ := Nat.exists_eq_add_of_le hs_s0
    rw [hd, pow_add, pow_add]
    have hkd : k ^ d ≤ (k + 1) ^ d := Nat.pow_le_pow_left (Nat.le_succ k) d
    have hkd_pos : 0 < k ^ d := Nat.pos_of_ne_zero (pow_ne_zero _ (by omega))
    calc
      (4 * C + 4) * (k ^ s₀ * k ^ d) = ((4 * C + 4) * k ^ s₀) * k ^ d := by ring
      _ < (k + 1) ^ s₀ * k ^ d := Nat.mul_lt_mul_of_pos_right hs₀ hkd_pos
      _ ≤ (k + 1) ^ s₀ * (k + 1) ^ d := Nat.mul_le_mul_left _ hkd
  let b : ℕ := 2 ^ (2 * s)
  let r : ℕ := 2 ^ s
  have hb_eq : b = 4 ^ s := by
    simp only [b]
    rw [pow_mul]
    norm_num
  have hb64 : 64 ≤ b := by
    have : 2 ^ 6 ≤ 2 ^ (2 * s) := Nat.pow_le_pow_right (by decide) (by omega)
    simpa [b] using this
  have hb6 : 6 ≤ b := by omega
  have hr1 : 1 ≤ r := Nat.one_le_two_pow
  -- Compare `b ^ r < 2 ^ b`
  have hbr_lt : b ^ r < 2 ^ b := by
    have heq1 : b ^ r = 2 ^ (2 * s * 2 ^ s) := by
      simp only [b, r]
      rw [← pow_mul]
    rw [heq1, hb_eq]
    exact Nat.pow_lt_pow_right (by decide) (two_mul_s_mul_two_pow_lt_four_pow s hs3)
  let N : ℕ := 2 ^ b + b ^ r
  have hN2 : 2 ≤ N := by
    have : 1 ≤ 2 ^ b := Nat.one_le_two_pow
    have : 1 ≤ b ^ r := Nat.one_le_pow r b (by omega)
    omega
  -- Circuit upper bound `s_circ ≤ N * N`
  obtain ⟨sc, gates, hsc_le, hsc_eval⟩ := univ_iter_comp_circuit_upper b r (by omega) hr1
  have hsc_le_N2 : sc ≤ N * N := by
    have h6b : 6 * b ^ (r - 1) ≤ b ^ r := by
      have hpow : b ^ r = b * b ^ (r - 1) := by
        cases hreq : r with
        | zero => omega
        | succ m => simp [Nat.pow_succ']
      rw [hpow]
      exact Nat.mul_le_mul_right _ (by omega)
    have hprod : 6 * b ^ (r - 1) * 2 ^ b ≤ b ^ r * 2 ^ b := Nat.mul_le_mul_right (2 ^ b) h6b
    have hbr2b : b ^ r * 2 ^ b + 1 ≤ (2 ^ b) * (2 ^ b) := by
      have h1 : b ^ r + 1 ≤ 2 ^ b := hbr_lt
      have h2 : (b ^ r + 1) * 2 ^ b ≤ 2 ^ b * 2 ^ b := Nat.mul_le_mul_right (2 ^ b) h1
      have hpos : 1 ≤ 2 ^ b := Nat.one_le_two_pow
      nlinarith
    have h2bN : 2 ^ b * 2 ^ b ≤ N * N :=
      Nat.mul_le_mul (Nat.le_add_right _ _) (Nat.le_add_right _ _)
    omega
  -- Formula depth lower bound `∀ L, 2 ^ L ≤ N → C * L < dmDepthOf (univIteratedComp b r)`
  obtain ⟨f, hf_nc, hf_d⟩ := hShan b hb6
  have hiter := krw_self_iterate k c hStep b f hf_nc s
  have h4c_le_b : 4 * c ≤ b := by
    have h1 : 2 * s < 2 ^ (2 * s) := Nat.lt_two_pow_self
    omega
  have hdepth_iter : C * b < dmDepthOf (iterSelfComp b f r) := by
    have hD_step : (k + 1) ^ s * b ≤ 4 * k ^ s * dmDepthOf (iterSelfComp b f r) := by
      -- From `2 * dmDepthOf f ≥ b` and `4 * c ≤ b`, we have `2 * c ≤ b / 2`, so `(k+1)^s * 2c ≤ (k+1)^s * (b/2)`
      have hmul2 : (k + 1) ^ s * (2 * dmDepthOf f) + 2 * (k ^ s * c) ≤
          2 * (k ^ s * dmDepthOf (iterSelfComp b f r)) + (k + 1) ^ s * (2 * c) := by
        have hm := Nat.mul_le_mul_left 2 hiter
        have hl : 2 * ((k + 1) ^ s * dmDepthOf f + k ^ s * c) =
            (k + 1) ^ s * (2 * dmDepthOf f) + 2 * (k ^ s * c) := by ring
        have hr' : 2 * (k ^ s * dmDepthOf (iterSelfComp b f r) + (k + 1) ^ s * c) =
            2 * (k ^ s * dmDepthOf (iterSelfComp b f r)) + (k + 1) ^ s * (2 * c) := by ring
        linarith
      have hbf : (k + 1) ^ s * b ≤ (k + 1) ^ s * (2 * dmDepthOf f) :=
        Nat.mul_le_mul_left _ hf_d
      have h2c : (k + 1) ^ s * (4 * c) ≤ (k + 1) ^ s * b :=
        Nat.mul_le_mul_left _ h4c_le_b
      have hstep2 : 2 * ((k + 1) ^ s * b) ≤
          4 * k ^ s * dmDepthOf (iterSelfComp b f r) + (k + 1) ^ s * (4 * c) := by
        have hle1 : (k + 1) ^ s * b ≤
            2 * (k ^ s * dmDepthOf (iterSelfComp b f r)) + (k + 1) ^ s * (2 * c) := by
          omega
        have hle2 := Nat.mul_le_mul_left 2 hle1
        have hr1 : 2 * (2 * (k ^ s * dmDepthOf (iterSelfComp b f r)) + (k + 1) ^ s * (2 * c)) =
            4 * k ^ s * dmDepthOf (iterSelfComp b f r) + (k + 1) ^ s * (4 * c) := by ring
        omega
      omega
    have hCb_lt : 4 * k ^ s * (C * b) < (k + 1) ^ s * b := by
      have hb_pos : 0 < b := by omega
      have h1 : 4 * C * k ^ s < (k + 1) ^ s := lt_of_le_of_lt
        (Nat.mul_le_mul_right _ (by omega)) hratio
      have h2 := Nat.mul_lt_mul_of_pos_right h1 hb_pos
      have hring : 4 * C * k ^ s * b = 4 * k ^ s * (C * b) := by ring
      linarith
    have h4ks_pos : 0 < 4 * k ^ s := Nat.mul_pos (by decide)
      (Nat.pos_of_ne_zero (pow_ne_zero _ (by omega)))
    exact Nat.lt_of_mul_lt_mul_left (lt_of_lt_of_le hCb_lt hD_step)
  have hdepth_univ : dmDepthOf (iterSelfComp b f r) ≤ dmDepthOf (univIteratedComp b r) := by
    have hfn : iterSelfComp b f r = iterSelfComp b (truthTableFunc b (funcToTT b f)) r := by
      rw [truthTableFunc_funcToTT]
    rw [hfn]
    exact dmDepthOf_iter_le_univ b r (funcToTT b f)
  refine ⟨N, univIteratedComp b r, hN2, ⟨sc, gates, hsc_le_N2, hsc_eval⟩, ?_⟩
  intro L h2L
  have hN_lt : N < 2 ^ (b + 1) := by
    have hpow : 2 ^ (b + 1) = 2 ^ b + 2 ^ b := by rw [Nat.pow_succ']; ring
    omega
  have hL_lt : L < b + 1 := (Nat.pow_lt_pow_iff_right (by decide : 1 < 2)).mp
    (lt_of_le_of_lt h2L hN_lt)
  have hL_le : L ≤ b := by omega
  have hCL_le : C * L ≤ C * b := Nat.mul_le_mul_left C hL_le
  exact lt_of_le_of_lt hCL_le (lt_of_lt_of_le hdepth_iter hdepth_univ)

/-- Combined Master Blueprint Statement for Track 2. -/
def statementProp : Prop :=
  (KRWAsymWeak → KRWSelfWeak) ∧
  (KRWAsymWeak → ShannonFormulaDepthLB → KRWExistInnerMux) ∧
  UnivIterCompCircuitUpper ∧
  (ShannonFormulaDepthLB → KRWSelfWeak → SizeN2NotInNC1)

theorem proof : statementProp :=
  ⟨krw_asym_implies_self,
   krw_asym_and_shannon_imply_exist_inner_mux,
   univ_iter_comp_circuit_upper,
   krw_self_and_shannon_imply_size_n2_not_nc1⟩
