/-
Copyright (c) 2026 Swarm Tips Research. All rights reserved.
Authors: corsur

Formal verification of the Aeneas-extracted `shillbot-core` state machine,
payout/fee/bond conservation arithmetic, validation guards, multi-step inductive
escrow & bond solvency, double-payout impossibility, agent claim-slot
accounting, and no-stuck-funds liveness (`ShillbotCore.lean`).

## Trusted Computing Base (TCB)
This module proves properties of the Aeneas-extracted Lean 4 model
(`ShillbotCore.lean`) derived from `crates/shillbot-core/src/lib.rs`.
All theorems depend only on standard Lean axioms
`{propext, Classical.choice, Quot.sound}` (or none).
-/
import Aeneas
import ShillbotCore
import Mathlib.Logic.Relation
import Mathlib.Tactic.Linarith

open Aeneas Aeneas.Std Result ControlFlow Error
open shillbot_core

namespace ShillbotCoreSoundness

/-! ## 1. Core `Result` / `Option` Try-Propagation & Scalar Helpers -/

/-- First-order simplification lemmas for Rust `?` and `Option::ok_or` in `ShillbotCore`. -/
@[simp] theorem try_branch_ok {T E : Type _} (v : T) :
    core.result.Result.Insts.CoreOpsTry.branch (T := T) (E := E) (.Ok v) = ok (.Continue v) := rfl

@[simp] theorem try_branch_err {T E : Type _} (e : E) :
    core.result.Result.Insts.CoreOpsTry.branch (T := T) (E := E) (.Err e) = ok (.Break (.Err e)) := rfl

@[simp] theorem try_from_residual_same (T : Type _) {E : Type _} (e : E) :
    core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
      T (core.convert.FromSame E) (.Err e) = ok (.Err e) := by
  simp [core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual]

@[simp] theorem opt_branch_some {T : Type _} (v : T) :
    shillbot_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch (some v) = ok (.Continue v) := rfl

@[simp] theorem opt_branch_none {T : Type _} :
    shillbot_core.core.option.Option.Insts.CoreOpsTry_traitTry.branch (none : Option T) = ok (.Break none) := rfl

@[simp] theorem opt_from_residual_none (T : Type _) :
    shillbot_core.core.option.Option.Insts.CoreOpsTry_traitFromResidualOptionNever.from_residual T none = ok none := rfl

@[simp] theorem ok_or_some_eq {T E : Type _} (v : T) (e : E) :
    core.option.Option.ok_or (some v) e = ok (.Ok v) := rfl

@[simp] theorem ok_or_none_eq {T E : Type _} (e : E) :
    core.option.Option.ok_or (none : Option T) e = ok (.Err e) := rfl

/-- Extract the pure value inside `ok` when a `Result` equals `ok v`. -/
@[simp] theorem ok_inj_iff {α : Type _} {a b : α} : (ok a : Result α) = ok b ↔ a = b := by
  constructor
  · intro h
    have hspec : (ok a : Result α) ⦃ x => x = a ⦄ := (WP.spec_ok a).mpr rfl
    rw [h] at hspec
    exact ((WP.spec_ok b).mp hspec).symm
  · intro h; rw [h]

@[simp] theorem err_eq_ok_iff {α E : Type _} {e : E} {v : α} :
    (core.result.Result.Err e : core.result.Result α E) = .Ok v ↔ False := by simp

@[simp] theorem ok_eq_err_iff {α E : Type _} {e : E} {v : α} :
    (core.result.Result.Ok v : core.result.Result α E) = .Err e ↔ False := by simp

private theorem uscalar_eq_iff {ty : UScalarTy} {a b : UScalar ty} : a = b ↔ a.val = b.val :=
  ⟨fun h => by rw [h], UScalar.eq_of_val_eq⟩

private theorem iscalar_eq_iff {ty : IScalarTy} {a b : IScalar ty} : a = b ↔ a.val = b.val :=
  ⟨fun h => by rw [h], IScalar.eq_of_val_eq⟩

/-! ### Exact scalar cast lemmas -/

private theorem u64_max_val : U64.max = 2 ^ 64 - 1 := by simp [U64.max, U64.numBits]
private theorem u128_max_val : U128.max = 2 ^ 128 - 1 := by simp [U128.max, U128.numBits]
private theorem u32_max_val : U32.max = 2 ^ 32 - 1 := by simp [U32.max, U32.numBits]
private theorem u16_max_val : U16.max = 2 ^ 16 - 1 := by simp [U16.max, U16.numBits]
private theorem u8_max_val : U8.max = 255 := by simp [U8.max, U8.numBits]
private theorem i64_min_val : I64.min = -(2 ^ 63 : ℤ) := by simp [I64.min, I64.numBits]
private theorem i64_max_val : I64.max = (2 ^ 63 - 1 : ℤ) := by simp [I64.max, I64.numBits]

private theorem u64_cast_u128_val (x : Std.U64) :
    (UScalar.cast .U128 x).val = x.val := by
  have hx := x.hBounds
  simp only [UScalarTy.numBits] at hx
  have hmax : UScalar.max .U128 = 2 ^ 128 - 1 := by simp [U128.max, U128.numBits]
  have hspec := UScalar.cast_inBounds_spec .U128 x (by omega)
  simp only [lift, WP.spec_ok] at hspec
  exact hspec

private theorem u16_cast_u64_val (x : Std.U16) :
    (UScalar.cast .U64 x).val = x.val := by
  have hx := x.hBounds
  simp only [UScalarTy.numBits] at hx
  have hmax : UScalar.max .U64 = 2 ^ 64 - 1 := by simp [U64.max, U64.numBits]
  have hspec := UScalar.cast_inBounds_spec .U64 x (by omega)
  simp only [lift, WP.spec_ok] at hspec
  exact hspec

private theorem u8_cast_u64_val (x : Std.U8) :
    (UScalar.cast .U64 x).val = x.val := by
  have hx := x.hBounds
  simp only [UScalarTy.numBits] at hx
  have hmax : UScalar.max .U64 = 2 ^ 64 - 1 := by simp [U64.max, U64.numBits]
  have hspec := UScalar.cast_inBounds_spec .U64 x (by omega)
  simp only [lift, WP.spec_ok] at hspec
  exact hspec

private theorem u8_cast_u16_val (x : Std.U8) :
    (UScalar.cast .U16 x).val = x.val := by
  have hx := x.hBounds
  simp only [UScalarTy.numBits] at hx
  have hmax : UScalar.max .U16 = 2 ^ 16 - 1 := by simp [U16.max, U16.numBits]
  have hspec := UScalar.cast_inBounds_spec .U16 x (by omega)
  simp only [lift, WP.spec_ok] at hspec
  exact hspec

private theorem u16_cast_u8_val (x : Std.U16) (hx : x.val ≤ 255) :
    (UScalar.cast .U8 x).val = x.val := by
  have hmax : UScalar.max .U8 = 255 := by simp [U8.max, U8.numBits]
  have hspec := UScalar.cast_inBounds_spec .U8 x (by omega)
  simp only [lift, WP.spec_ok] at hspec
  exact hspec

private theorem u128_cast_u64_val (x : Std.U128) (hx : x.val ≤ U64.max) :
    (UScalar.cast .U64 x).val = x.val := by
  have hmax : UScalar.max .U64 = U64.max := by simp [U64.max, U64.numBits, UScalarTy.numBits]
  have hspec := UScalar.cast_inBounds_spec .U64 x (by omega)
  simp only [lift, WP.spec_ok] at hspec
  exact hspec

private theorem u32_hcast_i64_val (x : Std.U32) :
    (UScalar.hcast .I64 x).val = (x.val : ℤ) := by
  have hx := x.hBounds
  simp only [UScalarTy.numBits] at hx
  have hmax : IScalar.max .I64 = 2 ^ 63 - 1 := by simp [I64.max, I64.numBits]
  have hspec := UScalar.hcast_inBounds_spec .I64 x (by omega)
  simp only [lift, WP.spec_ok] at hspec
  exact hspec

private theorem u64_max_eq : (core.num.U64.MAX : Std.U64).val = U64.max := by
  rw [u64_max_val]; decide
private theorem u8_max_eq : (core.num.U8.MAX : Std.U8).val = 255 := by decide

private theorem i64_saturating_add_val (x y : Std.I64) :
    (core.num.I64.saturating_add x y).val =
      max I64.min (min I64.max (x.val + y.val)) := by
  change (IScalar.saturating_add x y).val = max I64.min (min I64.max (x.val + y.val))
  simp only [IScalar.saturating_add, IScalar.val, IScalar.min, IScalar.max,
    I64.min, I64.max, I64.numBits, IScalarTy.numBits, BitVec.toInt_ofInt]
  have hlo : -(2 ^ (64 - 1) : ℤ) ≤ max (-(2 ^ (64 - 1) : ℤ)) (min (2 ^ (64 - 1) - 1) (x.val + y.val)) :=
    le_max_left _ _
  have hhi : max (-(2 ^ (64 - 1) : ℤ)) (min (2 ^ (64 - 1) - 1) (x.val + y.val)) < 2 ^ (64 - 1) := by
    have h1 : -(2 ^ (64 - 1) : ℤ) < 2 ^ (64 - 1) := by decide
    have h2 : min (2 ^ (64 - 1) - 1 : ℤ) (x.val + y.val) < 2 ^ (64 - 1) :=
      lt_of_le_of_lt (min_le_left _ _) (by decide)
    exact max_lt h1 h2
  exact Aeneas.Arith.Int.bmod_pow2_eq_of_inBounds' 64 _ (by decide) hlo hhi

private theorem i64_val_bounds (x : Std.I64) : I64.min ≤ x.val ∧ x.val ≤ I64.max := by
  have hb := x.hBounds
  simp only [I64.min, I64.max, I64.numBits, IScalarTy.numBits] at hb ⊢
  omega

private theorem i64_saturating_add_nonneg_right (x y : Std.I64) (hy : 0 ≤ y.val) :
    (core.num.I64.saturating_add x y).val = min I64.max (x.val + y.val) := by
  rw [i64_saturating_add_val]
  have hx := i64_val_bounds x
  have hmin : I64.min ≤ I64.max := by rw [i64_min_val, i64_max_val]; omega
  omega

private theorem u64_checked_add_some_iff (a b c : Std.U64) :
    U64.checked_add a b = some c ↔ a.val + b.val ≤ U64.max ∧ c.val = a.val + b.val := by
  have h := U64.checked_add_bv_spec a b
  cases hc : U64.checked_add a b with
  | none =>
    rw [hc] at h
    constructor
    · intro heq; cases heq
    · rintro ⟨hle, _⟩; omega
  | some z =>
    rw [hc] at h
    constructor
    · intro heq; cases heq; exact ⟨h.1, h.2.1⟩
    · rintro ⟨_, hval⟩
      congr 1
      exact UScalar.eq_of_val_eq (h.2.1.trans hval.symm)

private theorem u64_checked_sub_some_iff (a b c : Std.U64) :
    U64.checked_sub a b = some c ↔ b.val ≤ a.val ∧ c.val = a.val - b.val := by
  have h := U64.checked_sub_bv_spec a b
  cases hc : U64.checked_sub a b with
  | none =>
    rw [hc] at h
    constructor
    · intro heq; cases heq
    · rintro ⟨hle, _⟩; omega
  | some z =>
    rw [hc] at h
    constructor
    · intro heq; cases heq; exact ⟨h.1, h.2.1⟩
    · rintro ⟨_, hval⟩
      congr 1
      exact UScalar.eq_of_val_eq (h.2.1.trans hval.symm)

private theorem u64_checked_mul_some_iff (a b c : Std.U64) :
    U64.checked_mul a b = some c ↔ a.val * b.val ≤ U64.max ∧ c.val = a.val * b.val := by
  have h := U64.checked_mul_bv_spec a b
  cases hc : U64.checked_mul a b with
  | none =>
    rw [hc] at h
    constructor
    · intro heq; cases heq
    · rintro ⟨hle, _⟩; omega
  | some z =>
    rw [hc] at h
    constructor
    · intro heq; cases heq; exact ⟨h.1, h.2.1⟩
    · rintro ⟨_, hval⟩
      congr 1
      exact UScalar.eq_of_val_eq (h.2.1.trans hval.symm)

private theorem i64_checked_add_some_iff (a b c : Std.I64) :
    I64.checked_add a b = some c ↔
      I64.min ≤ a.val + b.val ∧ a.val + b.val ≤ I64.max ∧ c.val = a.val + b.val := by
  have h := I64.checked_add_bv_spec a b
  change match I64.checked_add a b with | some _ => _ | none => _ at h
  cases hc : I64.checked_add a b with
  | none =>
    rw [hc] at h
    constructor
    · intro heq; cases heq
    · rintro ⟨h1, h2, _⟩; exact False.elim (h ⟨h1, h2⟩)
  | some z =>
    rw [hc] at h
    constructor
    · intro heq; cases heq; exact ⟨h.1, h.2.1, h.2.2.1⟩
    · rintro ⟨_, _, hval⟩
      congr 1
      exact IScalar.eq_of_val_eq (h.2.2.1.trans hval.symm)

private theorem i64_checked_sub_some_iff (a b c : Std.I64) :
    I64.checked_sub a b = some c ↔
      I64.min ≤ a.val - b.val ∧ a.val - b.val ≤ I64.max ∧ c.val = a.val - b.val := by
  have h := I64.checked_sub_bv_spec a b
  change match I64.checked_sub a b with | some _ => _ | none => _ at h
  cases hc : I64.checked_sub a b with
  | none =>
    rw [hc] at h
    constructor
    · intro heq; cases heq
    · rintro ⟨h1, h2, _⟩; exact False.elim (h ⟨h1, h2⟩)
  | some z =>
    rw [hc] at h
    constructor
    · intro heq; cases heq; exact ⟨h.1, h.2.1, h.2.2.1⟩
    · rintro ⟨_, _, hval⟩
      congr 1
      exact IScalar.eq_of_val_eq (h.2.2.1.trans hval.symm)

private theorem u32_checked_add_some_iff (a b c : Std.U32) :
    U32.checked_add a b = some c ↔ a.val + b.val ≤ U32.max ∧ c.val = a.val + b.val := by
  have h := U32.checked_add_bv_spec a b
  cases hc : U32.checked_add a b with
  | none =>
    rw [hc] at h
    constructor
    · intro heq; cases heq
    · rintro ⟨hle, _⟩; omega
  | some z =>
    rw [hc] at h
    constructor
    · intro heq; cases heq; exact ⟨h.1, h.2.1⟩
    · rintro ⟨_, hval⟩
      congr 1
      exact UScalar.eq_of_val_eq (h.2.1.trans hval.symm)

private theorem u8_checked_add_some_iff (a b c : Std.U8) :
    U8.checked_add a b = some c ↔ a.val + b.val ≤ U8.max ∧ c.val = a.val + b.val := by
  have h := U8.checked_add_bv_spec a b
  cases hc : U8.checked_add a b with
  | none =>
    rw [hc] at h
    constructor
    · intro heq; cases heq
    · rintro ⟨hle, _⟩; omega
  | some z =>
    rw [hc] at h
    constructor
    · intro heq; cases heq; exact ⟨h.1, h.2.1⟩
    · rintro ⟨_, hval⟩
      congr 1
      exact UScalar.eq_of_val_eq (h.2.1.trans hval.symm)

private theorem u8_checked_sub_some_iff (a b c : Std.U8) :
    U8.checked_sub a b = some c ↔ b.val ≤ a.val ∧ c.val = a.val - b.val := by
  have h := U8.checked_sub_bv_spec a b
  cases hc : U8.checked_sub a b with
  | none =>
    rw [hc] at h
    constructor
    · intro heq; cases heq
    · rintro ⟨hle, _⟩; omega
  | some z =>
    rw [hc] at h
    constructor
    · intro heq; cases heq; exact ⟨h.1, h.2.1⟩
    · rintro ⟨_, hval⟩
      congr 1
      exact UScalar.eq_of_val_eq (h.2.1.trans hval.symm)

/-! ## 2. Tier 1A: Exact Arithmetic, Payouts, Bonds & Slashing -/

/-- Full soundness and completeness specification of `mul_div_u64`:
    never panics, returns `some res` iff `denom > 0` and `(a * b) / denom ≤ U64.max`,
    with exact integer quotient `res.val = (a.val * b.val) / denom.val`. -/
theorem mul_div_u64_spec (a b denom : Std.U64) :
    mul_div_u64 a b denom ⦃ o =>
      match o with
      | some res =>
        0 < denom.val ∧ (a.val * b.val) / denom.val ≤ U64.max ∧
        res.val = (a.val * b.val) / denom.val
      | none =>
        denom.val = 0 ∨ U64.max < (a.val * b.val) / denom.val ⦄ := by
  unfold mul_div_u64
  by_cases hd0 : denom = 0#u64
  · simp only [hd0, ↓reduceIte, WP.spec_ok]
    left; decide
  · simp only [hd0, ↓reduceIte, lift, bind_ok]
    have hd_pos : 0 < denom.val := by
      have hne : denom.val ≠ 0 := fun h => hd0 (UScalar.eq_of_val_eq (by simpa using h))
      omega
    have ha := a.hBounds
    have hb := b.hBounds
    simp only [UScalarTy.numBits] at ha hb
    have hmul_spec := U128.checked_mul_bv_spec (UScalar.cast .U128 a) (UScalar.cast .U128 b)
    have hca : (UScalar.cast .U128 a).val = a.val := u64_cast_u128_val a
    have hcb : (UScalar.cast .U128 b).val = b.val := u64_cast_u128_val b
    have hcd : (UScalar.cast .U128 denom).val = denom.val := u64_cast_u128_val denom
    have hprod_le : (UScalar.cast .U128 a).val * (UScalar.cast .U128 b).val ≤ U128.max := by
      rw [hca, hcb, u128_max_val]
      have ha' : a.val ≤ 2 ^ 64 - 1 := by omega
      have hb' : b.val ≤ 2 ^ 64 - 1 := by omega
      have hmul : a.val * b.val ≤ (2 ^ 64 - 1) * (2 ^ 64 - 1) := Nat.mul_le_mul ha' hb'
      omega
    cases hm : U128.checked_mul (UScalar.cast .U128 a) (UScalar.cast .U128 b) with
    | none =>
      rw [hm] at hmul_spec; omega
    | some prod =>
      rw [hm] at hmul_spec
      simp only [opt_branch_some, bind_ok]
      have hprod_val : prod.val = a.val * b.val := by rw [hmul_spec.2.1, hca, hcb]
      have hdiv_spec := U128.checked_div_bv_spec prod (UScalar.cast .U128 denom)
      cases hq : U128.checked_div prod (UScalar.cast .U128 denom) with
      | none =>
        rw [hq] at hdiv_spec; omega
      | some quot =>
        rw [hq] at hdiv_spec
        simp only [opt_branch_some, bind_ok]
        have hquot_val : quot.val = (a.val * b.val) / denom.val := by
          rw [hdiv_spec.2.1, hprod_val, hcd]
        have hmax_cast : (UScalar.cast .U128 core.num.U64.MAX).val = U64.max := by
          rw [u64_cast_u128_val, u64_max_eq]
        by_cases hgt : quot > UScalar.cast .U128 core.num.U64.MAX
        · simp only [hgt, ↓reduceIte, WP.spec_ok]
          right
          have hgt' : (UScalar.cast .U128 core.num.U64.MAX).val < quot.val := by
            simpa [gt_iff_lt] using hgt
          omega
        · simp only [hgt, ↓reduceIte, WP.spec_ok]
          have hle : quot.val ≤ U64.max := by
            have : ¬ ((UScalar.cast .U128 core.num.U64.MAX).val < quot.val) := by
              simpa [gt_iff_lt] using hgt
            omega
          refine ⟨hd_pos, by omega, ?_⟩
          rw [u128_cast_u64_val quot hle, hquot_val]

/-- When `0 < denom` and `b ≤ denom`, `mul_div_u64 a b denom` never overflows and
    returns `ok (some res)` with `res.val = (a.val * b.val) / denom.val ≤ a.val`. -/
theorem mul_div_u64_le_self (a b denom : Std.U64)
    (hd : 0 < denom.val) (hb : b.val ≤ denom.val) :
    ∃ res, mul_div_u64 a b denom = ok (some res) ∧
      res.val = (a.val * b.val) / denom.val ∧ res.val ≤ a.val := by
  have hle_a : (a.val * b.val) / denom.val ≤ a.val := by
    calc (a.val * b.val) / denom.val
        ≤ (a.val * denom.val) / denom.val := Nat.div_le_div_right (Nat.mul_le_mul_left a.val hb)
      _ = a.val := Nat.mul_div_cancel a.val hd
  have hle_max : (a.val * b.val) / denom.val ≤ U64.max := by
    have ha := a.hBounds
    simp only [UScalarTy.numBits] at ha
    rw [u64_max_val]
    omega
  have hspec := mul_div_u64_spec a b denom
  cases h : mul_div_u64 a b denom using Result.cases with
  | ret o =>
    rw [h, WP.spec_ok] at hspec
    cases o with
    | none => omega
    | some res => exact ⟨res, rfl, hspec.2.2, by omega⟩
  | vis i k => rw [h, WP.spec_vis] at hspec; exact False.elim hspec
  | div => rw [h, WP.spec_div] at hspec; exact False.elim hspec

/-- Exact characterization of `mul_div_u64` returning `ok (some res)`. -/
theorem mul_div_u64_eq_some_iff (a b denom res : Std.U64) :
    mul_div_u64 a b denom = ok (some res) ↔
      0 < denom.val ∧ (a.val * b.val) / denom.val ≤ U64.max ∧
      res.val = (a.val * b.val) / denom.val := by
  have hspec := mul_div_u64_spec a b denom
  cases h : mul_div_u64 a b denom using Result.cases with
  | ret o =>
    rw [h, WP.spec_ok] at hspec
    cases o with
    | none =>
      constructor
      · intro heq; simp at heq
      · rintro ⟨h1, h2, _⟩; omega
    | some r =>
      constructor
      · intro heq; simp at heq; subst heq; exact hspec
      · rintro ⟨_, _, hval⟩
        simp only [ok_inj_iff, Option.some.injEq]
        exact UScalar.eq_of_val_eq (hspec.2.2.trans hval.symm)
  | vis i k => rw [h, WP.spec_vis] at hspec; exact False.elim hspec
  | div => rw [h, WP.spec_div] at hspec; exact False.elim hspec

/-- Soundness and exact lamport conservation of `compute_payout`:
    whenever `compute_payout` returns `Ok split`, the inputs respect all bounds,
    `payment_amount + fee_amount + client_refund = escrow_lamports` with zero rounding loss,
    the fee matches `gross * fee_bps / 10000` (at most 25% of gross), and boundary scores behave
    exactly as specified. -/
theorem compute_payout_sound (escrow score threshold : Std.U64) (fee_bps : Std.U16)
    (split : PayoutSplit)
    (h : compute_payout escrow score threshold fee_bps = ok (.Ok split)) :
    score.val ≤ 1000000 ∧
    threshold.val ≤ 1000000 ∧
    fee_bps.val ≤ 2500 ∧
    split.payment_amount.val + split.fee_amount.val + split.client_refund.val = escrow.val ∧
    split.fee_amount.val =
      ((split.payment_amount.val + split.fee_amount.val) * fee_bps.val) / 10000 ∧
    split.fee_amount.val * 4 ≤ split.payment_amount.val + split.fee_amount.val ∧
    ((score.val < threshold.val ∨ threshold.val = 1000000) →
      split.payment_amount.val = 0 ∧ split.fee_amount.val = 0 ∧ split.client_refund = escrow) ∧
    ((score.val = 1000000 ∧ threshold.val < 1000000) →
      split.client_refund.val = 0 ∧ split.payment_amount.val + split.fee_amount.val = escrow.val) := by
  unfold compute_payout MAX_SCORE MAX_PROTOCOL_FEE_BPS BPS_DENOMINATOR at h
  by_cases hs : score > 1000000#u64
  · simp [hs] at h
  simp only [hs, ↓reduceIte] at h
  have hs_le : score.val ≤ 1000000 := by
    have : ¬ (1000000 < score.val) := by simpa [gt_iff_lt] using hs
    omega
  by_cases ht : threshold > 1000000#u64
  · simp [ht] at h
  simp only [ht, ↓reduceIte] at h
  have ht_le : threshold.val ≤ 1000000 := by
    have : ¬ (1000000 < threshold.val) := by simpa [gt_iff_lt] using ht
    omega
  by_cases hf : fee_bps > 2500#u16
  · simp [hf] at h
  simp only [hf, ↓reduceIte] at h
  have hf_le : fee_bps.val ≤ 2500 := by
    have : ¬ (2500 < fee_bps.val) := by simpa [gt_iff_lt] using hf
    omega
  by_cases hlt : score < threshold
  · simp only [hlt, ↓reduceIte, ok_inj_iff] at h
    cases h
    have hlt' : score.val < threshold.val := by simpa using hlt
    refine ⟨hs_le, ht_le, hf_le, ?_, ?_, ?_, ?_, ?_⟩
    · simp
    · simp
    · simp
    · intro _; exact ⟨rfl, rfl, rfl⟩
    · intro ⟨hs1, _⟩; omega
  · simp only [hlt, ↓reduceIte, lift, bind_ok] at h
    have hge : threshold.val ≤ score.val := by
      have : ¬ (score.val < threshold.val) := by simpa using hlt
      omega
    cases hsub0 : U64.checked_sub 1000000#u64 threshold with
    | none => simp [hsub0] at h
    | some range =>
      simp only [hsub0, ok_or_some_eq, bind_ok, try_branch_ok] at h
      have hrange_val : range.val = 1000000 - threshold.val := by
        simpa using ((u64_checked_sub_some_iff _ _ _).mp hsub0).2
      by_cases hr0 : range = 0#u64
      · simp only [hr0, ↓reduceIte, ok_inj_iff] at h
        cases h
        have hr0_val : range.val = 0 := by simp [hr0]
        refine ⟨hs_le, ht_le, hf_le, ?_, ?_, ?_, ?_, ?_⟩
        · simp
        · simp
        · simp
        · intro _; exact ⟨rfl, rfl, rfl⟩
        · intro ⟨_, htlt⟩; omega
      · simp only [hr0, ↓reduceIte] at h
        have hr_pos : 0 < range.val := by
          have : range.val ≠ 0 := fun hz => hr0 (UScalar.eq_of_val_eq (by simpa using hz))
          omega
        cases hsub1 : U64.checked_sub score threshold with
        | none => simp [hsub1] at h
        | some num =>
          simp only [hsub1, ok_or_some_eq, bind_ok, try_branch_ok] at h
          have hnum := (u64_checked_sub_some_iff _ _ _).mp hsub1
          have hnum_val : num.val = score.val - threshold.val := hnum.2
          have hmd1 := mul_div_u64_le_self escrow num range hr_pos (by omega)
          rcases hmd1 with ⟨gross, hgross_eq, hgross_val, hgross_le⟩
          simp only [hgross_eq, bind_ok, ok_or_some_eq, try_branch_ok] at h
          have hfee_cast : (UScalar.cast .U64 fee_bps).val = fee_bps.val := u16_cast_u64_val fee_bps
          have hmd2 := mul_div_u64_le_self gross (UScalar.cast .U64 fee_bps) 10000#u64
            (by decide) (by rw [hfee_cast]; change fee_bps.val ≤ 10000; omega)
          rcases hmd2 with ⟨fee, hfee_eq, hfee_val, hfee_le⟩
          simp only [hfee_eq, bind_ok, ok_or_some_eq, try_branch_ok] at h
          cases hsub2 : U64.checked_sub gross fee with
          | none => simp [hsub2] at h
          | some pay =>
            simp only [hsub2, ok_or_some_eq, bind_ok, try_branch_ok] at h
            have hpay := (u64_checked_sub_some_iff _ _ _).mp hsub2
            cases hadd : U64.checked_add pay fee with
            | none => simp [hadd] at h
            | some total =>
              simp only [hadd, ok_or_some_eq, bind_ok, try_branch_ok] at h
              have htot := (u64_checked_add_some_iff _ _ _).mp hadd
              have htot_eq : total.val = gross.val := by omega
              by_cases hgt : total > escrow
              · simp [hgt] at h
              simp only [hgt, ↓reduceIte] at h
              cases hsub3 : U64.checked_sub escrow total with
              | none => simp [hsub3] at h
              | some ref =>
                simp only [hsub3, ok_or_some_eq, bind_ok, try_branch_ok, ok_inj_iff] at h
                cases h
                have href := (u64_checked_sub_some_iff _ _ _).mp hsub3
                have hfee_exact : fee.val = (gross.val * fee_bps.val) / 10000 := by
                  simpa [hfee_cast] using hfee_val
                have hfee_quarter : fee.val * 4 ≤ gross.val := by
                  have h1 : gross.val * fee_bps.val ≤ gross.val * 2500 :=
                    Nat.mul_le_mul_left gross.val hf_le
                  have h2 : fee.val ≤ (gross.val * 2500) / 10000 := by
                    rw [hfee_exact]; exact Nat.div_le_div_right h1
                  omega
                refine ⟨hs_le, ht_le, hf_le, ?_, ?_, ?_, ?_, ?_⟩
                · dsimp only; omega
                · dsimp only; rw [show pay.val + fee.val = gross.val by omega]; exact hfee_exact
                · dsimp only; omega
                · intro hcond; omega
                · rintro ⟨hs_max, _⟩
                  have hnum_eq_range : num.val = range.val := by omega
                  have hgross_full : gross.val = escrow.val := by
                    rw [hgross_val, hnum_eq_range]
                    exact Nat.mul_div_cancel escrow.val hr_pos
                  dsimp only; omega

/-- Completeness (zero overflow/underflow) of `compute_payout`:
    for EVERY `escrow`, `score ≤ MAX_SCORE`, `threshold ≤ MAX_SCORE`, and `fee_bps ≤ 2500`,
    `compute_payout` ALWAYS succeeds and conserves 100% of `escrow`. -/
theorem compute_payout_complete (escrow score threshold : Std.U64) (fee_bps : Std.U16)
    (hs : score.val ≤ 1000000) (ht : threshold.val ≤ 1000000) (hf : fee_bps.val ≤ 2500) :
    ∃ split, compute_payout escrow score threshold fee_bps = ok (.Ok split) ∧
      split.payment_amount.val + split.fee_amount.val + split.client_refund.val = escrow.val := by
  unfold compute_payout MAX_SCORE MAX_PROTOCOL_FEE_BPS BPS_DENOMINATOR
  have h1 : ¬ (score > 1000000#u64) := by
    simp only [gt_iff_lt, not_lt]; exact hs
  have h2 : ¬ (threshold > 1000000#u64) := by
    simp only [gt_iff_lt, not_lt]; exact ht
  have h3 : ¬ (fee_bps > 2500#u16) := by
    simp only [gt_iff_lt, not_lt]; exact hf
  simp only [h1, h2, h3, ↓reduceIte]
  by_cases hlt : score < threshold
  · simp only [hlt, ↓reduceIte]
    exact ⟨_, rfl, by simp⟩
  · simp only [hlt, ↓reduceIte, lift, bind_ok]
    have hge : threshold.val ≤ score.val := by
      have : ¬ (score.val < threshold.val) := by simpa using hlt
      omega
    have hsub0_spec := U64.checked_sub_bv_spec 1000000#u64 threshold
    cases hsub0 : U64.checked_sub 1000000#u64 threshold with
    | none =>
      rw [hsub0] at hsub0_spec
      have h1m : (1000000#u64 : Std.U64).val = 1000000 := by decide
      omega
    | some range =>
      rw [hsub0] at hsub0_spec
      simp only [ok_or_some_eq, bind_ok, try_branch_ok]
      have hrange_val : range.val = 1000000 - threshold.val := by simpa using hsub0_spec.2.1
      by_cases hr0 : range = 0#u64
      · simp only [hr0, ↓reduceIte]
        exact ⟨_, rfl, by simp⟩
      · simp only [hr0, ↓reduceIte]
        have hr_pos : 0 < range.val := by
          have : range.val ≠ 0 := fun hz => hr0 (UScalar.eq_of_val_eq (by simpa using hz))
          omega
        have hsub1_spec := U64.checked_sub_bv_spec score threshold
        cases hsub1 : U64.checked_sub score threshold with
        | none => rw [hsub1] at hsub1_spec; omega
        | some num =>
          rw [hsub1] at hsub1_spec
          simp only [ok_or_some_eq, bind_ok, try_branch_ok]
          have hnum_val : num.val = score.val - threshold.val := hsub1_spec.2.1
          rcases mul_div_u64_le_self escrow num range hr_pos (by omega) with
            ⟨gross, hgross_eq, _, hgross_le⟩
          simp only [hgross_eq, bind_ok, ok_or_some_eq, try_branch_ok]
          have hfee_cast : (UScalar.cast .U64 fee_bps).val = fee_bps.val := u16_cast_u64_val fee_bps
          rcases mul_div_u64_le_self gross (UScalar.cast .U64 fee_bps) 10000#u64
            (by decide) (by rw [hfee_cast]; change fee_bps.val ≤ 10000; omega) with
            ⟨fee, hfee_eq, _, hfee_le⟩
          simp only [hfee_eq, bind_ok, ok_or_some_eq, try_branch_ok]
          have hsub2_spec := U64.checked_sub_bv_spec gross fee
          cases hsub2 : U64.checked_sub gross fee with
          | none => rw [hsub2] at hsub2_spec; omega
          | some pay =>
            rw [hsub2] at hsub2_spec
            simp only [ok_or_some_eq, bind_ok, try_branch_ok]
            have hadd_spec := U64.checked_add_bv_spec pay fee
            cases hadd : U64.checked_add pay fee with
            | none =>
              rw [hadd] at hadd_spec
              have hgb := gross.hBounds
              simp only [UScalarTy.numBits] at hgb
              rw [u64_max_val] at hadd_spec
              omega
            | some total =>
              rw [hadd] at hadd_spec
              simp only [ok_or_some_eq, bind_ok, try_branch_ok]
              have htot_le : total.val ≤ escrow.val := by omega
              have hnotgt : ¬ (total > escrow) := by
                simp only [gt_iff_lt, not_lt]; exact htot_le
              simp only [hnotgt, ↓reduceIte]
              have hsub3_spec := U64.checked_sub_bv_spec escrow total
              cases hsub3 : U64.checked_sub escrow total with
              | none => rw [hsub3] at hsub3_spec; omega
              | some ref =>
                rw [hsub3] at hsub3_spec
                simp only [ok_or_some_eq, bind_ok, try_branch_ok]
                exact ⟨_, rfl, by dsimp only; omega⟩

/-- Score monotonicity of `compute_payout`: higher score never lowers gross payout
    (`payment_amount + fee_amount`) and never raises `client_refund`. -/
theorem compute_payout_monotone_in_score
    (escrow s1 s2 threshold : Std.U64) (fee_bps : Std.U16)
    (split1 split2 : PayoutSplit)
    (h1 : compute_payout escrow s1 threshold fee_bps = ok (.Ok split1))
    (h2 : compute_payout escrow s2 threshold fee_bps = ok (.Ok split2))
    (hle : s1.val ≤ s2.val) :
    split1.payment_amount.val + split1.fee_amount.val ≤
      split2.payment_amount.val + split2.fee_amount.val ∧
    split2.client_refund.val ≤ split1.client_refund.val := by
  have hs1 := compute_payout_sound escrow s1 threshold fee_bps split1 h1
  have hs2 := compute_payout_sound escrow s2 threshold fee_bps split2 h2
  suffices hgross : split1.payment_amount.val + split1.fee_amount.val ≤
      split2.payment_amount.val + split2.fee_amount.val by
    exact ⟨hgross, by omega⟩
  by_cases hlt1 : s1.val < threshold.val ∨ threshold.val = 1000000
  · have hz := hs1.2.2.2.2.2.2.1 hlt1
    omega
  · push Not at hlt1
    have hge1 : threshold.val ≤ s1.val := hlt1.1
    have ht_lt : threshold.val < 1000000 := by omega
    -- Extract exact gross formulas for both splits
    have hextract : ∀ (s : Std.U64) (sp : PayoutSplit),
        threshold.val ≤ s.val →
        compute_payout escrow s threshold fee_bps = ok (.Ok sp) →
        sp.payment_amount.val + sp.fee_amount.val =
          (escrow.val * (s.val - threshold.val)) / (1000000 - threshold.val) := by
      intro s sp hge hcp
      have hss := compute_payout_sound escrow s threshold fee_bps sp hcp
      unfold compute_payout MAX_SCORE MAX_PROTOCOL_FEE_BPS BPS_DENOMINATOR at hcp
      have hns : ¬ (s > 1000000#u64) := by
        simp only [gt_iff_lt, not_lt]; exact hss.1
      have hnt : ¬ (threshold > 1000000#u64) := by
        simp only [gt_iff_lt, not_lt]; exact hs1.2.1
      have hnf : ¬ (fee_bps > 2500#u16) := by
        simp only [gt_iff_lt, not_lt]; exact hs1.2.2.1
      have hnlt : ¬ (s < threshold) := by
        simp only [not_lt]; exact hge
      simp only [hns, hnt, hnf, hnlt, ↓reduceIte, lift, bind_ok] at hcp
      cases hsub0 : U64.checked_sub 1000000#u64 threshold with
      | none => simp [hsub0] at hcp
      | some range =>
        simp only [hsub0, ok_or_some_eq, bind_ok, try_branch_ok] at hcp
        have hr_val : range.val = 1000000 - threshold.val := by
          simpa using ((u64_checked_sub_some_iff _ _ _).mp hsub0).2
        have hr_ne : range ≠ 0#u64 := by
          intro heq
          have : range.val = 0 := by simp [heq]
          omega
        simp only [hr_ne, ↓reduceIte] at hcp
        cases hsub1 : U64.checked_sub s threshold with
        | none => simp [hsub1] at hcp
        | some num =>
          simp only [hsub1, ok_or_some_eq, bind_ok, try_branch_ok] at hcp
          have hnum_val : num.val = s.val - threshold.val :=
            ((u64_checked_sub_some_iff _ _ _).mp hsub1).2
          have hs_le : s.val ≤ 1000000 := hss.1
          have hmd1 := mul_div_u64_le_self escrow num range (by omega) (by omega)
          rcases hmd1 with ⟨gross, hgross_eq, hgross_val, _⟩
          simp only [hgross_eq, bind_ok, ok_or_some_eq, try_branch_ok] at hcp
          have hfee_cast : (UScalar.cast .U64 fee_bps).val = fee_bps.val := u16_cast_u64_val fee_bps
          rcases mul_div_u64_le_self gross (UScalar.cast .U64 fee_bps) 10000#u64
            (by decide) (by rw [hfee_cast]; change fee_bps.val ≤ 10000; have := hs1.2.2.1; omega) with
            ⟨fee, hfee_eq, _, hfee_le⟩
          simp only [hfee_eq, bind_ok, ok_or_some_eq, try_branch_ok] at hcp
          cases hsub2 : U64.checked_sub gross fee with
          | none => simp [hsub2] at hcp
          | some pay =>
            simp only [hsub2, ok_or_some_eq, bind_ok, try_branch_ok] at hcp
            have hpay := ((u64_checked_sub_some_iff _ _ _).mp hsub2).2
            cases hadd : U64.checked_add pay fee with
            | none => simp [hadd] at hcp
            | some total =>
              simp only [hadd, ok_or_some_eq, bind_ok, try_branch_ok] at hcp
              by_cases hgt : total > escrow
              · simp [hgt] at hcp
              simp only [hgt, ↓reduceIte] at hcp
              cases hsub3 : U64.checked_sub escrow total with
              | none => simp [hsub3] at hcp
              | some ref =>
                simp only [hsub3, ok_or_some_eq, bind_ok, try_branch_ok, ok_inj_iff] at hcp
                cases hcp
                dsimp only
                rw [show pay.val + fee.val = gross.val by omega, hgross_val, hnum_val, hr_val]
    rw [hextract s1 split1 hge1 h1, hextract s2 split2 (by omega) h2]
    exact Nat.div_le_div_right (Nat.mul_le_mul_left escrow.val (by omega))

/-- Exact iff characterization of `compute_challenge_bond`. -/
theorem compute_challenge_bond_iff (escrow : Std.U64) (mult : Std.U8) (bond : Std.U64) :
    compute_challenge_bond escrow mult = ok (.Ok bond) ↔
      2 ≤ mult.val ∧ mult.val ≤ 10 ∧
      escrow.val * mult.val ≤ U64.max ∧
      bond.val = escrow.val * mult.val := by
  unfold compute_challenge_bond MIN_CHALLENGE_BOND_MULTIPLIER MAX_CHALLENGE_BOND_MULTIPLIER
  have hmcast : (UScalar.cast .U64 mult).val = mult.val := u8_cast_u64_val mult
  constructor
  · intro h
    by_cases hlo : mult < 2#u8
    · simp [hlo] at h
    simp only [hlo, ↓reduceIte] at h
    by_cases hhi : mult > 10#u8
    · simp [hhi] at h
    simp only [hhi, ↓reduceIte, lift, bind_ok] at h
    cases hm : U64.checked_mul escrow (UScalar.cast .U64 mult) with
    | none => simp [hm, core.option.Option.ok_or_none] at h
    | some z =>
      rw [hm, core.option.Option.ok_or_some, ok_inj_iff] at h
      cases h
      have hz := (u64_checked_mul_some_iff _ _ _).mp hm
      have hlo' : 2 ≤ mult.val := by
        have : ¬ (mult.val < 2) := by simpa using hlo
        omega
      have hhi' : mult.val ≤ 10 := by
        have : ¬ (10 < mult.val) := by simpa [gt_iff_lt] using hhi
        omega
      exact ⟨hlo', hhi', by rw [← hmcast]; exact hz.1, by rw [← hmcast]; exact hz.2⟩
  · rintro ⟨hlo, hhi, hle, hval⟩
    have hnlo : ¬ (mult < 2#u8) := by simp only [not_lt]; exact hlo
    have hnhi : ¬ (mult > 10#u8) := by simp only [gt_iff_lt, not_lt]; exact hhi
    simp only [hnlo, hnhi, ↓reduceIte, lift, bind_ok]
    have hm : U64.checked_mul escrow (UScalar.cast .U64 mult) = some bond :=
      (u64_checked_mul_some_iff _ _ _).mpr ⟨by rw [hmcast]; exact hle, by rw [hmcast]; exact hval⟩
    rw [hm, core.option.Option.ok_or_some]

/-- Positive escrow implies strictly positive challenge bond in `[2*escrow, 10*escrow]`. -/
theorem compute_challenge_bond_pos (escrow : Std.U64) (mult : Std.U8) (bond : Std.U64)
    (hesc : 0 < escrow.val)
    (h : compute_challenge_bond escrow mult = ok (.Ok bond)) :
    0 < bond.val ∧ 2 * escrow.val ≤ bond.val ∧ bond.val ≤ 10 * escrow.val := by
  rcases (compute_challenge_bond_iff escrow mult bond).mp h with ⟨hlo, hhi, _, hval⟩
  refine ⟨?_, ?_, ?_⟩
  · rw [hval]; exact Nat.mul_pos hesc (by omega)
  · rw [hval, Nat.mul_comm escrow.val mult.val]; exact Nat.mul_le_mul_right escrow.val hlo
  · rw [hval, Nat.mul_comm escrow.val mult.val]; exact Nat.mul_le_mul_right escrow.val hhi

/-- Soundness and exact conservation of `compute_bond_slash`:
    `agent_share + treasury_share = bond_lamports` with zero rounding loss. -/
theorem compute_bond_slash_sound (bond : Std.U64) (treasury_bps : Std.U16)
    (split : BondSlashSplit)
    (h : compute_bond_slash bond treasury_bps = ok (.Ok split)) :
    0 < bond.val ∧
    split.agent_share.val + split.treasury_share.val = bond.val ∧
    split.treasury_share.val = (bond.val * treasury_bps.val) / 10000 := by
  unfold compute_bond_slash BPS_DENOMINATOR at h
  by_cases hb0 : bond = 0#u64
  · simp [hb0] at h
  simp only [hb0, ↓reduceIte, lift, bind_ok] at h
  have hb_pos : 0 < bond.val := by
    have : bond.val ≠ 0 := fun hz => hb0 (UScalar.eq_of_val_eq (by simpa using hz))
    omega
  have hcast : (UScalar.cast .U64 treasury_bps).val = treasury_bps.val := u16_cast_u64_val treasury_bps
  have hmd := mul_div_u64_spec bond (UScalar.cast .U64 treasury_bps) 10000#u64
  cases hres : mul_div_u64 bond (UScalar.cast .U64 treasury_bps) 10000#u64 using Result.cases with
  | vis i k => rw [hres, WP.spec_vis] at hmd; exact False.elim hmd
  | div => rw [hres, WP.spec_div] at hmd; exact False.elim hmd
  | ret o =>
    rw [hres, WP.spec_ok] at hmd
    simp only [hres, bind_ok] at h
    cases o with
    | none => simp at h
    | some tres =>
      simp only [ok_or_some_eq, bind_ok, try_branch_ok] at h
      cases hsub : U64.checked_sub bond tres with
      | none => simp [hsub] at h
      | some agent =>
        simp only [hsub, ok_or_some_eq, bind_ok, try_branch_ok] at h
        have hagent := (u64_checked_sub_some_iff _ _ _).mp hsub
        cases hadd : U64.checked_add agent tres with
        | none => simp [hadd] at h
        | some sum =>
          simp only [hadd, ok_or_some_eq, bind_ok, try_branch_ok] at h
          cases hne : (sum != bond) with
          | true => simp [hne] at h
          | false =>
            simp only [hne, Bool.false_eq_true, ↓reduceIte, ok_inj_iff] at h
            cases h
            refine ⟨hb_pos, ?_, ?_⟩
            · dsimp only; omega
            · dsimp only; simpa [hcast] using hmd.2.2

/-- Completeness (zero overflow/underflow) of `compute_bond_slash` whenever
    `bond > 0` and `treasury_bps ≤ 10000`. -/
theorem compute_bond_slash_complete (bond : Std.U64) (treasury_bps : Std.U16)
    (hb : 0 < bond.val) (ht : treasury_bps.val ≤ 10000) :
    ∃ split, compute_bond_slash bond treasury_bps = ok (.Ok split) ∧
      split.agent_share.val + split.treasury_share.val = bond.val ∧
      split.treasury_share.val = (bond.val * treasury_bps.val) / 10000 := by
  unfold compute_bond_slash BPS_DENOMINATOR
  have hbne : bond ≠ 0#u64 := by
    intro heq
    have : bond.val = 0 := by simp [heq]
    omega
  simp only [hbne, ↓reduceIte, lift, bind_ok]
  have hcast : (UScalar.cast .U64 treasury_bps).val = treasury_bps.val := u16_cast_u64_val treasury_bps
  rcases mul_div_u64_le_self bond (UScalar.cast .U64 treasury_bps) 10000#u64
    (by decide) (by rw [hcast]; exact ht) with ⟨tres, htres_eq, htres_val, htres_le⟩
  simp only [htres_eq, bind_ok, ok_or_some_eq, try_branch_ok]
  have hsub_spec := U64.checked_sub_bv_spec bond tres
  cases hsub : U64.checked_sub bond tres with
  | none => rw [hsub] at hsub_spec; omega
  | some agent =>
    rw [hsub] at hsub_spec
    simp only [ok_or_some_eq, bind_ok, try_branch_ok]
    have hadd_spec := U64.checked_add_bv_spec agent tres
    cases hadd : U64.checked_add agent tres with
    | none =>
      rw [hadd] at hadd_spec
      have hbb := bond.hBounds
      simp only [UScalarTy.numBits] at hbb
      rw [u64_max_val] at hadd_spec
      omega
    | some sum =>
      rw [hadd] at hadd_spec
      simp only [ok_or_some_eq, bind_ok, try_branch_ok]
      have hsum_eq : sum = bond := UScalar.eq_of_val_eq (by omega)
      have hnotne : ¬ (sum != bond) := by simp [hsum_eq]
      simp only [hnotne]
      exact ⟨_, rfl, by dsimp only; omega, by dsimp only; simpa [hcast] using htres_val⟩

/-! ## 3. Tier 1B: Config, Validation, Rate-Limit & Guard Soundness -/

/-- Exact iff characterization of `platform_bit_mask`: valid platforms are `0..=11`,
    each mapping to the distinct power-of-two bit `2^platform`. -/
theorem platform_bit_mask_iff (platform : Std.U8) (mask : Std.U16) :
    platform_bit_mask platform = ok (some mask) ↔
      platform.val ≤ 11 ∧ mask.val = 2 ^ platform.val := by
  unfold platform_bit_mask
  constructor
  · intro h
    match hp : platform.val with
    | 0 =>
      have : platform = 0#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 1#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | 1 =>
      have : platform = 1#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 2#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | 2 =>
      have : platform = 2#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 4#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | 3 =>
      have : platform = 3#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 8#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | 4 =>
      have : platform = 4#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 16#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | 5 =>
      have : platform = 5#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 32#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | 6 =>
      have : platform = 6#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 64#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | 7 =>
      have : platform = 7#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 128#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | 8 =>
      have : platform = 8#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 256#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | 9 =>
      have : platform = 9#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 512#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | 10 =>
      have : platform = 10#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 1024#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | 11 =>
      have : platform = 11#u8 := UScalar.eq_of_val_eq hp; subst this
      change ok (some 2048#u16) = ok (some mask) at h; rw [ok_inj_iff, Option.some.injEq] at h; subst h; decide
    | n + 12 =>
      exfalso
      split at h
      · have h0 : (0#8#uscalar : Std.U8).val = 0 := by decide
        omega
      · have h1 : (1#8#uscalar : Std.U8).val = 1 := by decide
        omega
      · have h2 : (2#8#uscalar : Std.U8).val = 2 := by decide
        omega
      · have h3 : (3#8#uscalar : Std.U8).val = 3 := by decide
        omega
      · have h4 : (4#8#uscalar : Std.U8).val = 4 := by decide
        omega
      · have h5 : (5#8#uscalar : Std.U8).val = 5 := by decide
        omega
      · have h6 : (6#8#uscalar : Std.U8).val = 6 := by decide
        omega
      · have h7 : (7#8#uscalar : Std.U8).val = 7 := by decide
        omega
      · have h8 : (8#8#uscalar : Std.U8).val = 8 := by decide
        omega
      · have h9 : (9#8#uscalar : Std.U8).val = 9 := by decide
        omega
      · have h10 : (10#8#uscalar : Std.U8).val = 10 := by decide
        omega
      · have h11 : (11#8#uscalar : Std.U8).val = 11 := by decide
        omega
      · rw [ok_inj_iff] at h; cases h
  · rintro ⟨hle, hval⟩
    match hp : platform.val with
    | 0 =>
      have h1 : platform = 0#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 1#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | 1 =>
      have h1 : platform = 1#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 2#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | 2 =>
      have h1 : platform = 2#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 4#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | 3 =>
      have h1 : platform = 3#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 8#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | 4 =>
      have h1 : platform = 4#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 16#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | 5 =>
      have h1 : platform = 5#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 32#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | 6 =>
      have h1 : platform = 6#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 64#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | 7 =>
      have h1 : platform = 7#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 128#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | 8 =>
      have h1 : platform = 8#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 256#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | 9 =>
      have h1 : platform = 9#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 512#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | 10 =>
      have h1 : platform = 10#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 1024#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | 11 =>
      have h1 : platform = 11#u8 := UScalar.eq_of_val_eq hp
      have h2 : mask = 2048#u16 := UScalar.eq_of_val_eq (by rw [hval, hp]; decide)
      subst h1; subst h2; rfl
    | n + 12 => omega

/-- Distinct valid platforms have bitwise-disjoint pause masks. -/
theorem platform_bit_mask_disjoint (p1 p2 : Std.U8) (m1 m2 : Std.U16)
    (h1 : platform_bit_mask p1 = ok (some m1))
    (h2 : platform_bit_mask p2 = ok (some m2))
    (hne : p1 ≠ p2) :
    (m1 &&& m2) = 0#u16 := by
  rcases (platform_bit_mask_iff p1 m1).mp h1 with ⟨hp1, hm1⟩
  rcases (platform_bit_mask_iff p2 m2).mp h2 with ⟨hp2, hm2⟩
  apply UScalar.eq_of_val_eq
  have hne_val : p1.val ≠ p2.val := fun h => hne (UScalar.eq_of_val_eq h)
  have hlt1 : 2 ^ p1.val < 65536 := by
    have := Nat.pow_lt_pow_right (by omega : 1 < 2) (by omega : p1.val < 16); omega
  have hlt2 : 2 ^ p2.val < 65536 := by
    have := Nat.pow_lt_pow_right (by omega : 1 < 2) (by omega : p2.val < 16); omega
  have h1_bv : m1.bv = BitVec.ofNat 16 (2 ^ p1.val) := by
    apply BitVec.eq_of_toNat_eq
    simp [UScalar.bv_toNat, hm1, Nat.mod_eq_of_lt hlt1]
  have h2_bv : m2.bv = BitVec.ofNat 16 (2 ^ p2.val) := by
    apply BitVec.eq_of_toNat_eq
    simp [UScalar.bv_toNat, hm2, Nat.mod_eq_of_lt hlt2]
  change (m1.bv &&& m2.bv).toNat = 0
  rw [h1_bv, h2_bv, BitVec.toNat_and, BitVec.toNat_ofNat, BitVec.toNat_ofNat]
  change (2 ^ p1.val % 65536) &&& (2 ^ p2.val % 65536) = 0
  rw [Nat.mod_eq_of_lt hlt1, Nat.mod_eq_of_lt hlt2]
  rw [show 2 ^ p1.val = 1 <<< p1.val by simp [Nat.shiftLeft_eq],
      show 2 ^ p2.val = 1 <<< p2.val by simp [Nat.shiftLeft_eq]]
  apply Nat.eq_of_testBit_eq
  intro i
  simp only [Nat.testBit_and, Nat.testBit_shiftLeft, Nat.zero_testBit]
  by_cases hi1 : p1.val ≤ i
  · by_cases hi2 : p2.val ≤ i
    · simp only [hi1, hi2, decide_true, Bool.true_and]
      have htb : ∀ k, Nat.testBit 1 k = decide (k = 0) := by
        intro k
        cases k with
        | zero => decide
        | succ m => simp [Nat.testBit_succ]
      rw [htb, htb]
      by_cases heq1 : i - p1.val = 0
      · have heq2 : i - p2.val ≠ 0 := by omega
        simp [heq1, heq2]
      · simp [heq1]
    · simp [hi2]
  · simp [hi1]

/-- Pure specification of `effective_i64_override`. -/
def effectiveI64OverrideVal (override_val : Std.U32) (default_val : Std.I64) : ℤ :=
  if 0 < override_val.val then (override_val.val : ℤ) else default_val.val

theorem effective_i64_override_spec (override_val : Std.U32) (default_val : Std.I64) :
    ∃ v, effective_i64_override override_val default_val = ok v ∧
      v.val = effectiveI64OverrideVal override_val default_val := by
  unfold effective_i64_override effectiveI64OverrideVal
  by_cases h : override_val > 0#u32
  · have hpos : 0 < override_val.val := by simpa [gt_iff_lt] using h
    simp only [h, hpos, ↓reduceIte]
    exact ⟨_, rfl, u32_hcast_i64_val override_val⟩
  · have hnpos : ¬ (0 < override_val.val) := by simpa [gt_iff_lt] using h
    simp only [h, hnpos, ↓reduceIte]
    exact ⟨_, rfl, rfl⟩

theorem min_attestation_delay_for_platform_spec (platform : Std.U8) :
    min_attestation_delay_for_platform platform =
      ok (if platform = PLATFORM_ONCHAIN_ACTION then 60#u32 else 3600#u32) := by
  unfold min_attestation_delay_for_platform MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS
    MIN_STANDARD_ATTESTATION_DELAY_SECONDS
  split_ifs <;> rfl

theorem min_challenge_window_for_platform_spec (platform : Std.U8) :
    min_challenge_window_for_platform platform =
      ok (if platform = PLATFORM_ONCHAIN_ACTION then 900#u32 else 3600#u32) := by
  unfold min_challenge_window_for_platform MIN_ONCHAIN_ACTION_CHALLENGE_WINDOW_SECONDS
    MIN_STANDARD_CHALLENGE_WINDOW_SECONDS
  split_ifs <;> rfl

theorem max_deadline_horizon_for_platform_spec (platform : Std.U8) :
    max_deadline_horizon_for_platform platform =
      ok (if platform = PLATFORM_ONCHAIN_ACTION then 7776000#i64 else 31536000#i64) := by
  unfold max_deadline_horizon_for_platform MAX_ONCHAIN_ACTION_DEADLINE_HORIZON_SECONDS
    MAX_TASK_DEADLINE_HORIZON_SECONDS
  split_ifs <;> rfl

/-- Exact iff characterization of `check_optional_override_bounds`. -/
theorem check_optional_override_bounds_iff (val min_val max_val : Std.U32) :
    check_optional_override_bounds val min_val max_val = ok (.Ok ()) ↔
      val.val = 0 ∨ (min_val.val ≤ val.val ∧ val.val ≤ max_val.val) := by
  unfold check_optional_override_bounds
  by_cases h0 : val = 0#u32
  · simp only [h0, ↓reduceIte, true_iff]; left; decide
  · have hne : val.val ≠ 0 := fun hz => h0 (UScalar.eq_of_val_eq (by simpa using hz))
    simp only [h0, ↓reduceIte]
    by_cases hlt : val < min_val
    · have hlt' : val.val < min_val.val := by simpa using hlt
      simp only [hlt, ↓reduceIte, ok_inj_iff]; constructor
      · intro h; cases h
      · intro hc; omega
    · have hge : min_val.val ≤ val.val := by
        have : ¬ (val.val < min_val.val) := by simpa using hlt
        omega
      simp only [hlt, ↓reduceIte]
      by_cases hgt : val > max_val
      · have hgt' : max_val.val < val.val := by simpa [gt_iff_lt] using hgt
        simp only [hgt, ↓reduceIte, ok_inj_iff]; constructor
        · intro h; cases h
        · intro hc; omega
      · have hle : val.val ≤ max_val.val := by
          have : ¬ (max_val.val < val.val) := by simpa [gt_iff_lt] using hgt
          omega
        simp only [hgt, ↓reduceIte, true_iff]; right; exact ⟨hge, hle⟩

/-- Exact iff characterization of `check_session_permission`. -/
theorem check_session_permission_iff
    (session : CoreSessionState) (required_bit : Std.U8) (now : Std.I64) :
    check_session_permission session required_bit now = ok (.Ok ()) ↔
      (session.allowed_instructions &&& required_bit).val ≠ 0 ∧
      (0 < session.expires_at.val → now.val < session.expires_at.val) := by
  unfold check_session_permission
  simp only [lift, bind_ok]
  by_cases hbit : (session.allowed_instructions &&& required_bit) = 0#u8
  · simp only [hbit, ↓reduceIte, ok_inj_iff]
    constructor
    · intro h; cases h
    · rintro ⟨hne, _⟩; exact False.elim (hne (by simp))
  · have hbit_nz : (session.allowed_instructions &&& required_bit).val ≠ 0 :=
      fun hz => hbit (UScalar.eq_of_val_eq (by simpa using hz))
    simp only [hbit, ↓reduceIte]
    by_cases hexp : session.expires_at > 0#i64
    · have hexp' : 0 < session.expires_at.val := by simpa [gt_iff_lt] using hexp
      simp only [hexp, ↓reduceIte]
      by_cases hnow : now >= session.expires_at
      · have hnow' : session.expires_at.val ≤ now.val := by simpa [ge_iff_le] using hnow
        simp only [hnow, ↓reduceIte, ok_inj_iff]
        constructor
        · intro h; cases h
        · rintro ⟨_, hlt⟩; have := hlt hexp'; omega
      · have hnow' : now.val < session.expires_at.val := by
          have : ¬ (session.expires_at.val ≤ now.val) := by simpa [ge_iff_le] using hnow
          omega
        simp only [hnow, ↓reduceIte, true_iff]
        exact ⟨hbit_nz, fun _ => hnow'⟩
    · have hexp' : ¬ (0 < session.expires_at.val) := by simpa [gt_iff_lt] using hexp
      simp only [hexp, ↓reduceIte, true_iff]
      exact ⟨hbit_nz, fun h => False.elim (hexp' h)⟩

/-- Exact iff characterization of `check_bundle_requirement`. -/
theorem check_bundle_requirement_iff (mode : ClaimBundleMode) (bundle_satisfied : Bool) :
    check_bundle_requirement mode bundle_satisfied = ok (.Ok ()) ↔
      mode = .Standalone ∨ bundle_satisfied = true := by
  unfold check_bundle_requirement
  cases mode <;> cases bundle_satisfied <;> simp

/-- Exact characterization of `required_claim_bundle_mode`. -/
theorem required_claim_bundle_mode_spec
    (platform verification_kind requires_approval : Std.U8) :
    required_claim_bundle_mode platform verification_kind requires_approval =
      ok (if verification_kind = VERIFICATION_KIND_DETERMINISTIC_ATTESTED ∧
             requires_approval = 0#u8
          then .AtomicVerifiedM2
          else if platform = PLATFORM_ONCHAIN_ACTION ∨ platform = PLATFORM_LEAN_PROOF
          then .AtomicSubmitM1
          else .Standalone) := by
  unfold required_claim_bundle_mode
  split_ifs <;> simp_all

/-- Exact iff characterization of `validate_strike_cooldown`. -/
theorem validate_strike_cooldown_iff (last_strike_at now : Std.I64) :
    validate_strike_cooldown last_strike_at now = ok (.Ok ()) ↔
      last_strike_at.val ≤ 0 ∨
      min I64.max (last_strike_at.val + 60) ≤ now.val := by
  unfold validate_strike_cooldown SCORE_ZERO_COOLDOWN_SECONDS
  by_cases hpos : last_strike_at > 0#i64
  · have hpos' : 0 < last_strike_at.val := by simpa [gt_iff_lt] using hpos
    simp only [hpos, ↓reduceIte, lift, bind_ok]
    have hsat : (core.num.I64.saturating_add last_strike_at 60#i64).val =
        min I64.max (last_strike_at.val + 60) :=
      i64_saturating_add_nonneg_right last_strike_at 60#i64 (by decide)
    by_cases hlt : now < core.num.I64.saturating_add last_strike_at 60#i64
    · have hlt' : now.val < min I64.max (last_strike_at.val + 60) := by
        rw [← hsat]; simpa using hlt
      simp only [hlt, ↓reduceIte, ok_inj_iff]
      constructor
      · intro h; cases h
      · intro hc; omega
    · have hge' : min I64.max (last_strike_at.val + 60) ≤ now.val := by
        rw [← hsat]; have : ¬ (now.val < (core.num.I64.saturating_add last_strike_at 60#i64).val) :=
          by simpa using hlt
        omega
      simp only [hlt, ↓reduceIte, true_iff]
      right; exact hge'
  · have hle' : last_strike_at.val ≤ 0 := by
      have : ¬ (0 < last_strike_at.val) := by simpa [gt_iff_lt] using hpos
      omega
    simp only [hpos, ↓reduceIte, true_iff]
    left; exact hle'

/-- Exact iff characterization of all 12 parameter invariants checked by `validate_update_params`. -/
theorem validate_update_params_iff
    (protocol_fee_bps : Std.U16) (quality_threshold : Std.U64)
    (challenge_window_seconds verification_timeout_seconds
      attestation_delay_seconds staleness_window_seconds : Std.I64)
    (max_concurrent_claims challenge_bond_multiplier : Std.U8)
    (bond_slash_treasury_bps : Std.U16) (rate_limit_window_seconds : Std.I64)
    (max_tasks_per_rate_window : Std.U32)
    (dispute_resolution_window_seconds : Std.I64) :
    validate_update_params protocol_fee_bps quality_threshold challenge_window_seconds
      verification_timeout_seconds attestation_delay_seconds staleness_window_seconds
      max_concurrent_claims challenge_bond_multiplier bond_slash_treasury_bps
      rate_limit_window_seconds max_tasks_per_rate_window dispute_resolution_window_seconds
      = ok (.Ok ()) ↔
      100 ≤ protocol_fee_bps.val ∧ protocol_fee_bps.val ≤ 2500 ∧
      quality_threshold.val < 1000000 ∧
      0 < challenge_window_seconds.val ∧
      0 < verification_timeout_seconds.val ∧
      0 < attestation_delay_seconds.val ∧
      0 < staleness_window_seconds.val ∧
      min I64.max (attestation_delay_seconds.val + staleness_window_seconds.val) <
        verification_timeout_seconds.val ∧
      max_concurrent_claims.val ≠ 0 ∧
      2 ≤ challenge_bond_multiplier.val ∧ challenge_bond_multiplier.val ≤ 10 ∧
      bond_slash_treasury_bps.val ≤ 10000 ∧
      60 ≤ rate_limit_window_seconds.val ∧ rate_limit_window_seconds.val ≤ 86400 ∧
      1 ≤ max_tasks_per_rate_window.val ∧ max_tasks_per_rate_window.val ≤ 100 ∧
      (dispute_resolution_window_seconds.val = 0 ∨
        (3600 ≤ dispute_resolution_window_seconds.val ∧
         dispute_resolution_window_seconds.val ≤ 2592000)) := by
  unfold validate_update_params MIN_PROTOCOL_FEE_BPS MAX_PROTOCOL_FEE_BPS MAX_SCORE
    MIN_CHALLENGE_BOND_MULTIPLIER MAX_CHALLENGE_BOND_MULTIPLIER BPS_DENOMINATOR
    MIN_RATE_LIMIT_WINDOW_SECONDS MAX_RATE_LIMIT_WINDOW_SECONDS
    MIN_TASKS_PER_RATE_WINDOW MAX_TASKS_PER_RATE_WINDOW_CEILING
    MIN_DISPUTE_RESOLUTION_WINDOW_SECONDS MAX_DISPUTE_RESOLUTION_WINDOW_SECONDS
  simp only [lift, bind_ok]
  have hcast : (UScalar.cast .U64 bond_slash_treasury_bps).val = bond_slash_treasury_bps.val :=
    u16_cast_u64_val bond_slash_treasury_bps
  by_cases h1 : protocol_fee_bps < 100#u16
  · have h1' : protocol_fee_bps.val < 100 := by simpa using h1
    simp only [h1, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h1, ↓reduceIte]
  have h1' : 100 ≤ protocol_fee_bps.val := by
    have : ¬ (protocol_fee_bps.val < 100) := by simpa using h1
    omega
  by_cases h2 : protocol_fee_bps > 2500#u16
  · have h2' : 2500 < protocol_fee_bps.val := by simpa [gt_iff_lt] using h2
    simp only [h2, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h2, ↓reduceIte]
  have h2' : protocol_fee_bps.val ≤ 2500 := by
    have : ¬ (2500 < protocol_fee_bps.val) := by simpa [gt_iff_lt] using h2
    omega
  by_cases h3 : quality_threshold >= 1000000#u64
  · have h3' : 1000000 ≤ quality_threshold.val := by simpa [ge_iff_le] using h3
    simp only [h3, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h3, ↓reduceIte]
  have h3' : quality_threshold.val < 1000000 := by
    have : ¬ (1000000 ≤ quality_threshold.val) := by simpa [ge_iff_le] using h3
    omega
  by_cases h4 : challenge_window_seconds <= 0#i64
  · have h4' : challenge_window_seconds.val ≤ 0 := by simpa using h4
    simp only [h4, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h4, ↓reduceIte]
  have h4' : 0 < challenge_window_seconds.val := by
    have : ¬ (challenge_window_seconds.val ≤ 0) := by simpa using h4
    omega
  by_cases h5 : verification_timeout_seconds <= 0#i64
  · have h5' : verification_timeout_seconds.val ≤ 0 := by simpa using h5
    simp only [h5, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h5, ↓reduceIte]
  have h5' : 0 < verification_timeout_seconds.val := by
    have : ¬ (verification_timeout_seconds.val ≤ 0) := by simpa using h5
    omega
  by_cases h6 : attestation_delay_seconds <= 0#i64
  · have h6' : attestation_delay_seconds.val ≤ 0 := by simpa using h6
    simp only [h6, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h6, ↓reduceIte]
  have h6' : 0 < attestation_delay_seconds.val := by
    have : ¬ (attestation_delay_seconds.val ≤ 0) := by simpa using h6
    omega
  by_cases h7 : staleness_window_seconds <= 0#i64
  · have h7' : staleness_window_seconds.val ≤ 0 := by simpa using h7
    simp only [h7, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h7, ↓reduceIte]
  have h7' : 0 < staleness_window_seconds.val := by
    have : ¬ (staleness_window_seconds.val ≤ 0) := by simpa using h7
    omega
  have hsat := i64_saturating_add_nonneg_right attestation_delay_seconds staleness_window_seconds (by omega)
  by_cases h8 : verification_timeout_seconds <= core.num.I64.saturating_add attestation_delay_seconds staleness_window_seconds
  · have h8' : verification_timeout_seconds.val ≤ min I64.max (attestation_delay_seconds.val + staleness_window_seconds.val) := by
      rw [← hsat]; simpa using h8
    simp only [h8, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h8, ↓reduceIte]
  have h8' : min I64.max (attestation_delay_seconds.val + staleness_window_seconds.val) < verification_timeout_seconds.val := by
    rw [← hsat]
    have : ¬ (verification_timeout_seconds.val ≤ (core.num.I64.saturating_add attestation_delay_seconds staleness_window_seconds).val) := by simpa using h8
    omega
  by_cases h9 : max_concurrent_claims = 0#u8
  · have h0u8 : (0#u8 : Std.U8).val = 0 := by decide
    simp only [h9, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h9, ↓reduceIte]
  have h9' : max_concurrent_claims.val ≠ 0 := fun hz => h9 (UScalar.eq_of_val_eq (by simpa using hz))
  by_cases h10 : challenge_bond_multiplier < 2#u8
  · have h10' : challenge_bond_multiplier.val < 2 := by simpa using h10
    simp only [h10, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h10, ↓reduceIte]
  have h10' : 2 ≤ challenge_bond_multiplier.val := by
    have : ¬ (challenge_bond_multiplier.val < 2) := by simpa using h10
    omega
  by_cases h11 : challenge_bond_multiplier > 10#u8
  · have h11' : 10 < challenge_bond_multiplier.val := by simpa [gt_iff_lt] using h11
    simp only [h11, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h11, ↓reduceIte]
  have h11' : challenge_bond_multiplier.val ≤ 10 := by
    have : ¬ (10 < challenge_bond_multiplier.val) := by simpa [gt_iff_lt] using h11
    omega
  by_cases h12 : UScalar.cast .U64 bond_slash_treasury_bps > 10000#u64
  · have h12' : 10000 < bond_slash_treasury_bps.val := by rw [← hcast]; simpa [gt_iff_lt] using h12
    simp only [h12, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h12, ↓reduceIte]
  have h12' : bond_slash_treasury_bps.val ≤ 10000 := by
    have : ¬ (10000 < (UScalar.cast .U64 bond_slash_treasury_bps).val) := by simpa [gt_iff_lt] using h12
    omega
  by_cases h13 : rate_limit_window_seconds < 60#i64
  · have h13' : rate_limit_window_seconds.val < 60 := by simpa using h13
    simp only [h13, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h13, ↓reduceIte]
  have h13' : 60 ≤ rate_limit_window_seconds.val := by
    have : ¬ (rate_limit_window_seconds.val < 60) := by simpa using h13
    omega
  by_cases h14 : rate_limit_window_seconds > 86400#i64
  · have h14' : 86400 < rate_limit_window_seconds.val := by simpa [gt_iff_lt] using h14
    simp only [h14, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h14, ↓reduceIte]
  have h14' : rate_limit_window_seconds.val ≤ 86400 := by
    have : ¬ (86400 < rate_limit_window_seconds.val) := by simpa [gt_iff_lt] using h14
    omega
  by_cases h15 : max_tasks_per_rate_window < 1#u32
  · have h15' : max_tasks_per_rate_window.val < 1 := by simpa using h15
    simp only [h15, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h15, ↓reduceIte]
  have h15' : 1 ≤ max_tasks_per_rate_window.val := by
    have : ¬ (max_tasks_per_rate_window.val < 1) := by simpa using h15
    omega
  by_cases h16 : max_tasks_per_rate_window > 100#u32
  · have h16' : 100 < max_tasks_per_rate_window.val := by simpa [gt_iff_lt] using h16
    simp only [h16, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
  simp only [h16, ↓reduceIte]
  have h16' : max_tasks_per_rate_window.val ≤ 100 := by
    have : ¬ (100 < max_tasks_per_rate_window.val) := by simpa [gt_iff_lt] using h16
    omega
  by_cases h17 : dispute_resolution_window_seconds != 0#i64
  · have h17' : dispute_resolution_window_seconds.val ≠ 0 := by
      simp [bne_iff_ne, iscalar_eq_iff] at h17; exact h17
    simp only [h17, ↓reduceIte]
    by_cases h18 : dispute_resolution_window_seconds < 3600#i64
    · have h18' : dispute_resolution_window_seconds.val < 3600 := by simpa using h18
      simp only [h18, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
    simp only [h18, ↓reduceIte]
    have h18' : 3600 ≤ dispute_resolution_window_seconds.val := by
      have : ¬ (dispute_resolution_window_seconds.val < 3600) := by simpa using h18
      omega
    by_cases h19 : dispute_resolution_window_seconds > 2592000#i64
    · have h19' : 2592000 < dispute_resolution_window_seconds.val := by simpa [gt_iff_lt] using h19
      simp only [h19, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]; omega
    simp only [h19, ↓reduceIte, true_iff]
    have h19' : dispute_resolution_window_seconds.val ≤ 2592000 := by
      have : ¬ (2592000 < dispute_resolution_window_seconds.val) := by simpa [gt_iff_lt] using h19
      omega
    exact ⟨h1', h2', h3', h4', h5', h6', h7', h8', h9', h10', h11', h12', h13', h14', h15', h16',
      Or.inr ⟨h18', h19'⟩⟩
  · have h17' : dispute_resolution_window_seconds.val = 0 := by
      simp [bne_iff_ne, iscalar_eq_iff] at h17; exact h17
    simp only [h17, Bool.false_eq_true, ↓reduceIte, true_iff]
    exact ⟨h1', h2', h3', h4', h5', h6', h7', h8', h9', h10', h11', h12', h13', h14', h15', h16',
      Or.inl h17'⟩

/-- Exact iff characterization of `validate_platform_and_kind`. -/
theorem validate_platform_and_kind_iff
    (platform : Std.U8) (content_hash_is_nonzero requires_approval : Bool)
    (verification_kind : Std.U8) (devnet_enabled : Bool) (escrow_lamports : Std.U64) :
    validate_platform_and_kind platform content_hash_is_nonzero requires_approval
      verification_kind devnet_enabled escrow_lamports = ok (.Ok ()) ↔
      verification_kind.val ≤ 1 ∧
      (platform.val = 10 → verification_kind.val = 1) ∧
      (platform.val = 11 →
        content_hash_is_nonzero = true ∧
        requires_approval = false ∧
        (verification_kind.val = 0 → devnet_enabled = true) ∧
        5000000 ≤ escrow_lamports.val) ∧
      (platform.val ≠ 10 → platform.val ≠ 11 → verification_kind.val = 0) := by
  unfold validate_platform_and_kind VERIFICATION_KIND_DETERMINISTIC_ATTESTED
    VERIFICATION_KIND_ORACLE_METRICS PLATFORM_LEAN_PROOF PLATFORM_ONCHAIN_ACTION
    MIN_CAMPAIGN_ESCROW_LAMPORTS
  split_ifs <;>
    simp_all [uscalar_eq_iff, gt_iff_lt, bne_iff_ne]

/-- `check_optional_override_bounds` always terminates cleanly with `ok`. -/
theorem check_optional_override_bounds_total (val min_val max_val : Std.U32) :
    ∃ r, check_optional_override_bounds val min_val max_val = ok r := by
  unfold check_optional_override_bounds
  split_ifs <;> exact ⟨_, rfl⟩

/-- Exact iff characterization of `validate_timing_overrides`. -/
theorem validate_timing_overrides_iff
    (global : CoreGlobalParams) (platform : Std.U8)
    (attestation_delay_override challenge_window_override
      verification_timeout_override : Std.U32) :
    validate_timing_overrides global platform attestation_delay_override
      challenge_window_override verification_timeout_override = ok (.Ok ()) ↔
      (attestation_delay_override.val = 0 ∨
        ((if platform.val = 11 then 60 else 3600) ≤ attestation_delay_override.val ∧
         attestation_delay_override.val ≤ 2592000)) ∧
      (challenge_window_override.val = 0 ∨
        ((if platform.val = 11 then 900 else 3600) ≤ challenge_window_override.val ∧
         challenge_window_override.val ≤ 604800)) ∧
      (verification_timeout_override.val = 0 ∨
        (86400 ≤ verification_timeout_override.val ∧
         verification_timeout_override.val ≤ 2592000)) ∧
      (platform.val = 11 →
        60 ≤ effectiveI64OverrideVal attestation_delay_override global.attestation_delay_seconds) ∧
      max I64.min (min I64.max
        (effectiveI64OverrideVal attestation_delay_override global.attestation_delay_seconds +
          global.staleness_window_seconds.val)) <
        effectiveI64OverrideVal verification_timeout_override global.verification_timeout_seconds := by
  unfold validate_timing_overrides MAX_ATTESTATION_DELAY_OVERRIDE_SECONDS
    MAX_CHALLENGE_WINDOW_OVERRIDE_SECONDS MIN_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS
    MAX_VERIFICATION_TIMEOUT_OVERRIDE_SECONDS PLATFORM_ONCHAIN_ACTION
    MIN_ONCHAIN_ACTION_ATTESTATION_DELAY_SECONDS
  rw [min_attestation_delay_for_platform_spec, min_challenge_window_for_platform_spec]
  simp only [bind_ok]
  rcases effective_i64_override_spec attestation_delay_override global.attestation_delay_seconds
    with ⟨eff_att, heff_att_eq, heff_att_val⟩
  rcases effective_i64_override_spec verification_timeout_override global.verification_timeout_seconds
    with ⟨eff_ver, heff_ver_eq, heff_ver_val⟩
  have h1 := check_optional_override_bounds_iff attestation_delay_override
    (if platform = PLATFORM_ONCHAIN_ACTION then 60#u32 else 3600#u32) 2592000#u32
  have h2 := check_optional_override_bounds_iff challenge_window_override
    (if platform = PLATFORM_ONCHAIN_ACTION then 900#u32 else 3600#u32) 604800#u32
  have h3 := check_optional_override_bounds_iff verification_timeout_override 86400#u32 2592000#u32
  have h60_cast : (UScalar.hcast .I64 (60#u32 : Std.U32)).val = 60 := by
    rw [u32_hcast_i64_val]; decide
  have hsat : (core.num.I64.saturating_add eff_att global.staleness_window_seconds).val =
      max I64.min (min I64.max (eff_att.val + global.staleness_window_seconds.val)) :=
    i64_saturating_add_val eff_att global.staleness_window_seconds
  rcases check_optional_override_bounds_total attestation_delay_override
      (if platform = PLATFORM_ONCHAIN_ACTION then 60#u32 else 3600#u32) 2592000#u32 with ⟨r1, hc1⟩
  rw [hc1] at h1 ⊢
  cases r1 with
  | Err e =>
    simp only [bind_ok, try_branch_err, try_from_residual_same, ok_inj_iff, err_eq_ok_iff, false_iff]
    intro hprop
    have hok : ok (.Err e : core.result.Result Unit CoreError) = ok (.Ok ()) := by
      apply h1.mpr
      have hmin : (if platform = PLATFORM_ONCHAIN_ACTION then (60#u32 : Std.U32) else 3600#u32).val =
          if platform.val = 11 then 60 else 3600 := by
        unfold PLATFORM_ONCHAIN_ACTION
        by_cases hp : platform = 11#u8
        · simp [hp]
        · have hp' : platform.val ≠ 11 := fun hv => hp (UScalar.eq_of_val_eq hv)
          simp [hp, hp']
      rw [hmin]; exact hprop.1
    rw [ok_inj_iff] at hok; cases hok
  | Ok _ =>
    have hc1_prop : attestation_delay_override.val = 0 ∨
        ((if platform.val = 11 then 60 else 3600) ≤ attestation_delay_override.val ∧
         attestation_delay_override.val ≤ 2592000) := by
      have hp := h1.mp rfl
      have hmin : (if platform = PLATFORM_ONCHAIN_ACTION then (60#u32 : Std.U32) else 3600#u32).val =
          if platform.val = 11 then 60 else 3600 := by
        unfold PLATFORM_ONCHAIN_ACTION
        by_cases hpe : platform = 11#u8
        · simp [hpe]
        · have hpe' : platform.val ≠ 11 := fun hv => hpe (UScalar.eq_of_val_eq hv)
          simp [hpe, hpe']
      rwa [hmin] at hp
    simp only [bind_ok, try_branch_ok]
    rcases check_optional_override_bounds_total challenge_window_override
        (if platform = PLATFORM_ONCHAIN_ACTION then 900#u32 else 3600#u32) 604800#u32 with ⟨r2, hc2⟩
    rw [hc2] at h2 ⊢
    cases r2 with
    | Err e =>
      simp only [bind_ok, try_branch_err, try_from_residual_same, ok_inj_iff, err_eq_ok_iff, false_iff]
      intro hprop
      have hok : ok (.Err e : core.result.Result Unit CoreError) = ok (.Ok ()) := by
        apply h2.mpr
        have hmin : (if platform = PLATFORM_ONCHAIN_ACTION then (900#u32 : Std.U32) else 3600#u32).val =
            if platform.val = 11 then 900 else 3600 := by
          unfold PLATFORM_ONCHAIN_ACTION
          by_cases hpe : platform = 11#u8
          · simp [hpe]
          · have hpe' : platform.val ≠ 11 := fun hv => hpe (UScalar.eq_of_val_eq hv)
            simp [hpe, hpe']
        rw [hmin]; exact hprop.2.1
      rw [ok_inj_iff] at hok; cases hok
    | Ok _ =>
      have hc2_prop : challenge_window_override.val = 0 ∨
          ((if platform.val = 11 then 900 else 3600) ≤ challenge_window_override.val ∧
           challenge_window_override.val ≤ 604800) := by
        have hp := h2.mp rfl
        have hmin : (if platform = PLATFORM_ONCHAIN_ACTION then (900#u32 : Std.U32) else 3600#u32).val =
            if platform.val = 11 then 900 else 3600 := by
          unfold PLATFORM_ONCHAIN_ACTION
          by_cases hpe : platform = 11#u8
          · simp [hpe]
          · have hpe' : platform.val ≠ 11 := fun hv => hpe (UScalar.eq_of_val_eq hv)
            simp [hpe, hpe']
        rwa [hmin] at hp
      simp only [bind_ok, try_branch_ok]
      rcases check_optional_override_bounds_total verification_timeout_override 86400#u32 2592000#u32 with ⟨r3, hc3⟩
      rw [hc3] at h3 ⊢
      cases r3 with
      | Err e =>
        simp only [bind_ok, try_branch_err, try_from_residual_same, ok_inj_iff, err_eq_ok_iff, false_iff]
        intro hprop
        have hok : ok (.Err e : core.result.Result Unit CoreError) = ok (.Ok ()) :=
          h3.mpr hprop.2.2.1
        rw [ok_inj_iff] at hok; cases hok
      | Ok _ =>
        have hc3_prop : verification_timeout_override.val = 0 ∨
            (86400 ≤ verification_timeout_override.val ∧
             verification_timeout_override.val ≤ 2592000) := h3.mp rfl
        simp only [bind_ok, try_branch_ok, heff_att_eq, heff_ver_eq, lift]
        by_cases hp11 : platform = 11#u8
        · have hp11v : platform.val = 11 := by simp [hp11]
          rw [ite_eq_left hp11]
          by_cases hatt : eff_att < UScalar.hcast .I64 60#u32
          · have hatt' : eff_att.val < 60 := by
              have : eff_att.val < (UScalar.hcast .I64 60#u32).val := by simpa using hatt
              omega
            simp only [hatt, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]
            intro hprop
            have := hprop.2.2.2.1 hp11v
            omega
          · have hatt' : 60 ≤ eff_att.val := by
              have : ¬ (eff_att.val < (UScalar.hcast .I64 60#u32).val) := by simpa using hatt
              omega
            simp only [hatt, ↓reduceIte]
            by_cases hord : eff_ver <= core.num.I64.saturating_add eff_att global.staleness_window_seconds
            · have hord' : eff_ver.val ≤ (core.num.I64.saturating_add eff_att global.staleness_window_seconds).val :=
                by simpa using hord
              simp only [hord, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]
              intro hprop
              have hlt := hprop.2.2.2.2
              rw [hsat, heff_att_val, heff_ver_val] at hord'
              exact not_lt_of_ge hord' hlt
            · have hord' : (core.num.I64.saturating_add eff_att global.staleness_window_seconds).val < eff_ver.val := by
                have : ¬ (eff_ver.val ≤ (core.num.I64.saturating_add eff_att global.staleness_window_seconds).val) :=
                  by simpa using hord
                omega
              rw [hsat, heff_att_val, heff_ver_val] at hord'
              simp only [hord, ↓reduceIte, true_iff]
              exact ⟨hc1_prop, hc2_prop, hc3_prop, fun _ => by omega, hord'⟩
        · have hp11v : platform.val ≠ 11 := fun hv => hp11 (UScalar.eq_of_val_eq hv)
          rw [ite_eq_right hp11]
          by_cases hord : eff_ver <= core.num.I64.saturating_add eff_att global.staleness_window_seconds
          · have hord' : eff_ver.val ≤ (core.num.I64.saturating_add eff_att global.staleness_window_seconds).val :=
              by simpa using hord
            simp only [hord, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]
            intro hprop
            have hlt := hprop.2.2.2.2
            rw [hsat, heff_att_val, heff_ver_val] at hord'
            exact not_lt_of_ge hord' hlt
          · have hord' : (core.num.I64.saturating_add eff_att global.staleness_window_seconds).val < eff_ver.val := by
              have : ¬ (eff_ver.val ≤ (core.num.I64.saturating_add eff_att global.staleness_window_seconds).val) :=
                by simpa using hord
              omega
            rw [hsat, heff_att_val, heff_ver_val] at hord'
            simp only [hord, ↓reduceIte, true_iff]
            exact ⟨hc1_prop, hc2_prop, hc3_prop, fun h => False.elim (hp11v h), hord'⟩

/-- Exact iff characterization of `rate_limit_window_expired`. -/
theorem rate_limit_window_expired_spec
    (client_rate : CoreClientRateState) (window_secs now : Std.I64) (expired : Bool)
    (h : rate_limit_window_expired client_rate window_secs now = ok (.Ok expired)) :
    (client_rate.is_initialized = false ∧ expired = true) ∨
    (client_rate.is_initialized = true ∧
      I64.min ≤ now.val - client_rate.window_start_ts.val ∧
      now.val - client_rate.window_start_ts.val ≤ I64.max ∧
      (expired = true ↔ window_secs.val ≤ now.val - client_rate.window_start_ts.val)) := by
  unfold rate_limit_window_expired at h
  cases hinit : client_rate.is_initialized with
  | false =>
    simp only [hinit, Bool.false_eq_true, ↓reduceIte, ok_inj_iff] at h
    cases h
    exact Or.inl ⟨rfl, rfl⟩
  | true =>
    simp only [hinit, ↓reduceIte, lift, bind_ok] at h
    cases hsub : I64.checked_sub now client_rate.window_start_ts with
    | none => simp [hsub] at h
    | some elapsed =>
      simp only [hsub, ok_or_some_eq, bind_ok, try_branch_ok, ok_inj_iff] at h
      cases h
      have hel := (i64_checked_sub_some_iff _ _ _).mp hsub
      refine Or.inr ⟨rfl, hel.1, hel.2.1, ?_⟩
      simp only [decide_eq_true_eq, ge_iff_le]
      rw [← hel.2.2]; rfl

/-- Soundness of `plan_rate_limit`: initializes state, enforces `1 ≤ tasks_in_window ≤ max`,
    monotonically increments `total_tasks_created` by 1, and resets or preserves the window start. -/
theorem plan_rate_limit_sound
    (client_rate : CoreClientRateState) (window_secs : Std.I64)
    (max_tasks : Std.U32) (now : Std.I64) (next_rate : CoreClientRateState)
    (h : plan_rate_limit client_rate window_secs max_tasks now = ok (.Ok next_rate)) :
    next_rate.is_initialized = true ∧
    next_rate.total_tasks_created.val = client_rate.total_tasks_created.val + 1 ∧
    1 ≤ next_rate.tasks_in_window.val ∧
    next_rate.tasks_in_window.val ≤ max_tasks.val ∧
    ((next_rate.window_start_ts = now ∧ next_rate.tasks_in_window.val = 1) ∨
     (client_rate.is_initialized = true ∧
      next_rate.window_start_ts = client_rate.window_start_ts ∧
      next_rate.tasks_in_window.val = client_rate.tasks_in_window.val + 1)) := by
  unfold plan_rate_limit rate_limit_window_expired at h
  cases hinit : client_rate.is_initialized with
  | false =>
    simp only [hinit, Bool.false_eq_true, ↓reduceIte, bind_ok, try_branch_ok] at h
    by_cases hmax : 1#u32 > max_tasks
    · simp [hmax] at h
    simp only [hmax, ↓reduceIte, lift, bind_ok, uncurry] at h
    cases hadd : U64.checked_add client_rate.total_tasks_created 1#u64 with
    | none => simp [hadd] at h
    | some tot =>
      simp only [hadd, ok_or_some_eq, bind_ok, try_branch_ok, ok_inj_iff] at h
      cases h
      have htot := ((u64_checked_add_some_iff _ _ _).mp hadd).2
      have h1le : 1 ≤ max_tasks.val := by
        have : ¬ (max_tasks.val < 1) := by simpa [gt_iff_lt] using hmax
        omega
      refine ⟨rfl, by simpa using htot, by dsimp only; decide, by simpa using h1le, Or.inl ⟨rfl, rfl⟩⟩
  | true =>
    simp only [hinit, ↓reduceIte, lift, bind_ok] at h
    cases hsub : I64.checked_sub now client_rate.window_start_ts with
    | none => simp [hsub] at h
    | some elapsed =>
      simp only [hsub, ok_or_some_eq, bind_ok, try_branch_ok] at h
      by_cases hexp : elapsed >= window_secs
      · simp only [hexp, decide_true, ↓reduceIte] at h
        by_cases hmax : 1#u32 > max_tasks
        · simp [hmax] at h
        simp only [hmax, ↓reduceIte, bind_ok, uncurry] at h
        cases hadd : U64.checked_add client_rate.total_tasks_created 1#u64 with
        | none => simp [hadd] at h
        | some tot =>
          simp only [hadd, ok_or_some_eq, bind_ok, try_branch_ok, ok_inj_iff] at h
          cases h
          have htot := ((u64_checked_add_some_iff _ _ _).mp hadd).2
          have h1le : 1 ≤ max_tasks.val := by
            have : ¬ (max_tasks.val < 1) := by simpa [gt_iff_lt] using hmax
            omega
          refine ⟨rfl, by simpa using htot, by dsimp only; decide, by simpa using h1le, Or.inl ⟨rfl, rfl⟩⟩
      · simp only [hexp, decide_false, Bool.false_eq_true, ↓reduceIte, bind_ok] at h
        cases hadd1 : U32.checked_add client_rate.tasks_in_window 1#u32 with
        | none => simp [hadd1] at h
        | some cnt =>
          simp only [hadd1, ok_or_some_eq, bind_ok, try_branch_ok] at h
          by_cases hmax : cnt > max_tasks
          · simp [hmax] at h
          simp only [hmax, ↓reduceIte] at h
          cases hadd2 : U64.checked_add client_rate.total_tasks_created 1#u64 with
          | none => simp [hadd2] at h
          | some tot =>
            simp only [hadd2, ok_or_some_eq, bind_ok, try_branch_ok, ok_inj_iff] at h
            cases h
            have hcnt : cnt.val = client_rate.tasks_in_window.val + 1 := by
              simpa using ((u32_checked_add_some_iff _ _ _).mp hadd1).2
            have htot : tot.val = client_rate.total_tasks_created.val + 1 := by
              simpa using ((u64_checked_add_some_iff _ _ _).mp hadd2).2
            have hle : cnt.val ≤ max_tasks.val := by
              have : ¬ (max_tasks.val < cnt.val) := by simpa [gt_iff_lt] using hmax
              omega
            refine ⟨rfl, htot, by dsimp only; omega, hle,
              Or.inr ⟨rfl, rfl, hcnt⟩⟩

/-- Exact iff characterization of `check_submit_content_len`. -/
theorem check_submit_content_len_iff (platform : Std.U8) (content_id_len : Std.U64) :
    check_submit_content_len platform content_id_len = ok (.Ok ()) ↔
      content_id_len.val ≤ 256 ∧
      ((platform.val = 11 ∨ platform.val = 10) → 0 < content_id_len.val) := by
  unfold check_submit_content_len PLATFORM_ONCHAIN_ACTION PLATFORM_LEAN_PROOF MAX_CONTENT_ID_LENGTH
  split_ifs <;>
    simp_all [uscalar_eq_iff, gt_iff_lt] <;>
    omega

/-- Exact characterization of `can_fallback_on_closed_payout_vault`. -/
theorem can_fallback_on_closed_payout_vault_spec
    (payout_route_kind : Std.U8) (payment_amount zero_byte_rent_floor : Std.U64) :
    can_fallback_on_closed_payout_vault payout_route_kind payment_amount zero_byte_rent_floor =
      ok (decide (payout_route_kind.val ≠ 2 ∨
          (0 < payment_amount.val ∧ payment_amount.val < zero_byte_rent_floor.val))) := by
  unfold can_fallback_on_closed_payout_vault PAYOUT_ROUTE_SYSTEM_WALLET
  by_cases hr : payout_route_kind != 2#u8
  · have hne : payout_route_kind.val ≠ 2 := by
      simp [bne_iff_ne, uscalar_eq_iff] at hr; exact hr
    simp [hr, hne]
  · have heq : payout_route_kind.val = 2 := by
      simp [bne_iff_ne, uscalar_eq_iff] at hr; exact hr
    simp only [hr, Bool.false_eq_true, ↓reduceIte, heq, ne_eq, not_true_eq_false, false_or]
    by_cases hp : payment_amount > 0#u64
    · have hp' : 0 < payment_amount.val := by simpa [gt_iff_lt] using hp
      simp only [hp, ↓reduceIte, hp', true_and]
      rfl
    · have hp' : ¬ (0 < payment_amount.val) := by simpa [gt_iff_lt] using hp
      simp [hp, hp']

/-- Exact iff characterization of `is_emergency_returnable_status`. -/
theorem is_emergency_returnable_status_iff (status : TaskStatusCore) :
    is_emergency_returnable_status status = ok true ↔
      status = .Open ∨ status = .Claimed := by
  cases status <;> simp [is_emergency_returnable_status]

/-- Exact iff characterization of `check_authority_dispute_window`. -/
theorem check_authority_dispute_window_iff
    (created_at dispute_window now : Std.I64) :
    check_authority_dispute_window created_at dispute_window now = ok (.Ok ()) ↔
      dispute_window.val ≤ 0 ∨
      (I64.min ≤ created_at.val + dispute_window.val ∧
       created_at.val + dispute_window.val ≤ I64.max ∧
       now.val ≤ created_at.val + dispute_window.val) := by
  unfold check_authority_dispute_window
  by_cases hw : dispute_window <= 0#i64
  · have hw' : dispute_window.val ≤ 0 := by simpa using hw
    simp only [hw, ↓reduceIte, true_iff]; left; exact hw'
  · have hw' : 0 < dispute_window.val := by
      have : ¬ (dispute_window.val ≤ 0) := by simpa using hw
      omega
    simp only [hw, ↓reduceIte, lift, bind_ok]
    cases hadd : I64.checked_add created_at dispute_window with
    | none =>
      have hspec := I64.checked_add_bv_spec created_at dispute_window
      change match I64.checked_add created_at dispute_window with | some _ => _ | none => _ at hspec
      rw [hadd] at hspec
      simp only [ok_or_none_eq, bind_ok, try_branch_err, try_from_residual_same, ok_inj_iff,
        err_eq_ok_iff, false_iff]
      rintro (hle | ⟨h1, h2, _⟩)
      · omega
      · exact hspec ⟨h1, h2⟩
    | some dl =>
      simp only [ok_or_some_eq, bind_ok, try_branch_ok]
      have hdl := (i64_checked_add_some_iff _ _ _).mp hadd
      by_cases hgt : now > dl
      · have hgt' : dl.val < now.val := by simpa [gt_iff_lt] using hgt
        simp only [hgt, ↓reduceIte, ok_inj_iff, err_eq_ok_iff, false_iff]
        rintro (hle | ⟨_, _, hle⟩) <;> omega
      · have hle' : now.val ≤ dl.val := by
          have : ¬ (dl.val < now.val) := by simpa [gt_iff_lt] using hgt
          omega
        simp only [hgt, ↓reduceIte, true_iff]
        right; exact ⟨hdl.1, hdl.2.1, by omega⟩

/-- Soundness of `apply_agent_completion_stats`. -/
theorem apply_agent_completion_stats_sound
    (agent next_agent : CoreAgentState) (payment_amount composite_score : Std.U64)
    (h : apply_agent_completion_stats agent payment_amount composite_score = ok (.Ok next_agent)) :
    next_agent.claimed_count = agent.claimed_count ∧
    next_agent.total_completed.val = agent.total_completed.val + 1 ∧
    next_agent.total_earned.val = agent.total_earned.val + payment_amount.val ∧
    next_agent.total_score_sum.val = agent.total_score_sum.val + composite_score.val ∧
    next_agent.total_tasks_claimed = agent.total_tasks_claimed ∧
    next_agent.total_challenges_lost = agent.total_challenges_lost ∧
    next_agent.last_strike_at = agent.last_strike_at := by
  unfold apply_agent_completion_stats at h
  simp only [lift, bind_ok] at h
  cases h1 : U64.checked_add agent.total_completed 1#u64 with
  | none => simp [h1] at h
  | some c =>
    simp only [h1, ok_or_some_eq, bind_ok, try_branch_ok] at h
    cases h2 : U64.checked_add agent.total_earned payment_amount with
    | none => simp [h2] at h
    | some e =>
      simp only [h2, ok_or_some_eq, bind_ok, try_branch_ok] at h
      cases h3 : U64.checked_add agent.total_score_sum composite_score with
      | none => simp [h3] at h
      | some s =>
        simp only [h3, ok_or_some_eq, bind_ok, try_branch_ok, ok_inj_iff] at h
        cases h
        have hc := ((u64_checked_add_some_iff _ _ _).mp h1).2
        have he := ((u64_checked_add_some_iff _ _ _).mp h2).2
        have hs := ((u64_checked_add_some_iff _ _ _).mp h3).2
        exact ⟨rfl, by simpa using hc, he, hs, rfl, rfl, rfl⟩

/-- Exact iff characterization of `plan_close_agent_state` (including `ISA-CHAIN-4` guard
    `total_tasks_claimed = 0`, preventing agents with prior claim history from closing/recreating
    state to wipe reputation or cooldown state). -/
theorem plan_close_agent_state_iff
    (agent : CoreAgentState) (caller_is_agent : Bool) (now : Std.I64) :
    plan_close_agent_state agent caller_is_agent now = ok (.Ok ()) ↔
      caller_is_agent = true ∧
      agent.claimed_count.val = 0 ∧
      agent.total_challenges_lost.val = 0 ∧
      agent.total_tasks_claimed.val = 0 ∧
      (agent.last_strike_at.val ≤ 0 ∨ min I64.max (agent.last_strike_at.val + 60) ≤ now.val) := by
  unfold plan_close_agent_state
  cases caller_is_agent with
  | false => simp
  | true =>
    simp only [↓reduceIte, true_and]
    by_cases hc : agent.claimed_count != 0#u8
    · have hne : agent.claimed_count.val ≠ 0 := by
        simp [bne_iff_ne, uscalar_eq_iff] at hc; exact hc
      simp [hc, hne]
    · have heq : agent.claimed_count.val = 0 := by
        simp [bne_iff_ne, uscalar_eq_iff] at hc; exact hc
      simp only [hc, Bool.false_eq_true, ↓reduceIte, heq, true_and]
      by_cases hl : agent.total_challenges_lost != 0#u64
      · have hne : agent.total_challenges_lost.val ≠ 0 := by
          simp [bne_iff_ne, uscalar_eq_iff] at hl; exact hl
        simp [hl, hne]
      · have heq2 : agent.total_challenges_lost.val = 0 := by
          simp [bne_iff_ne, uscalar_eq_iff] at hl; exact hl
        simp only [hl, Bool.false_eq_true, ↓reduceIte, heq2, true_and]
        by_cases htc : agent.total_tasks_claimed != 0#u64
        · have hne : agent.total_tasks_claimed.val ≠ 0 := by
            simp [bne_iff_ne, uscalar_eq_iff] at htc; exact htc
          simp [htc, hne]
        · have heq3 : agent.total_tasks_claimed.val = 0 := by
            simp [bne_iff_ne, uscalar_eq_iff] at htc; exact htc
          simp only [htc, Bool.false_eq_true, ↓reduceIte, heq3, true_and]
          exact validate_strike_cooldown_iff agent.last_strike_at now

/-- Exact iff characterization of `plan_create_session`. -/
theorem plan_create_session_iff
    (allowed_instructions : Std.U8) (duration_seconds : Std.I64)
    (is_self_delegation : Bool) (now : Std.I64) (session : CoreSessionState) :
    plan_create_session allowed_instructions duration_seconds is_self_delegation now =
        ok (.Ok session) ↔
      1 ≤ allowed_instructions.val ∧ allowed_instructions.val ≤ 3 ∧
      0 < duration_seconds.val ∧
      is_self_delegation = false ∧
      I64.min ≤ now.val + duration_seconds.val ∧
      now.val + duration_seconds.val ≤ I64.max ∧
      session.allowed_instructions = allowed_instructions ∧
      session.expires_at.val = now.val + duration_seconds.val := by
  unfold plan_create_session SESSION_DEFINED_BITS
  constructor
  · intro h
    by_cases h0 : allowed_instructions = 0#u8
    · simp [h0] at h
    simp only [h0, ↓reduceIte] at h
    by_cases hgt : allowed_instructions > 3#u8
    · simp [hgt] at h
    simp only [hgt, ↓reduceIte] at h
    by_cases hd : duration_seconds <= 0#i64
    · simp [hd] at h
    simp only [hd, ↓reduceIte] at h
    cases is_self_delegation with
    | true => simp at h
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte, lift, bind_ok] at h
      cases hadd : I64.checked_add now duration_seconds with
      | none => simp [hadd] at h
      | some exp =>
        simp only [hadd, ok_or_some_eq, bind_ok, try_branch_ok, ok_inj_iff] at h
        cases h
        have hexp := (i64_checked_add_some_iff _ _ _).mp hadd
        have h0' : 1 ≤ allowed_instructions.val := by
          have : allowed_instructions.val ≠ 0 := fun hz => h0 (UScalar.eq_of_val_eq (by simpa using hz))
          omega
        have hgt' : allowed_instructions.val ≤ 3 := by
          have : ¬ (3 < allowed_instructions.val) := by simpa [gt_iff_lt] using hgt
          omega
        have hd' : 0 < duration_seconds.val := by
          have : ¬ (duration_seconds.val ≤ 0) := by simpa using hd
          omega
        exact ⟨h0', hgt', hd', rfl, hexp.1, hexp.2.1, rfl, hexp.2.2⟩
  · rintro ⟨hlo, hhi, hd, hself, hmin, hmax, hall, hexp⟩
    have hn0 : allowed_instructions ≠ 0#u8 := by
      intro heq
      have : allowed_instructions.val = 0 := by simp [heq]
      omega
    have hngt : ¬ (allowed_instructions > 3#u8) := by simp only [gt_iff_lt, not_lt]; exact hhi
    have hnd : ¬ (duration_seconds <= 0#i64) := by simp only [not_le]; exact hd
    simp only [hn0, hngt, hnd, hself, Bool.false_eq_true, ↓reduceIte, lift, bind_ok]
    have hadd : I64.checked_add now duration_seconds = some session.expires_at :=
      (i64_checked_add_some_iff _ _ _).mpr ⟨hmin, hmax, hexp⟩
    simp only [hadd, ok_or_some_eq, bind_ok, try_branch_ok, ok_inj_iff]
    cases session
    simp only at hall
    subst hall
    rfl

/-! ## 4. Tier 1C: Per-Transition Lifecycle Soundness, Conservation & Completeness -/

/-- Inversion of monadic `Std.bind` returning `ok out`: both prefix and continuation succeed. -/
theorem bind_eq_ok_inv {α β : Type _} {m : Result α} {k : α → Result β} {out : β}
    (h : Std.bind m k = ok out) : ∃ x, m = ok x ∧ k x = ok out := by
  cases hm : m using Result.cases with
  | ret x =>
    rw [hm, bind_ok] at h
    exact ⟨x, rfl, h⟩
  | vis e f =>
    exfalso
    have hspec : (ok out : Result β) ⦃ _ => True ⦄ := (WP.spec_ok out).mpr trivial
    rw [← h, hm, Std.bind_vis] at hspec
    exact (WP.spec_vis e _).mp hspec
  | div =>
    exfalso
    have hspec : (ok out : Result β) ⦃ _ => True ⦄ := (WP.spec_ok out).mpr trivial
    rw [← h, hm, Std.bind_div] at hspec
    exact WP.spec_div.mp hspec

/-- Inversion of Rust `?` on `core.result.Result _ CoreError` returning `ok (.Ok out)`. -/
theorem try_bind_eq_ok_inv {α β : Type _}
    {m : Result (core.result.Result α CoreError)}
    {k : core.ops.control_flow.ControlFlow (core.result.Result Never CoreError) α →
         Result (core.result.Result β CoreError)}
    {out : β}
    (h : (do
      let r ← m
      let cf ← core.result.Result.Insts.CoreOpsTry.branch r
      k cf) = ok (.Ok out))
    (hbreak : ∀ e, k (.Break (.Err e)) = ok (.Err e) := by intro e; simp) :
    ∃ v, m = ok (.Ok v) ∧ k (.Continue v) = ok (.Ok out) := by
  rcases bind_eq_ok_inv h with ⟨r, hr, hcont⟩
  cases r with
  | Ok v =>
    simp only [try_branch_ok, bind_ok] at hcont
    exact ⟨v, hr, hcont⟩
  | Err e =>
    simp only [try_branch_err, bind_ok, hbreak e, ok_inj_iff, err_eq_ok_iff] at hcont

/-- Inversion of Rust `opt.ok_or(err)?` returning `ok (.Ok out)`. -/
theorem try_ok_or_eq_ok_inv {α β : Type _}
    {m : Result (Option α)} {err : CoreError}
    {k : core.ops.control_flow.ControlFlow (core.result.Result Never CoreError) α →
         Result (core.result.Result β CoreError)}
    {out : β}
    (h : (do
      let o ← m
      let r ← core.option.Option.ok_or o err
      let cf ← core.result.Result.Insts.CoreOpsTry.branch r
      k cf) = ok (.Ok out))
    (hbreak : ∀ e, k (.Break (.Err e)) = ok (.Err e) := by intro e; simp) :
    ∃ v, m = ok (some v) ∧ k (.Continue v) = ok (.Ok out) := by
  rcases bind_eq_ok_inv h with ⟨o, ho, hcont⟩
  cases o with
  | some v =>
    simp only [ok_or_some_eq, bind_ok, try_branch_ok] at hcont
    exact ⟨v, ho, hcont⟩
  | none =>
    simp only [ok_or_none_eq, bind_ok, try_branch_err, hbreak err, ok_inj_iff,
      err_eq_ok_iff] at hcont

/-- Soundness of `validate_create_task_inputs`: extracts all protocol, platform, pause-mask,
    deadline-horizon, margin, non-zero escrow, and timing-override invariants. -/
theorem validate_create_task_inputs_sound
    (global : CoreGlobalParams) (platform : Std.U8) (content_hash_is_nonzero : Bool)
    (deadline submit_margin claim_buffer : Std.I64) (escrow_lamports : Std.U64)
    (attestation_delay_override challenge_window_override verification_timeout_override : Std.U32)
    (requires_approval : Bool) (verification_kind : Std.U8) (now : Std.I64)
    (h : validate_create_task_inputs global platform content_hash_is_nonzero deadline
      submit_margin claim_buffer escrow_lamports attestation_delay_override
      challenge_window_override verification_timeout_override requires_approval
      verification_kind now = ok (.Ok ())) :
    global.paused = false ∧
    platform.val ≤ 11 ∧
    validate_platform_and_kind platform content_hash_is_nonzero requires_approval
      verification_kind global.devnet_enabled escrow_lamports = ok (.Ok ()) ∧
    now.val < deadline.val ∧
    deadline.val ≤ now.val + (if platform.val = 11 then 7776000 else 31536000) ∧
    0 ≤ submit_margin.val ∧
    submit_margin.val ≤ claim_buffer.val ∧
    0 < escrow_lamports.val ∧
    validate_timing_overrides global platform attestation_delay_override
      challenge_window_override verification_timeout_override = ok (.Ok ()) := by
  unfold validate_create_task_inputs at h
  cases hp : global.paused with
  | true => simp [hp] at h
  | false =>
    simp only [hp, Bool.false_eq_true, ↓reduceIte] at h
    rcases try_ok_or_eq_ok_inv h with ⟨mask, hmask, h⟩
    rcases (platform_bit_mask_iff platform mask).mp hmask with ⟨hplat_le, _⟩
    rcases try_bind_eq_ok_inv h with ⟨_, hpk, h⟩
    simp only [lift, bind_ok] at h
    cases hpm : (global.paused_platforms &&& mask != 0#u16) with
    | true => simp [hpm] at h
    | false =>
      simp only [hpm, Bool.false_eq_true, ↓reduceIte] at h
      by_cases hdl : deadline <= now
      · simp [hdl] at h
      simp only [hdl, ↓reduceIte] at h
      have hdl_gt : now.val < deadline.val := by
        have : ¬ (deadline.val ≤ now.val) := by simpa using hdl
        omega
      rw [max_deadline_horizon_for_platform_spec] at h
      simp only [bind_ok] at h
      cases hadd : I64.checked_add now (if platform = PLATFORM_ONCHAIN_ACTION then 7776000#i64 else 31536000#i64) with
      | none => simp [hadd] at h
      | some max_dl =>
        simp only [hadd, ok_or_some_eq, bind_ok, try_branch_ok] at h
        have hmax_dl := (i64_checked_add_some_iff _ _ _).mp hadd
        by_cases hfar : deadline > max_dl
        · simp [hfar] at h
        simp only [hfar, ↓reduceIte] at h
        have hdl_le : deadline.val ≤ max_dl.val := by
          have : ¬ (max_dl.val < deadline.val) := by simpa [gt_iff_lt] using hfar
          omega
        have hhor_val : (if platform = PLATFORM_ONCHAIN_ACTION then (7776000#i64 : Std.I64) else 31536000#i64).val =
            if platform.val = 11 then 7776000 else 31536000 := by
          unfold PLATFORM_ONCHAIN_ACTION
          by_cases hp11 : platform = 11#u8
          · simp [hp11]
          · have hp11' : platform.val ≠ 11 := fun hv => hp11 (UScalar.eq_of_val_eq hv)
            simp [hp11, hp11']
        by_cases hsm : submit_margin < 0#i64
        · simp [hsm] at h
        simp only [hsm, ↓reduceIte] at h
        have hsm_ge : 0 ≤ submit_margin.val := by
          have : ¬ (submit_margin.val < 0) := by simpa using hsm
          omega
        by_cases hcb : claim_buffer < submit_margin
        · simp [hcb] at h
        simp only [hcb, ↓reduceIte] at h
        have hcb_ge : submit_margin.val ≤ claim_buffer.val := by
          have : ¬ (claim_buffer.val < submit_margin.val) := by simpa using hcb
          omega
        by_cases hesc : escrow_lamports = 0#u64
        · simp [hesc] at h
        simp only [hesc, ↓reduceIte] at h
        have hesc_pos : 0 < escrow_lamports.val := by
          have : escrow_lamports.val ≠ 0 := fun hz => hesc (UScalar.eq_of_val_eq (by simpa using hz))
          omega
        refine ⟨rfl, hplat_le, hpk, hdl_gt, ?_, hsm_ge, hcb_ge, hesc_pos, h⟩
        rw [hmax_dl.2.2, hhor_val] at hdl_le
        exact hdl_le

/-- Soundness of `plan_create_task`: initializes an `Open` task with exact `escrow_inflow = escrow_lamports > 0`,
    zeroed payout/fee/score/timestamp fields, valid timing & platform parameters, and updated rate limit state. -/
theorem plan_create_task_sound
    (global : CoreGlobalParams) (client_rate : CoreClientRateState)
    (platform : Std.U8) (content_hash_is_nonzero : Bool)
    (deadline submit_margin claim_buffer : Std.I64) (escrow_lamports : Std.U64)
    (attestation_delay_override challenge_window_override verification_timeout_override : Std.U32)
    (requires_approval : Bool) (verification_kind : Std.U8) (now : Std.I64)
    (plan : CreateTaskPlan)
    (h : plan_create_task global client_rate platform content_hash_is_nonzero deadline
      submit_margin claim_buffer escrow_lamports attestation_delay_override
      challenge_window_override verification_timeout_override requires_approval
      verification_kind now = ok (.Ok plan)) :
    global.paused = false ∧
    plan.task.status = .Open ∧
    plan.task.escrow_lamports = escrow_lamports ∧
    plan.escrow_inflow = escrow_lamports ∧
    0 < plan.task.escrow_lamports.val ∧
    plan.task.composite_score = 0#u64 ∧
    plan.task.payment_amount = 0#u64 ∧
    plan.task.fee_amount = 0#u64 ∧
    plan.task.submitted_at = 0#i64 ∧
    plan.task.verified_at = 0#i64 ∧
    plan.task.challenge_deadline = 0#i64 ∧
    plan.task.deadline = deadline ∧
    now.val < plan.task.deadline.val ∧
    0 ≤ plan.task.submit_margin.val ∧
    plan.task.submit_margin.val ≤ plan.task.claim_buffer.val ∧
    plan.task.has_payout_override = false ∧
    (plan.task.requires_approval = 0#u8 ∨ plan.task.requires_approval = 1#u8) ∧
    plan.client_rate.is_initialized = true ∧
    plan.client_rate.total_tasks_created.val = client_rate.total_tasks_created.val + 1 := by
  unfold plan_create_task at h
  rcases try_bind_eq_ok_inv h with ⟨_, hval, h⟩
  have hvs := validate_create_task_inputs_sound global platform content_hash_is_nonzero deadline
    submit_margin claim_buffer escrow_lamports attestation_delay_override
    challenge_window_override verification_timeout_override requires_approval
    verification_kind now hval
  rcases try_bind_eq_ok_inv h with ⟨next_rate, hrate, h⟩
  have hrs := plan_rate_limit_sound client_rate global.rate_limit_window_seconds
    global.max_tasks_per_rate_window now next_rate hrate
  cases requires_approval with
  | true =>
    simp only [↓reduceIte, ok_inj_iff] at h
    cases h
    exact ⟨hvs.1, rfl, rfl, rfl, hvs.2.2.2.2.2.2.2.1, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
      hvs.2.2.2.1, hvs.2.2.2.2.2.1, hvs.2.2.2.2.2.2.1, rfl, Or.inr rfl, hrs.1, hrs.2.1⟩
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte, ok_inj_iff] at h
    cases h
    exact ⟨hvs.1, rfl, rfl, rfl, hvs.2.2.2.2.2.2.2.1, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
      hvs.2.2.2.1, hvs.2.2.2.2.2.1, hvs.2.2.2.2.2.2.1, rfl, Or.inl rfl, hrs.1, hrs.2.1⟩

/-- Soundness of `commit_claim_plan`: transitions task to `Claimed` preserving all other task fields,
    and increments `claimed_count` and `total_tasks_claimed` by 1. -/
theorem commit_claim_plan_sound
    (task : CoreTaskState) (agent : CoreAgentState) (bundle_mode : ClaimBundleMode)
    (plan : ClaimPlan)
    (h : commit_claim_plan task agent bundle_mode = ok (.Ok plan)) :
    plan.next_task = { task with status := .Claimed } ∧
    plan.next_agent.claimed_count.val = agent.claimed_count.val + 1 ∧
    plan.next_agent.total_tasks_claimed.val = agent.total_tasks_claimed.val + 1 ∧
    plan.bundle_mode = bundle_mode := by
  unfold commit_claim_plan at h
  rcases try_ok_or_eq_ok_inv h with ⟨c1, hc1, h⟩
  rcases try_ok_or_eq_ok_inv h with ⟨t1, ht1, h⟩
  simp only [lift, ok_inj_iff] at hc1 ht1 h
  cases h
  have hc1' : c1.val = agent.claimed_count.val + 1 := by
    simpa using ((u8_checked_add_some_iff _ _ _).mp hc1).2
  have ht1' : t1.val = agent.total_tasks_claimed.val + 1 := by
    simpa using ((u64_checked_add_some_iff _ _ _).mp ht1).2
  exact ⟨rfl, hc1', ht1', rfl⟩

/-- Soundness of `plan_claim`: requires unpaused protocol, `Open` status, valid bundle,
    sufficient claim buffer (`now + claim_buffer < deadline`), below `max_concurrent_claims`,
    and satisfied strike cooldown; transitions to `Claimed` preserving escrow & metadata. -/
theorem plan_claim_sound
    (task : CoreTaskState) (agent : CoreAgentState) (global : CoreGlobalParams)
    (now : Std.I64) (bundle_satisfied : Bool) (plan : ClaimPlan)
    (h : plan_claim task agent global now bundle_satisfied = ok (.Ok plan)) :
    global.paused = false ∧
    task.status = .Open ∧
    now.val + task.claim_buffer.val < task.deadline.val ∧
    agent.claimed_count.val < global.max_concurrent_claims.val ∧
    (agent.last_strike_at.val ≤ 0 ∨ min I64.max (agent.last_strike_at.val + 60) ≤ now.val) ∧
    plan.next_task = { task with status := .Claimed } ∧
    plan.next_agent.claimed_count.val = agent.claimed_count.val + 1 ∧
    plan.next_agent.total_tasks_claimed.val = agent.total_tasks_claimed.val + 1 := by
  unfold plan_claim at h
  cases hp : global.paused with
  | true => simp [hp] at h
  | false =>
    simp only [hp, Bool.false_eq_true, ↓reduceIte] at h
    cases hs : task.status with
    | Open =>
      simp only [hs] at h
      rcases bind_eq_ok_inv h with ⟨bmode, _, h⟩
      rcases try_bind_eq_ok_inv h with ⟨_, _, h⟩
      rcases try_ok_or_eq_ok_inv h with ⟨buf_ts, hbuf, h⟩
      simp only [lift, ok_inj_iff] at hbuf
      have hbuf' := (i64_checked_add_some_iff _ _ _).mp hbuf
      by_cases hdl : buf_ts >= task.deadline
      · simp [hdl] at h
      simp only [hdl, ↓reduceIte] at h
      have hdl_lt : buf_ts.val < task.deadline.val := by
        have : ¬ (task.deadline.val ≤ buf_ts.val) := by simpa [ge_iff_le] using hdl
        omega
      by_cases hmc : agent.claimed_count >= global.max_concurrent_claims
      · simp [hmc] at h
      simp only [hmc, ↓reduceIte] at h
      have hmc_lt : agent.claimed_count.val < global.max_concurrent_claims.val := by
        have : ¬ (global.max_concurrent_claims.val ≤ agent.claimed_count.val) :=
          by simpa [ge_iff_le] using hmc
        omega
      rcases try_bind_eq_ok_inv h with ⟨_, hsc, h⟩
      have hsc' := (validate_strike_cooldown_iff agent.last_strike_at now).mp hsc
      have hcc := commit_claim_plan_sound task agent bmode plan h
      exact ⟨rfl, rfl, by omega, hmc_lt, hsc', hcc.1, hcc.2.1, hcc.2.2.1⟩
    | Claimed | Submitted | Verified | Finalized | Disputed | Resolved | Approved | Expired
      | EmergencyReturned =>
      simp [hs] at h

/-- Soundness of `plan_claim_session`: additionally enforces `SESSION_CLAIM_TASK_BIT`
    and non-expired session before performing the exact same `Open → Claimed` transition. -/
theorem plan_claim_session_sound
    (task : CoreTaskState) (agent : CoreAgentState) (session : CoreSessionState)
    (global : CoreGlobalParams) (now : Std.I64) (bundle_satisfied : Bool) (plan : ClaimPlan)
    (h : plan_claim_session task agent session global now bundle_satisfied = ok (.Ok plan)) :
    global.paused = false ∧
    (session.allowed_instructions &&& SESSION_CLAIM_TASK_BIT).val ≠ 0 ∧
    (0 < session.expires_at.val → now.val < session.expires_at.val) ∧
    task.status = .Open ∧
    now.val + task.claim_buffer.val < task.deadline.val ∧
    agent.claimed_count.val < global.max_concurrent_claims.val ∧
    plan.next_task = { task with status := .Claimed } ∧
    plan.next_agent.claimed_count.val = agent.claimed_count.val + 1 ∧
    plan.next_agent.total_tasks_claimed.val = agent.total_tasks_claimed.val + 1 := by
  unfold plan_claim_session at h
  cases hp : global.paused with
  | true => simp [hp] at h
  | false =>
    simp only [hp, Bool.false_eq_true, ↓reduceIte] at h
    rcases try_bind_eq_ok_inv h with ⟨_, hsess, h⟩
    have hsess' := (check_session_permission_iff session SESSION_CLAIM_TASK_BIT now).mp hsess
    cases hs : task.status with
    | Open =>
      simp only [hs] at h
      rcases try_ok_or_eq_ok_inv h with ⟨buf_ts, hbuf, h⟩
      simp only [lift, ok_inj_iff] at hbuf
      have hbuf' := (i64_checked_add_some_iff _ _ _).mp hbuf
      by_cases hdl : buf_ts >= task.deadline
      · simp [hdl] at h
      simp only [hdl, ↓reduceIte] at h
      have hdl_lt : buf_ts.val < task.deadline.val := by
        have : ¬ (task.deadline.val ≤ buf_ts.val) := by simpa [ge_iff_le] using hdl
        omega
      by_cases hmc : agent.claimed_count >= global.max_concurrent_claims
      · simp [hmc] at h
      simp only [hmc, ↓reduceIte] at h
      have hmc_lt : agent.claimed_count.val < global.max_concurrent_claims.val := by
        have : ¬ (global.max_concurrent_claims.val ≤ agent.claimed_count.val) :=
          by simpa [ge_iff_le] using hmc
        omega
      rcases try_bind_eq_ok_inv h with ⟨_, _, h⟩
      rcases bind_eq_ok_inv h with ⟨bmode, _, h⟩
      rcases try_bind_eq_ok_inv h with ⟨_, _, h⟩
      have hcc := commit_claim_plan_sound task agent bmode plan h
      exact ⟨rfl, hsess'.1, hsess'.2, rfl, by omega, hmc_lt, hcc.1, hcc.2.1, hcc.2.2.1⟩
    | Claimed | Submitted | Verified | Finalized | Disputed | Resolved | Approved | Expired
      | EmergencyReturned =>
      simp [hs] at h

/-- Soundness of `plan_set_payout_to`: only agent in `{Claimed, Submitted, Approved}` when not yet
    locked can set the payout route override, preserving status and all monetary fields. -/
theorem plan_set_payout_to_sound
    (task next_task : CoreTaskState) (caller_is_agent target_is_valid : Bool)
    (route_kind : Std.U8)
    (h : plan_set_payout_to task caller_is_agent target_is_valid route_kind = ok (.Ok next_task)) :
    caller_is_agent = true ∧
    target_is_valid = true ∧
    (task.status = .Claimed ∨ task.status = .Submitted ∨ task.status = .Approved) ∧
    task.has_payout_override = false ∧
    next_task = { task with payout_route_kind := route_kind, has_payout_override := true } := by
  unfold plan_set_payout_to at h
  cases caller_is_agent with
  | false => simp at h
  | true =>
    simp only [↓reduceIte] at h
    cases hs : task.status with
    | Claimed | Submitted | Approved =>
      simp only [hs] at h
      cases ho : task.has_payout_override with
      | true => simp [ho] at h
      | false =>
        simp only [ho, Bool.false_eq_true, ↓reduceIte] at h
        cases target_is_valid with
        | false => simp at h
        | true =>
          simp only [↓reduceIte, ok_inj_iff] at h
          cases h
          refine ⟨rfl, rfl, ?_, rfl, rfl⟩
          simp
    | Open | Verified | Finalized | Disputed | Resolved | Expired | EmergencyReturned =>
      simp [hs] at h

/-- Once `has_payout_override = true`, `plan_set_payout_to` can never succeed again (route lock). -/
theorem plan_set_payout_to_locked
    (task : CoreTaskState) (caller_is_agent target_is_valid : Bool)
    (route_kind : Std.U8) (next_task : CoreTaskState)
    (hlocked : task.has_payout_override = true) :
    plan_set_payout_to task caller_is_agent target_is_valid route_kind ≠ ok (.Ok next_task) := by
  intro h
  have hsound := plan_set_payout_to_sound task next_task caller_is_agent target_is_valid route_kind h
  rw [hlocked] at hsound
  cases hsound.2.2.2.1

/-- Soundness of `plan_submit`: requires unpaused protocol, valid content ID length, `Claimed` status,
    matching agent with `claimed_count > 0`, and `now < deadline - submit_margin`;
    transitions to `Submitted`, sets `submitted_at := now`, and decrements `claimed_count` by 1. -/
theorem plan_submit_sound
    (task : CoreTaskState) (agent : CoreAgentState) (global : CoreGlobalParams)
    (content_id_len : Std.U64) (caller_is_agent agent_state_matches : Bool)
    (now : Std.I64) (plan : SubmitPlan)
    (h : plan_submit task agent global content_id_len caller_is_agent agent_state_matches now =
      ok (.Ok plan)) :
    global.paused = false ∧
    content_id_len.val ≤ 256 ∧
    task.status = .Claimed ∧
    caller_is_agent = true ∧
    agent_state_matches = true ∧
    now.val < task.deadline.val - task.submit_margin.val ∧
    0 < agent.claimed_count.val ∧
    plan.next_task = { task with status := .Submitted, submitted_at := now } ∧
    plan.next_agent.claimed_count.val = agent.claimed_count.val - 1 ∧
    plan.next_agent.total_tasks_claimed = agent.total_tasks_claimed := by
  unfold plan_submit at h
  cases hp : global.paused with
  | true => simp [hp] at h
  | false =>
    simp only [hp, Bool.false_eq_true, ↓reduceIte] at h
    rcases try_bind_eq_ok_inv h with ⟨_, hlen, h⟩
    have hlen' := (check_submit_content_len_iff task.platform content_id_len).mp hlen
    cases hs : task.status with
    | Claimed =>
      simp only [hs] at h
      cases caller_is_agent with
      | false => simp at h
      | true =>
        simp only [↓reduceIte] at h
        rcases try_ok_or_eq_ok_inv h with ⟨cutoff, hcut, h⟩
        simp only [lift, ok_inj_iff] at hcut
        have hcut' := (i64_checked_sub_some_iff _ _ _).mp hcut
        by_cases hnow : now >= cutoff
        · simp [hnow] at h
        simp only [hnow, ↓reduceIte] at h
        have hnow_lt : now.val < cutoff.val := by
          have : ¬ (cutoff.val ≤ now.val) := by simpa [ge_iff_le] using hnow
          omega
        cases agent_state_matches with
        | false => simp at h
        | true =>
          simp only [↓reduceIte] at h
          by_cases hc0 : agent.claimed_count = 0#u8
          · simp [hc0] at h
          simp only [hc0, ↓reduceIte] at h
          have hc_pos : 0 < agent.claimed_count.val := by
            have : agent.claimed_count.val ≠ 0 :=
              fun hz => hc0 (UScalar.eq_of_val_eq (by simpa using hz))
            omega
          rcases try_ok_or_eq_ok_inv h with ⟨c1, hc1, h⟩
          simp only [lift, ok_inj_iff] at hc1 h
          cases h
          have hc1' : c1.val = agent.claimed_count.val - 1 := by
            simpa using ((u8_checked_sub_some_iff _ _ _).mp hc1).2
          exact ⟨rfl, hlen'.1, rfl, rfl, rfl, by omega, hc_pos, rfl, hc1', rfl⟩
    | Open | Submitted | Verified | Finalized | Disputed | Resolved | Approved | Expired
      | EmergencyReturned =>
      simp [hs] at h

/-- Exact iff characterization of `validate_submit_session`. -/
theorem validate_submit_session_iff (session : CoreSessionState) (now : Std.I64) :
    validate_submit_session session now = ok (.Ok ()) ↔
      (session.allowed_instructions &&& SESSION_SUBMIT_WORK_BIT).val ≠ 0 ∧
      (0 < session.expires_at.val → now.val < session.expires_at.val) :=
  check_session_permission_iff session SESSION_SUBMIT_WORK_BIT now

/-- Soundness of `plan_submit_session`: validates `SESSION_SUBMIT_WORK_BIT` and delegates to `plan_submit`. -/
theorem plan_submit_session_sound
    (task : CoreTaskState) (agent : CoreAgentState) (session : CoreSessionState)
    (global : CoreGlobalParams) (content_id_len : Std.U64)
    (caller_is_agent agent_state_matches : Bool) (now : Std.I64) (plan : SubmitPlan)
    (h : plan_submit_session task agent session global content_id_len caller_is_agent
      agent_state_matches now = ok (.Ok plan)) :
    (session.allowed_instructions &&& SESSION_SUBMIT_WORK_BIT).val ≠ 0 ∧
    (0 < session.expires_at.val → now.val < session.expires_at.val) ∧
    plan_submit task agent global content_id_len caller_is_agent agent_state_matches now =
      ok (.Ok plan) := by
  unfold plan_submit_session at h
  rcases try_bind_eq_ok_inv h with ⟨_, hsess, hsub⟩
  have hsess' := (validate_submit_session_iff session now).mp hsess
  exact ⟨hsess'.1, hsess'.2, hsub⟩

/-- Soundness of `plan_approve`: only the task client can transition `Submitted → Approved`
    when `requires_approval = 1`, preserving all other fields. -/
theorem plan_approve_sound
    (task next_task : CoreTaskState) (caller_is_client : Bool)
    (h : plan_approve task caller_is_client = ok (.Ok next_task)) :
    task.status = .Submitted ∧
    task.requires_approval = 1#u8 ∧
    caller_is_client = true ∧
    next_task = { task with status := .Approved } := by
  unfold plan_approve at h
  cases hs : task.status with
  | Submitted =>
    simp only [hs] at h
    cases hreq : (task.requires_approval != 1#u8) with
    | true => simp [hreq] at h
    | false =>
      simp only [hreq, Bool.false_eq_true, ↓reduceIte] at h
      have hreq_eq : task.requires_approval = 1#u8 := by
        simpa [bne_iff_ne] using hreq
      cases caller_is_client with
      | false => simp at h
      | true =>
        simp only [↓reduceIte, ok_inj_iff] at h
        cases h
        exact ⟨rfl, hreq_eq, rfl, rfl⟩
  | Open | Claimed | Verified | Finalized | Disputed | Resolved | Approved | Expired
    | EmergencyReturned =>
    simp [hs] at h

/-- Exact iff characterization of `should_reopen_on_zero_score`. -/
theorem should_reopen_on_zero_score_iff
    (task : CoreTaskState) (score : Std.U64) (now : Std.I64) :
    should_reopen_on_zero_score task score now = ok true ↔
      score.val = 0 ∧
      (task.platform = PLATFORM_ONCHAIN_ACTION ∨
        (task.platform = PLATFORM_LEAN_PROOF ∧ task.requires_approval = 0#u8)) ∧
      (core.num.I64.saturating_add now task.claim_buffer).val < task.deadline.val := by
  unfold should_reopen_on_zero_score
  by_cases hp11 : task.platform = PLATFORM_ONCHAIN_ACTION
  · simp only [hp11, ↓reduceIte]
    by_cases hs0 : score = 0#u64
    · have h0 : (0#u64 : Std.U64).val = 0 := by decide
      simp only [hs0, h0, ↓reduceIte, lift, bind_ok, ok_inj_iff, decide_eq_true_eq, true_and,
        true_or]
      rfl
    · have hs0v : score.val ≠ 0 := fun hz => hs0 (UScalar.eq_of_val_eq (by simpa using hz))
      simp [hs0, hs0v]
  · simp only [hp11, ↓reduceIte, false_or]
    by_cases hp10 : task.platform = PLATFORM_LEAN_PROOF
    · simp only [hp10, ↓reduceIte, true_and]
      by_cases hreq : task.requires_approval = 0#u8
      · simp only [hreq, ↓reduceIte, true_and]
        by_cases hs0 : score = 0#u64
        · have h0 : (0#u64 : Std.U64).val = 0 := by decide
          simp only [hs0, h0, ↓reduceIte, lift, bind_ok, ok_inj_iff, decide_eq_true_eq, true_and]
          rfl
        · have hs0v : score.val ≠ 0 := fun hz => hs0 (UScalar.eq_of_val_eq (by simpa using hz))
          simp [hs0, hs0v]
      · simp [hreq]
    · simp [hp10]

/-- Non-zero score never triggers reopen. -/
theorem should_reopen_on_nonzero_score_false
    (task : CoreTaskState) (score : Std.U64) (now : Std.I64) (hne : score.val ≠ 0) :
    should_reopen_on_zero_score task score now = ok false := by
  have h0 : score ≠ 0#u64 := fun heq => hne (by rw [heq]; decide)
  unfold should_reopen_on_zero_score
  split_ifs <;> simp_all

/-- Exact specification of `reopen_task_state`: returns task to `Open`, clears payout/fee/score/
    submission/verification/payout-override state, and preserves escrow and task configuration. -/
theorem reopen_task_state_spec (task : CoreTaskState) :
    ∃ next_task, reopen_task_state task = ok next_task ∧
      next_task.status = .Open ∧
      next_task.escrow_lamports = task.escrow_lamports ∧
      next_task.platform = task.platform ∧
      next_task.deadline = task.deadline ∧
      next_task.submit_margin = task.submit_margin ∧
      next_task.claim_buffer = task.claim_buffer ∧
      next_task.created_at = task.created_at ∧
      next_task.requires_approval = task.requires_approval ∧
      next_task.verification_kind = task.verification_kind ∧
      next_task.composite_score = 0#u64 ∧
      next_task.payment_amount = 0#u64 ∧
      next_task.fee_amount = 0#u64 ∧
      next_task.submitted_at = 0#i64 ∧
      next_task.verified_at = 0#i64 ∧
      next_task.challenge_deadline = 0#i64 ∧
      next_task.payout_route_kind = PAYOUT_ROUTE_UNSET_OR_LEGACY ∧
      next_task.has_payout_override = false := by
  unfold reopen_task_state
  exact ⟨_, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- Exact iff characterization of `check_verify_required_status`. -/
theorem check_verify_required_status_iff (task : CoreTaskState) :
    check_verify_required_status task = ok (.Ok ()) ↔
      (task.requires_approval = 1#u8 ∧ task.status = .Approved) ∨
      (task.requires_approval ≠ 1#u8 ∧ task.status = .Submitted) := by
  unfold check_verify_required_status
  by_cases hreq : task.requires_approval = 1#u8
  · simp only [hreq, ↓reduceIte, true_and, ne_eq, not_true_eq_false, false_and, or_false]
    cases task.status <;> simp
  · simp only [hreq, ↓reduceIte, false_and, ne_eq, not_false_eq_true, true_and, false_or]
    cases task.status <;> simp

/-- Soundness of `commit_verify_plan`: either cleanly reopens to `Open` preserving escrow with
    zeroed payment/fee, or transitions to `Verified` with exact payout conservation
    `payment + fee + client_refund = escrow` and `challenge_deadline = now + eff_challenge_window`. -/
theorem commit_verify_plan_sound
    (task : CoreTaskState) (global : CoreGlobalParams) (score : Std.U64) (now : Std.I64)
    (plan : VerifyPlan)
    (h : commit_verify_plan task global score now = ok (.Ok plan)) :
    plan.next_task.escrow_lamports = task.escrow_lamports ∧
    ((plan.reopened = true ∧
      plan.next_task.status = .Open ∧
      plan.payment_amount = 0#u64 ∧
      plan.fee_amount = 0#u64 ∧
      plan.client_refund = 0#u64 ∧
      plan.next_task.payment_amount = 0#u64 ∧
      plan.next_task.fee_amount = 0#u64) ∨
     (plan.reopened = false ∧
      plan.next_task.status = .Verified ∧
      plan.next_task.payment_amount = plan.payment_amount ∧
      plan.next_task.fee_amount = plan.fee_amount ∧
      plan.payment_amount.val + plan.fee_amount.val + plan.client_refund.val =
        task.escrow_lamports.val ∧
      plan.next_task.payment_amount.val + plan.next_task.fee_amount.val ≤
        plan.next_task.escrow_lamports.val ∧
      plan.next_task.verified_at = now ∧
      plan.next_task.challenge_deadline.val =
        now.val + effectiveI64OverrideVal task.challenge_window_override global.challenge_window_seconds)) := by
  unfold commit_verify_plan at h
  rcases bind_eq_ok_inv h with ⟨reop, _, h⟩
  cases reop with
  | true =>
    simp only [↓reduceIte] at h
    rcases reopen_task_state_spec task with ⟨rts, hrts, hst, hesc, _, _, _, _, _, _, _, _, hpay, hfee, _, _, _, _, _⟩
    simp only [hrts, bind_ok, ok_inj_iff] at h
    cases h
    exact ⟨hesc, Or.inl ⟨rfl, hst, rfl, rfl, rfl, hpay, hfee⟩⟩
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte] at h
    rcases try_bind_eq_ok_inv h with ⟨split, hsplit, h⟩
    have hps := compute_payout_sound task.escrow_lamports score global.quality_threshold
      global.protocol_fee_bps split hsplit
    rcases effective_i64_override_spec task.challenge_window_override global.challenge_window_seconds
      with ⟨cw, hcw_eq, hcw_val⟩
    simp only [hcw_eq, bind_ok] at h
    rcases try_ok_or_eq_ok_inv h with ⟨cdl, hcdl, h⟩
    simp only [lift, ok_inj_iff] at hcdl h
    cases h
    have hcdl' := (i64_checked_add_some_iff _ _ _).mp hcdl
    refine ⟨rfl, Or.inr ⟨rfl, rfl, rfl, rfl, hps.2.2.2.1, ?_, rfl, ?_⟩⟩
    · dsimp only; omega
    · dsimp only; rw [hcdl'.2.2, hcw_val]

/-- Shared inner attestation-window and arm's-length check for `plan_verify_oracle`. -/
private theorem verify_oracle_inner_sound
    (task : CoreTaskState) (global : CoreGlobalParams) (composite_score : Std.U64)
    (oracle_authorized_and_signed oracle_is_task_agent : Bool) (now : Std.I64)
    (plan : VerifyPlan)
    (h : (do
      let attestation_delay ←
        effective_i64_override task.attestation_delay_override global.attestation_delay_seconds
      let o ← lift (I64.checked_add task.submitted_at attestation_delay)
      let r1 ← core.option.Option.ok_or o CoreError.ArithmeticOverflow
      let cf1 ← core.result.Result.Insts.CoreOpsTry.branch r1
      match cf1 with
      | .Continue val =>
        let o1 ← lift (I64.checked_add val global.staleness_window_seconds)
        let r2 ← core.option.Option.ok_or o1 CoreError.ArithmeticOverflow
        let cf2 ← core.result.Result.Insts.CoreOpsTry.branch r2
        match cf2 with
        | .Continue val1 =>
          if val > val1 then ok (core.result.Result.Err CoreError.ArithmeticOverflow)
          else if now < val then ok (core.result.Result.Err CoreError.AttestationStale)
          else if now > val1 then ok (core.result.Result.Err CoreError.AttestationStale)
          else if oracle_authorized_and_signed then
            if oracle_is_task_agent then ok (core.result.Result.Err CoreError.ArmsLengthViolation)
            else commit_verify_plan task global composite_score now
          else ok (core.result.Result.Err CoreError.OracleAuthorityMismatch)
        | .Break residual =>
          core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
            VerifyPlan (core.convert.FromSame CoreError) residual
      | .Break residual =>
        core.result.Result.Insts.CoreOpsTry_traitFromResidualResult.from_residual
          VerifyPlan (core.convert.FromSame CoreError) residual) = ok (.Ok plan)) :
    oracle_authorized_and_signed = true ∧
    oracle_is_task_agent = false ∧
    commit_verify_plan task global composite_score now = ok (.Ok plan) := by
  rcases effective_i64_override_spec task.attestation_delay_override global.attestation_delay_seconds
    with ⟨att, hatt_eq, _⟩
  simp only [hatt_eq, bind_ok] at h
  rcases try_ok_or_eq_ok_inv h with ⟨win_start, _, h⟩
  rcases try_ok_or_eq_ok_inv h with ⟨win_end, _, h⟩
  by_cases h1 : win_start > win_end
  · simp [h1] at h
  simp only [h1, ↓reduceIte] at h
  by_cases h2 : now < win_start
  · simp [h2] at h
  simp only [h2, ↓reduceIte] at h
  by_cases h3 : now > win_end
  · simp [h3] at h
  simp only [h3, ↓reduceIte] at h
  cases oracle_authorized_and_signed with
  | false => simp at h
  | true =>
    simp only [↓reduceIte] at h
    cases oracle_is_task_agent with
    | true => simp at h
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte] at h
      exact ⟨rfl, rfl, h⟩

/-- Soundness of `plan_verify_oracle`: enforces unpaused protocol, required `Submitted`/`Approved`
    status, `ORACLE_METRICS` verification kind, score `≤ MAX_SCORE`, non-zero verification hash,
    authorized oracle, arm's-length separation (`!oracle_is_task_agent`), and `commit_verify_plan`
    postconditions (including escrow preservation and payout conservation). -/
theorem plan_verify_oracle_sound
    (task : CoreTaskState) (global : CoreGlobalParams) (composite_score : Std.U64)
    (verification_hash_is_nonzero oracle_authorized_and_signed oracle_is_task_agent : Bool)
    (now : Std.I64) (plan : VerifyPlan)
    (h : plan_verify_oracle task global composite_score verification_hash_is_nonzero
      oracle_authorized_and_signed oracle_is_task_agent now = ok (.Ok plan)) :
    global.paused = false ∧
    (task.status = .Submitted ∨ task.status = .Approved) ∧
    task.verification_kind = VERIFICATION_KIND_ORACLE_METRICS ∧
    composite_score.val ≤ 1000000 ∧
    verification_hash_is_nonzero = true ∧
    oracle_authorized_and_signed = true ∧
    oracle_is_task_agent = false ∧
    commit_verify_plan task global composite_score now = ok (.Ok plan) := by
  unfold plan_verify_oracle MAX_SCORE at h
  cases hp : global.paused with
  | true => simp [hp] at h
  | false =>
    simp only [hp, Bool.false_eq_true, ↓reduceIte] at h
    rcases try_bind_eq_ok_inv h with ⟨_, hst, h⟩
    have hst' := (check_verify_required_status_iff task).mp hst
    have hst_or : task.status = .Submitted ∨ task.status = .Approved := by
      rcases hst' with ⟨_, ha⟩ | ⟨_, hs⟩
      · exact Or.inr ha
      · exact Or.inl hs
    cases hvk : (task.verification_kind != VERIFICATION_KIND_ORACLE_METRICS) with
    | true => simp [hvk] at h
    | false =>
      simp only [hvk, Bool.false_eq_true, ↓reduceIte] at h
      have hvk_eq : task.verification_kind = VERIFICATION_KIND_ORACLE_METRICS := by
        simpa [bne_iff_ne] using hvk
      by_cases hsc : composite_score > 1000000#u64
      · simp [hsc] at h
      simp only [hsc, ↓reduceIte] at h
      have hsc_le : composite_score.val ≤ 1000000 := by
        have : ¬ (1000000 < composite_score.val) := by simpa [gt_iff_lt] using hsc
        omega
      by_cases hp11 : task.platform = PLATFORM_ONCHAIN_ACTION
      · simp only [hp11, ↓reduceIte] at h
        cases hs0 : (composite_score != 0#u64) with
        | true =>
          simp only [hs0, ↓reduceIte] at h
          cases hsm : (composite_score != 1000000#u64) with
          | true => simp [hsm] at h
          | false =>
            simp only [hsm, Bool.false_eq_true, ↓reduceIte] at h
            cases verification_hash_is_nonzero with
            | false => simp at h
            | true =>
              simp only [↓reduceIte] at h
              cases hd : global.devnet_enabled with
              | false => simp [hd] at h
              | true =>
                simp only [hd, ↓reduceIte] at h
                have hi := verify_oracle_inner_sound task global composite_score
                  oracle_authorized_and_signed oracle_is_task_agent now plan h
                exact ⟨rfl, hst_or, hvk_eq, hsc_le, rfl, hi.1, hi.2.1, hi.2.2⟩
        | false =>
          simp only [hs0, Bool.false_eq_true, ↓reduceIte] at h
          cases verification_hash_is_nonzero with
          | false => simp at h
          | true =>
            simp only [↓reduceIte] at h
            cases hd : global.devnet_enabled with
            | false => simp [hd] at h
            | true =>
              simp only [hd, ↓reduceIte] at h
              have hi := verify_oracle_inner_sound task global composite_score
                oracle_authorized_and_signed oracle_is_task_agent now plan h
              exact ⟨rfl, hst_or, hvk_eq, hsc_le, rfl, hi.1, hi.2.1, hi.2.2⟩
      · simp only [hp11, ↓reduceIte] at h
        cases verification_hash_is_nonzero with
        | false => simp at h
        | true =>
          simp only [↓reduceIte] at h
          have hi := verify_oracle_inner_sound task global composite_score
            oracle_authorized_and_signed oracle_is_task_agent now plan h
          exact ⟨rfl, hst_or, hvk_eq, hsc_le, rfl, hi.1, hi.2.1, hi.2.2⟩

/-- Shared inner binary-threshold/timeout check for `plan_verify_attested`. -/
private theorem verify_attested_inner_sound
    (task : CoreTaskState) (global : CoreGlobalParams) (score : Std.U64)
    (verification_hash_is_nonzero : Bool) (now : Std.I64) (plan : VerifyPlan)
    (h : (if global.quality_threshold >= MAX_SCORE
          then ok (.Err CoreError.QualityThresholdTooHighForBinary)
          else if verification_hash_is_nonzero then do
            let eff_timeout ←
              effective_i64_override task.verification_timeout_override
                global.verification_timeout_seconds
            let i ← lift (core.num.I64.saturating_add task.submitted_at eff_timeout)
            if now > i then ok (.Err CoreError.VerificationTimeoutExceeded)
            else commit_verify_plan task global score now
          else ok (.Err CoreError.InvalidVerificationHash)) = ok (.Ok plan)) :
    global.quality_threshold.val < 1000000 ∧
    verification_hash_is_nonzero = true ∧
    commit_verify_plan task global score now = ok (.Ok plan) := by
  unfold MAX_SCORE at h
  by_cases hqt : global.quality_threshold >= 1000000#u64
  · simp [hqt] at h
  simp only [hqt, ↓reduceIte] at h
  have hqt_lt : global.quality_threshold.val < 1000000 := by
    have : ¬ (1000000 ≤ global.quality_threshold.val) := by simpa [ge_iff_le] using hqt
    omega
  cases verification_hash_is_nonzero with
  | false => simp at h
  | true =>
    simp only [↓reduceIte] at h
    rcases effective_i64_override_spec task.verification_timeout_override
      global.verification_timeout_seconds with ⟨et, het_eq, _⟩
    simp only [het_eq, bind_ok, lift] at h
    by_cases hto : now > core.num.I64.saturating_add task.submitted_at et
    · simp [hto] at h
    simp only [hto, ↓reduceIte] at h
    exact ⟨hqt_lt, rfl, h⟩

/-- Soundness of `plan_verify_attested`: enforces unpaused protocol, required status,
    `DETERMINISTIC_ATTESTED` verification kind, authorized attester, arm's-length separation,
    binary score `∈ {0, MAX_SCORE}`, `quality_threshold < MAX_SCORE`, non-zero hash,
    and `commit_verify_plan` postconditions. -/
theorem plan_verify_attested_sound
    (task : CoreTaskState) (global : CoreGlobalParams) (score : Std.U64)
    (verification_hash_is_nonzero attester_is_oracle_authority attester_is_task_agent : Bool)
    (now : Std.I64) (plan : VerifyPlan)
    (h : plan_verify_attested task global score verification_hash_is_nonzero
      attester_is_oracle_authority attester_is_task_agent now = ok (.Ok plan)) :
    global.paused = false ∧
    (task.status = .Submitted ∨ task.status = .Approved) ∧
    task.verification_kind = VERIFICATION_KIND_DETERMINISTIC_ATTESTED ∧
    attester_is_oracle_authority = true ∧
    attester_is_task_agent = false ∧
    (score.val = 0 ∨ score.val = 1000000) ∧
    global.quality_threshold.val < 1000000 ∧
    verification_hash_is_nonzero = true ∧
    commit_verify_plan task global score now = ok (.Ok plan) := by
  unfold plan_verify_attested at h
  cases hp : global.paused with
  | true => simp [hp] at h
  | false =>
    simp only [hp, Bool.false_eq_true, ↓reduceIte] at h
    rcases try_bind_eq_ok_inv h with ⟨_, hst, h⟩
    have hst' := (check_verify_required_status_iff task).mp hst
    have hst_or : task.status = .Submitted ∨ task.status = .Approved := by
      rcases hst' with ⟨_, ha⟩ | ⟨_, hs⟩
      · exact Or.inr ha
      · exact Or.inl hs
    cases hvk : (task.verification_kind != VERIFICATION_KIND_DETERMINISTIC_ATTESTED) with
    | true => simp [hvk] at h
    | false =>
      simp only [hvk, Bool.false_eq_true, ↓reduceIte] at h
      have hvk_eq : task.verification_kind = VERIFICATION_KIND_DETERMINISTIC_ATTESTED := by
        simpa [bne_iff_ne] using hvk
      cases attester_is_oracle_authority with
      | false => simp at h
      | true =>
        simp only [↓reduceIte] at h
        cases attester_is_task_agent with
        | true => simp at h
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte] at h
          cases hs0 : (score != 0#u64) with
          | true =>
            simp only [hs0, ↓reduceIte] at h
            cases hsm : (score != MAX_SCORE) with
            | true => simp [hsm] at h
            | false =>
              simp only [hsm, Bool.false_eq_true, ↓reduceIte] at h
              have hscore_max : score.val = 1000000 := by
                have heq : score = MAX_SCORE := by simpa [bne_iff_ne] using hsm
                rw [heq]; unfold MAX_SCORE; decide
              have hi := verify_attested_inner_sound task global score
                verification_hash_is_nonzero now plan h
              exact ⟨rfl, hst_or, hvk_eq, rfl, rfl, Or.inr hscore_max, hi.1, hi.2.1, hi.2.2⟩
          | false =>
            simp only [hs0, Bool.false_eq_true, ↓reduceIte] at h
            have hscore_zero : score.val = 0 := by
              have heq : score = 0#u64 := by simpa [bne_iff_ne] using hs0
              rw [heq]; decide
            have hi := verify_attested_inner_sound task global score
              verification_hash_is_nonzero now plan h
            exact ⟨rfl, hst_or, hvk_eq, rfl, rfl, Or.inl hscore_zero, hi.1, hi.2.1, hi.2.2⟩

/-- Soundness of `plan_atomic_m2_verify`:
    requires `Open` task with `AtomicVerifiedM2` bundle mode and `score = MAX_SCORE`,
    NEVER reopens (always lands in `Verified`), preserves escrow with exact full-score
    conservation (`payment + fee = escrow`, `client_refund = 0`), and leaves the agent's
    `claimed_count` net unchanged (`+1` then `-1`). -/
theorem plan_atomic_m2_verify_sound
    (task : CoreTaskState) (agent : CoreAgentState) (global : CoreGlobalParams)
    (content_id_len score : Std.U64)
    (verification_hash_is_nonzero attester_is_oracle_authority attester_is_task_agent : Bool)
    (now : Std.I64) (plan : AtomicM2VerifyPlan)
    (h : plan_atomic_m2_verify task agent global content_id_len score
      verification_hash_is_nonzero attester_is_oracle_authority attester_is_task_agent now =
      ok (.Ok plan)) :
    global.paused = false ∧
    task.status = .Open ∧
    score = MAX_SCORE ∧
    plan.next_task.status = .Verified ∧
    plan.next_task.escrow_lamports = task.escrow_lamports ∧
    plan.next_task.payment_amount = plan.payment_amount ∧
    plan.next_task.fee_amount = plan.fee_amount ∧
    plan.client_refund.val = 0 ∧
    plan.payment_amount.val + plan.fee_amount.val = task.escrow_lamports.val ∧
    plan.next_task.payment_amount.val + plan.next_task.fee_amount.val ≤
      plan.next_task.escrow_lamports.val ∧
    plan.next_agent.claimed_count = agent.claimed_count ∧
    plan.next_agent.total_tasks_claimed.val = agent.total_tasks_claimed.val + 1 := by
  unfold plan_atomic_m2_verify at h
  rcases bind_eq_ok_inv h with ⟨bmode, _, h⟩
  cases bmode with
  | Standalone | AtomicSubmitM1 => simp at h
  | AtomicVerifiedM2 =>
    cases hsm : (score != MAX_SCORE) with
    | true => simp [hsm] at h
    | false =>
      simp only [hsm, Bool.false_eq_true, ↓reduceIte] at h
      have hscore_eq : score = MAX_SCORE := by simpa [bne_iff_ne] using hsm
      rcases try_bind_eq_ok_inv h with ⟨cplan, hcplan, h⟩
      rcases try_bind_eq_ok_inv h with ⟨splan, hsplan, h⟩
      rcases try_bind_eq_ok_inv h with ⟨vplan, hvplan, h⟩
      simp only [ok_inj_iff] at h
      cases h
      have hcs := plan_claim_sound task agent global now true cplan hcplan
      have hss := plan_submit_sound cplan.next_task cplan.next_agent global content_id_len
        true true now splan hsplan
      have hvs := plan_verify_attested_sound splan.next_task global score
        verification_hash_is_nonzero attester_is_oracle_authority attester_is_task_agent now
        vplan hvplan
      have hcommit := commit_verify_plan_sound splan.next_task global score now vplan
        hvs.2.2.2.2.2.2.2.2
      -- Because score = MAX_SCORE = 1000000 ≠ 0, reopen cannot happen!
      have hscore_val : score.val = 1000000 := by rw [hscore_eq]; unfold MAX_SCORE; decide
      have hnot_reop : vplan.reopened = false := by
        have hsr := should_reopen_on_nonzero_score_false splan.next_task score now (by omega)
        have hcv := hvs.2.2.2.2.2.2.2.2
        unfold commit_verify_plan at hcv
        simp only [hsr, bind_ok, Bool.false_eq_true, ↓reduceIte] at hcv
        rcases try_bind_eq_ok_inv hcv with ⟨sp, _, hcv⟩
        rcases bind_eq_ok_inv hcv with ⟨cw, _, hcv⟩
        rcases try_ok_or_eq_ok_inv hcv with ⟨cdl, _, hcv⟩
        simp only [ok_inj_iff] at hcv
        cases hcv; rfl
      have hbranch := hcommit.2.resolve_left (by intro hr; rw [hnot_reop] at hr; cases hr.1)
      have hesc_s : splan.next_task.escrow_lamports = task.escrow_lamports := by
        rw [hss.2.2.2.2.2.2.2.1, hcs.2.2.2.2.2.1]
      -- Also extract client_refund = 0 from score = MAX_SCORE and quality_threshold < MAX_SCORE
      have href0 : vplan.client_refund.val = 0 := by
        have hcv := hvs.2.2.2.2.2.2.2.2
        have hsr := should_reopen_on_nonzero_score_false splan.next_task score now (by omega)
        unfold commit_verify_plan at hcv
        simp only [hsr, bind_ok, Bool.false_eq_true, ↓reduceIte] at hcv
        rcases try_bind_eq_ok_inv hcv with ⟨sp, hsp, hcv⟩
        rcases bind_eq_ok_inv hcv with ⟨cw, _, hcv⟩
        rcases try_ok_or_eq_ok_inv hcv with ⟨cdl, _, hcv⟩
        simp only [ok_inj_iff] at hcv
        cases hcv
        have hps := compute_payout_sound splan.next_task.escrow_lamports score
          global.quality_threshold global.protocol_fee_bps sp hsp
        exact (hps.2.2.2.2.2.2.2 ⟨hscore_val, hvs.2.2.2.2.2.2.1⟩).1
      have hcc_eq : splan.next_agent.claimed_count = agent.claimed_count := by
        apply UScalar.eq_of_val_eq
        have h1 := hss.2.2.2.2.2.2.2.2.1
        have h2 := hcs.2.2.2.2.2.2.1
        omega
      have httc_eq : splan.next_agent.total_tasks_claimed.val = agent.total_tasks_claimed.val + 1 := by
        rw [hss.2.2.2.2.2.2.2.2.2]
        exact hcs.2.2.2.2.2.2.2
      refine ⟨hcs.1, hcs.2.1, hscore_eq, hbranch.2.1, ?_, hbranch.2.2.1, hbranch.2.2.2.1,
        href0, ?_, ?_, hcc_eq, httc_eq⟩
      · rw [hcommit.1, hesc_s]
      · have hcons := hbranch.2.2.2.2.1
        rw [hesc_s] at hcons
        dsimp only
        omega
      · have hle := hbranch.2.2.2.2.2.1; exact hle

/-- `ISA-CHAIN-4` anti-reset guarantee: once an agent has claimed at least one task via
    `plan_claim`, `plan_claim_session`, or `plan_atomic_m2_verify`, `plan_close_agent_state`
    can never succeed on the resulting `CoreAgentState`. -/
theorem plan_close_agent_state_blocked_after_claim
    (agent next_agent : CoreAgentState) (caller_is_agent : Bool) (now : Std.I64)
    (hclaimed : next_agent.total_tasks_claimed.val = agent.total_tasks_claimed.val + 1) :
    plan_close_agent_state next_agent caller_is_agent now ≠ ok (.Ok ()) := by
  intro hok
  have hiff := (plan_close_agent_state_iff next_agent caller_is_agent now).mp hok
  omega

/-- Soundness & exact lamport conservation of `plan_finalize` (`ISA-CHAIN-1` pause-invariant
    settlement): works regardless of `global.paused`, requires `Verified` status, challenge window
    closed (`now > challenge_deadline`), and valid payout recipient; transitions to `Finalized` and
    drains 100% of `escrow_lamports` (`to_agent + to_treasury + to_client = escrow_lamports`). -/
theorem plan_finalize_sound
    (task : CoreTaskState) (global : CoreGlobalParams) (now : Std.I64)
    (payout_recipient_valid : Bool) (plan : FinalizePlan)
    (h : plan_finalize task global now payout_recipient_valid = ok (.Ok plan)) :
    task.status = .Verified ∧
    task.challenge_deadline.val < now.val ∧
    payout_recipient_valid = true ∧
    plan.next_task = { task with status := .Finalized } ∧
    plan.to_agent = task.payment_amount ∧
    plan.to_treasury = task.fee_amount ∧
    plan.escrow_released = task.escrow_lamports ∧
    plan.to_agent.val + plan.to_treasury.val + plan.to_client.val = task.escrow_lamports.val := by
  unfold plan_finalize at h
  cases hs : task.status with
  | Verified =>
    simp only [hs] at h
    by_cases hcd : now <= task.challenge_deadline
    · simp [hcd] at h
    simp only [hcd, ↓reduceIte] at h
    have hcd_lt : task.challenge_deadline.val < now.val := by
      have : ¬ (now.val ≤ task.challenge_deadline.val) := by simpa using hcd
      omega
    cases payout_recipient_valid with
    | false => simp at h
    | true =>
      simp only [↓reduceIte] at h
      rcases try_ok_or_eq_ok_inv h with ⟨tot, htot, h⟩
      simp only [lift, ok_inj_iff] at htot
      have htot' := (u64_checked_add_some_iff _ _ _).mp htot
      by_cases hgt : tot > task.escrow_lamports
      · simp [hgt] at h
      simp only [hgt, ↓reduceIte] at h
      rcases try_ok_or_eq_ok_inv h with ⟨ref, href, h⟩
      simp only [lift, ok_inj_iff] at href h
      cases h
      have href' := (u64_checked_sub_some_iff _ _ _).mp href
      exact ⟨rfl, hcd_lt, rfl, rfl, rfl, rfl, rfl, by dsimp only; omega⟩
  | Open | Claimed | Submitted | Finalized | Disputed | Resolved | Approved | Expired
    | EmergencyReturned =>
    simp [hs] at h

/-- `ISA-CHAIN-1` pause invariance of `plan_finalize`: finalization depends solely on task state,
    timestamp, and recipient validity, never on `global` (including `global.paused`). -/
theorem plan_finalize_pause_invariant
    (task : CoreTaskState) (g1 g2 : CoreGlobalParams) (now : Std.I64)
    (payout_recipient_valid : Bool) :
    plan_finalize task g1 now payout_recipient_valid =
      plan_finalize task g2 now payout_recipient_valid := rfl

/-- Completeness of `plan_finalize` (`ISA-CHAIN-1` pause-safe liveness for `Verified` tasks):
    for ANY `global` (paused OR unpaused), whenever `Verified`, `now > challenge_deadline`,
    `payout_recipient_valid = true`, and `payment_amount + fee_amount ≤ escrow_lamports`,
    `plan_finalize` is guaranteed to succeed and conserve 100% of `escrow_lamports`. -/
theorem plan_finalize_complete
    (task : CoreTaskState) (global : CoreGlobalParams) (now : Std.I64)
    (hst : task.status = .Verified)
    (hnow : task.challenge_deadline.val < now.val)
    (hle : task.payment_amount.val + task.fee_amount.val ≤ task.escrow_lamports.val) :
    ∃ plan, plan_finalize task global now true = ok (.Ok plan) ∧
      plan.next_task.status = .Finalized ∧
      plan.to_agent.val + plan.to_treasury.val + plan.to_client.val = task.escrow_lamports.val := by
  unfold plan_finalize
  have hnle : ¬ (now <= task.challenge_deadline) := by
    simp only [not_le]; exact hnow
  simp only [hst, hnle, ↓reduceIte, lift, bind_ok]
  have hadd_spec := U64.checked_add_bv_spec task.payment_amount task.fee_amount
  cases hadd : U64.checked_add task.payment_amount task.fee_amount with
  | none =>
    rw [hadd] at hadd_spec
    have hesc := task.escrow_lamports.hBounds
    simp only [UScalarTy.numBits] at hesc
    rw [u64_max_val] at hadd_spec
    omega
  | some tot =>
    rw [hadd] at hadd_spec
    rcases hadd_spec with ⟨_, htot_val, _⟩
    simp only [ok_or_some_eq, bind_ok, try_branch_ok]
    have hnotgt : ¬ (tot > task.escrow_lamports) := by
      have : tot.val ≤ task.escrow_lamports.val := by omega
      exact not_lt_of_ge this
    simp only [hnotgt, ↓reduceIte]
    have hsub_spec := U64.checked_sub_bv_spec task.escrow_lamports tot
    cases hsub : U64.checked_sub task.escrow_lamports tot with
    | none => rw [hsub] at hsub_spec; omega
    | some ref =>
      rw [hsub] at hsub_spec
      rcases hsub_spec with ⟨hsub_le, href_val, _⟩
      simp only [ok_or_some_eq, bind_ok, try_branch_ok]
      exact ⟨_, rfl, rfl, by dsimp only; omega⟩

/-- Soundness of `plan_challenge` (`ISA-CHAIN-1` pause-invariant challenging): works regardless
    of `global.paused` so governance pause cannot suppress disputes during an open challenge window;
    requires `Verified` status, `now < challenge_deadline`, and valid bond computation; transitions
    to `Disputed` and creates an unresolved challenge with exact `bond_inflow`. -/
theorem plan_challenge_sound
    (task : CoreTaskState) (global : CoreGlobalParams) (is_client_challenge : Bool)
    (now : Std.I64) (plan : ChallengePlan)
    (h : plan_challenge task global is_client_challenge now = ok (.Ok plan)) :
    task.status = .Verified ∧
    now.val < task.challenge_deadline.val ∧
    plan.next_task = { task with status := .Disputed } ∧
    plan.challenge.bond_lamports = plan.bond_inflow ∧
    plan.challenge.created_at = now ∧
    plan.challenge.resolved = false ∧
    plan.challenge.challenger_won = false ∧
    2 ≤ global.challenge_bond_multiplier_bps.val ∧
    global.challenge_bond_multiplier_bps.val ≤ 10 ∧
    plan.bond_inflow.val = task.escrow_lamports.val * global.challenge_bond_multiplier_bps.val := by
  unfold plan_challenge at h
  cases hs : task.status with
  | Verified =>
    simp only [hs] at h
    by_cases hcd : now >= task.challenge_deadline
    · simp [hcd] at h
    simp only [hcd, ↓reduceIte, lift, bind_ok] at h
    have hcd_lt : now.val < task.challenge_deadline.val := by
      have : ¬ (task.challenge_deadline.val ≤ now.val) := by simpa [ge_iff_le] using hcd
      omega
    by_cases hgt : global.challenge_bond_multiplier_bps > UScalar.cast .U16 core.num.U8.MAX
    · simp [hgt] at h
    simp only [hgt, ↓reduceIte] at h
    have hle255 : global.challenge_bond_multiplier_bps.val ≤ 255 := by
      have h1 : ¬ ((UScalar.cast .U16 core.num.U8.MAX).val < global.challenge_bond_multiplier_bps.val) :=
        by simpa [gt_iff_lt] using hgt
      rw [u8_cast_u16_val, u8_max_eq] at h1
      omega
    rcases try_bind_eq_ok_inv h with ⟨bond, hbond, h⟩
    simp only [ok_inj_iff] at h
    cases h
    have hb := (compute_challenge_bond_iff task.escrow_lamports
      (UScalar.cast .U8 global.challenge_bond_multiplier_bps) bond).mp hbond
    have hmcast := u16_cast_u8_val global.challenge_bond_multiplier_bps hle255
    rw [hmcast] at hb
    exact ⟨rfl, hcd_lt, rfl, rfl, rfl, rfl, rfl, hb.1, hb.2.1, hb.2.2.2⟩
  | Open | Claimed | Submitted | Finalized | Disputed | Resolved | Approved | Expired
    | EmergencyReturned =>
    simp [hs] at h

/-- `ISA-CHAIN-1` pause invariance of `plan_challenge`: pausing the protocol cannot block
    challenging an erroneous `Verified` task while its challenge window is open. -/
theorem plan_challenge_pause_invariant
    (task : CoreTaskState) (global : CoreGlobalParams) (is_client_challenge : Bool)
    (now : Std.I64) :
    plan_challenge task { global with paused := true } is_client_challenge now =
      plan_challenge task { global with paused := false } is_client_challenge now := rfl

/-- Soundness & exact escrow+bond conservation of `plan_resolve_challenge`:
    works regardless of `global.paused`, requires `Disputed` status, authority caller,
    matching unresolved challenge, and open authority dispute window; transitions to `Resolved`,
    marks challenge `resolved = true`, and conserves 100% of BOTH `escrow_lamports` and `bond_lamports`. -/
theorem plan_resolve_challenge_sound
    (task : CoreTaskState) (challenge : CoreChallengeState) (global : CoreGlobalParams)
    (challenger_won caller_is_authority challenge_matches_task payout_recipient_valid : Bool)
    (now : Std.I64) (plan : ResolveChallengePlan)
    (h : plan_resolve_challenge task challenge global challenger_won caller_is_authority
      challenge_matches_task payout_recipient_valid now = ok (.Ok plan)) :
    task.status = .Disputed ∧
    caller_is_authority = true ∧
    challenge_matches_task = true ∧
    challenge.resolved = false ∧
    plan.next_task = { task with status := .Resolved } ∧
    plan.next_challenge = { challenge with resolved := true, challenger_won } ∧
    plan.escrow_released = task.escrow_lamports ∧
    plan.bond_released = challenge.bond_lamports ∧
    plan.escrow_to_agent.val + plan.escrow_to_treasury.val + plan.escrow_to_client.val =
      task.escrow_lamports.val ∧
    plan.bond_to_agent.val + plan.bond_to_treasury.val + plan.bond_to_challenger.val =
      challenge.bond_lamports.val := by
  unfold plan_resolve_challenge at h
  cases hs : task.status with
  | Disputed =>
    simp only [hs] at h
    cases caller_is_authority with
    | false => simp at h
    | true =>
      simp only [↓reduceIte] at h
      cases challenge_matches_task with
      | false => simp at h
      | true =>
        simp only [↓reduceIte] at h
        cases hres : challenge.resolved with
        | true => simp [hres] at h
        | false =>
          simp only [hres, Bool.false_eq_true, ↓reduceIte] at h
          rcases try_bind_eq_ok_inv h with ⟨_, _, h⟩
          cases challenger_won with
          | true =>
            simp only [↓reduceIte, ok_inj_iff] at h
            cases h
            exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, by simp, by simp⟩
          | false =>
            simp only [Bool.false_eq_true, ↓reduceIte] at h
            cases payout_recipient_valid with
            | false => simp at h
            | true =>
              simp only [↓reduceIte] at h
              rcases try_ok_or_eq_ok_inv h with ⟨tot, htot, h⟩
              rcases try_ok_or_eq_ok_inv h with ⟨ref, href, h⟩
              rcases try_bind_eq_ok_inv h with ⟨bsplit, hbsplit, h⟩
              simp only [lift, ok_inj_iff] at htot href h
              cases h
              have htot' := (u64_checked_add_some_iff _ _ _).mp htot
              have href' := (u64_checked_sub_some_iff _ _ _).mp href
              have hbs := compute_bond_slash_sound challenge.bond_lamports
                global.bond_slash_treasury_bps bsplit hbsplit
              refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, ?_, ?_⟩
              · dsimp only; omega
              · dsimp only
                have h0 : (0#u64 : Std.U64).val = 0 := by decide
                omega
  | Open | Claimed | Submitted | Verified | Finalized | Resolved | Approved | Expired
    | EmergencyReturned =>
    simp [hs] at h

/-- Completeness of authority `plan_resolve_challenge` (with `challenger_won := true`)
    whenever dispute window is disabled (`≤ 0`) or `now` is within the authority window:
    works even if `global.paused = true` and unconditionally drains 100% of escrow + bond. -/
theorem plan_resolve_challenge_complete_challenger_wins
    (task : CoreTaskState) (challenge : CoreChallengeState) (global : CoreGlobalParams)
    (now : Std.I64)
    (hst : task.status = .Disputed)
    (hunres : challenge.resolved = false)
    (hwin : global.dispute_resolution_window_seconds.val ≤ 0 ∨
      (I64.min ≤ challenge.created_at.val + global.dispute_resolution_window_seconds.val ∧
       challenge.created_at.val + global.dispute_resolution_window_seconds.val ≤ I64.max ∧
       now.val ≤ challenge.created_at.val + global.dispute_resolution_window_seconds.val)) :
    ∃ plan, plan_resolve_challenge task challenge global true true true true now = ok (.Ok plan) ∧
      plan.next_task.status = .Resolved ∧
      plan.next_challenge.resolved = true ∧
      plan.escrow_to_agent.val + plan.escrow_to_treasury.val + plan.escrow_to_client.val =
        task.escrow_lamports.val ∧
      plan.bond_to_agent.val + plan.bond_to_treasury.val + plan.bond_to_challenger.val =
        challenge.bond_lamports.val := by
  have hcw := (check_authority_dispute_window_iff challenge.created_at
    global.dispute_resolution_window_seconds now).mpr hwin
  unfold plan_resolve_challenge
  simp only [hst, hunres, Bool.false_eq_true, ↓reduceIte, hcw, bind_ok, try_branch_ok]
  exact ⟨_, rfl, rfl, rfl, by simp, by simp⟩

/-- Soundness & exact escrow+bond conservation of permissionless `plan_resolve_challenge_default`:
    works regardless of `global.paused`, requires `Disputed` status, unresolved matching challenge,
    enabled dispute window (`> 0`) expired (`now > created_at + window`), and valid payout recipient;
    drains 100% of escrow and returns 100% of bond to challenger. -/
theorem plan_resolve_challenge_default_sound
    (task : CoreTaskState) (challenge : CoreChallengeState) (global : CoreGlobalParams)
    (challenge_matches_task payout_recipient_valid : Bool) (now : Std.I64)
    (plan : ResolveChallengePlan)
    (h : plan_resolve_challenge_default task challenge global challenge_matches_task
      payout_recipient_valid now = ok (.Ok plan)) :
    task.status = .Disputed ∧
    challenge_matches_task = true ∧
    challenge.resolved = false ∧
    0 < global.dispute_resolution_window_seconds.val ∧
    challenge.created_at.val + global.dispute_resolution_window_seconds.val < now.val ∧
    payout_recipient_valid = true ∧
    plan.next_task = { task with status := .Resolved } ∧
    plan.next_challenge = { challenge with resolved := true, challenger_won := false } ∧
    plan.escrow_released = task.escrow_lamports ∧
    plan.bond_released = challenge.bond_lamports ∧
    plan.bond_slashed = 0#u64 ∧
    plan.bond_to_agent = 0#u64 ∧
    plan.bond_to_treasury = 0#u64 ∧
    plan.bond_to_challenger = challenge.bond_lamports ∧
    plan.escrow_to_agent.val + plan.escrow_to_treasury.val + plan.escrow_to_client.val =
      task.escrow_lamports.val ∧
    plan.bond_to_agent.val + plan.bond_to_treasury.val + plan.bond_to_challenger.val =
      challenge.bond_lamports.val := by
  unfold plan_resolve_challenge_default at h
  cases hs : task.status with
  | Disputed =>
    simp only [hs] at h
    cases challenge_matches_task with
    | false => simp at h
    | true =>
      simp only [↓reduceIte] at h
      cases hres : challenge.resolved with
      | true => simp [hres] at h
      | false =>
        simp only [hres, Bool.false_eq_true, ↓reduceIte] at h
        by_cases hdw : global.dispute_resolution_window_seconds <= 0#i64
        · simp [hdw] at h
        simp only [hdw, ↓reduceIte] at h
        have hdw_pos : 0 < global.dispute_resolution_window_seconds.val := by
          have : ¬ (global.dispute_resolution_window_seconds.val ≤ 0) := by simpa using hdw
          omega
        rcases try_ok_or_eq_ok_inv h with ⟨dl, hdl, h⟩
        simp only [lift, ok_inj_iff] at hdl
        have hdl' := (i64_checked_add_some_iff _ _ _).mp hdl
        by_cases hnow : now <= dl
        · simp [hnow] at h
        simp only [hnow, ↓reduceIte] at h
        have hnow_gt : dl.val < now.val := by
          have : ¬ (now.val ≤ dl.val) := by simpa using hnow
          omega
        cases payout_recipient_valid with
        | false => simp at h
        | true =>
          simp only [↓reduceIte] at h
          rcases try_ok_or_eq_ok_inv h with ⟨tot, htot, h⟩
          simp only [lift, ok_inj_iff] at htot
          have htot' := (u64_checked_add_some_iff _ _ _).mp htot
          by_cases hgt : tot > task.escrow_lamports
          · simp [hgt] at h
          simp only [hgt, ↓reduceIte] at h
          rcases try_ok_or_eq_ok_inv h with ⟨ref, href, h⟩
          simp only [lift, ok_inj_iff] at href h
          cases h
          have href' := (u64_checked_sub_some_iff _ _ _).mp href
          exact ⟨rfl, rfl, rfl, hdw_pos, by omega, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl,
            by dsimp only; omega, by simp⟩
  | Open | Claimed | Submitted | Verified | Finalized | Resolved | Approved | Expired
    | EmergencyReturned =>
    simp [hs] at h

/-- Completeness of permissionless `plan_resolve_challenge_default` (liveness for `Disputed` tasks):
    works even if `global.paused = true`, whenever `dispute_resolution_window_seconds > 0`,
    `now` exceeds `created_at + dispute_resolution_window_seconds` (without `I64` overflow),
    and `payment_amount + fee_amount ≤ escrow_lamports`. -/
theorem plan_resolve_challenge_default_complete
    (task : CoreTaskState) (challenge : CoreChallengeState) (global : CoreGlobalParams)
    (now : Std.I64)
    (hst : task.status = .Disputed)
    (hunres : challenge.resolved = false)
    (hdw : 0 < global.dispute_resolution_window_seconds.val)
    (hmin : I64.min ≤ challenge.created_at.val + global.dispute_resolution_window_seconds.val)
    (hmax : challenge.created_at.val + global.dispute_resolution_window_seconds.val ≤ I64.max)
    (hnow : challenge.created_at.val + global.dispute_resolution_window_seconds.val < now.val)
    (hle : task.payment_amount.val + task.fee_amount.val ≤ task.escrow_lamports.val) :
    ∃ plan, plan_resolve_challenge_default task challenge global true true now = ok (.Ok plan) ∧
      plan.next_task.status = .Resolved ∧
      plan.next_challenge.resolved = true ∧
      plan.escrow_to_agent.val + plan.escrow_to_treasury.val + plan.escrow_to_client.val =
        task.escrow_lamports.val ∧
      plan.bond_to_agent.val + plan.bond_to_treasury.val + plan.bond_to_challenger.val =
        challenge.bond_lamports.val := by
  unfold plan_resolve_challenge_default
  have hndw : ¬ (global.dispute_resolution_window_seconds <= 0#i64) := by
    simp only [not_le]; exact hdw
  simp only [hst, hunres, Bool.false_eq_true, ↓reduceIte, hndw, lift, bind_ok]
  have hdl_spec := I64.checked_add_bv_spec challenge.created_at global.dispute_resolution_window_seconds
  change match I64.checked_add challenge.created_at global.dispute_resolution_window_seconds with
    | some _ => _ | none => _ at hdl_spec
  cases hdl : I64.checked_add challenge.created_at global.dispute_resolution_window_seconds with
  | none =>
    rw [hdl] at hdl_spec
    exact False.elim (hdl_spec ⟨hmin, hmax⟩)
  | some dl =>
    rw [hdl] at hdl_spec
    rcases hdl_spec with ⟨_, _, hdl_val, _⟩
    simp only [ok_or_some_eq, bind_ok, try_branch_ok]
    have hnle : ¬ (now <= dl) := by
      have : dl.val < now.val := by omega
      exact not_le_of_gt this
    simp only [hnle, ↓reduceIte]
    have hadd_spec := U64.checked_add_bv_spec task.payment_amount task.fee_amount
    cases hadd : U64.checked_add task.payment_amount task.fee_amount with
    | none =>
      rw [hadd] at hadd_spec
      have hesc := task.escrow_lamports.hBounds
      simp only [UScalarTy.numBits] at hesc
      rw [u64_max_val] at hadd_spec
      omega
    | some tot =>
      rw [hadd] at hadd_spec
      rcases hadd_spec with ⟨_, htot_val, _⟩
      simp only [ok_or_some_eq, bind_ok, try_branch_ok]
      have hnotgt : ¬ (tot > task.escrow_lamports) := by
        have : tot.val ≤ task.escrow_lamports.val := by omega
        exact not_lt_of_ge this
      simp only [hnotgt, ↓reduceIte]
      have hsub_spec := U64.checked_sub_bv_spec task.escrow_lamports tot
      cases hsub : U64.checked_sub task.escrow_lamports tot with
      | none => rw [hsub] at hsub_spec; omega
      | some ref =>
        rw [hsub] at hsub_spec
        rcases hsub_spec with ⟨hsub_le, href_val, _⟩
        simp only [ok_or_some_eq, bind_ok, try_branch_ok]
        exact ⟨_, rfl, rfl, rfl, by dsimp only; omega, by simp⟩

/-- Soundness & exact escrow conservation of `plan_expire`:
    works regardless of `global.paused`, accepts only `{Open, Claimed, Submitted, Approved}`,
    transitions to `Expired`, refunds 100% of `escrow_lamports` to the client, and sets
    `decrement_agent_claimed_count = true` iff the prior status was `Claimed`. -/
theorem plan_expire_sound
    (task : CoreTaskState) (global : CoreGlobalParams) (now : Std.I64) (plan : ExpirePlan)
    (h : plan_expire task global now = ok (.Ok plan)) :
    (task.status = .Open ∨ task.status = .Claimed ∨
      task.status = .Submitted ∨ task.status = .Approved) ∧
    plan.next_task = { task with status := .Expired } ∧
    plan.escrow_to_client = task.escrow_lamports ∧
    (plan.decrement_agent_claimed_count = true ↔ task.status = .Claimed) := by
  unfold plan_expire at h
  cases hs : task.status with
  | Open =>
    simp only [hs] at h
    by_cases hdl : now <= task.deadline
    · simp [hdl] at h
    simp only [hdl, ↓reduceIte, ok_inj_iff] at h
    cases h
    exact ⟨Or.inl rfl, rfl, rfl, by simp⟩
  | Claimed =>
    simp only [hs] at h
    by_cases hdl : now <= task.deadline
    · simp [hdl] at h
    simp only [hdl, ↓reduceIte, ok_inj_iff] at h
    cases h
    exact ⟨Or.inr (Or.inl rfl), rfl, rfl, by simp⟩
  | Submitted =>
    simp only [hs] at h
    rcases bind_eq_ok_inv h with ⟨vt, _, h⟩
    rcases try_ok_or_eq_ok_inv h with ⟨dl, _, h⟩
    by_cases hnow : now <= dl
    · simp [hnow] at h
    simp only [hnow, ↓reduceIte, ok_inj_iff] at h
    cases h
    exact ⟨Or.inr (Or.inr (Or.inl rfl)), rfl, rfl, by simp⟩
  | Approved =>
    simp only [hs] at h
    rcases bind_eq_ok_inv h with ⟨vt, _, h⟩
    rcases try_ok_or_eq_ok_inv h with ⟨dl, _, h⟩
    by_cases hnow : now <= dl
    · simp [hnow] at h
    simp only [hnow, ↓reduceIte, ok_inj_iff] at h
    cases h
    exact ⟨Or.inr (Or.inr (Or.inr rfl)), rfl, rfl, by simp⟩
  | Verified | Finalized | Disputed | Resolved | Expired | EmergencyReturned =>
    simp [hs] at h

/-- Completeness of `plan_expire` for `Open` and `Claimed` tasks once `now > deadline`
    (works even when `global.paused = true`). -/
theorem plan_expire_complete_open_claimed
    (task : CoreTaskState) (global : CoreGlobalParams) (now : Std.I64)
    (hst : task.status = .Open ∨ task.status = .Claimed)
    (hnow : task.deadline.val < now.val) :
    ∃ plan, plan_expire task global now = ok (.Ok plan) ∧
      plan.next_task.status = .Expired ∧
      plan.escrow_to_client = task.escrow_lamports := by
  have hnle : ¬ (now <= task.deadline) := by simp only [not_le]; exact hnow
  unfold plan_expire
  rcases hst with ho | hc
  · simp only [ho, hnle, ↓reduceIte]; exact ⟨_, rfl, rfl, rfl⟩
  · simp only [hc, hnle, ↓reduceIte]; exact ⟨_, rfl, rfl, rfl⟩

/-- Completeness of `plan_expire` for `Submitted` and `Approved` tasks once `now` exceeds
    `submitted_at + effective_verification_timeout` (works even when `global.paused = true`). -/
theorem plan_expire_complete_submitted_approved
    (task : CoreTaskState) (global : CoreGlobalParams) (now : Std.I64)
    (hst : task.status = .Submitted ∨ task.status = .Approved)
    (hmin : I64.min ≤ task.submitted_at.val +
      effectiveI64OverrideVal task.verification_timeout_override global.verification_timeout_seconds)
    (hmax : task.submitted_at.val +
      effectiveI64OverrideVal task.verification_timeout_override global.verification_timeout_seconds ≤ I64.max)
    (hnow : task.submitted_at.val +
      effectiveI64OverrideVal task.verification_timeout_override global.verification_timeout_seconds < now.val) :
    ∃ plan, plan_expire task global now = ok (.Ok plan) ∧
      plan.next_task.status = .Expired ∧
      plan.escrow_to_client = task.escrow_lamports := by
  rcases effective_i64_override_spec task.verification_timeout_override
    global.verification_timeout_seconds with ⟨vt, hvt_eq, hvt_val⟩
  have hdl_spec := I64.checked_add_bv_spec task.submitted_at vt
  change match I64.checked_add task.submitted_at vt with | some _ => _ | none => _ at hdl_spec
  cases hdl : I64.checked_add task.submitted_at vt with
  | none =>
    rw [hdl] at hdl_spec
    rw [hvt_val] at hdl_spec
    exact False.elim (hdl_spec ⟨hmin, hmax⟩)
  | some dl =>
    rw [hdl] at hdl_spec
    rcases hdl_spec with ⟨_, _, hdl_val, _⟩
    have hnle : ¬ (now <= dl) := by
      have : dl.val < now.val := by rw [hdl_val, hvt_val]; exact hnow
      exact not_le_of_gt this
    unfold plan_expire
    rcases hst with hs | ha
    · simp only [hs, hvt_eq, bind_ok, lift, hdl, ok_or_some_eq, try_branch_ok, hnle, ↓reduceIte]
      exact ⟨_, rfl, rfl, rfl⟩
    · simp only [ha, hvt_eq, bind_ok, lift, hdl, ok_or_some_eq, try_branch_ok, hnle, ↓reduceIte]
      exact ⟨_, rfl, rfl, rfl⟩

/-- Soundness of `plan_emergency_return`: requires authority caller, `{Open, Claimed}` status,
    and matching client; transitions to `EmergencyReturned`, returns `task_account_lamports`,
    and sets `decrement_agent_claimed_count = true` iff prior status was `Claimed`. -/
theorem plan_emergency_return_sound
    (task : CoreTaskState) (caller_is_authority client_matches : Bool)
    (task_account_lamports : Std.U64) (plan : EmergencyReturnPlan)
    (h : plan_emergency_return task caller_is_authority client_matches task_account_lamports =
      ok (.Ok plan)) :
    caller_is_authority = true ∧
    client_matches = true ∧
    (task.status = .Open ∨ task.status = .Claimed) ∧
    plan.next_task = { task with status := .EmergencyReturned } ∧
    plan.lamports_to_client = task_account_lamports ∧
    (plan.decrement_agent_claimed_count = true ↔ task.status = .Claimed) := by
  unfold plan_emergency_return at h
  cases caller_is_authority with
  | false => simp at h
  | true =>
    simp only [↓reduceIte] at h
    cases hs : task.status with
    | Open =>
      simp only [hs, is_emergency_returnable_status, bind_ok, ↓reduceIte] at h
      cases client_matches with
      | false => simp at h
      | true =>
        simp only [↓reduceIte, ok_inj_iff] at h
        cases h
        exact ⟨rfl, rfl, Or.inl rfl, rfl, rfl, by simp⟩
    | Claimed =>
      simp only [hs, is_emergency_returnable_status, bind_ok, ↓reduceIte] at h
      cases client_matches with
      | false => simp at h
      | true =>
        simp only [↓reduceIte, ok_inj_iff] at h
        cases h
        exact ⟨rfl, rfl, Or.inr rfl, rfl, rfl, by simp⟩
    | Submitted | Verified | Finalized | Disputed | Resolved | Approved | Expired
      | EmergencyReturned =>
      simp [hs, is_emergency_returnable_status, bind_ok] at h

/-- Completeness of `plan_emergency_return` for `Open` and `Claimed` tasks. -/
theorem plan_emergency_return_complete
    (task : CoreTaskState) (task_account_lamports : Std.U64)
    (hst : task.status = .Open ∨ task.status = .Claimed) :
    ∃ plan, plan_emergency_return task true true task_account_lamports = ok (.Ok plan) ∧
      plan.next_task.status = .EmergencyReturned ∧
      plan.lamports_to_client = task_account_lamports := by
  unfold plan_emergency_return
  rcases hst with ho | hc
  · simp only [ho, is_emergency_returnable_status, bind_ok, ↓reduceIte]
    exact ⟨_, rfl, rfl, rfl⟩
  · simp only [hc, is_emergency_returnable_status, bind_ok, ↓reduceIte]
    exact ⟨_, rfl, rfl, rfl⟩

/-! ## 5. Tier 2: Multi-Step Inductive Escrow Solvency, No-Double-Payout & No-Stuck-Funds -/

/-- Terminal task statuses: once reached, 100% of escrow (and any challenge bond) has been
    released and no further lifecycle transition can execute. -/
def _root_.shillbot_core.TaskStatusCore.isTerminal : TaskStatusCore → Bool
  | .Finalized | .Resolved | .Expired | .EmergencyReturned => true
  | .Open | .Claimed | .Submitted | .Approved | .Verified | .Disputed => false

@[simp] theorem isTerminal_Open : TaskStatusCore.Open.isTerminal = false := rfl
@[simp] theorem isTerminal_Claimed : TaskStatusCore.Claimed.isTerminal = false := rfl
@[simp] theorem isTerminal_Submitted : TaskStatusCore.Submitted.isTerminal = false := rfl
@[simp] theorem isTerminal_Approved : TaskStatusCore.Approved.isTerminal = false := rfl
@[simp] theorem isTerminal_Verified : TaskStatusCore.Verified.isTerminal = false := rfl
@[simp] theorem isTerminal_Disputed : TaskStatusCore.Disputed.isTerminal = false := rfl
@[simp] theorem isTerminal_Finalized : TaskStatusCore.Finalized.isTerminal = true := rfl
@[simp] theorem isTerminal_Resolved : TaskStatusCore.Resolved.isTerminal = true := rfl
@[simp] theorem isTerminal_Expired : TaskStatusCore.Expired.isTerminal = true := rfl
@[simp] theorem isTerminal_EmergencyReturned : TaskStatusCore.EmergencyReturned.isTerminal = true := rfl

/-- Full single-task accounting state pairing the real extracted `CoreTaskState` and optional
    `CoreChallengeState` with exact `ℕ` cumulative inflow/outflow/vault balances and the net
    active claim-slot delta held by the task's agent. -/
structure ShillbotLedger where
  task : CoreTaskState
  challenge : Option CoreChallengeState
  deposited_escrow : ℕ
  deposited_bonds : ℕ
  paid_to_agent : ℕ
  paid_to_treasury : ℕ
  paid_to_client : ℕ
  paid_to_challenger : ℕ
  locked_escrow : ℕ
  locked_bond : ℕ
  active_claim_slots : ℕ

/-- Total cumulative lamports paid out across all recipients (agent, treasury, client, challenger). -/
def ShillbotLedger.totalPaidOut (s : ShillbotLedger) : ℕ :=
  s.paid_to_agent + s.paid_to_treasury + s.paid_to_client + s.paid_to_challenger

/-- Total lamports currently locked in the task escrow and challenge bond vaults. -/
def ShillbotLedger.totalLocked (s : ShillbotLedger) : ℕ :=
  s.locked_escrow + s.locked_bond

/-- Total cumulative lamports deposited (client escrow + challenger bonds). -/
def ShillbotLedger.totalDeposited (s : ShillbotLedger) : ℕ :=
  s.deposited_escrow + s.deposited_bonds

/-- Initial ledger state produced by an actual successful `plan_create_task` call. -/
def ShillbotInit (s : ShillbotLedger) : Prop :=
  ∃ (global : CoreGlobalParams) (client_rate : CoreClientRateState)
    (platform : Std.U8) (content_hash_is_nonzero : Bool)
    (deadline submit_margin claim_buffer : Std.I64) (escrow_lamports : Std.U64)
    (attestation_delay_override challenge_window_override verification_timeout_override : Std.U32)
    (requires_approval : Bool) (verification_kind : Std.U8) (now : Std.I64)
    (plan : CreateTaskPlan),
    plan_create_task global client_rate platform content_hash_is_nonzero deadline
      submit_margin claim_buffer escrow_lamports attestation_delay_override
      challenge_window_override verification_timeout_override requires_approval
      verification_kind now = ok (.Ok plan) ∧
    s = {
      task := plan.task,
      challenge := none,
      deposited_escrow := plan.escrow_inflow.val,
      deposited_bonds := 0,
      paid_to_agent := 0,
      paid_to_treasury := 0,
      paid_to_client := 0,
      paid_to_challenger := 0,
      locked_escrow := plan.escrow_inflow.val,
      locked_bond := 0,
      active_claim_slots := 0
    }

/-- Single-step lifecycle transition relation tying together ALL 15 post-creation extracted
    `shillbot_core` functions. Note that `global : CoreGlobalParams` is universally quantified
    per step, modeling arbitrary governance parameter updates between any two transactions. -/
inductive ShillbotStep : ShillbotLedger → ShillbotLedger → Prop
  | claim (s : ShillbotLedger) (agent : CoreAgentState) (global : CoreGlobalParams)
      (now : Std.I64) (bundle_satisfied : Bool) (plan : ClaimPlan)
      (h : plan_claim s.task agent global now bundle_satisfied = ok (.Ok plan)) :
      ShillbotStep s { s with
        task := plan.next_task,
        active_claim_slots := s.active_claim_slots + 1 }
  | claim_session (s : ShillbotLedger) (agent : CoreAgentState) (session : CoreSessionState)
      (global : CoreGlobalParams) (now : Std.I64) (bundle_satisfied : Bool) (plan : ClaimPlan)
      (h : plan_claim_session s.task agent session global now bundle_satisfied = ok (.Ok plan)) :
      ShillbotStep s { s with
        task := plan.next_task,
        active_claim_slots := s.active_claim_slots + 1 }
  | set_payout_to (s : ShillbotLedger) (caller_is_agent target_is_valid : Bool)
      (route_kind : Std.U8) (next_task : CoreTaskState)
      (h : plan_set_payout_to s.task caller_is_agent target_is_valid route_kind = ok (.Ok next_task)) :
      ShillbotStep s { s with task := next_task }
  | submit (s : ShillbotLedger) (agent : CoreAgentState) (global : CoreGlobalParams)
      (content_id_len : Std.U64) (caller_is_agent agent_state_matches : Bool)
      (now : Std.I64) (plan : SubmitPlan)
      (h : plan_submit s.task agent global content_id_len caller_is_agent agent_state_matches now =
        ok (.Ok plan)) :
      ShillbotStep s { s with
        task := plan.next_task,
        active_claim_slots := s.active_claim_slots - 1 }
  | submit_session (s : ShillbotLedger) (agent : CoreAgentState) (session : CoreSessionState)
      (global : CoreGlobalParams) (content_id_len : Std.U64)
      (caller_is_agent agent_state_matches : Bool) (now : Std.I64) (plan : SubmitPlan)
      (h : plan_submit_session s.task agent session global content_id_len caller_is_agent
        agent_state_matches now = ok (.Ok plan)) :
      ShillbotStep s { s with
        task := plan.next_task,
        active_claim_slots := s.active_claim_slots - 1 }
  | approve (s : ShillbotLedger) (caller_is_client : Bool) (next_task : CoreTaskState)
      (h : plan_approve s.task caller_is_client = ok (.Ok next_task)) :
      ShillbotStep s { s with task := next_task }
  | verify_oracle (s : ShillbotLedger) (global : CoreGlobalParams) (composite_score : Std.U64)
      (verification_hash_is_nonzero oracle_authorized_and_signed oracle_is_task_agent : Bool)
      (now : Std.I64) (plan : VerifyPlan)
      (h : plan_verify_oracle s.task global composite_score verification_hash_is_nonzero
        oracle_authorized_and_signed oracle_is_task_agent now = ok (.Ok plan)) :
      ShillbotStep s { s with task := plan.next_task }
  | verify_attested (s : ShillbotLedger) (global : CoreGlobalParams) (score : Std.U64)
      (verification_hash_is_nonzero attester_is_oracle_authority attester_is_task_agent : Bool)
      (now : Std.I64) (plan : VerifyPlan)
      (h : plan_verify_attested s.task global score verification_hash_is_nonzero
        attester_is_oracle_authority attester_is_task_agent now = ok (.Ok plan)) :
      ShillbotStep s { s with task := plan.next_task }
  | atomic_m2_verify (s : ShillbotLedger) (agent : CoreAgentState) (global : CoreGlobalParams)
      (content_id_len score : Std.U64)
      (verification_hash_is_nonzero attester_is_oracle_authority attester_is_task_agent : Bool)
      (now : Std.I64) (plan : AtomicM2VerifyPlan)
      (h : plan_atomic_m2_verify s.task agent global content_id_len score
        verification_hash_is_nonzero attester_is_oracle_authority attester_is_task_agent now =
        ok (.Ok plan)) :
      ShillbotStep s { s with task := plan.next_task }
  | finalize (s : ShillbotLedger) (global : CoreGlobalParams) (now : Std.I64)
      (payout_recipient_valid : Bool) (plan : FinalizePlan)
      (h : plan_finalize s.task global now payout_recipient_valid = ok (.Ok plan)) :
      ShillbotStep s { s with
        task := plan.next_task,
        paid_to_agent := s.paid_to_agent + plan.to_agent.val,
        paid_to_treasury := s.paid_to_treasury + plan.to_treasury.val,
        paid_to_client := s.paid_to_client + plan.to_client.val,
        locked_escrow := s.locked_escrow - plan.escrow_released.val }
  | challenge (s : ShillbotLedger) (global : CoreGlobalParams) (is_client_challenge : Bool)
      (now : Std.I64) (plan : ChallengePlan)
      (h : plan_challenge s.task global is_client_challenge now = ok (.Ok plan)) :
      ShillbotStep s { s with
        task := plan.next_task,
        challenge := some plan.challenge,
        deposited_bonds := s.deposited_bonds + plan.bond_inflow.val,
        locked_bond := s.locked_bond + plan.bond_inflow.val }
  | resolve_challenge (s : ShillbotLedger) (ch : CoreChallengeState) (global : CoreGlobalParams)
      (challenger_won caller_is_authority challenge_matches_task payout_recipient_valid : Bool)
      (now : Std.I64) (plan : ResolveChallengePlan)
      (hch : s.challenge = some ch)
      (h : plan_resolve_challenge s.task ch global challenger_won caller_is_authority
        challenge_matches_task payout_recipient_valid now = ok (.Ok plan)) :
      ShillbotStep s { s with
        task := plan.next_task,
        challenge := some plan.next_challenge,
        paid_to_agent := s.paid_to_agent + plan.escrow_to_agent.val + plan.bond_to_agent.val,
        paid_to_treasury := s.paid_to_treasury + plan.escrow_to_treasury.val + plan.bond_to_treasury.val,
        paid_to_client := s.paid_to_client + plan.escrow_to_client.val,
        paid_to_challenger := s.paid_to_challenger + plan.bond_to_challenger.val,
        locked_escrow := s.locked_escrow - plan.escrow_released.val,
        locked_bond := s.locked_bond - plan.bond_released.val }
  | resolve_challenge_default (s : ShillbotLedger) (ch : CoreChallengeState)
      (global : CoreGlobalParams) (challenge_matches_task payout_recipient_valid : Bool)
      (now : Std.I64) (plan : ResolveChallengePlan)
      (hch : s.challenge = some ch)
      (h : plan_resolve_challenge_default s.task ch global challenge_matches_task
        payout_recipient_valid now = ok (.Ok plan)) :
      ShillbotStep s { s with
        task := plan.next_task,
        challenge := some plan.next_challenge,
        paid_to_agent := s.paid_to_agent + plan.escrow_to_agent.val + plan.bond_to_agent.val,
        paid_to_treasury := s.paid_to_treasury + plan.escrow_to_treasury.val + plan.bond_to_treasury.val,
        paid_to_client := s.paid_to_client + plan.escrow_to_client.val,
        paid_to_challenger := s.paid_to_challenger + plan.bond_to_challenger.val,
        locked_escrow := s.locked_escrow - plan.escrow_released.val,
        locked_bond := s.locked_bond - plan.bond_released.val }
  | expire (s : ShillbotLedger) (global : CoreGlobalParams) (now : Std.I64) (plan : ExpirePlan)
      (h : plan_expire s.task global now = ok (.Ok plan)) :
      ShillbotStep s { s with
        task := plan.next_task,
        paid_to_client := s.paid_to_client + plan.escrow_to_client.val,
        locked_escrow := s.locked_escrow - plan.escrow_to_client.val,
        active_claim_slots :=
          if plan.decrement_agent_claimed_count then s.active_claim_slots - 1
          else s.active_claim_slots }
  | emergency_return (s : ShillbotLedger) (caller_is_authority client_matches : Bool)
      (plan : EmergencyReturnPlan)
      (h : plan_emergency_return s.task caller_is_authority client_matches s.task.escrow_lamports =
        ok (.Ok plan)) :
      ShillbotStep s { s with
        task := plan.next_task,
        paid_to_client := s.paid_to_client + plan.lamports_to_client.val,
        locked_escrow := s.locked_escrow - plan.lamports_to_client.val,
        active_claim_slots :=
          if plan.decrement_agent_claimed_count then s.active_claim_slots - 1
          else s.active_claim_slots }

/-- Inductive global ledger invariant capturing exact escrow/bond solvency, payout-ceiling safety,
    challenge synchronization, zero locked funds in terminal states, and exact agent claim-slot
    conservation. -/
structure ShillbotInvariant (s : ShillbotLedger) : Prop where
  escrow_pos : 0 < s.task.escrow_lamports.val
  deposited_escrow_eq : s.deposited_escrow = s.task.escrow_lamports.val
  payout_le_escrow : s.task.payment_amount.val + s.task.fee_amount.val ≤ s.task.escrow_lamports.val
  locked_escrow_eq : s.locked_escrow = if s.task.status.isTerminal then 0 else s.task.escrow_lamports.val
  disputed_sync : s.task.status = .Disputed →
    ∃ ch, s.challenge = some ch ∧ ch.resolved = false ∧ 0 < ch.bond_lamports.val ∧
      s.locked_bond = ch.bond_lamports.val ∧ s.deposited_bonds = ch.bond_lamports.val
  resolved_sync : s.task.status = .Resolved →
    ∃ ch, s.challenge = some ch ∧ ch.resolved = true ∧
      s.locked_bond = 0 ∧ s.deposited_bonds = ch.bond_lamports.val
  non_dispute_sync : s.task.status ≠ .Disputed → s.task.status ≠ .Resolved →
    s.challenge = none ∧ s.locked_bond = 0 ∧ s.deposited_bonds = 0
  solvency : s.totalPaidOut + s.totalLocked = s.totalDeposited
  claim_slot_sync : s.active_claim_slots = match s.task.status with | .Claimed => 1 | _ => 0

/-- Every freshly created task ledger satisfies `ShillbotInvariant`. -/
theorem shillbot_init_invariant {s : ShillbotLedger} (hinit : ShillbotInit s) :
    ShillbotInvariant s := by
  rcases hinit with ⟨g, cr, plat, chnz, dl, sm, cb, esc, ado, cwo, vto, req, vk, now, plan, hcr, rfl⟩
  have hps := plan_create_task_sound g cr plat chnz dl sm cb esc ado cwo vto req vk now plan hcr
  rcases hps with ⟨_, hst, hesc_eq, hinflow_eq, hesc_pos, _, hpay0, hfee0, _⟩
  refine ⟨hesc_pos, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · dsimp only; rw [hesc_eq, hinflow_eq]
  · dsimp only; rw [hpay0, hfee0]
    have h0 : (0#u64 : Std.U64).val = 0 := by decide
    omega
  · dsimp only; rw [hst, isTerminal_Open, hesc_eq, hinflow_eq]; rfl
  · intro h; dsimp only at h; rw [hst] at h; cases h
  · intro h; dsimp only at h; rw [hst] at h; cases h
  · intro _ _; exact ⟨rfl, rfl, rfl⟩
  · dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited]
    omega
  · dsimp only; rw [hst]

/-- Every single step in `ShillbotStep` preserves `ShillbotInvariant` (even under arbitrary
    governance `global` changes between steps!). -/
theorem shillbot_step_preserves_invariant {s s' : ShillbotLedger}
    (hinv : ShillbotInvariant s) (hstep : ShillbotStep s s') :
    ShillbotInvariant s' := by
  cases hstep with
  | claim agent global now bs plan h =>
    have hs := plan_claim_sound s.task agent global now bs plan h
    rcases hs with ⟨_, hst, _, _, _, hnext, _, _⟩
    have hnd := hinv.non_dispute_sync (by rw [hst]; intro hc; cases hc) (by rw [hst]; intro hc; cases hc)
    have hslot := hinv.claim_slot_sync; rw [hst] at hslot
    have hle := hinv.locked_escrow_eq; rw [hst, isTerminal_Open] at hle
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext]; simpa using hle
    · intro hc; dsimp only at hc; rw [hnext] at hc; cases hc
    · intro hc; dsimp only at hc; rw [hnext] at hc; cases hc
    · intro _ _; exact hnd
    · exact hinv.solvency
    · dsimp only; rw [hnext]; simp [hslot]
  | claim_session agent session global now bs plan h =>
    have hs := plan_claim_session_sound s.task agent session global now bs plan h
    rcases hs with ⟨_, _, _, hst, _, _, hnext, _, _⟩
    have hnd := hinv.non_dispute_sync (by rw [hst]; intro hc; cases hc) (by rw [hst]; intro hc; cases hc)
    have hslot := hinv.claim_slot_sync; rw [hst] at hslot
    have hle := hinv.locked_escrow_eq; rw [hst, isTerminal_Open] at hle
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext]; simpa using hle
    · intro hc; dsimp only at hc; rw [hnext] at hc; cases hc
    · intro hc; dsimp only at hc; rw [hnext] at hc; cases hc
    · intro _ _; exact hnd
    · exact hinv.solvency
    · dsimp only; rw [hnext]; simp [hslot]
  | set_payout_to ca tv rk next_task h =>
    have hs := plan_set_payout_to_sound s.task next_task ca tv rk h
    rcases hs with ⟨_, _, _, _, hnext⟩
    have hst_eq : next_task.status = s.task.status := by rw [hnext]
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext]; exact hinv.locked_escrow_eq
    · intro hc; dsimp only at hc; rw [hst_eq] at hc; exact hinv.disputed_sync hc
    · intro hc; dsimp only at hc; rw [hst_eq] at hc; exact hinv.resolved_sync hc
    · intro h1 h2; exact hinv.non_dispute_sync (by dsimp only at h1; rwa [← hst_eq]) (by dsimp only at h2; rwa [← hst_eq])
    · exact hinv.solvency
    · dsimp only; rw [hst_eq]; exact hinv.claim_slot_sync
  | submit agent global clen ca asm now plan h =>
    have hs := plan_submit_sound s.task agent global clen ca asm now plan h
    rcases hs with ⟨_, _, hst, _, _, _, _, hnext, _, _⟩
    have hnd := hinv.non_dispute_sync (by rw [hst]; intro hc; cases hc) (by rw [hst]; intro hc; cases hc)
    have hslot := hinv.claim_slot_sync; rw [hst] at hslot
    have hle := hinv.locked_escrow_eq; rw [hst, isTerminal_Claimed] at hle
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext]; simpa using hle
    · intro hc; dsimp only at hc; rw [hnext] at hc; cases hc
    · intro hc; dsimp only at hc; rw [hnext] at hc; cases hc
    · intro _ _; exact hnd
    · exact hinv.solvency
    · dsimp only; rw [hnext]; simp [hslot]
  | submit_session agent session global clen ca asm now plan h =>
    have hsess := plan_submit_session_sound s.task agent session global clen ca asm now plan h
    have hs := plan_submit_sound s.task agent global clen ca asm now plan hsess.2.2
    rcases hs with ⟨_, _, hst, _, _, _, _, hnext, _, _⟩
    have hnd := hinv.non_dispute_sync (by rw [hst]; intro hc; cases hc) (by rw [hst]; intro hc; cases hc)
    have hslot := hinv.claim_slot_sync; rw [hst] at hslot
    have hle := hinv.locked_escrow_eq; rw [hst, isTerminal_Claimed] at hle
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext]; simpa using hle
    · intro hc; dsimp only at hc; rw [hnext] at hc; cases hc
    · intro hc; dsimp only at hc; rw [hnext] at hc; cases hc
    · intro _ _; exact hnd
    · exact hinv.solvency
    · dsimp only; rw [hnext]; simp [hslot]
  | approve cc next_task h =>
    have hs := plan_approve_sound s.task next_task cc h
    rcases hs with ⟨hst, _, _, hnext⟩
    have hnd := hinv.non_dispute_sync (by rw [hst]; intro hc; cases hc) (by rw [hst]; intro hc; cases hc)
    have hslot := hinv.claim_slot_sync; rw [hst] at hslot
    have hle := hinv.locked_escrow_eq; rw [hst, isTerminal_Submitted] at hle
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext]; simpa using hle
    · intro hc; dsimp only at hc; rw [hnext] at hc; cases hc
    · intro hc; dsimp only at hc; rw [hnext] at hc; cases hc
    · intro _ _; exact hnd
    · exact hinv.solvency
    · dsimp only; rw [hnext]; simp [hslot]
  | verify_oracle global score hnz oas oia now plan h =>
    have hv := plan_verify_oracle_sound s.task global score hnz oas oia now plan h
    have hc := commit_verify_plan_sound s.task global score now plan hv.2.2.2.2.2.2.2
    have hst_nd : s.task.status ≠ .Disputed ∧ s.task.status ≠ .Resolved ∧
        s.task.status.isTerminal = false := by
      rcases hv.2.1 with hsub | happ
      · rw [hsub]; exact ⟨(fun h => by cases h), (fun h => by cases h), rfl⟩
      · rw [happ]; exact ⟨(fun h => by cases h), (fun h => by cases h), rfl⟩
    have hnd := hinv.non_dispute_sync hst_nd.1 hst_nd.2.1
    have hle := hinv.locked_escrow_eq; rw [hst_nd.2.2] at hle
    have hslot := hinv.claim_slot_sync
    have hslot0 : s.active_claim_slots = 0 := by
      rcases hv.2.1 with hsub | happ
      · rw [hsub] at hslot; exact hslot
      · rw [happ] at hslot; exact hslot
    rcases hc.2 with ⟨_, hnst, _, _, _, hpay0, hfee0⟩ | ⟨_, hnst, _, _, _, hple, _, _⟩
    · refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
      · dsimp only; rw [hc.1]; exact hinv.escrow_pos
      · dsimp only; rw [hc.1]; exact hinv.deposited_escrow_eq
      · dsimp only; rw [hpay0, hfee0]
        have h0 : (0#u64 : Std.U64).val = 0 := by decide
        omega
      · dsimp only; rw [hnst, isTerminal_Open, hc.1]; simpa using hle
      · intro h; dsimp only at h; rw [hnst] at h; cases h
      · intro h; dsimp only at h; rw [hnst] at h; cases h
      · intro _ _; exact hnd
      · exact hinv.solvency
      · dsimp only; rw [hnst]; exact hslot0
    · refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
      · dsimp only; rw [hc.1]; exact hinv.escrow_pos
      · dsimp only; rw [hc.1]; exact hinv.deposited_escrow_eq
      · exact hple
      · dsimp only; rw [hnst, isTerminal_Verified, hc.1]; simpa using hle
      · intro h; dsimp only at h; rw [hnst] at h; cases h
      · intro h; dsimp only at h; rw [hnst] at h; cases h
      · intro _ _; exact hnd
      · exact hinv.solvency
      · dsimp only; rw [hnst]; exact hslot0
  | verify_attested global score hnz aoa aia now plan h =>
    have hv := plan_verify_attested_sound s.task global score hnz aoa aia now plan h
    have hc := commit_verify_plan_sound s.task global score now plan hv.2.2.2.2.2.2.2.2
    have hst_nd : s.task.status ≠ .Disputed ∧ s.task.status ≠ .Resolved ∧
        s.task.status.isTerminal = false := by
      rcases hv.2.1 with hsub | happ
      · rw [hsub]; exact ⟨(fun h => by cases h), (fun h => by cases h), rfl⟩
      · rw [happ]; exact ⟨(fun h => by cases h), (fun h => by cases h), rfl⟩
    have hnd := hinv.non_dispute_sync hst_nd.1 hst_nd.2.1
    have hle := hinv.locked_escrow_eq; rw [hst_nd.2.2] at hle
    have hslot := hinv.claim_slot_sync
    have hslot0 : s.active_claim_slots = 0 := by
      rcases hv.2.1 with hsub | happ
      · rw [hsub] at hslot; exact hslot
      · rw [happ] at hslot; exact hslot
    rcases hc.2 with ⟨_, hnst, _, _, _, hpay0, hfee0⟩ | ⟨_, hnst, _, _, _, hple, _, _⟩
    · refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
      · dsimp only; rw [hc.1]; exact hinv.escrow_pos
      · dsimp only; rw [hc.1]; exact hinv.deposited_escrow_eq
      · dsimp only; rw [hpay0, hfee0]
        have h0 : (0#u64 : Std.U64).val = 0 := by decide
        omega
      · dsimp only; rw [hnst, isTerminal_Open, hc.1]; simpa using hle
      · intro h; dsimp only at h; rw [hnst] at h; cases h
      · intro h; dsimp only at h; rw [hnst] at h; cases h
      · intro _ _; exact hnd
      · exact hinv.solvency
      · dsimp only; rw [hnst]; exact hslot0
    · refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
      · dsimp only; rw [hc.1]; exact hinv.escrow_pos
      · dsimp only; rw [hc.1]; exact hinv.deposited_escrow_eq
      · exact hple
      · dsimp only; rw [hnst, isTerminal_Verified, hc.1]; simpa using hle
      · intro h; dsimp only at h; rw [hnst] at h; cases h
      · intro h; dsimp only at h; rw [hnst] at h; cases h
      · intro _ _; exact hnd
      · exact hinv.solvency
      · dsimp only; rw [hnst]; exact hslot0
  | atomic_m2_verify agent global clen score hnz aoa aia now plan h =>
    have hm := plan_atomic_m2_verify_sound s.task agent global clen score hnz aoa aia now plan h
    rcases hm with ⟨_, hst, _, hnst, hesc, _, _, _, _, hple, _, _⟩
    have hnd := hinv.non_dispute_sync (by rw [hst]; intro hc; cases hc) (by rw [hst]; intro hc; cases hc)
    have hle := hinv.locked_escrow_eq; rw [hst, isTerminal_Open] at hle
    have hslot := hinv.claim_slot_sync; rw [hst] at hslot
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hesc]; exact hinv.escrow_pos
    · dsimp only; rw [hesc]; exact hinv.deposited_escrow_eq
    · exact hple
    · dsimp only; rw [hnst, isTerminal_Verified, hesc]; simpa using hle
    · intro h; dsimp only at h; rw [hnst] at h; cases h
    · intro h; dsimp only at h; rw [hnst] at h; cases h
    · intro _ _; exact hnd
    · exact hinv.solvency
    · dsimp only; rw [hnst]; exact hslot
  | finalize global now prv plan h =>
    have hf := plan_finalize_sound s.task global now prv plan h
    rcases hf with ⟨hst, _, _, hnext, _, _, hrel, hcons⟩
    have hnd := hinv.non_dispute_sync (by rw [hst]; intro hc; cases hc) (by rw [hst]; intro hc; cases hc)
    have hle := hinv.locked_escrow_eq; rw [hst, isTerminal_Verified] at hle
    simp only [Bool.false_eq_true, ↓reduceIte] at hle
    have hslot := hinv.claim_slot_sync; rw [hst] at hslot
    have hsolv := hinv.solvency
    dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited] at hsolv
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext, hrel]; simp only [isTerminal_Finalized, ↓reduceIte]; omega
    · intro h; dsimp only at h; rw [hnext] at h; cases h
    · intro h; dsimp only at h; rw [hnext] at h; cases h
    · intro _ _; exact hnd
    · dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited]
      rw [hrel]; omega
    · dsimp only; rw [hnext]; exact hslot
  | challenge global icc now plan h =>
    have hc := plan_challenge_sound s.task global icc now plan h
    rcases hc with ⟨hst, _, hnext, hbl, _, hres, _, hmlo, hmhi, hbinf⟩
    have hnd := hinv.non_dispute_sync (by rw [hst]; intro hc; cases hc) (by rw [hst]; intro hc; cases hc)
    have hle := hinv.locked_escrow_eq; rw [hst, isTerminal_Verified] at hle
    have hslot := hinv.claim_slot_sync; rw [hst] at hslot
    have hsolv := hinv.solvency
    dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited] at hsolv
    have hbond_pos : 0 < plan.challenge.bond_lamports.val := by
      rw [hbl, hbinf]; exact Nat.mul_pos hinv.escrow_pos (by omega)
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext]; simpa using hle
    · intro _
      exact ⟨plan.challenge, rfl, hres, hbond_pos,
        by dsimp only; rw [hnd.2.1, hbl]; omega, by dsimp only; rw [hnd.2.2, hbl]; omega⟩
    · intro h; dsimp only at h; rw [hnext] at h; cases h
    · intro h1 _; dsimp only at h1; exact False.elim (h1 (by rw [hnext]))
    · dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited]
      omega
    · dsimp only; rw [hnext]; exact hslot
  | resolve_challenge ch global cw cia cmt prv now plan hch h =>
    have hr := plan_resolve_challenge_sound s.task ch global cw cia cmt prv now plan h
    rcases hr with ⟨hst, _, _, _, hnext, hnext_ch, herel, hbrel, hecons, hbcons⟩
    rcases hinv.disputed_sync hst with ⟨ch', hch', _, _, hlb, hdb⟩
    rw [hch] at hch'; cases hch'
    have hle := hinv.locked_escrow_eq; rw [hst, isTerminal_Disputed] at hle
    simp only [Bool.false_eq_true, ↓reduceIte] at hle
    have hslot := hinv.claim_slot_sync; rw [hst] at hslot
    have hsolv := hinv.solvency
    dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited] at hsolv
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext, herel]; simp only [isTerminal_Resolved, ↓reduceIte]; omega
    · intro h; dsimp only at h; rw [hnext] at h; cases h
    · intro _
      exact ⟨plan.next_challenge, rfl, by rw [hnext_ch],
        by dsimp only; rw [hbrel, hlb]; omega, by dsimp only; rw [hnext_ch]; exact hdb⟩
    · intro _ h2; dsimp only at h2; exact False.elim (h2 (by rw [hnext]))
    · dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited]
      rw [herel, hbrel]; omega
    · dsimp only; rw [hnext]; exact hslot
  | resolve_challenge_default ch global cmt prv now plan hch h =>
    have hr := plan_resolve_challenge_default_sound s.task ch global cmt prv now plan h
    rcases hr with ⟨hst, _, _, _, _, _, hnext, hnext_ch, herel, hbrel, _, _, _, _, hecons, hbcons⟩
    rcases hinv.disputed_sync hst with ⟨ch', hch', _, _, hlb, hdb⟩
    rw [hch] at hch'; cases hch'
    have hle := hinv.locked_escrow_eq; rw [hst, isTerminal_Disputed] at hle
    simp only [Bool.false_eq_true, ↓reduceIte] at hle
    have hslot := hinv.claim_slot_sync; rw [hst] at hslot
    have hsolv := hinv.solvency
    dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited] at hsolv
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext, herel]; simp only [isTerminal_Resolved, ↓reduceIte]; omega
    · intro h; dsimp only at h; rw [hnext] at h; cases h
    · intro _
      exact ⟨plan.next_challenge, rfl, by rw [hnext_ch],
        by dsimp only; rw [hbrel, hlb]; omega, by dsimp only; rw [hnext_ch]; exact hdb⟩
    · intro _ h2; dsimp only at h2; exact False.elim (h2 (by rw [hnext]))
    · dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited]
      rw [herel, hbrel]; omega
    · dsimp only; rw [hnext]; exact hslot
  | expire global now plan h =>
    have he := plan_expire_sound s.task global now plan h
    rcases he with ⟨hst, hnext, hesc, hdec⟩
    have hst_nd : s.task.status ≠ .Disputed ∧ s.task.status ≠ .Resolved ∧
        s.task.status.isTerminal = false := by
      rcases hst with h1 | h2 | h3 | h4
      · rw [h1]; exact ⟨(fun h => by cases h), (fun h => by cases h), rfl⟩
      · rw [h2]; exact ⟨(fun h => by cases h), (fun h => by cases h), rfl⟩
      · rw [h3]; exact ⟨(fun h => by cases h), (fun h => by cases h), rfl⟩
      · rw [h4]; exact ⟨(fun h => by cases h), (fun h => by cases h), rfl⟩
    have hnd := hinv.non_dispute_sync hst_nd.1 hst_nd.2.1
    have hle := hinv.locked_escrow_eq; rw [hst_nd.2.2] at hle
    simp only [Bool.false_eq_true, ↓reduceIte] at hle
    have hslot := hinv.claim_slot_sync
    have hsolv := hinv.solvency
    dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited] at hsolv
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext, hesc]; simp only [isTerminal_Expired, ↓reduceIte]; omega
    · intro h; dsimp only at h; rw [hnext] at h; cases h
    · intro h; dsimp only at h; rw [hnext] at h; cases h
    · intro _ _; exact hnd
    · dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited]
      rw [hesc]; omega
    · dsimp only; rw [hnext]
      cases hdb : plan.decrement_agent_claimed_count with
      | true =>
        have hcl := hdec.mp hdb
        rw [hcl] at hslot; simp [hslot]
      | false =>
        have hncl : s.task.status ≠ .Claimed := fun hc => by
          have := hdec.mpr hc; rw [hdb] at this; cases this
        rcases hst with h1 | h2 | h3 | h4
        · rw [h1] at hslot; simp [hslot]
        · exact False.elim (hncl h2)
        · rw [h3] at hslot; simp [hslot]
        · rw [h4] at hslot; simp [hslot]
  | emergency_return cia cm plan h =>
    have he := plan_emergency_return_sound s.task cia cm s.task.escrow_lamports plan h
    rcases he with ⟨_, _, hst, hnext, hesc, hdec⟩
    have hst_nd : s.task.status ≠ .Disputed ∧ s.task.status ≠ .Resolved ∧
        s.task.status.isTerminal = false := by
      rcases hst with h1 | h2
      · rw [h1]; exact ⟨(fun h => by cases h), (fun h => by cases h), rfl⟩
      · rw [h2]; exact ⟨(fun h => by cases h), (fun h => by cases h), rfl⟩
    have hnd := hinv.non_dispute_sync hst_nd.1 hst_nd.2.1
    have hle := hinv.locked_escrow_eq; rw [hst_nd.2.2] at hle
    simp only [Bool.false_eq_true, ↓reduceIte] at hle
    have hslot := hinv.claim_slot_sync
    have hsolv := hinv.solvency
    dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited] at hsolv
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · dsimp only; rw [hnext]; exact hinv.escrow_pos
    · dsimp only; rw [hnext]; exact hinv.deposited_escrow_eq
    · dsimp only; rw [hnext]; exact hinv.payout_le_escrow
    · dsimp only; rw [hnext, hesc]; simp only [isTerminal_EmergencyReturned, ↓reduceIte]; omega
    · intro h; dsimp only at h; rw [hnext] at h; cases h
    · intro h; dsimp only at h; rw [hnext] at h; cases h
    · intro _ _; exact hnd
    · dsimp only [ShillbotLedger.totalPaidOut, ShillbotLedger.totalLocked, ShillbotLedger.totalDeposited]
      rw [hesc]; omega
    · dsimp only; rw [hnext]
      cases hdb : plan.decrement_agent_claimed_count with
      | true =>
        have hcl := hdec.mp hdb
        rw [hcl] at hslot; simp [hslot]
      | false =>
        have hncl : s.task.status ≠ .Claimed := fun hc => by
          have := hdec.mpr hc; rw [hdb] at this; cases this
        rcases hst with h1 | h2
        · rw [h1] at hslot; simp [hslot]
        · exact False.elim (hncl h2)

/-- Multi-step inductive invariance across arbitrary `Relation.ReflTransGen ShillbotStep` traces. -/
theorem shillbot_reachable_invariant {s0 s : ShillbotLedger}
    (hinit : ShillbotInit s0) (hreach : Relation.ReflTransGen ShillbotStep s0 s) :
    ShillbotInvariant s := by
  induction hreach with
  | refl => exact shillbot_init_invariant hinit
  | tail _ hstep ih => exact shillbot_step_preserves_invariant ih hstep

/-- **Tier 2 Main Theorem 1 — Global Multi-Step Escrow & Bond Solvency & Claim-Slot Conservation:**
    In EVERY state `s` reachable from `plan_create_task` via ANY finite sequence of extracted
    `shillbot_core` transitions (including arbitrary reopens and arbitrary governance parameter
    changes between steps):
    1. Exact conservation: `paid_out_total + remaining_locked_escrow_and_bond = deposited_escrow + deposited_bonds`.
    2. Task escrow never changes from initial client deposit.
    3. Every terminal state holds `0` locked lamports and has paid out `100%` of deposited funds.
    4. Active agent claim-slot count is exact (`1` iff `Claimed`, `0` otherwise — zero leaks). -/
theorem global_escrow_solvency {s0 s : ShillbotLedger}
    (hinit : ShillbotInit s0) (hreach : Relation.ReflTransGen ShillbotStep s0 s) :
    s.totalPaidOut + s.totalLocked = s.totalDeposited ∧
    s.deposited_escrow = s.task.escrow_lamports.val ∧
    (s.task.status.isTerminal = true →
      s.totalLocked = 0 ∧ s.totalPaidOut = s.totalDeposited) ∧
    s.active_claim_slots = match s.task.status with | .Claimed => 1 | _ => 0 := by
  have hinv := shillbot_reachable_invariant hinit hreach
  refine ⟨hinv.solvency, hinv.deposited_escrow_eq, ?_, hinv.claim_slot_sync⟩
  intro hterm
  have hle := hinv.locked_escrow_eq
  rw [hterm] at hle
  simp only [↓reduceIte] at hle
  have hlb : s.locked_bond = 0 := by
    cases hs : s.task.status with
    | Resolved => rcases hinv.resolved_sync hs with ⟨_, _, _, h0, _⟩; exact h0
    | Finalized | Expired | EmergencyReturned =>
      exact (hinv.non_dispute_sync (by rw [hs]; intro h; cases h) (by rw [hs]; intro h; cases h)).2.1
    | Open | Claimed | Submitted | Approved | Verified | Disputed =>
      rw [hs] at hterm; cases hterm
  have htl : s.totalLocked = 0 := by
    dsimp only [ShillbotLedger.totalLocked]; omega
  exact ⟨htl, by have := hinv.solvency; omega⟩

/-- **Tier 2 Main Theorem 2 — Zero Outgoing Transitions from Terminal States:**
    No transition in `ShillbotStep` (all 15 extracted `shillbot_core` functions) can fire
    from any terminal status (`Finalized`, `Resolved`, `Expired`, `EmergencyReturned`). -/
theorem terminal_has_no_step {s : ShillbotLedger} (hterm : s.task.status.isTerminal = true) :
    ¬ ∃ s', ShillbotStep s s' := by
  rintro ⟨s', hstep⟩
  cases hstep with
  | claim agent global now bs plan h =>
    have hs := (plan_claim_sound _ _ _ _ _ _ h).2.1; rw [hs] at hterm; cases hterm
  | claim_session agent session global now bs plan h =>
    have hs := (plan_claim_session_sound _ _ _ _ _ _ _ h).2.2.2.1; rw [hs] at hterm; cases hterm
  | set_payout_to ca tv rk nt h =>
    rcases (plan_set_payout_to_sound _ _ _ _ _ h).2.2.1 with hs | hs | hs <;> (rw [hs] at hterm; cases hterm)
  | submit agent global cl ca am now plan h =>
    have hs := (plan_submit_sound _ _ _ _ _ _ _ _ h).2.2.1; rw [hs] at hterm; cases hterm
  | submit_session agent session global cl ca am now plan h =>
    have hsub := (plan_submit_session_sound _ _ _ _ _ _ _ _ _ h).2.2
    have hs := (plan_submit_sound _ _ _ _ _ _ _ _ hsub).2.2.1; rw [hs] at hterm; cases hterm
  | approve cc nt h =>
    have hs := (plan_approve_sound _ _ _ h).1; rw [hs] at hterm; cases hterm
  | verify_oracle global sc hnz oas oia now plan h =>
    rcases (plan_verify_oracle_sound _ _ _ _ _ _ _ _ h).2.1 with hs | hs <;> (rw [hs] at hterm; cases hterm)
  | verify_attested global sc hnz aoa aia now plan h =>
    rcases (plan_verify_attested_sound _ _ _ _ _ _ _ _ h).2.1 with hs | hs <;> (rw [hs] at hterm; cases hterm)
  | atomic_m2_verify agent global cl sc hnz aoa aia now plan h =>
    have hs := (plan_atomic_m2_verify_sound _ _ _ _ _ _ _ _ _ _ h).2.1; rw [hs] at hterm; cases hterm
  | finalize global now prv plan h =>
    have hs := (plan_finalize_sound _ _ _ _ _ h).1; rw [hs] at hterm; cases hterm
  | challenge global icc now plan h =>
    have hs := (plan_challenge_sound _ _ _ _ _ h).1; rw [hs] at hterm; cases hterm
  | resolve_challenge ch global cw cia cmt prv now plan _ h =>
    have hs := (plan_resolve_challenge_sound _ _ _ _ _ _ _ _ _ h).1; rw [hs] at hterm; cases hterm
  | resolve_challenge_default ch global cmt prv now plan _ h =>
    have hs := (plan_resolve_challenge_default_sound _ _ _ _ _ _ _ h).1; rw [hs] at hterm; cases hterm
  | expire global now plan h =>
    rcases (plan_expire_sound _ _ _ _ h).1 with hs | hs | hs | hs <;> (rw [hs] at hterm; cases hterm)
  | emergency_return cia cm plan h =>
    rcases (plan_emergency_return_sound _ _ _ _ _ h).2.2.1 with hs | hs <;> (rw [hs] at hterm; cases hterm)

/-- Terminal states are absorbing under arbitrary multi-step sequences. -/
theorem terminal_is_absorbing {s s' : ShillbotLedger}
    (hterm : s.task.status.isTerminal = true)
    (hreach : Relation.ReflTransGen ShillbotStep s s') :
    s' = s := by
  cases hreach using Relation.ReflTransGen.head_induction_on with
  | refl => rfl
  | head hstep _ => exact False.elim (terminal_has_no_step hterm ⟨_, hstep⟩)

/-- **Tier 2 Main Theorem 3 — Double-Payout Impossibility:**
    Once a reachable task enters ANY terminal state `s1`, every further reachable state `s2` is
    identical to `s1` (zero additional payouts), AND every single money-moving exit function
    (`plan_finalize`, `plan_resolve_challenge`, `plan_resolve_challenge_default`, `plan_expire`,
    `plan_emergency_return`) is mechanically guaranteed to reject `s1.task`. -/
theorem no_double_payout {s0 s1 s2 : ShillbotLedger}
    (hinit : ShillbotInit s0)
    (hreach1 : Relation.ReflTransGen ShillbotStep s0 s1)
    (hterm : s1.task.status.isTerminal = true)
    (hreach2 : Relation.ReflTransGen ShillbotStep s1 s2) :
    s2 = s1 ∧
    s2.totalPaidOut = s2.totalDeposited ∧
    s2.totalLocked = 0 ∧
    (∀ g now prv p, plan_finalize s1.task g now prv ≠ ok (.Ok p)) ∧
    (∀ ch g cw cia cmt prv now p, plan_resolve_challenge s1.task ch g cw cia cmt prv now ≠ ok (.Ok p)) ∧
    (∀ ch g cmt prv now p, plan_resolve_challenge_default s1.task ch g cmt prv now ≠ ok (.Ok p)) ∧
    (∀ g now p, plan_expire s1.task g now ≠ ok (.Ok p)) ∧
    (∀ cia cm l p, plan_emergency_return s1.task cia cm l ≠ ok (.Ok p)) := by
  have heq := terminal_is_absorbing hterm hreach2
  subst heq
  have hsolv := global_escrow_solvency hinit hreach1
  have hfin := hsolv.2.2.1 hterm
  refine ⟨rfl, hfin.2, hfin.1, ?_, ?_, ?_, ?_, ?_⟩
  · intro g now prv p h; have hs := (plan_finalize_sound _ _ _ _ _ h).1; rw [hs] at hterm; cases hterm
  · intro ch g cw cia cmt prv now p h; have hs := (plan_resolve_challenge_sound _ _ _ _ _ _ _ _ _ h).1; rw [hs] at hterm; cases hterm
  · intro ch g cmt prv now p h; have hs := (plan_resolve_challenge_default_sound _ _ _ _ _ _ _ h).1; rw [hs] at hterm; cases hterm
  · intro g now p h; rcases (plan_expire_sound _ _ _ _ h).1 with hs | hs | hs | hs <;> (rw [hs] at hterm; cases hterm)
  · intro cia cm l p h; rcases (plan_emergency_return_sound _ _ _ _ _ h).2.2.1 with hs | hs <;> (rw [hs] at hterm; cases hterm)

/-! ### Multi-Task Concurrent Protocol-Wide Solvency -/

/-- Protocol-wide transition on an arbitrary concurrent list of tasks: either spawn a new task
    via `ShillbotInit`, or advance any existing task via `ShillbotStep`. -/
inductive ProtocolStep : List ShillbotLedger → List ShillbotLedger → Prop
  | spawn (xs : List ShillbotLedger) (s : ShillbotLedger) (h : ShillbotInit s) :
      ProtocolStep xs (s :: xs)
  | advance (pre post : List ShillbotLedger) (s s' : ShillbotLedger) (h : ShillbotStep s s') :
      ProtocolStep (pre ++ s :: post) (pre ++ s' :: post)

/-- Protocol-wide aggregate accounting across all concurrent tasks. -/
def protocolTotalPaidOut (xs : List ShillbotLedger) : ℕ :=
  (xs.map ShillbotLedger.totalPaidOut).sum

def protocolTotalLocked (xs : List ShillbotLedger) : ℕ :=
  (xs.map ShillbotLedger.totalLocked).sum

def protocolTotalDeposited (xs : List ShillbotLedger) : ℕ :=
  (xs.map ShillbotLedger.totalDeposited).sum

/-- **Tier 2 Main Theorem 4 — Multi-Task Protocol-Wide Solvency:**
    Across ANY interleaved sequence of task creations and lifecycle transitions on arbitrarily
    many concurrent tasks, global protocol-wide `paid_out + locked = deposited` holds exactly. -/
theorem protocol_global_solvency {xs : List ShillbotLedger}
    (hreach : Relation.ReflTransGen ProtocolStep [] xs) :
    (∀ s ∈ xs, ShillbotInvariant s) ∧
    protocolTotalPaidOut xs + protocolTotalLocked xs = protocolTotalDeposited xs := by
  have hall : ∀ s ∈ xs, ShillbotInvariant s := by
    induction hreach with
    | refl => intro s hs; cases hs
    | tail _ hstep ih =>
      cases hstep with
      | spawn ys s hinit =>
        intro x hx
        rcases List.mem_cons.mp hx with rfl | hmem
        · exact shillbot_init_invariant hinit
        · exact ih x hmem
      | advance pre post s s' hst =>
        intro x hx
        rw [List.mem_append, List.mem_cons] at hx
        rcases hx with hpre | rfl | hpost
        · exact ih x (List.mem_append.mpr (Or.inl hpre))
        · exact shillbot_step_preserves_invariant
            (ih s (List.mem_append.mpr (Or.inr (List.mem_cons_self ..)))) hst
        · exact ih x (List.mem_append.mpr (Or.inr (List.mem_cons_of_mem _ hpost)))
  refine ⟨hall, ?_⟩
  clear hreach
  induction xs with
  | nil => rfl
  | cons s tl ih =>
    have hs := (hall s (List.mem_cons_self ..)).solvency
    have htl := ih (fun x hx => hall x (List.mem_cons_of_mem _ hx))
    simp only [protocolTotalPaidOut, protocolTotalLocked, protocolTotalDeposited,
      List.map_cons, List.sum_cons] at htl ⊢
    omega

/-! ### No-Stuck-Funds (Liveness / Progress) Theorems -/

/-- Permissionless terminating exit step at `(global, now)`: restricts strictly to exits
    requiring ZERO authority signature (`plan_expire`, `plan_finalize`, `plan_resolve_challenge_default`). -/
inductive PermissionlessExitStep (global : CoreGlobalParams) (now : Std.I64) :
    ShillbotLedger → ShillbotLedger → Prop
  | expire (s : ShillbotLedger) (plan : ExpirePlan)
      (h : plan_expire s.task global now = ok (.Ok plan)) :
      PermissionlessExitStep global now s { s with
        task := plan.next_task,
        paid_to_client := s.paid_to_client + plan.escrow_to_client.val,
        locked_escrow := s.locked_escrow - plan.escrow_to_client.val,
        active_claim_slots :=
          if plan.decrement_agent_claimed_count then s.active_claim_slots - 1
          else s.active_claim_slots }
  | finalize (s : ShillbotLedger) (plan : FinalizePlan)
      (h : plan_finalize s.task global now true = ok (.Ok plan)) :
      PermissionlessExitStep global now s { s with
        task := plan.next_task,
        paid_to_agent := s.paid_to_agent + plan.to_agent.val,
        paid_to_treasury := s.paid_to_treasury + plan.to_treasury.val,
        paid_to_client := s.paid_to_client + plan.to_client.val,
        locked_escrow := s.locked_escrow - plan.escrow_released.val }
  | resolve_challenge_default (s : ShillbotLedger) (ch : CoreChallengeState)
      (plan : ResolveChallengePlan)
      (hch : s.challenge = some ch)
      (h : plan_resolve_challenge_default s.task ch global true true now = ok (.Ok plan)) :
      PermissionlessExitStep global now s { s with
        task := plan.next_task,
        challenge := some plan.next_challenge,
        paid_to_agent := s.paid_to_agent + plan.escrow_to_agent.val + plan.bond_to_agent.val,
        paid_to_treasury := s.paid_to_treasury + plan.escrow_to_treasury.val + plan.bond_to_treasury.val,
        paid_to_client := s.paid_to_client + plan.escrow_to_client.val,
        paid_to_challenger := s.paid_to_challenger + plan.bond_to_challenger.val,
        locked_escrow := s.locked_escrow - plan.escrow_released.val,
        locked_bond := s.locked_bond - plan.bond_released.val }

/-- Every `PermissionlessExitStep` is a valid `ShillbotStep`. -/
theorem permissionless_exit_to_step {global : CoreGlobalParams} {now : Std.I64}
    {s s' : ShillbotLedger} (h : PermissionlessExitStep global now s s') :
    ShillbotStep s s' := by
  cases h with
  | expire plan h => exact ShillbotStep.expire s global now plan h
  | finalize plan h => exact ShillbotStep.finalize s global now true plan h
  | resolve_challenge_default ch plan hch h =>
    exact ShillbotStep.resolve_challenge_default s ch global true true now plan hch h

/-- Predicate stating that timestamp `now` has strictly passed all relevant deadlines and windows
    for task ledger `s` under parameters `global` (without `I64` overflow in deadline arithmetic). -/
def PastAllDeadlines (s : ShillbotLedger) (global : CoreGlobalParams) (now : Std.I64) : Prop :=
  s.task.deadline.val < now.val ∧
  I64.min ≤ s.task.submitted_at.val +
    effectiveI64OverrideVal s.task.verification_timeout_override global.verification_timeout_seconds ∧
  s.task.submitted_at.val +
    effectiveI64OverrideVal s.task.verification_timeout_override global.verification_timeout_seconds < now.val ∧
  s.task.challenge_deadline.val < now.val ∧
  (∀ ch, s.challenge = some ch →
    I64.min ≤ ch.created_at.val + global.dispute_resolution_window_seconds.val ∧
    ch.created_at.val + global.dispute_resolution_window_seconds.val < now.val)

/-- **Tier 2 Main Theorem 5 — Pause-Safe Permissionless No-Stuck-Funds (Liveness / Progress):**
    For EVERY valid non-terminal reachable state `s` (`Open`, `Claimed`, `Submitted`, `Approved`,
    `Verified`, `Disputed`), for ANY `global` (whether `global.paused = false` OR `global.paused = true`!,
    thanks to `ISA-CHAIN-1` pause-invariant `plan_finalize`) with an enabled dispute resolution
    window (`> 0`) and `now` elapsed past all deadlines/windows, there is a guaranteed
    **single-step permissionless exit** (`plan_expire`, `plan_finalize`, or
    `plan_resolve_challenge_default`) reaching a terminal state `s'` that drains **100%** of
    remaining locked escrow and bond (`totalLocked = 0` and `totalPaidOut = totalDeposited`). -/
theorem no_stuck_funds_permissionless {s0 s : ShillbotLedger}
    (hinit : ShillbotInit s0)
    (hreach : Relation.ReflTransGen ShillbotStep s0 s)
    (hnonterm : s.task.status.isTerminal = false)
    (global : CoreGlobalParams)
    (hdw : 0 < global.dispute_resolution_window_seconds.val)
    (now : Std.I64)
    (hpast : PastAllDeadlines s global now) :
    ∃ s', PermissionlessExitStep global now s s' ∧
      s'.task.status.isTerminal = true ∧
      s'.totalLocked = 0 ∧
      s'.totalPaidOut = s'.totalDeposited := by
  have hinv := shillbot_reachable_invariant hinit hreach
  have hnow_le_max : now.val ≤ I64.max := (i64_val_bounds now).2
  rcases hpast with ⟨hdl, hvt_min, hvt_lt, hcdl, hch_dl⟩
  have finish : ∀ s', PermissionlessExitStep global now s s' →
      s'.task.status.isTerminal = true →
      ∃ t, PermissionlessExitStep global now s t ∧
        t.task.status.isTerminal = true ∧
        t.totalLocked = 0 ∧
        t.totalPaidOut = t.totalDeposited := by
    intro s' hpe ht'
    have hreach' := Relation.ReflTransGen.tail hreach (permissionless_exit_to_step hpe)
    have hsolv' := (global_escrow_solvency hinit hreach').2.2.1 ht'
    exact ⟨s', hpe, ht', hsolv'.1, hsolv'.2⟩
  cases hs : s.task.status with
  | Open =>
    rcases plan_expire_complete_open_claimed s.task global now (Or.inl hs) hdl with
      ⟨plan, hplan, hst', _⟩
    exact finish _ (PermissionlessExitStep.expire s plan hplan) (by dsimp only; rw [hst']; rfl)
  | Claimed =>
    rcases plan_expire_complete_open_claimed s.task global now (Or.inr hs) hdl with
      ⟨plan, hplan, hst', _⟩
    exact finish _ (PermissionlessExitStep.expire s plan hplan) (by dsimp only; rw [hst']; rfl)
  | Submitted =>
    rcases plan_expire_complete_submitted_approved s.task global now (Or.inl hs)
      hvt_min (by omega) hvt_lt with ⟨plan, hplan, hst', _⟩
    exact finish _ (PermissionlessExitStep.expire s plan hplan) (by dsimp only; rw [hst']; rfl)
  | Approved =>
    rcases plan_expire_complete_submitted_approved s.task global now (Or.inr hs)
      hvt_min (by omega) hvt_lt with ⟨plan, hplan, hst', _⟩
    exact finish _ (PermissionlessExitStep.expire s plan hplan) (by dsimp only; rw [hst']; rfl)
  | Verified =>
    rcases plan_finalize_complete s.task global now hs hcdl hinv.payout_le_escrow with
      ⟨plan, hplan, hst', _⟩
    exact finish _ (PermissionlessExitStep.finalize s plan hplan) (by dsimp only; rw [hst']; rfl)
  | Disputed =>
    rcases hinv.disputed_sync hs with ⟨ch, hch, hunres, _, _, _⟩
    rcases hch_dl ch hch with ⟨hch_min, hch_lt⟩
    rcases plan_resolve_challenge_default_complete s.task ch global now hs hunres hdw
      hch_min (by omega) hch_lt hinv.payout_le_escrow with ⟨plan, hplan, hst', _, _, _⟩
    exact finish _ (PermissionlessExitStep.resolve_challenge_default s ch plan hch hplan)
      (by dsimp only; rw [hst']; rfl)
  | Finalized | Resolved | Expired | EmergencyReturned =>
    rw [hs] at hnonterm; cases hnonterm

/-- **Tier 2 Main Theorem 6 — Existential Future-Timestamp Pause-Safe No-Stuck-Funds:**
    Under standard `I64` headroom (all stored timestamps and configured windows strictly below
    `2^61`, valid for >70 billion years of Unix time), for EVERY reachable non-terminal state `s`
    and ANY `global` (paused OR unpaused!) with `dispute_resolution_window_seconds > 0`, THERE
    EXISTS a concrete `Std.I64` timestamp `now` and terminal state `s'` reachable via a single
    permissionless exit that drains 100% of remaining escrow + bond. -/
theorem no_stuck_funds_exists_future_time {s0 s : ShillbotLedger}
    (hinit : ShillbotInit s0)
    (hreach : Relation.ReflTransGen ShillbotStep s0 s)
    (hnonterm : s.task.status.isTerminal = false)
    (global : CoreGlobalParams)
    (hdw : 0 < global.dispute_resolution_window_seconds.val)
    (hbound_dl : s.task.deadline.val ≤ 2 ^ 61)
    (hbound_sub : 0 ≤ s.task.submitted_at.val ∧ s.task.submitted_at.val ≤ 2 ^ 61)
    (hbound_cdl : s.task.challenge_deadline.val ≤ 2 ^ 61)
    (hbound_vt : 0 ≤ global.verification_timeout_seconds.val ∧
      global.verification_timeout_seconds.val ≤ 2 ^ 61)
    (hbound_dw : global.dispute_resolution_window_seconds.val ≤ 2 ^ 61)
    (hbound_ch : ∀ ch, s.challenge = some ch → 0 ≤ ch.created_at.val ∧ ch.created_at.val ≤ 2 ^ 61) :
    ∃ (now : Std.I64) (s' : ShillbotLedger),
      PermissionlessExitStep global now s s' ∧
      s'.task.status.isTerminal = true ∧
      s'.totalLocked = 0 ∧
      s'.totalPaidOut = s'.totalDeposited := by
  let now : Std.I64 := 4611686018427387905#i64 -- 2^62 + 1 < 2^63 - 1 = I64.max
  have hnow_val : now.val = 2 ^ 62 + 1 := by decide
  have hmin_i64 : I64.min = -(2 ^ 63 : ℤ) := i64_min_val
  have heff_vt_bounds : 0 ≤ effectiveI64OverrideVal s.task.verification_timeout_override
      global.verification_timeout_seconds ∧
      effectiveI64OverrideVal s.task.verification_timeout_override
      global.verification_timeout_seconds ≤ 2 ^ 61 := by
    unfold effectiveI64OverrideVal
    split_ifs with hpos
    · have hb := s.task.verification_timeout_override.hBounds
      simp only [UScalarTy.numBits] at hb
      omega
    · exact hbound_vt
  have hpast : PastAllDeadlines s global now := by
    refine ⟨by omega, by omega, by omega, by omega, ?_⟩
    intro ch hch
    have hcb := hbound_ch ch hch
    exact ⟨by omega, by omega⟩
  rcases no_stuck_funds_permissionless hinit hreach hnonterm global hdw now hpast with
    ⟨s', hpe, ht, hl, hp⟩
  exact ⟨now, s', hpe, ht, hl, hp⟩

/-- **Tier 2 Main Theorem 7 — Pause-Safe No-Stuck-Funds Even When Dispute Default Window Is Disabled (`≤ 0`):**
    `validate_update_params` allows `dispute_resolution_window_seconds = 0`, which disables
    `plan_resolve_challenge_default`. Even in that configuration — and regardless of `global.paused`! —
    EVERY reachable non-terminal state `s` STILL has a guaranteed single-step terminating exit
    (`ShillbotStep s s'`) draining 100% of remaining escrow and bond (permissionless for
    `Open`/`Claimed`/`Submitted`/`Approved`/`Verified`, and authority `plan_resolve_challenge` for
    `Disputed`). -/
theorem no_stuck_funds_dispute_window_disabled {s0 s : ShillbotLedger}
    (hinit : ShillbotInit s0)
    (hreach : Relation.ReflTransGen ShillbotStep s0 s)
    (hnonterm : s.task.status.isTerminal = false)
    (global : CoreGlobalParams)
    (hdw_off : global.dispute_resolution_window_seconds.val ≤ 0)
    (now : Std.I64)
    (hdl : s.task.deadline.val < now.val)
    (hvt_min : I64.min ≤ s.task.submitted_at.val +
      effectiveI64OverrideVal s.task.verification_timeout_override global.verification_timeout_seconds)
    (hvt_lt : s.task.submitted_at.val +
      effectiveI64OverrideVal s.task.verification_timeout_override global.verification_timeout_seconds < now.val)
    (hcdl : s.task.challenge_deadline.val < now.val) :
    ∃ s', ShillbotStep s s' ∧
      s'.task.status.isTerminal = true ∧
      s'.totalLocked = 0 ∧
      s'.totalPaidOut = s'.totalDeposited := by
  have hinv := shillbot_reachable_invariant hinit hreach
  have hnow_le_max : now.val ≤ I64.max := (i64_val_bounds now).2
  have finish : ∀ s', ShillbotStep s s' → s'.task.status.isTerminal = true →
      ∃ t, ShillbotStep s t ∧ t.task.status.isTerminal = true ∧
        t.totalLocked = 0 ∧ t.totalPaidOut = t.totalDeposited := by
    intro s' hst ht'
    have hsolv' := (global_escrow_solvency hinit (Relation.ReflTransGen.tail hreach hst)).2.2.1 ht'
    exact ⟨s', hst, ht', hsolv'.1, hsolv'.2⟩
  cases hs : s.task.status with
  | Open =>
    rcases plan_expire_complete_open_claimed s.task global now (Or.inl hs) hdl with ⟨p, hp, hst', _⟩
    exact finish _ (ShillbotStep.expire s global now p hp) (by dsimp only; rw [hst']; rfl)
  | Claimed =>
    rcases plan_expire_complete_open_claimed s.task global now (Or.inr hs) hdl with ⟨p, hp, hst', _⟩
    exact finish _ (ShillbotStep.expire s global now p hp) (by dsimp only; rw [hst']; rfl)
  | Submitted =>
    rcases plan_expire_complete_submitted_approved s.task global now (Or.inl hs) hvt_min (by omega) hvt_lt with
      ⟨p, hp, hst', _⟩
    exact finish _ (ShillbotStep.expire s global now p hp) (by dsimp only; rw [hst']; rfl)
  | Approved =>
    rcases plan_expire_complete_submitted_approved s.task global now (Or.inr hs) hvt_min (by omega) hvt_lt with
      ⟨p, hp, hst', _⟩
    exact finish _ (ShillbotStep.expire s global now p hp) (by dsimp only; rw [hst']; rfl)
  | Verified =>
    rcases plan_finalize_complete s.task global now hs hcdl hinv.payout_le_escrow with
      ⟨p, hp, hst', _⟩
    exact finish _ (ShillbotStep.finalize s global now true p hp) (by dsimp only; rw [hst']; rfl)
  | Disputed =>
    rcases hinv.disputed_sync hs with ⟨ch, hch, hunres, _, _, _⟩
    rcases plan_resolve_challenge_complete_challenger_wins s.task ch global now hs hunres
      (Or.inl hdw_off) with ⟨p, hp, hst', _, _, _⟩
    exact finish _ (ShillbotStep.resolve_challenge s ch global true true true true now p hch hp)
      (by dsimp only; rw [hst']; rfl)
  | Finalized | Resolved | Expired | EmergencyReturned =>
    rw [hs] at hnonterm; cases hnonterm

/-- **Tier 2 Main Theorem 8 — Complete Pause-Safe Exit Coverage (`ISA-CHAIN-1`):**
    Even while `global.paused = true`, **100% of ALL non-terminal reachable states**
    (`Open`, `Claimed`, `Submitted`, `Approved`, `Verified`, AND `Disputed`) have a guaranteed
    single-step terminating exit draining 100% of remaining locked escrow and challenge bond
    (with zero pause-stuck funds anywhere in the state machine!). -/
theorem paused_all_non_terminal_can_exit {s0 s : ShillbotLedger}
    (hinit : ShillbotInit s0)
    (hreach : Relation.ReflTransGen ShillbotStep s0 s)
    (hnonterm : s.task.status.isTerminal = false)
    (global : CoreGlobalParams)
    (_hpaused : global.paused = true)
    (now : Std.I64)
    (hpast : PastAllDeadlines s global now) :
    ∃ s', ShillbotStep s s' ∧
      s'.task.status.isTerminal = true ∧
      s'.totalLocked = 0 ∧
      s'.totalPaidOut = s'.totalDeposited := by
  by_cases hdw : 0 < global.dispute_resolution_window_seconds.val
  · rcases no_stuck_funds_permissionless hinit hreach hnonterm global hdw now hpast with
      ⟨s', hpe, ht, hl, hp⟩
    exact ⟨s', permissionless_exit_to_step hpe, ht, hl, hp⟩
  · rcases hpast with ⟨hdl, hvt_min, hvt_lt, hcdl, _⟩
    exact no_stuck_funds_dispute_window_disabled hinit hreach hnonterm global (by omega) now
      hdl hvt_min hvt_lt hcdl

/-! ### End-to-End Realistic-Clock Inductive Timestamp Boundedness & No-Stuck-Funds -/

/-- All stored task and challenge timestamps lie inside `[0, 2^61]` (covers >70 billion years of
    Unix timestamps, well below `I64.max = 2^63 - 1`). -/
structure TimestampsBounded (s : ShillbotLedger) : Prop where
  deadline_bound : s.task.deadline.val ≤ 2 ^ 61
  submitted_bound : 0 ≤ s.task.submitted_at.val ∧ s.task.submitted_at.val ≤ 2 ^ 61
  challenge_deadline_bound : s.task.challenge_deadline.val ≤ 2 ^ 61
  challenge_created_bound : ∀ ch, s.challenge = some ch →
    0 ≤ ch.created_at.val ∧ ch.created_at.val ≤ 2 ^ 61

/-- Helper: timestamp preservation and bounds through `commit_verify_plan`. -/
private theorem commit_verify_plan_timestamps
    (task : CoreTaskState) (global : CoreGlobalParams) (score : Std.U64) (now : Std.I64)
    (plan : VerifyPlan)
    (h : commit_verify_plan task global score now = ok (.Ok plan))
    (hnow : 0 ≤ now.val ∧ now.val ≤ 2 ^ 60)
    (hcw : global.challenge_window_seconds.val ≤ 2 ^ 59) :
    plan.next_task.deadline = task.deadline ∧
    (plan.next_task.submitted_at = task.submitted_at ∨ plan.next_task.submitted_at = 0#i64) ∧
    plan.next_task.challenge_deadline.val ≤ 2 ^ 61 := by
  unfold commit_verify_plan at h
  rcases bind_eq_ok_inv h with ⟨reop, _, h⟩
  cases reop with
  | true =>
    simp only [↓reduceIte] at h
    rcases reopen_task_state_spec task with ⟨rts, hrts, _, _, _, hdl, _, _, _, _, _, _, _, _, hsub0, _, hcdl0, _, _⟩
    simp only [hrts, bind_ok, ok_inj_iff] at h
    cases h
    refine ⟨hdl, Or.inr hsub0, ?_⟩
    rw [hcdl0]; decide
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte] at h
    rcases try_bind_eq_ok_inv h with ⟨_, _, h⟩
    rcases effective_i64_override_spec task.challenge_window_override global.challenge_window_seconds
      with ⟨cw, hcw_eq, hcw_val⟩
    simp only [hcw_eq, bind_ok] at h
    rcases try_ok_or_eq_ok_inv h with ⟨cdl, hcdl, h⟩
    simp only [lift, ok_inj_iff] at hcdl h
    cases h
    have hcdl' := (i64_checked_add_some_iff _ _ _).mp hcdl
    have hcw_le : cw.val ≤ 2 ^ 59 := by
      rw [hcw_val]; unfold effectiveI64OverrideVal
      split_ifs with hpos
      · have hb := task.challenge_window_override.hBounds
        simp only [UScalarTy.numBits] at hb
        omega
      · exact hcw
    exact ⟨rfl, Or.inl rfl, by dsimp only; omega⟩

/-- Helper: timestamp bounds through `plan_atomic_m2_verify`. -/
private theorem plan_atomic_m2_verify_timestamps
    (task : CoreTaskState) (agent : CoreAgentState) (global : CoreGlobalParams)
    (clen score : Std.U64) (hnz aoa aia : Bool) (now : Std.I64) (plan : AtomicM2VerifyPlan)
    (h : plan_atomic_m2_verify task agent global clen score hnz aoa aia now = ok (.Ok plan))
    (hnow : 0 ≤ now.val ∧ now.val ≤ 2 ^ 60)
    (hcw : global.challenge_window_seconds.val ≤ 2 ^ 59) :
    plan.next_task.deadline = task.deadline ∧
    0 ≤ plan.next_task.submitted_at.val ∧ plan.next_task.submitted_at.val ≤ 2 ^ 61 ∧
    plan.next_task.challenge_deadline.val ≤ 2 ^ 61 := by
  unfold plan_atomic_m2_verify at h
  rcases bind_eq_ok_inv h with ⟨bmode, _, h⟩
  cases bmode with
  | Standalone | AtomicSubmitM1 => simp at h
  | AtomicVerifiedM2 =>
    cases hsm : (score != MAX_SCORE) with
    | true => simp [hsm] at h
    | false =>
      simp only [hsm, Bool.false_eq_true, ↓reduceIte] at h
      rcases try_bind_eq_ok_inv h with ⟨cplan, hcplan, h⟩
      rcases try_bind_eq_ok_inv h with ⟨splan, hsplan, h⟩
      rcases try_bind_eq_ok_inv h with ⟨vplan, hvplan, h⟩
      simp only [ok_inj_iff] at h
      cases h
      have hcs := plan_claim_sound task agent global now true cplan hcplan
      have hss := plan_submit_sound cplan.next_task cplan.next_agent global clen true true now splan hsplan
      have hvs := plan_verify_attested_sound splan.next_task global score hnz aoa aia now vplan hvplan
      have hvt := commit_verify_plan_timestamps splan.next_task global score now vplan
        hvs.2.2.2.2.2.2.2.2 hnow hcw
      have hdl_s : splan.next_task.deadline = task.deadline := by
        rw [hss.2.2.2.2.2.2.2.1, hcs.2.2.2.2.2.1]
      have hsub_s : splan.next_task.submitted_at = now := by
        rw [hss.2.2.2.2.2.2.2.1]
      refine ⟨by dsimp only; rw [hvt.1, hdl_s], ?_, ?_, hvt.2.2⟩
      · rcases hvt.2.1 with heq | h0
        · dsimp only; rw [heq, hsub_s]; omega
        · dsimp only; rw [h0]; decide
      · rcases hvt.2.1 with heq | h0
        · dsimp only; rw [heq, hsub_s]; omega
        · dsimp only; rw [h0]; decide

/-- Realistic-clock initial state: created via `plan_create_task` at `0 ≤ now ≤ 2^60`. -/
def RealisticInit (s : ShillbotLedger) : Prop :=
  ∃ (global : CoreGlobalParams) (client_rate : CoreClientRateState)
    (platform : Std.U8) (content_hash_is_nonzero : Bool)
    (deadline submit_margin claim_buffer : Std.I64) (escrow_lamports : Std.U64)
    (attestation_delay_override challenge_window_override verification_timeout_override : Std.U32)
    (requires_approval : Bool) (verification_kind : Std.U8) (now : Std.I64)
    (plan : CreateTaskPlan),
    0 ≤ now.val ∧ now.val ≤ 2 ^ 60 ∧
    plan_create_task global client_rate platform content_hash_is_nonzero deadline
      submit_margin claim_buffer escrow_lamports attestation_delay_override
      challenge_window_override verification_timeout_override requires_approval
      verification_kind now = ok (.Ok plan) ∧
    s = {
      task := plan.task,
      challenge := none,
      deposited_escrow := plan.escrow_inflow.val,
      deposited_bonds := 0,
      paid_to_agent := 0,
      paid_to_treasury := 0,
      paid_to_client := 0,
      paid_to_challenger := 0,
      locked_escrow := plan.escrow_inflow.val,
      locked_bond := 0,
      active_claim_slots := 0
    }

/-- Realistic-clock step relation: identical to `ShillbotStep`, except timestamp-writing steps
    execute at realistic Unix timestamps `0 ≤ now ≤ 2^60` with `challenge_window_seconds ≤ 2^59`. -/
inductive RealisticStep : ShillbotLedger → ShillbotLedger → Prop
  | claim (s : ShillbotLedger) (agent : CoreAgentState) (global : CoreGlobalParams)
      (now : Std.I64) (bs : Bool) (plan : ClaimPlan)
      (h : plan_claim s.task agent global now bs = ok (.Ok plan)) :
      RealisticStep s { s with task := plan.next_task, active_claim_slots := s.active_claim_slots + 1 }
  | claim_session (s : ShillbotLedger) (agent : CoreAgentState) (session : CoreSessionState)
      (global : CoreGlobalParams) (now : Std.I64) (bs : Bool) (plan : ClaimPlan)
      (h : plan_claim_session s.task agent session global now bs = ok (.Ok plan)) :
      RealisticStep s { s with task := plan.next_task, active_claim_slots := s.active_claim_slots + 1 }
  | set_payout_to (s : ShillbotLedger) (ca tv : Bool) (rk : Std.U8) (nt : CoreTaskState)
      (h : plan_set_payout_to s.task ca tv rk = ok (.Ok nt)) :
      RealisticStep s { s with task := nt }
  | submit (s : ShillbotLedger) (agent : CoreAgentState) (global : CoreGlobalParams)
      (clen : Std.U64) (ca am : Bool) (now : Std.I64) (plan : SubmitPlan)
      (hnow : 0 ≤ now.val ∧ now.val ≤ 2 ^ 60)
      (h : plan_submit s.task agent global clen ca am now = ok (.Ok plan)) :
      RealisticStep s { s with task := plan.next_task, active_claim_slots := s.active_claim_slots - 1 }
  | submit_session (s : ShillbotLedger) (agent : CoreAgentState) (session : CoreSessionState)
      (global : CoreGlobalParams) (clen : Std.U64) (ca am : Bool) (now : Std.I64) (plan : SubmitPlan)
      (hnow : 0 ≤ now.val ∧ now.val ≤ 2 ^ 60)
      (h : plan_submit_session s.task agent session global clen ca am now = ok (.Ok plan)) :
      RealisticStep s { s with task := plan.next_task, active_claim_slots := s.active_claim_slots - 1 }
  | approve (s : ShillbotLedger) (cc : Bool) (nt : CoreTaskState)
      (h : plan_approve s.task cc = ok (.Ok nt)) :
      RealisticStep s { s with task := nt }
  | verify_oracle (s : ShillbotLedger) (global : CoreGlobalParams) (sc : Std.U64)
      (hnz oas oia : Bool) (now : Std.I64) (plan : VerifyPlan)
      (hnow : 0 ≤ now.val ∧ now.val ≤ 2 ^ 60)
      (hcw : global.challenge_window_seconds.val ≤ 2 ^ 59)
      (h : plan_verify_oracle s.task global sc hnz oas oia now = ok (.Ok plan)) :
      RealisticStep s { s with task := plan.next_task }
  | verify_attested (s : ShillbotLedger) (global : CoreGlobalParams) (sc : Std.U64)
      (hnz aoa aia : Bool) (now : Std.I64) (plan : VerifyPlan)
      (hnow : 0 ≤ now.val ∧ now.val ≤ 2 ^ 60)
      (hcw : global.challenge_window_seconds.val ≤ 2 ^ 59)
      (h : plan_verify_attested s.task global sc hnz aoa aia now = ok (.Ok plan)) :
      RealisticStep s { s with task := plan.next_task }
  | atomic_m2_verify (s : ShillbotLedger) (agent : CoreAgentState) (global : CoreGlobalParams)
      (clen sc : Std.U64) (hnz aoa aia : Bool) (now : Std.I64) (plan : AtomicM2VerifyPlan)
      (hnow : 0 ≤ now.val ∧ now.val ≤ 2 ^ 60)
      (hcw : global.challenge_window_seconds.val ≤ 2 ^ 59)
      (h : plan_atomic_m2_verify s.task agent global clen sc hnz aoa aia now = ok (.Ok plan)) :
      RealisticStep s { s with task := plan.next_task }
  | finalize (s : ShillbotLedger) (global : CoreGlobalParams) (now : Std.I64) (prv : Bool)
      (plan : FinalizePlan)
      (h : plan_finalize s.task global now prv = ok (.Ok plan)) :
      RealisticStep s { s with
        task := plan.next_task,
        paid_to_agent := s.paid_to_agent + plan.to_agent.val,
        paid_to_treasury := s.paid_to_treasury + plan.to_treasury.val,
        paid_to_client := s.paid_to_client + plan.to_client.val,
        locked_escrow := s.locked_escrow - plan.escrow_released.val }
  | challenge (s : ShillbotLedger) (global : CoreGlobalParams) (icc : Bool) (now : Std.I64)
      (plan : ChallengePlan)
      (hnow : 0 ≤ now.val ∧ now.val ≤ 2 ^ 60)
      (h : plan_challenge s.task global icc now = ok (.Ok plan)) :
      RealisticStep s { s with
        task := plan.next_task,
        challenge := some plan.challenge,
        deposited_bonds := s.deposited_bonds + plan.bond_inflow.val,
        locked_bond := s.locked_bond + plan.bond_inflow.val }
  | resolve_challenge (s : ShillbotLedger) (ch : CoreChallengeState) (global : CoreGlobalParams)
      (cw cia cmt prv : Bool) (now : Std.I64) (plan : ResolveChallengePlan)
      (hch : s.challenge = some ch)
      (h : plan_resolve_challenge s.task ch global cw cia cmt prv now = ok (.Ok plan)) :
      RealisticStep s { s with
        task := plan.next_task,
        challenge := some plan.next_challenge,
        paid_to_agent := s.paid_to_agent + plan.escrow_to_agent.val + plan.bond_to_agent.val,
        paid_to_treasury := s.paid_to_treasury + plan.escrow_to_treasury.val + plan.bond_to_treasury.val,
        paid_to_client := s.paid_to_client + plan.escrow_to_client.val,
        paid_to_challenger := s.paid_to_challenger + plan.bond_to_challenger.val,
        locked_escrow := s.locked_escrow - plan.escrow_released.val,
        locked_bond := s.locked_bond - plan.bond_released.val }
  | resolve_challenge_default (s : ShillbotLedger) (ch : CoreChallengeState)
      (global : CoreGlobalParams) (cmt prv : Bool) (now : Std.I64) (plan : ResolveChallengePlan)
      (hch : s.challenge = some ch)
      (h : plan_resolve_challenge_default s.task ch global cmt prv now = ok (.Ok plan)) :
      RealisticStep s { s with
        task := plan.next_task,
        challenge := some plan.next_challenge,
        paid_to_agent := s.paid_to_agent + plan.escrow_to_agent.val + plan.bond_to_agent.val,
        paid_to_treasury := s.paid_to_treasury + plan.escrow_to_treasury.val + plan.bond_to_treasury.val,
        paid_to_client := s.paid_to_client + plan.escrow_to_client.val,
        paid_to_challenger := s.paid_to_challenger + plan.bond_to_challenger.val,
        locked_escrow := s.locked_escrow - plan.escrow_released.val,
        locked_bond := s.locked_bond - plan.bond_released.val }
  | expire (s : ShillbotLedger) (global : CoreGlobalParams) (now : Std.I64) (plan : ExpirePlan)
      (h : plan_expire s.task global now = ok (.Ok plan)) :
      RealisticStep s { s with
        task := plan.next_task,
        paid_to_client := s.paid_to_client + plan.escrow_to_client.val,
        locked_escrow := s.locked_escrow - plan.escrow_to_client.val,
        active_claim_slots :=
          if plan.decrement_agent_claimed_count then s.active_claim_slots - 1
          else s.active_claim_slots }
  | emergency_return (s : ShillbotLedger) (cia cm : Bool) (plan : EmergencyReturnPlan)
      (h : plan_emergency_return s.task cia cm s.task.escrow_lamports = ok (.Ok plan)) :
      RealisticStep s { s with
        task := plan.next_task,
        paid_to_client := s.paid_to_client + plan.lamports_to_client.val,
        locked_escrow := s.locked_escrow - plan.lamports_to_client.val,
        active_claim_slots :=
          if plan.decrement_agent_claimed_count then s.active_claim_slots - 1
          else s.active_claim_slots }

theorem realistic_init_to_init {s : ShillbotLedger} (h : RealisticInit s) : ShillbotInit s := by
  rcases h with ⟨g, cr, p, ch, dl, sm, cb, esc, ado, cwo, vto, req, vk, now, plan, _, _, hcr, hs⟩
  exact ⟨g, cr, p, ch, dl, sm, cb, esc, ado, cwo, vto, req, vk, now, plan, hcr, hs⟩

theorem realistic_step_to_step {s s' : ShillbotLedger} (h : RealisticStep s s') :
    ShillbotStep s s' := by
  cases h with
  | claim a g now bs p h => exact ShillbotStep.claim s a g now bs p h
  | claim_session a sess g now bs p h => exact ShillbotStep.claim_session s a sess g now bs p h
  | set_payout_to ca tv rk nt h => exact ShillbotStep.set_payout_to s ca tv rk nt h
  | submit a g cl ca am now p _ h => exact ShillbotStep.submit s a g cl ca am now p h
  | submit_session a sess g cl ca am now p _ h => exact ShillbotStep.submit_session s a sess g cl ca am now p h
  | approve cc nt h => exact ShillbotStep.approve s cc nt h
  | verify_oracle g sc hnz oas oia now p _ _ h => exact ShillbotStep.verify_oracle s g sc hnz oas oia now p h
  | verify_attested g sc hnz aoa aia now p _ _ h => exact ShillbotStep.verify_attested s g sc hnz aoa aia now p h
  | atomic_m2_verify a g cl sc hnz aoa aia now p _ _ h => exact ShillbotStep.atomic_m2_verify s a g cl sc hnz aoa aia now p h
  | finalize g now prv p h => exact ShillbotStep.finalize s g now prv p h
  | challenge g icc now p _ h => exact ShillbotStep.challenge s g icc now p h
  | resolve_challenge ch g cw cia cmt prv now p hch h => exact ShillbotStep.resolve_challenge s ch g cw cia cmt prv now p hch h
  | resolve_challenge_default ch g cmt prv now p hch h => exact ShillbotStep.resolve_challenge_default s ch g cmt prv now p hch h
  | expire g now p h => exact ShillbotStep.expire s g now p h
  | emergency_return cia cm p h => exact ShillbotStep.emergency_return s cia cm p h

theorem realistic_init_timestamps {s : ShillbotLedger} (h : RealisticInit s) :
    TimestampsBounded s := by
  rcases h with ⟨g, cr, plat, chnz, dl, sm, cb, esc, ado, cwo, vto, req, vk, now, plan,
    hnow_lo, hnow_hi, hcr, rfl⟩
  have hps := plan_create_task_sound g cr plat chnz dl sm cb esc ado cwo vto req vk now plan hcr
  -- Also extract deadline upper bound from validate_create_task_inputs
  have hdl_le : plan.task.deadline.val ≤ now.val + 31536000 := by
    unfold plan_create_task at hcr
    rcases try_bind_eq_ok_inv hcr with ⟨_, hval, hcr⟩
    have hvs := validate_create_task_inputs_sound g plat chnz dl sm cb esc ado cwo vto req vk now hval
    have hdl_eq : plan.task.deadline = dl := hps.2.2.2.2.2.2.2.2.2.2.2.1
    rw [hdl_eq]
    have h1 := hvs.2.2.2.2.1
    split_ifs at h1 <;> omega
  refine ⟨by dsimp only; omega, ?_, ?_, ?_⟩
  · dsimp only; rw [hps.2.2.2.2.2.2.2.2.1]; decide
  · dsimp only; rw [hps.2.2.2.2.2.2.2.2.2.2.1]; decide
  · intro ch hch; cases hch

theorem realistic_step_preserves_timestamps {s s' : ShillbotLedger}
    (ht : TimestampsBounded s) (hstep : RealisticStep s s') :
    TimestampsBounded s' := by
  cases hstep with
  | claim a g now bs plan h =>
    have hnext := (plan_claim_sound _ _ _ _ _ _ h).2.2.2.2.2.1
    exact ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; exact ht.submitted_bound,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound,
      ht.challenge_created_bound⟩
  | claim_session a sess g now bs plan h =>
    have hnext := (plan_claim_session_sound _ _ _ _ _ _ _ h).2.2.2.2.2.2.1
    exact ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; exact ht.submitted_bound,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound,
      ht.challenge_created_bound⟩
  | set_payout_to ca tv rk nt h =>
    have hnext := (plan_set_payout_to_sound _ _ _ _ _ h).2.2.2.2
    exact ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; exact ht.submitted_bound,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound,
      ht.challenge_created_bound⟩
  | submit a g cl ca am now plan hnow h =>
    have hnext := (plan_submit_sound _ _ _ _ _ _ _ _ h).2.2.2.2.2.2.2.1
    exact ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; dsimp only; omega,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound,
      ht.challenge_created_bound⟩
  | submit_session a sess g cl ca am now plan hnow h =>
    have hsub := (plan_submit_session_sound _ _ _ _ _ _ _ _ _ h).2.2
    have hnext := (plan_submit_sound _ _ _ _ _ _ _ _ hsub).2.2.2.2.2.2.2.1
    exact ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; dsimp only; omega,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound,
      ht.challenge_created_bound⟩
  | approve cc nt h =>
    have hnext := (plan_approve_sound _ _ _ h).2.2.2
    exact ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; exact ht.submitted_bound,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound,
      ht.challenge_created_bound⟩
  | verify_oracle g sc hnz oas oia now plan hnow hcw h =>
    have hcv := (plan_verify_oracle_sound _ _ _ _ _ _ _ _ h).2.2.2.2.2.2.2
    have hvt := commit_verify_plan_timestamps _ _ _ _ _ hcv hnow hcw
    refine ⟨by dsimp only; rw [hvt.1]; exact ht.deadline_bound, ?_, hvt.2.2, ht.challenge_created_bound⟩
    rcases hvt.2.1 with heq | h0
    · dsimp only; rw [heq]; exact ht.submitted_bound
    · dsimp only; rw [h0]; decide
  | verify_attested g sc hnz aoa aia now plan hnow hcw h =>
    have hcv := (plan_verify_attested_sound _ _ _ _ _ _ _ _ h).2.2.2.2.2.2.2.2
    have hvt := commit_verify_plan_timestamps _ _ _ _ _ hcv hnow hcw
    refine ⟨by dsimp only; rw [hvt.1]; exact ht.deadline_bound, ?_, hvt.2.2, ht.challenge_created_bound⟩
    rcases hvt.2.1 with heq | h0
    · dsimp only; rw [heq]; exact ht.submitted_bound
    · dsimp only; rw [h0]; decide
  | atomic_m2_verify a g cl sc hnz aoa aia now plan hnow hcw h =>
    have hvt := plan_atomic_m2_verify_timestamps _ _ _ _ _ _ _ _ _ _ h hnow hcw
    exact ⟨by dsimp only; rw [hvt.1]; exact ht.deadline_bound,
      ⟨hvt.2.1, hvt.2.2.1⟩, hvt.2.2.2, ht.challenge_created_bound⟩
  | finalize g now prv plan h =>
    have hnext := (plan_finalize_sound _ _ _ _ _ h).2.2.2.1
    exact ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; exact ht.submitted_bound,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound,
      ht.challenge_created_bound⟩
  | challenge g icc now plan hnow h =>
    have hc := plan_challenge_sound _ _ _ _ _ h
    have hnext := hc.2.2.1
    have hcat := hc.2.2.2.2.1
    refine ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; exact ht.submitted_bound,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound, ?_⟩
    intro ch hch; dsimp only at hch; cases hch; rw [hcat]; omega
  | resolve_challenge ch g cw cia cmt prv now plan hch h =>
    have hr := plan_resolve_challenge_sound _ _ _ _ _ _ _ _ _ h
    have hnext := hr.2.2.2.2.1
    have hnext_ch := hr.2.2.2.2.2.1
    refine ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; exact ht.submitted_bound,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound, ?_⟩
    intro ch' hch'; dsimp only at hch'; cases hch'
    rw [hnext_ch]; exact ht.challenge_created_bound ch hch
  | resolve_challenge_default ch g cmt prv now plan hch h =>
    have hr := plan_resolve_challenge_default_sound _ _ _ _ _ _ _ h
    have hnext := hr.2.2.2.2.2.2.1
    have hnext_ch := hr.2.2.2.2.2.2.2.1
    refine ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; exact ht.submitted_bound,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound, ?_⟩
    intro ch' hch'; dsimp only at hch'; cases hch'
    rw [hnext_ch]; exact ht.challenge_created_bound ch hch
  | expire g now plan h =>
    have hnext := (plan_expire_sound _ _ _ _ h).2.1
    exact ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; exact ht.submitted_bound,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound,
      ht.challenge_created_bound⟩
  | emergency_return cia cm plan h =>
    have hnext := (plan_emergency_return_sound _ _ _ _ _ h).2.2.2.1
    exact ⟨by dsimp only; rw [hnext]; exact ht.deadline_bound,
      by dsimp only; rw [hnext]; exact ht.submitted_bound,
      by dsimp only; rw [hnext]; exact ht.challenge_deadline_bound,
      ht.challenge_created_bound⟩

theorem realistic_reachable_timestamps {s0 s : ShillbotLedger}
    (hinit : RealisticInit s0) (hreach : Relation.ReflTransGen RealisticStep s0 s) :
    TimestampsBounded s := by
  induction hreach with
  | refl => exact realistic_init_timestamps hinit
  | tail _ hstep ih => exact realistic_step_preserves_timestamps ih hstep

theorem realistic_reachable_to_shillbot {s0 s : ShillbotLedger}
    (hreach : Relation.ReflTransGen RealisticStep s0 s) :
    Relation.ReflTransGen ShillbotStep s0 s := by
  induction hreach with
  | refl => exact Relation.ReflTransGen.refl
  | tail _ hstep ih => exact Relation.ReflTransGen.tail ih (realistic_step_to_step hstep)

/-- **Tier 2 Main Theorem 9 — End-to-End Pause-Safe Hypothesis-Free No-Stuck-Funds from Creation:**
    For ANY task created via `RealisticInit` and stepped through ANY finite sequence of
    `RealisticStep`s to ANY non-terminal state `s` (with ZERO extra timestamp assumptions on `s`!),
    and ANY `global` (whether `global.paused = false` OR `global.paused = true`!) with valid
    bounded timeouts (`0 ≤ verification_timeout ≤ 2^61`, `0 < dispute_resolution_window ≤ 2^61`),
    THERE EXISTS a concrete `Std.I64` timestamp `now` and a terminal state `s'` reachable via ONE
    permissionless exit (`PermissionlessExitStep`) that drains **100%** of remaining locked escrow
    and challenge bond! -/
theorem end_to_end_no_stuck_funds_from_init {s0 s : ShillbotLedger}
    (hinit : RealisticInit s0)
    (hreach : Relation.ReflTransGen RealisticStep s0 s)
    (hnonterm : s.task.status.isTerminal = false)
    (global : CoreGlobalParams)
    (hvt : 0 ≤ global.verification_timeout_seconds.val ∧
      global.verification_timeout_seconds.val ≤ 2 ^ 61)
    (hdw : 0 < global.dispute_resolution_window_seconds.val ∧
      global.dispute_resolution_window_seconds.val ≤ 2 ^ 61) :
    ∃ (now : Std.I64) (s' : ShillbotLedger),
      PermissionlessExitStep global now s s' ∧
      s'.task.status.isTerminal = true ∧
      s'.totalLocked = 0 ∧
      s'.totalPaidOut = s'.totalDeposited := by
  have hts := realistic_reachable_timestamps hinit hreach
  have hreach_base := realistic_reachable_to_shillbot hreach
  exact no_stuck_funds_exists_future_time (realistic_init_to_init hinit) hreach_base hnonterm
    global hdw.1 hts.deadline_bound hts.submitted_bound hts.challenge_deadline_bound
    hvt hdw.2 hts.challenge_created_bound

end ShillbotCoreSoundness
